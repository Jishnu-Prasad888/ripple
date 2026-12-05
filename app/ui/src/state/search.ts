// Search results: signal events from the engine (frame section 10) and
// decoded bytes from the annotation lanes, plus next/previous navigation.

import { findSection, type Frame } from "../ipc/frame";
import { Ann, ANN_DATA, ANN_ERRORS, SectionKind, type Settings } from "../ipc/types";

export interface SearchHit {
  /** Seconds from the trigger. */
  t: number;
  /** Seconds (pulses), 0 for edges and bytes. */
  width: number;
  rising: boolean;
  /** Decoded value for byte hits. */
  value?: number;
  code?: number;
}

export interface HitList {
  hits: SearchHit[];
  /** More hits exist than were sent. */
  more: boolean;
}

/** Engine hits for the search source (section 10). */
export function signalHits(f: Frame | null, s: Settings): HitList {
  const sec = f && s.search.enabled ? findSection(f, SectionKind.SearchHits, s.search.source) : undefined;
  if (!f || !sec) return { hits: [], more: false };
  const d = f.data;
  const hits: SearchHit[] = [];
  for (let i = sec.offset; i + 2 < sec.offset + sec.count; i += 3) hits.push({ t: d[i] as number, width: d[i + 1] as number, rising: d[i + 2] === 1 });
  return { hits, more: (sec.flags & 1) !== 0 };
}

export type ByteMatch = { kind: "value"; value: number } | { kind: "errors" } | { kind: "any" };

/** Items with a value to match: every data code except the I²C address (matched on 7 bits). */
const DATA_CODES: readonly number[] = ANN_DATA.filter((c) => c !== Ann.I2C_ADDRESS);

/** Decoded items in decoder lane `lane` that match. I²C addresses match on the 7-bit address. */
export function byteHits(f: Frame | null, lane: 0 | 1, m: ByteMatch): SearchHit[] {
  const sec = f && findSection(f, SectionKind.Annotations, lane);
  if (!f || !sec) return [];
  const d = f.data;
  const out: SearchHit[] = [];
  for (let i = sec.offset; i + 3 < sec.offset + sec.count; i += 4) {
    const code = d[i + 2] as number;
    const value = d[i + 3] as number;
    let ok: boolean;
    if (m.kind === "errors") ok = ANN_ERRORS.includes(code);
    else if (code === Ann.I2C_ADDRESS) ok = m.kind === "any" || value >> 1 === m.value;
    else ok = DATA_CODES.includes(code) && (m.kind === "any" || value === m.value);
    if (ok) out.push({ t: d[i] as number, width: 0, rising: true, value, code });
  }
  return out;
}

/** Parse "0x41", "41h", "65", "'A'" or "A" as a byte value; null if not one. */
export function parseByte(text: string): number | null {
  const s = text.trim();
  if (!s) return null;
  const q = /^'(.)'$/u.exec(s);
  if (q) return (q[1] as string).charCodeAt(0) & 0xff;
  let v: number;
  if (/^0x[0-9a-f]{1,2}$/i.test(s)) v = parseInt(s.slice(2), 16);
  else if (/^[0-9a-f]{1,2}h$/i.test(s)) v = parseInt(s.slice(0, -1), 16);
  else if (/^\d{1,3}$/.test(s)) v = parseInt(s, 10);
  else if (s.length === 1) v = s.charCodeAt(0);
  else return null;
  return v >= 0 && v <= 255 ? v : null;
}

/** Index of the next hit after `t` (dir 1) or before it (dir −1); wraps around. */
export function stepHit(hits: readonly SearchHit[], t: number, dir: 1 | -1): number {
  if (hits.length === 0) return -1;
  const eps = 1e-12 + Math.abs(t) * 1e-9;
  if (dir > 0) {
    const i = hits.findIndex((h) => h.t > t + eps);
    return i >= 0 ? i : 0;
  }
  for (let i = hits.length - 1; i >= 0; i--) if ((hits[i] as SearchHit).t < t - eps) return i;
  return hits.length - 1;
}

/** Show the event at `t`: bring it on screen if it is not, then centre the zoom window on it. */
export function goToEvent(s: Settings, t: number): void {
  const span = 10 * s.timebase.secPerDiv;
  const left = s.timebase.delay - s.trigger.position * span;
  if (t < left || t > left + span) s.timebase.delay = t - (0.5 - s.trigger.position) * span;
  s.display.zoom.enabled = true;
  s.display.zoom.center = t;
}
