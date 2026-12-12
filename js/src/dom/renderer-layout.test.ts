import { commitOps, hostId, isFrame, isOp, lastSetProps, opsOf, requireOp, requireValue } from "../../test-validation.ts";
import type { AppFrame } from "../protocol/messages.ts";
import { waitForRender as tick, captureRender as setup, testListener, testGlobals, type TestEvent, h } from "../../test-fixtures.ts";
import type { HostElement } from "./host-node.ts";
import { expect, test } from "bun:test";
import { createHead } from "./head.ts";
import { createRenderer, sameProps } from "./renderer.ts";

test("props wire the same when only handlers, children or style objects are new", () => {
  const a = { className: "row", style: { padding: 8 }, onClick() {}, children: "a" };
  expect(sameProps(a, { className: "row", style: { padding: 8 }, onClick() {}, children: "b" })).toBe(true);
  expect(sameProps(a, { ...a, className: "row on" })).toBe(false);
  expect(sameProps(a, { ...a, style: { padding: 9 } })).toBe(false);
  expect(sameProps(a, { ...a, onClick: undefined })).toBe(false);
  expect(sameProps(a, { ...a, "data-state": "open" })).toBe(false);
});

test("React-rendered <style> elements style the window while mounted", async () => {
  const sent: AppFrame[] = [];
  const send = (msg: AppFrame) => sent.push(msg);
  const r = createRenderer(send, createHead(send));
  const css = (text: string) => h("style", { dangerouslySetInnerHTML: { __html: text } });
  r.render(h("div", null, css("a{}")));
  await tick();
  r.render(h("div", null, css("b{}")));
  await tick();
  r.render(h("div"));
  await tick();
  expect(sent.filter(isFrame("styles")).map((m) => m.sheets)).toEqual([["a{}"], ["b{}"], []]);
});

test("ResizeObserver asks the host to measure and reports host sizes", async () => {
  let node!: HostElement;
  const { r, sent } = setup(h("div", { ref: (n) => (node = n) }));
  await tick();
  const seen: ResizeObserverEntry[] = [];
  const ro = new r.ResizeObserver((entries) => seen.push(entries[0]));
  ro.observe(node as unknown as Element);
  expect(commitOps(sent.at(-1))).toEqual([{ set: [hostId(node), expect.objectContaining({ measure: true })] }]);
  r.dispatch({ t: "event", type: "resize", id: node.hid, rect: { x: 1, y: 2, width: 30, height: 40, padding: [2, 4, 6, 8], border: [1, 2, 3, 4], scale: 2.5 } });
  r.dispatch({ t: "event", type: "resize", id: node.hid, rect: { x: 5, y: 2, width: 30, height: 40, padding: [2, 4, 6, 8], border: [1, 2, 3, 4], scale: 2.5 } });
  expect(seen.map((e) => e.contentRect.width)).toEqual([12]); // a move alone is not a resize
  expect(seen[0].contentRect).toMatchObject({ x: 8, y: 2, height: 28 });
  expect(seen[0].borderBoxSize).toEqual([{ inlineSize: 30, blockSize: 40 }]);
  expect(seen[0].contentBoxSize).toEqual([{ inlineSize: 12, blockSize: 28 }]);
  expect(seen[0].devicePixelContentBoxSize).toEqual([{ inlineSize: 30, blockSize: 70 }]);
  // Physical sizes use the host's laid-out edges, so fractional CSS edges don't produce fractional pixels.
  r.dispatch({ t: "event", type: "resize", id: node.hid, rect: { x: 1, y: 2, width: 30, height: 20, padding: [0.2, 0.3, 0.2, 0.3], border: [0, 0, 0, 0], layoutPadding: [0.4, 0.4, 0.4, 0.4], layoutBorder: [0, 0, 0, 0], scale: 2.5, deviceContentWidth: 72, deviceContentHeight: 47 } });
  expect(seen.at(-1)!.contentBoxSize).toEqual([{ inlineSize: 29.4, blockSize: 19.6 }]);
  expect(seen.at(-1)!.devicePixelContentBoxSize).toEqual([{ inlineSize: 72, blockSize: 47 }]);
  expect(node.getBoundingClientRect()).toMatchObject({ left: 1, top: 2, right: 31, bottom: 22 });
  // The host's rect is the border box; client sizes leave the borders out.
  r.dispatch({ t: "event", type: "resize", id: node.hid, rect: { x: 5, y: 2, width: 30, height: 40, border: [1, 2, 3, 4] } });
  expect([node.offsetWidth, node.clientWidth, node.clientHeight]).toEqual([30, 24, 36]);
  // Client sizes subtract the same laid-out border the host added to the border box.
  r.dispatch({ t: "event", type: "resize", id: node.hid, rect: { x: 5, y: 2, width: 30, height: 40, border: [0.25, 0.25, 0.25, 0.25], layoutBorder: [0, 0, 0, 1] } });
  expect([node.clientLeft, node.clientWidth, node.clientHeight]).toEqual([1, 29, 40]);
  ro.disconnect();
  expect(requireOp(commitOps(sent.at(-1))[0], "set")[1].measure).toBeUndefined();
});

