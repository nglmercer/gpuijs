// `<canvas>`, `<video>` and `<audio>` elements' DOM API, on top of the renderer's host nodes.
// A canvas draws with @napi-rs/canvas (Skia) in this process, or with OpenGL for WebGL (webgl.ts),
// and the host shows its pixels after each task that drew. Media plays in the host (AVPlayer, src/media.rs), which reports progress
// back as `media` events (the renderer's `mediaEvent`).
import { readdirSync } from "node:fs";
import path from "node:path";
import type { Canvas, SKRSContext2D } from "@napi-rs/canvas";
import type { AppFrame, MediaReport } from "../protocol/messages.ts";
import { createWebGLContext } from "./webgl.ts";

type Dimension = "width" | "height";
type CanvasBacking = Omit<Canvas, "toBuffer"> & {
  toBuffer(type: string, quality?: number): Buffer<ArrayBuffer>;
};

interface CanvasPixels {
  width: number;
  height: number;
  data: Uint8Array | Uint8ClampedArray;
}

interface CanvasGL {
  _version: number;
  _resizeDrawingBuffer(force?: boolean): void;
  _snapshot(): CanvasPixels;
}

type CanvasSource = Parameters<SKRSContext2D["drawImage"]>[0] | CanvasHost | HTMLImageElement;
type Canvas2D = Omit<SKRSContext2D, "canvas" | "drawImage" | "createPattern"> & {
  canvas: CanvasHost;
  drawImage(source: CanvasSource, dx: number, dy: number): void;
  drawImage(source: CanvasSource, dx: number, dy: number, dw: number, dh: number): void;
  drawImage(source: CanvasSource, sx: number, sy: number, sw: number, sh: number, dx: number, dy: number, dw: number, dh: number): void;
  createPattern(source: CanvasSource | ImageData, repetition: string | null): ReturnType<SKRSContext2D["createPattern"]> | null;
};

interface CanvasHost {
  props: Partial<Record<Dimension, string | number>>;
  backing?: CanvasBacking;
  context?: Canvas2D;
  gl?: CanvasGL | null;
  dom: { paint(node: CanvasHost): void };
  setAttribute(name: string, value: number): void;
  width: number;
  height: number;
  resetBitmap(dimension: Dimension): void;
  getContext(kind: string, attributes?: WebGLContextAttributes): CanvasGL | Canvas2D | null;
  encodable(): CanvasBacking;
}

// Context methods that don't draw; the rest send the canvas's pixels after the task.
const READS = /^(get|is|measure|create)/;
const dimension = (n: CanvasHost, k: Dimension, initial: number) => {
  const matched = /^[\t\n\f\r ]*\+?([0-9]+)/.exec(String(n.props[k]));
  const v = Number(matched?.[1]);
  return Number.isSafeInteger(v) && v <= 0x7fff_ffff ? v : initial;
};

export const CanvasNode = {
  get width() {
    return dimension(this, "width", 300);
  },
  set width(v: number) {
    this.setAttribute("width", Number(v) >>> 0);
  },
  get height() {
    return dimension(this, "height", 150);
  },
  set height(v: number) {
    this.setAttribute("height", Number(v) >>> 0);
  },
  // Setting either clears the canvas, as in the DOM.
  resetBitmap(k: Dimension) {
    if (this.backing) {
      this.backing[k] = this[k];
      this.dom.paint(this);
    }
    if (this.gl) {
      this.gl._resizeDrawingBuffer(true);
      this.dom.paint(this);
    }
  },
  // A canvas keeps the kind of context it got first; asked for another, it answers null, as in the DOM.
  getContext(kind: string, attributes?: WebGLContextAttributes) {
    if (kind === "2d") return this.gl ? null : (this.context ??= context2d(this));
    if (kind !== "webgl2" && kind !== "webgl" && kind !== "experimental-webgl") return null;
    if (this.backing) return null;
    try {
      this.gl ??= createWebGLContext(this, kind, attributes);
    } catch (e) {
      console.warn(e instanceof Error ? e.message : String(e));
      return null;
    }
    return this.gl && (kind === "webgl2") === (this.gl._version === 2) ? this.gl : null;
  },
  /** What the host shows: straight-alpha RGBA rows, top first; null before any context. */
  pixels(): CanvasPixels | null {
    if (!this.width || !this.height) return null;
    if (this.gl) return this.gl._snapshot();
    if (!this.backing) return null;
    const { width, height } = this.backing;
    return { width, height, data: this.backing.getContext("2d").getImageData(0, 0, width, height).data };
  },
  // A Skia canvas holding what it shows, to encode.
  encodable(): CanvasBacking {
    if (!this.gl) return this.backing ?? (skia().createCanvas(this.width, this.height) as CanvasBacking);
    const { width, height, data } = this.gl._snapshot();
    const canvas = skia().createCanvas(width, height) as CanvasBacking;
    const ctx = canvas.getContext("2d");
    const image = ctx.createImageData(width, height);
    image.data.set(data);
    ctx.putImageData(image, 0, 0);
    return canvas;
  },
  toDataURL(type?: string, quality?: number) {
    if (!this.width || !this.height) return "data:,";
    return this.encodable().toDataURL(type, quality);
  },
  toBlob(callback: (blob: Blob | null) => void, type = "image/png", quality?: number) {
    const blob = this.width && this.height ? new Blob([this.encodable().toBuffer(type, quality)], { type }) : null;
    setTimeout(() => callback(blob));
  },
} satisfies ThisType<CanvasHost>;

