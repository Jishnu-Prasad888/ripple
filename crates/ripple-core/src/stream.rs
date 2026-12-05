//! Lock-free single-producer/single-consumer sample stream between the
//! acquisition and processing threads.
//!
//! Samples travel through an `rtrb` byte ring. Rare events (a new segment
//! after a configuration change, lost samples, disconnects) travel through a
//! second ring, stamped with the byte position at which they occur, so the
//! consumer sees them exactly in order with the data. Neither side allocates,
//! locks or blocks.

use crate::hw::DeviceConfig;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StreamEvent {
    /// Data after this point was captured with `config` and is not
    /// contiguous with what came before (sampling was restarted).
    Segment {
        config: DeviceConfig,
    },
    /// `bytes` of samples were lost here (ring full or USB overrun).
    Lost {
        bytes: u64,
    },
    Disconnected,
    Reconnected,
    EndOfStream,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Stamped {
    at: u64,
    event: StreamEvent,
}

/// Counters readable from any thread.
#[derive(Debug, Default)]
pub struct StreamStats {
    pub pushed_bytes: AtomicU64,
    pub lost_bytes: AtomicU64,
    pub lost_events: AtomicU64,
    pub capacity: AtomicU64,
    /// Bytes waiting in the ring at the last push.
    pub fill: AtomicU64,
}

impl StreamStats {
    pub fn fill_ratio(&self) -> f32 {
        let cap = self.capacity.load(Ordering::Relaxed).max(1);
        self.fill.load(Ordering::Relaxed) as f32 / cap as f32
    }
}

pub struct StreamProducer {
    data: Producer<u8>,
    events: Producer<Stamped>,
    pos: u64,
    stats: Arc<StreamStats>,
}

pub struct StreamConsumer {
    data: Consumer<u8>,
    events: Consumer<Stamped>,
    pos: u64,
    stats: Arc<StreamStats>,
}

/// Create a stream with `capacity` bytes of sample buffer.
pub fn stream(capacity: usize) -> (StreamProducer, StreamConsumer) {
    let (dp, dc) = RingBuffer::new(capacity);
    let (ep, ec) = RingBuffer::new(1024);
    let stats = Arc::new(StreamStats::default());
    stats.capacity.store(capacity as u64, Ordering::Relaxed);
    (
        StreamProducer {
            data: dp,
            events: ep,
            pos: 0,
            stats: stats.clone(),
        },
        StreamConsumer {
            data: dc,
            events: ec,
            pos: 0,
            stats,
        },
    )
}

impl StreamProducer {
    /// Push a block of samples. If it does not fit, the whole block is dropped
    /// (keeping channel alignment) and a `Lost` event is recorded. Returns
    /// false if the block was dropped.
    pub fn push(&mut self, block: &[u8]) -> bool {
        if block.is_empty() {
            return true;
        }
        match self.data.write_chunk_uninit(block.len()) {
            Ok(chunk) => {
                let n = chunk.fill_from_iter(block.iter().copied());
                self.pos += n as u64;
                self.stats
                    .pushed_bytes
                    .fetch_add(n as u64, Ordering::Relaxed);
                let cap = self.data.buffer().capacity();
                self.stats
                    .fill
                    .store((cap - self.data.slots()) as u64, Ordering::Relaxed);
                true
            }
            Err(_) => {
                self.lost(block.len() as u64);
                false
            }
        }
    }

    /// Record lost samples at the current position.
    pub fn lost(&mut self, bytes: u64) {
        self.stats.lost_bytes.fetch_add(bytes, Ordering::Relaxed);
        self.stats.lost_events.fetch_add(1, Ordering::Relaxed);
        self.event(StreamEvent::Lost { bytes });
    }

    /// Record an event at the current position. If the event ring is full the
    /// event is dropped, but it is still counted as a loss so it is visible.
    pub fn event(&mut self, event: StreamEvent) {
        if self
            .events
            .push(Stamped {
                at: self.pos,
                event,
            })
            .is_err()
        {
            self.stats.lost_events.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn stats(&self) -> &Arc<StreamStats> {
        &self.stats
    }

    /// Bytes that can be pushed right now without loss.
    pub fn free(&self) -> usize {
        self.data.slots()
    }

    /// True once the consumer has been dropped.
    pub fn is_abandoned(&self) -> bool {
        self.data.is_abandoned()
    }
}

/// What `StreamConsumer::poll` returned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Poll {
    /// `n` bytes were copied into the buffer.
    Data(usize),
    Event(StreamEvent),
    Empty,
}

impl StreamConsumer {
    /// Return the next item: an event due at the current position, or as many
    /// bytes as fit in `buf` without running past the next event.
    pub fn poll(&mut self, buf: &mut [u8]) -> Poll {
        let next_event_at = self.events.peek().ok().map(|s| s.at);
        if next_event_at.is_some_and(|at| at <= self.pos) {
            if let Ok(s) = self.events.pop() {
                return Poll::Event(s.event);
            }
        }
        let mut want = buf.len().min(self.data.slots());
        if let Some(at) = next_event_at {
            want = want.min((at - self.pos) as usize);
        }
        if want == 0 {
            return Poll::Empty;
        }
        let Ok(chunk) = self.data.read_chunk(want) else {
            return Poll::Empty;
        };
        let (a, b) = chunk.as_slices();
        buf[..a.len()].copy_from_slice(a);
        buf[a.len()..a.len() + b.len()].copy_from_slice(b);
        chunk.commit_all();
        self.pos += want as u64;
        Poll::Data(want)
    }

    pub fn stats(&self) -> &Arc<StreamStats> {
        &self.stats
    }

    /// Bytes waiting to be read.
    pub fn available(&self) -> usize {
        self.data.slots()
    }

    pub fn is_abandoned(&self) -> bool {
        self.data.is_abandoned()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn events_arrive_in_order_with_data() {
        let (mut p, mut c) = stream(64);
        p.push(&[1, 2, 3]);
        p.event(StreamEvent::Disconnected);
        p.push(&[4, 5]);
        let mut buf = [0u8; 16];
        assert_eq!(c.poll(&mut buf), Poll::Data(3));
        assert_eq!(&buf[..3], &[1, 2, 3]);
        assert_eq!(c.poll(&mut buf), Poll::Event(StreamEvent::Disconnected));
        assert_eq!(c.poll(&mut buf), Poll::Data(2));
        assert_eq!(c.poll(&mut buf), Poll::Empty);
    }

    #[test]
    fn overflow_drops_whole_block_and_counts_it() {
        let (mut p, mut c) = stream(8);
        assert!(p.push(&[0; 6]));
        assert!(!p.push(&[0; 4]));
        assert_eq!(p.stats().lost_bytes.load(Ordering::Relaxed), 4);
        let mut buf = [0u8; 16];
        assert_eq!(c.poll(&mut buf), Poll::Data(6));
        assert_eq!(
            c.poll(&mut buf),
            Poll::Event(StreamEvent::Lost { bytes: 4 })
        );
    }

    #[test]
    fn threaded_sequence_is_gap_free() {
        let (mut p, mut c) = stream(4096);
        let total: u64 = 2_000_000;
        let t = std::thread::spawn(move || {
            let mut next = 0u64;
            let mut block = [0u8; 300];
            while next < total {
                for b in block.iter_mut() {
                    *b = (next % 251) as u8;
                    next += 1;
                }
                while p.free() < block.len() {
                    std::thread::yield_now();
                }
                assert!(p.push(&block));
            }
        });
        let mut expect = 0u64;
        let mut buf = [0u8; 1000];
        while expect < total - total % 300 {
            match c.poll(&mut buf) {
                Poll::Data(n) => {
                    for &b in &buf[..n] {
                        assert_eq!(b, (expect % 251) as u8);
                        expect += 1;
                    }
                }
                Poll::Event(e) => panic!("unexpected {e:?}"),
                Poll::Empty => std::thread::yield_now(),
            }
        }
        t.join().unwrap();
    }
}
