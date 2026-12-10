//! UI-side projection of one core document.
//!
//! The view and the command layer never see `drawcanvas_core` DTOs directly:
//! [`super::core_backend`] maps core documents, sessions and save outcomes into
//! these structs. This module is the single place that knows the default
//! on-screen size of a node whose document geometry has no persisted width or
//! height.

use crate::canvas::geometry::{Point, Rect, Viewport};

/// Per-type display size used when the document stores no width/height.
/// Source: `canvas-graph.ts` `defaultWidths`/`defaultHeights`.
#[must_use]
pub fn default_node_size(type_key: &str, collapsed: bool) -> (f32, f32) {
    match type_key {
        "prompt" => (272.0, 199.0),
        "storyboard" => (360.0, 500.0),
        "shot-list" => (380.0, 500.0),
        "generator" => (272.0, 282.0),
        "compositor" => (292.0, 370.0),
        "image" => (292.0, 293.0),
        "layer-split" => (430.0, 580.0),
        "reference-folder" => (328.0, if collapsed { 98.0 } else { 372.0 }),
        "note" => (272.0, 162.0),
        "chat" => (272.0, 400.0),
        "video" => (310.0, 438.0),
        "video-reference" => (340.0, 370.0),
        "audio" => (310.0, 370.0),
        _ => (272.0, 199.0),
    }
}

/// One node, ready for painting and hit-testing.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeView {
    pub id: String,
    /// Contract node type key (`prompt`, `note`, `image`, ...).
    pub type_key: String,
    /// Display label derived from the contract node type.
    pub kind: String,
    pub title: String,
    /// World-space geometry; width/height already resolved.
    pub rect: Rect,
    /// Editable text (`subtitle`) for prompt and note nodes; `None` otherwise.
    pub text: Option<String>,
    /// Raw `subtitle` for every type (generator/compositor show it).
    pub subtitle: Option<String>,
    /// Node accent colour exactly as persisted (React default when absent).
    pub color: Option<String>,
    /// Managed image name when present (never a local path).
    pub image_file: Option<String>,
    pub image_files: Vec<String>,
    pub collapsed: bool,
    /// Generator fields read from the typed contract, never from `extra`.
    pub model_key: Option<String>,
    pub image_size: Option<String>,
    pub generation_count: Option<u8>,
    pub generation_status: Option<String>,
}

/// One connection, by node ids.
#[derive(Debug, Clone, PartialEq)]
pub struct ConnectionView {
    pub id: String,
    pub from: String,
    pub to: String,
}

/// Session flags mirrored from the core; authoritative in the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionView {
    pub revision: u64,
    pub needs_save: bool,
    pub save_warning: bool,
    pub last_confirmed_revision: Option<u64>,
    pub last_replaced_revision: Option<u64>,
    pub undo_depth: u8,
    pub redo_depth: u8,
}

/// Everything the close path must consider before submitting `close_document`.
///
/// `requested` is the user intent, `in_flight` counts accepted commands whose
/// result has not arrived, and the flags come from the core session plus the
/// local viewport merge. Closing on a stale `needs_save=false` while an edit or
/// viewport change is still queued is exactly what this gate prevents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CloseGate {
    pub requested: bool,
    pub in_flight: u32,
    pub needs_save: bool,
    pub save_warning: bool,
    pub viewport_dirty: bool,
    /// Inline text differs from the last core-confirmed text.
    pub draft_dirty: bool,
    /// An input method is composing; preedit must never be committed or lost.
    pub composing: bool,
    /// Model configuration would lose state on close: unsaved draft, an
    /// unapplied provider/model form or an unacknowledged durability warning.
    pub model_dirty: bool,
    /// A model config save is in flight (configuration writes share the close
    /// gate; two explicit discards never authorize dropping model state).
    pub model_busy: bool,
    /// One of the model config inputs is composing.
    pub model_composing: bool,
    /// The model config durability warning has not been acknowledged.
    pub model_warning: bool,
}

impl CloseGate {
    #[must_use]
    pub fn may_close(self) -> bool {
        self.requested
            && self.in_flight == 0
            && !self.needs_save
            && !self.save_warning
            && !self.viewport_dirty
            && !self.draft_dirty
            && !self.composing
            && !self.model_dirty
            && !self.model_busy
            && !self.model_composing
            && !self.model_warning
    }
}

