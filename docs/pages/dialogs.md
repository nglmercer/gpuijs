# Dialogs and app

`dialog` shows native open panels, save panels and alerts. `app` controls the application. Both follow Electron's API.

## `dialog`

Every dialog function returns a Promise. As in Electron, the first argument (the parent `Window`) is optional: `dialog.showOpenDialog(win, options)` and `dialog.showOpenDialog(options)` both work.

### `showOpenDialog`

```tsx
import { dialog } from "@gpuijs/core"

const { canceled, filePaths } = await dialog.showOpenDialog({
  properties: ["openFile", "multiSelections"],
  buttonLabel: "Import",
})
if (!canceled) importFiles(filePaths)
```

| Option | Description |
| --- | --- |
| `properties` | An array of `"openFile"`, `"openDirectory"` and `"multiSelections"`. With neither `openFile` nor `openDirectory`, files can be chosen. |
| `buttonLabel` | The confirm button's label |
| `defaultPath` | Opens in this path's folder: the path itself when it is an existing directory, else its parent folder; a bare file name opens in the working directory. On Linux the folder is sent to the portal as its `current_folder` — honoured by save panels (verified against portal-gtk 1.14: breadcrumb, suggested name and filter all applied), but that backend ignores it for open panels and shows Recent instead; newer backends/GNOME are expected to honour it, and macOS/Windows set it directly. |
| `title` | The panel's title, where the platform panel has one (Linux portal, macOS and Windows all show it). |
| `filters` | Electron-shaped `[{ name, extensions }]`. Extensions may include a leading dot; `*` is treated as no filter. The host flattens them into one extension list (per-filter names aren't shown): a glob filter on Linux, allowed file types on macOS, a file-types list on Windows. |

It resolves to `{ canceled: boolean, filePaths: string[] }`. If the native panel cannot be shown at all — on Linux, when no `xdg-desktop-portal` file chooser is available — it instead resolves `{ canceled: true, filePaths: [], error: string }`, so a failure is not mistaken for a user cancel. An ordinary cancel has no `error`. The same `error` shape is used when a picked path is not valid UTF-8 (possible on Unix): paths reach JS as JSON strings, which cannot represent it, so the dialog reports the error rather than returning a lossily-converted path that names a different file than the one picked.

Electron's other open properties are accepted but **not implemented**: `showHiddenFiles`, `createDirectory`, `promptToCreate`, `noResolveAliases`, `treatPackageAsSingleFile` and the macOS-only `securityScopedBookmarks` (no `bookmarks` are ever returned). The portal has no show-hidden or create-directory options for ashpd to pass (GTK's chooser toggles hidden files with `Ctrl+H` and offers folder creation in pick-folder mode itself), and macOS's panel always allows creating folders. Listing both `openFile` and `openDirectory` selects mixed files and folders on macOS only; on Linux and Windows the panel picks one mode, and folders win.

### `showSaveDialog`

```tsx
const { canceled, filePath } = await dialog.showSaveDialog({ defaultPath: "Untitled.md" })
if (!canceled) await Bun.write(filePath, text)
```

| Option | Description |
| --- | --- |
| `defaultPath` | The suggested path, split into the folder the panel opens in and the suggested file name. A bare file name starts in the home folder, as in Electron. |
| `buttonLabel` | The confirm button's label. |
| `title` | The panel's title, where the platform panel has one. |
| `filters` | As in `showOpenDialog`, flattened to one extension list: a glob filter on Linux and a file-types list on Windows. **Not honoured on macOS** (its save panel takes content types, not extensions). |

It resolves to `{ canceled: boolean, filePath: string }`, with an `error` field instead of a plain cancel when the panel cannot be shown, as in `showOpenDialog` — including when the chosen path is not valid UTF-8, which is reported as an error rather than saved to under a corrupted name. Electron's save-only properties (`showHiddenFiles`, `createDirectory`, macOS's `showsTagField`/`nameFieldLabel`, `securityScopedBookmarks`) are not implemented.

### `showMessageBox`

```tsx
const { response } = await dialog.showMessageBox(win, {
  type: "warning",
  message: "Delete this note?",
  detail: "You can't undo this.",
  buttons: ["Delete", "Cancel"],
})
if (response === 0) deleteNote()
```

| Option | Description |
| --- | --- |
| `type` | `"info"` (the default), `"warning"`, `"error"`, `"question"` or `"none"`. `question` and `none` show as `info` (gpui has no question styling). |
| `message` | The main text |
| `detail` | Secondary text |
| `buttons` | Button labels, shown verbatim. Defaults to `["OK"]`. |
| `defaultId` | Index of the default button, activated by Enter. An index naming no button is ignored. |
| `cancelId` | Index of the cancel button, activated by Escape. Defaults to the first button labelled `"cancel"` (case-insensitive) if there is one; an index naming no button is ignored, then that default applies. When `defaultId` and `cancelId` name the **same** button, that button stays the default: Enter activates it (it is not demoted to a cancel that would leave Enter to button zero). Escape activating it too is then expected where the platform can tell — in the Linux fallback prompt a lone such button, and a `"Cancel"`-labelled one, are Escape-able as well; on macOS/Windows the explicit default wins for Enter, and Escape there is whatever the native alert does with that button. |
| `title` | Passed through, but **not shown**: gpui's prompt has no title slot (macOS shows `message` as its heading, Windows titles the dialog with the level word, and the Linux fallback shows neither). |

