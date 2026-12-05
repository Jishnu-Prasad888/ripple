// Binary display-frame decoder, matching crates/ripple-core/src/frame.rs.
//
// Layout (little-endian): 64-byte header, then `section_count` sections of
// an 8-byte header (kind u8, channel u8, flags u16, count u32) and `count`
// f32 values. Every section payload starts on a 4-byte boundary, so on a
// little-endian host the decoder exposes the payloads as offsets into one
// Float32Array view of the whole buffer: zero copies, and the renderer can
// upload straight from it with bufferSubData(srcOffset, length).

import {
  FRAME_HEADER_LEN,
  FRAME_MAGIC,
  FRAME_VERSION,
  SECTION_HEADER_LEN,
  type SectionKindValue,
} from "./types";

export interface FrameSection {
  kind: SectionKindValue | number;
  channel: number;
  flags: number;
  /** Index of the first value in `Frame.data`. */
  offset: number;
  /** Number of f32 values. */
  count: number;
}

export interface Frame {
  flags: number;
  seq: number;
  tStart: number;
  tStep: number;
  columns: number;
  sampleRate: number;
  recordLen: number;
  sections: FrameSection[];
  /** All f32 payloads; sections index into it. */
  data: Float32Array;
  /** Encoded size in bytes (for the perf overlay). */
  byteLength: number;
}

export const MAX_SECTIONS = 64;

const LITTLE_ENDIAN = new Uint8Array(new Uint16Array([1]).buffer)[0] === 1;

function readU64(dv: DataView, o: number): number {
  // Exact up to 2^53, which is plenty for seq and record_len.
  return dv.getUint32(o, true) + dv.getUint32(o + 4, true) * 0x1_0000_0000;
}

export type DecodeError = "short" | "magic" | "version" | "truncated" | "sections";

export class FrameDecodeError extends Error {
  constructor(readonly reason: DecodeError) {
    super(`bad frame: ${reason}`);
  }
}

/** Decode a frame. Throws FrameDecodeError if it is malformed. */
export function decodeFrame(input: ArrayBuffer | Uint8Array): Frame {
  let buffer: ArrayBuffer;
  let base = 0;
  let len: number;
  if (input instanceof Uint8Array) {
    buffer = input.buffer as ArrayBuffer;
    base = input.byteOffset;
    len = input.byteLength;
  } else {
    buffer = input;
    len = input.byteLength;
  }
  if (len < FRAME_HEADER_LEN) throw new FrameDecodeError("short");
  const dv = new DataView(buffer, base, len);
  if (dv.getUint32(0, true) !== FRAME_MAGIC) throw new FrameDecodeError("magic");
  if (dv.getUint16(4, true) !== FRAME_VERSION) throw new FrameDecodeError("version");
  const sectionCount = dv.getUint32(36, true);
  if (sectionCount > MAX_SECTIONS) throw new FrameDecodeError("sections");

  // Zero-copy path when aligned and little-endian; otherwise copy values out.
  const aligned = LITTLE_ENDIAN && base % 4 === 0 && len % 4 === 0;
  const data = aligned ? new Float32Array(buffer, base, len / 4) : new Float32Array(len >> 2);

  const sections: FrameSection[] = [];
  let off = FRAME_HEADER_LEN;
  for (let i = 0; i < sectionCount; i++) {
    if (off + SECTION_HEADER_LEN > len) throw new FrameDecodeError("truncated");
    const kind = dv.getUint8(off);
    const channel = dv.getUint8(off + 1);
    const flags = dv.getUint16(off + 2, true);
    const count = dv.getUint32(off + 4, true);
    off += SECTION_HEADER_LEN;
    if (off + count * 4 > len) throw new FrameDecodeError("truncated");
    if (!aligned) {
      for (let k = 0; k < count; k++) data[(off >> 2) + k] = dv.getFloat32(off + k * 4, true);
    }
    sections.push({ kind, channel, flags, offset: off >> 2, count });
    off += count * 4;
  }

  return {
    flags: dv.getUint16(6, true),
    seq: readU64(dv, 8),
    tStart: dv.getFloat64(16, true),
    tStep: dv.getFloat64(24, true),
    columns: dv.getUint32(32, true),
    sampleRate: dv.getFloat64(40, true),
    recordLen: readU64(dv, 48),
    sections,
    data,
    byteLength: len,
  };
}

/** Find a section by kind and channel. */
export function findSection(f: Frame, kind: number, channel: number): FrameSection | undefined {
  for (const s of f.sections) if (s.kind === kind && s.channel === channel) return s;
  return undefined;
}

// ---- v2 section payloads (docs/IPC.md, "Binary frames") ----
// Views are offsets into `Frame.data`; nothing is copied. Each returns null
// when the payload does not match its declared shape.

/** Section 8: `[t_start, t_step, min[columns], max[columns]]`. */
export interface ZoomTraceView {
  tStart: number;
  tStep: number;
  columns: number;
  /** Index of min[0] in Frame.data; max[0] is at offset + columns. */
  offset: number;
}

export function zoomTraceView(f: Frame, s: FrameSection): ZoomTraceView | null {
  if (s.count < 6 || (s.count - 2) % 2 !== 0) return null;
  return { tStart: f.data[s.offset] as number, tStep: f.data[s.offset + 1] as number, columns: (s.count - 2) / 2, offset: s.offset + 2 };
}

/** Section 6: `[v0, dv, n0, n1, …]`. */
export interface HistogramView {
  v0: number;
  dv: number;
  bins: number;
  offset: number;
}

