# Hantek 6022BE firmware

`dso6022be-firmware.hex` is the open-source custom firmware for the Hantek
6022BE (Cypress FX2LP). Ripple embeds it in the `hantek-usb` crate and uploads
it to the scope's RAM on every plug-in; nothing is written to the device's
flash or EEPROM, so the scope cannot be bricked by it.

| | |
| --- | --- |
| Source repository | <https://github.com/Ho-Ro/Hantek6022API> |
| Commit | `cf6a1032f1064397b98da6f297f7ba6f71b5fb78` |
| File in that repository | `PyHT6022/Firmware/HEX/dso6022be-firmware.hex` |
| Release | 2.10.9 (firmware version 2.10, USB bcdDevice 0x0210) |
| MD5 | `a98eac0e2e1a0611a1cfb08ff859634b` |
| Firmware source | `Firmware/DSO6022BE/` and `Firmware/fx2lib/` in the same repository and commit |

The file is copied unmodified. Do not edit it; to update, copy a newer
release's file, update this table and the accepted version in
`crates/hantek-usb`, and re-run the hardware checklist in `docs/HARDWARE.md`.

## Licence

- The Hantek6022API repository is licensed under the GNU General Public
  License version 3 (`LICENSE`, copied verbatim from the repository root).
- The firmware sources (`dso6022be.c`, `scope6022.inc`) carry LGPL-2.1-or-later
  headers (Copyright 2009 Ubixum, Inc.; 2015 Jochen Hoenicke; 2019-2024 Martin
  Homuth-Rosemann). `descriptor.inc` is LGPL-2.1 (Ubixum) plus
  GPL-2.0-or-later (Stefan Brüns).
- fx2lib, which the firmware is built on, ships `COPYING` (GPL-3.0) and
  `COPYING.LESSER` (LGPL-3.0); they are copied here as `fx2lib-COPYING` and
  `fx2lib-COPYING.LESSER`.

The corresponding source is available at the repository and commit above.
Ripple itself is GPL-3.0-or-later (see `docs/DECISIONS.md` D5).
