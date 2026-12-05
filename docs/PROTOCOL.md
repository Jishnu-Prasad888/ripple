# Hantek 6022BE USB protocol (custom open-source firmware)

Status: verified against firmware and host source at pinned commits (M1). Every fact below was read from source code; anything not confirmed in source is marked **UNVERIFIED**. Nothing here has yet been confirmed on a physical scope by the Ripple project: section 10 lists what the first hardware run must check.

The firmware Ripple embeds is the 2.10 build described in section 9 (`firmware/dso6022be-firmware.hex`). The driver that implements this document is `crates/hantek-usb`; its tests check every control request byte-for-byte against the tables below.

Licence note: the referenced projects are GPL/LGPL. This document records interface facts (numbers, layouts, behaviour) only. It contains no copied code.

## Sources and pinned revisions

| Tag | Repository | Commit (cloned 2026-12-05) |
|-----|------------|----------------------------|
| **HT** | https://github.com/Ho-Ro/Hantek6022API | `cf6a1032f1064397b98da6f297f7ba6f71b5fb78` (2026-10-10) |
| **OH** | https://github.com/OpenHantek/OpenHantek6022 | `00a622ab2e18290af7c4290e492dadbec3321fb7` |
| **SW** | https://sigrok.org/wiki/Hantek_6022BE | fetched 2026-12-05 |

Permalink prefixes:

- HT: `https://github.com/Ho-Ro/Hantek6022API/blob/cf6a1032f1064397b98da6f297f7ba6f71b5fb78/`
- OH: `https://github.com/OpenHantek/OpenHantek6022/blob/00a622ab2e18290af7c4290e492dadbec3321fb7/`

Citations below use the form `HT:path#Lx-Ly`. Append the path and `#Lx-Ly` to the prefix to get the permalink.

Key firmware files (HT): `Firmware/DSO6022BE/dso6022be.c` (6022BE-specific gain and coupling code), `Firmware/DSO6022BE/scope6022.inc` (the shared main loop and vendor-request handler, included by dso6022be.c), `Firmware/DSO6022BE/descriptor.asm` and `Firmware/DSO6022BE/descriptor.inc` (USB descriptors). The firmware is built on fx2lib (`Firmware/fx2lib`).

Note: the path is `Firmware/` with a capital F, not `firmware/`.

---

## 1. USB vendor and product IDs

| State | VID:PID | Source |
|-------|---------|--------|
| Stock / no firmware (FX2 boots in C0 mode and takes VID/PID from EEPROM) | **04B4:6022** | HT:`PyHT6022/LibUsbScope.py#L37`, `#L40`; HT:`docs/README.md#L65-L70` (the EEPROM first 8 bytes are `c0 b4 04 22 60 00 00 00`); OH:`openhantek/src/hantekdso/models/modelDSO6022.cpp#L117` |
| Custom firmware running (after re-enumeration) | **04B5:6022** | HT:`Firmware/DSO6022BE/descriptor.asm#L20-L21` (VID/PID stored byte-swapped for `.dw`, with comments giving 0x04B5 and 0x6022); HT:`PyHT6022/LibUsbScope.py#L38`; OH:`modelDSO6022.cpp#L117` |
| bcdDevice after custom firmware | **0x0210** (= FW 2.10) | HT:`Firmware/DSO6022BE/descriptor.inc#L40` and `#L100`; see section 7 |
| Related models (same protocol family) | 6022BL 04B4:602A → 04B5:602A; Voltcraft DSO-2020 04B4:2020 → 04B5:6022 (it loads the BE firmware) | HT:`udev/60-hantek6022api.rules#L7-L12`; OH:`modelDSO6022.cpp#L125-L137` |

The custom firmware's strings are Manufacturer "OpenHantek" and Product "DSO-6022BE". The Serial string is 12 hex characters built from the FX2LP unique ID. Sources: HT:`Firmware/DSO6022BE/descriptor.asm#L41-L49` and HT:`Firmware/DSO6022BE/scope6022.inc#L459-L491`.

Caution: the Makefile in `Firmware/DSO6022BE/` defines `VID=0x04b4 PID=0x6022`. These are used only by its `load`/`iic` targets to find the unconfigured device, not for the descriptor. Source: HT:`Firmware/DSO6022BE/fx2.mk` (VID?/PID? defaults).

Caution: per SW, sigrok's own fx2lafw firmware re-enumerates as **1d50:608e**. That is a different firmware. With the Ho-Ro/OpenHantek firmware the device comes back as 04B5:6022.

### udev rules (paraphrased)

HT:`udev/60-hantek6022api.rules#L3-L5` has two rules, one per state of the 6022BE. Both match:

