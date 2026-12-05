// Floating, non-blocking panels (save, captures, calibration, shortcuts) and toasts.

import type { App, Toast } from "../state/app";
import { h, icon, ICONS } from "./dom";

const open = new Set<Sheet>();

export class Sheet {
  readonly el: HTMLElement;
  readonly body: HTMLElement;
  private restoreFocus: HTMLElement | null = null;

  constructor(
    title: string,
    private opts: { cls?: string; onClose?: () => void; modalish?: boolean } = {},
  ) {
    const close = h("button", { class: "icon-btn sheet-close", type: "button", "aria-label": "Close" }, icon(ICONS.close, 14));
    close.addEventListener("click", () => this.close());
    this.body = h("div", { class: "sheet-body" });
    this.el = h(
      "div",
      { class: `sheet ${opts.cls ?? ""}`, role: "dialog", "aria-label": title, hidden: true },
      h("div", { class: "sheet-head" }, h("h2", { class: "sheet-title" }, title), close),
      this.body,
    );
    document.body.append(this.el);
  }

  get isOpen(): boolean {
    return open.has(this);
  }

  show(): void {
    if (this.isOpen) return;
    this.restoreFocus = document.activeElement as HTMLElement | null;
    open.add(this);
    this.el.hidden = false;
    // Next frame so the transition runs.
    requestAnimationFrame(() => this.el.classList.add("open"));
    const first = this.el.querySelector<HTMLElement>("[autofocus], input, textarea, select, button:not(.sheet-close)");
    first?.focus();
  }

  close(): void {
    if (!this.isOpen) return;
    open.delete(this);
    this.el.classList.remove("open");
    setTimeout(() => {
      if (!this.isOpen) this.el.hidden = true;
    }, 140);
    this.opts.onClose?.();
    this.restoreFocus?.focus?.();
  }
}

/** Close the most recently opened sheet. Returns false if none was open. */
export function closeTopSheet(): boolean {
  const all = [...open];
  const top = all[all.length - 1];
  if (!top) return false;
  top.close();
  return true;
}

export function installToasts(app: App): void {
  const host = h("div", { class: "toasts", role: "status", "aria-live": "polite" });
  document.body.append(host);
  app.onToast((t: Toast) => {
    const el = h("div", { class: `toast toast-${t.level}` }, t.text);
    host.append(el);
    requestAnimationFrame(() => el.classList.add("in"));
    setTimeout(() => {
      el.classList.remove("in");
      setTimeout(() => el.remove(), 160);
    }, t.level === "error" ? 6000 : 3200);
    while (host.children.length > 4) host.firstElementChild?.remove();
  });
}
