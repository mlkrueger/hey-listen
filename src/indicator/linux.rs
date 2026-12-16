//! Linux desktop integration: a tray icon (StatusNotifierItem; on GNOME it needs
//! the AppIndicator extension), desktop notifications for problems and new
//! versions, and the daily update check. Runs on its own thread with a small async
//! runtime, because both talk D-Bus.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use ksni::TrayMethods;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::Instant;

use crate::app::App;
use crate::update::UpdateStatus;

/// The app's mark (installed by `icons`); GNOME recolors it to the top bar.
const IDLE_ICON: &str = "io.github.mlkrueger.HeyListen-symbolic";
const POLL: Duration = Duration::from_millis(200);
const FIRST_CHECK: Duration = Duration::from_secs(30);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Start the tray (if `tray`), notifications and update checks in the background.
pub fn spawn(app: Arc<App>, tray: bool) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("desktop".into())
        .spawn(move || rt.block_on(run(app, tray)))?;
    Ok(())
}

/// Requests from the tray menu that need the async side.
enum Cmd {
    CheckForUpdates,
}

/// Everything the tray shows, read from the app a few times a second.
#[derive(Clone, PartialEq)]
struct View {
    state: &'static str,
    hotkey: String,
    has_last: bool,
    error: Option<String>,
    update: UpdateStatus,
    dashboard: Option<String>,
}

impl View {
    fn read(app: &App) -> Self {
        Self {
            state: app.indicator_state(),
            hotkey: app.hotkey_label(),
            has_last: app.last_text().is_some(),
            error: app.last_error(),
            update: app.updater.status(),
            dashboard: app.dashboard_url(),
        }
    }

    fn label(&self) -> String {
        match self.state {
            "idle" => format!("Ready: hold {} to dictate", self.hotkey),
            "recording" => "Listening…".into(),
            "locked" => format!("Listening hands-free: tap {} to stop", self.hotkey),
            "processing" => "Transcribing…".into(),
            "loading" => "Loading the model…".into(),
            "no_speech" => "No speech heard".into(),
            "unpasted" => "Not pasted: use Copy Last Dictation".into(),
            other => other.into(),
        }
    }

    fn recording(&self) -> bool {
        matches!(self.state, "recording" | "locked")
    }
}

struct Tray {
    app: Arc<App>,
    view: View,
    cmds: UnboundedSender<Cmd>,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "hey-listen".into()
    }

    fn title(&self) -> String {
        "hey-listen".into()
    }

    fn status(&self) -> ksni::Status {
        ksni::Status::Active
    }

    fn icon_name(&self) -> String {
        if self.view.recording() {
            return String::new(); // the red dot in icon_pixmap
        }
        match self.view.state {
            "processing" | "loading" => "content-loading-symbolic",
            "no_speech" => "microphone-sensitivity-muted-symbolic",
            "unpasted" => "edit-paste-symbolic",
            _ if self.view.error.is_some() => "dialog-warning-symbolic",
            _ => IDLE_ICON,
        }
        .into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        if self.view.recording() {
            vec![red_dot(22), red_dot(44)]
        } else {
            vec![]
        }
    }

    /// Where the app's own icon is, for hosts that only look in the system theme.
    fn icon_theme_path(&self) -> String {
        crate::icons::theme_root()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "hey-listen".into(),
            description: self.view.label(),
            ..Default::default()
        }
    }

    /// Left click opens the window.
    fn activate(&mut self, _x: i32, _y: i32) {
        let token = activation_token();
        if !crate::gui::show(token.clone())
            && let Some(url) = &self.view.dashboard
        {
            open_url(url, token);
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{MenuItem, StandardItem};
        let item = |label: String, enabled: bool, activate: fn(&mut Self)| -> MenuItem<Self> {
            StandardItem {
                label,
                enabled,
                activate: Box::new(activate),
                ..Default::default()
            }
            .into()
        };
        let note = |label: String| item(label, false, |_| {});

        let v = &self.view;
        let mut menu = vec![note(v.label())];
        if let Some(e) = &v.error {
            menu.push(note(shorten(e, 70)));
        }
        menu.push(MenuItem::Separator);
        menu.push(item("Stop Recording".into(), v.recording(), |t| {
            t.app.stop_recording()
        }));
        menu.push(item("Copy Last Dictation".into(), v.has_last, |t| {
            if let Some(text) = t.app.last_text()
                && let Err(e) = crate::output::copy_to_clipboard(&text)
            {
                tracing::warn!("copy failed: {e:#}");
            }
        }));
        menu.push(item("Open hey-listen".into(), true, |t| t.activate(0, 0)));
        menu.push(MenuItem::Separator);
        let u = &v.update;
        menu.push(if u.installing {
            note("Installing the update…".into())
        } else if let Some(version) = &u.available {
            item(format!("Update to {version}"), true, |t| {
                let app = t.app.clone();
                std::thread::spawn(move || {
                    if let Err(e) = app.install_update() {
                        tracing::error!("{e:#}");
                    }
                });
            })
        } else {
            item(format!("Check for Updates ({})", u.current), true, |t| {
                let _ = t.cmds.send(Cmd::CheckForUpdates);
            })
        });
        menu.push(item("Quit hey-listen".into(), true, |_| {
            tracing::info!("quit from the tray menu");
            std::process::exit(0);
        }));
        menu
    }
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    }
}

