// Mock serial traffic: UART, I²C, SPI, 1-Wire, WS2812, NEC IR, PWM and CAN
// (and a PRBS for the eye diagram)
// rendered as digital lines with RC edges. The encoder knows what it sent,
// so the mock "decodes" by reporting the items it encoded, in the real
// annotation format (docs/IPC.md, annotation codes).

import { Ann, type CanSettings, type I2cSettings, type LineDecoderSettings, type NecSettings, type PwmSettings, type SpiSettings, type UartSettings } from "../types";

export interface Item {
  t0: number;
  t1: number;
  code: number;
  value: number;
}

/** A digital line over one repetition: levels (0/1) from each transition time on. */
export class Line {
  readonly times: number[] = [0];
  readonly levels: number[];

  constructor(readonly idle: number) {
    this.levels = [idle];
  }

  set(t: number, level: number): void {
    const last = this.levels[this.levels.length - 1];
    if (level === last) return;
    if (t <= (this.times[this.times.length - 1] as number)) {
      // Same instant: replace the last level.
      this.levels[this.levels.length - 1] = level;
      return;
    }
    this.times.push(t);
    this.levels.push(level);
  }

  /** Index of the segment containing local time `t`. */
  find(t: number): number {
    const ts = this.times;
    let lo = 0;
    let hi = ts.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if ((ts[mid] as number) <= t) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  }
}

export interface Variant {
  /** Line per scope channel (null = channel not driven). */
  lines: [Line | null, Line | null];
  items: Item[];
}

/** A repeating transmission on one or two channels. */
export class Traffic {
  constructor(
    readonly period: number,
    readonly variants: Variant[],
    /** Variant of repetition k. */
    readonly pick: (k: number) => number,
    readonly tau: number,
    readonly vHigh: number,
    /** First transition in a repetition (where an edge trigger lands). */
    readonly firstEdge: number,
  ) {}

  drives(ch: 0 | 1): boolean {
    return this.variants[0]?.lines[ch] != null;
  }

  value(ch: 0 | 1, t: number): number {
    const k = Math.floor(t / this.period);
    const local = t - k * this.period;
    const v = this.variants[this.pick(k)] ?? this.variants[0];
    const line = v?.lines[ch];
    if (!line) return 0;
    const i = line.find(local);
    const target = (line.levels[i] as number) * this.vHigh;
    if (i === 0) return target;
    const prev = (line.levels[i - 1] as number) * this.vHigh;
    return target + (prev - target) * Math.exp(-(local - (line.times[i] as number)) / this.tau);
  }

  /** Absolute time of the next repetition's first edge at or after t0. */
  nextEdge(t0: number): number {
    const k = Math.ceil((t0 - this.firstEdge) / this.period);
    return k * this.period + this.firstEdge;
  }

  /** Start time of the next item matching `match` at or after t0 (searches a few repetitions). */
  nextItem(t0: number, match: (it: Item) => boolean): number | null {
    const k0 = Math.floor(t0 / this.period);
    for (let k = k0; k < k0 + 16; k++) {
      const v = this.variants[this.pick(k)];
      if (!v) continue;
      for (const it of v.items) {
        const t = k * this.period + it.t0;
        if (t >= t0 && match(it)) return t;
      }
    }
    return null;
  }

  /** Items overlapping the absolute window [a, b], with times relative to `ref`. */
  itemsIn(a: number, b: number, ref: number, out: number[], max: number): number {
    let n = 0;
    const k0 = Math.floor(a / this.period) - 1;
    const k1 = Math.floor(b / this.period);
    for (let k = k0; k <= k1 && n < max; k++) {
      const v = this.variants[this.pick(k)];
      if (!v) continue;
      for (const it of v.items) {
        const t0 = k * this.period + it.t0;
        const t1 = k * this.period + it.t1;
        if (t1 < a || t0 > b) continue;
        out.push(t0 - ref, t1 - ref, it.code, it.value);
        if (++n >= max) break;
      }
    }
    return n;
  }
}