/// A whole document projected for the editor.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentView {
    pub document_id: String,
    pub name: String,
    pub nodes: Vec<NodeView>,
    pub connections: Vec<ConnectionView>,
    /// Display viewport (f32) for painting.
    pub viewport: Viewport,
    /// Exact persisted viewport from the core, untouched by f32 display.
    pub persisted_viewport: (f64, f64, f64),
    pub session: SessionView,
}

/// Run mode requested by the entry point; the adapter maps it to the core enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendMode {
    Mock,
    /// Selectable once the real provider path is authorised; stage 3 is mock.
    #[allow(dead_code, reason = "real mode is a later batch; no call site today")]
    Real,
}

/// Inline text commit state: the committed text is only replaced by a core
/// success, never by the request itself. A failed commit keeps the draft.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextCommit {
    committed: String,
    pending: Option<(u64, String)>,
}

impl TextCommit {
    #[must_use]
    pub fn new(text: String) -> Self {
        Self {
            committed: text,
            pending: None,
        }
    }

    #[must_use]
    pub fn committed(&self) -> &str {
        &self.committed
    }

    #[must_use]
    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Starts one commit. Refuses when another is pending or the text is
    /// unchanged; the committed value is not touched here.
    pub fn begin(&mut self, request_id: u64, text: String) -> bool {
        if self.pending.is_some() || text == self.committed {
            return false;
        }
        self.pending = Some((request_id, text));
        true
    }

    /// A matching success is the only place `committed` advances.
    pub fn confirm(&mut self, request_id: u64) -> bool {
        if self.pending.as_ref().map(|(id, _)| *id) != Some(request_id) {
            return false;
        }
        if let Some((_, text)) = self.pending.take() {
            self.committed = text;
        }
        true
    }

    /// A matching failure drops the pending request but keeps the draft.
    pub fn fail(&mut self, request_id: u64) -> bool {
        if self.pending.as_ref().map(|(id, _)| *id) != Some(request_id) {
            return false;
        }
        self.pending = None;
        true
    }

    #[must_use]
    pub fn draft_dirty(&self, input: &str, composing: bool) -> bool {
        composing || input != self.committed
    }
}

/// Model kind as the UI consumes it (the four DTO kinds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModelKindView {
    Chat,
    Image,
    Video,
    Audio,
}

impl ModelKindView {
    pub const ALL: [Self; 4] = [Self::Chat, Self::Image, Self::Video, Self::Audio];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "对话",
            Self::Image => "图片",
            Self::Video => "视频",
            Self::Audio => "音频",
        }
    }
}

/// Durability the UI may present; `Unknown` is always shown as a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DurabilityView {
    #[default]
    Synced,
    BestEffort,
    Unknown,
}

impl DurabilityView {}

/// One configured provider, read-only projection of U13.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderView {
    pub provider_id: String,
    pub adapter_id: String,
    pub display_name: String,
    pub base_url: String,
    pub enabled: bool,
    /// `hasApiKey` mirrors ref existence only; the state can still be `missing`.
    pub has_api_key: bool,
    pub credential_state: String,
    pub cleanup_pending: bool,
}

/// One configured model, read-only projection of U13.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelView {
    pub model_key: String,
    pub provider_id: String,
    pub remote_model_id: String,
    pub kind: ModelKindView,
    pub display_name: String,
    pub source: String,
    pub enabled: bool,
    pub available: bool,
}

/// `routes[modality]` lists up to three model keys in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelRoutesView {
    pub chat: Vec<String>,
    pub image: Vec<String>,
    pub video: Vec<String>,
    pub audio: Vec<String>,
}

impl ModelRoutesView {
    #[must_use]
    pub fn for_kind(&self, kind: ModelKindView) -> &Vec<String> {
        match kind {
            ModelKindView::Chat => &self.chat,
            ModelKindView::Image => &self.image,
            ModelKindView::Video => &self.video,
            ModelKindView::Audio => &self.audio,
        }
    }

    pub fn for_kind_mut(&mut self, kind: ModelKindView) -> &mut Vec<String> {
        match kind {
            ModelKindView::Chat => &mut self.chat,
            ModelKindView::Image => &mut self.image,
            ModelKindView::Video => &mut self.video,
            ModelKindView::Audio => &mut self.audio,
        }
    }
}

