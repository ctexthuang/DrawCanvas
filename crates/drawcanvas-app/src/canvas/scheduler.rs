//! Save scheduling: debounce, max wait, stale completion, follow-up save,
//! spinner delay and close flush.
//!
//! Owns **timing and save identity only**. The authoritative
//! `needsSave`/`saveWarning` flags live in the core session (UI contract §3.2);
//! callers pass `needs_save` into [`SaveScheduler::poll`] and report results
//! through [`SaveScheduler::note_save_confirmed`] / `note_save_unknown` /
//! `note_save_stale` / `note_save_failed`, each with the [`SaveTicket`] returned
//! by [`SaveScheduler::begin_save`]. A ticket that no longer matches the
//! in-flight slot is a late completion and is ignored (U-R6): it must not clear
//! a newer save or newer edits.
//!
//! Numbers are frozen by `stage3-review.md` §3: debounce 1200 ms, max wait
//! 5000 ms, spinner delay 150 ms, duplicate clicks blocked immediately.

//! The editor wires `new`/`attach_dirty`/`close_decision` today; the remaining
//! result callbacks are connected together with the CoreApp save adapter, so
//! this module keeps a scoped dead-code allowance until that lands.

use std::sync::atomic::{AtomicU64, Ordering};

/// Delay after the last edit before an automatic save is due.
pub const DEBOUNCE_MS: u64 = 1_200;
/// Hard upper bound between the first unsaved edit and a forced save.
pub const MAX_WAIT_MS: u64 = 5_000;
/// In-progress indicator is shown only after the save took this long.
pub const SPINNER_DELAY_MS: u64 = 150;

/// Why a save is due right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveTrigger {
    /// 1200 ms passed since the last edit.
    Debounce,
    /// 5000 ms passed since the first unsaved edit.
    MaxWait,
    /// A save finished while new edits were pending, a stale write was
    /// reported, or the user retried.
    FollowUp,
    /// The window is closing; flush regardless of the debounce.
    CloseFlush,
}

/// What the window close path must do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    /// `needsSave=false && saveWarning=false`: the window may close.
    Ready,
    /// A save is in flight; wait for it to finish before deciding.
    Busy,
    /// Unsaved edits exist: run a flush save first.
    Flush,
    /// Clean but a durability warning remains: keep the window and let the user
    /// choose (repair save / discard / cancel).
    ResolveWarning,
}

/// Identity of one save attempt; late results are rejected by comparing it
/// with the current in-flight slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveTicket(u64);

/// Process-wide ticket space. Tickets are unique across schedulers, documents
/// and re-opened sessions; exhaustion is rejected, never saturated (U-R6-a).
static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);

/// Allocates the next process-unique ticket, or `None` when the space is spent.
fn allocate_global_ticket() -> Option<SaveTicket> {
    allocate_from(&NEXT_TICKET)
}

/// Allocation from any counter; `fetch_update` with `checked_add` refuses the
/// last value instead of wrapping or saturating.
fn allocate_from(counter: &AtomicU64) -> Option<SaveTicket> {
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            current.checked_add(1)
        })
        .ok()
        .map(SaveTicket)
}

#[derive(Debug, Clone, Copy, Default)]
enum TicketSource {
    #[default]
    Global,
    #[cfg(test)]
    Counter(&'static AtomicU64),
    #[cfg(test)]
    Exhausted,
}

#[derive(Debug, Clone, Copy)]
struct InFlight {
    ticket: SaveTicket,
    started_at: u64,
}

/// Timing state for one open document.
///
/// Deliberately **not `Clone`**: cloning would duplicate the in-flight ticket
/// identity and let two schedulers both accept the same completion (U-R6-a).
#[derive(Debug, Default)]
pub struct SaveScheduler {
    first_edit_at: Option<u64>,
    last_edit_at: u64,
    in_flight: Option<InFlight>,
    ticket_source: TicketSource,
    follow_up: bool,
    retry_pending: bool,
    failed: bool,
    close_flush: bool,
}

impl SaveScheduler {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Initialises the unsaved age for a session that is already dirty when the
    /// view mounts (e.g. opened with `needsSave=true`). A later refresh does
    /// **not** reset the age (U-R6).
    pub fn attach_dirty(&mut self, now: u64, needs_save: bool) {
        if needs_save && self.first_edit_at.is_none() {
            self.first_edit_at = Some(now);
            self.last_edit_at = now;
        }
    }

    /// Records a document edit (any semantic change).
    pub fn mark_edit(&mut self, now: u64) {
        self.first_edit_at.get_or_insert(now);
        self.last_edit_at = now;
        self.failed = false;
        self.retry_pending = false;
        if self.in_flight.is_some() {
            self.follow_up = true;
        }
    }

