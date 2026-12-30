// SPDX-License-Identifier: GPL-3.0-or-later

//! Pure logic of the "hold to unload" gesture: one gesture at a time, no
//! dependency on the toolkit so that it can be tested with fake instants.

use std::time::{Duration, Instant};

/// How long the unload button must be held.
pub const HOLD_DURATION: Duration = Duration::from_millis(800);
/// How long a keyboard activation waits for its confirmation.
pub const CONFIRM_WINDOW: Duration = Duration::from_secs(3);

/// What the caller must do after an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    Unload(String),
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    /// The button is held down since `since`.
    Holding { since: Instant },
    /// The cursor left while held: the next release must do nothing.
    Aborted,
    /// The hold succeeded and the unload was requested; the button may still
    /// be physically held.
    Done,
    /// Keyboard activation waiting for a second one.
    Confirming { since: Instant },
}

#[derive(Debug, Default)]
pub struct HoldState {
    current: Option<(String, Phase)>,
}

impl HoldState {
    /// Mouse press on the unload button of `name`: replaces any state.
    pub fn press_down(&mut self, name: &str, now: Instant) {
        self.current = Some((name.to_string(), Phase::Holding { since: now }));
    }

    /// `on_press` of the button: mouse release inside the button, or the
    /// Enter key.
    pub fn activate(&mut self, name: &str, now: Instant) -> Outcome {
        let phase = match &self.current {
            Some((current, phase)) if current == name => Some(*phase),
            _ => None,
        };
        match phase {
            Some(Phase::Holding { since }) => {
                self.current = None;
                if now.saturating_duration_since(since) >= HOLD_DURATION {
                    Outcome::Unload(name.to_string())
                } else {
                    Outcome::Nothing
                }
            }
            Some(Phase::Aborted | Phase::Done) => {
                self.current = None;
                Outcome::Nothing
            }
            Some(Phase::Confirming { since })
                if now.saturating_duration_since(since) < CONFIRM_WINDOW =>
            {
                self.current = None;
                Outcome::Unload(name.to_string())
            }
            // Empty state, other name, expired confirmation: keyboard
            // activation.
            _ => {
                self.current = Some((name.to_string(), Phase::Confirming { since: now }));
                Outcome::Nothing
            }
        }
    }

    /// The cursor left the button.
    pub fn leave(&mut self) {
        match self.current {
            Some((_, Phase::Holding { .. })) => {
                if let Some((_, phase)) = &mut self.current {
                    *phase = Phase::Aborted;
                }
            }
            Some((_, Phase::Done | Phase::Aborted)) => self.current = None,
            _ => {}
        }
    }

    /// Animation tick.
    pub fn tick(&mut self, now: Instant) -> Outcome {
        match &mut self.current {
            Some((name, phase @ Phase::Holding { .. })) => {
                let Phase::Holding { since } = *phase else {
                    return Outcome::Nothing;
                };
                if now.saturating_duration_since(since) >= HOLD_DURATION {
                    *phase = Phase::Done;
                    Outcome::Unload(name.clone())
                } else {
                    Outcome::Nothing
                }
            }
            Some((_, Phase::Confirming { since })) => {
                if now.saturating_duration_since(*since) >= CONFIRM_WINDOW {
                    self.current = None;
                }
                Outcome::Nothing
            }
            _ => Outcome::Nothing,
        }
    }

    pub fn clear(&mut self) {
        self.current = None;
    }

    /// A "Load" click arrives: true when it must be ignored. After a
    /// successful hold the button is still pressed; once the row turns into
    /// "Load" at the same place, the release must not load the model.
    pub fn swallow_click(&mut self) -> bool {
        if matches!(self.current, Some((_, Phase::Done))) {
            self.current = None;
            true
        } else {
            false
        }
    }

    /// Progress of the hold of `name`, between 0.0 and 1.0 (Holding only).
    pub fn progress(&self, name: &str, now: Instant) -> Option<f32> {
        match &self.current {
            Some((current, Phase::Holding { since })) if current == name => {
                let elapsed = now.saturating_duration_since(*since);
                Some((elapsed.as_secs_f32() / HOLD_DURATION.as_secs_f32()).min(1.0))
            }
            _ => None,
        }
    }

    /// Whether `name` waits for its keyboard confirmation.
    pub fn is_confirming(&self, name: &str, now: Instant) -> bool {
        matches!(
            &self.current,
            Some((current, Phase::Confirming { since }))
                if current == name && now.saturating_duration_since(*since) < CONFIRM_WINDOW
        )
    }

    /// Holding or Confirming: the tick subscription is needed.
    pub fn needs_ticks(&self) -> bool {
        matches!(
            self.current,
            Some((_, Phase::Holding { .. } | Phase::Confirming { .. }))
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn press_then_tick_before_duration_does_nothing() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.press_down("a", t0);
        assert_eq!(s.tick(ms(t0, 799)), Outcome::Nothing);
        assert!(s.needs_ticks());
    }

    #[test]
    fn tick_at_duration_unloads_once() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.press_down("a", t0);
        assert_eq!(s.tick(ms(t0, 800)), Outcome::Unload("a".into()));
        assert_eq!(s.tick(ms(t0, 900)), Outcome::Nothing);
        assert!(!s.needs_ticks());
    }

