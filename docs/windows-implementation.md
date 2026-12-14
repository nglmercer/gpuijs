# gpuijs Windows support — implementation and validation guide (for LLM agents)

> **Audience**: an LLM coding agent running on a **real Windows machine** (Windows 10/11 x64).
> **Goal**: compile, validate, fix and finish Windows support in `gpuijs` so apps like
> `qpwgraph-rs` can replace their native UI with gpuijs cross-platform.
> **Upstream issues**: nglmercer/gpuijs#52 (tray, partially done), nglmercer/gpuijs#53 (Windows support), nglmercer/gpuijs#32 (npm packaging; win32-x64 is the Windows half).

---

## 1. Architecture in one paragraph

gpuijs is a Bun ↔ Rust bridge. The JavaScript app (React/Vue/Solid) runs in **Bun** (the "sidecar") and emits serialized mutation ops; the **Rust host** (`src/main.rs`) renders them natively with a vendored copy of Zed's GPUI (`vendor/gpui`), layout by vendored Taffy (`vendor/taffy`). The two processes talk over platform local IPC: Unix sockets/FIFOs on Unix, **named pipes on Windows** (already implemented in `src/ipc.rs` — JS reaches the same endpoints with `net.connect(path)` / `fs.openSync(path)` because Node/Bun map those onto Windows named pipes transparently). The npm distribution is a core package (`js/`, published as `@gpuijs/core`) plus per-platform optional host packages (`npm/<platform>/`, e.g. `@gpuijs/win32-x64` shipping `gpuijs.exe`); `js/bin/gpuijs.js` resolves the host binary through normal node_modules optional-dependency resolution.

## 2. What already exists in `main` (do NOT rewrite it)

All of this is merged and written but **never compiled or run on a real Windows machine** — treat it as drafted, not verified:

| Area | Files | State |
|---|---|---|
| Windows IPC (named pipes) | `src/ipc.rs` (`#[cfg(windows)]` blocks, `windows_pipe_path`, `PipeServer` handshake in `Write`) | written, untested |
| Windows tray (`Shell_NotifyIcon`, hidden owner window, TaskbarCreated restart, popup menus) | `src/tray/windows.rs`, wired in `src/tray.rs` (`Event::Popup/Restart`) | written, untested |
| Windows toast notifications | `src/notify/windows.rs` (`windows` crate `UI_Notifications` + XML toasts) | written, untested |
| Vendored GPUI Windows platform | `vendor/gpui/src/platform/windows/` — complete DirectX renderer, window, keyboard, clipboard, **menu.rs** (`set_bar`, `popup`), display, dispatcher | upstream Zed code, mature |
| Cargo Windows deps | `Cargo.toml` `[target.'cfg(windows)'.dependencies]` (`windows 0.61`, `windows-registry`, `windows-sys`) | written |
| npm host package skeleton | `npm/win32-x64/package.json` (`@gpuijs/win32-x64`), listed in `js/package.json` optionalDependencies | written |
| Pack/verify script | `scripts/pack-windows.ps1` — stages `gpuijs.exe`, packs both tarballs, installs the smoke app outside the checkout and verifies host resolution + portable packaging | written, untested |
| Smoke app | `scripts/windows-smoke/` — minimal Vue app (`src/main.ts`, `App.vue`) that opens a 520×430 window | written |
| JS host resolution | `js/bin/gpuijs.js` (`findHost`, handles `gpuijs.exe` on `win32`) | written |

## 3. Known missing pieces (this is the actual work)

In rough priority order:

