// Inline editor for typing an exact number (accepts SI suffixes: 2.5m, 10k).

import { formatSI, parseSI } from "../util/si";
import { h } from "./dom";

export interface EditRequest {
  /** Viewport (CSS px) rectangle to cover. */
  x: number;
  y: number;
  w: number;
  h: number;
  label: string;
  unit: string;
  value: number;
  commit: (v: number) => void;
}

let current: HTMLElement | null = null;

export function closeNumberEditor(): void {
  current?.remove();
  current = null;
}

export function openNumberEditor(req: EditRequest): void {
  closeNumberEditor();
  const input = h("input", {
    class: "numedit-input",
    type: "text",
    spellcheck: "false",
    autocomplete: "off",
    "aria-label": `${req.label} (accepts SI prefixes like 2.5m or 10k)`,
  });
  input.value = req.unit === "%" ? String(+req.value.toFixed(2)) : formatSI(req.value, "", { sig: 4, trim: true }).replace("−", "-");
  const hint = h("span", { class: "numedit-hint" }, req.unit ? `${req.label} · ${req.unit}` : req.label);
  const box = h("div", { class: "numedit", role: "dialog" }, hint, input);
  const w = Math.max(150, req.w + 24);
  box.style.left = `${Math.max(4, Math.min(window.innerWidth - w - 4, req.x + req.w / 2 - w / 2))}px`;
  box.style.top = `${Math.max(4, Math.min(window.innerHeight - 60, req.y - 22))}px`;
  box.style.width = `${w}px`;
  let done = false;
  const finish = (ok: boolean, fromBlur = false) => {
    if (done) return;
    done = true;
    if (ok) {
      const v = parseSI(input.value);
      if (v !== null) req.commit(v);
      else if (!fromBlur) {
        box.classList.add("invalid");
        done = false;
        input.focus();
        return;
      }
    }
    closeNumberEditor();
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(true);
    else if (e.key === "Escape") finish(false);
  });
  input.addEventListener("input", () => box.classList.remove("invalid"));
  input.addEventListener("blur", () => finish(true, true));
  document.body.append(box);
  current = box;
  input.focus();
  input.select();
}
