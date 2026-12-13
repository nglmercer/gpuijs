// Electron's app shell API, for the native windows gpuijs draws into: `Window` (Electron's
// `BrowserWindow`), `Menu`, `MenuItem`, `app` and `dialog`, with Electron's names and shapes,
// plus the web `Notification` apps use directly. The host carries them out (src/native.rs,
// src/notify.rs); what it reports back arrives through `hostEvent`.
import { EventEmitter } from "node:events";
import os from "node:os";
import path from "node:path";
import type { ReactNode } from "react";
import type { AppFrame, HostMessage, JsonObject, JsonValue, MenuItem as WireMenuItem, WindowOptions } from "../protocol/messages.ts";
import type { ShellHost } from "./host.ts";
import { allocateDialogRequest } from "../dialog-requests.ts";
import { assetPath } from "../env/assets.ts";
import { menuBar } from "./menu-bar.ts";

type ShellEvent = Extract<HostMessage, { t: "event" }>;

interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

// Set by index.ts: opens the window, renders into it, and sends to the host.
let host: ShellHost;
export function attachHost(h: ShellHost) {
  host = h;
}

let customAppName: string | null = null;
const appName = () => customAppName ?? process.env.GPUIJS_APP_NAME ?? "gpuijs";

// --- Window

const windows = new Map<number, Window>();
let nextWindowId = 1;
const initialState = () => ({
  focused: false,
  maximized: false,
  minimized: false,
  fullScreen: false,
  visible: true,
  alwaysOnTop: false,
  bounds: { x: 0, y: 0, width: 0, height: 0 },
});

export class Window extends EventEmitter {
  declare readonly id: number;
  declare title: string;
  declare state: ReturnType<typeof initialState>;
  declare _reportedBounds: Bounds | null;
  declare _reportedVisible: boolean | null;
  declare _pendingVisibleChange: boolean;
  declare _pendingBlurTimer: ReturnType<typeof setTimeout> | null;
  declare destroyed: boolean;
  _closing = false;
  private requestingClose = false;

  /**
   * Opens the window with Electron's `BrowserWindow` options: `width`, `height`, `minWidth`,
   * `minHeight`, `title`, `resizable`, `minimizable`, `titleBarStyle` ("default" | "hidden" |
   * "hiddenInset") and `trafficLightPosition` ({ x, y }).
   */
  constructor(options: WindowOptions = {}) {
    super();
    this.id = nextWindowId++;
    this.title = options.title ?? appName();
    this.state = initialState();
    // Bounds as the host last reported them (see `windowEvent`); `null` until then.
    this._reportedBounds = null;
    // `visible` as the host last reported it, likewise; `null` until a snapshot carries it.
    this._reportedVisible = null;
    // A `show()`/`hide()` whose result no host snapshot has confirmed yet.
    this._pendingVisibleChange = false;
    // A blur held briefly, in case a minimize snapshot is right behind it
    // (see the focus transition in `windowEvent`); the timer flushes it.
    this._pendingBlurTimer = null;
    this.destroyed = false;
    windows.set(this.id, this);
    // Something reached the host first (a render, or DOM in an earlier task) and opened a default one.
    if (host.windowStarted?.(this.id) && Object.keys(options).length) {
      windows.delete(this.id);
      throw new Error("gpuijs: create the Window before rendering or touching the document");
    }
    host.start(options, this.id);
    refreshMenus();
  }

  static getAllWindows() {
    return [...windows.values()].filter((win) => !win.destroyed);
  }

  static getFocusedWindow() {
    return Window.getAllWindows().find((win) => win.state.focused) ?? null;
  }

  static fromId(id: number | string) {
    const win = windows.get(Number(id));
    return win && !win.destroyed ? win : null;
  }

  /** Renders a React element into this window (Electron's `loadURL`, for gpuijs). */
  render(element: ReactNode) {
    if (!this.destroyed) host.render(element, this);
  }

  setTitle(title: string) {
    this.title = String(title);
    this.call("setTitle", this.title);
  }
  getTitle() {
    return this.title;
  }
  minimize() {
    this.call("minimize");
  }
  isMinimized() {
    return this.state.minimized;
  }
  restore() {
    this.call("restore");
  }
  maximize() {
    this.call("maximize");
  }
  unmaximize() {
    this.call("unmaximize");
  }
  isMaximized() {
    return this.state.maximized;
  }
  setFullScreen(flag: boolean) {
    this.call("setFullScreen", !!flag);
  }
  isFullScreen() {
    return this.state.fullScreen;
  }
  close() {
    if (this.destroyed || this._closing || this.requestingClose) return;
    const event = { defaultPrevented: false, preventDefault() { event.defaultPrevented = true; } };
    this.requestingClose = true;
    try {
      this.emit("close", event);
    } finally {
      this.requestingClose = false;
    }
    if (!event.defaultPrevented) this.destroy();
  }
  destroy() {
    if (this.destroyed || this._closing) return;
    this._closing = true;
    this.call("close");
  }
  isDestroyed() {
    return this.destroyed;
  }
  focus() {
    this.call("focus");
  }
  isFocused() {
    return this.state.focused;
  }
  show() {
    const was = this.state.visible;
    this.state.visible = true;
    if (!was) this._pendingVisibleChange = true;
    this.call("show");
    // `show`/`hide` are reported from these calls, optimistically (as
    // `visible` itself is tracked here), and from host snapshots that report
    // `visible` (see `windowEvent`): minimizing is its own event and does
    // not fire `hide` in either.
    if (!was && !this.destroyed) this.emit("show");
  }
  hide() {
    const was = this.state.visible;
    this.state.visible = false;
    if (was) this._pendingVisibleChange = true;
    this.call("hide");
    if (was && !this.destroyed) this.emit("hide");
  }
  isVisible() {
    return this.state.visible && !this.destroyed;
  }
  setAlwaysOnTop(flag: boolean) {
    this.state.alwaysOnTop = !!flag;
    this.call("setAlwaysOnTop", this.state.alwaysOnTop);
  }
  isAlwaysOnTop() {
    return this.state.alwaysOnTop;
  }
  getBounds() {
    return { ...this.state.bounds };
  }
  setBounds(bounds: Partial<Bounds> = {}) {
    this.state.bounds = { ...this.state.bounds, ...bounds };
    this.call("setBounds", { ...bounds });
  }
  getSize(): [number, number] {
    return [this.state.bounds.width, this.state.bounds.height];
  }
  setSize(width: number, height: number) {
    this.state.bounds = { ...this.state.bounds, width, height };
    this.call("setSize", [width, height]);
  }
  getPosition(): [number, number] {
    return [this.state.bounds.x, this.state.bounds.y];
  }
  setPosition(x: number, y: number) {
    this.state.bounds = { ...this.state.bounds, x, y };
    this.call("setPosition", [x, y]);
  }
  call(op: string, arg: JsonValue = null) {
    if (!this.destroyed) host.send({ t: "win", op, arg, window: this.id });
  }
}

