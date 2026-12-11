import type { Props } from "./props.ts";

interface Control {
  tag?: string;
  props?: Props;
  getAttribute?(name: string): string | null;
}

interface ControlTree<Node> {
  tag?: string;
  svg?: boolean;
  parent?: Node | null;
  kids?: readonly Node[];
  getAttribute(name: string): string | null;
}

export function disabledForForm<Node extends ControlTree<Node>>(control: Node): boolean {
  if (control.getAttribute("disabled") !== null) return true;
  let branch = control;
  for (let parent = control.parent; parent; parent = parent.parent) {
    if (parent.tag === "fieldset" && parent.getAttribute("disabled") !== null) {
      const legend = parent.kids?.find((child) => child.tag === "legend");
      if (branch !== legend) return true;
    }
    branch = parent;
  }
  return false;
}

export function optionDisabled<Node extends ControlTree<Node>>(option: Node): boolean {
  if (option.getAttribute("disabled") !== null) return true;
  for (let parent = option.parent; parent; parent = parent.parent) {
    switch (parent.tag) {
      case "select": case "datalist": case "hr": case "option": return false;
      case "optgroup": return parent.getAttribute("disabled") !== null;
    }
  }
  return false;
}

function nearestSelect<Node extends ControlTree<Node>>(node: Node): Node | undefined {
  let inGroup = false;
  for (let parent = node.parent; parent; parent = parent.parent) {
    switch (parent.tag) {
      case "select": return parent;
      case "datalist": case "hr": case "option": case "selectedcontent": return;
      case "optgroup":
        if (inGroup) return;
        inGroup = true;
        break;
    }
  }
}

/** Whether an HTML element participates in :disabled and :enabled, and its current state. */
export function disabledState<Node extends ControlTree<Node>>(node: Node): boolean | undefined {
  if (node.svg) return;
  switch (node.tag) {
    case "button": case "input": case "select": case "textarea": case "fieldset":
      return disabledForForm(node);
    case "optgroup": case "option": {
      const disabled = node.tag === "option" ? optionDisabled(node) : node.getAttribute("disabled") !== null;
      const select = nearestSelect(node);
      return disabled || (select !== undefined && disabledForForm(select));
    }
  }
}

/** A click inside a control can come from its rendered label or icon. Fieldsets themselves
 * never block clicks on their other contents, including controls in the first legend. */
export function disabledClickTarget<Node extends ControlTree<Node>>(node: Node): boolean {
  for (let element: Node | null | undefined = node; element; element = element.parent) {
    switch (element.tag) {
      case "button": case "input": case "select": case "textarea": case "option":
        return disabledState(element) === true;
    }
  }
  return false;
}

// Text selection (`selectionStart`/`setSelectionRange()`/…) and range-value sanitization,
// shared by the control accessors on `HostNode` below. Offsets are JS string (UTF-16) units,
// as the DOM's are; the host converts to and from its byte offsets.
export function inputTypeOf(n: Control) {
  // HTML input types are ASCII case-insensitive (`type="Range"` is a slider); the host
  // trims too, so normalize the same way everywhere a type is checked.
  return String(n.props?.type ?? n.getAttribute?.("type") ?? "text").trim().toLowerCase();
}
const SELECTION_TYPES = new Set(["text", "search", "url", "tel", "password"]);
export function selectionSupported(n: Control) {
  return n.tag === "textarea" || (n.tag === "input" && SELECTION_TYPES.has(inputTypeOf(n)));
}
export const isRangeInput = (n: Control) => n.tag === "input" && inputTypeOf(n) === "range";
export const isFileInput = (n: Control) => n.tag === "input" && inputTypeOf(n) === "file";

function treeRoot<Node extends ControlTree<Node>>(node: Node): Node {
  while (node.parent) node = node.parent;
  return node;
}

