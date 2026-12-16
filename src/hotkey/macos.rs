//! macOS key source: a CGEventTap on the whole login session.
//! Needs the Input Monitoring permission (System Settings > Privacy & Security).
//!
//! Modifier keys arrive as `flagsChanged` events carrying the keycode of the key
//! that changed. Whether it went down or up is read from the left/right-specific
//! bits in the event flags.
//!
//! A hotkey made of modifiers only is watched with a listen-only tap. One that
//! includes another key (Control+Space) uses an active tap, so that key can be kept
//! from also reaching the app in front; that needs the Accessibility permission,
//! which pasting needs anyway.

#![allow(non_upper_case_globals)] // CoreGraphics constant names

use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use crossbeam_channel::Sender;

use super::{Capture, CaptureStatus, Combo, KeyInput, key_names};
use crate::macos_sys::*;

/// Config name, macOS virtual keycode, the flag bit set while the key is held, and
/// the name shown to the user. Names match the Linux (evdev) ones so a config works
/// on both. The order is the order they are written in.
const MODIFIERS: &[(&str, u16, u64, &str)] = &[
    ("KEY_FN", 63, kCGEventFlagMaskSecondaryFn, "Fn"),
    ("KEY_LEFTCTRL", 59, 0x01, "Control"),
    ("KEY_RIGHTCTRL", 62, 0x2000, "Right Control"),
    ("KEY_LEFTALT", 58, 0x20, "Option"),
    ("KEY_RIGHTALT", 61, 0x40, "Right Option"),
    ("KEY_LEFTSHIFT", 56, 0x02, "Shift"),
    ("KEY_RIGHTSHIFT", 60, 0x04, "Right Shift"),
    ("KEY_LEFTMETA", 55, 0x08, "Command"),
    ("KEY_RIGHTMETA", 54, 0x10, "Right Command"),
];

/// Other keys a hotkey may include: config name, virtual keycode, shown name.
const KEYS: &[(&str, u16, &str)] = &[
    ("KEY_A", 0, "A"),
    ("KEY_B", 11, "B"),
    ("KEY_C", 8, "C"),
    ("KEY_D", 2, "D"),
    ("KEY_E", 14, "E"),
    ("KEY_F", 3, "F"),
    ("KEY_G", 5, "G"),
    ("KEY_H", 4, "H"),
    ("KEY_I", 34, "I"),
    ("KEY_J", 38, "J"),
    ("KEY_K", 40, "K"),
    ("KEY_L", 37, "L"),
    ("KEY_M", 46, "M"),
    ("KEY_N", 45, "N"),
    ("KEY_O", 31, "O"),
    ("KEY_P", 35, "P"),
    ("KEY_Q", 12, "Q"),
    ("KEY_R", 15, "R"),
    ("KEY_S", 1, "S"),
    ("KEY_T", 17, "T"),
    ("KEY_U", 32, "U"),
    ("KEY_V", 9, "V"),
    ("KEY_W", 13, "W"),
    ("KEY_X", 7, "X"),
    ("KEY_Y", 16, "Y"),
    ("KEY_Z", 6, "Z"),
    ("KEY_1", 18, "1"),
    ("KEY_2", 19, "2"),
    ("KEY_3", 20, "3"),
    ("KEY_4", 21, "4"),
    ("KEY_5", 23, "5"),
    ("KEY_6", 22, "6"),
    ("KEY_7", 26, "7"),
    ("KEY_8", 28, "8"),
    ("KEY_9", 25, "9"),
    ("KEY_0", 29, "0"),
    ("KEY_F1", 122, "F1"),
    ("KEY_F2", 120, "F2"),
    ("KEY_F3", 99, "F3"),
    ("KEY_F4", 118, "F4"),
    ("KEY_F5", 96, "F5"),
    ("KEY_F6", 97, "F6"),
    ("KEY_F7", 98, "F7"),
    ("KEY_F8", 100, "F8"),
    ("KEY_F9", 101, "F9"),
    ("KEY_F10", 109, "F10"),
    ("KEY_F11", 103, "F11"),
    ("KEY_F12", 111, "F12"),
    ("KEY_F13", 105, "F13"),
    ("KEY_F14", 107, "F14"),
    ("KEY_F15", 113, "F15"),
    ("KEY_F16", 106, "F16"),
    ("KEY_F17", 64, "F17"),
    ("KEY_F18", 79, "F18"),
    ("KEY_F19", 80, "F19"),
    ("KEY_F20", 90, "F20"),
    ("KEY_SPACE", 49, "Space"),
    ("KEY_TAB", 48, "Tab"),
    ("KEY_ENTER", 36, "Return"),
    ("KEY_ESC", 53, "Escape"),
    ("KEY_BACKSPACE", 51, "Delete"),
    ("KEY_GRAVE", 50, "`"),
    ("KEY_MINUS", 27, "-"),
    ("KEY_EQUAL", 24, "="),
    ("KEY_LEFTBRACE", 33, "["),
    ("KEY_RIGHTBRACE", 30, "]"),
    ("KEY_BACKSLASH", 42, "\\"),
    ("KEY_SEMICOLON", 41, ";"),
    ("KEY_APOSTROPHE", 39, "'"),
    ("KEY_COMMA", 43, ","),
    ("KEY_DOT", 47, "."),
    ("KEY_SLASH", 44, "/"),
    ("KEY_LEFT", 123, "←"),
    ("KEY_RIGHT", 124, "→"),
    ("KEY_DOWN", 125, "↓"),
    ("KEY_UP", 126, "↑"),
];

