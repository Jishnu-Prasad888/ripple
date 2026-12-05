// Tiny DOM helpers: no virtual DOM, components update their own nodes.

type Child = Node | string | null | undefined | false;
type Attrs = Record<string, string | number | boolean | EventListener | null | undefined>;

export function h<K extends keyof HTMLElementTagNameMap>(tag: K, attrs: Attrs = {}, ...children: (Child | Child[])[]): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === null || v === undefined || v === false) continue;
    if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2).toLowerCase(), v as EventListener);
    else if (k === "class") el.className = String(v);
    else if (v === true) el.setAttribute(k, "");
    else el.setAttribute(k, String(v));
  }
  for (const c of children.flat()) {
    if (c === null || c === undefined || c === false) continue;
    el.append(typeof c === "string" ? document.createTextNode(c) : c);
  }
  return el;
}

/** Set text only when it changed (avoids layout churn on 10 Hz status updates). */
export function setText(el: Element, text: string): void {
  if (el.textContent !== text) el.textContent = text;
}

export function toggleClass(el: Element, cls: string, on: boolean): void {
  if (el.classList.contains(cls) !== on) el.classList.toggle(cls, on);
}

export function setAttr(el: Element, name: string, value: string | null): void {
  if (value === null) {
    if (el.hasAttribute(name)) el.removeAttribute(name);
  } else if (el.getAttribute(name) !== value) el.setAttribute(name, value);
}

/** Inline SVG icon from a path list (24×24 viewBox, stroked). */
export function icon(paths: string, size = 16): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.7");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  for (const d of paths.split("|")) {
    const p = document.createElementNS(ns, "path");
    p.setAttribute("d", d);
    svg.append(p);
  }
  return svg;
}

export const ICONS = {
  play: "M7 5l12 7-12 7z",
  stop: "M6 6h12v12H6z",
  pause: "M8 5v14|M16 5v14",
  single: "M5 12h3l2-6 4 12 2-6h3",
  camera: "M4 8h3l2-3h6l2 3h3v11H4z|M12 17a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7z",
  save: "M5 4h11l3 3v13H5z|M8 4v5h7V4|M8 20v-6h8v6",
  open: "M3 7h6l2 2h10v10H3z",
  panel: "M4 5h16v14H4z|M15 5v14",
  search: "M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14z|M20 20l-4-4",
  chevron: "M9 6l6 6-6 6",
  close: "M6 6l12 12|M18 6L6 18",
  auto: "M4 17l4-8 4 5 3-4 5 7|M4 4v3|M2.5 5.5h3",
  keyboard: "M3 7h18v10H3z|M7 11h.01|M11 11h.01|M15 11h.01|M8 14h8",
  folder: "M3 6h6l2 2h10v11H3z",
  wand: "M5 19L17 7|M15 5l1-2 1 2 2 1-2 1-1 2-1-2-2-1z",
  file: "M6 3h8l4 4v14H6z|M14 3v4h4",
  history: "M3 12a9 9 0 1 0 3-6.7|M3 4v4h4|M12 8v4l3 2",
  rec: "M12 17a5 5 0 1 0 0-10 5 5 0 0 0 0 10z",
  layers: "M12 4l9 5-9 5-9-5z|M3 14l9 5 9-5",
  bode: "M3 4v16h18|M6 8h6c3 0 4 3 5 5s2 4 4 4",
  jitter: "M3 20h18|M6 20v-4|M9 20v-9|M12 20V6|M15 20v-8|M18 20v-3",
  trend: "M3 4v16h18|M6 15l4-4 3 3 6-7",
  waterfall: "M3 5h18|M3 9h18|M3 13h18|M3 17h18|M8 3v18|M15 3v18",
  vector: "M5 19L19 5|M4 15h5v5H4z|M15 4h5v5h-5z",
  zoom: "M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14z|M20 20l-4-4|M8 11h6|M11 8v6",
  sigma: "M17 5H7l6 7-6 7h10",
  rising: "M3 18h7V6h11",
  falling: "M3 6h7v12h11",
  vertical: "M12 3v18|M8.5 6.5L12 3l3.5 3.5|M8.5 17.5L12 21l3.5-3.5",
  horizontal: "M3 12h18|M6.5 8.5L3 12l3.5 3.5|M17.5 8.5L21 12l-3.5 3.5",
  trigger: "M3 18h7V6h11|M7.5 11.5L10 9l2.5 2.5",
  measure: "M3 16L16 3l5 5L8 21z|M7.5 11.5l2 2|M10.5 8.5l2 2|M13.5 5.5l2 2",
  display: "M3 4h18v13H3z|M8 21h8|M12 17v4",
  analysis: "M4 20h16|M6.5 20v-5|M10.5 20V7|M14.5 20v-9|M18.5 20v-3",
  decode: "M8 6l-5 6 5 6|M16 6l5 6-5 6|M13.5 4l-3 16",
  tools: "M14.7 6.3a4 4 0 0 0 5 5L11 20a2.1 2.1 0 0 1-3-3z|M14.7 6.3L17 4l3 3-2.3 2.3",
};
