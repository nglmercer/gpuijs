import { isFrame, requestId, requireFrame } from "../../test-validation.ts";
import type { AppFrame } from "../protocol/messages.ts";
import {
  nextTurn as tick,
  type TestEvent,
  attachTestHost as attachHost,
  reportHostEvent as hostEvent,
} from "../../test-fixtures.ts";
import { expect, test } from "bun:test";
import os from "node:os";
import path from "node:path";
import { ClipboardItem, Menu, MenuItem, Tray, Window, app, argvUrls, clipboard, dialog, wire } from "./native.ts";

const sent: AppFrame[] = [];
const hostCalls: unknown[] = [];
let started = false;
let connects = 0;
attachHost({
  start: () => {
    hostCalls.push("start");
    return (started = true);
  },
  started: () => started,
  connect: () => {
    hostCalls.push("connect");
    return (connects += 1);
  },
  send: (msg) => sent.push(msg),
  render: () => {},
});
test("templates become the host's items: roles filled in, menu roles expanded, hidden items left out", () => {
  const menu = Menu.buildFromTemplate([
    { role: "appMenu" },
    { label: "File", submenu: [{ label: "Open…", accelerator: "CmdOrCtrl+O" }, { type: "separator" }, { label: "Secret", visible: false }] },
    { role: "editMenu" },
  ]);
  const items = wire(menu, new Map());
  expect(items.map((i) => i.label)).toEqual(["gpuijs", "File", "Edit"]);
  expect(items![0]!.submenu!.map((i) => i.role ?? i.type)).toEqual(
    ["about", "separator", "services", "separator", "hide", "hideOthers", "unhide", "separator", "quit"],
  );
  expect(items![0]!.submenu!.at(-1)).toMatchObject({ label: "Quit gpuijs", accelerator: "CmdOrCtrl+Q", enabled: true });
  expect(items![1]!.submenu!.map((i) => i.label)).toEqual(["Open…", ""]);
  expect(items![1]!.submenu![0]).toMatchObject({ type: "normal", accelerator: "CmdOrCtrl+O", submenu: [] });
  expect(items![2]!.submenu!.find((i) => i.role === "selectAll")!.label).toBe("Select All");
});

test("clicks run `click`; checkboxes toggle and radio items take their group's check", async () => {
  new Window({ titleBarStyle: "hidden" });
  const clicks: unknown[] = [];
  const menu = Menu.buildFromTemplate([
    {
      label: "View",
      submenu: [
        { label: "Grid", type: "checkbox", click: (item) => clicks.push(item.checked) },
        { type: "separator" },
        { label: "Small", type: "radio", checked: true },
        { label: "Large", type: "radio" },
      ],
    },
  ]);
  Menu.setApplicationMenu(menu);
  await tick();
  const [view] = requireFrame(sent.findLast(isFrame("menu")), "menu").items;
  const [grid, , small, large] = view.submenu!;

  hostEvent({ t: "event", type: "menu", item: grid.id });
  expect(clicks).toEqual([true]);
  hostEvent({ t: "event", type: "menu", item: large.id });
  const items = menu!.items![0]!.submenu!.items!;
  expect([items[2].checked, items[3].checked]).toEqual([false, true]);
  // The change goes back to the host, as Electron's live items do.
  await tick();
  const resent = requireFrame(sent.findLast(isFrame("menu")), "menu").items[0]!.submenu;
  expect(resent!.map((i) => i.checked)).toEqual([true, false, false, true]);
  expect(small.id).toBe(resent![2].id);
});

test("dialogs resolve with the host's answer; window state follows its events", async () => {
  const win = Window.getAllWindows()[0];
  const answer = dialog.showOpenDialog(win, { properties: ["openFile", "multiSelections"] });
  const req = sent.at(-1);
  expect(req).toMatchObject({ t: "dialog", kind: "open", options: { properties: ["openFile", "multiSelections"] } });
  // The host stamps its window on the event; it must not leak into the dialog's answer.
  hostEvent({ t: "event", type: "dialog", id: 0, req: requestId(req), window: 1, canceled: false, filePaths: ["/tmp/a"] });
  expect(await answer).toEqual({ canceled: false, filePaths: ["/tmp/a"] });

  const seen: unknown[] = [];
  for (const name of ["focus", "maximize", "enter-full-screen"]) win.on(name, () => seen.push(name));
  const bounds = { x: 0, y: 0, width: 800, height: 600 };
  hostEvent({ t: "event", type: "window", window: win.id, name: "focus", focused: true, maximized: false, fullScreen: false, bounds });
  hostEvent({ t: "event", type: "window", window: win.id, name: "resize", focused: true, maximized: true, fullScreen: true, bounds });
  expect(seen).toEqual(["focus", "maximize", "enter-full-screen"]);
  expect([win.isFocused(), win.isMaximized(), win.getSize()]).toEqual([true, true, [800, 600]]);
});

