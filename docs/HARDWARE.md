# Hardware setup and checklist

Ripple supports exactly one device: the Hantek 6022BE. It needs no driver and
no root access once the udev rule below is installed. The firmware is uploaded
to the scope's RAM automatically every time it is plugged in.

## Install the udev rule (once per machine)

```sh
sudo cp udev/60-hantek6022.rules /etc/udev/rules.d/
sudo udevadm control --reload
sudo udevadm trigger
```

Then unplug and replug the scope. The rule matches both USB IDs the scope
uses (04b4:6022 before the firmware is loaded, 04b5:6022 after) and grants
access to the logged-in desktop user (`uaccess`) and to members of the
`plugdev` group. On a system without systemd-logind, add yourself to that
group: `sudo usermod -aG plugdev "$USER"`, then log out and back in.

Check that the scope is seen:

```sh
lsusb -d 04b4:6022   # freshly plugged in, before Ripple has run
lsusb -d 04b5:6022   # after Ripple has uploaded the firmware
```

If Ripple reports "permission denied … is the udev rule installed?", the rule
is missing or the scope was plugged in before the rule was loaded: replug it.

## Bring-up commands (M1)

Run from the repository root with the scope plugged in. Use a release build:
debug builds can be too slow at the fastest rates.

```sh
cargo build --release -p ripple-cli
CLI=target/release/ripple-cli

# Identify the scope: USB IDs, firmware version, serial, calibration table.
RUST_LOG=info $CLI info

# Raw EEPROM calibration bytes (80 bytes from address 8).
$CLI eeprom-read

# Calibration output at 1 kHz; probe it on both channels.
$CLI cal-out --hz 1000

# 10 s capture at 10 MS/s, both channels, gain x1 on each.
$CLI capture --rate 10M --ch 2 --secs 10 --gain 1,1 out.bin
ls -l out.bin        # expect 10e6 * 2 * 10 = 200,000,000 bytes

# Throughput at every supported rate, 60 s each (about 25 minutes).
$CLI bench --secs 60

# One rate only, shorter.
$CLI bench --rate 15M --secs 10
```

`bench` prints, per rate and channel count: bytes received vs expected, the
USB overrun count, ring-buffer losses, the highest ring fill and PASS/FAIL
(PASS = received within 0.5 % of rate × channels × elapsed time, no overruns,
no ring losses).

## Hardware checklist

Run at the end of every milestone from M1 on (PLAN.md section 10).

- [ ] Plug in cold: firmware loads, trace appears in < 2 s
- [ ] Calibration output at 1 kHz on both probes: clean, stable square wave, correct frequency and amplitude
- [ ] Every sample rate streams with zero dropped blocks for 60 s
- [ ] Unplug and replug while running: no crash, automatic recovery
- [ ] Overdrive an input: clipping warning appears

For M1 (no UI), "trace appears" means `ripple-cli info` succeeds within 2 s of
plugging in, and "replug while running" means unplugging during
`ripple-cli bench` reports a disconnect, waits, and continues once the scope is
plugged back in, without crashing.
