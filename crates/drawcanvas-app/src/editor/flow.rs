//! Headless lifecycle decisions for the editor window.
//!
//! The GPUI view owns widgets, painting and focus; every decision that asks
//! "is this result still ours", "may the window close" or "does this local
//! viewport still match the saved one" lives here so a real event chain can be
//! replayed in tests without an `App`/`Window`.
//!
//! Three identities are bound here, all monotonic:
//!
//! * **Session epoch** — the adapter increments it on every successful
//!   open/create/import and on every successful close. Commands carry the epoch
//!   they were accepted in; the worker rejects a stale command and the view
//!   drops a stale event, even when the same `documentId` was reopened.
//! * **Viewport epoch** — increments on every local pan/zoom touch. A save
//!   result may only adopt the saved viewport (and clear the touched axes) when
//!   no newer local touch happened since that save was submitted; a
//!   `set_viewport` result may only update the base when it is the latest
//!   submitted request and no newer touch happened since.
//! * **Request id** — a save result is matched against the one pending save
//!   slot before the slot is taken; unrelated/late results leave it alone.
//!
//! Close phases (stage3-review §9.11 R2):
//!
//! * `Waiting` — the user asked to close and the save/flush path is running.
//!   The window stays editable; a new draft or IME composition cancels the
//!   intent (§9.5). The old save callback must not revive it.
//! * `Finalizing` — `close_document` was accepted. Text input and every
//!   mutable command are frozen so no draft or composition can appear after
//!   the core decided to close. Only a matching `Closed` clears the session;
//!   a matching failure re-opens editing with the draft intact.

use crate::canvas::scheduler::SaveTicket;

use super::model::{BackendEvent, BackendResult, CloseGate, persisted_viewport_target};

/// Coarse phase of the close path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClosePhase {
    /// No close intent.
    #[default]
    Idle,
    /// The user asked to close; still editable, a new draft cancels it.
    Waiting,
    /// `close_document` is queued: text input and mutable commands are frozen.
    Finalizing {
        /// Request id of the queued close, once the adapter accepted it.
        request_id: Option<u64>,
        /// The user chose the explicit "放弃并关闭" path.
        discard: bool,
    },
}

impl ClosePhase {
    #[must_use]
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::Waiting)
    }

    #[must_use]
    pub fn is_finalizing(self) -> bool {
        matches!(self, Self::Finalizing { .. })
    }

    /// Request id of the queued core close, when already accepted.
    #[must_use]
    pub fn finalizing_request(self) -> Option<u64> {
        match self {
            Self::Finalizing { request_id, .. } => request_id,
            Self::Idle | Self::Waiting => None,
        }
    }
}

/// Where one backend event belongs, after matching it against the commands
/// this editor actually accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventRoute {
    /// No accepted command matches the event's identity: no count is released
    /// and no session state may change.
    Unknown,
    /// The command's own count was released, but the result belongs to a
    /// replaced session generation or a foreign document.
    Stale,
    /// Released and current: the caller applies the result.
    Current,
}

/// Why the finalizing close phase was not entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalizeRefusal {
    /// A close is already queued; the editor stays frozen.
    AlreadyFinalizing,
    /// An input method is composing: preedit must not be discarded.
    Composing,
    /// An ordinary draft exists and the user did not choose "放弃并关闭".
    DraftNotCommitted,
}

/// One accepted save attempt and the viewport generation it was built from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PendingSave {
    pub request_id: u64,
    pub ticket: SaveTicket,
    /// Persisted viewport target sent with the save command.
    pub target: (f64, f64, f64),
    /// Viewport edit generation at submission; a newer touch means the saved
    /// snapshot must not clear the local one.
    pub viewport_epoch: u64,
    /// Session generation at submission.
    pub session_epoch: u64,
}

/// One accepted command whose result has not been released yet.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InFlightRequest {
    request_id: u64,
    session_epoch: u64,
    document_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SubmittedViewport {
    request_id: u64,
    epoch: u64,
}

/// Local viewport edits, submitted commands and the persisted snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ViewportFlow {
    persisted: Option<(f64, f64, f64)>,
    pan_touched: bool,
    zoom_touched: bool,
    dirty: bool,
    changed_at: u64,
    /// Age origin for the max-wait checkpoint: the first local edit whose
    /// persisted copy is not confirmed yet. Continuous wheel/zoom never leaves
    /// the 300 ms quiet window, so this age (not `changed_at`) is what forces
    /// one save checkpoint after the 5000 ms bound; it must not restart on
    /// every wheel tick.
    first_unconfirmed_at: Option<u64>,
    epoch: u64,
    submitted: Option<SubmittedViewport>,
}

