import { hostId, isFrame } from "../../test-validation.ts";
import {
  waitForRender as tick,
  testListener,
  captureRender,
  h,
  attachTestHost as attachHost,
  reportHostEvent as hostEvent,
} from "../../test-fixtures.ts";
import type { HostElement } from "./host-node.ts";
import type { RendererReport } from "./renderer.ts";
import { expect, test } from "bun:test";
import { MutationObserver, Range } from "./editing.ts";

// An editor's root as Lexical and ProseMirror make one: a React element with `contentEditable`,
// filled by the library. `paragraphs` become <p>s of one text node each.
async function editor(...paragraphs: string[]) {
  let ref: HostElement | null = null;
  const { r, sent } = captureRender(h("div", { contentEditable: true, suppressContentEditableWarning: true, ref: (n: HostElement | null) => (ref = n) }));
  await tick();
  const root: HostElement = ref!;
  for (const text of paragraphs) {
    const p = root.dom.createElement("p");
    p.appendChild(root.dom.createText(text));
    root.appendChild(p);
  }
  const heard: unknown[] = [];
  for (const type of ["beforeinput", "input"]) root.addEventListener(type, testListener((e) => heard.push(`${type} ${e.inputType} ${e.data ?? ""}`.trim())));
  const event = (type: string, fields?: Partial<RendererReport>) => r.dispatch({ t: "event", id: root.hid, type, ...fields });
  const key = (key: string, mods: Partial<RendererReport> = {}) => r.dispatch({ t: "event", id: 0, type: "keydown", key, ...mods });
  const html = () => root.innerHTML;
  return { r, sent, root, heard, event, key, html, selection: r.selection, text: (i: number) => root.childNodes[i].firstChild! };
}

test("a press in editable content focuses it and places the caret; typing inserts there", async () => {
  const { root, heard, event, html, text, selection } = await editor("ab");
  event("caret", { node: text(0).hid, offset: 1 });
  expect(root.isFocused()).toBe(true);
  expect([selection.focusNode, selection.focusOffset]).toEqual([text(0), 1]);
  event("textinput", { text: "x" });
  expect(html()).toBe("<p>axb</p>");
  expect(selection.focusOffset).toBe(2);
  expect(heard).toEqual(["beforeinput insertText x", "input insertText x"]);
  // Return arrives as a key, not as text.
  event("textinput", { text: "\r" });
  expect(html()).toBe("<p>axb</p>");
});

test("Enter splits the block, Backspace at its start joins it back", async () => {
  const { root, event, key, html, text, selection } = await editor("abc");
  event("caret", { node: text(0).hid, offset: 1 });
  key("Enter");
  expect(html()).toBe("<p>a</p><p>bc</p>");
  expect([selection.focusNode, selection.focusOffset]).toEqual([text(1), 0]);
  key("Backspace");
  expect(html()).toBe("<p>abc</p>");
  expect(selection.focusOffset).toBe(1);
  // Shift+Enter breaks the line; at a block's end a second <br> holds the new line open.
  // The joined block holds both text nodes.
  event("caret", { node: root.firstChild!.lastChild!.hid, offset: 2 });
  key("Enter", { shiftKey: true });
  expect(html()).toBe("<p>abc<br><br></p>");
});

test("an emptied block keeps a <br> for its line, which the next text replaces", async () => {
  const { event, key, html, text, selection } = await editor("a", "b");
  event("caret", { node: text(1).hid, offset: 1 });
  key("Backspace");
  expect(html()).toBe("<p>a</p><p><br></p>");
  event("textinput", { text: "c" });
  expect(html()).toBe("<p>a</p><p>c</p>");
  // Option+Backspace takes the word; a selection goes as one.
  key("ArrowUp", { caretTo: [text(0).hid!, 1] });
  expect(selection.focusNode).toBe(text(0));
  selection.setBaseAndExtent(text(0), 0, text(1), 1);
  expect(selection.toString()).toBe("ac");
  key("Delete");
  expect(html()).toBe("<p><br></p>");
});

test("a cancelled beforeinput leaves the content to the editor", async () => {
  const { root, event, key, html, text } = await editor("ab");
  root.addEventListener("beforeinput", (e) => e.preventDefault());
  event("caret", { node: text(0).hid, offset: 2 });
  event("textinput", { text: "x" });
  key("Backspace");
  key("Enter");
  expect(html()).toBe("<p>ab</p>");
});

