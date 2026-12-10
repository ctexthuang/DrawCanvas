//! Canvas document parsing, validation, recovery migration and serialization.
//!
//! Contract source: `docs/migration/core-contracts.md` §4.4 and §14.3.
//! Parsing uses the restricted JSON reader first (duplicate keys, depth, UTF-8,
//! non-finite numbers), then validates the known v1 shape. Unknown fields are
//! preserved through `serde(flatten)` on every canvas object, with bounded
//! extra payloads.

#![allow(dead_code)]

use crate::api::{
    CanvasChatMessage, CanvasConnection, CanvasDocument, CanvasNode, CanvasNodeType,
    CanvasViewport, ChatRole, ImageLayerSlice, ImportDiagnostic, ImportDiagnosticCode,
    StoryboardShot,
};
use crate::error::{DesktopError, ErrorCode};
use crate::json;
use crate::model_catalog::ModelCatalog;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MAX_DOCUMENT_BYTES: usize = 20 * 1024 * 1024;
pub(crate) const MAX_DOCUMENT_DEPTH: usize = 64;
pub(crate) const MAX_EXTRA_BYTES: usize = 64 * 1024;
pub(crate) const MAX_EXTRA_DEPTH: usize = 32;
pub(crate) const MAX_NODES: usize = 500;
pub(crate) const MAX_CONNECTIONS: usize = 1000;
const MAX_COORDINATE: f64 = 10_000_000.0;

const DOCUMENT_KEYS: &[&str] = &[
    "version",
    "id",
    "name",
    "nodes",
    "connections",
    "viewport",
    "updatedAt",
];
const NODE_KEYS: &[&str] = &[
    "type",
    "id",
    "title",
    "subtitle",
    "x",
    "y",
    "width",
    "height",
    "color",
    "modelKey",
    "imageSize",
    "generationCount",
    "generationStatus",
    "generationStartedAt",
    "generationCompletedAt",
    "generationError",
    "generationBatchId",
    "generationBatchIndex",
    "imageFileName",
    "imageFileNames",
    "imageLayerSourceFileName",
    "imageLayerSourceWidth",
    "imageLayerSourceHeight",
    "imageLayers",
    "imageLayerError",
    "collapsed",
    "workflowStatus",
    "workflowError",
    "chatMessages",
    "storyboardShotCount",
    "storyboardShots",
    "videoFileName",
    "videoAnalysisPrompt",
    "videoPromptId",
    "videoDuration",
    "videoResolution",
    "videoRatio",
    "audioFileName",
    "audioVoiceId",
    "audioSpeed",
    "audioPitch",
    "audioEmotion",
];
const CONNECTION_KEYS: &[&str] = &["id", "from", "to"];
const VIEWPORT_KEYS: &[&str] = &["x", "y", "zoom"];
const BOUNDS_KEYS: &[&str] = &["x", "y", "width", "height"];
const SLICE_KEYS: &[&str] = &["id", "name", "kind", "bounds", "confidence", "reason"];
const CHAT_KEYS: &[&str] = &["id", "role", "content", "createdAt"];
const SHOT_KEYS: &[&str] = &["id", "index", "title", "prompt", "durationSeconds"];

#[derive(Debug, Clone)]
pub(crate) struct ParsedDocument {
    pub(crate) document: CanvasDocument,
    pub(crate) diagnostics: Vec<ImportDiagnostic>,
    pub(crate) migrated: bool,
}

pub(crate) fn parse_document(
    bytes: &[u8],
    expected_id: Option<&str>,
    catalog: Option<&ModelCatalog>,
    now: &str,
) -> Result<ParsedDocument, DesktopError> {
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid_file("画布文件超过 20 MB"));
    }
    let value = json::parse_bounded(bytes, MAX_DOCUMENT_BYTES, MAX_DOCUMENT_DEPTH)
        .map_err(|error| invalid_file(error.message()))?;
    let mut document: CanvasDocument =
        serde_json::from_value(value).map_err(|_| invalid_file("画布字段类型无效"))?;
    if document.version != 1 {
        return Err(invalid_file("只支持 version 1 画布"));
    }
    if let Some(expected_id) = expected_id
        && document.id != expected_id
    {
        return Err(invalid_file("画布 id 与请求不一致"));
    }
    validate_document(&document, catalog)?;
    let (migrated, diagnostics) = recover_document(&mut document, now)?;
    validate_document(&document, catalog)?;
    Ok(ParsedDocument {
        document,
        diagnostics,
        migrated,
    })
}

pub(crate) fn serialize_document(
    document: &CanvasDocument,
    catalog: Option<&ModelCatalog>,
) -> Result<Vec<u8>, DesktopError> {
    validate_document(document, catalog)?;
    let mut bytes =
        serde_json::to_vec_pretty(document).map_err(|_| invalid_file("画布序列化失败"))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid_file("画布序列化后超过 20 MB"));
    }
    Ok(bytes)
}

