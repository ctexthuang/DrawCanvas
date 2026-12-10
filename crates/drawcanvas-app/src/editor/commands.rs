//! UI intents and the backend seam for the editor.
//!
//! The editor never touches the data root, the network or the core DTOs
//! directly. It converts a finished gesture into one [`EditorCommand`] and hands
//! it to an [`EditorBackend`]. [`super::core_backend::CoreBackend`] maps each
//! command 1:1 onto the matching `CoreApp` request on a background worker;
//! [`UnavailableBackend`] remains for the case where the data root or the core
//! handle cannot be constructed, and reports `NotConnected` so the UI shows an
//! honest "后端未接入" instead of a fake success.

use std::path::{Path, PathBuf};

use crate::canvas::geometry::Point;
use crate::canvas::view::{CanvasIntent, NodeMove};

use super::model::{BackendEvent, ModelConfigWrite};

pub(crate) const MAX_FOLDER_IMAGES: usize = 50;

pub(crate) fn is_importable_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp"
            )
        })
}

/// Source of a document candidate that is prepared before the current canvas
/// is touched. `New` carries the requested name; `Import` the picked file.
#[derive(Debug, Clone, PartialEq)]
pub enum PrepareSource {
    New { name: Option<String> },
    Import { source: PathBuf },
    Managed { document_id: String },
}

/// One requested result image for the visible generator entry (B1a-II fills
/// this). The full prompt is preserved; the worker derives the display
/// subtitle with a Unicode-safe 80-character cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationRow {
    /// An existing empty image node already connected from `source`; only
    /// terminal, confirmed task keys may be reused.
    pub reuse_node: Option<String>,
    pub prompt: String,
    /// `None` means "follow the core default route"; an explicit key is never
    /// swapped or normalized by the app.
    pub model_key: Option<String>,
    pub size: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderImageAction {
    Earlier,
    Later,
    Remove,
}