- subsystem `usb`
- action `add`
- `ENV{DEVTYPE}` = `usb_device`
- `ATTRS{idVendor}` = `04b4` (rule 1, before firmware) or `04b5` (rule 2, after firmware)
- `ATTRS{idProduct}` = `6022`

Both rules apply `TAG+="uaccess"`, `TAG+="udev-acl"` and `GROUP="plugdev"`. Equivalent rules exist for 602a (BL), 04b4:2020 (DSO-2020) and 6021.

OH:`utils/udev_rules/60-openhantek.rules#L3-L9` has the same two 6022BE ID pairs. Differences from HT:

- It first jumps out (GOTO) unless the action is add or change, the subsystem is usb, usbmisc or usb_device, and DEVTYPE is usb_device.
- It also sets `MODE="660"`.

---

## 2. FX2 firmware load procedure

| Item | Value | Source |
|------|-------|--------|
| CPUCS register | **0xE600** (FX2/FX2LP) | HT:`PyHT6022/Firmware/__init__.py#L14-L15`, `#L36-L37`; OH:`openhantek/src/usb/ezusb.cpp#L602-L609` |
| Load request | bRequest **0xA0** ("RW_INTERNAL"). It is implemented by the FX2 silicon, not by any firmware, so it works on the unconfigured device. | OH:`ezusb.cpp#L124` (comment: "hardware implements this one") |
| bmRequestType (write) | **0x40** (vendor, device, host-to-device) | HT:`PyHT6022/LibUsbScope.py#L333-L335`; OH:`ezusb.cpp#L136-L137` |
| bmRequestType (read back) | **0xC0** | OH:`ezusb.cpp#L156-L157` (python-libusb1 `controlRead` sets the IN bit itself; HT:`LibUsbScope.py#L378`) |
| wValue | Target RAM address, low 16 bits | HT:`PyHT6022/Firmware/__init__.py#L30` (`value` = record address); OH:`ezusb.cpp#L137` (`addr & 0xFFFF`) |
| wIndex | 0. OH sends `addr >> 16`, which is always 0 for FX2. | HT:`LibUsbScope.py#L43-L44`; OH:`ezusb.cpp#L137` |
| Data | The bytes to write | — |
| Chunk size | HT sends **one control transfer per Intel-HEX data record** (records in the shipped hex are ≤ 0x20 = 32 bytes). OH merges contiguous records into segments of up to **1023 bytes**. Both work. | HT:`PyHT6022/Firmware/__init__.py#L27-L30`; OH:`ezusb.cpp#L235`, `#L244-L251`, and the merge condition at `#L325-L330` |
| RAM limits (FX2LP) | Internal 0x0000-0x3FFF and 0xE000-0xE1FF. Anything else is "external" and would need 0xA3 plus a 2nd-stage loader. The 6022BE firmware loads via 0xA0 only (OH calls the loader with stage 0). | OH:`ezusb.cpp#L96-L110`; OH:`openhantek/src/usb/uploadFirmware.cpp#L62` |
| Timeouts | OH uses 1000 ms per transfer and retries timeouts up to 5 times. HT uses 60 s. | OH:`ezusb.cpp#L137`, `#L375`, `#L416-L419`; HT:`LibUsbScope.py#L310` |

### Sequence

1. Write 1 byte **0x01** to 0xE600 (CPUCS). This holds the 8051 in reset.
2. Write every HEX data record (type 00) to its address with 0xA0. The EOF record (type 01) ends the file. Any other record type is an error in HT.
3. Write 1 byte **0x00** to 0xE600. This releases reset and the 8051 starts.

Sources: HT:`PyHT6022/Firmware/__init__.py#L12-L38`; OH:`ezusb.cpp#L171-L190` and `#L620-L676`.

OH tolerates `LIBUSB_ERROR_IO` on the final run write, because the device may already be disappearing (OH:`ezusb.cpp#L179-L181`).

After the run write, the firmware disconnects and re-enumerates unconditionally (`RENUMERATE_UNCOND`, HT:`scope6022.inc#L521`). It returns as 04B5:6022. HT then closes the handle, sleeps 0.5 s and re-scans every 0.1 s until the device reappears (HT:`LibUsbScope.py#L337-L343`). HT treats the firmware as present when VID = 0x04B5 **and** bcdDevice equals the expected version (HT:`LibUsbScope.py#L188-L194`). On Linux it detaches any kernel driver and claims interface 0 (HT:`LibUsbScope.py#L243-L246`).

---

## 3. Vendor control requests handled by the custom firmware

Dispatch path: fx2lib passes every non-standard bRequest to `handle_vendorcommand`. If that returns FALSE, EP0 is **STALLed**. Source: HT:`Firmware/fx2lib/lib/setupdat.c#L124-L128`.

Handler: HT:`Firmware/DSO6022BE/scope6022.inc#L387-L434`.

