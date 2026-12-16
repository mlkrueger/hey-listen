//! macOS indicator: a menu bar icon that is always there, and a pill at the bottom
//! of the screen while recording or transcribing.
//!
//! AppKit must run on the main thread, so the daemon's own loop moves to a
//! background thread and `run` takes over the main one. It polls the app's state a
//! few times a second, which needs no delegate or callbacks from the pipeline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSBox, NSBoxType, NSColor,
    NSEventMask, NSEventType, NSFont, NSFontWeightMedium, NSImage, NSMenu, NSMenuItem, NSPanel, NSScreen, NSStatusBar,
    NSStatusItem, NSStatusWindowLevel, NSTextField, NSTitlePosition, NSVariableStatusItemLength,
    NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};

use crate::app::App;

struct TargetIvars {
    app: Arc<App>,
}

define_class!(
    // Safety: NSObject has no subclassing requirements, and MenuTarget has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetIvars]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(stopRecording:))]
        fn stop_recording(&self, _sender: Option<&AnyObject>) {
            tracing::info!("recording stopped from the menu");
            self.ivars().app.stop_recording();
        }

        #[unsafe(method(copyLast:))]
        fn copy_last(&self, _sender: Option<&AnyObject>) {
            if let Some(text) = self.ivars().app.last_text() {
                copy(&text);
            }
        }

        #[unsafe(method(openDashboard:))]
        fn open_dashboard(&self, _sender: Option<&AnyObject>) {
            if let Some(url) = self.ivars().app.dashboard_url()
                && let Err(e) = std::process::Command::new("open").arg(&url).spawn()
            {
                tracing::warn!("could not open {url}: {e}");
            }
        }
    }

    unsafe impl NSObjectProtocol for MenuTarget {}
);

impl MenuTarget {
    fn new(app: Arc<App>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars { app });
        unsafe { msg_send![super(this), init] }
    }
}

fn copy(text: &str) {
    match crate::output::copy_to_clipboard(text) {
        Ok(()) => tracing::info!("copied {} chars to the clipboard", text.chars().count()),
        Err(e) => tracing::error!("{e:#}"),
    }
}

/// What to show for a state: menu bar symbol, whether it is red, menu bar text,
/// the status line in the menu, and the pill's text (None hides the pill).
struct Look {
    symbol: &'static str,
    alert: bool,
    title: &'static str,
    status: &'static str,
    pill: Option<String>,
}

fn look(state: &str, hotkey: &str) -> Look {
    match state {
        "recording" => Look {
            symbol: "mic.fill",
            alert: true,
            title: "",
            status: "Listening",
            pill: Some("Listening…".into()),
        },
        "locked" => Look {
            symbol: "mic.fill",
            alert: true,
            title: " Hands-free",
            status: "Listening (hands-free)",
            pill: Some(format!("Hands-free: tap {hotkey} to finish")),
        },
        "processing" => Look {
            symbol: "ellipsis.circle",
            alert: false,
            title: "",
            status: "Transcribing",
            pill: Some("Transcribing…".into()),
        },
        "unpasted" => Look {
            symbol: "exclamationmark.circle",
            alert: false,
            title: "",
            status: "Not pasted (no text field)",
            pill: Some("No text field selected. Click to copy".into()),
        },
        "no_speech" => Look {
            symbol: "mic",
            alert: false,
            title: "",
            status: "Ready",
            pill: Some("Didn't hear any speech".into()),
        },
        "copied" => Look {
            symbol: "mic",
            alert: false,
            title: "",
            status: "Ready",
            pill: Some("Copied. Paste with ⌘V".into()),
        },
        "loading" => Look {
            symbol: "arrow.down.circle",
            alert: false,
            title: "",
            status: "Loading model",
            pill: None,
        },
        _ => Look {
            symbol: "mic",
            alert: false,
            title: "",
            status: "Ready",
            pill: None,
        },
    }
}

/// "KEY_RIGHTALT" -> "Right Option".
fn key_label(name: &str) -> &str {
    match name {
        "KEY_FN" => "Fn",
        "KEY_RIGHTALT" => "Right Option",
        "KEY_RIGHTMETA" => "Right Command",
        "KEY_RIGHTCTRL" => "Right Control",
        other => other,
    }
}

struct Ui {
    mtm: MainThreadMarker,
    status_item: Retained<NSStatusItem>,
    status_line: Retained<NSMenuItem>,
    stop_item: Retained<NSMenuItem>,
    pill: Retained<NSPanel>,
    pill_box: Retained<NSBox>,
    pill_label: Retained<NSTextField>,
    _target: Retained<MenuTarget>,
}

const PILL_HEIGHT: f64 = 32.0;
const PILL_PADDING: f64 = 18.0;
const PILL_BOTTOM_MARGIN: f64 = 28.0;

