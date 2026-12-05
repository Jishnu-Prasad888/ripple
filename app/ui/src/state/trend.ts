// Measurement history for the trend plot: every measurement's value at each
// status update while acquiring, the last TREND_MAX per measurement.

import type { MeasurementValue } from "../ipc/types";

export const TREND_MAX = 10_000;

export class Series {
  readonly t = new Float64Array(TREND_MAX);
  readonly v = new Float64Array(TREND_MAX);
  /** Index of the next write. */
  private head = 0;
  size = 0;

  push(t: number, v: number): void {
    this.t[this.head] = t;
    this.v[this.head] = v;
    this.head = (this.head + 1) % TREND_MAX;
    this.size = Math.min(TREND_MAX, this.size + 1);
  }

  /** The i-th oldest point (0 ≤ i < size). */
  at(i: number): [number, number] {
    const k = (this.head - this.size + i + TREND_MAX) % TREND_MAX;
    return [this.t[k] as number, this.v[k] as number];
  }
}

export const trendKey = (m: { kind: string; channel: number }) => `${m.kind}:${m.channel}`;

export class TrendStore {
  readonly series = new Map<string, Series>();
  private lastAt = -Infinity;

  /** Record one status update. Repeats within `minGapMs` are dropped. */
  record(now: number, values: readonly MeasurementValue[], minGapMs = 50): void {
    if (now - this.lastAt < minGapMs) return;
    this.lastAt = now;
    for (const m of values) {
      if (m.value === null || !Number.isFinite(m.value)) continue;
      const k = trendKey(m);
      let s = this.series.get(k);
      if (!s) this.series.set(k, (s = new Series()));
      s.push(now, m.value);
    }
  }

  clear(): void {
    this.series.clear();
    this.lastAt = -Infinity;
  }
}
