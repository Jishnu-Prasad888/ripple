//! Parsing the Intel HEX firmware image and uploading it to FX2 RAM
//! (PROTOCOL.md §2).

use crate::protocol::{CONTROL_TIMEOUT, CPUCS, REQ_RAM};
use crate::transport::{Transport, UsbError};
use ripple_core::DeviceError;

/// One control transfer's worth of firmware: `data` goes to RAM at `addr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub addr: u16,
    pub data: Vec<u8>,
}

/// True if `[addr, addr + len)` lies in RAM that request 0xA0 can write on
/// an FX2LP: 0x0000–0x3FFF (program/data) or 0xE000–0xE1FF (scratch).
fn loadable(addr: u32, len: u32) -> bool {
    let end = addr + len;
    (end <= 0x4000) || (addr >= 0xE000 && end <= 0xE200)
}

/// Parse an Intel HEX image into chunks: contiguous data records are merged
/// up to `max_chunk` bytes, in file order. Rejects record types other than
/// data and end-of-file, data outside loadable RAM and a missing EOF.
pub fn parse(hex: &str, max_chunk: usize) -> Result<Vec<Chunk>, String> {
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut eof = false;
    for record in ihex::Reader::new(hex) {
        let record = record.map_err(|e| format!("bad HEX record: {e}"))?;
        if eof {
            return Err("data after end-of-file record".into());
        }
        match record {
            ihex::Record::Data { offset, value } => {
                if !loadable(u32::from(offset), value.len() as u32) {
                    return Err(format!(
                        "record at 0x{offset:04X} ({} bytes) is outside FX2 internal RAM",
                        value.len()
                    ));
                }
                let mut rest = value.as_slice();
                let mut addr = offset;
                while !rest.is_empty() {
                    let extends = chunks.last().is_some_and(|c| {
                        usize::from(c.addr) + c.data.len() == usize::from(addr)
                            && c.data.len() < max_chunk
                    });
                    if !extends {
                        chunks.push(Chunk {
                            addr,
                            data: Vec::new(),
                        });
                    }
                    let Some(last) = chunks.last_mut() else {
                        return Err("internal: no chunk".into());
                    };
                    let take = (max_chunk - last.data.len()).min(rest.len());
                    last.data.extend_from_slice(&rest[..take]);
                    rest = &rest[take..];
                    addr = addr.wrapping_add(take as u16);
                }
            }
            ihex::Record::EndOfFile => eof = true,
            other => return Err(format!("unsupported HEX record type {other:?}")),
        }
    }
    if !eof {
        return Err("missing end-of-file record".into());
    }
    if chunks.is_empty() {
        return Err("no data records".into());
    }
    Ok(chunks)
}

/// Upload `chunks`: hold the 8051 in reset, write RAM, release reset. After
/// this the device disconnects and re-enumerates with the firmware's IDs.
pub fn upload(transport: &mut dyn Transport, chunks: &[Chunk]) -> Result<(), DeviceError> {
    let fw_err = |what: &str, e: UsbError| match e {
        UsbError::Disconnected => DeviceError::Disconnected,
        UsbError::Permission(m) => DeviceError::Permission(m),
        e => DeviceError::Firmware(format!("upload failed ({what}): {e}")),
    };
    transport
        .control_out(REQ_RAM, CPUCS, 0, &[1], CONTROL_TIMEOUT)
        .map_err(|e| fw_err("CPU reset", e))?;
    for c in chunks {
        transport
            .control_out(REQ_RAM, c.addr, 0, &c.data, CONTROL_TIMEOUT)
            .map_err(|e| fw_err(&format!("write at 0x{:04X}", c.addr), e))?;
    }
    // The device may start dropping off the bus as soon as the CPU runs, so
    // a failure of this last write is expected and harmless.
    if let Err(e) = transport.control_out(REQ_RAM, CPUCS, 0, &[0], CONTROL_TIMEOUT) {
        tracing::debug!("CPU run write returned {e} (device re-enumerating)");
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::protocol::{FIRMWARE_CHUNK, FIRMWARE_HEX};

    /// Every data byte of a HEX file as (address, byte), from an independent
    /// minimal decoder, to cross-check the merged chunks.
    fn bytes_of(hex: &str) -> Vec<(u32, u8)> {
        let mut out = Vec::new();
        for line in hex.lines().filter(|l| !l.is_empty()) {
            let raw: Vec<u8> = (1..line.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                .collect();
            let len = raw[0] as usize;
            let addr = u32::from(raw[1]) << 8 | u32::from(raw[2]);
            if raw[3] == 0 {
                for (i, &b) in raw[4..4 + len].iter().enumerate() {
                    out.push((addr + i as u32, b));
                }
            }
        }
        out
    }

    #[test]
    fn embedded_firmware_parses_and_covers_every_byte() {
        let chunks = parse(FIRMWARE_HEX, FIRMWARE_CHUNK).unwrap();
        let mut got: Vec<(u32, u8)> = chunks
            .iter()
            .flat_map(|c| {
                c.data
                    .iter()
                    .enumerate()
                    .map(move |(i, &b)| (u32::from(c.addr) + i as u32, b))
            })
            .collect();
        let mut want = bytes_of(FIRMWARE_HEX);
        got.sort();
        want.sort();
        assert_eq!(got, want);
        assert!(chunks.iter().all(|c| c.data.len() <= FIRMWARE_CHUNK));
        assert!(chunks.iter().all(|c| !c.data.is_empty()));
        // Merging must actually reduce the 283 records to far fewer transfers.
        assert!(chunks.len() < 60, "{} chunks", chunks.len());
    }

    #[test]
    fn merges_contiguous_and_splits_at_limit() {
        // Two contiguous 4-byte records at 0x0000, then one at 0x0100.
        let hex = ":0400000001020304F2\n:0400040005060708DE\n:02010000AABB98\n:00000001FF\n";
        let chunks = parse(hex, 512).unwrap();
        assert_eq!(
            chunks,
            vec![
                Chunk {
                    addr: 0,
                    data: vec![1, 2, 3, 4, 5, 6, 7, 8]
                },
                Chunk {
                    addr: 0x100,
                    data: vec![0xAA, 0xBB]
                },
            ]
        );
        let small = parse(hex, 3).unwrap();
        let sizes: Vec<(u16, usize)> = small.iter().map(|c| (c.addr, c.data.len())).collect();
        assert_eq!(sizes, vec![(0, 3), (3, 3), (6, 2), (0x100, 2)]);
    }

    #[test]
    fn rejects_bad_images() {
        assert!(parse(":0400000001020304F2\n", 512).is_err(), "no EOF");
        assert!(parse(":00000001FF\n", 512).is_err(), "no data");
        // Data at 0x8000 is external RAM, not loadable with 0xA0.
        assert!(parse(":01800000AAD5\n:00000001FF\n", 512).is_err());
        // Extended linear address record.
        assert!(parse(":020000040001F9\n:00000001FF\n", 512).is_err());
        assert!(
            parse(":0400000001020304F3\n:00000001FF\n", 512).is_err(),
            "bad checksum"
        );
    }

    #[test]
    fn loadable_ranges() {
        assert!(loadable(0x3FF0, 0x10));
        assert!(!loadable(0x3FF0, 0x11));
        assert!(loadable(0xE000, 0x200));
        assert!(!loadable(0xE1FF, 2));
        assert!(!loadable(0x4000, 1));
    }
}
