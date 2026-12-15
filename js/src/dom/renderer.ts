// React host config that mirrors host instances into the Rust tree as op batches (one per commit).
import type { ReactNode } from "react";
import type { AppFrame, RangeRect } from "../protocol/messages.ts";
import type { Fiber } from "react-reconciler";
import type { createHead } from "./head.ts";
import { readFile } from "node:fs/promises";
import { createHostReconciler } from "./reconciler.ts";
import { assetPath, dataBytes, fetchAsset, imageBytes, isRemote } from "../env/assets.ts";
import type { Props } from "./props.ts";
import { ConcurrentRoot, DiscreteEventPriority, NoEventPriority } from "react-reconciler/constants.js";
import { writableClassList, writableStyle } from "./inline-style.ts";
import { createEditing } from "./editing-controller.ts";
import { attributeChanged, CaretPosition, inserted, Range, removing, textChanged, type EditingNode, type TextChange } from "./editing.ts";
import { DetailsNode, DialogNode, ImageNode, imageSize } from "./elements.ts";
import { CanvasNode, MediaNode, mediaUpdate, skia } from "../env/media.ts";
import { decodeImage } from "../env/webgl.ts";
import { editChildren } from "./child-list.ts";
import { propagate } from "./event-dispatch.ts";
import { makeDomEvent, WIRE_FOR_DOM } from "./event-mapping.ts";
import { checkable, disabledState, isRangeInput } from "./form-fields.ts";
import { forgetLayoutRect, viewportRect } from "./layout-rect.ts";
import { detachedDocumentFor } from "./document-owner.ts";
import { domRect, makeResizeObserver } from "./resize-observer.ts";
import { createForms } from "./forms.ts";
import { reflectLibraryAttributes, reflectReactAttributes } from "./reflect-attributes.ts";
import { CommentNode, HostNode, INTERACTIVE, TextNode, type HostElement, type NodeOperations } from "./host-node.ts";
import { subtree, wireProps } from "./wire-props.ts";
import { createRendererCommits } from "./renderer-commits.ts";
import { createRendererDefaults } from "./renderer-defaults.ts";
import { createRendererDomEvents, type RendererReport } from "./renderer-dom-events.ts";
import { createRendererEvents, outermostSvg, type RendererEventState } from "./renderer-events.ts";
import { createRendererFrames } from "./renderer-frames.ts";
import { createIframeFrames } from "./iframe-providers.ts";

export type { RendererReport } from "./renderer-dom-events.ts";
export { trackStops } from "./event-dispatch.ts";
export { sameProps } from "./props.ts";

type HostSheets = ReturnType<typeof createHead>;
type MediaReport = Parameters<typeof mediaUpdate>[1];
type MediaOp = Extract<AppFrame, { t: "media" }>["op"];
type LiveNode = HostElement & { hid: number };
type ElementSeed = {
  hid: number;
  tag: string;
  props: Props;
  parent: HostElement | null;
  seq?: number;
  fiber?: Fiber | null;
  _value?: unknown;
  imperative?: boolean;
  svg?: boolean;
  scrolled?: [number, number];
};
type HostDom = NodeOperations & {
  paint(node: HostElement): void;
  media(node: HostElement, op: MediaOp, value?: number): void;
  toggled(node: HostElement): void;
  dialogOpened(node: HostElement): void;
  dialogClosed(node: HostElement): void;
  dialogEvent(node: HostElement, type: "close" | "cancel"): boolean;
  openPicker(node: HostElement): void;
  decodeImage(node: HostElement): void;
  probeImage(node: HostElement): void;
  loadImage(node: HostElement): Promise<void>;
  mediaEvent(node: HostElement, msg: MediaReport): void;
  adopt(node: HostElement): HostElement;
};

const noop = () => {};

// The size in the header, else (SVG, AVIF...) by decoding; null if it can't be decoded.
function sizeOf(bytes: Buffer) {
  const size = imageSize(bytes);
  if (size) return size;
  try {
    const { width, height } = decodeImage(bytes);
    return width ? { width, height } : null;
  } catch {
    return null;
  }
}

