//! Speech-to-text with whisper.cpp (Vulkan on Linux, Metal on macOS).

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
    WhisperVadContext, WhisperVadContextParams, WhisperVadParams,
};

pub const SAMPLE_RATE: u32 = 16_000;

/// Whisper imitates the style of the text it is told came before. Without this,
/// long or rambling speech tends to come out lowercase with no punctuation.
const STYLE_PROMPT: &str = "Hello. These are my notes, written with full punctuation \
and capital letters. Each thought is its own sentence, and questions end with a question mark.";

/// Anything that turns 16 kHz mono f32 audio into text. A trait so other engines
/// (Parakeet, Core ML) can be added per platform later.
pub trait Transcriber: Send {
    fn transcribe(&mut self, audio: &[f32]) -> Result<String>;
    fn set_vocabulary(&mut self, words: &[String]);
    fn set_language(&mut self, language: &str);
}

pub struct WhisperOptions {
    pub model_path: PathBuf,
    pub vad_model_path: Option<PathBuf>,
    pub language: String,
    pub vocabulary: Vec<String>,
    pub use_gpu: bool,
    pub beam_size: i32,
}

pub struct Whisper {
    // `state` borrows from the context internally; keep the context alive alongside it.
    state: WhisperState,
    _ctx: WhisperContext,
    prompt: String,
    language: String,
    vad_model_path: Option<String>,
    /// Separate VAD pass: skip Whisper entirely when there is no speech, because
    /// Whisper invents text ("Thanks for watching!") on silence.
    vad: Option<WhisperVadContext>,
    beam_size: i32,
    threads: i32,
}

impl Whisper {
    pub fn load(opts: WhisperOptions) -> Result<Self> {
        whisper_rs::install_logging_hooks(); // route whisper.cpp's stderr chatter into `tracing`
        let path = path_str(&opts.model_path)?;
        let started = Instant::now();
        let mut params = WhisperContextParameters::default();
        params.use_gpu(opts.use_gpu).flash_attn(opts.use_gpu);
        let ctx = WhisperContext::new_with_params(path, params)
            .with_context(|| format!("loading whisper model {}", opts.model_path.display()))?;
        let state = ctx.create_state().context("creating whisper state")?;
        tracing::info!(
            "loaded {} in {:.2}s (gpu: {})",
            opts.model_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy(),
            started.elapsed().as_secs_f32(),
            opts.use_gpu
        );
        let vad_model_path = match opts.vad_model_path {
            Some(p) if p.exists() => Some(path_str(&p)?.to_owned()),
            Some(p) => {
                tracing::warn!(
                    "VAD model {} not found; transcribing without VAD",
                    p.display()
                );
                None
            }
            None => None,
        };
        let vad = match &vad_model_path {
            Some(p) => {
                let mut vp = WhisperVadContextParams::new();
                vp.set_n_threads(2);
                vp.set_use_gpu(false); // tiny model; CPU is fast and avoids GPU contention
                Some(WhisperVadContext::new(p, vp).map_err(|e| anyhow!("loading VAD model: {e}"))?)
            }
            None => None,
        };
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(4) as i32;
        let mut w = Self {
            state,
            _ctx: ctx,
            prompt: String::new(),
            language: opts.language,
            vad_model_path,
            vad,
            beam_size: opts.beam_size,
            threads,
        };
        w.set_vocabulary(&opts.vocabulary);
        // Warm up: the first run compiles GPU pipelines and allocates buffers.
        w.run_whisper(&vec![0.0; SAMPLE_RATE as usize])?;
        Ok(w)
    }

    pub fn set_beam_size(&mut self, beam_size: i32) {
        self.beam_size = beam_size.max(1);
    }

    fn vad_params() -> WhisperVadParams {
        let mut vp = WhisperVadParams::new();
        vp.set_min_silence_duration(500);
        vp
    }

    /// True if the VAD finds any speech (or there is no VAD model).
    fn has_speech(&mut self, audio: &[f32]) -> Result<bool> {
        let Some(vad) = self.vad.as_mut() else {
            return Ok(true);
        };
        let segments = vad
            .segments_from_samples(Self::vad_params(), audio)
            .map_err(|e| anyhow!("VAD failed: {e}"))?;
        Ok(segments.num_segments() > 0)
    }

    fn run_whisper(&mut self, audio: &[f32]) -> Result<String> {
        let mut params = FullParams::new(SamplingStrategy::BeamSearch {
            beam_size: self.beam_size,
            patience: -1.0,
        });
        params.set_n_threads(self.threads);
        params.set_language(if self.language.is_empty() {
            None
        } else {
            Some(&self.language)
        });
        params.set_no_context(true); // = faster-whisper's condition_on_previous_text=False
        params.set_suppress_blank(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        if !self.prompt.is_empty() {
            params.set_initial_prompt(&self.prompt);
        }
        if let Some(vad) = &self.vad_model_path {
            params.set_vad_model_path(Some(vad));
            params.enable_vad(true);
            params.set_vad_params(Self::vad_params());
        }

        self.state
            .full(params, audio)
            .map_err(|e| anyhow!("whisper failed: {e}"))?;
        let mut text = String::new();
        for seg in self.state.as_iter() {
            let s = seg
                .to_str_lossy()
                .map_err(|e| anyhow!("reading segment: {e}"))?;
            let s = s.trim();
            if !s.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(s);
            }
        }
        Ok(text)
    }
}

impl Transcriber for Whisper {
    fn transcribe(&mut self, audio: &[f32]) -> Result<String> {
        if !self.has_speech(audio)? {
            tracing::info!("no speech detected; skipping transcription");
            return Ok(String::new());
        }
        self.run_whisper(audio)
    }

    fn set_vocabulary(&mut self, words: &[String]) {
        self.prompt = if words.is_empty() {
            STYLE_PROMPT.to_owned()
        } else {
            format!("{STYLE_PROMPT} Words used: {}.", words.join(", "))
        };
    }

    fn set_language(&mut self, language: &str) {
        self.language = language.to_owned();
    }
}

fn path_str(p: &Path) -> Result<&str> {
    p.to_str()
        .ok_or_else(|| anyhow!("non-UTF-8 path: {}", p.display()))
}

/// Read a WAV file as 16 kHz mono f32, resampling and downmixing if needed.
pub fn load_wav(path: &Path) -> Result<Vec<f32>> {
    let mut reader =
        hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<_, _>>()?
        }
    };
    let ch = spec.channels as usize;
    let mono: Vec<f32> = if ch > 1 {
        samples
            .chunks(ch)
            .map(|c| c.iter().sum::<f32>() / ch as f32)
            .collect()
    } else {
        samples
    };
    Ok(crate::audio::resample(&mono, spec.sample_rate, SAMPLE_RATE))
}
