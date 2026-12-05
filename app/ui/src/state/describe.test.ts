import { describe, expect, it } from "vitest";
import { defaultSettings, withDefaults } from "../ipc/defaults";
import { Ann } from "../ipc/types";
import { formatSI, parseSI } from "../util/si";
import { annotationStyle, annotationTexts, formatValue, rangeSI, triggerModeText, triggerSummary } from "./describe";

describe("settings defaults", () => {
  it("match the v2 contract", () => {
    const s = defaultSettings();
    expect(s.trigger.type).toBe("edge");
    expect(s.trigger.reject).toBe("none");
    expect(s.acquisition.etsFactor).toBe(10);
    expect(s.display.zoom).toEqual({ enabled: false, center: 0, factor: 10 });
    expect(s.decoders).toHaveLength(2);
    expect(s.decoders[0].spi.gap).toBe(10e-6);
    expect(s.decoders[0].threshold).toEqual([null, null]);
    expect(s.analysis.histogram.bins).toBeGreaterThanOrEqual(16);
    expect(s.analysis.eye.bitRate).toBeNull();
  });

  it("fill every v2 field when a v1 engine sends v1 settings", () => {
    const v1 = defaultSettings() as unknown as Record<string, unknown>;
    delete v1.decoders;
    delete v1.analysis;
    const trig = v1.trigger as Record<string, unknown>;
    for (const k of ["type", "reject", "pulse", "runt", "timeout", "slope", "decode"]) delete trig[k];
    trig.level = 1.25;
    delete (v1.display as Record<string, unknown>).zoom;
    delete (v1.acquisition as Record<string, unknown>).etsFactor;
    const s = withDefaults(v1);
    expect(s.trigger.level).toBe(1.25);
    expect(s.trigger.type).toBe("edge");
    expect(s.trigger.pulse.condition).toBe("lt");
    expect(s.display.zoom.factor).toBe(10);
    expect(s.acquisition.etsFactor).toBe(10);
    expect(s.decoders[1].kind).toBe("uart");
    expect(s.analysis.mask.reference).toBe(0);
  });

  it("keep engine values, nulls and arrays", () => {
    const e = defaultSettings();
    e.acquisition.sampleRate = 1e6;
    e.decoders[1].threshold = [1.5, null];
    e.analysis.eye.bitRate = 9600;
    e.measurements = [{ kind: "thd", channel: 0 }];
    const s = withDefaults(JSON.parse(JSON.stringify(e)));
    expect(s.acquisition.sampleRate).toBe(1e6);
    expect(s.acquisition.memoryDepth).toBeNull();
    expect(s.decoders[1].threshold).toEqual([1.5, null]);
    expect(s.analysis.eye.bitRate).toBe(9600);
    expect(s.measurements).toEqual([{ kind: "thd", channel: 0 }]);
    expect(withDefaults(null).trigger.type).toBe("edge");
  });
});

describe("trigger summary", () => {
  it("summarises each type compactly", () => {
    const s = defaultSettings();
    expect(triggerSummary(s)).toBe("CH1 rising 0.00 V");
    s.trigger.type = "pulse";
    s.trigger.pulse.t1 = 2e-6;
    expect(triggerSummary(s)).toBe("CH1 pulse < 2.00 µs");
    s.trigger.pulse.condition = "within";
    s.trigger.pulse.t1 = 1e-6;
    s.trigger.pulse.polarity = "negative";
    expect(triggerSummary(s)).toBe("CH1 −pulse 1.00–2.00 µs");
    s.trigger.type = "runt";
    s.trigger.source = 2;
    expect(triggerSummary(s)).toBe("Math runt 500 mV–1.50 V");
    s.trigger.type = "timeout";
    s.trigger.source = 1;
    expect(triggerSummary(s)).toBe("CH2 high > 1.00 ms");
    s.trigger.type = "slope";
    expect(triggerSummary(s)).toBe("CH2 slope rising < 1.00 µs");
    s.trigger.type = "decode";
    s.trigger.decode = { lane: 1, match: "value", value: 0x41 };
    expect(triggerSummary(s)).toBe("Lane 2 = 0x41");
    s.trigger.decode.match = "error";
    expect(triggerSummary(s)).toBe("Lane 2 error");
    s.trigger.reject = "hf";
    expect(triggerModeText(s)).toBe("Auto · HF rej");
  });

  it("shares one unit across a range when it can", () => {
    expect(rangeSI(1e-6, 2e-6, "s")).toBe("1.00–2.00 µs");
    expect(rangeSI(500e-9, 2e-6, "s")).toBe("500 ns–2.00 µs");
  });
});

