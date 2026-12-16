//! Preferences: the same settings as the dashboard's Settings page. Each change is
//! applied and saved at once.

use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};

use super::Ui;
use crate::app::Settings;
use crate::cleanup::BUILTIN_MODELS;
use crate::config::{CleanupBackend, CleanupStyle};

const WHISPER_MODELS: &[(&str, &str)] = &[
    ("large-v3-turbo", "large-v3-turbo (default)"),
    ("large-v3", "large-v3 (most accurate, slower)"),
    ("medium", "medium"),
    ("small", "small"),
    ("base", "base"),
];
const STYLES: &[(CleanupStyle, &str)] = &[
    (CleanupStyle::Standard, "Standard"),
    (CleanupStyle::Professional, "Professional"),
    (CleanupStyle::Casual, "Casual"),
];
const BACKENDS: &[(CleanupBackend, &str)] = &[
    (CleanupBackend::Builtin, "Built In"),
    (CleanupBackend::Ollama, "Ollama"),
];

/// Apply a change in the background (a new model loads), then report errors.
fn apply(ui: &Rc<Ui>, change: impl FnOnce(&mut Settings) + Send + 'static) {
    let core = ui.core.clone();
    let weak = Rc::downgrade(ui);
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            let mut s = core.settings();
            change(&mut s);
            core.apply_settings(s)
        })
        .await;
        if let (Some(ui), Ok(Err(e))) = (weak.upgrade(), result) {
            ui.toast(&format!("{e:#}"));
        }
    });
}

/// A drop-down row over (value, label) pairs; `current` is selected, and added
/// first when it is not one of them (a model set in the config by hand).
fn combo<T: Clone + PartialEq + 'static>(
    title: &str,
    subtitle: &str,
    options: &[(T, String)],
    current: &T,
) -> (adw::ComboRow, Vec<T>) {
    let values: Vec<T> = options.iter().map(|(v, _)| v.clone()).collect();
    let labels: Vec<&str> = options.iter().map(|(_, l)| l.as_str()).collect();
    let row = adw::ComboRow::builder()
        .title(title)
        .subtitle(subtitle)
        .model(&gtk::StringList::new(&labels))
        .build();
    if let Some(i) = values.iter().position(|v| v == current) {
        row.set_selected(i as u32);
    }
    (row, values)
}

/// "Granite 4.0 micro (IBM, 2.1 GB)" -> "Granite 4.0 micro, 2.1 GB": short enough
/// for the row.
fn short_model_label(label: &str) -> String {
    match label.split_once(" (") {
        Some((name, rest)) => {
            let size = rest.trim_end_matches(')').split(", ").nth(1);
            size.map_or(name.to_owned(), |size| format!("{name}, {size}"))
        }
        None => label.to_owned(),
    }
}

fn switch(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder()
        .title(title)
        .subtitle(subtitle)
        .active(active)
        .build()
}

fn entry(title: &str, text: &str) -> adw::EntryRow {
    adw::EntryRow::builder()
        .title(title)
        .text(text)
        .show_apply_button(true)
        .build()
}

