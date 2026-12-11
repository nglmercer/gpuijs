import { assetPath, fetchAsset, isRemote } from "../env/assets.ts";
import type { WireProps } from "../protocol/messages.ts";
import { DRAG_HANDLER_PROPS, EVENT_ENTRIES, WIRE_FOR_DOM } from "./event-mapping.ts";
import { checkable, controlWriteValue, isDraggableNode, isFileInput, on } from "./form-fields.ts";
import { ATTRS, type Props } from "./props.ts";
import { styleToCss, type StyleDecl } from "./style.ts";

interface WireNode {
  tag?: string;
  props: Props;
  svg?: boolean;
  styleWrites?: StyleDecl;
  suspended?: boolean;
  kids?: WireNode[];
  listeners?: Record<string, readonly unknown[]>;
  delegated?: Record<string, unknown>;
  drawing?: WireNode | boolean | null;
  written?: unknown;
  checked?: boolean;
  indeterminate?: boolean;
  wiredSrc?: unknown;
  _image?: unknown;
  _size?: unknown;
  seq?: number;
  isModal?: boolean;
  observers?: { size: number };
  measured?: boolean;
  width?: number;
  height?: number;
  relisten?(): void;
  getAttribute?(name: string): string | null;
}

const HOVER = new Set(["mouseover", "mouseout", "pointerover", "pointerout"]);
const noop = () => {};

// SVG subtrees are serialized back to markup by the host, so their elements carry every attribute.
export const SVG_TAGS = new Set(
  "svg g path circle ellipse line polyline polygon rect text tspan defs linearGradient radialGradient stop clipPath mask use symbol pattern title desc foreignObject".split(" "),
);
const SVG_SKIP = new Set(["children", "className", "style", "key", "ref", "dangerouslySetInnerHTML", "suppressHydrationWarning"]);
const SVG_CAMEL = new Set(
  "viewBox preserveAspectRatio gradientUnits gradientTransform patternUnits patternContentUnits patternTransform clipPathUnits maskUnits maskContentUnits markerWidth markerHeight refX refY textLength lengthAdjust spreadMethod stdDeviation pathLength startOffset".split(" "),
);
/** React prop name -> SVG attribute name, following react-dom (`strokeWidth` -> `stroke-width`). */
function svgAttr(k: string) {
  if (SVG_CAMEL.has(k)) return k;
  if (k === "xlinkHref") return "href";
  return k.replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
}

const STREAMED = new Set(["video", "audio", "source"]);

export function subtree<Node extends { tag?: string; kids?: readonly Node[] }>(node: Node): Node[] {
  return [node, ...(node.kids ?? []).filter((child) => child.tag).flatMap(subtree)];
}

