//! macOS paste: put the text on the pasteboard, then send the paste key (Cmd+V) as
//! synthetic key events. Sending keys needs the Accessibility permission
//! (System Settings > Privacy & Security).

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};

use super::{Inserted, Paster, prepare};
use crate::config::OutputConfig;
use crate::macos_sys::*;

/// A parsed paste key: modifier flags plus one virtual keycode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    flags: u64,
    key: u16,
}

/// Virtual keycodes by key position on an ANSI keyboard.
fn key_code(name: &str) -> Option<u16> {
    Some(match name {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "o" => 31,
        "u" => 32,
        "i" => 34,
        "p" => 35,
        "l" => 37,
        "j" => 38,
        "k" => 40,
        "n" => 45,
        "m" => 46,
        _ => return None,
    })
}

/// Parse "cmd+v", "cmd+shift+v" etc.
pub fn parse_combo(combo: &str) -> Result<Combo> {
    let (mut flags, mut key) = (0u64, None);
    for part in combo.to_lowercase().split('+') {
        match part.trim() {
            "cmd" | "command" | "super" | "meta" => flags |= kCGEventFlagMaskCommand,
            "shift" => flags |= kCGEventFlagMaskShift,
            "alt" | "option" | "opt" => flags |= kCGEventFlagMaskAlternate,
            "ctrl" | "control" => flags |= kCGEventFlagMaskControl,
            other => {
                let code = key_code(other).ok_or_else(|| {
                    anyhow!("unknown key {other:?} in paste_key {combo:?}; on macOS use \"cmd+v\"")
                })?;
                if key.replace(code).is_some() {
                    bail!("paste_key {combo:?} has more than one non-modifier key");
                }
            }
        }
    }
    let key = key.ok_or_else(|| anyhow!("paste_key {combo:?} has no key; use \"cmd+v\""))?;
    Ok(Combo { flags, key })
}

pub fn has_permission() -> bool {
    unsafe { CGPreflightPostEventAccess() }
}

pub fn copy_to_clipboard(text: &str) -> Result<()> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text))
        .context("copying to the pasteboard")
}

/// Whether the element with keyboard focus takes text.
#[derive(Debug, PartialEq, Eq)]
enum Focus {
    Text,
    /// Clearly not a text field; the string says what it is, for the log.
    NotText(String),
    /// Can't tell (the app doesn't describe itself to macOS, or uses its own
    /// controls). Paste anyway: pasting into nothing is harmless, and refusing to
    /// paste into a working editor is not.
    Unknown(String),
}

/// Controls that never take typed or pasted text, even though some (sliders,
/// checkboxes) let their value be set.
const NOT_TEXT_ROLES: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXMenuButton",
    "AXSlider",
    "AXImage",
    "AXLink",
    "AXStaticText",
    "AXToolbar",
    "AXTabGroup",
    "AXMenuBar",
    "AXMenuBarItem",
    "AXMenu",
    "AXMenuItem",
    "AXList",
    "AXOutline",
    "AXBrowser",
];

const TEXT_ROLES: &[&str] = &["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"];

/// Roles that say nothing either way. Apps that do not describe their contents to
/// macOS (many terminals and Electron apps) report just a window; spreadsheets and
/// canvases take pasted text in tables and layout areas.
const UNCLEAR_ROLES: &[&str] = &[
    "AXWindow",
    "AXApplication",
    "AXUnknown",
    "?",
    "AXTable",
    "AXRow",
    "AXCell",
    "AXLayoutArea",
    "AXScrollArea",
];

/// Decide from the focused element's role and whether its value can be set.
/// (Having a text selection proves nothing: Finder's file area and a web page's
/// background both report one.)
fn classify(role: &str, value_settable: bool, in_finder: bool) -> Focus {
    if TEXT_ROLES.contains(&role) {
        Focus::Text
    } else if NOT_TEXT_ROLES.contains(&role) {
        Focus::NotText(role.to_owned())
    } else if value_settable {
        Focus::Text
    } else if in_finder || !UNCLEAR_ROLES.contains(&role) {
        // Finder outside a rename or search field, a web page outside a form
        // field (AXWebArea), a generic group, and so on.
        Focus::NotText(role.to_owned())
    } else {
        Focus::Unknown(role.to_owned())
    }
}

struct CfString(CFStringRef);

