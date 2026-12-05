//! Real-time pacing: hand out bytes no faster than a real 6022BE would
//! deliver them, measured against the wall clock since `start`.

use std::time::{Duration, Instant};

/// How long one simulated USB transfer covers: `read` returns once this
/// much data is available, like a completed bulk transfer.
const TRANSFER: Duration = Duration::from_millis(10);

pub(crate) enum Grant {
    /// This many bytes may be produced now (a multiple of `align`, maybe 0).
    Bytes(usize),
    /// The reader fell further behind than the lag limit; this many bytes
    /// were dropped, as the hardware FIFO would have overflowed.
    Lost(u64),
}

pub(crate) struct Pacer {
    pub(crate) paced: bool,
    bytes_per_sec: u64,
    start: Instant,
    emitted: u64,
}

impl Pacer {
    pub(crate) fn new(paced: bool) -> Pacer {
        Pacer {
            paced,
            bytes_per_sec: 1,
            start: Instant::now(),
            emitted: 0,
        }
    }

    pub(crate) fn restart(&mut self, bytes_per_sec: u64) {
        self.bytes_per_sec = bytes_per_sec.max(1);
        self.start = Instant::now();
        self.emitted = 0;
    }

    /// Record `n` bytes as produced (or lost).
    pub(crate) fn consume(&mut self, n: u64) {
        self.emitted += n;
    }

    fn allowed_at(&self, t: Instant) -> u64 {
        let ns = t.saturating_duration_since(self.start).as_nanos();
        (ns * u128::from(self.bytes_per_sec) / 1_000_000_000) as u64
    }

    fn time_of(&self, bytes: u64) -> Instant {
        let ns = u128::from(bytes) * 1_000_000_000 / u128::from(self.bytes_per_sec);
        self.start + Duration::from_nanos(u64::try_from(ns).unwrap_or(u64::MAX))
    }

    /// Wait up to `timeout` until bytes are due, then grant up to `want`.
    pub(crate) fn grant(
        &mut self,
        want: usize,
        align: usize,
        timeout: Duration,
        lag_limit: Option<u64>,
    ) -> Grant {
        let align = align.max(1);
        let want = want / align * align;
        if !self.paced || want == 0 {
            return Grant::Bytes(want);
        }
        let now = Instant::now();
        let backlog = self.allowed_at(now).saturating_sub(self.emitted);
        if let Some(limit) = lag_limit {
            if backlog > limit {
                let lost = backlog / align as u64 * align as u64;
                return Grant::Lost(lost);
            }
        }
        // Return when one transfer's worth (or `want`, if smaller) is due.
        let transfer = (self.bytes_per_sec as f64 * TRANSFER.as_secs_f64()) as usize;
        let target = (transfer / align * align).clamp(align, want) as u64;
        if backlog < target {
            let due = self.time_of(self.emitted + target);
            let deadline = now + timeout;
            std::thread::sleep(due.min(deadline).saturating_duration_since(now));
        }
        let ready = self.allowed_at(Instant::now()).saturating_sub(self.emitted);
        let n = (ready.min(want as u64) as usize) / align * align;
        Grant::Bytes(n)
    }
}
