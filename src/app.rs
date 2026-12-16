//! The dictation pipeline and the live state the dashboard reads and changes.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use crossbeam_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};

use crate::audio::{self, Chime, Recorder};
use crate::cleanup::{self, Cleaner, Reachability};
use crate::config::{self, CleanupBackend, CleanupStyle, Config, Paths};
use crate::history::History;
use crate::hotkey::{self, Action, HoldToTalk, KeyInput, KeySource, State};
use crate::models;
use crate::output::{Inserted, Paster, PlatformPaster};
use crate::transcribe::{SAMPLE_RATE, Transcriber, Whisper, WhisperOptions};
use crate::update::{UpdateStatus, Updater};

/// Settings as the dashboard sees them (same JSON as the Python version).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub hotkey: String,
    pub min_duration: f64,
    pub language: String,
    pub model: String,
    pub cleanup_enabled: bool,
    /// "builtin" or "ollama".
    pub cleanup_backend: CleanupBackend,
    /// "standard", "professional" or "casual".
    pub cleanup_style: CleanupStyle,
    pub cleanup_builtin_model: String,
    /// The Ollama model.
    pub cleanup_model: String,
    pub ollama_url: String,
    pub sounds: bool,
    pub append_space: bool,
    pub restore_clipboard: bool,
    pub paste_key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub state: &'static str,
    pub hotkey: String,
    pub model: String,
    pub cleanup_enabled: bool,
    /// Why dictations are not being cleaned up right now, when cleanup is on.
    pub cleanup_problem: Option<String>,
    pub last_text: Option<String>,
    pub last_error: Option<String>,
    pub update: UpdateStatus,
}

pub struct App {
    paths: Paths,
    cfg: Mutex<Config>,
    pub history: History,
    transcriber: Mutex<Box<dyn Transcriber>>,
    cleaner: Mutex<Option<Cleaner>>,
    paster: Mutex<Box<dyn Paster>>,
    recorder: Recorder,
    keys: KeySource,
    hold: Mutex<HoldToTalk>,
    jobs: Sender<Vec<f32>>,
    jobs_rx: Receiver<Vec<f32>>,
    pending: AtomicUsize,
    loading: AtomicBool,
    last_text: Mutex<Option<String>>,
    /// A dictation that was not pasted because no text field had focus, and when.
    unpasted: Mutex<Option<(String, Instant)>>,
    /// When the last recording turned out to hold no speech.
    no_speech: Mutex<Option<Instant>>,
    last_error: Mutex<Option<String>>,
    reach: Mutex<Reachability>,
    /// Goes up whenever the history changes, so a UI knows when to reload it.
    revision: AtomicUsize,
    pub updater: Updater,
}

/// How long the "click to copy" notice stays up.
const UNPASTED_NOTICE: Duration = Duration::from_secs(12);
/// How long the "no speech" notice stays up.
const NO_SPEECH_NOTICE: Duration = Duration::from_millis(2500);

/// Troubleshooting: with HEY_LISTEN_SAVE_AUDIO set to a folder, keep the latest
/// recording there as `last.wav`, exactly as the transcriber received it.
fn save_debug_audio(audio: &[f32]) {
    let Some(dir) = std::env::var_os("HEY_LISTEN_SAVE_AUDIO") else {
        return;
    };
    let path = std::path::Path::new(&dir).join("last.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let written = hound::WavWriter::create(&path, spec).and_then(|mut w| {
        audio.iter().try_for_each(|s| w.write_sample(*s))?;
        w.finalize()
    });
    match written {
        Ok(()) => tracing::info!("saved the recording to {}", path.display()),
        Err(e) => tracing::warn!("could not save the recording to {}: {e}", path.display()),
    }
}

pub fn load_whisper(paths: &Paths, cfg: &Config) -> Result<Whisper> {
    let models_dir = paths.models_dir();
    let model_path = models::ensure(&models_dir, &cfg.whisper.model_file()?)?;
    let vad = models::ensure(&models_dir, models::VAD_FILE)
        .map_err(|e| tracing::warn!("VAD model unavailable ({e}); continuing without VAD"))
        .ok();
    Whisper::load(WhisperOptions {
        model_path,
        vad_model_path: vad,
        language: cfg.whisper.language.clone(),
        vocabulary: cfg.whisper.vocabulary.clone(),
        use_gpu: cfg.whisper.use_gpu(),
        beam_size: 5,
    })
}

