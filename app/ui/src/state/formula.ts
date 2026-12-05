// Custom math formulas, e.g. "(CH1-CH2)*10". The same grammar as the
// engine's crates/ripple-dsp/src/formula.rs: the panel checks the text as
// it is typed and the mock engine evaluates it. Keep the two in step.

import type { MathSettings } from "../ipc/types";

export const FORMULA_MAX_LEN = 256;
const MAX_DEPTH = 16;

export class FormulaError extends Error {
  constructor(
    readonly pos: number,
    msg: string,
  ) {
    super(msg);
  }
}

type Op =
  | { k: "num"; v: number }
  | { k: "ch"; c: 0 | 1 }
  | { k: "t" }
  | { k: "bin"; f: (a: number, b: number) => number }
  | { k: "un"; f: (a: number) => number };

const F1: Record<string, (x: number) => number> = {
  abs: Math.abs,
  sqrt: Math.sqrt,
  sin: Math.sin,
  cos: Math.cos,
  exp: Math.exp,
  log: Math.log,
  ln: Math.log,
};

const SI: Record<string, number> = { p: 1e-12, n: 1e-9, u: 1e-6, µ: 1e-6, m: 1e-3, k: 1e3, M: 1e6, G: 1e9 };

const DIV_EPSILON = 1e-6;
const add = (a: number, b: number) => a + b;
const sub = (a: number, b: number) => a - b;
const mul = (a: number, b: number) => a * b;
const div = (a: number, b: number) => (Math.abs(b) < DIV_EPSILON ? NaN : a / b);
const neg = (a: number) => -a;

const isDigit = (c: string | undefined) => c !== undefined && c >= "0" && c <= "9";
const isAlpha = (c: string | undefined) => c !== undefined && /^[A-Za-z]$/.test(c);
const isAlnum = (c: string | undefined) => c !== undefined && /^[A-Za-z0-9_]$/.test(c);

export class Formula {
  private constructor(
    private readonly ops: Op[],
    private readonly depth: number,
  ) {}

