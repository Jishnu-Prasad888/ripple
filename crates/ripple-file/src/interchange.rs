//! Exports for logic-analyser and waveform tools: sigrok `.sr` (PulseView,
//! sigrok-cli) and VCD (GTKWave and most HDL simulators).
//!
//! Both carry every stored channel twice: as an analog trace in volts at
//! the probe tip, and as a logic signal cut at the midpoint between the
//! channel's low and high levels (2nd and 98th percentile of its codes,
//! with 2 codes of hysteresis), so protocol decoders can run on it.

use crate::error::{FileError, Result};
use crate::meta::Capture;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

const FLAT_THRESHOLD: f32 = 144.0;

/// Logic threshold (raw code) for one channel: midway between its low and
/// high levels. A flat line has none, so it is compared with a point just
/// above 0 V (code 128): a line at 0 V reads 0, a steady positive level 1,
/// and noise cannot toggle it.
pub fn logic_threshold(raw: &[u8]) -> f32 {
    let mut hist = [0usize; 256];
    for &s in raw {
        hist[usize::from(s)] += 1;
    }
    let pct = |p: f64| {
        let want = (raw.len() as f64 * p) as usize;
        let mut acc = 0;
        for (code, &n) in hist.iter().enumerate() {
            acc += n;
            if acc > want {
                return code as f32;
            }
        }
        255.0
    };
    if raw.is_empty() {
        return FLAT_THRESHOLD;
    }
    let (lo, hi) = (pct(0.02), pct(0.98));
    if hi - lo < 8.0 {
        FLAT_THRESHOLD
    } else {
        (lo + hi) / 2.0
    }
}

/// Logic levels of `raw` around `thr` with 2 codes of hysteresis.
pub fn logic_levels(raw: &[u8], thr: f32) -> Vec<bool> {
    let mut high = raw.first().is_some_and(|&s| f32::from(s) >= thr);
    raw.iter()
        .map(|&s| {
            let v = f32::from(s);
            if high && v < thr - 2.0 {
                high = false;
            } else if !high && v > thr + 2.0 {
                high = true;
            }
            high
        })
        .collect()
}

fn logic(capture: &Capture) -> Vec<Vec<bool>> {
    capture
        .channels
        .iter()
        .map(|c| logic_levels(c, logic_threshold(c)))
        .collect()
}

// ----- sigrok session (.sr) ---------------------------------------------------

/// `sr_samplerate_string` style: "48 MHz", "100 kHz", "1953125 Hz".
fn samplerate_string(hz: u32) -> String {
    match hz {
        0 => "0 Hz".into(),
        h if h % 1_000_000_000 == 0 => format!("{} GHz", h / 1_000_000_000),
        h if h % 1_000_000 == 0 => format!("{} MHz", h / 1_000_000),
        h if h % 1_000 == 0 => format!("{} kHz", h / 1_000),
        h => format!("{h} Hz"),
    }
}

/// The sigrok session (format version 2): a ZIP holding `version`,
/// `metadata` (INI), `logic-1-1` (one byte per sample, bit k = logic
/// channel k) and `analog-1-<index>-1` (float32 little-endian volts).
/// Logic channels are `D1`, `D2`; analog channels `CH1`, `CH2`.
pub fn export_sr(path: impl AsRef<Path>, capture: &Capture) -> Result<()> {
    let file = BufWriter::with_capacity(1 << 16, File::create(path)?);
    export_sr_to(file, capture)
}