/// A filled red circle, ARGB32 in network byte order.
fn red_dot(size: i32) -> ksni::Icon {
    let (r, g, b) = (0xe0u8, 0x1bu8, 0x24u8);
    let c = (size as f32 - 1.0) / 2.0;
    let radius = size as f32 * 0.36;
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let alpha = (radius + 0.5 - d).clamp(0.0, 1.0); // anti-aliased edge
            data.extend_from_slice(&[(alpha * 255.0) as u8, r, g, b]);
        }
    }
    ksni::Icon {
        width: size,
        height: size,
        data,
    }
}

/// The token a tray event carries, which lets a window come to the front on Wayland.
fn activation_token() -> Option<String> {
    ksni::current_xdg_activation_token().or_else(|| {
        // It can arrive just after the event.
        std::thread::sleep(Duration::from_millis(1));
        ksni::current_xdg_activation_token()
    })
}

/// Open a URL in the browser (when there is no app window).
fn open_url(url: &str, token: Option<String>) {
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(url);
    if let Some(token) = &token {
        cmd.env("XDG_ACTIVATION_TOKEN", token)
            .env("DESKTOP_STARTUP_ID", token);
    }
    match cmd.spawn() {
        // Reap it, and report a failure.
        Ok(mut child) => {
            let url = url.to_owned();
            std::thread::spawn(move || match child.wait() {
                Ok(s) if !s.success() => tracing::warn!("xdg-open {url} exited with {s}"),
                Err(e) => tracing::warn!("xdg-open {url}: {e}"),
                Ok(_) => {}
            });
        }
        Err(e) => tracing::warn!("could not open {url}: {e}"),
    }
}

/// Desktop notifications over D-Bus (org.freedesktop.Notifications).
struct Notifier {
    conn: Option<zbus::Connection>,
    /// One notification per topic, replaced rather than stacked.
    ids: HashMap<&'static str, u32>,
}

impl Notifier {
    async fn new() -> Self {
        let conn = zbus::Connection::session()
            .await
            .map_err(|e| tracing::warn!("no D-Bus session ({e}); notifications are off"))
            .ok();
        Self {
            conn,
            ids: HashMap::new(),
        }
    }

