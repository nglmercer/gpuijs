// The WebGL shim translates shaders to desktop GLSL, so Linux uses desktop OpenGL
// through EGL (not the EGL OpenGL ES API). The GPUI window is in a different process.
import { CFunction, CString, FFIType, dlopen, ptr, type Pointer } from "bun:ffi";

export const MAC_OPENGL = "/System/Library/Frameworks/OpenGL.framework/OpenGL";

export interface NativeContext {
  makeCurrent(): void;
  destroy(): void;
}

function openCGL() {
  return dlopen(MAC_OPENGL, {
    CGLChoosePixelFormat: { args: ["ptr", "ptr", "ptr"], returns: "i32" },
    CGLCreateContext: { args: ["ptr", "ptr", "ptr"], returns: "i32" },
    CGLSetCurrentContext: { args: ["ptr"], returns: "i32" },
    CGLGetCurrentContext: { args: [], returns: "ptr" },
    CGLDestroyContext: { args: ["ptr"], returns: "i32" },
    CGLDestroyPixelFormat: { args: ["ptr"], returns: "i32" },
  }).symbols;
}

let cgl: ReturnType<typeof openCGL> | undefined;
function createCGL(): NativeContext {
  const api = (cgl ??= openCGL());
  // macOS returns a 4.1 context for the 3.2+ desktop core profile.
  let attrs = new Int32Array([99 /* OpenGLProfile */, 0x3200, 73 /* Accelerated */, 96 /* AllowOfflineRenderers */, 0]);
  let format = new BigUint64Array(1);
  const out = new BigUint64Array(1);
  let chooseError = api.CGLChoosePixelFormat(attrs, format, new Int32Array(1));
  if (chooseError || !format[0]) {
    // Headless Macs can have no hardware OpenGL renderer; keep the software fallback.
    attrs = new Int32Array([99 /* OpenGLProfile */, 0x3200, 96 /* AllowOfflineRenderers */, 0]);
    format = new BigUint64Array(1);
    chooseError = api.CGLChoosePixelFormat(attrs, format, new Int32Array(1));
  }
  if (chooseError || !format[0]) {
    throw new Error("gpuijs: no OpenGL pixel format for WebGL");
  }
  const pixelFormat = Number(format[0]) as Pointer;
  const createError = api.CGLCreateContext(pixelFormat, null, out);
  api.CGLDestroyPixelFormat(pixelFormat);
  if (createError || !out[0]) throw new Error(`gpuijs: OpenGL context for WebGL failed (CGL error ${createError})`);
  const context = Number(out[0]) as Pointer;
  return {
    makeCurrent() {
      const error = api.CGLSetCurrentContext(context);
      if (error) throw new Error(`gpuijs: making the WebGL context current failed (CGL error ${error})`);
    },
    destroy() {
      if (api.CGLGetCurrentContext() === context) api.CGLSetCurrentContext(null);
      api.CGLDestroyContext(context);
    },
  };
}

const EGL = {
  NONE: 0x3038,
  EXTENSIONS: 0x3055,
  SURFACE_TYPE: 0x3033,
  RENDERABLE_TYPE: 0x3040,
  PBUFFER_BIT: 0x0001,
  OPENGL_BIT: 0x0008,
  OPENGL_API: 0x30a2,
  CONTEXT_MAJOR_VERSION: 0x3098,
  CONTEXT_MINOR_VERSION: 0x30fb,
  CONTEXT_OPENGL_PROFILE_MASK: 0x30fd,
  CONTEXT_OPENGL_CORE_PROFILE_BIT: 0x0001,
  PLATFORM_SURFACELESS_MESA: 0x31dd,
  WIDTH: 0x3057,
  HEIGHT: 0x3056,
} as const;

