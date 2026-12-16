//! Linux key source: reads keyboards straight from evdev (works on Wayland).
//! Needs read access to /dev/input/event* (the `input` group).

use std::collections::HashSet;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow};
use crossbeam_channel::Sender;
use evdev::{Device, EventSummary, KeyCode};

use super::{Capture, CaptureStatus, Combo, KeyInput, key_names};

const RESCAN_INTERVAL: Duration = Duration::from_secs(3);

pub fn parse_key(name: &str) -> Result<KeyCode> {
    KeyCode::from_str(name)
        .map_err(|_| anyhow!("unknown key name {name:?}; run `hey-listen list-keys`"))
}

fn is_keyboard(dev: &Device) -> bool {
    let name = dev.name().unwrap_or_default().to_lowercase();
    if name.contains("hey-listen") || name.contains("ydotool") {
        return false;
    }
    dev.supported_keys()
        .is_some_and(|k| k.contains(KeyCode::KEY_A))
}

/// Keycodes of a hotkey setting: one key name, or several joined with `+`.
fn parse(hotkey: &str) -> Result<Vec<u16>> {
    let mut codes = Vec::new();
    for name in key_names(hotkey) {
        let code = parse_key(name)?.code();
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    if codes.is_empty() {
        return Err(anyhow!("the hotkey needs at least one key"));
    }
    Ok(codes)
}

pub fn validate_key_name(name: &str) -> Result<()> {
    parse(name).map(|_| ())
}

fn is_modifier(code: u16) -> bool {
    [
        KeyCode::KEY_LEFTCTRL,
        KeyCode::KEY_RIGHTCTRL,
        KeyCode::KEY_LEFTALT,
        KeyCode::KEY_RIGHTALT,
        KeyCode::KEY_LEFTSHIFT,
        KeyCode::KEY_RIGHTSHIFT,
        KeyCode::KEY_LEFTMETA,
        KeyCode::KEY_RIGHTMETA,
    ]
    .iter()
    .any(|k| k.code() == code)
}

fn config_name(codes: &[u16]) -> String {
    let names: Vec<_> = codes
        .iter()
        .map(|&c| format!("{:?}", KeyCode::new(c)))
        .collect();
    names.join("+")
}

/// "KEY_LEFTCTRL+KEY_SPACE" -> "LEFTCTRL + SPACE".
pub fn label(hotkey: &str) -> String {
    let names: Vec<_> = key_names(hotkey)
        .into_iter()
        .map(|n| n.strip_prefix("KEY_").unwrap_or(n))
        .collect();
    names.join(" + ")
}

struct Shared {
    combo: Combo,
    capture: Option<Capture>,
}

/// Watches all keyboards (including ones plugged in later) and sends classified
/// events. The hotkey can be changed at runtime with `set_hotkey`, and a new one
/// recorded with `begin_capture`.
pub struct KeySource {
    shared: Arc<Mutex<Shared>>,
}

impl KeySource {
    pub fn new(hotkey: &str) -> Result<Self> {
        Ok(Self {
            shared: Arc::new(Mutex::new(Shared {
                combo: Combo::new(&parse(hotkey)?),
                capture: None,
            })),
        })
    }

    pub fn set_hotkey(&self, name: &str) -> Result<()> {
        self.shared.lock().unwrap().combo = Combo::new(&parse(name)?);
        Ok(())
    }

    /// Start recording a new hotkey. Until it ends, key presses don't dictate.
    pub fn begin_capture(&self) -> Result<()> {
        self.shared.lock().unwrap().capture = Some(Capture::new(KeyCode::KEY_ESC.code()));
        Ok(())
    }

    pub fn end_capture(&self) {
        let mut shared = self.shared.lock().unwrap();
        shared.capture = None;
        shared.combo.reset();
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
                held: label(&config_name(capture.held())),
                ..Default::default()
            };
        };
        let status = match outcome.map(config_name) {
            None => CaptureStatus::default(), // cancelled
            Some(name) if parse(&name).is_ok() => CaptureStatus {
                label: Some(label(&name)),
                hotkey: Some(name),
                ..Default::default()
            },
            Some(_) => {
                shared.capture = Some(Capture::new(KeyCode::KEY_ESC.code()));
                return CaptureStatus {
                    active: true,
                    error: Some("That key can't be used in the hotkey.".into()),
                    ..Default::default()
                };
            }
        };
        shared.capture = None;
        shared.combo.reset();
        status
    }

    pub fn spawn(&self, tx: Sender<KeyInput>) {
        let hotkey = self.shared.clone();
        let open: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        std::thread::Builder::new()
            .name("evdev-scan".into())
            .spawn(move || {
                let mut warned = false;
                loop {
                    for (path, dev) in evdev::enumerate() {
                        if !is_keyboard(&dev) || open.lock().unwrap().contains(&path) {
                            continue;
                        }
                        tracing::info!(
                            "listening on {} ({})",
                            path.display(),
                            dev.name().unwrap_or("?")
                        );
                        open.lock().unwrap().insert(path.clone());
                        spawn_reader(path, dev, hotkey.clone(), tx.clone(), open.clone());
                    }
                    if open.lock().unwrap().is_empty() && !warned {
                        tracing::warn!("no readable keyboards; is your user in the 'input' group?");
                        warned = true;
                    }
                    std::thread::sleep(RESCAN_INTERVAL);
                }
            })
            .expect("spawning evdev scanner");
    }
}