const ESCAPE: u16 = 53;
const SHIFTS: [u16; 2] = [56, 60];

fn is_modifier(code: u16) -> bool {
    MODIFIERS.iter().any(|m| m.1 == code)
}

fn is_function_key(code: u16) -> bool {
    KEYS.iter()
        .any(|k| k.1 == code && k.0.starts_with("KEY_F") && k.0.len() > 5)
}

/// A hotkey as keycodes: the modifiers, and the one other key if it has one.
#[derive(Debug, PartialEq, Eq)]
struct Hotkey {
    codes: Vec<u16>,
    main: Option<u16>,
}

/// Check a set of keycodes and put it in the standard order.
fn hotkey_from_codes(codes: &[u16]) -> Result<Hotkey> {
    let mods: Vec<u16> = MODIFIERS
        .iter()
        .map(|m| m.1)
        .filter(|c| codes.contains(c))
        .collect();
    let others: Vec<u16> = codes.iter().copied().filter(|&c| !is_modifier(c)).collect();
    if others.iter().any(|c| !KEYS.iter().any(|k| k.1 == *c)) {
        bail!("That key can't be used in the hotkey.");
    }
    if others.len() > 1 {
        bail!("Use modifier keys and at most one other key.");
    }
    let main = others.first().copied();
    match main {
        None if mods.is_empty() => bail!("The hotkey needs at least one key."),
        None if mods.iter().all(|c| SHIFTS.contains(c)) => {
            bail!("Shift on its own can't be the hotkey. Add another key.")
        }
        Some(key) if !is_function_key(key) && mods.iter().all(|c| SHIFTS.contains(c)) => {
            bail!("Hold Control, Option, Command or Fn with that key.")
        }
        _ => {}
    }
    let mut codes = mods;
    codes.extend(main);
    Ok(Hotkey { codes, main })
}

fn parse(hotkey: &str) -> Result<Hotkey> {
    let mut codes = Vec::new();
    for name in key_names(hotkey) {
        let code = MODIFIERS
            .iter()
            .find(|m| m.0 == name)
            .map(|m| m.1)
            .or_else(|| KEYS.iter().find(|k| k.0 == name).map(|k| k.1))
            .ok_or_else(|| anyhow!("unknown key {name:?} in hotkey {hotkey:?}"))?;
        if codes.contains(&code) {
            bail!("{name} is in hotkey {hotkey:?} twice");
        }
        codes.push(code);
    }
    hotkey_from_codes(&codes).map_err(|e| anyhow!("hotkey {hotkey:?}: {e}"))
}

fn code_name(code: u16) -> (&'static str, &'static str) {
    MODIFIERS
        .iter()
        .find(|m| m.1 == code)
        .map(|m| (m.0, m.3))
        .or_else(|| KEYS.iter().find(|k| k.1 == code).map(|k| (k.0, k.2)))
        .unwrap_or(("?", "?"))
}

fn config_name(codes: &[u16]) -> String {
    let names: Vec<_> = codes.iter().map(|&c| code_name(c).0).collect();
    names.join("+")
}

fn label_codes(codes: &[u16]) -> String {
    let names: Vec<_> = codes.iter().map(|&c| code_name(c).1).collect();
    names.join(" + ")
}

pub fn validate_key_name(name: &str) -> Result<()> {
    parse(name).map(|_| ())
}

/// "KEY_LEFTCTRL+KEY_SPACE" -> "Control + Space".
pub fn label(hotkey: &str) -> String {
    match parse(hotkey) {
        Ok(h) => label_codes(&h.codes),
        Err(_) => hotkey.to_owned(),
    }
}