1. **Compile validation** — the crate has never been type-checked for `cfg(windows)`. Expect compile errors in the Windows-only modules (`tray/windows.rs`, `notify/windows.rs`, `ipc.rs` pipe code, `deeplink.rs` unix-cfg fallthroughs). Nothing here has ever been built.
2. **Runtime smoke** — window creation, rendering (DirectX), input, hit-testing, repaint, scrolling, menus, tray, notifications, dialogs, clipboard. Linux/macOS are validated; Windows is completely unvalidated. Linux historically had compositor/repaint/hit-testing bugs — expect a Windows-specific crop and fix them.
3. **Deep links** — `src/deeplink.rs` implements runtime registration on Linux (`.desktop` + `xdg-mime`) and macOS (`register_url_scheme`); there is **no Windows registration path**. Windows needs `HKCU\Software\Classes\<scheme>` registry keys (`URL Protocol` value + `shell\open\command`) — the `windows-registry` crate is already a dependency for exactly this. Note the documented constraint: there is no single-instance forwarding anywhere, so a clicked link starts a fresh instance whose sidecar sees the URL in argv — same semantics as Linux.
4. **`<video>`/`<audio>` playback** — `src/media.rs` is **macOS-only** (AVFoundation). Windows and Linux use `src/media_ffmpeg.rs`, an FFmpeg-executable media backend: video frames, metadata, pause/seek/rate/loop, rendering, and PCM audio output through cpal are implemented. A future native Media Foundation/GStreamer backend or bundled FFmpeg runtime can replace these external dependencies without changing the renderer contract.
5. **`win32-arm64` package** — only `win32-x64` exists. Add `npm/win32-arm64` mirroring x64 once x64 works (needs an ARM64 Windows machine or cross-compile setup).
6. **Publishing** — `scripts/publish.sh` currently builds darwin targets on macOS and publishes any `npm/<platform>` dir whose binary is present. Extend/verify the Windows path and document the release flow. Actual npm publishing needs the repo owner's npm token — do not attempt without it.

## 4. Step-by-step plan for the agent

### Step 0 — environment

- Windows 10/11 x64, Visual Studio 2022 Build Tools (MSVC + Windows SDK), Rust stable (`x86_64-pc-windows-msvc`), Bun for Windows.
- Clone `https://github.com/nglmercer/gpuijs`.
- Do **not** cross-compile from Linux: `ring` requires the real MSVC toolchain and the vendored GPUI Windows platform compiles Windows-specific shader/resource steps (`embed-resource` build dependency).

### Step 1 — first compile

```
cargo check 2>&1 | tee check.log
cargo build 2>&1 | tee build.log
```

