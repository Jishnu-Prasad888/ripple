// Rolling performance statistics for the debug overlay (no allocation per sample).

const CAP = 2048;

export class PerfStats {
  private t = new Float64Array(CAP);
  private ms = new Float64Array(CAP);
  private head = 0;
  private count = 0;
  private frameT = new Float64Array(CAP);
  private frameHead = 0;
  private frameCount = 0;

  /** Record one draw: when it ran and how long it took (ms). */
  draw(at: number, drawMs: number): void {
    this.t[this.head] = at;
    this.ms[this.head] = drawMs;
    this.head = (this.head + 1) % CAP;
    if (this.count < CAP) this.count++;
  }

  /** Record a frame arriving from the engine. */
  frame(at: number): void {
    this.frameT[this.frameHead] = at;
    this.frameHead = (this.frameHead + 1) % CAP;
    if (this.frameCount < CAP) this.frameCount++;
  }

  summary(now: number): { fps: number; avgMs: number; worstMs: number; worstGapMs: number; frameFps: number } {
    let fps = 0;
    let sum = 0;
    let n = 0;
    let worst = 0;
    for (let i = 0; i < this.count; i++) {
      const k = (this.head - 1 - i + CAP) % CAP;
      const age = now - (this.t[k] as number);
      if (age > 5000) break;
      const m = this.ms[k] as number;
      if (age <= 1000) {
        fps++;
        sum += m;
        n++;
      }
      if (m > worst) worst = m;
    }
    let frameFps = 0;
    let worstGap = 0;
    let prev = NaN;
    for (let i = 0; i < this.frameCount; i++) {
      const k = (this.frameHead - 1 - i + CAP) % CAP;
      const at = this.frameT[k] as number;
      const age = now - at;
      if (age > 5000) break;
      if (age <= 1000) frameFps++;
      if (!Number.isNaN(prev)) worstGap = Math.max(worstGap, prev - at);
      prev = at;
    }
    return { fps, avgMs: n ? sum / n : 0, worstMs: worst, worstGapMs: worstGap, frameFps };
  }
}