export function histogramView(f: Frame, s: FrameSection): HistogramView | null {
  if (s.count < 3) return null;
  const dv = f.data[s.offset + 1] as number;
  if (!(dv > 0)) return null;
  return { v0: f.data[s.offset] as number, dv, bins: s.count - 2, offset: s.offset + 2 };
}

/** Section 7: `[w, h, t0, dt, v0, dv, c0, c1, …]`, row-major, row 0 = lowest voltage. */
export interface DensityView {
  w: number;
  h: number;
  t0: number;
  dt: number;
  v0: number;
  dv: number;
  offset: number;
}

export function densityView(f: Frame, s: FrameSection): DensityView | null {
  if (s.count < 6) return null;
  const d = f.data;
  const w = d[s.offset] as number;
  const h = d[s.offset + 1] as number;
  if (!(w >= 1 && h >= 1) || !Number.isInteger(w) || !Number.isInteger(h) || s.count !== 6 + w * h) return null;
  return { w, h, t0: d[s.offset + 2] as number, dt: d[s.offset + 3] as number, v0: d[s.offset + 4] as number, dv: d[s.offset + 5] as number, offset: s.offset + 6 };
}

/** One decoder item (section 5 tuple). Times are seconds from the trigger. */
export interface Annotation {
  t0: number;
  t1: number;
  code: number;
  value: number;
}

/** Number of `[t0, t1, code, value]` tuples in an annotations section (0 if malformed). */
export function annotationCount(s: FrameSection): number {
  return s.count % 4 === 0 ? s.count / 4 : 0;
}

/** Copy item `i` of an annotations section into `out` (no allocation). */
export function annotationAt(f: Frame, s: FrameSection, i: number, out: Annotation): Annotation {
  const o = s.offset + i * 4;
  out.t0 = f.data[o] as number;
  out.t1 = f.data[o + 1] as number;
  out.code = Math.round(f.data[o + 2] as number);
  out.value = Math.round(f.data[o + 3] as number);
  return out;
}

/** All items of an annotations section as objects (for tables, not the draw path). */
export function readAnnotations(f: Frame, s: FrameSection): Annotation[] {
  const n = annotationCount(s);
  const out: Annotation[] = new Array(n);
  for (let i = 0; i < n; i++) out[i] = annotationAt(f, s, i, { t0: 0, t1: 0, code: 0, value: 0 });
  return out;
}

export interface FrameHeaderInit {
  flags: number;
  seq: number;
  tStart: number;
  tStep: number;
  columns: number;
  sampleRate: number;
  recordLen: number;
}

/**
 * Encoder mirroring the Rust FrameWriter. Used by the mock backend so mock
 * frames travel through exactly the same decode path as real ones, and by
 * the tests.
 */
export class FrameWriter {
  private buf: ArrayBuffer;
  private dv: DataView;
  private len = 0;
  private sections = 0;

  constructor(initialBytes = 64 * 1024) {
    this.buf = new ArrayBuffer(initialBytes);
    this.dv = new DataView(this.buf);
  }

  private reserve(extra: number): void {
    if (this.len + extra <= this.buf.byteLength) return;
    let size = this.buf.byteLength * 2;
    while (size < this.len + extra) size *= 2;
    const next = new ArrayBuffer(size);
    new Uint8Array(next).set(new Uint8Array(this.buf, 0, this.len));
    this.buf = next;
    this.dv = new DataView(next);
  }

  begin(h: FrameHeaderInit): void {
    this.len = 0;
    this.sections = 0;
    this.reserve(FRAME_HEADER_LEN);
    const dv = this.dv;
    dv.setUint32(0, FRAME_MAGIC, true);
    dv.setUint16(4, FRAME_VERSION, true);
    dv.setUint16(6, h.flags, true);
    dv.setUint32(8, h.seq % 0x1_0000_0000, true);
    dv.setUint32(12, Math.floor(h.seq / 0x1_0000_0000), true);
    dv.setFloat64(16, h.tStart, true);
    dv.setFloat64(24, h.tStep, true);
    dv.setUint32(32, h.columns, true);
    dv.setUint32(36, 0, true);
    dv.setFloat64(40, h.sampleRate, true);
    dv.setUint32(48, h.recordLen % 0x1_0000_0000, true);
    dv.setUint32(52, Math.floor(h.recordLen / 0x1_0000_0000), true);
    dv.setUint32(56, 0, true);
    dv.setUint32(60, 0, true);
    this.len = FRAME_HEADER_LEN;
  }

  /** Append a section whose values are the concatenation of `parts`. */
  section(kind: number, channel: number, flags: number, parts: ArrayLike<number>[]): void {
    let count = 0;
    for (const p of parts) count += p.length;
    this.reserve(SECTION_HEADER_LEN + count * 4);
    const dv = this.dv;
    dv.setUint8(this.len, kind);
    dv.setUint8(this.len + 1, channel);
    dv.setUint16(this.len + 2, flags, true);
    dv.setUint32(this.len + 4, count, true);
    let o = this.len + SECTION_HEADER_LEN;
    for (const p of parts) {
      for (let i = 0; i < p.length; i++, o += 4) dv.setFloat32(o, p[i] as number, true);
    }
    this.len = o;
    this.sections++;
  }

  /** Finish and return a copy of the encoded frame (a fresh ArrayBuffer, as IPC delivers). */
  finish(): ArrayBuffer {
    this.dv.setUint32(36, this.sections, true);
    return this.buf.slice(0, this.len);
  }
}