test("IME composition replaces its own text until committed", async () => {
  const { root, event, html, text } = await editor("a");
  const phases: unknown[] = [];
  for (const type of ["compositionstart", "compositionupdate", "compositionend"]) root.addEventListener(type, testListener((e) => phases.push(`${type} ${e.data}`)));
  event("caret", { node: text(0).hid, offset: 1 });
  event("composition", { text: "k" });
  event("composition", { text: "か" });
  expect(html()).toBe("<p>aか</p>");
  event("textinput", { text: "化" });
  expect(html()).toBe("<p>a化</p>");
  expect(phases).toEqual(["compositionstart ", "compositionupdate k", "compositionupdate か", "compositionend 化"]);
});

test("the native caret, composition and selection mirror stay with each renderer", async () => {
  const first = await editor("A");
  const second = await editor("B");
  expect(first.text(0).hid).toBe(second.text(0).hid);
  first.event("caret", { node: first.text(0).hid, offset: 1 });
  second.event("caret", { node: second.text(0).hid, offset: 1 });
  first.event("composition", { text: "k" });
  second.event("textinput", { text: "!" });
  first.event("textinput", { text: "か" });
  expect([first.html(), second.html()]).toEqual(["<p>Aか</p>", "<p>B!</p>"]);
  expect(first.selection.focusNode).toBe(first.text(0));
  expect(second.selection.focusNode).toBe(second.text(0));
  await tick();
  expect(first.sent.findLast(isFrame("selection"))).toMatchObject({ caret: [first.text(0).hid, 2] });
  expect(second.sent.findLast(isFrame("selection"))).toMatchObject({ caret: [second.text(0).hid, 2] });
  first.selection.collapse(second.text(0), 0);
  expect(first.selection.focusNode).toBe(first.text(0));
});

test("MutationObserver reports text and child changes in a microtask", async () => {
  const { root, event, key, text } = await editor("ab");
  const records: ReturnType<MutationObserver["takeRecords"]> = [];
  new MutationObserver((list) => records.push(...list)).observe(root, { subtree: true, childList: true, characterData: true, characterDataOldValue: true });
  event("caret", { node: text(0).hid, offset: 2 });
  event("textinput", { text: "c" });
  key("Enter");
  await Promise.resolve();
  expect(records[0]).toMatchObject({ type: "characterData", target: text(0), oldValue: "ab" });
  expect(records.some((r) => r.type === "childList" && r.target === root && r.addedNodes[0]?.tag === "p")).toBe(true);
});

test("Range: text across nodes, deleting, comparing, and the selection kept live", async () => {
  const { root, text, selection } = await editor("hello", "world");
  const r = new Range();
  r.setStart(text(0), 3);
  r.setEnd(text(1), 2);
  expect(r.toString()).toBe("lowo");
  expect(r.commonAncestorContainer).toBe(root);
  const r2 = r.cloneRange();
  r2.collapse(true);
  expect(r.compareBoundaryPoints(Range.START_TO_START, r2)).toBe(0);
  expect<number>(r.comparePoint(text(1), 4)).toBe(1);
  r.deleteContents();
  expect(root.innerHTML).toBe("<p>hel</p><p>rld</p>");
  // A node inserted before the selection's point in the same parent moves the point along.
  selection.collapse(root, 1);
  root.insertBefore(root.dom.createElement("hr"), root.firstChild);
  expect(selection.focusOffset).toBe(2);
});

test("ranges and observers follow text updates through the React reconciler", async () => {
  const { r } = captureRender(h("p", {}, "abcdef"));
  await tick();
  const paragraph = r.body.firstChild!;
  const text = paragraph.firstChild!;
  const range = new Range(text);
  range.setStart(text, 2);
  range.setEnd(text, 4);
  const records: ReturnType<MutationObserver["takeRecords"]> = [];
  const observer = new MutationObserver((mutations) => records.push(...mutations));
  observer.observe(paragraph, { subtree: true, characterData: true, characterDataOldValue: true });
  try {
    r.render(h("p", {}, "abc"));
    await tick();
    expect(paragraph.firstChild).toBe(text);
    expect(text.nodeType).toBe(3);
    expect(records).toEqual([expect.objectContaining({ type: "characterData", target: text, oldValue: "abcdef" })]);
    expect(range.collapsed).toBe(true);
    expect(range.startOffset).toBe(0);
    range.setEnd(text, 2);
    expect(range.cloneContents()?.innerHTML).toBe("ab");
    r.render(h("p", {}, h("strong", {}, "updated")));
    await tick();
    expect(range.startContainer).toBe(paragraph);
    expect(range.collapsed).toBe(true);
  } finally {
    observer.disconnect();
  }
});

