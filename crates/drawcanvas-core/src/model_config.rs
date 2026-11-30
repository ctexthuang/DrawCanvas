//! Model v8 configuration document (contract §14.4.2, U13–U17).
//!
//! Private module: `CoreApp` provides orchestration, revision/conflict handling
//! and serialized commits; this module owns the on-disk v8 shape and the pure
//! transformations:
//!
//! - bounded load/validation (`settings/model-config.json`, top-level
//!   `schemaVersion:8`, independent `_native {schemaVersion:1}`);
//! - non-sensitive provider/model/route projection;
//! - editable-request validation and the upsert merge that preserves every
//!   field the editable projection does not expose (`encryptedApiKey`,
//!   discovered/manual/hidden models, unknown-but-preserved v8 fields);
//! - serialization, including the internal `_native` metadata object.
//!
//! A missing file is an empty v8 with revision 0 and is never created by a
//! read. A corrupt file (bad JSON/UTF-8/duplicate keys, unsupported top-level
//! version, invalid `_native`) fails with `INVALID_FILE` and is never silently
//! reset.

use crate::api::{
    MAX_SAFE_REVISION, ModelConfigInput, ModelKind, ModelRoutes, ProviderConfigInput,
    SetModelConfigRequest,
};
use crate::error::{DesktopError, DesktopResult, ErrorCode};
use crate::json;
use crate::managed::{ManagedDirectory, ManagedFile};
use crate::model_catalog::ModelCatalog;
use crate::runtime::Storage;
use crate::secret::SecretRef;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

pub(crate) const MODEL_CONFIG_FILE_NAME: &str = "model-config.json";
/// Contract-approved bound for this batch: same 20 MiB/depth-64 limits as the
/// document reader (`stage3-review.md` §9.14), not a new value.
pub(crate) const MAX_MODEL_CONFIG_BYTES: usize = json::DOCUMENT_MAX_BYTES;
pub(crate) const MAX_MODEL_CONFIG_DEPTH: usize = json::MAX_DEPTH;
pub(crate) const MODEL_SCHEMA_VERSION: u64 = 8;
pub(crate) const NATIVE_SCHEMA_VERSION: u64 = 1;
/// Provider/model/route caps from core-contracts §4.2 and U14 validation.
pub(crate) const MAX_PROVIDERS: usize = 50;
pub(crate) const MAX_MODELS: usize = 1000;
pub(crate) const MAX_ROUTE_CANDIDATES: usize = 3;
pub(crate) const MAX_PROVIDER_ID_CHARS: usize = 128;
pub(crate) const MAX_PROVIDER_NAME_CHARS: usize = 100;
pub(crate) const MAX_BASE_URL_CHARS: usize = 2_000;
/// The only provider with a core-enforced fixed base URL in this batch.
pub(crate) const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
const MODEL_KINDS: [&str; 4] = ["image", "video", "chat", "audio"];
const ROUTE_NAMES: [&str; 4] = ["image", "video", "chat", "audio"];

#[derive(Clone)]
pub(crate) struct LoadedModelConfig {
    pub(crate) value: Value,
    pub(crate) revision: u64,
    pub(crate) secret_refs: BTreeMap<String, SecretRef>,
    pub(crate) pending_cleanup: Vec<SecretRef>,
    pub(crate) existed: bool,
}

/// Safe Debug projection: counts and flags only. The document body can contain
/// `encryptedApiKey` and secret references, so it must never be formatted.
impl fmt::Debug for LoadedModelConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadedModelConfig")
            .field("revision", &self.revision)
            .field("existed", &self.existed)
            .field("providers", &provider_records(&self.value).len())
            .field("models", &model_records(&self.value).len())
            .field("secret_ref_count", &self.secret_refs.len())
            .field("pending_cleanup_count", &self.pending_cleanup.len())
            .finish()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderRecord {
    pub(crate) id: String,
    pub(crate) adapter_id: String,
    pub(crate) name: String,
    pub(crate) base_url: String,
    pub(crate) enabled: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ModelRecord {
    pub(crate) key: String,
    pub(crate) provider_id: String,
    pub(crate) remote_model_id: String,
    pub(crate) kind: String,
    pub(crate) display_name: String,
    pub(crate) source: String,
    pub(crate) enabled: bool,
    /// Disk `available` tri-state: `false` is respected as unavailable, while
    /// a missing field stays `None` so catalog-resolved entries still work.
    pub(crate) stored_available: Option<bool>,
}

/// Core-owned fixed-address policy exposed to the read-only catalog projection;
/// the same function backs [`validate_base_url`] so UI never re-implements it.
pub(crate) fn fixed_base_url(adapter_id: &str) -> Option<&'static str> {
    (adapter_id == "openai").then_some(OPENAI_BASE_URL)
}