// A packaged app's Skia binding sits beside its executable (`gpuijs build`), outside the bundle.
export function skia(): typeof import("@napi-rs/canvas") {
  const dir = path.dirname(process.execPath);
  const addon = readdirSync(dir).find((f) => /^skia\..*\.node$/.test(f));
  if (addon) process.env.NAPI_RS_NATIVE_LIBRARY_PATH ??= path.join(dir, addon);
  return require("@napi-rs/canvas");
}

function context2d(node: CanvasHost): Canvas2D {
  const { createCanvas } = skia();
  const backing = (node.backing = createCanvas(node.width, node.height) as CanvasBacking);
  const ctx = backing.getContext("2d");
  const methods = new Map<PropertyKey, (...args: unknown[]) => unknown>();
  return new Proxy(ctx, {
    get(target, key) {
      if (key === "canvas") return node;
      const v = Reflect.get(target, key);
      if (typeof v !== "function") return v;
      let method = methods.get(key);
      if (!method) {
        const draws = typeof key === "string" && !READS.test(key);
        method = (...args: unknown[]) => {
          if (key === "drawImage" || key === "createPattern") {
            const input = canvasImageSource(args[0]);
            if (input == null) return key === "createPattern" ? null : undefined;
            args[0] = input;
          }
          const result = v.apply(target, args);
          if (draws) node.dom.paint(node);
          return result;
        };
        methods.set(key, method);
      }
      return method;
    },
    set(target, key, value) {
      Reflect.set(target, key, value);
      return true;
    },
  }) as unknown as Canvas2D;
}

/** Convert GPUiJS DOM image sources without changing the native Skia argument types. */
function canvasImageSource(input: unknown) {
  if (!input || typeof input !== "object" || !("dom" in input) || !("tag" in input)) return input;
  if (input.tag === "img" && "decoded" in input && typeof input.decoded === "function") {
    return input.decoded() as import("@napi-rs/canvas").Image | null;
  }
  if (input.tag === "canvas") {
    const canvas = input as unknown as CanvasHost;
    if (!canvas.width || !canvas.height) throw new DOMException("The source canvas has no pixels", "InvalidStateError");
    return canvas.encodable();
  }
  return input;
}

// Formats AVFoundation plays.
const PLAYABLE = /^(audio|video)\/(mp4|mpeg|mp3|aac|wav|x-wav|x-m4a|m4a|quicktime|x-aiff|aiff)\b/i;

interface MediaState {
  paused: boolean;
  ended: boolean;
  currentTime: number;
  duration: number;
  volume: number;
  playbackRate: number;
  readyState: number;
  videoWidth: number;
  videoHeight: number;
  error: { code: number; message: string } | null;
  /** Playback genuinely began (a time update arrived) since the last play transition. */
  started?: boolean;
  /** `play()` promises waiting for playback to start or fail. */
  playWaits?: { resolve(value?: unknown): void; reject(error: unknown): void }[];
}

interface MediaSource {
  tag?: string;
  props: { src?: string };
}

interface MediaHost extends MediaSource {
  kids?: readonly MediaSource[];
  _media?: MediaState;
  readonly media: MediaState;
  dom: {
    media(node: MediaHost, op: Extract<AppFrame, { t: "media" }>["op"], value?: number): void;
    mediaEvent(node: MediaHost, report: MediaReport): void;
  };
  hasAttribute(name: string): boolean;
  toggleAttribute(name: string, force: boolean): void;
}

