//! Headless commands for the Hantek 6022BE: identify, capture, benchmark,
//! read EEPROM, set the calibration output.

mod bench;
mod parse;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use hantek_usb::Hantek6022;
use ripple_core::hw::{CalOutput, ChannelCount, Gain, SampleRate};
use ripple_core::{Calibration, Device, DeviceConfig, DeviceError};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(
    name = "ripple-cli",
    version,
    about = "Headless tools for the Hantek 6022BE"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show USB IDs, firmware version, serial number and calibration.
    Info,
    /// Capture raw samples (interleaved CH1, CH2 bytes with two channels).
    Capture {
        /// Sample rate per channel, e.g. 10M, 500k, 20k.
        #[arg(long, value_parser = parse::rate)]
        rate: SampleRate,
        /// Number of channels, 1 or 2.
        #[arg(long, default_value_t = 2)]
        ch: u8,
        /// Duration in seconds.
        #[arg(long, default_value_t = 1.0)]
        secs: f64,
        /// Hardware gain per channel: 1, 2, 5 or 10, e.g. "1,5".
        #[arg(long, value_parser = parse::gains, default_value = "1,1")]
        gain: [Gain; 2],
        /// Output file.
        out: PathBuf,
    },
    /// Measure sustained throughput through the acquisition pipeline.
    Bench {
        /// Seconds per rate.
        #[arg(long, default_value_t = 60.0)]
        secs: f64,
        /// One rate (e.g. 15M), or "all" (default) for every supported rate.
        #[arg(long)]
        rate: Option<String>,
        /// Channels: 1 or 2. Default: 2 where the rate allows, else 1.
        #[arg(long)]
        ch: Option<u8>,
    },
    /// Hex dump of EEPROM bytes (default: the 80 calibration bytes).
    EepromRead {
        #[arg(long, default_value_t = 8)]
        addr: u16,
        #[arg(long, default_value_t = 80)]
        len: u16,
    },
    /// Set the calibration square-wave output frequency (32 Hz – 100 kHz).
    CalOut {
        #[arg(long)]
        hz: u32,
    },
    /// Run the engine without a window and serve SCPI-style remote control
    /// on 127.0.0.1 (see docs/IPC.md, "Remote control").
    Serve {
        /// TCP port; 0 picks a free one. The address is printed on stdout.
        #[arg(long, default_value_t = ripple_engine::remote::DEFAULT_PORT)]
        port: u16,
        /// Use the simulator (1 kHz sine on CH1, 1 kHz square on CH2)
        /// instead of the scope.
        #[arg(long)]
        demo: bool,
    },
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();
    match Cli::parse().command {
        Command::Info => info(),
        Command::Capture {
            rate,
            ch,
            secs,
            gain,
            out,
        } => capture(
            rate,
            parse::channels(ch).map_err(anyhow::Error::msg)?,
            secs,
            gain,
            &out,
        ),
        Command::Bench { secs, rate, ch } => bench(secs, rate.as_deref(), ch),
        Command::EepromRead { addr, len } => eeprom_read(addr, len),
        Command::CalOut { hz } => cal_out(hz),
        Command::Serve { port, demo } => serve(port, demo),
    }
}

fn serve(port: u16, demo: bool) -> Result<()> {
    use ripple_engine::remote::{HeadlessHost, Server};
    let device: Box<dyn Device> = if demo {
        let mut sim = ripple_sim::Simulator::new();
        sim.set_signal(0, ripple_sim::Signal::sine(1000.0, 1.0));
        sim.set_signal(1, ripple_sim::Signal::square(1000.0, 1.0, 0.5));
        Box::new(sim)
    } else {
        Box::new(open()?)
    };
    let host = HeadlessHost::start(device, ripple_engine::Settings::default())
        .map_err(|e| anyhow::anyhow!("starting the engine: {e}"))?;
    let server = Server::start(host, port).context("starting the server")?;
    println!("listening on {}", server.addr());
    std::io::stdout().flush()?;
    // Serve until the process is stopped (Ctrl+C).
    let _server = server;
    loop {
        std::thread::park();
    }
}