function openEGL() {
  try {
    return dlopen("libEGL.so.1", {
      eglGetDisplay: { args: ["ptr"], returns: "ptr" },
      eglGetPlatformDisplay: { args: ["u32", "ptr", "ptr"], returns: "ptr" },
      eglQueryString: { args: ["ptr", "i32"], returns: "ptr" },
      eglInitialize: { args: ["ptr", "ptr", "ptr"], returns: "u32" },
      eglTerminate: { args: ["ptr"], returns: "u32" },
      eglBindAPI: { args: ["u32"], returns: "u32" },
      eglChooseConfig: { args: ["ptr", "ptr", "ptr", "i32", "ptr"], returns: "u32" },
      eglCreateContext: { args: ["ptr", "ptr", "ptr", "ptr"], returns: "ptr" },
      eglDestroyContext: { args: ["ptr", "ptr"], returns: "u32" },
      eglGetCurrentContext: { args: [], returns: "ptr" },
      eglCreatePbufferSurface: { args: ["ptr", "ptr", "ptr"], returns: "ptr" },
      eglDestroySurface: { args: ["ptr", "ptr"], returns: "u32" },
      eglMakeCurrent: { args: ["ptr", "ptr", "ptr", "ptr"], returns: "u32" },
      eglGetError: { args: [], returns: "u32" },
    }).symbols;
  } catch (cause) {
    throw new Error("gpuijs: WebGL on Linux needs the system EGL 1.5 library (libEGL.so.1)", { cause });
  }
}

type EGLApi = ReturnType<typeof openEGL>;

function eglError(api: EGLApi, operation: string) {
  return new Error(`gpuijs: ${operation} for WebGL failed (EGL error 0x${api.eglGetError().toString(16)})`);
}

function initializeEGL() {
  const api = openEGL();
  const ptr = api.eglQueryString(null, EGL.EXTENSIONS);
  const extensions = new Set(ptr ? new CString(ptr).toString().split(" ") : []);
  // Offscreen draw/read does not need a compositor, X display or borrowed window handle.
  const displays = [extensions.has("EGL_MESA_platform_surfaceless")
    ? api.eglGetPlatformDisplay(EGL.PLATFORM_SURFACELESS_MESA, null, null)
    : null, api.eglGetDisplay(null)];
  const reasons: Error[] = [];
  for (const display of new Set(displays)) {
    if (!display) continue;
    const major = new Int32Array(1);
    const minor = new Int32Array(1);
    if (!api.eglInitialize(display, major, minor)) {
      reasons.push(eglError(api, "initializing an EGL display"));
      continue;
    }
    try {
      if (major[0] < 1 || (major[0] === 1 && minor[0] < 5)) throw new Error("EGL 1.5 is required");
      if (!api.eglBindAPI(EGL.OPENGL_API)) throw eglError(api, "selecting desktop OpenGL");
      const config = new BigUint64Array(1);
      const count = new Int32Array(1);
      const attrs = new Int32Array([EGL.SURFACE_TYPE, EGL.PBUFFER_BIT, EGL.RENDERABLE_TYPE, EGL.OPENGL_BIT, EGL.NONE]);
      if (!api.eglChooseConfig(display, attrs, config, 1, count) || !count[0] || !config[0]) {
        throw eglError(api, "choosing an offscreen desktop OpenGL config");
      }
      return { api, display, config: Number(config[0]) as Pointer };
    } catch (error) {
      api.eglTerminate(display);
      reasons.push(error instanceof Error ? error : new Error(String(error)));
    }
  }
  const detail = reasons.map((error) => error.message).join("; ");
  throw new Error(`gpuijs: no EGL offscreen desktop OpenGL display for WebGL${detail ? ` (${detail})` : ""}`);
}

let egl: ReturnType<typeof initializeEGL> | undefined;
function createEGL(): NativeContext {
  const { api, display, config } = (egl ??= initializeEGL());
  if (!api.eglBindAPI(EGL.OPENGL_API)) throw eglError(api, "selecting desktop OpenGL");
  const attrs = new Int32Array([
    EGL.CONTEXT_MAJOR_VERSION, 4,
    EGL.CONTEXT_MINOR_VERSION, 1,
    EGL.CONTEXT_OPENGL_PROFILE_MASK, EGL.CONTEXT_OPENGL_CORE_PROFILE_BIT,
    EGL.NONE,
  ]);
  const context = api.eglCreateContext(display, config, null, attrs);
  if (!context) throw eglError(api, "creating an OpenGL 4.1 core context");
  let surface: ReturnType<EGLApi["eglCreatePbufferSurface"]> = null;
  return {
    makeCurrent() {
      if (api.eglGetCurrentContext() === context) return;
      if (api.eglMakeCurrent(display, surface, surface, context)) return;
      // A driver may require a surface even though all pixels are drawn into an FBO.
      if (!surface) {
        surface = api.eglCreatePbufferSurface(display, config, new Int32Array([EGL.WIDTH, 1, EGL.HEIGHT, 1, EGL.NONE]));
        if (!surface) throw eglError(api, "creating the fallback EGL pbuffer");
        if (api.eglMakeCurrent(display, surface, surface, context)) return;
      }
      throw eglError(api, "making the EGL context current");
    },
    destroy() {
      if (api.eglGetCurrentContext() === context) api.eglMakeCurrent(display, null, null, null);
      api.eglDestroyContext(display, context);
      if (surface) api.eglDestroySurface(display, surface);
    },
  };
}