export const MediaNode = {
  get media() {
    return (this._media ??= { paused: true, ended: false, currentTime: 0, duration: NaN, volume: 1, playbackRate: 1, readyState: 0, videoWidth: 0, videoHeight: 0, error: null });
  },
  get paused() {
    return this.media.paused;
  },
  get ended() {
    return this.media.ended;
  },
  get duration() {
    return this.media.duration;
  },
  get readyState() {
    return this.media.readyState;
  },
  get videoWidth() {
    return this.media.videoWidth;
  },
  get videoHeight() {
    return this.media.videoHeight;
  },
  get error() {
    return this.media.error;
  },
  get currentSrc() {
    return this.props.src ?? this.kids?.find((k) => k.tag === "source")?.props.src ?? "";
  },
  play() {
    const media = this.media;
    // A play() on an element already playing resolves at once, as a browser's does.
    const already = !media.paused && media.started === true;
    if (media.paused) {
      this.dom.media(this, "play");
      this.dom.mediaEvent(this, { event: "play" });
    }
    if (already) return Promise.resolve();
    // A source that already failed rejects instead of hanging forever.
    if (media.error) return Promise.reject(media.error);
    // Otherwise the promise stays pending until playback genuinely starts (the first
    // time update), rejects on a terminal load error, or is interrupted by a pause.
    return new Promise((resolve, reject) => {
      (media.playWaits ??= []).push({ resolve, reject });
    });
  },
  pause() {
    if (this.media.paused) return;
    this.dom.media(this, "pause");
    this.dom.mediaEvent(this, { event: "pause" });
  },
  load() {},
  canPlayType: (type: string) => (PLAYABLE.test(String(type)) ? "maybe" : ""),
  get currentTime() {
    return this.media.currentTime;
  },
  set currentTime(v: number) {
    this.dom.media(this, "seek", Number(v) || 0);
    this.dom.mediaEvent(this, { event: "seeked", currentTime: Number(v) || 0 });
  },
  get volume() {
    return this.media.volume;
  },
  set volume(v: number) {
    this.media.volume = Math.min(1, Math.max(0, Number(v)));
    this.dom.media(this, "volume", this.media.volume);
    this.dom.mediaEvent(this, { event: "volumechange" });
  },
  get playbackRate() {
    return this.media.playbackRate;
  },
  set playbackRate(v: number) {
    this.media.playbackRate = Number(v);
    this.dom.media(this, "rate", this.media.playbackRate);
    this.dom.mediaEvent(this, { event: "ratechange" });
  },
  // The host reads these as attributes.
  get muted() {
    return this.hasAttribute("muted");
  },
  set muted(v: boolean) {
    this.toggleAttribute("muted", Boolean(v));
    this.dom.mediaEvent(this, { event: "volumechange" });
  },
  get loop() {
    return this.hasAttribute("loop");
  },
  set loop(v: boolean) {
    this.toggleAttribute("loop", Boolean(v));
  },
  get autoplay() {
    return this.hasAttribute("autoplay");
  },
  set autoplay(v: boolean) {
    this.toggleAttribute("autoplay", Boolean(v));
  },
  get controls() {
    return this.hasAttribute("controls");
  },
  set controls(v: boolean) {
    this.toggleAttribute("controls", Boolean(v));
  },
} satisfies ThisType<MediaHost>;

// What each host report (or the element's own call) changes, then the DOM events it fires, in order.
const MEDIA_EVENTS = {
  loadedmetadata: ["durationchange", "loadedmetadata", "loadeddata", "canplay", "canplaythrough"],
  play: ["play"],
  pause: ["pause"],
  timeupdate: ["timeupdate"],
  // A seek's timeupdate comes from the host once it applies the seek; firing one here
  // too would call listeners twice, and a seek on a source-less element fires nothing.
  seeked: ["seeked"],
  ended: ["timeupdate", "pause", "ended"],
  error: ["error"],
  volumechange: ["volumechange"],
  ratechange: ["ratechange"],
} satisfies Record<MediaReport["event"], string[]>;

/** Updates a media element's state from a report; returns the DOM events to fire. */
export function mediaUpdate(media: MediaState, msg: MediaReport) {
  if (msg.currentTime != null) media.currentTime = msg.currentTime;
  if (msg.event === "loadedmetadata") Object.assign(media, { duration: msg.duration ?? Infinity, videoWidth: msg.videoWidth, videoHeight: msg.videoHeight, readyState: 4 });
  if (msg.event === "play") Object.assign(media, { paused: false, ended: false, started: false });
  if (msg.event === "pause") {
    media.paused = true;
    // Pausing before playback started interrupts the pending play() promises.
    for (const wait of media.playWaits?.splice(0) ?? []) {
      wait.reject(new DOMException("The play() request was interrupted by a pause()", "AbortError"));
    }
  }
  if (msg.event === "ended") Object.assign(media, { paused: true, ended: true });
  if (msg.event === "error") {
    media.error = { code: 4, message: "the host can't play this source" };
    // A terminal failure before playback could start rejects the pending play() promises.
    for (const wait of media.playWaits?.splice(0) ?? []) wait.reject(media.error);
  }
  // The first time update after a play transition is when playback genuinely begins:
  // `playing` fires then (not with `play`), and pending play() promises resolve. A
  // source ending before its first time update still proves playback happened.
  const startNow = (msg.event === "timeupdate" && !media.paused) || msg.event === "ended";
  if (startNow && media.started === false) {
    media.started = true;
    for (const wait of media.playWaits?.splice(0) ?? []) wait.resolve();
    return ["playing", ...MEDIA_EVENTS[msg.event]];
  }
  return MEDIA_EVENTS[msg.event] ?? [];
}
