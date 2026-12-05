// Colour tokens for both themes. The single source of truth: CSS custom
// properties are generated from these, and the renderer reads them directly.

import type { Theme } from "../ipc/types";

export type Rgb = [number, number, number];

export interface Palette {
  name: Theme;
  /** Window chrome. */
  chrome: string;
  raised: string;
  sunken: string;
  line: string;
  lineStrong: string;
  text: string;
  textDim: string;
  textFaint: string;
  /** The waveform screen. */
  screen: Rgb;
  grid: Rgb;
  gridAlpha: number;
  tickAlpha: number;
  axisAlpha: number;
  /** CH1, CH2, Math, Ref. */
  channels: [string, string, string, string];
  run: string;
  stop: string;
  warn: string;
  error: string;
  info: string;
  cursor: string;
  /** Trace glow (phosphor bloom) strength; 0 disables it. */
  glow: number;
  /** Additive trace blending (dark screens) or normal alpha (light paper). */
  additive: boolean;
}

export const DARK: Palette = {
  name: "dark",
  chrome: "#121316",
  raised: "#1a1c20",
  sunken: "#0d0e10",
  line: "#24262b",
  lineStrong: "#33363d",
  text: "#e9eaec",
  textDim: "#a0a4ab",
  textFaint: "#6c7078",
  screen: [0.031, 0.035, 0.043],
  grid: [0.68, 0.7, 0.74],
  gridAlpha: 0.07,
  tickAlpha: 0.3,
  axisAlpha: 0.2,
  channels: ["#ffd43b", "#38d2f0", "#f064d8", "#a6abb4"],
  run: "#34d17a",
  stop: "#f25555",
  warn: "#f5a524",
  error: "#ff5c5c",
  info: "#5c9dff",
  cursor: "#eceef1",
  glow: 0.2,
  additive: true,
};

export const LIGHT: Palette = {
  name: "light",
  chrome: "#f3f4f6",
  raised: "#ffffff",
  sunken: "#e8eaed",
  line: "#dcdfe3",
  lineStrong: "#c5c9cf",
  text: "#16181b",
  textDim: "#4f5560",
  textFaint: "#7d838c",
  screen: [1, 1, 1],
  grid: [0.12, 0.14, 0.18],
  gridAlpha: 0.09,
  tickAlpha: 0.36,
  axisAlpha: 0.28,
  channels: ["#b08400", "#0a8aa6", "#b52aa2", "#6b717b"],
  run: "#15994f",
  stop: "#d23434",
  warn: "#b86e00",
  error: "#d23434",
  info: "#1f6be0",
  cursor: "#16181b",
  glow: 0,
  additive: false,
};

export function palette(theme: Theme): Palette {
  return theme === "light" ? LIGHT : DARK;
}

export function hexToRgb(hex: string): Rgb {
  const n = parseInt(hex.slice(1), 16);
  return [((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255];
}

export function rgbCss(c: Rgb, a = 1): string {
  return `rgba(${Math.round(c[0] * 255)},${Math.round(c[1] * 255)},${Math.round(c[2] * 255)},${a})`;
}

/** Colour of a frame channel id (0 CH1, 1 CH2, 2 Math, 3+ refs). */
export function channelColor(p: Palette, ch: number): string {
  return p.channels[Math.min(ch, 3)] as string;
}

/** Push the palette into CSS custom properties. */
export function applyThemeCss(p: Palette, root: HTMLElement = document.documentElement): void {
  root.dataset.theme = p.name;
  const st = root.style;
  st.setProperty("--chrome", p.chrome);
  st.setProperty("--raised", p.raised);
  st.setProperty("--sunken", p.sunken);
  st.setProperty("--line", p.line);
  st.setProperty("--line-strong", p.lineStrong);
  st.setProperty("--text", p.text);
  st.setProperty("--text-dim", p.textDim);
  st.setProperty("--text-faint", p.textFaint);
  st.setProperty("--screen", rgbCss(p.screen));
  st.setProperty("--ch1", p.channels[0]);
  st.setProperty("--ch2", p.channels[1]);
  st.setProperty("--math", p.channels[2]);
  st.setProperty("--ref", p.channels[3]);
  st.setProperty("--run", p.run);
  st.setProperty("--stop", p.stop);
  st.setProperty("--warn", p.warn);
  st.setProperty("--error", p.error);
  st.setProperty("--info", p.info);
  st.setProperty("--accent", p.info);
}
