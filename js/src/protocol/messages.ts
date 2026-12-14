// App-to-host payloads mirror src/protocol.rs and the native calls in src/native.rs.
export interface WireProps {
  class?: string;
  id?: string | null;
  style?: string | null;
  events?: readonly string[];
  attrs?: Readonly<Record<string, string>>;
  value?: string | null;
  placeholder?: string | null;
  disabled?: boolean;
  src?: string | null;
  seq?: number | null;
  measure?: boolean;
  modal?: boolean;
}

type NodeId = number;
type Edge = readonly [parent: NodeId, child: NodeId];

export type CommitOp =
  | { el: readonly [id: NodeId, tag: string, props: WireProps] }
  | { txt: readonly [id: NodeId, text: string] }
  | { set: readonly [id: NodeId, props: WireProps] }
  | { settext: readonly [id: NodeId, text: string] }
  | { append: Edge }
  | { insert: readonly [parent: NodeId, child: NodeId, before: NodeId] }
  | { remove: Edge }
  | { detach: Edge }
  | { focus: NodeId | null }
  | { hover: NodeId | null }
  | { scroll: readonly [id: NodeId, x: number, y: number] }
  | { smoothscroll: readonly [id: NodeId, x: number, y: number] }
  | { picker: NodeId };

export type JsonValue = null | boolean | number | string | readonly JsonValue[] | JsonObject;
export type JsonObject = { readonly [key: string]: JsonValue | undefined };

export type RangePart =
  | { kind: "element"; id: NodeId }
  | { kind: "text"; id: NodeId; start: number; end: number };
export type RangeRect = readonly [x: number, y: number, width: number, height: number];

export interface WindowOptions {
  width?: number | null;
  height?: number | null;
  minWidth?: number | null;
  minHeight?: number | null;
  title?: string | null;
  resizable?: boolean | null;
  minimizable?: boolean | null;
  titleBarStyle?: string | null;
  trafficLightPosition?: { x: number; y: number } | null;
}

export interface MenuItem {
  id: number;
  label: string;
  role?: string | null;
  type: string;
  accelerator?: string | null;
  checked: boolean;
  enabled: boolean;
  submenu?: readonly MenuItem[];
}

export type NativeCall =
  | { t: "menu" | "dockmenu"; items: readonly MenuItem[] }
  | { t: "tray"; tray: number; state: { icon: string; tooltip: string; items: readonly MenuItem[] } | null }
  | { t: "popup"; req: number; items: readonly MenuItem[]; x?: number | null; y?: number | null }
  | { t: "win" | "app"; op: string; arg?: JsonValue }
  | { t: "dialog"; req: number; kind: string; options?: JsonValue }
  | { t: "notification"; op: string; req?: number; nid?: number; title?: string; body?: string;
      icon?: string; tag?: string; silent?: boolean; appName?: string }
  | { t: "protocol"; op: string; req: number; scheme?: string; path?: string | null;
      args?: readonly string[]; appName?: string }
  | { t: "singleinstance"; req: number; key: string; args: readonly string[]; cwd: string }
  | { t: "clipboard"; op: string; req: number; text?: string | null; imageType?: string; image?: string };

export type AppFrame = { window?: number } & (
  | { t: "commit"; ops: readonly CommitOp[] }
  | { t: "pixels"; id: NodeId; width: number; height: number; data: Uint8Array | Uint8ClampedArray }
  | { t: "css"; text: string }
  | { t: "styles"; sheets: readonly string[] }
  | { t: "sync"; point?: readonly [number, number]; stack?: true }
  | { t: "inspect"; request: { kind: "style"; id: NodeId; custom?: string; offset?: true }
      | { kind: "media"; query: string } | { kind: "range"; parts: readonly RangePart[] }
      | { kind: "caret"; point: readonly [number, number] } | { kind: "caretrect"; id: NodeId; offset: number } }
  | { t: "supports"; query: string; value?: string }
  | { t: "settled" | "frame" | "layoutsettled" }
  | { t: "wheel"; seq: number; prevented?: boolean }
  | { t: "clipboard"; id: NodeId; seq: number; prevented?: boolean; text?: string | null }
  | { t: "bench"; req: number; rect?: JsonValue; viewport?: JsonValue; devicePixelRatio?: number }
  | { t: "window"; options?: WindowOptions }
  | { t: "media"; id: NodeId; op: "play" | "pause" | "seek" | "volume" | "rate"; value?: number }
  | { t: "selection"; host?: NodeId | null; caret?: readonly [node: NodeId, offset: number] | null;
      ranges?: readonly (readonly [node: NodeId, start: number, end: number])[] }
  | { t: "setselection"; id: NodeId; start: number; end: number; backward?: boolean }
  | NativeCall
);

