// Human-readable summaries shared by the status bar, canvas readouts,
// screenshots, SVG export and the decoded-data table: trigger types and
// decoder annotations.

import { Ann, ANN_ERRORS, type CurveStatus, type DecoderFormat, type DecoderKind, type DecoderSettings, type Settings, type TriggerSource } from "../ipc/types";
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
 * The trigger in a few words, e.g. "CH1 rising 0.000 V", "CH1 pulse < 2.00 µs",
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
      return `${src} slope ${t.slope.edge} ${t.slope.condition === "lt" ? "<" : ">"} ${formatSI(t.slope.time, "s", { sig: 3 })}`;
    case "decode": {
      const d = t.decode;
      const lane = `Lane ${d.lane + 1}`;
      if (d.match === "any") return `${lane} any item`;
      if (d.match === "error") return `${lane} error`;
      const dec = s.decoders?.[d.lane];
      return `${lane} = ${formatValue(d.value, dec?.format ?? "hex", decoderBits(dec))}`;
    }
    default:
      return `${src} ${t.edge} ${formatSI(t.level, "V", { sig: 3 })}`;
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

const DECODER_NAMES: Record<DecoderKind, string> = {
  uart: "UART",
  i2c: "I²C",
  spi: "SPI",
  onewire: "1-Wire",
  ws2812: "WS2812",
  nec: "NEC IR",
  pwm: "PWM",
  can: "CAN",
  sigrok: "sigrok",
};

export function decoderName(d: DecoderSettings): string {
  if (d.kind === "sigrok") return d.sigrok.decoder ? `sigrok ${d.sigrok.decoder}${d.sigrok.stack ? `→${d.sigrok.stack}` : ""}` : "sigrok";
  return DECODER_NAMES[d.kind] ?? d.kind;
}

/** The one input of a single-line decoder, or null for UART/I²C/SPI. */
function singleLine(d: DecoderSettings): 0 | 1 | null {
  switch (d.kind) {
    case "onewire":
      return d.onewire.channel;
    case "ws2812":
      return d.ws2812.channel;
    case "nec":
      return d.nec.channel;
    case "pwm":
      return d.pwm.channel;
    case "can":
      return d.can.channel;
    default:
      return null;
  }
}

/** One-line description of a lane's configuration, e.g. "UART CH1 115.2 kBd 8N1". */
export function decoderSummary(d: DecoderSettings): string {
  if (d.kind === "uart") {
    const u = d.uart;
    const par = u.parity === "none" ? "N" : u.parity === "even" ? "E" : "O";
    return `UART CH${u.channel + 1} ${formatSI(u.baud, "Bd", { sig: 4, trim: true })} ${u.dataBits}${par}${u.stopBits}${u.idleLow ? " inv" : ""}`;
  }
  if (d.kind === "i2c") return `I²C SCL CH${d.i2c.scl + 1} SDA CH${d.i2c.sda + 1}`;
  if (d.kind === "sigrok") {
    const map = Object.entries(d.sigrok.channels)
      .map(([id, c]) => `${id} CH${c + 1}`)
      .join(" ");
    return `${decoderName(d)}${map ? ` ${map}` : ""}`;
  }
  const one = singleLine(d);
  if (one !== null) {
    const base = `${decoderName(d)} CH${one + 1}`;
    if (d.kind === "can") return `${base} ${formatSI(d.can.bitrate, "b/s", { sig: 4, trim: true })}${d.can.invert ? " inv" : ""}`;
    if (d.kind === "nec") return `${base}${d.nec.activeLow ? "" : " active high"}`;
    if (d.kind === "pwm") return `${base}${d.pwm.activeLow ? " active low" : ""}${d.pwm.servo ? " servo" : ""}`;
    return base;
  }
  const p = d.spi;
  return `SPI CLK CH${p.clk + 1} DATA CH${p.data + 1} mode ${p.cpol * 2 + p.cpha} ${p.bits}-bit ${p.msbFirst ? "MSB" : "LSB"}`;
}

/** Channels a lane reads. */
export function decoderChannels(d: DecoderSettings): (0 | 1)[] {
  if (d.kind === "uart") return [d.uart.channel];
  if (d.kind === "i2c") return [d.i2c.scl, d.i2c.sda];
  const one = singleLine(d);
  if (one !== null) return [one];
  if (d.kind === "sigrok") return [...new Set(Object.values(d.sigrok.channels))].sort();
  return [d.spi.clk, d.spi.data];
}