const UART_TEXT = [...new TextEncoder().encode("Hello, Ripple!\r\n")];

function uartPass(cfg: UartSettings, T: number, error: "none" | "framing" | "parity"): { line: Line; items: Item[]; end: number } {
  const lvl = (b: number) => (cfg.idleLow ? 1 - b : b);
  const line = new Line(lvl(1));
  const items: Item[] = [];
  const mask = (1 << cfg.dataBits) - 1;
  let t = 3 * T;
  UART_TEXT.forEach((byte, i) => {
    const v = byte & mask;
    const bad = error !== "none" && i === 7;
    const start = t;
    line.set(t, lvl(0));
    t += T;
    let ones = 0;
    for (let j = 0; j < cfg.dataBits; j++) {
      const bit = (v >> j) & 1;
      ones += bit;
      line.set(t, lvl(bit));
      t += T;
    }
    let code: number = Ann.UART_DATA;
    if (cfg.parity !== "none") {
      let p = cfg.parity === "even" ? ones % 2 : 1 - (ones % 2);
      if (bad && error === "parity") {
        p = 1 - p;
        code = Ann.UART_PARITY;
      }
      line.set(t, lvl(p));
      t += T;
    }
    const framing = bad && (error === "framing" || cfg.parity === "none");
    if (framing) code = Ann.UART_FRAMING;
    line.set(t, lvl(framing ? 0 : 1));
    t += T * cfg.stopBits;
    line.set(t, lvl(1));
    items.push({ t0: start, t1: t, code, value: v });
    t += T * 0.6;
  });
  return { line, items, end: t };
}

export function uartTraffic(cfg: UartSettings, vHigh = 3.3): Traffic {
  const T = 1 / Math.max(50, cfg.baud);
  const a = uartPass(cfg, T, "none");
  const b = uartPass(cfg, T, cfg.parity === "none" ? "framing" : "parity");
  const period = Math.max(a.end, b.end) + 24 * T;
  const lines = (l: Line): [Line | null, Line | null] => (cfg.channel === 0 ? [l, null] : [null, l]);
  return new Traffic(period, [{ lines: lines(a.line), items: a.items }, { lines: lines(b.line), items: b.items }], (k) => (k % 4 === 3 ? 1 : 0), T / 25, vHigh, 3 * T);
}

function i2cPass(T: number, nack: boolean): { scl: Line; sda: Line; items: Item[]; end: number } {
  const scl = new Line(1);
  const sda = new Line(1);
  const items: Item[] = [];
  let t = 2 * T;
  const start = (code: number) => {
    if (code === Ann.I2C_RESTART) {
      sda.set(t + T / 4, 1);
      scl.set(t + T / 2, 1);
      sda.set(t + (3 * T) / 4, 0);
      scl.set(t + T, 0);
      items.push({ t0: t + T / 2, t1: t + T, code, value: 0 });
      t += T;
    } else {
      sda.set(t, 0);
      scl.set(t + T / 2, 0);
      items.push({ t0: t, t1: t + T / 2, code, value: 0 });
      t += T / 2;
    }
  };
  const byte = (v: number, code: number, ack: boolean) => {
    const b0 = t;
    for (let i = 7; i >= 0; i--) {
      sda.set(t + T / 4, (v >> i) & 1);
      scl.set(t + T / 2, 1);
      scl.set(t + T, 0);
      t += T;
    }
    items.push({ t0: b0, t1: t, code, value: v });
    sda.set(t + T / 4, ack ? 0 : 1);
    scl.set(t + T / 2, 1);
    scl.set(t + T, 0);
    items.push({ t0: t, t1: t + T, code: ack ? Ann.I2C_ACK : Ann.I2C_NACK, value: 0 });
    t += T;
  };
  const stop = () => {
    sda.set(t + T / 4, 0);
    scl.set(t + T / 2, 1);
    sda.set(t + (3 * T) / 4, 1);
    items.push({ t0: t + T / 2, t1: t + T, code: Ann.I2C_STOP, value: 0 });
    t += T;
  };
  start(Ann.I2C_START);
  if (nack) {
    byte(0x50 << 1, Ann.I2C_ADDRESS, false);
    stop();
    return { scl, sda, items, end: t };
  }
  byte(0x48 << 1, Ann.I2C_ADDRESS, true);
  byte(0x00, Ann.I2C_DATA, true);
  start(Ann.I2C_RESTART);
  byte((0x48 << 1) | 1, Ann.I2C_ADDRESS, true);
  byte(0x1a, Ann.I2C_DATA, true);
  byte(0x80, Ann.I2C_DATA, false);
  stop();
  return { scl, sda, items, end: t };
}