test("dialogs pass Electron's options through verbatim, with or without a window", async () => {
  const win = Window.getAllWindows()[0];

  const opened = dialog.showOpenDialog({
    properties: ["openDirectory"],
    buttonLabel: "Choose",
    defaultPath: "/tmp/picked",
    title: "Pick a folder",
    filters: [{ name: "Markdown", extensions: ["md"] }],
  });
  expect(sent.at(-1)).toMatchObject({
    t: "dialog",
    kind: "open",
    window: 0,
    options: {
      properties: ["openDirectory"],
      buttonLabel: "Choose",
      defaultPath: "/tmp/picked",
      title: "Pick a folder",
      filters: [{ name: "Markdown", extensions: ["md"] }],
    },
  });
  hostEvent({ t: "event", type: "dialog", id: 0, req: requestId(sent.at(-1)), canceled: true, filePaths: [] });
  expect(await opened).toEqual({ canceled: true, filePaths: [] });

  const saved = dialog.showSaveDialog(win, {
    defaultPath: "notes.md",
    buttonLabel: "Save",
    title: "Save note",
    filters: [{ name: "Markdown", extensions: ["md"] }],
  });
  expect(sent.at(-1)).toMatchObject({
    t: "dialog",
    kind: "save",
    window: win.id,
    options: { defaultPath: "notes.md", buttonLabel: "Save", title: "Save note" },
  });
  hostEvent({ t: "event", type: "dialog", id: 0, req: requestId(sent.at(-1)), canceled: false, filePath: "/tmp/notes.md" });
  expect(await saved).toEqual({ canceled: false, filePath: "/tmp/notes.md" });
});

test("showMessageBox carries defaultId/cancelId to the host; showErrorBox is an OK error box", async () => {
  const win = Window.getAllWindows()[0];
  const answer = dialog.showMessageBox(win, {
    type: "warning",
    message: "Delete this note?",
    detail: "You can't undo this.",
    buttons: ["Delete", "Cancel"],
    defaultId: 1,
    cancelId: 1,
    title: "Notes",
  });
  expect(sent.at(-1)).toMatchObject({
    t: "dialog",
    kind: "message",
    window: win.id,
    options: { type: "warning", message: "Delete this note?", buttons: ["Delete", "Cancel"], defaultId: 1, cancelId: 1, title: "Notes" },
  });
  hostEvent({ t: "event", type: "dialog", id: 0, req: requestId(sent.at(-1)), response: 1, checkboxChecked: false });
  expect(await answer).toEqual({ response: 1, checkboxChecked: false });

  const errored = dialog.showErrorBox("Save failed", "The disk is full.");
  expect(sent.at(-1)).toMatchObject({
    t: "dialog",
    kind: "errorbox",
    window: 0,
    options: { title: "Save failed", message: "The disk is full." },
  });
  // Displayed (a window prompt, the macOS alert, or a spawned zenity/kdialog): no `error`, resolves.
  hostEvent({ t: "event", type: "dialog", id: 0, req: requestId(sent.at(-1)), response: 0, checkboxChecked: false });
  expect(await errored).toBeUndefined();

  // Nothing could be shown (windowless Linux/Windows with no zenity/kdialog: the host wrote the
  // error to stderr instead): the reply's `error` rejects, never a silent success.
  const unshown = dialog.showErrorBox("Save failed", "The disk is full.");
  hostEvent({
    t: "event",
    type: "dialog",
    id: 0,
    req: requestId(sent.at(-1)),
    error: "showErrorBox could not be displayed: no open window, and no zenity or kdialog found to show it on; the error was written to stderr instead",
  });
  await expect(unshown).rejects.toThrow("could not be displayed");
});

test("each Window has its own id, state, methods and close teardown", () => {
  const first = Window.getAllWindows()[0];
  const second = new Window({ width: 480, height: 320 });
  expect(Window.getAllWindows()).toEqual([first, second]);
  expect(Window.fromId(second.id)).toBe(second);

  second.setBounds({ x: 20, y: 30, width: 640, height: 480 });
  second.setAlwaysOnTop(true);
  second.hide();
  expect(sent.at(-3)).toMatchObject({ t: "win", op: "setBounds", window: second.id });
  expect(sent.at(-2)).toMatchObject({ t: "win", op: "setAlwaysOnTop", window: second.id });
  expect(sent.at(-1)).toMatchObject({ t: "win", op: "hide", window: second.id });
  expect([second.getPosition(), second.isAlwaysOnTop(), second.isVisible()]).toEqual([[20, 30], true, false]);

  hostEvent({ t: "event", type: "window", window: second.id, name: "focus", focused: true, maximized: false, fullScreen: false, bounds: second.getBounds() });
  expect(Window.getFocusedWindow()).toBe(second);
  const events: unknown[] = [];
  second.on("close", () => events.push("close"));
  second.on("closed", () => events.push("closed"));
  hostEvent({ t: "event", type: "window", window: second.id, name: "close", focused: false, maximized: false, fullScreen: false, bounds: second.getBounds() });
  expect(events).toEqual(["close", "closed"]);
  expect([second.isDestroyed(), Window.fromId(second.id), Window.getAllWindows()]).toEqual([true, null, [first]]);
});