**Side effect of every vendor request:** the handler calls `stop_sampling()` first, sets the LED red, and only then decodes the request (HT:`scope6022.inc#L388-L392`). Consequences:

- Any vendor request, including a gain change or an EEPROM read, aborts the GPIF acquisition.
- The host must re-issue 0xE3 with 1 after changing settings.

For 0xE0-0xE6 the firmware arms EP0 for the 1-byte OUT data stage and reads the parameter from `EP0BUF[0]` (HT:`scope6022.inc#L394-L399`). wValue and wIndex are **ignored** for 0xE0-0xE6. Hosts send 0 (HT:`LibUsbScope.py#L49-L82`; HT:`docs/README.md#L35`).

| bRequest | Name | bmRequestType | wValue | wIndex | Data stage | Firmware behaviour | Source |
|----------|------|---------------|--------|--------|------------|--------------------|--------|
| **0xA0** | RAM / CPUCS access | 0x40 write, 0xC0 read | address | 0 | bytes | Handled by FX2 hardware, not the firmware (see section 2). HT also uses it to read RAM back: CPUCS=1, 0xC0 reads, CPUCS=0. | HT:`LibUsbScope.py#L358-L386` |
| **0xA2** | EEPROM read / write | **0xC0** = read, **0x40** = write. Any other type → STALL. | **EEPROM byte address** | 0 | read: wLength bytes IN; write: wLength bytes OUT | I²C EEPROM at **0x51**. Data moves in chunks of at most 64 bytes through EP0. Writes fail (STALL) if `eeprom_write` fails. | HT:`scope6022.inc#L339-L381`, `#L402-L403`; host: HT:`LibUsbScope.py#L490-L517` |
| **0xE0** | CH1 gain | 0x40 | 0 | 0 | 1 byte (gain) | Accepts 1, 2, 5, 10. Anything else → FALSE → STALL. | HT:`scope6022.inc#L405-L406`; HT:`dso6022be.c#L118-L142` |
| **0xE1** | CH2 gain | 0x40 | 0 | 0 | 1 byte | Same as 0xE0, for channel 2. | HT:`scope6022.inc#L408-L409` |
| **0xE2** | Sample rate | 0x40 | 0 | 0 | 1 byte (rate ID, see section 4) | Looks the ID up in a table. An unknown ID → STALL. Loads the GPIF waveform and IFCONFIG. | HT:`scope6022.inc#L237-L264`, `#L411-L412` |
| **0xE3** | Start sampling | 0x40 | 0 | 0 | 1 byte | **0x01 = start**: LED green, FIFO reset, GPIF triggered. Any other value: no start, returns TRUE. Sampling is already stopped by the common pre-step, so **0x00 acts as stop**. | HT:`scope6022.inc#L414-L421`, `#L146-L171`; host: HT:`LibUsbScope.py#L521-L543` |
| **0xE4** | Channel count | 0x40 | 0 | 0 | 1 byte | 1 or 2. Sets EP2/EP6 FIFOCFG to 8 or 9 (byte- or word-wide FIFO). Any other value → STALL. | HT:`scope6022.inc#L110-L120`, `#L423-L424` |
| **0xE5** | AC/DC coupling | 0x40 | 0 | 0 | 1 byte bitmask | **bit 0 = CH1, bit 4 = CH2; 1 = DC, 0 = AC.** Drives PE3 (CH1) and PE0 (CH2). Has no effect without the AC/DC hardware mod. Always returns TRUE. | HT:`dso6022be.c#L50-L68`; HT:`LibUsbScope.py#L73-L78`, `#L992-L1014`; HT:`docs/README.md#L23-L24` |
| **0xE6** | Calibration output frequency | 0x40 | 0 | 0 | 1 byte (encoded, see section 6) | Out-of-range → STALL. | HT:`scope6022.inc#L267-L301`, `#L429-L430` |

Requests that do **not** exist in this firmware:

- **No firmware-version request.** The version is reported in the device descriptor's **bcdDevice** (section 7).
- **No separate stop request.** Use 0xE3 with 0x00. Any other vendor request also stops sampling.
- **0xA3** (`CONTROL_MEMORY`) is defined in OH's enum (OH:`openhantek/src/hantekprotocol/controlcode.h#L49`) but this firmware does not handle it. It would STALL.

Standard requests with custom behaviour: SET_INTERFACE on interface 0 selects alt 0 (bulk EP 0x86) or alt 1+ (isochronous EP 0x82). GET_INTERFACE returns the current alt setting (HT:`scope6022.inc#L304-L323`, `#L174-L196`).

Power-on defaults set by firmware `init()` (HT:`scope6022.inc#L437-L456`, `#L494-L539`):

