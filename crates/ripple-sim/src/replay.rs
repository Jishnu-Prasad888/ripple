//! Replay of a saved `.ripple` capture through the `Device` trait.

use crate::pacer::{Grant, Pacer};
use ripple_core::{Calibration, Device, DeviceConfig, DeviceError, DeviceInfo, DeviceKind};
use ripple_file::{Capture, CaptureMeta, Chunk, ChunkReader, FileError};
use std::path::Path;
use std::time::Duration;

/// Replay options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayOptions {
    /// Deliver samples at the recorded rate (default), or as fast as `read`
    /// is called.
    pub paced: bool,
    /// Start again from the first sample at the end instead of returning
    /// `EndOfStream`. The wrap is a discontinuity in the signal.
    pub looping: bool,
}

impl Default for ReplayOptions {
    fn default() -> Self {
        ReplayOptions {
            paced: true,
            looping: false,
        }
    }
}

enum Source {
    /// The whole capture is `chunk`.
    Memory,
    /// Chunks are read from disk as needed, so recordings larger than RAM
    /// replay too.
    File(Box<ChunkReader>),
}

/// Streams a capture's samples in device order (interleaved for two
/// channels) at its recorded rate.
///
/// `configure` cannot change what was recorded: a configuration whose rate,
/// channel count or gains differ from the file's is rejected with
/// `Unsupported`. Coupling and calibration-output frequency have no effect
/// on recorded data and are accepted (and reflected by `config()`).
pub struct FileReplay {
    info: DeviceInfo,
    meta: CaptureMeta,
    config: DeviceConfig,
    options: ReplayOptions,
    source: Source,
    chunk: Chunk,
    /// Next sample (per channel) within `chunk`.
    offset: usize,
    /// Samples (per channel) delivered before `chunk`.
    chunk_start: u64,
    streaming: bool,
    pacer: Pacer,
}

impl FileReplay {
    /// Open a `.ripple` file. Samples stream from disk chunk by chunk.
    pub fn open(path: impl AsRef<Path>, options: ReplayOptions) -> Result<FileReplay, FileError> {
        let path = path.as_ref();
        let meta = ripple_file::read_meta(path)?;
        let reader = ChunkReader::open(path)?;
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let mut r = FileReplay::build(meta, name, options, Source::File(Box::new(reader)));
        r.load_next()?;
        Ok(r)
    }

    /// Replay a capture already in memory; `name` is shown as the device name.
    pub fn from_capture(capture: Capture, name: impl Into<String>, options: ReplayOptions) -> Self {
        let n = capture.samples_per_channel();
        let c = capture.channels.len();
        let mut data = Vec::with_capacity(n * c);
        for ch in &capture.channels {
            data.extend_from_slice(ch);
        }
        let mut r = FileReplay::build(capture.meta, name.into(), options, Source::Memory);
        r.chunk = Chunk {
            first_sample: 0,
            samples: n,
            channels: c,
            data,
        };
        r
    }

    fn build(meta: CaptureMeta, name: String, options: ReplayOptions, source: Source) -> Self {
        FileReplay {
            info: DeviceInfo {
                kind: DeviceKind::File,
                name,
                serial: meta.device.serial.clone(),
                firmware: meta.device.firmware.clone(),
            },
            config: meta.config,
            meta,
            options,
            source,
            chunk: Chunk::default(),
            offset: 0,
            chunk_start: 0,
            streaming: false,
            pacer: Pacer::new(options.paced),
        }
    }

    pub fn meta(&self) -> &CaptureMeta {
        &self.meta
    }

