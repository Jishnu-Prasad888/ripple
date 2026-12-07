import { afterEach, describe, expect, it, vi } from "vitest";
import { defaultSettings, pickGain, zoomWording } from "../defaults";
import { decodeFrame, findSection, type Frame } from "../frame";
import { FrameFlag, SectionKind, TABLE_KINDS, type Status } from "../types";
import { MockBackend, normaliseSettings } from "./backend";
import { Fft, measure } from "./dsp";

function sine(n: number, dt: number, f: number, a: number, dc = 0): Float32Array {
  const x = new Float32Array(n);
  for (let i = 0; i < n; i++) x[i] = dc + a * Math.sin(2 * Math.PI * f * i * dt);
  return x;
}

describe("mock dsp", () => {
  it("measures a 1 kHz 1 Vpp sine", () => {
    const dt = 1e-6;
    const x = sine(10000, dt, 1000, 0.5);
    expect(measure("freq", x, x.length, dt)).toBeCloseTo(1000, 0);
    expect(measure("vpp", x, x.length, dt)).toBeCloseTo(1.0, 2);
    expect(measure("vrms", x, x.length, dt)).toBeCloseTo(0.5 / Math.SQRT2, 2);
    expect(measure("duty", x, x.length, dt)).toBeCloseTo(50, 0);
  });

  it("measures phase between channels", () => {
    const dt = 1e-6;
    const a = sine(10000, dt, 1000, 1);
    const b = new Float32Array(10000);
    for (let i = 0; i < b.length; i++) b[i] = Math.sin(2 * Math.PI * 1000 * i * dt - Math.PI / 2);
    expect(measure("phase", a, a.length, dt, b)).toBeCloseTo(90, 0);
    expect(measure("delay", a, a.length, dt, b)).toBeCloseTo(250e-6, 6);
  });

  it("FFT puts a sine's RMS amplitude in its bin", () => {
    const n = 4096;
    const fft = new Fft(n);
    const dt = 1 / 4096;
    const x = sine(n, dt, 256, 1);
    const out = new Float32Array(n / 2);
    fft.run(x, "flattop", out);
    expect(out[256]).toBeCloseTo(1 / Math.SQRT2, 2);
    expect(out[100]!).toBeLessThan(1e-3);
  });
});

describe("mock settings", () => {
  it("normalises like the engine", () => {
    const s = defaultSettings();
    s.channels[0].voltsPerDiv = 100;
    s.trigger.position = 2;
    s.calOutputHz = 5;
    s.acquisition.sampleRate = 31e6;
    const n = normaliseSettings(s);
    expect(n.channels[0].voltsPerDiv).toBe(10);
    expect(n.trigger.position).toBe(1);
    expect(n.calOutputHz).toBe(32);
    expect(n.acquisition.sampleRate).toBe(15e6); // two channels on
  });

  it("picks the most sensitive covering gain and flags digital zoom", () => {
    expect(pickGain(1, 1)).toMatchObject({ gain: 1, digitalZoom: false });
    expect(pickGain(0.1, 1)).toMatchObject({ gain: 10, digitalZoom: false });
    expect(pickGain(0.05, 1)).toMatchObject({ gain: 10, digitalZoom: true });
    expect(pickGain(1, 10)).toMatchObject({ gain: 10, digitalZoom: false });
    expect(pickGain(0.5, 1)).toMatchObject({ gain: 2, digitalZoom: false });
    expect(pickGain(0.2, 1).factor).toBeCloseTo(0.998, 2);
    const d = defaultSettings();
    expect(d.channels.map((c) => pickGain(c.voltsPerDiv, c.probe).digitalZoom)).toEqual([false, false]);
  });

  it("words digital zoom with its factor and the hardware range", () => {
    expect(zoomWording(0, 1, 0.4, 1).long).toBe("CH1 digital zoom ×2.5: hardware range ±5.12 V");
    expect(zoomWording(1, 10, 0.05, 10).long).toBe("CH2 digital zoom ×20: hardware range ±5.12 V");
    expect(zoomWording(0, 10, 0.05, 1).short).toBe("CH1 digital zoom ×2");
  });
});

