# Forms and inputs

Text fields are native GPUI inputs that live in the host. Checkboxes, radios and buttons are styleable boxes whose behaviour gpuijs carries out in JavaScript, as a browser does.

## Text fields

```tsx
function Search() {
  const [query, setQuery] = useState("")
  return (
    <input
      className="h-9 w-64 rounded-md border px-3 focus-visible:ring-2"
      placeholder="Search…"
      value={query}
      onChange={(e) => setQuery(e.target.value)}
    />
  )
}
```

In Vue, `v-model` works on text fields, checkboxes, radios and `<select>`. In Solid, pair `value` with `onInput`.

Most `<input>` types become a native single-line text field, and every `<textarea>` becomes a native multiline one. Button inputs draw as buttons (below), and `type="hidden"` has no box.

### Typing never waits on JavaScript

The host owns the field's text. A keystroke updates the field and draws it at once, then reports `change` to JavaScript with the new value and an increasing sequence number. If JavaScript is busy rendering, typing still keeps up.

### Controlled and uncontrolled

Both work:

- **Controlled** (`value` + `onChange` in React, `v-model` in Vue, `value` + `onInput` in Solid): the host applies a `value` from the app only if it differs from what the field shows and isn't older than the last edit the field reported. A slow re-render can't roll back characters typed in the meantime or move the cursor.
- **Uncontrolled** (`defaultValue`, or neither): the field keeps what's typed. `ref.current.value` reads it.

Setting `el.value = "..."` from JavaScript (flatpickr does this to show the picked date) updates the field.

### What the field supports

| Feature | Support |
| --- | --- |
| Typing, IME composition, dead keys | Yes, through macOS text input |
| Emoji and symbols palette | Ctrl+Cmd+Space |
| Backspace, Delete | Yes |
| Left, Right, Home, End | Yes |
| Shift+Left, Shift+Right selection | Yes |
| Select all, copy, cut, paste | Cmd+A, Cmd+C, Cmd+X, Cmd+V. Pasted newlines become spaces. |
| Mouse | Click to place the cursor, Shift+click or drag to select |
| `placeholder` | Drawn in `::placeholder`'s style (see below), else in the text color at half opacity |
| `type="password"` | Masked with bullets, as in a browser (see below) |
| `selectionStart`, `selectionEnd`, `selectionDirection`, `setSelectionRange()`, `setRangeText()`, `select()` | Yes, on text-like inputs and textareas (see below) |
| `disabled` | Yes, and `:disabled` matches |
| `readonly` | Focus and selection still work; typing, deletion, paste/cut mutation, undo/redo and number stepping are rejected. As a boolean attribute, even `readonly="false"` is readonly. |
| `:placeholder-shown`, `:focus`, `:focus-visible` | Yes |

### Password fields

`type="password"` shows a bullet (`•`) per character while the value keeps the real text, so caret and selection positions are the value's own. Toggling `type` between `password` and `text` masks and unmasks the same field. Copy and cut are suppressed entirely in a password field: nothing (real text or bullets) reaches the clipboard, and cut deletes nothing.

### Number fields

`type="number"` is a text field with browser-style spinner buttons at its trailing edge (`appearance: none` removes them). Typing is restricted to numeric characters in valid positions (digits, one decimal point, one exponent and signs only where a number can use them). The spinner buttons, ArrowUp/ArrowDown and `stepUp()`/`stepDown()` step the value by `step` (default 1) on the `min` lattice and clamp it to the lattice points inside `min`/`max`; an empty or invalid value starts from zero, clamped into the allowed range. Scripted writes keep valid number spelling exactly and become empty when invalid; while typing, a trailing decimal point reads as its integer and an incomplete exponent reads empty with `validity.badInput`, as in a browser.

### Date fields

`type="date"` uses the browser's value semantics: scripted/default values must be valid `yyyy-mm-dd` calendar dates, invalid writes read empty, `valueAsNumber` is the UTC-midnight timestamp and `valueAsDate` round-trips a `Date`. `stepUp()`/`stepDown()` step in days on the `min` lattice (or the epoch), clamped to `min`/`max`; `step="any"` makes them throw `InvalidStateError`, and constraint validation reports `rangeUnderflow`, `rangeOverflow` and `stepMismatch`.

`month`, `week`, `time` and `datetime-local` have the same scripted-value treatment: strict formats validate calendar dates, ISO week numbers and clock times; invalid writes read empty; `datetime-local` accepts a space separator and normalizes it to `T`; `valueAsNumber` uses each type's browser unit (months, milliseconds or milliseconds since the epoch); `valueAsDate` is exposed where browsers expose one. Their default steps are one month, one week and one minute, and fractional/declared steps use the same lattice and validation rules.

