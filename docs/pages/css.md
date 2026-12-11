# CSS support

The host parses CSS with [lightningcss](https://lightningcss.dev), matches selectors against the native tree, and maps computed values onto GPUI styles. This page lists what's supported. Anything not listed is skipped, and the host prints `[gpuijs] unsupported css: …` the first time it meets it.

## The cascade

| Feature | Support |
| --- | --- |
| Specificity and source order | Yes |
| `!important` | Yes, including against inline styles |
| Inline styles (`style` prop, `el.style`) | Yes |
| Cascade layers (`@layer`, statements and blocks, nested) | Yes. Unlayered rules beat every layer, and the UA stylesheet sits in the lowest. |
| Inheritance | Yes: `color`, `color-scheme`, `accent-color`, `caret-color`, the font properties, `line-height`, `letter-spacing`, `text-align`, `white-space`, `text-transform`, `pointer-events`, custom properties and `::selection`'s colors inherit |
| `inherit`, `initial`, `unset`, `revert` | Yes |
| Custom properties and `var()` with fallbacks | Yes, including nested fallbacks. Cycles resolve to the fallback. |
| `@property` | Yes: `inherits` and `initial-value` are honoured |
| CSS nesting (`&`) | Yes, lowered at parse time |
| `@import` | Not at runtime. The CLI bundles imports before the host sees the CSS. |

## At-rules

| Rule | Support |
| --- | --- |
| `@media` | `width`, `height`, `min-*`/`max-*` and range syntax (`(width >= 768px)`), `prefers-color-scheme` (follows the system appearance — macOS, or on Linux the desktop color scheme — live), `prefers-reduced-motion` (`no-preference` matches), `hover: hover`, `pointer: fine` (and the `any-` forms), `color`. `and`, `or`, `not` and `only` work, and `em`/`rem` resolve against 16px. |
| `@container` | Size conditions against the nearest container (or the nearest one with that name). The window size stands in before the first layout. |
| `@supports` | Evaluated: a declaration is supported when lightningcss can parse it into a typed value |
| `@layer` | Yes |
| `@keyframes` | Yes. The last definition of a name wins. |
| `@property` | Yes |
| `@font-face` | Yes, for local fonts. The `url()`s in `src` are tried in order until one loads, and registered with the text system before the next restyle: a file path or `file:` URL (resolved as for CSS `url()` images: under `public/`, else as a path), or a `data:` URL. `woff` (1.0) fonts are decompressed to sfnt first; `woff2` fonts are decoded to sfnt by the runtime (the decoder is bundled) before registration. `local()` sources and `embedded-opentype`/`svg` formats are skipped. `http(s)` fonts are fetched once by the runtime and inlined as `data:` URLs — the CSS is re-sent when a fetch completes, so text may swap in a frame later; a failed fetch falls through to the next `src`. The `font-family` name must match the font file's own family name — a renamed face can't be aliased — and weight/style come from the file, matched within the family as usual. A face inside `@media` registers only when the window matches at registration (resizing to match registers it later; registered faces aren't unregistered). Faces in `<svg>` markup don't apply. |
| `@page`, `@counter-style`, `@namespace` | No |

## Selectors

| Selector | Support |
| --- | --- |
| Type, `.class`, `#id`, `*` | Yes |
| Attribute selectors: `[a]`, `[a=v]`, `[a~=v]`, `[a\|=v]`, `[a^=v]`, `[a$=v]`, `[a*=v]`, `i`/`s` flags | Yes. See [which attributes the host sees](#attributes-in-selectors). |
| Combinators: descendant, `>`, `+`, `~` | Yes |
| `:is()`, `:where()`, `:not()` | Yes |
| `:has()` | On the subject: `:has(x)`, `:has(> x)`, `:has(+ x)`, `:has(~ x)` and longer relative selectors. Not nested inside another pseudo-class. |
| `:nth-child()`, `:nth-last-child()`, `:nth-of-type()`, `:nth-last-of-type()`, `:first-child`, `:last-child`, `:only-child`, `:first-of-type`, `:last-of-type`, `:only-of-type` | Yes. `:nth-child(… of S)` isn't supported. |
| `:root`, `:empty` | Yes |
| `:hover`, `:active` | Yes, applied natively without JavaScript. `:hover` on an ancestor works (`.group:hover .x`). |
| `:focus`, `:focus-within`, `:focus-visible` | Yes |
| `:disabled`, `:enabled` | On `input`, `button`, `select` and `textarea` |
| `:checked` | On checkboxes and radios |
| `:placeholder-shown` | Yes |
| `:link`, `:any-link` | `<a>` with an `href` |
| `:dir()` | Always `ltr` for now |
| `:visited`, `:target`, `:invalid`, `:required` and other states | Never match |
| `::before`, `::after` | Yes, with string `content` |
| `::placeholder` | Yes: its `color`, `opacity` and font properties, for an empty text field's placeholder text. With no color it inherits the field's color at half opacity |
| `::selection` | Yes: its `color` and `background-color`, for selected text in text fields and `contenteditable` content. Inherited like `color`, so a rule on an ancestor styles selected text below it. Other properties (such as `text-shadow`) aren't applied |
| `::marker` | Yes: its `color` and font properties style the list item's marker text, and a string `content` re-labels the marker |
| `::-webkit-scrollbar`, `::-webkit-scrollbar-thumb`, `::-webkit-scrollbar-track` | Yes: bar thickness, thumb color and radius, track color, for the overlay scrollbars |
| Other pseudo-elements | Skipped. `::backdrop` styles a modal dialog's backdrop; see [Elements](elements.html#dialog) |

Selectors that the matcher can't evaluate are skipped whole, not misapplied: `:nth-col()`, `:nth-child(… of …)` and `&` outside a nested rule.

### Attributes in selectors

The host sees these attributes: `id`, `class`, `role`, `type`, `name`, `href`, `title`, `for`, `colspan`, `rowspan`, `disabled`, `hidden`, `checked`, and every attribute whose name contains a hyphen (`data-*`, `aria-*`, and custom ones like cmdk's `cmdk-item`). Inside SVG, every attribute is passed through.

Others, like `value`, `placeholder`, `alt` and `dir`, aren't available to attribute selectors.

## Values

| Kind | Support |
| --- | --- |
| Lengths | `px`, `rem` (16px), `em`, `%`, `ch`, `vw`, `vh`, `vmin`, `vmax`, `svh`/`lvh`/`dvh` and friends (all the window size), `pt`, `in`, `cm`, `mm` |
| Math | `calc()` (lengths mixed with percentages), `min()`, `max()`, `clamp()`, `abs()` |
| Colors | Named colors, hex, `rgb()`, `hsl()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`, `color()`, `color-mix()`, `currentColor`, `transparent`, `light-dark()` (dark only when the element's used `color-scheme` includes dark; `normal` is light) |
| Angles and times | `deg`, `rad`, `grad`, `turn`, `s`, `ms` |
| Easing | `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, `cubic-bezier()`, `steps()` |

## Properties

### Box model and sizing

| Property | Notes |
| --- | --- |
| `width`, `height`, `min-*`, `max-*` (and logical `inline-size`, `block-size`, ...) | `auto`, lengths and `stretch`. `min-content`, `max-content` and `fit-content` widths size to content. |
| `margin-*`, `padding-*` (and logical forms) | Including `auto` margins |
| `border-*-width`, `border-*-style`, `border-*-color` | `solid`. `dashed` and `dotted` draw dashed. `double`, `groove` and the rest draw solid. A side with `none` or `hidden` isn't drawn. |
| `border-*-radius` (and logical forms) | Yes |
| `box-sizing` | Always `border-box` |
| `aspect-ratio` | Yes |
| `overflow`, `overflow-x`, `overflow-y` | `visible`, `hidden`, `clip`, `scroll`, `auto`. Clipping one axis clips both. A box that overflows on a `scroll`/`auto` axis paints an overlay scrollbar thumb on that axis; see [Scrolling](layout.html#scrolling). |
| `scrollbar-width` | `auto` (a 10px overlay thumb), `thin` (6px), `none` (no thumb painted; scrolling still works). Inherited. |
| `scrollbar-color` | `auto`, or `<thumb-color> <track-color>`: the thumb takes the first color, and a track in the second is painted behind it (overlay scrollbars normally have none). With `auto` the thumb is a translucent gray that follows the element's used `color-scheme` (a lighter gray in a dark scheme). Inherited. |
| `::-webkit-scrollbar` | The bar pseudo's `width`/`height` set the overlay thickness per axis (`width: 0` or `display: none` hides the bars), `::-webkit-scrollbar-thumb`'s `background` and `border-radius` style the thumb, `::-webkit-scrollbar-track`'s `background` paints the track. Values they don't set fall back to `scrollbar-width`/`scrollbar-color` and the defaults; buttons, track pieces and corners aren't painted, so their rules do nothing. |
| `visibility` | `visible`, and `hidden` (`collapse` acts as `hidden`) |

### Layout

| Property | Notes |
| --- | --- |
| `display` | `block`, `inline`, `inline-block`, `flex`, `inline-flex`, `grid`, `inline-grid`, `flow-root`, `none`, `contents`, table values, `-webkit-box`. See [Layout](layout.html#layout-modes). |
| `position` | `static`, `relative`, `absolute`, `fixed`, `sticky`. Sticky with a length `top` (px, rem, em, … — not a percentage) sticks at that offset inside its scroll container while scrolling; `bottom`, `left` and `right` don't stick, and the box isn't held inside its containing block. |
| `top`, `right`, `bottom`, `left`, `inset` (and logical forms) | Yes |
| `z-index` | Yes |
| `flex-direction`, `flex-wrap`, `flex-grow`, `flex-shrink`, `flex-basis`, `flex`, `flex-flow` | Yes |
| `align-items`, `align-self`, `align-content`, `justify-content`, `justify-items`, `justify-self`, `place-*` | Yes |
| `gap`, `row-gap`, `column-gap` | Yes |
| `order` | Yes |
| `grid-template-columns`, `grid-template-rows`, `grid-template-areas`, `grid-template` | Track sizes, `fr`, `minmax()`, `repeat()` with `auto-fill`/`auto-fit`, named lines and areas |
| `grid-auto-columns`, `grid-auto-rows`, `grid-auto-flow` | Including `dense` |
| `grid-column`, `grid-row`, `grid-area` and their longhands | Lines, spans and area names |
| `container-type`, `container-name`, `container` | Yes |

### Text and fonts

| Property | Notes |
| --- | --- |
| `color` | Yes |
| `color-scheme` | `normal`, `light`, `dark`, `light dark` (an `only` is accepted and changes nothing). Inherited. One scheme alone pins the used scheme — `light-dark()`, the system colors, the UA defaults for form controls and `dialog`, and an uncolored scrollbar thumb resolve against it however the system is set; `light dark` follows the system appearance, while `normal` (no scheme) stays light until the element opts in with `dark` or `light dark` |
| `font-family` | Installed fonts, including on an inline span inside a paragraph (it lays out as its own inline boxes, as a span of another size does). `system-ui`, `-apple-system` and `BlinkMacSystemFont` map to the system UI font. |
| `font-size`, `font-weight`, `font-style` | Yes |
| `line-height` | Numbers, lengths and percentages |
| `text-align` | `left`, `right`, `center`, `start`, `end`. `justify` aligns left. |
| `text-decoration-line`, `-color`, `-style`, `-thickness` | `underline` and `line-through`, with `wavy` drawn wavy. Dotted, dashed and double lines draw solid. |
| `text-transform` | `uppercase`, `lowercase`, `capitalize` |
| `text-overflow` | `ellipsis` and `clip` |
| `white-space` | `normal`, `nowrap`, `pre`, `pre-wrap`, `pre-line`, `break-spaces` |
| `overflow-wrap`, `word-wrap`, `word-break` | `overflow-wrap: break-word` and `anywhere`, `word-break: break-all` and `break-word` |
| `letter-spacing`, `word-spacing` | Yes |
| `font-variant-caps` | OpenType small/petite/unicase/titling caps features; unlike a browser, lowercase is not scaled into synthetic small caps when the font lacks the feature |
| `-webkit-line-clamp`, `line-clamp` | Yes, with `display: -webkit-box` and `-webkit-box-orient: vertical` |
| `font-variant-numeric` | `tabular-nums`, `proportional-nums`, `lining-nums`, `oldstyle-nums`, `diagonal-fractions`, `stacked-fractions`, `ordinal`, `slashed-zero`, as OpenType features |
| `font-feature-settings` | Yes |
| `content` | A string, on `::before` and `::after` |

### Backgrounds and borders

| Property | Notes |
| --- | --- |
| `background-color` | Yes |
| `background-image` | `url()` of a local, `file:`, `data:` or downloaded remote image, `linear-gradient()` (any angle or corner direction; up to sixteen stops, more resampled to sixteen keeping the first, the last and hard stops), `radial-gradient()`, `conic-gradient()`, and repeating gradients. Interpolation hints between stops are approximated with extra stops. Radial gradients draw from the center at `farthest-corner` size; other positions or sizes draw at the center |
| `background-size` | Explicit lengths and percentages for gradient layers; `cover`, `contain`, `100% 100%`, `auto` for `url()` images |
| `background-position` | Keywords, lengths, percentages |
| `box-shadow` | Multiple shadows, `inset` shadows, spread, blur. Animatable. |
| `text-indent` | Yes: px/em/rem indents the block's first formatted line (negative outdents, so hanging indents work with padding). Percentages (of the containing block) and the `each-line`/`hanging` keywords aren't supported |
| `vertical-align` | Inline: `sub`/`super` shifts as in a browser, `middle` approximated as a constant lift, lengths raise or lower by their px; `top`/`bottom` draw on the baseline. Table cells: `middle`/`bottom` align the cell's content |
| `outline`, `outline-width`, `outline-style`, `outline-color`, `outline-offset` | Drawn as a ring outside the border |

Radial gradients at other positions or sizes draw at the center, at farthest-corner size. `background-origin` applies; `background-attachment` is accepted and ignored.

`background-clip: text` clips a linear gradient to the text: each glyph takes the color where it projects onto the gradient line, exactly as a browser's for horizontal and diagonal gradients. Shortcut: the tint is uniform within one glyph, so a vertical gradient on a single line of text draws in one color per line (variation across lines is exact); backgrounds that aren't linear gradients (radial, conic, images) draw the text in the background's middle color.

Repeated gradient layers keep their tile grid anchored to `background-position` and draw only tiles that intersect the current window and ancestor clip. This lets a large scrolling canvas use a small dot pattern without painting the hidden area. If more than 8,192 tiles of one gradient layer are visible at once, GPUiJS skips that layer and leaves its background color and other layers intact. Use larger tiles or a smaller clipped area for very dense patterns.

`background-repeat` tiles url() images at their natural size on each repeated axis (`repeat`, `repeat-x`, `repeat-y`, `no-repeat`), the grid anchored at `background-position` like a browser's. Shortcuts: tiling ignores `background-size` (tiles stay natural-size) and `space`/`round` behave as plain `repeat`; tiles clip square even inside a rounded box.

### Effects

| Property | Notes |
| --- | --- |
| `opacity` | Group opacity. A translucent box with children is composited once, as in a browser. |
| `filter` | `blur()`, `brightness()`, `contrast()`, `grayscale()`, `hue-rotate()`, `invert()`, `opacity()`, `saturate()`, `sepia()`, composed into one color matrix. `drop-shadow()` (the first one: offset, blur, color) renders on both backends. `url()` isn't supported. |
| `backdrop-filter` | `blur()`: what's behind the box is blurred under its background. Other functions are skipped. |
| `clip-path` | `circle()`, `ellipse()`, `polygon()` (up to 32 points) and `inset(... round ...)` clip the box and its contents — children, shadows and `<img>`s included: the box paints as one offscreen group and is clipped as it composites, so nested clips compound. `inset(50%)` or more hides the box (Tailwind's `sr-only`). `calc()` polygon points, reference boxes other than the border box (the border box is used) and `url()` references aren't supported. Areas the shape cuts away still take pointer hits: hit-testing uses the box, not the shape. |
| `mask-image` | A `linear-gradient()` masks the box and its contents, composited like `clip-path` — the usual fade-out (`linear-gradient(to bottom, #000 70%, transparent)` on a scrollable list works). Percentage stops only, up to eight (more are resampled keeping the first and last); `mask-mode: luminance` masks by luminance × alpha instead of alpha. Length stops, radial/conic/repeating gradients, multiple layers and the `mask` shorthand are skipped, and areas the mask fades away still take hits. A `url()` keeps its older meaning: an SVG glyph tinted with the element's background color, for an otherwise empty icon box. |
| `mix-blend-mode` | `normal`, `multiply`, `screen`, `overlay`, `darken`, `lighten`, `color-dodge`, `color-burn`, `hard-light`, `soft-light`, `difference`, `exclusion`, `hue`, `saturation`, `color` and `luminosity`. The box paints as one group and blends with what's behind it inside the nearest isolated group (an ancestor with `opacity` below 1, a `filter` or a transform — or the page). `plus-darker` and `plus-lighter` fall back to `normal`. |

### Transforms

| Property | Notes |
| --- | --- |
| `transform` | `translate*()`, `rotate()`/`rotateZ()`, `scale*()`, `skew*()` and invertible 2D `matrix()`, including lists of them. Translations in `px`, `%` or mixed `calc()`. `translate3d()` and `scale3d()` keep their 2D part, and `translateZ()`/`perspective()` are ignored. `rotateX()`/`rotateY()` and real 3D matrices aren't supported. Hit-testing follows transforms, so hover and clicks land where the box is painted, and caret placement and selection drags inside a transformed input or editable use the painted position. Event coordinates (`clientX`/`clientY`) stay in window coordinates, as in a browser. |
| `translate`, `rotate`, `scale` | Yes, composed with `transform` as CSS composes them |
| `transform-origin` | Keywords, lengths and percentages |

A list composes as translate, rotate, scale, then any translate that came after a rotation (moving along the rotated axes). Rotations and scales in one list are each summed into one.

### Transitions and animations

| Property | Notes |
| --- | --- |
| `transition`, `transition-property`, `-duration`, `-delay`, `-timing-function` | Animates colors, `opacity`, `box-shadow`, transforms, and px `width`/`height`/insets. See [Styling](styling.html#transitions-and-animations). |
| `animation`, `animation-name`, `-duration`, `-delay`, `-timing-function`, `-iteration-count`, `-direction`, `-fill-mode`, `-play-state` | Yes |
| `animation-timeline`, `animation-range-*`, `animation-composition` | Accepted. Animations run on time. |

### Interaction

| Property | Notes |
| --- | --- |
| `cursor` | `auto`, `default`, `none`, `pointer`, `text`, `vertical-text`, `crosshair`, `copy`, `alias`, `context-menu`, `no-drop`, `not-allowed`, `grab`, `grabbing`, `col-resize`, `row-resize`, and the `n`/`e`/`s`/`w`/`ne`/`nw`/`se`/`sw`/`ew`/`ns`/`nesw`/`nwse-resize` cursors |
| `pointer-events` | `none` (inherited) lets presses and hover pass through. `auto` restores them. |
| `caret-color` | Colors the caret in text fields and editable content, including inheritance and `currentColor`; `auto` uses the text color without a browser's contrast adjustment |
| `app-region`, `-webkit-app-region` | `drag` and `no-drag`, for [custom title bars](title-bar.html) |

### Images

| Property | Notes |
| --- | --- |
| `object-fit` | `fill`, `contain`, `cover`, `none`, `scale-down` |
| `object-position` | Yes |

### SVG

`fill`, `stroke`, `fill-opacity`, `fill-rule`, `stroke-opacity`, `stroke-width`, `stroke-linecap`, `stroke-linejoin`, `stroke-dasharray`, `stroke-dashoffset`, `shape-rendering`, `text-anchor` and `dominant-baseline` apply to SVG elements, winning over their attributes. See [Images, SVG and assets](assets.html#css-inside-svg).

### Accepted and ignored

These parse without a warning but change nothing. Most have no effect in gpuijs, or are always effectively on:

`box-sizing`, `appearance`, `user-select`, `resize`, `text-align-last`, `text-size-adjust`, `text-rendering`, `tab-size`, `list-style-*`, `print-color-adjust`, `background-origin`, `background-attachment`, `border-spacing: 0`, `font-stretch: normal`, and the old `-webkit-box-*` and `-ms-flex-*` spellings that Emotion writes next to standard flexbox.

## Known gaps

The main things missing, in rough order of how often apps hit them:

1. Real 3D transforms and singular `matrix()` transforms.
2. Vertical `writing-mode` and multi-column layout (`columns`, `column-width`, `column-count`); both need layout-engine support beyond the current block/flex/grid model.
3. `mask` beyond a linear-gradient `mask-image` (mask images, multiple layers and the shorthand), and `clip-path: url()` shapes.
4. `::-webkit-scrollbar-button`/`-track-piece`/`-corner` styling (the bar, thumb and track pseudos do style the host-painted overlay scrollbars).
