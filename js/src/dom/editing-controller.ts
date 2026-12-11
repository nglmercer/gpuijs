// Native editing actions and the selection mirrored to one renderer.
import { clipboard } from "../native/native.ts";
import type { AppFrame } from "../protocol/messages.ts";
import { DataTransfer } from "./data-transfer.ts";
import {
  Range, Selection, StaticRange, blockOf, domPoint, editingHost,
  hasContent, indexOf, insertAt, isContentEditable, isInclusiveAncestor, isText,
  kidsOf, leafPoint, leaves, moved, nodeLength, plainOnly, removeNode, replaceData, segmenter,
  shallowClone, splitText, textPieces,
  type Boundary, type EditingNode, type EditingNodeOperations, type NodeRef,
} from "./editing.ts";

type SelectionFrame = Extract<AppFrame, { t: "selection" }>;

interface EditingPrimitives extends EditingNodeOperations {
  root(): EditingNode;
  instance(id: number): EditingNode | undefined;
  focused(): NodeRef;
  setFocus(node: EditingNode): void;
  propagate(event: Event, target: EditingNode): void;
  fire(target: EditingNode, type: string): void;
  send(message: SelectionFrame): void;
  later(): void;
}

type TextReport =
  | { type: "caret"; node: number; offset: number; extend?: boolean; drag?: boolean; detail?: number }
  | { type: "textinput" | "composition"; text: string; replace?: readonly [start: number, end: number] };

interface KeyReport {
  key: string;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  ctrlKey?: boolean;
  caretTo?: readonly [id: number, offset: number];
}

interface InputFields {
  data?: string | null;
  dataTransfer?: DataTransfer | null;
  isComposing?: boolean;
  ranges?: StaticRange[];
}


const inputEvent = (type: string, fields: InputFields & { inputType: string; cancelable?: boolean }) => {
  const { cancelable = false, ranges = [], ...rest } = fields;
  return Object.assign(new Event(type, { bubbles: true, cancelable, composed: true }), {
    data: null,
    dataTransfer: null,
    isComposing: false,
    ...rest,
    getTargetRanges: () => ranges,
  });
};
const staticRange = (r: Range) => new StaticRange(r);

const LINE = "lineboundary";
const DELETIONS = {
  deleteContentBackward: [false, "character"],
  deleteContentForward: [true, "character"],
  deleteWordBackward: [false, "word"],
  deleteWordForward: [true, "word"],
  deleteSoftLineBackward: [false, LINE],
  deleteSoftLineForward: [true, LINE],
} as const;

// --- Clipboard: the system's, through the host; the app's own HTML kept for pasting back ---

// What this app last put on the clipboard: its HTML comes back when the text there is still that.
// The system clipboard is the host's (gpui reads and writes it on every platform); the reads
// and writes cross as async requests, so a paste inserts a roundtrip after the keypress —
// keystrokes in between land first, as the paste is not yet there to receive them.
let copied: Record<string, string> | null = null;
async function readClipboard() {
  const data = new DataTransfer();
  let text = "";
  try {
    text = await clipboard.readText();
  } catch {}
  data.setData("text/plain", text);
  if (copied?.["text/plain"] === text) for (const [k, v] of Object.entries(copied)) data.setData(k, v);
  return data;
}
function writeClipboard(data: DataTransfer) {
  const text = data.getData("text/plain");
  clipboard.writeText(text).catch(() => {});
  copied = Object.fromEntries(data.types.map((t) => [t, data.getData(t)]));
}