pub(crate) fn open(ui: &Rc<Ui>) {
    let s = ui.core.settings();
    let dialog = adw::PreferencesDialog::builder()
        .search_enabled(false)
        .build();

    // ---- General -----------------------------------------------------------
    let general = adw::PreferencesPage::builder()
        .title("General")
        .icon_name("preferences-system-symbolic")
        .build();

    let dictation = adw::PreferencesGroup::builder().title("Dictation").build();
    let hotkey = adw::ActionRow::builder()
        .title("Hotkey")
        .subtitle(crate::hotkey::label(&s.hotkey))
        .build();
    let change = gtk::Button::builder()
        .label("Change…")
        .valign(gtk::Align::Center)
        .build();
    hotkey.add_suffix(&change);
    {
        let (weak, row) = (Rc::downgrade(ui), hotkey.clone());
        let dialog = dialog.clone();
        change.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                record_hotkey(&ui, &dialog, &row);
            }
        });
    }
    dictation.add(&hotkey);

    let min_hold = adw::SpinRow::builder()
        .title("Minimum hold")
        .subtitle("Seconds. Shorter presses are ignored as taps.")
        .adjustment(&gtk::Adjustment::new(
            s.min_duration,
            0.05,
            5.0,
            0.05,
            0.25,
            0.0,
        ))
        .digits(2)
        .build();
    {
        let weak = Rc::downgrade(ui);
        min_hold.connect_value_notify(move |row| {
            let v = row.value();
            if let Some(ui) = weak.upgrade() {
                apply(&ui, move |s| s.min_duration = v);
            }
        });
    }
    dictation.add(&min_hold);

    let sounds = switch("Sounds", "Chime when recording starts and stops", s.sounds);
    on_switch(ui, &sounds, |s, v| s.sounds = v);
    dictation.add(&sounds);
    general.add(&dictation);

    let transcription = adw::PreferencesGroup::builder()
        .title("Transcription")
        .build();
    let mut models: Vec<(String, String)> = WHISPER_MODELS
        .iter()
        .map(|(v, l)| (v.to_string(), l.to_string()))
        .collect();
    if !models.iter().any(|(v, _)| *v == s.model) {
        models.insert(0, (s.model.clone(), s.model.clone()));
    }
    let (model, model_values) = combo(
        "Whisper model",
        "Loads in a few seconds (downloads the first time)",
        &models,
        &s.model,
    );
    on_combo(ui, &model, model_values, |s, v| s.model = v);
    transcription.add(&model);

    let language = entry("Language (a code like en, or empty to detect)", &s.language);
    {
        let weak = Rc::downgrade(ui);
        language.connect_apply(move |row| {
            let v = row.text().trim().to_owned();
            if let Some(ui) = weak.upgrade() {
                apply(&ui, move |s| s.language = v);
            }
        });
    }
    transcription.add(&language);
    general.add(&transcription);

    let output = adw::PreferencesGroup::builder().title("Output").build();
    let paste_key = entry(
        "Paste key (shift+insert works in terminals too)",
        &s.paste_key,
    );
    {
        let weak = Rc::downgrade(ui);
        paste_key.connect_apply(move |row| {
            let v = row.text().trim().to_owned();
            if let Some(ui) = weak.upgrade() {
                apply(&ui, move |s| s.paste_key = v);
            }
        });
    }
    output.add(&paste_key);
    let space = switch("Add a trailing space", "", s.append_space);
    on_switch(ui, &space, |s, v| s.append_space = v);
    output.add(&space);
    let restore = switch(
        "Restore the clipboard",
        "Put back what you had copied after pasting",
        s.restore_clipboard,
    );
    on_switch(ui, &restore, |s, v| s.restore_clipboard = v);
    output.add(&restore);
    general.add(&output);
    dialog.add(&general);

    // ---- AI cleanup ----------------------------------------------------------
    let cleanup_page = adw::PreferencesPage::builder()
        .title("AI Cleanup")
        .name("cleanup")
        .icon_name("edit-clear-all-symbolic")
        .build();
    let cleanup = adw::PreferencesGroup::builder()
        .title("AI Cleanup")
        .description(
            "Removes filler words and applies “no wait, I meant…” corrections, \
             with a small AI model on this computer.",
        )
        .build();
    let enabled = switch("Clean up transcripts", "", s.cleanup_enabled);
    on_switch(ui, &enabled, |s, v| s.cleanup_enabled = v);
    cleanup.add(&enabled);

    let backends: Vec<_> = BACKENDS.iter().map(|(v, l)| (*v, l.to_string())).collect();
    let (backend, backend_values) = combo(
        "Run the model with",
        "Built in needs nothing else installed",
        &backends,
        &s.cleanup_backend,
    );
    on_combo(ui, &backend, backend_values.clone(), |s, v| {
        s.cleanup_backend = v
    });
    cleanup.add(&backend);

    let styles: Vec<_> = STYLES.iter().map(|(v, l)| (*v, l.to_string())).collect();
    let (style, style_values) = combo(
        "Style",
        "Standard keeps your wording. Professional reads like work writing, casual like a chat.",
        &styles,
        &s.cleanup_style,
    );
    on_combo(ui, &style, style_values, |s, v| s.cleanup_style = v);
    cleanup.add(&style);

    let mut builtins: Vec<(String, String)> = BUILTIN_MODELS
        .iter()
        .map(|m| (m.id.to_string(), short_model_label(m.label)))
        .collect();
    if !builtins.iter().any(|(v, _)| *v == s.cleanup_builtin_model) {
        builtins.insert(
            0,
            (
                s.cleanup_builtin_model.clone(),
                s.cleanup_builtin_model.clone(),
            ),
        );
    }
    let (builtin, builtin_values) = combo(
        "Model",
        "Downloaded the first time it is used",
        &builtins,
        &s.cleanup_builtin_model,
    );
    on_combo(ui, &builtin, builtin_values, |s, v| {
        s.cleanup_builtin_model = v
    });
    cleanup.add(&builtin);

    let ollama_model = entry("Ollama model", &s.cleanup_model);
    {
        let weak = Rc::downgrade(ui);
        ollama_model.connect_apply(move |row| {
            let v = row.text().trim().to_owned();
            if let Some(ui) = weak.upgrade() {
                apply(&ui, move |s| s.cleanup_model = v);
            }
        });
    }
    cleanup.add(&ollama_model);
    let ollama_url = entry("Ollama URL", &s.ollama_url);
    {
        let weak = Rc::downgrade(ui);
        ollama_url.connect_apply(move |row| {
            let v = row.text().trim().to_owned();
            if let Some(ui) = weak.upgrade() {
                apply(&ui, move |s| s.ollama_url = v);
            }
        });
    }
    cleanup.add(&ollama_url);

    // Show the rows for the chosen backend only.
    let show_backend = {
        let (builtin, ollama_model, ollama_url) =
            (builtin.clone(), ollama_model.clone(), ollama_url.clone());
        move |b: CleanupBackend| {
            builtin.set_visible(b == CleanupBackend::Builtin);
            ollama_model.set_visible(b == CleanupBackend::Ollama);
            ollama_url.set_visible(b == CleanupBackend::Ollama);
        }
    };
    show_backend(s.cleanup_backend);
    backend.connect_selected_notify(move |row| {
        if let Some(b) = backend_values.get(row.selected() as usize) {
            show_backend(*b);
        }
    });

    // Why cleanup is not working, if it is on and something is missing.
    let problem = adw::PreferencesGroup::new();
    let problem_row = adw::ActionRow::builder()
        .title("Cleanup is not working")
        .use_markup(false)
        .subtitle_lines(0)
        .visible(false)
        .build();
    problem_row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
    problem.add(&problem_row);
    {
        let core = ui.core.clone();
        let row = problem_row.clone();
        let check = move || {
            let core = core.clone();
            let row = row.clone();
            glib::spawn_future_local(async move {
                let status = gio::spawn_blocking(move || core.status()).await;
                let problem = status
                    .ok()
                    .and_then(|s| s.cleanup_enabled.then_some(s.cleanup_problem).flatten());
                row.set_subtitle(problem.as_deref().unwrap_or(""));
                row.set_visible(problem.is_some());
            });
        };
        check();
        // Again after a change, once the new settings are in.
        let again = check.clone();
        enabled.connect_active_notify(move |_| {
            let again = again.clone();
            glib::timeout_add_local_once(Duration::from_millis(600), again);
        });
        backend.connect_selected_notify(move |_| {
            let check = check.clone();
            glib::timeout_add_local_once(Duration::from_millis(600), check);
        });
    }

    cleanup_page.add(&cleanup);
    cleanup_page.add(&problem);
    dialog.add(&cleanup_page);

    dialog.present(Some(&ui.window));
}

