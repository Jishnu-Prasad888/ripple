// Controls for a decoder lane set to "sigrok": pick a decoder from the
// installed libsigrokdecode, map its channels, set its options, optionally
// stack a second decoder, and choose the annotation row the lane shows.
// Rebuilt when the decoder list arrives or the chosen decoders change.

import type { DecoderSettings, SigrokDecoderInfo, SigrokValue } from "../ipc/types";
import type { App } from "../state/app";
import { defaultChannels, logicDecoders, parseOption, rowKey, stackable } from "../state/sigrok";
import { segmented, select, type Control } from "./controls";
import { h, setText, toggleClass } from "./dom";

const INSTALL = "sudo apt install libsigrokdecode4";

export function sigrokControls(app: App, lane: 0 | 1): Control {
  const d = () => app.settings.decoders[lane] as DecoderSettings;
  const upd = (fn: (x: DecoderSettings) => void) => app.update((s) => fn(s.decoders[lane] as DecoderSettings));
  const body = h("div", { class: "sub-list sigrok" });
  const info = h("p", { class: "ctl-note", role: "status", "aria-live": "polite" });
  const el = h("div", {}, body, info);
  let built = "";
  let controls: Control[] = [];

  const optionControls = (dec: SigrokDecoderInfo, which: "options" | "stackOptions"): Control[] =>
    dec.options.map((o) => {
      const get = (): SigrokValue => d().sigrok[which][o.id] ?? o.default;
      const label = o.desc || o.id;
      if (o.values.length) {
        return select(label, o.values.map((v) => ({ value: v, label: String(v) })), get, (v) => upd((x) => (x.sigrok[which][o.id] = v)));
      }
      const input = h("input", { class: "field sigrok-opt", type: "text", spellcheck: "false", autocomplete: "off", "aria-label": label });
      const commit = () => {
        const v = parseOption(input.value, o.default);
        toggleClass(input, "invalid", v === null);
        if (v !== null && v !== get()) upd((x) => (x.sigrok[which][o.id] = v));
      };
      input.addEventListener("change", commit);
      input.addEventListener("keydown", (e) => {
        if (e.key === "Enter") input.blur();
      });
      return {
        el: h("div", { class: "ctl-row", title: o.id }, h("span", { class: "ctl-label" }, label), input),
        update() {
          if (document.activeElement !== input) input.value = String(get());
        },
      };
    });

  const build = () => {
    const store = app.sigrok;
    const st = store.status;
    const s = d().sigrok;
    controls = [];
    if (!st) {
      body.replaceChildren(h("p", { class: "ctl-note" }, "Loading the sigrok decoders…"));
      return;
    }
    if (!st.available) {
      const copy = h(
        "button",
        {
          class: "btn-small",
          type: "button",
          onclick: () => {
            void navigator.clipboard?.writeText(INSTALL).then(() => app.toast("Install command copied", "info"));
          },
        },
        "Copy install command",
      );
      body.replaceChildren(h("p", { class: "ctl-note sigrok-missing" }, st.error ?? "libsigrokdecode is not available."), h("div", { class: "ctl-actions" }, copy));
      return;
    }
    const all = logicDecoders(st.decoders).sort((a, b) => a.longname.localeCompare(b.longname));
    const base = store.decoder(s.decoder);
    controls.push(
      select(
        "Decoder",
        [{ value: "", label: "Choose…" }, ...all.map((x) => ({ value: x.id, label: x.longname || x.name }))],
        () => d().sigrok.decoder,
        (v) =>
          upd((x) => {
            const dec = store.decoder(v);
            x.sigrok = { decoder: v, channels: dec ? defaultChannels(dec) : {}, options: {}, stack: "", stackOptions: {}, row: "" };
          }),
      ),
    );
    if (base) {
      const chOpts = [
        { value: 0 as const, label: "CH1" },
        { value: 1 as const, label: "CH2" },
      ];
      for (const c of base.channels) {
        controls.push(segmented(c.name, chOpts, () => d().sigrok.channels[c.id] ?? 0, (v) => upd((x) => (x.sigrok.channels[c.id] = v))));
      }
      for (const c of base.optionalChannels) {
        controls.push(
          select(
            `${c.name} (optional)`,
            [
              { value: -1, label: "Not connected" },
              { value: 0, label: "CH1" },
              { value: 1, label: "CH2" },
            ],
            () => d().sigrok.channels[c.id] ?? -1,
            (v) =>
              upd((x) => {
                if (v < 0) delete x.sigrok.channels[c.id];
                else x.sigrok.channels[c.id] = v as 0 | 1;
              }),
          ),
        );
      }
      controls.push(...optionControls(base, "options"));
      const stacks = stackable(st.decoders, base).sort((a, b) => a.longname.localeCompare(b.longname));
      if (stacks.length) {
        controls.push(
          select(
            "Stack",
            [{ value: "", label: "Nothing" }, ...stacks.map((x) => ({ value: x.id, label: x.longname || x.name }))],
            () => d().sigrok.stack,
            (v) =>
              upd((x) => {
                x.sigrok.stack = v;
                x.sigrok.stackOptions = {};
                x.sigrok.row = "";
              }),
          ),
        );
      }
      const stack = s.stack ? store.decoder(s.stack) : undefined;
      if (stack) controls.push(...optionControls(stack, "stackOptions"));
      const rows = [...base.rows.map((r) => ({ value: rowKey(0, r.id), label: r.desc })), ...(stack?.rows ?? []).map((r) => ({ value: rowKey(1, r.id), label: `${stack?.name}: ${r.desc}` }))];
      if (rows.length > 1) {
        const auto = stack ? rowKey(1, stack.rows[0]?.id ?? "") : rowKey(0, base.rows[0]?.id ?? "");
        controls.push(select("Show row", rows, () => d().sigrok.row || auto, (v) => upd((x) => (x.sigrok.row = v))));
      }
    }
    body.replaceChildren(...controls.map((c) => c.el));
    if (base?.desc) body.append(h("p", { class: "ctl-note" }, base.desc));
  };

  return {
    el,
    update() {
      const x = d();
      if (x.kind !== "sigrok") return;
      app.sigrok.ensureStatus();
      const st = app.sigrok.status;
      const key = JSON.stringify([st ? (st.available ? st.decoders.length : st.error) : null, x.sigrok.decoder, x.sigrok.stack]);
      if (key !== built) {
        built = key;
        build();
      }
      for (const c of controls) c.update();
      const l = app.sigrok.lanes[lane];
      const r = l.result;
      let text = "";
      if (st?.available) {
        if (l.error) text = l.error;
        else if (r) text = `${r.items.length}${r.truncated ? "+" : ""} items decoded${l.busy ? ", updating…" : ""} · libsigrokdecode ${st.version ?? ""}`;
        else if (x.sigrok.decoder) text = "Decoding…";
        else text = `${st.decoders.length} decoders from libsigrokdecode ${st.version ?? ""}. The decode trigger cannot use a sigrok lane.`;
      }
      setText(info, text);
      info.hidden = !text;
      toggleClass(info, "error", !!l.error);
    },
  };
}
