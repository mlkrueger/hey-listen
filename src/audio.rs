//! Microphone capture and chimes via cpal (ALSA→PipeWire on Linux, CoreAudio on macOS).
//!
//! cpal streams are not `Send` on every platform, so each stream lives entirely on
//! its own thread and is controlled through channels.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use crossbeam_channel::{Receiver, Sender, bounded};

use crate::transcribe::SAMPLE_RATE;

/// A live input stream, its sample buffer, and its sample rate.
type Capture = (cpal::Stream, Arc<Mutex<Vec<f32>>>, u32);

enum RecCmd {
    Start(Sender<Result<()>>),
    Stop(Sender<Vec<f32>>),
}

/// Records mono audio from the default input device; `stop` returns 16 kHz samples.
pub struct Recorder {
    tx: Sender<RecCmd>,
    active: Arc<Mutex<bool>>,
    /// When the input was last louder than `VOICE_RMS`.
    last_voice: Arc<Mutex<Instant>>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    pub fn new() -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let last_voice = Arc::new(Mutex::new(Instant::now()));
        let voice = last_voice.clone();
        std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || recorder_thread(rx, voice))
            .unwrap();
        Self {
            tx,
            active: Arc::default(),
            last_voice,
        }
    }

    pub fn is_active(&self) -> bool {
        *self.active.lock().unwrap()
    }

    pub fn start(&self) -> Result<()> {
        let (reply, done) = bounded(1);
        self.tx.send(RecCmd::Start(reply))?;
        done.recv()??;
        *self.last_voice.lock().unwrap() = Instant::now();
        *self.active.lock().unwrap() = true;
        Ok(())
    }

    /// How long the input has been quiet (since the recording started, if it never
    /// got loud). A plain level check: good enough to notice a forgotten recording.
    pub fn silent_for(&self) -> Duration {
        self.last_voice.lock().unwrap().elapsed()
    }

    pub fn stop(&self) -> Vec<f32> {
        *self.active.lock().unwrap() = false;
        let (reply, done) = bounded(1);
        if self.tx.send(RecCmd::Stop(reply)).is_err() {
            return vec![];
        }
        done.recv().unwrap_or_default()
    }
}

fn recorder_thread(rx: Receiver<RecCmd>, last_voice: Arc<Mutex<Instant>>) {
    let mut current: Option<Capture> = None;
    for cmd in rx {
        match cmd {
            RecCmd::Start(reply) => {
                if current.is_some() {
                    let _ = reply.send(Ok(()));
                    continue;
                }
                match open_input(last_voice.clone()) {
                    Ok(c) => {
                        current = Some(c);
                        let _ = reply.send(Ok(()));
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCmd::Stop(reply) => {
                let samples = match current.take() {
                    Some((stream, buf, rate)) => {
                        drop(stream);
                        let raw = std::mem::take(&mut *buf.lock().unwrap());
                        resample(&raw, rate, SAMPLE_RATE)
                    }
                    None => vec![],
                };
                let _ = reply.send(samples);
            }
        }
    }
}

/// Input blocks with an RMS level above this count as speech (about -40 dBFS).
const VOICE_RMS: f32 = 0.01;

fn open_input(last_voice: Arc<Mutex<Instant>>) -> Result<Capture> {
    let device = cpal::default_host()
        .default_input_device()
        .context("no default input device")?;
    let config = device
        .default_input_config()
        .context("reading input device config")?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    tracing::info!(
        "microphone: {}, {rate} Hz, {channels} ch, {:?}",
        device
            .description()
            .map(|d| d.name().to_owned())
            .unwrap_or_else(|_| "unknown device".into()),
        config.sample_format()
    );
    let buf: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::with_capacity(rate as usize * 30)));
    let stream = match config.sample_format() {
        SampleFormat::F32 => build_input::<f32>(
            &device,
            &config.into(),
            channels,
            buf.clone(),
            last_voice,
        ),
        SampleFormat::I16 => build_input::<i16>(
            &device,
            &config.into(),
            channels,
            buf.clone(),
            last_voice,
        ),
        SampleFormat::I32 => build_input::<i32>(
            &device,
            &config.into(),
            channels,
            buf.clone(),
            last_voice,
        ),
        SampleFormat::U16 => build_input::<u16>(
            &device,
            &config.into(),
            channels,
            buf.clone(),
            last_voice,
        ),
        other => Err(anyhow!("unsupported input sample format {other:?}")),
    }?;
    stream.play().context("starting input stream")?;
    Ok((stream, buf, rate))
}

fn build_input<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    buf: Arc<Mutex<Vec<f32>>>,
    last_voice: Arc<Mutex<Instant>>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let stream = device.build_input_stream(
        *config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mut b = buf.lock().unwrap();
            let (mut energy, mut frames) = (0.0f32, 0usize);
            for frame in data.chunks(channels) {
                let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                let sample = sum / channels as f32;
                energy += sample * sample;
                frames += 1;
                b.push(sample);
            }
            if frames > 0 && (energy / frames as f32).sqrt() > VOICE_RMS {
                *last_voice.lock().unwrap() = Instant::now();
            }
        },
        |err| tracing::warn!("input stream error: {err}"),
        None,
    )?;
    Ok(stream)
}

