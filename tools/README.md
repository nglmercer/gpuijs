# UI verification tools

## Native compatibility lab

Build the host with `cargo build` and run `bun tools/run-compatibility.ts` in a native desktop session. The command opens the [compatibility fixture](../tests/fixtures/compatibility), runs its DOM, CSS and interaction checks, and exits with a failure status when a check fails. Use `--match ResizeObserver` to run matching checks, `--json` for results and stacks, or `GPUIJS_HOST` to select a different host binary. If the renderer stops responding, the CLI reports the last probe it started.

To run the same fixture interactively, use `target/debug/gpuijs tests/fixtures/compatibility/main.ts` and select **Run checks**. Add a case to [probes.ts](../tests/fixtures/compatibility/probes.ts) to reproduce a browser API gap against the native runtime. The automated run also resizes the native window to check media query notifications.

The automated fixture can inject native input through the bench socket. Send an `input` command with `"acknowledge": true` to get a reply after dispatch, then assert the resulting UI state inside the probe. Use `Bench.connect(path, window.id)` to target a specific window. The first window listens at `path`, and each later window appends `.<id>`.

The bench `renderstate` command returns the window's layout frame, whether presentation is held, and how many JavaScript turns explicitly released a hold. It also reports whether native input is queued (`inputPending`) or the host is still waiting for JavaScript to finish processing input (`inputUnsettled`). Reading it leaves the current frame intact.

For an input timing, omit `acknowledge`. The reply reports `drawStartMs`, `presentStartMs`, and `ms` from input injection to GPU completion on platforms that support it. All three times refer to the same frame in the targeted window. A missing measurement returns `ms: null` with a `reason`.

To measure startup, set `GPUIJS_BENCH_STARTUP` alongside `GPUIJS_BENCH_SOCKET` before launch, then send `{"id":1,"cmd":"startup"}` to the window's bench socket. Use an empty value for the window's first frame alone, or an element ID such as `desktop-app-chrome` to also record the first submitted frame with that element mounted. All times are milliseconds from host entry. `windowReceivedMs` records when the protocol reader got the window request, and `windowRequestedMs` records when the UI loop began handling it. The command also reports sidecar spawn, event loop readiness, window open, and draw, submission and GPU completion for the selected frames. A GPU status of `pending` can be polled and `unavailable` indicates the backend has no completion timestamp. The command reads retained measurements without drawing or forcing layout.

For JavaScript-only changes, rebuild the bundle with `cd js && bun run build:embedded`, then run `bun tools/run-compatibility.ts --runtime js/dist/embedded-runtime.js` from the repository root. This loads the new bundle in the existing native host.

The frame capture tools below support comparisons against a real browser at the pixel and geometry level.

## Pointer drag comparison

Run `CHROME_BIN=chromium bun tools/run-drag-comparison.ts` with a built host
and a visible desktop. The same fixture runs in headless Chromium and GPUiJS.
You can run just one engine by adding `native` or `web`. `GPUIJS_HOST` selects an
alternate binary.

The suite checks one-card drags, group drags over other cards, a dense graph,
a geometry read during movement, and a burst of 80 held-button moves with
approximately 1 ms between injections, including an immediate drop while moves
may still be queued. It checks the drop location, unaffected
neighbors, and the raw pointer sample count in GPUiJS. The output directory
contains PNGs during and after each drag and a JSON report. GPUiJS timing
ends at GPU completion. Chromium timing uses the second animation frame
after dispatch as a rendering proxy. The burst's wall time spans injection
through observing the final position in either engine.

## 1. In-host frame capture (no external tools)

`gpuijs bench screenshot <path> [--width W --height H] <page>` renders the
page settled, then reads the frame back from the GPU surface and writes a
PNG. This is the correct capture path: no Xvfb, no compositor screenshot,
no focus/workspace races, works headless on X11/Wayland windows.

Implementation chain (gpuijs):

- `src/bench.rs` – `What::Screenshot { path }`, offscreen `write_png`
  (image crate, PNG only).
- `src/render/benchmark.rs` – bench `screenshot` resolves the page URL, draws one
  settled frame, calls `window.capture_frame()`.
