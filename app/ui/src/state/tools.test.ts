import { describe, expect, it } from "vitest";
import { decodeFrame, FrameWriter } from "../ipc/frame";
import { defaultSettings } from "../ipc/defaults";
import { SectionKind, type BodePoint } from "../ipc/types";
import { Extras, KEEP_MS } from "./extras";
import { bodeCsv, centreOn, gainAxis, logSpace, minus3dB, probeCompShape, thumbnailPath } from "./tools";

/** First-order low-pass at fc, sampled log-spaced. */
function lowpass(fc: number, a = 10, b = 100e3, n = 41): BodePoint[] {
  return logSpace(a, b, n).map((f) => ({ freq: f, gainDb: -10 * Math.log10(1 + (f / fc) ** 2), phaseDeg: (-Math.atan(f / fc) * 180) / Math.PI }));
}

describe("Bode helpers", () => {
  it("finds the −3 dB corner of a low-pass", () => {
    const m = minus3dB(lowpass(1590))!;
    expect(m.ref).toBeCloseTo(0, 2);
    expect(m.freq / 1590).toBeGreaterThan(0.97);
    expect(m.freq / 1590).toBeLessThan(1.03);
  });

  it("returns null when the gain never drops 3 dB", () => {
    expect(minus3dB(lowpass(1e9))).toBeNull();
    expect(minus3dB([])).toBeNull();
  });

  it("writes CSV with a header and one row per point", () => {
    const csv = bodeCsv([{ freq: 1000, gainDb: -3.0103, phaseDeg: -45 }]);
    expect(csv).toBe("frequency_hz,gain_db,phase_deg\n1000.00,-3.010,-45.00\n");
  });

  it("spaces frequencies logarithmically and picks a decent gain axis", () => {
    const f = logSpace(10, 1000, 3);
    expect(f[1]).toBeCloseTo(100, 6);
    expect(gainAxis([])).toEqual({ top: 10, bottom: -40 });
    const ax = gainAxis(lowpass(100));
    expect(ax.top).toBe(10);
    expect(Math.abs(ax.bottom % 10)).toBe(0);
    expect(ax.top - ax.bottom).toBeGreaterThanOrEqual(30);
  });
});

/** Square wave, `period` columns, with an exponential corner of `k` × amplitude decaying over `tau` columns. */
function square(n: number, period: number, k: number, tau = 20): Float32Array {
  const v = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    const ph = (i + period / 4) % period;
    const high = ph < period / 2;
    const since = high ? ph : ph - period / 2;
    const base = high ? 1 : 0;
    v[i] = base + (high ? 1 : -1) * k * Math.exp(-since / tau);
  }
  return v;
}

describe("probe compensation", () => {
  it("tells over, under and good compensation apart", () => {
    expect(probeCompShape(square(600, 200, 0.15), 600).verdict).toBe("over");
    expect(probeCompShape(square(600, 200, -0.15), 600).verdict).toBe("under");
    expect(probeCompShape(square(600, 200, 0), 600).verdict).toBe("good");
  });

  it("gives up on a flat line", () => {
    expect(probeCompShape(new Float32Array(100).fill(1), 100).verdict).toBe("unknown");
    const sine = Float32Array.from({ length: 600 }, (_, i) => Math.sin((2 * Math.PI * i) / 200));
    expect(probeCompShape(sine, 600).verdict).toBe("unknown");
  });
});

describe("capture thumbnails", () => {
  it("outlines the min/max envelope inside the box", () => {
    const d = thumbnailPath({ min: [0, 128, 255], max: [10, 140, 255] }, 100, 20);
    expect(d.startsWith("M0.0 ")).toBe(true);
    expect(d.endsWith("Z")).toBe(true);
    const nums = [...d.matchAll(/-?\d+(\.\d+)?/g)].map((m) => Number(m[0]));
    expect(Math.min(...nums)).toBeGreaterThanOrEqual(0);
    expect(Math.max(...nums)).toBeLessThanOrEqual(100);
    expect(thumbnailPath({ min: [1], max: [2] }, 10, 10)).toBe("");
  });

  it("stretches a given code range over the height", () => {
    const d = thumbnailPath({ min: [120, 120], max: [136, 136] }, 10, 20, [120, 136]);
    expect(d).toContain("M0.0 1.0");
    expect(d).toContain("L0.0 19.0");
  });
});

describe("jumping to a decoded item", () => {
  it("moves the delay so the time sits mid-screen", () => {
    const s = defaultSettings();
    s.timebase.secPerDiv = 1e-3;
    s.trigger.position = 0.1;
    centreOn(s, 2e-3);
    // left = delay − 0.1·10 ms; centre = left + 5 ms.
    expect(s.timebase.delay - 0.1 * 10e-3 + 5e-3).toBeCloseTo(2e-3, 12);
  });

  it("moves the zoom centre instead when the zoom window is on", () => {
    const s = defaultSettings();
    s.display.zoom.enabled = true;
    centreOn(s, 3e-4);
    expect(s.display.zoom.center).toBe(3e-4);
    expect(s.timebase.delay).toBe(0);
  });
});

function frame(kind: number, ch: number, data: number[]) {
  const w = new FrameWriter(4096);
  w.begin({ flags: 0, seq: 1, tStart: 0, tStep: 1e-6, columns: 4, sampleRate: 1e6, recordLen: 100 });
  w.section(kind, ch, 0, [data]);
  return decodeFrame(w.finish());
}

function empty() {
  const w = new FrameWriter(256);
  w.begin({ flags: 0, seq: 2, tStart: 0, tStep: 1e-6, columns: 4, sampleRate: 1e6, recordLen: 100 });
  return decodeFrame(w.finish());
}

describe("kept analysis sections", () => {
  it("keeps a histogram until a newer one arrives or it is turned off", () => {
    const s = defaultSettings();
    s.analysis.histogram.enabled = true;
    const x = new Extras();
    x.update(frame(SectionKind.Histogram, 0, [-1, 0.5, 1, 2, 3, 4]), s, 0);
    const first = x.histogram;
    expect(first).not.toBeNull();
    // Frames without one (the engine sends them at ~10 Hz) leave it in place, however long.
    x.update(empty(), s, 60_000);
    expect(x.histogram).toBe(first);
    s.analysis.histogram.enabled = false;
    x.prune(s);
    expect(x.histogram).toBeNull();
  });

  it("drops stale decoder annotations after a while", () => {
    const s = defaultSettings();
    s.decoders[0]!.enabled = true;
    const x = new Extras();
    x.update(frame(SectionKind.Annotations, 0, [0, 1e-6, 0, 65]), s, 0);
    x.update(empty(), s, KEEP_MS / 2);
    expect(x.lanes[0]).not.toBeNull();
    x.update(empty(), s, KEEP_MS + 1);
    expect(x.lanes[0]).toBeNull();
  });
});
