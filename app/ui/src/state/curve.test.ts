import { describe, expect, it } from "vitest";
import { defaultSettings } from "../ipc/defaults";
import { solveCurve, tableAt } from "../ipc/mock/curve";
import { toneKey } from "./curvetone";
import { curveText } from "./describe";

describe("component tester", () => {
  it("names the part and its value", () => {
    expect(curveText(null)).toBe("Waiting for a trace…");
    const base = { at: null, vPp: 1, iPp: 1e-3 };
    expect(curveText({ ...base, part: "resistor", value: 2200 })).toBe("Resistor 2.20 kΩ");
    expect(curveText({ ...base, part: "capacitor", value: 1e-6 })).toBe("Capacitor 1.00 µF");
    expect(curveText({ ...base, part: "diode", value: -0.68, at: 1.3e-3 })).toBe("Diode 680 mV at 1.30 mA, reversed");
    expect(curveText({ ...base, part: "open", value: null })).toMatch(/^Open/);
  });

  it("plays a tone only with the sound-card drive", () => {
    const s = defaultSettings();
    expect(toneKey(s)).toBe("");
    s.analysis.curve.enabled = true;
    expect(toneKey(s)).toBe("");
    s.analysis.curve.drive = "sound";
    expect(toneKey(s)).toBe("100:0.5");
  });

  it("demo circuits: a resistor divides, a diode clamps, a capacitor lags", () => {
    const sine = { kind: "sine" as const, hz: 100, peak: 2 };
    const r = solveCurve(sine, 1000, "resistor");
    expect(tableAt(r.part, 100, 0.0025)).toBeCloseTo((2 * 2200) / 3200, 3);
    const d = solveCurve(sine, 1000, "diode");
    expect(Math.max(...d.part)).toBeGreaterThan(0.55);
    expect(Math.max(...d.part)).toBeLessThan(0.9);
    expect(Math.min(...d.part)).toBeCloseTo(-2, 2);
    const c = solveCurve(sine, 1000, "capacitor");
    // Zero crossing of the drive: the capacitor is still near its peak magnitude.
    expect(Math.abs(tableAt(c.part, 100, 0))).toBeGreaterThan(0.5);
    expect(c.status).toEqual({ part: "capacitor", value: 1e-6, at: null });
  });
});
