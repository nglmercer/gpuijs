import { commitOps, elementOp, hostId, isFrame, isOp, lastSetProps, lastWireProps, opsOf, requireOp, requireValue } from "../../test-validation.ts";
import type { AppFrame } from "../protocol/messages.ts";
import { waitForRender as tick, captureRender as setup, testListener, testGlobals, type TestEvent, h } from "../../test-fixtures.ts";
import type { HostElement } from "./host-node.ts";
import type { ReactNode } from "react";
import { expect, test } from "bun:test";
import { useState } from "react";
import { createRenderer } from "./renderer.ts";

test("React mouse transitions keep pointer capture until the last button is released", async () => {
  let handle!: HostElement, outside!: HostElement;
  const seen: [string, number, number][] = [];
  const record = ({ type, button, buttons }: TestEvent) => seen.push([type, button, buttons]);
  const { r } = setup(h("div", null,
    h("button", {
      ref: (node) => (handle = node),
      onPointerDown(event) {
        event.currentTarget.setPointerCapture?.(1);
        record(event);
      },
      onPointerMove: record,
      onPointerUp: record,
    }),
    h("div", { ref: (node) => (outside = node) }),
  ));
  await tick();
  r.dispatch({ type: "mousedown", id: handle.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  r.dispatch({ type: "mousedown", id: outside.hid, button: 1, buttons: 5, pointerEvent: "pointermove" });
  r.dispatch({ type: "mouseup", id: outside.hid, button: 1, buttons: 1, pointerEvent: "pointermove" });
  expect(handle.hasPointerCapture?.(1)).toBe(true);
  r.dispatch({ type: "mousemove", id: outside.hid, button: 0, buttons: 1 });
  r.dispatch({ type: "mouseup", id: outside.hid, button: 0, buttons: 0, pointerEvent: "pointerup" });
  expect(handle.hasPointerCapture?.(1)).toBe(false);
  expect(seen).toEqual([
    ["pointerdown", 0, 1], ["pointermove", 1, 5], ["pointermove", 1, 1],
    ["pointermove", -1, 1], ["pointerup", 0, 0],
  ]);
});

test("click bubbles to ancestors until stopPropagation", async () => {
  const calls: unknown[] = [];
  function App() {
    const [n, setN] = useState(0);
    return h(
      "div",
      { onClick: () => calls.push("outer") },
      h("div", { onClick: () => calls.push("middle") }, h("span", { onClick: (e) => (calls.push("inner"), setN(n + 1)) }, `n=${n}`)),
      h("button", { onClick: (e) => (calls.push("button"), e.stopPropagation()) }),
    );
  }
  const { r, sent } = setup(h(App));
  await tick();
  const idOf = (tag: string) => elementOp(commitOps(sent[0]), tag)[0];
  const [span, button] = [idOf("span"), idOf("button")];

  r.dispatch({ t: "event", id: span, type: "click" });
  await tick();
  expect(calls).toEqual(["inner", "middle", "outer"]);
  const spanText = requireOp(commitOps(sent[0]).filter(isOp("txt")).find(({ txt }) => txt[1] === "n=0"), "txt")[0];
  expect(commitOps(sent.at(-1))).toContainEqual({ settext: [spanText, "n=1"] });

  calls.length = 0;
  r.dispatch({ t: "event", id: button, type: "click" });
  expect(calls).toEqual(["button"]);
});

test("Tab and Shift+Tab move focus through the focusable elements", async () => {
  const seen: unknown[] = [];
  const ids: Record<string, HostElement> = {};
  const { r } = setup(
    h(
      "div",
      null,
      h("input", { id: "a", ref: (n) => (ids.a = n), onFocus: () => seen.push("a") }),
      h("button", { id: "b", ref: (n) => (ids.b = n), onFocus: () => seen.push("b") }, "B"),
      h("div", { id: "c", tabIndex: 0, ref: (n) => (ids.c = n), onFocus: () => seen.push("c") }),
      h("input", { id: "d", tabIndex: -1, ref: (n) => (ids.d = n), onFocus: () => seen.push("d") }),
      h("button", { id: "e", disabled: true, ref: (n) => (ids.e = n), onFocus: () => seen.push("e") }, "E"),
    ),
  );
  await tick();
  const hid = ids.a.hid;
  const tab = async (shiftKey = false) => {
    r.dispatch({ t: "event", type: "keydown", key: "Tab", shiftKey, id: 0 });
    await new Promise((r) => setTimeout(r, 40));
  };
  // Tab from nowhere starts at the first focusable; -1 and disabled are skipped.
  await tab();
  expect(seen).toEqual(["a"]);
  await tab();
  await tab();
  expect(seen).toEqual(["a", "b", "c"]);
  expect(ids.c.isFocused()).toBe(true);
  // Shift+Tab walks back, and forward wraps around the end.
  await tab(true);
  expect(ids.b.isFocused()).toBe(true);
  await tab();
  await tab();
  expect(ids.a.isFocused()).toBe(true);
  r.dispatch({ t: "event", type: "keydown", key: "Tab", id: 0 });
  await tick();
  expect(ids.b.isFocused()).toBe(true);
  // Consecutive native Tab presses each move focus.
  r.dispatch({ t: "event", type: "keydown", key: "Tab", id: 0 });
  await tick();
  expect(ids.c.isFocused()).toBe(true);
});

test("animationend and transitionend reach React and DOM listeners with their fields", async () => {
  const seen: unknown[] = [];
  let box!: HostElement;
  const { r } = setup(
    h("div", {
      ref: (n) => (box = n),
      onAnimationEnd: (e) => seen.push(`react-anim ${e.animationName} ${e.elapsedTime}`),
      onTransitionEnd: (e) => seen.push(`react-trans ${e.propertyName}`),
    }),
  );
  await tick();
  box.addEventListener("animationend", testListener((e: TestEvent) => seen.push(`dom-anim ${e.animationName}`)));
  box.addEventListener("transitionend", testListener((e: TestEvent) => seen.push(`dom-trans ${e.propertyName}`)));
  r.dispatch({ t: "event", type: "animationend", id: box.hid, animationName: "spin", elapsedTime: 0.3 });
  r.dispatch({ t: "event", type: "transitionend", id: box.hid, propertyName: "opacity", elapsedTime: 0.2 });
  expect(seen).toEqual(["react-anim spin 0.3", "dom-anim spin", "react-trans opacity", "dom-trans opacity"]);
});

test("Enter and Space press the focused summary or button", async () => {
  const seen: unknown[] = [];
  let summary!: HostElement, button!: HostElement, details!: HostElement;
  const { r } = setup(
    h(
      "div",
      null,
      h(
        "details",
        { ref: (n) => (details = n) },
        h("summary", { ref: (n) => (summary = n) }, "More"),
        h("p", null, "Hidden content"),
      ),
      h("button", { ref: (n) => (button = n), onClick: () => seen.push("clicked") }, "B"),
    ),
  );
  await tick();
  summary.focus();
  r.dispatch({ t: "event", type: "keydown", key: "Enter", id: 0 });
  await tick();
  expect(details.open).toBe(true);
  r.dispatch({ t: "event", type: "keydown", key: " ", id: 0 });
  await tick();
  expect(details.open).toBe(false);
  button.focus();
  r.dispatch({ t: "event", type: "keydown", key: "Enter", id: 0 });
  expect(seen).toEqual(["clicked"]);
});

test("removing the focused element drops focus, so keys don't activate the zombie", async () => {
  const seen: unknown[] = [];
  let button!: HostElement;
  function App({ show }: { show: boolean }) {
    return h("div", null, show ? h("button", { ref: (n) => (button = n), onClick: () => seen.push("clicked") }, "B") : null);
  }
  const sent: AppFrame[] = [];
  const r = createRenderer((msg) => msg.t !== "settled" && sent.push(msg));
  r.render(h(App, { show: true }));
  await tick();
  button.focus();
  expect(button.isFocused()).toBe(true);
  const hid = button.hid;
  r.render(h(App, { show: false }));
  await tick();
  expect(r.activeElement()).toBe(r.body);
  r.dispatch({ t: "event", type: "keydown", key: "Enter", id: 0 });
  await tick();
  expect(seen).toEqual([]);
});

test("focus() moves the active element, runs onFocus/onBlur and tells the host", async () => {
  const seen: unknown[] = [];
  let a!: HostElement, b!: HostElement;
  const { r, sent } = setup(
    h(
      "div",
      { onFocus: (e) => seen.push(`focus ${e.target.props.id}`), onBlur: (e) => seen.push(`blur ${e.target.props.id}`) },
      h("button", { id: "a", ref: (n) => (a = n) }),
      h("input", { id: "b", ref: (n) => (b = n) }),
    ),
  );
  await tick();
  expect(r.activeElement()).toBe(r.body);
  a.focus();
  b.focus();
  expect(r.activeElement()).toBe(b);
  expect(opsOf(sent)).toContainEqual({ focus: hostId(b) });
  // The host echoes focus it applied; that must not fire twice. Then the user clicks away.
  r.dispatch({ t: "event", type: "focus", id: b.hid });
  r.dispatch({ t: "event", type: "blur", id: b.hid });
  expect(seen).toEqual(["focus a", "blur a", "focus b", "blur b"]);
  expect(r.activeElement()).toBe(r.body);
});

test("autofocus focuses the input when its dialog mounts, like a browser", async () => {
  let field!: HostElement;
  const { r, sent } = setup(h("div", null, h("button", null, "idle")));
  await tick();
  expect(r.activeElement()).toBe(r.body);
  // A dialog mounted later (a Vue `v-if` or a conditional React subtree) focuses its autofocus
  // control right away, without waiting for a manual click.
  r.render(
    h("div", null,
      h("button", null, "idle"),
      h("section", null, h("input", { autoFocus: true, ref: (n) => (field = n) })),
    ),
  );
  await tick();
  expect(r.activeElement()).toBe(field);
  expect(opsOf(sent)).toContainEqual({ focus: hostId(field) });
  // A subtree inserted without the attribute does not steal the focus back.
  r.render(
    h("div", null,
      h("button", null, "idle"),
      h("section", null, h("input", { autoFocus: true, ref: (n) => (field = n) })),
      h("p", null, "later"),
    ),
  );
  await tick();
  expect(r.activeElement()).toBe(field);
});

test("capture handlers run first, node listeners work, and document hears presses", async () => {
  const order: unknown[] = [];
  let inner!: HostElement;
  const doc = new EventTarget();
  testGlobals.document = doc;
  doc.addEventListener("pointerdown", testListener((e) => order.push(`document ${e.target!.props?.id}`)));
  const { r, sent } = setup(
    h(
      "div",
      { onPointerDownCapture: () => order.push("outer capture"), onPointerDown: () => order.push("outer") },
      h("div", { id: "in", ref: (n) => (inner = n), onPointerDown: () => order.push("inner") }),
    ),
  );
  await tick();
  expect(requireOp(commitOps(sent[0]).find(isOp("el")), "el")[2].events).toContain("mousedown");
  inner.addEventListener("custom", testListener((e: TestEvent) => order.push(`custom ${e.detail}`)), { once: true });
  r.dispatch({ t: "event", type: "mousedown", id: inner.hid });
  inner.dispatchEvent(new CustomEvent("custom", { detail: 1 }));
  inner.dispatchEvent(new CustomEvent("custom", { detail: 2 }));
  // A press no element reported reaches document with <body> as its target.
  r.dispatch({ t: "event", type: "document", events: ["pointerdown"], id: 0 });
  expect(order).toEqual(["outer capture", "inner", "outer", "document in", "custom 1", "document undefined"]);
  delete testGlobals.document;
});

test("a press no element reported targets the innermost box the host saw under the pointer", async () => {
  let menu!: HostElement, item!: HostElement;
  const { r } = setup(h("div", { ref: (n) => (menu = n) }, h("span", { ref: (n) => (item = n) }, "Language")));
  await tick();
  const targets: HostElement[] = [];
  testGlobals.document = { dispatchCapture() {}, dispatchEvent: (e: TestEvent) => targets.push(e.target) };
  r.dispatch({ t: "event", type: "document", events: ["mousedown"], id: 0, target: item.hid });
  delete testGlobals.document;
  // A click-outside check (`menu.contains(event.target)`) sees the press inside the menu.
  expect(targets[0]).toBe(item);
  expect(menu.contains(targets[0])).toBe(true);
});

test("DOM listeners on elements get pointer events with coordinates, and make the host report them", async () => {
  const seen: unknown[] = [];
  let outer!: HostElement, inner!: HostElement;
  const { r, sent } = setup(h("div", { ref: (n) => (outer = n) }, h("span", { ref: (n) => (inner = n) })));
  await tick();
  inner.addEventListener("pointerleave", testListener((e: TestEvent) => seen.push(`leave ${e.clientX},${e.clientY} ${e.currentTarget === inner}`)));
  outer.addEventListener("pointerout", testListener((e: TestEvent) => seen.push(`out@outer target=${e.target === inner}`)));
  outer.addEventListener("pointerleave", () => seen.push("leave@outer (must not bubble)"));
  const wired = (id: number | undefined) => lastSetProps(opsOf(sent), id)?.events;
  expect(wired(inner.hid)).toEqual(["mouseleave"]);
  expect(wired(outer.hid)).toEqual(["mouseleave"]);
  r.dispatch({ t: "event", type: "mouseleave", id: inner.hid, clientX: 12, clientY: 34 });
  expect(seen).toEqual(["out@outer target=true", "leave 12,34 true"]);
});

test("what drag libraries use: lazy rects, dataset, abortable listeners, pressed buttons and window", async () => {
  let group!: HostElement, handle!: HostElement;
  const { r, sent } = setup(
    h("div", { ref: (n) => (group = n), "data-panel-group-id": "g" }, h("div", { ref: (n) => (handle = n) })),
  );
  await tick();
  expect(group.dataset).toEqual({ panelGroupId: "g" });

  // A first read is zero and asks the host to measure the node and its ancestors.
  expect(handle.getBoundingClientRect().width).toBe(0);
  const measured = commitOps(sent.at(-1)).filter(isOp("set")).filter(({ set }) => set[1].measure).map(({ set }) => set[0]);
  expect(measured).toEqual(expect.arrayContaining([handle.hid, group.hid]));
  r.dispatch({ t: "event", type: "resize", id: group.hid, rect: { x: 0, y: 0, width: 300, height: 40 } });
  expect(group.getBoundingClientRect().width).toBe(300);

  const seen: unknown[] = [];
  const ctl = new AbortController();
  r.body.addEventListener("pointermove", testListener((e) => seen.push(`move ${e.buttons} ${e.isPrimary}`)), { signal: ctl.signal });
  const win = new EventTarget();
  const dispatchEvent = globalThis.dispatchEvent;
  globalThis.dispatchEvent = win.dispatchEvent.bind(win);
  win.addEventListener("pointerup", testListener((e) => seen.push(`window up ${e.buttons}`)));
  r.dispatch({ t: "event", type: "mousedown", id: handle.hid });
  r.dispatch({ t: "event", type: "document", events: ["pointermove"], id: 0 });
  r.dispatch({ t: "event", type: "mouseup", id: handle.hid });
  ctl.abort();
  r.dispatch({ t: "event", type: "document", events: ["pointermove"], id: 0 });
  globalThis.dispatchEvent = dispatchEvent;
  expect(seen).toEqual(["move 1 true", "window up 0"]);
});

test("document capture listeners run before React and can cancel its event", async () => {
  const order: unknown[] = [];
  const capture = new EventTarget();
  const bubble = new EventTarget();
  capture.addEventListener("pointerup", (e) => (order.push("capture"), e.preventDefault()));
  bubble.addEventListener("pointerup", (e) => order.push(`bubble ${e.defaultPrevented}`));
  testGlobals.document = { dispatchCapture: (e: TestEvent) => capture.dispatchEvent(e), dispatchBubble: (e: TestEvent) => bubble.dispatchEvent(e) };
  let item!: HostElement;
  const { r } = setup(h("div", { ref: (n) => (item = n), onPointerUp: (e) => order.push(`react ${e.defaultPrevented}`) }));
  await tick();
  r.dispatch({ t: "event", type: "mouseup", id: item.hid });
  expect(order).toEqual(["capture", "react true", "bubble true"]);
  delete testGlobals.document;
});

test("a document listener finds the pressed element first in composedPath()", async () => {
  const doc = new EventTarget();
  let path!: EventTarget[];
  doc.addEventListener("pointerdown", (e) => (path = e.composedPath()));
  testGlobals.document = { dispatchCapture: () => {}, dispatchBubble: (e: TestEvent) => doc.dispatchEvent(e) };
  let outer!: HostElement, inner!: HostElement;
  const { r } = setup(h("div", { ref: (n) => (outer = n) }, h("span", { ref: (n) => (inner = n) })));
  await tick();
  r.dispatch({ t: "event", type: "mousedown", id: inner.hid });
  expect(path.slice(0, 2)).toEqual([inner, outer]);
  expect(inner.closest(undefined as unknown as string)).toBeNull();
  expect(outer.querySelector("span:last-child")).toBe(inner);
  expect(outer.querySelector("span:first-child:last-child")).toBe(inner);
  expect(outer.querySelector(":only-child:not(span)")).toBeNull();
  delete testGlobals.document;
});

test("React handlers bubble out of a portal to the component that rendered it", async () => {
  const seen: unknown[] = [];
  let item!: HostElement;
  const sent: AppFrame[] = [];
  const r = createRenderer((msg) => sent.push(msg));
  // What react-dom's createPortal returns, mounted into <body>.
  const portal = (children: ReactNode) => ({ $$typeof: Symbol.for("react.portal"), key: null, children, containerInfo: r.body, implementation: null }) as unknown as React.ReactPortal;
  r.render(
    h(
      "div",
      { onPointerUp: () => seen.push("drawer"), onPointerUpCapture: () => seen.push("drawer capture") },
      h("main", null, portal(h("div", { ref: (n) => (item = n), onPointerUp: () => seen.push("item") }))),
    ),
  );
  await tick();
  expect(item.parent).toBe(r.body);
  r.dispatch({ t: "event", type: "mouseup", id: item.hid });
  expect(seen).toEqual(["drawer capture", "item", "drawer"]);
});

test("coalesced pointer moves include earlier positions in order for DOM and React", async () => {
  const received: number[][] = [];
  const sample = (event: PointerEvent) => {
    const points = event.getCoalescedEvents();
    expect(points.every(point => point.target === event.target && point.buttons === 1)).toBe(true);
    received.push(points.map(point => point.clientX));
  };
  const { r } = setup(h("div", { onPointerMove: (event) => sample((event as TestEvent & { nativeEvent: PointerEvent }).nativeEvent) }));
  await tick();
  const target = r.body.children[0];
  target.addEventListener("pointermove", sample as EventListener);

  r.dispatch({
    type: "mousemove", id: target.hid, buttons: 1, clientX: 30, clientY: 20,
    coalescedPositions: [[10, 18], [20, 19]],
  });
  expect(received).toEqual([[10, 20, 30], [10, 20, 30]]);
});

test("pointer capture sends moves and the release to the capturing node until the release", async () => {
  const seen: unknown[] = [];
  let handle!: HostElement;
  const { r } = setup(
    h(
      "div",
      { onPointerMove: () => seen.push("drawer move"), onPointerUp: () => seen.push("drawer up") },
      h("button", { ref: (n) => (handle = n), onPointerDown: (e) => e.currentTarget.setPointerCapture!(1) }),
    ),
  );
  await tick();
  r.dispatch({ t: "event", type: "mousedown", id: handle.hid });
  expect(handle.hasPointerCapture!(1)).toBe(true);
  // Moves and the release elsewhere (reported to `document`) reach the capturing node.
  r.dispatch({ t: "event", type: "document", events: ["pointermove", "mousemove"], id: 0 });
  r.dispatch({ t: "event", type: "document", events: ["pointerup", "mouseup", "click"], id: 0 });
  expect(seen).toEqual(["drawer move", "drawer up"]);
  expect(handle.hasPointerCapture!(1)).toBe(false);
  r.dispatch({ t: "event", type: "document", events: ["pointermove"], id: 0 });
  expect(seen).toHaveLength(2);
});

test("pointer capture lifecycle reaches React handlers and DOM listeners", async () => {
  const seen: unknown[] = [];
  let handle!: HostElement;
  const { r } = setup(
    h(
      "div",
      {
        onGotPointerCapture: () => seen.push("react got"),
        onLostPointerCapture: () => seen.push("react lost"),
      },
      h("button", {
        ref: (n) => (handle = n),
        onPointerDown: (event) => {
          seen.push("down");
          event.currentTarget.setPointerCapture!(1);
        },
        onPointerUp: () => seen.push("up"),
      }),
    ),
  );
  await tick();
  handle.addEventListener("gotpointercapture", testListener((event) => seen.push(`dom got ${event.cancelable}`)));
  handle.addEventListener("lostpointercapture", testListener((event) => seen.push(`dom lost ${event.cancelable}`)));
  r.dispatch({ t: "event", type: "mousedown", id: handle.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  expect(handle.hasPointerCapture!(1)).toBe(true);
  expect(seen).toEqual(["down"]);
  r.dispatch({ t: "event", type: "document", events: ["pointerup", "mouseup", "click"], id: 0, button: 0, buttons: 0, pointerEvent: "pointerup" });
  expect(handle.hasPointerCapture!(1)).toBe(false);
  expect(seen).toEqual(["down", "react got", "dom got false", "up", "react lost", "dom lost false"]);

  seen.length = 0;
  r.dispatch({ t: "event", type: "mousedown", id: handle.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  expect(handle.hasPointerCapture!(1)).toBe(true);
  r.dispatch({ t: "event", type: "mousemove", id: handle.hid, button: -1, buttons: 1 });
  handle.releasePointerCapture!(1);
  expect(handle.hasPointerCapture!(1)).toBe(false);
  expect(seen).toEqual(["down", "react got", "dom got false"]);
  r.dispatch({ t: "event", type: "mousemove", id: handle.hid, button: -1, buttons: 1 });
  expect(seen).toEqual(["down", "react got", "dom got false", "react lost", "dom lost false"]);
});

test("pointer capture validates active pointers, connectedness, and button state", async () => {
  let handle!: HostElement, other!: HostElement;
  const { r } = setup(h("div", null,
    h("button", { ref: (n) => (handle = n) }),
    h("button", { ref: (n) => (other = n) }),
  ));
  await tick();
  const detached = r.createElement("button");
  const errors: Record<string, string> = {};
  handle.addEventListener("pointerdown", testListener((event) => {
    const attempt = (key: string, fn: () => void) => {
      try {
        fn();
        errors[key] = "no throw";
      } catch (error) {
        errors[key] = error instanceof Error ? error.name : String(error);
      }
    };
    attempt("disconnectedSet", () => detached.setPointerCapture!(event.pointerId));
    attempt("invalidSet", () => handle.setPointerCapture!(-39548));
    attempt("invalidRelease", () => handle.releasePointerCapture!(-39548));
    attempt("uncapturedRelease", () => other.releasePointerCapture!(event.pointerId));
    attempt("disconnectedRelease", () => detached.releasePointerCapture!(event.pointerId));
    attempt("missingSet", () => (handle as unknown as { setPointerCapture(): void }).setPointerCapture());
    attempt("missingRelease", () => (handle as unknown as { releasePointerCapture(): void }).releasePointerCapture());
    attempt("missingHas", () => (handle as unknown as { hasPointerCapture(): void }).hasPointerCapture());
  }));
  r.dispatch({ t: "event", type: "mousedown", id: handle.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  expect(errors).toEqual({
    disconnectedSet: "InvalidStateError",
    invalidSet: "NotFoundError",
    invalidRelease: "NotFoundError",
    uncapturedRelease: "no throw",
    disconnectedRelease: "no throw",
    missingSet: "TypeError",
    missingRelease: "TypeError",
    missingHas: "TypeError",
  });

  r.dispatch({ t: "event", type: "mouseup", id: handle.hid, button: 0, buttons: 0, pointerEvent: "pointerup" });
  r.dispatch({ t: "event", type: "mousemove", id: handle.hid, button: -1, buttons: 0 });
  handle.setPointerCapture!(1);
  expect(handle.hasPointerCapture!(1)).toBe(false);
});

test("the activation click after a captured release targets the capturing element", async () => {
  const seen: string[] = [];
  let parent!: HostElement, target!: HostElement;
  const { r } = setup(h("div", { ref: (n) => (parent = n) },
    h("button", {
      ref: (n) => (target = n),
      onPointerDown: () => parent.setPointerCapture!(1),
    }),
  ));
  await tick();
  for (const type of ["gotpointercapture", "pointerup", "lostpointercapture", "click"] as const) {
    parent.addEventListener(type, testListener((event) => {
      if (type === "pointerup") parent.releasePointerCapture!(event.pointerId);
      seen.push(`${type} ${event.target === parent ? "parent" : "other"}`);
    }));
  }
  target.addEventListener("click", testListener(() => seen.push("click target")));

  const press = () => r.dispatch({ t: "event", type: "mousedown", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  press();
  r.dispatch({ t: "event", type: "mouseup", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 0, pointerEvent: "pointerup" });
  r.dispatch({ t: "event", type: "click", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 0 });
  expect(seen).toEqual([
    "gotpointercapture parent",
    "pointerup parent",
    "lostpointercapture parent",
    "click parent",
  ]);

  seen.length = 0;
  press();
  r.dispatch({ t: "event", type: "document", events: ["pointerup", "mouseup", "click"], id: 0, target: target.hid, hit: target.hid, button: 0, buttons: 0, pointerEvent: "pointerup" });
  expect(seen).toEqual([
    "gotpointercapture parent",
    "pointerup parent",
    "lostpointercapture parent",
    "click parent",
  ]);
});

test("pointer capture moves pointer boundaries with the capture override", async () => {
  const seen: string[] = [];
  let parent!: HostElement, target!: HostElement, other!: HostElement;
  const { r } = setup(h("div", null,
    h("div", { ref: (n) => (parent = n) }, h("button", { ref: (n) => (target = n) })),
    h("button", { ref: (n) => (other = n) }),
  ));
  await tick();
  const label = (node: EventTarget | null) => node === parent ? "parent" : node === target ? "target" : node === other ? "other" : "outside";
  for (const node of [parent, target, other]) {
    for (const type of ["pointerout", "pointerover", "pointermove", "pointerup", "click"] as const) {
      node.addEventListener(type, testListener((event) => {
        if (event.target === node) seen.push(`${type} ${label(event.target)}`);
        if (type === "pointerup" && node === parent) parent.releasePointerCapture!(event.pointerId);
      }));
    }
  }
  parent.addEventListener("gotpointercapture", testListener((event) => seen.push(`got ${label(event.target)}`)));
  parent.addEventListener("lostpointercapture", testListener((event) => seen.push(`lost ${label(event.target)}`)));
  target.addEventListener("pointerdown", testListener((event) => parent.setPointerCapture!(event.pointerId)));

  r.dispatch({ t: "event", type: "mousedown", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  r.dispatch({ t: "event", type: "mousemove", id: other.hid, hit: other.hid, button: -1, buttons: 1 });
  r.dispatch({ t: "event", type: "mouseup", id: other.hid, hit: other.hid, button: 0, buttons: 0, pointerEvent: "pointerup" });
  r.dispatch({ t: "event", type: "click", id: other.hid, target: target.hid, hit: other.hid, button: 0, buttons: 0 });
  expect(seen).toEqual([
    "pointerout target",
    "pointerover parent",
    "got parent",
    "pointermove parent",
    "pointerup parent",
    "lost parent",
    "click parent",
    "pointerout parent",
    "pointerover other",
  ]);

  seen.length = 0;
  r.dispatch({ t: "event", type: "mousedown", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  r.dispatch({ t: "event", type: "document", events: ["pointermove", "mousemove"], id: 0, hit: other.hid, button: -1, buttons: 1 });
  r.dispatch({ t: "event", type: "document", events: ["pointerup", "mouseup", "click"], id: 0, target: target.hid, hit: other.hid, button: 0, buttons: 0, pointerEvent: "pointerup" });
  expect(seen).toEqual([
    "pointerout target",
    "pointerover parent",
    "got parent",
    "pointermove parent",
    "pointerup parent",
    "lost parent",
    "click parent",
    "pointerout parent",
    "pointerover other",
  ]);
});

test("a captured second click retargets dblclick before restoring pointer boundaries", async () => {
  const seen: string[] = [];
  let parent!: HostElement, target!: HostElement;
  const { r } = setup(h("div", { ref: (n) => (parent = n) },
    h("button", { ref: (n) => (target = n) }),
  ));
  await tick();
  const label = (node: EventTarget | null) => node === parent ? "parent" : node === target ? "target" : "other";
  for (const node of [parent, target]) {
    for (const type of ["pointerout", "pointerover", "click", "dblclick"] as const) {
      node.addEventListener(type, testListener((event) => {
        if (event.target === node) seen.push(`${type} ${label(event.target)}`);
      }));
    }
  }
  parent.addEventListener("gotpointercapture", testListener(() => seen.push("got parent")));
  parent.addEventListener("lostpointercapture", testListener(() => seen.push("lost parent")));
  parent.addEventListener("pointerup", testListener((event) => {
    seen.push("up parent");
    parent.releasePointerCapture!(event.pointerId);
  }));
  target.addEventListener("pointerdown", testListener((event) => parent.setPointerCapture!(event.pointerId)));

  const press = (detail: number) => r.dispatch({ t: "event", type: "mousedown", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 1, detail, pointerEvent: "pointerdown" });
  const release = (detail: number) => r.dispatch({ t: "event", type: "mouseup", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 0, detail, pointerEvent: "pointerup" });
  const click = (detail: number) => r.dispatch({ t: "event", type: "click", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 0, detail });
  press(1);
  release(1);
  click(1);
  press(2);
  release(2);
  click(2);
  expect(seen).toEqual([
    "pointerout target", "pointerover parent", "got parent", "up parent", "lost parent", "click parent", "pointerout parent", "pointerover target",
    "pointerout target", "pointerover parent", "got parent", "up parent", "lost parent", "click parent",
  ]);
  r.dispatch({ t: "event", type: "dblclick", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 0, detail: 2 });
  expect(seen).toEqual([
    "pointerout target", "pointerover parent", "got parent", "up parent", "lost parent", "click parent", "pointerout parent", "pointerover target",
    "pointerout target", "pointerover parent", "got parent", "up parent", "lost parent", "click parent", "dblclick parent", "pointerout parent", "pointerover target",
  ]);
});

test("explicit capture release restores pointer boundaries before the next move", async () => {
  const seen: string[] = [];
  let parent!: HostElement, target!: HostElement, other!: HostElement;
  const { r } = setup(h("div", null,
    h("div", { ref: (n) => (parent = n) }, h("button", { ref: (n) => (target = n) })),
    h("button", { ref: (n) => (other = n) }),
  ));
  await tick();
  const label = (node: EventTarget | null) => node === parent ? "parent" : node === target ? "target" : node === other ? "other" : "outside";
  for (const node of [parent, target, other]) {
    for (const type of ["pointerout", "pointerover", "pointermove"] as const) {
      node.addEventListener(type, testListener((event) => {
        if (event.target === node) seen.push(`${type} ${label(event.target)}`);
      }));
    }
  }
  parent.addEventListener("gotpointercapture", testListener((event) => {
    seen.push(`got ${label(event.target)}`);
    parent.releasePointerCapture!(event.pointerId);
  }));
  parent.addEventListener("lostpointercapture", testListener((event) => seen.push(`lost ${label(event.target)}`)));
  target.addEventListener("pointerdown", testListener((event) => parent.setPointerCapture!(event.pointerId)));

  r.dispatch({ t: "event", type: "mousedown", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  r.dispatch({ t: "event", type: "mousemove", id: parent.hid, hit: parent.hid, button: -1, buttons: 1 });
  r.dispatch({ t: "event", type: "mousemove", id: other.hid, hit: other.hid, button: -1, buttons: 1 });
  expect(seen).toEqual([
    "pointerout target",
    "pointerover parent",
    "got parent",
    "pointermove parent",
    "lost parent",
    "pointerout parent",
    "pointerover other",
    "pointermove other",
  ]);
});

test("pointer capture transfer moves boundaries and suppresses physical hover transitions", async () => {
  const seen: string[] = [];
  let parent!: HostElement, target!: HostElement, other!: HostElement;
  const { r } = setup(h("div", null,
    h("div", { ref: (n) => (parent = n) }, h("button", { ref: (n) => (target = n) })),
    h("button", { ref: (n) => (other = n) }),
  ));
  await tick();
  const label = (node: EventTarget | null) => node === parent ? "parent" : node === target ? "target" : node === other ? "other" : "outside";
  for (const node of [parent, target, other]) {
    for (const type of ["pointerout", "pointerover", "pointermove"] as const) {
      node.addEventListener(type, testListener((event) => {
        if (event.target === node) seen.push(`${type} ${label(event.target)}`);
      }));
    }
  }
  parent.addEventListener("gotpointercapture", testListener((event) => {
    seen.push(`got ${label(event.target)}`);
    other.setPointerCapture!(event.pointerId);
  }));
  parent.addEventListener("lostpointercapture", testListener((event) => seen.push(`lost ${label(event.target)}`)));
  other.addEventListener("gotpointercapture", testListener((event) => seen.push(`got ${label(event.target)}`)));
  target.addEventListener("pointerdown", testListener((event) => parent.setPointerCapture!(event.pointerId)));

  r.dispatch({ t: "event", type: "mousedown", id: target.hid, target: target.hid, hit: target.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  r.dispatch({ t: "event", type: "mousemove", id: parent.hid, hit: parent.hid, button: -1, buttons: 1 });
  r.dispatch({ t: "event", type: "mouseleave", id: parent.hid, hit: parent.hid, button: -1, buttons: 1 });
  r.dispatch({ t: "event", type: "mouseenter", id: other.hid, hit: other.hid, button: -1, buttons: 1 });
  r.dispatch({ t: "event", type: "mousemove", id: other.hid, hit: other.hid, button: -1, buttons: 1 });
  expect(seen).toEqual([
    "pointerout target",
    "pointerover parent",
    "got parent",
    "pointermove parent",
    "lost parent",
    "pointerout parent",
    "pointerover other",
    "got other",
    "pointermove other",
  ]);
});

test("a buttons-zero move after a release outside the window reports lostpointercapture", async () => {
  const seen: unknown[] = [];
  let handle!: HostElement;
  const { r } = setup(h("button", {
    ref: (n) => (handle = n),
    onPointerDown: (event) => event.currentTarget.setPointerCapture!(1),
    onLostPointerCapture: () => seen.push("lost"),
  }));
  await tick();
  r.dispatch({ t: "event", type: "mousedown", id: handle.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
  expect(handle.hasPointerCapture!(1)).toBe(true);
  r.dispatch({ t: "event", type: "mousemove", id: handle.hid, button: -1, buttons: 0 });
  expect(handle.hasPointerCapture!(1)).toBe(false);
  expect(seen).toEqual(["lost"]);
});

test("removing a capturing node defers lostpointercapture to the document", async () => {
  const seen: unknown[] = [];
  let handle!: HostElement;
  function App({ show }: { show: boolean }) {
    return h("div", null, show ? h("button", {
      ref: (n) => n && (handle = n),
      onPointerDown: (event) => event.currentTarget.setPointerCapture!(1),
      onLostPointerCapture: () => seen.push("react lost"),
    }) : null);
  }
  const doc = new EventTarget();
  testGlobals.document = doc;
  try {
    const sent: AppFrame[] = [];
    const r = createRenderer((msg) => msg.t !== "settled" && sent.push(msg));
    r.render(h(App, { show: true }));
    await tick();
    handle.addEventListener("lostpointercapture", testListener(() => seen.push("dom lost")));
    r.dispatch({ t: "event", type: "mousedown", id: handle.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
    expect(handle.hasPointerCapture!(1)).toBe(true);
    r.dispatch({ t: "event", type: "mousemove", id: handle.hid, button: -1, buttons: 1 });
    doc.addEventListener("lostpointercapture", testListener((event) => seen.push(event.target === doc ? "document lost" : "wrong target")));
    r.render(h(App, { show: false }));
    await tick();
    expect(handle.hasPointerCapture!(1)).toBe(false);
    expect(seen).toEqual([]);
    r.dispatch({ t: "event", type: "mousemove", id: 0, button: -1, buttons: 1 });
    expect(seen).toEqual(["document lost"]);
  } finally {
    delete testGlobals.document;
  }
});

test("removing a capture target inside gotpointercapture still defers the document loss", async () => {
  const seen: unknown[] = [];
  let container!: HostElement;
  const doc = new EventTarget();
  testGlobals.document = doc;
  try {
    const { r } = setup(h("div", { ref: (n) => (container = n) }));
    await tick();
    const handle = r.createElement("button");
    container.appendChild(handle);
    handle.addEventListener("pointerdown", testListener((event) => handle.setPointerCapture!(event.pointerId)));
    handle.addEventListener("gotpointercapture", testListener(() => handle.remove()));
    handle.addEventListener("lostpointercapture", testListener(() => seen.push("dom lost")));
    doc.addEventListener("lostpointercapture", testListener((event) => seen.push(event.target === doc ? "document lost" : "wrong target")));
    r.dispatch({ t: "event", type: "mousedown", id: handle.hid, button: 0, buttons: 1, pointerEvent: "pointerdown" });
    r.dispatch({ t: "event", type: "mousemove", id: handle.hid, button: -1, buttons: 1 });
    expect(handle.hasPointerCapture!(1)).toBe(false);
    expect(seen).toEqual([]);
    doc.addEventListener("pointermove", testListener(() => seen.push("document move")));
    r.dispatch({ t: "event", type: "mousemove", id: container.hid, button: -1, buttons: 1 });
    expect(seen).toEqual(["document lost", "document move"]);
  } finally {
    delete testGlobals.document;
  }
});

test("pointer events over a library-built <svg> reach the element under the pointer", async () => {
  let box!: HostElement;
  const { r, sent } = setup(h("div", { ref: (n) => (box = n) }));
  await tick();
  const svg = r.createElement("svg", true);
  svg.innerHTML = '<g transform="translate(10,0)"><rect class="bar" width="10" height="10"/></g><rect class="dot" x="40" width="5" height="5"/>';
  box.appendChild(svg);
  const seen: unknown[] = [];
  // jsVectorMap delegates from its container: `e.target.matches(".jvm-element")`.
  box.addEventListener("mouseover", testListener((e: TestEvent) => seen.push(`over ${e.target.getAttribute("class")}`)));
  box.addEventListener("mouseout", testListener((e: TestEvent) => seen.push(`out ${e.target.getAttribute("class")}`)));
  box.addEventListener("mousemove", testListener((e: TestEvent) => seen.push(`move ${e.target.tagName}`)));
  await tick();
  const wired = (id: number | undefined) => requireValue(lastSetProps(opsOf(sent), id), "updated wire props");
  expect(wired(box.hid).events).toContain("mousemove");
  expect(wired(svg.hid).measure).toBe(true);
  r.dispatch({ t: "event", type: "resize", id: svg.hid, rect: {
    x: 100, y: 100, width: 50, height: 20, layoutFrame: 1, scrollAncestors: [[hostId(box), 0, 0]],
  } });
  const move = (x: number, y: number) => r.dispatch({ t: "event", type: "mousemove", id: box.hid, clientX: x, clientY: y });
  move(115, 105);
  move(116, 106);
  move(142, 102);
  expect(seen).toEqual(["over bar", "move rect", "move rect", "out bar", "over dot", "move rect"]);
  // The host hears which shape is hovered, for its `:hover` rules.
  const hovers = opsOf(sent).filter((op) => "hover" in op).map((op) => op.hover);
  expect(hovers).toEqual([hostId(requireValue(svg.querySelector(".bar"), "the bar")), hostId(requireValue(svg.querySelector(".dot"), "the dot"))]);
  expect(svg!.querySelector(".bar")!.getBoundingClientRect!()).toMatchObject({ x: 110, y: 100, width: 10 });
  r.dispatch({ type: "scroll", id: box.hid, scrollLeft: 0, scrollTop: 0, layoutFrame: 1, init: true });
  r.dispatch({ type: "scroll", id: box.hid, scrollLeft: 0, scrollTop: 20, layoutFrame: 2 });
  move(115, 85);
  expect(seen.slice(-3)).toEqual(["out dot", "over bar", "move rect"]);
  expect(svg.querySelector(".bar")!.getBoundingClientRect()).toMatchObject({ x: 110, y: 80, width: 10 });
});

test("the pointer over a container measures an <svg> nothing measured yet", async () => {
  // MUI X Charts listens on the chart's container div; its pie slices use onPointerEnter.
  let box!: HostElement, svg!: HostElement;
  const entered: unknown[] = [];
  const { r, sent } = setup(
    h("div", { ref: (n) => (box = n), onMouseMove() {} }, h("svg", { ref: (n) => (svg = n), viewBox: "0 0 50 20" }, h("rect", { width: 10, height: 10, onPointerEnter: () => entered.push("slice") }))),
  );
  await tick();
  expect(lastWireProps(opsOf(sent), svg.hid)?.measure).toBeUndefined();
  const move = () => r.dispatch({ t: "event", type: "mousemove", id: box.hid, clientX: 105, clientY: 105 });
  move();
  await tick();
  expect(lastWireProps(opsOf(sent), svg.hid)?.measure).toBe(true);
  r.dispatch({ t: "event", type: "resize", id: svg.hid, rect: { x: 100, y: 100, width: 50, height: 20 } });
  move();
  expect(entered).toEqual(["slice"]);
});

test("a press bubbles from the innermost box under the pointer, not the listener", async () => {
  // FullCalendar delegates event clicks: one container listener, `ev.target.closest(".fc-event")`.
  let calendar!: HostElement, title!: HostElement;
  const { r } = setup(
    h("div", { ref: (n) => (calendar = n) }, h("div", { className: "fc-event" }, h("span", { ref: (n) => (title = n) }, "Meeting"))),
  );
  await tick();
  const hits: unknown[] = [];
  calendar.addEventListener("click", testListener((e: TestEvent) => hits.push(e.target.closest(".fc-event"))));
  r.dispatch({ t: "event", type: "click", id: calendar.hid, target: title.hid });
  expect(hits).toEqual([title.parent]);
});

test("a window key reaches the focused element's handlers, then document", async () => {
  const heard: unknown[] = [];
  const doc = new EventTarget();
  testGlobals.document = doc;
  doc.addEventListener("keydown", testListener((e) => heard.push(`document ${e.key} ${e.target?.props?.id}`)));
  let menu!: HostElement;
  const { r } = setup(
    h("div", { onKeyDown: (e) => heard.push(`outer ${e.key} ${e.shiftKey}`) },
      h("ul", { id: "menu", tabIndex: -1, ref: (n) => (menu = n), onKeyDown: (e) => heard.push(`menu ${e.key}`) })),
  );
  await tick();
  r.dispatch({ t: "event", type: "keydown", id: 0, key: "a" });
  menu.focus();
  r.dispatch({ t: "event", type: "keydown", id: 0, key: "Escape", shiftKey: true });
  expect(heard).toEqual(["document a undefined", "menu Escape", "outer Escape true", "document Escape menu"]);
  delete testGlobals.document;
});

test("native keys target a focused text input and bubble once", async () => {
  const doc = new EventTarget();
  testGlobals.document = doc;
  const heard: unknown[] = [];
  const { r } = setup(h("div", null));
  await tick();
  const field = r.createElement("input");
  const next = r.createElement("input");
  r.body.appendChild(field);
  r.body.appendChild(next);
  field.focus();
  try {
    field.addEventListener("keydown", testListener((e) => {
      if (e.key === "Tab") e.preventDefault();
      heard.push(["field", e.key, e.ctrlKey]);
    }));
    for (const type of ["keydown", "keyup"]) {
      doc.addEventListener(type, testListener((e) => heard.push(["document", type, e.key, e.target === field])));
    }
    r.dispatch({ t: "event", type: "keydown", id: 0, key: "a", ctrlKey: true });
    r.dispatch({ t: "event", type: "keyup", id: 0, key: "a" });
    r.dispatch({ t: "event", type: "keydown", id: 0, key: "Tab" });
    expect(heard).toEqual([
      ["field", "a", true],
      ["document", "keydown", "a", true],
      ["document", "keyup", "a", true],
      ["field", "Tab", false],
      ["document", "keydown", "Tab", true],
    ]);
    expect(r.activeElement()).toBe(field);
  } finally {
    delete testGlobals.document;
  }
});

test("focusing a new native control commits its pending type and value", async () => {
  const { r, sent } = setup(h("div", null));
  await tick();
  const slider = r.createElement("input");
  slider.type = "range";
  slider.value = "6";
  r.body.appendChild(slider);
  slider.focus();
  const focus = sent.filter(isFrame("commit")).find((frame) =>
    frame.ops.some((op) => "focus" in op && op.focus === slider.hid));
  expect(lastWireProps(commitOps(focus), slider.hid)).toMatchObject({
    attrs: { type: "range" },
    value: "6",
  });
});

test("printable keydowns synthesize cancelable keypress events", async () => {
  const seen: unknown[] = [];
  let box!: HostElement;
  const { r, sent } = setup(
    h("div", {
      ref: (n) => (box = n),
      onKeyPress: (e) => seen.push(`react ${e.key}`),
    }),
  );
  await tick();
  const [id, , wired] = elementOp(commitOps(sent[0]), "div");
  expect(wired.events).toEqual(["keydown"]);
  box.addEventListener("keypress", testListener((e) => seen.push(`dom ${e.key}`)));
  r.dispatch({ t: "event", type: "keydown", id, key: "a" });
  r.dispatch({ t: "event", type: "keydown", id, key: "Escape" });
  expect(seen).toEqual(["react a", "dom a"]);
});

test("DOM listeners hear typing, focus, keys and toggles; boolean props read back", async () => {
  const doc = new EventTarget();
  testGlobals.document = { dispatchCapture: () => {}, dispatchBubble: (e: TestEvent) => doc.dispatchEvent(e) };
  let box!: HostElement;
  const { r } = setup(h("div", { ref: (n) => (box = n) }));
  await tick();
  const [field, check] = [r.createElement("input"), r.createElement("input")];
  check.type = "checkbox";
  box.appendChild(field);
  box.appendChild(check);
  const heard: unknown[] = [];
  field.addEventListener("input", testListener((e) => heard.push(`input:${e.target!.value}`)));
  check.addEventListener("change", () => heard.push(`change:${check.checked}`));
  for (const type of ["focusin", "keydown", "keyup"]) doc.addEventListener(type, testListener((e) => heard.push(`${type}:${e.key ?? ""}`)));
  // Solid's delegated handler retargets the event as it walks up.
  doc.addEventListener("keydown", (e) => Object.defineProperty(e, "target", { configurable: true, value: box }));
  r.dispatch({ t: "event", type: "focus", id: field.hid });
  r.dispatch({ t: "event", type: "change", id: field.hid, value: "hi", seq: 1 });
  r.dispatch({ t: "event", type: "keydown", id: 0, key: "Enter" });
  r.dispatch({ t: "event", type: "keyup", id: 0, key: "Enter" });
  r.dispatch({ t: "event", type: "click", id: check.hid });
  expect(heard).toEqual(["focusin:", "input:hi", "keydown:Enter", "keyup:Enter", "change:true"]);
  check.disabled = true;
  expect([check.checked, check.disabled, field.disabled]).toEqual([true, true, false]);
  delete testGlobals.document;
});

test("double-clicks, wheels, key-ups and scrolls reach React; scrollTo tells the host", async () => {
  const seen: unknown[] = [];
  const { r, sent } = setup(
    h("div", {
      onDoubleClick: () => seen.push("dbl"),
      onWheel: (e) => seen.push(`wheel ${e.deltaX} ${e.deltaY} ${e.deltaMode}`),
      onKeyUp: (e) => seen.push(`up ${e.key}`),
      onScroll: () => seen.push("scroll"),
    }),
  );
  await tick();
  const [id, , wired] = elementOp(commitOps(sent[0]), "div");
  expect([...wired.events!].sort()).toEqual(["dblclick", "keyup", "scroll", "wheel"]);
  for (const msg of [{ type: "dblclick" }, { type: "wheel", deltaX: -2, deltaY: 3, deltaMode: 1 }, { type: "keyup", key: "a" }, { type: "scroll", scrollLeft: 0, scrollTop: 0, init: true }, { type: "scroll", scrollLeft: 0, scrollTop: 40 }])
    r.dispatch({ t: "event", id, ...msg });
  expect(seen).toEqual(["dbl", "wheel -2 3 1", "up a", "scroll"]);
  const node = r.body.kids![0];
  expect(node.scrollTop).toBe(40);
  r.dispatch({ t: "event", type: "resize", id, rect: { x: 0, y: 0, width: 100, height: 50 } });
  node.measured = true;
  node.scrollHeight; // no children: nothing to scroll to
  sent.length = 0;
  node.scrollTop = 500;
  await tick();
  expect(node.scrollTop).toBe(0);
  expect(opsOf(sent)).toEqual([{ scroll: [id, 0, 0] }]);
});

test("page keys scroll the focused scroll container, chain at its ends and respect cancellation", async () => {
  let outer!: HostElement;
  let inner!: HostElement;
  let horizontal!: HostElement;
  let button!: HostElement;
  let range!: HostElement;
  let cancel = false;
  const { r, sent } = setup(h("div", { ref: (n) => (outer = n) },
    h("div", { ref: (n) => (inner = n) },
      h("div", { ref: (n) => (horizontal = n) },
        h("button", {
          ref: (n) => (button = n),
          onKeyDown: (event) => { if (cancel) event.preventDefault(); },
        }, "Focused"),
        h("input", { type: "range", ref: (n) => (range = n) })))));
  await tick();
  for (const [node, height, max, userScrollY] of [
    [outer, 160, 400, true], [inner, 80, 120, true], [horizontal, 40, 100, false],
  ] as const) {
    r.dispatch({ type: "resize", id: hostId(node), rect: { x: 0, y: 0, width: 120, height, scrollMax: [0, max], userScrollY } });
  }
  button.focus({ preventScroll: true });
  sent.length = 0;

  const key = async (key: string) => {
    r.dispatch({ type: "keydown", id: 0, key });
    await tick();
  };
  await key("PageDown");
  await key("PageDown");
  await key("PageDown");
  cancel = true;
  await key("PageUp");
  cancel = false;
  await key("PageUp");
  range.focus({ preventScroll: true });
  await key("PageUp");
  await key("PageDown");
  expect(opsOf(sent).filter(isOp("scroll")).map(({ scroll }) => scroll)).toEqual([
    [hostId(inner), 0, 80], [hostId(inner), 0, 120], [hostId(outer), 0, 160], [hostId(inner), 0, 40],
  ]);
});

test("a held key repeats as keydowns until the host's real keyup", async () => {
  const seen: unknown[] = [];
  let box!: HostElement;
  const { r } = setup(
    h("div", {
      ref: (n) => (box = n),
      onKeyDown: (e) => seen.push(`down ${e.key} ${e.repeat}`),
      onKeyUp: (e) => seen.push(`up ${e.key} ${e.repeat}`),
    }),
  );
  await tick();
  r.dispatch({ t: "event", type: "focus", id: box.hid });
  // Window-level reports (id 0) are what the host sends for every key; repeats are
  // keydowns only, and the release arrives as its own keyup.
  for (const type of ["keydown", "keydown", "keydown", "keyup", "keydown"])
    r.dispatch({ t: "event", id: 0, type, key: "a" });
  expect(seen).toEqual(["down a false", "down a true", "down a true", "up a false", "down a false"]);
});

test("a canceled wheel answers the host before settled, so its scrolling is undone", async () => {
  const seen: unknown[] = [];
  let zoom = false;
  const { r, sent } = setup(h("div", { onWheel: (e) => (seen.push(e.deltaY), zoom && e.preventDefault()) }));
  await tick();
  const [id] = elementOp(commitOps(sent[0]), "div");
  sent.length = 0;
  r.dispatch({ t: "event", id, type: "wheel", seq: 11, deltaY: 100 });
  zoom = true;
  r.dispatch({ t: "event", id, type: "wheel", seq: 12, deltaY: -50 });
  expect(seen).toEqual([100, -50]);
  expect(sent.filter(isFrame("wheel"))).toEqual([
    { t: "wheel", seq: 11, prevented: false },
    { t: "wheel", seq: 12, prevented: true },
  ]);
  // A DOM listener canceling counts too (the chart/map libraries' own code, not React's).
  const node = r.body.kids![0];
  node.addEventListener("wheel", (e) => e.preventDefault());
  r.dispatch({ t: "event", id, type: "wheel", seq: 13, deltaY: 5 });
  expect(sent.filter(isFrame("wheel")).at(-1)).toEqual({ t: "wheel", seq: 13, prevented: true });
});

test("Solid's delegated handlers (`el.$$click`) make the host report the element's events", async () => {
  const { r, sent } = setup(h("div"));
  await tick();
  const button = r.createElement("button");
  button.type = "button";
  r.body.appendChild(button);
  button.$$click = () => {};
  await tick();
  expect(lastWireProps(opsOf(sent), button.hid)?.events).toEqual(["click"]);
  expect(typeof button.$$click).toBe("function");
});

test("a summary click toggles its details, closes its name group, and fires toggle once later", async () => {
  const toggles: unknown[] = [];
  const refs: Record<string, HostElement> = {};
  const { r, sent } = setup(
    h("div", null,
      h("details", { name: "faq", ref: (n) => (refs.a = n), onToggle: (e) => toggles.push(["a", e.type]) }, h("summary", { ref: (n) => (refs.sa = n) }, "A"), "a body"),
      h("details", { name: "faq", open: true, ref: (n) => (refs.b = n) }, h("summary", null, "B"), "b body"),
    ),
  );
  await tick();
  refs.b.addEventListener("toggle", testListener((e: TestEvent) => toggles.push(["b", e.oldState, e.newState])));
  // An unhandled click comes as a `document` event from the box under the pointer.
  r.dispatch({ type: "document", id: 0, target: refs.sa.hid, events: ["click"] });
  expect([refs.a.open, refs.b.open]).toEqual([true, false]);
  await null;
  expect(lastSetProps(commitOps(sent.at(-1)), refs.a.hid)?.attrs?.open).toBe("");
  expect(toggles).toEqual([]);
  await tick();
  expect(toggles).toEqual([["a", "toggle"], ["b", "open", "closed"]]);
  // Opened and closed again before the task: nothing changed, no event.
  refs.a.open = false;
  refs.a.open = true;
  await tick();
  expect(toggles.length).toBe(2);
});

test("showModal opens a dialog in the top layer; Escape cancels and closes it, and focus comes back", async () => {
  const heard: unknown[] = [];
  const refs: Record<string, HostElement> = {};
  const { r, sent } = setup(
    h("div", null,
      h("button", { ref: (n) => (refs.opener = n) }, "Open"),
      h("dialog", { ref: (n) => (refs.d = n), onCancel: () => heard.push("onCancel"), onClose: () => heard.push("onClose") },
        h("form", { method: "dialog" }, h("input", { ref: (n) => (refs.field = n) }), h("button", { value: "ok", ref: (n) => (refs.ok = n) }, "OK")),
      ),
    ),
  );
  await tick();
  refs.opener.focus();
  refs.d.showModal!();
  await null;
  const wired = requireValue(lastSetProps(opsOf(sent), refs.d.hid), "updated dialog props");
  expect([wired.modal, wired.attrs!.open, r.activeElement()]).toEqual([true, "", refs.field]);
  expect(() => refs.d.show!()).toThrow();
  // Escape in the focused field bubbles before performing the dialog's default action.
  r.dispatch({ type: "keydown", id: 0, key: "Escape" });
  expect([refs.d.open, r.activeElement()]).toEqual([false, refs.opener]);
  await tick();
  expect(heard).toEqual(["onCancel", "onClose"]);
  // A submit button in `<form method="dialog">` closes it with its value.
  refs.d.showModal!();
  r.dispatch({ type: "click", id: refs.ok.hid, target: refs.ok.hid });
  expect([refs.d.open, refs.d.returnValue]).toEqual([false, "ok"]);
});
