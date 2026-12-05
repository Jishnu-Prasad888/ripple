//! Small min/max previews of each channel, stored in the metadata so a
//! captures browser can draw them without reading the samples.

use serde::{Deserialize, Serialize};

/// Columns in a stored thumbnail.
pub const THUMBNAIL_COLUMNS: usize = 160;

/// One channel's preview: per column, the lowest and highest raw code
/// (0–255, 128 ≈ 0 V) of the samples that fall in it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Thumbnail {
    pub min: Vec<u8>,
    pub max: Vec<u8>,
}

impl Thumbnail {
    /// Preview of a whole channel in [`THUMBNAIL_COLUMNS`] columns.
    pub fn of(samples: &[u8]) -> Thumbnail {
        let mut b = ThumbnailBuilder::new();
        b.push(samples);
        b.finish()
    }
}

/// Builds a [`Thumbnail`] from a stream of unknown length in constant memory.
///
/// Samples go into `2 × THUMBNAIL_COLUMNS` buckets of equal size; when all
/// are full, neighbours merge and the bucket size doubles. At the end the
/// buckets are spread over the output columns.
#[derive(Debug, Clone)]
pub struct ThumbnailBuilder {
    min: Vec<u8>,
    max: Vec<u8>,
    /// Samples per full bucket.
    size: u64,
    /// Samples in the current (last) bucket.
    fill: u64,
}

impl Default for ThumbnailBuilder {
    fn default() -> Self {
        ThumbnailBuilder::new()
    }
}

const BUCKETS: usize = 2 * THUMBNAIL_COLUMNS;

impl ThumbnailBuilder {
    pub fn new() -> ThumbnailBuilder {
        ThumbnailBuilder {
            min: Vec::with_capacity(BUCKETS),
            max: Vec::with_capacity(BUCKETS),
            size: 1,
            fill: 0,
        }
    }

    /// Add samples. Does not allocate.
    pub fn push(&mut self, mut samples: &[u8]) {
        while !samples.is_empty() {
            if self.min.is_empty() || self.fill == self.size {
                if self.min.len() == BUCKETS {
                    self.merge();
                }
                if self.fill == self.size || self.min.is_empty() {
                    self.min.push(u8::MAX);
                    self.max.push(u8::MIN);
                    self.fill = 0;
                }
            }
            let room = (self.size - self.fill).min(samples.len() as u64) as usize;
            let (now, rest) = samples.split_at(room);
            let (lo, hi) = now
                .iter()
                .fold((u8::MAX, u8::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x)));
            if let (Some(m), Some(x)) = (self.min.last_mut(), self.max.last_mut()) {
                *m = (*m).min(lo);
                *x = (*x).max(hi);
            }
            self.fill += room as u64;
            samples = rest;
        }
    }

    /// Halve the number of buckets by merging neighbours. Called only when
    /// every bucket is full.
    fn merge(&mut self) {
        let n = self.min.len() / 2;
        for i in 0..n {
            self.min[i] = self.min[2 * i].min(self.min[2 * i + 1]);
            self.max[i] = self.max[2 * i].max(self.max[2 * i + 1]);
        }
        self.min.truncate(n);
        self.max.truncate(n);
        self.size *= 2;
        self.fill = self.size;
    }

    /// The preview so far: [`THUMBNAIL_COLUMNS`] columns, or empty if no
    /// samples were pushed. With fewer samples than columns, samples repeat.
    pub fn finish(&self) -> Thumbnail {
        let k = self.min.len();
        if k == 0 {
            return Thumbnail::default();
        }
        let c = THUMBNAIL_COLUMNS;
        let mut t = Thumbnail {
            min: Vec::with_capacity(c),
            max: Vec::with_capacity(c),
        };
        for j in 0..c {
            let a = j * k / c;
            let b = ((j + 1) * k / c).max(a + 1).min(k);
            t.min
                .push(self.min[a..b].iter().copied().min().unwrap_or(128));
            t.max
                .push(self.max[a..b].iter().copied().max().unwrap_or(128));
        }
        t
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn whole_channel_and_streaming_agree() {
        let data: Vec<u8> = (0..1_000_003u32)
            .map(|i| ((i as f64 * 0.0007).sin() * 100.0 + 128.0) as u8)
            .collect();
        let whole = Thumbnail::of(&data);
        assert_eq!(whole.min.len(), THUMBNAIL_COLUMNS);
        let mut b = ThumbnailBuilder::new();
        for c in data.chunks(4093) {
            b.push(c);
        }
        assert_eq!(b.finish(), whole);
        // Overall extremes are preserved.
        assert_eq!(whole.min.iter().min(), data.iter().min());
        assert_eq!(whole.max.iter().max(), data.iter().max());
        for (lo, hi) in whole.min.iter().zip(&whole.max) {
            assert!(lo <= hi);
        }
    }

    #[test]
    fn columns_follow_time() {
        // A ramp: each column's range sits after the previous one's.
        let data: Vec<u8> = (0..64_000u32).map(|i| (i / 250) as u8).collect();
        let t = Thumbnail::of(&data);
        for w in t.min.windows(2) {
            assert!(w[0] <= w[1]);
        }
        assert_eq!(t.min[0], 0);
        assert_eq!(*t.max.last().unwrap(), 255);
    }

    #[test]
    fn short_and_empty() {
        assert_eq!(Thumbnail::of(&[]), Thumbnail::default());
        let t = Thumbnail::of(&[10, 20, 30]);
        assert_eq!(t.min.len(), THUMBNAIL_COLUMNS);
        assert_eq!(t.min[0], 10);
        assert_eq!(t.max[THUMBNAIL_COLUMNS - 1], 30);
    }
}
