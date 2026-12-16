//! The window's pages: Home (state, stats, words per day, recent), History and
//! Dictionary.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use adw::prelude::*;

use super::Ui;
use super::chart::Chart;
use crate::app::App;
use crate::history::{Entry, Stats};

const RECENT: usize = 5;
/// The app's mark (installed by `icons`), recolored to the text color.
const READY_ICON: &str = "io.github.mlkrueger.HeyListen-symbolic";
const HISTORY_LIMIT: usize = 300;

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder()
        .maximum_size(820)
        .child(child)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build()
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .css_classes(classes.iter().map(|c| c.to_string()).collect::<Vec<_>>())
        .build()
}

fn heading(text: &str) -> gtk::Label {
    label(text, &["heading"])
}

/// "Dec 16, 2:15 PM" from the history's "2026-12-16T14:15:56".
fn when(time: &str) -> String {
    time.parse::<jiff::civil::DateTime>()
        .map(|t| t.strftime("%b %-d, %-I:%M %p").to_string())
        .unwrap_or_else(|_| time.to_owned())
}

/// A dictation as a list row: the text, when and how long, the words as spoken
/// if cleanup changed them; Copy and (with `on_delete`) Delete buttons.
fn entry_row(ui: &Rc<Ui>, e: &Entry, on_delete: Option<Rc<dyn Fn(usize)>>) -> adw::ActionRow {
    let mut subtitle = when(&e.time);
    if let Some(d) = e.duration {
        subtitle.push_str(&format!(" · {d:.0}s"));
    }
    subtitle.push_str(&format!(" · {} words", e.words));
    if e.raw != e.text {
        subtitle.push_str(&format!("\nSaid: {}", e.raw));
    }
    let row = adw::ActionRow::builder()
        .title(&e.text)
        .subtitle(&subtitle)
        .use_markup(false)
        .title_lines(0)
        .subtitle_lines(0)
        .build();

    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copy")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let (text, weak) = (e.text.clone(), Rc::downgrade(ui));
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&text);
            if let Some(ui) = weak.upgrade() {
                ui.toast("Copied");
            }
        });
    }
    row.add_suffix(&copy);
    if let Some(on_delete) = on_delete {
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let id = e.id;
        delete.connect_clicked(move |_| on_delete(id));
        row.add_suffix(&delete);
    }
    row
}

fn state_text(state: &str, hotkey: &str) -> (&'static str, &'static str, String) {
    let hint = format!("Hold {hotkey} to dictate. Double-tap for hands-free.");
    match state {
        "recording" => ("media-record-symbolic", "Listening…", hint),
        "locked" => (
            "media-record-symbolic",
            "Listening hands-free",
            format!("Tap {hotkey} to stop."),
        ),
        "processing" => ("content-loading-symbolic", "Transcribing…", hint),
        "loading" => ("content-loading-symbolic", "Loading the model…", hint),
        "no_speech" => (
            "microphone-sensitivity-muted-symbolic",
            "No speech heard",
            hint,
        ),
        _ => (READY_ICON, "Ready", hint),
    }
}

