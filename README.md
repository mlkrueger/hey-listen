# hey-listen (Rust)

Local hold-to-talk dictation. Hold a key, speak, release: the text is transcribed
on your GPU with whisper.cpp and pasted into the focused app. A port of the Python
prototype in `~/dev/hey-listen` to a single binary that will build on Linux and macOS.

**Status:** Linux core is working (hotkey, recording, transcription, cleanup, paste,
history, dashboard). macOS compiles to stubs for the hotkey and paste. See
[Mac development](#mac-development).

## Use

```sh
hey-listen            # run the daemon (same as `hey-listen daemon`)
hey-listen doctor     # check permissions, GPU, models, microphone
hey-listen download   # fetch the configured model + VAD model
hey-listen list-keys  # print key names, to choose a hotkey
hey-listen transcribe clip.wav --repeat 5   # benchmark
```

- **Hold Right Ctrl** to dictate. Pressing another key while holding cancels.
- **Double-tap** for hands-free mode; tap again to finish.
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
- `wl-clipboard` (`wl-copy`, `wl-paste`), a Vulkan driver, PipeWire.

Run at login:

```sh
cp target/release/hey-listen ~/.local/bin/
cp contrib/hey-listen.service ~/.config/systemd/user/
systemctl --user enable --now hey-listen
journalctl --user -u hey-listen -f
```

## Build on Linux (Fedora Atomic / Bazzite)

The host is read-only, so build in a distrobox. Binaries built there run on the host.

```sh
distrobox create --name hey-listen-dev --image registry.fedoraproject.org/fedora-toolbox:45
distrobox enter hey-listen-dev -- sudo dnf install -y rust cargo rustfmt clippy cmake \
    gcc-c++ clang-devel vulkan-headers vulkan-loader-devel glslc glslang alsa-lib-devel openssl-devel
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
| `src/audio.rs` | Mic capture and chimes (cpal) |
| `src/transcribe.rs` | whisper.cpp via whisper-rs; `Transcriber` trait; VAD gate |
| `src/cleanup.rs` | Optional Ollama cleanup |
| `src/config.rs`, `src/history.rs` | Files shared with the Python version |
| `src/server.rs`, `web/` | Dashboard API and UI, embedded in the binary |
| `src/doctor.rs`, `src/models.rs` | Setup checks, model downloads |

## Mac development

`cargo build --release` on an Apple Silicon Mac builds whisper.cpp with Metal. Install
the Xcode command line tools and cmake (`brew install cmake`). What's left, with the
details in `~/dev/hey-listen/docs/rust-port-plan.md` §5:

1. `src/hotkey/macos.rs`: listen-only CGEventTap (Input Monitoring permission), mapping
   `KEY_FN`, `KEY_RIGHTALT`, etc. to macOS keycodes. Send `KeyInput` the same way
   `linux.rs` does; the state machine is shared.
2. `src/output/macos.rs`: `arboard` for the pasteboard plus Cmd+V `CGEvent`s
   (Accessibility permission).
3. Config defaults by hardware (chip and memory), a `.app` bundle with
   `NSMicrophoneUsageDescription`, a menu bar icon, a login item, and `doctor` checks
   for the three permissions.

This hasn't been compiled on a Mac yet, so expect some small fixes on the first build.
