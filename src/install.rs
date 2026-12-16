//! Linux install for one user, no root: the programs in ~/.local/bin, a systemd user
//! service that starts at login, and an app launcher entry that opens the dashboard.

use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

use crate::config::{self, Paths};

const PROGRAMS: [&str; 2] = ["hey-listen", "hey-listen-llm"];
const SERVICE: &str = include_str!("../contrib/hey-listen.service");
const SERVICE_NAME: &str = "hey-listen.service";

struct Dirs {
    bin: PathBuf,
    systemd: PathBuf,
    applications: PathBuf,
}

impl Dirs {
    fn detect() -> Result<Self> {
        let base = directories::BaseDirs::new().context("no home folder")?;
        Ok(Self {
            bin: base.executable_dir().context("no ~/.local/bin")?.to_owned(),
            systemd: base.config_dir().join("systemd/user"),
            applications: base.data_dir().join("applications"),
        })
    }

    fn service(&self) -> PathBuf {
        self.systemd.join(SERVICE_NAME)
    }

    /// Named after the app ID, so GNOME matches the window to it.
    fn desktop_entry(&self) -> PathBuf {
        self.applications
            .join(format!("{}.desktop", crate::gui::APP_ID))
    }

    /// The name before the window existed.
    fn old_desktop_entry(&self) -> PathBuf {
        self.applications.join("hey-listen.desktop")
    }
}

fn desktop_entry(bin: &Path) -> String {
    format!(
        "[Desktop Entry]
Type=Application
Name=hey-listen
Comment=Local hold-to-talk dictation
Exec={} open
Icon={app_id}
Terminal=false
StartupNotify=true
Categories=Utility;Accessibility;
Keywords=dictation;speech;voice;transcribe;whisper;
",
        bin.join("hey-listen").display(),
        app_id = crate::gui::APP_ID,
    )
}

/// Write a file by renaming a finished copy over it.
fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("tmp-install");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

fn copy_program(src: &Path, dest: &Path) -> Result<()> {
    let tmp = dest.with_extension("tmp-install");
    std::fs::copy(src, &tmp).with_context(|| format!("copying {}", src.display()))?;
    std::fs::rename(&tmp, dest).with_context(|| format!("replacing {}", dest.display()))
}

fn systemctl(args: &[&str]) -> Result<()> {
    let status = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()
        .context("running systemctl")?;
    ensure!(
        status.success(),
        "systemctl --user {} failed",
        args.join(" ")
    );
    Ok(())
}

pub fn install() -> Result<()> {
    let dirs = Dirs::detect()?;
    let exe = std::env::current_exe()?.canonicalize()?;
    let from = exe.parent().unwrap().to_owned();
    std::fs::create_dir_all(&dirs.bin)?;

    for name in PROGRAMS {
        let src = from.join(name);
        let dest = dirs.bin.join(name);
        if !src.exists() {
            println!("  skip    {name} (not next to this program)");
            continue;
        }
        if dest.exists() && dest.canonicalize()? == src {
            println!("  ok      {} (already there)", dest.display());
            continue;
        }
        copy_program(&src, &dest)?;
        println!("  copied  {}", dest.display());
    }

    write_atomic(&dirs.service(), SERVICE.as_bytes())?;
    println!("  wrote   {}", dirs.service().display());
    write_atomic(&dirs.desktop_entry(), desktop_entry(&dirs.bin).as_bytes())?;
    println!("  wrote   {}", dirs.desktop_entry().display());
    let _ = std::fs::remove_file(dirs.old_desktop_entry());
    crate::icons::install()?;
    println!(
        "  wrote   the app icon in {}",
        crate::icons::theme_root().unwrap().display()
    );

    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", SERVICE_NAME])?;
    systemctl(&["restart", SERVICE_NAME])?;
    println!("  started {SERVICE_NAME} (starts at login from now on)");
    println!(
        "\nOpen \"hey-listen\" from the app launcher. \
         If dictation does not start, run: hey-listen doctor"
    );
    Ok(())
}

