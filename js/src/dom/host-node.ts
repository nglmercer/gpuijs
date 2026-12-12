import type { Fiber } from "react-reconciler";
import type { Image } from "@napi-rs/canvas";
import { bbox, rootBox, type SvgNode } from "../env/svg-geometry.ts";
import type { InspectedStyle, WireProps, LayoutRect, RangePart, RangeRect } from "../protocol/messages.ts";
import { settleKids, type ChildList } from "./child-list.ts";
import { isContentEditable, normalizeText, replaceData, splitText, substringData, type EditingNode, type TextChange } from "./editing.ts";
import { propagate, type Listener } from "./event-dispatch.ts";
import { WIRE_FOR_DOM } from "./event-mapping.ts";
import { checkable, clampSelectionIndex, inputTypeOf, isColorInput, isDateInput, isDraggableNode, isFileInput, isRangeInput, controlWriteValue, dateStepIsAny, formatDateValue, numberValueForReading, on, optionDisabled, parseDateValue, parseTemporalValue, sanitizeColorValue, sanitizeDateValue, sanitizeNumberValue, sanitizeRange, sanitizeTemporalValue, selectionSupported, radioGroupUnchecked, steppedDateValue, steppedInputValue, steppedTemporalValue, temporalStepIsAny, temporalTypeOf, temporalValueAsDateMs, formatTemporalValue } from "./form-fields.ts";
import { osFileFromPath } from "./data-transfer.ts";
import { fileList, GPUiJSFileList } from "./file-list.ts";
import type { createHead } from "./head.ts";
import { isRawTextElement, parseMarkup, type MarkupNode } from "./markup.ts";
import { ATTRS, ATTR_PROPS, PROP_SPELLINGS, type Props } from "./props.ts";
import { domRect } from "./resize-observer.ts";
import { matchComplex, parseSelector, querySelectorTree } from "./selectors.ts";
import { styleToCss, type StyleDecl } from "./style.ts";
import { domRectList, layoutRect, viewportRect } from "./layout-rect.ts";
import { offsetBox, offsetPosition, type OffsetBox } from "./offsets.ts";
import { SVG_TAGS } from "./wire-props.ts";
import { detachedDocumentFor, documentRootFor, findElement, isWindowRoot } from "./document-owner.ts";
import { reveal, scrollGeometry, scrollNode } from "./scroll.ts";

type SelectionDirection = "none" | "forward" | "backward";
type StyleElement = ReturnType<ReturnType<typeof createHead>["createStyle"]>;
type Insertion = HostElement | StyleElement | null | undefined;

interface NodeReceiver {
  parent: HostElement | null;
  nextSibling: HostElement | null;
  dom: NodeOperations;
  remove(): void;
}

interface TextReceiver extends HostElement {
  text: string;
  data: string;
  comment: string;
  tag?: undefined;
  kids?: HostElement[];
}

export interface NodeOperations {
  createElement(tag: string, svg?: boolean): HostElement;
  createText(text: unknown): HostElement & { tag?: undefined; text: string };
  createComment(text: unknown): HostElement;
  createFragment(): HostElement;
  insert(parent: HostElement, node: HostElement, before: HostElement | null): void;
  remove(parent: HostElement, node: HostElement): void;
  setText(node: HostElement, text: string, change?: TextChange): void;
  release(node: HostElement): void;
  scroll(node: HostElement, where: [number, number], smooth?: boolean): void;
  openPicker?(node: HostElement): void;
  treeLayoutPending?(): boolean;
  stylesPending(): boolean;
  inspectStyle?(id: number, custom?: string): InspectedStyle | string | null;
  inspectOffset?(id: number): OffsetBox | undefined;
  inspectRange?(parts: readonly RangePart[]): readonly RangeRect[] | null;
  touch(node: HostElement): void;
  setSelection(node: HostElement, start: number, end: number, backward: boolean): void;
  attributeChanged(node: HostElement, name: string, previous: unknown): void;
}

interface HostAnimation {
  finished: Promise<void | HostAnimation>;
}

export interface HostElement extends NodeReceiver, ChildList<HostElement> {
  _style?: HostElement["style"];
  _classList?: ReturnType<typeof import("./inline-style.ts").writableClassList>;
  classList: ReturnType<typeof import("./inline-style.ts").writableClassList>;
  checked?: boolean;
  indeterminate?: boolean;
  matchesIndeterminate?(): boolean;
  disabled?: boolean;
  open?: boolean;
  wasOpen?: boolean | null;
  restoreFocus?: HostElement | null;
  _restoreChecked?: boolean;
  isModal?: boolean;
  show?(): void;
  showModal?(): void;
  returnValue?: string;
  requestClose?(): void;
  close?(returnValue?: string): void;
  focus(options?: FocusOptions): void;
  click(): void;
  files?: GPUiJSFileList | null;
  options?: HostElement[];
  selectedOptions?: HostElement[];
  selectedIndex?: number;
  selected?: boolean;
  _selected?: boolean;
  multiple?: boolean;
  stepUp?(count?: number): void;
  stepDown?(count?: number): void;
  showPicker?(): void;
  _setFilePaths?(paths: readonly string[]): void;
  tabIndex: number;
  contains(other: HostElement | null): boolean;
  querySelector(selector: string): HostElement | null;
  drawing?: boolean;
  measured?: boolean;
  measure?(): void;
  observers?: Set<{ notify(node: HostElement): void }>;
  delegated?: Record<string, ((event: Event) => unknown) | EventListenerObject | null>;
  _image?: Image | null;
  _size?: { width: number; height: number } | null;
  loading?: { src: string; done: Promise<void> };
  wired?: WireProps;
  wiredSrc?: unknown;
  seq?: number;
  suspended?: boolean;
  resetBitmap?(dimension: "width" | "height"): void;
  width?: number;
  height?: number;
  pixels?(): { width: number; height: number; data: Uint8Array | Uint8ClampedArray } | null;
  media?: Parameters<typeof import("../env/media.ts").mediaUpdate>[0];
  fireInvalid?: () => void;
  hid?: number;
  id: string;
  htmlFor: string;
  readonly control: HostElement | null;
  nodeName: string;
  type?: string;
  get colSpan(): number;
  set colSpan(value: number | string);
  get rowSpan(): number;
  set rowSpan(value: number | string);
  dataset: Record<string, string>;
  lastChild: HostElement | null;
  $$click?: unknown;
  blur(): void;
  draggable: boolean;
  dispatchEvent(event: Event): boolean;
  compareDocumentPosition(other: HostElement): number;
  setSelectionRange(start: number, end: number, direction?: SelectionDirection): void;
  setRangeText(replacement: string, start?: number, end?: number, mode?: SelectionMode): void;
  selectionDirection?: SelectionDirection | null;
  form?: HostElement | null;
  validity?: ValidityState;
  validationMessage?: string;
  willValidate?: boolean;
  setCustomValidity?(message: string): void;
  checkValidity?(): boolean;
  reportValidity?(): boolean;
  reset?(): void;
  onsubmit?: ((event: Event) => unknown) | null;
  elements?: readonly HostElement[] & { namedItem(name: string): HostElement | null; [name: string]: unknown };
  paused?: boolean;
  ended?: boolean;
  duration?: number;
  videoWidth?: number;
  autoplay?: boolean;
  naturalWidth?: number;
  complete?: boolean;
  decoded?(): Image | null;
  currentTime?: number;
  volume?: number;
  playbackRate?: number;
  play?(): Promise<void>;
  pause?(): void;
  offsetTop: number;
  offsetLeft: number;
  offsetParent: HostElement | null;
  offsetWidth: number;
  offsetHeight: number;
  clientWidth: number;
  clientHeight: number;
  clientLeft: number;
  getBBox(): DOMRect;
  closest(selector: string): HostElement | null;
  replaceChildren(...nodes: Insertion[]): void;
  requestSubmit?(): void;
  animate(keyframes: Keyframe[] | null, options?: KeyframeAnimationOptions): {
    finished: Promise<unknown>;
    onfinish: ((event: { type: string }) => void) | null;
  };
  setPointerCapture?(id: number): void;
  releasePointerCapture?(id: number): void;
  hasPointerCapture?(id: number): boolean;
  className: string;
  tag?: string;
  nodeType?: number;
  text?: string;
  comment?: string;
  svg?: boolean;
  imperative?: boolean;
  fiber?: Fiber | null;
  props: Props;
  style: ReturnType<typeof import("./inline-style.ts").writableStyle>;
  styleWrites?: Record<PropertyKey, string>;
  sheet?: StyleElement;
  rect?: Partial<LayoutRect>;
  scrolled?: [number, number];
  attrWrites?: Set<string>;
  listeners?: Record<string, Listener[]>;
  handlers?: Record<string, { f: Function; listener: EventListener } | null>;
  _checked?: boolean;
  _indeterminate?: boolean;
  _value?: unknown;
  written?: unknown;
  _files?: GPUiJSFileList;
  _selectionStart?: number;
  _selectionEnd?: number;
  _selectionDirection?: SelectionDirection;
  _content?: HostElement;
  content?: HostElement;
  tagName?: string;
  value?: unknown;
  valueAsNumber?: number;
  valueAsDate?: Date | null;
  selectionStart?: number | null;
  selectionEnd?: number | null;
  kids?: HostElement[];
  childNodes: HostElement[];
  children: HostElement[];
  firstChild: HostElement | null;
  parentElement: HostElement | null;
  parentNode: HostElement | null;
  data?: string;
  outerHTML: string;
  select(): void;
  $$submit?: (event: Event) => unknown;
  textContent: string | null;
  innerHTML: string;
  isConnected: boolean;
  scrollTop: number;
  scrollLeft: number;
  scrollWidth: number;
  scrollHeight: number;
  closestSvg(): HostElement | null;
  getBoundingClientRect(): DOMRect;
  getClientRects(): DOMRectList;
  getRootNode(): Document | HostElement;
  ensureLayout(children?: readonly HostElement[]): void;
  clientRect(visual?: boolean, ancestors?: readonly HostElement[]): Partial<LayoutRect> | undefined;
  laidOut(children?: readonly HostElement[]): Partial<LayoutRect>;
  getAttribute(name: string): string | null;
  getAttributeNames(): string[];
  hasAttributes(): boolean;
  setAttribute(name: string, value: unknown): void;
  hasAttribute(name: string): boolean;
  removeAttribute(name: string): void;
  toggleAttribute(name: string, force?: boolean): boolean;
  append(...nodes: (HostElement | string)[]): void;
  replaceWith(...nodes: (HostElement | string)[]): void;
  appendChild<T extends Insertion>(node: T): T;
  insertBefore<T extends Insertion>(node: T, before: HostElement | null): T;
  removeChild<T extends Insertion>(node: T): T;
  insertAdjacentElement(where: InsertPosition, node: HostElement): unknown;
  cloneNode(deep?: boolean): HostElement;
  matches(selector: string): boolean;
  querySelectorAll(selector: string): HostElement[];
  addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void;
  removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void;
  setFocus(node: HostElement | null): void;
  isFocused(): boolean;
  isFocusVisible(): boolean;
  hasFocusWithin(): boolean;
  readonly isContentEditable: boolean;
  measureNow?(children?: readonly HostElement[]): void;
  relisten?(): void;
  scroll(x?: number | ScrollToOptions | null, y?: number): void;
  scrollBy(x?: number | ScrollToOptions | null, y?: number): void;
  scrollTo(x?: number | ScrollToOptions | null, y?: number): void;
  scrollIntoView(options?: boolean | ScrollIntoViewOptions): void;
  dispatchHost?(event: { id?: number; type: string }): void;
  fireSubmit?(prevented: boolean): void;
  fireDelegatedSubmit?(event: Event): void;
}