    /// Claims the save slot. Returns `None` when a save is already in flight,
    /// which is the immediate duplicate-click guard (no 150 ms delay here).
    pub fn begin_save(&mut self, now: u64) -> Option<SaveTicket> {
        if self.in_flight.is_some() {
            return None;
        }
        let ticket = match self.ticket_source {
            TicketSource::Global => allocate_global_ticket(),
            #[cfg(test)]
            TicketSource::Counter(counter) => allocate_from(counter),
            #[cfg(test)]
            TicketSource::Exhausted => None,
        }?;
        self.in_flight = Some(InFlight {
            ticket,
            started_at: now,
        });
        self.follow_up = false;
        self.retry_pending = false;
        self.close_flush = false;
        Some(ticket)
    }

    /// Current revision was written and confirmed: clears the unsaved age,
    /// unless edits were made while the save was in flight — those keep the
    /// unsaved age and drive the follow-up save.
    pub fn note_save_confirmed(&mut self, ticket: SaveTicket, now: u64) -> bool {
        if !self.take(ticket) {
            return false;
        }
        let pending_edits = self.follow_up;
        if !pending_edits {
            self.first_edit_at = None;
        }
        self.last_edit_at = now;
        self.follow_up = pending_edits;
        self.retry_pending = false;
        self.failed = false;
        self.close_flush = false;
        true
    }

    /// `AfterReplace`: the target content is current but durability is unknown.
    /// The warning itself belongs to the core session; for scheduling this is a
    /// completed write, same as a confirmed one.
    pub fn note_save_unknown(&mut self, ticket: SaveTicket, now: u64) -> bool {
        self.note_save_confirmed(ticket, now)
    }

    /// `SavedStale`: the write landed on an older revision. Keep the unsaved
    /// age and schedule an immediate follow-up save (U-R1); this is **not** a
    /// failure and must not block later automatic saves.
    pub fn note_save_stale(&mut self, ticket: SaveTicket, now: u64) -> bool {
        if !self.take(ticket) {
            return false;
        }
        self.last_edit_at = now;
        self.follow_up = true;
        self.retry_pending = false;
        self.failed = false;
        true
    }

    /// Save failed (`BeforeReplace`, or any outcome leaving the old file).
    /// Waits for an explicit retry or a new edit; no retry loop.
    pub fn note_save_failed(&mut self, ticket: SaveTicket) -> bool {
        if !self.take(ticket) {
            return false;
        }
        self.failed = true;
        self.follow_up = false;
        true
    }

    /// The user pressed "retry": make a save due immediately.
    pub fn request_retry(&mut self) {
        self.retry_pending = true;
        self.failed = false;
    }

    /// The window close was requested: flush on the next poll.
    pub fn request_close(&mut self) {
        self.close_flush = true;
    }

    #[must_use]
    pub fn is_saving(&self) -> bool {
        self.in_flight.is_some()
    }

    /// The last automatic save failed and no retry/new edit cleared it: the
    /// max-wait checkpoint must not turn into a silent retry loop.
    #[must_use]
    pub fn save_failed(&self) -> bool {
        self.failed
    }