pub(crate) fn validate_document(
    document: &CanvasDocument,
    catalog: Option<&ModelCatalog>,
) -> Result<(), DesktopError> {
    if document.version != 1 {
        return Err(invalid_file("只支持 version 1 画布"));
    }
    check_len("id", &document.id, 128, false)?;
    check_len("name", &document.name, 200, true)?;
    check_len("updatedAt", &document.updated_at, 100, false)?;
    if document.nodes.len() > MAX_NODES {
        return Err(invalid_file("节点数量超过 500"));
    }
    if document.connections.len() > MAX_CONNECTIONS {
        return Err(invalid_file("连线数量超过 1000"));
    }
    let mut extra_total = 0usize;
    validate_viewport(&document.viewport, &mut extra_total)?;
    extra_total += validate_extra(&document.extra, DOCUMENT_KEYS)?;
    let mut node_ids = BTreeSet::new();
    for node in &document.nodes {
        validate_node(node, catalog, &mut node_ids, &mut extra_total)?;
    }
    let mut connection_ids = BTreeSet::new();
    for connection in &document.connections {
        check_len("connection.id", &connection.id, 128, false)?;
        check_len("connection.from", &connection.from, 128, false)?;
        check_len("connection.to", &connection.to, 128, false)?;
        if !connection_ids.insert(connection.id.clone()) {
            // The frozen validator does not reject duplicate connection IDs;
            // preserve them for compatibility. This branch documents that the
            // set is diagnostic-only.
        }
        extra_total += validate_extra(&connection.extra, CONNECTION_KEYS)?;
    }
    if extra_total > MAX_EXTRA_BYTES {
        return Err(invalid_file("画布额外字段超过 64 KiB"));
    }
    Ok(())
}

fn validate_viewport(
    viewport: &CanvasViewport,
    extra_total: &mut usize,
) -> Result<(), DesktopError> {
    check_finite_coordinate("viewport.x", viewport.x)?;
    check_finite_coordinate("viewport.y", viewport.y)?;
    *extra_total += validate_extra(&viewport.extra, VIEWPORT_KEYS)?;
    if !viewport.zoom.is_finite() || !(0.05..=10.0).contains(&viewport.zoom) {
        return Err(invalid_file("viewport.zoom 必须是 0.05–10 的有限数"));
    }
    Ok(())
}

fn validate_node(
    node: &CanvasNode,
    catalog: Option<&ModelCatalog>,
    node_ids: &mut BTreeSet<String>,
    extra_total: &mut usize,
) -> Result<(), DesktopError> {
    check_len("node.id", &node.id, 128, false)?;
    if !node_ids.insert(node.id.clone()) {
        return Err(invalid_file("节点 id 重复"));
    }
    check_len("node.title", &node.title, 500, true)?;
    check_optional_len("node.subtitle", node.subtitle.as_deref(), 20_000)?;
    check_finite_coordinate("node.x", node.x)?;
    check_finite_coordinate("node.y", node.y)?;
    check_optional_dimension("node.width", node.width)?;
    check_optional_dimension("node.height", node.height)?;
    if let Some(color) = &node.color
        && !is_hex_color(color)
    {
        return Err(invalid_file("node.color 必须是 #rrggbb"));
    }
    check_optional_len("node.modelKey", node.model_key.as_deref(), 400)?;
    if let Some(size) = &node.image_size {
        check_len("node.imageSize", size, 32, false)?;
        if let Some(catalog) = catalog
            && !catalog.is_image_generation_size(size)
        {
            return Err(invalid_file("node.imageSize 不在全局尺寸表"));
        }
    }
    if let Some(count) = node.generation_count
        && !(1..=4).contains(&count)
    {
        return Err(invalid_file("node.generationCount 必须是 1–4"));
    }
    check_optional_len(
        "node.generationStartedAt",
        node.generation_started_at.as_deref(),
        100,
    )?;
    check_optional_len(
        "node.generationCompletedAt",
        node.generation_completed_at.as_deref(),
        100,
    )?;
    check_optional_len(
        "node.generationError",
        node.generation_error.as_deref(),
        1000,
    )?;
    check_optional_len(
        "node.generationBatchId",
        node.generation_batch_id.as_deref(),
        128,
    )?;
    if let Some(index) = node.generation_batch_index
        && index > 499
    {
        return Err(invalid_file("node.generationBatchIndex 超过 499"));
    }
    check_optional_len("node.imageFileName", node.image_file_name.as_deref(), 260)?;
    if let Some(names) = &node.image_file_names {
        if names.len() > 50 {
            return Err(invalid_file("node.imageFileNames 超过 50 项"));
        }
        for name in names {
            check_len("node.imageFileNames[]", name, 260, true)?;
        }
    }
    check_optional_len(
        "node.imageLayerSourceFileName",
        node.image_layer_source_file_name.as_deref(),
        260,
    )?;
    if node.image_layer_source_file_name.is_some()
        != (node.image_layer_source_width.is_some() && node.image_layer_source_height.is_some())
    {
        return Err(invalid_file("图层源文件与宽高必须成组出现"));
    }
    if let Some(width) = node.image_layer_source_width
        && !(1..=100_000).contains(&width)
    {
        return Err(invalid_file("图层源宽度超限"));
    }
    if let Some(height) = node.image_layer_source_height
        && !(1..=100_000).contains(&height)
    {
        return Err(invalid_file("图层源高度超限"));
    }
    if let Some(layers) = &node.image_layers {
        if layers.len() > 32 {
            return Err(invalid_file("imageLayers 超过 32 项"));
        }
        for layer in layers {
            validate_layer(layer, node)?;
            *extra_total += validate_extra(&layer.extra, SLICE_KEYS)?;
            *extra_total += validate_extra(&layer.bounds.extra, BOUNDS_KEYS)?;
        }
    }
    check_optional_len(
        "node.imageLayerError",
        node.image_layer_error.as_deref(),
        1000,
    )?;
    check_optional_len("node.workflowError", node.workflow_error.as_deref(), 1000)?;
    if let Some(messages) = &node.chat_messages {
        if messages.len() > 100 {
            return Err(invalid_file("chatMessages 超过 100 项"));
        }
        for message in messages {
            validate_chat(message)?;
            *extra_total += validate_extra(&message.extra, CHAT_KEYS)?;
        }
    }
    if let Some(count) = node.storyboard_shot_count
        && !(2..=12).contains(&count)
    {
        return Err(invalid_file("storyboardShotCount 必须是 2–12"));
    }
    if let Some(shots) = &node.storyboard_shots {
        if shots.len() > 12 {
            return Err(invalid_file("storyboardShots 超过 12 项"));
        }
        for shot in shots {
            validate_shot(shot)?;
            *extra_total += validate_extra(&shot.extra, SHOT_KEYS)?;
        }
    }
    check_optional_len("node.videoFileName", node.video_file_name.as_deref(), 260)?;
    if node
        .video_analysis_prompt
        .as_ref()
        .is_some_and(|prompt| prompt.encode_utf16().count() > 20_000)
    {
        return Err(invalid_file("node.videoAnalysisPrompt 长度无效"));
    }
    check_optional_len("node.videoPromptId", node.video_prompt_id.as_deref(), 400)?;
    if let Some(duration) = node.video_duration
        && !(4..=30).contains(&duration)
    {
        return Err(invalid_file("videoDuration 必须是 4–30"));
    }
    check_optional_len("node.audioFileName", node.audio_file_name.as_deref(), 260)?;
    check_optional_len("node.audioVoiceId", node.audio_voice_id.as_deref(), 200)?;
    if let Some(speed) = node.audio_speed
        && (!speed.is_finite() || !(0.5..=2.0).contains(&speed))
    {
        return Err(invalid_file("audioSpeed 必须是 0.5–2 的有限数"));
    }
    if let Some(pitch) = node.audio_pitch
        && !(-12..=12).contains(&pitch)
    {
        return Err(invalid_file("audioPitch 必须是 -12–12"));
    }
    check_optional_len("node.audioEmotion", node.audio_emotion.as_deref(), 50)?;
    *extra_total += validate_extra(&node.extra, NODE_KEYS)?;
    Ok(())
}

