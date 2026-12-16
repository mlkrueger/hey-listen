//! Shows that the app is running and when it is recording, outside the dashboard:
//! a menu bar icon and a small on-screen marker. macOS only so far.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::run;
