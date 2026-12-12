import { expect, test } from "bun:test";

// Native tests need the platform OpenGL implementation (CGL, system EGL or WGL).
// Missing libraries on macOS/Linux are a failure unless explicitly opted out. Windows
// drivers vary by machine, so those tests run when GPUIJS_NATIVE_WEBGL=1 or when
// GPUIJS_OPENGL names a driver such as a Mesa opengl32.dll.
const windowsEnabled = process.platform === "win32"
  && (process.env.GPUIJS_NATIVE_WEBGL === "1" || Boolean(process.env.GPUIJS_OPENGL));
const glTest = (process.platform === "darwin" || process.platform === "linux" || windowsEnabled)
  && process.env.GPUIJS_SKIP_NATIVE_WEBGL !== "1" ? test : test.skip;
import { createWebGLContext, translateShader, type GLCanvas, type WebGLProgram, type WebGLRenderingContext, type WebGL2RenderingContext } from "./webgl.ts";

// A stand-in <canvas>: what a context reads of its element.
function canvas(width: number, height: number) {
  const el = { width, height, painted: 0, dom: { paint: (_node: GLCanvas) => el.painted++ } };
  return el;
}

type TestContext = WebGLRenderingContext | WebGL2RenderingContext;

function program(gl: TestContext, vs: string, fs: string) {
  const p = gl.createProgram();
  if (!p) throw new Error("could not create a WebGL program");
  for (const [type, src] of [[gl.VERTEX_SHADER, vs], [gl.FRAGMENT_SHADER, fs]] as const) {
    const s = gl.createShader(type);
    if (!s) throw new Error("could not create a WebGL shader");
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
    gl.attachShader(p, s);
  }
  gl.linkProgram(p);
  if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p));
  gl.useProgram(p);
  return p;
}

// A triangle over the left half of clip space: x from -1 to 0.
function leftHalf(gl: TestContext, p: WebGLProgram) {
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 0, -1, -1, 3, 0, 3, 0, -1, -1, 3]), gl.STATIC_DRAW);
  const at = gl.getAttribLocation(p, "position");
  gl.enableVertexAttribArray(at);
  gl.vertexAttribPointer(at, 2, gl.FLOAT, false, 0, 0);
}
const pixel = ({ width, data }: { width: number; data: Uint8Array }, x: number, y: number) => [...data.subarray((y * width + x) * 4, (y * width + x) * 4 + 4)];

glTest("WebGL2 draws ESSL 3.00 into the canvas's buffer, read back top row first", () => {
  const el = canvas(4, 2);
  const gl = createWebGLContext(el, "webgl2", { antialias: false });
  expect(String(gl.getParameter(gl.VERSION))).toStartWith("WebGL 2.0");
  const viewport = gl.getParameter(gl.VIEWPORT);
  if (!(viewport instanceof Int32Array)) throw new Error("expected integer viewport bounds");
  expect([...viewport]).toEqual([0, 0, 4, 2]);
  const p = program(
    gl,
    "#version 300 es\nin vec2 position; void main() { gl_Position = vec4(position, 0.0, 1.0); }",
    "#version 300 es\nprecision highp float; uniform vec4 color; out vec4 outColor; void main() { outColor = color; }",
  );
  leftHalf(gl, p);
  gl.uniform4f(gl.getUniformLocation(p, "color"), 1, 0, 0, 1);
  gl.clearColor(0, 0, 1, 1);
  gl.clear(gl.COLOR_BUFFER_BIT);
  gl.drawArrays(gl.TRIANGLES, 0, 6);
  expect(gl.getError()).toBe(gl.NO_ERROR);
  expect(el.painted).toBe(2);
  const shot = gl._snapshot();
  expect([pixel(shot, 0, 0), pixel(shot, 3, 1)]).toEqual([[255, 0, 0, 255], [0, 0, 255, 255]]);
  // Drawing into a framebuffer of its own isn't the canvas's.
  gl.bindFramebuffer(gl.FRAMEBUFFER, gl.createFramebuffer());
  gl.clear(gl.COLOR_BUFFER_BIT);
  expect(el.painted).toBe(2);
  expect(gl.getParameter(gl.FRAMEBUFFER_BINDING)).not.toBeNull();
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  expect(gl.getParameter(gl.FRAMEBUFFER_BINDING)).toBeNull();
});

