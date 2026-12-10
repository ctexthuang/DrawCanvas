//! Pure helpers for the app-private B1a generation batch (B1a-I).
//!
//! These mirror the preserved React canvas: the display subtitle is cut to 80
//! Unicode characters, result nodes are titled `生成结果 N`, and new result
//! nodes are placed to the right of the source with the same column/vertical
//! stepping and 24 px overlap padding. No task state is produced here.

use super::model::NodeView;
use crate::canvas::geometry::Rect;

/// One visible generate action creates at most four result rows in B1a-I.
pub(crate) const MAX_GENERATION_ROWS: usize = 4;
/// Core `task_prepare::MAX_IMAGE_PROMPT_CHARS`.
pub(crate) const MAX_IMAGE_PROMPT_CHARS: usize = 20_000;
/// Core accepts image size strings up to 32 bytes.
pub(crate) const MAX_IMAGE_SIZE_LEN: usize = 32;
/// Core `document::MAX_NODES`.
pub(crate) const MAX_DOCUMENT_NODES: usize = 500;
/// Original React `subtitle: taskPrompts[index].slice(0, 80)`.
pub(crate) const SUBTITLE_CHAR_LIMIT: usize = 80;

const RESULT_GAP_X: f32 = 78.0;
const RESULT_GAP_Y: f32 = 36.0;
const OVERLAP_PADDING: f32 = 24.0;

/// Unicode-safe version of the React `slice(0, 80)` for the node subtitle.
#[must_use]
pub(crate) fn display_subtitle(prompt: &str) -> String {
    prompt.chars().take(SUBTITLE_CHAR_LIMIT).collect()
}

/// `生成结果 N`, numbered over all existing image nodes in document order.
#[must_use]
pub(crate) fn result_title(existing_image_nodes: usize, row_index: usize) -> String {
    format!("生成结果 {}", existing_image_nodes + row_index + 1)
}

/// React `findGenerationNodePositions`: right of the source, stepping down in
/// alternating directions per column, skipping rectangles that overlap any
/// current node with a 24 px padding. The returned positions are sorted by
/// `(y, x)`, exactly as the original assigns them to task rows.
#[must_use]
pub(crate) fn result_positions(
    nodes: &[NodeView],
    source: &NodeView,
    count: usize,
) -> Vec<(f64, f64)> {
    let (width, height) = super::model::default_node_size("image", false);
    let mut occupied: Vec<Rect> = nodes.iter().map(|node| node.rect).collect();
    let mut positions: Vec<(f64, f64)> = Vec::with_capacity(count);
    let origin_x = source.rect.right() + RESULT_GAP_X;
    let vertical_step = height + RESULT_GAP_Y;
    let horizontal_step = width + RESULT_GAP_X;

    for item_index in 0..count {
        let mut placed: Option<(f64, f64)> = None;
        'search: for column in 0..8usize {
            for slot in 0..40usize {
                let distance = (slot.div_ceil(2) as f32) * vertical_step;
                let direction = if slot == 0 || slot % 2 == 1 {
                    1.0
                } else {
                    -1.0
                };
                let candidate = (
                    f64::from((origin_x + column as f32 * horizontal_step).round()),
                    f64::from((source.rect.y + distance * direction).round()),
                );
                let bounds = Rect::new(candidate.0 as f32, candidate.1 as f32, width, height);
                if !occupied
                    .iter()
                    .any(|existing| rectangles_overlap(bounds, *existing, OVERLAP_PADDING))
                {
                    occupied.push(bounds);
                    placed = Some(candidate);
                    break 'search;
                }
            }
        }
        let fallback = placed.unwrap_or_else(|| {
            (
                f64::from((origin_x + (item_index + 1) as f32 * horizontal_step).round()),
                f64::from(source.rect.y),
            )
        });
        if placed.is_none() {
            occupied.push(Rect::new(
                fallback.0 as f32,
                fallback.1 as f32,
                width,
                height,
            ));
        }
        positions.push(fallback);
    }

    positions.sort_by(|left, right| {
        left.1
            .partial_cmp(&right.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                left.0
                    .partial_cmp(&right.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    positions
}

fn rectangles_overlap(left: Rect, right: Rect, padding: f32) -> bool {
    left.x < right.x + right.w + padding
        && left.x + left.w + padding > right.x
        && left.y < right.y + right.h + padding
        && left.y + left.h + padding > right.y
}

// ---------------------------------------------------------------------------
// B1a-II source/parameter resolution. Pure functions over the authoritative
// document projection (Scene), confirmed U13 config and read-only catalog.
// ---------------------------------------------------------------------------

use super::commands::GenerationRow;
use super::model::{
    CatalogModelTemplateView, CatalogSnapshotView, ModelConfigView, ModelKindView, ModelView,
    TaskStateView, TaskView,
};
use super::scene::Scene;

/// One frozen generate request: one prompt, one explicit/default model, one
/// exact size, one to four rows and the ordered managed reference names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GenerationRequest {
    pub prompt: String,
    pub model_key: Option<String>,
    pub size: String,
    pub count: u8,
    pub references: Vec<String>,
}

/// One connected image reference in original document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReferenceImage {
    pub node_id: String,
    pub file_name: String,
    pub connection_id: String,
}

/// One selectable image model from the confirmed U13 projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelChoice {
    pub key: String,
    pub label: String,
    pub available: bool,
}

