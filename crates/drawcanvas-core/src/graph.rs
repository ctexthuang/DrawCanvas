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
        CanvasNodeType::Audio => "audio",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