function subtreeOf<Node extends ControlTree<Node>>(root: Node): Node[] {
  return [root, ...(root.kids ?? []).filter((child) => child.tag).flatMap(subtreeOf)];
}

/** The form owner radio grouping uses: a `form` attribute's form in the same tree when connected,
 * else the nearest form ancestor. Mirrors `createForms`' owner rules without needing live ids. */
export function formOwnerOf<Node extends ControlTree<Node> & { isConnected?: boolean }>(node: Node): Node | null {
  const id = node.getAttribute("form");
  if (id !== null && node.isConnected) {
    if (!id) return null;
    const owner = subtreeOf(treeRoot(node)).find((candidate) => candidate.getAttribute("id") === id);
    return owner?.tag === "form" ? owner : null;
  }
  for (let parent = node.parent; parent; parent = parent.parent) if (parent.tag === "form") return parent;
  return null;
}

/** `:indeterminate` for a radio is a group state: no checked radio with the same nonempty
 * name, tree root and form owner. Empty-named radios are each their own group. */
export function radioGroupUnchecked<Node extends ControlTree<Node> & { isConnected?: boolean; checked?: boolean; props?: Props }>(node: Node): boolean {
  if (node.tag !== "input" || inputTypeOf(node) !== "radio") return false;
  const name = node.getAttribute("name");
  if (!name) return !node.checked;
  const owner = formOwnerOf(node);
  const group = subtreeOf(treeRoot(node)).filter((candidate) =>
    candidate.tag === "input" && inputTypeOf(candidate) === "radio" &&
    candidate.getAttribute("name") === name && formOwnerOf(candidate) === owner,
  );
  return !group.some((candidate) => candidate.checked);
}
export function rangeSpecOf(n: Control) {
  const num = (k: string, d: number) => {
    const raw = n.props?.[k] ?? n.getAttribute?.(k);
    if (raw == null || raw === "") return d;
    const v = Number(raw);
    return Number.isFinite(v) ? v : d;
  };
  const min = num("min", 0);
  let max = num("max", 100);
  if (max < min) max = min;
  const stepRaw = n.props?.step ?? n.getAttribute?.("step");
  const step = stepRaw != null && String(stepRaw).trim().toLowerCase() === "any" ? null : Number.isFinite(Number(stepRaw)) && Number(stepRaw) > 0 ? Number(stepRaw) : 1;
  return { min, max, step };
}
// HTML's floating-point number syntax as Chrome applies it to `input type=number` values:
// no leading plus or whitespace; `4.` is invalid, though `4.e2` is accepted.
const NUMBER_VALUE = /^-?(?:(?:\d+(?:\.\d+)?|\.\d+)(?:[eE][+-]?\d+)?|\d+\.[eE][+-]?\d+)$/;
/** A scripted number-input value write: invalid input becomes the empty string, while valid
 * input keeps its exact spelling (`04`, `4.0` and `1e2` don't canonicalize). */
export function sanitizeNumberValue(raw: unknown) {
  const text = String(raw);
  return NUMBER_VALUE.test(text) ? text : "";
}

/** The value a number input reads while text is visible in it. Unlike a scripted write, a
 * trailing decimal point reads as the integer before it (`1.` reads `1`); incomplete signs or
 * exponents read empty. */
export function numberValueForReading(raw: unknown) {
  const text = String(raw);
  if (NUMBER_VALUE.test(text)) return text;
  if (/^-?\d+\.$/.test(text)) return text.slice(0, -1);
  return "";
}

/** Whether visible number text can't be converted to a number at all (`1e` or `1e-`). */
export function numberBadInput(raw: unknown) {
  const text = String(raw);
  return text !== "" && numberValueForReading(text) === "";
}