pub fn export_sr_to<W: Write>(out: W, capture: &Capture) -> Result<()> {
    let c = capture.channels.len();
    let n = capture.samples_per_channel();
    let mut meta = String::new();
    let _ = writeln!(meta, "[global]\nsigrok version=0.5.2\n\n[device 1]");
    let _ = writeln!(meta, "capturefile=logic-1");
    let _ = writeln!(meta, "total probes={c}");
    let _ = writeln!(
        meta,
        "samplerate={}",
        samplerate_string(capture.meta.sample_rate_hz)
    );
    let _ = writeln!(meta, "total analog={c}");
    for k in 0..c {
        let _ = writeln!(meta, "probe{}=D{}", k + 1, k + 1);
    }
    for k in 0..c {
        let _ = writeln!(meta, "analog{}=CH{}", c + k + 1, k + 1);
    }
    let _ = writeln!(meta, "unitsize=1");

    let levels = logic(capture);
    let mut packed = vec![0u8; n];
    for (k, l) in levels.iter().enumerate() {
        for (p, &h) in packed.iter_mut().zip(l) {
            if h {
                *p |= 1 << k;
            }
        }
    }
    let mut zip = ZipWriter::new(out);
    zip.add("version", b"2")?;
    zip.add("metadata", meta.as_bytes())?;
    zip.add("logic-1-1", &packed)?;
    for k in 0..c {
        let lut = capture.meta.volt_lut(k);
        let mut data = Vec::with_capacity(n * 4);
        for &s in &capture.channels[k] {
            data.extend_from_slice(&lut.volts(s).to_le_bytes());
        }
        zip.add(&format!("analog-1-{}-1", c + k + 1), &data)?;
    }
    zip.finish()?;
    Ok(())
}

/// A minimal ZIP writer: stored (uncompressed) entries, no ZIP64.
struct ZipWriter<W: Write> {
    out: W,
    offset: u64,
    central: Vec<u8>,
    entries: u16,
}

impl<W: Write> ZipWriter<W> {
    fn new(out: W) -> Self {
        ZipWriter {
            out,
            offset: 0,
            central: Vec::new(),
            entries: 0,
        }
    }

    fn add(&mut self, name: &str, data: &[u8]) -> Result<()> {
        let big = || FileError::Invalid("export too large for a ZIP without ZIP64".into());
        let size = u32::try_from(data.len()).map_err(|_| big())?;
        let offset = u32::try_from(self.offset).map_err(|_| big())?;
        let crc = crc32fast::hash(data);
        let name_len = u16::try_from(name.len()).map_err(|_| big())?;
        // 2026-01-01 00:00 in DOS format; the archive's dates are not used.
        let (time, date) = (0u16, (46u16 << 9) | (1 << 5) | 1);
        let mut local = Vec::with_capacity(30 + name.len());
        local.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes()); // version needed
        local.extend_from_slice(&0u16.to_le_bytes()); // flags
        local.extend_from_slice(&0u16.to_le_bytes()); // stored
        local.extend_from_slice(&time.to_le_bytes());
        local.extend_from_slice(&date.to_le_bytes());
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&name_len.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes()); // extra
        local.extend_from_slice(name.as_bytes());
        self.out.write_all(&local)?;
        self.out.write_all(data)?;
        let c = &mut self.central;
        c.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        c.extend_from_slice(&20u16.to_le_bytes()); // made by
        c.extend_from_slice(&20u16.to_le_bytes()); // needed
        c.extend_from_slice(&0u16.to_le_bytes());
        c.extend_from_slice(&0u16.to_le_bytes());
        c.extend_from_slice(&time.to_le_bytes());
        c.extend_from_slice(&date.to_le_bytes());
        c.extend_from_slice(&crc.to_le_bytes());
        c.extend_from_slice(&size.to_le_bytes());
        c.extend_from_slice(&size.to_le_bytes());
        c.extend_from_slice(&name_len.to_le_bytes());
        c.extend_from_slice(&[0; 8]); // extra, comment, disk, internal attrs
        c.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        c.extend_from_slice(&offset.to_le_bytes());
        c.extend_from_slice(name.as_bytes());
        self.offset += (local.len() + data.len()) as u64;
        self.entries += 1;
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        let big = || FileError::Invalid("export too large for a ZIP without ZIP64".into());
        let start = u32::try_from(self.offset).map_err(|_| big())?;
        let len = u32::try_from(self.central.len()).map_err(|_| big())?;
        self.out.write_all(&self.central)?;
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        end.extend_from_slice(&[0; 4]); // disk numbers
        end.extend_from_slice(&self.entries.to_le_bytes());
        end.extend_from_slice(&self.entries.to_le_bytes());
        end.extend_from_slice(&len.to_le_bytes());
        end.extend_from_slice(&start.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes()); // comment
        self.out.write_all(&end)?;
        self.out.flush()?;
        Ok(())
    }
}