`date`, `time` and `datetime-local` open an internal picker popup from the dropdown indicator at the control's trailing edge, from `showPicker()`, or close with Escape: a month calendar for dates (a day click commits and closes), hour/minute stepper rows for times (each step commits live), and both combined for `datetime-local`. Commits fire `input`/`change` like typing does. Editing is still plain text as well, the calendar always starts on the value's month or today, `month`/`week` have no popups, and `min`/`max` don't constrain the pickers yet.

### File fields

`type="file"` opens the native file chooser when clicked, label-clicked, activated from the keyboard, or sent `showPicker()`/`click()`. `multiple` forwards multi-selection and common `accept` extensions/MIME wildcards filter the chooser. Chosen paths become `File` objects in `input.files` (a `FileList`); their bytes read lazily from disk, like files dropped from the OS, and `FormData` serializes them. `input.value` is the browser's fake path (`C:\fakepath\name`) for the first file, assigning anything except `""` throws `InvalidStateError`, and assigning `""` clears the selection. The control draws a browser-style “Choose File” button plus the chosen filename (or “No file chosen”/“N files”).

### Color fields

`type="color"` draws as a native-style color well: its value is normalized to lowercase `#rrggbb` and invalid or empty writes become `#000000`. The swatch follows scripted value changes, and typing does not edit it. Clicking the well or calling `showPicker()` opens an internal color picker: a saturation/value square over a hue strip (pressing or dragging commits live, as Chrome does), a preview swatch and the hex value. Escape or clicking elsewhere closes it.

### Button inputs

`type="submit"`, `type="reset"` and `type="button"` draw as native buttons rather than editable text fields. Empty submit/reset controls use their browser default labels (“Submit”/“Reset”) unless `value=""` is explicit, labels center in the control, and clicks still carry out form submission/reset activation. Typing does not edit the label.

### Selection

Text-like inputs (`text`, `search`, `url`, `tel`, `password`) and `<textarea>`s expose the browser's selection API. Reads reflect the native caret and selection — what was typed, clicked, or set from script — in JS string (UTF-16) offsets, with `selectionDirection` reporting `"forward"`, `"backward"` or `"none"` (a collapsed caret). `setSelectionRange(start, end, direction)` and `select()` move the native caret and selection at once; the selection is clamped to the value, and an explicit `"backward"` puts the caret at the start. `setRangeText(replacement, start?, end?, selectMode?)` replaces a range (defaulting to the current selection) the way `el.value` assignment does — no `input` event — honouring `maxLength` and the `preserve`/`select`/`start`/`end` modes, and throwing on a readonly or disabled field. Types with no text selection (`range`, `number`, …) read `null` and throw on write, as in a browser. Changing the selection fires `selectionchange` on `document`, once per task.

### Placeholder styling

`::placeholder` rules style an empty field's placeholder text: its `color`, `opacity` and font properties (`font-family`, `font-size`, `font-weight`, `font-style`, …). A rule that sets no color inherits the field's color, dimmed to half opacity by default (unless the rule sets its own `opacity`); a rule that sets a color draws it at full strength. Styling other properties (backgrounds, borders) has no box to draw on and is skipped.

### Limitations

- **`<textarea>` is multiline.** Lines wrap, Enter inserts a newline, and Up/Down move across lines; selection can span rows. `rows` and `cols` size it, and `field-sizing: content` grows it with its content. It has a browser-style resize grip; `resize: both` (the textarea default), `horizontal`/`inline`, `vertical`/`block` and `none` control which axes dragging writes to the inline size.
- **Other input types are text fields.** `date`, `time` and `datetime-local` have browser value/step/validation semantics, edit as plain text and open internal picker popups (calendar, time steppers); `month`/`week` have no popups. `color` has value normalization, a color well and an internal color picker. `file` opens the native chooser and has browser-style chrome; `number` has numeric typing, spinner buttons and keyboard stepping; `password` and `range` have native behaviour, below.

## Checkboxes and radios

```tsx
<label className="flex items-center gap-2">
  <input type="checkbox" checked={done} onChange={(e) => setDone(e.target.checked)} />
  Done
</label>
```

Checkboxes and radios are boxes you style with CSS. A click toggles them, as in a browser:

1. `onClick` runs.
2. Unless `preventDefault()` was called, the input toggles and `onChange` fires. Read the new state from `e.target.checked`.
3. A radio with a `name` unchecks the other **uncontrolled** radios in its group. Controlled radios update when React re-renders.

A controlled input (`checked={...}`) shows what React renders next, as react-dom restores it.

`:checked` matches checked inputs, so sibling selectors like `peer-checked:` in Tailwind work. That's also how "hidden native input plus styled dot" radio patterns work (an `sr-only` input inside a `<label>`).

