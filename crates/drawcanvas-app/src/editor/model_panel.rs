//! Model configuration panel state (M2 minimal wiring).
//!
//! Pure state and decisions: loading U13/U14 and the read-only catalog, the
//! editable draft, route candidates, conflict/durability handling and the
//! projection sent back to `set_model_config`. The GPUI view renders these
//! fields and owns the `TextInput` entities; nothing here draws or talks to
//! core.
//!
//! Rules frozen by `stage3-review.md` §9.19 and `ui-contract.md` §3.7:
//! * writes are one full non-sensitive projection with the last authoritative
//!   `configRevision`; derived fields (`hasApiKey`, `credentialState`,
//!   `source`, `available`, `cleanupPending`) are never sent back;
//! * a disabled provider/model also leaves the route lists in the same
//!   request; routes never reference a candidate that core would reject;
//! * conflicts keep the draft and show a prompt instead of replaying; the
//!   caller re-fetches U13;
//! * `durability:"unknown"` stays a visible warning, never "已保存";
//! * credentials are read-only in this batch (no key fields exist here).

use super::model::{
    CatalogModelTemplateView, CatalogSnapshotView, DurabilityView, ModelConfigSaved,
    ModelConfigView, ModelConfigWrite, ModelEdit, ModelKindView, ModelRoutesView, ModelView,
    ProviderEdit, ProviderView,
};

/// Why the panel refuses to write right now (shown, never silently ignored).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteBlocker {
    Loading,
    Saving,
    /// The latest U13 or catalog read failed; old snapshots keep the display
    /// and the draft but grant no write permission until a successful re-read.
    ReadFailed,
    CatalogInvalid,
    NoRevision,
    Clean,
}

impl WriteBlocker {
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::Loading => "模型配置仍在加载：先等读取完成",
            Self::Saving => "正在保存：忽略重复保存",
            Self::ReadFailed => "模型配置读取失败：先重新读取成功，才允许保存",
            Self::CatalogInvalid => "模型目录无效：本批禁止写入配置（不清既有项）",
            Self::NoRevision => "还没有读到配置修订号：保存未执行",
            Self::Clean => "没有待保存的修改",
        }
    }
}

/// Result of the shared panel gate used by every widget callback, form
/// confirm and the panel's main save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelAction {
    Allowed,
    /// The core close is queued: no mutable configuration action may start.
    Frozen,
    /// One of the panel inputs is composing; preedit must not be submitted.
    Composing,
    /// A U13/catalog read or a U14 save is in flight.
    Busy,
    /// An unapplied provider/model form exists; the main save must not send
    /// the older projection behind it.
    FormOpen,
}

impl PanelAction {
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::Allowed => "",
            Self::Frozen => "关闭已进入最终阶段：模型配置操作未执行",
            Self::Composing => "输入法组合中：先上屏再继续",
            Self::Busy => "模型配置正在读取/保存：请等完成后再操作",
            Self::FormOpen => "有未应用的表单：先确定或取消，再保存配置",
        }
    }
}

/// Gate for a widget or a form's own confirm button: frozen, composition or an
/// in-flight read/write. The form being confirmed is not an obstacle here.
#[must_use]
pub fn edit_action(panel: &ModelPanel, frozen: bool, composing: bool) -> PanelAction {
    if frozen {
        PanelAction::Frozen
    } else if composing {
        PanelAction::Composing
    } else if panel.edits_blocked() {
        PanelAction::Busy
    } else {
        PanelAction::Allowed
    }
}

/// Gate for the panel main save: it also refuses while an unapplied form is
/// open, because saving the old projection behind it would silently drop the
/// form's edits.
#[must_use]
pub fn save_action(
    panel: &ModelPanel,
    frozen: bool,
    composing: bool,
    form_open: bool,
) -> PanelAction {
    match edit_action(panel, frozen, composing) {
        PanelAction::Allowed if form_open => PanelAction::FormOpen,
        other => other,
    }
}

/// Which model-config command one request belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigRequestKind {
    Config,
    Catalog,
    Save,
}

impl ConfigRequestKind {
    #[must_use]
    pub fn is_write(self) -> bool {
        matches!(self, Self::Save)
    }
}

/// One accepted model-config request: its own identity, never a document one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConfigRequest {
    request_id: u64,
    owner: u64,
    generation: u64,
    kind: ConfigRequestKind,
}

/// Where one config result belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigRoute {
    /// Current owner and panel generation: apply the payload.
    Current,
    /// Same request but an older root/panel: ignore the payload.
    Stale,
    /// No accepted request with this id: ignore.
    Unknown,
}

/// App-side accounting for model-config requests.
///
/// The document flow counts in-flight commands per session/document; config
/// commands must not touch that count or ticket. They are bound to the core
/// root (`owner`) and the panel instance (`generation`) instead, so a
/// new/open/close can never strand a result or leak it into a newer panel.
#[derive(Debug, Clone, Default)]
pub struct ConfigScope {
    owner: u64,
    generation: u64,
    pending: Vec<ConfigRequest>,
}

impl ConfigScope {
    /// A new core root (or backend installation): old requests can never
    /// answer for it, so their slots are cleared.
    pub fn new_root(&mut self) {
        self.owner = self.owner.saturating_add(1);
        self.generation = self.generation.saturating_add(1);
        self.pending.clear();
    }

    /// A fresh panel instance owns the requests accepted from now on. Slots
    /// from the previous panel stay until their results arrive (or a new root
    /// clears them) so a late result is reported as stale, never applied.
    pub fn begin_panel(&mut self) {
        self.generation = self.generation.saturating_add(1);
    }

    pub fn note_request(&mut self, request_id: u64, kind: ConfigRequestKind) {
        self.pending.push(ConfigRequest {
            request_id,
            owner: self.owner,
            generation: self.generation,
            kind,
        });
    }

    /// Releases one request slot and says whether its payload belongs to the
    /// current root/panel. Unknown ids never change state.
    pub fn route(&mut self, request_id: u64) -> ConfigRoute {
        let Some(index) = self
            .pending
            .iter()
            .position(|request| request.request_id == request_id)
        else {
            return ConfigRoute::Unknown;
        };
        let request = self.pending.swap_remove(index);
        if request.owner == self.owner && request.generation == self.generation {
            ConfigRoute::Current
        } else {
            ConfigRoute::Stale
        }
    }

    #[must_use]
    pub fn has_pending_write(&self) -> bool {
        self.pending.iter().any(|request| request.kind.is_write())
    }
}

/// The editable provider form; `editing` is the identity when updating.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProviderForm {
    pub editing: Option<String>,
    pub adapter_id: String,
    pub enabled: bool,
    pub error: Option<String>,
}

/// The editable model form; `editing` is the old key when updating.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelForm {
    pub editing: Option<String>,
    pub provider_id: String,
    pub kind: ModelKindView,
    pub error: Option<String>,
}

impl Default for ModelForm {
    fn default() -> Self {
        Self {
            editing: None,
            provider_id: String::new(),
            kind: ModelKindView::Image,
            error: None,
        }
    }
}