export function i2cTraffic(cfg: I2cSettings, vHigh = 3.3): Traffic | null {
  if (cfg.scl === cfg.sda) return null;
  const T = 10e-6; // 100 kHz
  const a = i2cPass(T, false);
  const b = i2cPass(T, true);
  const lines = (p: { scl: Line; sda: Line }): [Line | null, Line | null] => (cfg.scl === 0 ? [p.scl, p.sda] : [p.sda, p.scl]);
  const period = a.end + 30 * T;
  return new Traffic(period, [{ lines: lines(a), items: a.items }, { lines: lines(b), items: b.items }], (k) => (k % 5 === 4 ? 1 : 0), T / 30, vHigh, 2 * T);
}

const SPI_WORDS = [0x52, 0x69, 0x70, 0x70, 0x6c, 0x65];

function spiPass(cfg: SpiSettings, T: number, partial: boolean): { clk: Line; data: Line; items: Item[]; end: number } {
  const idle = cfg.cpol;
  const active = 1 - cfg.cpol;
  const clk = new Line(idle);
  const data = new Line(0);
  const items: Item[] = [];
  const bits = Math.max(4, Math.min(16, Math.round(cfg.bits)));
  const gap = Math.max(15e-6, cfg.gap * 1.5);
  let t = 4 * T;
  SPI_WORDS.forEach((w0, wi) => {
    const v = w0 & ((1 << bits) - 1);
    const last = partial && wi === SPI_WORDS.length - 1;
    const n = last ? Math.min(5, bits - 1) : bits;
    const ws = t;
    let read = 0;
    for (let i = 0; i < n; i++) {
      const bit = cfg.msbFirst ? (v >> (bits - 1 - i)) & 1 : (v >> i) & 1;
      read = cfg.msbFirst ? (read << 1) | bit : read | (bit << i);
      data.set(ws + i * T, bit);
      if (cfg.cpha === 0) {
        clk.set(ws + i * T + T / 2, active);
        clk.set(ws + (i + 1) * T, idle);
      } else {
        clk.set(ws + i * T, active);
        clk.set(ws + i * T + T / 2, idle);
      }
    }
    t = ws + n * T;
    items.push({ t0: ws, t1: t, code: last ? Ann.SPI_INCOMPLETE : Ann.SPI_DATA, value: last ? read : v });
    data.set(t + T / 2, 0);
    t += gap;
  });
  return { clk, data, items, end: t };
}

export function spiTraffic(cfg: SpiSettings, vHigh = 3.3): Traffic | null {
  if (cfg.clk === cfg.data) return null;
  const T = 1e-6; // 1 MHz clock
  const a = spiPass(cfg, T, false);
  const b = spiPass(cfg, T, true);
  const lines = (p: { clk: Line; data: Line }): [Line | null, Line | null] => (cfg.clk === 0 ? [p.clk, p.data] : [p.data, p.clk]);
  return new Traffic(a.end + 20e-6, [{ lines: lines(a), items: a.items }, { lines: lines(b), items: b.items }], (k) => (k % 4 === 3 ? 1 : 0), T / 25, vHigh, 4 * T);
}

