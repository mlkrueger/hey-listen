//! Updates for the Linux build. (The macOS app updates itself through Sparkle.)
//!
//! Each release carries `latest-linux.json`: the version, the tarball's URL and an
//! Ed25519 signature of the tarball, made with the same key Sparkle uses (the
//! public half is `SUPublicEDKey` in `macos/Info.plist`). An update downloads the
//! tarball, checks the signature, swaps the binaries next to the running one and
//! starts the new one in place of this process.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

const REPO: &str = "https://github.com/mlkrueger/hey-listen-rs";
const PUBLIC_KEY: &str = "BJdgMmOHxfIhDrjw5uxmrBuie9ve2l7wVVICimXZQA8=";
const MAX_DOWNLOAD: u64 = 200 * 1024 * 1024;
/// The programs a release ships, which an update replaces.
const PROGRAMS: [&str; 2] = ["hey-listen", "hey-listen-llm"];

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Where releases come from. Debug builds can point elsewhere, with another key, to
/// try the whole update on one machine: HEY_LISTEN_TEST_REPO, HEY_LISTEN_TEST_KEY.
fn repo() -> String {
    #[cfg(debug_assertions)]
    if let Ok(repo) = std::env::var("HEY_LISTEN_TEST_REPO") {
        return repo;
    }
    REPO.into()
}

fn public_key() -> String {
    #[cfg(debug_assertions)]
    if let Ok(key) = std::env::var("HEY_LISTEN_TEST_KEY") {
        return key;
    }
    PUBLIC_KEY.into()
}

/// `latest-linux.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub length: u64,
    /// Base64 Ed25519 signature of the tarball.
    pub signature: String,
}

/// What the tray and the dashboard show about updates.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct UpdateStatus {
    pub current: &'static str,
    /// A newer release, once a check has found one.
    pub available: Option<String>,
    pub installing: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Updater {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    available: Option<Release>,
    installing: bool,
    error: Option<String>,
}

impl Updater {
    pub fn status(&self) -> UpdateStatus {
        let s = self.state.lock().unwrap();
        UpdateStatus {
            current: CURRENT,
            available: s.available.as_ref().map(|r| r.version.clone()),
            installing: s.installing,
            error: s.error.clone(),
        }
    }

    /// Ask GitHub for the newest release. Returns its version if it is newer.
    pub fn check(&self) -> Result<Option<String>> {
        let result = fetch_latest().and_then(|r| match r {
            Some(r) => Ok(is_newer(&r.version)?.then_some(r)),
            None => Ok(None),
        });
        let mut s = self.state.lock().unwrap();
        match result {
            Ok(r) => {
                s.available = r;
                s.error = None;
                Ok(s.available.as_ref().map(|r| r.version.clone()))
            }
            Err(e) => {
                s.error = Some(format!("update check failed: {e:#}"));
                Err(e)
            }
        }
    }

