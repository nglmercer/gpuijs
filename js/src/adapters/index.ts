import type { ReactNode } from "react";
import { AsyncLocalStorage } from "node:async_hooks";
import { readFileSync } from "node:fs";
import { createHead } from "../dom/head.ts";
import { createFontResolver } from "../env/fonts.ts";
import { createCssAssetResolver } from "../env/assets.ts";
import { Window, attachHost, hostEvent } from "../native/native.ts";
import { createRenderer } from "../dom/renderer.ts";
import { setMetrics } from "../dom/text.ts";

export { ClipboardItem, Menu, MenuItem, Notification, Tray, Window, app, clipboard, dialog } from "../native/native.ts";
export { assetPath, fetchAsset } from "../env/assets.ts";
export { trackStops } from "../dom/renderer.ts";
export { measureText } from "../dom/text.ts";
export {
  registerIframeProvider,
  type IframeOutput, type IframePixels, type IframeProvider, type IframeSession, type IframeSource, type IframeViewport,
} from "../dom/iframe-providers.ts";
import { connect } from "../protocol/transport.ts";
import type { AppFrame, InspectedMedia, InspectedStyle, WindowOptions } from "../protocol/messages.ts";
import type { ShellHost, WindowRef } from "../native/host.ts";

type Renderer = ReturnType<typeof createRenderer>;

interface WindowState {
  renderer: Renderer;
  styles: ReturnType<typeof createHead>;
  pending: ReactNode;
  preWindowFrames: AppFrame[];
}

const windows = new Map<number, WindowState>();
const opened = new Set<number>();
const closed = new Set<number>();
let send: ReturnType<typeof connect> | undefined;
// The host's font metrics come first; rendering waits for them so measuring text works.
let ready = false;
// A host that can answer CSS.supports also accepts CSS inspection. This capability is
// available during startup, before the asynchronous font metrics arrive.
let cssInspection = process.env.GPUIJS_CSS_SUPPORTS === "1";

// The CLI compiles the app's CSS (Tailwind included) and points us at the result. Read once;
// every window open and every font-resolution resend reuses the same text.
let appCssText: string | null | undefined;
const appCss = () => {
  if (appCssText === undefined) {
    appCssText = process.env.GPUIJS_CSS ? readFileSync(process.env.GPUIJS_CSS, "utf8") : null;
  }
  return appCssText;
};

// Assets the host can't load itself — woff2 fonts and remote URLs — are resolved here.
// Resolution is async; when one lands, every open window's stylesheet and injected
// <style> sheets are re-sent with the rewritten srcs.
const resendStyles = () => {
  if (!send) return;
  const css = appCss();
  for (const id of opened) {
    if (css != null) send({ t: "css", text: rewriteCss(css), window: id });
    windows.get(id)?.styles.resend();
  }
};
const fonts = createFontResolver(resendStyles);
const assets = createCssAssetResolver(resendStyles);
const rewriteCss = (css: string) => assets.rewrite(fonts.rewrite(css));

function instance(id = 1) {
  let state = windows.get(id);
  if (!state) {
    const forward = (msg: AppFrame) => {
      // A closed window's components may still finish an animation or async update. Those commits
      // belong to the native window that no longer exists; forwarding them must not reopen it.
      if (!closed.has(id) && windows.has(id)) toHost({ ...msg, window: id });
    };
    const styles = createHead(forward, rewriteCss);
    const renderer = createRenderer(forward, styles, {
      dispatchSelectionChange: () => withWindow({ id }, () => {
        globalThis.document?.dispatchEvent?.(new Event("selectionchange"));
      }),
    });
    state = { renderer, styles, pending: null, preWindowFrames: [] };
    windows.set(id, state);
  }
  return state;
}

function connectOnce() {
  return send ??= connect((msg) => {
    if (msg.t === "event") {
      const id = msg.window ?? 1;
      const target = windows.get(id);
      const closing = msg.type === "window" && msg.name === "close";
      // Only a confirmed close (never a cancelable close-request) tears down the renderer.
      // Mark it closed before `closed` listeners run: a listener's last state update is
      // dropped too, rather than opening an empty native window again.
      if (closing) {
        closed.add(id);
        target?.renderer.close();
        windows.delete(id);
        opened.delete(id);
      }
      const shell = hostEvent(msg);
      if (!shell && target) withWindow({ id }, () => target.renderer.dispatch(msg));
    }
    if (msg.t === "metrics") {
      setMetrics(msg);
      cssInspection = msg.cssInspection === true;
      ready = true;
      for (const [id, win] of windows) {
        if (win.pending) withWindow({ id }, () => win.renderer.render(win.pending));
        win.pending = null;
      }
    }
  });
}

