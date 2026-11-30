//! M3-P: the single validated request-preparation entry for image tasks.
//!
//! Contract source: `docs/migration/core-contracts.md` §14.1–§14.2,
//! §14.4.1 and `docs/migration/stage3-review.md` §9.33.
//!
//! Scope of this batch is preparation only: resolve the real configured model
//! route, validate the target image node, read each reference image exactly
//! once, bind the same immutable buffers to the D12 snapshot and compute the
//! `input-v1` revision. Task registration/execution/cancel/close live in a
//! later batch; nothing here writes the task table, a node or a media file.

#![allow(dead_code)]

use crate::api::{CanvasDocument, CanvasNodeType, RunMode, SubmitImageTaskRequest};
use crate::document::{invalid_file, invalid_input};
use crate::error::{DesktopError, ErrorCode, ErrorContext, ErrorDetail};
use crate::input::{
    MediaItem, Modality, Parameters, PreparedMedia, ValidatedEffectiveRequest,
    ValidatedInputSnapshot,
};
use crate::managed::{ManagedDirectory, ManagedFile};
use crate::media::{self, MAX_IMAGE_BYTES};
use crate::model_catalog::ModelCatalog;
use crate::model_config::{self, LoadedModelConfig, ModelRecord, ProviderRecord};
use crate::runtime::Storage;
use std::collections::BTreeMap;
use std::sync::Arc;

const MAX_IMAGE_PROMPT_CHARS: usize = 20_000;
const MAX_BATCH_INDEX: u32 = 3;

/// The only production entry into preparation. `CoreApp::new` and
/// `RunMode::Real` reject before this point; Mock without an injected adapter
/// must not prepare a request it could never execute.
pub(crate) fn ensure_execution_available(
    run_mode: RunMode,
    mock_adapter_injected: bool,
) -> Result<(), DesktopError> {
    match run_mode {
        RunMode::Mock if mock_adapter_injected => Ok(()),
        RunMode::Mock => Err(unsupported_provider("mock 图片适配器未注入")),
        RunMode::Real => Err(unsupported_provider("阶段3未实现真实图片适配器")),
    }
}

/// Immutable, already validated image request. Fields are private; the factory
/// below is the only producer and other modules get read-only accessors.
#[derive(Clone)]
pub(crate) struct PreparedImageTask {
    document_id: String,
    node_id: String,
    batch_index: u32,
    request: ValidatedEffectiveRequest,
    input_revision: String,
    route: ResolvedImageRoute,
}

/// Debug projection deliberately omits the prompt and media bytes.
impl std::fmt::Debug for PreparedImageTask {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedImageTask")
            .field("document_id", &self.document_id)
            .field("node_id", &self.node_id)
            .field("batch_index", &self.batch_index)
            .field("route", &self.route)
            .field("input_revision", &self.input_revision)
            .field("media_count", &self.request.media().len())
            .finish()
    }
}

impl PreparedImageTask {
    pub(crate) fn document_id(&self) -> &str {
        &self.document_id
    }

    pub(crate) fn node_id(&self) -> &str {
        &self.node_id
    }

    pub(crate) fn batch_index(&self) -> u32 {
        self.batch_index
    }

    pub(crate) fn request(&self) -> &ValidatedEffectiveRequest {
        &self.request
    }

    pub(crate) fn input_revision(&self) -> &str {
        &self.input_revision
    }

    pub(crate) fn route(&self) -> &ResolvedImageRoute {
        &self.route
    }
}

/// The actual configured route (not a D10 template identity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedImageRoute {
    provider_id: String,
    adapter_id: String,
    model_key: String,
    remote_model_id: String,
    route_candidate_index: u32,
    execution_mode: RunMode,
}

impl ResolvedImageRoute {
    pub(crate) fn provider_id(&self) -> &str {
        &self.provider_id
    }

    pub(crate) fn adapter_id(&self) -> &str {
        &self.adapter_id
    }

    pub(crate) fn model_key(&self) -> &str {
        &self.model_key
    }

    pub(crate) fn remote_model_id(&self) -> &str {
        &self.remote_model_id
    }

    pub(crate) fn route_candidate_index(&self) -> u32 {
        self.route_candidate_index
    }

    pub(crate) fn execution_mode(&self) -> RunMode {
        self.execution_mode
    }
}