pub(crate) fn model_config_file() -> DesktopResult<ManagedFile> {
    ManagedFile::new(ManagedDirectory::Settings, MODEL_CONFIG_FILE_NAME)
        .map_err(|_| DesktopError::new(ErrorCode::IoError, None, "模型配置文件路径无效"))
}

/// Stable, non-path native root identity used as the credential-store
/// namespace component (plan D13). The raw path never enters a secret reference.
pub(crate) fn root_id(root: &Path) -> String {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        root.as_os_str().as_bytes()
    };
    #[cfg(not(unix))]
    let bytes = root.to_string_lossy().as_bytes();
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

pub(crate) fn empty() -> LoadedModelConfig {
    LoadedModelConfig {
        value: json!({
            "schemaVersion": MODEL_SCHEMA_VERSION,
            "providers": [],
            "models": [],
            "modelRoutes": {
                "image": {"modelKeys": []},
                "video": {"modelKeys": []},
                "chat": {"modelKeys": []},
                "audio": {"modelKeys": []},
            },
        }),
        revision: 0,
        secret_refs: BTreeMap::new(),
        pending_cleanup: Vec::new(),
        existed: false,
    }
}

/// Bounded load through the managed storage capability. A missing file is an
/// empty v8 and is not created. Size/shape violations are content constraints
/// (`INVALID_FILE`); real permission/device failures stay `IO_ERROR`.
pub(crate) fn load(storage: &dyn Storage) -> DesktopResult<LoadedModelConfig> {
    let file = model_config_file()?;
    match storage.read_bounded(&file, MAX_MODEL_CONFIG_BYTES as u64) {
        Ok(bytes) => {
            let mut loaded = parse(&bytes)?;
            loaded.existed = true;
            Ok(loaded)
        }
        Err(error) => match error.kind() {
            std::io::ErrorKind::NotFound => Ok(empty()),
            std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput => {
                Err(invalid_file("模型配置超过体积上限或不是普通文件"))
            }
            _ => Err(io_error("读取模型配置失败")),
        },
    }
}