impl ViewportFlow {
    /// Starts a document session from its exact persisted viewport.
    pub fn reset(&mut self, persisted: (f64, f64, f64)) {
        self.persisted = Some(persisted);
        self.pan_touched = false;
        self.zoom_touched = false;
        self.dirty = false;
        self.changed_at = 0;
        self.first_unconfirmed_at = None;
        self.epoch = 0;
        self.submitted = None;
    }

    /// Forgets the document (no session).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// True when a local change has not been submitted to the core yet.
    #[must_use]
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Records a pan gesture; both axes move together.
    pub fn note_pan(&mut self, now: u64) {
        self.pan_touched = true;
        self.touch(now);
    }

    /// Records a zoom-at-pointer change; it moves pan as well.
    pub fn note_zoom(&mut self, now: u64) {
        self.pan_touched = true;
        self.zoom_touched = true;
        self.touch(now);
    }

    fn touch(&mut self, now: u64) {
        self.dirty = true;
        self.changed_at = now;
        if self.first_unconfirmed_at.is_none() {
            self.first_unconfirmed_at = Some(now);
        }
        self.epoch = self.epoch.saturating_add(1);
    }

    /// Persisted f64 target; untouched axes keep the document's exact value.
    #[must_use]
    pub fn target(&self, display_pan: (f32, f32), display_zoom: f32) -> (f64, f64, f64) {
        persisted_viewport_target(
            self.persisted,
            display_pan,
            display_zoom,
            self.pan_touched,
            self.zoom_touched,
        )
    }

    /// A `set_viewport` command was accepted: the local change is no longer
    /// pending, and the request id binds its result to this generation.
    pub fn note_submitted(&mut self, request_id: u64) {
        self.dirty = false;
        self.submitted = Some(SubmittedViewport {
            request_id,
            epoch: self.epoch,
        });
    }

    /// Adopts the viewport of a `set_viewport` result only when it is the
    /// latest submitted request and no newer local touch supersedes it.
    /// Returns whether the base snapshot was adopted.
    pub fn apply_graph(&mut self, request_id: u64, persisted: (f64, f64, f64)) -> bool {
        let Some(submitted) = self.submitted else {
            return false;
        };
        if submitted.request_id != request_id || submitted.epoch != self.epoch {
            return false;
        }
        self.persisted = Some(persisted);
        self.pan_touched = false;
        self.zoom_touched = false;
        true
    }

    /// Adopts the viewport written by a save result only when no newer local
    /// touch happened since the save was submitted. `epoch_at_submit` comes
    /// from [`PendingSave::viewport_epoch`].
    pub fn apply_save(&mut self, epoch_at_submit: u64, persisted: (f64, f64, f64)) -> bool {
        if epoch_at_submit != self.epoch {
            return false;
        }
        self.persisted = Some(persisted);
        self.pan_touched = false;
        self.zoom_touched = false;
        self.dirty = false;
        // The submitted viewport is now on disk: the checkpoint age restarts
        // with the next local edit instead of firing again immediately.
        self.first_unconfirmed_at = None;
        true
    }

    /// The merged wheel/pan window elapsed and a submit is due.
    #[must_use]
    pub fn needs_flush(&self, now: u64, merge_ms: u64) -> bool {
        self.dirty && now.saturating_sub(self.changed_at) >= merge_ms
    }

    /// A local edit still has no confirmed persisted copy and the max-wait
    /// bound elapsed. This is the continuous-gesture escape from the quiet
    /// window: one save checkpoint must happen at 5000 ms even while the user
    /// keeps zooming/panning.
    #[must_use]
    pub fn checkpoint_due(&self, now: u64, max_wait_ms: u64) -> bool {
        self.first_unconfirmed_at
            .is_some_and(|first| now.saturating_sub(first) >= max_wait_ms)
    }

    /// One checkpoint save was submitted for the current local edits. Move the
    /// age origin to now so a long continuous gesture produces at most one
    /// checkpoint per `max_wait_ms` instead of one per save completion; a
    /// confirmed save clears the age through [`Self::apply_save`].
    pub fn note_checkpoint(&mut self, now: u64) {
        if self.first_unconfirmed_at.is_some() {
            self.first_unconfirmed_at = Some(now);
        }
    }
}

/// What an observed `TextInput` notification means after filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextSignal {
    /// The edit counter advanced (typing, paste, composition update).
    Edited,
    /// A composition just started (`marked` became non-empty).
    CompositionStarted,
}

/// Filters `TextInput` notifications to real text activity.
///
/// Ely's preedit only bumps `edits` and notifies; it emits no `Changed`. A
/// composition start is therefore visible only as `edits.1` turning true, while
/// the caret blink notifies without changing the counter and must not be
/// mistaken for an edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextActivity {
    edits: (u64, bool),
}

