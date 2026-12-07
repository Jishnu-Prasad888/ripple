import { describe, expect, it } from "vitest";
import { defaultSettings } from "../ipc/defaults";
import { changedSettings, changeLabel, resetPath } from "./changes";

describe("changed settings", () => {
  it("lists nothing for the defaults", () => {
    expect(changedSettings(defaultSettings(), defaultSettings())).toEqual([]);
  });

  it("lists changed leaves with readable labels", () => {
    const s = defaultSettings();
    s.channels[1].voltsPerDiv = 0.2;
    s.trigger.level = 1.5;
    s.measurements = [];
    const c = changedSettings(s, defaultSettings());
    expect(c.map((x) => x.path)).toEqual(["channels.1.voltsPerDiv", "trigger.level", "measurements"]);
    expect(c[0]?.label).toBe("CH2 · volts per div");
    expect(c[0]?.value).toBe("0.2");
    expect(c[2]?.value).toBe("0 items");
  });

  it("skips window-only fields and gate times", () => {
    const s = defaultSettings();
    s.display.columns = 1234;
    s.theme = "light";
    s.measureGate.t0 = 5;
    expect(changedSettings(s, defaultSettings())).toEqual([]);
  });

  it("resets one path from the defaults", () => {
    const s = defaultSettings();
    s.channels[0].offset = 3;
    s.channels[0].probe = 10;
    resetPath(s, defaultSettings(), "channels.0.offset");
    expect(s.channels[0].offset).toBe(defaultSettings().channels[0].offset);
    expect(s.channels[0].probe).toBe(10);
  });

  it("labels top-level fields", () => {
    expect(changeLabel("measureStats")).toBe("Measurements · statistics");
    expect(changeLabel("measureTable.2")).toBe("Measurement table · Math");
    expect(changeLabel("decoders.1.uart.baud")).toBe("Decoder lane 2 · uart · baud");
  });
});
