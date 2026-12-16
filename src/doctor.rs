//! `hey-listen doctor`: check everything a new machine needs, with fixes.

use std::time::Duration;

use crate::audio::{self, Recorder};
use crate::cleanup::{self, Reachability};
use crate::config::CleanupBackend;
use crate::config::{self, Paths};
use crate::models;
use crate::transcribe::SAMPLE_RATE;

struct Report {
    failures: usize,
}

impl Report {
    fn ok(&self, what: &str, detail: impl AsRef<str>) {
        println!("  ok    {what}: {}", detail.as_ref());
    }
    fn warn(&self, what: &str, detail: impl AsRef<str>) {
        println!("  warn  {what}: {}", detail.as_ref());
    }
    fn fail(&mut self, what: &str, detail: impl AsRef<str>) {
        self.failures += 1;
        println!("  FAIL  {what}: {}", detail.as_ref());
    }
}

pub fn run(paths: &Paths) -> anyhow::Result<()> {
    let mut r = Report { failures: 0 };
    println!("hey-listen doctor");

    let cfg = match config::load(&paths.config_file) {
        Ok(c) => {
            r.ok("config", paths.config_file.display().to_string());
            c
        }
        Err(e) => {
            r.fail("config", format!("{e:#}"));
            return Ok(());
        }
    };

    platform_checks(&mut r, &cfg);

    match cfg.whisper.model_file() {
        Ok(file) => {
            let p = paths.models_dir().join(&file);
            if p.exists() {
                r.ok("model", p.display().to_string());
            } else {
                r.fail(
                    "model",
                    format!("{file} missing; run `hey-listen download`"),
                );
            }
        }
        Err(e) => r.fail("model", format!("{e:#}")),
    }
    if paths.models_dir().join(models::VAD_FILE).exists() {
        r.ok("VAD model", models::VAD_FILE);
    } else {
        r.warn(
            "VAD model",
            "missing; run `hey-listen download` (works without it, less accurately)",
        );
    }

    // Microphone: record half a second.
    let rec = Recorder::new();
    match rec.start() {
        Ok(()) => {
            std::thread::sleep(Duration::from_millis(500));
            let a = rec.stop();
            let secs = a.len() as f32 / SAMPLE_RATE as f32;
            let peak = audio::peak(&a);
            if secs < 0.3 {
                r.fail("microphone", format!("captured only {secs:.2}s of audio"));
            } else if peak < 0.0005 {
                r.warn("microphone", format!("{secs:.2}s captured but silent (peak {peak:.5}); check the default input or mute"));
            } else {
                r.ok(
                    "microphone",
                    format!("{secs:.2}s captured, peak level {peak:.4}"),
                );
            }
        }
        Err(e) => r.fail("microphone", format!("{e:#}")),
    }

    if cfg.cleanup.enabled && cfg.cleanup.backend == CleanupBackend::Builtin {
        match cleanup::helper_path() {
            Ok(p) => r.ok("cleanup", format!("built-in, {}", p.display())),
            Err(e) => r.fail(
                "cleanup",
                format!("{e:#}; dictations will be pasted without cleanup"),
            ),
        }
        match cleanup::validate_builtin_model(&cfg.cleanup.builtin_model) {
            Ok(()) => r.ok("cleanup model", &cfg.cleanup.builtin_model),
            Err(e) => r.fail("cleanup model", format!("{e:#}")),
        }
    } else if cfg.cleanup.enabled {
        if Reachability::default().check(&cfg.cleanup.ollama_url) {
            r.ok("ollama", &cfg.cleanup.ollama_url);
        } else {
            r.warn(
                "ollama",
                format!(
                    "{} unreachable; dictations will be pasted without cleanup",
                    cfg.cleanup.ollama_url
                ),
            );
        }
    }

    println!();
    if r.failures == 0 {
        println!("All required checks passed.");
    } else {
        println!("{} check(s) failed.", r.failures);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn platform_checks(r: &mut Report, cfg: &config::Config) {
    use std::fs::OpenOptions;

    // Keyboards (input group)
    let keyboards: Vec<String> = evdev::enumerate()
        .filter(|(_, d)| {
            d.supported_keys()
                .is_some_and(|k| k.contains(evdev::KeyCode::KEY_A))
        })
        .filter(|(_, d)| {
            !d.name()
                .unwrap_or_default()
                .to_lowercase()
                .contains("hey-listen")
        })
        .map(|(p, d)| format!("{} ({})", d.name().unwrap_or("?"), p.display()))
        .collect();
    let in_group = std::process::Command::new("id")
        .arg("-nG")
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .any(|g| g == "input")
        })
        .unwrap_or(false);
    if keyboards.is_empty() {
        r.fail(
            "keyboards",
            "none readable. Fix: sudo usermod -aG input $USER, then log out and back in. \
            On Fedora Atomic, first: grep -E '^input:' /usr/lib/group | sudo tee -a /etc/group",
        );
    } else {
        r.ok("keyboards", keyboards.join(", "));
        if !in_group {
            r.warn("input group", "this session is not in 'input'; only some keyboards may be visible. Log out and back in after `usermod -aG input $USER`.");
        }
    }
    if let Err(e) = crate::hotkey::validate_key_name(&cfg.hotkey) {
        r.fail("hotkey", format!("{e:#}"));
    } else {
        r.ok("hotkey", &cfg.hotkey);
    }

    // uinput (paste key)
    match OpenOptions::new().write(true).open("/dev/uinput") {
        Ok(_) => r.ok("uinput", "/dev/uinput writable"),
        Err(e) => r.fail(
            "uinput",
            format!("/dev/uinput: {e}. Fix: add a udev rule: echo 'KERNEL==\"uinput\", SUBSYSTEM==\"misc\", TAG+=\"uaccess\", OPTIONS+=\"static_node=uinput\"' | sudo tee /etc/udev/rules.d/70-hey-listen-uinput.rules, then reboot"),
        ),
    }

    // Clipboard
    let has = |bin: &str| {
        std::process::Command::new(bin)
            .arg("--version")
            .output()
            .is_ok()
    };
    if has("wl-copy") && has("wl-paste") {
        r.ok("clipboard", "wl-copy and wl-paste found");
    } else {
        r.fail(
            "clipboard",
            "wl-copy/wl-paste not found; install wl-clipboard",
        );
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        r.warn(
            "wayland",
            "WAYLAND_DISPLAY is not set; wl-copy needs a Wayland session",
        );
    }

    // GPU
    if cfg.whisper.use_gpu() {
        let devs = whisper_rs::vulkan::list_devices();
        if devs.is_empty() {
            r.warn(
                "gpu",
                "no Vulkan devices found; whisper will fall back to the CPU (slow)",
            );
        } else {
            let d = &devs[0];
            r.ok(
                "gpu",
                format!("Vulkan: {} ({} MB free)", d.name, d.vram.free / 1_000_000),
            );
        }
    } else {
        r.ok("gpu", "disabled in config (device = \"cpu\")");
    }
}