- gain 1 on both channels
- rate ID 1 (1 MS/s)
- 2 channels
- alt 0 (bulk)
- both channels DC (IOE initialised to 0x09; HT:`dso6022be.c#L36-L39`)
- calibration timer reload 2000. By the formula in section 6 that gives **1 kHz** (derived, not stated explicitly).

---

## 4. Sample-rate ID table (0xE2)

Firmware table: HT:`Firmware/DSO6022BE/scope6022.inc#L207-L234`. It matches HT:`PyHT6022/LibUsbScope.py#L89-L115`.

| ID (dec) | ID (hex) | Samples/s |
|----------|----------|-----------|
| 102 | 0x66 | 20 kS/s |
| 103 | 0x67 | 32 kS/s |
| 104 | 0x68 | 40 kS/s |
| 105 | 0x69 | 50 kS/s |
| 106 | 0x6A | 64 kS/s |
| 110 | 0x6E | 100 kS/s |
| 113 | 0x71 | 128 kS/s |
| 120 | 0x78 | 200 kS/s |
| 140 | 0x8C | 400 kS/s |
| 150 | 0x96 | 500 kS/s |
| 164 | 0xA4 | 640 kS/s |
| 1 | 0x01 | 1 MS/s |
| 2 | 0x02 | 2 MS/s |
| 3 | 0x03 | 3 MS/s |
| 4 | 0x04 | 4 MS/s |
| 5 | 0x05 | 5 MS/s |
| 6 | 0x06 | 6 MS/s |
| 8 | 0x08 | 8 MS/s |
| 10 | 0x0A | 10 MS/s |
| 12 | 0x0C | 12 MS/s |
| 15 | 0x0F | 15 MS/s |
| 16 | 0x10 | 16 MS/s |
| 24 | 0x18 | 24 MS/s |
| 30 | 0x1E | 30 MS/s |
| 48 | 0x30 | 48 MS/s |

Encoding rule:

- ID 1-48: the rate in MS/s.
- ID ≥ 100: (ID − 100) × 10 kS/s.
- Exception: 164 means 640 kS/s, not 64 × 10 kS/s. It is a table entry, not computed.

Sources: HT:`PyHT6022/capture.py#L38-L42` and the table itself.

The ID is the **per-channel** sample rate. Both channels are clocked synchronously (HT:`README.md#L28-L32`; HT:`LibUsbScope.py#L817`, "actual sample rate per channel").

### Single-channel rates and reliability

- The firmware itself does **not** restrict any rate by channel count. Every ID is accepted in both modes.
- HT `README.md#L31-L32`: rates up to 48 MS/s are selectable "theoretically", and useful values go up to 24 MS/s, "i.e. 24 MS/s for 1 channel, 12 MS/s for 2 channels". This follows from USB 2.0 bulk bandwidth: bytes/s = rate × channels.
- HT `docs/README.md#L47-L49`: bulk reaches up to 30 MB/s "although with some skipped data blocks at this fast speed". The fastest iso alt setting is reliable to about 20 MB/s.
- OH `openhantek/src/hantekdso/models/modelDSO6022.cpp#L45-L57`:
  - **48 MS/s is unusable even in 1-channel mode ("massive USB overrun")**.
  - 24, 30 and 48 MS/s are unusable in 2-channel mode.
  - OH caps single-channel at **30 MS/s** and two-channel at **15 MS/s**.

  So in OH practice, **16, 24 and 30 MS/s are CH1-only** and 48 MS/s is effectively disabled. OH's `fixedSampleRates` table (`#L59-L82`) still lists ID 48 but labels it "(, 48M)" in the comment.
- HT `Firmware/README.md#L15` describes the firmware as providing "20 kS/s .. 30 MS/s".

Recommendation for Ripple: treat 48 MS/s as experimental, 16/24/30 MS/s as single-channel only, and ≤ 15 MS/s as safe for two channels. This is policy, derived from the sources above.

---

## 5. Gain values (0xE0 / 0xE1)

Accepted values are **1, 2, 5, 10**. Anything else STALLs (HT:`dso6022be.c#L118-L142`).

The firmware maps them to a 2-bit selector on port C:

- CH1: bits 2-4 (mask 0x1C)
- CH2: bits 5-7 (mask 0xE0)
- Value-to-selector mapping: 1→2, 2→1, 5→0, 10→3

Source: HT:`dso6022be.c#L97-L117`.

| Gain value | Nominal input range | Nominal V/LSB | Source |
|------------|---------------------|---------------|--------|
| 1 | ±5 V | 0.0390625 (≈40 mV) | HT:`LibUsbScope.py#L117-L121` |
| 2 | ±2.5 V | 0.01953125 (≈20 mV) | same |
| 5 | ±1 V | 0.0078125 (≈8 mV) | same |
| 10 | ±0.5 V | 0.00390625 (≈4 mV) | same |