export function stepSpecOf(n: Control) {
  const range = isRangeInput(n);
  const num = (k: string, d: number) => {
    const raw = n.props?.[k] ?? n.getAttribute?.(k);
    if (raw == null || raw === "") return d;
    const v = Number(raw);
    return Number.isFinite(v) ? v : d;
  };
  const min = num("min", range ? 0 : -Infinity);
  let max = num("max", range ? 100 : Infinity);
  if (max < min) max = min;
  const stepRaw = n.props?.step ?? n.getAttribute?.("step");
  const step = stepRaw != null && String(stepRaw).trim().toLowerCase() === "any" ? null : Number.isFinite(Number(stepRaw)) && Number(stepRaw) > 0 ? Number(stepRaw) : 1;
  return { min, max, step };
}

/** `v` floored/ceiled to an integer except when float arithmetic put it just off one. */
const stepIndex = (v: number, round: (v: number) => number) => {
  const near = Math.round(v);
  return Math.abs(v - near) < 1e-9 ? near : round(v);
};

/** An input step as HTML applies it. A value off the step lattice first snaps in the step's
 * direction and consumes one step; the lattice ends clamp the result. The guard uses the
 * count left after that snap, matching browsers' odd but observable out-of-range cases. */
export function steppedInputValue(n: Control, raw: unknown, count: number) {
  const { min, max, step } = stepSpecOf(n);
  const text = raw == null ? "" : String(raw).trim();
  const parsed = text === "" ? NaN : Number(text);
  const current = Number.isFinite(parsed) ? parsed : 0;
  if (count === 0) return text;
  if (step == null) {
    const v = Math.min(max, Math.max(min, current + count));
    const r = Math.round(v * 1e10) / 1e10;
    return String(Object.is(r, -0) ? 0 : r);
  }
  const base = Number.isFinite(min) ? min : 0;
  const q = (current - base) / step;
  const integral = stepIndex(q, Math.round);
  let v = current;
  let remaining = count;
  if (Math.abs(q - integral) >= 1e-9) {
    if (remaining < 0) {
      v = base + stepIndex(q, Math.floor) * step;
      remaining += 1;
    } else {
      v = base + stepIndex(q, Math.ceil) * step;
      remaining -= 1;
    }
  }
  v += step * remaining;
  if (Number.isFinite(max) && v > max) v = base + Math.floor((max - base) / step) * step;
  if (Number.isFinite(min) && v < min) v = base + Math.ceil((min - base) / step) * step;
  if (Number.isFinite(parsed) && ((remaining < 0 && current < v) || (remaining > 0 && current > v))) return text;
  v = Math.min(max, Math.max(min, v));
  const r = Math.round(v * 1e10) / 1e10;
  return String(Object.is(r, -0) ? 0 : r);
}

export function sanitizeRange(n: Control, raw: unknown) {
  const { min, max, step } = rangeSpecOf(n);
  const text = raw == null ? "" : String(raw).trim();
  let v = text === "" ? NaN : Number(text);
  if (!Number.isFinite(v)) v = (min + max) / 2;
  v = Math.min(max, Math.max(min, v));
  if (step != null) {
    v = min + Math.round((v - min) / step) * step;
    // An off-lattice maximum is not an allowed value either: past its end the value falls
    // back to the last lattice point inside the range (`min=0 max=10 step=3` gives 9).
    if (v > max) v = min + Math.floor((max - min) / step) * step;
    if (v < min) v = min;
  }
  const r = Math.round(v * 1e10) / 1e10;
  return String(Object.is(r, -0) ? 0 : r);
}

const DAY_MS = 86_400_000;
const DATE_VALUE = /^(\d{4,})-(\d{2})-(\d{2})$/;
const utcDateMs = (year: number, month: number, day: number) => {
  // Date.UTC maps years 0..99 onto 1900..1999; setting the year after construction doesn't.
  const date = new Date(Date.UTC(2000, month - 1, day));
  date.setUTCFullYear(year);
  return date.getTime();
};

