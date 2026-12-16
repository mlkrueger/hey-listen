//! Model files: whisper GGML weights, the Silero VAD model and the cleanup model,
//! downloaded on demand.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};

pub const VAD_FILE: &str = "ggml-silero-v6.2.0.bin";

/// A model download in progress, for the apps to show.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Download {
    pub file: String,
    pub done: u64,
    pub total: Option<u64>,
}

static DOWNLOAD: Mutex<Option<Download>> = Mutex::new(None);

/// The download running right now, if any.
pub fn current_download() -> Option<Download> {
    DOWNLOAD.lock().unwrap().clone()
}

/// Clears the progress record when the download ends, however it ends.
struct Progress;

impl Progress {
    fn set(file: &str, done: u64, total: Option<u64>) {
        *DOWNLOAD.lock().unwrap() = Some(Download {
            file: file.to_owned(),
            done,
            total,
        });
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        *DOWNLOAD.lock().unwrap() = None;
    }
}

fn url_for(file: &str) -> String {
    if file == VAD_FILE {
        format!("https://huggingface.co/ggml-org/whisper-vad/resolve/main/{file}")
    } else {
        format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{file}")
    }
}

/// Return the path to `file` in `dir`, downloading it first if missing.
pub fn ensure(dir: &Path, file: &str) -> Result<PathBuf> {
    ensure_from(dir, file, &url_for(file))
}

/// The same, for a file that lives at `url`.
pub fn ensure_from(dir: &Path, file: &str, url: &str) -> Result<PathBuf> {
    let path = dir.join(file);
    if path.exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(dir)?;
    download(url, &path)?;
    Ok(path)
}

fn download(url: &str, dest: &Path) -> Result<()> {
    tracing::info!("downloading {url}");
    let mut resp = ureq::get(url)
        .call()
        .with_context(|| format!("downloading {url}"))?;
    let total: Option<u64> = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let _progress = Progress;
    Progress::set(&name, 0, total);
    let part = dest.with_extension("part");
    let mut out = std::fs::File::create(&part)?;
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut buf = vec![0u8; 1 << 20];
    let (mut done, mut next_report) = (0u64, 0u64);
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        done += n as u64;
        Progress::set(&name, done, total);
        if let Some(t) = total {
            let pct = done * 100 / t.max(1);
            if pct >= next_report {
                tracing::info!("  {pct}% of {} MB", t / 1_000_000);
                next_report = pct + 10;
            }
        }
    }
    out.sync_all()?;
    if let Some(t) = total
        && done != t
    {
        bail!("download incomplete: got {done} of {t} bytes");
    }
    std::fs::rename(&part, dest)?;
    tracing::info!("saved {}", dest.display());
    Ok(())
}
