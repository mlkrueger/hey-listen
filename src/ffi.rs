//! C interface for the native macOS app (`macos/`), which links this crate as a
//! static library. Everything crosses as JSON text: the app sends a request like
//! `{"op":"history","limit":50}` and gets `{"ok":…}` or `{"error":"…"}` back.
//!
//! The app owns the main thread and all the UI. This side owns the pipeline:
//! hotkey, recording, transcription and paste, exactly as in the daemon.

use std::ffi::{CStr, CString, c_char};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{App, Settings};
use crate::config::{self, Paths};
use crate::{hotkey, models, output};

enum Boot {
    NotStarted,
    Starting,
    Ready(Arc<App>),
    Failed(String),
}

static BOOT: Mutex<Boot> = Mutex::new(Boot::NotStarted);
static LOGGING: Once = Once::new();

const MAX_LOG_BYTES: u64 = 5_000_000;

fn log_file() -> Option<PathBuf> {
    let home = directories::UserDirs::new()?.home_dir().to_path_buf();
    Some(home.join("Library/Logs/hey-listen/hey-listen.log"))
}

/// Log lines go to the log file and to stderr (visible when run from a terminal).
struct Tee(Option<File>);

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(f) = &mut self.0 {
            let _ = f.write_all(buf);
        }
        let _ = std::io::stderr().write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(f) = &mut self.0 {
            let _ = f.flush();
        }
        Ok(())
    }
}

fn init_logging() {
    let file = log_file().and_then(|path| {
        std::fs::create_dir_all(path.parent()?).ok()?;
        // Start over when the file has grown large; it is only for troubleshooting.
        let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES);
        std::fs::OpenOptions::new()
            .create(true)
            .append(!big)
            .write(true)
            .truncate(big)
            .open(path)
            .ok()
    });
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,whisper_rs=warn".into()),
        )
        .with_target(false)
        .with_ansi(false)
        .with_writer(Mutex::new(Tee(file)))
        .try_init();
}

fn boot() -> Result<Arc<App>> {
    let paths = Paths::detect()?;
    let cfg = config::load(&paths.config_file)?;
    // Downloads the model on first run, then loads it.
    let app = App::new(paths, cfg)?;
    let pipeline = app.clone();
    std::thread::Builder::new()
        .name("pipeline".into())
        .spawn(move || {
            if let Err(e) = pipeline.run() {
                tracing::error!("pipeline stopped: {e:#}");
            }
        })?;
    Ok(app)
}