describe("annotation formatting", () => {
  it("formats values in every format", () => {
    expect(formatValue(0x41, "hex")).toBe("0x41");
    expect(formatValue(0x41, "dec")).toBe("65");
    expect(formatValue(0x41, "ascii")).toBe("'A'");
    expect(formatValue(13, "ascii")).toBe("\\r");
    expect(formatValue(0x80, "ascii")).toBe("0x80");
    expect(formatValue(0x41, "bin")).toBe("0100 0001");
    expect(formatValue(0x1ff, "hex", 9)).toBe("0x1FF");
    expect(formatValue(5, "bin", 5)).toBe("0 0101");
  });

  it("offers shorter forms for narrow boxes", () => {
    expect(annotationTexts(Ann.UART_DATA, 0x41, "hex")).toEqual(["0x41", "41"]);
    expect(annotationTexts(Ann.UART_DATA, 0x41, "ascii")).toEqual(["'A'", "A"]);
    expect(annotationTexts(Ann.I2C_ADDRESS, (0x48 << 1) | 1, "hex")).toEqual(["0x48 R", "48R"]);
    expect(annotationTexts(Ann.I2C_START, 0, "hex")).toEqual(["Start", "S"]);
    const err = annotationTexts(Ann.UART_FRAMING, 0x7f, "hex");
    expect(err[0]).toBe("0x7F frame");
    expect(err[err.length - 1]).toBe("!");
  });

  it("words the v3 protocols", () => {
    expect(annotationTexts(Ann.WS_LED, 0xff8000, "hex")).toEqual(["#FF8000", "FF8000"]);
    expect(annotationTexts(Ann.NEC_COMMAND, 0x08, "hex")[0]).toBe("Cmd 0x08");
    expect(annotationTexts(Ann.NEC_ADDRESS, 0x1234, "hex")[0]).toBe("Addr 0x1234");
    expect(annotationTexts(Ann.CAN_ID, 0x123, "hex")[0]).toBe("ID 0x123");
    expect(annotationTexts(Ann.CAN_DLC, 0x104, "hex")[0]).toBe("RTR DLC 4");
    expect(annotationTexts(Ann.PWM_PERIOD, 2500, "hex", 8, { span: 1e-3 })[0]).toBe("25 % 1 kHz");
    expect(annotationTexts(Ann.PWM_PERIOD, 750, "hex", 8, { span: 20e-3, servo: true })[0]).toBe("1500 µs");
    expect(annotationStyle(Ann.CAN_CRC_ERROR)).toBe("error");
    expect(annotationStyle(Ann.CAN_ID)).toBe("addr");
    expect(annotationStyle(Ann.OW_RESET)).toBe("frame");
  });

  it("styles codes by meaning", () => {
    expect(annotationStyle(Ann.UART_DATA)).toBe("data");
    expect(annotationStyle(Ann.UART_PARITY)).toBe("error");
    expect(annotationStyle(Ann.I2C_NACK)).toBe("error");
    expect(annotationStyle(Ann.I2C_ACK)).toBe("ack");
    expect(annotationStyle(Ann.I2C_STOP)).toBe("frame");
    expect(annotationStyle(Ann.I2C_ADDRESS)).toBe("addr");
    expect(annotationStyle(Ann.SPI_INCOMPLETE)).toBe("error");
  });
});

describe("v2 units", () => {
  it("formats dB and bits without SI prefixes", () => {
    expect(formatSI(-3.0103, "dB")).toBe("−3.0 dB");
    expect(formatSI(0.004, "dB")).toBe("0.0 dB");
    expect(formatSI(9.812, "bits")).toBe("9.81 bits");
    expect(formatSI(0.25, "W")).toBe("250.0 mW");
    expect(parseSI("-3 dB")).toBe(-3);
    expect(parseSI("115.2 kBd")).toBeCloseTo(115200, 6);
    expect(parseSI("50 kb/s")).toBe(50000);
  });
});