fn on_switch(ui: &Rc<Ui>, row: &adw::SwitchRow, set: fn(&mut Settings, bool)) {
    let weak = Rc::downgrade(ui);
    row.connect_active_notify(move |row| {
        let v = row.is_active();
        if let Some(ui) = weak.upgrade() {
            apply(&ui, move |s| set(s, v));
        }
    });
}

fn on_combo<T: Clone + Send + 'static>(
    ui: &Rc<Ui>,
    row: &adw::ComboRow,
    values: Vec<T>,
    set: fn(&mut Settings, T),
) {
    let weak = Rc::downgrade(ui);
    row.connect_selected_notify(move |row| {
        let Some(v) = values.get(row.selected() as usize).cloned() else {
            return;
        };
        if let Some(ui) = weak.upgrade() {
            apply(&ui, move |s| set(s, v));
        }
    });
}

/// Record a new hotkey from the keyboard: the daemon watches the keys while the
/// dialog is up, and saves what was pressed.
fn record_hotkey(ui: &Rc<Ui>, parent: &adw::PreferencesDialog, row: &adw::ActionRow) {
    if let Err(e) = ui.core.begin_hotkey_capture() {
        ui.toast(&format!("{e:#}"));
        return;
    }
    let alert = adw::AlertDialog::builder()
        .heading("Press the New Hotkey")
        .body("Hold one key, or several together, then let go. Esc cancels.")
        .build();
    alert.add_response("cancel", "Cancel");
    alert.set_close_response("cancel");
    {
        let core = ui.core.clone();
        alert.connect_response(None, move |_, _| core.end_hotkey_capture());
    }

    let (core, weak, row, a) = (
        ui.core.clone(),
        Rc::downgrade(ui),
        row.clone(),
        alert.clone(),
    );
    glib::timeout_add_local(Duration::from_millis(50), move || {
        let status = core.hotkey_capture();
        if let Some(hotkey) = &status.hotkey {
            core.end_hotkey_capture();
            row.set_subtitle(status.label.as_deref().unwrap_or(hotkey));
            if let Some(ui) = weak.upgrade() {
                let hotkey = hotkey.clone();
                apply(&ui, move |s| s.hotkey = hotkey);
            }
            a.close();
            return glib::ControlFlow::Break;
        }
        if !status.active {
            // Esc or Cancel.
            a.close();
            return glib::ControlFlow::Break;
        }
        if let Some(e) = &status.error {
            // The recording starts over by itself.
            a.set_body(&format!("{e} Try another, or press Esc."));
            return glib::ControlFlow::Continue;
        }
        if !status.held.is_empty() {
            a.set_body(&format!("{}…", status.held));
        }
        glib::ControlFlow::Continue
    });
    alert.present(Some(parent));
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_model_labels() {
        assert_eq!(
            super::short_model_label("Granite 4.0 micro (IBM, 2.1 GB)"),
            "Granite 4.0 micro, 2.1 GB"
        );
        assert_eq!(
            super::short_model_label("Qwen 2.5 1.5B (Alibaba, 1.0 GB, smallest)"),
            "Qwen 2.5 1.5B, 1.0 GB"
        );
        assert_eq!(super::short_model_label("plain"), "plain");
    }
}
