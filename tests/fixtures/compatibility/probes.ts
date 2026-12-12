import { equal, requireMethod, untilFrame, type Probe } from "./diagnostics.ts";
import { Bench } from "../../../tools/capture-frame.ts";
import { decodePng } from "../../../tools/png.ts";
import { unlink } from "node:fs/promises";
import { dirname, join } from "node:path";

const transparentImage = "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>');

export interface Fixtures {
  idTarget: HTMLElement;
  form: HTMLFormElement;
  filter: HTMLInputElement;
  hitTarget: HTMLButtonElement;
  scroller: HTMLElement;
  dialog: HTMLDialogElement;
}

async function expectPixel(bench: Bench, path: string, x: number, y: number, expected: number[]) {
  const reply = await bench.cmd({ cmd: "screenshot", path, diagnostics: true }, 700);
  if (!reply.screenshot) throw new Error(String(reply.error ?? "GPUiJS frame capture failed"));
  if (!reply.diagnostics) throw new Error("GPUiJS frame capture omitted native diagnostics");
  const frame = decodePng(new Uint8Array(await Bun.file(path).arrayBuffer()));
  const scale = devicePixelRatio;
  const offset = (Math.floor(y * scale) * frame.width + Math.floor(x * scale)) * 4;
  const actual = Array.from(frame.data.subarray(offset, offset + 4));
  try {
    equal(actual, expected);
  } catch (error) {
    throw new Error(`${(error as Error).message} at (${x}, ${y}) with native state ${JSON.stringify(reply.diagnostics)}`);
  }
}

async function expectPixelNear(bench: Bench, path: string, x: number, y: number, expected: number[], tolerance = 16) {
  const reply = await bench.cmd({ cmd: "screenshot", path, diagnostics: true }, 700);
  if (!reply.screenshot) throw new Error(String(reply.error ?? "GPUiJS frame capture failed"));
  const frame = decodePng(new Uint8Array(await Bun.file(path).arrayBuffer()));
  const scale = devicePixelRatio;
  const offset = (Math.floor(y * scale) * frame.width + Math.floor(x * scale)) * 4;
  const actual = Array.from(frame.data.subarray(offset, offset + 4));
  if (!actual.every((channel, i) => Math.abs(channel - expected[i]) <= tolerance)) {
    throw new Error(`Expected ${JSON.stringify(expected)}±${tolerance}, received ${JSON.stringify(actual)} at (${x}, ${y})`);
  }
}

function captureDir(socket: string) {
  return process.env.GPUIJS_COMPAT_CAPTURE_DIR ?? dirname(socket);
}

