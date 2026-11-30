//! [`CoreApp`] adapter for the editor.
//!
//! One background worker owns the only `CoreApp` handle and executes queued
//! commands in submission order. That keeps `expectedRevision` values correct
//! (a save queued after an edit sees the edit's revision) without letting the
//! UI thread touch the data root or block on file I/O. Results travel back as
//! [`BackendEvent`]s tagged with the request id the editor got from
//! [`CoreBackend::submit`]; the editor drains them from its timer task.
//!
//! Errors are reported, never swallowed: a failed command produces
//! `BackendResult::Failed` (or `SaveView::Failed` for saves) with the contract
//! error code and a user-facing message.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use drawcanvas_core::api::{
    ApplyGraphOperationRequest, CancelTaskRequest, CanvasDocument, CanvasGenerationStatus,
    CanvasNode, CanvasNodeType, CanvasViewport, CatalogStatus, CloseDocumentRequest,
    ConfigRevision, CoreApp, CoreAppConfig, CreateDocumentRequest, DocumentRevision,
    DocumentSession, Durability, GetDocumentSnapshotRequest, GetModelCatalogRequest,
    GetModelConfigRequest, GetTaskRequest, GraphOperation, ImportDocumentRequest,
    ImportMediaRequest, ListDocumentTasksRequest, MediaKind, MockTaskBackend, ModelConfigInput,
    ModelKind, ModelRoutes as CoreModelRoutes, NodePatch, OpenDocumentRequest, Patch,
    ProviderConfigInput, ReadImageMediaRequest, RepairTaskRegistrationRequest, RunMode,
    SaveDocumentRequest, SaveOutcome, SetModelConfigRequest, SubmitImageTaskRequest, TaskSnapshot,
    TaskState,
};
use drawcanvas_core::error::DesktopError;
use drawcanvas_core::layout::NativeLayout;
use gpui::{App, AppContext, Image, ImageFormat, Task};

use crate::canvas::geometry::Point;

use super::commands::{BackendError, EditorBackend, EditorCommand, GenerationRow, PrepareSource};
use super::model::{
    BackendEvent, BackendMode, BackendResult, CatalogAdapterView, CatalogImageSizingView,
    CatalogModelTemplateView, CatalogSnapshotView, ConnectionView, DocumentView, DurabilityView,
    GenerationBatchResult, GenerationReadyRow, ModelConfigSaved, ModelConfigView, ModelConfigWrite,
    ModelKindView, ModelRoutesView, ModelView, NodeView, ProviderView, SaveView, SessionView,
    TaskExecutionModeView, TaskFailureView, TaskStateView, TaskUpdateView, TaskView,
    viewport_from_parts, viewport_to_parts,
};

struct WorkerCommand {
    request_id: u64,
    label: &'static str,
    /// Session generation the command was accepted in; the worker rejects a
    /// command that raced a close/reopen instead of applying it to the new
    /// session.
    session_epoch: u64,
    /// Document the command was accepted for (its target identity).
    document_id: Option<String>,
    command: EditorCommand,
}

/// One prepared but not yet displayed document candidate. It owns a core
/// session, so releasing it must close exactly that session; adopting it is
/// the only step that makes it the current session.
struct Candidate {
    intent_id: u64,
    /// Source document/epoch captured at preparation. `None` source document
    /// means the intent started with no active canvas (initial adoption).
    source_document_id: Option<String>,
    source_epoch: u64,
    document: DocumentView,
    session: DocumentSession,
}

/// One confirmed close that may authorize adopting a prepared candidate: only
/// the intent that ordered the close, for exactly the captured source document
/// and exactly the one epoch step that close produced.
struct ClosedTransition {
    intent_id: u64,
    document_id: String,
    epoch_before: u64,
    epoch_after: u64,
}

#[derive(Default)]
struct WorkerSession {
    /// Monotonic session generation: bumped by every successful open and close.
    epoch: u64,
    document_id: Option<String>,
    revision: Option<DocumentRevision>,
    needs_save: bool,
    save_warning: bool,
    /// Last viewport (world pan x/y, zoom) handed to the core, used to avoid a
    /// redundant `set_viewport` on every save.
    last_viewport: Option<(f64, f64, f64)>,
    /// At most one not-yet-displayed candidate (§6.2), keyed by candidate id.
    candidates: BTreeMap<String, Candidate>,
    /// The most recent close ordered by an explicit navigation intent.
    closed_for_intent: Option<ClosedTransition>,
}

/// A constructed core handle whose worker has not been attached yet.
pub struct InitializedCore(CoreApp);

impl InitializedCore {
    /// Attaches the serial worker on the foreground thread.
    #[must_use]
    pub fn into_backend(self, cx: &mut App) -> CoreBackend {
        CoreBackend::from_core(cx, self.0)
    }
}

/// Real editor backend: queues commands onto one background worker.
pub struct CoreBackend {
    commands: Sender<WorkerCommand>,
    events: Receiver<BackendEvent>,
    session: Arc<Mutex<WorkerSession>>,
    next_request: u64,
    /// §4: at most one accepted `AdvanceTasks` is queued/executing. The slot is
    /// cleared only when its matching event is handed back to the editor.
    advance_request: Option<u64>,
    /// Keeps the worker task alive; dropping the backend cancels it.
    _worker: Option<Task<()>>,
}

impl CoreBackend {
    /// Builds the core handle on the GPUI background executor. Data-root
    /// `ensure` and catalog loading must not block the UI thread.
    pub fn initialize(cx: &mut App, mode: BackendMode) -> Task<Result<InitializedCore, String>> {
        cx.background_spawn(async move {
            let run_mode = match mode {
                BackendMode::Mock => RunMode::Mock,
                BackendMode::Real => RunMode::Real,
            };
            let layout = NativeLayout::from_environment().map_err(|error| describe(&error))?;
            let config = CoreAppConfig { run_mode, layout };
            // A (§2): the mock composition root injects the published
            // success-after-500ms task backend; Real never falls back to it.
            let app = match mode {
                BackendMode::Mock => CoreApp::new_with_mock_tasks(
                    config,
                    MockTaskBackend::success_after(std::time::Duration::from_millis(500)),
                ),
                BackendMode::Real => CoreApp::new(config),
            };
            app.map(InitializedCore).map_err(|error| describe(&error))
        })
    }

    /// Wraps an already-initialized [`CoreApp`] and starts the serial worker.
    pub fn from_core(cx: &mut App, app: CoreApp) -> Self {
        let (command_tx, command_rx) = mpsc::channel::<WorkerCommand>();
        let (event_tx, event_rx) = mpsc::channel::<BackendEvent>();
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let worker = cx.background_spawn({
            let session = Arc::clone(&session);
            async move { worker_loop(app, session, command_rx, event_tx) }
        });
        Self {
            commands: command_tx,
            events: event_rx,
            session,
            next_request: 1,
            advance_request: None,
            _worker: Some(worker),
        }
    }

    /// True when a document session is known to the worker. Used only for
    /// immediate feedback; the worker still re-checks everything.
    fn has_session(&self) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .document_id
            .is_some()
    }
}

#[cfg(test)]
impl CoreBackend {
    fn for_test(session: Arc<Mutex<WorkerSession>>) -> Self {
        let (command_tx, command_rx) = mpsc::channel::<WorkerCommand>();
        let (event_tx, event_rx) = mpsc::channel::<BackendEvent>();
        drop(command_rx);
        drop(event_tx);
        Self {
            commands: command_tx,
            events: event_rx,
            session,
            next_request: 1,
            advance_request: None,
            _worker: None,
        }
    }
}

impl EditorBackend for CoreBackend {
    fn submit(&mut self, command: EditorCommand) -> Result<u64, BackendError> {
        let label = command.label();
        if needs_document(&command) && !self.has_session() {
            return Err(BackendError::Rejected {
                code: "NO_DOCUMENT",
                message: format!("还没有打开画布：{label}未执行"),
            });
        }
        // §4: a second advance must never enter the queue while one is pending.
        // Rejection allocates no request id, so the editor cannot fake a slot.
        if matches!(command, EditorCommand::AdvanceTasks) && self.advance_request.is_some() {
            return Err(BackendError::Rejected {
                code: "BUSY",
                message: String::from("任务推进已有请求在途：不重复入队"),
            });
        }
        let (session_epoch, document_id) = {
            let guard = self
                .session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (guard.epoch, guard.document_id.clone())
        };
        let request_id = self.next_request;
        self.next_request = self
            .next_request
            .checked_add(1)
            .ok_or(BackendError::Rejected {
                code: "INTERNAL",
                message: String::from("请求编号耗尽，请重启编辑器"),
            })?;
        let advance = matches!(command, EditorCommand::AdvanceTasks);
        self.commands
            .send(WorkerCommand {
                request_id,
                label,
                session_epoch,
                document_id,
                command,
            })
            .map_err(|_| BackendError::Rejected {
                code: "INTERNAL",
                message: String::from("核心工作线程已停止，命令未执行"),
            })?;
        if advance {
            self.advance_request = Some(request_id);
        }
        Ok(request_id)
    }

    fn poll_event(&mut self) -> Option<BackendEvent> {
        let event = self.events.try_recv().ok()?;
        if self.advance_request == Some(event.request_id) {
            // The matching reply is being handed to the editor: the single
            // in-flight advance slot is released exactly here.
            self.advance_request = None;
        }
        Some(event)
    }
}

fn worker_loop(
    app: CoreApp,
    session: Arc<Mutex<WorkerSession>>,
    commands: Receiver<WorkerCommand>,
    events: Sender<BackendEvent>,
) {
    for command in commands {
        let result = execute(&app, &session, command.session_epoch, command.command);
        if events
            .send(backend_event(
                command.request_id,
                command.label,
                command.session_epoch,
                command.document_id,
                result,
                &session,
            ))
            .is_err()
        {
            break;
        }
    }
}

/// Assembles one result event with the identity of the command that produced
/// it: the generation it was accepted in and the document it targeted. Only
/// `Opened`/`Closed` carry the new generation, so a stale failure cannot be
/// relabelled as a result of the current session.
/// Shared with the regression chains so they replay the real worker shape.
fn backend_event(
    request_id: u64,
    label: &'static str,
    command_epoch: u64,
    target_document_id: Option<String>,
    result: BackendResult,
    session: &Arc<Mutex<WorkerSession>>,
) -> BackendEvent {
    let (document_id, resulting_epoch) = match &result {
        BackendResult::Opened { document } => (
            Some(document.document_id.clone()),
            Some(session_guard(session).epoch),
        ),
        BackendResult::Closed { document_id } => (
            Some(document_id.clone()),
            Some(session_guard(session).epoch),
        ),
        _ => (target_document_id, None),
    };
    BackendEvent {
        request_id,
        label,
        document_id,
        session_epoch: command_epoch,
        resulting_epoch,
        result,
    }
}

fn needs_document(command: &EditorCommand) -> bool {
    !matches!(
        command,
        EditorCommand::NewDocument { .. }
            | EditorCommand::OpenDocument { .. }
            | EditorCommand::PrepareDocument { .. }
            | EditorCommand::AdoptCandidate { .. }
            | EditorCommand::ReleaseCandidate { .. }
            | EditorCommand::ReadImage { .. }
            | EditorCommand::GetModelConfig
            | EditorCommand::GetModelCatalog
            | EditorCommand::SetModelConfig { .. }
    )
}