test("app paths, dock calls and popup coordinates use Electron-shaped arguments", () => {
  app.setName("Fixture");
  app.dock.setBadge("3");
  const bounce = app.dock.bounce("critical");
  app.dock.cancelBounce(bounce);
  Menu.buildFromTemplate([{ label: "Open" }]).popup({ x: 120, y: 80 });

  expect(sent.at(-5)).toMatchObject({ t: "app", op: "setName", arg: "Fixture", window: 0 });
  expect(sent.at(-4)).toMatchObject({ t: "app", op: "setDockBadge", arg: "3", window: 0 });
  expect(sent.at(-3)).toMatchObject({ t: "app", op: "dockBounce", arg: { id: bounce, type: "critical" }, window: 0 });
  expect(sent.at(-2)).toMatchObject({ t: "app", op: "cancelDockBounce", arg: bounce, window: 0 });
  expect(sent.at(-1)).toMatchObject({ t: "popup", x: 120, y: 80, window: Window.getAllWindows()[0].id });
  expect(app.getName()).toBe("Fixture");
  const userData = process.platform === "win32"
    ? path.join(process.env.APPDATA ?? path.join(os.homedir(), "AppData", "Roaming"), "gpuijs")
    : process.platform === "darwin"
      ? path.join(os.homedir(), "Library", "Application Support", "gpuijs")
      : path.join(process.env.XDG_DATA_HOME ?? path.join(os.homedir(), ".local", "share"), "gpuijs");
  expect(app.getPath("userData")).toBe(userData);
  app.setName("gpuijs");
  app.dock.setBadge("");
});

test("clipboard writes and reads text through the host; items keep an HTML form while the text is theirs", async () => {
  const write = clipboard.writeText("hello");
  expect(sent.at(-1)).toMatchObject({ t: "clipboard", op: "write", text: "hello", window: 0 });
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)) });
  await expect(write).resolves.toBeUndefined();

  const read = clipboard.readText();
  expect(sent.at(-1)).toMatchObject({ t: "clipboard", op: "read", window: 0 });
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)), text: "hello" });
  expect(await read).toBe("hello");

  // Nothing readable on the clipboard reads as empty text, as in a browser.
  const empty = clipboard.readText();
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)), text: null });
  expect(await empty).toBe("");

  const item = new ClipboardItem({ "text/plain": new Blob(["plain"], { type: "text/plain" }), "text/html": "<b>plain</b>" });
  expect(item.types).toEqual(["text/plain", "text/html"]);
  const writing = clipboard.write([item]);
  await tick();
  expect(sent.at(-1)).toMatchObject({ t: "clipboard", op: "write", text: "plain", window: 0 });
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)) });
  await writing;

  const reading = clipboard.read();
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)), text: "plain" });
  const [back] = await reading;
  expect(back).toBeInstanceOf(ClipboardItem);
  expect(back.types).toEqual(["text/plain", "text/html"]);
  expect(await (await back.getType("text/html")).text()).toBe("<b>plain</b>");
  await expect(back.getType("image/png")).rejects.toMatchObject({ name: "NotFoundError" });

  // Once the system text is someone else's, the remembered HTML no longer rides along.
  const reread = clipboard.read();
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)), text: "theirs" });
  expect((await reread)[0].types).toEqual(["text/plain"]);

  const failed = clipboard.readText();
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)), error: "denied" });
  await expect(failed).rejects.toMatchObject({ name: "NotAllowedError", message: "denied" });
});

test("clipboard image representations write and read through the host", async () => {
  const imageOnly = new ClipboardItem({ "image/png": new Blob(["png"], { type: "image/png" }) });
  const writing = clipboard.write([imageOnly]);
  await tick();
  expect(sent.at(-1)).toMatchObject({ t: "clipboard", op: "write", imageType: "image/png", image: "cG5n", window: 0 });
  expect((sent.at(-1) as { text?: string }).text).toBeUndefined();
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)) });
  await writing;

  const reading = clipboard.read();
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)), text: null, imageType: "image/png", image: "cG5n" });
  const [back] = await reading;
  expect(back.types).toEqual(["image/png"]);
  expect(await (await back.getType("image/png")).text()).toBe("png");

  const mixed = new ClipboardItem({ "text/plain": "caption", "image/png": new Blob(["png"], { type: "image/png" }) });
  const mixedWrite = clipboard.write([mixed]);
  await tick();
  expect(sent.at(-1)).toMatchObject({ t: "clipboard", op: "write", text: "caption", imageType: "image/png", image: "cG5n", window: 0 });
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)) });
  await mixedWrite;
});