/// Unique validated factory. `CoreApp` supplies the current model config, the
/// live document session body, the verified D10 catalog and the managed
/// storage. Invalid input never writes a task, node or media file.
pub(crate) fn prepare_image_task(
    request: &SubmitImageTaskRequest,
    run_mode: RunMode,
    mock_adapter_injected: bool,
    loaded: &LoadedModelConfig,
    catalog: Option<&ModelCatalog>,
    document: &CanvasDocument,
    storage: &dyn Storage,
) -> Result<PreparedImageTask, DesktopError> {
    ensure_execution_available(run_mode, mock_adapter_injected)?;
    validate_shape(request)?;
    let catalog = catalog.ok_or_else(model_not_configured)?;

    let node = document
        .nodes
        .iter()
        .find(|node| node.id == request.node_id)
        .ok_or_else(|| not_found("目标节点不存在"))?;
    if node.node_type != CanvasNodeType::Image {
        return Err(invalid_input("目标节点必须是 image 结果节点"));
    }

    let route = resolve_route(request, loaded, catalog)?;
    let media_names = request
        .reference_image_file_names
        .as_deref()
        .unwrap_or_default();
    let media = prepare_media(storage, media_names, &route.model_key)?;
    let media_items = media.iter().map(MediaItem::from_prepared).collect();
    let snapshot = ValidatedInputSnapshot::new(
        Modality::Image,
        request.prompt.clone(),
        route.provider_id.clone(),
        route.adapter_id.clone(),
        route.model_key.clone(),
        route.remote_model_id.clone(),
        Parameters::Image {
            size: request.size.clone(),
        },
        media_items,
    )
    .map_err(invalid_input)?;
    let input_revision = snapshot.input_revision().map_err(invalid_input)?;
    let effective = ValidatedEffectiveRequest::new(snapshot, media).map_err(invalid_input)?;

    Ok(PreparedImageTask {
        document_id: request.document_id.clone(),
        node_id: request.node_id.clone(),
        batch_index: request.batch_index,
        request: effective,
        input_revision,
        route,
    })
}

fn validate_shape(request: &SubmitImageTaskRequest) -> Result<(), DesktopError> {
    if request.batch_index > MAX_BATCH_INDEX {
        return Err(invalid_input("batchIndex 必须在 0–3"));
    }
    if request.prompt.trim().is_empty() {
        return Err(invalid_input("prompt 不能为空"));
    }
    if request.prompt.chars().count() > MAX_IMAGE_PROMPT_CHARS {
        return Err(invalid_input("prompt 超出模态长度上限"));
    }
    if request.size.is_empty() || request.size.len() > 32 {
        return Err(invalid_input("图片尺寸无效"));
    }
    if request.document_id.is_empty() || request.node_id.is_empty() {
        return Err(invalid_input("documentId/nodeId 不能为空"));
    }
    Ok(())
}

fn resolve_route(
    request: &SubmitImageTaskRequest,
    loaded: &LoadedModelConfig,
    catalog: &ModelCatalog,
) -> Result<ResolvedImageRoute, DesktopError> {
    let providers = model_config::provider_records(&loaded.value);
    let providers_by_id: BTreeMap<&str, &ProviderRecord> = providers
        .iter()
        .map(|provider| (provider.id.as_str(), provider))
        .collect();
    let models = model_config::model_records(&loaded.value);
    let routes = model_config::routes(&loaded.value);

    if let Some(explicit) = request.model_key.as_deref() {
        let model = models
            .iter()
            .find(|model| model.key == explicit)
            .ok_or_else(model_not_configured)?;
        let provider = providers_by_id
            .get(model.provider_id.as_str())
            .copied()
            .ok_or_else(provider_not_configured)?;
        if !provider.enabled {
            return Err(provider_not_configured());
        }
        if !model.enabled || model.kind != "image" {
            return Err(model_not_configured());
        }
        if !model_config::effective_available(
            catalog,
            &provider.adapter_id,
            &model.remote_model_id,
            "image",
            model.stored_available,
        ) {
            return Err(model_not_configured());
        }
        if !size_supported(
            catalog,
            &provider.adapter_id,
            &model.remote_model_id,
            &request.size,
        ) {
            return Err(unsupported_image_size());
        }
        return route_from(model, provider, 0);
    }

    let mut saw_eligible = false;
    let mut saw_size_blocked = false;
    for (index, key) in routes.image.iter().enumerate() {
        let Some(model) = models.iter().find(|model| &model.key == key) else {
            continue;
        };
        let Some(provider) = providers_by_id.get(model.provider_id.as_str()).copied() else {
            continue;
        };
        if !provider.enabled || !model.enabled || model.kind != "image" {
            continue;
        }
        if !model_config::effective_available(
            catalog,
            &provider.adapter_id,
            &model.remote_model_id,
            "image",
            model.stored_available,
        ) {
            continue;
        }
        saw_eligible = true;
        if !size_supported(
            catalog,
            &provider.adapter_id,
            &model.remote_model_id,
            &request.size,
        ) {
            saw_size_blocked = true;
            continue;
        }
        let index = u32::try_from(index).map_err(|_| model_not_configured())?;
        return route_from(model, provider, index);
    }

    if saw_eligible && saw_size_blocked {
        Err(unsupported_image_size())
    } else {
        Err(model_not_configured())
    }
}

