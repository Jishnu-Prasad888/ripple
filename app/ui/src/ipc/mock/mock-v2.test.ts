import { describe, expect, it } from "vitest";
import { defaultSettings } from "../defaults";
import { annotationCount, decodeFrame, densityView, findSection, histogramView, readAnnotations, zoomTraceView, type Frame } from "../frame";
import { Ann, Chan, SectionKind, type Settings, type Status } from "../types";
import { maskEnvelope, maskFails } from "./analysis";
import { MockBackend } from "./backend";
import { measure, toneMetrics } from "./dsp";
import { canTraffic, crc15, i2cTraffic, necTraffic, onewireTraffic, pwmTraffic, spiTraffic, uartTraffic, ws2812Traffic } from "./protocols";
import { ch2Clean } from "./signals";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function run(mut: (s: Settings) => void, ms = 150, prep?: (b: MockBackend) => Promise<void>) {
  const b = new MockBackend();
  const frames: Frame[] = [];
  let status: Status | null = null;
  const s = defaultSettings();
  s.display.columns = 400;
  mut(s);
  await b.applySettings(s);
  await b.subscribe(
    (buf) => frames.push(decodeFrame(buf)),
    (st) => (status = st),
  );
  if (prep) await prep(b);
  await wait(ms);
  return { b, frames, last: frames[frames.length - 1]!, status: status as unknown as Status };
}

describe("mock v3 protocols", () => {
  it("uses the CAN CRC-15 the engine checks", () => {
    expect(crc15([])).toBe(0);
    expect(crc15([0])).toBe(0);
    expect(crc15([1])).toBe(0x4599);
  });

  it("reports the items it encodes", () => {
    const d = defaultSettings().decoders[0];
    const codes = (t: { variants: { items: { code: number }[] }[] }) => new Set(t.variants.flatMap((v) => v.items.map((i) => i.code)));
    expect(codes(onewireTraffic(d.onewire))).toEqual(new Set([Ann.OW_RESET, Ann.OW_PRESENCE, Ann.OW_DATA]));
    expect(codes(ws2812Traffic(d.ws2812))).toEqual(new Set([Ann.WS_LED, Ann.WS_RESET]));
    expect(codes(necTraffic(d.nec)).has(Ann.NEC_REPEAT)).toBe(true);
    expect(codes(pwmTraffic(d.pwm))).toEqual(new Set([Ann.PWM_PERIOD]));
    const can = canTraffic(d.can);
    expect(codes(can).has(Ann.CAN_NACK)).toBe(true);
    // Every CAN frame fits the 500 kb/s period and its items are ordered.
    for (const v of can.variants) {
      for (let i = 1; i < v.items.length; i++) expect(v.items[i]!.t0).toBeGreaterThanOrEqual(v.items[i - 1]!.t1 - 1e-12);
      expect(v.items.at(-1)!.t1).toBeLessThan(can.period);
    }
  });
});

describe("mock serial traffic", () => {
  it("encodes UART bytes with the configured framing", () => {
    const tr = uartTraffic({ channel: 0, baud: 9600, dataBits: 8, parity: "none", stopBits: 1, idleLow: false });
    const items = tr.variants[0]!.items;
    expect(items.map((i) => i.value)).toEqual([..."Hello, Ripple!\r\n"].map((c) => c.charCodeAt(0)));
    // A byte is start + 8 data + 1 stop = 10 bits.
    expect(items[0]!.t1 - items[0]!.t0).toBeCloseTo(10 / 9600, 9);
    // The line idles high and the start bit pulls it low.
    expect(tr.value(0, items[0]!.t0 - 1e-6)).toBeCloseTo(3.3, 2);
    expect(tr.value(0, items[0]!.t0 + 0.5 / 9600)).toBeLessThan(0.2);
    // Every fourth repetition carries a framing error.
    expect(tr.variants[1]!.items.some((i) => i.code === Ann.UART_FRAMING)).toBe(true);
    const par = uartTraffic({ channel: 1, baud: 9600, dataBits: 7, parity: "even", stopBits: 2, idleLow: true });
    expect(par.variants[1]!.items.some((i) => i.code === Ann.UART_PARITY)).toBe(true);
    expect(par.drives(1) && !par.drives(0)).toBe(true);
  });

  it("encodes I²C start, address, data, ACK/NACK and stop", () => {
    const tr = i2cTraffic({ scl: 0, sda: 1 })!;
    const codes = tr.variants[0]!.items.map((i) => i.code);
    expect(codes[0]).toBe(Ann.I2C_START);
    expect(codes).toContain(Ann.I2C_RESTART);
    expect(codes[codes.length - 1]).toBe(Ann.I2C_STOP);
    expect(tr.variants[0]!.items.find((i) => i.code === Ann.I2C_ADDRESS)!.value).toBe(0x48 << 1);
    expect(codes).toContain(Ann.I2C_NACK);
    expect(i2cTraffic({ scl: 1, sda: 1 })).toBeNull();
  });

  it("encodes SPI words framed by an idle gap, with an incomplete word", () => {
    const tr = spiTraffic({ clk: 0, data: 1, cpol: 1, cpha: 0, bits: 8, msbFirst: false, gap: 10e-6 })!;
    const a = tr.variants[0]!.items;
    expect(a.every((i) => i.code === Ann.SPI_DATA)).toBe(true);
    expect(a[1]!.t0 - a[0]!.t1).toBeGreaterThanOrEqual(10e-6);
    expect(tr.variants[1]!.items.at(-1)!.code).toBe(Ann.SPI_INCOMPLETE);
    // CPOL 1: the clock idles high.
    expect(tr.value(0, a[0]!.t0 - 2e-6)).toBeCloseTo(3.3, 2);
  });
});