test("clipboard.write with only unsupported types rejects without touching the clipboard; a refused host write rejects too", async () => {
  const writesBefore = sent.filter((m) => m.t === "clipboard" && "op" in m && m.op === "write").length;
  const unsupported = new ClipboardItem({ "application/pdf": new Blob(["pdf"], { type: "application/pdf" }) });
  await expect(clipboard.write([unsupported])).rejects.toMatchObject({ name: "NotAllowedError" });
  expect(sent.filter((m) => m.t === "clipboard" && "op" in m && m.op === "write").length).toBe(writesBefore);

  // The host answering `error` (e.g. a dropped Wayland write) makes the write reject.
  const refused = clipboard.writeText("hello");
  expect(sent.at(-1)).toMatchObject({ t: "clipboard", op: "write", text: "hello", window: 0 });
  hostEvent({ t: "event", type: "clipboard", req: requestId(sent.at(-1)), error: "writing to the clipboard failed" });
  await expect(refused).rejects.toMatchObject({ name: "NotAllowedError", message: "writing to the clipboard failed" });
});

test("setAsDefaultProtocolClient asks the host to register and resolves from its answer", async () => {
  const registering = app.setAsDefaultProtocolClient("MyApp");
  expect(sent.at(-1)).toMatchObject({ t: "protocol", op: "register", scheme: "MyApp", path: null, args: [], window: 0 });
  expect(requireFrame(sent.at(-1), "protocol").appName).toEqual(expect.any(String));
  hostEvent({ t: "event", type: "protocol", req: requestId(sent.at(-1)), ok: true });
  await expect(registering).resolves.toBe(true);

  // Electron's executable override rides along; a refused host answer resolves false.
  const refused = app.setAsDefaultProtocolClient("myapp", "/opt/fixture", ["--flag"]);
  expect(sent.at(-1)).toMatchObject({ t: "protocol", scheme: "myapp", path: "/opt/fixture", args: ["--flag"] });
  hostEvent({ t: "event", type: "protocol", req: requestId(sent.at(-1)), ok: false, error: "no xdg-mime" });
  await expect(refused).resolves.toBe(false);
});

test("requestSingleInstanceLock asks the host and resolves from its answer", async () => {
  const locking = app.requestSingleInstanceLock("fixture-key");
  expect(sent.at(-1)).toMatchObject({
    t: "singleinstance",
    key: "fixture-key",
    cwd: process.cwd(),
    window: 0,
  });
  expect(requireFrame(sent.at(-1), "singleinstance").args.length).toBeGreaterThan(0);
  hostEvent({ t: "event", type: "single-instance", req: requestId(sent.at(-1)), ok: true });
  await expect(locking).resolves.toBe(true);

  const refused = app.requestSingleInstanceLock("fixture-key");
  hostEvent({ t: "event", type: "single-instance", req: requestId(sent.at(-1)), ok: false });
  await expect(refused).resolves.toBe(false);
});

test.skipIf(process.platform !== "linux")("Linux lock setup errors differ from a forwarded launch", async () => {
  const locking = app.requestSingleInstanceLock("fixture-key");
  hostEvent({
    t: "event", type: "single-instance", req: requestId(sent.at(-1)),
    ok: false, error: "read-only runtime directory",
  });
  await expect(locking).rejects.toThrow("read-only runtime directory");
});

test("second-instance emits Electron's arguments and forwards URL arguments to open-url", () => {
  const instances: unknown[] = [];
  const urls: unknown[] = [];
  const second = (_event: unknown, args: string[], cwd: string) => instances.push([args, cwd]);
  const openUrl = (_event: unknown, url: string) => urls.push(url);
  app.on("second-instance", second);
  app.on("open-url", openUrl);
  hostEvent({
    t: "event",
    type: "second-instance",
    args: ["bun", "app.js", "myapp://forwarded", "--flag"],
    cwd: "C:\\work",
  });
  expect(instances).toEqual([[["bun", "app.js", "myapp://forwarded", "--flag"], "C:\\work"]]);
  expect(urls).toEqual(["myapp://forwarded"]);
  app.off("second-instance", second);
  app.off("open-url", openUrl);
});

test("argv URL scanning picks scheme arguments and leaves bundle paths and flags", () => {
  expect(argvUrls(["/usr/bin/bun", ".gpuijs/app.js", "myapp://open/1", "--flag"])).toEqual(["myapp://open/1"]);
  expect(argvUrls(["myapp:open", "https://example.com/x", "not a url", ""])).toEqual(["myapp:open", "https://example.com/x"]);
  expect(argvUrls(["C:\\Users\\app\\.gpuijs\\app.js", "C:/Users/app/.gpuijs/app.js", "myapp://open"])).toEqual(["myapp://open"]);
  expect(argvUrls()).toEqual([]);
  expect(argvUrls([42, null])).toEqual([]);
});