Fix every `cfg(windows)` compile error. Suspect areas (verify, don't assume): `src/tray/windows.rs` (windows-crate API drift — it targets `windows 0.61`), `src/notify/windows.rs`, `src/ipc.rs` pipe handshake, any `#[cfg(unix)]`-only helper that needs a Windows twin. Keep fixes minimal and platform-scoped; never weaken Unix cfgs to make Windows compile.

Then run the test suites:

```
cargo test
cd js; bun test
```

### Step 2 — runtime smoke (dev mode)

```
cd scripts/windows-smoke
bun install
bun x gpuijs dev .
# or: node_modules/@gpuijs/core/bin/gpuijs.js dev .
```

A 520×430 native window must appear, render the Vue UI, respond to input. Iterate on every failure.

### Step 3 — validation matrix

Validate **with evidence** (screenshots/screen recordings and logs). Contrast every fix with real runtime behavior before claiming it — do not close anything on compile success alone.

| # | Feature | What to verify |
|---|---|---|
| 1 | Window lifecycle | create/show/hide/close/focus/blur events; close-to-tray semantics when a tray exists |
| 2 | Rendering | no stale frames after focus/maximize/resize; repaint without needing pointer movement (compare Linux issue #47 — it was environmental there, confirm Windows is clean) |
| 3 | Input | typing in inputs doesn't drop/duplicate characters (Linux issue #43 class); no input latency |
| 4 | Hit testing | clicks hit across full padding areas, not just glyph pixels (Linux issue #45 class); clicks correct immediately after layout changes, not against stale geometry (#57 class) |
| 5 | Scrolling | overflow containers scroll with the wheel (Linux #55 class) |
| 6 | Focus | `autofocus` focuses on insertion; `<select>` takes focus on click and its popup works (fixed cross-platform in #60 — verify on Windows) |
| 7 | Menus | `Menu`/`MenuItem` with accelerators (`Ctrl+S` normalization), window menu bar via vendored `windows/menu.rs` `set_bar`, popup menus; check z-order against modal dialogs (Linux #58 class) |
| 8 | Tray | `new Tray(icon)`: icon appears in the notification area, tooltip, context menu clicks reach JS, left-click event, **survives Explorer restarts** (the `TaskbarCreated` re-registration path in `tray/windows.rs` — test with `taskkill /f /im explorer.exe && start explorer.exe` in a controlled way) |
| 9 | Notifications | toast appears, click/close events reach JS, silent mode |
| 10 | Dialogs | open/save file pickers return correct paths |
| 11 | Clipboard | copy/paste text |
| 12 | Deep links | after implementing §3.3: register a scheme, click a `scheme://x` link, fresh instance receives `open-url` with the URL in argv |
| 13 | Resize/DPI | resize behavior, correct scaling at 125%/150% display scaling |

### Step 4 — packaging validation

From a native x64 PowerShell after `cargo build --release`:

```
powershell -File scripts/pack-windows.ps1
```

This stages the exe, packs `@gpuijs/core` + `@gpuijs/win32-x64` tarballs, installs the smoke app **outside the checkout** (so resolution must come from package resolution, not the repo) and verifies the portable build output. Then actually **launch** the produced portable app and re-run the core smoke items against it.

### Step 5 — implement the missing pieces

- **Deep links** (`src/deeplink.rs`): add the `#[cfg(windows)]` registration path using `windows-registry`: create `HKCU\Software\Classes\<scheme>` with `URL Protocol` = empty string and `shell\open\command` = `"<host-or-launcher>" "%1"`. Mirror the Linux design constraints documented in the module header: absolutize every path at registration time; never depend on the launching session's PATH; re-registration merges semantically rather than overwriting conflicting entries. Delivery is argv-only (no single-instance forwarding — same as Linux; document it).
- **win32-arm64**: mirror `npm/win32-x64` once x64 is validated; update `js/package.json` optionalDependencies and `scripts/publish.sh`.
- **Media playback**: only if needed — file the follow-up issue otherwise.

### Step 6 — upstream reporting

- Update nglmercer/gpuijs#53 with the validation matrix results; close only what is runtime-verified.
- Update nglmercer/gpuijs#52 with tray evidence (it is already validated end-to-end on Linux; Windows needs the same).
- Open focused issues for anything deferred (media, arm64, single-instance).

## 5. Rules for the implementing agent

1. **Evidence or it didn't happen.** Every "fixed" claim needs runtime proof on the Windows machine: recording or screenshot + log excerpt. Compile success is never enough. (Project convention from Linux validation: several "fixed upstream" claims turned out to still reproduce when actually run.)
2. **Minimal, platform-scoped diffs.** Windows fixes go in `#[cfg(windows)]` blocks or Windows-only modules; never regress Linux/macOS. Run `cargo test` and `bun test` before every PR.
3. **Don't redesign.** The architecture (IPC shape, ops protocol, menu/tray/notification event flow through the bridge) is deliberate and shared across platforms. Fix within it.
4. **Vendored GPUI is a fork.** `vendor/gpui` carries gpuijs-specific patches (documented in `Cargo.toml` comments). Windows fixes belong in gpuijs's own `src/` whenever possible; patch the vendor tree only when the bug is genuinely in GPUI's Windows platform layer, and document the patch.
5. **No secrets in the repo.** npm publishing tokens are out of scope; leave publishing to the owner.
6. **GPUIJS_PROFILE=1** env var prints per-frame draw/present timing breakdowns — use it when investigating repaint/performance behavior.
7. The pkill self-match trap doesn't apply on Windows, but the equivalent does: don't kill processes by matching command lines containing your own script text.

## 6. Reference: how the pieces connect (read before editing)

- JS API surface (Electron-like): `js/src/native/native.ts` (`Window`, `Menu`, `Tray`, `Notification`, `dialog`, `app`), `js/src/native/menu-bar.ts`, `js/src/native/host.ts`.
- Host op dispatch: `src/main.rs` → `src/native.rs` → platform modules (`tray.rs`, `notify.rs`, `deeplink.rs`).
- Bridge/IPC: `src/ipc.rs` (transport), `src/protocol.rs` (message shapes), `src/render/` (GPUI integration, hitboxes, input dispatch).
- Tray event flow: native callback → `Event::{Click,Popup,Menu,Restart}` → bridge message → JS tray/menu callbacks. Windows tray is app-scoped: callbacks carry command IDs through the same shell bridge as popup menus; JS owns window state.
- Close semantics contract: when a tray exists, closing the window hides it; only explicit tray Quit terminates (see issue #52).