/// One user-level request produced by the editor.
#[derive(Debug, Clone, PartialEq)]
pub enum EditorCommand {
    ListDocuments,
    RecordDocumentAccess {
        document_id: String,
        opened: bool,
    },
    DeleteDocument {
        document_id: String,
        file_sha256: String,
        external_sha256: Option<String>,
        expected_revision: Option<u64>,
        confirm_absence: bool,
    },
    /// Kept for the core worker's create path and its regression chains; the
    /// UI now goes through `PrepareDocument`/`AdoptCandidate`.
    #[allow(dead_code)]
    NewDocument {
        name: Option<String>,
    },
    /// UI-R0 §6.2: build one not-yet-displayed document candidate in its own
    /// core session; the current session and its epoch stay untouched.
    PrepareDocument {
        intent_id: u64,
        source: PrepareSource,
    },
    /// Adopt the prepared candidate; only a matching, still-owned candidate is
    /// accepted. This is the only step that opens a session for it.
    AdoptCandidate {
        intent_id: u64,
        candidate_id: String,
    },
    /// Close only the intent's own candidate session (discard_changes=true);
    /// published media is never deleted and the current session is untouched.
    ReleaseCandidate {
        intent_id: u64,
        candidate_id: String,
    },
    /// U13: read the non-sensitive model configuration snapshot.
    GetModelConfig,
    /// Read-only catalog projection (adapters and built-in D10 templates).
    GetModelCatalog,
    /// U14: write one full non-sensitive editable projection.
    SetModelConfig {
        write: ModelConfigWrite,
    },
    /// Reads one managed image through the core (never by local path).
    ReadImage {
        file_name: String,
    },
    /// Two-step image import: `import_media`, then `add_node` at `at`.
    ImportImage {
        source: PathBuf,
        at: Point,
    },
    /// Import media on the worker, then append in one graph/history operation.
    ImportFolderImages {
        node: String,
        expected_files: Vec<String>,
        sources: Vec<PathBuf>,
    },
    ImportImageNode {
        node: String,
        expected_file: Option<String>,
        sources: Vec<PathBuf>,
    },
    /// Adds one minimal node (prompt/note/generator) at a world position.
    /// The adapter supplies the React defaults; core assigns the node id.
    AddNode {
        node_type: String,
        x: f64,
        y: f64,
    },
    /// Deletes one connection, never its endpoint nodes.
    Disconnect {
        connection_id: String,
    },
    OpenDocument {
        document_id: String,
    },
    /// Saves the current revision, persisting the canvas viewport as part of
    /// the same operation. Fields are the persisted f64 values: untouched
    /// axes keep the document's original number, not the display f32.
    Save {
        x: f64,
        y: f64,
        zoom: f64,
    },
    ExportDocument {
        target: PathBuf,
    },
    Close {
        discard_changes: bool,
        /// The navigation intent that ordered this close, if any. The worker
        /// uses it only to record which intent's source session was closed, so
        /// a candidate can be adopted only across that exact transition.
        intent_id: Option<u64>,
    },
    MoveNode {
        node: String,
        x: f32,
        y: f32,
    },
    /// One atomic core `move_nodes` for the frozen press-time selection.
    MoveNodes {
        moves: Vec<NodeMove>,
    },
    ResizeNode {
        node: String,
        width: Option<f32>,
        height: Option<f32>,
    },
    UpdateNodeGeometry {
        node: String,
        x: Option<f32>,
        y: Option<f32>,
        width: Option<f32>,
        height: Option<f32>,
    },
    /// Prompt/note text lives in `subtitle` in the document contract.
    UpdateNodeText {
        node: String,
        text: String,
    },
    Connect {
        from: String,
        to: String,
    },
    DeleteNodes {
        nodes: Vec<String>,
    },
    SetViewport {
        x: f64,
        y: f64,
        zoom: f64,
    },
    MoveGraphHistory {
        redo: bool,
    },
    CopyNodes {
        nodes: Vec<String>,
    },
    GroupImages {
        nodes: Vec<String>,
    },
    SetFolderCollapsed {
        node: String,
        collapsed: bool,
    },
    EditFolderImage {
        node: String,
        expected_files: Vec<String>,
        index: usize,
        action: FolderImageAction,
    },
    PasteNodes {
        marker: String,
        at: Point,
    },
    /// App-private task commands (§A). They carry only user intent; the worker
    /// captures the current document/epoch and applies the core U9–U12 rules.
    /// The visible generate/cancel/repair entries are B batch, so the
    /// submission-side variants are exercised by the private harness only.
    #[allow(
        dead_code,
        reason = "B batch wires the visible generate/cancel/repair entries"
    )]
    SubmitImageTask {
        node: String,
        batch_index: u32,
        prompt: String,
        model_key: Option<String>,
        size: String,
        reference_image_file_names: Option<Vec<String>>,
    },
    #[allow(dead_code, reason = "B batch wires the visible cancel entry")]
    CancelTask {
        task_id: String,
    },
    #[allow(dead_code, reason = "B batch wires the visible repair entry")]
    RepairTaskRegistration {
        task_id: String,
    },
    /// Only re-reads the authoritative U11 table and U3 snapshot.
    RefreshTasks,
    /// One full engine advance; the returned projection is limited to the
    /// document captured when this command was accepted.
    AdvanceTasks,
    /// B1a-I: persist the generator's explicit model/size/count through one
    /// `UpdateNode` patch. Private to the app; B1a-II wires the visible
    /// controls.
    #[allow(dead_code, reason = "B1a-II wires the visible generator controls")]
    UpdateGenerationSettings {
        node: String,
        /// `None` leaves the field alone, `Some(None)` clears an explicit
        /// model (follow the core default), `Some(Some(_))` sets it.
        model_key: Option<Option<String>>,
        image_size: Option<String>,
        generation_count: Option<u8>,
    },
    /// B1a-I: build the real image result nodes and edges for one generator
    /// batch. This never submits a task or writes a generation status.
    #[allow(dead_code, reason = "B1a-II wires the visible generate entry")]
    CreateGenerationBatch {
        source: String,
        rows: Vec<GenerationRow>,
    },
}

