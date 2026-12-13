# API reference

Everything the `@gpuijs/core` package exports. Apps import from their framework's entry point, which re-exports everything below:

| Import | What it is |
| --- | --- |
| `@gpuijs/core/react` | The browser environment, React's `render`, and everything below |
| `@gpuijs/core/vue` | The browser environment, Vue's `render`, and everything below |
| `@gpuijs/core/solid` | The browser environment, Solid's `render`, and everything below |
| `@gpuijs/core` | Everything below, without `render` or the browser environment |
| `@gpuijs/core/env` | Only the browser environment: a side-effect module that defines browser globals. See [Browser environment](environment.html). |

```ts
import {
  render, body, activeElement, head, createStyleElement,
  createElement, createTextNode, createDocumentFragment,
  ResizeObserver, requestAnimationFrame, cancelAnimationFrame, visibilityState,
  setRootClass, setRootAttribute, prefersDark,
  measureText, assetPath, fetchAsset,
  Window, Menu, MenuItem, Tray, app, dialog, Notification, clipboard, ClipboardItem,
} from "@gpuijs/core/react" // or gpuijs/vue, gpuijs/solid
```

Most of the document-like exports are what the browser environment uses to build `document` and `window`. Apps can use the globals instead.

## Rendering

### `render`

```ts
// @gpuijs/core/react
render(element: React.ReactNode, win?: Window): void
// @gpuijs/core/vue
render(app: Component | App, props?: object, win?: Window): App
// @gpuijs/core/solid
render(code: () => JSX.Element, win?: Window): () => void
```

Renders into the app's window, opening a default `Window` if the app made none. React's `render` updates the root when called again. Vue's takes a component, or an app from `createApp` with its plugins installed, and returns the mounted app. Solid's returns a function that unmounts. See [Rendering](rendering.html) and [Frameworks](frameworks.html).

### `body`

```ts
body(): HostNode
bodyForWindow(win?: Window): HostNode
withWindow<T>(win: Window, callback: () => T): T
```

The `<body>` host node. In React, portal into it with `createPortal(children, body())`. `document.body` returns the default window's node; `bodyForWindow(win)` returns another window's node. `withWindow` scopes `document.createElement` and the other document factories to a window while Vue/Solid or library-built DOM mounts there.

### `activeElement`

```ts
activeElement(): HostNode
```

The focused host node, or `<body>` when nothing is focused. `document.activeElement` returns the same.

## Root element

### `setRootClass`

```ts
setRootClass(className: string): void
```

Sets the `class` attribute of the root `<html>` node, replacing what was there. Use it for class-based dark mode: `setRootClass(dark ? "dark" : "")`.

### `setRootAttribute`

```ts
setRootAttribute(name: string, value: string | null): void
```

Sets an attribute on `<html>`, or removes it when `value` is `null`. For example, `setRootAttribute("data-theme", "dark")`.

### `prefersDark`

```ts
prefersDark(): boolean
```

