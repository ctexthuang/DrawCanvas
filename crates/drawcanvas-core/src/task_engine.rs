//! M3-T2: explicit task engine state, mock backend and execution slots.
//!
//! Contract source: `docs/migration/task-engine-contract.md` §1–§8 and
//! `docs/migration/core-contracts.md` §14.4.1.
//!
//! Core never creates a thread, sleeps or adds an async runtime. The public
//! `advance_tasks` entry is driven by the app worker; mock backends are only
//! injected by the composition root/tests. Failure scenarios stay crate-private;
//! the public constructor exposes the success-only backend.

#![allow(dead_code)]

use crate::error::{DesktopError, DesktopResult, ErrorCode, ErrorDetail};
use crate::task_prepare::PreparedImageTask;
#[cfg(test)]
use crate::task_resources::MAX_RESIDENT_REQUESTS;
use crate::task_resources::{ReservationId, ResourceLedger};
use crate::task_store::ConfirmationBackoff;
use crate::task_store::{ConfirmedFact, TaskRecord, TaskTable, WarningFact};
#[cfg(test)]
use crate::task_transport::{ImageTaskTransport, TransportCompletion, TransportRetired};
#[cfg(test)]
use std::collections::VecDeque;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::sync::Arc;
use std::time::Duration;

/// Per-task mock behaviour. Only the success scenario is publicly constructible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MockScenario {
    Success,
    AuthenticationFailure,
    RemoteParameterRejection,
    Timeout,
    NetworkFailure,
    DnsFailure,
    CancelWindow,
}

#[derive(Debug, Clone)]
pub struct MockTaskBackend {
    pub(crate) delay_ms: u64,
    pub(crate) scenario: MockScenario,
}

impl MockTaskBackend {
    /// The only public constructor: a successful mock result after `delay`.
    pub fn success_after(delay: Duration) -> Self {
        Self {
            delay_ms: duration_millis(delay),
            scenario: MockScenario::Success,
        }
    }

    pub(crate) fn auth_failure_after(delay: Duration) -> Self {
        Self {
            delay_ms: duration_millis(delay),
            scenario: MockScenario::AuthenticationFailure,
        }
    }

    pub(crate) fn remote_parameter_rejection_after(delay: Duration) -> Self {
        Self {
            delay_ms: duration_millis(delay),
            scenario: MockScenario::RemoteParameterRejection,
        }
    }

    pub(crate) fn timeout_after(delay: Duration) -> Self {
        Self {
            delay_ms: duration_millis(delay),
            scenario: MockScenario::Timeout,
        }
    }

    pub(crate) fn network_failure_after(delay: Duration) -> Self {
        Self {
            delay_ms: duration_millis(delay),
            scenario: MockScenario::NetworkFailure,
        }
    }

    pub(crate) fn dns_failure_after(delay: Duration) -> Self {
        Self {
            delay_ms: duration_millis(delay),
            scenario: MockScenario::DnsFailure,
        }
    }

    pub(crate) fn cancel_window_after(delay: Duration) -> Self {
        Self {
            delay_ms: duration_millis(delay),
            scenario: MockScenario::CancelWindow,
        }
    }

    pub(crate) fn due(&self, elapsed_ms: u64) -> bool {
        elapsed_ms >= self.delay_ms
    }

    pub(crate) fn outcome(&self) -> MockOutcome {
        match self.scenario {
            MockScenario::Success | MockScenario::CancelWindow => MockOutcome::Success,
            MockScenario::AuthenticationFailure => {
                MockOutcome::Failure(provider_error(ErrorCode::ProviderAuthentication))
            }
            MockScenario::RemoteParameterRejection => {
                MockOutcome::Failure(provider_error(ErrorCode::ProviderRemote))
            }
            MockScenario::NetworkFailure => {
                MockOutcome::Failure(provider_error(ErrorCode::ProviderNetwork))
            }
            MockScenario::DnsFailure => {
                MockOutcome::Failure(provider_error(ErrorCode::ProviderDns))
            }
            MockScenario::Timeout => MockOutcome::WaitForDeadline,
        }
    }
}

pub(crate) enum MockOutcome {
    Success,
    Failure(DesktopError),
    WaitForDeadline,
}

fn duration_millis(delay: Duration) -> u64 {
    u64::try_from(delay.as_millis()).unwrap_or(u64::MAX)
}

fn provider_error(code: ErrorCode) -> DesktopError {
    DesktopError::new(code, None, "mock 任务失败")
}