fn validate_layer(layer: &ImageLayerSlice, node: &CanvasNode) -> Result<(), DesktopError> {
    check_len("imageLayer.id", &layer.id, 128, false)?;
    check_len("imageLayer.name", &layer.name, 200, false)?;
    let bounds = &layer.bounds;
    if !bounds.x.is_finite()
        || !bounds.y.is_finite()
        || !bounds.width.is_finite()
        || !bounds.height.is_finite()
        || bounds.x < 0.0
        || bounds.y < 0.0
        || bounds.width <= 0.0
        || bounds.height <= 0.0
    {
        return Err(invalid_file("图层 bounds 必须是有限正矩形"));
    }
    if let (Some(source_width), Some(source_height)) = (
        node.image_layer_source_width,
        node.image_layer_source_height,
    ) && (bounds.x + bounds.width > f64::from(source_width)
        || bounds.y + bounds.height > f64::from(source_height))
    {
        return Err(invalid_file("图层 bounds 超出源图范围"));
    }
    if let Some(confidence) = layer.confidence
        && (!confidence.is_finite() || !(0.0..=1.0).contains(&confidence))
    {
        return Err(invalid_file("图层 confidence 必须在 0–1"));
    }
    check_optional_len("imageLayer.reason", layer.reason.as_deref(), 2000)?;
    Ok(())
}

fn validate_chat(message: &CanvasChatMessage) -> Result<(), DesktopError> {
    check_len("chat.id", &message.id, 128, false)?;
    check_len("chat.content", &message.content, 20_000, true)?;
    check_len("chat.createdAt", &message.created_at, 100, false)?;
    match message.role {
        ChatRole::User | ChatRole::Assistant => {}
    }
    Ok(())
}

fn validate_shot(shot: &StoryboardShot) -> Result<(), DesktopError> {
    check_len("storyboardShot.id", &shot.id, 128, false)?;
    if !(1..=12).contains(&shot.index) {
        return Err(invalid_file("storyboardShot.index 必须是 1–12"));
    }
    check_len("storyboardShot.title", &shot.title, 500, true)?;
    check_len("storyboardShot.prompt", &shot.prompt, 20_000, true)?;
    if !shot.duration_seconds.is_finite() || !(1.0..=60.0).contains(&shot.duration_seconds) {
        return Err(invalid_file("storyboardShot.durationSeconds 必须是 1–60"));
    }
    Ok(())
}

