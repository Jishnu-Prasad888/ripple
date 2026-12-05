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
  chrome: "#0d1116",
  raised: "#141a21",
  sunken: "#090c10",
  line: "#1e262f",
  lineStrong: "#2b3540",
  text: "#d6dde4",
  textDim: "#8593a0",
  textFaint: "#55616d",
  screen: [0.027, 0.039, 0.051],
  grid: [0.62, 0.7, 0.78],
  gridAlpha: 0.075,
  tickAlpha: 0.32,
  axisAlpha: 0.22,
  channels: ["#f4d23c", "#33d6e6", "#e35ce9", "#9aa4ae"],
  run: "#3fdc8a",
  stop: "#f2575a",
  warn: "#f5a524",
  error: "#ff5f61",
  info: "#7ab7ff",
  cursor: "#e8edf2",
  glow: 0.22,
  additive: true,
};

export const LIGHT: Palette = {
  name: "light",
  chrome: "#eef1f4",
  raised: "#ffffff",
  sunken: "#e3e7ec",
  line: "#d5dbe1",
  lineStrong: "#bcc5ce",
  text: "#1b232b",
  textDim: "#56636f",
  textFaint: "#8b96a1",
  screen: [1, 1, 1],
  grid: [0.15, 0.22, 0.3],
  gridAlpha: 0.1,
  tickAlpha: 0.38,
  axisAlpha: 0.3,
  channels: ["#b38600", "#0a8ea1", "#b02aa8", "#6d7782"],
  run: "#16a35a",
  stop: "#d23a3d",
  warn: "#c27803",
  error: "#d23a3d",
  info: "#2f6fd0",
  cursor: "#1b232b",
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
}