Whether the system appearance is dark: the macOS appearance, or on Linux the desktop color scheme (see [Browser environment](environment.html#matchmedia)). `window` hears an `appearance` event when it changes. `(prefers-color-scheme: dark)` media queries follow the same setting.

## Styles

### `head`

```ts
head(): HeadNode
```

`document.head`. `<style>` elements appended to it style the window after the app's CSS. It supports `appendChild`, `insertBefore` (which appends), `prepend`, `removeChild` and `children`.

### `createStyleElement`

```ts
createStyleElement(): StyleNode
```

`document.createElement("style")`. Set its CSS through `textContent`, `innerHTML`, `appendChild(textNode)` or `sheet.insertRule()`. It applies while it's in `head`. See [Styling: CSS-in-JS](styling.html#css-in-js-and-runtime-styles).

## Library-built DOM

### `createElement`

```ts
createElement(tag: string, svg?: boolean): HostNode
```

`document.createElement(tag)`, or `document.createElementNS(svgNamespace, tag)` when `svg` is true. It returns a host node outside React's control, which shows once appended to a node in the window. See [Rendering: library-built DOM](rendering.html#library-built-dom).

### `createTextNode`

```ts
createTextNode(text: string): HostNode
```

`document.createTextNode`.

### `createDocumentFragment`

```ts
createDocumentFragment(): Fragment
```

`document.createDocumentFragment`. Appending a fragment moves its children.

## Observing and scheduling

### `ResizeObserver`

```ts
new ResizeObserver(callback: (entries, observer) => void)
```

`ResizeObserver` over host nodes, with `observe`, `unobserve` and `disconnect`. Entries carry `target`, `contentRect`, `borderBoxSize` and `contentBoxSize`, all measuring the **border box**. See [Layout: ResizeObserver](layout.html#resizeobserver).

### `requestAnimationFrame`

```ts
requestAnimationFrame(callback: (time: number) => void): number
```

Runs `callback` about one display frame (16 ms) later. All callbacks requested for a frame run together with the same timestamp, and one throwing doesn't stop the rest. Callbacks don't run while the window is hidden. They run once it shows again.

### `cancelAnimationFrame`

```ts
cancelAnimationFrame(id: number): void
```

### `visibilityState`

```ts
visibilityState(): "visible" | "hidden"
```

`"hidden"` while the window is minimized, covered or on another Space. `document` hears `visibilitychange` when it changes.

## Text and assets

### `measureText`

```ts
measureText(text: string, style?: { fontSize?, fontWeight?, letterSpacing? }): { width: number, height: number }
```

The size of one line of `text` in px, synchronously. `fontSize` defaults to 16. A `fontWeight` of `"bold"` or 600 and above uses bold advances. `height` is `round(fontSize × 1.2)`. It always uses the system UI font, and characters outside ASCII use an average advance. See [Layout: measuring text](layout.html#measuring-text).

### `assetPath`

```ts
assetPath(src: string): string
```

Resolves an image URL the way `<img src>` does. A root-relative or relative URL becomes the file under `public/` (if it exists). A remote URL becomes its cached download (once fetched). Anything else passes through unchanged.

### `fetchAsset`

```ts
fetchAsset(url: string): Promise<string | null>
```

Downloads a remote URL into the asset cache. It resolves to the local file path, or `null` if the download fails. Concurrent calls share one download, and failures are retried on the next call. See [Images: remote images](assets.html#remote-images).

## Shell

| Export | Reference |
| --- | --- |
| `Window` | [Window](window.html) |
| `Menu`, `MenuItem` | [Menus](menus.html) |
| `app` | [Dialogs and app: app](dialogs.html#app) |
| `dialog` | [Dialogs and app: dialog](dialogs.html#dialog) |
| `Notification` | [Notification](#notification) |
| `clipboard`, `ClipboardItem` | [Browser environment: navigator.clipboard](environment.html) |

### `Window`

Electron's `BrowserWindow` as `Window` (see [Window](window.html) for options, platform notes and examples):

```ts
new Window(options?: { width?, height?, minWidth?, minHeight?, title?, resizable?, minimizable?, titleBarStyle?, trafficLightPosition? }): Window
Window.getAllWindows(): Window[]
Window.getFocusedWindow(): Window | null
Window.fromId(id: number): Window | null
win.id: number
win.render(element): void
win.setTitle(title: string): void
win.getTitle(): string
win.minimize(): void
win.restore(): void
win.isMinimized(): boolean
win.maximize(): void
win.unmaximize(): void
win.isMaximized(): boolean
win.setFullScreen(flag: boolean): void
win.isFullScreen(): boolean
win.focus(): void
win.isFocused(): boolean
win.show(): void
win.hide(): void
win.isVisible(): boolean
win.setAlwaysOnTop(flag: boolean): void
win.isAlwaysOnTop(): boolean
win.close(): void
win.destroy(): void
win.isDestroyed(): boolean
win.getBounds(): { x, y, width, height }
win.setBounds(bounds): void
win.getSize(): [number, number]
win.setSize(width: number, height: number): void
win.getPosition(): [number, number]
win.setPosition(x: number, y: number): void
```

`Window` is a Node `EventEmitter` for `ready-to-show`, `focus`, `blur`, `resize`, `move`, `maximize`, `unmaximize`, `minimize`, `restore`, `enter-full-screen`, `leave-full-screen`, `show`, `hide`, `close` and `closed`. `resize` fires only when the size changes (`move` covers position-only changes); a minimized window reports `isVisible() === true` and `isMinimized() === true`. On Linux/Wayland the compositor reports neither position nor minimized state, so `move`/`minimize`/`restore` don't fire there and `getPosition()` is `[0, 0]`; on macOS `minimize()` works but GPUI doesn't surface miniaturize state yet. Details and caveats: [Window](window.html#events).

### `Tray`

```ts
new Tray(icon: string): Tray
tray.setToolTip(text: string): void
tray.setContextMenu(menu: Menu | null): void
tray.isAvailable(): boolean
tray.isDestroyed(): boolean
tray.destroy(): void
```

A Linux StatusNotifierItem or Windows notification-area icon. The tray emits `ready`, `unavailable` and `click`. Only cancel a window’s `close` with `event.preventDefault()` when the user has a way to show it again. See [Close to tray](menus.html#close-to-tray).

### `dialog`

```ts
dialog.showOpenDialog(win?, options?: {
  properties?: ("openFile" | "openDirectory" | "multiSelections")[],
  buttonLabel?: string, defaultPath?: string, title?: string,
  filters?: { name: string, extensions: string[] }[],
}): Promise<{ canceled: boolean, filePaths: string[], error?: string }>

dialog.showSaveDialog(win?, options?: {
  defaultPath?: string, buttonLabel?: string, title?: string,
  filters?: { name: string, extensions: string[] }[],
}): Promise<{ canceled: boolean, filePath: string, error?: string }>

dialog.showMessageBox(win?, options?: {
  type?: "none" | "info" | "warning" | "error" | "question",
  message?: string, detail?: string, buttons?: string[],
  defaultId?: number, cancelId?: number, title?: string,
}): Promise<{ response: number, checkboxChecked: false }>

dialog.showErrorBox(title: string, content: string): Promise<void>
```

Electron's native panels and alerts, as Promises; the parent `Window` argument is optional. What works per platform, in short (full option tables in [Dialogs and app](dialogs.html#dialog)):

- **Open/save panels** go through the platform file chooser: on Linux the `xdg-desktop-portal` chooser (filters as globs, `defaultPath` as the starting folder, `title`/`buttonLabel` shown), on macOS `NSOpenPanel`/`NSSavePanel` (always allows creating folders; save-panel `filters` not honoured), on Windows the common file dialogs (filters as a file-types list). Listing both `openFile` and `openDirectory` mixes files and folders on macOS only — elsewhere folders win. If no panel can be shown (Linux without the portal), open/save resolve `canceled: true` with an `error` string rather than looking like a cancel.
- **`showMessageBox`** shows message, detail and buttons natively on macOS/Windows and as gpui's modal prompt on Linux, with `defaultId` on Enter and `cancelId` (default: a `"cancel"`-labelled button) on Escape. `title`, `checkboxLabel`/`checkboxChecked`, `icon` and `noLink` are not shown (gpui's prompt has no title or checkbox slot; `checkboxChecked` is always `false`). Without any open window, Linux/Windows cannot prompt and resolve at once with the cancel button's index; macOS shows an app-modal alert.
- **Not implemented**: `showHiddenFiles`, `createDirectory`, `securityScopedBookmarks` and Electron's other macOS-only open/save properties, the `*Sync` dialog variants, and `showCertificateTrustDialog`. `showErrorBox` is an error message box with one OK button that resolves on dismissal (its `title` is not displayed on Linux/macOS).

### `Notification`

```ts
new Notification(title: string, options?: {
  body?: string,    // secondary text
  icon?: string,    // a freedesktop icon name or absolute path (see below)
  tag?: string,     // a new notification with a live tag replaces it
  silent?: boolean, // ask the desktop not to play a sound
  data?: unknown,   // kept in JS, readable on the instance
}): Notification
Notification.permission: "granted"
Notification.requestPermission(callback?: (permission: "granted") => void): Promise<"granted">
notification.close(): void
```

A desktop notification, following the web Notifications API subset toast libraries (sonner and friends) use. Constructing shows it; the instance has `title`, `body`, `icon`, `tag`, `silent` and `data`, and is an `EventTarget` (`addEventListener`, plus `onclick`/`onclose`/`onshow`/`onerror`):

| Event | When |
| --- | --- |
| `show` | The desktop accepted the notification |
| `click` | The user clicked its body. `event.action` is `"default"`. The window that created it is focused first. |
| `close` | It went away. `event.reason` is the desktop's: `1` expired, `2` dismissed by the user, `3` closed by `close()`. A notification replaced by tag has `event.replaced === true` instead. |
| `error` | The desktop could not show it (see below) |

Differences from browsers, honestly:

- **Permission is always `"granted"`** and `requestPermission()` resolves it at once. There's no prompt: the app owns the desktop session, so showing a notification needs nothing more. Code that asks first, as browser code must, works unchanged.
- **Windows** uses WinRT toasts. The host registers an app display name under the current user's `Software\Classes\AppUserModelId` key when the first toast is requested. It accepts absolute local icon paths and honors `silent`. System notification settings may suppress banners. Clicks return to the running app.
- **Linux** notifications go to the `org.freedesktop.Notifications` service on the session bus, so a desktop notification daemon must be running (the usual GNOME/KDE/Xfce ones are). With no bus or daemon, the instance fires `error`. On macOS there is no notification machinery wired yet (it needs `UNUserNotificationCenter` and bundle entitlements), so showing fires `error` there too.
- **On Linux, `icon` is passed through** as the freedesktop `app_icon`: an icon-theme name or an absolute path. `http(s)` URLs are not fetched.
- **`silent`** maps to the daemon's `suppress-sound` hint; whether a sound plays is still the daemon's call.
- **`body` is plain text.** When the daemon advertises `body-markup` (queried once per connection), the host XML-escapes the body before sending it, so tags and entities in it display literally instead of being interpreted as markup.
- Only the body click (`"default"` action) is offered — no custom action buttons.
- `close()` dismisses the desktop entry and fires `close` locally at once; the daemon's own confirmation is not waited for.

The global `Notification` is the same class (see [Browser environment](environment.html)), so `new Notification(...)` works in apps that never import it.

### Deep links: `app.setAsDefaultProtocolClient` and `open-url`

```ts
app.setAsDefaultProtocolClient(scheme: string, path?: string, args?: string[]): Promise<boolean>
app.requestSingleInstanceLock(key?: string): Promise<boolean>
app.on("second-instance", (event: { preventDefault(): void }, argv: string[], workingDirectory: string) => void)
app.on("open-url", (event: { preventDefault(): void }, url: string) => void)
```

Claims a URL scheme (`my-app://…`) for the app and hears the URLs that arrive on it, in Electron's shapes.

**Registering.** Electron returns a boolean synchronously; gpuijs returns a Promise<boolean> because the host does the registering (it is the executable a registration must launch). Code that ignores the return works unchanged, and `false` means nothing was registered.

- **Linux:** the host writes `<app-name>-<hash>.desktop` to your applications directory (`~/.local/share/applications`, or `$XDG_DATA_HOME/applications`) with `MimeType=x-scheme-handler/<scheme>`, makes it the default handler with `xdg-mime default …`, and best-effort runs `update-desktop-database`. The `<hash>` is a stable hash of the full launch command, so two apps that share a display name (but launch different paths) get distinct entries whose schemes never merge into one another, and one app re-registering with a different launch target gets a new entry instead of silently changing what its earlier schemes launch with. The entry's human-readable `Name=` is still the app name. Registering a second scheme from the *same* launch extends the same entry instead of replacing the first, and re-registering the same scheme and launch is idempotent. A scheme must be a valid RFC 3986 scheme (letters, digits, `+`, `-`, `.`); it is lowercased. `path`/`args` are Electron's override for what the entry launches instead of this host: an explicit `path` is launched exactly as given, with no host settings injected.
- **Linux dev relaunches reproduce the CLI launch.** A desktop launch inherits the session environment, not the terminal one the CLI launched the app with, so `Exec=<host> [<bundle>] %u` alone would lose the compiled stylesheet and `public/` assets, fall back to the default per-app data directory, and fail outright when Bun is not on the desktop session's `PATH`. Instead, a dev-mode registration (a bundle under `<app-dir>/.gpuijs/`) whose CLI script can be located writes `Exec=<absolute-bun> <cli> dev <app-dir> -- %u` (with `GPUIJS_HOST`/`GPUIJS_PRODUCTION`/`GPUIJS_WINDOW_SIZE` carried over when they were set), so the click re-runs the same `gpuijs dev` launch — rebundling, recompiling CSS, and resetting every `GPUIJS_*` variable. When no CLI can be located, the entry launches the host and bundle directly behind `env` assignments capturing the `GPUIJS_*` values the sidecar reads (`GPUIJS_CSS`, `GPUIJS_PUBLIC`, `GPUIJS_APP_NAME`, an absolute `GPUIJS_BUN`, `GPUIJS_BODY_CLASS`, `GPUIJS_DATA_DIR`/`GPUIJS_CACHE_DIR`/`GPUIJS_INDEXEDDB`, `GPUIJS_BUNDLE_ID`, `GPUIJS_WINDOW_SIZE`, …), synthesizing `public/` and a sibling `app.css` from the bundle's directory when the environment lacks them. A packaged launch (no bundle argument) launches the host alone, as before: the packaged host sets its sidecar's environment (`GPUIJS_DATA_DIR`, `GPUIJS_CSS`, …) itself, and needs no Bun.
- **macOS:** the host calls gpui's `register_url_scheme`, which asks LaunchServices to make the *bundled, installed* app the default handler (macOS 12+). `path`/`args` have no equivalent there. Bundles built with `gpuijs.protocols` also declare the schemes in `Info.plist` (see [Packaging](shipping.html#deep-links-url-schemes)), which is what routes URLs to the app reliably. Outside a bundle or on older macOS this resolves `false`.
- **Windows:** the host writes `HKCU\Software\Classes\<scheme>` with an empty `URL Protocol` value and a `shell\open\command` that launches the target with `%1` last. Dev launches follow the same CLI-routing or captured-environment rules as Linux; because registry commands cannot carry environment assignments directly, those launches use a per-target PowerShell script under `%LOCALAPPDATA%\gpuijs\protocols`. Paths are absolutized at registration time and Rust's verbatim `\\?\` prefixes are removed before they reach the shell command. `path`/`args` are Electron's override and launch exactly as given.
- **Elsewhere:** resolves `false`. No fake registration is written.

**Receiving.** When the app is launched with a URL, `open-url` fires with it on startup:

- **Linux and Windows (and dev):** the desktop entry or registry command launches the host with the URL as an argument; the host forwards it to the app process's argv, and the startup scan surfaces URL-looking argv entries as `open-url`. The URL is also simply in `process.argv` for apps that prefer to read it there. `gpuijs dev . myapp://open` launches an app the same way, for manual testing.
- **macOS:** LaunchServices delivers opened URLs to gpui's `on_open_urls`, forwarded as `open-url` events — for a running app and for one just launched by the click alike. The host starts its event loop before the JS side connects (the bridge queues events sent before the socket attaches), and registering the first `open-url` listener connects the bridge at once, so an app whose first window is created inside its `open-url` handler does not deadlock on a cold launch.

URLs that arrive before the first `open-url` listener is registered are buffered — host-side on the bridge until JS connects, then JS-side — and flushed to that listener, so a startup handler cannot miss the URL the app was launched with. Check the scheme yourself (`url.startsWith("myapp://")`): with no registration filtering, any URL-shaped launch argument is delivered.

**Single-instance forwarding (Windows and Linux).** `await app.requestSingleInstanceLock()` opts in before opening the first window. The first process resolves `true`; a later process with the same lock identity forwards its full argv and working directory to the first process and resolves `false`, at which point the app should call `app.quit()` and avoid opening windows. The running instance receives Electron-shaped `second-instance` `(event, argv, workingDirectory)`, and URL-looking entries in that argv also go through `open-url`. The optional `key` overrides the default lock identity (the app name plus its user-data path) for tests or independent components.

Electron's API is synchronous because Chromium owns the lock before the app runs. gpuijs's native host owns the lock and forwarding channel, so the result is a Promise. On Linux, gpuijs uses a private `$XDG_RUNTIME_DIR` or `/run/user/<uid>` when available. Otherwise it creates a private, machine-specific directory under `$XDG_STATE_HOME/gpuijs/single-instance` or `$HOME/.gpuijs-runtime`, using `/etc/machine-id`. For a read-only home, provision a private writable runtime directory or set `XDG_STATE_HOME` to an existing writable directory owned by the app user. Give all launches the same directory settings. Linux rejects the promise if locking or forwarding fails, so callers can report the error or explicitly choose to continue. On macOS the request resolves `false`, and LaunchServices routes URL opens to the running installed bundle.

**Honest limits.**

- **Linux dev mode** registers absolute paths (the Bun and CLI scripts, the app directory, or the host and `.gpuijs/app.js`) as they were when registration ran. Moving the checkout or the app, or rebuilding into a different path, breaks the entry until the app registers again — apps register on startup, so launching the moved app once repairs its schemes. Entries written by earlier versions (`<app-name>.desktop`, without the launch hash) are likewise left behind: re-registering from the moved or updated app creates the new entry and makes it the scheme's default, and the schemes an app registers on every startup are repaired that way.
- **Only gpuijs's own launch settings are reproduced on Linux.** The CLI-routed relaunch re-derives the bundle settings, and both routes carry the `GPUIJS_*` variables listed above, but arbitrary terminal environment the original launch happened to have (`ROUTE=…`, API keys, an altered `PATH` the app itself relies on) is *not* captured into the desktop entry — a desktop launch gets the session's environment. Apps that need such a setting at deep-link launch should set it in the session environment or read it from their own files.
- **macOS cold links need the listener registered at startup.** Delivery is buffered on both sides of the bridge, and registering the listener also connects it, but an app that opens its first window only inside `open-url` must register that listener promptly at startup (as Electron apps do) — before awaiting slow work — for a just-launched click to reach it. An URL delivered before gpui has installed its `on_open_urls` handler is whatever AppKit queues for a launching app; gpuijs cannot deliver what the platform drops before the handler exists. This ordering is by construction on Linux; on macOS it is exercised only by the buffered design, not by a test on that platform.
- On Linux `gpuijs build` makes a portable package (see [Packaging](shipping.html)); a dev launch's registered entry points at the host+bundle (or CLI) pair it was launched from, a packaged install's at its own binary.
- Clicking a link in a browser/web page reaches the app only once the desktop environment has the entry as the scheme's default handler — a bare `xdg-open myapp://…` from a terminal does the same lookup, which is how to test it.

## Host nodes

A ref to a host element, `document.body`, and nodes from `createElement` are host nodes. They implement this subset of the DOM:

### Identity and tree

| Member | Notes |
| --- | --- |
| `nodeType` | `1` for elements, `3` for text |
| `tagName`, `nodeName` | Uppercase for HTML (`"DIV"`), as written for SVG (`"svg"`, `"linearGradient"`) |
| `namespaceURI` | XHTML or SVG |
| `id`, `className` | Read and write |
| `parentNode`, `parentElement` | |
| `childNodes`, `children` | `children` leaves out text nodes |
| `firstChild`, `lastChild`, `nextSibling`, `previousSibling` | |
| `ownerDocument` | `document` |
| `isConnected` | Whether it's under `<html>` |
| `getRootNode()` | `document` when connected |
| `contains(other)` | |
| `compareDocumentPosition(other)` | `Node.DOCUMENT_POSITION_*` flags |
| `textContent` | Read anywhere. Writable on library-built nodes. |
| `innerHTML` | Writable (parsed into nodes). Reads return what was last written. |

### Queries

`querySelector`, `querySelectorAll`, `closest`, `matches`, `getElementsByTagName` and `getElementsByClassName`. The selector engine supports tag, `#id`, `.class`, `[attr]`, `[attr="v"]`, `:not(...)`, `:first-child`, `:last-child`, `:only-child`, escaped names (`data\:x`), the descendant, `>`, `+` and `~` combinators, and comma lists.

These selectors run in JavaScript over host nodes, not against the stylesheet. They're separate from the host's CSS selector support, which is [much broader](css.html#selectors).

### Attributes

| Member | Notes |
| --- | --- |
| `getAttribute(name)`, `hasAttribute(name)` | Read from the node's props, which are kept under React's names: `class`, `for`, `colspan`, `rowspan` and `tabindex` map to `className`, `htmlFor`, `colSpan` and so on. |
| `setAttribute(name, value)`, `setAttributeNS` | On a React node, the value stays until React renders a new one for that prop |
| `removeAttribute(name)` | |
| `dataset` | Live: `el.dataset.state = "open"` sets `data-state` |
| `style` | `el.style.foo = ...`, `setProperty`, `removeProperty`, `cssText` |

### Geometry

`getBoundingClientRect()`, `getClientRects()`, `offsetWidth`, `offsetHeight`, `offsetTop`, `offsetLeft`, `offsetParent`, `clientWidth`, `clientHeight`, `clientTop`, `clientLeft`, `scrollWidth` and `scrollHeight`. SVG elements also have `getBBox()` and `getComputedTextLength()`. Reads may force a layout. See [Layout: reading sizes](layout.html#reading-sizes-from-javascript).

`scrollTop` and `scrollLeft` read a scroll container's current offset. `scrollTo()` and `scrollBy()` update it, and `scrollIntoView()` scrolls the nearest reported container so the element is visible.

### Events, focus and forms

| Member | Notes |
| --- | --- |
| `addEventListener(type, listener, options)` | `once` and `signal` are supported. Listening for pointer or key events makes the host report them for this node. |
| `removeEventListener(type, listener)` | |
| `dispatchEvent(event)` | Runs listeners on the node and, if `event.bubbles`, its ancestors |
| `click()` | Dispatches a click as if the user clicked |
| `setPointerCapture()`, `releasePointerCapture()`, `hasPointerCapture()` | Route pointer moves and the release to this node, with `gotpointercapture`/`lostpointercapture` lifecycle events |
| `focus()`, `blur()` | Runs `onFocus`/`onBlur`, and focuses the native field for inputs |
| `value` | A text field's current text. Writing it updates the field. |
| `checked` | A checkbox's or radio's state |
| `getAnimations()` | Always `[]`, so exit animations that wait on Web Animations finish at once |

### Editing (library-built nodes)

`appendChild`, `insertBefore`, `removeChild`, `replaceChild`, `replaceChildren`, `insertAdjacentElement`, `remove` and `cloneNode`. On React-owned nodes these only move library-built nodes. See [Rendering: library-built DOM](rendering.html#library-built-dom).
