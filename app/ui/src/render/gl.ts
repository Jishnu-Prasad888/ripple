// Minimal WebGL2 helpers.

export function compile(gl: WebGL2RenderingContext, vs: string, fs: string): WebGLProgram {
  const mk = (type: number, src: string) => {
    const s = gl.createShader(type);
    if (!s) throw new Error("createShader failed");
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS) && !gl.isContextLost()) {
      throw new Error(`shader compile: ${gl.getShaderInfoLog(s) ?? ""}`);
    }
    return s;
  };
  const p = gl.createProgram();
  if (!p) throw new Error("createProgram failed");
  gl.attachShader(p, mk(gl.VERTEX_SHADER, vs));
  gl.attachShader(p, mk(gl.FRAGMENT_SHADER, fs));
  gl.linkProgram(p);
  if (!gl.getProgramParameter(p, gl.LINK_STATUS) && !gl.isContextLost()) {
    throw new Error(`program link: ${gl.getProgramInfoLog(p) ?? ""}`);
  }
  return p;
}

export type Uniforms<K extends string> = Record<K, WebGLUniformLocation | null>;

export function uniforms<K extends string>(gl: WebGL2RenderingContext, p: WebGLProgram, names: readonly K[]): Uniforms<K> {
  const out = {} as Uniforms<K>;
  for (const n of names) out[n] = gl.getUniformLocation(p, n);
  return out;
}

/** A dynamic float buffer that grows (rarely) and is otherwise updated in place. */
export class FloatBuffer {
  readonly buf: WebGLBuffer;
  capacity = 0; // floats

  constructor(private gl: WebGL2RenderingContext) {
    const b = gl.createBuffer();
    if (!b) throw new Error("createBuffer failed");
    this.buf = b;
  }

  /** Ensure room for `n` floats (reallocates only when growing). */
  reserve(n: number): void {
    if (n <= this.capacity) return;
    const gl = this.gl;
    let cap = Math.max(1024, this.capacity);
    while (cap < n) cap *= 2;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buf);
    gl.bufferData(gl.ARRAY_BUFFER, cap * 4, gl.DYNAMIC_DRAW);
    this.capacity = cap;
  }

  /** Upload `count` floats from `src` starting at element `srcOffset`. */
  upload(src: Float32Array, srcOffset: number, count: number): void {
    // Slack so instanced attributes reading "the next column" never fetch out of range.
    this.reserve(count + 8);
    const gl = this.gl;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buf);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, src, srcOffset, count);
  }
}

export function cssColor(hex: string, alpha = 1, out: Float32Array = new Float32Array(4)): Float32Array {
  const n = parseInt(hex.slice(1), 16);
  // Premultiplied.
  out[0] = (((n >> 16) & 255) / 255) * alpha;
  out[1] = (((n >> 8) & 255) / 255) * alpha;
  out[2] = ((n & 255) / 255) * alpha;
  out[3] = alpha;
  return out;
}