fn route_from(
    model: &ModelRecord,
    provider: &ProviderRecord,
    route_candidate_index: u32,
) -> Result<ResolvedImageRoute, DesktopError> {
    // The configured identity is always the real `providerId:remoteModelId`;
    // a template key must never leak into routing.
    let expected = format!("{}:{}", provider.id, model.remote_model_id);
    if model.key != expected {
        return Err(model_not_configured());
    }
    Ok(ResolvedImageRoute {
        provider_id: provider.id.clone(),
        adapter_id: provider.adapter_id.clone(),
        model_key: model.key.clone(),
        remote_model_id: model.remote_model_id.clone(),
        route_candidate_index,
        execution_mode: RunMode::Mock,
    })
}

fn size_supported(
    catalog: &ModelCatalog,
    adapter_id: &str,
    remote_model_id: &str,
    size: &str,
) -> bool {
    // D10 template lookup by (adapter, remote): only `supportedSizes` grants a
    // size; options/defaultSize are suggestions. Template keys stay internal.
    catalog
        .templates()
        .into_iter()
        .find(|template| {
            template.adapter_id == adapter_id
                && template.remote_model_id == remote_model_id
                && template.kind == "image"
        })
        .and_then(|template| template.image_sizing)
        .is_some_and(|sizing| {
            sizing
                .supported_sizes()
                .iter()
                .any(|supported| supported == size)
        })
}

fn prepare_media(
    storage: &dyn Storage,
    names: &[String],
    model_key: &str,
) -> Result<Vec<PreparedMedia>, DesktopError> {
    // Stable dedupe first (keep first occurrence, preserve business order),
    // then reject over-limit inputs before reading a 17th file.
    let mut seen = std::collections::BTreeSet::new();
    let mut unique = Vec::with_capacity(names.len());
    for name in names {
        if seen.insert(name.as_str()) {
            unique.push(name.as_str());
        }
    }
    let max_count = u64::try_from(media::MAX_REFERENCE_IMAGES)
        .map_err(|_| media_limit_error(model_key, 0, 0))?;
    let actual_count =
        u64::try_from(unique.len()).map_err(|_| media_limit_error(model_key, 0, 0))?;
    if actual_count > max_count {
        return Err(media_limit_error(model_key, max_count, actual_count));
    }

    let mut prepared = Vec::with_capacity(unique.len());
    let mut total: u64 = 0;
    for name in unique {
        let kind = media::validate_media_file_name(name)
            .map_err(|_| invalid_file("参考图片文件名无效"))?;
        if kind != media::MediaKind::Image {
            return Err(invalid_file("v1 只支持图片参考"));
        }
        let file = ManagedFile::new(ManagedDirectory::Images, name)
            .map_err(|_| invalid_file("参考图片文件名无效"))?;
        // One bounded read is the only file access. The Vec becomes the shared
        // immutable Arc first; probe, digest and the adapter-facing buffer then
        // all read that same allocation.
        let bytes = storage
            .read_bounded(&file, MAX_IMAGE_BYTES)
            .map_err(|_| invalid_file("参考图片不可读或超过 25 MB"))?;
        let bytes: Arc<[u8]> = Arc::from(bytes.into_boxed_slice());
        // The production constructor probes magic/extension/size and computes
        // the digest on this same Arc; no earlier "validated" flag is trusted.
        let prepared_media =
            PreparedMedia::from_validated("image", name, bytes).map_err(invalid_file)?;
        let added = u64::try_from(prepared_media.bytes().len())
            .map_err(|_| invalid_file("参考图片字节数异常"))?;
        total = total.checked_add(added).ok_or_else(|| {
            media_limit_error(model_key, media::MAX_REFERENCE_IMAGE_BYTES_TOTAL, u64::MAX)
        })?;
        if total > media::MAX_REFERENCE_IMAGE_BYTES_TOTAL {
            return Err(media_limit_error(
                model_key,
                media::MAX_REFERENCE_IMAGE_BYTES_TOTAL,
                total,
            ));
        }
        prepared.push(prepared_media);
    }
    Ok(prepared)
}

