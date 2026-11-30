//! M3-T1: strict task table, attempt retention and publication confirmation.
//!
//! Contract source: `docs/migration/task-engine-contract.md` §3–§4/§7,
//! `docs/migration/core-contracts.md` §14.4.1 and review §9.34.
//!
//! This module is deliberately private and unwired: it owns the bounded
//! `tasks/generation-tasks.json` representation, per-key attempt allocation and
//! safe pruning, the `NotPublished / PublishedUnknown / Confirmed` publication
//! protocol with exact-candidate/full-payload confirmation and sealed marker
//! provenance, and the derived task snapshot.
//! U9–U12 methods, execution, cancellation, close integration and restart
//! migration belong to the following batch; nothing here schedules work or
//! reports readiness.
//!
//! The types are not synchronized. Callers must hold the engine task-table
//! boundary (the contract's `T`) while loading, mutating and publishing.

#![allow(dead_code)]

use crate::api::{RunMode, TaskSnapshot, TaskState};
use crate::atomic::WritePolicy;
use crate::document::invalid_file;
use crate::error::{DesktopError, DesktopResult, ErrorCode, ErrorDetail};
use crate::json;
use crate::managed::{ManagedDirectory, ManagedFile};
use crate::runtime::{Storage, format_rfc3339_millis};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;
use uuid::{Uuid, Version};

pub(crate) const TASK_TABLE_FILE_NAME: &str = "generation-tasks.json";
pub(crate) const TASK_TABLE_SCHEMA_VERSION: u32 = 1;
pub(crate) const MAX_TASK_RECORDS: usize = 5000;
pub(crate) const MAX_TASK_TABLE_BYTES: u64 = 20 * 1024 * 1024;
pub(crate) const TASK_DEADLINE_MILLIS: i64 = 180_000;
/// Largest integer that round-trips exactly through the JavaScript wire
/// boundary. Attempts and record versions stop before it instead of wrapping.
pub(crate) const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
pub(crate) const MAX_IMAGE_BATCH_INDEX: u32 = 3;

const MAX_ROUTE_CANDIDATE_INDEX: u32 = 1024;
const MAX_ID_CHARS: usize = 128;
const MAX_PROVIDER_CHARS: usize = 400;
const MAX_REMOTE_MODEL_CHARS: usize = 200;
const MAX_ERROR_TOKEN_CHARS: usize = 64;
const INPUT_REVISION_PREFIX: &str = "input-v1:sha256:";

/// The managed task-table target. `tasks/generation-tasks.json`.
pub(crate) fn task_table_file() -> DesktopResult<ManagedFile> {
    ManagedFile::new(ManagedDirectory::Tasks, TASK_TABLE_FILE_NAME)
        .map_err(|_| DesktopError::new(ErrorCode::IoError, None, "任务表文件名无效"))
}

/// Identity that scopes attempt monotonicity and submit idempotency.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TaskKey {
    pub(crate) document_id: String,
    pub(crate) node_id: String,
    pub(crate) batch_index: u32,
}

impl TaskKey {
    pub(crate) fn of(record: &TaskRecord) -> Self {
        Self {
            document_id: record.document_id.clone(),
            node_id: record.node_id.clone(),
            batch_index: record.batch_index,
        }
    }
}

/// One persisted task row. Fields stay crate-private; `TaskSnapshot` is the
/// only public projection. `deadlineAt` and `recordVersion` are internal:
/// the former is a display/persistence mirror of the 180 s admission deadline,
/// the latter binds confirmation receipts to one exact record version.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TaskRecord {
    pub(crate) task_id: String,
    pub(crate) document_id: String,
    pub(crate) node_id: String,
    pub(crate) batch_index: u32,
    pub(crate) attempt: u64,
    pub(crate) input_revision: String,
    pub(crate) state: TaskState,
    pub(crate) provider_id: String,
    pub(crate) adapter_id: String,
    pub(crate) model_key: String,
    pub(crate) remote_model_id: String,
    pub(crate) execution_mode: RunMode,
    pub(crate) route_candidate_index: u32,
    pub(crate) execution_started: bool,
    pub(crate) durability_warning: bool,
    pub(crate) error_code: Option<String>,
    pub(crate) error_detail: Option<String>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
    pub(crate) deadline_at: String,
    pub(crate) record_version: u64,
}

impl TaskRecord {
    pub(crate) fn key(&self) -> TaskKey {
        TaskKey::of(self)
    }

    /// `repairRequired` is always derived; it is never persisted separately.
    pub(crate) fn repair_required(&self) -> bool {
        self.state == TaskState::Queued && self.durability_warning && !self.execution_started
    }

    /// Public U11 projection. Prompt text, paths and credentials are not
    /// persisted, so none can leak here.
    pub(crate) fn snapshot(&self) -> TaskSnapshot {
        TaskSnapshot {
            task_id: self.task_id.clone(),
            document_id: self.document_id.clone(),
            node_id: self.node_id.clone(),
            batch_index: self.batch_index,
            attempt: self.attempt,
            input_revision: self.input_revision.clone(),
            state: self.state,
            provider_id: self.provider_id.clone(),
            adapter_id: self.adapter_id.clone(),
            model_key: self.model_key.clone(),
            remote_model_id: self.remote_model_id.clone(),
            execution_mode: self.execution_mode,
            route_candidate_index: self.route_candidate_index,
            execution_started: self.execution_started,
            durability_warning: self.durability_warning,
            repair_required: self.repair_required(),
            error_code: self.error_code.clone(),
            error_detail: self.error_detail.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }

    /// Clone with a checked internal version bump and the new update time.
    /// State semantics stay with the caller; publication validation rejects
    /// records that skip the required warning flag for their state.
    pub(crate) fn changed(&self, now: &str) -> DesktopResult<Self> {
        if parse_timestamp_millis(now).is_none() {
            return Err(invalid_input_message("任务更新时间无效"));
        }
        if now < self.updated_at.as_str() {
            return Err(invalid_input_message("任务更新时间不能回退"));
        }
        let mut record = self.clone();
        record.record_version = next_safe_version(self.record_version)?;
        record.updated_at = now.to_string();
        Ok(record)
    }

    /// Same effective input and actual model identity (submit idempotency).
    pub(crate) fn same_effective_identity(&self, other: &Self) -> bool {
        self.input_revision == other.input_revision
            && self.provider_id == other.provider_id
            && self.adapter_id == other.adapter_id
            && self.model_key == other.model_key
            && self.remote_model_id == other.remote_model_id
            && self.execution_mode == other.execution_mode
    }
}

/// The full task table, schemaVersion 1.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TaskTable {
    schema_version: u32,
    tasks: Vec<TaskRecord>,
}

impl TaskTable {
    pub(crate) fn empty() -> Self {
        Self {
            schema_version: TASK_TABLE_SCHEMA_VERSION,
            tasks: Vec::new(),
        }
    }

    /// Read and strictly validate the table. A missing file is an empty table;
    /// a damaged or oversized table is `INVALID_FILE` and is never reset.
    pub(crate) fn load(storage: &dyn Storage) -> DesktopResult<Self> {
        let file = task_table_file()?;
        match storage.read_bounded(&file, MAX_TASK_TABLE_BYTES) {
            Ok(bytes) => Self::decode(&bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::empty()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput
                ) =>
            {
                Err(invalid_file("任务表不可读或超过 20 MB"))
            }
            Err(_) => Err(io_error("读取任务表失败")),
        }
    }

    /// Strict bounded decode: 20 MiB, depth 64, no duplicate keys, no invalid
    /// UTF-8/lone surrogates, no unknown fields, and bounded row contents.
    pub(crate) fn decode(bytes: &[u8]) -> DesktopResult<Self> {
        if bytes.len() as u64 > MAX_TASK_TABLE_BYTES {
            return Err(invalid_file("任务表超过 20 MB 上限"));
        }
        let value = json::parse_bounded(
            bytes,
            usize::try_from(MAX_TASK_TABLE_BYTES).unwrap_or(usize::MAX),
            json::MAX_DEPTH,
        )
        .map_err(|error| invalid_file(format!("任务表 JSON 无效: {}", error.message())))?;
        let table: Self =
            serde_json::from_value(value).map_err(|_| invalid_file("任务表结构无效"))?;
        table.validate()?;
        Ok(table)
    }