    /// Download and install the release found by `check`, then start it in place of
    /// this process. Returns only on failure.
    pub fn install(&self) -> Result<()> {
        let release = {
            let mut s = self.state.lock().unwrap();
            if s.installing {
                bail!("an update is already being installed");
            }
            let Some(r) = s.available.clone() else {
                bail!("no update available");
            };
            s.installing = true;
            s.error = None;
            r
        };
        tracing::info!("installing hey-listen {}", release.version);
        let result = install(&release);
        let mut s = self.state.lock().unwrap();
        s.installing = false;
        let e = result.expect_err("install returns only on failure");
        s.error = Some(format!("update failed: {e:#}"));
        Err(e)
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .user_agent(concat!("hey-listen/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// The newest release's feed, or none when that release has no Linux feed (older
/// releases, or one whose Linux build is missing): nothing to update to then.
fn fetch_latest() -> Result<Option<Release>> {
    let url = format!("{}/releases/latest/download/latest-linux.json", repo());
    match agent().get(&url).call() {
        Ok(mut resp) => Ok(Some(resp.body_mut().read_json()?)),
        Err(ureq::Error::StatusCode(404)) => {
            // No feed in the newest release: fine if it is not newer than this one.
            let latest = latest_tag()?;
            tracing::warn!("the newest release ({latest}) has no Linux update file");
            let version = latest.trim_start_matches('v');
            if is_newer(version)? {
                bail!(
                    "hey-listen {version} is out, but its release has no Linux update; \
                     download it from {}/releases",
                    repo()
                );
            }
            Ok(None)
        }
        Err(e) => Err(e).with_context(|| format!("GET {url}")),
    }
}

/// The newest release's tag, from where /releases/latest redirects.
fn latest_tag() -> Result<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}/releases/latest", repo());
    let resp = agent
        .get(&url)
        .call()
        .with_context(|| format!("GET {url}"))?;
    let location = resp
        .headers()
        .get("location")
        .and_then(|l| l.to_str().ok())
        .context("no newest release")?;
    location
        .rsplit_once("/tag/")
        .map(|(_, tag)| tag.to_owned())
        .with_context(|| format!("unexpected redirect to {location}"))
}

fn is_newer(version: &str) -> Result<bool> {
    let theirs = semver::Version::parse(version).context("release version")?;
    Ok(theirs > semver::Version::parse(CURRENT).expect("Cargo version is semver"))
}

/// Check `data` against the release signature.
fn verify(data: &[u8], signature: &str) -> Result<()> {
    verify_with(&public_key(), data, signature)
}

fn verify_with(public_key: &str, data: &[u8], signature: &str) -> Result<()> {
    let key: [u8; 32] = BASE64
        .decode(public_key)
        .expect("public key is base64")
        .try_into()
        .expect("public key is 32 bytes");
    let sig: [u8; 64] = BASE64
        .decode(signature.trim())
        .context("signature is not base64")?
        .try_into()
        .map_err(|_| anyhow::anyhow!("signature is not 64 bytes"))?;
    VerifyingKey::from_bytes(&key)
        .expect("valid public key")
        .verify_strict(data, &Signature::from_bytes(&sig))
        .context("the download's signature does not match")
}

fn install(release: &Release) -> Result<()> {
    let prefix = format!("{}/releases/download/", repo());
    ensure!(
        release.url.starts_with(&prefix),
        "unexpected download URL {}",
        release.url
    );
    let exe = std::env::current_exe()?;
    let bin_dir = exe
        .parent()
        .context("no folder for the program")?
        .to_owned();

    let data = agent()
        .get(&release.url)
        .call()
        .with_context(|| format!("GET {}", release.url))?
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD)
        .read_to_vec()?;
    ensure!(
        data.len() as u64 == release.length,
        "download is {} bytes, expected {}",
        data.len(),
        release.length
    );
    verify(&data, &release.signature)?;

    let work = tempdir(&bin_dir)?;
    let result = unpack_and_swap(&data, &work, &bin_dir, &release.version);
    let _ = std::fs::remove_dir_all(&work);
    result?;

    tracing::info!("updated to {}; restarting", release.version);
    restart(&exe)
}

/// A scratch folder beside the binaries, so the final rename stays on one filesystem.
fn tempdir(bin_dir: &Path) -> Result<PathBuf> {
    let dir = bin_dir.join(format!(".hey-listen-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir)
        .with_context(|| format!("cannot write to {} to update", bin_dir.display()))?;
    Ok(dir)
}

fn unpack_and_swap(data: &[u8], work: &Path, bin_dir: &Path, version: &str) -> Result<()> {
    let tarball = work.join("release.tar.gz");
    std::fs::write(&tarball, data)?;
    let status = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(&tarball)
        .arg("-C")
        .arg(work)
        .arg("--no-same-owner")
        .status()
        .context("running tar")?;
    ensure!(status.success(), "tar failed: {status}");

    // The tarball holds one folder, hey-listen-<version>-linux-x86_64/.
    let unpacked = std::fs::read_dir(work)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.is_dir())
        .context("the download holds no folder")?;
    let new_main = unpacked.join(PROGRAMS[0]);
    let out = std::process::Command::new(&new_main)
        .arg("--version")
        .output()
        .context("running the new version")?;
    let reported = String::from_utf8_lossy(&out.stdout);
    ensure!(
        out.status.success() && reported.trim() == format!("hey-listen {version}"),
        "the new program reports {:?}, expected {version}",
        reported.trim()
    );

    // Rename over the old files: the running process keeps its own copy open.
    for name in PROGRAMS {
        let new = unpacked.join(name);
        if !new.exists() {
            continue;
        }
        let staged = bin_dir.join(format!(".{name}.new"));
        std::fs::copy(&new, &staged)?;
        std::fs::rename(&staged, bin_dir.join(name))
            .with_context(|| format!("replacing {}", bin_dir.join(name).display()))?;
    }
    Ok(())
}

/// Replace this process with the new program, same arguments and same PID (so
/// systemd keeps tracking it).
fn restart(exe: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt;
    // current_exe of a replaced file reads "<path> (deleted)"; run the path itself.
    let path = PathBuf::from(
        exe.to_string_lossy()
            .trim_end_matches(" (deleted)")
            .to_owned(),
    );
    let err = std::process::Command::new(&path)
        .args(std::env::args_os().skip(1))
        .exec();
    Err(err).with_context(|| format!("starting {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_key_matches_the_mac_app() {
        let plist = include_str!("../macos/Info.plist");
        assert!(plist.contains(&format!("<string>{PUBLIC_KEY}</string>")));
    }

    #[test]
    fn version_comparison() {
        assert!(is_newer("99.0.0").unwrap());
        assert!(!is_newer(CURRENT).unwrap());
        assert!(!is_newer("0.0.1").unwrap());
        assert!(is_newer("nope").is_err());
    }

    #[test]
    fn rejects_bad_signatures() {
        let bogus = BASE64.encode([0u8; 64]);
        assert!(verify(b"data", &bogus).is_err());
        assert!(verify(b"data", "short").is_err());
    }

    #[test]
    fn accepts_a_good_signature() {
        use ed25519_dalek::{Signer, SigningKey};
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let public = BASE64.encode(key.verifying_key().to_bytes());
        let sig = BASE64.encode(key.sign(b"tarball").to_bytes());
        verify_with(&public, b"tarball", &sig).unwrap();
        assert!(verify_with(&public, b"tampered", &sig).is_err());
    }

    #[test]
    fn release_json() {
        let r: Release = serde_json::from_str(
            r#"{"version":"0.2.1","url":"https://github.com/mlkrueger/hey-listen-rs/releases/download/v0.2.1/x.tar.gz","length":5,"signature":"AA=="}"#,
        )
        .unwrap();
        assert_eq!(r.version, "0.2.1");
    }
}