/// U13 snapshot, flattened for the panel and the backend seam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelConfigView {
    pub config_revision: u64,
    pub catalog_valid: bool,
    pub catalog_version: Option<String>,
    pub catalog_error: Option<String>,
    pub providers: Vec<ProviderView>,
    pub models: Vec<ModelView>,
    pub routes: ModelRoutesView,
    pub mock_ready: bool,
    pub real_ready: bool,
}

/// One adapter as projected by `get_model_catalog`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogAdapterView {
    pub adapter_id: String,
    /// Core-owned forced address (null for adapters that accept a user address).
    pub fixed_base_url: Option<String>,
}

/// One image-size suggestion; `supported_sizes` is the authoritative set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogImageSizingView {
    pub options: Vec<(String, String)>,
    pub default_size: String,
    pub supported_sizes: Vec<String>,
}

/// One built-in model template from the verified D10 artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogModelTemplateView {
    pub adapter_id: String,
    pub remote_model_id: String,
    pub kind: ModelKindView,
    pub display_name: String,
    pub description: String,
    pub badge: Option<String>,
    pub image_sizing: Option<CatalogImageSizingView>,
}

/// Read-only catalog projection (M2 addition; never user configuration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSnapshotView {
    pub valid: bool,
    pub catalog_version: Option<String>,
    pub error: Option<String>,
    pub adapters: Vec<CatalogAdapterView>,
    pub models: Vec<CatalogModelTemplateView>,
    /// The core-validated global image-size table in its original order. This
    /// is the document-validity set, not a per-model support list.
    pub image_generation_sizes: Vec<String>,
}

/// One editable provider sent back with U14.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEdit {
    pub provider_id: String,
    pub adapter_id: String,
    pub display_name: String,
    pub base_url: String,
    pub enabled: bool,
}

/// One editable model sent back with U14; `model_key` is derived by the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelEdit {
    pub model_key: String,
    pub provider_id: String,
    pub remote_model_id: String,
    pub kind: ModelKindView,
    pub display_name: String,
    pub enabled: bool,
}

/// One full non-sensitive editable projection (U14 request body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelConfigWrite {
    pub expected_revision: u64,
    pub providers: Vec<ProviderEdit>,
    pub models: Vec<ModelEdit>,
    pub routes: ModelRoutesView,
}

/// U14 success outcome, flattened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelConfigSaved {
    pub config_revision: u64,
    pub changed: bool,
    pub durability: DurabilityView,
    pub providers: Vec<ProviderView>,
    pub models: Vec<ModelView>,
    pub routes: ModelRoutesView,
}

/// Result of one save attempt, already flattened for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveView {
    /// `Saved`: the current revision is on disk and confirmed.
    Confirmed {
        revision: u64,
        needs_save: bool,
        save_warning: bool,
    },
    /// `SavedWithUnknownDurability`: content replaced, durability unknown.
    UnknownDurability {
        revision: u64,
        needs_save: bool,
        save_warning: bool,
        message: String,
    },
    /// `SavedStale`: an older revision landed; a follow-up save is required.
    Stale {
        saved_revision: u64,
        current_revision: u64,
        needs_save: bool,
        save_warning: bool,
        warning: Option<String>,
    },
    /// `Failed`: the old file was kept (or replaced, see `target_replaced`).
    Failed {
        attempted_revision: u64,
        needs_save: bool,
        save_warning: bool,
        code: String,
        message: String,
        target_replaced: bool,
    },
}

/// App-side task projection (never a core DTO in the view).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStateView {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskExecutionModeView {
    Mock,
    Real,
}

/// One task row mirrored field-by-field from the core `TaskSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskView {
    pub task_id: String,
    pub document_id: String,
    pub node_id: String,
    pub batch_index: u32,
    pub attempt: u64,
    pub input_revision: String,
    pub state: TaskStateView,
    pub provider_id: String,
    pub adapter_id: String,
    pub model_key: String,
    pub remote_model_id: String,
    pub execution_mode: TaskExecutionModeView,
    pub route_candidate_index: u32,
    pub execution_started: bool,
    pub durability_warning: bool,
    pub repair_required: bool,
    pub error_code: Option<String>,
    pub error_detail: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One operation or refresh failure; display-only, never a written fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFailureView {
    pub code: String,
    pub detail: Option<String>,
    pub message: String,
}