test("a cold open-url whose listener opens a window connects before that listener runs", async () => {
  // The carried-over macOS cold-link claim, simulated JS-side (the host side
  // is `deferred_bridge_queues_until_the_socket_attaches` in src/render/bridge.rs,
  // and `src/main.rs` starts the event loop before JS connects): a URL
  // arrives before any listener exists, and the listener that receives it
  // creates a Window inside the handler. Registering the listener must
  // connect to the host *before* the handler runs — so the window it opens
  // is not what establishes the connection the URL arrived on.
  const callsBefore = hostCalls.length;
  const seen: unknown[] = [];
  hostEvent({ t: "event", type: "open-url", url: "myapp://cold-window" });
  const listener = (event: TestEvent, url: string) => {
    seen.push(`listener:${url}`);
    const win = new Window({ title: "Cold link" });
    seen.push(`window:${win.id}`);
  };
  app.on("open-url", listener);
  // `newListener` fires before the listener is added: the connect has
  // already happened synchronously, before any flush delivers the URL.
  expect(hostCalls.slice(callsBefore)).toEqual(["connect"]);
  await tick();
  expect(seen).toEqual([`listener:myapp://cold-window`, expect.stringMatching(/^window:\d+$/)]);
  // The window opened inside the handler went through the already-open
  // connection (connect first, then the window's start) — no deadlock, no
  // lost URL.
  expect(hostCalls.slice(callsBefore)).toEqual(["connect", "start"]);
  expect(Window.getAllWindows().length).toBeGreaterThan(0);
  // Restore the no-listener state the next test relies on.
  app.off("open-url", listener);
  expect(app.listenerCount("open-url")).toBe(0);
});

test("open-url host events queue until a listener exists, then flush to it", async () => {
  // No `open-url` listener yet (this suite never adds one earlier).
  hostEvent({ t: "event", type: "open-url", url: "myapp://open/1" });
  hostEvent({ t: "event", type: "open-url", url: "myapp://open/2" });
  const heard: unknown[] = [];
  const connectsBefore = connects;
  app.on("open-url", (event, url) => heard.push([typeof event.preventDefault, url]));
  // Registering the listener connects to the host at once: the host must not
  // wait for a first window that a cold macOS link's listener creates itself.
  expect(connects).toBe(connectsBefore + 1);
  // Flushed on a microtask, once the listener counts.
  await tick();
  expect(heard).toEqual([
    ["function", "myapp://open/1"],
    ["function", "myapp://open/2"],
  ]);
  // With a listener in place, later URLs arrive at once.
  hostEvent({ t: "event", type: "open-url", url: "myapp://open/3" });
  expect(heard.at(-1)).toEqual(["function", "myapp://open/3"]);
});

test("bounds snapshots derive resize and move from what changed, and nothing from what didn't", async () => {
  const win = new Window({ width: 800, height: 600 });
  const seen: unknown[] = [];
  for (const name of ["ready-to-show", "focus", "blur", "resize", "move", "minimize", "restore"]) {
    win.on(name, () => seen.push(name));
  }
  const snap = (name: string, bounds: ReturnType<Window["getBounds"]>, extra = {}) =>
    hostEvent({
      t: "event",
      type: "window",
      window: win.id,
      name,
      focused: false,
      maximized: false,
      minimized: false,
      fullScreen: false,
      bounds,
      ...extra,
    });
  const at = (x: number, y: number, width: number, height: number) => ({ x, y, width, height });

  // The first snapshot establishes the baseline: no geometry events for the opening size.
  snap("ready-to-show", at(10, 20, 800, 600));
  expect(seen).toEqual(["ready-to-show"]);

  // A move changes only the origin; a resize only the size; both change both.
  snap("bounds", at(110, 20, 800, 600));
  snap("resize", at(110, 20, 900, 600));
  snap("bounds", at(210, 120, 900, 700));
  // Rereported snapshots and a focus change move nothing.
  snap("bounds", at(210, 120, 900, 700));
  snap("focus", at(210, 120, 900, 700), { focused: true });
  snap("focus", at(210, 120, 900, 700), { focused: true });
  snap("blur", at(210, 120, 900, 700), { focused: false });
  snap("blur", at(210, 120, 900, 700), { focused: false });
  // A plain blur is held briefly (in case a minimize is right behind it);
  // its timer fires it.
  await new Promise((r) => setTimeout(r, 80));
  expect(seen).toEqual(["ready-to-show", "move", "resize", "resize", "move", "focus", "blur"]);
  expect([win.getPosition(), win.getSize()]).toEqual([[210, 120], [900, 700]]);

  // Minimized state derives minimize/restore, and isMinimized follows it.
  snap("state-change", at(210, 120, 900, 700), { minimized: true });
  expect(win.isMinimized()).toBe(true);
  snap("state-change", at(210, 120, 900, 700), { minimized: true });
  snap("state-change", at(210, 120, 900, 700), { minimized: false });
  expect(seen.slice(-2)).toEqual(["minimize", "restore"]);
  expect(win.isMinimized()).toBe(false);

  // A minimized window is not focused, even if the snapshot still says it is: the
  // minimize carries the blur, and the restore carries the focus back.
  snap("focus", at(210, 120, 900, 700), { focused: true });
  snap("state-change", at(210, 120, 900, 700), { focused: true, minimized: true });
  expect(win.isFocused()).toBe(false);
  snap("state-change", at(210, 120, 900, 700), { focused: true, minimized: false });
  expect(seen.slice(-5)).toEqual(["focus", "minimize", "blur", "restore", "focus"]);
  expect(win.isFocused()).toBe(true);

  // `setSize` updates the JS bounds at once; the host's confirmation of the same
  // size is still a resize.
  win.setSize(1000, 700);
  snap("bounds", at(210, 120, 1000, 700), { focused: true });
  expect(seen.at(-1)).toBe("resize");

  win.restore();
  expect(sent.at(-1)).toMatchObject({ t: "win", op: "restore", window: win.id });
});