pub fn uninstall() -> Result<()> {
    let dirs = Dirs::detect()?;
    if dirs.service().exists() {
        // Stop first: the running copy is one of the files removed below.
        let _ = systemctl(&["disable", "--now", SERVICE_NAME]);
    }
    let files = [
        dirs.service(),
        dirs.desktop_entry(),
        dirs.old_desktop_entry(),
    ]
    .into_iter()
    .chain(PROGRAMS.iter().map(|n| dirs.bin.join(n)));
    for path in files {
        match std::fs::remove_file(&path) {
            Ok(()) => println!("  removed {}", path.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("removing {}", path.display())),
        }
    }
    for path in crate::icons::uninstall() {
        println!("  removed {}", path.display());
    }
    let _ = systemctl(&["daemon-reload"]);
    let paths = Paths::detect()?;
    println!(
        "\nKept your settings and history ({}) and the models ({}).",
        paths.config_file.parent().unwrap().display(),
        paths.models_dir().display()
    );
    Ok(())
}

fn listening(addr: &SocketAddr) -> bool {
    TcpStream::connect_timeout(addr, Duration::from_millis(200)).is_ok()
}

/// Whether the running daemon has its window (its app ID is on the session bus).
fn window_running() -> bool {
    use gtk::gio;
    use gtk::glib::{self, prelude::*};
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return false;
    };
    bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(crate::gui::APP_ID,).to_variant()),
        Some(glib::VariantTy::new("(b)").unwrap()),
        gio::DBusCallFlags::NONE,
        1000,
        gio::Cancellable::NONE,
    )
    .ok()
    .and_then(|v| v.get::<(bool,)>())
    .is_some_and(|(owned,)| owned)
}

/// Ask the running daemon to show its window. GTK passes on the launcher's
/// activation token, so the window comes to the front.
fn show_window() -> Result<()> {
    use gtk::prelude::*;
    gtk::init()?;
    let app = gtk::Application::new(Some(crate::gui::APP_ID), Default::default());
    app.register(gtk::gio::Cancellable::NONE)?;
    ensure!(app.is_remote(), "hey-listen's window is not running");
    app.run_with_args::<&str>(&[]); // forwards "activate" to it and returns
    Ok(())
}

/// Show hey-listen's window, starting the service first if it is not running.
/// Falls back to the dashboard in the browser when the daemon has no window.
pub fn open(paths: &Paths) -> Result<()> {
    let cfg = config::load(&paths.config_file)?;
    let addr = SocketAddr::from(([127, 0, 0, 1], cfg.ui.port));
    let running = || window_running() || (cfg.ui.enabled && listening(&addr));
    if !running() {
        systemctl(&["start", SERVICE_NAME]).context(
            "hey-listen is not running and could not be started (run hey-listen install)",
        )?;
        // The model loads before the window and the dashboard come up.
        let deadline = Instant::now() + Duration::from_secs(30);
        while !running() {
            if Instant::now() > deadline {
                bail!("hey-listen did not start; see: journalctl --user -u hey-listen");
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    if window_running() {
        return show_window();
    }
    if !cfg.ui.enabled {
        bail!("hey-listen has no window here and the dashboard is off");
    }
    let url = format!("http://127.0.0.1:{}", cfg.ui.port);
    let status = Command::new("xdg-open")
        .arg(&url)
        .status()
        .context("running xdg-open")?;
    ensure!(status.success(), "xdg-open {url} failed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_runs_open() {
        let entry = desktop_entry(Path::new("/home/u/.local/bin"));
        assert!(entry.contains("\nExec=/home/u/.local/bin/hey-listen open\n"));
    }

    #[test]
    fn service_runs_the_installed_daemon() {
        assert!(SERVICE.contains("ExecStart=%h/.local/bin/hey-listen daemon"));
    }
}
