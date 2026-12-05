// The latest analysis sections (decoder annotations, histogram, eye density).
// The engine sends the histogram and the eye density at the measure rate
// (about 10 Hz), not with every frame: they stay on screen until a newer one
// arrives or the feature is turned off. Decoder lanes come with each frame
// and are kept briefly so a frame without them does not flicker.
// References hold the frame they came from; no copies.

import { findSection, type Frame, type FrameSection } from "../ipc/frame";
import { SectionKind, type Settings } from "../ipc/types";

export interface SectionRef {
  frame: Frame;
  sec: FrameSection;
  /** performance.now() when it arrived. */
  at: number;
}

/** How long decoder annotations stay on screen without newer ones (ms). */
export const KEEP_MS = 1500;

export class Extras {
  lanes: [SectionRef | null, SectionRef | null] = [null, null];
  histogram: SectionRef | null = null;
  density: SectionRef | null = null;
  /** Bumped whenever one of the references changes. */
  rev = 0;

  update(f: Frame, s: Settings, now: number): void {
    for (const lane of [0, 1] as const) {
      const sec = findSection(f, SectionKind.Annotations, lane);
      this.lanes[lane] = this.pick(this.lanes[lane], f, sec, !!s.decoders?.[lane]?.enabled, now, KEEP_MS);
    }
    this.histogram = this.pick(this.histogram, f, this.find(f, SectionKind.Histogram), !!s.analysis?.histogram.enabled, now, Infinity);
    this.density = this.pick(this.density, f, this.find(f, SectionKind.Density), !!s.analysis?.eye.enabled, now, Infinity);
  }

  /** Drop what the settings turned off (call on settings changes). */
  prune(s: Settings): void {
    for (const lane of [0, 1] as const) if (!s.decoders?.[lane]?.enabled && this.lanes[lane]) this.set(() => (this.lanes[lane] = null));
    if (!s.analysis?.histogram.enabled && this.histogram) this.set(() => (this.histogram = null));
    if (!s.analysis?.eye.enabled && this.density) this.set(() => (this.density = null));
  }

  private set(fn: () => void): void {
    fn();
    this.rev++;
  }

  private find(f: Frame, kind: number): FrameSection | undefined {
    for (const s of f.sections) if (s.kind === kind) return s;
    return undefined;
  }

  private pick(cur: SectionRef | null, f: Frame, sec: FrameSection | undefined, enabled: boolean, now: number, keepMs: number): SectionRef | null {
    if (!enabled) {
      if (cur) this.rev++;
      return null;
    }
    if (sec) {
      this.rev++;
      return { frame: f, sec, at: now };
    }
    if (cur && now - cur.at > keepMs) {
      this.rev++;
      return null;
    }
    return cur;
  }
}
