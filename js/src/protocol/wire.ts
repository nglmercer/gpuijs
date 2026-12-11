// Commits as bytes for the host (`decode_commit` in src/protocol.rs reads them): a 10k-row mount
// is megabytes of ops, which JSON took longer to write and parse than the host to apply.
//
// Little-endian. A commit is a u32 op count, then each op as a u8 code and its fields. Ids are
// u32; strings a u32 byte length and UTF-8. Props are a u16 mask of the fields present, then
// those fields in mask-bit order (`disabled`, `measure` and `modal` are bits only).

import type { CommitOp, WireProps } from "./messages.ts";

const OPS = { el: 1, txt: 2, set: 3, settext: 4, append: 5, insert: 6, remove: 7, detach: 8, focus: 9, hover: 10, scroll: 11, smoothscroll: 12, picker: 13 };
const CLASS = 1 << 0;
const ID = 1 << 1;
const STYLE = 1 << 2;
const EVENTS = 1 << 3;
const ATTRS = 1 << 4;
const VALUE = 1 << 5;
const PLACEHOLDER = 1 << 6;
const DISABLED = 1 << 7;
const SRC = 1 << 8;
const SEQ = 1 << 9;
const MEASURE = 1 << 10;
const MODAL = 1 << 11;

const text = new TextEncoder();
let buf = new Uint8Array(1 << 16);
let view = new DataView(buf.buffer);
let at = 0;

function room(n: number) {
  if (at + n <= buf.length) return;
  let size = buf.length * 2;
  while (size < at + n) size *= 2;
  const grown = new Uint8Array(size);
  grown.set(buf.subarray(0, at));
  buf = grown;
  view = new DataView(buf.buffer);
}
function u8(n: number) {
  room(1);
  buf[at++] = n;
}
function u16(n: number) {
  room(2);
  view.setUint16(at, n, true);
  at += 2;
}
function u32(n: number) {
  if (!(n >= 0 && n <= 0xffffffff)) throw new Error(`gpuijs: ${n} doesn't fit the wire's u32`);
  room(4);
  view.setUint32(at, n, true);
  at += 4;
}
function str(s: string) {
  // UTF-8 takes at most 3 bytes per UTF-16 unit.
  room(4 + s.length * 3);
  const start = at + 4;
  // ASCII is copied here: most strings are short class names and text, where calling out to the
  // encoder (and making a view for it) cost more than the copy.
  let i = 0;
  for (; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c > 0x7f) break;
    buf[start + i] = c;
  }
  const written = i < s.length ? i + text.encodeInto(s.slice(i), buf.subarray(start + i)).written : i;
  view.setUint32(at, written, true);
  at = start + written;
}
function props(p: WireProps) {
  let mask = 0;
  if (p.class) mask |= CLASS;
  if (p.id != null) mask |= ID;
  if (p.style != null) mask |= STYLE;
  if (p.events?.length) mask |= EVENTS;
  const attrs = p.attrs && Object.entries(p.attrs);
  if (attrs?.length) mask |= ATTRS;
  if (p.value != null) mask |= VALUE;
  if (p.placeholder != null) mask |= PLACEHOLDER;
  if (p.disabled) mask |= DISABLED;
  if (p.src != null) mask |= SRC;
  if (p.seq != null) mask |= SEQ;
  if (p.measure) mask |= MEASURE;
  if (p.modal) mask |= MODAL;
  u16(mask);
  if (p.class) str(p.class);
  if (p.id != null) str(p.id);
  if (p.style != null) str(p.style);
  if (p.events?.length) {
    u8(p.events.length);
    for (const e of p.events) str(e);
  }
  if (attrs?.length) {
    u16(attrs.length);
    for (const [k, v] of attrs) {
      str(k);
      str(v);
    }
  }
  if (p.value != null) str(p.value);
  if (p.placeholder != null) str(p.placeholder);
  if (p.src != null) str(p.src);
  if (p.seq != null) u32(p.seq);
}
function maybe(id: number | null) {
  u8(id == null ? 0 : 1);
  if (id != null) u32(id);
}

function edge(code: number, [parent, child]: readonly [number, number]) {
  u8(code);
  u32(parent);
  u32(child);
}

function triple(code: number, [first, second, third]: readonly [number, number, number]) {
  u8(code);
  u32(first);
  u32(second);
  u32(third);
}

/** The ops of a commit as bytes, after `head` bytes left for the caller (a frame header). The
 * result is a view of a buffer the next call reuses. */
export function encodeCommit(ops: readonly CommitOp[], head = 0) {
  at = 0;
  room(head);
  at = head;
  u32(ops.length);
  for (const op of ops) {
    if ("el" in op) {
      u8(OPS.el);
      const [id, tag, attributes] = op.el;
      u32(id);
      str(tag);
      props(attributes);
    } else if ("set" in op) {
      u8(OPS.set);
      u32(op.set[0]);
      props(op.set[1]);
    } else if ("txt" in op || "settext" in op) {
      const [id, value] = "txt" in op ? op.txt : op.settext;
      u8("txt" in op ? OPS.txt : OPS.settext);
      u32(id);
      str(value);
    } else if ("insert" in op) {
      triple(OPS.insert, op.insert);
    } else if ("scroll" in op) {
      triple(OPS.scroll, op.scroll);
    } else if ("smoothscroll" in op) {
      triple(OPS.smoothscroll, op.smoothscroll);
    } else if ("picker" in op) {
      u8(OPS.picker);
      u32(op.picker);
    } else if ("focus" in op) {
      u8(OPS.focus);
      maybe(op.focus);
    } else if ("hover" in op) {
      u8(OPS.hover);
      maybe(op.hover);
    } else if ("append" in op) {
      edge(OPS.append, op.append);
    } else if ("remove" in op) {
      edge(OPS.remove, op.remove);
    } else if ("detach" in op) {
      edge(OPS.detach, op.detach);
    } else {
      throw new Error(`gpuijs: no wire code for op ${Object.keys(op)[0]}`);
    }
  }
  return buf.subarray(0, at);
}
