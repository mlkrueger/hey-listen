//! macOS key source: a listen-only CGEventTap. Not implemented yet; this stub keeps
//! the crate compiling on macOS so the port can start there.
//!
//! Plan (docs: hey-listen/docs/rust-port-plan.md §5.3):
//! - Check `CGPreflightListenEventAccess`, prompt with `CGRequestListenEventAccess`
//!   (Input Monitoring). Tap creation fails silently without it.
//! - Map config names to macOS keycodes: support "KEY_FN" (Globe), "KEY_RIGHTALT"
//!   (Right Option), "KEY_RIGHTMETA" (Right Command), "KEY_RIGHTCTRL".
//! - Watch kCGEventFlagsChanged for modifiers/Fn and kCGEventKeyDown for chords.

use anyhow::{Result, bail};
use crossbeam_channel::Sender;

use super::KeyInput;

pub fn validate_key_name(name: &str) -> Result<()> {
    match name {
        "KEY_FN" | "KEY_RIGHTALT" | "KEY_RIGHTMETA" | "KEY_RIGHTCTRL" => Ok(()),
        _ => bail!("unsupported hotkey {name:?} on macOS (try KEY_FN or KEY_RIGHTALT)"),
    }
}

pub struct KeySource;

impl KeySource {
    pub fn new(hotkey: &str) -> Result<Self> {
        validate_key_name(hotkey)?;
        Ok(Self)
    }

    pub fn set_hotkey(&self, name: &str) -> Result<()> {
        validate_key_name(name)
    }

    pub fn spawn(&self, _tx: Sender<KeyInput>) {
        tracing::error!("the macOS hotkey is not implemented yet");
    }
}

pub fn list_keys() -> Result<()> {
    bail!("list-keys is not implemented on macOS yet")
}