test("show and hide fire once per change from show()/hide()", () => {
  const win = Window.getAllWindows().at(-1);
  const seen: unknown[] = [];
  win!.on("show", () => seen.push("show"));
  win!.on("hide", () => seen.push("hide"));
  win!.show();
  win!.hide();
  win!.hide();
  win!.show();
  expect(seen).toEqual(["hide", "show"]);
  expect(win!.isVisible()).toBe(true);
});

test("a snapshot that re-shows a hidden window (focus/activate) fires show and restores isVisible", async () => {
  const win = new Window({ width: 640, height: 400 });
  const seen: unknown[] = [];
  for (const name of ["show", "hide", "focus", "blur", "minimize", "restore"]) win.on(name, () => seen.push(name));
  const bounds = { x: 10, y: 20, width: 640, height: 400 };
  const snap = (name: string, extra = {}) =>
    hostEvent({
      t: "event",
      type: "window",
      window: win.id,
      name,
      focused: false,
      maximized: false,
      minimized: false,
      fullScreen: false,
      visible: true,
      bounds,
      ...extra,
    });
  snap("ready-to-show");

  // `hide()` is optimistic; the host's confirmation changes nothing more.
  win.hide();
  expect([win.isVisible(), seen]).toEqual([false, ["hide"]]);
  snap("blur", { visible: false });
  expect(seen).toEqual(["hide"]);

  // `focus()` goes to the host's activate, which re-maps the window: no JS
  // `show()` call happens, but the snapshot reporting it shown fires `show`
  // (ahead of `focus`) and `isVisible()` reads true again.
  win.focus();
  snap("focus", { visible: true, focused: true });
  expect([win.isVisible(), win.isFocused()]).toEqual([true, true]);
  expect(seen.slice(-2)).toEqual(["show", "focus"]);

  // A minimized window is still shown: no `hide` on minimize, no `show` on
  // restore, however often its snapshot rereports `visible: true`.
  snap("state-change", { visible: true, focused: true, minimized: true });
  snap("state-change", { visible: true, focused: true, minimized: false });
  expect(seen.slice(-4)).toEqual(["minimize", "blur", "restore", "focus"]);
  expect(seen.filter((name) => name === "show" || name === "hide")).toEqual(["hide", "show"]);

  await new Promise((r) => setTimeout(r, 80));
});

test("a startup snapshot arriving after an immediate hide does not fire a spurious show", () => {
  const win = new Window({ width: 640, height: 400 });
  const seen: unknown[] = [];
  for (const name of ["ready-to-show", "show", "hide", "focus"]) win.on(name, () => seen.push(name));
  const bounds = { x: 10, y: 20, width: 640, height: 400 };
  const snap = (name: string, extra = {}) =>
    hostEvent({
      t: "event",
      type: "window",
      window: win.id,
      name,
      focused: false,
      maximized: false,
      minimized: false,
      fullScreen: false,
      visible: true,
      bounds,
      ...extra,
    });

  // The app hides the window before the host's first snapshot arrives: that
  // snapshot was captured at open (visible: true) but is delivered now.
  win.hide();
  expect([win.isVisible(), seen]).toEqual([false, ["hide"]]);
  snap("ready-to-show");
  snap("state-change");
  snap("bounds");
  expect(seen).toEqual(["hide", "ready-to-show"]);
  expect(win.isVisible()).toBe(false);

  // The host's confirmation of the hide adds nothing; a genuine re-show
  // after it (focus/activate) still fires `show`.
  snap("state-change", { visible: false });
  expect(seen).toEqual(["hide", "ready-to-show"]);
  snap("focus", { visible: true, focused: true });
  expect(seen.slice(-2)).toEqual(["show", "focus"]);
  expect(win.isVisible()).toBe(true);
});