// How long a blur is held in case the minimize that caused it is delivered
// right behind it (see the focus transition below); then it fires anyway.
const BLUR_HOLD_MS = 50;

/** Emits a blur held by `windowEvent`, if one is pending. */
function flushPendingBlur(win: Window) {
  if (!win._pendingBlurTimer) return;
  clearTimeout(win._pendingBlurTimer);
  win._pendingBlurTimer = null;
  if (win.destroyed) return;
  win.emit("blur");
  app.emit("browser-window-blur", {}, win);
}

function flushAllPendingBlurs() {
  for (const win of windows.values()) flushPendingBlur(win);
}

// The host reports the window's state, named for what prompted it (`focus`, `bounds`,
// `state-change`...); changes in that state are Electron's events. Geometry events are
// derived from the bounds change itself, so the host's one bounds callback — which fires
// for resizes, moves and activations alike — reports a move as `move`, not `resize`, and
// a focus that moved nothing as neither. The first snapshot (at `ready-to-show`) only
// establishes the baseline both are measured from. Geometry is measured from the last
// bounds the host reported, not `state.bounds`: `setSize`/`setPosition` update that
// optimistically, and the host's confirmation of them must still fire its event.
// `visible` is measured from the last report the same way (see below).
function windowEvent({ t, id, type, window: windowId, name, ...next }: ShellEvent & Partial<Window["state"]>) {
  const current = windows.get(windowId ?? 1);
  if (name === "close-request") {
    // Attaching DOM nodes can open an implicit native window with no Window
    // object to emit on. The host still needs the removal command.
    if (current) current.close();
    else host.send({ t: "win", window: windowId ?? 1, op: "close" });
    return;
  }
  if (!current || current.destroyed) return;
  const prev = current.state;
  current.state = { ...prev, ...next };
  if (name === "close") {
    if (current._pendingBlurTimer) clearTimeout(current._pendingBlurTimer);
    current._pendingBlurTimer = null;
    // Older hosts and forced native closes may skip the request phase.
    if (!current._closing) current.emit("close", { preventDefault() {} });
    current.destroyed = true;
    windows.delete(current.id);
    current.emit("closed");
    return;
  }
  const prevBounds = current._reportedBounds;
  const hasBaseline = !!prevBounds && (prevBounds.width !== 0 || prevBounds.height !== 0);
  const sizeChanged =
    hasBaseline &&
    next.bounds &&
    (next.bounds.width !== prevBounds.width || next.bounds.height !== prevBounds.height);
  const moved =
    hasBaseline &&
    next.bounds &&
    (next.bounds.x !== prevBounds.x || next.bounds.y !== prevBounds.y);
  if (next.bounds) current._reportedBounds = { ...next.bounds };
  // Effective focus (see the focus transition below) is settled now, so listeners of
  // any of this snapshot's events already read the new `isFocused()`. A window the
  // host reports withdrawn (`visible: false`, where it tracks that) is not focused
  // either, however its last focus report read.
  // Only an explicit `visible: false` withdraws focus here: a snapshot
  // without `visible` (a host that does not track it) must not let the
  // optimistic `hide()` flag veto the focus it reports.
  const withdrawnNow = "visible" in next && !next.visible;
  const focusedNow =
    (next.focused ?? prev.focused) && !current.state.minimized && !withdrawnNow;
  current.state.focused = focusedNow;
  // Shown/withdrawn is derived from the host's reported `visible` change (like
  // geometry from reported bounds), not by diffing the snapshot against the
  // optimistic `state.visible`: `show()`/`hide()` update that and emit at once,
  // while a snapshot captured before the host applied the call — the startup
  // snapshot queued at open, delivered after an immediate `hide()` — still
  // carries the pre-call value and must neither clobber the optimistic state
  // nor re-derive the opposite event. The first report only establishes the
  // baseline, a rereport changes nothing, and while a show/hide awaits its
  // confirming report no snapshot derives an event from it; a report matching
  // the optimistic state confirms it. A reported change with none pending is
  // a re-show that bypassed `show()`/`hide()` — `focus()`, routed to the
  // host's activate as a notification click is — and fires below, ahead of
  // `focus`. Minimizing and being covered do not change `visible`.
  let visibleEvent: "show" | "hide" | null = null;
  if (next.visible !== undefined) {
    const reportedVisible = current._reportedVisible;
    current._reportedVisible = next.visible;
    if (reportedVisible === null) {
      if (current._pendingVisibleChange) current.state.visible = prev.visible;
    } else if (
      next.visible === reportedVisible ||
      (current._pendingVisibleChange && next.visible !== prev.visible)
    ) {
      current.state.visible = prev.visible;
    } else if (next.visible !== prev.visible) {
      visibleEvent = next.visible ? "show" : "hide";
    }
    if (next.visible === prev.visible) current._pendingVisibleChange = false;
  }
  if (name === "ready-to-show") {
    current.emit("ready-to-show");
  } else if (typeof name === "string" && !["focus", "blur", "bounds", "state-change", "resize", "move"].includes(name)) {
    current.emit(name);
  }
  if (sizeChanged) current.emit("resize");
  if (moved) current.emit("move");
  if ("maximized" in next && next.maximized !== prev.maximized)
    current.emit(next.maximized ? "maximize" : "unmaximize");
  if ("fullScreen" in next && next.fullScreen !== prev.fullScreen)
    current.emit(next.fullScreen ? "enter-full-screen" : "leave-full-screen");
  if ("minimized" in next && next.minimized !== prev.minimized)
    current.emit(next.minimized ? "minimize" : "restore");
  if (visibleEvent) current.emit(visibleEvent);
  // Focus is a transition like the rest, on effective focus: a minimized or
  // withdrawn window is not focused however the host's last focus report read
  // (X11 reports a minimize as a focus-out, a minimized snapshot, then a stray
  // focus-in). Deriving it here keeps `blur` with the minimize that caused it
  // and `focus` with the restore.
  //
  // The order the host delivers those two snapshots in depends on the WM and
  // how the minimize was asked for (probed on KWin: the minimized snapshot
  // first for `minimize()`/xdotool, the focus-out first on other paths): when
  // the blur snapshot lands first, emitting it at once would put `blur` (with
  // `isMinimized()` still false) ahead of the `minimize` that caused it. So a
  // blur that is not already carrying its minimize is held for
  // `BLUR_HOLD_MS`: a minimize arriving in that window emits first (above)
  // and flushes the held blur right after it; a focus for any window flushes
  // held blurs first, so a switch still reads blur-then-focus; otherwise the
  // timer fires the plain blur. `isFocused()` already reads false throughout.
  const minimizedNow = "minimized" in next && next.minimized && !prev.minimized;
  if (focusedNow && !prev.focused) {
    flushAllPendingBlurs();
    for (const other of windows.values()) if (other !== current) other.state.focused = false;
    current.emit("focus");
    app.emit("browser-window-focus", {}, current);
  } else if (!focusedNow && prev.focused) {
    if (minimizedNow) {
      // The minimize was emitted above, in this same snapshot: its blur comes
      // with it, now.
      current.emit("blur");
      app.emit("browser-window-blur", {}, current);
    } else {
      current._pendingBlurTimer = setTimeout(() => flushPendingBlur(current), BLUR_HOLD_MS);
    }
  } else if (minimizedNow) {
    // The blur snapshot arrived first and is being held: the minimize above
    // has landed, so the held blur follows it.
    flushPendingBlur(current);
  }
}