/** A PRBS7 NRZ stream at `bitRate`, 0..vHigh, for the eye diagram. */
export function prbsTraffic(ch: 0 | 1, bitRate: number, vHigh = 2): Traffic {
  const T = 1 / bitRate;
  const line = new Line(0);
  let lfsr = 0x5a;
  for (let i = 0; i < 127; i++) {
    const bit = ((lfsr >> 6) ^ (lfsr >> 5)) & 1;
    lfsr = ((lfsr << 1) | bit) & 0x7f;
    line.set(i * T, bit);
  }
  const lines: [Line | null, Line | null] = ch === 0 ? [line, null] : [null, line];
  return new Traffic(127 * T, [{ lines, items: [] }], () => 0, T / 4, vHigh, line.times[1] ?? 0);
}

// ---- single-line protocols (v3) ----

function onLine(ch: 0 | 1, l: Line): [Line | null, Line | null] {
  return ch === 0 ? [l, null] : [null, l];
}

function single(ch: 0 | 1, passes: { line: Line; items: Item[] }[], period: number, pick: (k: number) => number, tau: number, vHigh: number): Traffic {
  return new Traffic(period, passes.map((p) => ({ lines: onLine(ch, p.line), items: p.items })), pick, tau, vHigh, passes[0]?.line.times[1] ?? 0);
}

/** 1-Wire at standard speed: reset, presence, then a DS18B20 temperature read. */
function onewirePass(read: number[]): { line: Line; items: Item[]; end: number } {
  const us = 1e-6;
  const line = new Line(1);
  const items: Item[] = [];
  let t = 20 * us;
  const reset = () => {
    line.set(t, 0);
    items.push({ t0: t, t1: t + 480 * us, code: Ann.OW_RESET, value: 0 });
    t += 480 * us;
    line.set(t, 1);
    t += 30 * us;
    line.set(t, 0);
    items.push({ t0: t, t1: t + 120 * us, code: Ann.OW_PRESENCE, value: 0 });
    t += 120 * us;
    line.set(t, 1);
    t += 330 * us;
  };
  const byte = (v: number) => {
    const t0 = t;
    for (let i = 0; i < 8; i++) {
      const one = (v >> i) & 1;
      line.set(t, 0);
      line.set(t + (one ? 6 : 62) * us, 1);
      t += 70 * us;
    }
    items.push({ t0, t1: t - 10 * us, code: Ann.OW_DATA, value: v });
  };
  reset();
  byte(0xcc); // skip ROM
  byte(0x44); // convert T
  t += 200 * us;
  reset();
  byte(0xcc);
  byte(0xbe); // read scratchpad
  for (const v of read) byte(v);
  return { line, items, end: t };
}

export function onewireTraffic(cfg: LineDecoderSettings, vHigh = 3.3): Traffic {
  const a = onewirePass([0x91, 0x01]); // 25.06 °C
  const b = onewirePass([0x94, 0x01]); // 25.25 °C
  const period = Math.max(a.end, b.end) + 500e-6;
  return single(cfg.channel, [a, b], period, (k) => (k % 3 === 2 ? 1 : 0), 0.3e-6, vHigh);
}

/** Eight WS2812 LEDs, a rotating rainbow, then the latch gap. */
function wsPass(shift: number): { line: Line; items: Item[]; end: number } {
  const us = 1e-6;
  const line = new Line(0);
  const items: Item[] = [];
  const rainbow = [0xff0000, 0xff8000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0x8000ff, 0xff00ff];
  let t = 5 * us;
  for (let i = 0; i < rainbow.length; i++) {
    const rgb = rainbow[(i + shift) % rainbow.length] as number;
    const grb = (((rgb >> 8) & 0xff) << 16) | (((rgb >> 16) & 0xff) << 8) | (rgb & 0xff);
    const t0 = t;
    for (let b = 23; b >= 0; b--) {
      line.set(t, 1);
      line.set(t + (((grb >> b) & 1) ? 0.8 : 0.4) * us, 0);
      t += 1.25 * us;
    }
    items.push({ t0, t1: t, code: Ann.WS_LED, value: rgb });
  }
  items.push({ t0: t, t1: t + 80 * us, code: Ann.WS_RESET, value: 0 });
  return { line, items, end: t + 80 * us };
}

