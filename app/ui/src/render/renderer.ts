// WebGL2 waveform renderer: graticule, traces (min/max envelope + connecting
// line), dots, digital persistence, XY, spectrum, zoom view, mask envelope
// and failures, eye-diagram density. Text, markers, cursors, decoder lanes
// and the histogram are drawn by the 2D overlay (overlay.ts) above it.
//
// Hot-path rules: frame payloads are uploaded with bufferSubData straight
// from the decoded frame's Float32Array into preallocated GPU buffers; the
// draw path allocates nothing.

import { densityView, findSection, zoomTraceView, type Frame } from "../ipc/frame";
import { Chan, FrameFlag, REF_SLOTS, SectionKind, SPECTRUM_DB, type Settings } from "../ipc/types";
import type { Extras, SectionRef } from "../state/extras";
import type { ViewState } from "../state/view";
import { compile, cssColor, FloatBuffer, uniforms, type Uniforms } from "./gl";
import { channelScale, DIV_X, DIV_Y, FFT_DB_PER_DIV, FFT_DB_TOP, FFT_DIV_Y, screenLeft, screenSpan, zoomWindow, type Layout, type Rect } from "./layout";
import { hexToRgb, type Palette } from "./theme";

const TRACE_VS = `#version 300 es
in float aMin0; in float aMax0; in float aMin1; in float aMax1;
uniform float uA, uB, uMinW, uYS, uYB, uThick, uFloor;
uniform int uMode; // 0 envelope, 1 connecting line through column mid-points, 2 fill to uFloor
bool bad(float x) { return isnan(x) || !(abs(x) < 1e30); }
void main() {
  float i = float(gl_InstanceID);
  int v = gl_VertexID;
  float lo, hi;
  bool skip = bad(aMin0) || bad(aMax0);
  bool nextBad = bad(aMin1) || bad(aMax1);
  float w = max(uB, uMinW);
  float x = uA + i * uB;
  float x0 = x, x1 = x + w;
  if (uMode == 0) {
    lo = aMin0; hi = aMax0;
    x0 = x - w * 0.5; x1 = x + w * 0.5;
  } else {
    float m0 = 0.5 * (aMin0 + aMax0);
    float m1 = nextBad ? m0 : 0.5 * (aMin1 + aMax1);
    lo = min(m0, m1); hi = max(m0, m1);
    if (nextBad) { x0 = x - w * 0.5; x1 = x + w * 0.5; }
    if (uMode == 2) { lo = uFloor; }
  }
  float xx = (v < 2) ? x0 : x1;
  bool top = (v == 1 || v == 3);
  float y = (top ? hi : lo) * uYS + uYB + (top ? uThick : -uThick);
  if (uMode == 2 && !top) y = uFloor * uYS + uYB;
  gl_Position = skip ? vec4(4.0, 4.0, 0.0, 1.0) : vec4(xx * 2.0 - 1.0, y, 0.0, 1.0);
}`;

const COLOR_FS = `#version 300 es
precision mediump float;
uniform vec4 uColor;
out vec4 o;
void main() { o = uColor; }`;

const POINT_VS = `#version 300 es
in vec2 aP;
uniform vec2 uS, uO;
uniform float uSize;
bool bad(float x) { return isnan(x) || !(abs(x) < 1e30); }
void main() {
  gl_Position = (bad(aP.x) || bad(aP.y)) ? vec4(4.0, 4.0, 0.0, 1.0) : vec4(aP * uS + uO, 0.0, 1.0);
  gl_PointSize = uSize;
}`;

const POINT_FS = `#version 300 es
precision mediump float;
uniform vec4 uColor;
uniform int uRound;
out vec4 o;
void main() {
  if (uRound == 1) {
    vec2 c = gl_PointCoord * 2.0 - 1.0;
    float d = dot(c, c);
    if (d > 1.0) discard;
    o = uColor * smoothstep(1.0, 0.55, d);
  } else {
    o = uColor;
  }
}`;

const GRID_VS = `#version 300 es
in vec2 aP;
uniform vec2 uCanvas;
uniform float uSize;
void main() {
  gl_Position = vec4(aP.x / uCanvas.x * 2.0 - 1.0, 1.0 - aP.y / uCanvas.y * 2.0, 0.0, 1.0);
  gl_PointSize = uSize;
}`;

const QUAD_VS = `#version 300 es
out vec2 vUv;
void main() {
  vec2 p = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
  vUv = p;
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}`;

const TEX_FS = `#version 300 es
precision mediump float;
in vec2 vUv;
uniform sampler2D uTex;
out vec4 o;
void main() { o = texture(uTex, vUv); }`;

// Eye diagram: a density texture mapped through a log scale onto the
// channel colour, brightening to white (dark theme) or ink (light) where hot.
const EYE_FS = `#version 300 es
precision highp float;
in vec2 vUv;
uniform sampler2D uTex;
uniform float uScale;
uniform vec2 uV;
uniform vec3 uColor;
uniform vec3 uHot;
out vec4 o;
void main() {
  float ty = mix(uV.x, uV.y, vUv.y);
  if (ty < 0.0 || ty > 1.0) discard;
  float c = texture(uTex, vec2(vUv.x, ty)).r * uScale;
  if (c <= 0.0) discard;
  float t = log(1.0 + c * 60.0) / log(61.0);
  vec3 col = mix(uColor, uHot, smoothstep(0.6, 1.0, t));
  float a = clamp(0.18 + 0.82 * t, 0.0, 1.0);
  o = vec4(col * a, a);
}`;

const MAX_TRACE_ID = Chan.REF_BASE + REF_SLOTS; // CH1, CH2, Math, refs

interface GridRange {
  first: number;
  count: number;
}

interface GridGeom {
  lines: GridRange;
  dots: GridRange;
  axis: GridRange;
  frame: GridRange;
}

export interface SpectrumInfo {
  valid: boolean;
  channel: number;
  db: boolean;
  f0: number;
  df: number;
  bins: number;
  fMax: number;
  /** Linear-scale top of the pane (V RMS). */
  linTop: number;
  peakCount: number;
  peakFreq: Float64Array;
  peakVal: Float64Array;
}

export interface RenderStats {
  drawMs: number;
}