fn validate_extra(map: &BTreeMap<String, Value>, known: &[&str]) -> Result<usize, DesktopError> {
    for (key, value) in map {
        if known.contains(&key.as_str()) {
            return Err(invalid_file("额外字段与已知字段冲突"));
        }
        if value_depth(value) > MAX_EXTRA_DEPTH {
            return Err(invalid_file("额外字段嵌套超过 32 层"));
        }
    }
    let object: serde_json::Map<String, Value> = map
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let total = serde_json::to_vec(&Value::Object(object))
        .map_err(|_| invalid_file("额外字段无法序列化"))?
        .len();
    if total > MAX_EXTRA_BYTES {
        return Err(invalid_file("额外字段超过 64 KiB"));
    }
    Ok(total)
}

fn value_depth(value: &Value) -> usize {
    match value {
        Value::Array(values) => 1 + values.iter().map(value_depth).max().unwrap_or(0),
        Value::Object(values) => 1 + values.values().map(value_depth).max().unwrap_or(0),
        _ => 0,
    }
}

fn check_len(field: &str, value: &str, max: usize, allow_empty: bool) -> Result<(), DesktopError> {
    let length = value.chars().count();
    if (!allow_empty && length == 0) || length > max {
        return Err(invalid_file(format!("{field} 长度无效")));
    }
    Ok(())
}

fn check_optional_len(field: &str, value: Option<&str>, max: usize) -> Result<(), DesktopError> {
    if let Some(value) = value {
        check_len(field, value, max, true)?;
    }
    Ok(())
}

fn check_finite_coordinate(field: &str, value: f64) -> Result<(), DesktopError> {
    if !value.is_finite() || value.abs() > MAX_COORDINATE {
        return Err(invalid_file(format!("{field} 超出坐标范围")));
    }
    Ok(())
}

fn check_optional_dimension(field: &str, value: Option<f64>) -> Result<(), DesktopError> {
    if let Some(value) = value
        && (!value.is_finite() || !(1.0..=10_000.0).contains(&value))
    {
        return Err(invalid_file(format!("{field} 必须是 1–10000 的有限数")));
    }
    Ok(())
}

fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn media_references(document: &CanvasDocument) -> Vec<String> {
    let mut references = Vec::new();
    let mut seen = BTreeSet::new();
    for node in &document.nodes {
        for name in media_refs_of_node(node) {
            if seen.insert(name.to_string()) {
                references.push(name.to_string());
            }
        }
    }
    references
}

fn media_refs_of_node(node: &CanvasNode) -> Vec<&str> {
    let mut names = Vec::new();
    if let Some(name) = node.image_file_name.as_deref() {
        names.push(name);
    }
    if let Some(values) = &node.image_file_names {
        names.extend(values.iter().map(String::as_str));
    }
    if let Some(name) = node.image_layer_source_file_name.as_deref() {
        names.push(name);
    }
    if let Some(name) = node.video_file_name.as_deref() {
        names.push(name);
    }
    if let Some(name) = node.audio_file_name.as_deref() {
        names.push(name);
    }
    names
}

pub(crate) fn missing_media_diagnostics(
    document: &CanvasDocument,
    exists: impl Fn(&str) -> bool,
) -> Vec<ImportDiagnostic> {
    let mut diagnostics = Vec::new();
    for file_name in media_references(document) {
        if !exists(&file_name) {
            diagnostics.push(ImportDiagnostic {
                code: ImportDiagnosticCode::MediaMissing,
                node_id: None,
                field: None,
                source_file_name: Some(file_name),
                file_name: None,
                source_document_id: None,
                new_document_id: None,
            });
        }
    }
    diagnostics
}

/// B5: bounded identity allocation for recovery. The suffix is reserved before
/// truncating, so a 128-character base can never truncate the suffix away and
/// loop forever. The attempt budget exceeds the maximum node/edge count.
const MAX_RECOVERED_ID_CHARS: usize = 128;
const MAX_RECOVERED_ID_ATTEMPTS: u32 = 4096;

fn allocate_recovered_id(
    prefix: &str,
    occupied: &BTreeSet<String>,
    kind: &str,
) -> Result<String, DesktopError> {
    let base: String = prefix.chars().take(MAX_RECOVERED_ID_CHARS).collect();
    if !occupied.contains(&base) {
        return Ok(base);
    }
    for suffix in 2..=MAX_RECOVERED_ID_ATTEMPTS {
        let suffix_text = format!("-{suffix}");
        let keep = MAX_RECOVERED_ID_CHARS.saturating_sub(suffix_text.len());
        let candidate = format!(
            "{}{suffix_text}",
            prefix.chars().take(keep).collect::<String>()
        );
        if !occupied.contains(&candidate) {
            return Ok(candidate);
        }
    }
    Err(invalid_file(format!("恢复迁移无法分配唯一{kind}")))
}