const UNSUPPORTED_SOURCE_TYPES: [&str; 3] = ["chat", "storyboard", "shot-list"];

/// Resolves the single business prompt exactly as the original generate path:
/// connected prompt text first, then the first document prompt; connected
/// chat/storyboard/shot-list are refused before any node is
/// created instead of silently picking another source.
pub(crate) fn resolve_prompt(scene: &Scene, source: &str) -> Result<String, String> {
    let connected_ids: Vec<&str> = scene
        .connections
        .iter()
        .filter(|connection| connection.to == source)
        .map(|connection| connection.from.as_str())
        .collect();
    let mut unsupported: Vec<&str> = Vec::new();
    let mut prompts: Vec<String> = Vec::new();
    for node in &scene.nodes {
        if !connected_ids.contains(&node.id.as_str()) {
            continue;
        }
        if UNSUPPORTED_SOURCE_TYPES.contains(&node.type_key.as_str()) {
            if !unsupported.contains(&node.type_key.as_str()) {
                unsupported.push(&node.type_key);
            }
            continue;
        }
        if node.type_key != "prompt" {
            continue;
        }
        if let Some(text) = node
            .text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            prompts.push(text.to_owned());
        }
    }
    if !unsupported.is_empty() {
        return Err(format!(
            "当前批次只支持单个已连接提示词；{} 来源尚未接入，生成未开始",
            unsupported.join("、")
        ));
    }
    if prompts.len() > 1 {
        return Err(String::from(
            "当前批次只支持单个有效提示词；检测到多个已连接提示词，生成未开始",
        ));
    }
    if let Some(prompt) = prompts.pop() {
        return Ok(prompt);
    }
    // B1a-II return-fix (4): the original React fallback reads only the first
    // document prompt node. When that first node is empty it refuses; it never
    // walks past it to a later non-empty prompt node.
    let first_document_prompt = scene.nodes.iter().find(|node| node.type_key == "prompt");
    let Some(node) = first_document_prompt else {
        return Err(String::from("请先在提示词节点中输入图片描述"));
    };
    node.text
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| String::from("请先在提示词节点中输入图片描述"))
}

/// Connected image nodes with media, in document node order; empty result
/// placeholders are skipped (never fabricated as references).
pub(crate) fn reference_images(scene: &Scene, source: &str) -> Vec<ReferenceImage> {
    let mut references = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for node in &scene.nodes {
        let Some(connection) = scene
            .connections
            .iter()
            .find(|edge| edge.from == node.id && edge.to == source)
        else {
            continue;
        };
        let mut names = Vec::new();
        if node.type_key == "image" {
            names.extend(node.image_file.iter().cloned());
        } else if node.type_key == "reference-folder" {
            names.extend(node.image_files.iter().cloned());
            for image in &scene.nodes {
                if image.type_key == "image"
                    && scene
                        .connections
                        .iter()
                        .any(|edge| edge.from == image.id && edge.to == node.id)
                {
                    names.extend(image.image_file.iter().cloned());
                }
            }
        }
        for file_name in names {
            if seen.insert(file_name.clone()) {
                references.push(ReferenceImage {
                    node_id: node.id.clone(),
                    file_name,
                    connection_id: connection.id.clone(),
                });
                if references.len() == 16 {
                    return references;
                }
            }
        }
    }
    references
}

