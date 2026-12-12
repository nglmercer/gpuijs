import { CFunction, FFIType, dlopen, type FFIFunction, type FFITypeToArgsType, type FFITypeToReturnsType } from "bun:ffi";
import { createNativeContext, MAC_OPENGL, windowsGLFunction, type NativeContext } from "./opengl/platform.ts";

// Arguments and result: u u32, i i32, f f32, d f64, b u8 (GLboolean), p pointer, l i64, q u64.
const SIGNATURES = `
glActiveTexture u|glAttachShader uu|glBeginQuery uu|glBeginTransformFeedback u|glBindAttribLocation uup|glBindBuffer uu
glBindBufferBase uuu|glBindBufferRange uuull|glBindFramebuffer uu|glBindRenderbuffer uu|glBindSampler uu|glBindTexture uu
glBindTransformFeedback uu|glBindVertexArray u|glBlendColor ffff|glBlendEquation u|glBlendEquationSeparate uu|glBlendFunc uu
glBlendFuncSeparate uuuu|glBlitFramebuffer iiiiiiiiuu|glBufferData ulpu|glBufferSubData ullp|glCheckFramebufferStatus u:u
glClear u|glClearBufferfi uifi|glClearBufferfv uip|glClearBufferiv uip|glClearBufferuiv uip|glClearColor ffff|glClearDepth d
glClearStencil i|glClientWaitSync puq:u|glColorMask bbbb|glCompileShader u|glCompressedTexImage2D uiuiiiip
glCompressedTexImage3D uiuiiiiip|glCompressedTexSubImage2D uiiiiiuip|glCompressedTexSubImage3D uiiiiiiiuip
glCopyBufferSubData uulll|glCopyTexImage2D uiuiiiii|glCopyTexSubImage2D uiiiiiii|glCopyTexSubImage3D uiiiiiiii
glCreateProgram :u|glCreateShader u:u|glCullFace u|glDeleteBuffers ip|glDeleteFramebuffers ip|glDeleteProgram u
glDeleteQueries ip|glDeleteRenderbuffers ip|glDeleteSamplers ip|glDeleteShader u|glDeleteSync p|glDeleteTextures ip
glDeleteTransformFeedbacks ip|glDeleteVertexArrays ip|glDepthFunc u|glDepthMask b|glDepthRange dd|glDetachShader uu|glDisable u
glDisableVertexAttribArray u|glDrawArrays uii|glDrawArraysInstanced uiii|glDrawBuffers ip|glDrawElements uiup
glDrawElementsInstanced uiupi|glDrawRangeElements uuuiup|glEnable u|glEnableVertexAttribArray u|glEndQuery u
glEndTransformFeedback |glFenceSync uu:p|glFinish |glFlush |glFramebufferRenderbuffer uuuu|glFramebufferTexture2D uuuui
glFramebufferTextureLayer uuuii|glFrontFace u|glGenBuffers ip|glGenFramebuffers ip|glGenQueries ip|glGenRenderbuffers ip
glGenSamplers ip|glGenTextures ip|glGenTransformFeedbacks ip|glGenVertexArrays ip|glGenerateMipmap u
glGetActiveAttrib uuipppp|glGetActiveUniform uuipppp|glGetActiveUniformBlockName uuipp|glGetActiveUniformBlockiv uuup
glGetActiveUniformsiv uipup|glGetAttachedShaders uipp|glGetAttribLocation up:i|glGetBooleanv up|glGetBufferParameteriv uup
glGetBufferSubData ullp|glGetError :u|glGetFloatv up|glGetFragDataLocation up:i|glGetFramebufferAttachmentParameteriv uuup
glGetInteger64v up|glGetIntegeri_v uup|glGetIntegerv up|glGetInternalformativ uuuip|glGetProgramInfoLog uipp|glGetProgramiv uup
glGetQueryObjectuiv uup|glGetQueryiv uup|glGetRenderbufferParameteriv uup|glGetSamplerParameterfv uup
glGetSamplerParameteriv uup|glGetShaderInfoLog uipp|glGetShaderPrecisionFormat uupp|glGetShaderiv uup|glGetString u:p
glGetSynciv puipp|glGetTexParameterfv uup|glGetTexParameteriv uup|glGetTransformFeedbackVarying uuipppp
glGetUniformBlockIndex up:u|glGetUniformIndices uipp|glGetUniformLocation up:i|glGetUniformfv uip|glGetUniformiv uip
glGetUniformuiv uip|glGetVertexAttribfv uup|glGetVertexAttribiv uup|glGetVertexAttribIiv uup|glGetVertexAttribIuiv uup
glGetVertexAttribPointerv uup|glHint uu|glIsBuffer u:b|glIsEnabled u:b|glIsFramebuffer u:b|glIsProgram u:b|glIsQuery u:b
glIsRenderbuffer u:b|glIsSampler u:b|glIsShader u:b|glIsSync p:b|glIsTexture u:b|glIsTransformFeedback u:b|glIsVertexArray u:b
glLineWidth f|glLinkProgram u|glPauseTransformFeedback |glPixelStorei ui|glPolygonOffset ff|glReadBuffer u
glReadPixels iiiiuup|glRenderbufferStorage uuii|glRenderbufferStorageMultisample uiuii|glResumeTransformFeedback
glSampleCoverage fb|glSamplerParameterf uuf|glSamplerParameteri uui|glScissor iiii|glShaderSource uipp|glStencilFunc uiu
glStencilFuncSeparate uuiu|glStencilMask u|glStencilMaskSeparate uu|glStencilOp uuu|glStencilOpSeparate uuuu
glTexImage2D uiiiiiuup|glTexImage3D uiiiiiiuup|glTexParameterf uuf|glTexParameteri uui|glTexStorage2D uiuii
glTexStorage3D uiuiii|glTexSubImage2D uiiiiiuup|glTexSubImage3D uiiiiiiiuup|glTransformFeedbackVaryings uipu
glUniform1f if|glUniform1fv iip|glUniform1i ii|glUniform1iv iip|glUniform1ui iu|glUniform1uiv iip|glUniform2f iff
glUniform2fv iip|glUniform2i iii|glUniform2iv iip|glUniform2ui iuu|glUniform2uiv iip|glUniform3f ifff|glUniform3fv iip
glUniform3i iiii|glUniform3iv iip|glUniform3ui iuuu|glUniform3uiv iip|glUniform4f iffff|glUniform4fv iip|glUniform4i iiiii
glUniform4iv iip|glUniform4ui iuuuu|glUniform4uiv iip|glUniformBlockBinding uuu|glUniformMatrix2fv iibp
glUniformMatrix2x3fv iibp|glUniformMatrix2x4fv iibp|glUniformMatrix3fv iibp|glUniformMatrix3x2fv iibp
glUniformMatrix3x4fv iibp|glUniformMatrix4fv iibp|glUniformMatrix4x2fv iibp|glUniformMatrix4x3fv iibp|glUseProgram u
glValidateProgram u|glVertexAttrib1f uf|glVertexAttrib1fv up|glVertexAttrib2f uff|glVertexAttrib2fv up|glVertexAttrib3f ufff
glVertexAttrib3fv up|glVertexAttrib4f uffff|glVertexAttrib4fv up|glVertexAttribDivisor uu|glVertexAttribI4i uiiii
glVertexAttribI4iv up|glVertexAttribI4ui uuuuu|glVertexAttribI4uiv up|glVertexAttribIPointer uiuip|glVertexAttribPointer uiubip
glViewport iiii|glWaitSync puq`;
const TYPES = { u: FFIType.u32, i: FFIType.i32, f: FFIType.f32, d: FFIType.f64, b: FFIType.u8, p: FFIType.ptr, l: FFIType.i64, q: FFIType.u64 } as const;