fn execute(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    command_epoch: u64,
    command: EditorCommand,
) -> BackendResult {
    // Candidate commands are bound to an intent id and a candidate id inside
    // the worker's own candidate map, not to the current document generation:
    // a candidate deliberately outlives the current session's close. All other
    // commands keep the strict epoch check below.
    match &command {
        EditorCommand::PrepareDocument { intent_id, source } => {
            return prepare_candidate(app, session, command_epoch, *intent_id, source.clone());
        }
        EditorCommand::AdoptCandidate {
            intent_id,
            candidate_id,
        } => return adopt_candidate(session, *intent_id, candidate_id),
        EditorCommand::ReleaseCandidate {
            intent_id,
            candidate_id,
        } => return release_candidate(app, session, *intent_id, candidate_id),
        _ => {}
    }
    // Model-configuration commands are app-scoped: they target the core root,
    // not the open document, so a new/open/close that changes the document
    // session epoch must not reject a request that was accepted before it. The
    // editor filters their results by its own root/panel identity.
    if !command.is_model_config() && command_epoch != session_guard(session).epoch {
        return rejected(
            "STALE_SESSION",
            "画布会话已变化（关闭或重开）：本次操作未执行",
        );
    }
    if matches!(
        command,
        EditorCommand::NewDocument { .. } | EditorCommand::OpenDocument { .. }
    ) && session
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .document_id
        .is_some()
    {
        return rejected("STORAGE_CONFLICT", "已有活动会话，拒绝切换文档");
    }
    match command {
        EditorCommand::NewDocument { name } => {
            match app.create_document(CreateDocumentRequest {
                name,
                document_id: None,
            }) {
                Ok(outcome) => {
                    let document = document_view(&outcome.document, &outcome.session);
                    remember_open(session, &document, outcome.session);
                    BackendResult::Opened { document }
                }
                Err(error) => failed(error),
            }
        }
        EditorCommand::GetModelConfig => match app.get_model_config(GetModelConfigRequest {}) {
            Ok(snapshot) => BackendResult::ModelConfigLoaded {
                config: model_config_view(&snapshot),
            },
            Err(error) => failed(error),
        },
        EditorCommand::GetModelCatalog => match app.get_model_catalog(GetModelCatalogRequest {}) {
            Ok(snapshot) => BackendResult::ModelCatalogLoaded {
                catalog: catalog_snapshot_view(&snapshot),
            },
            Err(error) => failed(error),
        },
        EditorCommand::SetModelConfig { write } => write_model_config(app, write),
        EditorCommand::ReadImage { file_name } => read_image(app, file_name),
        EditorCommand::ImportImage { source, at } => import_image(app, session, source, at),
        EditorCommand::AddNode { node_type, x, y } => add_node(app, session, &node_type, x, y),
        EditorCommand::UpdateGenerationSettings {
            node,
            model_key,
            image_size,
            generation_count,
        } => {
            update_generation_settings(app, session, node, model_key, image_size, generation_count)
        }
        EditorCommand::CreateGenerationBatch { source, rows } => {
            create_generation_batch(app, session, source, rows)
        }
        EditorCommand::Disconnect { connection_id } => {
            graph(app, session, GraphOperation::Disconnect { connection_id })
        }
        EditorCommand::OpenDocument { document_id } => {
            match app.open_document(OpenDocumentRequest { document_id }) {
                Ok(outcome) => {
                    let document = document_view(&outcome.document, &outcome.session);
                    remember_open(session, &document, outcome.session);
                    BackendResult::Opened { document }
                }
                Err(error) => failed(error),
            }
        }
        EditorCommand::Save { x, y, zoom } => save(app, session, x, y, zoom),
        EditorCommand::Close {
            discard_changes,
            intent_id,
        } => {
            let Some((document_id, revision)) = current(session) else {
                return rejected("NO_DOCUMENT", "还没有打开画布，关闭未执行");
            };
            let epoch_before = session_guard(session).epoch;
            match app.close_document(CloseDocumentRequest {
                document_id: document_id.clone(),
                expected_revision: revision,
                discard_changes,
            }) {
                Ok(outcome) if outcome.closed => {
                    clear_session(session);
                    let epoch_after = session_guard(session).epoch;
                    session_guard(session).closed_for_intent =
                        intent_id.map(|intent_id| ClosedTransition {
                            intent_id,
                            document_id: outcome.document_id.clone(),
                            epoch_before,
                            epoch_after,
                        });
                    BackendResult::Closed {
                        document_id: outcome.document_id,
                    }
                }
                Ok(_) => rejected("STORAGE_CONFLICT", "画布未能关闭：核心会话仍在活动"),
                Err(error) => failed(error),
            }
        }
        EditorCommand::MoveNode { node, x, y } => graph(
            app,
            session,
            GraphOperation::MoveNode {
                node_id: node,
                x: f64::from(x),
                y: f64::from(y),
            },
        ),
        EditorCommand::MoveNodes { moves } => graph(
            app,
            session,
            GraphOperation::MoveNodes {
                moves: moves
                    .iter()
                    .map(|movement| drawcanvas_core::api::NodeMove {
                        node_id: movement.node.clone(),
                        x: f64::from(movement.x),
                        y: f64::from(movement.y),
                    })
                    .collect(),
            },
        ),
        EditorCommand::ResizeNode {
            node,
            width,
            height,
        } => graph(
            app,
            session,
            GraphOperation::ResizeNode {
                node_id: node,
                width: width.map(f64::from),
                height: height.map(f64::from),
            },
        ),
        EditorCommand::UpdateNodeGeometry {
            node,
            x,
            y,
            width,
            height,
        } => graph(
            app,
            session,
            GraphOperation::UpdateNode {
                node_id: node,
                patch: NodePatch {
                    x: x.map(f64::from),
                    y: y.map(f64::from),
                    width: width.map(f64::from),
                    height: height.map(f64::from),
                    ..NodePatch::default()
                },
            },
        ),
        EditorCommand::UpdateNodeText { node, text } => graph(
            app,
            session,
            GraphOperation::UpdateNode {
                node_id: node,
                patch: NodePatch {
                    subtitle: Patch::Set(text),
                    ..NodePatch::default()
                },
            },
        ),
        EditorCommand::Connect { from, to } => {
            graph(app, session, GraphOperation::Connect { from, to })
        }
        EditorCommand::DeleteNodes { nodes } => graph(
            app,
            session,
            GraphOperation::DeleteNodes { node_ids: nodes },
        ),
        EditorCommand::SetViewport { x, y, zoom } => graph(
            app,
            session,
            GraphOperation::SetViewport {
                viewport: viewport(x, y, zoom),
            },
        ),
        EditorCommand::RefreshTasks => {
            let Some((document_id, _)) = current(session) else {
                return rejected("NO_DOCUMENT", "还没有打开画布：任务表未读取");
            };
            refresh_task_update(app, session, &document_id, None)
        }
        EditorCommand::AdvanceTasks => {
            let Some((document_id, _)) = current(session) else {
                return rejected("NO_DOCUMENT", "还没有打开画布：任务推进未执行");
            };
            let operation_error = match app.advance_tasks() {
                Ok(_) => None,
                Err(error) => Some(task_failure(&error)),
            };
            refresh_task_update(app, session, &document_id, operation_error)
        }
        EditorCommand::SubmitImageTask {
            node,
            batch_index,
            prompt,
            model_key,
            size,
            reference_image_file_names,
        } => {
            let Some((document_id, _)) = current(session) else {
                return rejected("NO_DOCUMENT", "还没有打开画布：任务提交未执行");
            };
            // The UI may only target an existing image node of the captured
            // document; the worker never fabricates a result node.
            let node_is_image = match app.get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: document_id.clone(),
            }) {
                Ok(outcome) => outcome.document.nodes.iter().any(|candidate| {
                    candidate.id == node && matches!(candidate.node_type, CanvasNodeType::Image)
                }),
                Err(error) => {
                    return refresh_task_update(
                        app,
                        session,
                        &document_id,
                        Some(task_failure(&error)),
                    );
                }
            };
            if !node_is_image {
                return refresh_task_update(
                    app,
                    session,
                    &document_id,
                    Some(TaskFailureView {
                        code: String::from("INVALID_INPUT"),
                        detail: None,
                        message: String::from("提交目标不是当前文档中已存在的图片节点：任务未提交"),
                    }),
                );
            }
            let operation_error = match app.submit_image_task(SubmitImageTaskRequest {
                document_id: document_id.clone(),
                node_id: node,
                batch_index,
                prompt,
                model_key,
                size,
                reference_image_file_names,
            }) {
                Ok(_) => None,
                Err(error) => Some(task_failure(&error)),
            };
            refresh_task_update(app, session, &document_id, operation_error)
        }
        EditorCommand::CancelTask { task_id } => {
            let Some((document_id, _)) = current(session) else {
                return rejected("NO_DOCUMENT", "还没有打开画布：取消任务未执行");
            };
            let owned = match app.get_task(GetTaskRequest {
                task_id: task_id.clone(),
            }) {
                Ok(outcome) => outcome.task.document_id == document_id,
                Err(error) => {
                    return refresh_task_update(
                        app,
                        session,
                        &document_id,
                        Some(task_failure(&error)),
                    );
                }
            };
            if !owned {
                return refresh_task_update(
                    app,
                    session,
                    &document_id,
                    Some(TaskFailureView {
                        code: String::from("NOT_FOUND"),
                        detail: None,
                        message: String::from("任务不属于当前文档：取消未执行"),
                    }),
                );
            }
            let operation_error = match app.cancel_task(CancelTaskRequest { task_id }) {
                Ok(_) => None,
                Err(error) => Some(task_failure(&error)),
            };
            refresh_task_update(app, session, &document_id, operation_error)
        }
        EditorCommand::RepairTaskRegistration { task_id } => {
            let Some((document_id, _)) = current(session) else {
                return rejected("NO_DOCUMENT", "还没有打开画布：修复任务登记未执行");
            };
            let owned = match app.get_task(GetTaskRequest {
                task_id: task_id.clone(),
            }) {
                Ok(outcome) => outcome.task.document_id == document_id,
                Err(error) => {
                    return refresh_task_update(
                        app,
                        session,
                        &document_id,
                        Some(task_failure(&error)),
                    );
                }
            };
            if !owned {
                return refresh_task_update(
                    app,
                    session,
                    &document_id,
                    Some(TaskFailureView {
                        code: String::from("NOT_FOUND"),
                        detail: None,
                        message: String::from("任务不属于当前文档：修复登记未执行"),
                    }),
                );
            }
            let operation_error =
                match app.repair_task_registration(RepairTaskRegistrationRequest { task_id }) {
                    Ok(_) => None,
                    Err(error) => Some(task_failure(&error)),
                };
            refresh_task_update(app, session, &document_id, operation_error)
        }
        // Handled by the early candidate match above; unreachable by design.
        EditorCommand::PrepareDocument { .. }
        | EditorCommand::AdoptCandidate { .. }
        | EditorCommand::ReleaseCandidate { .. } => rejected("INTERNAL", "候选命令未在入口处理"),
    }
}

/// UI-R0 §6.2: prepare a document candidate in its own core session without
/// touching the current session, its epoch or the displayed document. Import
/// may publish managed files; that side effect is reported by the candidate
/// being adopted later, never rolled back by a release.
fn prepare_candidate(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    command_epoch: u64,
    intent_id: u64,
    source: PrepareSource,
) -> BackendResult {
    // C2: the command must belong to the session generation it was accepted
    // in before any core session is created. A stale dialog cannot publish a
    // candidate after a close/reopen.
    let (source_document_id, source_epoch) = {
        let guard = session_guard(session);
        if guard.epoch != command_epoch {
            return rejected(
                "STALE_SESSION",
                "画布会话已变化（关闭或重开）：候选画布未准备",
            );
        }
        if !guard.candidates.is_empty() {
            return rejected(
                "STORAGE_CONFLICT",
                "已有一个未采用的画布候选：先采用或释放它，再准备新的画布",
            );
        }
        (guard.document_id.clone(), guard.epoch)
    };
    let (document, core_session) = match source {
        PrepareSource::New { name } => match app.create_document(CreateDocumentRequest {
            name,
            document_id: None,
        }) {
            Ok(outcome) => (outcome.document, outcome.session),
            Err(error) => return failed(error),
        },
        PrepareSource::Import { source } => {
            let Some(source_path) = source.to_str() else {
                return rejected("INVALID_INPUT", "导入路径不是有效的 UTF-8 字符串");
            };
            match app.import_document(ImportDocumentRequest {
                source_path: source_path.to_owned(),
            }) {
                Ok(outcome) => (outcome.document, outcome.session),
                Err(error) => return failed(error),
            }
        }
    };
    let document = document_view(&document, &core_session);
    let candidate_id = core_session.document_id.clone();
    session_guard(session).candidates.insert(
        candidate_id.clone(),
        Candidate {
            intent_id,
            source_document_id,
            source_epoch,
            document: document.clone(),
            session: core_session,
        },
    );
    BackendResult::CandidatePrepared {
        intent_id,
        candidate_id,
        document,
    }
}

/// UI-R0 §6.2: adopt only the matching, still-owned candidate. This is the
/// point where a session becomes current (epoch bump + `Opened`).
fn adopt_candidate(
    session: &Arc<Mutex<WorkerSession>>,
    intent_id: u64,
    candidate_id: &str,
) -> BackendResult {
    let mut guard = session_guard(session);
    // C1: adoption never overwrites a live current document, even with a
    // matching intent/candidate.
    if guard.document_id.is_some() {
        return rejected(
            "STORAGE_CONFLICT",
            "当前画布仍处于活动会话：不能采用候选画布（旧画布保留）",
        );
    }
    let Some(candidate) = guard.candidates.get(candidate_id) else {
        return rejected("NOT_FOUND", "画布候选不存在或已释放，采用未执行");
    };
    if candidate.intent_id != intent_id {
        return rejected("STALE_SESSION", "画布候选属于另一导航意图，采用未执行");
    }
    if let Some(source_document_id) = &candidate.source_document_id {
        let Some(closed) = guard.closed_for_intent.as_ref() else {
            return rejected(
                "STORAGE_CONFLICT",
                "来源画布尚未关闭：候选采用未执行（旧画布保留）",
            );
        };
        if closed.intent_id != intent_id
            || &closed.document_id != source_document_id
            || closed.epoch_before != candidate.source_epoch
            || closed.epoch_after != guard.epoch
        {
            return rejected(
                "STALE_SESSION",
                "关闭来源与候选意图/文档/代次不匹配：候选采用未执行",
            );
        }
    }
    let candidate = guard
        .candidates
        .remove(candidate_id)
        .expect("candidate checked above");
    remember_open_in(&mut guard, &candidate.document, candidate.session);
    BackendResult::Opened {
        document: candidate.document,
    }
}

/// UI-R0 §6.2: release only the intent's own candidate session. The current
/// session is never touched, no epoch is bumped and no `Closed` is emitted for
/// it. A `NOT_FOUND` from the core means the candidate session is already gone
/// and is treated as released; any other failure keeps the cleanup obligation
/// so the editor can retry and cannot prepare a second candidate.
fn release_candidate(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    intent_id: u64,
    candidate_id: &str,
) -> BackendResult {
    let (owned, revision) = {
        let guard = session_guard(session);
        let Some(candidate) = guard.candidates.get(candidate_id) else {
            return BackendResult::CandidateReleased {
                intent_id,
                candidate_id: candidate_id.to_owned(),
            };
        };
        if candidate.intent_id != intent_id {
            return rejected("STALE_SESSION", "画布候选属于另一导航意图，释放未执行");
        }
        (true, candidate.session.revision)
    };
    debug_assert!(owned);
    match app.close_document(CloseDocumentRequest {
        document_id: candidate_id.to_owned(),
        expected_revision: revision,
        discard_changes: true,
    }) {
        Ok(_) => {
            session_guard(session).candidates.remove(candidate_id);
            BackendResult::CandidateReleased {
                intent_id,
                candidate_id: candidate_id.to_owned(),
            }
        }
        Err(error) if error.code() == drawcanvas_core::error::ErrorCode::NotFound => {
            session_guard(session).candidates.remove(candidate_id);
            BackendResult::CandidateReleased {
                intent_id,
                candidate_id: candidate_id.to_owned(),
            }
        }
        Err(error) => failed(error),
    }
}

fn read_image(app: &CoreApp, file_name: String) -> BackendResult {
    match app.read_image_media(ReadImageMediaRequest {
        file_name: file_name.clone(),
    }) {
        Ok(outcome) => {
            let Some(format) = image_format(&outcome.format) else {
                return rejected("INVALID_FILE", "图片格式不在 png/jpeg/webp 范围内");
            };
            BackendResult::ImageLoaded {
                file_name: outcome.file_name,
                image: std::sync::Arc::new(Image::from_bytes(format, outcome.bytes)),
            }
        }
        Err(error) => BackendResult::ImageFailed {
            file_name,
            code: error.code().as_str().to_owned(),
            message: error.message().to_owned(),
        },
    }
}

fn image_format(format: &str) -> Option<ImageFormat> {
    match format {
        "png" => Some(ImageFormat::Png),
        "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        _ => None,
    }
}

/// Two-step import: managed media first, then one `add_node`. The node id is
/// left empty so the core assigns `image-<uuid>` (frozen graph behaviour); a
/// failure in the second step is reported, never shown as a created node.
fn import_image(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    source: std::path::PathBuf,
    at: Point,
) -> BackendResult {
    let Some(source_path) = source.to_str() else {
        return rejected("INVALID_INPUT", "导入路径不是有效的 UTF-8 字符串");
    };
    let media = match app.import_media(ImportMediaRequest {
        source_path: source_path.to_owned(),
    }) {
        Ok(media) => media,
        Err(error) => return failed(error),
    };
    if media.kind != MediaKind::Image {
        return rejected(
            "INVALID_FILE",
            "只支持导入图片（png/jpeg/webp）；视频/音频导入留给后续批次",
        );
    }
    graph(
        app,
        session,
        GraphOperation::AddNode {
            node: image_node(media.file_name, at),
        },
    )
}

