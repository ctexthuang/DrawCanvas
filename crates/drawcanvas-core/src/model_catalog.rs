//! D10 model-catalog consumer.
//!
//! Contract source: `docs/migration/core-contracts.md` §14.4.2 and
//! `docs/migration/model-catalog-contract.md`.
//!
//! The generated catalog is embedded at compile time. Verification order is
//! fixed: complete-file SHA-256 first (before parsing), then bounded parsing,
//! then schema/catalog/provenance/payload checks. The semantics fixture is
//! test-only and is verified by its own SHA-256.

#![allow(dead_code)]

use crate::error::{DesktopError, ErrorCode, ErrorDetail};
use crate::json;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub(crate) const MAX_CATALOG_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_CATALOG_DEPTH: usize = 32;

mod expected {
    #![allow(dead_code)]
    include!("../data/model-catalog.expected.rs");
}

const CATALOG_BYTES: &[u8] = include_bytes!("../data/model-catalog.json");
#[cfg(test)]
const SEMANTICS_BYTES: &[u8] = include_bytes!("../tests/fixtures/model-catalog-semantics.json");

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CatalogExpectation {
    pub(crate) schema_version: u32,
    pub(crate) file_sha256: &'static str,
    pub(crate) catalog_version: &'static str,
    pub(crate) payload_sha256: &'static str,
    pub(crate) source_commit: &'static str,
    pub(crate) source_sha256: &'static str,
    pub(crate) semantics_sha256: &'static str,
}

