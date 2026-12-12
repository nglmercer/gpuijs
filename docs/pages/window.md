# Window

The shell API follows [Electron](https://www.electronjs.org/docs/latest/api/browser-window)'s, with `Window` in place of `BrowserWindow`. If you know Electron, you already know it. The host carries out each call with native windows through GPUI — AppKit on macOS, X11 or Wayland on Linux.

```tsx
import { Window, render } from "@gpuijs/core/react" // or gpuijs/vue, gpuijs/solid

const win = new Window({
  width: 1200,
  height: 800,
  minWidth: 720,
  minHeight: 480,
  title: "Notes",
  titleBarStyle: "hiddenInset",
})

win.on("focus", () => console.log("focused"))
render(<App />) // renders into win
```

Every `new Window()` opens a separate native window. React apps can render into one with `render(<App />, win)` or `win.render(<App />)`; Vue and Solid apps pass the window as their entry point's second render argument (`render(App, win)`). The single shared `document` global is scoped to the target window while Vue/Solid mount through `render(..., win)`; outside those mounts it represents the default first window. Framework-independent DOM that needs a second window should use `bodyForWindow(win)` and `withWindow(win, ...)`.

## Creating the window

Create the first `Window` **before** rendering or forcing native layout if it needs custom options. Rendering or attaching content to the document with no explicit window opens a default one, and trying to replace that first implicit window with a customized `new Window(options)` throws:

```text
gpuijs: create the Window before rendering or touching the document
```

Importing the entry point or creating detached DOM nodes, such as the templates Vue creates at import time, does not open the native window.

If the app never creates one, `render` opens a default window: 1024×768, centered, resizable, with a standard title bar titled with the app's name.

## Options

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `width` | number | `1024` | Content width in points |
| `height` | number | `768` | Content height in points |
| `minWidth` | number | none | Minimum width while resizing |
| `minHeight` | number | none | Minimum height while resizing |
| `title` | string | app name | The title shown in the title bar and Window menu |
| `resizable` | boolean | `true` | Whether the user can resize the window |
| `minimizable` | boolean | `true` | Whether the window can be minimized |
| `titleBarStyle` | `"default"` \| `"hidden"` \| `"hiddenInset"` | `"default"` | `hidden` removes the title bar and runs content under the traffic lights. `hiddenInset` does the same with the traffic lights moved in to (20, 20). |
| `trafficLightPosition` | `{ x, y }` | none | Where the traffic lights sit with a hidden title bar |

The window opens centered on the main display. `GPUIJS_WINDOW_SIZE=WxH` overrides `width` and `height`, which is useful for screenshots and benchmarks.

## Methods

| Method | Description |
| --- | --- |
| `render(element)` | React only: renders a React element into the window, like the `render` export (Electron's `loadURL`, for gpuijs). Vue and Solid apps use their entry point's `render`. |
| `setTitle(title)` | Sets the title |
| `getTitle()` | The current title |
| `minimize()` | Minimizes the window to the Dock |
| `restore()` | Restores a minimized window |
| `isMinimized()` | Whether it's minimized (see [platform notes](#events)) |
| `maximize()` | Zooms the window, if it isn't already maximized |
| `unmaximize()` | Un-zooms the window, if it's maximized |
| `isMaximized()` | Whether it's maximized |
| `setFullScreen(flag)` | Enters or leaves full screen |
| `isFullScreen()` | Whether it's in full screen |
| `focus()` | Brings the window to the front and focuses it |
| `isFocused()` | Whether it's the key window |
| `show()` | Shows and focuses the window |
| `hide()` | Takes the window off-screen without minimizing it |
| `isVisible()` | `false` after `hide()` or close, otherwise `true` (a minimized window is still "visible" in this sense; use `isMinimized()`). `focus()` re-showing a hidden window makes it `true` again, as `show()` does |
| `setAlwaysOnTop(flag)` | Keeps the window above normal windows |
| `isAlwaysOnTop()` | The flag last set |
| `close()` | Requests a close. A `close` listener can cancel it. |
| `destroy()` | Closes it without a chance to cancel, as in Electron |
| `getBounds()` | `{ x, y, width, height }` |
| `getSize()` | `[width, height]` |
| `setSize(width, height)` | Resizes the content area |
| `setBounds({ x, y, width, height })` | Moves and/or resizes the window |
| `getPosition()` | `[x, y]` |
| `setPosition(x, y)` | Moves the window |

State queries (`isMaximized`, `isMinimized`, `isFullScreen`, `isFocused`, `isVisible`, `getBounds`, `getSize`, `getPosition`) answer from the state the host last reported, so they're synchronous and cheap. They're current as of the last window event. `setSize`/`setBounds`/`setPosition` update the JS-side bounds at once; the confirming host event follows.

### Static methods

| Method | Description |
| --- | --- |
| `Window.getAllWindows()` | Every open window, in creation order |
| `Window.getFocusedWindow()` | The window if it's focused, else `null` |
| `Window.fromId(id)` | The window for `id`, else `null` |

`win.id` is a small incrementing number, unique within the app process.

## Events

`Window` is a Node `EventEmitter`. Use `on`, `once` and `off`.

| Event | When |
| --- | --- |
| `ready-to-show` | The window has opened |
| `focus` | The window became key |
| `blur` | The window stopped being key. A minimize that takes focus away fires `minimize` then `blur`; a restore that returns it fires `restore` then `focus`. (X11 can report the focus-out before the minimized state; the blur is then held briefly until the minimize lands, so this order holds either way — a plain blur fires after that short hold.) |
| `resize` | The window's size changed. A move that changes no size does not fire this, and neither do focus changes. |
| `move` | The window's position changed |
| `maximize`, `unmaximize` | The maximized state changed |
| `minimize`, `restore` | The window was minimized, or restored from a minimize |
| `enter-full-screen`, `leave-full-screen` | Full screen was entered or left |
| `show`, `hide` | The window was shown or withdrawn: `show()`/`hide()` took effect, and so does a re-show that bypasses them (`focus()` on a hidden window, a notification click activating it) — that fires `show` where the host reports the window's shown state (Linux and Windows). Minimizing is not a `hide`, and being covered by other windows or left by a workspace switch fires neither. |
| `close` | A title-bar close, a menu close or `win.close()` requested closure. Call `event.preventDefault()` synchronously to cancel it and keep the window mounted. See [Close to tray](menus.html#close-to-tray). |
| `closed` | The host removed the window. Canceling a close never emits this event. |

Platform notes, honestly: the host reports what the platform tells it, and platforms differ.

- **Linux/X11** reports all of the above: position, minimized state (the WM's `_NET_WM_STATE_HIDDEN`) and state changes, whether the window manager or `minimize()`/`restore()` caused them. `setPosition`, `hide` and `setAlwaysOnTop` also take effect there, and the host reports the shown/withdrawn state behind `show`/`hide`/`isVisible()`, so re-showing a hidden window with `focus()` fires `show`.
- **Linux/Wayland**: compositors don't tell clients their position or minimized state, so `getPosition()`/`getBounds()` report `x`/`y` as `0`, no `move` event fires, and `isMinimized()` stays `false` with no `minimize`/`restore` events (`minimize()` still asks the compositor to minimize). `setPosition` and `setAlwaysOnTop()` have no effect. `hide()` unmaps the surface and `show()` maps it again. The compositor decides whether to grant focus. Maximized/full-screen state does arrive with xdg configure events.
- **macOS**: `setPosition`, `hide` and `setAlwaysOnTop` are carried out by the native window, and `minimize()` miniaturizes it, but GPUI doesn't surface miniaturize notifications, so `isMinimized()` stays `false` and no `minimize`/`restore` event fires there yet.

```tsx
win.on("resize", () => {
  const { width, height } = win.getBounds()
  saveWindowSize(width, height)
})
```

Focus and blur also emit `browser-window-focus` and `browser-window-blur` on [`app`](dialogs.html#app).

## Window lifetime

Closing one window tears down only that window's native tree. When the last window closes, the host emits `window-all-closed` on `app`. For compatibility with gpuijs's original one-window lifetime, the app quits by default when no listener handles that event; register a listener with `app.on("window-all-closed", ...)` to keep the app running and call `app.quit()` yourself when appropriate. If the JavaScript process exits or crashes, the host quits.

## Visibility

When the window is minimized, fully covered or on another Space, `document.visibilityState` becomes `"hidden"` and `document` hears `visibilitychange`. `requestAnimationFrame` callbacks pause until the window shows again, as browsers pause background tabs. See [`visibilityState()`](api.html#visibilitystate).

## Related

- [Custom title bars](title-bar.html): drawing your own title bar with `titleBarStyle: "hidden"` and `app-region: drag`.
- [Menus](menus.html): the menu bar, Dock menu and context menus.
- [Dialogs and app](dialogs.html): open and save panels, message boxes, and the `app` object.