Scaling used by HT: volts = (raw − 128 − offset) × 5.12 × gain_cal / (gain × 128) (HT:`LibUsbScope.py#L748-L769`). With gain_cal = 1, full scale is ±5.12/gain V. The ±5 V labels are nominal.

OH maps the eight V/div settings to hardware gains 20/50/100 mV → 10, 200 mV → 5, 500 mV → 2, and 1/2/5 V → 1 (OH:`modelDSO6022.cpp#L27-L29`). Its counts-per-volt constants are 250, 126.25, 49.5 and 24.75 for gains 10, 5, 2 and 1. These include measured front-end gain errors of ±1-2 % (OH:`modelDSO6022.cpp#L31-L42`).

The HT docstring claims that 0x08 and 0x0B "seem to work" (HT:`LibUsbScope.py#L902-L903`). That is stale, from the stock firmware era. The custom firmware rejects them.

---

## 6. Calibration output frequency encoding (0xE6)

Source: HT:`scope6022.inc#L267-L301`. Host encoder: HT:`LibUsbScope.py#L948-L989`. Summary table: HT:`docs/README.md#L25-L31`.

| Byte | Frequency |
|------|-----------|
| 0 | 100 Hz (sigrok compatibility) |
| 1-100 | byte × 1 kHz (1-100 kHz) |
| 101, 102 | invalid: they decode to 10 and 20 Hz, which are below 32 Hz, so STALL |
| 103 | 32 Hz (special case; the minimum because timer2 is 16-bit) |
| 104-200 | (byte − 100) × 10 Hz (40-1000 Hz) |
| 201-255 | (byte − 200) × 100 Hz (100-5500 Hz) |

Valid range is 32 Hz to 100 kHz. Outside that the request STALLs.

Implementation: timer2 reload = −2,000,000 / f. The output is the PA7 toggle in the timer2 ISR (HT:`dso6022be.c#L71-L74`; HT:`scope6022.inc#L80-L98`). PE2 is also configured as T2OUT for a jitter-free hardware calibration signal (HT:`dso6022be.c#L33-L34`; HT:`scope6022.inc#L525-L529`).

The HT host encoder rounds to the nearest representable step and uses the 1 kHz steps from 6 kHz upward. OH requires FW ≥ 0x0209 for the extended steps (OH:`modelDSO6022.cpp#L94-L97`).

OH's comment for 201-255 says "(value-100)*100Hz" (OH:`controlcode.h#L28`). That is wrong. The firmware uses value − 200.

---

## 7. EEPROM layout, firmware version and serial number

The EEPROM is a 256-byte 24LC02B at I²C address 0x51. It is accessed with request 0xA2, wValue = byte address (HT:`docs/README.md#L63-L70`; HT:`scope6022.inc#L342-L344`). SW also identifies a 24LC02BI with WP tied to GND.

| EEPROM bytes | Content | Format |
|--------------|---------|--------|
| 0-7 | FX2 C0 boot record: `C0`, VID LE (`B4 04`), PID LE (`22 60`), DID, config. Example `c0 b4 04 22 60 00 00 00`. **Do not overwrite.** | HT:`docs/README.md#L65-L70` |
| **8-23** | Offset calibration, rates **< 30 MS/s** (also used by the vendor SDK) | 16 single bytes |
| 24-39 | Offset calibration, rates **≥ 30 MS/s** | 16 single bytes |
| 40-55 | Gain calibration (not used by the vendor SDK) | 16 single bytes |
| 56-71 | Fractional offset, < 30 MS/s | 16 single bytes |
| 72-87 | Fractional offset, ≥ 30 MS/s | 16 single bytes |

Source: HT:`docs/README.md#L72-L176`.

**Byte order within each 16-byte block:** 8 V/div ranges × 2 channels, interleaved as [range0 CH1, range0 CH2, range1 CH1, range1 CH2, …]. The ranges in order are 20 mV, 50 mV, 100 mV, 200 mV, 500 mV, 1 V, 2 V, 5 V/div (HT:`docs/README.md#L74-L94`). OH's struct reads them as `step[gainIndex][channel]` (OH:`openhantek/src/hantekprotocol/definitions.h#L44-L48`; OH:`openhantek/src/hantekdso/hantekdsocontrol.cpp#L857-L871`).

Hardware gain per index: 10, 10, 10, 5, 2, 1, 1, 1. HT reads only one representative byte per gain:

| Gain | Block offset | EEPROM address |
|------|--------------|----------------|
| 10 | 0 | 8 |
| 5 | 6 | 14 |
| 2 | 8 | 16 |
| 1 | 14 | 22 |

Add 1 for CH2. Source: HT:`LibUsbScope.py#L417-L431`.