export function wireProps<Node extends WireNode>(inst: Node, loadImage: (node: Node) => Promise<unknown>): WireProps {
  const { props } = inst;
  const events: string[] = [];
  const attrs: Record<string, string> = {};
  const out: WireProps = { class: String(props.className ?? ""), events, attrs };
  if (props.id != null) out.id = String(props.id);
  const inputStyle = props.style as StyleDecl | undefined;
  let style = inst.styleWrites ? styleToCss({ ...inputStyle, ...inst.styleWrites }) : inputStyle ? styleToCss(inputStyle) : "";
  if (inst.suspended) style += ";display:none";
  if (style) out.style = style;
  for (const [prop, type] of EVENT_ENTRIES) {
    if (typeof props[prop] === "function" && !events.includes(type)) events.push(type);
  }
  // HTML5 drag and drop (dnd.ts) rides on pointer events: a source (`draggable`, or a
  // `dragstart` handler) needs its press, the moves that cross the drag threshold and
  // the release; a drop target's handlers need the moves over it and the release.
  // (DOM drag listeners get the same wiring through `WIRE_FOR_DOM` below.)
  {
    const hasDragProp = (types: (keyof typeof DRAG_HANDLER_PROPS)[]) => types.some((t) => DRAG_HANDLER_PROPS[t].some((p) => typeof props[p] === "function" || typeof props[p + "Capture"] === "function"));
    const wants: string[] = [];
    if (isDraggableNode(inst) || hasDragProp(["dragstart", "drag", "dragend"])) wants.push("mousedown", "mousemove", "mouseup");
    if (hasDragProp(["dragenter", "dragover", "dragleave", "drop"])) wants.push("mousemove", "mouseup");
    for (const type of wants) if (!events.includes(type)) events.push(type);
  }
  // An <svg> is one image to the host: it reports what its elements listen for, and JS finds
  // the element under the pointer (see `svgTarget`).
  const listening = inst.tag === "svg" ? subtree<WireNode>(inst) : [inst];
  for (const n of listening) {
    if (!n.listeners && !n.delegated) continue;
    const handled = Object.entries(n.listeners ?? {}).filter(([, list]) => list.length).map(([type]) => type);
    for (const [domType, fn] of Object.entries(n.delegated ?? {})) if (fn) handled.push(domType);
    for (const domType of handled) {
      // Crossing into a drawing's elements fires over/out, which the host can't see: it
      // reports the moves over the drawing instead.
      const drawing = inst.tag === "svg" || inst.drawing;
      const types = HOVER.has(domType) && drawing ? [WIRE_FOR_DOM[domType], "mousemove", "mouseleave"] : [WIRE_FOR_DOM[domType]];
      for (const type of types) if (type && !events.includes(type)) events.push(type);
    }
  }
  // Real react-dom listens at the document. Its handlers must still see the innermost hit target,
  // so document-level listener registration makes every element report that host event.
  const delegated = (globalThis as { __gpuiDocumentEvents?: Set<string> }).__gpuiDocumentEvents;
  for (const [domType, hostType] of Object.entries(WIRE_FOR_DOM)) {
    if (delegated?.has(domType) && hostType && !events.includes(hostType)) events.push(hostType);
  }
  // Submit and reset buttons need their clicks reported even without a handler: submitting
  // (or resetting) is the default action.
  if (inst.tag === "button" && ["submit", "reset"].includes(String(props.type ?? "submit").trim().toLowerCase()) && !events.includes("click")) events.push("click");
  // Checkable controls and labels have click activation behavior even when the page listens only
  // for `change` (controlled radio groups do). Wire their clicks instead of relying on the
  // document fallback's hit-target reconstruction.
  if ((checkable(inst) || inst.tag === "label") && !events.includes("click")) events.push("click");
  const svg = inst.svg || SVG_TAGS.has(inst.tag ?? "");
  for (const [k, v] of Object.entries(props)) {
    if (v == null || typeof v === "function" || typeof v === "object") continue;
    // A false boolean attribute (`required={false}`) is absent, as react-dom leaves it.
    if (Object.hasOwn(ATTRS, k)) {
      if (v !== false) attrs[ATTRS[k]] = String(v);
    }
    // data-*, aria-* and other custom attributes (cmdk's `cmdk-item`), as react-dom passes them through.
    else if (k.includes("-")) attrs[k] = String(v);
    else if (svg && !SVG_SKIP.has(k)) attrs[svgAttr(k)] = String(v);
  }
  // A file input is not directly editable; its text is the chosen fake path written after
  // the native picker answers. Keeping it host-readonly also makes clicks selection-only.
  if (isFileInput({ tag: inst.tag, props, getAttribute: (name: string) => attrs[name] ?? null })) attrs.readonly ??= "";
  const configured = props.value ?? props.defaultValue;
  const control = { tag: inst.tag, props, getAttribute: (name: string) => attrs[name] ?? null };
  const value = inst.written ?? (configured == null ? undefined : controlWriteValue(control, configured));
  if (value != null) out.value = String(value);
  if (props.placeholder != null) out.placeholder = String(props.placeholder);
  if (on(props.disabled)) {
    out.disabled = true;
    attrs.disabled = "";
  }
  // Boolean attribute: present only when true (the UA sheet hides `[hidden]`).
  if (props.hidden != null && props.hidden !== false) attrs.hidden = "";
  if (props.open === true || props.open === "") attrs.open = "";
  // `false` too, which makes a node inside editable content uneditable.
  const editable = props.contentEditable ?? props.contenteditable;
  if (editable != null) attrs.contenteditable = String(editable);
  // The host matches these state pseudos on the serialized attrs (`.radio:checked ~ .box`).
  // They are internal state, not reflected content attributes.
  if (inst.tag === "input" && inst.checked) attrs.checked = "";
  if (inst.tag === "input" && inst.indeterminate) attrs.indeterminate = "";
  // An <img> with a new source loads it for its listeners (`new Image()` preloaders, Three's ImageLoader).
  if (inst.tag === "img" && inst.wiredSrc !== props.src) {
    inst.wiredSrc = props.src;
    inst._image = inst._size = undefined;
    const heard = inst.listeners?.load?.length || inst.listeners?.error?.length || props.onLoad || props.onError;
    if (props.src != null && heard) loadImage(inst).catch(noop);
  }
  if (props.src != null) {
    out.src = assetPath(String(props.src));
    // Not downloaded yet: show it once it is. Media streams from the URL instead.
    if (isRemote(out.src) && !STREAMED.has(inst.tag ?? "")) fetchAsset(out.src).then((file) => file && inst.relisten?.());
  }
  // Its size, however it was set (`canvas.width = 600` too): the host's box before CSS sizes it.
  if (inst.tag === "canvas") Object.assign(attrs, { width: String(inst.width), height: String(inst.height) });
  if (inst.tag === "input") out.seq = inst.seq;
  if (inst.isModal) out.modal = true;
  // Pointer-tracking code reads the element's rect on every move (Recharts' tooltip).
  if (inst.observers?.size || inst.measured || events.includes("mousemove")) out.measure = true;
  // The host defaults what is left out; a 10k-row mount sends megabytes of these.
  if (!events.length) delete out.events;
  if (!out.class) delete out.class;
  for (const _ in attrs) return out;
  delete out.attrs;
  return out;
}