// --- Menu

// Electron's default label and accelerator for each item role (macOS), by lowercased role.
const ROLES: Record<string, [role: string, label: string | (() => string), accelerator?: string]> = {
  undo: ["undo", "Undo", "CmdOrCtrl+Z"],
  redo: ["redo", "Redo", "Shift+CmdOrCtrl+Z"],
  cut: ["cut", "Cut", "CmdOrCtrl+X"],
  copy: ["copy", "Copy", "CmdOrCtrl+C"],
  paste: ["paste", "Paste", "CmdOrCtrl+V"],
  selectall: ["selectAll", "Select All", "CmdOrCtrl+A"],
  about: ["about", () => `About ${appName()}`],
  hide: ["hide", () => `Hide ${appName()}`, "Command+H"],
  hideothers: ["hideOthers", "Hide Others", "Command+Alt+H"],
  unhide: ["unhide", "Show All"],
  quit: ["quit", () => `Quit ${appName()}`, "CmdOrCtrl+Q"],
  minimize: ["minimize", "Minimize", "CmdOrCtrl+M"],
  zoom: ["zoom", "Zoom"],
  close: ["close", "Close Window", "CmdOrCtrl+W"],
  togglefullscreen: ["togglefullscreen", "Toggle Full Screen", "Ctrl+Command+F"],
  front: ["front", "Bring All to Front"],
  services: ["services", "Services"],
};

// Electron's menu roles: a whole submenu, as macOS shows it.
const MENU_ROLES: Record<string, () => [label: string, roles: string[]]> = {
  appmenu: () => [
    appName(),
    ["about", "separator", "services", "separator", "hide", "hideOthers", "unhide", "separator", "quit"],
  ],
  filemenu: () => ["File", ["close"]],
  editmenu: () => ["Edit", ["undo", "redo", "separator", "cut", "copy", "paste", "selectAll"]],
  viewmenu: () => ["View", ["togglefullscreen"]],
  windowmenu: () => ["Window", ["minimize", "zoom", "separator", "front"]],
};
const roleItem = (role: string): MenuItemOptions => (role === "separator" ? { type: "separator" } : { role });

let nextId = 1;

export interface MenuItemOptions {
  id?: string;
  role?: string;
  type?: string;
  label?: string;
  sublabel?: string;
  accelerator?: string;
  submenu?: Menu | readonly (MenuItemOptions | MenuItem)[];
  click?: (item: MenuItem, window: Window | null, event: { triggeredByAccelerator: boolean }) => void;
  enabled?: boolean;
  visible?: boolean;
  checked?: boolean;
}

type MenuTemplate = readonly (MenuItemOptions | MenuItem)[];

function isMenuTemplate(submenu: MenuItemOptions["submenu"]): submenu is MenuTemplate {
  return Array.isArray(submenu);
}

export class MenuItem {
  declare readonly commandId: number;
  declare id: string | undefined;
  declare role: string | undefined;
  declare type: string;
  declare label: string;
  declare sublabel: string;
  declare accelerator: string | undefined;
  declare submenu: Menu | undefined;
  declare click: NonNullable<MenuItemOptions["click"]>;
  declare menu: Menu | null;
  declare _enabled: boolean;
  declare _visible: boolean;
  declare _checked: boolean;

  constructor(options: MenuItemOptions = {}) {
    const key = options.role?.toLowerCase();
    const role = key ? ROLES[key] : undefined;
    const menuRole = key ? MENU_ROLES[key]?.() : undefined;
    const label = role?.[1] ?? menuRole?.[0];
    const template = options.submenu ?? menuRole?.[1].map(roleItem);
    const submenu = isMenuTemplate(template) ? Menu.buildFromTemplate(template) : template;
    this.commandId = nextId++;
    this.id = options.id;
    this.role = role?.[0] ?? options.role;
    this.type = options.type ?? (submenu ? "submenu" : "normal");
    this.label = options.label ?? (typeof label === "function" ? label() : label) ?? "";
    this.sublabel = options.sublabel ?? "";
    this.accelerator = options.accelerator ?? role?.[2];
    this.submenu = submenu;
    this.click = options.click ?? (() => {});
    this.menu = null;
    this._enabled = options.enabled ?? true;
    this._visible = options.visible ?? true;
    this._checked = options.checked ?? false;
  }

