import type { WireProps } from "../protocol/messages.ts";

export type Props = Record<string, unknown>;

// React prop -> attribute, for attributes selectors or the host read.
export const ATTRS: Record<string, string> = { role: "role", type: "type", name: "name", href: "href", title: "title", htmlFor: "for", form: "form", draggable: "draggable", colSpan: "colspan", rowSpan: "rowspan", colspan: "colspan", rowspan: "rowspan", tabIndex: "tabindex", start: "start", min: "min", max: "max", step: "step", accept: "accept", multiple: "multiple", low: "low", high: "high", optimum: "optimum", rows: "rows", cols: "cols", size: "size", required: "required", readOnly: "readonly", readonly: "readonly", width: "width", height: "height", autoPlay: "autoplay", autoplay: "autoplay", loop: "loop", muted: "muted", controls: "controls" };
// Attribute name -> canonical prop key (the one get/set/removeAttribute use).
export const ATTR_PROPS: Record<string, string> = { class: "className", for: "htmlFor", colspan: "colSpan", rowspan: "rowSpan", tabindex: "tabIndex", autoplay: "autoPlay", readonly: "readOnly" };
// Prop spellings frameworks disagree on (React `rowSpan`, Vue/Solid `rowspan`): the other input lands on the canonical prop.
const PROP_ALIASES = { colspan: "colSpan", rowspan: "rowSpan", tabindex: "tabIndex", autoplay: "autoPlay", readonly: "readOnly", for: "htmlFor" };
// Canonical prop -> its other spellings, so reads/removals find a prop stored under either.
export const PROP_SPELLINGS: Partial<Record<string, string[]>> = {};
for (const [alias, canonical] of Object.entries(PROP_ALIASES)) (PROP_SPELLINGS[canonical] ??= []).push(alias);
/** Props with aliased spellings folded onto the canonical key (a copy, only when one is present). */
export function canonicalProps<T extends Props | null | undefined>(props: T): T {
  if (!props) return props;
  let out = props;
  for (const [alias, canonical] of Object.entries(PROP_ALIASES)) {
    if (!Object.hasOwn(props, alias)) continue;
    if (out === props) out = { ...props };
    if (!Object.hasOwn(props, canonical)) out[canonical] = props[alias];
    delete out[alias];
  }
  return out;
}
/** Whether two prop objects wire the same: handlers only by presence, `style` by its entries. */
export function sameProps(a: Props, b: Props) {
  let keys = 0;
  for (const k in a) {
    keys++;
    const x = a[k];
    const y = b[k];
    if (x === y || k === "children" || (typeof x === "function" && typeof y === "function")) continue;
    if (k === "style" && x && y && typeof x === "object" && typeof y === "object" && sameEntries(x, y)) continue;
    return false;
  }
  for (const _ in b) keys--;
  return keys === 0;
}

/** Whether two `wire` results are equal: flat fields, `events` (a list) and `attrs` (strings). */
export function sameWire(a: WireProps, b?: WireProps | null) {
  if (!b) return false;
  let keys = 0;
  const before = b as Readonly<Record<string, unknown>>;
  for (const k in a) {
    keys++;
    const x = (a as Readonly<Record<string, unknown>>)[k];
    const y = before[k];
    if (x === y) continue;
    if (k === "events" && a.events && b.events && a.events.length === b.events.length && a.events.every((event, i) => event === b.events?.[i])) continue;
    if (k === "attrs" && a.attrs && b.attrs && sameEntries(a.attrs, b.attrs)) continue;
    return false;
  }
  for (const _ in b) keys--;
  return keys === 0;
}

function sameEntries(a: object, b: object) {
  const left = a as Props;
  const right = b as Props;
  let keys = 0;
  for (const k in a) {
    keys++;
    if (left[k] !== right[k]) return false;
  }
  for (const _ in b) keys--;
  return keys === 0;
}