/** Inputs the renderer reads each draw. */
export interface DrawInput {
  settings: Settings;
  frame: Frame | null;
  view: ViewState;
  palette: Palette;
  layout: Layout;
  /** Wall-clock ms, for persistence decay. */
  now: number;
  /** Latest eye density (and other kept sections). */
  extras?: Extras;
}

const MAX_PEAKS = 6;

export class Renderer {
  readonly gl: WebGL2RenderingContext;
  private trace: { p: WebGLProgram; u: Uniforms<"uA" | "uB" | "uMinW" | "uYS" | "uYB" | "uThick" | "uFloor" | "uMode" | "uColor">; loc: number[] };
  private point: { p: WebGLProgram; u: Uniforms<"uS" | "uO" | "uSize" | "uColor" | "uRound">; loc: number };
  private grid: { p: WebGLProgram; u: Uniforms<"uCanvas" | "uSize" | "uColor">; loc: number };
  private tex: { p: WebGLProgram; u: Uniforms<"uTex"> };
  private quadColor: { p: WebGLProgram; u: Uniforms<"uColor"> };
  private eyeProg: { p: WebGLProgram; u: Uniforms<"uTex" | "uScale" | "uV" | "uColor" | "uHot"> };
  private vaoTrace: WebGLVertexArrayObject;
  private vaoPoint: WebGLVertexArrayObject;
  private vaoGrid: WebGLVertexArrayObject;
  private vaoEmpty: WebGLVertexArrayObject;

  private traceBufs: FloatBuffer[] = [];
  private traceCols = new Int32Array(MAX_TRACE_ID).fill(0);
  private samplesBufs: FloatBuffer[] = [];
  private samplesCount = new Int32Array(2);
  private xyBuf: FloatBuffer;
  private xyCount = 0;
  private specBuf: FloatBuffer;
  private gridBuf: FloatBuffer;
  private gridGeom: { yt: GridGeom | null; zoom: GridGeom | null; xy: GridGeom | null; fft: GridGeom | null; eye: GridGeom | null } = {
    yt: null,
    zoom: null,
    xy: null,
    fft: null,
    eye: null,
  };

  // Zoom view: one trace per channel (CH1, CH2, Math), with its own column mapping.
  private zoomBufs: FloatBuffer[] = [];
  private zoomCols = new Int32Array(3);
  private zoomStart = new Float64Array(3);
  private zoomStep = new Float64Array(3);
  // Mask envelope (min = lower, max = upper) and the failing columns as bars.
  private maskBuf: FloatBuffer;
  private maskCols = 0;
  private failBuf: FloatBuffer;
  private failScratch = new Float32Array(0);
  private failCount = 0;
  /** Columns of the last frame where the mask source left the envelope. */
  maskFailColumns = 0;
  // Eye density texture.
  private eyeTex: WebGLTexture | null = null;
  private eyeRef: SectionRef | null = null;
  private eyeW = 0;
  private eyeH = 0;
  private eyeScale = 1;
  private eyeV0 = 0;
  private eyeDv = 1;
  private colMask = new Float32Array(4);
  private colMaskEdge = new Float32Array(4);
  private colFail = new Float32Array(4);
  private gridKey = "";

  private uploadedFrame: Frame | null = null;
  readonly spectrum: SpectrumInfo = {
    valid: false,
    channel: 0,
    db: true,
    f0: 0,
    df: 1,
    bins: 0,
    fMax: 1,
    linTop: 1,
    peakCount: 0,
    peakFreq: new Float64Array(MAX_PEAKS),
    peakVal: new Float64Array(MAX_PEAKS),
  };

  // Persistence accumulation target.
  private accumTex: WebGLTexture | null = null;
  private accumFbo: WebGLFramebuffer | null = null;
  private accumW = 0;
  private accumH = 0;
  private accumFloat = false;
  private accumKey = new Float64Array(20);
  private accumKeyTmp = new Float64Array(20);
  private lastAccumAt = 0;
  private accumFrame: Frame | null = null;

  // Colour scratch (premultiplied), filled when the palette changes.
  private paletteName = "";
  private colCore: Float32Array[] = [];
  private colEnv: Float32Array[] = [];
  private colGlow: Float32Array[] = [];
  private colFill: Float32Array[] = [];
  private colDots: Float32Array[] = [];
  private colGrid = new Float32Array(4);
  private colTick = new Float32Array(4);
  private colAxis = new Float32Array(4);
  private colFrame = new Float32Array(4);
  private colDecay = new Float32Array(4);
  private hasFloatRT: boolean;

  constructor(readonly canvas: HTMLCanvasElement | OffscreenCanvas, opts: { preserveDrawingBuffer?: boolean } = {}) {
    const gl = canvas.getContext("webgl2", {
      antialias: true,
      alpha: false,
      premultipliedAlpha: true,
      preserveDrawingBuffer: opts.preserveDrawingBuffer ?? false,
      desynchronized: false,
      powerPreference: "high-performance",
    }) as WebGL2RenderingContext | null;
    if (!gl) throw new Error("WebGL2 is not available");
    this.gl = gl;
    this.hasFloatRT = !!gl.getExtension("EXT_color_buffer_float");

    const tp = compile(gl, TRACE_VS, COLOR_FS);
    this.trace = {
      p: tp,
      u: uniforms(gl, tp, ["uA", "uB", "uMinW", "uYS", "uYB", "uThick", "uFloor", "uMode", "uColor"] as const),
      loc: ["aMin0", "aMax0", "aMin1", "aMax1"].map((n) => gl.getAttribLocation(tp, n)),
    };
    const pp = compile(gl, POINT_VS, POINT_FS);
    this.point = { p: pp, u: uniforms(gl, pp, ["uS", "uO", "uSize", "uColor", "uRound"] as const), loc: gl.getAttribLocation(pp, "aP") };
    const gp = compile(gl, GRID_VS, COLOR_FS);
    this.grid = { p: gp, u: uniforms(gl, gp, ["uCanvas", "uSize", "uColor"] as const), loc: gl.getAttribLocation(gp, "aP") };
    const xp = compile(gl, QUAD_VS, TEX_FS);
    this.tex = { p: xp, u: uniforms(gl, xp, ["uTex"] as const) };
    const qp = compile(gl, QUAD_VS, COLOR_FS);
    this.quadColor = { p: qp, u: uniforms(gl, qp, ["uColor"] as const) };
    const ep = compile(gl, QUAD_VS, EYE_FS);
    this.eyeProg = { p: ep, u: uniforms(gl, ep, ["uTex", "uScale", "uV", "uColor", "uHot"] as const) };

    const vao = () => {
      const v = gl.createVertexArray();
      if (!v) throw new Error("createVertexArray failed");
      return v;
    };
    this.vaoTrace = vao();
    this.vaoPoint = vao();
    this.vaoGrid = vao();
    this.vaoEmpty = vao();

    for (let i = 0; i < MAX_TRACE_ID; i++) {
      const b = new FloatBuffer(gl);
      b.reserve(2 * 4096);
      this.traceBufs.push(b);
    }
    for (let i = 0; i < 2; i++) {
      const b = new FloatBuffer(gl);
      b.reserve(8192);
      this.samplesBufs.push(b);
    }
    this.xyBuf = new FloatBuffer(gl);
    this.xyBuf.reserve(8192);
    this.specBuf = new FloatBuffer(gl);
    this.specBuf.reserve(8192);
    this.gridBuf = new FloatBuffer(gl);
    for (let i = 0; i < 3; i++) {
      const b = new FloatBuffer(gl);
      b.reserve(2 * 4096);
      this.zoomBufs.push(b);
    }
    this.maskBuf = new FloatBuffer(gl);
    this.maskBuf.reserve(2 * 4096);
    this.failBuf = new FloatBuffer(gl);
    this.failBuf.reserve(2 * 4096);

    gl.bindVertexArray(this.vaoTrace);
    for (const l of this.trace.loc) {
      if (l < 0) continue;
      gl.enableVertexAttribArray(l);
      gl.vertexAttribDivisor(l, 1);
    }
    gl.bindVertexArray(this.vaoPoint);
    gl.enableVertexAttribArray(this.point.loc);
    gl.bindVertexArray(this.vaoGrid);
    gl.enableVertexAttribArray(this.grid.loc);
    gl.bindVertexArray(null);
  }

