<p align="center">
  <img src="assets/icons/app.svg" width="112" alt="hey-listen icon">
</p>

<h1 align="center">hey-listen</h1>

<p align="center">
  <b>Hold a key, speak, let go. Your words are typed where the cursor is.</b><br>
  Dictation for Linux and macOS that runs entirely on your own machine.
</p>

<p align="center">
  <a href="https://github.com/mlkrueger/hey-listen/releases/latest"><img src="https://img.shields.io/github/v/release/mlkrueger/hey-listen?label=release&color=3b82f6" alt="Latest release"></a>
  <a href="https://github.com/mlkrueger/hey-listen/actions/workflows/ci.yml"><img src="https://github.com/mlkrueger/hey-listen/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS-555" alt="Linux and macOS">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/mlkrueger/hey-listen?color=555" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#use">Use</a> ·
  <a href="#ai-cleanup">AI cleanup</a> ·
  <a href="docs/development.md">Build from source</a>
</p>

<p align="center">
  <img src="docs/dashboard.png" width="860" alt="The hey-listen dashboard: words per day and recent dictations">
</p>

## What it does

- **Local.** Speech is transcribed on your GPU with [whisper.cpp](https://github.com/ggerganov/whisper.cpp)
  (Metal on macOS, Vulkan or CUDA on Linux). No account, and no audio or text leaves the machine.
- **Works in any app.** The text is pasted into whatever has focus: an editor, a
  browser, a terminal, a chat window.
- **Hold to talk, or hands-free.** Hold the hotkey to dictate; double-tap it to keep
  recording until you tap again.
- **Optional AI cleanup.** A small language model, also local, removes "um" and
  "you know", applies "no wait, I meant…" corrections and fixes punctuation, in a
  standard, professional or casual style. The original words stay one click away.
- **A real app on both systems.** A native window with history, search, a personal
  dictionary and stats; a menu bar or tray icon; updates that install themselves.

## Install

Download the newest build from [Releases](https://github.com/mlkrueger/hey-listen/releases/latest).

### macOS

Open `hey-listen-<version>.dmg` and drag the app to Applications. The app is not
notarized yet, so the first launch has to be approved under System Settings >
Privacy & Security > Open Anyway. A first-run checklist then walks through the three
permissions (Microphone, Input Monitoring, Accessibility) and the model download.

Apple silicon only for now.

### Linux

```sh
tar -xzf hey-listen-<version>-linux-x86_64.tar.gz
cd hey-listen-<version>-linux-x86_64
./hey-listen install      # ~/.local/bin, a service that starts at login, an app launcher entry
hey-listen doctor         # check permissions, the GPU, models and the microphone
```

`hey-listen uninstall` removes it again and keeps your settings, history and models.
`journalctl --user -u hey-listen -f` follows the log.

Requirements:

- Your user in the `input` group (reads the keyboard): `sudo usermod -aG input $USER`,
  then log out and in. On Fedora Atomic, first:
  `grep -E '^input:' /usr/lib/group | sudo tee -a /etc/group`.
- Write access to `/dev/uinput` (sends the paste key; no ydotool needed). Bazzite
  grants this already; `hey-listen doctor` prints a udev rule otherwise.
- `wl-clipboard` (`wl-copy`, `wl-paste`), a Vulkan driver, PipeWire, GTK 4.14 and
  libadwaita 1.5 or newer (any current GNOME desktop has them).

## Use

- **Hold Right Ctrl** (Linux) or **Right Option** (macOS) to dictate. Pressing another key while holding cancels.
- **Double-tap** for hands-free mode; tap again to finish.
  It also finishes by itself after 30 s without speech (`[hands_free]` in the config).
- The hotkey, the Whisper model, the language and everything else can be changed in
  the app's settings.

On macOS a menu bar icon shows the state, and a pill at the bottom of the screen
appears while recording or transcribing. On Linux:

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

### Command line

```sh
hey-listen            # run the daemon (same as `hey-listen daemon`)
hey-listen doctor     # check permissions, GPU, models, microphone
hey-listen download   # fetch the configured models
hey-listen list-keys  # print key names, to choose a hotkey
hey-listen transcribe clip.wav --repeat 5   # benchmark
hey-listen clean "um so call dave at three no four"   # try the cleanup model
hey-listen clean --style casual "yeah i'm gonna be late"
```

### Files

| | Linux | macOS |
|---|---|---|
| Config | `~/.config/hey-listen/config.toml` | `~/Library/Application Support/hey-listen/config.toml` |
| History, models | `~/.local/share/hey-listen/` | `~/Library/Application Support/hey-listen/` |

`compute_type = "float16"` selects the full-size GGML model, and `"int8"` the q8_0 one
(same speed and accuracy, half the memory). Run `hey-listen download` after changing it.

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

## Build from source

[docs/development.md](docs/development.md) covers building on Linux and macOS, the
code layout, and how releases and updates are made.

## License

[MIT](LICENSE)