test("a newer scroll moves a client rect in the scroller's viewport axes", async () => {
  let scroller!: HostElement, box!: HostElement;
  const { r } = setup(h("div", { ref: (node) => (scroller = node) }, h("div", { ref: (node) => (box = node) })));
  await tick();
  const report = {
    x: 100, y: 100, width: 40, height: 20, layoutFrame: 1,
    viewportTransform: [0, -2, 2, 0, 300, -100],
    scrollAncestors: [[hostId(scroller), 0, 10, [[2, 0], [0, 2]]]],
  } as const;
  r.dispatch({ type: "resize", id: box.hid, rect: report });
  expect(box.getBoundingClientRect()).toMatchObject({ x: 60, y: 100, width: 40, height: 80 });

  r.dispatch({ type: "scroll", id: scroller.hid, scrollLeft: 3, scrollTop: 15, layoutFrame: 2 });
  expect(box.getBoundingClientRect()).toMatchObject({ x: 54, y: 90 });
  expect(r.measureElements([box as unknown as Element])[0]).toMatchObject({ x: 54, y: 90 });
  expect(box.laidOut()).toMatchObject({ x: 97, y: 95, width: 40, height: 20 });

  r.dispatch({ type: "resize", id: box.hid, rect: {
    ...report, x: 97, y: 95, layoutFrame: 2,
    viewportTransform: [0, -2, 2, 0, 284, -104],
    scrollAncestors: [[hostId(scroller), 3, 15, [[2, 0], [0, 2]]]],
  } });
  expect(box.getBoundingClientRect()).toMatchObject({ x: 54, y: 90 });
});

test("page coordinates follow the scrolled page, as <body>'s rect reports it", async () => {
  let box!: HostElement;
  const { r } = setup(h("div", { ref: (n) => (box = n) }));
  await tick();
  const seen: unknown[] = [];
  box.addEventListener("mousemove", testListener((e: TestEvent) => seen.push([e.clientY, e.pageY])));
  r.dispatch({ t: "event", type: "resize", id: 1, rect: { x: 0, y: -500, width: 800, height: 3000 } });
  r.dispatch({ t: "event", type: "mousemove", id: box.hid, clientX: 10, clientY: 40 });
  expect(seen).toEqual([[40, 540]]);
});

test("onMouseMove hears every move with coordinates, and its element is measured", async () => {
  const seen: unknown[] = [];
  let chart!: HostElement;
  const { r, sent } = setup(h("div", { ref: (n) => (chart = n), onMouseMove: (e) => seen.push(e.clientX) }));
  await tick();
  expect(requireOp(commitOps(sent[0]).find(isOp("el")), "el")[2]).toMatchObject({ events: ["mousemove"], measure: true });
  r.dispatch({ t: "event", type: "mousemove", id: chart.hid, clientX: 3 });
  r.dispatch({ t: "event", type: "mousemove", id: chart.hid, clientX: 7 });
  expect(seen).toEqual([3, 7]);
});