glTest("WebGL1: ESSL 1.00, a vertex array object from its extension, and a flipped luminance texture", () => {
  const el = canvas(2, 2);
  const gl = createWebGLContext(el, "webgl", { antialias: true });
  expect(gl.getContextAttributes().antialias).toBe(true);
  const vao = gl.getExtension("OES_vertex_array_object");
  if (!vao) throw new Error("expected OES_vertex_array_object");
  vao.bindVertexArrayOES(vao.createVertexArrayOES());
  const p = program(
    gl,
    "attribute vec2 position; varying vec2 uv; void main() { uv = position * 0.5 + 0.5; gl_Position = vec4(position, 0.0, 1.0); }",
    "precision mediump float; varying vec2 uv; uniform sampler2D tex; void main() { gl_FragColor = texture2D(tex, uv); }",
  );
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(gl.getAttribLocation(p, "position"), 2, gl.FLOAT, false, 0, 0);
  // Rows top first, as an image: flipped, the top row lands at the top of the texture (v = 1).
  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
  gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.LUMINANCE, 2, 2, 0, gl.LUMINANCE, gl.UNSIGNED_BYTE, new Uint8Array([255, 255, 0, 0]));
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.drawArrays(gl.TRIANGLES, 0, 3);
  expect(gl.getError()).toBe(gl.NO_ERROR);
  const shot = gl._snapshot();
  expect([pixel(shot, 0, 0), pixel(shot, 0, 1)]).toEqual([[255, 255, 255, 255], [0, 0, 0, 255]]);
  // readPixels reads the multisampled buffer resolved, bottom row first as in GL.
  const out = new Uint8Array(4);
  gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, out);
  expect([...out]).toEqual([0, 0, 0, 255]);
  // Specified again as RGBA, it samples every channel: the luminance swizzle is gone.
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array([10, 20, 30, 255]));
  gl.drawArrays(gl.TRIANGLES, 0, 3);
  expect(pixel(gl._snapshot(), 0, 0)).toEqual([10, 20, 30, 255]);
  // Resizing the canvas resizes the drawing buffer.
  el.width = 3;
  gl._resizeDrawingBuffer();
  expect([gl.drawingBufferWidth, gl._snapshot().width]).toEqual([3, 3]);
});

glTest("switching contexts isolates frames and resetting a canvas preserves GL state", () => {
  const a = createWebGLContext(canvas(2, 2), "webgl2", { antialias: false, stencil: true });
  const b = createWebGLContext(canvas(2, 2), "webgl2", { antialias: true });
  a.clearColor(1, 0, 0, 1);
  a.clear(a.COLOR_BUFFER_BIT);
  b.clearColor(0, 1, 0, 1);
  b.clear(b.COLOR_BUFFER_BIT);
  expect(pixel(a._snapshot(), 1, 1)).toEqual([255, 0, 0, 255]);
  expect(pixel(b._snapshot(), 1, 1)).toEqual([0, 255, 0, 255]);

  a.drawBuffers([a.NONE]);
  a.enable(a.SCISSOR_TEST);
  a.scissor(0, 0, 1, 1);
  a.colorMask(true, false, true, false);
  a.depthMask(false);
  a.stencilMaskSeparate(a.FRONT, 3);
  a.stencilMaskSeparate(a.BACK, 5);
  const read = a.createFramebuffer();
  const draw = a.createFramebuffer();
  a.bindFramebuffer(a.READ_FRAMEBUFFER, read);
  a.bindFramebuffer(a.DRAW_FRAMEBUFFER, draw);

  a._resizeDrawingBuffer(true); // Same-size width/height assignment.
  expect(a.getParameter(a.READ_FRAMEBUFFER_BINDING)).toBe(read);
  expect(a.getParameter(a.DRAW_FRAMEBUFFER_BINDING)).toBe(draw);
  expect(a.getParameter(a.COLOR_WRITEMASK)).toEqual([true, false, true, false]);
  expect(a.getParameter(a.DEPTH_WRITEMASK)).toBe(false);
  expect(a.getParameter(a.STENCIL_WRITEMASK)).toBe(3);
  expect(a.getParameter(a.STENCIL_BACK_WRITEMASK)).toBe(5);
  expect(a.isEnabled(a.SCISSOR_TEST)).toBe(true);

  expect([...a._snapshot().data]).toEqual(Array(16).fill(0));
  expect(pixel(b._snapshot(), 1, 1)).toEqual([0, 255, 0, 255]);
  b._resizeDrawingBuffer(true);
  expect([...b._snapshot().data]).toEqual(Array(16).fill(0));
  expect(a.getError()).toBe(a.NO_ERROR);
  expect(b.getError()).toBe(b.NO_ERROR);
});

test("ESSL 1.00 becomes GLSL 4.10 core", () => {
  const fs = translateShader("#extension GL_OES_standard_derivatives : enable\nprecision mediump float;\nvoid main() { gl_FragData[1] = texture2D(t, uv); gl_FragDepthEXT = 0.5; }", false);
  expect(fs).toStartWith("#version 410 core\n#define gpuijs_GL_ES 1\n#define gpuijs_GL_FRAGMENT_PRECISION_HIGH 1\n#define varying in\n");
  expect(fs).toContain("layout(location = 1) out vec4 gpuijs_FragData1;");
  expect(fs).toContain("gpuijs_FragData1 = texture2D(t, uv); gl_FragDepth = 0.5;");
  expect(fs).not.toContain("#extension");
  expect(translateShader("#version 300 es\nprecision highp sampler2DArray;\nout vec4 c;", false)).toBe("#version 410 core\n#define gpuijs_GL_ES 1\n#define gpuijs_GL_FRAGMENT_PRECISION_HIGH 1\n\n\nout vec4 c;");
});