export const INTERACTIVE = new Set(["a", "button", "input", "select", "textarea"]);
const LABELABLE = new Set(["button", "input", "meter", "output", "progress", "select", "textarea"]);
const labelable = (node: HostElement) =>
  !node.svg && LABELABLE.has(node.tag ?? "") && (node.tag !== "input" || inputTypeOf(node) !== "hidden");
const noop = () => {};

function isStyleElement(node: Insertion): node is StyleElement {
  return node?.nodeType === 1 && !("hid" in node && node.hid != null) && node.sheet !== undefined;
}

function isHostElement(node: Insertion): node is HostElement {
  return node != null;
}

const isCapture = (options?: boolean | EventListenerOptions) => options === true || (typeof options === "object" && options?.capture === true);
// A string passed to `append`/`before`/... becomes a text node, as in the DOM.
const asNode = (at: NodeReceiver, n: HostElement | string) => (typeof n === "object" && n ? n : at.dom.createText(String(n)));
// `before`/`after`/`replaceWith`, which elements and text nodes share.
const CHILD_NODE = {
  before(...nodes: (HostElement | string)[]) {
    for (const n of nodes) this.parent?.insertBefore(asNode(this, n), this);
  },
  after(...nodes: (HostElement | string)[]) {
    const next = this.nextSibling;
    for (const n of nodes) this.parent?.insertBefore(asNode(this, n), next);
  },
  replaceWith(...nodes: (HostElement | string)[]) {
    const parent = this.parent;
    if (!parent) return;
    const next = this.nextSibling;
    this.remove();
    for (const n of nodes) parent.insertBefore(asNode(this, n), next);
  },
} satisfies ThisType<HostElement>;

const VOID_TAGS = new Set("area base br col embed hr img input link meta source track wbr".split(" "));
const ATTR_NAMES: Record<string, string> = { className: "class", htmlFor: "for", tabIndex: "tabindex" };
const SKIP_ATTRS = new Set(["children", "key", "ref", "dangerouslySetInnerHTML", "suppressHydrationWarning", "suppressContentEditableWarning"]);
const escapeText = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/\u00a0/g, "&nbsp;");
// A node as markup, for `innerHTML`/`outerHTML` reads. React's text nodes are plain `{ text }`s.
function serialize(n: HostElement): string {
  if (n.nodeType === 8) return `<!--${n.comment}-->`;
  if (!n.tag) {
    const text = n.text ?? "";
    const parent = n.parent;
    return parent?.tag && !parent.svg && isRawTextElement(parent.tag) ? text : escapeText(text);
  }
  if (n.nodeType === 11) return n.childNodes.map(serialize).join("");
  let out = `<${n.tag}`;
  for (const [k, v] of Object.entries(n.props ?? {})) {
    if (k === "style" || SKIP_ATTRS.has(k) || v == null || typeof v === "function" || typeof v === "object") continue;
    if (v === false && !/^(data|aria)-/.test(k)) continue;
    out += ` ${ATTR_NAMES[k] ?? ATTRS[k] ?? k}="${String(v === true ? "" : v).replace(/&/g, "&amp;").replace(/"/g, "&quot;")}"`;
  }
  const css = styleToCss({ ...(typeof n.props?.style === "object" ? n.props.style : {}), ...n.styleWrites });
  if (css) out += ` style="${css.split(";").map((d) => d.replace(":", ": ")).join("; ")};"`;
  out += ">";
  if (VOID_TAGS.has(n.tag)) return out;
  const kids = n.tag === "template" ? n.content?.childNodes ?? [] : n.childNodes;
  return out + kids.map(serialize).join("") + `</${n.tag}>`;
}

const selectionError = (message: string, name = "InvalidStateError") => new DOMException(message, name);

// What the control shows for chosen files: one filename, or the count as browser file inputs do.
const fileLabel = (files: readonly File[]) => files.length === 0 ? "" : files.length === 1 ? files[0].name : `${files.length} files`;

function selectOptions(select: HostElement): HostElement[] {
  const options: HostElement[] = [];
  const walk = (node: HostElement): void => {
    for (const child of node.kids ?? []) child.tag === "option" ? options.push(child) : walk(child);
  };
  walk(select);
  return options;
}

function ownerSelect(option: HostElement): HostElement | undefined {
  const parent = option.parent;
  if (parent?.tag === "select") return parent;
  if (parent?.tag === "optgroup" && parent.parent?.tag === "select") return parent.parent;
}