impl CfString {
    fn new(s: &str) -> Self {
        let c = std::ffi::CString::new(s).expect("no NUL in attribute names");
        Self(unsafe {
            CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), kCFStringEncodingUTF8)
        })
    }
}

impl Drop for CfString {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

/// Read a CFString (or return None for any other type). Does not release it.
fn cf_to_string(value: *const std::ffi::c_void) -> Option<String> {
    unsafe {
        if value.is_null() || CFGetTypeID(value) != CFStringGetTypeID() {
            return None;
        }
        let mut buf = [0 as std::ffi::c_char; 128];
        (CFStringGetCString(
            value,
            buf.as_mut_ptr(),
            buf.len() as isize,
            kCFStringEncodingUTF8,
        ) != 0)
            .then(|| {
                std::ffi::CStr::from_ptr(buf.as_ptr())
                    .to_string_lossy()
                    .into_owned()
            })
    }
}

fn frontmost_app() -> (String, bool, Option<i32>) {
    let app = objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication();
    let name = app
        .as_ref()
        .and_then(|a| a.localizedName())
        .map(|n| n.to_string())
        .unwrap_or_else(|| "?".into());
    let pid = app.as_ref().map(|a| a.processIdentifier());
    let finder = app
        .and_then(|a| a.bundleIdentifier())
        .is_some_and(|id| id.to_string() == "com.apple.finder");
    (name, finder, pid)
}

/// What has focus right now and what a dictation would do there, for `doctor`.
pub fn describe_focus() -> String {
    match focus() {
        Focus::Text => "a text field: would paste".into(),
        Focus::Unknown(what) => format!("{what}: unclear, would paste anyway"),
        Focus::NotText(what) => format!("{what}: not a text field, would offer to copy"),
    }
}

/// Ask the Accessibility API what has keyboard focus. Uses the same permission as
/// sending the paste key.
fn focus() -> Focus {
    let (app, in_finder, pid) = frontmost_app();
    unsafe {
        // Ask the frontmost app first: the system-wide element often fails with
        // "cannot complete". Either way, a busy app must not hold up the paste.
        let mut element: *const std::ffi::c_void = std::ptr::null();
        let mut err = -1;
        let sources = [
            pid.map(|p| AXUIElementCreateApplication(p)),
            Some(AXUIElementCreateSystemWide()),
        ];
        for source in sources.into_iter().flatten() {
            if element.is_null() {
                AXUIElementSetMessagingTimeout(source, 0.3);
                err = AXUIElementCopyAttributeValue(
                    source,
                    CfString::new("AXFocusedUIElement").0,
                    &mut element,
                );
            }
            CFRelease(source);
        }
        if err != kAXErrorSuccess || element.is_null() {
            return if in_finder {
                Focus::NotText(format!("{app}: nothing focused"))
            } else {
                Focus::Unknown(format!("{app}: no focused element (error {err})"))
            };
        }
        let mut role_ref = std::ptr::null();
        AXUIElementCopyAttributeValue(element, CfString::new("AXRole").0, &mut role_ref);
        let role = cf_to_string(role_ref).unwrap_or_else(|| "?".into());
        if !role_ref.is_null() {
            CFRelease(role_ref);
        }
        let mut settable = 0u8;
        AXUIElementIsAttributeSettable(element, CfString::new("AXValue").0, &mut settable);
        CFRelease(element);
        match classify(&role, settable != 0, in_finder) {
            Focus::Text => Focus::Text,
            Focus::NotText(r) => Focus::NotText(format!("{app}: {r}")),
            Focus::Unknown(r) => Focus::Unknown(format!("{app}: {r}")),
        }
    }
}

pub struct MacPaster {
    combo: Combo,
    cfg: OutputConfig,
    asked: bool,
}

impl MacPaster {
    pub fn new(cfg: &OutputConfig) -> Result<Self> {
        let combo = parse_combo(&cfg.paste_key)?;
        let mut p = Self {
            combo,
            cfg: cfg.clone(),
            asked: false,
        };
        // Ask at startup, so the prompt doesn't first appear in the middle of a dictation.
        if !has_permission() {
            p.request_permission();
        }
        Ok(p)
    }

    fn request_permission(&mut self) {
        if !self.asked {
            self.asked = true;
            // Shows the system prompt once and adds this app to the Accessibility list.
            unsafe { CGRequestPostEventAccess() };
        }
        tracing::error!(
            "pasting needs the Accessibility permission: System Settings > Privacy & \
             Security > Accessibility, enable this app (or the terminal it runs in)"
        );
    }