impl EditorCommand {
    /// Maps a finished canvas gesture to the command it commits.
    ///
    /// `SetViewport` is handled by the editor itself (merged and debounced
    /// before it enters the core revision), so a bare pan intent commits no
    /// command here.
    #[must_use]
    pub fn from_intent(intent: CanvasIntent) -> Option<Self> {
        match intent {
            CanvasIntent::MoveNode { node, x, y } => Some(Self::MoveNode { node, x, y }),
            CanvasIntent::MoveNodes { moves } => Some(Self::MoveNodes { moves }),
            CanvasIntent::ResizeNode {
                node,
                width,
                height,
            } => Some(Self::ResizeNode {
                node,
                width,
                height,
            }),
            CanvasIntent::UpdateNodeGeometry {
                node,
                x,
                y,
                width,
                height,
            } => Some(Self::UpdateNodeGeometry {
                node,
                x,
                y,
                width,
                height,
            }),
            CanvasIntent::Connect { from, to } => Some(Self::Connect { from, to }),
            CanvasIntent::SetViewport { .. } => None,
        }
    }

    /// Config reads/writes target the core root, not the open document; the
    /// worker must not reject them for a changed document generation.
    #[must_use]
    pub fn is_model_config(&self) -> bool {
        matches!(
            self,
            Self::GetModelConfig | Self::GetModelCatalog | Self::SetModelConfig { .. }
        )
    }

    /// Short label for the status bar; never includes document content.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::ListDocuments => "读取最近项目",
            Self::RecordDocumentAccess { .. } => "保存最近访问记录",
            Self::DeleteDocument { .. } => "删除项目",
            Self::PrepareDocument { .. } => "准备画布候选",
            Self::AdoptCandidate { .. } => "采用画布候选",
            Self::ReleaseCandidate { .. } => "释放画布候选",
            Self::NewDocument { .. } => "新建",
            Self::GetModelConfig => "读取模型配置",
            Self::GetModelCatalog => "读取模型目录",
            Self::SetModelConfig { .. } => "保存模型配置",
            Self::ReadImage { .. } => "读取图片",
            Self::ImportImage { .. } => "导入图片",
            Self::ImportFolderImages { .. } => "添加参考图",
            Self::ImportImageNode { .. } => "导入节点图片",
            Self::AddNode { .. } => "添加节点",
            Self::Disconnect { .. } => "断开连线",
            Self::OpenDocument { .. } => "打开",
            Self::Save { .. } => "保存",
            Self::ExportDocument { .. } => "保存文件",
            Self::Close { .. } => "关闭",
            Self::MoveNode { .. } => "移动节点",
            Self::MoveNodes { .. } => "移动节点组",
            Self::ResizeNode { .. } => "缩放节点",
            Self::UpdateNodeGeometry { .. } => "更新节点几何",
            Self::UpdateNodeText { .. } => "更新文本",
            Self::Connect { .. } => "连线",
            Self::DeleteNodes { .. } => "删除节点",
            Self::SetViewport { .. } => "平移画布",
            Self::MoveGraphHistory { redo: false } => "撤销",
            Self::MoveGraphHistory { redo: true } => "重做",
            Self::CopyNodes { .. } => "复制节点",
            Self::GroupImages { .. } => "组成参考图文件夹",
            Self::SetFolderCollapsed {
                collapsed: true, ..
            } => "折叠参考图文件夹",
            Self::SetFolderCollapsed {
                collapsed: false, ..
            } => "展开参考图文件夹",
            Self::PasteNodes { .. } => "粘贴节点",
            Self::EditFolderImage {
                action: FolderImageAction::Earlier,
                ..
            } => "前移参考图",
            Self::EditFolderImage {
                action: FolderImageAction::Later,
                ..
            } => "后移参考图",
            Self::EditFolderImage {
                action: FolderImageAction::Remove,
                ..
            } => "移出参考图",
            Self::SubmitImageTask { .. } => "提交图片任务",
            Self::CancelTask { .. } => "取消任务",
            Self::RepairTaskRegistration { .. } => "修复任务登记",
            Self::RefreshTasks => "读取任务表",
            Self::AdvanceTasks => "推进任务",
            Self::UpdateGenerationSettings { .. } => "更新生成参数",
            Self::CreateGenerationBatch { .. } => "创建生成批次",
        }
    }
}

/// Why a command could not be handed to the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendError {
    /// The core adapter is not linked yet; the UI must not pretend it worked.
    NotConnected,
    /// The core rejected the request; `code` is the contract error code.
    /// Constructed by the CoreApp adapter once it is linked.
    #[allow(dead_code)]
    Rejected { code: &'static str, message: String },
}