export function probes({ idTarget, form, filter, hitTarget, scroller, dialog }: Fixtures): Probe[] {
  const socket = process.env.GPUIJS_BENCH_SOCKET;
  return [
    { name: "DOM · Literal ID lookup", run() {
      equal(document.getElementById(idTarget.id) === idTarget, true);
      equal(document.getElementById("unknown-incident"), null);
    } },
    { name: "DOM · Scoped selectors find a dialog's own close button", run() {
      const wrapper = document.createElement("div");
      wrapper.id = "compat-dialog-scope";
      wrapper.innerHTML = `<div><div class="dialog-header"><button class="close">Nested</button></div></div>
        <div class="dialog-header"><button class="close">Own</button></div>`;
      document.body.append(wrapper);
      try {
        const close = wrapper.querySelector(":scope > div.dialog-header button.close");
        equal(close?.textContent, "Own");
        equal(close?.matches(":SCOPE"), true);
        equal(close?.closest(":scope > button"), null);
        equal(close?.closest(":not(:scope)") === close?.parentElement, true);
        equal(wrapper.querySelector(":scope"), null);
        equal(wrapper.querySelector("body #compat-dialog-scope button")?.textContent, "Nested");
        equal(document.querySelector(":scope"), document.documentElement);
        equal(document.querySelector(":scope > body"), document.body);
        equal(document.querySelector(":scope > #compat-dialog-scope"), null);
        const detached = document.implementation.createHTMLDocument();
        equal(detached.querySelector(":scope > head"), detached.head);
        const fragment = document.createDocumentFragment();
        const button = document.createElement("button");
        fragment.append(button);
        equal(fragment.querySelector(":scope > button") === button, true);
        equal(fragment.querySelector(":scope"), null);
        equal(fragment.querySelector("* > button"), null);
      } finally {
        wrapper.remove();
      }
    } },
    { name: "DOM · Disabled controls are excluded from dialog focus selectors", run() {
      const wrapper = document.createElement("div");
      wrapper.innerHTML = `<button disabled>Unavailable</button><button>Save</button>
        <fieldset disabled><legend><button>Legend</button></legend>
          <legend><button>Second legend</button></legend><fieldset id="inherited"><button>Fieldset</button></fieldset></fieldset>
        <select><optgroup disabled><option>Unavailable option</option></optgroup><option>Option</option></select>
        <select disabled><optgroup><option>Unavailable select</option></optgroup></select>
        <div disabled tabindex="0">Custom</div>`;
      const selector = 'button:not(:disabled):not([tabindex="-1"]), [tabindex]:not(:disabled):not([tabindex="-1"])';
      const labels = (selector: string) => Array.from(wrapper.querySelectorAll(selector), (node) => node.textContent);
      equal(labels(selector), ["Save", "Legend", "Custom"]);
      equal(labels("button:enabled"), ["Save", "Legend"]);
      equal(labels("option:disabled"), ["Unavailable option", "Unavailable select"]);
      equal(labels("option:enabled"), ["Option"]);
      equal(labels("div:disabled, div:enabled"), []);
      equal(wrapper.querySelector("#inherited")?.matches(":disabled"), true);
      const nested = document.createElement("div");
      nested.append(document.createElement("option"));
      wrapper.querySelector("optgroup")!.append(nested);
      equal(nested.firstElementChild?.matches(":disabled"), true);
      wrapper.querySelector("fieldset")!.removeAttribute("disabled");
      equal(labels("button:disabled"), ["Unavailable"]);
    } },
    { name: "DOM · Detached HTML documents keep their own tree and ownership", run() {
      const liveRoot = document.createRange().startContainer;
      const detached = document.implementation.createHTMLDocument("Draft");
      detached.body.innerHTML = '<p id="draft-only" name="draft">Note</p>';
      equal(detached.querySelector("#" + CSS.escape(idTarget.id)) === null, true);
      const note = detached.getElementById("draft-only")!;
      equal(detached.querySelector("#draft-only") === note, true);
      equal(detached.getElementsByName("draft")[0] === note, true);
      equal(detached instanceof Document, true);
      equal(detached.defaultView, null);
      equal(detached.title, "Draft");
      equal(detached.documentElement.localName, "html");
      equal(detached.documentElement.parentNode === detached, true);
      equal(detached.head.querySelector("title")?.textContent, "Draft");
      equal(note.ownerDocument === detached && note.getRootNode() === detached && note.isConnected, true);
      equal(detached.createElement("html").isConnected, false);
      const text = note.firstChild!;
      equal(text.ownerDocument === detached, true);
      const range = detached.createRange();
      range.selectNodeContents(note);
      const copy = range.cloneContents();
      equal(copy.ownerDocument === detached && copy.textContent === "Note", true);
      equal(range.createContextualFragment("<b>Text</b>").firstChild?.ownerDocument === detached, true);
      equal(document.createRange().startContainer === liveRoot, true);
      try {
        document.body.appendChild(note);
        equal(note.ownerDocument === document && text.ownerDocument === document, true);
        equal(detached.querySelector("#draft-only"), null);
      } finally {
        note.remove();
      }
      equal(note.ownerDocument === document && !note.isConnected, true);
    } },
    { name: "DOM · Events in detached trees stay with their document", run() {
      const detached = document.implementation.createHTMLDocument();
      const target = detached.body.appendChild(detached.createElement("button"));
      const order: string[] = [];
      const outside = () => order.push("outside");
      document.addEventListener("probe-event", outside, true);
      window.addEventListener("probe-event", outside);
      try {
        detached.addEventListener("probe-event", () => order.push("capture"), true);
        detached.addEventListener("probe-event", () => order.push("bubble"));
        target.addEventListener("probe-event", () => order.push("target"));
        const event = new Event("probe-event", { bubbles: true });
        target.dispatchEvent(event);
        equal(order, ["capture", "target", "bubble"]);
        equal(event.composedPath().includes(detached), true);
        equal(event.composedPath().includes(window), false);
      } finally {
        document.removeEventListener("probe-event", outside, true);
        window.removeEventListener("probe-event", outside);
      }
    } },
    { name: "DOM · DOMParser builds a queryable HTML document", run() {
      const parsed = new DOMParser().parseFromString(
        '<!doctype html><html lang="es"><head><title>Draft &amp; notes</title></head><body><p>Text</p></body></html>', "text/html",
      );
      equal(parsed instanceof Document, true);
      equal(parsed.title, "Draft & notes");
      equal(parsed.documentElement.getAttribute("lang"), "es");
      equal(parsed.body.querySelector("p")?.ownerDocument === parsed, true);
      parsed.title = "Reviewed";
      equal(parsed.querySelector("head > title")?.textContent, "Reviewed");
      const fragment = new DOMParser().parseFromString("<title>Implicit</title><main>Content</main>", "text/html");
      equal(fragment.title, "Implicit");
      equal(fragment.body.innerHTML, "<main>Content</main>");
    } },
    { name: "DOM · HTML text elements preserve markup as text", run() {
      const parsed = new DOMParser().parseFromString(
        '<title>2 < 3 &amp; <b>4</b> &#x110000;</title><style>.notice { content: "<b>&amp;</b>"; }</style><textarea>\nA <b>&amp;</b></textarea>',
        "text/html",
      );
      equal(parsed.title, "2 < 3 & <b>4</b> \uFFFD");
      equal(parsed.head.querySelector("style")?.textContent, '.notice { content: "<b>&amp;</b>"; }');
      equal(parsed.head.querySelector("style")?.innerHTML, '.notice { content: "<b>&amp;</b>"; }');
      equal(parsed.body.querySelector("textarea")?.textContent, "A <b>&</b>");
      equal(parsed.querySelector("b"), null);
      const title = parsed.head.querySelector("title")!;
      title.innerHTML = "New <b>&amp;</b>";
      equal(title.textContent, "New <b>&</b>");
    } },
    { name: "DOM · Extracting a range moves the fully selected nodes", run() {
      const root = document.createElement("div");
      root.style.cssText = "position:absolute;top:105px;left:12px;z-index:10;background:white";
      root.innerHTML = "<span>AB</span><button>Middle</button><em>CD</em>";
      document.body.append(root);
      try {
        const [first, button, last] = [...root.children];
        const box = button.getBoundingClientRect();
        equal(document.elementFromPoint(box.left + 2, box.top + 2) === button, true);
        let heard = 0;
        button.addEventListener("probe-extract", () => heard++);
        const range = document.createRange();
        range.setStart(first.firstChild!, 1);
        range.setEnd(last.firstChild!, 1);
        const extracted = range.extractContents();
        equal(extracted.childNodes[1] === button, true);
        equal(extracted.textContent, "BMiddleC");
        equal(extracted.firstChild === first, false);
        equal(root.innerHTML, "<span>A</span><em>D</em>");
        equal(range.collapsed && range.startContainer === root && range.startOffset === 1, true);
        equal(document.elementFromPoint(box.left + 2, box.top + 2) === button, false);
        button.dispatchEvent(new Event("probe-extract"));
        equal(heard, 1);
        equal(range.intersectsNode(button), false);
        const other = document.createRange();
        other.selectNode(button);
        let errorName = "";
        try { range.compareBoundaryPoints(Range.START_TO_START, other); }
        catch (error) { errorName = (error as Error).name; }
        equal(errorName, "WrongDocumentError");
      } finally {
        root.remove();
      }
    } },
    { name: "DOM · Retained ranges follow text and tree edits", run() {
      const root = document.createElement("div");
      const section = document.createElement("span");
      const text = document.createTextNode("abcdef");
      const before = document.createElement("b");
      root.append(before, section);
      section.append(text);
      document.body.append(root);
      try {
        const range = document.createRange();
        range.setStart(text, 3);
        range.setEnd(text, 5);
        const snapshot = new StaticRange({
          startContainer: text, endContainer: text, startOffset: 3, endOffset: 5,
        });
        text.data = "abcd";
        equal([range.startOffset, range.endOffset, snapshot.startOffset, snapshot.endOffset], [0, 0, 3, 5]);
        range.setStart(text, 1);
        range.setEnd(text, 3);
        const copy = range.cloneRange();
        const parentRange = document.createRange();
        parentRange.selectNode(section);
        const strong = document.createElement("strong");
        root.insertBefore(strong, before);
        equal([parentRange.startOffset, parentRange.endOffset], [2, 3]);
        section.remove();
        equal([range.startContainer === root, range.startOffset, range.collapsed], [true, 2, true]);
        equal([copy.startContainer === root, copy.startOffset, copy.collapsed], [true, 2, true]);
        equal([parentRange.startOffset, parentRange.endOffset], [2, 2]);

        const inDetachedTree = document.createRange();
        inDetachedTree.selectNodeContents(text);
        before.append(section);
        equal(inDetachedTree.toString(), "abcd");
        before.remove();
        equal([inDetachedTree.startContainer === root, inDetachedTree.startOffset, inDetachedTree.collapsed], [true, 1, true]);
        root.append(before, section);
        const insertion = document.createRange();
        insertion.setStart(root, 2);
        insertion.collapse(true);
        insertion.insertNode(strong);
        equal([root.childNodes[1] === strong, insertion.startOffset, insertion.endOffset], [true, 1, 2]);
      } finally {
        root.remove();
      }
    } },
    { name: "DOM · Split and normalize keep ranges in the text they cover", run() {
      const root = document.createElement("p");
      const text = document.createTextNode("A🦊BCDEF");
      root.append(text);
      document.body.append(root);
      const selection = document.getSelection()!;
      try {
        const range = document.createRange();
        range.setStart(text, 3);
        range.setEnd(text, 7);
        selection.removeAllRanges();
        selection.addRange(range);
        const caret = document.createRange();
        caret.setStart(text, 4);
        caret.collapse(true);
        text.replaceData(3, 2, "bb");
        equal([caret.startOffset, selection.toString(), text.substringData(1, 2)], [3, "bbDE", "🦊"]);
        const gapAfter = document.createRange();
        gapAfter.selectNodeContents(root);
        gapAfter.collapse(false);
        const tail = text.splitText(5);
        equal([text.data, tail.data, range.endContainer === tail, range.endOffset, gapAfter.startOffset], ["A🦊bb", "DEF", true, 2, 2]);
        const gapBetween = document.createRange();
        gapBetween.setStart(root, 1);
        gapBetween.collapse(true);
        root.normalize();
        equal([root.childNodes.length, text.data, range.endContainer === text, range.endOffset, selection.toString()], [1, "A🦊bbDEF", true, 7, "bbDE"]);
        equal([gapBetween.startContainer === text, gapBetween.startOffset, gapAfter.startOffset], [true, 5, 1]);
        equal(range.getBoundingClientRect().width > 0, true);

        const detached = document.createTextNode("hello");
        caret.setStart(detached, 4);
        caret.collapse(true);
        equal(detached.splitText(2).data, "llo");
        equal([caret.startContainer === detached, caret.startOffset], [true, 2]);
        const comment = document.createComment("note");
        caret.setStart(comment, 3);
        caret.collapse(true);
        comment.insertData(1, "!");
        equal([comment.data, caret.startOffset], ["n!ote", 4]);
        caret.setStart(comment, 2);
        equal((caret.extractContents().firstChild as Comment).data, "ot");
        equal([comment.data, caret.startOffset], ["n!e", 2]);
      } finally {
        selection.removeAllRanges();
        root.remove();
      }
    } },
    { name: "Layout · Caret position follows aligned, wrapped, and scrolled text", run() {
      const scroller = document.createElement("div");
      scroller.style.cssText = "position:fixed;left:30px;top:85px;width:192px;height:116px;overflow:auto;z-index:20";
      scroller.innerHTML = '<div style="height:135px"></div><p style="width:160px;margin:0;font:18px/26px monospace;text-align:right;text-transform:uppercase">A🦊 straße alpha beta gamma delta</p><div style="height:145px"></div>';
      document.body.append(scroller);
      try {
        const text = scroller.querySelector("p")!.firstChild!;
        const range = document.createRange();
        const at = (offset: number) => {
          range.setStart(text, offset);
          range.collapse(true);
          return range.getBoundingClientRect();
        };
        const point = (rect: DOMRect) => document.caretPositionFromPoint(rect.x, rect.y + rect.height / 2);
        equal(point(at(3))?.offsetNode === text, false);
        scroller.scrollTo({ top: 125, behavior: "instant" });
        const offsets = [3, 9, 22];
        for (const offset of offsets) {
          const box = at(offset);
          const caret = point(box);
          equal(caret instanceof CaretPosition, true);
          equal(caret?.offsetNode === text, true);
          equal(caret?.offset, offset);
          equal(caret?.getClientRect()?.toJSON(), box.toJSON());
        }
        equal(document.caretPositionFromPoint(-1, 85), null);
        equal(document.caretPositionFromPoint(innerWidth + 1, 85), null);
        equal(document.implementation.createHTMLDocument().caretPositionFromPoint(30, 85), null);
        const box = at(3);
        const overlay = document.createElement("div");
        overlay.style.cssText = `position:fixed;left:${box.x - 5}px;top:${box.y}px;width:20px;height:24px;background:#234;z-index:21`;
        document.body.append(overlay);
        try {
          equal(point(box), null);
          overlay.style.pointerEvents = "none";
          equal(point(box)?.offsetNode === text, true);
        } finally {
          overlay.remove();
        }
        const caret = point(box)!;
        scroller.remove();
        equal(caret.getClientRect(), null);
      } finally {
        scroller.remove();
      }
    } },
    { name: "Layout · Caret position follows visual text order", run() {
      const paragraph = document.createElement("p");
      paragraph.style.cssText = "position:absolute;left:30px;top:85px;z-index:20;font:20px/28px monospace";
      paragraph.textContent = "hello שלום world";
      document.body.append(paragraph);
      try {
        const text = paragraph.firstChild!;
        const range = document.createRange();
        const locate = (offset: number) => {
          range.setStart(text, offset);
          range.collapse(true);
          return range.getBoundingClientRect();
        };
        const first = locate(7);
        const second = locate(8);
        if (!(first.x > second.x)) throw new Error(`Expected RTL caret x at offset 7 to exceed offset 8, received ${first.x} then ${second.x}`);
        for (const [offset, rect] of [[7, first], [8, second]] as const) {
          const caret = document.caretPositionFromPoint(rect.x, rect.y + rect.height / 2);
          equal([caret?.offsetNode === text, caret?.offset], [true, offset]);
        }
      } finally {
        paragraph.remove();
      }
    } },
    { name: "Layout · Caret position resolves native text controls", async run(signal) {
      const wrapper = document.createElement("div");
      wrapper.style.cssText = "position:absolute;left:30px;top:85px;z-index:20";
      const field = document.createElement("input");
      field.type = "password";
      field.value = "A🦊b";
      field.style.cssText = "width:160px;height:36px;font:18px monospace";
      wrapper.append(field);
      document.body.append(wrapper);
      try {
        const box = field.getBoundingClientRect();
        const y = box.y + box.height / 2;
        const start = document.caretPositionFromPoint(box.x + 2, y);
        const end = document.caretPositionFromPoint(box.right - 10, y);
        equal(start?.offsetNode === field && end?.offsetNode === field, true);
        equal([start?.offset, end?.offset], [0, 4]);
        const first = start!.getClientRect()!;
        const last = end!.getClientRect()!;
        equal(first.width === 0 && last.x > first.x && last.height > 0, true);
        wrapper.style.left = "50px";
        equal(Math.round(end!.getClientRect()!.x - last.x), 20);
        wrapper.style.transformOrigin = "0 0";
        wrapper.style.transform = "scale(2)";
        const scaled = end!.getClientRect()!;
        equal([Math.round(scaled.x - 50), Math.round(scaled.height)],
          [Math.round(2 * (last.x - 30)), Math.round(2 * last.height)]);
        const offset = document.caretPositionFromPoint(scaled.x, scaled.y + scaled.height / 2);
        equal([offset?.offsetNode === field, offset?.offset], [true, 4]);

        if (socket) {
          const bench = await Bench.connect(socket);
          try {
            const head = start!.getClientRect()!;
            for (const [expected, rect] of [[0, head], [4, scaled]] as const) {
              const reply = await bench.cmd({
                cmd: "input", acknowledge: true,
                input: { kind: "click", x: rect.x + 0.25, y: rect.y + rect.height / 2 },
              }, 500);
              equal(reply.injected, true);
              while (document.activeElement !== field || field.selectionStart !== expected) {
                await untilFrame(signal);
              }
            }
            const left = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "move", x: 2, y: 2 } }, 500);
            equal(left.injected, true);
          } finally {
            field.blur();
            bench.close();
          }
          await untilFrame(signal);
        }
      } finally {
        wrapper.remove();
      }
    } },
    { name: "Layout · Range follows wrapped and right-aligned text", run() {
      const paragraph = document.createElement("p");
      paragraph.style.cssText = "box-sizing:border-box;width:124px;padding:8px;border:3px solid;font-size:16px;line-height:24px;text-align:right;white-space:pre-wrap";
      paragraph.textContent = "Alpha beta gamma delta epsilon\nx";
      document.body.append(paragraph);
      try {
        const text = paragraph.firstChild!;
        const full = paragraph.getBoundingClientRect();
        const range = document.createRange();
        let invalidOffset = "";
        try { range.setStart(text, -1); } catch (error) { invalidOffset = (error as Error).name; }
        equal(invalidOffset, "IndexSizeError");
        range.setStart(text, 2);
        range.setEnd(text, text.textContent!.length);
        const lines = range.getClientRects();
        equal(lines.length >= 3, true);
        const last = lines[lines.length - 1];
        equal(lines.item(0) === lines[0] && lines.item(lines.length) === null, true);
        equal(last.left > full.left + 70 && last.right <= full.right - 10, true);
        equal(lines[0].top < last.top && lines[0].width < full.width, true);
        const bounds = range.getBoundingClientRect();
        const round = (value: number) => Math.round(value * 1000);
        equal([bounds.top, bounds.bottom, bounds.right].map(round),
          [lines[0].top, last.bottom, Math.max(...Array.from(lines, (line) => line.right))].map(round));
        range.collapse(false);
        const caret = range.getBoundingClientRect();
        equal([caret.width, caret.left, caret.top].map(round), [0, last.right, last.top].map(round));
        equal(caret.height > 0, true);
        paragraph.style.display = "none";
        equal(range.getClientRects().length, 0);
      } finally {
        paragraph.remove();
      }
    } },
    { name: "Layout · Text ranges and carets follow nested CSS transforms", run() {
      const panel = document.createElement("section");
      panel.style.cssText = "position:fixed;left:240px;top:90px;width:140px;transform-origin:0 0;z-index:20";
      panel.innerHTML = '<p style="margin:0;font:18px/26px monospace;transform-origin:0 0">Alpha beta gamma delta epsilon</p><div style="width:20px;height:18px"></div>';
      document.body.append(panel);
      try {
        const paragraph = panel.firstElementChild as HTMLElement;
        const text = paragraph.firstChild!;
        const range = document.createRange();
        range.setStart(text, 2);
        range.setEnd(text, 24);
        const lines = Array.from(range.getClientRects());
        equal(lines.length >= 2, true);
        const caret = document.createRange();
        caret.setStart(text, 9);
        caret.collapse(true);
        const mark = caret.getBoundingClientRect();
        const coords = (r: DOMRect) => [r.x, r.y, r.width, r.height].map(Math.round);
        const turn = (r: DOMRect) =>
          [240 - 2 * (r.bottom - 90), 90 + 2 * (r.left - 240), 2 * r.height, 2 * r.width].map(Math.round);

        panel.style.transform = "scale(2)";
        paragraph.style.transform = "rotate(90deg)";
        equal(Array.from(range.getClientRects(), coords), lines.map(turn));
        const actual = caret.getBoundingClientRect();
        equal(coords(actual), turn(mark));
        const picked = document.caretPositionFromPoint(actual.x + actual.width / 2, actual.y);
        equal([picked?.offsetNode === text, picked?.offset], [true, 9]);
        equal(coords(picked!.getClientRect()!), coords(actual));

        const box = panel.lastElementChild!;
        range.selectNode(box);
        equal(Array.from(range.getClientRects(), coords), [coords(box.getBoundingClientRect())]);
      } finally {
        panel.remove();
      }
    } },
    { name: "Layout · Range measures mixed-size inline text and selected elements", run() {
      const root = document.createElement("div");
      root.innerHTML = '<p style="width:250px;font-size:15px">One <span style="font-size:25px;background:#345">Mixed text</span> after</p><div style="width:80px;height:24px"></div>';
      document.body.append(root);
      try {
        const paragraph = root.querySelector("p")!;
        const text = root.querySelector("span")!.firstChild!;
        const range = document.createRange();
        range.setStart(text, 1);
        range.setEnd(text, 4);
        const rect = range.getBoundingClientRect();
        const outer = paragraph.getBoundingClientRect();
        equal(rect.left > outer.left && rect.width > 0 && rect.width < 85, true);
        const element = root.lastElementChild!;
        range.selectNode(element);
        const selected = range.getClientRects();
        equal(selected.length, 1);
        equal(selected[0].toJSON(), element.getBoundingClientRect().toJSON());
        element.remove();
        range.selectNodeContents(element);
        equal(range.getClientRects().length, 0);
      } finally {
        root.remove();
      }
    } },
    { name: "Layout · Range follows Unicode and visual text ordering", run() {
      const node = document.createElement("p");
      node.style.cssText = "font:20px monospace;text-transform:uppercase";
      document.body.append(node);
      try {
        node.textContent = "a🦊straße";
        const text = node.firstChild!;
        const range = document.createRange();
        const width = (start: number, end: number) => {
          range.setStart(text, start);
          range.setEnd(text, end);
          return range.getBoundingClientRect().width;
        };
        equal(width(1, 2) > 0 && width(1, 2) === width(1, 3), true);
        const letter = width(6, 7);
        equal(Math.abs(width(7, 8) - letter * 2) < 2, true);
        node.style.textTransform = "none";
        node.textContent = "hello שלום world";
        const bidi = node.firstChild!;
        range.selectNodeContents(bidi);
        const whole = range.getBoundingClientRect();
        range.setStart(bidi, 7);
        range.setEnd(bidi, 9);
        const part = range.getBoundingClientRect();
        equal([part.width > 0, part.width < whole.width, part.left > whole.left], [true, true, true]);
      } finally {
        node.remove();
      }
    } },
    { name: "Layout · Range reads the latest native scroll and text edits", run() {
      const scroller = document.createElement("div");
      scroller.style.cssText = "height:72px;overflow:auto";
      scroller.innerHTML = '<div style="height:85px"></div><p style="font:18px monospace;margin:0">before</p><div style="height:140px"></div>';
      document.body.append(scroller);
      try {
        const text = scroller.querySelector("p")!.firstChild as Text;
        const range = document.createRange();
        range.selectNodeContents(text);
        const before = range.getBoundingClientRect();
        scroller.scrollTo({ top: 55, behavior: "instant" });
        const scrolled = range.getBoundingClientRect();
        equal([Math.round(before.top - scrolled.top), scrolled.width], [55, before.width]);
        text.data = "short";
        range.selectNodeContents(text);
        equal(range.getBoundingClientRect().width < before.width, true);
      } finally {
        scroller.remove();
      }
    } },
    { name: "Layout · Range locates text on a culled list row", async run(signal) {
      const scroller = document.createElement("div");
      scroller.style.cssText = "height:66px;overflow:auto;line-height:22px";
      scroller.innerHTML = "<div style='height:22px'>Diff row</div>".repeat(80);
      document.body.append(scroller);
      try {
        const view = scroller.getBoundingClientRect();
        await untilFrame(signal);
        const text = scroller.children[70].firstChild!;
        const range = document.createRange();
        range.selectNodeContents(text);
        const far = range.getBoundingClientRect();
        equal(far.width > 0 && far.top > view.bottom, true);
        scroller.scrollTo({ top: 70 * 22, behavior: "instant" });
        const near = range.getBoundingClientRect();
        equal([Math.round(far.top - near.top), near.width], [70 * 22, far.width]);
        equal(near.top >= view.top && near.bottom <= view.bottom, true);
      } finally {
        scroller.remove();
      }
    } },
    { name: "DOM · Name lookup uses literal values and stays live", run() {
      const root = document.createElement("div");
      const first = document.createElement("input");
      const second = document.createElement("input");
      const name = 'filter:"name"\\native';
      first.name = name;
      second.name = "different";
      root.append(first, second);
      document.body.append(root);
      try {
        const matches = document.getElementsByName(name);
        equal(matches.length, 1);
        equal(matches[0] === first, true);
        second.name = name;
        equal(matches.length, 2);
        equal([...matches.values()].at(-1) === second, true);
        first.remove();
        equal(matches.item(0) === second, true);
        equal(matches.item(1) === null, true);
      } finally {
        root.remove();
      }
    } },
    { name: "DOM · Enumerate and remove attributes", run() {
      const ticket = document.createElement("article");
      requireMethod(ticket, "getAttributeNames", "Element.getAttributeNames");
      requireMethod(ticket, "hasAttributes", "Element.hasAttributes");
      equal(ticket.hasAttributes(), false);
      ticket.setAttribute("data-state", "open");
      ticket.className = "ticket";
      ticket.toggleAttribute("hidden", true);
      equal(ticket.getAttributeNames().sort(), ["class", "data-state", "hidden"]);
      ticket.removeAttribute("data-state");
      equal(ticket.getAttributeNames().sort(), ["class", "hidden"]);
      ticket.style.width = "20px";
      equal(ticket.getAttributeNames().includes("style"), true);
      equal(ticket.getAttribute("style")?.includes("20px"), true);
    } },
    { name: "DOM · Class tokens stay live and preserve order", run() {
      const item = document.createElement("div");
      item.className = "  alpha  beta gamma ";
      const classes = item.classList;
      equal(classes instanceof DOMTokenList, true);
      equal(classes.value, item.className);
      equal(classes[1], "beta");
      equal(classes.replace("beta", "delta"), true);
      equal([...classes], ["alpha", "delta", "gamma"]);
      equal(classes.replace("alpha", "gamma"), true);
      equal([...classes], ["gamma", "delta"]);
      classes.value = "star\u00a0ship ready";
      equal([...classes.entries()], [[0, "star\u00a0ship"], [1, "ready"]]);
      equal(item.matches(".star\u00a0ship"), true);
      let exception = "";
      try { classes.add("new", "two words"); } catch (error) {
        exception = (error as Error).name;
      }
      equal(exception, "InvalidCharacterError");
      equal(item.getAttribute("class"), "star\u00a0ship ready");
      equal(classes.contains("new"), false);
    } },
    { name: "DOM · Filter and traverse text nodes", run() {
      const note = document.createElement("p");
      note.append("A");
      const marked = document.createElement("mark");
      marked.append("B");
      note.append(marked, document.createComment("editor anchor"), "C");
      const mask = NodeFilter.SHOW_TEXT;
      equal(mask, 4);
      const seen: number[] = [];
      const walker = document.createTreeWalker(note, mask, {
        acceptNode(node) {
          seen.push(node.nodeType);
          return node.textContent === "B" ? NodeFilter.FILTER_SKIP : NodeFilter.FILTER_ACCEPT;
        },
      });
      equal(walker.nextNode()?.textContent, "A");
      note.append("D");
      equal(walker.nextNode()?.textContent, "C");
      equal(walker.nextNode()?.textContent, "D");
      equal(walker.nextNode(), null);
      equal(walker.currentNode.textContent, "D");
      equal(seen, [3, 3, 3, 3]);
      equal(document.createTreeWalker(note, NodeFilter.SHOW_COMMENT).nextNode()?.nodeValue, "editor anchor");
    } },
    { name: "DOM · TreeWalker navigation through skipped nodes", run() {
      const root = document.createElement("article");
      root.innerHTML = '<section><p id="first">One</p><aside><p id="rejected">Two</p></aside></section><p id="last">Three</p>';
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT, (node) => {
        if ((node as Element).matches("aside")) return NodeFilter.FILTER_REJECT;
        return (node as Element).matches("p") ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
      });
      requireMethod(walker, "firstChild", "TreeWalker.firstChild");
      requireMethod(walker, "previousNode", "TreeWalker.previousNode");
      equal((walker.firstChild() as Element)?.id, "first");
      equal((walker.nextSibling() as Element)?.id, "last");
      equal((walker.previousNode() as Element)?.id, "first");
      equal(walker.parentNode(), null);
      equal((walker.currentNode as Element).id, "first");
      walker.currentNode = root;
      equal((walker.lastChild() as Element)?.id, "last");
      equal((walker.previousSibling() as Element)?.id, "first");
    } },
    { name: "DOM · Mutation observer delivery", async run() {
      const note = document.createElement("aside");
      const records: string[] = [];
      const observer = new MutationObserver((events) => records.push(...events.map((e) => e.type)));
      observer.observe(note, { childList: true, attributes: true });
      try {
        note.append(document.createElement("mark"));
        note.setAttribute("data-state", "open");
        await Promise.resolve();
        equal(records, ["childList", "attributes"]);
      } finally {
        observer.disconnect();
      }
    } },
    { name: "Events · Click capture and bubbling", run() {
      const order: string[] = [];
      const capture = () => order.push("capture");
      const bubble = () => order.push("bubble");
      const target = () => order.push("target");
      document.addEventListener("click", capture, true);
      document.addEventListener("click", bubble);
      filter.addEventListener("click", target);
      try {
        filter.click();
        equal(order, ["capture", "target", "bubble"]);
      } finally {
        document.removeEventListener("click", capture, true);
        document.removeEventListener("click", bubble);
        filter.removeEventListener("click", target);
      }
    } },
    { name: "Layout · Detect the button at a point", run() {
      const rect = hitTarget.getBoundingClientRect();
      equal(rect.width > 0 && rect.height > 0, true);
      equal(hitTarget.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2)), true);
    } },
    { name: "Layout · Offset geometry uses the positioned ancestor's padding edge", async run(signal) {
      const style = document.createElement("style");
      style.textContent = ".compat-offset-parent { position: relative; overflow: auto; width: 220px; height: 65px; border: 4px solid; padding: 7px; } .compat-offset-hidden { display: none; }";
      document.head.appendChild(style);
      const outer = document.createElement("section");
      outer.className = "compat-offset-parent";
      outer.innerHTML = '<div style="padding: 8px"><div style="height: 100px"></div><button type="button">Measure</button></div>';
      document.body.append(outer);
      try {
        const button = outer.querySelector("button")!;
        const inner = button.getBoundingClientRect();
        const box = outer.getBoundingClientRect();
        equal(button.offsetParent === outer, true);
        equal(button.offsetTop, Math.round(inner.top - box.top - outer.clientTop));
        equal(button.offsetLeft, Math.round(inner.left - box.left - outer.clientLeft));
        const original = [button.offsetTop, button.offsetLeft];
        outer.scrollTop = 20;
        while (button.getBoundingClientRect().top >= inner.top) await untilFrame(signal);
        equal([button.offsetTop, button.offsetLeft], original);
        outer.classList.add("compat-offset-hidden");
        equal(getComputedStyle(outer).display, "none");
        equal(button.offsetParent === null, true);
        equal([button.offsetTop, button.offsetLeft], [0, 0]);
        outer.className = "";
        equal(button.offsetParent === document.body, true);
      } finally {
        outer.remove();
        style.remove();
      }
    } },
    { name: "Layout · Fixed offsets detect transformed containing blocks", run() {
      const outer = document.createElement("section");
      outer.innerHTML = '<button type="button" style="position: fixed; left: 19px; top: 17px">Fixed</button>';
      document.body.append(outer);
      try {
        const button = outer.querySelector("button")!;
        equal(button.offsetParent === null, true);
        equal([button.offsetLeft, button.offsetTop], [19, 17]);
        outer.style.transform = "translateX(10px)";
        equal(button.offsetParent === outer, true);
        equal([button.offsetLeft, button.offsetTop], [19, 17]);
        equal(document.body.offsetParent === null, true);
        equal(document.documentElement.offsetParent === null, true);
      } finally {
        outer.remove();
      }
    } },
    { name: "Layout · Client rectangles follow native CSS transforms", async run(signal) {
      const panel = document.createElement("div");
      panel.style.cssText = "position:fixed;left:40px;top:90px;width:160px;height:110px;overflow:auto;transform-origin:0 0;z-index:30";
      panel.innerHTML = '<div style="height:240px"></div><div style="position:absolute;left:10px;top:16px;width:40px;height:20px;transform-origin:0 0"></div>';
      const box = panel.lastElementChild as HTMLElement;
      const sizes: number[][] = [];
      const observer = new ResizeObserver(([entry]) => {
        const size = entry.borderBoxSize[0];
        sizes.push([size.inlineSize, size.blockSize]);
      });
      let observed: IntersectionObserverEntry | undefined;
      const intersection = new IntersectionObserver(([entry]) => { observed = entry; }, { root: panel });
      const coords = (rect: DOMRect) => [rect.x, rect.y, rect.width, rect.height].map(Math.round);
      document.body.append(panel);
      try {
        observer.observe(box, { box: "border-box" });
        equal(coords(box.getBoundingClientRect()), [50, 106, 40, 20]);
        while (!sizes.length) await untilFrame(signal);
        panel.style.transform = "translate(45px, 15px) scale(2)";
        box.style.transform = "translateX(7px)";
        equal(coords(box.getBoundingClientRect()), [119, 137, 80, 40]);
        equal(coords(box.getClientRects().item(0)!), [119, 137, 80, 40]);
        equal(document.elementFromPoint(129, 147) === box, true);
        equal([box.offsetWidth, box.clientWidth, box.offsetHeight, box.clientHeight], [40, 40, 20, 20]);
        intersection.observe(box);
        while (!observed) await untilFrame(signal);
        equal(observed.isIntersecting, true);
        equal(coords(observed.rootBounds!), [85, 105, 320, 220]);
        equal(coords(observed.boundingClientRect), [119, 137, 80, 40]);

        box.style.transform = "translateX(7px) rotate(90deg)";
        equal(coords(box.getBoundingClientRect()), [79, 137, 40, 80]);
        equal(document.elementFromPoint(89, 147) === box, true);
        panel.scrollTop = 12;
        while (Math.round(box.getBoundingClientRect().top) === 137) await untilFrame(signal);
        equal(coords(box.getBoundingClientRect()), [79, 113, 40, 80]);
        equal(sizes, [[40, 20]]);

        box.style.transform = "";
        panel.style.transform = "";
        equal(coords(box.getBoundingClientRect()), [50, 94, 40, 20]);
      } finally {
        observer.disconnect();
        intersection.disconnect();
        panel.remove();
      }
    } },
    ...(socket ? [{ name: "Layout · A transformed SVG shape matches native paint and pointer input", async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const png = join(captureDir(socket), "compat-transformed-svg.png");
      const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
      svg.setAttribute("viewBox", "0 0 80 60");
      svg.style.cssText = "position:fixed;left:290px;top:70px;width:80px;height:60px;transform:scale(2);transform-origin:0 0;z-index:30";
      svg.innerHTML = '<rect x="12" y="7" width="20" height="10" fill="#2354b8"/>';
      const shape = svg.firstElementChild!;
      let target: EventTarget | null = null;
      svg.addEventListener("click", (event) => { target = event.target; });
      document.body.append(svg);
      try {
        const box = shape.getBoundingClientRect();
        equal([box.x, box.y, box.width, box.height].map(Math.round), [314, 84, 40, 20]);
        const x = Math.round(box.x + box.width / 2);
        const y = Math.round(box.y + box.height / 2);
        await untilFrame(signal);
        await expectPixel(bench, png, x, y, [35, 84, 184, 255]);
        const input = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "click", x, y } }, 500);
        if (input.injected !== true) throw new Error(String(input.error ?? "Native pointer click was not injected"));
        while (!target) await untilFrame(signal);
        equal(target === shape, true);

        const move = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "move", x: 2, y: 2 } }, 500);
        equal(move.injected, true);
        await untilFrame(signal);
        svg.style.backgroundColor = "#118a5d";
        svg.style.transform = "rotate(90deg)";
        const turned = shape.getBoundingClientRect();
        equal([turned.x, turned.y, turned.width, turned.height].map(Math.round), [273, 82, 10, 20]);
        await expectPixel(bench, png, 240, 145, [17, 138, 93, 255]);
      } finally {
        bench.close();
        await unlink(png).catch(() => {});
        svg.remove();
      }
    } }] : []),
    ...(socket ? [{ name: "DOM · Native pointer events target painted images", async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const panel = document.createElement("div");
      panel.id = "compat-image-panel";
      panel.style.cssText = "position:fixed;left:26px;top:84px;width:176px;height:84px;z-index:30";
      const observed = document.createElement("img");
      const passive = document.createElement("img");
      const events = ["mousemove", "mousedown", "mouseup", "click"];
      const received: string[][] = [];
      for (const [index, image] of [observed, passive].entries()) {
        image.id = index === 0 ? "compat-observed-image" : "compat-passive-image";
        image.src = transparentImage;
        image.style.cssText = `position:absolute;left:${index * 80}px;top:0;width:70px;height:60px`;
        panel.append(image);
      }
      for (const element of [observed, panel]) {
        for (const type of events) {
          element.addEventListener(type, event => {
            received.push([type, element.id, (event.target as HTMLElement).id]);
          });
        }
      }
      document.body.append(panel);
      try {
        const click = async (x: number, target: HTMLElement) => {
          const y = 100;
          equal(document.elementFromPoint(x, y) === target, true);
          received.length = 0;
          const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "click", x, y } }, 700);
          equal(reply.injected, true);
          while (!received.some(([type]) => type === "click")) await untilFrame(signal);
          const rows = target === observed ? [observed, panel] : [panel];
          equal(received, events.flatMap(type => rows.map(element => [type, element.id, target.id])));
        };
        await click(40, observed);
        await click(120, passive);
        observed.style.pointerEvents = "none";
        await click(40, panel);
        observed.style.pointerEvents = "";
        equal(document.elementFromPoint(40, 100) === observed, true);
        received.length = 0;
        const drag = { kind: "drag", x: 40, y: 100, dx: 80, dy: 0 };
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: drag }, 700);
        equal(reply.injected, true);
        while (!received.some(([type]) => type === "click")) await untilFrame(signal);
        equal(received.filter(([type]) => type !== "mousemove"), [
          ["mousedown", observed.id, observed.id],
          ["mousedown", panel.id, observed.id],
          ["mouseup", panel.id, passive.id],
          ["click", panel.id, panel.id],
        ]);
      } finally {
        bench.close();
        panel.remove();
      }
    } }] : []),
    { name: "DOM · Labels resolve controls in their own tree", run() {
      const subtree = document.createElement("div");
      const label = document.createElement("label");
      const nested = document.createElement("select");
      const hidden = document.createElement("input");
      hidden.type = "hidden";
      label.append(hidden, nested);
      const external = document.createElement("input");
      external.id = "compat:label.control";
      equal(label.htmlFor, "");
      equal(label.control === nested, true);
      subtree.append(label, external);
      label.htmlFor = external.id;
      equal(label.getAttribute("for"), external.id);
      equal(label.control === external, true);
      const duplicate = document.createElement("span");
      duplicate.id = external.id;
      subtree.prepend(duplicate);
      equal(label.control, null);
      duplicate.remove();
      label.setAttribute("for", "missing");
      equal(label.htmlFor, "missing");
      equal(label.control, null);
      label.htmlFor = "";
      equal(label.control, null);
      label.removeAttribute("for");
      equal(label.control === nested, true);
    } },
    ...(socket ? [{ name: "DOM · Native mouse buttons and click counts", timeoutMs: 5000, async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const label = document.createElement("label");
      const checkbox = document.createElement("input");
      const image = document.createElement("img");
      checkbox.id = "compat-mouse-checkbox";
      label.htmlFor = checkbox.id;
      checkbox.type = "checkbox";
      checkbox.style.display = "none";
      label.style.cssText = "position:fixed;left:26px;top:84px;width:70px;height:60px;z-index:30";
      image.src = transparentImage;
      image.style.cssText = "position:absolute;inset:0;width:100%;height:100%";
      label.append(image);
      document.body.append(label, checkbox);
      const received: [string, boolean, number, number, number][] = [];
      for (const type of ["mousedown", "mouseup", "click", "dblclick", "contextmenu", "auxclick"] as const) {
        label.addEventListener(type, e => received.push([type, e.target === image, e.button, e.buttons, e.detail]));
      }
      try {
        equal(document.elementFromPoint(40, 100) === image, true);
        const click = async (button: "left" | "right" | "middle", clickCount: number) => {
          received.length = 0;
          const input = { kind: "click", x: 40, y: 100, button, clickCount };
          const reply = await bench.cmd({ cmd: "input", acknowledge: true, input }, 700);
          equal(reply.injected, true);
          await untilFrame(signal);
          await untilFrame(signal);
          return { events: received.slice(), checked: checkbox.checked };
        };
        const secondary = await click("right", 1);
        const middle = await click("middle", 1);
        const primary = await click("left", 1);
        const double = await click("left", 2);
        const actual = { secondary, middle, primary, double };
        const expected = {
          secondary: { checked: false, events: [
            ["mousedown", true, 2, 2, 1], ["contextmenu", true, 2, 2, 0],
            ["mouseup", true, 2, 0, 1], ["auxclick", true, 2, 0, 1],
          ] },
          middle: { checked: false, events: [
            ["mousedown", true, 1, 4, 1], ["mouseup", true, 1, 0, 1], ["auxclick", true, 1, 0, 1],
          ] },
          primary: { checked: true, events: [
            ["mousedown", true, 0, 1, 1], ["mouseup", true, 0, 0, 1], ["click", true, 0, 0, 1],
          ] },
          double: { checked: false, events: [
            ["mousedown", true, 0, 1, 2], ["mouseup", true, 0, 0, 2], ["click", true, 0, 0, 2],
            ["dblclick", true, 0, 0, 2],
          ] },
        };
        if (!Bun.deepEquals(actual, expected, true)) {
          throw new Error(`Expected ${JSON.stringify(expected)}, received ${JSON.stringify(actual)}`);
        }
      } finally {
        bench.close();
        label.remove();
        checkbox.remove();
      }
    } }] : []),
    ...(socket ? [{ name: "DOM · Native mouse releases and overlapping presses", timeoutMs: 5000, async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const target = document.createElement("button");
      target.type = "button";
      target.style.cssText = "position:fixed;left:26px;top:84px;width:70px;height:60px;z-index:30";
      document.body.append(target);
      const received: [string, number, number][] = [];
      for (const type of ["mousedown", "mouseup", "pointerdown", "pointermove", "pointerup", "click", "dblclick", "auxclick"] as const) {
        target.addEventListener(type, e => received.push([e.type, e.button, e.buttons]));
      }
      try {
        equal(document.elementFromPoint(40, 100) === target, true);
        const inject = async (kind: string, button?: "left" | "middle", clickCount?: number) => {
          const input = { kind, x: 40, y: 100, button, clickCount };
          const reply = await bench.cmd({ cmd: "input", acknowledge: true, input }, 700);
          equal(reply.injected, true);
        };
        const record = async () => {
          await untilFrame(signal);
          await untilFrame(signal);
          return received.splice(0);
        };
        await inject("click");
        await record();
        await inject("mouseup");
        const unpaired = await record();
        await inject("mousedown");
        await inject("move");
        await inject("mouseup");
        const releasedOutside = await record();
        await inject("move", "left");
        await inject("mouseup");
        const pressedOnEntry = await record();
        await inject("mousedown", "left", 2);
        await inject("mousedown", "middle");
        await inject("mouseup", "middle");
        await inject("move", "left");
        await inject("mouseup", "left", 2);
        const chord = await record();
        await inject("mousedown", "middle");
        await inject("mousedown");
        await inject("mouseup");
        await inject("mouseup", "middle");
        const reversed = await record();
        const actual = { unpaired, releasedOutside, pressedOnEntry, chord, reversed };
        const expected = {
          unpaired: [["mouseup", 0, 0]],
          releasedOutside: [["pointerdown", 0, 1], ["mousedown", 0, 1], ["pointermove", -1, 0], ["mouseup", 0, 0]],
          pressedOnEntry: [["pointermove", -1, 1], ["pointerup", 0, 0], ["mouseup", 0, 0]],
          chord: [
            ["pointerdown", 0, 1], ["mousedown", 0, 1],
            ["pointermove", 1, 5], ["mousedown", 1, 5],
            ["pointermove", 1, 1], ["mouseup", 1, 1], ["auxclick", 1, 1],
            ["pointermove", -1, 1], ["pointerup", 0, 0], ["mouseup", 0, 0], ["click", 0, 0], ["dblclick", 0, 0],
          ],
          reversed: [
            ["pointerdown", 1, 4], ["mousedown", 1, 4],
            ["pointermove", 0, 5], ["mousedown", 0, 5],
            ["pointermove", 0, 4], ["mouseup", 0, 4], ["click", 0, 4],
            ["pointerup", 1, 0], ["mouseup", 1, 0], ["auxclick", 1, 0],
          ],
        };
        if (!Bun.deepEquals(actual, expected, true)) {
          throw new Error(`Expected ${JSON.stringify(expected)}, received ${JSON.stringify(actual)}`);
        }
      } finally {
        bench.close();
        target.remove();
      }
    } }] : []),
    ...(socket ? [{ name: "DOM · Native pointer capture lifecycle", timeoutMs: 5000, async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const target = document.createElement("button");
      target.type = "button";
      target.style.cssText = "position:fixed;left:26px;top:84px;width:70px;height:60px;z-index:30";
      document.body.append(target);
      const received: [string, number, number][] = [];
      const record = (event: PointerEvent) => received.push([event.type === "gotpointercapture" ? "got" : event.type === "lostpointercapture" ? "lost" : event.type, event.button, event.buttons] as [string, number, number]);
      target.addEventListener("pointerdown", event => {
        record(event);
        target.setPointerCapture(event.pointerId);
      });
      target.addEventListener("pointerup", record);
      target.addEventListener("gotpointercapture", record);
      target.addEventListener("lostpointercapture", record);
      try {
        equal(document.elementFromPoint(40, 100) === target, true);
        const inject = async (kind: string, x = 40, y = 100, button?: "left" | "middle" | "right") => {
          const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind, x, y, button } }, 700);
          equal(reply.injected, true);
          await untilFrame(signal);
          await untilFrame(signal);
        };
        // An earlier native-input probe can time out with a button still down; release the
        // mouse outside this target before expecting a clean lifecycle sequence.
        for (const button of ["left", "middle", "right"] as const) {
          const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "mouseup", x: 12, y: 12, button } }, 700);
          equal(reply.injected, true);
        }
        await untilFrame(signal);
        received.splice(0);
        await inject("mousedown");
        equal(target.hasPointerCapture(1), true);
        await inject("mouseup", 150, 180);
        equal(target.hasPointerCapture(1), false);
        const implicit = received.splice(0);

        await inject("mousedown");
        equal(target.hasPointerCapture(1), true);
        await inject("leave");
        await inject("move", 12, 12);
        equal(target.hasPointerCapture(1), false);
        const outside = received.splice(0);

        await inject("mousedown");
        equal(target.hasPointerCapture(1), true);
        await inject("move", 40, 100, "left");
        target.releasePointerCapture(1);
        equal(target.hasPointerCapture(1), false);
        await inject("mouseup");
        const explicit = received.splice(0);

        await inject("mousedown");
        equal(target.hasPointerCapture(1), true);
        await inject("move", 40, 100, "left");
        let lostAtDocument = false;
        document.addEventListener("lostpointercapture", event => {
          lostAtDocument = event.target === document;
          record(event as PointerEvent);
        }, { once: true });
        target.remove();
        equal(target.hasPointerCapture(1), false);
        const beforeRemovalLoss = received.splice(0);
        equal(lostAtDocument, false);
        await inject("move", 40, 100, "left");
        equal(lostAtDocument, true);
        const removed = received.splice(0);
        await inject("mouseup");
        const actual = { implicit, outside, explicit, beforeRemovalLoss, removed };
        const expected = {
          implicit: [["pointerdown", 0, 1], ["got", 0, 0], ["pointerup", 0, 0], ["lost", 0, 0]],
          outside: [["pointerdown", 0, 1], ["got", 0, 0], ["lost", 0, 0]],
          explicit: [["pointerdown", 0, 1], ["got", 0, 1], ["lost", 0, 0], ["pointerup", 0, 0]],
          beforeRemovalLoss: [["pointerdown", 0, 1], ["got", 0, 1]],
          removed: [["lost", 0, 1]],
        };
        if (!Bun.deepEquals(actual, expected, true)) {
          throw new Error(`Expected ${JSON.stringify(expected)}, received ${JSON.stringify(actual)}`);
        }
      } finally {
        bench.close();
        target.remove();
      }
    } }] : []),
    ...(socket ? [{ name: "DOM · Native pointer capture validation and click", timeoutMs: 5000, async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const parent = document.createElement("div");
      parent.id = "capture-parent";
      parent.style.cssText = "position:fixed;left:26px;top:84px;width:100px;height:90px;z-index:30";
      const target = document.createElement("button");
      target.id = "capture-target";
      target.type = "button";
      target.style.cssText = "position:absolute;left:10px;top:10px;width:40px;height:40px";
      const other = document.createElement("button");
      other.id = "capture-other";
      other.type = "button";
      other.style.cssText = "position:fixed;left:150px;top:84px;width:30px;height:30px;z-index:30";
      parent.append(target);
      document.body.append(parent, other);
      const received: [string, string][] = [];
      const label = (node: EventTarget | null) => node === parent ? "parent" : node === target ? "target" : node === document ? "document" : "other";
      const record = (event: Event) => {
        if (event.target === event.currentTarget) received.push([event.type, label(event.target)]);
      };
      const types = ["pointerdown", "mousedown", "pointerout", "pointerover", "gotpointercapture", "pointermove", "mousemove", "pointerup", "mouseup", "lostpointercapture", "click", "dblclick"] as const;
      for (const node of [parent, target, other]) for (const type of types) node.addEventListener(type, record);
      let mode = "";
      const errors: Record<string, string> = {};
      const attempt = (key: string, fn: () => void) => {
        try {
          fn();
          errors[key] = "no throw";
        } catch (error) {
          errors[key] = error instanceof Error ? error.name : String(error);
        }
      };
      const detached = document.createElement("button");
      target.addEventListener("pointerdown", event => {
        if (mode === "validation") {
          attempt("disconnectedSet", () => detached.setPointerCapture(event.pointerId));
          attempt("invalidSet", () => target.setPointerCapture(-39548));
          attempt("invalidRelease", () => target.releasePointerCapture(-39548));
          attempt("uncapturedRelease", () => other.releasePointerCapture(event.pointerId));
          attempt("disconnectedRelease", () => detached.releasePointerCapture(event.pointerId));
          attempt("missingSet", () => (target as unknown as { setPointerCapture(): void }).setPointerCapture());
          attempt("missingRelease", () => (target as unknown as { releasePointerCapture(): void }).releasePointerCapture());
          attempt("missingHas", () => (target as unknown as { hasPointerCapture(): void }).hasPointerCapture());
        } else if (mode === "click") {
          parent.setPointerCapture(event.pointerId);
        }
      });
      parent.addEventListener("pointerup", event => parent.releasePointerCapture(event.pointerId));
      try {
        equal(document.elementFromPoint(56, 114) === target, true);
        const inject = async (kind: string, x = 56, y = 114, button?: "left" | "middle" | "right", clickCount?: number) => {
          let reply: { injected?: boolean; diagnostics?: unknown };
          try {
            reply = await bench.cmd({ cmd: "input", acknowledge: true, diagnostics: true, input: { kind, x, y, button, clickCount } }, 700) as { injected?: boolean; diagnostics?: unknown };
          } catch (error) {
            throw new Error(`input ${kind} at ${x},${y}: ${error instanceof Error ? error.message : String(error)}`);
          }
          equal(reply.injected, true);
          await untilFrame(signal);
          await untilFrame(signal);
          return reply;
        };
        for (const button of ["left", "middle", "right"] as const) {
          const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "mouseup", x: 12, y: 12, button } }, 700);
          equal(reply.injected, true);
        }
        mode = "validation";
        await inject("click");
        const expectedErrors = {
          disconnectedSet: "InvalidStateError",
          invalidSet: "NotFoundError",
          invalidRelease: "NotFoundError",
          uncapturedRelease: "no throw",
          disconnectedRelease: "no throw",
          missingSet: "TypeError",
          missingRelease: "TypeError",
          missingHas: "TypeError",
        };
        if (!Bun.deepEquals(errors, expectedErrors, true)) {
          throw new Error(`Expected ${JSON.stringify(expectedErrors)}, received ${JSON.stringify(errors)}`);
        }

        mode = "inactive";
        target.setPointerCapture(1);
        received.splice(0);
        await inject("move", 56, 114);
        equal(target.hasPointerCapture(1), false);
        equal(received.filter(([type]) => type === "gotpointercapture"), []);

        mode = "click";
        received.splice(0);
        await inject("click");
        const actual = received.splice(0);
        actual.splice(0, Math.max(0, actual.findIndex(([type, node]) => type === "pointerdown" && node === "target")));
        const expected = [
          ["pointerdown", "target"],
          ["mousedown", "target"],
          ["pointerout", "target"],
          ["pointerover", "parent"],
          ["gotpointercapture", "parent"],
          ["pointerup", "parent"],
          ["mouseup", "parent"],
          ["lostpointercapture", "parent"],
          ["click", "parent"],
          ["pointerout", "parent"],
          ["pointerover", "target"],
        ];
        if (!Bun.deepEquals(actual, expected, true)) {
          throw new Error(`Expected ${JSON.stringify(expected)}, received ${JSON.stringify(actual)}`);
        }

        received.splice(0);
        await inject("mousedown", 56, 114);
        await inject("move", 165, 99, "left");
        const releaseState = await inject("mouseup", 165, 99);
        const dragged = received.splice(0);
        dragged.splice(0, Math.max(0, dragged.findIndex(([type, node]) => type === "pointerdown" && node === "target")));
        const expectedDrag = [
          ["pointerdown", "target"],
          ["mousedown", "target"],
          ["pointerout", "target"],
          ["pointerover", "parent"],
          ["gotpointercapture", "parent"],
          ["pointermove", "parent"],
          ["mousemove", "parent"],
          ["pointerup", "parent"],
          ["mouseup", "parent"],
          ["lostpointercapture", "parent"],
          ["click", "parent"],
          ["pointerout", "parent"],
          ["pointerover", "other"],
        ];
        if (!Bun.deepEquals(dragged, expectedDrag, true)) {
          throw new Error(`Expected ${JSON.stringify(expectedDrag)}, received ${JSON.stringify(dragged)}; state ${JSON.stringify(releaseState.diagnostics)}`);
        }

        received.splice(0);
        await inject("click", 56, 114, "left", 2);
        const double = received.splice(0);
        double.splice(0, Math.max(0, double.findIndex(([type, node]) => type === "pointerdown" && node === "target")));
        const expectedDouble = [
          ["pointerdown", "target"],
          ["mousedown", "target"],
          ["pointerout", "target"],
          ["pointerover", "parent"],
          ["gotpointercapture", "parent"],
          ["pointerup", "parent"],
          ["mouseup", "parent"],
          ["lostpointercapture", "parent"],
          ["click", "parent"],
          ["dblclick", "parent"],
          ["pointerout", "parent"],
          ["pointerover", "target"],
        ];
        if (!Bun.deepEquals(double, expectedDouble, true)) {
          throw new Error(`Expected ${JSON.stringify(expectedDouble)}, received ${JSON.stringify(double)}`);
        }
      } finally {
        bench.close();
        for (const node of [parent, target, other]) for (const type of types) node.removeEventListener(type, record);
        parent.remove();
        other.remove();
      }
    } }] : []),
    ...(socket ? [{ name: "DOM · Native keyboard opens context menus at the focused element", async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const button = document.createElement("button");
      button.style.cssText = "position:fixed;left:26px;top:84px;width:70px;height:60px;z-index:30";
      const field = document.createElement("input");
      field.style.cssText = "position:fixed;left:120px;top:84px;width:70px;height:26px;z-index:30";
      document.body.append(button, field);
      const keys: string[] = [];
      const menus: [boolean, number, number, number][] = [];
      button.addEventListener("keydown", event => {
        keys.push(event.key);
        if (keys.length === 5) event.preventDefault();
      });
      button.addEventListener("contextmenu", event => {
        menus.push([event.target === button, event.clientX, event.clientY, event.buttons]);
      });
      try {
        const { left, bottom } = button.getBoundingClientRect();
        button.focus();
        equal(document.activeElement === button, true);
        await untilFrame(signal);
        const key = async (text: string, shift = false) => {
          const input = { kind: "key", text, modifiers: { shift } };
          const reply = await bench.cmd({ cmd: "input", acknowledge: true, input }, 700);
          equal(reply.injected, true);
        };
        await key("f3");
        await key("f10");
        await key("f10", true);
        await key("menu");
        await key("f10", true);
        await untilFrame(signal);
        await untilFrame(signal);
        equal(keys, ["F3", "F10", "F10", "ContextMenu", "F10"]);
        equal(menus, [[true, left, bottom, 0], [true, left, bottom, 0]]);
        const fieldMenus: EventTarget[] = [];
        field.addEventListener("contextmenu", event => {
          if (event.target) fieldMenus.push(event.target);
        });
        field.focus();
        equal(document.activeElement === field, true);
        await untilFrame(signal);
        await key("menu");
        await untilFrame(signal);
        await untilFrame(signal);
        equal(fieldMenus.length, 1);
        equal(fieldMenus[0] === field, true);
      } finally {
        button.remove();
        field.remove();
        bench.close();
      }
    } }] : []),
    { name: "Layout · Hit testing excludes the edge outside the viewport", run() {
      equal(document.elementFromPoint(innerWidth, 1) === null, true);
      equal(document.elementFromPoint(1, innerHeight) === null, true);
    } },
    { name: "Layout · EXIF orientation transposes a JPEG's natural size", async run(signal) {
      const image = document.createElement("img");
      image.src = "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/4QAiRXhpZgAATU0AKgAAAAgAAQESAAMAAAABAAYAAAAAAAD/2wBDAAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQH/2wBDAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQH/wAARCAABAAIDAREAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwD2b4Mf8ke+FH/ZNfAv/qL6VX/MRxz/AMltxh/2VPEH/q2xZ/zI/tRf+VmX7RP/ALTq+lx/6/8A8QT/2Q==";
      image.style.cssText = "position:fixed;left:26px;top:84px;width:20px;height:auto;z-index:30";
      document.body.append(image);
      try {
        for (let i = 0; i < 10 && !image.complete; i++) await untilFrame(signal);
        equal(image.complete, true);
        equal([image.naturalWidth, image.naturalHeight], [1, 2]);
        await untilFrame(signal);
        await untilFrame(signal);
        const rect = image.getBoundingClientRect();
        equal([Math.round(rect.width), Math.round(rect.height)], [20, 40]);
      } finally {
        image.remove();
      }
    } },
    { name: "Layout · Images report native border boxes and content sizes", async run(signal) {
      const image = document.createElement("img");
      image.src = transparentImage;
      image.style.cssText = "position:fixed;left:26px;top:84px;width:96px;height:48px;box-sizing:border-box;padding:4px;border:2px solid;transform-origin:0 0;transform:scale(1.5, 2);z-index:30";
      document.body.append(image);
      const samples: ResizeObserverEntry[] = [];
      const observer = new ResizeObserver(([entry]) => { samples.push(entry); });
      try {
        const range = document.createRange();
        range.selectNode(image);
        const selection = range.getBoundingClientRect();
        equal([selection.x, selection.y, selection.width, selection.height], [26, 84, 144, 96]);
        const bounds = () => {
          const { x, y, width, height } = image.getBoundingClientRect();
          return [x, y, width, height];
        };
        equal(bounds(), [26, 84, 144, 96]);
        equal([image.width, image.height], [84, 36]);
        image.style.pointerEvents = "none";
        equal(document.elementFromPoint(30, 88) === image, false);
        equal(bounds(), [26, 84, 144, 96]);
        equal([image.offsetWidth, image.offsetHeight, image.clientWidth, image.clientHeight], [96, 48, 92, 44]);
        equal([image.clientLeft, image.clientTop, image.getClientRects().length], [2, 2, 1]);
        observer.observe(image);
        while (!samples.length) await untilFrame(signal);
        const { contentRect, borderBoxSize, devicePixelContentBoxSize } = samples[0];
        equal([contentRect.x, contentRect.y, contentRect.width, contentRect.height], [4, 4, 84, 36]);
        equal([borderBoxSize[0].inlineSize, borderBoxSize[0].blockSize], [96, 48]);
        equal(
          [devicePixelContentBoxSize[0].inlineSize, devicePixelContentBoxSize[0].blockSize],
          [84 * devicePixelRatio, 36 * devicePixelRatio],
        );
        image.removeAttribute("src");
        image.style.width = "120px";
        equal(bounds(), [26, 84, 180, 96]);
        while (samples.length < 2) await untilFrame(signal);
        equal(samples[1].contentRect.width, 108);
        image.style.display = "none";
        equal(bounds(), [0, 0, 0, 0]);
        equal(image.getClientRects().length, 0);
        image.width = 0;
        image.height = 60;
        equal([image.width, image.height], [0, 60]);
      } finally {
        observer.disconnect();
        image.remove();
      }
    } },
    { name: "Layout · Image dimensions from HTML yield to CSS", async run(signal) {
      const sheet = document.createElement("style");
      sheet.textContent = ".compat-image-dimensions { width: 84px }";
      document.head.append(sheet);
      const frame = document.createElement("div");
      frame.style.cssText = "position:fixed;left:20px;top:140px;width:240px;height:140px;z-index:30";
      const image = document.createElement("img");
      image.style.display = "block";
      image.width = 120;
      image.height = 60;
      frame.append(image);
      document.body.append(frame);
      const size = () => {
        const rect = image.getBoundingClientRect();
        return [rect.width, rect.height];
      };
      try {
        equal(size(), [120, 60]);
        image.style.maxWidth = "90px";
        equal(size(), [90, 60]);
        image.style.removeProperty("max-width");
        image.classList.add("compat-image-dimensions");
        equal(size(), [84, 60]);
        image.style.height = "auto";
        equal(size(), [84, 42]);
        image.style.aspectRatio = "3";
        equal(size(), [84, 28]);

        image.src = transparentImage;
        image.style.aspectRatio = "auto";
        while (size()[1] === 0) await untilFrame(signal);
        equal(size(), [84, 84]);
        image.style.aspectRatio = "3";
        equal(size(), [84, 28]);

        image.classList.remove("compat-image-dimensions");
        image.style.cssText = "display:block";
        image.setAttribute("width", " 37.5%");
        image.setAttribute("height", "30.0px");
        equal(size(), [90, 30]);
        image.setAttribute("width", "-20");
        equal(size(), [30, 30]);
        image.setAttribute("width", "0");
        equal(size(), [0, 30]);
      } finally {
        frame.remove();
        sheet.remove();
      }
    } },
    { name: "Layout · Newly measured fixed panels receive the first native hover", async run(signal) {
      const bench = socket ? await Bench.connect(socket) : undefined;
      const png = socket === undefined ? undefined : join(captureDir(socket), "compat-fixed-hover.png");
      const sheet = document.createElement("style");
      sheet.textContent = "#compat-fixed-hover { background: #2354b8; } #compat-fixed-hover:hover { background: #118a5d; }";
      const panel = document.createElement("div");
      panel.id = "compat-fixed-hover";
      panel.style.cssText = "position:fixed;left:26px;top:84px;width:160px;height:48px;z-index:30";
      let entered = false;
      panel.addEventListener("mouseenter", () => { entered = true; });
      const move = async (x: number, y: number) => {
        const reply = await bench!.cmd({ cmd: "input", acknowledge: true, input: { kind: "move", x, y } }, 500);
        if (reply.injected !== true) throw new Error(String(reply.error ?? "Native pointer move was not injected"));
      };
      try {
        if (bench) await move(2, 2);
        document.head.append(sheet);
        document.body.append(panel);
        const box = panel.getBoundingClientRect();
        const x = box.left + 12;
        const y = box.top + 12;
        equal(document.elementFromPoint(x, y) === panel, true);
        if (bench && png) {
          await move(x, y);
          while (!entered) await untilFrame(signal);
          await expectPixel(bench, png, x, y, [17, 138, 93, 255]);
          await move(2, 2);
          await expectPixel(bench, png, x, y, [35, 84, 184, 255]);
        }
        panel.style.visibility = "hidden";
        equal(document.elementFromPoint(x, y) === panel, false);
      } finally {
        bench?.close();
        if (png) await unlink(png).catch(() => {});
        panel.remove();
        sheet.remove();
      }
    } },
    ...(socket ? [{ name: "Layout · Native hover follows layout under a stationary pointer", timeoutMs: 3000, async run() {
      const bench = await Bench.connect(socket);
      const png = join(captureDir(socket), "compat-stationary-hover.png");
      const sheet = document.createElement("style");
      sheet.textContent = "#compat-stationary-hover { background: #2354b8 } #compat-stationary-hover:hover { background: #118a5d }";
      const panel = document.createElement("div");
      panel.id = "compat-stationary-hover";
      panel.style.cssText = "position:fixed;left:26px;top:84px;width:160px;height:48px;z-index:30";
      const child = document.createElement("div");
      child.style.cssText = "position:absolute;inset:0";
      panel.append(child);
      const cover = document.createElement("div");
      cover.style.cssText = "position:fixed;left:26px;top:84px;width:160px;height:48px;z-index:31;background:#a93751";
      const point = { x: 40, y: 100 };
      const inject = async (input: { kind: "move"; x: number; y: number } | { kind: "leave" }) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, diagnostics: true, input }, 600);
        equal(reply.injected, true);
        return (reply.diagnostics as { after: { cssHover: { elementId: string | null }[] } }).after.cssHover;
      };
      const pixel = (expected: number[]) => expectPixel(bench, png, point.x, point.y, expected);
      try {
        document.head.append(sheet);
        await inject({ kind: "move", ...point });
        document.body.append(panel);
        equal(document.elementFromPoint(point.x, point.y) === child, true);
        await pixel([17, 138, 93, 255]);

        document.body.append(cover);
        equal(document.elementFromPoint(point.x, point.y) === cover, true);
        await pixel([169, 55, 81, 255]);
        cover.style.backgroundColor = "transparent";
        equal(document.elementFromPoint(point.x, point.y) === cover, true);
        await pixel([35, 84, 184, 255]);
        cover.style.pointerEvents = "none";
        equal(document.elementFromPoint(point.x, point.y) === child, true);
        await pixel([17, 138, 93, 255]);

        equal(await inject({ kind: "leave" }), []);
        await pixel([35, 84, 184, 255]);
        const hovered = await inject({ kind: "move", ...point });
        equal(hovered.some(({ elementId }) => elementId === panel.id), true);
        await pixel([17, 138, 93, 255]);
      } finally {
        bench.close();
        await unlink(png).catch(() => {});
        cover.remove();
        panel.remove();
        sheet.remove();
      }
    } }, { name: "Rendering · A native image paints its hover style", async run() {
      const bench = await Bench.connect(socket);
      const png = join(captureDir(socket), "compat-image-hover.png");
      const sheet = document.createElement("style");
      sheet.textContent = "#compat-image-hover { background: #2354b8 } #compat-image-hover:hover { background: #118a5d }";
      const image = document.createElement("img");
      image.id = "compat-image-hover";
      image.src = transparentImage;
      image.style.cssText = "position:fixed;left:26px;top:84px;width:160px;height:48px;z-index:30";
      try {
        document.head.append(sheet);
        document.body.append(image);
        const x = 40, y = 100;
        equal(document.elementFromPoint(x, y) === image, true);
        const move = (x: number, y: number) => bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "move", x, y } }, 600);
        equal((await move(260, 100)).injected, true);
        await expectPixel(bench, png, x, y, [35, 84, 184, 255]);
        equal((await move(x, y)).injected, true);
        await expectPixel(bench, png, x, y, [17, 138, 93, 255]);
      } finally {
        bench.close();
        await unlink(png).catch(() => {});
        image.remove();
        sheet.remove();
      }
    } }, { name: "Rendering · Native input reports GPU frame completion", timeoutMs: 3000, async run() {
      const bench = await Bench.connect(socket);
      const button = document.createElement("button");
      button.style.cssText = "position:fixed;top:84px;left:26px;width:140px;height:40px;z-index:30";
      button.textContent = "Measure a frame";
      button.addEventListener("click", () => { button.style.backgroundColor = "#118a5d"; });
      document.body.append(button);
      try {
        const box = button.getBoundingClientRect();
        const result = await bench.cmd({
          cmd: "input",
          input: { kind: "click", x: box.left + 12, y: box.top + 12 },
        }, 2700);
        equal(button.style.backgroundColor, "#118a5d");
        if (typeof result.ms !== "number") throw new Error(`Expected a completed GPU frame, received ${JSON.stringify(result)}`);
        const { drawStartMs, presentStartMs, ms } = result;
        equal(typeof drawStartMs === "number" && typeof presentStartMs === "number"
          && drawStartMs >= 0 && drawStartMs <= presentStartMs && presentStartMs <= ms, true);
      } finally {
        bench.close();
        button.remove();
      }
    } }] : []),
    ...(socket ? [{ name: "DOM · Native keyboard and pointer focus agree with focus-visible styles", timeoutMs: 3000, async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const png = join(captureDir(socket), "compat-focus.png");
      const sheet = document.createElement("style");
      sheet.textContent = "#compat-focus-button { background: #2354b8; } #compat-focus-button:focus-visible { background: #118a5d; }";
      const panel = document.createElement("div");
      panel.style.cssText = "position:fixed;top:84px;left:26px;width:210px;height:135px;z-index:30;background:white";
      panel.innerHTML = `<button id="compat-focus-button" style="display:block;width:140px;height:40px;border:0">Focus</button>
        <input style="display:block;width:140px;height:30px" value="Editable">
        <div id="compat-focus-outside" style="height:40px">Outside</div>`;
      const button = panel.querySelector("button")!;
      const input = panel.querySelector("input")!;
      const outside = panel.querySelector("#compat-focus-outside")!;
      button.tabIndex = 1;
      const pressedFocus: boolean[] = [];
      const focusEvents: boolean[] = [];
      const keyboardFocus: boolean[] = [];
      button.addEventListener("mousedown", () => {
        button.focus({ preventScroll: true });
        pressedFocus.push(button.matches(":focus-visible"));
      });
      button.addEventListener("focus", () => focusEvents.push(button.matches(":focus-visible")));
      button.addEventListener("keydown", () => keyboardFocus.push(button.matches(":focus-visible")));
      const inject = async (input: Record<string, unknown>) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, diagnostics: true, input }, 600);
        equal(reply.injected, true);
        return reply.diagnostics;
      };
      const click = (element: Element) => {
        const box = element.getBoundingClientRect();
        return inject({ kind: "click", x: box.left + 10, y: box.top + 10 });
      };
      const waitFor = async (when: () => boolean, detail: string) => {
        const deadline = performance.now() + 800;
        while (!when()) {
          if (performance.now() >= deadline) throw new Error(detail);
          await untilFrame(signal);
        }
      };
      const pixel = (expected: number[]) => {
        const box = button.getBoundingClientRect();
        return expectPixel(bench, png, box.left + 6, box.top + 6, expected);
      };
      document.head.append(sheet);
      document.body.append(panel);
      try {
        await click(button);
        await waitFor(() => pressedFocus.length > 0, "Button did not receive its native pointer press");
        equal(pressedFocus, [false]);
        await pixel([35, 84, 184, 255]);

        await inject({ kind: "key", text: "j" });
        await waitFor(() => keyboardFocus.length > 0, "Focused button did not receive the native keystroke");
        equal(keyboardFocus, [true]);
        equal(focusEvents, [false]);
        equal(button.matches(":focus"), true);
        equal(panel.querySelector(":focus-visible") === button, true);
        equal(panel.matches(":focus-within"), true);
        await pixel([17, 138, 93, 255]);

        await click(button);
        await untilFrame(signal);
        equal(button.matches(":focus"), true);
        equal(button.matches(":focus-visible"), false);
        await pixel([35, 84, 184, 255]);

        await click(outside);
        await waitFor(() => !panel.matches(":focus-within"), "Press outside the button did not blur it");
        await inject({ kind: "key", text: "Tab" });
        await waitFor(() => focusEvents.length >= 2, "Tab did not focus the first tab stop");
        equal(focusEvents, [false, true]);
        equal(document.activeElement === button, true);
        const nativeFocus = await click(input) as {
          before: { hit: { id: number; tag: string } | null };
          after: { nativeFocus: { id: number } | null };
        };
        equal(nativeFocus?.before.hit?.tag, "input");
        equal(nativeFocus.after.nativeFocus?.id, nativeFocus.before.hit?.id);
        await waitFor(() => document.activeElement === input,
          "Native text field did not publish focus to the DOM (" + JSON.stringify(nativeFocus) + ")");
        equal(input.matches(":focus-visible"), true);
        equal(panel.querySelector(":focus-visible") === input, true);
      } finally {
        bench.close();
        await unlink(png).catch(() => {});
        panel.remove();
        sheet.remove();
      }
    } }] : []),
    ...(socket ? [{ name: "Layout · A measured frame presents when its JS turn ends", async run() {
      const bench = await Bench.connect(socket);
      const panel = document.createElement("div");
      panel.style.cssText = "position:fixed;left:20px;top:80px;width:90px;height:24px";
      try {
        const before = await bench.cmd({ cmd: "renderstate" }, 500);
        document.body.append(panel);
        equal(panel.getBoundingClientRect().left, 20);
        await Promise.resolve();
        panel.style.left = "45px";
        equal(panel.getBoundingClientRect().left, 45);
        await new Promise<void>((resolve) => setImmediate(resolve));
        equal(document.elementFromPoint(50, 85) === panel, true);
        const after = await bench.cmd({ cmd: "renderstate" }, 500);
        equal(after.presentationHeld, false);
        equal(Number(after.frame) > Number(before.frame), true);
        equal(Number(after.layoutSettlements) > Number(before.layoutSettlements), true);
      } finally {
        bench.close();
        panel.remove();
      }
    } }] : []),
    { name: "Layout · Native hit stack includes overlapping elements", run() {
      requireMethod(document, "elementsFromPoint", "Document.elementsFromPoint");
      const stack = document.createElement("div");
      stack.style.cssText = "position:absolute;left:40px;top:80px;width:30px;height:30px;z-index:20";
      stack.innerHTML = '<div id="hit-bottom" style="position:absolute;inset:0"></div><div id="hit-top" style="position:absolute;inset:0"></div><div id="hit-pass" style="position:absolute;inset:0;pointer-events:none"></div>';
      document.body.append(stack);
      try {
        const box = stack.getBoundingClientRect();
        const hits = document.elementsFromPoint(box.x + 10, box.y + 10);
        equal(hits.slice(0, 3).map((element) => element.id), ["hit-top", "hit-bottom", ""]);
        equal(hits[2] === stack, true);
        equal(hits.at(-1) === document.documentElement, true);
        equal(document.elementsFromPoint(-1, box.y), []);
      } finally {
        stack.remove();
      }
    } },
    { name: "Layout · A generated box hit resolves to its owning element", run() {
      const style = document.createElement("style");
      style.textContent = '#compat-pseudo-hit::before { content: "label"; position: absolute; inset: 0; }';
      document.head.appendChild(style);
      const owner = document.createElement("div");
      owner.id = "compat-pseudo-hit";
      owner.style.cssText = "position:absolute;left:40px;top:80px;width:30px;height:30px;z-index:20";
      document.body.append(owner);
      try {
        const box = owner.getBoundingClientRect();
        equal(document.elementFromPoint(box.x + 10, box.y + 10)?.id, owner.id);
        equal(document.elementsFromPoint(box.x + 10, box.y + 10).filter((node) => node === owner).length, 1);
      } finally {
        owner.remove();
        style.remove();
      }
    } },
    { name: "Layout · Programmatic nested scrolling", async run(signal) {
      const before = scroller.scrollTop;
      try {
        scroller.scrollTop = 0;
        while (scroller.scrollTop !== 0) await untilFrame(signal);
        scroller.scrollBy({ top: 55 });
        while (scroller.scrollTop === 0) await untilFrame(signal);
        equal(scroller.scrollTop, 55);
      } finally {
        scroller.scrollTop = before;
      }
    } },
    { name: "Layout · Scroll into view reveals a target through nested scrollers", async run(signal) {
      const outer = document.createElement("section");
      outer.style.cssText = "height:80px; overflow:auto; border:3px solid";
      outer.innerHTML = '<div style="height:170px"></div><section style="height:75px;overflow:auto"><div style="height:160px"></div><button>Scroll target</button></section>';
      const inner = outer.querySelector("section")!;
      const target = inner.querySelector("button")!;
      document.body.append(outer);
      try {
        const initialTop = target.getBoundingClientRect().top;
        await untilFrame(signal);
        target.scrollIntoView({ block: "start", container: "nearest" } as ScrollIntoViewOptions);
        equal(inner.scrollTop > 0, true);
        equal(outer.scrollTop === 0, true);
        while (target.getBoundingClientRect().top >= initialTop) await untilFrame(signal);
        inner.scrollTop = 0;
        while (target.getBoundingClientRect().top < initialTop) await untilFrame(signal);
        target.scrollIntoView({ block: "nearest" });
        equal(outer.scrollTop > 0, true);
        const visible = () => {
          const view = outer.getBoundingClientRect().top + outer.clientTop;
          const box = target.getBoundingClientRect();
          return box.top >= view - 1 && box.bottom <= view + outer.clientHeight + 1;
        };
        while (!visible()) await untilFrame(signal);
      } finally {
        outer.remove();
      }
    } },
    { name: "Layout · Scroll extents follow the native padding box and content", async run(signal) {
      const scroller = document.createElement("div");
      scroller.style.cssText = "box-sizing:border-box;width:130px;height:80px;border:5px solid;padding:7px;overflow:auto";
      const content = document.createElement("div");
      content.style.cssText = "width:260px;height:200px";
      scroller.append(content);
      document.body.append(scroller);
      try {
        await untilFrame(signal);
        equal([scroller.clientWidth, scroller.clientHeight], [120, 70]);
        equal([scroller.scrollWidth, scroller.scrollHeight], [274, 214]);
        const before = content.getBoundingClientRect();
        scroller.scrollTo({ left: 1000, top: 1000 });
        while (content.getBoundingClientRect().top >= before.top) await untilFrame(signal);
        equal([scroller.scrollLeft, scroller.scrollTop], [154, 144]);
        content.remove();
        equal([scroller.scrollWidth, scroller.scrollHeight], [120, 70]);
      } finally {
        scroller.remove();
      }
    } },
    { name: "Layout · Smooth scrolling advances through native frames and can be interrupted", async run(signal) {
      const scroller = document.createElement("div");
      scroller.style.cssText = "height:70px;overflow:auto";
      scroller.innerHTML = '<div style="height:800px"></div>';
      document.body.append(scroller);
      try {
        const child = scroller.firstElementChild!;
        const original = child.getBoundingClientRect().top;
        const positions: number[] = [];
        scroller.addEventListener("scroll", () => positions.push(scroller.scrollTop));
        scroller.scrollTo({ top: 410, behavior: "smooth" });
        equal(scroller.scrollTop, 0);
        while (scroller.scrollTop < 410) await untilFrame(signal);
        equal(positions.some((offset) => offset > 0 && offset < 410), true);
        equal(positions.every((offset, index) => index === 0 || offset >= positions[index - 1]), true);
        equal(Math.round(original - child.getBoundingClientRect().top), 410);

        scroller.scrollBy({ top: -300, behavior: "smooth" });
        while (scroller.scrollTop >= 410) await untilFrame(signal);
        equal(scroller.scrollTop > 110, true);
        scroller.scrollTo({ top: 53, behavior: "instant" });
        equal(scroller.scrollTop, 53);
        while (Math.round(original - child.getBoundingClientRect().top) !== 53) await untilFrame(signal);
        await untilFrame(signal);
        await untilFrame(signal);
        equal(scroller.scrollTop, 53);
      } finally {
        scroller.remove();
      }
    } },
    { name: "Layout · Scroll behavior follows the CSS cascade and instant overrides it", async run(signal) {
      const style = document.createElement("style");
      style.textContent = ".compat-smooth { --compat-motion: smooth; scroll-behavior: var(--compat-motion); } .compat-smooth > div { scroll-behavior: inherit; }";
      document.head.appendChild(style);
      const scroller = document.createElement("div");
      scroller.className = "compat-smooth";
      scroller.style.cssText = "height:70px;overflow:auto";
      scroller.innerHTML = '<div style="height:300px"></div><button>Reveal</button>';
      document.body.append(scroller);
      try {
        equal(getComputedStyle(scroller).getPropertyValue("scroll-behavior"), "smooth");
        equal(getComputedStyle(scroller.firstElementChild!).scrollBehavior, "smooth");
        equal(CSS.supports("scroll-behavior", "smooth"), true);
        equal(CSS.supports("scroll-behavior: invalid"), false);
        const button = scroller.querySelector("button")!;
        equal(getComputedStyle(button).scrollBehavior, "auto");
        button.getBoundingClientRect();
        const max = scroller.scrollHeight - scroller.clientHeight;
        button.scrollIntoView({ block: "end", container: "nearest" } as ScrollIntoViewOptions);
        equal(scroller.scrollTop, 0);
        while (scroller.scrollTop === 0) await untilFrame(signal);
        equal(scroller.scrollTop < max, true);
        while (scroller.scrollTop < max) await untilFrame(signal);
        scroller.scrollTo({ top: 0, behavior: "instant" });
        equal(scroller.scrollTop, 0);
      } finally {
        scroller.remove();
        style.remove();
      }
    } },
    ...(socket ? [{ name: "DOM · Wheel events reach an unwired image and remain cancelable", async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const scroller = document.createElement("div");
      scroller.style.cssText = "position:fixed;left:26px;top:84px;width:180px;height:84px;overflow:auto;z-index:30";
      const image = document.createElement("img");
      image.style.cssText = "display:block;width:110px;height:45px";
      const space = document.createElement("div");
      space.style.height = "200px";
      scroller.append(image, space);
      document.body.append(scroller);
      const targets: (EventTarget | null)[] = [];
      let cancel = true;
      scroller.addEventListener("wheel", event => {
        targets.push(event.target);
        if (cancel) event.preventDefault();
      });
      try {
        equal(document.elementFromPoint(40, 100) === image, true);
        const wheel = async () => {
          const reply = await bench.cmd({
            cmd: "input", acknowledge: true, input: { kind: "wheel", x: 40, y: 100, dy: 24, start: true },
          }, 700);
          equal(reply.injected, true);
        };
        await wheel();
        while (!targets.length) await untilFrame(signal);
        equal(targets[0] === image, true);
        await untilFrame(signal);
        while (scroller.scrollTop !== 0) await untilFrame(signal);
        cancel = false;
        await wheel();
        while (targets.length < 2 || scroller.scrollTop === 0) await untilFrame(signal);
        equal(targets[1] === image, true);
        equal(scroller.scrollTop, 24);
      } finally {
        bench.close();
        scroller.remove();
      }
    } }, { name: "Layout · Native wheel input cancels a smooth scroll", async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const scroller = document.createElement("div");
      scroller.style.cssText = "position:fixed;inset:120px auto auto 20px;width:150px;height:70px;overflow:auto;z-index:12";
      scroller.innerHTML = '<div style="height:800px"></div>';
      document.body.append(scroller);
      try {
        const box = scroller.getBoundingClientRect();
        const { x, y } = { x: box.left + 12, y: box.top + 12 };
        equal(scroller.contains(document.elementFromPoint(x, y)), true);
        scroller.scrollTo({ top: 590, behavior: "smooth" });
        while (scroller.scrollTop === 0) await untilFrame(signal);
        equal(scroller.scrollTop < 590, true);
        const reply = await bench.cmd({
          cmd: "input", acknowledge: true,
          input: { kind: "wheel", x, y, dy: -800, start: true },
        }, 500);
        if (reply.injected !== true) throw new Error(reply.error as string ?? "Wheel input was not injected");
        for (let attempt = 0; attempt < 8 && scroller.scrollTop !== 0; attempt++) await untilFrame(signal);
        equal(scroller.scrollTop, 0);
        const deadline = performance.now() + 330;
        while (performance.now() < deadline) {
          await untilFrame(signal);
          equal(scroller.scrollTop, 0);
        }
      } finally {
        bench.close();
        scroller.remove();
      }
    } }] : []),
    { name: "Layout · ResizeObserver distinguishes content and border boxes", async run(signal) {
      const observations: ResizeObserverEntry[] = [];
      const borderObservations: ResizeObserverEntry[] = [];
      const observer = new ResizeObserver(([entry]) => { observations.push(entry); });
      const borderObserver = new ResizeObserver(([entry]) => { borderObservations.push(entry); });
      observer.observe(scroller);
      borderObserver.observe(scroller, { box: "border-box" });
      try {
        while (!observations.length || !borderObservations.length) await untilFrame(signal);
        const first = observations[0];
        equal(first.contentRect.width, first.borderBoxSize[0].inlineSize - 2);
        equal(first.contentRect.x, 0);
        scroller.style.paddingLeft = "12px";
        scroller.style.paddingTop = "6px";
        while (observations.length < 2) await untilFrame(signal);
        const second = observations[1];
        equal(second.borderBoxSize[0], first.borderBoxSize[0]);
        equal(second.contentRect.x, 12);
        equal(second.contentRect.y, 6);
        equal(second.contentRect.width, first.contentRect.width - 12);
        equal(second.contentRect.height, first.contentRect.height - 6);
        equal(borderObservations.length, 1);
      } finally {
        observer.disconnect();
        borderObserver.disconnect();
        scroller.style.removeProperty("padding-left");
        scroller.style.removeProperty("padding-top");
      }
    } },
    { name: "Layout · Device pixel ratio matches the native surface", async run(signal) {
      let entry: ResizeObserverEntry | undefined;
      const observer = new ResizeObserver(([sample]) => { entry = sample; });
      observer.observe(scroller);
      try {
        while (!entry) await untilFrame(signal);
        const device = entry.devicePixelContentBoxSize[0].inlineSize;
        const css = entry.contentRect.width;
        const ratio = devicePixelRatio;
        if (Math.abs(Math.round(css * ratio) - device) > 1) {
          throw new Error(`Native surface reports ${device} device pixels for ${css} CSS pixels, window reports a scale of ${ratio}`);
        }
        equal(matchMedia(`(resolution: ${devicePixelRatio}dppx)`).matches, true);
        equal(matchMedia(`(min-resolution: ${devicePixelRatio * 96}dpi)`).matches, true);
        equal(matchMedia(`(resolution > ${devicePixelRatio}dppx)`).matches, false);
      } finally {
        observer.disconnect();
      }
    } },
    { name: "Layout · CSS box removal clears geometry and notifies observers", async run(signal) {
      const style = document.createElement("style");
      style.textContent = ".compat-boxless { display: none } .compat-contents { display: contents }";
      const panel = document.createElement("div");
      panel.style.cssText = "position:fixed;left:20px;top:120px;width:160px";
      panel.innerHTML = '<div style="width:100px;height:34px"><div style="width:30px;height:18px"></div></div>';
      const box = panel.firstElementChild as HTMLElement;
      const child = box.firstElementChild as HTMLElement;
      const sizes: number[][] = [];
      const intersections: boolean[] = [];
      const resize = new ResizeObserver(([entry]) => {
        const size = entry.borderBoxSize[0];
        sizes.push([size.inlineSize, size.blockSize]);
      });
      const intersect = new IntersectionObserver(([entry]) => intersections.push(entry.isIntersecting));
      document.head.append(style);
      document.body.append(panel);
      try {
        const geometry = (element: HTMLElement) => [
          element.getBoundingClientRect().width, element.offsetWidth, element.getClientRects().length,
        ];
        resize.observe(box, { box: "border-box" });
        intersect.observe(box);
        equal(geometry(box), [100, 100, 1]);
        equal(geometry(child), [30, 30, 1]);
        while (sizes.length < 1 || intersections.length < 1) await untilFrame(signal);
        equal(sizes[0], [100, 34]);
        equal(intersections[0], true);

        panel.classList.add("compat-boxless");
        equal(geometry(box), [0, 0, 0]);
        equal(geometry(child), [0, 0, 0]);
        equal(box.getClientRects().item(0), null);
        while (sizes.length < 2 || intersections.length < 2) await untilFrame(signal);
        equal(sizes[1], [0, 0]);
        equal(intersections[1], false);

        panel.classList.remove("compat-boxless");
        equal(geometry(box), [100, 100, 1]);
        while (sizes.length < 3 || intersections.length < 3) await untilFrame(signal);
        equal(sizes[2], [100, 34]);
        equal(intersections[2], true);

        box.classList.add("compat-contents");
        equal(geometry(box), [0, 0, 0]);
        equal(geometry(child), [30, 30, 1]);
        equal([box.scrollWidth, box.scrollHeight], [0, 0]);
        while (sizes.length < 4 || intersections.length < 4) await untilFrame(signal);
        equal(sizes[3], [0, 0]);
        equal(intersections[3], false);

        box.classList.remove("compat-contents");
        box.style.width = "0px";
        box.style.height = "0px";
        equal(geometry(box), [0, 0, 1]);
        equal(box.getClientRects().item(0)?.width, 0);

        const hidden = document.createElement("div");
        hidden.classList.add("compat-boxless");
        panel.append(hidden);
        equal(geometry(hidden), [0, 0, 0]);
        hidden.append(child);
        equal(geometry(child), [0, 0, 0]);
        box.append(child);
        equal(geometry(child), [30, 30, 1]);
        child.remove();
        equal(geometry(child), [0, 0, 0]);
        box.append(child);
        equal(geometry(child), [30, 30, 1]);
      } finally {
        resize.disconnect();
        intersect.disconnect();
        panel.remove();
        style.remove();
      }
    } },
    { name: "CSS · Responsive width, height and query lists", run() {
      const width = innerWidth;
      const height = innerHeight;
      equal(matchMedia(`screen and (min-width: ${width - 1}px) and (min-height: ${height - 1}px)`).matches, true);
      equal(matchMedia(`(max-width: ${width - 1}px), (height: ${height}px)`).matches, true);
      equal(matchMedia(`(min-width: ${width + 1}px)`).matches, false);
      equal(matchMedia(`(width >= ${width}px)`).matches, true);
    } },
    { name: "CSS · MediaQueryList standard event interface", run() {
      const query = matchMedia("(hover: hover)");
      requireMethod(query, "dispatchEvent", "MediaQueryList.dispatchEvent");
      let seen: Event | undefined;
      query.onchange = (event) => { seen = event; };
      const change = new MediaQueryListEvent("change", { media: query.media, matches: true });
      query.dispatchEvent(change);
      equal(seen === change, true);
      query.onchange = null;
    } },
    { name: "CSS · Read computed display, overflow and custom properties", run() {
      const style = getComputedStyle(scroller);
      equal(style.getPropertyValue("display"), "block");
      equal(style.getPropertyValue("overflow-y"), "auto");
      equal(style.getPropertyValue("position"), "relative");
      equal(style.getPropertyValue("--row-height").trim(), "42px");
      equal(style.getPropertyValue("--row-size").trim(), "42px");
      equal(getComputedStyle(idTarget).getPropertyValue("--row-height").trim(), "42px");
      scroller.style.overflowY = "scroll";
      try {
        equal(getComputedStyle(scroller).overflowY, "scroll");
      } finally {
        scroller.style.removeProperty("overflow-y");
      }
    } },
    { name: "CSS · Escape selector identifiers", run() {
      equal(CSS.escape("-"), "\\-");
      equal(CSS.escape("m\u0000ñ\u001f"), "m�ñ\\1f ");
      equal(CSS.escape("2.queue"), "\\32 \\.queue");
      const row = document.createElement("div");
      row.innerHTML = '<span id="2.queue">Match</span>';
      equal(row.querySelector("#" + CSS.escape("2.queue"))?.textContent, "Match");
    } },
    { name: "CSS · CSS.supports validates declarations and conditions", run() {
      equal(CSS.supports("display", "grid"), true);
      equal(CSS.supports("display", "unsupported-grid"), false);
      equal(CSS.supports("not-a-property", "inherit"), false);
      equal(CSS.supports("width", "inherit"), true);
      equal(CSS.supports("width", "var(--size)"), true);
      equal(CSS.supports("width", "var(invalid)"), false);
      equal(CSS.supports("--size", "12px"), true);
      equal(CSS.supports("display: grid"), true);
      equal(CSS.supports("(display: grid) and (not-a-property: enabled)"), false);
      equal(CSS.supports("not (display: unsupported-grid)"), true);
      equal(CSS.supports("selector(.card:has(> .label))"), true);
      equal(CSS.supports("selector(.card, .label)"), false);
      equal(CSS.supports("selector(.card:gpuijs-unknown)"), false);
      const style = document.createElement("style");
      style.textContent = "@supports (display: grid) { #incident-list { --support-probe: passed; } } @supports (display: grid) and (not-a-property: enabled) { #incident-list { --support-probe: failed; } }";
      document.head.append(style);
      try {
        equal(getComputedStyle(scroller).getPropertyValue("--support-probe").trim(), "passed");
      } finally {
        style.remove();
      }
    } },
    { name: "CSS · Stylesheet list tracks attachment and removal", run() {
      const styles = document.styleSheets;
      const before = styles.length;
      const local = document.createElement("style");
      document.head.appendChild(local);
      try {
        equal(styles.length, before + 1);
        equal(styles.item(before) === local.sheet, true);
        equal(local.sheet?.ownerNode === local, true);
      } finally {
        local.remove();
      }
      equal(styles.length, before);
    } },
    { name: "CSS · Indexed CSSOM edits affect the native cascade", run() {
      const local = document.createElement("style");
      local.textContent = '#incident-list { --compat-order: original; } @media (min-width: 1px) { #incident-list { --compat-braces: "}"; } }';
      document.head.appendChild(local);
      try {
        const sheet = local.sheet!;
        const rules = sheet.cssRules;
        equal(rules.length, 2);
        sheet.insertRule("#incident-list { --compat-order: inserted; }", 0);
        equal(rules.length, 3);
        equal(getComputedStyle(scroller).getPropertyValue("--compat-order").trim(), "original");
        sheet.deleteRule(1);
        equal(getComputedStyle(scroller).getPropertyValue("--compat-order").trim(), "inserted");
        sheet.disabled = true;
        equal(getComputedStyle(scroller).getPropertyValue("--compat-order"), "");
        sheet.disabled = false;
        equal(getComputedStyle(scroller).getPropertyValue("--compat-order").trim(), "inserted");
        local.media = "print";
        equal(getComputedStyle(scroller).getPropertyValue("--compat-order"), "");
        local.removeAttribute("media");
        equal(getComputedStyle(scroller).getPropertyValue("--compat-order").trim(), "inserted");
        let badIndex = false;
        try { sheet.deleteRule(rules.length); } catch (error) {
          badIndex = error instanceof DOMException && error.name === "IndexSizeError";
        }
        equal(badIndex, true);
        let malformed = false;
        try { sheet.insertRule("a {} b {}", 0); } catch (error) {
          malformed = error instanceof DOMException && error.name === "SyntaxError";
        }
        equal(malformed, true);
        local.textContent = "";
        equal(rules.length, 0);
      } finally {
        local.remove();
      }
    } },
    { name: "CSS · Inserting style before an existing node preserves sheet order", run() {
      const first = document.createElement("style");
      const last = document.createElement("style");
      first.textContent = "#incident-list { --compat-sheet: first; }";
      last.textContent = "#incident-list { --compat-sheet: last; }";
      document.head.appendChild(last);
      document.head.insertBefore(first, last);
      try {
        equal(getComputedStyle(scroller).getPropertyValue("--compat-sheet").trim(), "last");
      } finally {
        first.remove();
        last.remove();
      }
    } },
    { name: "Forms · Serialize a named input", run() {
      const previous = filter.value;
      try {
        filter.value = "renderer";
        equal(new FormData(form).get(filter.name), "renderer");
      } finally {
        filter.value = previous;
      }
    } },
    ...(socket ? [{ name: "Forms · Native indeterminate states paint and update", timeoutMs: 6000, async run(signal: AbortSignal) {
      using bench = await Bench.connect(socket);
      const style = document.createElement("style");
      style.textContent = ".compat-indeterminate-radio:indeterminate { background-color: rgb(255, 0, 0); }";
      document.head.append(style);
      const checkbox = document.createElement("input");
      checkbox.setAttribute("type", "checkbox");
      checkbox.style.cssText = "position:fixed;left:26px;top:252px;z-index:30";
      const radios = [0, 1].map((i) => {
        const input = document.createElement("input");
        input.setAttribute("type", "radio");
        input.setAttribute("name", "compat-indeterminate-group");
        input.className = "compat-indeterminate-radio";
        input.style.cssText = `position:fixed;left:${60 + i * 24}px;top:252px;z-index:30`;
        document.body.append(input);
        return input;
      });
      document.body.append(checkbox);
      const path = join(captureDir(socket), "compat-indeterminate.png");
      const frames = async () => {
        await untilFrame(signal);
        await untilFrame(signal);
      };
      try {
        checkbox.indeterminate = true;
        equal(checkbox.matches(":indeterminate"), true);
        equal(radios.map((radio) => radio.matches(":indeterminate")), [true, true]);
        await frames();
        const center = (input: HTMLInputElement) => {
          const rect = input.getBoundingClientRect();
          return [rect.x + rect.width / 2, rect.y + rect.height / 2] as const;
        };
        await expectPixel(bench, path, ...center(checkbox), [255, 255, 255, 255]);
        await expectPixel(bench, path, ...center(radios[0]), [255, 0, 0, 255]);
        radios[0].click();
        equal(radios.map((radio) => radio.matches(":indeterminate")), [false, false]);
        await frames();
        await expectPixel(bench, path, ...center(radios[1]), [255, 255, 255, 255]);
        radios[0].checked = false;
        equal(radios.map((radio) => radio.matches(":indeterminate")), [true, true]);
        await frames();
        await expectPixel(bench, path, ...center(radios[1]), [255, 0, 0, 255]);
      } finally {
        checkbox.remove();
        radios.forEach((radio) => radio.remove());
        style.remove();
        await unlink(path).catch(() => {});
      }
    } }, { name: "Forms · Native color input opens its picker and commits from the square", timeoutMs: 8000, async run(signal: AbortSignal) {
      using bench = await Bench.connect(socket);
      const path = join(captureDir(socket), "compat-picker.png");
      const input = document.createElement("input");
      input.setAttribute("type", "color");
      input.value = "#ff0000";
      input.style.cssText = "position:fixed;left:26px;top:336px;width:80px;height:22px;z-index:30";
      document.body.append(input);
      const events: string[] = [];
      input.addEventListener("input", () => events.push("input"));
      input.addEventListener("change", () => events.push("change"));
      const frames = async () => {
        await untilFrame(signal);
        await untilFrame(signal);
      };
      const click = async (x: number, y: number) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "click", x, y } }, 900);
        equal(reply.injected, true);
        await frames();
      };
      try {
        const rect = input.getBoundingClientRect();
        await click(rect.x + rect.width / 2, rect.y + rect.height / 2);
        // The popup anchors at the input's bottom-left corner, 4px below it; the saturation/value
        // square starts at its 8px padding. The hue of #ff0000 is red: the square's top-right is
        // pure red and its bottom-left black, which also proves the panel paints above the page.
        const panelX = rect.x;
        const panelY = rect.bottom + 4;
        await expectPixelNear(bench, path, panelX + 8 + 170, panelY + 8 + 4, [245, 5, 5, 255]);
        await expectPixelNear(bench, path, panelX + 8 + 90, panelY + 8 + 106, [10, 10, 10, 255], 30);
        // A press partway across commits that color live.
        await click(panelX + 8 + 40, panelY + 8 + 30);
        equal(/^#[0-9a-f]{6}$/.test(input.value), true);
        if (input.value === "#ff0000") throw new Error(`the square press did not change the color: ${input.value}`);
        equal(events.includes("input"), true);
      } finally {
        input.remove();
        await unlink(path).catch(() => {});
      }
    } }, { name: "Forms · showPicker opens the color picker without a native press", timeoutMs: 8000, async run(signal: AbortSignal) {
      using bench = await Bench.connect(socket);
      const path = join(captureDir(socket), "compat-showpicker.png");
      const input = document.createElement("input");
      input.setAttribute("type", "color");
      input.value = "#00ff00";
      input.style.cssText = "position:fixed;left:26px;top:330px;width:80px;height:22px;z-index:30";
      document.body.append(input);
      try {
        (input as unknown as { showPicker(): void }).showPicker();
        await untilFrame(signal);
        await untilFrame(signal);
        await untilFrame(signal);
        const rect = input.getBoundingClientRect();
        const panelX = rect.x;
        const panelY = rect.bottom + 4;
        // The hue of #00ff00 is green: the square's top-right is green, proving the popup opened.
        await expectPixelNear(bench, path, panelX + 8 + 170, panelY + 8 + 4, [5, 245, 5, 255]);
      } finally {
        input.remove();
        await unlink(path).catch(() => {});
      }
    } }, { name: "Forms · Native date input picks a calendar day", timeoutMs: 8000, async run(signal: AbortSignal) {
      using bench = await Bench.connect(socket);
      const input = document.createElement("input");
      input.setAttribute("type", "date");
      input.style.cssText = "position:fixed;left:26px;top:380px;width:130px;height:22px;z-index:30";
      document.body.append(input);
      const frames = async () => {
        await untilFrame(signal);
        await untilFrame(signal);
      };
      const click = async (x: number, y: number) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "click", x, y } }, 900);
        equal(reply.injected, true);
        await frames();
      };
      try {
        const rect = input.getBoundingClientRect();
        // The indicator is the trailing 16px of the control.
        await click(rect.right - 8, rect.y + rect.height / 2);
        const now = new Date();
        const year = now.getFullYear();
        const month = now.getMonth();
        const day = now.getDate();
        const first = new Date(year, month, 1).getDay();
        const index = first + day - 1;
        const [row, col] = [Math.floor(index / 7), index % 7];
        const panelX = rect.x;
        const panelY = rect.bottom + 4;
        // Layout: 8px padding, 20px header, 4px margin, 14px weekday row, then 22px rows.
        const cellX = panelX + 8 + col * 26 + 12;
        const cellY = panelY + 32 + 16 + row * 22 + 10;
        await click(cellX, cellY);
        const pad = (n: number) => String(n).padStart(2, "0");
        equal(input.value, `${year}-${pad(month + 1)}-${pad(day)}`);
      } finally {
        input.remove();
      }
    } }, { name: "Forms · Native datetime-local input picks a calendar day with its time", timeoutMs: 8000, async run(signal: AbortSignal) {
      using bench = await Bench.connect(socket);
      const input = document.createElement("input");
      input.setAttribute("type", "datetime-local");
      input.value = "2024-06-15T10:30";
      input.style.cssText = "position:fixed;left:26px;top:460px;width:170px;height:22px;z-index:30";
      document.body.append(input);
      const frames = async () => {
        await untilFrame(signal);
        await untilFrame(signal);
      };
      const click = async (x: number, y: number) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "click", x, y } }, 900);
        equal(reply.injected, true);
        await frames();
      };
      try {
        const rect = input.getBoundingClientRect();
        await click(rect.right - 8, rect.y + rect.height / 2);
        // The view opens on the value's month: June 2024 started on a Saturday (weekday 6).
        const index = 6 + 15 - 1;
        const [row, col] = [Math.floor(index / 7), index % 7];
        const panelX = rect.x;
        const panelY = rect.bottom + 4;
        await click(panelX + 8 + col * 26 + 12, panelY + 32 + 16 + row * 22 + 10);
        equal(input.value, "2024-06-15T10:30");
        // Selecting a day keeps the popup open for the time rows: stepping the hour commits live.
        // June 2024 needs six day rows (146px of grid); the time rows follow after a 4px margin.
        await click(panelX + 122, panelY + 32 + 146 + 4 + 9);
        equal(input.value, "2024-06-15T11:30");
      } finally {
        input.remove();
      }
    } }, { name: "Forms · Native time input steps its picker rows", timeoutMs: 8000, async run(signal: AbortSignal) {
      using bench = await Bench.connect(socket);
      const input = document.createElement("input");
      input.setAttribute("type", "time");
      input.value = "10:30";
      input.style.cssText = "position:fixed;left:26px;top:420px;width:100px;height:22px;z-index:30";
      document.body.append(input);
      const frames = async () => {
        await untilFrame(signal);
        await untilFrame(signal);
      };
      const click = async (x: number, y: number) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "click", x, y } }, 900);
        equal(reply.injected, true);
        await frames();
      };
      try {
        const rect = input.getBoundingClientRect();
        await click(rect.right - 8, rect.y + rect.height / 2);
        const panelX = rect.x;
        const panelY = rect.bottom + 4;
        // Rows: 8px padding plus 4px margin, 18px rows with 4px gaps; "+" ends the row at x+112.
        await click(panelX + 122, panelY + 8 + 4 + 9);
        equal(input.value, "11:30");
        await click(panelX + 122, panelY + 8 + 4 + 9 + 22);
        equal(input.value, "11:31");
      } finally {
        input.remove();
      }
    } }, { name: "Editing · Native vertical caret movement keeps its horizontal goal", timeoutMs: 5000, async run(signal: AbortSignal) {
      using bench = await Bench.connect(socket);
      const host = document.createElement("div");
      host.contentEditable = "true";
      host.style.cssText = "position:fixed;left:24px;top:300px;width:240px;font:16px monospace;line-height:20px;z-index:30;background:white";
      document.body.append(host);
      const texts = ["abcdefghijklmnopqrst", "abc", "abcdefghijklmnopqrst"].map((line) => {
        const row = document.createElement("div");
        const text = document.createTextNode(line);
        row.append(text);
        host.append(row);
        return text;
      });
      const key = async (text: string) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "key", text } }, 700);
        equal(reply.injected, true);
      };
      const frames = async () => {
        await untilFrame(signal);
        await untilFrame(signal);
      };
      try {
        host.focus();
        const selection = window.getSelection();
        selection.collapse(texts[0], 16);
        await frames();
        await key("down");
        await frames();
        equal([selection.focusNode === texts[1], selection.focusOffset], [true, 3], "the short line clamps the caret");
        await key("down");
        await frames();
        equal([selection.focusNode === texts[2], selection.focusOffset], [true, 16], "the next long line returns to the first x");
      } finally {
        host.remove();
      }
    } }, { name: "Forms · Native readonly inputs focus and select but reject edits", timeoutMs: 5000, async run(signal: AbortSignal) {
      using bench = await Bench.connect(socket);
      const input = document.createElement("input");
      input.value = "abc";
      input.setAttribute("readonly", "false");
      input.style.cssText = "position:fixed;left:26px;top:118px;width:90px;height:26px;z-index:30";
      document.body.append(input);
      const key = async (text: string) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "key", text } }, 700);
        equal(reply.injected, true);
      };
      const frames = async () => {
        await untilFrame(signal);
        await untilFrame(signal);
      };
      try {
        input.focus();
        equal(document.activeElement === input, true);
        await frames();
        await key("z");
        await frames();
        equal(input.value, "abc", "readonly text does not change even when the attribute value is false");
        input.removeAttribute("readonly");
        input.setSelectionRange(3, 3);
        await frames();
        await key("z");
        await frames();
        equal(input.value, "abcz");
      } finally {
        input.remove();
      }
    } }, { name: "Forms · Native number input filters typing and steps with arrows", timeoutMs: 8000, async run(signal: AbortSignal) {
      using bench = await Bench.connect(socket);
      const number = document.createElement("input");
      number.setAttribute("type", "number");
      number.id = "compat-number";
      number.style.cssText = "position:fixed;left:26px;top:150px;width:90px;height:26px;z-index:30";
      document.body.append(number);
      let lastNativeInput: unknown;
      const key = async (text: string) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, diagnostics: true, input: { kind: "key", text } }, 700);
        equal(reply.injected, true);
        lastNativeInput = (reply.diagnostics as { after?: { nativeInput?: unknown } } | undefined)?.after?.nativeInput;
      };
      const frames = async () => {
        await untilFrame(signal);
        await untilFrame(signal);
      };
      try {
        number.focus();
        equal(document.activeElement === number, true);
        await frames();
        await key("a");
        await frames();
        equal(number.value, "");
        for (const [text, expected, badInput, hostExpected] of [
          ["1", "1", false, "1"],
          [".", "1", false, "1."],
          [".", "1", false, "1."],
          ["5", "1.5", false, "1.5"],
          ["e", "", true, "1.5e"],
          ["x", "", true, "1.5e"],
          ["-", "", true, "1.5e-"],
          ["2", "1.5e-2", false, "1.5e-2"],
        ] as const) {
          await key(text);
          await frames();
          equal((lastNativeInput as { value?: unknown } | undefined)?.value, hostExpected, "native visible text");
          equal(number.value, expected);
          equal(number.validity?.badInput, badInput);
        }
      } finally {
        number.remove();
      }

      const stepping = document.createElement("input");
      stepping.setAttribute("type", "number");
      stepping.setAttribute("min", "1");
      stepping.setAttribute("max", "8");
      stepping.setAttribute("step", "2");
      stepping.value = "2";
      stepping.style.cssText = "position:fixed;left:26px;top:184px;width:90px;height:26px;z-index:30";
      document.body.append(stepping);
      try {
        stepping.focus();
        equal(document.activeElement === stepping, true);
        await frames();
        for (const [arrow, expected] of [["up", "3"], ["up", "5"], ["up", "7"], ["up", "7"], ["down", "5"]]) {
          await key(arrow);
          await frames();
          equal(stepping.value, expected);
        }
        let spinClicks = 0;
        stepping.addEventListener("click", () => spinClicks++);
        const spinBox = stepping.getBoundingClientRect();
        const spinnerClick = async (up: boolean) => {
          const reply = await bench.cmd({
            cmd: "input", acknowledge: true,
            input: { kind: "click", x: spinBox.x + spinBox.width - 7, y: spinBox.y + (up ? 7 : spinBox.height - 7) },
          }, 700);
          equal(reply.injected, true);
        };
        await spinnerClick(true);
        await frames();
        equal(stepping.value, "7", "the upper spinner button steps up");
        await spinnerClick(false);
        await frames();
        equal(stepping.value, "5", "the lower spinner button steps down");
        equal(spinClicks, 2, "spinner clicks still target the input");
      } finally {
        stepping.remove();
      }

      const unspun = document.createElement("input");
      unspun.setAttribute("type", "number");
      unspun.value = "5";
      unspun.style.cssText = "position:fixed;left:280px;top:92px;width:90px;height:26px;z-index:30;appearance:none";
      document.body.append(unspun);
      try {
        unspun.focus();
        await frames();
        const box = unspun.getBoundingClientRect();
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "click", x: box.x + box.width - 7, y: box.y + 7 } }, 700);
        equal(reply.injected, true);
        await frames();
        equal(unspun.value, "5", "appearance:none removes the number spinner");
      } finally {
        unspun.remove();
      }

      const slider = document.createElement("input");
      slider.setAttribute("type", "range");
      slider.setAttribute("min", "0");
      slider.setAttribute("max", "10");
      slider.setAttribute("step", "3");
      slider.value = "6";
      slider.style.cssText = "position:fixed;left:26px;top:218px;width:120px;height:24px;z-index:30";
      document.body.append(slider);
      try {
        slider.focus();
        equal(document.activeElement === slider, true);
        await frames();
        for (const [arrow, expected] of [["up", "9"], ["up", "9"], ["down", "6"]]) {
          await key(arrow);
          await frames();
          equal(slider.value, expected);
        }
      } finally {
        slider.remove();
      }

      const buttonInputs = ["submit", "reset", "button"].map((type, i) => {
        const input = document.createElement("input");
        input.setAttribute("type", type);
        if (type === "button") input.value = "Go";
        input.style.cssText = `position:fixed;left:520px;top:${120 + i * 28}px;z-index:30`;
        document.body.append(input);
        return input;
      });
      try {
        await frames();
        const widths = buttonInputs.map((input) => Math.round(input.getBoundingClientRect().width));
        equal(widths[0] > widths[1] && widths[1] > widths[2], true);
        buttonInputs[2].focus();
        await key("x");
        await frames();
        const reply = await bench.cmd({ cmd: "query", selector: "input[type=button]" }, 700);
        equal((reply.rect as { value?: unknown } | null)?.value, "Go");
        equal(buttonInputs[2].value, "Go");
      } finally {
        buttonInputs.forEach((input) => input.remove());
      }

      const color = document.createElement("input");
      color.setAttribute("type", "color");
      color.value = "#12ab34";
      color.style.cssText = "position:fixed;left:520px;top:214px;z-index:30";
      document.body.append(color);
      try {
        await frames();
        equal(Math.round(color.getBoundingClientRect().width), 50);
        equal(Math.round(color.getBoundingClientRect().height), 27);
        color.focus();
        await key("x");
        await frames();
        const reply = await bench.cmd({ cmd: "query", selector: "input[type=color]" }, 700);
        equal((reply.rect as { value?: unknown } | null)?.value, "#12ab34");
        equal(color.value, "#12ab34");
      } finally {
        color.remove();
      }

      const date = document.createElement("input");
      date.setAttribute("type", "date");
      date.setAttribute("min", "2024-01-10");
      date.setAttribute("step", "2");
      document.body.append(date);
      try {
        date.value = "2023-02-29";
        equal(date.value, "");
        date.value = "2024-01-11";
        equal(date.validity?.stepMismatch, true);
        date.stepUp();
        equal(date.value, "2024-01-12");
        equal(date.valueAsNumber, Date.UTC(2024, 0, 12));
        equal(date.valueAsDate?.toISOString(), "2024-01-12T00:00:00.000Z");
        date.valueAsDate = new Date(Date.UTC(2024, 1, 3));
        equal(date.value, "2024-02-03");
      } finally {
        date.remove();
      }

      const temporals = Object.fromEntries(["month", "week", "time", "datetime-local"].map((type) => {
        const input = document.createElement("input");
        input.setAttribute("type", type);
        document.body.append(input);
        return [type, input];
      })) as Record<string, HTMLInputElement>;
      try {
        temporals.month.value = "2024-02";
        equal(temporals.month.valueAsNumber, 649);
        temporals.week.value = "2020-W53";
        equal(temporals.week.value, "2020-W53");
        temporals.week.value = "2021-W53";
        equal(temporals.week.value, "");
        temporals.time.value = "23:59:59.999";
        equal(temporals.time.valueAsNumber, 86399999);
        temporals["datetime-local"].value = "2024-01-01 12:30";
        equal(temporals["datetime-local"].value, "2024-01-01T12:30");
        temporals["datetime-local"].stepUp();
        equal(temporals["datetime-local"].value, "2024-01-01T12:31");
      } finally {
        Object.values(temporals).forEach((input) => input.remove());
      }

      const intrinsic = ["text", "number", "file"].map((type, i) => {
        const input = document.createElement("input");
        input.setAttribute("type", type);
        input.style.cssText = `position:fixed;left:280px;top:${120 + i * 28}px;z-index:30`;
        document.body.append(input);
        return input;
      });
      try {
        await frames();
        const widths = intrinsic.map((input) => input.getBoundingClientRect().width);
        equal(widths.map((w) => Math.round(w)).join(","), "176,176,253");
      } finally {
        intrinsic.forEach((input) => input.remove());
      }

      const area = document.createElement("textarea");
      area.style.cssText = "position:fixed;left:26px;top:252px;width:100px;height:50px;z-index:30";
      document.body.append(area);
      try {
        await frames();
        const box = area.getBoundingClientRect();
        const gripX = box.x + box.width - 7;
        const gripY = box.y + box.height - 7;
        for (const input of [
          { kind: "mousedown", x: gripX, y: gripY },
          { kind: "move", x: gripX + 30, y: gripY + 20, button: "left" },
        ]) {
          const reply = await bench.cmd({ cmd: "input", acknowledge: true, input }, 700);
          equal(reply.injected, true);
        }
        await frames();
        equal(area.style.width, "130px");
        equal(area.style.height, "70px");
        const resized = area.getBoundingClientRect();
        equal(Math.round(resized.width), 130);
        equal(Math.round(resized.height), 70);
        const up = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "mouseup", x: gripX + 30, y: gripY + 20 } }, 700);
        equal(up.injected, true);
      } finally {
        area.remove();
        bench.close();
      }
    } }] : []),
    { name: "Forms · Number inputs validate the step lattice", run() {
      const number = document.createElement("input");
      number.setAttribute("type", "number");
      number.setAttribute("min", "1");
      number.setAttribute("max", "8");
      number.setAttribute("step", "2");
      number.value = "4";
      document.body.append(number);
      try {
        equal(number.validity?.stepMismatch, true);
        equal(number.validationMessage, "Please enter a valid value. The two nearest valid values are 3 and 5.");
        number.value = "7.5";
        equal(number.validationMessage, "Please enter a valid value. The nearest valid value is 7.");
        number.value = "5";
        equal(number.validity?.valid, true);
        number.value = "+5";
        equal(number.value, "", "a scripted invalid number write becomes empty");
        number.value = "05";
        equal(number.value, "05", "valid number spelling is preserved");
      } finally {
        number.remove();
      }
    } },
    { name: "Forms · File inputs expose FileList and filename value rules", run() {
      const input = document.createElement("input");
      input.setAttribute("type", "file");
      document.body.append(input);
      try {
        equal(input.value, "");
        equal(input.getAttribute("type"), "file");
        if (input.files == null) throw new Error("file input exposes no FileList");
        equal(input.files?.length, 0);
        equal(input.files instanceof FileList, true);
        equal(input.files?.item(0), null);
        equal(input.selectionStart, null);
        let message = "";
        try { input.value = "secret.txt"; } catch (error) { message = (error as Error).name; }
        equal(message, "InvalidStateError");
        equal(input.value, "");
        input.files = new DataTransfer().files;
        equal(input.files?.length, 0);
        try { input.files = [] as unknown as FileList; equal(true, false, "a plain array is not a FileList"); }
        catch (error) { equal((error as Error).name, "TypeError"); }
      } finally {
        input.remove();
      }
    } },
    { name: "Forms · Number and range inputs expose browser stepper methods", run() {
      const number = document.createElement("input");
      number.setAttribute("type", "number");
      number.setAttribute("min", "1");
      number.setAttribute("max", "8");
      number.setAttribute("step", "2");
      const range = document.createElement("input");
      range.setAttribute("type", "range");
      range.setAttribute("min", "0");
      range.setAttribute("max", "10");
      range.setAttribute("step", "3");
      document.body.append(number, range);
      try {
        number.value = "4";
        number.stepUp!();
        equal(number.value, "5");
        number.stepUp!(3);
        equal(number.value, "7", "the off-lattice maximum itself is not a step");
        number.stepDown!(2);
        equal(number.value, "3");
        number.value = "9";
        number.stepUp!();
        equal(number.value, "9", "an aligned value past max does not step backwards");
        number.value = "10";
        number.stepUp!();
        equal(number.value, "7", "a mismatched value consumes its upward snap first");
        range.value = "200";
        equal(range.value, "9", "range sanitization uses the last lattice point inside max");
        range.stepUp!();
        equal(range.value, "9");
        range.stepDown!();
        equal(range.value, "6");
      } finally {
        number.remove();
        range.remove();
      }
    } },
    { name: "Forms · FormData uses associated controls in document order", run() {
      const sample = document.createElement("section");
      sample.innerHTML = `
        <input form="compat-form" name="item" value="before">
        <form id="compat-form">
          <input name="item" value="inside">
          <input name="item" form="elsewhere" value="excluded">
          <fieldset disabled><legend><input name="item" value="legend"></legend><input name="item" value="disabled"></fieldset>
          <input name="enabled" type="checkbox" checked>
        </form>
        <input form="compat-form" name="item" value="after">`;
      document.body.append(sample);
      try {
        const form = sample.querySelector("form")!;
        const data = new FormData(form);
        equal(data.getAll("item"), ["before", "inside", "legend", "after"]);
        equal(data.get("enabled"), "on");
      } finally {
        sample.remove();
      }
    } },
    ...(socket ? [{ name: "Forms · A disabled fieldset restyles both legends when their order changes", timeoutMs: 3000, async run() {
      const bench = await Bench.connect(socket);
      const png = join(captureDir(socket), "compat-disabled-legend.png");
      const sheet = document.createElement("style");
      sheet.textContent = `.compat-disabled-legend button:enabled { background: #118a5d; }
        .compat-disabled-legend button:disabled { background: #2354b8; }`;
      const group = document.createElement("fieldset");
      group.className = "compat-disabled-legend";
      group.disabled = true;
      group.style.cssText = "position:fixed;top:84px;left:26px;width:155px;z-index:30;background:white";
      group.innerHTML = `<legend><button style="display:block;width:125px;height:30px;border:0">Legend</button></legend>
        <legend><button style="display:block;width:125px;height:30px;border:0">Legend</button></legend>`;
      const [first, second] = Array.from(group.querySelectorAll("button"));
      const colors = async () => {
        const points = [first, second].map((button) => button.getBoundingClientRect());
        const reply = await bench.cmd({ cmd: "screenshot", path: png }, 700);
        if (!reply.screenshot) throw new Error(String(reply.error ?? "GPUiJS frame capture failed"));
        const frame = decodePng(new Uint8Array(await Bun.file(png).arrayBuffer()));
        const scale = devicePixelRatio;
        return points.map((point) => {
          const offset = (Math.floor((point.top + 5) * scale) * frame.width + Math.floor((point.left + 5) * scale)) * 4;
          return Array.from(frame.data.subarray(offset, offset + 4));
        });
      };
      const enabled = [17, 138, 93, 255];
      const disabled = [35, 84, 184, 255];
      document.head.append(sheet);
      document.body.append(group);
      try {
        equal(await colors(), [enabled, disabled]);
        group.prepend(second.parentElement!);
        equal([first.matches(":disabled"), second.matches(":enabled")], [true, true]);
        equal(second.getBoundingClientRect().top < first.getBoundingClientRect().top, true);
        equal(await colors(), [disabled, enabled]);
        group.disabled = false;
        equal(await colors(), [enabled, enabled]);
      } finally {
        bench.close();
        await unlink(png).catch(() => {});
        group.remove();
        sheet.remove();
      }
    } }, { name: "Forms · Disabled descendants reject native and scripted activation", timeoutMs: 3000, async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const form = document.createElement("form");
      form.style.cssText = "position:fixed;top:84px;left:26px;width:195px;z-index:30;background:white";
      form.innerHTML = `<label for="compat-disabled-check">Check label</label><fieldset disabled>
        <button style="display:block;height:28px">Submit</button>
        <input id="compat-disabled-check" type="checkbox" style="display:block;width:22px;height:22px">
        <input type="text" value="Original" style="display:block;height:28px">
        <input type="range" value="20" style="display:block;width:150px;height:24px"></fieldset>`;
      const group = form.querySelector("fieldset")!;
      const button = form.querySelector("button")!;
      const check = form.querySelector<HTMLInputElement>("input[type=checkbox]")!;
      const input = form.querySelector<HTMLInputElement>("input[type=text]")!;
      const slider = form.querySelector<HTMLInputElement>("input[type=range]")!;
      let clicks = 0;
      let submits = 0;
      button.addEventListener("click", () => { clicks++; });
      form.addEventListener("submit", (event) => { submits++; event.preventDefault(); });
      const inject = async (input: Record<string, unknown>) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input }, 600);
        equal(reply.injected, true);
      };
      const click = (element: HTMLElement, proportion = 0.5) => {
        const box = element.getBoundingClientRect();
        return inject({ kind: "click", x: box.left + box.width * proportion, y: box.top + box.height / 2 });
      };
      document.body.append(form);
      try {
        button.click();
        equal([clicks, submits], [0, 0]);
        await click(button);
        await click(check);
        await click(form.querySelector("label")!);
        await click(slider, 0.9);
        await click(input);
        await inject({ kind: "key", text: "x" });
        await untilFrame(signal);
        equal([clicks, submits, check.checked, slider.value, input.value], [0, 0, false, "20", "Original"]);
        equal(document.activeElement === input, false);

        group.disabled = false;
        await click(button);
        await click(input);
        while (document.activeElement !== input) await untilFrame(signal);
        equal([clicks, submits], [1, 1]);
        group.disabled = true;
        input.getBoundingClientRect();
        while (document.activeElement === input) await untilFrame(signal);
        await inject({ kind: "key", text: "y" });
        equal(input.value, "Original");
      } finally {
        bench.close();
        form.remove();
      }
    } }, { name: "Forms · The native select skips a disabled option group", async run(signal: AbortSignal) {
      const bench = await Bench.connect(socket);
      const select = document.createElement("select");
      select.style.cssText = "position:fixed;top:148px;left:26px;width:155px;height:28px;z-index:30";
      select.innerHTML = `<optgroup label="Group" disabled><option value="blocked">Blocked</option></optgroup>
        <option value="ready">Ready</option>`;
      const changes: string[] = [];
      select.addEventListener("change", () => changes.push(select.value));
      document.body.append(select);
      const click = async (x: number, y: number) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "click", x, y } }, 600);
        equal(reply.injected, true);
      };
      try {
        equal(select.value, "ready");
        const box = select.getBoundingClientRect();
        const x = box.left + 12;
        await click(x, box.top + 12);
        await untilFrame(signal);
        await click(x, box.bottom + 12);
        await untilFrame(signal);
        equal([select.value, changes], ["ready", []]);

        select.querySelector("optgroup")!.disabled = false;
        select.getBoundingClientRect();
        await click(x, box.bottom + 12);
        while (!changes.length) await untilFrame(signal);
        equal([select.value, changes], ["blocked", ["blocked"]]);
      } finally {
        bench.close();
        select.remove();
      }
    } }] : []),
    { name: "Forms · FormData includes the submitter and emits formdata", run() {
      const sample = document.createElement("form");
      sample.innerHTML = '<button name="action" value="save">Save</button><button name="action" value="cancel">Cancel</button>';
      const save = sample.querySelector<HTMLButtonElement>("button")!;
      let heard: FormData | undefined;
      sample.addEventListener("formdata", (event) => {
        heard = (event as FormDataEvent).formData;
        heard.append("source", "listener");
      });
      const result = new FormData(sample, save);
      equal(result.getAll("action"), ["save"]);
      equal(result.get("source"), "listener");
      equal(heard === result, true);
      const outside = document.createElement("button");
      let belongsToForm = false;
      try { new FormData(sample, outside); } catch (error) {
        belongsToForm = error instanceof DOMException && error.name === "NotFoundError";
      }
      equal(belongsToForm, true);
    } },
    { name: "Forms · FormData serializes selected, enabled options", run() {
      const sample = document.createElement("form");
      sample.innerHTML = '<select name="tags" multiple><option selected value="original">One</option><option value="unchecked">Two</option><optgroup disabled><option selected value="disabled">Three</option></optgroup><option selected> Four </option></select>';
      sample.querySelector("option")!.value = "updated";
      equal(new FormData(sample).getAll("tags"), ["updated", "Four"]);
    } },
    { name: "Forms · Preserve the selected text", run() {
      const previous = filter.value;
      try {
        filter.value = "rendering";
        filter.setSelectionRange(1, 4);
        equal(filter.value.slice(filter.selectionStart ?? 0, filter.selectionEnd ?? 0), "end");
      } finally {
        filter.value = previous;
      }
    } },
    { name: "Overlays · Open and close a modal dialog", run() {
      requireMethod(dialog, "showModal", "HTMLDialogElement.showModal");
      dialog.showModal();
      try {
        equal(dialog.open, true);
      } finally {
        dialog.close();
      }
      equal(dialog.open, false);
    } },
    { name: "Storage · Round-trip session data", run() {
      const key = "gpuijs-compatibility-lab";
      sessionStorage.setItem(key, "renderer");
      try {
        equal(sessionStorage.getItem(key), "renderer");
      } finally {
        sessionStorage.removeItem(key);
      }
    } },
  ];
}