    /// Samples per channel in the capture.
    pub fn len(&self) -> u64 {
        self.meta.samples_per_channel
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Next sample (per channel) to be delivered.
    pub fn position(&self) -> u64 {
        self.chunk_start + self.offset as u64
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.options.looping = looping;
    }

    pub fn set_paced(&mut self, paced: bool) {
        self.options.paced = paced;
        self.pacer.paced = paced;
        self.pacer.restart(self.bytes_per_sec());
    }

    /// Move to sample `sample` (clamped to the end).
    pub fn seek(&mut self, sample: u64) -> Result<(), DeviceError> {
        self.rewind()?;
        while self.chunk_start + self.chunk.samples as u64 <= sample {
            if !self.load_next().map_err(io)? {
                self.offset = self.chunk.samples;
                return Ok(());
            }
        }
        self.offset = (sample - self.chunk_start) as usize;
        Ok(())
    }

    fn bytes_per_sec(&self) -> u64 {
        self.config.rate.bytes_per_sec(self.config.channels)
    }

    fn rewind(&mut self) -> Result<(), DeviceError> {
        self.offset = 0;
        self.chunk_start = 0;
        if let Source::File(r) = &mut self.source {
            r.rewind().map_err(io)?;
            self.chunk.samples = 0;
            self.load_next().map_err(io)?;
        }
        Ok(())
    }

    /// Replace `chunk` with the next one from disk; `false` at the end.
    fn load_next(&mut self) -> Result<bool, FileError> {
        match &mut self.source {
            Source::Memory => Ok(false),
            Source::File(r) => {
                let start = self.chunk_start + self.chunk.samples as u64;
                if r.next_chunk_into(&mut self.chunk)? {
                    self.chunk_start = start;
                    self.offset = 0;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
        }
    }

    /// Copy up to `samples` samples (per channel) into `out`, interleaving.
    fn copy_out(&mut self, out: &mut [u8], samples: usize) -> Result<usize, DeviceError> {
        let c = self.chunk.channels.max(1);
        let mut done = 0;
        let mut wrapped_empty = false;
        while done < samples {
            if self.offset >= self.chunk.samples {
                if self.load_next().map_err(io)? {
                    continue;
                }
                if !self.options.looping || wrapped_empty {
                    break;
                }
                self.rewind()?;
                // A capture with no samples must not loop forever.
                wrapped_empty = self.chunk.samples == 0;
                continue;
            }
            let take = (self.chunk.samples - self.offset).min(samples - done);
            let dst = &mut out[done * c..(done + take) * c];
            for k in 0..c {
                let src = &self.chunk.channel(k)[self.offset..self.offset + take];
                if c == 1 {
                    dst.copy_from_slice(src);
                } else {
                    for (d, &s) in dst.iter_mut().skip(k).step_by(c).zip(src) {
                        *d = s;
                    }
                }
            }
            self.offset += take;
            done += take;
        }
        Ok(done)
    }
}

fn io(e: impl std::fmt::Display) -> DeviceError {
    DeviceError::Io(e.to_string())
}

impl Device for FileReplay {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn configure(&mut self, config: &DeviceConfig) -> Result<(), DeviceError> {
        let rec = &self.meta.config;
        if config.rate != rec.rate || config.channels != rec.channels || config.gain != rec.gain {
            return Err(DeviceError::Unsupported(format!(
                "a replayed capture keeps its recorded settings ({}, {} channel(s), gains x{}/x{})",
                rec.rate,
                rec.channels.count(),
                rec.gain[0].factor(),
                rec.gain[1].factor()
            )));
        }
        self.config = *config;
        self.streaming = false;
        Ok(())
    }

    fn config(&self) -> DeviceConfig {
        self.config
    }

    /// Resumes from the current position (`seek(0)` to start over).
    fn start(&mut self) -> Result<(), DeviceError> {
        self.streaming = true;
        self.pacer.restart(self.bytes_per_sec());
        Ok(())
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.streaming = false;
        Ok(())
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, DeviceError> {
        if !self.streaming {
            return Err(DeviceError::NotStreaming);
        }
        let c = self.config.channels.count();
        // Check for the end before waiting, so EndOfStream is prompt.
        if !self.options.looping
            && self.offset >= self.chunk.samples
            && !self.load_next().map_err(io)?
        {
            return Err(DeviceError::EndOfStream);
        }
        let n = match self.pacer.grant(buf.len(), c, timeout, None) {
            Grant::Bytes(n) => n,
            Grant::Lost(_) => 0,
        };
        if n == 0 {
            return Ok(0);
        }
        let got = self.copy_out(buf, n / c)?;
        if got == 0 {
            return Err(DeviceError::EndOfStream);
        }
        self.pacer.consume((got * c) as u64);
        Ok(got * c)
    }

    fn read_calibration(&mut self) -> Result<Option<Calibration>, DeviceError> {
        Ok(Some(self.meta.calibration))
    }

    fn write_calibration(&mut self, _calibration: &Calibration) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported(
            "a replayed capture's calibration cannot be changed".into(),
        ))
    }

    fn preferred_read_size(&self) -> usize {
        let bytes = (self.bytes_per_sec() / 100).clamp(4096, 1 << 20) as usize;
        bytes / 512 * 512
    }
}
