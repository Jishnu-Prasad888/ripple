// Engineering-unit formatting and parsing with SI prefixes.

const PREFIXES: [number, string][] = [
  [1e9, "G"],
  [1e6, "M"],
  [1e3, "k"],
  [1, ""],
  [1e-3, "m"],
  [1e-6, "µ"],
  [1e-9, "n"],
  [1e-12, "p"],
];

export interface FormatOptions {
  /** Significant figures (default 4). */
  sig?: number;
  /** Drop trailing zeros (for scale readouts like "500 mV"). Default false. */
  trim?: boolean;
  /** Prefix a "+" on positive values. */
  sign?: boolean;
}

export const MINUS = "−";

/** Format `v` with an SI prefix: formatSI(0.0125, "V") === "12.50 mV". */
export function formatSI(v: number | null | undefined, unit = "", opts: FormatOptions = {}): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return unit ? `— ${unit}` : "—";
  const sig = opts.sig ?? 4;
  if (unit === "dB" || unit === "bits") {
    // Logarithmic and bit counts never take an SI prefix.
    return withSign(Math.abs(v).toFixed(unit === "dB" ? 1 : 2), v, opts.sign) + " " + unit;
  }
  if (unit === "%" || unit === "°") {
    const s = Math.abs(v).toFixed(1);
    return withSign(trimZeros(s, opts.trim ?? false), v, opts.sign) + (unit === "%" ? " %" : "°");
  }
  const a = Math.abs(v);
  let scale = 1;
  let prefix = "";
  if (a !== 0) {
    for (const [s, p] of PREFIXES) {
      if (a >= s * 0.99995) {
        scale = s;
        prefix = p;
        break;
      }
      scale = s;
      prefix = p;
    }
  }
  const scaled = v / scale;
  const mag = Math.abs(scaled);
  // Digits before the point decide how many decimals keep `sig` significant figures.
  let intDigits = mag < 1 ? 1 : Math.floor(Math.log10(mag) + 1e-9) + 1;
  let decimals = Math.max(0, sig - intDigits);
  let s = Math.abs(scaled).toFixed(decimals);
  // Rounding may carry into a new digit (999.95 -> 1000.0): move to the next prefix.
  if (parseFloat(s) >= 1000 && prefix !== "G") {
    const idx = PREFIXES.findIndex(([, p]) => p === prefix);
    const up = PREFIXES[idx - 1];
    if (up) {
      const vv = v / up[0];
      intDigits = 1;
      decimals = Math.max(0, sig - intDigits);
      s = Math.abs(vv).toFixed(decimals);
      prefix = up[1];
    }
  }
  s = trimZeros(s, opts.trim ?? false);
  const sp = unit || prefix ? " " : "";
  return withSign(s, v, opts.sign) + sp + prefix + unit;
}

function trimZeros(s: string, trim: boolean): string {
  if (!trim || !s.includes(".")) return s;
  return s.replace(/\.?0+$/, "");
}

function withSign(s: string, v: number, sign?: boolean): string {
  if (v < 0 && parseFloat(s) !== 0) return MINUS + s;
  if (sign && v > 0) return "+" + s;
  return s;
}

/** Scale readout formatting, e.g. "500 mV", "2 µs". */
export function formatScale(v: number, unit: string): string {
  return formatSI(v, unit, { sig: 3, trim: true });
}

const UNIT_SUFFIXES = ["/div", "div", "b/s", "bd", "hz", "db", "v", "s", "%", "°", "w", "x"];
const PREFIX_VALUES: Record<string, number> = {
  G: 1e9,
  M: 1e6,
  k: 1e3,
  K: 1e3,
  m: 1e-3,
  u: 1e-6,
  µ: 1e-6,
  μ: 1e-6,
  n: 1e-9,
  p: 1e-12,
};

/**
 * Parse a number typed by the user, accepting SI prefixes and an optional
 * unit: "2.5m" -> 0.0025, "10k" -> 10000, "500 mV" -> 0.5, "1e-3", "−2 V".
 * Returns null if the text is not a number.
 */
export function parseSI(text: string): number | null {
  let s = text.trim().replace(/−/g, "-").replace(/,/g, ".").replace(/\s+/g, "");
  if (!s) return null;
  // Strip one trailing unit (case-insensitive), possibly followed by "/div".
  for (let pass = 0; pass < 2; pass++) {
    const lower = s.toLowerCase();
    for (const u of UNIT_SUFFIXES) {
      if (lower.endsWith(u) && s.length > u.length) {
        const rest = s.slice(0, s.length - u.length);
        // Do not eat the "m" prefix out of "m" alone etc.; units here are never prefixes.
        if (/[0-9.a-zA-Zµμ]$/.test(rest)) {
          s = rest;
          break;
        }
      }
    }
  }
  const m = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)([GMkKmuµμnp]?)$/.exec(s);
  if (!m) return null;
  const base = parseFloat(m[1] as string);
  if (!Number.isFinite(base)) return null;
  const p = m[2] ? (PREFIX_VALUES[m[2]] ?? 1) : 1;
  return base * p;
}

/** Format a count of samples: 1.2 M, 64 k, 800. */
export function formatCount(n: number): string {
  if (n >= 1e6) return `${trimZeros((n / 1e6).toFixed(n >= 1e7 ? 0 : 2), true)} M`;
  if (n >= 1e3) return `${trimZeros((n / 1e3).toFixed(n >= 1e4 ? 0 : 1), true)} k`;
  return String(Math.round(n));
}

/** File sizes in binary units: "512 B", "3.4 MiB". */
export function formatBytes(n: number): string {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let v = Math.max(0, n);
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${i === 0 ? Math.round(v) : v.toFixed(v >= 100 ? 0 : v >= 10 ? 1 : 2)} ${units[i]}`;
}

/** Sample rate: "1 MS/s", "48 kS/s". */
export function formatRate(hz: number): string {
  return formatSI(hz, "S/s", { sig: 3, trim: true });
}

/** Record length: "30 kpts", "800 pts". */
export function formatPoints(n: number): string {
  const c = formatCount(n);
  return c.includes(" ") ? `${c}pts` : `${c} pts`;
}