  get contextLost(): boolean {
    return this.gl.isContextLost();
  }

  dispose(): void {
    this.gl.getExtension("WEBGL_lose_context")?.loseContext();
  }

  private setPalette(p: Palette): void {
    if (p.name === this.paletteName) return;
    this.paletteName = p.name;
    const mk = (a: number) => [0, 1, 2, 3].map((i) => cssColor(p.channels[i] as string, a));
    this.colCore = mk(1);
    this.colEnv = mk(p.additive ? 0.42 : 0.35);
    this.colGlow = mk(p.glow);
    this.colFill = mk(p.additive ? 0.06 : 0.1);
    this.colDots = mk(1);
    const g = p.grid;
    const set = (out: Float32Array, a: number) => {
      out[0] = g[0] * a;
      out[1] = g[1] * a;
      out[2] = g[2] * a;
      out[3] = a;
    };
    set(this.colGrid, p.gridAlpha);
    set(this.colTick, p.tickAlpha);
    set(this.colAxis, p.axisAlpha);
    set(this.colFrame, p.gridAlpha * 1.6);
    cssColor(p.channels[3], p.additive ? 0.13 : 0.12, this.colMask);
    cssColor(p.channels[3], p.additive ? 0.5 : 0.6, this.colMaskEdge);
    cssColor(p.error, p.additive ? 0.2 : 0.16, this.colFail);
    this.accumKey.fill(NaN); // force a persistence clear
  }

  // ---- uploads ----

  private upload(f: Frame): void {
    this.uploadedFrame = f;
    this.traceCols.fill(0);
    this.samplesCount.fill(0);
    this.xyCount = 0;
    this.spectrum.valid = false;
    this.zoomCols.fill(0);
    this.maskCols = 0;
    this.failCount = 0;
    this.maskFailColumns = 0;
    const cols = f.columns;
    for (const s of f.sections) {
      if (s.kind === SectionKind.Trace && s.channel < MAX_TRACE_ID && s.count === cols * 2 && cols > 1) {
        (this.traceBufs[s.channel] as FloatBuffer).upload(f.data, s.offset, s.count);
        this.traceCols[s.channel] = cols;
      } else if (s.kind === SectionKind.Samples && s.channel < 2) {
        (this.samplesBufs[s.channel] as FloatBuffer).upload(f.data, s.offset, s.count);
        this.samplesCount[s.channel] = s.count >> 1;
      } else if (s.kind === SectionKind.Xy) {
        this.xyBuf.upload(f.data, s.offset, s.count);
        this.xyCount = s.count >> 1;
      } else if (s.kind === SectionKind.Spectrum && s.count > 4) {
        const bins = s.count - 2;
        this.specBuf.upload(f.data, s.offset + 2, bins);
        const sp = this.spectrum;
        sp.valid = true;
        sp.channel = s.channel;
        sp.db = (s.flags & SPECTRUM_DB) !== 0;
        sp.f0 = f.data[s.offset] as number;
        sp.df = f.data[s.offset + 1] as number;
        sp.bins = bins;
        sp.fMax = sp.f0 + sp.df * bins;
        this.findPeaks(f.data, s.offset + 2, bins);
      } else if (s.kind === SectionKind.ZoomTrace && s.channel < 3) {
        const z = zoomTraceView(f, s);
        if (!z || z.columns < 2) continue;
        (this.zoomBufs[s.channel] as FloatBuffer).upload(f.data, z.offset, z.columns * 2);
        this.zoomCols[s.channel] = z.columns;
        this.zoomStart[s.channel] = z.tStart;
        this.zoomStep[s.channel] = z.tStep;
      } else if (s.kind === SectionKind.Trace && s.channel === Chan.MASK && s.count === cols * 2 && cols > 1) {
        this.maskBuf.upload(f.data, s.offset, s.count);
        this.maskCols = cols;
      }
    }
  }