fn model_not_configured() -> DesktopError {
    DesktopError::new(
        ErrorCode::ProviderError,
        Some(ErrorDetail::ModelNotConfigured),
        "没有可用的图片模型",
    )
}

fn provider_not_configured() -> DesktopError {
    DesktopError::new(
        ErrorCode::ProviderError,
        Some(ErrorDetail::ProviderNotConfigured),
        "图片服务商未启用",
    )
}

fn unsupported_image_size() -> DesktopError {
    DesktopError::new(
        ErrorCode::InvalidInput,
        Some(ErrorDetail::UnsupportedImageSize),
        "当前图片模型不支持所选尺寸",
    )
}

fn unsupported_provider(message: &'static str) -> DesktopError {
    DesktopError::new(ErrorCode::UnsupportedProvider, None, message)
}

fn not_found(message: &'static str) -> DesktopError {
    DesktopError::new(ErrorCode::NotFound, None, message)
}

fn media_limit_error(model_key: &str, limit: u64, actual: u64) -> DesktopError {
    invalid_input("参考图片数量或总字节超出上限").with_context(ErrorContext::MediaLimit {
        modality: String::from("image"),
        model_key: model_key.to_owned(),
        limit,
        actual,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        ApplyGraphOperationRequest, CanvasNode, ConfigRevision, CoreApp, CoreAppConfig,
        CreateDocumentRequest, GraphOperation, ModelConfigInput, ModelKind, ModelRoutes,
        ProviderConfigInput, SetModelConfigRequest,
    };
    use crate::atomic::{AtomicWriteError, NewWriteError, WritePolicy};
    use crate::layout::NativeLayout;
    use crate::managed::ManagedFile;
    use crate::runtime::{FileStorage, SharedStorage, Storage, SystemClock};
    use crate::secret::SecretStore;
    use crate::synthetic_store::SyntheticSecretStore;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::io;
    use std::sync::{Arc, Mutex};

    const PROVIDER: &str = "fixture-provider";
    const MODEL_2: &str = "fixture-provider:gpt-image-2";
    const MODEL_15: &str = "fixture-provider:gpt-image-1.5";
    const IMAGE_A: &str = "11111111-1111-4111-8111-111111111111.png";
    const IMAGE_B: &str = "22222222-2222-4222-8222-222222222222.png";
    const V1_HASH: &str =
        "input-v1:sha256:ee90be454b57e104a4b9df7d441ccdabb50149efabd4c0b808cfa1fd3c7454cb";
    const V5_HASH: &str =
        "input-v1:sha256:460a006571b816c9318117bc44424370ba22c9c61e031439413acc66770e7557";
    const PNG: &[u8] = include_bytes!(
        "../../../docs/migration/fixtures/stage3/variants/missing-media/library/images/22222222-2222-4222-8222-222222222222.png"
    );

    fn temp_layout(name: &str) -> NativeLayout {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = base.join(format!("drawcanvas-m3p-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        NativeLayout::new(dir).unwrap()
    }

    fn open_app(name: &str, run_mode: RunMode, injected: bool) -> (CoreApp, NativeLayout) {
        let layout = temp_layout(name);
        let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
        let credentials: Arc<dyn SecretStore + Send + Sync> = Arc::new(SyntheticSecretStore::new());
        let app = CoreApp::with_io_and_credentials(
            CoreAppConfig {
                run_mode,
                layout: layout.clone(),
            },
            Arc::new(SystemClock),
            storage,
            credentials,
            injected,
        )
        .unwrap();
        (app, layout)
    }

    fn seed_config(
        app: &CoreApp,
        models: &[(&str, &str, bool)],
        routes: &[&str],
        provider_enabled: bool,
    ) {
        app.set_model_config(SetModelConfigRequest {
            expected_config_revision: ConfigRevision::new(0).unwrap(),
            providers: vec![ProviderConfigInput {
                provider_id: String::from(PROVIDER),
                adapter_id: String::from("openai"),
                display_name: String::from("Fixture"),
                base_url: String::from("https://api.openai.com/v1"),
                enabled: provider_enabled,
            }],
            models: models
                .iter()
                .map(|(key, remote, enabled)| ModelConfigInput {
                    model_key: (*key).to_string(),
                    provider_id: String::from(PROVIDER),
                    remote_model_id: (*remote).to_string(),
                    kind: ModelKind::Image,
                    display_name: (*remote).to_string(),
                    enabled: *enabled,
                })
                .collect(),
            routes: ModelRoutes {
                image: routes.iter().map(|key| (*key).to_string()).collect(),
                video: Vec::new(),
                chat: Vec::new(),
                audio: Vec::new(),
            },
        })
        .unwrap();
    }

    fn document_with_node(app: &CoreApp, node_type: &str, id: &str) -> String {
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let node: CanvasNode = serde_json::from_value(json!({
            "type": node_type,
            "id": id,
            "title": "结果",
            "x": 0,
            "y": 0
        }))
        .unwrap();
        app.apply_graph_operation(ApplyGraphOperationRequest {
            document_id: created.document_id.clone(),
            expected_revision: created.revision,
            operation: GraphOperation::AddNode { node },
        })
        .unwrap();
        created.document_id
    }

    fn request(document_id: &str, node_id: &str) -> SubmitImageTaskRequest {
        SubmitImageTaskRequest {
            document_id: document_id.to_string(),
            node_id: node_id.to_string(),
            batch_index: 0,
            prompt: String::from("一只在月光下打盹的橘猫"),
            model_key: None,
            size: String::from("1024x1024"),
            reference_image_file_names: None,
        }
    }

    fn write_media(layout: &NativeLayout, name: &str, bytes: &[u8]) {
        let directory = layout.root().join("library").join("images");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(name), bytes).unwrap();
    }

    fn sha_hex(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        let mut out = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
        }
        out
    }

    fn expect_error(
        result: Result<PreparedImageTask, DesktopError>,
        code: ErrorCode,
        detail: Option<ErrorDetail>,
    ) -> DesktopError {
        let error = result.expect_err("preparation must fail");
        assert_eq!(error.code(), code, "{error}");
        assert_eq!(error.detail(), detail, "{error}");
        error
    }

    fn cleanup(layout: &NativeLayout) {
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn v1_vector_uses_the_actual_configured_route() {
        let (app, layout) = open_app("v1", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[MODEL_2], true);
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let prepared = app
            .prepare_image_task(&request(&document_id, "image-task-fixture"))
            .expect("v1 preparation");
        assert_eq!(prepared.input_revision(), V1_HASH);
        assert_eq!(prepared.document_id(), document_id);
        assert_eq!(prepared.node_id(), "image-task-fixture");
        assert_eq!(prepared.batch_index(), 0);
        assert_eq!(prepared.route().provider_id(), PROVIDER);
        assert_eq!(prepared.route().adapter_id(), "openai");
        assert_eq!(prepared.route().model_key(), MODEL_2);
        assert_eq!(prepared.route().remote_model_id(), "gpt-image-2");
        assert_eq!(prepared.route().route_candidate_index(), 0);
        assert_eq!(prepared.route().execution_mode(), RunMode::Mock);
        assert!(prepared.request().media().is_empty());
        let value = prepared.request().snapshot().to_value().unwrap();
        assert_eq!(value["prompt"], "一只在月光下打盹的橘猫");
        assert_eq!(value["parameters"]["size"], "1024x1024");
        assert_eq!(value["providerId"], PROVIDER);
        cleanup(&layout);
    }

    #[test]
    fn v5_unicode_prompt_is_hashed_without_normalization() {
        let (app, layout) = open_app("v5", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[MODEL_2], true);
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let mut request = request(&document_id, "image-task-fixture");
        request.prompt = String::from("引号\" 反斜杠\\ 换行\n 制表\t 控制\u{1} 表情😀 组合é");
        request.size = String::from("auto");
        let prepared = app.prepare_image_task(&request).expect("v5 preparation");
        assert_eq!(prepared.input_revision(), V5_HASH);
        let value = prepared.request().snapshot().to_value().unwrap();
        assert_eq!(value["prompt"], request.prompt);
        assert_eq!(value["parameters"]["size"], "auto");
        cleanup(&layout);
    }

    #[test]
    fn default_route_skips_a_size_unsupported_candidate() {
        let (app, layout) = open_app("default-skip", RunMode::Mock, true);
        seed_config(
            &app,
            &[
                (MODEL_15, "gpt-image-1.5", true),
                (MODEL_2, "gpt-image-2", true),
            ],
            &[MODEL_15, MODEL_2],
            true,
        );
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let mut request = request(&document_id, "image-task-fixture");
        request.size = String::from("2048x2048");
        let prepared = app.prepare_image_task(&request).expect("second candidate");
        assert_eq!(prepared.route().model_key(), MODEL_2);
        assert_eq!(prepared.route().route_candidate_index(), 1);
        cleanup(&layout);
    }

    #[test]
    fn explicit_model_never_switches_or_downgrades_size() {
        let (app, layout) = open_app("explicit-size", RunMode::Mock, true);
        seed_config(
            &app,
            &[
                (MODEL_15, "gpt-image-1.5", true),
                (MODEL_2, "gpt-image-2", true),
            ],
            &[MODEL_15, MODEL_2],
            true,
        );
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let mut request = request(&document_id, "image-task-fixture");
        request.model_key = Some(String::from(MODEL_15));
        request.size = String::from("2048x2048");
        expect_error(
            app.prepare_image_task(&request),
            ErrorCode::InvalidInput,
            Some(ErrorDetail::UnsupportedImageSize),
        );
        cleanup(&layout);
    }

    #[test]
    fn default_all_candidates_size_unsupported_is_distinct() {
        let (app, layout) = open_app("default-size", RunMode::Mock, true);
        seed_config(
            &app,
            &[(MODEL_15, "gpt-image-1.5", true)],
            &[MODEL_15],
            true,
        );
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let mut request = request(&document_id, "image-task-fixture");
        request.size = String::from("2048x2048");
        expect_error(
            app.prepare_image_task(&request),
            ErrorCode::InvalidInput,
            Some(ErrorDetail::UnsupportedImageSize),
        );
        cleanup(&layout);
    }

    #[test]
    fn no_route_is_model_not_configured() {
        let (app, layout) = open_app("no-route", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", false)], &[], true);
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let mut request = request(&document_id, "image-task-fixture");
        request.model_key = Some(String::from(MODEL_2));
        expect_error(
            app.prepare_image_task(&request),
            ErrorCode::ProviderError,
            Some(ErrorDetail::ModelNotConfigured),
        );
        cleanup(&layout);
    }

    #[test]
    fn disabled_provider_is_provider_not_configured() {
        let (app, layout) = open_app("provider-disabled", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[], false);
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let mut request = request(&document_id, "image-task-fixture");
        request.model_key = Some(String::from(MODEL_2));
        expect_error(
            app.prepare_image_task(&request),
            ErrorCode::ProviderError,
            Some(ErrorDetail::ProviderNotConfigured),
        );
        cleanup(&layout);
    }

    #[test]
    fn target_must_be_an_existing_image_node() {
        let (app, layout) = open_app("target-node", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[MODEL_2], true);
        let document_id = document_with_node(&app, "note", "note-1");
        let note = request(&document_id, "note-1");
        expect_error(app.prepare_image_task(&note), ErrorCode::InvalidInput, None);
        let missing = request(&document_id, "missing-node");
        expect_error(app.prepare_image_task(&missing), ErrorCode::NotFound, None);
        let missing_document = request("missing-document", "image-task-fixture");
        expect_error(
            app.prepare_image_task(&missing_document),
            ErrorCode::NotFound,
            None,
        );
        cleanup(&layout);
    }

    #[test]
    fn prompt_and_batch_bounds_are_checked_without_truncation() {
        let (app, layout) = open_app("bounds", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[MODEL_2], true);
        let document_id = document_with_node(&app, "image", "image-task-fixture");

        let mut whitespace = request(&document_id, "image-task-fixture");
        whitespace.prompt = String::from("   ");
        expect_error(
            app.prepare_image_task(&whitespace),
            ErrorCode::InvalidInput,
            None,
        );

        let mut too_long = request(&document_id, "image-task-fixture");
        too_long.prompt = "x".repeat(20_001);
        expect_error(
            app.prepare_image_task(&too_long),
            ErrorCode::InvalidInput,
            None,
        );

        let mut max_len = request(&document_id, "image-task-fixture");
        max_len.prompt = "x".repeat(20_000);
        assert!(app.prepare_image_task(&max_len).is_ok());

        let mut batch = request(&document_id, "image-task-fixture");
        batch.batch_index = 4;
        expect_error(
            app.prepare_image_task(&batch),
            ErrorCode::InvalidInput,
            None,
        );

        let mut last_batch = request(&document_id, "image-task-fixture");
        last_batch.batch_index = 3;
        assert!(app.prepare_image_task(&last_batch).is_ok());

        let mut empty_size = request(&document_id, "image-task-fixture");
        empty_size.size.clear();
        expect_error(
            app.prepare_image_task(&empty_size),
            ErrorCode::InvalidInput,
            None,
        );
        cleanup(&layout);
    }

    #[test]
    fn media_is_deduped_read_once_and_bound_to_the_snapshot() {
        struct CountingStorage {
            inner: FileStorage,
            reads: Mutex<Vec<String>>,
        }
        impl CountingStorage {
            fn new(layout: &NativeLayout) -> Self {
                Self {
                    inner: FileStorage::open(layout).unwrap(),
                    reads: Mutex::new(Vec::new()),
                }
            }
            fn reads_of(&self, name: &str) -> usize {
                self.reads
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|read| *read == name)
                    .count()
            }
        }
        impl Storage for CountingStorage {
            fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> io::Result<Vec<u8>> {
                self.reads.lock().unwrap().push(file.name().to_owned());
                self.inner.read_bounded(file, max_bytes)
            }
            fn exists(&self, file: &ManagedFile) -> bool {
                self.inner.exists(file)
            }
            fn write_atomic(
                &self,
                file: &ManagedFile,
                bytes: &[u8],
                policy: WritePolicy,
            ) -> Result<(), AtomicWriteError> {
                self.inner.write_atomic(file, bytes, policy)
            }
            fn write_new(
                &self,
                file: &ManagedFile,
                bytes: &[u8],
                policy: WritePolicy,
            ) -> Result<(), NewWriteError> {
                self.inner.write_new(file, bytes, policy)
            }
            fn confirm_durable(&self, file: &ManagedFile) -> io::Result<()> {
                self.inner.confirm_durable(file)
            }
        }

        let layout = temp_layout("media");
        let storage = Arc::new(CountingStorage::new(&layout));
        let shared: SharedStorage = storage.clone();
        let credentials: Arc<dyn SecretStore + Send + Sync> = Arc::new(SyntheticSecretStore::new());
        let app = CoreApp::with_io_and_credentials(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            Arc::new(SystemClock),
            shared,
            credentials,
            true,
        )
        .unwrap();
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[MODEL_2], true);
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        write_media(&layout, IMAGE_A, PNG);
        write_media(&layout, IMAGE_B, PNG);

        let mut request = request(&document_id, "image-task-fixture");
        request.reference_image_file_names = Some(vec![
            String::from(IMAGE_A),
            String::from(IMAGE_A),
            String::from(IMAGE_B),
        ]);
        let prepared = app.prepare_image_task(&request).expect("two deduped media");
        assert_eq!(prepared.request().media().len(), 2);
        assert_eq!(prepared.request().media()[0].file_name(), IMAGE_A);
        assert_eq!(prepared.request().media()[1].file_name(), IMAGE_B);
        assert_eq!(prepared.request().media()[0].content_sha256(), sha_hex(PNG));
        assert_eq!(prepared.request().media()[1].content_sha256(), sha_hex(PNG));
        assert_eq!(prepared.request().media()[0].bytes(), PNG);
        // The digest is computed over the same shared Arc the adapter receives.
        let shared = prepared.request().media()[0].shared_bytes();
        assert_eq!(
            prepared.request().media()[0].content_sha256(),
            sha_hex(shared)
        );
        assert_eq!(storage.reads_of(IMAGE_A), 1, "A must be read once");
        assert_eq!(storage.reads_of(IMAGE_B), 1, "B must be read once");
        let value = prepared.request().snapshot().to_value().unwrap();
        assert_eq!(value["media"][0]["fileName"], IMAGE_A);
        assert_eq!(value["media"][1]["fileName"], IMAGE_B);
        assert_eq!(value["media"][0]["contentSha256"], sha_hex(PNG));
        cleanup(&layout);
    }

    #[test]
    fn media_count_limit_rejects_before_reading() {
        let (app, layout) = open_app("media-count", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[MODEL_2], true);
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let mut request = request(&document_id, "image-task-fixture");
        request.reference_image_file_names = Some(
            (0..17)
                .map(|index| format!("11111111-1111-4111-8111-{index:012x}.png"))
                .collect(),
        );
        let error = expect_error(
            app.prepare_image_task(&request),
            ErrorCode::InvalidInput,
            None,
        );
        match error.context() {
            Some(ErrorContext::MediaLimit {
                modality,
                limit,
                actual,
                ..
            }) => {
                assert_eq!(modality, "image");
                assert_eq!(*limit, u64::try_from(media::MAX_REFERENCE_IMAGES).unwrap());
                assert_eq!(*actual, 17);
            }
            other => panic!("expected media_limit context, got {other:?}"),
        }
        cleanup(&layout);
    }

    #[test]
    fn media_total_limit_is_checked_with_checked_arithmetic() {
        let (app, layout) = open_app("media-total", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[MODEL_2], true);
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let mut large = vec![0_u8; 23 * 1024 * 1024];
        large[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        write_media(&layout, IMAGE_A, &large);
        write_media(&layout, IMAGE_B, &large);
        let mut request = request(&document_id, "image-task-fixture");
        request.reference_image_file_names =
            Some(vec![String::from(IMAGE_A), String::from(IMAGE_B)]);
        let error = expect_error(
            app.prepare_image_task(&request),
            ErrorCode::InvalidInput,
            None,
        );
        assert!(matches!(
            error.context(),
            Some(ErrorContext::MediaLimit { limit, actual, .. })
                if *limit == media::MAX_REFERENCE_IMAGE_BYTES_TOTAL
                    && *actual > media::MAX_REFERENCE_IMAGE_BYTES_TOTAL
        ));
        cleanup(&layout);
    }

    #[test]
    fn invalid_or_missing_media_is_a_file_error_without_leaking_paths() {
        let (app, layout) = open_app("media-bad", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[MODEL_2], true);
        let document_id = document_with_node(&app, "image", "image-task-fixture");

        let mut invalid_name = request(&document_id, "image-task-fixture");
        invalid_name.reference_image_file_names = Some(vec![String::from("not-a-uuid.png")]);
        expect_error(
            app.prepare_image_task(&invalid_name),
            ErrorCode::InvalidFile,
            None,
        );

        let mut video = request(&document_id, "image-task-fixture");
        video.reference_image_file_names = Some(vec![String::from(
            "33333333-3333-4333-8333-333333333333.mp4",
        )]);
        expect_error(app.prepare_image_task(&video), ErrorCode::InvalidFile, None);

        let mut missing = request(&document_id, "image-task-fixture");
        missing.reference_image_file_names = Some(vec![String::from(IMAGE_A)]);
        let error = expect_error(
            app.prepare_image_task(&missing),
            ErrorCode::InvalidFile,
            None,
        );
        let display = error.to_string();
        assert!(!display.contains(&layout.root().display().to_string()));
        assert!(!display.contains("一只在月光下打盹的橘猫"));
        cleanup(&layout);
    }

    #[test]
    fn real_mode_and_uninjected_mock_reject_before_config() {
        let (real, real_layout) = open_app("real", RunMode::Real, true);
        let request = request("missing-document", "image-task-fixture");
        expect_error(
            real.prepare_image_task(&request),
            ErrorCode::UnsupportedProvider,
            None,
        );
        cleanup(&real_layout);

        let (uninjected, uninjected_layout) = open_app("uninjected", RunMode::Mock, false);
        expect_error(
            uninjected.prepare_image_task(&request),
            ErrorCode::UnsupportedProvider,
            None,
        );
        cleanup(&uninjected_layout);
    }

    #[test]
    fn preparation_does_not_write_tasks_documents_or_media() {
        let (app, layout) = open_app("side-effects", RunMode::Mock, true);
        seed_config(&app, &[(MODEL_2, "gpt-image-2", true)], &[MODEL_2], true);
        let document_id = document_with_node(&app, "image", "image-task-fixture");
        let before = app
            .get_document_snapshot(crate::api::GetDocumentSnapshotRequest {
                document_id: document_id.clone(),
            })
            .unwrap();
        let media_before = std::fs::read_dir(layout.root().join("library/images"))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert!(!layout.task_table_path().exists());

        let prepared = app
            .prepare_image_task(&request(&document_id, "image-task-fixture"))
            .expect("preparation");
        assert_eq!(prepared.input_revision(), V1_HASH);

        let after = app
            .get_document_snapshot(crate::api::GetDocumentSnapshotRequest { document_id })
            .unwrap();
        assert_eq!(after.session.revision, before.session.revision);
        assert_eq!(after.document.updated_at, before.document.updated_at);
        assert!(!layout.task_table_path().exists());
        let media_after = std::fs::read_dir(layout.root().join("library/images"))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(media_after, media_before);
        cleanup(&layout);
    }
}
