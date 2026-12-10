//! Canvas graph rules and in-memory graph operations.
//!
//! Contract source: `docs/migration/core-contracts.md` §4.4/§5.2/§14.3.3.

#![allow(dead_code)]

use crate::api::{
    CanvasConnection, CanvasDocument, CanvasNode, CanvasNodeType, ConnectionReason, GraphOperation,
    NodePatch, Patch,
};
use crate::document::{self, invalid_file, invalid_input};
use crate::error::{DesktopError, ErrorCode};
use crate::model_catalog::ModelCatalog;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Atomic `move_nodes` bound (core-contracts §14.3.3 / stage3-review §9.22).
const MAX_MOVE_NODES: usize = 500;

#[derive(Debug, Clone)]
pub(crate) struct GraphApply {
    pub(crate) document: CanvasDocument,
    pub(crate) affected_node_ids: Vec<String>,
    pub(crate) changed: bool,
}

pub(crate) fn validate_connection(
    document: &CanvasDocument,
    from: &str,
    to: &str,
) -> Result<(), ConnectionReason> {
    if from == to {
        return Err(ConnectionReason::SelfLoop);
    }
    let from_node = find_node(document, from).ok_or(ConnectionReason::NodeMissing)?;
    let to_node = find_node(document, to).ok_or(ConnectionReason::NodeMissing)?;
    if !allowed_target(from_node.node_type).contains(&to_node.node_type) {
        return Err(ConnectionReason::TypeNotAllowed);
    }
    if from_node.node_type == CanvasNodeType::Image
        && from_node.image_file_name.is_none()
        && to_node.node_type != CanvasNodeType::LayerSplit
    {
        return Err(ConnectionReason::ImageNotReady);
    }
    if to_node.node_type == CanvasNodeType::LayerSplit
        && document.connections.iter().any(|edge| edge.to == to)
    {
        return Err(ConnectionReason::LayerSplitHasSource);
    }
    if document
        .connections
        .iter()
        .any(|edge| edge.from == from && edge.to == to)
    {
        return Err(ConnectionReason::DuplicateEdge);
    }
    if has_path(document, to, from) {
        return Err(ConnectionReason::Cycle);
    }
    Ok(())
}