`input.indeterminate` is an IDL-only property: it never appears as a content attribute. On a checkbox it matches `:indeterminate` and draws the browser-style dash; clicking the checkbox clears it, and a canceled click restores it. On radios the property exists but does not drive `:indeterminate`: an unchecked radio group (same nonempty name, tree and form owner) matches instead, while empty-named radios each form their own group. A `<progress>` without a `value` attribute is also `:indeterminate`; assigning `progress.value` reflects the attribute and removing it makes the progress indeterminate again.

## Range

```tsx
<input type="range" min={0} max={100} step={5} value={volume} onChange={(e) => setVolume(e.target.value)} />
```

The text caret follows `caret-color` (inherited as in CSS); `auto` uses the field's text color. This applies to text inputs, textareas and editable content.

`type="range"` is a native slider: a track filled to a thumb, in the accent color (`accent-color`, else the link blue). Pressing or dragging along it sets the value, and `onInput`/`onChange` fire with the new value in `e.target.value` (Vue's `v-model` and Solid's `onInput` hear the DOM `input` event, as with text fields). The arrow keys step when it has focus (Left/Right and Up/Down), Home and End jump to the limits, and PageUp/PageDown step by ten.

`min`, `max` and `step` work as in a browser (defaults 0, 100 and 1; `step="any"` disables snapping, and the arrows then move by 1). The value is always sanitized — clamped to `[min, max]` and snapped to the step grid — so `el.value` reads back the snapped value, including the largest in-range step when `max` itself is off the grid, and with no value at all it reads the (snapped) midpoint. A `disabled` range is unfocusable and painted grey; a `readOnly` one takes focus but ignores presses and keys. CSS sizes and styles the box as usual; `appearance: none` hides the native track while leaving the thumb, as in Chrome. Vertical sliders (`orient`, writing modes) aren't supported.

## Labels

Clicking a `<label>`:

- With `htmlFor`, it acts on the element with that `id`.
- Otherwise it acts on the first `input`, `select`, `textarea` or `button` inside it.

A checkbox or radio gets clicked (and toggles). A text field gets focus. A button or link inside a label handles its own click.

## Select

```tsx
<select value={size} onChange={(e) => setSize(e.target.value)} className="rounded border px-2 py-1">
  <option value="s">Small</option>
  <option value="m">Medium</option>
  <optgroup label="Big">
    <option value="l">Large</option>
    <option value="xl">Extra large</option>
  </optgroup>
</select>
```

A native `<select>` shows the label of the chosen option. A click opens the option list as an overlay anchored below the select, kept inside the window and drawn above everything else. Picking an option fires `onChange`, with the option's `value` (or its label if it has none) in `e.target.value`. Clicking anywhere else closes the list.

Custom select components (Radix Select, MUI Select, Base UI Select, shadcn's Select) render their own lists and work too.

## Buttons and submitting

```tsx
<form onSubmit={(e) => { e.preventDefault(); save() }}>
  <input name="title" />
  <button>Save</button>            {/* type="submit" by default */}
  <button type="button" onClick={cancel}>Cancel</button>
</form>
```

A form is submitted when:

- a submit button is clicked (a `<button>` without `type`, or with `type="submit"`), unless the button is disabled; or
- Enter is pressed in a text field inside it.

The form is the button's `form` attribute (a form `id`), or its nearest `<form>` ancestor. Submitting dispatches a `submit` event to every framework alike: Vue's `@submit` and Solid's `onSubmit` (DOM listeners and delegated handlers) hear it, then React's `onSubmit` runs — in that order, and a DOM handler calling `preventDefault()` is seen by the React one. There's no page to navigate, so calling `preventDefault()` is harmless but not needed (except in a `<form method="dialog">`, where it cancels the close).

`new FormData(form)` reads the form's named, enabled inputs, selects and textareas. `form.elements` is the live list of the form's controls, indexable by position or `name` (with `namedItem`).

### Constraint validation

Before a submit fires, the form validates as a browser does: an invalid control blocks the submission, hears `invalid` (React `onInvalid` too) and the first one takes focus — unless the form has `noValidate` or the submitter `formNoValidate`. Controls expose `validity`, `validationMessage`, `willValidate`, `checkValidity()`, `reportValidity()` and `setCustomValidity()`; forms expose `checkValidity()`, `reportValidity()` and `requestSubmit()`. `required`, `type="email"`/`"url"`, `pattern`, `minLength`/`maxLength` and `min`/`max`/`step` on numbers are checked; date constraints aren't yet, and there is no native validation bubble — `reportValidity` is `checkValidity` plus focus.

## Form libraries

Libraries that keep field values in framework state work: TanStack Form (the `next-shadcn-dashboard` example uses it), and react-hook-form through `Controller` or controlled inputs; its validation resolver path can read `validity` and `form.elements` now.

zod validation works. The browser environment defines `FileList` and `HTMLFormElement` classes so zod's `instanceof` checks don't throw.
