# USB driver decisions (`hantek-usb`, `ripple-cli`)

Area log per DECISIONS.md D9. Protocol facts are in `PROTOCOL.md`; this file
records the choices made on top of them.

## U1: Transfer size covers about 10 ms, clamped to 512 B – 256 KiB

Each bulk transfer is `rate × channels × 10 ms`, rounded up to a multiple of
512 bytes (the high-speed packet size; nusb rejects IN transfers that are not
a multiple of it), then clamped to 512 B – 256 KiB. A transfer only completes
when it is full, so its size sets the latency: PLAN.md's flat 64–256 KiB would
mean 1.6–6.5 s per transfer at 40 kB/s (20 kS/s, two channels), which is useless
for a live display. With the 10 ms target, every allowed rate/channel
combination lands between 5 and 26 ms per transfer (26 ms only at the 512 B
floor, 20 kS/s with one channel), and the fastest rates hit the 256 KiB ceiling
(5.5–8.7 ms). `preferred_read_size()` returns the same number so one `read`
usually takes one transfer.

## U2: Eight transfers in flight

Eight queued transfers give 40–210 ms of buffering in the host controller at
every rate (e.g. 8 × 256 KiB = 2 MiB = 70 ms at 30 MB/s), which rides out
scheduler hiccups on a loaded desktop without the latency of one huge
transfer. PLAN.md asks for 4–8; the upper end costs nothing but memory
(at most 2 MiB of mmap'd zero-copy buffers) and the FX2's own FIFO is only a
few KiB, so any gap in host polling longer than the queue is lost data.
Buffers are allocated once per `start` and resubmitted as soon as their data
is copied out, so the streaming path never allocates.

## U3: Discard 8192 bytes after every start

The first bytes after 0xE3 = 1 are stale FIFO contents and settling samples.
OpenHantek drops 2048 + 480 samples per channel (5056 bytes with two
channels, 2528 with one); Hantek6022API drops its whole first transfer. Ripple
drops a fixed 8192 bytes (16 packets), which covers OpenHantek's amount in
both channel modes with margin, keeps channel alignment (even count), and
costs at most 0.4 s at the slowest single-channel rate. It is a byte count
rather than a time because the junk is a FIFO artefact, not a time-based
settle. Marked UNVERIFIED until checked on hardware (PROTOCOL.md §10).

## U4: Accept exactly firmware 2.10

Ripple embeds firmware 2.10 and has verified the protocol only against its
source. If a 04b5:6022 device reports any other bcdDevice (e.g. a newer build
left in RAM by OpenHantek), `open` refuses with `DeviceError::Firmware` naming
both versions and telling the user to replug, which resets the RAM firmware so
Ripple can load its own. Accepting "2.x" would risk silently wrong rate tables
or calibration codes; the fix (replug) is cheap. Updating the embedded
firmware means updating `FIRMWARE_BCD` and re-running the hardware checklist.

## U5: A small `Transport`/`Connector` trait instead of mocking nusb

The driver talks to two traits: `Connector` (scan for the two IDs, open with
or without claiming interface 0) and `Transport` (vendor control in/out,
start/wait/stop bulk streaming, descriptor info). They are cut at the level
of what the 6022BE protocol needs, not at nusb's API, so the fake in the tests
is a tiny device model (bus presence, re-enumeration on the CPUCS run write,
256-byte EEPROM, scripted bulk completions) that logs every request with its
bmRequestType. Tests then compare against byte values copied from
PROTOCOL.md, not from the driver's constants. `bulk_wait` hands data to a
`&mut dyn FnMut(&[u8])` sink and resubmits before returning, which keeps
nusb's `Buffer` type out of the trait and keeps the hot path allocation-free.

## U6: Firmware upload merges records into chunks of at most 512 bytes

The HEX file has 283 data records of at most 32 bytes. Hantek6022API sends
one control transfer per record; OpenHantek merges contiguous records up to
1023 bytes. Both work, per their users. Ripple merges contiguous records up to
512 bytes (about 40 transfers instead of 283, so the upload is quick) and stays
well inside what both reference hosts send. Records outside FX2LP internal
RAM (0x0000–0x3FFF, 0xE000–0xE1FF) are rejected at parse time, so a wrong
file can never be half-written. An error on the final CPUCS run write is
ignored because the device may already be re-enumerating.

## U7: Lost data is reported per failed transfer; FIFO overflow is invisible

A bulk transfer that fails (other than by disconnect) is resubmitted and its
whole length, including any partial data, is reported once as
`DeviceError::Overrun`, after any data already received has been returned.
Dropping the partial data keeps channel alignment. The 6022BE itself has no
way to report that its FIFO overflowed: the samples simply never arrive. That
is why `ripple-cli bench` judges throughput by comparing bytes received with
rate × channels × elapsed time rather than by trusting overrun counts alone.
After 24 consecutive failures the stream is ended with a USB error instead of
reporting overruns forever.

## U8: Configuration is rejected, not silently fixed

`configure` with a rate too fast for two channels returns
`DeviceError::Unsupported` and sends nothing, rather than applying
`DeviceConfig::sanitized()`. Callers that want the clamp can call
`sanitized()` themselves; the driver never streams a configuration other than
the one it was given, so `config()` always tells the truth.

## U9: Re-enumeration waits retry permission errors

After a firmware upload the new device node appears a moment before udev
applies the `uaccess`/`plugdev` rule, so the first open can fail with EACCES.
The wait loop (100 ms polls, 5 s limit) retries permission, busy and
not-found errors and reports `DeviceError::Permission` only if the problem
persists. An already-running 04b5:6022 that cannot be opened reports the
permission error immediately.

## U10: EEPROM writes are verified and never touch bytes 0–7

`write_calibration` writes the 80 calibration bytes at address 8 in one
control transfer (as Hantek6022API does), then reads them back and fails if
they differ. The private EEPROM write helper refuses any address below 8, so
the FX2 boot record (which holds the 04b4:6022 IDs) cannot be overwritten by
Ripple. EEPROM access stops sampling like any vendor request, so the driver
ends its stream first.

## Dependencies

- `nusb =0.2.9` (hantek-usb): pure-Rust USB with queued bulk transfers; see DECISIONS.md D7.
- `ihex =3.0.0` (hantek-usb): small, dependency-free Intel HEX parser for the embedded firmware.
- `thiserror =2.0.21` (hantek-usb): `UsbError` derive; already used by ripple-core.
- `tracing =0.1.44` (hantek-usb, ripple-cli): structured logs for open, upload, disconnect and reconnect (never per block).
- `clap =4.6.10` with `derive` (ripple-cli): argument parsing and help text.
- `anyhow =1.0.105` (ripple-cli): error context in the CLI binary only; libraries keep typed errors.
- `tracing-subscriber =0.3.23` with `env-filter` (ripple-cli): prints the driver's logs, controlled by `RUST_LOG`.