describe("MockBackend", () => {
  afterEach(() => vi.useRealTimers());

  async function collect(b: MockBackend, ms: number) {
    const frames: Frame[] = [];
    let status: Status | null = null;
    await b.subscribe(
      (buf) => frames.push(decodeFrame(buf)),
      (s) => (status = s),
    );
    await new Promise((r) => setTimeout(r, ms));
    return { frames, status: status as Status | null };
  }

  it("streams decodable, triggered frames honouring the settings", async () => {
    const b = new MockBackend();
    const s = defaultSettings();
    s.display.columns = 500;
    s.display.fft.enabled = true;
    s.display.xy = true;
    await b.applySettings(s);
    const { frames, status } = await collect(b, 120);
    expect(frames.length).toBeGreaterThan(0);
    const f = frames[frames.length - 1]!;
    expect(f.columns).toBe(500);
    expect(f.flags & FrameFlag.TRIGGERED).toBeTruthy();
    expect(f.tStep).toBeCloseTo((10 * 200e-6) / 500, 12);
    const t1 = findSection(f, SectionKind.Trace, 0)!;
    expect(t1.count).toBe(1000);
    // At the trigger column (position 0.5 -> column 250) CH1 crosses 0 V rising.
    const mid = (f.data[t1.offset + 250]! + f.data[t1.offset + 500 + 250]!) / 2;
    expect(Math.abs(mid)).toBeLessThan(0.05);
    expect(findSection(f, SectionKind.Spectrum, 0)).toBeDefined();
    expect(findSection(f, SectionKind.Xy, 0)).toBeDefined();
    expect(status).not.toBeNull();
    const freq = status!.measurements.find((m) => m.kind === "freq" && m.channel === 0);
    expect(freq?.value).toBeCloseTo(1000, -1);
  });

  it("fills the measurement table for each source switched on, then the pair", async () => {
    const b = new MockBackend();
    const s = defaultSettings();
    s.measureTable = [true, true, false];
    await b.applySettings(s);
    const { status } = await collect(b, 120);
    const t = status!.measureTable ?? [];
    expect(t.length).toBe(2 * TABLE_KINDS.length + 2);
    expect(t.slice(0, TABLE_KINDS.length).map((m) => m.kind)).toEqual([...TABLE_KINDS]);
    expect(t.slice(TABLE_KINDS.length, 2 * TABLE_KINDS.length).every((m) => m.channel === 1)).toBe(true);
    expect(t.at(-2)?.kind).toBe("delay");
    expect(t.at(-1)?.kind).toBe("phase");
    expect(t.find((m) => m.kind === "freq" && m.channel === 0)?.value).toBeCloseTo(1000, -1);
  });

  it("freezes on pause and regenerates the same record when re-rendered", async () => {
    const b = new MockBackend();
    const { frames } = await collect(b, 60);
    await b.runControl("toggle_pause");
    await new Promise((r) => setTimeout(r, 60));
    const n = frames.length;
    await new Promise((r) => setTimeout(r, 60));
    expect(frames.length).toBe(n);
    const last = frames[n - 1]!;
    expect(last.flags & FrameFlag.PAUSED).toBeTruthy();
    // Re-render after a settings change: same record, same data.
    await b.applySettings(await b.getSettings());
    await new Promise((r) => setTimeout(r, 40));
    const again = frames[frames.length - 1]!;
    const a = findSection(last, SectionKind.Trace, 0)!;
    const c = findSection(again, SectionKind.Trace, 0)!;
    expect(Array.from(again.data.subarray(c.offset, c.offset + 20))).toEqual(Array.from(last.data.subarray(a.offset, a.offset + 20)));
  });
});
