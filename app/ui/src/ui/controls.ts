// Small panel controls. Each returns its element and an update() that syncs
// it from the current settings without rebuilding DOM.

import type { Settings } from "../ipc/types";
import type { App } from "../state/app";
import { field } from "../state/fields";
import { formatScale, formatSI } from "../util/si";
import { h, icon, setAttr, setText, toggleClass } from "./dom";
import { openNumberEditor } from "./numedit";

export interface Control {
  el: HTMLElement;
  update(): void;
}

let uid = 0;
const nextId = (p: string) => `${p}-${++uid}`;

export function formatField(id: string, v: number): string {
  if (id.startsWith("vpd:") || id === "tdiv") return `${formatScale(v, id === "tdiv" ? "s" : "V")}/div`;
  if (id === "position") return `${v.toFixed(0)} %`;
  if (id === "persistence") return v < 0 ? "Infinite" : v === 0 ? "Off" : formatScale(v, "s");
  if (id === "averages" || id === "fftavg") return String(Math.round(v));
  if (id === "cutoff" || id === "calhz") return formatSI(v, "Hz", { sig: 4, trim: true });
  if (Number.isNaN(v)) return "Auto";
  if (id === "zoom-factor" || id === "ets") return `×${parseFloat(v.toPrecision(4))}`;
  if (id === "decode-value") return `0x${Math.round(v).toString(16).toUpperCase().padStart(2, "0")} (${Math.round(v)})`;
  if (id === "hbins" || id.startsWith("spibits:")) return String(Math.round(v));
  if (id.startsWith("baud:")) return formatSI(v, "Bd", { sig: 4, trim: true });
  if (id === "eyerate") return formatSI(v, "b/s", { sig: 4, trim: true });
  if (id === "mask-tx" || id === "mask-ty") return `${v.toFixed(2)} div`;
  const f = field(id);
  return formatSI(v, f?.unit ?? "", { sig: 3 });
}

/** label · [−] value [+]; double-click the value to type; wheel to step. */
export function stepper(app: App, id: string, label: string, opts: { hint?: (s: Settings) => string | null; fine?: boolean } = {}): Control {
  const f = field(id);
  if (!f) throw new Error(`unknown field ${id}`);
  const lid = nextId("lbl");
  const value = h("output", { class: "ctl-value", "aria-labelledby": lid, title: "Double-click to type a value (SI prefixes like 2.5m, 10k work)" });
  const hint = h("span", { class: "ctl-hint" });
  const dec = h("button", { class: "ctl-step", type: "button", "aria-label": `Decrease ${label}`, tabindex: "-1" }, "−");
  const inc = h("button", { class: "ctl-step", type: "button", "aria-label": `Increase ${label}`, tabindex: "-1" }, "+");
  const box = h("div", { class: "ctl-stepper", tabindex: "0", role: "spinbutton", "aria-labelledby": lid }, dec, value, inc);
  const el = h("div", { class: "ctl-row" }, h("label", { class: "ctl-label", id: lid }, label, hint), box);
  const step = (dir: number) => app.update((s) => f.step(s, dir));
  dec.addEventListener("click", () => step(-1));
  inc.addEventListener("click", () => step(1));
  box.addEventListener("wheel", (e) => {
    e.preventDefault();
    step(e.deltaY > 0 ? -1 : 1);
  }, { passive: false });
  box.addEventListener("keydown", (e) => {
    if (e.key === "ArrowUp" || e.key === "ArrowRight") step(1);
    else if (e.key === "ArrowDown" || e.key === "ArrowLeft") step(-1);
    else if (e.key === "Enter") edit();
    else return;
    e.preventDefault();
    e.stopPropagation();
  });
  const edit = () => {
    const r = value.getBoundingClientRect();
    openNumberEditor({ x: r.left, y: r.top, w: r.width, h: r.height, label, unit: f.unit, value: f.get(app.settings), commit: (v) => app.update((s) => f.set(s, v)) });
  };
  value.addEventListener("dblclick", edit);
  return {
    el,
    update() {
      const v = f.get(app.settings);
      setText(value, formatField(id, v));
      box.setAttribute("aria-valuetext", formatField(id, v));
      const t = opts.hint?.(app.settings) ?? null;
      setText(hint, t ?? "");
      toggleClass(hint, "on", !!t);
    },
  };
}

export function segmented<T extends string | number>(label: string, options: { value: T; label: string; title?: string; icon?: string }[], get: () => T, set: (v: T) => void): Control {
  const lid = nextId("seg");
  const buttons = options.map((o) =>
    h("button", { class: "seg-btn", type: "button", role: "radio", title: o.title ?? o.label, onclick: () => set(o.value) }, o.icon ? icon(o.icon, 13) : null, o.label),
  );
  const group = h("div", { class: "seg", role: "radiogroup", "aria-labelledby": lid }, ...buttons);
  const el = h("div", { class: "ctl-row" }, h("span", { class: "ctl-label", id: lid }, label), group);
  return {
    el,
    update() {
      const v = get();
      options.forEach((o, i) => {
        const b = buttons[i] as HTMLButtonElement;
        toggleClass(b, "on", o.value === v);
        setAttr(b, "aria-checked", o.value === v ? "true" : "false");
      });
    },
  };
}

export function toggle(label: string, get: () => boolean, set: (v: boolean) => void, opts: { compact?: boolean } = {}): Control {
  const sw = h("button", { class: "switch", type: "button", role: "switch", "aria-label": label, onclick: () => set(!get()) }, h("span", { class: "switch-knob" }));
  const el = opts.compact ? sw : h("div", { class: "ctl-row" }, h("span", { class: "ctl-label" }, label), sw);
  return {
    el,
    update() {
      const on = get();
      setAttr(sw, "aria-checked", on ? "true" : "false");
      toggleClass(sw, "on", on);
    },
  };
}

export function select<T extends string | number | null>(label: string, options: { value: T; label: string }[], get: () => T, set: (v: T) => void): Control {
  const lid = nextId("sel");
  const sel = h("select", { class: "ctl-select", "aria-labelledby": lid }, ...options.map((o, i) => h("option", { value: String(i) }, o.label)));
  sel.addEventListener("change", () => {
    const o = options[Number(sel.value)];
    if (o) set(o.value);
    sel.blur();
  });
  const el = h("div", { class: "ctl-row" }, h("label", { class: "ctl-label", id: lid }, label), sel);
  return {
    el,
    update() {
      const v = get();
      const i = options.findIndex((o) => o.value === v);
      const want = String(i >= 0 ? i : 0);
      if (sel.value !== want) sel.value = want;
    },
  };
}

/** Group several controls so the parent can update them together. */
export function group(cls: string, controls: Control[], extra: Node[] = []): Control {
  const el = h("div", { class: cls }, ...controls.map((c) => c.el), ...extra);
  return { el, update: () => controls.forEach((c) => c.update()) };
}
