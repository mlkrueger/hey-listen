//! Linux app window (GTK 4 + libadwaita): Home, History and Dictionary, plus
//! Preferences. It runs in the daemon's process on the main thread and calls the
//! core directly. Closing the window only hides it; dictation keeps running.
//!
//! The daemon is a GApplication service, so `hey-listen open` (the app launcher
//! entry) and the tray bring the window up in the running process.

mod chart;
mod pages;
mod prefs;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use adw::prelude::*;
use anyhow::{Result, bail};
use gtk::{gio, glib};

use crate::app::App;

pub const APP_ID: &str = "io.github.mlkrueger.HeyListen";
const REPO: &str = "https://github.com/mlkrueger/hey-listen-rs";

/// Requests to show the window from other threads (the tray), with the
/// activation token that lets it come to the front on Wayland.
static SHOW: OnceLock<async_channel::Sender<Option<String>>> = OnceLock::new();

/// Show the window, if this process has one. False without a window (no display,
/// or before `Gui::new`).
pub fn show(activation_token: Option<String>) -> bool {
    SHOW.get()
        .is_some_and(|tx| tx.send_blocking(activation_token).is_ok())
}

/// Try GTK on this thread: false without a display (a plain SSH session).
pub fn available() -> bool {
    gtk::init().is_ok() && adw::init().is_ok()
}

pub struct Gui {
    app: adw::Application,
    core: Arc<App>,
}

impl Gui {
    /// Register the application on the session bus. Fails if another hey-listen
    /// already has it. Call on the main thread after `available`.
    pub fn new(core: Arc<App>) -> Result<Self> {
        let app = adw::Application::builder()
            .application_id(APP_ID)
            // A service: no window at start (the daemon starts at login), and
            // registration fails if another copy is running.
            .flags(gio::ApplicationFlags::IS_SERVICE)
            .build();
        app.register(gio::Cancellable::NONE)?;
        if app.is_remote() {
            bail!("hey-listen is already running");
        }
        Ok(Self { app, core })
    }

    /// Run the GTK main loop. Returns when the app quits.
    pub fn run(self) {
        let Self { app, core } = self;
        gtk::Window::set_default_icon_name(APP_ID);
        let window: Rc<RefCell<Option<Rc<Ui>>>> = Rc::default();

        let (tx, rx) = async_channel::unbounded::<Option<String>>();
        let _ = SHOW.set(tx);
        {
            let (app, core, window) = (app.clone(), core.clone(), window.clone());
            glib::spawn_future_local(async move {
                while let Ok(token) = rx.recv().await {
                    present(&app, &core, &window, token.as_deref());
                }
            });
        }
        {
            let (core, window) = (core.clone(), window.clone());
            app.connect_activate(move |app| present(app, &core, &window, None));
        }
        add_actions(&app, &window);

        let _hold = app.hold(); // stay up with no window open
        app.run_with_args::<&str>(&[]);
    }
}

fn present(
    app: &adw::Application,
    core: &Arc<App>,
    slot: &Rc<RefCell<Option<Rc<Ui>>>>,
    token: Option<&str>,
) {
    let ui = slot
        .borrow_mut()
        .get_or_insert_with(|| Ui::build(app, core.clone()))
        .clone();
    ui.reload();
    if let Some(token) = token {
        ui.window.set_startup_id(token);
    }
    ui.window.present();
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("HEY_LISTEN_SNAPSHOTS") {
        snapshots(&ui, std::path::PathBuf::from(dir));
    }
}

/// Development aid (debug builds): save a picture of each page, and of
/// Preferences, to the folder in HEY_LISTEN_SNAPSHOTS. Works on any GDK backend,
/// including the offscreen one (GDK_BACKEND=broadway).
#[cfg(debug_assertions)]
fn snapshots(ui: &Rc<Ui>, dir: std::path::PathBuf) {
    fn save(window: &adw::ApplicationWindow, path: &std::path::Path) {
        let paintable = gtk::WidgetPaintable::new(Some(window));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, window.width() as f64, window.height() as f64);
        let (Some(node), Some(renderer)) = (snapshot.to_node(), window.renderer()) else {
            return;
        };
        match renderer.render_texture(&node, None).save_to_png(path) {
            Ok(()) => tracing::info!("saved {}", path.display()),
            Err(e) => tracing::warn!("snapshot failed: {e}"),
        }
    }
    // Offscreen, nothing drives animations: dialogs would stay invisible.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_animations(false);
    }
    // One step at a time: show, give it a moment to draw, save, go on.
    fn step(ui: Rc<Ui>, dir: std::path::PathBuf, mut todo: Vec<&'static str>) {
        if todo.is_empty() {
            return;
        }
        let name = todo.remove(0);
        match name {
            "prefs" => prefs::open(&ui),
            "prefs-cleanup" => {
                if let Some(d) = ui.window.visible_dialog()
                    && let Ok(d) = d.downcast::<adw::PreferencesDialog>()
                {
                    d.set_visible_page_name("cleanup");
                }
            }
            page => ui.show_page(page),
        }
        glib::timeout_add_local_once(Duration::from_millis(1200), move || {
            save(&ui.window, &dir.join(format!("{name}.png")));
            step(ui, dir, todo);
        });
    }
    step(
        ui.clone(),
        dir,
        // Each picture shows the frame before it, so every step runs twice.
        vec![
            "home",
            "home",
            "history",
            "history",
            "dictionary",
            "dictionary",
            "prefs",
            "prefs",
            "prefs-cleanup",
            "prefs-cleanup",
        ],
    );
}

