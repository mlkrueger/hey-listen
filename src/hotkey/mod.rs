//! Hold-to-talk state machine (shared) plus per-OS key sources.
//!
//! Hold the key to record; release to transcribe. Pressing any other key while
//! holding cancels, so the key still works in shortcuts. Short taps are ignored.
//! Double-tap enters hands-free mode; tap again to finish.
//!
//! The hotkey is one key or several held together, written as key names joined
//! with `+` (`KEY_RIGHTALT`, `KEY_LEFTCTRL+KEY_LEFTALT`, `KEY_LEFTCTRL+KEY_SPACE`).

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{KeySource, label, list_keys, validate_key_name};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{KeySource, has_permission, label, list_keys, validate_key_name};

use std::time::{Duration, Instant};

pub const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(500);

/// A key event from the OS, already classified against the configured hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyInput {
    Hotkey { down: bool },
    OtherKeyDown,
}

/// Which keys of the hotkey are held. The hotkey is "down" while all of them are.
#[derive(Debug, Default)]
pub struct Combo {
    keys: Vec<(u16, bool)>,
    active: bool,
}

impl Combo {
    pub fn new(codes: &[u16]) -> Self {
        Self {
            keys: codes.iter().map(|&c| (c, false)).collect(),
            active: false,
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }

    /// Forget which keys are held (after events may have been missed).
    pub fn reset(&mut self) {
        self.keys.iter_mut().for_each(|k| k.1 = false);
        self.active = false;
    }

    /// Classify a key going down or up. Autorepeat must be filtered out before.
    pub fn handle(&mut self, code: u16, down: bool) -> Option<KeyInput> {
        let Some(key) = self.keys.iter_mut().find(|k| k.0 == code) else {
            return down.then_some(KeyInput::OtherKeyDown);
        };
        key.1 = down;
        let all = self.keys.iter().all(|k| k.1);
        if all != self.active {
            self.active = all;
            Some(KeyInput::Hotkey { down: all })
        } else {
            // One key of a longer combination; cancels nothing unless we are recording.
            (down && !all).then_some(KeyInput::OtherKeyDown)
        }
    }
}

/// Recording a new hotkey from what the user presses: either modifier keys alone
/// (taken when they are all released) or modifiers plus one other key (taken when
/// that key goes down). The cancel key on its own cancels.
#[derive(Debug)]
pub struct Capture {
    cancel: u16,
    held: Vec<u16>,
    seen: Vec<u16>,
    picked: Option<Option<Vec<u16>>>,
}

impl Capture {
    pub fn new(cancel: u16) -> Self {
        Self {
            cancel,
            held: vec![],
            seen: vec![],
            picked: None,
        }
    }

    /// Keys held right now, to show while recording.
    pub fn held(&self) -> &[u16] {
        &self.held
    }

    pub fn handle(&mut self, code: u16, down: bool, modifier: bool) {
        if !down {
            let was_held = self.held.contains(&code);
            self.held.retain(|&c| c != code);
            if was_held && self.picked.is_none() && self.held.is_empty() && !self.seen.is_empty() {
                self.picked = Some(Some(std::mem::take(&mut self.seen)));
            }
            return;
        }
        if self.held.contains(&code) {
            return;
        }
        if self.picked.is_none() {
            if modifier {
                self.seen.push(code);
            } else if code == self.cancel && self.held.is_empty() {
                self.picked = Some(None);
            } else {
                let mut keys = self.held.clone();
                keys.push(code);
                self.picked = Some(Some(keys));
            }
        }
        self.held.push(code);
    }

    /// The outcome, once every key is released again: the keys, or `None` if cancelled.
    pub fn finished(&self) -> Option<Option<&[u16]>> {
        match &self.picked {
            Some(picked) if self.held.is_empty() => Some(picked.as_deref()),
            _ => None,
        }
    }
}

/// What a hotkey recording is doing, for the settings window.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct CaptureStatus {
    /// Still waiting for keys.
    pub active: bool,
    /// Label of the keys held right now.
    pub held: String,
    /// The recorded hotkey (config name) and its label, when one was accepted.
    pub hotkey: Option<String>,
    pub label: Option<String>,
    /// Why the keys pressed can't be the hotkey.
    pub error: Option<String>,
}

/// Split a hotkey setting into its key names.
pub(crate) fn key_names(hotkey: &str) -> Vec<&str> {
    hotkey
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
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

    #[test]
    fn combo_is_down_while_every_key_is_held() {
        let mut c = Combo::new(&[1, 2]);
        assert_eq!(c.handle(1, true), Some(KeyInput::OtherKeyDown));
        assert_eq!(c.handle(2, true), Some(DOWN));
        assert!(c.active());
        assert_eq!(c.handle(9, true), Some(KeyInput::OtherKeyDown));
        assert_eq!(c.handle(9, false), None);
        assert_eq!(c.handle(1, false), Some(UP));
        assert_eq!(c.handle(2, false), None);
        assert_eq!(c.handle(2, true), Some(KeyInput::OtherKeyDown));
        assert_eq!(c.handle(1, true), Some(DOWN));
    }

    #[test]
    fn single_key_combo() {
        let mut c = Combo::new(&[7]);
        assert_eq!(c.handle(7, true), Some(DOWN));
        assert_eq!(c.handle(7, false), Some(UP));
        assert_eq!(c.handle(7, false), None);
    }

    #[test]
    fn capture_modifiers_alone_on_release() {
        let mut c = Capture::new(99);
        c.handle(1, true, true);
        c.handle(2, true, true);
        assert_eq!(c.held(), &[1, 2]);
        assert_eq!(c.finished(), None);
        c.handle(1, false, true);
        assert_eq!(c.finished(), None);
        c.handle(2, false, true);
        assert_eq!(c.finished(), Some(Some(&[1u16, 2][..])));
    }

    #[test]
    fn capture_modifier_plus_key_waits_for_release() {
        let mut c = Capture::new(99);
        c.handle(1, true, true);
        c.handle(40, true, false);
        assert_eq!(c.finished(), None);
        c.handle(2, true, true); // too late to join
        c.handle(40, false, false);
        c.handle(1, false, true);
        c.handle(2, false, true);
        assert_eq!(c.finished(), Some(Some(&[1u16, 40][..])));
    }

    #[test]
    fn capture_cancel_key() {
        let mut c = Capture::new(99);
        c.handle(99, true, false);
        assert_eq!(c.finished(), None);
        c.handle(99, false, false);
        assert_eq!(c.finished(), Some(None));
        // With a modifier it is a normal key.
        let mut c = Capture::new(99);
        c.handle(1, true, true);
        c.handle(99, true, false);
        c.handle(99, false, false);
        c.handle(1, false, true);
        assert_eq!(c.finished(), Some(Some(&[1u16, 99][..])));
    }

    #[test]
    fn capture_ignores_release_of_a_key_held_before() {
        let mut c = Capture::new(99);
        c.handle(5, false, true);
        assert_eq!(c.finished(), None);
    }

    #[test]
    fn key_names_split() {
        assert_eq!(key_names("KEY_A"), vec!["KEY_A"]);
        assert_eq!(
            key_names(" KEY_LEFTCTRL + KEY_A "),
            vec!["KEY_LEFTCTRL", "KEY_A"]
        );
        assert!(key_names("").is_empty());
    }
}
