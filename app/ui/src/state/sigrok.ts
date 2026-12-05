// sigrok decoder lanes (v3): the library's decoder list, and each lane's
// latest decode of the record on screen. A lane is decoded again when its
// settings or the record change, one request at a time and at most every
// MIN_INTERVAL_MS, so a slow Python decoder never piles up requests.

import type { Backend } from "../ipc/backend";
import type { DecoderSettings, SigrokDecoded, SigrokDecoderInfo, SigrokSettings, SigrokStatus, SigrokValue } from "../ipc/types";

export const MIN_INTERVAL_MS = 250;

export interface SigrokLane {
  result: SigrokDecoded | null;
  error: string | null;
  busy: boolean;
  /** What the last request was for (settings + record). */
  key: string;
  startedAt: number;
}

function emptyLane(): SigrokLane {
  return { result: null, error: null, busy: false, key: "", startedAt: -Infinity };
}

export class SigrokStore {
  status: SigrokStatus | null = null;
  private loading = false;
  readonly lanes: [SigrokLane, SigrokLane] = [emptyLane(), emptyLane()];

  constructor(
    private backend: Backend,
    private changed: () => void,
  ) {}

  /** Load the decoder list once (the first call loads libsigrokdecode). */
  ensureStatus(): void {
    if (this.status || this.loading) return;
    this.loading = true;
    this.backend
      .sigrokStatus()
      .then((s) => (this.status = s))
      .catch((e: unknown) => (this.status = { available: false, version: null, error: String(e), decoders: [] }))
      .finally(() => {
        this.loading = false;
        this.changed();
      });
  }

  decoder(id: string): SigrokDecoderInfo | undefined {
    return this.status?.decoders.find((d) => d.id === id);
  }

  /** Start decodes that are due. `recordSeq` identifies the record on screen. */
  tick(decoders: readonly DecoderSettings[], recordSeq: number, now = performance.now()): void {
    decoders.forEach((d, i) => {
      const lane = i as 0 | 1;
      const st = this.lanes[lane];
      if (!d.enabled || d.kind !== "sigrok" || !d.sigrok.decoder) {
        if (st.result || st.error) {
          this.lanes[lane] = emptyLane();
          this.changed();
        }
        return;
      }
      this.ensureStatus();
      if (!this.status?.available) return;
      const key = JSON.stringify([requestPart(d.sigrok), d.threshold, recordSeq]);
      if (st.busy || key === st.key || now - st.startedAt < MIN_INTERVAL_MS) return;
      st.key = key;
      st.busy = true;
      st.startedAt = now;
      this.backend
        .sigrokDecode(lane)
        .then((r) => {
          st.result = r;
          st.error = null;
        })
        .catch((e: unknown) => {
          st.result = null;
          st.error = String(e);
        })
        .finally(() => {
          st.busy = false;
          this.changed();
        });
    });
  }
}

/** The settings that change what the engine decodes (not the row shown). */
function requestPart(s: SigrokSettings): unknown {
  return [s.decoder, s.channels, s.options, s.stack, s.stackOptions];
}

/** Index of the row a lane shows: `rowId` of the first decoder, else the stacked decoder's first row when stacked, else row 0. */
export function laneRow(r: SigrokDecoded, s: SigrokSettings): number {
  if (s.row) {
    const [dec, id] = s.row.includes(":") ? [Number(s.row.slice(0, s.row.indexOf(":"))), s.row.slice(s.row.indexOf(":") + 1)] : [0, s.row];
    const i = r.rows.findIndex((x) => x.decoder === dec && x.id === id);
    if (i >= 0) return i;
  }
  if (s.stack) {
    const i = r.rows.findIndex((x) => x.decoder === 1);
    if (i >= 0) return i;
  }
  return 0;
}

/** Row key as stored in `SigrokSettings.row`. */
export function rowKey(decoder: 0 | 1, id: string): string {
  return `${decoder}:${id}`;
}

/** Decoders that can stack on `base`: they take one of its outputs. */
export function stackable(all: readonly SigrokDecoderInfo[], base: SigrokDecoderInfo | undefined): SigrokDecoderInfo[] {
  if (!base || !base.outputs.length) return [];
  return all.filter((d) => d.id !== base.id && d.inputs.some((i) => base.outputs.includes(i)));
}

/** Decoders a lane can run first: they read logic levels and need at most the scope's two channels. */
export function logicDecoders(all: readonly SigrokDecoderInfo[]): SigrokDecoderInfo[] {
  return all.filter((d) => d.inputs.includes("logic") && d.channels.length <= 2);
}

/** `text` parsed to the type of `def`; null if it does not fit. */
export function parseOption(text: string, def: SigrokValue): SigrokValue | null {
  if (typeof def === "string") return text;
  const v = Number(text.trim());
  if (!Number.isFinite(v) || text.trim() === "") return null;
  return Number.isInteger(def) && !String(def).includes(".") ? Math.round(v) : v;
}

/** Default channel mapping: required channels on CH1, CH2, … in order. */
export function defaultChannels(dec: SigrokDecoderInfo): Record<string, 0 | 1> {
  const out: Record<string, 0 | 1> = {};
  dec.channels.forEach((c, i) => {
    if (i < 2) out[c.id] = i as 0 | 1;
  });
  return out;
}