fn recover_document(
    document: &mut CanvasDocument,
    now: &str,
) -> Result<(bool, Vec<ImportDiagnostic>), DesktopError> {
    let mut diagnostics = Vec::new();
    let mut changed = false;

    let available_nodes = MAX_NODES.saturating_sub(document.nodes.len());
    let available_connections = MAX_CONNECTIONS.saturating_sub(document.connections.len());
    let migration_limit = available_nodes.min(available_connections);
    let legacy_nodes: Vec<CanvasNode> = document
        .nodes
        .iter()
        .filter(|node| {
            node.node_type == CanvasNodeType::Storyboard
                && node
                    .storyboard_shots
                    .as_ref()
                    .is_some_and(|shots| !shots.is_empty())
        })
        .take(migration_limit)
        .cloned()
        .collect();
    if !legacy_nodes.is_empty() {
        let mut occupied: BTreeSet<String> = document.nodes.iter().map(|n| n.id.clone()).collect();
        let mut mapped = BTreeMap::new();
        let mut result_number = document
            .nodes
            .iter()
            .filter(|node| node.node_type == CanvasNodeType::ShotList)
            .count();
        for node in &legacy_nodes {
            // Legacy-compatible base width (116) with the suffix appended
            // afterwards: the suffix is never truncated, and the attempt count
            // is bounded, so a long id plus collisions cannot loop forever.
            let base: String = format!("shot-list-{}", node.id).chars().take(116).collect();
            let mut id = base.clone();
            if occupied.contains(&id) {
                let mut assigned = None;
                for suffix in 2..=MAX_RECOVERED_ID_ATTEMPTS {
                    let suffix_text = suffix.to_string();
                    let keep = 120usize.saturating_sub(suffix_text.len());
                    let candidate = format!(
                        "{}-{suffix_text}",
                        base.chars().take(keep).collect::<String>()
                    );
                    if !occupied.contains(&candidate) {
                        assigned = Some(candidate);
                        break;
                    }
                }
                id = assigned.ok_or_else(|| invalid_file("恢复迁移无法分配唯一节点 id"))?;
            }
            occupied.insert(id.clone());
            mapped.insert(node.id.clone(), id);
        }

        let mut nodes = Vec::with_capacity(document.nodes.len() + mapped.len());
        for mut node in document.nodes.drain(..) {
            let result_id = mapped.get(&node.id).cloned();
            if let Some(result_id) = result_id {
                let shots = node.storyboard_shots.clone().unwrap_or_default();
                let subtitle = node.subtitle.clone();
                node.storyboard_shots = None;
                result_number += 1;
                let mut result = empty_node(
                    CanvasNodeType::ShotList,
                    result_id.clone(),
                    format!("分镜节点 {result_number}"),
                    node.x + node.width.unwrap_or(360.0) + 92.0,
                    node.y,
                );
                result.subtitle = subtitle;
                result.width = node.width;
                result.height = node.height;
                result.color = Some("#fbbf24".into());
                result.storyboard_shots = Some(shots);
                diagnostics.push(ImportDiagnostic {
                    code: ImportDiagnosticCode::StoryboardSplit,
                    node_id: Some(node.id.clone()),
                    field: None,
                    source_file_name: None,
                    file_name: None,
                    source_document_id: None,
                    new_document_id: None,
                });
                nodes.push(node);
                nodes.push(result);
            } else {
                nodes.push(node);
            }
        }
        document.nodes = nodes;

        for connection in &mut document.connections {
            if let Some(new_from) = mapped.get(&connection.from) {
                connection.from = new_from.clone();
            }
        }
        let mut occupied_connections: BTreeSet<String> = document
            .connections
            .iter()
            .map(|edge| edge.id.clone())
            .collect();
        for (source, result) in &mapped {
            let id = allocate_recovered_id(
                &format!("connection-{result}"),
                &occupied_connections,
                "连线 id",
            )?;
            occupied_connections.insert(id.clone());
            document.connections.push(CanvasConnection {
                id,
                from: source.clone(),
                to: result.clone(),
                extra: BTreeMap::new(),
            });
        }
        changed = true;
    }

    for node in &mut document.nodes {
        let interrupted_generation = matches!(
            node.generation_status,
            Some(crate::api::CanvasGenerationStatus::Queued)
                | Some(crate::api::CanvasGenerationStatus::Generating)
        );
        let interrupted_workflow = matches!(
            node.workflow_status,
            Some(crate::api::CanvasWorkflowStatus::Running)
        );
        if interrupted_generation {
            node.generation_status = Some(crate::api::CanvasGenerationStatus::Failed);
            node.generation_completed_at = Some(now.to_string());
            node.generation_error = Some("应用关闭后生成任务已中断，请重新生成".into());
            diagnostics.push(ImportDiagnostic {
                code: ImportDiagnosticCode::InterruptedTaskMarkedFailed,
                node_id: Some(node.id.clone()),
                field: None,
                source_file_name: None,
                file_name: None,
                source_document_id: None,
                new_document_id: None,
            });
            changed = true;
        }
        if interrupted_workflow {
            node.workflow_status = Some(crate::api::CanvasWorkflowStatus::Failed);
            node.workflow_error = Some("应用关闭后工作流执行已中断，请重试".into());
            diagnostics.push(ImportDiagnostic {
                code: ImportDiagnosticCode::InterruptedTaskMarkedFailed,
                node_id: Some(node.id.clone()),
                field: None,
                source_file_name: None,
                file_name: None,
                source_document_id: None,
                new_document_id: None,
            });
            changed = true;
        }
    }
    if changed {
        document.updated_at = now.to_string();
    }
    Ok((changed, diagnostics))
}

