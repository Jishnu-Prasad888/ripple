import { describe, expect, it } from "vitest";
import { decodeFrame, findSection, FrameDecodeError, FrameWriter } from "./frame";
import { FrameFlag, SectionKind, SPECTRUM_DB } from "./types";

// Builds the exact bytes ripple-core's FrameWriter produces for the frame in
// its `roundtrip` test, one field at a time, without using our encoder.
function handBuilt(): Uint8Array<ArrayBuffer> {
  const bytes: number[] = [];
  const u8 = (v: number) => bytes.push(v & 0xff);
  const u16 = (v: number) => {
    u8(v);
    u8(v >> 8);
  };
  const u32 = (v: number) => {
    u16(v & 0xffff);
    u16(v >>> 16);
  };
  const u64 = (v: number) => {
    u32(v % 0x1_0000_0000);
    u32(Math.floor(v / 0x1_0000_0000));
  };
  const f64 = (v: number) => {
    const b = new Uint8Array(new Float64Array([v]).buffer);
    b.forEach((x) => u8(x));
  };
  const f32 = (v: number) => {
    const b = new Uint8Array(new Float32Array([v]).buffer);
    b.forEach((x) => u8(x));
  };
  // "RPLF"
  u8(0x52);
  u8(0x50);
  u8(0x4c);
  u8(0x46);
  u16(1); // version
  u16(FrameFlag.TRIGGERED); // flags
  u64(42); // seq
  f64(-5e-3); // t_start
  f64(1e-5); // t_step
  u32(3); // columns
  u32(2); // section_count
  f64(1e6); // sample_rate
  u64(10_000); // record_len
  for (let i = 0; i < 8; i++) u8(0); // reserved
  expect(bytes.length).toBe(64);
  // Trace CH1: min then max
  u8(1);
  u8(0);
  u16(0);
  u32(6);
  [0, 1, NaN, 0.5, 1.5, NaN].forEach(f32);
  // Spectrum CH2, dB
  u8(2);
  u8(1);
  u16(SPECTRUM_DB);
  u32(3);
  [0, 10, -20].forEach(f32);
  return new Uint8Array(bytes);
}

describe("decodeFrame", () => {
  it("decodes the byte layout of ripple-core's encoder", () => {
    const f = decodeFrame(handBuilt().buffer);
    expect(f.flags).toBe(FrameFlag.TRIGGERED);
    expect(f.seq).toBe(42);
    expect(f.tStart).toBe(-5e-3);
    expect(f.tStep).toBe(1e-5);
    expect(f.columns).toBe(3);
    expect(f.sampleRate).toBe(1e6);
    expect(f.recordLen).toBe(10_000);
    expect(f.sections).toHaveLength(2);
    const t = f.sections[0]!;
    expect(t).toMatchObject({ kind: SectionKind.Trace, channel: 0, flags: 0, count: 6, offset: 72 / 4 });
    const vals = Array.from(f.data.subarray(t.offset, t.offset + t.count));
    expect(vals.slice(0, 2)).toEqual([0, 1]);
    expect(Number.isNaN(vals[2])).toBe(true);
    expect(vals.slice(3, 5)).toEqual([0.5, 1.5]);
    const s = findSection(f, SectionKind.Spectrum, 1)!;
    expect(s.flags).toBe(SPECTRUM_DB);
    expect(Array.from(f.data.subarray(s.offset, s.offset + s.count))).toEqual([0, 10, -20]);
  });

  it("is zero-copy on aligned buffers", () => {
    const buf = handBuilt().buffer;
    const f = decodeFrame(buf);
    expect(f.data.buffer).toBe(buf);
  });

  it("decodes from an unaligned Uint8Array view by copying", () => {
    const src = handBuilt();
    const padded = new Uint8Array(src.length + 1);
    padded.set(src, 1);
    const f = decodeFrame(padded.subarray(1));
    const t = f.sections[0]!;
    expect(f.data[t.offset + 4]).toBe(1.5);
  });

  it("rejects malformed input", () => {
    const good = handBuilt();
    const reason = (b: Uint8Array) => {
      try {
        decodeFrame(b);
        return "ok";
      } catch (e) {
        return (e as FrameDecodeError).reason;
      }
    };
    expect(reason(good.slice(0, 40))).toBe("short");
    expect(reason(good.slice(0, good.length - 1))).toBe("truncated");
    const badMagic = good.slice();
    badMagic[0] = 0;
    expect(reason(badMagic)).toBe("magic");
    const badVersion = good.slice();
    badVersion[4] = 2;
    expect(reason(badVersion)).toBe("version");
  });

  it("round-trips through the TS FrameWriter byte-for-byte", () => {
    const w = new FrameWriter(16);
    w.begin({ flags: FrameFlag.TRIGGERED, seq: 42, tStart: -5e-3, tStep: 1e-5, columns: 3, sampleRate: 1e6, recordLen: 10_000 });
    w.section(SectionKind.Trace, 0, 0, [[0, 1, NaN], [0.5, 1.5, NaN]]);
    w.section(SectionKind.Spectrum, 1, SPECTRUM_DB, [[0, 10, -20]]);
    const ours = new Uint8Array(w.finish());
    expect(Array.from(ours)).toEqual(Array.from(handBuilt()));
  });

  it("handles large seq values", () => {
    const w = new FrameWriter();
    w.begin({ flags: 0, seq: 2 ** 40 + 7, tStart: 0, tStep: 1, columns: 0, sampleRate: 1, recordLen: 2 ** 33 });
    const f = decodeFrame(w.finish());
    expect(f.seq).toBe(2 ** 40 + 7);
    expect(f.recordLen).toBe(2 ** 33);
    expect(f.sections).toHaveLength(0);
  });
});