/** Milliseconds at UTC midnight for a valid HTML date string, or null. */
export function parseDateValue(raw: unknown) {
  const match = DATE_VALUE.exec(String(raw));
  if (!match) return null;
  const [, y, m, d] = match;
  const [year, month, day] = [Number(y), Number(m), Number(d)];
  const ms = utcDateMs(year, month, day);
  if (!Number.isFinite(ms) || Math.abs(ms) > 8_640_000_000_000_000) return null;
  const date = new Date(ms);
  return date.getUTCFullYear() === year && date.getUTCMonth() === month - 1 && date.getUTCDate() === day ? ms : null;
}

/** The HTML date string at a UTC timestamp, floored to its day as HTML date conversion is. */
export function formatDateValue(ms: number) {
  const rounded = Math.floor(ms / DAY_MS) * DAY_MS;
  if (!Number.isFinite(rounded) || Math.abs(rounded) > 8_640_000_000_000_000) return "";
  const date = new Date(rounded);
  const year = String(date.getUTCFullYear()).padStart(4, "0");
  const month = String(date.getUTCMonth() + 1).padStart(2, "0");
  const day = String(date.getUTCDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

/** A date input's scripted/default value: a valid `yyyy-mm-dd` date, anything else empty. */
export function sanitizeDateValue(raw: unknown) {
  const ms = parseDateValue(raw);
  return ms == null ? "" : formatDateValue(ms);
}
export const isDateInput = (n: Control) => n.tag === "input" && inputTypeOf(n) === "date";

function dateSpecOf(n: Control) {
  const date = (k: string) => {
    const raw = n.props?.[k] ?? n.getAttribute?.(k);
    const ms = raw == null ? null : parseDateValue(raw);
    return ms == null ? null : ms / DAY_MS;
  };
  const min = date("min");
  let max = date("max");
  if (min != null && max != null && max < min) max = min;
  const stepRaw = n.props?.step ?? n.getAttribute?.("step");
  const any = stepRaw != null && String(stepRaw).trim().toLowerCase() === "any";
  const stepNumber = Number(stepRaw);
  const step = !any && Number.isFinite(stepNumber) && stepNumber > 0 ? stepNumber : 1;
  return { min, max, step, any };
}

/** `stepUp`/`stepDown` for a date input, in day units on the min/epoch step lattice. */
export function steppedDateValue(n: Control, raw: unknown, count: number) {
  const { min, max, step } = dateSpecOf(n);
  const text = raw == null ? "" : String(raw);
  if (count === 0) return text;
  const parsedMs = parseDateValue(text);
  const current = parsedMs == null ? 0 : parsedMs / DAY_MS;
  const base = min ?? 0;
  const q = (current - base) / step;
  const integral = stepIndex(q, Math.round);
  let v = current;
  let remaining = count;
  if (Math.abs(q - integral) >= 1e-9) {
    if (remaining < 0) {
      v = base + stepIndex(q, Math.floor) * step;
      remaining += 1;
    } else {
      v = base + stepIndex(q, Math.ceil) * step;
      remaining -= 1;
    }
  }
  v += step * remaining;
  if (max != null && v > max) v = base + Math.floor((max - base) / step) * step;
  if (min != null && v < min) v = base + Math.ceil((min - base) / step) * step;
  if (parsedMs != null && ((remaining < 0 && current < v) || (remaining > 0 && current > v))) return text;
  if (max != null) v = Math.min(max, v);
  if (min != null) v = Math.max(min, v);
  // Fractional steps still produce whole dates; halves step away from the current day.
  const rounded = Math.sign(v) * Math.floor(Math.abs(v) + 0.5);
  return formatDateValue(rounded * DAY_MS);
}

/** Whether the date input's `step` is `any`, which makes stepping methods throw. */
export function dateStepIsAny(n: Control) {
  return dateSpecOf(n).any;
}

export type TemporalType = "month" | "week" | "time" | "datetime-local";
export function temporalTypeOf(n: Control): TemporalType | null {
  if (n.tag !== "input") return null;
  const type = inputTypeOf(n);
  return type === "month" || type === "week" || type === "time" || type === "datetime-local" ? type : null;
}
export const isTemporalInput = (n: Control) => temporalTypeOf(n) !== null;

const roundHalfAway = (v: number) => Math.sign(v) * Math.floor(Math.abs(v) + 0.5);
const MONTH_VALUE = /^(\d{4,})-(\d{2})$/;
const WEEK_VALUE = /^(\d{4,})-W(\d{2})$/;
const TIME_VALUE = /^(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,3}))?)?$/;
const WEEK_MS = 7 * DAY_MS;
const DAY_END_MS = DAY_MS - 1;
const EPOCH_WEEK_MONDAY = -3 * DAY_MS; // 1970-01-01 was the Thursday of 1970-W01.

