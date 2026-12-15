//! Linux key source: reads keyboards straight from evdev (works on Wayland).
//! Needs read access to /dev/input/event* (the `input` group).

use std::collections::HashSet;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow};
use crossbeam_channel::Sender;
use evdev::{Device, EventSummary, KeyCode};

use super::KeyInput;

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

/// Watches all keyboards (including ones plugged in later) and sends classified
/// events. The hotkey can be changed at runtime through `hotkey`.
pub struct KeySource {
    hotkey: Arc<AtomicU16>,
}

impl KeySource {
    pub fn new(hotkey: &str) -> Result<Self> {
        Ok(Self {
            hotkey: Arc::new(AtomicU16::new(parse_key(hotkey)?.code())),
        })
    }

    pub fn set_hotkey(&self, name: &str) -> Result<()> {
        self.hotkey
            .store(parse_key(name)?.code(), Ordering::Relaxed);
        Ok(())
    }

    pub fn spawn(&self, tx: Sender<KeyInput>) {
        let hotkey = self.hotkey.clone();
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
    hotkey: Arc<AtomicU16>,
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
                    let input = if code.code() == hotkey.load(Ordering::Relaxed) {
                        KeyInput::Hotkey { down: value == 1 }
                    } else if value == 1 {
                        KeyInput::OtherKeyDown
                    } else {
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
    }
}