describe("mock v2 frames", () => {
  it("sends decoder annotations on the lane's channel", async () => {
    const { last, status } = await run((s) => {
      s.decoders[1] = { ...s.decoders[1], enabled: true, kind: "uart", uart: { ...s.decoders[1].uart, channel: 0 } };
      s.timebase.secPerDiv = 500e-6;
    });
    const sec = findSection(last, SectionKind.Annotations, 1)!;
    expect(annotationCount(sec)).toBeGreaterThan(5);
    const items = readAnnotations(last, sec);
    expect(items.every((i) => i.t1 > i.t0)).toBe(true);
    expect(items.some((i) => i.value === "R".charCodeAt(0))).toBe(true);
    expect(status.messages.every((m) => m.code !== "decode-error" || m.level === "warn")).toBe(true);
  });

  it("triggers on a decoded value", async () => {
    const { last } = await run((s) => {
      s.decoders[0] = { ...s.decoders[0], enabled: true };
      s.trigger.type = "decode";
      s.trigger.decode = { lane: 0, match: "value", value: "R".charCodeAt(0) };
    });
    const items = readAnnotations(last, findSection(last, SectionKind.Annotations, 0)!);
    const atTrigger = items.find((i) => Math.abs(i.t0) < 1e-7);
    expect(atTrigger?.value).toBe("R".charCodeAt(0));
  });

  it("sends a histogram spanning ±4 div of the source", async () => {
    const { last } = await run((s) => {
      s.analysis.histogram = { enabled: true, source: 0, bins: 64 };
    });
    const h = histogramView(last, findSection(last, SectionKind.Histogram, 0)!)!;
    expect(h.bins).toBe(64);
    expect(h.v0).toBeCloseTo(-4 * 1 - 2, 6);
    expect(h.dv * h.bins).toBeCloseTo(8, 6);
    let total = 0;
    for (let i = 0; i < h.bins; i++) total += last.data[h.offset + i]!;
    expect(total).toBeGreaterThan(1000);
  });

  it("accumulates an eye density 2 UI wide and reports the recovered clock", async () => {
    const { last, status } = await run((s) => {
      s.analysis.eye.enabled = true;
      s.analysis.eye.source = 1;
    });
    const d = densityView(last, findSection(last, SectionKind.Density, 1)!)!;
    expect(d.w).toBe(400);
    expect(d.h).toBe(256);
    expect(d.t0 / status.eye!.ui).toBeCloseTo(-1, 6);
    expect((d.dt * d.w) / status.eye!.ui).toBeCloseTo(2, 6);
    expect(status.eye!.bitRate).toBeGreaterThan(0);
  });

  it("sends zoom traces for the zoom window", async () => {
    const { last } = await run((s) => {
      s.display.zoom = { enabled: true, center: 1e-4, factor: 20 };
      s.math.enabled = true;
    });
    const z = zoomTraceView(last, findSection(last, SectionKind.ZoomTrace, 0)!)!;
    expect(z.columns).toBe(400);
    expect(z.tStep * z.columns).toBeCloseTo((10 * 200e-6) / 20, 12);
    expect(z.tStart + (z.columns / 2 - 0.5) * z.tStep).toBeCloseTo(1e-4, 9);
    expect(findSection(last, SectionKind.ZoomTrace, Chan.MATH)).toBeDefined();
  });

  it("tests records against a mask built from a reference", async () => {
    const { b, status, last } = await run(
      (s) => {
        s.analysis.mask = { enabled: true, source: 0, reference: 1, toleranceX: 0.2, toleranceY: 0.5, stopOnFail: false };
      },
      300,
      async (bk) => {
        await wait(40);
        await bk.setReference(1, 0);
      },
    );
    expect(findSection(last, SectionKind.Trace, Chan.MASK)?.count).toBe(800);
    expect(status.mask!.tested).toBeGreaterThan(0);
    expect(status.mask!.failed).toBeLessThanOrEqual(status.mask!.tested);
    void b;
  });

  it("sends plain records until the ETS bins are half full, then the effective rate", async () => {
    const plain = await run(() => {});
    const ets = await run((s) => {
      s.acquisition.mode = "ets";
      s.acquisition.etsFactor = 2;
    }, 400);
    expect(ets.frames[0]!.sampleRate).toBeCloseTo(plain.last.sampleRate, 0);
    expect(ets.last.sampleRate).toBeCloseTo(plain.last.sampleRate * 2, 0);
    expect(ets.status.messages.find((m) => m.code === "ets")?.text).toMatch(/^ETS ×2/);
  });
});