function parseMonthValue(raw: unknown) {
  const match = MONTH_VALUE.exec(String(raw));
  if (!match) return null;
  const year = Number(match[1]);
  const month = Number(match[2]);
  if (year < 1 || month < 1 || month > 12) return null;
  // A month is valid while part of it is inside the JS Date range (Chrome accepts 275760-09).
  if (utcDateMs(year, month, 1) > 8_640_000_000_000_000) return null;
  return (year - 1970) * 12 + month - 1;
}

function formatMonthValue(months: number) {
  months = roundHalfAway(months);
  const year = 1970 + Math.floor(months / 12);
  const month = ((months % 12) + 12) % 12 + 1;
  if (year < 1 || utcDateMs(year, month, 1) > 8_640_000_000_000_000) return "";
  return `${String(year).padStart(4, "0")}-${String(month).padStart(2, "0")}`;
}

const leap = (year: number) => year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
const mondayIndex = (ms: number) => (new Date(ms).getUTCDay() + 6) % 7;
const weeksInYear = (year: number) => {
  const jan1 = utcDateMs(year, 1, 1);
  const day = mondayIndex(jan1);
  return day === 3 || (day === 2 && leap(year)) ? 53 : 52; // Thursday, or Wednesday in a leap year.
};
function weekOneMonday(year: number) {
  const jan4 = utcDateMs(year, 1, 4);
  return jan4 - mondayIndex(jan4) * DAY_MS;
}
function parseWeekValue(raw: unknown) {
  const match = WEEK_VALUE.exec(String(raw));
  if (!match) return null;
  const year = Number(match[1]);
  const week = Number(match[2]);
  if (year < 1 || week < 1 || week > weeksInYear(year)) return null;
  const ms = weekOneMonday(year) + (week - 1) * WEEK_MS;
  return Number.isFinite(ms) && Math.abs(ms) <= 8_640_000_000_000_000 ? ms : null;
}
function formatWeekValue(ms: number) {
  ms = Math.floor(ms / DAY_MS) * DAY_MS;
  if (!Number.isFinite(ms) || Math.abs(ms) > 8_640_000_000_000_000) return "";
  const thursday = ms + (3 - mondayIndex(ms)) * DAY_MS;
  const year = new Date(thursday).getUTCFullYear();
  const week = Math.floor((thursday - weekOneMonday(year)) / WEEK_MS) + 1;
  if (year < 1) return "";
  return `${String(year).padStart(4, "0")}-W${String(week).padStart(2, "0")}`;
}