  // Changing these shows at once, as in Electron.
  get enabled() {
    return this._enabled;
  }
  set enabled(v: boolean) {
    this._enabled = !!v;
    refreshMenus();
  }
  get visible() {
    return this._visible;
  }
  set visible(v: boolean) {
    this._visible = !!v;
    refreshMenus();
  }
  get checked() {
    return this._checked;
  }
  set checked(v: boolean) {
    this._checked = !!v;
    refreshMenus();
  }
}

interface PopupOptions {
  window?: Window;
  x?: number;
  y?: number;
  callback?: () => void;
}

export class Menu extends EventEmitter {
  declare readonly items: MenuItem[];
  constructor() {
    super();
    this.items = [];
  }

  static buildFromTemplate(template: MenuTemplate) {
    const menu = new Menu();
    for (const t of template) menu.append(t instanceof MenuItem ? t : new MenuItem(t));
    return menu;
  }

  static setApplicationMenu(menu: Menu | null) {
    if (!menu && applicationMenu) clearMenu = true;
    applicationMenu = menu;
    refreshMenus();
  }

  /** Mount an in-window application menu, for example on Linux. Returns an unmount function. */
  static mountApplicationMenu(container: HTMLElement) {
    mountedBars.get(container)?.destroy();
    const bar = menuBar(container, (item) => {
      const win = Window.getFocusedWindow() ?? Window.getAllWindows()[0];
      switch (item.role) {
        case "quit": return app.quit();
        case "close": return win?.close();
        case "minimize": return win?.minimize();
        case "zoom": return win?.isMaximized() ? win.unmaximize() : win?.maximize();
        case "togglefullscreen": return win?.setFullScreen(!win.isFullScreen());
        case "hide": return app.hide();
        case "unhide": return app.show();
        case "front": return win?.focus();
        default: activate(item, false);
      }
    });
    mountedBars.set(container, bar);
    bar.render(applicationMenu);
    return () => {
      if (mountedBars.get(container) !== bar) return;
      mountedBars.delete(container);
      bar.destroy();
    };
  }

  static getApplicationMenu() {
    return applicationMenu;
  }

  append(item: MenuItem) {
    this.insert(this.items.length, item);
  }

  insert(pos: number, item: MenuItem) {
    item.menu = this;
    this.items.splice(pos, 0, item);
    refreshMenus();
  }

  getMenuItemById(id: string): MenuItem | null {
    for (const item of this.items) {
      if (item.id === id) return item;
      const found = item.submenu?.getMenuItemById(id);
      if (found) return found;
    }
    return null;
  }

  /** Shows the menu as a context menu at `{ x, y }`, or at the pointer without them; `callback` runs once it closes. */
  popup(options: PopupOptions = {}) {
    const items = wire(this, popupItems);
    const target = options.window instanceof Window ? options.window.id : Window.getFocusedWindow()?.id ?? Window.getAllWindows()[0]?.id ?? 0;
    this.emit("menu-will-show", {});
    request({ t: "popup", items, x: options.x ?? null, y: options.y ?? null, window: target }).then(() => {
      popupItems.clear();
      this.emit("menu-will-close", {});
      options.callback?.();
    });
  }

  closePopup() {}
}

let applicationMenu: Menu | null = null;
let clearMenu = false;
const mountedBars = new Map<HTMLElement, ReturnType<typeof menuBar>>();
let dockMenu: Menu | null = null;
// Items the host may report clicked, by commandId: the application, dock and open context menus'.
const menuItems = new Map<number, MenuItem>();
const dockItems = new Map<number, MenuItem>();
const popupItems = new Map<number, MenuItem>();

/** A menu as the host takes it (src/native.rs `Item`); its items are registered in `into`. */
export function wire(menu: Menu, into: Map<number, MenuItem>): WireMenuItem[] {
  return menu.items
    .filter((item) => item.visible)
    .map((item) => {
      into.set(item.commandId, item);
      return {
        id: item.commandId,
        label: item.label,
        type: item.type,
        role: item.role ?? null,
        accelerator: item.accelerator ?? null,
        checked: item.checked,
        enabled: item.enabled,
        submenu: item.submenu ? wire(item.submenu, into) : [],
      };
    });
}

// Sent once per task however many items changed. Trays can precede a window.
let refreshing = false;
function refreshMenus() {
  if (refreshing || (!mountedBars.size && !trays.size && !host?.started())) return;
  refreshing = true;
  queueMicrotask(() => {
    refreshing = false;
    for (const bar of mountedBars.values()) bar.render(applicationMenu);
    for (const state of trays.values()) {
      state.items.clear();
      const items = state.menu ? wire(state.menu, state.items) : [];
      const next = { icon: state.icon, tooltip: state.tooltip, items };
      const snapshot = JSON.stringify(next);
      if (state.snapshot !== snapshot) {
        host.send({ t: "tray", tray: state.tray.id, state: next });
        state.snapshot = snapshot;
      }
    }
    if (!host?.started()) return;
    menuItems.clear();
    dockItems.clear();
    if (applicationMenu) host.send({ t: "menu", items: wire(applicationMenu, menuItems) });
    else if (clearMenu) host.send({ t: "menu", items: [] });
    clearMenu = false;
    if (dockMenu) host.send({ t: "dockmenu", items: wire(dockMenu, dockItems) });
  });
}