test("selection offsets mirror in UTF-16 units, and a stale host caret target clamps", async () => {
  const { sent, event, key, text, selection } = await editor("á😀b");
  const node = text(0);
  // Host offsets are UTF-16 units within the node (á: 1, 😀: 2, b: 1): the caret before "b" is 3,
  // and the mirrored range is those units, never UTF-8 bytes (which would end mid-😀 at 3 or 6).
  event("caret", { node: node!.hid, offset: 3 });
  event("caret", { node: node!.hid, offset: 1, extend: true });
  await tick();
  expect(sent.filter((m) => m.t === "selection").at(-1)).toMatchObject({ caret: [node!.hid, 1], ranges: [[node!.hid, 1, 3]] });
  expect(selection.toString()).toBe("😀");
  // A host caret target past the node's end (its text shortened since layout) clamps to the end.
  key("ArrowRight", { caretTo: [node!.hid!, 99] });
  expect([selection.focusNode, selection.focusOffset]).toEqual([node, node!.text!.length]);
});

test("the host gets the caret and selected text of the focused editing host", async () => {
  const { sent, root, event, text } = await editor("hello");
  event("caret", { node: text(0).hid, offset: 1 });
  event("caret", { node: text(0).hid, offset: 4, extend: true });
  await tick();
  const textId = hostId(text(0));
  expect(sent.findLast(isFrame("selection"))).toEqual({ t: "selection", host: hostId(root), caret: [textId, 4], ranges: [[textId, 1, 4]] });
  root.blur();
  await tick();
  expect(sent.at(-1)).toMatchObject({ t: "selection", host: null, caret: null });
});

test("copy and paste in editable content go through the host's clipboard", async () => {
  const writes: unknown[] = [];
  attachHost({
    send: (msg) => {
      if (msg.t !== "clipboard" || !("op" in msg)) return;
      if (msg.op === "write") {
        writes.push(msg.text);
        hostEvent({ type: "clipboard", req: msg.req });
      } else if (msg.op === "read") {
        hostEvent({ type: "clipboard", req: msg.req, text: "CLIP" });
      }
    },
  });
  const { key, event, html, text } = await editor("hello");
  event("caret", { node: text(0).hid, offset: 0 });
  key("a", { ctrlKey: true });
  key("c", { ctrlKey: true });
  await tick();
  // The selection's plain text is what the system clipboard was asked to hold.
  expect(writes).toEqual(["hello"]);
  // Paste over the still-selected text: the host's clipboard text replaces it.
  key("v", { ctrlKey: true });
  await tick();
  await tick();
  expect(html()).toContain("CLIP");
  expect(html()).not.toContain("hello");
});

test("paste uses copied HTML markup when its plain text is still on the clipboard", async () => {
  const writes: unknown[] = [];
  attachHost({
    send: (msg) => {
      if (msg.t !== "clipboard" || !("op" in msg)) return;
      if (msg.op === "write") {
        writes.push(msg.text);
        hostEvent({ type: "clipboard", req: msg.req });
      } else if (msg.op === "read") {
        hostEvent({ type: "clipboard", req: msg.req, text: String(writes.at(-1) ?? "") });
      }
    },
  });
  const { key, event, html, root, text, selection } = await editor("hello");
  const paragraph = root.firstChild as HostElement;
  paragraph.innerHTML = "a<b>bold</b>tail";
  event("caret", { node: text(0).hid, offset: 0 });
  selection.setBaseAndExtent(paragraph, 1, paragraph, 2);
  key("c", { ctrlKey: true });
  await tick();
  expect(writes).toEqual(["bold"]);
  selection.collapse(paragraph, paragraph.childNodes.length);
  key("v", { ctrlKey: true });
  await tick();
  await tick();
  expect(html()).toBe("<p>a<b>bold</b>tail<b>bold</b></p>");
});

test("typing over a select-all keeps the first block's wrapper", async () => {
  const { key, event, html, text } = await editor("hello");
  event("caret", { node: text(0).hid, offset: 0 });
  key("a", { ctrlKey: true });
  event("textinput", { text: "x" });
  // A browser replaces the text inside the block; the block itself stays.
  expect(html()).toBe("<p>x</p>");
});

test("typing over a select-all of several blocks keeps the first block only", async () => {
  const { key, event, html, text } = await editor("one", "two");
  event("caret", { node: text(0).hid, offset: 0 });
  key("a", { ctrlKey: true });
  event("textinput", { text: "x" });
  expect(html()).toBe("<p>x</p>");
});

test("typing over part of a block's text keeps it in the block", async () => {
  const { key, event, html, text, root } = await editor("hello");
  event("caret", { node: text(0).hid, offset: 1 });
  // select "ell" by dragging: extend the selection with shift+caret
  event("caret", { node: text(0).hid, offset: 4, extend: true });
  event("textinput", { text: "X" });
  expect(html()).toBe("<p>hXo</p>");
});