/// Start the pipeline in the background. Safe to call again after a failure.
#[unsafe(no_mangle)]
pub extern "C" fn hl_start() {
    LOGGING.call_once(init_logging);
    {
        let mut state = BOOT.lock().unwrap();
        if matches!(*state, Boot::Starting | Boot::Ready(_)) {
            return;
        }
        *state = Boot::Starting;
    }
    let spawned = std::thread::Builder::new().name("boot".into()).spawn(|| {
        let result = std::panic::catch_unwind(boot)
            .unwrap_or_else(|_| Err(anyhow!("startup crashed; see the log")));
        *BOOT.lock().unwrap() = match result {
            Ok(app) => Boot::Ready(app),
            Err(e) => {
                tracing::error!("startup failed: {e:#}");
                Boot::Failed(format!("{e:#}"))
            }
        };
    });
    if let Err(e) = spawned {
        *BOOT.lock().unwrap() = Boot::Failed(format!("could not start: {e}"));
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    /// Cheap; polled several times a second for the indicator.
    Tick,
    Status,
    Permissions,
    Info,
    Stats {
        days: Option<usize>,
    },
    History {
        #[serde(default)]
        q: String,
        limit: Option<usize>,
        #[serde(default)]
        offset: usize,
    },
    Delete {
        id: usize,
    },
    Settings,
    SetSettings {
        settings: Settings,
    },
    Vocabulary,
    SetVocabulary {
        words: Vec<String>,
    },
    Stop,
    TakeUnpasted,
    /// Start (`on`) or abandon recording a new hotkey.
    CaptureHotkey {
        on: bool,
    },
    /// Polled while recording a hotkey.
    CaptureStatus,
}

fn app() -> Result<Arc<App>> {
    match &*BOOT.lock().unwrap() {
        Boot::Ready(app) => Ok(app.clone()),
        _ => bail!("hey-listen is still starting"),
    }
}

fn tick() -> Value {
    let download = models::current_download();
    match &*BOOT.lock().unwrap() {
        Boot::NotStarted => json!({ "phase": "stopped", "state": "loading" }),
        Boot::Starting => json!({
            "phase": if download.is_some() { "downloading" } else { "loading" },
            "state": "loading",
            "download": download,
        }),
        Boot::Failed(error) => json!({ "phase": "failed", "state": "failed", "error": error }),
        Boot::Ready(app) => json!({
            "phase": "ready",
            "state": app.indicator_state(),
            "hotkey": app.hotkey(),
            "hotkey_label": app.hotkey_label(),
            "revision": app.revision(),
            "download": download,
            "error": app.last_error(),
        }),
    }
}

fn handle(request: Request) -> Result<Value> {
    Ok(match request {
        Request::Tick => tick(),
        Request::Status => serde_json::to_value(app()?.status())?,
        Request::Permissions => json!({
            "input_monitoring": hotkey::has_permission(),
            "accessibility": output::has_permission(),
        }),
        Request::Info => {
            let paths = Paths::detect()?;
            json!({
                "version": env!("CARGO_PKG_VERSION"),
                "config_file": paths.config_file,
                "models_dir": paths.models_dir(),
                "log_file": log_file(),
            })
        }
        Request::Stats { days } => {
            serde_json::to_value(app()?.history.stats(days.unwrap_or(30).clamp(1, 365)))?
        }
        Request::History { q, limit, offset } => {
            let mut entries = app()?.history.entries();
            entries.reverse();
            if !q.is_empty() {
                let q = q.to_lowercase();
                entries.retain(|e| {
                    e.text.to_lowercase().contains(&q) || e.raw.to_lowercase().contains(&q)
                });
            }
            let total = entries.len();
            let page: Vec<_> = entries
                .into_iter()
                .skip(offset)
                .take(limit.unwrap_or(50).clamp(1, 500))
                .collect();
            json!({ "total": total, "entries": page })
        }
        Request::Delete { id } => json!({ "deleted": app()?.history.delete(id)? }),
        Request::Settings => serde_json::to_value(app()?.settings())?,
        Request::SetSettings { settings } => {
            let app = app()?;
            app.apply_settings(settings)?;
            serde_json::to_value(app.settings())?
        }
        Request::Vocabulary => json!({ "words": app()?.vocabulary() }),
        Request::SetVocabulary { words } => json!({ "words": app()?.set_vocabulary(words)? }),
        Request::Stop => {
            app()?.stop_recording();
            Value::Null
        }
        Request::TakeUnpasted => json!({ "text": app()?.take_unpasted() }),
        Request::CaptureHotkey { on } => {
            let app = app()?;
            if on {
                app.begin_hotkey_capture()?;
            } else {
                app.end_hotkey_capture();
            }
            serde_json::to_value(app.hotkey_capture())?
        }
        Request::CaptureStatus => serde_json::to_value(app()?.hotkey_capture())?,
    })
}

fn respond(request: *const c_char) -> Result<Value> {
    if request.is_null() {
        bail!("null request");
    }
    // Safety: the caller passes a NUL-terminated string that outlives this call.
    let text = unsafe { CStr::from_ptr(request) }
        .to_str()
        .context("request is not UTF-8")?;
    let request: Request = serde_json::from_str(text).context("bad request")?;
    std::panic::catch_unwind(|| handle(request))
        .unwrap_or_else(|_| Err(anyhow!("internal error; see the log")))
}

/// Answer one JSON request. The result must be released with `hl_free`.
///
/// # Safety
/// `request` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hl_request(request: *const c_char) -> *mut c_char {
    let reply = match respond(request) {
        Ok(value) => json!({ "ok": value }),
        Err(e) => json!({ "error": format!("{e:#}") }),
    };
    // JSON text escapes control characters, so it cannot contain a NUL byte.
    CString::new(reply.to_string())
        .unwrap_or_default()
        .into_raw()
}

/// Release a string returned by `hl_request`.
///
/// # Safety
/// `text` must come from `hl_request` and must not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hl_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}
