//! When the main loop takes from the shell runner (Stage 11c-1): at most
//! one take per frame, never in a frame of keys unless a take has waited
//! too long.
//!
//! - A runner wake in a frame that has handled no key and taken nothing
//!   is taken at once.
//! - Otherwise the take is due: the next frame takes it at its start if
//!   no input is waiting, so a key's frame does not also take output.
//! - A due take never waits more than [`RUN_DUE_MAX`]: with input queued
//!   without a pause, the frame takes it first and then the input.
//! - After a take that left output (a backlog), a take is due again.

use std::time::{Duration, Instant};

/// The longest a due take waits behind input.
pub const RUN_DUE_MAX: Duration = Duration::from_millis(16);

#[derive(Debug, Default)]
pub struct RunSchedule {
    /// Since when a take has been due.
    due: Option<Instant>,
    /// This frame took.
    took: bool,
}

impl RunSchedule {
    /// A take is due: the frame's wait should not block.
    pub fn is_due(&self) -> bool {
        self.due.is_some()
    }

    /// At a frame's start (`input_first`: a message is already in hand):
    /// whether to take now.
    pub fn begin(&mut self, now: Instant, input_first: bool) -> bool {
        self.took = false;
        self.due
            .is_some_and(|since| !input_first || now.duration_since(since) >= RUN_DUE_MAX)
    }

    /// A runner wake was received in this frame (`keys`: it has handled
    /// input events): whether to take now. If not, the take is due.
    pub fn woken(&mut self, now: Instant, keys: bool) -> bool {
        if self.took || keys {
            self.due.get_or_insert(now);
            false
        } else {
            true
        }
    }

    /// The frame took; `has_more`: the take left output behind.
    pub fn took(&mut self, now: Instant, has_more: bool) {
        self.took = true;
        self.due = has_more.then_some(now);
    }

    /// Whether this frame took.
    pub fn took_this_frame(&self) -> bool {
        self.took
    }
}

/// Whether the editor's deadline (`deadline`, due at `due_at`) fires in a
/// frame that began at `now`, and at which of the editor's times: once it
/// is due, unless the frame starts with a key (`input_first`), which fires
/// it itself as the trace replay does. A frame woken by anything else
/// fires it too: steady background messages (a compile's output, language
/// server traffic) must not hold it back until the next key (owner
/// audit).
pub fn deadline_due<T: Copy>(
    input_first: bool,
    deadline: Option<T>,
    due_at: Option<Instant>,
    now: Instant,
) -> Option<T> {
    if input_first {
        return None;
    }
    deadline.filter(|_| due_at.is_some_and(|d| d <= now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_a_due_deadline_fires_whatever_woke_the_loop() {
        let now = Instant::now();
        let past = Some(now - ms(1));
        let future = Some(now + ms(50));
        // A timeout, or a background message: due, so it fires.
        assert_eq!(deadline_due(false, Some(7), past, now), Some(7));
        // Not yet due, or no deadline: nothing.
        assert_eq!(deadline_due(false, Some(7), future, now), None);
        assert_eq!(deadline_due::<u8>(false, None, past, now), None);
        // A key first fires it itself.
        assert_eq!(deadline_due(true, Some(7), past, now), None);
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_wake_with_nothing_else_is_taken_at_once() {
        let mut s = RunSchedule::default();
        let t = Instant::now();
        assert!(!s.begin(t, true));
        assert!(s.woken(t, false));
        s.took(t, false);
        assert!(!s.is_due());
    }

    #[test]
    fn review_a_second_wake_in_a_frame_waits_for_the_next() {
        // The owner's reproducer: two wakes in one drain took twice the
        // per-frame budget in one frame.
        let mut s = RunSchedule::default();
        let t = Instant::now();
        s.begin(t, true);
        assert!(s.woken(t, false));
        s.took(t, false);
        assert!(!s.woken(t, false), "one take per frame");
        assert!(s.is_due());
        assert!(s.begin(t + ms(1), false), "the next frame takes it");
    }

    #[test]
    fn a_wake_in_a_frame_of_keys_waits_for_a_frame_without_input() {
        let mut s = RunSchedule::default();
        let t = Instant::now();
        s.begin(t, true);
        assert!(!s.woken(t, true));
        assert!(!s.begin(t + ms(1), true), "input first: keys go first");
        assert!(s.begin(t + ms(2), false));
    }

    #[test]
    fn review_a_due_take_waits_at_most_its_bound_behind_input() {
        // The owner's reproducer: with input queued without a gap, a
        // finished command waited 178 ms for the first pause.
        let mut s = RunSchedule::default();
        let t = Instant::now();
        s.begin(t, true);
        assert!(!s.woken(t, true));
        assert!(!s.begin(t + RUN_DUE_MAX - ms(1), true));
        assert!(s.begin(t + RUN_DUE_MAX, true), "taken despite input");
    }

    #[test]
    fn a_backlog_is_due_again_and_bounded_from_its_take() {
        let mut s = RunSchedule::default();
        let t = Instant::now();
        s.begin(t, false);
        assert!(s.woken(t, false));
        s.took(t, true);
        assert!(s.took_this_frame());
        assert!(s.is_due());
        assert!(!s.begin(t + ms(5), true));
        assert!(!s.took_this_frame(), "a new frame");
        assert!(s.begin(t + RUN_DUE_MAX, true));
    }
}