test("imperative style writes reach the host over React's style, and offsets come from rects", async () => {
  let outer!: HostElement, inner!: HostElement;
  const { r, sent } = setup(
    h("div", { ref: (n) => (outer = n), style: { position: "fixed", left: 1 } }, h("div", { ref: (n) => (inner = n) })),
  );
  await tick();
  outer.style.left = "12px";
  outer.style.setProperty("min-width", "40px");
  expect(outer.style.minWidth).toBe("40px");
  await tick();
  expect(lastSetProps(opsOf(sent), outer.hid)?.style).toBe("position:fixed;left:12px;min-width:40px");
  r.dispatch({ t: "event", type: "resize", id: outer.hid, rect: { x: 10, y: 20, width: 100, height: 50 } });
  r.dispatch({ t: "event", type: "resize", id: inner.hid, rect: { x: 14, y: 26, width: 50, height: 10 } });
  expect([inner.offsetTop, inner.offsetLeft, inner.offsetParent]).toEqual([6, 4, outer]);
});

test("style.cssText reads and replaces the imperative style, as vaul saves and restores it", async () => {
  let el!: HostElement;
  const { sent } = setup(h("div", { ref: (n) => (el = n) }));
  await tick();
  const saved = el.style.cssText;
  Object.assign(el.style, { transform: "translate3d(10px, 0, 0)", transition: "none" });
  expect(el.style.cssText).toBe("transform:translate3d(10px, 0, 0);transition:none");
  await tick();
  const last = () => requireValue(lastSetProps(opsOf(sent), el.hid), "updated wire props");
  expect(last().style).toBe("transform:translate3d(10px, 0, 0);transition:none");
  el.style.cssText = saved;
  expect(el.style.transform).toBe("");
  await tick();
  expect(last().style).toBeUndefined();
});

test("a runtime style inserted into library DOM styles the whole document", async () => {
  let box!: HostElement;
  const sent: AppFrame[] = [];
  const sheets = createHead((msg) => sent.push(msg));
  const r = createRenderer((msg) => msg.t !== "settled" && sent.push(msg), sheets);
  r.render(h("div", { ref: (n) => (box = n) }));
  await tick();
  sent.length = 0;
  testGlobals.document = { head: sheets.head };
  const style = sheets.createStyle();
  style.textContent = ".xterm-rows{color:#fff}";
  box.appendChild(style);
  await tick();
  expect(style.parentNode).not.toBeNull();
  expect(sent.some((m) => m.t === "styles" && m.sheets!.includes(".xterm-rows{color:#fff}"))).toBe(true);
  delete testGlobals.document;
});

test("requestAnimationFrame runs when the host starts a frame, and pauses while the window is hidden", async () => {
  const { r, sent } = setup(h("div"));
  await tick();
  const seen: unknown[] = [];
  const asked = () => sent.filter(isFrame("frame")).length;
  const frame = () => r.dispatch({ t: "event", type: "frame", id: 0 });
  testGlobals.document = { dispatchEvent: (e: TestEvent) => seen.push(`${e.type} ${r.visibilityState()}`) };
  try {
    const times: unknown[] = [];
    r.requestAnimationFrame((t) => times.push(t));
    r.requestAnimationFrame((t) => times.push(t));
    r.cancelAnimationFrame(r.requestAnimationFrame(() => times.push("cancelled")));
    // One request to the host for all of them; they wait for its frame.
    expect(asked()).toBe(1);
    await tick();
    expect(times).toHaveLength(0);
    frame();
    // One frame for every callback, at one timestamp.
    expect(times).toHaveLength(2);
    expect(times[0]).toBe(times[1]);

    r.dispatch({ t: "event", type: "visibilitychange", id: 0, hidden: true });
    expect(r.visibilityState()).toBe("hidden");
    r.requestAnimationFrame(() => times.push("after"));
    expect(asked()).toBe(1);
    frame();
    expect(times).toHaveLength(2);

    r.dispatch({ t: "event", type: "visibilitychange", id: 0, hidden: false });
    expect(asked()).toBe(2);
    frame();
    expect(times.at(-1)).toBe("after");
    expect(seen).toEqual(["visibilitychange hidden", "visibilitychange visible"]);
  } finally {
    delete testGlobals.document;
  }
});

