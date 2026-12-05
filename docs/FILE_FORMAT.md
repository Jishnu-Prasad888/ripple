# The `.ripple` capture format

Version 1. Implemented by `crates/ripple-file`; keep the two in step.
A golden v1 file, `tests/data/golden_v1.ripple`, is opened by a test in every
build (`crates/ripple-file/tests/golden.rs`), so no later build can lose the
ability to read v1.

A `.ripple` file stores the **raw 8-bit codes** exactly as the 6022BE sent
them, de-interleaved per channel and zstd-compressed, plus JSON metadata with
everything needed to turn them into volts later (configuration, calibration,
probe factors). Results can always be recomputed from a saved file.

All integers are **little-endian**. Offsets are bytes from the start of the
file.

## Layout

```
header      16 bytes
record      META      (always the first record)
record      DATA      zero or more
record      META      optional: replaces the first one (e.g. final counts)
record      INDX      optional, written when the file is finished
record      TAIL      optional, the last 16 bytes; points at INDX
```

The file is a header followed by a sequence of self-delimiting records. A
reader needs nothing but the header and the records read so far: the index is
an accelerator, never a requirement. This is what lets the data logger (M9)
append chunks to a growing file, and lets a file whose writer crashed open up
to its last complete chunk.

### Header (16 bytes)

| Offset | Size | Field | Value |
| --- | --- | --- | --- |
| 0 | 8 | magic | `89 52 49 50 50 4C 45 0A` (`\x89RIPPLE\n`) |
| 8 | 2 | `format_version` | version of the writer; `1` |
| 10 | 2 | `min_reader_version` | oldest reader version that can read this file; `1` |
| 12 | 4 | reserved | zero; readers ignore |

The `\x89` byte and the trailing `\n` catch 7-bit and line-ending mangling,
as in PNG.

### Record

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | tag, four ASCII bytes |
| 4 | 4 | `len`: payload length in bytes (u32) |
| 8 | `len` | payload |

Readers **skip records with unknown tags** (using `len`), so later versions
can add record types without breaking older readers.

### `META`: metadata

Payload: UTF-8 JSON, one object, at most 16 MiB. Fields (v1):

| Field | Type | Meaning |
| --- | --- | --- |
| `format_version` | integer | writer's format version (same as the header) |
| `created_unix_ms` | integer | capture time, Unix milliseconds, UTC |
| `device` | object | `ripple_core::DeviceInfo`: `kind` (`"Hantek"`, `"Simulator"`, `"File"`), `name`, `serial` (string or null), `firmware` (string or null) |
| `config` | object | `ripple_core::DeviceConfig`: `rate` (S/s per channel, a firmware rate), `channels` (`"One"` or `"Two"`), `gain` (`["X1"\|"X2"\|"X5"\|"X10"; 2]`), `coupling` (`["Dc"\|"Ac"; 2]`), `cal_output` (Hz) |
| `calibration` | object | `ripple_core::Calibration`: `channels[2].gains[4]` (index = X1, X2, X5, X10), each `{offset, offset_fast, gain}` |
| `channels` | array of 2 | per channel (CH1, CH2): `enabled` (bool, display only), `probe` (attenuation, 1 or 10) |
| `sample_rate_hz` | integer | rate of the stored samples, per channel; equals `config.rate` in v1 |
| `samples_per_channel` | integer | samples per channel (may be 0 in a first META written before the count was known) |
| `trigger_position` | number or null | trigger point as a fractional sample index |
| `display` | any JSON | opaque UI settings, restored on open |
| `note` | string | free text |
| `tags` | array of strings | |
| `app_version` | string | Ripple version that wrote the file |
| `thumbnail` | array, optional | added in M9 (no version bump, see below): one object per stored channel, `{ "min": [u8; 160], "max": [u8; 160] }`, the lowest and highest raw code in each of 160 equal slices of the record. Absent in older files and in a logger file whose writer did not finish |