fn add_actions(app: &adw::Application, slot: &Rc<RefCell<Option<Rc<Ui>>>>) {
    let with_ui = |f: fn(&Rc<Ui>)| {
        let slot = slot.clone();
        move |_: &adw::Application, _: &gio::SimpleAction, _: Option<&glib::Variant>| {
            if let Some(ui) = slot.borrow().as_ref() {
                f(ui)
            }
        }
    };
    app.add_action_entries([
        gio::ActionEntry::builder("preferences")
            .activate(with_ui(prefs::open))
            .build(),
        gio::ActionEntry::builder("browser")
            .activate(with_ui(|ui| ui.open_in_browser()))
            .build(),
        gio::ActionEntry::builder("check-updates")
            .activate(with_ui(|ui| ui.check_for_updates()))
            .build(),
        gio::ActionEntry::builder("about")
            .activate(with_ui(|ui| ui.about()))
            .build(),
        gio::ActionEntry::builder("quit")
            .activate(|_: &adw::Application, _, _| {
                tracing::info!("quit from the window");
                std::process::exit(0);
            })
            .build(),
    ]);
    app.set_accels_for_action("app.preferences", &["<Ctrl>comma"]);
    app.set_accels_for_action("app.quit", &["<Ctrl>q"]);
    app.set_accels_for_action("window.close", &["<Ctrl>w"]);
}

/// The window and the widgets that change.
pub(crate) struct Ui {
    pub core: Arc<App>,
    pub window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    stack: adw::ViewStack,
    error_banner: adw::Banner,
    update_banner: adw::Banner,
    home: pages::Home,
    history: pages::HistoryPage,
    dictionary: pages::Dictionary,
    /// What the window last showed, to update only on a change.
    seen: RefCell<Seen>,
}

#[derive(Default, PartialEq)]
struct Seen {
    state: &'static str,
    hotkey: String,
    error: Option<String>,
    update: Option<crate::update::UpdateStatus>,
    revision: usize,
}

impl Ui {
    fn build(app: &adw::Application, core: Arc<App>) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("hey-listen")
            .default_width(860)
            .default_height(720)
            .hide_on_close(true)
            .build();