All values are **unsigned single bytes, so there is no multi-byte endianness**. Interpretation:

- **Offset (coarse):** 0x80 = no correction. The stored value is the ADC code that corresponds to 0 V. HT subtracts (value − 128). OH uses the raw value as the zero level (HT:`LibUsbScope.py#L419-L431`; OH:`hantekdsocontrol.cpp#L801-L806`).
- **Gain:** factor = 1 + (value − 0x80)/500, giving 0.75-1.25. 0x00 and 0xFF mean invalid, factor 1.0. The factory value is 0xFF (HT:`docs/README.md#L122-L136`; HT:`LibUsbScope.py#L446-L474`; OH:`hantekdsocontrol.cpp#L785-L790`).
- **Fractional offset:** add (value − 0x80)/250 LSB, giving ±0.5 LSB. 0x00 and 0xFF are ignored (HT:`docs/README.md#L162-L176`; HT:`LibUsbScope.py#L436-L464`; OH:`hantekdsocontrol.cpp#L801-L803`).

Read sizes used by HT: 32 bytes from offset 8 (`CALIBRATION_EEPROM_SIZE`) and 80 bytes from offset 8 for the extended set (HT:`LibUsbScope.py#L84-L86`, `#L417`, `#L434`). OH reads `sizeof(CalibrationValues)` from offset 8 (OH:`openhantek/src/hantekprotocol/controlStructs.cpp#L47-L50`).

The sign convention for the docs-level wording ("values > 0x80 shift the trace down") is in HT:`docs/README.md#L96`.

### Firmware version

The version is **not stored in the EEPROM**. It comes from the USB device descriptor's **bcdDevice** field (HT:`Firmware/DSO6022BE/descriptor.inc#L100`).

- The source constant is `FIRMWARE_VERSION = 0x1002`, which is byte-swapped for `.dw`. On the wire bcdDevice = **0x0210**, meaning version 2.10.
- Sources: HT:`Firmware/DSO6022BE/descriptor.inc#L39-L40`; HT:`MK_FW_VERSION.sh`; HT:`Firmware/dso602x_fw_version.h` (`DSO602x_FW_VER = 0x0210`); HT:`PyHT6022/Firmware/version.py`.
- The host reads it with `getbcdDevice()` (HT:`LibUsbScope.py#L275-L281`). OH compiles in the same header (OH:`openhantek/res/firmware/dso602x_fw_version.h`).

### Serial number

The serial number is **not read from the EEPROM**. At boot the firmware reads the FX2LP 6-byte unique ID at XDATA 0xE507-0xE50C (Cypress KBA89285) and writes it into string descriptor 3 as 12 ASCII hex characters.

Bytes are processed MSB first (0xE50C down to 0xE507). For compatibility with an older implementation, the **low nibble is written before the high nibble** within each byte.

Host side: read the iSerialNumber string. Sources: HT:`scope6022.inc#L459-L491`, `#L498`; HT:`descriptor.asm#L45-L49`; HT:`LibUsbScope.py#L293-L299`.

---

## 8. Data streaming

| Item | Value | Source |
|------|-------|--------|
| Bulk IN endpoint | **0x86** (EP6 IN), interface 0 alt 0 | HT:`Firmware/DSO6022BE/descriptor.inc#L138-L156` (endpoint at L152); HT:`LibUsbScope.py#L566`; OH:`openhantek/src/usb/usbdevicedefinitions.h#L11` |
| wMaxPacketSize | 512 at high speed, 64 at full speed | HT:`Firmware/DSO6022BE/descriptor.inc#L154-L155` (HS) and `#L309-L340` (FS) |
| Isochronous alternative | EP **0x82**, alt 1-n (HS alt 1: wMaxPacketSize 0x1400, i.e. 3 × 1024 bytes per microframe). Not used by OH (bulk only). | HT:`Firmware/DSO6022BE/descriptor.inc#L158-L176`; HT:`LibUsbScope.py#L620-L641`; HT:`docs/README.md#L47-L49` |
| OUT endpoint | None in the 6022BE descriptor. OH declares `HANTEK_EP_OUT 0x02` but does not use it for this model. | HT:`Firmware/DSO6022BE/descriptor.inc` (1 endpoint per alt); OH:`usbdevicedefinitions.h#L10` |
| Sample format | **Unsigned 8-bit**, binary offset, **0x80 = 0 V** nominally (the per-range EEPROM offset refines this). 0x00 and 0xFF indicate clipping. | OH:`hantekdsocontrol.cpp#L805`, `#L893-L894`; HT:`LibUsbScope.py#L768` |
| 2-channel interleave | Byte stream **CH1, CH2, CH1, CH2, …**: even bytes are CH1, odd bytes are CH2 | HT:`LibUsbScope.py#L568-L569`, `#L608`; OH:`hantekdsocontrol.cpp#L892` |
| 1-channel mode | Every byte is CH1 | HT:`LibUsbScope.py#L570-L571`; HT:`docs/README.md#L22` |
| FIFO packet commit | Auto-IN length equals the endpoint packet size (512 at HS) | HT:`scope6022.inc#L174-L185` |