fn image_node(file_name: String, at: Point) -> CanvasNode {
    CanvasNode {
        node_type: CanvasNodeType::Image,
        id: String::new(),
        title: file_name.clone(),
        subtitle: None,
        x: f64::from(at.x),
        y: f64::from(at.y),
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
        image_file_name: Some(file_name),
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

/// Builds one minimal prompt/note/generator node with the React defaults and
/// adds it through `add_node`; the node id is left empty for the core.
fn add_node(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    node_type: &str,
    x: f64,
    y: f64,
) -> BackendResult {
    let Some(node_type) = parse_node_type(node_type) else {
        return rejected("INVALID_INPUT", "只支持添加提示词、便签或生成器节点");
    };
    let Some((document_id, _revision)) = current(session) else {
        return rejected("NO_DOCUMENT", "还没有打开画布，添加未执行");
    };
    let snapshot = match app.get_document_snapshot(GetDocumentSnapshotRequest { document_id }) {
        Ok(snapshot) => snapshot,
        Err(error) => return failed(error),
    };
    let count = snapshot
        .document
        .nodes
        .iter()
        .filter(|node| node.node_type == node_type)
        .count()
        + 1;
    let node = ui_node(node_type, count, x, y);
    graph(app, session, GraphOperation::AddNode { node })
}

/// B1a-I: persist the generator's explicit model/size/count with one core
/// `UpdateNode`. Empty strings are rejected instead of being normalized; a
/// cleared explicit model uses `Patch::Clear` (follow the core default).
fn update_generation_settings(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    node_id: String,
    model_key: Option<Option<String>>,
    image_size: Option<String>,
    generation_count: Option<u8>,
) -> BackendResult {
    if model_key.is_none() && image_size.is_none() && generation_count.is_none() {
        return rejected("INVALID_INPUT", "没有需要更新的生成参数");
    }
    if let Some(Some(key)) = &model_key
        && (key.trim().is_empty() || key.len() > 256)
    {
        return rejected("INVALID_INPUT", "显式模型键无效");
    }
    if let Some(size) = &image_size
        && (size.is_empty() || size.len() > super::generation::MAX_IMAGE_SIZE_LEN)
    {
        return rejected("INVALID_INPUT", "图片尺寸无效");
    }
    if let Some(count) = generation_count
        && (count == 0 || usize::from(count) > super::generation::MAX_GENERATION_ROWS)
    {
        return rejected("INVALID_INPUT", "生成数量必须在 1–4 之间");
    }
    // The target must be a generator in the current authoritative snapshot.
    // A generic UpdateNode would happily write model/image fields to an image
    // node, so check before any mutation (the snapshot also gives the current
    // revision this command is based on).
    let Some((document_id, _revision)) = current(session) else {
        return rejected("NO_DOCUMENT", "还没有打开画布：生成参数未更新");
    };
    let snapshot = match app.get_document_snapshot(GetDocumentSnapshotRequest {
        document_id: document_id.clone(),
    }) {
        Ok(snapshot) => snapshot,
        Err(error) => return failed(error),
    };
    let Some(target) = snapshot
        .document
        .nodes
        .iter()
        .find(|candidate| candidate.id == node_id)
    else {
        return rejected("NOT_FOUND", "目标节点不存在");
    };
    if target.node_type != CanvasNodeType::Generator {
        return rejected("INVALID_INPUT", "生成参数只能写入图像生成节点");
    }
    let patch = NodePatch {
        model_key: match model_key {
            None => Patch::Unchanged,
            Some(None) => Patch::Clear,
            Some(Some(key)) => Patch::Set(key),
        },
        image_size: match image_size {
            None => Patch::Unchanged,
            Some(size) => Patch::Set(size),
        },
        generation_count,
        ..NodePatch::default()
    };
    graph(app, session, GraphOperation::UpdateNode { node_id, patch })
}

/// B1a-I: create the real image result nodes/edges for one generator batch.
///
/// The handler never submits a task and never writes a generation status. It
/// reports partial facts: created nodes (including a node whose Connect step
/// failed), only fully completed rows as `ready_rows`, and the first failed
/// row. A task-table read failure stops before any mutation so a stale/unknown
/// table can never decide reuse.
fn create_generation_batch(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    source: String,
    rows: Vec<GenerationRow>,
) -> BackendResult {
    use super::generation;
    if rows.is_empty() || rows.len() > generation::MAX_GENERATION_ROWS {
        return rejected("INVALID_INPUT", "一次只能创建 1–4 个生成结果行");
    }
    let mut seen_reuse = std::collections::BTreeSet::new();
    for (index, row) in rows.iter().enumerate() {
        let row_number = index + 1;
        if row.prompt.trim().is_empty() {
            return rejected(
                "INVALID_INPUT",
                &format!("第 {row_number} 行 prompt 不能为空"),
            );
        }
        if row.prompt.chars().count() > generation::MAX_IMAGE_PROMPT_CHARS {
            return rejected(
                "INVALID_INPUT",
                &format!("第 {row_number} 行 prompt 超出模态长度上限"),
            );
        }
        if row.size.is_empty() || row.size.len() > generation::MAX_IMAGE_SIZE_LEN {
            return rejected("INVALID_INPUT", &format!("第 {row_number} 行图片尺寸无效"));
        }
        if let Some(key) = &row.model_key
            && (key.trim().is_empty() || key.len() > 256)
        {
            return rejected(
                "INVALID_INPUT",
                &format!("第 {row_number} 行显式模型键无效"),
            );
        }
        if let Some(reuse) = &row.reuse_node
            && !seen_reuse.insert(reuse.clone())
        {
            return rejected("INVALID_INPUT", "复用节点不能重复");
        }
    }
    let Some((document_id, _revision)) = current(session) else {
        return rejected("NO_DOCUMENT", "还没有打开画布：生成批次未执行");
    };
    let snapshot = match app.get_document_snapshot(GetDocumentSnapshotRequest {
        document_id: document_id.clone(),
    }) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            return generation_batch_result(
                None,
                Vec::new(),
                Vec::new(),
                None,
                None,
                Some(task_failure(&error)),
            );
        }
    };
    let snapshot_view = document_view(&snapshot.document, &snapshot.session);
    let Some(source_node) = snapshot
        .document
        .nodes
        .iter()
        .find(|node| node.id == source)
        .cloned()
    else {
        return rejected("NOT_FOUND", "生成源节点不存在");
    };
    if source_node.node_type != CanvasNodeType::Generator {
        return rejected("INVALID_INPUT", "生成源节点必须是图像生成节点");
    }
    let new_row_count = rows.iter().filter(|row| row.reuse_node.is_none()).count();
    if snapshot.document.nodes.len() + new_row_count > generation::MAX_DOCUMENT_NODES {
        return rejected(
            "INVALID_INPUT",
            "画布节点数量已达到上限，请删除部分节点后再生成",
        );
    }
    // Every row's size must be a member of the current core image-size catalog
    // before any graph mutation. The catalog is read through the existing
    // public API and exposes the validated global table; an unreadable/invalid
    // catalog fails honestly instead of guessing or silently swapping a size.
    let catalog = match app.get_model_catalog(GetModelCatalogRequest {}) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            return generation_batch_result(
                Some(snapshot_view),
                Vec::new(),
                Vec::new(),
                None,
                Some(task_failure(&error)),
                None,
            );
        }
    };
    if !catalog.catalog.valid {
        let failure = catalog.catalog.error.as_ref().map_or_else(
            || TaskFailureView {
                code: String::from("INVALID_INPUT"),
                detail: None,
                message: String::from("图片尺寸目录不可用：生成批次未执行"),
            },
            task_failure,
        );
        return generation_batch_result(
            Some(snapshot_view),
            Vec::new(),
            Vec::new(),
            None,
            Some(failure),
            None,
        );
    }
    // Use the core-validated global image-size table in its original order.
    // The per-template `supported_sizes` union is only a subset (it misses
    // sizes no built-in template mentions), so it must not gate document
    // validity here.
    let supported_sizes: std::collections::BTreeSet<&str> = catalog
        .image_generation_sizes
        .iter()
        .map(String::as_str)
        .collect();
    if supported_sizes.is_empty() {
        return generation_batch_result(
            Some(snapshot_view),
            Vec::new(),
            Vec::new(),
            None,
            Some(TaskFailureView {
                code: String::from("INVALID_INPUT"),
                detail: None,
                message: String::from("图片尺寸目录为空：生成批次未执行"),
            }),
            None,
        );
    }
    for (index, row) in rows.iter().enumerate() {
        if !supported_sizes.contains(row.size.as_str()) {
            return rejected(
                "INVALID_INPUT",
                &format!("第 {} 行图片尺寸不在当前目录中", index + 1),
            );
        }
    }
    // Reuse is decided only by a fresh authoritative task table. On a failed
    // read we stop before any graph mutation: an old/stale table must never
    // make an active or unconfirmed result reusable.
    let tasks = match app.list_document_tasks(ListDocumentTasksRequest {
        document_id: document_id.clone(),
    }) {
        Ok(outcome) => outcome.tasks,
        Err(error) => {
            return generation_batch_result(
                Some(snapshot_view),
                Vec::new(),
                Vec::new(),
                None,
                Some(task_failure(&error)),
                None,
            );
        }
    };
    for (index, row) in rows.iter().enumerate() {
        let Some(reuse) = &row.reuse_node else {
            continue;
        };
        let Some(node) = snapshot
            .document
            .nodes
            .iter()
            .find(|node| &node.id == reuse)
        else {
            return rejected("NOT_FOUND", &format!("第 {} 行复用节点不存在", index + 1));
        };
        if node.node_type != CanvasNodeType::Image {
            return rejected(
                "INVALID_INPUT",
                &format!("第 {} 行复用节点必须是 image", index + 1),
            );
        }
        if node.image_file_name.is_some()
            || node
                .image_file_names
                .as_ref()
                .is_some_and(|names| !names.is_empty())
        {
            return rejected(
                "INVALID_INPUT",
                &format!("第 {} 行复用节点已有图片", index + 1),
            );
        }
        if !snapshot
            .document
            .connections
            .iter()
            .any(|connection| connection.from == source && &connection.to == reuse)
        {
            return rejected(
                "INVALID_INPUT",
                &format!("第 {} 行复用节点未连接到该生成源", index + 1),
            );
        }
        let has_active_or_unconfirmed = tasks.iter().any(|task| {
            &task.node_id == reuse
                && (matches!(task.state, TaskState::Queued | TaskState::Running)
                    || task.repair_required
                    || task.durability_warning)
        });
        if has_active_or_unconfirmed {
            return rejected(
                "STORAGE_CONFLICT",
                &format!("第 {} 行复用节点有活动或未确认任务", index + 1),
            );
        }
    }

    let Some(source_view) = snapshot_view
        .nodes
        .iter()
        .find(|node| node.id == source)
        .cloned()
    else {
        return rejected("NOT_FOUND", "生成源节点快照缺失");
    };
    // The original computes one position per requested row and sorts them by
    // (y, x); a reused row keeps its own position, a new row takes the position
    // at its row index. Computing only the new rows would shift layouts when a
    // batch mixes reused and new rows.
    let positions = generation::result_positions(&snapshot_view.nodes, &source_view, rows.len());
    let image_count = snapshot
        .document
        .nodes
        .iter()
        .filter(|node| node.node_type == CanvasNodeType::Image)
        .count();
    let mut revision = snapshot.session.revision;
    let mut latest: Option<DocumentView> = None;
    let mut created_node_ids: Vec<String> = Vec::new();
    let mut ready_rows: Vec<GenerationReadyRow> = Vec::new();
    let mut failed_row: Option<usize> = None;
    let mut operation_error: Option<TaskFailureView> = None;

    for (row_index, row) in rows.iter().enumerate() {
        if let Some(reuse) = &row.reuse_node {
            let patch = NodePatch {
                subtitle: Patch::Set(generation::display_subtitle(&row.prompt)),
                model_key: match &row.model_key {
                    Some(key) => Patch::Set(key.clone()),
                    None => Patch::Clear,
                },
                image_size: Patch::Set(row.size.clone()),
                ..NodePatch::default()
            };
            match apply_generation_graph_step(
                app,
                session,
                &document_id,
                revision,
                GraphOperation::UpdateNode {
                    node_id: reuse.clone(),
                    patch,
                },
                &mut latest,
            ) {
                Ok((next_revision, _affected)) => {
                    revision = next_revision;
                    ready_rows.push(GenerationReadyRow {
                        row_index,
                        node_id: reuse.clone(),
                        reused: true,
                    });
                }
                Err(error) => {
                    failed_row = Some(row_index);
                    operation_error = Some(task_failure(&error));
                    break;
                }
            }
            continue;
        }
        let (x, y) = positions.get(row_index).copied().unwrap_or((0.0, 0.0));
        let title = generation::result_title(image_count, row_index);
        let node = result_image_node(row, title, x, y);
        let (next_revision, affected) = match apply_generation_graph_step(
            app,
            session,
            &document_id,
            revision,
            GraphOperation::AddNode { node },
            &mut latest,
        ) {
            Ok(step) => step,
            Err(error) => {
                failed_row = Some(row_index);
                operation_error = Some(task_failure(&error));
                break;
            }
        };
        revision = next_revision;
        let Some(node_id) = affected.into_iter().next() else {
            failed_row = Some(row_index);
            operation_error = Some(TaskFailureView {
                code: String::from("INTERNAL"),
                detail: None,
                message: String::from("核心未返回新建节点的 id"),
            });
            break;
        };
        created_node_ids.push(node_id.clone());
        match apply_generation_graph_step(
            app,
            session,
            &document_id,
            revision,
            GraphOperation::Connect {
                from: source.clone(),
                to: node_id.clone(),
            },
            &mut latest,
        ) {
            Ok((next_revision, _affected)) => {
                revision = next_revision;
                ready_rows.push(GenerationReadyRow {
                    row_index,
                    node_id,
                    reused: false,
                });
            }
            Err(error) => {
                // The node is real; keep it and report the isolated fact. It is
                // deliberately absent from `ready_rows`.
                failed_row = Some(row_index);
                operation_error = Some(task_failure(&error));
                break;
            }
        }
    }

    generation_batch_result(
        latest,
        created_node_ids,
        ready_rows,
        failed_row,
        operation_error,
        None,
    )
}

fn apply_generation_graph_step(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    document_id: &str,
    expected_revision: DocumentRevision,
    operation: GraphOperation,
    latest: &mut Option<DocumentView>,
) -> Result<(DocumentRevision, Vec<String>), DesktopError> {
    let outcome = app.apply_graph_operation(ApplyGraphOperationRequest {
        document_id: document_id.to_owned(),
        expected_revision,
        operation,
    })?;
    let view = document_view(&outcome.document, &outcome.session);
    remember_document(session, &view, outcome.session);
    *latest = Some(view);
    Ok((outcome.revision, outcome.affected_node_ids))
}

