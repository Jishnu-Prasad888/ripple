import { describe, expect, it } from "vitest";
import type { Backend } from "../ipc/backend";
import { App } from "../state/app";
import { buildActions, KEY_BINDINGS, type UiHooks } from "./actions";
import { formatField } from "./controls";
import { rowSearchText } from "./decodetable";

const noop = () => {};
const hooks = new Proxy({}, { get: () => noop }) as unknown as UiHooks;

describe("shortcuts", () => {
  const app = new App({} as Backend);
  const actions = buildActions(app, hooks);
  const ids = new Set(actions.map((a) => a.id));

  it("binds every key to an existing action and lists it on that action", () => {
    for (const [key, id] of Object.entries(KEY_BINDINGS)) {
      expect(ids.has(id), `${key} → ${id}`).toBe(true);
      const a = actions.find((x) => x.id === id)!;
      expect(a.keys?.length, `${id} shows its key`).toBeGreaterThan(0);
    }
  });

  it("gives every v2 feature a key and no key two actions", () => {
    for (const id of ["zoom", "zoom-in", "zoom-out", "lane1", "lane2", "decode-table", "trig-type", "histogram", "eye", "mask", "mask-reset", "ets", "bode", "probe-comp", "cal-output", "logger", "logger-toggle", "setup-save", "setups", "export-svg"]) {
      expect(Object.values(KEY_BINDINGS), id).toContain(id);
    }
    const shown = actions.flatMap((a) => (a.keys ?? []).map((k) => k.toLowerCase()));
    expect(new Set(shown).size).toBe(shown.length);
    expect(new Set(actions.map((a) => a.id)).size).toBe(actions.length);
  });

  it("cycles the trigger type through all six", () => {
    const seen = new Set<string>();
    const a = actions.find((x) => x.id === "trig-type")!;
    for (let i = 0; i < 6; i++) {
      a.run();
      seen.add(app.settings.trigger.type);
    }
    expect(seen.size).toBe(6);
  });

  it("magnifying from the keyboard turns the zoom window on", () => {
    actions.find((x) => x.id === "zoom-in")!.run();
    expect(app.settings.display.zoom.enabled).toBe(true);
    expect(app.settings.display.zoom.factor).toBe(20);
  });
});

describe("panel value formatting", () => {
  it("formats the v2 fields", () => {
    expect(formatField("zoom-factor", 20)).toBe("×20");
    expect(formatField("ets", 10)).toBe("×10");
    expect(formatField("decode-value", 0x41)).toBe("0x41 (65)");
    expect(formatField("eyerate", NaN)).toBe("Auto");
    expect(formatField("thr:0:1", NaN)).toBe("Auto");
    expect(formatField("baud:0", 115200)).toBe("115.2 kBd");
    expect(formatField("mask-ty", 0.4)).toBe("0.40 div");
    expect(formatField("hbins", 256)).toBe("256");
  });
});

describe("decoded data search", () => {
  it("matches a value in any format, the item name and errors", () => {
    const t = rowSearchText({ t0: 0, t1: 1, code: 1, value: 0x41 }, 8);
    expect(t).toContain("0x41");
    expect(t).toContain("65");
    expect(t).toContain("'a'");
    expect(t).toContain("framing error");
    expect(t).toContain("error");
    expect(rowSearchText({ t0: 0, t1: 1, code: 15, value: 0 }, 8)).toContain("ack");
  });
});