/// Enabled image models from the confirmed U13 snapshot, in config order.
pub(crate) fn model_choices(config: &ModelConfigView) -> Vec<ModelChoice> {
    config
        .models
        .iter()
        .filter(|model| matches!(model.kind, ModelKindView::Image) && model.enabled)
        .map(|model| {
            let block = model_block_reason(config, model);
            ModelChoice {
                key: model.model_key.clone(),
                label: match block {
                    None => model.display_name.clone(),
                    Some(reason) => format!("{}（{reason}）", model.display_name),
                },
                available: block.is_none(),
            }
        })
        .collect()
}

/// The template behind an explicit model key, via its configured provider and
/// the confirmed catalog. No JSON parsing and no second static table.
pub(crate) fn template_for_model<'a>(
    config: &ModelConfigView,
    catalog: &'a CatalogSnapshotView,
    model_key: &str,
) -> Option<&'a CatalogModelTemplateView> {
    let model = config
        .models
        .iter()
        .find(|model| model.model_key == model_key)?;
    let provider = config
        .providers
        .iter()
        .find(|provider| provider.provider_id == model.provider_id)?;
    catalog.models.iter().find(|template| {
        template.adapter_id == provider.adapter_id
            && template.remote_model_id == model.remote_model_id
    })
}

/// §11: one explicit model's real eligibility. `None` means it may be used;
/// `Some(reason)` is the honest display/refusal reason. provider existence and
/// enabled are checked here, matching the core explicit branch; API-key
/// presence is deliberately not part of Mock eligibility.
pub(crate) fn model_block_reason(
    config: &ModelConfigView,
    model: &ModelView,
) -> Option<&'static str> {
    let Some(provider) = config
        .providers
        .iter()
        .find(|provider| provider.provider_id == model.provider_id)
    else {
        return Some("服务商未在已确认配置");
    };
    if !provider.enabled {
        return Some("服务商已禁用");
    }
    if !model.enabled {
        return Some("模型已禁用");
    }
    if !matches!(model.kind, ModelKindView::Image) {
        return Some("不是图片模型");
    }
    if !model.available {
        return Some("当前不可用");
    }
    None
}

pub(crate) fn default_route_template<'a>(
    config: &ModelConfigView,
    catalog: &'a CatalogSnapshotView,
    key: &str,
) -> Option<&'a CatalogModelTemplateView> {
    let model = config.models.iter().find(|model| model.model_key == key)?;
    if model_block_reason(config, model).is_some() {
        return None;
    }
    template_for_model(config, catalog, key)
}

/// The first ordered default candidate with an eligible model and a template.
pub(crate) fn default_route_first_template<'a>(
    config: &ModelConfigView,
    catalog: &'a CatalogSnapshotView,
) -> Option<&'a CatalogModelTemplateView> {
    config
        .routes
        .image
        .iter()
        .find_map(|key| default_route_template(config, catalog, key))
}

/// The first eligible default candidate's explicit catalog default size.
pub(crate) fn default_route_default_size(
    config: &ModelConfigView,
    catalog: &CatalogSnapshotView,
) -> Option<String> {
    config.routes.image.iter().find_map(|key| {
        default_route_template(config, catalog, key)
            .and_then(|template| template.image_sizing.as_ref())
            .map(|sizing| sizing.default_size.trim().to_owned())
            .filter(|size| !size.is_empty())
    })
}

/// At least one ordered, eligible default candidate must support the exact
/// size. `supported_sizes` is the grant; empty/absent does not grant a size.
pub(crate) fn default_route_supports_size(
    config: &ModelConfigView,
    catalog: &CatalogSnapshotView,
    size: &str,
) -> bool {
    config.routes.image.iter().any(|key| {
        default_route_template(config, catalog, key)
            .and_then(|template| template.image_sizing.as_ref())
            .is_some_and(|sizing| sizing.supported_sizes.iter().any(|known| known == size))
    })
}

