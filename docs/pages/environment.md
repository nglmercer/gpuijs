# Browser environment

A gpuijs app runs under Bun, not in a browser, so there's no `window` or `document`. Many libraries touch them anyway, often as soon as they load, and Vue and Solid build their UI through `document`. Every entry point (`@gpuijs/core/react`, `@gpuijs/core/vue`, `@gpuijs/core/solid`) provides just enough of both, backed by the native tree:

```tsx
import { render } from "@gpuijs/core/react" // first, before anything that might touch window or document
```

Import the entry point first in `src/main.*`. ES modules evaluate in import order, so the globals then exist before any library module runs. `@gpuijs/core/env` sets up the same globals on its own, without `render`.

> [!NOTE]
> These globals aren't a DOM. Elements are gpuijs host nodes (see [API reference: host nodes](api.html#host-nodes)), and the environment only fills in the globals around them. Each shim exists because a real library needs it, and the source names which one.

## `window`

`window` is `globalThis`, and it's an event target (`addEventListener`, `removeEventListener`, `dispatchEvent`).

| Member | Behaviour |
| --- | --- |
| `innerWidth`, `innerHeight` | The window's content size (1024×768 until the first layout) |
| `devicePixelRatio` | The native window's display scale, updated when the window moves between displays |
| `scrollX`, `scrollY`, `pageXOffset`, `pageYOffset` | How far `<body>` has scrolled within the window |
| `resize` event | Fires after each layout that changes the window size, including once right after the first |
| `appearance` event | Fires when the system appearance switches between light and dark: the macOS appearance, or on Linux the desktop color scheme from the XDG settings portal (with the GTK theme name as a fallback when the portal has no color-scheme) |
| `popstate` event | Fires on `history.back()`, `forward()` and `go()` |
| `matchMedia(query)` | See below |
| `CSS.supports(property, value)`, `CSS.supports(condition)` | Uses the native stylesheet parser for feature queries, including before the first window opens |
| `getComputedStyle(el)` | See below |
| `requestAnimationFrame`, `cancelAnimationFrame` | Paused while the window is hidden |
| `ResizeObserver` | Over host nodes. See [Layout](layout.html#resizeobserver). |
| `MutationObserver` | Reports child, text and attribute changes to host nodes in a microtask |
| `getSelection()`, `Range`, `StaticRange` | The caret and selection in editable content. See [Elements: editable content](elements.html#editable-content). |
| `DOMParser` | Parses markup into detached host nodes |
| `DataTransfer`, `DragEvent` | The in-app HTML5 drag-and-drop transfer and event classes. A drag's `DataTransfer` supports `types`, `getData`/`setData`/`clearData`, string `items`, `effectAllowed` and `dropEffect` (with the spec's protected/read-only modes); `files` is always empty (no OS file drops). See [Events: drag and drop](events.html#drag-and-drop). |
| `scrollTo()`, `scrollBy()`, `scroll()` | Scroll the document root |
| `localStorage` | Persistent. See below. |
| `sessionStorage` | In memory for this run only. See below. |
| `location`, `history` | An in-memory history. See below. |
| `navigator.language` | `"en-US"` unless something set it |
| `navigator.clipboard` | `writeText(text)` and `readText()` settle with promises over the system clipboard (`readText()` is `""` when nothing readable is there); `write(items)`/`read()` take and return `ClipboardItem`s. The plain-text form reaches the system clipboard; an HTML form is remembered by the app and comes back from `read()` only while the system text is still the one this app wrote, so other apps see plain text only |
| `Image` | An `<img>` element: loads its `src`, fires `load` or `error`, and reports `naturalWidth`/`naturalHeight` |
| `Notification` | Desktop notifications. See [API reference: Notification](api.html#notification) for the differences from browsers (permission is always granted; Linux and Windows) |
| `WebGLRenderingContext`, `WebGL2RenderingContext` | And the `WebGL*` object classes, for `instanceof` checks. See [Elements: canvas](elements.html#canvas). |

### `matchMedia`

| Query | `matches` |
| --- | --- |
| Width and height | Uses the native viewport, with the same comparisons, ranges and query lists as CSS |
| Color scheme | Follows the system appearance |
| Hover and pointer | Uses the host's desktop pointer settings |
| Resolution | Uses native device pixels per CSS pixel, with `dppx`, `dpi` and `dpcm` |

Lists support `onchange`, the `EventTarget` interface and the legacy `addListener` and `removeListener` methods. A `change` event fires when a resize or appearance change flips `matches`. Full media evaluation starts once the native host is available.

### `getComputedStyle`

The cascade runs in the host, so `getComputedStyle(el)` can't report every computed value. It answers with what layout libraries read:

- `width`, `height`: the measured size, laid out on the spot if needed (MUI X Charts sizes itself from these).
- `paddingTop`/`Right`/`Bottom`/`Left` and `border*Width`: from the measured box.
- `transform`: a `matrix(1, 0, 0, 1, x, y)` for an inline px translation (vaul reads drag offsets this way), else `"none"`.
- `display`, `direction`, `position`, `overflow`, `overflowX`, `overflowY` and custom properties read the host cascade. Values are cached on the returned style object after the first read. Call `getComputedStyle(el)` again after a change.
- `getPropertyValue()` accepts CSS names such as `overflow-y` and `--accent`. Values such as `filter` that have no host read return the shim's defaults.

## `document`

`document` is an event target too.

| Member | Behaviour |
| --- | --- |
| `documentElement` | The `<html>` node. `classList.add`/`remove`/`contains` and `setAttribute`/`removeAttribute`/`getAttribute`/`hasAttribute` write through to the host, so `.dark` and `[data-theme]` selectors match. |
| `body` | The `<body>` node. Portals mount here. |
| `head` | Takes `<style>` elements. See [Styling](styling.html#css-in-js-and-runtime-styles). |
| `activeElement` | The focused host node, or `body` |
| `visibilityState`, `hidden` | `"hidden"` while the window is minimized, covered or on another Space. `visibilitychange` fires on `document`. |
| `createElement(tag)`, `createElementNS(ns, tag)` | Host nodes for library-built DOM. `createElement("style")` makes a style element. |
| `createTextNode`, `createDocumentFragment` | For library-built DOM |
| `createTreeWalker(root, show, filter)` | Navigates elements, text and comments in both directions and through parents, children and siblings using `NodeFilter.SHOW_*` and filter decisions |
| `createEvent()` | A plain `Event` |
| `getElementById(id)` | Style elements in `head` by id, then elements under `body` |
| `querySelector`, `querySelectorAll` | Search the document's host nodes with the same selector subset as element queries |
| `elementFromPoint`, `elementsFromPoint` | Native hits in viewport coordinates, from front to back |
| `getElementsByTagName` | Matching elements in the document |
| `getElementsByName` | A live list of elements with the exact `name` attribute |
| `contains(node)` | Whether the node is in the window |
| `getRootNode()` | `document` |
| `defaultView` | `window` |
| `styleSheets` | A live list of DOM-created stylesheets in document order, including disabled sheets |
| `cookie` | An in-memory cookie jar for this run. `max-age=0` deletes. |
| `getSelection()` | The window's selection |
| `createRange()` | A `Range` |
| `implementation.createHTMLDocument()` | A detached document for building nodes |

On DOM-created stylesheets, `cssRules`, `insertRule()`, `deleteRule()` and `disabled` reflect the stylesheet applied by the native cascade. The `media` attribute applies a media condition to the sheet.

`new FormData(form, submitter)` serializes associated controls in document order, including controls linked by their `form` attribute. It honors disabled controls and dispatches `formdata` with the resulting data before returning it.

### Capture listeners

`document.addEventListener(type, fn, { capture: true })` (or `true`) registers a capture listener. Capture listeners run **before** the framework's handlers, as in a browser's capture phase. Radix Select relies on this to cancel the release of the press that opened it. See [Events: propagation order](events.html#propagation-order).

## `localStorage`

`localStorage` has the full `Storage` API (`getItem`, `setItem`, `removeItem`, `clear`, `key`, `length`), and values are stored as strings.

- **In development** it's in memory and starts empty each run.
- **In a packaged app** it persists in `~/Library/Application Support/<bundle id>/localStorage.json`. Each write is saved to a temporary file and renamed, so a crash never leaves a half-written store. An unreadable file is ignored with a warning.

### `sessionStorage`

`sessionStorage` has the same `Storage` API (`getItem`, `setItem`, `removeItem`, `clear`, `key`, `length`), with string values, but it is **in memory only**: a session is one app run (a single process has no tabs to keep apart), so it starts empty each launch and never writes a file. It is a separate store from `localStorage` — clearing one leaves the other alone.

IndexedDB is available through the standard `indexedDB` global; committed transactions persist in the app's data directory (or `GPUIJS_INDEXEDDB` when set).

## History and location

There's no address bar, so `history` is a list of entries in memory. `location` is a `URL` object on `http://localhost/`.

- `pushState(state, title, url)` and `replaceState(...)` update the list and `location`. As in the DOM, `url` is optional and resolves against the current URL.
- `back()`, `forward()` and `go(n)` move through the list and dispatch `popstate` on `window`.
- `history.length`, `history.state` and `scrollRestoration` are available.

Client-side routers built on the History API, like react-router, work on top of this. To open the app at a route during development, set `ROUTE`:

```sh
ROUTE=/settings/profile gpuijs dev .
```

## Classes for `instanceof` checks

Libraries test values with `instanceof`, so the environment defines these classes:

| Class | Behaviour |
| --- | --- |
| `Node`, `Element`, `HTMLElement` | `instanceof` is true for any host element. Their prototypes forward `querySelector`, `querySelectorAll`, `closest`, `matches`, `contains` and `getBoundingClientRect` to the node, for code that calls `Element.prototype.closest.call(el, ...)`. `Node` carries the `ELEMENT_NODE`, `TEXT_NODE` and `DOCUMENT_POSITION_*` constants. |
| `HTMLInputElement`, `HTMLSelectElement`, `HTMLTextAreaElement` | Empty classes with no-op `value`/`checked` setters, for Radix's hidden native inputs. Host nodes are never instances. |
| `FileList`, `HTMLFormElement`, `ShadowRoot` | Empty classes, so zod, Radix and MUI X can test against them |
| `DocumentFragment` | For Radix Select's detached item collection |
| `NodeFilter` | `SHOW_ELEMENT` and the `FILTER_*` constants |

## What isn't there

- Bun already provides `fetch`, `URL`, `TextEncoder`, `crypto`, timers, `EventTarget`, `Event`, `AbortController`, `structuredClone`, `WebSocket`, `Worker` and `BroadcastChannel`, so the environment leaves them alone.
- There's no `XMLHttpRequest` (axios falls back to `fetch` through its adapter). `IntersectionObserver` exists with the window or an element as its root: entries are clipped by every ancestor between the target and the root whose overflow clips on that axis (a scroll container root bounds the intersection at its margin-expanded box, not its padding box), `rootMargin` accepts px and % values, and callbacks fire when `isIntersecting` changes or the ratio crosses a threshold — including on scroll-only movement. An ancestor that clips but has never been laid out can't clip until its box is known, and fixed positioning is treated like any other box.
- `Notification` exists, backed by the desktop on Linux and Windows (see [API reference: Notification](api.html#notification)). Its permission is always `"granted"` — there is no prompt to show — and on platforms without a notification service wired up (macOS today) showing one fires the instance's `error` event. `navigator.clipboard` exists too (see above).
- Bun's `alert()`, `confirm()` and `prompt()` read from the terminal, not the window. Use [`dialog.showMessageBox`](dialogs.html#showmessagebox) instead.