/** The channel whose colour a lane borrows (the data line). */
export function decoderColorChannel(d: DecoderSettings): 0 | 1 {
  if (d.kind === "uart") return d.uart.channel;
  if (d.kind === "i2c") return d.i2c.sda;
  if (d.kind === "sigrok") return Object.values(d.sigrok.channels)[0] ?? 0;
  return singleLine(d) ?? d.spi.data;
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

const ADDR_CODES: readonly number[] = [Ann.I2C_ADDRESS, Ann.NEC_ADDRESS, Ann.CAN_ID, Ann.CAN_EXT_ID];
const FRAME_CODES: readonly number[] = [Ann.I2C_START, Ann.I2C_RESTART, Ann.I2C_STOP, Ann.OW_RESET, Ann.OW_PRESENCE, Ann.WS_RESET, Ann.NEC_REPEAT, Ann.CAN_DLC, Ann.CAN_CRC];

export function annotationStyle(code: number): AnnotationStyle {
  if (ANN_ERRORS.includes(code)) return "error";
  if (ADDR_CODES.includes(code)) return "addr";
  if (FRAME_CODES.includes(code)) return "frame";
  if (code === Ann.I2C_ACK || code === Ann.CAN_ACK) return "ack";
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
  [Ann.OW_RESET]: "Reset",
  [Ann.OW_PRESENCE]: "Presence",
  [Ann.OW_DATA]: "Data",
  [Ann.WS_LED]: "LED colour",
  [Ann.WS_RESET]: "Reset",
  [Ann.NEC_ADDRESS]: "Address",
  [Ann.NEC_COMMAND]: "Command",
  [Ann.NEC_REPEAT]: "Repeat",
  [Ann.NEC_ERROR]: "Command check error",
  [Ann.PWM_PERIOD]: "Period",
  [Ann.CAN_ID]: "Identifier",
  [Ann.CAN_EXT_ID]: "Extended ID",
  [Ann.CAN_DLC]: "Data length",
  [Ann.CAN_DATA]: "Data",
  [Ann.CAN_CRC]: "CRC",
  [Ann.CAN_CRC_ERROR]: "CRC error",
  [Ann.CAN_ACK]: "ACK",
  [Ann.CAN_NACK]: "No ACK",
  [Ann.CAN_STUFF_ERROR]: "Stuff error",
};

export function annotationName(code: number): string {
  return ANN_NAMES[code] ?? `Code ${code}`;
}

/**
 * Text for an annotation box, longest first. The lane draws the first form
 * that fits its box and hides the text when none does.
 */
export function annotationTexts(code: number, value: number, fmt: DecoderFormat, bits = 8, ctx: AnnotationContext = {}): string[] {
  const hx = (v: number, b: number) => formatValue(v, fmt === "ascii" || fmt === "bin" ? "hex" : fmt, b);
  switch (code) {
    case Ann.OW_RESET:
    case Ann.WS_RESET:
      return ["Reset", "Rst", "R"];
    case Ann.OW_PRESENCE:
      return ["Presence", "Pres", "P"];
    case Ann.WS_LED: {
      const t = `#${value.toString(16).toUpperCase().padStart(6, "0")}`;
      return [t, t.slice(1)];
    }
    case Ann.NEC_ADDRESS: {
      const t = hx(value, value > 0xff ? 16 : 8);
      return [`Addr ${t}`, t, short(t)];
    }
    case Ann.NEC_COMMAND: {
      const t = hx(value, 8);
      return [`Cmd ${t}`, t, short(t)];
    }
    case Ann.NEC_ERROR: {
      const t = hx(value, 8);
      return [`Cmd ${t} bad check`, `${t}!`, "!"];
    }
    case Ann.NEC_REPEAT:
      return ["Repeat", "Rpt", "R"];
    case Ann.PWM_PERIOD: {
      const duty = value / 100;
      const span = ctx.span ?? 0;
      if (ctx.servo && span > 0) {
        const us = Math.round((duty / 100) * span * 1e6);
        return [`${us} µs`, `${us}`];
      }
      const d = `${duty.toFixed(duty < 10 ? 1 : 0)} %`;
      const out = [d, `${Math.round(duty)}%`];
      if (span > 0) out.unshift(`${d} ${formatSI(1 / span, "Hz", { sig: 3, trim: true })}`);
      return out;
    }
    case Ann.CAN_ID: {
      const t = hx(value, 11);
      return [`ID ${t}`, t, short(t)];
    }
    case Ann.CAN_EXT_ID: {
      const t = hx(value, 18);
      return [`ExtID ${t}`, t, short(t)];
    }
    case Ann.CAN_DLC: {
      const rtr = (value & 0x100) !== 0;
      const n = value & 0xf;
      return rtr ? [`RTR DLC ${n}`, `R${n}`] : [`DLC ${n}`, `${n}`];
    }
    case Ann.CAN_CRC:
      return ["CRC ok", "CRC", "C"];
    case Ann.CAN_CRC_ERROR:
      return [`CRC ${hx(value, 15)} bad`, "CRC!", "!"];
    case Ann.CAN_ACK:
      return ["ACK", "A"];
    case Ann.CAN_NACK:
      return ["No ACK", "NACK", "N"];
    case Ann.CAN_STUFF_ERROR:
      return ["Stuff error", "Stuff", "!"];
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

/** What a decoder's annotation text may depend on beyond its value. */
export interface AnnotationContext {
  /** Seconds from start to end. */
  span?: number;
  /** PWM lane shows pulse widths (servo). */
  servo?: boolean;
}

/** Full text for tables and tooltips. */
export function annotationLong(code: number, value: number, fmt: DecoderFormat, bits = 8, ctx: AnnotationContext = {}): string {
  const texts = annotationTexts(code, value, fmt, bits, ctx);
  return texts[0] ?? "";
}

/** The component tester's verdict, e.g. "Resistor 2.20 kΩ" or "Diode 0.68 V at 1.30 mA". */
export function curveText(c: CurveStatus | null | undefined): string {
  if (!c) return "Waiting for a trace…";
  const v = c.value;
  switch (c.part) {
    case "open":
      return "Open: no current flows";
    case "short":
      return "Short: no voltage across it";
    case "resistor":
      return v === null ? "Resistor" : `Resistor ${formatSI(v, "Ω", { sig: 3 })}`;
    case "capacitor":
      return v === null ? "Capacitor" : `Capacitor ${formatSI(v, "F", { sig: 3 })}`;
    case "diode": {
      if (v === null) return "Diode";
      const at = c.at === null ? "" : ` at ${formatSI(c.at, "A", { sig: 3 })}`;
      return `Diode ${formatSI(Math.abs(v), "V", { sig: 3 })}${at}${v < 0 ? ", reversed" : ""}`;
    }
    default:
      return "Not a resistor, capacitor or diode";
  }
}