// What a ref to a host element exposes. Libraries like Radix call DOM methods on refs in effects;
// gpuijs has no DOM, so these answer from the tree where they can and do nothing otherwise.
export const HostNode = {
  nodeType: 1,
  get tagName() {
    // As in a browser, only HTML names are uppercased (ApexCharts walks up to `nodeName === "svg"`).
    const tag = this.tag ?? "";
    return this.svg || SVG_TAGS.has(tag) ? tag : tag.toUpperCase();
  },
  get nodeName() {
    return this.tagName;
  },
  get parentElement() {
    return this.parent;
  },
  // A checkbox's or radio's state: what a click set (see `toggle`), else what React rendered.
  get checked() {
    return this._checked ?? on(this.props.checked ?? this.props.defaultChecked);
  },
  set checked(v: boolean) {
    this._checked = Boolean(v);
    this.dom.touch(this);
  },
  // IDL-only on inputs, as in a browser: even `indeterminate="false"` does not reflect here.
  get indeterminate() {
    return this.tag === "input" && Boolean(this._indeterminate);
  },
  set indeterminate(v: boolean) {
    if (this.tag !== "input") return;
    this._indeterminate = Boolean(v);
    this.dom.touch(this);
  },
  matchesIndeterminate() {
    if (this.tag === "progress") return this.getAttribute("value") === null;
    if (this.tag !== "input") return false;
    const type = inputTypeOf(this);
    if (type === "checkbox") return Boolean(this._indeterminate);
    if (type === "radio") return radioGroupUnchecked(this);
    return false;
  },
  // An input's text. A script writing it (flatpickr shows the picked dates) shows it in the host.
  get value() {
    const field = this.tag === "input" || this.tag === "textarea" || this.tag === "select";
    if (this.tag === "progress") {
      const maxRaw = Number(this.getAttribute("max") ?? 1);
      const max = Number.isFinite(maxRaw) && maxRaw > 0 ? maxRaw : 1;
      const raw = this.getAttribute("value");
      const num = Number(raw);
      return raw === null || !Number.isFinite(num) ? 0 : Math.min(Math.max(num, 0), max);
    }
    if (this.tag === "option") {
      return this.getAttribute("value") ?? (this.textContent ?? "").trim().replace(/[\t\n\f\r ]+/g, " ");
    }
    if (this.tag === "select") {
      // Options can nest in <optgroup>; the effective value is always one of them.
      const options: HostElement[] = [];
      const walk = (n: HostElement): void => {
        for (const k of n.kids ?? []) (k.tag === "option" ? options.push(k) : walk(k));
      };
      walk(this);
      // An unset select starts at the first option that can be chosen.
      const value = this._value ?? this.props.value ?? this.props.defaultValue;
      if (value == null) return String(options.find((option) => !optionDisabled(option))?.value ?? "");
      // A value no option has is no selection: the control shows its blank placeholder.
      const current = String(value);
      return options.some((o) => o.value === current) ? current : "";
    }
    // A file input's value is only the fake path of its first chosen file.
    if (isFileInput(this)) {
      const file = this._files?.[0];
      return file ? `C:\\fakepath\\${file.name}` : "";
    }
    if (isColorInput(this)) {
      return sanitizeColorValue(this._value ?? this.props?.value ?? this.props?.defaultValue ?? "#000000");
    }
    if (isDateInput(this)) {
      return sanitizeDateValue(this._value ?? this.props?.value ?? this.props?.defaultValue ?? "");
    }
    const temporal = temporalTypeOf(this);
    if (temporal) {
      return sanitizeTemporalValue(temporal, this._value ?? this.props?.value ?? this.props?.defaultValue ?? "");
    }
    // A range's value is always sanitized (clamped, snapped, the midpoint when unset), as in
    // a browser: `el.value` never reads back what was set out of range.
    if (isRangeInput(this)) return sanitizeRange(this, this._value ?? this.props?.value ?? this.props?.defaultValue);
    // A number preserves valid spelling but reads invalid input as empty; typed trailing
    // decimal points read as the integer before them (`1.` reads `1`).
    if (this.tag === "input" && inputTypeOf(this) === "number") {
      if (this._value != null) return numberValueForReading(this._value);
      const configuredNumber = this.props.value ?? this.props.defaultValue;
      if (configuredNumber != null) return sanitizeNumberValue(configuredNumber);
    }
    const configured = this.props.value ?? this.props.defaultValue;
    if (this._value != null || configured != null) return String(this._value ?? configured);
    if (this.tag === "textarea") return this.textContent;
    if (checkable(this)) return "on";
    return field || this.tag === "button" ? "" : undefined;
  },
  set value(v: unknown) {
    if (this.tag === "progress") {
      const num = Number(v);
      if (!Number.isFinite(num)) throw new TypeError("Failed to set the 'value' property on 'HTMLProgressElement': The provided double value is non-finite.");
      this.setAttribute("value", String(Math.max(0, num)));
      return;
    }
    if (this.tag === "option") {
      this.setAttribute("value", v);
      return;
    }
    if (isFileInput(this)) {
      if (String(v) !== "") {
        throw selectionError("Failed to set the 'value' property on 'HTMLInputElement': This input element accepts a filename, which may only be programmatically set to the empty string.");
      }
      this._files = fileList();
      this._value = "";
      this.written = "";
      this.dom.touch(this);
      return;
    }
    this._value = this.written = controlWriteValue(this, v);
    this.dom.touch(this);
  },
  get files() {
    if (!isFileInput(this)) return null;
    return (this._files ??= fileList());
  },
  set files(v: unknown) {
    if (!isFileInput(this)) return;
    const List = (globalThis.FileList ?? GPUiJSFileList) as unknown as typeof Object;
    if (v !== null && !(v instanceof List)) {
      throw new TypeError("Failed to set the 'files' property on 'HTMLInputElement': Failed to convert value to 'FileList'.");
    }
    this._files = v == null ? fileList() : fileList(Array.from(v as ArrayLike<File>));
    this._value = this.value;
    this.written = fileLabel(this._files);
    this.dom.touch(this);
  },
  /** Chosen native paths, reported by the host file chooser. Reads stay lazy through the same
   * File wrapper an OS drop uses. */
  _setFilePaths(paths: readonly string[]) {
    if (!isFileInput(this)) return;
    this._files = fileList(paths.map((path) => osFileFromPath(path)));
    this._value = this.value;
    this.written = fileLabel(this._files);
    this.dom.touch(this);
  },
  showPicker() {
    if (isFileInput(this)) {
      this.click();
      return;
    }
    const type = inputTypeOf(this);
    if (!["color", "date", "time", "datetime-local"].includes(type)) {
      throw selectionError("Failed to execute 'showPicker' on 'HTMLInputElement': This input element does not support the picker.");
    }
    // The popup is host chrome and stays open while the control is focused.
    this.focus();
    this.dom.openPicker?.(this);
  },
  // The native selection: reads are what the host last reported (typed, clicked or set here),
  // writes drive the host's caret at once. Types with no selection (range, number, …) read
  // null and throw on write, as in a browser.
  get selectionStart() {
    if (this.tag !== "input" && this.tag !== "textarea") return undefined;
    if (!selectionSupported(this)) return null;
    return Math.min(this._selectionStart ?? 0, String(this.value ?? "").length);
  },
  set selectionStart(v: number | null | undefined) {
    if (this.tag !== "input" && this.tag !== "textarea") return;
    if (!selectionSupported(this)) throw selectionError("Failed to set the 'selectionStart' property on 'HTMLInputElement': This input element does not support selection.");
    const len = String(this.value ?? "").length;
    const s = clampSelectionIndex(v, len);
    let e = clampSelectionIndex(this._selectionEnd ?? s, len);
    if (s > e) e = s;
    this._selectionStart = s;
    this._selectionEnd = e;
    if (s === e) this._selectionDirection = "none";
    this.dom?.setSelection?.(this, s, e, this._selectionDirection === "backward");
  },
  get selectionEnd() {
    if (this.tag !== "input" && this.tag !== "textarea") return undefined;
    if (!selectionSupported(this)) return null;
    return Math.min(this._selectionEnd ?? 0, String(this.value ?? "").length);
  },
  set selectionEnd(v: number | null | undefined) {
    if (this.tag !== "input" && this.tag !== "textarea") return;
    if (!selectionSupported(this)) throw selectionError("Failed to set the 'selectionEnd' property on 'HTMLInputElement': This input element does not support selection.");
    const len = String(this.value ?? "").length;
    const e = clampSelectionIndex(v, len);
    let s = clampSelectionIndex(this._selectionStart ?? e, len);
    if (e < s) s = e;
    this._selectionStart = s;
    this._selectionEnd = e;
    if (s === e) this._selectionDirection = "none";
    this.dom?.setSelection?.(this, s, e, this._selectionDirection === "backward");
  },
  get selectionDirection() {
    if (this.tag !== "input" && this.tag !== "textarea") return undefined;
    if (!selectionSupported(this)) return null;
    return this.selectionStart === this.selectionEnd ? "none" : this._selectionDirection === "backward" ? "backward" : "forward";
  },
  setSelectionRange(start: number, end: number, direction?: SelectionDirection) {
    if (this.tag !== "input" && this.tag !== "textarea") return;
    if (!selectionSupported(this)) throw selectionError("Failed to execute 'setSelectionRange' on 'HTMLInputElement': This input element does not support selection.");
    if (direction !== undefined && !["forward", "backward", "none"].includes(direction)) throw selectionError(`Failed to execute 'setSelectionRange' on 'HTMLInputElement': The direction '${direction}' is not one of 'forward', 'backward' or 'none'.`, "SyntaxError");
    const len = String(this.value ?? "").length;
    const s = clampSelectionIndex(start, len);
    const e = Math.max(s, clampSelectionIndex(end, len));
    this._selectionStart = s;
    this._selectionEnd = e;
    this._selectionDirection = s === e ? "none" : direction === "backward" ? "backward" : "forward";
    this.dom?.setSelection?.(this, s, e, direction === "backward" && s !== e);
  },
  setRangeText(replacement: string, start?: number, end?: number, selectMode?: SelectionMode) {
    if (this.tag !== "input" && this.tag !== "textarea") return;
    if (!selectionSupported(this)) throw selectionError("Failed to execute 'setRangeText' on 'HTMLInputElement': This input element does not support selection.");
    if (on(this.props?.disabled) || this.hasAttribute?.("disabled")) throw selectionError("Failed to execute 'setRangeText' on 'HTMLInputElement': This input element is disabled.");
    const ro = this.props?.readOnly ?? this.props?.readonly ?? this.getAttribute?.("readonly");
    if (ro != null && ro !== false && String(ro).toLowerCase() !== "false") throw selectionError("Failed to execute 'setRangeText' on 'HTMLInputElement': This input element is readonly.");
    const mode = selectMode ?? "preserve";
    if (!["preserve", "select", "start", "end"].includes(mode)) throw selectionError(`Failed to execute 'setRangeText' on 'HTMLInputElement': The selectMode '${mode}' is not one of 'preserve', 'select', 'start' or 'end'.`, "SyntaxError");
    const value = String(this.value ?? "");
    const len = value.length;
    const s = start === undefined ? (this.selectionStart ?? 0) : clampSelectionIndex(start, len);
    const e = end === undefined ? (start === undefined ? (this.selectionEnd ?? s) : s) : clampSelectionIndex(end, len);
    if (e < s) throw selectionError("Failed to execute 'setRangeText' on 'HTMLInputElement': The end index is before the start index.", "IndexSizeError");
    let text = String(replacement ?? "");
    // A single-line field's value cannot hold newlines (the host shows them as spaces when
    // typed; a script-written value strips them, as a browser's does).
    if (this.tag === "input") text = text.replace(/[\r\n]/g, "");
    const mlRaw = this.props?.maxLength ?? this.getAttribute?.("maxlength");
    const ml = Number(mlRaw);
    if (mlRaw != null && Number.isFinite(ml) && ml >= 0) text = text.slice(0, Math.max(0, ml - (len - (e - s))));
    const newValue = value.slice(0, s) + text + value.slice(e);
    let ns: number, ne: number, direction: SelectionDirection;
    if (mode === "select") {
      ns = s;
      ne = s + text.length;
      direction = ne > ns ? "forward" : "none";
    } else if (mode === "start") {
      ns = ne = s;
      direction = "none";
    } else if (mode === "end") {
      ns = ne = s + text.length;
      direction = "none";
    } else {
      // "preserve": offsets before the replaced range stay, after it shift by the length
      // change, and one inside it lands after the inserted text.
      const adj = (o: number) => (o <= s ? o : o >= e ? o + (text.length - (e - s)) : s + text.length);
      ns = Math.min(adj(this.selectionStart ?? 0), newValue.length);
      ne = Math.min(adj(this.selectionEnd ?? 0), newValue.length);
      if (ne < ns) ne = ns;
      direction = ns === ne ? "none" : this._selectionDirection === "backward" ? "backward" : "forward";
    }
    this.value = newValue;
    this._selectionStart = ns;
    this._selectionEnd = ne;
    this._selectionDirection = direction;
    this.dom?.setSelection?.(this, ns, ne, direction === "backward");
  },
  get valueAsNumber() {
    if (this.tag !== "input") return undefined;
    if (isDateInput(this)) return parseDateValue(this.value) ?? NaN;
    const temporal = temporalTypeOf(this);
    if (temporal) return parseTemporalValue(temporal, this.value) ?? NaN;
    if (["number", "range"].includes(inputTypeOf(this))) {
      const text = String(this.value ?? "");
      return text === "" ? NaN : Number(text);
    }
    return NaN;
  },
  set valueAsNumber(v: unknown) {
    if (this.tag !== "input") return;
    const num = Number(v);
    if (isDateInput(this)) {
      this.value = Number.isFinite(num) ? formatDateValue(num) : "";
      return;
    }
    const temporal = temporalTypeOf(this);
    if (temporal) {
      this.value = Number.isFinite(num) ? formatTemporalValue(temporal, num) : "";
      return;
    }
    if (["number", "range"].includes(inputTypeOf(this))) this.value = Number.isFinite(num) ? String(num) : "";
  },
  get valueAsDate() {
    if (isDateInput(this)) {
      const ms = parseDateValue(this.value);
      return ms == null ? null : new Date(ms);
    }
    const temporal = temporalTypeOf(this);
    if (!temporal) return null;
    const value = parseTemporalValue(temporal, this.value);
    const ms = value == null ? null : temporalValueAsDateMs(temporal, value);
    return ms == null ? null : new Date(ms);
  },
  set valueAsDate(v: unknown) {
    const time = v instanceof Date ? v.getTime() : NaN;
    if (isDateInput(this)) {
      this.value = Number.isFinite(time) ? formatDateValue(time) : "";
      return;
    }
    const temporal = temporalTypeOf(this);
    if (!temporal || temporal === "datetime-local") return;
    if (!Number.isFinite(time)) {
      this.value = "";
      return;
    }
    if (temporal === "month") {
      const date = new Date(time);
      this.value = formatTemporalValue("month", (date.getUTCFullYear() - 1970) * 12 + date.getUTCMonth());
    } else {
      this.value = formatTemporalValue(temporal, time);
    }
  },
  stepUp(count = 1) {
    if (this.tag !== "input" || !["number", "range", "date", "month", "week", "time", "datetime-local"].includes(inputTypeOf(this))) {
      throw selectionError("Failed to execute 'stepUp' on 'HTMLInputElement': This input element does not support stepping.");
    }
    if (isDateInput(this)) {
      if (dateStepIsAny(this)) throw selectionError("Failed to execute 'stepUp' on 'HTMLInputElement': This form element does not have an allowed value step.");
      this.value = steppedDateValue(this, this.value, Math.trunc(Number(count) || 0));
      return;
    }
    const temporal = temporalTypeOf(this);
    if (temporal) {
      if (temporalStepIsAny(this, temporal)) throw selectionError("Failed to execute 'stepUp' on 'HTMLInputElement': This form element does not have an allowed value step.");
      this.value = steppedTemporalValue(this, temporal, this.value, Math.trunc(Number(count) || 0));
      return;
    }
    this.value = steppedInputValue(this, this.value, Math.trunc(Number(count) || 0));
  },
  stepDown(count = 1) {
    if (this.tag !== "input" || !["number", "range", "date", "month", "week", "time", "datetime-local"].includes(inputTypeOf(this))) {
      throw selectionError("Failed to execute 'stepDown' on 'HTMLInputElement': This input element does not support stepping.");
    }
    if (isDateInput(this)) {
      if (dateStepIsAny(this)) throw selectionError("Failed to execute 'stepDown' on 'HTMLInputElement': This form element does not have an allowed value step.");
      this.value = steppedDateValue(this, this.value, -Math.trunc(Number(count) || 0));
      return;
    }
    const temporal = temporalTypeOf(this);
    if (temporal) {
      if (temporalStepIsAny(this, temporal)) throw selectionError("Failed to execute 'stepDown' on 'HTMLInputElement': This form element does not have an allowed value step.");
      this.value = steppedTemporalValue(this, temporal, this.value, -Math.trunc(Number(count) || 0));
      return;
    }
    this.value = steppedInputValue(this, this.value, -Math.trunc(Number(count) || 0));
  },
  select() {
    if (!selectionSupported(this)) return;
    const len = String(this.value ?? "").length;
    this._selectionStart = 0;
    this._selectionEnd = len;
    this._selectionDirection = len ? "forward" : "none";
    this.dom?.setSelection?.(this, 0, len, false);
  },
  get multiple() {
    return this.tag === "select" ? this.hasAttribute("multiple") : undefined;
  },
  get options() {
    return this.tag === "select" ? selectOptions(this) : undefined;
  },
  get selectedOptions() {
    return this.tag === "select" ? selectOptions(this).filter((option) => option.selected) : undefined;
  },
  get selectedIndex() {
    if (this.tag !== "select") return undefined;
    return selectOptions(this).findIndex((option) => option.selected);
  },
  set selectedIndex(index: number | undefined) {
    if (this.tag !== "select" || index === undefined) return;
    const option = selectOptions(this)[index];
    if (option) this.value = option.value;
  },
  get selected() {
    if (this.tag !== "option") return undefined;
    const select = ownerSelect(this);
    if (!select || select.multiple) {
      if (this._selected != null) return this._selected;
      if (this.props?.selected != null) return this.props.selected !== false;
      if (this.props?.defaultSelected != null) return this.props.defaultSelected !== false;
      return this.hasAttribute("selected");
    }
    return select.value === this.value;
  },
  set selected(value: boolean | undefined) {
    if (this.tag !== "option") return;
    const selected = Boolean(value);
    this._selected = selected;
    const select = ownerSelect(this);
    if (!select || select.multiple) {
      this.dom.touch(this);
      return;
    }
    if (selected) select.value = this.value;
    else if (select.value === this.value) select.value = "";
  },
  get parentNode() {
    return this.parent;
  },
  get ownerDocument() {
    return detachedDocumentFor(this.dom) ?? globalThis.document;
  },
  get isConnected() {
    let n: HostElement = this;
    while (n.parent) n = n.parent;
    return Boolean(documentRootFor(n)) || isWindowRoot(n);
  },
  getRootNode(): Document | HostElement {
    let n: HostElement = this;
    while (n.parent) n = n.parent;
    return documentRootFor(n) ?? n;
  },
  // Real listeners: libraries dispatch their own events on nodes (Radix "pointer down outside").
  addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions) {
    const signal = typeof options === "object" ? options?.signal : undefined;
    if (signal?.aborted) return;
    const capture = isCapture(options);
    const list = ((this.listeners ??= {})[type] ??= []);
    if (listener && !list.some((l) => l.listener === listener && l.capture === capture)) {
      list.push({ listener, capture, once: typeof options === "object" ? options?.once : undefined });
      signal?.addEventListener("abort", () => this.removeEventListener(type, listener, options), { once: true });
    }
    // The host only reports events something listens for.
    if (WIRE_FOR_DOM[type]) this.relisten?.();
  },
  removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions) {
    const list = this.listeners?.[type];
    const capture = isCapture(options);
    if (list && this.listeners) this.listeners[type] = list.filter((l) => l.listener !== listener || l.capture !== capture);
  },
  dispatchEvent(event: Event) {
    // react-dom libraries sometimes synthesize a form submit directly as a
    // non-bubbling compatibility event. Browser delegation still reaches the
    // form's React submit handler for that pattern, so mirror it before the
    // DOM propagation shortcut below.
    if (event?.type === "submit" && this.tag === "form") {
      this.fireSubmit?.(event.defaultPrevented);
      propagate(event, this);
      this.fireDelegatedSubmit?.(event);
      return !event.defaultPrevented;
    }
    propagate(event, this);
    return !event.defaultPrevented;
  },
  focus(options?: FocusOptions) {
    this.setFocus(this);
    // Browsers scroll a focused element into view; `focus({ preventScroll: true })` opts out.
    if (!options?.preventScroll) this.scrollIntoView({ block: "nearest" });
  },
  blur() {
    if (this.isFocused()) this.setFocus(null);
  },
  click() {
    this.dispatchHost?.({ id: this.hid, type: "click" });
  },
  // Web Animations: the host runs CSS animations itself, so none are scriptable here; Base UI then
  // treats a popup's exit animation as finished and unmounts it at once.
  // shortcut: no exit animation for libraries that wait on `animation.finished`; report the host's when one needs it.
  getAnimations: () => [],
  // `el.animate()` (kbar's palette) finishes at once: with `fill: forwards` its end state stays on
  // the element, as when a browser's animation has run.
  // shortcut: no tweening; run keyframes in the host when a library's motion matters.
  animate(keyframes: Keyframe[] | PropertyIndexedKeyframes | null, options?: KeyframeAnimationOptions) {
    const frames = Array.isArray(keyframes) ? keyframes : [];
    const end = options?.direction === "reverse" ? frames[0] : frames.at(-1);
    if (end && (options?.fill === "forwards" || options?.fill === "both")) {
      for (const [k, v] of Object.entries(end)) if (!["offset", "easing", "composite"].includes(k)) this.style[k] = v;
    }
    const animation = {
      finished: Promise.resolve() as Promise<void | HostAnimation>,
      playState: "finished",
      effect: { getTiming: () => ({ duration: 0, iterations: 1 }) },
      cancel: noop,
      finish: noop,
      play: noop,
      pause: noop,
      reverse: noop,
      addEventListener: (type: string, f: (event: { type: string }) => void) => type === "finish" && queueMicrotask(() => f({ type })),
      removeEventListener: noop,
      onfinish: null as ((event: { type: string }) => void) | null,
    };
    queueMicrotask(() => animation.onfinish?.({ type: "finish" }));
    animation.finished = animation.finished.then(() => animation);
    return animation;
  },
  contains(other: HostElement | null) {
    for (let n = other; n; n = n.parent) if (n === this) return true;
    return false;
  },
  // `Node.DOCUMENT_POSITION_*` flags for where `other` is (MUI orders a menu's items by it).
  compareDocumentPosition(other: HostElement) {
    if (other === this) return 0;
    const chain = (n: HostElement | null) => {
      const out: HostElement[] = [];
      for (; n; n = n.parent) out.unshift(n);
      return out;
    };
    const [a, b] = [chain(this), chain(other)];
    if (a[0] !== b[0]) return 1 | 32; // disconnected, implementation-specific
    let i = 0;
    while (a[i] === b[i]) i++;
    if (i === a.length) return 16 | 4; // inside this
    if (i === b.length) return 8 | 2; // contains this
    const kids = a[i - 1].kids ?? [];
    return kids.indexOf(b[i]) < kids.indexOf(a[i]) ? 2 : 4;
  },
  // Children, with the edits since the last read applied (see `settleKids`).
  get kids() {
    if (this.edits) settleKids(this);
    return this._kids;
  },
  set kids(v: HostElement[] | undefined) {
    this._kids = v;
    this.edits = null;
  },
  get childNodes() {
    return this.kids ?? [];
  },
  hasChildNodes() {
    return this.childNodes.length > 0;
  },
  get childElementCount() {
    return this.children.length;
  },
  get firstElementChild() {
    return this.children[0] ?? null;
  },
  get lastElementChild() {
    return this.children.at(-1) ?? null;
  },
  get localName() {
    return this.tag;
  },
  // Reflected attributes, as the DOM's IDL properties are.
  get id() {
    return this.getAttribute("id") ?? "";
  },
  set id(v: string) {
    this.setAttribute("id", v);
  },
  get htmlFor() {
    return this.getAttribute("for") ?? "";
  },
  set htmlFor(v: string) {
    this.setAttribute("for", v);
  },
  get control() {
    if (this.tag !== "label") return null;
    const id = this.getAttribute("for");
    if (id == null) return findElement(this, labelable);
    if (!id) return null;
    let root: HostElement = this;
    while (root.parent) root = root.parent;
    const control = findElement(root, element => element.id === id);
    return control && labelable(control) ? control : null;
  },
  get hidden() {
    return this.hasAttribute("hidden");
  },
  set hidden(v: boolean) {
    this.toggleAttribute("hidden", Boolean(v));
  },
  // The drag source flag for HTML5 drag and drop (dnd.ts), reflected as in the DOM:
  // `draggable="true"`/`""` reads true, absent or `"false"` reads false.
  get draggable() {
    return isDraggableNode(this);
  },
  set draggable(v: boolean) {
    this.setAttribute("draggable", v ? "true" : "false");
  },
  // No shadow DOM here; Lexical walks `activeElement.shadowRoot` until it's null.
  shadowRoot: null,
  get isContentEditable() {
    return isContentEditable(this as unknown as EditingNode);
  },
  get contentEditable() {
    const v = this.props.contentEditable ?? this.props.contenteditable;
    return v == null ? "inherit" : String(v);
  },
  set contentEditable(v: string) {
    this.setAttribute("contenteditable", String(v));
  },
  get tabIndex() {
    const v = parseInt(this.getAttribute("tabindex") ?? "");
    if (!Number.isNaN(v)) return v;
    // Editing hosts and a disclosure's first summary are keyboard-focusable in a browser.
    // The host only: editability inherits to descendants, but they are not tab stops.
    if (INTERACTIVE.has(this.tag ?? "")) return 0;
    const editable = this.props.contentEditable ?? this.props.contenteditable ?? this.getAttribute?.("contenteditable");
    if (editable != null && editable !== false && String(editable) !== "false") return 0;
    if (this.tag === "summary" && this.parent?.tag === "details") {
      const first = (this.parent.kids ?? []).find((k) => k.tag === "summary");
      if (first === this) return 0;
    }
    return -1;
  },
  set tabIndex(v: number) {
    this.setAttribute("tabindex", v);
  },
  get innerText() {
    return this.textContent;
  },
  set innerText(text: string | null) {
    this.textContent = text;
  },
  get children() {
    return (this.kids ?? []).filter((k) => k.tag);
  },
  get firstChild() {
    return this.kids?.[0] ?? null;
  },
  get lastChild() {
    return this.kids?.at(-1) ?? null;
  },
  get nextSibling() {
    const kin = this.parent?.kids ?? [];
    return kin[kin.indexOf(this) + 1] ?? null;
  },
  get previousSibling() {
    const kin = this.parent?.kids ?? [];
    return kin[kin.indexOf(this) - 1] ?? null;
  },
  normalize() {
    normalizeText(this);
  },
  get textContent() {
    return (this.kids ?? []).map((k) => k.text ?? k.textContent).join("");
  },
  set textContent(text: string | null) {
    if (!this.imperative) return;
    for (const k of [...(this.kids ?? [])]) this.removeChild(k);
    if (text != null && text !== "") this.appendChild(this.dom.createText(String(text)));
  },
  get innerHTML() {
    return (this.tag === "template" ? this.content?.childNodes ?? [] : this.childNodes).map(serialize).join("");
  },
  get outerHTML() {
    return serialize(this);
  },
  set outerHTML(markup: string) {
    const t = this.dom.createElement("template");
    t.innerHTML = markup;
    this.replaceWith(...(t.content?.childNodes ?? []));
  },
  insertAdjacentHTML(where: InsertPosition, markup: string) {
    const t = this.dom.createElement(this.svg ? "g" : "template", this.svg);
    t.innerHTML = markup;
    const frag = this.dom.createFragment();
    frag.append(...(t.tag === "template" ? t.content?.childNodes ?? [] : t.childNodes));
    this.insertAdjacentElement(where, frag);
  },
  insertAdjacentText(where: InsertPosition, text: string) {
    this.insertAdjacentElement(where, this.dom.createText(text));
  },
  set innerHTML(markup: string) {
    // A <template>'s markup goes to its `content`, exactly: Solid and Vue clone from it and walk it.
    const template = this.tag === "template";
    const into = template ? this.content ?? this : this;
    // On a React node this only clears what libraries added (jsVectorMap empties its container
    // before drawing again); React's own children stay.
    for (const k of [...(into.kids ?? [])]) into.removeChild(k);
    if (!this.imperative) return;
    const build = (n: MarkupNode, svg?: boolean): HostElement => {
      if (typeof n === "string") return this.dom.createText(n);
      const [tag, attrs, kids] = n;
      if (tag === "#comment") return this.dom.createComment(kids[0]);
      const el = this.dom.createElement(tag, svg || tag.toLowerCase() === "svg");
      for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
      for (const k of kids) el.appendChild(build(k, el.svg));
      return el;
    };
    for (const n of parseMarkup(String(markup ?? ""), template, this.svg ? undefined : this.tag)) {
      into.appendChild(build(n, this.svg));
    }
  },
  get content() {
    return this.tag === "template" ? (this._content ??= this.dom.createFragment()) : undefined;
  },
  get className() {
    return this.getAttribute("class") ?? "";
  },
  set className(value: string) {
    this.setAttribute("class", value);
  },
  getElementsByTagName(tag: string) {
    return this.querySelectorAll(tag);
  },
  getElementsByClassName(name: string) {
    const out: HostElement[] = [];
    const walk = (n: HostElement): void => {
      for (const k of n.children) {
        if (String(k.props.className ?? "").split(/\s+/).includes(name)) out.push(k);
        walk(k);
      }
    };
    walk(this);
    return out;
  },
  // Imperative DOM edits move nodes libraries built themselves (`document.createElement*`:
  // ApexCharts' SVG, flatpickr's calendar). React's own nodes stay where React puts them, except
  // into or out of such DOM (flatpickr wraps its <input>), and helper objects that aren't host nodes (Radix focus guards) are accepted and ignored.
  insertAdjacentElement(where: InsertPosition, el: HostElement) {
    if (where === "afterbegin") return this.insertBefore(el, this.firstChild);
    if (where === "beforebegin") return this.parent?.insertBefore(el, this);
    if (where === "afterend") return this.parent?.insertBefore(el, this.nextSibling);
    return this.appendChild(el);
  },
  appendChild<T extends Insertion>(el: T): T {
    return this.insertBefore(el, null);
  },
  insertBefore<T extends Insertion>(el: T, before: HostElement | null): T {
    // A runtime-injected <style> styles the whole document wherever it is inserted. gpuijs keeps
    // those sheets in document.head, even when a library (xterm) nests the element in its own DOM.
    if (isStyleElement(el)) globalThis.document?.head?.appendChild(el as unknown as HTMLStyleElement);
    else if (isHostElement(el) && el.nodeType === 11) for (const k of [...el.childNodes]) this.insertBefore(k, before);
    else if (isHostElement(el) && el !== before && (el.imperative || (el.fiber && (this.imperative || el.parent?.imperative)))) this.dom.insert(this, el, before);
    return el;
  },
  removeChild<T extends Insertion>(el: T): T {
    if (isStyleElement(el)) el.parentNode?.removeChild(el);
    else if (isHostElement(el) && el.imperative && el.parent === this) this.dom.remove(this, el);
    return el;
  },
  replaceChild<T extends Insertion>(next: Insertion, old: T): T {
    this.insertBefore(next, old as HostElement | null);
    this.removeChild(old);
    return old;
  },
  // MUI X charts measures axis labels by swapping <text>s into a hidden <svg>.
  replaceChildren(...nodes: Insertion[]) {
    for (const k of [...(this.kids ?? [])]) this.removeChild(k);
    for (const n of nodes) this.appendChild(n);
  },
  remove() {
    this.parent?.removeChild(this);
  },
  append(...nodes: (HostElement | string)[]) {
    for (const n of nodes) this.appendChild(asNode(this, n));
  },
  prepend(...nodes: (HostElement | string)[]) {
    const first = this.firstChild;
    for (const n of nodes) this.insertBefore(asNode(this, n), first);
  },
  ...CHILD_NODE,
  cloneNode(deep = false) {
    if (!this.imperative) return this;
    const copy = this.dom.createElement(this.tag ?? "", this.svg);
    for (const [k, v] of Object.entries(this.props)) if (typeof v === "string") copy.setAttribute(k === "className" ? "class" : k, v);
    copy.style.cssText = this.style.cssText;
    if (deep) for (const k of this.kids ?? []) copy.appendChild(k.cloneNode(true));
    return copy;
  },
  matches(selector: string) {
    return !!this.tag && parseSelector(selector).some((complex) => matchComplex(this, complex));
  },
  closest(selector: string) {
    const list = parseSelector(selector);
    for (let n: HostElement | null = this; n?.tag; n = n.parent) {
      const candidate = n;
      if (list.some((complex) => matchComplex(candidate, complex, this))) return candidate;
    }
    return null;
  },
  querySelector(selector: string) {
    return this.querySelectorAll(selector)[0] ?? null;
  },
  querySelectorAll(selector: string): HostElement[] {
    return querySelectorTree(this, selector);
  },
  getAttribute(name: string): string | null {
    if (name === "style") {
      if (!this.props.style && !this.styleWrites) return null;
      if (typeof this.props.style === "string") return this.props.style;
      return styleToCss({
        ...(this.props.style as StyleDecl | undefined),
        ...this.styleWrites,
      }) || null;
    }
    const prop = ATTR_PROPS[name] ?? name;
    let v = this.props?.[prop];
    if (v === undefined) for (const alias of PROP_SPELLINGS[prop] ?? []) if (this.props?.[alias] !== undefined) { v = this.props[alias]; break; }
    // react-dom drops `false` attributes, except data-*/aria-* which it writes as "false".
    const absent = v === false && !/^(data|aria)-/.test(prop);
    return v == null || absent || typeof v === "object" || typeof v === "function" ? null : String(v);
  },
  getAttributeNames() {
    const names = new Set<string>();
    for (const prop of Object.keys(this.props ?? {})) {
      if (prop === "children" || prop === "ref" || prop === "key" || prop === "dangerouslySetInnerHTML") continue;
      const name = prop === "className" ? "class" : ATTRS[prop] ?? prop;
      if (this.hasAttribute(name)) names.add(name);
    }
    if (this.styleWrites && this.hasAttribute("style")) names.add("style");
    return [...names];
  },
  hasAttributes() {
    return this.getAttributeNames().length > 0;
  },
  hasAttribute(name: string) {
    return this.getAttribute(name) != null;
  },
  toggleAttribute(name: string, force?: boolean) {
    const on = force ?? !this.hasAttribute(name);
    if (on !== this.hasAttribute(name)) on ? this.setAttribute(name, "") : this.removeAttribute(name);
    return on;
  },
  // Live, as in the DOM: `el.dataset.placement = "left"` sets `data-placement` (ApexCharts' tooltip
  // arrow is styled by it).
  get dataset() {
    const out: Record<string, string> = {};
    for (const [k, v] of Object.entries(this.props ?? {})) {
      if (k.startsWith("data-") && v != null) out[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = String(v);
    }
    const attr = (key: PropertyKey) => "data-" + String(key).replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
    return new Proxy(out, {
      set: (_, key, value) => (this.setAttribute(attr(key), value), true),
      deleteProperty: (_, key) => (this.removeAttribute(attr(key)), true),
    });
  },
  // Attributes become props (SVG ones verbatim). On a React node one stays until React renders a
  // new value for it, as in the DOM: MUI X Charts animates its bars by writing `height`.
  setAttribute(name: string, value: unknown) {
    if (name === "style") this.style.cssText = value;
    else {
      const prop = ATTR_PROPS[name] ?? name;
      let old = this.props?.[prop];
      if (old === undefined) for (const alias of PROP_SPELLINGS[prop] ?? []) if (this.props?.[alias] !== undefined) { old = this.props[alias]; break; }
      const props = { ...this.props, [prop]: String(value) };
      for (const alias of PROP_SPELLINGS[prop] ?? []) delete props[alias];
      this.props = props;
      this.dom.attributeChanged(this, name, old);
      if (!this.imperative) (this.attrWrites ??= new Set()).add(prop);
      this.dom.touch(this);
    }
  },
  setAttributeNS(_ns: string | null, name: string, value: unknown) {
    this.setAttribute(name, value);
  },
  removeAttribute(name: string) {
    if (name === "style") this.style.cssText = "";
    const prop = ATTR_PROPS[name] ?? name;
    const props = { ...this.props };
    let old = props[prop];
    delete props[prop];
    for (const alias of PROP_SPELLINGS[prop] ?? []) {
      if (old === undefined) old = props[alias];
      delete props[alias];
    }
    this.props = props;
    if (old !== undefined) this.dom.attributeChanged(this, name, old);
    this.dom.touch(this);
  },
  get namespaceURI() {
    return this.svg || SVG_TAGS.has(this.tag ?? "") ? "http://www.w3.org/2000/svg" : "http://www.w3.org/1999/xhtml";
  },
  // SVG geometry from attributes (ApexCharts sizes labels with a hidden <text>'s box).
  getBBox() {
    return domRect(bbox(this as unknown as SvgNode));
  },
  getComputedTextLength() {
    return bbox(this as unknown as SvgNode).width;
  },
  // Sizes are known for nodes a ResizeObserver watches or JS has measured before (the host reports
  // them as they change). The first read of any other node lays the window out on the spot, as a
  // browser does: Radix Select places its list from nodes it has just mounted.
  // Pending style writes are laid out first too, as a browser's forced reflow does: MUI's Collapse
  // sets a px height and reads a size before setting 0, which then transitions from the px.
  ensureLayout(children: readonly HostElement[] = []) {
    if (!this.rect || this.dom?.stylesPending() || this.dom?.treeLayoutPending?.() || children.some((child) => !child.rect)) {
      this.measureNow?.(children);
    }
  },
  laidOut(children?: readonly HostElement[]): Partial<LayoutRect> {
    if (!this.isConnected) return {};
    this.ensureLayout(children);
    return layoutRect(this) ?? {};
  },
  clientRect(visual = true, ancestors?: readonly HostElement[]) {
    // A detached node has no rendered box even if the host previously measured it.
    if (!this.isConnected) return undefined;
    // Inside an <svg> (drawn as one image) a box comes from its attributes, placed in the svg's.
    const svg = this.tag !== "svg" && this.closestSvg();
    if (svg) {
      svg.ensureLayout(ancestors);
      if (svg.rect?.hasBox === false) return undefined;
      const at = (visual ? svg.rect : layoutRect(svg)) ?? {};
      const [k, ox, oy] = viewBoxScale(svg, at);
      const b = rootBox(this as unknown as SvgNode) ?? { x: 0, y: 0, width: 0, height: 0 };
      const box = { x: (at.x ?? 0) + (b.x - ox) * k, y: (at.y ?? 0) + (b.y - oy) * k, width: b.width * k, height: b.height * k };
      return visual ? viewportRect(svg, box) : box;
    }
    this.ensureLayout(ancestors);
    return visual ? viewportRect(this) : layoutRect(this);
  },
  getBoundingClientRect(): DOMRect {
    return domRect(this.clientRect());
  },
  closestSvg() {
    for (let n = this.parent; n?.tag; n = n.parent) if (n.tag === "svg") return n;
    return null;
  },
  getClientRects() {
    // Tabbable/focus-trap probes treat zero client rects as hidden. Force the same synchronous
    // layout getBoundingClientRect uses before answering for a node that has just mounted.
    const rect = this.clientRect();
    return domRectList(rect ? [domRect(rect)] : []);
  },
  get offsetWidth() {
    return this.laidOut().width ?? 0;
  },
  get offsetHeight() {
    return this.laidOut().height ?? 0;
  },
  get offsetParent() {
    return offsetBox(this).parent;
  },
  // Its left and top border widths.
  get clientLeft() {
    const r = this.laidOut();
    return (r.layoutBorder ?? r.border)?.[3] ?? 0;
  },
  get clientTop() {
    const r = this.laidOut();
    return (r.layoutBorder ?? r.border)?.[0] ?? 0;
  },
  get offsetTop() {
    return offsetPosition(this, "y");
  },
  get offsetLeft() {
    return offsetPosition(this, "x");
  },
  // The padding box: the border box less its borders.
  get clientWidth() {
    const { width = 0, border, layoutBorder } = this.laidOut();
    const [, r = 0, , l = 0] = layoutBorder ?? border ?? [];
    return Math.max(0, width - l - r);
  },
  get clientHeight() {
    const { height = 0, border, layoutBorder } = this.laidOut();
    const [t = 0, , b = 0] = layoutBorder ?? border ?? [];
    return Math.max(0, height - t - b);
  },
  get scrollWidth() {
    const { width, max: [x] } = scrollGeometry(this);
    return Math.round(width + x);
  },
  // The content's extent, not the box's: a collapsed (height 0, overflow hidden) panel still reports what it holds.
  get scrollHeight() {
    const { height, max: [, y] } = scrollGeometry(this);
    return Math.round(height + y);
  },
  // Scroll offsets, as the host last reported them or JS set them (`scrolled`: [left, top]).
  get scrollTop() {
    return this.scrolled?.[1] || 0;
  },
  set scrollTop(top: number) {
    this.scrollTo(this.scrollLeft, top);
  },
  get scrollLeft() {
    return this.scrolled?.[0] || 0;
  },
  set scrollLeft(left: number) {
    this.scrollTo(left, this.scrollTop);
  },
  scrollTo(x?: number | ScrollToOptions | null, y?: number) {
    scrollNode(this, typeof x === "object" && x ? x : { left: x ?? undefined, top: y });
  },
  scroll(x?: number | ScrollToOptions | null, y?: number) {
    this.scrollTo(x, y);
  },
  scrollBy(x?: number | ScrollToOptions | null, y?: number) {
    const by = typeof x === "object" && x ? x : { left: x, top: y };
    scrollNode(this, {
      left: this.scrollLeft + (+(by.left as number) || 0),
      top: this.scrollTop + (+(by.top as number) || 0),
      behavior: "behavior" in by ? by.behavior : undefined,
    });
  },
  scrollIntoView(options: boolean | (ScrollIntoViewOptions & { container?: "all" | "nearest" }) = true) {
    reveal(this, options);
  },
} satisfies ThisType<HostElement>;