  /**
   * Columns where the mask source leaves the envelope become full-height
   * bars (NaN elsewhere, so the shader culls them).
   */
  private computeFails(f: Frame, src: number): void {
    this.failCount = 0;
    this.maskFailColumns = 0;
    const env = findSection(f, SectionKind.Trace, Chan.MASK);
    const tr = findSection(f, SectionKind.Trace, src);
    const cols = f.columns;
    if (!env || !tr || env.count !== cols * 2 || tr.count !== cols * 2) return;
    if (this.failScratch.length < cols * 2) this.failScratch = new Float32Array(cols * 2);
    const out = this.failScratch;
    const d = f.data;
    let n = 0;
    for (let i = 0; i < cols; i++) {
      const lo = d[env.offset + i] as number;
      const hi = d[env.offset + cols + i] as number;
      const mn = d[tr.offset + i] as number;
      const mx = d[tr.offset + cols + i] as number;
      const bad = Number.isFinite(lo) && Number.isFinite(hi) && Number.isFinite(mn) && (mn < lo || mx > hi);
      out[i] = bad ? -1e3 : NaN;
      out[cols + i] = bad ? 1e3 : NaN;
      if (bad) n++;
    }
    this.maskFailColumns = n;
    if (n === 0) return;
    this.failBuf.upload(out, 0, cols * 2);
    this.failCount = cols;
  }