pub(crate) fn apply_operation(
    document: &CanvasDocument,
    operation: GraphOperation,
    media_exists: impl Fn(&str) -> bool,
    catalog: Option<&ModelCatalog>,
    now: &str,
) -> Result<GraphApply, DesktopError> {
    let mut next = document.clone();
    let affected = match operation {
        GraphOperation::AddNode { mut node } => {
            if next.nodes.len() >= document::MAX_NODES {
                return Err(invalid_input("节点数量超过 500"));
            }
            if node.id.is_empty() {
                node.id = format!("{}-{}", node_type_slug(node.node_type), Uuid::new_v4());
            }
            if next.nodes.iter().any(|existing| existing.id == node.id) {
                return Err(invalid_input("节点 id 已存在"));
            }
            let id = node.id.clone();
            next.nodes.push(node);
            vec![id]
        }
        GraphOperation::PasteNodes { selection, x, y } => {
            if selection.nodes.is_empty()
                || selection.nodes.len() > document::MAX_NODES.saturating_sub(next.nodes.len())
                || selection.connections.len()
                    > document::MAX_CONNECTIONS.saturating_sub(next.connections.len())
                || !x.is_finite()
                || !y.is_finite()
            {
                return Err(invalid_input(
                    "粘贴需要有效坐标，且不能超过 500 个节点或 1000 条连线",
                ));
            }
            let mut source = document.clone();
            source.nodes = selection.nodes;
            source.connections = selection.connections;
            // Match main: copied nodes keep content/media, but lose batch identity.
            for node in &mut source.nodes {
                node.generation_batch_id = None;
                node.generation_batch_index = None;
            }
            document::validate_document(&source, catalog)
                .map_err(|_| invalid_input("复制的节点或内部连线无效"))?;
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for node in &source.nodes {
                let (width, height) = node_dimensions(node);
                min_x = min_x.min(node.x);
                min_y = min_y.min(node.y);
                max_x = max_x.max(node.x + width);
                max_y = max_y.max(node.y + height);
            }
            let dx = x - min_x - (max_x - min_x).max(1.0) / 2.0;
            let dy = y - min_y - (max_y - min_y).max(1.0) / 2.0;
            let mut ids = BTreeMap::new();
            let mut affected = Vec::new();
            for mut node in source.nodes {
                let id = format!("{}-{}", node_type_slug(node.node_type), Uuid::new_v4());
                ids.insert(node.id.clone(), id.clone());
                node.id = id.clone();
                // JavaScript Math.round ties toward +infinity, including negatives.
                node.x = (node.x + dx + 0.5).floor();
                node.y = (node.y + dy + 0.5).floor();
                next.nodes.push(node);
                affected.push(id);
            }
            for edge in source.connections {
                let (Some(from), Some(to)) = (ids.get(&edge.from), ids.get(&edge.to)) else {
                    return Err(invalid_input("复制的连线必须位于所选节点之间"));
                };
                if let Err(reason) = validate_connection(&next, from, to) {
                    return Err(invalid_input(connection_reason_text(reason)));
                }
                next.connections.push(CanvasConnection {
                    id: format!("connection-{}", Uuid::new_v4()),
                    from: from.clone(),
                    to: to.clone(),
                    extra: Default::default(),
                });
            }
            affected
        }
        GraphOperation::GroupImages { node_ids } => {
            let ids: BTreeSet<_> = node_ids.iter().cloned().collect();
            if ids.len() < 2 || ids.len() > document::MAX_NODES || ids.len() != node_ids.len() {
                return Err(invalid_input("请先选中至少 2 张图片，节点不能重复"));
            }
            let selected: Vec<_> = document
                .nodes
                .iter()
                .filter(|node| ids.contains(&node.id))
                .collect();
            if selected.len() != ids.len() {
                return Err(invalid_input("所选图片节点已不存在，请重新选择"));
            }
            if selected
                .iter()
                .any(|node| node.node_type != CanvasNodeType::Image)
            {
                return Err(invalid_input("只能将图片节点组成参考图文件夹"));
            }
            let mut names = Vec::new();
            let mut seen = BTreeSet::new();
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            );
            for node in &selected {
                let Some(file) = &node.image_file_name else {
                    return Err(invalid_input("请等待图片生成或导入完成后再组成文件夹"));
                };
                if matches!(
                    node.generation_status,
                    Some(
                        crate::api::CanvasGenerationStatus::Queued
                            | crate::api::CanvasGenerationStatus::Generating
                    )
                ) {
                    return Err(invalid_input("请等待图片生成完成后再组成文件夹"));
                }
                if seen.insert(file.clone()) {
                    names.push(file.clone());
                }
                let (width, height) = node_dimensions(node);
                min_x = min_x.min(node.x);
                min_y = min_y.min(node.y);
                max_x = max_x.max(node.x + width);
                max_y = max_y.max(node.y + height);
            }
            if names.len() < 2 {
                return Err(invalid_input("至少需要 2 张不同的图片才能组成文件夹"));
            }
            if names.len() > 50 {
                return Err(invalid_input("一个参考图文件夹最多包含 50 张图片"));
            }
            let mut targets = Vec::new();
            for edge in &document.connections {
                if ids.contains(&edge.from)
                    && document.nodes.iter().any(|node| {
                        node.id == edge.to
                            && matches!(
                                node.node_type,
                                CanvasNodeType::Generator
                                    | CanvasNodeType::Compositor
                                    | CanvasNodeType::Video
                            )
                    })
                    && !targets.contains(&edge.to)
                {
                    targets.push(edge.to.clone());
                }
            }
            let folder_id = format!("reference-folder-{}", Uuid::new_v4());
            let number = document
                .nodes
                .iter()
                .filter(|node| node.node_type == CanvasNodeType::ReferenceFolder)
                .count()
                + 1;
            let mut folder = document::empty_node(
                CanvasNodeType::ReferenceFolder,
                folder_id.clone(),
                format!("参考图文件夹 {number}"),
                (min_x + ((max_x - min_x).max(1.0) - 328.0) / 2.0 + 0.5).floor(),
                (min_y + ((max_y - min_y).max(1.0) - 372.0) / 2.0 + 0.5).floor(),
            );
            folder.subtitle = Some(format!("{} 张参考图", names.len()));
            folder.color = Some("#38bdf8".into());
            folder.image_file_names = Some(names);
            next.nodes.retain(|node| !ids.contains(&node.id));
            next.connections
                .retain(|edge| !ids.contains(&edge.from) && !ids.contains(&edge.to));
            next.nodes.push(folder);
            for to in targets {
                if let Err(reason) = validate_connection(&next, &folder_id, &to) {
                    return Err(invalid_input(connection_reason_text(reason)));
                }
                next.connections.push(CanvasConnection {
                    id: format!("connection-{}", Uuid::new_v4()),
                    from: folder_id.clone(),
                    to,
                    extra: Default::default(),
                });
            }
            vec![folder_id]
        }
        GraphOperation::ImportImagesIntoNode { node_id, images } => {
            if images.is_empty() || images.len() > 50 {
                return Err(invalid_input("每次导入需要 1 至 50 张图片"));
            }
            let Some(index) = next.nodes.iter().position(|node| node.id == node_id) else {
                return Err(invalid_input("图片节点不存在"));
            };
            let target = &next.nodes[index];
            if target.node_type != CanvasNodeType::Image
                || matches!(
                    target.generation_status,
                    Some(
                        crate::api::CanvasGenerationStatus::Queued
                            | crate::api::CanvasGenerationStatus::Generating
                    )
                )
            {
                return Err(invalid_input("目标必须是已停止生成的图片节点"));
            }
            for image in &images {
                if image.title.trim().is_empty()
                    || image.title.encode_utf16().count() > 200
                    || !matches!(
                        crate::media::validate_media_file_name(&image.file_name),
                        Ok(crate::media::MediaKind::Image)
                    )
                {
                    return Err(invalid_input("导入图片的名称或受管文件名无效"));
                }
                if !media_exists(&image.file_name) {
                    return Err(invalid_file("新增媒体引用不存在"));
                }
            }
            let count = images
                .len()
                .min(document::MAX_NODES.saturating_sub(next.nodes.len()) + 1);
            let (x, y) = (target.x, target.y);
            let mut affected = vec![node_id];
            for (offset, image) in images.into_iter().take(count).enumerate() {
                if offset == 0 {
                    let target = &mut next.nodes[index];
                    target.title = image.title;
                    target.subtitle = Some(String::from("本地参考图"));
                    target.image_file_name = Some(image.file_name);
                    target.generation_status = None;
                    target.generation_error = None;
                } else {
                    let id = format!("image-{}", Uuid::new_v4());
                    let mut node = document::empty_node(
                        CanvasNodeType::Image,
                        id.clone(),
                        image.title,
                        x,
                        y + offset as f64 * 330.0,
                    );
                    node.subtitle = Some(String::from("本地参考图"));
                    node.image_file_name = Some(image.file_name);
                    node.color = Some(String::from("#23c8ff"));
                    next.nodes.push(node);
                    affected.push(id);
                }
            }
            if next.nodes == document.nodes {
                return Ok(GraphApply {
                    document: next,
                    affected_node_ids: Vec::new(),
                    changed: false,
                });
            }
            affected
        }
        GraphOperation::UpdateNode { node_id, patch } => {
            let Some(node) = next.nodes.iter_mut().find(|node| node.id == node_id) else {
                return Err(invalid_input("节点不存在"));
            };
            let before = node.clone();
            apply_patch(node, patch);
            if *node == before {
                return Ok(GraphApply {
                    document: next,
                    affected_node_ids: Vec::new(),
                    changed: false,
                });
            }
            vec![node_id]
        }
        GraphOperation::MoveNode { node_id, x, y } => {
            let Some(node) = next.nodes.iter_mut().find(|node| node.id == node_id) else {
                return Err(invalid_input("节点不存在"));
            };
            if node.x == x && node.y == y {
                return Ok(GraphApply {
                    document: next,
                    affected_node_ids: Vec::new(),
                    changed: false,
                });
            }
            node.x = x;
            node.y = y;
            vec![node_id]
        }
        GraphOperation::MoveNodes { moves } => {
            if moves.is_empty() || moves.len() > MAX_MOVE_NODES {
                return Err(invalid_input("move_nodes 需要 1 到 500 个节点"));
            }
            // Validate the whole batch before mutating the candidate document:
            // duplicate ids, non-finite coordinates, unknown ids and unknown
            // fields (serde) all fail the operation without any side effect.
            let mut seen = BTreeSet::new();
            for movement in &moves {
                if !seen.insert(movement.node_id.as_str()) {
                    return Err(invalid_input("move_nodes 中节点 id 重复"));
                }
                if !movement.x.is_finite() || !movement.y.is_finite() {
                    return Err(invalid_input("move_nodes 坐标必须是有限值"));
                }
                if !next.nodes.iter().any(|node| node.id == movement.node_id) {
                    return Err(invalid_input("节点不存在"));
                }
            }
            let mut affected = Vec::new();
            for movement in &moves {
                let node = next
                    .nodes
                    .iter_mut()
                    .find(|node| node.id == movement.node_id)
                    .ok_or_else(|| invalid_input("节点不存在"))?;
                if node.x == movement.x && node.y == movement.y {
                    continue;
                }
                node.x = movement.x;
                node.y = movement.y;
                affected.push(movement.node_id.clone());
            }
            if affected.is_empty() {
                return Ok(GraphApply {
                    document: next,
                    affected_node_ids: Vec::new(),
                    changed: false,
                });
            }
            affected
        }
        GraphOperation::ResizeNode {
            node_id,
            width,
            height,
        } => {
            if width.is_none() && height.is_none() {
                return Err(invalid_input("resize 至少需要宽度或高度"));
            }
            let Some(node) = next.nodes.iter_mut().find(|node| node.id == node_id) else {
                return Err(invalid_input("节点不存在"));
            };
            // B6: materialize the candidate geometry first. An omitted axis
            // keeps the current value, so `width: Some(100)` on a 100-wide
            // node with `height: None` is a true no-op.
            let next_width = width.or(node.width);
            let next_height = height.or(node.height);
            if next_width == node.width && next_height == node.height {
                return Ok(GraphApply {
                    document: next,
                    affected_node_ids: Vec::new(),
                    changed: false,
                });
            }
            node.width = next_width;
            node.height = next_height;
            vec![node_id]
        }
        GraphOperation::DeleteNodes { node_ids } => {
            if node_ids.len() > document::MAX_NODES {
                return Err(invalid_input("delete_nodes 超过 500 项"));
            }
            let ids: BTreeSet<String> = node_ids.into_iter().collect();
            let existing: Vec<String> = next
                .nodes
                .iter()
                .filter(|node| ids.contains(&node.id))
                .map(|node| node.id.clone())
                .collect();
            if existing.is_empty() {
                return Ok(GraphApply {
                    document: next,
                    affected_node_ids: Vec::new(),
                    changed: false,
                });
            }
            next.nodes.retain(|node| !ids.contains(&node.id));
            next.connections
                .retain(|edge| !ids.contains(&edge.from) && !ids.contains(&edge.to));
            existing
        }
        GraphOperation::Connect { from, to } => {
            if next.connections.len() >= document::MAX_CONNECTIONS {
                return Err(invalid_input("连线数量超过 1000"));
            }
            if let Err(reason) = validate_connection(&next, &from, &to) {
                return Err(invalid_input(connection_reason_text(reason)));
            }
            let id = format!("connection-{}", Uuid::new_v4());
            next.connections.push(CanvasConnection {
                id,
                from: from.clone(),
                to: to.clone(),
                extra: Default::default(),
            });
            vec![from, to]
        }
        GraphOperation::Disconnect { connection_id } => {
            let before = next.connections.len();
            next.connections.retain(|edge| edge.id != connection_id);
            if next.connections.len() == before {
                return Ok(GraphApply {
                    document: next,
                    affected_node_ids: Vec::new(),
                    changed: false,
                });
            }
            Vec::new()
        }
        GraphOperation::SetViewport { viewport } => {
            if next.viewport.x == viewport.x
                && next.viewport.y == viewport.y
                && next.viewport.zoom == viewport.zoom
            {
                return Ok(GraphApply {
                    document: next,
                    affected_node_ids: Vec::new(),
                    changed: false,
                });
            }
            // B4: only the geometry is a graph mutation. Extra fields already
            // on the stored viewport (D3 passthrough) must survive, and the
            // request's own `extra` never overwrites them.
            next.viewport.x = viewport.x;
            next.viewport.y = viewport.y;
            next.viewport.zoom = viewport.zoom;
            Vec::new()
        }
    };

    document::validate_document(&next, catalog).map_err(|error| {
        // B8: the state was built from this request, so a validation failure is
        // an invalid argument, not a malformed file. `INVALID_FILE` stays for
        // file parsing and for a genuinely missing new media reference below.
        if error.code() == ErrorCode::InvalidFile {
            DesktopError::new(ErrorCode::InvalidInput, error.detail(), error.message())
        } else {
            error
        }
    })?;
    check_new_media_references(document, &next, media_exists)?;
    next.updated_at = now.to_string();
    Ok(GraphApply {
        document: next,
        affected_node_ids: affected,
        changed: true,
    })
}

