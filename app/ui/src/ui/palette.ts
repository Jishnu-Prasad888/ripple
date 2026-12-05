// Ctrl+K command palette with fuzzy search over every action.

import { fuzzyFilter } from "../util/fuzzy";
import type { Action } from "./actions";
import { h } from "./dom";
import { Sheet } from "./sheet";

export class CommandPalette {
  private sheet: Sheet;
  private input: HTMLInputElement;
  private list: HTMLElement;
  private results: Action[] = [];
  private index = 0;

  constructor(
    private actions: Action[],
    /** Entries that change at run time (saved setups). */
    private extra: () => Action[] = () => [],
  ) {
    this.sheet = new Sheet("Command palette", { cls: "palette" });
    this.input = h("input", {
      class: "palette-input",
      type: "text",
      placeholder: "Type a command…",
      spellcheck: "false",
      autocomplete: "off",
      role: "combobox",
      "aria-expanded": "true",
      "aria-controls": "palette-list",
    });
    this.list = h("ul", { class: "palette-list", id: "palette-list", role: "listbox" });
    this.sheet.body.append(this.input, this.list);
    this.input.addEventListener("input", () => {
      this.index = 0;
      this.render();
    });
    this.input.addEventListener("keydown", (e) => {
      if (e.key === "ArrowDown" || (e.key === "n" && e.ctrlKey)) this.move(1);
      else if (e.key === "ArrowUp" || (e.key === "p" && e.ctrlKey)) this.move(-1);
      else if (e.key === "Enter") this.runAt(this.index);
      else if (e.key === "Escape") this.close();
      else if (e.key === "k" && e.ctrlKey) this.close();
      else return;
      e.preventDefault();
      e.stopPropagation();
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  open(): void {
    this.input.value = "";
    this.index = 0;
    this.render();
    this.sheet.show();
    this.input.focus();
  }

  close(): void {
    this.sheet.close();
  }

  private move(d: number): void {
    if (!this.results.length) return;
    this.index = (this.index + d + this.results.length) % this.results.length;
    this.highlight();
  }

  private runAt(i: number): void {
    const a = this.results[i];
    if (!a) return;
    this.close();
    // After the palette is gone, so focus and shortcuts behave normally.
    requestAnimationFrame(() => a.run());
  }

  private render(): void {
    const q = this.input.value;
    const avail = [...this.actions, ...this.extra()].filter((a) => !a.enabled || a.enabled());
    const ranked = fuzzyFilter(q, avail, (a) => `${a.title} ${a.group}`).slice(0, 60);
    this.results = ranked.map((r) => r.item);
    this.list.replaceChildren(
      ...ranked.map(({ item, match }, i) => {
        const title = h("span", { class: "pal-title" });
        // Highlight matched characters within the title.
        const pos = new Set(match.positions);
        let run = "";
        let hl = false;
        const flush = () => {
          if (!run) return;
          title.append(hl ? h("mark", {}, run) : document.createTextNode(run));
          run = "";
        };
        for (let k = 0; k < item.title.length; k++) {
          const on = pos.has(k);
          if (on !== hl) {
            flush();
            hl = on;
          }
          run += item.title[k];
        }
        flush();
        const li = h(
          "li",
          { class: "pal-item", role: "option", id: `pal-${i}` },
          title,
          h("span", { class: "pal-group" }, item.group),
          item.keys ? h("span", { class: "pal-keys" }, ...item.keys.slice(0, 1).map((k) => h("kbd", {}, k))) : null,
        );
        li.addEventListener("mousemove", () => {
          if (this.index !== i) {
            this.index = i;
            this.highlight();
          }
        });
        li.addEventListener("click", () => this.runAt(i));
        return li;
      }),
    );
    if (!ranked.length) this.list.append(h("li", { class: "pal-none" }, "No matching command"));
    this.highlight();
  }

  private highlight(): void {
    const items = this.list.querySelectorAll(".pal-item");
    items.forEach((el, i) => {
      const on = i === this.index;
      el.classList.toggle("on", on);
      el.setAttribute("aria-selected", on ? "true" : "false");
      if (on) (el as HTMLElement).scrollIntoView({ block: "nearest" });
    });
    this.input.setAttribute("aria-activedescendant", `pal-${this.index}`);
  }
}

export class ShortcutSheet {
  private sheet: Sheet;

  constructor(actions: Action[]) {
    this.sheet = new Sheet("Keyboard and mouse", { cls: "help" });
    const groups = new Map<string, Action[]>();
    for (const a of actions) {
      if (!a.keys) continue;
      const list = groups.get(a.group) ?? [];
      list.push(a);
      groups.set(a.group, list);
    }
    const cols = h("div", { class: "help-cols" });
    for (const [g, list] of groups) {
      cols.append(
        h(
          "section",
          { class: "help-group" },
          h("h3", {}, g),
          h("dl", {}, ...list.flatMap((a) => [h("dt", {}, ...(a.keys ?? []).map((k) => h("kbd", {}, k))), h("dd", {}, a.title)])),
        ),
      );
    }
    cols.append(
      h(
        "section",
        { class: "help-group" },
        h("h3", {}, "Mouse"),
        h(
          "dl",
          {},
          ...[
            ["Wheel", "Time/div (over the zoom view: zoom factor)"],
            ["Shift + wheel", "V/div of the selected channel"],
            ["Drag up / down", "Move the selected channel"],
            ["Drag left / right", "Move the delay (in the zoom view: the zoom centre)"],
            ["Drag the zoom region", "Move it; drag its edges to resize"],
            ["Drag T marker", "Trigger level (right edge) or position (top)"],
            ["Drag 1 / 2 marker", "Move that channel"],
            ["Double-click a value", "Type an exact number (2.5m, 10k)"],
            ["Wheel on a readout", "Step that value"],
          ].flatMap(([k, v]) => [h("dt", {}, h("kbd", {}, k as string)), h("dd", {}, v as string)]),
        ),
      ),
    );
    this.sheet.body.append(cols);
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  open(): void {
    if (this.sheet.isOpen) this.sheet.close();
    else this.sheet.show();
  }
}
