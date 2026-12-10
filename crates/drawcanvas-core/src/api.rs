//! The single public use-case API surface for the native core.
//!
//! Contract source: `docs/migration/core-contracts.md` §6/§14 and
//! `docs/migration/stage3-review.md` §7.3.
//!
//! Publishes the stable request/outcome types and the `CoreApp` document/graph
//! use cases plus the model v8 configuration and credential boundaries. Task
//! execution remains in the following batch; no method returns a fabricated
//! success.

use crate::atomic::{AtomicWriteError, NewWriteError, WritePolicy};
use crate::document;
use crate::error::{DesktopError, DesktopResult, ErrorCode, ErrorContext, ErrorDetail};
use crate::graph;
use crate::graph_history::{GraphHistory, Snapshot as GraphSnapshot};
use crate::layout::NativeLayout;
use crate::managed::{ImportSource, ManagedDirectory, ManagedFile};
use crate::media::{self, MediaKind as ManagedMediaKind};
use crate::model_catalog::{CatalogError, ModelCatalog};
use crate::model_config;
use crate::recent_access::{self, RecentAccess};
use crate::runtime::{FileStorage, SharedClock, SharedStorage, SystemClock};
use crate::secret::{Secret, SecretRef, SecretScope, SecretStore, SecretStoreError};
use crate::synthetic_store::{SyntheticSecretStore, UnavailableSecretStore};
use crate::task_engine::{
    ExecutionSlot, PendingConfirmation, PendingFact, PendingResult, TaskEngine,
};
use crate::task_prepare::PreparedImageTask;
#[cfg(test)]
use crate::task_resources::TRANSPORT_RECEIVE_BYTES;
use crate::task_store::{
    self, ConfirmationBackoff, Publication, PublicationStatus, RecordClaim, TaskKey, TaskRecord,
    TaskTable, WarningFact,
};
#[cfg(test)]
use crate::task_transport::{
    ImageTaskTransport, TransportCompletion, TransportJob, TransportOutcome, TransportPoll,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::{Uuid, Version};

pub use crate::task_engine::MockTaskBackend;

/// JavaScript/JSON safe-integer ceiling used for revisions.
pub const MAX_SAFE_REVISION: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct DocumentRevision(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct ConfigRevision(u64);

impl DocumentRevision {
    pub fn new(value: u64) -> DesktopResult<Self> {
        if value > MAX_SAFE_REVISION {
            return Err(DesktopError::new(
                ErrorCode::StorageConflict,
                None,
                "文档修订号超出可安全传输范围",
            ));
        }
        Ok(Self(value))
    }

    pub fn value(self) -> u64 {
        self.0
    }

    pub fn checked_next(self) -> DesktopResult<Self> {
        let next = self.0.checked_add(1).ok_or_else(|| {
            DesktopError::new(ErrorCode::StorageConflict, None, "文档修订号无法继续递增")
                .with_context(ErrorContext::Revision {
                    expected: self.value(),
                    current: self.value(),
                })
        })?;
        Self::new(next).map_err(|error| {
            error.with_context(ErrorContext::Revision {
                expected: self.value(),
                current: self.value(),
            })
        })
    }
}

impl<'de> Deserialize<'de> for DocumentRevision {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u64::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

impl ConfigRevision {
    pub fn new(value: u64) -> DesktopResult<Self> {
        if value > MAX_SAFE_REVISION {
            return Err(DesktopError::new(
                ErrorCode::StorageConflict,
                None,
                "配置修订号超出可安全传输范围",
            ));
        }
        Ok(Self(value))
    }

    pub fn value(self) -> u64 {
        self.0
    }

    pub fn checked_next(self) -> DesktopResult<Self> {
        let next = self.0.checked_add(1).ok_or_else(|| {
            DesktopError::new(ErrorCode::StorageConflict, None, "配置修订号无法继续递增")
                .with_context(ErrorContext::ConfigRevision {
                    expected: self.value(),
                    current: self.value(),
                })
        })?;
        Self::new(next).map_err(|error| {
            error.with_context(ErrorContext::ConfigRevision {
                expected: self.value(),
                current: self.value(),
            })
        })
    }
}

impl<'de> Deserialize<'de> for ConfigRevision {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u64::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

/// Tri-state patch field: omitted means unchanged, explicit `null` means clear,
/// and a value means set. This prevents `Option<T>` from conflating omission
/// with clearing.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Patch<T> {
    #[default]
    Unchanged,
    Clear,
    Set(T),
}

impl<T> Patch<T> {
    pub fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Patch<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Option::<T>::deserialize(deserializer)? {
            Some(value) => Self::Set(value),
            None => Self::Clear,
        })
    }
}

impl<T: Serialize> Serialize for Patch<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unchanged | Self::Clear => serializer.serialize_none(),
            Self::Set(value) => serializer.serialize_some(value),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSession {
    pub document_id: String,
    pub revision: DocumentRevision,
    pub last_confirmed_revision: Option<DocumentRevision>,
    pub last_replaced_revision: Option<DocumentRevision>,
    pub needs_save: bool,
    pub save_warning: bool,
    #[serde(default)]
    pub undo_depth: u8,
    #[serde(default)]
    pub redo_depth: u8,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    Mock,
    Real,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Durability {
    Synced,
    #[serde(rename = "bestEffort")]
    BestEffort,
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CanvasNodeType {
    Prompt,
    Storyboard,
    ShotList,
    Generator,
    Compositor,
    Image,
    LayerSplit,
    ReferenceFolder,
    Note,
    Chat,
    Video,
    VideoReference,
    Audio,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CanvasGenerationStatus {
    Queued,
    Generating,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CanvasWorkflowStatus {
    Idle,
    Running,
    Succeeded,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ImageLayerKind {
    Icon,
    Avatar,
    Illustration,
    Photo,
    ProductImage,
    ComplexDecoration,
    ComplexChart,
    Logo,
    Other,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ModelKind {
    Image,
    Video,
    Chat,
    Audio,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum VideoResolution {
    #[serde(rename = "480P")]
    P480,
    #[serde(rename = "720P")]
    P720,
    #[serde(rename = "768P")]
    P768,
    #[serde(rename = "1080P")]
    P1080,
    #[serde(rename = "2K")]
    K2,
    #[serde(rename = "4K")]
    K4,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum VideoRatio {
    #[serde(rename = "16:9")]
    R16x9,
    #[serde(rename = "9:16")]
    R9x16,
    #[serde(rename = "1:1")]
    R1x1,
    #[serde(rename = "adaptive")]
    Adaptive,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImageLayerBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImageLayerSlice {
    pub id: String,
    pub name: String,
    pub kind: ImageLayerKind,
    pub bounds: ImageLayerBounds,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CanvasChatMessage {
    pub id: String,
    pub role: ChatRole,
    pub content: String,
    pub created_at: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StoryboardShot {
    pub id: String,
    pub index: u32,
    pub title: String,
    pub prompt: String,
    pub duration_seconds: f64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CanvasNode {
    #[serde(rename = "type")]
    pub node_type: CanvasNodeType,
    #[serde(default)]
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    pub x: f64,
    pub y: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_size: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_count: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_status: Option<CanvasGenerationStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_batch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_batch_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_file_names: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_layer_source_file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_layer_source_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_layer_source_height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_layers: Option<Vec<ImageLayerSlice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_layer_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collapsed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_status: Option<CanvasWorkflowStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_messages: Option<Vec<CanvasChatMessage>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storyboard_shot_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storyboard_shots: Option<Vec<StoryboardShot>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_analysis_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_prompt_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_duration: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_resolution: Option<VideoResolution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_ratio: Option<VideoRatio>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_voice_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_pitch: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_emotion: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CanvasConnection {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CanvasViewport {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CanvasDocument {
    pub version: u8,
    pub id: String,
    pub name: String,
    pub nodes: Vec<CanvasNode>,
    pub connections: Vec<CanvasConnection>,
    pub viewport: CanvasViewport,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodePatch {
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub subtitle: Patch<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub color: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub model_key: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub image_size: Patch<String>,
    pub generation_count: Option<u8>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub generation_status: Patch<CanvasGenerationStatus>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub image_file_name: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub image_file_names: Patch<Vec<String>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub image_layer_source_file_name: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub image_layers: Patch<Vec<ImageLayerSlice>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub collapsed: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub workflow_status: Patch<CanvasWorkflowStatus>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub chat_messages: Patch<Vec<CanvasChatMessage>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub storyboard_shot_count: Patch<u32>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub storyboard_shots: Patch<Vec<StoryboardShot>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub video_file_name: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub video_analysis_prompt: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub video_prompt_id: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub video_duration: Patch<u32>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub video_resolution: Patch<VideoResolution>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub video_ratio: Patch<VideoRatio>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub audio_file_name: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub audio_voice_id: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub audio_speed: Patch<f64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub audio_pitch: Patch<i32>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub audio_emotion: Patch<String>,
}

/// One node target for the atomic `move_nodes` operation (§9.22). camelCase,
/// `deny_unknown_fields`; coordinates must be finite at apply time.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeMove {
    pub node_id: String,
    pub x: f64,
    pub y: f64,
}

/// Metadata for an already imported, managed local image. No path or bytes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportedImage {
    pub file_name: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum GraphOperation {
    AddNode {
        node: CanvasNode,
    },
    /// One atomic paste, with fresh identities and only internal connections.
    PasteNodes {
        selection: GraphSelection,
        x: f64,
        y: f64,
    },
    GroupImages {
        node_ids: Vec<String>,
    },
    /// Main's picker placement: fill the target with the first image, then
    /// append the others below it in one graph/history operation.
    ImportImagesIntoNode {
        node_id: String,
        images: Vec<ImportedImage>,
    },
    UpdateNode {
        node_id: String,
        patch: NodePatch,
    },
    MoveNode {
        node_id: String,
        x: f64,
        y: f64,
    },
    /// Atomic multi-node move (additive, §9.22): one validation pass, at most
    /// one revision bump, and no side effect if any item fails.
    MoveNodes {
        moves: Vec<NodeMove>,
    },
    ResizeNode {
        node_id: String,
        width: Option<f64>,
        height: Option<f64>,
    },
    DeleteNodes {
        node_ids: Vec<String>,
    },
    Connect {
        from: String,
        to: String,
    },
    Disconnect {
        connection_id: String,
    },
    SetViewport {
        viewport: CanvasViewport,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SaveOutcome {
    Saved {
        revision: DocumentRevision,
        durability: Durability,
        session: DocumentSession,
    },
    SavedWithUnknownDurability {
        revision: DocumentRevision,
        error: DesktopError,
        session: DocumentSession,
    },
    SavedStale {
        saved_revision: DocumentRevision,
        current_revision: DocumentRevision,
        durability: Durability,
        warning: Option<DesktopError>,
        session: DocumentSession,
    },
    Failed {
        attempted_revision: DocumentRevision,
        error: DesktopError,
        target_replaced: bool,
        last_replaced_revision: Option<DocumentRevision>,
        session: DocumentSession,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TaskState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskSnapshot {
    pub task_id: String,
    pub document_id: String,
    pub node_id: String,
    pub batch_index: u32,
    pub attempt: u64,
    pub input_revision: String,
    pub state: TaskState,
    pub provider_id: String,
    pub adapter_id: String,
    pub model_key: String,
    pub remote_model_id: String,
    pub execution_mode: RunMode,
    pub route_candidate_index: u32,
    pub execution_started: bool,
    pub durability_warning: bool,
    pub repair_required: bool,
    pub error_code: Option<String>,
    pub error_detail: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportMediaOutcome {
    pub file_name: String,
    pub kind: MediaKind,
    pub byte_length: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadImageMediaRequest {
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadImageMediaOutcome {
    pub file_name: String,
    pub format: String,
    pub byte_length: u64,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConnectionReason {
    #[serde(rename = "SELF")]
    SelfLoop,
    NodeMissing,
    TypeNotAllowed,
    ImageNotReady,
    LayerSplitHasSource,
    DuplicateEdge,
    Cycle,
    NodeLimit,
    ConnectionLimit,
    NodeIdDuplicate,
    UnknownNodeType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidateConnectionOutcome {
    pub ok: bool,
    pub reason: Option<ConnectionReason>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ImportDiagnosticCode {
    InterruptedTaskMarkedFailed,
    StoryboardSplit,
    MediaMissing,
    MediaReused,
    MediaRenamed,
    DocumentIdReassigned,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportDiagnostic {
    pub code: ImportDiagnosticCode,
    pub node_id: Option<String>,
    pub field: Option<String>,
    pub source_file_name: Option<String>,
    pub file_name: Option<String>,
    pub source_document_id: Option<String>,
    pub new_document_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedMedia {
    pub source_file_name: String,
    pub file_name: String,
    pub kind: MediaKind,
    pub byte_length: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateDocumentRequest {
    pub name: Option<String>,
    pub document_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateDocumentOutcome {
    pub document_id: String,
    pub revision: DocumentRevision,
    pub document: CanvasDocument,
    pub session: DocumentSession,
    pub diagnostics: Vec<ImportDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenDocumentRequest {
    pub document_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListDocumentsRequest {
    pub limit: u16,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentDocument {
    pub document_id: String,
    pub file_sha256: String,
    pub name: String,
    pub updated_at: String,
    pub updated_at_millis: Option<i64>,
    pub node_count: usize,
    pub colors: Vec<String>,
    pub location: RecentProjectLocation,
    pub external_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RecentProjectLocation {
    Autosave,
    File,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListDocumentsOutcome {
    pub documents: Vec<RecentDocument>,
    /// Number of valid documents read, before the requested result limit.
    pub readable_count: usize,
    pub unreadable_count: usize,
    /// False means scan/read limits or unavailable source metadata leave a subset.
    pub complete: bool,
    /// Cards remain usable when the independent access index cannot be read.
    pub access_warning: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DocumentAccessReason {
    Opened,
    Saved,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordDocumentAccessRequest {
    pub document_id: String,
    pub reason: DocumentAccessReason,
    #[serde(default)]
    pub external_source: Option<ExternalProjectSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalProjectSource {
    pub path: String,
    pub source_document_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenRecentDocumentRequest {
    pub document_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRecentDocumentOutcome {
    pub opened: OpenDocumentOutcome,
    pub external_source: Option<ExternalProjectSource>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordDocumentAccessOutcome {
    pub document_id: String,
    pub durability: Durability,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteDocumentRequest {
    pub document_id: String,
    pub expected_file_sha256: String,
    #[serde(default)]
    pub expected_external_sha256: Option<String>,
    /// Required only when deleting a still-open, clean session.
    pub expected_revision: Option<DocumentRevision>,
    /// Retry durability after an unlink; never remove a reappeared file.
    pub confirm_absence: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteDocumentOutcome {
    pub document_id: String,
    pub session_closed: bool,
    pub durability: Durability,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenDocumentOutcome {
    pub document_id: String,
    pub revision: DocumentRevision,
    pub document: CanvasDocument,
    pub session: DocumentSession,
    pub diagnostics: Vec<ImportDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportDocumentRequest {
    pub source_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportDocumentOutcome {
    pub document_id: String,
    pub source_document_id: String,
    pub revision: DocumentRevision,
    pub document: CanvasDocument,
    pub session: DocumentSession,
    pub diagnostics: Vec<ImportDiagnostic>,
    pub imported_media: Vec<ImportedMedia>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenProjectFileOutcome {
    pub opened: OpenDocumentOutcome,
    pub external_source: ExternalProjectSource,
    /// The caller may reuse only its own current session. This result never
    /// grants ownership to close a session that was already open.
    pub already_open: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportMediaRequest {
    pub source_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyGraphOperationRequest {
    pub document_id: String,
    pub expected_revision: DocumentRevision,
    pub operation: GraphOperation,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyGraphOperationOutcome {
    pub revision: DocumentRevision,
    pub affected_node_ids: Vec<String>,
    pub document: CanvasDocument,
    pub session: DocumentSession,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveGraphHistoryRequest {
    pub document_id: String,
    pub expected_revision: DocumentRevision,
    pub redo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CopyGraphSelectionRequest {
    pub document_id: String,
    pub expected_revision: DocumentRevision,
    pub node_ids: Vec<String>,
}

/// A detached, bounded clipboard snapshot, never a second writable document.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GraphSelection {
    pub marker: String,
    pub nodes: Vec<CanvasNode>,
    pub connections: Vec<CanvasConnection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValidateConnectionRequest {
    pub document_id: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveDocumentRequest {
    pub document_id: String,
    pub expected_revision: DocumentRevision,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportDocumentRequest {
    pub document_id: String,
    pub expected_revision: DocumentRevision,
    pub target_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportDocumentOutcome {
    pub revision: DocumentRevision,
    pub durability: Durability,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetDocumentStateRequest {
    pub document_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetDocumentStateOutcome {
    pub session: DocumentSession,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetDocumentSnapshotRequest {
    pub document_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetDocumentSnapshotOutcome {
    pub document: CanvasDocument,
    pub session: DocumentSession,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloseDocumentRequest {
    pub document_id: String,
    pub expected_revision: DocumentRevision,
    pub discard_changes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseDocumentOutcome {
    pub document_id: String,
    pub closed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitImageTaskRequest {
    pub document_id: String,
    pub node_id: String,
    pub batch_index: u32,
    pub prompt: String,
    pub model_key: Option<String>,
    pub size: String,
    pub reference_image_file_names: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitImageTaskOutcome {
    pub task_id: String,
    pub attempt: u64,
    pub input_revision: String,
    pub state: TaskState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelTaskRequest {
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelTaskOutcome {
    pub task_id: String,
    pub state: TaskState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetTaskRequest {
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetTaskOutcome {
    pub task: TaskSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListNodeTasksRequest {
    pub document_id: String,
    pub node_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListDocumentTasksRequest {
    pub document_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskListOutcome {
    pub tasks: Vec<TaskSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepairTaskRegistrationRequest {
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairTaskRegistrationOutcome {
    pub task_id: String,
    pub state: TaskState,
    pub execution_started: bool,
    pub durability_warning: bool,
    pub repaired: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CredentialState {
    Missing,
    Configured,
    DecryptFailed,
    Unavailable,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogStatus {
    pub valid: bool,
    pub catalog_version: Option<String>,
    pub source_commit: Option<String>,
    pub source_sha256: Option<String>,
    pub error: Option<DesktopError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelRoutes {
    pub image: Vec<String>,
    pub video: Vec<String>,
    pub chat: Vec<String>,
    pub audio: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    pub provider_id: String,
    pub adapter_id: String,
    pub display_name: String,
    pub base_url: String,
    pub enabled: bool,
    pub has_api_key: bool,
    pub credential_state: CredentialState,
    pub cleanup_pending: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelView {
    pub model_key: String,
    pub provider_id: String,
    pub remote_model_id: String,
    pub kind: ModelKind,
    pub display_name: String,
    pub source: String,
    pub enabled: bool,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetModelConfigRequest {}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelConfigSnapshot {
    pub config_revision: ConfigRevision,
    pub catalog: CatalogStatus,
    pub run_mode: RunMode,
    pub providers: Vec<ProviderView>,
    pub models: Vec<ModelView>,
    pub routes: ModelRoutes,
    pub mock_ready: bool,
    pub real_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderConfigInput {
    pub provider_id: String,
    pub adapter_id: String,
    pub display_name: String,
    pub base_url: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelConfigInput {
    pub model_key: String,
    pub provider_id: String,
    pub remote_model_id: String,
    pub kind: ModelKind,
    pub display_name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetModelConfigRequest {
    pub expected_config_revision: ConfigRevision,
    pub providers: Vec<ProviderConfigInput>,
    pub models: Vec<ModelConfigInput>,
    pub routes: ModelRoutes,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModelConfigOutcome {
    pub config_revision: ConfigRevision,
    pub changed: bool,
    pub durability: Durability,
    pub providers: Vec<ProviderView>,
    pub models: Vec<ModelView>,
    pub routes: ModelRoutes,
}

pub struct SetProviderCredentialRequest {
    pub expected_config_revision: ConfigRevision,
    pub provider_id: String,
    pub secret: Secret,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetProviderCredentialOutcome {
    pub provider_id: String,
    pub has_api_key: bool,
    pub credential_state: CredentialState,
    pub durability: Durability,
    pub cleanup_pending: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClearProviderCredentialRequest {
    pub expected_config_revision: ConfigRevision,
    pub provider_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearProviderCredentialOutcome {
    pub provider_id: String,
    pub has_api_key: bool,
    pub credential_state: CredentialState,
    pub durability: Durability,
    pub cleanup_pending: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetProviderStatusRequest {}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub provider_id: String,
    pub enabled: bool,
    pub has_api_key: bool,
    pub credential_state: CredentialState,
    pub cleanup_pending: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetProviderStatusOutcome {
    pub providers: Vec<ProviderStatus>,
}

/// Read-only D10 catalog projection (M2, `stage3-review.md` §9.19). It is
/// static template data, not user configuration; `U13`/`U14` keep their shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetModelCatalogRequest {}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogAdapterView {
    pub adapter_id: String,
    /// Core-owned fixed address (this batch: `openai` only); `null` means the
    /// user must supply a valid address.
    pub fixed_base_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogImageSizeOptionView {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogImageSizingView {
    pub options: Vec<CatalogImageSizeOptionView>,
    pub default_size: String,
    /// Only this list is the support proof; options/default are suggestions.
    pub supported_sizes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModelTemplateView {
    pub adapter_id: String,
    pub remote_model_id: String,
    pub kind: ModelKind,
    pub display_name: String,
    pub description: String,
    pub badge: Option<String>,
    pub image_sizing: Option<CatalogImageSizingView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalogSnapshot {
    pub catalog: CatalogStatus,
    /// Verified global image-generation size table from the same D10 catalog,
    /// in its original order. This is a document-level legality list, not a
    /// statement that any particular model accepts every entry. Invalid
    /// catalogs leave it empty and never fall back to a template union.
    pub image_generation_sizes: Vec<String>,
    pub adapters: Vec<CatalogAdapterView>,
    pub models: Vec<CatalogModelTemplateView>,
}

#[derive(Debug, Clone)]
pub struct CoreAppConfig {
    pub run_mode: RunMode,
    pub layout: NativeLayout,
}

#[derive(Clone)]
pub struct CoreApp {
    inner: Arc<CoreAppInner>,
}

/// Thread-safety is attached at the holding site instead of the public
/// `SecretStore` trait, so the stage-2 boundary stays unchanged.
type SharedSecretStore = Arc<dyn SecretStore + Send + Sync>;

struct CoreAppInner {
    run_mode: RunMode,
    catalog: Result<Arc<ModelCatalog>, CatalogError>,
    sessions: Mutex<BTreeMap<String, Arc<Mutex<DocumentState>>>>,
    clock: SharedClock,
    storage: SharedStorage,
    /// Single serial boundary shared by model-config and credential writes
    /// (U13–U17). Scope is deliberately limited to this process: it prevents
    /// two `CoreApp` callers on this handle from interleaving
    /// read-modify-CAS-publish. It does not coordinate two independent
    /// processes that both read the old revision; `write_new` only protects the
    /// first creation, and stage 3 keeps the single-writer model.
    config_gate: Mutex<()>,
    export_gate: Mutex<()>,
    /// Independent bounded metadata; never part of a document save checkpoint.
    recent_gate: Mutex<()>,
    credentials: SharedSecretStore,
    /// Opaque native-root identity for credential-store namespaces (never a path).
    root_id: String,
    /// True only when a mock task adapter has actually been injected. Stage-3
    /// M1 has no mock adapter, so production reports `mockReady=false` instead
    /// of fabricating readiness from `runMode=mock`.
    mock_adapter_injected: bool,
    /// Task-table/engine boundary (`T`). Held only for short task-table
    /// transitions; document locks are acquired after it, never before.
    tasks: Mutex<TaskEngine>,
    /// Process-local node incarnation counters. Deletion/recreation changes the
    /// token without adding a public DTO field or forbidding legal graph edits.
    node_lifecycles: Mutex<BTreeMap<(String, String), u64>>,
    /// Distinguishes a closed-and-reopened document session from the previous
    /// one that used the same public documentId.
    next_session_epoch: AtomicU64,
}

struct DocumentState {
    document: CanvasDocument,
    revision: DocumentRevision,
    last_confirmed_revision: Option<DocumentRevision>,
    last_replaced_revision: Option<DocumentRevision>,
    needs_save: bool,
    save_warning: bool,
    session_epoch: u64,
    saving: bool,
    has_file: bool,
    history: GraphHistory,
}

impl DocumentState {
    fn session(&self) -> DocumentSession {
        DocumentSession {
            document_id: self.document.id.clone(),
            revision: self.revision,
            last_confirmed_revision: self.last_confirmed_revision,
            last_replaced_revision: self.last_replaced_revision,
            needs_save: self.needs_save,
            save_warning: self.save_warning,
            undo_depth: self.history.depths().0,
            redo_depth: self.history.depths().1,
        }
    }
}

impl CoreApp {
    /// Construct the application handle. The isolated layout is mandatory; a
    /// bad catalog disables generation but does not prevent opening/editing.
    /// No task adapter is injected by `new`; `mockReady` stays false.
    pub fn new(config: CoreAppConfig) -> DesktopResult<Self> {
        Self::open_with_mock(config, None)
    }

    /// M3-T2 composition-root entry: a success-only mock task backend.
    /// `RunMode::Real` is rejected before the managed directory is created.
    pub fn new_with_mock_tasks(
        config: CoreAppConfig,
        mock: MockTaskBackend,
    ) -> DesktopResult<Self> {
        if config.run_mode != RunMode::Mock {
            return Err(invalid_input("mock 任务后端只允许 mock 模式"));
        }
        Self::open_with_mock(config, Some(mock))
    }

    fn open_with_mock(config: CoreAppConfig, mock: Option<MockTaskBackend>) -> DesktopResult<Self> {
        // Known legacy-root overlap is rejected before any mkdir/manifest write.
        config.layout.reject_known_legacy_overlap()?;
        // One safe initialization: open/create the managed root and keep its
        // anchors. There is no "ensure then reopen" step.
        let storage = FileStorage::open(&config.layout).map_err(|error| {
            DesktopError::new(
                ErrorCode::IoError,
                None,
                format!("初始化数据目录失败: {error}"),
            )
        })?;
        let credentials: SharedSecretStore = match config.run_mode {
            RunMode::Mock => Arc::new(SyntheticSecretStore::new()),
            // Stage 3 has no real OS store: fail closed, never keep plaintext.
            RunMode::Real => Arc::new(UnavailableSecretStore),
        };
        let root_id = model_config::root_id(config.layout.root());
        let mock_adapter_injected = mock.is_some();
        Ok(Self {
            inner: Arc::new(CoreAppInner {
                run_mode: config.run_mode,
                catalog: ModelCatalog::from_embedded().map(Arc::new),
                sessions: Mutex::new(BTreeMap::new()),
                clock: Arc::new(SystemClock),
                storage: Arc::new(storage),
                config_gate: Mutex::new(()),
                export_gate: Mutex::new(()),
                recent_gate: Mutex::new(()),
                credentials,
                root_id,
                mock_adapter_injected,
                tasks: Mutex::new(TaskEngine::new(mock)),
                node_lifecycles: Mutex::new(BTreeMap::new()),
                next_session_epoch: AtomicU64::new(1),
            }),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_io(
        config: CoreAppConfig,
        clock: SharedClock,
        storage: SharedStorage,
    ) -> DesktopResult<Self> {
        Self::with_io_parts(
            config,
            clock,
            storage,
            Arc::new(SyntheticSecretStore::new()),
            false,
        )
    }

    /// Test constructor for the model-config batch: injects the credential
    /// store and whether a mock adapter is really present, without expanding
    /// `CoreAppConfig` or any public DTO.
    #[cfg(test)]
    pub(crate) fn with_io_and_credentials(
        config: CoreAppConfig,
        clock: SharedClock,
        storage: SharedStorage,
        credentials: SharedSecretStore,
        mock_adapter_injected: bool,
    ) -> DesktopResult<Self> {
        Self::with_io_parts(config, clock, storage, credentials, mock_adapter_injected)
    }

    #[cfg(test)]
    fn with_io_parts(
        config: CoreAppConfig,
        clock: SharedClock,
        storage: SharedStorage,
        credentials: SharedSecretStore,
        mock_adapter_injected: bool,
    ) -> DesktopResult<Self> {
        Self::with_io_and_catalog(
            config,
            clock,
            storage,
            credentials,
            ModelCatalog::from_embedded().map(Arc::new),
            mock_adapter_injected,
        )
    }

    /// Test-only constructor that can inject a failed catalog state. The
    /// production path always verifies the embedded D10 bytes first.
    #[cfg(test)]
    pub(crate) fn with_io_and_catalog(
        config: CoreAppConfig,
        clock: SharedClock,
        storage: SharedStorage,
        credentials: SharedSecretStore,
        catalog: Result<Arc<ModelCatalog>, CatalogError>,
        mock_adapter_injected: bool,
    ) -> DesktopResult<Self> {
        // Tests construct the target storage from the same layout first; the
        // provided capability already owns the initialized root.
        let root_id = model_config::root_id(config.layout.root());
        Ok(Self {
            inner: Arc::new(CoreAppInner {
                run_mode: config.run_mode,
                catalog,
                sessions: Mutex::new(BTreeMap::new()),
                clock,
                storage,
                config_gate: Mutex::new(()),
                export_gate: Mutex::new(()),
                recent_gate: Mutex::new(()),
                credentials,
                root_id,
                mock_adapter_injected,
                tasks: Mutex::new(TaskEngine::new(if mock_adapter_injected {
                    Some(MockTaskBackend::success_after(std::time::Duration::ZERO))
                } else {
                    None
                })),
                node_lifecycles: Mutex::new(BTreeMap::new()),
                next_session_epoch: AtomicU64::new(1),
            }),
        })
    }

    /// Test-only constructor for H1/H2: a private transport substitutes for the
    /// success-only mock backend without changing public config or DTOs.
    #[cfg(test)]
    pub(crate) fn with_io_and_transport(
        config: CoreAppConfig,
        clock: SharedClock,
        storage: SharedStorage,
        transport: Arc<dyn ImageTaskTransport>,
    ) -> DesktopResult<Self> {
        if config.run_mode != RunMode::Mock {
            return Err(invalid_input("测试 transport 只允许 mock 模式"));
        }
        let root_id = model_config::root_id(config.layout.root());
        let mut engine = TaskEngine::new(None);
        engine.transport = Some(transport);
        Ok(Self {
            inner: Arc::new(CoreAppInner {
                run_mode: config.run_mode,
                catalog: ModelCatalog::from_embedded().map(Arc::new),
                sessions: Mutex::new(BTreeMap::new()),
                clock,
                storage,
                config_gate: Mutex::new(()),
                export_gate: Mutex::new(()),
                recent_gate: Mutex::new(()),
                credentials: Arc::new(SyntheticSecretStore::new()),
                root_id,
                mock_adapter_injected: true,
                tasks: Mutex::new(engine),
                node_lifecycles: Mutex::new(BTreeMap::new()),
                next_session_epoch: AtomicU64::new(1),
            }),
        })
    }

    /// Test-only constructor with an explicit mock backend scenario and clock.
    #[cfg(test)]
    pub(crate) fn with_io_and_mock(
        config: CoreAppConfig,
        clock: SharedClock,
        storage: SharedStorage,
        credentials: SharedSecretStore,
        mock: MockTaskBackend,
    ) -> DesktopResult<Self> {
        let root_id = model_config::root_id(config.layout.root());
        Ok(Self {
            inner: Arc::new(CoreAppInner {
                run_mode: config.run_mode,
                catalog: ModelCatalog::from_embedded().map(Arc::new),
                sessions: Mutex::new(BTreeMap::new()),
                clock,
                storage,
                config_gate: Mutex::new(()),
                export_gate: Mutex::new(()),
                recent_gate: Mutex::new(()),
                credentials,
                root_id,
                mock_adapter_injected: true,
                tasks: Mutex::new(TaskEngine::new(Some(mock))),
                node_lifecycles: Mutex::new(BTreeMap::new()),
                next_session_epoch: AtomicU64::new(1),
            }),
        })
    }

    pub fn run_mode(&self) -> RunMode {
        self.inner.run_mode
    }

    fn catalog(&self) -> Option<&ModelCatalog> {
        self.inner.catalog.as_ref().ok().map(Arc::as_ref)
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<Mutex<DocumentState>>>> {
        self.inner
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn get_session(&self, document_id: &str) -> DesktopResult<Arc<Mutex<DocumentState>>> {
        self.sessions()
            .get(document_id)
            .cloned()
            .ok_or_else(|| not_found("画布会话不存在"))
    }

    fn tasks(&self) -> MutexGuard<'_, TaskEngine> {
        self.inner
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn node_lifecycle_token(&self, document_id: &str, node_id: &str) -> u64 {
        self.inner
            .node_lifecycles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&(document_id.to_string(), node_id.to_string()))
            .copied()
            .unwrap_or(0)
    }

    fn next_session_epoch(&self) -> u64 {
        self.inner
            .next_session_epoch
            .fetch_add(1, Ordering::Relaxed)
    }

    fn document_session_epoch(&self, document_id: &str) -> DesktopResult<u64> {
        let session = self.get_session(document_id)?;
        let state = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(state.session_epoch)
    }

    fn bump_node_lifecycles(
        &self,
        document_id: &str,
        before: &BTreeSet<String>,
        after: &BTreeSet<String>,
    ) {
        let mut lifecycles = self
            .inner
            .node_lifecycles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for node_id in before.difference(after) {
            let entry = lifecycles
                .entry((document_id.to_string(), node_id.clone()))
                .or_insert(0);
            *entry = entry.saturating_add(1);
        }
        for node_id in after.difference(before) {
            let entry = lifecycles
                .entry((document_id.to_string(), node_id.clone()))
                .or_insert(0);
            *entry = entry.saturating_add(1);
        }
    }

    fn monotonic_ms(&self) -> u64 {
        self.inner.clock.monotonic_ms()
    }

    fn document_file(&self, document_id: &str) -> DesktopResult<ManagedFile> {
        ManagedFile::new(
            ManagedDirectory::Projects,
            &format!("{document_id}.drawcanvas"),
        )
        .map_err(|_| invalid_input("画布 id 无效"))
    }

    fn media_file(&self, file_name: &str) -> Option<ManagedFile> {
        let kind = media::validate_media_file_name(file_name).ok()?;
        let directory = match kind {
            ManagedMediaKind::Image => ManagedDirectory::Images,
            ManagedMediaKind::Video => ManagedDirectory::Videos,
            ManagedMediaKind::Audio => ManagedDirectory::Audios,
        };
        ManagedFile::new(directory, file_name).ok()
    }

    fn media_exists(&self, file_name: &str) -> bool {
        self.media_file(file_name)
            .is_some_and(|file| self.inner.storage.exists(&file))
    }

    pub fn catalog_status(&self) -> CatalogStatus {
        match &self.inner.catalog {
            Ok(catalog) => CatalogStatus {
                valid: true,
                catalog_version: Some(catalog.catalog_version().to_string()),
                source_commit: Some(catalog.source_commit().to_string()),
                source_sha256: Some(catalog.source_sha256().to_string()),
                error: None,
            },
            Err(error) => CatalogStatus {
                valid: false,
                catalog_version: None,
                source_commit: None,
                source_sha256: None,
                error: Some(error.to_desktop_error()),
            },
        }
    }

    pub fn catalog_model_count(&self) -> Option<usize> {
        self.inner
            .catalog
            .as_ref()
            .ok()
            .map(|catalog| catalog.model_count())
    }

    /// U13: non-sensitive model configuration snapshot. Never returns
    /// `secretRef`, `encryptedApiKey` or a secret value.
    pub fn get_model_config(
        &self,
        _request: GetModelConfigRequest,
    ) -> DesktopResult<ModelConfigSnapshot> {
        let loaded = model_config::load(self.inner.storage.as_ref())?;
        self.model_config_snapshot(&loaded)
    }

    fn model_config_snapshot(
        &self,
        loaded: &model_config::LoadedModelConfig,
    ) -> DesktopResult<ModelConfigSnapshot> {
        let catalog = self.catalog_status();
        let providers =
            self.provider_views(&loaded.value, &loaded.secret_refs, &loaded.pending_cleanup);
        let models = self.model_views(&loaded.value);
        let routes = model_config::routes(&loaded.value);
        let provider_enabled: BTreeMap<String, bool> =
            model_config::provider_records(&loaded.value)
                .into_iter()
                .map(|provider| (provider.id, provider.enabled))
                .collect();
        let mock_ready = self.inner.run_mode == RunMode::Mock
            && self.inner.mock_adapter_injected
            && catalog.valid
            && routes_have_ready_candidate(&models, &routes, &provider_enabled);
        Ok(ModelConfigSnapshot {
            config_revision: ConfigRevision::new(loaded.revision)?,
            catalog,
            run_mode: self.inner.run_mode,
            providers,
            models,
            routes,
            mock_ready,
            real_ready: false,
        })
    }

    /// U14: non-sensitive full editable projection; the only command that
    /// writes routes. Upserts by `providerId`/`modelKey`, preserves omitted
    /// entries and non-editable fields, and commits under the shared in-process
    /// config-write serial boundary (cross-process writers are not coordinated
    /// in stage 3).
    pub fn set_model_config(
        &self,
        request: SetModelConfigRequest,
    ) -> DesktopResult<SetModelConfigOutcome> {
        let _gate = self.lock_config_gate();
        let loaded = model_config::load(self.inner.storage.as_ref())?;
        let current = ConfigRevision::new(loaded.revision)?;
        if request.expected_config_revision != current {
            return Err(config_revision_conflict(
                request.expected_config_revision,
                current,
            ));
        }
        let catalog = self.require_catalog()?;
        let mut merged = model_config::apply_editable_request(&loaded, &request, catalog)?;
        if merged == loaded.value {
            // No write: confirm the existing file first so `Synced` is not
            // claimed from a mere existence check.
            let durability = self.confirm_existing_model_config(&loaded);
            return Ok(SetModelConfigOutcome {
                config_revision: current,
                changed: false,
                durability,
                providers: self.provider_views(
                    &loaded.value,
                    &loaded.secret_refs,
                    &loaded.pending_cleanup,
                ),
                models: self.model_views(&loaded.value),
                routes: model_config::routes(&loaded.value),
            });
        }
        let next = next_config_revision(current, request.expected_config_revision)?;
        model_config::write_native(
            &mut merged,
            next.value(),
            &loaded.secret_refs,
            &loaded.pending_cleanup,
        )?;
        let bytes = model_config::serialize(&merged)?;
        let file = model_config::model_config_file()?;
        match self.write_config_file(&file, &bytes, !loaded.existed)? {
            ConfigWrite::Synced => Ok(SetModelConfigOutcome {
                config_revision: next,
                changed: true,
                durability: Durability::Synced,
                providers: self.provider_views(
                    &merged,
                    &loaded.secret_refs,
                    &loaded.pending_cleanup,
                ),
                models: self.model_views(&merged),
                routes: model_config::routes(&merged),
            }),
            ConfigWrite::Unknown => {
                // Published but not durability-confirmed: never replay. Re-read
                // to report the revision that is actually visible; a mismatch
                // means another writer won and must surface as a conflict.
                let actual = model_config::load(self.inner.storage.as_ref())?;
                if actual.value != merged {
                    return Err(config_revision_conflict(
                        request.expected_config_revision,
                        ConfigRevision::new(actual.revision)?,
                    ));
                }
                Ok(SetModelConfigOutcome {
                    config_revision: ConfigRevision::new(actual.revision)?,
                    changed: true,
                    durability: Durability::Unknown,
                    providers: self.provider_views(
                        &actual.value,
                        &actual.secret_refs,
                        &actual.pending_cleanup,
                    ),
                    models: self.model_views(&actual.value),
                    routes: model_config::routes(&actual.value),
                })
            }
        }
    }

    /// U15: publish a new credential generation, then point the configuration
    /// at it. The old reference is recorded in `pendingSecretCleanup` in the
    /// same durable commit and only deleted after that commit is confirmed.
    pub fn set_provider_credential(
        &self,
        request: SetProviderCredentialRequest,
    ) -> DesktopResult<SetProviderCredentialOutcome> {
        let _gate = self.lock_config_gate();
        let loaded = model_config::load(self.inner.storage.as_ref())?;
        let current = ConfigRevision::new(loaded.revision)?;
        if request.expected_config_revision != current {
            return Err(config_revision_conflict(
                request.expected_config_revision,
                current,
            ));
        }
        if request.secret.is_empty() {
            return Err(invalid_input("API Key 不能为空"));
        }
        let provider_id = request.provider_id.clone();
        let known = model_config::provider_records(&loaded.value)
            .iter()
            .any(|provider| provider.id == provider_id);
        if !known {
            return Err(invalid_input("服务商不存在"));
        }
        let scope = SecretScope::new(crate::APP_IDENTITY, &self.inner.root_id, &provider_id)?;
        let new_reference = self
            .inner
            .credentials
            .put(&scope, &request.secret)
            .map_err(credential_store_error)?;
        let next = match next_config_revision(current, request.expected_config_revision) {
            Ok(next) => next,
            Err(error) => {
                let _ = self.inner.credentials.delete(&new_reference);
                return Err(error);
            }
        };
        let mut references = loaded.secret_refs.clone();
        let mut pending = loaded.pending_cleanup.clone();
        if let Some(previous) = references.insert(provider_id.clone(), new_reference.clone()) {
            push_pending(&mut pending, previous);
        }
        let mut document = loaded.value.clone();
        let (bytes, file) =
            match prepare_config_bytes(&mut document, next.value(), &references, &pending) {
                Ok(prepared) => prepared,
                Err(error) => {
                    let _ = self.inner.credentials.delete(&new_reference);
                    return Err(error);
                }
            };
        let write = match self.write_config_file(&file, &bytes, !loaded.existed) {
            Ok(write) => write,
            Err(error) => {
                // BeforeReplace / conflict: only this operation's new item may
                // be removed; the old reference and configuration stay as-is.
                let _ = self.inner.credentials.delete(&new_reference);
                return Err(error);
            }
        };
        match write {
            ConfigWrite::Synced => {
                let (remaining, bookkeeping) = self.cleanup_pending_credentials(
                    &provider_id,
                    &references,
                    &pending,
                    &document,
                    next.value(),
                );
                Ok(SetProviderCredentialOutcome {
                    provider_id,
                    has_api_key: true,
                    credential_state: CredentialState::Configured,
                    durability: bookkeeping.durability(),
                    cleanup_pending: !remaining.is_empty()
                        || bookkeeping == Bookkeeping::Unconfirmed,
                })
            }
            ConfigWrite::Unknown => {
                // New reference is visible but durability is unconfirmed: keep
                // both old and new items, clean nothing until reconciliation.
                let actual = model_config::load(self.inner.storage.as_ref())?;
                if actual.value != document {
                    return Err(config_revision_conflict(
                        request.expected_config_revision,
                        ConfigRevision::new(actual.revision)?,
                    ));
                }
                Ok(SetProviderCredentialOutcome {
                    provider_id,
                    has_api_key: true,
                    credential_state: CredentialState::Configured,
                    durability: Durability::Unknown,
                    cleanup_pending: !actual.pending_cleanup.is_empty(),
                })
            }
        }
    }

    /// U16: remove the active reference first, then delete the exact old store
    /// item. Repeated calls are idempotent; cleanup failures keep the recorded
    /// pending fact instead of losing it.
    pub fn clear_provider_credential(
        &self,
        request: ClearProviderCredentialRequest,
    ) -> DesktopResult<ClearProviderCredentialOutcome> {
        let _gate = self.lock_config_gate();
        let loaded = model_config::load(self.inner.storage.as_ref())?;
        let current = ConfigRevision::new(loaded.revision)?;
        if request.expected_config_revision != current {
            return Err(config_revision_conflict(
                request.expected_config_revision,
                current,
            ));
        }
        let provider_id = request.provider_id;
        let known = model_config::provider_records(&loaded.value)
            .iter()
            .any(|provider| provider.id == provider_id);
        if !known {
            return Err(not_found("服务商不存在"));
        }
        let active = loaded.secret_refs.get(&provider_id).cloned();
        if let Some(reference) = &active
            && matches!(
                self.inner.credentials.get(reference),
                Err(SecretStoreError::Unavailable)
            )
        {
            // Fail closed: an unavailable store must not be reported as cleared.
            return Err(DesktopError::from_code(ErrorCode::EncryptionUnavailable));
        }
        let prefix = self.provider_credential_prefix(&provider_id);
        let provider_pending = loaded
            .pending_cleanup
            .iter()
            .any(|reference| reference.as_str().starts_with(&prefix));
        if active.is_none() && !provider_pending {
            return Ok(ClearProviderCredentialOutcome {
                provider_id,
                has_api_key: false,
                credential_state: CredentialState::Missing,
                durability: self.confirm_existing_model_config(&loaded),
                cleanup_pending: !loaded.pending_cleanup.is_empty(),
            });
        }
        if active.is_none() {
            // Pending-only reconciliation: the previous clear may have returned
            // AfterReplace, so the dereferenced configuration is visible but not
            // durability-confirmed. Exact old items may be deleted only after
            // this record is confirmed durable (file + dir); otherwise keep the
            // items, the pending fact and report Unknown. No revision bump.
            let confirmation = self.confirm_existing_model_config(&loaded);
            if confirmation != Durability::Synced {
                return Ok(ClearProviderCredentialOutcome {
                    provider_id,
                    has_api_key: false,
                    credential_state: CredentialState::Missing,
                    durability: Durability::Unknown,
                    cleanup_pending: !loaded.pending_cleanup.is_empty(),
                });
            }
            let (remaining, bookkeeping) = self.cleanup_pending_credentials(
                &provider_id,
                &loaded.secret_refs,
                &loaded.pending_cleanup,
                &loaded.value,
                loaded.revision,
            );
            return Ok(ClearProviderCredentialOutcome {
                provider_id,
                has_api_key: false,
                credential_state: CredentialState::Missing,
                durability: bookkeeping.durability(),
                cleanup_pending: !remaining.is_empty() || bookkeeping == Bookkeeping::Unconfirmed,
            });
        }
        let next = next_config_revision(current, request.expected_config_revision)?;
        let mut references = loaded.secret_refs.clone();
        let removed = references
            .remove(&provider_id)
            .ok_or_else(|| not_found("服务商凭据不存在"))?;
        let mut pending = loaded.pending_cleanup.clone();
        push_pending(&mut pending, removed);
        let mut document = loaded.value.clone();
        let (bytes, file) =
            prepare_config_bytes(&mut document, next.value(), &references, &pending)?;
        match self.write_config_file(&file, &bytes, !loaded.existed)? {
            ConfigWrite::Synced => {
                let (remaining, bookkeeping) = self.cleanup_pending_credentials(
                    &provider_id,
                    &references,
                    &pending,
                    &document,
                    next.value(),
                );
                Ok(ClearProviderCredentialOutcome {
                    provider_id,
                    has_api_key: false,
                    credential_state: CredentialState::Missing,
                    durability: bookkeeping.durability(),
                    cleanup_pending: !remaining.is_empty()
                        || bookkeeping == Bookkeeping::Unconfirmed,
                })
            }
            ConfigWrite::Unknown => {
                let actual = model_config::load(self.inner.storage.as_ref())?;
                if actual.value != document {
                    return Err(config_revision_conflict(
                        request.expected_config_revision,
                        ConfigRevision::new(actual.revision)?,
                    ));
                }
                Ok(ClearProviderCredentialOutcome {
                    provider_id,
                    has_api_key: false,
                    credential_state: CredentialState::Missing,
                    durability: Durability::Unknown,
                    cleanup_pending: !actual.pending_cleanup.is_empty(),
                })
            }
        }
    }

    /// U17: provider availability without secrets or references.
    pub fn get_provider_status(
        &self,
        _request: GetProviderStatusRequest,
    ) -> DesktopResult<GetProviderStatusOutcome> {
        let loaded = model_config::load(self.inner.storage.as_ref())?;
        let cleanup_pending = !loaded.pending_cleanup.is_empty();
        let providers = model_config::provider_records(&loaded.value)
            .into_iter()
            .map(|provider| {
                let (has_api_key, credential_state) = match loaded.secret_refs.get(&provider.id) {
                    Some(reference) => (true, self.credential_state(reference)),
                    None => (false, CredentialState::Missing),
                };
                ProviderStatus {
                    provider_id: provider.id,
                    enabled: provider.enabled,
                    has_api_key,
                    credential_state,
                    cleanup_pending,
                }
            })
            .collect();
        Ok(GetProviderStatusOutcome { providers })
    }

    /// M2: read-only projection of the verified D10 catalog. No user file is
    /// read or created, no credentials are involved, and there is no network
    /// side effect. An invalid catalog returns the redacted status with empty
    /// arrays and never falls back to a second handwritten model table.
    pub fn get_model_catalog(
        &self,
        _request: GetModelCatalogRequest,
    ) -> DesktopResult<ModelCatalogSnapshot> {
        let catalog_status = self.catalog_status();
        let Some(catalog) = self.catalog() else {
            return Ok(ModelCatalogSnapshot {
                catalog: catalog_status,
                image_generation_sizes: Vec::new(),
                adapters: Vec::new(),
                models: Vec::new(),
            });
        };
        let adapters = catalog
            .adapter_ids()
            .iter()
            .map(|adapter_id| CatalogAdapterView {
                adapter_id: adapter_id.clone(),
                fixed_base_url: model_config::fixed_base_url(adapter_id).map(str::to_string),
            })
            .collect();
        let models = catalog
            .templates()
            .into_iter()
            .filter_map(|template| {
                let kind = model_kind_from_str(template.kind)?;
                Some(CatalogModelTemplateView {
                    adapter_id: template.adapter_id.to_string(),
                    remote_model_id: template.remote_model_id.to_string(),
                    kind,
                    display_name: template.display_name.to_string(),
                    description: template.description.to_string(),
                    badge: template.badge.map(str::to_string),
                    image_sizing: template.image_sizing.map(|sizing| CatalogImageSizingView {
                        options: sizing
                            .options()
                            .iter()
                            .map(|option| CatalogImageSizeOptionView {
                                value: option.value.clone(),
                                label: option.label.clone(),
                            })
                            .collect(),
                        default_size: sizing.default_size().to_string(),
                        supported_sizes: sizing.supported_sizes().to_vec(),
                    }),
                })
            })
            .collect();
        Ok(ModelCatalogSnapshot {
            catalog: catalog_status,
            image_generation_sizes: catalog.image_generation_sizes().to_vec(),
            adapters,
            models,
        })
    }

    fn lock_config_gate(&self) -> std::sync::MutexGuard<'_, ()> {
        self.inner
            .config_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn require_catalog(&self) -> DesktopResult<&ModelCatalog> {
        self.catalog().ok_or_else(|| {
            DesktopError::new(
                ErrorCode::ProviderError,
                Some(ErrorDetail::ModelNotConfigured),
                "模型目录不可用，无法写入模型配置",
            )
        })
    }

    fn confirm_existing_model_config(
        &self,
        loaded: &model_config::LoadedModelConfig,
    ) -> Durability {
        if !loaded.existed {
            return Durability::Synced;
        }
        let Ok(file) = model_config::model_config_file() else {
            return Durability::Unknown;
        };
        match self.inner.storage.confirm_durable(&file) {
            Ok(()) => Durability::Synced,
            Err(_) => Durability::Unknown,
        }
    }

    fn write_config_file(
        &self,
        file: &ManagedFile,
        bytes: &[u8],
        first_publish: bool,
    ) -> DesktopResult<ConfigWrite> {
        if first_publish {
            match self
                .inner
                .storage
                .write_new(file, bytes, WritePolicy::DURABLE)
            {
                Ok(()) => Ok(ConfigWrite::Synced),
                Err(NewWriteError::AlreadyExists) => {
                    Err(storage_conflict("模型配置已被其他写入创建"))
                }
                Err(NewWriteError::BeforeReplace(error)) => {
                    Err(config_storage_error(format!("写入模型配置失败: {error}")))
                }
                Err(NewWriteError::AfterReplace(_)) => Ok(ConfigWrite::Unknown),
            }
        } else {
            match self
                .inner
                .storage
                .write_atomic(file, bytes, WritePolicy::DURABLE)
            {
                Ok(()) => Ok(ConfigWrite::Synced),
                Err(AtomicWriteError::BeforeReplace(error)) => {
                    Err(config_storage_error(format!("写入模型配置失败: {error}")))
                }
                Err(AtomicWriteError::AfterReplace(_)) => Ok(ConfigWrite::Unknown),
            }
        }
    }

    fn provider_views(
        &self,
        value: &Value,
        secret_refs: &BTreeMap<String, SecretRef>,
        pending_cleanup: &[SecretRef],
    ) -> Vec<ProviderView> {
        let cleanup_pending = !pending_cleanup.is_empty();
        model_config::provider_records(value)
            .into_iter()
            .map(|provider| {
                let (has_api_key, credential_state) = match secret_refs.get(&provider.id) {
                    Some(reference) => (true, self.credential_state(reference)),
                    None => (false, CredentialState::Missing),
                };
                ProviderView {
                    provider_id: provider.id,
                    adapter_id: provider.adapter_id,
                    display_name: provider.name,
                    base_url: provider.base_url,
                    enabled: provider.enabled,
                    has_api_key,
                    credential_state,
                    cleanup_pending,
                }
            })
            .collect()
    }

    fn model_views(&self, value: &Value) -> Vec<ModelView> {
        let adapters: BTreeMap<String, String> = model_config::provider_records(value)
            .into_iter()
            .map(|provider| (provider.id, provider.adapter_id))
            .collect();
        let catalog = self.catalog();
        model_config::model_records(value)
            .into_iter()
            .filter_map(|model| {
                let kind = model_kind_from_str(&model.kind)?;
                let available = catalog.is_some_and(|catalog| {
                    adapters.get(&model.provider_id).is_some_and(|adapter_id| {
                        model_config::effective_available(
                            catalog,
                            adapter_id,
                            &model.remote_model_id,
                            &model.kind,
                            model.stored_available,
                        )
                    })
                });
                Some(ModelView {
                    model_key: model.key,
                    provider_id: model.provider_id,
                    remote_model_id: model.remote_model_id,
                    kind,
                    display_name: model.display_name,
                    source: model.source,
                    enabled: model.enabled,
                    available,
                })
            })
            .collect()
    }

    fn credential_state(&self, reference: &SecretRef) -> CredentialState {
        match self.inner.credentials.get(reference) {
            Ok(secret) if !secret.is_empty() => CredentialState::Configured,
            // An existing reference whose store item cannot be resolved is
            // "needs reconfiguration": `hasApiKey` stays true, but the state is
            // `Missing` (the resolver already maps this to
            // PROVIDER_NOT_CONFIGURED). Only real decryption failures map to
            // `DecryptFailed`; an unavailable store maps to `Unavailable`.
            Ok(_) => CredentialState::DecryptFailed,
            Err(SecretStoreError::Unavailable) => CredentialState::Unavailable,
            Err(SecretStoreError::DecryptFailed) => CredentialState::DecryptFailed,
            Err(SecretStoreError::NotFound | SecretStoreError::InvalidRef) => {
                CredentialState::Missing
            }
        }
    }

    fn provider_credential_prefix(&self, provider_id: &str) -> String {
        format!(
            "{}/{}/{}/",
            crate::APP_IDENTITY,
            self.inner.root_id,
            provider_id
        )
    }

    /// Delete only exact references recorded for this provider, never by
    /// enumerating the store. Successfully deleted references are removed from
    /// `pendingSecretCleanup` with a bookkeeping write that does not bump the
    /// visible configuration revision.
    fn cleanup_pending_credentials(
        &self,
        provider_id: &str,
        active: &BTreeMap<String, SecretRef>,
        pending: &[SecretRef],
        document: &Value,
        revision: u64,
    ) -> (Vec<SecretRef>, Bookkeeping) {
        let prefix = self.provider_credential_prefix(provider_id);
        let active_references: BTreeSet<&str> = active.values().map(SecretRef::as_str).collect();
        let mut remaining = Vec::new();
        let mut deleted = false;
        for reference in pending {
            if active_references.contains(reference.as_str())
                || !reference.as_str().starts_with(&prefix)
            {
                remaining.push(reference.clone());
                continue;
            }
            match self.inner.credentials.delete(reference) {
                Ok(()) | Err(SecretStoreError::NotFound) => deleted = true,
                Err(_) => remaining.push(reference.clone()),
            }
        }
        if !deleted {
            return (remaining, Bookkeeping::NoProgress);
        }
        let mut updated = document.clone();
        if model_config::write_native(&mut updated, revision, active, &remaining).is_err() {
            return (remaining, Bookkeeping::Unconfirmed);
        }
        let Ok(bytes) = model_config::serialize(&updated) else {
            return (remaining, Bookkeeping::Unconfirmed);
        };
        let Ok(file) = model_config::model_config_file() else {
            return (remaining, Bookkeeping::Unconfirmed);
        };
        match self.write_config_file(&file, &bytes, false) {
            Ok(ConfigWrite::Synced) => (remaining, Bookkeeping::Confirmed),
            Ok(ConfigWrite::Unknown) | Err(_) => (remaining, Bookkeeping::Unconfirmed),
        }
    }

    pub fn create_document(
        &self,
        request: CreateDocumentRequest,
    ) -> DesktopResult<CreateDocumentOutcome> {
        let name = request.name.unwrap_or_else(|| "未命名画布".into());
        if name.chars().count() > 200 {
            return Err(invalid_input("画布名称超过 200 字符"));
        }
        let document_id = match request.document_id {
            Some(document_id) => {
                validate_uuid_v4(&document_id)?;
                document_id
            }
            None => Uuid::new_v4().to_string(),
        };
        let mut sessions = self.sessions();
        let file = self.document_file(&document_id)?;
        if sessions.contains_key(&document_id) || self.inner.storage.exists(&file) {
            return Err(storage_conflict("画布 id 已被占用，请使用 open_document"));
        }
        let document = document::new_document(document_id.clone(), name, self.inner.clock.now());
        let state = DocumentState {
            history: GraphHistory::default(),
            document: document.clone(),
            revision: DocumentRevision::new(0)?,
            last_confirmed_revision: None,
            last_replaced_revision: None,
            needs_save: true,
            save_warning: false,
            session_epoch: self.next_session_epoch(),
            saving: false,
            has_file: false,
        };
        let session = state.session();
        sessions.insert(document_id.clone(), Arc::new(Mutex::new(state)));
        Ok(CreateDocumentOutcome {
            document_id,
            revision: DocumentRevision::new(0)?,
            document,
            session,
            diagnostics: Vec::new(),
        })
    }

    pub fn open_document(
        &self,
        request: OpenDocumentRequest,
    ) -> DesktopResult<OpenDocumentOutcome> {
        validate_uuid_v4(&request.document_id)?;
        let mut sessions = self.sessions();
        if sessions.contains_key(&request.document_id) {
            return Err(storage_conflict("该画布已有活动会话"));
        }
        let file = self.document_file(&request.document_id)?;
        let bytes = self.read_document_bytes(&file)?;
        let parsed = document::parse_document(
            &bytes,
            Some(&request.document_id),
            self.catalog(),
            &self.inner.clock.now(),
        )?;
        let mut diagnostics = parsed.diagnostics;
        diagnostics.extend(document::missing_media_diagnostics(
            &parsed.document,
            |name| self.media_exists(name),
        ));
        let state = DocumentState {
            history: GraphHistory::default(),
            document: parsed.document.clone(),
            revision: DocumentRevision::new(0)?,
            last_confirmed_revision: if parsed.migrated {
                None
            } else {
                Some(DocumentRevision::new(0)?)
            },
            last_replaced_revision: None,
            needs_save: parsed.migrated,
            save_warning: false,
            session_epoch: self.next_session_epoch(),
            saving: false,
            has_file: true,
        };
        let session = state.session();
        sessions.insert(request.document_id.clone(), Arc::new(Mutex::new(state)));
        Ok(OpenDocumentOutcome {
            document_id: request.document_id.clone(),
            revision: DocumentRevision::new(0)?,
            document: parsed.document,
            session,
            diagnostics,
        })
    }

    /// Read-only projects plus explicitly recorded external sources. Never
    /// opens sessions, writes recovery migrations, or follows symbolic links.
    pub fn list_documents(
        &self,
        request: ListDocumentsRequest,
    ) -> DesktopResult<ListDocumentsOutcome> {
        self.list_documents_bounded(request, 64 * 1024 * 1024)
    }

    fn list_documents_bounded(
        &self,
        request: ListDocumentsRequest,
        mut bytes_left: u64,
    ) -> DesktopResult<ListDocumentsOutcome> {
        if !(1..=100).contains(&request.limit) {
            return Err(invalid_input("项目列表数量必须是 1–100"));
        }
        let _recent = self
            .inner
            .recent_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let (access, access_warning) = match self.read_recent_access() {
            Ok((access, _)) => (access, None),
            Err(_) => (
                RecentAccess::empty(),
                Some(String::from(
                    "最近访问记录不可读，暂按修改时间排序；原记录已保留",
                )),
            ),
        };
        let listing = self
            .inner
            .storage
            .list_files(ManagedDirectory::Projects, 2048)
            .map_err(|_| io_error("无法读取受管项目列表"))?;
        let mut documents = Vec::new();
        let mut complete = listing.complete && access_warning.is_none();
        let mut unreadable_count = 0;
        let per_file = document::MAX_DOCUMENT_BYTES as u64 + 1;
        for name in listing.names {
            let Some(id) = name.strip_suffix(".drawcanvas") else {
                continue;
            };
            if validate_uuid_v4(id).is_err() {
                continue;
            }
            if bytes_left == 0 {
                complete = false;
                break;
            }
            let cap = bytes_left.min(per_file);
            let file = self.document_file(id)?;
            let bytes = match self.inner.storage.read_bounded(&file, cap) {
                Ok(bytes) => {
                    bytes_left = bytes_left.saturating_sub(bytes.len() as u64);
                    bytes
                }
                Err(_) => {
                    // Charge failed reads conservatively, including file growth
                    // races. A budget-limited read cannot prove file corruption.
                    bytes_left = bytes_left.saturating_sub(cap);
                    if cap < per_file {
                        complete = false;
                    } else {
                        unreadable_count += 1;
                    }
                    continue;
                }
            };
            let parsed = match document::parse_document(
                &bytes,
                Some(id),
                self.catalog(),
                &self.inner.clock.now(),
            ) {
                Ok(parsed) => parsed,
                Err(_) => {
                    unreadable_count += 1;
                    continue;
                }
            };
            let document = parsed.document;
            let mut colors = Vec::new();
            for node in &document.nodes {
                if let Some(color) = &node.color
                    && !colors.contains(color)
                {
                    colors.push(color.clone());
                    if colors.len() == 3 {
                        break;
                    }
                }
            }
            let updated_at = access
                .effective_time(&document.id, &document.updated_at)
                .to_owned();
            documents.push(RecentDocument {
                document_id: document.id,
                file_sha256: sha256_hex(&bytes),
                name: if document.name.trim().is_empty() {
                    "未命名画布".into()
                } else {
                    document.name
                },
                updated_at_millis: recent_access::parse_timestamp_millis(&updated_at),
                updated_at,
                node_count: document.nodes.len(),
                colors,
                location: RecentProjectLocation::Autosave,
                external_sha256: access
                    .external_confirmation(id)
                    .map(|bytes| sha256_hex(&bytes)),
            });
        }
        for (id, source) in access.external_entries() {
            if bytes_left == 0 {
                complete = false;
                break;
            }
            let cap = bytes_left.min(per_file);
            let loaded = self.read_external_project(source, cap);
            match loaded {
                Ok((bytes, parsed)) => {
                    bytes_left = bytes_left.saturating_sub(bytes.len() as u64);
                    if let Some(project) = documents
                        .iter_mut()
                        .find(|project| project.document_id == id)
                    {
                        // A working autosave remains authoritative over the source.
                        project.location = RecentProjectLocation::File;
                    } else {
                        let document = parsed.document;
                        let updated_at = access.effective_time(id, &document.updated_at).to_owned();
                        let mut colors = Vec::new();
                        for node in &document.nodes {
                            if let Some(color) = &node.color
                                && !colors.contains(color)
                                && colors.len() < 3
                            {
                                colors.push(color.clone());
                            }
                        }
                        documents.push(RecentDocument {
                            document_id: id.to_owned(),
                            file_sha256: sha256_hex(&bytes),
                            name: if document.name.trim().is_empty() {
                                "未命名画布".into()
                            } else {
                                document.name
                            },
                            updated_at_millis: recent_access::parse_timestamp_millis(&updated_at),
                            updated_at,
                            node_count: document.nodes.len(),
                            colors,
                            location: RecentProjectLocation::File,
                            external_sha256: access
                                .external_confirmation(id)
                                .map(|bytes| sha256_hex(&bytes)),
                        });
                    }
                }
                Err(_) => {
                    bytes_left = bytes_left.saturating_sub(cap);
                    if cap < per_file {
                        complete = false;
                    } else if !documents.iter().any(|project| project.document_id == id) {
                        unreadable_count += 1;
                    }
                }
            }
        }
        documents.sort_by(|a, b| {
            recent_access::timestamp(&b.updated_at)
                .cmp(&recent_access::timestamp(&a.updated_at))
                .then_with(|| {
                    access
                        .rank(&a.document_id)
                        .cmp(&access.rank(&b.document_id))
                })
                .then_with(|| a.document_id.cmp(&b.document_id))
        });
        let readable_count = documents.len();
        documents.truncate(usize::from(request.limit));
        Ok(ListDocumentsOutcome {
            documents,
            readable_count,
            unreadable_count,
            complete,
            access_warning,
        })
    }

    fn read_recent_access(&self) -> DesktopResult<(RecentAccess, bool)> {
        let file = ManagedFile::new(ManagedDirectory::Projects, recent_access::FILE_NAME)
            .map_err(|_| invalid_input("最近记录文件名无效"))?;
        match self
            .inner
            .storage
            .read_bounded(&file, recent_access::MAX_BYTES as u64 + 1)
        {
            Ok(bytes) => RecentAccess::parse(&bytes)
                .map(|access| (access, true))
                .map_err(|_| invalid_file("最近访问记录无效，原记录已保留")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok((RecentAccess::empty(), false))
            }
            Err(_) => Err(io_error("最近访问记录不可读，原记录已保留")),
        }
    }

    fn write_recent_access(&self, index: &RecentAccess, exists: bool) -> DesktopResult<Durability> {
        let bytes = index
            .serialize()
            .map_err(|_| io_error("最近访问记录无法序列化"))?;
        if bytes.len() > recent_access::MAX_BYTES {
            return Err(invalid_input("最近项目记录超出大小上限"));
        }
        let file = ManagedFile::new(ManagedDirectory::Projects, recent_access::FILE_NAME)
            .map_err(|_| invalid_input("最近记录文件名无效"))?;
        if exists {
            match self
                .inner
                .storage
                .write_atomic(&file, &bytes, WritePolicy::DURABLE)
            {
                Ok(()) => Ok(Durability::Synced),
                Err(AtomicWriteError::AfterReplace(_)) => Ok(Durability::Unknown),
                Err(AtomicWriteError::BeforeReplace(_)) => {
                    Err(io_error("最近访问记录未保存，请重试（画布不受影响）"))
                }
            }
        } else {
            match self
                .inner
                .storage
                .write_new(&file, &bytes, WritePolicy::DURABLE)
            {
                Ok(()) => Ok(Durability::Synced),
                Err(NewWriteError::AfterReplace(_)) => Ok(Durability::Unknown),
                Err(NewWriteError::AlreadyExists) => {
                    Err(storage_conflict("最近访问记录已变化，请重试"))
                }
                Err(NewWriteError::BeforeReplace(_)) => {
                    Err(io_error("最近访问记录未保存，请重试（画布不受影响）"))
                }
            }
        }
    }

    fn read_external_project(
        &self,
        source: &recent_access::ExternalProject,
        cap: u64,
    ) -> DesktopResult<(Vec<u8>, document::ParsedDocument)> {
        if !source.valid() {
            return Err(invalid_input("外部项目引用无效"));
        }
        let bytes = ImportSource::read_explicit_file(Path::new(&source.path), cap)
            .map_err(|_| invalid_file("外部项目文件不可读或超出上限"))?;
        let parsed = document::parse_document(
            &bytes,
            Some(&source.source_document_id),
            self.catalog(),
            &self.inner.clock.now(),
        )?;
        Ok((bytes, parsed))
    }

    /// Prefer the managed autosave; restore a missing copy from its recorded,
    /// read-only source while keeping the native identity stable.
    pub fn open_recent_document(
        &self,
        request: OpenRecentDocumentRequest,
    ) -> DesktopResult<OpenRecentDocumentOutcome> {
        validate_uuid_v4(&request.document_id)?;
        let mut engine = self.tasks();
        let _recent = self
            .inner
            .recent_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match self.open_document(OpenDocumentRequest {
            document_id: request.document_id.clone(),
        }) {
            Ok(opened) => {
                return Ok(OpenRecentDocumentOutcome {
                    opened,
                    external_source: None,
                });
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(error),
        }
        self.ensure_tasks_loaded(&mut engine)?;
        if engine.table.records().iter().any(|record| {
            record.document_id == request.document_id
                && (matches!(record.state, TaskState::Queued | TaskState::Running)
                    || record.durability_warning)
        }) {
            return Err(storage_conflict(
                "项目仍有生成任务或未确认任务记录，不能从外部文件恢复副本",
            ));
        }
        drop(engine);
        let (index, _) = self.read_recent_access()?;
        let source = index
            .external(&request.document_id)
            .ok_or_else(|| not_found("最近项目不存在"))?;
        let imported = self.import_document_target(
            ImportDocumentRequest {
                source_path: source.path.clone(),
            },
            Some(&request.document_id),
            Some(&source.source_document_id),
        )?;
        Ok(OpenRecentDocumentOutcome {
            opened: OpenDocumentOutcome {
                document_id: imported.document_id,
                revision: imported.revision,
                document: imported.document,
                session: imported.session,
                diagnostics: imported.diagnostics,
            },
            external_source: Some(ExternalProjectSource {
                path: source.path.clone(),
                source_document_id: source.source_document_id.clone(),
            }),
        })
    }

    /// Match main's max(previous recent time, access/save time), independently
    /// of document content and autosave durability. No candidate preparation
    /// calls this: only an actual user adoption/open or successful export does.
    pub fn record_document_access(
        &self,
        request: RecordDocumentAccessRequest,
    ) -> DesktopResult<RecordDocumentAccessOutcome> {
        validate_uuid_v4(&request.document_id)?;
        let _recent = self
            .inner
            .recent_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // Keep retirement serialized through metadata publication. A retry for
        // an already deleted document fails rather than creating a new entry.
        let sessions = self.sessions();
        let modified = match sessions.get(&request.document_id) {
            Some(state) => state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .document
                .updated_at
                .clone(),
            None => {
                let bytes = self.read_document_bytes(&self.document_file(&request.document_id)?)?;
                document::parse_document(
                    &bytes,
                    Some(&request.document_id),
                    self.catalog(),
                    &self.inner.clock.now(),
                )?
                .document
                .updated_at
            }
        };
        let accessed = match request.reason {
            DocumentAccessReason::Opened => self.inner.clock.now(),
            DocumentAccessReason::Saved => modified,
        };
        if recent_access::parse_timestamp_millis(&accessed).is_none() {
            return Err(invalid_input("最近访问时间无效"));
        }
        let (mut index, exists) = self.read_recent_access()?;
        index.record(request.document_id.clone(), accessed);
        if let Some(source) = request.external_source {
            let source = recent_access::ExternalProject {
                path: source.path,
                source_document_id: source.source_document_id,
            };
            self.read_external_project(&source, document::MAX_DOCUMENT_BYTES as u64 + 1)?;
            index.attach(&request.document_id, source);
        }
        // Rewrite even unchanged values so retry confirms durability after an
        // earlier AfterReplace, including a clock moving backwards.
        let durability = self.write_recent_access(&index, exists)?;
        Ok(RecordDocumentAccessOutcome {
            document_id: request.document_id,
            durability,
        })
    }

    /// Delete the confirmed managed copy/recent entry; keep all external files,
    /// media/history/tasks. T -> recent -> sessions -> document; active
    /// work or unconfirmed edits refuse deletion without dropping the session.
    pub fn delete_document(
        &self,
        request: DeleteDocumentRequest,
    ) -> DesktopResult<DeleteDocumentOutcome> {
        validate_uuid_v4(&request.document_id)?;
        if request.expected_file_sha256.len() != 64
            || !request
                .expected_file_sha256
                .bytes()
                .all(|ch| ch.is_ascii_hexdigit())
        {
            return Err(invalid_input("项目确认摘要无效，请重新读取列表"));
        }
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        if engine.table.records().iter().any(|record| {
            record.document_id == request.document_id
                && (matches!(record.state, TaskState::Queued | TaskState::Running)
                    || record.durability_warning)
        }) {
            return Err(storage_conflict(
                "项目仍有生成任务或未确认的任务记录，请先完成或取消并保存后再删除",
            ));
        }
        let _recent = self
            .inner
            .recent_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let (mut index, index_exists) = self.read_recent_access()?;
        let external_confirmation = index
            .external_confirmation(&request.document_id)
            .map(|bytes| sha256_hex(&bytes));
        if external_confirmation != request.expected_external_sha256
            && !(request.confirm_absence && external_confirmation.is_none())
        {
            return Err(storage_conflict(
                "最近项目的外部引用已变化，请重新读取并确认",
            ));
        }
        let mut sessions = self.sessions();
        let active = sessions.get(&request.document_id).cloned();
        let state = active
            .as_ref()
            .map(|state| state.lock().unwrap_or_else(|p| p.into_inner()));
        match (&state, request.expected_revision) {
            (Some(state), Some(expected)) if state.revision != expected => {
                return Err(revision_conflict(expected, state.revision));
            }
            (Some(_), None) | (None, Some(_)) => {
                return Err(storage_conflict("画布会话已变化，请重新确认删除"));
            }
            _ => {}
        }
        if state
            .as_ref()
            .is_some_and(|state| state.saving || state.needs_save || state.save_warning)
        {
            return Err(storage_conflict(
                "画布有未保存或未确认内容，请先保存后再删除",
            ));
        }
        let file = self.document_file(&request.document_id)?;
        let bytes = if request.confirm_absence {
            if active.is_some() {
                return Err(storage_conflict("项目已有活动会话，不能确认已删除"));
            }
            None
        } else {
            match self.read_document_bytes(&file) {
                Ok(bytes) => {
                    if sha256_hex(&bytes) != request.expected_file_sha256 {
                        return Err(storage_conflict("项目文件已变化，请重新读取列表并确认删除"));
                    }
                    document::parse_document(
                        &bytes,
                        Some(&request.document_id),
                        self.catalog(),
                        &self.inner.clock.now(),
                    )?;
                    Some(bytes)
                }
                Err(error) if error.code() == ErrorCode::NotFound => None,
                Err(error) => return Err(error),
            }
        };
        let mut durability = match self.inner.storage.remove_document(&file, bytes.as_deref()) {
            Ok(()) => Durability::Synced,
            Err(AtomicWriteError::AfterReplace(_)) => Durability::Unknown,
            Err(AtomicWriteError::BeforeReplace(_)) => {
                return Err(io_error(
                    "项目未删除：文件或目录已变化，或存储不可写，请重新读取后重试",
                ));
            }
        };
        // Once unlinked, also retire its live session so autosave cannot
        // resurrect the deleted project, including an Unknown directory sync.
        let session_closed = state.is_some();
        drop(state);
        sessions.remove(&request.document_id);
        // Unlink has already happened. A later metadata failure is Unknown,
        // never a pre-delete error; retry removes only the original record.
        if index.forget(&request.document_id)
            && !matches!(
                self.write_recent_access(&index, index_exists),
                Ok(Durability::Synced)
            )
        {
            durability = Durability::Unknown;
        }
        Ok(DeleteDocumentOutcome {
            document_id: request.document_id,
            session_closed,
            durability,
        })
    }

    fn insert_session(&self, document_id: String, state: DocumentState) -> DesktopResult<()> {
        let mut sessions = self.sessions();
        if sessions.contains_key(&document_id) {
            return Err(storage_conflict("该画布已有活动会话"));
        }
        sessions.insert(document_id, Arc::new(Mutex::new(state)));
        Ok(())
    }

    fn read_document_bytes(&self, file: &ManagedFile) -> DesktopResult<Vec<u8>> {
        match self
            .inner
            .storage
            .read_bounded(file, document::MAX_DOCUMENT_BYTES as u64 + 1)
        {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(not_found("画布文件不存在"))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput
                ) =>
            {
                Err(invalid_file("受管画布文件不可读"))
            }
            Err(error) => Err(io_error(format!("读取画布文件失败: {error}"))),
        }
    }

    pub fn get_document_state(
        &self,
        request: GetDocumentStateRequest,
    ) -> DesktopResult<GetDocumentStateOutcome> {
        let state = self.get_session(&request.document_id)?;
        let state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(GetDocumentStateOutcome {
            session: state.session(),
        })
    }

    pub fn get_document_snapshot(
        &self,
        request: GetDocumentSnapshotRequest,
    ) -> DesktopResult<GetDocumentSnapshotOutcome> {
        let state = self.get_session(&request.document_id)?;
        let state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(GetDocumentSnapshotOutcome {
            document: state.document.clone(),
            session: state.session(),
        })
    }

    /// Lazy first-load and restart migration. The caller holds `T`.
    fn ensure_tasks_loaded(&self, engine: &mut TaskEngine) -> DesktopResult<()> {
        if engine.loaded {
            if !engine.recovery_pending {
                return Ok(());
            }
            self.retry_recovery(engine);
            return Ok(());
        }
        let loaded = TaskTable::load(self.inner.storage.as_ref())?;
        let now = self.inner.clock.now();
        let active: Vec<TaskRecord> = loaded
            .records()
            .iter()
            .filter(|record| matches!(record.state, TaskState::Queued | TaskState::Running))
            .cloned()
            .collect();
        engine.recovery_ids = active.iter().map(|record| record.task_id.clone()).collect();
        if active.is_empty() {
            engine.table = loaded;
            engine.loaded = true;
            Self::reconstruct_pending_state(engine);
            return Ok(());
        }

        let mut migrated = loaded;
        let mut claims = Vec::new();
        for record in &active {
            let mut changed = record.changed(&now)?;
            changed.state = TaskState::Interrupted;
            changed.durability_warning = true;
            changed.error_code = None;
            changed.error_detail = None;
            migrated.replace_record(changed.clone())?;
            claims.push(RecordClaim::of(&changed));
        }
        let publication =
            task_store::publish_business(self.inner.storage.as_ref(), &migrated, &claims)?;
        let mut adopted = migrated.clone();
        match publication.status() {
            PublicationStatus::Confirmed => {
                adopted = self.adopt_confirmed_marker(&migrated, &publication, &now);
            }
            PublicationStatus::PublishedUnknown | PublicationStatus::NotPublished => {
                engine.recovery_pending = true;
            }
        }
        engine.table = adopted;
        engine.loaded = true;
        Self::reconstruct_pending_state(engine);
        for record in &active {
            self.mark_interrupted_node(record, &now)?;
        }
        Ok(())
    }

    /// Rebuild conservative confirmation responsibility from the persisted
    /// table itself. A process-local receipt is never required: terminal
    /// warning rows become exact pending facts, and a queued warning row that
    /// already says `executionStarted=true` gets both the exact published fact
    /// and the external repair view.
    fn reconstruct_pending_state(engine: &mut TaskEngine) {
        for record in engine.table.records().iter() {
            if !record.durability_warning {
                continue;
            }
            let Some(fact) = WarningFact::of_warning_record(record) else {
                continue;
            };
            if is_task_terminal(record.state) {
                engine
                    .pending_confirmations
                    .entry(record.task_id.clone())
                    .or_insert(PendingConfirmation {
                        fact: PendingFact::Warning(fact),
                    });
            } else if record.state == TaskState::Queued && record.execution_started {
                let mut reverted = record.clone();
                reverted.execution_started = false;
                engine
                    .repair_overrides
                    .insert(record.task_id.clone(), reverted);
                engine
                    .pending_confirmations
                    .entry(record.task_id.clone())
                    .or_insert(PendingConfirmation {
                        fact: PendingFact::Warning(fact),
                    });
            }
        }
    }

    /// Best-effort retry of the one restart migration write. A query remains
    /// readable as interrupted+warning if the task table is still unavailable;
    /// only a later task use may retry again.
    fn retry_recovery(&self, engine: &mut TaskEngine) {
        let claims: Vec<RecordClaim> = engine
            .table
            .records()
            .iter()
            .filter(|record| {
                engine.recovery_ids.contains(&record.task_id)
                    && record.state == TaskState::Interrupted
                    && record.durability_warning
            })
            .map(RecordClaim::of)
            .collect();
        if claims.is_empty() {
            engine.recovery_pending = false;
            return;
        }
        let now = self.inner.clock.now();
        let Ok(publication) =
            task_store::publish_business(self.inner.storage.as_ref(), &engine.table, &claims)
        else {
            return;
        };
        if publication.status() == PublicationStatus::Confirmed {
            engine.table = self.adopt_confirmed_marker(&engine.table, &publication, &now);
            engine.recovery_pending = false;
        }
    }

    /// After a business fact is confirmed, clear its warning through a separate
    /// exact-fact marker. Marker failure leaves the confirmed business fact and
    /// the conservative warning in place; it never rolls the fact back.
    fn adopt_confirmed_marker(
        &self,
        table: &TaskTable,
        publication: &Publication,
        now: &str,
    ) -> TaskTable {
        let Some(facts) = publication.confirmed_facts(table) else {
            return table.clone();
        };
        if facts.is_empty() {
            return table.clone();
        }
        let Ok(marker) = table.mark_facts_confirmed(&facts, now) else {
            return table.clone();
        };
        match task_store::publish_marker(self.inner.storage.as_ref(), &marker, &facts) {
            Ok(marker_publication)
                if matches!(
                    marker_publication.status(),
                    PublicationStatus::Confirmed | PublicationStatus::PublishedUnknown
                ) =>
            {
                marker
            }
            _ => table.clone(),
        }
    }

    fn mark_interrupted_node(&self, record: &TaskRecord, now: &str) -> DesktopResult<()> {
        let Ok(session) = self.get_session(&record.document_id) else {
            return Ok(());
        };
        let mut document = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let batch_matches = |node: &CanvasNode| {
            node.generation_batch_id.as_deref() == Some(record.task_id.as_str())
                || node.generation_batch_index == Some(record.batch_index)
        };
        let revision = document.revision.checked_next()?;
        let Some(node) = document
            .document
            .nodes
            .iter_mut()
            .find(|node| node.id == record.node_id && batch_matches(node))
        else {
            return Ok(());
        };
        if !matches!(
            node.generation_status,
            Some(CanvasGenerationStatus::Queued | CanvasGenerationStatus::Generating)
        ) {
            return Ok(());
        }
        node.generation_status = Some(CanvasGenerationStatus::Failed);
        node.generation_completed_at = Some(now.to_string());
        node.generation_error = Some("应用关闭后生成任务已中断，请重新生成".to_string());
        document.revision = revision;
        document.needs_save = true;
        document.history.clear();
        Ok(())
    }

    /// Apply one node status under an already-held document lock and bump the
    /// document revision once. Returns `false` when the node disappeared.
    fn apply_node_status(
        document: &mut DocumentState,
        record: &TaskRecord,
        status: CanvasGenerationStatus,
        now: &str,
        image_file_name: Option<&str>,
        message: Option<&str>,
    ) -> DesktopResult<bool> {
        let Some(node) = document
            .document
            .nodes
            .iter_mut()
            .find(|node| node.id == record.node_id)
        else {
            return Ok(false);
        };
        node.generation_status = Some(status);
        node.generation_batch_id = Some(record.task_id.clone());
        node.generation_batch_index = Some(record.batch_index);
        match status {
            CanvasGenerationStatus::Queued | CanvasGenerationStatus::Generating => {
                if node.generation_started_at.is_none() {
                    node.generation_started_at = Some(now.to_string());
                }
                node.generation_completed_at = None;
                node.generation_error = None;
            }
            CanvasGenerationStatus::Succeeded => {
                node.generation_started_at
                    .get_or_insert_with(|| now.to_string());
                node.generation_completed_at = Some(now.to_string());
                node.generation_error = None;
                if let Some(name) = image_file_name {
                    node.image_file_name = Some(name.to_string());
                    node.image_file_names = Some(vec![name.to_string()]);
                }
            }
            CanvasGenerationStatus::Failed => {
                node.generation_started_at
                    .get_or_insert_with(|| now.to_string());
                node.generation_completed_at = Some(now.to_string());
                node.generation_error = message.map(|value| value.chars().take(1000).collect());
            }
        }
        document.revision = document.revision.checked_next()?;
        document.needs_save = true;
        document.history.clear();
        Ok(true)
    }

    fn task_record_for(
        prepared: &PreparedImageTask,
        task_id: String,
        attempt: u64,
        admitted_at: &str,
        now: &str,
    ) -> DesktopResult<TaskRecord> {
        let route = prepared.route();
        Ok(TaskRecord {
            task_id,
            document_id: prepared.document_id().to_string(),
            node_id: prepared.node_id().to_string(),
            batch_index: prepared.batch_index(),
            attempt,
            input_revision: prepared.input_revision().to_string(),
            state: TaskState::Queued,
            provider_id: route.provider_id().to_string(),
            adapter_id: route.adapter_id().to_string(),
            model_key: route.model_key().to_string(),
            remote_model_id: route.remote_model_id().to_string(),
            execution_mode: route.execution_mode(),
            route_candidate_index: route.route_candidate_index(),
            execution_started: false,
            durability_warning: true,
            error_code: None,
            error_detail: None,
            created_at: admitted_at.to_string(),
            updated_at: now.to_string(),
            deadline_at: task_store::deadline_for(admitted_at)?,
            record_version: 1,
        })
    }

    fn prepared_matches_record(prepared: &PreparedImageTask, record: &TaskRecord) -> bool {
        let route = prepared.route();
        record.input_revision == prepared.input_revision()
            && record.provider_id == route.provider_id()
            && record.adapter_id == route.adapter_id()
            && record.model_key == route.model_key()
            && record.remote_model_id == route.remote_model_id()
            && record.execution_mode == route.execution_mode()
            && record.route_candidate_index == route.route_candidate_index()
    }

    fn task_key_for(prepared: &PreparedImageTask) -> TaskKey {
        TaskKey {
            document_id: prepared.document_id().to_string(),
            node_id: prepared.node_id().to_string(),
            batch_index: prepared.batch_index(),
        }
    }

    fn prepared_media_bytes(prepared: &PreparedImageTask) -> u64 {
        let mut seen = BTreeSet::new();
        prepared
            .request()
            .media()
            .iter()
            .filter(|media| seen.insert(media.shared_bytes().as_ptr() as usize))
            .map(|media| media.bytes().len() as u64)
            .sum()
    }

    fn task_input_changed(record: &TaskRecord, requested: &str) -> DesktopError {
        DesktopError::new(ErrorCode::StorageConflict, None, "任务输入已变化").with_context(
            ErrorContext::TaskInputChanged {
                task_id: record.task_id.clone(),
                attempt: record.attempt,
                state: task_state_name(record.state).to_string(),
                active_input_revision: record.input_revision.clone(),
                requested_input_revision: requested.to_string(),
            },
        )
    }

    fn task_table_io_error(message: &'static str) -> DesktopError {
        DesktopError::new(
            ErrorCode::IoError,
            Some(ErrorDetail::StorageWriteFailed),
            message,
        )
    }

    pub fn close_document(
        &self,
        request: CloseDocumentRequest,
    ) -> DesktopResult<CloseDocumentOutcome> {
        // Hold T through the final session removal so a new submission cannot
        // register into a document that is being closed. The request's
        // revision/dirty/saving bounds are checked before cancellation; the
        // cancellation's own node revisions are tracked and rechecked before
        // removal.
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let active: Vec<String> = engine
            .table
            .records()
            .iter()
            .filter(|record| {
                record.document_id == request.document_id
                    && (matches!(record.state, TaskState::Queued | TaskState::Running)
                        || record.state == TaskState::Cancelled)
            })
            .map(|record| record.task_id.clone())
            .collect();
        {
            let sessions = self.sessions();
            let state = sessions
                .get(&request.document_id)
                .cloned()
                .ok_or_else(|| not_found("画布会话不存在"))?;
            let state = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.revision != request.expected_revision {
                return Err(revision_conflict(request.expected_revision, state.revision));
            }
            if state.saving {
                return Err(storage_conflict("保存进行中，暂不能关闭画布"));
            }
            if !request.discard_changes && (state.needs_save || state.save_warning) {
                return Err(storage_conflict("画布有未保存或未确认内容"));
            }
        }
        let mut expected_revision = request.expected_revision;
        for task_id in active {
            let (_, revision) =
                self.cancel_task_locked(&mut engine, &task_id, Some(expected_revision))?;
            if let Some(revision) = revision {
                expected_revision = revision;
            }
        }

        let mut sessions = self.sessions();
        let state = sessions
            .get(&request.document_id)
            .cloned()
            .ok_or_else(|| not_found("画布会话不存在"))?;
        let state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.revision != expected_revision {
            return Err(revision_conflict(expected_revision, state.revision));
        }
        if state.saving {
            return Err(storage_conflict("保存进行中，暂不能关闭画布"));
        }
        if !request.discard_changes && (state.needs_save || state.save_warning) {
            return Err(storage_conflict("画布有未保存或未确认内容"));
        }
        sessions.remove(&request.document_id);
        Ok(CloseDocumentOutcome {
            document_id: request.document_id,
            closed: true,
        })
    }

    /// U9: prepare once, admit resources before media reads, then register the
    /// queued warning candidate under `T`. Only a confirmed registration may
    /// create the document's queued node state; a first After stays
    /// `repairRequired` and is never executed.
    pub fn submit_image_task(
        &self,
        request: SubmitImageTaskRequest,
    ) -> DesktopResult<SubmitImageTaskOutcome> {
        crate::task_prepare::ensure_execution_available(
            self.inner.run_mode,
            self.inner.mock_adapter_injected,
        )?;
        // Admission starts the 180 s clock. Preparation/media reads may consume
        // that budget; they never restart it.
        let admitted_ms = self.monotonic_ms();
        let admitted_at = self.inner.clock.now();
        let session_epoch = self.document_session_epoch(&request.document_id)?;
        let node_token = self.node_lifecycle_token(&request.document_id, &request.node_id);
        let reservation = {
            let mut engine = self.tasks();
            engine.resources.begin_preparation()?
        };
        let prepared = match self.prepare_image_task(&request) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.tasks().resources.release(reservation);
                return Err(error);
            }
        };
        let effective_bytes = Self::prepared_media_bytes(&prepared);
        let now = self.inner.clock.now();
        if self.monotonic_ms().saturating_sub(admitted_ms)
            >= u64::try_from(task_store::TASK_DEADLINE_MILLIS).unwrap_or(u64::MAX)
        {
            self.tasks().resources.release(reservation);
            return Err(DesktopError::new(
                ErrorCode::ProviderTimeout,
                None,
                "任务准入后准备超时",
            ));
        }
        let mut engine = self.tasks();
        if let Err(error) = engine
            .resources
            .finish_preparation(reservation, effective_bytes)
        {
            engine.resources.release(reservation);
            return Err(error);
        }
        if let Err(error) = self.ensure_tasks_loaded(&mut engine) {
            engine.resources.release(reservation);
            return Err(error);
        }

        let key = Self::task_key_for(&prepared);
        if let Some(existing) = engine.table.active_for_key(&key).cloned() {
            let same = Self::prepared_matches_record(&prepared, &existing);
            let outcome = SubmitImageTaskOutcome {
                task_id: existing.task_id.clone(),
                attempt: existing.attempt,
                input_revision: existing.input_revision.clone(),
                state: existing.state,
            };
            engine.resources.release(reservation);
            if same {
                return Ok(outcome);
            }
            return Err(Self::task_input_changed(
                &existing,
                prepared.input_revision(),
            ));
        }

        // Final U9 recheck under T: hold the document lock while publishing so
        // a concurrent node deletion/close cannot create an orphan task.
        let session = match self.get_session(prepared.document_id()) {
            Ok(session) => session,
            Err(error) => {
                engine.resources.release(reservation);
                return Err(error);
            }
        };
        let mut document = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let node_present =
            document.document.nodes.iter().any(|node| {
                node.id == prepared.node_id() && node.node_type == CanvasNodeType::Image
            });
        if !node_present {
            engine.resources.release(reservation);
            return Err(not_found("目标 image 节点不存在"));
        }
        if self.node_lifecycle_token(prepared.document_id(), prepared.node_id()) != node_token {
            engine.resources.release(reservation);
            return Err(storage_conflict("目标节点生命周期已变化"));
        }
        if document.session_epoch != session_epoch {
            engine.resources.release(reservation);
            return Err(storage_conflict("目标画布会话已更换"));
        }

        let attempt = engine.table.next_attempt(&key)?;
        let record = Self::task_record_for(
            &prepared,
            Uuid::new_v4().to_string(),
            attempt,
            &admitted_at,
            &now,
        )?;
        let before = engine.table.clone();
        if let Err(error) = engine.table.insert_with_capacity(record.clone()) {
            engine.resources.release(reservation);
            return Err(error);
        }
        let publication = match task_store::publish_business(
            self.inner.storage.as_ref(),
            &engine.table,
            &[RecordClaim::of(&record)],
        ) {
            Ok(publication) => publication,
            Err(error) => {
                engine.table = before;
                engine.resources.release(reservation);
                return Err(error);
            }
        };
        match publication.status() {
            PublicationStatus::NotPublished => {
                engine.table = before;
                engine.resources.release(reservation);
                Err(Self::task_table_io_error("任务登记未发布"))
            }
            PublicationStatus::PublishedUnknown => {
                let _ = engine.resources.await_repair(reservation);
                engine.executions.insert(
                    record.task_id.clone(),
                    ExecutionSlot {
                        reservation,
                        prepared,
                        node_token,
                        admitted_ms,
                        deadline_ms: admitted_ms
                            .saturating_add(task_store::TASK_DEADLINE_MILLIS as u64),
                        started_ms: None,
                        pending: None,
                        pending_media_published: false,
                    },
                );
                Err(Self::task_table_io_error("任务登记未确认"))
            }
            PublicationStatus::Confirmed => {
                engine.table = self.adopt_confirmed_marker(&engine.table, &publication, &now);
                let Some(final_record) = engine.table.get(&record.task_id).cloned() else {
                    engine.resources.release(reservation);
                    return Err(io_error("任务登记记录丢失"));
                };
                let applied = Self::apply_node_status(
                    &mut document,
                    &final_record,
                    CanvasGenerationStatus::Queued,
                    &now,
                    None,
                    None,
                )?;
                if !applied {
                    engine.table = before;
                    engine.resources.release(reservation);
                    return Err(not_found("目标 image 节点不存在"));
                }
                if final_record.repair_required() {
                    let _ = engine.resources.await_repair(reservation);
                }
                engine.executions.insert(
                    final_record.task_id.clone(),
                    ExecutionSlot {
                        reservation,
                        prepared,
                        node_token,
                        admitted_ms,
                        deadline_ms: admitted_ms
                            .saturating_add(task_store::TASK_DEADLINE_MILLIS as u64),
                        started_ms: None,
                        pending: None,
                        pending_media_published: false,
                    },
                );
                Ok(SubmitImageTaskOutcome {
                    task_id: final_record.task_id.clone(),
                    attempt: final_record.attempt,
                    input_revision: final_record.input_revision.clone(),
                    state: final_record.state,
                })
            }
        }
    }

    /// Authoritative read view. A repair `After` keeps the exact published row
    /// for table publications, while callers see the conservative repair row.
    fn external_record<'a>(engine: &'a TaskEngine, task_id: &str) -> Option<&'a TaskRecord> {
        engine
            .repair_overrides
            .get(task_id)
            .or_else(|| engine.table.get(task_id))
    }

    fn external_snapshot(engine: &TaskEngine, task_id: &str) -> Option<TaskSnapshot> {
        Self::external_record(engine, task_id).map(TaskRecord::snapshot)
    }

    /// U11: one authoritative task snapshot. First-load restart migration may
    /// perform the one durable migration write before answering.
    pub fn get_task(&self, request: GetTaskRequest) -> DesktopResult<GetTaskOutcome> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let record = Self::external_record(&engine, &request.task_id)
            .ok_or_else(|| not_found("任务不存在"))?;
        Ok(GetTaskOutcome {
            task: record.snapshot(),
        })
    }

    pub fn list_node_tasks(&self, request: ListNodeTasksRequest) -> DesktopResult<TaskListOutcome> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let mut tasks: Vec<TaskSnapshot> = engine
            .table
            .records()
            .iter()
            .filter(|record| {
                record.document_id == request.document_id && record.node_id == request.node_id
            })
            .filter_map(|record| Self::external_snapshot(&engine, &record.task_id))
            .collect();
        sort_task_snapshots(&mut tasks);
        Ok(TaskListOutcome { tasks })
    }

    pub fn list_document_tasks(
        &self,
        request: ListDocumentTasksRequest,
    ) -> DesktopResult<TaskListOutcome> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let mut tasks: Vec<TaskSnapshot> = engine
            .table
            .records()
            .iter()
            .filter(|record| record.document_id == request.document_id)
            .filter_map(|record| Self::external_snapshot(&engine, &record.task_id))
            .collect();
        sort_task_snapshots(&mut tasks);
        Ok(TaskListOutcome { tasks })
    }

    /// Record exact facts from a publication. A confirmed business write stores
    /// a `ConfirmedFact`; an `After` candidate stores only a `WarningFact`.
    /// A new fact never inherits confirmation from a different row with the
    /// same taskId.
    fn note_pending_publication(engine: &mut TaskEngine, publication: &Publication) {
        match publication.status() {
            PublicationStatus::Confirmed => {
                let Some(facts) = publication.confirmed_facts(&engine.table) else {
                    return;
                };
                for fact in facts {
                    let task_id = fact.task_id().to_string();
                    let terminal = is_task_terminal(fact.record().state);
                    engine.pending_confirmations.insert(
                        task_id.clone(),
                        PendingConfirmation {
                            fact: PendingFact::Confirmed(fact),
                        },
                    );
                    if terminal {
                        engine.repair_overrides.remove(&task_id);
                    }
                }
            }
            PublicationStatus::PublishedUnknown => {
                for fact in publication.claimed_facts() {
                    let task_id = fact.task_id().to_string();
                    let existing_confirmed = engine.pending_confirmations.get(&task_id).and_then(
                        |pending| match &pending.fact {
                            PendingFact::Confirmed(existing)
                                if existing.record() == fact.record() =>
                            {
                                Some(existing.clone())
                            }
                            _ => None,
                        },
                    );
                    let terminal = is_task_terminal(fact.record().state);
                    let pending = existing_confirmed
                        .map(PendingFact::Confirmed)
                        .unwrap_or(PendingFact::Warning(fact));
                    engine
                        .pending_confirmations
                        .insert(task_id.clone(), PendingConfirmation { fact: pending });
                    if terminal {
                        engine.repair_overrides.remove(&task_id);
                    }
                }
            }
            PublicationStatus::NotPublished => {}
        }
    }

    /// Confirm one exact warning fact against the latest complete table, then
    /// clear only that row's marker. A later task's table write may have changed
    /// the whole file, so the old publication bytes are never replayed.
    fn retry_pending_confirmation(
        &self,
        engine: &mut TaskEngine,
        task_id: &str,
        expected_revision: Option<DocumentRevision>,
        force: bool,
    ) -> DesktopResult<Option<(TaskSnapshot, Option<DocumentRevision>)>> {
        let Some(mut pending) = engine.pending_confirmations.get(task_id).cloned() else {
            return Ok(None);
        };
        let now_ms = self.monotonic_ms();
        if !force
            && engine
                .confirmation_backoff
                .get(task_id)
                .is_some_and(|backoff| !backoff.due(now_ms))
        {
            return Ok(None);
        }
        let latest = match TaskTable::load(self.inner.storage.as_ref()) {
            Ok(table) => table,
            Err(error) => {
                engine
                    .confirmation_backoff
                    .entry(task_id.to_string())
                    .or_insert_with(|| ConfirmationBackoff::new(now_ms))
                    .record_failure(now_ms);
                return Err(error);
            }
        };
        let Some(row) = latest.get(task_id).cloned() else {
            engine.pending_confirmations.remove(task_id);
            engine.repair_overrides.remove(task_id);
            return Ok(None);
        };
        if pending.fact.matches_marker(&row) {
            let table_file = task_store::task_table_file()?;
            if self.inner.storage.confirm_durable(&table_file).is_err() {
                engine
                    .confirmation_backoff
                    .entry(task_id.to_string())
                    .or_insert_with(|| ConfirmationBackoff::new(now_ms))
                    .record_failure(now_ms);
                return Err(Self::task_table_io_error("任务表耐久性未确认"));
            }
            engine.table = latest;
            engine.pending_confirmations.remove(task_id);
            engine.repair_overrides.remove(task_id);
            engine.confirmation_backoff.remove(task_id);
            let revision = if row.state == TaskState::Cancelled {
                self.write_cancel_node(&row, &self.inner.clock.now(), expected_revision)?
            } else {
                None
            };
            return Ok(
                Self::external_snapshot(engine, task_id).map(|snapshot| (snapshot, revision))
            );
        }
        if row != *pending.fact.record() {
            // A later validated publication is authoritative; never loop on a
            // stale candidate. If the row is still an unknown warning the
            // pending proof cannot be safely applied, so surface the conflict.
            if row.durability_warning {
                return Err(Self::task_table_io_error("任务确认候选已被后续写入取代"));
            }
            engine.table = latest;
            engine.pending_confirmations.remove(task_id);
            engine.repair_overrides.remove(task_id);
            let revision = if row.state == TaskState::Cancelled {
                self.write_cancel_node(&row, &self.inner.clock.now(), expected_revision)?
            } else {
                None
            };
            return Ok(
                Self::external_snapshot(engine, task_id).map(|snapshot| (snapshot, revision))
            );
        }

        // Only a warning fact needs the exact latest-row + file/directory
        // confirmation upgrade. A fact already confirmed by a Synced business
        // write stays confirmed.
        let confirmed = match &pending.fact {
            PendingFact::Confirmed(fact) => fact.clone(),
            PendingFact::Warning(warning) => {
                match warning
                    .clone()
                    .confirm(self.inner.storage.as_ref(), &latest)
                {
                    Ok(fact) => {
                        pending.fact = PendingFact::Confirmed(fact.clone());
                        engine.pending_confirmations.insert(
                            task_id.to_string(),
                            PendingConfirmation {
                                fact: pending.fact.clone(),
                            },
                        );
                        fact
                    }
                    Err(error) => {
                        engine
                            .confirmation_backoff
                            .entry(task_id.to_string())
                            .or_insert_with(|| ConfirmationBackoff::new(now_ms))
                            .record_failure(now_ms);
                        return Err(error);
                    }
                }
            }
        };
        let now = self.inner.clock.now();
        let marker = match latest.mark_facts_confirmed(std::slice::from_ref(&confirmed), &now) {
            Ok(marker) => marker,
            Err(error) => {
                engine
                    .confirmation_backoff
                    .entry(task_id.to_string())
                    .or_insert_with(|| ConfirmationBackoff::new(now_ms))
                    .record_failure(now_ms);
                return Err(error);
            }
        };
        let publication = match task_store::publish_marker(
            self.inner.storage.as_ref(),
            &marker,
            std::slice::from_ref(&confirmed),
        ) {
            Ok(publication) => publication,
            Err(error) => {
                engine.pending_confirmations.insert(
                    task_id.to_string(),
                    PendingConfirmation {
                        fact: PendingFact::Confirmed(confirmed.clone()),
                    },
                );
                engine
                    .confirmation_backoff
                    .entry(task_id.to_string())
                    .or_insert_with(|| ConfirmationBackoff::new(now_ms))
                    .record_failure(now_ms);
                return Err(error);
            }
        };
        if publication.status() == PublicationStatus::Confirmed {
            engine.table = marker;
            engine.pending_confirmations.remove(task_id);
            engine.repair_overrides.remove(task_id);
            engine.confirmation_backoff.remove(task_id);
            let revision = if row.state == TaskState::Cancelled {
                self.write_cancel_node(&row, &now, expected_revision)?
            } else {
                None
            };
            return Ok(
                Self::external_snapshot(engine, task_id).map(|snapshot| (snapshot, revision))
            );
        }
        if publication.status() == PublicationStatus::PublishedUnknown {
            // The marker may already be visible; keep the exact confirmed fact
            // so the next attempt can confirm the later warning=false row.
            engine.table = marker;
            engine.pending_confirmations.insert(
                task_id.to_string(),
                PendingConfirmation {
                    fact: PendingFact::Confirmed(confirmed),
                },
            );
            engine
                .confirmation_backoff
                .entry(task_id.to_string())
                .or_insert_with(|| ConfirmationBackoff::new(now_ms))
                .record_failure(now_ms);
            return Err(Self::task_table_io_error("任务标记未确认"));
        }
        engine.pending_confirmations.insert(
            task_id.to_string(),
            PendingConfirmation {
                fact: PendingFact::Confirmed(confirmed),
            },
        );
        engine
            .confirmation_backoff
            .entry(task_id.to_string())
            .or_insert_with(|| ConfirmationBackoff::new(now_ms))
            .record_failure(now_ms);
        Err(Self::task_table_io_error("任务标记未发布"))
    }

    /// U10: cancel is serialized with result commit under `T`. The business
    /// fact and its marker are separate: a confirmed cancellation is
    /// idempotently successful even when the marker write fails.
    pub fn cancel_task(&self, request: CancelTaskRequest) -> DesktopResult<CancelTaskOutcome> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let (outcome, _) = self.cancel_task_locked(&mut engine, &request.task_id, None)?;
        Ok(outcome)
    }

    fn cancel_task_locked(
        &self,
        engine: &mut TaskEngine,
        task_id: &str,
        expected_revision: Option<DocumentRevision>,
    ) -> DesktopResult<(CancelTaskOutcome, Option<DocumentRevision>)> {
        let Some(record) = engine.table.get(task_id).cloned() else {
            return Err(not_found("任务不存在"));
        };
        if is_task_terminal(record.state) {
            // A published terminal fact invalidates any stale repair projection
            // for the same task before U11 or U12 can observe it.
            engine.repair_overrides.remove(task_id);
            if record.state == TaskState::Cancelled && record.durability_warning {
                if !engine.pending_confirmations.contains_key(task_id)
                    && let Some(fact) = WarningFact::of_warning_record(&record)
                {
                    engine.pending_confirmations.insert(
                        task_id.to_string(),
                        PendingConfirmation {
                            fact: PendingFact::Warning(fact),
                        },
                    );
                }
                let confirmed =
                    self.retry_pending_confirmation(engine, task_id, expected_revision, true);
                if let Ok(Some((_snapshot, revision))) = confirmed {
                    engine.release_task(task_id)?;
                    return Ok((
                        CancelTaskOutcome {
                            task_id: task_id.to_string(),
                            state: TaskState::Cancelled,
                        },
                        revision,
                    ));
                }
                if engine
                    .pending_confirmations
                    .get(task_id)
                    .is_some_and(|pending| pending.fact.is_confirmed())
                {
                    // The cancellation business fact is already Synced. A
                    // continuing marker failure remains pending maintenance; it
                    // cannot turn the idempotent cancel into an IO_ERROR.
                    let revision = self.write_cancel_node(
                        &record,
                        &self.inner.clock.now(),
                        expected_revision,
                    )?;
                    engine.release_task(task_id)?;
                    return Ok((
                        CancelTaskOutcome {
                            task_id: task_id.to_string(),
                            state: TaskState::Cancelled,
                        },
                        revision,
                    ));
                }
                return Err(Self::task_table_io_error("取消仍未确认"));
            }
            return Ok((
                CancelTaskOutcome {
                    task_id: task_id.to_string(),
                    state: record.state,
                },
                if record.state == TaskState::Cancelled {
                    self.write_cancel_node(&record, &self.inner.clock.now(), expected_revision)?
                } else {
                    None
                },
            ));
        }

        let now = self.inner.clock.now();
        let before = engine.table.clone();
        let mut cancelled = record.changed(&now)?;
        cancelled.state = TaskState::Cancelled;
        cancelled.durability_warning = true;
        cancelled.error_code = None;
        cancelled.error_detail = None;
        engine.table.replace_record(cancelled.clone())?;
        let publication = match task_store::publish_business(
            self.inner.storage.as_ref(),
            &engine.table,
            &[RecordClaim::of(&cancelled)],
        ) {
            Ok(publication) => publication,
            Err(error) => {
                engine.table = before;
                return Err(error);
            }
        };
        match publication.status() {
            PublicationStatus::NotPublished => {
                engine.table = before;
                Err(Self::task_table_io_error("取消未发布"))
            }
            PublicationStatus::PublishedUnknown => {
                Self::note_pending_publication(engine, &publication);
                engine.release_task(task_id)?;
                Err(Self::task_table_io_error("取消未确认"))
            }
            PublicationStatus::Confirmed => {
                Self::note_pending_publication(engine, &publication);
                // The confirmed business fact may update the node before marker
                // maintenance; a marker failure must not leave the node in a
                // generating state after close/cancel.
                let revision = self.write_cancel_node(&cancelled, &now, expected_revision)?;
                let _ = self.retry_pending_confirmation(engine, task_id, None, true);
                engine.release_task(task_id)?;
                Ok((
                    CancelTaskOutcome {
                        task_id: task_id.to_string(),
                        state: TaskState::Cancelled,
                    },
                    revision,
                ))
            }
        }
    }

    fn write_cancel_node(
        &self,
        record: &TaskRecord,
        now: &str,
        expected_revision: Option<DocumentRevision>,
    ) -> DesktopResult<Option<DocumentRevision>> {
        let Ok(session) = self.get_session(&record.document_id) else {
            return Ok(None);
        };
        let mut document = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(expected) = expected_revision
            && document.revision != expected
        {
            return Err(revision_conflict(expected, document.revision));
        }
        let Some(node) = document
            .document
            .nodes
            .iter()
            .find(|node| node.id == record.node_id)
        else {
            return Ok(Some(document.revision));
        };
        if node.node_type != CanvasNodeType::Image
            || node.generation_batch_id.as_deref() != Some(record.task_id.as_str())
        {
            // Do not touch a different incarnation that reused this public id.
            return Ok(Some(document.revision));
        }
        if node.generation_status == Some(CanvasGenerationStatus::Failed)
            && node.generation_error.as_deref() == Some("已取消")
        {
            return Ok(Some(document.revision));
        }
        let _ = Self::apply_node_status(
            &mut document,
            record,
            CanvasGenerationStatus::Failed,
            now,
            None,
            Some("已取消"),
        );
        Ok(Some(document.revision))
    }

    /// U12: only a queued registration whose warning is still true and whose
    /// execution permission is not granted is repairable. The candidate keeps
    /// the original task/attempt/deadline and grants exactly one execution
    /// permission; a confirmed fact then clears its warning via a marker.
    pub fn repair_task_registration(
        &self,
        request: RepairTaskRegistrationRequest,
    ) -> DesktopResult<RepairTaskRegistrationOutcome> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let Some(record) = engine.table.get(&request.task_id).cloned() else {
            return Err(not_found("任务不存在"));
        };
        // The authoritative table row always wins over a stale repair overlay.
        // Once cancelled/succeeded/failed/interrupted, U12 must not resurrect
        // the old queued repair projection or write a queued node.
        if is_task_terminal(record.state) {
            engine.repair_overrides.remove(&request.task_id);
            return Ok(RepairTaskRegistrationOutcome {
                task_id: request.task_id,
                state: record.state,
                execution_started: record.execution_started,
                durability_warning: record.durability_warning,
                repaired: false,
            });
        }
        let external = engine
            .repair_overrides
            .get(&request.task_id)
            .cloned()
            .unwrap_or_else(|| record.clone());
        if !external.repair_required() {
            return Ok(RepairTaskRegistrationOutcome {
                task_id: request.task_id,
                state: external.state,
                execution_started: external.execution_started,
                durability_warning: external.durability_warning,
                repaired: false,
            });
        }

        // An After repair candidate already lives on disk. Do not write another
        // business version: confirm that exact latest row and clear its marker.
        if engine.repair_overrides.contains_key(&request.task_id)
            || engine.pending_confirmations.contains_key(&request.task_id)
        {
            if !engine.pending_confirmations.contains_key(&request.task_id)
                && let Some(fact) = WarningFact::of_warning_record(&record)
            {
                engine.pending_confirmations.insert(
                    request.task_id.clone(),
                    PendingConfirmation {
                        fact: PendingFact::Warning(fact),
                    },
                );
            }
            let node_token = engine
                .executions
                .get(&request.task_id)
                .map(|slot| slot.node_token);
            match self.retry_pending_confirmation(&mut engine, &request.task_id, None, true) {
                Ok(Some(_)) => {
                    if let Some(reservation) = engine
                        .executions
                        .get(&request.task_id)
                        .map(|slot| slot.reservation)
                    {
                        let _ = engine.resources.resume_from_repair(reservation);
                    }
                    if let Some(record) = engine.table.get(&request.task_id).cloned() {
                        self.mark_repair_node_queued(&record, &self.inner.clock.now(), node_token);
                    }
                    return Self::repair_outcome(&engine, &request.task_id, true);
                }
                Ok(None) | Err(_)
                    if engine
                        .pending_confirmations
                        .get(&request.task_id)
                        .is_some_and(|pending| pending.fact.is_confirmed()) =>
                {
                    // The repair business fact is confirmed; only marker
                    // maintenance is still pending. Keep the conservative
                    // executionStarted=false repair view.
                    return Self::repair_outcome(&engine, &request.task_id, true);
                }
                Ok(None) => return Err(Self::task_table_io_error("任务修复仍未确认")),
                Err(error) => return Err(error),
            }
        }

        let now = self.inner.clock.now();
        let before = engine.table.clone();
        let mut repaired = record.changed(&now)?;
        repaired.execution_started = true;
        repaired.durability_warning = true;
        engine.table.replace_record(repaired.clone())?;
        let publication = match task_store::publish_business(
            self.inner.storage.as_ref(),
            &engine.table,
            &[RecordClaim::of(&repaired)],
        ) {
            Ok(publication) => publication,
            Err(error) => {
                engine.table = before;
                return Err(error);
            }
        };
        match publication.status() {
            PublicationStatus::NotPublished => {
                engine.table = before;
                Err(Self::task_table_io_error("任务修复未发布"))
            }
            PublicationStatus::PublishedUnknown => {
                // The on-disk row may already carry started=true. Keep the
                // exact candidate publishable and expose the conservative
                // started=false repair view until the next explicit repair.
                Self::note_pending_publication(&mut engine, &publication);
                let mut reverted = repaired.clone();
                reverted.execution_started = false;
                engine
                    .repair_overrides
                    .insert(request.task_id.clone(), reverted);
                Err(Self::task_table_io_error("任务修复未确认"))
            }
            PublicationStatus::Confirmed => {
                Self::note_pending_publication(&mut engine, &publication);
                let node_token = engine
                    .executions
                    .get(&request.task_id)
                    .map(|slot| slot.node_token);
                match self.retry_pending_confirmation(&mut engine, &request.task_id, None, true) {
                    Ok(Some(_)) => {
                        if let Some(reservation) = engine
                            .executions
                            .get(&request.task_id)
                            .map(|slot| slot.reservation)
                        {
                            let _ = engine.resources.resume_from_repair(reservation);
                        }
                        if let Some(record) = engine.table.get(&request.task_id).cloned() {
                            self.mark_repair_node_queued(
                                &record,
                                &self.inner.clock.now(),
                                node_token,
                            );
                        }
                        Self::repair_outcome(&engine, &request.task_id, true)
                    }
                    Ok(None) | Err(_)
                        if engine
                            .pending_confirmations
                            .get(&request.task_id)
                            .is_some_and(|pending| pending.fact.is_confirmed()) =>
                    {
                        let mut reverted = repaired;
                        reverted.execution_started = false;
                        engine
                            .repair_overrides
                            .insert(request.task_id.clone(), reverted);
                        Self::repair_outcome(&engine, &request.task_id, true)
                    }
                    Ok(None) => Err(Self::task_table_io_error("任务修复仍未确认")),
                    Err(error) => Err(error),
                }
            }
        }
    }

    fn mark_repair_node_queued(&self, record: &TaskRecord, now: &str, node_token: Option<u64>) {
        // A repair callback still belongs to the execution slot's original node
        // incarnation. Take the document lock first, then read the node token
        // under it (D -> token, never token -> D), so a public graph operation
        // cannot delete/recreate the image between the token check and the
        // queued write. Without a matching token, never stamp batchId/queued on
        // a deleted-and-recreated node.
        let Ok(session) = self.get_session(&record.document_id) else {
            return;
        };
        let mut document = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(node_token) = node_token else {
            return;
        };
        if self.node_lifecycle_token(&record.document_id, &record.node_id) != node_token {
            return;
        }
        let Some(node) = document
            .document
            .nodes
            .iter()
            .find(|node| node.id == record.node_id && node.node_type == CanvasNodeType::Image)
        else {
            return;
        };
        if let Some(batch_id) = node.generation_batch_id.as_deref()
            && batch_id != record.task_id
        {
            return;
        }
        if node.generation_batch_id.as_deref() == Some(record.task_id.as_str())
            && node.generation_status == Some(CanvasGenerationStatus::Queued)
        {
            return;
        }
        let _ = Self::apply_node_status(
            &mut document,
            record,
            CanvasGenerationStatus::Queued,
            now,
            None,
            None,
        );
    }

    fn repair_outcome(
        engine: &TaskEngine,
        task_id: &str,
        repaired: bool,
    ) -> DesktopResult<RepairTaskRegistrationOutcome> {
        let record =
            Self::external_record(engine, task_id).ok_or_else(|| io_error("任务修复记录丢失"))?;
        Ok(RepairTaskRegistrationOutcome {
            task_id: record.task_id.clone(),
            state: record.state,
            execution_started: record.execution_started,
            durability_warning: record.durability_warning,
            repaired,
        })
    }

    /// T2 explicit driver: at most four tasks, at most one phase per task, and
    /// at most one task-table business publication per call. Start/produce/
    /// commit are separate calls so cancellation can interleave.
    pub fn advance_tasks(&self) -> DesktopResult<Vec<TaskSnapshot>> {
        let mut changed = Vec::new();
        let mut processed = BTreeSet::new();
        let mut confirmation_attempted = false;
        let mut first_confirmation_error = None;
        for _ in 0..4 {
            let now_ms = self.monotonic_ms();
            let action = {
                let mut engine = self.tasks();
                self.ensure_tasks_loaded(&mut engine)?;
                #[cfg(test)]
                engine.drain_transport_retired()?;
                self.next_advance_action(&mut engine, now_ms, &processed, !confirmation_attempted)
            };
            let Some(action) = action else {
                break;
            };
            let task_id = match &action {
                AdvanceAction::Start(id)
                | AdvanceAction::Produce(id)
                | AdvanceAction::Commit(id)
                | AdvanceAction::Timeout(id)
                | AdvanceAction::Confirm(id) => id.clone(),
                #[cfg(test)]
                AdvanceAction::Transport(id) => id.clone(),
            };
            if !processed.insert(task_id.clone()) {
                break;
            }
            let mut wrote_business = false;
            match action {
                AdvanceAction::Start(id) => {
                    if let Some(snapshot) = self.advance_start(&id)? {
                        changed.push(snapshot);
                        wrote_business = true;
                    }
                }
                AdvanceAction::Produce(id) => self.advance_produce(&id)?,
                #[cfg(test)]
                AdvanceAction::Transport(id) => self.advance_transport(&id)?,
                AdvanceAction::Commit(id) => {
                    if let Some(snapshot) = self.advance_commit(&id)? {
                        changed.push(snapshot);
                        wrote_business = true;
                    }
                }
                AdvanceAction::Timeout(id) => {
                    if let Some(snapshot) = self.advance_timeout(&id)? {
                        changed.push(snapshot);
                        wrote_business = true;
                    }
                }
                AdvanceAction::Confirm(id) => {
                    confirmation_attempted = true;
                    match self.advance_confirm(&id) {
                        Ok(Some(snapshot)) => changed.push(snapshot),
                        Ok(None) => {}
                        Err(error) => {
                            // Keep this advance's remaining budget for runnable
                            // tasks, but never turn a real maintenance failure
                            // into Ok([]). The first error is returned after the
                            // other allowed actions finish.
                            if first_confirmation_error.is_none() {
                                first_confirmation_error = Some(error);
                            }
                        }
                    }
                }
            }
            if wrote_business {
                // The complete-table DURABLE write is the bounded resource.
                // Other tasks keep their turn for the next explicit advance.
                break;
            }
        }
        #[cfg(test)]
        {
            let mut engine = self.tasks();
            engine.drain_transport_retired()?;
        }
        if let Some(error) = first_confirmation_error {
            return Err(error);
        }
        Ok(changed)
    }

    fn queued_target_is_valid(&self, record: &TaskRecord, slot: &ExecutionSlot) -> bool {
        if self.node_lifecycle_token(&record.document_id, &record.node_id) != slot.node_token {
            return false;
        }
        let Ok(session) = self.get_session(&record.document_id) else {
            return false;
        };
        let document = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::node_is_generation_target(&document, record, CanvasGenerationStatus::Queued)
    }

    fn next_advance_action(
        &self,
        engine: &mut TaskEngine,
        now_ms: u64,
        processed: &BTreeSet<String>,
        allow_confirmation: bool,
    ) -> Option<AdvanceAction> {
        let mut records = engine.table.records().to_vec();
        records.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.task_id.cmp(&right.task_id))
        });
        let mock = engine.mock().cloned();
        for record in &records {
            if processed.contains(&record.task_id) {
                continue;
            }
            if record.durability_warning
                && record.state != TaskState::Queued
                && engine.pending_confirmations.contains_key(&record.task_id)
            {
                let due = engine
                    .confirmation_backoff
                    .get(&record.task_id)
                    .is_none_or(|backoff| backoff.due(now_ms));
                if due && allow_confirmation {
                    return Some(AdvanceAction::Confirm(record.task_id.clone()));
                }
                // A not-yet-due confirmation, or one beyond this call's single
                // confirmation budget, must not starve later runnable tasks.
                // Skip it and keep scanning for a legal Start/Produce/Commit.
                continue;
            }
            let Some(slot) = engine.executions.get(&record.task_id) else {
                continue;
            };
            if slot.pending.is_some() {
                return Some(AdvanceAction::Commit(record.task_id.clone()));
            }
            if record.state == TaskState::Queued {
                if now_ms >= slot.deadline_ms {
                    return Some(AdvanceAction::Timeout(record.task_id.clone()));
                }
                if !record.durability_warning && !record.repair_required() {
                    if !self.queued_target_is_valid(record, slot) {
                        // A stale queued row must not consume one of the four
                        // per-advance action slots and starve later runnable
                        // tasks. It remains visible for timeout/repair/cancel.
                        continue;
                    }
                    return Some(AdvanceAction::Start(record.task_id.clone()));
                }
            }
            if record.state == TaskState::Running {
                let deadline_ms = slot.deadline_ms;
                #[cfg(test)]
                if engine.transport.is_some() {
                    let task_id = record.task_id.clone();
                    let transport = engine.transport.clone().expect("checked above");
                    let state = engine.transports.entry(task_id.clone()).or_default();
                    if !state.started || state.expired || state.completion.is_some() {
                        return Some(AdvanceAction::Transport(task_id));
                    }
                    match transport.poll(&task_id, now_ms) {
                        TransportPoll::Pending => {
                            if now_ms >= deadline_ms {
                                state.expired = true;
                                return Some(AdvanceAction::Transport(task_id));
                            }
                            // Pending has no result: skip it so it cannot eat
                            // one of the four action slots every call.
                            continue;
                        }
                        TransportPoll::Completed(completion) => {
                            state.completion = Some(completion);
                            return Some(AdvanceAction::Transport(task_id));
                        }
                        TransportPoll::Expired => {
                            state.expired = true;
                            return Some(AdvanceAction::Transport(task_id));
                        }
                    }
                }
                let started = slot.started_ms?;
                let elapsed = now_ms.saturating_sub(started);
                let due = now_ms >= deadline_ms
                    || mock.as_ref().is_some_and(|backend| {
                        backend.due(elapsed)
                            && !matches!(
                                backend.outcome(),
                                crate::task_engine::MockOutcome::WaitForDeadline
                            )
                    });
                if due {
                    return Some(AdvanceAction::Produce(record.task_id.clone()));
                }
            }
        }
        None
    }

    fn node_is_generation_target(
        document: &DocumentState,
        record: &TaskRecord,
        status: CanvasGenerationStatus,
    ) -> bool {
        document.document.nodes.iter().any(|node| {
            node.id == record.node_id
                && node.node_type == CanvasNodeType::Image
                && node.generation_batch_id.as_deref() == Some(record.task_id.as_str())
                && node.generation_batch_index == Some(record.batch_index)
                && node.generation_status == Some(status)
        })
    }

    fn advance_start(&self, task_id: &str) -> DesktopResult<Option<TaskSnapshot>> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let Some(task) = engine.table.get(task_id).cloned() else {
            return Ok(None);
        };
        let Some(mut slot) = engine.executions.remove(task_id) else {
            return Ok(None);
        };
        // Hold D across the running publication so deletion/recreation cannot
        // slip between the ownership check and the published transition.
        let session = match self.get_session(&task.document_id) {
            Ok(session) => session,
            Err(_) => {
                engine.executions.insert(task_id.to_string(), slot);
                return Ok(None);
            }
        };
        let mut document = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.node_lifecycle_token(&task.document_id, &task.node_id) != slot.node_token {
            engine.executions.insert(task_id.to_string(), slot);
            return Ok(None);
        }
        if !Self::node_is_generation_target(&document, &task, CanvasGenerationStatus::Queued) {
            engine.executions.insert(task_id.to_string(), slot);
            return Ok(None);
        }
        match engine.resources.try_begin_running(slot.reservation) {
            Ok(true) => {}
            Ok(false) => {
                engine.executions.insert(task_id.to_string(), slot);
                return Ok(None);
            }
            Err(error) => {
                engine.executions.insert(task_id.to_string(), slot);
                return Err(error);
            }
        }
        let now = self.inner.clock.now();
        let now_ms = self.monotonic_ms();
        let mut running = task.changed(&now)?;
        running.state = TaskState::Running;
        running.execution_started = true;
        running.durability_warning = false;
        running.error_code = None;
        running.error_detail = None;
        let before = engine.table.clone();
        if let Err(error) = engine.table.replace_record(running.clone()) {
            let _ = engine.resources.abort_running(slot.reservation);
            engine.executions.insert(task_id.to_string(), slot);
            return Err(error);
        }
        let publication = match task_store::publish_business(
            self.inner.storage.as_ref(),
            &engine.table,
            &[RecordClaim::of(&running)],
        ) {
            Ok(publication) => publication,
            Err(error) => {
                engine.table = before;
                let _ = engine.resources.abort_running(slot.reservation);
                engine.executions.insert(task_id.to_string(), slot);
                return Err(error);
            }
        };
        if publication.status() == PublicationStatus::NotPublished {
            engine.table = before;
            let _ = engine.resources.abort_running(slot.reservation);
            engine.executions.insert(task_id.to_string(), slot);
            return Err(Self::task_table_io_error("任务启动未发布"));
        }
        let applied = Self::apply_node_status(
            &mut document,
            &running,
            CanvasGenerationStatus::Generating,
            &now,
            None,
            None,
        )?;
        if !applied {
            engine.table = before;
            let _ = engine.resources.abort_running(slot.reservation);
            engine.executions.insert(task_id.to_string(), slot);
            return Ok(None);
        }
        slot.started_ms = Some(now_ms);
        engine.executions.insert(task_id.to_string(), slot);
        Ok(engine.table.get(task_id).map(TaskRecord::snapshot))
    }

    #[cfg(test)]
    fn advance_transport(&self, task_id: &str) -> DesktopResult<()> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let Some(task) = engine.table.get(task_id).cloned() else {
            return Ok(());
        };
        let Some(mut slot) = engine.executions.remove(task_id) else {
            return Ok(());
        };
        let now_ms = self.monotonic_ms();
        let Some(transport) = engine.transport.clone() else {
            engine.executions.insert(task_id.to_string(), slot);
            return Ok(());
        };
        let mut state = engine.transports.remove(task_id).unwrap_or_default();

        if !state.started {
            if now_ms >= slot.deadline_ms {
                if let Err(error) = engine.resources.produce_pending_result(slot.reservation, 0) {
                    engine.executions.insert(task_id.to_string(), slot);
                    return Err(error);
                }
                slot.pending = Some(PendingResult::Failure(transport_timeout_error()));
                engine.executions.insert(task_id.to_string(), slot);
                return Ok(());
            }
            let lease = match engine
                .resources
                .reserve_receive(slot.reservation, TRANSPORT_RECEIVE_BYTES)
            {
                Ok(lease) => lease,
                Err(error) => {
                    engine.executions.insert(task_id.to_string(), slot);
                    return Err(error);
                }
            };
            let job = TransportJob::new(
                task.task_id.clone(),
                task.document_id.clone(),
                task.node_id.clone(),
                task.batch_index,
                task.attempt,
                task.input_revision.clone(),
                slot.node_token,
                slot.deadline_ms,
                self.inner.clock.clone(),
                lease,
                slot.prepared.clone(),
            );
            return match transport.start(job) {
                Ok(()) => {
                    state.started = true;
                    engine.transports.insert(task_id.to_string(), state);
                    engine.executions.insert(task_id.to_string(), slot);
                    Ok(())
                }
                Err(failure) => {
                    let (job, error) = failure.into_parts();
                    let lease_result = engine.resources.cancel_receive(job.lease());
                    engine.executions.insert(task_id.to_string(), slot);
                    lease_result?;
                    Err(error)
                }
            };
        }

        let mut completion = state.completion.take();
        if completion.is_none() && !state.expired {
            match transport.poll(task_id, now_ms) {
                TransportPoll::Pending => {}
                TransportPoll::Completed(found) => completion = Some(found),
                TransportPoll::Expired => state.expired = true,
            }
        }

        if let Some(completion) = completion {
            if !Self::transport_completion_matches(&completion, &task, &slot) {
                transport.cancel(task_id);
                engine.transports.insert(task_id.to_string(), state);
                engine.executions.insert(task_id.to_string(), slot);
                return Err(io_error("transport 完成身份不匹配"));
            }
            let expired = completion.finished_ms() >= slot.deadline_ms;
            // Charge the capacity the pending result will actually retain, not
            // just `len()`. The HTTP reader allocates its body against the same
            // lease, so a malicious transport cannot keep a larger buffer than
            // the reservation without being rejected here.
            let (retained_bytes, valid_success) = if expired {
                (0, false)
            } else {
                match completion.outcome() {
                    TransportOutcome::Success(bytes)
                        if bytes.len() as u64 <= media::MAX_IMAGE_BYTES
                            && media::probe_bytes(
                                "00000000-0000-4000-8000-000000000000.png",
                                bytes,
                            )
                            .is_ok() =>
                    {
                        (bytes.capacity() as u64, true)
                    }
                    TransportOutcome::Success(_) => (0, false),
                    TransportOutcome::Failure(_) => (0, false),
                }
            };
            if retained_bytes > completion.lease().bytes() {
                engine.transports.insert(task_id.to_string(), state);
                engine.executions.insert(task_id.to_string(), slot);
                return Err(io_error("transport 结果保留容量超过接收预算"));
            }
            if let Err(error) = engine
                .resources
                .finish_receive(completion.lease(), retained_bytes)
            {
                engine.transports.insert(task_id.to_string(), state);
                engine.executions.insert(task_id.to_string(), slot);
                return Err(error);
            }
            let (_job, _finished, outcome) = completion.into_parts();
            slot.pending = Some(if expired {
                PendingResult::Failure(transport_timeout_error())
            } else {
                match outcome {
                    TransportOutcome::Success(bytes) if valid_success => PendingResult::Success {
                        file_name: format!("{}.png", Uuid::new_v4()),
                        bytes,
                    },
                    TransportOutcome::Success(_) => PendingResult::Failure(DesktopError::new(
                        ErrorCode::ProviderInvalidResponse,
                        None,
                        "任务结果图片无效",
                    )),
                    TransportOutcome::Failure(error) => PendingResult::Failure(error),
                }
            });
            engine.transports.insert(task_id.to_string(), state);
            engine.executions.insert(task_id.to_string(), slot);
            return Ok(());
        }

        if state.expired || now_ms >= slot.deadline_ms {
            transport.cancel(task_id);
            state.expired = true;
            if let Err(error) = engine.resources.produce_pending_result(slot.reservation, 0) {
                engine.executions.insert(task_id.to_string(), slot);
                return Err(error);
            }
            slot.pending = Some(PendingResult::Failure(transport_timeout_error()));
            engine.transports.insert(task_id.to_string(), state);
            engine.executions.insert(task_id.to_string(), slot);
            return Ok(());
        }

        engine.transports.insert(task_id.to_string(), state);
        engine.executions.insert(task_id.to_string(), slot);
        Ok(())
    }

    #[cfg(test)]
    fn transport_completion_matches(
        completion: &TransportCompletion,
        task: &TaskRecord,
        slot: &ExecutionSlot,
    ) -> bool {
        completion.task_id() == task.task_id
            && completion.document_id() == task.document_id
            && completion.node_id() == task.node_id
            && completion.batch_index() == task.batch_index
            && completion.attempt() == task.attempt
            && completion.input_revision() == task.input_revision
            && completion.node_token() == slot.node_token
    }

    fn advance_produce(&self, task_id: &str) -> DesktopResult<()> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        if engine.table.get(task_id).is_none() {
            return Ok(());
        }
        let Some(mut slot) = engine.executions.remove(task_id) else {
            return Ok(());
        };
        let now_ms = self.monotonic_ms();
        let started = slot.started_ms.unwrap_or(now_ms);
        let elapsed = now_ms.saturating_sub(started);
        enum Produced {
            Success,
            Failure(DesktopError),
        }
        let produced = if now_ms >= slot.deadline_ms {
            Produced::Failure(DesktopError::new(
                ErrorCode::ProviderTimeout,
                None,
                "任务执行超时",
            ))
        } else {
            let Some(mock) = engine.mock() else {
                engine.executions.insert(task_id.to_string(), slot);
                return Ok(());
            };
            if !mock.due(elapsed) {
                engine.executions.insert(task_id.to_string(), slot);
                return Ok(());
            }
            match mock.outcome() {
                crate::task_engine::MockOutcome::WaitForDeadline => {
                    engine.executions.insert(task_id.to_string(), slot);
                    return Ok(());
                }
                crate::task_engine::MockOutcome::Failure(error) => Produced::Failure(error),
                crate::task_engine::MockOutcome::Success => Produced::Success,
            }
        };
        // Reserve the result budget before allocating the success bytes. A
        // ledger refusal must leave the slot in place for a later retry.
        let result_bytes = match &produced {
            Produced::Success => mock_png().len() as u64,
            Produced::Failure(_) => 0,
        };
        if let Err(error) = engine
            .resources
            .produce_pending_result(slot.reservation, result_bytes)
        {
            engine.executions.insert(task_id.to_string(), slot);
            return Err(error);
        }
        slot.pending = Some(match produced {
            Produced::Success => PendingResult::Success {
                file_name: format!("{}.png", Uuid::new_v4()),
                bytes: mock_png().to_vec(),
            },
            Produced::Failure(error) => PendingResult::Failure(error),
        });
        engine.executions.insert(task_id.to_string(), slot);
        Ok(())
    }

    fn advance_timeout(&self, task_id: &str) -> DesktopResult<Option<TaskSnapshot>> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let Some(task) = engine.table.get(task_id).cloned() else {
            return Ok(None);
        };
        if task.state != TaskState::Queued {
            return Ok(None);
        }
        let Some(slot) = engine.executions.remove(task_id) else {
            return Ok(None);
        };
        let now = self.inner.clock.now();
        let session = match self.get_session(&task.document_id) {
            Ok(session) => session,
            Err(_) => {
                engine.executions.insert(task_id.to_string(), slot);
                return Ok(None);
            }
        };
        let mut document = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let node_authorized = self.node_lifecycle_token(&task.document_id, &task.node_id)
            == slot.node_token
            && Self::node_is_generation_target(&document, &task, CanvasGenerationStatus::Queued);
        let node_before = document
            .document
            .nodes
            .iter()
            .find(|node| node.id == task.node_id)
            .cloned();
        let revision_before = document.revision;
        let needs_save_before = document.needs_save;
        let mut node_changed = false;
        if node_authorized {
            node_changed = Self::apply_node_status(
                &mut document,
                &task,
                CanvasGenerationStatus::Failed,
                &now,
                None,
                Some("任务执行超时"),
            )?;
            if !node_changed {
                engine.executions.insert(task_id.to_string(), slot);
                return Ok(None);
            }
        }
        let mut terminal = task.changed(&now)?;
        terminal.state = TaskState::Failed;
        terminal.durability_warning = true;
        terminal.execution_started = false;
        terminal.error_code = Some(ErrorCode::ProviderTimeout.as_str().to_string());
        terminal.error_detail = None;
        let before = engine.table.clone();
        engine.table.replace_record(terminal.clone())?;
        let publication = match task_store::publish_business(
            self.inner.storage.as_ref(),
            &engine.table,
            &[RecordClaim::of(&terminal)],
        ) {
            Ok(publication) => publication,
            Err(error) => {
                engine.table = before;
                if node_changed {
                    Self::rollback_node(
                        &mut document,
                        &task.node_id,
                        node_before,
                        revision_before,
                        needs_save_before,
                    );
                }
                engine.executions.insert(task_id.to_string(), slot);
                return Err(error);
            }
        };
        if publication.status() == PublicationStatus::NotPublished {
            engine.table = before;
            if node_changed {
                Self::rollback_node(
                    &mut document,
                    &task.node_id,
                    node_before,
                    revision_before,
                    needs_save_before,
                );
            }
            engine.executions.insert(task_id.to_string(), slot);
            return Err(Self::task_table_io_error("任务超时终态未发布"));
        }
        if publication.status() == PublicationStatus::PublishedUnknown {
            Self::note_pending_publication(&mut engine, &publication);
        } else {
            Self::note_pending_publication(&mut engine, &publication);
            let _ = self.retry_pending_confirmation(&mut engine, task_id, None, true);
        }
        engine.resources.release(slot.reservation);
        Ok(Self::external_snapshot(&engine, task_id))
    }

    /// Drop the commit-local response buffer and prepared-media slot while the
    /// caller still holds T, then retire the reservation. Dropping them after
    /// the engine guard would unlock T first and let another admission observe
    /// freed accounting while the old media is still alive.
    fn retire_after_local_drop(
        engine: &mut TaskEngine,
        task_id: &str,
        slot: ExecutionSlot,
        pending: PendingResult,
    ) -> DesktopResult<()> {
        let reservation = slot.reservation;
        drop(pending);
        drop(slot);
        engine.retire_reservation(task_id, reservation)
    }

    fn advance_commit(&self, task_id: &str) -> DesktopResult<Option<TaskSnapshot>> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let Some(task) = engine.table.get(task_id).cloned() else {
            return Ok(None);
        };
        let Some(mut slot) = engine.executions.remove(task_id) else {
            return Ok(None);
        };
        let Some(pending) = slot.pending.take() else {
            engine.executions.insert(task_id.to_string(), slot);
            return Ok(None);
        };
        if task.state != TaskState::Running {
            Self::retire_after_local_drop(&mut engine, task_id, slot, pending)?;
            return Ok(None);
        }
        let mut media_published = slot.pending_media_published;
        drop(engine);

        let pending = match pending {
            PendingResult::Failure(error) => PendingResult::Failure(error),
            PendingResult::Success { file_name, bytes } if media_published => {
                PendingResult::Success { file_name, bytes }
            }
            PendingResult::Success { file_name, bytes } => {
                match ManagedFile::new(ManagedDirectory::Images, &file_name) {
                    Err(_) => PendingResult::Failure(invalid_input("任务结果文件名无效")),
                    Ok(file) => {
                        match self
                            .inner
                            .storage
                            .write_new(&file, &bytes, WritePolicy::DURABLE)
                        {
                            Ok(()) => {
                                media_published = true;
                                PendingResult::Success { file_name, bytes }
                            }
                            Err(error) => {
                                let storage_error = if error.target_replaced() {
                                    Self::task_table_io_error("任务结果媒体已发布但未确认")
                                } else {
                                    Self::task_table_io_error("任务结果媒体写入失败")
                                };
                                PendingResult::Failure(storage_error)
                            }
                        }
                    }
                }
            }
        };

        let mut engine = self.tasks();
        if let Err(error) = self.ensure_tasks_loaded(&mut engine) {
            slot.pending = Some(pending);
            slot.pending_media_published = media_published;
            engine.executions.insert(task_id.to_string(), slot);
            return Err(error);
        }
        let Some(current) = engine.table.get(task_id).cloned() else {
            Self::retire_after_local_drop(&mut engine, task_id, slot, pending)?;
            return Ok(None);
        };
        if current.state != TaskState::Running
            || current.attempt != task.attempt
            || current.input_revision != task.input_revision
        {
            Self::retire_after_local_drop(&mut engine, task_id, slot, pending)?;
            return Ok(None);
        }
        let now = self.inner.clock.now();
        let (success_file, terminal_error) = match &pending {
            PendingResult::Success { file_name, .. } if media_published => {
                (Some(file_name.clone()), None)
            }
            PendingResult::Success { .. } => {
                (None, Some(Self::task_table_io_error("任务结果媒体不可用")))
            }
            PendingResult::Failure(error) => (None, Some(error.clone())),
        };
        let session = match self.get_session(&current.document_id) {
            Ok(session) => session,
            Err(_) => {
                Self::retire_after_local_drop(&mut engine, task_id, slot, pending)?;
                return Ok(None);
            }
        };
        let mut document = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let node_authorized = self.node_lifecycle_token(&current.document_id, &current.node_id)
            == slot.node_token
            && Self::node_is_generation_target(
                &document,
                &current,
                CanvasGenerationStatus::Generating,
            );
        let node_before = document
            .document
            .nodes
            .iter()
            .find(|node| node.id == current.node_id)
            .cloned();
        let revision_before = document.revision;
        let needs_save_before = document.needs_save;
        let mut node_changed = false;
        let terminal_error = if !node_authorized {
            // A deleted-and-recreated node is a new incarnation. The old result
            // must not attach to it; terminalize the task without touching the
            // new node.
            Some(DesktopError::new(
                ErrorCode::IoError,
                None,
                "目标节点已变化，结果已丢弃",
            ))
        } else {
            terminal_error
        };
        if node_authorized {
            let message = terminal_error
                .as_ref()
                .map(|error| error.message().to_string());
            node_changed = Self::apply_node_status(
                &mut document,
                &current,
                if terminal_error.is_none() {
                    CanvasGenerationStatus::Succeeded
                } else {
                    CanvasGenerationStatus::Failed
                },
                &now,
                success_file.as_deref(),
                message.as_deref(),
            )?;
            if !node_changed {
                slot.pending = Some(pending);
                slot.pending_media_published = media_published;
                engine.executions.insert(task_id.to_string(), slot);
                return Ok(None);
            }
        }
        let mut terminal = current.changed(&now)?;
        terminal.execution_started = true;
        terminal.durability_warning = true;
        if let Some(error) = &terminal_error {
            terminal.state = TaskState::Failed;
            terminal.error_code = Some(error.code().as_str().to_string());
            terminal.error_detail = error.detail().map(|detail| detail.as_str().to_string());
        } else {
            terminal.state = TaskState::Succeeded;
            terminal.error_code = None;
            terminal.error_detail = None;
        }
        let table_before = engine.table.clone();
        if let Err(error) = engine.table.replace_record(terminal.clone()) {
            if node_changed {
                Self::rollback_node(
                    &mut document,
                    &current.node_id,
                    node_before,
                    revision_before,
                    needs_save_before,
                );
            }
            slot.pending = Some(pending);
            slot.pending_media_published = media_published;
            engine.executions.insert(task_id.to_string(), slot);
            return Err(error);
        }
        let publication = match task_store::publish_business(
            self.inner.storage.as_ref(),
            &engine.table,
            &[RecordClaim::of(&terminal)],
        ) {
            Ok(publication) => publication,
            Err(error) => {
                engine.table = table_before;
                if node_changed {
                    Self::rollback_node(
                        &mut document,
                        &current.node_id,
                        node_before,
                        revision_before,
                        needs_save_before,
                    );
                }
                slot.pending = Some(pending);
                slot.pending_media_published = media_published;
                engine.executions.insert(task_id.to_string(), slot);
                return Err(error);
            }
        };
        if publication.status() == PublicationStatus::NotPublished {
            engine.table = table_before;
            if node_changed {
                Self::rollback_node(
                    &mut document,
                    &current.node_id,
                    node_before,
                    revision_before,
                    needs_save_before,
                );
            }
            // The result and its already-published media stay in the slot so a
            // retry commits the same bytes instead of re-executing.
            slot.pending = Some(pending);
            slot.pending_media_published = media_published;
            engine.executions.insert(task_id.to_string(), slot);
            return Err(Self::task_table_io_error("任务终态未发布"));
        }
        if publication.status() == PublicationStatus::PublishedUnknown {
            Self::note_pending_publication(&mut engine, &publication);
        } else {
            Self::note_pending_publication(&mut engine, &publication);
            let _ = self.retry_pending_confirmation(&mut engine, task_id, None, true);
        }
        Self::retire_after_local_drop(&mut engine, task_id, slot, pending)?;
        Ok(Self::external_snapshot(&engine, task_id))
    }

    fn advance_confirm(&self, task_id: &str) -> DesktopResult<Option<TaskSnapshot>> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let now_ms = self.monotonic_ms();
        let due = engine
            .confirmation_backoff
            .entry(task_id.to_string())
            .or_insert_with(|| ConfirmationBackoff::new(now_ms))
            .due(now_ms);
        if !due {
            return Ok(None);
        }
        let result = self.retry_pending_confirmation(&mut engine, task_id, None, false)?;
        Ok(result.map(|(snapshot, _)| snapshot))
    }

    fn rollback_node(
        document: &mut DocumentState,
        node_id: &str,
        node_before: Option<CanvasNode>,
        revision_before: DocumentRevision,
        needs_save_before: bool,
    ) {
        if let Some(node) = node_before
            && let Some(current) = document
                .document
                .nodes
                .iter_mut()
                .find(|node| node.id == node_id)
        {
            *current = node;
        }
        document.revision = revision_before;
        document.needs_save = needs_save_before;
    }

    pub fn validate_connection(
        &self,
        request: ValidateConnectionRequest,
    ) -> DesktopResult<ValidateConnectionOutcome> {
        let state = self.get_session(&request.document_id)?;
        let state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match graph::validate_connection(&state.document, &request.from, &request.to) {
            Ok(()) => Ok(ValidateConnectionOutcome {
                ok: true,
                reason: None,
            }),
            Err(reason) => Ok(ValidateConnectionOutcome {
                ok: false,
                reason: Some(reason),
            }),
        }
    }

    pub fn copy_graph_selection(
        &self,
        request: CopyGraphSelectionRequest,
    ) -> DesktopResult<GraphSelection> {
        let state = self.get_session(&request.document_id)?;
        let state = state.lock().unwrap_or_else(|p| p.into_inner());
        if state.revision != request.expected_revision {
            return Err(revision_conflict(request.expected_revision, state.revision));
        }
        let ids: BTreeSet<_> = request.node_ids.iter().collect();
        if ids.is_empty()
            || ids.len() > document::MAX_NODES
            || ids.len() != request.node_ids.len()
            || ids
                .iter()
                .any(|id| !state.document.nodes.iter().any(|node| &node.id == *id))
        {
            return Err(document::invalid_input(
                "请选择 1 到 500 个存在且不重复的节点",
            ));
        }
        let selection = GraphSelection {
            marker: format!("drawcanvas:nodes:{}", Uuid::new_v4()),
            nodes: state
                .document
                .nodes
                .iter()
                .filter(|node| ids.contains(&node.id))
                .cloned()
                .collect(),
            connections: state
                .document
                .connections
                .iter()
                .filter(|edge| ids.contains(&edge.from) && ids.contains(&edge.to))
                .cloned()
                .collect(),
        };
        if serde_json::to_vec(&selection)
            .map_err(|_| document::invalid_input("无法编码节点剪贴板"))?
            .len()
            > document::MAX_DOCUMENT_BYTES
        {
            return Err(document::invalid_input("复制的节点超过 20 MiB"));
        }
        Ok(selection)
    }

    pub fn apply_graph_operation(
        &self,
        request: ApplyGraphOperationRequest,
    ) -> DesktopResult<ApplyGraphOperationOutcome> {
        let state = self.get_session(&request.document_id)?;
        let mut state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.revision != request.expected_revision {
            return Err(revision_conflict(request.expected_revision, state.revision));
        }
        let nodes_before: BTreeSet<String> = state
            .document
            .nodes
            .iter()
            .map(|node| node.id.clone())
            .collect();
        let applied = graph::apply_operation(
            &state.document,
            request.operation,
            |name| self.media_exists(name),
            self.catalog(),
            &self.inner.clock.now(),
        )?;
        if applied.changed {
            let revision = state.revision.checked_next()?;
            if state.document.nodes != applied.document.nodes
                || state.document.connections != applied.document.connections
            {
                let snapshot = GraphSnapshot::capture(&state.document)?;
                state.history.record(snapshot);
            }
            state.revision = revision;
            state.document = applied.document;
            state.needs_save = true;
            let nodes_after: BTreeSet<String> = state
                .document
                .nodes
                .iter()
                .map(|node| node.id.clone())
                .collect();
            self.bump_node_lifecycles(&request.document_id, &nodes_before, &nodes_after);
        }
        Ok(ApplyGraphOperationOutcome {
            revision: state.revision,
            affected_node_ids: applied.affected_node_ids,
            document: state.document.clone(),
            session: state.session(),
        })
    }

    /// Restore only a trusted session graph snapshot. Revision/time continue
    /// forwards, the viewport and save-warning responsibility remain current.
    pub fn move_graph_history(
        &self,
        request: MoveGraphHistoryRequest,
    ) -> DesktopResult<ApplyGraphOperationOutcome> {
        let mut engine = self.tasks();
        self.ensure_tasks_loaded(&mut engine)?;
        let state = self.get_session(&request.document_id)?;
        let mut state = state.lock().unwrap_or_else(|p| p.into_inner());
        if state.revision != request.expected_revision {
            return Err(revision_conflict(request.expected_revision, state.revision));
        }
        if engine.table.records().iter().any(|record| {
            record.document_id == request.document_id
                && (matches!(record.state, TaskState::Queued | TaskState::Running)
                    || record.durability_warning)
        }) {
            return Err(storage_conflict(
                "项目仍有生成任务或未确认任务记录，请完成或取消后再撤销／重做",
            ));
        }
        let mut affected = Vec::new();
        if let Some(snapshot) = state.history.peek(request.redo) {
            let mut next = state.document.clone();
            snapshot.restore(&mut next)?;
            next.updated_at = self.inner.clock.now();
            document::validate_document(&next, self.catalog())?;
            let revision = state.revision.checked_next()?;
            let current = GraphSnapshot::capture(&state.document)?;
            let before: BTreeSet<_> = state
                .document
                .nodes
                .iter()
                .map(|node| node.id.clone())
                .collect();
            let after: BTreeSet<_> = next.nodes.iter().map(|node| node.id.clone()).collect();
            affected = before.union(&after).cloned().collect();
            state.history.moved(request.redo, current);
            state.document = next;
            state.revision = revision;
            state.needs_save = true;
            self.bump_node_lifecycles(&request.document_id, &before, &after);
        }
        Ok(ApplyGraphOperationOutcome {
            revision: state.revision,
            affected_node_ids: affected,
            document: state.document.clone(),
            session: state.session(),
        })
    }

    pub fn save_document(&self, request: SaveDocumentRequest) -> DesktopResult<SaveOutcome> {
        let file = self.document_file(&request.document_id)?;
        // Admission and session retirement share the map lock. A save must
        // mark itself in flight before delete/close can remove its session;
        // an Arc cloned before retirement cannot later recreate the file.
        let sessions = self.sessions();
        let state = sessions
            .get(&request.document_id)
            .cloned()
            .ok_or_else(|| not_found("画布会话不存在"))?;
        let (document, attempted, first_publish) = {
            let mut state = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.revision != request.expected_revision {
                return Err(revision_conflict(request.expected_revision, state.revision));
            }
            if state.saving {
                return Err(storage_conflict("该画布已有保存进行中"));
            }
            state.saving = true;
            (state.document.clone(), state.revision, !state.has_file)
        };
        drop(sessions);

        let bytes = match document::serialize_document(&document, self.catalog()) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.finish_saving(&state);
                return Err(error);
            }
        };
        let write = if first_publish {
            self.inner
                .storage
                .write_new(&file, &bytes, WritePolicy::DURABLE)
                .map_err(SaveWrite::New)
        } else {
            self.inner
                .storage
                .write_atomic(&file, &bytes, WritePolicy::DURABLE)
                .map_err(SaveWrite::Atomic)
        };
        self.commit_save(&state, attempted, write)
    }

    /// Export a validated snapshot to the user's selected external file.
    /// This never changes the managed save state, revision or media references.
    /// Like main's save-file command, the file contains JSON, not a media bundle.
    pub fn export_document(
        &self,
        request: ExportDocumentRequest,
    ) -> DesktopResult<ExportDocumentOutcome> {
        let _gate = self
            .inner
            .export_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let path = Path::new(&request.target_path);
        if !path.is_absolute()
            || !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("drawcanvas"))
        {
            return Err(invalid_input("请选择绝对路径的 .drawcanvas 文件"));
        }
        let snapshot = self.get_document_snapshot(GetDocumentSnapshotRequest {
            document_id: request.document_id,
        })?;
        if snapshot.session.revision != request.expected_revision {
            return Err(revision_conflict(
                request.expected_revision,
                snapshot.session.revision,
            ));
        }
        let bytes = document::serialize_document(&snapshot.document, self.catalog())?;
        let durability = match self.inner.storage.export_document(path, &bytes) {
            Ok(()) => Durability::Synced,
            Err(AtomicWriteError::AfterReplace(_)) => Durability::Unknown,
            Err(AtomicWriteError::BeforeReplace(_)) => {
                return Err(io_error("无法保存项目文件，请检查所选位置（原文件未替换）"));
            }
        };
        Ok(ExportDocumentOutcome {
            revision: snapshot.session.revision,
            durability,
        })
    }

    fn finish_saving(&self, state: &Arc<Mutex<DocumentState>>) {
        state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .saving = false;
    }

    fn commit_save(
        &self,
        state: &Arc<Mutex<DocumentState>>,
        attempted: DocumentRevision,
        write: Result<(), SaveWrite>,
    ) -> DesktopResult<SaveOutcome> {
        let mut state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.saving = false;
        match write {
            Ok(()) => {
                state.has_file = true;
                if state.revision == attempted {
                    state.last_confirmed_revision = Some(attempted);
                    state.needs_save = false;
                    state.save_warning = false;
                    Ok(SaveOutcome::Saved {
                        revision: attempted,
                        durability: Durability::Synced,
                        session: state.session(),
                    })
                } else {
                    state.last_confirmed_revision = Some(attempted);
                    state.needs_save = true;
                    state.save_warning = true;
                    Ok(SaveOutcome::SavedStale {
                        saved_revision: attempted,
                        current_revision: state.revision,
                        durability: Durability::Synced,
                        warning: None,
                        session: state.session(),
                    })
                }
            }
            Err(SaveWrite::New(NewWriteError::AlreadyExists)) => {
                Err(storage_conflict("保存目标已被其他写入创建"))
            }
            Err(SaveWrite::New(NewWriteError::AfterReplace(error)))
            | Err(SaveWrite::Atomic(AtomicWriteError::AfterReplace(error))) => {
                state.has_file = true;
                state.last_replaced_revision = Some(attempted);
                state.save_warning = true;
                if state.revision == attempted {
                    state.needs_save = false;
                    Ok(SaveOutcome::SavedWithUnknownDurability {
                        revision: attempted,
                        error: storage_write_error(error),
                        session: state.session(),
                    })
                } else {
                    state.needs_save = true;
                    Ok(SaveOutcome::SavedStale {
                        saved_revision: attempted,
                        current_revision: state.revision,
                        durability: Durability::Unknown,
                        warning: Some(storage_write_error(error)),
                        session: state.session(),
                    })
                }
            }
            Err(SaveWrite::New(NewWriteError::BeforeReplace(error)))
            | Err(SaveWrite::Atomic(AtomicWriteError::BeforeReplace(error))) => {
                state.needs_save = true;
                Ok(SaveOutcome::Failed {
                    attempted_revision: attempted,
                    error: storage_write_error(error),
                    target_replaced: false,
                    last_replaced_revision: state.last_replaced_revision,
                    session: state.session(),
                })
            }
        }
    }

    pub fn import_media(&self, request: ImportMediaRequest) -> DesktopResult<ImportMediaOutcome> {
        let source = Path::new(&request.source_path);
        let extension = source
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| invalid_file("媒体扩展名无效"))?;
        // Local imports accept the main UI's .jpeg alias; managed names retain
        // the frozen .jpg whitelist, with the same JPEG magic/size validation.
        let extension = if extension == "jpeg" {
            String::from("jpg")
        } else {
            extension
        };
        let kind = ManagedMediaKind::from_extension(&extension)
            .ok_or_else(|| invalid_file("媒体扩展名不在白名单"))?;
        let bytes =
            ImportSource::read_explicit_file(source, kind.max_bytes()).map_err(|error| {
                map_source_read_error(error, "媒体源文件不存在", "媒体文件不可读或超过上限")
            })?;
        let synthetic = format!("{}.{}", Uuid::new_v4(), extension);
        let probe =
            media::probe_bytes(&synthetic, &bytes).map_err(|error| invalid_file(error.reason()))?;
        let sha256 = sha256_hex(&bytes);
        let mut published = None;
        for _ in 0..8 {
            let (file_name, file) = self.allocate_media_path(&extension)?;
            match self
                .inner
                .storage
                .write_new(&file, &bytes, WritePolicy::DURABLE)
            {
                Ok(()) => {
                    published = Some(file_name);
                    break;
                }
                Err(NewWriteError::AlreadyExists) => continue,
                Err(NewWriteError::BeforeReplace(error)) => {
                    return Err(io_error(format!("写入媒体失败: {error}")));
                }
                Err(NewWriteError::AfterReplace(error)) => {
                    return Err(import_storage_error(format!(
                        "媒体已写入但耐久性未确认: {error}"
                    )));
                }
            }
        }
        let file_name =
            published.ok_or_else(|| io_error("无法分配唯一媒体文件名（目标持续被占用）"))?;
        Ok(ImportMediaOutcome {
            file_name,
            kind: api_media_kind(probe.kind),
            byte_length: bytes.len() as u64,
            sha256,
        })
    }

    /// Stage-3 U4: every import gets a fresh UUID name; content dedup is not
    /// implemented, so a random-name collision simply picks another name.
    fn allocate_media_path(&self, extension: &str) -> DesktopResult<(String, ManagedFile)> {
        for _ in 0..8 {
            let file_name = format!("{}.{}", Uuid::new_v4(), extension);
            let file = self
                .media_file(&file_name)
                .ok_or_else(|| invalid_file("媒体文件名无效"))?;
            if self.inner.storage.exists(&file) {
                continue;
            }
            return Ok((file_name, file));
        }
        Err(io_error("无法分配唯一媒体文件名"))
    }

    pub fn import_document(
        &self,
        request: ImportDocumentRequest,
    ) -> DesktopResult<ImportDocumentOutcome> {
        self.import_document_target(request, None, None)
    }

    /// File-picker open deduplicates by source document identity. Explicit
    /// import_document remains the API for making an independent copy.
    /// Existing autosaves remain authoritative; external edits are not merged.
    pub fn open_project_file(
        &self,
        request: ImportDocumentRequest,
    ) -> DesktopResult<OpenProjectFileOutcome> {
        let (source, parsed) = self.read_import_document(&request)?;
        let external_source = ExternalProjectSource {
            path: request.source_path,
            source_document_id: parsed.document.id.clone(),
        };
        if !(recent_access::ExternalProject {
            path: external_source.path.clone(),
            source_document_id: external_source.source_document_id.clone(),
        })
        .valid()
        {
            return Err(invalid_file("项目来源路径或文档身份无效"));
        }
        let mut engine = self.tasks();
        let _recent = self
            .inner
            .recent_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // Do not guess a fresh identity when a corrupt index may hide a
        // previously imported (remapped) native identity.
        let (index, _) = self.read_recent_access()?;
        let mut targets: BTreeSet<String> = index
            .source_targets(&parsed.document.id)
            .map(str::to_owned)
            .collect();
        let native_source_id = validate_uuid_v4(&parsed.document.id).is_ok();
        if native_source_id
            && (self.sessions().contains_key(&parsed.document.id)
                || self
                    .inner
                    .storage
                    .exists(&self.document_file(&parsed.document.id)?))
        {
            targets.insert(parsed.document.id.clone());
        }
        if targets.len() > 1 {
            return Err(storage_conflict(
                "同一来源对应多个本地项目，请从最近项目选择要继续的副本",
            ));
        }
        let target = match targets.into_iter().next() {
            Some(id) => id,
            None if native_source_id => parsed.document.id.clone(),
            None => self.allocate_document_id()?,
        };
        if self.sessions().contains_key(&target) {
            let snapshot = self.get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: target,
            })?;
            return Ok(OpenProjectFileOutcome {
                opened: OpenDocumentOutcome {
                    document_id: snapshot.document.id.clone(),
                    revision: snapshot.session.revision,
                    document: snapshot.document,
                    session: snapshot.session,
                    diagnostics: Vec::new(),
                },
                external_source,
                already_open: true,
            });
        }
        match self.open_document(OpenDocumentRequest {
            document_id: target.clone(),
        }) {
            Ok(opened) => {
                return Ok(OpenProjectFileOutcome {
                    opened,
                    external_source,
                    already_open: false,
                });
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(error),
        }
        self.ensure_tasks_loaded(&mut engine)?;
        if engine.table.records().iter().any(|record| {
            record.document_id == target
                && (matches!(record.state, TaskState::Queued | TaskState::Running)
                    || record.durability_warning)
        }) {
            return Err(storage_conflict(
                "项目仍有生成任务或未确认任务记录，不能从外部文件恢复副本",
            ));
        }
        drop(engine);
        // Use the exact parsed bytes that selected the identity; media reads
        // retain the same anchored source directory.
        let imported = self.import_prepared_document(source, parsed, Some(&target))?;
        Ok(OpenProjectFileOutcome {
            opened: OpenDocumentOutcome {
                document_id: imported.document_id,
                revision: imported.revision,
                document: imported.document,
                session: imported.session,
                diagnostics: imported.diagnostics,
            },
            external_source,
            already_open: false,
        })
    }

    fn import_document_target(
        &self,
        request: ImportDocumentRequest,
        target_id: Option<&str>,
        expected_source_id: Option<&str>,
    ) -> DesktopResult<ImportDocumentOutcome> {
        let (source, parsed) = self.read_import_document(&request)?;
        if expected_source_id.is_some_and(|id| id != parsed.document.id) {
            return Err(storage_conflict(
                "外部项目身份已变化，请通过打开文件重新选择",
            ));
        }
        self.import_prepared_document(source, parsed, target_id)
    }

    fn read_import_document(
        &self,
        request: &ImportDocumentRequest,
    ) -> DesktopResult<(ImportSource, document::ParsedDocument)> {
        let source_path = PathBuf::from(&request.source_path);
        let extension = source_path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| invalid_file("导入文件扩展名无效"))?;
        if !matches!(extension.as_str(), "drawcanvas" | "json") {
            return Err(invalid_file("只支持导入 .drawcanvas/.json"));
        }
        let source_file_name = source_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid_file("导入文件路径无效"))?;
        let source_parent = source_path
            .parent()
            .ok_or_else(|| invalid_file("导入文件路径无效"))?;
        let source = ImportSource::open(source_parent).map_err(|error| {
            map_source_read_error(error, "导入源文件不存在", "导入源不可读或超过 20 MB")
        })?;
        let source_bytes = source
            .read_file(source_file_name, document::MAX_DOCUMENT_BYTES as u64 + 1)
            .map_err(|error| {
                map_source_read_error(error, "导入源文件不存在", "导入源不可读或超过 20 MB")
            })?;
        let parsed =
            document::parse_document(&source_bytes, None, self.catalog(), &self.inner.clock.now())?;
        Ok((source, parsed))
    }

    fn import_prepared_document(
        &self,
        source: ImportSource,
        parsed: document::ParsedDocument,
        target_id: Option<&str>,
    ) -> DesktopResult<ImportDocumentOutcome> {
        let now = self.inner.clock.now();
        let source_document_id = parsed.document.id.clone();
        let mut diagnostics = parsed.diagnostics;
        let document_id = match target_id {
            Some(id) => {
                validate_uuid_v4(id)?;
                if self.sessions().contains_key(id)
                    || self.inner.storage.exists(&self.document_file(id)?)
                {
                    return Err(storage_conflict("最近项目已有副本或活动会话，恢复未执行"));
                }
                id.to_owned()
            }
            None => self.allocate_document_id()?,
        };

        let ImportedMediaBatch {
            mapping,
            imported: imported_media,
            diagnostics: media_diagnostics,
        } = self.import_bundle_media(&source, &parsed.document)?;
        diagnostics.extend(media_diagnostics);

        let mut document = parsed.document;
        rewrite_media_references(&mut document, &mapping);
        document.id = document_id.clone();
        document.updated_at = now.clone();
        if source_document_id != document_id {
            diagnostics.push(ImportDiagnostic {
                code: ImportDiagnosticCode::DocumentIdReassigned,
                node_id: None,
                field: None,
                source_file_name: None,
                file_name: None,
                source_document_id: Some(source_document_id.clone()),
                new_document_id: Some(document_id.clone()),
            });
        }
        // B2: published media is never deleted on a later failure in this
        // import. "This attempt created it" does not prove another document
        // has not already reused it; orphans are reclaimed in a later phase.
        let bytes = document::serialize_document(&document, self.catalog())?;
        let file = self.document_file(&document_id)?;
        let write = self
            .inner
            .storage
            .write_new(&file, &bytes, WritePolicy::DURABLE);
        let (last_confirmed, last_replaced, save_warning) = match write {
            Ok(()) => (Some(DocumentRevision::new(0)?), None, false),
            Err(NewWriteError::AfterReplace(_)) => (None, Some(DocumentRevision::new(0)?), true),
            Err(NewWriteError::AlreadyExists) => {
                return Err(storage_conflict("导入目标已存在"));
            }
            Err(NewWriteError::BeforeReplace(error)) => {
                return Err(io_error(format!("写入导入画布失败: {error}")));
            }
        };
        let state = DocumentState {
            history: GraphHistory::default(),
            document: document.clone(),
            revision: DocumentRevision::new(0)?,
            last_confirmed_revision: last_confirmed,
            last_replaced_revision: last_replaced,
            needs_save: false,
            save_warning,
            session_epoch: self.next_session_epoch(),
            saving: false,
            has_file: true,
        };
        let session = state.session();
        self.insert_session(document_id.clone(), state)?;
        Ok(ImportDocumentOutcome {
            document_id,
            source_document_id,
            revision: DocumentRevision::new(0)?,
            document,
            session,
            diagnostics,
            imported_media,
        })
    }

    fn allocate_document_id(&self) -> DesktopResult<String> {
        for _ in 0..8 {
            let id = Uuid::new_v4().to_string();
            let file = self.document_file(&id)?;
            if !self.sessions().contains_key(&id) && !self.inner.storage.exists(&file) {
                return Ok(id);
            }
        }
        Err(io_error("无法分配唯一画布 id"))
    }

    fn import_bundle_media(
        &self,
        source: &ImportSource,
        document: &CanvasDocument,
    ) -> DesktopResult<ImportedMediaBatch> {
        let mut mapping = BTreeMap::new();
        let mut imported = Vec::new();
        let mut diagnostics = Vec::new();
        for source_name in document::media_references(document) {
            let extension = source_name
                .rsplit_once('.')
                .map(|(_, extension)| extension.to_ascii_lowercase())
                .unwrap_or_default();
            let kind = ManagedMediaKind::from_extension(&extension)
                .ok_or_else(|| invalid_file("媒体扩展名不在白名单"))?;
            let directory = match kind {
                ManagedMediaKind::Image => ManagedDirectory::Images,
                ManagedMediaKind::Video => ManagedDirectory::Videos,
                ManagedMediaKind::Audio => ManagedDirectory::Audios,
            };
            let bytes = match source.read_media(directory, &source_name, kind.max_bytes()) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    diagnostics.push(ImportDiagnostic {
                        code: ImportDiagnosticCode::MediaMissing,
                        node_id: None,
                        field: None,
                        source_file_name: Some(source_name.clone()),
                        file_name: None,
                        source_document_id: None,
                        new_document_id: None,
                    });
                    continue;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput
                    ) =>
                {
                    return Err(invalid_file("导入媒体路径无效或超过上限"));
                }
                Err(error) => {
                    return Err(io_error(format!("读取导入媒体失败: {error}")));
                }
            };
            let probe_name = if media::validate_media_file_name(&source_name).is_ok() {
                source_name.clone()
            } else {
                format!("{}.{}", Uuid::new_v4(), extension)
            };
            let probe = media::probe_bytes(&probe_name, &bytes)
                .map_err(|error| invalid_file(error.reason()))?;
            let sha256 = sha256_hex(&bytes);
            let (target_name, reused) =
                self.publish_imported_media(probe.kind, &extension, &source_name, &bytes, &sha256)?;
            if reused {
                diagnostics.push(ImportDiagnostic {
                    code: ImportDiagnosticCode::MediaReused,
                    node_id: None,
                    field: None,
                    source_file_name: Some(source_name.clone()),
                    file_name: Some(target_name.clone()),
                    source_document_id: None,
                    new_document_id: None,
                });
            } else if target_name != source_name {
                diagnostics.push(ImportDiagnostic {
                    code: ImportDiagnosticCode::MediaRenamed,
                    node_id: None,
                    field: None,
                    source_file_name: Some(source_name.clone()),
                    file_name: Some(target_name.clone()),
                    source_document_id: None,
                    new_document_id: None,
                });
            }
            mapping.insert(source_name.clone(), target_name.clone());
            imported.push(ImportedMedia {
                source_file_name: source_name,
                file_name: target_name,
                kind: api_media_kind(probe.kind),
                byte_length: bytes.len() as u64,
                sha256,
            });
        }
        Ok(ImportedMediaBatch {
            mapping,
            imported,
            diagnostics,
        })
    }

    fn publish_imported_media(
        &self,
        kind: ManagedMediaKind,
        extension: &str,
        source_name: &str,
        bytes: &[u8],
        sha256: &str,
    ) -> DesktopResult<(String, bool)> {
        let source_name_is_managed =
            matches!(media::validate_media_file_name(source_name), Ok(value) if value == kind);
        let mut candidate = if source_name_is_managed {
            source_name.to_string()
        } else {
            format!("{}.{}", Uuid::new_v4(), extension)
        };
        for _ in 0..8 {
            let file = self
                .media_file(&candidate)
                .ok_or_else(|| invalid_file("媒体目标名无效"))?;
            if self.inner.storage.exists(&file) {
                if self.existing_media_is_durable_copy(&file, kind, bytes, sha256)? {
                    return Ok((candidate, true));
                }
                candidate = format!("{}.{}", Uuid::new_v4(), extension);
                continue;
            }
            match self
                .inner
                .storage
                .write_new(&file, bytes, WritePolicy::DURABLE)
            {
                Ok(()) => return Ok((candidate, false)),
                Err(NewWriteError::AlreadyExists) => {
                    if self.existing_media_is_durable_copy(&file, kind, bytes, sha256)? {
                        return Ok((candidate, true));
                    }
                    candidate = format!("{}.{}", Uuid::new_v4(), extension);
                }
                Err(NewWriteError::BeforeReplace(error)) => {
                    return Err(io_error(format!("写入导入媒体失败: {error}")));
                }
                Err(NewWriteError::AfterReplace(error)) => {
                    // B3: a published-but-unconfirmed media file is a critical
                    // durability failure for the whole import. Do not publish
                    // the document or create a session, and do not roll back
                    // the file that is already visible.
                    return Err(import_storage_error(format!(
                        "导入媒体已写入但耐久性未确认: {error}"
                    )));
                }
            }
        }
        Err(io_error("无法分配唯一媒体文件名"))
    }

    /// B3: reuse requires both byte equality and a successful durability
    /// confirmation of the existing file and its parent directory. Reading the
    /// file back only proves the bytes are visible; it does not prove an
    /// earlier `AfterReplace` publish reached stable storage.
    fn existing_media_is_durable_copy(
        &self,
        file: &ManagedFile,
        kind: ManagedMediaKind,
        bytes: &[u8],
        sha256: &str,
    ) -> DesktopResult<bool> {
        let existing = self
            .inner
            .storage
            .read_bounded(file, kind.max_bytes())
            .map_err(|_| io_error("读取既有受管媒体失败"))?;
        if existing.len() != bytes.len() || sha256_hex(&existing) != sha256 {
            return Ok(false);
        }
        self.inner
            .storage
            .confirm_durable(file)
            .map_err(|error| import_storage_error(format!("既有媒体耐久性未确认: {error}")))?;
        Ok(true)
    }

    /// M3-P narrow bridge: the only production entry into `task_prepare`.
    /// `CoreAppInner` stays private; this exposes no fields and adds no public
    /// API. It reads the model config and live document once, then the factory
    /// validates route/node/media and binds the D12 snapshot to the same bytes.
    ///
    /// The task state-machine batch consumes this entry; until then no
    /// production caller exists, so the staged entry is explicitly retained.
    #[allow(dead_code)]
    pub(crate) fn prepare_image_task(
        &self,
        request: &SubmitImageTaskRequest,
    ) -> DesktopResult<crate::task_prepare::PreparedImageTask> {
        crate::task_prepare::ensure_execution_available(
            self.inner.run_mode,
            self.inner.mock_adapter_injected,
        )?;
        // Config loading is part of the shared config_gate critical section.
        // The guard is released before the document/media reads below, so the
        // lock order stays config_gate -> (released) -> document session.
        let loaded = {
            let _gate = self.lock_config_gate();
            model_config::load(self.inner.storage.as_ref())?
        };
        let snapshot = self.get_document_snapshot(GetDocumentSnapshotRequest {
            document_id: request.document_id.clone(),
        })?;
        let catalog = self
            .inner
            .catalog
            .as_ref()
            .ok()
            .map(|catalog| catalog.as_ref());
        crate::task_prepare::prepare_image_task(
            request,
            self.inner.run_mode,
            self.inner.mock_adapter_injected,
            &loaded,
            catalog,
            &snapshot.document,
            self.inner.storage.as_ref(),
        )
    }

    pub fn read_image_media(
        &self,
        request: ReadImageMediaRequest,
    ) -> DesktopResult<ReadImageMediaOutcome> {
        if !matches!(
            media::validate_media_file_name(&request.file_name),
            Ok(ManagedMediaKind::Image)
        ) {
            return Err(invalid_file("图片文件名无效"));
        }
        let file = self
            .media_file(&request.file_name)
            .ok_or_else(|| invalid_file("图片文件名无效"))?;
        let bytes = self
            .inner
            .storage
            .read_bounded(&file, media::MAX_IMAGE_BYTES)
            .map_err(|error| {
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput
                ) {
                    invalid_file("受管图片不可读或超过 25 MB")
                } else {
                    invalid_file("图片不可读或超过 25 MB")
                }
            })?;
        let probe = media::probe_bytes(&request.file_name, &bytes)
            .map_err(|error| invalid_file(error.reason()))?;
        Ok(ReadImageMediaOutcome {
            file_name: request.file_name,
            format: probe.container.to_string(),
            byte_length: bytes.len() as u64,
            sha256: sha256_hex(&bytes),
            bytes,
        })
    }
}

enum SaveWrite {
    New(NewWriteError),
    Atomic(AtomicWriteError),
}

struct ImportedMediaBatch {
    mapping: BTreeMap<String, String>,
    imported: Vec<ImportedMedia>,
    diagnostics: Vec<ImportDiagnostic>,
}

fn validate_uuid_v4(value: &str) -> DesktopResult<()> {
    let uuid = Uuid::parse_str(value).map_err(|_| invalid_input("画布 id 必须是 UUID v4"))?;
    if uuid.get_version() != Some(Version::Random) {
        return Err(invalid_input("画布 id 必须是 UUID v4"));
    }
    Ok(())
}

enum AdvanceAction {
    Start(String),
    Produce(String),
    Commit(String),
    Timeout(String),
    Confirm(String),
    #[cfg(test)]
    Transport(String),
}

#[cfg(test)]
fn transport_timeout_error() -> DesktopError {
    DesktopError::new(ErrorCode::ProviderTimeout, None, "任务执行超时")
}

/// One hard-coded 1x1 RGBA PNG for the success-only mock backend. No dependency,
/// no network and no external file is involved.
fn mock_png() -> &'static [u8] {
    &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

fn task_state_name(state: TaskState) -> &'static str {
    match state {
        TaskState::Queued => "queued",
        TaskState::Running => "running",
        TaskState::Succeeded => "succeeded",
        TaskState::Failed => "failed",
        TaskState::Cancelled => "cancelled",
        TaskState::Interrupted => "interrupted",
    }
}

fn is_task_terminal(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Succeeded | TaskState::Failed | TaskState::Cancelled | TaskState::Interrupted
    )
}

fn sort_task_snapshots(tasks: &mut [TaskSnapshot]) {
    tasks.sort_by(|left, right| {
        left.batch_index
            .cmp(&right.batch_index)
            .then_with(|| right.attempt.cmp(&left.attempt))
    });
}

fn not_found(message: impl AsRef<str>) -> DesktopError {
    DesktopError::new(ErrorCode::NotFound, None, message)
}

fn storage_conflict(message: impl AsRef<str>) -> DesktopError {
    DesktopError::new(ErrorCode::StorageConflict, None, message)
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

fn storage_write_error(error: impl std::fmt::Display) -> DesktopError {
    DesktopError::new(
        ErrorCode::IoError,
        Some(ErrorDetail::StorageWriteFailed),
        format!("保存失败: {error}"),
    )
}

/// Media publish/durability failure while importing. Same stable code/detail
/// shape as a save failure, with import wording; never used to claim success.
fn import_storage_error(message: impl AsRef<str>) -> DesktopError {
    DesktopError::new(
        ErrorCode::IoError,
        Some(ErrorDetail::StorageWriteFailed),
        message,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigWrite {
    Synced,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bookkeeping {
    /// No exact item was deleted, so no maintenance write happened. This may
    /// inherit `Synced` only because every caller has already confirmed the
    /// main record this round (a Synced commit or an explicit confirm_durable).
    NoProgress,
    /// A maintenance write of `pendingSecretCleanup` was confirmed.
    Confirmed,
    /// Items were deleted, but the maintenance bookkeeping write failed or
    /// returned AfterReplace. The main commit is still confirmed; the result
    /// must stay `Unknown` with the pending fact retained.
    Unconfirmed,
}

impl Bookkeeping {
    fn durability(self) -> Durability {
        match self {
            Self::Unconfirmed => Durability::Unknown,
            Self::NoProgress | Self::Confirmed => Durability::Synced,
        }
    }
}

/// Prepare the exact bytes for a model-config commit: internal `_native`
/// metadata first, then bounded serialization and the managed target file.
fn prepare_config_bytes(
    document: &mut Value,
    revision: u64,
    secret_refs: &BTreeMap<String, SecretRef>,
    pending_cleanup: &[SecretRef],
) -> DesktopResult<(Vec<u8>, ManagedFile)> {
    model_config::write_native(document, revision, secret_refs, pending_cleanup)?;
    let bytes = model_config::serialize(document)?;
    let file = model_config::model_config_file()?;
    Ok((bytes, file))
}

fn push_pending(pending: &mut Vec<SecretRef>, reference: SecretRef) {
    if !pending.iter().any(|existing| existing == &reference) {
        pending.push(reference);
    }
}

fn model_kind_from_str(value: &str) -> Option<ModelKind> {
    match value {
        "image" => Some(ModelKind::Image),
        "video" => Some(ModelKind::Video),
        "chat" => Some(ModelKind::Chat),
        "audio" => Some(ModelKind::Audio),
        _ => None,
    }
}

/// Aggregate readiness: a modality counts only when one of its own candidates
/// resolves to a ready model of the *same* kind. Provider presence/enabled,
/// model enabled/available are still required; the four route lists are never
/// flattened into one pool, so an old v8 that puts an image key under `audio`
/// keeps its bytes but does not make `mockReady` true.
fn routes_have_ready_candidate(
    models: &[ModelView],
    routes: &ModelRoutes,
    provider_enabled: &BTreeMap<String, bool>,
) -> bool {
    let ready: BTreeMap<&str, ModelKind> = models
        .iter()
        .filter(|model| {
            model.enabled
                && model.available
                && provider_enabled.get(&model.provider_id) == Some(&true)
        })
        .map(|model| (model.model_key.as_str(), model.kind))
        .collect();
    [
        ("image", &routes.image),
        ("video", &routes.video),
        ("chat", &routes.chat),
        ("audio", &routes.audio),
    ]
    .into_iter()
    .any(|(modality, keys)| {
        let Some(kind) = model_kind_from_str(modality) else {
            return false;
        };
        keys.iter()
            .any(|key| ready.get(key.as_str()) == Some(&kind))
    })
}

fn config_revision_conflict(expected: ConfigRevision, current: ConfigRevision) -> DesktopError {
    DesktopError::new(
        ErrorCode::StorageConflict,
        None,
        "模型配置修订已变化，请刷新后重试",
    )
    .with_context(ErrorContext::ConfigRevision {
        expected: expected.value(),
        current: current.value(),
    })
}

fn next_config_revision(
    current: ConfigRevision,
    expected: ConfigRevision,
) -> DesktopResult<ConfigRevision> {
    if current.value() >= MAX_SAFE_REVISION {
        return Err(
            DesktopError::new(ErrorCode::StorageConflict, None, "配置修订号无法继续递增")
                .with_context(ErrorContext::ConfigRevision {
                    expected: expected.value(),
                    current: current.value(),
                }),
        );
    }
    current.checked_next()
}

fn config_storage_error(message: impl AsRef<str>) -> DesktopError {
    DesktopError::new(
        ErrorCode::IoError,
        Some(ErrorDetail::StorageWriteFailed),
        message,
    )
}

/// Match `ProviderCredential::resolve_secret`: a missing/invalid reference is
/// "reconfigure", an unavailable store is ENCRYPTION_UNAVAILABLE, and only a
/// real decrypt failure is KEY_DECRYPT_FAILED.
fn credential_store_error(error: SecretStoreError) -> DesktopError {
    match error {
        SecretStoreError::Unavailable => DesktopError::from_code(ErrorCode::EncryptionUnavailable),
        SecretStoreError::NotFound | SecretStoreError::InvalidRef => DesktopError::new(
            ErrorCode::ProviderError,
            Some(ErrorDetail::ProviderNotConfigured),
            "需要重新配置 API Key",
        ),
        SecretStoreError::DecryptFailed => DesktopError::new(
            ErrorCode::ProviderError,
            Some(ErrorDetail::KeyDecryptFailed),
            "已保存的 API Key 无法解密，请重新保存",
        ),
    }
}

fn map_source_read_error(error: std::io::Error, missing: &str, unreadable: &str) -> DesktopError {
    match error.kind() {
        std::io::ErrorKind::NotFound => not_found(missing),
        std::io::ErrorKind::InvalidData => invalid_file(unreadable),
        std::io::ErrorKind::InvalidInput => invalid_file("导入源路径无效或包含符号链接"),
        _ => io_error(format!("读取导入源失败: {error}")),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn api_media_kind(kind: ManagedMediaKind) -> MediaKind {
    match kind {
        ManagedMediaKind::Image => MediaKind::Image,
        ManagedMediaKind::Video => MediaKind::Video,
        ManagedMediaKind::Audio => MediaKind::Audio,
    }
}

fn rewrite_media_references(document: &mut CanvasDocument, mapping: &BTreeMap<String, String>) {
    for node in &mut document.nodes {
        replace_media_reference(&mut node.image_file_name, mapping);
        if let Some(names) = &mut node.image_file_names {
            for name in names {
                if let Some(replacement) = mapping.get(name) {
                    *name = replacement.clone();
                }
            }
        }
        replace_media_reference(&mut node.image_layer_source_file_name, mapping);
        replace_media_reference(&mut node.video_file_name, mapping);
        replace_media_reference(&mut node.audio_file_name, mapping);
    }
}

fn replace_media_reference(slot: &mut Option<String>, mapping: &BTreeMap<String, String>) {
    if let Some(value) = slot
        && let Some(replacement) = mapping.get(value)
    {
        *value = replacement.clone();
    }
}

/// Convenience constructor for the frozen revision conflict context.
pub fn revision_conflict(expected: DocumentRevision, current: DocumentRevision) -> DesktopError {
    DesktopError::new(
        crate::error::ErrorCode::StorageConflict,
        None,
        "文档修订已变化，请刷新后重试",
    )
    .with_context(ErrorContext::Revision {
        expected: expected.value(),
        current: current.value(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_session() -> DocumentSession {
        DocumentSession {
            undo_depth: 0,
            redo_depth: 0,
            document_id: "33333333-3333-4333-8333-333333333333".into(),
            revision: DocumentRevision(2),
            last_confirmed_revision: Some(DocumentRevision(1)),
            last_replaced_revision: None,
            needs_save: true,
            save_warning: false,
        }
    }

    fn empty_document() -> CanvasDocument {
        CanvasDocument {
            version: 1,
            id: "33333333-3333-4333-8333-333333333333".into(),
            name: "未命名画布".into(),
            nodes: Vec::new(),
            connections: Vec::new(),
            viewport: CanvasViewport {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
                extra: BTreeMap::new(),
            },
            updated_at: "2026-01-01T00:00:00.000Z".into(),
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn session_wire_shape_is_camel_case() {
        let value = serde_json::to_value(empty_session()).unwrap();
        assert_eq!(value["documentId"], "33333333-3333-4333-8333-333333333333");
        assert_eq!(value["revision"], 2);
        assert_eq!(value["lastConfirmedRevision"], 1);
        assert!(value["lastReplacedRevision"].is_null());
        assert_eq!(value["needsSave"], true);
    }

    #[test]
    fn save_outcome_uses_kind_and_camel_case_fields() {
        let value = serde_json::to_value(SaveOutcome::Saved {
            revision: DocumentRevision(3),
            durability: Durability::Synced,
            session: empty_session(),
        })
        .unwrap();
        assert_eq!(value["kind"], "saved");
        assert_eq!(value["revision"], 3);
        assert_eq!(value["durability"], "synced");
        assert!(value.get("session").is_some());
    }

    #[test]
    fn document_round_trip_preserves_extra_fields() {
        let mut document = empty_document();
        document.extra.insert("futureField".into(), Value::from(7));
        let bytes = serde_json::to_vec(&document).unwrap();
        let decoded: CanvasDocument = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded.extra.get("futureField"), Some(&Value::from(7)));
        assert_eq!(decoded.version, 1);
    }

    #[test]
    fn revision_bounds_are_checked() {
        assert!(DocumentRevision::new(MAX_SAFE_REVISION).is_ok());
        assert!(DocumentRevision::new(MAX_SAFE_REVISION + 1).is_err());
        assert!(ConfigRevision::new(MAX_SAFE_REVISION + 1).is_err());
        assert!(
            DocumentRevision::new(MAX_SAFE_REVISION)
                .unwrap()
                .checked_next()
                .is_err()
        );
        assert_eq!(DocumentRevision::new(7).unwrap().value(), 7);
        assert_eq!(ConfigRevision::new(8).unwrap().value(), 8);
    }

    #[test]
    fn revision_deserialization_cannot_bypass_the_safe_bound() {
        assert_eq!(
            serde_json::from_str::<DocumentRevision>("9007199254740991")
                .unwrap()
                .value(),
            MAX_SAFE_REVISION
        );
        assert!(serde_json::from_str::<DocumentRevision>("9007199254740992").is_err());
        assert!(serde_json::from_str::<ConfigRevision>("9007199254740992").is_err());
        assert_eq!(
            serde_json::to_string(&DocumentRevision::new(7).unwrap()).unwrap(),
            "7"
        );
    }

    #[test]
    fn node_patch_distinguishes_omitted_clear_and_set() {
        let patch: NodePatch = serde_json::from_str(
            r#"{"subtitle":null,"modelKey":"provider:model","imageFileNames":["a.png"]}"#,
        )
        .unwrap();
        assert_eq!(patch.subtitle, Patch::Clear);
        assert_eq!(patch.model_key, Patch::Set("provider:model".into()));
        assert_eq!(
            patch.image_file_names,
            Patch::Set(vec!["a.png".to_string()])
        );
        assert_eq!(patch.color, Patch::Unchanged);
        assert_eq!(patch.audio_emotion, Patch::Unchanged);
        let value = serde_json::to_value(&patch).unwrap();
        assert!(value.get("color").is_none());
        assert!(value["subtitle"].is_null());
        assert_eq!(value["modelKey"], "provider:model");

        assert!(serde_json::from_str::<NodePatch>(r#"{"id":"n1"}"#).is_err());
        assert!(serde_json::from_str::<NodePatch>(r#"{"type":"image"}"#).is_err());
        assert!(serde_json::from_str::<NodePatch>(r#"{"unknown":1}"#).is_err());
    }

    #[test]
    fn closed_requests_reject_unknown_fields() {
        assert!(
            serde_json::from_str::<SaveDocumentRequest>(
                r#"{"documentId":"d","expectedRevision":1,"extra":1}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<ApplyGraphOperationRequest>(
            r#"{"documentId":"d","expectedRevision":1,"operation":{"kind":"set_viewport","viewport":{"x":0,"y":0,"zoom":1}},"extra":1}"#
        )
        .is_err());
        assert!(
            serde_json::from_str::<GraphOperation>(
                r#"{"kind":"set_viewport","viewport":{"x":0,"y":0,"zoom":1},"extra":1}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ModelRoutes>(
                r#"{"image":[],"video":[],"chat":[],"audio":[],"extra":1}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<SetModelConfigRequest>(
                r#"{"expectedConfigRevision":1,"providers":[],"models":[],"routes":{"image":[],"video":[],"chat":[],"audio":[]},"extra":1}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ProviderConfigInput>(
                r#"{"providerId":"p","adapterId":"openai","displayName":"P","baseUrl":"https://example.test","enabled":true,"extra":1}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ModelConfigInput>(
                r#"{"modelKey":"p:m","providerId":"p","remoteModelId":"m","kind":"image","displayName":"M","enabled":true,"extra":1}"#
            )
            .is_err()
        );
    }

    #[test]
    fn unknown_durability_is_distinct_from_best_effort() {
        let routes = ModelRoutes {
            image: Vec::new(),
            video: Vec::new(),
            chat: Vec::new(),
            audio: Vec::new(),
        };
        let config = SetModelConfigOutcome {
            config_revision: ConfigRevision::new(9).unwrap(),
            changed: true,
            durability: Durability::Unknown,
            providers: Vec::new(),
            models: Vec::new(),
            routes,
        };
        assert_eq!(
            serde_json::to_value(&config).unwrap()["durability"],
            "unknown"
        );

        let credential = SetProviderCredentialOutcome {
            provider_id: "p".into(),
            has_api_key: true,
            credential_state: CredentialState::Configured,
            durability: Durability::Unknown,
            cleanup_pending: true,
        };
        assert_eq!(
            serde_json::to_value(&credential).unwrap()["durability"],
            "unknown"
        );

        let stale = SaveOutcome::SavedStale {
            saved_revision: DocumentRevision::new(1).unwrap(),
            current_revision: DocumentRevision::new(2).unwrap(),
            durability: Durability::Unknown,
            warning: Some(DesktopError::new(ErrorCode::IoError, None, "目录同步失败")),
            session: empty_session(),
        };
        let value = serde_json::to_value(&stale).unwrap();
        assert_eq!(value["kind"], "savedStale");
        assert_eq!(value["durability"], "unknown");
        assert_eq!(value["warning"]["code"], "IO_ERROR");
        assert_eq!(
            serde_json::to_value(Durability::BestEffort).unwrap(),
            "bestEffort"
        );
    }

    #[test]
    fn canvas_objects_preserve_extra_fields_at_every_boundary() {
        let json = r#"{
            "version":1,
            "id":"33333333-3333-4333-8333-333333333333",
            "name":"extra",
            "nodes":[{
                "type":"image","id":"n1","title":"node","x":1.0,"y":2.0,
                "imageLayers":[{
                    "id":"s1","name":"slice","kind":"photo",
                    "bounds":{"x":0.0,"y":0.0,"width":1.0,"height":1.0,"boundsExtra":true},
                    "sliceExtra":1
                }],
                "chatMessages":[{
                    "id":"m1","role":"user","content":"hi",
                    "createdAt":"2026-01-01T00:00:00.000Z","messageExtra":2
                }],
                "storyboardShots":[{
                    "id":"shot1","index":0,"title":"shot","prompt":"p",
                    "durationSeconds":1.5,"shotExtra":3
                }],
                "nodeExtra":4
            }],
            "connections":[{
                "id":"c1","from":"n1","to":"n1","connectionExtra":5
            }],
            "viewport":{"x":0.0,"y":0.0,"zoom":1.0,"viewportExtra":6},
            "updatedAt":"2026-01-01T00:00:00.000Z",
            "documentExtra":7
        }"#;
        let document: CanvasDocument = serde_json::from_str(json).unwrap();
        assert_eq!(document.extra["documentExtra"], 7);
        assert_eq!(document.viewport.extra["viewportExtra"], 6);
        assert_eq!(document.connections[0].extra["connectionExtra"], 5);
        let node = &document.nodes[0];
        assert_eq!(node.extra["nodeExtra"], 4);
        let layer = &node.image_layers.as_ref().unwrap()[0];
        assert_eq!(layer.extra["sliceExtra"], 1);
        assert_eq!(layer.bounds.extra["boundsExtra"], true);
        assert_eq!(
            node.chat_messages.as_ref().unwrap()[0].extra["messageExtra"],
            2
        );
        assert_eq!(
            node.storyboard_shots.as_ref().unwrap()[0].extra["shotExtra"],
            3
        );

        let bytes = serde_json::to_vec(&document).unwrap();
        let decoded: CanvasDocument = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            serde_json::to_value(&document).unwrap(),
            serde_json::to_value(&decoded).unwrap()
        );
    }

    fn test_layout(name: &str) -> NativeLayout {
        // The managed backend rejects raw system aliases such as /var; tests
        // use the real absolute path of the private temporary root.
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = base.join(format!("drawcanvas-core-api-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        NativeLayout::new(dir).unwrap()
    }

    fn open_storage(layout: &NativeLayout) -> FileStorage {
        FileStorage::open(layout).unwrap()
    }

    #[test]
    fn core_app_reports_catalog_status_without_fabricating_operations() {
        let layout = test_layout("catalog");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let status = app.catalog_status();
        assert!(status.valid);
        assert_eq!(app.catalog_model_count(), Some(51));
        assert_eq!(app.run_mode(), RunMode::Mock);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    struct FixedClock(String);

    impl crate::runtime::Clock for FixedClock {
        fn now(&self) -> String {
            self.0.clone()
        }

        fn monotonic_ms(&self) -> u64 {
            0
        }
    }

    struct MutableClock {
        millis: Mutex<i64>,
    }

    impl MutableClock {
        fn new(millis: i64) -> Self {
            Self {
                millis: Mutex::new(millis),
            }
        }

        fn advance(&self, delta: i64) {
            *self
                .millis
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) += delta;
        }
    }

    impl crate::runtime::Clock for MutableClock {
        fn now(&self) -> String {
            let millis = *self
                .millis
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            crate::runtime::format_rfc3339_millis(millis)
        }

        fn monotonic_ms(&self) -> u64 {
            let millis = *self
                .millis
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            u64::try_from(millis).unwrap_or(0)
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum FaultMode {
        None,
        AfterOnce,
        BeforeOnce,
        /// Fault only an atomic (task-table/document) write, never `write_new`.
        AfterAtomicOnce,
    }

    struct FaultStorage {
        inner: FileStorage,
        mode: Mutex<FaultMode>,
    }

    impl FaultStorage {
        fn new(layout: &NativeLayout, mode: FaultMode) -> Self {
            Self {
                inner: open_storage(layout),
                mode: Mutex::new(mode),
            }
        }

        fn set(&self, mode: FaultMode) {
            *self
                .mode
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = mode;
        }

        fn take(&self) -> FaultMode {
            let mut mode = self
                .mode
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let current = *mode;
            *mode = FaultMode::None;
            current
        }
    }

    impl crate::runtime::Storage for FaultStorage {
        fn list_files(
            &self,
            directory: ManagedDirectory,
            max_entries: usize,
        ) -> std::io::Result<crate::managed::DirectoryListing> {
            self.inner.list_files(directory, max_entries)
        }

        fn remove_document(
            &self,
            file: &ManagedFile,
            expected: Option<&[u8]>,
        ) -> Result<(), AtomicWriteError> {
            match self.take() {
                FaultMode::BeforeOnce => Err(AtomicWriteError::BeforeReplace(
                    std::io::Error::other("injected unlink failure"),
                )),
                FaultMode::AfterOnce | FaultMode::AfterAtomicOnce => {
                    self.inner.remove_document(file, expected)?;
                    Err(AtomicWriteError::AfterReplace(std::io::Error::other(
                        "injected directory sync failure",
                    )))
                }
                FaultMode::None => self.inner.remove_document(file, expected),
            }
        }
        fn export_document(&self, path: &Path, bytes: &[u8]) -> Result<(), AtomicWriteError> {
            match self.take() {
                FaultMode::BeforeOnce => Err(AtomicWriteError::BeforeReplace(
                    std::io::Error::other("injected export failure"),
                )),
                FaultMode::AfterOnce | FaultMode::AfterAtomicOnce => {
                    self.inner.export_document(path, bytes)?;
                    Err(AtomicWriteError::AfterReplace(std::io::Error::other(
                        "injected export sync failure",
                    )))
                }
                FaultMode::None => self.inner.export_document(path, bytes),
            }
        }

        fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> std::io::Result<Vec<u8>> {
            self.inner.read_bounded(file, max_bytes)
        }

        fn exists(&self, file: &ManagedFile) -> bool {
            self.inner.exists(file)
        }

        fn confirm_durable(&self, file: &ManagedFile) -> std::io::Result<()> {
            self.inner.confirm_durable(file)
        }

        fn write_atomic(
            &self,
            file: &ManagedFile,
            bytes: &[u8],
            policy: WritePolicy,
        ) -> Result<(), AtomicWriteError> {
            match self.take() {
                FaultMode::BeforeOnce => Err(AtomicWriteError::BeforeReplace(
                    std::io::Error::other("injected before replace"),
                )),
                FaultMode::AfterOnce | FaultMode::AfterAtomicOnce => {
                    self.inner.write_atomic(file, bytes, policy)?;
                    Err(AtomicWriteError::AfterReplace(std::io::Error::other(
                        "injected after replace",
                    )))
                }
                FaultMode::None => self.inner.write_atomic(file, bytes, policy),
            }
        }

        fn write_new(
            &self,
            file: &ManagedFile,
            bytes: &[u8],
            policy: WritePolicy,
        ) -> Result<(), NewWriteError> {
            let mode = *self
                .mode
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if mode == FaultMode::AfterAtomicOnce {
                return self.inner.write_new(file, bytes, policy);
            }
            match self.take() {
                FaultMode::BeforeOnce => Err(NewWriteError::BeforeReplace(std::io::Error::other(
                    "injected before replace",
                ))),
                FaultMode::AfterOnce => {
                    self.inner.write_new(file, bytes, policy)?;
                    Err(NewWriteError::AfterReplace(std::io::Error::other(
                        "injected after replace",
                    )))
                }
                FaultMode::AfterAtomicOnce | FaultMode::None => {
                    self.inner.write_new(file, bytes, policy)
                }
            }
        }
    }

    struct GateStorage {
        inner: FileStorage,
        entered: Arc<(Mutex<bool>, std::sync::Condvar)>,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }

    impl GateStorage {
        fn new(layout: &NativeLayout) -> Self {
            Self {
                inner: open_storage(layout),
                entered: Arc::new((Mutex::new(false), std::sync::Condvar::new())),
                release: Arc::new((Mutex::new(false), std::sync::Condvar::new())),
            }
        }

        fn wait_entered(&self) {
            let (lock, condition) = &*self.entered;
            let mut entered = lock.lock().unwrap_or_else(|p| p.into_inner());
            while !*entered {
                entered = condition
                    .wait_timeout(entered, std::time::Duration::from_secs(5))
                    .unwrap_or_else(|p| p.into_inner())
                    .0;
            }
        }

        fn allow_completion(&self) {
            let (lock, condition) = &*self.release;
            let mut release = lock.lock().unwrap_or_else(|p| p.into_inner());
            *release = true;
            condition.notify_all();
        }
    }

    impl crate::runtime::Storage for GateStorage {
        fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> std::io::Result<Vec<u8>> {
            self.inner.read_bounded(file, max_bytes)
        }

        fn exists(&self, file: &ManagedFile) -> bool {
            self.inner.exists(file)
        }

        fn confirm_durable(&self, file: &ManagedFile) -> std::io::Result<()> {
            self.inner.confirm_durable(file)
        }

        fn write_atomic(
            &self,
            file: &ManagedFile,
            bytes: &[u8],
            policy: WritePolicy,
        ) -> Result<(), AtomicWriteError> {
            {
                let (lock, condition) = &*self.entered;
                let mut entered = lock.lock().unwrap_or_else(|p| p.into_inner());
                *entered = true;
                condition.notify_all();
            }
            {
                let (lock, condition) = &*self.release;
                let mut release = lock.lock().unwrap_or_else(|p| p.into_inner());
                while !*release {
                    release = condition
                        .wait_timeout(release, std::time::Duration::from_secs(5))
                        .unwrap_or_else(|p| p.into_inner())
                        .0;
                }
            }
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
    }

    fn app_with_layout(layout: NativeLayout, storage: SharedStorage) -> CoreApp {
        CoreApp::with_io(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout,
            },
            Arc::new(FixedClock("2026-01-01T00:00:00.000Z".into())),
            storage,
        )
        .unwrap()
    }

    fn test_app_with(
        name: &str,
        make_storage: impl FnOnce(&NativeLayout) -> SharedStorage,
    ) -> (CoreApp, NativeLayout) {
        let layout = test_layout(name);
        let storage = make_storage(&layout);
        let app = app_with_layout(layout.clone(), storage);
        (app, layout)
    }

    #[test]
    fn deleting_another_saved_project_keeps_current_session_media_and_history() {
        let layout = test_layout("delete-project-scope");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let first = app
            .create_document(CreateDocumentRequest {
                name: Some("待删除".into()),
                document_id: None,
            })
            .unwrap();
        let second = app
            .create_document(CreateDocumentRequest {
                name: Some("保留".into()),
                document_id: None,
            })
            .unwrap();
        for document in [&first, &second] {
            app.save_document(SaveDocumentRequest {
                document_id: document.document_id.clone(),
                expected_revision: document.revision,
            })
            .unwrap();
        }
        app.close_document(CloseDocumentRequest {
            document_id: first.document_id.clone(),
            expected_revision: first.revision,
            discard_changes: false,
        })
        .unwrap();
        let first_file = layout
            .root()
            .join(format!("projects/{}.drawcanvas", first.document_id));
        let second_file = layout
            .root()
            .join(format!("projects/{}.drawcanvas", second.document_id));
        let second_bytes = std::fs::read(&second_file).unwrap();
        let media = layout
            .root()
            .join("library/images/00000000-0000-4000-8000-000000000001.png");
        let history = layout.root().join("history/synthetic-history.json");
        std::fs::write(&media, mock_png()).unwrap();
        std::fs::write(&history, b"[]").unwrap();
        let listing = app
            .list_documents(ListDocumentsRequest { limit: 100 })
            .unwrap();
        let target = listing
            .documents
            .iter()
            .find(|item| item.document_id == first.document_id)
            .unwrap();
        let deleted = app
            .delete_document(DeleteDocumentRequest {
                expected_external_sha256: None,
                document_id: target.document_id.clone(),
                expected_file_sha256: target.file_sha256.clone(),
                expected_revision: None,
                confirm_absence: false,
            })
            .unwrap();
        assert_eq!(deleted.durability, Durability::Synced);
        assert!(!deleted.session_closed);
        assert!(!first_file.exists());
        assert_eq!(std::fs::read(&second_file).unwrap(), second_bytes);
        assert_eq!(std::fs::read(media).unwrap(), mock_png());
        assert_eq!(std::fs::read(history).unwrap(), b"[]");
        assert_eq!(
            app.get_document_state(GetDocumentStateRequest {
                document_id: second.document_id
            })
            .unwrap()
            .session
            .revision,
            second.revision
        );
        assert_eq!(
            app.list_documents(ListDocumentsRequest { limit: 100 })
                .unwrap()
                .readable_count,
            1
        );
        assert_eq!(
            app.open_document(OpenDocumentRequest {
                document_id: first.document_id
            })
            .unwrap_err()
            .code(),
            ErrorCode::NotFound
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    fn delete_request(
        app: &CoreApp,
        id: &str,
        revision: Option<DocumentRevision>,
    ) -> DeleteDocumentRequest {
        let bytes = app
            .read_document_bytes(&app.document_file(id).unwrap())
            .unwrap();
        DeleteDocumentRequest {
            expected_external_sha256: app
                .read_recent_access()
                .unwrap()
                .0
                .external_confirmation(id)
                .map(|bytes| sha256_hex(&bytes)),
            document_id: id.into(),
            expected_file_sha256: sha256_hex(&bytes),
            expected_revision: revision,
            confirm_absence: false,
        }
    }

    #[test]
    fn active_project_deletion_checks_revisions_preserves_failures_and_cannot_resurrect() {
        let layout = test_layout("delete-active");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let app = app_with_layout(layout.clone(), storage.clone());
        let created = app
            .create_document(CreateDocumentRequest {
                name: Some("当前".into()),
                document_id: None,
            })
            .unwrap();
        app.save_document(SaveDocumentRequest {
            document_id: created.document_id.clone(),
            expected_revision: created.revision,
        })
        .unwrap();
        let request = delete_request(&app, &created.document_id, Some(created.revision));
        let path = layout
            .root()
            .join(format!("projects/{}.drawcanvas", created.document_id));
        let changed = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
                operation: GraphOperation::SetViewport {
                    viewport: CanvasViewport {
                        x: 10.0,
                        y: 20.0,
                        zoom: 1.0,
                        extra: BTreeMap::new(),
                    },
                },
            })
            .unwrap();
        assert_eq!(
            app.delete_document(request.clone()).unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        let mut dirty = request.clone();
        dirty.expected_revision = Some(changed.revision);
        assert_eq!(
            app.delete_document(dirty.clone()).unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        app.save_document(SaveDocumentRequest {
            document_id: created.document_id.clone(),
            expected_revision: changed.revision,
        })
        .unwrap();
        assert_eq!(
            app.delete_document(dirty).unwrap_err().code(),
            ErrorCode::StorageConflict,
            "changed file bytes need a new confirmation"
        );
        let request = delete_request(&app, &created.document_id, Some(changed.revision));
        let bytes = std::fs::read(&path).unwrap();
        storage.set(FaultMode::BeforeOnce);
        assert_eq!(
            app.delete_document(request.clone()).unwrap_err().code(),
            ErrorCode::IoError
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(
            app.get_document_state(GetDocumentStateRequest {
                document_id: created.document_id.clone()
            })
            .is_ok()
        );
        storage.set(FaultMode::AfterOnce);
        let deleted = app.delete_document(request.clone()).unwrap();
        assert_eq!(deleted.durability, Durability::Unknown);
        assert!(deleted.session_closed);
        assert!(!path.exists());
        assert_eq!(
            app.save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: changed.revision
            })
            .unwrap_err()
            .code(),
            ErrorCode::NotFound
        );
        let retry = DeleteDocumentRequest {
            expected_revision: None,
            confirm_absence: true,
            ..request.clone()
        };
        std::fs::write(&path, &bytes).unwrap();
        assert!(
            app.delete_document(retry.clone()).is_err(),
            "absence retry never deletes a reappeared file"
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        app.delete_document(DeleteDocumentRequest {
            expected_revision: None,
            ..request
        })
        .unwrap();
        assert_eq!(
            app.delete_document(retry).unwrap().durability,
            Durability::Synced
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn saving_admission_and_deletion_cannot_resurrect_a_retired_document() {
        let layout = test_layout("delete-save-admission");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: Some("并发保存".into()),
                document_id: None,
            })
            .unwrap();
        app.save_document(SaveDocumentRequest {
            document_id: created.document_id.clone(),
            expected_revision: created.revision,
        })
        .unwrap();
        let request = delete_request(&app, &created.document_id, Some(created.revision));
        let state = app.get_session(&created.document_id).unwrap();
        let blocked_state = state.lock().unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let saver = {
            let app = app.clone();
            let id = created.document_id.clone();
            std::thread::spawn(move || {
                started_tx.send(()).unwrap();
                app.save_document(SaveDocumentRequest {
                    document_id: id,
                    expected_revision: created.revision,
                })
            })
        };
        started_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        // Hold the document so save admission is deterministically in flight
        // while deletion races it, without a sleep or storage timing guess.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let admitted = loop {
            if matches!(
                app.inner.sessions.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ) {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
            std::thread::yield_now();
        };
        let deleter = {
            let app = app.clone();
            let request = request.clone();
            std::thread::spawn(move || app.delete_document(request))
        };
        drop(blocked_state);
        assert!(saver.join().unwrap().is_ok());
        let result = deleter.join().unwrap();
        assert!(
            admitted,
            "save admission must serialize with session retirement"
        );
        if let Err(error) = result {
            assert_eq!(error.code(), ErrorCode::StorageConflict);
            app.delete_document(request).unwrap();
        }
        assert!(
            !layout
                .root()
                .join(format!("projects/{}.drawcanvas", created.document_id))
                .exists()
        );
        assert!(
            app.get_document_state(GetDocumentStateRequest {
                document_id: created.document_id
            })
            .is_err()
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn deletion_refuses_links_changed_bytes_and_rebound_directories() {
        use std::os::unix::fs::symlink;
        for scenario in 0..3 {
            let layout = test_layout(&format!("delete-boundary-{scenario}"));
            let id = "00000000-0000-4000-8000-000000000001";
            let file_name = format!("{id}.drawcanvas");
            let target = layout.root().join("projects").join(&file_name);
            let outside = layout.root().join("outside");
            let target_hook = target.clone();
            let root_hook = layout.root().to_path_buf();
            let outside_hook = outside.clone();
            let hooks = crate::managed::TestHooks {
                before_remove: Some(Box::new(move |_| match scenario {
                    0 => {
                        std::fs::rename(&target_hook, target_hook.with_extension("original"))
                            .unwrap();
                        symlink(outside_hook.join(&file_name), &target_hook).unwrap();
                    }
                    1 => std::fs::write(&target_hook, b"external changed bytes").unwrap(),
                    _ => {
                        std::fs::rename(
                            root_hook.join("projects"),
                            root_hook.join("projects-original"),
                        )
                        .unwrap();
                        symlink(&outside_hook, root_hook.join("projects")).unwrap();
                    }
                })),
                ..Default::default()
            };
            let storage = Arc::new(FileStorage::open_with_hooks(&layout, hooks).unwrap());
            let app = app_with_layout(layout.clone(), storage);
            let created = app
                .create_document(CreateDocumentRequest {
                    name: Some("边界".into()),
                    document_id: Some(id.into()),
                })
                .unwrap();
            app.save_document(SaveDocumentRequest {
                document_id: id.into(),
                expected_revision: created.revision,
            })
            .unwrap();
            std::fs::create_dir(&outside).unwrap();
            let outside_file = outside.join(format!("{id}.drawcanvas"));
            std::fs::write(&outside_file, b"outside data").unwrap();
            let request = delete_request(&app, id, Some(created.revision));
            assert!(app.delete_document(request).is_err());
            assert_eq!(std::fs::read(&outside_file).unwrap(), b"outside data");
            assert!(
                app.get_document_state(GetDocumentStateRequest {
                    document_id: id.into()
                })
                .is_ok()
            );
            if scenario == 1 {
                assert_eq!(std::fs::read(&target).unwrap(), b"external changed bytes");
            }
            let _ = std::fs::remove_dir_all(layout.root());
        }
    }

    #[test]
    fn pending_generation_refuses_project_deletion_even_after_its_status_is_saved() {
        let (app, layout) = task_app(
            "delete-task",
            MockTaskBackend::success_after(std::time::Duration::ZERO),
            Arc::new(MutableClock::new(0)),
        );
        seed_image_task_config(&app);
        let id = image_task_document(&app);
        let task = app.submit_image_task(image_task_request(&id)).unwrap();
        let revision = app
            .get_document_state(GetDocumentStateRequest {
                document_id: id.clone(),
            })
            .unwrap()
            .session
            .revision;
        app.save_document(SaveDocumentRequest {
            document_id: id.clone(),
            expected_revision: revision,
        })
        .unwrap();
        let request = delete_request(&app, &id, Some(revision));
        assert_eq!(
            app.delete_document(request).unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        assert_eq!(
            app.get_task(GetTaskRequest {
                task_id: task.task_id
            })
            .unwrap()
            .task
            .state,
            TaskState::Queued
        );
        assert!(
            layout
                .root()
                .join(format!("projects/{id}.drawcanvas"))
                .exists()
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn grouping_is_one_history_step_and_save_reopen_preserves_media_bytes() {
        let layout = test_layout("group-images-roundtrip");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let source = layout.root().join("group-source.png");
        std::fs::write(&source, mock_png()).unwrap();
        let mut files = Vec::new();
        for _ in 0..2 {
            files.push(
                app.import_media(ImportMediaRequest {
                    source_path: source.to_string_lossy().into_owned(),
                })
                .unwrap()
                .file_name,
            );
        }
        let created = app
            .create_document(CreateDocumentRequest {
                name: Some("grouping".into()),
                document_id: None,
            })
            .unwrap();
        let id = created.document_id;
        let apply = |operation| {
            app.apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: app
                    .get_document_state(GetDocumentStateRequest {
                        document_id: id.clone(),
                    })
                    .unwrap()
                    .session
                    .revision,
                operation,
            })
            .unwrap()
        };
        for (i, file) in files.iter().enumerate() {
            apply(GraphOperation::AddNode {node:serde_json::from_value(serde_json::json!({"id":format!("image{i}"),"type":"image","title":format!("图片 {i}"),"x":i as f64*400.0,"y":20,"imageFileName":file,"future":{"keep":i}})).unwrap()});
        }
        apply(GraphOperation::AddNode {
            node: serde_json::from_value(
                serde_json::json!({"id":"g","type":"generator","title":"生成器","x":900,"y":20}),
            )
            .unwrap(),
        });
        apply(GraphOperation::Connect {
            from: "image0".into(),
            to: "g".into(),
        });
        let before = apply(GraphOperation::Connect {
            from: "image1".into(),
            to: "g".into(),
        });
        // A failed authoritative selection does not consume a step or revision.
        assert!(
            app.apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: before.revision,
                operation: GraphOperation::GroupImages {
                    node_ids: vec!["image0".into(), "g".into()]
                }
            })
            .is_err()
        );
        assert_eq!(
            app.get_document_state(GetDocumentStateRequest {
                document_id: id.clone()
            })
            .unwrap()
            .session,
            before.session
        );
        let grouped = apply(GraphOperation::GroupImages {
            node_ids: vec!["image1".into(), "image0".into()],
        });
        assert_eq!(grouped.revision.value(), before.revision.value() + 1);
        assert_eq!(grouped.session.undo_depth, before.session.undo_depth + 1);
        assert_eq!(grouped.document.nodes.len(), 2);
        assert_eq!(grouped.document.connections.len(), 1);
        let folder = grouped.document.nodes.last().unwrap();
        assert_eq!(folder.image_file_names.as_ref(), Some(&files));
        assert_eq!(grouped.document.connections[0].from, folder.id);
        let undone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: grouped.revision,
                redo: false,
            })
            .unwrap();
        let mut expected = before.document;
        expected.updated_at = undone.document.updated_at.clone();
        assert_eq!(undone.document, expected);
        let redone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: undone.revision,
                redo: true,
            })
            .unwrap();
        assert_eq!(redone.document.nodes, grouped.document.nodes);
        assert_eq!(redone.document.connections, grouped.document.connections);
        app.save_document(SaveDocumentRequest {
            document_id: id.clone(),
            expected_revision: redone.revision,
        })
        .unwrap();
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: redone.revision,
            discard_changes: false,
        })
        .unwrap();
        let reopened = app
            .open_document(OpenDocumentRequest { document_id: id })
            .unwrap();
        assert_eq!(reopened.document.nodes, grouped.document.nodes);
        assert_eq!(reopened.session.undo_depth, 0);
        for file in files {
            assert_eq!(
                app.read_image_media(ReadImageMediaRequest { file_name: file })
                    .unwrap()
                    .bytes,
                mock_png()
            );
        }
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn imported_image_batch_has_one_revision_and_history_step_and_persists_across_reopen() {
        let layout = test_layout("image-node-import");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let id = created.document_id;
        let apply = |operation| {
            let revision = app
                .get_document_state(GetDocumentStateRequest {
                    document_id: id.clone(),
                })
                .unwrap()
                .session
                .revision;
            app.apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: revision,
                operation,
            })
            .unwrap()
        };
        apply(GraphOperation::AddNode {
            node: document::empty_node(
                CanvasNodeType::Image,
                "i".into(),
                "empty".into(),
                10.0,
                20.0,
            ),
        });
        let before = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: id.clone(),
            })
            .unwrap();
        let source = layout.root().join("source.png");
        std::fs::write(&source, mock_png()).unwrap();
        let mut images = Vec::new();
        for title in ["first", "second"] {
            let media = app
                .import_media(ImportMediaRequest {
                    source_path: source.to_string_lossy().into_owned(),
                })
                .unwrap();
            images.push(ImportedImage {
                file_name: media.file_name,
                title: title.into(),
            });
        }
        let imported = apply(GraphOperation::ImportImagesIntoNode {
            node_id: "i".into(),
            images: images.clone(),
        });
        assert_eq!(
            imported.revision.value(),
            before.session.revision.value() + 1
        );
        assert_eq!(imported.session.undo_depth, before.session.undo_depth + 1);
        assert_eq!(imported.document.nodes.len(), 2);
        assert!(
            app.apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: before.session.revision,
                operation: GraphOperation::ImportImagesIntoNode {
                    node_id: "i".into(),
                    images
                }
            })
            .is_err()
        );
        assert_eq!(
            app.get_document_state(GetDocumentStateRequest {
                document_id: id.clone()
            })
            .unwrap()
            .session,
            imported.session
        );
        let undone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: imported.revision,
                redo: false,
            })
            .unwrap();
        assert_eq!(undone.document.nodes, before.document.nodes);
        let redone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: undone.revision,
                redo: true,
            })
            .unwrap();
        assert_eq!(redone.document.nodes, imported.document.nodes);
        app.save_document(SaveDocumentRequest {
            document_id: id.clone(),
            expected_revision: redone.revision,
        })
        .unwrap();
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: redone.revision,
            discard_changes: false,
        })
        .unwrap();
        let reopened = app
            .open_document(OpenDocumentRequest { document_id: id })
            .unwrap();
        assert_eq!(reopened.document.nodes, imported.document.nodes);
        assert_eq!(reopened.session.undo_depth, 0);
        for image in &reopened.document.nodes {
            assert_eq!(
                app.read_image_media(ReadImageMediaRequest {
                    file_name: image.image_file_name.clone().unwrap()
                })
                .unwrap()
                .bytes,
                mock_png()
            );
        }
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn clipboard_snapshot_pastes_one_atomic_history_step_with_fresh_ids_and_internal_edges() {
        let layout = test_layout("graph-clipboard-roundtrip");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: Some("clipboard".into()),
                document_id: None,
            })
            .unwrap();
        let id = created.document_id;
        let apply = |operation| {
            app.apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: app
                    .get_document_state(GetDocumentStateRequest {
                        document_id: id.clone(),
                    })
                    .unwrap()
                    .session
                    .revision,
                operation,
            })
            .unwrap()
        };
        for value in [
            serde_json::json!({"id":"p","type":"prompt","title":"提示词","subtitle":"COPIED\n你好","x":-100.5,"y":10,"width":300,"height":200,"generationBatchId":"old-batch","generationBatchIndex":2,"future":{"keep":true}}),
            serde_json::json!({"id":"g","type":"generator","title":"生成器","x":300,"y":100}),
            serde_json::json!({"id":"other","type":"generator","title":"外部节点","x":800,"y":100}),
        ] {
            apply(GraphOperation::AddNode {
                node: serde_json::from_value(value).unwrap(),
            });
        }
        apply(GraphOperation::Connect {
            from: "p".into(),
            to: "g".into(),
        });
        let original = apply(GraphOperation::Connect {
            from: "p".into(),
            to: "other".into(),
        });
        let copy = app
            .copy_graph_selection(CopyGraphSelectionRequest {
                document_id: id.clone(),
                expected_revision: original.revision,
                node_ids: vec!["g".into(), "p".into()],
            })
            .unwrap();
        assert!(copy.marker.starts_with("drawcanvas:nodes:"));
        assert_eq!((copy.nodes.len(), copy.connections.len()), (2, 1));
        assert_eq!(
            app.get_document_state(GetDocumentStateRequest {
                document_id: id.clone()
            })
            .unwrap()
            .session,
            original.session
        );
        let edited = apply(GraphOperation::UpdateNode {
            node_id: "p".into(),
            patch: NodePatch {
                subtitle: Patch::Set("CHANGED AFTER COPY".into()),
                ..NodePatch::default()
            },
        });
        let pasted = apply(GraphOperation::PasteNodes {
            selection: copy.clone(),
            x: 1000.0,
            y: 800.0,
        });
        assert_eq!(pasted.revision.value(), edited.revision.value() + 1);
        assert_eq!(pasted.session.undo_depth, edited.session.undo_depth + 1);
        assert_eq!(pasted.affected_node_ids.len(), 2);
        let p = &pasted.document.nodes[3];
        let g = &pasted.document.nodes[4];
        assert_eq!(p.subtitle.as_deref(), Some("COPIED\n你好"));
        assert_eq!(p.extra, copy.nodes[0].extra);
        assert_eq!((p.x, p.y, g.x, g.y), (664.0, 614.0, 1064.0, 704.0));
        assert_eq!(
            (p.generation_batch_id.as_ref(), p.generation_batch_index),
            (None, None)
        );
        assert_ne!(p.id, "p");
        assert_ne!(g.id, "g");
        let edge = &pasted.document.connections[2];
        assert_eq!((&edge.from, &edge.to), (&p.id, &g.id));
        assert!(edge.extra.is_empty());
        let undone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: pasted.revision,
                redo: false,
            })
            .unwrap();
        let mut expected = edited.document.clone();
        expected.updated_at = undone.document.updated_at.clone();
        assert_eq!(undone.document, expected);
        let second_copy = app
            .copy_graph_selection(CopyGraphSelectionRequest {
                document_id: id.clone(),
                expected_revision: undone.revision,
                node_ids: vec!["p".into()],
            })
            .unwrap();
        assert_ne!(second_copy.marker, copy.marker);
        assert_eq!(
            app.get_document_state(GetDocumentStateRequest {
                document_id: id.clone()
            })
            .unwrap()
            .session,
            undone.session
        );
        let redone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: undone.revision,
                redo: true,
            })
            .unwrap();
        assert_eq!(redone.document.nodes, pasted.document.nodes);
        assert_eq!(redone.document.connections, pasted.document.connections);
        app.save_document(SaveDocumentRequest {
            document_id: id.clone(),
            expected_revision: redone.revision,
        })
        .unwrap();
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: redone.revision,
            discard_changes: false,
        })
        .unwrap();
        let reopened = app
            .open_document(OpenDocumentRequest { document_id: id })
            .unwrap();
        assert_eq!(reopened.document.nodes, pasted.document.nodes);
        assert_eq!(reopened.session.undo_depth, 0);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn clipboard_rejects_stale_or_invalid_selection_and_paste_without_consuming_history() {
        let layout = test_layout("graph-clipboard-rejections");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let id = created.document_id;
        let added = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: created.revision,
                operation: GraphOperation::AddNode {
                    node: note_node("n", 0.0, 0.0),
                },
            })
            .unwrap();
        for ids in [vec![], vec!["missing".into()], vec!["n".into(), "n".into()]] {
            assert!(
                app.copy_graph_selection(CopyGraphSelectionRequest {
                    document_id: id.clone(),
                    expected_revision: added.revision,
                    node_ids: ids
                })
                .is_err()
            );
        }
        assert!(
            app.copy_graph_selection(CopyGraphSelectionRequest {
                document_id: id.clone(),
                expected_revision: created.revision,
                node_ids: vec!["n".into()]
            })
            .is_err()
        );
        let copy = app
            .copy_graph_selection(CopyGraphSelectionRequest {
                document_id: id.clone(),
                expected_revision: added.revision,
                node_ids: vec!["n".into()],
            })
            .unwrap();
        let mut dangling = copy.clone();
        dangling.connections.push(CanvasConnection {
            id: "dangling".into(),
            from: "n".into(),
            to: "missing".into(),
            extra: Default::default(),
        });
        let mut duplicate = copy.clone();
        duplicate.nodes.push(duplicate.nodes[0].clone());
        let mut missing_media = copy.clone();
        missing_media.nodes[0].image_file_name = Some("missing.png".into());
        let mut excessive = copy.clone();
        excessive.nodes = (0..500)
            .map(|i| {
                let mut n = copy.nodes[0].clone();
                n.id = format!("n{i}");
                n
            })
            .collect();
        for (selection, x) in [
            (copy, f64::NAN),
            (dangling, 0.0),
            (duplicate, 0.0),
            (missing_media, 0.0),
            (excessive, 0.0),
        ] {
            assert!(
                app.apply_graph_operation(ApplyGraphOperationRequest {
                    document_id: id.clone(),
                    expected_revision: added.revision,
                    operation: GraphOperation::PasteNodes {
                        selection,
                        x,
                        y: 0.0
                    }
                })
                .is_err()
            );
            let state = app
                .get_document_snapshot(GetDocumentSnapshotRequest {
                    document_id: id.clone(),
                })
                .unwrap();
            assert_eq!(state.document, added.document);
            assert_eq!(state.session, added.session);
        }
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn graph_history_restores_nodes_edges_and_tokens_without_rewinding_viewport_or_revision() {
        let layout = test_layout("graph-history-roundtrip");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: Some("history".into()),
                document_id: None,
            })
            .unwrap();
        let id = created.document_id;
        let apply = |operation| {
            app.apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: app
                    .get_document_state(GetDocumentStateRequest {
                        document_id: id.clone(),
                    })
                    .unwrap()
                    .session
                    .revision,
                operation,
            })
            .unwrap()
        };
        for (node_id, kind) in [("p", "prompt"), ("g", "generator")] {
            apply(GraphOperation::AddNode { node: serde_json::from_value(serde_json::json!({"id":node_id,"type":kind,"title":node_id,"x":0,"y":0,"future":{"keep":true}})).unwrap() });
        }
        let connected = apply(GraphOperation::Connect {
            from: "p".into(),
            to: "g".into(),
        });
        let edge = connected.document.connections[0].clone();
        app.save_document(SaveDocumentRequest {
            document_id: id.clone(),
            expected_revision: connected.revision,
        })
        .unwrap();
        let token = app.node_lifecycle_token(&id, "p");
        let deleted = apply(GraphOperation::DeleteNodes {
            node_ids: vec!["p".into()],
        });
        let undo = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: deleted.revision,
                redo: false,
            })
            .unwrap();
        assert_eq!(undo.document.connections, vec![edge.clone()]);
        assert_eq!(undo.document.nodes[0].extra["future"]["keep"], true);
        assert_ne!(
            app.node_lifecycle_token(&id, "p"),
            token,
            "restored nodes are a new incarnation for late task results"
        );
        assert_eq!(undo.revision.value(), deleted.revision.value() + 1);
        assert!(undo.session.needs_save);
        assert_eq!(
            undo.session.last_confirmed_revision,
            Some(connected.revision)
        );
        let viewport = apply(GraphOperation::SetViewport {
            viewport: CanvasViewport {
                x: 123.0,
                y: -87.0,
                zoom: 0.6,
                extra: BTreeMap::new(),
            },
        });
        assert_eq!(
            (viewport.session.undo_depth, viewport.session.redo_depth),
            (undo.session.undo_depth, 1)
        );
        let disconnected = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: viewport.revision,
                redo: false,
            })
            .unwrap();
        assert!(disconnected.document.connections.is_empty());
        let redone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: disconnected.revision,
                redo: true,
            })
            .unwrap();
        assert_eq!(redone.document.connections, vec![edge]);
        assert_eq!(redone.document.viewport, viewport.document.viewport);
        assert_eq!(redone.document.id, id);
        assert_eq!(redone.document.name, "history");
        app.save_document(SaveDocumentRequest {
            document_id: id.clone(),
            expected_revision: redone.revision,
        })
        .unwrap();
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: redone.revision,
            discard_changes: false,
        })
        .unwrap();
        let reopened = app
            .open_document(OpenDocumentRequest { document_id: id })
            .unwrap();
        assert_eq!(reopened.document.nodes, redone.document.nodes);
        assert_eq!(reopened.document.connections, redone.document.connections);
        assert_eq!(
            (reopened.session.undo_depth, reopened.session.redo_depth),
            (0, 0)
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn graph_history_noops_conflicts_and_new_edit_branch_do_not_consume_the_wrong_step() {
        let layout = test_layout("graph-history-branch");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let id = created.document_id;
        let node: CanvasNode = serde_json::from_value(
            serde_json::json!({"id":"n","type":"note","title":"note","x":0,"y":0}),
        )
        .unwrap();
        let added = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: created.revision,
                operation: GraphOperation::AddNode { node },
            })
            .unwrap();
        assert_eq!(
            app.move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: created.revision,
                redo: false
            })
            .unwrap_err()
            .code(),
            ErrorCode::StorageConflict
        );
        let undone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: added.revision,
                redo: false,
            })
            .unwrap();
        let empty = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: undone.revision,
                redo: false,
            })
            .unwrap();
        assert_eq!(empty.revision, undone.revision);
        assert_eq!(empty.session.redo_depth, 1);
        let noop = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: empty.revision,
                operation: GraphOperation::DeleteNodes {
                    node_ids: vec!["absent".into()],
                },
            })
            .unwrap();
        assert_eq!(noop.session.redo_depth, 1);
        let node: CanvasNode = serde_json::from_value(
            serde_json::json!({"id":"branch","type":"prompt","title":"new branch","x":5,"y":7}),
        )
        .unwrap();
        let branch = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: noop.revision,
                operation: GraphOperation::AddNode { node },
            })
            .unwrap();
        assert_eq!(branch.session.redo_depth, 0);
        let no_redo = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id,
                expected_revision: branch.revision,
                redo: true,
            })
            .unwrap();
        assert_eq!(no_redo.document.nodes[0].id, "branch");
        assert_eq!(no_redo.revision, branch.revision);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn graph_history_keeps_unknown_save_responsibility_until_an_actual_save() {
        let layout = test_layout("graph-history-save-warning");
        let app = app_with_layout(
            layout.clone(),
            Arc::new(FaultStorage::new(&layout, FaultMode::AfterOnce)),
        );
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let id = created.document_id;
        let node = serde_json::from_value(
            serde_json::json!({"id":"n","type":"note","title":"note","x":0,"y":0}),
        )
        .unwrap();
        let added = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: created.revision,
                operation: GraphOperation::AddNode { node },
            })
            .unwrap();
        assert!(matches!(
            app.save_document(SaveDocumentRequest {
                document_id: id.clone(),
                expected_revision: added.revision
            })
            .unwrap(),
            SaveOutcome::SavedWithUnknownDurability { .. }
        ));
        let undone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: added.revision,
                redo: false,
            })
            .unwrap();
        assert!(undone.session.save_warning && undone.session.needs_save);
        assert_eq!(undone.session.last_replaced_revision, Some(added.revision));
        assert!(matches!(
            app.save_document(SaveDocumentRequest {
                document_id: id.clone(),
                expected_revision: undone.revision
            })
            .unwrap(),
            SaveOutcome::Saved { .. }
        ));
        assert!(
            !app.get_document_state(GetDocumentStateRequest { document_id: id })
                .unwrap()
                .session
                .save_warning
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn graph_history_refuses_active_tasks_and_clears_snapshots_on_status_writeback() {
        let (app, layout) = task_app(
            "graph-history-tasks",
            MockTaskBackend::success_after(std::time::Duration::ZERO),
            Arc::new(MutableClock::new(0)),
        );
        seed_image_task_config(&app);
        let id = image_task_document(&app);
        let task = app.submit_image_task(image_task_request(&id)).unwrap();
        let before = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: id.clone(),
            })
            .unwrap();
        assert_eq!(
            before.session.undo_depth, 0,
            "registration status is a history barrier"
        );
        let moved = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: before.session.revision,
                operation: GraphOperation::MoveNode {
                    node_id: "image-task-fixture".into(),
                    x: 51.0,
                    y: 52.0,
                },
            })
            .unwrap();
        assert_eq!(
            app.move_graph_history(MoveGraphHistoryRequest {
                document_id: id.clone(),
                expected_revision: moved.revision,
                redo: false
            })
            .unwrap_err()
            .code(),
            ErrorCode::StorageConflict
        );
        app.cancel_task(CancelTaskRequest {
            task_id: task.task_id,
        })
        .unwrap();
        let cancelled = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: id.clone(),
            })
            .unwrap();
        assert_eq!(
            (cancelled.session.undo_depth, cancelled.session.redo_depth),
            (0, 0)
        );
        let moved = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: cancelled.session.revision,
                operation: GraphOperation::MoveNode {
                    node_id: "image-task-fixture".into(),
                    x: 81.0,
                    y: 82.0,
                },
            })
            .unwrap();
        let undone = app
            .move_graph_history(MoveGraphHistoryRequest {
                document_id: id,
                expected_revision: moved.revision,
                redo: false,
            })
            .unwrap();
        assert_eq!(
            undone.document.nodes[0].generation_status,
            cancelled.document.nodes[0].generation_status
        );
        assert_eq!(
            undone.document.nodes[0].generation_error,
            cancelled.document.nodes[0].generation_error
        );
        assert_eq!(undone.document.nodes[0].x, 51.0);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn project_file_open_reuses_uuid_identity_and_preserves_autosave_across_restart() {
        let layout = test_layout("file-open-identity");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let (source, original) = external_project_fixture(&layout);
        let request = || ImportDocumentRequest {
            source_path: source.to_str().unwrap().into(),
        };
        let first = app.open_project_file(request()).unwrap();
        let id = first.opened.document_id.clone();
        assert_eq!(id, first.external_source.source_document_id);
        assert!(!first.already_open);
        assert!(
            !first
                .opened
                .diagnostics
                .iter()
                .any(|item| item.code == ImportDiagnosticCode::DocumentIdReassigned)
        );
        let edit = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: id.clone(),
                expected_revision: first.opened.revision,
                operation: GraphOperation::SetViewport {
                    viewport: CanvasViewport {
                        x: 123.5,
                        y: -42.0,
                        zoom: 0.75,
                        extra: BTreeMap::new(),
                    },
                },
            })
            .unwrap();
        let duplicate = app.open_project_file(request()).unwrap();
        assert!(duplicate.already_open);
        assert_eq!(duplicate.opened.revision, edit.revision);
        assert!(duplicate.opened.session.needs_save);
        assert_eq!(duplicate.opened.document.viewport.x, 123.5);
        app.record_document_access(RecordDocumentAccessRequest {
            document_id: id.clone(),
            reason: DocumentAccessReason::Opened,
            external_source: Some(first.external_source),
        })
        .unwrap();
        app.save_document(SaveDocumentRequest {
            document_id: id.clone(),
            expected_revision: edit.revision,
        })
        .unwrap();
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: edit.revision,
            discard_changes: false,
        })
        .unwrap();
        let managed = layout.root().join(format!("projects/{id}.drawcanvas"));
        let saved = std::fs::read(&managed).unwrap();
        drop(app);
        let restarted = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let copy = source.with_file_name("relocated.json");
        std::fs::write(&copy, &original).unwrap();
        let reopened = restarted
            .open_project_file(ImportDocumentRequest {
                source_path: copy.to_str().unwrap().into(),
            })
            .unwrap();
        assert_eq!(reopened.opened.document_id, id);
        assert!(!reopened.already_open);
        assert_eq!(
            reopened.opened.document.viewport.x, 123.5,
            "saved edits beat older external contents"
        );
        assert_eq!(std::fs::read(&managed).unwrap(), saved);
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert_eq!(std::fs::read(&copy).unwrap(), original);
        assert_eq!(
            restarted
                .list_documents(ListDocumentsRequest { limit: 100 })
                .unwrap()
                .readable_count,
            1
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn project_file_open_resolves_legacy_non_uuid_sources_and_restores_the_same_native_id() {
        let layout = test_layout("file-open-legacy-id");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let (source, _) = external_project_fixture(&layout);
        let mut value: Value = serde_json::from_slice(&std::fs::read(&source).unwrap()).unwrap();
        value["id"] = Value::String("legacy-canvas/../画布".into());
        let original = serde_json::to_vec(&value).unwrap();
        std::fs::write(&source, &original).unwrap();
        // Simulate an already-adopted import from the previous native version.
        let imported = app
            .import_document(ImportDocumentRequest {
                source_path: source.to_str().unwrap().into(),
            })
            .unwrap();
        let id = imported.document_id.clone();
        app.record_document_access(RecordDocumentAccessRequest {
            document_id: id.clone(),
            reason: DocumentAccessReason::Opened,
            external_source: Some(ExternalProjectSource {
                path: source.to_str().unwrap().into(),
                source_document_id: imported.source_document_id,
            }),
        })
        .unwrap();
        let exported_path = layout.root().with_extension("identity-export.drawcanvas");
        app.export_document(ExportDocumentRequest {
            document_id: id.clone(),
            expected_revision: imported.revision,
            target_path: exported_path.to_str().unwrap().into(),
        })
        .unwrap();
        let exported_bytes = std::fs::read(&exported_path).unwrap();
        app.record_document_access(RecordDocumentAccessRequest {
            document_id: id.clone(),
            reason: DocumentAccessReason::Saved,
            external_source: Some(ExternalProjectSource {
                path: exported_path.to_str().unwrap().into(),
                source_document_id: id.clone(),
            }),
        })
        .unwrap();
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: imported.revision,
            discard_changes: false,
        })
        .unwrap();
        drop(app);
        let restarted = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let request = || ImportDocumentRequest {
            source_path: source.to_str().unwrap().into(),
        };
        let reopened = restarted.open_project_file(request()).unwrap();
        assert_eq!(reopened.opened.document_id, id);
        restarted
            .close_document(CloseDocumentRequest {
                document_id: id.clone(),
                expected_revision: reopened.opened.revision,
                discard_changes: false,
            })
            .unwrap();
        std::fs::remove_file(layout.root().join(format!("projects/{id}.drawcanvas"))).unwrap();
        let restored = restarted.open_project_file(request()).unwrap();
        assert_eq!(restored.opened.document_id, id);
        assert_eq!(restored.opened.document.nodes.len(), 1);
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert_eq!(
            restarted
                .list_documents(ListDocumentsRequest { limit: 100 })
                .unwrap()
                .readable_count,
            1
        );
        assert_eq!(std::fs::read(&exported_path).unwrap(), exported_bytes);
        let _ = std::fs::remove_file(exported_path);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn project_file_open_refuses_ambiguous_legacy_copies_and_unreadable_identity_index() {
        let layout = test_layout("file-open-ambiguous");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let (source, original) = external_project_fixture(&layout);
        let request = || ImportDocumentRequest {
            source_path: source.to_str().unwrap().into(),
        };
        let mut copies = Vec::new();
        for _ in 0..2 {
            let imported = app.import_document(request()).unwrap();
            app.record_document_access(RecordDocumentAccessRequest {
                document_id: imported.document_id.clone(),
                reason: DocumentAccessReason::Opened,
                external_source: Some(ExternalProjectSource {
                    path: source.to_str().unwrap().into(),
                    source_document_id: imported.source_document_id,
                }),
            })
            .unwrap();
            app.close_document(CloseDocumentRequest {
                document_id: imported.document_id.clone(),
                expected_revision: imported.revision,
                discard_changes: false,
            })
            .unwrap();
            let path = layout
                .root()
                .join(format!("projects/{}.drawcanvas", imported.document_id));
            copies.push((path.clone(), std::fs::read(path).unwrap()));
        }
        assert_eq!(
            app.open_project_file(request()).unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        let index = layout.root().join("projects/recent-access.json");
        let future = br#"{"schemaVersion":2,"projects":[]}"#;
        std::fs::write(&index, future).unwrap();
        assert!(app.open_project_file(request()).is_err());
        assert_eq!(std::fs::read(index).unwrap(), future);
        for (path, bytes) in copies {
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
        assert_eq!(std::fs::read(source).unwrap(), original);
        assert!(app.sessions().is_empty());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn project_file_open_never_overwrites_an_unreadable_managed_copy() {
        let layout = test_layout("file-open-unreadable-copy");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let (source, original) = external_project_fixture(&layout);
        let request = || ImportDocumentRequest {
            source_path: source.to_str().unwrap().into(),
        };
        let first = app.open_project_file(request()).unwrap();
        let id = first.opened.document_id;
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: first.opened.revision,
            discard_changes: false,
        })
        .unwrap();
        let managed = layout.root().join(format!("projects/{id}.drawcanvas"));
        std::fs::write(&managed, b"corrupted working copy").unwrap();
        assert_eq!(
            app.open_project_file(request()).unwrap_err().code(),
            ErrorCode::InvalidFile
        );
        assert_eq!(std::fs::read(&managed).unwrap(), b"corrupted working copy");
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert!(app.sessions().is_empty());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn exported_external_reference_restores_without_changing_its_document_identity() {
        let layout = test_layout("external-export-restore");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: Some("导出后恢复".into()),
                document_id: None,
            })
            .unwrap();
        let id = created.document_id.clone();
        app.save_document(SaveDocumentRequest {
            document_id: id.clone(),
            expected_revision: created.revision,
        })
        .unwrap();
        let target = layout.root().with_extension("drawcanvas");
        app.export_document(ExportDocumentRequest {
            document_id: id.clone(),
            expected_revision: created.revision,
            target_path: target.to_str().unwrap().into(),
        })
        .unwrap();
        let exported = std::fs::read(&target).unwrap();
        app.record_document_access(RecordDocumentAccessRequest {
            document_id: id.clone(),
            reason: DocumentAccessReason::Saved,
            external_source: Some(ExternalProjectSource {
                path: target.to_str().unwrap().into(),
                source_document_id: id.clone(),
            }),
        })
        .unwrap();
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: created.revision,
            discard_changes: false,
        })
        .unwrap();
        std::fs::remove_file(layout.root().join(format!("projects/{id}.drawcanvas"))).unwrap();
        let restored = app
            .open_recent_document(OpenRecentDocumentRequest {
                document_id: id.clone(),
            })
            .unwrap();
        assert_eq!(restored.opened.document_id, id);
        assert!(
            !restored
                .opened
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == ImportDiagnosticCode::DocumentIdReassigned)
        );
        assert_eq!(std::fs::read(&target).unwrap(), exported);
        let _ = std::fs::remove_file(target);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn external_restore_refuses_unconfirmed_task_recovery_after_restart() {
        for method in 0..2 {
            let clock = Arc::new(MutableClock::new(
                task_store::parse_timestamp_millis("2026-01-01T00:00:00.000Z").unwrap(),
            ));
            let (app, layout) = task_app(
                &format!("external-restore-task-{method}"),
                MockTaskBackend::success_after(std::time::Duration::ZERO),
                clock,
            );
            seed_image_task_config(&app);
            let id = image_task_document(&app);
            app.submit_image_task(image_task_request(&id)).unwrap();
            let revision = app
                .get_document_state(GetDocumentStateRequest {
                    document_id: id.clone(),
                })
                .unwrap()
                .session
                .revision;
            app.save_document(SaveDocumentRequest {
                document_id: id.clone(),
                expected_revision: revision,
            })
            .unwrap();
            let source = layout.root().with_extension("drawcanvas");
            app.export_document(ExportDocumentRequest {
                document_id: id.clone(),
                expected_revision: revision,
                target_path: source.to_str().unwrap().into(),
            })
            .unwrap();
            let original = std::fs::read(&source).unwrap();
            app.record_document_access(RecordDocumentAccessRequest {
                document_id: id.clone(),
                reason: DocumentAccessReason::Saved,
                external_source: Some(ExternalProjectSource {
                    path: source.to_str().unwrap().into(),
                    source_document_id: id.clone(),
                }),
            })
            .unwrap();
            drop(app);
            let managed = layout.root().join(format!("projects/{id}.drawcanvas"));
            std::fs::remove_file(&managed).unwrap();
            let restarted = app_with_layout(
                layout.clone(),
                Arc::new(FaultStorage::new(&layout, FaultMode::AfterOnce)),
            );
            let error = if method == 0 {
                restarted
                    .open_recent_document(OpenRecentDocumentRequest { document_id: id })
                    .unwrap_err()
            } else {
                restarted
                    .open_project_file(ImportDocumentRequest {
                        source_path: source.to_str().unwrap().into(),
                    })
                    .unwrap_err()
            };
            assert_eq!(error.code(), ErrorCode::StorageConflict);
            assert!(!managed.exists());
            assert_eq!(std::fs::read(&source).unwrap(), original);
            let _ = std::fs::remove_file(source);
            let _ = std::fs::remove_dir_all(layout.root());
        }
    }

    #[test]
    fn external_recent_project_restores_a_missing_copy_with_the_same_native_identity() {
        let layout = test_layout("external-recent-restore");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let (source, original) = external_project_fixture(&layout);
        let imported = app
            .import_document(ImportDocumentRequest {
                source_path: source.to_str().unwrap().into(),
            })
            .unwrap();
        let native_id = imported.document_id.clone();
        assert_ne!(native_id, imported.source_document_id);
        let origin = ExternalProjectSource {
            path: source.to_str().unwrap().into(),
            source_document_id: imported.source_document_id,
        };
        app.record_document_access(RecordDocumentAccessRequest {
            document_id: native_id.clone(),
            reason: DocumentAccessReason::Opened,
            external_source: Some(origin),
        })
        .unwrap();
        app.close_document(CloseDocumentRequest {
            document_id: native_id.clone(),
            expected_revision: imported.revision,
            discard_changes: false,
        })
        .unwrap();
        drop(app);
        let restarted = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let before = restarted
            .list_documents(ListDocumentsRequest { limit: 100 })
            .unwrap();
        assert_eq!(before.readable_count, 1);
        assert_eq!(before.documents[0].location, RecentProjectLocation::File);
        assert!(before.documents[0].external_sha256.is_some());
        let managed = layout
            .root()
            .join(format!("projects/{native_id}.drawcanvas"));
        std::fs::remove_file(&managed).unwrap();
        let fallback = restarted
            .list_documents(ListDocumentsRequest { limit: 100 })
            .unwrap();
        assert_eq!(fallback.readable_count, 1);
        assert_eq!(fallback.documents[0].document_id, native_id);
        let budget = restarted
            .list_documents_bounded(ListDocumentsRequest { limit: 100 }, 32)
            .unwrap();
        assert!(!budget.complete);
        assert_eq!(
            budget.unreadable_count, 0,
            "a budget limit does not prove a corrupt source"
        );
        let restored = restarted
            .open_recent_document(OpenRecentDocumentRequest {
                document_id: native_id.clone(),
            })
            .unwrap();
        assert_eq!(restored.opened.document_id, native_id);
        assert_eq!(restored.opened.document.nodes.len(), 1);
        assert!(restored.external_source.is_some());
        assert!(!restored.opened.session.needs_save && !restored.opened.session.save_warning);
        assert!(managed.is_file());
        assert_eq!(std::fs::read(source).unwrap(), original);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    fn external_project_fixture(layout: &NativeLayout) -> (PathBuf, Vec<u8>) {
        let folder = layout.root().join("external-source");
        std::fs::create_dir_all(&folder).unwrap();
        let source = folder.join("source.drawcanvas");
        let mut document = document::new_document(
            "55555555-5555-4555-8555-555555555555".into(),
            "外部原项目".into(),
            "2026-01-01T00:00:00.000Z".into(),
        );
        document.nodes.push(serde_json::from_value(serde_json::json!({"id":"external-note","type":"note","title":"保留原文件","x":0,"y":0,"prompt":"external source"})).unwrap());
        let bytes = serde_json::to_vec(&document).unwrap();
        std::fs::write(&source, &bytes).unwrap();
        (source, bytes)
    }

    #[test]
    fn deleting_external_recent_projects_keeps_originals_and_checks_reference_changes() {
        let layout = test_layout("external-recent-delete");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let (source, original) = external_project_fixture(&layout);
        let imported = app
            .import_document(ImportDocumentRequest {
                source_path: source.to_str().unwrap().into(),
            })
            .unwrap();
        let id = imported.document_id.clone();
        let attach = |path: &Path| RecordDocumentAccessRequest {
            document_id: id.clone(),
            reason: DocumentAccessReason::Opened,
            external_source: Some(ExternalProjectSource {
                path: path.to_str().unwrap().into(),
                source_document_id: imported.source_document_id.clone(),
            }),
        };
        app.record_document_access(attach(&source)).unwrap();
        let stale = delete_request(&app, &id, Some(imported.revision));
        let second = source.with_file_name("second.drawcanvas");
        std::fs::write(&second, &original).unwrap();
        app.record_document_access(attach(&second)).unwrap();
        assert_eq!(
            app.delete_document(stale).unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        let request = delete_request(&app, &id, Some(imported.revision));
        let removed = app.delete_document(request.clone()).unwrap();
        assert!(removed.session_closed);
        assert_eq!(removed.durability, Durability::Synced);
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert_eq!(std::fs::read(&second).unwrap(), original);
        assert_eq!(
            app.list_documents(ListDocumentsRequest { limit: 100 })
                .unwrap()
                .readable_count,
            0
        );
        assert_eq!(
            app.open_recent_document(OpenRecentDocumentRequest {
                document_id: id.clone()
            })
            .unwrap_err()
            .code(),
            ErrorCode::NotFound
        );
        assert_eq!(
            app.record_document_access(RecordDocumentAccessRequest {
                document_id: id,
                reason: DocumentAccessReason::Opened,
                external_source: None
            })
            .unwrap_err()
            .code(),
            ErrorCode::NotFound
        );
        assert_eq!(
            app.delete_document(DeleteDocumentRequest {
                expected_revision: None,
                confirm_absence: true,
                ..request
            })
            .unwrap()
            .durability,
            Durability::Synced
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn external_recent_metadata_failure_after_unlink_is_unknown_and_retry_never_deletes_source() {
        for (label, fault) in [
            ("before", FaultMode::BeforeOnce),
            ("after", FaultMode::AfterOnce),
        ] {
            let layout = test_layout(&format!("external-delete-index-{label}"));
            let slot = Arc::new(std::sync::OnceLock::<std::sync::Weak<FaultStorage>>::new());
            let hook_slot = slot.clone();
            let mut injected = false;
            let storage = Arc::new(FaultStorage {
                inner: FileStorage::open_with_hooks(
                    &layout,
                    crate::managed::TestHooks {
                        before_remove: Some(Box::new(move |_| {
                            if !injected {
                                injected = true;
                                hook_slot.get().unwrap().upgrade().unwrap().set(fault);
                            }
                        })),
                        ..Default::default()
                    },
                )
                .unwrap(),
                mode: Mutex::new(FaultMode::None),
            });
            assert!(slot.set(Arc::downgrade(&storage)).is_ok());
            let app = app_with_layout(layout.clone(), storage);
            let (source, original) = external_project_fixture(&layout);
            let imported = app
                .import_document(ImportDocumentRequest {
                    source_path: source.to_str().unwrap().into(),
                })
                .unwrap();
            let id = imported.document_id.clone();
            app.record_document_access(RecordDocumentAccessRequest {
                document_id: id.clone(),
                reason: DocumentAccessReason::Opened,
                external_source: Some(ExternalProjectSource {
                    path: source.to_str().unwrap().into(),
                    source_document_id: imported.source_document_id,
                }),
            })
            .unwrap();
            let request = delete_request(&app, &id, Some(imported.revision));
            let result = app.delete_document(request.clone()).unwrap();
            assert_eq!(result.durability, Durability::Unknown);
            assert!(result.session_closed);
            assert!(
                !layout
                    .root()
                    .join(format!("projects/{id}.drawcanvas"))
                    .exists()
            );
            assert!(
                app.get_document_state(GetDocumentStateRequest { document_id: id })
                    .is_err()
            );
            assert_eq!(
                app.list_documents(ListDocumentsRequest { limit: 100 })
                    .unwrap()
                    .readable_count,
                usize::from(fault == FaultMode::BeforeOnce)
            );
            assert_eq!(
                app.delete_document(DeleteDocumentRequest {
                    expected_revision: None,
                    confirm_absence: true,
                    ..request
                })
                .unwrap()
                .durability,
                Durability::Synced
            );
            assert!(
                app.list_documents(ListDocumentsRequest { limit: 100 })
                    .unwrap()
                    .documents
                    .is_empty()
            );
            assert_eq!(std::fs::read(source).unwrap(), original);
            let _ = std::fs::remove_dir_all(layout.root());
        }
    }

    #[cfg(unix)]
    #[test]
    fn external_recent_sources_reject_links_and_changed_ids_without_replacing_a_copy() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("external-source-guards");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let (source, original) = external_project_fixture(&layout);
        let imported = app
            .import_document(ImportDocumentRequest {
                source_path: source.to_str().unwrap().into(),
            })
            .unwrap();
        let id = imported.document_id.clone();
        let origin = ExternalProjectSource {
            path: source.to_str().unwrap().into(),
            source_document_id: imported.source_document_id,
        };
        app.record_document_access(RecordDocumentAccessRequest {
            document_id: id.clone(),
            reason: DocumentAccessReason::Opened,
            external_source: Some(origin.clone()),
        })
        .unwrap();
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: imported.revision,
            discard_changes: false,
        })
        .unwrap();
        let outside = source.with_file_name("outside.drawcanvas");
        std::fs::rename(&source, &outside).unwrap();
        symlink(&outside, &source).unwrap();
        assert!(
            app.record_document_access(RecordDocumentAccessRequest {
                document_id: id.clone(),
                reason: DocumentAccessReason::Opened,
                external_source: Some(origin)
            })
            .is_err()
        );
        let fallback = app
            .list_documents(ListDocumentsRequest { limit: 100 })
            .unwrap();
        assert_eq!(
            fallback.documents[0].location,
            RecentProjectLocation::Autosave
        );
        let opened = app
            .open_recent_document(OpenRecentDocumentRequest {
                document_id: id.clone(),
            })
            .unwrap();
        assert!(
            opened.external_source.is_none(),
            "read the intact autosave without following the source link"
        );
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: opened.opened.revision,
            discard_changes: false,
        })
        .unwrap();
        std::fs::remove_file(&source).unwrap();
        let mut changed: Value = serde_json::from_slice(&original).unwrap();
        changed["id"] = Value::String("66666666-6666-4666-8666-666666666666".into());
        let changed = serde_json::to_vec(&changed).unwrap();
        std::fs::write(&source, &changed).unwrap();
        let managed = layout.root().join(format!("projects/{id}.drawcanvas"));
        let saved = std::fs::read(&managed).unwrap();
        // A valid managed copy always wins, including after the original changes.
        let opened = app
            .open_recent_document(OpenRecentDocumentRequest {
                document_id: id.clone(),
            })
            .unwrap();
        assert_eq!(std::fs::read(&managed).unwrap(), saved);
        app.close_document(CloseDocumentRequest {
            document_id: id.clone(),
            expected_revision: opened.opened.revision,
            discard_changes: false,
        })
        .unwrap();
        std::fs::remove_file(&managed).unwrap();
        assert_eq!(
            app.open_recent_document(OpenRecentDocumentRequest { document_id: id })
                .unwrap_err()
                .code(),
            ErrorCode::StorageConflict
        );
        assert!(!managed.exists());
        assert_eq!(std::fs::read(source).unwrap(), changed);
        assert_eq!(std::fs::read(outside).unwrap(), original);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn recent_access_survives_restart_without_editing_or_confirming_the_document() {
        let layout = test_layout("access-restart");
        let clock = Arc::new(MutableClock::new(
            task_store::parse_timestamp_millis("2026-01-01T00:00:00.000Z").unwrap(),
        ));
        let app = CoreApp::with_io(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock.clone(),
            Arc::new(open_storage(&layout)),
        )
        .unwrap();
        let first = app
            .create_document(CreateDocumentRequest {
                name: Some("先创建后访问".into()),
                document_id: None,
            })
            .unwrap();
        app.save_document(SaveDocumentRequest {
            document_id: first.document_id.clone(),
            expected_revision: first.revision,
        })
        .unwrap();
        clock.advance(86_400_000);
        let second = app
            .create_document(CreateDocumentRequest {
                name: Some("后创建".into()),
                document_id: None,
            })
            .unwrap();
        app.save_document(SaveDocumentRequest {
            document_id: second.document_id.clone(),
            expected_revision: second.revision,
        })
        .unwrap();
        let file = layout
            .root()
            .join(format!("projects/{}.drawcanvas", first.document_id));
        let original = std::fs::read(&file).unwrap();
        let before = app
            .get_document_state(GetDocumentStateRequest {
                document_id: first.document_id.clone(),
            })
            .unwrap();
        clock.advance(86_400_000);
        for reason in [DocumentAccessReason::Opened, DocumentAccessReason::Saved] {
            assert_eq!(
                app.record_document_access(RecordDocumentAccessRequest {
                    external_source: None,
                    document_id: first.document_id.clone(),
                    reason
                })
                .unwrap()
                .durability,
                Durability::Synced
            );
        }
        clock.advance(-604_800_000);
        app.record_document_access(RecordDocumentAccessRequest {
            external_source: None,
            document_id: first.document_id.clone(),
            reason: DocumentAccessReason::Opened,
        })
        .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), original);
        assert_eq!(
            serde_json::to_value(
                app.get_document_state(GetDocumentStateRequest {
                    document_id: first.document_id.clone()
                })
                .unwrap()
            )
            .unwrap(),
            serde_json::to_value(before).unwrap()
        );
        drop(app);
        let restarted = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let listing = restarted
            .list_documents(ListDocumentsRequest { limit: 100 })
            .unwrap();
        assert_eq!(listing.documents[0].document_id, first.document_id);
        assert_eq!(listing.documents[0].updated_at, "2026-01-03T00:00:00.000Z");
        assert!(listing.access_warning.is_none());
        assert!(restarted.sessions().is_empty());
        assert_eq!(std::fs::read(file).unwrap(), original);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn recent_access_failures_and_unknown_retries_do_not_confirm_autosave() {
        let layout = test_layout("access-failures");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let app = app_with_layout(layout.clone(), storage.clone());
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let request = RecordDocumentAccessRequest {
            external_source: None,
            document_id: created.document_id.clone(),
            reason: DocumentAccessReason::Opened,
        };
        let index = layout.root().join("projects/recent-access.json");
        storage.set(FaultMode::BeforeOnce);
        assert!(app.record_document_access(request.clone()).is_err());
        assert!(!index.exists());
        storage.set(FaultMode::AfterOnce);
        assert_eq!(
            app.record_document_access(request.clone())
                .unwrap()
                .durability,
            Durability::Unknown
        );
        let published = std::fs::read(&index).unwrap();
        storage.set(FaultMode::BeforeOnce);
        assert!(app.record_document_access(request.clone()).is_err());
        assert_eq!(std::fs::read(&index).unwrap(), published);
        assert_eq!(
            app.record_document_access(request.clone())
                .unwrap()
                .durability,
            Durability::Synced
        );
        let state = app
            .get_document_state(GetDocumentStateRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap()
            .session;
        assert!(state.needs_save);
        assert!(state.last_confirmed_revision.is_none());
        assert_eq!(state.revision, created.revision);
        app.save_document(SaveDocumentRequest {
            document_id: created.document_id,
            expected_revision: created.revision,
        })
        .unwrap();
        let corrupt = b"{\"schemaVersion\":999,\"projects\":[]}";
        std::fs::write(&index, corrupt).unwrap();
        assert!(app.record_document_access(request).is_err());
        let listing = app
            .list_documents(ListDocumentsRequest { limit: 100 })
            .unwrap();
        assert_eq!(listing.readable_count, 1);
        assert!(listing.access_warning.is_some());
        assert!(
            !listing.complete,
            "unreadable metadata may contain external-only projects"
        );
        assert_eq!(std::fs::read(index).unwrap(), corrupt);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn concurrent_accesses_keep_both_rows_and_deleted_projects_stay_absent() {
        let layout = test_layout("access-concurrent");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let mut ids = Vec::new();
        for name in ["A", "B"] {
            let created = app
                .create_document(CreateDocumentRequest {
                    name: Some(name.into()),
                    document_id: None,
                })
                .unwrap();
            app.save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
            })
            .unwrap();
            ids.push(created.document_id);
        }
        let threads: Vec<_> = ids
            .iter()
            .map(|id| {
                let app = app.clone();
                let id = id.clone();
                std::thread::spawn(move || {
                    app.record_document_access(RecordDocumentAccessRequest {
                        external_source: None,
                        document_id: id,
                        reason: DocumentAccessReason::Opened,
                    })
                    .unwrap()
                })
            })
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap().durability, Durability::Synced);
        }
        let path = layout.root().join("projects/recent-access.json");
        let index: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(index["projects"].as_array().unwrap().len(), 2);
        app.delete_document(delete_request(
            &app,
            &ids[0],
            Some(DocumentRevision::new(0).unwrap()),
        ))
        .unwrap();
        assert_eq!(
            app.record_document_access(RecordDocumentAccessRequest {
                external_source: None,
                document_id: ids[0].clone(),
                reason: DocumentAccessReason::Opened
            })
            .unwrap_err()
            .code(),
            ErrorCode::NotFound
        );
        let listing = app
            .list_documents(ListDocumentsRequest { limit: 100 })
            .unwrap();
        assert_eq!(listing.readable_count, 1);
        assert_eq!(listing.documents[0].document_id, ids[1]);
        assert!(
            !layout
                .root()
                .join(format!("projects/{}.drawcanvas", ids[0]))
                .exists()
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn recent_access_rejects_links_and_orders_dates_by_instant() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("access-links");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        for (number, date) in [
            (1, "2026-01-02T00:00:00+09:00"),
            (2, "2026-01-01T20:00:00Z"),
        ] {
            let id = format!("00000000-0000-4000-8000-{number:012}");
            let document = document::new_document(id.clone(), "时区".into(), date.into());
            std::fs::write(
                layout.root().join(format!("projects/{id}.drawcanvas")),
                serde_json::to_vec(&document).unwrap(),
            )
            .unwrap();
        }
        let outside = layout.root().join("outside.json");
        std::fs::write(&outside, b"do not touch").unwrap();
        symlink(&outside, layout.root().join("projects/recent-access.json")).unwrap();
        assert!(
            app.record_document_access(RecordDocumentAccessRequest {
                external_source: None,
                document_id: "00000000-0000-4000-8000-000000000001".into(),
                reason: DocumentAccessReason::Opened
            })
            .is_err()
        );
        let listing = app
            .list_documents(ListDocumentsRequest { limit: 100 })
            .unwrap();
        assert!(listing.access_warning.is_some());
        assert!(listing.documents[0].document_id.ends_with("000000000002"));
        assert_eq!(std::fs::read(outside).unwrap(), b"do not touch");
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn recent_documents_are_read_only_sorted_and_do_not_open_sessions() {
        let layout = test_layout("recent-projects");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let mut originals = Vec::new();
        for (index, name, date) in [
            (1, "旧项目", "2026-01-01T00:00:00.000Z"),
            (2, "中文画布", "2026-12-04T00:00:00.000Z"),
            (3, "同一时间", "2026-12-04T00:00:00.000Z"),
        ] {
            let id = format!("00000000-0000-4000-8000-{index:012}");
            let mut document = document::new_document(id.clone(), name.into(), date.into());
            if index == 2 {
                document.nodes.push(
                    serde_json::from_value(serde_json::json!({
                        "type":"note","id":"note","title":"便签","x":0,"y":0,"color":"#ffdb5c"
                    }))
                    .unwrap(),
                );
            }
            let bytes = serde_json::to_vec(&document).unwrap();
            let path = layout
                .root()
                .join("projects")
                .join(format!("{id}.drawcanvas"));
            std::fs::write(&path, &bytes).unwrap();
            originals.push((path, bytes));
        }
        let corrupt = layout
            .root()
            .join("projects/00000000-0000-4000-8000-000000000004.drawcanvas");
        std::fs::write(&corrupt, b"broken").unwrap();
        // An unsaved candidate is not a persisted recent project.
        let unsaved = app
            .create_document(CreateDocumentRequest {
                name: Some("未保存候选".into()),
                document_id: None,
            })
            .unwrap();
        let listed = app
            .list_documents(ListDocumentsRequest { limit: 1 })
            .unwrap();
        assert!(listed.complete);
        assert_eq!(listed.readable_count, 3);
        assert_eq!(listed.unreadable_count, 1);
        assert_eq!(listed.documents.len(), 1);
        let project = &listed.documents[0];
        assert_eq!(project.name, "中文画布");
        assert_eq!(project.node_count, 1);
        assert_eq!(project.colors, vec!["#ffdb5c"]);
        assert!(project.updated_at_millis.is_some());
        assert_eq!(app.sessions().len(), 1);
        assert!(app.sessions().contains_key(&unsaved.document_id));
        for (path, bytes) in originals {
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
        assert_eq!(std::fs::read(corrupt).unwrap(), b"broken");
        for limit in [0, 101] {
            assert!(app.list_documents(ListDocumentsRequest { limit }).is_err());
        }
        let bounded = app
            .list_documents_bounded(ListDocumentsRequest { limit: 3 }, 32)
            .unwrap();
        assert!(!bounded.complete);
        assert_eq!(
            bounded.unreadable_count, 0,
            "a byte limit does not prove corruption"
        );
        assert!(bounded.documents.is_empty());
        let directory = app
            .inner
            .storage
            .list_files(ManagedDirectory::Projects, 2)
            .unwrap();
        assert!(!directory.complete);
        assert!(directory.names.len() <= 2);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn recent_documents_do_not_follow_file_or_directory_symlinks() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("recent-symlinks");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let outside = layout.root().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let outside_file = outside.join("00000000-0000-4000-8000-000000000001.drawcanvas");
        let bytes = serde_json::to_vec(&document::new_document(
            "00000000-0000-4000-8000-000000000001".into(),
            "不应被读取".into(),
            "2026-12-04T00:00:00.000Z".into(),
        ))
        .unwrap();
        std::fs::write(&outside_file, &bytes).unwrap();
        symlink(
            &outside_file,
            layout
                .root()
                .join("projects")
                .join(outside_file.file_name().unwrap()),
        )
        .unwrap();
        let listed = app
            .list_documents(ListDocumentsRequest { limit: 3 })
            .unwrap();
        assert!(listed.documents.is_empty());
        assert_eq!(listed.unreadable_count, 1);
        std::fs::rename(
            layout.root().join("projects"),
            layout.root().join("projects-original"),
        )
        .unwrap();
        symlink(&outside, layout.root().join("projects")).unwrap();
        assert_eq!(
            app.list_documents(ListDocumentsRequest { limit: 3 })
                .unwrap_err()
                .code(),
            ErrorCode::IoError
        );
        assert_eq!(std::fs::read(&outside_file).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn export_is_a_revision_checked_copy_and_never_confirms_autosave() {
        let layout = test_layout("export-copy");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let app = app_with_layout(layout.clone(), storage.clone());
        let created = app
            .create_document(CreateDocumentRequest {
                name: Some("导出测试".into()),
                document_id: None,
            })
            .unwrap();
        // Simulate a published but unconfirmed autosave before exporting.
        storage.set(FaultMode::AfterOnce);
        app.save_document(SaveDocumentRequest {
            document_id: created.document_id.clone(),
            expected_revision: created.revision,
        })
        .unwrap();
        let before = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap();
        assert!(before.session.save_warning);
        let target = layout.root().with_extension("drawcanvas");
        std::fs::write(&target, b"previous export").unwrap();
        let request = ExportDocumentRequest {
            document_id: created.document_id.clone(),
            expected_revision: created.revision,
            target_path: target.to_str().unwrap().into(),
        };
        let mut stale = request.clone();
        stale.expected_revision = DocumentRevision::new(1).unwrap();
        assert_eq!(
            app.export_document(stale).unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"previous export");
        storage.set(FaultMode::BeforeOnce);
        assert_eq!(
            app.export_document(request.clone()).unwrap_err().code(),
            ErrorCode::IoError
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"previous export");
        storage.set(FaultMode::AfterOnce);
        assert_eq!(
            app.export_document(request.clone()).unwrap().durability,
            Durability::Unknown
        );
        let exported = std::fs::read(&target).unwrap();
        let parsed =
            document::parse_document(&exported, None, app.catalog(), "2026-12-04T00:00:00.000Z")
                .unwrap();
        assert_eq!(parsed.document, before.document);
        assert_eq!(
            app.export_document(request.clone()).unwrap().durability,
            Durability::Synced
        );
        let after = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: created.document_id,
            })
            .unwrap();
        assert_eq!(after.document, before.document);
        assert_eq!(
            serde_json::to_value(after.session).unwrap(),
            serde_json::to_value(before.session).unwrap()
        );
        // A self-contained JSON export can be imported into an independent root.
        let other_layout = test_layout("export-import");
        let other = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: other_layout.clone(),
        })
        .unwrap();
        let imported = other
            .import_document(ImportDocumentRequest {
                source_path: request.target_path,
            })
            .unwrap();
        assert_eq!(imported.document.name, "导出测试");
        assert_ne!(imported.document_id, before.document.id);
        let _ = std::fs::remove_file(target);
        let _ = std::fs::remove_dir_all(other_layout.root());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn export_rejects_managed_data_links_and_unsafe_targets_without_replacing_them() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("export-boundary");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: Some("边界".into()),
                document_id: None,
            })
            .unwrap();
        let outside = layout.root().with_extension("exports");
        std::fs::create_dir(&outside).unwrap();
        let original = outside.join("original.drawcanvas");
        std::fs::write(&original, b"keep original").unwrap();
        let linked_file = outside.join("linked.drawcanvas");
        symlink(&original, &linked_file).unwrap();
        let linked_parent = outside.join("linked-parent");
        symlink(&outside, &linked_parent).unwrap();
        let directory_target = outside.join("directory.drawcanvas");
        std::fs::create_dir(&directory_target).unwrap();
        let managed = layout.root().join("projects/existing.drawcanvas");
        std::fs::write(&managed, b"keep managed").unwrap();
        for path in [
            linked_file.clone(),
            linked_parent.join("new.drawcanvas"),
            directory_target,
            managed.clone(),
            outside.join("../escape.drawcanvas"),
            PathBuf::from("relative.drawcanvas"),
            outside.join("wrong.json"),
        ] {
            assert!(
                app.export_document(ExportDocumentRequest {
                    document_id: created.document_id.clone(),
                    expected_revision: created.revision,
                    target_path: path.to_str().unwrap().into()
                })
                .is_err(),
                "{path:?}"
            );
        }
        assert_eq!(std::fs::read(&original).unwrap(), b"keep original");
        assert_eq!(std::fs::read(&managed).unwrap(), b"keep managed");
        assert!(std::fs::symlink_metadata(linked_file).unwrap().is_symlink());
        assert!(!outside.join("new.drawcanvas").exists());
        assert!(!std::fs::read_dir(&outside).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".tmp-")
        }));
        let _ = std::fs::remove_dir_all(outside);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn create_save_close_and_reopen() {
        let layout = test_layout("create-save");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: Some("新建".into()),
                document_id: None,
            })
            .unwrap();
        let path = layout
            .root()
            .join("projects")
            .join(format!("{}.drawcanvas", created.document_id));
        assert!(!path.exists(), "create must not write the file");
        assert!(created.session.needs_save);
        let dirty_close = app
            .close_document(CloseDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
                discard_changes: false,
            })
            .unwrap_err();
        assert_eq!(dirty_close.code(), ErrorCode::StorageConflict);
        assert!(
            app.get_document_state(GetDocumentStateRequest {
                document_id: created.document_id.clone(),
            })
            .is_ok(),
            "dirty close must keep the session"
        );

        let saved = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
            })
            .unwrap();
        assert!(matches!(
            saved,
            SaveOutcome::Saved {
                durability: Durability::Synced,
                ..
            }
        ));
        assert!(path.exists());
        let state = app
            .get_document_state(GetDocumentStateRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap();
        assert!(!state.session.needs_save);
        assert!(!state.session.save_warning);

        app.close_document(CloseDocumentRequest {
            document_id: created.document_id.clone(),
            expected_revision: created.revision,
            discard_changes: false,
        })
        .unwrap();
        let reopened = app
            .open_document(OpenDocumentRequest {
                document_id: created.document_id,
            })
            .unwrap();
        assert_eq!(reopened.document.name, "新建");
        assert_eq!(reopened.revision, DocumentRevision::new(0).unwrap());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn first_save_conflict_does_not_overwrite_external_file() {
        let layout = test_layout("first-conflict");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let path = layout
            .root()
            .join("projects")
            .join(format!("{}.drawcanvas", created.document_id));
        std::fs::write(&path, b"external").unwrap();
        let error = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id,
                expected_revision: created.revision,
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        assert_eq!(std::fs::read(&path).unwrap(), b"external");
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn opens_all_twelve_types_with_extras_and_media_reference() {
        let layout = test_layout("twelve");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let document_id = "33333333-3333-4333-8333-333333333333";
        let kinds = [
            "prompt",
            "storyboard",
            "shot-list",
            "generator",
            "compositor",
            "image",
            "layer-split",
            "reference-folder",
            "note",
            "chat",
            "video",
            "audio",
        ];
        let mut nodes = Vec::new();
        for (index, kind) in kinds.iter().enumerate() {
            let mut node = serde_json::json!({
                "type": kind,
                "id": format!("n{index}"),
                "title": kind,
                "x": index as f64,
                "y": 1.0
            });
            node.as_object_mut()
                .unwrap()
                .insert("futureNode".into(), Value::from(index));
            nodes.push(node);
        }
        let media_name = "11111111-1111-4111-8111-111111111111.png";
        nodes[5]
            .as_object_mut()
            .unwrap()
            .insert("imageFileName".into(), Value::from(media_name));
        let json = serde_json::json!({
            "version": 1,
            "id": document_id,
            "name": "十二类",
            "nodes": nodes,
            "connections": [{"id":"c1","from":"n0","to":"n1","futureConnection":true}],
            "viewport": {"x":0,"y":0,"zoom":1,"futureViewport":true},
            "updatedAt": "2026-01-01T00:00:00.000Z",
            "futureDocument": true
        });
        let path = layout
            .root()
            .join("projects")
            .join(format!("{document_id}.drawcanvas"));
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        let opened = app
            .open_document(OpenDocumentRequest {
                document_id: document_id.into(),
            })
            .unwrap();
        assert_eq!(opened.document.nodes.len(), 12);
        assert_eq!(opened.document.extra["futureDocument"], true);
        assert_eq!(opened.document.viewport.extra["futureViewport"], true);
        assert_eq!(
            opened.document.connections[0].extra["futureConnection"],
            true
        );
        assert_eq!(opened.document.nodes[0].extra["futureNode"], 0);
        assert_eq!(
            opened.document.nodes[5].image_file_name.as_deref(),
            Some(media_name)
        );
        assert!(
            opened
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == ImportDiagnosticCode::MediaMissing)
        );
        assert!(!opened.session.needs_save);
        let saved = app
            .save_document(SaveDocumentRequest {
                document_id: document_id.into(),
                expected_revision: opened.revision,
            })
            .unwrap();
        assert!(matches!(saved, SaveOutcome::Saved { .. }));
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn graph_operations_conflict_and_noop_are_explicit() {
        let layout = test_layout("graph");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let node: CanvasNode = serde_json::from_value(serde_json::json!({
            "type":"note","id":"note-1","title":"备注","x":0,"y":0
        }))
        .unwrap();
        let added = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
                operation: GraphOperation::AddNode { node },
            })
            .unwrap();
        assert_eq!(added.revision, DocumentRevision::new(1).unwrap());
        assert_eq!(added.affected_node_ids, vec!["note-1"]);
        let viewport_changed = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: added.revision,
                operation: GraphOperation::SetViewport {
                    viewport: CanvasViewport {
                        x: 5.0,
                        y: 6.0,
                        zoom: 1.5,
                        extra: BTreeMap::new(),
                    },
                },
            })
            .unwrap();
        assert_eq!(viewport_changed.revision, DocumentRevision::new(2).unwrap());
        assert!(viewport_changed.affected_node_ids.is_empty());
        assert_eq!(viewport_changed.document.viewport.x, 5.0);
        let noop = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: viewport_changed.revision,
                operation: GraphOperation::MoveNode {
                    node_id: "note-1".into(),
                    x: 0.0,
                    y: 0.0,
                },
            })
            .unwrap();
        assert!(noop.affected_node_ids.is_empty());
        assert_eq!(noop.revision, viewport_changed.revision);
        let conflict = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
                operation: GraphOperation::DeleteNodes {
                    node_ids: vec!["note-1".into()],
                },
            })
            .unwrap_err();
        assert_eq!(conflict.code(), ErrorCode::StorageConflict);
        assert!(matches!(
            conflict.context(),
            Some(ErrorContext::Revision { .. })
        ));
        app.close_document(CloseDocumentRequest {
            document_id: created.document_id,
            expected_revision: viewport_changed.revision,
            discard_changes: true,
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn stale_save_keeps_dirty_and_followup_clears_it() {
        let layout = test_layout("stale");
        let storage = Arc::new(GateStorage::new(&layout));
        let app = app_with_layout(layout.clone(), storage.clone());
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        app.save_document(SaveDocumentRequest {
            document_id: created.document_id.clone(),
            expected_revision: created.revision,
        })
        .unwrap();
        let node: CanvasNode = serde_json::from_value(serde_json::json!({
            "type":"note","id":"note-1","title":"备注","x":0,"y":0
        }))
        .unwrap();
        let added = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
                operation: GraphOperation::AddNode { node },
            })
            .unwrap();
        let app_for_save = app.clone();
        let document_id = created.document_id.clone();
        let save_thread = std::thread::spawn(move || {
            app_for_save.save_document(SaveDocumentRequest {
                document_id,
                expected_revision: added.revision,
            })
        });
        storage.wait_entered();
        let concurrent = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: added.revision,
            })
            .unwrap_err();
        assert_eq!(concurrent.code(), ErrorCode::StorageConflict);
        let changed = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: added.revision,
                operation: GraphOperation::MoveNode {
                    node_id: "note-1".into(),
                    x: 4.0,
                    y: 5.0,
                },
            })
            .unwrap();
        storage.allow_completion();
        let outcome = save_thread.join().unwrap().unwrap();
        match outcome {
            SaveOutcome::SavedStale {
                saved_revision,
                current_revision,
                durability,
                ..
            } => {
                assert_eq!(saved_revision, added.revision);
                assert_eq!(current_revision, changed.revision);
                assert_eq!(durability, Durability::Synced);
            }
            other => panic!("expected stale, got {other:?}"),
        }
        let state = app
            .get_document_state(GetDocumentStateRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap();
        assert!(state.session.needs_save);
        assert!(state.session.save_warning);
        let repaired = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id,
                expected_revision: changed.revision,
            })
            .unwrap();
        assert!(matches!(
            repaired,
            SaveOutcome::Saved {
                durability: Durability::Synced,
                ..
            }
        ));
        let state = app.get_document_state(GetDocumentStateRequest {
            document_id: "".into(),
        });
        assert!(state.is_err());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn after_replace_then_before_replace_keeps_warning_until_synced() {
        let layout = test_layout("faults");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::AfterOnce));
        let app = app_with_layout(layout.clone(), storage.clone());
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let first = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
            })
            .unwrap();
        assert!(matches!(
            first,
            SaveOutcome::SavedWithUnknownDurability { .. }
        ));
        let state = app
            .get_document_state(GetDocumentStateRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap();
        assert!(!state.session.needs_save);
        assert!(state.session.save_warning);
        let close_warning = app
            .close_document(CloseDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
                discard_changes: false,
            })
            .unwrap_err();
        assert_eq!(close_warning.code(), ErrorCode::StorageConflict);

        let node: CanvasNode = serde_json::from_value(serde_json::json!({
            "type":"note","id":"note-1","title":"备注","x":0,"y":0
        }))
        .unwrap();
        let added = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
                operation: GraphOperation::AddNode { node },
            })
            .unwrap();
        storage.set(FaultMode::BeforeOnce);
        let failed = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: added.revision,
            })
            .unwrap();
        assert!(matches!(
            failed,
            SaveOutcome::Failed {
                target_replaced: false,
                ..
            }
        ));
        let state = app
            .get_document_state(GetDocumentStateRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap();
        assert!(state.session.save_warning);
        assert!(state.session.needs_save);

        let repaired = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id,
                expected_revision: added.revision,
            })
            .unwrap();
        assert!(matches!(
            repaired,
            SaveOutcome::Saved {
                durability: Durability::Synced,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn imports_legacy_recovery_and_missing_media_fixtures() {
        let base = synthetic_fixture_base();
        for (variant, is_recovery) in [("legacy-recovery", true), ("missing-media", false)] {
            let layout = test_layout(&format!("variant-{variant}"));
            let app = CoreApp::new(CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            })
            .unwrap();
            let source_root = layout.root().join("source");
            copy_tree(&base.join("variants").join(variant), &source_root);
            let source_path = source_root.join("project.drawcanvas");
            let before = std::fs::read(&source_path).unwrap();
            let imported = app
                .import_document(ImportDocumentRequest {
                    source_path: source_path.to_string_lossy().into_owned(),
                })
                .unwrap();
            assert_eq!(std::fs::read(&source_path).unwrap(), before);
            if is_recovery {
                assert_eq!(imported.document.nodes.len(), 13);
                assert_eq!(imported.document.connections.len(), 11);
                assert_eq!(
                    imported
                        .document
                        .nodes
                        .iter()
                        .filter(|node| node.node_type == CanvasNodeType::ShotList)
                        .count(),
                    2
                );
                assert!(
                    imported
                        .diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.code == ImportDiagnosticCode::StoryboardSplit)
                );
                assert!(imported.diagnostics.iter().any(|diagnostic| {
                    diagnostic.code == ImportDiagnosticCode::InterruptedTaskMarkedFailed
                }));
            } else {
                assert!(
                    imported.diagnostics.iter().any(|diagnostic| {
                        diagnostic.code == ImportDiagnosticCode::MediaMissing
                    })
                );
                let compositor = imported
                    .document
                    .nodes
                    .iter()
                    .find(|node| node.id == "synthetic-compositor")
                    .unwrap();
                assert_eq!(
                    compositor.image_file_names.as_ref().unwrap(),
                    &vec![
                        "11111111-1111-4111-8111-111111111111.png".to_string(),
                        "11111111-1111-4111-8111-111111111111.png".to_string(),
                        "22222222-2222-4222-8222-222222222222.png".to_string()
                    ]
                );
                assert_eq!(imported.imported_media.len(), 3);
            }
            let _ = std::fs::remove_dir_all(layout.root());
        }
    }

    #[test]
    fn import_media_name_collision_reuses_or_renames_without_overwrite() {
        let base = synthetic_fixture_base();
        let media_a = "11111111-1111-4111-8111-111111111111.png";
        for (variant, expected_code) in [
            ("collision-target-same", ImportDiagnosticCode::MediaReused),
            (
                "collision-target-different",
                ImportDiagnosticCode::MediaRenamed,
            ),
        ] {
            let layout = test_layout(&format!("collision-{variant}"));
            let app = CoreApp::new(CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            })
            .unwrap();
            let source_root = layout.root().join("source");
            copy_tree(&base.join("sourceBundle"), &source_root);
            let target_path = layout.root().join("library/images").join(media_a);
            std::fs::copy(
                base.join(variant).join("library/images").join(media_a),
                &target_path,
            )
            .unwrap();
            let old_target = std::fs::read(&target_path).unwrap();
            let source_a = std::fs::read(source_root.join("library/images").join(media_a)).unwrap();
            let imported = app
                .import_document(ImportDocumentRequest {
                    source_path: source_root
                        .join("project.drawcanvas")
                        .to_string_lossy()
                        .into_owned(),
                })
                .unwrap();
            assert!(
                imported
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == expected_code)
            );
            let imported_a = imported
                .imported_media
                .iter()
                .find(|media| media.source_file_name == media_a)
                .unwrap();
            let image = imported
                .document
                .nodes
                .iter()
                .find(|node| node.id == "synthetic-image")
                .unwrap();
            let compositor = imported
                .document
                .nodes
                .iter()
                .find(|node| node.id == "synthetic-compositor")
                .unwrap();
            let layer_split = imported
                .document
                .nodes
                .iter()
                .find(|node| node.id == "synthetic-layer-split")
                .unwrap();
            if variant == "collision-target-same" {
                assert_eq!(imported_a.file_name, media_a);
                assert_eq!(std::fs::read(&target_path).unwrap(), old_target);
                assert_eq!(image.image_file_name.as_deref(), Some(media_a));
            } else {
                assert_ne!(imported_a.file_name, media_a);
                assert_eq!(std::fs::read(&target_path).unwrap(), old_target);
                assert_eq!(
                    image.image_file_name.as_deref(),
                    Some(imported_a.file_name.as_str())
                );
                assert_eq!(
                    layer_split.image_layer_source_file_name.as_deref(),
                    Some(imported_a.file_name.as_str())
                );
                let names = compositor.image_file_names.as_ref().unwrap();
                assert_eq!(names[0], imported_a.file_name);
                assert_eq!(names[1], imported_a.file_name);
                assert_eq!(names[2], "22222222-2222-4222-8222-222222222222.png");
                assert_eq!(
                    std::fs::read(
                        layout
                            .root()
                            .join("library/images")
                            .join(&imported_a.file_name)
                    )
                    .unwrap(),
                    source_a
                );
            }
            let _ = std::fs::remove_dir_all(layout.root());
        }
    }

    #[test]
    fn open_legacy_recovery_marks_session_dirty_without_writing_source() {
        let base = synthetic_fixture_base();
        let layout = test_layout("open-recovery");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let document_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let target = layout
            .root()
            .join("projects")
            .join(format!("{document_id}.drawcanvas"));
        std::fs::copy(
            base.join("variants/legacy-recovery/project.drawcanvas"),
            &target,
        )
        .unwrap();
        let before = std::fs::read(&target).unwrap();
        let opened = app
            .open_document(OpenDocumentRequest {
                document_id: document_id.into(),
            })
            .unwrap();
        assert_eq!(opened.document.nodes.len(), 13);
        assert_eq!(opened.document.connections.len(), 11);
        assert!(opened.session.needs_save);
        assert!(
            opened
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == ImportDiagnosticCode::StoryboardSplit)
        );
        assert_eq!(std::fs::read(&target).unwrap(), before);
        let saved = app
            .save_document(SaveDocumentRequest {
                document_id: document_id.into(),
                expected_revision: opened.revision,
            })
            .unwrap();
        assert!(matches!(
            saved,
            SaveOutcome::Saved {
                durability: Durability::Synced,
                ..
            }
        ));
        app.close_document(CloseDocumentRequest {
            document_id: document_id.into(),
            expected_revision: opened.revision,
            discard_changes: false,
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn import_media_and_read_image_media_share_bytes() {
        let layout = test_layout("media");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let source_dir = layout.root().join("source");
        std::fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join("source.png");
        let bytes = b"\x89PNG\r\n\x1a\nfixture".to_vec();
        std::fs::write(&source, &bytes).unwrap();
        let imported = app
            .import_media(ImportMediaRequest {
                source_path: source.to_string_lossy().into_owned(),
            })
            .unwrap();
        assert_ne!(imported.file_name, "source.png");
        assert_eq!(imported.byte_length, bytes.len() as u64);
        assert_eq!(imported.sha256, sha256_hex(&bytes));
        let read = app
            .read_image_media(ReadImageMediaRequest {
                file_name: imported.file_name,
            })
            .unwrap();
        assert_eq!(read.format, "png");
        assert_eq!(read.bytes, bytes);
        assert_eq!(read.sha256, imported.sha256);
        assert!(
            app.read_image_media(ReadImageMediaRequest {
                file_name: "../escape.png".into()
            })
            .is_err()
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    fn synthetic_fixture_root() -> PathBuf {
        if let Some(manifest_dir) = std::env::var_os("CARGO_MANIFEST_DIR") {
            return Path::new(&manifest_dir)
                .join("../../docs/migration/fixtures/stage3/sourceBundle");
        }
        let current = std::env::current_dir().unwrap();
        for ancestor in current.ancestors() {
            let candidate = ancestor.join("docs/migration/fixtures/stage3/sourceBundle");
            if candidate.is_dir() {
                return candidate;
            }
        }
        panic!("synthetic fixture bundle not found");
    }

    fn synthetic_fixture_base() -> PathBuf {
        synthetic_fixture_root()
            .parent()
            .expect("stage3 fixture root")
            .to_path_buf()
    }

    fn copy_tree(source: &Path, target: &Path) {
        std::fs::create_dir_all(target).unwrap();
        for entry in std::fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let destination = target.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &destination);
            } else {
                std::fs::copy(entry.path(), destination).unwrap();
            }
        }
    }

    #[test]
    fn imports_complete_synthetic_bundle_and_reopens_without_source_changes() {
        let fixture_root = synthetic_fixture_root();
        assert!(fixture_root.is_dir(), "fixture bundle missing");
        let layout = test_layout("synthetic-bundle");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let source_root = layout.root().join("source");
        copy_tree(&fixture_root, &source_root);
        let source_path = source_root.join("project.drawcanvas");
        let source_before = std::fs::read(&source_path).unwrap();
        let source_mtime = std::fs::metadata(&source_path).unwrap().modified().unwrap();

        let imported = app
            .import_document(ImportDocumentRequest {
                source_path: source_path.to_string_lossy().into_owned(),
            })
            .unwrap();
        assert_eq!(
            imported.source_document_id,
            "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        );
        assert_ne!(imported.document_id, imported.source_document_id);
        assert!(
            imported
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == ImportDiagnosticCode::DocumentIdReassigned)
        );
        assert_eq!(imported.imported_media.len(), 4);
        assert_eq!(imported.document.nodes.len(), 12);
        assert_eq!(imported.document.connections.len(), 10);
        assert_eq!(imported.document.viewport.zoom, 8.0);
        let note = imported
            .document
            .nodes
            .iter()
            .find(|node| node.id == "synthetic-note")
            .unwrap();
        assert_eq!(note.width, Some(900.0));
        assert_eq!(note.height, Some(900.0));
        let video = imported
            .document
            .nodes
            .iter()
            .find(|node| node.id == "synthetic-video")
            .unwrap();
        assert_eq!(video.video_duration, Some(15));
        let audio = imported
            .document
            .nodes
            .iter()
            .find(|node| node.id == "synthetic-audio")
            .unwrap();
        assert_eq!(audio.audio_pitch, Some(-10));
        let images = imported
            .document
            .nodes
            .iter()
            .find(|node| node.id == "synthetic-compositor")
            .unwrap()
            .image_file_names
            .as_ref()
            .unwrap();
        assert_eq!(
            images,
            &vec![
                "11111111-1111-4111-8111-111111111111.png".to_string(),
                "11111111-1111-4111-8111-111111111111.png".to_string(),
                "22222222-2222-4222-8222-222222222222.png".to_string()
            ]
        );
        assert!(
            imported
                .document
                .extra
                .contains_key("syntheticDocumentExtra")
        );
        assert!(
            imported
                .document
                .viewport
                .extra
                .contains_key("syntheticViewportExtra")
        );
        assert!(
            imported.document.connections[0]
                .extra
                .contains_key("syntheticConnectionExtra")
        );
        let layer_split = imported
            .document
            .nodes
            .iter()
            .find(|node| node.id == "synthetic-layer-split")
            .unwrap();
        let layer = &layer_split.image_layers.as_ref().unwrap()[0];
        assert!(layer.extra.contains_key("syntheticSliceExtra"));
        assert!(layer.bounds.extra.contains_key("syntheticBoundsExtra"));
        assert!(
            imported
                .document
                .nodes
                .iter()
                .find(|node| node.id == "synthetic-image")
                .unwrap()
                .extra
                .contains_key("syntheticNodeExtra")
        );

        assert_eq!(std::fs::read(&source_path).unwrap(), source_before);
        assert_eq!(
            std::fs::metadata(&source_path).unwrap().modified().unwrap(),
            source_mtime
        );
        app.close_document(CloseDocumentRequest {
            document_id: imported.document_id.clone(),
            expected_revision: imported.revision,
            discard_changes: false,
        })
        .unwrap();
        let reopened = app
            .open_document(OpenDocumentRequest {
                document_id: imported.document_id,
            })
            .unwrap();
        assert_eq!(reopened.document.nodes.len(), 12);
        assert_eq!(reopened.document.viewport.zoom, 8.0);
        assert_eq!(
            reopened
                .document
                .nodes
                .iter()
                .find(|node| node.id == "synthetic-compositor")
                .unwrap()
                .image_file_names
                .as_ref()
                .unwrap()
                .len(),
            3
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn import_document_copies_media_and_reopens_without_mutating_source() {
        let layout = test_layout("import-document");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let source_root = layout.root().join("bundle");
        std::fs::create_dir_all(source_root.join("library/images")).unwrap();
        let media_name = "11111111-1111-4111-8111-111111111111.png";
        let media_bytes = b"\x89PNG\r\n\x1a\nimported".to_vec();
        std::fs::write(
            source_root.join("library/images").join(media_name),
            &media_bytes,
        )
        .unwrap();
        let source_id = "22222222-2222-4222-8222-222222222222";
        let document = serde_json::json!({
            "version":1,
            "id":source_id,
            "name":"导入画布",
            "nodes":[{
                "type":"image","id":"image-1","title":"图","x":0,"y":0,
                "imageFileName":media_name
            }],
            "connections":[],
            "viewport":{"x":0,"y":0,"zoom":1},
            "updatedAt":"2026-01-01T00:00:00.000Z",
            "futureDocument":true
        });
        let source_path = source_root.join("project.drawcanvas");
        let source_bytes = serde_json::to_vec(&document).unwrap();
        std::fs::write(&source_path, &source_bytes).unwrap();

        let imported = app
            .import_document(ImportDocumentRequest {
                source_path: source_path.to_string_lossy().into_owned(),
            })
            .unwrap();
        assert_ne!(imported.document_id, source_id);
        assert_eq!(imported.source_document_id, source_id);
        assert_eq!(imported.imported_media.len(), 1);
        assert!(
            imported
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == ImportDiagnosticCode::DocumentIdReassigned)
        );
        assert_eq!(
            imported.document.nodes[0].image_file_name.as_deref(),
            Some(media_name)
        );
        assert_eq!(std::fs::read(&source_path).unwrap(), source_bytes);
        let read = app
            .read_image_media(ReadImageMediaRequest {
                file_name: media_name.into(),
            })
            .unwrap();
        assert_eq!(read.bytes, media_bytes);

        app.close_document(CloseDocumentRequest {
            document_id: imported.document_id.clone(),
            expected_revision: imported.revision,
            discard_changes: false,
        })
        .unwrap();
        let reopened = app
            .open_document(OpenDocumentRequest {
                document_id: imported.document_id,
            })
            .unwrap();
        assert_eq!(
            reopened.document.nodes[0].image_file_name.as_deref(),
            Some(media_name)
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn provider_request_uses_non_serializable_secret() {
        // Compile-time intent: SetProviderCredentialRequest deliberately has no
        // Serialize/Debug derive. This test only checks construction.
        let request = SetProviderCredentialRequest {
            expected_config_revision: ConfigRevision(0),
            provider_id: "fixture-provider".into(),
            secret: Secret::new("test-only"),
        };
        assert_eq!(request.provider_id, "fixture-provider");
    }
    struct ConfirmFailStorage {
        inner: FileStorage,
        fail: std::sync::atomic::AtomicBool,
    }

    impl ConfirmFailStorage {
        fn new(layout: &NativeLayout, fail: bool) -> Self {
            Self {
                inner: open_storage(layout),
                fail: std::sync::atomic::AtomicBool::new(fail),
            }
        }

        fn set_fail(&self, fail: bool) {
            self.fail.store(fail, std::sync::atomic::Ordering::SeqCst);
        }
    }

    impl crate::runtime::Storage for ConfirmFailStorage {
        fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> std::io::Result<Vec<u8>> {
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

        fn confirm_durable(&self, file: &ManagedFile) -> std::io::Result<()> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(std::io::Error::other(
                    "injected durable confirmation failure",
                ));
            }
            self.inner.confirm_durable(file)
        }
    }

    struct DocPublishGate {
        inner: FileStorage,
        blocked: std::sync::atomic::AtomicBool,
        entered: Arc<(Mutex<bool>, std::sync::Condvar)>,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }

    impl DocPublishGate {
        fn new(layout: &NativeLayout) -> Self {
            Self {
                inner: open_storage(layout),
                blocked: std::sync::atomic::AtomicBool::new(false),
                entered: Arc::new((Mutex::new(false), std::sync::Condvar::new())),
                release: Arc::new((Mutex::new(false), std::sync::Condvar::new())),
            }
        }

        fn wait_entered(&self) {
            let (lock, condition) = &*self.entered;
            let mut entered = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            while !*entered {
                entered = condition
                    .wait_timeout(entered, std::time::Duration::from_secs(5))
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .0;
            }
        }

        fn allow_completion(&self) {
            let (lock, condition) = &*self.release;
            let mut release = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            *release = true;
            condition.notify_all();
        }
    }

    impl crate::runtime::Storage for DocPublishGate {
        fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> std::io::Result<Vec<u8>> {
            self.inner.read_bounded(file, max_bytes)
        }

        fn exists(&self, file: &ManagedFile) -> bool {
            self.inner.exists(file)
        }

        fn confirm_durable(&self, file: &ManagedFile) -> std::io::Result<()> {
            self.inner.confirm_durable(file)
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
            if std::path::Path::new(file.name())
                .extension()
                .is_some_and(|extension| extension == "drawcanvas")
                && !self.blocked.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                {
                    let (lock, condition) = &*self.entered;
                    let mut entered = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    *entered = true;
                    condition.notify_all();
                }
                let (lock, condition) = &*self.release;
                let mut release = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                while !*release {
                    release = condition
                        .wait_timeout(release, std::time::Duration::from_secs(5))
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .0;
                }
                return Err(NewWriteError::BeforeReplace(std::io::Error::other(
                    "injected first document publish failure",
                )));
            }
            self.inner.write_new(file, bytes, policy)
        }
    }

    struct CollisionStorage {
        inner: FileStorage,
        collisions: std::sync::atomic::AtomicUsize,
    }

    impl CollisionStorage {
        fn new(layout: &NativeLayout) -> Self {
            Self {
                inner: open_storage(layout),
                collisions: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl crate::runtime::Storage for CollisionStorage {
        fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> std::io::Result<Vec<u8>> {
            self.inner.read_bounded(file, max_bytes)
        }

        fn exists(&self, file: &ManagedFile) -> bool {
            self.inner.exists(file)
        }

        fn confirm_durable(&self, file: &ManagedFile) -> std::io::Result<()> {
            self.inner.confirm_durable(file)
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
            if self
                .collisions
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                == 0
            {
                return Err(NewWriteError::AlreadyExists);
            }
            self.inner.write_new(file, bytes, policy)
        }
    }

    fn copy_synthetic_source(layout: &NativeLayout) -> PathBuf {
        let source_root = layout.root().join("source");
        copy_tree(&synthetic_fixture_base().join("sourceBundle"), &source_root);
        source_root
    }

    #[test]
    fn media_after_replace_aborts_import_without_publishing_document() {
        let layout = test_layout("b3-media-after");
        let source = copy_synthetic_source(&layout);
        let (app, layout) = test_app_with("b3-media-after-native", |layout| {
            Arc::new(FaultStorage::new(layout, FaultMode::AfterOnce))
        });
        let error = app
            .import_document(ImportDocumentRequest {
                source_path: source
                    .join("project.drawcanvas")
                    .to_string_lossy()
                    .into_owned(),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        assert_eq!(error.detail(), Some(ErrorDetail::StorageWriteFailed));
        assert_eq!(
            std::fs::read_dir(layout.root().join("projects"))
                .unwrap()
                .count(),
            0,
            "no document may be published after a media durability failure"
        );
        assert!(
            layout
                .root()
                .join("library/images/11111111-1111-4111-8111-111111111111.png")
                .exists(),
            "published media is kept, not rolled back"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn media_reuse_requires_durable_confirmation_before_document_publish() {
        let base = synthetic_fixture_base();
        let layout = test_layout("b3-reuse");
        let source_root = layout.root().join("source");
        copy_tree(&base.join("sourceBundle"), &source_root);
        let source_path = source_root.join("project.drawcanvas");
        let first_app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let first = first_app
            .import_document(ImportDocumentRequest {
                source_path: source_path.to_string_lossy().into_owned(),
            })
            .unwrap();
        drop(first_app);

        let media_name = "11111111-1111-4111-8111-111111111111.png";
        assert!(
            layout
                .root()
                .join("library/images")
                .join(media_name)
                .exists()
        );

        let storage = Arc::new(ConfirmFailStorage::new(&layout, true));
        let app = app_with_layout(layout.clone(), storage.clone());
        let error = app
            .import_document(ImportDocumentRequest {
                source_path: source_path.to_string_lossy().into_owned(),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        assert_eq!(error.detail(), Some(ErrorDetail::StorageWriteFailed));
        assert_eq!(
            std::fs::read_dir(layout.root().join("projects"))
                .unwrap()
                .count(),
            1,
            "failed reuse must not publish a second document"
        );

        storage.set_fail(false);
        let second = app
            .import_document(ImportDocumentRequest {
                source_path: source_path.to_string_lossy().into_owned(),
            })
            .unwrap();
        assert_ne!(second.document_id, first.document_id);
        assert!(
            second
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == ImportDiagnosticCode::MediaReused)
        );
        assert_eq!(
            second.session.last_confirmed_revision,
            Some(DocumentRevision::new(0).unwrap())
        );
        assert!(!second.session.save_warning);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn failed_import_keeps_media_reused_by_a_concurrent_import() {
        let base = synthetic_fixture_base();
        let layout = test_layout("b2-cleanup");
        let source_root = layout.root().join("source");
        copy_tree(&base.join("sourceBundle"), &source_root);
        let source_path = source_root.join("project.drawcanvas");
        let gate = Arc::new(DocPublishGate::new(&layout));
        let app = app_with_layout(layout.clone(), gate.clone());
        let worker_app = app.clone();
        let worker_source = source_path.clone();
        let worker = std::thread::spawn(move || {
            worker_app.import_document(ImportDocumentRequest {
                source_path: worker_source.to_string_lossy().into_owned(),
            })
        });
        gate.wait_entered();

        let second = app
            .import_document(ImportDocumentRequest {
                source_path: source_path.to_string_lossy().into_owned(),
            })
            .expect("second import reuses the already published media");

        gate.allow_completion();
        let first = worker.join().expect("worker must not panic");
        assert!(first.is_err(), "the blocked first import must fail");

        let media = layout
            .root()
            .join("library/images/11111111-1111-4111-8111-111111111111.png");
        assert!(media.exists(), "failed import must keep reused media");
        assert!(
            layout
                .root()
                .join("projects")
                .join(format!("{}.drawcanvas", second.document_id))
                .exists()
        );
        assert_eq!(
            std::fs::read_dir(layout.root().join("projects"))
                .unwrap()
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn core_app_new_rejects_invalid_manifest_without_rewriting_it() {
        let layout = test_layout("b9-manifest");
        std::fs::create_dir_all(layout.root()).unwrap();
        let bytes = b"{\"schemaVersion\":999,\"application\":\"wrong\"}";
        std::fs::write(layout.manifest_path(), bytes).unwrap();
        let error = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .err()
        .expect("invalid manifest must fail construction");
        assert_eq!(error.code(), ErrorCode::IoError);
        assert_eq!(std::fs::read(layout.manifest_path()).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn import_media_allocates_a_new_file_for_each_call() {
        let layout = test_layout("u4-new-file");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let source_dir = layout.root().join("source");
        std::fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join("same.png");
        let bytes = b"\x89PNG\r\n\x1a\nsame".to_vec();
        std::fs::write(&source, &bytes).unwrap();
        let first = app
            .import_media(ImportMediaRequest {
                source_path: source.to_string_lossy().into_owned(),
            })
            .unwrap();
        let second = app
            .import_media(ImportMediaRequest {
                source_path: source.to_string_lossy().into_owned(),
            })
            .unwrap();
        assert_ne!(first.file_name, second.file_name);
        let media = layout.root().join("library/images");
        assert_eq!(std::fs::read(media.join(&first.file_name)).unwrap(), bytes);
        assert_eq!(std::fs::read(media.join(&second.file_name)).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn import_media_accepts_jpeg_source_alias_without_expanding_managed_names() {
        let layout = test_layout("jpeg-source-alias");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let source = layout.root().join("reference.JPEG");
        let bytes = b"\xff\xd8\xffjpeg-source";
        std::fs::write(&source, bytes).unwrap();
        let imported = app
            .import_media(ImportMediaRequest {
                source_path: source.to_string_lossy().into_owned(),
            })
            .unwrap();
        assert_eq!(imported.kind, MediaKind::Image);
        assert!(imported.file_name.ends_with(".jpg"));
        assert!(media::validate_media_file_name(&imported.file_name).is_ok());
        assert_eq!(
            std::fs::read(
                layout
                    .root()
                    .join("library/images")
                    .join(&imported.file_name)
            )
            .unwrap(),
            bytes
        );
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
        let managed_alias = imported.file_name.replace(".jpg", ".jpeg");
        assert!(media::validate_media_file_name(&managed_alias).is_err());
        std::fs::write(&source, b"\x89PNG\r\n\x1a\nwrong-magic").unwrap();
        assert_eq!(
            app.import_media(ImportMediaRequest {
                source_path: source.to_string_lossy().into_owned()
            })
            .unwrap_err()
            .code(),
            ErrorCode::InvalidFile
        );
        assert_eq!(
            std::fs::read_dir(layout.root().join("library/images"))
                .unwrap()
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn import_media_retries_when_publish_target_appears() {
        let layout = test_layout("u4-collision");
        let source_dir = layout.root().join("source");
        std::fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join("collision.png");
        let bytes = b"\x89PNG\r\n\x1a\ncollision".to_vec();
        std::fs::write(&source, &bytes).unwrap();
        let layout = test_layout("u4-collision-native");
        let storage = Arc::new(CollisionStorage::new(&layout));
        let app = app_with_layout(layout.clone(), storage.clone());
        let imported = app
            .import_media(ImportMediaRequest {
                source_path: source.to_string_lossy().into_owned(),
            })
            .unwrap();
        assert!(storage.collisions.load(std::sync::atomic::Ordering::SeqCst) >= 2);
        assert_eq!(
            std::fs::read(
                layout
                    .root()
                    .join("library/images")
                    .join(&imported.file_name)
            )
            .unwrap(),
            bytes
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }
    #[cfg(unix)]
    fn outside_dir(name: &str) -> PathBuf {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = base.join(format!(
            "drawcanvas-core-outside-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn rejects_preset_managed_parent_symlinks() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("b1-preset-parent");
        std::fs::create_dir_all(layout.root().join("library")).unwrap();
        let outside = outside_dir("preset-parent");
        let sentinel = outside.join("sentinel.txt");
        std::fs::write(&sentinel, b"outside").unwrap();
        symlink(&outside, layout.root().join("projects")).unwrap();
        symlink(&outside, layout.root().join("library/images")).unwrap();
        let before = std::fs::metadata(&sentinel).unwrap();
        let entries = std::fs::read_dir(&outside).unwrap().count();

        let error = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .err()
        .expect("preset symlinked managed directories must be rejected");
        assert_eq!(error.code(), ErrorCode::IoError);
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"outside");
        let after = std::fs::metadata(&sentinel).unwrap();
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), entries);
        assert_eq!(
            std::fs::read_link(layout.root().join("projects")).unwrap(),
            outside
        );
        assert!(!outside.join("draw-canvas-data.json").exists());
        let _ = std::fs::remove_dir_all(layout.root());
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_root_and_symlinked_ancestor() {
        use std::os::unix::fs::symlink;
        let outside = outside_dir("root-link");
        let layout = test_layout("b1-root-link");
        std::fs::create_dir_all(layout.root().parent().unwrap()).unwrap();
        symlink(&outside, layout.root()).unwrap();
        let error = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .err()
        .expect("a symlinked root must be rejected");
        assert_eq!(error.code(), ErrorCode::IoError);
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

        let ancestor = outside.join("ancestor-link");
        symlink(&outside, &ancestor).unwrap();
        let child = ancestor.join("native");
        let nested = NativeLayout::new(child).unwrap();
        let error = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: nested,
        })
        .err()
        .expect("a symlinked ancestor must be rejected");
        assert_eq!(error.code(), ErrorCode::IoError);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[cfg(unix)]
    #[test]
    fn post_init_root_or_parent_replacement_is_rejected() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("b1-drift");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();

        let outside = outside_dir("drift");
        let projects = layout.root().join("projects");
        std::fs::rename(&projects, layout.root().join("projects-moved")).unwrap();
        symlink(&outside, &projects).unwrap();
        let outcome = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
            })
            .unwrap();
        assert!(matches!(
            outcome,
            SaveOutcome::Failed {
                target_replaced: false,
                ..
            }
        ));
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

        // Replacing the media parent after initialization must be rejected on
        // the read path as well, without reading the external target.
        let outside_images = outside_dir("drift-images");
        let external_image = outside_images.join("11111111-1111-4111-8111-111111111111.png");
        std::fs::write(&external_image, b"external-image").unwrap();
        let images = layout.root().join("library/images");
        std::fs::rename(&images, layout.root().join("library/images-moved")).unwrap();
        symlink(&outside_images, &images).unwrap();
        assert!(
            app.read_image_media(ReadImageMediaRequest {
                file_name: "11111111-1111-4111-8111-111111111111.png".into(),
            })
            .is_err()
        );
        assert_eq!(std::fs::read(&external_image).unwrap(), b"external-image");

        // Root binding drift: the retained parent anchor resolves the original
        // name to a different object, so the operation is rejected before I/O.
        let root = layout.root().to_path_buf();
        let moved = root.with_file_name(format!("b1-root-moved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&moved);
        std::fs::rename(&root, &moved).unwrap();
        symlink(&outside, &root).unwrap();
        let state = app
            .get_document_state(GetDocumentStateRequest {
                document_id: created.document_id,
            })
            .unwrap();
        let outcome = app
            .save_document(SaveDocumentRequest {
                document_id: state.session.document_id.clone(),
                expected_revision: state.session.revision,
            })
            .unwrap();
        assert!(matches!(
            outcome,
            SaveOutcome::Failed {
                target_replaced: false,
                ..
            }
        ));
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        let _ = std::fs::remove_file(&root);
        let _ = std::fs::remove_dir_all(&moved);
        let _ = std::fs::remove_dir_all(outside);
        let _ = std::fs::remove_dir_all(outside_images);
    }

    #[cfg(unix)]
    #[test]
    fn final_symlink_fifo_and_directory_are_rejected() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("b1-final-types");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let images = layout.root().join("library/images");
        let name = "11111111-1111-4111-8111-111111111111.png";
        let target = outside_dir("final-types").join("target.png");
        std::fs::write(&target, b"outside-bytes").unwrap();

        symlink(&target, images.join(name)).unwrap();
        assert!(
            app.read_image_media(ReadImageMediaRequest {
                file_name: name.into(),
            })
            .is_err()
        );
        std::fs::remove_file(images.join(name)).unwrap();

        std::fs::create_dir(images.join(name)).unwrap();
        assert!(
            app.read_image_media(ReadImageMediaRequest {
                file_name: name.into(),
            })
            .is_err()
        );
        std::fs::remove_dir(images.join(name)).unwrap();

        // rustix does not expose mknodat on Apple; the POSIX mkfifo utility is
        // available on every Unix test host.
        let status = std::process::Command::new("mkfifo")
            .arg(images.join(name))
            .status()
            .unwrap();
        assert!(status.success());
        assert!(
            app.read_image_media(ReadImageMediaRequest {
                file_name: name.into(),
            })
            .is_err()
        );
        std::fs::remove_file(images.join(name)).unwrap();

        // write_new must not overwrite an existing symlink target either.
        symlink(&target, images.join(name)).unwrap();
        let file = ManagedFile::new(ManagedDirectory::Images, name).unwrap();
        let result = app
            .inner
            .storage
            .write_new(&file, b"new-bytes", WritePolicy::DURABLE);
        assert!(matches!(result, Err(NewWriteError::AlreadyExists)));
        assert_eq!(std::fs::read(&target).unwrap(), b"outside-bytes");
        let _ = std::fs::remove_dir_all(target.parent().unwrap());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn bounded_reads_reject_oversized_document_and_image() {
        let layout = test_layout("b1-bounded");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let document_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let document = layout
            .root()
            .join("projects")
            .join(format!("{document_id}.drawcanvas"));
        let file = std::fs::File::create(&document).unwrap();
        file.set_len(document::MAX_DOCUMENT_BYTES as u64 + 1)
            .unwrap();
        drop(file);
        let error = app
            .open_document(OpenDocumentRequest {
                document_id: document_id.into(),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidFile);

        let image_name = "11111111-1111-4111-8111-111111111111.png";
        let image = layout.root().join("library/images").join(image_name);
        let file = std::fs::File::create(&image).unwrap();
        file.set_len(media::MAX_IMAGE_BYTES + 1).unwrap();
        drop(file);
        assert!(
            app.read_image_media(ReadImageMediaRequest {
                file_name: image_name.into(),
            })
            .is_err()
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }
    #[cfg(unix)]
    #[test]
    fn existing_document_target_symlink_is_rejected_on_replace() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("b1a-target-link");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let first = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
            })
            .unwrap();
        assert!(matches!(first, SaveOutcome::Saved { .. }));

        let target = layout
            .root()
            .join("projects")
            .join(format!("{}.drawcanvas", created.document_id));
        let outside = outside_dir("b1a-target");
        let sentinel = outside.join("sentinel.txt");
        std::fs::write(&sentinel, b"external-document").unwrap();
        std::fs::remove_file(&target).unwrap();
        symlink(&sentinel, &target).unwrap();

        let outcome = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id,
                expected_revision: created.revision,
            })
            .unwrap();
        match outcome {
            SaveOutcome::Failed {
                error,
                target_replaced,
                ..
            } => {
                assert!(!target_replaced);
                assert_eq!(error.code(), ErrorCode::IoError);
                assert_eq!(error.detail(), Some(ErrorDetail::StorageWriteFailed));
            }
            other => panic!("expected rejected replace, got {other:?}"),
        }
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"external-document");
        assert_eq!(std::fs::read_link(&target).unwrap(), sentinel);
        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn mkdir_eexist_race_reopens_real_root_and_child() {
        let layout = test_layout("b1b-mkdir-real");
        let root = layout.root().to_path_buf();
        let root_name = root.file_name().unwrap().to_string_lossy().to_string();
        let creating = Arc::new(Mutex::new(false));
        let hooks = crate::managed::TestHooks {
            before_remove: None,
            before_mkdir: Some(Box::new({
                let root = root.clone();
                let creating = Arc::clone(&creating);
                move |name: &str| {
                    if name == root_name {
                        let mut creating = creating.lock().unwrap();
                        if !*creating {
                            std::fs::create_dir_all(&root)?;
                            *creating = true;
                        }
                    }
                    Ok(())
                }
            })),
            before_publish: None,
        };
        let storage = FileStorage::open_with_hooks(&layout, hooks).unwrap();
        assert!(layout.manifest_path().exists());
        drop(storage);

        // Child race: root exists, another flow wins `projects` creation.
        let layout = test_layout("b1b-mkdir-child");
        std::fs::create_dir_all(layout.root()).unwrap();
        let root = layout.root().to_path_buf();
        let hooks = crate::managed::TestHooks {
            before_remove: None,
            before_mkdir: Some(Box::new(move |name: &str| {
                if name == "projects" {
                    std::fs::create_dir(root.join("projects"))?;
                }
                Ok(())
            })),
            before_publish: None,
        };
        let storage = FileStorage::open_with_hooks(&layout, hooks).unwrap();
        assert!(layout.root().join("projects").is_dir());
        assert!(layout.manifest_path().exists());
        drop(storage);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn mkdir_eexist_symlink_loser_is_rejected() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("b1b-mkdir-link");
        std::fs::create_dir_all(layout.root()).unwrap();
        let outside = outside_dir("b1b-mkdir-link-outside");
        let sentinel = outside.join("sentinel.txt");
        std::fs::write(&sentinel, b"outside").unwrap();
        let root = layout.root().to_path_buf();
        let outside_link = outside.clone();
        let hooks = crate::managed::TestHooks {
            before_remove: None,
            before_mkdir: Some(Box::new(move |name: &str| {
                if name == "projects" {
                    let _ = symlink(&outside_link, root.join("projects"));
                }
                Ok(())
            })),
            before_publish: None,
        };
        let error = FileStorage::open_with_hooks(&layout, hooks)
            .err()
            .expect("symlink winning the mkdir race must be rejected");
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::InvalidInput | std::io::ErrorKind::NotADirectory
            ),
            "symlink winner must be rejected, got {error:?}"
        );
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"outside");
        assert!(!layout.manifest_path().exists());
        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn publish_directory_swap_is_after_replace_for_new_files() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("b1c-new");
        let outside = outside_dir("b1c-new-outside");
        let sentinel = outside.join("sentinel.txt");
        std::fs::write(&sentinel, b"outside").unwrap();
        let before_bytes = std::fs::read(&sentinel).unwrap();
        let before_modified = std::fs::metadata(&sentinel).unwrap().modified().unwrap();
        let before_entries = std::fs::read_dir(&outside).unwrap().count();
        let projects = layout.root().join("projects");
        let moved = layout.root().join("projects-original");
        let moved_for_hook = moved.clone();
        let outside_link = outside.clone();
        let hooks = crate::managed::TestHooks {
            before_remove: None,
            before_mkdir: None,
            before_publish: Some(Box::new(move |file: &ManagedFile| {
                if file.directory() != ManagedDirectory::Projects {
                    return;
                }
                if moved_for_hook.exists() {
                    return;
                }
                let _ = std::fs::rename(&projects, &moved_for_hook);
                let _ = symlink(&outside_link, &projects);
            })),
        };
        let storage = FileStorage::open_with_hooks(&layout, hooks).unwrap();
        let app = app_with_layout(layout.clone(), Arc::new(storage));
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let outcome = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
            })
            .unwrap();
        assert!(matches!(
            outcome,
            SaveOutcome::SavedWithUnknownDurability { .. }
        ));
        assert_eq!(std::fs::read(&sentinel).unwrap(), before_bytes);
        assert_eq!(
            std::fs::metadata(&sentinel).unwrap().modified().unwrap(),
            before_modified
        );
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), before_entries);
        assert!(
            moved
                .join(format!("{}.drawcanvas", created.document_id))
                .exists(),
            "publish must stay in the anchored original directory"
        );
        let _ = std::fs::remove_dir_all(&moved);
        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[cfg(unix)]
    #[test]
    fn publish_directory_swap_is_after_replace_for_atomic_replacement() {
        use std::os::unix::fs::symlink;
        let layout = test_layout("b1c-atomic");
        let outside = outside_dir("b1c-atomic-outside");
        let sentinel = outside.join("sentinel.txt");
        std::fs::write(&sentinel, b"outside-atomic").unwrap();
        let before_bytes = std::fs::read(&sentinel).unwrap();
        let before_modified = std::fs::metadata(&sentinel).unwrap().modified().unwrap();
        let projects = layout.root().join("projects");
        let moved = layout.root().join("projects-original");
        let moved_for_hook = moved.clone();
        let outside_link = outside.clone();
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&count);
        let hooks = crate::managed::TestHooks {
            before_remove: None,
            before_mkdir: None,
            before_publish: Some(Box::new(move |file: &ManagedFile| {
                if file.directory() != ManagedDirectory::Projects {
                    return;
                }
                // The first project publish is the new document; swap before
                // the second one (atomic replacement).
                if counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1
                    && !moved_for_hook.exists()
                {
                    let _ = std::fs::rename(&projects, &moved_for_hook);
                    let _ = symlink(&outside_link, &projects);
                }
            })),
        };
        let storage = FileStorage::open_with_hooks(&layout, hooks).unwrap();
        let app = app_with_layout(layout.clone(), Arc::new(storage));
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let first = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
            })
            .unwrap();
        assert!(matches!(first, SaveOutcome::Saved { .. }));
        let second = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
            })
            .unwrap();
        assert!(matches!(
            second,
            SaveOutcome::SavedWithUnknownDurability { .. }
        ));
        assert_eq!(std::fs::read(&sentinel).unwrap(), before_bytes);
        assert_eq!(
            std::fs::metadata(&sentinel).unwrap().modified().unwrap(),
            before_modified
        );
        assert!(
            moved
                .join(format!("{}.drawcanvas", created.document_id))
                .exists(),
            "atomic publish must stay in the anchored original directory"
        );
        let _ = std::fs::remove_dir_all(&outside);
    }
    #[test]
    fn core_app_rejects_known_legacy_overlap_before_creation() {
        let layout = test_layout("b1d-legacy");
        let legacy = layout.root().to_path_buf();
        let nested = NativeLayout::new(layout.root().join("nested"))
            .unwrap()
            .with_known_legacy_root(legacy.clone());
        let error = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: nested,
        })
        .err()
        .expect("overlap must be rejected");
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        assert!(!layout.root().exists());
        assert!(!legacy.exists());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    const V8_FIXTURE: &[u8] = include_bytes!(
        "../../../docs/migration/fixtures/stage3/settings/model-config-v8-no-native.json"
    );
    const FIXTURE_ENCRYPTED_API_KEY: &str = "U1lOVEhFVElDX05PVF9BX1JFQUxfQ0lQSEVSVEVYVA==";

    fn seed_model_config(layout: &NativeLayout) {
        let settings = layout.root().join("settings");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(settings.join("model-config.json"), V8_FIXTURE).unwrap();
    }

    fn model_config_path(layout: &NativeLayout) -> std::path::PathBuf {
        layout.root().join("settings").join("model-config.json")
    }

    fn read_model_config_bytes(layout: &NativeLayout) -> Vec<u8> {
        std::fs::read(model_config_path(layout)).unwrap()
    }

    fn read_model_config_value(layout: &NativeLayout) -> Value {
        serde_json::from_slice(&read_model_config_bytes(layout)).unwrap()
    }

    fn model_app(
        layout: &NativeLayout,
        storage: SharedStorage,
        store: &Arc<SyntheticSecretStore>,
        mock_adapter_injected: bool,
    ) -> CoreApp {
        let credentials: SharedSecretStore = store.clone();
        CoreApp::with_io_and_credentials(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            Arc::new(FixedClock("2026-01-01T00:00:00.000Z".into())),
            storage,
            credentials,
            mock_adapter_injected,
        )
        .unwrap()
    }

    fn provider_config(id: &str, adapter: &str, name: &str, url: &str) -> ProviderConfigInput {
        ProviderConfigInput {
            provider_id: id.into(),
            adapter_id: adapter.into(),
            display_name: name.into(),
            base_url: url.into(),
            enabled: true,
        }
    }

    fn model_input(
        key: &str,
        provider: &str,
        remote: &str,
        kind: ModelKind,
        name: &str,
    ) -> ModelConfigInput {
        ModelConfigInput {
            model_key: key.into(),
            provider_id: provider.into(),
            remote_model_id: remote.into(),
            kind,
            display_name: name.into(),
            enabled: true,
        }
    }

    fn fixture_providers() -> Vec<ProviderConfigInput> {
        vec![
            provider_config(
                "fixture-openai",
                "openai",
                "SYNTHETIC openai",
                "https://api.openai.com/v1",
            ),
            provider_config(
                "fixture-relay",
                "openai-sub2api",
                "SYNTHETIC openai-sub2api",
                "https://relay.fixture.invalid/v1",
            ),
            provider_config(
                "fixture-apimart",
                "apimart",
                "SYNTHETIC apimart",
                "https://apimart.fixture.invalid/v1",
            ),
            provider_config(
                "fixture-volc",
                "volcengine",
                "SYNTHETIC volcengine",
                "https://volc.fixture.invalid/v3",
            ),
            provider_config(
                "fixture-minimax",
                "minimax",
                "SYNTHETIC minimax",
                "https://minimax.fixture.invalid/v1",
            ),
        ]
    }

    fn fixture_models() -> Vec<ModelConfigInput> {
        vec![
            model_input(
                "fixture-openai:gpt-image-2",
                "fixture-openai",
                "gpt-image-2",
                ModelKind::Image,
                "GPT Image 2",
            ),
            model_input(
                "fixture-relay:gpt-image-2",
                "fixture-relay",
                "gpt-image-2",
                ModelKind::Image,
                "GPT Image 2",
            ),
            model_input(
                "fixture-volc:doubao-seedream-5-0-260128",
                "fixture-volc",
                "doubao-seedream-5-0-260128",
                ModelKind::Image,
                "Doubao Seedream 5.0",
            ),
            model_input(
                "fixture-minimax:MiniMax-H3",
                "fixture-minimax",
                "MiniMax-H3",
                ModelKind::Video,
                "MiniMax H3",
            ),
            model_input(
                "fixture-minimax:speech-2.8-hd",
                "fixture-minimax",
                "speech-2.8-hd",
                ModelKind::Audio,
                "MiniMax Speech 2.8 HD",
            ),
            model_input(
                "fixture-openai:gpt-5.6-sol",
                "fixture-openai",
                "gpt-5.6-sol",
                ModelKind::Chat,
                "GPT-5.6 Sol",
            ),
        ]
    }

    fn fixture_routes() -> ModelRoutes {
        ModelRoutes {
            image: vec!["fixture-relay:gpt-image-2".into()],
            video: vec!["fixture-minimax:MiniMax-H3".into()],
            chat: vec!["fixture-openai:gpt-5.6-sol".into()],
            audio: vec!["fixture-minimax:speech-2.8-hd".into()],
        }
    }

    fn fixture_set_request(expected: u64) -> SetModelConfigRequest {
        SetModelConfigRequest {
            expected_config_revision: ConfigRevision::new(expected).unwrap(),
            providers: fixture_providers(),
            models: fixture_models(),
            routes: fixture_routes(),
        }
    }

    fn credential_request(
        provider_id: &str,
        secret: &str,
        expected: u64,
    ) -> SetProviderCredentialRequest {
        SetProviderCredentialRequest {
            expected_config_revision: ConfigRevision::new(expected).unwrap(),
            provider_id: provider_id.into(),
            secret: Secret::new(secret),
        }
    }

    fn clear_request(provider_id: &str, expected: u64) -> ClearProviderCredentialRequest {
        ClearProviderCredentialRequest {
            expected_config_revision: ConfigRevision::new(expected).unwrap(),
            provider_id: provider_id.into(),
        }
    }

    fn active_secret_ref(layout: &NativeLayout, provider_id: &str) -> String {
        read_model_config_value(layout)["_native"]["secretRefs"][provider_id]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn model_config_v8_read_is_non_sensitive_and_does_not_rewrite() {
        let layout = test_layout("m1-read");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        seed_model_config(&layout);
        let before = read_model_config_bytes(&layout);
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert_eq!(snapshot.config_revision, ConfigRevision::new(0).unwrap());
        assert_eq!(snapshot.run_mode, RunMode::Mock);
        assert!(snapshot.catalog.valid);
        assert_eq!(snapshot.providers.len(), 5);
        assert_eq!(snapshot.models.len(), 9);
        assert!(snapshot.providers.iter().all(|provider| {
            !provider.has_api_key
                && provider.credential_state == CredentialState::Missing
                && !provider.cleanup_pending
        }));
        assert_eq!(
            snapshot.routes.image,
            vec![
                "fixture-relay:gpt-image-2",
                "fixture-relay:synthetic-discovered-image",
                "fixture-relay:synthetic-manual-image"
            ]
        );
        assert!(!snapshot.mock_ready);
        assert!(!snapshot.real_ready);
        let wire = serde_json::to_value(&snapshot).unwrap().to_string();
        assert!(!wire.contains("secretRef"));
        assert!(!wire.contains("encryptedApiKey"));
        assert!(!wire.contains("U1lOVEhF"));
        assert_eq!(
            read_model_config_bytes(&layout),
            before,
            "read must not create _native or rewrite the file"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn model_config_upsert_preserves_hidden_and_non_editable_fields() {
        let layout = test_layout("m1-upsert");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        let mut request = fixture_set_request(0);
        request.providers[1].display_name = "Relay Renamed".into();
        request.providers[1].base_url = "https://relay2.fixture.invalid/v1".into();
        request.models[1].display_name = "Relay Image 2".into();
        let outcome = app.set_model_config(request).unwrap();
        assert_eq!(outcome.config_revision, ConfigRevision::new(1).unwrap());
        assert!(outcome.changed);
        assert_eq!(outcome.durability, Durability::Synced);
        let value = read_model_config_value(&layout);
        assert_eq!(value["schemaVersion"], 8);
        assert_eq!(value["_native"]["schemaVersion"], 1);
        assert_eq!(value["_native"]["configRevision"], 1);
        let providers = value["providers"].as_array().unwrap();
        assert_eq!(providers.len(), 5);
        let relay = providers
            .iter()
            .find(|provider| provider["id"] == "fixture-relay")
            .unwrap();
        assert_eq!(relay["encryptedApiKey"], FIXTURE_ENCRYPTED_API_KEY);
        assert_eq!(relay["name"], "Relay Renamed");
        assert_eq!(relay["baseUrl"], "https://relay2.fixture.invalid/v1");
        assert_eq!(relay["connectionStatus"], "untested");
        let models = value["models"].as_array().unwrap();
        assert_eq!(models.len(), 9);
        assert!(models.iter().any(|model| {
            model["key"] == "fixture-relay:synthetic-discovered-image"
                && model["source"] == "discovered"
        }));
        assert!(models.iter().any(|model| {
            model["key"] == "fixture-relay:synthetic-manual-image" && model["source"] == "manual"
        }));
        assert!(models.iter().any(|model| {
            model["key"] == "fixture-apimart:synthetic-unshown-audio" && model["enabled"] == false
        }));
        let relay_model = models
            .iter()
            .find(|model| model["key"] == "fixture-relay:gpt-image-2")
            .unwrap();
        assert_eq!(relay_model["displayName"], "Relay Image 2");
        assert_eq!(
            relay_model["imageSizeMappings"].as_array().unwrap().len(),
            7
        );
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert_eq!(snapshot.config_revision.value(), 1);
        assert_eq!(snapshot.routes.image, vec!["fixture-relay:gpt-image-2"]);
        assert!(
            !snapshot
                .models
                .iter()
                .find(|model| model.model_key == "fixture-relay:synthetic-discovered-image")
                .unwrap()
                .available
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn model_config_noop_does_not_write_or_bump_revision() {
        let layout = test_layout("m1-noop");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        app.set_model_config(fixture_set_request(0)).unwrap();
        let before = read_model_config_bytes(&layout);
        let outcome = app.set_model_config(fixture_set_request(1)).unwrap();
        assert!(!outcome.changed);
        assert_eq!(outcome.config_revision.value(), 1);
        assert_eq!(outcome.durability, Durability::Synced);
        assert_eq!(read_model_config_bytes(&layout), before);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn model_config_rejects_invalid_projection() {
        let layout = test_layout("m1-invalid");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        let cases: Vec<SetModelConfigRequest> = vec![
            {
                let mut request = fixture_set_request(0);
                request.providers[1].base_url = "http://relay.example.test/v1".into();
                request
            },
            {
                let mut request = fixture_set_request(0);
                request.providers[0].base_url = "https://api.openai.com/v2".into();
                request
            },
            {
                let mut request = fixture_set_request(0);
                request.routes.image = vec![
                    "fixture-openai:gpt-image-2".into(),
                    "fixture-relay:gpt-image-2".into(),
                    "fixture-volc:doubao-seedream-5-0-260128".into(),
                    "fixture-openai:gpt-image-2".into(),
                ];
                request
            },
            {
                let mut request = fixture_set_request(0);
                request.routes.chat = vec!["fixture-openai:gpt-image-2".into()];
                request
            },
            {
                let mut request = fixture_set_request(0);
                request.routes.audio = vec!["fixture-apimart:synthetic-unshown-audio".into()];
                request
            },
            {
                let mut request = fixture_set_request(0);
                request.models.push(model_input(
                    "fixture-relay:synthetic-manual-image",
                    "fixture-relay",
                    "synthetic-manual-image",
                    ModelKind::Image,
                    "not-in-catalog",
                ));
                request
            },
            {
                let mut request = fixture_set_request(0);
                request.models[0].model_key = "fixture-openai:other-model".into();
                request
            },
            {
                let mut request = fixture_set_request(0);
                request.providers = (0..51)
                    .map(|index| {
                        provider_config(
                            &format!("cap-provider-{index}"),
                            "openai",
                            "cap",
                            "https://api.openai.com/v1",
                        )
                    })
                    .collect();
                request
            },
        ];
        for request in cases {
            let error = app.set_model_config(request).unwrap_err();
            assert_eq!(error.code(), ErrorCode::InvalidInput, "{}", error.message());
        }
        let value = read_model_config_value(&layout);
        assert!(value.get("_native").is_none());
        let raw = r#"{"expectedConfigRevision":0,"providers":[],"models":[],"routes":{"image":[],"video":[],"chat":[],"audio":[]},"secretRef":{}}"#;
        assert!(serde_json::from_str::<SetModelConfigRequest>(raw).is_err());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn model_config_corrupt_or_over_limit_is_rejected_without_reset() {
        let layout = test_layout("m1-corrupt");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        let cases: Vec<Vec<u8>> = vec![
            br#"{"schemaVersion":7,"providers":[],"models":[],"modelRoutes":{}}"#.to_vec(),
            br#"{"schemaVersion":8,"schemaVersion":8,"providers":[],"models":[],"modelRoutes":{}}"#
                .to_vec(),
            vec![0xff, 0xfe, b'{', b'}'],
            {
                let mut value: Value = serde_json::from_slice(V8_FIXTURE).unwrap();
                value["_native"] = serde_json::json!({
                    "schemaVersion": 2,
                    "configRevision": 1,
                    "secretRefs": {},
                    "pendingSecretCleanup": [],
                });
                serde_json::to_vec_pretty(&value).unwrap()
            },
        ];
        for bytes in cases {
            std::fs::write(model_config_path(&layout), &bytes).unwrap();
            let error = app.get_model_config(GetModelConfigRequest {}).unwrap_err();
            assert_eq!(error.code(), ErrorCode::InvalidFile);
            assert_eq!(read_model_config_bytes(&layout), bytes);
            let error = app.set_model_config(fixture_set_request(0)).unwrap_err();
            assert_eq!(error.code(), ErrorCode::InvalidFile);
            assert_eq!(read_model_config_bytes(&layout), bytes);
        }

        std::fs::write(model_config_path(&layout), V8_FIXTURE).unwrap();
        let mut value = read_model_config_value(&layout);
        value["_native"] = serde_json::json!({
            "schemaVersion": 1,
            "configRevision": MAX_SAFE_REVISION,
            "secretRefs": {},
            "pendingSecretCleanup": [],
        });
        let bytes = serde_json::to_vec_pretty(&value).unwrap();
        std::fs::write(model_config_path(&layout), &bytes).unwrap();
        let error = app
            .set_model_config(fixture_set_request(MAX_SAFE_REVISION))
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        assert!(matches!(
            error.context(),
            Some(ErrorContext::ConfigRevision { expected, current })
                if *expected == MAX_SAFE_REVISION && *current == MAX_SAFE_REVISION
        ));
        assert_eq!(read_model_config_bytes(&layout), bytes);

        std::fs::write(model_config_path(&layout), V8_FIXTURE).unwrap();
        let error = app.set_model_config(fixture_set_request(3)).unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        assert!(matches!(
            error.context(),
            Some(ErrorContext::ConfigRevision {
                expected: 3,
                current: 0
            })
        ));
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn credentials_set_status_clear_and_never_store_plaintext() {
        let layout = test_layout("m1-cred");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        let outcome = app
            .set_provider_credential(credential_request("fixture-relay", "sk-relay-secret-a", 0))
            .unwrap();
        assert!(outcome.has_api_key);
        assert_eq!(outcome.credential_state, CredentialState::Configured);
        assert_eq!(outcome.durability, Durability::Synced);
        assert!(!outcome.cleanup_pending);
        assert_eq!(store.entry_count(), 1);
        let disk = read_model_config_bytes(&layout);
        let text = String::from_utf8(disk).unwrap();
        assert!(!text.contains("sk-relay-secret-a"));
        assert!(text.contains("secretRefs"));
        assert!(text.contains("configRevision"));

        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert_eq!(snapshot.config_revision.value(), 1);
        let relay = snapshot
            .providers
            .iter()
            .find(|provider| provider.provider_id == "fixture-relay")
            .unwrap();
        assert!(relay.has_api_key);
        assert_eq!(relay.credential_state, CredentialState::Configured);
        assert!(!relay.cleanup_pending);
        let wire = serde_json::to_value(&snapshot).unwrap().to_string();
        assert!(!wire.contains("secretRef"));
        assert!(!wire.contains("sk-relay-secret-a"));

        let status = app
            .get_provider_status(GetProviderStatusRequest {})
            .unwrap();
        let relay_status = status
            .providers
            .iter()
            .find(|provider| provider.provider_id == "fixture-relay")
            .unwrap();
        assert!(relay_status.has_api_key);
        assert_eq!(relay_status.credential_state, CredentialState::Configured);

        let cleared = app
            .clear_provider_credential(clear_request("fixture-relay", 1))
            .unwrap();
        assert!(!cleared.has_api_key);
        assert_eq!(cleared.credential_state, CredentialState::Missing);
        assert_eq!(cleared.durability, Durability::Synced);
        assert!(!cleared.cleanup_pending);
        assert_eq!(store.entry_count(), 0);
        assert_eq!(
            app.get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            2
        );

        let cleared = app
            .clear_provider_credential(clear_request("fixture-relay", 2))
            .unwrap();
        assert!(!cleared.has_api_key);
        assert!(!cleared.cleanup_pending);
        assert_eq!(
            app.get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            2,
            "repeated clear is idempotent and must not bump the revision"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn credential_replacement_uses_new_generation_and_cleans_exact_old_item() {
        let layout = test_layout("m1-cred-replace");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        app.set_provider_credential(credential_request(
            "fixture-relay",
            "sk-first-generation",
            0,
        ))
        .unwrap();
        let first = active_secret_ref(&layout, "fixture-relay");
        let outcome = app
            .set_provider_credential(credential_request(
                "fixture-relay",
                "sk-second-generation",
                1,
            ))
            .unwrap();
        assert!(!outcome.cleanup_pending);
        let second = active_secret_ref(&layout, "fixture-relay");
        assert_ne!(first, second);
        assert_eq!(store.entry_count(), 1);
        assert!(
            store.get(&SecretRef::new(first).unwrap()).is_err(),
            "old generation must be deleted after the durable commit"
        );
        assert_eq!(
            store
                .get(&SecretRef::new(second).unwrap())
                .unwrap()
                .expose_for_authorization(),
            "sk-second-generation"
        );
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert_eq!(snapshot.config_revision.value(), 2);
        assert!(
            !snapshot
                .providers
                .iter()
                .find(|provider| provider.provider_id == "fixture-relay")
                .unwrap()
                .cleanup_pending
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn credential_before_replace_keeps_old_config_and_removes_only_new_item() {
        let layout = test_layout("m1-cred-before");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::BeforeOnce));
        let shared: SharedStorage = storage.clone();
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(&layout, shared, &store, false);
        seed_model_config(&layout);
        let before = read_model_config_bytes(&layout);
        let error = app
            .set_provider_credential(credential_request("fixture-relay", "sk-rollback", 0))
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        assert_eq!(error.detail(), Some(ErrorDetail::StorageWriteFailed));
        assert_eq!(store.entry_count(), 0);
        assert_eq!(read_model_config_bytes(&layout), before);
        assert_eq!(
            app.get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            0
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn credential_after_replace_keeps_both_items_and_reports_unknown() {
        let layout = test_layout("m1-cred-after");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(&layout, shared, &store, false);
        seed_model_config(&layout);
        app.set_provider_credential(credential_request("fixture-relay", "sk-old", 0))
            .unwrap();
        let old_ref = active_secret_ref(&layout, "fixture-relay");
        storage.set(FaultMode::AfterOnce);
        let outcome = app
            .set_provider_credential(credential_request("fixture-relay", "sk-new", 1))
            .unwrap();
        assert_eq!(outcome.durability, Durability::Unknown);
        assert!(outcome.cleanup_pending);
        assert!(outcome.has_api_key);
        assert_eq!(store.entry_count(), 2, "both generations must be kept");
        let new_ref = active_secret_ref(&layout, "fixture-relay");
        assert_ne!(old_ref, new_ref);
        assert!(store.get(&SecretRef::new(old_ref).unwrap()).is_ok());
        assert!(store.get(&SecretRef::new(new_ref.clone()).unwrap()).is_ok());
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert_eq!(snapshot.config_revision.value(), 2);
        assert!(
            snapshot
                .providers
                .iter()
                .all(|provider| provider.cleanup_pending)
        );

        let reconciled = app
            .set_provider_credential(credential_request("fixture-relay", "sk-final", 2))
            .unwrap();
        assert_eq!(reconciled.durability, Durability::Synced);
        assert!(!reconciled.cleanup_pending);
        assert_eq!(store.entry_count(), 1);
        assert_eq!(
            app.get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            3
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn credential_cleanup_failure_keeps_pending_fact_and_retry_clears_it() {
        let layout = test_layout("m1-cred-cleanup");
        let store = Arc::new(SyntheticSecretStore::with_faults(false, true));
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        app.set_provider_credential(credential_request("fixture-relay", "sk-orphan", 0))
            .unwrap();
        let cleared = app
            .clear_provider_credential(clear_request("fixture-relay", 1))
            .unwrap();
        assert!(!cleared.has_api_key);
        assert_eq!(cleared.credential_state, CredentialState::Missing);
        assert!(cleared.cleanup_pending);
        assert_eq!(store.entry_count(), 1, "failed delete must keep the item");

        store.clear_delete_fault();
        let cleared = app
            .clear_provider_credential(clear_request("fixture-relay", 2))
            .unwrap();
        assert!(!cleared.cleanup_pending);
        assert_eq!(store.entry_count(), 0);
        assert_eq!(
            app.get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            2,
            "cleanup bookkeeping must not bump the visible revision"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn credential_real_mode_fails_closed_without_a_real_store() {
        let layout = test_layout("m1-cred-real");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Real,
            layout: layout.clone(),
        })
        .unwrap();
        seed_model_config(&layout);
        let error = app
            .set_provider_credential(credential_request("fixture-relay", "sk-real", 0))
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::EncryptionUnavailable);
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert!(!snapshot.real_ready);
        assert!(
            snapshot
                .providers
                .iter()
                .all(|provider| !provider.has_api_key)
        );
        let value = read_model_config_value(&layout);
        assert!(value.get("_native").is_none());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn mock_ready_requires_an_injected_mock_adapter() {
        let layout = test_layout("m1-ready");
        let store = Arc::new(SyntheticSecretStore::new());
        let storage: SharedStorage = Arc::new(open_storage(&layout));
        seed_model_config(&layout);
        let app = model_app(&layout, storage.clone(), &store, false);
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert!(!snapshot.mock_ready);
        assert!(!snapshot.real_ready);
        let app = model_app(&layout, storage, &store, true);
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert!(snapshot.mock_ready);
        assert!(!snapshot.real_ready);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn adapter_change_with_native_credential_is_rejected() {
        let layout = test_layout("m1-adapter-change");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        app.set_provider_credential(credential_request("fixture-relay", "sk-adapter", 0))
            .unwrap();
        let mut request = fixture_set_request(1);
        request.providers[1].adapter_id = "openai".into();
        let error = app.set_model_config(request).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert_eq!(
            app.get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            1
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn config_and_credential_writes_share_one_serial_boundary() {
        let layout = test_layout("m1-concurrency");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = Arc::new(model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        ));
        seed_model_config(&layout);
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let first = {
            let app = app.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                app.set_model_config(fixture_set_request(0)).is_ok()
            })
        };
        let second = {
            let app = app.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                app.set_provider_credential(credential_request("fixture-relay", "sk-race", 0))
                    .is_ok()
            })
        };
        let first = first.join().unwrap();
        let second = second.join().unwrap();
        assert!(
            first ^ second,
            "the shared gate must serialize the two writes: one wins, one conflicts"
        );
        let revision = app
            .get_model_config(GetModelConfigRequest {})
            .unwrap()
            .config_revision
            .value();
        assert_eq!(revision, 1);
        // The loser can retry against the new revision and both edits land.
        if first {
            app.set_provider_credential(credential_request("fixture-relay", "sk-race", 1))
                .unwrap();
        } else {
            app.set_model_config(fixture_set_request(1)).unwrap();
        }
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert_eq!(snapshot.config_revision.value(), 2);
        assert_eq!(snapshot.routes.image, vec!["fixture-relay:gpt-image-2"]);
        let relay = snapshot
            .providers
            .iter()
            .find(|provider| provider.provider_id == "fixture-relay")
            .unwrap();
        assert!(relay.has_api_key);
        assert_eq!(relay.credential_state, CredentialState::Configured);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    struct ReadFaultStorage {
        inner: FileStorage,
    }

    impl ReadFaultStorage {
        fn new(layout: &NativeLayout) -> Self {
            Self {
                inner: open_storage(layout),
            }
        }
    }

    impl crate::runtime::Storage for ReadFaultStorage {
        fn read_bounded(&self, _file: &ManagedFile, _max_bytes: u64) -> std::io::Result<Vec<u8>> {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "injected permission failure",
            ))
        }

        fn exists(&self, file: &ManagedFile) -> bool {
            self.inner.exists(file)
        }

        fn confirm_durable(&self, file: &ManagedFile) -> std::io::Result<()> {
            self.inner.confirm_durable(file)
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
    }

    /// Fails the second atomic write (the maintenance bookkeeping write) after
    /// the main clear commit has already been published and confirmed.
    struct SecondWriteFailStorage {
        inner: FileStorage,
        writes: std::sync::atomic::AtomicUsize,
    }

    impl SecondWriteFailStorage {
        fn new(layout: &NativeLayout) -> Self {
            Self {
                inner: open_storage(layout),
                writes: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl crate::runtime::Storage for SecondWriteFailStorage {
        fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> std::io::Result<Vec<u8>> {
            self.inner.read_bounded(file, max_bytes)
        }

        fn exists(&self, file: &ManagedFile) -> bool {
            self.inner.exists(file)
        }

        fn confirm_durable(&self, file: &ManagedFile) -> std::io::Result<()> {
            self.inner.confirm_durable(file)
        }

        fn write_atomic(
            &self,
            file: &ManagedFile,
            bytes: &[u8],
            policy: WritePolicy,
        ) -> Result<(), AtomicWriteError> {
            let attempt = self
                .writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            if attempt == 2 {
                return Err(AtomicWriteError::BeforeReplace(std::io::Error::other(
                    "injected maintenance write failure",
                )));
            }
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
    }

    fn single_image_v8(provider_enabled: bool, model_available: bool, with_route: bool) -> Vec<u8> {
        let keys: Vec<Value> = if with_route {
            vec![Value::String("p-image:gpt-image-2".into())]
        } else {
            Vec::new()
        };
        serde_json::to_vec_pretty(&serde_json::json!({
            "schemaVersion": 8,
            "providers": [{
                "id": "p-image",
                "name": "P",
                "adapterId": "openai-sub2api",
                "baseUrl": "https://fixture.invalid/v1",
                "enabled": provider_enabled,
            }],
            "models": [{
                "key": "p-image:gpt-image-2",
                "providerId": "p-image",
                "remoteModelId": "gpt-image-2",
                "kind": "image",
                "displayName": "G",
                "source": "builtin",
                "enabled": true,
                "available": model_available,
            }],
            "modelRoutes": {
                "image": {"modelKeys": keys},
                "video": {"modelKeys": []},
                "chat": {"modelKeys": []},
                "audio": {"modelKeys": []},
            },
        }))
        .unwrap()
    }

    fn write_model_config_file(layout: &NativeLayout, bytes: &[u8]) {
        let settings = layout.root().join("settings");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(settings.join("model-config.json"), bytes).unwrap();
    }

    fn write_single_image_v8(layout: &NativeLayout, bytes: &[u8]) {
        write_model_config_file(layout, bytes);
    }

    fn cross_modal_key(kind: &str) -> &'static str {
        match kind {
            "image" => "p-openai:gpt-image-2",
            "chat" => "p-openai:gpt-5.6-sol",
            "video" => "p-minimax:MiniMax-H3",
            "audio" => "p-minimax:speech-2.8-hd",
            _ => unreachable!(),
        }
    }

    fn cross_modal_v8(route_kind: &str, model_kind: &str) -> Vec<u8> {
        let mut routes = serde_json::json!({
            "image": {"modelKeys": []},
            "video": {"modelKeys": []},
            "chat": {"modelKeys": []},
            "audio": {"modelKeys": []},
        });
        routes[route_kind]["modelKeys"] = serde_json::json!([cross_modal_key(model_kind)]);
        serde_json::to_vec_pretty(&serde_json::json!({
            "schemaVersion": 8,
            "providers": [
                {
                    "id": "p-openai",
                    "name": "OpenAI",
                    "adapterId": "openai",
                    "baseUrl": "https://api.openai.com/v1",
                    "enabled": true,
                },
                {
                    "id": "p-minimax",
                    "name": "MiniMax",
                    "adapterId": "minimax",
                    "baseUrl": "https://fixture.invalid/v1",
                    "enabled": true,
                },
            ],
            "models": [
                {
                    "key": "p-openai:gpt-image-2",
                    "providerId": "p-openai",
                    "remoteModelId": "gpt-image-2",
                    "kind": "image",
                    "displayName": "Image",
                    "source": "builtin",
                    "enabled": true,
                    "available": true,
                },
                {
                    "key": "p-openai:gpt-5.6-sol",
                    "providerId": "p-openai",
                    "remoteModelId": "gpt-5.6-sol",
                    "kind": "chat",
                    "displayName": "Chat",
                    "source": "builtin",
                    "enabled": true,
                    "available": true,
                },
                {
                    "key": "p-minimax:MiniMax-H3",
                    "providerId": "p-minimax",
                    "remoteModelId": "MiniMax-H3",
                    "kind": "video",
                    "displayName": "Video",
                    "source": "builtin",
                    "enabled": true,
                    "available": true,
                },
                {
                    "key": "p-minimax:speech-2.8-hd",
                    "providerId": "p-minimax",
                    "remoteModelId": "speech-2.8-hd",
                    "kind": "audio",
                    "displayName": "Audio",
                    "source": "builtin",
                    "enabled": true,
                    "available": true,
                },
            ],
            "modelRoutes": routes,
        }))
        .unwrap()
    }

    fn mixed_candidates_v8(with_ready_image: bool) -> Vec<u8> {
        let mut image_keys = vec![
            serde_json::json!("p-openai:gpt-image-2"),
            serde_json::json!("p-minimax:speech-2.8-hd"),
        ];
        if with_ready_image {
            image_keys.push(serde_json::json!("p-relay:gpt-image-2"));
        }
        serde_json::to_vec_pretty(&serde_json::json!({
            "schemaVersion": 8,
            "providers": [
                {
                    "id": "p-openai",
                    "name": "OpenAI",
                    "adapterId": "openai",
                    "baseUrl": "https://api.openai.com/v1",
                    "enabled": true,
                },
                {
                    "id": "p-relay",
                    "name": "Relay",
                    "adapterId": "openai-sub2api",
                    "baseUrl": "https://fixture.invalid/v1",
                    "enabled": true,
                },
                {
                    "id": "p-minimax",
                    "name": "MiniMax",
                    "adapterId": "minimax",
                    "baseUrl": "https://fixture.invalid/v1",
                    "enabled": true,
                },
            ],
            "models": [
                {
                    "key": "p-openai:gpt-image-2",
                    "providerId": "p-openai",
                    "remoteModelId": "gpt-image-2",
                    "kind": "image",
                    "displayName": "Disabled image",
                    "source": "builtin",
                    "enabled": false,
                    "available": true,
                },
                {
                    "key": "p-relay:gpt-image-2",
                    "providerId": "p-relay",
                    "remoteModelId": "gpt-image-2",
                    "kind": "image",
                    "displayName": "Ready image",
                    "source": "builtin",
                    "enabled": true,
                    "available": true,
                },
                {
                    "key": "p-minimax:speech-2.8-hd",
                    "providerId": "p-minimax",
                    "remoteModelId": "speech-2.8-hd",
                    "kind": "audio",
                    "displayName": "Audio in image route",
                    "source": "builtin",
                    "enabled": true,
                    "available": true,
                },
            ],
            "modelRoutes": {
                "image": {"modelKeys": image_keys},
                "video": {"modelKeys": []},
                "chat": {"modelKeys": []},
                "audio": {"modelKeys": []},
            },
        }))
        .unwrap()
    }

    #[test]
    fn readiness_requires_route_modality_to_match_model_kind() {
        let layout = test_layout("m1c-readiness-kind");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            true,
        );
        for route_kind in ["image", "video", "chat", "audio"] {
            for model_kind in ["image", "video", "chat", "audio"] {
                let bytes = cross_modal_v8(route_kind, model_kind);
                write_model_config_file(&layout, &bytes);
                let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
                assert_eq!(
                    snapshot.mock_ready,
                    route_kind == model_kind,
                    "route {route_kind} with {model_kind} candidate must only be ready when kinds match"
                );
                assert_eq!(
                    read_model_config_bytes(&layout),
                    bytes,
                    "readiness read must keep the old v8 bytes unchanged"
                );
                let routed = match route_kind {
                    "image" => &snapshot.routes.image,
                    "video" => &snapshot.routes.video,
                    "chat" => &snapshot.routes.chat,
                    _ => &snapshot.routes.audio,
                };
                assert_eq!(routed, &vec![cross_modal_key(model_kind).to_string()]);
            }
        }
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn readiness_mixed_candidates_only_count_matching_ready_models() {
        let layout = test_layout("m1c-readiness-mixed");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            true,
        );
        let without_ready = mixed_candidates_v8(false);
        write_model_config_file(&layout, &without_ready);
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert!(!snapshot.mock_ready);
        assert_eq!(snapshot.routes.image.len(), 2);
        assert_eq!(read_model_config_bytes(&layout), without_ready);

        let with_ready = mixed_candidates_v8(true);
        write_model_config_file(&layout, &with_ready);
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert!(snapshot.mock_ready);
        assert_eq!(snapshot.routes.image.len(), 3);
        assert_eq!(read_model_config_bytes(&layout), with_ready);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn clear_pending_retry_requires_durable_confirmation() {
        let layout = test_layout("m1b-clear-confirm");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(&layout, shared, &store, false);
        seed_model_config(&layout);
        app.set_provider_credential(credential_request("fixture-relay", "sk-retry", 0))
            .unwrap();
        storage.set(FaultMode::AfterOnce);
        let cleared = app
            .clear_provider_credential(clear_request("fixture-relay", 1))
            .unwrap();
        assert_eq!(cleared.durability, Durability::Unknown);
        assert!(cleared.cleanup_pending);
        assert_eq!(store.entry_count(), 1);
        assert_eq!(
            app.get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            2
        );
        let before_retry = read_model_config_bytes(&layout);
        let stale = app
            .clear_provider_credential(clear_request("fixture-relay", 1))
            .unwrap_err();
        assert_eq!(stale.code(), ErrorCode::StorageConflict);
        assert_eq!(read_model_config_bytes(&layout), before_retry);

        let confirm_storage = Arc::new(ConfirmFailStorage::new(&layout, true));
        let confirm_shared: SharedStorage = confirm_storage.clone();
        let retry_app = model_app(&layout, confirm_shared, &store, false);
        let blocked = retry_app
            .clear_provider_credential(clear_request("fixture-relay", 2))
            .unwrap();
        assert_eq!(blocked.durability, Durability::Unknown);
        assert!(blocked.cleanup_pending);
        assert_eq!(
            store.entry_count(),
            1,
            "exact old item must not be deleted before the dereferenced config is durable"
        );
        assert_eq!(
            retry_app
                .get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            2
        );

        confirm_storage.set_fail(false);
        let recovered = retry_app
            .clear_provider_credential(clear_request("fixture-relay", 2))
            .unwrap();
        assert_eq!(recovered.durability, Durability::Synced);
        assert!(!recovered.cleanup_pending);
        assert_eq!(store.entry_count(), 0);
        assert_eq!(
            retry_app
                .get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            2,
            "cleanup must not bump the config revision"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn clear_pending_retry_delete_failure_keeps_pending() {
        let layout = test_layout("m1b-clear-delete");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let store = Arc::new(SyntheticSecretStore::with_faults(false, true));
        let app = model_app(&layout, shared, &store, false);
        seed_model_config(&layout);
        app.set_provider_credential(credential_request("fixture-relay", "sk-keep", 0))
            .unwrap();
        storage.set(FaultMode::AfterOnce);
        let cleared = app
            .clear_provider_credential(clear_request("fixture-relay", 1))
            .unwrap();
        assert_eq!(cleared.durability, Durability::Unknown);
        assert!(cleared.cleanup_pending);

        let retried = app
            .clear_provider_credential(clear_request("fixture-relay", 2))
            .unwrap();
        assert_eq!(retried.durability, Durability::Synced);
        assert!(retried.cleanup_pending);
        assert_eq!(store.entry_count(), 1);

        store.clear_delete_fault();
        let recovered = app
            .clear_provider_credential(clear_request("fixture-relay", 2))
            .unwrap();
        assert!(!recovered.cleanup_pending);
        assert_eq!(store.entry_count(), 0);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn clear_bookkeeping_before_failure_is_unknown_after_confirmed_commit() {
        let layout = test_layout("m1b-clear-bookkeeping");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        app.set_provider_credential(credential_request("fixture-relay", "sk-main", 0))
            .unwrap();

        let fail_storage = Arc::new(SecondWriteFailStorage::new(&layout));
        let fail_shared: SharedStorage = fail_storage.clone();
        let app_b = model_app(&layout, fail_shared, &store, false);
        let cleared = app_b
            .clear_provider_credential(clear_request("fixture-relay", 1))
            .unwrap();
        assert_eq!(cleared.durability, Durability::Unknown);
        assert!(cleared.cleanup_pending);
        assert_eq!(
            store.entry_count(),
            0,
            "main commit was confirmed, so the exact old item was deleted"
        );
        assert_eq!(
            app_b
                .get_model_config(GetModelConfigRequest {})
                .unwrap()
                .config_revision
                .value(),
            2,
            "the main clear commit is visible even though bookkeeping failed"
        );

        let app_c = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        let recovered = app_c
            .clear_provider_credential(clear_request("fixture-relay", 2))
            .unwrap();
        assert!(!recovered.cleanup_pending);
        assert_eq!(store.entry_count(), 0);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn disabled_provider_route_is_rejected_and_never_ready() {
        let layout = test_layout("m1b-disabled-provider");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            true,
        );
        let bytes = single_image_v8(false, true, true);
        write_single_image_v8(&layout, &bytes);
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert!(!snapshot.mock_ready);
        assert_eq!(snapshot.routes.image, vec!["p-image:gpt-image-2"]);
        assert!(
            !snapshot
                .providers
                .iter()
                .find(|provider| provider.provider_id == "p-image")
                .unwrap()
                .enabled
        );
        assert_eq!(read_model_config_bytes(&layout), bytes);

        let mut request = SetModelConfigRequest {
            expected_config_revision: ConfigRevision::new(0).unwrap(),
            providers: vec![provider_config(
                "p-image",
                "openai-sub2api",
                "P",
                "https://fixture.invalid/v1",
            )],
            models: vec![model_input(
                "p-image:gpt-image-2",
                "p-image",
                "gpt-image-2",
                ModelKind::Image,
                "G",
            )],
            routes: ModelRoutes {
                image: vec!["p-image:gpt-image-2".into()],
                video: Vec::new(),
                chat: Vec::new(),
                audio: Vec::new(),
            },
        };
        request.providers[0].enabled = false;
        let error = app.set_model_config(request).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert_eq!(read_model_config_bytes(&layout), bytes);

        let cleared_routes = SetModelConfigRequest {
            expected_config_revision: ConfigRevision::new(0).unwrap(),
            providers: vec![{
                let mut provider = provider_config(
                    "p-image",
                    "openai-sub2api",
                    "P",
                    "https://fixture.invalid/v1",
                );
                provider.enabled = false;
                provider
            }],
            models: vec![model_input(
                "p-image:gpt-image-2",
                "p-image",
                "gpt-image-2",
                ModelKind::Image,
                "G",
            )],
            routes: ModelRoutes {
                image: Vec::new(),
                video: Vec::new(),
                chat: Vec::new(),
                audio: Vec::new(),
            },
        };
        app.set_model_config(cleared_routes).unwrap();
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn disk_available_false_blocks_route_and_readiness_without_reset() {
        let layout = test_layout("m1b-available-false");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            true,
        );
        let bytes = single_image_v8(true, false, true);
        write_single_image_v8(&layout, &bytes);
        let snapshot = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert!(!snapshot.mock_ready);
        let model = snapshot
            .models
            .iter()
            .find(|model| model.model_key == "p-image:gpt-image-2")
            .unwrap();
        assert!(!model.available);
        assert!(model.enabled);
        assert_eq!(snapshot.routes.image, vec!["p-image:gpt-image-2"]);
        assert_eq!(
            read_model_config_bytes(&layout),
            bytes,
            "read must not reset the disk available=false fact"
        );

        let request = SetModelConfigRequest {
            expected_config_revision: ConfigRevision::new(0).unwrap(),
            providers: vec![provider_config(
                "p-image",
                "openai-sub2api",
                "P",
                "https://fixture.invalid/v1",
            )],
            models: vec![model_input(
                "p-image:gpt-image-2",
                "p-image",
                "gpt-image-2",
                ModelKind::Image,
                "G",
            )],
            routes: ModelRoutes {
                image: vec!["p-image:gpt-image-2".into()],
                video: Vec::new(),
                chat: Vec::new(),
                audio: Vec::new(),
            },
        };
        let error = app.set_model_config(request).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert_eq!(read_model_config_bytes(&layout), bytes);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn internal_debug_projection_has_no_credential_artifacts() {
        let layout = test_layout("m1b-debug");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        app.set_provider_credential(credential_request("fixture-relay", "sk-debug-sentinel", 0))
            .unwrap();
        let storage = open_storage(&layout);
        let loaded = crate::model_config::load(&storage).unwrap();
        let loaded_debug = format!("{loaded:?}");
        assert!(!loaded_debug.contains("U1lOVEhF"));
        assert!(!loaded_debug.contains("sk-debug-sentinel"));
        assert!(!loaded_debug.contains("secretRef"));
        assert!(!loaded_debug.contains("draw-canvas/"));
        let store_debug = format!("{store:?}");
        assert!(!store_debug.contains("draw-canvas/"));
        assert!(!store_debug.contains("sk-debug-sentinel"));
        assert!(store_debug.contains("entries"));
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn restarted_ram_store_reports_missing_consistently() {
        let layout = test_layout("m1b-restart");
        let first = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        seed_model_config(&layout);
        first
            .set_provider_credential(credential_request("fixture-relay", "sk-disk-ref", 0))
            .unwrap();
        let bytes = read_model_config_bytes(&layout);
        drop(first);

        let restarted = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let snapshot = restarted
            .get_model_config(GetModelConfigRequest {})
            .unwrap();
        let relay = snapshot
            .providers
            .iter()
            .find(|provider| provider.provider_id == "fixture-relay")
            .unwrap();
        assert!(relay.has_api_key);
        assert_eq!(relay.credential_state, CredentialState::Missing);
        assert!(!relay.cleanup_pending);
        let status = restarted
            .get_provider_status(GetProviderStatusRequest {})
            .unwrap();
        let relay_status = status
            .providers
            .iter()
            .find(|provider| provider.provider_id == "fixture-relay")
            .unwrap();
        assert!(relay_status.has_api_key);
        assert_eq!(relay_status.credential_state, CredentialState::Missing);
        assert_eq!(
            read_model_config_bytes(&layout),
            bytes,
            "the disk reference is not auto-cleared"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn credential_store_errors_are_classified() {
        let put_cases = [
            (
                SecretStoreError::NotFound,
                ErrorDetail::ProviderNotConfigured,
            ),
            (
                SecretStoreError::InvalidRef,
                ErrorDetail::ProviderNotConfigured,
            ),
            (
                SecretStoreError::DecryptFailed,
                ErrorDetail::KeyDecryptFailed,
            ),
        ];
        for (index, (store_error, detail)) in put_cases.into_iter().enumerate() {
            let layout = test_layout(&format!("m1b-put-{index}"));
            let store = Arc::new(SyntheticSecretStore::with_put_error(store_error));
            let app = model_app(
                &layout,
                Arc::new(open_storage(&layout)) as SharedStorage,
                &store,
                false,
            );
            seed_model_config(&layout);
            let before = read_model_config_bytes(&layout);
            let error = app
                .set_provider_credential(credential_request("fixture-relay", "sk-put", 0))
                .unwrap_err();
            assert_eq!(error.code(), ErrorCode::ProviderError);
            assert_eq!(error.detail(), Some(detail));
            assert_eq!(read_model_config_bytes(&layout), before);
        }

        let layout = test_layout("m1b-get-errors");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&layout);
        app.set_provider_credential(credential_request("fixture-relay", "sk-read", 0))
            .unwrap();
        for (store_error, expected) in [
            (
                SecretStoreError::DecryptFailed,
                CredentialState::DecryptFailed,
            ),
            (SecretStoreError::Unavailable, CredentialState::Unavailable),
        ] {
            let fault_store = Arc::new(SyntheticSecretStore::with_get_error(store_error));
            let fault_app = model_app(
                &layout,
                Arc::new(open_storage(&layout)) as SharedStorage,
                &fault_store,
                false,
            );
            let snapshot = fault_app
                .get_model_config(GetModelConfigRequest {})
                .unwrap();
            let relay = snapshot
                .providers
                .iter()
                .find(|provider| provider.provider_id == "fixture-relay")
                .unwrap();
            assert!(relay.has_api_key);
            assert_eq!(relay.credential_state, expected);
            let status = fault_app
                .get_provider_status(GetProviderStatusRequest {})
                .unwrap();
            let relay_status = status
                .providers
                .iter()
                .find(|provider| provider.provider_id == "fixture-relay")
                .unwrap();
            assert_eq!(relay_status.credential_state, expected);
        }
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn oversized_config_is_invalid_file_and_io_failure_stays_io_error() {
        let layout = test_layout("m1b-oversize");
        let store = Arc::new(SyntheticSecretStore::new());
        let app = model_app(
            &layout,
            Arc::new(open_storage(&layout)) as SharedStorage,
            &store,
            false,
        );
        let oversize = vec![b' '; crate::model_config::MAX_MODEL_CONFIG_BYTES + 1];
        std::fs::write(model_config_path(&layout), &oversize).unwrap();
        let error = app.get_model_config(GetModelConfigRequest {}).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidFile);
        assert_eq!(read_model_config_bytes(&layout), oversize);

        let io_layout = test_layout("m1b-io-error");
        let io_app = model_app(
            &io_layout,
            Arc::new(ReadFaultStorage::new(&io_layout)) as SharedStorage,
            &store,
            false,
        );
        seed_model_config(&io_layout);
        let error = io_app
            .get_model_config(GetModelConfigRequest {})
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        let _ = std::fs::remove_dir_all(layout.root());
        let _ = std::fs::remove_dir_all(io_layout.root());
    }

    #[test]
    fn model_catalog_read_only_projection_matches_d10() {
        let layout = test_layout("m1b-catalog");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let snapshot = app.get_model_catalog(GetModelCatalogRequest {}).unwrap();
        assert!(snapshot.catalog.valid);
        let expected_sizes = app
            .catalog()
            .expect("valid catalog")
            .image_generation_sizes();
        assert_eq!(
            snapshot.image_generation_sizes, expected_sizes,
            "global image sizes must be projected in the catalog's original order"
        );
        assert_eq!(snapshot.image_generation_sizes.len(), 24);
        assert!(
            snapshot
                .image_generation_sizes
                .iter()
                .any(|size| size == "1152x2048"),
            "the global table entry missing from the template union must be present"
        );
        assert_eq!(snapshot.adapters.len(), 5);
        assert_eq!(
            snapshot.models.len(),
            app.catalog_model_count().unwrap(),
            "all D10 templates must be projected"
        );
        let openai = snapshot
            .adapters
            .iter()
            .find(|adapter| adapter.adapter_id == "openai")
            .unwrap();
        assert_eq!(
            openai.fixed_base_url.as_deref(),
            Some("https://api.openai.com/v1")
        );
        let apimart = snapshot
            .adapters
            .iter()
            .find(|adapter| adapter.adapter_id == "apimart")
            .unwrap();
        assert_eq!(apimart.fixed_base_url, None);
        assert!(
            !snapshot
                .models
                .iter()
                .any(|model| model.adapter_id == "apimart"),
            "APIMart keeps its adapter identity even with zero builtin templates"
        );

        let gpt = snapshot
            .models
            .iter()
            .find(|model| {
                model.adapter_id == "openai-sub2api" && model.remote_model_id == "gpt-image-2"
            })
            .unwrap();
        assert_eq!(gpt.kind, ModelKind::Image);
        let sizing = gpt.image_sizing.as_ref().unwrap();
        assert!(!sizing.options.is_empty());
        assert!(!sizing.default_size.is_empty());
        assert!(
            sizing
                .supported_sizes
                .iter()
                .any(|size| size == "1024x1024")
        );
        let video = snapshot
            .models
            .iter()
            .find(|model| model.kind == ModelKind::Video)
            .unwrap();
        assert!(video.image_sizing.is_none());

        let wire = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            wire["imageGenerationSizes"],
            serde_json::json!(expected_sizes),
            "camelCase wire projection must preserve the exact global order"
        );
        assert!(wire["models"][0].get("key").is_none());
        assert!(wire["models"][0].get("providerId").is_none());
        let text = wire.to_string();
        assert!(!text.contains("secret"));
        assert!(!text.contains("Authorization"));
        assert!(
            !layout
                .root()
                .join("settings")
                .join("model-config.json")
                .exists(),
            "catalog query must not create user configuration"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn invalid_catalog_projection_is_empty_and_never_falls_back() {
        let layout = test_layout("m1b-catalog-invalid");
        let storage: SharedStorage = Arc::new(open_storage(&layout));
        let store = Arc::new(SyntheticSecretStore::new());
        let app = CoreApp::with_io_and_catalog(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            Arc::new(FixedClock("2026-01-01T00:00:00.000Z".into())),
            storage,
            store,
            Err(CatalogError::FileHash),
            false,
        )
        .unwrap();
        let snapshot = app.get_model_catalog(GetModelCatalogRequest {}).unwrap();
        assert!(!snapshot.catalog.valid);
        assert!(snapshot.catalog.error.is_some());
        assert!(snapshot.adapters.is_empty());
        assert!(snapshot.models.is_empty());
        assert!(snapshot.image_generation_sizes.is_empty());
        let wire = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(wire["imageGenerationSizes"], serde_json::json!([]));
        let config = app.get_model_config(GetModelConfigRequest {}).unwrap();
        assert!(!config.catalog.valid);
        assert!(!config.mock_ready);
        let error = app.set_model_config(fixture_set_request(0)).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ProviderError);
        assert_eq!(error.detail(), Some(ErrorDetail::ModelNotConfigured));
        assert!(
            !layout
                .root()
                .join("settings")
                .join("model-config.json")
                .exists()
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    fn note_node(id: &str, x: f64, y: f64) -> CanvasNode {
        serde_json::from_value(serde_json::json!({
            "type": "note",
            "id": id,
            "title": id,
            "x": x,
            "y": y,
        }))
        .unwrap()
    }

    fn add_note(
        app: &CoreApp,
        document_id: &str,
        expected: DocumentRevision,
        id: &str,
        x: f64,
        y: f64,
    ) -> ApplyGraphOperationOutcome {
        app.apply_graph_operation(ApplyGraphOperationRequest {
            document_id: document_id.into(),
            expected_revision: expected,
            operation: GraphOperation::AddNode {
                node: note_node(id, x, y),
            },
        })
        .unwrap()
    }

    fn move_nodes(moves: Vec<NodeMove>) -> GraphOperation {
        GraphOperation::MoveNodes { moves }
    }

    #[test]
    fn move_nodes_uses_one_revision_and_persists_through_reopen() {
        let layout = test_layout("movenodes-persist");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let added_n = add_note(&app, &created.document_id, created.revision, "n", 0.0, 0.0);
        let added_m = add_note(
            &app,
            &created.document_id,
            added_n.revision,
            "m",
            100.0,
            100.0,
        );
        let moved = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: added_m.revision,
                operation: move_nodes(vec![
                    NodeMove {
                        node_id: "n".into(),
                        x: 10.0,
                        y: 20.0,
                    },
                    NodeMove {
                        node_id: "m".into(),
                        x: 110.0,
                        y: 120.0,
                    },
                ]),
            })
            .unwrap();
        assert_eq!(moved.revision.value(), added_m.revision.value() + 1);
        assert_eq!(moved.affected_node_ids, vec!["n", "m"]);
        assert!(moved.session.needs_save);
        let saved = app
            .save_document(SaveDocumentRequest {
                document_id: created.document_id.clone(),
                expected_revision: moved.revision,
            })
            .unwrap();
        assert!(matches!(saved, SaveOutcome::Saved { .. }));
        app.close_document(CloseDocumentRequest {
            document_id: created.document_id.clone(),
            expected_revision: moved.revision,
            discard_changes: false,
        })
        .unwrap();
        drop(app);

        let reopened_app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let reopened = reopened_app
            .open_document(OpenDocumentRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap();
        assert_eq!(
            reopened
                .document
                .nodes
                .iter()
                .find(|node| node.id == "n")
                .unwrap()
                .x,
            10.0
        );
        assert_eq!(
            reopened
                .document
                .nodes
                .iter()
                .find(|node| node.id == "m")
                .unwrap()
                .y,
            120.0
        );
        assert!(!reopened.session.needs_save);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn move_nodes_noop_invalid_and_conflict_leave_state_unchanged() {
        let layout = test_layout("movenodes-side-effects");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let added_n = add_note(&app, &created.document_id, created.revision, "n", 0.0, 0.0);
        let added_m = add_note(
            &app,
            &created.document_id,
            added_n.revision,
            "m",
            100.0,
            100.0,
        );
        app.save_document(SaveDocumentRequest {
            document_id: created.document_id.clone(),
            expected_revision: added_m.revision,
        })
        .unwrap();
        let before = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap();
        assert!(!before.session.needs_save);

        let noop = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: before.session.revision,
                operation: move_nodes(vec![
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
                ]),
            })
            .unwrap();
        assert!(noop.affected_node_ids.is_empty());
        assert_eq!(noop.revision, before.session.revision);
        assert_eq!(noop.document.updated_at, before.document.updated_at);
        assert!(!noop.session.needs_save);

        let invalid_operations = vec![
            move_nodes(Vec::new()),
            move_nodes(vec![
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
            ]),
            move_nodes(vec![NodeMove {
                node_id: "missing".into(),
                x: 1.0,
                y: 1.0,
            }]),
            move_nodes(vec![NodeMove {
                node_id: "n".into(),
                x: f64::NAN,
                y: 1.0,
            }]),
            move_nodes(vec![NodeMove {
                node_id: "n".into(),
                x: 1.0,
                y: f64::INFINITY,
            }]),
            move_nodes(
                (0..501)
                    .map(|index| NodeMove {
                        node_id: format!("n{index}"),
                        x: 0.0,
                        y: 0.0,
                    })
                    .collect(),
            ),
        ];
        for operation in invalid_operations {
            let error = app
                .apply_graph_operation(ApplyGraphOperationRequest {
                    document_id: created.document_id.clone(),
                    expected_revision: before.session.revision,
                    operation,
                })
                .unwrap_err();
            assert_eq!(error.code(), ErrorCode::InvalidInput);
            let after = app
                .get_document_snapshot(GetDocumentSnapshotRequest {
                    document_id: created.document_id.clone(),
                })
                .unwrap();
            assert_eq!(after.session.revision, before.session.revision);
            assert_eq!(after.document.updated_at, before.document.updated_at);
            assert!(!after.session.needs_save);
            assert_eq!(after.document.nodes[0].x, before.document.nodes[0].x);
            assert_eq!(after.document.nodes[0].y, before.document.nodes[0].y);
        }

        let conflict = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: created.revision,
                operation: move_nodes(vec![NodeMove {
                    node_id: "n".into(),
                    x: 5.0,
                    y: 5.0,
                }]),
            })
            .unwrap_err();
        assert_eq!(conflict.code(), ErrorCode::StorageConflict);
        assert!(matches!(
            conflict.context(),
            Some(ErrorContext::Revision { expected, current })
                if *expected == created.revision.value()
                    && *current == before.session.revision.value()
        ));
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn move_nodes_revision_exhaustion_rejects_without_side_effects() {
        let layout = test_layout("movenodes-exhaustion");
        let app = CoreApp::new(CoreAppConfig {
            run_mode: RunMode::Mock,
            layout: layout.clone(),
        })
        .unwrap();
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        add_note(&app, &created.document_id, created.revision, "n", 0.0, 0.0);
        let state = app.get_session(&created.document_id).unwrap();
        {
            let mut state = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.revision = DocumentRevision::new(MAX_SAFE_REVISION).unwrap();
            state.needs_save = false;
        }
        let before = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap();
        assert_eq!(before.session.revision.value(), MAX_SAFE_REVISION);
        let error = app
            .apply_graph_operation(ApplyGraphOperationRequest {
                document_id: created.document_id.clone(),
                expected_revision: DocumentRevision::new(MAX_SAFE_REVISION).unwrap(),
                operation: move_nodes(vec![NodeMove {
                    node_id: "n".into(),
                    x: 9.0,
                    y: 9.0,
                }]),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        assert!(matches!(
            error.context(),
            Some(ErrorContext::Revision { expected, current })
                if *expected == MAX_SAFE_REVISION && *current == MAX_SAFE_REVISION
        ));
        let after = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: created.document_id.clone(),
            })
            .unwrap();
        assert_eq!(after.session.revision.value(), MAX_SAFE_REVISION);
        assert_eq!(after.document.nodes[0].x, 0.0);
        assert_eq!(after.document.updated_at, before.document.updated_at);
        assert!(!after.session.needs_save);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    struct ConfigGateObservingStorage {
        inner: FileStorage,
        gate: Mutex<Option<std::sync::Weak<CoreAppInner>>>,
        observed: std::sync::atomic::AtomicBool,
    }

    impl crate::runtime::Storage for ConfigGateObservingStorage {
        fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> std::io::Result<Vec<u8>> {
            if file.directory() == ManagedDirectory::Settings
                && file.name() == model_config::MODEL_CONFIG_FILE_NAME
            {
                let gate = self
                    .gate
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(inner) = gate.as_ref().and_then(std::sync::Weak::upgrade)
                    && matches!(
                        inner.config_gate.try_lock(),
                        Err(std::sync::TryLockError::WouldBlock)
                    )
                {
                    self.observed
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            crate::runtime::Storage::read_bounded(&self.inner, file, max_bytes)
        }

        fn exists(&self, file: &ManagedFile) -> bool {
            crate::runtime::Storage::exists(&self.inner, file)
        }

        fn write_atomic(
            &self,
            file: &ManagedFile,
            bytes: &[u8],
            policy: WritePolicy,
        ) -> Result<(), AtomicWriteError> {
            crate::runtime::Storage::write_atomic(&self.inner, file, bytes, policy)
        }

        fn write_new(
            &self,
            file: &ManagedFile,
            bytes: &[u8],
            policy: WritePolicy,
        ) -> Result<(), NewWriteError> {
            crate::runtime::Storage::write_new(&self.inner, file, bytes, policy)
        }

        fn confirm_durable(&self, file: &ManagedFile) -> std::io::Result<()> {
            crate::runtime::Storage::confirm_durable(&self.inner, file)
        }
    }

    #[test]
    fn prepare_bridge_loads_model_config_under_the_shared_config_gate() {
        let layout = test_layout("prepare-config-gate");
        let storage = Arc::new(ConfigGateObservingStorage {
            inner: open_storage(&layout),
            gate: Mutex::new(None),
            observed: std::sync::atomic::AtomicBool::new(false),
        });
        let shared: SharedStorage = storage.clone();
        let app = CoreApp::with_io_and_credentials(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            Arc::new(FixedClock("2026-01-01T00:00:00.000Z".into())),
            shared,
            Arc::new(SyntheticSecretStore::new()),
            true,
        )
        .unwrap();
        *storage
            .gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::downgrade(&app.inner));

        let result = app.prepare_image_task(&SubmitImageTaskRequest {
            document_id: "33333333-3333-4333-8333-333333333333".into(),
            node_id: "image-task-fixture".into(),
            batch_index: 0,
            prompt: "cat".into(),
            model_key: None,
            size: "1024x1024".into(),
            reference_image_file_names: None,
        });
        assert_eq!(result.unwrap_err().code(), ErrorCode::NotFound);
        assert!(storage.observed.load(std::sync::atomic::Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(layout.root());
    }

    fn task_app(
        name: &str,
        mock: MockTaskBackend,
        clock: Arc<MutableClock>,
    ) -> (CoreApp, NativeLayout) {
        let layout = test_layout(name);
        let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock,
            storage,
            Arc::new(SyntheticSecretStore::new()),
            mock,
        )
        .unwrap();
        (app, layout)
    }

    fn seed_image_task_config(app: &CoreApp) {
        app.set_model_config(fixture_set_request(0)).unwrap();
    }

    fn image_task_document(app: &CoreApp) -> String {
        let created = app
            .create_document(CreateDocumentRequest {
                name: None,
                document_id: None,
            })
            .unwrap();
        let node: CanvasNode = serde_json::from_value(serde_json::json!({
            "type": "image",
            "id": "image-task-fixture",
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

    fn image_task_request(document_id: &str) -> SubmitImageTaskRequest {
        SubmitImageTaskRequest {
            document_id: document_id.to_string(),
            node_id: "image-task-fixture".into(),
            batch_index: 0,
            prompt: "一只在月光下打盹的橘猫".into(),
            model_key: None,
            size: "1024x1024".into(),
            reference_image_file_names: None,
        }
    }

    #[test]
    fn mock_image_task_success_writes_media_and_updates_node() {
        let clock = Arc::new(MutableClock::new(0));
        let (app, layout) = task_app(
            "t2-success",
            MockTaskBackend::success_after(std::time::Duration::ZERO),
            clock.clone(),
        );
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(submitted.state, TaskState::Queued);
        let task = app
            .get_task(GetTaskRequest {
                task_id: submitted.task_id.clone(),
            })
            .unwrap()
            .task;
        assert!(!task.durability_warning);
        assert!(!task.repair_required);

        let started = app.advance_tasks().unwrap();
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].state, TaskState::Running);
        assert!(app.advance_tasks().unwrap().is_empty());
        let committed = app.advance_tasks().unwrap();
        assert_eq!(committed.len(), 1);
        assert_eq!(committed[0].state, TaskState::Succeeded);
        let task = app
            .get_task(GetTaskRequest {
                task_id: submitted.task_id.clone(),
            })
            .unwrap()
            .task;
        assert!(!task.durability_warning);

        let snapshot = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: document_id.clone(),
            })
            .unwrap();
        let node = snapshot
            .document
            .nodes
            .iter()
            .find(|node| node.id == "image-task-fixture")
            .unwrap();
        assert_eq!(
            node.generation_status,
            Some(CanvasGenerationStatus::Succeeded)
        );
        let file_name = node.image_file_name.clone().unwrap();
        assert!(
            layout
                .root()
                .join("library")
                .join("images")
                .join(&file_name)
                .is_file()
        );
        let media = app
            .read_image_media(ReadImageMediaRequest {
                file_name: file_name.clone(),
            })
            .unwrap();
        assert_eq!(media.bytes, mock_png());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn mock_image_task_cancel_writes_failed_cancel_node_and_late_advance_is_empty() {
        let clock = Arc::new(MutableClock::new(0));
        let (app, layout) = task_app(
            "t2-cancel",
            MockTaskBackend::success_after(std::time::Duration::ZERO),
            clock,
        );
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Running);
        let cancelled = app
            .cancel_task(CancelTaskRequest {
                task_id: submitted.task_id.clone(),
            })
            .unwrap();
        assert_eq!(cancelled.state, TaskState::Cancelled);
        let task = app
            .get_task(GetTaskRequest {
                task_id: submitted.task_id.clone(),
            })
            .unwrap()
            .task;
        assert_eq!(task.state, TaskState::Cancelled);
        assert!(!task.durability_warning);
        let snapshot = app
            .get_document_snapshot(GetDocumentSnapshotRequest { document_id })
            .unwrap();
        let node = snapshot
            .document
            .nodes
            .iter()
            .find(|node| node.id == "image-task-fixture")
            .unwrap();
        assert_eq!(node.generation_status, Some(CanvasGenerationStatus::Failed));
        assert_eq!(node.generation_error.as_deref(), Some("已取消"));
        assert!(app.advance_tasks().unwrap().is_empty());
        let after = app
            .get_task(GetTaskRequest {
                task_id: submitted.task_id,
            })
            .unwrap()
            .task;
        assert_eq!(after.state, TaskState::Cancelled);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn mock_image_task_auth_failure_maps_to_provider_authentication() {
        let clock = Arc::new(MutableClock::new(0));
        let (app, layout) = task_app(
            "t2-auth",
            MockTaskBackend::auth_failure_after(std::time::Duration::ZERO),
            clock,
        );
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(submitted.state, TaskState::Queued);
        assert!(app.advance_tasks().unwrap()[0].state == TaskState::Running);
        assert!(app.advance_tasks().unwrap().is_empty());
        let failed = app.advance_tasks().unwrap();
        assert_eq!(failed[0].state, TaskState::Failed);
        assert_eq!(
            failed[0].error_code.as_deref(),
            Some("PROVIDER_AUTHENTICATION")
        );
        let snapshot = app
            .get_document_snapshot(GetDocumentSnapshotRequest { document_id })
            .unwrap();
        let node = snapshot
            .document
            .nodes
            .iter()
            .find(|node| node.id == "image-task-fixture")
            .unwrap();
        assert_eq!(node.generation_status, Some(CanvasGenerationStatus::Failed));
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn registration_after_then_repair_then_execute_once() {
        let clock = Arc::new(MutableClock::new(0));
        let layout = test_layout("t2-repair-after");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock,
            shared,
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        storage.set(FaultMode::AfterOnce);
        let error = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        let tasks = app
            .list_document_tasks(ListDocumentTasksRequest {
                document_id: document_id.clone(),
            })
            .unwrap()
            .tasks;
        assert_eq!(tasks.len(), 1);
        assert!(tasks[0].repair_required);
        assert_eq!(tasks[0].state, TaskState::Queued);
        storage.set(FaultMode::None);
        let repaired = app
            .repair_task_registration(RepairTaskRegistrationRequest {
                task_id: tasks[0].task_id.clone(),
            })
            .unwrap();
        assert!(repaired.repaired);
        assert!(!repaired.durability_warning);
        assert!(repaired.execution_started);
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Running);
        assert!(app.advance_tasks().unwrap().is_empty());
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Succeeded);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn restart_migrates_running_to_interrupted_and_new_submit_is_new_attempt() {
        let clock = Arc::new(MutableClock::new(0));
        let layout = test_layout("t2-restart");
        let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock.clone(),
            storage.clone(),
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Running);
        let revision = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: document_id.clone(),
            })
            .unwrap()
            .session
            .revision;
        app.save_document(SaveDocumentRequest {
            document_id: document_id.clone(),
            expected_revision: revision,
        })
        .unwrap();
        drop(app);

        let reopened = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock,
            storage,
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        reopened
            .open_document(OpenDocumentRequest {
                document_id: document_id.clone(),
            })
            .unwrap();
        let interrupted = reopened
            .get_task(GetTaskRequest {
                task_id: submitted.task_id.clone(),
            })
            .unwrap()
            .task;
        assert_eq!(interrupted.state, TaskState::Interrupted);
        assert!(!interrupted.durability_warning);
        let second = reopened
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(second.attempt, 2);
        assert_eq!(
            reopened.advance_tasks().unwrap()[0].state,
            TaskState::Running
        );
        assert!(reopened.advance_tasks().unwrap().is_empty());
        assert_eq!(
            reopened.advance_tasks().unwrap()[0].state,
            TaskState::Succeeded
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn timeout_task_fails_with_provider_timeout() {
        let clock = Arc::new(MutableClock::new(0));
        let (app, layout) = task_app(
            "t2-timeout",
            MockTaskBackend::timeout_after(std::time::Duration::from_secs(1)),
            clock.clone(),
        );
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Running);
        clock.advance(180_001);
        assert!(app.advance_tasks().unwrap().is_empty());
        let failed = app.advance_tasks().unwrap();
        assert_eq!(failed[0].state, TaskState::Failed);
        assert_eq!(failed[0].error_code.as_deref(), Some("PROVIDER_TIMEOUT"));
        assert_eq!(submitted.state, TaskState::Queued);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn close_cancels_active_tasks_and_before_keeps_the_session() {
        let clock = Arc::new(MutableClock::new(0));
        let layout = test_layout("t2-close");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock,
            shared,
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        let revision = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: document_id.clone(),
            })
            .unwrap()
            .session
            .revision;
        storage.set(FaultMode::BeforeOnce);
        let error = app
            .close_document(CloseDocumentRequest {
                document_id: document_id.clone(),
                expected_revision: revision,
                discard_changes: true,
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        assert_eq!(
            app.get_task(GetTaskRequest {
                task_id: submitted.task_id.clone()
            })
            .unwrap()
            .task
            .state,
            TaskState::Queued
        );
        storage.set(FaultMode::None);
        let closed = app
            .close_document(CloseDocumentRequest {
                document_id,
                expected_revision: revision,
                discard_changes: true,
            })
            .unwrap();
        assert!(closed.closed);
        assert_eq!(
            app.get_task(GetTaskRequest {
                task_id: submitted.task_id
            })
            .unwrap()
            .task
            .state,
            TaskState::Cancelled
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn cancel_after_keeps_fence_then_retry_confirms() {
        let clock = Arc::new(MutableClock::new(0));
        let layout = test_layout("t2-cancel-after");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock,
            shared,
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Running);
        storage.set(FaultMode::AfterOnce);
        let error = app
            .cancel_task(CancelTaskRequest {
                task_id: submitted.task_id.clone(),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        let after = app
            .get_task(GetTaskRequest {
                task_id: submitted.task_id.clone(),
            })
            .unwrap()
            .task;
        assert_eq!(after.state, TaskState::Cancelled);
        assert!(after.durability_warning);
        let snapshot = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: document_id.clone(),
            })
            .unwrap();
        let node = snapshot
            .document
            .nodes
            .iter()
            .find(|node| node.id == "image-task-fixture")
            .unwrap();
        assert_eq!(
            node.generation_status,
            Some(CanvasGenerationStatus::Generating)
        );
        storage.set(FaultMode::None);
        let retried = app
            .cancel_task(CancelTaskRequest {
                task_id: submitted.task_id.clone(),
            })
            .unwrap();
        assert_eq!(retried.state, TaskState::Cancelled);
        let after = app
            .get_task(GetTaskRequest {
                task_id: submitted.task_id,
            })
            .unwrap()
            .task;
        assert!(!after.durability_warning);
        assert!(app.advance_tasks().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn repair_after_keeps_repair_required_then_retry_succeeds() {
        let clock = Arc::new(MutableClock::new(0));
        let layout = test_layout("t2-repair-after-again");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock,
            shared,
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        storage.set(FaultMode::AfterOnce);
        app.submit_image_task(image_task_request(&document_id))
            .unwrap_err();
        storage.set(FaultMode::None);
        let tasks = app
            .list_document_tasks(ListDocumentTasksRequest {
                document_id: document_id.clone(),
            })
            .unwrap()
            .tasks;
        let task_id = tasks[0].task_id.clone();
        storage.set(FaultMode::AfterOnce);
        let error = app
            .repair_task_registration(RepairTaskRegistrationRequest {
                task_id: task_id.clone(),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        let after = app
            .get_task(GetTaskRequest {
                task_id: task_id.clone(),
            })
            .unwrap()
            .task;
        assert_eq!(after.state, TaskState::Queued);
        assert!(after.repair_required);
        assert!(!after.execution_started);
        storage.set(FaultMode::None);
        let repaired = app
            .repair_task_registration(RepairTaskRegistrationRequest {
                task_id: task_id.clone(),
            })
            .unwrap();
        assert!(repaired.repaired);
        assert!(!repaired.durability_warning);
        assert!(app.advance_tasks().unwrap()[0].state == TaskState::Running);
        assert!(app.advance_tasks().unwrap().is_empty());
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Succeeded);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn queued_repair_required_task_times_out_without_adapter() {
        let clock = Arc::new(MutableClock::new(0));
        let layout = test_layout("t2-queued-timeout");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock.clone(),
            shared,
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        storage.set(FaultMode::AfterOnce);
        app.submit_image_task(image_task_request(&document_id))
            .unwrap_err();
        storage.set(FaultMode::None);
        let task_id = app
            .list_document_tasks(ListDocumentTasksRequest { document_id })
            .unwrap()
            .tasks[0]
            .task_id
            .clone();
        clock.advance(180_001);
        let changed = app.advance_tasks().unwrap();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].state, TaskState::Failed);
        assert_eq!(changed[0].error_code.as_deref(), Some("PROVIDER_TIMEOUT"));
        assert_eq!(
            app.get_task(GetTaskRequest {
                task_id: task_id.clone()
            })
            .unwrap()
            .task
            .state,
            TaskState::Failed
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn mock_constructor_public_success_and_real_rejection() {
        let layout = test_layout("t2-constructor");
        let real = CoreApp::new_with_mock_tasks(
            CoreAppConfig {
                run_mode: RunMode::Real,
                layout: layout.clone(),
            },
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .err()
        .unwrap();
        assert_eq!(real.code(), ErrorCode::InvalidInput);
        assert!(!layout.root().exists());
        let app = CoreApp::new_with_mock_tasks(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        assert!(
            app.get_model_config(GetModelConfigRequest {})
                .unwrap()
                .mock_ready
        );
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(submitted.state, TaskState::Queued);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn terminal_after_is_confirmed_by_next_advance() {
        let clock = Arc::new(MutableClock::new(0));
        let layout = test_layout("t2-terminal-after");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock,
            shared,
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Running);
        assert!(app.advance_tasks().unwrap().is_empty());
        storage.set(FaultMode::AfterAtomicOnce);
        let terminal = app.advance_tasks().unwrap();
        assert_eq!(terminal[0].state, TaskState::Succeeded);
        assert!(terminal[0].durability_warning);
        storage.set(FaultMode::None);
        let confirmed = app.advance_tasks().unwrap();
        assert_eq!(confirmed[0].state, TaskState::Succeeded);
        assert!(!confirmed[0].durability_warning);
        let task = app
            .get_task(GetTaskRequest {
                task_id: submitted.task_id,
            })
            .unwrap()
            .task;
        assert!(!task.durability_warning);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn submit_idempotency_and_changed_input_conflict() {
        let clock = Arc::new(MutableClock::new(0));
        let (app, layout) = task_app(
            "t2-idempotency",
            MockTaskBackend::success_after(std::time::Duration::ZERO),
            clock,
        );
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let request = image_task_request(&document_id);
        let first = app.submit_image_task(request.clone()).unwrap();
        let second = app.submit_image_task(request.clone()).unwrap();
        assert_eq!(first.task_id, second.task_id);
        assert_eq!(first.attempt, second.attempt);
        assert_eq!(
            app.list_document_tasks(ListDocumentTasksRequest {
                document_id: document_id.clone()
            })
            .unwrap()
            .tasks
            .len(),
            1
        );
        let mut changed = request;
        changed.prompt = "另一只猫".into();
        let error = app.submit_image_task(changed).unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        match error.context() {
            Some(ErrorContext::TaskInputChanged { .. }) => {}
            other => panic!("expected task input context, got {other:?}"),
        }
        assert_eq!(
            app.list_document_tasks(ListDocumentTasksRequest { document_id })
                .unwrap()
                .tasks
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn list_node_tasks_sorts_by_batch_then_newest_attempt() {
        let clock = Arc::new(MutableClock::new(0));
        let (app, layout) = task_app(
            "t2-sort",
            MockTaskBackend::success_after(std::time::Duration::ZERO),
            clock,
        );
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let mut batch_one = image_task_request(&document_id);
        batch_one.batch_index = 1;
        app.submit_image_task(batch_one).unwrap();
        app.submit_image_task(image_task_request(&document_id))
            .unwrap();
        let tasks = app
            .list_node_tasks(ListNodeTasksRequest {
                document_id,
                node_id: "image-task-fixture".into(),
            })
            .unwrap()
            .tasks;
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].batch_index, 0);
        assert_eq!(tasks[1].batch_index, 1);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn media_write_failure_marks_task_failed_without_image_reference() {
        let clock = Arc::new(MutableClock::new(0));
        let layout = test_layout("t2-media-failure");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock,
            shared,
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Running);
        assert!(app.advance_tasks().unwrap().is_empty());
        storage.set(FaultMode::BeforeOnce);
        let failed = app.advance_tasks().unwrap();
        assert_eq!(failed[0].state, TaskState::Failed);
        assert_eq!(failed[0].error_code.as_deref(), Some("IO_ERROR"));
        let snapshot = app
            .get_document_snapshot(GetDocumentSnapshotRequest {
                document_id: document_id.clone(),
            })
            .unwrap();
        let node = snapshot
            .document
            .nodes
            .iter()
            .find(|node| node.id == "image-task-fixture")
            .unwrap();
        assert_eq!(node.generation_status, Some(CanvasGenerationStatus::Failed));
        assert!(node.image_file_name.is_none());
        assert!(app.advance_tasks().unwrap().is_empty());
        assert_eq!(submitted.state, TaskState::Queued);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn cancel_before_keeps_pending_result_and_next_advance_commits() {
        let clock = Arc::new(MutableClock::new(0));
        let layout = test_layout("t2-cancel-before");
        let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
        let shared: SharedStorage = storage.clone();
        let app = CoreApp::with_io_and_mock(
            CoreAppConfig {
                run_mode: RunMode::Mock,
                layout: layout.clone(),
            },
            clock,
            shared,
            Arc::new(SyntheticSecretStore::new()),
            MockTaskBackend::success_after(std::time::Duration::ZERO),
        )
        .unwrap();
        seed_image_task_config(&app);
        let document_id = image_task_document(&app);
        let submitted = app
            .submit_image_task(image_task_request(&document_id))
            .unwrap();
        assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Running);
        assert!(app.advance_tasks().unwrap().is_empty());
        storage.set(FaultMode::BeforeOnce);
        let error = app
            .cancel_task(CancelTaskRequest {
                task_id: submitted.task_id.clone(),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        assert_eq!(
            app.get_task(GetTaskRequest {
                task_id: submitted.task_id.clone()
            })
            .unwrap()
            .task
            .state,
            TaskState::Running
        );
        storage.set(FaultMode::None);
        let committed = app.advance_tasks().unwrap();
        assert_eq!(committed[0].state, TaskState::Succeeded);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn mock_failure_scenarios_map_network_dns_and_remote_codes() {
        let cases = [
            (
                "t2-network",
                MockTaskBackend::network_failure_after(std::time::Duration::ZERO),
                "PROVIDER_NETWORK",
            ),
            (
                "t2-dns",
                MockTaskBackend::dns_failure_after(std::time::Duration::ZERO),
                "PROVIDER_DNS",
            ),
            (
                "t2-remote-param",
                MockTaskBackend::remote_parameter_rejection_after(std::time::Duration::ZERO),
                "PROVIDER_REMOTE",
            ),
        ];
        for (name, mock, expected) in cases {
            let clock = Arc::new(MutableClock::new(0));
            let (app, layout) = task_app(name, mock, clock);
            seed_image_task_config(&app);
            let document_id = image_task_document(&app);
            app.submit_image_task(image_task_request(&document_id))
                .unwrap();
            assert_eq!(app.advance_tasks().unwrap()[0].state, TaskState::Running);
            assert!(app.advance_tasks().unwrap().is_empty());
            let failed = app.advance_tasks().unwrap();
            assert_eq!(failed[0].state, TaskState::Failed);
            assert_eq!(failed[0].error_code.as_deref(), Some(expected));
            let _ = std::fs::remove_dir_all(layout.root());
        }
    }

    mod h1_transport {
        use super::*;
        use crate::task_resources::ReservationId;
        use crate::task_resources::{RequestPhase, TRANSPORT_RECEIVE_BYTES};
        use crate::task_transport::{
            ImageTaskTransport, TransportCompletion, TransportJob, TransportOutcome, TransportPoll,
            TransportRetired, TransportStartFailure,
        };

        struct FakeState {
            job: Option<TransportJob>,
            started: usize,
            fail_start: bool,
            completion: Option<TransportCompletion>,
            expired: bool,
            cancel_calls: usize,
            retired: Vec<TransportRetired>,
            task_id: Option<String>,
            reservation: Option<ReservationId>,
            lease_bytes: Option<u64>,
        }

        struct FakeTransport {
            state: Mutex<FakeState>,
        }

        impl FakeTransport {
            fn new() -> Arc<Self> {
                Arc::new(Self {
                    state: Mutex::new(FakeState {
                        job: None,
                        started: 0,
                        fail_start: false,
                        completion: None,
                        expired: false,
                        cancel_calls: 0,
                        retired: Vec::new(),
                        task_id: None,
                        reservation: None,
                        lease_bytes: None,
                    }),
                })
            }

            fn started(&self) -> usize {
                self.state.lock().unwrap().started
            }

            fn lease_bytes(&self) -> Option<u64> {
                self.state.lock().unwrap().lease_bytes
            }

            fn cancel_calls(&self) -> usize {
                self.state.lock().unwrap().cancel_calls
            }

            fn set_fail_start(&self, fail: bool) {
                self.state.lock().unwrap().fail_start = fail;
            }

            fn complete_success(&self, finished_ms: u64) {
                let mut state = self.state.lock().unwrap();
                let job = state.job.take().expect("job must be started");
                state.completion = Some(TransportCompletion::new(
                    job,
                    finished_ms,
                    TransportOutcome::Success(super::super::mock_png().to_vec()),
                ));
            }

            fn retire(&self) {
                let mut state = self.state.lock().unwrap();
                state.job = None;
                let task_id = state.task_id.take().expect("task id");
                let reservation = state.reservation.take().expect("reservation");
                state
                    .retired
                    .push(TransportRetired::new(task_id, reservation));
            }

            fn retire_with(&self, reservation: ReservationId) {
                let mut state = self.state.lock().unwrap();
                let task_id = state.task_id.clone().expect("task id");
                state
                    .retired
                    .push(TransportRetired::new(task_id, reservation));
            }
        }

        impl ImageTaskTransport for FakeTransport {
            fn start(&self, job: TransportJob) -> Result<(), TransportStartFailure> {
                let mut state = self.state.lock().unwrap();
                state.started += 1;
                if state.fail_start {
                    return Err(TransportStartFailure::new(
                        job,
                        DesktopError::new(ErrorCode::ProviderNetwork, None, "fake start refusal"),
                    ));
                }
                state.task_id = Some(job.task_id().to_string());
                state.reservation = Some(job.lease().reservation());
                state.lease_bytes = Some(job.lease().bytes());
                state.job = Some(job);
                Ok(())
            }

            fn poll(&self, _task_id: &str, _now_ms: u64) -> TransportPoll {
                let mut state = self.state.lock().unwrap();
                if let Some(completion) = state.completion.take() {
                    return TransportPoll::Completed(completion);
                }
                if state.expired {
                    return TransportPoll::Expired;
                }
                TransportPoll::Pending
            }

            fn cancel(&self, _task_id: &str) {
                let mut state = self.state.lock().unwrap();
                state.cancel_calls += 1;
                state.expired = true;
            }

            fn take_retired(&self) -> Option<TransportRetired> {
                self.state.lock().unwrap().retired.pop()
            }
        }

        fn transport_app_with(
            storage: SharedStorage,
            layout: &NativeLayout,
            _name: &str,
        ) -> (CoreApp, NativeLayout, Arc<MutableClock>, Arc<FakeTransport>) {
            let clock = Arc::new(MutableClock::new(0));
            let transport = FakeTransport::new();
            let app = CoreApp::with_io_and_transport(
                CoreAppConfig {
                    run_mode: RunMode::Mock,
                    layout: layout.clone(),
                },
                clock.clone(),
                storage,
                transport.clone(),
            )
            .unwrap();
            seed_image_task_config(&app);
            (app, layout.clone(), clock, transport)
        }

        fn start_one(app: &CoreApp) -> String {
            let document_id = image_task_document(app);
            let task = app
                .submit_image_task(image_task_request(&document_id))
                .unwrap()
                .task_id;
            let started = app.advance_tasks().unwrap();
            assert_eq!(started[0].state, TaskState::Running);
            task
        }

        fn task_state(app: &CoreApp, task_id: &str) -> TaskState {
            app.get_task(GetTaskRequest {
                task_id: task_id.to_string(),
            })
            .unwrap()
            .task
            .state
        }

        #[test]
        fn transport_start_reserves_receive_budget_before_start() {
            let layout = test_layout("h1-budget-before-start");
            let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
            let (app, layout, _clock, transport) = transport_app_with(storage, &layout, "unused");
            let task = start_one(&app);
            let before = app.tasks().resources.bytes_used();
            app.advance_tasks().unwrap();
            assert_eq!(transport.started(), 1);
            assert_eq!(transport.lease_bytes(), Some(TRANSPORT_RECEIVE_BYTES));
            assert_eq!(
                app.tasks().resources.bytes_used(),
                before + TRANSPORT_RECEIVE_BYTES
            );
            assert_eq!(task_state(&app, &task), TaskState::Running);
            let _ = std::fs::remove_dir_all(layout.root());
        }

        #[test]
        fn start_failure_returns_job_and_lease_then_retries() {
            let layout = test_layout("h1-start-failure");
            let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
            let (app, layout, _clock, transport) = transport_app_with(storage, &layout, "unused");
            let task = start_one(&app);
            let before = app.tasks().resources.bytes_used();
            transport.set_fail_start(true);
            let error = app.advance_tasks().unwrap_err();
            assert_eq!(error.code(), ErrorCode::ProviderNetwork);
            assert_eq!(transport.started(), 1);
            assert_eq!(app.tasks().resources.bytes_used(), before);
            assert_eq!(task_state(&app, &task), TaskState::Running);

            transport.set_fail_start(false);
            app.advance_tasks().unwrap();
            assert_eq!(transport.started(), 2);
            assert_eq!(transport.lease_bytes(), Some(TRANSPORT_RECEIVE_BYTES));
            assert_eq!(
                app.tasks().resources.bytes_used(),
                before + TRANSPORT_RECEIVE_BYTES
            );
            let _ = std::fs::remove_dir_all(layout.root());
        }

        #[test]
        fn cancel_keeps_lease_until_retired_then_releases() {
            let layout = test_layout("h1-cancel-retire");
            let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
            let (app, layout, _clock, transport) = transport_app_with(storage, &layout, "unused");
            let task = start_one(&app);
            app.advance_tasks().unwrap();
            let reservation = app.tasks().executions.get(&task).expect("slot").reservation;
            app.cancel_task(CancelTaskRequest {
                task_id: task.clone(),
            })
            .unwrap();
            assert_eq!(transport.cancel_calls(), 1);
            {
                let engine = app.tasks();
                assert_eq!(
                    engine.resources.phase(reservation),
                    Some(RequestPhase::Canceling)
                );
                assert_eq!(engine.resources.running_count(), 1);
                assert!(engine.resources.bytes_used() >= TRANSPORT_RECEIVE_BYTES);
            }
            app.cancel_task(CancelTaskRequest {
                task_id: task.clone(),
            })
            .unwrap();
            assert_eq!(transport.cancel_calls(), 1);
            transport.retire();
            app.advance_tasks().unwrap();
            let engine = app.tasks();
            assert_eq!(engine.resources.resident_count(), 0);
            assert_eq!(engine.resources.running_count(), 0);
            assert_eq!(engine.resources.bytes_used(), 0);
            let _ = std::fs::remove_dir_all(layout.root());
        }

        #[test]
        fn cancel_before_keeps_transport_and_result() {
            let layout = test_layout("h1-cancel-before");
            let storage = Arc::new(FaultStorage::new(&layout, FaultMode::None));
            let shared: SharedStorage = storage.clone();
            let (app, layout, _clock, transport) = transport_app_with(shared, &layout, "unused");
            let document_id = image_task_document(&app);
            let task = app
                .submit_image_task(image_task_request(&document_id))
                .unwrap()
                .task_id;
            app.advance_tasks().unwrap();
            app.advance_tasks().unwrap();
            storage.set(FaultMode::BeforeOnce);
            assert!(
                app.cancel_task(CancelTaskRequest {
                    task_id: task.clone(),
                })
                .is_err()
            );
            assert_eq!(transport.cancel_calls(), 0);
            assert_eq!(task_state(&app, &task), TaskState::Running);
            let reservation = app.tasks().executions.get(&task).expect("slot").reservation;
            assert_eq!(
                app.tasks().resources.phase(reservation),
                Some(RequestPhase::Running)
            );

            let deadline = app.tasks().executions.get(&task).expect("slot").deadline_ms;
            transport.complete_success(deadline - 1);
            app.advance_tasks().unwrap();
            let changed = app.advance_tasks().unwrap();
            assert!(
                changed
                    .iter()
                    .any(|snapshot| snapshot.task_id == task
                        && snapshot.state == TaskState::Succeeded)
            );
            transport.retire();
            app.advance_tasks().unwrap();
            assert_eq!(app.tasks().resources.bytes_used(), 0);
            let _ = std::fs::remove_dir_all(layout.root());
        }

        #[test]
        fn completion_before_deadline_is_taken_even_after_now_passes() {
            let layout = test_layout("h1-completed-before-deadline");
            let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
            let (app, layout, clock, transport) = transport_app_with(storage, &layout, "unused");
            let task = start_one(&app);
            app.advance_tasks().unwrap();
            let deadline = app.tasks().executions.get(&task).expect("slot").deadline_ms;
            transport.complete_success(deadline - 1);
            clock.advance(200_000);
            app.advance_tasks().unwrap();
            let changed = app.advance_tasks().unwrap();
            assert!(changed.iter().any(|snapshot| {
                snapshot.task_id == task && snapshot.state == TaskState::Succeeded
            }));
            transport.retire();
            app.advance_tasks().unwrap();
            assert_eq!(app.tasks().resources.bytes_used(), 0);
            let _ = std::fs::remove_dir_all(layout.root());
        }

        #[test]
        fn retired_receipt_before_commit_is_replayed_after_retire() {
            let layout = test_layout("h1-retire-before-commit");
            let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
            let (app, layout, _clock, transport) = transport_app_with(storage, &layout, "unused");
            let task = start_one(&app);
            app.advance_tasks().unwrap();
            let deadline = app.tasks().executions.get(&task).expect("slot").deadline_ms;
            transport.complete_success(deadline - 1);
            // The worker hands back the completion and publishes Retired in the
            // same step, before a commit has registered any retiring slot.
            transport.retire();
            app.advance_tasks().unwrap();
            assert!(
                !app.tasks().retired_receipts.is_empty(),
                "an early receipt is parked, not dropped"
            );
            app.advance_tasks().unwrap();
            assert_eq!(task_state(&app, &task), TaskState::Succeeded);
            let engine = app.tasks();
            assert_eq!(engine.resources.resident_count(), 0);
            assert_eq!(engine.resources.running_count(), 0);
            assert_eq!(engine.resources.bytes_used(), 0);
            assert!(engine.retiring.is_empty());
            assert!(engine.retired_receipts.is_empty());
            let _ = std::fs::remove_dir_all(layout.root());
        }

        #[test]
        fn mismatched_retired_receipt_keeps_the_original_reservation_charged() {
            let layout = test_layout("h1-retire-mismatch");
            let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
            let (app, layout, _clock, transport) = transport_app_with(storage, &layout, "unused");
            let task = start_one(&app);
            app.advance_tasks().unwrap();
            let reservation = app.tasks().executions.get(&task).expect("slot").reservation;
            app.cancel_task(CancelTaskRequest {
                task_id: task.clone(),
            })
            .unwrap();
            transport.retire_with(ReservationId::from_raw(reservation.get() + 1));
            let error = app.advance_tasks().unwrap_err();
            assert_eq!(error.code(), ErrorCode::IoError);
            {
                let engine = app.tasks();
                assert!(engine.retiring.contains_key(&task));
                assert_eq!(
                    engine.resources.phase(reservation),
                    Some(RequestPhase::Canceling)
                );
                assert_eq!(engine.resources.running_count(), 1);
            }
            // A later exact receipt still releases the reservation; the stale
            // mismatched receipt stays parked instead of deleting attribution.
            transport.retire_with(reservation);
            app.advance_tasks().unwrap();
            let engine = app.tasks();
            assert_eq!(engine.resources.resident_count(), 0);
            assert_eq!(engine.resources.running_count(), 0);
            assert_eq!(engine.resources.bytes_used(), 0);
            let _ = std::fs::remove_dir_all(layout.root());
        }

        #[test]
        fn completion_at_or_after_deadline_is_timeout() {
            let layout = test_layout("h1-completed-after-deadline");
            let storage: SharedStorage = Arc::new(FileStorage::open(&layout).unwrap());
            let (app, layout, clock, transport) = transport_app_with(storage, &layout, "unused");
            let task = start_one(&app);
            app.advance_tasks().unwrap();
            let deadline = app.tasks().executions.get(&task).expect("slot").deadline_ms;
            transport.complete_success(deadline);
            clock.advance(200_000);
            app.advance_tasks().unwrap();
            let changed = app.advance_tasks().unwrap();
            let failed = changed
                .iter()
                .find(|snapshot| snapshot.task_id == task)
                .expect("terminal snapshot");
            assert_eq!(failed.state, TaskState::Failed);
            assert_eq!(failed.error_code.as_deref(), Some("PROVIDER_TIMEOUT"));
            transport.retire();
            app.advance_tasks().unwrap();
            assert_eq!(app.tasks().resources.bytes_used(), 0);
            let _ = std::fs::remove_dir_all(layout.root());
        }
    }
}