impl TextActivity {
    /// Returns a signal only when the counter or `marked` changed.
    pub fn observe(&mut self, edits: (u64, bool)) -> Option<TextSignal> {
        if edits == self.edits {
            return None;
        }
        let started = edits.1 && !self.edits.1;
        self.edits = edits;
        Some(if started {
            TextSignal::CompositionStarted
        } else {
            TextSignal::Edited
        })
    }
}

/// Lifecycle state shared by the editor and its regression chains.
#[derive(Debug, Default)]
pub struct EditorFlow {
    session_epoch: u64,
    document_id: Option<String>,
    opening_request: Option<u64>,
    close: ClosePhase,
    viewport: ViewportFlow,
    pending_save: Option<PendingSave>,
    /// Commands accepted but not answered yet, each with its own identity so a
    /// late result releases only its own slot and never a newer session count.
    in_flight: Vec<InFlightRequest>,
}

impl EditorFlow {
    #[must_use]
    pub fn session_epoch(&self) -> u64 {
        self.session_epoch
    }

    #[must_use]
    /// Only the removed debug status bar read this; kept for diagnostics/tests.
    #[allow(dead_code)]
    pub fn document_id(&self) -> Option<&str> {
        self.document_id.as_deref()
    }

    #[must_use]
    pub fn opening_request(&self) -> Option<u64> {
        self.opening_request
    }

    /// Records one accepted New/Import/Open; refuses a second one.
    pub fn begin_opening(&mut self, request_id: u64) -> bool {
        if self.opening_request.is_some() {
            return false;
        }
        self.opening_request = Some(request_id);
        true
    }

    /// Clears the opening marker only for the request that owns it.
    pub fn clear_opening(&mut self, request_id: u64) -> bool {
        if self.opening_request != Some(request_id) {
            return false;
        }
        self.opening_request = None;
        true
    }

    #[must_use]
    pub fn viewport(&self) -> &ViewportFlow {
        &self.viewport
    }

    pub fn viewport_mut(&mut self) -> &mut ViewportFlow {
        &mut self.viewport
    }

    #[must_use]
    pub fn close_phase(&self) -> ClosePhase {
        self.close
    }

    /// The core close was accepted; text input and mutable commands are frozen.
    #[must_use]
    pub fn frozen(&self) -> bool {
        self.close.is_finalizing()
    }

    /// Starts (or keeps) the close intent that may still be cancelled by a new
    /// draft. Idle only: a finalizing close is not reopened.
    pub fn begin_waiting(&mut self) {
        if self.close == ClosePhase::Idle {
            self.close = ClosePhase::Waiting;
        }
    }

    /// A new draft/composition or canvas action cancels the waiting intent.
    /// Returns whether an intent was actually cancelled.
    pub fn cancel_waiting(&mut self) -> bool {
        if self.close.is_waiting() {
            self.close = ClosePhase::Idle;
            return true;
        }
        false
    }

    /// Every gate condition holds and a close intent is waiting.
    #[must_use]
    pub fn ready_to_finalize(&self, gate: CloseGate) -> bool {
        self.close.is_waiting() && gate.may_close()
    }

    /// Enters the finalizing phase before the close command is submitted.
    ///
    /// A plain close refuses while an ordinary draft exists; the explicit
    /// "放弃并关闭" path may discard that draft, but a live composition is
    /// always refused (preedit is never dropped, even on discard).
    pub fn begin_finalizing(
        &mut self,
        discard: bool,
        draft_dirty: bool,
        composing: bool,
    ) -> Result<(), FinalizeRefusal> {
        if self.close.is_finalizing() {
            return Err(FinalizeRefusal::AlreadyFinalizing);
        }
        if composing {
            return Err(FinalizeRefusal::Composing);
        }
        if draft_dirty && !discard {
            return Err(FinalizeRefusal::DraftNotCommitted);
        }
        self.close = ClosePhase::Finalizing {
            request_id: None,
            discard,
        };
        Ok(())
    }

    /// Binds the queued close request id to the finalizing phase.
    pub fn confirm_finalizing(&mut self, request_id: u64) {
        if let ClosePhase::Finalizing {
            request_id: slot, ..
        } = &mut self.close
        {
            *slot = Some(request_id);
        }
    }

    /// The queued core close failed: reopen editing (same draft, same session).
    pub fn abort_finalizing(&mut self) -> bool {
        if self.close.is_finalizing() {
            self.close = ClosePhase::Idle;
            return true;
        }
        false
    }

    /// An observed text edit or composition change cancels a waiting close.
    ///
    /// The signal already means "an edit happened"; it must cancel even when
    /// the buffer has returned to the committed text (composition cancelled,
    /// edit undone), otherwise a merged notification would restore the old
    /// close intent. Blink-only notifications never produce a signal.
    pub fn note_text_signal(&mut self) -> bool {
        self.cancel_waiting()
    }

