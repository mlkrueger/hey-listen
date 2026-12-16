//! macOS key source: a listen-only CGEventTap on the whole login session.
//! Needs the Input Monitoring permission (System Settings > Privacy & Security).
//!
//! The supported hotkeys are modifier keys, which arrive as `flagsChanged` events
//! carrying the keycode of the key that changed. Whether it went down or up is read
//! from the left/right-specific bits in the event flags.

#![allow(non_upper_case_globals)] // CoreGraphics constant names

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicPtr, AtomicU16, Ordering};
use std::time::Duration;

use anyhow::{Result, bail};
use crossbeam_channel::Sender;

use super::KeyInput;
use crate::macos_sys::*;

/// Config name, macOS virtual keycode, and the flag bit set while the key is held.
/// Names match the Linux (evdev) ones so a config works on both.
const MODIFIERS: &[(&str, u16, u64)] = &[
    ("KEY_FN", 63, kCGEventFlagMaskSecondaryFn),
    ("KEY_RIGHTALT", 61, 0x40),
    ("KEY_RIGHTMETA", 54, 0x10),
    ("KEY_RIGHTCTRL", 62, 0x2000),
    ("KEY_RIGHTSHIFT", 60, 0x04),
    ("KEY_LEFTALT", 58, 0x20),
    ("KEY_LEFTMETA", 55, 0x08),
    ("KEY_LEFTCTRL", 59, 0x01),
    ("KEY_LEFTSHIFT", 56, 0x02),
];

/// Keys that make sense to hold for dictation. Left modifiers and shift are too
/// easy to hit while typing.
pub const HOTKEYS: &[&str] = &["KEY_FN", "KEY_RIGHTALT", "KEY_RIGHTMETA", "KEY_RIGHTCTRL"];

fn keycode(name: &str) -> Result<u16> {
    if !HOTKEYS.contains(&name) {
        bail!(
            "unsupported hotkey {name:?} on macOS; choose one of: {}",
            HOTKEYS.join(", ")
        );
    }
    Ok(MODIFIERS.iter().find(|m| m.0 == name).unwrap().1)
}

pub fn validate_key_name(name: &str) -> Result<()> {
    keycode(name).map(|_| ())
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
}

struct TapContext {
    handler: Box<dyn Fn(RawKey) + Send + Sync>,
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
    match event_type {
        // macOS turns a tap off if a callback is slow or on some user input; turn it back on.
        kCGEventTapDisabledByTimeout | kCGEventTapDisabledByUserInput => {
            tracing::warn!("event tap was disabled by the system; re-enabling");
            unsafe { CGEventTapEnable(ctx.tap.load(Ordering::Relaxed), true) };
        }
        kCGEventKeyDown => unsafe {
            let ours =
                CGEventGetIntegerValueField(event, kCGEventSourceUserData) == SYNTHETIC_EVENT_TAG;
            let repeat = CGEventGetIntegerValueField(event, kCGKeyboardEventAutorepeat) != 0;
            if !ours && !repeat {
                let code = CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode) as u16;
                (ctx.handler)(RawKey { code, down: true });
            }
        },
        kCGEventFlagsChanged => unsafe {
            let code = CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode) as u16;
            if let Some(down) = modifier_down(code, CGEventGetFlags(event)) {
                (ctx.handler)(RawKey { code, down });
            }
        },
        _ => {}
    }
    event // listen-only: the return value is ignored, but pass the event through anyway
}

pub fn has_permission() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

/// Run a tap on this thread forever, waiting for the permission first if needed.
fn run_tap(handler: Box<dyn Fn(RawKey) + Send + Sync>) {
    let ctx: &'static TapContext = Box::leak(Box::new(TapContext {
        handler,
        tap: AtomicPtr::new(std::ptr::null_mut()),
    }));
    let mut asked = false;
    let tap = loop {
        if has_permission() {
            let mask = (1u64 << kCGEventKeyDown) | (1u64 << kCGEventFlagsChanged);
            let tap = unsafe {
                CGEventTapCreate(
                    kCGSessionEventTap,
                    kCGHeadInsertEventTap,
                    kCGEventTapOptionListenOnly,
                    mask,
                    tap_callback,
                    ctx as *const TapContext as *mut c_void,
                )
            };
            if !tap.is_null() {
                break tap;
            }
            tracing::error!("could not create the keyboard event tap; retrying");
        } else if !asked {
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
    };
    ctx.tap.store(tap, Ordering::Relaxed);
    unsafe {
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
        CGEventTapEnable(tap, true);
        tracing::info!("listening for keys (event tap)");
        CFRunLoopRun();
    }
}

/// Watches every keyboard and sends classified events. The hotkey can be changed
/// at runtime with `set_hotkey`.
pub struct KeySource {
    hotkey: Arc<AtomicU16>,
}

impl KeySource {
    pub fn new(hotkey: &str) -> Result<Self> {
        Ok(Self {
            hotkey: Arc::new(AtomicU16::new(keycode(hotkey)?)),
        })
    }

    pub fn set_hotkey(&self, name: &str) -> Result<()> {
        self.hotkey.store(keycode(name)?, Ordering::Relaxed);
        Ok(())
    }

    pub fn spawn(&self, tx: Sender<KeyInput>) {
        let hotkey = self.hotkey.clone();
        std::thread::Builder::new()
            .name("event-tap".into())
            .spawn(move || {
                run_tap(Box::new(move |key| {
                    tracing::debug!(
                        "keycode {} {}",
                        key.code,
                        if key.down { "down" } else { "up" }
                    );
                    let input = if key.code == hotkey.load(Ordering::Relaxed) {
                        KeyInput::Hotkey { down: key.down }
                    } else if key.down {
                        KeyInput::OtherKeyDown
                    } else {
                        return;
                    };
                    let _ = tx.send(input);
                }))
            })
            .expect("spawning the event tap thread");
    }
}

/// Print the name of each key pressed, to help choose a hotkey.
pub fn list_keys() -> Result<()> {
    println!(
        "Press keys (Ctrl+C to quit). Usable hotkeys: {}",
        HOTKEYS.join(", ")
    );
    run_tap(Box::new(|key| {
        if !key.down {
            return;
        }
        match MODIFIERS.iter().find(|m| m.1 == key.code) {
            Some(m) if HOTKEYS.contains(&m.0) => println!("{}", m.0),
            Some(m) => println!("{} (not usable as a hotkey)", m.0),
            None => println!("keycode {} (not usable as a hotkey)", key.code),
        }
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_names() {
        assert_eq!(keycode("KEY_RIGHTALT").unwrap(), 61);
        assert_eq!(keycode("KEY_FN").unwrap(), 63);
        assert!(keycode("KEY_LEFTSHIFT").is_err());
        assert!(keycode("KEY_BOGUS").is_err());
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
