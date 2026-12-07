import { describe, expect, it } from "vitest";
import { Formula } from "./formula";

// The same cases as crates/ripple-dsp/src/formula.rs, so the panel and the
// engine agree on what a formula means.
function eval1(src: string, a: number, b: number): number {
  const out = new Float32Array(1);
  Formula.parse(src).eval([[a], [b]], 0.5, 1, out);
  return out[0] as number;
}

const errPos = (s: string) => Formula.check(s)?.pos;

describe("formula", () => {
  it("evaluates with the usual precedence", () => {
    expect(eval1("(CH1-CH2)*10", 3, 1)).toBe(20);
    expect(eval1("ch1 - ch2 * 10", 3, 1)).toBe(-7);
    expect(eval1("2^3^2", 0, 0)).toBe(512);
    expect(eval1("-2^2", 0, 0)).toBe(-4);
    expect(eval1("max(CH1, CH2) + min(1, 2)", 3, 5)).toBe(6);
    expect(eval1("abs(CH1)/1k", -2000, 0)).toBe(2);
    expect(eval1("1.5m + 2u", 0, 0)).toBeCloseTo(0.001502, 9);
    expect(eval1("1e3 * t", 0, 0)).toBe(500);
    expect(eval1("CH1 / CH2", 1, 0)).toBeNaN();
    expect(eval1("sin(pi/2)", 0, 0)).toBeCloseTo(1, 6);
  });

  it("points at the problem", () => {
    expect(errPos("CH1 +")).toBe(5);
    expect(errPos("CH3*2")).toBe(0);
    expect(errPos("(CH1")).toBe(4);
    expect(errPos("CH1 CH2")).toBe(4);
    expect(errPos("max(CH1)")).toBe(7);
    expect(errPos("2x")).toBe(1);
    expect(Formula.check("   ")?.message).toMatch(/^Enter/);
    expect(Formula.check("(".repeat(300))).not.toBeNull();
    expect(Formula.check("(CH1-CH2)*10")).toBeNull();
  });

  it("knows what it reads", () => {
    const f = Formula.parse("CH1*CH2 + t");
    expect(f.uses(0) && f.uses(1) && f.usesTime()).toBe(true);
    const out = new Float32Array(3);
    f.eval([[1, 2, 3], [2, 2]], -1, 0.5, out);
    expect([out[0], out[1]]).toEqual([1, 3.5]);
    expect(out[2]).toBeNaN();
  });
});
