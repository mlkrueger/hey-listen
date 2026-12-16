# hey-listen (Rust)

Local hold-to-talk dictation. Hold a key, speak, release: the text is transcribed
on your GPU with whisper.cpp and pasted into the focused app. A port of the Python
prototype in `~/dev/hey-listen` to a single binary that will build on Linux and macOS.

**Status:** the core works on Linux and macOS (hotkey, recording, transcription, cleanup,
paste, history, dashboard). macOS still runs as a bare binary from a terminal; see
[Mac development](#mac-development).

## Use

```sh
hey-listen            # run the daemon (same as `hey-listen daemon`)
hey-listen doctor     # check permissions, GPU, models, microphone
hey-listen download   # fetch the configured model + VAD model
hey-listen list-keys  # print key names, to choose a hotkey
hey-listen transcribe clip.wav --repeat 5   # benchmark
hey-listen clean "um so call dave at three no four"   # try the cleanup model
hey-listen clean --style casual "yeah i'm gonna be late"
```

## AI cleanup

Off by default. Turned on (in the settings, or `[cleanup] enabled = true`), a small
language model removes filler words, applies "no wait, I meant…" corrections and
fixes punctuation before the text is pasted. If the model is not ready, takes too
long, or answers a dictated question instead of cleaning it up, the transcript is
pasted as Whisper wrote it.

`style` sets how the result reads: `standard` keeps your wording, `professional`
writes it as you would at work ("gonna" becomes "going to"), `casual` as you would
in a chat (informal words kept, light punctuation). The history shows the original
words under every dictation that cleanup changed.

`backend = "builtin"` (the default) needs nothing else installed. It runs the model
with llama.cpp on the GPU (Metal, Vulkan or CUDA, the same as Whisper; the CPU with
`[whisper] device = "cpu"`), in a helper program, `hey-listen-llm`, that has to sit
next to `hey-listen`. The model downloads the first time, into the models folder:

| `builtin_model` | Model | Download |
|---|---|---|
| `granite4-micro` (default) | Granite 4.0 micro, IBM | 2.1 GB |
| `gemma3-4b` | Gemma 3 4B, Google | 2.5 GB |
| `ministral3-3b` | Ministral 3 3B, Mistral | 2.1 GB |
| `llama3.2-3b` | Llama 3.2 3B, Meta | 2.0 GB |
| `qwen2.5-1.5b` | Qwen 2.5 1.5B, Alibaba | 1.0 GB |

`builtin_model` can also be the path of any chat model in GGUF format.

`backend = "ollama"` asks an [Ollama](https://ollama.com) server instead
(`ollama_url`, `model`).

- **Hold Right Ctrl** (Linux) or **Right Option** (macOS) to dictate. Pressing another key while holding cancels.
- **Double-tap** for hands-free mode; tap again to finish.
  It also finishes by itself after 30 s without speech (`[hands_free]` in the config).
- On macOS a menu bar icon shows the state, and a pill at the bottom of the screen
  appears while recording or transcribing. The menu has "Stop Recording".
- Dashboard at <http://127.0.0.1:7777>.

Config, history and models use the same files as the Python version, so the two
are interchangeable:

| | Linux | macOS |
|---|---|---|
| Config | `~/.config/hey-listen/config.toml` | `~/Library/Application Support/hey-listen/config.toml` |
| History, models | `~/.local/share/hey-listen/` | `~/Library/Application Support/hey-listen/` |

`compute_type = "float16"` selects the full-size GGML model, and `"int8"` the q8_0 one
(same speed and accuracy here, half the memory). Run `hey-listen download` after changing it.

## Linux requirements

- Your user in the `input` group (reads the keyboard): `sudo usermod -aG input $USER`,
  then log out and in. On Fedora Atomic, first:
  `grep -E '^input:' /usr/lib/group | sudo tee -a /etc/group`.
- Write access to `/dev/uinput` (sends the paste key; no ydotool needed). Bazzite
  grants this already; `hey-listen doctor` prints a udev rule otherwise.
- `wl-clipboard` (`wl-copy`, `wl-paste`), a Vulkan driver, PipeWire, GTK 4.14 and
  libadwaita 1.5 or newer (any current GNOME desktop has them).

Install (from the release tarball or `target/release`):

```sh
./hey-listen install      # ~/.local/bin, a service that starts at login, an app launcher entry
hey-listen doctor         # check permissions, the GPU, models and the microphone
journalctl --user -u hey-listen -f
hey-listen uninstall      # keeps settings, history and models
```

While it runs:

- The app window (GTK and libadwaita): Home (state, stats, words per day, recent
  dictations), History (search, copy, delete), Dictionary and Preferences (the same
  settings as the dashboard, plus recording a new hotkey from the keyboard). Open
  it from the app launcher or the tray. Closing it only hides it; dictation keeps
  running. Without a display (SSH) the daemon runs without it.
- A tray icon shows the state (a red dot while recording) and has Stop Recording,
  Copy Last Dictation, Open hey-listen, updates and Quit; a left click opens the
  window. GNOME has no tray of its own: it needs the
  [AppIndicator](https://extensions.gnome.org/extension/615/appindicator-support/)
  extension (Ubuntu and Bazzite ship it). `[ui] indicator = false` turns it off.
- Problems (no microphone, a model that will not load) show as desktop notifications.
- "hey-listen" in the app launcher opens the window, starting the service if needed.
  The web dashboard is still there (Open in Browser in the window's menu).
- Updates: once a day it looks for a newer release and says so (notification, tray,
  dashboard). "Update now" downloads it, checks its signature, replaces the
  programs in place and restarts. `[updates] check = false` turns the daily check off.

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
build and libcublas at run time). Vulkan was faster than the Python CUDA version in
testing, so it isn't needed on this machine.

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
| `src/config.rs`, `src/history.rs` | Files shared with the Python version |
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