#[cfg(target_os = "macos")]
fn platform_checks(r: &mut Report, cfg: &config::Config) {
    // When run from a terminal, macOS grants these to the terminal app, not to us.
    if crate::hotkey::has_permission() {
        r.ok("input monitoring", "granted (reads the hotkey)");
    } else {
        r.fail(
            "input monitoring",
            "not granted. Fix: System Settings > Privacy & Security > Input Monitoring, \
             enable hey-listen (or the terminal you run it from), then restart it. \
             Open it with: open 'x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent'",
        );
    }
    if crate::output::has_permission() {
        r.ok("accessibility", "granted (sends the paste key)");
    } else {
        r.fail(
            "accessibility",
            "not granted. Fix: System Settings > Privacy & Security > Accessibility, \
             enable hey-listen (or the terminal you run it from). \
             Open it with: open 'x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility'",
        );
    }
    match crate::hotkey::validate_key_name(&cfg.hotkey) {
        Ok(()) => r.ok("hotkey", &cfg.hotkey),
        Err(e) => r.fail("hotkey", format!("{e:#}")),
    }
    match crate::output::parse_combo(&cfg.output.paste_key) {
        Ok(_) => r.ok("paste key", &cfg.output.paste_key),
        Err(e) => r.fail("paste key", format!("{e:#}")),
    }
    if cfg.output.check_focus && crate::output::has_permission() {
        r.ok("focus now", crate::output::describe_focus());
    }
    if cfg.whisper.use_gpu() {
        r.ok("gpu", "Metal");
    } else {
        r.ok("gpu", "disabled in config (device = \"cpu\")");
    }
}
