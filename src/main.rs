use hey_listen::indicator;
use hey_listen::{app, cleanup, config, doctor, hotkey, models, server, transcribe};

use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use clap::{Parser, Subcommand};

use config::Paths;
use transcribe::{SAMPLE_RATE, Transcriber};

#[derive(Parser)]
#[command(version, about = "Local hold-to-talk dictation")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Log every key event and more.
    #[arg(short, long, global = true)]
    verbose: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Run the dictation daemon (the default).
    Daemon {
        /// Override [cleanup].enabled from the config for this run.
        #[arg(long)]
        cleanup: Option<bool>,
    },
    /// Transcribe WAV files with the configured model and print timing.
    Transcribe {
        files: Vec<PathBuf>,
        /// Use this GGML model file instead of the configured one.
        #[arg(long)]
        model: Option<PathBuf>,
        /// Run on the CPU instead of the GPU.
        #[arg(long)]
        cpu: bool,
        /// Repeat each file this many times and report the average.
        #[arg(long, default_value_t = 1)]
        repeat: u32,
        /// Beam size for decoding (1 is fastest).
        #[arg(long)]
        beam: Option<i32>,
    },
    /// Run text through the configured cleanup model and print the result.
    Clean {
        /// The dictated text, as Whisper would write it. Without it, each line of
        /// standard input is cleaned and printed as a JSON string.
        text: Vec<String>,
        /// Use this style instead of the configured one.
        #[arg(long, value_enum)]
        style: Option<config::CleanupStyle>,
        /// Use this built-in model (or .gguf file) instead of the configured one.
        #[arg(long)]
        model: Option<String>,
    },
    /// Print the name of each key you press, to choose a hotkey.
    ListKeys,
    /// Download the configured models (Whisper, VAD, built-in cleanup) if missing.
    Download,
    /// Check permissions, devices, models and the microphone.
    Doctor,
    /// Install for this user: the programs in ~/.local/bin, a service that starts
    /// at login, and an app launcher entry.
    #[cfg(target_os = "linux")]
    Install,
    /// Remove what `install` added. Keeps settings, history and models.
    #[cfg(target_os = "linux")]
    Uninstall,
    /// Open the dashboard, starting the service if it is not running.
    #[cfg(target_os = "linux")]
    Open,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let filter = if cli.verbose {
        "debug,whisper_rs=info"
    } else {
        "info,whisper_rs=warn"
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| filter.into()),
        )
        .with_target(false)
        .init();

    let paths = Paths::detect()?;
    match cli.command.unwrap_or(Command::Daemon { cleanup: None }) {
        Command::Daemon { cleanup } => {
            let mut cfg = config::load(&paths.config_file)?;
            if let Some(c) = cleanup {
                cfg.cleanup.enabled = c;
            }
            let ui = cfg.ui.clone();
            let app = app::App::new(paths, cfg)?;
            if ui.enabled {
                server::spawn(app.clone(), ui.port)?;
            }
            #[cfg(target_os = "linux")]
            {
                // Before the tray and the window look the icon up by name.
                if let Err(e) = hey_listen::icons::install() {
                    tracing::warn!("could not install the app icon: {e:#}");
                }
                indicator::spawn(app.clone(), ui.indicator)?;
                // The window needs the main thread, so the pipeline runs beside it.
                // Without a display (an SSH session) there is no window.
                if hey_listen::gui::available() {
                    let gui = hey_listen::gui::Gui::new(app.clone())?;
                    let pipeline = app.clone();
                    std::thread::Builder::new()
                        .name("pipeline".into())
                        .spawn(move || {
                            let code = match pipeline.run() {
                                Ok(()) => 0,
                                Err(e) => {
                                    tracing::error!("{e:#}");
                                    1
                                }
                            };
                            std::process::exit(code);
                        })?;
                    gui.run();
                    return Ok(());
                }
                tracing::info!("no display: running without the app window");
            }
            #[cfg(target_os = "macos")]
            if ui.indicator {
                // AppKit needs the main thread, so the pipeline runs beside it.
                let pipeline = app.clone();
                std::thread::Builder::new()
                    .name("pipeline".into())
                    .spawn(move || {
                        let code = match pipeline.run() {
                            Ok(()) => 0,
                            Err(e) => {
                                tracing::error!("{e:#}");
                                1
                            }
                        };
                        std::process::exit(code);
                    })?;
                indicator::run(app);
            }
            app.run()?;
        }
        Command::Transcribe {
            files,
            model,
            cpu,
            repeat,
            beam,
        } => {
            let mut cfg = config::load(&paths.config_file)?;
            if cpu {
                cfg.whisper.device = "cpu".into();
            }
            let mut w = match model {
                Some(model_path) => transcribe::Whisper::load(transcribe::WhisperOptions {
                    model_path,
                    vad_model_path: Some(paths.models_dir().join(models::VAD_FILE)),
                    language: cfg.whisper.language.clone(),
                    vocabulary: cfg.whisper.vocabulary.clone(),
                    use_gpu: cfg.whisper.use_gpu(),
                    beam_size: 5,
                })?,
                None => app::load_whisper(&paths, &cfg)?,
            };
            if let Some(b) = beam {
                w.set_beam_size(b);
            }
            for f in files {
                let audio = transcribe::load_wav(&f)?;
                let secs = audio.len() as f32 / SAMPLE_RATE as f32;
                let (mut total, mut text) = (0.0, String::new());
                for _ in 0..repeat.max(1) {
                    let t = Instant::now();
                    text = w.transcribe(&audio)?;
                    total += t.elapsed().as_secs_f32();
                }
                println!(
                    "{}: {secs:.1}s audio, {:.3}s avg\n  {text}",
                    f.display(),
                    total / repeat.max(1) as f32
                );
            }
        }
        Command::Clean { text, style, model } => {
            let mut cfg = config::load(&paths.config_file)?;
            cfg.cleanup.enabled = true;
            if let Some(style) = style {
                cfg.cleanup.style = style;
            }
            if let Some(model) = model {
                cfg.cleanup.backend = config::CleanupBackend::Builtin;
                cfg.cleanup.builtin_model = model;
            }
            let cleaner = app::load_cleaner(&paths, &cfg).expect("cleanup is on");
            let t = Instant::now();
            cleaner.wait_ready()?;
            eprintln!("model ready in {:.2}s", t.elapsed().as_secs_f32());
            if text.is_empty() {
                for line in std::io::stdin().lines() {
                    println!("{}", serde_json::to_string(&cleaner.clean(line?.trim()))?);
                }
                return Ok(());
            }
            let t = Instant::now();
            println!("{}", cleaner.clean(&text.join(" ")));
            eprintln!("cleaned in {:.2}s", t.elapsed().as_secs_f32());
        }
        Command::ListKeys => hotkey::list_keys()?,
        Command::Doctor => doctor::run(&paths)?,
        #[cfg(target_os = "linux")]
        Command::Install => hey_listen::install::install()?,
        #[cfg(target_os = "linux")]
        Command::Uninstall => hey_listen::install::uninstall()?,
        #[cfg(target_os = "linux")]
        Command::Open => hey_listen::install::open(&paths)?,
        Command::Download => {
            let cfg = config::load(&paths.config_file)?;
            let dir = paths.models_dir();
            for file in [cfg.whisper.model_file()?, models::VAD_FILE.to_owned()] {
                println!("{}", models::ensure(&dir, &file)?.display());
            }
            if cfg.cleanup.enabled && cfg.cleanup.backend == config::CleanupBackend::Builtin {
                let model = cleanup::ensure_builtin_model(&cfg.cleanup.builtin_model, &dir)?;
                println!("{}", model.display());
            }
        }
    }
    Ok(())
}
