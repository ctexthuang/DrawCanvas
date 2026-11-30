//! M3-T1: bounded per-engine request resources for image tasks.
//!
//! Contract source: `docs/migration/task-engine-contract.md` §2 and review
//! §9.34. One `CoreApp` engine keeps at most 16 resident requests, at most 4
//! running requests (a produced-but-uncommitted result still counts as
//! running), and 256 MiB of media working buffers. Before reading media a
//! request reserves one slot plus 70 MiB (45 MiB effective + 25 MiB
//! read/`Arc` staging); after preparation only the actual held bytes remain.
//! The ledger is private, unwired and not synchronized: callers use it under
//! the engine task-table boundary, and only a successful release or a
//! confirmed cancellation barrier frees a request.

#![allow(dead_code)]

use crate::error::{DesktopError, DesktopResult, ErrorCode};
use std::collections::BTreeMap;

pub(crate) const MAX_RUNNING_TASKS: usize = 4;
pub(crate) const MAX_RESIDENT_REQUESTS: usize = 16;
pub(crate) const MEDIA_WORKING_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
/// 45 MiB effective media plus 25 MiB read/`Arc` conversion staging.
pub(crate) const PREPARATION_RESERVATION_BYTES: u64 = 70 * 1024 * 1024;
pub(crate) const MAX_REQUEST_EFFECTIVE_BYTES: u64 = 45 * 1024 * 1024;
/// Bounded response/read staging reserved before a transport request starts.
/// The prepared reference bytes are already counted separately in the slot.
pub(crate) const TRANSPORT_RECEIVE_BYTES: u64 = 25 * 1024 * 1024;