- vendored gpui `window.rs` – `Window::capture_frame` (draw settled, then
  capture) + `PlatformWindow::capture_frame` default `None`.
- vendored gpui `blade_renderer.rs` – `render_scene` extracted from `draw`,
  `capture_rgba`: renders into the surface texture, copies it to a staging
  buffer (`transfer` encoder), un-premultiplies, swaps R/B when format is
  Bgra8.
- Linux Wayland/X11 windows implement `capture_frame`; the headless/default
  platform returns `None` (bench then reports
  `frame capture is not supported on this platform`).

`tools/capture-frame.ts` (Bun) is the wrapper used by scripts and CI: it
spawns the app with `GPUIJS_BENCH_SOCKET`/`GPUIJS_WINDOW_SIZE`, talks the
bench JSON-lines protocol over the Unix socket, collects rects, and asks
for the screenshot. No Python, no Xvfb, no ffmpeg.

## 2. Web-vs-gpuijs comparison

`tools/compare-probe-web.ts` (Bun) renders
`examples/desktop-theme-probe` both ways and reports:

- per-selector geometry deltas (getBoundingClientRect vs bench `rects`),
  sorted by largest absolute delta;
- select text inset measured from both screenshots (first ink column);
- pixel difference (ImageMagick-AE-compatible approximation, see
  `pixelDiff` in the tool) + diff image.

The gpuijs side uses `capture-frame.ts`. The web side launches Brave
headless (`BRAVE_BIN` env, default `brave`) and drives it over plain CDP
(WebSocket): device metrics, navigation, `Runtime.evaluate` for rects,
`Page.captureScreenshot` for the PNG. The built probe is served by
`Bun.serve`. PNG decode/encode is `tools/png.ts` (node:zlib); no
ImageMagick, no Python anywhere.

Outputs: `/tmp/ui-diff-report.json`, `/tmp/ui-diff-{web,gpuijs,diff}.png`.

## Findings from the first full run (probe, 1400x1000)

Overall pixel difference is small (AE normalized 0.026 with the
TypeScript tool; geometry reproduced identically across the earlier
QtWebEngine-based run), but geometry shows two systematic root causes
plus one input-sizing difference:

### A. Taffy absolutely-positioned containing block (root cause, unfixed)

An abspos element inside a static wrapper inside a padded positioned
grandparent lands at the wrapper's content edge in gpuijs, but at the
grandparent's padding box in the browser. Measured on the probe's
`#abspos-child` isolation case: dx = +21.3px (grandparent padding 20px +
border). Same bug shifts the theme radio inputs dx = +5.0px (their
offset parent has 5px padding); the vertical axis was compensated in CSS
(`.gpuijs-native` override in desktop, probe CSS), the horizontal was not.

Root cause: vendored taffy `compute/block.rs` lays out abspos children
against each block's own padding box (`absolute_position_area`) without
skipping static ancestors to the nearest positioned ancestor, per CSS2.1
§9.3. Fix design: thread the containing-block area (size + node) down
through `LayoutInput`/`perform_child_layout`; a positioned node (or the
root) becomes the containing block for its abspos descendants through
static intermediates; the containing block lays those out after in-flow
placement (when intermediate locations are known) and converts
CB-relative placement to parent-relative via the location chain. Block
containers first; flex/grid abspos passes need the same treatment.
Until then the CSS compensation stays, marked as a workaround.

### B. line-height: normal / font metrics (root cause, unfixed)

Every text line is shorter in gpuijs: h2 (15px font) 19px vs 22px web;
button content 12px vs 17px web (button height 18 vs 23 with identical
padding/border). This accumulates into the −18px panel heights and the
−21px drift of elements below the first panels. Two candidate causes:
(1) fontdb selects a different face for the system-ui stack than
fontconfig does in Chromium, with tighter metrics; (2) gpuijs computes
`line-height: normal` differently from the font's ascent+descent+leading.
Next step to separate them: pin `font-family: "DejaVu Sans"` in the probe
for both engines and re-measure a single-line block's height.

### C. Text input width without `size` (probe-specific)

`#dialog-form-counts`: web 182px (default size=20) vs gpuijs 138px (text
width). gpuijs sizes auto-width text inputs to their content; browsers
apply the default `size=20` attribute width. This also explains most of
the modal dialog width delta (−42.7px).

