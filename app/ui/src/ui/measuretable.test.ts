import { describe, expect, it } from "vitest";
import type { MeasurementValue } from "../ipc/types";
import { Averager } from "./measuretable";

const v = (kind: MeasurementValue["kind"], value: number | null, channel: 0 | 1 | 2 = 0): MeasurementValue => ({ kind, channel, value, unit: "V", stats: null });

describe("measurement table averaging", () => {
  it("averages readings between refreshes, per source and kind", () => {
    const a = new Averager();
    a.add([v("vpp", 1.0), v("vpp", 2.0, 1)]);
    a.add([v("vpp", 1.2), v("vpp", null, 1)]);
    a.add([v("vpp", 1.4), v("vpp", 2.2, 1)]);
    const t = a.take();
    expect(t.find((m) => m.channel === 0)?.value).toBeCloseTo(1.2, 9);
    expect(t.find((m) => m.channel === 1)?.value).toBeCloseTo(2.1, 9);
    // Starts over after a take.
    expect(a.take()).toEqual([]);
  });

  it("shows unavailable only when no reading came, and phase unaveraged", () => {
    const a = new Averager();
    a.add([v("freq", null), v("phase", 179)]);
    a.add([v("freq", null), v("phase", -179)]);
    const t = a.take();
    expect(t.find((m) => m.kind === "freq")?.value).toBeNull();
    expect(t.find((m) => m.kind === "phase")?.value).toBe(-179);
  });
});
