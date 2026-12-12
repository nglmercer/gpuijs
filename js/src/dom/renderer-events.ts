import type { AppFrame, JsonValue } from "../protocol/messages.ts";
import type { createHead } from "./head.ts";
import type { SvgNode } from "../env/svg-geometry.ts";
import { hitTest } from "../env/svg-geometry.ts";
import { ContinuousEventPriority, DiscreteEventPriority } from "react-reconciler/constants.js";
import { createDragSession } from "./dnd.ts";
import type { createEditing } from "./editing-controller.ts";
import { DataTransfer } from "./data-transfer.ts";
import type { mediaUpdate } from "../env/media.ts";
import { captureOutside, propagate } from "./event-dispatch.ts";
import { DOM_EVENTS, makeDomEvent } from "./event-mapping.ts";
import { disabledClickTarget, isDraggableNode, isRangeInput } from "./form-fields.ts";
import { viewBoxScale, type HostElement } from "./host-node.ts";
import { reportLayoutRect, reportScroll, viewportToLayout } from "./layout-rect.ts";
import { subtree } from "./wire-props.ts";
import type { createRendererFrames } from "./renderer-frames.ts";
import type { createRendererDomEvents, EventFields, RendererReport } from "./renderer-dom-events.ts";
import type { createRendererDefaults } from "./renderer-defaults.ts";

export interface RendererEventState {
  priority: number;
  focused: HostElement | null;
  pointerFocus: boolean;
}

const PRESSES = new Set(["mousedown", "mouseup", "click", "auxclick", "dblclick"]);
function pointerEventType(type: string, msg: EventFields) {
  return (type === "pointerdown" || type === "pointerup") && msg.pointerEvent !== undefined
    ? msg.pointerEvent : type;
}
// Host events that aren't input; the rest get a `settled` once handled (`NOT_INPUT` in render/bridge.rs).
const NOT_INPUT = new Set(["frame", "resize", "scroll", "benchQuery", "benchSettle", "visibilitychange", "appearance", "focusmodality", "menu", "menu-closed", "dialog", "clipboard", "window", "app", "media", "notification", "open-url", "protocol", "selection", "textarea-resize"]);

// Host-drawn text fields, which report their own keys.
const FIELDS = new Set(["input", "textarea", "select"]);
const POINTER = new Set(["mousemove", "mousedown", "mouseup", "click", "auxclick", "dblclick", "contextmenu", "mouseenter", "mouseleave"]);
const CAPTURE_CLICKS = new Set(["click", "auxclick", "contextmenu", "dblclick"]);

// The effective capture target moves to the document when its element is disconnected, so the
// deferred `lostpointercapture` still has somewhere live to go (WPT's disconnected-node case).
const DOCUMENT_CAPTURE = Symbol("document pointer capture");
type CaptureTarget = HostElement | typeof DOCUMENT_CAPTURE;

export function outermostSvg(n: HostElement | null) {
  let svg: HostElement | null = null;
  for (let e: HostElement | null = n; e?.tag; e = e.parent) if (e.tag === "svg") svg = e;
  return svg;
}

type MediaReport = Parameters<typeof mediaUpdate>[1];
type HostSheets = ReturnType<typeof createHead>;
type StyleElement = ReturnType<HostSheets["createStyle"]>;

interface EventRoutingOptions {
  send(frame: AppFrame): void;
  setFocusFromHost(node: HostElement | null): void;
  setSvgHover(node: HostElement | null): void;
  instances: ReadonlyMap<number | null | undefined, HostElement>;
  html: HostElement;
  body: HostElement;
  state: RendererEventState;
  editing: ReturnType<typeof createEditing>;
  frames: ReturnType<typeof createRendererFrames>;
  domEvents: ReturnType<typeof createRendererDomEvents>;
  defaults: ReturnType<typeof createRendererDefaults>;
  sheets?: HostSheets;
  mediaEvent(node: HostElement, report: MediaReport): void;
}