// ----- VCD ---------------------------------------------------------------------

/// The coarsest VCD timescale that divides the sample period exactly (so
/// tools that resample, like sigrok, see the true rate), else 1 ps with
/// times rounded.
fn timescale(rate_hz: f64) -> (&'static str, f64) {
    const UNITS: [(&str, f64); 12] = [
        ("100ms", 1e-1),
        ("10ms", 1e-2),
        ("1ms", 1e-3),
        ("100us", 1e-4),
        ("10us", 1e-5),
        ("1us", 1e-6),
        ("100ns", 1e-7),
        ("10ns", 1e-8),
        ("1ns", 1e-9),
        ("100ps", 1e-10),
        ("10ps", 1e-11),
        ("1ps", 1e-12),
    ];
    let period = 1.0 / rate_hz;
    UNITS
        .iter()
        .copied()
        .find(|&(_, u)| {
            let k = period / u;
            k >= 1.0 && (k - k.round()).abs() < 1e-6
        })
        .unwrap_or(("1ps", 1e-12))
}

/// Value Change Dump. Time 0 is the first sample (the trigger time is in a
/// comment); the timescale comes from [`timescale`]. Analog channels are `real` variables
/// `CH1`, `CH2` in volts; logic channels are 1-bit wires `D1`, `D2`. Only
/// changes are written.
pub fn export_vcd(path: impl AsRef<Path>, capture: &Capture) -> Result<()> {
    let file = BufWriter::with_capacity(1 << 16, File::create(path)?);
    export_vcd_to(file, capture)
}

