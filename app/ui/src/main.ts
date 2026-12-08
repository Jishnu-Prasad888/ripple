import "@fontsource-variable/inter/wght.css";
import "@fontsource-variable/jetbrains-mono/wght.css";
import "./styles/app.css";

import { createBackend } from "./ipc/backend";
import { App } from "./state/app";
import { buildSvg } from "./render/svg";
import { buildActions, installKeyboard, type UiHooks } from "./ui/actions";
import { JitterSheet, SpectrogramSheet, TrendSheet } from "./ui/analysissheets";
import { BodeSheet } from "./ui/bode";
import { CalibrationWizard } from "./ui/calibration";
import { ChangeSheet } from "./ui/changesheet";
import { ConnectDialog } from "./ui/connectdialog";
import { ReportSheet } from "./ui/reportsheet";
import { AutomationSheet } from "./ui/automationsheet";
import { CurveTone } from "./state/curvetone";
import { SearchSheet } from "./ui/searchsheet";
import { DecodeTable } from "./ui/decodetable";
import { h } from "./ui/dom";
import { CapturesBrowser, exportFlow, openCaptureFlow, SavePanel } from "./ui/files";
import { MeasureStrip } from "./ui/measstrip";
import { MeasureTable } from "./ui/measuretable";
import { closeNumberEditor } from "./ui/numedit";
import { CommandPalette, ShortcutSheet } from "./ui/palette";
import { ControlPanel } from "./ui/panel";
import { ProbeCompSheet } from "./ui/probecomp";
import { ScopeView } from "./ui/scope";
import { takeScreenshot } from "./ui/screenshot";
import { closeTopSheet, installToasts } from "./ui/sheet";
import { StatusBar } from "./ui/statusbar";
import { LoggerSheet, SetupsSheet } from "./ui/storage";

async function main(): Promise<void> {
  const root = document.getElementById("app");
  if (!root) return;
  const backend = await createBackend();
  const app = new App(backend);
  // The plot is measured while the page is still being built; hold every
  // settings change until start() has read the engine's saved settings.
  app.holdSends();
  installToasts(app);

  const scope = new ScopeView(app);
  let palette: CommandPalette | null = null;
  let help: ShortcutSheet | null = null;
  const save = new SavePanel(app);
  const captures = new CapturesBrowser(app);
  const calib = new CalibrationWizard(app);
  const decodeTable = new DecodeTable(app);
  const bode = new BodeSheet(app);
  const probeComp = new ProbeCompSheet(app);
  const logger = new LoggerSheet(app);
  const setups = new SetupsSheet(app);
  const changes = new ChangeSheet(app);
  const jitter = new JitterSheet(app);
  const trend = new TrendSheet(app);
  const spectrogram = new SpectrogramSheet(app);
  const search = new SearchSheet(app);
  const automation = new AutomationSheet(app);
  const connect = new ConnectDialog(app, { openCapture: () => void openCaptureFlow(app) });
  new CurveTone(app);
  const report = new ReportSheet(app, () => {
    const r = scope.el.getBoundingClientRect();
    return { width: r.width, height: r.height };
  });
  let panel: ControlPanel | null = null;

  const buildSvgNow = () => {
    const r = scope.el.getBoundingClientRect();
    return buildSvg({ settings: app.settings, status: app.status, frame: app.frame, palette: app.palette, width: r.width, height: r.height, refs: app.view.refs, extras: app.extras });
  };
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
    exportSvg: () => {
      const svg = buildSvgNow();
      void app.run("SVG export", () => app.backend.saveSvg(svg, null)).then((where) => where && app.toast(`SVG saved to ${where}`, "ok"));
    },
    openDecodeTable: () => decodeTable.toggle(),
    openBode: () => bode.toggle(),
    openProbeComp: () => probeComp.toggle(),
    openLogger: () => logger.toggle(),
    toggleLogger: () => void logger.toggleRun(),
    openSetups: (focusName) => (setups.isOpen && !focusName ? setups.toggle() : void setups.open(!!focusName)),
    revealSection: (id) => panel?.reveal(id),
    openChanges: () => changes.toggle(),
    openReport: () => report.toggle(),
    openAutomation: () => automation.toggle(),
    openJitter: () => jitter.toggle(),
    openTrend: () => trend.toggle(),
    openSpectrogram: () => spectrogram.toggle(),
    openSearch: () => search.toggle(),
    searchStep: (dir) => search.step(dir),
    openConnect: () => connect.open(),
  };
  const actions = buildActions(app, hooks);
  const byId = new Map(actions.map((a) => [a.id, a]));
  const act = (id: string) => byId.get(id);
  palette = new CommandPalette(actions, () => setups.paletteActions());
  help = new ShortcutSheet(actions);

  const status = new StatusBar(app, act);
  panel = new ControlPanel(app, act);
  const strip = new MeasureStrip(app);
  const table = new MeasureTable(app);
  scope.onReveal = (id) => panel?.reveal(id);
  root.append(h("div", { class: "shell" }, status.el, h("main", { class: "stage" }, scope.el, table.el, strip.el), panel.el));
  installKeyboard(actions, hooks);

  // Draw text only once the bundled faces are ready, so canvas readouts use them.
  await document.fonts.ready;
  await app.start();
  // Saved setups appear in the command palette.
  void setups.refresh();
  // Dev builds expose the app for scripted UI checks (Playwright screenshots).
  if (import.meta.env.DEV) (window as unknown as { __ripple: unknown }).__ripple = { app, actions: byId, svg: () => buildSvgNow() };
  if (backend.kind === "mock") app.toast("Browser preview: synthetic signals from the in-browser mock engine", "info");
}

void main();