/// For a `flagsChanged` event: is the modifier with this keycode now down?
/// `None` for keys we don't know (e.g. Caps Lock).
fn modifier_down(code: u16, flags: u64) -> Option<bool> {
    MODIFIERS
        .iter()
        .find(|m| m.1 == code)
        .map(|m| flags & m.2 != 0)
}

struct RawKey {
    code: u16,
    down: bool,
    repeat: bool,
}

/// Called for every key event; returns whether to keep it from other apps
/// (only honoured by an active tap).
type Handler = Box<dyn Fn(RawKey) -> bool + Send + Sync>;

struct TapContext {
    handler: Handler,
    tap: AtomicPtr<c_void>,
}

extern "C" fn tap_callback(
    _proxy: *mut c_void,
    event_type: u32,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef {
    // Safety: `user_info` is the leaked `TapContext` passed to CGEventTapCreate.
    let ctx = unsafe { &*(user_info as *const TapContext) };
    let mut swallow = false;
    match event_type {
        // macOS turns a tap off if a callback is slow or on some user input; turn it back on.
        kCGEventTapDisabledByTimeout | kCGEventTapDisabledByUserInput => {
            tracing::warn!("event tap was disabled by the system; re-enabling");
            unsafe { CGEventTapEnable(ctx.tap.load(Ordering::Relaxed), true) };
        }
        kCGEventKeyDown | kCGEventKeyUp => unsafe {
            let ours =
                CGEventGetIntegerValueField(event, kCGEventSourceUserData) == SYNTHETIC_EVENT_TAG;
            if !ours {
                swallow = (ctx.handler)(RawKey {
                    code: CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode) as u16,
                    down: event_type == kCGEventKeyDown,
                    repeat: CGEventGetIntegerValueField(event, kCGKeyboardEventAutorepeat) != 0,
                });
            }
        },
        kCGEventFlagsChanged => unsafe {
            let code = CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode) as u16;
            if let Some(down) = modifier_down(code, CGEventGetFlags(event)) {
                (ctx.handler)(RawKey {
                    code,
                    down,
                    repeat: false,
                });
            }
        },
        _ => {}
    }
    if swallow { std::ptr::null_mut() } else { event }
}

pub fn has_permission() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

fn create_tap(ctx: &'static TapContext, active: bool) -> CFMachPortRef {
    let mask = (1u64 << kCGEventKeyDown) | (1u64 << kCGEventKeyUp) | (1u64 << kCGEventFlagsChanged);
    let option = if active {
        kCGEventTapOptionDefault
    } else {
        kCGEventTapOptionListenOnly
    };
    unsafe {
        CGEventTapCreate(
            kCGSessionEventTap,
            kCGHeadInsertEventTap,
            option,
            mask,
            tap_callback,
            ctx as *const TapContext as *mut c_void,
        )
    }
}