// Windows has no EGL desktop-OpenGL implementation in the base OS, so the shim
// uses WGL. opengl32.dll exports only the OpenGL 1.1 calls directly; opengl.ts
// resolves modern entry points through `windowsGLFunction`, which first asks
// `wglGetProcAddress` and then falls back to the DLL exports.
const WGL = {
  CONTEXT_MAJOR_VERSION: 0x2091,
  CONTEXT_MINOR_VERSION: 0x2092,
  CONTEXT_PROFILE_MASK: 0x9126,
  CONTEXT_CORE_PROFILE_BIT: 0x0001,
  DRAW_TO_WINDOW: 0x0004,
  SUPPORT_OPENGL: 0x0020,
  DOUBLE_BUFFER: 0x0001,
  RGBA: 0,
  WS_POPUP: 0x80000000,
} as const;

function wide(value: string) {
  const out = Buffer.alloc((value.length + 1) * 2);
  out.write(`${value}\0`, 0, "utf16le");
  return out;
}

function ascii(value: string) {
  return Buffer.concat([Buffer.from(value, "ascii"), Buffer.alloc(1)]);
}

function openWGL() {
  const library = process.env.GPUIJS_OPENGL || "opengl32.dll";
  const gl = dlopen(library, {
    wglCreateContext: { args: ["ptr"], returns: "ptr" },
    wglMakeCurrent: { args: ["ptr", "ptr"], returns: "u32" },
    wglDeleteContext: { args: ["ptr"], returns: "u32" },
    wglGetProcAddress: { args: ["ptr"], returns: "ptr" },
    wglGetCurrentContext: { args: [], returns: "ptr" },
  }).symbols;
  const user32 = dlopen("user32.dll", {
    CreateWindowExW: { args: ["u32", "ptr", "ptr", "u32", "i32", "i32", "i32", "i32", "ptr", "ptr", "ptr", "ptr"], returns: "ptr" },
    GetDC: { args: ["ptr"], returns: "ptr" },
    ReleaseDC: { args: ["ptr", "ptr"], returns: "i32" },
    DestroyWindow: { args: ["ptr"], returns: "u32" },
  }).symbols;
  const gdi32 = dlopen("gdi32.dll", {
    ChoosePixelFormat: { args: ["ptr", "ptr"], returns: "i32" },
    SetPixelFormat: { args: ["ptr", "i32", "ptr"], returns: "u32" },
  }).symbols;
  const kernel32 = dlopen("kernel32.dll", {
    LoadLibraryExW: { args: ["ptr", "ptr", "u32"], returns: "ptr" },
    GetProcAddress: { args: ["ptr", "ptr"], returns: "ptr" },
  }).symbols;
  const libraryName = wide(library);
  // LOAD_WITH_ALTERED_SEARCH_PATH lets a driver directory provide dependencies
  // such as Mesa's libgallium_wgl.dll when GPUIJS_OPENGL is an absolute path.
  const module = kernel32.LoadLibraryExW(ptr(libraryName), null, 0x8);
  return { gl, user32, gdi32, kernel32, module };
}

type WGLApi = ReturnType<typeof openWGL>;
let wgl: WGLApi | undefined;

function wglApi() {
  return (wgl ??= openWGL());
}

function validProcedure(procedure: Pointer | bigint | null) {
  // wglGetProcAddress documents NULL, 1, 2, 3 and -1 as failure values.
  return procedure != null && Number(procedure) > 0xffff;
}

/** Resolve a WGL/OpenGL procedure on Windows; null when the driver lacks it. */
export function windowsGLFunction(name: string): Pointer | bigint | null {
  const api = wglApi();
  const symbol = ascii(name);
  let procedure = api.gl.wglGetProcAddress(ptr(symbol));
  if (!validProcedure(procedure) && api.module) {
    procedure = api.kernel32.GetProcAddress(api.module, ptr(symbol));
  }
  return validProcedure(procedure) ? procedure : null;
}