/// Size suggestions for the effective model. The node's exact current value is
/// kept and listed; no value is normalized here.
pub(crate) fn size_choices(
    node: &super::scene::SceneNode,
    template: Option<&CatalogModelTemplateView>,
) -> Vec<(String, String)> {
    let mut choices: Vec<(String, String)> = Vec::new();
    if let Some(sizing) = template.and_then(|template| template.image_sizing.as_ref()) {
        if !sizing.options.is_empty() {
            choices.extend(sizing.options.iter().cloned());
        } else {
            choices.extend(
                sizing
                    .supported_sizes
                    .iter()
                    .map(|size| (size.clone(), size.clone())),
            );
        }
        if !sizing.default_size.is_empty()
            && !choices
                .iter()
                .any(|(value, _)| value == &sizing.default_size)
        {
            choices.insert(
                0,
                (
                    sizing.default_size.clone(),
                    format!("默认 · {}", sizing.default_size),
                ),
            );
        }
    }
    if let Some(current) = node.image_size.as_deref().filter(|size| !size.is_empty())
        && !choices.iter().any(|(value, _)| value == current)
    {
        choices.insert(0, (current.to_owned(), format!("当前尺寸 · {current}")));
    }
    let mut seen = std::collections::BTreeSet::new();
    choices.retain(|(value, _)| seen.insert(value.clone()));
    choices
}

/// Existing exact node size, otherwise the template's explicit directory
/// default. `None` means the user must choose a size; nothing is hard-coded.
pub(crate) fn effective_size(
    node: &super::scene::SceneNode,
    template: Option<&CatalogModelTemplateView>,
) -> Option<String> {
    node.image_size
        .as_deref()
        .map(str::trim)
        .filter(|size| !size.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            template
                .and_then(|template| template.image_sizing.as_ref())
                .map(|sizing| sizing.default_size.trim().to_owned())
                .filter(|size| !size.is_empty())
        })
}

/// Full request validation before a refresh/batch. The model must be the
/// confirmed enabled/available one; sizes are checked against the global table
/// and the selected template's support list, never silently replaced.
pub(crate) fn validate_generation_request(
    scene: &Scene,
    source: &str,
    config: &ModelConfigView,
    catalog: &CatalogSnapshotView,
) -> Result<GenerationRequest, String> {
    let node = scene
        .node(source)
        .ok_or_else(|| String::from("生成节点不存在，生成未开始"))?;
    if node.type_key != "generator" {
        return Err(String::from("只有图像生成节点可以发起生成"));
    }
    if !config.mock_ready && !config.real_ready {
        return Err(String::from(
            "生成未就绪：请先在模型设置中启用并确认图片模型后再试",
        ));
    }
    let explicit_template = if let Some(key) = node.model_key.as_deref() {
        let Some(model) = config.models.iter().find(|model| model.model_key == key) else {
            return Err(format!(
                "显式图片模型不在已确认配置中：{key}（不会被替换为默认模型）"
            ));
        };
        if let Some(reason) = model_block_reason(config, model) {
            return Err(format!(
                "显式图片模型不可用：{key} · {reason}（不会被替换为默认模型）"
            ));
        }
        Some(template_for_model(config, catalog, key).ok_or_else(|| {
            String::from("显式图片模型缺少已确认的目录模板，生成未开始（不会被替换为默认模型）")
        })?)
    } else {
        None
    };
    if node.model_key.is_none()
        && !config.routes.image.iter().any(|key| {
            config
                .models
                .iter()
                .find(|model| &model.model_key == key)
                .is_some_and(|model| model_block_reason(config, model).is_none())
        })
    {
        return Err(String::from("没有可用的默认图片模型，请先显式选择模型"));
    }
    let size = effective_size(node, explicit_template)
        .or_else(|| {
            if explicit_template.is_none() {
                default_route_default_size(config, catalog)
            } else {
                None
            }
        })
        .ok_or_else(|| {
            String::from("还没有图片尺寸：请先在生成节点选择尺寸（不会自动取建议列表第一项）")
        })?;
    if !catalog
        .image_generation_sizes
        .iter()
        .any(|known| known == &size)
    {
        return Err(format!("图片尺寸不在全局目录中：{size}"));
    }
    if let Some(template) = explicit_template {
        let supported = template
            .image_sizing
            .as_ref()
            .map(|sizing| &sizing.supported_sizes);
        if !supported.is_some_and(|sizes| sizes.iter().any(|known| known == &size)) {
            return Err(format!(
                "图片尺寸 {size} 不被当前显式模型支持：请显式选择该模型支持的尺寸（不会静默替换）"
            ));
        }
    } else {
        if !default_route_supports_size(config, catalog, &size) {
            return Err(format!(
                "图片尺寸 {size} 不被任何已确认默认候选支持：请显式选择模型/尺寸（不会静默替换）"
            ));
        }
    }
    let count = node.generation_count.unwrap_or(1);
    if count == 0 || usize::from(count) > MAX_GENERATION_ROWS {
        return Err(String::from("生成数量必须在 1–4 之间"));
    }
    let prompt = resolve_prompt(scene, source)?;
    let references = reference_images(scene, source)
        .into_iter()
        .map(|reference| reference.file_name)
        .collect();
    Ok(GenerationRequest {
        prompt,
        model_key: node.model_key.clone(),
        size,
        count,
        references,
    })
}

