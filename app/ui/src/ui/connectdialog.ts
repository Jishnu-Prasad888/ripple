// "No scope found": opens by itself when Ripple starts without a scope or
// the scope goes away for good. It shows what Ripple sees on the USB bus,
// what is likely wrong, and lets the user pick the scope by hand when
// discovery does not recognise it.

import type { UsbDevice, UsbDeviceKind, UsbScan } from "../ipc/types";
import type { App } from "../state/app";
import { h, setText, toggleClass } from "./dom";
import { Sheet } from "./sheet";

/** How often the device list refreshes while the dialog is open, ms. */
const REFRESH_MS = 2000;

const KIND_LABEL: Record<UsbDeviceKind, string> = {
  scope: "Hantek 6022BE",
  "scope-no-firmware": "6022BE, no firmware yet",
  "scope-other-firmware": "6022BE, other firmware",
  fx2: "Cypress FX2 (possible clone)",
  hub: "USB hub",
  other: "",
};

/** The rule's active lines, as a command that installs it. */
export function udevInstallCommand(ruleText: string): string {
  const rules = ruleText
    .split("\n")
    .filter((l) => l.startsWith("ATTR{"))
    .join("\n");
  return `sudo tee /etc/udev/rules.d/60-hantek6022.rules >/dev/null <<'EOF'\n${rules}\nEOF\nsudo udevadm control --reload && sudo udevadm trigger`;
}

/** One line per problem Ripple can tell from the scan, most useful first. */
export function diagnose(scan: UsbScan): { level: "ok" | "warn" | "error"; text: string }[] {
  const out: { level: "ok" | "warn" | "error"; text: string }[] = [];
  const scopes = scan.devices.filter((d) => d.kind === "scope" || d.kind === "scope-no-firmware");
  const other = scan.devices.find((d) => d.kind === "scope-other-firmware");
  const locked = scopes.find((d) => !d.accessible);
  if (other)
    out.push({
      level: "error",
      text: "The scope is running another program's firmware (OpenHantek, PulseView or sigrok). Close that program, then unplug the scope and plug it back in.",
    });
  if (locked)
    out.push({
      level: "error",
      text: `The scope is plugged in (${locked.id}) but Ripple is not allowed to open it. Install the udev rule below, then unplug it and plug it back in.`,
    });
  if (scan.udevRule) out.push({ level: "ok", text: `udev rule installed (${scan.udevRule}).` });
  else out.push({ level: "warn", text: "The udev rule is not installed, so the scope needs root. Install it with the command below." });
  if (!scopes.length && !other) {
    out.push({
      level: "warn",
      text: "No Hantek 6022BE on the USB bus. Check that the scope's light is on, try a different cable (some carry only power) and plug it straight into the computer rather than a hub.",
    });
    if (scan.devices.some((d) => d.kind === "fx2"))
      out.push({ level: "warn", text: "A Cypress FX2 device is plugged in. Clones of the 6022BE can show up like this: pick it below to load the firmware into it." });
  }
  return out;
}

/** Tauri rejects with a string, the browser mock with an Error. */
function msg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function name(d: UsbDevice): string {
  const label = KIND_LABEL[d.kind];
  const own = [d.manufacturer, d.product].filter(Boolean).join(" ");
  return label || own || "Unknown device";
}

/** Plain-text report of what Ripple sees, for a bug report. */
export function diagnosticsText(scan: UsbScan): string {
  const lines = [
    `Ripple: no scope connected`,
    `Last error: ${scan.lastError ?? "none"}`,
    `udev rule: ${scan.udevRule ?? "not installed"}`,
    "USB devices:",
    ...scan.devices.map((d) => `  bus ${d.bus} addr ${d.address}  ${d.id}  ${[d.manufacturer, d.product].filter(Boolean).join(" ") || "-"}  [${d.kind}${d.accessible ? "" : ", no access"}]`),
  ];
  return lines.join("\n");
}