fn parse(bytes: &[u8]) -> DesktopResult<LoadedModelConfig> {
    let value = json::parse_bounded(bytes, MAX_MODEL_CONFIG_BYTES, MAX_MODEL_CONFIG_DEPTH)
        .map_err(|error| invalid_file(format!("模型配置 JSON 无效: {}", error.message())))?;
    let root = value
        .as_object()
        .ok_or_else(|| invalid_file("模型配置不是 JSON 对象"))?;

    if root.get("schemaVersion").and_then(Value::as_u64) != Some(MODEL_SCHEMA_VERSION) {
        return Err(invalid_file("模型配置 schemaVersion 不受支持"));
    }

    let providers = root
        .get("providers")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid_file("模型配置 providers 缺失"))?;
    let mut provider_ids = BTreeSet::new();
    for provider in providers {
        let object = provider
            .as_object()
            .ok_or_else(|| invalid_file("模型配置 provider 条目无效"))?;
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_file("模型配置 provider.id 缺失"))?;
        if !valid_provider_id(id) {
            return Err(invalid_file("模型配置 provider.id 无效"));
        }
        if !provider_ids.insert(id.to_string()) {
            return Err(invalid_file("模型配置 provider.id 重复"));
        }
        for field in ["adapterId", "name", "baseUrl"] {
            if object.get(field).and_then(Value::as_str).is_none() {
                return Err(invalid_file(format!("模型配置 provider.{field} 缺失")));
            }
        }
    }

    let models = root
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid_file("模型配置 models 缺失"))?;
    let mut model_keys = BTreeSet::new();
    for model in models {
        let object = model
            .as_object()
            .ok_or_else(|| invalid_file("模型配置 model 条目无效"))?;
        let key = object
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_file("模型配置 model.key 缺失"))?;
        let provider_id = object
            .get("providerId")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_file("模型配置 model.providerId 缺失"))?;
        let remote_model_id = object
            .get("remoteModelId")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_file("模型配置 model.remoteModelId 缺失"))?;
        if key != format!("{provider_id}:{remote_model_id}") {
            return Err(invalid_file("模型配置 model.key 与身份字段不一致"));
        }
        if !model_keys.insert(key.to_string()) {
            return Err(invalid_file("模型配置 model.key 重复"));
        }
        let kind = object
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_file("模型配置 model.kind 缺失"))?;
        if !MODEL_KINDS.contains(&kind) {
            return Err(invalid_file("模型配置 model.kind 无效"));
        }
        if let Some(source) = object.get("source") {
            match source.as_str() {
                Some("builtin" | "discovered" | "manual") => {}
                _ => return Err(invalid_file("模型配置 model.source 无效")),
            }
        }
    }

    let routes = root
        .get("modelRoutes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid_file("模型配置 modelRoutes 缺失"))?;
    for name in ROUTE_NAMES {
        let Some(entry) = routes.get(name) else {
            continue;
        };
        let object = entry
            .as_object()
            .ok_or_else(|| invalid_file("模型配置 modelRoutes 条目无效"))?;
        if let Some(keys) = object.get("modelKeys") {
            let array = keys
                .as_array()
                .ok_or_else(|| invalid_file("模型配置 modelRoutes.modelKeys 无效"))?;
            if !array.iter().all(|key| key.as_str().is_some()) {
                return Err(invalid_file("模型配置 modelRoutes.modelKeys 无效"));
            }
        }
    }

    let mut revision = 0;
    let mut secret_refs = BTreeMap::new();
    let mut pending_cleanup = Vec::new();
    if let Some(native) = root.get("_native") {
        let object = native
            .as_object()
            .ok_or_else(|| invalid_file("模型配置 _native 无效"))?;
        if object.get("schemaVersion").and_then(Value::as_u64) != Some(NATIVE_SCHEMA_VERSION) {
            return Err(invalid_file("模型配置 _native.schemaVersion 不受支持"));
        }
        revision = object
            .get("configRevision")
            .and_then(Value::as_u64)
            .ok_or_else(|| invalid_file("模型配置 _native.configRevision 缺失"))?;
        if revision > MAX_SAFE_REVISION {
            return Err(invalid_file("模型配置 _native.configRevision 超出范围"));
        }
        if let Some(references) = object.get("secretRefs") {
            let map = references
                .as_object()
                .ok_or_else(|| invalid_file("模型配置 _native.secretRefs 无效"))?;
            for (provider_id, reference) in map {
                let reference = reference
                    .as_str()
                    .ok_or_else(|| invalid_file("模型配置 _native.secretRefs 无效"))?;
                let reference = SecretRef::new(reference)
                    .map_err(|_| invalid_file("模型配置 _native.secretRefs 无效"))?;
                secret_refs.insert(provider_id.clone(), reference);
            }
        }
        if let Some(pending) = object.get("pendingSecretCleanup") {
            let array = pending
                .as_array()
                .ok_or_else(|| invalid_file("模型配置 _native.pendingSecretCleanup 无效"))?;
            for reference in array {
                let reference = reference
                    .as_str()
                    .ok_or_else(|| invalid_file("模型配置 _native.pendingSecretCleanup 无效"))?;
                pending_cleanup.push(
                    SecretRef::new(reference)
                        .map_err(|_| invalid_file("模型配置 _native.pendingSecretCleanup 无效"))?,
                );
            }
        }
    }

    Ok(LoadedModelConfig {
        value,
        revision,
        secret_refs,
        pending_cleanup,
        existed: false,
    })
}