test("a snapshot captured between a rapid hide and show does not fire a spurious hide", () => {
  const win = new Window({ width: 640, height: 400 });
  const seen: unknown[] = [];
  for (const name of ["show", "hide"]) win.on(name, () => seen.push(name));
  const bounds = { x: 10, y: 20, width: 640, height: 400 };
  const snap = (name: string, extra = {}) =>
    hostEvent({
      t: "event",
      type: "window",
      window: win.id,
      name,
      focused: false,
      maximized: false,
      minimized: false,
      fullScreen: false,
      visible: true,
      bounds,
      ...extra,
    });
  snap("ready-to-show");

  win.hide();
  win.show();
  expect(seen).toEqual(["hide", "show"]);
  // Captured after the host applied the hide but before the show: delivering
  // it now must not undo the show JS already reported.
  snap("state-change", { visible: false });
  expect([win.isVisible(), seen]).toEqual([true, ["hide", "show"]]);
  // The host's confirmation of the show adds nothing either.
  snap("state-change", { visible: true });
  expect(seen).toEqual(["hide", "show"]);
});

test("one snapshot carrying a new origin and a new size fires resize and move together", () => {
  const win = new Window({ width: 640, height: 400 });
  const seen: unknown[] = [];
  for (const name of ["ready-to-show", "resize", "move"]) win.on(name, () => seen.push(name));
  const snap = (bounds: ReturnType<Window["getBounds"]>) =>
    hostEvent({
      t: "event",
      type: "window",
      window: win.id,
      name: "bounds",
      focused: false,
      maximized: false,
      minimized: false,
      fullScreen: false,
      bounds,
    });
  hostEvent({
    t: "event",
    type: "window",
    window: win.id,
    name: "ready-to-show",
    focused: false,
    maximized: false,
    minimized: false,
    fullScreen: false,
    bounds: { x: 100, y: 100, width: 400, height: 300 },
  });
  // A top-left corner resize, in a single host snapshot.
  snap({ x: 60, y: 70, width: 440, height: 330 });
  expect(seen).toEqual(["ready-to-show", "resize", "move"]);
  expect([win.getPosition(), win.getSize()]).toEqual([[60, 70], [440, 330]]);
});

test("a blur snapshot ahead of its minimize is held so minimize fires first; a plain blur still fires", async () => {
  const win = new Window({ width: 640, height: 400 });
  const seen: unknown[] = [];
  for (const name of ["focus", "blur", "minimize", "restore"]) win.on(name, () => seen.push(name));
  const bounds = { x: 0, y: 0, width: 640, height: 400 };
  const snap = (name: string, extra: Record<string, unknown>) =>
    hostEvent({
      t: "event",
      type: "window",
      window: win.id,
      name,
      maximized: false,
      minimized: false,
      fullScreen: false,
      visible: true,
      bounds,
      ...extra,
    });
  snap("ready-to-show", { focused: false });
  snap("focus", { focused: true });
  expect(seen).toEqual(["focus"]);

  // X11 can deliver FocusOut before the minimized snapshot: the blur is
  // held (`isFocused()` already reads false), and the minimize that lands
  // in the hold window fires first, the held blur right after it.
  snap("blur", { focused: false });
  expect([seen, win.isFocused(), win.isMinimized()]).toEqual([["focus"], false, false]);
  snap("state-change", { focused: false, minimized: true });
  expect(seen).toEqual(["focus", "minimize", "blur"]);
  expect(win.isMinimized()).toBe(true);

  // Restore carries the focus back, as before.
  snap("state-change", { focused: true, minimized: false });
  expect(seen.slice(-2)).toEqual(["restore", "focus"]);

  // A plain blur (no minimize behind it) fires when the hold expires...
  snap("blur", { focused: false });
  expect(seen.at(-1)).toBe("focus");
  await new Promise((r) => setTimeout(r, 80));
  expect(seen.at(-1)).toBe("blur");

  // ...and a held blur flushes ahead of a focus that lands first, so a
  // rapid blur/focus pair still reads blur-then-focus.
  snap("focus", { focused: true });
  snap("blur", { focused: false });
  snap("focus", { focused: true });
  expect(seen.slice(-2)).toEqual(["blur", "focus"]);
});

test("window-all-closed is emitted and quits by default only when unhandled", async () => {
  const { app } = await import("./native.ts");
  const before = sent.length;
  hostEvent({ t: "event", type: "app", name: "window-all-closed" });
  expect(sent.at(-1)).toMatchObject({ t: "app", op: "quit", window: 0 });

  const heard: unknown[] = [];
  const listener = () => heard.push("window-all-closed");
  app.on("window-all-closed", listener);
  hostEvent({ t: "event", type: "app", name: "window-all-closed" });
  expect(heard).toEqual(["window-all-closed"]);
  expect(sent.length).toBe(before + 1);
  app.off("window-all-closed", listener);
});