// A click: checkboxes toggle and radio items take their group's check, as in Electron, then `click`.
function clicked(id: number, tray?: number, triggeredByAccelerator = false) {
  const item = tray === undefined
    ? menuItems.get(id) ?? dockItems.get(id) ?? popupItems.get(id)
    : trays.get(tray)?.items.get(id);
  if (!item?.enabled || !item.visible) return;
  if (tray !== undefined) {
    if (item.role === "quit") return app.quit();
    if (item.role === "close") return (Window.getFocusedWindow() ?? Window.getAllWindows()[0])?.close();
  }
  activate(item, triggeredByAccelerator);
}

function activate(item: MenuItem, triggeredByAccelerator: boolean) {
  if (!item.enabled || !item.visible) return;
  if (item.type === "checkbox") item.checked = !item.checked;
  if (item.type === "radio") {
    // A radio group is the run of adjacent radio items around it.
    const siblings = item.menu?.items ?? [item];
    let start = siblings.indexOf(item);
    let end = start;
    while (start > 0 && siblings[start - 1].type === "radio") start--;
    while (end < siblings.length - 1 && siblings[end + 1].type === "radio") end++;
    for (let i = start; i <= end; i++) siblings[i].checked = siblings[i] === item;
  }
  item.click(item, Window.getFocusedWindow() ?? Window.getAllWindows()[0] ?? null, { triggeredByAccelerator });
}

// --- Tray

let nextTrayId = 1;
const trays = new Map<number, {
  tray: Tray;
  icon: string;
  tooltip: string;
  menu: Menu | null;
  items: Map<number, MenuItem>;
  available?: boolean;
  snapshot?: string;
}>();

/** A Linux StatusNotifierItem or Windows notification-area icon. */
export class Tray extends EventEmitter {
  readonly id = nextTrayId++;

  constructor(icon: string) {
    super();
    trays.set(this.id, { tray: this, icon: assetPath(icon), tooltip: appName(), menu: null, items: new Map() });
    refreshMenus();
  }

  setToolTip(tooltip: string) {
    const state = trays.get(this.id);
    if (!state) return;
    state.tooltip = tooltip;
    refreshMenus();
  }

  setContextMenu(menu: Menu | null) {
    const state = trays.get(this.id);
    if (!state) return;
    state.items.clear();
    state.menu = menu;
    refreshMenus();
  }

  /** False until registration succeeds, and when the desktop has no tray. */
  isAvailable() {
    return trays.get(this.id)?.available === true;
  }

  isDestroyed() {
    return !trays.has(this.id);
  }

  destroy() {
    const state = trays.get(this.id);
    trays.delete(this.id);
    if (state?.snapshot) host.send({ t: "tray", tray: this.id, state: null });
  }
}

// --- app

let dockBadge = "";
let nextBounceId = 1;
const sendApp = (op: string, arg: JsonValue = null) => host.send({ t: "app", op, arg, window: 0 });

export const app = Object.assign(new EventEmitter(), {
  get name() {
    return appName();
  },
  getName: appName,
  setName(name: string) {
    customAppName = String(name);
    sendApp("setName", customAppName);
  },
  isReady: () => true,
  whenReady: () => Promise.resolve(),
  // Electron returns a boolean synchronously; registration runs in the host
  // (it knows the executable a desktop entry must launch), so this resolves
  // `true`/`false` instead. Code that ignores the result works unchanged.
  // `path`/`args` are Electron's executable override; without them the host
  // registers itself (with the dev bundle, in development) plus the URL.
  setAsDefaultProtocolClient: async (scheme: string, path?: string | null, args?: readonly string[]) => {
    const result = await request({
      t: "protocol",
      op: "register",
      scheme: String(scheme ?? ""),
      path: path ?? null,
      args: Array.isArray(args) ? args.map(String) : [],
      appName: appName(),
      window: 0,
    });
    return result?.ok === true;
  },
  // Electron answers synchronously. gpuijs's host owns the cross-process lock,
  // so this Promise form is the honest equivalent; awaiting it before opening a
  // window preserves Electron's usual control flow. `key` overrides the lock
  // identity for tests or independent components; the default is scoped to the
  // app's user-data identity, like Electron's userData-scoped lock.
  requestSingleInstanceLock: async (key?: string) => {
    const result = await request({
      t: "singleinstance",
      key: String(key ?? `${appName()}:${app.getPath("userData")}`),
      args: process.argv.map(String),
      cwd: process.cwd(),
      window: 0,
    });
    if (process.platform === "linux" && typeof result?.error === "string") {
      throw new Error(result.error);
    }
    return result?.ok === true;
  },
  quit: () => sendApp("quit"),
  hide: () => sendApp("hide"),
  show: () => sendApp("show"),
  focus: () => sendApp("focus"),
  getPath(name: string) {
    const home = os.homedir();
    const id = process.env.GPUIJS_BUNDLE_ID ?? "gpuijs";
    let appData: string;
    let userData: string;
    let cache: string;
    let logs: string;
    if (process.platform === "win32") {
      appData = process.env.APPDATA ?? path.join(home, "AppData", "Roaming");
      const local = process.env.LOCALAPPDATA ?? path.join(home, "AppData", "Local");
      userData = process.env.GPUIJS_DATA_DIR ?? path.join(appData, id);
      cache = process.env.GPUIJS_CACHE_DIR ?? path.join(local, id);
      logs = path.join(cache, "Logs");
    } else if (process.platform === "darwin") {
      const library = path.join(home, "Library");
      appData = path.join(library, "Application Support");
      userData = process.env.GPUIJS_DATA_DIR ?? path.join(appData, id);
      cache = process.env.GPUIJS_CACHE_DIR ?? path.join(library, "Caches", id);
      logs = path.join(library, "Logs", appName());
    } else {
      appData = process.env.XDG_DATA_HOME ?? path.join(home, ".local", "share");
      userData = process.env.GPUIJS_DATA_DIR ?? path.join(appData, id);
      cache = process.env.GPUIJS_CACHE_DIR ?? path.join(process.env.XDG_CACHE_HOME ?? path.join(home, ".cache"), id);
      logs = path.join(process.env.XDG_STATE_HOME ?? path.join(home, ".local", "state"), id, "logs");
    }
    const paths: Record<string, string> = {
      home,
      temp: os.tmpdir(),
      appData,
      userData,
      cache,
      logs,
      documents: path.join(home, "Documents"),
      downloads: path.join(home, "Downloads"),
      desktop: path.join(home, "Desktop"),
      music: path.join(home, "Music"),
      pictures: path.join(home, "Pictures"),
      videos: path.join(home, "Videos"),
    };
    if (!paths[name]) throw new Error(`gpuijs: unknown app path ${name}`);
    return paths[name];
  },
  dock: {
    setMenu(menu: Menu | null) {
      dockMenu = menu;
      refreshMenus();
    },
    getMenu: () => dockMenu,
    setBadge(text: string) {
      dockBadge = String(text ?? "");
      sendApp("setDockBadge", dockBadge);
    },
    getBadge: () => dockBadge,
    bounce(type = "informational") {
      const id = nextBounceId++;
      sendApp("dockBounce", { id, type });
      return id;
    },
    cancelBounce(id: number) {
      sendApp("cancelDockBounce", id);
    },
  },
});

