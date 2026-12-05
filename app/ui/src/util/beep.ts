// A short tone for event actions. The AudioContext is made on first use
// and reused; without Web Audio (tests) nothing happens.

let ctx: AudioContext | null = null;

export function beep(freq = 880, seconds = 0.12): void {
  try {
    ctx ??= new AudioContext();
    if (ctx.state === "suspended") void ctx.resume();
    const t = ctx.currentTime;
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.type = "sine";
    osc.frequency.value = freq;
    // Fast attack and decay: no click at either end.
    gain.gain.setValueAtTime(0, t);
    gain.gain.linearRampToValueAtTime(0.2, t + 0.01);
    gain.gain.exponentialRampToValueAtTime(0.0001, t + seconds);
    osc.connect(gain).connect(ctx.destination);
    osc.start(t);
    osc.stop(t + seconds + 0.02);
  } catch {
    // No audio output.
  }
}
