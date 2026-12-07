// A self-contained HTML report of what is on screen: the screenshot (as a
// data URL), instrument setup, measurements with statistics, settings that
// differ from the defaults, and the user's notes. One file, no external
// resources, light on paper; a print stylesheet keeps tables whole so
// "Print → Save as PDF" gives a clean document.

import { MEASURE_INFO } from "../ipc/defaults";
import type { MeasurementValue, Settings, Status } from "../ipc/types";
import { formatPoints, formatRate, formatScale, formatSI } from "../util/si";
import type { Change } from "./changes";
import { decoderSummary, triggerModeText, triggerSummary } from "./describe";

export interface ReportInput {
  title: string;
  notes: string;
  /** PNG data URL of the screen, or null for a text-only report. */
  image: string | null;
  settings: Settings;
  status: Status;
  changes: Change[];
  /** When the report was made. */
  date: Date;
  appVersion: string;
}

const ESC: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };

export function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => ESC[c] ?? c);
}

/** Notes as paragraphs; single newlines become line breaks. */
function notesHtml(notes: string): string {
  return notes
    .trim()
    .split(/\n\s*\n/)
    .filter((p) => p.trim())
    .map((p) => `<p>${escapeHtml(p.trim()).replace(/\n/g, "<br>")}</p>`)
    .join("\n");
}

function channelName(c: number): string {
  return c === 2 ? "Math" : `CH${c + 1}`;
}

function rows(cells: [string, string][]): string {
  return cells.map(([k, v]) => `<tr><th scope="row">${escapeHtml(k)}</th><td>${escapeHtml(v)}</td></tr>`).join("\n");
}

function setupRows(s: Settings, st: Status): [string, string][] {
  const out: [string, string][] = [];
  const src = st.source;
  out.push(["Source", [src.name, src.serial ? `serial ${src.serial}` : "", src.file ?? ""].filter(Boolean).join(" · ")]);
  s.channels.forEach((c, i) => {
    if (!c.enabled) {
      out.push([`CH${i + 1}`, "off"]);
      return;
    }
    const parts = [
      `${formatScale(c.voltsPerDiv, "V")}/div`,
      `offset ${formatSI(c.offset, "V", { sig: 3, trim: true })}`,
      c.coupling.toUpperCase(),
      `probe ×${c.probe}`,
    ];
    if (c.invert) parts.push("inverted");
    if (st.digitalZoom[i]) parts.push("digital zoom");
    if (st.clipping[i]) parts.push("clipping");
    out.push([`CH${i + 1}`, parts.join(" · ")]);
  });
  out.push(["Timebase", `${formatScale(s.timebase.secPerDiv, "s")}/div · delay ${formatSI(s.timebase.delay, "s", { sig: 3, trim: true })}`]);
  out.push(["Trigger", `${triggerSummary(s)} · ${triggerModeText(s)}`]);
  if (st.sampleRate > 0) out.push(["Acquisition", `${formatRate(st.sampleRate)} · ${formatPoints(st.recordLength)} · ${s.acquisition.mode}`]);
  if (s.math.enabled) out.push(["Math", s.math.op === "formula" ? s.math.formula : s.math.op]);
  s.decoders.forEach((d, i) => {
    if (d.enabled) out.push([`Decoder lane ${i + 1}`, decoderSummary(d)]);
  });
  out.push(["Calibrated", st.calibrated ? "yes" : "no (factory values)"]);
  return out;
}

function measurementTable(ms: MeasurementValue[], withStats: boolean): string {
  if (ms.length === 0) return `<p class="empty">No measurements were on screen.</p>`;
  const stats = withStats && ms.some((m) => m.stats);
  const head = stats ? "<th>Value</th><th>Mean</th><th>Min</th><th>Max</th><th>σ</th><th>n</th>" : "<th>Value</th>";
  const body = ms
    .map((m) => {
      const info = MEASURE_INFO[m.kind];
      const f = (v: number | null | undefined) => `<td class="num">${escapeHtml(formatSI(v ?? null, m.unit))}</td>`;
      const st = m.stats;
      const extra = stats ? (st ? `${f(st.mean)}${f(st.min)}${f(st.max)}${f(st.std)}<td class="num">${st.count}</td>` : `<td></td><td></td><td></td><td></td><td></td>`) : "";
      return `<tr><th scope="row">${escapeHtml(info?.title ?? m.kind)}</th><td>${channelName(m.channel)}</td>${f(m.value)}${extra}</tr>`;
    })
    .join("\n");
  return `<table class="grid"><thead><tr><th>Measurement</th><th>Source</th>${head}</tr></thead><tbody>\n${body}\n</tbody></table>`;
}

