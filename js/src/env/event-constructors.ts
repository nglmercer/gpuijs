// The host's events are plain `Event`s; each subclass claims them by type (Base UI's focus manager
// asks `event instanceof win.KeyboardEvent` as a popup closes), and constructs as an `Event` with
// its init fields. Constructors fill the standard constants libraries read (keyCode, screenX,
// pointer pressure), even when the host only reports the modern subset.
const KEYCODES: Record<string, number> = {
  Backspace: 8,
  Tab: 9,
  Enter: 13,
  Shift: 16,
  Control: 17,
  Alt: 18,
  Pause: 19,
  CapsLock: 20,
  Escape: 27,
  " ": 32,
  PageUp: 33,
  PageDown: 34,
  End: 35,
  Home: 36,
  ArrowLeft: 37,
  ArrowUp: 38,
  ArrowRight: 39,
  ArrowDown: 40,
  Insert: 45,
  Delete: 46,
  Meta: 91,
  ContextMenu: 93,
};
const PUNCTUATION_CODES: Record<string, string> = {
  "-": "Minus",
  "=": "Equal",
  "[": "BracketLeft",
  "]": "BracketRight",
  "\\": "Backslash",
  ";": "Semicolon",
  "'": "Quote",
  "`": "Backquote",
  ",": "Comma",
  ".": "Period",
  "/": "Slash",
};
const keyCodeOf = (key: string | undefined) => {
  if (!key) return 0;
  if (/^F(?:[1-9]|1[0-2])$/.test(key)) return 111 + Number(key.slice(1));
  if (key.length === 1 && /^[A-Za-z0-9]$/.test(key)) return key.toUpperCase().charCodeAt(0);
  return KEYCODES[key] ?? 0;
};
const codeOf = (key: string | undefined) => {
  if (!key) return "";
  if (key === " ") return "Space";
  if (/^[a-z]$/i.test(key)) return `Key${key.toUpperCase()}`;
  if (/^[0-9]$/.test(key)) return `Digit${key}`;
  return PUNCTUATION_CODES[key] ?? key;
};
const modifierKeys: Record<string, string> = { Alt: "altKey", Control: "ctrlKey", Meta: "metaKey", Shift: "shiftKey" };
type ShimEvent = Event & Record<string, unknown>;
type Defaults = Record<string, string | number | boolean | null | readonly unknown[] | ((event: ShimEvent) => unknown)>;
type Init = EventInit & Record<string, unknown>;

const eventClass = (types: RegExp, defaults: Defaults) =>
  class extends Event {
    [field: string]: unknown;

    constructor(type: string, init: Init = {}) {
      super(type, init);
      const { bubbles: _, cancelable: __, composed: ___, ...fields } = init;
      Object.assign(this, fields);
      for (const [name, fallback] of Object.entries(defaults)) {
        if (this[name] === undefined) this[name] = typeof fallback === "function" ? fallback(this) : fallback;
      }
    }
    getModifierState(modifier: string) {
      if (modifier === "AltGraph") return Boolean(this.altGraphKey ?? this.altGraph);
      return Boolean(this[modifierKeys[modifier]]);
    }
    static [Symbol.hasInstance](v: unknown) {
      return Function.prototype[Symbol.hasInstance].call(this, v) || (v instanceof Event && types.test(v.type));
    }
  };
const mouseDefaults: Defaults = {
  altKey: false,
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  button: 0,
  buttons: 0,
  clientX: 0,
  clientY: 0,
  screenX: (e) => e.clientX,
  screenY: (e) => e.clientY,
  movementX: 0,
  movementY: 0,
  detail: (e) => (e.type === "click" ? 1 : e.type === "dblclick" ? 2 : 0),
  relatedTarget: null,
};
const pointerDefaults: Defaults = {
  ...mouseDefaults,
  pointerId: 1,
  width: 1,
  height: 1,
  pressure: (e) => (e.buttons ? 0.5 : 0),
  tangentialPressure: 0,
  tiltX: 0,
  tiltY: 0,
  twist: 0,
  pointerType: "mouse",
  isPrimary: true,
};
const keyboardDefaults: Defaults = {
  altKey: false,
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  code: (e) => codeOf(e.key as string | undefined),
  keyCode: (e) => keyCodeOf(e.key as string | undefined),
  which: (e) => keyCodeOf(e.key as string | undefined),
  location: 0,
  repeat: false,
  isComposing: false,
};
const pointerTypes = /^(pointer|gotpointercapture|lostpointercapture|mouse|click$|dblclick$|auxclick$|contextmenu$|wheel$|drag|drop$)/;
const constructors: readonly [name: string, types: RegExp, defaults: Defaults][] = [
  ["UIEvent", /^(pointer|gotpointercapture|lostpointercapture|mouse|click$|dblclick$|auxclick$|contextmenu$|wheel$|drag|drop$|key|focus|blur$|input$|beforeinput$|touch)/, { detail: 0, view: null }],
  ["MouseEvent", pointerTypes, mouseDefaults],
  ["PointerEvent", /^(pointer|gotpointercapture|lostpointercapture)/, pointerDefaults],
  ["WheelEvent", /^wheel$/, { ...mouseDefaults, deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 }],
  ["DragEvent", /^(drag|drop$)/, { ...mouseDefaults, dataTransfer: null }],
  ["KeyboardEvent", /^key/, keyboardDefaults],
  ["FocusEvent", /^(focus|blur$)/, { relatedTarget: null }],
  ["InputEvent", /^(input|beforeinput)$/, { data: null, inputType: "insertText", isComposing: false }],
  ["ClipboardEvent", /^(copy|cut|paste)$/, { clipboardData: null }],
  ["CompositionEvent", /^composition/, { data: "" }],
  ["TouchEvent", /^touch/, { touches: [], targetTouches: [], changedTouches: [], altKey: false, ctrlKey: false, metaKey: false, shiftKey: false }],
];

// Loaders such as Three.js synthesize download progress while consuming a Fetch stream.
class ProgressEvent extends Event {
  #lengthComputable: boolean;
  #loaded: number;
  #total: number;

  constructor(type: string, init?: ProgressEventInit | null) {
    super(type, init ?? {});
    this.#lengthComputable = Boolean(init?.lengthComputable);
    // ProgressEventInit's counters are Web IDL double, not integral byte counts.
    const number = (value: number | undefined) => {
      const result = value === undefined ? 0 : +value;
      if (!Number.isFinite(result)) throw new TypeError("ProgressEvent counters must be finite");
      return result;
    };
    this.#loaded = number(init?.loaded);
    this.#total = number(init?.total);
  }
  get lengthComputable() { return this.#lengthComputable; }
  get loaded() { return this.#loaded; }
  get total() { return this.#total; }
}

export function installEventConstructors(globals: typeof globalThis) {
  const shim = globals as Record<string, unknown>;
  for (const [name, types, defaults] of constructors) shim[name] ??= eventClass(types, defaults);
  shim.ProgressEvent ??= ProgressEvent;
  // Lexical edits through beforeinput when this method is available.
  globals.InputEvent.prototype.getTargetRanges ??= () => [];
  globals.PointerEvent.prototype.getCoalescedEvents ??= () => [];
}