/// The cleaner for this config, or none with cleanup off.
pub fn load_cleaner(paths: &Paths, cfg: &Config) -> Option<Cleaner> {
    cfg.cleanup.enabled.then(|| {
        Cleaner::new(
            &cfg.cleanup,
            &cfg.whisper.vocabulary,
            &paths.models_dir(),
            cfg.whisper.use_gpu(),
        )
    })
}

impl App {
    pub fn new(paths: Paths, cfg: Config) -> Result<Arc<Self>> {
        let transcriber = load_whisper(&paths, &cfg)?;
        let paster = PlatformPaster::new(&cfg.output)?;
        let keys = KeySource::new(&cfg.hotkey)?;
        let cleaner = load_cleaner(&paths, &cfg);
        let (jobs, jobs_rx) = crossbeam_channel::unbounded();
        Ok(Arc::new(Self {
            history: History::new(paths.history_file()),
            paths,
            hold: Mutex::new(HoldToTalk::new(Duration::from_secs_f64(cfg.min_duration))),
            cfg: Mutex::new(cfg),
            transcriber: Mutex::new(Box::new(transcriber)),
            cleaner: Mutex::new(cleaner),
            paster: Mutex::new(Box::new(paster)),
            recorder: Recorder::new(),
            keys,
            jobs,
            jobs_rx,
            pending: AtomicUsize::new(0),
            loading: AtomicBool::new(false),
            last_text: Mutex::default(),
            unpasted: Mutex::default(),
            no_speech: Mutex::default(),
            last_error: Mutex::default(),
            reach: Mutex::default(),
            revision: AtomicUsize::new(0),
            updater: Updater::default(),
        }))
    }

    fn sounds(&self) -> bool {
        self.cfg.lock().unwrap().sounds.enabled
    }

    fn chime(&self, c: Chime) {
        if self.sounds() {
            audio::play(c);
        }
    }