  private uploadDensity(ref: SectionRef | null): void {
    if (ref === this.eyeRef) return;
    this.eyeRef = ref;
    if (!ref) return;
    const v = densityView(ref.frame, ref.sec);
    if (!v) {
      this.eyeRef = null;
      return;
    }
    const gl = this.gl;
    if (!this.eyeTex) {
      this.eyeTex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, this.eyeTex);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    }
    const d = ref.frame.data;
    let max = 0;
    for (let i = v.offset, e = v.offset + v.w * v.h; i < e; i++) if ((d[i] as number) > max) max = d[i] as number;
    gl.bindTexture(gl.TEXTURE_2D, this.eyeTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.R16F, v.w, v.h, 0, gl.RED, gl.FLOAT, d, v.offset);
    this.eyeW = v.w;
    this.eyeH = v.h;
    this.eyeScale = max > 0 ? 1 / max : 0;
    this.eyeV0 = v.v0;
    this.eyeDv = v.dv;
  }

  /** Strongest local maxima, spread out across the spectrum. */
  private findPeaks(d: Float32Array, off: number, n: number): void {
    const sp = this.spectrum;
    sp.peakCount = 0;
    let max = -Infinity;
    for (let i = 1; i < n; i++) if ((d[off + i] as number) > max) max = d[off + i] as number;
    if (!sp.db) {
      // Smooth the linear axis: grow at once, shrink slowly.
      const want = Math.max(1e-6, max * 1.15);
      sp.linTop = want > sp.linTop ? want : sp.linTop * 0.97 + want * 0.03;
    }
    const floor = sp.db ? max - 50 : max * 0.08;
    const minSep = Math.max(3, Math.floor(n / 80));
    for (let i = 2; i < n - 1; i++) {
      const v = d[off + i] as number;
      if (v < floor || v < (d[off + i - 1] as number) || v < (d[off + i + 1] as number)) continue;
      // Replace a nearby weaker peak or insert sorted by value.
      let near = -1;
      for (let k = 0; k < sp.peakCount; k++) if (Math.abs((sp.peakFreq[k] as number) - i) < minSep) near = k;
      if (near >= 0) {
        if (v > (sp.peakVal[near] as number)) {
          sp.peakVal[near] = v;
          sp.peakFreq[near] = i;
        }
        continue;
      }
      if (sp.peakCount < MAX_PEAKS) {
        sp.peakFreq[sp.peakCount] = i;
        sp.peakVal[sp.peakCount] = v;
        sp.peakCount++;
      } else {
        let weakest = 0;
        for (let k = 1; k < MAX_PEAKS; k++) if ((sp.peakVal[k] as number) < (sp.peakVal[weakest] as number)) weakest = k;
        if (v > (sp.peakVal[weakest] as number)) {
          sp.peakVal[weakest] = v;
          sp.peakFreq[weakest] = i;
        }
      }
    }
    // Sort by value (insertion sort, tiny n) and convert bin -> Hz.
    for (let a = 1; a < sp.peakCount; a++) {
      for (let b = a; b > 0 && (sp.peakVal[b] as number) > (sp.peakVal[b - 1] as number); b--) {
        const tv = sp.peakVal[b] as number;
        sp.peakVal[b] = sp.peakVal[b - 1] as number;
        sp.peakVal[b - 1] = tv;
        const tf = sp.peakFreq[b] as number;
        sp.peakFreq[b] = sp.peakFreq[b - 1] as number;
        sp.peakFreq[b - 1] = tf;
      }
    }
    for (let k = 0; k < sp.peakCount; k++) sp.peakFreq[k] = sp.f0 + (sp.peakFreq[k] as number) * sp.df;
  }

  // ---- graticule ----

  private buildGrid(l: Layout): void {
    const r = (x: Rect | null) => (x ? `${x.x},${x.y},${x.w},${x.h}` : "-");
    const key = `${l.width}x${l.height}:${r(l.yt)}:${r(l.zoom)}:${r(l.xy)}:${r(l.fft)}:${r(l.eye)}`;
    if (key === this.gridKey) return;
    this.gridKey = key;
    const v: number[] = [];
    const dpr = l.dpr;
    const mk = (r: Rect, nx: number, ny: number): GridGeom => {
      const px = (x: number) => Math.round(x) + 0.5;
      const lines: GridRange = { first: v.length / 2, count: 0 };
      for (let i = 1; i < nx; i++) {
        if (i === nx / 2) continue;
        const x = px(r.x + (r.w * i) / nx);
        v.push(x, r.y, x, r.y + r.h);
      }
      for (let j = 1; j < ny; j++) {
        if (j === ny / 2) continue;
        const y = px(r.y + (r.h * j) / ny);
        v.push(r.x, y, r.x + r.w, y);
      }
      lines.count = v.length / 2 - lines.first;
      // Sub-division dots along every division line (5 per division).
      const dots: GridRange = { first: v.length / 2, count: 0 };
      for (let i = 1; i < nx; i++) {
        if (i === nx / 2) continue;
        const x = px(r.x + (r.w * i) / nx);
        for (let k = 1; k < ny * 5; k++) if (k % 5 !== 0) v.push(x, px(r.y + (r.h * k) / (ny * 5)));
      }
      for (let j = 1; j < ny; j++) {
        if (j === ny / 2) continue;
        const y = px(r.y + (r.h * j) / ny);
        for (let k = 1; k < nx * 5; k++) if (k % 5 !== 0) v.push(px(r.x + (r.w * k) / (nx * 5)), y);
      }
      dots.count = v.length / 2 - dots.first;
      // Centre axes with ticks, and edge ticks.
      const axis: GridRange = { first: v.length / 2, count: 0 };
      const cx = px(r.x + r.w / 2);
      const cy = px(r.y + r.h / 2);
      v.push(cx, r.y, cx, r.y + r.h, r.x, cy, r.x + r.w, cy);
      const tl = 3 * dpr;
      for (let k = 1; k < nx * 5; k++) {
        const x = px(r.x + (r.w * k) / (nx * 5));
        const len = k % 5 === 0 ? tl * 1.8 : tl;
        v.push(x, cy - len, x, cy + len);
        v.push(x, r.y, x, r.y + len, x, r.y + r.h - len, x, r.y + r.h);
      }
      for (let k = 1; k < ny * 5; k++) {
        const y = px(r.y + (r.h * k) / (ny * 5));
        const len = k % 5 === 0 ? tl * 1.8 : tl;
        v.push(cx - len, y, cx + len, y);
        v.push(r.x, y, r.x + len, y, r.x + r.w - len, y, r.x + r.w, y);
      }
      axis.count = v.length / 2 - axis.first;
      const frame: GridRange = { first: v.length / 2, count: 0 };
      const x0 = px(r.x),
        x1 = px(r.x + r.w - 1),
        y0 = px(r.y),
        y1 = px(r.y + r.h - 1);
      v.push(x0, y0, x1, y0, x1, y0, x1, y1, x1, y1, x0, y1, x0, y1, x0, y0);
      frame.count = v.length / 2 - frame.first;
      return { lines, dots, axis, frame };
    };
    this.gridGeom.yt = mk(l.yt, DIV_X, DIV_Y);
    this.gridGeom.zoom = l.zoom ? mk(l.zoom, DIV_X, DIV_Y) : null;
    this.gridGeom.xy = l.xy ? mk(l.xy, DIV_Y, DIV_Y) : null;
    this.gridGeom.fft = l.fft ? mk(l.fft, DIV_X, FFT_DIV_Y) : null;
    this.gridGeom.eye = l.eye ? mk(l.eye, 8, DIV_Y) : null;
    const arr = new Float32Array(v);
    this.gridBuf.upload(arr, 0, arr.length);
  }

  private drawGrid(l: Layout, g: GridGeom): void {
    const gl = this.gl;
    gl.useProgram(this.grid.p);
    gl.bindVertexArray(this.vaoGrid);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.gridBuf.buf);
    gl.vertexAttribPointer(this.grid.loc, 2, gl.FLOAT, false, 0, 0);
    gl.uniform2f(this.grid.u.uCanvas, l.width, l.height);
    gl.uniform1f(this.grid.u.uSize, Math.max(1, Math.round(l.dpr)));
    gl.uniform4fv(this.grid.u.uColor, this.colGrid);
    gl.drawArrays(gl.LINES, g.lines.first, g.lines.count);
    gl.uniform4fv(this.grid.u.uColor, this.colTick);
    gl.drawArrays(gl.POINTS, g.dots.first, g.dots.count);
    gl.uniform4fv(this.grid.u.uColor, this.colAxis);
    gl.drawArrays(gl.LINES, g.axis.first, g.axis.count);
    gl.uniform4fv(this.grid.u.uColor, this.colFrame);
    gl.drawArrays(gl.LINES, g.frame.first, g.frame.count);
  }

  // ---- traces ----

  private setViewport(r: Rect, l: Layout): void {
    const gl = this.gl;
    const y = l.height - r.y - r.h;
    gl.viewport(r.x, y, r.w, r.h);
    gl.scissor(r.x, y, r.w, r.h);
  }

  private bindTrace(buf: FloatBuffer, cols: number, sameMinMax: boolean): void {
    const gl = this.gl;
    const [l0, l1, l2, l3] = this.trace.loc as [number, number, number, number];
    gl.bindVertexArray(this.vaoTrace);
    gl.bindBuffer(gl.ARRAY_BUFFER, buf.buf);
    const maxOff = sameMinMax ? 0 : cols * 4;
    gl.vertexAttribPointer(l0, 1, gl.FLOAT, false, 4, 0);
    gl.vertexAttribPointer(l1, 1, gl.FLOAT, false, 4, maxOff);
    gl.vertexAttribPointer(l2, 1, gl.FLOAT, false, 4, 4);
    gl.vertexAttribPointer(l3, 1, gl.FLOAT, false, 4, maxOff + 4);
  }

  /**
   * Draw one trace buffer. x01 of column i = a + i*b; y_ndc = v*ys + yb.
   * `pxW`/`pxH` are the target's size in device pixels.
   */
  private drawTrace(
    buf: FloatBuffer,
    cols: number,
    sameMinMax: boolean,
    a: number,
    b: number,
    ys: number,
    yb: number,
    pxW: number,
    pxH: number,
    dpr: number,
    colorIdx: number,
    p: Palette,
    floor = NaN,
  ): void {
    const gl = this.gl;
    const u = this.trace.u;
    gl.useProgram(this.trace.p);
    this.bindTrace(buf, cols, sameMinMax);
    gl.uniform1f(u.uA, a);
    gl.uniform1f(u.uB, b);
    gl.uniform1f(u.uMinW, 1 / pxW);
    gl.uniform1f(u.uYS, ys);
    gl.uniform1f(u.uYB, yb);
    const n = cols - 1;
    const thick = (0.8 * dpr) / pxH; // half-thickness in NDC (≈1.6 CSS px line)
    if (!Number.isNaN(floor)) {
      gl.uniform1i(u.uMode, 2);
      gl.uniform1f(u.uFloor, floor);
      gl.uniform1f(u.uThick, 0);
      gl.uniform4fv(u.uColor, this.colFill[colorIdx] as Float32Array);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, n);
    }
    if (p.glow > 0 && Number.isNaN(floor)) {
      gl.blendFunc(gl.ONE, gl.ONE);
      gl.uniform1i(u.uMode, 1);
      gl.uniform1f(u.uThick, thick * 3.2);
      gl.uniform4fv(u.uColor, this.colGlow[colorIdx] as Float32Array);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, n);
      gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    }
    if (!sameMinMax) {
      gl.uniform1i(u.uMode, 0);
      gl.uniform1f(u.uThick, (0.5 * dpr) / pxH);
      gl.uniform4fv(u.uColor, this.colEnv[colorIdx] as Float32Array);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, cols >= 1 ? 4 : 0, cols);
    }
    gl.uniform1i(u.uMode, 1);
    gl.uniform1f(u.uThick, thick);
    gl.uniform4fv(u.uColor, this.colCore[colorIdx] as Float32Array);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, n);
  }

  private drawPoints(buf: FloatBuffer, count: number, sx: number, sy: number, ox: number, oy: number, size: number, color: Float32Array, mode: number): void {
    const gl = this.gl;
    gl.useProgram(this.point.p);
    gl.bindVertexArray(this.vaoPoint);
    gl.bindBuffer(gl.ARRAY_BUFFER, buf.buf);
    gl.vertexAttribPointer(this.point.loc, 2, gl.FLOAT, false, 8, 0);
    gl.uniform2f(this.point.u.uS, sx, sy);
    gl.uniform2f(this.point.u.uO, ox, oy);
    gl.uniform1f(this.point.u.uSize, size);
    gl.uniform1i(this.point.u.uRound, mode === gl.POINTS ? 1 : 0);
    gl.uniform4fv(this.point.u.uColor, color);
    gl.drawArrays(mode, 0, count);
  }

  /** Horizontal mapping of the frame's columns onto the current view (optimistic timebase). */
  private columnMap(f: Frame, s: Settings): { a: number; b: number } {
    if (f.flags & FrameFlag.ROLL) {
      return { a: 0.5 / f.columns, b: 1 / f.columns };
    }
    const left = screenLeft(s);
    const span = screenSpan(s);
    return { a: (f.tStart - left) / span, b: f.tStep / span };
  }

  private drawLiveTraces(f: Frame, s: Settings, view: ViewState, p: Palette, pxW: number, pxH: number, dpr: number): void {
    const { a, b } = this.columnMap(f, s);
    const order: number[] = view.selected === 0 ? [2, 1, 0] : view.selected === 1 ? [2, 0, 1] : [1, 0, 2];
    for (const ch of order) {
      const cols = this.traceCols[ch] as number;
      if (!cols) continue;
      let vpd: number, off: number;
      if (ch === 2) {
        if (!s.math.enabled) continue;
        vpd = s.math.voltsPerDiv;
        off = s.math.offset;
      } else {
        const c = s.channels[ch as 0 | 1];
        if (!c.enabled) continue;
        vpd = c.voltsPerDiv;
        off = c.offset;
      }
      const ys = 1 / ((DIV_Y / 2) * vpd);
      const dots = s.display.interpolation === "dots" && ch < 2 && (this.samplesCount[ch] as number) > 0;
      if (!dots) this.drawTrace(this.traceBufs[ch] as FloatBuffer, cols, false, a, b, ys, off * ys, pxW, pxH, dpr, ch, p);
      if (ch < 2 && (this.samplesCount[ch] as number) > 0) {
        // Real sample points: x_ndc = (t - left)/span*2 - 1.
        const left = f.flags & FrameFlag.ROLL ? f.tStart - f.tStep / 2 : screenLeft(s);
        const span = f.flags & FrameFlag.ROLL ? f.tStep * f.columns : screenSpan(s);
        const size = (dots ? 4 : 3.4) * dpr;
        this.drawPoints(this.samplesBufs[ch] as FloatBuffer, this.samplesCount[ch] as number, 2 / span, ys, -2 * (left / span) - 1, off * ys, size, this.colDots[ch] as Float32Array, this.gl.POINTS);
      }
    }
  }

  private drawRefs(f: Frame, s: Settings, view: ViewState, p: Palette, pxW: number, pxH: number, dpr: number): void {
    const { a, b } = this.columnMap(f, s);
    for (let slot = 0; slot < REF_SLOTS; slot++) {
      const id = Chan.REF_BASE + slot;
      const cols = this.traceCols[id] as number;
      const info = view.refs[slot];
      if (!cols) continue;
      const vpd = info?.voltsPerDiv ?? 1;
      const off = info?.offset ?? 0;
      const ys = 1 / ((DIV_Y / 2) * vpd);
      this.drawTrace(this.traceBufs[id] as FloatBuffer, cols, false, a, b, ys, off * ys, pxW, pxH, dpr, 3, p);
    }
  }

  // ---- persistence ----

  private ensureAccum(w: number, h: number): void {
    if (this.accumTex && w === this.accumW && h === this.accumH) return;
    const gl = this.gl;
    if (this.accumTex) gl.deleteTexture(this.accumTex);
    if (this.accumFbo) gl.deleteFramebuffer(this.accumFbo);
    const tex = gl.createTexture();
    const fbo = gl.createFramebuffer();
    if (!tex || !fbo) return;
    gl.bindTexture(gl.TEXTURE_2D, tex);
    this.accumFloat = this.hasFloatRT;
    if (this.accumFloat) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, w, h, 0, gl.RGBA, gl.HALF_FLOAT, null);
    else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
    if (this.accumFloat && gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) {
      this.accumFloat = false;
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    }
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    this.accumTex = tex;
    this.accumFbo = fbo;
    this.accumW = w;
    this.accumH = h;
    this.accumFrame = null;
  }

  /** Anything that moves traces on screen invalidates the accumulated image. */
  private accumViewChanged(s: Settings, l: Layout): boolean {
    const k = this.accumKeyTmp;
    k[0] = s.channels[0].voltsPerDiv;
    k[1] = s.channels[0].offset;
    k[2] = s.channels[1].voltsPerDiv;
    k[3] = s.channels[1].offset;
    k[4] = s.timebase.secPerDiv;
    k[5] = s.timebase.delay;
    k[6] = s.trigger.position;
    k[7] = s.math.voltsPerDiv;
    k[8] = s.math.offset;
    k[9] = s.display.xy ? 1 : 0;
    k[10] = l.yt.w;
    k[11] = l.yt.h;
    k[12] = (s.channels[0].enabled ? 1 : 0) + (s.channels[1].enabled ? 2 : 0) + (s.math.enabled ? 4 : 0);
    k[13] = s.display.persistence;
    k[14] = s.display.interpolation === "dots" ? 1 : 0;
    let changed = false;
    for (let i = 0; i < 15; i++) {
      if (k[i] !== this.accumKey[i]) changed = true;
      this.accumKey[i] = k[i] as number;
    }
    return changed;
  }

  clearPersistence(): void {
    this.accumKey.fill(NaN);
  }

  // ---- main ----

  draw(input: DrawInput): void {
    const { settings: s, frame: f, view, palette: p, layout: l } = input;
    const gl = this.gl;
    if (gl.isContextLost()) return;
    this.setPalette(p);
    if (f && f !== this.uploadedFrame) {
      this.upload(f);
      if (s.analysis?.mask.enabled) this.computeFails(f, s.analysis.mask.source);
    }
    this.uploadDensity(input.extras?.density ?? null);
    this.buildGrid(l);

    gl.disable(gl.DEPTH_TEST);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.viewport(0, 0, l.width, l.height);
    gl.disable(gl.SCISSOR_TEST);
    gl.clearColor(p.screen[0], p.screen[1], p.screen[2], 1);
    gl.clear(gl.COLOR_BUFFER_BIT);

    const showYt = !s.display.xy;
    if (showYt && this.gridGeom.yt) this.drawGrid(l, this.gridGeom.yt);
    if (l.xy && this.gridGeom.xy) this.drawGrid(l, this.gridGeom.xy);
    if (l.fft && this.gridGeom.fft) this.drawGrid(l, this.gridGeom.fft);
    if (l.zoom && this.gridGeom.zoom) this.drawGrid(l, this.gridGeom.zoom);
    if (l.eye && this.gridGeom.eye) this.drawGrid(l, this.gridGeom.eye);

    gl.enable(gl.SCISSOR_TEST);
    const dpr = l.dpr;

    if (f && showYt) {
      this.setViewport(l.yt, l);
      if (s.analysis?.mask.enabled) this.drawMask(f, s, l.yt, dpr);
      this.drawRefs(f, s, view, p, l.yt.w, l.yt.h, dpr);
      const persist = s.display.persistence !== 0;
      if (persist) this.drawPersistent(f, s, view, p, l, input.now);
      else this.drawLiveTraces(f, s, view, p, l.yt.w, l.yt.h, dpr);
    }

    if (f && l.xy && this.xyCount > 1) {
      this.setViewport(l.xy, l);
      const a = s.channels[0];
      const b = s.channels[1];
      const sx = 1 / ((DIV_Y / 2) * a.voltsPerDiv);
      const sy = 1 / ((DIV_Y / 2) * b.voltsPerDiv);
      const persist = s.display.persistence !== 0;
      if (persist) {
        this.drawPersistentXy(f, s, p, l, input.now, sx, sy);
      } else {
        this.drawXy(sx, sy, a.offset * sx, b.offset * sy, p, dpr);
      }
    }

    if (f && l.zoom) {
      this.setViewport(l.zoom, l);
      this.drawZoom(s, view, p, l.zoom, dpr);
    }

    if (f && l.fft && this.spectrum.valid) {
      this.setViewport(l.fft, l);
      this.drawSpectrum(p, l.fft, dpr);
    }

    if (l.eye && this.eyeRef && this.eyeTex) {
      this.setViewport(l.eye, l);
      this.drawEye(s, p);
    }

    gl.disable(gl.SCISSOR_TEST);
    gl.bindVertexArray(null);
  }

  /** The zoom view: zoom traces mapped by their own t_start/t_step onto the (optimistic) zoom window. */
  private drawZoom(s: Settings, view: ViewState, p: Palette, r: Rect, dpr: number): void {
    const win = zoomWindow(s);
    const order: number[] = view.selected === 0 ? [2, 1, 0] : view.selected === 1 ? [2, 0, 1] : [1, 0, 2];
    for (const ch of order) {
      const cols = this.zoomCols[ch] as number;
      if (!cols) continue;
      if (ch === 2 ? !s.math.enabled : !s.channels[ch as 0 | 1].enabled) continue;
      const { vpd, offset } = channelScale(s, ch);
      const ys = 1 / ((DIV_Y / 2) * vpd);
      const a = ((this.zoomStart[ch] as number) - win.left) / win.span;
      const b = (this.zoomStep[ch] as number) / win.span;
      this.drawTrace(this.zoomBufs[ch] as FloatBuffer, cols, false, a, b, ys, offset * ys, r.w, r.h, dpr, ch, p);
    }
  }

  /** Mask: the allowed band, its edges, and full-height bars where the source left it. */
  private drawMask(f: Frame, s: Settings, r: Rect, dpr: number): void {
    const { a, b } = this.columnMap(f, s);
    if (this.failCount) {
      this.drawBand(this.failBuf, this.failCount, a, b, 1, 0, this.colFail, r.w);
    }
    if (!this.maskCols) return;
    const { vpd, offset } = channelScale(s, s.analysis.mask.source);
    const ys = 1 / ((DIV_Y / 2) * vpd);
    this.drawBand(this.maskBuf, this.maskCols, a, b, ys, offset * ys, this.colMask, r.w);
    // Edges: the lower then the upper bound as thin lines.
    const gl = this.gl;
    const u = this.trace.u;
    const thick = (0.5 * dpr) / r.h;
    for (const off of [0, this.maskCols * 4]) {
      const [l0, l1, l2, l3] = this.trace.loc as [number, number, number, number];
      gl.bindVertexArray(this.vaoTrace);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.maskBuf.buf);
      gl.vertexAttribPointer(l0, 1, gl.FLOAT, false, 4, off);
      gl.vertexAttribPointer(l1, 1, gl.FLOAT, false, 4, off);
      gl.vertexAttribPointer(l2, 1, gl.FLOAT, false, 4, off + 4);
      gl.vertexAttribPointer(l3, 1, gl.FLOAT, false, 4, off + 4);
      gl.uniform1i(u.uMode, 1);
      gl.uniform1f(u.uThick, thick);
      gl.uniform4fv(u.uColor, this.colMaskEdge);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, this.maskCols - 1);
    }
  }

  /** Filled [min, max] bars per column, no line or glow. */
  private drawBand(buf: FloatBuffer, cols: number, a: number, b: number, ys: number, yb: number, color: Float32Array, pxW: number): void {
    const gl = this.gl;
    const u = this.trace.u;
    gl.useProgram(this.trace.p);
    this.bindTrace(buf, cols, false);
    gl.uniform1f(u.uA, a);
    gl.uniform1f(u.uB, b);
    gl.uniform1f(u.uMinW, 1 / pxW);
    gl.uniform1f(u.uYS, ys);
    gl.uniform1f(u.uYB, yb);
    gl.uniform1i(u.uMode, 0);
    gl.uniform1f(u.uThick, 0);
    gl.uniform4fv(u.uColor, color);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, cols);
  }

  /** Eye density, mapped onto the source channel's ±4 div. */
  private drawEye(s: Settings, p: Palette): void {
    const gl = this.gl;
    const src = s.analysis.eye.source;
    const { vpd, offset } = channelScale(s, src);
    const vBottom = -4 * vpd - offset;
    const vTop = 4 * vpd - offset;
    const span = this.eyeH * this.eyeDv;
    gl.useProgram(this.eyeProg.p);
    gl.bindVertexArray(this.vaoEmpty);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.eyeTex);
    const u = this.eyeProg.u;
    gl.uniform1i(u.uTex, 0);
    gl.uniform1f(u.uScale, this.eyeScale);
    gl.uniform2f(u.uV, (vBottom - this.eyeV0) / span, (vTop - this.eyeV0) / span);
    const c = hexToRgb(p.channels[src] as string);
    gl.uniform3f(u.uColor, c[0], c[1], c[2]);
    if (p.additive) gl.uniform3f(u.uHot, 1, 1, 1);
    else gl.uniform3f(u.uHot, 0.1, 0.1, 0.12);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    void this.eyeW;
  }

  private drawXy(sx: number, sy: number, ox: number, oy: number, p: Palette, dpr: number): void {
    const gl = this.gl;
    const col = p.glow > 0 ? (this.colEnv[0] as Float32Array) : (this.colCore[0] as Float32Array);
    this.drawPoints(this.xyBuf, this.xyCount, sx, sy, ox, oy, 1, col, gl.LINE_STRIP);
    this.drawPoints(this.xyBuf, this.xyCount, sx, sy, ox, oy, 2.2 * dpr, this.colCore[0] as Float32Array, gl.POINTS);
  }

  private beginAccum(f: Frame, s: Settings, l: Layout, now: number, w: number, h: number): boolean {
    const gl = this.gl;
    this.ensureAccum(w, h);
    if (!this.accumFbo || !this.accumTex) return false;
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.accumFbo);
    gl.disable(gl.SCISSOR_TEST);
    gl.viewport(0, 0, w, h);
    const changed = this.accumViewChanged(s, l);
    if (changed) {
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT);
      this.accumFrame = null;
    }
    const isNew = f !== this.accumFrame;
    if (isNew) {
      // Exponential decay since the last accumulated frame.
      const tau = s.display.persistence;
      if (tau > 0 && this.accumFrame) {
        const dt = Math.min(5, Math.max(0, (now - this.lastAccumAt) / 1000));
        const k = Math.exp(-dt / tau);
        gl.useProgram(this.quadColor.p);
        gl.bindVertexArray(this.vaoEmpty);
        gl.blendFunc(gl.ZERO, gl.SRC_ALPHA);
        this.colDecay[0] = 0;
        this.colDecay[1] = 0;
        this.colDecay[2] = 0;
        this.colDecay[3] = k;
        gl.uniform4fv(this.quadColor.u.uColor, this.colDecay);
        gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
        if (!this.accumFloat) {
          // 8-bit targets stall at small values; nibble them away.
          gl.blendEquation(gl.FUNC_REVERSE_SUBTRACT);
          gl.blendFunc(gl.ONE, gl.ONE);
          const e = 1.5 / 255;
          this.colDecay[0] = e;
          this.colDecay[1] = e;
          this.colDecay[2] = e;
          this.colDecay[3] = e;
          gl.uniform4fv(this.quadColor.u.uColor, this.colDecay);
          gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
          gl.blendEquation(gl.FUNC_ADD);
        }
        gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      }
      this.lastAccumAt = now;
      this.accumFrame = f;
    }
    return isNew;
  }

  private endAccum(r: Rect, l: Layout): void {
    const gl = this.gl;
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.enable(gl.SCISSOR_TEST);
    this.setViewport(r, l);
    gl.useProgram(this.tex.p);
    gl.bindVertexArray(this.vaoEmpty);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.accumTex);
    gl.uniform1i(this.tex.u.uTex, 0);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  private drawPersistent(f: Frame, s: Settings, view: ViewState, p: Palette, l: Layout, now: number): void {
    const r = l.yt;
    if (this.beginAccum(f, s, l, now, r.w, r.h)) this.drawLiveTraces(f, s, view, p, r.w, r.h, l.dpr);
    this.endAccum(r, l);
  }

  private drawPersistentXy(f: Frame, s: Settings, p: Palette, l: Layout, now: number, sx: number, sy: number): void {
    const r = l.xy as Rect;
    if (this.beginAccum(f, s, l, now, r.w, r.h)) this.drawXy(sx, sy, s.channels[0].offset * sx, s.channels[1].offset * sy, p, l.dpr);
    this.endAccum(r, l);
  }

  private drawSpectrum(p: Palette, r: Rect, dpr: number): void {
    const sp = this.spectrum;
    if (sp.bins < 2) return;
    const a = sp.f0 / sp.fMax;
    const b = sp.df / sp.fMax;
    let ys: number, yb: number, floor: number;
    if (sp.db) {
      const range = FFT_DIV_Y * FFT_DB_PER_DIV;
      const mid = FFT_DB_TOP - range / 2;
      ys = 2 / range;
      yb = -mid * ys;
      floor = FFT_DB_TOP - range;
    } else {
      ys = 2 / sp.linTop;
      yb = -1;
      floor = 0;
    }
    const color = Math.min(sp.channel, 2);
    this.drawTrace(this.specBuf, sp.bins, true, a, b, ys, yb, r.w, r.h, dpr, color, p, floor);
  }

  /** Value of a trace at a given time (mid of the column's min/max), from the uploaded frame. */
  sampleAt(f: Frame | null, ch: number, t: number): number | null {
    if (!f) return null;
    const sec = findSection(f, SectionKind.Trace, ch);
    if (!sec) return null;
    const i = Math.round((t - f.tStart) / f.tStep);
    if (i < 0 || i >= f.columns) return null;
    const mn = f.data[sec.offset + i] as number;
    const mx = f.data[sec.offset + f.columns + i] as number;
    const v = (mn + mx) / 2;
    return Number.isFinite(v) ? v : null;
  }
}