    /// Validate and encode the exact candidate bytes. Never write an invalid
    /// in-memory table.
    pub(crate) fn encode(&self) -> DesktopResult<Vec<u8>> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|_| io_error("任务表无法序列化"))?;
        if bytes.len() as u64 > MAX_TASK_TABLE_BYTES {
            return Err(invalid_file("任务表超过 20 MB 上限"));
        }
        Ok(bytes)
    }

    pub(crate) fn validate(&self) -> DesktopResult<()> {
        if self.schema_version != TASK_TABLE_SCHEMA_VERSION {
            return Err(invalid_file("任务表 schemaVersion 不受支持"));
        }
        if self.tasks.len() > MAX_TASK_RECORDS {
            return Err(invalid_file("任务表记录超过 5000 条"));
        }
        let mut seen_ids = BTreeSet::new();
        let mut seen_attempts = BTreeSet::new();
        let mut highest: BTreeMap<TaskKey, u64> = BTreeMap::new();
        for record in &self.tasks {
            validate_record(record)?;
            if !seen_ids.insert(record.task_id.as_str()) {
                return Err(invalid_file("任务表 taskId 重复"));
            }
            if !seen_attempts.insert((
                record.document_id.as_str(),
                record.node_id.as_str(),
                record.batch_index,
                record.attempt,
            )) {
                return Err(invalid_file("任务表 attempt 重复"));
            }
            let entry = highest.entry(record.key()).or_insert(record.attempt);
            *entry = (*entry).max(record.attempt);
        }
        // An older attempt must not stay active once a newer attempt exists for
        // the same key: submit only creates a new attempt after the old one is
        // terminal, and cancel/close must not leave that window ambiguous.
        for record in &self.tasks {
            if is_active(record.state) {
                let highest_for_key = highest
                    .get(&record.key())
                    .copied()
                    .unwrap_or(record.attempt);
                if record.attempt != highest_for_key {
                    return Err(invalid_file("任务表活动记录无效"));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn records(&self) -> &[TaskRecord] {
        &self.tasks
    }

    pub(crate) fn get(&self, task_id: &str) -> Option<&TaskRecord> {
        self.tasks.iter().find(|record| record.task_id == task_id)
    }

    /// The single queued/running task for an input key, if any.
    pub(crate) fn active_for_key(&self, key: &TaskKey) -> Option<&TaskRecord> {
        self.tasks
            .iter()
            .find(|record| is_active(record.state) && same_key(record, key))
    }

    pub(crate) fn max_attempt(&self, key: &TaskKey) -> Option<u64> {
        self.tasks
            .iter()
            .filter(|record| same_key(record, key))
            .map(|record| record.attempt)
            .max()
    }

    /// Next attempt for a key, strictly above every retained representative.
    /// `checked_add` at the safe integer bound is an explicit conflict, never a
    /// wrap, reuse or silently forgotten key.
    pub(crate) fn next_attempt(&self, key: &TaskKey) -> DesktopResult<u64> {
        match self.max_attempt(key) {
            None => Ok(1),
            Some(highest) if highest < MAX_SAFE_INTEGER => Ok(highest + 1),
            Some(_) => Err(conflict("任务 attempt 已达到安全上限")),
        }
    }

    /// Replace one row by taskId after revalidating the whole table. Rolls the
    /// row back if the new table would be invalid. Business identity is frozen
    /// (including attempt and the actual model route); only state, execution
    /// permission, warning/error, `updatedAt` and the internal version may
    /// move. Stage 3 has no candidate-switch protocol; a later batch must add
    /// an explicit route-change transition instead of weakening this guard.
    pub(crate) fn replace_record(&mut self, record: TaskRecord) -> DesktopResult<()> {
        validate_record(&record)?;
        let index = self
            .tasks
            .iter()
            .position(|existing| existing.task_id == record.task_id)
            .ok_or_else(|| invalid_input_message("任务记录不存在"))?;
        validate_business_transition(&self.tasks[index], &record)?;
        let previous = std::mem::replace(&mut self.tasks[index], record);
        if let Err(error) = self.validate() {
            self.tasks[index] = previous;
            return Err(error);
        }
        Ok(())
    }

    /// Remove only old terminal rows that are already durability-confirmed and
    /// have a higher-attempt representative for the same key. Active, Unknown,
    /// pending-cancel and pending-terminal-confirmation rows are never pruned.
    /// Returns the number of removed rows; persistence happens on the next
    /// published candidate.
    pub(crate) fn prune_safe(&mut self) -> usize {
        let mut highest: BTreeMap<TaskKey, u64> = BTreeMap::new();
        for record in &self.tasks {
            let entry = highest.entry(record.key()).or_insert(record.attempt);
            *entry = (*entry).max(record.attempt);
        }
        let before = self.tasks.len();
        self.tasks.retain(|record| {
            if !is_confirmed_terminal(record) {
                return true;
            }
            let highest_for_key = highest
                .get(&record.key())
                .copied()
                .unwrap_or(record.attempt);
            record.attempt >= highest_for_key
        });
        before - self.tasks.len()
    }

    /// Insert a new attempt after safe pruning. Capacity exhaustion is
    /// `IO_ERROR` and leaves the table untouched; the 5000-distinct-key limit
    /// is kept rather than forgetting old keys and regressing attempts.
    pub(crate) fn insert_with_capacity(&mut self, record: TaskRecord) -> DesktopResult<usize> {
        self.validate()?;
        validate_record(&record)?;
        let key = record.key();
        if self
            .tasks
            .iter()
            .any(|existing| existing.task_id == record.task_id)
        {
            return Err(invalid_input_message("任务 taskId 重复"));
        }
        if self
            .tasks
            .iter()
            .any(|existing| is_active(existing.state) && same_key(existing, &key))
        {
            return Err(conflict("相同输入键已有活动任务"));
        }
        let expected = self.next_attempt(&key)?;
        if record.attempt != expected {
            return Err(conflict("任务 attempt 必须单调递增"));
        }
        let is_prunable = |existing: &TaskRecord| {
            is_confirmed_terminal(existing)
                && same_key(existing, &key)
                && existing.attempt < record.attempt
        };
        let prunable = self
            .tasks
            .iter()
            .filter(|existing| is_prunable(existing))
            .count();
        if self.tasks.len().saturating_sub(prunable) >= MAX_TASK_RECORDS {
            return Err(DesktopError::new(
                ErrorCode::IoError,
                None,
                "任务表容量已满，无法创建新任务",
            ));
        }
        if prunable > 0 {
            self.tasks.retain(|existing| !is_prunable(existing));
        }
        self.tasks.push(record);
        Ok(prunable)
    }

    /// Build the marker candidate that clears `durabilityWarning` for exactly
    /// these confirmed facts. Business state, attempt and deadline are kept;
    /// only the internal version and update time move.
    pub(crate) fn mark_facts_confirmed(
        &self,
        facts: &[ConfirmedFact],
        now: &str,
    ) -> DesktopResult<Self> {
        if facts.is_empty() {
            return Ok(self.clone());
        }
        if parse_timestamp_millis(now).is_none() {
            return Err(invalid_input_message("任务更新时间无效"));
        }
        let mut next = self.clone();
        let mut seen = BTreeSet::new();
        for fact in facts {
            if !seen.insert(fact.record.task_id.as_str()) {
                return Err(invalid_input_message("确认事实重复"));
            }
            let record = next
                .tasks
                .iter_mut()
                .find(|record| record.task_id == fact.record.task_id)
                .ok_or_else(|| invalid_input_message("确认事实对应记录不存在"))?;
            // The marker may only flip the warning flag, bump the internal
            // version and move `updatedAt`; every other field must still equal
            // the complete confirmed payload.
            if !fact.matches(record) || !record.durability_warning {
                return Err(invalid_input_message("确认事实与记录不一致"));
            }
            if now < record.updated_at.as_str() {
                return Err(invalid_input_message("任务更新时间不能回退"));
            }
            record.durability_warning = false;
            record.record_version = next_safe_version(record.record_version)?;
            record.updated_at = now.to_string();
        }
        next.validate()?;
        Ok(next)
    }
}

fn next_safe_version(current: u64) -> DesktopResult<u64> {
    current
        .checked_add(1)
        .filter(|next| *next <= MAX_SAFE_INTEGER)
        .ok_or_else(|| conflict("任务记录版本已达到安全上限"))
}

fn same_key(record: &TaskRecord, key: &TaskKey) -> bool {
    record.document_id == key.document_id
        && record.node_id == key.node_id
        && record.batch_index == key.batch_index
}

fn is_active(state: TaskState) -> bool {
    matches!(state, TaskState::Queued | TaskState::Running)
}

fn is_terminal(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Succeeded | TaskState::Failed | TaskState::Cancelled | TaskState::Interrupted
    )
}

/// Confirmed terminal records only: an Unknown terminal fact must survive
/// capacity pressure and restart so it can be reconfirmed.
fn is_confirmed_terminal(record: &TaskRecord) -> bool {
    is_terminal(record.state) && !record.durability_warning
}

/// A persisted row may move only within the frozen business identity. The
/// internal version moves by exactly one and the update time never retreats; a
/// terminal row cannot change state (including terminal-to-terminal).
fn validate_business_transition(previous: &TaskRecord, record: &TaskRecord) -> DesktopResult<()> {
    let identity_unchanged = previous.document_id == record.document_id
        && previous.node_id == record.node_id
        && previous.batch_index == record.batch_index
        && previous.attempt == record.attempt
        && previous.input_revision == record.input_revision
        && previous.provider_id == record.provider_id
        && previous.adapter_id == record.adapter_id
        && previous.model_key == record.model_key
        && previous.remote_model_id == record.remote_model_id
        && previous.execution_mode == record.execution_mode
        && previous.route_candidate_index == record.route_candidate_index
        && previous.created_at == record.created_at
        && previous.deadline_at == record.deadline_at;
    if !identity_unchanged {
        return Err(invalid_input_message("任务记录身份字段不可修改"));
    }
    if record.record_version
        != previous
            .record_version
            .checked_add(1)
            .filter(|version| *version <= MAX_SAFE_INTEGER)
            .ok_or_else(|| conflict("任务记录版本已达到安全上限"))?
    {
        return Err(invalid_input_message("任务记录版本必须严格递增 1"));
    }
    if record.updated_at < previous.updated_at {
        return Err(invalid_input_message("任务更新时间不能回退"));
    }
    if is_terminal(previous.state) && record.state != previous.state {
        return Err(invalid_input_message("已终态任务不能改回活动状态"));
    }
    Ok(())
}

/// A candidate may omit a visible row only through the established safe-prune
/// rule: the row is an already confirmed terminal and a higher-attempt
/// representative for the same key remains in the candidate.
fn candidate_legally_prunes(previous: &TaskRecord, candidate: &TaskTable) -> bool {
    is_confirmed_terminal(previous)
        && candidate
            .records()
            .iter()
            .any(|record| same_key(record, &previous.key()) && record.attempt > previous.attempt)
}

fn validate_record(record: &TaskRecord) -> DesktopResult<()> {
    if !is_canonical_uuid_v4(&record.task_id) {
        return Err(invalid_file("任务表 taskId 无效"));
    }
    if !is_canonical_uuid_v4(&record.document_id) {
        return Err(invalid_file("任务表 documentId 无效"));
    }
    if !valid_bounded_text(&record.node_id, MAX_ID_CHARS) {
        return Err(invalid_file("任务表 nodeId 无效"));
    }
    if record.batch_index > MAX_IMAGE_BATCH_INDEX {
        return Err(invalid_file("任务表 batchIndex 无效"));
    }
    if record.attempt == 0 || record.attempt > MAX_SAFE_INTEGER {
        return Err(invalid_file("任务表 attempt 无效"));
    }
    if !valid_input_revision(&record.input_revision) {
        return Err(invalid_file("任务表 inputRevision 无效"));
    }
    if !valid_bounded_text(&record.provider_id, MAX_PROVIDER_CHARS) {
        return Err(invalid_file("任务表 providerId 无效"));
    }
    if !valid_bounded_text(&record.adapter_id, MAX_PROVIDER_CHARS) {
        return Err(invalid_file("任务表 adapterId 无效"));
    }
    if !valid_bounded_text(&record.model_key, MAX_PROVIDER_CHARS) {
        return Err(invalid_file("任务表 modelKey 无效"));
    }
    if !valid_bounded_text(&record.remote_model_id, MAX_REMOTE_MODEL_CHARS) {
        return Err(invalid_file("任务表 remoteModelId 无效"));
    }
    if record.route_candidate_index > MAX_ROUTE_CANDIDATE_INDEX {
        return Err(invalid_file("任务表 routeCandidateIndex 无效"));
    }
    if record.record_version == 0 || record.record_version > MAX_SAFE_INTEGER {
        return Err(invalid_file("任务表 recordVersion 无效"));
    }
    let created = parse_timestamp_millis(&record.created_at)
        .ok_or_else(|| invalid_file("任务表 createdAt 无效"))?;
    let updated = parse_timestamp_millis(&record.updated_at)
        .ok_or_else(|| invalid_file("任务表 updatedAt 无效"))?;
    let deadline = parse_timestamp_millis(&record.deadline_at)
        .ok_or_else(|| invalid_file("任务表 deadlineAt 无效"))?;
    if updated < created {
        return Err(invalid_file("任务表 updatedAt 早于 createdAt"));
    }
    let expected_deadline = created
        .checked_add(TASK_DEADLINE_MILLIS)
        .ok_or_else(|| invalid_file("任务表时间戳无效"))?;
    if deadline != expected_deadline {
        return Err(invalid_file("任务表 deadlineAt 必须是准入后 180000ms"));
    }
    if let Some(code) = &record.error_code
        && (!valid_error_token(code) || !ErrorCode::ALL.iter().any(|known| known.as_str() == code))
    {
        return Err(invalid_file("任务表 errorCode 无效"));
    }
    if let Some(detail) = &record.error_detail
        && (record.error_code.is_none()
            || !valid_error_token(detail)
            || !ErrorDetail::ALL
                .iter()
                .any(|known| known.as_str() == detail))
    {
        return Err(invalid_file("任务表 errorDetail 无效"));
    }
    validate_state_combination(record)
}

fn validate_state_combination(record: &TaskRecord) -> DesktopResult<()> {
    match record.state {
        TaskState::Running => {
            // Scheduling is only allowed after the queued registration is
            // confirmed, and the running representation itself is not a
            // terminal fact, so it is published without a warning flag.
            if record.durability_warning {
                return Err(invalid_file("任务表 running 记录不能带耐久告警"));
            }
            if !record.execution_started {
                return Err(invalid_file("任务表 running 记录必须已授予执行许可"));
            }
            if record.error_code.is_some() || record.error_detail.is_some() {
                return Err(invalid_file("任务表 running 记录不能带错误"));
            }
        }
        TaskState::Queued => {
            // Queued keeps all four warning/started combinations: a normal
            // registration, an unconfirmed repair candidate and a confirmed
            // repaired task awaiting advance. It never carries an error.
            if record.error_code.is_some() || record.error_detail.is_some() {
                return Err(invalid_file("任务表 queued 记录不能带错误"));
            }
        }
        TaskState::Succeeded => {
            if !record.execution_started {
                return Err(invalid_file("任务表 succeeded 记录必须已执行"));
            }
            if record.error_code.is_some() || record.error_detail.is_some() {
                return Err(invalid_file("任务表 succeeded 记录不能带错误"));
            }
        }
        TaskState::Failed => {
            if record.error_code.is_none() {
                return Err(invalid_file("任务表 failed 记录必须有 errorCode"));
            }
        }
        TaskState::Cancelled | TaskState::Interrupted => {
            if record.error_code.is_some() || record.error_detail.is_some() {
                return Err(invalid_file("任务表取消/中断记录不能带错误"));
            }
        }
    }
    Ok(())
}

fn valid_bounded_text(value: &str, max_chars: usize) -> bool {
    let mut count = 0usize;
    for ch in value.chars() {
        if ch.is_control() {
            return false;
        }
        count += 1;
        if count > max_chars {
            return false;
        }
    }
    count > 0 && value.trim() == value
}

fn valid_error_token(value: &str) -> bool {
    (1..=MAX_ERROR_TOKEN_CHARS).contains(&value.chars().count())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn valid_input_revision(value: &str) -> bool {
    let Some(hex) = value.strip_prefix(INPUT_REVISION_PREFIX) else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_canonical_uuid_v4(value: &str) -> bool {
    Uuid::parse_str(value)
        .is_ok_and(|uuid| uuid.get_version() == Some(Version::Random) && uuid.to_string() == value)
}

/// The admission deadline is fixed by the contract: `createdAt + 180000ms`.
/// Execution timing uses an injected monotonic clock; this UTC string is only
/// persisted for display/recovery.
pub(crate) fn deadline_for(created_at: &str) -> DesktopResult<String> {
    let created = parse_timestamp_millis(created_at)
        .ok_or_else(|| invalid_input_message("任务创建时间无效"))?;
    let deadline = created
        .checked_add(TASK_DEADLINE_MILLIS)
        .ok_or_else(|| invalid_input_message("任务截止时间无效"))?;
    Ok(format_rfc3339_millis(deadline))
}

pub(crate) fn parse_timestamp_millis(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    if bytes.len() != 24
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'.'
        || bytes[23] != b'Z'
    {
        return None;
    }
    let year = parse_digits(&bytes[0..4])?;
    let month = parse_digits(&bytes[5..7])?;
    let day = parse_digits(&bytes[8..10])?;
    let hour = parse_digits(&bytes[11..13])?;
    let minute = parse_digits(&bytes[14..16])?;
    let second = parse_digits(&bytes[17..19])?;
    let millis = parse_digits(&bytes[20..23])?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(i64::from(year), month, day);
    let day_millis = days.checked_mul(86_400_000)?;
    let time_millis = i64::from(hour) * 3_600_000
        + i64::from(minute) * 60_000
        + i64::from(second) * 1_000
        + i64::from(millis);
    let total = day_millis.checked_add(time_millis)?;
    // Reject impossible calendar dates (for example February 30) by requiring
    // the exact formatter round trip.
    if format_rfc3339_millis(total) != value {
        return None;
    }
    Some(total)
}

fn parse_digits(bytes: &[u8]) -> Option<u32> {
    let mut value = 0u32;
    for byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
    }
    Some(value)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// One record the caller intends this publication to confirm. The whole row is
/// captured, not just a few stamps: a receipt is only usable against a record
/// with exactly this business payload, including `inputRevision` and the actual
/// model route. `taskId/attempt/version/state/warning` are therefore bound
/// implicitly and cannot diverge from the rest of the payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordClaim {
    record: TaskRecord,
}

impl RecordClaim {
    /// Capture the current row. Whether this claim may be published is checked
    /// by `publish_business`; terminal and queued facts must still be warning
    /// candidates, running is confirmed scheduling state.
    pub(crate) fn of(record: &TaskRecord) -> Self {
        Self {
            record: record.clone(),
        }
    }

    fn matches(&self, record: &TaskRecord) -> bool {
        record == &self.record
    }
}

/// Opaque proof that one business fact was durably confirmed. It can only be
/// produced by a confirmed business publication or by `WarningFact::confirm`
/// after checking the exact latest row and fsyncing the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfirmedFact {
    record: TaskRecord,
}

impl ConfirmedFact {
    pub(crate) fn task_id(&self) -> &str {
        &self.record.task_id
    }

    pub(crate) fn record(&self) -> &TaskRecord {
        &self.record
    }

    fn from_claim(claim: &RecordClaim) -> Self {
        Self {
            record: claim.record.clone(),
        }
    }

    fn matches(&self, record: &TaskRecord) -> bool {
        record == &self.record
    }

    /// Whether `record` is the authorized marker maintenance of this fact:
    /// warning cleared, version bumped by one, `updatedAt` moved forward, and
    /// every business field unchanged.
    pub(crate) fn matches_marker(&self, record: &TaskRecord) -> bool {
        marker_row_is_authorized(&self.record, record)
    }
}

/// Exact warning row claimed by a business write whose durability is not yet
/// confirmed. This type deliberately cannot clear a warning; it must pass
/// `WarningFact::confirm` against the latest complete table first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WarningFact {
    record: TaskRecord,
}

impl WarningFact {
    /// Capture a warning row from disk or from an `After` candidate. This is a
    /// pending claim, not a confirmed business fact.
    pub(crate) fn of_warning_record(record: &TaskRecord) -> Option<Self> {
        record.durability_warning.then(|| Self {
            record: record.clone(),
        })
    }

    pub(crate) fn task_id(&self) -> &str {
        &self.record.task_id
    }

    pub(crate) fn record(&self) -> &TaskRecord {
        &self.record
    }

    fn from_claim(claim: &RecordClaim) -> Self {
        Self {
            record: claim.record.clone(),
        }
    }

    fn matches(&self, record: &TaskRecord) -> bool {
        record == &self.record
    }

    pub(crate) fn matches_marker(&self, record: &TaskRecord) -> bool {
        marker_row_is_authorized(&self.record, record)
    }

    /// The only upgrade path from a pending warning fact to a confirmed fact:
    /// the exact row must still be the latest table row, then the file and its
    /// directory must be durability-confirmed.
    pub(crate) fn confirm(
        self,
        storage: &dyn Storage,
        visible: &TaskTable,
    ) -> DesktopResult<ConfirmedFact> {
        let current = visible
            .get(&self.record.task_id)
            .ok_or_else(|| conflict("任务确认候选已不存在"))?;
        if current != &self.record {
            return Err(conflict("任务确认候选已被后续写入取代"));
        }
        let file = task_table_file()?;
        storage
            .confirm_durable(&file)
            .map_err(|_| io_error("任务表耐久性未确认"))?;
        Ok(ConfirmedFact {
            record: self.record,
        })
    }
}

/// A marker row may only differ from its confirmed fact in the two maintenance
/// fields and the update time. Everything else, including the full input
/// payload, model route and timestamps, stays frozen.
fn marker_row_is_authorized(fact: &TaskRecord, marker: &TaskRecord) -> bool {
    let Some(expected_version) = fact
        .record_version
        .checked_add(1)
        .filter(|version| *version <= MAX_SAFE_INTEGER)
    else {
        return false;
    };
    let mut expected = fact.clone();
    expected.durability_warning = false;
    expected.record_version = expected_version;
    expected.updated_at = marker.updated_at.clone();
    !marker.durability_warning && marker.updated_at >= fact.updated_at && expected == *marker
}

/// The three persisted-write results. A failed write is a result, not an
/// `Err`: callers must keep its business and durability semantics separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublicationStatus {
    /// The target keeps its previous content; the candidate was never visible.
    NotPublished,
    /// The candidate is visible but file+directory durability is unconfirmed.
    PublishedUnknown,
    /// The candidate was synced (or its exact file+directories were confirmed).
    Confirmed,
}