/// Fixed, redacted admission rejection. No revision or `task_input_changed`
/// context is attached because no task has been created.
pub(crate) fn queue_capacity_error() -> DesktopError {
    DesktopError::new(
        ErrorCode::StorageConflict,
        None,
        "任务队列容量已满，请稍后重试",
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequestPhase {
    /// Holding the 70 MiB reservation while the request validates/reads media.
    Preparing,
    /// Prepared; holding only the actual effective media bytes.
    Queued,
    /// Occupying one of the four running slots.
    Running,
    /// A result was produced but not yet committed; still occupies a running
    /// slot and its result bytes stay in the budget.
    PendingResult,
    /// `queued` repairRequired; the resident request slot is kept until a
    /// confirmed repair or cancellation.
    AwaitingRepair,
    /// Cancellation/expiry was published but the worker may still hold the
    /// request or response buffers. The slot, bytes and running slot remain
    /// charged until `TransportRetired` confirms ownership was dropped.
    Canceling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ReservationId(u64);

impl ReservationId {
    pub(crate) fn get(self) -> u64 {
        self.0
    }

    /// Test-only constructor used to feed a deliberately mismatched transport
    /// receipt; production code can only obtain ids from the ledger.
    #[cfg(test)]
    pub(crate) fn from_raw(value: u64) -> Self {
        Self(value)
    }
}

/// Opaque, ledger-produced ownership of one bounded transport receive budget.
/// Fields stay private; only `ResourceLedger` can create it, and it is moved
/// into the `TransportJob` or returned on a failed start.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct ReceiveLease {
    reservation: ReservationId,
    bytes: u64,
}

#[cfg(test)]
impl ReceiveLease {
    pub(crate) fn reservation(&self) -> ReservationId {
        self.reservation
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }
}

#[derive(Debug)]
struct Slot {
    phase: RequestPhase,
    bytes: u64,
}

/// One engine's request/media accounting. The caller decides when a
/// cancellation has published its barrier; until then the slot is retained.
#[derive(Debug)]
pub(crate) struct ResourceLedger {
    next_id: u64,
    slots: BTreeMap<ReservationId, Slot>,
    running: usize,
    bytes: u64,
}

impl Default for ResourceLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceLedger {
    pub(crate) fn new() -> Self {
        Self {
            next_id: 1,
            slots: BTreeMap::new(),
            running: 0,
            bytes: 0,
        }
    }

    /// Reserve one resident request slot and the 70 MiB pre-read allowance.
    /// Both limits are checked before the caller reads any media.
    pub(crate) fn begin_preparation(&mut self) -> DesktopResult<ReservationId> {
        if self.slots.len() >= MAX_RESIDENT_REQUESTS {
            return Err(queue_capacity_error());
        }
        let next_bytes = self
            .bytes
            .checked_add(PREPARATION_RESERVATION_BYTES)
            .ok_or_else(queue_capacity_error)?;
        if next_bytes > MEDIA_WORKING_BUDGET_BYTES {
            return Err(queue_capacity_error());
        }
        let id = ReservationId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| internal_error("任务请求槽编号已耗尽"))?;
        self.slots.insert(
            id,
            Slot {
                phase: RequestPhase::Preparing,
                bytes: PREPARATION_RESERVATION_BYTES,
            },
        );
        self.bytes = next_bytes;
        Ok(id)
    }

    /// Replace the 70 MiB reservation with the bytes actually held by the
    /// prepared request. The caller passes unique buffer bytes only; clones of
    /// the same immutable `Arc` must not be counted twice.
    pub(crate) fn finish_preparation(
        &mut self,
        id: ReservationId,
        effective_bytes: u64,
    ) -> DesktopResult<()> {
        if effective_bytes > MAX_REQUEST_EFFECTIVE_BYTES {
            return Err(internal_error("请求媒体有效量超过 45 MB 上限"));
        }
        let slot = slot_mut(&mut self.slots, id)?;
        if slot.phase != RequestPhase::Preparing {
            return Err(internal_error("请求槽不在准备阶段"));
        }
        let next_bytes = self
            .bytes
            .checked_sub(PREPARATION_RESERVATION_BYTES)
            .and_then(|bytes| bytes.checked_add(effective_bytes))
            .ok_or_else(|| internal_error("任务资源记账失败"))?;
        if next_bytes > MEDIA_WORKING_BUDGET_BYTES {
            return Err(queue_capacity_error());
        }
        slot.bytes = effective_bytes;
        slot.phase = RequestPhase::Queued;
        self.bytes = next_bytes;
        Ok(())
    }

    /// queued repairRequired keeps its request slot and bytes, but is not
    /// running and cannot be scheduled until repaired or cancelled.
    pub(crate) fn await_repair(&mut self, id: ReservationId) -> DesktopResult<()> {
        let slot = slot_mut(&mut self.slots, id)?;
        if slot.phase != RequestPhase::Queued {
            return Err(internal_error("只有排队请求可以进入待修复"));
        }
        slot.phase = RequestPhase::AwaitingRepair;
        Ok(())
    }

    pub(crate) fn resume_from_repair(&mut self, id: ReservationId) -> DesktopResult<()> {
        let slot = slot_mut(&mut self.slots, id)?;
        if slot.phase != RequestPhase::AwaitingRepair {
            return Err(internal_error("请求不在待修复状态"));
        }
        slot.phase = RequestPhase::Queued;
        Ok(())
    }

    /// Grant one of the four running slots. `false` means all slots are busy
    /// (the caller leaves the task queued); a wrong phase is an internal error.
    pub(crate) fn try_begin_running(&mut self, id: ReservationId) -> DesktopResult<bool> {
        let slot = slot_mut(&mut self.slots, id)?;
        if slot.phase != RequestPhase::Queued {
            return Err(internal_error("只有排队请求可以获得执行槽"));
        }
        if self.running >= MAX_RUNNING_TASKS {
            return Ok(false);
        }
        slot.phase = RequestPhase::Running;
        self.running += 1;
        Ok(true)
    }

    /// Return a running request to queued after a task-table write failed
    /// before the running transition was published. No bytes are dropped.
    pub(crate) fn abort_running(&mut self, id: ReservationId) -> DesktopResult<()> {
        let slot = slot_mut(&mut self.slots, id)?;
        if slot.phase != RequestPhase::Running {
            return Err(internal_error("请求不在运行阶段"));
        }
        slot.phase = RequestPhase::Queued;
        self.running = self.running.saturating_sub(1);
        Ok(())
    }

    /// Reserve the bounded response/read staging before the transport starts.
    /// The caller must not allocate the receive buffer or open a socket first.
    #[cfg(test)]
    pub(crate) fn reserve_receive(
        &mut self,
        id: ReservationId,
        bytes: u64,
    ) -> DesktopResult<ReceiveLease> {
        let slot = slot_mut(&mut self.slots, id)?;
        if slot.phase != RequestPhase::Running {
            return Err(internal_error("只有运行中请求可以预留接收预算"));
        }
        if bytes > TRANSPORT_RECEIVE_BYTES {
            return Err(internal_error("接收预算超过 25 MB 上限"));
        }
        let next_bytes = self
            .bytes
            .checked_add(bytes)
            .ok_or_else(queue_capacity_error)?;
        if next_bytes > MEDIA_WORKING_BUDGET_BYTES {
            return Err(queue_capacity_error());
        }
        slot.bytes = slot
            .bytes
            .checked_add(bytes)
            .ok_or_else(queue_capacity_error)?;
        self.bytes = next_bytes;
        Ok(ReceiveLease {
            reservation: id,
            bytes,
        })
    }

    /// Transfer a reserved receive lease to the bytes actually retained by the
    /// pending result. `retained_bytes` is the buffer's retained capacity, not
    /// merely its length: a `Vec` must not keep a larger allocation than the
    /// ledger charges. The unused lease difference is returned to the budget
    /// before the pending result becomes visible.
    #[cfg(test)]
    pub(crate) fn finish_receive(
        &mut self,
        lease: &ReceiveLease,
        retained_bytes: u64,
    ) -> DesktopResult<()> {
        if retained_bytes > lease.bytes {
            return Err(internal_error("任务结果超过已预留接收预算"));
        }
        let slot = slot_mut(&mut self.slots, lease.reservation)?;
        if slot.phase != RequestPhase::Running {
            return Err(internal_error("接收完成时请求不在运行阶段"));
        }
        let next_bytes = self
            .bytes
            .checked_sub(lease.bytes)
            .and_then(|bytes| bytes.checked_add(retained_bytes))
            .ok_or_else(|| internal_error("任务资源记账失败"))?;
        slot.bytes = slot
            .bytes
            .checked_sub(lease.bytes)
            .and_then(|bytes| bytes.checked_add(retained_bytes))
            .ok_or_else(|| internal_error("任务资源记账失败"))?;
        slot.phase = RequestPhase::PendingResult;
        self.bytes = next_bytes;
        Ok(())
    }

    /// Return an unconsumed receive lease when `start` rejected the job. The
    /// task remains running and may retry without a second reservation.
    #[cfg(test)]
    pub(crate) fn cancel_receive(&mut self, lease: &ReceiveLease) -> DesktopResult<()> {
        let slot = slot_mut(&mut self.slots, lease.reservation)?;
        if slot.phase != RequestPhase::Running {
            return Err(internal_error("撤销接收预算时请求不在运行阶段"));
        }
        slot.bytes = slot
            .bytes
            .checked_sub(lease.bytes)
            .ok_or_else(|| internal_error("任务资源记账失败"))?;
        self.bytes = self
            .bytes
            .checked_sub(lease.bytes)
            .ok_or_else(|| internal_error("任务资源记账失败"))?;
        Ok(())
    }

    /// Move a slot into bounded cancellation cleanup. The running seat and all
    /// bytes stay charged until `release` after `TransportRetired`.
    #[cfg(test)]
    pub(crate) fn begin_canceling(&mut self, id: ReservationId) -> DesktopResult<()> {
        let slot = slot_mut(&mut self.slots, id)?;
        if !matches!(
            slot.phase,
            RequestPhase::Running | RequestPhase::PendingResult
        ) {
            return Err(internal_error("只有运行中或待提交请求可以进入取消清退"));
        }
        slot.phase = RequestPhase::Canceling;
        Ok(())
    }

    /// Account for a pending result before its buffer is allocated. A rejected
    /// allocation leaves the phase and bytes unchanged.
    pub(crate) fn produce_pending_result(
        &mut self,
        id: ReservationId,
        result_bytes: u64,
    ) -> DesktopResult<()> {
        let slot = slot_mut(&mut self.slots, id)?;
        if slot.phase != RequestPhase::Running {
            return Err(internal_error("只有运行中请求可以产生待提交结果"));
        }
        let next_bytes = self
            .bytes
            .checked_add(result_bytes)
            .ok_or_else(queue_capacity_error)?;
        if next_bytes > MEDIA_WORKING_BUDGET_BYTES {
            return Err(queue_capacity_error());
        }
        slot.bytes = slot
            .bytes
            .checked_add(result_bytes)
            .ok_or_else(queue_capacity_error)?;
        slot.phase = RequestPhase::PendingResult;
        self.bytes = next_bytes;
        Ok(())
    }

    /// Free a request. `false` means the id is unknown (already released).
    /// Cancellation must call this only after its fence; a first `Before`
    /// cancellation keeps the pending result and its resources.
    pub(crate) fn release(&mut self, id: ReservationId) -> bool {
        let Some(slot) = self.slots.remove(&id) else {
            return false;
        };
        if matches!(
            slot.phase,
            RequestPhase::Running | RequestPhase::PendingResult | RequestPhase::Canceling
        ) {
            self.running = self.running.saturating_sub(1);
        }
        self.bytes = self.bytes.saturating_sub(slot.bytes);
        true
    }

    #[cfg(test)]
    pub(crate) fn phase(&self, id: ReservationId) -> Option<RequestPhase> {
        self.slots.get(&id).map(|slot| slot.phase)
    }

    #[cfg(test)]
    pub(crate) fn resident_count(&self) -> usize {
        self.slots.len()
    }

    #[cfg(test)]
    pub(crate) fn running_count(&self) -> usize {
        self.running
    }

    #[cfg(test)]
    pub(crate) fn bytes_used(&self) -> u64 {
        self.bytes
    }
}

fn slot_mut(
    slots: &mut BTreeMap<ReservationId, Slot>,
    id: ReservationId,
) -> DesktopResult<&mut Slot> {
    slots
        .get_mut(&id)
        .ok_or_else(|| internal_error("任务请求槽不存在"))
}

fn internal_error(message: &'static str) -> DesktopError {
    DesktopError::new(ErrorCode::IoError, None, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(ledger: &mut ResourceLedger, bytes: u64) -> ReservationId {
        let id = ledger.begin_preparation().unwrap();
        ledger.finish_preparation(id, bytes).unwrap();
        id
    }

    #[test]
    fn preparation_reserves_a_slot_and_seventy_mib_before_reading() {
        let mut ledger = ResourceLedger::new();
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(ledger.begin_preparation().unwrap());
        }
        assert_eq!(ledger.bytes_used(), PREPARATION_RESERVATION_BYTES * 3);
        let rejection = ledger.begin_preparation().unwrap_err();
        assert_eq!(rejection.code(), ErrorCode::StorageConflict);
        assert!(rejection.context().is_none());
        assert_eq!(rejection.message(), "任务队列容量已满，请稍后重试");
        assert_eq!(ledger.resident_count(), 3);
        assert_eq!(ledger.bytes_used(), PREPARATION_RESERVATION_BYTES * 3);

        assert!(ledger.release(ids[0]));
        assert!(ledger.begin_preparation().is_ok());
    }

    #[test]
    fn resident_slots_cap_at_sixteen_after_preparation_shrinks() {
        let mut ledger = ResourceLedger::new();
        for _ in 0..MAX_RESIDENT_REQUESTS {
            let _ = prepared(&mut ledger, 0);
        }
        assert_eq!(ledger.resident_count(), MAX_RESIDENT_REQUESTS);
        assert_eq!(ledger.bytes_used(), 0);
        let rejection = ledger.begin_preparation().unwrap_err();
        assert_eq!(rejection.code(), ErrorCode::StorageConflict);
        assert_eq!(rejection.message(), "任务队列容量已满，请稍后重试");
    }

    #[test]
    fn preparation_shrink_releases_staging_and_counts_actual_once() {
        let mut ledger = ResourceLedger::new();
        let id = ledger.begin_preparation().unwrap();
        assert_eq!(ledger.bytes_used(), PREPARATION_RESERVATION_BYTES);
        ledger.finish_preparation(id, 10 * 1024 * 1024).unwrap();
        assert_eq!(ledger.bytes_used(), 10 * 1024 * 1024);
        assert_eq!(ledger.phase(id), Some(RequestPhase::Queued));
        assert!(ledger.finish_preparation(id, 10 * 1024 * 1024).is_err());
        assert_eq!(ledger.bytes_used(), 10 * 1024 * 1024);
        assert!(ledger.release(id));
        assert_eq!(ledger.bytes_used(), 0);
        assert_eq!(ledger.resident_count(), 0);
    }

    #[test]
    fn running_limit_counts_pending_results_and_frees_on_release() {
        let mut ledger = ResourceLedger::new();
        let mut ids = Vec::new();
        for index in 0..=MAX_RUNNING_TASKS {
            let id = prepared(&mut ledger, 1024 * 1024);
            if index < MAX_RUNNING_TASKS {
                assert!(ledger.try_begin_running(id).unwrap());
            }
            ids.push(id);
        }
        assert_eq!(ledger.running_count(), MAX_RUNNING_TASKS);
        assert!(!ledger.try_begin_running(ids[MAX_RUNNING_TASKS]).unwrap());

        let first = ids[0];
        ledger
            .produce_pending_result(first, 4 * 1024 * 1024)
            .unwrap();
        assert_eq!(ledger.phase(first), Some(RequestPhase::PendingResult));
        assert_eq!(ledger.running_count(), MAX_RUNNING_TASKS);
        assert_eq!(ledger.bytes_used(), 9 * 1024 * 1024);

        assert!(ledger.release(first));
        assert_eq!(ledger.running_count(), MAX_RUNNING_TASKS - 1);
        assert!(ledger.try_begin_running(ids[MAX_RUNNING_TASKS]).unwrap());
        assert_eq!(ledger.running_count(), MAX_RUNNING_TASKS);
    }

    #[test]
    fn pending_result_allocation_is_rejected_before_exceeding_budget() {
        let mut ledger = ResourceLedger::new();
        let mut ids = Vec::new();
        for _ in 0..4 {
            let id = prepared(&mut ledger, 45 * 1024 * 1024);
            assert!(ledger.try_begin_running(id).unwrap());
            ids.push(id);
        }
        assert_eq!(ledger.bytes_used(), 180 * 1024 * 1024);
        let rejection = ledger
            .produce_pending_result(ids[0], 80 * 1024 * 1024)
            .unwrap_err();
        assert_eq!(rejection.code(), ErrorCode::StorageConflict);
        assert_eq!(rejection.message(), "任务队列容量已满，请稍后重试");
        assert_eq!(ledger.bytes_used(), 180 * 1024 * 1024);
        assert_eq!(ledger.phase(ids[0]), Some(RequestPhase::Running));

        ledger
            .produce_pending_result(ids[0], 70 * 1024 * 1024)
            .unwrap();
        assert_eq!(ledger.bytes_used(), 250 * 1024 * 1024);
        assert_eq!(ledger.phase(ids[0]), Some(RequestPhase::PendingResult));
    }

    #[test]
    fn cancel_before_keeps_resources_until_the_release() {
        let mut ledger = ResourceLedger::new();
        let id = prepared(&mut ledger, 30 * 1024 * 1024);
        assert!(ledger.try_begin_running(id).unwrap());
        ledger.produce_pending_result(id, 5 * 1024 * 1024).unwrap();
        // A Before cancellation does not release the request, its running
        // slot or its pending result bytes.
        assert_eq!(ledger.resident_count(), 1);
        assert_eq!(ledger.running_count(), 1);
        assert_eq!(ledger.bytes_used(), 35 * 1024 * 1024);
        // The published cancellation barrier releases it.
        assert!(ledger.release(id));
        assert_eq!(ledger.resident_count(), 0);
        assert_eq!(ledger.running_count(), 0);
        assert_eq!(ledger.bytes_used(), 0);
    }

    #[test]
    fn awaiting_repair_keeps_a_slot_but_not_a_running_slot() {
        let mut ledger = ResourceLedger::new();
        let id = prepared(&mut ledger, 1024);
        ledger.await_repair(id).unwrap();
        assert_eq!(ledger.phase(id), Some(RequestPhase::AwaitingRepair));
        assert_eq!(ledger.running_count(), 0);
        assert_eq!(ledger.resident_count(), 1);
        assert!(ledger.try_begin_running(id).is_err());
        ledger.resume_from_repair(id).unwrap();
        assert!(ledger.try_begin_running(id).unwrap());
    }

    #[test]
    fn receive_reservation_is_rejected_before_any_buffer_is_allocated() {
        let mut ledger = ResourceLedger::new();
        let mut ids = Vec::new();
        for _ in 0..4 {
            let id = ledger.begin_preparation().unwrap();
            ledger.finish_preparation(id, 40 * 1024 * 1024).unwrap();
            assert!(ledger.try_begin_running(id).unwrap());
            ids.push(id);
        }
        assert_eq!(ledger.bytes_used(), 160 * 1024 * 1024);
        for id in ids.iter().take(3) {
            ledger
                .reserve_receive(*id, TRANSPORT_RECEIVE_BYTES)
                .unwrap();
        }
        assert_eq!(
            ledger.bytes_used(),
            160 * 1024 * 1024 + 3 * TRANSPORT_RECEIVE_BYTES
        );
        let rejection = ledger
            .reserve_receive(ids[3], TRANSPORT_RECEIVE_BYTES)
            .unwrap_err();
        assert_eq!(rejection.code(), ErrorCode::StorageConflict);
        assert_eq!(
            ledger.bytes_used(),
            160 * 1024 * 1024 + 3 * TRANSPORT_RECEIVE_BYTES
        );
        assert_eq!(ledger.phase(ids[3]), Some(RequestPhase::Running));
    }

    #[test]
    fn rejected_admission_does_not_leak_slots_or_bytes() {
        let mut ledger = ResourceLedger::new();
        for _ in 0..MAX_RESIDENT_REQUESTS {
            let _ = prepared(&mut ledger, 0);
        }
        for _ in 0..3 {
            assert!(ledger.begin_preparation().is_err());
        }
        assert_eq!(ledger.resident_count(), MAX_RESIDENT_REQUESTS);
        assert_eq!(ledger.bytes_used(), 0);
    }
}