function pixelFormatDescriptor() {
  const descriptor = Buffer.alloc(40);
  descriptor.writeUInt16LE(40, 0);
  descriptor.writeUInt16LE(1, 2);
  descriptor.writeUInt32LE(WGL.DRAW_TO_WINDOW | WGL.SUPPORT_OPENGL | WGL.DOUBLE_BUFFER, 4);
  descriptor.writeUInt8(WGL.RGBA, 8);
  descriptor.writeUInt8(32, 9);
  descriptor.writeUInt8(24, 24);
  descriptor.writeUInt8(8, 25);
  return descriptor;
}

function createWGL(): NativeContext {
  const api = wglApi();
  const className = wide("STATIC");
  const title = wide("gpuijs-webgl");
  const hwnd = api.user32.CreateWindowExW(
    0,
    ptr(className),
    ptr(title),
    WGL.WS_POPUP,
    0,
    0,
    16,
    16,
    null,
    null,
    null,
    null,
  );
  if (!hwnd) throw new Error("gpuijs: creating the hidden WebGL window failed");
  const dc = api.user32.GetDC(hwnd);
  if (!dc) {
    api.user32.DestroyWindow(hwnd);
    throw new Error("gpuijs: acquiring the hidden WebGL device context failed");
  }

  let bootstrap: Pointer | null = null;
  let context: Pointer | null = null;
  const destroyWindow = () => {
    api.user32.ReleaseDC(hwnd, dc);
    api.user32.DestroyWindow(hwnd);
  };
  try {
    const descriptor = pixelFormatDescriptor();
    const format = api.gdi32.ChoosePixelFormat(dc, ptr(descriptor));
    if (!format || !api.gdi32.SetPixelFormat(dc, format, ptr(descriptor))) {
      throw new Error("gpuijs: no OpenGL pixel format for WebGL");
    }
    bootstrap = api.gl.wglCreateContext(dc) as Pointer | null;
    if (!bootstrap) throw new Error("gpuijs: creating the bootstrap WGL context failed");
    if (!api.gl.wglMakeCurrent(dc, bootstrap)) throw new Error("gpuijs: making the bootstrap WGL context current failed");

    const createAttribsPointer = windowsGLFunction("wglCreateContextAttribsARB");
    if (!createAttribsPointer) throw new Error("gpuijs: the OpenGL driver does not support WGL_ARB_create_context");
    const createAttribs = CFunction({
      ptr: createAttribsPointer,
      args: [FFIType.ptr, FFIType.ptr, FFIType.ptr],
      returns: FFIType.ptr,
    });
    const attributes = new Int32Array([
      WGL.CONTEXT_MAJOR_VERSION, 4,
      WGL.CONTEXT_MINOR_VERSION, 1,
      WGL.CONTEXT_PROFILE_MASK, WGL.CONTEXT_CORE_PROFILE_BIT,
      0,
    ]);
    context = createAttribs(dc, null, ptr(attributes)) as Pointer | null;
    if (!context) throw new Error("gpuijs: creating an OpenGL 4.1 core WGL context failed");
    api.gl.wglMakeCurrent(dc, null);
    api.gl.wglDeleteContext(bootstrap);
    bootstrap = null;
  } catch (error) {
    api.gl.wglMakeCurrent(dc, null);
    if (context) api.gl.wglDeleteContext(context);
    if (bootstrap) api.gl.wglDeleteContext(bootstrap);
    destroyWindow();
    throw error;
  }

  return {
    makeCurrent() {
      if (api.gl.wglGetCurrentContext() === context) return;
      if (!api.gl.wglMakeCurrent(dc, context)) throw new Error("gpuijs: making the WGL context current failed");
    },
    destroy() {
      if (api.gl.wglGetCurrentContext() === context) api.gl.wglMakeCurrent(dc, null);
      if (context) api.gl.wglDeleteContext(context);
      context = null;
      destroyWindow();
    },
  };
}

export function createNativeContext(): NativeContext {
  if (process.platform === "darwin") return createCGL();
  if (process.platform === "linux") return createEGL();
  if (process.platform === "win32") return createWGL();
  throw new Error(`gpuijs: WebGL is not available on ${process.platform}`);
}
