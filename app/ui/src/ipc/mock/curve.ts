// Component-tester circuits for the demo backend, as in ripple-sim's
// curve module: a drive, a series resistor and a part to ground, solved
// for one period in steady state. CH1 plays the part, CH2 the drive.

import type { CurveStatus, DemoPart } from "../types";

const N = 4096;
const VT = 0.02585;

export type MockDrive = { kind: "square"; hz: number } | { kind: "sine"; hz: number; peak: number };

export interface CurveTables {
  hz: number;
  part: Float32Array;
  drive: Float32Array;
  /** What the engine's analysis would report, for the status. */
  status: Pick<CurveStatus, "part" | "value" | "at">;
  name: string;
}

function diode(s: number, r: number, is: number, nvt: number): number {
  let lo = Math.min(s, 0);
  let hi = Math.max(s, 0);
  for (let i = 0; i < 50; i++) {
    const v = 0.5 * (lo + hi);
    if ((s - v) / r - is * (Math.exp(v / nvt) - 1) > 0) lo = v;
    else hi = v;
  }
  return 0.5 * (lo + hi);
}

export function solveCurve(drive: MockDrive, ohms: number, part: DemoPart): CurveTables {
  const r = Math.max(1, ohms);
  const s = new Float32Array(N);
  for (let k = 0; k < N; k++) {
    const x = k / N;
    s[k] = drive.kind === "square" ? (x < 0.5 ? 2 : 0) : drive.peak * Math.sin(2 * Math.PI * x);
  }
  const v = new Float32Array(N);
  let status: CurveTables["status"] = { part, value: null, at: null };
  let name = "";
  switch (part) {
    case "open":
      v.set(s);
      name = "nothing (open)";
      break;
    case "short":
      name = "a short";
      break;
    case "resistor": {
      const rd = 2200;
      for (let k = 0; k < N; k++) v[k] = ((s[k] as number) * rd) / (rd + r);
      status = { part, value: rd, at: null };
      name = "2.2 kΩ resistor";
      break;
    }
    case "diode": {
      let top = 0;
      for (let k = 0; k < N; k++) {
        v[k] = diode(s[k] as number, r, 4e-9, 1.9 * VT);
        top = Math.max(top, v[k] as number);
      }
      const iTop = (Math.max(...s) - top) / r;
      status = { part, value: top, at: iTop };
      name = "silicon diode";
      break;
    }
    case "capacitor": {
      const c = drive.kind === "square" ? 100e-9 : 1e-6;
      const dt = 1 / (drive.hz * N);
      const a = Math.exp(-dt / (r * c));
      const step = (x: number, src: number) => src + (x - src) * a;
      let x = 0;
      for (let k = 0; k < N; k++) x = step(x, s[k] as number);
      const aN = Math.pow(a, N);
      x = aN < 1 ? x / (1 - aN) : 0;
      for (let k = 0; k < N; k++) {
        v[k] = x;
        x = step(x, s[k] as number);
      }
      status = { part, value: c, at: null };
      name = drive.kind === "square" ? "100 nF capacitor" : "1 µF capacitor";
      break;
    }
  }
  return { hz: drive.hz, part: v, drive: s, status, name };
}

/** Linear interpolation into one period of a table at time `t`. */
export function tableAt(t: Float32Array, hz: number, time: number): number {
  const x = time * hz;
  const p = (x - Math.floor(x)) * N;
  const i = Math.floor(p);
  const a = t[i % N] as number;
  const b = t[(i + 1) % N] as number;
  return a + (b - a) * (p - i);
}