/// Linear-interpolation resampler. Good enough for speech going into Whisper.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    (0..out_len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let idx = pos.floor() as usize;
            let frac = (pos - idx as f64) as f32;
            let a = input[idx];
            let b = *input.get(idx + 1).unwrap_or(&a);
            a + (b - a) * frac
        })
        .collect()
}

pub fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

#[derive(Debug, Clone, Copy)]
pub enum Chime {
    Start,
    Stop,
    Lock,
    Error,
}

impl Chime {
    fn freqs(self) -> &'static [f32] {
        match self {
            Chime::Start => &[660.0, 880.0],
            Chime::Stop => &[880.0, 660.0],
            Chime::Lock => &[660.0, 880.0, 1100.0],
            Chime::Error => &[300.0, 220.0],
        }
    }
}

const TONE_SECS: f32 = 0.07;
const VOLUME: f32 = 0.25;

/// Play a short chime on the default output device without blocking.
pub fn play(chime: Chime) {
    std::thread::spawn(move || {
        if let Err(e) = play_blocking(chime) {
            tracing::debug!("chime failed: {e}");
        }
    });
}

fn play_blocking(chime: Chime) -> Result<()> {
    let device = cpal::default_host()
        .default_output_device()
        .context("no output device")?;
    let config = device.default_output_config()?;
    let rate = config.sample_rate() as f32;
    let channels = config.channels() as usize;
    let freqs = chime.freqs();
    let tone_len = (rate * TONE_SECS) as usize;
    let samples: Vec<f32> = freqs
        .iter()
        .flat_map(|&f| {
            (0..tone_len).map(move |i| {
                let t = i as f32 / rate;
                let env = (t.min(TONE_SECS - t) / 0.01).min(1.0); // 10 ms fade in/out
                (2.0 * std::f32::consts::PI * f * t).sin() * env * VOLUME
            })
        })
        .collect();
    let total = samples.len();
    let pos = Arc::new(Mutex::new(0usize));
    let stream = match config.sample_format() {
        SampleFormat::F32 => build_output::<f32>(&device, &config.into(), channels, samples, pos),
        SampleFormat::I16 => build_output::<i16>(&device, &config.into(), channels, samples, pos),
        SampleFormat::I32 => build_output::<i32>(&device, &config.into(), channels, samples, pos),
        other => Err(anyhow!("unsupported output sample format {other:?}")),
    }?;
    stream.play()?;
    std::thread::sleep(Duration::from_secs_f32(total as f32 / rate + 0.1));
    Ok(())
}

fn build_output<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    samples: Vec<f32>,
    pos: Arc<Mutex<usize>>,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let stream = device.build_output_stream(
        *config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            let mut p = pos.lock().unwrap();
            for frame in data.chunks_mut(channels) {
                let v = samples.get(*p).copied().unwrap_or(0.0);
                *p += 1;
                for s in frame {
                    *s = T::from_sample(v);
                }
            }
        },
        |err| tracing::debug!("output stream error: {err}"),
        None,
    )?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_halves_length() {
        let input: Vec<f32> = (0..32_000).map(|i| i as f32).collect();
        let out = resample(&input, 32_000, 16_000);
        assert_eq!(out.len(), 16_000);
        assert_eq!(out[1], 2.0);
    }

    #[test]
    fn resample_same_rate_is_identity() {
        assert_eq!(resample(&[1.0, 2.0], 16_000, 16_000), vec![1.0, 2.0]);
    }

    #[test]
    fn peak_is_max_abs() {
        assert_eq!(peak(&[0.1, -0.7, 0.3]), 0.7);
    }
}