    /// Start of the current unsaved period, if any (age is preserved across a
    /// stale write, see [`Self::note_save_stale`]).
    #[must_use]
    #[allow(
        dead_code,
        reason = "save-age accessor: exercised by scheduler tests, not read by the view yet"
    )]
    pub fn first_edit_at(&self) -> Option<u64> {
        self.first_edit_at
    }

    /// Returns the trigger when a save is due under the frozen timeline.
    pub fn poll(&self, now: u64, needs_save: bool) -> Option<SaveTrigger> {
        if !needs_save || self.in_flight.is_some() {
            return None;
        }
        if self.close_flush {
            return Some(SaveTrigger::CloseFlush);
        }
        if self.retry_pending || self.follow_up {
            return Some(SaveTrigger::FollowUp);
        }
        if self.failed {
            return None;
        }
        let first = self.first_edit_at?;
        if now.saturating_sub(first) >= MAX_WAIT_MS {
            return Some(SaveTrigger::MaxWait);
        }
        if now.saturating_sub(self.last_edit_at) >= DEBOUNCE_MS {
            return Some(SaveTrigger::Debounce);
        }
        None
    }

    /// True only after the in-flight save has taken at least 150 ms.
    #[must_use]
    pub fn spinner_visible(&self, now: u64) -> bool {
        self.in_flight
            .is_some_and(|flight| now.saturating_sub(flight.started_at) >= SPINNER_DELAY_MS)
    }

    /// Close-path decision from the core session flags.
    #[must_use]
    pub fn close_decision(&self, needs_save: bool, save_warning: bool) -> CloseDecision {
        if self.is_saving() {
            CloseDecision::Busy
        } else if needs_save {
            CloseDecision::Flush
        } else if save_warning {
            CloseDecision::ResolveWarning
        } else {
            CloseDecision::Ready
        }
    }

    /// Releases the slot only when the ticket is the current one.
    fn take(&mut self, ticket: SaveTicket) -> bool {
        let matches = self.in_flight.is_some_and(|flight| flight.ticket == ticket);
        if matches {
            self.in_flight = None;
        }
        matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save_now(s: &mut SaveScheduler, now: u64) -> SaveTicket {
        s.begin_save(now).expect("expected an idle save slot")
    }

    #[test]
    fn debounce_waits_full_1200_ms() {
        let mut s = SaveScheduler::new();
        s.mark_edit(0);
        assert_eq!(s.poll(1_199, true), None);
        assert_eq!(s.poll(1_200, true), Some(SaveTrigger::Debounce));
    }

    #[test]
    fn continuous_edits_still_hit_max_wait() {
        let mut s = SaveScheduler::new();
        s.mark_edit(0);
        for t in [600, 1_200, 1_800, 2_400, 3_000, 3_600, 4_200, 4_800] {
            s.mark_edit(t);
            assert_eq!(s.poll(t, true), None, "debounce keeps resetting at {t}");
        }
        s.mark_edit(5_000);
        assert_eq!(s.poll(5_000, true), Some(SaveTrigger::MaxWait));
    }

    #[test]
    fn edits_during_save_force_a_follow_up() {
        let mut s = SaveScheduler::new();
        s.mark_edit(0);
        let ticket = save_now(&mut s, 1_200);
        s.mark_edit(1_300);
        assert_eq!(s.poll(1_300, true), None, "never two saves at once");
        assert!(s.note_save_confirmed(ticket, 1_400));
        assert_eq!(s.poll(1_401, true), Some(SaveTrigger::FollowUp));
    }

    #[test]
    fn begin_save_rejects_duplicate_immediately() {
        let mut s = SaveScheduler::new();
        assert!(s.begin_save(100).is_some());
        assert!(s.begin_save(101).is_none());
        assert!(s.spinner_visible(250));
    }

    #[test]
    fn spinner_delays_by_150_ms() {
        let mut s = SaveScheduler::new();
        s.begin_save(1_000);
        assert!(!s.spinner_visible(1_149));
        assert!(s.spinner_visible(1_150));
    }

    #[test]
    fn failure_waits_for_retry_or_new_edit() {
        let mut s = SaveScheduler::new();
        s.mark_edit(0);
        let ticket = save_now(&mut s, 1_200);
        assert!(s.note_save_failed(ticket));
        assert_eq!(s.poll(60_000, true), None, "no auto-retry loop");
        s.request_retry();
        assert_eq!(s.poll(60_000, true), Some(SaveTrigger::FollowUp));

        // A new edit clears the failure gate; the document has been unsaved
        // since t=0, so the max-wait bound applies immediately.
        s.mark_edit(60_100);
        assert_eq!(s.poll(60_100, true), Some(SaveTrigger::MaxWait));
    }

    #[test]
    fn stale_keeps_age_and_schedules_immediate_follow_up() {
        let mut s = SaveScheduler::new();
        s.mark_edit(0);
        let ticket = save_now(&mut s, 1_200);
        s.mark_edit(1_300);
        assert_eq!(s.poll(1_300, true), None, "save still in flight");
        assert!(s.note_save_stale(ticket, 1_400));
        assert_eq!(
            s.first_edit_at(),
            Some(0),
            "stale must preserve the unsaved age"
        );
        assert_eq!(
            s.poll(1_400, true),
            Some(SaveTrigger::FollowUp),
            "stale must schedule an immediate follow-up, not block"
        );

        let follow = save_now(&mut s, 1_401);
        assert!(s.note_save_confirmed(follow, 1_500));
        assert_eq!(s.first_edit_at(), None);
        assert_eq!(s.poll(1_500, true), None);
    }

    #[test]
    fn late_completion_is_rejected_and_keeps_new_slot() {
        let mut s = SaveScheduler::new();
        s.mark_edit(0);
        let first = save_now(&mut s, 1_200);
        assert!(s.note_save_confirmed(first, 1_300));
        s.mark_edit(1_400);
        let second = save_now(&mut s, 2_600);

        // The first save's completion arrives late: must not clear the new slot.
        assert!(!s.note_save_confirmed(first, 2_700));
        assert!(s.is_saving(), "new slot must stay claimed");
        assert_eq!(s.poll(2_700, true), None);

        assert!(s.note_save_confirmed(second, 2_800));
        assert!(!s.is_saving());
        assert_eq!(s.first_edit_at(), None);
    }

    #[test]
    fn late_completion_does_not_clear_new_edits() {
        let mut s = SaveScheduler::new();
        s.mark_edit(0);
        let first = save_now(&mut s, 1_200);
        assert!(s.note_save_confirmed(first, 1_300));

        s.mark_edit(1_400);
        let second = save_now(&mut s, 2_600);
        s.mark_edit(2_650);
        assert!(!s.note_save_stale(first, 2_700));
        assert_eq!(s.first_edit_at(), Some(1_400), "new edit age is intact");
        assert!(s.note_save_confirmed(second, 2_800));
        assert_eq!(
            s.poll(2_801, true),
            Some(SaveTrigger::FollowUp),
            "the edit made during the second save still needs a follow-up"
        );
    }

    #[test]
    fn dirty_session_mounted_later_still_autosaves() {
        let mut s = SaveScheduler::new();
        s.attach_dirty(0, true);
        s.attach_dirty(500, true); // a plain refresh must not reset the age
        assert_eq!(s.first_edit_at(), Some(0));
        assert_eq!(s.poll(500, true), None);
        assert_eq!(s.poll(1_200, true), Some(SaveTrigger::Debounce));
        assert_eq!(s.poll(5_000, true), Some(SaveTrigger::MaxWait));
    }

    #[test]
    fn attach_dirty_ignores_clean_sessions() {
        let mut s = SaveScheduler::new();
        s.attach_dirty(0, false);
        assert_eq!(s.first_edit_at(), None);
        assert_eq!(s.poll(99_999, false), None);
    }

    #[test]
    fn close_decision_covers_all_four_cases() {
        let mut s = SaveScheduler::new();
        assert_eq!(s.close_decision(true, false), CloseDecision::Flush);
        assert_eq!(s.close_decision(false, true), CloseDecision::ResolveWarning);
        assert_eq!(s.close_decision(false, false), CloseDecision::Ready);

        s.begin_save(0);
        assert_eq!(s.close_decision(false, false), CloseDecision::Busy);
    }

    #[test]
    fn tickets_are_process_unique_across_schedulers() {
        let mut a = SaveScheduler::new();
        let mut b = SaveScheduler::new();
        let ta = save_now(&mut a, 0);
        let tb = save_now(&mut b, 0);
        assert_ne!(ta, tb, "independent schedulers must not share a ticket");

        // A completion from the other scheduler's request is not ours.
        assert!(!a.note_save_confirmed(tb, 1));
        assert!(a.is_saving());
        assert!(a.note_save_confirmed(ta, 2));
    }

    #[test]
    fn reopened_document_gets_a_fresh_ticket() {
        let mut first = SaveScheduler::new();
        let old = save_now(&mut first, 0);
        // Session is closed without completing the save; the document is
        // re-opened into a new scheduler.
        let mut reopened = SaveScheduler::new();
        let fresh = save_now(&mut reopened, 0);
        assert_ne!(old, fresh);
        assert!(
            !reopened.note_save_confirmed(old, 1),
            "a ticket from the previous session must not release the new slot"
        );
        assert!(reopened.is_saving());
        assert!(reopened.note_save_confirmed(fresh, 2));
    }

    #[test]
    fn exhausted_ticket_space_is_rejected_not_reused() {
        static COUNTER: AtomicU64 = AtomicU64::new(u64::MAX - 1);
        let mut s = SaveScheduler::new();
        s.ticket_source = TicketSource::Counter(&COUNTER);

        let last = s
            .begin_save(0)
            .expect("the last representable ticket is usable");
        assert!(s.note_save_confirmed(last, 1));
        assert!(s.begin_save(2).is_none(), "exhaustion must be refused");
        assert!(
            !s.is_saving(),
            "a refused allocation must not claim the slot"
        );

        let mut exhausted = SaveScheduler::new();
        exhausted.ticket_source = TicketSource::Exhausted;
        assert!(exhausted.begin_save(0).is_none());
        assert!(!exhausted.is_saving());
    }

    #[test]
    fn clean_session_never_schedules() {
        let mut s = SaveScheduler::new();
        s.mark_edit(0);
        assert_eq!(s.poll(99_999, false), None);
    }
}
