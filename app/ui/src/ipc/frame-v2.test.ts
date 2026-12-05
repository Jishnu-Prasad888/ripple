import { describe, expect, it } from "vitest";
import { annotationAt, annotationCount, decodeFrame, densityView, findSection, FrameWriter, histogramView, readAnnotations, zoomTraceView } from "./frame";
import { Chan, SectionKind } from "./types";

function frameWith(build: (w: FrameWriter) => void) {
  const w = new FrameWriter(256);
  w.begin({ flags: 0, seq: 1, tStart: 0, tStep: 1e-6, columns: 4, sampleRate: 1e6, recordLen: 100 });
  build(w);
  return decodeFrame(w.finish());
}

describe("v2 frame sections", () => {
  it("decodes annotation tuples", () => {
    const f = frameWith((w) => w.section(SectionKind.Annotations, 1, 0, [[-1e-4, -9e-5, 0, 0x41, 2e-5, 3e-5, 1, 0x7f]]));
    const s = findSection(f, SectionKind.Annotations, 1)!;
    expect(annotationCount(s)).toBe(2);
    const items = readAnnotations(f, s);
    expect(items[0]).toMatchObject({ code: 0, value: 0x41 });
    expect(items[0]!.t0).toBeCloseTo(-1e-4, 9);
    expect(items[1]).toMatchObject({ code: 1, value: 0x7f });
    const one = annotationAt(f, s, 1, { t0: 0, t1: 0, code: 0, value: 0 });
    expect(one.t1).toBeCloseTo(3e-5, 9);
  });

  it("treats a ragged annotation section as empty", () => {
    const f = frameWith((w) => w.section(SectionKind.Annotations, 0, 0, [[1, 2, 3]]));
    expect(annotationCount(findSection(f, SectionKind.Annotations, 0)!)).toBe(0);
  });

  it("decodes histogram, density and zoom trace headers", () => {
    const f = frameWith((w) => {
      w.section(SectionKind.Histogram, 0, 0, [[-4, 0.5, 1, 2, 3]]);
      w.section(SectionKind.Density, 1, 0, [[2, 3, -1e-6, 1e-6, -1, 0.25], [1, 2, 3, 4, 5, 6]]);
      w.section(SectionKind.ZoomTrace, 0, 0, [[-1e-5, 5e-9], [0, 1, 2, 3], [4, 5, 6, 7]]);
    });
    const h = histogramView(f, findSection(f, SectionKind.Histogram, 0)!)!;
    expect(h).toMatchObject({ v0: -4, dv: 0.5, bins: 3 });
    expect(f.data[h.offset + 2]).toBe(3);
    const d = densityView(f, findSection(f, SectionKind.Density, 1)!)!;
    expect(d).toMatchObject({ w: 2, h: 3, v0: -1, dv: 0.25 });
    expect(Array.from(f.data.subarray(d.offset, d.offset + 6))).toEqual([1, 2, 3, 4, 5, 6]);
    const z = zoomTraceView(f, findSection(f, SectionKind.ZoomTrace, 0)!)!;
    expect(z.columns).toBe(4);
    expect(z.tStep).toBeCloseTo(5e-9, 15);
    expect(f.data[z.offset + z.columns]).toBe(4);
  });

  it("rejects payloads whose size does not match their header", () => {
    const f = frameWith((w) => {
      w.section(SectionKind.Density, 0, 0, [[4, 4, 0, 1, 0, 1], [1, 2]]);
      w.section(SectionKind.ZoomTrace, 0, 0, [[0, 1, 2, 3, 4]]);
      w.section(SectionKind.Histogram, 0, 0, [[0, 0, 5]]);
    });
    expect(densityView(f, findSection(f, SectionKind.Density, 0)!)).toBeNull();
    expect(zoomTraceView(f, findSection(f, SectionKind.ZoomTrace, 0)!)).toBeNull();
    expect(histogramView(f, findSection(f, SectionKind.Histogram, 0)!)).toBeNull();
  });

  it("carries the mask envelope as a Trace on channel 10", () => {
    const f = frameWith((w) => w.section(SectionKind.Trace, Chan.MASK, 0, [[-1, -1, -1, -1], [1, 1, 1, 1]]));
    expect(findSection(f, SectionKind.Trace, 10)?.count).toBe(8);
  });
});