fn node_dimensions(node: &CanvasNode) -> (f64, f64) {
    let (width, height) = match node.node_type {
        CanvasNodeType::Prompt => (272.0, 199.0),
        CanvasNodeType::Storyboard => (360.0, 500.0),
        CanvasNodeType::ShotList => (380.0, 500.0),
        CanvasNodeType::Generator => (272.0, 282.0),
        CanvasNodeType::Compositor => (292.0, 370.0),
        CanvasNodeType::Image => (292.0, 293.0),
        CanvasNodeType::LayerSplit => (430.0, 580.0),
        CanvasNodeType::ReferenceFolder => (
            328.0,
            if node.collapsed == Some(true) {
                98.0
            } else {
                372.0
            },
        ),
        CanvasNodeType::Note => (272.0, 162.0),
        CanvasNodeType::Chat => (272.0, 400.0),
        CanvasNodeType::Video => (310.0, 438.0),
        CanvasNodeType::VideoReference => (340.0, 370.0),
        CanvasNodeType::Audio => (310.0, 370.0),
    };
    (node.width.unwrap_or(width), node.height.unwrap_or(height))
}

fn apply_patch(node: &mut CanvasNode, patch: NodePatch) {
    if let Some(title) = patch.title {
        node.title = title;
    }
    apply_patch_value(&mut node.subtitle, patch.subtitle);
    if let Some(x) = patch.x {
        node.x = x;
    }
    if let Some(y) = patch.y {
        node.y = y;
    }
    if let Some(width) = patch.width {
        node.width = Some(width);
    }
    if let Some(height) = patch.height {
        node.height = Some(height);
    }
    apply_patch_value(&mut node.color, patch.color);
    apply_patch_value(&mut node.model_key, patch.model_key);
    apply_patch_value(&mut node.image_size, patch.image_size);
    if let Some(count) = patch.generation_count {
        node.generation_count = Some(count);
    }
    apply_patch_value(&mut node.generation_status, patch.generation_status);
    apply_patch_value(&mut node.image_file_name, patch.image_file_name);
    apply_patch_value(&mut node.image_file_names, patch.image_file_names);
    apply_patch_value(
        &mut node.image_layer_source_file_name,
        patch.image_layer_source_file_name,
    );
    apply_patch_value(&mut node.image_layers, patch.image_layers);
    apply_patch_value(&mut node.collapsed, patch.collapsed);
    apply_patch_value(&mut node.workflow_status, patch.workflow_status);
    apply_patch_value(&mut node.chat_messages, patch.chat_messages);
    apply_patch_value(&mut node.storyboard_shot_count, patch.storyboard_shot_count);
    apply_patch_value(&mut node.storyboard_shots, patch.storyboard_shots);
    apply_patch_value(&mut node.video_file_name, patch.video_file_name);
    apply_patch_value(&mut node.video_analysis_prompt, patch.video_analysis_prompt);
    apply_patch_value(&mut node.video_prompt_id, patch.video_prompt_id);
    apply_patch_value(&mut node.video_duration, patch.video_duration);
    apply_patch_value(&mut node.video_resolution, patch.video_resolution);
    apply_patch_value(&mut node.video_ratio, patch.video_ratio);
    apply_patch_value(&mut node.audio_file_name, patch.audio_file_name);
    apply_patch_value(&mut node.audio_voice_id, patch.audio_voice_id);
    apply_patch_value(&mut node.audio_speed, patch.audio_speed);
    apply_patch_value(&mut node.audio_pitch, patch.audio_pitch);
    apply_patch_value(&mut node.audio_emotion, patch.audio_emotion);
}

fn apply_patch_value<T>(target: &mut Option<T>, patch: Patch<T>) {
    match patch {
        Patch::Unchanged => {}
        Patch::Clear => *target = None,
        Patch::Set(value) => *target = Some(value),
    }
}

/// B7: only *changed* media references may reuse an existing missing-media
/// exemption from the loaded document. New nodes and new/changed fields must
/// point at a file that exists.
fn check_new_media_references(
    old: &CanvasDocument,
    new: &CanvasDocument,
    exists: impl Fn(&str) -> bool,
) -> Result<(), DesktopError> {
    for node in &new.nodes {
        let old_node = old.nodes.iter().find(|candidate| candidate.id == node.id);
        for file_name in new_media_refs_of_node(old_node, node) {
            if !exists(&file_name) {
                return Err(invalid_file("新增媒体引用不存在"));
            }
        }
    }
    Ok(())
}