    /// A failed core close unfreezes only when it belongs to the close request
    /// that is currently finalizing. Returns whether the editor must be
    /// unfrozen (and the draft restored).
    pub fn note_close_failed(&mut self, request_id: u64) -> bool {
        if self.close.finalizing_request() != Some(request_id) {
            return false;
        }
        self.abort_finalizing()
    }

    #[must_use]
    pub fn pending_save(&self) -> Option<PendingSave> {
        self.pending_save
    }

    /// Outstanding commands that belong to the current session generation.
    /// Old-session results release their own record without touching this.
    #[must_use]
    pub fn in_flight_current(&self) -> u32 {
        let count = self
            .in_flight
            .iter()
            .filter(|request| request.session_epoch == self.session_epoch)
            .count();
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    /// Records one accepted command with the identity it was accepted for.
    pub fn note_submitted(&mut self, request_id: u64) {
        self.in_flight.push(InFlightRequest {
            request_id,
            session_epoch: self.session_epoch,
            document_id: self.document_id.clone(),
        });
    }

    /// Routes one event in the order the editor uses: release this command's
    /// own count only on a matching identity, then check that the result still
    /// belongs to the current generation/document/request.
    pub fn route_event(&mut self, event: &BackendEvent) -> EventRoute {
        if !self.release_request(event) {
            return EventRoute::Unknown;
        }
        if self.accepts(event) {
            EventRoute::Current
        } else {
            EventRoute::Stale
        }
    }

    /// Releases the count of the command that produced this event, but only
    /// when the event carries that command's own registered identity
    /// (request id, session generation, and target document). A stale response
    /// therefore releases its old slot and leaves the new session's count
    /// untouched; an unknown event changes nothing.
    pub fn release_request(&mut self, event: &BackendEvent) -> bool {
        let Some(index) = self
            .in_flight
            .iter()
            .position(|request| request.request_id == event.request_id)
        else {
            return false;
        };
        let request = &self.in_flight[index];
        let same_target = match (&request.document_id, &event.document_id) {
            (Some(expected), Some(actual)) => expected == actual,
            (Some(_), None) | (None, _) => request.document_id.is_none(),
        };
        if request.session_epoch != event.session_epoch || !same_target {
            return false;
        }
        self.in_flight.swap_remove(index);
        true
    }

    /// Records one accepted save together with the viewport generation it saw.
    pub fn note_save_started(
        &mut self,
        request_id: u64,
        ticket: SaveTicket,
        target: (f64, f64, f64),
    ) {
        self.pending_save = Some(PendingSave {
            request_id,
            ticket,
            target,
            viewport_epoch: self.viewport.epoch(),
            session_epoch: self.session_epoch,
        });
    }

    /// Takes the pending save only when the result is its request. A late or
    /// foreign result leaves the current slot (and its ticket) untouched.
    pub fn take_save_result(&mut self, request_id: u64) -> Option<PendingSave> {
        let pending = self.pending_save?;
        if pending.request_id != request_id || pending.session_epoch != self.session_epoch {
            return None;
        }
        self.pending_save = None;
        Some(pending)
    }

    /// Whether one event belongs to the current session generation/request.
    ///
    /// * `Opened` must match the current `opening_request` and carry the next
    ///   session epoch; a matching document id alone is not enough.
    /// * `Closed` must match the finalizing request and the next epoch.
    /// * Everything else must stay in the current epoch and document.
    #[must_use]
    pub fn accepts(&self, event: &BackendEvent) -> bool {
        let next_epoch = Some(self.session_epoch.saturating_add(1));
        match &event.result {
            BackendResult::Opened { .. } => {
                self.opening_request == Some(event.request_id)
                    && event.resulting_epoch == next_epoch
            }
            BackendResult::Closed { .. } => {
                self.close.finalizing_request() == Some(event.request_id)
                    && event.resulting_epoch == next_epoch
            }
            _ => {
                event.session_epoch == self.session_epoch
                    && event
                        .document_id
                        .as_ref()
                        .is_none_or(|id| self.document_id.as_ref() == Some(id))
            }
        }
    }

    /// Takes the new session generation after an accepted `Opened`.
    pub fn note_opened(&mut self, epoch: u64, document_id: String) {
        self.session_epoch = epoch;
        self.document_id = Some(document_id);
        self.opening_request = None;
        self.close = ClosePhase::Idle;
        self.pending_save = None;
        self.prune_in_flight();
    }

    /// Takes the new session generation after an accepted `Closed`.
    pub fn note_closed(&mut self, epoch: u64) {
        self.session_epoch = epoch;
        self.document_id = None;
        self.opening_request = None;
        self.close = ClosePhase::Idle;
        self.pending_save = None;
        self.viewport.clear();
        self.prune_in_flight();
    }

    /// Drops records that can never be answered in the new generation. A
    /// command still queued from before the switch is rejected by the worker
    /// (its own generation is stale) and its result releases its own record.
    fn prune_in_flight(&mut self) {
        // Keep the previous generation's records so a result already in flight
        // during the switch still releases its own count (routing as `Stale`);
        // older generations can never report usefully.
        let floor = self.session_epoch.saturating_sub(1);
        self.in_flight
            .retain(|request| request.session_epoch >= floor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::scheduler::SaveScheduler;
    use crate::editor::model::SessionView;

    fn ticket(now: u64) -> SaveTicket {
        SaveScheduler::new().begin_save(now).expect("idle ticket")
    }

    fn open_document(flow: &mut EditorFlow, document_id: &str) {
        flow.begin_opening(1);
        flow.note_opened(1, document_id.to_owned());
        flow.viewport_mut().reset((0.0, 0.0, 1.0));
    }

    fn clean_gate(flow: &EditorFlow) -> CloseGate {
        CloseGate {
            requested: flow.close_phase().is_waiting(),
            in_flight: 0,
            needs_save: false,
            save_warning: false,
            viewport_dirty: flow.viewport().dirty(),
            draft_dirty: false,
            composing: false,
            model_dirty: false,
            model_busy: false,
            model_composing: false,
            model_warning: false,
        }
    }

    /// R1: a `Saved` result from before a wheel zoom must not clear the newer
    /// touch; the flush then submits zoom 2.0 instead of the stale 1.0.
    #[test]
    fn confirmed_save_keeps_a_newer_wheel_touch_and_flushes_zoom_2() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        // A save is in flight for the untouched viewport (zoom 1).
        let saved_target = flow.viewport().target((0.0, 0.0), 1.0);
        flow.note_save_started(7, ticket(0), saved_target);
        // The user zooms to 2.0 while the save is running.
        flow.viewport_mut().note_zoom(10);
        let pending = flow.take_save_result(7).expect("matching save");
        assert!(
            !flow
                .viewport_mut()
                .apply_save(pending.viewport_epoch, saved_target),
            "a stale save snapshot must not clear the newer touch"
        );
        assert!(flow.viewport().dirty(), "the newer touch is still pending");
        let flush = flow.viewport().target((0.0, 0.0), 2.0);
        assert_eq!(flush.2, 2.0, "flush must submit the on-screen zoom");
    }

    /// R1: `SavedWithUnknownDurability` goes through the same binding.
    #[test]
    fn unknown_durability_also_keeps_a_newer_touch() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        let saved_target = flow.viewport().target((0.0, 0.0), 1.0);
        flow.note_save_started(8, ticket(0), saved_target);
        flow.viewport_mut().note_pan(5); // pan while the save runs
        let pending = flow.take_save_result(8).expect("matching save");
        assert!(
            !flow
                .viewport_mut()
                .apply_save(pending.viewport_epoch, saved_target)
        );
        assert!(flow.viewport().dirty());
        let flush = flow.viewport().target((12.0, -4.0), 1.0);
        assert_eq!((flush.0, flush.1), (12.0, -4.0));
    }

    /// G10: continuous wheel/zoom touches must share one max-wait age. The
    /// 300 ms quiet merge can starve the save, so the 5000 ms checkpoint age
    /// starts at the first unconfirmed edit and is not reset per wheel tick.
    #[test]
    fn continuous_viewport_touches_share_one_checkpoint_age() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        for t in [0, 281, 562, 843, 1_124, 1_405] {
            flow.viewport_mut().note_zoom(t);
        }
        assert!(
            !flow.viewport().checkpoint_due(4_999, 5_000),
            "the age must be measured from the first touch, not the last one"
        );
        assert!(flow.viewport().checkpoint_due(5_000, 5_000));
    }

