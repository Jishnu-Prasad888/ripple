// Human-readable summaries shared by the status bar, canvas readouts,
// screenshots, SVG export and the decoded-data table: trigger types and
// decoder annotations.

import { Ann, ANN_ERRORS, type DecoderFormat, type DecoderSettings, type Settings, type TriggerSource } from "../ipc/types";
import { formatSI } from "../util/si";

export function sourceName(src: TriggerSource | number): string {
  return src === 2 ? "Math" : `CH${src + 1}`;
}

/** Two values with one shared unit, e.g. "1.00–2.00 µs" (or "500 ns–2.00 µs" when the prefixes differ). */
export function rangeSI(a: number, b: number, unit: string): string {
  const fa = formatSI(a, unit, { sig: 3 });
  const fb = formatSI(b, unit, { sig: 3 });
  const ua = fa.split(" ")[1];
  const ub = fb.split(" ")[1];
  return ua === ub ? `${fa.split(" ")[0]}–${fb}` : `${fa}–${fb}`;
}

const TRIGGER_TYPE_NAME: Record<Settings["trigger"]["type"], string> = {
  edge: "Edge",
  pulse: "Pulse width",
  runt: "Runt",
  timeout: "Timeout",
  slope: "Slope",
  decode: "Decoded data",
};

export function triggerTypeName(t: Settings["trigger"]["type"]): string {
  return TRIGGER_TYPE_NAME[t];
}

/**
 * The trigger in a few words, e.g. "CH1 ↑ 0.000 V", "CH1 pulse < 2.00 µs",
 * "Lane 1 = 0x41". Mode and reject are separate (`triggerModeText`).
 */
export function triggerSummary(s: Settings): string {
  const t = s.trigger;
  const src = sourceName(t.source);
  const neg = (p: string) => (p === "negative" ? "−" : "");
  switch (t.type ?? "edge") {
    case "pulse": {
      const p = t.pulse;
      const w = `${neg(p.polarity)}pulse`;
      if (p.condition === "lt") return `${src} ${w} < ${formatSI(p.t1, "s", { sig: 3 })}`;
      if (p.condition === "gt") return `${src} ${w} > ${formatSI(p.t1, "s", { sig: 3 })}`;
      if (p.condition === "within") return `${src} ${w} ${rangeSI(p.t1, p.t2, "s")}`;
      return `${src} ${w} ∉ ${rangeSI(p.t1, p.t2, "s")}`;
    }
    case "runt":
      return `${src} ${neg(t.runt.polarity)}runt ${rangeSI(t.runt.low, t.runt.high, "V")}`;
    case "timeout":
      return `${src} ${t.timeout.polarity} > ${formatSI(t.timeout.time, "s", { sig: 3 })}`;
    case "slope":
      return `${src} slope ${t.slope.edge === "rising" ? "↑" : "↓"} ${t.slope.condition === "lt" ? "<" : ">"} ${formatSI(t.slope.time, "s", { sig: 3 })}`;
    case "decode": {
      const d = t.decode;
      const lane = `Lane ${d.lane + 1}`;
      if (d.match === "any") return `${lane} any item`;
      if (d.match === "error") return `${lane} error`;
      const dec = s.decoders?.[d.lane];
      return `${lane} = ${formatValue(d.value, dec?.format ?? "hex", decoderBits(dec))}`;
    }
    default:
      return `${src} ${t.edge === "rising" ? "↑" : "↓"} ${formatSI(t.level, "V", { sig: 3 })}`;
  }
}

export function triggerModeText(s: Settings): string {
  const t = s.trigger;
  const mode = t.mode === "auto" ? "Auto" : t.mode === "normal" ? "Normal" : "Single";
  return t.reject && t.reject !== "none" ? `${mode} · ${t.reject.toUpperCase()} rej` : mode;
}

/** Does the trigger use the level marker? (Runt and slope have their own thresholds; decode has none.) */
export function triggerUsesLevel(s: Settings): boolean {
  const ty = s.trigger.type ?? "edge";
  return ty === "edge" || ty === "pulse" || ty === "timeout";
}

// ---- decoders ----

export function decoderBits(d: DecoderSettings | undefined): number {
  if (!d) return 8;
  if (d.kind === "uart") return d.uart.dataBits;
  if (d.kind === "spi") return d.spi.bits;
  return 8;
}

export function decoderName(d: DecoderSettings): string {
  if (d.kind === "uart") return "UART";
  if (d.kind === "i2c") return "I²C";
  return "SPI";
}

/** One-line description of a lane's configuration, e.g. "UART CH1 115.2 kBd 8N1". */
export function decoderSummary(d: DecoderSettings): string {
  if (d.kind === "uart") {
    const u = d.uart;
    const par = u.parity === "none" ? "N" : u.parity === "even" ? "E" : "O";
    return `UART CH${u.channel + 1} ${formatSI(u.baud, "Bd", { sig: 4, trim: true })} ${u.dataBits}${par}${u.stopBits}${u.idleLow ? " inv" : ""}`;
  }
  if (d.kind === "i2c") return `I²C SCL CH${d.i2c.scl + 1} SDA CH${d.i2c.sda + 1}`;
  const p = d.spi;
  return `SPI CLK CH${p.clk + 1} DATA CH${p.data + 1} mode ${p.cpol * 2 + p.cpha} ${p.bits}-bit ${p.msbFirst ? "MSB" : "LSB"}`;
}