function parseTimeValue(raw: unknown) {
  const match = TIME_VALUE.exec(String(raw));
  if (!match) return null;
  const hour = Number(match[1]);
  const minute = Number(match[2]);
  const second = match[3] == null ? 0 : Number(match[3]);
  if (hour > 23 || minute > 59 || second > 59) return null;
  const fraction = match[4] == null ? 0 : Number(match[4].padEnd(3, "0"));
  return ((hour * 60 + minute) * 60 + second) * 1000 + fraction;
}
function formatTimeValue(ms: number) {
  ms = roundHalfAway(ms);
  if (!Number.isFinite(ms)) return "";
  // A time input's numeric conversion wraps around the day (`-1` is 23:59:59.999).
  ms = ((ms % DAY_MS) + DAY_MS) % DAY_MS;
  const hour = Math.floor(ms / 3_600_000);
  const minute = Math.floor(ms / 60_000) % 60;
  const second = Math.floor(ms / 1000) % 60;
  const fraction = ms % 1000;
  const head = `${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}`;
  if (!second && !fraction) return head;
  const tail = String(second).padStart(2, "0");
  if (!fraction) return `${head}:${tail}`;
  return `${head}:${tail}.${String(fraction).padStart(3, "0").replace(/0+$/, "")}`;
}

function parseDateTimeValue(raw: unknown) {
  const match = /^([^T\s]+)[T\s](.+)$/.exec(String(raw));
  if (!match) return null;
  const date = parseDateValue(match[1]);
  const time = parseTimeValue(match[2]);
  return date == null || time == null ? null : date + time;
}
function formatDateTimeValue(ms: number) {
  ms = roundHalfAway(ms);
  const date = formatDateValue(ms);
  if (!date) return "";
  const dayStart = Math.floor(ms / DAY_MS) * DAY_MS;
  return `${date}T${formatTimeValue(ms - dayStart)}`;
}

/** Parse a month/week/time/datetime-local value in its exposed numeric unit. */
export function parseTemporalValue(type: TemporalType, raw: unknown) {
  switch (type) {
    case "month": return parseMonthValue(raw);
    case "week": return parseWeekValue(raw);
    case "time": return parseTimeValue(raw);
    case "datetime-local": return parseDateTimeValue(raw);
  }
}
/** Format a month/week/time/datetime-local numeric unit back to its value string. */
export function formatTemporalValue(type: TemporalType, value: number) {
  switch (type) {
    case "month": return formatMonthValue(value);
    case "week": return formatWeekValue(value);
    case "time": return formatTimeValue(value);
    case "datetime-local": return formatDateTimeValue(value);
  }
}
export function sanitizeTemporalValue(type: TemporalType, raw: unknown) {
  const parsed = parseTemporalValue(type, raw);
  return parsed == null ? "" : formatTemporalValue(type, parsed);
}

/** The UTC instant `valueAsDate` exposes for temporal types that have one. */
export function temporalValueAsDateMs(type: TemporalType, value: number) {
  if (type === "datetime-local") return null;
  if (type === "month") {
    const year = 1970 + Math.floor(value / 12);
    const month = ((value % 12) + 12) % 12 + 1;
    return utcDateMs(year, month, 1);
  }
  return value;
}

function temporalSpecOf(n: Control, type: TemporalType) {
  const parse = (raw: unknown) => parseTemporalValue(type, raw);
  const attr = (k: string) => {
    const raw = n.props?.[k] ?? n.getAttribute?.(k);
    return raw == null ? null : parse(raw);
  };
  let min = attr("min");
  let max = attr("max");
  if (type === "time") {
    min ??= 0;
    max ??= DAY_END_MS;
  }
  if (min != null && max != null && max < min) max = min;
  const stepRaw = n.props?.step ?? n.getAttribute?.("step");
  const any = stepRaw != null && String(stepRaw).trim().toLowerCase() === "any";
  const stepNumber = Number(stepRaw);
  const fallback = type === "time" || type === "datetime-local" ? 60 : 1;
  const steps = !any && Number.isFinite(stepNumber) && stepNumber > 0 ? stepNumber : fallback;
  const unit = type === "month" ? 1 : type === "week" ? WEEK_MS : 1000;
  const defaultBase = type === "week" ? EPOCH_WEEK_MONDAY : 0;
  return { min, max, step: steps * unit, any, base: min ?? defaultBase };
}

