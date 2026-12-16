//! Shows that the app is running and when it is recording, outside the dashboard.
//! macOS: a menu bar icon and a small on-screen marker. Linux: a tray icon, desktop
//! notifications and the update check.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::spawn;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::run;
