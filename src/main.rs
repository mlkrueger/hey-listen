use hey_listen::{app, config, doctor, hotkey, models, server, transcribe};
#[cfg(target_os = "macos")]
use hey_listen::indicator;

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
    /// Print the name of each key you press, to choose a hotkey.
    ListKeys,
    /// Download the configured model (and the VAD model) if missing.
    Download,
    /// Check permissions, devices, models and the microphone.
    Doctor,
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
        Command::ListKeys => hotkey::list_keys()?,
        Command::Doctor => doctor::run(&paths)?,
        Command::Download => {
            let cfg = config::load(&paths.config_file)?;
            let dir = paths.models_dir();
            for file in [cfg.whisper.model_file()?, models::VAD_FILE.to_owned()] {
                println!("{}", models::ensure(&dir, &file)?.display());
            }
        }
    }
    Ok(())
}
