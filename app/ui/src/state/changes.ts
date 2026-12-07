// Settings that differ from the defaults, as readable rows with a reset.

import type { Settings } from "../ipc/types";

export interface Change {
  /** Dotted path, e.g. "channels.0.voltsPerDiv". */
  path: string;
  label: string;
  value: string;
  def: string;
}

/** Paths that belong to the window or follow other state; never listed. */
const SKIP = new Set(["theme", "display.columns", "measureGate.t0", "measureGate.t1"]);

/** Compared as one value rather than field by field. */
const WHOLE = new Set(["measurements"]);

const SECTION: Record<string, string> = {
  channels: "Channel",
  timebase: "Timebase",
  trigger: "Trigger",
  acquisition: "Acquisition",
  display: "Display",
  math: "Math",
  decoders: "Decoder lane",
  analysis: "Analysis",
  measurements: "Measurements",
  measureStats: "Measurements",
  measureGate: "Measurements",
  measureTable: "Measurement table",
  calOutputHz: "Calibration output",
};

/** "voltsPerDiv" → "volts per div". */
function words(key: string): string {
  return key
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/_/g, " ")
    .toLowerCase();
}

export function changeLabel(path: string): string {
  const parts = path.split(".");
  const head = parts[0] as string;
  const section = SECTION[head] ?? words(head);
  const rest: string[] = [];
  let prefix = section;
  for (let i = 1; i < parts.length; i++) {
    const p = parts[i] as string;
    if (/^\d+$/.test(p) && i === 1) {
      prefix =
        head === "channels"
          ? `CH${Number(p) + 1}`
          : head === "measureTable"
            ? `${section} · ${["CH1", "CH2", "Math"][Number(p)] ?? p}`
            : `${section} ${Number(p) + 1}`;
    } else rest.push(words(p));
  }
  if (head === "measureStats") rest.push("statistics");
  if (head === "measurements") rest.push("list");
  if (head === "calOutputHz") rest.push("frequency");
  const tail = rest.join(" · ");
  const label = tail ? `${prefix} · ${tail}` : prefix;
  return label.charAt(0).toUpperCase() + label.slice(1);
}

export function showValue(v: unknown): string {
  if (v === null || v === undefined) return "auto";
  if (typeof v === "boolean") return v ? "on" : "off";
  if (typeof v === "number") return Number.isInteger(v) ? String(v) : String(Number(v.toPrecision(4)));
  if (Array.isArray(v)) return `${v.length} item${v.length === 1 ? "" : "s"}`;
  if (typeof v === "object") return "…";
  return String(v);
}

function walk(cur: unknown, def: unknown, path: string, out: Change[]): void {
  if (path && SKIP.has(path)) return;
  const isObj = (x: unknown): x is Record<string, unknown> => typeof x === "object" && x !== null;
  if (!WHOLE.has(path) && isObj(cur) && isObj(def)) {
    for (const k of Object.keys(def)) walk(cur[k], def[k], path ? `${path}.${k}` : k, out);
    return;
  }
  if (JSON.stringify(cur) === JSON.stringify(def)) return;
  out.push({ path, label: changeLabel(path), value: showValue(cur), def: showValue(def) });
}

/** Every setting in `s` that differs from `defaults`. */
export function changedSettings(s: Settings, defaults: Settings): Change[] {
  const out: Change[] = [];
  walk(s, defaults, "", out);
  return out;
}

/** Copy the value at `path` from `defaults` into `s`. */
export function resetPath(s: Settings, defaults: Settings, path: string): void {
  const parts = path.split(".");
  let a = s as unknown as Record<string, unknown>;
  let b = defaults as unknown as Record<string, unknown>;
  for (let i = 0; i < parts.length - 1; i++) {
    const k = parts[i] as string;
    a = a[k] as Record<string, unknown>;
    b = b[k] as Record<string, unknown>;
    if (!a || !b) return;
  }
  const last = parts[parts.length - 1] as string;
  a[last] = structuredClone(b[last]);
}