// --- open-url (deep links)
//
// A URL reaches JS two ways, both delivered as `open-url` `(event, url)`:
// the host's startup argv (a desktop launch — or `gpuijs dev <app> <url>` —
// puts the URL in this process's argv; the host forwards it), and `open-url`
// host events (macOS LaunchServices, via gpui's `on_open_urls`).
// With `app.requestSingleInstanceLock`, a second Windows or Linux launch forwards its
// argv through the first instance as `second-instance`; URL-looking arguments
// also flow through the same queued `open-url` delivery below.
// URLs arriving before any `open-url` listener exists are queued and flushed
// to the first listener, so module-load registration order cannot lose the
// URL an app was launched with.
const pendingUrls: string[] = [];
function isUrlLike(arg: unknown): arg is string {
  if (typeof arg !== "string") return false;
  // Windows absolute paths have a one-letter drive before the colon (`C:\app.js` or `C:/app.js`).
  if (/^[A-Za-z]:[\\/]/.test(arg)) return false;
  const colon = arg.indexOf(":");
  return colon > 0 && /^[A-Za-z][A-Za-z0-9+.-]*$/.test(arg.slice(0, colon)) && arg.length > colon + 1;
}

/** The URL-looking entries of an argv list (the sidecar's own, at startup). */
export function argvUrls(argv?: readonly unknown[] | null) {
  return (argv ?? []).filter(isUrlLike);
}

function deliverUrl(url: unknown) {
  if (typeof url !== "string" || !url) return;
  if (app.listenerCount("open-url")) app.emit("open-url", { preventDefault() {} }, url);
  else pendingUrls.push(url);
}

function flushUrls() {
  while (pendingUrls.length && app.listenerCount("open-url")) app.emit("open-url", { preventDefault() {} }, pendingUrls.shift());
}

app.on("newListener", (type) => {
  if (type !== "open-url") return;
  // Connect to the host now, rather than when the first window opens. The host
  // starts its event loop without waiting for this connection (its bridge
  // queues anything sent before the socket attaches), but a macOS cold launch
  // whose first window is created inside this very listener still deadlocked
  // on the old ordering — host waiting for the connection, connection waiting
  // for a window, window waiting for the URL the host had not started AppKit
  // to deliver. Registering the listener is the moment the app says it can
  // receive URLs, so it is the moment to connect. A failed connect (no socket
  // in this process, as in a bare `bun app.js`) is left for the first
  // window/send to report, exactly as before.
  try {
    host?.connect?.();
  } catch {
    // Retried by the first send; see above.
  }
  // `newListener` fires before the listener is added; flush on a microtask,
  // once it counts.
  queueMicrotask(flushUrls);
});

for (const url of argvUrls(process.argv.slice(1))) deliverUrl(url);

// --- dialog

// `dialog.*(window?, options)`: the window argument is optional, as in Electron.
interface DialogResults {
  open: { canceled: boolean; filePaths: string[]; error?: string };
  save: { canceled: boolean; filePath: string; error?: string };
  message: { response: number; checkboxChecked: boolean };
}

const dialogCall = <Kind extends keyof DialogResults>(kind: Kind) => (win?: Window | JsonObject | null, options?: JsonObject) => {
  const owner = win instanceof Window ? win : null;
  // The host's reply shape follows the dialog kind of the original request.
  return request({ t: "dialog", kind, options: (win instanceof Window || win == null ? options : win) ?? {}, window: owner?.id ?? 0 }) as Promise<DialogResults[Kind]>;
};

const showMessage = dialogCall("message");

export const dialog = {
  /**
   * `{ properties, buttonLabel, defaultPath, title, filters }` → `{ canceled, filePaths }`
   * (`error` too when the native panel itself fails, e.g. no portal on Linux).
   * `properties` is Electron's `openFile`/`openDirectory`/`multiSelections`; `showHiddenFiles`,
   * `createDirectory` and `securityScopedBookmarks` are accepted but not honoured — see
   * docs/pages/dialogs.md per platform.
   */
  showOpenDialog: dialogCall("open"),
  /** `{ defaultPath, buttonLabel, title, filters }` → `{ canceled, filePath }` (plus `error` as above). */
  showSaveDialog: dialogCall("save"),
  /**
   * `{ type, message, detail, buttons, defaultId, cancelId, title }` →
   * `{ response, checkboxChecked }` (`checkboxChecked` is always `false`: no checkbox is shown).
   */
  showMessageBox: showMessage,
  /**
   * Electron's `showErrorBox(title, content)`: an error message box with a single OK button.
   * Ours resolves when it is dismissed (Electron's is synchronous `void`); `title` is passed
   * through but the native prompt has no title slot on Linux/macOS, so the content is the text
   * shown. It travels as its own `errorbox` dialog kind, not a message: with no open window on
   * Linux the host cannot prompt, so it spawns zenity/kdialog detached when one is on
   * PATH — and when none is, it writes the error to stderr and this promise rejects with an
   * `error` instead of resolving as if a box nobody saw had been dismissed. See
   * docs/pages/dialogs.md.
   */
  showErrorBox: (title: string, content: string) =>
    request({
      t: "dialog",
      kind: "errorbox",
      options: { title: String(title ?? ""), message: String(content ?? "") },
      window: 0,
    }).then((result) => {
      if (result?.error) throw new Error(result.error);
    }),
};

