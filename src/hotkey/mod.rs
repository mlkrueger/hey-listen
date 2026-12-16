//! Hold-to-talk state machine (shared) plus per-OS key sources.
//!
//! Hold the key to record; release to transcribe. Pressing any other key while
//! holding cancels, so the key still works in shortcuts. Short taps are ignored.
//! Double-tap enters hands-free mode; tap again to finish.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{KeySource, list_keys, parse_key as validate_key_name};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{HOTKEYS, KeySource, has_permission, list_keys, validate_key_name};

use std::time::{Duration, Instant};

pub const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(500);

/// A key event from the OS, already classified against the configured hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyInput {
    Hotkey { down: bool },
    OtherKeyDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Begin recording.
    Start,
    /// Stop recording and transcribe.
    Finish,
    /// Stop recording and discard.
    Cancel,
    /// Switched to hands-free mode (recording continues).
    Lock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Holding,
    Locked,
}

pub struct HoldToTalk {
    pub min_duration: Duration,
    state: State,
    pressed_at: Instant,
    last_tap: Option<Instant>,
    chord: bool,
}

impl HoldToTalk {
    pub fn new(min_duration: Duration) -> Self {
        Self {
            min_duration,
            state: State::Idle,
            pressed_at: Instant::now(),
            last_tap: None,
            chord: false,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn handle(&mut self, input: KeyInput, now: Instant) -> Vec<Action> {
        match input {
            KeyInput::Hotkey { down: true } => self.hotkey_down(now),
            KeyInput::Hotkey { down: false } => self.hotkey_up(now),
            KeyInput::OtherKeyDown => self.other_key(),
        }
    }

    /// How long hands-free mode has been on, if it is.
    pub fn locked_for(&self, now: Instant) -> Option<Duration> {
        (self.state == State::Locked).then(|| now.duration_since(self.pressed_at))
    }

    /// End whatever recording is in progress and transcribe it, without a key press
    /// (the hands-free timeout, or "Stop" in the menu).
    pub fn finish_now(&mut self) -> Vec<Action> {
        match self.state {
            State::Idle => vec![],
            State::Holding | State::Locked => {
                self.state = State::Idle;
                self.chord = true; // if the key is still held, its release does nothing
                vec![Action::Finish]
            }
        }
    }

    fn hotkey_down(&mut self, now: Instant) -> Vec<Action> {
        match self.state {
            State::Locked => {
                self.state = State::Idle;
                vec![Action::Finish]
            }
            State::Idle => {
                if self
                    .last_tap
                    .is_some_and(|t| now.duration_since(t) < DOUBLE_TAP_WINDOW)
                {
                    self.state = State::Locked;
                    self.last_tap = None;
                    self.pressed_at = now;
                    vec![Action::Start, Action::Lock]
                } else {
                    self.state = State::Holding;
                    self.pressed_at = now;
                    self.chord = false;
                    vec![Action::Start]
                }
            }
            State::Holding => vec![], // autorepeat or a duplicate event
        }
    }

    fn hotkey_up(&mut self, now: Instant) -> Vec<Action> {
        if self.state != State::Holding {
            return vec![];
        }
        self.state = State::Idle;
        let held = now.duration_since(self.pressed_at);
        if self.chord {
            vec![] // already cancelled when the other key went down
        } else if held < self.min_duration {
            tracing::info!(
                "held {:.2}s < min_duration: treated as tap",
                held.as_secs_f32()
            );
            self.last_tap = Some(now);
            vec![Action::Cancel]
        } else {
            vec![Action::Finish]
        }
    }

    fn other_key(&mut self) -> Vec<Action> {
        if self.state == State::Holding && !self.chord {
            tracing::info!("other key pressed while holding: cancelled (chord)");
            self.chord = true;
            vec![Action::Cancel]
        } else {
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    const DOWN: KeyInput = KeyInput::Hotkey { down: true };
    const UP: KeyInput = KeyInput::Hotkey { down: false };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn hold_then_release_finishes() {
        let t = Instant::now();
        let mut h = HoldToTalk::new(ms(350));
        assert_eq!(h.handle(DOWN, t), vec![Start]);
        assert_eq!(h.state(), State::Holding);
        assert_eq!(h.handle(UP, t + ms(800)), vec![Finish]);
        assert_eq!(h.state(), State::Idle);
    }

    #[test]
    fn chord_cancels_once() {
        let t = Instant::now();
        let mut h = HoldToTalk::new(ms(350));
        h.handle(DOWN, t);
        assert_eq!(h.handle(KeyInput::OtherKeyDown, t + ms(100)), vec![Cancel]);
        assert_eq!(h.handle(KeyInput::OtherKeyDown, t + ms(150)), vec![]);
        assert_eq!(h.handle(UP, t + ms(900)), vec![]);
    }

    #[test]
    fn short_tap_is_discarded() {
        let t = Instant::now();
        let mut h = HoldToTalk::new(ms(350));
        h.handle(DOWN, t);
        assert_eq!(h.handle(UP, t + ms(100)), vec![Cancel]);
    }

    #[test]
    fn double_tap_locks_and_next_tap_finishes() {
        let t = Instant::now();
        let mut h = HoldToTalk::new(ms(350));
        h.handle(DOWN, t);
        h.handle(UP, t + ms(80));
        assert_eq!(h.handle(DOWN, t + ms(250)), vec![Start, Lock]);
        assert_eq!(h.state(), State::Locked);
        assert_eq!(h.handle(UP, t + ms(300)), vec![]);
        assert_eq!(h.handle(KeyInput::OtherKeyDown, t + ms(2000)), vec![]); // typing doesn't cancel
        assert_eq!(h.handle(DOWN, t + ms(5000)), vec![Finish]);
        assert_eq!(h.handle(UP, t + ms(5050)), vec![]);
        assert_eq!(h.state(), State::Idle);
    }

    #[test]
    fn finish_now_ends_hands_free() {
        let t = Instant::now();
        let mut h = HoldToTalk::new(ms(350));
        assert_eq!(h.finish_now(), vec![]);
        h.handle(DOWN, t);
        h.handle(UP, t + ms(80));
        h.handle(DOWN, t + ms(250));
        h.handle(UP, t + ms(300));
        assert_eq!(h.locked_for(t + ms(1250)), Some(ms(1000)));
        assert_eq!(h.finish_now(), vec![Finish]);
        assert_eq!(h.state(), State::Idle);
        assert_eq!(h.locked_for(t + ms(2000)), None);
    }

    #[test]
    fn slow_second_tap_is_a_new_hold() {
        let t = Instant::now();
        let mut h = HoldToTalk::new(ms(350));
        h.handle(DOWN, t);
        h.handle(UP, t + ms(80));
        assert_eq!(h.handle(DOWN, t + ms(1000)), vec![Start]);
        assert_eq!(h.state(), State::Holding);
    }

    #[test]
    fn repeated_down_while_holding_is_ignored() {
        let t = Instant::now();
        let mut h = HoldToTalk::new(ms(350));
        h.handle(DOWN, t);
        assert_eq!(h.handle(DOWN, t + ms(30)), vec![]);
    }
}
