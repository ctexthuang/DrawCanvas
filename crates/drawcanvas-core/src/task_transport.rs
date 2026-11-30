//! H1: private non-blocking transport boundary for the local mock HTTP fixture.
//!
//! This module is compiled only under `cfg(test)`. The production build has no
//! transport, no listener and no extra runtime dependency. Core constructs
//! `TransportJob`/`ReceiveLease`; a test composition root implements the
//! `ImageTaskTransport` trait with a loopback fixture and a pre-started worker.

#![allow(dead_code)]

use crate::error::DesktopError;
use crate::runtime::SharedClock;
use crate::task_prepare::PreparedImageTask;
use crate::task_resources::{ReceiveLease, ReservationId};

/// One already-admitted running task. The lease was reserved under `T` before
/// this job was handed to the transport.
pub(crate) struct TransportJob {
    task_id: String,
    document_id: String,
    node_id: String,
    batch_index: u32,
    attempt: u64,
    input_revision: String,
    node_token: u64,
    deadline_ms: u64,
    clock: SharedClock,
    lease: ReceiveLease,
    prepared: PreparedImageTask,
}

impl TransportJob {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        task_id: String,
        document_id: String,
        node_id: String,
        batch_index: u32,
        attempt: u64,
        input_revision: String,
        node_token: u64,
        deadline_ms: u64,
        clock: SharedClock,
        lease: ReceiveLease,
        prepared: PreparedImageTask,
    ) -> Self {
        Self {
            task_id,
            document_id,
            node_id,
            batch_index,
            attempt,
            input_revision,
            node_token,
            deadline_ms,
            clock,
            lease,
            prepared,
        }
    }

    pub(crate) fn task_id(&self) -> &str {
        &self.task_id
    }

    pub(crate) fn document_id(&self) -> &str {
        &self.document_id
    }

    pub(crate) fn node_id(&self) -> &str {
        &self.node_id
    }

    pub(crate) fn batch_index(&self) -> u32 {
        self.batch_index
    }

    pub(crate) fn attempt(&self) -> u64 {
        self.attempt
    }

    pub(crate) fn input_revision(&self) -> &str {
        &self.input_revision
    }

    pub(crate) fn node_token(&self) -> u64 {
        self.node_token
    }

    pub(crate) fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }

    pub(crate) fn clock(&self) -> &SharedClock {
        &self.clock
    }

    pub(crate) fn lease(&self) -> &ReceiveLease {
        &self.lease
    }

    pub(crate) fn prepared(&self) -> &PreparedImageTask {
        &self.prepared
    }
}

/// One immutable transport response. The job (and therefore its lease and
/// prepared request Arc) moves into this envelope; no second copy of the
/// reference media is made.
pub(crate) struct TransportCompletion {
    /// Boxed so `TransportPoll` stays small on the stack; the job (and its
    /// prepared-media Arcs) is still moved, never copied.
    job: Box<TransportJob>,
    finished_ms: u64,
    outcome: TransportOutcome,
}

pub(crate) enum TransportOutcome {
    Success(Vec<u8>),
    Failure(DesktopError),
}

impl TransportCompletion {
    pub(crate) fn new(job: TransportJob, finished_ms: u64, outcome: TransportOutcome) -> Self {
        Self {
            job: Box::new(job),
            finished_ms,
            outcome,
        }
    }

    pub(crate) fn task_id(&self) -> &str {
        self.job.task_id()
    }

    pub(crate) fn document_id(&self) -> &str {
        self.job.document_id()
    }

    pub(crate) fn node_id(&self) -> &str {
        self.job.node_id()
    }

    pub(crate) fn batch_index(&self) -> u32 {
        self.job.batch_index()
    }

    pub(crate) fn attempt(&self) -> u64 {
        self.job.attempt()
    }

    pub(crate) fn input_revision(&self) -> &str {
        self.job.input_revision()
    }

    pub(crate) fn node_token(&self) -> u64 {
        self.job.node_token()
    }

    pub(crate) fn finished_ms(&self) -> u64 {
        self.finished_ms
    }

    pub(crate) fn lease(&self) -> &ReceiveLease {
        self.job.lease()
    }

    pub(crate) fn outcome(&self) -> &TransportOutcome {
        &self.outcome
    }

    pub(crate) fn into_parts(self) -> (TransportJob, u64, TransportOutcome) {
        (*self.job, self.finished_ms, self.outcome)
    }
}

pub(crate) enum TransportPoll {
    Pending,
    Completed(TransportCompletion),
    Expired,
}

/// Rejection from `start`: the job (and its unconsumed lease) is returned so
/// the core can undo the reservation without leaking or resending. The
/// payload is boxed so `Result<(), _>` stays small on the stack; media moves
/// into the box rather than being copied.
pub(crate) struct TransportStartFailure {
    inner: Box<TransportStartFailureInner>,
}

struct TransportStartFailureInner {
    job: TransportJob,
    error: DesktopError,
}

impl TransportStartFailure {
    pub(crate) fn new(job: TransportJob, error: DesktopError) -> Self {
        Self {
            inner: Box::new(TransportStartFailureInner { job, error }),
        }
    }

    pub(crate) fn into_parts(self) -> (TransportJob, DesktopError) {
        let inner = *self.inner;
        (inner.job, inner.error)
    }
}

/// Returned only after the worker/queue dropped every request/response Arc and
/// cannot publish again. It authorizes releasing the reservation; it is not a
/// business-fact confirmation.
pub(crate) struct TransportRetired {
    task_id: String,
    reservation: ReservationId,
}

impl TransportRetired {
    pub(crate) fn new(task_id: String, reservation: ReservationId) -> Self {
        Self {
            task_id,
            reservation,
        }
    }

    pub(crate) fn task_id(&self) -> &str {
        &self.task_id
    }

    pub(crate) fn reservation(&self) -> ReservationId {
        self.reservation
    }
}

pub(crate) trait ImageTaskTransport: Send + Sync {
    /// Hand off an already budgeted job. Must return promptly; no socket I/O,
    /// spawn, join, sleep or blocking send inside this call.
    fn start(&self, job: TransportJob) -> Result<(), TransportStartFailure>;

    /// Bounded memory-only check. `now_ms` comes from the same `SharedClock`
    /// that the job carries; a completion whose `finished_ms >= deadline` must
    /// not be accepted as success.
    fn poll(&self, task_id: &str, now_ms: u64) -> TransportPoll;

    /// Under the core task-table boundary this only publishes a bounded
    /// in-memory cancellation flag. The worker observes it outside the
    /// boundary and performs the socket shutdown/close; this method never
    /// joins, waits, blocks or touches the socket itself.
    fn cancel(&self, task_id: &str);

    /// Bounded drain of jobs whose ownership is fully gone. Returning the same
    /// job twice is forbidden.
    fn take_retired(&self) -> Option<TransportRetired>;
}
