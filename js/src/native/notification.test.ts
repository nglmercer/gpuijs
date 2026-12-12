import { requestId, requireFrame } from "../../test-validation.ts";
import type { AppFrame } from "../protocol/messages.ts";
import {
  nextTurn as tick,
  testListener,
  attachTestHost as attachHost,
  reportHostEvent as hostEvent,
} from "../../test-fixtures.ts";
import { expect, test } from "bun:test";
import { Notification, Window } from "./native.ts";

const sent: AppFrame[] = [];
// The window whose scope the next Notification is constructed in (`null` = outside any
// scope); index.js supplies this from its renderer AsyncLocalStorage (`scopedWindow`).
let scopedWindowId: number | null = null;
attachHost({
  start: () => {},
  started: () => true,
  send: (msg) => sent.push(msg),
  render: () => {},
  scopedWindow: () => scopedWindowId,
});
// The host's answer to a `show`, as it arrives on the event socket (dialog pattern).
function answerShow(frame: AppFrame | undefined, result: { nativeId: number } | { error: string }) {
  const request = requireFrame(frame, "notification");
  hostEvent({ window: 1, type: "notification", req: requestId(request), nid: request.nid, ...result });
}

const shown = (frame: AppFrame | undefined, nativeId = 42) => answerShow(frame, { nativeId });
const failed = (frame: AppFrame | undefined, error = "no session bus") => answerShow(frame, { error });

test("permission is always granted and requestPermission resolves it", async () => {
  expect(Notification.permission).toBe("granted");
  expect(await Notification.requestPermission()).toBe("granted");
  const heard: unknown[] = [];
  expect(await Notification.requestPermission((p) => heard.push(p))).toBe("granted");
  expect(heard).toEqual(["granted"]);
});

test("constructing shows through a notification request and fires `show` on the host's answer", async () => {
  const events: unknown[] = [];
  const n = new Notification("Build finished", { body: "3 tests passed", tag: "build", silent: true, data: { id: 7 } });
  expect([n.title, n.body, n.tag, n.silent, n.data]).toEqual(["Build finished", "3 tests passed", "build", true, { id: 7 }]);
  const req = sent.at(-1);
  // `data` stays in JS; the host gets the desktop fields (async shell pattern, like dialog).
  expect(req).toMatchObject({
    t: "notification",
    op: "show",
    appName: "gpuijs",
    title: "Build finished",
    body: "3 tests passed",
    icon: "",
    tag: "build",
    silent: true,
  });
  expect(typeof req!.window).toBe("number"); // the focused window, when one is open
  expect(req).not.toHaveProperty("data");
  n.onclick = () => events.push("onclick");
  n.addEventListener("show", () => events.push("show"));
  n.onshow = () => events.push("onshow");
  shown(req, 101);
  await tick();
  expect(events).toEqual(["show", "onshow"]);
  expect(n._nativeId).toBe(101);
  n.close();
});

test("option defaults and coercion", async () => {
  const n = Reflect.construct(Notification, [42]) as Notification;
  expect([n.title, n.body, n.icon, n.tag, n.silent, n.data]).toEqual(["42", "", "", "", false, null]);
  expect(sent.at(-1)).toMatchObject({ t: "notification", op: "show", title: "42", body: "", silent: false });
  shown(sent.at(-1));
  await tick();
  n.close();
  expect(() => Reflect.construct(Notification, [])).toThrow(TypeError);
});

test("a failed show fires `error` once and closes the instance", async () => {
  const events: unknown[] = [];
  const n = new Notification("Nope");
  n.addEventListener("error", () => events.push("error"));
  n.addEventListener("close", () => events.push("close"));
  failed(sent.at(-1));
  await tick();
  n.close(); // already finished: no close message, no second event
  expect(events).toEqual(["error"]);
  expect(sent.at(-1)).toMatchObject({ t: "notification", op: "show" });
});

test("an asynchronous native display failure finishes the notification once", async () => {
  const events: string[] = [];
  const n = new Notification("Delivery failed");
  n.addEventListener("error", () => events.push("error"));
  n.addEventListener("close", () => events.push("close"));
  shown(sent.at(-1));
  await tick();
  hostEvent({ window: 1, type: "notification", nid: n._id, name: "error" });
  n.close();
  expect(events).toEqual(["error"]);
});

test("close() asks the host to dismiss and fires `close` once (reason 3), even if the daemon echoes it", async () => {
  const events: unknown[] = [];
  const n = new Notification("Dismiss me");
  const req = sent.at(-1);
  shown(req);
  await tick();
  n.addEventListener("close", testListener((e) => events.push(["close", e.reason, e.replaced])));
  n.close();
  n.close();
  expect(sent.at(-1)).toMatchObject({ t: "notification", op: "close", nid: n._id });
  // Reason 3 is "closed by the app" — the same code the host reports for a daemon
  // NotificationClosed answering our CloseNotification (which must not double-fire).
  hostEvent({ t: "event", id: 0, window: 1, type: "notification", nid: n._id, name: "close", reason: 3 });
  expect(events).toEqual([["close", 3, undefined]]);
});