// Detached DOM construction can flush before the app entry point runs (Vue creates a
// <template> while loading). Send that work after choosing the initial window options.
function open(windowOptions: WindowOptions = {}, id = 1) {
  if (closed.has(id)) return;
  const write = connectOnce();
  const state = instance(id);
  if (opened.has(id)) return;
  opened.add(id);
  write({ t: "window", options: windowOptions, window: id });
  const css = appCss();
  if (css != null) write({ t: "css", text: rewriteCss(css), window: id });
  for (const frame of state.preWindowFrames) write(frame);
  state.preWindowFrames.length = 0;
}

const SHELL_MESSAGES = new Set(["app", "menu", "dockmenu", "tray", "popup", "dialog", "notification", "clipboard", "protocol", "singleinstance"]);

function toHost(msg: AppFrame) {
  // Shell calls do not open a window: after the last one closes, `app.quit()` must not recreate one.
  if (SHELL_MESSAGES.has(msg.t)) return connectOnce()(msg);

  const id = msg.window || 1;
  if (!opened.has(id)) {
    const state = instance(id);
    // Retain detached nodes, pixels and injected styles until an explicit window or the
    // first attachment to the native document. Preserve their order for later mounts.
    if (msg.t === "styles" || msg.t === "pixels" ||
        (msg.t === "commit" && !state.renderer.hasConnectedInsertion(msg.ops))) {
      state.preWindowFrames.push(msg);
      return;
    }
    open({}, id);
  }
  connectOnce()(msg);
}

// Stock DOM runtimes ask one global `document` to create nodes. While they mount into a window,
// those factories belong to that window's renderer; outside a mount the default first window keeps
// the browser-compatible behavior. AsyncLocalStorage carries that scope through React's concurrent
// work and framework effects, so a secondary window's components see their own `document.body`.
const windowContext = new AsyncLocalStorage<number>();
let documentWindow = 1;
const currentWindow = () => windowContext.getStore() ?? documentWindow;

/** Runs `callback` with DOM factories bound to the window's renderer. */
export function withWindow<T>(win: WindowRef | null | undefined, callback: () => T): T {
  const id = win?.id ?? 1;
  const previous = documentWindow;
  documentWindow = id;
  try {
    return windowContext.run(id, callback);
  } finally {
    documentWindow = previous;
  }
}

attachHost({
  start: open,
  // Connects without opening a window: registering an `open-url` listener calls
  // this (native.ts), so a cold deep link can be delivered to a listener that
  // opens the first window itself.
  connect: connectOnce,
  started: () => !!send,
  windowStarted: (id) => opened.has(id),
  // The window whose renderer scope this code is running in (see `withWindow` above), or
  // `null` outside one. Notification uses it to focus the originating window on click,
  // not whichever is focused now.
  scopedWindow: () => windowContext.getStore() ?? null,
  send: toHost,
  render(element, win) {
    const id = win?.id ?? 1;
    const target = instance(id);
    open({}, id);
    if (ready) withWindow({ id }, () => target.renderer.render(element));
    else target.pending = element;
  },
} satisfies ShellHost);

const renderer = (id = currentWindow()) => instance(id).renderer;

/** The `<body>` node; portals (`createPortal(el, body())`) render into the window through it. */
export function body() {
  return renderer().body;
}

/** The `<body>` node of one window, for adapters that mount into it directly. */
export function bodyForWindow(win?: WindowRef | null) {
  return renderer(win?.id ?? 1).body;
}

/** The focused host node, or `<body>`, as `document.activeElement` reports it. */
export function activeElement() {
  return renderer().activeElement();
}

/** Whether the window owning the current document has native keyboard focus. */
export function documentHasFocus() {
  return Window.fromId(currentWindow())?.isFocused() ?? true;
}

/** The selection of the current window's document. */
export function documentSelection() {
  return renderer().selection;
}

export function elementFromPoint(x: number, y: number) {
  const id = currentWindow();
  return opened.has(id) ? windows.get(id)?.renderer.elementFromPoint(x, y) ?? null : null;
}

export function elementsFromPoint(x: number, y: number) {
  const id = currentWindow();
  return opened.has(id) ? windows.get(id)?.renderer.elementsFromPoint(x, y) ?? [] : [];
}

export function caretPositionFromPoint(x: number, y: number) {
  const id = currentWindow();
  return opened.has(id) ? windows.get(id)?.renderer.caretPositionFromPoint(x, y) ?? null : null;
}

/** Captures the current window so a MediaQueryList stays bound to its viewport. */
export function mediaEnvironment() {
  const id = currentWindow();
  const target = renderer(id);
  return {
    inspect: (query: string): InspectedMedia | null => cssInspection && opened.has(id)
      ? target.inspect<InspectedMedia>({ kind: "media", query })
      : null,
    dark: target.prefersDark,
  };
}