fn spawn_reader(
    path: PathBuf,
    mut dev: Device,
    hotkey: Arc<Mutex<Shared>>,
    tx: Sender<KeyInput>,
    open: Arc<Mutex<HashSet<PathBuf>>>,
) {
    std::thread::spawn(move || {
        loop {
            let events = match dev.fetch_events() {
                Ok(ev) => ev,
                Err(e) => {
                    tracing::info!("device {} gone: {e}", path.display());
                    open.lock().unwrap().remove(&path);
                    return;
                }
            };
            for ev in events {
                if let EventSummary::Key(_, code, value) = ev.destructure() {
                    if value == 2 {
                        continue; // autorepeat
                    }
                    tracing::debug!(
                        "key {code:?} {} on {}",
                        if value == 1 { "down" } else { "up" },
                        path.display()
                    );
                    let input = {
                        let mut shared = hotkey.lock().unwrap();
                        if let Some(capture) = &mut shared.capture {
                            capture.handle(code.code(), value == 1, is_modifier(code.code()));
                            continue;
                        }
                        shared.combo.handle(code.code(), value == 1)
                    };
                    let Some(input) = input else {
                        continue;
                    };
                    if tx.send(input).is_err() {
                        return;
                    }
                }
            }
        }
    });
}

/// Print the name of each key pressed, to help choose a hotkey.
pub fn list_keys() -> Result<()> {
    let devices: Vec<_> = evdev::enumerate().filter(|(_, d)| is_keyboard(d)).collect();
    if devices.is_empty() {
        return Err(anyhow!(
            "no readable keyboards; is your user in the 'input' group?"
        ));
    }
    let (tx, rx) = crossbeam_channel::unbounded();
    for (_, mut dev) in devices {
        let tx = tx.clone();
        std::thread::spawn(move || {
            while let Ok(events) = dev.fetch_events() {
                for ev in events {
                    if let EventSummary::Key(_, code, 1) = ev.destructure() {
                        let _ = tx.send(code);
                    }
                }
            }
        });
    }
    println!("Press keys (Ctrl+C to quit)...");
    for code in rx {
        println!("{code:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_evdev_names() {
        assert_eq!(parse_key("KEY_RIGHTCTRL").unwrap(), KeyCode::KEY_RIGHTCTRL);
        assert!(parse_key("KEY_BOGUS").is_err());
        assert_eq!(parse("KEY_LEFTCTRL+KEY_SPACE").unwrap(), vec![29, 57]);
        assert!(parse("").is_err());
        assert_eq!(config_name(&[29, 57]), "KEY_LEFTCTRL+KEY_SPACE");
        assert_eq!(label("KEY_LEFTCTRL+KEY_SPACE"), "LEFTCTRL + SPACE");
    }
}
