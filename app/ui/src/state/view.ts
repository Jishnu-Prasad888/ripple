// UI-only state shared by the renderer, interaction and panels.

import type { MeasureChannel } from "../ipc/types";

export type CursorMode = "off" | "time" | "volt" | "track";

export interface CursorState {
  mode: CursorMode;
  /** Time cursors, seconds relative to the trigger. */
  t: [number, number];
  /** Voltage cursors, volts on `channel`. */
  v: [number, number];
  /** Channel the voltage / tracking cursors refer to. */
  channel: MeasureChannel;
}

export interface RefInfo {
  /** Channel copied into the slot. */
  channel: MeasureChannel;
  /** Scale at the time of the copy, used to draw it. */
  voltsPerDiv: number;
  offset: number;
  label: string;
}

export interface ViewState {
  /** Channel for Shift+wheel, ↑/↓ and vertical drags. */
  selected: MeasureChannel;
  cursors: CursorState;
  overlay: boolean;
  panelOpen: boolean;
  collapsed: Record<string, boolean>;
  /** Page shown in the control panel (see ui/panel.ts PANEL_TABS). */
  panelTab: string;
  /** Search hit times (s from trigger) to mark on the plot, and the current one. */
  searchMarks: number[];
  searchCurrent: number;
  refs: (RefInfo | null)[];
  /** Live drag feedback (draw a level line while dragging the trigger marker). */
  dragging: null | "trigger-level" | "trigger-pos" | "offset" | "delay" | "cursor" | "zoom-move" | "zoom-edge";
}

export const CURSOR_ORDER: CursorMode[] = ["off", "time", "volt", "track"];