pub(crate) fn empty_node(
    node_type: CanvasNodeType,
    id: String,
    title: String,
    x: f64,
    y: f64,
) -> CanvasNode {
    CanvasNode {
        node_type,
        id,
        title,
        subtitle: None,
        x,
        y,
        width: None,
        height: None,
        color: None,
        model_key: None,
        image_size: None,
        generation_count: None,
        generation_status: None,
        generation_started_at: None,
        generation_completed_at: None,
        generation_error: None,
        generation_batch_id: None,
        generation_batch_index: None,
        image_file_name: None,
        image_file_names: None,
        image_layer_source_file_name: None,
        image_layer_source_width: None,
        image_layer_source_height: None,
        image_layers: None,
        image_layer_error: None,
        collapsed: None,
        workflow_status: None,
        workflow_error: None,
        chat_messages: None,
        storyboard_shot_count: None,
        storyboard_shots: None,
        video_file_name: None,
        video_analysis_prompt: None,
        video_prompt_id: None,
        video_duration: None,
        video_resolution: None,
        video_ratio: None,
        audio_file_name: None,
        audio_voice_id: None,
        audio_speed: None,
        audio_pitch: None,
        audio_emotion: None,
        extra: BTreeMap::new(),
    }
}

pub(crate) fn new_document(id: String, name: String, now: String) -> CanvasDocument {
    CanvasDocument {
        version: 1,
        id,
        name,
        nodes: Vec::new(),
        connections: Vec::new(),
        viewport: CanvasViewport {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
            extra: BTreeMap::new(),
        },
        updated_at: now,
        extra: BTreeMap::new(),
    }
}

pub(crate) fn invalid_file(message: impl Into<String>) -> DesktopError {
    DesktopError::new(ErrorCode::InvalidFile, None, message.into())
}

