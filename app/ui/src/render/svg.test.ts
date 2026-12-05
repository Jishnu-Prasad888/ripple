import { describe, expect, it } from "vitest";
import { defaultSettings, emptyStatus } from "../ipc/defaults";
import { decodeFrame, FrameWriter } from "../ipc/frame";
import { Chan, SectionKind } from "../ipc/types";
import { Extras } from "../state/extras";
import { buildSvg, envelopePath, esc, midPath } from "./svg";
import { DARK } from "./theme";

function testFrame(cols = 8) {
  const w = new FrameWriter(1 << 16);
  const s = defaultSettings();
  const span = 10 * s.timebase.secPerDiv;
  w.begin({ flags: 0, seq: 1, tStart: -span / 2, tStep: span / cols, columns: cols, sampleRate: 1e6, recordLen: 1000 });
  const min = Array.from({ length: cols }, (_, i) => Math.sin(i) - 0.05);
  const max = min.map((v) => v + 0.1);
  w.section(SectionKind.Trace, 0, 0, [min, max]);
  w.section(SectionKind.Trace, 1, 0, [min.map(() => 1), max.map(() => 1.02)]);
  w.section(SectionKind.Trace, Chan.MASK, 0, [min.map((v) => v - 0.5), max.map((v) => v + 0.5)]);
  w.section(SectionKind.ZoomTrace, 0, 0, [[-1e-4, 2e-4 / cols], min, max]);
  w.section(SectionKind.Annotations, 0, 0, [[-2e-4, -1e-4, 0, 0x41, 1e-4, 2e-4, 1, 0x3c]]);
  return decodeFrame(w.finish());
}

describe("SVG paths", () => {
  it("draws a closed envelope and splits it at gaps", () => {
    const data = [0, 1, NaN, 3, 0.5, 1.5, NaN, 3.5];
    const d = envelopePath(data, 0, 4, (i) => i * 10, (v) => v);
    expect(d.match(/M/g)?.length).toBe(2);
    expect(d.match(/Z/g)?.length).toBe(2);
    expect(d.startsWith("M0 0.5L10 1.5L10 1L0 0Z")).toBe(true);
  });

  it("draws a midline that lifts the pen over gaps", () => {
    const d = midPath([0, 2, NaN, 2, 4, NaN], 0, 3, (i) => i, (v) => v);
    expect(d).toBe("M0 1L1 3");
  });

  it("escapes text", () => {
    expect(esc(`a<b & "c">`)).toBe("a&lt;b &amp; &quot;c&quot;&gt;");
  });
});

describe("buildSvg", () => {
  it("produces a standalone SVG with graticule, traces, readouts and the info strip", () => {
    const s = defaultSettings();
    s.measurements = [{ kind: "vpp", channel: 0 }];
    const st = emptyStatus();
    st.sampleRate = 1e6;
    st.recordLength = 1000;
    st.measurements = [{ kind: "vpp", channel: 0, value: 1.5, unit: "V", stats: null }];
    const svg = buildSvg({ settings: s, status: st, frame: testFrame(), palette: DARK, width: 800, height: 500, now: new Date("2026-01-02T03:04:05Z") });
    expect(svg.startsWith('<svg xmlns="http://www.w3.org/2000/svg" width="800" height="546"')).toBe(true);
    expect(svg.trim().endsWith("</svg>")).toBe(true);
    expect(svg).toContain(`stroke="${DARK.channels[0]}"`);
    expect(svg).toContain(`stroke="${DARK.channels[1]}"`);
    expect(svg).toContain("CH1 1 V/div DC");
    expect(svg).toContain("Time 200 µs/div");
    expect(svg).toContain("Vpp 1.500 V");
    expect(svg).toContain("2026-01-02 03:04:05");
    // Nothing v2 is drawn when nothing v2 is on.
    expect(svg).not.toContain("Zoom ×");
    expect(svg).not.toContain('fill-opacity="0.14"');
    // Balanced tags (a cheap well-formedness check).
    expect(svg.match(/<g /g)?.length ?? 0).toBe(svg.match(/<\/g>/g)?.length ?? 0);
  });

  it("adds the zoom view, the mask band and decoder lanes when they are on", () => {
    const s = defaultSettings();
    s.display.zoom.enabled = true;
    s.analysis.mask.enabled = true;
    s.decoders[0]!.enabled = true;
    s.decoders[0]!.format = "ascii";
    const f = testFrame();
    const extras = new Extras();
    extras.update(f, s, 0);
    const svg = buildSvg({ settings: s, status: emptyStatus(), frame: f, palette: DARK, width: 800, height: 500, extras });
    expect(svg).toContain("Zoom ×10");
    expect(svg).toContain('fill-opacity="0.14"');
    expect(svg).toContain("1 UART");
    expect(svg).toContain(">'A'<");
    expect(svg).toContain(`stroke="${DARK.error}"`);
  });

  it("still renders without a frame", () => {
    const svg = buildSvg({ settings: defaultSettings(), status: emptyStatus(), frame: null, palette: DARK, width: 400, height: 300 });
    expect(svg).toContain("<rect");
    expect(svg).not.toContain('fill-opacity="0.35"');
  });
});