fn result_image_node(row: &GenerationRow, title: String, x: f64, y: f64) -> CanvasNode {
    CanvasNode {
        node_type: CanvasNodeType::Image,
        id: String::new(),
        title,
        subtitle: Some(super::generation::display_subtitle(&row.prompt)),
        x: x.round(),
        y: y.round(),
        width: None,
        height: None,
        color: Some(String::from("#23c8ff")),
        model_key: row.model_key.clone(),
        image_size: Some(row.size.clone()),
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

fn generation_batch_result(
    document: Option<DocumentView>,
    created_node_ids: Vec<String>,
    ready_rows: Vec<GenerationReadyRow>,
    failed_row: Option<usize>,
    operation_error: Option<TaskFailureView>,
    document_error: Option<TaskFailureView>,
) -> BackendResult {
    BackendResult::GenerationBatchCreated {
        batch: Box::new(GenerationBatchResult {
            document,
            created_node_ids,
            ready_rows,
            failed_row,
            operation_error,
            document_error,
        }),
    }
}

fn parse_node_type(value: &str) -> Option<CanvasNodeType> {
    match value {
        "prompt" => Some(CanvasNodeType::Prompt),
        "note" => Some(CanvasNodeType::Note),
        "generator" => Some(CanvasNodeType::Generator),
        _ => None,
    }
}

fn ui_node(node_type: CanvasNodeType, count: usize, x: f64, y: f64) -> CanvasNode {
    let (label, subtitle, color) = match node_type {
        // `createNodeData`/`defaultSubtitle`/`defaultColor` in the React canvas.
        CanvasNodeType::Prompt => (
            "创意提示词",
            String::from("在这里输入你的创意描述..."),
            "#aaff00",
        ),
        CanvasNodeType::Note => ("新便签", String::from("记录一个新想法..."), "#ffdb5c"),
        CanvasNodeType::Generator => ("图像生成", String::from("跟随默认 · 模型未配置"), "#7c5cff"),
        _ => ("节点", String::new(), "#aaff00"),
    };
    CanvasNode {
        node_type,
        id: String::new(),
        title: format!("{label} {count}"),
        subtitle: Some(subtitle),
        x: x.round(),
        y: y.round(),
        width: None,
        height: None,
        color: Some(String::from(color)),
        model_key: None,
        image_size: None,
        generation_count: (node_type == CanvasNodeType::Generator).then_some(1),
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

fn graph(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    operation: GraphOperation,
) -> BackendResult {
    let Some((document_id, revision)) = current(session) else {
        return rejected("NO_DOCUMENT", "还没有打开画布，编辑未执行");
    };
    match app.apply_graph_operation(ApplyGraphOperationRequest {
        document_id,
        expected_revision: revision,
        operation,
    }) {
        Ok(outcome) => {
            let changed = outcome.revision != revision;
            let document = document_view(&outcome.document, &outcome.session);
            remember_document(session, &document, outcome.session);
            BackendResult::GraphApplied {
                document,
                changed,
                affected: outcome.affected_node_ids,
            }
        }
        Err(error) => failed(error),
    }
}

fn save(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    x: f64,
    y: f64,
    zoom: f64,
) -> BackendResult {
    let Some((document_id, mut revision)) = current(session) else {
        return BackendResult::Saved {
            save: SaveView::Failed {
                attempted_revision: 0,
                needs_save: false,
                save_warning: false,
                code: String::from("NO_DOCUMENT"),
                message: String::from("还没有打开画布，保存未执行"),
                target_replaced: false,
            },
        };
    };
    let target = (x, y, zoom);
    let viewport_changed = session
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .last_viewport
        != Some(target);
    if viewport_changed {
        let result = app.apply_graph_operation(ApplyGraphOperationRequest {
            document_id: document_id.clone(),
            expected_revision: revision,
            operation: GraphOperation::SetViewport {
                viewport: viewport(target.0, target.1, target.2),
            },
        });
        match result {
            Ok(outcome) => {
                revision = outcome.revision;
                let document = document_view(&outcome.document, &outcome.session);
                remember_document(session, &document, outcome.session);
            }
            Err(error) => {
                return save_failed(session, revision, error);
            }
        }
    }
    match app.save_document(SaveDocumentRequest {
        document_id,
        expected_revision: revision,
    }) {
        Ok(outcome) => save_outcome(session, outcome),
        Err(error) => save_failed(session, revision, error),
    }
}

fn save_outcome(session: &Arc<Mutex<WorkerSession>>, outcome: SaveOutcome) -> BackendResult {
    let save = match outcome {
        SaveOutcome::Saved {
            revision: saved,
            session: core_session,
            ..
        } => {
            remember_save_state(session, saved, &core_session);
            SaveView::Confirmed {
                revision: saved.value(),
                needs_save: core_session.needs_save,
                save_warning: core_session.save_warning,
            }
        }
        SaveOutcome::SavedWithUnknownDurability {
            revision: saved,
            error,
            session: core_session,
            ..
        } => {
            remember_save_state(session, saved, &core_session);
            SaveView::UnknownDurability {
                revision: saved.value(),
                needs_save: core_session.needs_save,
                save_warning: core_session.save_warning,
                message: describe(&error),
            }
        }
        SaveOutcome::SavedStale {
            saved_revision,
            current_revision,
            warning,
            session: core_session,
            ..
        } => {
            remember_save_state(session, current_revision, &core_session);
            SaveView::Stale {
                saved_revision: saved_revision.value(),
                current_revision: current_revision.value(),
                needs_save: core_session.needs_save,
                save_warning: core_session.save_warning,
                warning: warning.as_ref().map(describe),
            }
        }
        SaveOutcome::Failed {
            attempted_revision,
            error,
            target_replaced,
            session: core_session,
            ..
        } => {
            remember_save_state(session, attempted_revision, &core_session);
            SaveView::Failed {
                attempted_revision: attempted_revision.value(),
                needs_save: core_session.needs_save,
                save_warning: core_session.save_warning,
                code: error.code().as_str().to_owned(),
                message: error.message().to_owned(),
                target_replaced,
            }
        }
    };
    BackendResult::Saved { save }
}

fn save_failed(
    session: &Arc<Mutex<WorkerSession>>,
    attempted: DocumentRevision,
    error: DesktopError,
) -> BackendResult {
    let (needs_save, save_warning) = current_flags(session);
    remember_revision(session, attempted);
    BackendResult::Saved {
        save: SaveView::Failed {
            attempted_revision: attempted.value(),
            needs_save,
            save_warning,
            code: error.code().as_str().to_owned(),
            message: error.message().to_owned(),
            target_replaced: false,
        },
    }
}

fn session_guard(session: &Arc<Mutex<WorkerSession>>) -> std::sync::MutexGuard<'_, WorkerSession> {
    session
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn current(session: &Arc<Mutex<WorkerSession>>) -> Option<(String, DocumentRevision)> {
    let guard = session_guard(session);
    Some((guard.document_id.clone()?, guard.revision?))
}

fn current_flags(session: &Arc<Mutex<WorkerSession>>) -> (bool, bool) {
    let guard = session_guard(session);
    (guard.needs_save, guard.save_warning)
}

fn remember_open(
    session: &Arc<Mutex<WorkerSession>>,
    document: &DocumentView,
    core_session: DocumentSession,
) {
    let mut guard = session_guard(session);
    remember_open_in(&mut guard, document, core_session);
}

fn remember_open_in(
    guard: &mut WorkerSession,
    document: &DocumentView,
    core_session: DocumentSession,
) {
    guard.epoch = guard.epoch.saturating_add(1);
    guard.closed_for_intent = None;
    guard.document_id = Some(document.document_id.clone());
    guard.revision = Some(core_session.revision);
    guard.needs_save = core_session.needs_save;
    guard.save_warning = core_session.save_warning;
    guard.last_viewport = Some(viewport_to_parts(document.viewport));
}

fn remember_document(
    session: &Arc<Mutex<WorkerSession>>,
    document: &DocumentView,
    core_session: DocumentSession,
) {
    let mut guard = session_guard(session);
    guard.revision = Some(core_session.revision);
    guard.needs_save = core_session.needs_save;
    guard.save_warning = core_session.save_warning;
    guard.last_viewport = Some(viewport_to_parts(document.viewport));
}

fn remember_revision(session: &Arc<Mutex<WorkerSession>>, revision: DocumentRevision) {
    session_guard(session).revision = Some(revision);
}

/// Mirrors the authoritative core session after a save result. Revision alone
/// is not enough: the next failure path reads `needs_save`/`save_warning`.
fn remember_save_state(
    session: &Arc<Mutex<WorkerSession>>,
    revision: DocumentRevision,
    core_session: &DocumentSession,
) {
    let mut guard = session_guard(session);
    guard.revision = Some(revision);
    guard.needs_save = core_session.needs_save;
    guard.save_warning = core_session.save_warning;
}

fn clear_session(session: &Arc<Mutex<WorkerSession>>) {
    let mut guard = session_guard(session);
    guard.epoch = guard.epoch.saturating_add(1);
    guard.document_id = None;
    guard.revision = None;
    guard.needs_save = false;
    guard.save_warning = false;
    guard.last_viewport = None;
}

fn failed(error: DesktopError) -> BackendResult {
    BackendResult::Failed {
        code: error.code().as_str().to_owned(),
        message: error.message().to_owned(),
    }
}

fn rejected(code: &'static str, message: &str) -> BackendResult {
    BackendResult::Failed {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn task_failure(error: &DesktopError) -> TaskFailureView {
    TaskFailureView {
        code: error.code().as_str().to_owned(),
        // §7.2: keep the core's existing detail string instead of dropping it.
        detail: error.detail().map(|detail| detail.as_str().to_owned()),
        message: error.message().to_owned(),
    }
}

fn task_state_view(state: TaskState) -> TaskStateView {
    match state {
        TaskState::Queued => TaskStateView::Queued,
        TaskState::Running => TaskStateView::Running,
        TaskState::Succeeded => TaskStateView::Succeeded,
        TaskState::Failed => TaskStateView::Failed,
        TaskState::Cancelled => TaskStateView::Cancelled,
        TaskState::Interrupted => TaskStateView::Interrupted,
    }
}

fn task_view(snapshot: &TaskSnapshot) -> TaskView {
    TaskView {
        task_id: snapshot.task_id.clone(),
        document_id: snapshot.document_id.clone(),
        node_id: snapshot.node_id.clone(),
        batch_index: snapshot.batch_index,
        attempt: snapshot.attempt,
        input_revision: snapshot.input_revision.clone(),
        state: task_state_view(snapshot.state),
        provider_id: snapshot.provider_id.clone(),
        adapter_id: snapshot.adapter_id.clone(),
        model_key: snapshot.model_key.clone(),
        remote_model_id: snapshot.remote_model_id.clone(),
        execution_mode: match snapshot.execution_mode {
            RunMode::Mock => TaskExecutionModeView::Mock,
            RunMode::Real => TaskExecutionModeView::Real,
        },
        route_candidate_index: snapshot.route_candidate_index,
        execution_started: snapshot.execution_started,
        durability_warning: snapshot.durability_warning,
        repair_required: snapshot.repair_required,
        error_code: snapshot.error_code.clone(),
        error_detail: snapshot.error_detail.clone(),
        created_at: snapshot.created_at.clone(),
        updated_at: snapshot.updated_at.clone(),
    }
}

/// §3: after every task command (success or failure) re-read the authoritative
/// U11 table and U3 snapshot. Operation and refresh errors stay separate; a
/// failed refresh yields `None` plus its own error, never an empty table.
fn refresh_task_update(
    app: &CoreApp,
    session: &Arc<Mutex<WorkerSession>>,
    document_id: &str,
    operation_error: Option<TaskFailureView>,
) -> BackendResult {
    let (tasks, tasks_error) = match app.list_document_tasks(ListDocumentTasksRequest {
        document_id: document_id.to_owned(),
    }) {
        Ok(outcome) => (Some(outcome.tasks.iter().map(task_view).collect()), None),
        Err(error) => (None, Some(task_failure(&error))),
    };
    let (document, document_error) = match app.get_document_snapshot(GetDocumentSnapshotRequest {
        document_id: document_id.to_owned(),
    }) {
        Ok(outcome) => {
            let view = document_view(&outcome.document, &outcome.session);
            remember_document(session, &view, outcome.session);
            (Some(view), None)
        }
        Err(error) => (None, Some(task_failure(&error))),
    };
    BackendResult::TasksUpdated {
        update: Box::new(TaskUpdateView {
            document,
            tasks,
            operation_error,
            document_error,
            tasks_error,
        }),
    }
}

fn describe(error: &DesktopError) -> String {
    format!("{} ({})", error.message(), error.code().as_str())
}

fn viewport(x: f64, y: f64, zoom: f64) -> CanvasViewport {
    CanvasViewport {
        x,
        y,
        zoom,
        extra: BTreeMap::new(),
    }
}

fn model_kind_view(kind: ModelKind) -> ModelKindView {
    match kind {
        ModelKind::Chat => ModelKindView::Chat,
        ModelKind::Image => ModelKindView::Image,
        ModelKind::Video => ModelKindView::Video,
        ModelKind::Audio => ModelKindView::Audio,
    }
}

fn core_model_kind(kind: ModelKindView) -> ModelKind {
    match kind {
        ModelKindView::Chat => ModelKind::Chat,
        ModelKindView::Image => ModelKind::Image,
        ModelKindView::Video => ModelKind::Video,
        ModelKindView::Audio => ModelKind::Audio,
    }
}

fn model_routes_view(routes: &CoreModelRoutes) -> ModelRoutesView {
    ModelRoutesView {
        chat: routes.chat.clone(),
        image: routes.image.clone(),
        video: routes.video.clone(),
        audio: routes.audio.clone(),
    }
}

fn core_model_routes(routes: &ModelRoutesView) -> CoreModelRoutes {
    CoreModelRoutes {
        image: routes.image.clone(),
        video: routes.video.clone(),
        chat: routes.chat.clone(),
        audio: routes.audio.clone(),
    }
}

fn provider_view(provider: &drawcanvas_core::api::ProviderView) -> ProviderView {
    ProviderView {
        provider_id: provider.provider_id.clone(),
        adapter_id: provider.adapter_id.clone(),
        display_name: provider.display_name.clone(),
        base_url: provider.base_url.clone(),
        enabled: provider.enabled,
        has_api_key: provider.has_api_key,
        credential_state: credential_state_key(provider.credential_state),
        cleanup_pending: provider.cleanup_pending,
    }
}

fn credential_state_key(state: drawcanvas_core::api::CredentialState) -> String {
    use drawcanvas_core::api::CredentialState;
    match state {
        CredentialState::Missing => String::from("missing"),
        CredentialState::Configured => String::from("configured"),
        CredentialState::DecryptFailed => String::from("decrypt_failed"),
        CredentialState::Unavailable => String::from("unavailable"),
    }
}

fn model_view(model: &drawcanvas_core::api::ModelView) -> ModelView {
    ModelView {
        model_key: model.model_key.clone(),
        provider_id: model.provider_id.clone(),
        remote_model_id: model.remote_model_id.clone(),
        kind: model_kind_view(model.kind),
        display_name: model.display_name.clone(),
        source: model.source.clone(),
        enabled: model.enabled,
        available: model.available,
    }
}

fn model_config_view(snapshot: &drawcanvas_core::api::ModelConfigSnapshot) -> ModelConfigView {
    let (catalog_valid, catalog_version, catalog_error) = catalog_parts(&snapshot.catalog);
    ModelConfigView {
        config_revision: snapshot.config_revision.value(),
        catalog_valid,
        catalog_version,
        catalog_error,
        providers: snapshot.providers.iter().map(provider_view).collect(),
        models: snapshot.models.iter().map(model_view).collect(),
        routes: model_routes_view(&snapshot.routes),
        mock_ready: snapshot.mock_ready,
        real_ready: snapshot.real_ready,
    }
}

fn catalog_parts(status: &CatalogStatus) -> (bool, Option<String>, Option<String>) {
    (
        status.valid,
        status.catalog_version.clone(),
        status
            .error
            .as_ref()
            .map(|error| error.message().to_owned()),
    )
}

fn catalog_snapshot_view(
    snapshot: &drawcanvas_core::api::ModelCatalogSnapshot,
) -> CatalogSnapshotView {
    let (valid, catalog_version, error) = catalog_parts(&snapshot.catalog);
    CatalogSnapshotView {
        valid,
        catalog_version,
        error,
        adapters: snapshot
            .adapters
            .iter()
            .map(|adapter| CatalogAdapterView {
                adapter_id: adapter.adapter_id.clone(),
                fixed_base_url: adapter.fixed_base_url.clone(),
            })
            .collect(),
        models: snapshot
            .models
            .iter()
            .map(|template| CatalogModelTemplateView {
                adapter_id: template.adapter_id.clone(),
                remote_model_id: template.remote_model_id.clone(),
                kind: model_kind_view(template.kind),
                display_name: template.display_name.clone(),
                description: template.description.clone(),
                badge: template.badge.clone(),
                image_sizing: template
                    .image_sizing
                    .as_ref()
                    .map(|sizing| CatalogImageSizingView {
                        options: sizing
                            .options
                            .iter()
                            .map(|option| (option.value.clone(), option.label.clone()))
                            .collect(),
                        default_size: sizing.default_size.clone(),
                        supported_sizes: sizing.supported_sizes.clone(),
                    }),
            })
            .collect(),
        image_generation_sizes: snapshot.image_generation_sizes.clone(),
    }
}

fn durability_view(durability: Durability) -> DurabilityView {
    match durability {
        Durability::Synced => DurabilityView::Synced,
        Durability::BestEffort => DurabilityView::BestEffort,
        Durability::Unknown => DurabilityView::Unknown,
    }
}

fn model_config_saved(outcome: &drawcanvas_core::api::SetModelConfigOutcome) -> ModelConfigSaved {
    ModelConfigSaved {
        config_revision: outcome.config_revision.value(),
        changed: outcome.changed,
        durability: durability_view(outcome.durability),
        providers: outcome.providers.iter().map(provider_view).collect(),
        models: outcome.models.iter().map(model_view).collect(),
        routes: model_routes_view(&outcome.routes),
    }
}

fn write_model_config(app: &CoreApp, write: ModelConfigWrite) -> BackendResult {
    let expected_config_revision = match ConfigRevision::new(write.expected_revision) {
        Ok(revision) => revision,
        Err(error) => return failed(error),
    };
    let request = SetModelConfigRequest {
        expected_config_revision,
        providers: write
            .providers
            .iter()
            .map(|provider| ProviderConfigInput {
                provider_id: provider.provider_id.clone(),
                adapter_id: provider.adapter_id.clone(),
                display_name: provider.display_name.clone(),
                base_url: provider.base_url.clone(),
                enabled: provider.enabled,
            })
            .collect(),
        models: write
            .models
            .iter()
            .map(|model| ModelConfigInput {
                model_key: model.model_key.clone(),
                provider_id: model.provider_id.clone(),
                remote_model_id: model.remote_model_id.clone(),
                kind: core_model_kind(model.kind),
                display_name: model.display_name.clone(),
                enabled: model.enabled,
            })
            .collect(),
        routes: core_model_routes(&write.routes),
    };
    match app.set_model_config(request) {
        Ok(outcome) => BackendResult::ModelConfigSaved {
            saved: model_config_saved(&outcome),
        },
        Err(error) => failed(error),
    }
}

fn document_view(document: &CanvasDocument, session: &DocumentSession) -> DocumentView {
    DocumentView {
        document_id: document.id.clone(),
        name: document.name.clone(),
        nodes: document.nodes.iter().map(node_view).collect(),
        connections: document
            .connections
            .iter()
            .map(|connection| ConnectionView {
                id: connection.id.clone(),
                from: connection.from.clone(),
                to: connection.to.clone(),
            })
            .collect(),
        viewport: viewport_from_parts(
            document.viewport.x,
            document.viewport.y,
            document.viewport.zoom,
        ),
        persisted_viewport: (
            document.viewport.x,
            document.viewport.y,
            document.viewport.zoom,
        ),
        session: session_view(session),
    }
}

fn session_view(session: &DocumentSession) -> SessionView {
    SessionView {
        revision: session.revision.value(),
        needs_save: session.needs_save,
        save_warning: session.save_warning,
        last_confirmed_revision: session.last_confirmed_revision.map(DocumentRevision::value),
        last_replaced_revision: session.last_replaced_revision.map(DocumentRevision::value),
    }
}

fn node_view(node: &CanvasNode) -> NodeView {
    let editable_text = matches!(
        node.node_type,
        CanvasNodeType::Prompt | CanvasNodeType::Note
    );
    NodeView {
        id: node.id.clone(),
        type_key: node_type_key(node.node_type).to_owned(),
        kind: node_type_label(node.node_type),
        title: node.title.clone(),
        rect: {
            let (default_w, default_h) = super::model::default_node_size(
                node_type_key(node.node_type),
                node.collapsed.unwrap_or(false),
            );
            crate::canvas::geometry::Rect::new(
                node.x as f32,
                node.y as f32,
                node.width.map_or(default_w, |width| width as f32),
                node.height.map_or(default_h, |height| height as f32),
            )
        },
        text: editable_text.then(|| node.subtitle.clone().unwrap_or_default()),
        subtitle: node.subtitle.clone(),
        color: node.color.clone(),
        image_file: node.image_file_name.clone(),
        model_key: node.model_key.clone(),
        image_size: node.image_size.clone(),
        generation_count: node.generation_count,
        generation_status: node.generation_status.map(generation_status_key),
    }
}

fn node_type_key(node_type: CanvasNodeType) -> &'static str {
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

fn generation_status_key(status: CanvasGenerationStatus) -> String {
    String::from(match status {
        CanvasGenerationStatus::Queued => "queued",
        CanvasGenerationStatus::Generating => "generating",
        CanvasGenerationStatus::Succeeded => "succeeded",
        CanvasGenerationStatus::Failed => "failed",
    })
}

fn node_type_label(node_type: CanvasNodeType) -> String {
    String::from(match node_type {
        CanvasNodeType::Prompt => "提示词",
        CanvasNodeType::Storyboard => "分镜",
        CanvasNodeType::ShotList => "镜头清单",
        CanvasNodeType::Generator => "生成器",
        CanvasNodeType::Compositor => "合成",
        CanvasNodeType::Image => "图片",
        CanvasNodeType::LayerSplit => "切层",
        CanvasNodeType::ReferenceFolder => "参考",
        CanvasNodeType::Note => "便签",
        CanvasNodeType::Chat => "对话",
        CanvasNodeType::Video => "视频",
        CanvasNodeType::Audio => "音频",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::scheduler::{MAX_WAIT_MS, SaveScheduler, SaveTicket, SaveTrigger};
    use crate::editor::flow::{EditorFlow, EventRoute};
    use crate::editor::model::default_node_size;
    use crate::editor::model::{ModelEdit, ProviderEdit};
    use drawcanvas_core::api::Durability;

    fn temp_layout() -> NativeLayout {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

        // The managed root walks every component with `NOFOLLOW`, so the test
        // root must not sit behind the macOS `/var` temporary alias. The
        // process id + sequence keeps parallel tests on distinct roots.
        let temp = std::fs::canonicalize(std::env::temp_dir()).expect("canonical temp dir");
        let root = temp.join(format!(
            "drawcanvas-app-test-{}-{}",
            std::process::id(),
            NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        NativeLayout::new(root).expect("layout")
    }

    fn node() -> CanvasNode {
        CanvasNode {
            node_type: CanvasNodeType::Note,
            id: String::from("n1"),
            title: String::from("便签"),
            subtitle: None,
            x: 12.0,
            y: 34.0,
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

    #[test]
    fn node_view_resolves_missing_geometry_to_card_defaults() {
        let view = node_view(&node());
        assert_eq!(view.kind, "便签");
        let (width, height) = default_node_size("note", false);
        assert!((view.rect.w - width).abs() < 1e-3);
        assert!((view.rect.h - height).abs() < 1e-3);
    }

    #[test]
    fn remember_open_tracks_viewport_and_flags() {
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let document = DocumentView {
            document_id: String::from("doc"),
            name: String::from("画布"),
            nodes: vec![],
            connections: vec![],
            viewport: viewport_from_parts(10.0, 20.0, 8.0),
            persisted_viewport: (10.0, 20.0, 8.0),
            session: SessionView::default(),
        };
        remember_open(
            &session,
            &document,
            DocumentSession {
                document_id: String::from("doc"),
                revision: DocumentRevision::new(3).expect("revision"),
                last_confirmed_revision: None,
                last_replaced_revision: None,
                needs_save: true,
                save_warning: true,
            },
        );
        let guard = session.lock().expect("session");
        assert_eq!(guard.document_id.as_deref(), Some("doc"));
        assert_eq!(guard.revision.map(DocumentRevision::value), Some(3));
        assert!(guard.needs_save);
        assert!(guard.save_warning);
        assert_eq!(guard.last_viewport, Some((10.0, 20.0, 8.0)));
    }

    #[test]
    fn save_without_document_fails_without_fake_success() {
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let result = save(&app, &session, 0.0, 0.0, 1.0);
        match result {
            BackendResult::Saved {
                save: SaveView::Failed { code, .. },
            } => assert_eq!(code, "NO_DOCUMENT"),
            other => panic!("expected SaveView::Failed, got {other:?}"),
        }
    }

    #[test]
    fn save_outcome_mirrors_core_session_flags() {
        let session = Arc::new(Mutex::new(WorkerSession {
            epoch: 0,
            document_id: Some(String::from("doc")),
            revision: Some(DocumentRevision::new(3).expect("revision")),
            needs_save: true,
            save_warning: true,
            last_viewport: None,
            closed_for_intent: None,
            candidates: BTreeMap::new(),
        }));
        let outcome = SaveOutcome::Saved {
            revision: DocumentRevision::new(4).expect("revision"),
            durability: Durability::Synced,
            session: DocumentSession {
                document_id: String::from("doc"),
                revision: DocumentRevision::new(4).expect("revision"),
                last_confirmed_revision: Some(DocumentRevision::new(4).expect("revision")),
                last_replaced_revision: Some(DocumentRevision::new(4).expect("revision")),
                needs_save: false,
                save_warning: false,
            },
        };
        assert!(matches!(
            save_outcome(&session, outcome),
            BackendResult::Saved {
                save: SaveView::Confirmed { .. }
            }
        ));
        let guard = session.lock().expect("session");
        assert_eq!(guard.revision.map(DocumentRevision::value), Some(4));
        assert!(!guard.needs_save);
        assert!(!guard.save_warning);
    }

    #[test]
    fn image_node_defers_id_to_core_and_carries_media_name() {
        let node = image_node(String::from("abc.png"), Point::new(12.0, 34.0));
        assert!(
            node.id.is_empty(),
            "core assigns image-<uuid> for empty ids"
        );
        assert_eq!(node.node_type, CanvasNodeType::Image);
        assert_eq!(node.image_file_name.as_deref(), Some("abc.png"));
        assert_eq!((node.x, node.y), (12.0, 34.0));
    }

    #[test]
    fn viewport_only_change_chain_reaches_save_and_noop_keeps_clean() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .expect("create");
        let document_id = created.document_id.clone();

        // Production order: create (dirty) -> real save -> the adapter's
        // save outcome drives the session clean. On macOS this is Synced/
        // Saved; Unknown durability must not be accepted as a confirmation.
        let session = Arc::new(Mutex::new(WorkerSession {
            epoch: 0,
            document_id: Some(document_id.clone()),
            revision: Some(created.revision),
            needs_save: created.session.needs_save,
            save_warning: created.session.save_warning,
            last_viewport: None,
            closed_for_intent: None,
            candidates: BTreeMap::new(),
        }));
        let initial = app
            .save_document(SaveDocumentRequest {
                document_id: document_id.clone(),
                expected_revision: created.revision,
            })
            .expect("initial save");
        let clean_revision = match save_outcome(&session, initial) {
            BackendResult::Saved {
                save:
                    SaveView::Confirmed {
                        revision,
                        needs_save,
                        save_warning,
                    },
            } => {
                assert_eq!(revision, created.revision.value());
                assert!(!needs_save);
                assert!(!save_warning, "clean baseline must not carry a warning");
                DocumentRevision::new(revision).expect("revision")
            }
            other => panic!("macOS expected Synced Saved, got {other:?}"),
        };

        let target = CanvasViewport {
            x: 41.5,
            y: -8.25,
            zoom: 2.0,
            extra: BTreeMap::new(),
        };
        let first = graph(
            &app,
            &session,
            GraphOperation::SetViewport {
                viewport: target.clone(),
            },
        );
        let (changed, affected, dirty_revision_value, needs_save) = match first {
            BackendResult::GraphApplied {
                document,
                changed,
                affected,
            } => (
                changed,
                affected,
                document.session.revision,
                document.session.needs_save,
            ),
            other => panic!("unexpected graph result: {other:?}"),
        };
        assert!(changed, "set_viewport must advance the core revision");
        assert!(
            affected.is_empty(),
            "set_viewport has no affected nodes; changed cannot come from it"
        );
        assert_eq!(dirty_revision_value, clean_revision.value() + 1);
        let dirty_revision = DocumentRevision::new(dirty_revision_value).expect("dirty revision");
        assert!(needs_save);

        // View decision: a real change re-arms the save timeline.
        let mut scheduler = SaveScheduler::new();
        scheduler.attach_dirty(0, false);
        if changed {
            scheduler.mark_edit(0);
        }
        assert_eq!(scheduler.poll(1_199, true), None);
        assert_eq!(scheduler.poll(1_200, true), Some(SaveTrigger::Debounce));
        let ticket = scheduler.begin_save(1_200).expect("idle save slot");

        // Persist the viewport change with a real save, then let the adapter
        // outcome (not a hand-written confirmation) drive the scheduler.
        let persisted = app
            .save_document(SaveDocumentRequest {
                document_id,
                expected_revision: dirty_revision,
            })
            .expect("viewport save");
        let confirmed_revision = match save_outcome(&session, persisted) {
            BackendResult::Saved {
                save:
                    SaveView::Confirmed {
                        revision,
                        needs_save,
                        save_warning,
                    },
            } => {
                assert_eq!(revision, dirty_revision.value());
                assert!(!needs_save);
                assert!(!save_warning);
                assert!(
                    scheduler.note_save_confirmed(ticket, 1_300),
                    "the real save result must match the in-flight ticket"
                );
                revision
            }
            other => panic!("macOS expected Synced Saved, got {other:?}"),
        };

        // A no-op must not reset the unsaved age or mark the session dirty.
        let second = graph(
            &app,
            &session,
            GraphOperation::SetViewport { viewport: target },
        );
        match second {
            BackendResult::GraphApplied {
                document,
                changed,
                affected,
            } => {
                assert!(!changed, "same viewport must be a no-op");
                assert!(affected.is_empty());
                assert_eq!(document.session.revision, confirmed_revision);
                assert!(!document.session.needs_save);
                assert!(!document.session.save_warning);
            }
            other => panic!("unexpected no-op result: {other:?}"),
        }
        assert_eq!(scheduler.first_edit_at(), None);
        assert_eq!(scheduler.poll(60_000, false), None);
    }

    /// G10: a continuous wheel/zoom gesture never produces the 300 ms quiet
    /// window, so the editor submits one checkpoint `Save` at the 5000 ms
    /// bound with no prior `set_viewport`. This runs the real
    /// Editor decision -> worker command -> `CoreApp` chain and then reopens
    /// the document from the same data root: the persisted viewport must be
    /// the gesture's, not the stale 1.0.
    #[test]
    fn checkpoint_save_persists_a_continuous_zoom_without_a_prior_flush() {
        let layout = temp_layout();
        let root = layout.root().to_path_buf();
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout,
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let mut flow = EditorFlow::default();

        assert!(flow.begin_opening(1));
        let opened = run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        assert!(flow.accepts(&opened));
        let BackendResult::Opened { document } = &opened.result else {
            panic!("expected Opened");
        };
        let document_id = document.document_id.clone();
        flow.note_opened(
            opened.resulting_epoch.expect("new generation"),
            document_id.clone(),
        );
        flow.viewport_mut().reset(document.persisted_viewport);

        // Baseline clean, like the GUI's first save.
        let saved = run_event(
            &app,
            &session,
            2,
            EditorCommand::Save {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
            },
        );
        assert!(flow.accepts(&saved));
        assert!(matches!(
            saved.result,
            BackendResult::Saved {
                save: SaveView::Confirmed { .. }
            }
        ));

        // 10.140 s of wheel zoom: the quiet merge window never elapses, and the
        // editor sees one checkpoint due at the 5000 ms age bound.
        for t in (0..=10_140).step_by(281) {
            flow.viewport_mut().note_zoom(t);
        }
        let now = 10_141;
        assert!(flow.viewport().dirty());
        assert!(flow.viewport().checkpoint_due(now, MAX_WAIT_MS));
        let (x, y, zoom) = flow.viewport().target((12.5, -7.25), 0.763_380_2);
        assert!(zoom < 1.0, "the checkpoint must carry the on-screen zoom");

        // The checkpoint `Save` is the only viewport submit; the worker applies
        // the viewport inside the save (no separate set_viewport command).
        flow.note_save_started(3, ticket(now), (x, y, zoom));
        let saved = run_event(&app, &session, 3, EditorCommand::Save { x, y, zoom });
        assert!(flow.accepts(&saved));
        assert!(
            matches!(
                saved.result,
                BackendResult::Saved {
                    save: SaveView::Confirmed { .. }
                }
            ),
            "checkpoint save failed: {:?}",
            saved.result
        );
        let pending = flow.take_save_result(3).expect("checkpoint save identity");
        assert_eq!(pending.target, (x, y, zoom));
        assert!(
            flow.viewport_mut()
                .apply_save(pending.viewport_epoch, pending.target)
        );
        assert!(!flow.viewport().dirty());
        assert!(
            !flow
                .viewport()
                .checkpoint_due(now + MAX_WAIT_MS, MAX_WAIT_MS),
            "a confirmed checkpoint clears the age"
        );
        assert_eq!(
            session_guard(&session).last_viewport,
            Some((x, y, zoom)),
            "the worker must have applied the checkpoint viewport"
        );

        // Reopen from the same root: the checkpoint really reached the file.
        drop(session);
        drop(app);
        let reopened = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: NativeLayout::new(root).expect("reopened layout"),
        })
        .expect("reopened core app");
        let reopened_session = Arc::new(Mutex::new(WorkerSession::default()));
        let opened_again = run_event(
            &reopened,
            &reopened_session,
            4,
            EditorCommand::OpenDocument {
                document_id: document_id.clone(),
            },
        );
        let BackendResult::Opened { document } = &opened_again.result else {
            panic!("expected Opened after reopen: {:?}", opened_again.result);
        };
        assert_eq!(document.document_id, document_id);
        assert_eq!(
            document.persisted_viewport,
            (x, y, zoom),
            "the checkpoint viewport must survive a reopen from disk"
        );
    }

    #[test]
    fn unknown_durability_is_never_reported_as_confirmed() {
        use drawcanvas_core::error::ErrorCode;

        let session = Arc::new(Mutex::new(WorkerSession {
            epoch: 0,
            document_id: Some(String::from("doc")),
            revision: Some(DocumentRevision::new(3).expect("revision")),
            needs_save: false,
            save_warning: false,
            last_viewport: None,
            closed_for_intent: None,
            candidates: BTreeMap::new(),
        }));
        let outcome = SaveOutcome::SavedWithUnknownDurability {
            revision: DocumentRevision::new(4).expect("revision"),
            error: DesktopError::new(ErrorCode::IoError, None, "fsync 结果未知"),
            session: DocumentSession {
                document_id: String::from("doc"),
                revision: DocumentRevision::new(4).expect("revision"),
                last_confirmed_revision: Some(DocumentRevision::new(4).expect("revision")),
                last_replaced_revision: Some(DocumentRevision::new(4).expect("revision")),
                needs_save: false,
                save_warning: true,
            },
        };
        match save_outcome(&session, outcome) {
            BackendResult::Saved {
                save:
                    SaveView::UnknownDurability {
                        revision,
                        needs_save,
                        save_warning,
                        ..
                    },
            } => {
                assert_eq!(revision, 4);
                assert!(!needs_save);
                assert!(save_warning, "unknown durability must surface a warning");
            }
            other => panic!("Unknown durability must not be reported as Confirmed: {other:?}"),
        }
        let guard = session.lock().expect("session");
        assert!(guard.save_warning);
        assert!(!guard.needs_save);
    }

    #[test]
    fn add_node_uses_react_defaults_and_core_assigned_id() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .expect("create");
        let session = Arc::new(Mutex::new(WorkerSession {
            epoch: 0,
            document_id: Some(created.document_id.clone()),
            revision: Some(created.revision),
            needs_save: created.session.needs_save,
            save_warning: created.session.save_warning,
            last_viewport: None,
            closed_for_intent: None,
            candidates: BTreeMap::new(),
        }));
        let result = add_node(&app, &session, "note", 100.4, 200.6);
        match result {
            BackendResult::GraphApplied {
                document,
                changed,
                affected,
            } => {
                assert!(changed);
                assert_eq!(affected.len(), 1);
                let node = document
                    .nodes
                    .iter()
                    .find(|node| node.id == affected[0])
                    .expect("added node");
                assert_eq!(node.type_key, "note");
                assert_eq!(node.title, "新便签 1");
                assert_eq!(node.text.as_deref(), Some("记录一个新想法..."));
                assert!((node.rect.x - 100.0).abs() < 1e-3);
                assert!((node.rect.y - 201.0).abs() < 1e-3);
                assert!(affected[0].starts_with("note-"));
                assert!(document.session.needs_save);
            }
            other => panic!("unexpected add result: {other:?}"),
        }
    }

    #[test]
    fn generator_node_stays_unconfigured_without_model_config() {
        let (generator, subtitle) = {
            let node = ui_node(CanvasNodeType::Generator, 2, 10.0, 20.0);
            let subtitle = node.subtitle.clone();
            (node, subtitle)
        };
        assert_eq!(generator.title, "图像生成 2");
        assert_eq!(subtitle.as_deref(), Some("跟随默认 · 模型未配置"));
        assert!(generator.model_key.is_none());
        assert!(generator.image_size.is_none());
        assert_eq!(generator.generation_count, Some(1));
        assert_eq!(generator.color.as_deref(), Some("#7c5cff"));
    }

    #[test]
    fn disconnect_removes_the_edge_but_keeps_both_nodes() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .expect("create");
        let session = Arc::new(Mutex::new(WorkerSession {
            epoch: 0,
            document_id: Some(created.document_id.clone()),
            revision: Some(created.revision),
            needs_save: created.session.needs_save,
            save_warning: created.session.save_warning,
            last_viewport: None,
            closed_for_intent: None,
            candidates: BTreeMap::new(),
        }));
        let prompt = match add_node(&app, &session, "prompt", 0.0, 0.0) {
            BackendResult::GraphApplied { affected, .. } => affected[0].clone(),
            other => panic!("prompt: {other:?}"),
        };
        let generator = match add_node(&app, &session, "generator", 400.0, 0.0) {
            BackendResult::GraphApplied { affected, .. } => affected[0].clone(),
            other => panic!("generator: {other:?}"),
        };
        let connected = graph(
            &app,
            &session,
            GraphOperation::Connect {
                from: prompt.clone(),
                to: generator.clone(),
            },
        );
        let connection = match connected {
            BackendResult::GraphApplied { document, .. } => document.connections[0].id.clone(),
            other => panic!("connect: {other:?}"),
        };
        let disconnected = graph(
            &app,
            &session,
            GraphOperation::Disconnect {
                connection_id: connection,
            },
        );
        match disconnected {
            BackendResult::GraphApplied {
                document, changed, ..
            } => {
                assert!(changed);
                assert!(document.connections.is_empty());
                assert_eq!(document.nodes.len(), 2);
                assert!(document.nodes.iter().any(|node| node.id == prompt));
                assert!(document.nodes.iter().any(|node| node.id == generator));
            }
            other => panic!("disconnect: {other:?}"),
        }
    }

    #[test]
    fn document_switch_is_rejected_while_a_session_exists() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession {
            epoch: 0,
            document_id: Some(String::from("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")),
            revision: Some(DocumentRevision::new(1).expect("revision")),
            needs_save: true,
            save_warning: false,
            last_viewport: None,
            closed_for_intent: None,
            candidates: BTreeMap::new(),
        }));
        match execute(&app, &session, 0, EditorCommand::NewDocument { name: None }) {
            BackendResult::Failed { code, .. } => assert_eq!(code, "STORAGE_CONFLICT"),
            other => panic!("switch must be rejected: {other:?}"),
        }
    }

    #[test]
    fn submit_rejects_edits_without_a_document() {
        let mut backend = CoreBackend::for_test(Arc::new(Mutex::new(WorkerSession::default())));
        let error = backend.submit(EditorCommand::MoveNode {
            node: String::from("n1"),
            x: 1.0,
            y: 2.0,
        });
        assert!(matches!(
            error,
            Err(BackendError::Rejected {
                code: "NO_DOCUMENT",
                ..
            })
        ));
    }

    /// Runs one command through the real adapter and assembles the event the
    /// worker would send (same helper as `worker_loop`).
    fn run_event(
        app: &CoreApp,
        session: &Arc<Mutex<WorkerSession>>,
        request_id: u64,
        command: EditorCommand,
    ) -> BackendEvent {
        let (epoch, document_id) = {
            let guard = session_guard(session);
            (guard.epoch, guard.document_id.clone())
        };
        let label = command.label();
        let result = execute(app, session, epoch, command);
        backend_event(request_id, label, epoch, document_id, result, session)
    }

    /// Mirrors `Editor::apply_event`: release the command's own count only on a
    /// matching identity, then check whether the event belongs to the session.
    fn deliver(flow: &mut EditorFlow, event: &BackendEvent) -> bool {
        flow.route_event(event) == EventRoute::Current
    }

    fn ticket(now: u64) -> SaveTicket {
        SaveScheduler::new().begin_save(now).expect("idle ticket")
    }

    /// R3: after close and reopen of the *same* document id, a command captured
    /// in the old session generation is rejected by the worker, and a late save
    /// result cannot take the new save slot.
    #[test]
    fn stale_session_commands_and_events_are_rejected_after_reopen() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let mut flow = EditorFlow::default();

        assert!(flow.begin_opening(1));
        let opened = run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        assert!(flow.accepts(&opened), "first open belongs to request 1");
        let BackendResult::Opened { document } = &opened.result else {
            panic!("expected Opened, got {:?}", opened.result);
        };
        let document_id = document.document_id.clone();
        flow.note_opened(
            opened.resulting_epoch.expect("new generation"),
            document_id.clone(),
        );
        flow.viewport_mut().reset(document.persisted_viewport);
        assert_eq!(flow.session_epoch(), 1);

        // Real save makes the session clean so the close can succeed.
        let saved = run_event(
            &app,
            &session,
            2,
            EditorCommand::Save {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
            },
        );
        assert!(matches!(
            saved.result,
            BackendResult::Saved {
                save: SaveView::Confirmed { .. }
            }
        ));

        // Close with the finalizing request bound; the event carries the next
        // session generation.
        flow.begin_waiting();
        assert!(flow.begin_finalizing(false, false, false).is_ok());
        flow.confirm_finalizing(3);
        let closed = run_event(
            &app,
            &session,
            3,
            EditorCommand::Close {
                discard_changes: false,
                intent_id: None,
            },
        );
        assert!(flow.accepts(&closed));
        flow.note_closed(closed.resulting_epoch.expect("new generation"));
        assert_eq!(flow.session_epoch(), 2);
        assert_eq!(flow.document_id(), None);

        // Reopen the same document id: generation 3.
        assert!(flow.begin_opening(4));
        let reopened = run_event(
            &app,
            &session,
            4,
            EditorCommand::OpenDocument {
                document_id: document_id.clone(),
            },
        );
        assert!(flow.accepts(&reopened));
        flow.note_opened(
            reopened.resulting_epoch.expect("new generation"),
            document_id.clone(),
        );
        flow.viewport_mut().reset((0.0, 0.0, 1.0));
        assert_eq!(flow.session_epoch(), 3);

        // A command captured in generation 1 must not touch the new session.
        let stale = execute(
            &app,
            &session,
            1,
            EditorCommand::SetViewport {
                x: 50.0,
                y: 60.0,
                zoom: 2.0,
            },
        );
        match stale {
            BackendResult::Failed { code, .. } => assert_eq!(code, "STALE_SESSION"),
            other => panic!("stale command must be rejected, got {other:?}"),
        }

        // A late save event from the old generation is dropped by the flow and
        // cannot clear the new pending slot.
        flow.note_save_started(9, ticket(0), (0.0, 0.0, 1.0));
        let late = BackendEvent {
            request_id: 7,
            label: "保存",
            document_id: Some(document_id),
            session_epoch: 1,
            resulting_epoch: None,
            result: BackendResult::Saved {
                save: SaveView::Confirmed {
                    revision: 2,
                    needs_save: false,
                    save_warning: false,
                },
            },
        };
        assert!(!flow.accepts(&late));
        assert!(flow.take_save_result(7).is_none());
        assert_eq!(flow.pending_save().map(|save| save.request_id), Some(9));
    }

    /// R2: a core close rejection (dirty session, no discard) arrives as a
    /// matching failure; the finalizing phase aborts and the same session stays
    /// editable with its revision intact.
    #[test]
    fn rejected_close_restores_editing_and_keeps_the_session() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let mut flow = EditorFlow::default();

        assert!(flow.begin_opening(1));
        let opened = run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        assert!(flow.accepts(&opened));
        let BackendResult::Opened { document } = &opened.result else {
            panic!("expected Opened");
        };
        flow.note_opened(
            opened.resulting_epoch.expect("new generation"),
            document.document_id.clone(),
        );

        // The document is dirty (new document), so a plain close is refused.
        flow.begin_waiting();
        assert!(flow.begin_finalizing(false, false, false).is_ok());
        flow.confirm_finalizing(5);
        let failed_close = run_event(
            &app,
            &session,
            5,
            EditorCommand::Close {
                discard_changes: false,
                intent_id: None,
            },
        );
        assert!(flow.accepts(&failed_close));
        match &failed_close.result {
            BackendResult::Failed { code, .. } => assert_eq!(code, "STORAGE_CONFLICT"),
            other => panic!("dirty close must be rejected, got {other:?}"),
        }
        assert!(flow.abort_finalizing());
        assert!(!flow.frozen(), "editing resumes after a failed close");
        assert_eq!(flow.document_id(), Some(document.document_id.as_str()));

        // The session still accepts a real graph edit on the current epoch.
        let edited = run_event(
            &app,
            &session,
            6,
            EditorCommand::AddNode {
                node_type: String::from("note"),
                x: 10.0,
                y: 10.0,
            },
        );
        assert!(flow.accepts(&edited));
        assert!(matches!(
            edited.result,
            BackendResult::GraphApplied { changed: true, .. }
        ));
    }

    /// R1 with the real adapter: a save result that arrives after a wheel zoom
    /// must not clear the newer touch; the next `set_viewport` submits the
    /// on-screen zoom (2.0), and the core stores 2.0 instead of rewinding to 1.
    #[test]
    fn saved_result_does_not_rewind_the_next_viewport_submit() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let mut flow = EditorFlow::default();

        assert!(flow.begin_opening(1));
        let opened = run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        assert!(flow.accepts(&opened));
        let BackendResult::Opened { document } = &opened.result else {
            panic!("expected Opened");
        };
        flow.note_opened(
            opened.resulting_epoch.expect("new generation"),
            document.document_id.clone(),
        );
        flow.viewport_mut().reset(document.persisted_viewport);
        assert_eq!(document.persisted_viewport.2, 1.0);

        // The UI submits a save for the untouched viewport and records the
        // viewport generation it saw.
        flow.note_save_started(2, ticket(0), (0.0, 0.0, 1.0));
        let saved = run_event(
            &app,
            &session,
            2,
            EditorCommand::Save {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
            },
        );
        assert!(flow.accepts(&saved));
        assert!(matches!(
            saved.result,
            BackendResult::Saved {
                save: SaveView::Confirmed { .. }
            }
        ));

        // A wheel zoom happens before the result is processed.
        flow.viewport_mut().note_zoom(10);
        let pending = flow.take_save_result(2).expect("matching save");
        assert!(
            !flow
                .viewport_mut()
                .apply_save(pending.viewport_epoch, pending.target),
            "the stale save snapshot must not clear the newer touch"
        );

        // The next submit uses the on-screen zoom, and the real core stores it.
        let target = flow.viewport().target((0.0, 0.0), 2.0);
        assert_eq!(target.2, 2.0);
        flow.viewport_mut().note_submitted(3);
        let applied = run_event(
            &app,
            &session,
            3,
            EditorCommand::SetViewport {
                x: target.0,
                y: target.1,
                zoom: target.2,
            },
        );
        assert!(flow.accepts(&applied));
        let BackendResult::GraphApplied { document, .. } = &applied.result else {
            panic!("expected GraphApplied");
        };
        assert_eq!(document.persisted_viewport.2, 2.0);
        assert!(
            flow.viewport_mut()
                .apply_graph(3, document.persisted_viewport)
        );
        assert!(!flow.viewport().dirty());
    }

    /// R1 with the real adapter and worker-event shape: a command accepted in
    /// the closed generation, executed after the same document id was reopened,
    /// fails as `STALE_SESSION` carrying its own old generation/target; its
    /// event releases no current-session count and is dropped by the view.
    #[test]
    fn stale_command_failure_keeps_the_reopened_session_counts() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let mut flow = EditorFlow::default();

        assert!(flow.begin_opening(1));
        flow.note_submitted(1);
        let opened = run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        assert!(deliver(&mut flow, &opened));
        let BackendResult::Opened { document } = &opened.result else {
            panic!("expected Opened");
        };
        let document_id = document.document_id.clone();
        flow.note_opened(
            opened.resulting_epoch.expect("new generation"),
            document_id.clone(),
        );
        flow.viewport_mut().reset(document.persisted_viewport);

        // Real save makes the session clean.
        flow.note_submitted(2);
        let saved = run_event(
            &app,
            &session,
            2,
            EditorCommand::Save {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
            },
        );
        assert!(deliver(&mut flow, &saved));
        assert!(matches!(
            saved.result,
            BackendResult::Saved {
                save: SaveView::Confirmed { .. }
            }
        ));

        // An edit command accepted in this generation, not executed yet.
        flow.note_submitted(9);

        // Close, then reopen the same document id.
        flow.begin_waiting();
        assert!(flow.begin_finalizing(false, false, false).is_ok());
        flow.confirm_finalizing(3);
        flow.note_submitted(3);
        let closed = run_event(
            &app,
            &session,
            3,
            EditorCommand::Close {
                discard_changes: false,
                intent_id: None,
            },
        );
        assert!(deliver(&mut flow, &closed));
        flow.note_closed(closed.resulting_epoch.expect("new generation"));

        assert!(flow.begin_opening(4));
        flow.note_submitted(4);
        let reopened = run_event(
            &app,
            &session,
            4,
            EditorCommand::OpenDocument {
                document_id: document_id.clone(),
            },
        );
        assert!(deliver(&mut flow, &reopened));
        flow.note_opened(
            reopened.resulting_epoch.expect("new generation"),
            document_id.clone(),
        );
        flow.viewport_mut().reset((0.0, 0.0, 1.0));

        flow.note_submitted(10);
        assert_eq!(flow.in_flight_current(), 1);

        // The old command now executes in generation 3 and is rejected.
        let failure = execute(
            &app,
            &session,
            1,
            EditorCommand::SetViewport {
                x: 1.0,
                y: 2.0,
                zoom: 2.0,
            },
        );
        match &failure {
            BackendResult::Failed { code, .. } => assert_eq!(code, "STALE_SESSION"),
            other => panic!("stale command must be rejected, got {other:?}"),
        }
        let stale = backend_event(
            9,
            "平移画布",
            1,
            Some(document_id.clone()),
            failure,
            &session,
        );
        assert_eq!(stale.session_epoch, 1, "keeps its own generation");
        assert_eq!(stale.resulting_epoch, None);
        assert_eq!(
            stale.document_id.as_deref(),
            Some(document_id.as_str()),
            "keeps its own target document, not the new session's identity"
        );
        assert!(!deliver(&mut flow, &stale));
        assert_eq!(
            flow.in_flight_current(),
            1,
            "the reopened session's count is untouched"
        );
    }

    /// Picks one adapter with a core-fixed address and one of its templates, so
    /// the test never hardcodes a model table or a guessed gateway.
    fn fixture_selection(
        catalog: &CatalogSnapshotView,
    ) -> (ProviderEdit, ModelEdit, ModelRoutesView) {
        let adapter = catalog
            .adapters
            .iter()
            .find(|adapter| adapter.fixed_base_url.is_some())
            .expect("an adapter with a core-fixed address");
        let template = catalog
            .models
            .iter()
            .find(|template| template.adapter_id == adapter.adapter_id)
            .expect("a template for that adapter");
        let provider = ProviderEdit {
            provider_id: String::from("ui-provider"),
            adapter_id: adapter.adapter_id.clone(),
            display_name: String::from("UI 服务商"),
            base_url: adapter.fixed_base_url.clone().expect("fixed address"),
            enabled: true,
        };
        let model = ModelEdit {
            model_key: format!("ui-provider:{}", template.remote_model_id),
            provider_id: String::from("ui-provider"),
            remote_model_id: template.remote_model_id.clone(),
            kind: template.kind,
            display_name: template.display_name.clone(),
            enabled: true,
        };
        let mut routes = ModelRoutesView::default();
        routes
            .for_kind_mut(template.kind)
            .push(model.model_key.clone());
        (provider, model, routes)
    }

    /// M2: the read-only catalog is a real projection of the verified D10
    /// artifact (adapters, templates, fixed address), not a UI table.
    #[test]
    fn catalog_projection_reports_d10_adapters_and_templates() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let catalog = match execute(&app, &session, 0, EditorCommand::GetModelCatalog) {
            BackendResult::ModelCatalogLoaded { catalog } => catalog,
            other => panic!("catalog: {other:?}"),
        };
        assert!(catalog.valid, "embedded D10 must verify");
        assert_eq!(catalog.adapters.len(), 5);
        assert_eq!(catalog.models.len(), 51);
        let openai = catalog
            .adapters
            .iter()
            .find(|adapter| adapter.adapter_id == "openai")
            .expect("openai adapter");
        assert_eq!(
            openai.fixed_base_url.as_deref(),
            Some("https://api.openai.com/v1"),
            "fixed address comes from core, not the UI"
        );
        assert!(
            catalog
                .models
                .iter()
                .any(|model| model.adapter_id == "openai"),
            "templates are projected per adapter"
        );
    }

    /// M2: an empty configuration writes one provider + model + route through
    /// the real U14, and the re-read U13 shows them with the new revision.
    #[test]
    fn empty_config_round_trips_provider_model_and_route() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));

        let empty = match execute(&app, &session, 0, EditorCommand::GetModelConfig) {
            BackendResult::ModelConfigLoaded { config } => config,
            other => panic!("config: {other:?}"),
        };
        assert_eq!(empty.config_revision, 0);
        assert!(empty.providers.is_empty());

        let catalog = match execute(&app, &session, 0, EditorCommand::GetModelCatalog) {
            BackendResult::ModelCatalogLoaded { catalog } => catalog,
            other => panic!("catalog: {other:?}"),
        };
        let (provider, model, routes) = fixture_selection(&catalog);
        let write = ModelConfigWrite {
            expected_revision: 0,
            providers: vec![provider],
            models: vec![model.clone()],
            routes,
        };
        let saved = match execute(&app, &session, 0, EditorCommand::SetModelConfig { write }) {
            BackendResult::ModelConfigSaved { saved } => saved,
            other => panic!("save: {other:?}"),
        };
        assert!(saved.changed);
        assert_eq!(saved.config_revision, 1);
        assert_eq!(saved.durability, DurabilityView::Synced);
        assert_eq!(saved.providers.len(), 1);
        assert!(saved.models[0].available, "catalog confirms the template");

        let reread = match execute(&app, &session, 0, EditorCommand::GetModelConfig) {
            BackendResult::ModelConfigLoaded { config } => config,
            other => panic!("reread: {other:?}"),
        };
        assert_eq!(reread.config_revision, 1);
        assert_eq!(reread.providers.len(), 1);
        assert_eq!(reread.providers[0].credential_state, "missing");
        assert_eq!(reread.models.len(), 1);
        assert_eq!(reread.models[0].model_key, model.model_key);
        assert!(
            reread
                .routes
                .for_kind(model.kind)
                .contains(&model.model_key),
            "route persisted in the same request"
        );
    }

    /// M2: a stale revision is a conflict, never a silent overwrite; the
    /// authoritative revision and entries stay as written.
    #[test]
    fn stale_config_revision_is_rejected_without_writing() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let catalog = match execute(&app, &session, 0, EditorCommand::GetModelCatalog) {
            BackendResult::ModelCatalogLoaded { catalog } => catalog,
            other => panic!("catalog: {other:?}"),
        };
        let (provider, model, routes) = fixture_selection(&catalog);
        let write = ModelConfigWrite {
            expected_revision: 0,
            providers: vec![provider.clone()],
            models: vec![model.clone()],
            routes: routes.clone(),
        };
        assert!(matches!(
            execute(&app, &session, 0, EditorCommand::SetModelConfig { write }),
            BackendResult::ModelConfigSaved { .. }
        ));

        let stale = ModelConfigWrite {
            expected_revision: 0,
            providers: vec![provider],
            models: vec![model],
            routes,
        };
        match execute(
            &app,
            &session,
            0,
            EditorCommand::SetModelConfig { write: stale },
        ) {
            BackendResult::Failed { code, .. } => assert_eq!(code, "STORAGE_CONFLICT"),
            other => panic!("stale write must conflict: {other:?}"),
        }
        let reread = match execute(&app, &session, 0, EditorCommand::GetModelConfig) {
            BackendResult::ModelConfigLoaded { config } => config,
            other => panic!("reread: {other:?}"),
        };
        assert_eq!(reread.config_revision, 1);
        assert_eq!(reread.providers.len(), 1);
    }

    /// M2: disabling a provider while leaving its route in the same request is
    /// rejected by core; clearing the route in that same request succeeds. This
    /// is exactly the projection rule the panel enforces.
    #[test]
    fn disabled_provider_requires_its_routes_removed_in_the_same_request() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let catalog = match execute(&app, &session, 0, EditorCommand::GetModelCatalog) {
            BackendResult::ModelCatalogLoaded { catalog } => catalog,
            other => panic!("catalog: {other:?}"),
        };
        let (provider, model, routes) = fixture_selection(&catalog);
        let configured = ModelConfigWrite {
            expected_revision: 0,
            providers: vec![provider.clone()],
            models: vec![model.clone()],
            routes: routes.clone(),
        };
        assert!(matches!(
            execute(
                &app,
                &session,
                0,
                EditorCommand::SetModelConfig { write: configured }
            ),
            BackendResult::ModelConfigSaved { .. }
        ));

        let mut disabled = provider;
        disabled.enabled = false;
        let still_routed = ModelConfigWrite {
            expected_revision: 1,
            providers: vec![disabled.clone()],
            models: vec![model.clone()],
            routes: routes.clone(),
        };
        match execute(
            &app,
            &session,
            0,
            EditorCommand::SetModelConfig {
                write: still_routed,
            },
        ) {
            BackendResult::Failed { code, .. } => assert_eq!(code, "INVALID_INPUT"),
            other => panic!("disabled provider with a route must be invalid: {other:?}"),
        }

        let cleared = ModelConfigWrite {
            expected_revision: 1,
            providers: vec![disabled],
            models: vec![model],
            routes: ModelRoutesView::default(),
        };
        let saved = match execute(
            &app,
            &session,
            0,
            EditorCommand::SetModelConfig { write: cleared },
        ) {
            BackendResult::ModelConfigSaved { saved } => saved,
            other => panic!("clearing the route should succeed: {other:?}"),
        };
        assert!(saved.changed);
        assert_eq!(saved.config_revision, 2);
        assert!(!saved.providers[0].enabled);
        assert!(saved.routes.image.is_empty());
    }

    /// M2-C real FIFO shape: two config reads accepted before a New executes
    /// are not rejected by the moved document generation, while a document
    /// command from the old generation still is.
    #[test]
    fn config_commands_survive_a_document_epoch_change() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));

        // Both reads were accepted at document generation 0.
        let first = execute(&app, &session, 0, EditorCommand::GetModelConfig);
        assert!(matches!(first, BackendResult::ModelConfigLoaded { .. }));

        // FIFO: the New runs before the queued config commands.
        let new = execute(&app, &session, 0, EditorCommand::NewDocument { name: None });
        let BackendResult::Opened { .. } = new else {
            panic!("new must open: {new:?}");
        };
        assert_ne!(session_guard(&session).epoch, 0);

        // The queued config commands still execute for the core root.
        let queued = execute(&app, &session, 0, EditorCommand::GetModelCatalog);
        assert!(
            matches!(queued, BackendResult::ModelCatalogLoaded { .. }),
            "config read must not be rejected by a document epoch: {queued:?}"
        );
        let queued_config = execute(&app, &session, 0, EditorCommand::GetModelConfig);
        assert!(matches!(
            queued_config,
            BackendResult::ModelConfigLoaded { .. }
        ));

        // Document commands keep the generation gate.
        let stale = execute(&app, &session, 0, EditorCommand::GetModelConfig);
        assert!(matches!(stale, BackendResult::ModelConfigLoaded { .. }));
        let stale_doc = execute(
            &app,
            &session,
            0,
            EditorCommand::Save {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
            },
        );
        match stale_doc {
            BackendResult::Failed { code, .. } => assert_eq!(code, "STALE_SESSION"),
            other => panic!("stale document command must be rejected: {other:?}"),
        }
    }

    /// M2-D: a real corrupt U13 file fails with INVALID_FILE; the panel keeps
    /// the display but locks writes until a successful re-read of the same root.
    #[test]
    fn corrupt_config_read_locks_panel_writes_until_success() {
        use crate::editor::model_panel::{ModelPanel, WriteBlocker};

        let layout = temp_layout();
        let root = layout.root().to_path_buf();
        std::fs::create_dir_all(root.join("settings")).expect("settings dir");
        let config_path = root.join("settings").join("model-config.json");
        std::fs::write(&config_path, b"{ this is not valid json").expect("corrupt config");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout,
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));

        let failed = execute(&app, &session, 0, EditorCommand::GetModelConfig);
        let code = match failed {
            BackendResult::Failed { code, .. } => code,
            other => panic!("corrupt config must fail the read: {other:?}"),
        };
        assert_eq!(code, "INVALID_FILE");

        let catalog = match execute(&app, &session, 0, EditorCommand::GetModelCatalog) {
            BackendResult::ModelCatalogLoaded { catalog } => catalog,
            other => panic!("catalog read failed: {other:?}"),
        };
        let mut panel = ModelPanel::new();
        panel.apply_catalog(catalog);
        panel.note_config_failed(&code, "配置文件损坏");
        assert_eq!(panel.write_blocker(), Some(WriteBlocker::ReadFailed));
        assert!(panel.projection().is_none());

        // Repair the same root and re-read: the write gate clears.
        std::fs::remove_file(&config_path).expect("remove corrupt file");
        let loaded = execute(&app, &session, 0, EditorCommand::GetModelConfig);
        let BackendResult::ModelConfigLoaded { config } = loaded else {
            panic!("repaired read must load: {loaded:?}");
        };
        panel.apply_config(config, false);
        assert_ne!(panel.write_blocker(), Some(WriteBlocker::ReadFailed));
    }

    /// M2-F with the real legacy fixture: renaming one provider submits only
    /// that row, the write succeeds, and every old manual/discovered row is
    /// preserved (count and other fields unchanged).
    #[test]
    fn legacy_fixture_write_only_submits_the_changed_provider() {
        use crate::editor::model_panel::ModelPanel;

        const V8_FIXTURE: &str = include_str!(
            "../../../../docs/migration/fixtures/stage3/settings/model-config-v8-no-native.json"
        );
        let layout = temp_layout();
        let root = layout.root().to_path_buf();
        std::fs::create_dir_all(root.join("settings")).expect("settings dir");
        std::fs::write(
            root.join("settings").join("model-config.json"),
            V8_FIXTURE.as_bytes(),
        )
        .expect("v8 fixture");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout,
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));

        let loaded = execute(&app, &session, 0, EditorCommand::GetModelConfig);
        let BackendResult::ModelConfigLoaded { config } = loaded else {
            panic!("legacy config must load: {loaded:?}");
        };
        let before_providers = config.providers.len();
        let before_models = config.models.len();
        assert!(before_providers > 1, "fixture has several providers");
        let catalog = match execute(&app, &session, 0, EditorCommand::GetModelCatalog) {
            BackendResult::ModelCatalogLoaded { catalog } => catalog,
            other => panic!("catalog read failed: {other:?}"),
        };
        let mut panel = ModelPanel::new();
        panel.apply_catalog(catalog);
        panel.apply_config(config, false);

        let mut provider = panel
            .providers
            .iter()
            .find(|provider| provider.provider_id == "fixture-openai")
            .cloned()
            .expect("fixture provider");
        provider.display_name = String::from("SYNTHETIC renamed");
        panel.upsert_provider(provider);
        let write = panel.projection().expect("projection");
        assert_eq!(write.providers.len(), 1, "only the changed row is sent");
        assert!(write.models.is_empty(), "unchanged legacy rows are omitted");

        let saved = execute(&app, &session, 0, EditorCommand::SetModelConfig { write });
        let saved = match saved {
            BackendResult::ModelConfigSaved { saved } => saved,
            other => panic!("changed-row write must succeed: {other:?}"),
        };
        assert!(saved.changed);

        let reloaded = execute(&app, &session, 0, EditorCommand::GetModelConfig);
        let BackendResult::ModelConfigLoaded { config } = reloaded else {
            panic!("reload failed: {reloaded:?}");
        };
        assert_eq!(config.providers.len(), before_providers);
        assert_eq!(config.models.len(), before_models);
        assert!(config.providers.iter().any(|provider| {
            provider.provider_id == "fixture-openai" && provider.display_name == "SYNTHETIC renamed"
        }));
    }

    /// G10-R real chain: a physical storage failure blocks the timeline; only a
    /// genuinely new viewport edit re-arms the 5000 ms checkpoint, and once the
    /// storage recovers that checkpoint persists the viewport for a reopen.
    #[cfg(unix)]
    #[test]
    fn failed_checkpoint_is_rearmed_only_by_a_new_edit_and_recovers() {
        use crate::canvas::scheduler::{MAX_WAIT_MS, SaveTrigger};
        use crate::editor::flow::ViewportFlow;
        use std::os::unix::fs::PermissionsExt;

        let layout = temp_layout();
        let root = layout.root().to_path_buf();
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout,
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let mut flow = EditorFlow::default();

        assert!(flow.begin_opening(1));
        let opened = run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        assert!(flow.accepts(&opened));
        let BackendResult::Opened { document } = &opened.result else {
            panic!("expected Opened");
        };
        let document_id = document.document_id.clone();
        flow.note_opened(
            opened.resulting_epoch.expect("new generation"),
            document_id.clone(),
        );
        flow.viewport_mut().reset(document.persisted_viewport);
        let baselined = run_event(
            &app,
            &session,
            2,
            EditorCommand::Save {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
            },
        );
        assert!(matches!(
            baselined.result,
            BackendResult::Saved {
                save: SaveView::Confirmed { .. }
            }
        ));

        // Real storage failure: make the projects directory physically
        // unwritable, then save a changed viewport.
        let projects = root.join("projects");
        std::fs::set_permissions(&projects, std::fs::Permissions::from_mode(0o555))
            .expect("block projects dir");
        let target = (12.5, -7.25, 0.763_380_2);
        let failed = run_event(
            &app,
            &session,
            3,
            EditorCommand::Save {
                x: target.0,
                y: target.1,
                zoom: target.2,
            },
        );
        match failed.result {
            BackendResult::Saved {
                save: SaveView::Failed { .. },
            } => {}
            other => panic!("storage failure must fail the save: {other:?}"),
        }

        // The failed gate does not retry on its own; a new local edit (the same
        // mark_edit the scroll handler performs) re-arms the max-wait bound.
        let mut scheduler = SaveScheduler::new();
        let mut viewport = ViewportFlow::default();
        viewport.reset((0.0, 0.0, 1.0));
        viewport.note_zoom(0);
        scheduler.mark_edit(0);
        let ticket = scheduler.begin_save(1_000).expect("idle save slot");
        assert!(scheduler.note_save_failed(ticket));
        assert!(scheduler.save_failed());
        assert_eq!(
            scheduler.poll(60_000, true),
            None,
            "no automatic retry without a new edit"
        );
        assert!(viewport.checkpoint_due(5_000, MAX_WAIT_MS));

        std::fs::set_permissions(&projects, std::fs::Permissions::from_mode(0o755))
            .expect("restore projects dir");
        viewport.note_zoom(5_000);
        scheduler.mark_edit(5_000);
        assert!(!scheduler.save_failed(), "the new edit re-arms the gate");
        assert_eq!(scheduler.poll(5_000, true), Some(SaveTrigger::MaxWait));

        let saved = run_event(
            &app,
            &session,
            4,
            EditorCommand::Save {
                x: target.0,
                y: target.1,
                zoom: target.2,
            },
        );
        assert!(
            matches!(
                saved.result,
                BackendResult::Saved {
                    save: SaveView::Confirmed { .. }
                }
            ),
            "recovered checkpoint must persist: {:?}",
            saved.result
        );

        // Reopen from the same root: the recovered checkpoint reached the file.
        drop(session);
        drop(app);
        let reopened = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: NativeLayout::new(root).expect("reopened layout"),
        })
        .expect("reopened core app");
        let reopened_session = Arc::new(Mutex::new(WorkerSession::default()));
        let opened = run_event(
            &reopened,
            &reopened_session,
            5,
            EditorCommand::OpenDocument {
                document_id: document_id.clone(),
            },
        );
        let BackendResult::Opened { document } = opened.result else {
            panic!("expected Opened after recovery: {opened:?}");
        };
        assert_eq!(
            document.persisted_viewport, target,
            "the recovered viewport must survive a reopen"
        );
    }

    /// §9.22 UI chain: the frozen press-time selection moves by one shared world
    /// delta at zoom 2, is submitted as one `MoveNodes`, advances exactly one
    /// revision, fails as a whole for a bad batch, and retries after failure.
    #[test]
    fn atomic_group_move_ui_chain_is_one_revision_and_recovers_as_a_group() {
        use crate::canvas::geometry::{Point, Viewport};
        use crate::canvas::view::{CanvasView, NodeMove};
        use crate::editor::scene::{HANDLE_HIT_RADIUS, NODE_MIN_SIZE, Scene};

        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core app");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let mut flow = EditorFlow::default();
        assert!(flow.begin_opening(1));
        let opened = run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        assert!(flow.accepts(&opened));
        let BackendResult::Opened { document } = &opened.result else {
            panic!("expected Opened");
        };
        let document_id = document.document_id.clone();
        flow.note_opened(
            opened.resulting_epoch.expect("generation"),
            document_id.clone(),
        );
        flow.viewport_mut().reset(document.persisted_viewport);

        let add_a = run_event(
            &app,
            &session,
            2,
            EditorCommand::AddNode {
                node_type: String::from("note"),
                x: 100.0,
                y: 100.0,
            },
        );
        let BackendResult::GraphApplied { affected, .. } = &add_a.result else {
            panic!("add a failed: {:?}", add_a.result);
        };
        let id_a = affected.first().cloned().expect("node a id");
        let add_b = run_event(
            &app,
            &session,
            3,
            EditorCommand::AddNode {
                node_type: String::from("note"),
                x: 400.0,
                y: 300.0,
            },
        );
        let BackendResult::GraphApplied {
            document, affected, ..
        } = &add_b.result
        else {
            panic!("add b failed: {:?}", add_b.result);
        };
        let id_b = affected.first().cloned().expect("node b id");
        let before_revision = document.session.revision;
        let scene = Scene::from_document(document);
        let rect_a = scene.node(&id_a).expect("node a").rect;
        let rect_b = scene.node(&id_b).expect("node b").rect;

        // Shift-dual selection, then one group drag at zoom 2.
        let mut canvas = CanvasView::new(Viewport::new(Point::new(0.0, 0.0), 2.0));
        canvas.selection = vec![id_a.clone(), id_b.clone()];
        let frozen: Vec<(String, crate::canvas::geometry::Rect)> = canvas
            .selection
            .iter()
            .filter_map(|id| scene.node(id).map(|node| (id.clone(), node.rect)))
            .collect();
        let press = Point::new(rect_a.center().x * 2.0, rect_a.center().y * 2.0);
        assert!(
            canvas
                .begin_node_press_group(&id_a, press, frozen, NODE_MIN_SIZE, HANDLE_HIT_RADIUS,)
                .is_ok()
        );
        canvas.update_pointer(Point::new(press.x + 40.0, press.y + 20.0), None);
        let intent = canvas.end_drag().expect("group intent");
        let command = EditorCommand::from_intent(intent).expect("group command");
        assert!(matches!(&command, EditorCommand::MoveNodes { moves } if moves.len() == 2));
        let moved = run_event(&app, &session, 4, command);
        let BackendResult::GraphApplied {
            document,
            changed,
            affected,
        } = &moved.result
        else {
            panic!("group move failed: {:?}", moved.result);
        };
        assert!(changed, "a real group move changes the document");
        assert_eq!(affected, &vec![id_a.clone(), id_b.clone()]);
        assert_eq!(
            document.session.revision,
            before_revision + 1,
            "one atomic operation, one revision"
        );
        assert!(document.session.needs_save);
        let after_a = document
            .nodes
            .iter()
            .find(|node| node.id == id_a)
            .expect("a");
        let after_b = document
            .nodes
            .iter()
            .find(|node| node.id == id_b)
            .expect("b");
        assert_eq!(
            (after_a.rect.x, after_a.rect.y),
            (rect_a.x + 20.0, rect_a.y + 10.0)
        );
        assert_eq!(
            (after_b.rect.x, after_b.rect.y),
            (rect_b.x + 20.0, rect_b.y + 10.0)
        );
        assert_eq!(
            (after_a.rect.w, after_a.rect.h),
            (rect_a.w, rect_a.h),
            "size untouched"
        );

        // A bad batch fails as a whole and leaves coordinates/revision alone.
        let bad = run_event(
            &app,
            &session,
            5,
            EditorCommand::MoveNodes {
                moves: vec![
                    NodeMove {
                        node: id_a.clone(),
                        x: after_a.rect.x + 5.0,
                        y: after_a.rect.y + 5.0,
                    },
                    NodeMove {
                        node: String::from("missing-node"),
                        x: 1.0,
                        y: 1.0,
                    },
                ],
            },
        );
        match bad.result {
            BackendResult::Failed { code, .. } => assert_eq!(code, "INVALID_INPUT"),
            other => panic!("bad batch must be rejected: {other:?}"),
        }
        let snapshot = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: document_id.clone(),
            })
            .expect("snapshot after failed batch");
        assert_eq!(snapshot.session.revision.value(), before_revision + 1);
        let unchanged_a = snapshot
            .document
            .nodes
            .iter()
            .find(|node| node.id == id_a)
            .expect("a after failure");
        assert_eq!(
            (unchanged_a.x, unchanged_a.y),
            (f64::from(after_a.rect.x), f64::from(after_a.rect.y))
        );

        // Retry after the failure moves the same group again.
        let retried = run_event(
            &app,
            &session,
            6,
            EditorCommand::MoveNodes {
                moves: vec![
                    NodeMove {
                        node: id_a.clone(),
                        x: after_a.rect.x + 5.0,
                        y: after_a.rect.y + 5.0,
                    },
                    NodeMove {
                        node: id_b.clone(),
                        x: after_b.rect.x + 5.0,
                        y: after_b.rect.y + 5.0,
                    },
                ],
            },
        );
        let BackendResult::GraphApplied {
            document,
            changed,
            affected,
        } = &retried.result
        else {
            panic!("retry failed: {:?}", retried.result);
        };
        assert!(changed);
        assert_eq!(affected.len(), 2);
        assert_eq!(document.session.revision, before_revision + 2);

        // All-no-op is accepted without a revision bump or dirty flag.
        let current_a = document
            .nodes
            .iter()
            .find(|node| node.id == id_a)
            .expect("a current");
        let current_b = document
            .nodes
            .iter()
            .find(|node| node.id == id_b)
            .expect("b current");
        let noop = run_event(
            &app,
            &session,
            7,
            EditorCommand::MoveNodes {
                moves: vec![
                    NodeMove {
                        node: id_a.clone(),
                        x: current_a.rect.x,
                        y: current_a.rect.y,
                    },
                    NodeMove {
                        node: id_b.clone(),
                        x: current_b.rect.x,
                        y: current_b.rect.y,
                    },
                ],
            },
        );
        let BackendResult::GraphApplied {
            document,
            changed,
            affected,
        } = &noop.result
        else {
            panic!("noop failed: {:?}", noop.result);
        };
        assert!(!changed);
        assert!(affected.is_empty());
        assert_eq!(document.session.revision, before_revision + 2);
    }
    /// UI-R0 §6.2 on the real worker bridge + isolated CoreApp: preparing a
    /// candidate must not disturb the current session, its epoch or its
    /// document; releasing the candidate must only close its own session.
    #[test]
    fn candidate_prepare_and_release_never_touch_the_current_session() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let opened = run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        let BackendResult::Opened { document: current } = &opened.result else {
            panic!("open failed: {:?}", opened.result);
        };
        let current_id = current.document_id.clone();
        let (epoch_before, revision_before) = {
            let guard = session_guard(&session);
            (guard.epoch, guard.revision)
        };

        let prepared = run_event(
            &app,
            &session,
            2,
            EditorCommand::PrepareDocument {
                intent_id: 7,
                source: PrepareSource::New {
                    name: Some(String::from("候选")),
                },
            },
        );
        let BackendResult::CandidatePrepared {
            intent_id,
            candidate_id,
            document,
        } = &prepared.result
        else {
            panic!("prepare failed: {:?}", prepared.result);
        };
        assert_eq!(*intent_id, 7);
        assert_eq!(document.name, "候选");
        {
            let guard = session_guard(&session);
            assert_eq!(guard.document_id.as_deref(), Some(current_id.as_str()));
            assert_eq!(guard.epoch, epoch_before);
            assert_eq!(guard.revision, revision_before);
            assert_eq!(guard.candidates.len(), 1);
        }
        // A second candidate is refused instead of leaking sessions.
        let second = run_event(
            &app,
            &session,
            3,
            EditorCommand::PrepareDocument {
                intent_id: 8,
                source: PrepareSource::New { name: None },
            },
        );
        assert!(matches!(
            second.result,
            BackendResult::Failed { ref code, .. } if code == "STORAGE_CONFLICT"
        ));

        let released = run_event(
            &app,
            &session,
            4,
            EditorCommand::ReleaseCandidate {
                intent_id: 7,
                candidate_id: candidate_id.clone(),
            },
        );
        assert!(matches!(
            released.result,
            BackendResult::CandidateReleased { intent_id: 7, .. }
        ));
        {
            let guard = session_guard(&session);
            assert_eq!(guard.document_id.as_deref(), Some(current_id.as_str()));
            assert_eq!(guard.epoch, epoch_before);
            assert!(guard.candidates.is_empty());
        }
        // The current session still accepts edits after the release.
        let edit = run_event(
            &app,
            &session,
            5,
            EditorCommand::AddNode {
                node_type: String::from("note"),
                x: 10.0,
                y: 20.0,
            },
        );
        assert!(matches!(edit.result, BackendResult::GraphApplied { .. }));
    }

    /// Adopt is bound to the intent that prepared the candidate; a mismatched
    /// intent is rejected and leaves both the candidate and the current
    /// session untouched. A late release is idempotent.
    #[test]
    fn adopt_requires_the_matching_intent_and_release_is_idempotent() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let prepared = run_event(
            &app,
            &session,
            1,
            EditorCommand::PrepareDocument {
                intent_id: 3,
                source: PrepareSource::New {
                    name: Some(String::from("将被采用")),
                },
            },
        );
        let BackendResult::CandidatePrepared {
            candidate_id,
            document,
            ..
        } = &prepared.result
        else {
            panic!("prepare failed: {:?}", prepared.result);
        };
        let prepared_id = document.document_id.clone();

        let wrong = run_event(
            &app,
            &session,
            2,
            EditorCommand::AdoptCandidate {
                intent_id: 99,
                candidate_id: candidate_id.clone(),
            },
        );
        assert!(matches!(
            wrong.result,
            BackendResult::Failed { ref code, .. } if code == "STALE_SESSION"
        ));
        assert_eq!(session_guard(&session).candidates.len(), 1);

        let adopted = run_event(
            &app,
            &session,
            3,
            EditorCommand::AdoptCandidate {
                intent_id: 3,
                candidate_id: candidate_id.clone(),
            },
        );
        let BackendResult::Opened { document } = &adopted.result else {
            panic!("adopt failed: {:?}", adopted.result);
        };
        assert_eq!(document.document_id, prepared_id);
        assert_eq!(
            session_guard(&session).document_id.as_deref(),
            Some(prepared_id.as_str())
        );
        assert!(session_guard(&session).candidates.is_empty());

        // The adopted session is now the current one; a late release of the
        // old candidate id reports released without touching it.
        let late = run_event(
            &app,
            &session,
            4,
            EditorCommand::ReleaseCandidate {
                intent_id: 3,
                candidate_id: candidate_id.clone(),
            },
        );
        assert!(matches!(
            late.result,
            BackendResult::CandidateReleased { intent_id: 3, .. }
        ));
        assert_eq!(
            session_guard(&session).document_id.as_deref(),
            Some(prepared_id.as_str())
        );
    }
    /// §7.1 C1/C2 on the real worker bridge: a stale prepare is rejected before
    /// creating any core session; adoption never overwrites a live current
    /// document; only the intent's own confirmed close authorizes adoption.
    #[test]
    fn candidate_close_transition_and_stale_prepare_are_enforced() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        let opened = run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        let BackendResult::Opened { document: old } = &opened.result else {
            panic!("open failed: {:?}", opened.result);
        };
        let old_id = old.document_id.clone();
        assert_eq!(session_guard(&session).epoch, 1);

        // C2: epoch 0 command while the worker is at epoch 1 must not create a
        // core candidate (or any core session).
        let stale = execute(
            &app,
            &session,
            0,
            EditorCommand::PrepareDocument {
                intent_id: 11,
                source: PrepareSource::New {
                    name: Some(String::from("stale candidate")),
                },
            },
        );
        assert!(matches!(
            stale,
            BackendResult::Failed { ref code, .. } if code == "STALE_SESSION"
        ));
        assert!(session_guard(&session).candidates.is_empty());

        let prepared = run_event(
            &app,
            &session,
            2,
            EditorCommand::PrepareDocument {
                intent_id: 7,
                source: PrepareSource::New {
                    name: Some(String::from("candidate")),
                },
            },
        );
        let BackendResult::CandidatePrepared { candidate_id, .. } = &prepared.result else {
            panic!("prepare failed: {:?}", prepared.result);
        };

        // C1: adopting while the source document is still current is refused
        // and the old document/session stays intact.
        let early = execute(
            &app,
            &session,
            1,
            EditorCommand::AdoptCandidate {
                intent_id: 7,
                candidate_id: candidate_id.clone(),
            },
        );
        assert!(matches!(
            early,
            BackendResult::Failed { ref code, .. } if code == "STORAGE_CONFLICT"
        ));
        assert_eq!(
            session_guard(&session).document_id.as_deref(),
            Some(old_id.as_str())
        );

        // A close ordered by another intent is not an allowed transition.
        let wrong_close = run_event(
            &app,
            &session,
            3,
            EditorCommand::Close {
                discard_changes: true,
                intent_id: Some(9),
            },
        );
        assert!(matches!(wrong_close.result, BackendResult::Closed { .. }));
        let wrong_adopt = execute(
            &app,
            &session,
            2,
            EditorCommand::AdoptCandidate {
                intent_id: 7,
                candidate_id: candidate_id.clone(),
            },
        );
        assert!(matches!(
            wrong_adopt,
            BackendResult::Failed { ref code, .. } if code == "STALE_SESSION"
        ));
        assert!(session_guard(&session).document_id.is_none());

        let released = run_event(
            &app,
            &session,
            4,
            EditorCommand::ReleaseCandidate {
                intent_id: 7,
                candidate_id: candidate_id.clone(),
            },
        );
        assert!(matches!(
            released.result,
            BackendResult::CandidateReleased { intent_id: 7, .. }
        ));
    }

    #[test]
    fn matching_close_allows_adoption_and_initial_adoption_stays_reachable() {
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core");
        let session = Arc::new(Mutex::new(WorkerSession::default()));
        run_event(&app, &session, 1, EditorCommand::NewDocument { name: None });
        let prepared = run_event(
            &app,
            &session,
            2,
            EditorCommand::PrepareDocument {
                intent_id: 7,
                source: PrepareSource::New {
                    name: Some(String::from("adopt me")),
                },
            },
        );
        let BackendResult::CandidatePrepared {
            candidate_id,
            document,
            ..
        } = &prepared.result
        else {
            panic!("prepare failed: {:?}", prepared.result);
        };
        let candidate_doc = document.document_id.clone();

        let closed = run_event(
            &app,
            &session,
            3,
            EditorCommand::Close {
                discard_changes: true,
                intent_id: Some(7),
            },
        );
        assert!(matches!(closed.result, BackendResult::Closed { .. }));
        assert_eq!(session_guard(&session).epoch, 2);

        let adopted = run_event(
            &app,
            &session,
            4,
            EditorCommand::AdoptCandidate {
                intent_id: 7,
                candidate_id: candidate_id.clone(),
            },
        );
        let BackendResult::Opened { document } = &adopted.result else {
            panic!("adopt failed: {:?}", adopted.result);
        };
        assert_eq!(document.document_id, candidate_doc);
        assert!(session_guard(&session).closed_for_intent.is_none());

        // Duplicate adopt is refused, and the late release is idempotent.
        let duplicate = run_event(
            &app,
            &session,
            5,
            EditorCommand::AdoptCandidate {
                intent_id: 7,
                candidate_id: candidate_id.clone(),
            },
        );
        assert!(matches!(duplicate.result, BackendResult::Failed { .. }));
        let late = run_event(
            &app,
            &session,
            6,
            EditorCommand::ReleaseCandidate {
                intent_id: 7,
                candidate_id: candidate_id.clone(),
            },
        );
        assert!(matches!(
            late.result,
            BackendResult::CandidateReleased { intent_id: 7, .. }
        ));

        // Initial adoption (intent started with no active canvas) still works:
        // separate root/session, prepare at epoch 0, adopt directly.
        let fresh_app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: temp_layout(),
        })
        .expect("core");
        let fresh = Arc::new(Mutex::new(WorkerSession::default()));
        let prepared = run_event(
            &fresh_app,
            &fresh,
            1,
            EditorCommand::PrepareDocument {
                intent_id: 5,
                source: PrepareSource::New { name: None },
            },
        );
        let BackendResult::CandidatePrepared { candidate_id, .. } = &prepared.result else {
            panic!("initial prepare failed: {:?}", prepared.result);
        };
        let adopted = execute(
            &fresh_app,
            &fresh,
            0,
            EditorCommand::AdoptCandidate {
                intent_id: 5,
                candidate_id: candidate_id.clone(),
            },
        );
        assert!(matches!(adopted, BackendResult::Opened { .. }));
    }
}
