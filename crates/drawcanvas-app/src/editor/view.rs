//! Real GPUI editor window for the stage-3 core loop.
//!
//! A real window with toolbar, canvas painting (grid, nodes, connections,
//! selection and drag preview), pointer interaction (select/move/resize/
//! connect/pan/zoom), an honest status bar and the real `CoreApp` adapter on a
//! background worker: new/import/open fill the canvas, edits become graph
//! operations, saves are debounced (1200 ms, forced at 5000 ms) and a close
//! flushes first. Results from the worker are drained by a 50 ms timer task.
//!
//! Deliberately not wired yet (and therefore not rendered as working): prompt
//! and note text editing, the two-step image import/display, model
//! configuration, mock generation tasks, history/library, media playback.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ely_core::{
    buttons::Button,
    forms::{Input, InputEvent, TextInput},
    primitives::{FocusScope, Icon, IconName},
    shell::guard_close,
    theme::{ActiveTheme, IconSize, Mode, Theme},
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, BorderStyle, Bounds, ClipboardItem, Context, Div,
    Entity, ExternalPaths, FocusHandle, Focusable, Hsla, Image, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement,
    PathBuilder, Pixels, Render, ScrollDelta, ScrollEvent, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Task, Window, WindowBounds,
    WindowOptions, canvas, div, fill, img, outline, point, px, rgb, size,
};
use gpui_platform::application;

use crate::canvas::geometry::{Point, Rect, Viewport, clamp_ui_zoom};
use crate::canvas::scheduler::{CloseDecision, MAX_WAIT_MS, SaveScheduler};
use crate::canvas::view::{CanvasIntent, CanvasView};
use crate::palette::{canvas_tokens, drawcanvas_palette};

use super::app_assets::AppAssets;
use super::app_shell::{
    AppPage, PRIMARY_NAV, SETTINGS_NAV, SIDEBAR_WIDTH, clock_icon, page_icon, workspace_icon,
};
use super::commands::{
    BackendError, EditorBackend, EditorCommand, FolderImageAction, GenerationRow,
    MAX_FOLDER_IMAGES, UnavailableBackend, is_importable_image,
};
use super::core_backend::{CoreBackend, InitializedCore};
use super::flow::{EditorFlow, EventRoute, FinalizeRefusal, TextActivity, TextSignal};
use super::generation::{
    GenerationRequest, MAX_GENERATION_ROWS, ModelChoice, default_route_first_template,
    effective_size, model_block_reason, model_choices, plan_rows, reference_images,
    reuse_candidates, size_choices, template_for_model, validate_generation_request,
};
use super::input_frame::{TextSpace, text_frame};
use super::model::{
    BackendEvent, BackendMode, BackendResult, CatalogSnapshotView, CloseGate, DocumentView,
    GenerationBatchResult, GenerationReadyRow, ModelConfigView, ModelEdit, ModelKindView,
    ProviderEdit, RecentProjectView, SaveView, TaskFailureView, TaskStateView, TaskUpdateView,
    TaskView, TextCommit,
};
use super::model_panel::{
    ConfigRequestKind, ConfigRoute, ConfigScope, ModelForm, ModelPanel, PanelAction, ProviderForm,
    edit_action, model_key, save_action, validate_model, validate_provider,
};
use super::recent_projects::{
    AccessFailure, PendingAccess, PendingDeletion, RecentProjects, modified_label,
};
use super::scene::{HANDLE_HIT_RADIUS, NODE_MIN_SIZE, Scene};

/// Canvas topbar height from the original CSS (58px), layout only: pointer
/// positions are mapped with the measured canvas bounds, never this number.
const CANVAS_TOPBAR_H: f32 = 58.0;
const ZOOM_SENSITIVITY: f32 = 0.0015;
const WHEEL_LINE_PX: f32 = 18.0;
/// Ports are hit within this canvas radius.
const PORT_HIT_RADIUS: f32 = 10.0;
/// Merge continuous wheel/pan viewport changes before they enter the core
/// revision; the document revision should not grow once per wheel tick.
const VIEWPORT_MERGE_MS: u64 = 300;

#[derive(Clone)]
enum GraphAction {
    History {
        redo: bool,
    },
    Copy {
        nodes: Vec<String>,
    },
    Paste {
        marker: String,
        at: Point,
    },
    Group {
        nodes: Vec<String>,
    },
    FolderImage {
        node: String,
        expected_files: Vec<String>,
        index: usize,
        action: FolderImageAction,
    },
    ImportImages {
        target: ImageImportTarget,
        /// None starts the picker after ordinary drafts/in-flight edits settle.
        sources: Option<Vec<PathBuf>>,
    },
}

#[derive(Clone)]
enum ImageImportTarget {
    Folder {
        node: String,
        expected_files: Vec<String>,
    },
    Image {
        node: String,
        expected_file: Option<String>,
    },
}

impl ImageImportTarget {
    fn node(&self) -> &str {
        match self {
            Self::Folder { node, .. } | Self::Image { node, .. } => node,
        }
    }
}

fn can_group_images(scene: &Scene, selection: &[String]) -> bool {
    let nodes: Vec<_> = scene
        .nodes
        .iter()
        .filter(|node| selection.contains(&node.id))
        .collect();
    nodes.len() == selection.len()
        && nodes.len() >= 2
        && nodes
            .iter()
            .all(|node| node.type_key == "image" && node.image_file.is_some())
        && nodes
            .iter()
            .filter_map(|node| node.image_file.as_ref())
            .collect::<BTreeSet<_>>()
            .len()
            >= 2
}

fn suggested_export_name(name: &str) -> String {
    let name: String = name
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_control() || "\\/:*?\"<>|".contains(ch) {
                '-'
            } else {
                ch
            }
        })
        .collect();
    format!(
        "{}.drawcanvas",
        if name.is_empty() { "Untitled" } else { &name }
    )
}

/// View-side decision for one graph result: only a real core revision change
/// re-arms the save timeline. `affectedNodeIds` cannot be used because
/// `set_viewport`/`disconnect` are changes with no affected node.
fn note_graph_changed(scheduler: &mut SaveScheduler, changed: bool, now: u64) {
    if changed {
        scheduler.mark_edit(now);
    }
}

/// One viewport scheduling decision per tick.
///
/// Extracted from `on_tick` so the continuous-gesture timeline can be exercised
/// without a window: the 300 ms quiet merge alone starves the save while the
/// user keeps wheeling, so the 5000 ms checkpoint bound must eventually win.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewportTick {
    /// Nothing is due.
    None,
    /// The merge window elapsed: submit one `set_viewport`.
    Flush,
    /// Continuous wheel/zoom outlived the max wait: save the current viewport
    /// now instead of waiting for another quiet window.
    Checkpoint,
}

/// Applies one wheel zoom to the display viewport and returns whether the
/// value actually changed. A wheel at the clamp (or with zero delta) is not a
/// new local edit and must not re-arm a failed save timeline.
fn apply_wheel_zoom(viewport: &mut Viewport, local: Point, target: f32) -> bool {
    let target = clamp_ui_zoom(target);
    if target == viewport.zoom {
        // At the clamp the pan would only pick up float round-trip noise; this
        // is not a new edit and must not reopen a failed save timeline.
        return false;
    }
    let before = *viewport;
    let updated = before.zoom_at(local, target);
    if updated == before {
        return false;
    }
    *viewport = updated;
    true
}

fn viewport_tick(
    viewport: &super::flow::ViewportFlow,
    now: u64,
    idle: bool,
    save_blocked: bool,
) -> ViewportTick {
    if !idle {
        return ViewportTick::None;
    }
    if viewport.needs_flush(now, VIEWPORT_MERGE_MS) {
        ViewportTick::Flush
    } else if !save_blocked && viewport.checkpoint_due(now, MAX_WAIT_MS) {
        ViewportTick::Checkpoint
    } else {
        ViewportTick::None
    }
}

/// Section header with an optional action button.
fn section_title(
    label: &str,
    action: Option<Button>,
    colors: &ely_core::theme::Palette,
) -> gpui::Div {
    let mut row = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .pt_2()
        .child(
            div()
                .text_xs()
                .text_color(colors.fg_muted)
                .child(SharedString::from(label.to_owned())),
        );
    if let Some(button) = action {
        row = row.child(button);
    }
    row
}

fn fail(stage: &str, error: impl std::fmt::Display) -> ! {
    eprintln!("[editor] fatal at {stage}: {error}");
    std::process::exit(2);
}

/// Entry point for the new document window path (`main` without `--spike`).
pub fn run() {
    application()
        .with_assets(ely_core::Assets::before(AppAssets))
        .run(|cx: &mut App| {
            if let Err(error) = ely_core::init(cx) {
                fail("ely-core init (assets, fonts or theme)", error);
            }
            Theme::set_palette(Mode::Light, Some(drawcanvas_palette(Mode::Light)), cx);
            Theme::set_palette(Mode::Dark, Some(drawcanvas_palette(Mode::Dark)), cx);
            // App pages use the original fallback light palette; the canvas and
            // sidebar paint their own fixed dark tokens (see canvas_tokens()).
            Theme::set_mode_now(Mode::Light, cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(80.), px(80.)),
                    size: size(px(1440.), px(920.)),
                })),
                window_min_size: Some(size(px(1080.), px(720.))),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(SharedString::from("Draw Canvas")),
                    ..Default::default()
                }),
                ..Default::default()
            };

            if let Err(error) =
                cx.open_window(options, |window, cx| cx.new(|cx| Editor::new(window, cx)))
            {
                fail("window creation", error);
            }
            cx.activate(true);
            println!("[editor] window opened on the Home page");
        });
}

/// The one explicit navigation intent (§6.1). The old independent
/// `pending_page`/`pending_open_path`/`pending_new_after_close`/OS-close flags
/// are replaced by this single record: one intent id, one action, one phase
/// and at most one own candidate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NavAction {
    /// Non-destructive: commit text/viewport, confirm the current revision was
    /// saved, then show Home. The core session, scene, selection and tasks stay.
    Home,
    New,
    Open,
    OsClose,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NavPhase {
    /// An open-file dialog owned by this intent is showing.
    PickingFile,
    /// A candidate document is being prepared in the worker.
    Preparing,
    /// Home: waiting for current edits/save to settle without closing.
    WaitingClean,
    /// The current session is being closed through the save/close gate.
    WaitingClose,
    /// The prepared candidate is being adopted.
    Adopting,
}

#[derive(Debug, Clone)]
struct NavIntent {
    id: u64,
    action: NavAction,
    phase: NavPhase,
    source_path: Option<PathBuf>,
    candidate_id: Option<String>,
    source_document_id: Option<String>,
    source_epoch: u64,
    /// Request id of the in-flight prepare/adopt owned by this intent; a late
    /// failure for another request must not cancel a newer intent (§7.3).
    prepare_request: Option<u64>,
    adopt_request: Option<u64>,
}

/// One visible, still-unresolved problem. The level is explicit instead of
/// being inferred from substrings of the status text (§6.3).
#[derive(Debug, Clone)]
struct Problem {
    text: SharedString,
    /// Show the topbar/banner "重试保存" entry for a failed/Unknown save.
    retry_save: bool,
}

/// Canvas tool; matches the original select/hand toolbar entries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CanvasTool {
    Select,
    Hand,
}

/// One shared activation callback for a focusable icon button.
type Activate = std::rc::Rc<dyn Fn(&mut Editor, &mut Context<Editor>)>;

/// §10: the whole node tree is one world transform in the original React
/// (`scale(viewport.zoom)` on `.canvas-world`). GPUI has no CSS-style subtree
/// transform here, so every node-internal metric is scaled explicitly from
/// this one place. Screen-space overlays (toolbar, pickers, minimap) keep their
/// own coordinates and never consume this type.
#[derive(Clone, Copy, Debug, PartialEq)]
struct NodeMetrics {
    scale: f32,
}

impl NodeMetrics {
    const SEMANTIC_ZOOM: f32 = 0.75;

    fn from_zoom(zoom: f32) -> Self {
        // §11: keep the document's legal zoom unchanged. No private 0.1–4.0
        // clamp and no renormalization; offsets/zero keep their sign and value.
        Self { scale: zoom }
    }

    fn px(self, value: f32) -> Pixels {
        px(value * self.scale)
    }

    /// Original semantic-zoom CSS threshold: below 0.75 the same world transform
    /// applies, and only the documented chrome is hidden.
    fn semantic(self) -> bool {
        self.scale < Self::SEMANTIC_ZOOM
    }

    fn icon_size(self) -> IconSize {
        if self.semantic() {
            IconSize::Xs
        } else {
            IconSize::Sm
        }
    }
}

/// §10: the generator's visible model must come from the confirmed U13/default
/// route, never from the stored creation placeholder (`…模型未配置`). Explicit
/// user choices keep their own label and `（不可用）` honesty; an unconfirmed
/// config still says only “跟随默认”.
fn generation_model_label(
    node: &crate::editor::scene::SceneNode,
    config: Option<&ModelConfigView>,
) -> String {
    if let Some(key) = node.model_key.as_deref() {
        let Some(config) = config else {
            return format!("{key}（未在已确认配置）");
        };
        let Some(model) = config.models.iter().find(|model| model.model_key == key) else {
            return format!("{key}（未在已确认配置）");
        };
        return match model_block_reason(config, model) {
            None => model.display_name.clone(),
            Some(reason) => format!("{}（{reason}）", model.display_name),
        };
    }
    let Some(config) = config else {
        return String::from("跟随默认");
    };
    // Only a single confirmed default candidate may be named without pretending
    // it is the winner. With several ordered candidates the core decides; the
    // label stays the original "跟随默认".
    if config.routes.image.len() != 1 {
        return String::from("跟随默认");
    }
    let Some(key) = config.routes.image.first() else {
        return String::from("跟随默认");
    };
    let Some(model) = config.models.iter().find(|model| &model.model_key == key) else {
        return String::from("跟随默认");
    };
    match model_block_reason(config, model) {
        None => format!("跟随默认 · {}", model.display_name),
        Some(reason) => format!("跟随默认 · {}（{reason}）", model.display_name),
    }
}

/// §12: fallback text only when the explicit key is not already a picker option.
/// A disabled model/provider must not be reported as "未在配置".
fn explicit_picker_fallback_label(key: &str, config: Option<&ModelConfigView>) -> String {
    let Some(config) = config else {
        return format!("{key}（未在已确认配置）");
    };
    let Some(model) = config.models.iter().find(|model| model.model_key == key) else {
        return format!("{key}（未在已确认配置）");
    };
    let name = model.display_name.clone();
    match model_block_reason(config, model) {
        None => format!("{name}（不可选）"),
        Some(reason) => format!("{name}（{reason}）"),
    }
}

/// One entry of the main version's add-node menu (icon + title + description).
#[derive(Clone, Copy)]
struct NodeTypeEntry {
    key: &'static str,
    label: &'static str,
    description: &'static str,
    icon: IconName,
    /// Exact Lucide glyph from the locked React dependency when the pinned Ely
    /// enum has no same-name variant (Clapperboard, Images).
    app_icon: Option<&'static str>,
}

impl NodeTypeEntry {
    fn graphic(&self) -> Icon {
        match self.app_icon {
            Some(path) => Icon::from_path(path),
            None => Icon::new(self.icon),
        }
    }
}

const NODE_TYPE_MENU: [NodeTypeEntry; 13] = [
    NodeTypeEntry {
        key: "prompt",
        label: "提示词",
        description: "编写图像生成提示词",
        icon: IconName::Type,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "storyboard",
        label: "分镜提示词",
        description: "根据主题生成独立分镜节点",
        icon: IconName::LayoutGrid,
        app_icon: Some("app-icons/clapperboard.svg"),
    },
    NodeTypeEntry {
        key: "shot-list",
        label: "分镜节点",
        description: "新增、编辑和删除各项分镜提示词",
        icon: IconName::LayoutGrid,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "generator",
        label: "图像生成",
        description: "调用图像模型生成内容",
        icon: IconName::WandSparkles,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "compositor",
        label: "图片合成",
        description: "使用多张参考图合成图片",
        icon: IconName::Image,
        app_icon: Some("app-icons/images.svg"),
    },
    NodeTypeEntry {
        key: "image",
        label: "图片",
        description: "添加或预览图片素材",
        icon: IconName::Image,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "layer-split",
        label: "图层拆分",
        description: "识别并裁切图片中的独立图层",
        icon: IconName::Layers,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "reference-folder",
        label: "参考图文件夹",
        description: "批量管理并整体连接参考图",
        icon: IconName::FolderOpen,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "chat",
        label: "AI 对话",
        description: "与模型讨论创意方向",
        icon: IconName::MessageSquare,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "note",
        label: "便签",
        description: "记录灵感与待办事项",
        icon: IconName::StickyNote,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "video",
        label: "视频",
        description: "添加视频生成节点",
        icon: IconName::Video,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "video-reference",
        label: "视频素材",
        description: "导入视频并反推提示词",
        icon: IconName::Video,
        app_icon: None,
    },
    NodeTypeEntry {
        key: "audio",
        label: "语音",
        description: "将文本合成为本地语音",
        icon: IconName::AudioLines,
        app_icon: None,
    },
];

/// Geometry snapshot handed to the paint closure (no document access in paint).
struct PaintState {
    connections: Vec<(Point, Point)>,
    selected_connection: Option<(Point, Point)>,
    previews: Vec<Rect>,
    connect_line: Option<(Point, Point)>,
}

struct Editor {
    /// Root `FocusScope` handle: the editor wraps its whole tree in it so Tab
    /// and focus hand-off work like the Ely prototype. The `TextInput`
    /// entities keep their own handles and subscriptions.
    focus: FocusHandle,
    scene: Scene,
    canvas: CanvasView,
    backend: Box<dyn EditorBackend>,
    canvas_bounds: Bounds<Pixels>,
    pointer: Point,
    status: SharedString,
    needs_save: bool,
    save_warning: bool,
    revision: Option<u64>,
    history_depths: (u8, u8),
    graph_action_intent: Option<GraphAction>,
    graph_action_request: Option<u64>,
    clipboard_marker: Option<String>,
    clipboard_target: Point,
    scheduler: SaveScheduler,
    /// Document id/name of the last successful create/import, used by the
    /// authoritative Home card after the canvas page is left.
    last_document_id: Option<String>,
    last_document_name: String,
    /// True between a successful open/create/import and a successful close.
    session_open: bool,
    document_name: String,
    /// Session generation, save identity, viewport generations and the close
    /// phase: every "is this result still ours / may this close" decision.
    flow: EditorFlow,
    /// Selected connection id; delete removes the edge, not its nodes.
    selected_connection: Option<String>,
    /// First click arms "放弃并关闭"; the second click discards.
    discard_armed: bool,
    /// Bumped on every opened/closed document; stale dialog callbacks compare it.
    document_epoch: u64,
    /// Kept so a confirmed core close can remove the OS window.
    window_handle: AnyWindowHandle,
    /// A text commit is pending; save/close wait for its result.
    save_after_text: bool,
    /// Managed images read through the core, by file name.
    images: BTreeMap<String, Arc<Image>>,
    /// File names with a read in flight or already failed.
    image_requests: BTreeSet<String>,
    image_errors: BTreeMap<String, String>,
    /// Prompt/note text editor bound to one node.
    text_editor: Option<TextEditor>,
    /// M2 minimal model configuration panel (U13/U14 + read-only catalog).
    /// Once created it is only hidden, so drafts/forms/warnings survive.
    model_panel: Option<ModelPanel>,
    /// The panel exists but is not rendered; its state is kept.
    model_panel_hidden: bool,
    /// Config requests are app-scoped, not document-scoped (M2-C).
    config_scope: ConfigScope,
    provider_form: Option<ProviderFormInputs>,
    model_form: Option<ModelFormInputs>,
    /// Monotonic origin for the scheduler's millisecond clock.
    origin: Instant,
    dialog_open: bool,
    export_waiting: bool,
    export_request: Option<u64>,
    export_directory: PathBuf,
    export_feedback: Option<FileFeedback>,
    /// The app shell route; the initial page is Home like the React app.
    page: AppPage,
    recent_projects: RecentProjects,
    /// The single explicit navigation intent (§6.1).
    nav: Option<NavIntent>,
    next_nav_id: u64,
    /// A candidate that outlived its cancelled intent; it must still be
    /// released when its late `CandidatePrepared` arrives.
    orphan_candidates: BTreeSet<u64>,
    /// A release that failed and therefore still owns candidate cleanup.
    candidate_cleanup: Option<(u64, String)>,
    /// Last authoritative task table of the current document. `None` means it
    /// was not read yet; a refresh error keeps the old rows and marks them stale.
    tasks: Option<Vec<TaskView>>,
    task_operation_error: Option<TaskFailureView>,
    task_tasks_error: Option<TaskFailureView>,
    task_document_error: Option<TaskFailureView>,
    task_driver: TaskDriver,
    /// B1a-II: confirmed configuration/catalog for the generator node.
    generation_config: GenerationConfigState,
    /// The one active generate orchestration, if any.
    generation_intent: Option<GenerationIntent>,
    next_generation_id: u64,
    /// Floating choice list for the generator node's model/size/count fields.
    generation_picker: Option<GenerationPicker>,
    /// Explicit unresolved problem shown in the canvas banner.
    problem: Option<Problem>,
    /// Canvas tool (select/hand) restored from the original toolbar.
    tool: CanvasTool,
    add_menu_open: bool,
    /// Right-click add menu position in canvas space.
    context_menu: Option<Point>,
    context_selection: bool,
    /// Last measured window content width, used for the original responsive
    /// sidebar/page padding breakpoints (≤1240: 222/13/28, else 248/16/42).
    shell_width: f32,
    _dialog_task: Option<Task<()>>,
    _poll_task: Task<()>,
    _init_task: Option<Task<()>>,
}

/// Text inputs of the provider form (GPUI entities live in the view).
struct ProviderFormInputs {
    provider_id: Entity<TextInput>,
    display_name: Entity<TextInput>,
    base_url: Entity<TextInput>,
}

/// Text inputs of the model form.
struct ModelFormInputs {
    remote_model_id: Entity<TextInput>,
    display_name: Entity<TextInput>,
}

/// Inline text editing state for one prompt/note node.
struct TextEditor {
    node: String,
    input: Entity<TextInput>,
    commit: TextCommit,
    /// Filters entity notifications (preedit changes) to real text activity.
    activity: TextActivity,
    _subscription: Subscription,
    _activity: Subscription,
}

struct FileFeedback {
    message: SharedString,
    retry: bool,
    expires_at: Option<u64>,
}

/// Minimum spacing between task advances, measured on the editor's monotonic
/// clock. The UI never sleeps; it only declines to submit earlier.
const TASK_ADVANCE_MIN_MS: u64 = 250;

/// §4: the single in-flight advance slot. The slot is taken only by a request
/// the backend actually accepted and is released only by that request's reply.
#[derive(Default)]
struct TaskDriver {
    in_flight: Option<(u64, String, u64)>,
    last_request_ms: u64,
}

/// B1a-II: confirmed U13/U15 snapshots used by the generator node controls.
/// These are read-only: generation never writes model configuration. The
/// request slots are app-scoped and deliberately not counted in the document
/// flow (they target the core root, not one document revision).
#[derive(Default)]
struct GenerationConfigState {
    config: Option<ModelConfigView>,
    catalog: Option<CatalogSnapshotView>,
    config_request: Option<u64>,
    catalog_request: Option<u64>,
    config_failed: bool,
    catalog_failed: bool,
}

impl GenerationConfigState {
    fn owns(&self, request_id: u64) -> bool {
        self.config_request == Some(request_id) || self.catalog_request == Some(request_id)
    }

    /// B1a-II return-fix (1): only a confirmed, settled snapshot authorizes a
    /// generation. A pending re-read or a failed refresh keeps the old values
    /// visible for the picker but must never freeze them into a new batch.
    fn authorized(&self) -> bool {
        self.config.is_some()
            && self.catalog.is_some()
            && !self.config_failed
            && !self.catalog_failed
            && self.config_request.is_none()
            && self.catalog_request.is_none()
    }

    fn accept_config(&mut self, request_id: u64, config: ModelConfigView) -> bool {
        if self.config_request != Some(request_id) {
            return false;
        }
        self.config_request = None;
        self.config_failed = false;
        self.config = Some(config);
        true
    }

    fn accept_catalog(&mut self, request_id: u64, catalog: CatalogSnapshotView) -> bool {
        if self.catalog_request != Some(request_id) {
            return false;
        }
        self.catalog_request = None;
        self.catalog_failed = false;
        self.catalog = Some(catalog);
        true
    }

    fn note_failed(&mut self, request_id: u64) -> bool {
        if self.config_request == Some(request_id) {
            self.config_request = None;
            self.config_failed = true;
            return true;
        }
        if self.catalog_request == Some(request_id) {
            self.catalog_request = None;
            self.catalog_failed = true;
            return true;
        }
        false
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// B1a-II generation orchestration phases. Exactly one intent exists at a
/// time; the gate is taken on the first user action, not on the first reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenerationPhase {
    WaitingText,
    WaitingConfig,
    Refreshing,
    Creating,
    Submitting,
}

struct GenerationIntent {
    id: u64,
    document_id: String,
    epoch: u64,
    source: String,
    phase: GenerationPhase,
    /// Frozen after the confirmed text and config are available; later edits
    /// never mutate these rows.
    request: Option<GenerationRequest>,
    rows: Vec<GenerationRow>,
    ready: Vec<GenerationReadyRow>,
    next_ready: usize,
    refresh_request: Option<u64>,
    batch_request: Option<u64>,
    /// (request_id, ready index, node id) of the one U9 in flight.
    submit_request: Option<(u64, usize, String)>,
}

impl GenerationIntent {
    /// B1a-II return-fix (2): a `Failed` for the refresh, batch or U9 this
    /// intent submitted must end the intent's wait. Otherwise `Creating` keeps
    /// returning because `batch_request` is still `Some`, and a fresh click is
    /// refused by the gate forever.
    fn owns_failure(&self, request_id: u64) -> bool {
        self.batch_request == Some(request_id)
            || self.refresh_request == Some(request_id)
            || self
                .submit_request
                .as_ref()
                .is_some_and(|(id, _, _)| *id == request_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenerationPickerField {
    Model,
    Size,
    Count,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GenerationSetting {
    Model(Option<String>),
    Size(String),
    Count(u8),
}

#[derive(Debug, Clone)]
struct GenerationPickerOption {
    label: String,
    setting: GenerationSetting,
}

#[derive(Debug, Clone)]
struct GenerationPicker {
    node: String,
    field: GenerationPickerField,
    options: Vec<GenerationPickerOption>,
    left: f32,
    top: f32,
}

impl Editor {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let viewport = Viewport::new(Point::new(80.0, 70.0), 1.0);
        let mut scheduler = SaveScheduler::new();
        scheduler.attach_dirty(0, false);
        let backend: Box<dyn EditorBackend> = Box::new(UnavailableBackend);
        let status = SharedString::from("核心初始化中：数据根与模型目录在后台加载…");
        let init = CoreBackend::initialize(cx, BackendMode::Mock);
        let init_task = cx.spawn(async move |this, cx| {
            let result = init.await;
            let _ = this.update(cx, |editor, cx| editor.install_core(cx, result));
        });

        // Drain worker results and run the save timeline on the UI thread.
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                if this.update(cx, |editor, cx| editor.on_tick(cx)).is_err() {
                    break;
                }
            }
        });

        let window_handle = window.window_handle();
        let close_weak = cx.entity().downgrade();
        guard_close(window, cx, {
            move |_, cx| {
                let Some(editor) = close_weak.upgrade() else {
                    return true;
                };
                let mut allow = true;
                editor.update(cx, |editor, cx| {
                    allow = editor.on_os_close_request(cx);
                });
                allow
            }
        });

        Self {
            focus,
            scene: Scene::empty(viewport),
            canvas: CanvasView::new(viewport),
            backend,
            canvas_bounds: Bounds::default(),
            pointer: Point::ZERO,
            status,
            needs_save: false,
            save_warning: false,
            revision: None,
            history_depths: (0, 0),
            graph_action_intent: None,
            graph_action_request: None,
            clipboard_marker: None,
            clipboard_target: Point::new(300.0, 240.0),
            scheduler,
            last_document_id: None,
            last_document_name: String::new(),
            session_open: false,
            document_name: String::new(),
            flow: EditorFlow::default(),
            selected_connection: None,
            discard_armed: false,
            document_epoch: 0,
            window_handle,
            save_after_text: false,
            images: BTreeMap::new(),
            image_requests: BTreeSet::new(),
            image_errors: BTreeMap::new(),
            text_editor: None,
            model_panel: None,
            model_panel_hidden: false,
            config_scope: ConfigScope::default(),
            provider_form: None,
            model_form: None,
            origin: Instant::now(),
            dialog_open: false,
            export_waiting: false,
            export_request: None,
            export_directory: std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/")),
            export_feedback: None,
            page: AppPage::Home,
            recent_projects: RecentProjects::default(),
            nav: None,
            next_nav_id: 0,
            orphan_candidates: BTreeSet::new(),
            candidate_cleanup: None,
            tasks: None,
            task_operation_error: None,
            task_tasks_error: None,
            task_document_error: None,
            task_driver: TaskDriver::default(),
            generation_config: GenerationConfigState::default(),
            generation_intent: None,
            next_generation_id: 0,
            generation_picker: None,
            problem: None,
            tool: CanvasTool::Select,
            add_menu_open: false,
            context_menu: None,
            context_selection: false,
            shell_width: 1440.0,
            _dialog_task: None,
            _poll_task: poll,
            _init_task: Some(init_task),
        }
    }

    fn install_core(&mut self, cx: &mut Context<Self>, result: Result<InitializedCore, String>) {
        // Requests accepted for the previous backend can never answer for this
        // root; clear their slots and let the panel re-read explicitly.
        self.config_scope.new_root();
        self.generation_config.reset();
        self.generation_intent = None;
        self.generation_picker = None;
        self.recent_projects = RecentProjects::default();
        self.export_waiting = false;
        self.export_request = None;
        if let Some(panel) = &mut self.model_panel {
            panel.config_request = None;
            panel.catalog_request = None;
            panel.loading_config = false;
            panel.loading_catalog = false;
            panel.status = String::from("核心已重新接入：请点“重新读取”刷新模型配置");
        }
        match result {
            Ok(core) => {
                self.backend = Box::new(core.into_backend(cx));
                self.status =
                    SharedString::from("已连接核心（mock 隔离数据根）。新建或导入画布开始编辑。");
            }
            Err(error) => {
                self.backend = Box::new(UnavailableBackend);
                self.status = SharedString::from(format!(
                    "核心未就绪：{error}。编辑动作会明确报告“未执行”，不显示假成功。"
                ));
            }
        }
        if self.session_open {
            self.request_generation_config(true);
        }
        self.request_recent_projects();
        cx.notify();
    }

    fn request_recent_projects(&mut self) {
        if self.recent_projects.request.is_some() {
            return;
        }
        match self.backend.submit(EditorCommand::ListDocuments) {
            Ok(request) => self.recent_projects.request = Some(request),
            Err(BackendError::NotConnected) => {
                self.recent_projects.error = Some(String::from("最近项目尚未就绪，请稍后重试"))
            }
            Err(BackendError::Rejected { message, .. }) => {
                self.recent_projects.error = Some(message)
            }
        }
    }

    fn show_project_feedback(&mut self, message: impl Into<SharedString>) {
        self.export_feedback = Some(FileFeedback {
            message: message.into(),
            retry: false,
            expires_at: Some(self.now_ms().saturating_add(2400)),
        });
    }

    fn record_recent_access(&mut self, document_id: String, opened: bool) {
        if self
            .recent_projects
            .access_requests
            .values()
            .any(|pending| pending.document_id == document_id && pending.opened == opened)
        {
            return;
        }
        match self.backend.submit(EditorCommand::RecordDocumentAccess {
            document_id: document_id.clone(),
            opened,
        }) {
            Ok(request) => {
                self.recent_projects.access_requests.insert(
                    request,
                    PendingAccess {
                        document_id,
                        opened,
                    },
                );
            }
            Err(_) => {
                self.recent_projects.access_failures.insert(
                    document_id,
                    AccessFailure {
                        opened,
                        message: String::from("最近访问记录未提交，可在文件页重试（画布不受影响）"),
                    },
                );
            }
        }
    }

    fn request_delete_project(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.recent_projects.menu = None;
        if self
            .recent_projects
            .delete_unconfirmed
            .as_ref()
            .is_some_and(|project| project.document_id != id)
        {
            self.recent_projects.delete_error =
                Some(String::from("请先确认上一次删除状态，再删除其他项目"));
            cx.notify();
            return;
        }
        if self.page != AppPage::Home
            || self.dialog_open
            || self.nav.is_some()
            || self.recent_projects.delete_request.is_some()
            || self.export_waiting
            || self.export_request.is_some()
        {
            self.show_project_feedback("请先完成当前文件操作，再删除项目");
            cx.notify();
            return;
        }
        let Some(project) = self
            .recent_projects
            .listing
            .as_ref()
            .and_then(|listing| {
                listing
                    .projects
                    .iter()
                    .find(|project| project.document_id == id)
            })
            .cloned()
        else {
            self.recent_projects.delete_error =
                Some(String::from("项目列表已变化，请重新读取后确认"));
            cx.notify();
            return;
        };
        let current = self.flow.document_id() == Some(id);
        if current
            && (self.needs_save
                || self.save_warning
                || self.flow.in_flight_current() > 0
                || self.flow.viewport().dirty()
                || self.text_protection(cx).0
                || self.text_pending()
                || self.scheduler.is_saving()
                || self.flow.pending_save().is_some())
        {
            self.recent_projects.delete_error = Some(String::from(
                "当前画布有未保存或未确认内容，请先返回画布保存后再删除",
            ));
            cx.notify();
            return;
        }
        let epoch = self.document_epoch;
        let revision = current.then_some(self.revision).flatten();
        let message = format!("确定删除“{}”吗？", project.name);
        let receiver = window.prompt(
            gpui::PromptLevel::Warning,
            &message,
            Some(if project.external_file {
                "Draw Canvas 数据目录中的项目文件会被删除；外部项目文件只会从最近列表移除。"
            } else {
                "自动保存的画布数据会被删除，此操作不可撤销。"
            }),
            &[
                gpui::PromptButton::cancel("取消"),
                gpui::PromptButton::ok("删除项目"),
            ],
            cx,
        );
        self.dialog_open = true;
        self._dialog_task = Some(cx.spawn(async move |this, cx| {
            let answer = receiver.await;
            let _ = this.update(cx, |editor, cx| {
                editor.dialog_open = false;
                if answer != Ok(1) {
                    editor.show_project_feedback("已取消删除项目");
                    cx.notify();
                    return;
                }
                if editor.document_epoch != epoch
                    || editor.page != AppPage::Home
                    || (current
                        && (editor.flow.document_id() != Some(project.document_id.as_str())
                            || editor.revision != revision
                            || editor.needs_save
                            || editor.save_warning
                            || editor.flow.in_flight_current() > 0
                            || editor.text_protection(cx).0
                            || editor.text_pending()
                            || editor.flow.viewport().dirty()))
                {
                    editor.recent_projects.delete_error =
                        Some(String::from("画布状态已变化，项目未删除，请重新确认"));
                    cx.notify();
                    return;
                }
                editor.submit_project_deletion(project, revision, false);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn submit_project_deletion(
        &mut self,
        project: RecentProjectView,
        expected_revision: Option<u64>,
        confirm_absence: bool,
    ) {
        if self.recent_projects.delete_request.is_some() {
            return;
        }
        match self.backend.submit(EditorCommand::DeleteDocument {
            document_id: project.document_id.clone(),
            file_sha256: project.file_sha256.clone(),
            external_sha256: project.external_sha256.clone(),
            expected_revision,
            confirm_absence,
        }) {
            Ok(request_id) => {
                self.recent_projects.delete_request = Some(PendingDeletion {
                    request_id,
                    project,
                    source_epoch: self.flow.session_epoch(),
                });
                self.recent_projects.delete_error = None;
            }
            Err(_) => {
                self.recent_projects.delete_error =
                    Some(String::from("删除未执行：核心尚未就绪，请重试"))
            }
        }
    }

    fn request_open_recent(&mut self, document_id: String, cx: &mut Context<Self>) {
        self.recent_projects.menu = None;
        if self
            .recent_projects
            .delete_unconfirmed
            .as_ref()
            .is_some_and(|project| project.document_id == document_id)
        {
            self.show_project_feedback("请先确认上一次删除状态，再打开这个项目");
            cx.notify();
            return;
        }
        if self.dialog_open || self.recent_projects.delete_request.is_some() {
            self.show_project_feedback("请先完成或取消当前文件操作");
            cx.notify();
            return;
        }
        if self.session_open && self.last_document_id.as_ref() == Some(&document_id) {
            self.open_home_recent(cx);
            return;
        }
        if self.refuse_hidden_model_input(cx, "打开最近项目")
            || self.dialog_open
            || !self.begin_nav(NavAction::Open)
        {
            cx.notify();
            return;
        }
        if let Some(nav) = &mut self.nav {
            nav.phase = NavPhase::Preparing;
        }
        self.status = SharedString::from("正在打开最近项目…");
        match self.backend.submit(EditorCommand::PrepareDocument {
            intent_id: self.nav_id().unwrap_or_default(),
            source: super::commands::PrepareSource::Managed { document_id },
        }) {
            Ok(request) => {
                self.flow.note_submitted(request);
                if let Some(nav) = &mut self.nav {
                    nav.prepare_request = Some(request);
                }
            }
            Err(error) => {
                self.cancel_nav("打开最近项目未执行：当前画布保留");
                self.problem = Some(Problem {
                    text: SharedString::from(format!("无法打开最近项目：{error:?}")),
                    retry_save: false,
                });
            }
        }
        cx.notify();
    }

    /// OS red button / window controls: run the same close path, keep the
    /// window until the core confirms `closed`. The OS intent participates in
    /// the single-intent rule instead of a separate flag.
    fn on_os_close_request(&mut self, cx: &mut Context<Self>) -> bool {
        if self.graph_action_intent.is_some() || self.graph_action_request.is_some() {
            self.show_project_feedback("正在处理画布操作，完成后再关闭窗口");
            cx.notify();
            return false;
        }
        if self.dialog_open || self.recent_projects.delete_request.is_some() {
            self.show_project_feedback("请先完成或取消当前文件操作，再关闭窗口");
            cx.notify();
            return false;
        }
        // Model configuration is app state: it must keep the window even when no
        // canvas document is open. Show the panel so the user can resolve it.
        if let Some(reason) = self.model_close_blocker(cx) {
            self.refuse_close_for_models(reason);
            cx.notify();
            return false;
        }
        if !self.session_open {
            // The window (and therefore the backend root owning any candidate
            // session) is going away: this is the only teardown that may end a
            // pending release obligation without a matching `CandidateReleased`.
            self.clear_nav_silently();
            self.end_cleanup_with_teardown();
            return true;
        }
        match self.nav.as_ref().map(|nav| nav.action) {
            Some(NavAction::OsClose) => {
                if self.frozen_for_close() {
                    self.status =
                        SharedString::from("正在关闭：等待核心确认（重复关闭不会重复提交）");
                } else {
                    self.request_close(cx);
                }
                return false;
            }
            Some(_) => {
                if self.frozen_for_close() {
                    self.status = SharedString::from(
                        "已有导航正在等待核心确认：本次关闭未开始（等待它完成）",
                    );
                    return false;
                }
                // OS close wins: cancel the other intent (releasing its own
                // candidate), then start the one OS-close intent.
                self.cancel_nav("系统关闭优先：原导航已取消（其候选将释放）");
            }
            None => {}
        }
        if !self.begin_nav(NavAction::OsClose) {
            return false;
        }
        self.request_close(cx);
        false
    }

    /// The current intent id, if any.
    fn nav_id(&self) -> Option<u64> {
        self.nav.as_ref().map(|nav| nav.id)
    }

    /// Refuses any action that would hide a model input while an IME
    /// composition is live; preedit must never be dropped by a page/canvas
    /// switch. Returns true when the caller must stop.
    fn refuse_hidden_model_input(&mut self, cx: &App, action: &str) -> bool {
        if self.model_panel_composing(cx) {
            self.status = SharedString::from(format!(
                "模型输入仍在组合中：{action}未执行（面板、草稿与预编辑文本保留）"
            ));
            return true;
        }
        false
    }

    /// Starts the one explicit intent. A second, different intent while one is
    /// active is refused instead of silently replacing the first (§6.1).
    fn begin_nav(&mut self, action: NavAction) -> bool {
        if self.graph_action_intent.is_some() || self.graph_action_request.is_some() {
            self.show_project_feedback("正在处理画布操作，完成后再切换画布");
            return false;
        }
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：新的导航未开始");
            return false;
        }
        if self.export_waiting || self.dialog_open || self.recent_projects.delete_request.is_some()
        {
            self.status = SharedString::from("文件操作正在进行：完成或取消后再切换画布");
            return false;
        }
        if let Some(existing) = &self.nav {
            let _ = existing;
            self.status =
                SharedString::from("已有导航正在进行：本次操作未开始（先完成或取消当前导航）");
            return false;
        }
        // §10.2: an unresolved candidate release already owns a live candidate
        // session. Refuse new/open at the UI admission layer instead of relying
        // on the worker to reject each prepare; Home stays non-destructive and a
        // matching `CandidateReleased` lifts this gate. Only a concrete cleanup
        // obligation blocks — an orphaned in-flight prepare is released when it
        // arrives and must not become a dead end.
        if matches!(action, NavAction::New | NavAction::Open) && self.candidate_cleanup.is_some() {
            self.status = SharedString::from(
                "候选画布尚未释放：新建/打开未开始（先在提示条“重试释放候选”，匹配释放完成后再操作；当前画布保留）",
            );
            return false;
        }
        if action != NavAction::Home {
            self.stop_generation_for_navigation();
        }
        self.next_nav_id = self.next_nav_id.saturating_add(1);
        let phase = match action {
            NavAction::Home => NavPhase::WaitingClean,
            NavAction::New => NavPhase::Preparing,
            NavAction::Open => NavPhase::PickingFile,
            NavAction::OsClose => NavPhase::WaitingClose,
        };
        self.nav = Some(NavIntent {
            id: self.next_nav_id,
            action,
            phase,
            source_path: None,
            candidate_id: None,
            source_document_id: self.flow.document_id().map(str::to_owned),
            source_epoch: self.document_epoch,
            prepare_request: None,
            adopt_request: None,
        });
        true
    }

    /// Drops the intent without touching any candidate. A normal open, close or
    /// cancelled navigation never ends a pending release obligation (§10.2):
    /// only a matching `CandidateReleased`, or the teardown below, may.
    fn clear_nav_silently(&mut self) {
        self.nav = None;
    }

    /// Ends the candidate-cleanup obligation only when the backend root that
    /// owns the candidate session is being destroyed with the window. A normal
    /// `Opened`/`Closed` is not a release confirmation and must not call this.
    fn end_cleanup_with_teardown(&mut self) {
        self.candidate_cleanup = None;
    }

    /// Cancels the current intent. A prepared candidate is released; a still
    /// preparing candidate is remembered so its late `CandidatePrepared` is
    /// released instead of displayed (§6.2).
    fn cancel_nav(&mut self, reason: &str) {
        if self.frozen_for_close() {
            self.status = SharedString::from(
                "关闭已进入最终阶段：取消未执行（等待核心确认；候选不会被丢弃）",
            );
            return;
        }
        let Some(nav) = self.nav.take() else {
            return;
        };
        if let Some(candidate_id) = nav.candidate_id {
            self.release_candidate(nav.id, candidate_id);
        } else if nav.phase == NavPhase::Preparing {
            self.orphan_candidates.insert(nav.id);
        }
        self.status = SharedString::from(reason.to_owned());
    }

    /// Submits one release for a candidate we own, remembering the cleanup
    /// obligation if the request cannot be handed to the worker. Returns whether
    /// the worker actually accepted the request (the banner text needs it).
    fn release_candidate(&mut self, intent_id: u64, candidate_id: String) -> bool {
        match self.backend.submit(EditorCommand::ReleaseCandidate {
            intent_id,
            candidate_id: candidate_id.clone(),
        }) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                self.candidate_cleanup = Some((intent_id, candidate_id));
                true
            }
            Err(_) => {
                self.candidate_cleanup = Some((intent_id, candidate_id));
                self.problem = Some(Problem {
                    text: SharedString::from(
                        "候选画布尚未释放：清理请求未提交（可重试释放，期间不再准备新候选）",
                    ),
                    retry_save: false,
                });
                false
            }
        }
    }

    /// The one release-retry action both the canvas notice bar and the
    /// Home/other-page banner run. It submits a new request through the same
    /// path as the cancel path; a rejected submit keeps the obligation and the
    /// honest problem text. Nothing is cleared here optimistically.
    fn request_candidate_release_retry(&mut self, cx: &mut Context<Self>) {
        let Some((intent_id, candidate_id)) = self.candidate_cleanup.clone() else {
            self.status = SharedString::from("没有待释放的候选画布：无需重试");
            return;
        };
        let accepted = self.release_candidate(intent_id, candidate_id);
        // Only a request the worker accepted may be reported as submitted; a
        // rejection keeps the problem/cleanup and says so honestly.
        self.status = SharedString::from(if accepted {
            "已提交释放候选：等待核心确认（确认前新建/打开保持暂停）"
        } else {
            "释放候选未提交：保留清理责任与提示，可再次重试"
        });
        cx.notify();
    }

    /// The Home/non-canvas banner renders the release retry exactly when this
    /// is `Some`. Extracted so the private harness can assert the render
    /// branch instead of only calling the callback directly.
    fn page_banner_release_retry(&self) -> Option<(u64, String)> {
        if self.page == AppPage::Canvas {
            None
        } else {
            self.candidate_cleanup.clone()
        }
    }

    /// §3: one task-scoped command, with the worker capturing the document
    /// identity at acceptance. Only an actually accepted request gets counted.
    fn submit_task_command(&mut self, command: EditorCommand) -> Option<u64> {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：任务操作未执行");
            return None;
        }
        if !self.session_open || self.flow.document_id().is_none() {
            self.status = SharedString::from("还没有打开画布：任务操作未执行");
            return None;
        }
        match self.backend.submit(command) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                Some(request_id)
            }
            Err(BackendError::NotConnected) => {
                self.status = SharedString::from("任务操作未执行：后端未接入（可重试）");
                None
            }
            Err(BackendError::Rejected { code, message }) => {
                self.status =
                    SharedString::from(format!("任务操作未执行：{code} · {message}（可重试）"));
                None
            }
        }
    }

    /// §4: single in-flight advance, at least 250 ms apart, only while the
    /// authoritative table shows active or unconfirmed work. A rejection leaves
    /// the slot empty and is retried on a later tick; the UI never sleeps.
    fn request_advance_tasks(&mut self, cx: &mut Context<Self>) {
        if !self.session_open || self.frozen_for_close() {
            return;
        }
        if self.task_driver.in_flight.is_some() {
            return;
        }
        let Some(tasks) = self.tasks.as_ref() else {
            return;
        };
        let active = tasks.iter().any(|task| {
            matches!(task.state, TaskStateView::Queued | TaskStateView::Running)
                || task.repair_required
                || task.durability_warning
        });
        if !active {
            return;
        }
        let now = self.now_ms();
        if now.saturating_sub(self.task_driver.last_request_ms) < TASK_ADVANCE_MIN_MS {
            return;
        }
        self.task_driver.last_request_ms = now;
        let Some(document_id) = self.flow.document_id().map(str::to_owned) else {
            return;
        };
        match self.backend.submit(EditorCommand::AdvanceTasks) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                self.task_driver.in_flight = Some((request_id, document_id, self.document_epoch));
            }
            // The backend's own single-slot defense rejected it: no request id,
            // no flow count, no error loop.
            Err(BackendError::Rejected { code: "BUSY", .. }) => {}
            Err(BackendError::Rejected { code, message }) => {
                self.status =
                    SharedString::from(format!("任务推进未执行：{code} · {message}（稍后重试）"));
                cx.notify();
            }
            Err(BackendError::NotConnected) => {
                self.status = SharedString::from("任务推进未执行：后端未接入（稍后重试）");
                cx.notify();
            }
        }
    }

    /// §3: adopt one authoritative task refresh. The document snapshot follows
    /// the existing GraphApplied merge rules (no new viewport overriding a newer
    /// local touch, no entity rebuild), tasks keep the previous rows on a read
    /// failure, and the operation error stays separate from refresh errors.
    fn apply_task_update(
        &mut self,
        request_id: u64,
        update: TaskUpdateView,
        cx: &mut Context<Self>,
    ) {
        if self
            .task_driver
            .in_flight
            .as_ref()
            .is_some_and(|(id, _, _)| *id == request_id)
        {
            self.task_driver.in_flight = None;
        }
        let TaskUpdateView {
            document,
            tasks,
            operation_error,
            document_error,
            tasks_error,
        } = update;
        if let Some(document) = document {
            self.apply_session(&document);
            self.scene = Scene::from_document(&document);
            self.scene.viewport = self.canvas.viewport;
            self.canvas
                .selection
                .retain(|id| self.scene.node(id).is_some());
            self.flow
                .viewport_mut()
                .apply_graph(request_id, document.persisted_viewport);
            self.last_document_name.clone_from(&document.name);
        }
        let read_tasks = tasks.is_some();
        match tasks {
            Some(tasks) => {
                self.tasks = Some(tasks);
                self.task_tasks_error = None;
            }
            // Not read: keep the old projection, mark it stale via the error.
            None => self.task_tasks_error = tasks_error,
        }
        self.task_operation_error = operation_error;
        self.task_document_error = document_error;
        let count = self.tasks.as_ref().map_or(0, Vec::len);
        // §7.1: only a real task read may claim the table was refreshed. Every
        // failure stays visible in the status line; the existing save/candidate
        // problem is never overwritten to make this look clean.
        let mut parts: Vec<String> = Vec::new();
        if let Some(error) = &self.task_operation_error {
            parts.push(format!("任务操作失败：{} · {}", error.code, error.message));
        }
        if read_tasks {
            parts.push(format!("任务表已刷新 · {count} 条"));
        } else if let Some(error) = &self.task_tasks_error {
            parts.push(format!(
                "任务表未读到（保留上次任务表，可能过期）：{} · {}",
                error.code, error.message
            ));
        }
        if let Some(error) = &self.task_document_error {
            parts.push(format!(
                "文档快照未读到：{} · {}",
                error.code, error.message
            ));
        }
        self.status = SharedString::from(parts.join("；"));
        cx.notify();
    }

    /// A new edit/composition cancels a not-yet-finalizing navigation. The
    /// already accepted Finalizing phase is never cleared (§6.1).
    fn cancel_nav_for_edit(&mut self, what: &str) {
        let Some(nav) = self.nav.as_ref() else {
            return;
        };
        if self.frozen_for_close() || nav.phase == NavPhase::Adopting {
            return;
        }
        self.cancel_nav(&format!("导航已取消：{what}（窗口保留，画布未关闭）"));
    }

    /// Drives the Home intent without closing the session: commit the current
    /// text, merge the viewport and wait until the current revision is saved.
    /// A failed/Unknown save keeps the canvas with a real retry entry.
    fn drive_home_nav(&mut self, cx: &mut Context<Self>) {
        let Some(nav) = self.nav.as_ref() else {
            return;
        };
        if nav.action != NavAction::Home || nav.phase != NavPhase::WaitingClean {
            return;
        }
        if self.frozen_for_close() {
            return;
        }
        let (draft_dirty, composing) = self.text_protection(cx);
        if composing {
            self.cancel_nav("返回文件已取消：输入法开始新的组合（窗口保留）");
            return;
        }
        if draft_dirty || self.text_pending() {
            if self.text_pending() || self.commit_text(cx) {
                self.status = SharedString::from("返回文件：文本提交中，确认并保存后回到文件页");
            }
            return;
        }
        if self.flow.viewport().dirty() {
            let now = self.now_ms();
            self.flow.viewport_mut().note_checkpoint(now);
            if !self.flush_viewport() {
                self.status = SharedString::from("返回文件：视口提交失败，画布保留");
            } else {
                self.status = SharedString::from("返回文件：视口提交中，确认并保存后回到文件页");
            }
            return;
        }
        if self.flow.in_flight_current() > 0
            || self.scheduler.is_saving()
            || self.flow.pending_save().is_some()
        {
            self.status = SharedString::from("返回文件：等待当前修改保存完成…");
            return;
        }
        if self.needs_save || self.save_warning {
            if self.scheduler.save_failed() {
                self.problem = Some(Problem {
                    text: SharedString::from(
                        "返回文件前的保存失败：画布保留，请点“重试保存”后再返回",
                    ),
                    retry_save: true,
                });
                self.status =
                    SharedString::from("返回文件已等待：保存失败，画布保留（可重试保存）");
                return;
            }
            self.save_now();
            return;
        }
        self.nav = None;
        self.page = AppPage::Home;
        self.request_recent_projects();
        self.apply_page_theme(cx);
        self.focus_root(cx);
        self.status = SharedString::from("已返回文件（画布会话保留，可随时继续编辑）");
        cx.notify();
    }

    /// Drives intents whose documents are prepared or closed.
    fn drive_navigation(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.nav.as_ref().map(|nav| nav.action) else {
            return;
        };
        match action {
            NavAction::Home => self.drive_home_nav(cx),
            NavAction::New | NavAction::Open | NavAction::OsClose => self.drive_document_nav(cx),
        }
    }

    /// New/Open: after the candidate is ready, close the old session (or adopt
    /// directly when none is open) and then adopt. OS close is handled by the
    /// existing close gate.
    fn drive_document_nav(&mut self, cx: &mut Context<Self>) {
        let Some(nav) = self.nav.clone() else {
            return;
        };
        if nav.action == NavAction::OsClose {
            if !self.frozen_for_close() && !self.session_open {
                self.clear_nav_silently();
                self.end_cleanup_with_teardown();
                let handle = self.window_handle;
                let _ = cx.update_window(handle, |_, window, _| window.remove_window());
            }
            return;
        }
        if nav.phase == NavPhase::Adopting {
            return;
        }
        if nav.candidate_id.is_none() {
            return;
        }
        if self.session_open && nav.candidate_id.as_deref() == self.flow.document_id() {
            self.adopt_candidate(cx);
            return;
        }
        if self.session_open {
            if nav.phase != NavPhase::WaitingClose {
                if let Some(nav) = self.nav.as_mut() {
                    nav.phase = NavPhase::WaitingClose;
                }
                self.request_close(cx);
            }
            return;
        }
        self.adopt_candidate(cx);
    }

    /// Adopts the prepared candidate and shows the canvas. This is the only
    /// step that emits `Opened` for a candidate.
    fn adopt_candidate(&mut self, cx: &mut Context<Self>) {
        let Some(nav) = self.nav.as_mut() else {
            return;
        };
        let Some(candidate_id) = nav.candidate_id.clone() else {
            return;
        };
        nav.phase = NavPhase::Adopting;
        let intent_id = nav.id;
        match self.backend.submit(EditorCommand::AdoptCandidate {
            intent_id,
            candidate_id,
        }) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                self.flow.begin_opening(request_id);
                if let Some(nav) = self.nav.as_mut() {
                    nav.adopt_request = Some(request_id);
                }
                self.status = SharedString::from("正在采用画布候选：等待核心确认");
            }
            Err(BackendError::NotConnected) => {
                self.status = SharedString::from("后端未接入：采用画布候选未执行");
                self.cancel_nav("采用候选失败：画布保留原状");
            }
            Err(BackendError::Rejected { code, message }) => {
                self.status = SharedString::from(format!("采用画布候选失败：{code} · {message}"));
                self.cancel_nav("采用候选失败：画布保留原状");
            }
        }
        cx.notify();
    }

    /// Scheduler clock in milliseconds since the editor mounted.
    fn now_ms(&self) -> u64 {
        self.origin.elapsed().as_millis() as u64
    }

    fn local_at(&self, window_x: f32, window_y: f32) -> Point {
        Point::new(
            window_x - f32::from(self.canvas_bounds.origin.x),
            window_y - f32::from(self.canvas_bounds.origin.y),
        )
    }

    /// Once the core close is queued no mutable command may reach the worker.
    fn frozen_for_close(&self) -> bool {
        self.flow.frozen()
    }

    /// A read-only image fetch or the close itself stays legal while frozen.
    fn is_mutable_command(command: &EditorCommand) -> bool {
        !matches!(
            command,
            EditorCommand::ReadImage { .. }
                | EditorCommand::Close { .. }
                | EditorCommand::GetModelConfig
                | EditorCommand::GetModelCatalog
        )
    }

    /// Submits one command and returns its request id when accepted.
    fn submit(&mut self, command: EditorCommand) -> Option<u64> {
        if self.graph_action_request.is_some() && Self::is_mutable_command(&command) {
            self.show_project_feedback("正在处理画布操作，请等待完成");
            return None;
        }
        if !matches!(
            command,
            EditorCommand::MoveGraphHistory { .. }
                | EditorCommand::CopyNodes { .. }
                | EditorCommand::PasteNodes { .. }
                | EditorCommand::GroupImages { .. }
                | EditorCommand::EditFolderImage { .. }
                | EditorCommand::ImportFolderImages { .. }
                | EditorCommand::ImportImageNode { .. }
        ) && Self::is_mutable_command(&command)
        {
            self.graph_action_intent = None;
        }
        if self.frozen_for_close() && Self::is_mutable_command(&command) {
            self.status = SharedString::from(
                "关闭已进入最终阶段：本次操作未执行（窗口等待核心确认，编辑输入已冻结）",
            );
            return None;
        }
        let label = command.label();
        match self.backend.submit(command) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                self.status = SharedString::from(format!("已提交：{label}（等待核心确认）"));
                Some(request_id)
            }
            Err(BackendError::NotConnected) => {
                self.status =
                    SharedString::from(format!("后端未接入：{label}未执行（不显示假成功）"));
                None
            }
            Err(BackendError::Rejected { code, message }) => {
                self.status = SharedString::from(format!("{label}失败：{code} · {message}"));
                None
            }
        }
    }

    /// Submits a background request (image read) without changing the status
    /// line for every command; errors are reported by the caller.
    fn submit_quiet(&mut self, command: EditorCommand) -> bool {
        match self.backend.submit(command) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                true
            }
            Err(_) => false,
        }
    }

    /// Starts one save attempt and records its (request id, ticket, viewport
    /// generation) identity in the flow.
    fn save_now(&mut self) {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：保存未执行");
            return;
        }
        if !self.session_open {
            self.status = SharedString::from("还没有打开画布：保存未执行");
            return;
        }
        let now = self.now_ms();
        let Some(ticket) = self.scheduler.begin_save(now) else {
            self.status = SharedString::from("正在保存：忽略重复保存");
            return;
        };
        let (x, y, zoom) = self.viewport_target();
        let command = EditorCommand::Save { x, y, zoom };
        let label = command.label();
        match self.backend.submit(command) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                self.flow
                    .note_save_started(request_id, ticket, (x, y, zoom));
                // The save carries the current viewport: this attempt is the
                // checkpoint for the local edits it saw. Moving the age origin
                // bounds a continuous gesture to one checkpoint per max wait
                // instead of one save per wheel tick.
                self.flow.viewport_mut().note_checkpoint(now);
                self.status = SharedString::from(format!("已提交：{label}（等待核心确认）"));
            }
            Err(BackendError::NotConnected) => {
                self.scheduler.note_save_failed(ticket);
                self.status = SharedString::from("后端未接入：保存未执行（不显示假成功）");
            }
            Err(BackendError::Rejected { code, message }) => {
                self.scheduler.note_save_failed(ticket);
                self.status = SharedString::from(format!("保存失败：{code} · {message}"));
            }
        }
    }

    /// User pressed 保存: a composition must finish first; a pending text
    /// commit defers the save; otherwise commit the draft (no Blur assumed)
    /// and start one explicit save.
    fn request_save(&mut self, cx: &mut Context<Self>) {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：保存未执行");
            return;
        }
        let composing = self
            .text_editor
            .as_ref()
            .is_some_and(|editor| editor.input.read(cx).edits().1);
        if composing {
            self.status = SharedString::from("输入法组合中：先上屏再保存（不会把预编辑文本落盘）");
            return;
        }
        if self.text_pending() {
            self.save_after_text = true;
            self.status = SharedString::from("文本提交中：确认后立即保存");
            return;
        }
        if self.commit_text(cx) {
            self.save_after_text = true;
            self.status = SharedString::from("文本提交中：确认后立即保存");
            return;
        }
        self.scheduler.request_retry();
        self.save_now();
    }

    fn request_export(&mut self, cx: &mut Context<Self>) {
        if self.graph_action_intent.is_some() || self.graph_action_request.is_some() {
            self.show_project_feedback("正在处理画布操作，完成后再保存文件");
            cx.notify();
            return;
        }
        if !self.session_open || self.frozen_for_close() || self.nav.is_some() {
            self.status = SharedString::from("当前无法保存文件：请先打开画布并完成导航");
            return;
        }
        if self.dialog_open || self.export_waiting || self.export_request.is_some() {
            self.status = SharedString::from("保存文件正在进行，请等待完成或取消");
            return;
        }
        if self.text_protection(cx).1 {
            self.show_export_feedback("输入法组合中：先上屏再保存文件", false);
            cx.notify();
            return;
        }
        self.export_feedback = None;
        self.commit_text(cx);
        if self.text_protection(cx).0 && !self.text_pending() {
            self.show_export_feedback("文本未能提交：草稿保留，请重试保存文件", true);
            cx.notify();
            return;
        }
        self.export_waiting = true;
        self.status = SharedString::from("保存文件：正在确认文本与画布位置…");
        self.drive_export(cx);
        cx.notify();
    }

    fn show_export_feedback(&mut self, message: &'static str, retry: bool) {
        self.status = SharedString::from(message);
        self.export_feedback = Some(FileFeedback {
            message: self.status.clone(),
            retry,
            expires_at: (!retry).then(|| self.now_ms().saturating_add(2400)),
        });
    }

    /// Drain accepted edits before opening the native save panel. Export is
    /// independent of autosave: a successful copy cannot clear a save warning.
    fn drive_export(&mut self, cx: &mut Context<Self>) {
        if !self.export_waiting {
            return;
        }
        if !self.session_open || self.frozen_for_close() || self.text_protection(cx).1 {
            self.export_waiting = false;
            self.show_export_feedback("画布或输入状态已变化：保存文件已取消", false);
            cx.notify();
            return;
        }
        if self.text_pending() || self.flow.in_flight_current() > 0 {
            return;
        }
        if self.text_protection(cx).0 {
            self.export_waiting = false;
            self.show_export_feedback("文本尚未提交：保存文件已取消，草稿保留", true);
            cx.notify();
            return;
        }
        if self.flow.viewport().dirty() {
            if !self.flush_viewport() {
                self.export_waiting = false;
                self.show_export_feedback("画布位置未能提交：保存文件已取消，可重试", true);
                cx.notify();
            }
            return;
        }
        self.export_waiting = false;
        self.dialog_open = true;
        let epoch = self.document_epoch;
        let document_id = self.flow.document_id().map(str::to_owned);
        let name = suggested_export_name(&self.document_name);
        let receiver = cx.prompt_for_new_path(&self.export_directory, Some(&name));
        self.status = SharedString::from("请选择项目文件的保存位置…");
        self._dialog_task = Some(cx.spawn(async move |this, cx| {
            let outcome = receiver.await;
            let _ = this.update(cx, |editor, cx| {
                editor.dialog_open = false;
                if editor.document_epoch != epoch
                    || editor.flow.document_id().map(str::to_owned) != document_id
                    || !editor.session_open
                    || editor.frozen_for_close()
                    || editor.text_protection(cx).0
                {
                    editor
                        .show_export_feedback("画布或文本已变化：保存文件已取消，内容保留", false);
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(Some(mut target))) => {
                        if target.extension().is_none() {
                            target.set_extension("drawcanvas");
                        }
                        if let Some(parent) = target.parent() {
                            editor.export_directory = parent.to_owned();
                        }
                        match editor
                            .backend
                            .submit(EditorCommand::ExportDocument { target })
                        {
                            Ok(request) => {
                                editor.export_request = Some(request);
                                editor.flow.note_submitted(request);
                                editor.status = SharedString::from("正在保存项目文件…");
                            }
                            Err(_) => editor
                                .show_export_feedback("保存文件未执行：核心尚未就绪，请重试", true),
                        }
                    }
                    Ok(Ok(None)) => editor.show_export_feedback("已取消保存文件", false),
                    Ok(Err(_)) | Err(_) => {
                        editor.show_export_feedback("无法打开保存面板，请重试", true)
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Records a local pan. The merged `set_viewport` enters the core revision
    /// after 300 ms of quiet, so viewport changes drive autosave and cannot be
    /// lost by closing a document whose session was already clean.
    fn note_viewport_changed(&mut self) {
        let now = self.now_ms();
        self.flow.viewport_mut().note_pan(now);
        self.scene.viewport = self.canvas.viewport;
        // G10-R: a real local viewport change re-arms a failed save gate. The
        // callers only invoke this when the value actually changed, so a no-op,
        // blink, timer or the later flush result cannot reopen it by itself.
        self.scheduler.mark_edit(now);
    }

    /// Zoom-at-pointer changes both pan and zoom, so both axes become touched.
    fn note_zoom_changed(&mut self) {
        let now = self.now_ms();
        self.flow.viewport_mut().note_zoom(now);
        self.scene.viewport = self.canvas.viewport;
        self.scheduler.mark_edit(now);
    }

    /// Persisted f64 viewport: untouched axes keep the document's exact value
    /// instead of the f32 display value.
    fn viewport_target(&self) -> (f64, f64, f64) {
        let viewport = self.canvas.viewport;
        self.flow
            .viewport()
            .target((viewport.pan.x, viewport.pan.y), viewport.zoom)
    }

    /// `(draft_dirty, composing)` for the inline editor. Preedit is never
    /// treated as committed text; a composition protects the window.
    fn text_protection(&self, cx: &App) -> (bool, bool) {
        let Some(editor) = &self.text_editor else {
            return (false, false);
        };
        let input = editor.input.read(cx);
        let (_, composing) = input.edits();
        (
            editor.commit.draft_dirty(input.committed(), composing),
            composing,
        )
    }

    /// Submits the merged viewport now; returns true when accepted. The
    /// accepted request id binds the result to this viewport generation.
    fn flush_viewport(&mut self) -> bool {
        if self.frozen_for_close() {
            return false;
        }
        if !self.session_open {
            self.flow.viewport_mut().clear();
            return true;
        }
        let (x, y, zoom) = self.viewport_target();
        match self
            .backend
            .submit(EditorCommand::SetViewport { x, y, zoom })
        {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                self.flow.viewport_mut().note_submitted(request_id);
                true
            }
            Err(BackendError::NotConnected) => {
                self.status = SharedString::from("后端未接入：视口未提交");
                false
            }
            Err(BackendError::Rejected { code, message }) => {
                self.status = SharedString::from(format!("视口提交失败：{code} · {message}"));
                false
            }
        }
    }

    fn close_gate(&self, cx: &App) -> CloseGate {
        let (draft_dirty, composing) = self.text_protection(cx);
        let panel = self.model_panel.as_ref();
        CloseGate {
            requested: self.flow.close_phase().is_waiting(),
            in_flight: self.flow.in_flight_current(),
            needs_save: self.needs_save,
            save_warning: self.save_warning,
            viewport_dirty: self.flow.viewport().dirty(),
            draft_dirty,
            composing,
            model_dirty: panel.is_some_and(|panel| {
                panel.dirty || panel.provider_form.is_some() || panel.model_form.is_some()
            }),
            model_busy: panel.is_some_and(|panel| panel.saving)
                || self.config_scope.has_pending_write(),
            model_composing: self.model_panel_composing(cx),
            model_warning: panel
                .is_some_and(|panel| panel.durability_warning && !panel.warning_acknowledged()),
        }
    }

    /// Freezes the inline text input while the core close is queued; a failed
    /// close restores it with the original draft still in the buffer.
    fn set_text_input_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if let Some(editor) = &self.text_editor {
            editor
                .input
                .update(cx, |input, cx| input.set_disabled(!enabled, cx));
        }
    }

    /// Enters the finalizing close phase, freezes mutable input, then submits
    /// exactly one core close. A rejected submit restores editing and keeps the
    /// window; only a matching `Closed` may clear the session.
    fn begin_core_close(&mut self, discard: bool, cx: &mut Context<Self>) -> bool {
        self.stop_generation_for_navigation();
        if self.refuse_hidden_model_input(cx, "关闭") {
            return false;
        }
        // Even the explicit document discard never authorizes dropping model
        // configuration state; the user must resolve the panel first.
        if let Some(reason) = self.model_close_blocker(cx) {
            self.cancel_nav("模型配置有待处理：关闭/换图未开始（画布与候选状态保留事实）");
            self.refuse_close_for_models(reason);
            cx.notify();
            return false;
        }
        let (draft_dirty, composing) = self.text_protection(cx);
        match self.flow.begin_finalizing(discard, draft_dirty, composing) {
            Ok(()) => {}
            Err(FinalizeRefusal::AlreadyFinalizing) => {
                // §6.1: an accepted Finalizing intent is never cleared by a
                // repeated close/new/open/home refusal.
                self.status = SharedString::from("关闭已进入最终阶段：等待核心确认");
                return false;
            }
            Err(FinalizeRefusal::Composing) => {
                self.cancel_nav("输入法组合中：关闭未发出（画布保留，先上屏）");
                self.status = SharedString::from(
                    "输入法组合中：关闭未发出（窗口保留，先上屏；不会丢弃预编辑文本）",
                );
                return false;
            }
            Err(FinalizeRefusal::DraftNotCommitted) => {
                self.cancel_nav("文本仍有未提交草稿：关闭未发出（画布保留）");
                self.status = SharedString::from(
                    "文本仍有未提交草稿：关闭未发出（窗口保留；先提交文本，或再次确认“放弃并关闭”）",
                );
                return false;
            }
        }
        // A drag in progress must not commit a command after the close is
        // queued; the preview is discarded, not submitted.
        self.canvas.cancel_drag();
        self.set_text_input_enabled(false, cx);
        match self.backend.submit(EditorCommand::Close {
            discard_changes: discard,
            intent_id: self.nav_id(),
        }) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                self.flow.confirm_finalizing(request_id);
                self.discard_armed = false;
                self.status = SharedString::from(if discard {
                    "放弃并关闭：等待核心确认（编辑输入已冻结）"
                } else {
                    "关闭：等待核心确认（编辑输入已冻结）"
                });
                true
            }
            Err(BackendError::NotConnected) => {
                self.cancel_nav("后端未接入：关闭未执行（窗口保留，编辑已恢复）");
                self.flow.abort_finalizing();
                self.set_text_input_enabled(true, cx);
                self.status = SharedString::from("后端未接入：关闭未执行（窗口保留，编辑已恢复）");
                false
            }
            Err(BackendError::Rejected { code, message }) => {
                self.cancel_nav("关闭未执行（窗口保留，编辑已恢复）");
                self.flow.abort_finalizing();
                self.set_text_input_enabled(true, cx);
                self.status = SharedString::from(format!(
                    "关闭未执行：{code} · {message}（窗口保留，编辑已恢复）"
                ));
                false
            }
        }
    }

    /// Closes only when nothing is queued and the session is clean; called
    /// after every worker result so an edit queued during a save is applied
    /// before the window may go away.
    fn maybe_close(&mut self, cx: &mut Context<Self>) {
        let gate = self.close_gate(cx);
        if self.flow.ready_to_finalize(gate) {
            self.begin_core_close(false, cx);
        }
    }

    /// Two-step explicit discard: first click arms, second click discards. It
    /// shares the same finalizing phase, so input freezes before the core close
    /// is queued and a failure restores the draft.
    fn request_discard_close(&mut self, cx: &mut Context<Self>) {
        self.stop_generation_for_navigation();
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：等待核心确认");
            return;
        }
        if let Some(reason) = self.model_close_blocker(cx) {
            self.refuse_close_for_models(reason);
            cx.notify();
            return;
        }
        if !self.session_open {
            self.cancel_nav("还没有打开画布：无需关闭");
            self.status = SharedString::from("还没有打开画布：无需关闭");
            return;
        }
        if !self.discard_armed {
            self.discard_armed = true;
            self.status = SharedString::from("再次点击“放弃并关闭”确认丢弃未保存内容（不可恢复）");
            return;
        }
        self.discard_armed = false;
        self.flow.cancel_waiting();
        self.cancel_nav("放弃并关闭：导航已取消");
        self.begin_core_close(true, cx);
    }

    // Restored by the UI-R1 toolbar / later home data page.
    #[allow(dead_code)]
    fn image_import_point(&self) -> Point {
        let center = Point::new(
            f32::from(self.canvas_bounds.size.width) / 2.0,
            f32::from(self.canvas_bounds.size.height) / 2.0,
        );
        self.canvas.canvas_to_world(center)
    }

    // Restored by the UI-R1 toolbar / later home data page.
    #[allow(dead_code)]
    fn request_image_import(&mut self, cx: &mut Context<Self>) {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：图片导入未执行");
            return;
        }
        if !self.session_open {
            self.status = SharedString::from("先新建或打开画布，再导入图片");
            return;
        }
        if self.dialog_open {
            self.status = SharedString::from("文件对话框已打开，忽略重复点击");
            return;
        }
        self.dialog_open = true;
        self.status = SharedString::from("图片导入对话框已打开…");
        let epoch = self.document_epoch;
        let document_id = self.flow.document_id().map(str::to_owned);

        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from("选择要导入的图片（png / jpeg / webp）")),
        });
        self._dialog_task = Some(cx.spawn(async move |this, cx| {
            let outcome = receiver.await;
            let _ = this.update(cx, |editor, cx| {
                editor.dialog_open = false;
                if editor.document_epoch != epoch
                    || editor.flow.document_id().map(str::to_owned) != document_id
                    || !editor.session_open
                {
                    editor.status = SharedString::from("画布已变化：本次图片导入已取消");
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                        Some(source) => {
                            let at = editor.image_import_point();
                            editor.submit(EditorCommand::ImportImage { source, at });
                        }
                        None => {
                            editor.status = SharedString::from("已取消（未执行图片导入）");
                        }
                    },
                    Ok(Ok(None)) => {
                        editor.status = SharedString::from("已取消（未执行图片导入）");
                    }
                    Ok(Err(error)) => {
                        editor.status = SharedString::from(format!("无法打开文件对话框：{error}"));
                    }
                    Err(_) => {
                        editor.status = SharedString::from("对话框通道已关闭");
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Folder media also feeds generator previews while the folder is folded.
    /// Keep reads bounded and use the same managed-media capability as images.
    fn ensure_images(&mut self) -> bool {
        let mut missing = BTreeSet::new();
        for node in &self.scene.nodes {
            let files = node.image_file.iter().chain(
                node.image_files
                    .iter()
                    .filter(|_| node.type_key == "reference-folder"),
            );
            for file in files {
                if !self.images.contains_key(file)
                    && !self.image_requests.contains(file)
                    && !self.image_errors.contains_key(file)
                {
                    missing.insert(file.clone());
                }
            }
        }
        let mut submitted = false;
        for file in missing
            .into_iter()
            .take(16usize.saturating_sub(self.image_requests.len()))
        {
            self.image_requests.insert(file.clone());
            if self.submit_quiet(EditorCommand::ReadImage {
                file_name: file.clone(),
            }) {
                submitted = true;
            } else {
                self.image_requests.remove(&file);
                self.image_errors
                    .insert(file, String::from("核心未接入或命令被拒绝"));
            }
        }
        submitted
    }

    fn selected_text_target(&self) -> Option<(String, String)> {
        if self.canvas.selection.len() != 1 {
            return None;
        }
        let id = self.canvas.selection.first()?;
        let node = self.scene.node(id)?;
        node.text
            .as_ref()
            .map(|text| (node.id.clone(), text.clone()))
    }

    /// Binds the inline editor to the selected prompt/note node, committing the
    /// previous draft first. IME/key handling stays inside Ely `TextInput`.
    fn sync_text_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.frozen_for_close() || self.graph_action_request.is_some() {
            // The queued core close already committed this draft; no new
            // editor may bind while the window waits for `Closed`.
            return;
        }
        let target = self.selected_text_target();
        if let Some(editor) = &self.text_editor {
            if target.as_ref().is_some_and(|(id, _)| id == &editor.node) {
                return;
            }
            let composing = editor.input.read(cx).edits().1;
            if editor.commit.has_pending() || composing {
                self.status = SharedString::from(
                    "文本提交/输入法组合中：先完成当前文本，再切换节点（草稿保留）",
                );
                return;
            }
        }
        if self.commit_text(cx) {
            self.status = SharedString::from("文本提交中：确认后再切换节点（草稿保留，不丢失）");
            return;
        }
        self.text_editor = None;
        let Some((node_id, text)) = target else {
            return;
        };
        let initial = text.clone();
        // Rows describe intrinsic content measurement. The frame adapter
        // supplies the actual available size on every layout, including
        // resize/zoom changes while this same entity owns a draft or preedit.
        let input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .multi_line(6, 12)
                .max_len(20_000)
                .label("提示词或便签内容")
                .placeholder("输入提示词或便签内容（失焦或 ⌘Enter 应用）");
            input.set_text(text, cx);
            input
        });
        let subscription = cx.subscribe(
            &input,
            |editor, _input, event: &InputEvent, cx| match event {
                InputEvent::Blur | InputEvent::Submit => {
                    editor.commit_text(cx);
                }
                InputEvent::Changed => {
                    // The entity observer below is the authoritative signal;
                    // it also sees preedit changes, which emit no `Changed`.
                    cx.notify();
                }
                InputEvent::Focus => {}
            },
        );
        // Ely's preedit only bumps `edits` and notifies (no `Changed`), so a
        // new composition is visible only through the entity notification.
        // `TextActivity` filters caret-blink notifications that change nothing.
        let activity = cx.observe(&input, |editor, input, cx| {
            let signal = editor
                .text_editor
                .as_mut()
                .and_then(|state| state.activity.observe(input.read(cx).edits()));
            if let Some(signal) = signal {
                editor.note_text_signal(signal, cx);
                cx.notify();
            }
        });
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.text_editor = Some(TextEditor {
            node: node_id,
            input,
            commit: TextCommit::new(initial),
            activity: TextActivity::default(),
            _subscription: subscription,
            _activity: activity,
        });
        cx.notify();
    }

    /// Commits the inline draft through `update_node` (subtitle patch).
    /// Returns true when a command was queued. `committed` is updated only by
    /// a successful core result (see `confirm_pending_text`); a composition is
    /// never sent, and a pending commit is never submitted twice.
    fn commit_text(&mut self, cx: &mut Context<Self>) -> bool {
        if self.graph_action_request.is_some() {
            return false;
        }
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：文本已提交，不能继续编辑");
            return false;
        }
        let Some(editor) = self.text_editor.as_ref() else {
            return false;
        };
        let (_, composing) = editor.input.read(cx).edits();
        if composing {
            self.status = SharedString::from("输入法组合中：先上屏再提交（不会把预编辑文本落盘）");
            return false;
        }
        if editor.commit.has_pending() {
            self.status = SharedString::from("文本提交中：等待核心确认");
            return false;
        }
        let text = editor.input.read(cx).committed().to_owned();
        if text == editor.commit.committed() {
            return false;
        }
        let node = editor.node.clone();
        match self.backend.submit(EditorCommand::UpdateNodeText {
            node,
            text: text.clone(),
        }) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                if let Some(editor) = self.text_editor.as_mut() {
                    editor.commit.begin(request_id, text);
                }
                self.status = SharedString::from("文本提交中：等待核心确认");
                true
            }
            Err(BackendError::NotConnected) => {
                self.status = SharedString::from("后端未接入：文本未提交（草稿保留）");
                false
            }
            Err(BackendError::Rejected { code, message }) => {
                self.status =
                    SharedString::from(format!("文本提交失败：{code} · {message}（草稿保留）"));
                false
            }
        }
    }

    fn text_pending(&self) -> bool {
        self.text_editor
            .as_ref()
            .is_some_and(|editor| editor.commit.has_pending())
    }

    fn confirm_pending_text(&mut self, request_id: u64) -> bool {
        let Some(editor) = self.text_editor.as_mut() else {
            return false;
        };
        editor.commit.confirm(request_id)
    }

    fn fail_pending_text(&mut self, request_id: u64, code: &str, message: &str) {
        self.graph_action_intent = None;
        let Some(editor) = self.text_editor.as_mut() else {
            return;
        };
        if !editor.commit.fail(request_id) {
            self.status = SharedString::from("忽略过期的文本失败结果（不是当前待确认的文本提交）");
            return;
        }
        self.save_after_text = false;
        self.flow.cancel_waiting();
        self.cancel_nav("文本提交失败：关闭/导航已取消（草稿保留）");
        self.problem = Some(Problem {
            text: SharedString::from(format!(
                "文本提交失败：{code} · {message}（草稿保留，可重试）"
            )),
            retry_save: false,
        });
        self.status = SharedString::from(format!(
            "文本提交失败：{code} · {message}（草稿保留，可重试）"
        ));
    }

    /// A new draft or composition cancels a waiting close intent; the old save
    /// callback cannot revive it because only the close path re-enters
    /// `Waiting`. Finalizing is frozen, so no new signal may appear there.
    fn note_text_signal(&mut self, signal: TextSignal, cx: &mut Context<Self>) {
        self.graph_action_intent = None;
        if self.export_waiting {
            self.show_export_feedback("文本发生新的编辑：保存文件已取消，内容保留", false);
        }
        self.export_waiting = false;
        self.abort_generation_for_text_edit();
        // The signal already means "an edit happened"; cancel even when the
        // buffer has returned to the committed text (composition cancelled or
        // edit undone), so a merged notification cannot restore the old intent.
        if self.flow.note_text_signal() {
            self.cancel_nav_for_edit("文本发生了新的编辑");
            self.discard_armed = false;
            self.status = match signal {
                TextSignal::CompositionStarted => {
                    SharedString::from("关闭已取消：输入法开始新的组合，窗口保留")
                }
                TextSignal::Edited => {
                    SharedString::from("关闭已取消：文本发生了新的编辑，窗口保留")
                }
            };
        }
        let (_, composing) = self.text_protection(cx);
        if composing {
            self.status = SharedString::from("输入法组合中：先上屏再提交或关闭");
        }
    }

    /// B1a-II: read the confirmed U13/U15 snapshots used by the generator node.
    /// These requests are app-scoped and read-only, so they are not counted in
    /// the document flow. A pending read is never duplicated.
    fn request_generation_config(&mut self, force: bool) {
        if force {
            if self.generation_config.config_request.is_none() {
                self.generation_config.config_failed = false;
            }
            if self.generation_config.catalog_request.is_none() {
                self.generation_config.catalog_failed = false;
            }
        }
        if self.generation_config.config_request.is_none()
            && (force
                || (self.generation_config.config.is_none()
                    && !self.generation_config.config_failed))
        {
            match self.backend.submit(EditorCommand::GetModelConfig) {
                Ok(request_id) => self.generation_config.config_request = Some(request_id),
                Err(_) => self.generation_config.config_failed = true,
            }
        }
        if self.generation_config.catalog_request.is_none()
            && (force
                || (self.generation_config.catalog.is_none()
                    && !self.generation_config.catalog_failed))
        {
            match self.backend.submit(EditorCommand::GetModelCatalog) {
                Ok(request_id) => self.generation_config.catalog_request = Some(request_id),
                Err(_) => self.generation_config.catalog_failed = true,
            }
        }
    }

    fn resolve_generation_request(&self, source: &str) -> Result<GenerationRequest, String> {
        let config = self
            .generation_config
            .config
            .as_ref()
            .ok_or_else(|| String::from("图片模型配置尚未读取完成"))?;
        let catalog = self
            .generation_config
            .catalog
            .as_ref()
            .ok_or_else(|| String::from("图片尺寸目录尚未读取完成"))?;
        validate_generation_request(&self.scene, source, config, catalog)
    }

    /// The one original Generator-node entry (mouse and keyboard call the same
    /// method). The intent gate is taken immediately; a composition refuses the
    /// action before any node or U9 exists.
    fn begin_generation(&mut self, source: String, cx: &mut Context<Self>) {
        if self.graph_action_request.is_some() || self.graph_action_intent.is_some() {
            self.show_project_feedback("正在处理画布操作，完成后再生成");
            cx.notify();
            return;
        }
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：生成未开始");
            return;
        }
        if !self.session_open || self.flow.document_id().is_none() {
            self.status = SharedString::from("还没有打开画布：生成未开始");
            return;
        }
        // B1a-II return-fix (3): once a destructive New/Open/OS-close intent is
        // admitted, the canvas is on its way out; a new generation must not
        // slip in and then compete with the close. Home stays non-destructive,
        // so its intent does not block the same-session generation.
        if self
            .nav
            .as_ref()
            .is_some_and(|nav| nav.action != NavAction::Home)
        {
            self.status =
                SharedString::from("破坏性导航已开始：生成未开始（先完成或取消当前导航）");
            return;
        }
        if self.generation_intent.is_some() {
            self.status = SharedString::from("已有生成编排进行中：重复点击未执行");
            return;
        }
        if self
            .problem
            .as_ref()
            .is_some_and(|problem| problem.text.starts_with("生成未完成："))
        {
            self.problem = None;
        }
        if self.scene.node(&source).is_none() {
            self.status = SharedString::from("生成节点已不存在：生成未开始");
            return;
        }
        let (draft_dirty, composing) = self.text_protection(cx);
        if composing {
            self.status = SharedString::from("输入法组合中：生成未开始（预编辑文本保留，未建图）");
            return;
        }
        if draft_dirty && !self.text_pending() {
            let _ = self.commit_text(cx);
        }
        let Some(document_id) = self.flow.document_id().map(str::to_owned) else {
            self.status = SharedString::from("还没有打开画布：生成未开始");
            return;
        };
        self.next_generation_id = self.next_generation_id.saturating_add(1);
        let id = self.next_generation_id;
        self.generation_intent = Some(GenerationIntent {
            id,
            document_id,
            epoch: self.flow.session_epoch(),
            source,
            phase: GenerationPhase::WaitingText,
            request: None,
            rows: Vec::new(),
            ready: Vec::new(),
            next_ready: 0,
            refresh_request: None,
            batch_request: None,
            submit_request: None,
        });
        self.generation_picker = None;
        self.status = SharedString::from(format!(
            "生成准备中（意图 #{id}）：先确认文本并读取已确认模型配置…"
        ));
        if !self.generation_config.authorized() {
            self.request_generation_config(true);
        }
        self.drive_generation_intent(cx);
        cx.notify();
    }

    /// Drives the one orchestration intent. It never sleeps, never retries a U9,
    /// and refuses to advance past a missing/failed authoritative read.
    fn drive_generation_intent(&mut self, cx: &mut Context<Self>) {
        loop {
            let Some(mut intent) = self.generation_intent.take() else {
                return;
            };
            if self.frozen_for_close() {
                self.pause_generation("关闭已进入最终阶段：生成编排停止");
                return;
            }
            if self.flow.document_id() != Some(intent.document_id.as_str())
                || self.flow.session_epoch() != intent.epoch
            {
                self.pause_generation("画布会话已变化：生成编排已停止（未建图行未提交）");
                return;
            }
            match intent.phase {
                GenerationPhase::WaitingText => {
                    let (draft_dirty, composing) = self.text_protection(cx);
                    if composing {
                        self.pause_generation("输入法组合中：生成未开始");
                        return;
                    }
                    if self.text_pending() {
                        self.generation_intent = Some(intent);
                        return;
                    }
                    if draft_dirty {
                        self.pause_generation("文本仍有未提交草稿：生成未开始");
                        return;
                    }
                    intent.phase = GenerationPhase::WaitingConfig;
                    self.generation_intent = Some(intent);
                }
                GenerationPhase::WaitingConfig => {
                    if !self.generation_config.authorized() {
                        if self.generation_config.config_failed
                            || self.generation_config.catalog_failed
                        {
                            self.pause_generation(
                                "图片模型配置/目录读取失败：生成未开始（旧投影未授权）",
                            );
                            return;
                        }
                        self.generation_intent = Some(intent);
                        self.request_generation_config(false);
                        return;
                    }
                    let request = match self.resolve_generation_request(&intent.source) {
                        Ok(request) => request,
                        Err(message) => {
                            self.pause_generation(&message);
                            return;
                        }
                    };
                    intent.request = Some(request);
                    intent.phase = GenerationPhase::Refreshing;
                    self.generation_intent = Some(intent);
                }
                GenerationPhase::Refreshing => {
                    if intent.refresh_request.is_none() {
                        let Some(request_id) =
                            self.submit_task_command(EditorCommand::RefreshTasks)
                        else {
                            self.pause_generation("刷新权威任务表未提交：生成未开始");
                            return;
                        };
                        intent.refresh_request = Some(request_id);
                        self.status = SharedString::from(format!(
                            "生成准备中（意图 #{}）：读取新鲜文档与任务表…",
                            intent.id
                        ));
                    }
                    self.generation_intent = Some(intent);
                    return;
                }
                GenerationPhase::Creating => {
                    if intent.batch_request.is_none() {
                        let Some(request) = intent.request.clone() else {
                            self.pause_generation("生成计划缺失：生成未开始");
                            return;
                        };
                        let Some(request_id) = self.submit(EditorCommand::CreateGenerationBatch {
                            source: intent.source.clone(),
                            rows: intent.rows.clone(),
                        }) else {
                            self.pause_generation("创建生成结果节点未提交：生成未开始");
                            return;
                        };
                        intent.batch_request = Some(request_id);
                        self.status = SharedString::from(format!(
                            "生成准备中：创建 {} 个结果节点…",
                            request.count
                        ));
                    }
                    self.generation_intent = Some(intent);
                    return;
                }
                GenerationPhase::Submitting => {
                    if intent.submit_request.is_some() {
                        self.generation_intent = Some(intent);
                        return;
                    }
                    if intent.next_ready >= intent.ready.len() {
                        let count = intent.ready.len();
                        self.generation_intent = None;
                        if self
                            .problem
                            .as_ref()
                            .is_some_and(|problem| problem.text.starts_with("生成未完成："))
                        {
                            self.problem = None;
                        }
                        self.status = SharedString::from(format!(
                            "已创建并受理 {count} 个图片生成任务（U9 已受理，结果由任务推进显示）"
                        ));
                        cx.notify();
                        return;
                    }
                    let Some(request) = intent.request.clone() else {
                        self.pause_generation("生成计划缺失：未提交剩余行");
                        return;
                    };
                    let row = intent.ready[intent.next_ready].clone();
                    let references = if request.references.is_empty() {
                        None
                    } else {
                        Some(request.references.clone())
                    };
                    let Some(request_id) =
                        self.submit_task_command(EditorCommand::SubmitImageTask {
                            node: row.node_id.clone(),
                            batch_index: 0,
                            prompt: request.prompt.clone(),
                            model_key: request.model_key.clone(),
                            size: request.size.clone(),
                            reference_image_file_names: references,
                        })
                    else {
                        self.pause_generation("提交生成任务未被受理：剩余行未提交");
                        return;
                    };
                    intent.submit_request = Some((request_id, row.row_index, row.node_id.clone()));
                    self.status = SharedString::from(format!(
                        "提交生成任务 {}/{}（等待 U9 受理）…",
                        intent.next_ready + 1,
                        intent.ready.len()
                    ));
                    self.generation_intent = Some(intent);
                    return;
                }
            }
        }
    }

    fn pause_generation(&mut self, reason: &str) {
        self.generation_intent = None;
        self.generation_picker = None;
        self.status = SharedString::from(format!("生成未完成：{reason}"));
        if self.problem.is_none() {
            self.problem = Some(Problem {
                text: SharedString::from(format!("生成未完成：{reason}")),
                retry_save: false,
            });
        }
    }

    /// A destructive navigation intent stops only not-yet-accepted steps. Flow
    /// counts for accepted commands stay; their replies still release and merge
    /// real facts.
    fn stop_generation_for_navigation(&mut self) {
        if self.generation_intent.take().is_some() {
            self.generation_picker = None;
            self.status = SharedString::from(
                "导航已开始：停止生成编排未投递的步骤（已受理事实保留，不自动重放）",
            );
        }
    }

    /// A real text edit/composition while the intent is still pre-batch stops
    /// that unbuilt intent; the draft itself is preserved.
    fn abort_generation_for_text_edit(&mut self) {
        let abort = self.generation_intent.as_ref().is_some_and(|intent| {
            intent.batch_request.is_none()
                && matches!(
                    intent.phase,
                    GenerationPhase::WaitingText
                        | GenerationPhase::WaitingConfig
                        | GenerationPhase::Refreshing
                )
        });
        if abort {
            self.generation_intent = None;
            self.generation_picker = None;
            self.status =
                SharedString::from("生成准备已取消：文本发生了新的编辑（草稿保留，未建图）");
        }
    }

    fn merge_generation_document(&mut self, request_id: u64, document: &DocumentView) {
        self.apply_session(document);
        self.scene = Scene::from_document(document);
        self.scene.viewport = self.canvas.viewport;
        self.canvas
            .selection
            .retain(|id| self.scene.node(id).is_some());
        self.flow
            .viewport_mut()
            .apply_graph(request_id, document.persisted_viewport);
        let now = self.now_ms();
        note_graph_changed(&mut self.scheduler, true, now);
    }

    /// Called after the A task update has been applied. A matching refresh
    /// freezes the row plan against the fresh document/tasks; a matching U9
    /// reply advances exactly one row or stops on any error.
    fn on_generation_tasks_updated(&mut self, request_id: u64, cx: &mut Context<Self>) {
        let Some(mut intent) = self.generation_intent.take() else {
            return;
        };
        if intent.refresh_request == Some(request_id) {
            intent.refresh_request = None;
            if self.tasks.is_none()
                || self.task_tasks_error.is_some()
                || self.task_document_error.is_some()
            {
                self.pause_generation("权威文档/任务表读取失败：未建图、未提交");
                return;
            }
            let fresh = match self.resolve_generation_request(&intent.source) {
                Ok(request) => request,
                Err(message) => {
                    self.pause_generation(&message);
                    return;
                }
            };
            if intent.request.as_ref() != Some(&fresh) {
                self.pause_generation("生成前的内容/参数已变化：请重新发起（未建图）");
                return;
            }
            let reusable = reuse_candidates(&self.scene, self.tasks.as_deref(), &intent.source);
            intent.rows = plan_rows(&fresh, &reusable);
            intent.request = Some(fresh);
            intent.phase = GenerationPhase::Creating;
            self.generation_intent = Some(intent);
            self.drive_generation_intent(cx);
            return;
        }
        if let Some((submit_request, row_index, _node_id)) = intent.submit_request.clone() {
            if submit_request != request_id {
                self.generation_intent = Some(intent);
                return;
            }
            intent.submit_request = None;
            if self.task_operation_error.is_some()
                || self.task_tasks_error.is_some()
                || self.task_document_error.is_some()
                || self.tasks.is_none()
            {
                self.pause_generation("U9 返回错误/读取失败：保留已受理事实，剩余行未提交");
                return;
            }
            if row_index != intent.next_ready {
                self.pause_generation("U9 回复行号不匹配：停止剩余提交");
                return;
            }
            intent.next_ready = intent.next_ready.saturating_add(1);
            self.generation_intent = Some(intent);
            self.drive_generation_intent(cx);
            return;
        }
        self.generation_intent = Some(intent);
    }

    /// Adopts one `GenerationBatchCreated`: merge real graph facts first, then
    /// continue only when this intent still owns the reply and the batch has no
    /// error. A stopped intent merges facts but never submits.
    fn on_generation_batch_result(
        &mut self,
        request_id: u64,
        batch: GenerationBatchResult,
        cx: &mut Context<Self>,
    ) {
        let Some(mut intent) = self.generation_intent.take() else {
            return;
        };
        if intent.batch_request != Some(request_id) {
            self.generation_intent = Some(intent);
            return;
        }
        intent.batch_request = None;
        if let Some(error) = batch
            .operation_error
            .as_ref()
            .or(batch.document_error.as_ref())
        {
            self.generation_intent = Some(intent);
            self.pause_generation(&format!("建图步骤失败：{} · {}", error.code, error.message));
            return;
        }
        if batch.failed_row.is_some() {
            self.generation_intent = Some(intent);
            self.pause_generation("建图步骤未全部完成：保留已建节点，未提交 ready 行");
            return;
        }
        if batch.ready_rows.is_empty() {
            self.generation_intent = Some(intent);
            self.pause_generation("建图完成但没有可提交的 ready 行");
            return;
        }
        intent.ready = batch.ready_rows;
        intent.next_ready = 0;
        intent.phase = GenerationPhase::Submitting;
        self.generation_intent = Some(intent);
        self.drive_generation_intent(cx);
    }

    fn open_generation_picker(
        &mut self,
        node: String,
        field: GenerationPickerField,
        options: Vec<GenerationPickerOption>,
        cx: &mut Context<Self>,
    ) {
        let Some(scene_node) = self.scene.node(&node) else {
            return;
        };
        let rect = self.scene.canvas_rect(scene_node, self.canvas.viewport);
        let canvas_width = f32::from(self.canvas_bounds.size.width).max(1.0);
        let canvas_height = f32::from(self.canvas_bounds.size.height).max(1.0);
        let mut left = rect.x + rect.w + 8.0;
        if left + 238.0 > canvas_width {
            left = (rect.x - 238.0).max(8.0);
        }
        let offset = match field {
            GenerationPickerField::Model => 0.0,
            GenerationPickerField::Size => 24.0,
            GenerationPickerField::Count => 48.0,
        };
        let top = (rect.y + 44.0 + offset).clamp(8.0, (canvas_height - 268.0).max(8.0));
        self.generation_picker = Some(GenerationPicker {
            node,
            field,
            options,
            left,
            top,
        });
        cx.notify();
    }

    fn generation_picker_view(
        &self,
        picker: GenerationPicker,
        view: Entity<Self>,
    ) -> gpui::Stateful<Div> {
        let tokens = canvas_tokens();
        let mut panel = div()
            .id(SharedString::from(format!(
                "generation-picker-{:?}",
                picker.field
            )))
            .absolute()
            .left(px(picker.left))
            .top(px(picker.top))
            .w(px(230.0))
            .max_h(px(260.0))
            .overflow_y_scroll()
            .p(px(6.0))
            .rounded(px(8.0))
            .bg(tokens.node_bg)
            .border_1()
            .border_color(tokens.border)
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if picker.options.is_empty() {
            panel = panel.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(10.0))
                    .text_color(tokens.fg_muted)
                    .child("没有可选项（先选择模型/读取配置）"),
            );
        }
        for (index, option) in picker.options.into_iter().enumerate() {
            let node = picker.node.clone();
            let setting = option.setting;
            let label = option.label.clone();
            let view = view.clone();
            panel = panel.child(
                self.key_button(
                    SharedString::from(format!("generation-picker-option-{index}")),
                    label.clone(),
                    div()
                        .w_full()
                        .px(px(8.0))
                        .py(px(6.0))
                        .text_size(px(10.0))
                        .text_color(tokens.fg)
                        .child(SharedString::from(label)),
                    move |editor, cx| {
                        editor.apply_generation_picker_setting(&node, setting.clone(), cx);
                    },
                    view,
                ),
            );
        }
        panel
    }

    fn apply_generation_picker_setting(
        &mut self,
        node: &str,
        setting: GenerationSetting,
        cx: &mut Context<Self>,
    ) {
        self.generation_picker = None;
        let command = match setting {
            GenerationSetting::Model(model_key) => EditorCommand::UpdateGenerationSettings {
                node: node.to_owned(),
                model_key: Some(model_key),
                image_size: None,
                generation_count: None,
            },
            GenerationSetting::Size(size) => EditorCommand::UpdateGenerationSettings {
                node: node.to_owned(),
                model_key: None,
                image_size: Some(size),
                generation_count: None,
            },
            GenerationSetting::Count(count) => EditorCommand::UpdateGenerationSettings {
                node: node.to_owned(),
                model_key: None,
                image_size: None,
                generation_count: Some(count),
            },
        };
        let _ = self.submit(command);
        cx.notify();
    }

    /// Drains worker results and runs the viewport/save timeline. Called every 50 ms.
    fn on_tick(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if self
            .export_feedback
            .as_ref()
            .and_then(|feedback| feedback.expires_at)
            .is_some_and(|expires| self.now_ms() >= expires)
        {
            self.export_feedback = None;
            changed = true;
        }
        while let Some(event) = self.backend.poll_event() {
            self.apply_event(event, cx);
            changed = true;
        }
        self.drive_graph_action(cx);
        self.drive_export(cx);
        self.drive_generation_intent(cx);
        // §4: at most one advance is requested per ≥250 ms while authoritative
        // tasks are active. This runs on Home too (same session, no page reset).
        self.request_advance_tasks(cx);
        let now = self.now_ms();
        let viewport_idle = self.session_open
            && !self.flow.frozen()
            && self.flow.in_flight_current() == 0
            && self.flow.pending_save().is_none()
            && !self.scheduler.is_saving();
        match viewport_tick(
            self.flow.viewport(),
            now,
            viewport_idle,
            self.scheduler.save_failed(),
        ) {
            ViewportTick::Flush => {
                self.flush_viewport();
                changed = true;
            }
            ViewportTick::Checkpoint => {
                // Continuous wheel/zoom never leaves the 300 ms quiet window;
                // the age of the first unconfirmed viewport edit forces one
                // real save checkpoint at the 5000 ms bound instead of waiting
                // for a pause that may come only when the gesture ends. The
                // save itself re-anchors the age once it is accepted.
                self.save_now();
                changed = true;
            }
            ViewportTick::None => {}
        }
        if self.session_open
            && !self.flow.frozen()
            && !self.flow.viewport().dirty()
            && self.flow.pending_save().is_none()
            && self
                .scheduler
                .poll(self.now_ms(), self.needs_save)
                .is_some()
        {
            self.save_now();
            changed = true;
        }
        if self.ensure_images() {
            changed = true;
        }
        self.drive_navigation(cx);
        if changed {
            cx.notify();
        }
    }

    fn apply_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        let request_id = event.request_id;
        if self.graph_action_request == Some(request_id) {
            self.graph_action_request = None;
            self.set_text_input_enabled(!self.frozen_for_close(), cx);
        }
        if let Some(pending) = self.recent_projects.access_requests.remove(&request_id) {
            // Root-scoped, explicit target: a canvas epoch change must not
            // drop a completed access record for the previously opened file.
            let result = match event.result {
                BackendResult::DocumentAccessRecorded {
                    document_id,
                    durability,
                } if document_id == pending.document_id => {
                    if durability == super::model::DurabilityView::Synced {
                        Ok(())
                    } else {
                        Err(String::from(
                            "最近访问记录已写入，但持久化未确认，请在文件页重试（画布不受影响）",
                        ))
                    }
                }
                BackendResult::Failed { message, .. } => Err(format!("{message}；可在文件页重试")),
                _ => Err(String::from("最近访问返回了不匹配的结果，请在文件页重试")),
            };
            match result {
                Ok(()) => {
                    self.recent_projects
                        .access_failures
                        .remove(&pending.document_id);
                }
                Err(message) => {
                    self.recent_projects.access_failures.insert(
                        pending.document_id,
                        AccessFailure {
                            opened: pending.opened,
                            message,
                        },
                    );
                }
            }
            // Invalidate a listing captured before this metadata publication.
            self.recent_projects.request = None;
            if self.page == AppPage::Home {
                self.request_recent_projects();
            }
            cx.notify();
            return;
        }
        if self
            .recent_projects
            .delete_request
            .as_ref()
            .is_some_and(|pending| {
                pending.request_id == request_id && pending.source_epoch == event.session_epoch
            })
        {
            let pending = self
                .recent_projects
                .delete_request
                .take()
                .expect("owned deletion");
            match event.result {
                BackendResult::DocumentDeleted {
                    document_id,
                    session_closed,
                    durability,
                } if document_id == pending.project.document_id => {
                    self.recent_projects.access_failures.remove(&document_id);
                    self.recent_projects
                        .access_requests
                        .retain(|_, request| request.document_id != document_id);
                    if session_closed && self.flow.document_id() == Some(document_id.as_str()) {
                        self.retire_document(
                            event
                                .resulting_epoch
                                .unwrap_or_else(|| event.session_epoch.saturating_add(1)),
                        );
                    }
                    if self.last_document_id.as_deref() == Some(&document_id) {
                        self.last_document_id = None;
                        self.last_document_name.clear();
                    }
                    self.recent_projects.request = None;
                    if let Some(listing) = &mut self.recent_projects.listing {
                        let before = listing.projects.len();
                        listing
                            .projects
                            .retain(|project| project.document_id != document_id);
                        listing.readable_count = listing
                            .readable_count
                            .saturating_sub(before - listing.projects.len());
                    }
                    if durability == super::model::DurabilityView::Synced {
                        self.recent_projects.delete_unconfirmed = None;
                        self.show_project_feedback("最近项目已删除");
                    } else {
                        self.recent_projects.delete_error =
                            Some(String::from(if pending.project.external_sha256.is_some() {
                                "最近项目删除尚未完全确认；外部原文件保留，请确认删除状态"
                            } else {
                                "受管项目文件已移除，但删除的持久化未确认，请确认删除状态"
                            }));
                        self.recent_projects.delete_unconfirmed = Some(pending.project);
                    }
                    self.request_recent_projects();
                }
                BackendResult::Failed { message, .. } => {
                    self.recent_projects.delete_error = Some(message);
                    self.request_recent_projects();
                    if self.session_open {
                        let _ = self.submit_task_command(EditorCommand::RefreshTasks);
                    }
                }
                _ => {
                    self.recent_projects.delete_error =
                        Some(String::from("删除结果不匹配，请重新读取项目状态"))
                }
            }
            cx.notify();
            return;
        }
        if self.export_request == Some(request_id) {
            self.export_request = None;
        }
        if self.recent_projects.request == Some(request_id) {
            let result = match event.result {
                BackendResult::DocumentsListed { listing } => Ok(listing),
                BackendResult::Failed { code, message } => Err(format!("{code} · {message}")),
                _ => Err(String::from("最近项目返回了不匹配的结果")),
            };
            self.recent_projects.accept(request_id, result);
            cx.notify();
            return;
        }
        let label = event.label;
        // §4: a reply for our own advance always releases the slot, even when it
        // is stale/unknown, so a session switch cannot strand the driver. It
        // never clears a newer slot because only its own request id matches.
        if self
            .task_driver
            .in_flight
            .as_ref()
            .is_some_and(|(id, _, _)| *id == request_id)
        {
            self.task_driver.in_flight = None;
        }
        let config_event = Self::is_config_event(&event);
        let generation_config_event = self.generation_config.owns(request_id);
        // M2-C: model-config results are app-scoped, never document-scoped.
        // They match their own root owner + panel generation, so a new/open/
        // close cannot strand them in the document flow nor leak another
        // panel's payload into this one. Document events keep the existing
        // per-command release + session/document identity check.
        //
        // B1a-II return-fix (1): the generator's own read-only U13/U15 reads
        // are app-scoped too. They are deliberately not registered in the
        // document flow, so they must never be offered to it: an owned reply
        // goes straight to its result branch below (and `note_failed` on
        // `Failed`); only non-generation config events use the model panel's
        // ConfigScope. A pending/failed generation snapshot is never replaced
        // by another owner's payload.
        if generation_config_event {
            // Owned by GenerationConfigState: skip both app ConfigScope and the
            // document flow until the typed result branch adopts or fails it.
        } else if config_event {
            match self.config_scope.route(request_id) {
                ConfigRoute::Current => {}
                ConfigRoute::Stale => {
                    self.status = SharedString::from(
                        "忽略上一轮模型配置结果（旧面板/旧配置根，不改当前状态）",
                    );
                    self.refresh_model_input_gates(cx);
                    return;
                }
                ConfigRoute::Unknown => {
                    self.status =
                        SharedString::from("忽略未登记的模型配置结果（面板已更换或请求已结束）");
                    return;
                }
            }
        } else {
            // Release only the count of the command that produced this event,
            // and only when the event carries that command's registered
            // identity. A stale response releases its own old slot; it must
            // never decrement the new session's count or touch its save slot/
            // close phase. The same routing function is what the regression
            // chains exercise.
            match self.flow.route_event(&event) {
                EventRoute::Unknown => {
                    self.status = SharedString::from(
                        "忽略未知或身份不符的迟到结果（在途计数与会话均未改动）",
                    );
                    return;
                }
                EventRoute::Stale => {
                    self.status =
                        SharedString::from("忽略上一会话或过期的迟到结果（当前会话未改动）");
                    return;
                }
                EventRoute::Current => {}
            }
        }
        match event.result {
            BackendResult::DocumentAccessRecorded { .. } => {}
            BackendResult::DocumentDeleted { .. } => {}
            BackendResult::DocumentsListed { .. } => {}
            BackendResult::DocumentExported { durability } => match durability {
                super::model::DurabilityView::Synced => {
                    self.show_export_feedback("项目文件已导出", false);
                    if let Some(id) = self.flow.document_id() {
                        self.record_recent_access(id.to_owned(), false);
                    }
                }
                super::model::DurabilityView::Unknown
                | super::model::DurabilityView::BestEffort => {
                    self.show_export_feedback(
                        "项目文件已写入，但耐久性未确认，请重试保存文件",
                        true,
                    );
                }
            },
            BackendResult::Opened { document } => {
                self.clipboard_marker = None;
                self.clipboard_target = Point::new(300.0, 240.0);
                let epoch = event
                    .resulting_epoch
                    .unwrap_or_else(|| event.session_epoch.saturating_add(1));
                self.flow.note_opened(epoch, document.document_id.clone());
                self.discard_armed = false;
                self.selected_connection = None;
                self.save_after_text = false;
                self.clear_nav_silently();
                self.text_editor = None;
                self.document_epoch += 1;
                self.session_open = true;
                self.document_name.clone_from(&document.name);
                self.last_document_id = Some(document.document_id.clone());
                self.last_document_name.clone_from(&document.name);
                self.apply_session(&document);
                self.scene = Scene::from_document(&document);
                self.canvas.viewport = document.viewport;
                self.flow.viewport_mut().reset(document.persisted_viewport);
                self.canvas.clear_selection();
                // A read accepted for the previous session may never report
                // (its event is dropped as stale); drop the cache so the new
                // document reads its own managed images.
                self.images.clear();
                self.image_requests.clear();
                self.image_errors.clear();
                self.scheduler = SaveScheduler::new();
                self.scheduler.attach_dirty(self.now_ms(), self.needs_save);
                self.page = AppPage::Canvas;
                self.clear_nav_silently();
                self.apply_page_theme(cx);
                self.status = SharedString::from(format!(
                    "已打开：{}（修订 {}）",
                    document.name, document.session.revision
                ));
                // §4: one authoritative task read after the first open (restart
                // recovery read only; interrupted tasks are never resubmitted).
                self.tasks = None;
                self.task_operation_error = None;
                self.task_tasks_error = None;
                self.task_document_error = None;
                self.task_driver = TaskDriver::default();
                self.generation_config.reset();
                self.generation_intent = None;
                self.generation_picker = None;
                let _ = self.submit_task_command(EditorCommand::RefreshTasks);
                self.request_generation_config(true);
                self.record_recent_access(document.document_id, true);
            }
            BackendResult::GraphCopied { marker, count } => {
                cx.write_to_clipboard(ClipboardItem::new_string(marker.clone()));
                let confirmed = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_ref()
                    == Some(&marker);
                self.clipboard_marker = confirmed.then_some(marker);
                self.context_menu = None;
                self.focus_root(cx);
                self.show_project_feedback(if confirmed {
                    format!("已复制 {count} 个节点")
                } else {
                    String::from("无法写入系统剪贴板，请重试复制")
                });
            }
            BackendResult::GraphApplied {
                document,
                changed,
                affected,
            } => {
                if changed && matches!(label, "撤销" | "重做") {
                    self.text_editor = None;
                    self.canvas.clear_selection();
                    self.selected_connection = None;
                    self.context_menu = None;
                    self.add_menu_open = false;
                    self.focus_root(cx);
                    self.show_project_feedback(format!("已{label}"));
                }
                self.apply_session(&document);
                self.scene = Scene::from_document(&document);
                self.scene.viewport = self.canvas.viewport;
                self.canvas
                    .selection
                    .retain(|id| self.scene.node(id).is_some());
                if self
                    .selected_connection
                    .as_ref()
                    .is_some_and(|id| self.scene.connections.iter().all(|edge| &edge.id != id))
                {
                    self.selected_connection = None;
                }
                if label == "添加节点"
                    && let Some(id) = affected.first()
                {
                    self.canvas.select_only(id);
                }
                if changed && label == "粘贴节点" {
                    self.text_editor = None;
                    self.selected_connection = None;
                    self.canvas.selection = affected.clone();
                    self.focus_root(cx);
                    self.show_project_feedback(format!("已粘贴 {} 个节点", affected.len()));
                }
                if changed && label == "组成参考图文件夹" {
                    self.text_editor = None;
                    self.selected_connection = None;
                    self.canvas.selection = affected.clone();
                    self.context_menu = None;
                    self.focus_root(cx);
                    let count = affected
                        .first()
                        .and_then(|id| self.scene.node(id))
                        .map_or(0, |node| node.image_files.len());
                    self.show_project_feedback(format!("已将 {count} 张图片组成参考图文件夹"));
                }
                if changed && matches!(label, "前移参考图" | "后移参考图" | "移出参考图")
                {
                    self.focus_root(cx);
                    self.show_project_feedback(if label == "移出参考图" {
                        "已移出参考图"
                    } else {
                        "参考图顺序已更新"
                    });
                }
                if changed && label == "导入节点图片" {
                    self.text_editor = None;
                    self.selected_connection = None;
                    self.canvas.selection = affected.clone();
                    self.focus_root(cx);
                    self.show_project_feedback(format!("已导入 {} 张本地参考图", affected.len()));
                }
                if changed && label == "添加参考图" {
                    self.focus_root(cx);
                    let count = affected
                        .first()
                        .and_then(|id| self.scene.node(id))
                        .map_or(0, |node| node.image_files.len());
                    self.show_project_feedback(format!("参考图文件夹现有 {count} 张图片"));
                }
                // Only the latest submitted viewport request, with no newer
                // local touch, may move the saved snapshot.
                let adopted = self
                    .flow
                    .viewport_mut()
                    .apply_graph(request_id, document.persisted_viewport);
                let now = self.now_ms();
                // The flush/pan submit of already-counted local viewport edits
                // is not a new edit: its result must not clear a failed save
                // gate on its own. The touch at edit time re-armed it instead.
                if label != "平移画布" {
                    note_graph_changed(&mut self.scheduler, changed, now);
                }
                if label == "更新文本" && self.confirm_pending_text(request_id) {
                    self.status = SharedString::from("文本已保存");
                    if self.save_after_text {
                        self.save_after_text = false;
                        self.request_save(cx);
                    } else if self.flow.close_phase().is_waiting() {
                        self.request_close(cx);
                    } else {
                        self.drive_navigation(cx);
                    }
                } else if changed {
                    self.status = SharedString::from(format!(
                        "{label}已完成 · 修订 {} · 受影响 {} 个节点",
                        document.session.revision,
                        affected.len()
                    ));
                }
                if label == "平移画布" && !adopted && self.flow.viewport().dirty() {
                    self.status = SharedString::from(
                        "视口结果已忽略：有更新的本地位移/缩放待提交（不会被旧结果覆盖）",
                    );
                }
            }
            BackendResult::ImageLoaded { file_name, image } => {
                self.image_requests.remove(&file_name);
                self.image_errors.remove(&file_name);
                self.images.insert(file_name, image);
            }
            BackendResult::ImageFailed {
                file_name,
                code,
                message,
            } => {
                self.image_requests.remove(&file_name);
                self.image_errors
                    .insert(file_name.clone(), format!("{code} · {message}"));
                self.status =
                    SharedString::from(format!("图片读取失败：{file_name} · {code} · {message}"));
            }
            BackendResult::ModelConfigLoaded { config } => {
                let generation_accepted = self
                    .generation_config
                    .accept_config(request_id, config.clone());
                let mut accepted = false;
                if let Some(panel) = self.model_panel.as_mut()
                    && panel.accepts_config(request_id)
                {
                    // A refresh must never silently replace an existing draft:
                    // keep it and adopt only the fresh revision/snapshot.
                    let preserve = panel.should_preserve_on_reload();
                    panel.apply_config(config, preserve);
                    accepted = true;
                }
                if accepted {
                    self.sync_model_panel_status();
                }
                if generation_accepted {
                    self.drive_generation_intent(cx);
                }
                self.refresh_model_input_gates(cx);
            }
            BackendResult::ModelCatalogLoaded { catalog } => {
                let generation_accepted = self
                    .generation_config
                    .accept_catalog(request_id, catalog.clone());
                let mut accepted = false;
                if let Some(panel) = self.model_panel.as_mut()
                    && panel.accepts_catalog(request_id)
                {
                    panel.apply_catalog(catalog);
                    accepted = true;
                }
                if accepted {
                    self.sync_model_panel_status();
                }
                if generation_accepted {
                    self.drive_generation_intent(cx);
                }
                self.refresh_model_input_gates(cx);
            }
            BackendResult::ModelConfigSaved { saved } => {
                let mut applied = false;
                if let Some(panel) = self.model_panel.as_mut()
                    && panel.save_request == Some(request_id)
                {
                    panel.apply_saved(saved);
                    applied = true;
                }
                if applied {
                    // U14 does not return catalog/readiness; re-read U13.
                    self.request_model_config(cx);
                    self.request_generation_config(true);
                    self.sync_model_panel_status();
                }
                self.refresh_model_input_gates(cx);
            }
            BackendResult::TasksUpdated { update } => {
                self.apply_task_update(request_id, *update, cx);
                self.on_generation_tasks_updated(request_id, cx);
            }
            BackendResult::Saved { save } => self.on_save_result(request_id, save),
            BackendResult::Closed { document_id } => {
                let epoch = event
                    .resulting_epoch
                    .unwrap_or_else(|| event.session_epoch.saturating_add(1));
                self.retire_document(epoch);
                let action = self.nav.as_ref().map(|nav| nav.action);
                match action {
                    Some(NavAction::OsClose) => {
                        self.clear_nav_silently();
                        self.end_cleanup_with_teardown();
                        let handle = self.window_handle;
                        let _ = cx.update_window(handle, |_, window, _| window.remove_window());
                    }
                    Some(NavAction::New | NavAction::Open) => {
                        // The old session is confirmed closed; only now does
                        // the prepared candidate become current.
                        self.status = SharedString::from(format!(
                            "已关闭 {document_id}：正在采用已准备的候选画布…"
                        ));
                        self.adopt_candidate(cx);
                    }
                    Some(NavAction::Home) | None => {
                        self.status = SharedString::from(format!("已关闭 {document_id}"));
                    }
                }
            }
            BackendResult::CandidatePrepared {
                intent_id,
                candidate_id,
                document,
            } => {
                if self.orphan_candidates.remove(&intent_id) {
                    // The intent was cancelled while its candidate was being
                    // prepared; the late candidate is still ours to release and
                    // must never be displayed.
                    self.release_candidate(intent_id, candidate_id);
                    self.status = SharedString::from(
                        "候选画布在导航取消后到达：正在释放该自有候选（不显示）",
                    );
                } else {
                    let matching = self.nav.as_ref().is_some_and(|nav| {
                        nav.id == intent_id
                            && nav.phase == NavPhase::Preparing
                            && nav.source_epoch == self.document_epoch
                            && (nav.source_document_id.is_none()
                                || nav.source_document_id
                                    == self.flow.document_id().map(str::to_owned))
                    });
                    if matching {
                        if let Some(nav) = self.nav.as_mut() {
                            nav.candidate_id = Some(candidate_id);
                            nav.phase = NavPhase::WaitingClose;
                        }
                        if self.session_open
                            && self
                                .nav
                                .as_ref()
                                .and_then(|nav| nav.candidate_id.as_deref())
                                != self.flow.document_id()
                        {
                            self.status = SharedString::from(format!(
                                "候选画布“{}”已准备：保存并关闭当前画布后采用（失败保留当前画布）",
                                document.name
                            ));
                            self.request_close(cx);
                        } else {
                            self.adopt_candidate(cx);
                        }
                    } else {
                        // An old dialog/candidate from a superseded intent:
                        // release instead of leaking a live core session and
                        // drop the stale intent so it cannot wait forever.
                        self.release_candidate(intent_id, candidate_id);
                        if self.nav.as_ref().is_some_and(|nav| nav.id == intent_id) {
                            self.nav = None;
                        }
                        self.status = SharedString::from(
                            "过期或来源不符的候选画布已开始释放（当前画布未改动）",
                        );
                    }
                }
            }
            BackendResult::CandidateReleased {
                intent_id,
                candidate_id,
            } => {
                if self
                    .candidate_cleanup
                    .as_ref()
                    .is_some_and(|(id, candidate)| *id == intent_id && candidate == &candidate_id)
                {
                    self.candidate_cleanup = None;
                }
                self.status = SharedString::from("候选画布已释放（当前画布会话未改动）");
            }
            BackendResult::CurrentDocumentReused {
                intent_id,
                document_id,
            } => {
                self.flow.clear_opening(request_id);
                let owned = self.nav.as_ref().is_some_and(|nav| {
                    nav.id == intent_id
                        && nav.adopt_request == Some(request_id)
                        && nav.source_epoch == self.document_epoch
                        && self.flow.document_id() == Some(document_id.as_str())
                });
                if owned {
                    self.clear_nav_silently();
                    let changed_page = self.page != AppPage::Canvas;
                    self.page = AppPage::Canvas;
                    if changed_page {
                        self.apply_page_theme(cx);
                        self.focus_root(cx);
                    }
                    self.record_recent_access(document_id, true);
                    self.show_project_feedback("已回到当前画布");
                    self.status =
                        SharedString::from("已回到当前画布（保留当前编辑与自动保存副本）");
                }
            }
            BackendResult::GenerationBatchCreated { batch } => {
                let batch = *batch;
                let owned = self
                    .generation_intent
                    .as_ref()
                    .is_some_and(|intent| intent.batch_request == Some(request_id));
                if let Some(document) = batch.document.clone() {
                    self.merge_generation_document(request_id, &document);
                }
                if owned {
                    self.on_generation_batch_result(request_id, batch, cx);
                } else if let Some(error) = batch
                    .operation_error
                    .as_ref()
                    .or(batch.document_error.as_ref())
                {
                    // B1a-II return-fix (5): a stopped intent still merges the
                    // real node facts above, but the late partial error must not
                    // be hidden behind a generic "已合并" line. Keep the exact
                    // code/message, do not submit anything else.
                    let text = format!(
                        "生成未完成：建图部分失败：{} · {}（已合并真实节点事实，未继续提交）",
                        error.code, error.message
                    );
                    if self.problem.is_none() {
                        self.problem = Some(Problem {
                            text: SharedString::from(text.clone()),
                            retry_save: false,
                        });
                    }
                    self.status = SharedString::from(text);
                } else if batch.failed_row.is_some() {
                    self.status = SharedString::from(
                        "生成图步骤结果已合并（建图未全部完成，编排已停止，不继续提交）",
                    );
                } else {
                    self.status =
                        SharedString::from("生成图步骤结果已合并（编排已停止，不继续提交）");
                }
            }
            BackendResult::Failed { code, message } => {
                if matches!(label, "撤销" | "重做" | "添加参考图" | "导入节点图片") {
                    self.show_project_feedback(format!("{label}失败：{message}"));
                }
                if !config_event {
                    if self.export_waiting {
                        self.show_export_feedback(
                            "修改未能提交：保存文件已取消，内容保留，请重试",
                            true,
                        );
                    }
                    self.export_waiting = false;
                }
                if label == "保存文件" {
                    self.export_feedback = Some(FileFeedback {
                        message: SharedString::from(format!("保存文件失败：{code} · {message}")),
                        retry: true,
                        expires_at: None,
                    });
                }
                self.flow.clear_opening(request_id);
                let generation_config_failed = self.generation_config.note_failed(request_id);
                if generation_config_failed && self.generation_intent.is_some() {
                    self.pause_generation("图片模型配置/目录读取失败：生成未开始");
                }
                // B1a-II return-fix (2): a matching refresh/batch/U9 failure is
                // this intent's own terminal reply. Clear it and expose the
                // exact error; never leave `Creating` waiting forever.
                let generation_failure = self
                    .generation_intent
                    .as_ref()
                    .is_some_and(|intent| intent.owns_failure(request_id));
                if generation_failure {
                    self.pause_generation(&format!(
                        "生成步骤失败：{label} · {code} · {message}（未自动重试，剩余步骤已停止）"
                    ));
                }
                let mut panel_status = None;
                let mut reload_config = false;
                if let Some(panel) = self.model_panel.as_mut() {
                    if label == "读取模型配置" && panel.accepts_config(request_id) {
                        panel.note_config_failed(&code, &message);
                        panel_status = Some(panel.status.clone());
                    } else if label == "读取模型目录" && panel.accepts_catalog(request_id) {
                        panel.note_catalog_failed(&code, &message);
                        panel_status = Some(panel.status.clone());
                    } else if label == "保存模型配置" && panel.save_request == Some(request_id)
                    {
                        panel.note_save_failed(&code, &message);
                        panel_status = Some(panel.status.clone());
                        reload_config = code == "STORAGE_CONFLICT";
                    }
                }
                if reload_config {
                    self.request_model_config(cx);
                }
                if config_event {
                    self.refresh_model_input_gates(cx);
                }
                if label == "更新文本" {
                    self.fail_pending_text(request_id, &code, &message);
                } else if label == "关闭" {
                    if self.flow.note_close_failed(request_id) {
                        self.set_text_input_enabled(true, cx);
                        self.cancel_nav("关闭失败：导航与候选已取消（画布保留）");
                        self.problem = Some(Problem {
                            text: SharedString::from(format!(
                                "关闭失败：{code} · {message}（窗口保留，可重试）"
                            )),
                            retry_save: false,
                        });
                        self.status = SharedString::from(format!(
                            "关闭失败：{code} · {message}（窗口保留，编辑已恢复，草稿保留）"
                        ));
                    } else {
                        // Not the close that is currently finalizing: report,
                        // but do not unfreeze, clear the queued request or drop
                        // the OS-close intent.
                        self.status = SharedString::from(format!(
                            "关闭失败：{code} · {message}（不是当前关闭请求，状态未改动）"
                        ));
                    }
                } else if label == "准备画布候选"
                    && self.nav.as_ref().is_some_and(|nav| {
                        nav.phase == NavPhase::Preparing && nav.prepare_request == Some(request_id)
                    })
                {
                    self.cancel_nav("无法准备候选画布：当前画布与画面保留");
                    self.problem = Some(Problem {
                        text: SharedString::from(format!(
                            "无法准备候选画布：{code} · {message}（当前画布保留）"
                        )),
                        retry_save: false,
                    });
                } else if label == "采用画布候选"
                    && self
                        .nav
                        .as_ref()
                        .is_some_and(|nav| nav.adopt_request == Some(request_id))
                {
                    self.cancel_nav("采用候选失败：画布会话为空，可重新新建或打开");
                    self.problem = Some(Problem {
                        text: SharedString::from(format!(
                            "采用候选失败：{code} · {message}（未显示假画布）"
                        )),
                        retry_save: false,
                    });
                } else if label == "释放画布候选" {
                    let cleanup = self.candidate_cleanup.clone();
                    if let Some((intent_id, candidate_id)) = cleanup {
                        self.problem = Some(Problem {
                            text: SharedString::from(format!(
                                "候选画布释放失败：{code} · {message}（清理责任保留，可重试）"
                            )),
                            retry_save: false,
                        });
                        self.candidate_cleanup = Some((intent_id, candidate_id));
                    }
                } else if label == "移动节点组" {
                    // The scene is never moved optimistically, so a failed batch
                    // leaves the whole frozen group at its original positions.
                    self.status = SharedString::from(format!(
                        "{label}失败：{code} · {message}（整组保持原位，未部分移动）"
                    ));
                } else if generation_failure {
                    // `pause_generation` above already exposed the exact
                    // failure and cleared the intent; keep that text.
                } else {
                    self.status = SharedString::from(format!("{label}失败：{code} · {message}"));
                }
                if panel_status.is_some() {
                    self.sync_model_panel_status();
                }
            }
        }
        self.maybe_close(cx);
        self.drive_navigation(cx);
    }

    fn retire_document(&mut self, epoch: u64) {
        self.flow.note_closed(epoch);
        self.document_epoch += 1;
        self.save_after_text = false;
        self.text_editor = None;
        self.session_open = false;
        self.document_name.clear();
        self.scene = Scene::empty(self.canvas.viewport);
        self.canvas.clear_selection();
        self.images.clear();
        self.image_requests.clear();
        self.image_errors.clear();
        self.needs_save = false;
        self.save_warning = false;
        self.revision = None;
        self.history_depths = (0, 0);
        self.graph_action_intent = None;
        self.graph_action_request = None;
        self.clipboard_marker = None;
        self.scheduler = SaveScheduler::new();
        self.scheduler.attach_dirty(self.now_ms(), false);
        self.discard_armed = false;
        self.tasks = None;
        self.task_operation_error = None;
        self.task_tasks_error = None;
        self.task_document_error = None;
        self.task_driver = TaskDriver::default();
        self.generation_config.reset();
        self.generation_intent = None;
        self.generation_picker = None;
    }

    fn apply_session(&mut self, document: &DocumentView) {
        self.revision = Some(document.session.revision);
        self.needs_save = document.session.needs_save;
        self.save_warning = document.session.save_warning;
        self.history_depths = (document.session.undo_depth, document.session.redo_depth);
    }

    fn history_available(&self) -> bool {
        self.session_open
            && self.page == AppPage::Canvas
            && !self.frozen_for_close()
            && !self.dialog_open
            && self.nav.is_none()
            && !self.export_waiting
            && self.export_request.is_none()
            && self.generation_intent.is_none()
            && !self.tasks.as_ref().is_some_and(|tasks| {
                tasks.iter().any(|task| {
                    matches!(task.state, TaskStateView::Queued | TaskStateView::Running)
                        || task.repair_required
                        || task.durability_warning
                })
            })
    }

    fn request_graph_history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if !self.history_available()
            || self.graph_action_request.is_some()
            || self.graph_action_intent.is_some()
            || self.canvas.drag.is_active()
        {
            self.show_project_feedback("请先完成当前输入、生成或文件操作，再撤销／重做");
            cx.notify();
            return;
        }
        let (dirty, composing) = self.text_protection(cx);
        if composing || (redo && dirty) {
            self.show_project_feedback("请先完成输入法组合并应用文本，再重做或撤销");
            cx.notify();
            return;
        }
        self.graph_action_intent = Some(GraphAction::History { redo });
        self.drive_graph_action(cx);
        cx.notify();
    }

    fn request_graph_clipboard(&mut self, paste: bool, cx: &mut Context<Self>) {
        if !self.history_available()
            || self.graph_action_request.is_some()
            || self.graph_action_intent.is_some()
            || self.canvas.drag.is_active()
        {
            self.show_project_feedback("请先完成当前画布操作，再复制或粘贴");
            cx.notify();
            return;
        }
        if self.text_protection(cx).1 {
            self.show_project_feedback("请先完成输入法组合，再复制或粘贴节点");
            cx.notify();
            return;
        }
        let action = if paste {
            let Some(marker) = self.clipboard_marker.clone() else {
                return;
            };
            if cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .as_ref()
                != Some(&marker)
            {
                self.clipboard_marker = None;
                self.show_project_feedback("剪贴板内容已更改，请重新复制节点");
                cx.notify();
                return;
            }
            GraphAction::Paste {
                marker,
                at: self.clipboard_target,
            }
        } else {
            if self.canvas.selection.is_empty() {
                return;
            }
            GraphAction::Copy {
                nodes: self.canvas.selection.clone(),
            }
        };
        self.graph_action_intent = Some(action);
        self.drive_graph_action(cx);
        cx.notify();
    }

    fn request_group_images(&mut self, cx: &mut Context<Self>) {
        if !can_group_images(&self.scene, &self.canvas.selection) {
            self.show_project_feedback("请选中至少 2 张不同的已生成或已导入图片");
        } else if !self.history_available()
            || self.graph_action_request.is_some()
            || self.graph_action_intent.is_some()
            || self.canvas.drag.is_active()
        {
            self.show_project_feedback("请先完成当前输入、生成或文件操作，再组成文件夹");
        } else if self.text_protection(cx).1 {
            self.show_project_feedback("请先完成输入法组合，再组成文件夹");
        } else {
            self.graph_action_intent = Some(GraphAction::Group {
                nodes: self.canvas.selection.clone(),
            });
            self.drive_graph_action(cx);
        }
        cx.notify();
    }

    fn request_folder_image(
        &mut self,
        node: String,
        expected_files: Vec<String>,
        index: usize,
        action: FolderImageAction,
        cx: &mut Context<Self>,
    ) {
        if !self.history_available()
            || self.graph_action_request.is_some()
            || self.graph_action_intent.is_some()
            || self.canvas.drag.is_active()
        {
            self.show_project_feedback("请先完成当前输入、生成或文件操作，再编辑参考图");
        } else if self.text_protection(cx).1 {
            self.show_project_feedback("请先完成输入法组合，再编辑参考图");
        } else if !self.scene.node(&node).is_some_and(|folder| {
            folder.type_key == "reference-folder"
                && folder.image_files == expected_files
                && index < folder.image_files.len()
        }) {
            self.show_project_feedback("参考图列表已更改，请按当前列表重新操作");
        } else {
            self.graph_action_intent = Some(GraphAction::FolderImage {
                node,
                expected_files,
                index,
                action,
            });
            self.drive_graph_action(cx);
        }
        cx.notify();
    }

    fn request_folder_import(
        &mut self,
        node: String,
        expected_files: Vec<String>,
        sources: Option<Vec<PathBuf>>,
        cx: &mut Context<Self>,
    ) {
        self.request_node_images(
            ImageImportTarget::Folder {
                node,
                expected_files,
            },
            sources,
            cx,
        );
    }

    fn request_node_images(
        &mut self,
        target: ImageImportTarget,
        sources: Option<Vec<PathBuf>>,
        cx: &mut Context<Self>,
    ) {
        let current = self.scene.node(target.node());
        let matches = match (&target, current) {
            (ImageImportTarget::Folder { expected_files, .. }, Some(node)) => {
                node.type_key == "reference-folder" && node.image_files == *expected_files
            }
            (ImageImportTarget::Image { expected_file, .. }, Some(node)) => {
                node.type_key == "image"
                    && node.image_file == *expected_file
                    && !matches!(
                        node.generation_status.as_deref(),
                        Some("queued" | "generating")
                    )
            }
            _ => false,
        };
        if !self.history_available()
            || self.graph_action_request.is_some()
            || self.graph_action_intent.is_some()
            || self.canvas.drag.is_active()
        {
            self.show_project_feedback("请先完成当前输入、生成或文件操作，再导入图片");
        } else if self.text_protection(cx).1 {
            self.show_project_feedback("请先完成输入法组合，再导入图片");
        } else if !matches {
            self.show_project_feedback("目标图片或参考图列表已变化，请重新选择图片");
        } else if matches!(&target,ImageImportTarget::Folder {expected_files,..} if expected_files.len() >= MAX_FOLDER_IMAGES)
        {
            self.show_project_feedback("已达到 50 张上限");
        } else {
            self.graph_action_intent = Some(GraphAction::ImportImages { target, sources });
            self.drive_graph_action(cx);
        }
        cx.notify();
    }

    fn pick_node_images(&mut self, target: ImageImportTarget, cx: &mut Context<Self>) {
        self.dialog_open = true;
        let epoch = self.document_epoch;
        let document_id = self.flow.document_id().map(str::to_owned);
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            // GPUI maps prompt to the native confirmation button, not a title.
            prompt: Some(SharedString::from("导入图片")),
        });
        self._dialog_task = Some(cx.spawn(async move |this, cx| {
            let outcome = receiver.await;
            let _ = this.update(cx, |editor, cx| {
                editor.dialog_open = false;
                if editor.document_epoch != epoch
                    || editor.flow.document_id().map(str::to_owned) != document_id
                {
                    editor.show_project_feedback("画布已变化：本次图片导入已取消");
                } else {
                    editor.focus_root(cx);
                    match outcome {
                        Ok(Ok(Some(paths))) if !paths.is_empty() => {
                            editor.request_node_images(target, Some(paths), cx)
                        }
                        Ok(Ok(_)) => editor.show_project_feedback("已取消导入图片"),
                        Ok(Err(_)) | Err(_) => {
                            editor.show_project_feedback("无法打开图片选择窗口，请重试")
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn drop_folder_images(
        &mut self,
        node: String,
        expected_files: Vec<String>,
        paths: &ExternalPaths,
        cx: &mut Context<Self>,
    ) {
        let mut sources: Vec<_> = paths
            .0
            .iter()
            .filter(|path| is_importable_image(path))
            .take(MAX_FOLDER_IMAGES + 1)
            .cloned()
            .collect();
        if sources.is_empty() {
            self.show_project_feedback("支持拖入 PNG、JPG、JPEG、WEBP 图片");
            cx.notify();
            return;
        }
        if sources.len() > MAX_FOLDER_IMAGES {
            sources.truncate(MAX_FOLDER_IMAGES);
            self.show_project_feedback("本次将导入前 50 张图片");
        }
        self.request_folder_import(node, expected_files, Some(sources), cx);
    }

    fn drive_graph_action(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.graph_action_intent.clone() else {
            return;
        };
        if !self.history_available() {
            self.graph_action_intent = None;
            return;
        }
        let (dirty, composing) = self.text_protection(cx);
        if composing {
            self.graph_action_intent = None;
            return;
        }
        if self.text_pending() {
            return;
        }
        if dirty {
            if !self.commit_text(cx) {
                self.graph_action_intent = None;
            }
            return;
        }
        if self.flow.in_flight_current() > 0 {
            return;
        }
        self.graph_action_intent = None;
        let command = match action {
            GraphAction::History { redo } => EditorCommand::MoveGraphHistory { redo },
            GraphAction::Copy { nodes } => EditorCommand::CopyNodes { nodes },
            GraphAction::Group { nodes } => EditorCommand::GroupImages { nodes },
            GraphAction::ImportImages {
                target,
                sources: Some(sources),
            } => match target {
                ImageImportTarget::Folder {
                    node,
                    expected_files,
                } => EditorCommand::ImportFolderImages {
                    node,
                    expected_files,
                    sources,
                },
                ImageImportTarget::Image {
                    node,
                    expected_file,
                } => EditorCommand::ImportImageNode {
                    node,
                    expected_file,
                    sources,
                },
            },
            GraphAction::ImportImages {
                target,
                sources: None,
            } => {
                self.pick_node_images(target, cx);
                return;
            }
            GraphAction::FolderImage {
                node,
                expected_files,
                index,
                action,
            } => EditorCommand::EditFolderImage {
                node,
                expected_files,
                index,
                action,
            },
            GraphAction::Paste { marker, at } => {
                if cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_ref()
                    != Some(&marker)
                {
                    self.clipboard_marker = None;
                    self.show_project_feedback("剪贴板内容已更改，请重新复制节点");
                    return;
                }
                EditorCommand::PasteNodes { marker, at }
            }
        };
        if let Some(request) = self.submit(command) {
            self.graph_action_request = Some(request);
            self.set_text_input_enabled(false, cx);
        }
    }

    fn on_save_result(&mut self, request_id: u64, save: SaveView) {
        let Some(pending) = self.flow.take_save_result(request_id) else {
            self.status = SharedString::from("收到过期或无关的保存结果，已忽略（不清理当前保存）");
            return;
        };
        let now = self.now_ms();
        let saved_viewport = pending.target;
        match save {
            SaveView::Confirmed {
                revision,
                needs_save,
                save_warning,
            } => {
                self.revision = Some(revision);
                self.needs_save = needs_save;
                self.save_warning = save_warning;
                let adopted = self
                    .flow
                    .viewport_mut()
                    .apply_save(pending.viewport_epoch, saved_viewport);
                self.scheduler.note_save_confirmed(pending.ticket, now);
                if self
                    .problem
                    .as_ref()
                    .is_some_and(|problem| problem.retry_save)
                {
                    self.problem = None;
                }
                self.status = SharedString::from(format!("已保存 · 修订 {revision}"));
                if !adopted && self.flow.viewport().dirty() {
                    self.status =
                        SharedString::from(format!("已保存 · 修订 {revision}（视口有更新待提交）"));
                }
                if self.save_warning && self.flow.cancel_waiting() {
                    self.status = SharedString::from("关闭被保留：存在保存告警，请先重试保存");
                }
            }
            SaveView::UnknownDurability {
                revision,
                needs_save,
                save_warning,
                message,
            } => {
                self.revision = Some(revision);
                self.needs_save = needs_save;
                self.save_warning = save_warning;
                let adopted = self
                    .flow
                    .viewport_mut()
                    .apply_save(pending.viewport_epoch, saved_viewport);
                self.scheduler.note_save_unknown(pending.ticket, now);
                self.problem = Some(Problem {
                    text: SharedString::from(format!(
                        "已写入但持久性未知 · 修订 {revision}：{message}。请重试保存或显式放弃"
                    )),
                    retry_save: true,
                });
                if self.flow.cancel_waiting() {
                    if !self
                        .nav
                        .as_ref()
                        .is_some_and(|nav| nav.action == NavAction::Home)
                    {
                        self.cancel_nav("保存持久性未知：关闭/换图已取消（画布保留，可重试保存）");
                    }
                    self.status =
                        SharedString::from("已保存但持久性未知：关闭被保留，请重试保存或显式放弃");
                } else {
                    self.status = SharedString::from(format!(
                        "已保存 · 修订 {revision}，但持久性未知：{message}"
                    ));
                }
                if !adopted && self.flow.viewport().dirty() {
                    self.status = SharedString::from(format!(
                        "已写入但持久性未知 · 修订 {revision}（视口有更新待提交）：{message}"
                    ));
                }
            }
            SaveView::Stale {
                saved_revision,
                current_revision,
                needs_save,
                save_warning,
                warning,
            } => {
                self.revision = Some(current_revision);
                self.needs_save = needs_save;
                self.save_warning = save_warning;
                self.scheduler.note_save_stale(pending.ticket, now);
                self.status = SharedString::from(format!(
                    "已保存修订 {saved_revision}，当前修订 {current_revision}：将立即跟进保存{}",
                    warning.map_or(String::new(), |warning| format!("（{warning}）"))
                ));
            }
            SaveView::Failed {
                attempted_revision,
                needs_save,
                save_warning,
                code,
                message,
                target_replaced,
            } => {
                self.revision = Some(attempted_revision);
                self.needs_save = needs_save;
                self.save_warning = save_warning;
                self.scheduler.note_save_failed(pending.ticket);
                self.flow.cancel_waiting();
                if !self
                    .nav
                    .as_ref()
                    .is_some_and(|nav| nav.action == NavAction::Home)
                {
                    self.cancel_nav("保存失败：关闭/换图已取消（画布保留，可重试保存）");
                }
                self.problem = Some(Problem {
                    text: SharedString::from(format!(
                        "保存失败：{code} · {message}{}",
                        if target_replaced {
                            "（目标文件已被替换，耐久性未知）"
                        } else {
                            ""
                        }
                    )),
                    retry_save: true,
                });
                self.status = SharedString::from(format!(
                    "保存失败：{code} · {message}{}",
                    if target_replaced {
                        "（目标文件已被替换，耐久性未知）"
                    } else {
                        ""
                    }
                ));
            }
        }
    }

    fn start_document_command(&mut self, command: EditorCommand) -> bool {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：打开/新建未执行");
            return false;
        }
        if self.session_open || self.flow.opening_request().is_some() {
            self.status =
                SharedString::from("已有画布正在打开或编辑：先保存并关闭再切换（避免孤立会话）");
            return false;
        }
        match self.backend.submit(command) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                self.flow.begin_opening(request_id);
                self.status = SharedString::from("正在打开画布：等待核心确认");
                true
            }
            Err(BackendError::NotConnected) => {
                self.status = SharedString::from("后端未接入：未执行打开/新建");
                false
            }
            Err(BackendError::Rejected { code, message }) => {
                self.status = SharedString::from(format!("无法打开画布：{code} · {message}"));
                false
            }
        }
    }

    /// Shared open dialog. A picked file either imports directly (no session)
    /// or is held until the close gate confirms Closed; cancel/failure keeps
    /// the current canvas and clears the intent.
    fn prompt_for_document(&mut self, cx: &mut Context<Self>) {
        if self.recent_projects.delete_unconfirmed.is_some() {
            self.cancel_nav("请先确认上一次删除状态，再打开项目文件");
            self.show_project_feedback("请先确认上一次删除状态，再打开项目文件");
            cx.notify();
            return;
        }
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：打开未执行");
            self.cancel_nav("打开未执行：画布保留");
            return;
        }
        if self.dialog_open {
            self.status = SharedString::from("打开对话框已打开，忽略重复点击");
            return;
        }
        let Some(intent_id) = self.nav_id() else {
            return;
        };
        if self
            .nav
            .as_ref()
            .is_some_and(|nav| nav.action != NavAction::Open || nav.phase != NavPhase::PickingFile)
        {
            return;
        }
        self.dialog_open = true;
        self.status = SharedString::from("打开对话框已打开…");
        let epoch = self.document_epoch;

        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from(
                "选择要打开的画布（.drawcanvas / .json）",
            )),
        });
        self._dialog_task = Some(cx.spawn(async move |this, cx| {
            let outcome = receiver.await;
            let _ = this.update(cx, |editor, cx| {
                editor.dialog_open = false;
                // Only this exact dialog and source session may act; an old
                // dialog can never trigger a second operation (§6.1).
                let owned = editor.document_epoch == epoch
                    && editor.nav.as_ref().is_some_and(|nav| {
                        nav.id == intent_id && nav.phase == NavPhase::PickingFile
                    });
                if !owned {
                    editor.status = SharedString::from("画布或导航已变化：本次选择的打开已取消");
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                        Some(source) => editor.prepare_open_candidate(source, cx),
                        None => {
                            editor.cancel_nav("已取消（未执行打开，当前画布保留）");
                        }
                    },
                    Ok(Ok(None)) => {
                        editor.cancel_nav("已取消（未执行打开，当前画布保留）");
                    }
                    Ok(Err(error)) => {
                        editor.cancel_nav("无法打开文件对话框：未执行打开");
                        editor.problem = Some(Problem {
                            text: SharedString::from(format!("无法打开文件对话框：{error}")),
                            retry_save: false,
                        });
                    }
                    Err(_) => {
                        editor.cancel_nav("对话框通道已关闭：未执行打开");
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A picked file starts candidate preparation; the current document is not
    /// closed and no core import is committed to the UI yet.
    fn prepare_open_candidate(&mut self, source: PathBuf, cx: &mut Context<Self>) {
        let Some(intent_id) = self.nav_id() else {
            return;
        };
        if let Some(nav) = self.nav.as_mut() {
            nav.phase = NavPhase::Preparing;
            nav.source_path = Some(source.clone());
        }
        self.status =
            SharedString::from("已选择文件：正在后台准备候选画布（坏文件不会关闭当前画布）");
        match self.backend.submit(EditorCommand::PrepareDocument {
            intent_id,
            source: super::commands::PrepareSource::Import { source },
        }) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                if let Some(nav) = self.nav.as_mut() {
                    nav.prepare_request = Some(request_id);
                }
            }
            Err(BackendError::NotConnected) => {
                self.status = SharedString::from("后端未接入：打开未执行");
                self.cancel_nav("打开未执行：画布保留");
            }
            Err(BackendError::Rejected { code, message }) => {
                self.status = SharedString::from(format!("无法打开：{code} · {message}"));
                self.cancel_nav("打开未执行：画布保留");
            }
        }
        cx.notify();
    }

    /// Home card: same id means the same live session (no open_document);
    /// a known closed id is reopened through the core open path.
    fn open_home_recent(&mut self, cx: &mut Context<Self>) {
        // Defensive consistency with every other path that hides the model
        // inputs: preedit must never be dropped by a page switch. The normal
        // path has no live composition on Home, so this keeps it reachable.
        if self.refuse_hidden_model_input(cx, "继续编辑") {
            cx.notify();
            return;
        }
        if self.session_open {
            if let Some(id) = self.flow.document_id() {
                self.record_recent_access(id.to_owned(), true);
            }
            self.page = AppPage::Canvas;
            self.apply_page_theme(cx);
            self.focus_root(cx);
            self.status = SharedString::from("已回到当前画布（同一会话，未重新打开文档）");
        } else {
            self.reopen_last();
        }
        cx.notify();
    }

    /// Kept for the home recent-project entry once the core list API lands.
    #[allow(dead_code)]
    fn reopen_last(&mut self) {
        if self.session_open || self.flow.opening_request().is_some() {
            self.status = SharedString::from("已有打开的画布：先保存并关闭，再重开");
            return;
        }
        if self.candidate_cleanup.is_some() {
            self.status = SharedString::from(
                "候选画布尚未释放：重开未开始（先在提示条“重试释放候选”，匹配释放完成后再操作）",
            );
            return;
        }
        match self.last_document_id.clone() {
            Some(document_id) => {
                self.start_document_command(EditorCommand::OpenDocument { document_id });
            }
            None => {
                self.status = SharedString::from("还没有可重开的文档（新建/导入成功后才会有）");
            }
        }
    }

    fn add_minimal_node(&mut self, node_type: &'static str) {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：添加节点未执行");
            return;
        }
        if !self.session_open {
            self.status = SharedString::from("先新建或打开画布，再添加节点");
            return;
        }
        let at = self.image_import_point();
        self.submit(EditorCommand::AddNode {
            node_type: String::from(node_type),
            x: f64::from(at.x),
            y: f64::from(at.y),
        });
    }

    fn delete_selection(&mut self) {
        // React `deleteSelectionOrConnection`: a selected edge wins over nodes.
        if let Some(connection_id) = self.selected_connection.clone() {
            if self
                .submit(EditorCommand::Disconnect { connection_id })
                .is_some()
            {
                self.selected_connection = None;
            }
            return;
        }
        if self.canvas.selection.is_empty() {
            self.status = SharedString::from("没有选中的节点或连线");
            return;
        }
        let nodes = self.canvas.selection.clone();
        self.submit(EditorCommand::DeleteNodes { nodes });
    }

    fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：等待核心确认");
            return;
        }
        if let Some(reason) = self.model_close_blocker(cx) {
            self.cancel_nav("模型配置有待处理：关闭未发出（画布保留）");
            self.refuse_close_for_models(reason);
            cx.notify();
            return;
        }
        let composing = self
            .text_editor
            .as_ref()
            .is_some_and(|editor| editor.input.read(cx).edits().1);
        if composing {
            self.cancel_nav("输入法组合中：关闭已取消，请先上屏（窗口保留）");
            self.flow.cancel_waiting();
            self.status = SharedString::from("输入法组合中：关闭已取消，请先上屏（窗口保留）");
            return;
        }
        if self.text_pending() {
            // text_pending only waits; it must not clear the intent (§6.1).
            self.flow.begin_waiting();
            self.status = SharedString::from("文本提交中：确认后才能关闭");
            return;
        }
        if self.commit_text(cx) {
            self.flow.begin_waiting();
            self.status = SharedString::from("关闭前提交文本：确认后将继续保存并关闭");
            return;
        }
        if !self.session_open {
            self.cancel_nav("还没有打开画布：无需关闭");
            self.status = SharedString::from("还没有打开画布：无需关闭");
            return;
        }
        // A local viewport change has not entered the core revision yet; submit
        // it first, otherwise a clean session would let close drop the viewport.
        if self.flow.viewport().dirty() {
            self.flow.begin_waiting();
            self.scheduler.request_close();
            self.scheduler.request_retry();
            if self.flush_viewport() {
                self.status = SharedString::from("关闭前提交视口：确认后会先保存再关闭");
            } else {
                self.cancel_nav("视口提交失败：关闭已取消（画布保留）");
                self.flow.cancel_waiting();
            }
            return;
        }
        match self
            .scheduler
            .close_decision(self.needs_save, self.save_warning)
        {
            CloseDecision::Ready => {
                // The core session may look clean while graph/save commands are
                // still queued; the gate (in-flight, viewport, draft) decides
                // whether the close can be queued now.
                self.flow.begin_waiting();
                self.maybe_close(cx);
            }
            CloseDecision::Busy => {
                self.flow.begin_waiting();
                self.status = SharedString::from("正在保存：确认保存后会自动关闭");
            }
            CloseDecision::Flush => {
                self.flow.begin_waiting();
                self.scheduler.request_close();
                self.scheduler.request_retry();
                self.save_now();
                if self.flow.pending_save().is_some() {
                    self.status = SharedString::from("关闭前保存中：确认保存后会自动关闭");
                }
            }
            CloseDecision::ResolveWarning => {
                self.cancel_nav("存在保存告警：关闭已取消（画布保留）");
                self.discard_armed = false;
                self.status =
                    SharedString::from("存在保存告警：可重试保存，或点“放弃并关闭”后再次确认丢弃");
            }
        }
    }

    /// Shows/hides the minimal model configuration panel (M2).
    ///
    /// Hiding keeps the same panel, form inputs, drafts and durability warning;
    /// only an explicit discard clears drafts. Nothing is destroyed here, so a
    /// late config result can never apply to a replaced panel.
    fn toggle_model_panel(&mut self, cx: &mut Context<Self>) {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：模型配置未打开");
            return;
        }
        match self.model_panel.as_ref() {
            None => {
                self.model_panel = Some(ModelPanel::new());
                self.model_panel_hidden = false;
                self.config_scope.begin_panel();
                self.request_model_config(cx);
                self.request_model_catalog(cx);
                self.sync_model_panel_status();
            }
            Some(_) if self.model_panel_hidden => {
                self.model_panel_hidden = false;
                self.status = SharedString::from("模型配置面板已恢复（草稿/表单/告警保留）");
            }
            Some(_) => {
                self.model_panel_hidden = true;
                // The panel inputs are removed from the tree while hidden; put
                // focus back on the root so keys never land in an invisible
                // field. Drafts/composition state stay in the kept entities.
                self.focus_root(cx);
                self.status =
                    SharedString::from("模型配置面板已隐藏（草稿/表单/告警保留，再点“模型…”继续）");
            }
        }
        cx.notify();
    }

    /// Moves keyboard focus back to the editor root scope.
    fn focus_root(&self, cx: &mut Context<Self>) {
        let handle = self.window_handle;
        let focus = self.focus.clone();
        let _ = cx.update_window(handle, move |_, window, cx| window.focus(&focus, cx));
    }

    /// One model-config command, accounted in its own scope: no document flow
    /// count, ticket or session generation is touched.
    fn submit_config(&mut self, command: EditorCommand, kind: ConfigRequestKind) -> Option<u64> {
        if self.frozen_for_close() && Self::is_mutable_command(&command) {
            self.status =
                SharedString::from("关闭已进入最终阶段：模型配置写入未执行（窗口等待核心确认）");
            return None;
        }
        let label = command.label();
        match self.backend.submit(command) {
            Ok(request_id) => {
                self.config_scope.note_request(request_id, kind);
                Some(request_id)
            }
            Err(BackendError::NotConnected) => {
                self.status =
                    SharedString::from(format!("后端未接入：{label}未执行（不显示假成功）"));
                None
            }
            Err(BackendError::Rejected { code, message }) => {
                self.status = SharedString::from(format!("{label}失败：{code} · {message}"));
                None
            }
        }
    }

    fn request_model_config(&mut self, cx: &mut Context<Self>) {
        if self.model_panel.is_none() {
            return;
        }
        let Some(request_id) =
            self.submit_config(EditorCommand::GetModelConfig, ConfigRequestKind::Config)
        else {
            return;
        };
        if let Some(panel) = &mut self.model_panel {
            panel.note_config_requested(request_id);
        }
        self.set_model_inputs_enabled(false, cx);
        self.sync_model_panel_status();
    }

    fn request_model_catalog(&mut self, cx: &mut Context<Self>) {
        if self.model_panel.is_none() {
            return;
        }
        let Some(request_id) =
            self.submit_config(EditorCommand::GetModelCatalog, ConfigRequestKind::Catalog)
        else {
            return;
        };
        if let Some(panel) = &mut self.model_panel {
            panel.note_catalog_requested(request_id);
        }
        self.set_model_inputs_enabled(false, cx);
        self.sync_model_panel_status();
    }

    fn sync_model_panel_status(&mut self) {
        if let Some(panel) = &self.model_panel {
            self.status = SharedString::from(panel.status.clone());
        }
    }

    /// True for every model-config result/label; such events never enter the
    /// document flow's release/count path.
    fn is_config_event(event: &BackendEvent) -> bool {
        matches!(
            event.result,
            BackendResult::ModelConfigLoaded { .. }
                | BackendResult::ModelCatalogLoaded { .. }
                | BackendResult::ModelConfigSaved { .. }
        ) || matches!(
            event.label,
            "读取模型配置" | "读取模型目录" | "保存模型配置"
        )
    }

    /// Any panel input currently composing (preedit must not be submitted).
    fn model_panel_composing(&self, cx: &App) -> bool {
        self.provider_form.as_ref().is_some_and(|inputs| {
            inputs.provider_id.read(cx).edits().1
                || inputs.display_name.read(cx).edits().1
                || inputs.base_url.read(cx).edits().1
        }) || self.model_form.as_ref().is_some_and(|inputs| {
            inputs.remote_model_id.read(cx).edits().1 || inputs.display_name.read(cx).edits().1
        })
    }

    /// Disables every panel input while a read/write is in flight (or the close
    /// is finalizing); structural read-only fields stay read-only when enabled.
    fn set_model_inputs_enabled(&self, enabled: bool, cx: &mut Context<Self>) {
        if let Some(inputs) = &self.provider_form {
            let form = self
                .model_panel
                .as_ref()
                .and_then(|panel| panel.provider_form.as_ref());
            let identity_locked = form.is_some_and(|form| form.editing.is_some());
            let fixed_base = form.is_some_and(|form| {
                self.model_panel.as_ref().is_some_and(|panel| {
                    panel.catalog().is_some_and(|catalog| {
                        catalog.adapters.iter().any(|adapter| {
                            adapter.adapter_id == form.adapter_id
                                && adapter.fixed_base_url.is_some()
                        })
                    })
                })
            });
            inputs.provider_id.update(cx, |input, cx| {
                input.set_disabled(!enabled || identity_locked, cx)
            });
            inputs
                .display_name
                .update(cx, |input, cx| input.set_disabled(!enabled, cx));
            inputs.base_url.update(cx, |input, cx| {
                input.set_disabled(!enabled || fixed_base, cx)
            });
        }
        if let Some(inputs) = &self.model_form {
            let identity_locked = self
                .model_panel
                .as_ref()
                .and_then(|panel| panel.model_form.as_ref())
                .is_some_and(|form| form.editing.is_some());
            inputs.remote_model_id.update(cx, |input, cx| {
                input.set_disabled(!enabled || identity_locked, cx)
            });
            inputs
                .display_name
                .update(cx, |input, cx| input.set_disabled(!enabled, cx));
        }
    }

    /// Re-enables the panel inputs only when the shared gate allows editing.
    fn refresh_model_input_gates(&self, cx: &mut Context<Self>) {
        let enabled = self
            .model_panel
            .as_ref()
            .is_some_and(|panel| !panel.edits_blocked())
            && !self.frozen_for_close();
        self.set_model_inputs_enabled(enabled, cx);
    }

    /// Why a close must keep the window for model configuration, if anything.
    fn model_close_blocker(&self, cx: &App) -> Option<&'static str> {
        let panel = self.model_panel.as_ref()?;
        if self.model_panel_composing(cx) {
            return Some("模型配置输入法组合中：先上屏，窗口保留");
        }
        if panel.provider_form.is_some() || panel.model_form.is_some() {
            return Some("模型配置有未应用的表单：先确定或取消，窗口保留");
        }
        if panel.saving || self.config_scope.has_pending_write() {
            return Some("模型配置正在保存：确认后窗口才会关闭");
        }
        if panel.dirty {
            return Some("模型配置有未保存修改：保存或显式放弃后再关闭");
        }
        if panel.durability_warning && !panel.warning_acknowledged() {
            return Some("模型配置耐久性告警未确认：重新保存或显式知晓后再关闭");
        }
        None
    }

    /// Shows the panel (so the user can resolve the blocker) and reports why the
    /// close did not start.
    fn refuse_close_for_models(&mut self, reason: &str) {
        self.model_panel_hidden = false;
        self.flow.cancel_waiting();
        self.status = SharedString::from(format!("{reason}（关闭未发出）"));
    }

    fn open_provider_form(
        &mut self,
        provider_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model_panel.is_none() || self.frozen_for_close() {
            return;
        }
        if self
            .model_panel
            .as_ref()
            .is_some_and(ModelPanel::edits_blocked)
        {
            self.status = SharedString::from("模型配置正在读取/保存：请等完成后再编辑");
            return;
        }
        let existing = provider_id.as_deref().and_then(|id| {
            self.model_panel
                .as_ref()?
                .providers
                .iter()
                .find(|provider| provider.provider_id == id)
                .cloned()
        });
        let default_adapter = self
            .model_panel
            .as_ref()
            .and_then(|panel| panel.catalog())
            .and_then(|catalog| catalog.adapters.first())
            .map(|adapter| adapter.adapter_id.clone())
            .unwrap_or_default();
        let adapter = existing
            .as_ref()
            .map(|provider| provider.adapter_id.clone())
            .unwrap_or(default_adapter);
        let fixed = self.model_panel.as_ref().and_then(|panel| {
            panel.catalog().and_then(|catalog| {
                catalog
                    .adapters
                    .iter()
                    .find(|candidate| candidate.adapter_id == adapter)
                    .and_then(|candidate| candidate.fixed_base_url.clone())
            })
        });
        let base_url = fixed.clone().or_else(|| {
            existing
                .as_ref()
                .map(|provider| provider.base_url.clone())
                .filter(|base| !base.is_empty())
        });
        let display_name = existing
            .as_ref()
            .map(|provider| provider.display_name.clone())
            .unwrap_or_default();
        let enabled = existing.as_ref().is_none_or(|provider| provider.enabled);
        let editing = provider_id.clone();
        let id_text = provider_id.unwrap_or_default();
        let provider_input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .max_len(128)
                .placeholder("服务商 ID（字母/数字/连字符）");
            input.set_text(id_text, cx);
            if editing.is_some() {
                input.set_disabled(true, cx);
            }
            input
        });
        let display_input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .max_len(120)
                .placeholder("显示名称");
            input.set_text(display_name, cx);
            input
        });
        let base_input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .max_len(2048)
                .placeholder("服务商地址（https://）");
            input.set_text(base_url.unwrap_or_default(), cx);
            if fixed.is_some() {
                input.set_disabled(true, cx);
            }
            input
        });
        let focus = provider_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        if let Some(panel) = &mut self.model_panel {
            panel.provider_form = Some(ProviderForm {
                editing,
                adapter_id: adapter,
                enabled,
                error: None,
            });
        }
        self.provider_form = Some(ProviderFormInputs {
            provider_id: provider_input,
            display_name: display_input,
            base_url: base_input,
        });
        cx.notify();
    }

    fn close_provider_form(&mut self) {
        self.provider_form = None;
        if let Some(panel) = &mut self.model_panel {
            panel.provider_form = None;
        }
    }

    fn select_provider_adapter(&mut self, adapter_id: String, cx: &mut Context<Self>) {
        let fixed = self.model_panel.as_ref().and_then(|panel| {
            panel.catalog().and_then(|catalog| {
                catalog
                    .adapters
                    .iter()
                    .find(|candidate| candidate.adapter_id == adapter_id)
                    .and_then(|candidate| candidate.fixed_base_url.clone())
            })
        });
        if let Some(panel) = &mut self.model_panel
            && let Some(form) = panel.provider_form.as_mut()
        {
            form.adapter_id = adapter_id;
            form.error = None;
        }
        if let Some(base_input) = &self.provider_form {
            let fixed_base = fixed.clone();
            base_input.base_url.update(cx, |input, cx| {
                match &fixed_base {
                    Some(fixed) => {
                        input.set_text(fixed.clone(), cx);
                        input.set_disabled(true, cx);
                    }
                    None => input.set_disabled(false, cx),
                };
            });
        }
        cx.notify();
    }

    fn commit_provider_form(&mut self, cx: &mut Context<Self>) {
        let (Some(inputs), Some(panel)) = (self.provider_form.as_ref(), self.model_panel.as_ref())
        else {
            return;
        };
        let Some(form) = panel.provider_form.as_ref() else {
            return;
        };
        let composing = inputs.provider_id.read(cx).edits().1
            || inputs.display_name.read(cx).edits().1
            || inputs.base_url.read(cx).edits().1;
        let action = edit_action(panel, self.frozen_for_close(), composing);
        if action != PanelAction::Allowed {
            if let Some(panel) = &mut self.model_panel
                && let Some(form) = panel.provider_form.as_mut()
            {
                form.error = Some(action.message().to_owned());
            }
            cx.notify();
            return;
        }
        let provider_id = inputs.provider_id.read(cx).committed().trim().to_owned();
        let display_name = inputs.display_name.read(cx).committed().trim().to_owned();
        let typed_base = inputs.base_url.read(cx).committed().trim().to_owned();
        let fixed = panel.catalog().and_then(|catalog| {
            catalog
                .adapters
                .iter()
                .find(|candidate| candidate.adapter_id == form.adapter_id)
                .and_then(|candidate| candidate.fixed_base_url.clone())
        });
        let base_url = fixed.unwrap_or(typed_base);
        let adapter_id = form.adapter_id.clone();
        let enabled = form.enabled;
        let editing = form.editing.clone();
        if let Err(message) = validate_provider(&provider_id, &display_name, &adapter_id, &base_url)
        {
            if let Some(panel) = &mut self.model_panel
                && let Some(form) = panel.provider_form.as_mut()
            {
                form.error = Some(message);
            }
            cx.notify();
            return;
        }
        let previous_adapter = panel
            .config()
            .and_then(|config| {
                config
                    .providers
                    .iter()
                    .find(|known| known.provider_id == provider_id)
                    .map(|known| known.adapter_id.clone())
            })
            .unwrap_or_default();
        if let Some(panel) = &mut self.model_panel {
            panel.upsert_provider(ProviderEdit {
                provider_id: provider_id.clone(),
                adapter_id,
                display_name,
                base_url,
                enabled,
            });
            panel.provider_form = None;
            let dropped = if editing.is_some() {
                panel.revalidate_routes_after_adapter_change(&provider_id, &previous_adapter)
            } else {
                Vec::new()
            };
            if dropped.is_empty() {
                panel.status = if editing.is_some() {
                    format!("已修改服务商 {provider_id}（未保存）")
                } else {
                    format!("已添加服务商 {provider_id}（未保存）")
                };
            }
        }
        self.provider_form = None;
        self.sync_model_panel_status();
        cx.notify();
    }

    fn open_model_form(
        &mut self,
        editing_key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model_panel.is_none() || self.frozen_for_close() {
            return;
        }
        if self
            .model_panel
            .as_ref()
            .is_some_and(ModelPanel::edits_blocked)
        {
            self.status = SharedString::from("模型配置正在读取/保存：请等完成后再编辑");
            return;
        }
        let existing = editing_key.as_deref().and_then(|key| {
            self.model_panel
                .as_ref()?
                .models
                .iter()
                .find(|model| model.model_key == key)
                .cloned()
        });
        let provider_id = existing
            .as_ref()
            .map(|model| model.provider_id.clone())
            .or_else(|| {
                self.model_panel
                    .as_ref()?
                    .providers
                    .iter()
                    .find(|provider| provider.enabled)
                    .map(|provider| provider.provider_id.clone())
            })
            .unwrap_or_default();
        let kind = existing
            .as_ref()
            .map_or(ModelKindView::Image, |model| model.kind);
        let remote = existing
            .as_ref()
            .map(|model| model.remote_model_id.clone())
            .unwrap_or_default();
        let display_name = existing
            .as_ref()
            .map(|model| model.display_name.clone())
            .unwrap_or_default();
        let editing = editing_key.clone();
        let remote_input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .max_len(256)
                .placeholder("远端模型 ID（如 gpt-image-2）");
            input.set_text(remote, cx);
            if editing.is_some() {
                input.set_disabled(true, cx);
            }
            input
        });
        let display_input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .max_len(120)
                .placeholder("模型显示名");
            input.set_text(display_name, cx);
            input
        });
        let focus = remote_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        if let Some(panel) = &mut self.model_panel {
            panel.model_form = Some(ModelForm {
                editing,
                provider_id,
                kind,
                error: None,
            });
        }
        self.model_form = Some(ModelFormInputs {
            remote_model_id: remote_input,
            display_name: display_input,
        });
        cx.notify();
    }

    fn close_model_form(&mut self) {
        self.model_form = None;
        if let Some(panel) = &mut self.model_panel {
            panel.model_form = None;
        }
    }

    fn select_model_provider(&mut self, provider_id: String, cx: &mut Context<Self>) {
        if let Some(panel) = &mut self.model_panel
            && let Some(form) = panel.model_form.as_mut()
        {
            form.provider_id = provider_id;
            form.error = None;
        }
        cx.notify();
    }

    fn select_model_kind(&mut self, kind: ModelKindView, cx: &mut Context<Self>) {
        if let Some(panel) = &mut self.model_panel
            && let Some(form) = panel.model_form.as_mut()
        {
            form.kind = kind;
            form.error = None;
        }
        cx.notify();
    }

    fn commit_model_form(&mut self, cx: &mut Context<Self>) {
        let (Some(inputs), Some(panel)) = (self.model_form.as_ref(), self.model_panel.as_ref())
        else {
            return;
        };
        let Some(form) = panel.model_form.as_ref() else {
            return;
        };
        let composing =
            inputs.remote_model_id.read(cx).edits().1 || inputs.display_name.read(cx).edits().1;
        let action = edit_action(panel, self.frozen_for_close(), composing);
        if action != PanelAction::Allowed {
            if let Some(panel) = &mut self.model_panel
                && let Some(form) = panel.model_form.as_mut()
            {
                form.error = Some(action.message().to_owned());
            }
            cx.notify();
            return;
        }
        let remote_model_id = inputs
            .remote_model_id
            .read(cx)
            .committed()
            .trim()
            .to_owned();
        let display_name = inputs.display_name.read(cx).committed().trim().to_owned();
        let provider_id = form.provider_id.clone();
        let kind = form.kind;
        let editing = form.editing.clone();
        let key = model_key(&provider_id, &remote_model_id);
        let existing_keys: Vec<String> = panel
            .models
            .iter()
            .filter(|model| Some(&model.model_key) != editing.as_ref())
            .map(|model| model.model_key.clone())
            .collect();
        if let Err(message) = validate_model(
            &provider_id,
            &remote_model_id,
            &display_name,
            &existing_keys,
        ) {
            if let Some(panel) = &mut self.model_panel
                && let Some(form) = panel.model_form.as_mut()
            {
                form.error = Some(message);
            }
            cx.notify();
            return;
        }
        let enabled = panel.model_enabled_for_edit(editing.as_deref());
        if let Some(panel) = &mut self.model_panel {
            panel.upsert_model(ModelEdit {
                model_key: key.clone(),
                provider_id,
                remote_model_id,
                kind,
                display_name,
                enabled,
            });
            panel.model_form = None;
            panel.status = if editing.is_some() {
                format!("已修改模型 {key}（未保存，保留原启用状态）")
            } else {
                format!("已添加模型 {key}（未保存）")
            };
        }
        self.model_form = None;
        self.sync_model_panel_status();
        cx.notify();
    }

    fn toggle_panel_provider(&mut self, provider_id: &str, cx: &mut Context<Self>) {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：模型配置未改动");
            return;
        }
        if let Some(panel) = &mut self.model_panel {
            panel.toggle_provider(provider_id);
        }
        self.sync_model_panel_status();
        cx.notify();
    }

    fn toggle_panel_model(&mut self, model_key: &str, cx: &mut Context<Self>) {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：模型配置未改动");
            return;
        }
        if let Some(panel) = &mut self.model_panel {
            panel.toggle_model(model_key);
        }
        self.sync_model_panel_status();
        cx.notify();
    }

    fn toggle_panel_route(&mut self, kind: ModelKindView, model_key: &str, cx: &mut Context<Self>) {
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：路由未改动");
            return;
        }
        if let Some(panel) = &mut self.model_panel {
            panel.toggle_route(kind, model_key);
            panel.status = String::from("路由已修改（未保存，最多三选且按点击顺序）");
        }
        self.sync_model_panel_status();
        cx.notify();
    }

    fn discard_model_draft(&mut self, cx: &mut Context<Self>) {
        let composing = self.model_panel_composing(cx);
        let frozen = self.frozen_for_close();
        let mut discarded = false;
        if let Some(panel) = &mut self.model_panel {
            let action = edit_action(panel, frozen, composing);
            if action != PanelAction::Allowed {
                panel.status = action.message().to_owned();
            } else {
                panel.discard_draft();
                // The explicit discard is the only path that clears the forms.
                panel.provider_form = None;
                panel.model_form = None;
                discarded = true;
            }
        }
        if discarded {
            self.provider_form = None;
            self.model_form = None;
            self.refresh_model_input_gates(cx);
        }
        self.sync_model_panel_status();
        cx.notify();
    }

    /// Explicitly close the blocking durability warning (not a durability
    /// confirmation; reads and draft discards never call this).
    fn acknowledge_model_warning(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = &mut self.model_panel
            && panel.acknowledge_durability_warning()
        {
            self.sync_model_panel_status();
        }
        cx.notify();
    }

    /// Applies one catalog template to the new-model form: the remote id and
    /// display name fill the inputs; the key is derived from the real provider.
    fn select_model_template(&mut self, template_index: usize, cx: &mut Context<Self>) {
        let picked = {
            let Some(panel) = self.model_panel.as_ref() else {
                return;
            };
            let Some(form) = panel.model_form.as_ref() else {
                return;
            };
            if form.editing.is_some() {
                return;
            }
            panel
                .templates_for(&form.provider_id, form.kind)
                .get(template_index)
                .map(|template| {
                    (
                        template.remote_model_id.clone(),
                        template.display_name.clone(),
                    )
                })
        };
        let Some((remote, display)) = picked else {
            return;
        };
        if let Some(inputs) = &self.model_form {
            inputs
                .remote_model_id
                .update(cx, |input, cx| input.set_text(remote, cx));
            inputs
                .display_name
                .update(cx, |input, cx| input.set_text(display, cx));
        }
        cx.notify();
    }

    fn save_model_panel(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.model_panel.as_ref() else {
            return;
        };
        let form_open = panel.provider_form.is_some() || panel.model_form.is_some();
        let composing = self.model_panel_composing(cx);
        let action = save_action(panel, self.frozen_for_close(), composing, form_open);
        if action != PanelAction::Allowed {
            let message = if action == PanelAction::Busy {
                panel.write_blocker().map_or(
                    String::from("模型配置正在读取/保存：请等完成后再操作"),
                    |blocker| blocker.message().to_owned(),
                )
            } else {
                action.message().to_owned()
            };
            self.status = SharedString::from(message);
            cx.notify();
            return;
        }
        let Some(write) = self.model_panel.as_ref().and_then(ModelPanel::projection) else {
            if let Some(panel) = &self.model_panel {
                let message = panel
                    .write_blocker()
                    .map_or("无法保存配置", |blocker| blocker.message());
                self.status = SharedString::from(message);
            }
            return;
        };
        if let Some(request_id) = self.submit_config(
            EditorCommand::SetModelConfig { write },
            ConfigRequestKind::Save,
        ) {
            if let Some(panel) = &mut self.model_panel {
                panel.note_save_started(request_id);
            }
            self.set_model_inputs_enabled(false, cx);
            self.sync_model_panel_status();
        }
        cx.notify();
    }

    /// Pointer press inside the canvas.
    fn on_press(&mut self, canvas_point: Point, shift: bool) {
        if self.graph_action_request.is_some() {
            return;
        }
        self.graph_action_intent = None;
        if self.frozen_for_close() {
            self.status = SharedString::from("关闭已进入最终阶段：画布操作未执行");
            return;
        }
        self.context_menu = None;
        self.add_menu_open = false;
        self.cancel_nav_for_edit("画布有新的操作");
        if self.tool == CanvasTool::Hand {
            let _ = self.canvas.begin_pan(canvas_point);
            return;
        }
        let world = self.canvas.canvas_to_world(canvas_point);
        // Original 18 px screen-space connection hit width, converted to world.
        let edge_tolerance = 18.0 / self.canvas.viewport.zoom;
        if let Some(connection) = self.scene.connection_at(world, edge_tolerance) {
            self.selected_connection = Some(connection.id.clone());
            self.canvas.clear_selection();
            return;
        }
        self.selected_connection = None;
        let Some(node) = self.scene.node_at(world) else {
            if !shift {
                self.canvas.clear_selection();
            }
            // Dragging empty canvas pans in both tools (the React canvas does
            // the same); the tool only changes what a press on a node starts.
            let _ = self.canvas.begin_pan(canvas_point);
            return;
        };

        let node_id = node.id.clone();
        let node_rect = node.rect;
        let port = self.scene.output_port_canvas(node, self.canvas.viewport);
        if canvas_point.distance_to(port) <= PORT_HIT_RADIUS {
            let _ = self.canvas.begin_connect(&node_id, canvas_point);
            return;
        }
        if shift {
            self.canvas.toggle_selection(&node_id);
            if !self.canvas.is_selected(&node_id) {
                // Shift removed the pressed node: do not start a drag that
                // would move the remaining selection instead.
                self.canvas.cancel_drag();
                return;
            }
        } else if !self.canvas.is_selected(&node_id) {
            self.canvas.select_only(&node_id);
        }
        // Freeze the press-time selection with each node's original world box;
        // the whole group moves by one shared world delta in a single command.
        let group: Vec<(String, Rect)> =
            if self.canvas.selection.len() > 1 && self.canvas.is_selected(&node_id) {
                self.canvas
                    .selection
                    .iter()
                    .filter_map(|id| self.scene.node(id).map(|node| (id.clone(), node.rect)))
                    .collect()
            } else {
                Vec::new()
            };
        if group.len() > 1 {
            let _ = self.canvas.begin_node_press_group(
                &node_id,
                canvas_point,
                group,
                NODE_MIN_SIZE,
                HANDLE_HIT_RADIUS,
            );
        } else {
            let _ = self.canvas.begin_node_press(
                &node_id,
                canvas_point,
                node_rect,
                NODE_MIN_SIZE,
                HANDLE_HIT_RADIUS,
            );
        }
    }

    /// Finishes the gesture, mapping one intent to one command.
    fn finish_gesture(&mut self) {
        if self.frozen_for_close() {
            self.canvas.cancel_drag();
            return;
        }
        let Some(intent) = self.canvas.end_drag() else {
            return;
        };
        match intent {
            // A pan ends here; it enters the core revision as one merged
            // `set_viewport` after the merge window (see `on_tick`).
            CanvasIntent::SetViewport { pan } => {
                self.canvas.viewport.pan = pan;
                self.note_viewport_changed();
                // A finished pan submits its one viewport change at once; only
                // wheel zoom goes through the merge window.
                self.flush_viewport();
            }
            other => {
                if let Some(command) = EditorCommand::from_intent(other) {
                    self.submit(command);
                }
            }
        }
    }

    fn paint_state(&self) -> PaintState {
        let viewport = self.canvas.viewport;
        let connections = self
            .scene
            .connection_endpoints()
            .into_iter()
            .map(|(from, to)| (viewport.world_to_canvas(from), viewport.world_to_canvas(to)))
            .collect();
        let selected_connection = self.selected_connection.as_ref().and_then(|id| {
            let connection = self.scene.connections.iter().find(|edge| &edge.id == id)?;
            let from = self.scene.node(&connection.from)?;
            let to = self.scene.node(&connection.to)?;
            Some((
                viewport.world_to_canvas(self.scene.output_port_world(from)),
                viewport.world_to_canvas(self.scene.input_port_world(to)),
            ))
        });
        PaintState {
            connections,
            selected_connection,
            previews: self.canvas.drag.preview_rects(),
            connect_line: self.canvas.connection_preview(),
        }
    }

    /// Renders the M2 model configuration panel. All decisions come from
    /// `ModelPanel`; this only builds widgets and dispatches the handlers.
    fn model_panel_view(&self, view: Entity<Self>, cx: &App, as_page: bool) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let Some(panel) = &self.model_panel else {
            return div();
        };
        // Widgets are visually disabled under the same gate their callbacks
        // enforce (in-flight read/write, composition or finalizing close).
        let edits_locked = panel.edits_blocked() || self.frozen_for_close();

        let mut header = div().flex().items_center().justify_between().child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .text_color(colors.fg)
                        .child(SharedString::from(if as_page {
                            "模型设置"
                        } else {
                            "模型配置"
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(colors.fg_muted)
                        .child(SharedString::from(if as_page {
                            String::from("默认路由、API 服务与模型目录")
                        } else {
                            format!(
                                "修订 {} · 目录 {} · {}",
                                panel.revision().map_or_else(
                                    || String::from("—"),
                                    |revision| revision.to_string()
                                ),
                                panel.catalog_version().unwrap_or("—"),
                                panel.readiness_text()
                            )
                        })),
                ),
        );
        if !as_page {
            let close = {
                let view = view.clone();
                Button::new("model-panel-close", "隐藏").on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| editor.toggle_model_panel(cx));
                })
            };
            header = header.child(close);
        }

        let base = div().flex().flex_col().gap_2();
        let mut column = if as_page {
            base.w_full()
                .h_full()
                .px(px(42.0))
                .pb(px(48.0))
                .bg(colors.bg)
        } else {
            base.p_3()
                .w(px(400.0))
                .flex_shrink_0()
                .h_full()
                .border_l_1()
                .border_color(colors.border)
                .bg(colors.surface)
        };
        column = column.child(header).child(
            div()
                .text_xs()
                .text_color(colors.fg_muted)
                .child(SharedString::from(panel.status.clone())),
        );
        if panel.durability_warning {
            // The Unknown fact and its revision stay visible even after the
            // user acknowledges it; acknowledgment only unblocks an explicit
            // close and never claims a sync.
            let revision = panel
                .durability_warning_revision()
                .map_or_else(|| String::from("—"), |revision| revision.to_string());
            let acknowledged = panel.warning_acknowledged();
            let text = if acknowledged {
                format!(
                    "告警（修订 {revision}）：耐久性仍未确认；已记录知晓，仅允许显式关闭，读取/放弃/知晓都不清除"
                )
            } else {
                format!(
                    "告警（修订 {revision}）：上次写入的耐久性未确认（不重放；读取不会清除；显式知晓不代表已同步）"
                )
            };
            let mut row = div().flex().items_center().justify_between().gap_2().child(
                div()
                    .text_xs()
                    .text_color(colors.warning)
                    .child(SharedString::from(text)),
            );
            if !acknowledged {
                let acknowledge = {
                    let view = view.clone();
                    Button::new("model-warning-ack", "已知晓告警").on_click(move |_, _, cx| {
                        view.update(cx, |editor, cx| editor.acknowledge_model_warning(cx));
                    })
                };
                row = row.child(acknowledge);
            }
            column = column.child(row);
        }
        if let Some(error) = panel.catalog_error() {
            column = column.child(div().text_xs().text_color(colors.danger).child(
                SharedString::from(format!("模型目录不可用：{error}（本批禁止写入配置）")),
            ));
        }

        let mut lists = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h(px(0.0))
            .id("model-panel-scroll")
            .overflow_y_scroll();

        // ---- Providers -------------------------------------------------
        {
            let add = {
                let view = view.clone();
                Button::new("model-provider-add", "新增服务商")
                    .disabled(edits_locked)
                    .on_click(move |_, window, cx| {
                        view.update(cx, |editor, cx| {
                            editor.open_provider_form(None, window, cx);
                        });
                    })
            };
            lists = lists
                .child(section_title("服务商", Some(add), &colors))
                .child(
                    div()
                        .text_xs()
                        .text_color(colors.fg_muted)
                        .child(SharedString::from("凭据只读：本批不提供真实 Key 保存入口")),
                );
            if panel.provider_form.is_some() {
                lists = lists.child(self.provider_form_view(view.clone(), panel, &colors, cx));
            }
            for (index, provider) in panel.providers.iter().enumerate() {
                let credential = panel
                    .config()
                    .and_then(|config| {
                        config
                            .providers
                            .iter()
                            .find(|known| known.provider_id == provider.provider_id)
                    })
                    .map(ModelPanel::credential_text)
                    .unwrap_or_else(|| String::from("未配置"));
                let toggle = {
                    let view = view.clone();
                    let id = provider.provider_id.clone();
                    Button::new(
                        format!("provider-toggle-{index}"),
                        if provider.enabled { "停用" } else { "启用" },
                    )
                    .disabled(edits_locked)
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        view.update(cx, |editor, cx| {
                            editor.toggle_panel_provider(&id, cx);
                        });
                    })
                };
                let edit = {
                    let view = view.clone();
                    let id = provider.provider_id.clone();
                    Button::new(format!("provider-edit-{index}"), "编辑")
                        .disabled(edits_locked)
                        .on_click(move |_, window, cx| {
                            let id = id.clone();
                            view.update(cx, |editor, cx| {
                                editor.open_provider_form(Some(id), window, cx);
                            });
                        })
                };
                lists = lists.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .flex_1()
                                .overflow_hidden()
                                .child(div().text_xs().text_color(colors.fg).child(
                                    SharedString::from(format!(
                                        "{} · {} · {}",
                                        provider.display_name,
                                        provider.provider_id,
                                        provider.adapter_id
                                    )),
                                ))
                                .child(div().text_xs().text_color(colors.fg_muted).child(
                                    SharedString::from(format!(
                                        "{} · 凭据：{}",
                                        provider.base_url, credential
                                    )),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(toggle)
                                .child(edit),
                        ),
                );
            }
        }

        // ---- Models ----------------------------------------------------
        {
            let add = {
                let view = view.clone();
                Button::new("model-add", "新增模型")
                    .disabled(edits_locked)
                    .on_click(move |_, window, cx| {
                        view.update(cx, |editor, cx| {
                            editor.open_model_form(None, window, cx);
                        });
                    })
            };
            lists = lists.child(section_title("模型", Some(add), &colors));
            if panel.model_form.is_some() {
                lists = lists.child(self.model_form_view(view.clone(), panel, &colors, cx));
            }
            for (index, model) in panel.models.iter().enumerate() {
                let state_text = panel.model_state_text(model);
                let toggle = {
                    let view = view.clone();
                    let key = model.model_key.clone();
                    Button::new(
                        format!("model-toggle-{index}"),
                        if model.enabled { "停用" } else { "启用" },
                    )
                    .disabled(edits_locked)
                    .on_click(move |_, _, cx| {
                        let key = key.clone();
                        view.update(cx, |editor, cx| {
                            editor.toggle_panel_model(&key, cx);
                        });
                    })
                };
                let edit = {
                    let view = view.clone();
                    let key = model.model_key.clone();
                    Button::new(format!("model-edit-{index}"), "编辑")
                        .disabled(edits_locked)
                        .on_click(move |_, window, cx| {
                            let key = key.clone();
                            view.update(cx, |editor, cx| {
                                editor.open_model_form(Some(key), window, cx);
                            });
                        })
                };
                lists = lists.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .flex_1()
                                .overflow_hidden()
                                .child(div().text_xs().text_color(colors.fg).child(
                                    SharedString::from(format!(
                                        "{} · {} · {}",
                                        model.display_name,
                                        model.model_key,
                                        model.kind.label()
                                    )),
                                ))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(colors.fg_muted)
                                        .child(SharedString::from(state_text)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(toggle)
                                .child(edit),
                        ),
                );
            }
        }

        // ---- Routes ----------------------------------------------------
        lists = lists.child(section_title("默认路由（每类最多三选）", None, &colors));
        for kind in ModelKindView::ALL {
            let slots = panel.routes.for_kind(kind);
            let slot_text = if slots.is_empty() {
                String::from("未设置")
            } else {
                slots
                    .iter()
                    .enumerate()
                    .map(|(index, key)| format!("{}. {key}", index + 1))
                    .collect::<Vec<_>>()
                    .join("  ")
            };
            let mut chips = div().flex().flex_wrap().gap_1();
            let candidates = panel.candidates(kind);
            if candidates.is_empty() {
                chips = chips.child(
                    div()
                        .text_xs()
                        .text_color(colors.fg_muted)
                        .child(SharedString::from("没有可用候选（先启用服务商/模型）")),
                );
            }
            for key in candidates {
                let selected = slots.iter().any(|slot| slot == &key);
                let chip = {
                    let view = view.clone();
                    let key_for_click = key.clone();
                    Button::new(
                        format!("route-{}-{}", kind.key(), key),
                        if selected {
                            format!("✓ {key}")
                        } else {
                            key.clone()
                        },
                    )
                    .disabled(edits_locked)
                    .on_click(move |_, _, cx| {
                        let key = key_for_click.clone();
                        view.update(cx, |editor, cx| {
                            editor.toggle_panel_route(kind, &key, cx);
                        });
                    })
                };
                chips = chips.child(chip);
            }
            lists = lists.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.fg)
                            .child(SharedString::from(format!(
                                "{} · {slot_text}",
                                kind.label()
                            ))),
                    )
                    .child(chips),
            );
        }

        // ---- Footer ----------------------------------------------------
        let save = {
            let view = view.clone();
            Button::new("model-save", "保存配置")
                .disabled(panel.write_blocker().is_some())
                .on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| editor.save_model_panel(cx));
                })
        };
        let discard = {
            let view = view.clone();
            Button::new("model-discard", "放弃修改")
                .disabled(!panel.dirty)
                .on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| editor.discard_model_draft(cx));
                })
        };
        let refresh = {
            let view = view.clone();
            Button::new("model-refresh", "重新读取").on_click(move |_, _, cx| {
                view.update(cx, |editor, cx| {
                    editor.request_model_config(cx);
                    editor.request_model_catalog(cx);
                    editor.sync_model_panel_status();
                    cx.notify();
                });
            })
        };
        column = column.child(lists).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(save)
                .child(discard)
                .child(refresh),
        );

        column
    }

    fn provider_form_view(
        &self,
        view: Entity<Self>,
        panel: &ModelPanel,
        colors: &ely_core::theme::Palette,
        cx: &App,
    ) -> impl IntoElement {
        let Some(form) = panel.provider_form.as_ref() else {
            return div();
        };
        let Some(inputs) = self.provider_form.as_ref() else {
            return div();
        };
        let locked = panel.edits_blocked() || self.frozen_for_close();
        let mut adapters = div().flex().flex_wrap().gap_1();
        if let Some(catalog) = panel.catalog() {
            for (index, adapter) in catalog.adapters.iter().enumerate() {
                let selected = adapter.adapter_id == form.adapter_id;
                let label = if adapter.fixed_base_url.is_some() {
                    format!("{} · 固定地址", adapter.adapter_id)
                } else {
                    adapter.adapter_id.clone()
                };
                let select = {
                    let view = view.clone();
                    let adapter_id = adapter.adapter_id.clone();
                    Button::new(
                        format!("provider-adapter-{index}"),
                        if selected {
                            format!("✓ {label}")
                        } else {
                            label
                        },
                    )
                    .disabled(locked)
                    .on_click(move |_, _, cx| {
                        let adapter_id = adapter_id.clone();
                        view.update(cx, |editor, cx| {
                            editor.select_provider_adapter(adapter_id, cx);
                        });
                    })
                };
                adapters = adapters.child(select);
            }
        }
        let save = {
            let view = view.clone();
            Button::new("provider-save", "确定")
                .disabled(locked)
                .on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| editor.commit_provider_form(cx));
                })
        };
        let cancel = {
            let view = view.clone();
            Button::new("provider-cancel", "取消").on_click(move |_, _, cx| {
                view.update(cx, |editor, _| editor.close_provider_form());
            })
        };
        let mut form_view = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(colors.border)
            .child(
                div()
                    .text_xs()
                    .text_color(colors.fg)
                    .child(SharedString::from(if form.editing.is_some() {
                        "编辑服务商（ID 不可改）"
                    } else {
                        "新增服务商"
                    })),
            )
            .child(adapters)
            .child(Input::new(&inputs.provider_id))
            .child(Input::new(&inputs.display_name))
            .child(Input::new(&inputs.base_url));
        if let Some(error) = &form.error {
            form_view = form_view.child(
                div()
                    .text_xs()
                    .text_color(colors.danger)
                    .child(SharedString::from(error.clone())),
            );
        }
        let _ = cx;
        form_view.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(save)
                .child(cancel),
        )
    }

    fn model_form_view(
        &self,
        view: Entity<Self>,
        panel: &ModelPanel,
        colors: &ely_core::theme::Palette,
        cx: &App,
    ) -> impl IntoElement {
        let Some(form) = panel.model_form.as_ref() else {
            return div();
        };
        let Some(inputs) = self.model_form.as_ref() else {
            return div();
        };
        let locked = panel.edits_blocked() || self.frozen_for_close();
        let editing = form.editing.is_some();
        let mut providers = div().flex().flex_wrap().gap_1();
        if !editing {
            for (index, provider) in panel.providers.iter().enumerate() {
                let selected = provider.provider_id == form.provider_id;
                let select = {
                    let view = view.clone();
                    let provider_id = provider.provider_id.clone();
                    let label = provider.provider_id.clone();
                    Button::new(
                        format!("model-provider-{index}"),
                        if selected {
                            format!("✓ {label}")
                        } else {
                            label
                        },
                    )
                    .on_click(move |_, _, cx| {
                        let provider_id = provider_id.clone();
                        view.update(cx, |editor, cx| {
                            editor.select_model_provider(provider_id, cx);
                        });
                    })
                };
                providers = providers.child(select);
            }
        }
        let mut kinds = div().flex().flex_wrap().gap_1();
        if !editing {
            for kind in ModelKindView::ALL {
                let selected = form.kind == kind;
                let select = {
                    let view = view.clone();
                    Button::new(
                        format!("model-kind-{}", kind.key()),
                        if selected {
                            format!("✓ {}", kind.label())
                        } else {
                            kind.label().to_owned()
                        },
                    )
                    .on_click(move |_, _, cx| {
                        view.update(cx, |editor, cx| {
                            editor.select_model_kind(kind, cx);
                        });
                    })
                };
                kinds = kinds.child(select);
            }
        }
        let save = {
            let view = view.clone();
            Button::new("model-form-save", "确定")
                .disabled(locked)
                .on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| editor.commit_model_form(cx));
                })
        };
        let cancel = {
            let view = view.clone();
            Button::new("model-form-cancel", "取消").on_click(move |_, _, cx| {
                view.update(cx, |editor, _| editor.close_model_form());
            })
        };
        // Built-in templates for the draft provider's current protocol and the
        // selected kind. Zero templates is a real answer, not a missing picker.
        let mut templates = div().flex().flex_wrap().gap_1();
        if !editing {
            let available = panel.templates_for(&form.provider_id, form.kind);
            if form.provider_id.is_empty() {
                templates = templates.child(div().text_xs().text_color(colors.fg_muted).child(
                    SharedString::from("先选择服务商，再选内置模板或手填远端模型 ID"),
                ));
            } else if available.is_empty() {
                templates = templates.child(div().text_xs().text_color(colors.fg_muted).child(
                    SharedString::from(
                        "该协议/类型没有内置模板：可直接手填远端模型 ID（协议仍可用）",
                    ),
                ));
            } else {
                for (index, template) in available.iter().enumerate() {
                    let label = format!("{} · {}", template.display_name, template.remote_model_id);
                    let select = {
                        let view = view.clone();
                        Button::new(
                            format!("model-template-{}-{}", form.kind.key(), index),
                            label,
                        )
                        .disabled(locked)
                        .on_click(move |_, _, cx| {
                            view.update(cx, |editor, cx| {
                                editor.select_model_template(index, cx);
                            });
                        })
                    };
                    templates = templates.child(select);
                }
            }
        }
        let mut form_view = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(colors.border)
            .child(
                div()
                    .text_xs()
                    .text_color(colors.fg)
                    .child(SharedString::from(if editing {
                        "编辑模型显示名（身份不可改）"
                    } else {
                        "新增模型"
                    })),
            )
            .child(providers)
            .child(kinds)
            .child(templates)
            .child(Input::new(&inputs.remote_model_id))
            .child(Input::new(&inputs.display_name));
        if let Some(error) = &form.error {
            form_view = form_view.child(
                div()
                    .text_xs()
                    .text_color(colors.danger)
                    .child(SharedString::from(error.clone())),
            );
        }
        let _ = cx;
        form_view.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(save)
                .child(cancel),
        )
    }
}

impl Editor {
    /// Switches app pages. Leaving the canvas is only possible through the
    /// close-gated `request_back`; canvas sessions are never hidden here.
    fn navigate(&mut self, page: AppPage, cx: &mut Context<Self>) {
        if self.page == page || self.page == AppPage::Canvas {
            return;
        }
        if self.dialog_open || self.recent_projects.delete_request.is_some() {
            self.show_project_feedback("请先完成或取消当前文件操作，再切换页面");
            cx.notify();
            return;
        }
        if self.refuse_hidden_model_input(cx, "切换页面") {
            cx.notify();
            return;
        }
        self.page = page;
        if page == AppPage::Home {
            self.request_recent_projects();
        }
        if page == AppPage::Models {
            self.open_model_page(cx);
        }
        self.apply_page_theme(cx);
        self.focus_root(cx);
        cx.notify();
    }

    /// Creates the one long-lived ModelPanel entity on first entry, then reuses
    /// it: drafts, forms, Unknown acknowledgements and in-flight requests stay.
    fn open_model_page(&mut self, cx: &mut Context<Self>) {
        if self.model_panel.is_none() {
            self.model_panel = Some(ModelPanel::new());
            self.config_scope.begin_panel();
            self.request_model_config(cx);
            self.request_model_catalog(cx);
            self.sync_model_panel_status();
        } else {
            self.model_panel_hidden = false;
        }
    }

    /// "返回文件": non-destructive page change, exactly like the original
    /// React `setPage('home')`. The core session, scene, selection, text
    /// entities and background tasks stay; only after the current revision is
    /// saved does the page switch (§6.1).
    fn request_back(&mut self, cx: &mut Context<Self>) {
        if self.page != AppPage::Canvas {
            return;
        }
        if !self.session_open {
            self.clear_nav_silently();
            self.page = AppPage::Home;
            self.apply_page_theme(cx);
            self.focus_root(cx);
            cx.notify();
            return;
        }
        if self.refuse_hidden_model_input(cx, "返回文件") {
            cx.notify();
            return;
        }
        if !self.begin_nav(NavAction::Home) {
            cx.notify();
            return;
        }
        self.status = SharedString::from("返回文件：先确认当前文本与保存状态…");
        self.drive_home_nav(cx);
        cx.notify();
    }

    /// "新建无限画布": prepare the new document in its own session first; the
    /// current canvas is closed only after the candidate exists (§6.2).
    fn request_new_document(&mut self, cx: &mut Context<Self>) {
        if self.refuse_hidden_model_input(cx, "新建画布") {
            cx.notify();
            return;
        }
        if !self.begin_nav(NavAction::New) {
            cx.notify();
            return;
        }
        self.status = SharedString::from("正在准备新画布候选（当前画布保持不变）…");
        let intent_id = self.nav_id().unwrap_or_default();
        match self.backend.submit(EditorCommand::PrepareDocument {
            intent_id,
            source: super::commands::PrepareSource::New { name: None },
        }) {
            Ok(request_id) => {
                self.flow.note_submitted(request_id);
                if let Some(nav) = self.nav.as_mut() {
                    nav.prepare_request = Some(request_id);
                }
            }
            Err(BackendError::NotConnected) => {
                self.status = SharedString::from("后端未接入：新建未执行");
                self.cancel_nav("新建未执行：画布保留");
            }
            Err(BackendError::Rejected { code, message }) => {
                self.status = SharedString::from(format!("无法新建：{code} · {message}"));
                self.cancel_nav("新建未执行：画布保留");
            }
        }
        cx.notify();
    }

    /// Topbar "打开": pick the file first, then prepare a candidate; a cancel
    /// or a bad file leaves the current canvas and session untouched.
    fn request_open_document(&mut self, cx: &mut Context<Self>) {
        if self.refuse_hidden_model_input(cx, "打开画布") {
            cx.notify();
            return;
        }
        if self.dialog_open {
            self.status = SharedString::from("打开对话框已打开，忽略重复点击");
            cx.notify();
            return;
        }
        if !self.begin_nav(NavAction::Open) {
            cx.notify();
            return;
        }
        self.prompt_for_document(cx);
    }

    /// App pages are light; the canvas keeps the original fixed dark look.
    fn apply_page_theme(&mut self, cx: &mut Context<Self>) {
        if self.page != AppPage::Canvas {
            self.clipboard_marker = None;
        }
        let mode = if self.page == AppPage::Canvas {
            Mode::Dark
        } else {
            Mode::Light
        };
        Theme::set_mode_now(mode, cx);
    }

    /// The canvas banner only renders an explicit unresolved problem; it is no
    /// longer derived from Chinese substrings in the status line (§6.3).
    fn visible_notice(&self) -> Option<SharedString> {
        // An existing save/candidate problem keeps its place; task-side failures
        // are shown when no such problem exists, so a failed refresh can never
        // look like a successful one.
        if let Some(problem) = &self.problem {
            return Some(problem.text.clone());
        }
        self.task_failure_notice().or_else(|| {
            if self.page != AppPage::Canvas {
                return None;
            }
            self.recent_projects
                .access_failures
                .values()
                .next()
                .map(|failure| SharedString::from(failure.message.clone()))
        })
    }

    fn task_failure_notice(&self) -> Option<SharedString> {
        let error = self
            .task_operation_error
            .as_ref()
            .or(self.task_document_error.as_ref())
            .or(self.task_tasks_error.as_ref())?;
        Some(SharedString::from(format!(
            "任务错误：{} · {}",
            error.code, error.message
        )))
    }

    fn has_retry_save(&self) -> bool {
        self.problem
            .as_ref()
            .is_some_and(|problem| problem.retry_save)
    }

    /// Honest save state: a queued/in-flight modification is never shown as
    /// "已自动保存" before it entered the confirmed revision (§6.3).
    fn save_state_text(&self, cx: &App) -> SharedString {
        if !self.session_open {
            return SharedString::from("未打开画布");
        }
        if self.frozen_for_close() {
            return SharedString::from("正在关闭（等待核心确认）");
        }
        let (draft_dirty, composing) = self.text_protection(cx);
        if self.scheduler.spinner_visible(self.now_ms())
            || self.scheduler.is_saving()
            || self.flow.pending_save().is_some()
        {
            SharedString::from("保存中…")
        } else if self.save_warning {
            SharedString::from("保存告警（可重试）")
        } else if self.needs_save
            || self.flow.viewport().dirty()
            || self.text_pending()
            || draft_dirty
            || composing
        {
            SharedString::from("有未保存修改")
        } else if self.flow.in_flight_current() > 0 {
            SharedString::from("同步中…")
        } else {
            SharedString::from("已自动保存")
        }
    }

    fn canvas_topbar(&self, view: Entity<Self>, cx: &App) -> impl IntoElement {
        let t = canvas_tokens();
        let name = if self.session_open && !self.document_name.is_empty() {
            self.document_name.clone()
        } else {
            String::from("未打开画布")
        };
        let back = {
            let view = view.clone();
            let key_view = view.clone();
            div()
                .id("canvas-back")
                .tab_index(0)
                .aria_label("返回文件")
                .role(gpui::Role::Button)
                .size(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .child(
                    Icon::new(IconName::ArrowLeft)
                        .size(IconSize::Md)
                        .color(t.fg),
                )
                .on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| editor.request_back(cx));
                })
                .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                        cx.stop_propagation();
                        key_view.update(cx, |editor, cx| editor.request_back(cx));
                    }
                })
        };
        let brand_mark = div()
            .size(px(27.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.0))
            .bg(t.accent)
            .text_size(px(8.0))
            .font_weight(gpui::FontWeight::BOLD)
            .text_color(rgb(0x151615))
            .child("DC");
        let brand = div().flex().items_center().gap_2().child(brand_mark).child(
            div()
                .text_size(px(10.0))
                .text_color(t.fg)
                .child("Draw Canvas"),
        );
        let divider = div().w(px(1.0)).h(px(22.0)).bg(t.border);
        let name = div()
            .w(px(150.0))
            .truncate()
            .text_size(px(11.0))
            .text_color(t.fg)
            .child(SharedString::from(name));
        let state = self.save_state_text(cx);
        let state_color: Hsla = if self.has_retry_save() || self.save_warning {
            rgb(0xf2a0a6).into()
        } else {
            t.fg_muted
        };
        let autosave = div()
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(state_color)
            .child(
                Icon::new(if self.has_retry_save() || self.save_warning {
                    IconName::CircleAlert
                } else if state == "已自动保存" {
                    IconName::Check
                } else {
                    IconName::Clock
                })
                .size(IconSize::Xs)
                .color(state_color),
            )
            .child(state.clone())
            .child(div().text_color(t.fg_muted).child(" · 自动保存"));

        let retry_save = {
            let view = view.clone();
            let enabled = self.session_open && !self.frozen_for_close();
            let mut button = div()
                .id("topbar-retry-save")
                .h(px(32.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .rounded(px(7.0))
                .border_1()
                .border_color(t.border)
                .text_size(px(9.0))
                .text_color(if enabled { t.fg } else { t.fg_muted })
                .child("重试保存");
            if enabled {
                button = button.cursor_pointer().on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| {
                        editor.request_save(cx);
                        cx.notify();
                    });
                });
            }
            div().when(self.has_retry_save(), |row| row.child(button))
        };

        let open_enabled = !self.frozen_for_close() && !self.dialog_open;
        let mut open = div()
            .id("topbar-open")
            .h(px(32.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .rounded(px(7.0))
            .border_1()
            .border_color(t.border)
            .text_size(px(9.0))
            .text_color(if open_enabled { t.fg } else { t.fg_muted })
            .child("打开");
        if open_enabled {
            let view = view.clone();
            let key_view = view.clone();
            open = open
                .tab_index(0)
                .aria_label("打开画布文件")
                .role(gpui::Role::Button)
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| editor.request_open_document(cx));
                })
                .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                        cx.stop_propagation();
                        key_view.update(cx, |editor, cx| editor.request_open_document(cx));
                    }
                });
        }
        let history_ready = self.history_available()
            && self.graph_action_request.is_none()
            && self.graph_action_intent.is_none()
            && self.flow.in_flight_current() == 0;
        let (draft, composing) = self.text_protection(cx);
        let history_button = |redo: bool, enabled: bool| {
            let mut button = div()
                .id(if redo { "topbar-redo" } else { "topbar-undo" })
                .role(gpui::Role::Button)
                .aria_label(if redo {
                    "重做 (⇧⌘Z/Ctrl+Y)"
                } else {
                    "撤销 (⌘/Ctrl+Z)"
                })
                .aria_description(if enabled {
                    ""
                } else {
                    "当前没有可用历史，或有操作正在进行"
                })
                .aria_keyshortcuts(if redo {
                    "Meta+Shift+Z Control+Shift+Z Control+Y"
                } else {
                    "Meta+Z Control+Z"
                })
                .opacity(if enabled { 1.0 } else { 0.45 })
                .size(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(if redo {
                        IconName::Redo2
                    } else {
                        IconName::Undo2
                    })
                    .size(IconSize::Sm)
                    .color(if enabled { t.fg } else { t.fg_muted }),
                );
            if enabled {
                let click_view = view.clone();
                let key_view = view.clone();
                button = button
                    .tab_index(0)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        click_view.update(cx, |editor, cx| editor.request_graph_history(redo, cx))
                    })
                    .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                            cx.stop_propagation();
                            key_view
                                .update(cx, |editor, cx| editor.request_graph_history(redo, cx));
                        }
                    });
            }
            button
        };
        let undo = history_button(
            false,
            history_ready && !composing && (self.history_depths.0 > 0 || draft),
        );
        let redo = history_button(
            true,
            history_ready && !composing && !draft && self.history_depths.1 > 0,
        );
        let save_enabled = self.session_open
            && !self.frozen_for_close()
            && !self.dialog_open
            && !self.export_waiting
            && self.export_request.is_none()
            && self.nav.is_none();
        let mut save_file = div()
            .id("topbar-save-file")
            .aria_label("保存文件")
            .h(px(32.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap_1()
            .rounded(px(7.0))
            .border_1()
            .border_color(t.border)
            .text_xs()
            .text_color(if save_enabled { t.fg } else { t.fg_muted })
            .opacity(if save_enabled { 1.0 } else { 0.45 })
            .child(
                Icon::new(IconName::Save)
                    .size(IconSize::Xs)
                    .color(t.fg_muted),
            )
            .child("保存文件");
        if save_enabled {
            let view = view.clone();
            let key_view = view.clone();
            save_file = save_file
                .tab_index(0)
                .role(gpui::Role::Button)
                .cursor_pointer()
                .on_click(move |_, _, cx| view.update(cx, |editor, cx| editor.request_export(cx)))
                .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                        cx.stop_propagation();
                        key_view.update(cx, |editor, cx| editor.request_export(cx));
                    }
                });
        }

        let left = div()
            .flex()
            .items_center()
            .gap_2()
            .child(back)
            .child(brand)
            .child(divider)
            .child(name)
            .child(autosave);
        let right = div()
            .flex()
            .items_center()
            .gap_2()
            .child(retry_save)
            .child(open)
            .child(undo)
            .child(redo)
            .child(save_file);
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(CANVAS_TOPBAR_H))
            .px(px(13.0))
            .bg(t.topbar)
            .border_b_1()
            .border_color(t.border)
            .child(left)
            .child(right)
    }

    /// The Home/other-page notice banner. Extracted so the private harness can
    /// execute the same render branch (and the same retry button construction)
    /// the real page uses; colors/positions stay those of the existing banner.
    fn page_banner(&self, view: Entity<Self>) -> Div {
        let notice = self.visible_notice();
        // The same pending-release retry must be reachable from every page: the
        // static fault chain is a session-less Home after a failed first adopt,
        // where the canvas banner does not exist (§11). The renderer decides on
        // this predicate and the button runs the same shared callback as the
        // canvas bar; it never clears the obligation optimistically.
        let retry_release = self.page_banner_release_retry();
        let mut banner = div();
        if notice.is_some() || retry_release.is_some() {
            let text = notice.unwrap_or_else(|| {
                SharedString::from(
                    "候选画布尚未释放：新建/打开已暂停（当前页面、模型面板与草稿保留）",
                )
            });
            let mut row = div()
                .px(px(42.0))
                .py_2()
                .bg(rgb(0xfff0f2))
                .text_xs()
                .text_color(rgb(0xac4b54))
                .flex()
                .items_center()
                .child(text);
            if retry_release.is_some() {
                let view = view.clone();
                row = row.child(
                    self.key_button(
                        "page-banner-retry-release",
                        "重试释放候选",
                        div()
                            .text_size(px(9.0))
                            .text_color(rgb(0xac4b54))
                            .child("重试释放候选"),
                        |editor, cx| {
                            editor.request_candidate_release_retry(cx);
                        },
                        view,
                    )
                    .ml(px(10.0))
                    .px(px(8.0))
                    .h(px(18.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgb(0xdcb4b9)),
                );
            }
            banner = row;
        }
        banner
    }

    fn render_app(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let view = cx.entity();
        let sidebar = self.render_sidebar(view.clone());
        let content: AnyElement = match self.page {
            AppPage::Home => self.render_home(view.clone()),
            AppPage::Models => self.render_models_page(view.clone(), cx),
            AppPage::History => self.render_placeholder_page(
                "生成历史",
                "查看、筛选并复用所有图片、视频和语音生成结果",
            ),
            AppPage::Gallery => {
                self.render_placeholder_page("图片库", "收藏生成结果，管理本地创意素材")
            }
            AppPage::Resources => {
                self.render_placeholder_page("资源管理器", "管理真实保存的提示词与画布工作流")
            }
            AppPage::Settings => {
                self.render_placeholder_page("系统设置", "管理存储、外观与应用信息")
            }
            AppPage::Canvas => return self.render_canvas(cx),
        };
        let banner = self.page_banner(view.clone());
        div()
            .flex()
            .size_full()
            .bg(colors.bg)
            .child(sidebar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(banner)
                    .child(content),
            )
            .into_any_element()
    }

    fn sidebar_item(&self, page: AppPage, view: Entity<Self>) -> impl IntoElement {
        let active = self.page == page;
        let key_view = view.clone();
        let mut item = div()
            .id(SharedString::from(page.label()))
            .tab_index(0)
            .aria_label(page.label())
            .role(gpui::Role::Button)
            .flex()
            .items_center()
            .gap_2()
            .h(px(42.0))
            .px(px(12.0))
            .rounded(px(9.0))
            .text_size(px(13.0))
            .text_color(if active { rgb(0xffffff) } else { rgb(0xa3a7ad) })
            .child(page_icon(page).size(IconSize::Md).color(if active {
                rgb(0xff5f77)
            } else {
                rgb(0xa3a7ad)
            }))
            .child(SharedString::from(page.label()))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                view.update(cx, |editor, cx| editor.navigate(page, cx));
            })
            .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    cx.stop_propagation();
                    key_view.update(cx, |editor, cx| editor.navigate(page, cx));
                }
            });
        if active {
            item = item.bg(rgb(0x2a2c30));
        }
        item
    }

    /// Original responsive shell: content width ≤1240 uses the 222 sidebar
    /// with 13 px padding; wider uses 248 with 16 px (§6.4). The real measured
    /// content width decides, never a guessed outer window height.
    fn sidebar_width(&self) -> f32 {
        if self.shell_width <= 1240.0 {
            222.0
        } else {
            SIDEBAR_WIDTH
        }
    }

    fn sidebar_pad(&self) -> f32 {
        if self.shell_width <= 1240.0 {
            13.0
        } else {
            16.0
        }
    }

    fn page_pad(&self) -> f32 {
        if self.shell_width <= 1240.0 {
            28.0
        } else {
            42.0
        }
    }

    fn render_sidebar(&self, view: Entity<Self>) -> impl IntoElement {
        let mut sidebar = div()
            .flex()
            .flex_col()
            .w(px(self.sidebar_width()))
            .h_full()
            .pt(px(24.0))
            .px(px(self.sidebar_pad()))
            .pb(px(16.0))
            .bg(rgb(0x191a1d))
            .border_r_1()
            .border_color(rgb(0x282a2e))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(45.0))
                    .px(px(8.0))
                    .mb(px(24.0))
                    .child(
                        div()
                            .size(px(34.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(9.0))
                            .bg(rgb(0xff5f77))
                            .child(
                                Icon::new(IconName::Frame)
                                    .size(IconSize::Sm)
                                    .color(rgb(0x151617)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .text_color(rgb(0xf6f7f5))
                                    .child("Draw Canvas"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(rgb(0x898e95))
                                    .child("AI CREATIVE STUDIO"),
                            ),
                    ),
            );
        let new_canvas = {
            let view = view.clone();
            let key_view = view.clone();
            div()
                .id("sidebar-new-canvas")
                .tab_index(0)
                .aria_label("新建无限画布")
                .role(gpui::Role::Button)
                .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                        cx.stop_propagation();
                        key_view.update(cx, |editor, cx| {
                            editor.request_new_document(cx);
                            cx.notify();
                        });
                    }
                })
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .h(px(42.0))
                .mx(px(4.0))
                .mb(px(22.0))
                .rounded(px(10.0))
                .bg(rgb(0xff5f77))
                .text_size(px(13.0))
                .text_color(rgb(0x121413))
                .cursor_pointer()
                .child(
                    Icon::new(IconName::Sparkles)
                        .size(IconSize::Sm)
                        .color(rgb(0x121413)),
                )
                .child("新建无限画布")
                .on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| {
                        editor.request_new_document(cx);
                        cx.notify();
                    });
                })
        };
        sidebar = sidebar.child(new_canvas);
        for page in PRIMARY_NAV {
            sidebar = sidebar.child(self.sidebar_item(page, view.clone()));
        }
        sidebar = sidebar.child(
            div()
                .mt(px(28.0))
                .mb(px(10.0))
                .px(px(12.0))
                .text_size(px(10.0))
                .text_color(rgb(0x5f646b))
                .child("偏好设置"),
        );
        for page in SETTINGS_NAV {
            sidebar = sidebar.child(self.sidebar_item(page, view.clone()));
        }
        sidebar = sidebar.child(div().flex_1().min_h(px(20.0)));
        sidebar
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(rgb(0x222428))
                    .border_1()
                    .border_color(rgb(0x2d3034))
                    .child(
                        div()
                            .size(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.0))
                            .bg(rgb(0x2b2e32))
                            .child(workspace_icon().color(rgb(0xff5f77))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(0xf6f7f5))
                                    .child("本地工作区"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(px(9.0))
                                    .text_color(rgb(0x777c84))
                                    .child(clock_icon().color(rgb(0x777c84)))
                                    .child("自动保存已开启"),
                            ),
                    ),
            )
            .child(
                div()
                    .pt(px(13.0))
                    .text_size(px(9.0))
                    .text_color(rgb(0x4e535a))
                    .child(SharedString::from(format!(
                        "Draw Canvas · v{}",
                        option_env!("CARGO_PKG_VERSION").unwrap_or("0.1.0")
                    ))),
            )
    }

    fn page_header(&self, title: &'static str, description: &'static str) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .min_h(px(122.0))
            .px(px(self.page_pad()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_sm()
                            .text_color(rgb(0x747981))
                            .child(description),
                    ),
            )
    }

    fn render_recent_projects(&self, view: Entity<Self>) -> AnyElement {
        let mut content = div().flex().flex_col().gap(px(12.0));
        let access_warning = self
            .recent_projects
            .access_failures
            .values()
            .next()
            .map(|failure| failure.message.clone())
            .or_else(|| {
                self.recent_projects
                    .listing
                    .as_ref()
                    .and_then(|listing| listing.access_warning.clone())
            });
        if let Some(message) = access_warning {
            content = content.child(
                div()
                    .id("recent-access-warning")
                    .role(gpui::Role::Alert)
                    .aria_label(SharedString::from(message.clone()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .p_3()
                    .rounded(px(9.0))
                    .bg(rgb(0xfff8e6))
                    .text_color(rgb(0x8a6525))
                    .text_size(px(11.0))
                    .child(SharedString::from(message))
                    .child(
                        self.key_button(
                            "recent-access-retry",
                            if self.recent_projects.access_failures.is_empty() {
                                "重新读取最近访问记录"
                            } else {
                                "重试最近访问记录"
                            },
                            if self.recent_projects.access_failures.is_empty() {
                                "重新读取"
                            } else {
                                "重试最近记录"
                            },
                            |editor, cx| {
                                let targets: Vec<_> = editor
                                    .recent_projects
                                    .access_failures
                                    .iter()
                                    .map(|(id, failure)| (id.clone(), failure.opened))
                                    .collect();
                                for (id, opened) in targets {
                                    editor.record_recent_access(id, opened);
                                }
                                editor.request_recent_projects();
                                cx.notify();
                            },
                            view.clone(),
                        )
                        .px_3()
                        .h(px(30.0))
                        .rounded(px(7.0)),
                    ),
            );
        }
        if let Some(error) = &self.recent_projects.delete_error {
            let unconfirmed = self.recent_projects.delete_unconfirmed.is_some();
            content = content.child(
                div()
                    .id("project-delete-error")
                    .role(gpui::Role::Alert)
                    .aria_label(SharedString::from(error.clone()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .p_3()
                    .rounded(px(9.0))
                    .bg(rgb(0xfff0f2))
                    .text_color(rgb(0xac4b54))
                    .text_size(px(11.0))
                    .child(SharedString::from(error.clone()))
                    .child(
                        self.key_button(
                            "project-delete-retry",
                            if unconfirmed {
                                "确认删除状态"
                            } else {
                                "重新读取项目"
                            },
                            if unconfirmed {
                                "确认删除状态"
                            } else {
                                "重新读取"
                            },
                            |editor, cx| {
                                if let Some(project) =
                                    editor.recent_projects.delete_unconfirmed.clone()
                                {
                                    editor.submit_project_deletion(project, None, true);
                                } else {
                                    editor.recent_projects.delete_error = None;
                                    editor.request_recent_projects();
                                }
                                cx.notify();
                            },
                            view.clone(),
                        )
                        .h(px(30.0))
                        .px_3()
                        .rounded(px(7.0)),
                    ),
            );
        }
        if self.recent_projects.delete_request.is_some() {
            content = content.child(
                div()
                    .id("project-deleting")
                    .role(gpui::Role::Status)
                    .aria_label("正在处理项目删除…")
                    .text_size(px(11.0))
                    .child("正在处理项目删除…"),
            );
        }
        if let Some(error) = &self.recent_projects.error {
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .p_3()
                    .rounded(px(9.0))
                    .bg(rgb(0xfff0f2))
                    .text_color(rgb(0xac4b54))
                    .text_size(px(11.0))
                    .child(SharedString::from(error.clone()))
                    .child(
                        self.key_button(
                            "recent-retry",
                            "重新读取最近项目",
                            "重新读取",
                            |editor, cx| {
                                editor.request_recent_projects();
                                cx.notify();
                            },
                            view.clone(),
                        )
                        .px_3()
                        .h(px(30.0))
                        .rounded(px(7.0)),
                    ),
            );
        }
        if let Some(listing) = &self.recent_projects.listing {
            if (!listing.complete || listing.unreadable_count > 0)
                && self.recent_projects.error.is_none()
            {
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .p_3()
                        .rounded(px(9.0))
                        .bg(rgb(0xfff8e6))
                        .text_color(rgb(0x8a6525))
                        .text_size(px(11.0))
                        .child(if listing.complete {
                            "有项目无法读取，已保留原文件。"
                        } else {
                            "项目列表未读取完整，当前显示部分结果。"
                        })
                        .child(
                            self.key_button(
                                "recent-partial-retry",
                                "重新读取最近项目",
                                "重新读取",
                                |editor, cx| {
                                    editor.request_recent_projects();
                                    cx.notify();
                                },
                                view.clone(),
                            )
                            .h(px(30.0))
                            .px_3()
                            .rounded(px(7.0)),
                        ),
                );
            }
            if !listing.projects.is_empty() {
                let columns = if self.shell_width <= 1120.0 { 2 } else { 3 };
                let mut cards = div().grid().grid_cols(columns).gap(px(16.0));
                for project in listing.projects.iter().take(usize::from(columns)) {
                    cards = cards.child(self.recent_project_card(project, view.clone()));
                }
                content = content.child(cards);
            } else {
                let (title, description) = if !listing.complete || listing.unreadable_count > 0 {
                    (
                        "没有可显示的项目",
                        "部分项目尚未读取或无法读取，请重试或打开项目文件。",
                    )
                } else {
                    ("还没有最近项目", "新建画布或打开本地项目后会显示在这里。")
                };
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(13.0))
                        .min_h(px(126.0))
                        .p(px(22.0))
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(rgb(0xdadddf))
                        .bg(rgb(0xffffff))
                        .child(
                            Icon::new(IconName::FolderOpen)
                                .size(IconSize::Md)
                                .color(rgb(0xff5f77)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_size(px(12.0)).child(title))
                                .child(
                                    div()
                                        .mt_1()
                                        .text_size(px(9.0))
                                        .text_color(rgb(0x92979d))
                                        .child(description),
                                ),
                        )
                        .child(
                            self.key_button(
                                "recent-new",
                                "新建画布",
                                "新建画布",
                                |editor, cx| {
                                    editor.request_new_document(cx);
                                    cx.notify();
                                },
                                view.clone(),
                            )
                            .h(px(32.0))
                            .px_3()
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(rgb(0xdadddf)),
                        ),
                );
            }
        } else if self.recent_projects.error.is_none() {
            content = content.child(
                div()
                    .p(px(22.0))
                    .text_size(px(12.0))
                    .text_color(rgb(0x858a91))
                    .child("正在读取最近项目…"),
            );
        }
        if self.recent_projects.listing.is_none() && self.session_open {
            content = content.child(
                self.key_button(
                    "recent-current",
                    "继续编辑当前画布",
                    "继续编辑当前画布",
                    |editor, cx| editor.open_home_recent(cx),
                    view,
                )
                .h(px(32.0))
                .px_3()
                .rounded(px(7.0)),
            );
        }
        content.into_any_element()
    }

    fn recent_project_card(&self, project: &RecentProjectView, view: Entity<Self>) -> AnyElement {
        let defaults = [
            rgb(0x2b2f36).into(),
            rgb(0xff5f77).into(),
            rgb(0x7c5cff).into(),
        ];
        let colors: [Hsla; 3] = std::array::from_fn(|index| {
            project
                .colors
                .get(index)
                .and_then(|color| parse_hex_color(color))
                .unwrap_or(defaults[index])
        });
        let cover = div()
            .relative()
            .h(px(126.0))
            .w_full()
            // GPUI overflow masks are rectangular. Each painted background
            // owns its curved edge instead of relying on the button's radius.
            .rounded_t(px(11.0))
            .overflow_hidden()
            .bg(gpui::linear_gradient(
                140.0,
                gpui::linear_color_stop(colors[0], 0.0),
                gpui::linear_color_stop(colors[1], 0.52),
            ))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_t(px(11.0))
                    .bg(gpui::linear_gradient(
                        140.0,
                        gpui::linear_color_stop(colors[2].opacity(0.0), 0.52),
                        gpui::linear_color_stop(colors[2], 1.0),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_t(px(11.0))
                    .bg(gpui::linear_gradient(
                        135.0,
                        gpui::linear_color_stop(rgb(0x000000).opacity(0.0), 0.0),
                        gpui::linear_color_stop(rgb(0x000000).opacity(0.2), 1.0),
                    )),
            )
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    |bounds, _, window, _| {
                        let width = f32::from(bounds.size.width);
                        let radius = 11.0_f32.min(width / 2.0);
                        for y in 0..(f32::from(bounds.size.height) / 14.0).ceil() as usize {
                            for x in 0..(width / 14.0).ceil() as usize {
                                let dot_x = x as f32 * 14.0;
                                let dot_y = y as f32 * 14.0;
                                // Keep the whole dot inside the cover's top
                                // arcs, including the variable-width right edge.
                                let dx = (radius - dot_x)
                                    .max(dot_x + 2.0 - (width - radius))
                                    .max(0.0);
                                let dy = (radius - dot_y).max(0.0);
                                if dot_y < radius && dx * dx + dy * dy > radius * radius {
                                    continue;
                                }
                                window.paint_quad(fill(
                                    Bounds::new(
                                        bounds.origin
                                            + point(px(x as f32 * 14.0), px(y as f32 * 14.0)),
                                        size(px(2.0), px(2.0)),
                                    ),
                                    rgb(0xffffff).opacity(0.35),
                                ));
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .left(gpui::relative(0.16))
                    .top(gpui::relative(0.26))
                    .w(px(84.0))
                    .h(px(43.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgb(0xffffff).opacity(0.5))
                    .bg(rgb(0xffffff).opacity(0.87))
                    .shadow_md(),
            )
            .child(
                div()
                    .absolute()
                    .left(gpui::relative(0.58))
                    .top(gpui::relative(0.46))
                    .w(px(67.0))
                    .h(px(49.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgb(0xffffff).opacity(0.5))
                    .bg(rgb(0xffffff).opacity(0.87))
                    .shadow_md(),
            );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| {
                duration.as_millis().min(i64::MAX as u128) as i64
            });
        let info = div()
            .flex()
            .justify_between()
            .gap(px(12.0))
            .px(px(15.0))
            .py(px(14.0))
            .rounded_b(px(11.0))
            .bg(rgb(0xffffff))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(rgb(0x2d3136))
                            .child(SharedString::from(project.name.clone())),
                    )
                    .child(
                        div()
                            .mt(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(9.0))
                            .text_color(rgb(0x8b9096))
                            .child(clock_icon().size(IconSize::Xs).color(rgb(0x8b9096)))
                            .child(SharedString::from(modified_label(project, now))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .justify_between()
                    .pr(px(25.0))
                    .text_size(px(9.0))
                    .text_color(rgb(0x8d9298))
                    .child(SharedString::from(format!("{} 个节点", project.node_count)))
                    .child(div().text_size(px(8.0)).text_color(rgb(0xa1a6ac)).child(
                        if project.external_file {
                            "项目文件"
                        } else {
                            "自动保存"
                        },
                    )),
            );
        let id = project.document_id.clone();
        let open = self
            .key_button(
                SharedString::from(format!("recent-{}", project.document_id)),
                SharedString::from(format!("打开项目：{}", project.name)),
                div().w_full().flex().flex_col().child(cover).child(info),
                move |editor, cx| editor.request_open_recent(id.clone(), cx),
                view.clone(),
            )
            .min_w_0()
            .w_full()
            .rounded(px(11.0))
            .bg(rgb(0xffffff))
            .overflow_hidden();
        let expanded = self.recent_projects.menu.as_deref() == Some(&project.document_id);
        let id = project.document_id.clone();
        let outside_view = view.clone();
        let mut menu = div()
            .id(SharedString::from(format!("recent-menu-wrap-{id}")))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .absolute()
            .right(px(7.0))
            .bottom(px(8.0))
            .w(px(if expanded { 126.0 } else { 26.0 }))
            .h(px(if expanded { 73.0 } else { 25.0 }))
            .child(
                self.key_button(
                    SharedString::from(format!("recent-more-{id}")),
                    SharedString::from(format!("{}的更多操作", project.name)),
                    Icon::new(IconName::Ellipsis)
                        .size(IconSize::Sm)
                        .color(rgb(0x92979d)),
                    move |editor, cx| {
                        if editor.dialog_open || editor.recent_projects.delete_request.is_some() {
                            return;
                        }
                        editor.recent_projects.menu =
                            (editor.recent_projects.menu.as_ref() != Some(&id)).then(|| id.clone());
                        cx.notify();
                    },
                    view.clone(),
                )
                .aria_expanded(expanded)
                .absolute()
                .right_0()
                .bottom_0()
                .w(px(26.0))
                .h(px(25.0))
                .rounded(px(6.0))
                .hover(|style| style.bg(rgb(0xeef0f2)))
                .focus(|style| style.bg(rgb(0xeef0f2)))
                .when(expanded, |button| button.bg(rgb(0xeef0f2))),
            );
        if expanded {
            menu = menu.on_mouse_down_out(move |_, _, cx| {
                outside_view.update(cx, |editor, cx| {
                    editor.recent_projects.menu = None;
                    cx.notify();
                });
            });
            let id = project.document_id.clone();
            let key_id = id.clone();
            let click_view = view.clone();
            menu = menu.child(
                div()
                    .id("recent-project-menu")
                    .role(gpui::Role::Menu)
                    .absolute()
                    .right_0()
                    .bottom(px(31.0))
                    .w(px(126.0))
                    .p(px(5.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(rgb(0xdfe2e5))
                    .bg(rgb(0xffffff))
                    .shadow_lg()
                    .child(
                        div()
                            .id("recent-delete")
                            .tab_index(0)
                            .aria_label("删除项目")
                            .role(gpui::Role::MenuItem)
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                click_view.update(cx, |editor, cx| {
                                    editor.request_delete_project(&id, window, cx)
                                });
                            })
                            .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                                if event.keystroke.key == "enter" || event.keystroke.key == "space"
                                {
                                    cx.stop_propagation();
                                    view.update(cx, |editor, cx| {
                                        editor.request_delete_project(&key_id, window, cx)
                                    });
                                }
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .text_size(px(9.0))
                                    .text_color(rgb(0xd9485f))
                                    .child(
                                        Icon::new(IconName::Trash2)
                                            .size(IconSize::Xs)
                                            .color(rgb(0xd9485f)),
                                    )
                                    .child("删除项目"),
                            )
                            .w_full()
                            .h(px(32.0))
                            .px(px(9.0))
                            .rounded(px(6.0))
                            .hover(|style| style.bg(rgb(0xfff0f2)))
                            .focus(|style| style.bg(rgb(0xfff0f2))),
                    ),
            );
        }
        div()
            .relative()
            .min_w_0()
            .w_full()
            .rounded(px(12.0))
            .border_1()
            .border_color(rgb(0xe3e5e7))
            .bg(rgb(0xffffff))
            .shadow_sm()
            .child(open)
            .child(menu)
            .into_any_element()
    }

    fn render_home(&self, view: Entity<Self>) -> AnyElement {
        let accent: Hsla = rgb(0xff5f77).into();
        let new_canvas = {
            let view = view.clone();
            let key_view = view.clone();
            div()
                .id("home-new-canvas")
                .tab_index(0)
                .aria_label("新建无限画布")
                .role(gpui::Role::Button)
                .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                        cx.stop_propagation();
                        key_view.update(cx, |editor, cx| {
                            editor.request_new_document(cx);
                            cx.notify();
                        });
                    }
                })
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .h(px(43.0))
                .px(px(17.0))
                .rounded(px(9.0))
                .bg(accent)
                .text_size(px(13.0))
                .text_color(rgb(0x121413))
                .cursor_pointer()
                .child("新建无限画布")
                .child(
                    Icon::new(IconName::ArrowRight)
                        .size(IconSize::Sm)
                        .color(rgb(0x121413)),
                )
                .on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| {
                        editor.request_new_document(cx);
                        cx.notify();
                    });
                })
        };
        let open_file = {
            let view = view.clone();
            let key_view = view.clone();
            div()
                .id("home-open-file")
                .tab_index(0)
                .aria_label("打开本地文件")
                .role(gpui::Role::Button)
                .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                        cx.stop_propagation();
                        key_view.update(cx, |editor, cx| {
                            editor.request_open_document(cx);
                            cx.notify();
                        });
                    }
                })
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .h(px(43.0))
                .px(px(17.0))
                .rounded(px(9.0))
                .bg(rgb(0x292c30))
                .border_1()
                .border_color(rgb(0x383b40))
                .text_size(px(13.0))
                .text_color(rgb(0xe5e7e8))
                .cursor_pointer()
                .child(
                    Icon::new(IconName::FolderOpen)
                        .size(IconSize::Sm)
                        .color(rgb(0xe5e7e8)),
                )
                .child("打开本地文件")
                .on_click(move |_, _, cx| {
                    view.update(cx, |editor, cx| editor.request_open_document(cx));
                })
        };
        let hero = div()
            .flex()
            .min_h(px(325.0))
            .rounded(px(18.0))
            .bg(rgb(0x1b1d20))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap_3()
                    .flex_1()
                    .px(px(48.0))
                    .py(px(46.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(10.0))
                            .text_color(accent)
                            .child(
                                Icon::new(IconName::Sparkles)
                                    .size(IconSize::Xs)
                                    .color(accent),
                            )
                            .child("AI 创意工作台"),
                    )
                    .child(
                        div()
                            .text_size(px(32.0))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(rgb(0xffffff))
                            .child("把灵感放进无限画布"),
                    )
                    .child(div().text_sm().text_color(rgb(0x9da2a9)).child(
                        "连接提示词、模型与图片，在一个自由画布里完成从想法到成品的全过程。",
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .mt_3()
                            .child(new_canvas)
                            .child(open_file),
                    ),
            )
            .child(
                div().flex_1().flex().items_center().justify_center().child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(mini_node("提示词", "未来主义城市...", rgb(0x272a2e)))
                        .child(mini_node("图像模型", "Seedream 5.0", rgb(0x272a2e)))
                        .child(mini_node("生成结果", "", rgb(0x272a2e))),
                ),
            );
        let recent = self.render_recent_projects(view.clone());

        div()
            .flex()
            .flex_col()
            .size_full()
            .id("home-scroll")
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(82.0))
                    .px(px(self.page_pad()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .w(px(385.0))
                            .h(px(39.0))
                            .px(px(13.0))
                            .rounded(px(9.0))
                            .bg(rgb(0xffffff))
                            .border_1()
                            .border_color(rgb(0xe0e2e4))
                            .child(
                                Icon::new(IconName::Search)
                                    .size(IconSize::Sm)
                                    .color(rgb(0x999ea4)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(0x999ea4))
                                    .child("搜索项目、图片和工作流"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .size(px(34.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(9.0))
                                    .bg(accent)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .child("DC"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_xs().child("本地创作者"))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x8b9096))
                                            .child("个人工作区"),
                                    ),
                            ),
                    ),
            )
            .child(div().px(px(self.page_pad())).pb(px(54.0)).child(hero))
            .child(
                div()
                    .px(px(self.page_pad()))
                    .pb(px(54.0))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .justify_between()
                            .mb(px(17.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .child("最近项目"),
                                    )
                                    .child(
                                        div()
                                            .mt_1()
                                            .text_xs()
                                            .text_color(rgb(0x858a91))
                                            .child("继续上次未完成的创作"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(9.0))
                                    .text_color(rgb(0x92979d))
                                    .child(SharedString::from(self.recent_projects.count_label())),
                            ),
                    )
                    .child(recent),
            )
            .into_any_element()
    }

    fn render_models_page(&self, view: Entity<Self>, cx: &mut Context<Self>) -> AnyElement {
        let header = self.page_header("模型设置", "默认路由、API 服务与模型目录");
        let body: AnyElement = if self.model_panel.is_some() {
            div()
                .flex_1()
                .min_h(px(0.0))
                .child(self.model_panel_view(view, cx, true))
                .into_any_element()
        } else {
            self.render_unavailable("模型配置暂不可用", "核心尚未返回模型配置")
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .id("models-scroll")
            .overflow_y_scroll()
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_placeholder_page(
        &self,
        title: &'static str,
        description: &'static str,
    ) -> AnyElement {
        let header = self.page_header(title, description);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(
                div().px(px(42.0)).pb(px(48.0)).child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .min_h(px(330.0))
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(rgb(0xe4e6e8))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(rgb(0x3c4045))
                                        .child("数据暂不可用"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(0x969ba1))
                                        .child("等待对应核心数据接口接入；不会显示伪造数据。"),
                                ),
                        ),
                ),
            )
            .into_any_element()
    }

    fn render_unavailable(&self, title: &'static str, detail: &'static str) -> AnyElement {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .p(px(42.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(0x3c4045))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgb(0x969ba1))
                            .child(detail),
                    ),
            )
            .into_any_element()
    }
}

fn mini_node(label: &'static str, value: &'static str, bg: gpui::Rgba) -> Div {
    let mut node = div()
        .w(px(160.0))
        .p(px(12.0))
        .rounded(px(9.0))
        .bg(bg)
        .border_1()
        .border_color(rgb(0x40444a))
        .child(div().text_xs().text_color(rgb(0x8f949b)).child(label));
    if !value.is_empty() {
        node = node.child(
            div()
                .mt_1()
                .text_xs()
                .text_color(rgb(0xe8e9eb))
                .child(value),
        );
    }
    node
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shell_width = f32::from(window.bounds().size.width);
        let content: AnyElement = if self.page == AppPage::Canvas {
            self.render_canvas(cx)
        } else {
            self.render_app(cx)
        };
        let mut key_layer = div().relative().size_full().child(content);
        if let Some(feedback) = &self.export_feedback {
            let mut toast = div()
                .id("file-feedback")
                .role(gpui::Role::Status)
                .aria_label(feedback.message.clone())
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_h(px(38.0))
                .max_w(gpui::relative(0.9))
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(9.0))
                .border_1()
                .border_color(rgb(0x3a3d42))
                .bg(rgb(0x202226).opacity(0.94))
                .shadow_lg()
                .text_size(px(10.0))
                .text_color(rgb(0xf0f1f2))
                .child(div().size(px(7.0)).rounded_full().bg(rgb(0xff5f77)))
                .child(feedback.message.clone());
            if feedback.retry {
                toast = toast.child(
                    self.key_button(
                        "file-feedback-retry",
                        "重试保存文件",
                        "重试保存文件",
                        |editor, cx| editor.request_export(cx),
                        cx.entity(),
                    )
                    .px_2()
                    .h(px(24.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgb(0x60656c)),
                );
            }
            key_layer = key_layer.child(
                div()
                    .absolute()
                    .bottom(px(25.0))
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(toast),
            );
        }
        // The listener must wrap the scope: root focus targets the scope
        // itself, so a listener on its child never receives those keys.
        div()
            .size_full()
            .on_key_down(
                cx.listener(move |editor, event: &gpui::KeyDownEvent, window, cx| {
                    if editor.page != AppPage::Canvas {
                        if event.keystroke.key == "escape" {
                            editor.recent_projects.menu = None;
                            cx.notify();
                        }
                        return;
                    }
                    // While a card text field owns focus, Delete/Escape belong to
                    // the field, never to node deletion or menu closing.
                    let text_focused = editor.text_editor.as_ref().is_some_and(|state| {
                        state.input.read(cx).focus_handle(cx).is_focused(window)
                    });
                    if text_focused {
                        return;
                    }
                    let modifiers = event.keystroke.modifiers;
                    if modifiers.platform || modifiers.control {
                        let key = event.keystroke.key.to_ascii_lowercase();
                        if key == "c" || key == "v" {
                            editor.request_graph_clipboard(key == "v", cx);
                            cx.stop_propagation();
                            return;
                        }
                        if key == "a" {
                            editor.canvas.selection = editor
                                .scene
                                .nodes
                                .iter()
                                .map(|node| node.id.clone())
                                .collect();
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        if key == "z" || key == "y" {
                            editor.request_graph_history(key == "y" || modifiers.shift, cx);
                            cx.stop_propagation();
                            return;
                        }
                    }
                    match event.keystroke.key.as_str() {
                        "delete" | "backspace" => {
                            editor.delete_selection();
                            cx.stop_propagation();
                            cx.notify();
                        }
                        "escape" => {
                            editor.recent_projects.menu = None;
                            editor.add_menu_open = false;
                            editor.context_menu = None;
                            editor.discard_armed = false;
                            cx.notify();
                        }
                        _ => {}
                    }
                }),
            )
            .child(
                FocusScope::new(&self.focus)
                    .root()
                    .size_full()
                    .child(key_layer),
            )
    }
}

/// Parses a persisted `#rrggbb` colour; unknown values fall back to the type
/// accent so a bad document value can never make a card invisible.
fn parse_hex_color(value: &str) -> Option<Hsla> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into())
}

fn default_node_color(type_key: &str) -> Hsla {
    let hex = match type_key {
        "prompt" => 0xaaff00,
        "storyboard" => 0xf59e0b,
        "shot-list" => 0xfbbf24,
        "generator" => 0x7c5cff,
        "compositor" => 0xd879ff,
        "image" => 0x23c8ff,
        "layer-split" => 0x2dd4bf,
        "reference-folder" => 0x38bdf8,
        "note" => 0xffdb5c,
        "chat" => 0xfb7185,
        "video" => 0xf97316,
        "video-reference" => 0x38bdf8,
        "audio" => 0x14b8a6,
        _ => 0xaaff00,
    };
    rgb(hex).into()
}

fn node_accent(node: &crate::editor::scene::SceneNode) -> Hsla {
    node.color
        .as_deref()
        .and_then(parse_hex_color)
        .unwrap_or_else(|| default_node_color(&node.type_key))
}

/// `(c1, c2)` for the original horizontal cubic connection: bend is at least
/// 80 world units, otherwise 45% of |dx|.
fn connection_controls(from: Point, to: Point) -> (Point, Point) {
    let bend = 80.0_f32.max((to.x - from.x).abs() * 0.45);
    (
        Point::new(from.x + bend, from.y),
        Point::new(to.x - bend, to.y),
    )
}

fn connection_midpoint(from: Point, to: Point) -> Point {
    let (c1, c2) = connection_controls(from, to);
    Point::new(
        0.125 * from.x + 0.375 * c1.x + 0.375 * c2.x + 0.125 * to.x,
        0.125 * from.y + 0.375 * c1.y + 0.375 * c2.y + 0.125 * to.y,
    )
}

impl Editor {
    fn key_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: impl Into<SharedString>,
        child: impl IntoElement,
        on_activate: impl Fn(&mut Editor, &mut Context<Editor>) + 'static,
        view: Entity<Self>,
    ) -> gpui::Stateful<Div> {
        let label = label.into();
        let click_view = view.clone();
        let activate: Activate = std::rc::Rc::new(on_activate);
        let click_activate = activate.clone();
        let key_activate = activate.clone();
        div()
            .id(id)
            .tab_index(0)
            .aria_label(label)
            .role(gpui::Role::Button)
            .hover(|style| style.bg(rgb(0x363a3f)))
            .focus(|style| style.bg(rgb(0x3d4146)))
            .flex()
            .items_center()
            .justify_center()
            .on_click(move |_, _, cx| {
                click_view.update(cx, |editor, cx| click_activate(editor, cx));
            })
            .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    cx.stop_propagation();
                    view.update(cx, |editor, cx| key_activate(editor, cx));
                }
            })
            .child(child)
    }

    fn node_type_entry(&self, key: &str) -> Option<NodeTypeEntry> {
        NODE_TYPE_MENU
            .iter()
            .find(|entry| entry.key == key)
            .copied()
    }

    fn render_canvas(&self, cx: &mut Context<Self>) -> AnyElement {
        let tokens = canvas_tokens();
        let view = cx.entity();
        let paint_state = self.paint_state();
        let grid_dot = tokens.grid_dot;
        let focus_color = tokens.accent;
        let accent_color = tokens.accent;
        let canvas_bg = tokens.stage;
        let connection_color = tokens.connection;

        let paint_layer = canvas(
            move |bounds, _window, _cx| bounds,
            move |_bounds, bounds: Bounds<Pixels>, window, _cx| {
                let origin = bounds.origin;
                let to_point = |p: Point| point(origin.x + px(p.x), origin.y + px(p.y));
                let to_bounds = |rect: Rect| Bounds {
                    origin: point(origin.x + px(rect.x), origin.y + px(rect.y)),
                    size: size(px(rect.w), px(rect.h)),
                };
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                let spacing = 22.0_f32;
                let mut x = 0.0_f32;
                while x <= width {
                    let mut y = 0.0_f32;
                    while y <= height {
                        window.paint_quad(fill(
                            Bounds {
                                origin: point(origin.x + px(x), origin.y + px(y)),
                                size: size(px(1.0), px(1.0)),
                            },
                            grid_dot,
                        ));
                        y += spacing;
                    }
                    x += spacing;
                }
                let shade: Hsla = rgb(0x111216).into();
                for index in 0..10 {
                    let alpha = 0.018 * (10 - index) as f32;
                    let offset = index as f32 * 10.0;
                    let color = shade.opacity(alpha);
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(origin.x, origin.y + px(offset)),
                            size: size(px(width), px(10.0)),
                        },
                        color,
                    ));
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(origin.x, origin.y + px(height - offset - 10.0)),
                            size: size(px(width), px(10.0)),
                        },
                        color,
                    ));
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(origin.x + px(offset), origin.y),
                            size: size(px(10.0), px(height)),
                        },
                        color,
                    ));
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(origin.x + px(width - offset - 10.0), origin.y),
                            size: size(px(10.0), px(height)),
                        },
                        color,
                    ));
                }

                for (from, to) in &paint_state.connections {
                    let (c1, c2) = connection_controls(*from, *to);
                    let mut shadow = PathBuilder::stroke(px(5.0));
                    shadow.move_to(to_point(*from));
                    shadow.cubic_bezier_to(to_point(*to), to_point(c1), to_point(c2));
                    if let Ok(path) = shadow.build() {
                        window.paint_path(path, rgb(0x050607));
                    }
                    let mut builder = PathBuilder::stroke(px(2.25));
                    builder.move_to(to_point(*from));
                    builder.cubic_bezier_to(to_point(*to), to_point(c1), to_point(c2));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, connection_color);
                    }
                }
                if let Some((from, to)) = paint_state.selected_connection {
                    let (c1, c2) = connection_controls(from, to);
                    let mut builder = PathBuilder::stroke(px(3.0));
                    builder.move_to(to_point(from));
                    builder.cubic_bezier_to(to_point(to), to_point(c1), to_point(c2));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, focus_color);
                    }
                }
                for preview in &paint_state.previews {
                    window.paint_quad(outline(
                        to_bounds(*preview),
                        accent_color,
                        BorderStyle::Solid,
                    ));
                }
                if let Some((from, to)) = paint_state.connect_line {
                    let (c1, c2) = connection_controls(from, to);
                    let mut builder = PathBuilder::stroke(px(1.5));
                    builder.move_to(to_point(from));
                    builder.cubic_bezier_to(to_point(to), to_point(c1), to_point(c2));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, accent_color);
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        let mut canvas_area = div()
            .relative()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .bg(canvas_bg)
            .on_children_prepainted({
                let measure = view.downgrade();
                move |bounds, _window, cx| {
                    let Some(rect) = bounds.first().copied() else {
                        return;
                    };
                    let _ = measure.update(cx, |editor, cx| {
                        if editor.canvas_bounds != rect {
                            editor.canvas_bounds = rect;
                            cx.notify();
                        }
                    });
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|editor, event: &MouseDownEvent, window, cx| {
                    let local =
                        editor.local_at(f32::from(event.position.x), f32::from(event.position.y));
                    editor.pointer = local;
                    editor.clipboard_target = editor.canvas.canvas_to_world(local);
                    editor.context_menu = None;
                    editor.add_menu_open = false;
                    editor.generation_picker = None;
                    if editor.flow.cancel_waiting() {
                        editor.discard_armed = false;
                        editor.status = SharedString::from("关闭已取消：画布有新的操作，窗口保留");
                    }
                    editor.on_press(local, event.modifiers.shift);
                    editor.sync_text_editor(window, cx);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|editor, event: &MouseDownEvent, _, cx| {
                    let local =
                        editor.local_at(f32::from(event.position.x), f32::from(event.position.y));
                    editor.pointer = local;
                    let world = editor.canvas.canvas_to_world(local);
                    editor.clipboard_target = world;
                    editor.context_selection = editor.scene.node_at(world).is_some();
                    if let Some(node) = editor.scene.node_at(world)
                        && !editor.canvas.is_selected(&node.id)
                    {
                        editor.canvas.select_only(&node.id);
                    }
                    editor.context_menu = Some(local);
                    editor.add_menu_open = false;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|editor, event: &MouseMoveEvent, _, cx| {
                if editor.frozen_for_close() {
                    return;
                }
                if editor.canvas.drag.is_active() && !event.dragging() {
                    editor.canvas.cancel_drag();
                }
                let local =
                    editor.local_at(f32::from(event.position.x), f32::from(event.position.y));
                editor.pointer = local;
                editor.clipboard_target = editor.canvas.canvas_to_world(local);
                let hovered = editor
                    .scene
                    .node_at(editor.canvas.canvas_to_world(local))
                    .map(|node| node.id.clone());
                editor.canvas.set_hovered(hovered.as_deref());
                editor.canvas.update_pointer(local, hovered.as_deref());
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|editor, _: &MouseUpEvent, _, cx| {
                    editor.finish_gesture();
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|editor, _: &MouseUpEvent, _, cx| {
                    editor.finish_gesture();
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|editor, event: &ScrollEvent, _, cx| {
                editor.generation_picker = None;
                if editor.frozen_for_close() {
                    editor.status = SharedString::from("关闭已进入最终阶段：缩放未执行");
                    cx.notify();
                    return;
                }
                editor.cancel_nav_for_edit("视口有新的操作");
                let delta_y = match event.delta {
                    ScrollDelta::Pixels(delta) => f32::from(delta.y),
                    ScrollDelta::Lines(delta) => delta.y * WHEEL_LINE_PX,
                };
                let local =
                    editor.local_at(f32::from(event.position.x), f32::from(event.position.y));
                editor.pointer = local;
                let target = clamp_ui_zoom(
                    editor.canvas.viewport.zoom * (-delta_y * ZOOM_SENSITIVITY).exp(),
                );
                if apply_wheel_zoom(&mut editor.canvas.viewport, local, target) {
                    editor.note_zoom_changed();
                }
                cx.notify();
            }))
            .child(paint_layer);

        let nodes: Vec<crate::editor::scene::SceneNode> = self.scene.nodes.clone();
        for node in &nodes {
            canvas_area = canvas_area.child(self.node_card(node, view.clone(), cx));
        }
        if let Some(picker) = self.generation_picker.clone() {
            canvas_area = canvas_area.child(self.generation_picker_view(picker, view.clone()));
        }

        if let Some(id) = self.selected_connection.clone()
            && let Some(connection) = self.scene.connections.iter().find(|edge| edge.id == id)
            && let (Some(from), Some(to)) = (
                self.scene.node(&connection.from),
                self.scene.node(&connection.to),
            )
        {
            let mid = connection_midpoint(
                self.canvas
                    .viewport
                    .world_to_canvas(self.scene.output_port_world(from)),
                self.canvas
                    .viewport
                    .world_to_canvas(self.scene.input_port_world(to)),
            );
            let view = view.clone();
            let connection_id = id.clone();
            let button = self
                .key_button(
                    "edge-delete",
                    "删除所选连线",
                    div()
                        .text_size(px(10.0))
                        .text_color(tokens.accent)
                        .child("×"),
                    move |editor, cx| {
                        if editor
                            .submit(EditorCommand::Disconnect {
                                connection_id: connection_id.clone(),
                            })
                            .is_some()
                        {
                            editor.selected_connection = None;
                        }
                        cx.notify();
                    },
                    view,
                )
                .size(px(18.0))
                .rounded_full()
                .bg(rgb(0x24272a))
                .border_1()
                .border_color(tokens.accent);
            canvas_area = canvas_area.child(
                div()
                    .absolute()
                    .left(px(mid.x - 9.0))
                    .top(px(mid.y - 9.0))
                    .child(button),
            );
        }

        canvas_area = canvas_area
            .child(self.canvas_toolbar(view.clone()))
            .child(self.view_controls(view.clone()))
            .when(self.shell_width > 1120.0, |el| el.child(self.minimap()))
            .child(
                div()
                    .absolute()
                    .left(px(17.0))
                    .bottom(px(15.0))
                    .text_size(px(7.0))
                    .text_color(rgb(0x575d64))
                    .child(
                        "滚轮缩放 · 空白拖动框选 · Space/中键拖动画布 · 端口拖动连线 · 多选图片后右键组成文件夹",
                    ),
            );
        if self.add_menu_open {
            canvas_area = canvas_area.child(self.add_node_menu(view.clone()));
        }
        if self.context_menu.is_some() {
            canvas_area = canvas_area.child(self.context_menu(view.clone()));
        }

        let notice = self.visible_notice();
        let mut notice_bar = div();
        if let Some(text) = notice {
            let access_notice = self.problem.is_none()
                && self.task_failure_notice().is_none()
                && !self.recent_projects.access_failures.is_empty();
            let retry = {
                let view = view.clone();
                self.key_button(
                    "banner-retry-save",
                    "重试保存",
                    div()
                        .text_size(px(9.0))
                        .text_color(rgb(0xf2a0a6))
                        .child("重试保存"),
                    |editor, cx| {
                        editor.request_save(cx);
                        cx.notify();
                    },
                    view,
                )
                .ml(px(10.0))
                .px(px(8.0))
                .h(px(18.0))
                .rounded(px(5.0))
                .border_1()
                .border_color(rgb(0x6c3a40))
            };
            let mut row = div()
                .min_h(px(24.0))
                .px_3()
                .py_1()
                .flex()
                .items_center()
                .bg(rgb(0x3a2226))
                .text_size(px(10.0))
                .text_color(rgb(0xf2a0a6))
                .child(text);
            if self.has_retry_save() {
                row = row.child(retry);
            }
            if access_notice {
                row = row.child(
                    self.key_button(
                        "banner-recent-access-home",
                        "返回文件页重试最近记录",
                        "返回文件页重试",
                        |editor, cx| editor.request_back(cx),
                        view.clone(),
                    )
                    .ml(px(10.0))
                    .px(px(8.0))
                    .h(px(18.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgb(0x6c3a40)),
                );
            } else if self.session_open && !self.frozen_for_close() {
                let view = view.clone();
                let label = if self.discard_armed {
                    "再次点击放弃并关闭"
                } else {
                    "放弃并关闭"
                };
                row = row.child(
                    self.key_button(
                        "banner-discard-close",
                        label,
                        div()
                            .text_size(px(9.0))
                            .text_color(rgb(0xf2a0a6))
                            .child(label),
                        |editor, cx| {
                            editor.request_discard_close(cx);
                            cx.notify();
                        },
                        view,
                    )
                    .ml(px(10.0))
                    .px(px(8.0))
                    .h(px(18.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgb(0x6c3a40)),
                );
            }
            if self.candidate_cleanup.is_some() {
                let view = view.clone();
                row = row.child(
                    self.key_button(
                        "banner-retry-release",
                        "重试释放候选",
                        div()
                            .text_size(px(9.0))
                            .text_color(rgb(0xf2a0a6))
                            .child("重试释放候选"),
                        |editor, cx| {
                            editor.request_candidate_release_retry(cx);
                        },
                        view,
                    )
                    .ml(px(10.0))
                    .px(px(8.0))
                    .h(px(18.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgb(0x6c3a40)),
                );
            }
            notice_bar = row;
        }

        let topbar = self.canvas_topbar(view.clone(), cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(tokens.workspace)
            .child(topbar)
            .child(notice_bar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(canvas_area),
            )
            .into_any_element()
    }

    fn node_card(
        &self,
        node: &crate::editor::scene::SceneNode,
        view: Entity<Self>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = canvas_tokens();
        let metrics = NodeMetrics::from_zoom(self.canvas.viewport.zoom);
        let rect = self.scene.canvas_rect(node, self.canvas.viewport);
        let selected = self.canvas.is_selected(&node.id);
        let accent = node_accent(node);
        let border = if selected { accent } else { tokens.node_border };
        // §12: the face bounds body overflow; the outer node frame stays
        // unclipped so the ports can extend past the edge as in React.
        let mut card = div()
            .id(SharedString::from(format!("node-{}", node.id)))
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w.max(1.0)))
            .h(px(rect.h.max(1.0)));
        let mut face = div()
            .size_full()
            .rounded(metrics.px(10.0))
            .bg(tokens.node_bg)
            .border_1()
            .border_t(metrics.px(2.0))
            .border_color(border)
            .overflow_hidden()
            .flex()
            .flex_col();
        if selected {
            face = face
                .border_2()
                .border_t(metrics.px(2.0))
                .border_color(accent);
        }
        if node.type_key == "reference-folder" {
            let id = node.id.clone();
            let expected_files = node.image_files.clone();
            let drop_view = view.clone();
            card = card.on_drop(move |paths: &ExternalPaths, _, cx| {
                drop_view.update(cx, |editor, cx| {
                    editor.drop_folder_images(id.clone(), expected_files.clone(), paths, cx);
                });
            });
            let ready = self.history_available()
                && self.graph_action_request.is_none()
                && self.graph_action_intent.is_none()
                && node.image_files.len() < MAX_FOLDER_IMAGES;
            if ready {
                face = face.drag_over::<ExternalPaths>(move |style, paths, _, _| {
                    if paths.0.iter().any(|path| is_importable_image(path)) {
                        style.border_2().border_color(accent)
                    } else {
                        style
                    }
                });
            }
        }
        // Original semantic CSS hides `.node-header-actions` below 0.75.
        let delete = (!metrics.semantic()).then(|| {
            let view = view.clone();
            let id = node.id.clone();
            self.key_button(
                SharedString::from(format!("node-delete-{}", node.id)),
                "删除节点",
                Icon::new(IconName::X)
                    .size(IconSize::Xs)
                    .scale(metrics.scale)
                    .color(tokens.fg_muted),
                move |editor, cx| {
                    editor.submit(EditorCommand::DeleteNodes {
                        nodes: vec![id.clone()],
                    });
                    cx.notify();
                },
                view,
            )
            .size(metrics.px(24.0))
            .rounded(metrics.px(5.0))
        });
        let icon_block = div()
            .size(metrics.px(25.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(metrics.px(6.0))
            .bg(accent.opacity(0.12))
            .child(
                self.node_type_entry(&node.type_key)
                    .map(|entry| {
                        entry
                            .graphic()
                            .size(metrics.icon_size())
                            .scale(metrics.scale)
                            .color(accent)
                    })
                    .unwrap_or_else(|| {
                        Icon::new(IconName::Frame)
                            .size(metrics.icon_size())
                            .scale(metrics.scale)
                            .color(accent)
                    }),
            );
        let mut header = div()
            .h(metrics.px(45.0))
            .flex_shrink_0()
            .px(metrics.px(8.0))
            .flex()
            .items_center()
            .gap(metrics.px(8.0))
            .border_b_1()
            .border_color(tokens.border)
            .child(icon_block)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics.px(11.0))
                    .text_color(tokens.fg)
                    .child(SharedString::from(node.title.clone())),
            );
        if let Some(delete) = delete {
            header = header.child(delete);
        }
        face = face.child(header);
        let body = match node.type_key.as_str() {
            "prompt" | "note" => self.node_text_body(node, view.clone(), cx, metrics),
            "image" => self.node_image_body(node, view.clone(), &tokens, metrics),
            "generator" => self.node_generator_body(node, view.clone(), cx, metrics),
            "reference-folder" => self.node_reference_folder_body(node, view.clone(), metrics),
            _ => self.node_placeholder_body(node, &tokens, metrics),
        };
        face = face.child(body);
        card = card.child(face).child(
            // Match CSS border-top on the rounded outline. A rectangular child
            // strip leaks past the face because GPUI has no rounded child clip.
            canvas(
                |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    window.paint_quad(gpui::quad(
                        bounds,
                        metrics.px(10.0),
                        gpui::transparent_black(),
                        gpui::Edges {
                            top: metrics.px(2.0),
                            ..Default::default()
                        },
                        accent,
                        BorderStyle::Solid,
                    ));
                },
            )
            .absolute()
            .inset_0(),
        );
        let port_size = metrics.px(12.0);
        let port_inset = metrics.px(-6.0);
        let port_y = (rect.h / 2.0 - 6.0 * metrics.scale).max(0.0);
        card = card
            .child(
                div()
                    .absolute()
                    .left(port_inset)
                    .top(px(port_y))
                    .size(port_size)
                    .rounded_full()
                    .bg(tokens.node_bg)
                    .border_1()
                    .border_color(accent),
            )
            .child(
                div()
                    .absolute()
                    .right(port_inset)
                    .top(px(port_y))
                    .size(port_size)
                    .rounded_full()
                    .bg(tokens.node_bg)
                    .border_1()
                    .border_color(accent),
            );
        if selected {
            card = card.child(
                div()
                    .absolute()
                    .right(metrics.px(3.0))
                    .bottom(metrics.px(3.0))
                    .size(metrics.px(13.0))
                    .rounded(metrics.px(3.0))
                    .border_1()
                    .border_color(accent),
            );
        }
        card.into_any_element()
    }

    fn node_text_body(
        &self,
        node: &crate::editor::scene::SceneNode,
        view: Entity<Self>,
        cx: &mut Context<Self>,
        metrics: NodeMetrics,
    ) -> Div {
        let tokens = canvas_tokens();
        let editing = self
            .text_editor
            .as_ref()
            .is_some_and(|editor| editor.node == node.id);
        let mut body = div()
            .flex_1()
            .min_h(px(0.0))
            .p(metrics.px(8.0))
            .flex()
            .flex_col()
            .gap(metrics.px(4.0));
        if editing {
            if let Some(editor) = self.text_editor.as_ref() {
                let space = TextSpace::new(
                    node.rect.w,
                    node.rect.h,
                    metrics.scale,
                    self.canvas.is_selected(&node.id),
                    node.type_key == "prompt",
                );
                let input = text_frame(
                    editor.input.clone(),
                    space,
                    self.frozen_for_close(),
                    [tokens.border, tokens.node_bg, tokens.fg],
                    cx,
                );
                body = body.child(input);
            }
        } else {
            let text = node.text.clone().unwrap_or_default();
            body = body.child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .text_size(metrics.px(11.0))
                    .text_color(if text.is_empty() {
                        tokens.fg_muted
                    } else {
                        tokens.fg
                    })
                    .child(SharedString::from(if text.is_empty() {
                        String::from("点击节点编辑文本…")
                    } else {
                        text
                    })),
            );
        }
        // Original semantic CSS hides `.prompt-node-body > div:last-child`.
        if node.type_key == "prompt" && !metrics.semantic() {
            let count = node.text.as_ref().map_or(0, |text| text.chars().count());
            let view = view.clone();
            let apply = self
                .key_button(
                    SharedString::from(format!("node-apply-{}", node.id)),
                    "应用文本",
                    div()
                        .text_size(metrics.px(10.0))
                        .text_color(tokens.fg)
                        .child("应用文本"),
                    |editor, cx| {
                        editor.commit_text(cx);
                        cx.notify();
                    },
                    view,
                )
                .h(metrics.px(22.0))
                .px(metrics.px(8.0))
                .rounded(metrics.px(5.0))
                .border_1()
                .border_color(tokens.border);
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(metrics.px(10.0))
                    .text_color(tokens.fg_muted)
                    .child(SharedString::from(format!("{count} 字")))
                    .child(apply),
            );
        }
        body
    }

    fn node_image_body(
        &self,
        node: &crate::editor::scene::SceneNode,
        view: Entity<Self>,
        tokens: &crate::palette::CanvasTokens,
        metrics: NodeMetrics,
    ) -> Div {
        let body = div()
            .flex_1()
            .min_h(px(0.0))
            .p(metrics.px(8.0))
            .flex()
            .flex_col()
            .overflow_hidden();
        if let Some(status @ ("queued" | "generating" | "failed")) =
            node.generation_status.as_deref()
        {
            return body.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(metrics.px(10.0))
                    .text_color(tokens.fg_muted)
                    .child(match status {
                        "queued" => "等待生成",
                        "generating" => "正在生成图片",
                        _ => "生成失败，请重新生成",
                    }),
            );
        }
        let Some(file) = &node.image_file else {
            let enabled = self.history_available()
                && self.graph_action_intent.is_none()
                && self.graph_action_request.is_none()
                && !self.canvas.drag.is_active();
            let key = SharedString::from(format!("image-select-{}", node.id));
            let select = if enabled {
                let id = node.id.clone();
                self.key_button(
                    key,
                    "选择图片",
                    "选择图片",
                    move |editor, cx| {
                        editor.request_node_images(
                            ImageImportTarget::Image {
                                node: id.clone(),
                                expected_file: None,
                            },
                            None,
                            cx,
                        );
                    },
                    view,
                )
            } else {
                div()
                    .id(key)
                    .role(gpui::Role::Button)
                    .aria_label("选择图片")
                    .aria_description("请先完成当前画布操作")
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("选择图片")
                    .opacity(0.45)
            };
            return body.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(metrics.px(8.0))
                    .rounded(metrics.px(7.0))
                    .bg(rgb(0x191b1e))
                    .text_color(rgb(0xaab0b7))
                    .child(
                        Icon::new(IconName::Upload)
                            .size(IconSize::Md)
                            .scale(metrics.scale),
                    )
                    .child(
                        div()
                            .text_size(metrics.px(10.0))
                            .text_color(rgb(0xdfe2e5))
                            .child("导入本地参考图"),
                    )
                    .child(
                        div()
                            .max_w(metrics.px(205.0))
                            .text_size(metrics.px(7.0))
                            .text_color(rgb(0x747b83))
                            .child("支持 PNG、JPG、WEBP，可一次选择多张"),
                    )
                    .child(
                        select
                            .h(metrics.px(28.0))
                            .px(metrics.px(12.0))
                            .rounded(metrics.px(6.0))
                            .text_size(metrics.px(8.0))
                            .text_color(rgb(0xffffff))
                            .bg(node_accent(node))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                    ),
            );
        };
        if let Some(image) = self.images.get(file) {
            body.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .rounded(metrics.px(7.0))
                    .bg(rgb(0x16181b))
                    .child(
                        img(image.clone())
                            .absolute()
                            .inset_0()
                            .size_full()
                            .rounded(metrics.px(7.0))
                            .object_fit(ObjectFit::Contain),
                    ),
            )
        } else if let Some(error) = self.image_errors.get(file) {
            body.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(metrics.px(8.0))
                    .text_size(metrics.px(10.0))
                    .text_color(tokens.fg_muted)
                    .child(SharedString::from(format!("图片不可用：{error}"))),
            )
        } else {
            body.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(metrics.px(10.0))
                    .text_color(tokens.fg_muted)
                    .child("图片加载中…"),
            )
        }
    }

    fn node_reference_folder_body(
        &self,
        node: &crate::editor::scene::SceneNode,
        view: Entity<Self>,
        metrics: NodeMetrics,
    ) -> Div {
        let tokens = canvas_tokens();
        let id = node.id.clone();
        let collapsed = node.collapsed;
        let summary = if node.image_files.is_empty() {
            String::from("文件夹为空，可选择或拖入多张图片")
        } else {
            format!(
                "{} 张参考图 · 可整体连接生成、合成或视频节点",
                node.image_files.len()
            )
        };
        let mut body = div()
            .flex_1()
            .min_h(px(0.0))
            .p(metrics.px(10.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics.px(7.0))
                    .h(metrics.px(31.0))
                    .flex_shrink_0()
                    .px(metrics.px(5.0))
                    .rounded(metrics.px(7.0))
                    .bg(rgb(0x1c1e21))
                    .border_1()
                    .border_color(rgb(0x393d42))
                    .child(
                        Icon::new(IconName::FolderOpen)
                            .size(IconSize::Xs)
                            .color(rgb(0x38bdf8)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(metrics.px(8.0))
                            .text_color(tokens.fg_muted)
                            .child(summary),
                    )
                    .child(
                        self.key_button(
                            SharedString::from(format!("folder-toggle-{}", node.id)),
                            if collapsed {
                                "展开参考图文件夹"
                            } else {
                                "折叠参考图文件夹"
                            },
                            Icon::new(if collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(IconSize::Xs)
                            .color(tokens.fg_muted),
                            move |editor, cx| {
                                editor.submit(EditorCommand::SetFolderCollapsed {
                                    node: id.clone(),
                                    collapsed: !collapsed,
                                });
                                cx.notify();
                            },
                            view.clone(),
                        )
                        .size(metrics.px(23.0)),
                    ),
            );
        if !collapsed {
            let expected_files = Arc::new(node.image_files.clone());
            let side = ((node.rect.w - 32.0) / 3.0).max(1.0);
            let mut grid = div()
                .id(SharedString::from(format!("folder-grid-{}", node.id)))
                .flex_1()
                .min_h(px(0.0))
                .mt(metrics.px(8.0))
                .grid()
                .grid_cols(3)
                .gap(metrics.px(6.0))
                .overflow_y_scroll()
                .on_scroll(|_, _, cx| cx.stop_propagation());
            for (index, file) in node.image_files.iter().enumerate() {
                let group = SharedString::from(format!("folder-item-{}-{index}", node.id));
                let content = if let Some(image) = self.images.get(file) {
                    img(image.clone())
                        .size_full()
                        .rounded((metrics.px(6.0) - px(1.0)).max(px(0.0)))
                        .object_fit(ObjectFit::Cover)
                        .into_any_element()
                } else {
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(metrics.px(8.0))
                        .text_color(tokens.fg_muted)
                        .child(if self.image_errors.contains_key(file) {
                            "图片不可用"
                        } else {
                            "加载中…"
                        })
                        .into_any_element()
                };
                grid = grid.child(
                    div()
                        .group(group.clone())
                        .relative()
                        .h(metrics.px(side))
                        .overflow_hidden()
                        .rounded(metrics.px(6.0))
                        .bg(rgb(0x1a1c20))
                        .border_1()
                        .border_color(rgb(0x3a3e43))
                        .child(content)
                        .child(
                            div()
                                .absolute()
                                .top(metrics.px(5.0))
                                .left(metrics.px(5.0))
                                .px(metrics.px(4.0))
                                .rounded(metrics.px(5.0))
                                .bg(rgb(0x111111))
                                .text_size(metrics.px(7.0))
                                .text_color(rgb(0xffffff))
                                .child(format!("{}", index + 1)),
                        )
                        .child(self.folder_image_actions(
                            node,
                            index,
                            expected_files.clone(),
                            group,
                            view.clone(),
                            metrics,
                        )),
                );
            }
            let full = node.image_files.len() >= MAX_FOLDER_IMAGES;
            let enabled = !full
                && self.history_available()
                && self.graph_action_request.is_none()
                && self.graph_action_intent.is_none()
                && !self.canvas.drag.is_active();
            let label = if full {
                "已达到 50 张上限"
            } else {
                "添加参考图"
            };
            let graphic = div()
                .flex()
                .items_center()
                .gap(metrics.px(5.0))
                .child(
                    Icon::new(IconName::Plus)
                        .size(IconSize::Xs)
                        .scale(metrics.scale),
                )
                .child(label);
            let key = SharedString::from(format!("folder-add-{}", node.id));
            let add = if enabled {
                let id = node.id.clone();
                let files = expected_files.clone();
                self.key_button(
                    key,
                    label,
                    graphic,
                    move |editor, cx| {
                        editor.request_folder_import(id.clone(), files.as_ref().clone(), None, cx);
                    },
                    view,
                )
            } else {
                div()
                    .id(key)
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .aria_description(if full {
                        "每个文件夹最多 50 张图片"
                    } else {
                        "请先完成当前画布操作"
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(graphic)
                    .opacity(0.45)
            };
            body = body.child(grid).child(
                add.w_full()
                    .h(metrics.px(30.0))
                    .flex_shrink_0()
                    .mt(metrics.px(8.0))
                    .rounded(metrics.px(7.0))
                    .border_1()
                    .border_dashed()
                    .border_color(node_accent(node).opacity(0.5))
                    .bg(node_accent(node).opacity(0.09))
                    .text_color(node_accent(node))
                    .text_size(metrics.px(8.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            );
        }
        body
    }

    fn folder_image_actions(
        &self,
        node: &crate::editor::scene::SceneNode,
        index: usize,
        expected_files: Arc<Vec<String>>,
        group: SharedString,
        view: Entity<Self>,
        metrics: NodeMetrics,
    ) -> Div {
        let ready = self.history_available()
            && self.graph_action_request.is_none()
            && self.graph_action_intent.is_none()
            && !self.canvas.drag.is_active();
        let mut bar = div()
            .absolute()
            .left(metrics.px(4.0))
            .right(metrics.px(4.0))
            .bottom(metrics.px(4.0))
            .p(metrics.px(2.0))
            .grid()
            .grid_cols(3)
            .gap(metrics.px(2.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (action, icon, label, boundary) in [
            (
                FolderImageAction::Earlier,
                IconName::ChevronLeft,
                "前移",
                index == 0,
            ),
            (
                FolderImageAction::Later,
                IconName::ChevronRight,
                "后移",
                index + 1 == node.image_files.len(),
            ),
            (
                FolderImageAction::Remove,
                IconName::Trash2,
                "移出文件夹",
                false,
            ),
        ] {
            let enabled = ready && !boundary;
            let key = SharedString::from(format!("folder-action-{}-{index}-{label}", node.id));
            let accessible = SharedString::from(format!("{label}：参考图 {}", index + 1));
            let graphic = Icon::new(icon)
                .size(IconSize::Xs)
                .scale(metrics.scale)
                .color(rgb(0xd5d9dc));
            let button = if enabled {
                let id = node.id.clone();
                let files = expected_files.clone();
                self.key_button(
                    key,
                    accessible,
                    graphic,
                    move |editor, cx| {
                        editor.request_folder_image(
                            id.clone(),
                            files.as_ref().clone(),
                            index,
                            action,
                            cx,
                        )
                    },
                    view.clone(),
                )
                .focus(|style| style.opacity(1.0).bg(rgb(0x3d4146)))
            } else {
                div()
                    .id(key)
                    .role(gpui::Role::Button)
                    .aria_label(accessible)
                    .aria_description(if boundary {
                        "已位于列表边界"
                    } else {
                        "请先完成当前画布操作"
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(graphic)
            };
            bar = bar.child(
                button
                    .h(metrics.px(20.0))
                    .rounded(metrics.px(4.0))
                    .bg(gpui::rgba(0x111111dd))
                    .opacity(0.0)
                    .group_hover(group.clone(), move |style| {
                        style.opacity(if enabled { 1.0 } else { 0.25 })
                    }),
            );
        }
        bar
    }

    fn node_generator_body(
        &self,
        node: &crate::editor::scene::SceneNode,
        view: Entity<Self>,
        _cx: &mut Context<Self>,
        metrics: NodeMetrics,
    ) -> Div {
        let tokens = canvas_tokens();
        let config = self.generation_config.config.as_ref();
        let catalog = self.generation_config.catalog.as_ref();
        let template = match node.model_key.as_deref() {
            Some(key) => config.and_then(|config| {
                catalog.and_then(|catalog| template_for_model(config, catalog, key))
            }),
            None => config.and_then(|config| {
                catalog.and_then(|catalog| default_route_first_template(config, catalog))
            }),
        };
        let model_label = generation_model_label(node, config);
        let size_value = effective_size(node, template);
        let size_label = size_value.clone().unwrap_or_else(|| String::from("未选择"));
        let count = node.generation_count.unwrap_or(1);
        let references = reference_images(&self.scene, &node.id);
        let active = self.generation_intent.is_some();

        let model_options = {
            let mut options = vec![GenerationPickerOption {
                label: String::from("跟随默认"),
                setting: GenerationSetting::Model(None),
            }];
            if let Some(config) = config {
                for ModelChoice {
                    key,
                    label,
                    available: _,
                } in model_choices(config)
                {
                    options.push(GenerationPickerOption {
                        label,
                        setting: GenerationSetting::Model(Some(key)),
                    });
                }
            }
            if let Some(key) = node.model_key.as_deref()
                && !options
                    .iter()
                    .any(|option| option.setting == GenerationSetting::Model(Some(key.to_owned())))
            {
                // §12: a confirmed-but-disabled explicit model is not "未在配置".
                // Reuse the same DTO/eligibility projection as the button label.
                options.insert(
                    1,
                    GenerationPickerOption {
                        label: format!(
                            "当前显式模型 · {}",
                            explicit_picker_fallback_label(key, config)
                        ),
                        setting: GenerationSetting::Model(Some(key.to_owned())),
                    },
                );
            }
            options
        };
        let size_options: Vec<GenerationPickerOption> = size_choices(node, template)
            .into_iter()
            .map(|(value, label)| GenerationPickerOption {
                label,
                setting: GenerationSetting::Size(value),
            })
            .collect();
        let count_options: Vec<GenerationPickerOption> = (1..=MAX_GENERATION_ROWS as u8)
            .map(|value| GenerationPickerOption {
                label: format!("{value} 张"),
                setting: GenerationSetting::Count(value),
            })
            .collect();

        let field_button = |id: String,
                            aria: &'static str,
                            text: String,
                            field: GenerationPickerField,
                            options: Vec<GenerationPickerOption>|
         -> gpui::Stateful<Div> {
            let node_id = node.id.clone();
            let view = view.clone();
            self.key_button(
                SharedString::from(id),
                aria,
                div()
                    .w_full()
                    .px(metrics.px(6.0))
                    .py(metrics.px(3.0))
                    .rounded(metrics.px(4.0))
                    .bg(tokens.node_border)
                    .text_size(metrics.px(9.0))
                    .text_color(tokens.fg)
                    .child(SharedString::from(text)),
                move |editor, cx| {
                    editor.open_generation_picker(node_id.clone(), field, options.clone(), cx);
                },
                view,
            )
        };
        let model_button = field_button(
            format!("generator-model-{}", node.id),
            "选择图片模型",
            format!("模型：{model_label}"),
            GenerationPickerField::Model,
            model_options,
        );
        let size_button = field_button(
            format!("generator-size-{}", node.id),
            "选择图片尺寸",
            format!("尺寸：{size_label}"),
            GenerationPickerField::Size,
            size_options,
        );
        let count_button = field_button(
            format!("generator-count-{}", node.id),
            "选择生成数量",
            format!("数量：{count}"),
            GenerationPickerField::Count,
            count_options,
        );

        let mut strip = div()
            .flex()
            .items_center()
            .gap(metrics.px(4.0))
            .h(metrics.px(28.0))
            .overflow_hidden();
        if references.is_empty() {
            // Original semantic CSS hides the empty `.reference-count` box.
            if !metrics.semantic() {
                strip = strip.child(
                    div()
                        .text_size(metrics.px(9.0))
                        .text_color(tokens.fg_muted)
                        .child(if node.model_key.is_some() {
                            "未连接参考图，将执行文生图"
                        } else {
                            "未连接参考图，将执行文生图（跟随默认）"
                        }),
                );
            }
        }
        for (index, reference) in references.iter().enumerate() {
            let thumb = if let Some(image) = self.images.get(&reference.file_name) {
                div()
                    .size(metrics.px(24.0))
                    .flex_shrink_0()
                    .rounded(metrics.px(4.0))
                    .overflow_hidden()
                    .child(
                        img(image.clone())
                            .size_full()
                            .rounded(metrics.px(4.0))
                            .object_fit(ObjectFit::Cover),
                    )
            } else {
                div()
                    .size(metrics.px(24.0))
                    .flex_shrink_0()
                    .rounded(metrics.px(4.0))
                    .bg(tokens.node_border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(metrics.px(8.0))
                    .child(SharedString::from(format!("{}", index + 1)))
            };
            strip = strip.child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics.px(2.0))
                    .child(thumb)
                    .child(
                        div()
                            .text_size(metrics.px(8.0))
                            .text_color(tokens.fg_muted)
                            .child(SharedString::from(format!("@参考图{}", index + 1))),
                    ),
            );
        }

        let generate = {
            let node_id = node.id.clone();
            let view = view.clone();
            let label = if active {
                "生成编排中…"
            } else {
                "生成图片"
            };
            self.key_button(
                SharedString::from(format!("node-generate-{}", node.id)),
                "生成图片",
                div().child(SharedString::from(label)),
                move |editor, cx| {
                    editor.begin_generation(node_id.clone(), cx);
                },
                view,
            )
            .h(metrics.px(26.0))
            .w_full()
            .rounded(metrics.px(6.0))
            .bg(if active {
                tokens.node_border
            } else {
                tokens.accent
            })
            .text_size(metrics.px(10.0))
            .text_color(tokens.fg)
            .opacity(if active { 0.65 } else { 1.0 })
        };

        let mut body = div()
            .flex_1()
            .min_h(px(0.0))
            .p(metrics.px(8.0))
            .flex()
            .flex_col()
            .gap(metrics.px(4.0))
            .text_size(metrics.px(10.0))
            .text_color(tokens.fg_muted)
            // The original generator body has no stored-subtitle line: the
            // model/size controls are the current state. Never show the stale
            // creation placeholder as if it were the confirmed model.
            .child(strip)
            .child(model_button)
            .child(
                div()
                    .flex()
                    .gap(metrics.px(4.0))
                    .child(div().flex_1().min_w(px(0.0)).child(size_button))
                    .child(div().w(metrics.px(74.0)).child(count_button)),
            );
        // Original semantic CSS hides `.node-workflow-status`.
        if !metrics.semantic() {
            body = body.child(
                div()
                    .h(metrics.px(12.0))
                    .truncate()
                    .text_size(metrics.px(9.0))
                    .child(SharedString::from(format!(
                        "状态：{}",
                        node.generation_status
                            .clone()
                            .unwrap_or_else(|| String::from("空闲"))
                    ))),
            );
        }
        body.child(generate)
    }

    fn node_placeholder_body(
        &self,
        node: &crate::editor::scene::SceneNode,
        tokens: &crate::palette::CanvasTokens,
        metrics: NodeMetrics,
    ) -> Div {
        div()
            .flex_1()
            .min_h(px(0.0))
            .p(metrics.px(8.0))
            .flex()
            .flex_col()
            .gap(metrics.px(4.0))
            .text_size(metrics.px(10.0))
            .text_color(tokens.fg_muted)
            .child(SharedString::from(
                node.subtitle.clone().unwrap_or_default(),
            ))
            .child(SharedString::from(format!(
                "{} · 编辑面板将在下一批接入",
                node.kind
            )))
    }

    fn canvas_toolbar(&self, view: Entity<Self>) -> Div {
        let tokens = canvas_tokens();
        let select = {
            let view = view.clone();
            self.key_button(
                "tool-select",
                "选择与框选",
                Icon::new(IconName::MousePointer2).size(IconSize::Md).color(
                    if self.tool == CanvasTool::Select {
                        tokens.fg
                    } else {
                        tokens.fg_muted
                    },
                ),
                |editor, _| editor.tool = CanvasTool::Select,
                view,
            )
            .size(px(34.0))
            .rounded(px(7.0))
            .when(self.tool == CanvasTool::Select, |el| el.bg(rgb(0x363a3f)))
        };
        let hand = {
            let view = view.clone();
            self.key_button(
                "tool-hand",
                "抓手",
                Icon::new(IconName::Hand).size(IconSize::Md).color(
                    if self.tool == CanvasTool::Hand {
                        tokens.fg
                    } else {
                        tokens.fg_muted
                    },
                ),
                |editor, _| editor.tool = CanvasTool::Hand,
                view,
            )
            .size(px(34.0))
            .rounded(px(7.0))
            .when(self.tool == CanvasTool::Hand, |el| el.bg(rgb(0x363a3f)))
        };
        let add = {
            let view = view.clone();
            self.key_button(
                "tool-add",
                "添加节点",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::Plus).size(IconSize::Md).color(
                        if self.add_menu_open {
                            rgb(0x141614).into()
                        } else {
                            tokens.fg_muted
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(9.0))
                            .text_color(if self.add_menu_open {
                                rgb(0x141614).into()
                            } else {
                                tokens.fg
                            })
                            .child("添加节点"),
                    )
                    .child(Icon::new(IconName::ChevronDown).size(IconSize::Xs).color(
                        if self.add_menu_open {
                            rgb(0x141614).into()
                        } else {
                            tokens.fg_muted
                        },
                    )),
                |editor, _| editor.add_menu_open = !editor.add_menu_open,
                view,
            )
            .h(px(34.0))
            .px(px(9.0))
            .rounded(px(7.0))
            .when(self.add_menu_open, |el| el.bg(tokens.accent))
        };
        let arrange = div()
            .id("tool-arrange")
            .aria_label("自动整理节点（待接入，已禁用）")
            .size(px(34.0))
            .flex()
            .items_center()
            .justify_center()
            .opacity(0.35)
            .child(
                Icon::new(IconName::LayoutGrid)
                    .size(IconSize::Md)
                    .color(tokens.fg_muted),
            );
        let help = {
            let view = view.clone();
            self.key_button(
                "tool-help",
                "帮助",
                Icon::new(IconName::CircleHelp)
                    .size(IconSize::Md)
                    .color(tokens.fg_muted),
                |editor, _| {
                    editor.status = SharedString::from(
                        "快捷键：拖动端口连接；多选图片后右键可组成文件夹；⌘/Ctrl+C/V 复制粘贴；Delete 删除",
                    );
                },
                view,
            )
            .size(px(34.0))
            .rounded(px(7.0))
        };
        div()
            .absolute()
            .bottom(px(20.0))
            .left(px(0.0))
            .right(px(0.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .h(px(45.0))
                    .p(px(5.0))
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(10.0))
                    .bg(rgb(0x24272a))
                    .border_1()
                    .border_color(rgb(0x40444a))
                    .child(select)
                    .child(hand)
                    .child(div().w(px(1.0)).h(px(22.0)).mx_1().bg(rgb(0x3d4146)))
                    .child(add)
                    .child(div().w(px(1.0)).h(px(22.0)).mx_1().bg(rgb(0x3d4146)))
                    .child(arrange)
                    .child(help)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            )
    }

    fn add_node_menu(&self, view: Entity<Self>) -> Div {
        let tokens = canvas_tokens();
        let mut menu = div()
            .absolute()
            .bottom(px(72.0))
            .left(px(0.0))
            .right(px(0.0))
            .flex()
            .justify_center();
        let mut panel = div()
            .id("add-node-menu")
            .w(px(245.0))
            .max_h(px(520.0))
            .overflow_y_scroll()
            .p(px(8.0))
            .rounded(px(10.0))
            .bg(rgb(0x25282c))
            .border_1()
            .border_color(rgb(0x41454b))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(9.0))
                    .py(px(7.0))
                    .text_size(px(9.0))
                    .text_color(tokens.fg_muted)
                    .child("添加节点"),
            );
        for entry in NODE_TYPE_MENU {
            let view = view.clone();
            let key_view = view.clone();
            let key = entry.key;
            panel = panel.child(
                div()
                    .id(SharedString::from(format!("add-{}", entry.key)))
                    .tab_index(0)
                    .aria_label(entry.label)
                    .role(gpui::Role::Button)
                    .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                            cx.stop_propagation();
                            key_view.update(cx, |editor, cx| {
                                editor.add_minimal_node(key);
                                editor.add_menu_open = false;
                                cx.notify();
                            });
                        }
                    })
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .min_h(px(45.0))
                    .px(px(7.0))
                    .py_1()
                    .rounded(px(7.0))
                    .child(
                        div()
                            .size(px(31.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(7.0))
                            .bg(default_node_color(entry.key).opacity(0.10))
                            .child(
                                entry
                                    .graphic()
                                    .size(IconSize::Sm)
                                    .color(default_node_color(entry.key)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.fg)
                                    .child(entry.label),
                            )
                            .child(
                                div()
                                    .text_size(px(9.0))
                                    .text_color(tokens.fg_muted)
                                    .child(entry.description),
                            ),
                    )
                    .on_click(move |_, _, cx| {
                        view.update(cx, |editor, cx| {
                            editor.add_minimal_node(entry.key);
                            editor.add_menu_open = false;
                            cx.notify();
                        });
                    }),
            );
        }
        menu = menu.child(panel);
        menu
    }

    fn context_menu(&self, view: Entity<Self>) -> gpui::Stateful<Div> {
        let tokens = canvas_tokens();
        let Some(at) = self.context_menu else {
            return div().id("canvas-context-menu");
        };
        if self.context_selection {
            let group_enabled = can_group_images(&self.scene, &self.canvas.selection);
            let group_content = div()
                .w_full()
                .h(px(48.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(IconName::FolderOpen)
                        .size(IconSize::Xs)
                        .color(tokens.fg),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .text_color(tokens.fg)
                        .child(div().text_size(px(10.0)).child("组成参考图文件夹"))
                        .child(div().text_size(px(8.0)).text_color(tokens.fg_muted).child(
                            if group_enabled {
                                "保留图片并整体作为下游参考图"
                            } else {
                                "需要至少 2 张可用图片"
                            },
                        )),
                );
            let group = if group_enabled {
                self.key_button(
                    "group-images",
                    "组成参考图文件夹",
                    group_content,
                    |editor, cx| editor.request_group_images(cx),
                    view.clone(),
                )
            } else {
                div()
                    .id("group-images")
                    .role(gpui::Role::Button)
                    .aria_label("组成参考图文件夹")
                    .aria_description("请选中至少 2 张不同的已生成或已导入图片")
                    .opacity(0.4)
                    .child(group_content)
            };
            return div()
                .id("selection-context-menu")
                .absolute()
                .left(px(at.x))
                .top(px(at.y))
                .w(px(230.0))
                .p(px(7.0))
                .rounded(px(10.0))
                .bg(rgb(0x25282c))
                .border_1()
                .border_color(rgb(0x41454b))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .text_size(px(10.0))
                        .text_color(tokens.fg_muted)
                        .child(format!("已选择 {} 个节点", self.canvas.selection.len())),
                )
                .child(group)
                .child(div().h(px(1.0)).my(px(4.0)).bg(tokens.border))
                .child(
                    self.key_button(
                        "copy-selection",
                        "复制所选节点",
                        div()
                            .w_full()
                            .h(px(32.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(10.0))
                            .text_color(tokens.fg)
                            .child(Icon::new(IconName::Copy).size(IconSize::Xs))
                            .child("复制所选节点"),
                        |editor, cx| editor.request_graph_clipboard(false, cx),
                        view.clone(),
                    ),
                )
                .child(
                    self.key_button(
                        "delete-selection",
                        "删除所选节点",
                        div()
                            .w_full()
                            .h(px(32.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(10.0))
                            .text_color(rgb(0xff6586))
                            .child(Icon::new(IconName::Trash2).size(IconSize::Xs))
                            .child("删除所选节点"),
                        |editor, cx| {
                            editor.context_menu = None;
                            editor.delete_selection();
                            cx.notify();
                        },
                        view,
                    ),
                );
        }
        let mut menu = div()
            .id("canvas-context-menu")
            .absolute()
            .left(px(at.x))
            .top(px(at.y))
            .w(px(230.0))
            .max_h(px(420.0))
            .overflow_y_scroll()
            .p(px(7.0))
            .rounded(px(10.0))
            .bg(rgb(0x25282c))
            .border_1()
            .border_color(rgb(0x41454b))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(9.0))
                    .text_color(tokens.fg_muted)
                    .child("添加节点"),
            );
        for entry in NODE_TYPE_MENU {
            let view = view.clone();
            let key_view = view.clone();
            let key = entry.key;
            let point = at;
            menu = menu.child(
                div()
                    .id(SharedString::from(format!("ctx-{}", entry.key)))
                    .tab_index(0)
                    .aria_label(entry.label)
                    .role(gpui::Role::Button)
                    .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                            cx.stop_propagation();
                            key_view.update(cx, |editor, cx| {
                                let world = editor.canvas.canvas_to_world(point);
                                editor.submit(EditorCommand::AddNode {
                                    node_type: String::from(key),
                                    x: f64::from(world.x),
                                    y: f64::from(world.y),
                                });
                                editor.context_menu = None;
                                cx.notify();
                            });
                        }
                    })
                    .h(px(32.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(6.0))
                    .text_size(px(10.0))
                    .text_color(tokens.fg)
                    .child(
                        entry
                            .graphic()
                            .size(IconSize::Xs)
                            .color(default_node_color(entry.key)),
                    )
                    .child(entry.label)
                    .on_click(move |_, _, cx| {
                        view.update(cx, |editor, cx| {
                            let world = editor.canvas.canvas_to_world(point);
                            editor.submit(EditorCommand::AddNode {
                                node_type: String::from(entry.key),
                                x: f64::from(world.x),
                                y: f64::from(world.y),
                            });
                            editor.context_menu = None;
                            cx.notify();
                        });
                    }),
            );
        }
        menu
    }

    fn view_controls(&self, view: Entity<Self>) -> Div {
        let tokens = canvas_tokens();
        let zoom = self.canvas.viewport.zoom;
        let zoom_out = {
            let view = view.clone();
            self.key_button(
                "zoom-out",
                "缩小",
                Icon::new(IconName::Minus)
                    .size(IconSize::Xs)
                    .color(tokens.fg_muted),
                move |editor, _| {
                    let center = editor.canvas_center();
                    let target = clamp_ui_zoom(editor.canvas.viewport.zoom - 0.1);
                    if apply_wheel_zoom(&mut editor.canvas.viewport, center, target) {
                        editor.note_zoom_changed();
                    }
                },
                view,
            )
            .size(px(28.0))
        };
        let zoom_in = {
            let view = view.clone();
            self.key_button(
                "zoom-in",
                "放大",
                Icon::new(IconName::Plus)
                    .size(IconSize::Xs)
                    .color(tokens.fg_muted),
                move |editor, _| {
                    let center = editor.canvas_center();
                    let target = clamp_ui_zoom(editor.canvas.viewport.zoom + 0.1);
                    if apply_wheel_zoom(&mut editor.canvas.viewport, center, target) {
                        editor.note_zoom_changed();
                    }
                },
                view,
            )
            .size(px(28.0))
        };
        let reset = {
            let view = view.clone();
            self.key_button(
                "zoom-reset",
                "重置为 100%",
                div()
                    .text_size(px(9.0))
                    .text_color(tokens.fg)
                    .child(SharedString::from(format!("{}%", (zoom * 100.0).round()))),
                |editor, _| {
                    let center = editor.canvas_center();
                    if apply_wheel_zoom(&mut editor.canvas.viewport, center, 1.0) {
                        editor.note_zoom_changed();
                    }
                },
                view,
            )
            .h(px(27.0))
            .min_w(px(42.0))
        };
        let fit = {
            let view = view.clone();
            self.key_button(
                "zoom-fit",
                "适应画布",
                Icon::new(IconName::Maximize2)
                    .size(IconSize::Sm)
                    .color(tokens.fg_muted),
                |editor, _| editor.fit_view(),
                view,
            )
            .size(px(28.0))
        };
        div()
            .absolute()
            .right(px(18.0))
            .bottom(px(20.0))
            .h(px(36.0))
            .p(px(4.0))
            .flex()
            .items_center()
            .gap_1()
            .rounded(px(8.0))
            .bg(rgb(0x24272a))
            .border_1()
            .border_color(rgb(0x40444a))
            .child(zoom_out)
            .child(reset)
            .child(zoom_in)
            .child(div().w(px(1.0)).h(px(20.0)).bg(rgb(0x3d4146)))
            .child(fit)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    fn canvas_center(&self) -> Point {
        Point::new(
            f32::from(self.canvas_bounds.size.width) / 2.0,
            f32::from(self.canvas_bounds.size.height) / 2.0,
        )
    }

    fn fit_view(&mut self) {
        if self.scene.nodes.is_empty() {
            self.canvas.viewport = Viewport::new(Point::new(90.0, 55.0), 0.9);
            self.note_viewport_changed();
            return;
        }
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for node in &self.scene.nodes {
            min_x = min_x.min(node.rect.x);
            min_y = min_y.min(node.rect.y);
            max_x = max_x.max(node.rect.right());
            max_y = max_y.max(node.rect.bottom());
        }
        let width = (max_x - min_x).max(1.0);
        let height = (max_y - min_y).max(1.0);
        let view_w = f32::from(self.canvas_bounds.size.width).max(1.0);
        let view_h = f32::from(self.canvas_bounds.size.height).max(1.0);
        let zoom = clamp_ui_zoom(
            ((view_w - 160.0) / width)
                .min((view_h - 160.0) / height)
                .clamp(0.2, 1.5),
        );
        let pan = Point::new(
            (view_w - width * zoom) / 2.0 - min_x * zoom,
            (view_h - height * zoom) / 2.0 - min_y * zoom,
        );
        if self.canvas.viewport.zoom != zoom || self.canvas.viewport.pan != pan {
            self.canvas.viewport = Viewport::new(pan, zoom);
            self.note_zoom_changed();
        }
    }

    fn minimap(&self) -> Div {
        let view_w = 170.0_f32;
        let view_h = 104.0_f32;
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for node in &self.scene.nodes {
            min_x = min_x.min(node.rect.x);
            min_y = min_y.min(node.rect.y);
            max_x = max_x.max(node.rect.right());
            max_y = max_y.max(node.rect.bottom());
        }
        let (world_x, world_y, world_w, world_h) = if self.scene.nodes.is_empty() {
            (0.0, 0.0, 1.0, 1.0)
        } else {
            (
                min_x - 80.0,
                min_y - 80.0,
                (max_x - min_x).max(1.0) + 160.0,
                (max_y - min_y).max(1.0) + 160.0,
            )
        };
        let inner_w = view_w - 10.0;
        let inner_h = view_h - 10.0;
        let scale = (inner_w / world_w).min(inner_h / world_h);
        let offset_x = (inner_w - world_w * scale) / 2.0;
        let offset_y = (inner_h - world_h * scale) / 2.0;
        let minimap = div()
            .absolute()
            .right(px(18.0))
            .bottom(px(68.0))
            .w(px(view_w))
            .h(px(view_h))
            .rounded(px(8.0))
            .bg(rgb(0x202327))
            .border_1()
            .border_color(rgb(0x3b3f44))
            .overflow_hidden();
        let mut world = div()
            .absolute()
            .left(px(5.0))
            .top(px(5.0))
            .w(px(inner_w))
            .h(px(inner_h));
        for node in &self.scene.nodes {
            let accent = node_accent(node);
            world = world.child(
                div()
                    .absolute()
                    .left(px(offset_x + (node.rect.x - world_x) * scale))
                    .top(px(offset_y + (node.rect.y - world_y) * scale))
                    .w(px((node.rect.w * scale).max(3.0)))
                    .h(px((node.rect.h * scale).max(2.0)))
                    .rounded(px(2.0))
                    .bg(accent.opacity(0.75)),
            );
        }
        let viewport = self.canvas.viewport;
        let visible_w = f32::from(self.canvas_bounds.size.width) / viewport.zoom;
        let visible_h = f32::from(self.canvas_bounds.size.height) / viewport.zoom;
        let visible_x = -viewport.pan.x / viewport.zoom;
        let visible_y = -viewport.pan.y / viewport.zoom;
        world = world.child(
            div()
                .absolute()
                .left(px(offset_x + (visible_x - world_x) * scale))
                .top(px(offset_y + (visible_y - world_y) * scale))
                .w(px((visible_w * scale).max(8.0)))
                .h(px((visible_h * scale).max(8.0)))
                .border_1()
                .border_color(rgb(0xa8adb3)),
        );
        minimap
            .child(world)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NODE_TYPE_MENU, Scene, VIEWPORT_MERGE_MS, Viewport, ViewportTick, apply_wheel_zoom,
        can_group_images, connection_controls, connection_midpoint, note_graph_changed,
        viewport_tick,
    };
    use crate::canvas::scheduler::{MAX_WAIT_MS, SaveScheduler, SaveTrigger};
    use crate::editor::flow::ViewportFlow;

    #[test]
    fn group_menu_requires_distinct_ready_images_and_the_whole_selection() {
        let mut a = generation_node(None);
        a.id = "a".into();
        a.type_key = "image".into();
        a.image_file = Some("a.png".into());
        let mut b = a.clone();
        b.id = "b".into();
        b.image_file = Some("b.png".into());
        let mut scene = Scene::empty(Viewport::default());
        scene.nodes = vec![a, b];
        let selected = vec!["b".into(), "a".into()];
        assert!(can_group_images(&scene, &selected));
        assert!(!can_group_images(&scene, &["a".into()]));
        assert!(!can_group_images(&scene, &["a".into(), "missing".into()]));
        scene.nodes[1].image_file = Some("a.png".into());
        assert!(!can_group_images(&scene, &selected));
        scene.nodes[1].image_file = None;
        assert!(!can_group_images(&scene, &selected));
        scene.nodes[1].image_file = Some("b.png".into());
        scene.nodes[1].type_key = "prompt".into();
        assert!(!can_group_images(&scene, &selected));
    }

    #[test]
    fn add_node_menu_keeps_the_main_versions_thirteen_types_in_order() {
        let keys: Vec<&str> = NODE_TYPE_MENU.iter().map(|entry| entry.key).collect();
        assert_eq!(
            keys,
            vec![
                "prompt",
                "storyboard",
                "shot-list",
                "generator",
                "compositor",
                "image",
                "layer-split",
                "reference-folder",
                "chat",
                "note",
                "video",
                "video-reference",
                "audio",
            ]
        );
        for entry in NODE_TYPE_MENU {
            assert!(!entry.label.is_empty());
            assert!(!entry.description.is_empty());
        }
    }

    #[test]
    fn connection_curve_matches_the_original_control_points() {
        let from = super::Point::new(0.0, 0.0);
        let to = super::Point::new(400.0, 100.0);
        let (c1, c2) = connection_controls(from, to);
        assert!((c1.x - 180.0).abs() < 1e-4);
        assert!((c1.y - 0.0).abs() < 1e-4);
        assert!((c2.x - 220.0).abs() < 1e-4);
        assert!((c2.y - 100.0).abs() < 1e-4);
        let mid = connection_midpoint(from, to);
        assert!((mid.x - 200.0).abs() < 1e-4);
        assert!((mid.y - 50.0).abs() < 1e-4);
        // The minimum bend is 80 even for nearly vertical connections.
        let (c1, c2) =
            connection_controls(super::Point::new(0.0, 0.0), super::Point::new(10.0, 300.0));
        assert!((c1.x - 80.0).abs() < 1e-4);
        assert!((c2.x - (10.0 - 80.0)).abs() < 1e-4);
    }

    #[test]
    fn app_pages_keep_the_original_seven_ids() {
        use crate::editor::app_shell::{AppPage, PRIMARY_NAV, SETTINGS_NAV};
        assert_eq!(AppPage::Home.label(), "文件");
        assert_eq!(AppPage::History.label(), "生成历史");
        assert_eq!(AppPage::Gallery.label(), "图片库");
        assert_eq!(AppPage::Resources.label(), "资源管理器");
        assert_eq!(AppPage::Models.label(), "模型设置");
        assert_eq!(AppPage::Settings.label(), "系统设置");
        assert_eq!(AppPage::Canvas.label(), "无限画布");
        assert_eq!(PRIMARY_NAV.len(), 4);
        assert_eq!(SETTINGS_NAV.len(), 2);
        assert!(!PRIMARY_NAV.contains(&AppPage::Canvas));
        assert!(!SETTINGS_NAV.contains(&AppPage::Canvas));
    }

    #[test]
    fn continuous_wheel_gets_max_wait_checkpoints_without_a_quiet_window() {
        let mut viewport = ViewportFlow::default();
        viewport.reset((0.0, 0.0, 1.0));
        let mut checkpoints = Vec::new();
        let mut flushes = 0usize;
        let mut next_wheel = 0u64;

        // The editor tick runs every 50 ms; wheel events arrive every 281 ms.
        for now in (0..=10_140).step_by(50) {
            while next_wheel <= now {
                viewport.note_zoom(next_wheel);
                next_wheel += 281;
            }
            match viewport_tick(&viewport, now, true, false) {
                ViewportTick::Flush => flushes += 1,
                ViewportTick::Checkpoint => {
                    checkpoints.push(now);
                    // The checkpoint save is accepted and confirmed with the
                    // viewport it carried: submission re-anchors the age and a
                    // confirmed result clears it.
                    let epoch = viewport.epoch();
                    viewport.note_checkpoint(now);
                    assert!(viewport.apply_save(epoch, (0.0, 0.0, 0.5)));
                }
                ViewportTick::None => {}
            }
        }

        assert_eq!(
            flushes, 0,
            "the wheel gaps never leave a 300 ms quiet window"
        );
        assert_eq!(checkpoints.len(), 2, "got {checkpoints:?}");
        assert!(
            (5_000..5_400).contains(&checkpoints[0]),
            "first checkpoint at {checkpoints:?}"
        );
        assert!(
            (10_000..10_700).contains(&checkpoints[1]),
            "second checkpoint at {checkpoints:?}"
        );
        assert!(
            checkpoints[1] - checkpoints[0] >= MAX_WAIT_MS - 400,
            "the next checkpoint must not restart only after another full quiet wait"
        );
    }

    /// A blocked save (previous failure) must not be retried by the checkpoint
    /// timer; a quiet merge flush is still allowed so its new edit can clear
    /// the failure gate.
    #[test]
    fn checkpoint_never_retries_a_failed_save() {
        let mut viewport = ViewportFlow::default();
        viewport.reset((0.0, 0.0, 1.0));
        viewport.note_zoom(0);
        viewport.note_zoom(4_900);
        assert_eq!(
            viewport_tick(&viewport, 5_000, true, false),
            ViewportTick::Checkpoint
        );
        assert_eq!(
            viewport_tick(&viewport, 5_000, true, true),
            ViewportTick::None,
            "a failed save must wait for an explicit retry or a new edit"
        );
        assert_eq!(
            viewport_tick(&viewport, 5_280, true, true),
            ViewportTick::Flush,
            "the quiet merge submit is not an automatic save retry"
        );
    }

    #[test]
    fn checkpoint_waits_for_an_idle_session() {
        let mut viewport = ViewportFlow::default();
        viewport.reset((0.0, 0.0, 1.0));
        viewport.note_zoom(0);
        assert_eq!(
            viewport_tick(&viewport, 5_000, false, false),
            ViewportTick::None,
            "one save at a time and no close/finalizing work"
        );
        assert_eq!(
            viewport_tick(&viewport, 5_000 + VIEWPORT_MERGE_MS, false, false),
            ViewportTick::None
        );
    }

    #[test]
    fn graph_change_flag_drives_debounce_and_noop_keeps_age() {
        let mut scheduler = SaveScheduler::new();
        scheduler.attach_dirty(0, false);

        // A viewport-only change has no affected nodes but advances revision.
        note_graph_changed(&mut scheduler, true, 0);
        assert_eq!(scheduler.poll(1_199, true), None);
        assert_eq!(scheduler.poll(1_200, true), Some(SaveTrigger::Debounce));

        let ticket = scheduler.begin_save(1_200).expect("idle save slot");
        assert!(scheduler.note_save_confirmed(ticket, 1_300));

        // A no-op graph result must not reset the age or make the session dirty.
        note_graph_changed(&mut scheduler, false, 1_400);
        assert_eq!(scheduler.first_edit_at(), None);
        assert_eq!(scheduler.poll(60_000, false), None);
    }

    #[test]
    fn graph_change_flag_still_hits_max_wait_under_continuous_edits() {
        let mut scheduler = SaveScheduler::new();
        note_graph_changed(&mut scheduler, true, 0);
        for t in [600, 1_200, 1_800, 2_400, 3_000, 3_600, 4_200, 4_800] {
            note_graph_changed(&mut scheduler, true, t);
            assert_eq!(scheduler.poll(t, true), None);
        }
        note_graph_changed(&mut scheduler, true, 5_000);
        assert_eq!(scheduler.poll(5_000, true), Some(SaveTrigger::MaxWait));
    }

    /// G10-R: a wheel at the zoom clamp is a no-op, not a new local edit.
    #[test]
    fn wheel_noop_at_the_clamp_is_not_a_new_edit() {
        use crate::canvas::geometry::{Point, Viewport, clamp_ui_zoom};
        let max = clamp_ui_zoom(100.0);
        let mut viewport = Viewport::new(Point::new(0.0, 0.0), max);
        assert!(!apply_wheel_zoom(
            &mut viewport,
            Point::new(120.0, 80.0),
            max
        ));
        assert_eq!(viewport.zoom, max, "a clamped wheel keeps the viewport");
        assert!(apply_wheel_zoom(
            &mut viewport,
            Point::new(120.0, 80.0),
            1.5
        ));
        assert_eq!(viewport.zoom, 1.5);
    }

    /// G10-R: a failed save gate does not retry on its own; a genuinely new
    /// viewport edit (the same `mark_edit` the scroll handler now performs)
    /// re-arms the 5000 ms checkpoint bound.
    #[test]
    fn a_new_viewport_edit_rearms_the_failed_checkpoint() {
        let mut scheduler = SaveScheduler::new();
        let mut viewport = ViewportFlow::default();
        viewport.reset((0.0, 0.0, 1.0));
        viewport.note_zoom(0);
        viewport.note_zoom(4_900); // wheel still moving: no quiet window yet
        scheduler.mark_edit(0);
        let ticket = scheduler.begin_save(1_000).expect("idle save slot");
        assert!(scheduler.note_save_failed(ticket));
        assert!(
            scheduler.save_failed(),
            "a failed save must block the checkpoint until a new edit"
        );
        assert_eq!(
            viewport_tick(&viewport, 5_000, true, scheduler.save_failed()),
            ViewportTick::None,
            "the failed gate alone must not retry"
        );
        // The old flush response does not clear the gate either: only the
        // touch path calls mark_edit, which the wheel handler does on change.
        assert!(scheduler.save_failed());
        viewport.note_zoom(5_000);
        scheduler.mark_edit(5_000);
        assert!(!scheduler.save_failed());
        assert_eq!(
            viewport_tick(&viewport, 5_000, true, scheduler.save_failed()),
            ViewportTick::Checkpoint,
            "the new edit re-arms the max-wait checkpoint"
        );
        // The age still comes from the first unconfirmed edit, not the retry
        // moment alone.
        assert_eq!(scheduler.poll(5_000, true), Some(SaveTrigger::MaxWait));
    }

    fn config_snapshot() -> crate::editor::model::ModelConfigView {
        crate::editor::model::ModelConfigView {
            config_revision: 1,
            catalog_valid: true,
            catalog_version: Some(String::from("test")),
            catalog_error: None,
            providers: Vec::new(),
            models: Vec::new(),
            routes: crate::editor::model::ModelRoutesView::default(),
            mock_ready: true,
            real_ready: false,
        }
    }

    fn catalog_snapshot() -> crate::editor::model::CatalogSnapshotView {
        crate::editor::model::CatalogSnapshotView {
            valid: true,
            catalog_version: Some(String::from("test")),
            error: None,
            adapters: Vec::new(),
            models: Vec::new(),
            image_generation_sizes: Vec::new(),
        }
    }

    /// Return-fix (1): the old values may stay visible in the picker, but a
    /// pending re-read or a failed refresh must not authorize a new batch.
    #[test]
    fn generation_config_authorizes_only_a_settled_snapshot() {
        let mut state = super::GenerationConfigState::default();
        assert!(!state.authorized(), "nothing read yet");
        state.config = Some(config_snapshot());
        state.catalog = Some(catalog_snapshot());
        assert!(state.authorized(), "both snapshots confirmed");
        state.config_request = Some(7);
        assert!(!state.authorized(), "a pending refresh is not confirmed");
        state.config_request = None;
        state.config_failed = true;
        assert!(
            !state.authorized(),
            "a failed refresh keeps the old values but cannot authorize"
        );
        state.config_request = Some(8);
        assert!(state.accept_config(8, config_snapshot()));
        assert!(state.authorized(), "a fresh accepted reply re-authorizes");
    }

    /// Return-fix (2): the failure of any request this intent submitted ends
    /// its wait instead of leaving `Creating`/`Submitting` stuck.
    #[test]
    fn generation_intent_owns_its_matching_failure() {
        let mut intent = super::GenerationIntent {
            id: 1,
            document_id: String::from("doc"),
            epoch: 1,
            source: String::from("g"),
            phase: super::GenerationPhase::Creating,
            request: None,
            rows: Vec::new(),
            ready: Vec::new(),
            next_ready: 0,
            refresh_request: Some(10),
            batch_request: Some(11),
            submit_request: Some((12, 0, String::from("n"))),
        };
        assert!(intent.owns_failure(10), "refresh");
        assert!(intent.owns_failure(11), "batch");
        assert!(intent.owns_failure(12), "U9");
        assert!(!intent.owns_failure(13), "unrelated reply");
        intent.submit_request = None;
        assert!(!intent.owns_failure(12), "released U9");
    }

    /// §10: the original `.canvas-world` scale applies to the whole node tree;
    /// these are the contract zooms that must match one explicit metric.
    #[test]
    fn node_metrics_scale_the_whole_node_tree_at_contract_zooms() {
        for (zoom, expected_45, expected_10) in [
            (1.0_f32, 45.0_f32, 10.0_f32),
            (0.75, 33.75, 7.5),
            (0.623, 28.035, 6.23),
            (0.5, 22.5, 5.0),
            (0.05, 2.25, 0.5),
            (10.0, 450.0, 100.0),
        ] {
            let metrics = super::NodeMetrics::from_zoom(zoom);
            assert!((f32::from(metrics.px(45.0)) - expected_45).abs() < 0.01);
            assert!((f32::from(metrics.px(10.0)) - expected_10).abs() < 0.01);
            // Signed/zero values are not clamped or normalized.
            assert_eq!(f32::from(metrics.px(0.0)), 0.0);
            assert!((f32::from(metrics.px(-6.0)) + 6.0 * zoom).abs() < 0.01);
        }
        assert!(!super::NodeMetrics::from_zoom(0.75).semantic());
        assert!(super::NodeMetrics::from_zoom(0.749).semantic());
        assert!(super::NodeMetrics::from_zoom(0.623).semantic());
        assert!(super::NodeMetrics::from_zoom(0.5).semantic());
    }

    fn generation_node(model_key: Option<&str>) -> crate::editor::scene::SceneNode {
        crate::editor::scene::SceneNode {
            id: String::from("g"),
            title: String::from("图像生成"),
            type_key: String::from("generator"),
            kind: String::from("generator"),
            rect: crate::canvas::geometry::Rect::new(0.0, 0.0, 272.0, 282.0),
            text: None,
            image_file: None,
            image_files: Vec::new(),
            collapsed: false,
            color: None,
            subtitle: Some(String::from("跟随默认 · 模型未配置")),
            model_key: model_key.map(str::to_owned),
            image_size: None,
            generation_count: None,
            generation_status: None,
        }
    }

    fn config_with_model(available: bool) -> crate::editor::model::ModelConfigView {
        let mut config = config_snapshot();
        config.providers = vec![crate::editor::model::ProviderView {
            provider_id: String::from("provider"),
            adapter_id: String::from("adapter"),
            display_name: String::from("Provider"),
            base_url: String::from("http://127.0.0.1"),
            enabled: true,
            has_api_key: true,
            credential_state: String::from("configured"),
            cleanup_pending: false,
        }];
        config.models = vec![crate::editor::model::ModelView {
            model_key: String::from("provider:remote"),
            provider_id: String::from("provider"),
            remote_model_id: String::from("remote"),
            kind: crate::editor::model::ModelKindView::Image,
            display_name: String::from("Runner Image"),
            source: String::from("user"),
            enabled: true,
            available,
        }];
        config.routes.image = vec![String::from("provider:remote")];
        config
    }

    /// §10: the displayed default is the confirmed route, not the stored
    /// creation placeholder; explicit choices keep their own availability.
    #[test]
    fn generator_model_label_follows_confirmed_config_not_stored_subtitle() {
        let node = generation_node(None);
        let config = config_with_model(true);
        assert_eq!(
            super::generation_model_label(&node, Some(&config)),
            "跟随默认 · Runner Image"
        );
        assert_eq!(super::generation_model_label(&node, None), "跟随默认");
        assert_eq!(
            super::generation_model_label(&generation_node(Some("provider:remote")), Some(&config)),
            "Runner Image"
        );
        let unavailable = config_with_model(false);
        assert_eq!(
            super::generation_model_label(&node, Some(&unavailable)),
            "跟随默认 · Runner Image（当前不可用）"
        );
        assert_eq!(
            super::generation_model_label(&generation_node(Some("missing:model")), Some(&config)),
            "missing:model（未在已确认配置）"
        );
        let mut multiple = config.clone();
        multiple.routes.image = vec![
            String::from("provider:remote"),
            String::from("provider:remote"),
        ];
        assert_eq!(
            super::generation_model_label(&node, Some(&multiple)),
            "跟随默认",
            "never predict one of several ordered default candidates"
        );
        let mut provider_off = config.clone();
        provider_off.providers[0].enabled = false;
        assert_eq!(
            super::generation_model_label(&node, Some(&provider_off)),
            "跟随默认 · Runner Image（服务商已禁用）"
        );
        assert_eq!(
            super::generation_model_label(
                &generation_node(Some("provider:remote")),
                Some(&provider_off)
            ),
            "Runner Image（服务商已禁用）"
        );
        let mut model_off = config.clone();
        model_off.models[0].enabled = false;
        assert_eq!(
            super::generation_model_label(
                &generation_node(Some("provider:remote")),
                Some(&model_off)
            ),
            "Runner Image（模型已禁用）"
        );

        // §12: the explicit picker fallback must distinguish disabled from missing.
        assert_eq!(
            super::explicit_picker_fallback_label("provider:remote", Some(&model_off)),
            "Runner Image（模型已禁用）"
        );
        assert_eq!(
            super::explicit_picker_fallback_label("provider:remote", Some(&provider_off)),
            "Runner Image（服务商已禁用）"
        );
        assert_eq!(
            super::explicit_picker_fallback_label("missing:model", Some(&config)),
            "missing:model（未在已确认配置）"
        );
        assert_eq!(
            super::explicit_picker_fallback_label("provider:remote", None),
            "provider:remote（未在已确认配置）"
        );
    }
}