### Verified fixed by measurement

- Select text inset: web 6px, gpuijs 6px (after the 4px minimum left
  inset in the select label layout). Matches; no further tuning needed.

## Hover checks (bench pointer-move probe)

Reproduced with bench `input` moves against a dedicated page (self,
ancestor, child combinator, sibling `+`/`~`, `:is()`, Tailwind
group-is, JS `mouseenter`, DOM menu items, native `<select>` popup):

- **Sibling hover (`#a:hover + #b`, `#c:hover ~ #d`) never applied.**
  Root cause: `ancestor_states` flags any post-combinator `:hover` as
  an ancestor state, but the cascade's group search only walked
  ancestors, so a preceding-sibling trigger was never found. Fixed in
  `src/css/cascade/`: related-element candidates now include
  preceding siblings (of the subject and of each ancestor); only an
  ancestor trigger folds its rules into the subject's own hover style
  (a sibling trigger is not hovered by hovering the subject). Covered
  by `sibling_hover_makes_a_group`; all probe cases pass after the fix.
- Native `<select>` popup option hover works (gpui `.hover` rows);
  the closed select goes through the generic `boxed` builder, so its
  CSS/JS hover uses the same paths as any element (code-verified).
- DOM menu dropdown items (`.mi:hover`): works.
- **Native context menus are unimplemented off macOS.** gpui's
  `PlatformWindow::popup_menu` default is a no-op and only macOS
  overrides it, so `Menu.popup()` silently does nothing on Linux (and
  Windows). Fixing it means implementing platform popup menus
  (Wayland xdg-popup / X11 override window) in vendored gpui.
- **Application menus are stored but never rendered on Linux.**
  `set_menus` keeps them in the Linux platform struct; nothing in gpui
  draws them (`get_menus` has no rendering caller; macOS draws via
  AppKit). Apps that draw their own DOM menu bar (GitHub Desktop's
  `#app-menu-bar`) are unaffected.
- One intermittent first-hover miss in the bench probe's first case
  (passes on repeat) — likely a bench first-paint artifact; not
  reproduced consistently, not confirmed as a product bug.

## Diff colors and changes-list checkboxes (desktop app, bench-driven)

Reproduced in the real desktop app (bench instance on a copied profile,
pointer clicks + pixel sampling + bench `checked` state):

- **Diff context lines painted with the delete background.** Root
  cause: `background: var(--diff-background-color)` in
  `_side-by-side-diff.scss` references a custom property that is never
  defined anywhere. Browsers treat that as invalid at computed-value
  time → `unset` (transparent). gpuijs dropped the declaration from
  the cascade entirely, so the lower-priority deleted-row background
  won (sampled `#450c0f` on context rows). Fixed in
  `src/css/cascade/`: unresolvable `var()` and post-substitution
  parse failures now cancel earlier declarations of the property.
  Covered by `undefined_var_unsets_instead_of_falling_through`;
  verified live (context rows now sample the pane background
  `#24292e`, added rows `#113a1b`). Added-row and token colors were
  otherwise correct; gutter geometry measured sane (line-number cell
  91px total = 35px number formula + 20px check gutter + hunk handle,
  row height 20px).
- **Changes-list checkboxes did not toggle.** Clicks reached the row
  (diff switches) and gpuijs flipped the DOM `checked` and fired
  `change`, but handlers read the pre-toggle value. Root cause:
  activation order. Browsers flip `checked` before dispatching the
  click (legacy pre-activation), and ReactDOM dispatches its synthetic
  `change` during the click, reading the flipped value. gpuijs flipped
  after the click dispatch, so ReactDOM's synthetic `change` (and any
  handler reading `currentTarget.checked` during the click) saw the
  old value. Fixed in `js/src/dom/renderer.ts`: clicks now pre-flip the
  checkable under the target (`flipCheckable`/`preFlip`) before
  dispatch in both the element and document paths, revert when the
  click is canceled, and dispatch `input`/`change` afterwards
  (`postToggle`). Verified live in the desktop app: per-file toggles,
  Include All on/off, and commit-button counts all track correctly
  (one bench-timing flake observed on rapid successive clicks).
