# Elements

You use ordinary HTML tags, in JSX or Vue templates. Most become CSS boxes, styled and laid out by the host. A few have native behaviour. This page covers how each kind of element renders.

## Boxes

`div`, `section`, `main`, `header`, `nav`, `ul`, `li`, `p`, `h1`–`h6` and the other structural tags are boxes. The built-in UA stylesheet gives them browser defaults:

- Structural and text-block tags are `display: block`. Any other tag is `inline`, as CSS's initial value says.
- `input`, `button`, `select`, `textarea`, `img` and `svg` are `inline-block`.
- `html` sets `font-family: system-ui, sans-serif`, `font-size: 16px`, `line-height: 1.5` and `color: #000`. `body` has an 8px margin.
- `p`, `ul`, `ol`, `blockquote`, `figure` and `pre` get `1em` vertical margins. Headings get their usual sizes and bold weight.
- `a` is blue, underlined and has `cursor: pointer`. `strong`, `b` and `th` are bold, and `em` and `i` are italic. `code` and `pre` use a monospace font.
- `[hidden]`, `head`, `title`, `meta`, `link`, `base`, `template`, `noscript`, `style` and `script` are `display: none`.

The UA stylesheet sits in the lowest cascade layer, so any rule of yours (Tailwind's preflight included) overrides it.

## Text

Text children are drawn by GPUI's text system, with system fonts.

**Paragraphs.** A run of text and plain inline elements (`span`, `strong`, `em`, `a`, `code` and so on) becomes one wrapped paragraph. Inline elements inside it can change `color`, `font-weight`, `font-style` and `text-decoration` (underline, line-through), and those changes become styled runs within the paragraph.

> [!NOTE]
> An inline element with its own `font-size` or `font-family` is laid out as its own inline boxes, at that size and font, rather than as runs of the paragraph. Inside `contenteditable` content it keeps the paragraph's font instead, so the caret and selection stay accurate.

**Inline boxes.** An inline element that's more than styled text (it has a click handler, a background or `:hover` styles, or contains an input or image) makes its line a wrapping row of boxes. Inline boxes don't break across lines.

**White space** collapses as in CSS. `white-space: pre`, `pre-wrap`, `pre-line`, `nowrap` and `break-spaces` are honoured, along with `text-overflow: ellipsis`, `-webkit-line-clamp`, `overflow-wrap`, `word-break`, `letter-spacing`, `word-spacing`, `text-transform` and `text-align`.

**Fonts** come from the system and from `@font-face`. `font-family` lists are matched against installed font names. `-apple-system`, `BlinkMacSystemFont` and `system-ui` map to the system UI font (San Francisco). An `@font-face` registers its font file before the next restyle, under the family name inside the file — so the `@font-face` name and the file's own name must agree, and a face that fails to load is logged once and skipped. Sources can be a local path, a `file:` URL or a `data:` URL; `http(s)` sources are fetched once by the runtime and inlined (the CSS is re-sent when the fetch completes). `woff` (1.0) fonts are decompressed and `woff2` fonts are decoded to sfnt first, both transparently.

## Images

```tsx
<img src="/avatar.png" alt="" className="size-10 rounded-full object-cover" />
```

`<img>` draws PNG, JPEG, WebP, GIF, BMP, TIFF and SVG files. `src` can be a path under `public/`, an absolute file path or an `http(s)` URL (downloaded once and cached). EXIF orientation in JPEG, WebP and TIFF images is applied as browsers do by default, including in `naturalWidth`/`naturalHeight` and intrinsic sizing. `object-fit` and `object-position` are supported, and rounded corners clip the image. See [Images, SVG and assets](assets.html).

## SVG

Inline `<svg>` subtrees are serialized back to SVG markup and rasterized at the window's scale, so they stay sharp. Icons (lucide, tabler, heroicons, MUI icons) and charts (Recharts, MUI X Charts, ApexCharts) render this way. CSS reaches into SVG: `fill`, `stroke`, `currentColor`, `stroke-width`, `stroke-dasharray`, `opacity` and the other presentation properties, `var()` in attributes, and `:hover` on individual shapes.

Pointer events inside an SVG are hit-tested by geometry in JavaScript. `onPointerEnter` on a `<path>` works, and so do `mouseover` listeners on chart marks. See [SVG](assets.html#inline-svg).

## Canvas

`<canvas>` has a working 2D context: `getContext("2d")` draws with Skia ([@napi-rs/canvas](https://github.com/Brooooooklyn/canvas)) in the JS process, and the window shows the result after each task that drew. Text, gradients, `getImageData`, `toDataURL` and `toBlob` work, so Chart.js draws. `width` and `height` set its pixel size and, unless CSS sizes it, its size on screen. A canvas created only to `measureText` costs nothing to show.

`getContext("webgl2")` and `getContext("webgl")` return WebGL 2 and WebGL 1 contexts using desktop OpenGL 4.1 or later: CGL on macOS, EGL 1.5 on Linux, or WGL on Windows. On Linux, WebGL uses the system OpenGL and EGL libraries and can establish an offscreen context on Mesa even without an X11 or Wayland display. On Windows it uses the system `opengl32.dll` by default; `GPUIJS_OPENGL` can name another OpenGL implementation, such as a Mesa `opengl32.dll` for software validation. If the system driver or libraries are unavailable, these calls return `null`. Three.js and PixiJS have a working Linux example in `examples/webgl-demo`. The usual WebGL 1 extensions (vertex array objects, instancing, float textures, depth textures, draw buffers, anisotropic filtering) are there, as is `EXT_color_buffer_float` on WebGL 2. Textures take typed arrays, `ImageData`, other canvases, and loaded `<img>` or `new Image()` sources.

Each frame the canvas drew is read back from the GPU and sent to the window, so a large canvas redrawn every frame costs more than in a browser. Shaders are translated from GLSL ES to desktop GLSL; compile errors name lines of the translated source.

`drawImage` and `createPattern` on a 2D context accept other canvases, Skia images, and loaded DOM images (including `new Image()`). An image still loading is not drawn. Use `image.decode()` when you need to draw without waiting for a `load` handler.

Assigning the `width` or `height` property, changing the corresponding attribute, or changing a framework prop clears the bitmap immediately, even when the assigned attribute is already the same size. Canvas 2D state resets too. Encoding a blank canvas does not select a context type. A zero-area canvas exports `data:,` or a null blob.

## Iframes with an optional provider

An `<iframe>` is an empty layout box by default. GPUiJS bundles no web engine and does not fetch `src` or evaluate `srcdoc`. To display a preview, application code can register a trusted pixel provider and explicitly name it on the element:

```tsx
import { registerIframeProvider } from "@gpuijs/core";
import { createExternalEngineSession } from "./my-provider";

const unregister = registerIframeProvider("preview", {
  allows: (source) => source.kind === "url" &&
    new URL(source.url).origin === "https://preview.example",
  open: ({ source, viewport }, output) =>
    createExternalEngineSession({ source, viewport, ...output }),
});

// Within your app:
<iframe
  title="Preview"
  src="https://preview.example/dashboard"
  data-gpuijs-iframe-provider="preview"
  width={640}
  height={360}
/>;
```

Implement `open` to return a session (or a promise) with a `dispose()` method and, optionally, a `resize({ width, height, devicePixelRatio })` method. Dimensions are in CSS pixels. The initial size comes from the attributes, then the host reports the laid-out size. Call `output.present({ width, height, data })` with straight-alpha RGBA bytes, top row first, up to 4096 pixels per edge and 16 MiB total. The first frame submitted to the host fires `load`. This is not an acknowledgment that the frame was painted. Use `output.fail()` to signal an engine failure. Stop work on `output.signal` abort, even if a session is still opening. GPUiJS disposes and clears old sessions when their source or provider changes, the element unmounts, the window closes, or `unregister()` is called.

Only absolute HTTP(S) URLs without credentials or an explicit `srcdoc` are accepted, and the provider must approve each source. Browser-specific permission attributes like `sandbox` and `allow` are not emulated; frames that request them stay inactive. Run web content in an isolated engine and apply origin, redirect, subresource, and permission rules there. Do not run page scripts in Bun or expose app APIs to page content. The provider itself is trusted application code; this API is not a sandbox for plugins.

This is a **display-only** surface, not a browser browsing context: no `contentWindow`, nested DOM, form/keyboard/pointer forwarding, or `postMessage` emulation. It is meant for previews, not interactive browsing or high-FPS streaming. See `examples/iframe-provider` for a local fixture with an optional external Chromium executable supplied by the app. No engine is installed as part of the demo.

## Video and audio

Set `src` on the element or on its first `<source>`. Local files, `public/` URLs and `http(s)` URLs are accepted; remote ones stream. On macOS, playback uses AVFoundation, which plays MP4/MOV (H.264, HEVC), MP3, AAC, WAV and AIFF, but not WebM or Ogg.

On Windows and Linux, decoding uses the `ffmpeg` and `ffprobe` executables from `PATH` (or `GPUIJS_FFMPEG`/`GPUIJS_FFPROBE`). FFmpeg demuxes/decodes the formats enabled in that installation. gpuijs converts video to full-range BT.601 NV12 frames and decodes audio to interleaved PCM for the platform's default output device through cpal. Linux builds include cpal's PulseAudio host support through a Rust protocol client, so no PulseAudio development package is needed at build time.

`play()`, `pause()`, `currentTime`, `duration`, `paused`, `ended`, `loop`, `autoplay` and `playbackRate` work, and so do the media events (`onPlay`, `onPause`, `onTimeUpdate`, `onLoadedMetadata`, `onEnded`...). `volume` and `muted` control the decoded PCM sent to the output device. If the machine has no output device, visual playback continues silently and the media API does not fail the source. On macOS, `new Audio(url)` plays without being in the page; that remains unavailable on Windows and Linux because detached media elements are not part of the native tree. `canPlayType` is a static browser-compatibility answer and does not probe the local FFmpeg build.

A video is letterboxed in its box (`object-fit: contain`) and is 300×150 until its own size is known. `controls` shows a minimal bar with play/pause, the time and progress. It has no seeking, volume or fullscreen. An `<audio>` without `controls` isn't displayed.

## Form controls

| Element | How it renders |
| --- | --- |
| `<input>` (text-like types) | A native single-line text field. Typing is handled natively and reported with `onChange`. `type="password"` masks with bullets and suppresses copy/cut. |
| `<input type="checkbox">`, `<input type="radio">` | A styleable box. A click toggles it and fires `onChange`, as in a browser. `:checked` matches. |
| `<input type="range">` | A native slider. Dragging or the arrow keys move the thumb and fire `onInput`/`onChange`; `min`/`max`/`step` are honoured and the value is clamped and snapped. |
| `<textarea>` | A native multiline text field. Lines wrap, Enter inserts a newline, and `rows`/`cols` size it. |
| `<select>` + `<option>` / `<optgroup>` | Shows the chosen option. A click opens an option list over the window, and picking one fires `onChange`. |
| `<button>` | A box. Submit buttons submit their form. |
| `<label>` | Clicking it toggles its checkbox or radio, or focuses its text field. |
| `<form>` | `onSubmit` (and Vue's `@submit`, Solid's `onSubmit`) fires for a submit button click, or Enter in a text field. |

[Forms and inputs](forms.html) has the details.

## Details

`<details>` shows only its `<summary>` until it's open. Clicking the summary opens or closes it. `details.open` reads and sets it, and `toggle` (React's `onToggle`) fires once in a later task, with `oldState` and `newState`. Details sharing a `name` form an accordion: opening one closes the others.

## Dialog

`<dialog>` is hidden until it's open. `show()` opens it in place, centered across its container. `showModal()` opens it in the top layer: centered in the window, above every z-index, over a `::backdrop` that keeps the pointer from the page. Style the backdrop with `dialog::backdrop` or Tailwind's `backdrop:` variant.

Opening moves focus to its `autofocus` element, else its first focusable one, and closing gives focus back. Escape fires `cancel` (React's `onCancel`); unless that's cancelled, the dialog closes. `close(value)` sets `returnValue` and fires `close` (`onClose`) in a later task, and `requestClose()` goes through `cancel` first. A submit button in a `<form method="dialog">` closes the dialog with the button's `value`. A click on the backdrop is a click on the dialog itself, so `event.target === dialog` detects a click outside its box. `:modal` and `:open` match.

Modal dialogs stack in document order, not in the order they were opened. Tab moves focus as in a browser and a modal dialog traps the cycle inside itself.

## Editable content

An element with `contentEditable` (or `contenteditable="true"`/`"plaintext-only"`) is edited as in a browser, so rich text editors work: Lexical, TipTap/ProseMirror, and a plain editable `div`. A press places the caret and focuses the element. A drag or Shift+press selects; a double press selects a word and a triple press the block.

Typing, Backspace, Delete (with Option for a word, ⌘ for the line), Enter (a new block; Shift+Enter a `<br>`), the arrow keys, Home/End, ⌘A, and copy, cut and paste each fire a `beforeinput` with the browser's `inputType`. Up and Down keep the caret's original horizontal goal across short lines until another movement or edit resets it. If no listener cancels it, the edit is made, then `input` fires (React's `onInput`). ⌘Z, ⌘B, ⌘I and ⌘U only fire `beforeinput` (`historyUndo`, `formatBold`...), as editors handle those themselves. Input methods (Japanese, Chinese, accents) fire composition events.

The DOM's `Selection`, `Range`, `selectionchange` and `MutationObserver` are real, and work for nodes a library made as well as React's. The window draws the caret and the selected text, in the colors `::selection` sets.

- The clipboard is the system's for plain text. HTML copied in the app is pasted back as HTML, but text pasted from elsewhere arrives as `text/plain` only, and the default paste inserts plain text.
- `range.getBoundingClientRect()` returns the box of the element containing the range's start, not the text's own lines. A toolbar that floats over the selected words sits over its block instead.
- The caret doesn't blink. Text in an inline element with padding, a border or a background (an inline `<code>` chip) can't take the caret.

## Tables

`<table>`, `<thead>`, `<tbody>`, `<tfoot>`, `<tr>`, `<th>`, `<td>` and `<caption>` lay out like a browser table. The table becomes a grid with one track per column, and columns size to their content. `colspan` and `rowspan` work: a spanning cell covers its rows or columns, growing them when its content needs more room (`rowspan="0"` spans to the end of its row group, and spans are clipped at the group boundary). Row-level `:hover` styles don't apply.

## Generated content

`::before` and `::after` with a string `content` generate a box, styled from the element's rules. `content` strings mix `attr()` and `counter()`/`counters()` values, resolved in document order against `counter-reset` and `counter-increment`; image content generates nothing. `::placeholder` takes its `color`, `opacity` and font properties on an empty text field (inheriting the field's color at half opacity when it sets no color), and `::selection` colors selected text in fields and editable content. A list item's `::marker` takes its `color` and font properties for the marker text, and a string `content` re-labels the marker. `::-webkit-scrollbar`, `-thumb` and `-track` style the overlay scrollbars; see [CSS](css.html).

## Links

`<a>` is styled like a link but doesn't navigate anywhere. There's no address bar. Routers that handle clicks themselves, like react-router's `<Link>`, work, because they call `history.pushState` (see [Browser environment: history](environment.html#history-and-location)). An `<a href>` with no click handler does nothing when clicked.

## `<style>`

A `<style>` element the app renders (shadcn's `ChartStyle` renders one) styles the window while it's mounted, after the app's CSS. `<style>` elements libraries append to `document.head` work the same way. See [Styling: CSS-in-JS](styling.html#css-in-js-and-runtime-styles).

## Head elements

Components can render `<title>`, `<meta>` and `<link>` anywhere (React 19 encourages it). gpuijs keeps them in the tree but doesn't display them, and they have no effect. Set the window's title with [`win.setTitle()`](window.html#methods).

## Not supported

These elements have no native behaviour. They render as empty boxes, or as plain containers for their children:

- Dragging out to other apps. In-app HTML5 drag and drop (`draggable`, `onDrag*`) works, and dropping files in from the OS file manager fires the drop sequence with `dataTransfer.files` — see [Events: drag and drop](events.html#drag-and-drop). Pointer-event-based libraries like dnd-kit work too.