/** Inspects an attached node in its own renderer. */
type StyleNode = Partial<Pick<Renderer["body"], "hid" | "isConnected" | "dom">> | undefined;
export function inspectStyle(element: StyleNode): InspectedStyle | null;
export function inspectStyle(element: StyleNode, custom: string): string | null;
export function inspectStyle(element: StyleNode, custom?: string): InspectedStyle | string | null {
  return cssInspection && opened.size > 0 && element?.isConnected && element.hid != null
    ? element.dom?.inspectStyle?.(element.hid, custom) ?? null
    : null;
}

/** Read several elements' border boxes in one native layout pass. */
export function measureElements(elements: readonly Element[]): DOMRect[] {
  if (elements.length === 0) return [];
  for (const { renderer: owner } of windows.values()) {
    if (owner.owns(elements[0])) return owner.measureElements(elements);
  }
  throw new TypeError("Expected GPUiJS host elements");
}

/** `ResizeObserver` over host nodes: the host reports an observed node's bounds after layout. */
type ResizeCallback = (entries: ResizeObserverEntry[], observer: ResizeObserver) => void;
type InnerResizeObserver = InstanceType<Renderer["ResizeObserver"]>;

export class ResizeObserver {
  #callback: ResizeCallback;
  #inners = new Map<Renderer, InnerResizeObserver>();
  #targets = new Map<Element, InnerResizeObserver>();

  constructor(callback: ResizeCallback) {
    this.#callback = callback;
  }

  #owner(target: Element) {
    // The constructor may run outside a window's mount scope; the node itself decides which
    // renderer (and therefore which native window) must measure it.
    for (const win of windows.values()) if (win.renderer.owns?.(target)) return win.renderer;
    return renderer();
  }

  #inner(owner: Renderer) {
    let inner = this.#inners.get(owner);
    if (!inner) {
      inner = new owner.ResizeObserver((entries: ResizeObserverEntry[]) => this.#callback(entries, this));
      this.#inners.set(owner, inner);
    }
    return inner;
  }

  observe(target: Element, options?: ResizeObserverOptions) {
    const inner = this.#inner(this.#owner(target));
    this.#targets.set(target, inner);
    inner.observe(target, options);
  }

  unobserve(target: Element) {
    const inner = this.#targets.get(target);
    this.#targets.delete(target);
    inner?.unobserve(target);
  }

  disconnect() {
    for (const target of [...this.#targets.keys()]) this.unobserve(target);
  }
}

/**
 * `requestAnimationFrame`: runs `callback` about one display frame later, and not while the window
 * is hidden (minimised, covered, on another Space), as browsers pause it in background tabs.
 */
export function requestAnimationFrame(callback: FrameRequestCallback) {
  return renderer().requestAnimationFrame(callback);
}

/** `cancelAnimationFrame`. */
export function cancelAnimationFrame(id: number) {
  renderer().cancelAnimationFrame(id);
}

/**
 * `document.visibilityState`: "hidden" while the window is minimised, covered or on another Space.
 * `document` hears `visibilitychange` when it changes.
 */
export function visibilityState() {
  return renderer().visibilityState();
}

/** Sets `class` on the root `<html>` node, e.g. `setRootClass("dark")`. */
export function setRootClass(className: string) {
  renderer().setRootClass(className);
}

/** Sets (or, with `null`, removes) an attribute on the root `<html>` node. */
export function setRootAttribute(name: string, value: string | null) {
  renderer().setRootAttribute(name, value);
}

/** Whether the system appearance is dark; `window` hears `appearance` when it changes. */
export function prefersDark() {
  return renderer().prefersDark();
}

/** The device pixels per CSS pixel in the current native window. */
export function viewportScale() {
  return renderer().viewportScale();
}

/** `document.head`: <style> elements appended to it style the window, after the app's CSS. */
export function head() {
  return instance(currentWindow()).styles.head;
}

/** Live stylesheets for DOM-created styles in the current window. */
export function styleSheets() {
  return instance(currentWindow()).styles.styleSheets;
}

/** `document.createElement("style")`, for libraries that inject CSS at runtime. */
export function createStyleElement() {
  return instance(currentWindow()).styles.createStyle();
}

/**
 * `document.createElement`/`createElementNS` for DOM a library builds itself (ApexCharts' SVG,
 * flatpickr's calendar): a host node React doesn't own, shown once attached to one that is.
 */
export function createElement(tag: string, svg = false) {
  return renderer().createElement(tag, svg);
}

/** `document.createTextNode`, for library-built DOM. */
export function createTextNode(text: string) {
  return renderer().createTextNode(text);
}

/** `document.createComment`, for Vue's and Solid's anchors. */
export function createComment(data: string) {
  return renderer().createComment(data);
}

/** `document.createDocumentFragment`, for library-built DOM. */
export function createDocumentFragment() {
  return renderer().createDocumentFragment();
}