function changesTable(changes: Change[]): string {
  if (changes.length === 0) return `<p class="empty">Every setting is at its default.</p>`;
  const body = changes.map((c) => `<tr><th scope="row">${escapeHtml(c.label)}</th><td class="num">${escapeHtml(c.value)}</td><td class="num dim">${escapeHtml(c.def)}</td></tr>`).join("\n");
  return `<table class="grid"><thead><tr><th>Setting</th><th>Value</th><th>Default</th></tr></thead><tbody>\n${body}\n</tbody></table>`;
}

const CSS = `
:root { --ink:#16181c; --dim:#5d636e; --line:#d9dce1; --wash:#f4f5f7; --accent:#0b6e4f; }
* { box-sizing: border-box; }
html { background: #e9ebee; }
body { margin: 0 auto; max-width: 960px; padding: 40px 48px 56px; background: #fff; color: var(--ink);
  font: 14px/1.5 system-ui, -apple-system, "Segoe UI", "Noto Sans", sans-serif; }
header { display: flex; justify-content: space-between; align-items: baseline; gap: 24px;
  border-bottom: 2px solid var(--ink); padding-bottom: 10px; margin-bottom: 24px; }
h1 { font-size: 22px; line-height: 1.25; margin: 0; letter-spacing: -0.01em; }
.meta { color: var(--dim); font-size: 12px; text-align: right; white-space: nowrap; }
h2 { font-size: 12px; text-transform: uppercase; letter-spacing: 0.08em; color: var(--dim); margin: 28px 0 8px; }
figure { margin: 0; }
figure img { display: block; width: 100%; height: auto; border: 1px solid var(--line); }
.notes p { margin: 0 0 8px; max-width: 70ch; }
table { border-collapse: collapse; width: 100%; font-size: 13px; }
th, td { text-align: left; padding: 5px 10px 5px 0; vertical-align: top; }
.setup th { width: 140px; color: var(--dim); font-weight: 500; }
.grid thead th { font-size: 11px; color: var(--dim); font-weight: 600; border-bottom: 1px solid var(--ink); }
.grid tbody tr { border-bottom: 1px solid var(--line); }
.grid tbody th { font-weight: 500; }
.num { font-family: ui-monospace, "JetBrains Mono", "DejaVu Sans Mono", monospace; font-variant-numeric: tabular-nums; white-space: nowrap; }
.dim, .empty { color: var(--dim); }
footer { margin-top: 32px; color: var(--dim); font-size: 11px; border-top: 1px solid var(--line); padding-top: 8px; }
.print { position: fixed; top: 16px; right: 16px; font: 600 13px system-ui, sans-serif; padding: 8px 14px;
  border: 1px solid var(--ink); background: var(--ink); color: #fff; border-radius: 4px; cursor: pointer; }
.print:hover { background: var(--accent); border-color: var(--accent); }
@page { size: A4; margin: 14mm; }
@media print {
  html, body { background: #fff; }
  body { max-width: none; padding: 0; font-size: 11pt; }
  .print { display: none; }
  figure, table, tr { break-inside: avoid; }
  h2 { break-after: avoid; }
}
`;

/** The report as one HTML document. */
export function buildReport(r: ReportInput): string {
  const title = r.title.trim() || "Ripple capture";
  const when = r.date.toLocaleString(undefined, { dateStyle: "long", timeStyle: "short" });
  const notes = r.notes.trim() ? `<section class="notes"><h2>Notes</h2>\n${notesHtml(r.notes)}\n</section>` : "";
  const image = r.image ? `<figure><img src="${escapeHtml(r.image)}" alt="Oscilloscope screen: ${escapeHtml(title)}"></figure>` : "";
  return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="generator" content="Ripple ${escapeHtml(r.appVersion)}">
<title>${escapeHtml(title)}</title>
<style>${CSS}</style>
</head>
<body>
<button class="print" type="button" onclick="window.print()">Print / PDF</button>
<header><h1>${escapeHtml(title)}</h1><div class="meta">${escapeHtml(when)}<br>${escapeHtml(r.status.source.name)}</div></header>
${image}
${notes}
<section><h2>Measurements</h2>
${measurementTable(r.status.measurements, r.settings.measureStats)}
</section>
<section><h2>Setup</h2>
<table class="setup"><tbody>
${rows(setupRows(r.settings, r.status))}
</tbody></table>
</section>
<section><h2>Changed settings</h2>
${changesTable(r.changes)}
</section>
<footer>Made with Ripple ${escapeHtml(r.appVersion)} on ${escapeHtml(r.date.toISOString())}. Values at the probe tip.</footer>
</body>
</html>
`;
}