// Input and layout are reported by the Rust renderer. Some reports carry only the
// envelope and a small subset of these fields, depending on the host event type.
type SelectionDirection = "none" | "forward" | "backward";
type BoxlessLayout = { hasBox: false; layoutFrame: number };
type LayoutBox = (Pick<LayoutRect, "x" | "y" | "width" | "height"> & Partial<LayoutRect>) | BoxlessLayout;

type MediaEventName = "loadedmetadata" | "play" | "pause" | "timeupdate" | "seeked"
  | "ended" | "error" | "volumechange" | "ratechange";

export interface MediaReport {
  event: MediaEventName;
  currentTime?: number;
  duration?: number;
  videoWidth?: number;
  videoHeight?: number;
}

export interface InputFields {
  key?: string;
  button?: number;
  buttons?: number;
  /** Pointer counterpart of a native mouse button transition, if there is one. */
  pointerEvent?: "pointerdown" | "pointermove" | "pointerup" | null;
  detail?: number;
  clientX?: number;
  clientY?: number;
  /** Earlier positions bundled into an incoming pointer move. */
  coalescedPositions?: readonly (readonly [number, number])[];
  deltaX?: number;
  deltaY?: number;
  deltaZ?: number;
  deltaMode?: number;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
  repeat?: boolean;
  animationName?: string;
  propertyName?: string;
  pseudoElement?: string;
  elapsedTime?: number;
}

export interface HostEventPayload extends InputFields {
  type: string;
  id?: number;
  hit?: number | null;
  target?: number | null;
  events?: readonly string[];
  req?: number;
  canceled?: boolean;
  error?: string;
  filePath?: string;
  filePaths?: string[];
  dx?: number;
  dy?: number;
  resizeX?: boolean;
  resizeY?: boolean;
  selector?: string;
  index?: number;
  phase?: "entered" | "pending" | "submit" | "exited";
  paths?: readonly string[];
  rect?: LayoutBox;
  sync?: boolean;
  init?: boolean;
  hidden?: boolean;
  dark?: boolean;
  pointerFocus?: boolean;
  scale?: number;
  scrollLeft?: number;
  scrollTop?: number;
  layoutFrame?: number;
  value?: string;
  text?: string | null;
  seq?: number;
  selStart?: number;
  selEnd?: number;
  selDirection?: SelectionDirection;
  caretTo?: readonly [id: number, offset: number];
  event?: MediaEventName;
  currentTime?: number;
  duration?: number;
  videoWidth?: number;
  videoHeight?: number;
  node?: number;
  offset?: number;
  detail?: number;
  extend?: boolean;
  drag?: boolean;
  replace?: readonly [number, number];
}

// Host events add a payload specific to `type` to the common event envelope.
export interface FontMetrics {
  regular: readonly number[];
  bold: readonly number[];
  cssInspection?: boolean;
}

export interface InspectedStyle {
  display: string;
  direction: string;
  position: string;
  overflowX: string;
  overflowY: string;
  scrollBehavior?: "auto" | "smooth";
}

export interface InspectedMedia {
  media: string;
  matches: boolean;
}

export type HostMessage =
  | (HostEventPayload & { t: "event"; id: NodeId; window?: number; [field: string]: unknown })
  | ({ t: "metrics" } & FontMetrics);

export interface LayoutAnswer {
  rects: Record<string, LayoutRect | BoxlessLayout>;
  hit?: NodeId | null;
  hits?: readonly NodeId[];
  deferredPresent?: true;
}

type Edges = readonly [top: number, right: number, bottom: number, left: number];
export type ViewportAxes = readonly [readonly [number, number], readonly [number, number]];

export interface LayoutRect {
  hasBox?: false;
  x: number;
  y: number;
  width: number;
  height: number;
  padding: Edges;
  border: Edges;
  layoutPadding: Edges;
  layoutBorder: Edges;
  scale: number;
  overflow: readonly [x: boolean, y: boolean];
  deviceContentWidth?: number;
  deviceContentHeight?: number;
  layoutFrame?: number;
  scrollMax?: readonly [x: number, y: number];
  scrollBehavior?: "auto" | "smooth";
  userScrollY?: boolean;
  viewportTransform?: readonly [a: number, b: number, c: number, d: number, tx: number, ty: number];
  scrollAncestors?: readonly (readonly [id: number, left: number, top: number, axes?: ViewportAxes])[];
}