pub fn export_vcd_to<W: Write>(mut out: W, capture: &Capture) -> Result<()> {
    let c = capture.channels.len();
    let n = capture.samples_per_channel();
    let rate = f64::from(capture.meta.sample_rate_hz.max(1));
    let (unit_name, unit) = timescale(rate);
    let ps = |i: usize| (i as f64 / rate / unit).round() as u64;
    // Identifiers: analog '!' '"', logic '#' '$'.
    let aid = |k: usize| (b'!' + k as u8) as char;
    let lid = |k: usize| (b'#' + k as u8) as char;
    writeln!(out, "$version Ripple {} $end", env!("CARGO_PKG_VERSION"))?;
    writeln!(
        out,
        "$comment {} samples at {} Hz",
        n, capture.meta.sample_rate_hz
    )?;
    if let Some(t) = capture.meta.trigger_position {
        writeln!(out, "  trigger at {} s", t / rate)?;
    }
    if !capture.meta.note.is_empty() {
        writeln!(
            out,
            "  note: {}",
            capture.meta.note.replace("$end", "$ end")
        )?;
    }
    writeln!(out, "$end")?;
    writeln!(out, "$timescale {unit_name} $end")?;
    writeln!(out, "$scope module ripple $end")?;
    for k in 0..c {
        writeln!(out, "$var real 64 {} CH{} $end", aid(k), k + 1)?;
    }
    for k in 0..c {
        writeln!(out, "$var wire 1 {} D{} $end", lid(k), k + 1)?;
    }
    writeln!(out, "$upscope $end\n$enddefinitions $end")?;
    let luts: Vec<_> = (0..c).map(|k| capture.meta.volt_lut(k)).collect();
    let levels = logic(capture);
    let mut last_raw: Vec<Option<u8>> = vec![None; c];
    let mut last_bit: Vec<Option<bool>> = vec![None; c];
    let mut line = String::new();
    for i in 0..n {
        line.clear();
        for k in 0..c {
            let raw = capture.channels[k][i];
            if last_raw[k] != Some(raw) {
                last_raw[k] = Some(raw);
                let _ = writeln!(line, "r{} {}", luts[k].volts(raw), aid(k));
            }
            let bit = levels[k][i];
            if last_bit[k] != Some(bit) {
                last_bit[k] = Some(bit);
                let _ = writeln!(line, "{}{}", u8::from(bit), lid(k));
            }
        }
        if !line.is_empty() {
            if i == 0 {
                writeln!(out, "#0\n$dumpvars")?;
                out.write_all(line.as_bytes())?;
                writeln!(out, "$end")?;
            } else {
                writeln!(out, "#{}", ps(i))?;
                out.write_all(line.as_bytes())?;
            }
        }
    }
    if n > 0 {
        writeln!(out, "#{}", ps(n))?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::meta::CaptureMeta;
    use ripple_core::{
        Calibration, ChannelCount, DeviceConfig, DeviceInfo, DeviceKind, SampleRate,
    };

    fn capture() -> Capture {
        let config = DeviceConfig {
            rate: SampleRate::from_hz(1_000_000).unwrap(),
            channels: ChannelCount::Two,
            ..Default::default()
        };
        let device = DeviceInfo {
            kind: DeviceKind::Simulator,
            name: "test".into(),
            serial: None,
            firmware: None,
        };
        let mut meta = CaptureMeta::new(device, config, Calibration::default());
        meta.trigger_position = Some(2.0);
        let a = vec![40, 40, 200, 200, 40, 41, 200, 200];
        let b = vec![128; 8];
        Capture::new(meta, vec![a, b]).unwrap()
    }

    #[test]
    fn thresholds_and_levels() {
        assert_eq!(logic_threshold(&[40, 40, 200, 200]), 120.0);
        assert_eq!(logic_threshold(&[128, 129, 127]), FLAT_THRESHOLD);
        assert_eq!(
            logic_levels(&[40, 200, 119, 40], 120.0),
            [false, true, true, false]
        );
    }

    /// Entries of a stored ZIP, checking every CRC.
    fn unzip(z: &[u8]) -> Vec<(String, Vec<u8>)> {
        let u16_at = |i: usize| u16::from_le_bytes([z[i], z[i + 1]]) as usize;
        let u32_at = |i: usize| u32::from_le_bytes([z[i], z[i + 1], z[i + 2], z[i + 3]]) as usize;
        let end = z.len() - 22;
        assert_eq!(u32_at(end), 0x0605_4b50);
        let count = u16_at(end + 10);
        let mut p = u32_at(end + 16);
        let mut out = Vec::new();
        for _ in 0..count {
            assert_eq!(u32_at(p), 0x0201_4b50);
            let crc = u32_at(p + 16) as u32;
            let size = u32_at(p + 20);
            let name_len = u16_at(p + 28);
            let local = u32_at(p + 42);
            let name = String::from_utf8(z[p + 46..p + 46 + name_len].to_vec()).unwrap();
            assert_eq!(u32_at(local), 0x0403_4b50);
            let data_at = local + 30 + u16_at(local + 26) + u16_at(local + 28);
            let data = z[data_at..data_at + size].to_vec();
            assert_eq!(crc32fast::hash(&data), crc, "{name}");
            out.push((name, data));
            p += 46 + name_len;
        }
        out
    }

    #[test]
    fn sigrok_session_layout() {
        let cap = capture();
        let mut buf = Vec::new();
        export_sr_to(&mut buf, &cap).unwrap();
        let files = unzip(&buf);
        let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "version",
                "metadata",
                "logic-1-1",
                "analog-1-3-1",
                "analog-1-4-1"
            ]
        );
        assert_eq!(files[0].1, b"2");
        let meta = String::from_utf8(files[1].1.clone()).unwrap();
        for line in [
            "samplerate=1 MHz",
            "total probes=2",
            "total analog=2",
            "probe1=D1",
            "analog3=CH1",
            "analog4=CH2",
            "unitsize=1",
            "capturefile=logic-1",
        ] {
            assert!(meta.lines().any(|l| l == line), "{line} in\n{meta}");
        }
        assert_eq!(files[2].1, [0, 0, 1, 1, 0, 0, 1, 1]);
        let lut = cap.meta.volt_lut(0);
        let v0 = f32::from_le_bytes(files[3].1[8..12].try_into().unwrap());
        assert_eq!(v0, lut.volts(200));
        assert_eq!(files[3].1.len(), 32);
    }

    #[test]
    fn vcd_writes_changes_only() {
        let cap = capture();
        let mut buf = Vec::new();
        export_vcd_to(&mut buf, &cap).unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert!(text.contains("$timescale 1us $end"));
        assert!(text.contains("$var real 64 ! CH1 $end"));
        assert!(text.contains("$var wire 1 # D1 $end"));
        assert!(text.contains("trigger at 0.000002 s"));
        // Samples 0,1 equal; CH1 and D1 change at sample 2 (2 µs).
        let after = text.split("#2\n").nth(1).unwrap();
        let block: Vec<&str> = after.lines().take_while(|l| !l.starts_with('#')).collect();
        assert_eq!(block.len(), 2, "{block:?}");
        assert!(block[1] == "1#");
        // CH2 never changes after the dump; 41 is within the hysteresis.
        assert_eq!(text.matches(" \"\n").count(), 1);
        assert!(text.trim_end().ends_with("#8"));
    }

    /// Writes `uart.sr` and `uart.vcd` ("Hi" at 10 kBd on CH1, 1 MS/s) to
    /// `$RIPPLE_EXPORT_DIR` for checking with sigrok-cli / GTKWave:
    /// `sigrok-cli -i uart.sr -P uart:rx=D1:baudrate=10000 -A uart=rx-data`.
    #[test]
    #[ignore = "writes files for external tools"]
    fn write_samples_for_external_tools() {
        let Ok(dir) = std::env::var("RIPPLE_EXPORT_DIR") else {
            return;
        };
        let mut a = vec![200u8; 500];
        for b in *b"Hi" {
            let bits = std::iter::once(0)
                .chain((0..8).map(|i| (b >> i) & 1))
                .chain([1]);
            for x in bits {
                a.extend(std::iter::repeat_n(if x == 1 { 200 } else { 40 }, 100));
            }
            a.extend(std::iter::repeat_n(200u8, 300));
        }
        let b: Vec<u8> = (0..a.len())
            .map(|i| (128.0 + 60.0 * (i as f64 / 50.0).sin()) as u8)
            .collect();
        let mut cap = capture();
        cap = Capture::new(cap.meta.clone(), vec![a, b]).unwrap();
        let dir = std::path::Path::new(&dir);
        export_sr(dir.join("uart.sr"), &cap).unwrap();
        export_vcd(dir.join("uart.vcd"), &cap).unwrap();
    }

    #[test]
    fn vcd_timescales() {
        assert_eq!(timescale(1e6).0, "1us");
        assert_eq!(timescale(48e6).0, "1ps"); // 20.83 ns: rounded
        assert_eq!(timescale(16e6).0, "100ps"); // 62.5 ns = 625 × 100 ps
        assert_eq!(timescale(25e6).0, "10ns"); // 40 ns
        assert_eq!(timescale(100e3).0, "10us");
    }

    #[test]
    fn samplerate_strings() {
        assert_eq!(samplerate_string(48_000_000), "48 MHz");
        assert_eq!(samplerate_string(100_000), "100 kHz");
        assert_eq!(samplerate_string(1_953_125), "1953125 Hz");
    }
}