test("a benchmark driver finds elements and hears when an input has been handled", async () => {
  const sent: AppFrame[] = [];
  const r = createRenderer((msg) => sent.push(msg));
  r.render(h("div", null, h("a", { href: "/calendar", style: { width: 40 } }, "Calendar")));
  await tick();
  r.dispatch({ t: "event", type: "benchQuery", id: 0, req: 1, selector: "a[href='/calendar']" });
  r.dispatch({ t: "event", type: "benchQuery", id: 0, req: 2, selector: ".missing" });
  r.dispatch({ t: "event", type: "benchSettle", id: 0, req: 3 });
  const replies = () => sent.filter(isFrame("bench"));
  expect(replies().map((m) => m.req)).toEqual([1, 2]);
  expect(replies()[0].rect).toMatchObject({ x: expect.any(Number), width: expect.any(Number) });
  expect(replies()[0]).toMatchObject({ viewport: { width: expect.any(Number), height: expect.any(Number) }, devicePixelRatio: expect.any(Number) });
  expect(replies()[1].rect).toBeNull();
  // Answered after the event's work, on a later task.
  await tick();
  expect(replies().at(-1)).toEqual({ t: "bench", req: 3 });
});

test("a style written by its CSS name reads back by its property name", async () => {
  let el!: HostElement;
  setup(h("div", { ref: (n) => (el = n) }));
  await tick();
  el.style["font-size"] = "12px";
  expect(el.style.fontSize).toBe("12px");
  expect(el.style.getPropertyValue("font-size")).toBe("12px");
  expect(el.style.cssText).toContain("font-size");
});

test("batch measurements request each row in one commit and preserve order", async () => {
  const { r, sent } = setup(h("div", null, h("div"), h("div")));
  await tick();
  const [first, second] = r.body.children[0].children;
  const firstElement = first as unknown as Element;
  const secondElement = second as unknown as Element;
  sent.length = 0;

  const foreign = createRenderer(() => {}).body as unknown as Element;
  expect(() => r.measureElements([firstElement, foreign])).toThrow("same GPUiJS window");
  expect(sent).toHaveLength(0);

  const rects = r.measureElements([secondElement, firstElement]);
  expect(sent).toHaveLength(1);
  const updates = commitOps(sent[0]).filter(isOp("set")).map(({ set: [id] }) => id);
  expect(updates).toEqual(expect.arrayContaining([first.hid, second.hid]));

  first.rect = { width: 200, height: 22 };
  second.rect = { width: 200, height: 44 };
  expect(rects).toHaveLength(2);
  expect(r.measureElements([secondElement, firstElement]).map((rect) => rect.height)).toEqual([44, 22]);
});

test("scroll extents request all missing child rects in one commit", async () => {
  let box!: HostElement;
  const { sent } = setup(h("div", { ref: (node) => (box = node) }, h("div"), h("div")));
  await tick();
  sent.length = 0;

  void box.scrollWidth;
  const [first, second] = box.children;
  expect(sent).toHaveLength(1);
  const measured = commitOps(sent[0]).filter(isOp("set")).map(({ set: [id] }) => id);
  expect(measured).toEqual(expect.arrayContaining([box.hid, first.hid, second.hid]));
});

test("native scroll extents do not request child measurements", async () => {
  let box!: HostElement;
  const { r, sent } = setup(h("div", { ref: (node) => (box = node) }, h("div"), h("div")));
  await tick();
  r.dispatch({ t: "event", type: "resize", id: box.hid, rect: {
    x: 0, y: 0, width: 130, height: 80, layoutBorder: [5, 5, 5, 5], scrollMax: [154, 144],
  } });
  sent.length = 0;
  expect([box.scrollWidth, box.scrollHeight]).toEqual([274, 214]);
  box.scrollTo({ left: 1000, top: 1000 });
  await tick();
  expect(opsOf(sent)).toEqual([{ scroll: [hostId(box), 154, 144] }]);
});