/// Reuse candidates in document order. Only a successfully read U11 table may
/// gate them; active/unconfirmed tasks exclude a node, a read failure excludes
/// every candidate.
pub(crate) fn reuse_candidates(
    scene: &Scene,
    tasks: Option<&[TaskView]>,
    source: &str,
) -> Vec<String> {
    let Some(tasks) = tasks else {
        return Vec::new();
    };
    let connected: Vec<&str> = scene
        .connections
        .iter()
        .filter(|connection| connection.to == source)
        .map(|connection| connection.from.as_str())
        .collect();
    scene
        .nodes
        .iter()
        .filter(|node| {
            node.type_key == "image"
                && connected.contains(&node.id.as_str())
                && node.image_file.is_none()
                && !tasks.iter().any(|task| {
                    task.node_id == node.id
                        && (matches!(task.state, TaskStateView::Queued | TaskStateView::Running)
                            || task.repair_required
                            || task.durability_warning)
                })
        })
        .map(|node| node.id.clone())
        .collect()
}

/// One row per requested image; the first connected empty/terminal nodes are
/// reused in order, the rest are new nodes.
pub(crate) fn plan_rows(request: &GenerationRequest, reusable: &[String]) -> Vec<GenerationRow> {
    (0..usize::from(request.count))
        .map(|index| GenerationRow {
            reuse_node: reusable.get(index).cloned(),
            prompt: request.prompt.clone(),
            model_key: request.model_key.clone(),
            size: request.size.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::geometry::{Point, Rect, Viewport};
    use crate::editor::model::{ModelRoutesView, TaskExecutionModeView, TaskStateView, TaskView};
    use crate::editor::scene::{Scene, SceneConnection, SceneNode};

    fn node(id: &str, type_key: &str, text: Option<&str>, image: Option<&str>) -> SceneNode {
        SceneNode {
            id: id.to_owned(),
            title: id.to_owned(),
            type_key: type_key.to_owned(),
            kind: String::new(),
            rect: Rect::new(0.0, 0.0, 272.0, 199.0),
            text: text.map(str::to_owned),
            image_file: image.map(str::to_owned),
            image_files: Vec::new(),
            collapsed: false,
            color: None,
            subtitle: None,
            model_key: None,
            image_size: None,
            generation_count: None,
            generation_status: None,
        }
    }

    fn edge(id: &str, from: &str, to: &str) -> SceneConnection {
        SceneConnection {
            id: id.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
        }
    }

    fn scene(nodes: Vec<SceneNode>, connections: Vec<SceneConnection>) -> Scene {
        Scene {
            nodes,
            connections,
            viewport: Viewport::new(Point::new(0.0, 0.0), 1.0),
        }
    }

    fn task(node_id: &str, state: TaskStateView, warning: bool, repair: bool) -> TaskView {
        TaskView {
            task_id: format!("task-{node_id}"),
            document_id: String::from("doc"),
            node_id: node_id.to_owned(),
            batch_index: 0,
            attempt: 1,
            input_revision: String::from("input"),
            state,
            provider_id: String::from("provider"),
            adapter_id: String::from("adapter"),
            model_key: String::from("model"),
            remote_model_id: String::from("remote"),
            execution_mode: TaskExecutionModeView::Mock,
            route_candidate_index: 0,
            execution_started: state != TaskStateView::Queued,
            durability_warning: warning,
            repair_required: repair,
            error_code: None,
            error_detail: None,
            created_at: String::from("now"),
            updated_at: String::from("now"),
        }
    }

    #[test]
    fn prompt_uses_one_connected_prompt_then_document_fallback() {
        let source = node("g", "generator", None, None);
        let one = scene(
            vec![
                source.clone(),
                node("p1", "prompt", Some("  first  "), None),
                node("p2", "prompt", Some("unconnected"), None),
            ],
            vec![edge("e", "p1", "g")],
        );
        assert_eq!(resolve_prompt(&one, "g").expect("one prompt"), "first");

        let fallback = scene(
            vec![
                source.clone(),
                node("p1", "prompt", Some("fallback text"), None),
            ],
            vec![],
        );
        assert_eq!(
            resolve_prompt(&fallback, "g").expect("fallback"),
            "fallback text"
        );
    }

    /// Return-fix (4): the fallback is the *first* document prompt node, not
    /// the first non-empty one. An empty first prompt refuses even when a later
    /// prompt node has text (the original React path never skips it).
    #[test]
    fn document_fallback_refuses_when_the_first_prompt_is_empty() {
        let source = node("g", "generator", None, None);
        let empty_first = scene(
            vec![
                source,
                node("p1", "prompt", Some("   "), None),
                node("p2", "prompt", Some("later text"), None),
            ],
            vec![],
        );
        let error = resolve_prompt(&empty_first, "g").unwrap_err();
        assert!(
            error.contains("提示词节点"),
            "must ask for the first prompt: {error}"
        );

        // A connected non-empty prompt still wins over the empty first node,
        // because that is the connected-source branch, not the fallback.
        let connected = scene(
            vec![
                node("g2", "generator", None, None),
                node("p1", "prompt", Some(""), None),
                node("p2", "prompt", Some("connected text"), None),
            ],
            vec![edge("e", "p2", "g2")],
        );
        assert_eq!(
            resolve_prompt(&connected, "g2").expect("connected prompt"),
            "connected text"
        );
    }

    #[test]
    fn multiple_prompts_and_unsupported_sources_are_rejected_before_build() {
        let source = node("g", "generator", None, None);
        let multiple = scene(
            vec![
                source.clone(),
                node("p1", "prompt", Some("one"), None),
                node("p2", "prompt", Some("two"), None),
            ],
            vec![edge("e1", "p1", "g"), edge("e2", "p2", "g")],
        );
        assert!(resolve_prompt(&multiple, "g").unwrap_err().contains("多个"));

        for kind in ["chat", "storyboard", "shot-list"] {
            let unsupported = scene(
                vec![
                    source.clone(),
                    node("u", kind, Some("text"), None),
                    node("p", "prompt", Some("fallback"), None),
                ],
                vec![edge("e", "u", "g")],
            );
            let error = resolve_prompt(&unsupported, "g").unwrap_err();
            assert!(error.contains(kind), "error must name {kind}: {error}");
        }
    }

    #[test]
    fn folder_references_include_stored_and_connected_images_deduplicate_and_cap_at_sixteen() {
        let mut folder = node("folder", "reference-folder", None, None);
        folder.image_files = (0..18).map(|i| format!("f{i}.png")).collect();
        let original = scene(
            vec![
                node("p", "prompt", Some("prompt"), None),
                node("a", "image", None, Some("f1.png")),
                folder.clone(),
                node("incoming", "image", None, Some("incoming.png")),
                node("g", "generator", None, None),
            ],
            vec![
                edge("p-g", "p", "g"),
                edge("a-g", "a", "g"),
                edge("f-g", "folder", "g"),
                edge("i-f", "incoming", "folder"),
            ],
        );
        assert_eq!(resolve_prompt(&original, "g").unwrap(), "prompt");
        let capped = reference_images(&original, "g");
        assert_eq!(capped.len(), 16);
        assert_eq!(capped[0].file_name, "f1.png");
        assert_eq!(capped[1].file_name, "f0.png");
        assert_eq!(capped[15].file_name, "f15.png");
        folder.image_files = vec!["f1.png".into(), "stored.png".into()];
        let uncapped = scene(
            vec![
                node("a", "image", None, Some("f1.png")),
                folder,
                node("incoming", "image", None, Some("incoming.png")),
            ],
            vec![
                edge("a-g", "a", "g"),
                edge("f-g", "folder", "g"),
                edge("i-f", "incoming", "folder"),
            ],
        );
        let references = reference_images(&uncapped, "g");
        assert_eq!(
            references
                .iter()
                .map(|r| r.file_name.as_str())
                .collect::<Vec<_>>(),
            vec!["f1.png", "stored.png", "incoming.png"]
        );
        assert_eq!(references[2].node_id, "folder");
        assert_eq!(references[2].connection_id, "f-g");
    }

    #[test]
    fn references_follow_document_order_and_skip_empty_placeholders() {
        let source = node("g", "generator", None, None);
        let scene = scene(
            vec![
                source,
                node("a", "image", None, Some("a.png")),
                node("empty", "image", None, None),
                node("b", "image", None, Some("b.png")),
                node("outside", "image", None, Some("outside.png")),
            ],
            vec![
                edge("e1", "a", "g"),
                edge("e2", "b", "g"),
                edge("e3", "empty", "g"),
            ],
        );
        let names: Vec<String> = reference_images(&scene, "g")
            .into_iter()
            .map(|reference| reference.file_name)
            .collect();
        assert_eq!(names, vec![String::from("a.png"), String::from("b.png")]);
    }

    fn provider(id: &str, enabled: bool) -> super::super::model::ProviderView {
        super::super::model::ProviderView {
            provider_id: id.to_owned(),
            adapter_id: String::from("adapter"),
            display_name: id.to_owned(),
            base_url: String::from("http://127.0.0.1"),
            enabled,
            has_api_key: true,
            credential_state: String::from("configured"),
            cleanup_pending: false,
        }
    }

    fn image_model(
        key: &str,
        provider_id: &str,
        remote: &str,
        enabled: bool,
        available: bool,
    ) -> super::super::model::ModelView {
        super::super::model::ModelView {
            model_key: key.to_owned(),
            provider_id: provider_id.to_owned(),
            remote_model_id: remote.to_owned(),
            kind: ModelKindView::Image,
            display_name: remote.to_owned(),
            source: String::from("user"),
            enabled,
            available,
        }
    }

    fn template(remote: &str, sizes: &[&str]) -> CatalogModelTemplateView {
        CatalogModelTemplateView {
            adapter_id: String::from("adapter"),
            remote_model_id: remote.to_owned(),
            kind: ModelKindView::Image,
            display_name: remote.to_owned(),
            description: String::new(),
            badge: None,
            image_sizing: Some(super::super::model::CatalogImageSizingView {
                options: sizes
                    .iter()
                    .map(|size| ((*size).to_owned(), (*size).to_owned()))
                    .collect(),
                default_size: sizes.first().copied().unwrap_or("").to_owned(),
                supported_sizes: sizes.iter().map(|size| (*size).to_owned()).collect(),
            }),
        }
    }

    fn route_config() -> ModelConfigView {
        ModelConfigView {
            config_revision: 1,
            catalog_valid: true,
            catalog_version: Some(String::from("test")),
            catalog_error: None,
            providers: vec![provider("openai", true), provider("volc", true)],
            models: vec![
                image_model("openai:gpt", "openai", "gpt", true, true),
                image_model("volc:doubao", "volc", "doubao", true, true),
            ],
            routes: ModelRoutesView {
                image: vec![String::from("openai:gpt"), String::from("volc:doubao")],
                ..ModelRoutesView::default()
            },
            mock_ready: true,
            real_ready: false,
        }
    }

    fn route_catalog() -> CatalogSnapshotView {
        CatalogSnapshotView {
            valid: true,
            catalog_version: Some(String::from("test")),
            error: None,
            adapters: Vec::new(),
            models: vec![
                template("gpt", &["1024x1024"]),
                template("doubao", &["2048x2048"]),
            ],
            image_generation_sizes: vec![
                String::from("512x512"),
                String::from("1024x1024"),
                String::from("2048x2048"),
            ],
        }
    }

    fn route_scene(model_key: Option<&str>, size: Option<&str>) -> Scene {
        let mut source = node("g", "generator", None, None);
        source.model_key = model_key.map(str::to_owned);
        source.image_size = size.map(str::to_owned);
        source.generation_count = Some(1);
        scene(
            vec![source, node("p", "prompt", Some("hello"), None)],
            vec![edge("e", "p", "g")],
        )
    }

    /// §11: a default request keeps `model_key=None`; a later ordered candidate
    /// supporting the exact size makes the request valid, even when the first
    /// candidate does not.
    #[test]
    fn default_route_accepts_exact_size_supported_by_a_later_candidate() {
        let config = route_config();
        let catalog = route_catalog();
        let request = validate_generation_request(
            &route_scene(None, Some("2048x2048")),
            "g",
            &config,
            &catalog,
        )
        .expect("later default candidate supports 2048x2048");
        assert_eq!(request.model_key, None);
        assert_eq!(request.size, "2048x2048");
        assert!(default_route_supports_size(&config, &catalog, "2048x2048"));
        assert!(!default_route_supports_size(&config, &catalog, "512x512"));
    }

    /// §11: explicit provider/model eligibility is checked before any batch.
    #[test]
    fn explicit_model_rejects_disabled_provider_or_model() {
        let catalog = route_catalog();
        let config = route_config();
        let scene = route_scene(Some("openai:gpt"), Some("1024x1024"));
        let mut provider_off = config.clone();
        provider_off.providers[0].enabled = false;
        let error = validate_generation_request(&scene, "g", &provider_off, &catalog)
            .expect_err("provider disabled");
        assert!(error.contains("服务商已禁用"), "{error}");

        let mut model_off = config.clone();
        model_off.models[0].enabled = false;
        let error = validate_generation_request(&scene, "g", &model_off, &catalog)
            .expect_err("model disabled");
        assert!(error.contains("模型已禁用"), "{error}");

        let mut unavailable = config.clone();
        unavailable.models[0].available = false;
        let error = validate_generation_request(&scene, "g", &unavailable, &catalog)
            .expect_err("model unavailable");
        assert!(error.contains("当前不可用"), "{error}");
    }

    /// §11: no ordered default candidate supporting the exact size must reject,
    /// not silently substitute a size or the first candidate.
    #[test]
    fn default_route_rejects_when_no_candidate_supports_the_exact_size() {
        let config = route_config();
        let catalog = route_catalog();
        let error = validate_generation_request(
            &route_scene(None, Some("512x512")),
            "g",
            &config,
            &catalog,
        )
        .expect_err("no default candidate supports 512x512");
        assert!(error.contains("不被任何已确认默认候选支持"), "{error}");
    }

    #[test]
    fn reuse_requires_a_successful_terminal_unwarned_task_table() {
        let source = node("g", "generator", None, None);
        let scene = scene(
            vec![
                source,
                node("terminal", "image", None, None),
                node("clean", "image", None, None),
                node("active", "image", None, None),
                node("warned", "image", None, None),
            ],
            vec![
                edge("e1", "terminal", "g"),
                edge("e2", "clean", "g"),
                edge("e3", "active", "g"),
                edge("e4", "warned", "g"),
            ],
        );
        let tasks = vec![
            task("terminal", TaskStateView::Cancelled, false, false),
            task("active", TaskStateView::Queued, false, false),
            task("warned", TaskStateView::Succeeded, true, false),
        ];
        assert_eq!(
            reuse_candidates(&scene, Some(&tasks), "g"),
            vec![String::from("terminal"), String::from("clean")]
        );
        assert!(reuse_candidates(&scene, None, "g").is_empty());
    }
}