    fn press_combo(&self) -> Result<()> {
        for down in [true, false] {
            unsafe {
                let ev = CGEventCreateKeyboardEvent(std::ptr::null_mut(), self.combo.key, down);
                if ev.is_null() {
                    bail!("could not create the paste key event");
                }
                // Set the flags outright, so a modifier the user is still holding
                // (the hotkey itself, say) doesn't turn Cmd+V into something else.
                CGEventSetFlags(ev, self.combo.flags);
                CGEventSetIntegerValueField(ev, kCGEventSourceUserData, SYNTHETIC_EVENT_TAG);
                CGEventPost(kCGHIDEventTap, ev);
                CFRelease(ev);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}

impl Paster for MacPaster {
    fn insert(&mut self, text: &str) -> Result<Inserted> {
        if text.is_empty() {
            return Ok(Inserted::Pasted);
        }
        let text = prepare(text, &self.cfg);
        if self.cfg.check_focus {
            match focus() {
                Focus::Text => {}
                Focus::Unknown(what) => tracing::debug!("focus unclear ({what}); pasting anyway"),
                Focus::NotText(what) => {
                    tracing::info!("no text field has focus ({what}); not pasting");
                    return Ok(Inserted::NoTarget);
                }
            }
        }
        let mut clipboard = arboard::Clipboard::new().context("opening the pasteboard")?;
        // Only text is restored; an image or file on the pasteboard is left replaced.
        let previous = self
            .cfg
            .restore_clipboard
            .then(|| clipboard.get_text().ok())
            .flatten();
        clipboard
            .set_text(text.as_str())
            .context("copying to the pasteboard")?;

        if !has_permission() {
            self.request_permission();
            bail!(
                "no Accessibility permission, so the paste key could not be sent; the \
                 text is on the clipboard, press Cmd+V to paste it"
            );
        }
        std::thread::sleep(Duration::from_millis(30));
        self.press_combo()?;
        tracing::info!(
            "pasted {} chars via {}",
            text.chars().count(),
            self.cfg.paste_key
        );
        if let Some(prev) = previous {
            std::thread::spawn(move || {
                // Give the focused app time to read the pasteboard before putting it back.
                std::thread::sleep(Duration::from_millis(500));
                let restored = arboard::Clipboard::new().and_then(|mut c| c.set_text(prev));
                if let Err(e) = restored {
                    tracing::warn!("restoring clipboard failed: {e}");
                }
            });
        }
        Ok(Inserted::Pasted)
    }

    fn reconfigure(&mut self, cfg: &OutputConfig) -> Result<()> {
        self.combo = parse_combo(&cfg.paste_key)?;
        self.cfg = cfg.clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_paste_combos() {
        assert_eq!(
            parse_combo("cmd+v").unwrap(),
            Combo {
                flags: kCGEventFlagMaskCommand,
                key: 9
            }
        );
        assert_eq!(
            parse_combo("Cmd+Shift+V").unwrap(),
            Combo {
                flags: kCGEventFlagMaskCommand | kCGEventFlagMaskShift,
                key: 9
            }
        );
        assert!(parse_combo("shift+insert").is_err());
        assert!(parse_combo("cmd").is_err());
        assert!(parse_combo("cmd+v+c").is_err());
    }

    #[test]
    fn focus_classification() {
        assert_eq!(classify("AXTextArea", false, false), Focus::Text); // Terminal
        assert_eq!(classify("AXTextField", false, true), Focus::Text); // renaming a file
        assert_eq!(classify("AXGroup", true, false), Focus::Text); // custom editors
        assert!(matches!(
            classify("AXButton", false, false),
            Focus::NotText(_)
        ));
        assert!(matches!(
            classify("AXSlider", true, false),
            Focus::NotText(_)
        ));
        // What Finder's file area and a Chrome page background report.
        assert!(matches!(
            classify("AXGroup", false, true),
            Focus::NotText(_)
        ));
        assert!(matches!(
            classify("AXWebArea", false, false),
            Focus::NotText(_)
        ));
        assert!(matches!(
            classify("AXOutline", false, false),
            Focus::NotText(_)
        ));
        // Terminals and Electron apps often report only a window.
        assert!(matches!(
            classify("AXWindow", false, false),
            Focus::Unknown(_)
        ));
        assert!(matches!(
            classify("AXTable", false, false),
            Focus::Unknown(_)
        ));
    }
}