/// Panel state; the view keeps the text inputs and calls these transitions.
#[derive(Debug, Clone, Default)]
pub struct ModelPanel {
    config: Option<ModelConfigView>,
    catalog: Option<CatalogSnapshotView>,
    revision: Option<u64>,
    pub providers: Vec<ProviderEdit>,
    pub models: Vec<ModelEdit>,
    pub routes: ModelRoutesView,
    pub dirty: bool,
    pub loading_config: bool,
    pub loading_catalog: bool,
    pub saving: bool,
    /// Last save reported unknown durability; shown until the next synced save
    /// (at or above the revision that raised it) or an explicit acknowledgment.
    pub durability_warning: bool,
    /// Revision that raised the durability warning.
    durability_warning_at: Option<u64>,
    /// Revision the user explicitly acknowledged for *close permission only*.
    /// The warning fact and its revision stay visible until a Synced save.
    durability_ack_revision: Option<u64>,
    /// The latest U13 read failed: display/draft are kept but writes are locked.
    config_read_failed: bool,
    /// The latest catalog read failed: writes are locked for the same reason.
    catalog_read_failed: bool,
    pub status: String,
    /// Draft survives the next U13 reload (conflict path), still dirty.
    preserve_draft_on_reload: bool,
    pub provider_form: Option<ProviderForm>,
    pub model_form: Option<ModelForm>,
    pub config_request: Option<u64>,
    pub catalog_request: Option<u64>,
    pub save_request: Option<u64>,
}

