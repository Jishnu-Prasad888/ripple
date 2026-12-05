import { describe, expect, it } from "vitest";
import { defaultSettings } from "../ipc/defaults";
import type { Frame } from "../ipc/frame";
import { Ann, SectionKind } from "../ipc/types";
import { byteHits, goToEvent, parseByte, signalHits, stepHit, type SearchHit } from "./search";

function frame(sections: { kind: number; channel: number; flags?: number; values: number[] }[]): Frame {
  const all = sections.flatMap((s) => s.values);
  const data = new Float32Array(all);
  let off = 0;
  return {
    flags: 0,
    seq: 1,
    tStart: 0,
    tStep: 1,
    columns: 0,
    sampleRate: 1,
    recordLen: 0,
    byteLength: 0,
    data,
    sections: sections.map((s) => {
      const r = { kind: s.kind, channel: s.channel, flags: s.flags ?? 0, offset: off, count: s.values.length };
      off += s.values.length;
      return r;
    }),
  } as unknown as Frame;
}

describe("search", () => {
  it("reads engine hits for the search source", () => {
    const s = defaultSettings();
    s.search.enabled = true;
    s.search.source = 1;
    const f = frame([
      { kind: SectionKind.SearchHits, channel: 0, values: [9, 9, 1] },
      { kind: SectionKind.SearchHits, channel: 1, flags: 1, values: [-0.001, 0, 1, 0.002, 1e-6, 0] },
    ]);
    const r = signalHits(f, s);
    expect(r.more).toBe(true);
    expect(r.hits.map((h) => h.rising)).toEqual([true, false]);
    expect(r.hits[1]?.width).toBeCloseTo(1e-6, 12);
    s.search.enabled = false;
    expect(signalHits(f, s).hits).toEqual([]);
  });

  it("matches decoded bytes, I²C addresses and errors", () => {
    const f = frame([
      {
        kind: SectionKind.Annotations,
        channel: 0,
        values: [0, 1, Ann.UART_DATA, 0x41, 2, 3, Ann.UART_DATA, 0x42, 4, 5, Ann.UART_FRAMING, 0, 6, 7, Ann.I2C_ADDRESS, (0x41 << 1) | 1],
      },
    ]);
    expect(byteHits(f, 0, { kind: "value", value: 0x41 }).map((h) => h.t)).toEqual([0, 6]);
    expect(byteHits(f, 0, { kind: "errors" }).map((h) => h.t)).toEqual([4]);
    expect(byteHits(f, 0, { kind: "any" })).toHaveLength(3);
    expect(byteHits(f, 1, { kind: "any" })).toEqual([]);
  });

  it("parses byte values", () => {
    expect(["0x41", "41h", "65", "'A'", "A"].map(parseByte)).toEqual([65, 65, 65, 65, 65]);
    expect(parseByte("256")).toBeNull();
    expect(parseByte("hello")).toBeNull();
    expect(parseByte("")).toBeNull();
  });

  it("steps to the next and previous hit, wrapping", () => {
    const hits = [-2, -1, 0.5, 3].map((t) => ({ t, width: 0, rising: true }) as SearchHit);
    expect(stepHit(hits, 0, 1)).toBe(2);
    expect(stepHit(hits, 0.5, 1)).toBe(3);
    expect(stepHit(hits, 3, 1)).toBe(0);
    expect(stepHit(hits, 0.5, -1)).toBe(1);
    expect(stepHit(hits, -2, -1)).toBe(3);
    expect(stepHit([], 0, 1)).toBe(-1);
  });

  it("goes to an event: on screen it only zooms, off screen it moves the window", () => {
    const s = defaultSettings();
    s.timebase.secPerDiv = 1e-3; // ±5 ms at position 0.5
    goToEvent(s, 2e-3);
    expect(s.timebase.delay).toBe(0);
    expect(s.display.zoom).toMatchObject({ enabled: true, center: 2e-3 });
    goToEvent(s, 20e-3);
    expect(s.timebase.delay).toBeCloseTo(20e-3, 12);
    expect(s.display.zoom.center).toBe(20e-3);
  });
});