export function createRendererEvents({
  send, instances, html, body, state, editing, frames, domEvents, defaults, sheets, mediaEvent, setSvgHover, setFocusFromHost,
}: EventRoutingOptions) {
  const { fire, domEvent, newDomEvent, bubbleDomEvent } = domEvents;
  const instance = (id: number) => instances.get(id);
  const { activate, preFlip, keyDefault, submitFrom } = defaults;
  const { setHidden, runFrame, settleSoon, notifySelection } = frames;
  let dark = false;
  let scale = 1;
  // Pointer capture has a pending target (`setPointerCapture`/`releasePointerCapture` change it
  // immediately, and `hasPointerCapture` reads it) and an effective target. The effective target
  // catches up before the next pointer event, firing the lifecycle pair there as the spec does.
  let effectiveCapture: CaptureTarget | null = null;
  let pendingCapture: HostElement | null = null;
  let capturePointerId = 1;
  let pointerButtons = 0;
  let capturedClickTarget: HostElement | null = null;
  let effectiveHover: HostElement | null = null;
  let deferredBoundary: { from: HostElement; to: HostElement | null; msg: EventFields } | null = null;
  let captureBoundaryTransition = false;

  // Capture lifecycle events bubble like the pointer events they belong to. They are
  // synthesized here because capture itself is a DOM behavior: the host only reports input.
  function captureLifecycle(type: "gotpointercapture" | "lostpointercapture", node: CaptureTarget, msg: EventFields = {}) {
    if (node !== DOCUMENT_CAPTURE) {
      const dom = newDomEvent(type, node, msg, true, false);
      captureOutside(dom);
      fire(node, type, msg, dom.defaultPrevented);
      bubbleDomEvent(dom, node);
      return;
    }
    const doc = globalThis.document as (EventTarget & { dispatchCapture?(event: Event): unknown; dispatchBubble?(event: Event): unknown }) | undefined;
    if (!doc) return;
    const dom = newDomEvent(type, doc as unknown as HostElement, msg, true, false);
    const win = globalThis as typeof globalThis & { dispatchCapture?(event: Event): unknown; dispatchBubble?(event: Event): unknown };
    win.dispatchCapture?.(dom);
    doc.dispatchEvent(dom);
    win.dispatchBubble?.(dom);
  }

  function captureBoundary(from: HostElement | null, to: HostElement | null, msg: EventFields) {
    if (!from && !to) return;
    if (from === to) return;
    captureBoundaryTransition = true;
    const { events: _events, hit: _hit, target: _target, id: _id, ...rest } = msg as EventFields & RendererReport;
    if (from) dispatchTo({ ...rest, type: "mouseleave", id: from.hid, relatedTarget: to ?? null });
    if (to) dispatchTo({ ...rest, type: "mouseenter", id: to.hid, relatedTarget: from ?? null });
  }

  function deferCaptureBoundary(from: HostElement, to: HostElement | null, msg: EventFields) {
    deferredBoundary = { from, to, msg: { ...msg } };
  }

  function flushDeferredBoundary() {
    if (!deferredBoundary) return;
    const boundary = deferredBoundary;
    deferredBoundary = null;
    captureBoundary(boundary.from, boundary.to, boundary.msg);
  }

  function processPendingCapture(msg: EventFields = {}, physicalTarget: HostElement | null = null, deferLossBoundary = false) {
    let lostCapture = false;
    if (effectiveCapture && effectiveCapture !== pendingCapture) {
      const lost = effectiveCapture;
      effectiveCapture = null;
      captureLifecycle("lostpointercapture", lost, msg);
      lostCapture = true;
      if (lost !== DOCUMENT_CAPTURE) {
        if (pendingCapture) captureBoundary(lost, pendingCapture, msg);
        else if (deferLossBoundary) deferCaptureBoundary(lost, physicalTarget, msg);
        else captureBoundary(lost, physicalTarget, msg);
      }
    }
    if (pendingCapture && pendingCapture !== effectiveCapture) {
      // Capture transfers move the boundary between the old and new override targets. The
      // first capture moves it from the element the pointer was physically over.
      if (!lostCapture) captureBoundary(effectiveHover ?? physicalTarget, pendingCapture, msg);
      // Effective before the handler, not after it: removing the element inside `got` moves
      // that effective target to the document, so the loss can still be reported there later.
      effectiveCapture = pendingCapture;
      captureLifecycle("gotpointercapture", pendingCapture, msg);
    }
  }

  function clearPendingCapture(msg: EventFields = {}, options: { physicalTarget?: HostElement | null; deferLossBoundary?: boolean } = {}) {
    pendingCapture = null;
    processPendingCapture(msg, options.physicalTarget ?? null, Boolean(options.deferLossBoundary));
  }
  // Keys physically down, from the window-level key reports (the one copy of every press):
  // a keydown for one already here is an auto-repeat. Key-ups are real releases now, so
  // this set is exact whenever the host delivers both halves.
  const downKeys = new Set<string>();

  // HTML5 drag and drop (dnd.ts): the session fires its events through the same
  // pipeline as a host event — `document` capture listeners, React handlers, then
  // DOM listeners bubbling to `document`/`window` — and reports whether any of them
  // canceled it (the `dragstart` abort and the drop-allowed test both read that).
  function fireDrag(type: string, target: HostElement, msg: EventFields) {
    const cancelable = ["dragstart", "dragenter", "dragover", "drop"].includes(type);
    const domEv = makeDomEvent(type, { bubbles: true, cancelable }, {
      clientX: msg.clientX ?? 0,
      clientY: msg.clientY ?? 0,
      ctrlKey: Boolean(msg.ctrlKey),
      metaKey: Boolean(msg.metaKey),
      shiftKey: Boolean(msg.shiftKey),
      altKey: Boolean(msg.altKey),
      button: 0,
      buttons: type === "dragend" ? 0 : 1,
      dataTransfer: msg.dataTransfer,
      relatedTarget: msg.relatedTarget ?? null,
    });
    // A native DragEvent (where one exists) would not carry our transfer; ours must win.
    if (msg.dataTransfer && domEv.dataTransfer !== msg.dataTransfer) {
      try {
        Object.defineProperty(domEv, "dataTransfer", { value: msg.dataTransfer, configurable: true });
      } catch {}
    }
    Object.defineProperty(domEv, "target", { value: target, configurable: true });
    const path: HostElement[] = [];
    for (let n: HostElement | null = target; n; n = n.parent) path.push(n);
    Object.defineProperty(domEv, "composedPath", { value: () => [...path, globalThis.document, globalThis].filter(Boolean), configurable: true });
    captureOutside(domEv);
    const prev = state.priority;
    state.priority = type === "dragover" || type === "drag" ? ContinuousEventPriority : DiscreteEventPriority;
    try {
      const event = fire(target, type, msg, domEv.defaultPrevented);
      bubbleDomEvent(domEv, target);
      return { defaultPrevented: event.defaultPrevented || domEv.defaultPrevented };
    } finally {
      state.priority = prev;
    }
  }

  // Legacy `keypress`: only an uncanceled keydown for a printable key (or Enter) produces one,
  // before the editing/default input step. React handlers and DOM listeners both participate in
  // canceling it, as they do for the original keydown.
  function fireKeypress(target: HostElement, msg: RendererReport) {
    if (msg.type !== "keydown" || msg.ctrlKey || msg.altKey || msg.metaKey) return false;
    if (!(msg.key === "Enter" || msg.key?.length === 1)) return false;
    const dom = newDomEvent("keypress", target, msg, true);
    captureOutside(dom);
    const event = fire(target, "keypress", msg, dom.defaultPrevented);
    if (event.defaultPrevented) dom.preventDefault();
    bubbleDomEvent(dom, target);
    return dom.defaultPrevented;
  }

  // The drag cursor rides the injected-styles channel (as react-resizable-panels'
  // drag cursor does): one `* { cursor: ... !important }` sheet while a drag runs,
  // swapped between the copy/link/not-allowed cursors the host can show. `move` has
  // no gpui cursor, so it shows `grabbing`.
  let dragCursorStyle: StyleElement | null = null;
  function setDragCursor(effect: "copy" | "link" | "move" | "not-allowed" | null) {
    if (!sheets) return;
    if (!effect) {
      if (dragCursorStyle) {
        sheets.head.removeChild(dragCursorStyle);
        dragCursorStyle = null;
      }
      return;
    }
    dragCursorStyle ??= sheets.createStyle();
    if (dragCursorStyle.parentNode !== sheets.head) sheets.head.appendChild(dragCursorStyle);
    const css = effect === "move" ? "grabbing" : effect === "link" ? "alias" : effect;
    const text = `*{cursor:${css}!important}`;
    if (dragCursorStyle.textContent !== text) dragCursorStyle.textContent = text;
  }

  // The source a press on `target` would drag: the innermost draggable ancestor-or-self.
  // A press starting in a text field never climbs out of it (the field keeps the press).
  function dragSourceOf(target: HostElement) {
    for (let n: HostElement | null = target; n?.tag; n = n.parent) {
      if (isDraggableNode(n)) return n;
      if (n === target && FIELDS.has(n.tag)) return null;
    }
    return null;
  }

  const dnd = createDragSession<HostElement>({
    fireDrag,
    sourceOf: dragSourceOf,
    isAlive: (n) => Boolean(n?.tag && instances.has(n.hid)),
    setCursor: setDragCursor,
  });

  // The node under the pointer for a host message a drag cares about, from the raw
  // message (before pointer capture or press-target rewriting can lose it): `hit`
  // is the deepest hit element the host saw (regardless of wired listeners — an
  // unwired row inside a wired list), so delegated drag handlers get the row as
  // `event.target` and can `closest()` from it. Without it, moves report their
  // innermost wired ancestor (inside an <svg>, the drawn element under the point),
  // a release its own wired element, and the `document` fallback the press stamp
  // for a release (not the release box — `known: false` there) or <body> for a move
  // no element reported. Ordinary (non-drag) routing is untouched: `dispatchTo`
  // still resolves `id`/`target` as before.
  function dragTargetOf(msg: RendererReport) {
    let node = (msg.hit != null && instances.get(msg.hit)) || (msg.type === "document" ? instances.get(msg.target) ?? body : instances.get(msg.id) ?? body);
    if (msg.clientX != null && msg.clientY != null && (msg.type === "mousemove" || msg.type === "mouseup" || msg.type === "document" || msg.type === "filedrop")) node = svgTarget(node, msg.clientX, msg.clientY) ?? node;
    return node;
  }

  // Host event -> React handlers, bubbling through instance parents like react-dom.
  // Pointer capture: moves and the release go to the capturing node wherever the pointer is, and
  // the release ends it (vaul captures on press and ends its drag on the release).
  function dispatch(msg: RendererReport) {
    if (msg.type === "viewportscale" && msg.scale != null) {
      scale = msg.scale;
      return globalThis.dispatchEvent?.(new Event("viewportscale"));
    }
    if (!NOT_INPUT.has(msg.type)) settleSoon();
    if (msg.type === "focusmodality" && msg.pointerFocus !== undefined) {
      state.pointerFocus = msg.pointerFocus;
      return;
    }
    if (msg.type === "dialog" && defaults.filePickerAnswer(msg)) return;
    if (msg.type === "textarea-resize" && defaults.textareaResize(msg)) return;
    if (msg.type === "visibilitychange") return setHidden(Boolean(msg.hidden));
    if (msg.type === "frame") return runFrame();
    // The system's light/dark appearance: `window` hears it for `matchMedia("(prefers-color-scheme)")`.
    if (msg.type === "appearance") {
      dark = Boolean(msg.dark);
      return globalThis.dispatchEvent?.(new Event("appearance"));
    }
    // A benchmark driver (the host's `bench`): where an element is, and when an injected input's
    // events have been handled, their commits (sent in order before this) included.
    if (msg.type === "benchQuery" && msg.selector != null && msg.req != null) {
      const el = body.querySelectorAll(msg.selector)[msg.index ?? 0];
      const r = el?.getBoundingClientRect();
      const active = globalThis.document?.activeElement as unknown as HostElement | null | undefined;
      const activeText = active ? `${active.tag ?? active.tagName ?? ""}${active.id ? "#" + active.id : ""}${active.className ? "." + String(active.className).trim().split(/\s+/).join(".") : ""}` : null;
      const rect = r
        ? {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
            value: (el.value ?? null) as JsonValue,
            checked: el.checked ?? null,
            disabled: el.disabled ?? null,
            text: (el.textContent ?? "").slice(0, 240),
            scrollTop: el.scrollTop ?? 0,
            scrollHeight: el.scrollHeight ?? 0,
            containsActive: active ? el.contains?.(active) === true : false,
            active: activeText,
          }
        : null;
      return send({
        t: "bench",
        req: msg.req,
        rect,
        viewport: { width: globalThis.innerWidth ?? 0, height: globalThis.innerHeight ?? 0 },
        devicePixelRatio: globalThis.devicePixelRatio ?? 1,
      });
    }
    if (msg.type === "benchSettle" && msg.req != null) {
      const { req } = msg;
      return setTimeout(() => send({ t: "bench", req }), 0);
    }
    // OS file drops (dnd.ts): the host forwards gpui's platform drag steps
    // instead of the synthetic mouse events it makes from them; the external
    // session turns each step into dragenter/dragover/dragleave/drop. A pending
    // step whose enter was missed starts the session here.
    if (msg.type === "filedrop") {
      const target = dragTargetOf(msg);
      if (msg.phase === "entered") dnd.externalEnter(target, msg, msg.paths);
      else if (msg.phase === "pending") {
        if (!dnd.externalMove(target, msg)) dnd.externalEnter(target, msg, msg.paths);
      } else if (msg.phase === "submit") dnd.externalDrop(target, msg);
      else if (msg.phase === "exited") dnd.externalExit(msg);
      return;
    }
    const clickLike = CAPTURE_CLICKS.has(msg.type) || (msg.type === "document" && msg.events?.some((type) => CAPTURE_CLICKS.has(type)));
    captureBoundaryTransition = false;
    if (deferredBoundary && !clickLike) flushDeferredBoundary();
    const pointerInput = ["mousedown", "mousemove", "mouseup", "mouseenter", "mouseleave"].includes(msg.type) ||
      msg.events?.some((type) => ["pointerdown", "pointermove", "pointerup"].includes(type));
    const physicalTarget = pointerInput ? dragTargetOf(msg) : null;
    if (pointerInput) {
      if (msg.buttons != null) pointerButtons = msg.buttons;
      else if (msg.type === "mousedown" || msg.events?.some((type) => type === "mousedown" || type === "pointerdown")) pointerButtons = 1;
      else if (msg.type === "mouseup" || msg.events?.some((type) => type === "mouseup" || type === "pointerup")) pointerButtons = 0;
      processPendingCapture(msg, physicalTarget);
      if (effectiveCapture && effectiveCapture !== DOCUMENT_CAPTURE) effectiveHover = effectiveCapture;
      else if (!effectiveCapture && physicalTarget) effectiveHover = physicalTarget;
    }
    const move = msg.type === "mousemove" || msg.events?.includes("pointermove");
    if (pendingCapture && (!instances.has(pendingCapture.hid) || (move && msg.buttons === 0))) clearPendingCapture(msg);
    const pointerReleased = msg.pointerEvent === undefined || msg.pointerEvent === "pointerup";
    // HTML5 drag (dnd.ts) sees pointer messages before pointer capture rewrites them,
    // with their real targets — the capture node is not the element under the pointer.
    // Moves/releases it consumes become drag events; everything else falls through.
    const primary = (msg.button ?? 0) === 0;
    if (primary && msg.type === "mousedown") {
      // A press while a drag is pending/running means its release was never delivered
      // here (released over another window, say): abandon the stale session.
      if (dnd.interested()) dnd.reset();
      dnd.notePress();
    }
    if (msg.type === "keydown" && msg.key === "Escape" && dnd.escape(msg)) return;
    {
      const up = primary && (msg.type === "mouseup" || (msg.type === "document" && msg.events?.includes("pointerup")));
      if ((up || move) && dnd.interested()) {
        const done = up
          ? dnd.up(dragTargetOf(msg), msg, {
              // A `document` release is normally stamped with the press box, not the
              // release box (`known: false`); the host's `hit` is the release box.
              known: msg.type !== "document" || (msg.hit != null && instances.has(msg.hit)),
              // Only a click actually bundled into this message was swallowed with
              // it; a click the host sends separately must still be suppressed.
              bundledClick: msg.type === "document" && msg.events?.includes("click"),
            })
          : dnd.move(dragTargetOf(msg), msg);
        if (done) {
          if (up && pointerReleased) clearPendingCapture(msg);
          return;
        }
      }
    }
    // The click after a real drag is suppressed (a bundled document click is handled
    // in `dispatchTo`, where the other events of its bundle still fire). A script's
    // own `el.click()` carries no host position/target and is not the drag's click.
    if (msg.type === "click" && (dnd.active() || ((msg.clientX != null || msg.target != null) && dnd.takeSuppressClick()))) return;
    if ((msg.type === "mouseenter" || msg.type === "mouseleave") && (effectiveCapture || captureBoundaryTransition)) return;
    if (capturedClickTarget && CAPTURE_CLICKS.has(msg.type)) {
      const clickTarget = capturedClickTarget;
      const expectsDoubleClick = msg.type === "click" && (msg.detail ?? 1) >= 2;
      if (!expectsDoubleClick) capturedClickTarget = null;
      dispatchTo({ ...msg, id: clickTarget.hid, target: null });
      if (!expectsDoubleClick) flushDeferredBoundary();
      return;
    }
    // The activation click belongs to the release that produced it. If no click arrived,
    // don't let the capture target leak into a later press or move.
    if (capturedClickTarget && POINTER.has(msg.type)) capturedClickTarget = null;
    const capture = effectiveCapture;
    if (!capture || capture === DOCUMENT_CAPTURE) {
      dispatchTo(msg);
      const expectsDoubleClick = msg.type === "document" && msg.events?.includes("click") && !msg.events.includes("dblclick") && (msg.detail ?? 1) >= 2;
      if (clickLike && !expectsDoubleClick) flushDeferredBoundary();
      return;
    }
    const chordPress = msg.pointerEvent === "pointermove";
    if (msg.type === "mousemove" || msg.type === "mouseup" || (chordPress && msg.type === "mousedown")) {
      dispatchTo({ ...msg, id: capture.hid, target: null });
      if (msg.type === "mouseup" && pointerReleased) {
        capturedClickTarget = capture;
        clearPendingCapture(msg, { physicalTarget, deferLossBoundary: true });
      }
    } else if (msg.type === "document" && msg.events) {
      const up = msg.events.includes("mouseup") || msg.events.includes("pointerup");
      const down = chordPress && msg.events.includes("mousedown");
      if (!up && !down && !move) return dispatchTo(msg);
      dispatchTo({ ...msg, type: up ? "mouseup" : down ? "mousedown" : "mousemove", id: capture.hid, target: null });
      // Capture is released before the activation click, but that click still belongs to
      // the element that captured the release.
      if (up && pointerReleased) {
        capturedClickTarget = capture;
        clearPendingCapture(msg, { physicalTarget, deferLossBoundary: true });
      }
      const rest = msg.events.filter((e) => !["pointermove", "mousemove", "pointerup", "mouseup", "pointerdown", "mousedown"].includes(e));
      if (rest.length) dispatchTo({ ...msg, events: rest });
      const expectsDoubleClick = rest.includes("click") && !rest.includes("dblclick") && (msg.detail ?? 1) >= 2;
      if (rest.some((type) => CAPTURE_CLICKS.has(type)) && !expectsDoubleClick) flushDeferredBoundary();
    } else {
      return dispatchTo(msg);
    }
  }

  // The nearest common inclusive ancestor of two nodes (the press and release boxes): a
  // browser's click target when the press and the release land on different elements.
  function commonAncestor(a: HostElement, b: HostElement) {
    if (a === b) return a;
    const ancestors = new Set();
    for (let n: HostElement | null = a; n; n = n.parent) ancestors.add(n);
    for (let n: HostElement | null = b; n; n = n.parent) if (ancestors.has(n)) return n;
    return a;
  }

  function dispatchTo(msg: RendererReport) {
    const initial = instances.get(msg.id);
    if (!initial) return;
    let target: HostElement = initial;
    const hit = msg.hit != null ? instances.get(msg.hit) : undefined;
    if (PRESSES.has(msg.type) && msg.target != null) {
      const pressed = instances.get(msg.target) ?? target;
      if (!hit || msg.type === "mousedown") target = pressed;
      else if (msg.type === "mouseup") target = hit;
      else target = commonAncestor(pressed, hit);
    } else if (msg.type === "wheel" && hit && target.contains(hit)) {
      // The native scroll listener may be on an ancestor of the painted box.
      target = hit;
    }
    if (msg.type === "media" && msg.event) return mediaEvent(target, { ...msg, event: msg.event });
    if (msg.type === "caret" && msg.node != null && msg.offset != null) {
      return editing.hostEvent(target, { ...msg, type: "caret", node: msg.node, offset: msg.offset });
    }
    if ((msg.type === "textinput" || msg.type === "composition") && msg.text != null) {
      return editing.hostEvent(target, { ...msg, type: msg.type, text: msg.text });
    }
    if (msg.type === "resize" && msg.rect) {
      if (!reportLayoutRect(target, msg.rect, instance)) return;
      if (target.observers?.size) {
        // Observers hear about sizes a sync took after the code that asked has run, as in a browser.
        const notify = () => target.observers?.forEach((o) => o.notify(target));
        msg.sync ? queueMicrotask(notify) : notify();
      }
      return;
    }
    if (POINTER.has(msg.type) && msg.clientX != null && msg.clientY != null) {
      const inner = svgTarget(target, msg.clientX, msg.clientY);
      if (msg.type !== "mousedown" && msg.type !== "mouseup" && msg.type !== "click") hoverSvg(msg.type === "mouseleave" ? null : inner, msg);
      if (inner && msg.type !== "mouseenter" && msg.type !== "mouseleave") target = inner;
    }
    if ((msg.type === "click" || msg.type === "dblclick") && disabledClickTarget(target)) return;
    if (msg.type === "scroll" && msg.scrollLeft != null && msg.scrollTop != null) {
      // The first report only says the box scrolls; the page's scroll is heard on document.
      if (!reportScroll(target, [msg.scrollLeft, msg.scrollTop], msg.init, msg.layoutFrame) || msg.init) return;
      if (target === html) return void globalThis.document?.dispatchEvent?.(new Event("scroll", { bubbles: true }));
    }
    if (msg.type === "change") {
      target.seq = msg.seq;
      // The host already shows what was typed. Keep an imperative control's raw text as its
      // written value too, so a later commit doesn't reset it; don't use the value setter here,
      // since scripted number-input sanitation would erase intermediate typed states (`1.`).
      if (target.imperative || isRangeInput(target)) {
        target._value = target.written = msg.value;
        target.dom.touch(target);
      } else target._value = msg.value;
      if (msg.selStart != null) {
        target._selectionStart = msg.selStart;
        target._selectionEnd = msg.selEnd;
        target._selectionDirection = msg.selDirection ?? "none";
        notifySelection();
      }
    }
    // A caret/selection move in a native field (no edit): fields read back what the host shows.
    if (msg.type === "selection") {
      target._selectionStart = msg.selStart ?? 0;
      target._selectionEnd = msg.selEnd ?? 0;
      target._selectionDirection = msg.selDirection ?? "none";
      notifySelection();
      return;
    }
    if (msg.type === "focus") return setFocusFromHost(target);
    if (msg.type === "blur") {
      if (state.focused === target) setFocusFromHost(null);
      return;
    }
    const prev = state.priority;
    // Like react-dom: presses and keys are discrete; pointer movement is continuous.
    const moving = ["mouseenter", "mouseleave", "mousemove"].includes(msg.type) || msg.events?.includes("pointermove");
    state.priority = moving ? ContinuousEventPriority : DiscreteEventPriority;
    try {
      if (msg.type === "document") {
        // Pointer events no element reported bubble from the innermost box the host saw under the
        // pointer (else <body>) to `document`.
        const from = (msg.target != null && instances.get(msg.target)) || body;
        // The host also reports where the release landed (`hit`, the deepest box under it).
        // A browser's click targets the nearest common ancestor of the press and release
        // boxes, so a press on a submit button released outside it clicks their shared
        // ancestor (the form), not the button: it must not submit or activate the button.
        // No recorded release keeps the press box as the click target, as before.
        const clickTarget = capturedClickTarget ?? (hit ? commonAncestor(from, hit) : from);
        const seen = [];
        for (const wireType of msg.events ?? []) {
          const type = pointerEventType(wireType, msg);
          if (!type) continue;
          // A click bundled into a drag's release (or following an Escape-cancelled
          // drag as this bundle) must not fire, though its release still does.
          if (type === "click" && (dnd.active() || dnd.takeSuppressClick() || disabledClickTarget(clickTarget))) continue;
          if (CAPTURE_CLICKS.has(type) && !(type === "click" && (msg.detail ?? 1) >= 2)) capturedClickTarget = null;
          const preToggle = type === "click" ? preFlip(clickTarget) : null;
          const eventTarget = CAPTURE_CLICKS.has(type) ? clickTarget
            : wireType === "pointerup" || wireType === "mouseup" ? hit ?? from : from;
          const event = domEvent(type, eventTarget, msg, true);
          seen.push(event);
          if (type === "click" && !event.defaultPrevented) {
            submitFrom(clickTarget, { type: "click" });
            activate(clickTarget, preToggle?.input ?? null);
          } else if (preToggle) preToggle.undo();
        }
        // A press no element reported can still start a drag (its innermost box is
        // the stamp): pending like any other, unless a listener canceled it.
        if ((msg.button ?? 0) === 0 && msg.events?.includes("mousedown") && !seen.some((e) => e.defaultPrevented)) dnd.begin(from, msg);
        return;
      }
      if (target === html) {
        // The native window delivers one report per key event. Route it through the
        // focused element, including native fields, before it reaches document and window.
        if (msg.type === "keydown" || msg.type === "keyup") {
          const kid = msg.key?.length === 1 ? msg.key.toLowerCase() : msg.key;
          msg.repeat = msg.type === "keydown" && kid != null && downKeys.has(kid);
          if (kid != null) msg.type === "keydown" ? downKeys.add(kid) : downKeys.delete(kid);
          const el = state.focused?.isConnected ? state.focused : body;
          const dom = newDomEvent(msg.type, el, msg, true);
          captureOutside(dom);
          const event = fire(el, msg.type, msg, dom.defaultPrevented);
          if (event.defaultPrevented) dom.preventDefault();
          if (!event.isPropagationStopped()) bubbleDomEvent(dom, el);
          if (msg.type === "keydown") {
            const prevented = dom.defaultPrevented || fireKeypress(el, msg);
            if (!prevented) submitFrom(el, msg);
            keyDefault(msg, prevented);
          }
          return;
        }
        const { t, id, type, ...init } = msg;
        const dom = makeDomEvent(type, { bubbles: true, cancelable: true }, init);
        const el = state.focused && instances.has(state.focused.hid) && !FIELDS.has(state.focused.tag ?? "") ? state.focused : null;
        if (!el) {
          propagate(dom, body);
        } else {
          captureOutside(dom);
          const event = fire(el, type, msg, dom.defaultPrevented);
          if (event.defaultPrevented) dom.preventDefault();
          if (!event.isPropagationStopped()) bubbleDomEvent(dom, el);
        }
        // A window-level wheel (rare: the host reports wheels from the wired element) is
        // answered like any other, so canceling it stops the host's scrolling too.
        if (type === "wheel" && msg.seq != null) send({ t: "wheel", seq: msg.seq, prevented: dom.defaultPrevented });
        return;
      }
      // Browser order: `document`'s capture listeners, React's handlers, then DOM listeners bubbling
      // up to `document`, all before any effect React runs for it (Radix registers outside-press
      // listeners after opening). Cancelling in capture cancels for React too: Radix Select ignores
      // the release of the press that opened it that way.
      // Clipboard events carry a DataTransfer as their `clipboardData`: pre-filled and read-only
      // in a `paste` (handlers read what would be pasted), empty and writable in a `copy`/`cut`
      // (a canceled one's `setData` is what reaches the clipboard instead of the selection).
      if (["copy", "cut", "paste"].includes(msg.type) && msg.seq != null) {
        const dt = new DataTransfer();
        if (msg.type === "paste") {
          dt._dragMode("readwrite");
          dt.setData("text/plain", msg.text ?? "");
          dt._dragMode("readonly");
        }
        msg.clipboardData = dt;
      }
      const types: [string, boolean][] = msg.type === "change" && target.tag === "select" ? [...DOM_EVENTS.change, ["change", true]] : DOM_EVENTS[msg.type];
      const dom = [];
      for (const [wireType, bubbles] of types ?? []) {
        const type = pointerEventType(wireType, msg);
        if (type) dom.push(newDomEvent(type, target, msg, bubbles));
      }
      for (const e of dom) captureOutside(e);
      // Legacy pre-activation: flip a checkable under the click target before dispatch
      // (handlers read the new `checked`); a canceled click reverts it below.
      const preToggle = msg.type === "click" ? preFlip(target) : null;
      const pointer = dom.find(({ type }) => type === "pointerdown" || type === "pointerup" || type === "pointermove");
      const pointerHandler = pointer && fire(target, pointer.type, msg, pointer.defaultPrevented);
      const prevented = dom.some((event) => event.defaultPrevented) || Boolean(pointerHandler?.defaultPrevented);
      const event = fire(target, msg.type, msg, prevented);
      for (const e of dom) bubbleDomEvent(e, target);
      // Cancelable wheel: the host applied gpui's scrolling for this event synchronously,
      // before JS saw it, and undoes exactly that delta when this answer says a handler
      // canceled. Sent now — before the `settled` this dispatch's start scheduled — so the
      // undo lands before the settled draw presents the scrolled frame.
      if (msg.type === "wheel" && msg.seq != null) {
        send({ t: "wheel", seq: msg.seq, prevented: event.defaultPrevented || dom.some((e) => e.defaultPrevented) });
      }
      // The deferred clipboard default runs only when this answer is not canceled (see the
      // host's `clipboard_answer`): a canceled copy/cut writes what the handler's
      // `clipboardData.setData` collected instead of the selection, a canceled paste inserts
      // nothing. Sent before the `settled`, like the wheel answer.
      if (["copy", "cut", "paste"].includes(msg.type) && msg.seq != null && msg.clipboardData && target.hid != null) {
        const prevented = event.defaultPrevented || dom.some((e) => e.defaultPrevented);
        // An explicit `setData("text/plain", ...)` is the override — even an empty string,
        // which still clears the clipboard in a browser; no `setData` at all is no override.
        const overridden = prevented && msg.type !== "paste" && msg.clipboardData.types.includes("text/plain");
        send({ t: "clipboard", id: target.hid, seq: msg.seq, prevented, ...(overridden ? { text: msg.clipboardData.getData("text/plain") } : {}) });
      }
      if (!event.defaultPrevented) submitFrom(target, msg);
      if (msg.type === "keydown") {
        const preventedHere = event.defaultPrevented || dom.some((e) => e.defaultPrevented);
        if (!preventedHere) fireKeypress(target, msg);
      }
      if (msg.type === "click" && !event.defaultPrevented && !dom.some((e) => e.defaultPrevented)) activate(target, preToggle?.input ?? null);
      else if (preToggle) preToggle.undo();
      // An uncanceled press on a draggable element may become a drag (dnd.ts);
      // canceling `mousedown` (React or DOM) is the opt-out, as in a browser.
      if (msg.type === "mousedown" && (msg.button ?? 0) === 0 && !event.defaultPrevented && !dom.some((e) => e.defaultPrevented)) dnd.begin(target, msg);
    } finally {
      state.priority = prev;
    }
  }

  // The element under the pointer inside an <svg> at or below `node`: the host draws the svg as
  // one image and only knows its box, so the element is found by geometry. Null off any drawing.
  function svgTarget(node: HostElement, x: number, y: number) {
    const svgs = node.tag === "svg" ? [node] : subtree(node).filter((n) => n.tag === "svg" && !outermostSvg(n.parent));
    for (const svg of svgs.reverse()) {
      // The pointer can reach a drawing that nothing measured yet (the listener is its container):
      // its box is asked for and reported by the next frame. Laying out on the spot would block
      // every move, as drawings mount under the pointer (a chart tooltip's marks) or stay hidden.
      if (!svg.rect) svg.measure?.();
      const r = svg.rect;
      const local = viewportToLayout(svg, x, y);
      if (!local || r?.x == null || r.y == null || r.width == null || r.height == null) continue;
      const [left, top] = local;
      if (left < r.x || top < r.y || left > r.x + r.width || top > r.y + r.height) continue;
      const [k, ox, oy] = viewBoxScale(svg, r);
      return (hitTest(svg as unknown as SvgNode, (left - r.x) / k + ox, (top - r.y) / k + oy) as HostElement | null) ?? svg;
    }
    return null;
  }
  // Moving between elements of a drawing fires what a browser would: out/leave on the one left,
  // over/enter on the one entered (ApexCharts' and jsVectorMap's tooltips listen for these).
  let svgHover: HostElement | null = null;
  function hoverSvg(next: HostElement | null, msg: EventFields) {
    if (next === svgHover) return;
    const prev = svgHover;
    svgHover = next;
    // The host matches `:hover` on it (TailAdmin's map regions are filled from CSS).
    setSvgHover(next);
    const chain = (n: HostElement | null) => {
      const out = [];
      for (let e: HostElement | null = n; e?.tag; e = e.parent) {
        out.push(e);
        if (e.tag === "svg" && !outermostSvg(e.parent)) break;
      }
      return out;
    };
    const [from, to] = [chain(prev), chain(next)];
    // React's onPointerEnter/Leave too (MUI X Charts highlights a pie slice so); the outermost
    // <svg> is a box the host reports itself.
    const react = (n: HostElement, type: string) => (n.tag !== "svg" || outermostSvg(n.parent)) && fire(n, type, msg);
    if (prev) for (const type of ["pointerout", "mouseout"]) domEvent(type, prev, msg, true);
    for (const n of from.filter((n) => !to.includes(n))) {
      for (const type of ["pointerleave", "mouseleave"]) domEvent(type, n, msg, false);
      react(n, "mouseleave");
    }
    if (next) for (const type of ["pointerover", "mouseover"]) domEvent(type, next, msg, true);
    for (const n of to.filter((n) => !from.includes(n)).reverse()) {
      for (const type of ["pointerenter", "mouseenter"]) domEvent(type, n, msg, false);
      react(n, "mouseenter");
    }
  }

  return {
    dispatch,
    prefersDark: () => dark,
    viewportScale: () => scale,
    capture(node: HostElement, pointerId = 1) {
      // GPUiJS currently exposes the one always-active mouse pointer as pointerId 1.
      if (pointerId !== 1) throw new DOMException("The provided pointerId does not match any active pointer.", "NotFoundError");
      if (!node.isConnected) throw new DOMException("The element is not connected to the active document.", "InvalidStateError");
      if (pointerButtons === 0) return;
      pendingCapture = node;
      capturePointerId = pointerId;
    },
    releaseCapture(node: HostElement, pointerId?: number) {
      if (pointerId !== undefined && pointerId !== 1) throw new DOMException("The provided pointerId does not match any active pointer.", "NotFoundError");
      if (pendingCapture === node && (pointerId === undefined || capturePointerId === pointerId)) pendingCapture = null;
    },
    releaseWithin(root: HostElement) {
      const inside = (node: CaptureTarget | null): node is HostElement =>
        node != null && node !== DOCUMENT_CAPTURE && (node === root || subtree(root).includes(node));
      if (inside(pendingCapture)) pendingCapture = null;
      if (inside(effectiveCapture)) effectiveCapture = DOCUMENT_CAPTURE;
    },
    hasCapture: (node: HostElement, pointerId?: number) => pendingCapture === node && (pointerId === undefined || capturePointerId === pointerId),
    close: dnd.reset,
  };
}
