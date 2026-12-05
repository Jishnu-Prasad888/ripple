//! Sound-card tone generator for the Bode plot (`cpal`, DECISIONS.md D14).

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use ripple_engine::ToneOutput;
use std::f64::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;

fn device_name(d: &cpal::Device) -> Option<String> {
    d.description().ok().map(|desc| desc.name().to_string())
}

/// Output devices, the default first.
pub fn list_outputs() -> Result<Vec<String>, String> {
    let host = cpal::default_host();
    let default = host.default_output_device().and_then(|d| device_name(&d));
    let mut names: Vec<String> = host
        .output_devices()
        .map_err(|e| e.to_string())?
        .filter_map(|d| device_name(&d))
        .collect();
    if let Some(def) = default {
        names.retain(|n| *n != def);
        names.insert(0, def);
    }
    Ok(names)
}

/// The tone currently wanted, read by the audio callback.
#[derive(Default)]
struct Wanted {
    /// f64 bits.
    freq: AtomicU64,
    /// f64 bits, 0–1.
    amp: AtomicU64,
}

/// A sine on every channel of a sound-card output. The stream lives on its
/// own thread (cpal streams are not `Send` on every platform); `play` and
/// `stop` only update two atomics the audio callback reads.
pub struct SoundCardTone {
    wanted: Arc<Wanted>,
    sample_rate: f64,
    quit: Option<SyncSender<()>>,
}

impl SoundCardTone {
    /// Open `device` (by name; `None` = the default output) and start a
    /// silent stream.
    pub fn open(device: Option<&str>) -> Result<SoundCardTone, String> {
        let wanted = Arc::new(Wanted::default());
        let (ready_tx, ready_rx) = sync_channel::<Result<f64, String>>(1);
        let (quit_tx, quit_rx) = sync_channel::<()>(1);
        let w = wanted.clone();
        let name = device.map(str::to_string);
        std::thread::Builder::new()
            .name("ripple-audio".into())
            .spawn(move || match start_stream(name.as_deref(), w) {
                Ok((stream, rate)) => {
                    let _ = ready_tx.send(Ok(rate));
                    let _ = quit_rx.recv();
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        let sample_rate = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "the sound card did not respond".to_string())??;
        Ok(SoundCardTone {
            wanted,
            sample_rate,
            quit: Some(quit_tx),
        })
    }

    /// The output's sample rate in Hz.
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }
}

impl ToneOutput for SoundCardTone {
    fn play(&mut self, freq_hz: f64, amplitude: f32) -> Result<(), String> {
        if freq_hz >= self.sample_rate / 2.0 {
            return Err(format!(
                "{freq_hz:.0} Hz is above the sound card's limit ({:.0} Hz)",
                self.sample_rate / 2.0
            ));
        }
        self.wanted.freq.store(freq_hz.to_bits(), Ordering::Relaxed);
        self.wanted.amp.store(
            f64::from(amplitude.clamp(0.0, 1.0)).to_bits(),
            Ordering::Relaxed,
        );
        Ok(())
    }

    fn stop(&mut self) {
        self.wanted.amp.store(0f64.to_bits(), Ordering::Relaxed);
    }
}

impl Drop for SoundCardTone {
    fn drop(&mut self) {
        if let Some(q) = self.quit.take() {
            let _ = q.send(());
        }
    }
}

fn start_stream(name: Option<&str>, wanted: Arc<Wanted>) -> Result<(cpal::Stream, f64), String> {
    let host = cpal::default_host();
    let device = match name {
        None => host.default_output_device(),
        Some(n) => host
            .output_devices()
            .map_err(|e| e.to_string())?
            .find(|d| device_name(d).as_deref() == Some(n)),
    }
    .ok_or_else(|| format!("sound output {:?} not found", name.unwrap_or("default")))?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config = supported.config();
    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, config, wanted),
        cpal::SampleFormat::I16 => build::<i16>(&device, config, wanted),
        cpal::SampleFormat::I32 => build::<i32>(&device, config, wanted),
        cpal::SampleFormat::U16 => build::<u16>(&device, config, wanted),
        cpal::SampleFormat::F64 => build::<f64>(&device, config, wanted),
        other => return Err(format!("unsupported sample format {other:?}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, f64::from(config.sample_rate)))
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    wanted: Arc<Wanted>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels).max(1);
    let rate = f64::from(config.sample_rate);
    let mut phase = 0.0f64;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let f = f64::from_bits(wanted.freq.load(Ordering::Relaxed));
                let a = f64::from_bits(wanted.amp.load(Ordering::Relaxed));
                let step = TAU * f / rate;
                for frame in data.chunks_mut(channels) {
                    let v = T::from_sample((a * phase.sin()) as f32);
                    for s in frame.iter_mut() {
                        *s = v;
                    }
                    phase = (phase + step) % TAU;
                }
            },
            |e| tracing::warn!("sound output: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}
