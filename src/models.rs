//! Model files: whisper GGML weights and the Silero VAD model, downloaded on demand.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub const VAD_FILE: &str = "ggml-silero-v6.2.0.bin";

fn url_for(file: &str) -> String {
    if file == VAD_FILE {
        format!("https://huggingface.co/ggml-org/whisper-vad/resolve/main/{file}")
    } else {
        format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{file}")
    }
}

/// Return the path to `file` in `dir`, downloading it first if missing.
pub fn ensure(dir: &Path, file: &str) -> Result<PathBuf> {
    let path = dir.join(file);
    if path.exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(dir)?;
    download(&url_for(file), &path)?;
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