/** `stepUp`/`stepDown` for month, week, time and datetime-local inputs. */
export function steppedTemporalValue(n: Control, type: TemporalType, raw: unknown, count: number) {
  const { min, max, step, base } = temporalSpecOf(n, type);
  const text = raw == null ? "" : String(raw);
  if (count === 0) return text;
  const parsed = parseTemporalValue(type, text);
  const current = parsed ?? 0;
  const q = (current - base) / step;
  const integral = stepIndex(q, Math.round);
  let v = current;
  let remaining = count;
  if (Math.abs(q - integral) >= 1e-9) {
    if (remaining < 0) {
      v = base + stepIndex(q, Math.floor) * step;
      remaining += 1;
    } else {
      v = base + stepIndex(q, Math.ceil) * step;
      remaining -= 1;
    }
  }
  v += step * remaining;
  if (max != null && v > max) v = base + Math.floor((max - base) / step) * step;
  if (min != null && v < min) v = base + Math.ceil((min - base) / step) * step;
  if (parsed != null && ((remaining < 0 && current < v) || (remaining > 0 && current > v))) return text;
  if (max != null) v = Math.min(max, v);
  if (min != null) v = Math.max(min, v);
  // Fields with integral values round fractional steps half away from zero, as date stepping does.
  if (type === "month") v = roundHalfAway(v);
  else if (type === "week") v = roundHalfAway(v / WEEK_MS) * WEEK_MS;
  else v = roundHalfAway(v);
  return formatTemporalValue(type, v);
}

/** Whether a temporal input's `step` is `any`, which makes stepping methods throw. */
export function temporalStepIsAny(n: Control, type: TemporalType) {
  return temporalSpecOf(n, type).any;
}

/** Constraint-validation inputs for a temporal type, in its exposed numeric unit. */
export function temporalValidationSpec(n: Control, type: TemporalType) {
  const spec = temporalSpecOf(n, type);
  return { ...spec, parse: (raw: unknown) => parseTemporalValue(type, raw) };
}

/** A color input's scripted/default value: exactly `#rrggbb`, lowercase; anything else is black. */
export function sanitizeColorValue(raw: unknown) {
  const text = String(raw);
  return /^#[0-9a-fA-F]{6}$/.test(text) ? text.toLowerCase() : "#000000";
}
export const isColorInput = (n: Control) => n.tag === "input" && inputTypeOf(n) === "color";

/** A value written by script or a framework into a control: number, range and color inputs
 * sanitize it, other controls take its string as-is. */
export function controlWriteValue(n: Control, raw: unknown) {
  if (isRangeInput(n)) return sanitizeRange(n, raw);
  if (n.tag === "input" && inputTypeOf(n) === "number") return sanitizeNumberValue(raw);
  if (isColorInput(n)) return sanitizeColorValue(raw);
  if (isDateInput(n)) return sanitizeDateValue(raw);
  const temporal = temporalTypeOf(n);
  if (temporal) return sanitizeTemporalValue(temporal, raw);
  return String(raw);
}

export function clampSelectionIndex(v: unknown, len: number) {
  const n = Number(v);
  if (Number.isNaN(n)) return 0;
  const t = Math.trunc(n);
  return t < 0 || t > len ? len : t;
}
export const checkable = (n: Control) => n.tag === "input" && (inputTypeOf(n) === "checkbox" || inputTypeOf(n) === "radio");
// A boolean prop or attribute is on: React's `true`, or a script's `disabled=""`.
export const on = (v: unknown) => v === "" || Boolean(v);

// Whether an element is a drag source: `draggable="true"` (or `""`), as a React prop
// (`draggable` / `draggable={true}`) or a script's attribute write. Pure JS: the
// attribute reaches the host only so `[draggable]` selectors match.
export function isDraggableNode(n?: Control | null) {
  const v = n?.props?.draggable ?? n?.getAttribute?.("draggable");
  return v === true || v === "" || String(v).toLowerCase() === "true";
}
