//! Insert text into the focused app. Each OS supplies a `Paster`.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::LinuxPaster as PlatformPaster;
#[cfg(target_os = "linux")]
pub use linux::copy_to_clipboard;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::MacPaster as PlatformPaster;
#[cfg(target_os = "macos")]
pub use macos::{copy_to_clipboard, describe_focus, has_permission, parse_combo};

use anyhow::Result;

use crate::config::OutputConfig;

/// What happened to a dictation handed to `Paster::insert`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inserted {
    Pasted,
    /// Nothing that takes text has keyboard focus, so nothing was pasted.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NoTarget,
}

pub trait Paster: Send {
    fn insert(&mut self, text: &str) -> Result<Inserted>;
    fn reconfigure(&mut self, cfg: &OutputConfig) -> Result<()>;
}

/// Text as it should be pasted (trailing space if configured).
pub fn prepare(text: &str, cfg: &OutputConfig) -> String {
    if cfg.append_space {
        format!("{text} ")
    } else {
        text.to_owned()
    }
}