  /** Compile `src`; throws FormulaError with the position of the problem. */
  static parse(src: string): Formula {
    if (src.length > FORMULA_MAX_LEN) throw new FormulaError(FORMULA_MAX_LEN, "Formula is too long");
    if (src.trim() === "") throw new FormulaError(0, "Enter a formula, e.g. (CH1-CH2)*10");
    const ops: Op[] = [];
    let pos = 0;
    const peek = () => src[pos];
    const ws = () => {
      while (pos < src.length && /\s/.test(src[pos] as string)) pos++;
    };
    const eat = (c: string) => {
      ws();
      if (src[pos] === c) {
        pos++;
        return true;
      }
      return false;
    };
    const fail = (p: number, msg: string): never => {
      throw new FormulaError(p, msg);
    };
    const expect = (c: string, msg: string) => {
      if (!eat(c)) {
        ws();
        fail(pos, msg);
      }
    };

    const expr = (): void => {
      term();
      for (;;) {
        if (eat("+")) (term(), ops.push({ k: "bin", f: add }));
        else if (eat("-")) (term(), ops.push({ k: "bin", f: sub }));
        else return;
      }
    };
    const term = (): void => {
      unary();
      for (;;) {
        if (eat("*")) (unary(), ops.push({ k: "bin", f: mul }));
        else if (eat("/")) (unary(), ops.push({ k: "bin", f: div }));
        else return;
      }
    };
    const unary = (): void => {
      if (eat("-")) {
        unary();
        ops.push({ k: "un", f: neg });
        return;
      }
      if (eat("+")) return unary();
      atom();
      if (eat("^")) (unary(), ops.push({ k: "bin", f: Math.pow }));
    };
    const number = (): void => {
      const start = pos;
      while (isDigit(peek())) pos++;
      if (peek() === ".") {
        pos++;
        while (isDigit(peek())) pos++;
      }
      if (peek() === "e" || peek() === "E") {
        let q = pos + 1;
        if (src[q] === "+" || src[q] === "-") q++;
        if (isDigit(src[q])) {
          pos = q;
          while (isDigit(peek())) pos++;
        }
      }
      let v = Number(src.slice(start, pos));
      if (!Number.isFinite(v) || src.slice(start, pos) === ".") fail(start, "Bad number");
      const s = SI[peek() ?? ""];
      if (s !== undefined && !isAlnum(src[pos + 1])) {
        v *= s;
        pos++;
      }
      if (isAlnum(peek()) || peek() === ".") fail(pos, "Expected an operator after a number");
      ops.push({ k: "num", v: Math.fround(v) });
    };
    const atom = (): void => {
      ws();
      const start = pos;
      const c = peek();
      if (c === undefined) return fail(start, "Expected a value");
      if (c === "(") {
        pos++;
        expr();
        expect(")", "Expected )");
        return;
      }
      if (isDigit(c) || c === ".") return number();
      if (!isAlpha(c)) return fail(start, `Unexpected '${c}'`);
      while (isAlnum(peek())) pos++;
      const raw = src.slice(start, pos);
      const name = raw.toLowerCase();
      if (name === "ch1" || name === "ch2") return void ops.push({ k: "ch", c: name === "ch1" ? 0 : 1 });
      if (name === "t") return void ops.push({ k: "t" });
      if (name === "pi") return void ops.push({ k: "num", v: Math.fround(Math.PI) });
      const f1 = F1[name];
      if (!f1 && name !== "min" && name !== "max") return fail(start, `Unknown name '${raw}'`);
      expect("(", "Expected ( after a function name");
      expr();
      if (f1) ops.push({ k: "un", f: f1 });
      else {
        expect(",", `${name} takes two values: expected ,`);
        expr();
        ops.push({ k: "bin", f: name === "min" ? Math.min : Math.max });
      }
      expect(")", "Expected )");
    };

    expr();
    ws();
    if (pos < src.length) fail(pos, `Unexpected '${src[pos]}'`);
    let d = 0;
    let max = 0;
    for (const op of ops) {
      if (op.k === "num" || op.k === "ch" || op.k === "t") d++;
      else if (op.k === "bin") d--;
      max = Math.max(max, d);
    }
    if (max > MAX_DEPTH) fail(0, "Formula is nested too deeply");
    return new Formula(ops, max);
  }

  /** The error for `src`, or null if it compiles. */
  static check(src: string): FormulaError | null {
    try {
      Formula.parse(src);
      return null;
    } catch (e) {
      return e instanceof FormulaError ? e : new FormulaError(0, String(e));
    }
  }

  uses(ch: 0 | 1): boolean {
    return this.ops.some((o) => o.k === "ch" && o.c === ch);
  }

  usesTime(): boolean {
    return this.ops.some((o) => o.k === "t");
  }

  /** Evaluate n samples; sample i is at t0 + i·dt s from the trigger. Missing channel samples read as NaN. */
  eval(chans: [ArrayLike<number>, ArrayLike<number>], t0: number, dt: number, out: Float32Array, n = out.length): void {
    const st = new Float64Array(this.depth);
    for (let i = 0; i < n; i++) {
      let sp = 0;
      for (const op of this.ops) {
        switch (op.k) {
          case "num":
            st[sp++] = op.v;
            break;
          case "ch": {
            const src = chans[op.c];
            st[sp++] = i < src.length ? (src[i] as number) : NaN;
            break;
          }
          case "t":
            st[sp++] = t0 + i * dt;
            break;
          case "un":
            st[sp - 1] = op.f(st[sp - 1] as number);
            break;
          case "bin":
            sp--;
            st[sp - 1] = op.f(st[sp - 1] as number, st[sp] as number);
            break;
        }
      }
      out[i] = sp === 1 ? (st[0] as number) : NaN;
    }
  }
}

/** True if the math channel reads channel `ch`. */
export function mathUses(m: MathSettings, ch: 0 | 1): boolean {
  if (m.op === "formula") return m.formula.toLowerCase().includes(ch === 0 ? "ch1" : "ch2");
  const binary = m.op === "add" || m.op === "sub" || m.op === "mul" || m.op === "div";
  return m.a === ch || (binary && m.b === ch);
}