export class ConnectDialog {
  private sheet: Sheet;
  private scan: UsbScan | null = null;
  private timer: ReturnType<typeof setInterval> | null = null;
  private busy = false;
  /** The device whose Connect button asks for confirmation. */
  private confirm: string | null = null;
  private showHubs = false;
  /** Closed by the user while no scope is connected: not reopened by itself. */
  private dismissed = false;
  private lastKind: string | null = null;

  private searching: HTMLElement;
  private error: HTMLElement;
  private checks: HTMLElement;
  private udev: HTMLElement;
  private udevCmd: HTMLElement;
  private list: HTMLElement;
  private hubs: HTMLInputElement;
  private note: HTMLElement;

  constructor(
    private app: App,
    private hooks: { openCapture: () => void },
  ) {
    this.sheet = new Sheet("No oscilloscope found", {
      cls: "connect",
      onClose: () => {
        this.stop();
        if (this.app.status.source.kind === "none") this.dismissed = true;
      },
    });
    this.searching = h("p", { class: "cn-searching", role: "status", "aria-live": "polite" });
    this.error = h("p", { class: "cn-error", hidden: true });
    this.checks = h("ul", { class: "cn-checks" });

    this.udevCmd = h("pre", { class: "cn-cmd" });
    const copy = h("button", { class: "btn-small", type: "button" }, "Copy");
    copy.addEventListener("click", () => void this.copy(this.udevCmd.textContent ?? "", "Command copied"));
    this.udev = h("div", { class: "cn-udev", hidden: true }, h("div", { class: "cn-sub" }, h("h3", {}, "Install the udev rule"), copy), this.udevCmd, h("p", { class: "ctl-note" }, "Run it in a terminal, then unplug the scope and plug it back in. The .deb package installs this rule for you."));

    this.hubs = h("input", { type: "checkbox" });
    this.hubs.addEventListener("change", () => {
      this.showHubs = this.hubs.checked;
      this.render();
    });
    const refresh = h("button", { class: "btn-small", type: "button" }, "Refresh");
    refresh.addEventListener("click", () => void this.refresh());
    this.list = h("div", { class: "cn-list", role: "list" });
    this.note = h("p", { class: "ctl-note cn-note", role: "status", "aria-live": "polite" });

    const openFile = h("button", { class: "btn-ghost", type: "button" }, "Open a capture…");
    openFile.addEventListener("click", () => this.hooks.openCapture());
    const report = h("button", { class: "btn-ghost", type: "button" }, "Copy diagnostics");
    report.addEventListener("click", () => this.scan && void this.copy(diagnosticsText(this.scan), "Diagnostics copied"));
    const retry = h("button", { class: "btn-primary", type: "button" }, "Try again");
    retry.addEventListener("click", () => void this.retry());

    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, "Ripple looks for a Hantek 6022BE every two seconds and connects as soon as one is plugged in. If it doesn't, the checks below say why, and you can pick the scope from the USB devices yourself."),
      this.searching,
      this.error,
      this.checks,
      this.udev,
      h("div", { class: "cn-sub" }, h("h3", {}, "USB devices"), h("label", { class: "cn-hubs" }, this.hubs, "Show hubs"), refresh),
      this.list,
      this.note,
      h("div", { class: "sheet-actions" }, openFile, report, h("span", { class: "sheet-hint" }), retry),
    );

    app.on((c) => {
      if (c === "status") this.follow();
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  open(): void {
    this.dismissed = false;
    this.sheet.show();
    void this.refresh();
    this.timer ??= setInterval(() => void this.refresh(), REFRESH_MS);
  }

  toggle(): void {
    if (this.isOpen) this.sheet.close();
    else this.open();
  }

  private stop(): void {
    if (this.timer !== null) clearInterval(this.timer);
    this.timer = null;
  }

  /** Open by itself when the scope is missing; close and say so when it arrives. */
  private follow(): void {
    const kind = this.app.status.source.kind;
    if (kind === this.lastKind) return;
    const was = this.lastKind;
    this.lastKind = kind;
    if (kind === "none") {
      if (!this.dismissed && !this.isOpen) this.open();
      return;
    }
    this.dismissed = false;
    // A scope arrived, or a capture was opened instead.
    if (this.isOpen) this.sheet.close();
    if (was === "none" && kind === "hantek") this.app.toast("Connected to the Hantek 6022BE", "ok");
  }

  private async refresh(): Promise<void> {
    try {
      this.scan = await this.app.backend.listUsbDevices();
    } catch (e) {
      setText(this.note, `Could not list USB devices: ${msg(e)}`);
      return;
    }
    this.render();
  }

  private async retry(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    setText(this.note, "Looking for the scope…");
    try {
      await this.app.backend.connectHardware();
      setText(this.note, "");
    } catch (e) {
      setText(this.note, `Still no scope: ${msg(e)}`);
    } finally {
      this.busy = false;
      void this.refresh();
    }
  }

  private async connect(d: UsbDevice): Promise<void> {
    if (this.busy) return;
    const key = `${d.bus}:${d.address}`;
    const needsFirmware = d.kind !== "scope";
    // Loading firmware into the wrong device is harmless but confusing: ask first.
    if (needsFirmware && this.confirm !== key) {
      this.confirm = key;
      this.render();
      return;
    }
    this.confirm = null;
    this.busy = true;
    setText(this.note, needsFirmware ? `Loading the firmware into ${d.id}… this takes a few seconds.` : `Opening ${d.id}…`);
    this.render();
    try {
      await this.app.backend.connectUsb(d.bus, d.address);
      setText(this.note, "");
    } catch (e) {
      setText(this.note, `Could not use ${d.id}: ${msg(e)}`);
    } finally {
      this.busy = false;
      void this.refresh();
    }
  }

  private async copy(text: string, done: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(text);
      this.app.toast(done, "ok");
    } catch {
      this.app.toast("Could not copy to the clipboard", "error");
    }
  }

  private render(): void {
    const scan = this.scan;
    if (!scan) return;
    const kind = this.app.status.source.kind;
    setText(this.searching, scan.searching ? "Searching for the scope…" : kind === "hantek" ? "Connected." : "Not searching: a capture file is open.");
    toggleClass(this.searching, "live", scan.searching);
    this.error.hidden = !scan.lastError;
    setText(this.error, scan.lastError ? `Last attempt: ${scan.lastError}` : "");

    this.checks.replaceChildren(...diagnose(scan).map((c) => h("li", { class: `cn-check ${c.level}` }, c.text)));
    this.udev.hidden = !!scan.udevRule;
    setText(this.udevCmd, udevInstallCommand(scan.udevRuleText));

    const shown = scan.devices.filter((d) => this.showHubs || d.kind !== "hub");
    if (!shown.length) {
      this.list.replaceChildren(h("p", { class: "ctl-note" }, "No USB devices found."));
      return;
    }
    this.list.replaceChildren(
      ...shown.map((d) => {
        const key = `${d.bus}:${d.address}`;
        const asking = this.confirm === key;
        const btn = h("button", { class: asking ? "btn-small danger" : "btn-small", type: "button", disabled: this.busy || d.kind === "hub" }, asking ? "Load firmware and connect" : "Connect");
        btn.addEventListener("click", () => void this.connect(d));
        const likely = d.kind === "scope" || d.kind === "scope-no-firmware" || d.kind === "scope-other-firmware" || d.kind === "fx2";
        const own = [d.manufacturer, d.product].filter(Boolean).join(" ");
        return h(
          "div",
          { class: `cn-dev${likely ? " likely" : ""}`, role: "listitem" },
          h(
            "div",
            { class: "cn-dev-main" },
            h("span", { class: "cn-dev-name" }, name(d)),
            h("span", { class: "cn-dev-meta" }, [d.id, `bus ${d.bus} · address ${d.address}`, KIND_LABEL[d.kind] ? own : ""].filter(Boolean).join("  ·  ")),
            asking ? h("span", { class: "cn-dev-warn" }, "Ripple will load the 6022BE firmware into this device. Only do this for the scope or a 6022BE clone.") : "",
          ),
          d.accessible ? "" : h("span", { class: "cn-tag warn", title: "Ripple is not allowed to open this device: install the udev rule" }, "No access"),
          btn,
        );
      }),
    );
  }
}