/** Channels a lane reads. */
export function decoderChannels(d: DecoderSettings): (0 | 1)[] {
  if (d.kind === "uart") return [d.uart.channel];
  if (d.kind === "i2c") return [d.i2c.scl, d.i2c.sda];
  return [d.spi.clk, d.spi.data];
}

/** The channel whose colour a lane borrows (the data line). */
export function decoderColorChannel(d: DecoderSettings): 0 | 1 {
  if (d.kind === "uart") return d.uart.channel;
  if (d.kind === "i2c") return d.i2c.sda;
  return d.spi.data;
}

const CONTROL_NAMES: Record<number, string> = { 0: "\\0", 7: "\\a", 8: "\\b", 9: "\\t", 10: "\\n", 11: "\\v", 12: "\\f", 13: "\\r", 27: "ESC", 127: "DEL" };

/** A data value in the lane's format. */
export function formatValue(v: number, fmt: DecoderFormat, bits = 8): string {
  const n = Math.max(0, Math.round(v));
  switch (fmt) {
    case "dec":
      return String(n);
    case "bin": {
      const s = n.toString(2).padStart(bits, "0");
      // Group in nibbles from the right: 1 0100 0001.
      return s.replace(/\B(?=(\d{4})+$)/g, " ");
    }
    case "ascii":
      if (n >= 32 && n < 127) return n === 39 ? "'\\''" : `'${String.fromCharCode(n)}'`;
      return CONTROL_NAMES[n] ?? `0x${hex(n, bits)}`;
    default:
      return `0x${hex(n, bits)}`;
  }
}

function hex(n: number, bits: number): string {
  return n.toString(16).toUpperCase().padStart(Math.max(1, Math.ceil(bits / 4)), "0");
}

export type AnnotationStyle = "data" | "addr" | "error" | "frame" | "ack";

export function annotationStyle(code: number): AnnotationStyle {
  if (ANN_ERRORS.includes(code)) return "error";
  if (code === Ann.I2C_ADDRESS) return "addr";
  if (code === Ann.I2C_START || code === Ann.I2C_RESTART || code === Ann.I2C_STOP) return "frame";
  if (code === Ann.I2C_ACK) return "ack";
  return "data";
}

export function isAnnotationError(code: number): boolean {
  return ANN_ERRORS.includes(code);
}

const ANN_NAMES: Record<number, string> = {
  [Ann.UART_DATA]: "Data",
  [Ann.UART_FRAMING]: "Framing error",
  [Ann.UART_PARITY]: "Parity error",
  [Ann.UART_BREAK]: "Break",
  [Ann.I2C_START]: "Start",
  [Ann.I2C_RESTART]: "Repeated start",
  [Ann.I2C_STOP]: "Stop",
  [Ann.I2C_ADDRESS]: "Address",
  [Ann.I2C_DATA]: "Data",
  [Ann.I2C_ACK]: "ACK",
  [Ann.I2C_NACK]: "NACK",
  [Ann.SPI_DATA]: "Data",
  [Ann.SPI_INCOMPLETE]: "Incomplete word",
};

export function annotationName(code: number): string {
  return ANN_NAMES[code] ?? `Code ${code}`;
}

/**
 * Text for an annotation box, longest first. The lane draws the first form
 * that fits its box and hides the text when none does.
 */
export function annotationTexts(code: number, value: number, fmt: DecoderFormat, bits = 8): string[] {
  switch (code) {
    case Ann.I2C_START:
      return ["Start", "S"];
    case Ann.I2C_RESTART:
      return ["Sr"];
    case Ann.I2C_STOP:
      return ["Stop", "P"];
    case Ann.I2C_ACK:
      return ["ACK", "A"];
    case Ann.I2C_NACK:
      return ["NACK", "N"];
    case Ann.UART_BREAK:
      return ["BREAK", "BRK", "!"];
    case Ann.I2C_ADDRESS: {
      const a = value >> 1;
      const rw = value & 1 ? "R" : "W";
      const f = fmt === "ascii" || fmt === "bin" ? "hex" : fmt;
      const t = formatValue(a, f, 7);
      return [`${t} ${rw}`, `${short(t)}${rw}`];
    }
  }
  const bitsRead = code === Ann.SPI_INCOMPLETE ? Math.max(1, Math.min(bits, 16)) : bits;
  const t = formatValue(value, fmt, bitsRead);
  const out = [t];
  const sh = short(t);
  if (sh !== t) out.push(sh);
  if (code === Ann.UART_FRAMING || code === Ann.UART_PARITY || code === Ann.SPI_INCOMPLETE) {
    // Errors keep a marker even when narrow.
    out.unshift(`${t} ${code === Ann.UART_PARITY ? "parity" : code === Ann.SPI_INCOMPLETE ? "partial" : "frame"}`);
    out.push("!");
  }
  return out;
}

function short(t: string): string {
  if (t.startsWith("0x")) return t.slice(2);
  if (t.startsWith("'") && t.endsWith("'") && t.length === 3) return t.slice(1, 2);
  if (t.includes(" ") && /^[01 ]+$/.test(t)) return t.replace(/ /g, "");
  return t;
}

/** Full text for tables and tooltips. */
export function annotationLong(code: number, value: number, fmt: DecoderFormat, bits = 8): string {
  const texts = annotationTexts(code, value, fmt, bits);
  return texts[0] ?? "";
}