export function ws2812Traffic(cfg: LineDecoderSettings, vHigh = 3.3): Traffic {
  const passes = Array.from({ length: 8 }, (_, k) => wsPass(k));
  const period = Math.max(...passes.map((p) => p.end)) + 5e-6;
  return single(cfg.channel, passes, period, (k) => ((k % 8) + 8) % 8, 0.02e-6, vHigh);
}

/** An NEC remote: a frame, or a repeat code, or (rarely) a frame whose check fails. */
function necPass(cfg: NecSettings, kind: "frame" | "repeat" | "bad"): { line: Line; items: Item[]; end: number } {
  const us = 1e-6;
  const mark = cfg.activeLow ? 0 : 1;
  const line = new Line(1 - mark);
  const items: Item[] = [];
  let t = 1000 * us;
  const t0 = t;
  line.set(t, mark);
  t += 9000 * us;
  line.set(t, 1 - mark);
  if (kind === "repeat") {
    t += 2250 * us;
    line.set(t, mark);
    t += 562.5 * us;
    line.set(t, 1 - mark);
    items.push({ t0, t1: t, code: Ann.NEC_REPEAT, value: 0 });
    return { line, items, end: t };
  }
  t += 4500 * us;
  const addr = 0x04;
  const cmd = 0x08;
  const ncmd = kind === "bad" ? 0x77 : ~cmd & 0xff;
  const word = addr | ((~addr & 0xff) << 8) | (cmd << 16) | (ncmd << 24);
  const starts: number[] = [];
  for (let i = 0; i < 32; i++) {
    if (i % 8 === 0) starts.push(t);
    line.set(t, mark);
    t += 562.5 * us;
    line.set(t, 1 - mark);
    t += ((word >>> i) & 1 ? 1687.5 : 562.5) * us;
  }
  line.set(t, mark);
  t += 562.5 * us;
  line.set(t, 1 - mark);
  items.push({ t0: starts[0] as number, t1: starts[2] as number, code: Ann.NEC_ADDRESS, value: addr });
  items.push({ t0: starts[2] as number, t1: t, code: kind === "bad" ? Ann.NEC_ERROR : Ann.NEC_COMMAND, value: cmd });
  return { line, items, end: t };
}

export function necTraffic(cfg: NecSettings, vHigh = 5): Traffic {
  const passes = [necPass(cfg, "frame"), necPass(cfg, "repeat"), necPass(cfg, "bad")];
  return single(cfg.channel, passes, 110e-3, (k) => (k % 7 === 6 ? 2 : k % 3 === 0 ? 0 : 1), 2e-6, vHigh);
}

/** PWM: 1 kHz with a slowly stepping duty, or 50 Hz servo pulses of 1–2 ms. */
export function pwmTraffic(cfg: PwmSettings, vHigh = 3.3): Traffic {
  const P = cfg.servo ? 20e-3 : 1e-3;
  const widths = cfg.servo ? [1.0e-3, 1.25e-3, 1.5e-3, 1.75e-3, 2.0e-3, 1.75e-3, 1.5e-3, 1.25e-3] : [0.1, 0.25, 0.4, 0.5, 0.6, 0.75, 0.9, 0.5].map((d) => d * P);
  const on = cfg.activeLow ? 0 : 1;
  const passes = widths.map((w) => {
    const line = new Line(1 - on);
    line.set(0, on);
    line.set(w, 1 - on);
    return { line, items: [{ t0: 0, t1: P, code: Ann.PWM_PERIOD, value: Math.round((10000 * w) / P) }] };
  });
  // Each repetition is one period starting with its pulse.
  return new Traffic(P, passes.map((p) => ({ lines: onLine(cfg.channel, p.line), items: p.items })), (k) => (((Math.floor(k / (cfg.servo ? 5 : 40)) % 8) + 8) % 8), P / 2000, vHigh, 0);
}