test("unchanged inline style writes do not dirty native layout", async () => {
  let node!: HostElement;
  setup(h("div", { ref: (value) => (node = value) }));
  await tick();

  node.style.height = "auto";
  expect(node.dom.stylesPending()).toBe(true);
  await tick();

  node.style.setProperty("height", "auto");
  node.style.removeProperty("margin");
  expect(node.dom.stylesPending()).toBe(false);
});

test("emptying a style property clears React's inline value for it too", async () => {
  let el!: HostElement;
  const { sent } = setup(h("div", { ref: (n) => (el = n), style: { position: "fixed", left: 0, top: 0 } }));
  await tick();
  el.style.left = ""; // Popper.js placing a tooltip by `right` instead
  el.style.right = "0";
  await tick();
  const style = requireOp(opsOf(sent).filter(isOp("set")).at(-1), "set")[1].style;
  expect(style).toContain("right:0");
  expect(style).not.toContain("left");
});

test("<html> keeps its class and attributes apart, and hears the system appearance", async () => {
  const { r, sent } = setup(h("div"));
  await tick();
  sent.length = 0;
  r.setRootClass("dark");
  r.setRootAttribute("data-mui-color-scheme", "dark");
  const html = () => requireValue(lastSetProps(opsOf(sent), 0), "updated root props");
  expect(html()).toMatchObject({ class: "dark", attrs: { "data-mui-color-scheme": "dark" } });
  r.setRootAttribute("data-mui-color-scheme", null);
  expect(html().class).toBe("dark");
  expect(html().attrs?.["data-mui-color-scheme"]).toBeUndefined();

  expect(r.prefersDark()).toBe(false);
  let heard = 0;
  globalThis.addEventListener?.("appearance", () => heard++);
  r.dispatch({ t: "event", id: 0, type: "appearance", dark: true });
  expect(r.prefersDark()).toBe(true);
  if (testGlobals.addEventListener) expect(heard).toBe(1);
});

test("scrollIntoView scrolls the nearest reported container into place", async () => {
  const { r, sent } = setup(h("div"));
  await tick();
  const box = r.createElement("div");
  const child = r.createElement("span");
  const spacer = r.createElement("div");
  box.appendChild(child);
  box.appendChild(spacer);
  r.body.appendChild(box);
  await tick();
  r.dispatch({ t: "event", type: "resize", id: box.hid, rect: { x: 0, y: 0, width: 100, height: 100 } });
  r.dispatch({ t: "event", type: "resize", id: child.hid, rect: { x: 0, y: 150, width: 10, height: 10 } });
  r.dispatch({ t: "event", type: "resize", id: spacer.hid, rect: { x: 0, y: 0, width: 10, height: 500 } });
  r.dispatch({ t: "event", type: "scroll", id: box.hid, scrollLeft: 0, scrollTop: 0, init: true });
  sent.length = 0;

  child.scrollIntoView({ block: "end" });
  expect(box.scrollTop).toBe(60);
  // Scrolling moves the content's host rects; the next reports carry the new positions.
  r.dispatch({ t: "event", type: "resize", id: child.hid, rect: { x: 0, y: 90, width: 10, height: 10 } });
  r.dispatch({ t: "event", type: "resize", id: spacer.hid, rect: { x: 0, y: -60, width: 10, height: 500 } });
  child.scrollIntoView({ block: "start" });
  expect(box.scrollTop).toBe(150);
  await tick();
  expect(opsOf(sent).filter(isOp("scroll"))).toEqual([
    { scroll: [hostId(box), 0, 60] },
    { scroll: [hostId(box), 0, 150] },
  ]);
});