/// The single seam between the editor view and the application core.
pub trait EditorBackend: 'static {
    /// Submits one command and returns its request id. Implementations must not
    /// block the GPUI thread on I/O: the real adapter queues the request onto a
    /// background worker and reports results through [`Self::poll_event`].
    fn submit(&mut self, command: EditorCommand) -> Result<u64, BackendError>;

    /// Takes the next completed command result, if any. Called from the
    /// editor's timer task; never blocks.
    fn poll_event(&mut self) -> Option<BackendEvent> {
        None
    }
}

/// Honest placeholder used until the core adapter is wired.
#[derive(Debug, Default)]
pub struct UnavailableBackend;

impl EditorBackend for UnavailableBackend {
    fn submit(&mut self, _command: EditorCommand) -> Result<u64, BackendError> {
        Err(BackendError::NotConnected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::geometry::Point;

    #[test]
    fn intents_map_one_to_one() {
        assert_eq!(
            EditorCommand::from_intent(CanvasIntent::MoveNode {
                node: String::from("a"),
                x: 1.0,
                y: 2.0,
            }),
            Some(EditorCommand::MoveNode {
                node: String::from("a"),
                x: 1.0,
                y: 2.0,
            })
        );
        assert_eq!(
            EditorCommand::from_intent(CanvasIntent::ResizeNode {
                node: String::from("a"),
                width: Some(10.0),
                height: Some(20.0),
            }),
            Some(EditorCommand::ResizeNode {
                node: String::from("a"),
                width: Some(10.0),
                height: Some(20.0),
            })
        );
        assert_eq!(
            EditorCommand::from_intent(CanvasIntent::UpdateNodeGeometry {
                node: String::from("a"),
                x: Some(1.0),
                y: Some(2.0),
                width: Some(3.0),
                height: Some(4.0),
            }),
            Some(EditorCommand::UpdateNodeGeometry {
                node: String::from("a"),
                x: Some(1.0),
                y: Some(2.0),
                width: Some(3.0),
                height: Some(4.0),
            })
        );
        assert_eq!(
            EditorCommand::from_intent(CanvasIntent::Connect {
                from: String::from("a"),
                to: String::from("b"),
            }),
            Some(EditorCommand::Connect {
                from: String::from("a"),
                to: String::from("b"),
            })
        );
        assert_eq!(
            EditorCommand::from_intent(CanvasIntent::SetViewport {
                pan: Point::new(5.0, 6.0),
            }),
            None
        );
    }

    #[test]
    fn labels_never_include_content() {
        let commands = [
            EditorCommand::PrepareDocument {
                intent_id: 1,
                source: PrepareSource::New { name: None },
            },
            EditorCommand::AdoptCandidate {
                intent_id: 1,
                candidate_id: String::from("c"),
            },
            EditorCommand::ReleaseCandidate {
                intent_id: 1,
                candidate_id: String::from("c"),
            },
            EditorCommand::OpenDocument {
                document_id: String::from("id"),
            },
            EditorCommand::Save {
                x: 1.0,
                y: 2.0,
                zoom: 1.0,
            },
            EditorCommand::Close {
                discard_changes: true,
                intent_id: None,
            },
            EditorCommand::DeleteNodes { nodes: vec![] },
            EditorCommand::UpdateNodeText {
                node: String::from("id"),
                text: String::from("text"),
            },
            EditorCommand::ImportImage {
                source: PathBuf::from("/tmp/x.png"),
                at: Point::new(1.0, 2.0),
            },
            EditorCommand::ReadImage {
                file_name: String::from("x.png"),
            },
            EditorCommand::AddNode {
                node_type: String::from("note"),
                x: 1.0,
                y: 2.0,
            },
            EditorCommand::Disconnect {
                connection_id: String::from("c1"),
            },
        ];
        for command in commands {
            assert!(!command.label().is_empty());
            assert!(!command.label().contains('/'));
        }
    }

    #[test]
    fn unavailable_backend_reports_not_connected() {
        let mut backend = UnavailableBackend;
        assert_eq!(
            backend.submit(EditorCommand::Save {
                x: 1.0,
                y: 2.0,
                zoom: 1.0,
            }),
            Err(BackendError::NotConnected)
        );
    }
}
