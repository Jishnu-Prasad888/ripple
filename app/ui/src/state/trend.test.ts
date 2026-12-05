import { describe, expect, it } from "vitest";
import type { MeasurementValue } from "../ipc/types";
import { niceTicks } from "../ui/plotkit";
import { TREND_MAX, TrendStore } from "./trend";

const m = (value: number | null): MeasurementValue => ({ kind: "freq", channel: 0, value, unit: "Hz", stats: null });

describe("trend store", () => {
  it("keeps the last TREND_MAX values in order and skips gaps", () => {
    const st = new TrendStore();
    for (let i = 0; i < TREND_MAX + 5; i++) st.record(i * 100, [m(i), m(null)]);
    const s = st.series.get("freq:0")!;
    expect(s.size).toBe(TREND_MAX);
    expect(s.at(0)).toEqual([500, 5]);
    expect(s.at(TREND_MAX - 1)[1]).toBe(TREND_MAX + 4);
  });

  it("drops updates closer than the minimum gap", () => {
    const st = new TrendStore();
    st.record(0, [m(1)]);
    st.record(10, [m(2)]);
    st.record(60, [m(3)]);
    expect(st.series.get("freq:0")!.size).toBe(2);
  });
});

describe("niceTicks", () => {
  it("steps 1-2-5", () => {
    expect(niceTicks(0, 10, 5)).toEqual([0, 2, 4, 6, 8, 10]);
    expect(niceTicks(-0.3, 0.3, 3)).toEqual([-0.2, 0, 0.2]);
    expect(niceTicks(1, 1)).toEqual([]);
  });
});