test("scroll offsets project nested boxes but keep viewport-fixed boxes in place", async () => {
  const { r } = setup(h("div", { id: "outer" },
    h("div", { id: "inner" }, h("div", { id: "row" })),
    h("div", { id: "fixed", style: { position: "fixed" } }),
  ));
  await tick();
  const outer = r.body.querySelector("#outer")!;
  const inner = r.body.querySelector("#inner")!;
  const row = r.body.querySelector("#row")!;
  const fixed = r.body.querySelector("#fixed")!;
  r.dispatch({ type: "resize", id: row.hid, rect: {
    x: 10, y: 80, width: 20, height: 30, layoutFrame: 3,
    scrollAncestors: [[hostId(inner), 0, 10], [hostId(outer), 0, 15]],
  } });
  r.dispatch({ type: "resize", id: fixed.hid, rect: {
    x: 5, y: 6, width: 20, height: 20, layoutFrame: 3, scrollAncestors: [],
  } });
  r.dispatch({ type: "scroll", id: outer.hid, scrollLeft: 0, scrollTop: 15, layoutFrame: 3, init: true });
  r.dispatch({ type: "scroll", id: inner.hid, scrollLeft: 0, scrollTop: 10, layoutFrame: 3, init: true });
  r.dispatch({ type: "scroll", id: inner.hid, scrollLeft: 0, scrollTop: 25, layoutFrame: 4 });
  r.dispatch({ type: "scroll", id: outer.hid, scrollLeft: 2, scrollTop: 45, layoutFrame: 4 });

  expect(row.getBoundingClientRect()).toMatchObject({ x: 8, y: 35 });
  expect(fixed.getBoundingClientRect()).toMatchObject({ x: 5, y: 6 });
  expect(row.rect?.y).toBe(80); // Scrolling leaves the cached measurement intact.
});

test("a sync rectangle already includes scroll reports queued on the socket", async () => {
  const { r } = setup(h("div", { id: "scroll" }, h("div", { id: "row" })));
  await tick();
  const scroll = r.body.querySelector("#scroll")!;
  const row = r.body.querySelector("#row")!;
  const position = (y: number, offset: number, frame: number) => ({
    x: 0, y, width: 20, height: 30, layoutFrame: frame,
    scrollAncestors: [[hostId(scroll), 0, offset]] as const,
  });

  r.dispatch({ type: "scroll", id: scroll.hid, scrollLeft: 0, scrollTop: 0, layoutFrame: 1, init: true });
  r.dispatch({ type: "resize", id: row.hid, rect: position(30, 50, 3), sync: true });
  r.dispatch({ type: "scroll", id: scroll.hid, scrollLeft: 0, scrollTop: 20, layoutFrame: 2 });
  r.dispatch({ type: "resize", id: row.hid, rect: position(60, 20, 2) });
  r.dispatch({ type: "scroll", id: scroll.hid, scrollLeft: 0, scrollTop: 50, layoutFrame: 3 });
  expect(row.getBoundingClientRect().y).toBe(30);

  r.dispatch({ type: "scroll", id: scroll.hid, scrollLeft: 0, scrollTop: 60, layoutFrame: 4 });
  expect(row.getBoundingClientRect().y).toBe(20);
});

test("a detached node does not expose its previously measured box", () => {
  const r = createRenderer(() => {}, createHead(() => {}));
  const node = r.createElement("div");
  r.body.append(node);
  const rect = { x: 6, y: 8, width: 30, height: 18 };
  r.dispatch({ t: "event", type: "resize", id: node.hid, rect });
  expect([node.getBoundingClientRect().width, node.offsetWidth, node.getClientRects().length]).toEqual([30, 30, 1]);
  node.remove();
  expect([node.getBoundingClientRect().width, node.offsetWidth, node.getClientRects().length]).toEqual([0, 0, 0]);
  r.body.append(node);
  r.dispatch({ t: "event", type: "resize", id: node.hid, rect });
  expect([node.getBoundingClientRect().width, node.offsetWidth, node.getClientRects().length]).toEqual([30, 30, 1]);
});
