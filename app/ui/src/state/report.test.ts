import { describe, expect, it } from "vitest";
import { defaultSettings, emptyStatus } from "../ipc/defaults";
import { buildReport, escapeHtml, type ReportInput } from "./report";

function input(over: Partial<ReportInput> = {}): ReportInput {
  const status = emptyStatus();
  status.source.name = "Hantek 6022BE";
  status.sampleRate = 1e6;
  status.recordLength = 10000;
  status.measurements = [
    { kind: "freq", channel: 0, value: 1000, unit: "Hz", stats: { min: 999, max: 1001, mean: 1000, std: 0.5, count: 42 } },
    { kind: "vpp", channel: 1, value: null, unit: "V", stats: null },
  ];
  return {
    title: "Clock <check>",
    notes: "First line\nsecond line\n\nNew paragraph & more",
    image: "data:image/png;base64,AAAA",
    settings: defaultSettings(),
    status,
    changes: [{ path: "timebase.secPerDiv", label: "Timebase sec per div", value: "1 ms", def: "200 µs" }],
    date: new Date("2026-12-05T12:00:00Z"),
    appVersion: "0.1.0",
    ...over,
  };
}

describe("report", () => {
  it("escapes everything the user typed", () => {
    expect(escapeHtml(`<a href="x">'&'</a>`)).toBe("&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;");
    const html = buildReport(input({ notes: "<script>alert(1)</script>" }));
    expect(html).not.toContain("<script>alert");
    expect(html).toContain("<title>Clock &lt;check&gt;</title>");
  });

  it("is one self-contained document", () => {
    const html = buildReport(input());
    expect(html.startsWith("<!DOCTYPE html>")).toBe(true);
    expect(html).toContain('<img src="data:image/png;base64,AAAA"');
    // No external resources.
    expect(html).not.toMatch(/(src|href)="https?:/);
    expect(html).not.toContain("<link");
    expect(html).toContain("@media print");
  });

  it("lists notes, measurements, setup and changes", () => {
    const html = buildReport(input());
    expect(html).toContain("<p>First line<br>second line</p>");
    expect(html).toContain("<p>New paragraph &amp; more</p>");
    expect(html).toContain("Frequency");
    expect(html).toContain("1.000 kHz");
    expect(html).toContain("— V");
    expect(html).toContain("Timebase sec per div");
    expect(html).toContain("1 MS/s");
    // Statistics only when they are switched on.
    expect(html).not.toContain("<th>σ</th>");
    const s = defaultSettings();
    s.measureStats = true;
    const withStats = buildReport(input({ settings: s }));
    expect(withStats).toContain("<th>σ</th>");
    expect(withStats).toContain('<td class="num">42</td>');
  });

  it("works without a picture, notes or measurements", () => {
    const st = emptyStatus();
    const html = buildReport(input({ image: null, notes: "  ", status: st, changes: [], title: "" }));
    expect(html).not.toContain("<img");
    expect(html).not.toContain("<h2>Notes</h2>");
    expect(html).toContain("No measurements were on screen.");
    expect(html).toContain("Every setting is at its default.");
    expect(html).toContain("<title>Ripple capture</title>");
  });
});
