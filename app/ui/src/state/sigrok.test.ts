import { describe, expect, it } from "vitest";
import type { Backend } from "../ipc/backend";
import { defaultDecoder, withDefaults } from "../ipc/defaults";
import type { SigrokDecoded, SigrokDecoderInfo, SigrokStatus } from "../ipc/types";
import { defaultChannels, laneRow, logicDecoders, MIN_INTERVAL_MS, parseOption, SigrokStore, stackable } from "./sigrok";

const info = (id: string, inputs: string[], outputs: string[], channels = 1): SigrokDecoderInfo => ({
  id,
  name: id,
  longname: id,
  desc: "",
  inputs,
  outputs,
  channels: Array.from({ length: channels }, (_, i) => ({ id: `c${i}`, name: `C${i}`, desc: "" })),
  optionalChannels: [],
  options: [],
  rows: [{ id: "data", desc: "Data" }],
});

const UART = info("uart", ["logic"], ["uart"]);
const MIDI = info("midi", ["uart"], []);
const PAR = info("parallel", ["logic"], ["parallel"], 8);

describe("sigrok helpers", () => {
  it("offers logic decoders that fit two channels, and what stacks on them", () => {
    expect(logicDecoders([UART, MIDI, PAR]).map((d) => d.id)).toEqual(["uart"]);
    expect(stackable([UART, MIDI, PAR], UART).map((d) => d.id)).toEqual(["midi"]);
    expect(stackable([UART, MIDI], MIDI)).toEqual([]);
  });

  it("parses option text to the default's type", () => {
    expect(parseOption("115200", 9600)).toBe(115200);
    expect(parseOption("2.5", 1.5)).toBe(2.5);
    expect(parseOption("x", 9600)).toBeNull();
    expect(parseOption("", 9600)).toBeNull();
    expect(parseOption("even", "none")).toBe("even");
  });

  it("keeps channel and option maps through withDefaults", () => {
    const s = withDefaults({ decoders: [{ kind: "sigrok", sigrok: { decoder: "uart", channels: { rx: 1 }, options: { baudrate: 9600, format: "ascii" } } }, {}] });
    expect(s.decoders[0].sigrok.channels).toEqual({ rx: 1 });
    expect(s.decoders[0].sigrok.options).toEqual({ baudrate: 9600, format: "ascii" });
    expect(s.decoders[1].sigrok.options).toEqual({});
    // Fixed-shape objects still merge key by key.
    expect(s.decoders[0].uart.baud).toBe(115200);
  });

  it("maps required channels to CH1 then CH2", () => {
    expect(defaultChannels(info("i2c", ["logic"], ["i2c"], 2))).toEqual({ c0: 0, c1: 1 });
  });

  it("shows the chosen row, else the stacked decoder's first row", () => {
    const r: SigrokDecoded = {
      seq: 1,
      rows: [
        { decoder: 0, id: "bits", desc: "Bits" },
        { decoder: 0, id: "data", desc: "Data" },
        { decoder: 1, id: "cmd", desc: "Commands" },
      ],
      items: [],
      truncated: false,
    };
    const s = { ...defaultDecoder().sigrok, decoder: "uart" };
    expect(laneRow(r, s)).toBe(0);
    expect(laneRow(r, { ...s, row: "0:data" })).toBe(1);
    expect(laneRow(r, { ...s, stack: "midi" })).toBe(2);
    expect(laneRow(r, { ...s, row: "0:gone" })).toBe(0);
  });
});

describe("sigrok store", () => {
  function fake(status: SigrokStatus) {
    const calls: number[] = [];
    let resolve: (r: SigrokDecoded) => void = () => {};
    const backend = {
      sigrokStatus: async () => status,
      sigrokDecode: (lane: 0 | 1) => {
        calls.push(lane);
        return new Promise<SigrokDecoded>((r) => (resolve = r));
      },
    } as unknown as Backend;
    return { backend, calls, finish: (r: SigrokDecoded) => resolve(r) };
  }
  const flush = () => new Promise((r) => setTimeout(r, 0));

  it("decodes once per record and settings, one request at a time", async () => {
    const f = fake({ available: true, version: "0.5.3", error: null, decoders: [UART] });
    let changes = 0;
    const store = new SigrokStore(f.backend, () => changes++);
    const lane = { ...defaultDecoder(), enabled: true, kind: "sigrok" as const };
    lane.sigrok.decoder = "uart";
    const decs = [lane, defaultDecoder()];
    store.tick(decs, 1, 0);
    await flush();
    expect(store.status?.available).toBe(true);
    store.tick(decs, 1, 1000);
    expect(f.calls).toEqual([0]);
    // Busy: a new record waits for the first decode.
    store.tick(decs, 2, 2000);
    expect(f.calls).toEqual([0]);
    f.finish({ seq: 1, rows: [], items: [], truncated: false });
    await flush();
    expect(store.lanes[0].result?.seq).toBe(1);
    // Same record and settings: nothing to do; a new record decodes again,
    // but not sooner than MIN_INTERVAL_MS after the last start.
    store.tick(decs, 1, 3000);
    store.tick(decs, 2, 1000 + MIN_INTERVAL_MS / 2);
    expect(f.calls).toEqual([0]);
    store.tick(decs, 2, 3000);
    expect(f.calls).toEqual([0, 0]);
    expect(changes).toBeGreaterThan(0);
  });

  it("does nothing without the library", async () => {
    const f = fake({ available: false, version: null, error: "not installed", decoders: [] });
    const store = new SigrokStore(f.backend, () => {});
    const lane = { ...defaultDecoder(), enabled: true, kind: "sigrok" as const };
    lane.sigrok.decoder = "uart";
    store.tick([lane, defaultDecoder()], 1, 0);
    await flush();
    store.tick([lane, defaultDecoder()], 2, 1000);
    expect(f.calls).toEqual([]);
    expect(store.status?.error).toBe("not installed");
  });
});
