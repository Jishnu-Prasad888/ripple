// Mock serial traffic: UART, I²C and SPI (and a PRBS for the eye diagram)
// rendered as digital lines with RC edges. The encoder knows what it sent,
// so the mock "decodes" by reporting the items it encoded, in the real
// annotation format (docs/IPC.md, annotation codes).

import { Ann, type I2cSettings, type SpiSettings, type UartSettings } from "../types";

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