        let stack = adw::ViewStack::new();
        let header = adw::HeaderBar::new();
        let switcher = adw::ViewSwitcher::builder()
            .stack(&stack)
            .policy(adw::ViewSwitcherPolicy::Wide)
            .build();
        header.set_title_widget(Some(&switcher));

        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(Some("Preferences"), Some("app.preferences"));
        section.append(Some("Open in Browser"), Some("app.browser"));
        section.append(Some("Check for Updates"), Some("app.check-updates"));
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some("About hey-listen"), Some("app.about"));
        section.append(Some("Quit"), Some("app.quit"));
        menu.append_section(None, &section);
        header.pack_end(
            &gtk::MenuButton::builder()
                .icon_name("open-menu-symbolic")
                .menu_model(&menu)
                .primary(true)
                .tooltip_text("Main Menu")
                .build(),
        );

        let error_banner = adw::Banner::new("");
        let update_banner = adw::Banner::builder().button_label("Update Now").build();

        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&stack));
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.add_top_bar(&error_banner);
        view.add_top_bar(&update_banner);
        view.set_content(Some(&toasts));
        window.set_content(Some(&view));

        let home = pages::Home::new();
        let history = pages::HistoryPage::new();
        let dictionary = pages::Dictionary::new();
        stack.add_titled_with_icon(&home.root, Some("home"), "Home", "go-home-symbolic");
        stack.add_titled_with_icon(
            &history.root,
            Some("history"),
            "History",
            "document-open-recent-symbolic",
        );
        stack.add_titled_with_icon(
            &dictionary.root,
            Some("dictionary"),
            "Dictionary",
            "accessories-dictionary-symbolic",
        );

        let ui = Rc::new(Self {
            core,
            window,
            toasts,
            stack,
            error_banner,
            update_banner,
            home,
            history,
            dictionary,
            seen: RefCell::default(),
        });
        ui.home.connect(&ui);
        ui.history.connect(&ui);
        ui.dictionary.connect(&ui);
        {
            let weak = Rc::downgrade(&ui);
            ui.update_banner.connect_button_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.install_update();
                }
            });
        }
        {
            let weak = Rc::downgrade(&ui);
            glib::timeout_add_local(Duration::from_millis(250), move || match weak.upgrade() {
                Some(ui) => {
                    if ui.window.is_visible() {
                        ui.refresh();
                    }
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            });
        }
        ui
    }

    pub fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }

    pub fn show_page(&self, name: &str) {
        self.stack.set_visible_child_name(name);
    }

    /// Reload everything (when the window is shown).
    fn reload(&self) {
        *self.seen.borrow_mut() = Seen::default();
        self.dictionary.reload(&self.core);
        self.refresh();
    }

    /// Bring the window up to date with the app; cheap when nothing changed.
    fn refresh(&self) {
        let core = &self.core;
        let now = Seen {
            state: core.indicator_state(),
            hotkey: core.hotkey_label(),
            error: core.last_error(),
            update: Some(core.updater.status()),
            revision: core.revision(),
        };
        let mut seen = self.seen.borrow_mut();
        if *seen == now {
            return;
        }
        if seen.state != now.state || seen.hotkey != now.hotkey {
            self.home.show_state(now.state, &now.hotkey);
        }
        if seen.error != now.error {
            self.error_banner.set_title(&glib::markup_escape_text(
                now.error.as_deref().unwrap_or(""),
            ));
            self.error_banner.set_revealed(now.error.is_some());
        }
        if seen.update != now.update
            && let Some(u) = &now.update
        {
            self.show_update(u);
        }
        if seen.revision != now.revision || seen.state.is_empty() {
            self.home.reload(core);
            self.history.reload(core);
        }
        *seen = now;
    }

    fn show_update(&self, u: &crate::update::UpdateStatus) {
        let failed = u
            .error
            .as_deref()
            .filter(|e| !e.starts_with("update check failed"));
        let banner = &self.update_banner;
        match (&u.available, u.installing, failed) {
            (Some(v), true, _) => {
                banner.set_title(&format!("Installing hey-listen {v}…"));
                banner.set_button_label(None);
            }
            (Some(_), false, Some(e)) => {
                banner.set_title(&glib::markup_escape_text(e));
                banner.set_button_label(Some("Try Again"));
            }
            (Some(v), false, None) => {
                banner.set_title(&format!(
                    "hey-listen {v} is available. You have {}.",
                    u.current
                ));
                banner.set_button_label(Some("Update Now"));
            }
            (None, ..) => {}
        }
        banner.set_revealed(u.available.is_some());
    }

    fn install_update(self: &Rc<Self>) {
        let core = self.core.clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // Returns only on failure; on success this process becomes the new version.
            let result = gio::spawn_blocking(move || core.install_update()).await;
            if let (Some(ui), Ok(Err(e))) = (weak.upgrade(), result) {
                ui.toast(&format!("{e:#}"));
            }
        });
    }

    fn check_for_updates(self: &Rc<Self>) {
        let core = self.core.clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || core.updater.check()).await;
            let Some(ui) = weak.upgrade() else { return };
            match result {
                Ok(Ok(None)) => ui.toast(&format!(
                    "hey-listen {} is the newest version",
                    crate::update::CURRENT
                )),
                Ok(Ok(Some(_))) => {} // the banner says so
                Ok(Err(e)) => ui.toast(&format!("Could not check for updates: {e:#}")),
                Err(_) => {}
            }
        });
    }

    fn open_in_browser(&self) {
        let Some(url) = self.core.dashboard_url() else {
            self.toast("The web dashboard is off ([ui] enabled in the config)");
            return;
        };
        gtk::UriLauncher::new(&url).launch(Some(&self.window), gio::Cancellable::NONE, |r| {
            if let Err(e) = r {
                tracing::warn!("could not open the browser: {e}");
            }
        });
    }

    fn about(&self) {
        adw::AboutDialog::builder()
            .application_name("hey-listen")
            .application_icon(APP_ID)
            .version(crate::update::CURRENT)
            .comments("Local hold-to-talk dictation")
            .website(REPO)
            .issue_url(format!("{REPO}/issues"))
            .license_type(gtk::License::MitX11)
            .build()
            .present(Some(&self.window));
    }
}
