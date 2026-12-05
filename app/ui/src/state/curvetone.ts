// Plays the component tester's sound-card sine while the tester is on
// with the sound-card drive, and retunes it when the tone changes.

import type { Settings } from "../ipc/types";
import type { App } from "./app";

/** The tone wanted by these settings: "" for silence, else "hz:level". */
export function toneKey(s: Settings): string {
  const c = s.analysis.curve;
  return c.enabled && c.drive === "sound" ? `${c.toneHz}:${c.toneLevel}` : "";
}

export class CurveTone {
  private playing = "";
  private busy = false;

  constructor(private app: App) {
    app.on((c) => {
      if (c === "settings") void this.sync();
    });
  }

  private async sync(): Promise<void> {
    if (this.busy) return;
    const want = toneKey(this.app.settings);
    if (want === this.playing) return;
    this.busy = true;
    const c = this.app.settings.analysis.curve;
    try {
      await this.app.backend.curveTone(want !== "", c.toneHz, c.toneLevel, null);
      this.playing = want;
    } catch (e) {
      this.app.toast(`Sound card: ${e instanceof Error ? e.message : String(e)}`, "error");
      // Do not retry the same failing tone on every settings change.
      this.playing = want;
    } finally {
      this.busy = false;
    }
    // Settings may have moved on while the sound card answered.
    if (toneKey(this.app.settings) !== this.playing) void this.sync();
  }
}