fn format_minutes(m: f64) -> (String, &'static str) {
    if m < 1.0 {
        (format!("{:.0}", m * 60.0), "sec")
    } else if m < 10.0 {
        (format!("{m:.1}"), "min")
    } else if m < 60.0 {
        (format!("{m:.0}"), "min")
    } else {
        (format!("{:.1}", m / 60.0), "hr")
    }
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

struct Tile {
    value: gtk::Label,
    unit: gtk::Label,
}

impl Tile {
    fn new(parent: &gtk::FlowBox, caption: &str, tooltip: Option<&str>) -> Self {
        let value = label("–", &["title-1", "numeric"]);
        let unit = label("", &["dim-label"]);
        unit.set_valign(gtk::Align::Baseline);
        value.set_valign(gtk::Align::Baseline);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        line.append(&value);
        line.append(&unit);
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .css_classes(["card"])
            .build();
        card.set_margin_top(0);
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(14)
            .margin_end(14)
            .build();
        inner.append(&label(caption, &["caption", "dim-label"]));
        inner.append(&line);
        card.append(&inner);
        if let Some(t) = tooltip {
            card.set_tooltip_text(Some(t));
        }
        parent.append(&card);
        Self { value, unit }
    }

    fn set(&self, value: &str, unit: &str) {
        self.value.set_label(value);
        self.unit.set_label(unit);
    }
}

pub(crate) struct Home {
    pub root: gtk::ScrolledWindow,
    state_icon: gtk::Image,
    state_title: gtk::Label,
    state_hint: gtk::Label,
    tiles: [Tile; 5],
    chart: Chart,
    recent: gtk::ListBox,
    recent_empty: gtk::Label,
    see_all: gtk::Button,
    ui: RefCell<Weak<Ui>>,
}

impl Home {
    pub fn new() -> Self {
        let page = gtk::Box::new(gtk::Orientation::Vertical, 18);

        let state_icon = gtk::Image::builder().pixel_size(32).build();
        let state_title = label("", &["title-2"]);
        let state_hint = label("", &["dim-label"]);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        words.append(&state_title);
        words.append(&state_hint);
        let state = gtk::Box::builder().spacing(14).margin_start(4).build();
        state.append(&state_icon);
        state.append(&words);
        page.append(&state);

        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .min_children_per_line(2)
            .max_children_per_line(5)
            .column_spacing(12)
            .row_spacing(12)
            .homogeneous(true)
            .build();
        let tiles = [
            Tile::new(&flow, "Words this week", None),
            Tile::new(&flow, "Total words", None),
            Tile::new(&flow, "Average speed", None),
            Tile::new(
                &flow,
                "Time saved",
                Some("Estimated: typing these words at 40 wpm, minus the time spent speaking"),
            ),
            Tile::new(&flow, "Day streak", None),
        ];
        page.append(&flow);

        let chart = Chart::new();
        let chart_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["card"])
            .build();
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_top(14)
            .margin_bottom(14)
            .margin_start(16)
            .margin_end(16)
            .build();
        inner.append(&heading("Words per day"));
        inner.append(&label("Last 30 days", &["caption", "dim-label"]));
        inner.append(&chart.root);
        chart_card.append(&inner);
        page.append(&chart_card);

        let recent_head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let title = heading("Recent");
        title.set_hexpand(true);
        recent_head.append(&title);
        let see_all = gtk::Button::builder()
            .label("See All")
            .css_classes(["flat"])
            .build();
        recent_head.append(&see_all);
        let recent = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let recent_empty = label("Your dictations show up here.", &["dim-label"]);
        let recent_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        recent_box.append(&recent_head);
        recent_box.append(&recent);
        recent_box.append(&recent_empty);
        page.append(&recent_box);

        Self {
            root: scrolled(&page),
            state_icon,
            state_title,
            state_hint,
            tiles,
            chart,
            recent,
            recent_empty,
            see_all,
            ui: RefCell::default(),
        }
    }

    pub fn connect(&self, ui: &Rc<Ui>) {
        *self.ui.borrow_mut() = Rc::downgrade(ui);
        let weak = Rc::downgrade(ui);
        self.see_all.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.show_page("history");
            }
        });
    }

    pub fn show_state(&self, state: &str, hotkey: &str) {
        let (icon, title, hint) = state_text(state, hotkey);
        self.state_icon.set_icon_name(Some(icon));
        let recording = matches!(state, "recording" | "locked");
        if recording {
            self.state_icon.add_css_class("error");
        } else {
            self.state_icon.remove_css_class("error");
        }
        self.state_title.set_label(title);
        self.state_hint.set_label(&hint);
    }

    pub fn reload(&self, core: &Arc<App>) {
        let stats: Stats = core.history.stats(30);
        let [week, total, speed, saved, streak] = &self.tiles;
        week.set(&thousands(stats.words_7d), "");
        total.set(&thousands(stats.total_words), "");
        match stats.avg_wpm {
            Some(w) => speed.set(&format!("{w:.0}"), "wpm"),
            None => speed.set("–", ""),
        }
        let (v, unit) = format_minutes(stats.minutes_saved);
        saved.set(&v, unit);
        streak.set(
            &stats.streak_days.to_string(),
            if stats.streak_days == 1 {
                "day"
            } else {
                "days"
            },
        );
        self.chart.set_data(stats.daily);

        let ui = self.ui.borrow().upgrade();
        self.recent.remove_all();
        let mut entries = core.history.entries();
        entries.reverse();
        entries.truncate(RECENT);
        self.recent_empty.set_visible(entries.is_empty());
        self.recent.set_visible(!entries.is_empty());
        self.see_all.set_visible(!entries.is_empty());
        if let Some(ui) = ui {
            for e in &entries {
                self.recent.append(&entry_row(&ui, e, None));
            }
        }
    }
}

pub(crate) struct HistoryPage {
    pub root: gtk::Box,
    search: gtk::SearchEntry,
    list: gtk::ListBox,
    note: gtk::Label,
    content: gtk::Stack,
    ui: RefCell<Weak<Ui>>,
}