The thumbnail lets a captures browser draw a preview from the metadata
alone (`read_meta`, a few small reads for a finished file). Writers compute
it while writing the chunks and store it in the final META record;
`ChunkWriter::finish` adds it unless the metadata already has one. With
fewer than 160 samples the samples repeat across columns; an empty record
has empty arrays. Readers must not depend on it being present.

The number of stored channels is `config.channels` (1 → CH1 only, 2 → CH1 and
CH2). Both entries of `channels` are always present. The JSON encodings of the
`ripple_core` types are part of the format: changing them is a format change.

Converting a code to volts at the probe tip for channel `c`, with
`g = config.gain[c]` and `k = calibration.channels[c].gains[g]`:

```
offset = k.offset_fast if config.rate >= 30 MS/s else k.offset
volts  = (code - offset) * k.gain * channels[c].probe / (25 * gain_factor(g))
```

(`gain_factor` = 1, 2, 5, 10; this is `ripple_core::VoltLut`.)

**Several META records:** the last complete one wins. A writer that did not
know the final sample count (or note, tags, trigger) when it started writes a
corrected META after the data. `samples_per_channel` is always recounted from
the DATA records by readers; the stored value is a hint.

### `DATA`: a chunk of samples

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | `first_sample`: per-channel index of this chunk's first sample |
| 8 | 4 | `samples`: samples per channel in this chunk (≤ 64 Mi) |
| 12 | 1 | `channels`: must equal the stored channel count |
| 13 | 1 | `codec`: `1` = zstd, planar |
| 14 | 2 | reserved, zero |
| 16 | … | compressed samples |

Codec 1: one zstd frame, with its content checksum enabled, that decompresses
to exactly `samples × channels` bytes: all CH1 codes of the chunk, then all
CH2 codes. Chunks are contiguous: each `first_sample` equals the sum of the
previous chunks' `samples`; a reader rejects a gap as corruption.

Writers use 1 Mi samples per channel per chunk by default, so a normal capture
is one or a few chunks; a logger may write shorter chunks (for example on a
timer) so that little is lost if it crashes.

### `INDX`: index (optional)

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | `meta_offset`: offset of the authoritative (last) META record |
| 8 | 8 | `total_samples` per channel |
| 16 | 4 | `count`: number of entries |
| 20 | 20 × count | entries: `offset` (u64, DATA record), `first_sample` (u64), `samples` (u32) |

### `TAIL` (optional, last 16 bytes)

A record with tag `TAIL`, `len` = 8 and a u64 payload: the offset of the INDX
record. A reader that finds a valid TAIL at the end of the file can get the
final metadata and sample count in a few small reads, without scanning the
data (this is how the captures browser lists files quickly).

## Reading rules

1. Check the magic. If `min_reader_version` is greater than the reader's own
   version, refuse with "needs a newer Ripple". Otherwise read the file, even if
   `format_version` is newer.
2. The first record must be META.
3. Read records in order, skipping unknown tags. A record whose header or
   payload runs past the end of the file marks the end of the data (an
   interrupted write). A DATA record that fails to decompress or verify **and is
   the last thing in the file** is treated the same way; one anywhere else is
   corruption and an error.
4. If a valid TAIL → INDX exists it may be used to skip work, but the result
   must be the same as reading the records.

## Writing rules

- Header, META, DATA…, then on a clean finish: META again if anything in it
  changed (always the case when the first one had `samples_per_channel: 0`),
  INDX, TAIL.
- Each DATA record is written whole and flushed to the OS before the next one
  starts, so a crash of the writing process loses only the chunk in progress.

## Versioning

- Every later Ripple version must open every older file. The v1 reader stays
  in the code base for as long as the project exists, and the golden v1 test
  must never be weakened or its file regenerated.
- Adding a JSON field: give it a default (`#[serde(default)]`), so older files
  still parse; older readers ignore unknown fields. No version bump needed.
- Adding a record type, or a DATA codec: bump `format_version`. Keep
  `min_reader_version` unchanged if older readers lose nothing essential by
  skipping it; raise it only if they would misread the file (e.g. a file whose
  samples are all in a new codec).
- Changing the meaning of an existing field or record: not allowed; add a new
  one instead.