// `el.onclick = f`: one listener per type, replaced by the next assignment; `false` returned cancels.
for (const type of "click dblclick auxclick contextmenu mousedown mouseup mousemove mouseover mouseout mouseenter mouseleave pointerdown pointerup pointermove pointerover pointerout pointerenter pointerleave pointercancel dragstart drag dragend dragenter dragover dragleave drop keydown keyup keypress input change submit reset focus blur focusin focusout wheel scroll load error toggle durationchange loadedmetadata loadeddata canplay canplaythrough play playing pause timeupdate seeked ended volumechange ratechange".split(" ")) {
  Object.defineProperty(HostNode, "on" + type, {
    get(this: HostElement) {
      return this.handlers?.[type]?.f ?? null;
    },
    set: function (this: HostElement, f: unknown) {
      const handlers = (this.handlers ??= {});
      if (handlers[type]) this.removeEventListener(type, handlers[type].listener);
      handlers[type] = typeof f === "function" ? { f, listener: (e: Event) => f.call(this, e) === false && e.preventDefault() } : null;
      if (handlers[type]) this.addEventListener(type, handlers[type].listener);
    },
  });
}

// A text node a library made (`document.createTextNode`, `el.textContent = ...`).
export const TextNode = {
  nodeType: 3,
  nodeName: "#text",
  imperative: true,
  get data() {
    return this.text;
  },
  set data(text: string) {
    this.dom.setText(this, String(text));
  },
  substringData(offset: number, count: number) {
    return substringData(this.data, offset, count);
  },
  appendData(text: string) {
    replaceData(this, this.data.length, 0, String(text));
  },
  insertData(offset: number, text: string) {
    replaceData(this, offset, 0, String(text));
  },
  deleteData(offset: number, count: number) {
    replaceData(this, offset, count, "");
  },
  replaceData(offset: number, count: number, text: string) {
    replaceData(this, offset, count, String(text));
  },
  splitText(offset: number) {
    return splitText(this, offset);
  },
  normalize() {},
  get textContent() {
    return this.text;
  },
  set textContent(text: string) {
    this.data = text;
  },
  get nodeValue() {
    return this.text;
  },
  set nodeValue(text: string) {
    this.data = text;
  },
  get options() {
    return this.tag === "select" ? (this.kids ?? []).filter((k) => k.tag === "option") : undefined;
  },
  get parentNode() {
    return this.parent;
  },
  get nextSibling() {
    const kin = this.parent?.kids ?? [];
    return kin[kin.indexOf(this) + 1] ?? null;
  },
  get previousSibling() {
    const kin = this.parent?.kids ?? [];
    return kin[kin.indexOf(this) - 1] ?? null;
  },
  get parentElement() {
    return this.parent;
  },
  get ownerDocument() {
    return detachedDocumentFor(this.dom) ?? globalThis.document;
  },
  get length() {
    return this.data.length;
  },
  hasChildNodes: () => false,
  childNodes: [],
  remove() {
    this.parent?.removeChild(this);
  },
  get isConnected() {
    return this.parent?.isConnected ?? false;
  },
  getRootNode() {
    return this.parent?.getRootNode() ?? this;
  },
  ...CHILD_NODE,
  cloneNode() {
    return this.dom.createText(this.text);
  },
} satisfies ThisType<TextReceiver>;