/** `sheets` (from `createHead`) lets React-rendered `<style>` elements style the window. */
export function createRenderer(
  send: (frame: AppFrame) => void,
  sheets?: HostSheets,
  { offscreen = false, dispatchSelectionChange }: {
    offscreen?: boolean;
    dispatchSelectionChange?: () => void;
  } = {},
) {
  let nextId = 2;
  let iframes: ReturnType<typeof createIframeFrames> | null = null;
  const instances = new Map<number | null | undefined, HostElement>();
  const state: RendererEventState = { priority: NoEventPriority, focused: null, pointerFocus: false };
  let focusVersion = 0;
  const forms = createForms({
    instances,
    fireInvalid: (control) => {
      const event = domEvent("invalid", control, {}, false);
      fire(control, "invalid", {}, event.defaultPrevented);
    },
    dispatchSubmit: (form) => defaults.dispatchSubmit(form),
    dispatchReset: (form) => defaults.dispatchReset(form),
    resetFormControls: (form) => defaults.resetFormControls(form),
  });
  const { addControlApi, addFormApi } = forms;
  const frames = createRendererFrames(send, dispatchSelectionChange);
  const commits = createRendererCommits({
    offscreen,
    send,
    instances,
    wire: (node) => wire(node),
    syncEditing: () => editing.sync(),
    dispatch: (report) => events.dispatch(report),
    flushSheets: () => sheets?.flush(),
    sheetsPending: () => sheets?.pending() ?? false,
  });
  const { queue, flush, later, live, emitProps, markMeasured, syncLayout, flushStyleWrites, queueStyleWrite } = commits;
  const dom: HostDom = {
    stylesPending: commits.stylesPending,
    treeLayoutPending: commits.treeLayoutPending,
    inspectStyle: (id, custom) => commits.inspect({ kind: "style", id, custom }),
    inspectOffset: commits.inspectOffset,
    inspectRange: commits.inspectRange,
    paint: commits.paint,
    // `play()`, `pause()`, `currentTime = s`... after the commits that made the element.
    media(n, op, value = 0) {
      flushStyleWrites();
      if (n.hid != null) send({ t: "media", id: n.hid, op, value });
    },
    // A details opened or closed: the others in its `name` group close, and `toggle` fires once
    // in a later task, with the state it left and the one it ends in.
    toggled(n) {
      if (n.wasOpen == null) {
        n.wasOpen = !n.open;
        setTimeout(() => {
          const [oldState, newState] = [n.wasOpen, n.open].map((o) => (o ? "open" : "closed"));
          n.wasOpen = null;
          if (oldState === newState) return;
          fire(n, "toggle");
          propagate(Object.assign(new Event("toggle"), { oldState, newState }), n);
        });
      }
      const name = n.getAttribute("name");
      if (n.open && name) for (const o of instances.values()) if (o !== n && o.tag === "details" && o.open && o.getAttribute("name") === name) o.open = false;
    },
    // A dialog took focus to its `autofocus` or first focusable element, else itself; closing gives
    // it back.
    dialogOpened(n) {
      n.restoreFocus = state.focused;
      const inside = subtree(n).slice(1);
      const enabled = inside.filter((k) => !disabledState(k));
      const focusable = (k: HostElement) => INTERACTIVE.has(k.tag ?? "") || k.tabIndex >= 0;
      (enabled.find((k) => k.props.autoFocus || k.hasAttribute("autofocus")) ?? enabled.find(focusable) ?? n).focus();
    },
    dialogClosed(n) {
      const back = n.restoreFocus;
      n.restoreFocus = null;
      if (back && instances.has(back.hid)) back.focus();
      setTimeout(() => dom.dialogEvent(n, "close"));
    },
    // `cancel` or `close` to React and DOM listeners; false when one cancelled it.
    dialogEvent(n, type) {
      const event = new Event(type, { cancelable: type === "cancel" });
      const react = fire(n, type);
      propagate(event, n);
      return !react.defaultPrevented && !event.defaultPrevented;
    },
    // Start decoding a source touched before its first renderer commit; drawing while pending is a no-op.
    decodeImage(n) {
      if (n.props.src) dom.loadImage(n).catch(noop);
    },
    // Its size, now, from the file's header.
    probeImage(n) {
      const bytes = imageBytes(n.props.src);
      if (bytes) n._size = sizeOf(bytes);
    },
    // An <img> loading as in a browser: `load` or `error` once its size is known, and a promise for
    // `decode()`. Both attached and detached sources need decoded pixels by the time load fires;
    // an application can draw either source in a load handler.
    loadImage(n) {
      const src = String(n.props.src ?? "");
      if (n.loading?.src === src) return n.loading.done;
      const file = isRemote(src) ? fetchAsset(src) : Promise.resolve(assetPath(src));
      const bytes = src.startsWith("data:") ? Promise.resolve(dataBytes(src)) : file.then((f) => (f ? readFile(f) : Promise.reject()));
      n._image = n._size = undefined;
      const done = bytes
        .then(async (b) => {
          if (n.loading?.done !== done || String(n.props.src ?? "") !== src) return { image: null, size: null };
          if (!b) return { image: null, size: null };
          let image: HostElement["_image"] = null;
          try { image = await skia().loadImage(b); } catch { /* The native host may still support this source. */ }
          // Native images still load when an app has no Skia addon or uses a header-only format.
          const size = image?.width && image.height ? { width: image.width, height: image.height } : sizeOf(b);
          return { image, size };
        }, () => ({ image: null, size: null }))
        .then(({ image, size }) => {
          if (n.loading?.done !== done || String(n.props.src ?? "") !== src) return;
          n._size = size;
          n._image = image;
          const type = size ? "load" : "error";
          fire(n, type);
          propagate(new Event(type), n);
          if (!size || !image) throw new DOMException(`The image at ${src} can't be decoded.`, "EncodingError");
        });
      n.loading = { src, done };
      return done;
    },
    // A media element's state changed (the host's report, or its own call): its events, which don't bubble.
    mediaEvent(n, msg) {
      if (!n.media) return;
      for (const type of mediaUpdate(n.media, msg)) {
        fire(n, type);
        propagate(new Event(type), n);
      }
    },
    insert(parent, child, before) {
      for (let ancestor: HostElement | null = parent; ancestor; ancestor = ancestor.parent) {
        if (ancestor === child) throw new DOMException("insertion would create a cycle", "HierarchyRequestError");
      }
      child = dom.adopt(child);
      if (child.dom !== dom) return;
      before?.parent === parent ? insert(parent, child, before) : append(parent, child);
      // A drawing JS hit-tests needs its place on screen; and its listeners may come along.
      if (child.tag === "svg" && !outermostSvg(parent)) {
        child.measured = true;
        for (let n: HostElement | null = parent; n?.tag; n = n.parent) {
          n.drawing = true;
          commits.markStyle(n);
        }
      }
      const svg = outermostSvg(child);
      if (svg) commits.markStyle(svg);
      later();
    },
    remove(parent, child) {
      // Detached, not freed: libraries attach removed nodes again (ApexCharts' measuring text).
      // shortcut: never freed in the host either; free them once something reports them garbage.
      // Removal pauses media in the host; a play() still waiting for playback to start is
      // interrupted by that pause whether or not the player had anything to pause yet.
      // Unless the same synchronous batch reinserts the element (a list reorder, or a
      // measuring swap like ApexCharts'): the host sees it still connected and never pauses,
      // so the rejection only happens once the batch settled and the element stayed detached.
      for (const n of subtree(child)) {
        const media = n.media;
        if (!media?.playWaits?.length) continue;
        queueMicrotask(() => {
          if (n.isConnected) return;
          for (const wait of media.playWaits?.splice(0) ?? []) {
            wait.reject(new DOMException("The play() request was interrupted by removing the element", "AbortError"));
          }
        });
      }
      detach(child);
      child.parent = null;
      iframes?.tree(child);
      events.releaseWithin(child);
      if (owned(parent) && live(parent) && live(child)) queue({ detach: [parent.hid, child.hid] });
      later();
    },
    touch(n) {
      commits.markStyle(n);
      later();
    },
    scroll(n, [x, y], smooth) {
      if (!live(n)) return;
      queue(smooth ? { smoothscroll: [n.hid, x, y] } : { scroll: [n.hid, x, y] });
      later();
    },
    // `showPicker()`: the host opens the control's internal picker popup.
    openPicker(n) {
      if (!live(n)) return;
      queue({ picker: n.hid });
      later();
    },
    // A field's selection set from JS: pending commits (a `setRangeText` value) go first, so
    // the host clamps against the new text, then the selection itself.
    setSelection(n, start, end, backward) {
      if (!live(n)) return;
      flushStyleWrites();
      send({ t: "setselection", id: n.hid, start, end, backward: Boolean(backward) });
    },
    setText(n, text, change) {
      changeText(n, text, change);
      later();
    },
    createElement(tag, svg = false) {
      const type = svg ? tag : tag.toLowerCase();
      const inst = node({ hid: nextId++, tag: type, props: {}, fiber: null, parent: null, seq: 0, imperative: true, svg });
      reflectLibraryAttributes(inst, type);
      if (["button", "input", "select", "textarea"].includes(type)) addControlApi(inst);
      if (type === "form") {
        inst.fireSubmit = (prevented) => fire(inst, "submit", {}, prevented);
        inst.fireDelegatedSubmit = (event) => delegatedSubmit(inst, event);
        addFormApi(inst);
      }
      instances.set(inst.hid, inst);
      if (!offscreen) {
        inst.wired = wire(inst);
        queue({ el: [inst.hid, type, inst.wired] });
      }
      later();
      return inst;
    },
    createText(text) {
      const inst = textNode(String(text), true);
      later();
      return inst;
    },
    createComment(data) {
      return Object.assign(Object.create(CommentNode), { dom, comment: String(data ?? ""), parent: null });
    },
    createFragment() {
      // Holds children until they move into a real parent; it never reaches the host.
      return Object.assign(Object.create(HostNode), { dom, nodeType: 11, type: "#document-fragment", props: {}, kids: [], parent: null, imperative: true });
    },
    // Moves a detached library-made node into this renderer, preserving object identity. Solid
    // templates are made at module scope (in the default document) and then mounted into another
    // window; recreating them would break the references the framework updates through.
    adopt(child) {
      return adoptNode(child);
    },
    release(n) {
      unfocusIfInside(n);
      events.releaseWithin(n);
      instances.delete(n.hid);
    },
    attributeChanged(n, name, old) {
      if (n.tag === "canvas" && (name === "width" || name === "height")) n.resetBitmap?.(name);
      attributeChanged(n, name, old);
    },
  };
  const editing = createEditing({
    insert: (parent, child, before) => {
      if (parent) dom.insert(parent as HostElement, child as HostElement, before as HostElement | null);
    },
    remove: (parent, child) => dom.remove(parent as HostElement, child as HostElement),
    setText: (n, text, change) => dom.setText(n as HostElement, text, change),
    createText: (text) => dom.createText(text),
    createComment: (text) => dom.createComment(text),
    createElement: (tag: string, svg?: boolean) => dom.createElement(tag, svg),
    createFragment: () => dom.createFragment(),
    root: () => html,
    instance: (id) => instances.get(id),
    focused: () => state.focused,
    setFocus: (n) => setFocus(n as HostElement),
    propagate: (event, target) => propagate(event, target as HostElement),
    fire: (target, type) => fire(target as HostElement, type),
    send: (msg) => send(msg),
    later,
  }, frames.notifySelection, offscreen);

  // What all of this renderer's nodes share, so a node holds only its own fields. `style` and
  // `classList` are made on first use: few nodes touch them, and a big mount makes tens of thousands.
  const Shared = Object.create(
    HostNode,
    Object.getOwnPropertyDescriptors({
      dom,
      dispatchHost: (report: RendererReport) => events.dispatch(report),
      relisten() {
        if (!instances.has(this.hid)) return;
        emitProps(this);
        const svg = outermostSvg(this);
        if (svg && svg !== this) emitProps(svg);
        flush();
      },
      // Ancestors too: layout code measures a node's containers alongside it (a drag handle and its group).
      measure() {
        markMeasured(this);
        flush();
      },
      measureNow(children: readonly HostElement[] = []) {
        markMeasured(this);
        for (const child of children) markMeasured(child);
        flush();
        syncLayout(this);
      },
      setPointerCapture(pointerId: number) {
        if (pointerId === undefined) throw new TypeError("Failed to execute 'setPointerCapture' on 'Element': 1 argument required, but only 0 present.");
        events.capture(this, pointerId);
      },
      releasePointerCapture(pointerId: number) {
        if (pointerId === undefined) throw new TypeError("Failed to execute 'releasePointerCapture' on 'Element': 1 argument required, but only 0 present.");
        events.releaseCapture(this, pointerId);
      },
      hasPointerCapture(pointerId: number) {
        if (pointerId === undefined) throw new TypeError("Failed to execute 'hasPointerCapture' on 'Element': 1 argument required, but only 0 present.");
        return events.hasCapture(this, pointerId);
      },
      setFocus,
      isFocused() {
        return state.focused === this;
      },
      isFocusVisible() {
        return state.focused === this && (!state.pointerFocus || this.tag === "textarea" ||
          (this.tag === "input" && !checkable(this) && !isRangeInput(this)) ||
          (this.isContentEditable && !this.parent?.isContentEditable));
      },
      hasFocusWithin() {
        return state.focused !== null && this.contains(state.focused);
      },
      get style() {
        return (this._style ??= writableStyle(this, () => queueStyleWrite(this)));
      },
      set style(v: HostElement["style"]) {
        this._style = v;
      },
      get classList() {
        return (this._classList ??= writableClassList(this));
      },
      set classList(v: HostElement["classList"]) {
        this._classList = v;
      },
    } satisfies ThisType<HostElement>),
  );
  // Solid's delegated handlers (`el.$$click = fn`; Solid itself listens on `document`) make the host
  // report the element's events, as a listener on it does: else a click finds no target but <body>.
  for (const type of Object.keys(WIRE_FOR_DOM)) {
    Object.defineProperty(Shared, "$$" + type, {
      get() {
        return this.delegated?.[type];
      },
      set(fn) {
        (this.delegated ??= {})[type] = fn;
        this.dom.touch(this);
      },
    });
  }
  // Solid delegates most events but not `submit`, which is synthesized here from a button
  // click or Enter instead of reported by the host, so it has no `WIRE_FOR_DOM` entry; a
  // `$$submit` handler (Solid's delegated form) is invoked by `delegatedSubmit` below.
  Object.defineProperty(Shared, "$$submit", {
    get() {
      return this.delegated?.submit;
    },
    set(fn) {
      (this.delegated ??= {}).submit = fn;
      this.dom.touch(this);
    },
  });
  const kinds: Record<string, object> = { canvas: CanvasNode, video: MediaNode, audio: MediaNode, details: DetailsNode, dialog: DialogNode, img: ImageNode };
  for (const [type, api] of Object.entries(kinds)) kinds[type] = Object.create(Shared, Object.getOwnPropertyDescriptors(api));
  const node = <Seed extends ElementSeed>(fields: Seed): HostElement & Seed => Object.assign(Object.create(kinds[fields.tag] ?? Shared), fields);

  // Re-keys a library-built subtree for this renderer. Connected nodes can move into and
  // out of detached documents, or be imported by cloning across native windows.
  function adoptNode(root: HostElement) {
    if (!root?.dom || root.dom === dom || !root.imperative) return root;
    if (root.isConnected && !offscreen && !detachedDocumentFor(root.dom)) return root;
    if (root.parent) root.dom.remove(root.parent, root);
    const migrate = (n: HostElement) => {
      if (n.dom === dom && instances.has(n.hid)) return;
      n.dom?.release?.(n);
      forgetLayoutRect(n);
      if (n.nodeType === 8) {
        n.dom = dom;
        return;
      }
      if (n.nodeType === 11) {
        n.dom = dom;
        for (const k of n.kids ?? []) migrate(k);
        return;
      }
      if (n.nodeType === 3) {
        n.dom = dom;
        n.hid = nextId++;
        instances.set(n.hid, n);
        queue({ txt: [n.hid, n.text ?? ""] });
        return;
      }
      if (n.nodeType !== 1 || n.tag == null) return;
      Object.setPrototypeOf(n, kinds[n.tag] ?? Shared);
      n.dom = dom;
      n.hid = nextId++;
      instances.set(n.hid, n);
      if (!offscreen) {
        n.wired = wire(n);
        queue({ el: [n.hid, n.tag, n.wired] });
      }
      for (const k of n.kids ?? []) {
        migrate(k);
        if (k.hid) queue({ append: [n.hid, k.hid] });
      }
      if (n.tag === "iframe") iframes?.tree(n);
      if (n._content) migrate(n._content);
    };
    migrate(root);
    return root;
  }
  const html = node({ hid: 0, tag: "html", props: {}, parent: null, scrolled: [0, 0] });
  const body = node({ hid: 1, tag: "body", props: {}, parent: html });
  html.kids = [body];
  const domEvents = createRendererDomEvents(body);
  const { fire, domEvent } = domEvents;
  const defaults = createRendererDefaults({
    send, instances, body, state, domEvents, forms, editKeydown: editing.keydown, emitProps, flush,
  });
  const { delegatedSubmit } = defaults;
  const events = createRendererEvents({
    send, instances, html, body, state, editing, frames, domEvents, defaults, sheets,
    mediaEvent: dom.mediaEvent,
    setFocusFromHost: (node) => changeFocus(node, false),
    setSvgHover(node) {
      queue({ hover: node?.hid ?? null });
      flush();
    },
  });
  const { dispatch } = events;
  instances.set(0, html).set(1, body);
  // `<body class>` from the app's index.html, which `gpuijs dev` passes on.
  if (!offscreen) {
    for (const c of (process.env.GPUIJS_BODY_CLASS ?? "").split(/\s+/).filter(Boolean)) body.classList.add(c);
  }

  const wire = (inst: HostElement) => {
    iframes?.changed(inst);
    return wireProps(inst, dom.loadImage);
  };

  // A React-rendered <style> (shadcn's ChartStyle) styles the window like one in document.head,
  // while it is mounted.
  function syncStyle(inst: HostElement) {
    if (inst.tag !== "style" || !sheets) return;
    const { dangerouslySetInnerHTML: html, children } = inst.props;
    inst.sheet ??= sheets.createStyle();
    inst.sheet.textContent = (html as { __html?: unknown } | null | undefined)?.__html ?? (typeof children === "string" ? children : "");
  }

  // A portal may target a container gpuijs doesn't own (Radix Select collects items in a detached
  // DocumentFragment); its children are tracked here but never shown.
  const owned = (parent: HostElement): parent is LiveNode => parent.hid != null;
  function textNode(text: string, imperative: boolean): HostElement & { hid: number; tag?: undefined; text: string } {
    const inst = Object.assign(Object.create(TextNode), { dom, hid: nextId++, text, imperative, parent: null });
    instances.set(inst.hid, inst);
    queue({ txt: [inst.hid, text] });
    return inst;
  }
  function changeText(node: HostElement, text: string, change?: TextChange) {
    const comment = node.nodeType === 8;
    const old = (comment ? node.comment : node.text) ?? "";
    if (comment) node.comment = text;
    else node.text = text;
    textChanged(node, old, change);
    if (live(node)) queue({ settext: [node.hid, text] });
  }
  function detach(child: HostElement) {
    if (!child.parent) return;
    removing(child.parent, child);
    editChildren(child.parent, "remove", child);
  }
  // The autofocus attribute applies when its element is inserted into the document, not only
  // inside a <dialog>: a mounted dialog or panel focuses its marked control, as a browser does.
  function autofocusInserted(child: HostElement) {
    if (!child.isConnected) return;
    const target = subtree(child).find((k) => k.tag && !disabledState(k) && (k.props.autoFocus || k.hasAttribute("autofocus")));
    target?.focus();
  }
  function append(parent: HostElement, child: HostElement) {
    if (child.sheet) sheets?.head.appendChild(child.sheet);
    detach(child);
    child.parent = parent;
    editChildren(parent, "append", child);
    inserted(parent, child);
    iframes?.tree(child);
    autofocusInserted(child);
    if (owned(parent) && live(parent) && live(child)) queue({ append: [parent.hid, child.hid] });
  }
  function insert(parent: HostElement, child: HostElement, before: HostElement) {
    if (child.sheet) sheets?.head.appendChild(child.sheet);
    detach(child);
    child.parent = parent;
    editChildren(parent, "insert", child, before);
    inserted(parent, child);
    iframes?.tree(child);
    autofocusInserted(child);
    if (!owned(parent) || !live(parent) || !live(child)) return;
    if (live(before)) return void queue({ insert: [parent.hid, child.hid, before.hid] });
    // Before a comment (the host doesn't have it): before the next node it has, else last.
    const kin = parent.kids ?? [];
    const next = kin.slice(kin.indexOf(child) + 1).find(live);
    queue(next ? { insert: [parent.hid, child.hid, next.hid] } : { append: [parent.hid, child.hid] });
  }
  function remove(parent: HostElement, child: HostElement) {
    detach(child);
    child.parent = null;
    iframes?.tree(child);
    events.releaseWithin(child);
    if (!owned(parent) || !live(parent) || !live(child)) return;
    queue({ remove: [parent.hid, child.hid] });
    unfocusIfInside(child);
    forget(child);
  }
  // The host frees a removed node's whole subtree at once, library-built nodes in it included, so
  // they're forgotten here too: a later write to one (a library tidying up its own nodes as it
  // unmounts) then sends nothing naming a node the host no longer has.
  function forget(n: HostElement) {
    instances.delete(n.hid);
    for (const k of n.kids ?? []) forget(k);
  }
  // A removed subtree can't stay focused: focus falls back to nothing (<body>), as in a browser.
  function unfocusIfInside(n: HostElement) {
    if (state.focused && (state.focused === n || subtree(n).includes(state.focused))) setFocus(null);
  }
  const reconciler = offscreen ? undefined : createHostReconciler({
    append,
    insert,
    remove,
    flush,
    allocateId: () => nextId++,
    createElement: (fields) => {
      const { tag: type } = fields;
      const inst = node(fields);
      reflectReactAttributes(inst, type);
      if (["button", "input", "select", "textarea"].includes(type)) addControlApi(inst);
      if (type === "form") {
        inst.fireSubmit = (prevented) => fire(inst, "submit", {}, prevented);
        inst.fireDelegatedSubmit = (event) => delegatedSubmit(inst, event);
        addFormApi(inst);
      }
      return inst;
    },
    register: (inst) => instances.set(inst.hid, inst),
    unregister: (inst) => instances.delete(inst.hid),
    queue,
    wire,
    syncStyle,
    emitProps,
    createText: (text) => textNode(text, false),
    setText: changeText,
    release: (inst) => {
      if (inst.sheet) sheets?.head.removeChild(inst.sheet);
      unfocusIfInside(inst);
    },
    setPriority: (p) => { state.priority = p; },
    getPriority: () => state.priority,
  });

  const logError = (err: unknown) => console.error(err);
  const root = reconciler?.createContainer(body, ConcurrentRoot, null, false, null, "", logError, logError, logError, noop, null);

  const ResizeObserver = makeResizeObserver({ emitProps: (target) => emitProps(target as unknown as HostElement), flush, isLive: (id) => instances.has(id) });
  iframes = offscreen ? null : createIframeFrames({
    connected: (node) => node.dom === dom && live(node) && node.isConnected,
    live: (node): node is LiveNode => node.dom === dom && live(node),
    flush,
    send,
    watch(node, resize) {
      const observer = new ResizeObserver(([entry]) => {
        const { width, height } = entry.contentRect;
        const deviceWidth = entry.devicePixelContentBoxSize[0]?.inlineSize;
        const scale = node.rect?.scale ?? (width > 0 && deviceWidth ? deviceWidth / width : 1);
        resize(Object.freeze({ width, height, devicePixelRatio: scale }));
      });
      // Device-pixel changes matter even when the CSS box did not change.
      observer.observe(node as unknown as Element, { box: "device-pixel-content-box" });
      return () => observer.disconnect();
    },
    event(node, type) {
      fire(node, type);
      if (node.isConnected) propagate(new Event(type), node);
    },
  });

  // Focus from JS (`el.focus()`): React handlers run now; the host focuses the native input or
  // shows `:focus` styles.
  function setFocus(node: HostElement | null) {
    if (node && (offscreen || !node.isConnected || disabledState(node))) return;
    changeFocus(node, true);
  }

  function notifyFocus(node: HostElement, type: "focus" | "blur", relatedTarget: HostElement | null, version: number) {
    const fields = { relatedTarget };
    propagate(makeDomEvent(type, { bubbles: false }, fields), node);
    if (focusVersion !== version) return;
    fire(node, type, fields);
    if (focusVersion !== version) return;
    propagate(makeDomEvent(type === "focus" ? "focusin" : "focusout", { bubbles: true }, fields), node);
  }

  function changeFocus(node: HostElement | null, notifyHost: boolean) {
    if (state.focused === node) return;
    const version = ++focusVersion;
    const prev = state.focused;
    const p = state.priority;
    state.priority = DiscreteEventPriority;
    try {
      state.focused = null;
      if (prev && instances.has(prev.hid)) notifyFocus(prev, "blur", node, version);
      // A focus listener can focus another element, including on the same stack.
      if (focusVersion !== version) return;
      state.focused = node;
      if (node) notifyFocus(node, "focus", prev, version);
    } finally {
      state.priority = p;
    }
    if (focusVersion !== version) return;
    editing.focusChanged(node);
    if (notifyHost) {
      queue({ focus: node?.hid ?? null });
      // The native renderer applies focus after syncing the commit's control props.
      // A pending type change must reach it in the same commit as the focus request.
      flushStyleWrites();
    }
  }

  return {
    render(element: ReactNode) {
      if (reconciler && root) reconciler.updateContainer(element, root, null, null);
    },
    /** The `<body>` host node, for `document.body` (portals mount into it). */
    body,
    ResizeObserver,
    /** Whether this batch attached content to the real document rather than a detached template. */
    hasConnectedInsertion(ops: Extract<AppFrame, { t: "commit" }>["ops"]) {
      return ops.some((op) => {
        const parent = "append" in op ? op.append[0] : "insert" in op ? op.insert[0] : null;
        return parent !== null && instances.get(parent)?.isConnected;
      });
    },
    /** Whether `node` belongs to this renderer's window. */
    owns: (node: unknown) => (node as { dom?: unknown } | null | undefined)?.dom === dom,
    measureElements(elements: readonly Element[]): DOMRect[] {
      const nodes: HostElement[] = [];
      for (const element of elements) {
        const node = element as unknown as HostElement;
        if (node?.dom !== dom) throw new TypeError("Expected elements from the same GPUiJS window");
        nodes.push(node);
      }
      if (nodes.length) {
        for (const node of nodes) markMeasured(node);
        flush();
        syncLayout(nodes[0]);
      }
      return nodes.map((node) => domRect(viewportRect(node)));
    },
    /** Marks the native window closed: pending callbacks stop and forced layout becomes a no-op. */
    close() {
      iframes?.close();
      editing.close();
      commits.close();
      frames.close();
      events.close();
    },
    /** `document.activeElement`: the focused host node, or <body>. */
    activeElement: () => state.focused ?? body,
    selection: editing.selection,
    inspect: commits.inspect,
    caretPositionFromPoint(x: number, y: number) {
      if (process.env.GPUIJS_CARET_POSITION !== "1") return null;
      const hit = commits.inspect<readonly [id: number, offset: number]>({ kind: "caret", point: [x, y] });
      if (!hit) return null;
      const [id, offset] = hit;
      const node = instances.get(id);
      if (!node?.isConnected) return null;
      return new CaretPosition(node as unknown as Node, offset, () => {
        if (!node.isConnected) return null;
        if (node.nodeType === 3) {
          if (offset > (node.text?.length ?? 0)) return null;
          const range = new Range(node as unknown as EditingNode);
          range.setStart(node as unknown as EditingNode, offset);
          range.collapse(true);
          return range.getClientRects().item(0);
        }
        const rect = commits.inspect<RangeRect>({ kind: "caretrect", id, offset });
        return rect ? new DOMRect(...rect) : null;
      });
    },
    elementFromPoint(x: number, y: number) {
      const hit = syncLayout(body, [x, y])?.hit;
      return hit == null ? null : instances.get(hit) ?? null;
    },
    elementsFromPoint(x: number, y: number) {
      const answer = syncLayout(body, [x, y], true);
      const hits = answer?.hits ?? (answer?.hit == null ? [] : [answer.hit]);
      const elements: HostElement[] = [];
      for (const hit of hits) {
        const node = instances.get(hit);
        if (node) elements.push(node);
      }
      return elements;
    },
    setRootClass(className: string) {
      html.props = { ...html.props, className };
      emitProps(html);
      flush();
    },
    /** An attribute on <html> (MUI's `data-mui-color-scheme`); `null` removes it. */
    setRootAttribute(name: string, value: string | null) {
      const { [name]: _, ...rest } = html.props;
      html.props = value == null ? rest : { ...rest, [name]: String(value) };
      emitProps(html);
      flush();
    },
    /** Whether the system appearance is dark, as `(prefers-color-scheme: dark)` matches. */
    prefersDark: events.prefersDark,
    viewportScale: events.viewportScale,
    dispatch,
    requestAnimationFrame: frames.requestAnimationFrame,
    cancelAnimationFrame: frames.cancelAnimationFrame,
    /** `document.visibilityState`: "hidden" while the window is minimised, covered or on another Space. */
    visibilityState: frames.visibilityState,
    /** `document.createElement(NS)`, `createTextNode`, `createComment`, `createDocumentFragment` for library-built DOM. */
    createElement: (tag: string, svg?: boolean) => dom.createElement(tag, svg),
    createTextNode: (text: string) => dom.createText(text),
    createComment: (data: string) => dom.createComment(data),
    createDocumentFragment: () => dom.createFragment(),
    adoptNode,
  };
}
