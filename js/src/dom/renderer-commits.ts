import type { AppFrame, CommitOp, LayoutAnswer, RangePart, RangeRect } from "../protocol/messages.ts";
import { sameWire } from "./props.ts";
import { waitForHost } from "../protocol/transport.ts";
import { type HostElement } from "./host-node.ts";
import type { wireProps } from "./wire-props.ts";
import type { RendererReport } from "./renderer-dom-events.ts";
import type { OffsetBox } from "./offsets.ts";

// One window's pending tree changes and synchronous layout reads.
type LiveNode = HostElement & { hid: number };

interface CommitOptions {
  offscreen?: boolean;
  send(frame: AppFrame): void;
  instances: ReadonlyMap<number | null | undefined, HostElement>;
  wire(node: HostElement): ReturnType<typeof wireProps>;
  syncEditing(): void;
  dispatch(report: RendererReport): void;
  flushSheets(): void;
  sheetsPending(): boolean;
}

export function createRendererCommits({ offscreen, send, instances, wire, syncEditing, dispatch, flushSheets, sheetsPending }: CommitOptions) {
  let ops: CommitOp[] = [];
  let treeLayoutPending = false;
  let hostClosed = Boolean(offscreen);
  // Nodes whose style changed outside a React commit, and canvases drawn in this task.
  const restyled = new Set<HostElement>();
  const painted = new Set<HostElement>();
  const clearPixel = new Uint8Array(4);
  let flushQueued = false;
  let layoutSettledQueued = false;
  const offsets = new Map<number, OffsetBox>();
  const ranges = new Map<string, readonly RangeRect[]>();

  // Library-built nodes are edited outside React commits. Send at the end of the task or
  // before a synchronous layout read.
  function later() {
    if (offscreen || flushQueued) return;
    flushQueued = true;
    queueMicrotask(() => {
      flushQueued = false;
      flushStyleWrites();
    });
  }

  // Known to the host: created and not freed (see `forget`).
  const live = (n: HostElement): n is LiveNode => n.hid != null && instances.has(n.hid);

  // A geometry read can need its ancestors' boxes too. Mark all requested
  // nodes before flushing so one layout can answer the whole read.
  function markMeasured(node: HostElement) {
    for (let n: HostElement | null = node; n && !n.rect && !n.measured; n = n.parent) {
      n.measured = true;
      if (instances.has(n.hid)) emitProps(n);
    }
  }

  function emitProps(inst: HostElement) {
    // Deleted by React and freed in the host: a library may still write to it (FullCalendar's
    // resize handling after the calendar unmounts).
    if (offscreen || !live(inst)) return;
    const next = wire(inst);
    if (!sameWire(next, inst.wired)) {
      inst.wired = next;
      ops.push({ set: [inst.hid, next] });
    }
  }

  function queueStyleWrite(node: HostElement) {
    if (offscreen) return;
    if (!restyled.size) queueMicrotask(flushStyleWrites);
    restyled.add(node);
  }

  function flushStyleWrites() {
    for (const n of restyled) if (instances.has(n.hid)) emitProps(n);
    restyled.clear();
    flush();
  }
  function flushForRead() {
    if (sheetsPending()) offsets.clear();
    flushSheets();
    flushStyleWrites();
  }
  const acceptRects = (entries: [string, LayoutAnswer["rects"][string]][]) => {
    for (const [id, rect] of entries) dispatch({ type: "resize", id: Number(id), rect, sync: true });
  };
  // Blocks until the host has laid out everything sent so far, then takes every measured rect: a
  // browser's forced layout. Outside the host (tests) there is nothing to wait for.
  function syncLayout(node: HostElement, point?: readonly [number, number], stack?: true) {
    if (hostClosed || !node.isConnected || !process.env.GPUIJS_SYNC) return;
    const started = process.env.GPUIJS_PROFILE === undefined ? undefined : performance.now();
    flushForRead();
    send({ t: "sync", point, stack });
    const answer = waitForHost();
    if (answer.deferredPresent && !layoutSettledQueued) {
      layoutSettledQueued = true;
      // Floating UI can continue through promise callbacks before writing its placement.
      setImmediate(() => {
        layoutSettledQueued = false;
        if (!hostClosed) send({ t: "layoutsettled" });
      });
    }
    const entries = Object.entries(answer.rects);
    if (started !== undefined) {
      const elapsed = performance.now() - started;
      if (elapsed > 1000 / 60) {
        console.error(`[gpuijs profile] sync layout ${elapsed.toFixed(2)} ms (${entries.length} rects)`);
        if (process.env.GPUIJS_PROFILE_LAYOUT_CALLERS === "1") {
          const stack = new Error().stack?.split("\n").slice(2, 9).join("\n") ?? "";
          console.error(`[gpuijs profile] layout caller for <${node.tag}>\n${stack}`);
        }
      }
    }
    acceptRects(entries);
    return answer;
  }
  function inspect<T>(request: Extract<AppFrame, { t: "inspect" }>["request"]): T | null {
    if (hostClosed || !process.env.GPUIJS_SYNC) return null;
    if (request.kind !== "media") flushForRead();
    send({ t: "inspect", request });
    const answer = waitForHost<{ value: T | null; rects?: LayoutAnswer["rects"] }>();
    if (answer.rects) acceptRects(Object.entries(answer.rects));
    return answer.value;
  }
  function inspectOffset(id: number): OffsetBox | undefined {
    if (ops.length || restyled.size || sheetsPending()) offsets.clear();
    const cached = offsets.get(id);
    if (cached) return cached;
    const hit = inspect<{ parent: number | null; hasBox: boolean; zoom: number }>({ kind: "style", id, offset: true });
    if (typeof hit?.hasBox !== "boolean") return;
    const box = { parent: instances.get(hit.parent) ?? null, hasBox: hit.hasBox, zoom: hit.zoom };
    // Positioning libraries commonly read offsetParent, offsetTop and offsetLeft together.
    if (!offsets.size) queueMicrotask(() => offsets.clear());
    offsets.set(id, box);
    return box;
  }
  function inspectRange(parts: readonly RangePart[]): readonly RangeRect[] | null {
    if (offscreen) return [];
    if (process.env.GPUIJS_RANGE_RECTS !== "1") return null;
    if (ops.length || restyled.size || sheetsPending()) ranges.clear();
    const key = JSON.stringify(parts);
    const previous = ranges.get(key);
    if (previous) return previous;
    const rects = inspect<readonly RangeRect[]>({ kind: "range", parts });
    if (rects) {
      if (!ranges.size) queueMicrotask(() => ranges.clear());
      ranges.set(key, rects);
    }
    return rects;
  }
  function sendPixels() {
    flushStyleWrites();
    for (const n of painted) {
      if (!live(n)) continue;
      const { width, height, data } = n.pixels?.() ?? {};
      if (width && height && data) send({ t: "pixels", id: n.hid, width, height, data });
      else if (n.tag === "canvas" && (!n.width || !n.height)) {
        // Replace the previously presented bitmap without passing a zero-sized image to GPUI.
        send({ t: "pixels", id: n.hid, width: 1, height: 1, data: clearPixel });
      }
    }
    painted.clear();
  }
  function flush() {
    if (ops.length) {
      offsets.clear();
      ranges.clear();
      send({ t: "commit", ops });
      ops = [];
      treeLayoutPending = false;
    }
    syncEditing();
  }

  return {
    queue(op: CommitOp) {
      if (offscreen) return;
      ops.push(op);
      treeLayoutPending ||= "append" in op || "insert" in op || "remove" in op || "detach" in op || "settext" in op;
    },
    flush,
    later,
    live,
    emitProps,
    markMeasured,
    syncLayout,
    inspect,
    inspectOffset,
    inspectRange,
    flushStyleWrites,
    queueStyleWrite,
    treeLayoutPending: () => treeLayoutPending,
    stylesPending: () => restyled.size > 0 || sheetsPending(),
    markStyle: (node: HostElement) => { if (!offscreen) restyled.add(node); },
    paint(node: HostElement) {
      if (!painted.size) queueMicrotask(sendPixels);
      painted.add(node);
    },
    close() {
      hostClosed = true;
    },
  };
}