pub(crate) fn provider_records(value: &Value) -> Vec<ProviderRecord> {
    value
        .get("providers")
        .and_then(Value::as_array)
        .map(|providers| {
            providers
                .iter()
                .filter_map(|provider| {
                    let object = provider.as_object()?;
                    Some(ProviderRecord {
                        id: object.get("id")?.as_str()?.to_string(),
                        adapter_id: object.get("adapterId")?.as_str()?.to_string(),
                        name: object.get("name")?.as_str()?.to_string(),
                        base_url: object.get("baseUrl")?.as_str()?.to_string(),
                        enabled: object.get("enabled").and_then(Value::as_bool) == Some(true),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn model_records(value: &Value) -> Vec<ModelRecord> {
    value
        .get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .filter_map(|model| {
                    let object = model.as_object()?;
                    Some(ModelRecord {
                        key: object.get("key")?.as_str()?.to_string(),
                        provider_id: object.get("providerId")?.as_str()?.to_string(),
                        remote_model_id: object.get("remoteModelId")?.as_str()?.to_string(),
                        kind: object.get("kind")?.as_str()?.to_string(),
                        display_name: object
                            .get("displayName")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        source: object
                            .get("source")
                            .and_then(Value::as_str)
                            .unwrap_or("builtin")
                            .to_string(),
                        enabled: object.get("enabled").and_then(Value::as_bool) == Some(true),
                        stored_available: object.get("available").and_then(Value::as_bool),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn routes(value: &Value) -> ModelRoutes {
    ModelRoutes {
        image: route_keys(value, "image"),
        video: route_keys(value, "video"),
        chat: route_keys(value, "chat"),
        audio: route_keys(value, "audio"),
    }
}

fn route_keys(value: &Value, name: &str) -> Vec<String> {
    value
        .get("modelRoutes")
        .and_then(Value::as_object)
        .and_then(|routes| routes.get(name))
        .and_then(Value::as_object)
        .and_then(|entry| entry.get("modelKeys"))
        .and_then(Value::as_array)
        .map(|keys| {
            keys.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// `(adapterId, remoteModelId, kind)` lookup against the frozen D10 catalog.
pub(crate) fn catalog_kind(
    catalog: &ModelCatalog,
    adapter_id: &str,
    remote_model_id: &str,
    kind: &str,
) -> bool {
    catalog.has_model_kind(adapter_id, remote_model_id, kind)
}

/// Conservative effective availability used by both routing and readiness:
/// the D10 catalog must confirm `(adapterId, remoteModelId, kind)` and the disk
/// entry must not say `available:false`. A missing disk flag stays catalog-
/// driven (new builtin entries), but an explicit `false` is never reset here.
pub(crate) fn effective_available(
    catalog: &ModelCatalog,
    adapter_id: &str,
    remote_model_id: &str,
    kind: &str,
    stored_available: Option<bool>,
) -> bool {
    stored_available != Some(false) && catalog_kind(catalog, adapter_id, remote_model_id, kind)
}

pub(crate) fn kind_str(kind: ModelKind) -> &'static str {
    match kind {
        ModelKind::Image => "image",
        ModelKind::Video => "video",
        ModelKind::Chat => "chat",
        ModelKind::Audio => "audio",
    }
}

/// Apply the non-sensitive editable request projection to the loaded document.
///
/// The returned document is the merge result with the existing `_native`
/// object untouched; the caller decides `changed`, bumps the revision and
/// publishes. Upsert semantics: providers are matched by `providerId`, models
/// by `modelKey`; every loaded entry omitted from the request is preserved
/// verbatim, including `encryptedApiKey`, discovered/manual entries and fields
/// this projection cannot edit.
pub(crate) fn apply_editable_request(
    loaded: &LoadedModelConfig,
    request: &SetModelConfigRequest,
    catalog: &ModelCatalog,
) -> DesktopResult<Value> {
    if request.providers.len() > MAX_PROVIDERS {
        return Err(invalid_input("服务商数量超过上限"));
    }
    if request.models.len() > MAX_MODELS {
        return Err(invalid_input("模型数量超过上限"));
    }

    let mut request_provider_ids = BTreeSet::new();
    for provider in &request.providers {
        validate_provider_input(provider, catalog)?;
        if !request_provider_ids.insert(provider.provider_id.as_str()) {
            return Err(invalid_input("服务商 ID 重复"));
        }
    }
    let mut request_model_keys = BTreeSet::new();
    for model in &request.models {
        validate_model_input(model)?;
        if !request_model_keys.insert(model.model_key.as_str()) {
            return Err(invalid_input("模型 key 重复"));
        }
    }

    let existing_providers = provider_records(&loaded.value);
    let mut merged_providers: BTreeMap<String, (String, bool)> = existing_providers
        .iter()
        .map(|provider| {
            (
                provider.id.clone(),
                (provider.adapter_id.clone(), provider.enabled),
            )
        })
        .collect();
    for provider in &request.providers {
        merged_providers.insert(
            provider.provider_id.clone(),
            (provider.adapter_id.clone(), provider.enabled),
        );
    }
    if merged_providers.len() > MAX_PROVIDERS {
        return Err(invalid_input("服务商数量超过上限"));
    }

    for provider in &request.providers {
        let Some(existing) = existing_providers
            .iter()
            .find(|existing| existing.id == provider.provider_id)
        else {
            continue;
        };
        if existing.adapter_id != provider.adapter_id
            && loaded.secret_refs.contains_key(&provider.provider_id)
        {
            return Err(invalid_input(
                "该服务商已有原生凭据，需先清除凭据再变更适配器",
            ));
        }
    }

    let existing_models = model_records(&loaded.value);
    let mut merged_models: BTreeMap<String, ModelRecord> = existing_models
        .iter()
        .cloned()
        .map(|model| (model.key.clone(), model))
        .collect();
    for model in &request.models {
        let existing = merged_models.get(&model.model_key);
        if let Some(existing) = existing
            && (existing.provider_id != model.provider_id
                || existing.remote_model_id != model.remote_model_id
                || existing.kind != kind_str(model.kind))
        {
            return Err(invalid_input("模型身份字段不可修改"));
        }
        let adapter_id = merged_providers
            .get(&model.provider_id)
            .map(|(adapter_id, _)| adapter_id.clone())
            .ok_or_else(|| invalid_input("模型引用的服务商不存在"))?;
        if !catalog_kind(
            catalog,
            &adapter_id,
            &model.remote_model_id,
            kind_str(model.kind),
        ) {
            return Err(invalid_input("模型不在目录中或类型不匹配"));
        }
        merged_models.insert(
            model.model_key.clone(),
            ModelRecord {
                key: model.model_key.clone(),
                provider_id: model.provider_id.clone(),
                remote_model_id: model.remote_model_id.clone(),
                kind: kind_str(model.kind).to_string(),
                display_name: model.display_name.clone(),
                source: existing
                    .map_or_else(|| "builtin".to_string(), |value| value.source.clone()),
                enabled: model.enabled,
                stored_available: existing.and_then(|value| value.stored_available),
            },
        );
    }
    if merged_models.len() > MAX_MODELS {
        return Err(invalid_input("模型数量超过上限"));
    }

    for (modality, keys) in route_inputs(&request.routes) {
        if keys.len() > MAX_ROUTE_CANDIDATES {
            return Err(invalid_input("每类路由最多 3 个候选"));
        }
        let mut seen = BTreeSet::new();
        for key in keys {
            if !seen.insert(key.as_str()) {
                return Err(invalid_input("路由候选重复"));
            }
            let model = merged_models
                .get(key)
                .ok_or_else(|| invalid_input("路由引用的模型不存在"))?;
            if model.kind != modality {
                return Err(invalid_input("路由类别与模型类型不匹配"));
            }
            if !model.enabled {
                return Err(invalid_input("路由不能指向已禁用的模型"));
            }
            let (adapter_id, provider_enabled) = merged_providers
                .get(&model.provider_id)
                .map(|(adapter_id, enabled)| (adapter_id.as_str(), *enabled))
                .ok_or_else(|| invalid_input("路由引用的服务商不存在"))?;
            if !provider_enabled {
                return Err(invalid_input("路由不能指向已禁用的服务商"));
            }
            if !effective_available(
                catalog,
                adapter_id,
                &model.remote_model_id,
                modality,
                model.stored_available,
            ) {
                return Err(invalid_input("路由指向的模型不可用"));
            }
        }
    }

    let mut root = match loaded.value.clone() {
        Value::Object(root) => root,
        _ => return Err(invalid_file("模型配置不是 JSON 对象")),
    };

    let mut providers = take_array(&mut root, "providers")?;
    for provider in &request.providers {
        match providers.iter_mut().find(|value| {
            value.get("id").and_then(Value::as_str) == Some(provider.provider_id.as_str())
        }) {
            Some(Value::Object(existing)) => {
                insert_string(existing, "adapterId", &provider.adapter_id);
                insert_string(existing, "name", &provider.display_name);
                insert_string(existing, "baseUrl", &provider.base_url);
                existing.insert("enabled".to_string(), Value::Bool(provider.enabled));
            }
            Some(_) => return Err(invalid_file("模型配置 provider 条目无效")),
            None => providers.push(json!({
                "id": provider.provider_id,
                "name": provider.display_name,
                "adapterId": provider.adapter_id,
                "baseUrl": provider.base_url,
                "enabled": provider.enabled,
                "connectionStatus": "untested",
            })),
        }
    }
    root.insert("providers".to_string(), Value::Array(providers));

    let mut models = take_array(&mut root, "models")?;
    for model in &request.models {
        match models.iter_mut().find(|value| {
            value.get("key").and_then(Value::as_str) == Some(model.model_key.as_str())
        }) {
            Some(Value::Object(existing)) => {
                insert_string(existing, "displayName", &model.display_name);
                existing.insert("enabled".to_string(), Value::Bool(model.enabled));
            }
            Some(_) => return Err(invalid_file("模型配置 model 条目无效")),
            None => models.push(json!({
                "key": model.model_key,
                "providerId": model.provider_id,
                "remoteModelId": model.remote_model_id,
                "displayName": model.display_name,
                "kind": kind_str(model.kind),
                "enabled": model.enabled,
                "source": "builtin",
            })),
        }
    }
    root.insert("models".to_string(), Value::Array(models));

    let mut route_object = match root.remove("modelRoutes") {
        Some(Value::Object(object)) => object,
        _ => return Err(invalid_file("模型配置 modelRoutes 缺失")),
    };
    for (modality, keys) in route_inputs(&request.routes) {
        let entry = route_object
            .entry(modality.to_string())
            .or_insert_with(|| json!({ "modelKeys": [] }));
        match entry {
            Value::Object(object) => {
                object.insert(
                    "modelKeys".to_string(),
                    Value::Array(keys.iter().map(|key| Value::String(key.clone())).collect()),
                );
            }
            _ => {
                *entry = json!({ "modelKeys": keys });
            }
        }
    }
    root.insert("modelRoutes".to_string(), Value::Object(route_object));

    Ok(Value::Object(root))
}

fn route_inputs(routes: &ModelRoutes) -> [(&'static str, &Vec<String>); 4] {
    [
        ("image", &routes.image),
        ("video", &routes.video),
        ("chat", &routes.chat),
        ("audio", &routes.audio),
    ]
}

fn validate_provider_input(
    provider: &ProviderConfigInput,
    catalog: &ModelCatalog,
) -> DesktopResult<()> {
    if !valid_provider_id(&provider.provider_id) {
        return Err(invalid_input("服务商 ID 无效"));
    }
    let name_chars = provider.display_name.chars().count();
    if name_chars == 0 || name_chars > MAX_PROVIDER_NAME_CHARS {
        return Err(invalid_input("服务商名称长度无效"));
    }
    if !catalog
        .adapter_ids()
        .iter()
        .any(|adapter_id| adapter_id == &provider.adapter_id)
    {
        return Err(invalid_input("服务商适配器不受支持"));
    }
    validate_base_url(&provider.adapter_id, &provider.base_url)
}

fn validate_model_input(model: &ModelConfigInput) -> DesktopResult<()> {
    if !valid_provider_id(&model.provider_id) {
        return Err(invalid_input("服务商 ID 无效"));
    }
    if model.remote_model_id.is_empty() {
        return Err(invalid_input("远端模型 ID 不能为空"));
    }
    if model.model_key != format!("{}:{}", model.provider_id, model.remote_model_id) {
        return Err(invalid_input("模型 key 与服务商/远端模型不一致"));
    }
    Ok(())
}

/// Provider id rule from core-contracts §4.2: 1–128 chars, `[A-Za-z0-9-]`,
/// first character alphanumeric.
fn valid_provider_id(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let count = value.chars().count();
    count <= MAX_PROVIDER_ID_CHARS
        && first.is_ascii_alphanumeric()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
}

/// Base URL rule from core-contracts §4.2. Only the provider adapter sees HTTP,
/// and only for loopback hosts; `openai` is pinned to the official endpoint.
fn validate_base_url(adapter_id: &str, url: &str) -> DesktopResult<()> {
    let chars = url.chars().count();
    if chars == 0 || chars > MAX_BASE_URL_CHARS {
        return Err(invalid_input("服务商地址长度无效"));
    }
    if url.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return Err(invalid_input("服务商地址包含空白或控制字符"));
    }
    if url.contains('?') || url.contains('#') {
        return Err(invalid_input("服务商地址不得包含 query 或 hash"));
    }
    let (scheme, rest) = if let Some(rest) = url.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        ("http", rest)
    } else {
        return Err(invalid_input("服务商地址必须是 HTTP(S) URL"));
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() {
        return Err(invalid_input("服务商地址缺少主机"));
    }
    if authority.contains('@') {
        return Err(invalid_input("服务商地址不得包含用户名或密码"));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|ch| ch.is_ascii_digit()) => (host, Some(port)),
        _ => (authority, None),
    };
    if host.is_empty()
        || !host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-')
    {
        return Err(invalid_input("服务商地址主机无效"));
    }
    if let Some(port) = port {
        let parsed = port
            .parse::<u16>()
            .map_err(|_| invalid_input("服务商地址端口无效"))?;
        if parsed == 0 {
            return Err(invalid_input("服务商地址端口无效"));
        }
    }
    if scheme == "http" {
        let loopback = host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1";
        if adapter_id != "openai-sub2api" || !loopback {
            return Err(invalid_input("仅本机地址的服务商允许 HTTP"));
        }
    }
    if let Some(fixed) = fixed_base_url(adapter_id)
        && url != fixed
    {
        return Err(invalid_input("openai 服务商地址必须为固定官方地址"));
    }
    Ok(())
}

fn take_array(root: &mut Map<String, Value>, name: &str) -> DesktopResult<Vec<Value>> {
    match root.remove(name) {
        Some(Value::Array(values)) => Ok(values),
        _ => Err(invalid_file(format!("模型配置 {name} 缺失"))),
    }
}

fn insert_string(object: &mut Map<String, Value>, key: &str, value: &str) {
    object.insert(key.to_string(), Value::String(value.to_string()));
}

/// Serialize a merged document with the internal `_native` object. The caller
/// must have applied [`write_native`] first; output is bounded before publish.
pub(crate) fn serialize(document: &Value) -> DesktopResult<Vec<u8>> {
    let mut bytes =
        serde_json::to_vec_pretty(document).map_err(|_| invalid_input("模型配置无法序列化"))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_MODEL_CONFIG_BYTES {
        return Err(invalid_file("模型配置超出体积上限"));
    }
    Ok(bytes)
}

/// Write/replace the independent `_native` metadata object. It is not a
/// top-level schema version and never contains a secret value.
pub(crate) fn write_native(
    document: &mut Value,
    revision: u64,
    secret_refs: &BTreeMap<String, SecretRef>,
    pending_cleanup: &[SecretRef],
) -> DesktopResult<()> {
    let root = document
        .as_object_mut()
        .ok_or_else(|| invalid_file("模型配置不是 JSON 对象"))?;
    let mut native = match root.remove("_native") {
        Some(Value::Object(object)) => object,
        Some(_) => return Err(invalid_file("模型配置 _native 无效")),
        None => Map::new(),
    };
    native.insert(
        "schemaVersion".to_string(),
        Value::Number(NATIVE_SCHEMA_VERSION.into()),
    );
    native.insert("configRevision".to_string(), Value::Number(revision.into()));
    let references: Map<String, Value> = secret_refs
        .iter()
        .map(|(provider_id, reference)| {
            (
                provider_id.clone(),
                Value::String(reference.as_str().to_string()),
            )
        })
        .collect();
    native.insert("secretRefs".to_string(), Value::Object(references));
    native.insert(
        "pendingSecretCleanup".to_string(),
        Value::Array(
            pending_cleanup
                .iter()
                .map(|reference| Value::String(reference.as_str().to_string()))
                .collect(),
        ),
    );
    root.insert("_native".to_string(), Value::Object(native));
    Ok(())
}

fn invalid_input(message: impl AsRef<str>) -> DesktopError {
    DesktopError::new(ErrorCode::InvalidInput, None, message)
}

fn invalid_file(message: impl AsRef<str>) -> DesktopError {
    DesktopError::new(ErrorCode::InvalidFile, None, message)
}

fn io_error(message: impl AsRef<str>) -> DesktopError {
    DesktopError::new(ErrorCode::IoError, None, message)
}
