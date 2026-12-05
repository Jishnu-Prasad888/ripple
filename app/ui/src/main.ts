import "@fontsource/barlow-semi-condensed/latin-400.css";
import "@fontsource/barlow-semi-condensed/latin-500.css";
import "@fontsource/barlow-semi-condensed/latin-600.css";
import "@fontsource/barlow-semi-condensed/latin-700.css";
import "@fontsource/ibm-plex-mono/latin-400.css";
import "@fontsource/ibm-plex-mono/latin-500.css";
import "@fontsource/ibm-plex-mono/latin-600.css";
import "./styles/app.css";

import { createBackend } from "./ipc/backend";
import { App } from "./state/app";
import { buildActions, installKeyboard, type UiHooks } from "./ui/actions";
import { CalibrationWizard } from "./ui/calibration";
import { h } from "./ui/dom";
import { CapturesBrowser, exportFlow, openCaptureFlow, SavePanel } from "./ui/files";
import { MeasureStrip } from "./ui/measstrip";
import { closeNumberEditor } from "./ui/numedit";
import { CommandPalette, ShortcutSheet } from "./ui/palette";
import { ControlPanel } from "./ui/panel";
import { ScopeView } from "./ui/scope";
import { takeScreenshot } from "./ui/screenshot";
import { closeTopSheet, installToasts } from "./ui/sheet";
import { StatusBar } from "./ui/statusbar";

async function main(): Promise<void> {
  const root = document.getElementById("app");
  if (!root) return;
  const backend = await createBackend();
  const app = new App(backend);
  installToasts(app);

  const scope = new ScopeView(app);
  let palette: CommandPalette | null = null;
  let help: ShortcutSheet | null = null;
  const save = new SavePanel(app);
  const captures = new CapturesBrowser(app);
  const calib = new CalibrationWizard(app);

  const hooks: UiHooks = {
    screenshot: ({ copy, waveformOnly, theme }) => {
      const r = scope.el.getBoundingClientRect();
      void takeScreenshot(app, r.width, r.height, copy, { waveformOnly, theme });
    },
    openPalette: () => (palette?.isOpen ? palette.close() : palette?.open()),
    openHelp: () => help?.open(),
    openSave: () => save.open(),
    openCaptures: () => void captures.open(),
    openCalibration: () => calib.open(),
    openCapture: () => void openCaptureFlow(app),
    exportCapture: (fmt) => void exportFlow(app, fmt),
    closeAllPanels: () => {
      closeNumberEditor();
      return closeTopSheet();
    },
    clearPersistence: () => {
      scope.gl?.clearPersistence();
      scope.request(false);
    },
  };
  const actions = buildActions(app, hooks);
  const byId = new Map(actions.map((a) => [a.id, a]));
  const act = (id: string) => byId.get(id);
  palette = new CommandPalette(actions);
  help = new ShortcutSheet(actions);

  const status = new StatusBar(app, act);
  const panel = new ControlPanel(app, act);
  const strip = new MeasureStrip(app);
  root.append(h("div", { class: "shell" }, status.el, h("main", { class: "stage" }, scope.el, strip.el), panel.el));
  installKeyboard(actions, hooks);

  // Draw text only once the bundled faces are ready, so canvas readouts use them.
  await document.fonts.ready;
  await app.start();
  // Dev builds expose the app for scripted UI checks (Playwright screenshots).
  if (import.meta.env.DEV) (window as unknown as { __ripple: unknown }).__ripple = { app, actions: byId };
  if (backend.kind === "mock") app.toast("Demo mode: synthetic signals from the in-browser mock engine", "info");
}

void main();