/// Run a tap on this thread forever, waiting for the permission first if needed.
/// `want_active` says whether the tap should be able to keep keys from other apps;
/// it is asked about once a second and the tap is rebuilt when the answer changes.
fn run_tap(handler: Handler, want_active: impl Fn() -> bool) {
    let ctx: &'static TapContext = Box::leak(Box::new(TapContext {
        handler,
        tap: AtomicPtr::new(std::ptr::null_mut()),
    }));
    let mut asked = false;
    while !has_permission() {
        if !asked {
            asked = true;
            // Shows the system prompt once and adds this app to the Input Monitoring list.
            unsafe { CGRequestListenEventAccess() };
            tracing::error!(
                "the hotkey needs the Input Monitoring permission: System Settings > \
                 Privacy & Security > Input Monitoring, enable this app (or the terminal \
                 it runs in). Waiting; restart hey-listen if it doesn't pick the change up."
            );
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    loop {
        let active = want_active();
        let mut tap = create_tap(ctx, active);
        if tap.is_null() && active {
            tracing::warn!("could not create an active event tap; listening only");
            tap = create_tap(ctx, false);
        }
        if tap.is_null() {
            tracing::error!("could not create the keyboard event tap; retrying");
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        ctx.tap.store(tap, Ordering::Relaxed);
        unsafe {
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            tracing::info!(
                "listening for keys (event tap{})",
                if active { ", active" } else { "" }
            );
            while want_active() == active {
                CFRunLoopRunInMode(kCFRunLoopDefaultMode, 1.0, false);
            }
            CGEventTapEnable(tap, false);
            CFRunLoopRemoveSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
            CFMachPortInvalidate(tap);
            CFRelease(source);
            CFRelease(tap);
        }
    }
}

struct Shared {
    combo: Combo,
    /// The non-modifier key of the hotkey, if it has one.
    main: Option<u16>,
    /// The main key went down as part of the hotkey and is being kept from other
    /// apps until it comes up again.
    swallowing: bool,
    capture: Option<Capture>,
}

impl Shared {
    fn set(&mut self, hotkey: Hotkey) {
        self.combo = Combo::new(&hotkey.codes);
        self.main = hotkey.main;
        self.swallowing = false;
    }

    /// Returns what to tell the pipeline and whether to swallow the event.
    fn on_key(&mut self, key: RawKey) -> (Option<KeyInput>, bool) {
        if let Some(capture) = &mut self.capture {
            if !key.repeat {
                capture.handle(key.code, key.down, is_modifier(key.code));
            }
            return (None, false);
        }
        let is_main = self.main == Some(key.code);
        if key.repeat {
            return (None, is_main && self.swallowing);
        }
        let input = self.combo.handle(key.code, key.down);
        let swallow = if !is_main {
            false
        } else if key.down {
            self.swallowing |= self.combo.active();
            self.swallowing
        } else {
            std::mem::take(&mut self.swallowing)
        };
        (input, swallow)
    }
}

/// Watches every keyboard and sends classified events. The hotkey can be changed
/// at runtime with `set_hotkey`, and a new one recorded with `begin_capture`.
pub struct KeySource {
    shared: Arc<Mutex<Shared>>,
}

impl KeySource {
    pub fn new(hotkey: &str) -> Result<Self> {
        let mut shared = Shared {
            combo: Combo::default(),
            main: None,
            swallowing: false,
            capture: None,
        };
        shared.set(parse(hotkey)?);
        Ok(Self {
            shared: Arc::new(Mutex::new(shared)),
        })
    }

    pub fn set_hotkey(&self, name: &str) -> Result<()> {
        self.shared.lock().unwrap().set(parse(name)?);
        Ok(())
    }

    pub fn spawn(&self, tx: Sender<KeyInput>) {
        let shared = self.shared.clone();
        let mode = self.shared.clone();
        std::thread::Builder::new()
            .name("event-tap".into())
            .spawn(move || {
                run_tap(
                    Box::new(move |key| {
                        tracing::debug!(
                            "keycode {} {}",
                            key.code,
                            if key.down { "down" } else { "up" }
                        );
                        let (input, swallow) = shared.lock().unwrap().on_key(key);
                        if let Some(input) = input {
                            let _ = tx.send(input);
                        }
                        swallow
                    }),
                    move || mode.lock().unwrap().main.is_some() && crate::output::has_permission(),
                )
            })
            .expect("spawning the event tap thread");
    }

    /// Start recording a new hotkey. Until it ends, key presses don't dictate.
    pub fn begin_capture(&self) -> Result<()> {
        if !has_permission() {
            bail!("Recording a hotkey needs the Input Monitoring permission.");
        }
        self.shared.lock().unwrap().capture = Some(Capture::new(ESCAPE));
        Ok(())
    }

    pub fn end_capture(&self) {
        let mut shared = self.shared.lock().unwrap();
        shared.capture = None;
        shared.combo.reset();
        shared.swallowing = false;
    }

    /// Poll a recording. Once it reports a hotkey (or stops being active), it is over.
    pub fn capture_status(&self) -> CaptureStatus {
        let mut shared = self.shared.lock().unwrap();
        let Some(capture) = &shared.capture else {
            return CaptureStatus::default();
        };
        let Some(outcome) = capture.finished() else {
            return CaptureStatus {
                active: true,
                held: label_codes(capture.held()),
                ..Default::default()
            };
        };
        let status = match outcome.map(hotkey_from_codes) {
            None => CaptureStatus::default(), // cancelled
            Some(Ok(hotkey)) => CaptureStatus {
                hotkey: Some(config_name(&hotkey.codes)),
                label: Some(label_codes(&hotkey.codes)),
                ..Default::default()
            },
            Some(Err(e)) => {
                // Not usable: say why and keep recording.
                shared.capture = Some(Capture::new(ESCAPE));
                return CaptureStatus {
                    active: true,
                    error: Some(e.to_string()),
                    ..Default::default()
                };
            }
        };
        drop(shared);
        self.end_capture();
        status
    }
}

/// Print the name of each key pressed, to help choose a hotkey.
pub fn list_keys() -> Result<()> {
    println!("Press keys (Ctrl+C to quit). Join names with + for a combination.");
    run_tap(
        Box::new(|key| {
            if key.down && !key.repeat {
                match code_name(key.code) {
                    ("?", _) => println!("keycode {} (not usable in a hotkey)", key.code),
                    (name, _) => println!("{name}"),
                }
            }
            false
        }),
        || false,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_names() {
        assert_eq!(parse("KEY_RIGHTALT").unwrap().codes, vec![61]);
        assert_eq!(parse("KEY_FN").unwrap().codes, vec![63]);
        assert!(parse("KEY_LEFTSHIFT").is_err());
        assert!(parse("KEY_BOGUS").is_err());
        assert!(parse("").is_err());
        assert!(parse("KEY_A").is_err());
        assert!(parse("KEY_LEFTSHIFT+KEY_A").is_err());
        assert!(parse("KEY_LEFTCTRL+KEY_A+KEY_B").is_err());
        assert!(parse("KEY_LEFTCTRL+KEY_LEFTCTRL").is_err());
        assert_eq!(parse("KEY_F5").unwrap().main, Some(96));
        assert_eq!(parse("KEY_F19").unwrap().codes, vec![80]);
        // Written in any order, stored in the standard one.
        let h = parse("KEY_SPACE + KEY_LEFTALT + KEY_LEFTCTRL").unwrap();
        assert_eq!(h.codes, vec![59, 58, 49]);
        assert_eq!(h.main, Some(49));
        assert_eq!(config_name(&h.codes), "KEY_LEFTCTRL+KEY_LEFTALT+KEY_SPACE");
    }

    #[test]
    fn labels() {
        assert_eq!(label("KEY_RIGHTALT"), "Right Option");
        assert_eq!(label("KEY_LEFTCTRL+KEY_LEFTALT"), "Control + Option");
        assert_eq!(label("KEY_FN+KEY_SPACE"), "Fn + Space");
        assert_eq!(label("KEY_BOGUS"), "KEY_BOGUS");
    }

    #[test]
    fn key_tables_have_no_duplicates() {
        let mut codes: Vec<u16> = MODIFIERS.iter().map(|m| m.1).collect();
        codes.extend(KEYS.iter().map(|k| k.1));
        let n = codes.len();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), n);
    }

    fn key(code: u16, down: bool) -> RawKey {
        RawKey {
            code,
            down,
            repeat: false,
        }
    }

    fn shared(hotkey: &str) -> Shared {
        let mut s = Shared {
            combo: Combo::default(),
            main: None,
            swallowing: false,
            capture: None,
        };
        s.set(parse(hotkey).unwrap());
        s
    }

    #[test]
    fn main_key_is_swallowed_only_as_part_of_the_hotkey() {
        let mut s = shared("KEY_LEFTCTRL+KEY_SPACE");
        // Space on its own is typed as usual.
        assert_eq!(
            s.on_key(key(49, true)),
            (Some(KeyInput::OtherKeyDown), false)
        );
        assert_eq!(s.on_key(key(49, false)), (None, false));
        // Control+Space is the hotkey and stays with us, repeats and release included.
        s.on_key(key(59, true));
        assert_eq!(
            s.on_key(key(49, true)),
            (Some(KeyInput::Hotkey { down: true }), true)
        );
        let repeat = RawKey {
            code: 49,
            down: true,
            repeat: true,
        };
        assert_eq!(s.on_key(repeat), (None, true));
        assert_eq!(
            s.on_key(key(59, false)),
            (Some(KeyInput::Hotkey { down: false }), false)
        );
        assert_eq!(s.on_key(key(49, false)), (None, true));
        assert_eq!(
            s.on_key(key(49, true)),
            (Some(KeyInput::OtherKeyDown), false)
        );
    }

    #[test]
    fn capture_holds_back_dictation() {
        let mut s = shared("KEY_RIGHTALT");
        s.capture = Some(Capture::new(ESCAPE));
        assert_eq!(s.on_key(key(61, true)), (None, false));
        assert_eq!(s.on_key(key(61, false)), (None, false));
        let done = s.capture.as_ref().unwrap().finished();
        assert_eq!(done, Some(Some(&[61u16][..])));
    }

    #[test]
    fn modifier_state_uses_the_side_specific_bit() {
        // Right Option down: generic Alternate bit + right-option bit.
        assert_eq!(
            modifier_down(61, kCGEventFlagMaskAlternate | 0x40),
            Some(true)
        );
        // Right Option released while Left Option is still held.
        assert_eq!(
            modifier_down(61, kCGEventFlagMaskAlternate | 0x20),
            Some(false)
        );
        assert_eq!(modifier_down(63, kCGEventFlagMaskSecondaryFn), Some(true));
        assert_eq!(modifier_down(63, 0), Some(false));
        assert_eq!(modifier_down(57, 0x1_0000), None); // Caps Lock
    }
}
