# Development

Building hey-listen from source, how the code is laid out, and how releases are made.

## Build on Linux (Fedora Atomic / Bazzite)

The host is read-only, so build in a distrobox. Binaries built there run on the host.

```sh
distrobox create --name hey-listen-dev --image registry.fedoraproject.org/fedora-toolbox:45
distrobox enter hey-listen-dev -- sudo dnf install -y rust cargo rustfmt clippy cmake \
    gcc-c++ clang-devel vulkan-headers vulkan-loader-devel glslc glslang spirv-headers-devel \
    alsa-lib-devel openssl-devel gtk4-devel libadwaita-devel
distrobox enter hey-listen-dev -- cargo build --release
distrobox enter hey-listen-dev -- cargo test --release
```

Optional CUDA backend instead of Vulkan: `--features cuda` (needs the CUDA toolkit to
build and libcublas at run time). Vulkan is the default and is fast; CUDA is there for setups where Vulkan is not an option.

## Layout

| File | What |
|---|---|
| `src/app.rs` | Pipeline (hotkey → record → transcribe → cleanup → paste → history) and live settings |
| `src/hotkey/mod.rs` | Hold / tap / chord / double-tap state machine (shared, unit-tested) |
| `src/hotkey/linux.rs`, `macos.rs` | Per-OS key sources |
| `src/output/linux.rs`, `macos.rs` | Per-OS paste (`Paster` trait) |
| `src/indicator/macos.rs` | Menu bar icon and on-screen recording pill for the command-line daemon (AppKit) |
| `src/indicator/linux.rs` | Tray icon, desktop notifications and the daily update check (D-Bus) |
| `src/gui/` | Linux app window (GTK 4 + libadwaita), in the daemon's process |
| `src/update.rs`, `src/install.rs` | Linux updates (signed tarballs) and per-user install / uninstall / open |
| `src/ffi.rs` | C interface (JSON requests) that the macOS app calls |
| `macos/` | The macOS app: SwiftUI windows, menu bar icon and pill around the Rust core |
| `src/audio.rs` | Mic capture and chimes (cpal) |
| `src/transcribe.rs` | whisper.cpp via whisper-rs; `Transcriber` trait; VAD gate |
| `src/cleanup.rs` | Optional LLM cleanup: the built-in model's helper process, or Ollama |
| `src/bin/hey-listen-llm.rs` | The helper: llama.cpp in a program of its own, because it cannot share one with whisper.cpp |
| `src/config.rs`, `src/history.rs` | The config file and the dictation history |
| `src/server.rs`, `web/` | Dashboard API and UI, embedded in the binary |
| `src/doctor.rs`, `src/models.rs` | Setup checks, model downloads |

## Mac development

Building needs the Xcode command line tools and cmake. cmake is only a build tool
(whisper.cpp and llama.cpp are linked into the binaries), and it doesn't have to be installed:

```sh
CMAKE=$(uvx --from cmake which cmake) cargo build --release
```

- Hotkey (`src/hotkey/macos.rs`): a listen-only CGEventTap. Needs **Input Monitoring**.
  Keys: `KEY_RIGHTALT` (Right Option, the default), `KEY_FN`, `KEY_RIGHTMETA`, `KEY_RIGHTCTRL`.
  For `KEY_FN`, set System Settings > Keyboard > "Press 🌐 key to" to "Do Nothing".
- Paste (`src/output/macos.rs`): pasteboard + synthetic Cmd+V. Needs **Accessibility**.
- Recording needs **Microphone**.

Run from a terminal, macOS grants all three to the terminal app. `hey-listen doctor`
checks them.

### The app

`macos/` is a native app (SwiftUI) around the same core, which it links as a static
library and calls through `src/ffi.rs`. It has the main window (Home, History,
Dictionary), a Settings window, the menu bar icon, the recording pill, a first-run
checklist for the three permissions and the model download, "Open at login" and
in-app updates. It does not serve the
web dashboard.

```sh
macos/build-app.sh                  # builds macos/build/hey-listen.app
open macos/build/hey-listen.app
```

The script needs Xcode (for `swift build`), and borrows cmake through `uvx` when none
is installed. The permissions belong to the app, not the terminal, and macOS ties
them to the signature:

- With no identity the app is signed ad hoc, and every rebuild loses the permissions.
- Put a certificate's name or SHA-1 (from `security find-identity -p codesigning`)
  in `macos/.signing`, or pass `SIGN_IDENTITY=…`. Any certificate, even a
  self-signed one, keeps the permissions across rebuilds.
- Giving the app to other people needs a Developer ID certificate and notarization.
  Choose the bundle ID (`BUNDLE_ID`, default `com.hey-listen.app`) before then:
  changing it later resets everyone's permissions.

Run the app or the daemon, not both: each would hear the hotkey and paste.
Logs: `~/Library/Logs/hey-listen/hey-listen.log`.

### Builds on GitHub

- `.github/workflows/ci.yml` builds, tests and lints on Linux and macOS for every
  push to `main` and every pull request, and builds the app (ad hoc signature).
- `.github/workflows/release.yml` runs when a tag like `v0.2.0` is pushed (it must
  match the version in `Cargo.toml`). It builds the `.dmg` (`macos/make-dmg.sh`)
  and a Linux tarball and attaches them to a GitHub release.

Releasing a version: set `version` in `Cargo.toml`, commit, then
`git tag v0.2.0 && git push origin main v0.2.0`.

Installed copies update themselves. The macOS app uses [Sparkle](https://sparkle-project.org):
each release carries an `appcast.xml`, the app reads the newest one, and it only
installs a download signed with the Sparkle key. Linux copies read
`latest-linux.json` from the newest release (version, tarball URL, Ed25519
signature of the tarball made with the same key, `src/update.rs`); the release
job signs it with Sparkle's `sign_update` and checks the signature before publishing. The release workflow uses four
repository secrets:

- `MACOS_CERT_P12`, `MACOS_CERT_PASSWORD`, `MACOS_SIGN_IDENTITY`: the code-signing
  certificate (`.p12`, base64), its password and its name. Releases must always be
  signed with the same certificate, or updating resets the app's permissions.
- `SPARKLE_PRIVATE_KEY`: the private half of `SUPublicEDKey` in `macos/Info.plist`
  (`generate_keys --account hey-listen -x <file>` exports it from the keychain).

Still to do: a Developer ID certificate and notarization (until then, people have
to approve the first launch under Privacy & Security > Open Anyway), model defaults
chosen by chip and memory, an Intel/universal build, and on Linux an on-screen recording marker (GNOME allows no overlay
windows on Wayland, so a small Shell extension).