    /// Run the daemon: listen for the hotkey forever.
    pub fn run(self: &Arc<Self>) -> Result<()> {
        let worker = self.clone();
        std::thread::Builder::new()
            .name("worker".into())
            .spawn(move || worker.worker())?;

        let (tx, rx) = crossbeam_channel::unbounded();
        self.keys.spawn(tx);
        tracing::info!(
            "ready: hold {} to dictate (config: {})",
            self.cfg.lock().unwrap().hotkey,
            self.paths.config_file.display()
        );
        loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(input) => self.on_key(input),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }
            self.check_hands_free();
        }
        Ok(())
    }

    fn on_key(&self, input: KeyInput) {
        if let KeyInput::Hotkey { down } = input {
            tracing::info!("hotkey {}", if down { "DOWN" } else { "UP" });
        }
        let actions = self.hold.lock().unwrap().handle(input, Instant::now());
        self.apply(actions);
    }

    /// Finish a hands-free recording that has gone quiet or run too long.
    fn check_hands_free(&self) {
        let Some(locked_for) = self.hold.lock().unwrap().locked_for(Instant::now()) else {
            return;
        };
        let limits = self.cfg.lock().unwrap().hands_free.clone();
        let quiet = self.recorder.silent_for().min(locked_for).as_secs_f64();
        let why = if limits.silence_timeout > 0.0 && quiet >= limits.silence_timeout {
            format!("no speech for {quiet:.0}s")
        } else if limits.max_duration > 0.0 && locked_for.as_secs_f64() >= limits.max_duration {
            format!("reached max_duration ({:.0}s)", limits.max_duration)
        } else {
            return;
        };
        tracing::warn!("hands-free mode stopped automatically: {why}");
        self.stop_recording();
    }

    /// End the recording in progress (if any) and transcribe it, as if the hotkey
    /// had been used.
    pub fn stop_recording(&self) {
        let actions = self.hold.lock().unwrap().finish_now();
        self.apply(actions);
    }

    /// One word for what the app is doing, for the dashboard and the indicators.
    pub fn state_name(&self) -> &'static str {
        let hold_state = self.hold.lock().unwrap().state();
        if self.loading.load(Ordering::SeqCst) {
            "loading"
        } else if hold_state == State::Locked {
            "locked"
        } else if self.recorder.is_active() {
            "recording"
        } else if self.pending.load(Ordering::SeqCst) > 0 {
            "processing"
        } else {
            "idle"
        }
    }

    /// Like `state_name`, plus "unpasted" while a dictation is waiting to be copied.
    pub fn indicator_state(&self) -> &'static str {
        match self.state_name() {
            "idle" if self.unpasted().is_some() => "unpasted",
            "idle"
                if self
                    .no_speech
                    .lock()
                    .unwrap()
                    .is_some_and(|at| at.elapsed() < NO_SPEECH_NOTICE) =>
            {
                "no_speech"
            }
            state => state,
        }
    }

    /// The dictation that could not be pasted, for a short while after it was made.
    fn unpasted(&self) -> Option<String> {
        let mut slot = self.unpasted.lock().unwrap();
        if slot
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > UNPASTED_NOTICE)
        {
            *slot = None;
        }
        slot.as_ref().map(|(text, _)| text.clone())
    }

    pub fn take_unpasted(&self) -> Option<String> {
        let text = self.unpasted();
        *self.unpasted.lock().unwrap() = None;
        text
    }

    pub fn revision(&self) -> usize {
        self.revision.load(Ordering::SeqCst)
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().unwrap().clone()
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn last_text(&self) -> Option<String> {
        self.last_text.lock().unwrap().clone()
    }

    pub fn hotkey(&self) -> String {
        self.cfg.lock().unwrap().hotkey.clone()
    }

    /// The hotkey as shown to the user ("Control + Space").
    pub fn hotkey_label(&self) -> String {
        hotkey::label(&self.cfg.lock().unwrap().hotkey)
    }

    /// Record a new hotkey from the keyboard: start, then poll `hotkey_capture`
    /// until it reports one. Nothing is changed; apply the result with
    /// `apply_settings`.
    pub fn begin_hotkey_capture(&self) -> Result<()> {
        self.stop_recording();
        self.keys.begin_capture()
    }

    pub fn end_hotkey_capture(&self) {
        self.keys.end_capture();
    }

    pub fn hotkey_capture(&self) -> hotkey::CaptureStatus {
        self.keys.capture_status()
    }

    pub fn dashboard_url(&self) -> Option<String> {
        let ui = self.cfg.lock().unwrap().ui.clone();
        ui.enabled.then(|| format!("http://127.0.0.1:{}", ui.port))
    }

    fn apply(&self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Start => match self.recorder.start() {
                    Ok(()) => {
                        tracing::info!("recording started");
                        self.chime(Chime::Start);
                    }
                    Err(e) => {
                        tracing::error!("could not start recording: {e:#}");
                        *self.last_error.lock().unwrap() = Some(format!("microphone: {e:#}"));
                        self.chime(Chime::Error);
                    }
                },
                Action::Finish => {
                    let audio = self.recorder.stop();
                    self.chime(Chime::Stop);
                    let secs = audio.len() as f64 / SAMPLE_RATE as f64;
                    let peak = audio::peak(&audio);
                    tracing::info!(
                        "recording stopped: {secs:.2}s, peak {peak:.4}{}",
                        if peak < 0.01 {
                            "  <-- near silent: check your default microphone"
                        } else {
                            ""
                        }
                    );
                    if secs >= self.cfg.lock().unwrap().min_duration {
                        self.pending.fetch_add(1, Ordering::SeqCst);
                        let _ = self.jobs.send(audio);
                    } else {
                        tracing::info!("audio shorter than min_duration, discarded");
                    }
                }
                Action::Cancel => {
                    if self.recorder.is_active() {
                        tracing::info!("recording cancelled");
                    }
                    self.recorder.stop();
                }
                Action::Lock => {
                    self.chime(Chime::Lock);
                    tracing::info!("hands-free mode: tap the hotkey to finish");
                }
            }
        }
    }

    fn worker(&self) {
        for audio in self.jobs_rx.iter() {
            let result = self.process(&audio).and_then(|text| {
                if text.is_empty() {
                    tracing::info!("empty transcript, nothing to paste");
                    *self.no_speech.lock().unwrap() = Some(Instant::now());
                    Ok(())
                } else {
                    let inserted = self.paster.lock().unwrap().insert(&text)?;
                    *self.unpasted.lock().unwrap() =
                        (inserted == Inserted::NoTarget).then(|| (text, Instant::now()));
                    if inserted == Inserted::NoTarget {
                        self.chime(Chime::Error);
                    }
                    Ok(())
                }
            });
            match result {
                Ok(()) => *self.last_error.lock().unwrap() = None,
                Err(e) => {
                    tracing::error!("dictation failed: {e:#}");
                    *self.last_error.lock().unwrap() = Some(format!("dictation failed: {e:#}"));
                    self.chime(Chime::Error);
                }
            }
            self.pending.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Transcribe (and optionally clean up) audio, record it in history, return the text.
    pub fn process(&self, audio: &[f32]) -> Result<String> {
        save_debug_audio(audio);
        let t0 = Instant::now();
        let raw = self.transcriber.lock().unwrap().transcribe(audio)?;
        let t1 = Instant::now();
        let text = match (&*self.cleaner.lock().unwrap(), raw.is_empty()) {
            (Some(c), false) => c.clean(&raw),
            _ => raw.clone(),
        };
        let secs = audio.len() as f64 / SAMPLE_RATE as f64;
        tracing::info!(
            "{secs:.1}s audio -> whisper {:.2}s{}: {text:?}",
            (t1 - t0).as_secs_f32(),
            if text != raw {
                format!(", cleanup {:.2}s", t1.elapsed().as_secs_f32())
            } else {
                String::new()
            }
        );
        if !raw.is_empty() {
            self.history
                .append(&raw, &text, secs)
                .context("writing history")?;
            *self.last_text.lock().unwrap() = Some(text.clone());
            self.revision.fetch_add(1, Ordering::SeqCst);
        }
        Ok(text)
    }

    // ---- dashboard API ---------------------------------------------------

    pub fn status(&self) -> Status {
        let state = self.state_name();
        let cfg = self.cfg.lock().unwrap().clone();
        let cleanup_problem = self
            .cleaner
            .try_lock()
            .ok()
            .and_then(|c| c.as_ref()?.problem(&mut self.reach.lock().unwrap()));
        Status {
            state,
            hotkey: cfg.hotkey,
            model: cfg.whisper.model,
            cleanup_enabled: cfg.cleanup.enabled,
            cleanup_problem,
            last_text: self.last_text.lock().unwrap().clone(),
            last_error: self.last_error.lock().unwrap().clone(),
            update: self.updater.status(),
        }
    }

    /// Whether to look for new releases (Linux; the macOS app uses Sparkle).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn check_updates(&self) -> bool {
        self.cfg.lock().unwrap().updates.check
    }

    /// Install the update the last check found, unless a dictation is under way.
    /// Returns only on failure: on success the new version replaces this process.
    pub fn install_update(&self) -> Result<()> {
        if self.state_name() != "idle" {
            bail!("wait until the dictation in progress is done");
        }
        self.updater.install()
    }

    pub fn settings(&self) -> Settings {
        let c = self.cfg.lock().unwrap();
        Settings {
            hotkey: c.hotkey.clone(),
            min_duration: c.min_duration,
            language: c.whisper.language.clone(),
            model: c.whisper.model.clone(),
            cleanup_enabled: c.cleanup.enabled,
            cleanup_backend: c.cleanup.backend,
            cleanup_style: c.cleanup.style,
            cleanup_builtin_model: c.cleanup.builtin_model.clone(),
            cleanup_model: c.cleanup.model.clone(),
            ollama_url: c.cleanup.ollama_url.clone(),
            sounds: c.sounds.enabled,
            append_space: c.output.append_space,
            restore_clipboard: c.output.restore_clipboard,
            paste_key: c.output.paste_key.clone(),
        }
    }

    /// Validate, apply live, and persist. Errors leave everything unchanged.
    pub fn apply_settings(self: &Arc<Self>, s: Settings) -> Result<()> {
        if !(0.05..=5.0).contains(&s.min_duration) {
            bail!("min_duration must be between 0.05 and 5 seconds");
        }
        hotkey::validate_key_name(&s.hotkey)?;
        let mut new = self.cfg.lock().unwrap().clone();
        new.hotkey = s.hotkey;
        new.min_duration = s.min_duration;
        new.whisper.language = s.language;
        new.whisper.model = s.model;
        new.whisper.model_file()?; // validates the model name
        new.cleanup.enabled = s.cleanup_enabled;
        new.cleanup.backend = s.cleanup_backend;
        new.cleanup.style = s.cleanup_style;
        new.cleanup.builtin_model = s.cleanup_builtin_model;
        cleanup::validate_builtin_model(&new.cleanup.builtin_model)?;
        new.cleanup.model = s.cleanup_model;
        new.cleanup.ollama_url = s.ollama_url;
        new.sounds.enabled = s.sounds;
        new.output.append_space = s.append_space;
        new.output.restore_clipboard = s.restore_clipboard;
        new.output.paste_key = s.paste_key;
        self.paster.lock().unwrap().reconfigure(&new.output)?;

        let old = std::mem::replace(&mut *self.cfg.lock().unwrap(), new.clone());
        self.keys.set_hotkey(&new.hotkey)?;
        self.hold.lock().unwrap().min_duration = Duration::from_secs_f64(new.min_duration);
        self.transcriber
            .lock()
            .unwrap()
            .set_language(&new.whisper.language);
        // Only on a change: a new cleaner loads its model again.
        if old.cleanup != new.cleanup || old.whisper.use_gpu() != new.whisper.use_gpu() {
            *self.cleaner.lock().unwrap() = load_cleaner(&self.paths, &new);
        }
        self.reach.lock().unwrap().reset();
        config::save(&new, &self.paths.config_file)?;
        if old.whisper.model != new.whisper.model {
            self.reload_model();
        }
        tracing::info!("settings updated");
        Ok(())
    }

    fn reload_model(self: &Arc<Self>) {
        let app = self.clone();
        self.loading.store(true, Ordering::SeqCst);
        std::thread::spawn(move || {
            let cfg = app.cfg.lock().unwrap().clone();
            match load_whisper(&app.paths, &cfg) {
                Ok(w) => {
                    *app.transcriber.lock().unwrap() = Box::new(w);
                    *app.last_error.lock().unwrap() = None;
                }
                Err(e) => {
                    tracing::error!("model load failed: {e:#}");
                    *app.last_error.lock().unwrap() = Some(format!(
                        "could not load model {:?}: {e:#}",
                        cfg.whisper.model
                    ));
                }
            }
            app.loading.store(false, Ordering::SeqCst);
        });
    }

    pub fn vocabulary(&self) -> Vec<String> {
        self.cfg.lock().unwrap().whisper.vocabulary.clone()
    }

    pub fn set_vocabulary(&self, words: Vec<String>) -> Result<Vec<String>> {
        let mut seen = std::collections::HashSet::new();
        let clean: Vec<String> = words
            .into_iter()
            .map(|w| w.trim().to_owned())
            .filter(|w| !w.is_empty() && seen.insert(w.to_lowercase()))
            .collect();
        let cfg = {
            let mut c = self.cfg.lock().unwrap();
            c.whisper.vocabulary = clean.clone();
            c.clone()
        };
        self.transcriber.lock().unwrap().set_vocabulary(&clean);
        if let Some(cleaner) = &mut *self.cleaner.lock().unwrap() {
            cleaner.set_vocabulary(&clean);
        }
        config::save(&cfg, &self.paths.config_file)?;
        Ok(clean)
    }
}