fn open() -> Result<Hantek6022> {
    let t = Instant::now();
    let dev = Hantek6022::open().context("opening the Hantek 6022BE")?;
    tracing::info!("opened in {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    Ok(dev)
}

fn info() -> Result<()> {
    let t = Instant::now();
    let mut dev = open()?;
    let opened = t.elapsed();
    let d = dev.descriptor().clone();
    let i = dev.info().clone();
    println!("Device:     {}", i.name);
    println!("USB ID:     {}", d.id);
    println!(
        "Firmware:   {} (bcdDevice 0x{:04x}){}",
        i.firmware.as_deref().unwrap_or("?"),
        d.bcd_device,
        if dev.firmware_uploaded() {
            ", uploaded by Ripple just now"
        } else {
            ", already running"
        }
    );
    println!("Serial:     {}", i.serial.as_deref().unwrap_or("(none)"));
    println!("Open time:  {:.0} ms", opened.as_secs_f64() * 1e3);
    let cal = dev.read_calibration()?;
    match &cal {
        Some(_) => println!("\nCalibration (EEPROM 0x08-0x57):"),
        None => println!("\nNo calibration stored (EEPROM blank); nominal values:"),
    }
    print_calibration(&cal.unwrap_or_default());
    Ok(())
}

fn print_calibration(cal: &Calibration) {
    println!("  ch   gain  zero code  zero >=30M  gain factor");
    for ch in 0..2 {
        for g in Gain::ALL {
            let c = cal.get(ch, g);
            println!(
                "  CH{}  x{:<3}  {:>9.3}  {:>10.3}  {:>11.4}",
                ch + 1,
                g.factor(),
                c.offset,
                c.offset_fast,
                c.gain
            );
        }
    }
}

fn capture(
    rate: SampleRate,
    channels: ChannelCount,
    secs: f64,
    gain: [Gain; 2],
    out: &PathBuf,
) -> Result<()> {
    if secs.is_nan() || secs <= 0.0 {
        bail!("--secs must be positive");
    }
    let mut dev = open()?;
    let config = DeviceConfig {
        rate,
        channels,
        gain,
        ..Default::default()
    };
    dev.configure(&config)?;
    let frame = channels.count() as u64;
    let total = (f64::from(rate.hz()) * secs).round() as u64 * frame;
    let file = std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
    let mut w = std::io::BufWriter::with_capacity(1 << 20, file);
    let mut buf = vec![0u8; dev.preferred_read_size()];
    let mut written = 0u64;
    let mut overruns = 0u64;
    let mut last_data = Instant::now();
    dev.start()?;
    while written < total {
        match dev.read(&mut buf, Duration::from_millis(200)) {
            Ok(0) => {
                if last_data.elapsed() > Duration::from_secs(3) {
                    bail!("no data from the scope for 3 s");
                }
            }
            Ok(n) => {
                last_data = Instant::now();
                let n = (n as u64).min(total - written) as usize;
                w.write_all(&buf[..n])?;
                written += n as u64;
            }
            Err(DeviceError::Overrun { bytes }) => {
                overruns += 1;
                eprintln!("warning: {bytes} bytes lost (USB overrun); the file has a gap");
            }
            Err(e) => return Err(e.into()),
        }
    }
    dev.stop()?;
    w.flush()?;
    println!(
        "wrote {written} bytes ({} at {rate}, {} channel{}) to {}{}",
        format_secs(written as f64 / rate.bytes_per_sec(channels) as f64),
        channels.count(),
        if channels.count() == 1 { "" } else { "s" },
        out.display(),
        if overruns > 0 {
            format!("; {overruns} overrun(s)")
        } else {
            String::new()
        }
    );
    Ok(())
}

fn format_secs(s: f64) -> String {
    format!("{s:.3} s")
}

fn bench(secs: f64, rate: Option<&str>, ch: Option<u8>) -> Result<()> {
    if secs.is_nan() || secs <= 0.0 {
        bail!("--secs must be positive");
    }
    let ch = ch
        .map(parse::channels)
        .transpose()
        .map_err(anyhow::Error::msg)?;
    let rates: Vec<SampleRate> = match rate {
        None | Some("all") => SampleRate::all()
            .filter(|r| !r.is_experimental())
            .filter(|r| ch.is_none_or(|c| r.allows(c)))
            .collect(),
        Some(s) => vec![parse::rate(s).map_err(anyhow::Error::msg)?],
    };
    let mut dev = open()?;
    println!(
        "{:>6} {:>2} {:>7} {:>14} {:>14} {:>8} {:>8} {:>10} {:>8}  result",
        "rate", "ch", "secs", "received", "expected", "diff%", "overruns", "ring lost", "max fill"
    );
    let mut failures = 0;
    for r in rates {
        let channels = ch.unwrap_or(if r.allows(ChannelCount::Two) {
            ChannelCount::Two
        } else {
            ChannelCount::One
        });
        if !r.allows(channels) {
            bail!("{r} is not available with two channels");
        }
        let config = DeviceConfig {
            rate: r,
            channels,
            ..Default::default()
        };
        let res = bench::run(&mut dev, &config, secs)?;
        if !res.pass() {
            failures += 1;
        }
        println!(
            "{:>6} {:>2} {:>7.2} {:>14} {:>14} {:>+8.3} {:>8} {:>10} {:>7.1}%  {}",
            parse::short(r),
            channels.count(),
            res.elapsed.as_secs_f64(),
            res.received,
            res.expected,
            res.deviation() * 100.0,
            res.overruns,
            res.ring_lost_bytes,
            res.max_fill * 100.0,
            if res.pass() { "PASS" } else { "FAIL" }
        );
        if res.overruns > 0 {
            println!("       ({} bytes lost to USB overruns)", res.overrun_bytes);
        }
        if res.disconnects > 0 {
            println!(
                "       ({} disconnect(s) during this rate)",
                res.disconnects
            );
        }
    }
    if failures > 0 {
        bail!("{failures} rate(s) failed");
    }
    println!("all rates PASS");
    Ok(())
}

fn eeprom_read(addr: u16, len: u16) -> Result<()> {
    if usize::from(addr) + usize::from(len) > 256 {
        bail!("the EEPROM has 256 bytes");
    }
    let mut dev = open()?;
    let mut buf = vec![0u8; usize::from(len)];
    dev.read_eeprom(addr, &mut buf)?;
    for (i, row) in buf.chunks(16).enumerate() {
        let hex: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
        println!("{:04x}: {}", usize::from(addr) + i * 16, hex.join(" "));
    }
    Ok(())
}

fn cal_out(hz: u32) -> Result<()> {
    let Some(out) = CalOutput::nearest(hz) else {
        bail!("{hz} Hz is outside 32 Hz – 100 kHz");
    };
    let mut dev = open()?;
    let config = DeviceConfig {
        cal_output: out,
        ..dev.config()
    };
    dev.configure(&config)?;
    println!(
        "calibration output: {} Hz (firmware code {}); it keeps running until the scope is unplugged",
        out.hz(),
        out.firmware_code()
    );
    Ok(())
}
