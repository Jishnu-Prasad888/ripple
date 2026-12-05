//! Bytes received from USB but not yet handed to the caller.
//!
//! A completed transfer may hold more than the caller's buffer, and with two
//! channels a byte count may end mid-sample; whatever is left waits here.
//! Fixed capacity, allocated once per stream start.

#[derive(Debug)]
pub(crate) struct Carry {
    buf: Vec<u8>,
    start: usize,
    end: usize,
}

impl Carry {
    pub(crate) fn new(capacity: usize) -> Carry {
        Carry {
            buf: vec![0; capacity],
            start: 0,
            end: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.end - self.start
    }

    pub(crate) fn clear(&mut self) {
        self.start = 0;
        self.end = 0;
    }

    /// Append `data`. Returns the number of bytes that did not fit (dropped).
    pub(crate) fn push(&mut self, data: &[u8]) -> usize {
        if self.buf.len() - self.end < data.len() && self.start > 0 {
            self.buf.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
        }
        let n = data.len().min(self.buf.len() - self.end);
        self.buf[self.end..self.end + n].copy_from_slice(&data[..n]);
        self.end += n;
        data.len() - n
    }

    /// Copy out as many whole `frame`-byte samples as fit in `out`.
    pub(crate) fn take_frames(&mut self, out: &mut [u8], frame: usize) -> usize {
        let n = self.len().min(out.len()) / frame * frame;
        out[..n].copy_from_slice(&self.buf[self.start..self.start + n]);
        self.start += n;
        if self.start == self.end {
            self.clear();
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_frames_and_leftover() {
        let mut c = Carry::new(8);
        assert_eq!(c.push(&[1, 2, 3, 4, 5]), 0);
        let mut out = [0u8; 8];
        assert_eq!(c.take_frames(&mut out, 2), 4);
        assert_eq!(&out[..4], &[1, 2, 3, 4]);
        assert_eq!(c.len(), 1);
        assert_eq!(c.take_frames(&mut out, 2), 0);
        // Compacts to make room, keeping order.
        assert_eq!(c.push(&[6, 7, 8, 9, 10, 11, 12]), 0);
        assert_eq!(c.take_frames(&mut out, 2), 8);
        assert_eq!(out, [5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn small_output_and_overflow() {
        let mut c = Carry::new(4);
        assert_eq!(c.push(&[1, 2, 3, 4, 5, 6]), 2);
        let mut out = [0u8; 3];
        assert_eq!(c.take_frames(&mut out, 2), 2);
        assert_eq!(c.take_frames(&mut out, 1), 2);
        assert_eq!(&out[..2], &[3, 4]);
    }
}