    #[test]
    fn release_too_early_cancels() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.press_down("a", t0);
        assert_eq!(s.activate("a", ms(t0, 300)), Outcome::Nothing);
        assert!(!s.needs_ticks());
        assert_eq!(s.progress("a", ms(t0, 300)), None);
    }

    #[test]
    fn release_after_duration_before_tick_unloads() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.press_down("a", t0);
        assert_eq!(s.activate("a", ms(t0, 850)), Outcome::Unload("a".into()));
        assert!(!s.needs_ticks());
    }

    #[test]
    fn release_after_done_does_nothing() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.press_down("a", t0);
        assert_eq!(s.tick(ms(t0, 800)), Outcome::Unload("a".into()));
        assert_eq!(s.activate("a", ms(t0, 1000)), Outcome::Nothing);
        // The state is empty: no confirmation was started.
        assert!(!s.is_confirming("a", ms(t0, 1000)));
    }

    #[test]
    fn leave_aborts_then_release_does_nothing() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.press_down("a", t0);
        s.leave();
        assert!(!s.needs_ticks());
        assert_eq!(s.tick(ms(t0, 2000)), Outcome::Nothing);
        assert_eq!(s.activate("a", ms(t0, 2000)), Outcome::Nothing);
        assert!(!s.is_confirming("a", ms(t0, 2000)));
    }

    #[test]
    fn leave_after_done_or_aborted_clears() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.press_down("a", t0);
        s.tick(ms(t0, 800));
        s.leave();
        assert!(!s.swallow_click());
        s.press_down("a", t0);
        s.leave();
        s.leave();
        // Empty: an activation now starts a keyboard confirmation.
        assert_eq!(s.activate("a", t0), Outcome::Nothing);
        assert!(s.is_confirming("a", t0));
    }

    #[test]
    fn keyboard_needs_two_activations() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        assert_eq!(s.activate("a", t0), Outcome::Nothing);
        assert!(s.is_confirming("a", ms(t0, 100)));
        assert!(s.needs_ticks());
        assert_eq!(s.activate("a", ms(t0, 1000)), Outcome::Unload("a".into()));
        assert!(!s.is_confirming("a", ms(t0, 1000)));
    }

    #[test]
    fn confirmation_expires_on_tick() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.activate("a", t0);
        assert_eq!(s.tick(ms(t0, 2999)), Outcome::Nothing);
        assert!(s.needs_ticks());
        assert_eq!(s.tick(ms(t0, 3000)), Outcome::Nothing);
        assert!(!s.needs_ticks());
    }

    #[test]
    fn expired_confirmation_restarts_on_activate() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.activate("a", t0);
        assert!(!s.is_confirming("a", ms(t0, 3000)));
        assert_eq!(s.activate("a", ms(t0, 3500)), Outcome::Nothing);
        assert!(s.is_confirming("a", ms(t0, 3500)));
    }

    #[test]
    fn activating_another_name_restarts_confirmation() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.activate("a", t0);
        assert_eq!(s.activate("b", ms(t0, 100)), Outcome::Nothing);
        assert!(s.is_confirming("b", ms(t0, 100)));
        assert!(!s.is_confirming("a", ms(t0, 100)));
    }

    #[test]
    fn leave_keeps_confirmation() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.activate("a", t0);
        s.leave();
        assert!(s.is_confirming("a", ms(t0, 10)));
    }

    #[test]
    fn press_down_replaces_any_state() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.activate("a", t0);
        s.press_down("b", ms(t0, 10));
        assert!(!s.is_confirming("a", ms(t0, 10)));
        assert!(s.progress("b", ms(t0, 10)).is_some());
    }

    #[test]
    fn swallow_click_only_after_done() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        assert!(!s.swallow_click());
        s.press_down("a", t0);
        assert!(!s.swallow_click());
        s.tick(ms(t0, 800));
        assert!(s.swallow_click());
        assert!(!s.swallow_click());
    }

    #[test]
    fn progress_is_bounded_and_named() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        assert_eq!(s.progress("a", t0), None);
        s.press_down("a", t0);
        assert_eq!(s.progress("a", t0), Some(0.0));
        let half = s.progress("a", ms(t0, 400)).unwrap();
        assert!((half - 0.5).abs() < 1e-6);
        assert_eq!(s.progress("a", ms(t0, 5000)), Some(1.0));
        assert_eq!(s.progress("b", t0), None);
    }

    #[test]
    fn clear_empties_the_state() {
        let t0 = Instant::now();
        let mut s = HoldState::default();
        s.press_down("a", t0);
        s.clear();
        assert!(!s.needs_ticks());
        assert_eq!(s.progress("a", t0), None);
    }
}