pub(crate) fn invalid_input(message: impl Into<String>) -> DesktopError {
    DesktopError::new(ErrorCode::InvalidInput, None, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_catalog::ModelCatalog;
    use std::path::{Path, PathBuf};

    fn catalog() -> ModelCatalog {
        ModelCatalog::from_embedded().unwrap()
    }

    fn node_json(kind: &str, id: &str) -> Value {
        serde_json::json!({
            "type": kind,
            "id": id,
            "title": id,
            "x": 1,
            "y": 2
        })
    }

    #[test]
    fn accepts_all_twelve_types_and_preserves_extras() {
        let kinds = [
            "prompt",
            "storyboard",
            "shot-list",
            "generator",
            "compositor",
            "image",
            "layer-split",
            "reference-folder",
            "note",
            "chat",
            "video",
            "audio",
        ];
        let nodes: Vec<Value> = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| {
                let mut node = node_json(kind, &format!("n{index}"));
                node.as_object_mut()
                    .unwrap()
                    .insert("futureNode".into(), Value::from(index));
                node
            })
            .collect();
        let json = serde_json::json!({
            "version": 1,
            "id": "33333333-3333-4333-8333-333333333333",
            "name": "all",
            "nodes": nodes,
            "connections": [{
                "id":"c1","from":"n0","to":"n1","futureConnection":true
            }],
            "viewport": {"x":0,"y":0,"zoom":1,"futureViewport":1},
            "updatedAt": "2026-01-01T00:00:00.000Z",
            "futureDocument": "kept"
        });
        let bytes = serde_json::to_vec(&json).unwrap();
        let parsed = parse_document(&bytes, None, Some(&catalog()), "2026-01-01T00:00:00.000Z")
            .expect("valid document");
        assert_eq!(parsed.document.nodes.len(), 12);
        assert_eq!(parsed.document.extra["futureDocument"], "kept");
        assert_eq!(parsed.document.viewport.extra["futureViewport"], 1);
        assert_eq!(
            parsed.document.connections[0].extra["futureConnection"],
            true
        );
        assert_eq!(parsed.document.nodes[0].extra["futureNode"], 0);
        let serialized = serialize_document(&parsed.document, Some(&catalog())).unwrap();
        let reparsed = parse_document(
            &serialized,
            None,
            Some(&catalog()),
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&parsed.document).unwrap(),
            serde_json::to_value(&reparsed.document).unwrap()
        );
    }

    #[test]
    fn rejects_duplicate_keys_and_id_mismatch() {
        let duplicate = br#"{"version":1,"id":"a","id":"b","name":"x","nodes":[],"connections":[],"viewport":{"x":0,"y":0,"zoom":1},"updatedAt":"t"}"#;
        assert_eq!(
            parse_document(duplicate, None, None, "t")
                .unwrap_err()
                .code(),
            ErrorCode::InvalidFile
        );
        let document = br#"{"version":1,"id":"a","name":"x","nodes":[],"connections":[],"viewport":{"x":0,"y":0,"zoom":1},"updatedAt":"t"}"#;
        assert!(parse_document(document, Some("b"), None, "t").is_err());
    }

    #[test]
    fn main_v0010_canvas_round_trips_all_thirteen_types_and_video_fields() {
        let bytes = include_bytes!("../tests/fixtures/main-v0.0.10-canvas.json");
        let original: Value = serde_json::from_slice(bytes).unwrap();
        let parsed = parse_document(bytes, None, Some(&catalog()), "now").unwrap();
        assert!(!parsed.migrated);
        assert_eq!(parsed.document.nodes.len(), 13);
        let reference = parsed
            .document
            .nodes
            .iter()
            .find(|node| node.node_type == CanvasNodeType::VideoReference)
            .unwrap();
        assert_eq!(
            reference.video_file_name.as_deref(),
            Some("main-reference.webm")
        );
        assert_eq!(
            reference.video_analysis_prompt.as_deref(),
            Some("低角度推进，城市夜景，最后切至人物特写。")
        );
        let serialized = serialize_document(&parsed.document, Some(&catalog())).unwrap();
        let reopened = parse_document(&serialized, None, Some(&catalog()), "later").unwrap();
        // JSON numbers have the same meaning whether serialized as 0 or 0.0.
        assert_eq!(
            serde_json_canonicalizer::to_vec(&reopened.document).unwrap(),
            serde_json_canonicalizer::to_vec(&original).unwrap()
        );
    }

    #[test]
    fn main_video_fields_keep_the_main_versions_bounds() {
        let fixture: Value =
            serde_json::from_slice(include_bytes!("../tests/fixtures/main-v0.0.10-canvas.json"))
                .unwrap();
        for resolution in ["480P", "720P", "768P", "1080P", "2K", "4K"] {
            for duration in [4, 15, 16, 30] {
                let mut value = fixture.clone();
                value["nodes"][10]["videoResolution"] = Value::from(resolution);
                value["nodes"][10]["videoDuration"] = Value::from(duration);
                assert!(
                    parse_document(&serde_json::to_vec(&value).unwrap(), None, None, "now").is_ok(),
                    "{resolution}/{duration}"
                );
            }
        }
        for (field, invalid) in [
            ("videoDuration", Value::from(3)),
            ("videoDuration", Value::from(31)),
            ("videoResolution", Value::from("8K")),
            ("videoAnalysisPrompt", Value::from(42)),
            ("videoAnalysisPrompt", Value::from("x".repeat(20_001))),
            // JavaScript's limit counts UTF-16 code units, including surrogates.
            ("videoAnalysisPrompt", Value::from("🎬".repeat(10_001))),
        ] {
            let mut value = fixture.clone();
            value["nodes"][11][field] = invalid;
            assert!(
                parse_document(&serde_json::to_vec(&value).unwrap(), None, None, "now").is_err(),
                "{field}"
            );
        }
        for prompt in [String::new(), "x".repeat(20_000), "🎬".repeat(10_000)] {
            let mut value = fixture.clone();
            value["nodes"][11]["videoAnalysisPrompt"] = Value::from(prompt);
            assert!(
                parse_document(&serde_json::to_vec(&value).unwrap(), None, None, "now").is_ok()
            );
        }
    }

    #[test]
    fn recovers_interrupted_statuses_and_splits_storyboard() {
        let json = serde_json::json!({
            "version":1,
            "id":"33333333-3333-4333-8333-333333333333",
            "name":"recover",
            "nodes":[
                {"type":"storyboard","id":"sb","title":"sb","x":0,"y":0,
                 "storyboardShots":[{"id":"s1","index":1,"title":"t","prompt":"p","durationSeconds":2}],
                 "generationStatus":"generating","workflowStatus":"running"}
            ],
            "connections":[],
            "viewport":{"x":0,"y":0,"zoom":1},
            "updatedAt":"old"
        });
        let bytes = serde_json::to_vec(&json).unwrap();
        let parsed = parse_document(&bytes, None, None, "new").unwrap();
        assert!(parsed.migrated);
        assert_eq!(parsed.document.updated_at, "new");
        assert_eq!(parsed.document.nodes.len(), 2);
        assert_eq!(parsed.document.nodes[1].node_type, CanvasNodeType::ShotList);
        assert_eq!(parsed.document.connections.len(), 1);
        assert_eq!(
            parsed.document.nodes[1]
                .storyboard_shots
                .as_ref()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            parsed.document.nodes[0].generation_status,
            Some(crate::api::CanvasGenerationStatus::Failed)
        );
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|d| d.code == ImportDiagnosticCode::StoryboardSplit)
        );
    }

    fn fixture_path(relative: &str) -> PathBuf {
        if let Some(manifest_dir) = std::env::var_os("CARGO_MANIFEST_DIR") {
            return Path::new(&manifest_dir)
                .join("../../docs/migration/fixtures/stage3")
                .join(relative);
        }
        for ancestor in std::env::current_dir().unwrap().ancestors() {
            let candidate = ancestor
                .join("docs/migration/fixtures/stage3")
                .join(relative);
            if candidate.exists() {
                return candidate;
            }
        }
        panic!("fixture not found: {relative}");
    }

    #[test]
    fn parser_depth_fixtures_accept_64_and_reject_65() {
        for name in [
            "depth-64-array-empty",
            "depth-64-object-empty",
            "depth-64-mixed-scalar",
        ] {
            let bytes = std::fs::read(fixture_path(&format!("variants/{name}.json"))).unwrap();
            assert!(
                json::parse_bounded(&bytes, MAX_DOCUMENT_BYTES, MAX_DOCUMENT_DEPTH).is_ok(),
                "{name}"
            );
            // The parser accepts 64 containers, but the independent extra-field
            // nesting budget remains 32 and must reject the document.
            assert!(
                parse_document(&bytes, None, None, "2026-01-01T00:00:00.000Z").is_err(),
                "{name} must exceed the extra-field depth budget"
            );
        }
        for name in [
            "depth-65-array-empty",
            "depth-65-object-empty",
            "depth-65-mixed-scalar",
        ] {
            let bytes = std::fs::read(fixture_path(&format!("variants/{name}.json"))).unwrap();
            assert!(
                json::parse_bounded(&bytes, MAX_DOCUMENT_BYTES, MAX_DOCUMENT_DEPTH).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn legacy_dangling_and_duplicate_edges_are_preserved() {
        let bytes = std::fs::read(fixture_path(
            "variants/legacy-dangling-and-duplicate-edges.json",
        ))
        .unwrap();
        let parsed = parse_document(&bytes, None, None, "2026-01-01T00:00:00.000Z").unwrap();
        assert_eq!(parsed.document.connections.len(), 3);
        assert!(
            parsed
                .document
                .connections
                .iter()
                .any(|edge| edge.id == "legacy-dangling")
        );
        assert!(
            parsed
                .document
                .connections
                .iter()
                .any(|edge| edge.id == "legacy-duplicate")
        );
    }

    #[test]
    fn exact_500_nodes_and_1000_edges_fixture_parses() {
        let bytes =
            std::fs::read(fixture_path("variants/exact-500-nodes-1000-edges.json")).unwrap();
        let parsed = parse_document(&bytes, None, None, "2026-01-01T00:00:00.000Z").unwrap();
        assert_eq!(parsed.document.nodes.len(), MAX_NODES);
        assert_eq!(parsed.document.connections.len(), MAX_CONNECTIONS);
    }

    #[test]
    fn rejects_oversized_extra_payload() {
        let mut node = node_json("note", "n");
        node.as_object_mut().unwrap().insert(
            "futureBlob".into(),
            Value::String("x".repeat(MAX_EXTRA_BYTES)),
        );
        let json = serde_json::json!({
            "version":1,
            "id":"id",
            "name":"x",
            "nodes":[node],
            "connections":[],
            "viewport":{"x":0,"y":0,"zoom":1},
            "updatedAt":"t"
        });
        let bytes = serde_json::to_vec(&json).unwrap();
        assert!(parse_document(&bytes, None, None, "t").is_err());
    }
    #[test]
    fn recovers_long_id_collisions_without_looping() {
        let long = "b".repeat(128);
        let base: String = format!("shot-list-{long}").chars().take(116).collect();
        let result_id = format!("{base}-2");
        let edge_id: String = format!("connection-{result_id}")
            .chars()
            .take(128)
            .collect();
        let json = serde_json::json!({
            "version": 1,
            "id": "33333333-3333-4333-8333-333333333333",
            "name": "collision",
            "nodes": [
                {
                    "type": "storyboard",
                    "id": long,
                    "title": "legacy",
                    "x": 0,
                    "y": 0,
                    "storyboardShots": [
                        {"id":"s1","index":1,"title":"t","prompt":"p","durationSeconds":2}
                    ]
                },
                {"type":"shot-list","id":base,"title":"occupied","x":0,"y":0}
            ],
            "connections": [{"id": edge_id, "from": long, "to": base}],
            "viewport": {"x":0,"y":0,"zoom":1},
            "updatedAt": "t"
        });
        let bytes = serde_json::to_vec(&json).unwrap();
        let parsed = parse_document(&bytes, None, None, "2026-01-01T00:00:00.000Z")
            .expect("bounded recovery must finish");
        assert_eq!(parsed.document.nodes.len(), 3);
        assert_eq!(parsed.document.connections.len(), 2);
        let recovered = parsed
            .document
            .nodes
            .iter()
            .find(|node| node.node_type == CanvasNodeType::ShotList && node.id != base)
            .expect("new shot-list node");
        assert!(recovered.id.chars().count() <= 128);
        let mut ids: Vec<&str> = parsed
            .document
            .connections
            .iter()
            .map(|edge| edge.id.as_str())
            .collect();
        ids.sort_unstable();
        let unique = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), unique, "connection ids must stay unique");
        assert!(
            parsed
                .document
                .connections
                .iter()
                .any(|edge| edge.from == long && edge.to == recovered.id)
        );
    }
}