### Transfer sizes

Read in multiples of **512 bytes**. OH sets `fixedUSBinLength = 512` (OH:`modelDSO6022.cpp#L92`).

| Software / mode | Read size | Source |
|-----------------|-----------|--------|
| HT `capture_6022` | blocks of 256 samples per channel (512 bytes for 2 channels), 10 outstanding async transfers | HT:`PyHT6022/capture.py#L32-L35` |
| HT `read_async` | rounds the request up to whole packets; default 3 outstanding transfers | HT:`LibUsbScope.py#L726-L745` |
| OH, fast rates | one large bulk read ("up to 4 MB"), timeout 500 ms × (length / 512) | OH:`openhantek/src/usb/scopedevice.cpp#L232-L240` |
| OH, roll mode / slow rates | chunks of 512 × 78 = 39,936 bytes | OH:`scopedevice.cpp#L210-L220` |

### Stream-start quirks

- 0xE3 with 1 resets the FIFOs and then triggers the GPIF (HT:`scope6022.inc#L123-L171`). Even so, the beginning of the stream is unreliable:
  - **OH discards at least 2048 leading samples.** Its comment says "we drop 2K + 480 sample values due to unreliable start of stream". It requests ((net + 1024)/1024 + 2) × 1024 samples per channel and skips the surplus at the front (OH:`modelDSO6022.cpp#L21-L25`; OH:`openhantek/src/hantekdso/hantekdsocontrol.h#L151-L155`; OH:`hantekdsocontrol.cpp#L834-L837`, `#L877`).
  - **HT `capture_6022` drops the whole first async block** ("skip the 1st (unstable) block", HT:`PyHT6022/capture.py#L145`, `#L162-L164`).
  - HT `examples/scopevis.py#L51-L52` skips the first 2 × 1024 samples ("unstable xfer").
- **Every vendor control request stops sampling** (section 3). Changing gain, rate, channels, coupling or calibration frequency during a capture halts the stream. Re-send 0xE3 with 1, then discard the leading samples again. OH also discards the first triggered trace in single mode (OH:`hantekdsocontrol.cpp#L1008-L1016`).
- HT's simple synchronous read does start (0xE3 = 1), then one bulk read, then stop (0xE3 = 0) (HT:`LibUsbScope.py#L546-L575`).
- **UNVERIFIED:** the meaning of the GPIF transaction count written at start (GPIFTCB1 = 0x28, GPIFTCB0 = 0; HT:`scope6022.inc#L166-L170`), and whether it limits a single capture's length. HT and OH stream continuously in practice.

---

## 9. Latest firmware release

| Item | Value | Source |
|------|-------|--------|
| Latest HT release | **2.10.9** (GitHub "Latest", 2026-04-18). There is also a later "devdrop" pre-release (2026-10-08). The release asset is only a `.deb`. | `gh release list -R Ho-Ro/Hantek6022API` |
| 6022BE firmware hex | **`PyHT6022/Firmware/HEX/dso6022be-firmware.hex`** (packaged copy loaded by the Python API, HT:`PyHT6022/Firmware/__init__.py#L45`). The build output is the identical **`Firmware/DSO6022BE/dso6022be-firmware.hex`** (HT:`Makefile` target `fw_DSO6022BE` copies it). | The three files are byte-identical, MD5 `a98eac0e2e1a0611a1cfb08ff859634b`: the two HT copies at master and the copy at tag 2.10.9 |
| Copy shipped in OH | `openhantek/res/firmware/dso6022be-firmware.hex` (same MD5) | OH |
| Firmware version | **2.10**, bcdDevice 0x0210. Python package version 2.10.9. | HT:`Firmware/DSO6022BE/descriptor.inc#L40`; HT:`Firmware/dso602x_fw_version.h`; HT:`pyproject.toml#L7` |
| Licence | Repo-level `LICENSE` is **GPL-3.0** (a 2-line file pointing to gpl-3.0.html). | HT:`LICENSE` |

Per-file licence headers in the firmware sources:

- `dso6022be.c` and `scope6022.inc`: **LGPL-2.1-or-later**
- `DSO6022BE/descriptor.inc`: LGPL-2.1 (Ubixum) plus GPL-2.0-or-later (Stefan Brüns)
- fx2lib: LGPL (`Firmware/fx2lib/COPYING`, `COPYING.LESSER`)
- Generated `dso602x_fw_version.h`: SPDX `GPL-3.0-or-later`