#[derive(Debug)]
pub(crate) struct PublicationCandidate {
    bytes: Vec<u8>,
    sha256: String,
    claims: Vec<RecordClaim>,
}

impl PublicationCandidate {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn sha256(&self) -> &str {
        &self.sha256
    }

    pub(crate) fn claims(&self) -> &[RecordClaim] {
        &self.claims
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Publication {
    status: PublicationStatus,
    candidate: Arc<PublicationCandidate>,
}

impl Publication {
    pub(crate) fn status(&self) -> PublicationStatus {
        self.status
    }

    pub(crate) fn candidate(&self) -> &PublicationCandidate {
        self.candidate.as_ref()
    }

    /// Facts are only returned for a `Confirmed` write whose claimed records
    /// still match the complete confirmed row, including `inputRevision` and
    /// the actual model route. Claimed running transitions carry no durability
    /// fact.
    pub(crate) fn confirmed_facts(&self, table: &TaskTable) -> Option<Vec<ConfirmedFact>> {
        if self.status != PublicationStatus::Confirmed {
            return None;
        }
        let mut facts = Vec::new();
        for claim in &self.candidate.claims {
            let record = table.get(&claim.record.task_id)?;
            if !claim.matches(record) {
                return None;
            }
            if claim.record.durability_warning {
                facts.push(ConfirmedFact::from_claim(claim));
            }
        }
        Some(facts)
    }

    /// Exact claimed warning rows regardless of whether the write was confirmed.
    /// An `After` candidate may already be visible, so callers keep this fact and
    /// re-verify it against the latest complete table before clearing a marker.
    pub(crate) fn claimed_facts(&self) -> Vec<WarningFact> {
        self.candidate
            .claims
            .iter()
            .filter(|claim| claim.record.durability_warning)
            .map(WarningFact::from_claim)
            .collect()
    }

    /// First After: confirm only the exact candidate bytes currently visible,
    /// then fsync the file and its directory. Any read mismatch or fsync
    /// failure stays `PublishedUnknown`; nothing is cleared.
    pub(crate) fn confirm_exact(&self, storage: &dyn Storage) -> Self {
        if self.status != PublicationStatus::PublishedUnknown {
            return self.clone();
        }
        let Ok(file) = task_table_file() else {
            return self.clone();
        };
        let Ok(bytes) = storage.read_bounded(&file, MAX_TASK_TABLE_BYTES) else {
            return self.clone();
        };
        if bytes != self.candidate.bytes {
            return self.clone();
        }
        if storage.confirm_durable(&file).is_err() {
            return self.clone();
        }
        Self {
            status: PublicationStatus::Confirmed,
            candidate: Arc::clone(&self.candidate),
        }
    }

    /// Rewrite the same still-warning candidate only while it is still the
    /// exact visible table. A `Before` failure leaves the previously visible
    /// identical candidate in place, so both failure shapes remain
    /// `PublishedUnknown`; only a synced rewrite is `Confirmed`. If any later
    /// publication changed the table, the old bytes must not overwrite it.
    pub(crate) fn republish(&self, storage: &dyn Storage) -> DesktopResult<Self> {
        if self.status != PublicationStatus::PublishedUnknown {
            return Err(invalid_input_message("只有未确认候选可以重写确认"));
        }
        let file = task_table_file()?;
        let visible = storage
            .read_bounded(&file, MAX_TASK_TABLE_BYTES)
            .map_err(|_| conflict("任务表已变化，旧候选不能重写"))?;
        if visible != self.candidate.bytes {
            return Err(conflict("任务表已变化，旧候选不能重写"));
        }
        let status = match storage.write_atomic(&file, &self.candidate.bytes, WritePolicy::DURABLE)
        {
            Ok(()) => PublicationStatus::Confirmed,
            Err(_) => PublicationStatus::PublishedUnknown,
        };
        Ok(Self {
            status,
            candidate: Arc::clone(&self.candidate),
        })
    }
}

/// Publish a business transition. Claims must match the candidate table; a
/// terminal/queued fact may only be published as a warning candidate, while a
/// running transition is confirmed scheduling state.
pub(crate) fn publish_business(
    storage: &dyn Storage,
    table: &TaskTable,
    claims: &[RecordClaim],
) -> DesktopResult<Publication> {
    if claims.is_empty() {
        return Err(invalid_input_message("业务提交必须包含待确认记录"));
    }
    let mut seen = BTreeSet::new();
    for claim in claims {
        let record = table
            .get(&claim.record.task_id)
            .ok_or_else(|| invalid_input_message("业务提交记录不存在"))?;
        if !claim.matches(record) || !claim_is_publishable(record) {
            return Err(invalid_input_message("业务提交记录与候选不一致"));
        }
        if !seen.insert(claim.record.task_id.as_str()) {
            return Err(invalid_input_message("业务提交记录重复"));
        }
    }
    // A business publication carries the whole current table, not only the
    // claimed rows. Validate that candidate, then seal it against the latest
    // visible table before any write: existing undeclared rows may not change,
    // be omitted, or have their warning cleared.
    table.validate()?;
    validate_business_candidate(storage, table, claims)?;
    publish_table(storage, table, claims.to_vec())
}

fn validate_business_candidate(
    storage: &dyn Storage,
    table: &TaskTable,
    claims: &[RecordClaim],
) -> DesktopResult<()> {
    let visible = TaskTable::load(storage)?;
    let claimed: BTreeSet<&str> = claims
        .iter()
        .map(|claim| claim.record.task_id.as_str())
        .collect();
    for record in table.records() {
        let Some(previous) = visible.get(&record.task_id) else {
            // A new row has no earlier durable state to protect. Its attempt,
            // capacity and idempotency rules stay with insert_with_capacity and
            // the submit use case, not this provenance gate.
            continue;
        };
        if previous == record {
            continue;
        }
        if claimed.contains(record.task_id.as_str()) {
            validate_business_transition(previous, record)?;
        } else {
            return Err(conflict("业务发布候选包含未声明且未确认的记录变更"));
        }
    }
    for previous in visible.records() {
        if table.get(&previous.task_id).is_some() {
            continue;
        }
        if !candidate_legally_prunes(previous, table) {
            return Err(conflict("业务发布候选遗漏未确认的记录"));
        }
    }
    Ok(())
}

/// Publish warning-flag maintenance after a business fact is confirmed. It
/// requires the confirmed-fact proofs, carries the full table (including other
/// tasks' Unknown rows) and confirms nothing by itself. The candidate must be
/// the currently visible table plus only the authorized fact-row maintenance;
/// this keeps one fact's proof from rewriting another task's unproven row.
pub(crate) fn publish_marker(
    storage: &dyn Storage,
    table: &TaskTable,
    facts: &[ConfirmedFact],
) -> DesktopResult<Publication> {
    if facts.is_empty() {
        return Err(invalid_input_message("标记维护必须基于已确认事实"));
    }
    let mut seen = BTreeSet::new();
    for fact in facts {
        if !seen.insert(fact.record.task_id.as_str()) {
            return Err(invalid_input_message("确认事实重复"));
        }
        let marker = table
            .get(&fact.record.task_id)
            .ok_or_else(|| invalid_input_message("确认事实对应记录不存在"))?;
        if !marker_row_is_authorized(fact.record(), marker) {
            return Err(invalid_input_message("标记候选与确认事实不一致"));
        }
    }
    // A marker candidate is a maintenance edit of the table that is currently
    // visible. Except for the confirmed rows' warning/version/update time, every
    // record must already exist on disk with exactly the same payload. This is
    // what stops A's proof from carrying an unproven false flag for B: B would
    // have to appear as a non-fact row already changed relative to the file.
    let visible = TaskTable::load(storage)?;
    for record in table.records() {
        let current = visible
            .get(&record.task_id)
            .ok_or_else(|| conflict("标记候选与当前任务表不一致"))?;
        if seen.contains(record.task_id.as_str()) {
            let fact = facts
                .iter()
                .find(|fact| fact.record.task_id == record.task_id)
                .ok_or_else(|| invalid_input_message("确认事实对应记录不存在"))?;
            if current != &fact.record && current != record {
                return Err(conflict("标记候选与当前任务表不一致"));
            }
        } else if current != record {
            return Err(conflict("标记候选包含未经确认的记录变更"));
        }
    }
    for record in visible.records() {
        if table.get(&record.task_id).is_none() {
            return Err(conflict("标记候选与当前任务表不一致"));
        }
    }
    publish_table(storage, table, Vec::new())
}

fn claim_is_publishable(record: &TaskRecord) -> bool {
    match record.state {
        TaskState::Running => !record.durability_warning,
        TaskState::Queued
        | TaskState::Succeeded
        | TaskState::Failed
        | TaskState::Cancelled
        | TaskState::Interrupted => record.durability_warning,
    }
}

fn publish_table(
    storage: &dyn Storage,
    table: &TaskTable,
    claims: Vec<RecordClaim>,
) -> DesktopResult<Publication> {
    let bytes = table.encode()?;
    let sha256 = sha256_hex(&bytes);
    let candidate = Arc::new(PublicationCandidate {
        bytes,
        sha256,
        claims,
    });
    let file = task_table_file()?;
    let status = match storage.write_atomic(&file, &candidate.bytes, WritePolicy::DURABLE) {
        Ok(()) => PublicationStatus::Confirmed,
        Err(error) if error.target_replaced() => PublicationStatus::PublishedUnknown,
        Err(_) => PublicationStatus::NotPublished,
    };
    Ok(Publication { status, candidate })
}

/// Internal confirmation maintenance backoff: first attempt is immediate, a
/// failure waits 1 s and then doubles to a 30 s cap. Time is injected
/// monotonic milliseconds; the caller runs at most one attempt per advance.
#[derive(Debug, Clone)]
pub(crate) struct ConfirmationBackoff {
    interval_ms: u64,
    next_at_ms: u64,
}

impl ConfirmationBackoff {
    pub(crate) const INITIAL_MS: u64 = 1_000;
    pub(crate) const MAX_MS: u64 = 30_000;

    pub(crate) fn new(now_ms: u64) -> Self {
        Self {
            interval_ms: Self::INITIAL_MS,
            next_at_ms: now_ms,
        }
    }

    pub(crate) fn due(&self, now_ms: u64) -> bool {
        now_ms >= self.next_at_ms
    }

    pub(crate) fn record_failure(&mut self, now_ms: u64) {
        self.next_at_ms = now_ms.saturating_add(self.interval_ms);
        self.interval_ms = self.interval_ms.saturating_mul(2).min(Self::MAX_MS);
    }

    pub(crate) fn reset(&mut self, now_ms: u64) {
        *self = Self::new(now_ms);
    }

    pub(crate) fn interval_ms(&self) -> u64 {
        self.interval_ms
    }

    pub(crate) fn next_at_ms(&self) -> u64 {
        self.next_at_ms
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

fn invalid_input_message(message: &'static str) -> DesktopError {
    DesktopError::new(ErrorCode::InvalidInput, None, message)
}

fn conflict(message: &'static str) -> DesktopError {
    DesktopError::new(ErrorCode::StorageConflict, None, message)
}

fn io_error(message: &'static str) -> DesktopError {
    DesktopError::new(ErrorCode::IoError, None, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic::{AtomicWriteError, NewWriteError};
    use crate::layout::NativeLayout;
    use crate::runtime::FileStorage;
    use std::collections::VecDeque;
    use std::io;
    use std::sync::{Mutex, MutexGuard};

    const CREATED: &str = "2026-01-01T00:00:00.000Z";
    const DEADLINE: &str = "2026-01-01T00:03:00.000Z";

    fn document_id() -> String {
        Uuid::new_v4().to_string()
    }

    fn record_for(
        document_id: &str,
        node_id: &str,
        batch_index: u32,
        attempt: u64,
        state: TaskState,
        durability_warning: bool,
    ) -> TaskRecord {
        let execution_started = matches!(state, TaskState::Running | TaskState::Succeeded);
        TaskRecord {
            task_id: Uuid::new_v4().to_string(),
            document_id: document_id.to_string(),
            node_id: node_id.to_string(),
            batch_index,
            attempt,
            input_revision: format!("{INPUT_REVISION_PREFIX}{}", "a".repeat(64)),
            state,
            provider_id: "fixture-provider".to_string(),
            adapter_id: "openai".to_string(),
            model_key: "fixture-provider:gpt-image-2".to_string(),
            remote_model_id: "gpt-image-2".to_string(),
            execution_mode: RunMode::Mock,
            route_candidate_index: 0,
            execution_started,
            durability_warning,
            error_code: (state == TaskState::Failed).then(|| "IO_ERROR".to_string()),
            error_detail: None,
            created_at: CREATED.to_string(),
            updated_at: CREATED.to_string(),
            deadline_at: DEADLINE.to_string(),
            record_version: 1,
        }
    }

    fn table_with(records: Vec<TaskRecord>) -> TaskTable {
        let table = raw_table(records);
        table.validate().unwrap();
        table
    }

    fn raw_table(records: Vec<TaskRecord>) -> TaskTable {
        TaskTable {
            schema_version: TASK_TABLE_SCHEMA_VERSION,
            tasks: records,
        }
    }

    #[derive(Debug, Clone, Copy)]
    enum WriteFault {
        Before,
        After,
    }

    #[derive(Debug, Default)]
    struct MemoryState {
        bytes: Option<Vec<u8>>,
        write_faults: VecDeque<WriteFault>,
        confirm_failures: usize,
        write_calls: usize,
        confirm_calls: usize,
        read_error: bool,
    }

    #[derive(Debug, Default)]
    struct MemoryStorage {
        state: Mutex<MemoryState>,
    }

    impl MemoryStorage {
        fn new() -> Self {
            Self::default()
        }

        fn lock(&self) -> MutexGuard<'_, MemoryState> {
            self.state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        fn push_fault(&self, fault: WriteFault) {
            self.lock().write_faults.push_back(fault);
        }

        fn fail_confirms(&self, count: usize) {
            self.lock().confirm_failures = count;
        }

        fn fail_reads(&self) {
            self.lock().read_error = true;
        }

        fn bytes(&self) -> Option<Vec<u8>> {
            self.lock().bytes.clone()
        }

        fn overwrite(&self, bytes: Vec<u8>) {
            self.lock().bytes = Some(bytes);
        }

        fn write_calls(&self) -> usize {
            self.lock().write_calls
        }

        fn confirm_calls(&self) -> usize {
            self.lock().confirm_calls
        }
    }

    impl Storage for MemoryStorage {
        fn read_bounded(&self, _file: &ManagedFile, max_bytes: u64) -> io::Result<Vec<u8>> {
            let state = self.lock();
            if state.read_error {
                return Err(io::Error::other("injected read failure"));
            }
            match &state.bytes {
                Some(bytes) if bytes.len() as u64 > max_bytes => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "injected oversized table",
                )),
                Some(bytes) => Ok(bytes.clone()),
                None => Err(io::Error::new(io::ErrorKind::NotFound, "missing table")),
            }
        }

        fn exists(&self, _file: &ManagedFile) -> bool {
            self.lock().bytes.is_some()
        }

        fn write_atomic(
            &self,
            _file: &ManagedFile,
            bytes: &[u8],
            _policy: WritePolicy,
        ) -> Result<(), AtomicWriteError> {
            let mut state = self.lock();
            state.write_calls += 1;
            match state.write_faults.pop_front() {
                Some(WriteFault::Before) => Err(AtomicWriteError::BeforeReplace(io::Error::other(
                    "injected before",
                ))),
                Some(WriteFault::After) => {
                    state.bytes = Some(bytes.to_vec());
                    Err(AtomicWriteError::AfterReplace(io::Error::other(
                        "injected after",
                    )))
                }
                None => {
                    state.bytes = Some(bytes.to_vec());
                    Ok(())
                }
            }
        }

        fn write_new(
            &self,
            _file: &ManagedFile,
            _bytes: &[u8],
            _policy: WritePolicy,
        ) -> Result<(), NewWriteError> {
            Err(NewWriteError::BeforeReplace(io::Error::other(
                "unused in task store tests",
            )))
        }

        fn confirm_durable(&self, _file: &ManagedFile) -> io::Result<()> {
            let mut state = self.lock();
            state.confirm_calls += 1;
            if state.confirm_failures > 0 {
                state.confirm_failures -= 1;
                Err(io::Error::other("injected confirm failure"))
            } else {
                Ok(())
            }
        }
    }

    fn test_layout(name: &str) -> NativeLayout {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = base.join(format!(
            "drawcanvas-core-task-store-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        NativeLayout::new(dir).unwrap()
    }

    #[test]
    fn task_table_file_is_the_managed_tasks_target() {
        let file = task_table_file().unwrap();
        assert_eq!(file.directory(), ManagedDirectory::Tasks);
        assert_eq!(file.name(), "generation-tasks.json");
    }

    #[test]
    fn task_table_round_trips_with_schema_version_one() {
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Queued, true);
        let table = table_with(vec![record.clone()]);
        let bytes = table.encode().unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["schemaVersion"], 1);
        assert_eq!(value["tasks"][0]["taskId"], record.task_id);
        assert_eq!(value["tasks"][0]["deadlineAt"], DEADLINE);
        assert_eq!(value["tasks"][0]["recordVersion"], 1);
        let decoded = TaskTable::decode(&bytes).unwrap();
        assert_eq!(decoded.records(), table.records());
        assert!(decoded.records()[0].repair_required());
        let snapshot = decoded.records()[0].snapshot();
        assert_eq!(snapshot.task_id, record.task_id);
        assert!(snapshot.repair_required);
        assert!(snapshot.durability_warning);
    }

    #[test]
    fn strict_decode_rejects_unknown_duplicate_utf8_surrogate_depth_and_size() {
        assert!(TaskTable::decode(br#"{"schemaVersion":1,"tasks":[]}"#).is_ok());
        assert_eq!(
            TaskTable::decode(br#"{"schemaVersion":1,"tasks":[],"extra":1}"#)
                .unwrap_err()
                .code(),
            ErrorCode::InvalidFile
        );

        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Queued, false);
        let table = table_with(vec![record]);
        let mut value = serde_json::to_value(&table).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .insert("extra".to_string(), serde_json::json!(true));
        assert_eq!(
            TaskTable::decode(&serde_json::to_vec(&value).unwrap())
                .unwrap_err()
                .code(),
            ErrorCode::InvalidFile
        );
        let mut value = serde_json::to_value(&table).unwrap();
        value["tasks"][0]
            .as_object_mut()
            .unwrap()
            .insert("extra".to_string(), serde_json::json!(true));
        assert_eq!(
            TaskTable::decode(&serde_json::to_vec(&value).unwrap())
                .unwrap_err()
                .code(),
            ErrorCode::InvalidFile
        );

        assert_eq!(
            TaskTable::decode(br#"{"schemaVersion":1,"schemaVersion":1,"tasks":[]}"#)
                .unwrap_err()
                .code(),
            ErrorCode::InvalidFile
        );
        assert_eq!(
            TaskTable::decode(b"{\"schemaVersion\":1,\"tasks\":[]}\xff")
                .unwrap_err()
                .code(),
            ErrorCode::InvalidFile
        );
        assert_eq!(
            TaskTable::decode(br#"{"schemaVersion":1,"tasks":[],"x":"\ud800"}"#)
                .unwrap_err()
                .code(),
            ErrorCode::InvalidFile
        );
        let nested = format!("{}0{}", "{\"a\":".repeat(65), "}".repeat(65));
        assert_eq!(
            TaskTable::decode(nested.as_bytes()).unwrap_err().code(),
            ErrorCode::InvalidFile
        );
        let oversized = vec![b' '; usize::try_from(MAX_TASK_TABLE_BYTES).unwrap() + 1];
        assert_eq!(
            TaskTable::decode(&oversized).unwrap_err().code(),
            ErrorCode::InvalidFile
        );
        assert_eq!(
            TaskTable::decode(br#"{"schemaVersion":2,"tasks":[]}"#)
                .unwrap_err()
                .code(),
            ErrorCode::InvalidFile
        );
        assert_eq!(
            TaskTable::decode(br#"{"schemaVersion":1}"#)
                .unwrap_err()
                .code(),
            ErrorCode::InvalidFile
        );
    }

    #[test]
    fn strict_validation_rejects_bounded_field_and_state_combinations() {
        let document = document_id();
        let valid = record_for(&document, "node-0", 0, 1, TaskState::Queued, false);

        let mut record = valid.clone();
        record.attempt = 0;
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.attempt = MAX_SAFE_INTEGER + 1;
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.batch_index = 4;
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.task_id = "not-a-uuid".to_string();
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.document_id = "00000000-0000-1000-8000-000000000000".to_string();
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.input_revision = "input-v1:sha256:xyz".to_string();
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.deadline_at = "2026-01-01T00:02:59.999Z".to_string();
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.created_at = "2026-01-01T00:00:01.000Z".to_string();
        record.updated_at = "2026-01-01T00:00:00.000Z".to_string();
        record.deadline_at = "2026-01-01T00:03:01.000Z".to_string();
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.record_version = 0;
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.node_id = "node\n0".to_string();
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.node_id = " node-0".to_string();
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = valid.clone();
        record.provider_id = "p".repeat(MAX_PROVIDER_CHARS + 1);
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = record_for(&document, "node-1", 0, 1, TaskState::Running, false);
        record.durability_warning = true;
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = record_for(&document, "node-2", 0, 1, TaskState::Succeeded, true);
        record.error_code = Some("IO_ERROR".to_string());
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = record_for(&document, "node-3", 0, 1, TaskState::Failed, true);
        record.error_code = None;
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = record_for(&document, "node-4", 0, 1, TaskState::Failed, true);
        record.error_code = Some("NOT_A_FROZEN_CODE".to_string());
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = record_for(&document, "node-5", 0, 1, TaskState::Cancelled, true);
        record.error_code = Some("CANCELLED".to_string());
        assert!(raw_table(vec![record]).validate().is_err());

        let mut record = record_for(&document, "node-6", 0, 1, TaskState::Failed, true);
        record.error_detail = Some("NOT_A_FROZEN_DETAIL".to_string());
        assert!(raw_table(vec![record]).validate().is_err());

        // A queued record with an unconfirmed repair permission is accepted;
        // the startup migration batch, not this table, decides execution.
        let mut record = record_for(&document, "node-7", 0, 1, TaskState::Queued, true);
        record.execution_started = true;
        assert!(raw_table(vec![record]).validate().is_ok());
    }

    #[test]
    fn strict_validation_rejects_duplicate_ids_and_attempts_and_old_active_rows() {
        let document = document_id();
        let first = record_for(&document, "node-0", 0, 1, TaskState::Queued, false);
        let mut same_id = record_for(&document, "node-1", 0, 1, TaskState::Queued, false);
        same_id.task_id = first.task_id.clone();
        assert!(raw_table(vec![first.clone(), same_id]).validate().is_err());

        let mut same_attempt = record_for(&document, "node-0", 0, 1, TaskState::Queued, false);
        same_attempt.task_id = Uuid::new_v4().to_string();
        assert!(
            raw_table(vec![first.clone(), same_attempt])
                .validate()
                .is_err()
        );

        let newer = record_for(&document, "node-0", 0, 2, TaskState::Queued, false);
        assert!(raw_table(vec![first.clone(), newer]).validate().is_err());

        let running = record_for(&document, "node-0", 0, 1, TaskState::Running, false);
        let terminal = record_for(&document, "node-0", 0, 2, TaskState::Succeeded, false);
        assert!(raw_table(vec![running, terminal]).validate().is_err());
    }

    #[test]
    fn table_count_is_bounded_before_row_validation() {
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Queued, false);
        let table = TaskTable {
            schema_version: TASK_TABLE_SCHEMA_VERSION,
            tasks: vec![record; MAX_TASK_RECORDS + 1],
        };
        assert_eq!(table.validate().unwrap_err().code(), ErrorCode::InvalidFile);
    }

    #[test]
    fn load_missing_is_empty_bad_table_is_invalid_file_and_io_error_is_distinct() {
        let empty = MemoryStorage::new();
        assert!(TaskTable::load(&empty).unwrap().records().is_empty());

        let damaged = br#"{"schemaVersion":2,"tasks":[]}"#.to_vec();
        let storage = MemoryStorage::new();
        storage.overwrite(damaged.clone());
        let error = TaskTable::load(&storage).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidFile);
        assert_eq!(storage.bytes().unwrap(), damaged);

        let storage = MemoryStorage::new();
        storage.fail_reads();
        assert_eq!(
            TaskTable::load(&storage).unwrap_err().code(),
            ErrorCode::IoError
        );

        let storage = MemoryStorage::new();
        storage.overwrite(vec![
            b' ';
            usize::try_from(MAX_TASK_TABLE_BYTES).unwrap() + 1
        ]);
        assert_eq!(
            TaskTable::load(&storage).unwrap_err().code(),
            ErrorCode::InvalidFile
        );
    }

    #[test]
    fn attempts_increase_across_pruning_reload_and_never_wrap() {
        let document = document_id();
        let key = TaskKey {
            document_id: document.clone(),
            node_id: "node-0".to_string(),
            batch_index: 0,
        };
        let mut table = TaskTable::empty();
        let first = record_for(&document, "node-0", 0, 1, TaskState::Succeeded, false);
        table.insert_with_capacity(first.clone()).unwrap();
        assert_eq!(table.next_attempt(&key).unwrap(), 2);

        let second = record_for(&document, "node-0", 0, 2, TaskState::Succeeded, false);
        assert_eq!(table.insert_with_capacity(second.clone()).unwrap(), 1);
        assert!(table.get(&first.task_id).is_none());
        assert_eq!(table.records().len(), 1);
        assert_eq!(table.next_attempt(&key).unwrap(), 3);

        let bytes = table.encode().unwrap();
        let mut reloaded = TaskTable::decode(&bytes).unwrap();
        assert_eq!(reloaded.next_attempt(&key).unwrap(), 3);
        let third = record_for(&document, "node-0", 0, 3, TaskState::Succeeded, false);
        assert_eq!(reloaded.insert_with_capacity(third.clone()).unwrap(), 1);
        assert!(reloaded.get(&second.task_id).is_none());
        assert_eq!(reloaded.next_attempt(&key).unwrap(), 4);

        let mut capped = TaskTable::empty();
        let mut record = record_for(
            &document,
            "node-0",
            0,
            MAX_SAFE_INTEGER,
            TaskState::Succeeded,
            false,
        );
        record.task_id = Uuid::new_v4().to_string();
        capped.tasks.push(record);
        capped.validate().unwrap();
        assert_eq!(
            capped.next_attempt(&key).unwrap_err().code(),
            ErrorCode::StorageConflict
        );
    }

    #[test]
    fn pruning_keeps_unknown_active_and_pending_cancel_rows() {
        let document = document_id();
        let unknown = record_for(&document, "node-0", 0, 1, TaskState::Cancelled, true);
        let cancelled = record_for(&document, "node-0", 0, 2, TaskState::Cancelled, false);
        let running = record_for(&document, "node-1", 0, 1, TaskState::Running, false);
        let confirmed_old = record_for(&document, "node-2", 0, 1, TaskState::Failed, false);
        let confirmed_new = record_for(&document, "node-2", 0, 2, TaskState::Succeeded, false);
        let mut table = table_with(vec![
            unknown.clone(),
            cancelled,
            running.clone(),
            confirmed_old.clone(),
            confirmed_new,
        ]);
        assert_eq!(table.prune_safe(), 1);
        assert!(table.get(&unknown.task_id).is_some());
        assert!(table.get(&running.task_id).is_some());
        assert!(table.get(&confirmed_old.task_id).is_none());
    }

    #[test]
    fn capacity_prunes_only_lower_confirmed_representatives() {
        let document = document_id();
        let mut tasks = Vec::new();
        for index in 0..(MAX_TASK_RECORDS - 2) {
            tasks.push(record_for(
                &Uuid::new_v4().to_string(),
                &format!("node-{index}"),
                0,
                1,
                TaskState::Succeeded,
                false,
            ));
        }
        let old = record_for(&document, "node-0", 0, 1, TaskState::Succeeded, false);
        let latest = record_for(&document, "node-0", 0, 2, TaskState::Succeeded, false);
        tasks.push(old.clone());
        tasks.push(latest.clone());
        let mut table = table_with(tasks);
        let incoming = record_for(&document, "node-0", 0, 3, TaskState::Queued, false);
        // The new attempt becomes the retained highest representative, so both
        // older confirmed terminal rows are safely pruned.
        assert_eq!(table.insert_with_capacity(incoming.clone()).unwrap(), 2);
        assert_eq!(table.records().len(), MAX_TASK_RECORDS - 1);
        assert!(table.get(&old.task_id).is_none());
        assert!(table.get(&latest.task_id).is_none());
        assert!(table.get(&incoming.task_id).is_some());

        let unknown = record_for(&document, "node-2", 0, 1, TaskState::Cancelled, true);
        let confirmed_latest = record_for(&document, "node-2", 0, 2, TaskState::Succeeded, false);
        let mut table = TaskTable::empty();
        table.tasks.push(unknown.clone());
        table.tasks.push(confirmed_latest.clone());
        table.tasks.push(record_for(
            &Uuid::new_v4().to_string(),
            "node-x",
            0,
            1,
            TaskState::Succeeded,
            false,
        ));
        table.validate().unwrap();
        assert_eq!(table.prune_safe(), 0);
        assert!(table.get(&unknown.task_id).is_some());
    }

    #[test]
    fn capacity_refusal_is_io_error_without_forgetting_unknown_rows() {
        let document = document_id();
        let mut tasks = Vec::new();
        for index in 0..(MAX_TASK_RECORDS - 1) {
            tasks.push(record_for(
                &Uuid::new_v4().to_string(),
                &format!("node-{index}"),
                0,
                1,
                TaskState::Succeeded,
                false,
            ));
        }
        let unknown = record_for(&document, "node-unknown", 0, 1, TaskState::Cancelled, true);
        tasks.push(unknown.clone());
        let mut table = table_with(tasks);
        let incoming = record_for(
            &Uuid::new_v4().to_string(),
            "node-new",
            0,
            1,
            TaskState::Queued,
            false,
        );
        let error = table.insert_with_capacity(incoming).unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        assert!(error.context().is_none());
        assert_eq!(table.records().len(), MAX_TASK_RECORDS);
        assert!(table.get(&unknown.task_id).is_some());
        assert!(table.get(&unknown.task_id).unwrap().durability_warning);
    }

    #[test]
    fn registration_after_stays_queued_warning_and_repairable() {
        let storage = MemoryStorage::new();
        storage.push_fault(WriteFault::After);
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Queued, true);
        let table = table_with(vec![record.clone()]);
        let publication = publish_business(&storage, &table, &[RecordClaim::of(&record)]).unwrap();
        assert_eq!(publication.status(), PublicationStatus::PublishedUnknown);
        assert!(publication.confirmed_facts(&table).is_none());
        let loaded = TaskTable::load(&storage).unwrap();
        let loaded_record = &loaded.records()[0];
        assert_eq!(loaded_record.state, TaskState::Queued);
        assert!(loaded_record.durability_warning);
        assert!(!loaded_record.execution_started);
        assert!(loaded_record.repair_required());
    }

    #[test]
    fn registration_before_creates_nothing() {
        let storage = MemoryStorage::new();
        storage.push_fault(WriteFault::Before);
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Queued, true);
        let table = table_with(vec![record.clone()]);
        let publication = publish_business(&storage, &table, &[RecordClaim::of(&record)]).unwrap();
        assert_eq!(publication.status(), PublicationStatus::NotPublished);
        assert!(publication.confirmed_facts(&table).is_none());
        assert!(storage.bytes().is_none());
        assert_eq!(storage.write_calls(), 1);
    }

    #[test]
    fn consecutive_after_and_restart_never_false_confirm() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Succeeded, true);
        let table = table_with(vec![record.clone()]);
        storage.push_fault(WriteFault::After);
        let first = publish_business(&storage, &table, &[RecordClaim::of(&record)]).unwrap();
        assert_eq!(first.status(), PublicationStatus::PublishedUnknown);

        storage.fail_confirms(1);
        let still = first.confirm_exact(&storage);
        assert_eq!(still.status(), PublicationStatus::PublishedUnknown);

        storage.push_fault(WriteFault::After);
        let second = still.republish(&storage).unwrap();
        assert_eq!(second.status(), PublicationStatus::PublishedUnknown);

        let loaded = TaskTable::load(&storage).unwrap();
        assert!(loaded.records()[0].durability_warning);
        assert_eq!(loaded.records()[0].state, TaskState::Succeeded);
        assert!(second.confirmed_facts(&table).is_none());
    }

    #[test]
    fn exact_confirmation_requires_identical_candidate_bytes() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Succeeded, true);
        let table = table_with(vec![record.clone()]);
        storage.push_fault(WriteFault::After);
        let publication = publish_business(&storage, &table, &[RecordClaim::of(&record)]).unwrap();
        let candidate = publication.candidate().bytes().to_vec();

        storage.overwrite(br#"{"schemaVersion":1,"tasks":[]}"#.to_vec());
        let tampered = publication.confirm_exact(&storage);
        assert_eq!(tampered.status(), PublicationStatus::PublishedUnknown);
        assert_eq!(storage.confirm_calls(), 0);

        storage.overwrite(candidate);
        let confirmed = publication.confirm_exact(&storage);
        assert_eq!(confirmed.status(), PublicationStatus::Confirmed);
        let facts = confirmed.confirmed_facts(&table).unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].task_id(), record.task_id);
        assert_eq!(storage.confirm_calls(), 1);
    }