test("host signals dispatch click (with the action) and close (with the reason); unknown ids are ignored", async () => {
  const events: unknown[] = [];
  const n = new Notification("Click me");
  shown(sent.at(-1));
  await tick();
  n.addEventListener("click", testListener((e) => events.push(["click", e.action])));
  n.addEventListener("close", testListener((e) => events.push(["close", e.reason])));
  hostEvent({ t: "event", id: 0, window: 1, type: "notification", nid: 99999, name: "click" });
  hostEvent({ t: "event", id: 0, window: 1, type: "notification", nid: n._id, name: "click", action: "default" });
  hostEvent({ t: "event", id: 0, window: 1, type: "notification", nid: n._id, name: "close", reason: 2 });
  expect(events).toEqual([
    ["click", "default"],
    ["close", 2],
  ]);
});

test("a new notification with a live tag closes the one it replaces (replaced: true)", async () => {
  const events: unknown[] = [];
  const first = new Notification("One", { tag: "chat" });
  shown(sent.at(-1), 201);
  await tick();
  first.addEventListener("close", testListener((e) => events.push(["first-closed", e.replaced, e.reason])));
  const second = new Notification("Two", { tag: "chat" });
  expect(events).toEqual([["first-closed", true, undefined]]);
  shown(sent.at(-1), 202);
  await tick();
  // The daemon may still report the replaced entry closing; it is already finished.
  hostEvent({ t: "event", id: 0, window: 1, type: "notification", nid: first._id, name: "close", reason: 1 });
  expect(events).toEqual([["first-closed", true, undefined]]);
  second.close();
});

test("the originating window wins over the focused one; focused is only the fallback", async () => {
  const focused = new Window({ title: "focused" });
  const background = new Window({ title: "background" });
  const bounds = { x: 0, y: 0, width: 800, height: 600 };
  hostEvent({ t: "event", type: "window", window: focused.id, name: "focus", focused: true, maximized: false, fullScreen: false, bounds });
  expect(Window.getFocusedWindow()).toBe(focused);

  try {
    // Constructed in the background window's scope: the request names it, even though
    // another window is focused — its click will focus the background window.
    scopedWindowId = background.id;
    const fromBackground = new Notification("From background");
    expect(sent.at(-1)!.window).toBe(background.id);
    shown(sent.at(-1));
    await tick();

    // Outside any scope: the focused window.
    scopedWindowId = null;
    const fromFocused = new Notification("From focused");
    expect(sent.at(-1)!.window).toBe(focused.id);
    shown(sent.at(-1));
    await tick();

    // A scope naming a window that is gone: still the focused-window fallback.
    scopedWindowId = 99999;
    const fromStale = new Notification("From stale scope");
    expect(sent.at(-1)!.window).toBe(focused.id);
    shown(sent.at(-1));
    await tick();

    fromBackground.close();
    fromFocused.close();
    fromStale.close();
  } finally {
    scopedWindowId = null;
    for (const win of [background, focused])
      hostEvent({ t: "event", type: "window", window: win.id, name: "close", focused: false, maximized: false, fullScreen: false, bounds });
  }
  expect([Window.fromId(focused.id), Window.fromId(background.id)]).toEqual([null, null]);
});

test("reassigning an on* handler replaces it; null clears it", async () => {
  const events: unknown[] = [];
  const n = new Notification("Handlers");
  shown(sent.at(-1));
  await tick();
  n.onclick = () => events.push("first");
  n.onclick = () => events.push("second");
  hostEvent({ t: "event", id: 0, window: 1, type: "notification", nid: n._id, name: "click", action: "default" });
  n.onclick = null;
  hostEvent({ t: "event", id: 0, window: 1, type: "notification", nid: n._id, name: "click", action: "default" });
  expect(events).toEqual(["second"]);
  expect(n.onclick).toBeNull();
  n.close();
});

test("env.ts installs Notification as a global", async () => {
  const env = new URL("../env/env.ts", import.meta.url).href;
  const p = Bun.spawnSync([
    process.execPath,
    "-e",
    `await import(${JSON.stringify(env)});
     const heard: unknown[] = [];
     const n = new Notification("Hi", { body: "there" });
     n.onerror = () => heard.push("error");
     await new Promise((r) => setTimeout(r, 20));
     const permission = await Notification.requestPermission();
     console.log(JSON.stringify([
       typeof Notification, Notification.permission, permission,
       n instanceof Notification, n instanceof EventTarget, n.title, heard,
       window.Notification === Notification,
     ]));`,
  ]);
  if (p.exitCode !== 0) throw new Error(p.stderr.toString());
  // No socket in this process: showing fails gracefully with an `error` event.
  expect(JSON.parse(p.stdout.toString())).toEqual([
    "function", "granted", "granted", true, true, "Hi", ["error"], true,
  ]);
});