impl ModelPanel {
    #[must_use]
    pub fn new() -> Self {
        Self {
            loading_config: true,
            loading_catalog: true,
            status: String::from("正在读取模型配置与目录…"),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn config(&self) -> Option<&ModelConfigView> {
        self.config.as_ref()
    }

    #[must_use]
    pub fn catalog(&self) -> Option<&CatalogSnapshotView> {
        self.catalog.as_ref()
    }

    #[must_use]
    pub fn revision(&self) -> Option<u64> {
        self.revision
    }

    #[must_use]
    pub fn catalog_ok(&self) -> bool {
        self.config
            .as_ref()
            .is_some_and(|config| config.catalog_valid)
            && self.catalog.as_ref().is_some_and(|catalog| catalog.valid)
    }

    #[must_use]
    pub fn catalog_version(&self) -> Option<&str> {
        self.config
            .as_ref()
            .and_then(|config| config.catalog_version.as_deref())
            .or_else(|| {
                self.catalog
                    .as_ref()
                    .and_then(|catalog| catalog.catalog_version.as_deref())
            })
    }

    #[must_use]
    pub fn catalog_error(&self) -> Option<&str> {
        self.config
            .as_ref()
            .and_then(|config| config.catalog_error.as_deref())
            .or_else(|| {
                self.catalog
                    .as_ref()
                    .and_then(|catalog| catalog.error.as_deref())
            })
    }

    #[must_use]
    pub fn mock_ready(&self) -> bool {
        self.config.as_ref().is_some_and(|config| config.mock_ready)
    }

    #[must_use]
    pub fn real_ready(&self) -> bool {
        self.config.as_ref().is_some_and(|config| config.real_ready)
    }

    /// Readiness text: generation stays disabled until core reports it.
    #[must_use]
    pub fn readiness_text(&self) -> String {
        if self.mock_ready() {
            return String::from("生成：mock 就绪（仍为隔离数据）");
        }
        if self.real_ready() {
            return String::from("生成：真实模型就绪");
        }
        String::from("生成未就绪：mock 适配器未接入 / 真实模型未配置（本批不宣称可生成）")
    }

    /// U13/U14 write gate; the caller may still submit reads.
    pub fn write_blocker(&self) -> Option<WriteBlocker> {
        if self.loading_config || self.loading_catalog {
            return Some(WriteBlocker::Loading);
        }
        if self.saving {
            return Some(WriteBlocker::Saving);
        }
        if self.config_read_failed || self.catalog_read_failed {
            return Some(WriteBlocker::ReadFailed);
        }
        if self.revision.is_none() {
            return Some(WriteBlocker::NoRevision);
        }
        if !self.catalog_ok() {
            return Some(WriteBlocker::CatalogInvalid);
        }
        if !self.dirty {
            return Some(WriteBlocker::Clean);
        }
        None
    }

    /// Applies a U13 snapshot. `preserve_draft` keeps the user's edits across a
    /// conflict reload while taking the fresh revision and authoritative lists.
    pub fn apply_config(&mut self, config: ModelConfigView, preserve_draft: bool) {
        self.revision = Some(config.config_revision);
        if !preserve_draft {
            self.providers = config.providers.iter().map(edit_from_view).collect();
            self.models = config.models.iter().map(model_edit_from_view).collect();
            self.routes = config.routes.clone();
            self.dirty = false;
        }
        self.loading_config = false;
        self.config_read_failed = false;
        self.preserve_draft_on_reload = false;
        if self.status.starts_with("正在读取") {
            self.status = format!("配置已读取 · 修订 {}", config.config_revision);
        }
        self.config = Some(config);
    }

    pub fn apply_catalog(&mut self, catalog: CatalogSnapshotView) {
        if !catalog.valid {
            self.status = format!(
                "模型目录无效：{}",
                catalog.error.as_deref().unwrap_or("未知目录错误")
            );
        }
        self.catalog = Some(catalog);
        self.loading_catalog = false;
        self.catalog_read_failed = false;
    }

    /// Caller recorded a U13 read with this request id.
    pub fn note_config_requested(&mut self, request_id: u64) {
        self.config_request = Some(request_id);
        self.loading_config = true;
    }

    pub fn note_catalog_requested(&mut self, request_id: u64) {
        self.catalog_request = Some(request_id);
        self.loading_catalog = true;
    }

    /// Returns whether the event is the config read this panel is waiting for.
    pub fn accepts_config(&mut self, request_id: u64) -> bool {
        if self.config_request != Some(request_id) {
            return false;
        }
        self.config_request = None;
        true
    }

    pub fn accepts_catalog(&mut self, request_id: u64) -> bool {
        if self.catalog_request != Some(request_id) {
            return false;
        }
        self.catalog_request = None;
        true
    }

    /// Config read failed; the panel keeps the old display and draft but locks
    /// writes until a successful U13 read (not just until loading=false).
    pub fn note_config_failed(&mut self, code: &str, message: &str) {
        self.config_request = None;
        self.loading_config = false;
        self.config_read_failed = true;
        self.status = format!("读取模型配置失败：{code} · {message}（保存已禁用，先重新读取）");
    }

    pub fn note_catalog_failed(&mut self, code: &str, message: &str) {
        self.catalog_request = None;
        self.loading_catalog = false;
        self.catalog_read_failed = true;
        self.status = format!("读取模型目录失败：{code} · {message}（保存已禁用，先重新读取）");
    }

    /// Builds the non-sensitive upsert projection: one row per actual
    /// addition/change compared with the last authoritative snapshot. Rows the
    /// panel cannot represent faithfully (`manual`/`discovered` legacy entries)
    /// stay untouched by omitting them, but a changed row is still submitted so
    /// core can reject it explicitly instead of the UI silently dropping the
    /// user's edit.
    pub fn projection(&self) -> Option<ModelConfigWrite> {
        if self.write_blocker().is_some() {
            return None;
        }
        Some(ModelConfigWrite {
            expected_revision: self.revision?,
            providers: self
                .providers
                .iter()
                .filter(|draft| self.provider_needs_write(draft))
                .cloned()
                .collect(),
            models: self
                .models
                .iter()
                .filter(|draft| self.model_needs_write(draft))
                .cloned()
                .collect(),
            routes: self.routes_for_projection(),
        })
    }

    fn provider_needs_write(&self, draft: &ProviderEdit) -> bool {
        let Some(known) = self.known_provider(&draft.provider_id) else {
            return true;
        };
        known.adapter_id != draft.adapter_id
            || known.display_name != draft.display_name
            || known.base_url != draft.base_url
            || known.enabled != draft.enabled
    }

    fn model_needs_write(&self, draft: &ModelEdit) -> bool {
        let Some(known) = self.known_model(&draft.model_key) else {
            return true;
        };
        known.provider_id != draft.provider_id
            || known.remote_model_id != draft.remote_model_id
            || known.kind != draft.kind
            || known.display_name != draft.display_name
            || known.enabled != draft.enabled
    }

    fn routes_for_projection(&self) -> ModelRoutesView {
        let mut routes = self.routes.clone();
        for kind in ModelKindView::ALL {
            let keys: Vec<String> = self
                .routes
                .for_kind(kind)
                .iter()
                .filter(|key| self.is_routable(key))
                .cloned()
                .collect();
            *routes.for_kind_mut(kind) = keys;
        }
        routes
    }

    /// A route candidate: provider+model enabled, and either already known to
    /// be available under the same provider adapter or newly added from a
    /// verified catalog template. When the draft changes the provider adapter,
    /// the old `available=true` no longer vouches for the new protocol.
    #[must_use]
    pub fn is_routable(&self, model_key: &str) -> bool {
        let Some(model) = self
            .models
            .iter()
            .find(|model| model.model_key == model_key)
        else {
            return false;
        };
        if !model.enabled {
            return false;
        }
        if !self
            .providers
            .iter()
            .any(|provider| provider.provider_id == model.provider_id && provider.enabled)
        {
            return false;
        }
        if let Some(known) = self.known_model(model_key) {
            let adapter_unchanged = self
                .known_provider(&model.provider_id)
                .zip(
                    self.providers
                        .iter()
                        .find(|provider| provider.provider_id == model.provider_id),
                )
                .is_some_and(|(known, draft)| known.adapter_id == draft.adapter_id);
            if adapter_unchanged {
                return known.available;
            }
        }
        self.template_matches(model)
    }

    fn known_model(&self, model_key: &str) -> Option<&ModelView> {
        self.config
            .as_ref()?
            .models
            .iter()
            .find(|model| model.model_key == model_key)
    }

    fn known_provider(&self, provider_id: &str) -> Option<&ProviderView> {
        self.config
            .as_ref()?
            .providers
            .iter()
            .find(|provider| provider.provider_id == provider_id)
    }

    /// Catalog templates for the draft provider's current adapter and a kind.
    /// An empty list is a real answer (the protocol has no built-in templates),
    /// never a reason to drop the protocol from the picker.
    #[must_use]
    pub fn templates_for(
        &self,
        provider_id: &str,
        kind: ModelKindView,
    ) -> Vec<&CatalogModelTemplateView> {
        let Some(adapter) = self
            .providers
            .iter()
            .find(|provider| provider.provider_id == provider_id)
            .map(|provider| provider.adapter_id.as_str())
        else {
            return Vec::new();
        };
        self.catalog
            .as_ref()
            .map(|catalog| {
                catalog
                    .models
                    .iter()
                    .filter(|template| template.adapter_id == adapter && template.kind == kind)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The enabled flag an edited model must keep; only a new row defaults to
    /// enabled, so renaming can never silently switch a disabled model on.
    #[must_use]
    pub fn model_enabled_for_edit(&self, model_key: Option<&str>) -> bool {
        model_key.is_none_or(|key| {
            self.models
                .iter()
                .find(|model| model.model_key == key)
                .is_none_or(|model| model.enabled)
        })
    }

    /// After a provider edit changed its adapter, drop routes that no longer
    /// match the new protocol's verified templates and say so explicitly. No
    /// model is silently substituted.
    pub fn revalidate_routes_after_adapter_change(
        &mut self,
        provider_id: &str,
        previous_adapter: &str,
    ) -> Vec<String> {
        let changed = self
            .providers
            .iter()
            .find(|provider| provider.provider_id == provider_id)
            .is_some_and(|provider| provider.adapter_id != previous_adapter);
        if !changed {
            return Vec::new();
        }
        let stale: Vec<String> = ModelKindView::ALL
            .iter()
            .flat_map(|kind| self.routes.for_kind(*kind).iter().cloned())
            .filter(|key| !self.is_routable(key))
            .collect();
        if stale.is_empty() {
            return stale;
        }
        for kind in ModelKindView::ALL {
            self.routes
                .for_kind_mut(kind)
                .retain(|key| !stale.contains(key));
        }
        self.dirty = true;
        self.status = format!(
            "协议已变更：从路由移除 {} 个不再匹配新协议的候选（未自动换模型，请重选）",
            stale.len()
        );
        stale
    }

    fn template_matches(&self, model: &ModelEdit) -> bool {
        let Some(catalog) = &self.catalog else {
            return false;
        };
        let Some(provider) = self
            .providers
            .iter()
            .find(|provider| provider.provider_id == model.provider_id)
        else {
            return false;
        };
        catalog.models.iter().any(|template| {
            template.adapter_id == provider.adapter_id
                && template.remote_model_id == model.remote_model_id
                && template.kind == model.kind
        })
    }

    /// Short state text for one draft model row.
    #[must_use]
    pub fn model_state_text(&self, model: &ModelEdit) -> &'static str {
        if !self.provider_enabled(&model.provider_id) {
            return "服务商已停用（不可加入路由）";
        }
        if !model.enabled {
            return "已停用（不可加入路由）";
        }
        if self.is_routable(&model.model_key) {
            "可用（可加入路由）"
        } else {
            "目录未确认/不可用（不可加入路由）"
        }
    }

    /// Route candidates for one modality, in catalog/config order.
    #[must_use]
    pub fn candidates(&self, kind: ModelKindView) -> Vec<String> {
        self.models
            .iter()
            .filter(|model| model.kind == kind && self.is_routable(&model.model_key))
            .map(|model| model.model_key.clone())
            .collect()
    }

    pub fn toggle_provider(&mut self, provider_id: &str) {
        if self.edits_blocked() {
            return;
        }
        if let Some(provider) = self
            .providers
            .iter_mut()
            .find(|provider| provider.provider_id == provider_id)
        {
            provider.enabled = !provider.enabled;
            self.dirty = true;
        }
        if !self.provider_enabled(provider_id) {
            self.drop_routes_for_provider(provider_id);
        }
    }

    fn provider_enabled(&self, provider_id: &str) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.provider_id == provider_id && provider.enabled)
    }

    fn drop_routes_for_provider(&mut self, provider_id: &str) {
        let keys: Vec<String> = self
            .models
            .iter()
            .filter(|model| model.provider_id == provider_id)
            .map(|model| model.model_key.clone())
            .collect();
        for kind in ModelKindView::ALL {
            self.routes
                .for_kind_mut(kind)
                .retain(|key| !keys.contains(key));
        }
    }

    pub fn toggle_model(&mut self, model_key: &str) {
        if self.edits_blocked() {
            return;
        }
        if let Some(model) = self
            .models
            .iter_mut()
            .find(|model| model.model_key == model_key)
        {
            model.enabled = !model.enabled;
            self.dirty = true;
            let enabled = model.enabled;
            if !enabled {
                for kind in ModelKindView::ALL {
                    self.routes
                        .for_kind_mut(kind)
                        .retain(|key| key != model_key);
                }
            }
        }
    }

    /// Toggles membership in a route list; the order is the click order.
    pub fn toggle_route(&mut self, kind: ModelKindView, model_key: &str) {
        if self.edits_blocked() || !self.is_routable(model_key) {
            return;
        }
        let slots = self.routes.for_kind_mut(kind);
        if let Some(index) = slots.iter().position(|key| key == model_key) {
            slots.remove(index);
            self.dirty = true;
            return;
        }
        if slots.len() < 3 {
            slots.push(model_key.to_owned());
            self.dirty = true;
        }
    }

    /// Edits are refused while a read/write is in flight so a late snapshot
    /// cannot silently overwrite a newer draft.
    #[must_use]
    pub fn edits_blocked(&self) -> bool {
        self.loading_config || self.loading_catalog || self.saving
    }

    pub fn upsert_provider(&mut self, provider: ProviderEdit) {
        match self
            .providers
            .iter_mut()
            .find(|existing| existing.provider_id == provider.provider_id)
        {
            Some(existing) => *existing = provider,
            None => self.providers.push(provider),
        }
        self.dirty = true;
    }

    pub fn upsert_model(&mut self, model: ModelEdit) {
        match self
            .models
            .iter_mut()
            .find(|existing| existing.model_key == model.model_key)
        {
            Some(existing) => *existing = model,
            None => self.models.push(model),
        }
        self.dirty = true;
    }

    /// U14 success: adopt its revision and lists, then the caller re-fetches U13.
    ///
    /// Durability: only a `Synced` result at or above the revision that raised
    /// the warning clears it. A late older `Synced` result cannot erase a newer
    /// `Unknown`; an ordinary U13 read or draft discard never clears it either.
    pub fn apply_saved(&mut self, saved: ModelConfigSaved) {
        self.revision = Some(saved.config_revision);
        self.providers = saved.providers.iter().map(edit_from_view).collect();
        self.models = saved.models.iter().map(model_edit_from_view).collect();
        self.routes = saved.routes;
        self.dirty = false;
        self.saving = false;
        self.save_request = None;
        match saved.durability {
            DurabilityView::Synced => {
                if self
                    .durability_warning_at
                    .is_none_or(|raised| saved.config_revision >= raised)
                {
                    self.durability_warning = false;
                    self.durability_warning_at = None;
                    self.durability_ack_revision = None;
                }
                self.status = format!("已保存配置 · 修订 {}", saved.config_revision);
            }
            DurabilityView::BestEffort | DurabilityView::Unknown => {
                self.durability_warning = true;
                let raised = self
                    .durability_warning_at
                    .map_or(saved.config_revision, |raised| {
                        raised.max(saved.config_revision)
                    });
                if self.durability_warning_at != Some(raised) {
                    // A newer Unknown needs a fresh acknowledgment.
                    self.durability_ack_revision = None;
                }
                self.durability_warning_at = Some(raised);
                self.status = format!(
                    "已写入配置但耐久性未确认 · 修订 {}（保留告警，不重放）",
                    saved.config_revision
                );
            }
        }
    }

    /// The user explicitly acknowledged the *current* warning revision. This
    /// only permits an explicit close with a warning; the Unknown fact, its
    /// visible warning and revision stay until a corresponding/newer Synced
    /// save, and a newer Unknown requires a new acknowledgment.
    pub fn acknowledge_durability_warning(&mut self) -> bool {
        if !self.durability_warning || self.warning_acknowledged() {
            return false;
        }
        self.durability_ack_revision = self.durability_warning_at;
        self.status = String::from(
            "已记录知晓当前耐久告警：仅允许显式带告警关闭，未知状态与告警仍保留（不代表已同步）",
        );
        true
    }

    /// Whether the user acknowledged the warning at its current revision. The
    /// visible Unknown fact is still true.
    #[must_use]
    pub fn warning_acknowledged(&self) -> bool {
        self.durability_warning
            && self.durability_warning_at.is_some()
            && self.durability_ack_revision == self.durability_warning_at
    }

    /// Revision the visible durability warning belongs to (shown in the UI).
    #[must_use]
    pub fn durability_warning_revision(&self) -> Option<u64> {
        self.durability_warning_at
    }

    pub fn note_save_started(&mut self, request_id: u64) {
        self.save_request = Some(request_id);
        self.saving = true;
        self.status = String::from("正在保存模型配置…");
    }

    /// A save failure; a conflict keeps the draft and asks the caller to
    /// re-fetch U13, everything else surfaces `code`/`message` unchanged.
    pub fn note_save_failed(&mut self, code: &str, message: &str) {
        self.save_request = None;
        self.saving = false;
        if code == "STORAGE_CONFLICT" {
            self.preserve_draft_on_reload = true;
            self.status = String::from(
                "配置已在别处修改：正在重新读取，草稿保留；请核对后再次保存（不自动重放）",
            );
        } else {
            self.status = format!("保存模型配置失败：{code} · {message}（草稿保留）");
        }
    }

    /// Whether the next U13 snapshot must keep the draft: a conflict reload or
    /// any ordinary refresh while the user has unsaved edits.
    #[must_use]
    pub fn should_preserve_on_reload(&self) -> bool {
        self.preserve_draft_on_reload || self.dirty
    }

    /// Drops the draft and re-reads from the last authoritative snapshot.
    pub fn discard_draft(&mut self) {
        if let Some(config) = self.config.clone() {
            self.providers = config.providers.iter().map(edit_from_view).collect();
            self.models = config.models.iter().map(model_edit_from_view).collect();
            self.routes = config.routes.clone();
            self.revision = Some(config.config_revision);
            self.dirty = false;
            self.status = String::from("已放弃未保存的配置修改");
        }
    }

    /// Credential text is read-only in this batch; no key value exists here.
    #[must_use]
    pub fn credential_text(provider: &ProviderView) -> String {
        let state = match provider.credential_state.as_str() {
            "configured" => "已配置（合成存储）",
            "missing" => "需要重新配置",
            "decrypt_failed" => "无法解密（需重新配置）",
            "unavailable" => "凭据存储不可用",
            other => other,
        };
        if provider.cleanup_pending {
            format!("{state} · 旧凭据待清理")
        } else {
            state.to_owned()
        }
    }
}

fn edit_from_view(provider: &ProviderView) -> ProviderEdit {
    ProviderEdit {
        provider_id: provider.provider_id.clone(),
        adapter_id: provider.adapter_id.clone(),
        display_name: provider.display_name.clone(),
        base_url: provider.base_url.clone(),
        enabled: provider.enabled,
    }
}

fn model_edit_from_view(model: &ModelView) -> ModelEdit {
    ModelEdit {
        model_key: model.model_key.clone(),
        provider_id: model.provider_id.clone(),
        remote_model_id: model.remote_model_id.clone(),
        kind: model.kind,
        display_name: model.display_name.clone(),
        enabled: model.enabled,
    }
}

/// Provider id rule from core-contracts §4.2 (mirrored for immediate feedback).
#[must_use]
pub fn valid_provider_id(value: &str) -> bool {
    let count = value.chars().count();
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    count <= 128
        && first.is_ascii_alphanumeric()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
}

/// Local, non-authoritative checks only; core still validates the projection.
pub fn validate_provider(
    provider_id: &str,
    display_name: &str,
    adapter_id: &str,
    base_url: &str,
) -> Result<(), String> {
    if !valid_provider_id(provider_id) {
        return Err(String::from(
            "服务商 ID 需 1–128 位，只含字母/数字/连字符，且以字母或数字开头",
        ));
    }
    if display_name.trim().is_empty() {
        return Err(String::from("服务商名称不能为空"));
    }
    if adapter_id.is_empty() {
        return Err(String::from("先选择协议适配器"));
    }
    if base_url.trim().is_empty() {
        return Err(String::from("服务商地址不能为空"));
    }
    if base_url.chars().any(char::is_whitespace) {
        return Err(String::from("服务商地址不能包含空白"));
    }
    if !(base_url.starts_with("https://") || base_url.starts_with("http://")) {
        return Err(String::from("服务商地址必须是 HTTP(S) URL"));
    }
    Ok(())
}

/// Derives the configured model key; the template identity never enters it.
#[must_use]
pub fn model_key(provider_id: &str, remote_model_id: &str) -> String {
    format!("{provider_id}:{remote_model_id}")
}

pub fn validate_model(
    provider_id: &str,
    remote_model_id: &str,
    display_name: &str,
    existing_keys: &[String],
) -> Result<(), String> {
    if provider_id.is_empty() {
        return Err(String::from("先选择服务商"));
    }
    if remote_model_id.trim().is_empty() {
        return Err(String::from("远端模型 ID 不能为空"));
    }
    if display_name.trim().is_empty() {
        return Err(String::from("模型显示名不能为空"));
    }
    let key = model_key(provider_id, remote_model_id);
    if existing_keys.iter().any(|existing| existing == &key) {
        return Err(String::from("该服务商下已有同名模型"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::model::{CatalogAdapterView, CatalogModelTemplateView};

    fn provider_view(id: &str, enabled: bool) -> ProviderView {
        ProviderView {
            provider_id: id.to_owned(),
            adapter_id: String::from("openai"),
            display_name: id.to_owned(),
            base_url: String::from("https://api.openai.com/v1"),
            enabled,
            has_api_key: false,
            credential_state: String::from("missing"),
            cleanup_pending: false,
        }
    }

    fn model_view(key: &str, kind: ModelKindView, enabled: bool) -> ModelView {
        let (provider_id, remote_model_id) = key.split_once(':').expect("key");
        ModelView {
            model_key: key.to_owned(),
            provider_id: provider_id.to_owned(),
            remote_model_id: remote_model_id.to_owned(),
            kind,
            display_name: remote_model_id.to_owned(),
            source: String::from("builtin"),
            enabled,
            available: true,
        }
    }

    fn config(revision: u64) -> ModelConfigView {
        ModelConfigView {
            config_revision: revision,
            catalog_valid: true,
            catalog_version: Some(String::from("catalog-v1:sha256:test")),
            catalog_error: None,
            providers: vec![provider_view("p1", true)],
            models: vec![model_view("p1:gpt-image-2", ModelKindView::Image, true)],
            routes: ModelRoutesView {
                image: vec![String::from("p1:gpt-image-2")],
                ..ModelRoutesView::default()
            },
            mock_ready: false,
            real_ready: false,
        }
    }

    fn catalog() -> CatalogSnapshotView {
        CatalogSnapshotView {
            valid: true,
            catalog_version: Some(String::from("catalog-v1:sha256:test")),
            error: None,
            adapters: vec![CatalogAdapterView {
                adapter_id: String::from("openai"),
                fixed_base_url: Some(String::from("https://api.openai.com/v1")),
            }],
            models: vec![CatalogModelTemplateView {
                adapter_id: String::from("openai"),
                remote_model_id: String::from("gpt-image-2"),
                kind: ModelKindView::Image,
                display_name: String::from("GPT Image 2"),
                description: String::new(),
                badge: None,
                image_sizing: None,
            }],
            image_generation_sizes: vec![String::from("1024x1024")],
        }
    }

    fn loaded() -> ModelPanel {
        let mut panel = ModelPanel::new();
        panel.apply_catalog(catalog());
        panel.apply_config(config(0), false);
        panel
    }

    /// M2: an empty configuration loads at revision 0 with no entries and the
    /// catalog is what makes adapter/template selection possible.
    #[test]
    fn empty_config_loads_and_catalog_supplies_adapters() {
        let mut panel = ModelPanel::new();
        panel.apply_catalog(catalog());
        panel.apply_config(
            ModelConfigView {
                config_revision: 0,
                catalog_valid: true,
                catalog_version: None,
                catalog_error: None,
                providers: vec![],
                models: vec![],
                routes: ModelRoutesView::default(),
                mock_ready: false,
                real_ready: false,
            },
            false,
        );
        assert_eq!(panel.revision(), Some(0));
        assert!(panel.providers.is_empty());
        assert!(panel.catalog_ok());
        assert_eq!(panel.catalog().expect("catalog").adapters.len(), 1);
        assert!(!panel.mock_ready());
        assert!(
            panel.status.contains("生成未就绪") || panel.readiness_text().contains("生成未就绪")
        );
    }

    /// M2: adding a provider/model is a local draft until Save; the model key is
    /// derived from the real provider id, never from the template.
    #[test]
    fn adding_provider_and_model_derives_the_key() {
        let mut panel = loaded();
        panel.upsert_provider(ProviderEdit {
            provider_id: String::from("p2"),
            adapter_id: String::from("openai"),
            display_name: String::from("P2"),
            base_url: String::from("https://api.openai.com/v1"),
            enabled: true,
        });
        panel.upsert_model(ModelEdit {
            model_key: model_key("p2", "gpt-image-2"),
            provider_id: String::from("p2"),
            remote_model_id: String::from("gpt-image-2"),
            kind: ModelKindView::Image,
            display_name: String::from("GPT Image 2"),
            enabled: true,
        });
        assert_eq!(panel.revision(), Some(0));
        assert!(panel.dirty);
        let write = panel.projection().expect("projection");
        assert_eq!(write.expected_revision, 0);
        assert!(write.providers.iter().any(|p| p.provider_id == "p2"));
        assert!(
            write
                .models
                .iter()
                .any(|m| m.model_key == "p2:gpt-image-2" && m.provider_id == "p2")
        );
    }

    /// M2: disabling a provider drops its route candidates in the same request,
    /// so core never sees an invalid route.
    #[test]
    fn disabling_provider_drops_its_routes_in_the_same_projection() {
        let mut panel = loaded();
        assert_eq!(panel.routes.image, vec![String::from("p1:gpt-image-2")]);
        panel.toggle_provider("p1");
        assert!(!panel.providers[0].enabled);
        assert!(panel.routes.image.is_empty());
        let write = panel.projection().expect("projection");
        assert!(!write.providers[0].enabled);
        assert!(write.routes.image.is_empty());
    }

    /// M2: disabling a model drops its route as well.
    #[test]
    fn disabling_model_drops_its_route() {
        let mut panel = loaded();
        panel.toggle_model("p1:gpt-image-2");
        assert!(panel.routes.image.is_empty());
        let write = panel.projection().expect("projection");
        assert!(!write.models[0].enabled);
        assert!(write.routes.image.is_empty());
    }

    /// M2: route lists hold at most three keys and never duplicate.
    #[test]
    fn routes_cap_at_three_and_deduplicate() {
        let mut catalog = catalog();
        for remote in ["a", "b", "c", "d"] {
            catalog.models.push(CatalogModelTemplateView {
                adapter_id: String::from("openai"),
                remote_model_id: String::from(remote),
                kind: ModelKindView::Image,
                display_name: remote.to_owned(),
                description: String::new(),
                badge: None,
                image_sizing: None,
            });
        }
        let mut panel = ModelPanel::new();
        panel.apply_catalog(catalog);
        panel.apply_config(config(0), false);
        for key in ["p1:a", "p1:b", "p1:c", "p1:d"] {
            panel.upsert_model(ModelEdit {
                model_key: String::from(key),
                provider_id: String::from("p1"),
                remote_model_id: String::from(key.trim_start_matches("p1:")),
                kind: ModelKindView::Image,
                display_name: String::from(key),
                enabled: true,
            });
        }
        // Clear the fixture route so the capacity check is unambiguous.
        panel.toggle_route(ModelKindView::Image, "p1:gpt-image-2");
        for key in ["p1:a", "p1:b", "p1:c", "p1:d"] {
            panel.toggle_route(ModelKindView::Image, key);
        }
        assert_eq!(
            panel.routes.image,
            vec![
                String::from("p1:a"),
                String::from("p1:b"),
                String::from("p1:c")
            ]
        );
        panel.toggle_route(ModelKindView::Image, "p1:a");
        assert_eq!(
            panel.routes.image,
            vec![String::from("p1:b"), String::from("p1:c")]
        );
    }

    /// M2: a new model is routable only when it matches a verified catalog
    /// template; a stored `available=false` model stays out.
    #[test]
    fn candidates_require_enabled_and_catalog_available() {
        let mut panel = loaded();
        assert_eq!(
            panel.candidates(ModelKindView::Image),
            vec!["p1:gpt-image-2"]
        );
        // A brand-new template match is routable before the first save.
        panel.upsert_model(ModelEdit {
            model_key: model_key("p1", "gpt-image-3"),
            provider_id: String::from("p1"),
            remote_model_id: String::from("gpt-image-3"),
            kind: ModelKindView::Image,
            display_name: String::from("G3"),
            enabled: true,
        });
        assert!(!panel.is_routable("p1:gpt-image-3"));
        let mut catalog = catalog();
        catalog.models.push(CatalogModelTemplateView {
            adapter_id: String::from("openai"),
            remote_model_id: String::from("gpt-image-3"),
            kind: ModelKindView::Image,
            display_name: String::from("GPT Image 3"),
            description: String::new(),
            badge: None,
            image_sizing: None,
        });
        panel.apply_catalog(catalog);
        assert!(panel.is_routable("p1:gpt-image-3"));
        // A model the disk marks unavailable is not a candidate.
        let mut stored = config(1);
        stored.models[0].available = false;
        panel.apply_config(stored, false);
        assert!(!panel.is_routable("p1:gpt-image-2"));
    }

    /// M2: conflict keeps the draft, takes the fresh revision, and a second
    /// Save uses that revision (no automatic replay).
    #[test]
    fn conflict_reload_keeps_draft_and_uses_new_revision() {
        let mut panel = loaded();
        panel.upsert_provider(ProviderEdit {
            provider_id: String::from("p2"),
            adapter_id: String::from("openai"),
            display_name: String::from("P2"),
            base_url: String::from("https://api.openai.com/v1"),
            enabled: true,
        });
        panel.note_save_started(7);
        panel.note_save_failed("STORAGE_CONFLICT", "配置修订冲突");
        assert!(panel.should_preserve_on_reload());
        assert!(panel.dirty, "draft kept");
        panel.apply_config(config(5), true);
        assert_eq!(panel.revision(), Some(5));
        assert!(panel.providers.iter().any(|p| p.provider_id == "p2"));
        assert!(panel.dirty);
        let write = panel.projection().expect("projection");
        assert_eq!(write.expected_revision, 5);
        assert!(write.providers.iter().any(|p| p.provider_id == "p2"));
    }

    /// M2: unknown durability is a warning, never a synced claim.
    #[test]
    fn unknown_durability_stays_a_warning() {
        let mut panel = loaded();
        panel.upsert_provider(ProviderEdit {
            provider_id: String::from("p2"),
            adapter_id: String::from("openai"),
            display_name: String::from("P2"),
            base_url: String::from("https://api.openai.com/v1"),
            enabled: true,
        });
        panel.note_save_started(9);
        panel.apply_saved(ModelConfigSaved {
            config_revision: 1,
            changed: true,
            durability: DurabilityView::Unknown,
            providers: vec![],
            models: vec![],
            routes: ModelRoutesView::default(),
        });
        assert!(panel.durability_warning);
        assert!(!panel.status.contains("已保存配置"));
        assert!(panel.status.contains("耐久性未确认"));
        assert_eq!(panel.revision(), Some(1));
    }

    /// M2: while a read or write is in flight, edits are refused so a late
    /// snapshot cannot silently overwrite a newer draft.
    #[test]
    fn edits_are_blocked_while_loading_or_saving() {
        let mut panel = loaded();
        panel.loading_config = true;
        panel.toggle_provider("p1");
        assert!(panel.providers[0].enabled, "no toggle while loading");
        assert!(!panel.dirty);
        assert_eq!(panel.write_blocker(), Some(WriteBlocker::Loading));

        panel.loading_config = false;
        panel.saving = true;
        panel.toggle_model("p1:gpt-image-2");
        assert!(panel.models[0].enabled, "no toggle while saving");
        assert_eq!(panel.write_blocker(), Some(WriteBlocker::Saving));
    }

    /// M2: no write before a snapshot/catalog is available; invalid catalog
    /// blocks writes without touching existing entries.
    #[test]
    fn write_gate_requires_revision_and_valid_catalog() {
        let mut panel = ModelPanel::new();
        assert_eq!(panel.write_blocker(), Some(WriteBlocker::Loading));
        panel.apply_catalog(CatalogSnapshotView {
            valid: false,
            catalog_version: None,
            error: Some(String::from("目录摘要不匹配")),
            adapters: vec![],
            models: vec![],
            image_generation_sizes: vec![],
        });
        panel.apply_config(config(0), false);
        panel.dirty = true;
        assert_eq!(panel.write_blocker(), Some(WriteBlocker::CatalogInvalid));
        assert!(panel.catalog_error().is_some());
        assert_eq!(panel.providers.len(), 1, "existing entries are kept");
    }

    /// M2: provider/model local validation mirrors the contract rules.
    #[test]
    fn local_validation_rejects_bad_identity_and_duplicates() {
        assert!(valid_provider_id("p1"));
        assert!(valid_provider_id("P-2"));
        assert!(!valid_provider_id(""));
        assert!(!valid_provider_id("-p1"));
        assert!(!valid_provider_id("p 1"));
        assert!(validate_provider("p1", "名称", "openai", "https://api.openai.com/v1").is_ok());
        assert!(validate_provider("p 1", "名称", "openai", "https://x.test/v1").is_err());
        assert!(validate_provider("p1", "", "openai", "https://x.test/v1").is_err());
        assert!(validate_provider("p1", "名称", "", "https://x.test/v1").is_err());
        assert!(validate_provider("p1", "名称", "openai", "ftp://x.test").is_err());
        assert!(validate_model("p1", "m", "M", &[String::from("p1:m")]).is_err());
        assert!(validate_model("", "m", "M", &[]).is_err());
        assert!(validate_model("p1", "m", "M", &[]).is_ok());
    }

    /// M2-C: config requests are bound to the core root + panel generation and
    /// are routed independently of any document session generation.
    #[test]
    fn config_scope_routes_by_root_and_panel_generation() {
        let mut scope = ConfigScope::default();
        scope.begin_panel();
        scope.note_request(1, ConfigRequestKind::Config);
        assert_eq!(scope.route(1), ConfigRoute::Current);
        assert_eq!(scope.route(1), ConfigRoute::Unknown, "a slot answers once");

        // A fresh panel instance makes an older slot stale, never current.
        scope.note_request(2, ConfigRequestKind::Catalog);
        scope.begin_panel();
        assert_eq!(scope.route(2), ConfigRoute::Stale);

        // A new core root clears the slots instead of leaking them.
        scope.note_request(3, ConfigRequestKind::Save);
        assert!(scope.has_pending_write());
        scope.new_root();
        assert_eq!(scope.route(3), ConfigRoute::Unknown);
        assert!(!scope.has_pending_write());

        // Writes are counted separately from reads.
        scope.note_request(4, ConfigRequestKind::Config);
        assert!(!scope.has_pending_write());
        scope.note_request(5, ConfigRequestKind::Save);
        assert!(scope.has_pending_write());
        assert_eq!(scope.route(5), ConfigRoute::Current);
        assert_eq!(scope.route(4), ConfigRoute::Current);
    }

    /// A shared gate: widgets and form confirms use `edit_action`; the main
    /// save additionally refuses while an unapplied form is open.
    #[test]
    fn panel_gates_cover_frozen_busy_composing_and_open_forms() {
        let mut panel = loaded();
        assert_eq!(edit_action(&panel, false, false), PanelAction::Allowed);
        assert_eq!(edit_action(&panel, true, false), PanelAction::Frozen);
        assert_eq!(edit_action(&panel, false, true), PanelAction::Composing);
        panel.loading_config = true;
        assert_eq!(edit_action(&panel, false, false), PanelAction::Busy);
        panel.loading_config = false;
        assert_eq!(
            edit_action(&panel, false, false),
            PanelAction::Allowed,
            "a form confirm is not blocked by its own open form"
        );
        assert_eq!(
            save_action(&panel, false, false, true),
            PanelAction::FormOpen,
            "the main save must not send the old projection behind a form"
        );
        assert_eq!(
            save_action(&panel, false, false, false),
            PanelAction::Allowed
        );
        assert_eq!(
            save_action(&panel, false, true, true),
            PanelAction::Composing
        );
        assert_eq!(save_action(&panel, true, true, true), PanelAction::Frozen);
        assert!(!PanelAction::Frozen.message().is_empty());
    }

    /// A plain refresh (or a conflict reload) keeps unsaved edits and only takes
    /// the fresh revision and authoritative snapshot.
    #[test]
    fn refresh_preserves_dirty_draft_and_takes_the_new_revision() {
        let mut panel = loaded();
        panel.upsert_provider(ProviderEdit {
            provider_id: String::from("p2"),
            adapter_id: String::from("openai"),
            display_name: String::from("P2"),
            base_url: String::from("https://api.openai.com/v1"),
            enabled: true,
        });
        assert!(panel.should_preserve_on_reload());
        let mut fresh = config(4);
        fresh.providers.push(provider_view("p3", true));
        panel.apply_config(fresh, panel.should_preserve_on_reload());
        assert_eq!(panel.revision(), Some(4));
        assert!(panel.dirty, "the draft must survive a refresh");
        assert!(panel.providers.iter().any(|p| p.provider_id == "p2"));
        assert!(
            !panel.providers.iter().any(|p| p.provider_id == "p3"),
            "the draft is not replaced by the snapshot"
        );
        let write = panel.projection().expect("projection");
        assert_eq!(write.expected_revision, 4);
        assert!(write.providers.iter().any(|p| p.provider_id == "p2"));
    }

    /// M2-D: a failed read keeps the display/draft but locks writes until the
    /// same source reads successfully again (loading=false alone is not enough).
    #[test]
    fn read_failure_locks_writes_until_a_successful_reread() {
        let mut panel = loaded();
        panel.dirty = true;
        panel.note_config_failed("INVALID_FILE", "配置文件损坏");
        assert!(
            panel.revision().is_some(),
            "the old revision is still shown"
        );
        assert_eq!(panel.write_blocker(), Some(WriteBlocker::ReadFailed));
        assert!(panel.projection().is_none());

        panel.apply_config(config(1), true);
        assert!(panel.write_blocker().is_none(), "a successful U13 unlocks");

        panel.note_catalog_failed("INVALID_FILE", "目录读取失败");
        assert_eq!(panel.write_blocker(), Some(WriteBlocker::ReadFailed));
        panel.apply_catalog(catalog());
        assert!(panel.write_blocker().is_none());
    }

    /// M2-F: only actual additions/changes are submitted. Unchanged legacy
    /// `manual`/`discovered` rows are omitted (and preserved by core), while a
    /// changed legacy row is still sent so core can reject it explicitly.
    #[test]
    fn projection_sends_only_changed_rows_and_omits_legacy_ones() {
        let mut panel = loaded();
        let mut baseline = config(2);
        let mut manual = model_view("p1:manual-row", ModelKindView::Image, true);
        manual.source = String::from("manual");
        baseline.models.push(manual);
        let mut discovered = model_view("p1:found-row", ModelKindView::Chat, true);
        discovered.source = String::from("discovered");
        baseline.models.push(discovered);
        panel.apply_config(baseline, false);

        // Unrelated rename: only the provider row is sent, no model rows.
        let mut renamed = panel.providers[0].clone();
        renamed.display_name = String::from("Renamed");
        panel.upsert_provider(renamed);
        let write = panel.projection().expect("projection");
        assert_eq!(write.providers.len(), 1);
        assert!(write.models.is_empty(), "unchanged rows must be omitted");

        // A changed legacy model is not silently dropped: it is submitted.
        let mut changed = panel
            .models
            .iter()
            .find(|model| model.model_key == "p1:manual-row")
            .cloned()
            .expect("manual row");
        changed.display_name = String::from("Manual renamed");
        panel.upsert_model(changed);
        let write = panel.projection().expect("projection");
        assert!(
            write
                .models
                .iter()
                .any(|model| model.model_key == "p1:manual-row"),
            "a real edit to a legacy row must be submitted, not dropped"
        );
        assert!(
            !write
                .models
                .iter()
                .any(|model| model.model_key == "p1:found-row"),
            "unchanged discovered row stays untouched"
        );
    }

    /// M2-E: unknown durability survives reads and an older synced result; only
    /// a synced save at/above the raising revision or an explicit acknowledgment
    /// clears it.
    #[test]
    fn durability_warning_has_a_revision_bound_lifecycle() {
        let mut panel = loaded();
        panel.note_save_started(9);
        panel.apply_saved(ModelConfigSaved {
            config_revision: 5,
            changed: true,
            durability: DurabilityView::Unknown,
            providers: vec![provider_view("p1", true)],
            models: vec![model_view("p1:gpt-image-2", ModelKindView::Image, true)],
            routes: ModelRoutesView::default(),
        });
        assert!(panel.durability_warning);
        panel.apply_config(config(5), false);
        assert!(panel.durability_warning, "a U13 read must not clear it");
        panel.discard_draft();
        assert!(
            panel.durability_warning,
            "a draft discard is not confirmation"
        );
        panel.apply_saved(ModelConfigSaved {
            config_revision: 4,
            changed: true,
            durability: DurabilityView::Synced,
            providers: vec![provider_view("p1", true)],
            models: vec![model_view("p1:gpt-image-2", ModelKindView::Image, true)],
            routes: ModelRoutesView::default(),
        });
        assert!(
            panel.durability_warning,
            "an older Synced result must not clear a newer Unknown"
        );
        panel.apply_saved(ModelConfigSaved {
            config_revision: 6,
            changed: true,
            durability: DurabilityView::Synced,
            providers: vec![provider_view("p1", true)],
            models: vec![model_view("p1:gpt-image-2", ModelKindView::Image, true)],
            routes: ModelRoutesView::default(),
        });
        assert!(!panel.durability_warning);

        // §9.29: acknowledgment only grants an explicit close; the Unknown
        // fact, its visible warning and revision must stay until Synced.
        panel.note_save_started(10);
        panel.apply_saved(ModelConfigSaved {
            config_revision: 7,
            changed: true,
            durability: DurabilityView::Unknown,
            providers: vec![provider_view("p1", true)],
            models: vec![model_view("p1:gpt-image-2", ModelKindView::Image, true)],
            routes: ModelRoutesView::default(),
        });
        assert!(!panel.warning_acknowledged());
        assert!(panel.acknowledge_durability_warning());
        assert!(
            panel.durability_warning,
            "the Unknown fact must remain visible after acknowledgment"
        );
        assert_eq!(panel.durability_warning_revision(), Some(7));
        assert!(panel.warning_acknowledged());
        assert!(panel.status.contains("不代表已同步"));

        // A read or hidden/reopen cycle does not fake a sync.
        panel.apply_config(config(7), false);
        assert!(panel.durability_warning);
        assert!(panel.warning_acknowledged());

        // A newer Unknown needs a fresh acknowledgment.
        panel.note_save_started(11);
        panel.apply_saved(ModelConfigSaved {
            config_revision: 8,
            changed: true,
            durability: DurabilityView::Unknown,
            providers: vec![provider_view("p1", true)],
            models: vec![model_view("p1:gpt-image-2", ModelKindView::Image, true)],
            routes: ModelRoutesView::default(),
        });
        assert!(panel.durability_warning);
        assert!(!panel.warning_acknowledged());
        assert_eq!(panel.durability_warning_revision(), Some(8));

        // Only a corresponding/newer Synced save clears the fact.
        panel.apply_saved(ModelConfigSaved {
            config_revision: 8,
            changed: true,
            durability: DurabilityView::Synced,
            providers: vec![provider_view("p1", true)],
            models: vec![model_view("p1:gpt-image-2", ModelKindView::Image, true)],
            routes: ModelRoutesView::default(),
        });
        assert!(!panel.durability_warning);
        assert_eq!(panel.durability_warning_revision(), None);
        assert!(!panel.warning_acknowledged());
    }

    /// M2-G: an edit preserves the stored enabled flag; only new rows default on.
    #[test]
    fn editing_a_model_preserves_its_enabled_flag() {
        let mut panel = loaded();
        panel.models[0].enabled = false;
        assert!(!panel.model_enabled_for_edit(Some("p1:gpt-image-2")));
        assert!(
            panel.model_enabled_for_edit(None),
            "new rows default enabled"
        );
        panel.upsert_model(ModelEdit {
            model_key: String::from("p1:gpt-image-2"),
            provider_id: String::from("p1"),
            remote_model_id: String::from("gpt-image-2"),
            kind: ModelKindView::Image,
            display_name: String::from("Renamed"),
            enabled: panel.model_enabled_for_edit(Some("p1:gpt-image-2")),
        });
        assert!(!panel.models[0].enabled);
        let write = panel.projection().expect("projection");
        assert!(write.models.iter().any(|model| !model.enabled));
    }

    /// M2-G: changing the provider protocol re-verifies candidates instead of
    /// reusing the old `available=true`, and invalid routes are removed with an
    /// explicit message (no silent model substitution).
    #[test]
    fn adapter_change_reverifies_candidates_and_drops_stale_routes() {
        let mut panel = loaded();
        assert!(panel.is_routable("p1:gpt-image-2"));
        assert_eq!(panel.routes.image, vec![String::from("p1:gpt-image-2")]);

        let mut provider = panel.providers[0].clone();
        provider.adapter_id = String::from("apimart");
        panel.upsert_provider(provider);
        assert!(
            !panel.is_routable("p1:gpt-image-2"),
            "the OpenAI availability must not vouch for the APIMart protocol"
        );
        let dropped = panel.revalidate_routes_after_adapter_change("p1", "openai");
        assert_eq!(dropped, vec![String::from("p1:gpt-image-2")]);
        assert!(panel.routes.image.is_empty());
        assert!(panel.status.contains("协议已变更"));

        // An unchanged adapter still honours the stored availability, including
        // the conservative available=false case.
        let mut panel = loaded();
        let mut stored = config(3);
        stored.models[0].available = false;
        panel.apply_config(stored, false);
        assert!(!panel.is_routable("p1:gpt-image-2"));
        panel.apply_config(config(3), false);
        assert!(panel.is_routable("p1:gpt-image-2"));
    }

    /// M2-H: the template picker is driven by the draft provider's adapter and
    /// the selected kind; zero templates is a valid answer, not a missing entry.
    #[test]
    fn template_selection_filters_by_adapter_and_kind() {
        let mut catalog = catalog();
        catalog.models.push(CatalogModelTemplateView {
            adapter_id: String::from("openai"),
            remote_model_id: String::from("gpt-video-1"),
            kind: ModelKindView::Video,
            display_name: String::from("GPT Video"),
            description: String::new(),
            badge: None,
            image_sizing: None,
        });
        catalog.adapters.push(CatalogAdapterView {
            adapter_id: String::from("apimart"),
            fixed_base_url: None,
        });
        let mut panel = ModelPanel::new();
        panel.apply_catalog(catalog);
        panel.apply_config(config(0), false);
        assert_eq!(panel.templates_for("p1", ModelKindView::Image).len(), 1);
        assert_eq!(panel.templates_for("p1", ModelKindView::Video).len(), 1);
        assert!(panel.templates_for("p1", ModelKindView::Audio).is_empty());

        panel.upsert_provider(ProviderEdit {
            provider_id: String::from("p2"),
            adapter_id: String::from("apimart"),
            display_name: String::from("APIMart"),
            base_url: String::from("https://apimart.example.invalid/v1"),
            enabled: true,
        });
        assert!(
            panel.templates_for("p2", ModelKindView::Image).is_empty(),
            "a protocol with zero templates still exists; the picker says so"
        );
        let key = model_key("p2", "custom-only");
        assert_eq!(key, "p2:custom-only");
    }
}