It resolves to `{ response: number, checkboxChecked: false }`, where `response` is the index of the button clicked (or `defaultId`'s/cancel button's index when Enter/Escape answered). `checkboxChecked` is always `false`: `checkboxLabel`/`checkboxChecked`, `icon` and `noLink` are not implemented, because gpui's prompt carries only the button index back.

With a window — the one passed, or the first open window when none is passed — the prompt is that window's: a native alert on macOS and Windows, and on Linux gpui's own modal prompt (message, detail and buttons; Enter and Escape work, there are no level icons). The `defaultId` button is the Enter default on all three platforms. **Without any open window** there is nothing to prompt in on Linux: the call resolves at once with the cancel button's index (see `cancelId`, else the first button) and logs a line to stderr, rather than silently answering the first button. macOS shows its app-modal alert and Windows shows an ownerless task dialog. Pass a `Window` on Linux if the answer matters. (`showErrorBox` is the exception to this paragraph — see below.)

### `showErrorBox`

```tsx
await dialog.showErrorBox("Save failed", "The disk is full.")
```

Electron's error box: an `error`-type message box with a single OK button showing `content`. Ours returns a Promise that resolves once it is dismissed (Electron's is synchronous); await it or ignore it. `title` is passed through but, as with `showMessageBox`'s `title`, it is not displayed by the windowed prompt on Linux or macOS — the content is the text shown.

**With no open window at all** on Linux there is no window to prompt in, and an error box that resolves as if shown would be a silent failure — its whole purpose is last-resort display. So instead the host looks for `zenity`, then `kdialog`, on `PATH` and spawns the first it finds detached with `--error` and (when non-empty) `--title`: the promise resolves as soon as it is spawned, not when the tool's dialog is dismissed, because a detached dialog gives no answer to wait for. If neither tool is available (or spawning it fails), nothing is displayed: the host writes prominent `[gpuijs] showErrorBox: …` lines with the title and content to stderr, and the promise **rejects** with an error saying so — catch it and log it yourself if the stderr text is not enough. A windowed call, and the windowless macOS and Windows alerts, are unaffected and resolve on dismissal as above. This fallback is best-effort last-resort UX, not a guaranteed channel; pass a `Window` if the error must be seen.

### Not provided

The synchronous variants (`showOpenDialogSync`, `showSaveDialogSync`, `showMessageBoxSync` — the host round-trip is asynchronous, so there is nothing honest to return synchronously) and `showCertificateTrustDialog` are not implemented. Every dialog above is the Promise form.

### Reading and writing files

The app runs under Bun, so after a dialog you can use Bun's and Node's file APIs directly:

```tsx
const { filePaths } = await dialog.showOpenDialog({ properties: ["openFile"] })
const text = await Bun.file(filePaths[0]).text()
```

Node APIs (`node:fs`, `node:path`, `node:child_process`), `fetch`, `Bun.file` and `Bun.write` are all available in the app process. There's no sandbox between your UI code and the system.

## `app`

```tsx
import { app } from "@gpuijs/core"

app.on("activate", () => win.focus()) // the Dock icon was clicked
console.log(app.getName())
```

| Member | Description |
| --- | --- |
| `app.name`, `app.getName()` | The app's name. See [Project structure](project.html#package-json). |
| `app.setName(name)` | Changes the name used for later menu labels and `getName()` |
| `app.getPath(name)` | Platform paths for `home`, `temp`, `appData`, `userData`, `cache`, `logs`, `documents`, `downloads`, `desktop`, `music`, `pictures` and `videos` |
| `app.quit()` | Quits the app |
| `app.hide()` | Hides the app (⌘H) |
| `app.show()`, `app.focus()` | Activates the app and brings it to the front |
| `app.isReady()` | Always `true` |
| `app.whenReady()` | A resolved Promise, so Electron-style startup code works unchanged |
| `app.dock.setMenu(menu)`, `app.dock.getMenu()` | The Dock menu. See [Menus](menus.html#dock-menu). |
| `app.dock.setBadge(text)`, `app.dock.getBadge()` | The Dock icon's badge label |
| `app.dock.bounce(type)`, `app.dock.cancelBounce(id)` | Bounces the Dock icon (`"informational"` or `"critical"`) and cancels the request |
| `app.setAsDefaultProtocolClient(scheme)` | Claims a URL scheme for the app and resolves whether it registered. See [Deep links](api.html#deep-links-app-setasdefaultprotocolclient-and-open-url) |

### Events

`app` is a Node `EventEmitter`.

| Event | When |
| --- | --- |
| `activate` | The Dock icon was clicked while the app was running |
| `browser-window-focus` | The window gained focus. Listeners get `(event, window)`. |
| `browser-window-blur` | The window lost focus. Listeners get `(event, window)`. |
| `window-all-closed` | The last native window closed. Without a listener the app quits for backward compatibility. |
| `open-url` | The app was launched with a URL (`scheme://…`). Listeners get `(event, url)`; URLs arriving before the first listener are buffered and flushed to it. There is no single-instance forwarding — a click while the app runs starts a second instance. See [Deep links](api.html#deep-links-app-setasdefaultprotocolclient-and-open-url) |