impl Ui {
    fn new(app: &Arc<App>, mtm: MainThreadMarker) -> Self {
        let target = MenuTarget::new(app.clone(), mtm);
        let target_obj: &AnyObject = &target;
        let empty = NSString::new();

        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let item = |title: &str, action| unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                action,
                &empty,
            )
        };
        let status_line = item("hey-listen", None);
        status_line.setEnabled(false);
        menu.addItem(&status_line);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let stop_item = item("Stop Recording", Some(sel!(stopRecording:)));
        unsafe { stop_item.setTarget(Some(target_obj)) };
        stop_item.setEnabled(false);
        menu.addItem(&stop_item);
        let copy_last = item("Copy Last Dictation", Some(sel!(copyLast:)));
        unsafe { copy_last.setTarget(Some(target_obj)) };
        menu.addItem(&copy_last);
        if app.dashboard_url().is_some() {
            let dash = item("Open Dashboard", Some(sel!(openDashboard:)));
            unsafe { dash.setTarget(Some(target_obj)) };
            menu.addItem(&dash);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        // No target: goes up the responder chain to NSApplication.
        menu.addItem(&item("Quit hey-listen", Some(sel!(terminate:))));

        let status_item =
            NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        status_item.setMenu(Some(&menu));

        // The pill: a borderless panel above everything, on every Space and over
        // full-screen apps. Non-activating, so even a click on it leaves focus with
        // the app being dictated into. Click-through except for "click to copy".
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(200.0, PILL_HEIGHT));
        let pill = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        unsafe { pill.setReleasedWhenClosed(false) };
        pill.setLevel(NSStatusWindowLevel);
        pill.setOpaque(false);
        pill.setBackgroundColor(Some(&NSColor::clearColor()));
        pill.setHasShadow(false);
        pill.setIgnoresMouseEvents(true);
        pill.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        let container = NSView::initWithFrame(NSView::alloc(mtm), rect);
        let pill_box = NSBox::initWithFrame(NSBox::alloc(mtm), rect);
        pill_box.setBoxType(NSBoxType::Custom);
        pill_box.setTitlePosition(NSTitlePosition::NoTitle);
        pill_box.setBorderWidth(0.0);
        pill_box.setCornerRadius(PILL_HEIGHT / 2.0);
        let pill_label = NSTextField::labelWithString(&empty, mtm);
        pill_label.setTextColor(Some(&NSColor::whiteColor()));
        pill_label.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, unsafe {
            NSFontWeightMedium
        })));
        container.addSubview(&pill_box);
        container.addSubview(&pill_label);
        pill.setContentView(Some(&container));

        Self {
            mtm,
            status_item,
            status_line,
            stop_item,
            pill,
            pill_box,
            pill_label,
            _target: target,
        }
    }

    fn show(&self, state: &str, hotkey: &str) {
        let look = look(state, key_label(hotkey));
        let recording = matches!(state, "recording" | "locked");

        if let Some(button) = self.status_item.button(self.mtm) {
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(look.symbol),
                Some(&NSString::from_str("hey-listen")),
            );
            match &image {
                Some(img) => {
                    img.setTemplate(true);
                    button.setImage(Some(img));
                    button.setTitle(&NSString::from_str(look.title));
                }
                // No such symbol on this macOS: fall back to text.
                None => button.setTitle(&NSString::from_str(if recording { "● REC" } else { "hl" })),
            }
            let red = NSColor::systemRedColor();
            button.setContentTintColor(look.alert.then_some(&*red));
        }
        self.status_line
            .setTitle(&NSString::from_str(&format!("hey-listen: {}", look.status)));
        self.stop_item.setEnabled(recording);

        let Some(text) = look.pill else {
            self.pill.orderOut(None);
            return;
        };
        self.pill_label.setStringValue(&NSString::from_str(&text));
        self.pill_label.sizeToFit();
        let label = self.pill_label.frame().size;
        let size = NSSize::new(label.width + 2.0 * PILL_PADDING, PILL_HEIGHT);
        self.pill.setIgnoresMouseEvents(state != "unpasted");
        let fill = if state == "unpasted" {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.80, 0.42, 0.04, 0.96)
        } else if state == "locked" {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.78, 0.12, 0.12, 0.95)
        } else if recording {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.10, 0.10, 0.11, 0.92)
        } else {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.10, 0.10, 0.11, 0.75)
        };
        self.pill_box.setFillColor(&fill);
        self.pill_box
            .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
        self.pill_label.setFrame(NSRect::new(
            NSPoint::new(PILL_PADDING, (PILL_HEIGHT - label.height) / 2.0),
            label,
        ));
        // The screen with keyboard focus, which is where the text will land.
        if let Some(screen) = NSScreen::mainScreen(self.mtm) {
            let area = screen.visibleFrame();
            let origin = NSPoint::new(
                area.origin.x + (area.size.width - size.width) / 2.0,
                area.origin.y + PILL_BOTTOM_MARGIN,
            );
            self.pill.setFrame_display(NSRect::new(origin, size), true);
        }
        self.pill.orderFrontRegardless();
    }
}

/// Take over the main thread to show the indicator. Never returns; "Quit" in the
/// menu exits the process.
pub fn run(app: Arc<App>) -> ! {
    let mtm = MainThreadMarker::new().expect("the indicator must run on the main thread");
    let nsapp = NSApplication::sharedApplication(mtm);
    // Accessory: no Dock icon and no app menu, just the menu bar item.
    nsapp.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    nsapp.finishLaunching();
    let ui = Ui::new(&app, mtm);
    let mut shown = (String::new(), String::new());
    let mut copied_until: Option<Instant> = None;
    loop {
        autoreleasepool(|_| {
            // Handle UI events for up to 100 ms, then look at the app's state again.
            let until = NSDate::dateWithTimeIntervalSinceNow(0.1);
            while let Some(event) = nsapp.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&until),
                unsafe { NSDefaultRunLoopMode },
                true,
            ) {
                // A click on the "click to copy" pill.
                if event.r#type() == NSEventType::LeftMouseDown
                    && event.windowNumber() == ui.pill.windowNumber()
                    && let Some(text) = app.take_unpasted()
                {
                    copy(&text);
                    copied_until = Some(Instant::now() + Duration::from_millis(1800));
                }
                nsapp.sendEvent(&event);
            }
            let state = match copied_until {
                Some(until) if Instant::now() < until => "copied",
                _ => {
                    copied_until = None;
                    app.indicator_state()
                }
            };
            let now = (state.to_owned(), app.hotkey());
            if now != shown {
                ui.show(&now.0, &now.1);
                shown = now;
            }
        });
    }
}
