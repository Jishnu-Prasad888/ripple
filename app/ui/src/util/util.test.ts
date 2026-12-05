import { describe, expect, it } from "vitest";
import { formatCount, formatScale, formatSI, parseSI, MINUS } from "./si";
import { isStep, nearestStep, step125 } from "./steps";
import { fuzzyFilter, fuzzyMatch } from "./fuzzy";

describe("formatSI", () => {
  it("uses SI prefixes with fixed significant figures", () => {
    expect(formatSI(0.0125, "V")).toBe("12.50 mV");
    expect(formatSI(3300, "Hz")).toBe("3.300 kHz");
    expect(formatSI(1e-6, "s")).toBe("1.000 µs");
    expect(formatSI(2.5e-9, "s")).toBe("2.500 ns");
    expect(formatSI(0, "V")).toBe("0.000 V");
    expect(formatSI(-1.5, "V")).toBe(`${MINUS}1.500 V`);
    expect(formatSI(48e6, "S/s", { sig: 3, trim: true })).toBe("48 MS/s");
  });
  it("carries rounding into the next prefix", () => {
    expect(formatSI(999.99, "Hz")).toBe("1.000 kHz");
    expect(formatSI(0.99999, "V")).toBe("1.000 V");
  });
  it("formats percent and degrees without prefixes", () => {
    expect(formatSI(50, "%")).toBe("50.0 %");
    expect(formatSI(-90, "°")).toBe(`${MINUS}90.0°`);
  });
  it("shows a dash for unmeasurable values", () => {
    expect(formatSI(null, "V")).toBe("— V");
    expect(formatSI(NaN, "Hz")).toBe("— Hz");
  });
  it("trims scale readouts", () => {
    expect(formatScale(0.5, "V")).toBe("500 mV");
    expect(formatScale(2e-6, "s")).toBe("2 µs");
    expect(formatScale(1, "V")).toBe("1 V");
    expect(formatScale(0.025, "V")).toBe("25 mV");
  });
  it("formats counts", () => {
    expect(formatCount(1_048_576)).toBe("1.05 M");
    expect(formatCount(64_000)).toBe("64 k");
    expect(formatCount(800)).toBe("800");
  });
});

describe("parseSI", () => {
  it("accepts SI suffixes", () => {
    expect(parseSI("2.5m")).toBeCloseTo(0.0025);
    expect(parseSI("10k")).toBe(10000);
    expect(parseSI("1u")).toBeCloseTo(1e-6);
    expect(parseSI("1µ")).toBeCloseTo(1e-6);
    expect(parseSI("3M")).toBe(3e6);
    expect(parseSI("100n")).toBeCloseTo(1e-7);
  });
  it("accepts units and spaces", () => {
    expect(parseSI("500 mV")).toBeCloseTo(0.5);
    expect(parseSI("1 ms")).toBeCloseTo(1e-3);
    expect(parseSI("2 ms/div")).toBeCloseTo(2e-3);
    expect(parseSI("1.5kHz")).toBe(1500);
    expect(parseSI("10 s")).toBe(10);
    expect(parseSI("50%")).toBe(50);
  });
  it("accepts signs and exponents", () => {
    expect(parseSI("-2.5")).toBe(-2.5);
    expect(parseSI("−1 V")).toBe(-1);
    expect(parseSI("1e-3")).toBe(0.001);
    expect(parseSI(".5")).toBe(0.5);
  });
  it("rejects junk", () => {
    expect(parseSI("")).toBeNull();
    expect(parseSI("abc")).toBeNull();
    expect(parseSI("1..2")).toBeNull();
  });
});

describe("step125", () => {
  it("steps along 1-2-5", () => {
    expect(step125(1, 1)).toBe(2);
    expect(step125(2, 1)).toBe(5);
    expect(step125(5, 1)).toBe(10);
    expect(step125(0.1, -1)).toBe(0.05);
    expect(step125(0.001, 1)).toBe(0.002);
    expect(step125(0.2, -1)).toBe(0.1);
    expect(step125(1e-6, -1)).toBe(5e-7);
  });
  it("snaps off-sequence values in the stepping direction", () => {
    expect(step125(0.3, 1)).toBe(0.5);
    expect(step125(0.3, -1)).toBe(0.2);
    expect(step125(7, -1)).toBe(5);
  });
  it("clamps", () => {
    expect(step125(10, 1, 0.001, 10)).toBe(10);
    expect(step125(0.001, -1, 0.001, 10)).toBe(0.001);
  });
  it("recognises steps", () => {
    expect(isStep(0.05)).toBe(true);
    expect(isStep(0.3)).toBe(false);
    expect(nearestStep(0.3)).toBe(0.2);
    expect(nearestStep(4)).toBe(5);
  });
});

describe("fuzzy", () => {
  it("matches subsequences and prefers word starts", () => {
    expect(fuzzyMatch("tm", "Trigger mode")).not.toBeNull();
    expect(fuzzyMatch("xyz", "Trigger mode")).toBeNull();
    const ranked = fuzzyFilter("fft", ["Toggle FFT", "Fit to frame", "Offset"], (s) => s).map((r) => r.item);
    expect(ranked[0]).toBe("Toggle FFT");
  });
  it("ranks boundary matches first", () => {
    const ranked = fuzzyFilter("sc", ["Discard", "Save capture", "Screenshot"], (s) => s).map((r) => r.item);
    expect(ranked.slice(0, 2)).toContain("Screenshot");
    expect(ranked.slice(0, 2)).toContain("Save capture");
    expect(ranked[2]).toBe("Discard");
  });
});