// --- Notification

// The web Notifications API subset toast libraries (sonner and friends) use: construct to
// show, `close()` to dismiss, `show`/`click`/`close`/`error` events. Showing is a request to
// the host like dialogs; the host's desktop signals (clicked, dismissed) come back as
// `notification` events. Permission is always "granted" — the app owns the desktop session,
// so there is no prompt to answer — and a missing desktop service surfaces as `error`.
const notifications = new Map<number, Notification>();
const byTag = new Map<string, Notification>();
let nextNotificationId = 1;

export class Notification extends EventTarget {
  declare readonly title: string;
  declare readonly body: string;
  declare readonly icon: string;
  declare readonly tag: string;
  declare readonly silent: boolean;
  declare readonly data: unknown;
  declare onclick: EventListener | null;
  declare onclose: EventListener | null;
  declare onshow: EventListener | null;
  declare onerror: EventListener | null;
  declare readonly _id: number;
  declare _nativeId: number | string | null;
  declare _closed: boolean;

  static get permission() {
    return "granted";
  }

  static requestPermission(callback?: (permission: NotificationPermission) => void): Promise<NotificationPermission> {
    return Promise.resolve("granted" as const).then((permission) => {
      callback?.(permission);
      return permission;
    });
  }

  constructor(title: string, options: NotificationOptions | null = {}) {
    super();
    if (title === undefined)
      throw new TypeError("Failed to construct 'Notification': 1 argument required, but only 0 present.");
    options = options ?? {};
    this.title = String(title);
    this.body = options.body != null ? String(options.body) : "";
    this.icon = options.icon != null ? String(options.icon) : "";
    this.tag = options.tag != null ? String(options.tag) : "";
    this.silent = !!options.silent;
    this.data = options.data ?? null;
    // `onclick` & friends: assigning replaces the previous handler, as in browsers.
    for (const type of ["click", "close", "show", "error"]) {
      let handler: EventListener | null = null;
      Object.defineProperty(this, `on${type}`, {
        configurable: true,
        enumerable: true,
        get: () => handler,
        set: (fn: EventListener | null) => {
          if (handler) this.removeEventListener(type, handler);
          handler = typeof fn === "function" ? fn : null;
          if (handler) this.addEventListener(type, handler);
        },
      });
    }
    this._id = nextNotificationId++;
    this._nativeId = null;
    this._closed = false;
    notifications.set(this._id, this);
    // A live tag is replaced: the old notification closes, as in browsers. The host replaces
    // the desktop entry too (its registry owns the tag → id mapping), so this is only the
    // JS-side event.
    if (this.tag) {
      const replaced = byTag.get(this.tag);
      if (replaced && replaced !== this && !replaced._closed) replaced._finish("close", { replaced: true });
      byTag.set(this.tag, this);
    }
    // The window this was created in, when the code ran inside a window's scope (the host
    // attachment exposes it — index.ts's renderer scope); the focused window is only the
    // fallback for code outside any scope, so a background window's notification still
    // focuses that window on click instead of an unrelated focused one.
    const scoped = host?.scopedWindow?.();
    const win =
      (scoped != null ? Window.fromId(scoped) : null) ?? Window.getFocusedWindow() ?? Window.getAllWindows()[0];
    request({
      t: "notification",
      op: "show",
      nid: this._id,
      appName: appName(),
      title: this.title,
      body: this.body,
      icon: this.icon,
      tag: this.tag,
      silent: this.silent,
      window: win?.id ?? 0,
    })
      .then((result) => {
        if (result?.error) throw new Error(result.error);
        this._nativeId = result?.nativeId ?? null;
        if (!this._closed) this.dispatchEvent(new Event("show"));
      })
      .catch(() => {
        if (!this._closed) this._finish("error");
      });
  }

  close() {
    if (this._closed) return;
    host?.send({ t: "notification", op: "close", nid: this._id, window: 0 });
    // Reason 3 ("closed by the app"), mirroring the host's NotificationClosed reason for
    // a CloseNotification — the daemon's echo of it is deduplicated by `_finish`.
    this._finish("close", { reason: 3 });
  }

  _finish(type: "close" | "error", extra: Record<string, unknown> = {}) {
    if (this._closed) return;
    this._closed = true;
    notifications.delete(this._id);
    if (this.tag && byTag.get(this.tag) === this) byTag.delete(this.tag);
    this.dispatchEvent(Object.assign(new Event(type), extra));
  }
}

// A desktop signal the host forwards: a click on the notification (its window is focused
// host-side first) or its dismissal, with the freedesktop reason (1 expired, 2 dismissed,
// 3 closed by the app).
function notificationEvent({ nid, name, ...extra }: Record<string, unknown>) {
  if (typeof nid !== "number") return;
  const current = notifications.get(nid);
  if (!current || current._closed) return;
  if (name === "click") current.dispatchEvent(Object.assign(new Event("click"), extra));
  else if (name === "close" || name === "error") current._finish(name, extra);
}

// --- clipboard (`navigator.clipboard`)

// Plain text and image representations ride the host's clipboard (src/native.rs, the
// same gpui clipboard the text fields use). An item's HTML form is remembered here —
// as editing.ts remembers a copy's HTML — and rides along while the system text is
// still the one this app wrote; other apps see plain text only, since that clipboard
// carries no HTML format.
let richCopy: { plain: string; html: string } | null = null;
const clipboardError = (message: string, name = "NotAllowedError") => Object.assign(new Error(message), { name });
const asText = async (value: unknown) => (typeof value === "string" ? value : value instanceof Blob ? await value.text() : String(value));
const asBytes = async (value: unknown) => value instanceof Blob ? Buffer.from(await value.arrayBuffer()) : Buffer.from(String(value));

interface ClipboardRepresentation {
  readonly types?: readonly string[];
  getType(type: string): Promise<Blob | string>;
}

export class ClipboardItem implements ClipboardRepresentation {
  declare _data: Map<string, unknown>;
  declare readonly presentationStyle: PresentationStyle;

