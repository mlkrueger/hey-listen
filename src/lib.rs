//! hey-listen core: the dictation pipeline, shared by the command-line daemon
//! (`src/main.rs`) and the native apps (macOS: `macos/`, through `ffi`).

pub mod app;
pub mod audio;
pub mod cleanup;
pub mod config;
pub mod doctor;
#[cfg(target_os = "macos")]
pub mod ffi;
#[cfg(target_os = "linux")]
pub mod gui;
pub mod history;
pub mod hotkey;
#[cfg(target_os = "linux")]
pub mod icons;
pub mod indicator;
#[cfg(target_os = "linux")]
pub mod install;
#[cfg(target_os = "macos")]
mod macos_sys;
pub mod models;
pub mod output;
pub mod server;
pub mod transcribe;
pub mod update;
