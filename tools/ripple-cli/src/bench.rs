//! Throughput benchmark: stream through the real pipeline (acquisition
//! thread → `ripple_core::stream` ring → consumer thread) and compare the
//! bytes received with rate × channels × elapsed time.

use ripple_core::stream::{Poll, StreamEvent, stream};
use ripple_core::{Device, DeviceConfig, DeviceError};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Ring between the threads: about 1 s at the fastest rate.
const RING_BYTES: usize = 32 * 1024 * 1024;
/// Allowed deviation of received from expected bytes.
pub const TOLERANCE: f64 = 0.005;
/// Give up if no data arrives for this long.
const NO_DATA_TIMEOUT: Duration = Duration::from_secs(3);
/// How long to wait for a replugged scope.
const RECONNECT_WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default)]
pub struct BenchResult {
    /// Bytes the consumer received after the first block.
    pub received: u64,
    /// rate × channels × time between the first and last block.
    pub expected: u64,
    pub elapsed: Duration,
    pub overruns: u64,
    pub overrun_bytes: u64,
    pub ring_lost_bytes: u64,
    pub ring_lost_events: u64,
    pub max_fill: f64,
    pub disconnects: u64,
}

impl BenchResult {
    /// (received − expected) / expected.
    pub fn deviation(&self) -> f64 {
        if self.expected == 0 {
            return -1.0;
        }
        (self.received as f64 - self.expected as f64) / self.expected as f64
    }

    pub fn pass(&self) -> bool {
        self.expected > 0
            && self.deviation().abs() <= TOLERANCE
            && self.overruns == 0
            && self.ring_lost_bytes == 0
            && self.ring_lost_events == 0
            && self.disconnects == 0
    }
}

struct Acquired {
    first_block: u64,
    first: Option<Instant>,
    last: Option<Instant>,
    overruns: u64,
    overrun_bytes: u64,
    max_fill: u64,
    disconnects: u64,
}