  constructor(data: Record<string, Blob | string> = {}, options: ClipboardItemOptions = {}) {
    this._data = new Map(Object.entries(data).map(([type, value]) => [type.toLowerCase(), value]));
    this.presentationStyle = options.presentationStyle ?? "unspecified";
  }
  get types() {
    return [...this._data.keys()];
  }
  async getType(type: string) {
    const value = this._data.get(type.toLowerCase());
    if (value === undefined) throw clipboardError(`no ${type} representation`, "NotFoundError");
    return value instanceof Blob ? value : new Blob([await asText(value)], { type: type.toLowerCase() });
  }
}

async function clipboardWrite(text: string | undefined, image?: { type: string; base64: string }) {
  const { error } = await request({ t: "clipboard", op: "write", text, imageType: image?.type, image: image?.base64, window: 0 });
  if (error) throw clipboardError(error);
}
async function clipboardRead() {
  const reply = await request({ t: "clipboard", op: "read", window: 0 });
  if (reply.error) throw clipboardError(reply.error);
  return reply;
}

export const clipboard = {
  async writeText(text: string) {
    await clipboardWrite(String(text));
    richCopy = null;
  },
  async readText() {
    const { text } = await clipboardRead();
    return text ?? "";
  },
  async write(items: readonly ClipboardRepresentation[]) {
    const [item] = items ?? [];
    if (!item || typeof item.getType !== "function") throw new TypeError("clipboard.write needs a ClipboardItem");
    const types = (item.types ?? []).map((type) => String(type).toLowerCase());
    const imageType = types.find((type) => type.startsWith("image/"));
    // An item with no supported representation must not erase the clipboard with
    // an empty write: reject before touching it, as a browser does.
    if (!types.includes("text/plain") && !types.includes("text/html") && !imageType) {
      throw clipboardError("clipboard.write: item has no text or image representation");
    }
    const html = types.includes("text/html") ? await asText(await item.getType("text/html")) : null;
    // shortcut: an HTML-only item writes its tags stripped as the plain form.
    const plain = types.includes("text/plain") ? await asText(await item.getType("text/plain")) : html != null ? html.replace(/<[^>]*>/g, "") : undefined;
    const image = imageType ? { type: imageType, base64: (await asBytes(await item.getType(imageType))).toString("base64") } : undefined;
    await clipboardWrite(plain, image);
    richCopy = html != null && plain != null ? { plain, html } : null;
  },
  async read() {
    const { text, imageType, image } = await clipboardRead();
    const data: Record<string, string | Blob> = {};
    if (text != null) data["text/plain"] = text;
    if (imageType && image) data[imageType] = new Blob([Buffer.from(image, "base64")], { type: imageType });
    if (richCopy && richCopy.plain === text) data["text/html"] = richCopy.html;
    if (!Object.keys(data).length) data["text/plain"] = "";
    return [new ClipboardItem(data)];
  },
};

// --- host replies

type RequestCall = Extract<AppFrame, { req: number } | { t: "notification" }>;
type WithoutReq<T> = T extends unknown ? Omit<T, "req"> : never;

interface ShellReply {
  error?: string;
  text?: string | null;
  imageType?: string;
  image?: string;
  ok?: boolean;
  nativeId?: number | string | null;
  canceled?: boolean;
  filePath?: string;
  filePaths?: string[];
  response?: number;
  checkboxChecked?: boolean;
}

const pending = new Map<number, (result: ShellReply) => void>();
function request(msg: WithoutReq<RequestCall>): Promise<ShellReply> {
  const req = allocateDialogRequest();
  return new Promise((resolve) => {
    pending.set(req, resolve);
    host.send({ ...msg, req });
  });
}

/** A host event for the shell; false if it is the page's (input and the like). */
export function hostEvent(msg: ShellEvent) {
  switch (msg.type) {
    case "menu":
      if (typeof msg.item === "number") clicked(msg.item, typeof msg.tray === "number" ? msg.tray : undefined, msg.triggeredByAccelerator === true);
      return true;
    case "tray": {
      const state = typeof msg.tray === "number" && trays.get(msg.tray);
      if (!state) return true;
      if (msg.name === "click") state.tray.emit("click", {});
      if (msg.name === "ready" || msg.name === "unavailable") {
        const available = msg.name === "ready";
        if (state.available !== available) {
          state.available = available;
          state.tray.emit(msg.name);
        }
      }
      return true;
    }
    case "menu-closed":
    case "clipboard":
    case "protocol":
    case "single-instance":
    case "dialog": {
      // The host stamps every event with its window; it is not part of these answers.
      const { t, id, type, req, window: _window, ...result } = msg;
      if (typeof req === "number" && pending.has(req)) {
        pending.get(req)?.(result);
        pending.delete(req);
        return true;
      }
      // A file input in the page can open the same native chooser. Its reply is not a shell
      // call's, so let it reach the window renderer that owns the input.
      return false;
    }
    case "window":
      windowEvent(msg);
      return true;
    case "notification": {
      const { t, id, type, req, window: _window, ...rest } = msg;
      if (typeof req === "number" && pending.has(req)) {
        pending.get(req)?.(rest);
        pending.delete(req);
      } else {
        notificationEvent(rest);
      }
      return true;
    }
    case "second-instance": {
      const args = Array.isArray(msg.args) ? msg.args.map(String) : [];
      const cwd = typeof msg.cwd === "string" ? msg.cwd : "";
      app.emit("second-instance", { preventDefault() {} }, args, cwd);
      for (const url of argvUrls(args)) deliverUrl(url);
      return true;
    }
    case "open-url":
      deliverUrl(msg.url);
      return true;
    case "app":
      if (typeof msg.name === "string") app.emit(msg.name, {}, false);
      // gpuijs apps used to exit when their one window closed. Keep that default for
      // compatibility; an app that handles `window-all-closed` owns the decision, as in Electron.
      if (msg.name === "window-all-closed" && app.listenerCount("window-all-closed") === 0) sendApp("quit");
      return true;
  }
  return false;
}
