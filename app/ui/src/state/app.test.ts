import { describe, expect, it, vi } from "vitest";
import type { Backend } from "../ipc/backend";
import { cloneSettings } from "../ipc/defaults";
import type { Settings } from "../ipc/types";
import { App } from "./app";
import { field } from "./fields";

/** A backend whose apply_settings calls resolve only when the test says so. */
function fakeBackend() {
  const calls: { settings: Settings; resolve: (s: Settings) => void }[] = [];
  const b = {
    kind: "mock",
    applySettings: (settings: Settings) => new Promise<Settings>((resolve) => calls.push({ settings, resolve })),
  } as unknown as Backend;
  return { b, calls };
}

const tick = () => new Promise((r) => setTimeout(r, 0));

describe("App start-up", () => {
  it("never overwrites the saved settings with defaults before they load", async () => {
    // start() styles the page; any DOM call is a no-op here.
    const noop: unknown = new Proxy(() => noop, { get: () => noop, apply: () => noop });
    vi.stubGlobal("document", noop);
    vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => {} });
    let release: (s: Settings) => void = () => {};
    const applied: Settings[] = [];
    const saved = cloneSettings(new App({} as Backend).settings);
    saved.display.zoom.enabled = true;
    saved.channels[0].voltsPerDiv = 0.05;
    const b = {
      kind: "mock",
      getSettings: () => new Promise<Settings>((r) => (release = r)),
      applySettings: async (s: Settings) => (applied.push(cloneSettings(s)), s),
      subscribe: async () => {},
    } as unknown as Backend;
    const app = new App(b);
    app.holdSends();
    app.setColumns(1234); // the plot is measured before start() is even called
    await tick();
    expect(applied).toHaveLength(0);
    const started = app.start();
    app.setColumns(1234);
    await tick();
    expect(applied).toHaveLength(0);
    release(saved);
    await started;
    await tick();
    expect(applied.length).toBeGreaterThan(0);
    const last = applied[applied.length - 1]!;
    expect(last.display.zoom.enabled).toBe(true);
    expect(last.channels[0].voltsPerDiv).toBe(0.05);
    expect(last.display.columns).toBe(1234);
    vi.unstubAllGlobals();
  });
});

describe("App settings round-trip", () => {
  it("applies optimistically and adopts the normalised result", async () => {
    const { b, calls } = fakeBackend();
    const app = new App(b);
    app.update((s) => (s.channels[0].voltsPerDiv = 0.3));
    expect(app.settings.channels[0].voltsPerDiv).toBe(0.3); // visible at once
    await tick();
    expect(calls).toHaveLength(1);
    const norm = cloneSettings(calls[0]!.settings);
    norm.channels[0].voltsPerDiv = 0.2; // backend snaps
    calls[0]!.resolve(norm);
    await tick();
    expect(app.settings.channels[0].voltsPerDiv).toBe(0.2);
  });

  it("coalesces changes while a request is in flight and ignores stale results", async () => {
    const { b, calls } = fakeBackend();
    const app = new App(b);
    app.update((s) => (s.timebase.secPerDiv = 1e-3));
    await tick();
    app.update((s) => (s.timebase.secPerDiv = 2e-3));
    app.update((s) => (s.timebase.secPerDiv = 5e-3));
    await tick();
    expect(calls).toHaveLength(1); // one in flight
    calls[0]!.resolve(cloneSettings(calls[0]!.settings)); // stale (1 ms)
    await tick();
    expect(app.settings.timebase.secPerDiv).toBe(5e-3); // local edit wins
    expect(calls).toHaveLength(2); // the latest state is sent next
    expect(calls[1]!.settings.timebase.secPerDiv).toBe(5e-3);
    calls[1]!.resolve(cloneSettings(calls[1]!.settings));
    await tick();
    expect(app.settings.timebase.secPerDiv).toBe(5e-3);
  });

  it("steps fields along 1-2-5 and clamps by probe", () => {
    const { b } = fakeBackend();
    const app = new App(b);
    const vpd = field("vpd:0")!;
    app.settings.channels[0].voltsPerDiv = 10;
    vpd.step(app.settings, 1);
    expect(app.settings.channels[0].voltsPerDiv).toBe(10);
    app.settings.channels[0].probe = 10;
    vpd.step(app.settings, 1);
    expect(app.settings.channels[0].voltsPerDiv).toBe(20);
    const pers = field("persistence")!;
    app.settings.display.persistence = 10;
    pers.step(app.settings, 1);
    expect(app.settings.display.persistence).toBe(-1);
    pers.step(app.settings, -1);
    expect(app.settings.display.persistence).toBe(10);
  });
});

describe("App undo/redo", () => {
  it("undoes and redoes settings changes, coalescing bursts", () => {
    const { b } = fakeBackend();
    let now = 0;
    const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
    const app = new App(b);
    const v0 = app.settings.channels[0].voltsPerDiv;
    app.update((s) => (s.channels[0].voltsPerDiv = 0.5));
    now += 100; // same burst (a wheel spin)
    app.update((s) => (s.channels[0].voltsPerDiv = 0.2));
    now += 2000;
    app.update((s) => (s.trigger.level = 1));
    app.setColumns(777); // layout, not history
    expect(app.undo()).toBe(true);
    expect(app.settings.trigger.level).not.toBe(1);
    expect(app.settings.channels[0].voltsPerDiv).toBe(0.2);
    expect(app.settings.display.columns).toBe(777);
    expect(app.undo()).toBe(true);
    expect(app.settings.channels[0].voltsPerDiv).toBe(v0);
    expect(app.undo()).toBe(false);
    expect(app.redo()).toBe(true);
    expect(app.settings.channels[0].voltsPerDiv).toBe(0.2);
    now += 2000;
    app.update((s) => (s.trigger.position = 0.2)); // a new change drops the redo branch
    expect(app.canRedo).toBe(false);
    clock.mockRestore();
  });
});