describe("mock v2 commands", () => {
  it("saves, lists, loads and deletes setups", async () => {
    const b = new MockBackend();
    const s = defaultSettings();
    s.timebase.secPerDiv = 5e-3;
    await b.applySettings(s);
    await b.saveSetup("slow sweep");
    expect((await b.listSetups())[0]!.name).toBe("slow sweep");
    s.timebase.secPerDiv = 1e-6;
    await b.applySettings(s);
    const loaded = await b.loadSetup("slow sweep");
    expect(loaded.timebase.secPerDiv).toBe(5e-3);
    await b.deleteSetup("slow sweep");
    expect((await b.listSetups()).some((x) => x.name === "slow sweep")).toBe(false);
    await expect(b.saveSetup("a/b")).rejects.toThrow();
  });

  it("runs a Bode sweep of an RC low-pass", async () => {
    const b = new MockBackend();
    let st: Status | null = null;
    await b.subscribe(
      () => {},
      (x) => (st = x),
    );
    await b.bodeStart({ startHz: 100, stopHz: 10e3, points: 5, amplitude: 0.5, device: null });
    await wait(700);
    const bode = (st as unknown as Status).bode!;
    expect(bode.running).toBe(false);
    expect(bode.points).toHaveLength(5);
    expect(bode.points[0]!.gainDb).toBeGreaterThan(-0.5);
    expect(bode.points[4]!.gainDb).toBeLessThan(-12);
    expect(bode.points[4]!.phaseDeg).toBeLessThan(-70);
    await b.bodeStop();
  });

  it("logs bytes while running and stops at the size limit", async () => {
    const { b } = await run(() => {});
    let st: Status | null = null;
    await b.subscribe(
      () => {},
      (x) => (st = x),
    );
    const path = await b.loggerStart(null, null);
    expect(path).toMatch(/ripple_log_.*\.ripple$/);
    await wait(250);
    const s = st as unknown as Status;
    expect(s.logger!.bytes).toBeGreaterThan(0);
    expect(s.logger!.seconds).toBeGreaterThan(0);
    expect(s.messages.some((m) => m.code === "logger")).toBe(true);
    await b.loggerStop();
    await b.loggerStart("/tmp/x.ripple", 1000);
    await wait(250);
    expect((st as unknown as Status).logger).toBeNull();
  });

  it("stores a 160-column thumbnail per channel with each capture", async () => {
    const b = new MockBackend();
    const caps = await b.listCaptures();
    const th = caps[0]!.thumbnail!;
    expect(th).toHaveLength(2);
    expect(th[0]!.min).toHaveLength(160);
    expect(th[0]!.max.every((v, i) => v >= th[0]!.min[i]! && v <= 255)).toBe(true);
  });
});

describe("mock v2 measurements", () => {
  it("measures THD, SNR, SINAD and ENOB of a tone with a known harmonic", () => {
    const n = 4096;
    const x = new Float32Array(n);
    for (let i = 0; i < n; i++) {
      const w = (2 * Math.PI * 64 * i) / n;
      x[i] = Math.sin(w) + 0.01 * Math.sin(3 * w) + 0.001 * Math.sin(i * 1.618 * 7.3);
    }
    const m = toneMetrics(x, n)!;
    expect(m.thd).toBeCloseTo(1, 1);
    expect(m.sinad).toBeLessThan(m.snr);
    expect(m.enob).toBeCloseTo((m.sinad - 1.76) / 6.02, 6);
  });

  it("measures power and overshoot", () => {
    const n = 1000;
    const v = new Float32Array(n).fill(2);
    const i = new Float32Array(n).fill(0.5);
    expect(measure("power", v, n, 1e-6, i)).toBeCloseTo(1, 6);
    const sq = new Float32Array(4000);
    for (let k = 0; k < sq.length; k++) sq[k] = ch2Clean(k * 1e-6, 1000, 0.08);
    expect(measure("overshoot", sq, sq.length, 1e-6)).toBeGreaterThan(5);
    for (let k = 0; k < sq.length; k++) sq[k] = ch2Clean(k * 1e-6, 1000, 0);
    expect(measure("overshoot", sq, sq.length, 1e-6)).toBeLessThan(2);
  });

  it("builds a widened mask envelope and flags excursions", () => {
    const cols = 10;
    const ref = new Float32Array(20);
    for (let k = 0; k < cols; k++) {
      ref[k] = k === 5 ? -1 : 0;
      ref[cols + k] = k === 5 ? 1 : 0;
    }
    const lo = new Float32Array(cols);
    const hi = new Float32Array(cols);
    maskEnvelope(ref, cols, 0.1, 1, lo, hi);
    expect(hi[4]).toBeCloseTo(1.1, 6);
    expect(hi[2]).toBeCloseTo(0.1, 6);
    const mn = new Float32Array(cols).fill(-0.05);
    const mx = new Float32Array(cols).fill(0.05);
    expect(maskFails(mn, mx, lo, hi, cols)).toBe(false);
    mx[0] = 0.5;
    expect(maskFails(mn, mx, lo, hi, cols)).toBe(true);
  });
});