fn new_media_refs_of_node(old: Option<&CanvasNode>, new: &CanvasNode) -> Vec<String> {
    let mut names = Vec::new();
    push_changed_scalar(
        &mut names,
        old.and_then(|node| node.image_file_name.as_deref()),
        new.image_file_name.as_deref(),
    );
    push_added_list_values(
        &mut names,
        old.and_then(|node| node.image_file_names.as_deref()),
        new.image_file_names.as_deref(),
    );
    push_changed_scalar(
        &mut names,
        old.and_then(|node| node.image_layer_source_file_name.as_deref()),
        new.image_layer_source_file_name.as_deref(),
    );
    push_changed_scalar(
        &mut names,
        old.and_then(|node| node.video_file_name.as_deref()),
        new.video_file_name.as_deref(),
    );
    push_changed_scalar(
        &mut names,
        old.and_then(|node| node.audio_file_name.as_deref()),
        new.audio_file_name.as_deref(),
    );
    names
}

fn push_changed_scalar(names: &mut Vec<String>, old: Option<&str>, new: Option<&str>) {
    if let Some(name) = new
        && old != Some(name)
    {
        names.push(name.to_string());
    }
}

/// A list reference is exempt only for values that were already present the
/// same number of times. Appended entries (including a duplicated missing
/// name) must be validated as new references.
fn push_added_list_values(names: &mut Vec<String>, old: Option<&[String]>, new: Option<&[String]>) {
    let Some(new_values) = new else {
        return;
    };
    let mut old_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for value in old.unwrap_or_default() {
        *old_counts.entry(value.as_str()).or_default() += 1;
    }
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for value in new_values {
        if let Some(count) = old_counts.get_mut(value.as_str())
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        if seen.insert(value.as_str()) {
            names.push(value.clone());
        }
    }
}

fn find_node<'a>(document: &'a CanvasDocument, id: &str) -> Option<&'a CanvasNode> {
    document.nodes.iter().find(|node| node.id == id)
}

fn has_path(document: &CanvasDocument, from: &str, to: &str) -> bool {
    let mut stack = vec![from];
    let mut seen = BTreeSet::new();
    while let Some(current) = stack.pop() {
        if current == to {
            return true;
        }
        if !seen.insert(current) {
            continue;
        }
        for edge in &document.connections {
            if edge.from == current {
                stack.push(edge.to.as_str());
            }
        }
    }
    false
}

fn allowed_target(node_type: CanvasNodeType) -> &'static [CanvasNodeType] {
    match node_type {
        CanvasNodeType::Prompt => &[
            CanvasNodeType::Generator,
            CanvasNodeType::Compositor,
            CanvasNodeType::Image,
            CanvasNodeType::Chat,
            CanvasNodeType::Video,
            CanvasNodeType::Audio,
            CanvasNodeType::Storyboard,
        ],
        CanvasNodeType::Storyboard => &[CanvasNodeType::ShotList],
        CanvasNodeType::ShotList => &[
            CanvasNodeType::Generator,
            CanvasNodeType::Video,
            CanvasNodeType::Audio,
        ],
        CanvasNodeType::Generator | CanvasNodeType::Compositor => &[CanvasNodeType::Image],
        CanvasNodeType::Image => &[
            CanvasNodeType::Generator,
            CanvasNodeType::Compositor,
            CanvasNodeType::LayerSplit,
            CanvasNodeType::ReferenceFolder,
            CanvasNodeType::Video,
        ],
        CanvasNodeType::LayerSplit => &[CanvasNodeType::Image],
        CanvasNodeType::ReferenceFolder => &[
            CanvasNodeType::Generator,
            CanvasNodeType::Compositor,
            CanvasNodeType::Video,
        ],
        CanvasNodeType::Note => &[],
        CanvasNodeType::Chat => &[
            CanvasNodeType::Prompt,
            CanvasNodeType::Generator,
            CanvasNodeType::Audio,
            CanvasNodeType::Storyboard,
        ],
        CanvasNodeType::Video => &[CanvasNodeType::Image],
        CanvasNodeType::VideoReference => &[CanvasNodeType::Prompt],
        CanvasNodeType::Audio => &[],
    }
}

fn connection_reason_text(reason: ConnectionReason) -> &'static str {
    match reason {
        ConnectionReason::SelfLoop => "节点不能连接到自身",
        ConnectionReason::NodeMissing => "连接节点不存在",
        ConnectionReason::TypeNotAllowed => "节点类型不允许连接",
        ConnectionReason::ImageNotReady => "图片生成或导入完成后才能作为参考图连接",
        ConnectionReason::LayerSplitHasSource => "一个图层拆分节点只能连接一张源图片",
        ConnectionReason::DuplicateEdge => "这两个节点已经连接",
        ConnectionReason::Cycle => "连接会形成循环",
        ConnectionReason::NodeLimit => "节点数量超过 500",
        ConnectionReason::ConnectionLimit => "连线数量超过 1000",
        ConnectionReason::NodeIdDuplicate => "节点 id 已存在",
        ConnectionReason::UnknownNodeType => "未知节点类型",
    }
}

