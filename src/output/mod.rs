//! Insert text into the focused app. Each OS supplies a `Paster`.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::LinuxPaster as PlatformPaster;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::MacPaster as PlatformPaster;

use anyhow::Result;

use crate::config::OutputConfig;

pub trait Paster: Send {
    fn insert(&mut self, text: &str) -> Result<()>;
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
