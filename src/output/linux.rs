//! Linux paste: `wl-copy` for the clipboard, then the paste key through our own
//! uinput virtual keyboard (replaces ydotool/ydotoold).
//!
//! GNOME doesn't implement the wlr/ext data-control protocols, so a pure-Rust
//! clipboard client can't set the clipboard there; `wl-copy` works because it
//! briefly maps a surface. Keep using it.

use std::io::Write;
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, KeyCode, KeyEvent};

use super::{Inserted, Paster, prepare};
use crate::config::OutputConfig;

/// The hotkey listener skips devices whose name contains "hey-listen".
const VIRTUAL_DEVICE_NAME: &str = "hey-listen virtual keyboard";

pub struct LinuxPaster {
    device: VirtualDevice,
    keys: Vec<KeyCode>,
    cfg: OutputConfig,
}

/// Parse "shift+insert", "ctrl+shift+v" etc. into key codes.
pub fn parse_combo(combo: &str) -> Result<Vec<KeyCode>> {
    combo
        .to_lowercase()
        .split('+')
        .map(|part| {
            let name = match part.trim() {
                "ctrl" | "control" => "leftctrl",
                "shift" => "leftshift",
                "alt" => "leftalt",
                "super" | "meta" | "cmd" => "leftmeta",
                other => other,
            };
            KeyCode::from_str(&format!("KEY_{}", name.to_uppercase()))
                .map_err(|_| anyhow!("unknown key in paste_key: {part:?}"))
        })
        .collect()
}

impl LinuxPaster {
    pub fn new(cfg: &OutputConfig) -> Result<Self> {
        let keys = parse_combo(&cfg.paste_key)?;
        // Register every ordinary key so paste_key can change at runtime.
        let mut all = AttributeSet::<KeyCode>::new();
        for code in 1..=248u16 {
            all.insert(KeyCode::new(code));
        }
        let device = VirtualDevice::builder()
            .context("opening /dev/uinput (needs write access; see `hey-listen doctor`)")?
            .name(VIRTUAL_DEVICE_NAME)
            .with_keys(&all)?
            .build()
            .context("creating the virtual keyboard")?;
        // The compositor needs a moment to pick up a new input device. Creating it
        // once at startup means only startup pays for this.
        std::thread::sleep(Duration::from_millis(300));
        Ok(Self {
            device,
            keys,
            cfg: cfg.clone(),
        })
    }

    fn press_combo(&mut self) -> Result<()> {
        for k in &self.keys {
            self.device.emit(&[*KeyEvent::new(*k, 1)])?;
            std::thread::sleep(Duration::from_millis(8));
        }
        for k in self.keys.iter().rev() {
            self.device.emit(&[*KeyEvent::new(*k, 0)])?;
            std::thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    }
}

impl Paster for LinuxPaster {
    fn insert(&mut self, text: &str) -> Result<Inserted> {
        if text.is_empty() {
            return Ok(Inserted::Pasted);
        }
        let text = prepare(text, &self.cfg);
        let previous = if self.cfg.restore_clipboard {
            read_clipboard()
        } else {
            None
        };
        // Set both selections: some terminals paste PRIMARY on shift+insert.
        copy(&text, false)?;
        copy(&text, true)?;
        std::thread::sleep(Duration::from_millis(50));
        self.press_combo()?;
        tracing::info!(
            "pasted {} chars via {}",
            text.chars().count(),
            self.cfg.paste_key
        );
        if let Some(prev) = previous {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(500));
                if let Err(e) = copy(&prev, false) {
                    tracing::warn!("restoring clipboard failed: {e}");
                }
            });
        }
        Ok(Inserted::Pasted)
    }

    fn reconfigure(&mut self, cfg: &OutputConfig) -> Result<()> {
        self.keys = parse_combo(&cfg.paste_key)?;
        self.cfg = cfg.clone();
        Ok(())
    }
}

/// Put text on the clipboard (for "Copy Last Dictation").
pub fn copy_to_clipboard(text: &str) -> Result<()> {
    copy(text, false)
}

fn copy(text: &str, primary: bool) -> Result<()> {
    let mut cmd = Command::new("wl-copy");
    cmd.args(["--type", "text/plain;charset=utf-8"]);
    if primary {
        cmd.arg("--primary");
    }
    // wl-copy forks a child that keeps serving the clipboard. Never pipe its
    // stdout/stderr: the child inherits them, and reading to EOF would block until
    // the clipboard changes. Only wait for the parent's exit status.
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("running wl-copy (install wl-clipboard)")?;
    child.stdin.take().unwrap().write_all(text.as_bytes())?; // dropped here: EOF
    let status = child.wait()?;
    if !status.success() {
        bail!("wl-copy exited with {status}");
    }
    Ok(())
}

fn read_clipboard() -> Option<String> {
    let types = Command::new("wl-paste").arg("--list-types").output().ok()?;
    let types = String::from_utf8_lossy(&types.stdout);
    if !types
        .lines()
        .any(|t| t.starts_with("text/plain") || t == "UTF8_STRING")
    {
        return None; // images etc.: don't try to restore
    }
    let out = Command::new("wl-paste").arg("--no-newline").output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_paste_combos() {
        assert_eq!(
            parse_combo("shift+insert").unwrap(),
            vec![KeyCode::KEY_LEFTSHIFT, KeyCode::KEY_INSERT]
        );
        assert_eq!(
            parse_combo("Ctrl+Shift+V").unwrap(),
            vec![
                KeyCode::KEY_LEFTCTRL,
                KeyCode::KEY_LEFTSHIFT,
                KeyCode::KEY_V
            ]
        );
        assert!(parse_combo("shift+bogus").is_err());
    }
}

#[cfg(test)]
mod wayland_tests {
    use super::*;

    /// Needs a Wayland session; changes the clipboard briefly, then restores it.
    /// Run with: cargo test -- --ignored copy_returns_promptly
    #[test]
    #[ignore]
    fn copy_returns_promptly() {
        let before = read_clipboard();
        let t = std::time::Instant::now();
        copy("hey-listen clipboard test ✓", false).unwrap();
        assert!(
            t.elapsed() < Duration::from_secs(2),
            "wl-copy blocked for {:?}",
            t.elapsed()
        );
        assert_eq!(
            read_clipboard().as_deref(),
            Some("hey-listen clipboard test ✓")
        );
        if let Some(b) = before {
            copy(&b, false).unwrap();
        }
    }
}