    async fn send(&mut self, topic: &'static str, icon: &str, summary: &str, body: &str) {
        let Some(conn) = &self.conn else { return };
        let replaces = self.ids.get(topic).copied().unwrap_or(0);
        let hints: HashMap<&str, zbus::zvariant::Value> =
            HashMap::from([("desktop-entry", crate::gui::APP_ID.into())]);
        let reply = conn
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                &(
                    "hey-listen",
                    replaces,
                    icon,
                    summary,
                    body,
                    Vec::<&str>::new(),
                    hints,
                    -1i32,
                ),
            )
            .await;
        match reply.and_then(|m| m.body().deserialize::<u32>()) {
            Ok(id) => {
                self.ids.insert(topic, id);
            }
            Err(e) => tracing::warn!("notification failed: {e}"),
        }
    }

    /// Tell the user about what changed between two views.
    async fn changes(&mut self, old: &View, new: &View) {
        if new.error != old.error
            && let Some(e) = &new.error
        {
            self.send("error", "dialog-warning-symbolic", "hey-listen: problem", e)
                .await;
        }
        if new.update.available != old.update.available
            && let Some(version) = &new.update.available
        {
            let body = format!(
                "You have {}. Update from the hey-listen window or the tray menu.",
                new.update.current
            );
            self.send(
                "update",
                crate::gui::APP_ID,
                &format!("hey-listen {version} is available"),
                &body,
            )
            .await;
        }
        if new.update.error != old.update.error
            && let Some(e) = &new.update.error
            && !e.starts_with("update check failed")
        {
            self.send("update", "dialog-warning-symbolic", "hey-listen update", e)
                .await;
        }
    }
}

async fn run(app: Arc<App>, show_tray: bool) {
    let (cmds, mut cmd_rx): (UnboundedSender<Cmd>, UnboundedReceiver<Cmd>) = unbounded_channel();
    let mut view = View::read(&app);
    let handle = if show_tray {
        let tray = Tray {
            app: app.clone(),
            view: view.clone(),
            cmds,
        };
        match tray.spawn().await {
            Ok(h) => Some(h),
            Err(e) => {
                tracing::warn!("no tray icon ({e}); on GNOME, enable the AppIndicator extension");
                None
            }
        }
    } else {
        None
    };
    let mut notifier = Notifier::new().await;
    let mut next_check = Instant::now() + FIRST_CHECK;
    let mut poll = tokio::time::interval(POLL);
    loop {
        tokio::select! {
            _ = poll.tick() => {}
            Some(Cmd::CheckForUpdates) = cmd_rx.recv() => {
                let found = check(&app).await;
                if found.as_ref().is_ok_and(|v| v.is_none()) {
                    let body = format!("{} is the newest version.", crate::update::CURRENT);
                    notifier.send("update", "emblem-ok-symbolic", "hey-listen is up to date", &body).await;
                } else if let Err(e) = found {
                    notifier.send("update", "dialog-warning-symbolic", "hey-listen update check failed", &e).await;
                }
            }
        }
        if Instant::now() >= next_check {
            next_check = Instant::now() + CHECK_EVERY;
            if app.check_updates() {
                let _ = check(&app).await;
            }
        }
        let new = View::read(&app);
        if new != view {
            if let Some(h) = &handle {
                let v = new.clone();
                h.update(move |t| t.view = v).await;
            }
            notifier.changes(&view, &new).await;
            view = new;
        }
    }
}

/// Check for a newer release without blocking the loop.
async fn check(app: &Arc<App>) -> Result<Option<String>, String> {
    let app = app.clone();
    let result = tokio::task::spawn_blocking(move || app.updater.check())
        .await
        .expect("update check panicked");
    result.map_err(|e| {
        tracing::warn!("update check failed: {e:#}");
        format!("{e:#}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn red_dot_is_round() {
        let icon = red_dot(22);
        assert_eq!(icon.data.len(), 22 * 22 * 4);
        assert_eq!(icon.data[0], 0, "corner is transparent");
        let center = ((11 * 22 + 11) * 4) as usize;
        assert_eq!(icon.data[center], 255, "center is opaque");
    }

    #[test]
    fn shorten_long_errors() {
        assert_eq!(shorten("short", 10), "short");
        assert_eq!(shorten("0123456789abc", 5), "0123…");
    }
}