Redistributing the `.hex` alongside Ripple therefore carries GPL obligations (provide or point to the corresponding source). The licence-compatibility conclusion is **UNVERIFIED legal interpretation**.

There are other example hex files in HT `examples/` (`dso6022be-firmware.hex`, `firmware.hex`, `mod_fw_01.ihex`). Their provenance and version were not checked (**UNVERIFIED**). Use the `PyHT6022/Firmware/HEX/` copy.

---

## 10. How Ripple uses the protocol

This section is Ripple policy built on the facts above, not a firmware fact.

### Connection sequence

1. Enumerate USB devices. If **04B5:6022** is present, the custom firmware is already running: go to step 4.
2. If **04B4:6022** is present, open it and upload `firmware/dso6022be-firmware.hex` (section 2): write 0x01 to CPUCS 0xE600, then the data records with request 0xA0 (bmRequestType 0x40, wValue = address, wIndex = 0), then 0x00 to CPUCS. Contiguous records are merged into control transfers of at most 512 bytes. An I/O error on the final CPUCS write is tolerated, because the device may already be dropping off the bus.
3. Poll every 100 ms for up to 5 s until 04B5:6022 appears.
4. Check bcdDevice. Only **0x0210** (firmware 2.10) is accepted; any other value is refused with a firmware error naming the version found (bcdDevice is BCD: 0x0210 → "2.10").
5. Open the device, claim interface 0 (alt 0, bulk). Read the serial from the iSerialNumber string.
6. Read 80 bytes of calibration from EEPROM address 8 with request 0xA2 (bmRequestType 0xC0, wValue = 8, wIndex = 0).

### Applying a configuration

Every vendor request stops sampling, so a configuration is always applied whole, in this order, each as a vendor OUT request (bmRequestType 0x40, wValue 0, wIndex 0, 1 data byte):

| Order | Request | Data |
|-------|---------|------|
| 1 | 0xE0 | CH1 gain (1, 2, 5, 10) |
| 2 | 0xE1 | CH2 gain |
| 3 | 0xE2 | rate ID (section 4) |
| 4 | 0xE4 | channel count (1 or 2) |
| 5 | 0xE5 | coupling mask (bit 0 = CH1, bit 4 = CH2, 1 = DC) |
| 6 | 0xE6 | calibration output code (section 6) |

### Streaming

- Start: 0xE3 with data 0x01, then queue bulk IN transfers on 0x86. Stop: cancel the transfers, then 0xE3 with 0x00.
- Discard the first **8192 bytes** (16 packets) after every start. OpenHantek drops 2048 + 480 samples per channel, i.e. 5056 bytes with two channels and 2528 with one; 8192 bytes covers both with margin. The junk is never returned to callers.
- Two-channel data is interleaved CH1, CH2. Bytes handed to callers are always whole sample frames (an even count with two channels).
- Calibration writes go to EEPROM address 8 onward, 80 bytes. Bytes 0-7 (the FX2 boot record) are never written.

### To verify on hardware (**UNVERIFIED** until the owner runs it)

- Firmware upload with 512-byte merged chunks (HT sends one record per transfer, OH up to 1023 bytes; both are reported to work).
- Junk length: whether 8192 bytes is enough at every rate (check the first captured block with the calibration output connected).
- Streaming at every rate with zero lost bytes (`ripple-cli bench`, see `docs/HARDWARE.md`).
- An 80-byte EEPROM write in one control transfer (HT does this; the firmware writes byte by byte over I²C, which takes a while, hence a generous timeout).

---

## Appendix: discrepancies found between sources

1. OH `controlcode.h#L25` documents 0xE3 as "0: start sampling, 1: stop sampling". **This is wrong.** The firmware starts on 1, and OH's own code sends 0x01 for start and 0x00 for stop (OH:`controlStructs.cpp#L41-L44`).
2. OH `controlcode.h#L28` documents calibration bytes 201-255 as (value − 100) × 100 Hz. **This is wrong.** The firmware uses (value − 200) × 100 Hz.
3. OH sends a **2-byte** data stage for 0xE0, 0xE1 and 0xE2: the value plus an "index" byte (OH:`controlStructs.cpp#L12-L33`). The firmware reads only byte 0. A 1-byte data stage (as HT sends) is sufficient.
4. HT docstrings claim gain values 0x08 and 0x0B work. The custom firmware STALLs on them.
5. The SW wiki lists a different, older sample-rate encoding (48, 30, 24, 16, 8, 4, 1 MHz; 50/20/10 meaning ×10 kHz) and a post-load ID of 1d50:608e. Both apply to sigrok's fx2lafw firmware, **not** to this firmware.
6. HT `Firmware/README.md#L15` says "20 kS/s .. 30 MS/s", but the firmware table also contains 48 MS/s.