fn node_type_slug(node_type: CanvasNodeType) -> &'static str {
    match node_type {
        CanvasNodeType::Prompt => "prompt",
        CanvasNodeType::Storyboard => "storyboard",
        CanvasNodeType::ShotList => "shot-list",
        CanvasNodeType::Generator => "generator",
        CanvasNodeType::Compositor => "compositor",
        CanvasNodeType::Image => "image",
        CanvasNodeType::LayerSplit => "layer-split",
        CanvasNodeType::ReferenceFolder => "reference-folder",
        CanvasNodeType::Note => "note",
        CanvasNodeType::Chat => "chat",
        CanvasNodeType::Video => "video",
        CanvasNodeType::VideoReference => "video-reference",
        CanvasNodeType::Audio => "audio",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn imported_image(index: u8) -> crate::api::ImportedImage {
        crate::api::ImportedImage {
            file_name: format!("{index:08x}-0000-4000-8000-000000000000.png"),
            title: format!("图片 {index}"),
        }
    }

    #[test]
    fn image_import_keeps_target_fields_and_edges_and_places_other_images_below() {
        let mut image = node(CanvasNodeType::Image, "i");
        image.x = -12.5;
        image.y = 11.25;
        image.width = Some(380.0);
        image.height = Some(310.0);
        image.color = Some("#ffaa77".into());
        image.image_file_name = Some(imported_image(9).file_name);
        image.generation_status = Some(crate::api::CanvasGenerationStatus::Failed);
        image.generation_error = Some("old failure".into());
        image
            .extra
            .insert("future".into(), serde_json::json!({"keep":true}));
        let mut doc = document(vec![image, node(CanvasNodeType::Generator, "g")]);
        doc.connections.push(CanvasConnection {
            id: "i-g".into(),
            from: "i".into(),
            to: "g".into(),
            extra: Default::default(),
        });
        let original = doc.clone();
        let result = apply_operation(
            &doc,
            GraphOperation::ImportImagesIntoNode {
                node_id: "i".into(),
                images: vec![imported_image(0), imported_image(1), imported_image(2)],
            },
            |_| true,
            None,
            "new",
        )
        .unwrap();
        assert!(result.changed);
        assert_eq!(result.affected_node_ids.len(), 3);
        assert_eq!(result.affected_node_ids[0], "i");
        let mut expected = original.nodes[0].clone();
        expected.title = "图片 0".into();
        expected.subtitle = Some("本地参考图".into());
        expected.image_file_name = Some(imported_image(0).file_name);
        expected.generation_status = None;
        expected.generation_error = None;
        assert_eq!(result.document.nodes[0], expected);
        assert_eq!(result.document.nodes[1], original.nodes[1]);
        assert_eq!(result.document.connections, original.connections);
        assert_eq!(result.document.viewport, original.viewport);
        for (offset, image) in result.document.nodes[2..].iter().enumerate() {
            assert_eq!(
                (image.x, image.y),
                (-12.5, 11.25 + (offset + 1) as f64 * 330.0)
            );
            assert_eq!(image.width, None);
            assert_eq!(image.height, None);
            assert_eq!(image.color.as_deref(), Some("#23c8ff"));
            assert_eq!(
                image.image_file_name,
                Some(imported_image(offset as u8 + 1).file_name)
            );
            assert!(image.id.starts_with("image-"));
            assert_eq!(image.subtitle.as_deref(), Some("本地参考图"));
            assert_eq!(image.generation_status, None);
        }
        let noop = apply_operation(
            &result.document,
            GraphOperation::ImportImagesIntoNode {
                node_id: "i".into(),
                images: vec![imported_image(0)],
            },
            |_| true,
            None,
            "later",
        )
        .unwrap();
        assert!(!noop.changed);
        assert_eq!(noop.document, result.document);
        assert_eq!(doc, original);
    }

    #[test]
    fn image_import_rejects_bad_metadata_missing_media_and_invalid_geometry_atomically() {
        let doc = document(vec![
            node(CanvasNodeType::Image, "i"),
            node(CanvasNodeType::Note, "n"),
        ]);
        let mut bad_name = imported_image(0);
        bad_name.file_name = "../source.png".into();
        let mut wrong_kind = imported_image(0);
        wrong_kind.file_name = wrong_kind.file_name.replace("png", "mp4");
        let mut bad_title = imported_image(0);
        bad_title.title = "x".repeat(201);
        let mut empty_title = imported_image(0);
        empty_title.title = " ".into();
        for (target, images) in [
            ("i", vec![]),
            ("i", vec![imported_image(0); 51]),
            ("missing", vec![imported_image(0)]),
            ("n", vec![imported_image(0)]),
            ("i", vec![bad_name]),
            ("i", vec![wrong_kind]),
            ("i", vec![bad_title]),
            ("i", vec![empty_title]),
        ] {
            assert!(
                apply_operation(
                    &doc,
                    GraphOperation::ImportImagesIntoNode {
                        node_id: target.into(),
                        images
                    },
                    |_| true,
                    None,
                    "new"
                )
                .is_err()
            );
        }
        assert!(
            apply_operation(
                &doc,
                GraphOperation::ImportImagesIntoNode {
                    node_id: "i".into(),
                    images: vec![imported_image(0), imported_image(1)]
                },
                |name| name == imported_image(0).file_name,
                None,
                "new"
            )
            .is_err()
        );
        for status in [
            crate::api::CanvasGenerationStatus::Queued,
            crate::api::CanvasGenerationStatus::Generating,
        ] {
            let mut busy = doc.clone();
            busy.nodes[0].generation_status = Some(status);
            assert!(
                apply_operation(
                    &busy,
                    GraphOperation::ImportImagesIntoNode {
                        node_id: "i".into(),
                        images: vec![imported_image(0)]
                    },
                    |_| true,
                    None,
                    "new"
                )
                .is_err()
            );
        }
        let mut edge = doc.clone();
        edge.nodes[0].y = 10_000_000.0;
        assert!(
            apply_operation(
                &edge,
                GraphOperation::ImportImagesIntoNode {
                    node_id: "i".into(),
                    images: vec![imported_image(0), imported_image(1)]
                },
                |_| true,
                None,
                "new"
            )
            .is_err()
        );
        assert_eq!(doc.nodes.len(), 2);
        assert_eq!(doc.nodes[0].image_file_name, None);
        let json = serde_json::json!({"kind":"import_images_into_node","nodeId":"i","images":[{"fileName":imported_image(0).file_name,"title":"image","sourcePath":"/unsafe/path"}]});
        assert!(serde_json::from_value::<GraphOperation>(json).is_err());
    }

    #[test]
    fn image_import_respects_five_hundred_nodes_while_reusing_the_target() {
        let mut doc = document(vec![node(CanvasNodeType::Image, "i")]);
        for i in 1..499 {
            doc.nodes.push(node(CanvasNodeType::Note, &format!("n{i}")));
        }
        let imported = apply_operation(
            &doc,
            GraphOperation::ImportImagesIntoNode {
                node_id: "i".into(),
                images: (0..50).map(imported_image).collect(),
            },
            |_| true,
            None,
            "new",
        )
        .unwrap();
        assert_eq!(imported.document.nodes.len(), 500);
        assert_eq!(imported.affected_node_ids.len(), 2);
        assert_eq!(
            imported.document.nodes.last().unwrap().image_file_name,
            Some(imported_image(1).file_name)
        );
        let full = apply_operation(
            &imported.document,
            GraphOperation::ImportImagesIntoNode {
                node_id: "i".into(),
                images: vec![imported_image(2), imported_image(3)],
            },
            |_| true,
            None,
            "later",
        )
        .unwrap();
        assert_eq!(full.document.nodes.len(), 500);
        assert_eq!(full.affected_node_ids, vec!["i"]);
        assert_eq!(
            full.document.nodes[0].image_file_name,
            Some(imported_image(2).file_name)
        );
    }

    #[test]
    fn grouping_replaces_images_in_document_order_and_rewires_only_supported_targets() {
        let mut images = Vec::new();
        for (id, x, y, file) in [
            ("a", 0.0, 0.0, "a.png"),
            ("b", 400.0, 50.0, "b.png"),
            ("c", 800.0, 100.0, "a.png"),
        ] {
            let mut image = node(CanvasNodeType::Image, id);
            image.x = x;
            image.y = y;
            image.image_file_name = Some(file.into());
            images.push(image);
        }
        let mut doc = document(images);
        for (id, kind) in [
            ("p", CanvasNodeType::Prompt),
            ("g", CanvasNodeType::Generator),
            ("comp", CanvasNodeType::Compositor),
            ("v", CanvasNodeType::Video),
            ("split", CanvasNodeType::LayerSplit),
            ("old", CanvasNodeType::ReferenceFolder),
        ] {
            doc.nodes.push(node(kind, id));
        }
        for (id, from, to) in [
            ("input", "p", "a"),
            ("g1", "a", "g"),
            ("g2", "b", "g"),
            ("comp1", "b", "comp"),
            ("v1", "c", "v"),
            ("split1", "a", "split"),
            ("keep", "p", "g"),
        ] {
            doc.connections.push(CanvasConnection {
                id: id.into(),
                from: from.into(),
                to: to.into(),
                extra: Default::default(),
            });
        }
        let original = doc.clone();
        let grouped = apply_operation(
            &doc,
            GraphOperation::GroupImages {
                node_ids: vec!["c".into(), "a".into(), "b".into()],
            },
            |_| true,
            None,
            "2026-12-09T00:00:00.000Z",
        )
        .unwrap();
        let folder = grouped.document.nodes.last().unwrap();
        assert_eq!(folder.node_type, CanvasNodeType::ReferenceFolder);
        assert_eq!(folder.title, "参考图文件夹 2");
        assert_eq!(folder.subtitle.as_deref(), Some("2 张参考图"));
        assert_eq!(
            folder.image_file_names,
            Some(vec!["a.png".into(), "b.png".into()])
        );
        assert_eq!((folder.x, folder.y), (382.0, 11.0));
        assert_eq!(folder.color.as_deref(), Some("#38bdf8"));
        assert_eq!(grouped.affected_node_ids, vec![folder.id.clone()]);
        assert!(
            grouped
                .document
                .nodes
                .iter()
                .all(|node| !["a", "b", "c"].contains(&node.id.as_str()))
        );
        assert_eq!(grouped.document.connections.len(), 4);
        assert_eq!(grouped.document.connections[0], doc.connections[6]);
        assert_eq!(
            grouped
                .document
                .connections
                .iter()
                .skip(1)
                .map(|edge| edge.to.as_str())
                .collect::<Vec<_>>(),
            vec!["g", "comp", "v"]
        );
        assert!(
            grouped
                .document
                .connections
                .iter()
                .skip(1)
                .all(|edge| edge.from == folder.id)
        );
        assert_eq!(grouped.document.viewport, doc.viewport);
        assert_eq!(doc, original);
    }

    #[test]
    fn grouping_rejects_invalid_selection_limits_pending_and_missing_media_atomically() {
        let mut a = node(CanvasNodeType::Image, "a");
        a.image_file_name = Some("a.png".into());
        let mut b = node(CanvasNodeType::Image, "b");
        b.image_file_name = Some("b.png".into());
        let valid = document(vec![a.clone(), b.clone()]);
        for ids in [
            vec![],
            vec!["a".into()],
            vec!["a".into(), "a".into()],
            vec!["a".into(), "unknown".into()],
        ] {
            assert!(
                apply_operation(
                    &valid,
                    GraphOperation::GroupImages { node_ids: ids },
                    |_| true,
                    None,
                    "now"
                )
                .is_err()
            );
        }
        for kind in 0..5 {
            let mut doc = valid.clone();
            match kind {
                0 => doc.nodes[1].node_type = CanvasNodeType::Note,
                1 => doc.nodes[1].image_file_name = None,
                2 => doc.nodes[1].image_file_name = Some("a.png".into()),
                3 => {
                    doc.nodes[1].generation_status =
                        Some(crate::api::CanvasGenerationStatus::Generating)
                }
                _ => {
                    doc.nodes = (0..51)
                        .map(|i| {
                            let mut n = a.clone();
                            n.id = format!("i{i}");
                            n.image_file_name = Some(format!("i{i}.png"));
                            n
                        })
                        .collect();
                }
            }
            let original = doc.clone();
            assert!(
                apply_operation(
                    &doc,
                    GraphOperation::GroupImages {
                        node_ids: doc.nodes.iter().map(|node| node.id.clone()).collect()
                    },
                    |_| true,
                    None,
                    "now"
                )
                .is_err()
            );
            assert_eq!(doc, original);
        }
        assert!(
            apply_operation(
                &valid,
                GraphOperation::GroupImages {
                    node_ids: vec!["a".into(), "b".into()]
                },
                |_| false,
                None,
                "now"
            )
            .is_err()
        );
        let mut boundary = valid.clone();
        boundary.nodes = (0..50)
            .map(|i| {
                let mut n = a.clone();
                n.id = format!("i{i}");
                n.image_file_name = Some(format!("i{i}.png"));
                n
            })
            .collect();
        assert!(
            apply_operation(
                &boundary,
                GraphOperation::GroupImages {
                    node_ids: boundary.nodes.iter().map(|n| n.id.clone()).collect()
                },
                |_| true,
                None,
                "2026-12-09T00:00:00.000Z"
            )
            .is_ok()
        );
    }

    #[test]
    fn paste_centers_custom_dimensions_and_collapsed_folders_with_js_rounding() {
        let mut folder = node(CanvasNodeType::ReferenceFolder, "folder");
        folder.x = 0.0;
        folder.y = 0.0;
        folder.collapsed = Some(true);
        let mut note = node(CanvasNodeType::Note, "note");
        note.x = 100.0;
        note.y = 0.0;
        note.width = Some(273.0);
        note.height = Some(163.0);
        let target = document(vec![]);
        let pasted = apply_operation(
            &target,
            GraphOperation::PasteNodes {
                selection: crate::api::GraphSelection {
                    marker: "test".into(),
                    nodes: vec![folder, note],
                    connections: vec![],
                },
                x: 0.0,
                y: 0.0,
            },
            |_| true,
            None,
            "2026-12-09T00:00:00.000Z",
        )
        .unwrap();
        assert_eq!(
            (pasted.document.nodes[0].x, pasted.document.nodes[0].y),
            (-186.0, -81.0)
        );
        assert_eq!(
            (pasted.document.nodes[1].x, pasted.document.nodes[1].y),
            (-86.0, -81.0)
        );
        assert_eq!(pasted.document.nodes[0].height, None);
        assert_eq!(pasted.document.nodes[0].collapsed, Some(true));
        // A collapsed folder alone centers using 98px, not its expanded 372px.
        let folder = pasted.document.nodes[0].clone();
        let single = apply_operation(
            &target,
            GraphOperation::PasteNodes {
                selection: crate::api::GraphSelection {
                    marker: "test".into(),
                    nodes: vec![folder],
                    connections: vec![],
                },
                x: 0.0,
                y: 0.0,
            },
            |_| true,
            None,
            "2026-12-09T00:00:00.000Z",
        )
        .unwrap();
        assert_eq!(
            (single.document.nodes[0].x, single.document.nodes[0].y),
            (-164.0, -49.0)
        );
    }

    #[test]
    fn video_reference_connects_only_to_prompt_and_keeps_analysis_when_patched() {
        let parsed = document::parse_document(
            include_bytes!("../tests/fixtures/main-v0.0.10-canvas.json"),
            None,
            None,
            "now",
        )
        .unwrap();
        let mut doc = parsed.document;
        doc.connections.clear();
        assert_eq!(
            validate_connection(&doc, "main-video-reference", "main-prompt"),
            Ok(())
        );
        for target in doc.nodes.iter().filter(|node| {
            !matches!(
                node.node_type,
                CanvasNodeType::Prompt | CanvasNodeType::VideoReference
            )
        }) {
            assert_eq!(
                validate_connection(&doc, "main-video-reference", &target.id),
                Err(ConnectionReason::TypeNotAllowed)
            );
        }
        let changed = apply_operation(
            &doc,
            GraphOperation::UpdateNode {
                node_id: "main-video-reference".into(),
                patch: NodePatch {
                    video_analysis_prompt: Patch::Set("新镜头提示词".into()),
                    ..Default::default()
                },
            },
            |_| true,
            None,
            "later",
        )
        .unwrap();
        let reference = changed
            .document
            .nodes
            .iter()
            .find(|node| node.id == "main-video-reference")
            .unwrap();
        assert_eq!(
            reference.video_analysis_prompt.as_deref(),
            Some("新镜头提示词")
        );
        assert_eq!(
            reference.video_file_name.as_deref(),
            Some("main-reference.webm")
        );
        assert_eq!(reference.extra["futureNode"]["kept"], true);
        let cleared = apply_operation(
            &changed.document,
            GraphOperation::UpdateNode {
                node_id: reference.id.clone(),
                patch: NodePatch {
                    video_analysis_prompt: Patch::Clear,
                    ..Default::default()
                },
            },
            |_| true,
            None,
            "later",
        )
        .unwrap();
        assert!(
            cleared
                .document
                .nodes
                .iter()
                .find(|node| node.id == reference.id)
                .unwrap()
                .video_analysis_prompt
                .is_none()
        );
    }
    use crate::api::{CanvasViewport, NodeMove};
    use std::collections::BTreeMap;

    fn node(kind: CanvasNodeType, id: &str) -> CanvasNode {
        CanvasNode {
            node_type: kind,
            id: id.into(),
            title: id.into(),
            subtitle: None,
            x: 0.0,
            y: 0.0,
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

    fn document(nodes: Vec<CanvasNode>) -> CanvasDocument {
        CanvasDocument {
            version: 1,
            id: "33333333-3333-4333-8333-333333333333".into(),
            name: "graph".into(),
            nodes,
            connections: Vec::new(),
            viewport: CanvasViewport {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
                extra: BTreeMap::new(),
            },
            updated_at: "old".into(),
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn rejects_self_missing_type_duplicate_layer_and_cycle() {
        let mut doc = document(vec![
            node(CanvasNodeType::Prompt, "p"),
            node(CanvasNodeType::Generator, "g"),
            node(CanvasNodeType::Image, "i"),
        ]);
        assert_eq!(
            validate_connection(&doc, "p", "p"),
            Err(ConnectionReason::SelfLoop)
        );
        assert_eq!(
            validate_connection(&doc, "p", "missing"),
            Err(ConnectionReason::NodeMissing)
        );
        assert_eq!(
            validate_connection(&doc, "i", "p"),
            Err(ConnectionReason::TypeNotAllowed)
        );
        doc.connections.push(CanvasConnection {
            id: "c1".into(),
            from: "p".into(),
            to: "g".into(),
            extra: BTreeMap::new(),
        });
        assert_eq!(
            validate_connection(&doc, "p", "g"),
            Err(ConnectionReason::DuplicateEdge)
        );
        doc.connections[0].from = "g".into();
        doc.connections[0].to = "p".into();
        assert_eq!(
            validate_connection(&doc, "p", "g"),
            Err(ConnectionReason::Cycle)
        );
    }

    #[test]
    fn applies_operations_and_reports_noops() {
        let doc = document(vec![
            node(CanvasNodeType::Note, "n"),
            node(CanvasNodeType::Note, "m"),
        ]);
        let applied = apply_operation(
            &doc,
            GraphOperation::MoveNode {
                node_id: "n".into(),
                x: 10.0,
                y: 20.0,
            },
            |_| false,
            None,
            "now",
        )
        .unwrap();
        assert_eq!(applied.document.nodes[0].x, 10.0);
        assert_eq!(applied.affected_node_ids, vec!["n"]);
        assert_eq!(applied.document.updated_at, "now");

        let noop = apply_operation(
            &applied.document,
            GraphOperation::MoveNode {
                node_id: "n".into(),
                x: 10.0,
                y: 20.0,
            },
            |_| false,
            None,
            "later",
        )
        .unwrap();
        assert!(noop.affected_node_ids.is_empty());
        assert_eq!(noop.document.updated_at, "now");
    }

    #[test]
    fn add_node_without_id_gets_a_type_uuid() {
        let doc = document(vec![]);
        let node: CanvasNode = serde_json::from_value(serde_json::json!({
            "type":"note","title":"no id","x":0,"y":0
        }))
        .unwrap();
        assert!(node.id.is_empty());
        let applied = apply_operation(
            &doc,
            GraphOperation::AddNode { node },
            |_| false,
            None,
            "now",
        )
        .unwrap();
        assert!(applied.document.nodes[0].id.starts_with("note-"));
        assert!(applied.changed);
    }

    #[test]
    fn deletes_nodes_and_connections() {
        let mut doc = document(vec![
            node(CanvasNodeType::Prompt, "p"),
            node(CanvasNodeType::Generator, "g"),
        ]);
        doc.connections.push(CanvasConnection {
            id: "c".into(),
            from: "p".into(),
            to: "g".into(),
            extra: BTreeMap::new(),
        });
        let applied = apply_operation(
            &doc,
            GraphOperation::DeleteNodes {
                node_ids: vec!["p".into(), "p".into(), "missing".into()],
            },
            |_| false,
            None,
            "now",
        )
        .unwrap();
        assert_eq!(applied.affected_node_ids, vec!["p"]);
        assert_eq!(applied.document.nodes.len(), 1);
        assert!(applied.document.connections.is_empty());
    }
    #[test]
    fn viewport_edit_keeps_existing_extra_and_ignores_request_extra() {
        let mut doc = document(vec![]);
        doc.viewport
            .extra
            .insert("mustKeep".into(), serde_json::json!({"x":7}));
        let mut requested = doc.viewport.clone();
        requested.x = 1.0;
        requested
            .extra
            .insert("mustNotWin".into(), serde_json::json!(1));
        let applied = apply_operation(
            &doc,
            GraphOperation::SetViewport {
                viewport: requested,
            },
            |_| false,
            None,
            "now",
        )
        .unwrap();
        assert_eq!(applied.document.viewport.x, 1.0);
        assert_eq!(
            applied.document.viewport.extra.get("mustKeep"),
            Some(&serde_json::json!({"x":7}))
        );
        assert!(!applied.document.viewport.extra.contains_key("mustNotWin"));
    }

    #[test]
    fn resize_with_one_omitted_axis_keeps_geometry_noop() {
        let mut resizable = node(CanvasNodeType::Image, "i");
        resizable.width = Some(100.0);
        resizable.height = Some(100.0);
        let doc = document(vec![resizable]);
        let noop = apply_operation(
            &doc,
            GraphOperation::ResizeNode {
                node_id: "i".into(),
                width: Some(100.0),
                height: None,
            },
            |_| false,
            None,
            "now",
        )
        .unwrap();
        assert!(!noop.changed);
        assert!(noop.affected_node_ids.is_empty());
        assert_eq!(noop.document.updated_at, "old");
        assert_eq!(noop.document.nodes[0].height, Some(100.0));

        let changed = apply_operation(
            &doc,
            GraphOperation::ResizeNode {
                node_id: "i".into(),
                width: None,
                height: Some(120.0),
            },
            |_| false,
            None,
            "now",
        )
        .unwrap();
        assert!(changed.changed);
        assert_eq!(changed.document.nodes[0].width, Some(100.0));
        assert_eq!(changed.document.nodes[0].height, Some(120.0));
    }

    #[test]
    fn missing_media_is_only_exempt_when_the_reference_is_unchanged() {
        let mut existing = node(CanvasNodeType::Image, "old");
        existing.image_file_name = Some("missing.png".into());
        existing.image_file_names = Some(vec!["missing.png".into()]);
        let doc = document(vec![existing]);

        let untouched = apply_operation(
            &doc,
            GraphOperation::UpdateNode {
                node_id: "old".into(),
                patch: NodePatch {
                    title: Some("renamed".into()),
                    ..NodePatch::default()
                },
            },
            |_| false,
            None,
            "now",
        )
        .unwrap();
        assert!(untouched.changed);
        assert_eq!(
            untouched.document.nodes[0].image_file_name.as_deref(),
            Some("missing.png")
        );

        let mut fresh = node(CanvasNodeType::Image, "new");
        fresh.image_file_name = Some("missing.png".into());
        let error = apply_operation(
            &doc,
            GraphOperation::AddNode { node: fresh },
            |_| false,
            None,
            "now",
        )
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidFile);

        let appended = apply_operation(
            &doc,
            GraphOperation::UpdateNode {
                node_id: "old".into(),
                patch: NodePatch {
                    image_file_names: Patch::Set(vec!["missing.png".into(), "missing.png".into()]),
                    ..NodePatch::default()
                },
            },
            |_| false,
            None,
            "now",
        )
        .unwrap_err();
        assert_eq!(appended.code(), ErrorCode::InvalidFile);
    }

    #[test]
    fn invalid_graph_arguments_are_invalid_input() {
        let doc = document(vec![node(CanvasNodeType::Note, "n")]);
        let nan_move = apply_operation(
            &doc,
            GraphOperation::MoveNode {
                node_id: "n".into(),
                x: f64::NAN,
                y: 0.0,
            },
            |_| false,
            None,
            "now",
        )
        .unwrap_err();
        assert_eq!(nan_move.code(), ErrorCode::InvalidInput);

        let zero_resize = apply_operation(
            &doc,
            GraphOperation::ResizeNode {
                node_id: "n".into(),
                width: Some(0.0),
                height: None,
            },
            |_| false,
            None,
            "now",
        )
        .unwrap_err();
        assert_eq!(zero_resize.code(), ErrorCode::InvalidInput);

        let out_of_range = apply_operation(
            &doc,
            GraphOperation::MoveNode {
                node_id: "n".into(),
                x: 1.0e8,
                y: 0.0,
            },
            |_| false,
            None,
            "now",
        )
        .unwrap_err();
        assert_eq!(out_of_range.code(), ErrorCode::InvalidInput);
    }

    #[test]
    fn move_nodes_applies_atomically_and_reports_only_actual_moves() {
        let mut doc = document(vec![
            node(CanvasNodeType::Note, "n"),
            node(CanvasNodeType::Note, "m"),
        ]);
        doc.nodes[1].x = 100.0;
        doc.nodes[1].y = 100.0;
        let applied = apply_operation(
            &doc,
            GraphOperation::MoveNodes {
                moves: vec![
                    NodeMove {
                        node_id: "n".into(),
                        x: 10.0,
                        y: 20.0,
                    },
                    NodeMove {
                        node_id: "m".into(),
                        x: 100.0,
                        y: 100.0,
                    },
                ],
            },
            |_| false,
            None,
            "now",
        )
        .unwrap();
        assert!(applied.changed);
        assert_eq!(applied.affected_node_ids, vec!["n"]);
        assert_eq!(applied.document.nodes[0].x, 10.0);
        assert_eq!(applied.document.nodes[0].y, 20.0);
        assert_eq!(applied.document.nodes[1].x, 100.0);
        assert_eq!(applied.document.updated_at, "now");

        // Request order is preserved and no-op entries contribute nothing.
        let ordered = apply_operation(
            &doc,
            GraphOperation::MoveNodes {
                moves: vec![
                    NodeMove {
                        node_id: "m".into(),
                        x: 100.0,
                        y: 100.0,
                    },
                    NodeMove {
                        node_id: "n".into(),
                        x: 5.0,
                        y: -5.0,
                    },
                ],
            },
            |_| false,
            None,
            "now",
        )
        .unwrap();
        assert_eq!(ordered.affected_node_ids, vec!["n"]);

        let noop = apply_operation(
            &doc,
            GraphOperation::MoveNodes {
                moves: vec![
                    NodeMove {
                        node_id: "n".into(),
                        x: 0.0,
                        y: 0.0,
                    },
                    NodeMove {
                        node_id: "m".into(),
                        x: 100.0,
                        y: 100.0,
                    },
                ],
            },
            |_| false,
            None,
            "later",
        )
        .unwrap();
        assert!(!noop.changed);
        assert!(noop.affected_node_ids.is_empty());
        assert_eq!(noop.document.updated_at, "old");
    }

    #[test]
    fn move_nodes_rejects_invalid_batches_without_side_effects() {
        let doc = document(vec![
            node(CanvasNodeType::Note, "n"),
            node(CanvasNodeType::Note, "m"),
        ]);
        let cases = vec![
            GraphOperation::MoveNodes { moves: Vec::new() },
            GraphOperation::MoveNodes {
                moves: vec![
                    NodeMove {
                        node_id: "n".into(),
                        x: 1.0,
                        y: 1.0,
                    },
                    NodeMove {
                        node_id: "n".into(),
                        x: 2.0,
                        y: 2.0,
                    },
                ],
            },
            GraphOperation::MoveNodes {
                moves: vec![NodeMove {
                    node_id: "missing".into(),
                    x: 1.0,
                    y: 1.0,
                }],
            },
            GraphOperation::MoveNodes {
                moves: vec![NodeMove {
                    node_id: "n".into(),
                    x: f64::NAN,
                    y: 1.0,
                }],
            },
            GraphOperation::MoveNodes {
                moves: vec![NodeMove {
                    node_id: "n".into(),
                    x: 1.0,
                    y: f64::INFINITY,
                }],
            },
            GraphOperation::MoveNodes {
                moves: (0..501)
                    .map(|index| NodeMove {
                        node_id: format!("n{index}"),
                        x: 0.0,
                        y: 0.0,
                    })
                    .collect(),
            },
        ];
        for operation in cases {
            let error = apply_operation(&doc, operation, |_| false, None, "now").unwrap_err();
            assert_eq!(error.code(), ErrorCode::InvalidInput);
            assert_eq!(doc.updated_at, "old");
            assert_eq!(doc.nodes[0].x, 0.0);
            assert_eq!(doc.nodes[0].y, 0.0);
        }
    }

    #[test]
    fn move_nodes_wire_shape_is_frozen() {
        let operation: GraphOperation = serde_json::from_value(serde_json::json!({
            "kind": "move_nodes",
            "moves": [{"nodeId": "n", "x": 1.5, "y": -2}],
        }))
        .unwrap();
        let GraphOperation::MoveNodes { moves } = operation else {
            panic!("expected move_nodes");
        };
        assert_eq!(
            moves,
            vec![NodeMove {
                node_id: "n".into(),
                x: 1.5,
                y: -2.0,
            }]
        );
        let wire = serde_json::to_value(GraphOperation::MoveNodes {
            moves: vec![NodeMove {
                node_id: "n".into(),
                x: 1.5,
                y: -2.0,
            }],
        })
        .unwrap();
        assert_eq!(wire["kind"], "move_nodes");
        assert_eq!(wire["moves"][0]["nodeId"], "n");
        assert_eq!(wire["moves"][0]["x"], 1.5);
        assert!(
            serde_json::from_value::<GraphOperation>(serde_json::json!({
                "kind": "move_nodes",
                "moves": [{"nodeId": "n", "x": 1, "y": 2, "z": 3}],
            }))
            .is_err()
        );
    }
}