pub(crate) const EXPECTED: CatalogExpectation = CatalogExpectation {
    schema_version: expected::MODEL_CATALOG_SCHEMA_VERSION,
    file_sha256: expected::MODEL_CATALOG_FILE_SHA256,
    catalog_version: expected::MODEL_CATALOG_VERSION,
    payload_sha256: expected::MODEL_CATALOG_PAYLOAD_SHA256,
    source_commit: expected::MODEL_CATALOG_SOURCE_COMMIT,
    source_sha256: expected::MODEL_CATALOG_SOURCE_SHA256,
    semantics_sha256: expected::MODEL_CATALOG_SEMANTICS_SHA256,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogError {
    FileHash,
    TooLarge,
    Parse(json::JsonParseError),
    Schema,
    CatalogVersion,
    Payload,
    SourceCommit,
    SourceSha,
    SourcePath,
    Shape,
}

impl CatalogError {
    pub(crate) fn to_desktop_error(self) -> DesktopError {
        DesktopError::new(
            ErrorCode::ProviderError,
            Some(ErrorDetail::ModelNotConfigured),
            "模型目录不可用（一致性检查失败）",
        )
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogDocument {
    schema_version: u32,
    catalog_version: String,
    payload_sha256: String,
    provenance: CatalogProvenance,
    data: CatalogData,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogProvenance {
    source_path: String,
    source_commit: String,
    source_blob_oid: String,
    source_sha256: String,
    projection_version: u32,
    generator_path: String,
    generator_sha256: String,
    toolchain: CatalogToolchain,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogToolchain {
    node: String,
    typescript: String,
    vite: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogData {
    model_kinds: Vec<String>,
    adapter_ids: Vec<String>,
    image_generation_aspect_ratios: Vec<String>,
    image_generation_resolution_tiers: Vec<String>,
    providers: Vec<CatalogProvider>,
    image_generation_sizes: Vec<String>,
    default_model_keys: DefaultModelKeys,
    models: Vec<CatalogModel>,
    unknown_image_sizing: ImageSizing,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogProvider {
    catalog_provider_id: String,
    adapter_id: String,
    kinds_with_builtin_models: Vec<String>,
    builtin_model_keys: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DefaultModelKeys {
    image: String,
    chat: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CatalogModel {
    key: String,
    provider_id: String,
    remote_model_id: String,
    display_name: String,
    kind: String,
    description: String,
    badge: Option<String>,
    supports_automatic_image_size: Option<bool>,
    image_size_mappings: Option<Vec<ImageSizeMapping>>,
    image_sizing: Option<ImageSizing>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ImageSizeMapping {
    pub(crate) value: String,
    pub(crate) aspect_ratio: String,
    pub(crate) tier: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ImageSizing {
    options: Vec<ImageSizeOption>,
    default_size: String,
    supported_sizes: Vec<String>,
    ui_normalizations: Vec<UiSizeNormalization>,
}

impl ImageSizing {
    pub(crate) fn options(&self) -> &[ImageSizeOption] {
        &self.options
    }

    pub(crate) fn default_size(&self) -> &str {
        &self.default_size
    }

    /// Only `supportedSizes` is the support proof; `options`/`defaultSize` are
    /// suggestions and must not be used to grant sizes.
    pub(crate) fn supported_sizes(&self) -> &[String] {
        &self.supported_sizes
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ImageSizeOption {
    pub(crate) value: String,
    pub(crate) label: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UiSizeNormalization {
    pub(crate) requested_size: String,
    pub(crate) normalized_size: String,
}

/// Query-time image sizing projection. Known image models use their catalog
/// entry; non-image models expose the fallback options but no supported sizes;
/// unknown keys use `unknownImageSizing` exactly as the frozen source helper.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ImageSizingQuery<'a> {
    options: &'a [ImageSizeOption],
    default_size: &'a str,
    supported_sizes: &'a [String],
    ui_normalizations: &'a [UiSizeNormalization],
}

const EMPTY_SIZES: &[String] = &[];

impl<'a> ImageSizingQuery<'a> {
    fn from_sizing(sizing: &'a ImageSizing) -> Self {
        Self {
            options: &sizing.options,
            default_size: &sizing.default_size,
            supported_sizes: &sizing.supported_sizes,
            ui_normalizations: &sizing.ui_normalizations,
        }
    }

    fn fallback(sizing: &'a ImageSizing) -> Self {
        Self {
            options: &sizing.options,
            default_size: &sizing.default_size,
            supported_sizes: EMPTY_SIZES,
            ui_normalizations: &sizing.ui_normalizations,
        }
    }

    pub(crate) fn options(&self) -> &'a [ImageSizeOption] {
        self.options
    }

    pub(crate) fn default_size(&self) -> &'a str {
        self.default_size
    }

    pub(crate) fn supported_sizes(&self) -> &'a [String] {
        self.supported_sizes
    }

    pub(crate) fn ui_normalizations(&self) -> &'a [UiSizeNormalization] {
        self.ui_normalizations
    }
}

/// One D10 template projected for the read-only catalog DTO. Template provider
/// identity and template `key` are deliberately absent.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CatalogTemplate<'a> {
    pub(crate) adapter_id: &'a str,
    pub(crate) remote_model_id: &'a str,
    pub(crate) kind: &'a str,
    pub(crate) display_name: &'a str,
    pub(crate) description: &'a str,
    pub(crate) badge: Option<&'a str>,
    pub(crate) image_sizing: Option<&'a ImageSizing>,
}

/// Catalog-template projection of one configured model. This mirrors
/// `createConfiguredModel` in the frozen source: it records the template and
/// source label but does not prove credentials, routing or run-time
/// availability. `enabled`/`available` are template defaults, not readiness.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ConfiguredModelView {
    pub(crate) key: String,
    pub(crate) provider_id: String,
    pub(crate) remote_model_id: String,
    pub(crate) display_name: String,
    pub(crate) kind: String,
    pub(crate) description: String,
    pub(crate) badge: Option<String>,
    pub(crate) supports_automatic_image_size: Option<bool>,
    pub(crate) image_size_mappings: Option<Vec<ImageSizeMapping>>,
    pub(crate) enabled: bool,
    pub(crate) available: bool,
    pub(crate) source: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ModelCatalog {
    document: CatalogDocument,
}

impl ModelCatalog {
    /// Load and verify the compile-time embedded catalog.
    pub(crate) fn from_embedded() -> Result<Self, CatalogError> {
        Self::parse_with_expectation(CATALOG_BYTES, &EXPECTED)
    }

    pub(crate) fn parse_with_expectation(
        bytes: &[u8],
        expectation: &CatalogExpectation,
    ) -> Result<Self, CatalogError> {
        // 1. Full-file digest BEFORE parsing.
        let file_hash = hex_lower(&Sha256::digest(bytes));
        if file_hash != expectation.file_sha256 {
            return Err(CatalogError::FileHash);
        }
        if bytes.len() > MAX_CATALOG_BYTES {
            return Err(CatalogError::TooLarge);
        }

        // 2. Bounded parse (duplicate keys, UTF-8, depth, finite numbers).
        let value = json::parse_bounded(bytes, MAX_CATALOG_BYTES, MAX_CATALOG_DEPTH)
            .map_err(CatalogError::Parse)?;
        let document: CatalogDocument =
            serde_json::from_value(value).map_err(|_| CatalogError::Schema)?;

        // 3. Schema/version/provenance/payload.
        if document.schema_version != expectation.schema_version {
            return Err(CatalogError::Schema);
        }
        if document.catalog_version != expectation.catalog_version {
            return Err(CatalogError::CatalogVersion);
        }
        if document.payload_sha256 != expectation.payload_sha256 {
            return Err(CatalogError::Payload);
        }
        if document.provenance.source_path != "src/shared/domain/models.ts" {
            return Err(CatalogError::SourcePath);
        }
        if document.provenance.source_commit != expectation.source_commit {
            return Err(CatalogError::SourceCommit);
        }
        if document.provenance.source_sha256 != expectation.source_sha256 {
            return Err(CatalogError::SourceSha);
        }

        let catalog = Self { document };
        catalog.validate_shape()?;
        Ok(catalog)
    }

    fn validate_shape(&self) -> Result<(), CatalogError> {
        let data = &self.document.data;
        if data.models.len() > 1000
            || data.providers.len() > 50
            || data.image_generation_sizes.is_empty()
            || data.model_kinds.is_empty()
            || data.adapter_ids.is_empty()
        {
            return Err(CatalogError::Shape);
        }
        let mut keys = std::collections::BTreeSet::new();
        for model in &data.models {
            if model.key != format!("{}:{}", model.provider_id, model.remote_model_id) {
                return Err(CatalogError::Shape);
            }
            if !keys.insert(model.key.clone()) {
                return Err(CatalogError::Shape);
            }
            if !data.model_kinds.contains(&model.kind) {
                return Err(CatalogError::Shape);
            }
            if !data
                .providers
                .iter()
                .any(|provider| provider.catalog_provider_id == model.provider_id)
            {
                return Err(CatalogError::Shape);
            }
            if let Some(sizing) = &model.image_sizing {
                if model.kind != "image" {
                    return Err(CatalogError::Shape);
                }
                if sizing.default_size.is_empty()
                    || !sizing
                        .supported_sizes
                        .iter()
                        .all(|size| data.image_generation_sizes.contains(size))
                {
                    return Err(CatalogError::Shape);
                }
            }
        }
        for provider in &data.providers {
            if !data.adapter_ids.contains(&provider.adapter_id) {
                return Err(CatalogError::Shape);
            }
            if !provider
                .builtin_model_keys
                .iter()
                .all(|key| keys.contains(key))
            {
                return Err(CatalogError::Shape);
            }
            if provider.builtin_model_keys.is_empty() && provider.adapter_id != "apimart" {
                return Err(CatalogError::Shape);
            }
        }
        Ok(())
    }

    pub(crate) fn catalog_version(&self) -> &str {
        &self.document.catalog_version
    }

    pub(crate) fn source_commit(&self) -> &str {
        &self.document.provenance.source_commit
    }

    pub(crate) fn source_sha256(&self) -> &str {
        &self.document.provenance.source_sha256
    }

    pub(crate) fn model_count(&self) -> usize {
        self.document.data.models.len()
    }

    pub(crate) fn size_count(&self) -> usize {
        self.document.data.image_generation_sizes.len()
    }

    pub(crate) fn adapter_ids(&self) -> &[String] {
        &self.document.data.adapter_ids
    }

    pub(crate) fn find_model(&self, key: &str) -> Option<&CatalogModel> {
        self.document
            .data
            .models
            .iter()
            .find(|model| model.key == key)
    }

    pub(crate) fn find_for_adapter(
        &self,
        key: &str,
        adapter_id: Option<&str>,
    ) -> Option<&CatalogModel> {
        if adapter_id.is_none() {
            return self.find_model(key);
        }
        let adapter = adapter_id?;
        let (prefix, remote) = key.split_once(':')?;
        if prefix.is_empty() {
            return None;
        }
        self.document.data.models.iter().find(|model| {
            model.remote_model_id == remote
                && self
                    .provider_adapter(&model.provider_id)
                    .is_some_and(|value| value == adapter)
        })
    }

    /// True when a template exists for this `(adapterId, remoteModelId)` pair
    /// with the given kind. Used by model v8 configuration validation; it is a
    /// catalog lookup, not a generation grant or a user-configuration entry.
    pub(crate) fn has_model_kind(
        &self,
        adapter_id: &str,
        remote_model_id: &str,
        kind: &str,
    ) -> bool {
        self.document.data.models.iter().any(|model| {
            model.remote_model_id == remote_model_id
                && model.kind == kind
                && self.provider_adapter(&model.provider_id) == Some(adapter_id)
        })
    }

    /// Read-only projection source for `get_model_catalog`: templates in the
    /// D10 product order, with the template provider identity replaced by its
    /// adapter category. It never exposes a template `providerId`/`key`.
    pub(crate) fn templates(&self) -> Vec<CatalogTemplate<'_>> {
        self.document
            .data
            .models
            .iter()
            .filter_map(|model| {
                let adapter_id = self.provider_adapter(&model.provider_id)?;
                Some(CatalogTemplate {
                    adapter_id,
                    remote_model_id: &model.remote_model_id,
                    kind: &model.kind,
                    display_name: &model.display_name,
                    description: &model.description,
                    badge: model.badge.as_deref(),
                    image_sizing: model.image_sizing.as_ref(),
                })
            })
            .collect()
    }

    pub(crate) fn find_by_remote_id(&self, remote_model_id: &str) -> Vec<&CatalogModel> {
        self.document
            .data
            .models
            .iter()
            .filter(|model| model.remote_model_id == remote_model_id)
            .collect()
    }

    pub(crate) fn provider_adapter(&self, provider_id: &str) -> Option<&str> {
        self.document
            .data
            .providers
            .iter()
            .find(|provider| provider.catalog_provider_id == provider_id)
            .map(|provider| provider.adapter_id.as_str())
    }

    pub(crate) fn image_sizing(&self, key: &str) -> Option<&ImageSizing> {
        self.find_model(key)?.image_sizing.as_ref()
    }

    /// Resolve the actual sizing entry used by support/default/options and
    /// normalization queries. The unknown-key fallback is a UI/sizing fallback,
    /// not a generation grant: callers must still use [`Self::can_generate_images`].
    pub(crate) fn image_sizing_query(&self, key: &str) -> ImageSizingQuery<'_> {
        let unknown = &self.document.data.unknown_image_sizing;
        match self.find_model(key) {
            Some(model) if model.kind == "image" => match &model.image_sizing {
                Some(sizing) => ImageSizingQuery::from_sizing(sizing),
                // A malformed image template without sizing must not claim
                // support for arbitrary sizes; expose fallback UI options only.
                None => ImageSizingQuery::fallback(unknown),
            },
            Some(_) => ImageSizingQuery::fallback(unknown),
            None => ImageSizingQuery::from_sizing(unknown),
        }
    }

    pub(crate) fn unknown_image_sizing(&self) -> &ImageSizing {
        &self.document.data.unknown_image_sizing
    }

    pub(crate) fn image_generation_sizes(&self) -> &[String] {
        &self.document.data.image_generation_sizes
    }

    pub(crate) fn supports_image_size(&self, key: &str, size: &str) -> bool {
        self.image_sizing_query(key)
            .supported_sizes()
            .iter()
            .any(|value| value == size)
    }

    pub(crate) fn default_image_size(&self, key: &str) -> Option<&str> {
        Some(self.image_sizing_query(key).default_size())
    }

    pub(crate) fn image_size_options(&self, key: &str) -> &[ImageSizeOption] {
        self.image_sizing_query(key).options()
    }

    pub(crate) fn image_size_normalizations(&self, key: &str) -> &[UiSizeNormalization] {
        self.image_sizing_query(key).ui_normalizations()
    }

    pub(crate) fn normalize_image_size(&self, key: &str, requested: Option<&str>) -> Option<&str> {
        let query = self.image_sizing_query(key);
        match requested {
            Some(size) => query
                .ui_normalizations()
                .iter()
                .find(|item| item.requested_size == size)
                .map(|item| item.normalized_size.as_str())
                .or(Some(query.default_size())),
            None => Some(query.default_size()),
        }
    }

    /// Separate capability gate for the unknown/non-image fallback. Only a
    /// catalog-declared image template may generate image tasks; the sizing
    /// fallback itself never authorizes arbitrary models.
    pub(crate) fn can_generate_images(&self, key: &str) -> bool {
        self.find_model(key)
            .is_some_and(|model| model.kind == "image" && model.image_sizing.is_some())
    }

    /// Project a catalog template as a configured model. Mirrors
    /// `createConfiguredModel` (`source` defaults to `builtin`, both flags are
    /// template defaults). It is not a credential or readiness check.
    pub(crate) fn configured_model(
        &self,
        key: &str,
        source: Option<&str>,
    ) -> Option<ConfiguredModelView> {
        let source = source.unwrap_or("builtin");
        if !matches!(source, "builtin" | "discovered" | "manual") {
            return None;
        }
        let model = self.find_model(key)?;
        Some(ConfiguredModelView {
            key: model.key.clone(),
            provider_id: model.provider_id.clone(),
            remote_model_id: model.remote_model_id.clone(),
            display_name: model.display_name.clone(),
            kind: model.kind.clone(),
            description: model.description.clone(),
            badge: model.badge.clone(),
            supports_automatic_image_size: model.supports_automatic_image_size,
            image_size_mappings: model.image_size_mappings.clone(),
            enabled: true,
            available: true,
            source: source.to_string(),
        })
    }

    pub(crate) fn is_image_generation_size(&self, size: &str) -> bool {
        self.document
            .data
            .image_generation_sizes
            .iter()
            .any(|value| value == size)
    }

    pub(crate) fn provider_model_key(provider_id: &str, remote_model_id: &str) -> String {
        format!("{provider_id}:{remote_model_id}")
    }

    pub(crate) fn primary_model_key<'a>(kind: &str, keys: &'a [String]) -> Option<&'a str> {
        if !matches!(kind, "image" | "video" | "chat" | "audio") {
            return None;
        }
        keys.first().map(String::as_str)
    }

    pub(crate) fn infer_kind(&self, remote_model_id: &str) -> &'static str {
        let value = remote_model_id.to_lowercase();
        if ["speech", "audio", "voice", "tts", "music"]
            .iter()
            .any(|needle| value.contains(*needle))
        {
            return "audio";
        }
        if ["video", "veo", "sora", "seedance", "kling"]
            .iter()
            .any(|needle| value.contains(*needle))
            || (value.contains("wan") && value.contains("video"))
        {
            return "video";
        }
        if [
            "image",
            "seedream",
            "flux",
            "dall",
            "midjourney",
            "recraft",
            "ideogram",
        ]
        .iter()
        .any(|needle| value.contains(*needle))
        {
            return "image";
        }
        "chat"
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Semantics {
        schema_version: u32,
        catalog_version: String,
        source_sha256: String,
        image_sizing_cases: Vec<ImageSizingCase>,
        lookup_cases: Vec<LookupCase>,
        remote_lookup_cases: Vec<RemoteLookupCase>,
        provider_model_key_cases: Vec<ProviderModelKeyCase>,
        configured_model_cases: Vec<ConfiguredModelCase>,
        infer_kind_cases: Vec<InferKindCase>,
        is_image_generation_size_cases: Vec<IsSizeCase>,
        missing_route_cases: Vec<MissingRouteCase>,
        primary_model_key_cases: Vec<PrimaryKeyCase>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ImageSizingCase {
        adapter_id: Option<String>,
        model_key: String,
        options: Vec<ImageSizeOption>,
        default_size: String,
        supported_sizes: Vec<String>,
        ui_normalizations: Vec<UiSizeNormalization>,
        missing_normalized_size: String,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct LookupCase {
        model_key: String,
        adapter_id: Option<String>,
        expected_key: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RemoteLookupCase {
        remote_model_id: String,
        expected_keys: Vec<String>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProviderModelKeyCase {
        provider_id: String,
        remote_model_id: String,
        expected_key: String,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct InferKindCase {
        remote_model_id: String,
        expected_kind: String,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct IsSizeCase {
        input: serde_json::Value,
        expected: bool,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MissingRouteCase {
        kind: String,
        expected_key: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PrimaryKeyCase {
        kind: String,
        model_keys: Vec<String>,
        expected_key: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ConfiguredModelCase {
        source: Option<String>,
        template_key: String,
        expected: ConfiguredModelExpected,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ConfiguredModelExpected {
        key: String,
        provider_id: String,
        remote_model_id: String,
        display_name: String,
        kind: String,
        description: String,
        enabled: bool,
        available: bool,
        source: String,
        supports_automatic_image_size: Option<bool>,
        image_size_mappings: Option<Vec<ImageSizeMapping>>,
    }

    fn catalog() -> ModelCatalog {
        ModelCatalog::from_embedded().expect("embedded catalog must verify")
    }

    fn semantics() -> Semantics {
        let hash = hex_lower(&Sha256::digest(SEMANTICS_BYTES));
        assert_eq!(hash, EXPECTED.semantics_sha256);
        let value = json::parse_bounded(SEMANTICS_BYTES, MAX_CATALOG_BYTES, MAX_CATALOG_DEPTH)
            .expect("semantics JSON must parse");
        serde_json::from_value(value).expect("semantics shape")
    }

    #[test]
    fn embedded_catalog_matches_expected_digest_and_counts() {
        let catalog = catalog();
        assert_eq!(catalog.catalog_version(), EXPECTED.catalog_version);
        assert_eq!(catalog.source_commit(), EXPECTED.source_commit);
        assert_eq!(catalog.source_sha256(), EXPECTED.source_sha256);
        assert_eq!(catalog.model_count(), 51);
        assert_eq!(catalog.size_count(), 24);
        assert_eq!(catalog.adapter_ids().len(), 5);
        assert!(catalog.adapter_ids().contains(&"apimart".to_string()));
        assert!(catalog.find_model("openai:gpt-image-2").is_some());
        assert!(catalog.supports_image_size("openai:gpt-image-2", "1024x1024"));
        assert!(!catalog.supports_image_size("openai:gpt-image-2", "720x1280"));
        let sizing = catalog.image_sizing("openai:gpt-image-2").unwrap();
        let normalized = sizing
            .ui_normalizations
            .iter()
            .find(|item| item.requested_size == "720x1280")
            .map(|item| item.normalized_size.as_str());
        assert_eq!(normalized, Some("2160x3840"));
    }

    #[test]
    fn tampered_bytes_are_rejected_before_parse() {
        let mut bytes = CATALOG_BYTES.to_vec();
        let index = bytes.len() / 2;
        bytes[index] ^= 0xff;
        assert!(matches!(
            ModelCatalog::parse_with_expectation(&bytes, &EXPECTED),
            Err(CatalogError::FileHash)
        ));
    }

    #[test]
    fn version_and_source_mismatches_are_rejected() {
        let mut bad_version = EXPECTED.clone();
        bad_version.catalog_version =
            "catalog-v1:sha256:0000000000000000000000000000000000000000000000000000000000000000";
        assert!(matches!(
            ModelCatalog::parse_with_expectation(CATALOG_BYTES, &bad_version),
            Err(CatalogError::CatalogVersion)
        ));
        let mut bad_source = EXPECTED.clone();
        bad_source.source_commit = "0000000000000000000000000000000000000000";
        assert!(matches!(
            ModelCatalog::parse_with_expectation(CATALOG_BYTES, &bad_source),
            Err(CatalogError::SourceCommit)
        ));
    }

    #[test]
    fn semantics_fixture_matches_consumer() {
        let catalog = catalog();
        let semantics = semantics();
        assert_eq!(semantics.schema_version, 1);
        assert_eq!(semantics.catalog_version, EXPECTED.catalog_version);
        assert_eq!(semantics.source_sha256, EXPECTED.source_sha256);

        for case in &semantics.image_sizing_cases {
            assert_eq!(
                catalog.image_size_options(&case.model_key),
                case.options.as_slice(),
                "{}",
                case.model_key
            );
            assert_eq!(
                catalog.image_size_normalizations(&case.model_key),
                case.ui_normalizations.as_slice(),
                "{}",
                case.model_key
            );
            assert_eq!(
                catalog.default_image_size(&case.model_key),
                Some(case.default_size.as_str()),
                "{}",
                case.model_key
            );
            for size in catalog.image_generation_sizes() {
                let supported = case.supported_sizes.iter().any(|value| value == size);
                assert_eq!(
                    catalog.supports_image_size(&case.model_key, size),
                    supported,
                    "{} / {}",
                    case.model_key,
                    size
                );
                let expected_normalized = case
                    .ui_normalizations
                    .iter()
                    .find(|item| &item.requested_size == size)
                    .map(|item| item.normalized_size.as_str())
                    .unwrap_or(case.default_size.as_str());
                assert_eq!(
                    catalog.normalize_image_size(&case.model_key, Some(size)),
                    Some(expected_normalized),
                    "{} / {}",
                    case.model_key,
                    size
                );
            }
            assert_eq!(
                catalog.normalize_image_size(&case.model_key, None),
                Some(case.missing_normalized_size.as_str()),
                "{}",
                case.model_key
            );
            if let Some(model) = catalog.find_model(&case.model_key)
                && let Some(adapter_id) = case.adapter_id.as_deref()
            {
                assert_eq!(
                    catalog.provider_adapter(&model.provider_id),
                    Some(adapter_id)
                );
            }
        }

        // The unknown fallback is a sizing/UI fallback, not a generation
        // grant. `supports_image_size` follows the frozen `unknownImageSizing`
        // entry, while the separate capability gate stays false.
        let unknown_key = "catalog-fixture:no-builtin-image";
        assert!(catalog.supports_image_size(unknown_key, "1024x1024"));
        assert_eq!(catalog.default_image_size(unknown_key), Some("1024x1024"));
        assert!(!catalog.can_generate_images(unknown_key));
        assert!(!catalog.can_generate_images("openai:gpt-5.6-sol"));
        assert!(catalog.can_generate_images("openai:gpt-image-2"));

        for case in &semantics.configured_model_cases {
            let actual = catalog
                .configured_model(&case.template_key, case.source.as_deref())
                .unwrap_or_else(|| panic!("missing configured model {}", case.template_key));
            let expected = &case.expected;
            assert_eq!(actual.key, expected.key);
            assert_eq!(actual.provider_id, expected.provider_id);
            assert_eq!(actual.remote_model_id, expected.remote_model_id);
            assert_eq!(actual.display_name, expected.display_name);
            assert_eq!(actual.kind, expected.kind);
            assert_eq!(actual.description, expected.description);
            assert_eq!(actual.enabled, expected.enabled);
            assert_eq!(actual.available, expected.available);
            assert_eq!(actual.source, expected.source);
            assert_eq!(
                actual.supports_automatic_image_size,
                expected.supports_automatic_image_size
            );
            assert_eq!(
                actual.image_size_mappings, expected.image_size_mappings,
                "{}",
                case.template_key
            );
        }
        assert!(catalog.configured_model("missing:model", None).is_none());
        assert!(
            catalog
                .configured_model("openai:gpt-image-2", Some("unknown"))
                .is_none()
        );

        for case in &semantics.lookup_cases {
            let found = catalog.find_for_adapter(&case.model_key, case.adapter_id.as_deref());
            assert_eq!(
                found.map(|model| model.key.as_str()),
                case.expected_key.as_deref(),
                "{} / {:?}",
                case.model_key,
                case.adapter_id
            );
        }

        for case in &semantics.remote_lookup_cases {
            let keys: Vec<&str> = catalog
                .find_by_remote_id(&case.remote_model_id)
                .into_iter()
                .map(|model| model.key.as_str())
                .collect();
            let expected: Vec<&str> = case.expected_keys.iter().map(String::as_str).collect();
            assert_eq!(keys, expected);
        }

        for case in &semantics.provider_model_key_cases {
            assert_eq!(
                ModelCatalog::provider_model_key(&case.provider_id, &case.remote_model_id),
                case.expected_key
            );
        }

        for case in &semantics.infer_kind_cases {
            assert_eq!(
                catalog.infer_kind(&case.remote_model_id),
                case.expected_kind.as_str(),
                "{}",
                case.remote_model_id
            );
        }

        for case in &semantics.is_image_generation_size_cases {
            let actual = match &case.input {
                serde_json::Value::String(size) => catalog.is_image_generation_size(size),
                _ => false,
            };
            assert_eq!(actual, case.expected, "{}", case.input);
        }

        for case in &semantics.missing_route_cases {
            assert_eq!(
                ModelCatalog::primary_model_key(&case.kind, &[]),
                case.expected_key.as_deref()
            );
        }

        for case in &semantics.primary_model_key_cases {
            assert_eq!(
                ModelCatalog::primary_model_key(&case.kind, &case.model_keys),
                case.expected_key.as_deref()
            );
        }
    }
}