export function crc15(bits: number[]): number {
  let crc = 0;
  for (const b of bits) {
    const top = (crc >> 14) & 1;
    crc = (crc << 1) & 0x7fff;
    if (b !== top) crc ^= 0x4599;
  }
  return crc;
}

/** One CAN frame on the wire with bit stuffing, and its items. */
function canPass(cfg: CanSettings, id: number, ext: boolean, data: number[], ack: boolean): { line: Line; items: Item[]; end: number } {
  const T = 1 / Math.max(1000, cfg.bitrate);
  const bits: number[] = [];
  const push = (v: number, n: number) => {
    for (let i = n - 1; i >= 0; i--) bits.push((v >>> i) & 1);
  };
  const fields: { from: number; n: number; code: number; value: number }[] = [];
  const field = (code: number, value: number, n: number) => {
    fields.push({ from: bits.length, n, code, value });
    push(value, n);
  };
  bits.push(0); // SOF
  if (ext) {
    field(Ann.CAN_ID, id >>> 18, 11);
    bits.push(1, 1);
    field(Ann.CAN_EXT_ID, id & 0x3ffff, 18);
    bits.push(0, 0, 0);
  } else {
    field(Ann.CAN_ID, id, 11);
    bits.push(0, 0, 0);
  }
  field(Ann.CAN_DLC, data.length, 4);
  for (const d of data) field(Ann.CAN_DATA, d, 8);
  const crc = crc15(bits);
  field(Ann.CAN_CRC, crc, 15);
  // Stuff and note where each unstuffed bit lands.
  const wire: number[] = [];
  const at: number[] = [];
  let run = 0;
  let last = -1;
  for (const b of bits) {
    if (run === 5) {
      wire.push(1 - last);
      last = 1 - last;
      run = 1;
    }
    run = b === last ? run + 1 : 1;
    last = b;
    at.push(wire.length);
    wire.push(b);
  }
  const ackAt = wire.length + 1;
  wire.push(1, ack ? 0 : 1, 1, 1, 1, 1, 1, 1, 1, 1, 1);
  const lvl = (b: number) => (cfg.invert ? 1 - b : b);
  const line = new Line(lvl(1));
  const t0 = 10 * T;
  wire.forEach((b, i) => line.set(t0 + i * T, lvl(b)));
  const items: Item[] = fields.map((f) => ({ t0: t0 + (at[f.from] as number) * T, t1: t0 + ((at[f.from + f.n - 1] as number) + 1) * T, code: f.code, value: f.value }));
  items.push({ t0: t0 + ackAt * T, t1: t0 + (ackAt + 1) * T, code: ack ? Ann.CAN_ACK : Ann.CAN_NACK, value: 0 });
  return { line, items, end: t0 + wire.length * T };
}

export function canTraffic(cfg: CanSettings, vHigh = 3.3): Traffic {
  const T = 1 / Math.max(1000, cfg.bitrate);
  const passes = [canPass(cfg, 0x123, false, [0xde, 0xad, 0xbe, 0xef], true), canPass(cfg, 0x18ff50e5, true, [0x01, 0x02], true), canPass(cfg, 0x7df, false, [0x02, 0x01, 0x0c], false)];
  const period = Math.max(...passes.map((p) => p.end)) + 20 * T;
  return single(cfg.channel, passes, period, (k) => (k % 6 === 5 ? 2 : k % 2), T / 20, vHigh);
}