export function createEditing(dom: EditingPrimitives, notifySelection: () => void, offscreen = false) {
  let closed = false;
  let mirrorDirty = false;
  let mirrored = "";
  const selection = new Selection(dom.root, () => {
    if (closed || offscreen) return;
    mirrorDirty = true;
    dom.later();
    notifySelection();
  });

  // `beforeinput` at the editing host; false if a listener cancelled it.
  function beforeInput(host: EditingNode, inputType: string, fields: InputFields = {}) {
    const r = selection.live;
    const e = inputEvent("beforeinput", { inputType, cancelable: !fields.isComposing, ranges: r ? [staticRange(r)] : [], ...fields });
    dom.propagate(e, host);
    return !e.defaultPrevented;
  }
  function input(host: EditingNode, inputType: string, fields: InputFields = {}) {
    dom.propagate(inputEvent("input", { inputType, ...fields }), host);
    dom.fire(host, "input");
  }
  // `beforeinput`, the default if nobody cancelled it, then `input`.
  function edit(host: EditingNode, inputType: string, fields: InputFields, run: () => void) {
    if (!beforeInput(host, inputType, fields)) return;
    run();
    input(host, inputType, fields);
  }

  // The selection's text and markup removed, merging the blocks at its ends; the caret goes there.
  function deleteSelection(host: EditingNode) {
    const r = selection.live;
    if (!r || r.collapsed) return;
    // The block the caret must land in is the first covered content's, not the range start's own:
    // a select-all's start is the host itself, whose wrapper must not be the answer.
    const firstCovered = isText(r.startContainer) ? r.startContainer : kidsOf(r.startContainer)[r.startOffset];
    const startBlock = firstCovered ? blockOf(firstCovered, host) : blockOf(r.startContainer, host);
    const endBlock = blockOf(r.endContainer, host);
    r.deleteContents();
    const [node, offset] = [r.startContainer, r.startOffset];
    if (startBlock !== endBlock && isInclusiveAncestor(host, endBlock) && isInclusiveAncestor(host, startBlock)) mergeBlocks(startBlock, endBlock);
    // A selection covering the start block whole deletes its element with the rest — typing over
    // a select-all then drops bare text into the host. A browser keeps the first block's wrapper:
    // recreate it empty where the caret is and put the caret inside.
    if (startBlock !== host && !isInclusiveAncestor(host, startBlock)) {
      const clone = shallowClone(startBlock);
      insertAt(node, offset, clone);
      dom.insert(clone, dom.createElement("br"), null);
      selection.collapse(clone, 0);
      return;
    }
    if (!hasContent(startBlock)) dom.insert(startBlock, dom.createElement("br"), null);
    selection.collapse(node?.parent || node === host ? node : startBlock, Math.min(offset, nodeLength(node)));
  }
  // `into` takes what is left of `from`, which goes (with ancestors it leaves empty).
  function mergeBlocks(into: EditingNode, from: EditingNode) {
    const last = kidsOf(into).at(-1);
    if (last?.tag === "br") removeNode(last);
    for (const k of [...kidsOf(from)]) dom.insert(into, k, null);
    let gone = from;
    while (gone.parent && kidsOf(gone.parent).length === 1 && !isInclusiveAncestor(gone.parent, into)) gone = gone.parent;
    removeNode(gone);
  }

  function insertText(host: EditingNode, text: string) {
    deleteSelection(host);
    let [node, offset] = [selection.focusNode, selection.focusOffset];
    if (!node) return;
    // An empty block's line break only held it open; text takes its place.
    const block = blockOf(node, host);
    const last = leaves(block).at(-1);
    const placeholder = text && last?.tag === "br" && !hasText(block) ? last : null;
    if (!isText(node)) {
      const kids = kidsOf(node);
      const [before, after] = [kids[offset - 1], kids[offset]];
      if (isText(before)) [node, offset] = [before, before.text.length];
      else if (isText(after)) [node, offset] = [after, 0];
      else {
        const t = dom.createText("");
        insertAt(node, offset, t);
        [node, offset] = [t, 0];
      }
    }
    if (!isText(node)) return;
    replaceData(node, offset, 0, text);
    if (placeholder) removeNode(placeholder);
    selection.collapse(node, offset + text.length);
  }
  const hasText = (block: EditingNode) => leaves(block).some((n) => isText(n) && n.text.length);

  // Enter: the block splits at the caret, its inline ancestors with it.
  function insertParagraph(host: EditingNode) {
    deleteSelection(host);
    const [node, offset] = [selection.focusNode, selection.focusOffset];
    const block = blockOf(node, host);
    if (block === host || plainOnly(host)) return insertLineBreak(host);
    let cur = node;
    let off = offset;
    let right: NodeRef = null;
    if (isText(cur)) {
      const tail = cur.text.slice(off);
      replaceData(cur, off, tail.length, "");
      right = tail ? dom.createText(tail) : null;
      [off, cur] = [indexOf(cur) + 1, cur.parent];
    }
    while (cur) {
      const clone = shallowClone(cur);
      if (right) dom.insert(clone, right, null);
      for (const k of kidsOf(cur).slice(off)) dom.insert(clone, k, null);
      if (cur === block) {
        insertAt(block.parent, indexOf(block) + 1, clone);
        for (const b of [block, clone]) if (!hasContent(b)) dom.insert(b, dom.createElement("br"), null);
        const [leaf, at] = leafPoint(clone, 0);
        return selection.collapse(...domPoint(leaf, at));
      }
      [right, off, cur] = [clone, indexOf(cur) + 1, cur.parent];
    }
  }

  // Shift+Enter: a `<br>`, and another after it at a block's end, which gives the new line its height.
  function insertLineBreak(host: EditingNode) {
    deleteSelection(host);
    let [node, offset] = [selection.focusNode, selection.focusOffset];
    if (isText(node)) {
      if (offset < node.text.length) splitText(node, offset);
      [node, offset] = [node.parent, indexOf(node) + (offset > 0 ? 1 : 0)];
    }
    const br = dom.createElement("br");
    insertAt(node, offset, br);
    const block = blockOf(br, host);
    if (leaves(block).at(-1) === br) dom.insert(br.parent, dom.createElement("br"), kidsOf(br.parent)[indexOf(br) + 1] ?? null);
    selection.collapse(node, offset + 1);
  }

  // Backspace or Delete with nothing selected: the selection grows by one step first.
  function deleteStep(host: EditingNode, forward: boolean, granularity: string) {
    if (selection.isCollapsed) {
      const to = moved([selection.focusNode, selection.focusOffset], forward, granularity, host);
      if (!to) return;
      selection.extend(...to);
    }
    deleteSelection(host);
  }

  function deletion(host: EditingNode, inputType: keyof typeof DELETIONS) {
    const [forward, granularity] = DELETIONS[inputType];
    // The ranges it removes, for `getTargetRanges()`.
    if (!selection.isCollapsed) return edit(host, inputType, {}, () => deleteSelection(host));
    const to = moved([selection.focusNode, selection.focusOffset], forward, granularity, host);
    if (!to) return;
    const r = new Range();
    const [fn, fo] = [selection.focusNode, selection.focusOffset];
    if (forward) r.setStart(fn, fo), r.setEnd(...to);
    else r.setStart(...to), r.setEnd(fn, fo);
    edit(host, inputType, { ranges: [staticRange(r)] }, () => deleteStep(host, forward, granularity));
  }

  function selectionHtml() {
    const frag = selection.live?.cloneContents();
    return kidsOf(frag).map((k) => (isText(k) ? k.text.replace(/&/g, "&amp;").replace(/</g, "&lt;") : (k.outerHTML ?? ""))).join("");
  }
  function clipboardEvent(host: EditingNode, type: "copy" | "cut" | "paste", data: DataTransfer) {
    const e = Object.assign(new Event(type, { bubbles: true, cancelable: true, composed: true }), { clipboardData: data });
    dom.propagate(e, host);
    return !e.defaultPrevented;
  }
  function copy(host: EditingNode, cut: boolean) {
    if (selection.isCollapsed) return;
    const data = new DataTransfer();
    if (clipboardEvent(host, cut ? "cut" : "copy", data)) {
      data.setData("text/plain", selection.toString());
      data.setData("text/html", selectionHtml());
      writeClipboard(data);
      if (cut) edit(host, "deleteByCut", {}, () => deleteSelection(host));
    } else if (data.types.length) {
      writeClipboard(data);
    }
  }
  function insertHtml(html: string) {
    const r = selection.live;
    if (!r) return false;
    const fragment = r.createContextualFragment(html);
    if (!fragment || !kidsOf(fragment).length) return false;
    r.insertNode(fragment);
    // `insertNode` leaves the inserted markup selected; paste leaves the caret after it.
    selection.collapseToEnd();
    return true;
  }
  async function paste(host: EditingNode) {
    const data = await readClipboard();
    if (closed || editingHost(dom.focused()) !== host || !clipboardEvent(host, "paste", data)) return;
    edit(host, "insertFromPaste", { dataTransfer: data }, () => {
      deleteSelection(host);
      const html = plainOnly(host) ? "" : data.getData("text/html");
      if (html && insertHtml(html)) return;
      const lines = data.getData("text/plain").replace(/\r\n?/g, "\n").split("\n");
      lines.forEach((line, i) => {
        if (i) insertParagraph(host);
        if (line) insertText(host, line);
      });
    });
  }

  // --- Composition (IME) ---

  let composing: { host: EditingNode; node: NodeRef; start: number; length: number } | null = null;
  function compose(host: EditingNode, text: string, done: boolean) {
    if (!composing) {
      if (done) return edit(host, "insertText", { data: text }, () => insertText(host, text));
      dom.propagate(Object.assign(new Event("compositionstart", { bubbles: true }), { data: selection.toString() }), host);
      insertText(host, "");
      composing = { host, node: selection.focusNode, start: selection.focusOffset, length: 0 };
    }
    const { node, start, length } = composing;
    const fields = { data: text, isComposing: !done };
    beforeInput(host, "insertCompositionText", { ...fields, isComposing: true });
    if (isText(node)) {
      replaceData(node, start, length, text);
      selection.collapse(node, start + text.length);
    }
    composing.length = text.length;
    if (!done) dom.propagate(Object.assign(new Event("compositionupdate", { bubbles: true }), { data: text }), host);
    input(host, "insertCompositionText", fields);
    if (done) {
      composing = null;
      dom.propagate(Object.assign(new Event("compositionend", { bubbles: true }), { data: text }), host);
    }
  }

  // --- Host messages: the caret drawn, and what the host reports ---

  function mirror(): SelectionFrame {
    const focused = dom.focused();
    const host = focused && isContentEditable(focused) ? editingHost(focused) : null;
    const r = selection.live;
    const ranges: [number, number, number][] = [];
    const msg: SelectionFrame = { t: "selection", host: host?.hid ?? null, caret: null, ranges };
    const focus = selection.focusNode;
    if (host && r && focus && isInclusiveAncestor(host, r.startContainer) && isInclusiveAncestor(host, r.endContainer)) {
      const [leaf, at] = leafPoint(focus, selection.focusOffset);
      if (leaf.hid != null) msg.caret = [leaf.hid, at];
      if (!r.collapsed) for (const [n, a, b] of textPieces(r)) if (b > a && n.hid != null) ranges.push([n.hid, a, b]);
    }
    return msg;
  }

  // A word, or the block, around a point (double and triple clicks).
  function selectAround(host: EditingNode, node: NodeRef, offset: number, detail: number) {
    if (detail >= 3) {
      const block = blockOf(node, host);
      return selection.setBaseAndExtent(block, 0, block, nodeLength(block));
    }
    if (!isText(node)) return selection.collapse(node, offset);
    const word = [...segmenter("word").segment(node.text)].find((s) => s.index <= offset && offset <= s.index + s.segment.length && (s.isWordLike || s.index + s.segment.length > offset));
    if (!word) return selection.collapse(node, offset);
    selection.setBaseAndExtent(node, word.index, node, word.index + word.segment.length);
  }

  return {
    selection,
    close() {
      closed = true;
      composing = null;
      selection.removeAllRanges();
    },
    /** Sends the host the selection to draw, when it changed. */
    sync() {
      if (closed || offscreen || !mirrorDirty) return;
      mirrorDirty = false;
      const msg = mirror();
      const text = JSON.stringify(msg);
      if (text !== mirrored) {
        mirrored = text;
        dom.send(msg);
      }
    },
    /** Focus moved: an editing host taking it without a caret inside gets one at its start. */
    focusChanged(node: NodeRef) {
      if (closed || offscreen) return;
      mirrorDirty = true;
      const host = editingHost(node);
      if (composing && composing.host !== host) composing = null;
      const r = selection.live;
      if (host && !(r && isInclusiveAncestor(host, r.startContainer))) {
        const [leaf, at] = leafPoint(host, 0);
        selection.collapse(...domPoint(leaf, at));
      }
    },
    /** A host event for an editing host: `caret` (a press or drag placed it), `textinput`, `composition`. */
    hostEvent(target: EditingNode, msg: TextReport) {
      if (closed || offscreen) return;
      const host = editingHost(target) ?? target;
      if (msg.type === "caret") {
        const n = dom.instance(msg.node);
        if (!n) return;
        if (dom.focused() !== host && !isInclusiveAncestor(host, dom.focused())) dom.setFocus(host);
        const [node, offset] = domPoint(n, Math.min(msg.offset, nodeLength(n)));
        const detail = msg.detail ?? 0;
        if ((msg.extend || msg.drag) && selection.rangeCount) selection.extend(node, offset);
        else if (detail >= 2) selectAround(host, node, offset, detail);
        else selection.collapse(node, offset);
        return;
      }
      if (editingHost(dom.focused()) !== host) return;
      if (msg.type === "composition") return compose(host, msg.text, false);
      // Return, Tab and other control characters arrive as keys.
      if (/^[\x00-\x1f\x7f]*$/.test(msg.text)) return;
      if (composing) return compose(host, msg.text, true);
      // The input method replacing text before the caret in its node (an accent picked for a letter).
      const node = selection.focusNode;
      if (msg.replace && isText(node)) selection.setBaseAndExtent(node, Math.min(msg.replace[0], node.text.length), node, Math.min(msg.replace[1], node.text.length));
      edit(host, "insertText", { data: msg.text }, () => insertText(host, msg.text));
    },
    /** A key the focused element's listeners didn't cancel: the editing it does by default. */
    keydown(msg: KeyReport) {
      if (closed || offscreen) return false;
      const host = editingHost(dom.focused());
      if (!host || composing) return false;
      const { key, metaKey: meta, altKey: alt, shiftKey: shift, ctrlKey: ctrl } = msg;
      const command = meta || ctrl;
      const go = (forward: boolean, granularity: string) => {
        // The host's target is a UTF-16 offset from layout time; clamp it to the node's current
        // length, in case its text has since shrunk (an unclamped offset throws in setStart).
        const caret = msg.caretTo;
        const caretNode = caret ? (dom.instance(caret[0]) ?? selection.focusNode) : null;
        let to = caret && caretNode ? domPoint(caretNode, Math.min(caret[1], nodeLength(caretNode))) : null;
        // Without extending, a selection collapses to its side in the direction of travel.
        const r = selection.live;
        if (!to && !shift && r && !r.collapsed && granularity === "character") {
          to = forward ? [r.endContainer, r.endOffset] : [r.startContainer, r.startOffset];
        }
        to ??= moved([selection.focusNode, selection.focusOffset], forward, granularity, host);
        if (!to) return;
        shift ? selection.extend(...to) : selection.collapse(...to);
      };
      switch (key) {
        case "Backspace":
          return deletion(host, command ? "deleteSoftLineBackward" : alt ? "deleteWordBackward" : "deleteContentBackward"), true;
        case "Delete":
          return deletion(host, alt ? "deleteWordForward" : "deleteContentForward"), true;
        case "Enter":
          if (shift || plainOnly(host)) edit(host, "insertLineBreak", {}, () => insertLineBreak(host));
          else edit(host, "insertParagraph", {}, () => insertParagraph(host));
          return true;
        case "ArrowLeft":
        case "ArrowRight":
          return go(key === "ArrowRight", meta ? LINE : alt ? "word" : "character"), true;
        case "ArrowUp":
        case "ArrowDown":
          return go(key === "ArrowDown", meta ? "documentboundary" : LINE), true;
        case "Home":
        case "End":
          return go(key === "End", LINE), true;
      }
      if (!command) return false;
      switch (key.toLowerCase()) {
        case "a":
          return selection.selectAllChildren(host), true;
        case "z":
          return beforeInput(host, shift ? "historyRedo" : "historyUndo"), true;
        case "y":
          return beforeInput(host, "historyRedo"), true;
        case "b":
          return beforeInput(host, "formatBold"), true;
        case "i":
          return beforeInput(host, "formatItalic"), true;
        case "u":
          return beforeInput(host, "formatUnderline"), true;
        case "c":
          return copy(host, false), true;
        case "x":
          return copy(host, true), true;
        case "v":
          return paste(host), true;
      }
      return false;
    },
  };
}