test("a tray coalesces updates, routes live menu callbacks and ignores stale clicks after destroy", async () => {
  const win = new Window();
  const tray = new Tray("network-wired");
  const seen: string[] = [];
  for (const event of ["ready", "unavailable", "click"]) tray.on(event, () => seen.push(event));
  expect(tray.isAvailable()).toBe(false);
  tray.setToolTip("Audio");
  const menu = Menu.buildFromTemplate([
    { label: "Show", click: () => win.show() },
    { label: "Hide", click: () => win.hide() },
    { type: "separator" },
    { label: "Quit", click: () => app.quit() },
  ]);
  tray.setContextMenu(menu);
  await tick();
  const frames = sent.filter(isFrame("tray")).filter(frame => frame.tray === tray.id);
  expect(frames).toHaveLength(1);
  const state = frames[0].state!;
  expect(state).toMatchObject({ icon: "network-wired", tooltip: "Audio" });
  expect(state.items.map(item => item.label)).toEqual(["Show", "Hide", "", "Quit"]);
  const report = (name: string) => hostEvent({ type: "tray", tray: tray.id, name });
  const click = (index: number) => hostEvent({ type: "menu", tray: tray.id, item: state.items[index].id });
  report("ready");
  report("ready");
  report("click");
  expect(tray.isAvailable()).toBe(true);
  click(1);
  expect(win.isVisible()).toBe(false);
  click(0);
  expect(win.isVisible()).toBe(true);
  click(3);
  expect(sent.at(-1)).toMatchObject({ t: "app", op: "quit" });
  menu.items[1].enabled = false;
  await tick();
  expect(requireFrame(sent.findLast(isFrame("tray")), "tray").state!.items[1].enabled).toBe(false);
  click(1);
  expect(win.isVisible()).toBe(true);
  tray.setContextMenu(null);
  await tick();
  expect(requireFrame(sent.findLast(isFrame("tray")), "tray").state!.items).toEqual([]);
  report("unavailable");
  expect(tray.isAvailable()).toBe(false);
  tray.destroy();
  expect(tray.isDestroyed()).toBe(true);
  expect(sent.at(-1)).toEqual({ t: "tray", tray: tray.id, state: null });
  const count = sent.length;
  tray.destroy();
  report("ready");
  click(3);
  expect(sent).toHaveLength(count);
  expect(seen).toEqual(["ready", "click", "unavailable"]);
});

test("a canceled native close keeps the same window alive, and an unavailable tray allows normal close", async () => {
  const tray = new Tray("audio-card");
  const win = new Window();
  await tick();
  let closes = 0;
  let closed = 0;
  win.on("closed", () => closed++);
  win.on("close", event => {
    closes++;
    if (tray.isAvailable()) {
      event.preventDefault();
      win.hide();
    }
  });
  const requestClose = () => hostEvent({ type: "window", window: win.id, name: "close-request" });
  hostEvent({ type: "tray", tray: tray.id, name: "ready" });
  requestClose();
  expect(sent.at(-1)).toMatchObject({ t: "win", window: win.id, op: "hide" });
  expect(Window.fromId(win.id)).toBe(win);
  expect([win.isDestroyed(), win.isVisible(), closes, closed]).toEqual([false, false, 1, 0]);
  win.show();
  win.close();
  expect([win.isDestroyed(), win.isVisible(), closes]).toEqual([false, false, 2]);
  hostEvent({ type: "tray", tray: tray.id, name: "unavailable" });
  win.show();
  requestClose();
  requestClose();
  expect(sent.at(-1)).toMatchObject({ t: "win", window: win.id, op: "close" });
  expect([closes, closed]).toEqual([3, 0]);
  hostEvent({ type: "window", window: win.id, name: "close" });
  expect([win.isDestroyed(), closes, closed]).toEqual([true, 3, 1]);
  tray.destroy();
});

test("destroy bypasses close cancellation and emits closed only on host confirmation", () => {
  const win = new Window();
  const seen: string[] = [];
  win.on("close", event => { seen.push("close"); event.preventDefault(); });
  win.on("closed", () => seen.push("closed"));
  win.destroy();
  expect(seen).toEqual([]);
  expect(sent.at(-1)).toMatchObject({ t: "win", window: win.id, op: "close" });
  hostEvent({ type: "window", window: win.id, name: "close" });
  expect(seen).toEqual(["closed"]);
});

test("native close still works for implicit DOM windows and windows with no listeners", () => {
  const win = new Window();
  for (const id of [win.id, 99999]) {
    hostEvent({ type: "window", window: id, name: "close-request" });
    expect(sent.at(-1)).toMatchObject({ t: "win", window: id, op: "close" });
  }
});

test("application menu accelerators report their source and clearing unregisters shortcuts", async () => {
  const seen: boolean[] = [];
  const menu = Menu.buildFromTemplate([{
    label: "File",
    submenu: [{ label: "Quit", accelerator: "CmdOrCtrl+Q", click: (_item, _win, event) => seen.push(event.triggeredByAccelerator) }],
  }]);
  Menu.setApplicationMenu(menu);
  await tick();
  const id = menu.items[0].submenu!.items[0].commandId;
  const key = { t: "event", type: "menu", item: id, triggeredByAccelerator: true } as const;
  hostEvent(key);
  hostEvent({ ...key, triggeredByAccelerator: false });
  Menu.setApplicationMenu(null);
  await tick();
  hostEvent(key);
  expect(seen).toEqual([true, false]);
  expect(sent.findLast(isFrame("menu"))).toEqual({ t: "menu", items: [] });
});