    /// A submitted `set_viewport` only moves data into the core revision; it
    /// is not a durable checkpoint, so the age survives until a save confirms.
    #[test]
    fn a_viewport_submit_does_not_clear_the_checkpoint_age() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.viewport_mut().note_zoom(0);
        flow.viewport_mut().note_submitted(3);
        assert!(flow.viewport_mut().apply_graph(3, (0.0, 0.0, 0.5)));
        assert!(
            flow.viewport().checkpoint_due(5_000, 5_000),
            "set_viewport is not persisted, so the checkpoint is still due"
        );
    }

    /// A checkpoint save re-anchors the age so a long gesture writes once per
    /// max wait; an adopted save clears it, and a newer touch keeps it.
    #[test]
    fn checkpoint_anchors_once_per_max_wait_and_only_a_save_clears_it() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.viewport_mut().note_zoom(0);
        assert!(flow.viewport().checkpoint_due(5_000, 5_000));
        flow.viewport_mut().note_checkpoint(5_000);
        assert!(!flow.viewport().checkpoint_due(9_999, 5_000));
        assert!(flow.viewport().checkpoint_due(10_000, 5_000));

        // A touch during the checkpoint save keeps the age intent.
        let submitted_epoch = flow.viewport().epoch();
        flow.note_save_started(9, ticket(5_000), (0.0, 0.0, 0.5));
        flow.viewport_mut().note_zoom(5_100);
        let pending = flow.take_save_result(9).expect("matching save");
        assert!(
            !flow
                .viewport_mut()
                .apply_save(pending.viewport_epoch, pending.target),
            "a save snapshot older than the newest touch must not clear it"
        );
        assert!(flow.viewport().checkpoint_due(10_100, 5_000));
        assert!(flow.viewport().dirty());

        // The next checkpoint sees the newer touch and, adopted, clears both
        // the dirty flag and the age.
        let epoch = flow.viewport().epoch();
        assert!(epoch > submitted_epoch);
        assert!(flow.viewport_mut().apply_save(epoch, (0.0, 0.0, 0.25)));
        assert!(!flow.viewport().dirty());
        assert!(!flow.viewport().checkpoint_due(60_000, 5_000));
    }

    /// R1: two `set_viewport` requests in flight; the older result must not
    /// move the base snapshot back to V1.
    #[test]
    fn older_viewport_result_does_not_rewind_a_newer_request() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.viewport_mut().note_pan(0);
        flow.viewport_mut().note_submitted(10);
        flow.viewport_mut().note_pan(1);
        flow.viewport_mut().note_submitted(11);

        assert!(!flow.viewport_mut().apply_graph(10, (5.0, 0.0, 1.0)));
        assert_eq!(flow.viewport().persisted, Some((0.0, 0.0, 1.0)));
        assert!(flow.viewport_mut().apply_graph(11, (9.0, 0.0, 1.0)));
        assert_eq!(flow.viewport().persisted, Some((9.0, 0.0, 1.0)));
    }

    /// R1: after the latest request's result, a further touch stays untouched
    /// by that (now older) result.
    #[test]
    fn a_viewport_result_does_not_clear_a_newer_touch() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.viewport_mut().note_pan(0);
        flow.viewport_mut().note_submitted(10);
        flow.viewport_mut().note_zoom(1);
        assert!(!flow.viewport_mut().apply_graph(10, (5.0, 0.0, 1.0)));
        assert!(flow.viewport().dirty());
        assert_eq!(flow.viewport().epoch(), 2);
    }

    /// R3: a save event from an earlier session generation (same document id
    /// reopened) is rejected and its request cannot take the new slot.
    #[test]
    fn late_save_from_previous_session_cannot_touch_the_new_slot() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.note_save_started(100, ticket(0), (0.0, 0.0, 1.0));
        // Close + reopen the same document: generation moves on.
        flow.begin_waiting();
        assert!(flow.begin_finalizing(false, false, false).is_ok());
        flow.confirm_finalizing(50);
        flow.note_closed(2);
        flow.begin_opening(60);
        flow.note_opened(3, String::from("doc"));
        flow.viewport_mut().reset((0.0, 0.0, 1.0));
        flow.note_save_started(101, ticket(1), (0.0, 0.0, 1.0));

        let stale_event = BackendEvent {
            request_id: 100,
            label: "保存",
            document_id: Some(String::from("doc")),
            session_epoch: 1,
            resulting_epoch: None,
            result: BackendResult::Saved {
                save: crate::editor::model::SaveView::Confirmed {
                    revision: 4,
                    needs_save: false,
                    save_warning: false,
                },
            },
        };
        assert!(!flow.accepts(&stale_event));
        assert!(
            flow.take_save_result(100).is_none(),
            "the old request must not take the current save slot"
        );
        assert!(flow.pending_save().is_some());
    }

    /// R3: `Opened` must match the current opening request, not just the doc id.
    #[test]
    fn opened_event_must_match_the_current_opening_request() {
        let mut flow = EditorFlow::default();
        assert!(flow.begin_opening(5));
        let event = |request_id: u64| BackendEvent {
            request_id,
            label: "打开",
            document_id: Some(String::from("doc")),
            session_epoch: 0,
            resulting_epoch: Some(1),
            result: BackendResult::Opened {
                document: crate::editor::model::DocumentView {
                    document_id: String::from("doc"),
                    name: String::from("画布"),
                    nodes: vec![],
                    connections: vec![],
                    viewport: crate::canvas::geometry::Viewport::new(
                        crate::canvas::geometry::Point::ZERO,
                        1.0,
                    ),
                    persisted_viewport: (0.0, 0.0, 1.0),
                    session: SessionView::default(),
                },
            },
        };
        assert!(!flow.accepts(&event(6)), "foreign request is not ours");
        assert!(flow.accepts(&event(5)));
    }

    /// R4: preedit notifies produce a composition-start signal; blink-only
    /// notifications (same edit counter) produce nothing.
    #[test]
    fn text_activity_filters_blink_and_reports_composition_start() {
        let mut activity = TextActivity::default();
        assert_eq!(activity.observe((0, false)), None, "initial state");
        assert_eq!(activity.observe((0, false)), None, "blink only");
        assert_eq!(
            activity.observe((1, true)),
            Some(TextSignal::CompositionStarted)
        );
        assert_eq!(activity.observe((2, true)), Some(TextSignal::Edited));
        assert_eq!(activity.observe((3, false)), Some(TextSignal::Edited));
        assert_eq!(activity.observe((3, false)), None, "blink after cancel");
    }

    /// R4 chain: close waits, a composition starts (preedit only), the old save
    /// confirms afterwards, and the window must stay open.
    #[test]
    fn composition_after_close_wait_cancels_it_even_when_the_old_save_confirms() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        let mut activity = TextActivity::default();
        let _ = activity.observe((0, false));

        // The user asks to close; the flush save is still running.
        flow.begin_waiting();
        flow.note_save_started(9, ticket(0), (0.0, 0.0, 1.0));
        // IME preedit: only `edits` changes and the entity notifies.
        assert_eq!(
            activity.observe((1, true)),
            Some(TextSignal::CompositionStarted)
        );
        assert!(
            flow.note_text_signal(),
            "a new composition cancels the waiting close"
        );
        // The old save confirms after the cancellation.
        assert!(flow.take_save_result(9).is_some());
        assert!(!flow.ready_to_finalize(clean_gate(&flow)));
        assert!(!flow.frozen(), "nothing was queued; editing stays live");
    }

    /// R2: finalizing freezes the editor; a matching failure restores Idle with
    /// the session and draft still present, and `Closed` only matches the
    /// queued request.
    #[test]
    fn finalizing_freezes_and_a_failed_close_restores_editing() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.begin_waiting();
        assert!(flow.ready_to_finalize(clean_gate(&flow)));
        assert!(flow.begin_finalizing(false, false, false).is_ok());
        assert!(flow.frozen(), "text input and mutable commands are frozen");
        flow.begin_waiting();
        assert!(
            flow.close_phase().is_finalizing(),
            "a frozen close is not reopened as waiting"
        );
        flow.confirm_finalizing(42);

        let closed = BackendEvent {
            request_id: 42,
            label: "关闭",
            document_id: Some(String::from("doc")),
            session_epoch: 1,
            resulting_epoch: Some(2),
            result: BackendResult::Closed {
                document_id: String::from("doc"),
            },
        };
        assert!(flow.accepts(&closed));
        assert!(flow.abort_finalizing());
        assert!(!flow.frozen());
        assert_eq!(flow.document_id(), Some("doc"), "session is still open");
        assert_eq!(flow.session_epoch(), 1);
        // The same Closed is no longer ours once finalizing was aborted.
        assert!(!flow.accepts(&closed));
    }

    /// R2: only the explicit discard or a clean gate may reach finalizing.
    #[test]
    fn finalizing_requires_the_gate_to_be_ready() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.begin_waiting();
        let dirty = CloseGate {
            viewport_dirty: true,
            ..clean_gate(&flow)
        };
        assert!(!flow.ready_to_finalize(dirty));
        let composing = CloseGate {
            composing: true,
            ..clean_gate(&flow)
        };
        assert!(!flow.ready_to_finalize(composing));
    }

    /// A canvas action or new draft cancels a waiting close; a stale save
    /// callback cannot revive it because only `begin_waiting` sets it.
    #[test]
    fn stale_save_callback_does_not_revive_a_cancelled_close() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.begin_waiting();
        assert!(flow.cancel_waiting());
        assert!(!flow.ready_to_finalize(clean_gate(&flow)));
        // A late save callback cannot re-enter Waiting: only the close path
        // calls `begin_waiting`, and the gate still sees Idle here.
        assert!(flow.take_save_result(77).is_none());
        assert!(!flow.ready_to_finalize(clean_gate(&flow)));
    }

    /// Epoch bookkeeping only advances on open/close.
    #[test]
    fn session_epoch_advances_on_open_and_close() {
        let mut flow = EditorFlow::default();
        assert_eq!(flow.session_epoch(), 0);
        open_document(&mut flow, "doc");
        assert_eq!(flow.session_epoch(), 1);
        assert_eq!(flow.document_id(), Some("doc"));
        flow.note_closed(2);
        assert_eq!(flow.session_epoch(), 2);
        assert_eq!(flow.document_id(), None);
        assert_eq!(flow.opening_request(), None);
    }

    fn failed_event(request_id: u64, epoch: u64) -> BackendEvent {
        BackendEvent {
            request_id,
            label: "平移画布",
            document_id: Some(String::from("doc")),
            session_epoch: epoch,
            resulting_epoch: None,
            result: BackendResult::Failed {
                code: String::from("STALE_SESSION"),
                message: String::from("会话已变化"),
            },
        }
    }

    /// R1: a count is released only for the registered request identity; a
    /// mismatching epoch or document leaves the slot alone.
    #[test]
    fn release_request_requires_the_registered_identity() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.note_submitted(7);
        assert_eq!(flow.in_flight_current(), 1);

        assert_eq!(
            flow.route_event(&failed_event(7, 0)),
            EventRoute::Unknown,
            "wrong generation must not release"
        );
        let mut wrong_document = failed_event(7, 1);
        wrong_document.document_id = Some(String::from("other"));
        assert_eq!(flow.route_event(&wrong_document), EventRoute::Unknown);
        assert_eq!(flow.in_flight_current(), 1, "count kept");

        assert_eq!(flow.route_event(&failed_event(7, 1)), EventRoute::Current);
        assert_eq!(flow.in_flight_current(), 0);
        assert_eq!(
            flow.route_event(&failed_event(7, 1)),
            EventRoute::Unknown,
            "released once"
        );
    }

    /// R1: a response from a closed generation is unknown to the new session
    /// and cannot decrement its count or clear its save slot.
    #[test]
    fn old_session_response_cannot_decrement_the_new_session_count() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.note_submitted(7);
        assert_eq!(flow.in_flight_current(), 1);

        // Close (generation 2) keeps the previous record so its late result can
        // release its own count; it is stale for the new session either way.
        flow.begin_waiting();
        assert!(flow.begin_finalizing(false, false, false).is_ok());
        flow.confirm_finalizing(50);
        flow.note_closed(2);
        flow.note_submitted(9);
        flow.note_save_started(9, ticket(0), (0.0, 0.0, 1.0));
        assert_eq!(flow.in_flight_current(), 1);

        // The old command's late failure carries its own old generation: its
        // record is released, but it routes as stale and leaves the new
        // session's count and save slot untouched.
        let stale = failed_event(7, 1);
        assert_eq!(flow.route_event(&stale), EventRoute::Stale);
        assert_eq!(
            flow.in_flight_current(),
            1,
            "the new session's count is untouched"
        );
        assert!(flow.pending_save().is_some(), "save slot untouched");
    }

    /// R2: only the finalizing close request may unfreeze the editor.
    #[test]
    fn close_failure_must_match_the_finalizing_request() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        flow.begin_waiting();
        assert!(flow.begin_finalizing(false, false, false).is_ok());
        flow.confirm_finalizing(42);

        assert!(
            !flow.note_close_failed(41),
            "a foreign close failure must not unfreeze"
        );
        assert!(flow.frozen());
        assert_eq!(flow.close_phase().finalizing_request(), Some(42));

        assert!(flow.note_close_failed(42));
        assert!(!flow.frozen());
        assert!(!flow.note_close_failed(42), "already unfrozen");
    }

    /// R2/discard: the explicit discard may drop a plain draft, but never a
    /// live composition; a plain close never drops a draft.
    #[test]
    fn discard_may_drop_a_plain_draft_but_never_a_composition() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");

        assert_eq!(
            flow.begin_finalizing(false, true, false),
            Err(FinalizeRefusal::DraftNotCommitted)
        );
        assert!(!flow.frozen(), "a refused close must not freeze");

        assert_eq!(
            flow.begin_finalizing(true, true, true),
            Err(FinalizeRefusal::Composing)
        );
        assert!(!flow.frozen());

        assert!(flow.begin_finalizing(true, true, false).is_ok());
        assert!(flow.frozen(), "discard with a plain draft finalizes");
        assert_eq!(
            flow.begin_finalizing(true, false, false),
            Err(FinalizeRefusal::AlreadyFinalizing)
        );
    }

    /// R4: once an edit was observed, the waiting close stays cancelled even
    /// after the text returns to the committed value (undo / composition
    /// cancel); blink-only notifications never cancel.
    #[test]
    fn edit_then_revert_still_cancels_the_waiting_close() {
        let mut flow = EditorFlow::default();
        open_document(&mut flow, "doc");
        let mut activity = TextActivity::default();
        let _ = activity.observe((0, false));

        flow.begin_waiting();
        assert_eq!(activity.observe((0, false)), None, "blink only");
        assert!(flow.close_phase().is_waiting(), "blink keeps the intent");

        // Type, then undo back to the committed text: edits +1 then +2 while
        // the buffer matches again.
        assert_eq!(activity.observe((1, false)), Some(TextSignal::Edited));
        assert!(flow.note_text_signal());
        assert!(!flow.close_phase().is_waiting());

        flow.begin_waiting();
        assert_eq!(activity.observe((2, false)), Some(TextSignal::Edited));
        assert!(flow.note_text_signal(), "revert is still an edit");
        assert!(!flow.close_phase().is_waiting());
        assert!(!flow.note_text_signal(), "no waiting intent left to cancel");
    }
}