// A comment (Vue's and Solid's anchors): kept among its parent's children in JS, never sent to the
// host, so an anchor can't become an empty box that a flex `gap` spaces.
export const CommentNode = Object.create(
  TextNode,
  Object.getOwnPropertyDescriptors({
    nodeType: 8,
    nodeName: "#comment",
    text: "",
    get data() {
      return this.comment;
    },
    set data(text: string) {
      this.dom.setText(this, String(text));
    },
    splitText: undefined,
    get textContent() {
      return this.comment;
    },
    set textContent(text: string) {
      this.data = text;
    },
    get nodeValue() {
      return this.comment;
    },
    set nodeValue(text: string) {
      this.data = text;
    },
    cloneNode() {
      return this.dom.createComment(this.comment);
    },
  } satisfies ThisType<TextReceiver>),
);

// CSS px per user unit of an <svg> drawn in `rect`, and its viewBox origin (none: 1, 0, 0).
// shortcut: uniform scale by width; preserveAspectRatio isn't applied.
export function viewBoxScale(svg: { props?: Props }, rect: { width?: number }): [number, number, number] {
  const v = String(svg.props?.viewBox ?? "").split(/[\s,]+/).map(Number);
  return v.length === 4 && v[2] > 0 && rect.width ? [rect.width / v[2], v[0], v[1]] : [1, 0, 0];
}