type Letter = keyof typeof TYPES;
type Args<S extends string> = S extends `${infer First extends Letter}${infer Tail}`
  ? [FFITypeToArgsType[(typeof TYPES)[First]], ...Args<Tail>]
  : [];
type Signature<S extends string> = S extends `${infer Parameters}:${infer Result extends Letter}`
  ? (...args: Args<Parameters>) => FFITypeToReturnsType[(typeof TYPES)[Result]]
  : (...args: Args<S>) => void;
type Split<S extends string, Separator extends string> = S extends `${infer First}${Separator}${infer Rest}`
  ? First | Split<Rest, Separator>
  : S;
type SymbolEntry = Split<Split<typeof SIGNATURES, "\n">, "|">;
type OpenGL = {
  [Entry in SymbolEntry as Entry extends `${infer Name} ${string}` ? Name : Exclude<Entry, "">]:
    Signature<Entry extends `${string} ${infer Shape}` ? Shape : "">;
};

function windowsOpenGL(symbols: Record<string, FFIFunction>): OpenGL {
  const resolved: Record<string, (...args: any[]) => any> = {};
  const out: Record<string, unknown> = {};
  for (const [name, definition] of Object.entries(symbols)) {
    out[name] = (...args: unknown[]) => {
      let fn = resolved[name];
      if (!fn) {
        const procedure = windowsGLFunction(name);
        if (!procedure) throw new Error(`gpuijs: the Windows OpenGL driver does not export ${name}`);
        fn = CFunction({ ...definition, ptr: procedure }) as unknown as (...args: any[]) => any;
        resolved[name] = fn;
      }
      return fn(...args);
    };
  }
  return out as OpenGL;
}

let lib: OpenGL | undefined;
export function gl(): OpenGL {
  if (lib) return lib;
  if (process.platform !== "darwin" && process.platform !== "linux" && process.platform !== "win32") {
    throw new Error(`gpuijs: WebGL is not available on ${process.platform}`);
  }
  const symbols: Record<string, FFIFunction> = {};
  for (const entry of SIGNATURES.trim().split(/[|\n]/)) {
    const [name, sig = ""] = entry.trim().split(" ");
    const [args, ret] = sig.split(":");
    symbols[name] = { args: [...(args ?? "")].map((c) => TYPES[c as Letter]), returns: ret ? TYPES[ret as Letter] : FFIType.void };
  }
  // Windows resolves modern GL lazily through WGL after a context is current;
  // the other platforms export the whole desktop ABI from their GL library.
  if (process.platform === "win32") return (lib = windowsOpenGL(symbols));
  // The callable types and the dlopen descriptors both come from SIGNATURES.
  const libraries = process.platform === "darwin" ? [MAC_OPENGL] : ["libOpenGL.so.0", "libGL.so.1"];
  const errors = [];
  for (const library of libraries) {
    try {
      return (lib = dlopen(library, symbols).symbols as unknown as OpenGL);
    } catch (error) {
      errors.push(error);
    }
  }
  throw new AggregateError(errors, `gpuijs: WebGL could not load desktop OpenGL (${libraries.join(" or ")})`);
}

let current: NativeContext | null = null;
const collected = new FinalizationRegistry(release);

function release(context: NativeContext) {
  if (current === context) current = null;
  context.destroy();
}

export function createContext(owner: object): NativeContext {
  // Resolve the GL entry points before allocating a native context.
  gl();
  const context = createNativeContext();
  try {
    context.makeCurrent();
  } catch (error) {
    release(context);
    throw error;
  }
  current = context;
  collected.register(owner, context);
  return context;
}

export function use(ctx: { _native: NativeContext }) {
  if (current === ctx._native) return;
  ctx._native.makeCurrent();
  current = ctx._native;
}