/// One resident request and its immutable execution identity. The prepared
/// request holds the only reference media bytes; resource accounting is tied to
/// `reservation` and released only after a confirmed terminal/cancel fence.
pub(crate) struct ExecutionSlot {
    pub(crate) reservation: ReservationId,
    pub(crate) prepared: PreparedImageTask,
    /// Private node-incarnation token captured before preparation. Deleting and
    /// recreating the same public node id changes this token.
    pub(crate) node_token: u64,
    /// Monotonic admission instant and fixed 180000ms execution deadline.
    pub(crate) admitted_ms: u64,
    pub(crate) deadline_ms: u64,
    pub(crate) started_ms: Option<u64>,
    pub(crate) pending: Option<PendingResult>,
    /// The pending success bytes were already published under their final name;
    /// a retry after a terminal-table Before must not publish them again.
    pub(crate) pending_media_published: bool,
}

pub(crate) enum PendingResult {
    Success { file_name: String, bytes: Vec<u8> },
    Failure(DesktopError),
}

/// A warning row whose business fact is known but whose marker maintenance is
/// not confirmed yet. A warning fact must be upgraded through the exact latest
/// table plus `confirm_durable`; only then can it authorize marker maintenance.
#[derive(Debug, Clone)]
pub(crate) enum PendingFact {
    Warning(WarningFact),
    Confirmed(ConfirmedFact),
}

impl PendingFact {
    pub(crate) fn record(&self) -> &TaskRecord {
        match self {
            Self::Warning(fact) => fact.record(),
            Self::Confirmed(fact) => fact.record(),
        }
    }

    pub(crate) fn task_id(&self) -> &str {
        match self {
            Self::Warning(fact) => fact.task_id(),
            Self::Confirmed(fact) => fact.task_id(),
        }
    }

    pub(crate) fn is_confirmed(&self) -> bool {
        matches!(self, Self::Confirmed(_))
    }