impl HistoryPage {
    pub fn new() -> Self {
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search dictations")
            .hexpand(true)
            .build();
        let bar = adw::Clamp::builder()
            .maximum_size(820)
            .child(&search)
            .margin_top(12)
            .margin_start(12)
            .margin_end(12)
            .build();

        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .valign(gtk::Align::Start)
            .build();
        let note = label("", &["caption", "dim-label"]);
        note.set_halign(gtk::Align::Center);
        let inner = gtk::Box::new(gtk::Orientation::Vertical, 12);
        inner.append(&list);
        inner.append(&note);

        let empty = adw::StatusPage::builder()
            .icon_name("document-open-recent-symbolic")
            .title("No Dictations Yet")
            .description("Hold the hotkey and speak. What you say shows up here.")
            .vexpand(true)
            .build();
        let content = gtk::Stack::new();
        content.add_named(&scrolled(&inner), Some("list"));
        content.add_named(&empty, Some("empty"));

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&bar);
        root.append(&content);
        Self {
            root,
            search,
            list,
            note,
            content,
            ui: RefCell::default(),
        }
    }

    pub fn connect(&self, ui: &Rc<Ui>) {
        *self.ui.borrow_mut() = Rc::downgrade(ui);
        let weak = Rc::downgrade(ui);
        self.search.connect_search_changed(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.history.reload(&ui.core);
            }
        });
    }

    pub fn reload(&self, core: &Arc<App>) {
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        let query = self.search.text().to_lowercase();
        let mut entries = core.history.entries();
        entries.reverse();
        let all = entries.len();
        if !query.is_empty() {
            entries.retain(|e| {
                e.text.to_lowercase().contains(&query) || e.raw.to_lowercase().contains(&query)
            });
        }
        let found = entries.len();
        entries.truncate(HISTORY_LIMIT);

        self.list.remove_all();
        let on_delete: Rc<dyn Fn(usize)> = {
            let weak = Rc::downgrade(&ui);
            Rc::new(move |id| {
                let Some(ui) = weak.upgrade() else { return };
                match ui.core.history.delete(id) {
                    Ok(_) => {
                        ui.history.reload(&ui.core);
                        ui.home.reload(&ui.core);
                        ui.toast("Deleted");
                    }
                    Err(e) => ui.toast(&format!("Could not delete: {e:#}")),
                }
            })
        };
        for e in &entries {
            self.list
                .append(&entry_row(&ui, e, Some(on_delete.clone())));
        }
        self.list.set_visible(!entries.is_empty());
        self.note.set_label(&match (query.is_empty(), found) {
            (false, 0) => "Nothing matches".to_owned(),
            (_, n) if n > HISTORY_LIMIT => format!("Showing the newest {HISTORY_LIMIT} of {n}"),
            _ => String::new(),
        });
        self.note.set_visible(!self.note.label().is_empty());
        self.content
            .set_visible_child_name(if all == 0 { "empty" } else { "list" });
    }
}

pub(crate) struct Dictionary {
    pub root: adw::PreferencesPage,
    add: adw::EntryRow,
    list: gtk::ListBox,
    ui: RefCell<Weak<Ui>>,
}

impl Dictionary {
    pub fn new() -> Self {
        let root = adw::PreferencesPage::new();
        let group = adw::PreferencesGroup::builder()
            .title("Dictionary")
            .description(
                "Names, jargon and spellings Whisper should know. They are given to \
                 it as hints with every dictation, and to the cleanup model.",
            )
            .build();
        let add = adw::EntryRow::builder()
            .title("Add a word or phrase")
            .show_apply_button(true)
            .build();
        let adder = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        adder.append(&add);
        group.add(&adder);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .margin_top(12)
            .build();
        group.add(&list);
        root.add(&group);
        Self {
            root,
            add,
            list,
            ui: RefCell::default(),
        }
    }

    pub fn connect(&self, ui: &Rc<Ui>) {
        *self.ui.borrow_mut() = Rc::downgrade(ui);
        let weak = Rc::downgrade(ui);
        self.add.connect_apply(move |row| {
            let Some(ui) = weak.upgrade() else { return };
            let word = row.text().trim().to_owned();
            if word.is_empty() {
                return;
            }
            let mut words = ui.core.vocabulary();
            if words.iter().any(|w| w.eq_ignore_ascii_case(&word)) {
                ui.toast(&format!("“{word}” is already in the dictionary"));
                return;
            }
            words.push(word);
            ui.dictionary.save(&ui, words);
            row.set_text("");
        });
    }

    fn save(&self, ui: &Rc<Ui>, words: Vec<String>) {
        if let Err(e) = ui.core.set_vocabulary(words) {
            ui.toast(&format!("Could not save: {e:#}"));
        }
        self.reload(&ui.core);
    }

    pub fn reload(&self, core: &Arc<App>) {
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        self.list.remove_all();
        let words = core.vocabulary();
        self.list.set_visible(!words.is_empty());
        for (i, word) in words.iter().enumerate() {
            let row = adw::ActionRow::builder()
                .title(word)
                .use_markup(false)
                .build();
            let remove = gtk::Button::builder()
                .icon_name("list-remove-symbolic")
                .tooltip_text("Remove")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let weak = Rc::downgrade(&ui);
            remove.connect_clicked(move |_| {
                let Some(ui) = weak.upgrade() else { return };
                let mut words = ui.core.vocabulary();
                if i < words.len() {
                    words.remove(i);
                }
                ui.dictionary.save(&ui, words);
            });
            row.add_suffix(&remove);
            self.list.append(&row);
        }
    }
}