/// One authoritative task refresh, with independent operation/document/task
/// errors. `tasks=None` means "not read" (keep the old projection, mark stale);
/// `Some(vec![])` is a confirmed empty table.
#[derive(Debug)]
pub struct TaskUpdateView {
    pub document: Option<DocumentView>,
    pub tasks: Option<Vec<TaskView>>,
    pub operation_error: Option<TaskFailureView>,
    pub document_error: Option<TaskFailureView>,
    pub tasks_error: Option<TaskFailureView>,
}

/// One batch row whose image/edge steps all succeeded and which B1a-II may
/// submit. It never carries a task state; the authoritative table decides that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationReadyRow {
    pub row_index: usize,
    pub node_id: String,
    pub reused: bool,
}

/// Partial facts of one `CreateGenerationBatch`. Private to the app worker:
/// created nodes and ready rows are kept separately, so an isolated node (Add
/// succeeded, Connect failed) can never be mistaken for a submittable row.
#[derive(Debug)]
#[allow(dead_code, reason = "B1a-II adopts these facts in the editor")]
pub struct GenerationBatchResult {
    /// Latest authoritative snapshot produced by a successful step; `None`
    /// means no step (or the initial read) succeeded, and no cached image is
    /// cleared.
    pub document: Option<DocumentView>,
    pub created_node_ids: Vec<String>,
    pub ready_rows: Vec<GenerationReadyRow>,
    /// Index of the first row whose graph step failed; later rows were not run.
    pub failed_row: Option<usize>,
    pub operation_error: Option<TaskFailureView>,
    pub document_error: Option<TaskFailureView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentProjectView {
    pub document_id: String,
    pub file_sha256: String,
    pub external_sha256: Option<String>,
    pub external_file: bool,
    pub name: String,
    pub updated_at: String,
    pub updated_at_millis: Option<i64>,
    pub node_count: usize,
    pub colors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentDocumentsView {
    pub projects: Vec<RecentProjectView>,
    pub readable_count: usize,
    pub unreadable_count: usize,
    pub complete: bool,
    pub access_warning: Option<String>,
}

/// The outcome of one queued command, tagged with its request id so late
/// results can be matched to the save ticket that started them.
#[derive(Debug)]
pub enum BackendResult {
    GraphCopied {
        marker: String,
        count: usize,
    },
    DocumentAccessRecorded {
        document_id: String,
        durability: DurabilityView,
    },
    DocumentDeleted {
        document_id: String,
        session_closed: bool,
        durability: DurabilityView,
    },
    DocumentsListed {
        listing: RecentDocumentsView,
    },
    /// A document was created, imported or opened.
    Opened {
        document: DocumentView,
    },
    /// One graph operation was applied; `document` is the new body.
    GraphApplied {
        document: DocumentView,
        /// True when the call advanced the core revision. `affectedNodeIds`
        /// is empty for semantic changes such as `set_viewport`/`disconnect`,
        /// so the adapter compares the revision before/after instead.
        changed: bool,
        affected: Vec<String>,
    },
    /// A save finished; the UI branches on the outcome kind.
    Saved {
        save: SaveView,
    },
    DocumentExported {
        durability: DurabilityView,
    },
    /// The session was closed.
    Closed {
        document_id: String,
    },
    /// One task command finished; the authoritative document/tasks refresh
    /// travels with it (the operation error is separate from refresh errors).
    TasksUpdated {
        update: Box<TaskUpdateView>,
    },
    /// A not-yet-displayed document candidate was prepared in its own core
    /// session. The current session and its epoch are unchanged.
    CandidatePrepared {
        intent_id: u64,
        candidate_id: String,
        document: DocumentView,
    },
    /// The intent's own candidate session was released (or was already gone).
    CandidateReleased {
        intent_id: u64,
        candidate_id: String,
    },
    /// A file-picker duplicate reused the current session without resetting
    /// document widgets, drafts, viewport or the session epoch.
    CurrentDocumentReused {
        intent_id: u64,
        document_id: String,
    },
    /// One managed image was read by the core and is ready to paint.
    ImageLoaded {
        file_name: String,
        image: std::sync::Arc<gpui::Image>,
    },
    /// Reading one managed image failed; the node keeps a placeholder.
    ImageFailed {
        file_name: String,
        code: String,
        message: String,
    },
    /// U13 model configuration snapshot.
    ModelConfigLoaded {
        config: ModelConfigView,
    },
    /// Read-only model catalog projection (adapters and built-in templates).
    ModelCatalogLoaded {
        catalog: CatalogSnapshotView,
    },
    /// U14 write outcome; the panel then re-fetches U13 for readiness.
    ModelConfigSaved {
        saved: ModelConfigSaved,
    },
    /// B1a-I: partial facts of one generation-batch creation. The editor does
    /// not adopt this yet; B1a-II attaches the visible entry and submission.
    #[allow(dead_code, reason = "B1a-II adopts the batch result in the editor")]
    GenerationBatchCreated {
        batch: Box<GenerationBatchResult>,
    },
    /// The command was rejected or failed; `code` is the contract code.
    Failed {
        code: String,
        message: String,
    },
}

/// One event from the core worker back to the editor.
#[derive(Debug)]
pub struct BackendEvent {
    pub request_id: u64,
    /// Short command label ("保存", "连线", ...), never document content.
    pub label: &'static str,
    /// Document the command was accepted for (its target), not the document
    /// that happens to be current when the result is assembled. A stale
    /// command's failure therefore cannot masquerade as a current-document
    /// result.
    pub document_id: Option<String>,
    /// Session generation the command was accepted in. Zero before the first
    /// open; incremented on every successful open/create/import and close, so a
    /// late result for a reopened document (`documentId` unchanged) is still
    /// stale.
    pub session_epoch: u64,
    /// New session generation produced by `Opened`/`Closed`; `None` for every
    /// other result (those stay in the command's generation).
    pub resulting_epoch: Option<u64>,
    pub result: BackendResult,
}

/// Persisted viewport target: untouched axes keep the document's exact f64
/// value instead of the f32 display value.
#[must_use]
pub fn persisted_viewport_target(
    persisted: Option<(f64, f64, f64)>,
    display_pan: (f32, f32),
    display_zoom: f32,
    pan_touched: bool,
    zoom_touched: bool,
) -> (f64, f64, f64) {
    let fallback = (
        f64::from(display_pan.0),
        f64::from(display_pan.1),
        f64::from(display_zoom),
    );
    let (x, y, zoom) = persisted.unwrap_or(fallback);
    (
        if pan_touched {
            f64::from(display_pan.0)
        } else {
            x
        },
        if pan_touched {
            f64::from(display_pan.1)
        } else {
            y
        },
        if zoom_touched {
            f64::from(display_zoom)
        } else {
            zoom
        },
    )
}

/// Canonical canvas viewport conversion helper (world pan + zoom).
#[must_use]
pub fn viewport_from_parts(x: f64, y: f64, zoom: f64) -> Viewport {
    Viewport::new(Point::new(x as f32, y as f32), zoom as f32)
}

/// Inverse of [`viewport_from_parts`], for `set_viewport`.
#[must_use]
pub fn viewport_to_parts(viewport: Viewport) -> (f64, f64, f64) {
    (
        f64::from(viewport.pan.x),
        f64::from(viewport.pan.y),
        f64::from(viewport.zoom),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_commit_only_advances_on_matching_success() {
        let mut commit = TextCommit::new(String::from("old"));
        assert!(commit.begin(7, String::from("draft")));
        assert!(
            !commit.begin(8, String::from("second")),
            "one commit at a time"
        );
        assert_eq!(commit.committed(), "old");
        assert!(!commit.confirm(8), "wrong request id cannot confirm");
        assert_eq!(commit.committed(), "old");
        assert!(commit.confirm(7));
        assert_eq!(commit.committed(), "draft");
        assert!(!commit.has_pending());
        // A failed commit keeps the previous committed text (draft survives in
        // the input and can be retried).
        assert!(commit.begin(9, String::from("draft2")));
        assert!(commit.fail(9));
        assert_eq!(commit.committed(), "draft");
        assert!(!commit.has_pending());
    }

    #[test]
    fn untouched_viewport_axes_keep_the_exact_f64_value() {
        let persisted = (10.123_456_789_f64, -3.000_000_1_f64, 8.000_000_1_f64);
        // Pan only: zoom must remain the document's exact value.
        let pan_only = persisted_viewport_target(Some(persisted), (42.5, -7.25), 8.0, true, false);
        assert_eq!(pan_only.0, 42.5);
        assert_eq!(pan_only.1, -7.25);
        assert_eq!(pan_only.2, 8.000_000_1);
        // Zoom at pointer touches both axes and writes the display values.
        let zoomed = persisted_viewport_target(Some(persisted), (42.5, -7.25), 2.5, true, true);
        assert_eq!(zoomed, (42.5, -7.25, 2.5));
        // No touch at all: save fallback keeps every original number.
        assert_eq!(
            persisted_viewport_target(Some(persisted), (1.0, 2.0), 0.5, false, false),
            persisted
        );
    }

    #[test]
    fn per_type_default_sizes_match_the_react_baselines() {
        assert_eq!(default_node_size("prompt", false), (272.0, 199.0));
        assert_eq!(default_node_size("image", false), (292.0, 293.0));
        assert_eq!(default_node_size("storyboard", false), (360.0, 500.0));
        assert_eq!(default_node_size("reference-folder", false), (328.0, 372.0));
        assert_eq!(default_node_size("reference-folder", true), (328.0, 98.0));
    }

    #[test]
    fn close_gate_waits_for_queued_edits_and_viewport() {
        let ready = CloseGate {
            requested: true,
            in_flight: 0,
            needs_save: false,
            save_warning: false,
            viewport_dirty: false,
            draft_dirty: false,
            composing: false,
            model_dirty: false,
            model_busy: false,
            model_composing: false,
            model_warning: false,
        };
        assert!(ready.may_close());

        // Confirmed arrived while an edit/viewport command is still queued.
        assert!(
            !CloseGate {
                in_flight: 1,
                ..ready
            }
            .may_close()
        );
        // The core session was dirty at confirmation.
        assert!(
            !CloseGate {
                needs_save: true,
                ..ready
            }
            .may_close()
        );
        // A local viewport change has not entered the core revision yet.
        assert!(
            !CloseGate {
                viewport_dirty: true,
                ..ready
            }
            .may_close()
        );
        // Durability warning blocks the close.
        assert!(
            !CloseGate {
                save_warning: true,
                ..ready
            }
            .may_close()
        );
        // Model configuration state also keeps the window open (§9.27 B).
        for gate in [
            CloseGate {
                model_dirty: true,
                ..ready
            },
            CloseGate {
                model_busy: true,
                ..ready
            },
            CloseGate {
                model_composing: true,
                ..ready
            },
            CloseGate {
                model_warning: true,
                ..ready
            },
        ] {
            assert!(!gate.may_close(), "model state must block the close");
        }
        // Nobody asked to close.
        assert!(
            !CloseGate {
                requested: false,
                ..ready
            }
            .may_close()
        );
    }

    #[test]
    fn close_gate_sequence_keeps_window_after_early_confirmed() {
        // Save in flight, then an edit and a viewport change are queued.
        let mut gate = CloseGate {
            requested: true,
            in_flight: 3,
            needs_save: true,
            save_warning: false,
            viewport_dirty: true,
            draft_dirty: false,
            composing: false,
            model_dirty: false,
            model_busy: false,
            model_composing: false,
            model_warning: false,
        };
        // Save confirmed (core session still saw a clean revision at write time).
        gate.in_flight -= 1;
        gate.needs_save = false;
        assert!(!gate.may_close(), "queued edit/viewport must block close");

        // The queued edit applied: the session is dirty again.
        gate.in_flight -= 1;
        gate.needs_save = true;
        assert!(!gate.may_close());

        // Follow-up save confirmed, the viewport was merged as well.
        gate.in_flight = 0;
        gate.needs_save = false;
        gate.viewport_dirty = false;
        assert!(gate.may_close());
    }

    #[test]
    fn viewport_parts_round_trip() {
        let viewport = viewport_from_parts(123.5, -88.25, 8.0);
        assert_eq!(viewport_to_parts(viewport), (123.5, -88.25, 8.0));
    }
}