/// Stream `config` for `secs` (measured from the first block) and report.
pub fn run<D: Device + ?Sized>(
    dev: &mut D,
    config: &DeviceConfig,
    secs: f64,
) -> Result<BenchResult, DeviceError> {
    dev.configure(config)?;
    let (mut producer, mut consumer) = stream(RING_BYTES);
    let stats = producer.stats().clone();
    let run_for = Duration::from_secs_f64(secs);

    let (acq, consumed) = std::thread::scope(|scope| {
        let consumer_thread = scope.spawn(move || {
            let mut buf = vec![0u8; 1 << 20];
            let mut bytes = 0u64;
            loop {
                match consumer.poll(&mut buf) {
                    Poll::Data(n) => bytes += n as u64,
                    Poll::Event(_) => {}
                    Poll::Empty if consumer.is_abandoned() => break,
                    Poll::Empty => std::thread::sleep(Duration::from_micros(500)),
                }
            }
            bytes
        });

        let acq = (|| -> Result<Acquired, DeviceError> {
            let mut a = Acquired {
                first_block: 0,
                first: None,
                last: None,
                overruns: 0,
                overrun_bytes: 0,
                max_fill: 0,
                disconnects: 0,
            };
            producer.event(StreamEvent::Segment { config: *config });
            dev.start()?;
            let mut buf = vec![0u8; dev.preferred_read_size()];
            let mut last_data = Instant::now();
            loop {
                match dev.read(&mut buf, Duration::from_millis(200)) {
                    Ok(0) => {
                        if last_data.elapsed() > NO_DATA_TIMEOUT {
                            let _ = dev.stop();
                            return Err(DeviceError::Io(format!(
                                "no data for {} s",
                                NO_DATA_TIMEOUT.as_secs()
                            )));
                        }
                    }
                    Ok(n) => {
                        let now = Instant::now();
                        last_data = now;
                        if a.first.is_none() {
                            a.first = Some(now);
                            a.first_block = n as u64;
                        }
                        a.last = Some(now);
                        producer.push(&buf[..n]);
                        a.max_fill = a.max_fill.max(stats.fill.load(Ordering::Relaxed));
                        if a.first.is_some_and(|f| now - f >= run_for) {
                            break;
                        }
                    }
                    Err(DeviceError::Overrun { bytes }) => {
                        a.overruns += 1;
                        a.overrun_bytes += bytes;
                        producer.lost(bytes);
                    }
                    Err(DeviceError::Disconnected) => {
                        a.disconnects += 1;
                        producer.event(StreamEvent::Disconnected);
                        eprintln!("  scope disconnected; plug it back in to continue");
                        dev.reconnect(RECONNECT_WAIT)?;
                        dev.start()?;
                        producer.event(StreamEvent::Reconnected);
                        eprintln!("  reconnected");
                        last_data = Instant::now();
                    }
                    Err(e) => {
                        let _ = dev.stop();
                        return Err(e);
                    }
                }
            }
            dev.stop()?;
            Ok(a)
        })();
        drop(producer);
        let consumed = consumer_thread.join().unwrap_or(0);
        (acq, consumed)
    });
    let a = acq?;

    let elapsed = match (a.first, a.last) {
        (Some(f), Some(l)) => l - f,
        _ => Duration::ZERO,
    };
    let bytes_per_sec = config.rate.bytes_per_sec(config.channels) as f64;
    Ok(BenchResult {
        received: consumed.saturating_sub(a.first_block),
        expected: (bytes_per_sec * elapsed.as_secs_f64()).round() as u64,
        elapsed,
        overruns: a.overruns,
        overrun_bytes: a.overrun_bytes,
        ring_lost_bytes: stats.lost_bytes.load(Ordering::Relaxed) - a.overrun_bytes,
        ring_lost_events: stats.lost_events.load(Ordering::Relaxed) - a.overruns,
        max_fill: a.max_fill as f64 / RING_BYTES as f64,
        disconnects: a.disconnects,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ripple_core::hw::SampleRate;
    use ripple_core::{Calibration, DeviceInfo, DeviceKind};

    /// Produces bytes in real time at the configured rate, optionally
    /// dropping some to simulate a slow bus.
    struct Paced {
        info: DeviceInfo,
        config: DeviceConfig,
        started: Option<Instant>,
        sent: u64,
        /// Fraction of bytes actually delivered.
        delivered: f64,
        overrun_after: Option<u32>,
        reads: u32,
    }

    impl Paced {
        fn new(delivered: f64) -> Paced {
            Paced {
                info: DeviceInfo {
                    kind: DeviceKind::Simulator,
                    name: "paced".into(),
                    serial: None,
                    firmware: None,
                },
                config: DeviceConfig::default(),
                started: None,
                sent: 0,
                delivered,
                overrun_after: None,
                reads: 0,
            }
        }
    }

    impl Device for Paced {
        fn info(&self) -> &DeviceInfo {
            &self.info
        }
        fn configure(&mut self, c: &DeviceConfig) -> Result<(), DeviceError> {
            self.config = *c;
            Ok(())
        }
        fn config(&self) -> DeviceConfig {
            self.config
        }
        fn start(&mut self) -> Result<(), DeviceError> {
            self.started = Some(Instant::now());
            self.sent = 0;
            Ok(())
        }
        fn stop(&mut self) -> Result<(), DeviceError> {
            self.started = None;
            Ok(())
        }
        fn read(&mut self, buf: &mut [u8], _t: Duration) -> Result<usize, DeviceError> {
            let start = self.started.ok_or(DeviceError::NotStreaming)?;
            self.reads += 1;
            if self.overrun_after == Some(self.reads) {
                return Err(DeviceError::Overrun { bytes: 512 });
            }
            std::thread::sleep(Duration::from_millis(5));
            let bps = self.config.rate.bytes_per_sec(self.config.channels) as f64;
            let due = (start.elapsed().as_secs_f64() * bps * self.delivered) as u64;
            let n = (due - self.sent).min(buf.len() as u64) as usize & !1;
            self.sent += n as u64;
            Ok(n)
        }
        fn read_calibration(&mut self) -> Result<Option<Calibration>, DeviceError> {
            Ok(None)
        }
        fn write_calibration(&mut self, _c: &Calibration) -> Result<(), DeviceError> {
            Ok(())
        }
    }

    fn cfg(hz: u32) -> DeviceConfig {
        DeviceConfig {
            rate: SampleRate::from_hz(hz).unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn exact_rate_passes() {
        let mut d = Paced::new(1.0);
        let r = run(&mut d, &cfg(1_000_000), 0.5).unwrap();
        assert!(r.pass(), "{r:?} deviation {}", r.deviation());
        assert!(r.elapsed >= Duration::from_millis(500));
    }

    #[test]
    fn missing_bytes_fail() {
        let mut d = Paced::new(0.98);
        let r = run(&mut d, &cfg(1_000_000), 0.5).unwrap();
        assert!(!r.pass());
        assert!(r.deviation() < -0.01, "{}", r.deviation());
    }

    #[test]
    fn overrun_fails_and_is_counted() {
        let mut d = Paced::new(1.0);
        d.overrun_after = Some(3);
        let r = run(&mut d, &cfg(1_000_000), 0.3).unwrap();
        assert_eq!(r.overruns, 1);
        assert_eq!(r.overrun_bytes, 512);
        assert_eq!(r.ring_lost_bytes, 0);
        assert!(!r.pass());
    }
}