    pub(crate) fn matches_marker(&self, record: &TaskRecord) -> bool {
        match self {
            Self::Warning(fact) => fact.matches_marker(record),
            Self::Confirmed(fact) => fact.matches_marker(record),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PendingConfirmation {
    pub(crate) fact: PendingFact,
}

/// Engine state behind the public task methods. The caller holds its mutex as
/// the contract's `T` boundary; document locks are only taken while it is held.
pub(crate) struct TaskEngine {
    pub(crate) loaded: bool,
    pub(crate) table: TaskTable,
    pub(crate) resources: ResourceLedger,
    pub(crate) executions: BTreeMap<String, ExecutionSlot>,
    /// Exact warning facts awaiting business/durability confirmation or marker
    /// maintenance. This is not inferred from the warning flag alone.
    pub(crate) pending_confirmations: BTreeMap<String, PendingConfirmation>,
    /// External repair view when the on-disk row already carries
    /// `executionStarted=true` but the fact is not confirmed. The exact
    /// published row stays in `table`; reads use this conservative view.
    pub(crate) repair_overrides: BTreeMap<String, TaskRecord>,
    pub(crate) confirmation_backoff: BTreeMap<String, ConfirmationBackoff>,
    pub(crate) mock: Option<MockTaskBackend>,
    /// A restart migration that returned Before/After remains visible in
    /// memory; a later operation may retry the same full-table candidate.
    pub(crate) recovery_pending: bool,
    pub(crate) recovery_ids: BTreeSet<String>,
    #[cfg(test)]
    pub(crate) transport: Option<Arc<dyn ImageTaskTransport>>,
    #[cfg(test)]
    pub(crate) transports: BTreeMap<String, TransportRuntime>,
    /// Reservations whose worker may still hold request/response buffers.
    #[cfg(test)]
    pub(crate) retiring: BTreeMap<String, ReservationId>,
    /// A bounded parking lot for `TransportRetired` receipts that arrive
    /// before the core has registered the matching `retiring` reservation.
    /// A receipt is only ever consumed by an exact task-id plus reservation
    /// match, so ownership is never released early. The cap is the maximum
    /// number of resident requests, which bounds how many legitimate receipts
    /// can exist at once.
    #[cfg(test)]
    pub(crate) retired_receipts: VecDeque<TransportRetired>,
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TransportRuntime {
    pub(crate) started: bool,
    pub(crate) completion: Option<TransportCompletion>,
    pub(crate) expired: bool,
}

impl TaskEngine {
    pub(crate) fn new(mock: Option<MockTaskBackend>) -> Self {
        Self {
            loaded: false,
            table: TaskTable::empty(),
            resources: ResourceLedger::new(),
            executions: BTreeMap::new(),
            pending_confirmations: BTreeMap::new(),
            repair_overrides: BTreeMap::new(),
            confirmation_backoff: BTreeMap::new(),
            mock,
            recovery_pending: false,
            recovery_ids: BTreeSet::new(),
            #[cfg(test)]
            transport: None,
            #[cfg(test)]
            transports: BTreeMap::new(),
            #[cfg(test)]
            retiring: BTreeMap::new(),
            #[cfg(test)]
            retired_receipts: VecDeque::new(),
        }
    }

    pub(crate) fn mock(&self) -> Option<&MockTaskBackend> {
        self.mock.as_ref()
    }

    pub(crate) fn take_execution(&mut self, task_id: &str) -> Option<ExecutionSlot> {
        self.executions.remove(task_id)
    }

    pub(crate) fn release_task(&mut self, task_id: &str) -> DesktopResult<()> {
        if let Some(slot) = self.executions.remove(task_id) {
            self.retire_reservation(task_id, slot.reservation)?;
        }
        Ok(())
    }

    /// Release or (when a test transport started) move a reservation into
    /// bounded cancellation cleanup. The caller must have removed the slot.
    /// If a `TransportRetired` receipt already arrived for this exact
    /// reservation, it is consumed here instead of entering `Canceling`.
    #[cfg(test)]
    pub(crate) fn retire_reservation(
        &mut self,
        task_id: &str,
        reservation: ReservationId,
    ) -> DesktopResult<()> {
        if let Some(state) = self.transports.remove(task_id)
            && state.started
        {
            if let Some(transport) = &self.transport {
                transport.cancel(task_id);
            }
            self.retiring.insert(task_id.to_string(), reservation);
            if self.consume_matching_receipt(task_id, reservation)? {
                return Ok(());
            }
            self.resources.begin_canceling(reservation)?;
            return Ok(());
        }
        self.resources.release(reservation);
        Ok(())
    }

    /// Drain at most four retired jobs. A receipt that cannot be matched yet
    /// is kept in the bounded parking lot until its reservation retires; it is
    /// never silently discarded. A mismatched receipt leaves the original
    /// `retiring` attribution untouched.
    #[cfg(test)]
    pub(crate) fn drain_transport_retired(&mut self) -> DesktopResult<()> {
        self.replay_parked_receipts()?;
        let Some(transport) = self.transport.clone() else {
            return Ok(());
        };
        for _ in 0..4 {
            let Some(retired) = transport.take_retired() else {
                break;
            };
            let task_id = retired.task_id().to_string();
            if let Some(expected) = self.retiring.get(&task_id).copied() {
                if expected != retired.reservation() {
                    return Err(Self::retired_mismatch());
                }
                self.retiring.remove(&task_id);
                self.resources.release(expected);
                continue;
            }
            if self.retired_receipts.len() >= MAX_RESIDENT_REQUESTS {
                return Err(DesktopError::new(
                    ErrorCode::IoError,
                    None,
                    "transport retired 回执超出上限",
                ));
            }
            self.retired_receipts.push_back(retired);
        }
        Ok(())
    }

    /// Consume one parked receipt only when the exact task-id plus reservation
    /// is registered as retiring. A mismatch keeps the reservation charged.
    #[cfg(test)]
    fn consume_matching_receipt(
        &mut self,
        task_id: &str,
        reservation: ReservationId,
    ) -> DesktopResult<bool> {
        let Some(position) = self
            .retired_receipts
            .iter()
            .position(|retired| retired.task_id() == task_id)
        else {
            return Ok(false);
        };
        let retired = self
            .retired_receipts
            .remove(position)
            .expect("position was just checked");
        if retired.reservation() != reservation {
            return Err(Self::retired_mismatch());
        }
        self.retiring.remove(task_id);
        self.resources.release(reservation);
        Ok(true)
    }

    #[cfg(test)]
    fn replay_parked_receipts(&mut self) -> DesktopResult<()> {
        let mut index = 0;
        while index < self.retired_receipts.len() {
            let task_id = self.retired_receipts[index].task_id().to_string();
            let reservation = self.retired_receipts[index].reservation();
            let Some(expected) = self.retiring.get(&task_id).copied() else {
                index += 1;
                continue;
            };
            if expected != reservation {
                return Err(Self::retired_mismatch());
            }
            self.retired_receipts.remove(index);
            self.retiring.remove(&task_id);
            self.resources.release(expected);
        }
        Ok(())
    }

    #[cfg(test)]
    fn retired_mismatch() -> DesktopError {
        DesktopError::new(ErrorCode::IoError, None, "transport retired 预算凭证不匹配")
    }

    #[cfg(not(test))]
    pub(crate) fn retire_reservation(
        &mut self,
        _task_id: &str,
        reservation: ReservationId,
    ) -> DesktopResult<()> {
        self.resources.release(reservation);
        Ok(())
    }
}

/// Internal media detail stamped on a failed task. The budget reservation is
/// not inferred from this value; it is recorded only for the terminal row.
pub(crate) fn storage_write_failed() -> DesktopError {
    DesktopError::new(
        ErrorCode::IoError,
        Some(ErrorDetail::StorageWriteFailed),
        "任务媒体写入失败",
    )
}