    #[test]
    fn synced_publication_confirms_fact_and_marker_clears_warning() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Succeeded, true);
        let table = table_with(vec![record.clone()]);
        let publication = publish_business(&storage, &table, &[RecordClaim::of(&record)]).unwrap();
        assert_eq!(publication.status(), PublicationStatus::Confirmed);
        let facts = publication.confirmed_facts(&table).unwrap();
        assert_eq!(facts.len(), 1);

        let marker = table
            .mark_facts_confirmed(&facts, "2026-01-01T00:00:01.000Z")
            .unwrap();
        assert!(!marker.records()[0].durability_warning);
        assert_eq!(marker.records()[0].record_version, 2);
        assert_eq!(marker.records()[0].state, TaskState::Succeeded);
        assert_eq!(marker.records()[0].attempt, 1);

        let marker_publication = publish_marker(&storage, &marker, &facts).unwrap();
        assert_eq!(marker_publication.status(), PublicationStatus::Confirmed);
        let loaded = TaskTable::load(&storage).unwrap();
        assert!(!loaded.records()[0].durability_warning);
        assert_eq!(loaded.records()[0].state, TaskState::Succeeded);
    }

    #[test]
    fn marker_failure_never_rolls_back_a_confirmed_business_fact() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Succeeded, true);
        let table = table_with(vec![record.clone()]);
        let publication = publish_business(&storage, &table, &[RecordClaim::of(&record)]).unwrap();
        let facts = publication.confirmed_facts(&table).unwrap();
        let marker = table
            .mark_facts_confirmed(&facts, "2026-01-01T00:00:01.000Z")
            .unwrap();

        storage.push_fault(WriteFault::Before);
        let before = publish_marker(&storage, &marker, &facts).unwrap();
        assert_eq!(before.status(), PublicationStatus::NotPublished);
        let loaded = TaskTable::load(&storage).unwrap();
        assert!(loaded.records()[0].durability_warning);
        assert_eq!(loaded.records()[0].state, TaskState::Succeeded);
        assert_eq!(publication.status(), PublicationStatus::Confirmed);
        assert!(publication.confirmed_facts(&table).is_some());

        storage.push_fault(WriteFault::After);
        let after = publish_marker(&storage, &marker, &facts).unwrap();
        assert_eq!(after.status(), PublicationStatus::PublishedUnknown);
        let loaded = TaskTable::load(&storage).unwrap();
        assert!(!loaded.records()[0].durability_warning);
        assert_eq!(loaded.records()[0].state, TaskState::Succeeded);
        assert_eq!(loaded.records()[0].attempt, 1);

        storage.fail_confirms(1);
        let still = after.confirm_exact(&storage);
        assert_eq!(still.status(), PublicationStatus::PublishedUnknown);
        let confirmed = after.confirm_exact(&storage);
        assert_eq!(confirmed.status(), PublicationStatus::Confirmed);
    }

    #[test]
    fn other_task_unknown_survives_another_tasks_commit_and_marker() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let unknown = record_for(&document, "node-a", 0, 1, TaskState::Cancelled, true);
        let queued = record_for(&document, "node-b", 0, 1, TaskState::Queued, false);
        let table = table_with(vec![unknown.clone(), queued.clone()]);

        storage.push_fault(WriteFault::After);
        let unknown_publication =
            publish_business(&storage, &table, &[RecordClaim::of(&unknown)]).unwrap();
        assert_eq!(
            unknown_publication.status(),
            PublicationStatus::PublishedUnknown
        );

        let mut running = queued.changed("2026-01-01T00:00:01.000Z").unwrap();
        running.state = TaskState::Running;
        running.execution_started = true;
        let table = table_with(vec![unknown.clone(), running.clone()]);
        let running_publication =
            publish_business(&storage, &table, &[RecordClaim::of(&running)]).unwrap();
        assert_eq!(running_publication.status(), PublicationStatus::Confirmed);
        assert!(
            running_publication
                .confirmed_facts(&table)
                .unwrap()
                .is_empty()
        );

        let loaded = TaskTable::load(&storage).unwrap();
        let loaded_unknown = loaded.get(&unknown.task_id).unwrap();
        assert!(loaded_unknown.durability_warning);
        assert_eq!(loaded_unknown.state, TaskState::Cancelled);
        assert_eq!(
            loaded.get(&running.task_id).unwrap().state,
            TaskState::Running
        );

        // The earlier exact candidate no longer matches the file: another
        // task's confirmed write replaced it without clearing the Unknown row.
        let stale = unknown_publication.confirm_exact(&storage);
        assert_eq!(stale.status(), PublicationStatus::PublishedUnknown);

        // Re-publishing the still-warning fact in the current table confirms
        // only that record; the marker then clears its warning.
        let republished = publish_business(&storage, &table, &[RecordClaim::of(&unknown)]).unwrap();
        assert_eq!(republished.status(), PublicationStatus::Confirmed);
        let facts = republished.confirmed_facts(&table).unwrap();
        assert_eq!(facts.len(), 1);
        let marker = table
            .mark_facts_confirmed(&facts, "2026-01-01T00:00:02.000Z")
            .unwrap();
        assert!(!marker.get(&unknown.task_id).unwrap().durability_warning);
        assert_eq!(
            marker.get(&running.task_id).unwrap().state,
            TaskState::Running
        );
        let marker_publication = publish_marker(&storage, &marker, &facts).unwrap();
        assert_eq!(marker_publication.status(), PublicationStatus::Confirmed);
        let loaded = TaskTable::load(&storage).unwrap();
        assert!(!loaded.get(&unknown.task_id).unwrap().durability_warning);
        assert!(loaded.get(&running.task_id).is_some());
    }

    #[test]
    fn confirmation_receipt_rejects_stale_record_versions_and_states() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Succeeded, true);
        let table = table_with(vec![record.clone()]);
        let publication = publish_business(&storage, &table, &[RecordClaim::of(&record)]).unwrap();
        assert!(publication.confirmed_facts(&table).is_some());

        let mut changed = table.clone();
        let mut bumped = changed.get(&record.task_id).unwrap().clone();
        bumped.record_version = 2;
        changed.replace_record(bumped).unwrap();
        assert!(publication.confirmed_facts(&changed).is_none());
    }

    #[test]
    fn record_replacement_freezes_identity_and_terminal_state() {
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Queued, false);
        let mut table = table_with(vec![record.clone()]);

        let mut changed = record.changed("2026-01-01T00:00:01.000Z").unwrap();
        changed.state = TaskState::Running;
        changed.execution_started = true;
        table.replace_record(changed.clone()).unwrap();
        assert_eq!(
            table.get(&record.task_id).unwrap().state,
            TaskState::Running
        );

        let mut attempt_changed = changed.changed("2026-01-01T00:00:02.000Z").unwrap();
        attempt_changed.attempt = 2;
        assert!(table.replace_record(attempt_changed).is_err());

        let mut key_changed = changed.changed("2026-01-01T00:00:02.000Z").unwrap();
        key_changed.node_id = "node-other".to_string();
        assert!(table.replace_record(key_changed).is_err());

        let mut version_skipped = changed.changed("2026-01-01T00:00:02.000Z").unwrap();
        version_skipped.record_version = 9;
        assert!(table.replace_record(version_skipped).is_err());

        let mut stale_time = changed.changed("2026-01-01T00:00:02.000Z").unwrap();
        stale_time.updated_at = "2025-12-31T23:59:59.999Z".to_string();
        assert!(table.replace_record(stale_time).is_err());

        let terminal = record_for(&document, "node-1", 0, 1, TaskState::Cancelled, false);
        let mut table = table_with(vec![terminal.clone()]);
        let mut resurrected = terminal.changed("2026-01-01T00:00:01.000Z").unwrap();
        resurrected.state = TaskState::Queued;
        resurrected.execution_started = false;
        assert!(table.replace_record(resurrected).is_err());
    }

    #[test]
    fn republish_before_keeps_unknown_and_synced_rewrite_confirms() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Succeeded, true);
        let table = table_with(vec![record.clone()]);
        storage.push_fault(WriteFault::After);
        let publication = publish_business(&storage, &table, &[RecordClaim::of(&record)]).unwrap();
        let candidate = publication.candidate().bytes().to_vec();

        storage.push_fault(WriteFault::Before);
        let after_before = publication.republish(&storage).unwrap();
        assert_eq!(after_before.status(), PublicationStatus::PublishedUnknown);
        assert_eq!(storage.bytes().unwrap(), candidate);

        let confirmed = publication.republish(&storage).unwrap();
        assert_eq!(confirmed.status(), PublicationStatus::Confirmed);
        assert!(confirmed.confirmed_facts(&table).is_some());
    }

    #[test]
    fn stale_unknown_republish_cannot_overwrite_a_later_task() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let a = record_for(&document, "node-a", 0, 1, TaskState::Succeeded, true);
        let mut current = table_with(vec![a.clone()]);
        storage.push_fault(WriteFault::After);
        let old = publish_business(&storage, &current, &[RecordClaim::of(&a)]).unwrap();
        assert_eq!(old.status(), PublicationStatus::PublishedUnknown);

        let b = record_for(&document, "node-b", 0, 1, TaskState::Succeeded, true);
        current.insert_with_capacity(b.clone()).unwrap();
        let later = publish_business(&storage, &current, &[RecordClaim::of(&b)]).unwrap();
        assert_eq!(later.status(), PublicationStatus::Confirmed);
        assert!(TaskTable::load(&storage).unwrap().get(&b.task_id).is_some());

        let error = old.republish(&storage).unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        let disk = TaskTable::load(&storage).unwrap();
        assert!(disk.get(&a.task_id).is_some());
        assert!(
            disk.get(&b.task_id).is_some(),
            "the stale A candidate must not erase the later durable B row"
        );
    }

    #[test]
    fn a_marker_cannot_clear_an_unconfirmed_other_tasks_warning() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let a = record_for(&document, "node-a", 0, 1, TaskState::Succeeded, true);
        let mut current = table_with(vec![a.clone()]);
        let publication_a = publish_business(&storage, &current, &[RecordClaim::of(&a)]).unwrap();
        let facts_a = publication_a.confirmed_facts(&current).unwrap();

        let b = record_for(&document, "node-b", 0, 1, TaskState::Succeeded, true);
        current.insert_with_capacity(b.clone()).unwrap();
        storage.push_fault(WriteFault::After);
        let unknown_b = publish_business(&storage, &current, &[RecordClaim::of(&b)]).unwrap();
        assert_eq!(unknown_b.status(), PublicationStatus::PublishedUnknown);

        let mut marker = current
            .mark_facts_confirmed(&facts_a, "2026-01-01T00:00:01.000Z")
            .unwrap();
        let mut unproven_b = marker
            .get(&b.task_id)
            .unwrap()
            .changed("2026-01-01T00:00:01.000Z")
            .unwrap();
        unproven_b.durability_warning = false;
        marker.replace_record(unproven_b).unwrap();

        let error = publish_marker(&storage, &marker, &facts_a).unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        let disk = TaskTable::load(&storage).unwrap();
        assert!(
            disk.get(&b.task_id).unwrap().durability_warning,
            "A's proof must not authorize an unconfirmed false flag for B"
        );
        assert_eq!(disk.get(&b.task_id).unwrap().record_version, 1);
    }

    #[test]
    fn confirmation_requires_the_complete_business_payload() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let a = record_for(&document, "node-a", 0, 1, TaskState::Succeeded, true);
        let current = table_with(vec![a.clone()]);
        let publication = publish_business(&storage, &current, &[RecordClaim::of(&a)]).unwrap();
        assert!(publication.confirmed_facts(&current).is_some());

        let mut altered = a;
        altered.input_revision = format!("{INPUT_REVISION_PREFIX}{}", "b".repeat(64));
        let other_valid_table = table_with(vec![altered]);
        assert!(
            publication.confirmed_facts(&other_valid_table).is_none(),
            "identical stamps with a different legal input payload must not confirm"
        );
    }

    #[test]
    fn latest_full_candidate_can_confirm_a_without_dropping_b() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let a = record_for(&document, "node-a", 0, 1, TaskState::Succeeded, true);
        let mut current = table_with(vec![a.clone()]);
        storage.push_fault(WriteFault::After);
        let old = publish_business(&storage, &current, &[RecordClaim::of(&a)]).unwrap();
        assert_eq!(old.status(), PublicationStatus::PublishedUnknown);

        let b = record_for(&document, "node-b", 0, 1, TaskState::Succeeded, true);
        current.insert_with_capacity(b.clone()).unwrap();
        publish_business(&storage, &current, &[RecordClaim::of(&b)]).unwrap();
        let up_to_date = publish_business(&storage, &current, &[RecordClaim::of(&a)]).unwrap();
        assert_eq!(up_to_date.status(), PublicationStatus::Confirmed);

        let disk = TaskTable::load(&storage).unwrap();
        assert!(disk.get(&a.task_id).is_some());
        assert!(disk.get(&b.task_id).is_some());
        assert!(disk.get(&b.task_id).unwrap().durability_warning);
    }

    #[test]
    fn business_publish_cannot_clear_an_unclaimed_unconfirmed_warning() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let a = record_for(&document, "node-a", 0, 1, TaskState::Succeeded, true);
        let mut current = table_with(vec![a.clone()]);
        publish_business(&storage, &current, &[RecordClaim::of(&a)]).unwrap();

        let b = record_for(&document, "node-b", 0, 1, TaskState::Succeeded, true);
        current.insert_with_capacity(b.clone()).unwrap();
        storage.push_fault(WriteFault::After);
        let unknown_b = publish_business(&storage, &current, &[RecordClaim::of(&b)]).unwrap();
        assert_eq!(unknown_b.status(), PublicationStatus::PublishedUnknown);

        let mut unproven_b = b.changed("2026-01-01T00:00:01.000Z").unwrap();
        unproven_b.durability_warning = false;
        current.replace_record(unproven_b).unwrap();
        let before = storage.bytes().unwrap();
        let error = publish_business(&storage, &current, &[RecordClaim::of(&a)]).unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        assert_eq!(storage.bytes().unwrap(), before);
        assert!(
            TaskTable::load(&storage)
                .unwrap()
                .get(&b.task_id)
                .unwrap()
                .durability_warning
        );
    }

    #[test]
    fn business_publish_cannot_drop_a_later_unknown_record() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let a = record_for(&document, "node-a", 0, 1, TaskState::Succeeded, true);
        let stale = table_with(vec![a.clone()]);
        storage.push_fault(WriteFault::After);
        publish_business(&storage, &stale, &[RecordClaim::of(&a)]).unwrap();

        let mut current = stale.clone();
        let b = record_for(&document, "node-b", 0, 1, TaskState::Succeeded, true);
        current.insert_with_capacity(b.clone()).unwrap();
        storage.push_fault(WriteFault::After);
        publish_business(&storage, &current, &[RecordClaim::of(&b)]).unwrap();

        let before = storage.bytes().unwrap();
        let error = publish_business(&storage, &stale, &[RecordClaim::of(&a)]).unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        assert_eq!(storage.bytes().unwrap(), before);
        assert!(TaskTable::load(&storage).unwrap().get(&b.task_id).is_some());
    }

    #[test]
    fn publication_rejects_unconfirmed_false_terminal_and_running_warnings() {
        let storage = MemoryStorage::new();
        let document = document_id();
        let terminal = record_for(&document, "node-0", 0, 1, TaskState::Succeeded, false);
        let table = table_with(vec![terminal.clone()]);
        let error = publish_business(&storage, &table, &[RecordClaim::of(&terminal)]).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert_eq!(storage.write_calls(), 0);

        let queued = record_for(&document, "node-1", 0, 1, TaskState::Queued, false);
        let table = table_with(vec![queued.clone()]);
        let error = publish_business(&storage, &table, &[RecordClaim::of(&queued)]).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert_eq!(storage.write_calls(), 0);

        let mut running = record_for(&document, "node-2", 0, 1, TaskState::Running, false);
        running.durability_warning = true;
        let invalid = TaskTable {
            schema_version: TASK_TABLE_SCHEMA_VERSION,
            tasks: vec![running.clone()],
        };
        assert_eq!(invalid.encode().unwrap_err().code(), ErrorCode::InvalidFile);
        let error = publish_business(&storage, &invalid, &[RecordClaim::of(&running)]).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert_eq!(storage.write_calls(), 0);
    }

    #[test]
    fn idempotency_identity_compares_input_and_actual_model_identity() {
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Queued, false);
        let mut same = record.clone();
        same.task_id = Uuid::new_v4().to_string();
        assert!(record.same_effective_identity(&same));

        let mut changed = same.clone();
        changed.input_revision = format!("{INPUT_REVISION_PREFIX}{}", "b".repeat(64));
        assert!(!record.same_effective_identity(&changed));

        let mut changed = same.clone();
        changed.model_key = "fixture-provider:other-model".to_string();
        assert!(!record.same_effective_identity(&changed));

        let mut changed = same;
        changed.execution_mode = RunMode::Real;
        assert!(!record.same_effective_identity(&changed));
    }

    #[test]
    fn deadline_is_exactly_180000ms_and_rejects_impossible_dates() {
        assert_eq!(
            deadline_for("2026-01-01T00:00:00.000Z").unwrap(),
            "2026-01-01T00:03:00.000Z"
        );
        assert_eq!(
            deadline_for("2026-12-31T23:59:00.000Z").unwrap(),
            "2027-01-01T00:02:00.000Z"
        );
        assert_eq!(
            deadline_for("2028-02-29T12:00:00.000Z").unwrap(),
            "2028-02-29T12:03:00.000Z"
        );
        assert!(deadline_for("2027-02-29T12:00:00.000Z").is_err());
        assert!(deadline_for("2026-01-01 00:00:00.000").is_err());
    }

    #[test]
    fn confirmation_backoff_starts_immediate_then_doubles_to_cap() {
        let mut backoff = ConfirmationBackoff::new(0);
        assert!(backoff.due(0));
        assert_eq!(backoff.interval_ms(), ConfirmationBackoff::INITIAL_MS);

        backoff.record_failure(0);
        assert!(!backoff.due(999));
        assert!(backoff.due(1_000));
        assert_eq!(backoff.interval_ms(), 2_000);

        backoff.record_failure(1_000);
        assert!(!backoff.due(2_999));
        assert!(backoff.due(3_000));
        assert_eq!(backoff.interval_ms(), 4_000);

        backoff.record_failure(3_000);
        assert!(backoff.due(7_000));
        assert_eq!(backoff.interval_ms(), 8_000);

        backoff.record_failure(7_000);
        assert!(backoff.due(15_000));
        assert_eq!(backoff.interval_ms(), 16_000);

        backoff.record_failure(15_000);
        assert!(backoff.due(31_000));
        assert_eq!(backoff.interval_ms(), ConfirmationBackoff::MAX_MS);

        backoff.record_failure(31_000);
        assert!(backoff.due(61_000));
        assert_eq!(backoff.interval_ms(), ConfirmationBackoff::MAX_MS);

        backoff.reset(61_000);
        assert!(backoff.due(61_000));
        assert_eq!(backoff.interval_ms(), ConfirmationBackoff::INITIAL_MS);
    }

    #[test]
    fn durable_managed_file_round_trip_uses_the_tasks_directory() {
        let layout = test_layout("round-trip");
        let storage = FileStorage::open(&layout).unwrap();
        let document = document_id();
        let record = record_for(&document, "node-0", 0, 1, TaskState::Queued, true);
        let table = table_with(vec![record.clone()]);
        let publication = publish_business(&storage, &table, &[RecordClaim::of(&record)]).unwrap();
        assert_eq!(publication.status(), PublicationStatus::Confirmed);
        let path = layout.root().join("tasks").join(TASK_TABLE_FILE_NAME);
        assert!(path.is_file());
        let loaded = TaskTable::load(&storage).unwrap();
        assert_eq!(loaded.records().len(), 1);
        assert_eq!(loaded.records()[0].task_id, record.task_id);
        let _ = std::fs::remove_dir_all(layout.root());
    }
}
