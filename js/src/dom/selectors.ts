import { disabledState } from "./form-fields.ts";

interface SelectorNode {
  tag?: string;
  svg?: boolean;
  props: Record<string, unknown>;
  parent?: SelectorNode | null;
  children?: readonly SelectorNode[];
  kids?: readonly SelectorNode[];
  getAttribute(name: string): string | null;
  isFocused?(): boolean;
  isFocusVisible?(): boolean;
  hasFocusWithin?(): boolean;
  matchesIndeterminate?(): boolean;
}

type Combinator = " " | ">" | "+" | "~";
type Test = (node: SelectorNode, scope: SelectorNode) => boolean;
type Step = { test: Test; comb: Combinator | null };

/** Serializes a string as a CSS identifier for CSS.escape(). */
export function escapeIdentifier(value: string): string {
  const text = String(value);
  if (text === "-") return "\\-";
  return text.replace(/[\s\S]/g, (char, index: number) => {
    const code = char.charCodeAt(0);
    if (code === 0) return "\uFFFD";
    const digit = code >= 48 && code <= 57;
    const leadingDigit = digit && (index === 0 || (index === 1 && text[0] === "-"));
    if (code <= 31 || code === 127 || leadingDigit) return "\\" + code.toString(16) + " ";
    return code >= 128 || /[\w-]/.test(char) ? char : "\\" + char;
  });
}

const ESCAPE = String.raw`\\(?:[\da-f]{1,6}(?:\r\n|[\t\n\f\r ])?|[^\r\n\f])`;
const cssWhitespace = /[\t\n\f\r ]/;
const selectorCache = new Map<string, Step[][]>();
export function parseSelector(selector: unknown) {
  const text = String(selector); // as the DOM does: closest(undefined) looks for <undefined>
  let list = selectorCache.get(text);
  if (!list) {
    list = splitTop(text, ",").map(parseComplex);
    selectorCache.set(text, list);
  }
  return list;
}
// Walks `text` outside brackets, parentheses, quotes and escapes, calling `at(i, c)` per character.
function scanTop(text: string, at: (index: number, char: string) => void) {
  let depth = 0;
  let quote: string | null = null;
  const escape = new RegExp(ESCAPE, "iy");
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "\\") {
      escape.lastIndex = i;
      if (escape.test(text)) i = escape.lastIndex - 1;
    }
    else if (quote) quote = c === quote ? null : quote;
    else if (c === '"' || c === "'") quote = c;
    else if (c === "[" || c === "(") depth++;
    else if (c === "]" || c === ")") depth--;
    else if (depth === 0) at(i, c);
  }
}
// Splits on `sep` at the top level.
function splitTop(text: string, sep: string) {
  const parts: string[] = [];
  let start = 0;
  scanTop(text, (i, c) => {
    if (c !== sep) return;
    parts.push(text.slice(start, i));
    start = i + 1;
  });
  parts.push(text.slice(start));
  return parts;
}
// `a > b c` -> compounds left to right, each with the combinator joining it to the one before.
function parseComplex(text: string): Step[] {
  const steps: Step[] = [];
  let start = 0;
  let comb: Combinator | null = null;
  const cut = (end: number, next: Combinator | null) => {
    const part = text.slice(start, end);
    if (part) {
      steps.push({ test: parseCompound(part), comb: comb ?? " " });
      comb = null;
    }
    if (next !== " " || !part) comb = next === " " ? comb : next;
    else comb = " ";
  };
  scanTop(text, (i, c) => {
    if (cssWhitespace.test(c)) {
      cut(i, " ");
      start = i + 1;
    } else if (c === ">" || c === "+" || c === "~") {
      cut(i, c);
      start = i + 1;
    }
  });
  cut(text.length, null);
  if (steps.length) steps[0].comb = null;
  return steps;
}
const decodeEscape = new RegExp(ESCAPE, "gi");
const unescape = (s?: string) => s?.replace(decodeEscape, (escape: string) => {
  const value = escape.slice(1);
  if (!/^[\da-f]/i.test(value)) return value;
  const code = parseInt(value, 16);
  return code === 0 || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff) ? "\uFFFD" : String.fromCodePoint(code);
});
const IDENT = String.raw`(?:[\w\u0080-\uffff-]|${ESCAPE})+`;
const COMPOUND = new RegExp(
  String.raw`^(\*|[a-zA-Z][\w-]*)|#(${IDENT})|\.(${IDENT})|\[\s*(${IDENT})\s*(?:=\s*(?:"([^"]*)"|'([^']*)'|([^\]\s]*)))?\s*\]|:not\(((?:[^()]|\([^()]*\))*)\)|:(first|last|only)-child\b|:(scope|disabled|enabled|focus-visible|focus-within|focus|indeterminate)\b`,
  "iy",
);
function parseCompound(text: string): Test {
  const tests: Test[] = [];
  const re = new RegExp(COMPOUND);
  for (let m; re.lastIndex < text.length && (m = re.exec(text)); ) {
    const [, tag, id, cls, attr, v1, v2, v3, not, child, pseudo] = m.map((v, i) => (i >= 2 && i <= 4 ? unescape(v) : v));
    if (tag) tag !== "*" && tests.push((n) => n.tag?.toLowerCase() === tag.toLowerCase());
    else if (id) tests.push((n) => n.getAttribute("id") === id);
    else if (cls) tests.push((n) => String(n.props.className ?? "").split(/[\t\n\f\r ]+/).includes(cls));
    else if (attr) {
      const want = v1 ?? v2 ?? v3;
      tests.push((n) => {
        const v = n.getAttribute(attr);
        return want === undefined ? v != null : v === want;
      });
    } else if (not !== undefined) {
      const inner = parseSelector(not);
      tests.push((n, scope) => !inner.some((c) => matchComplex(n, c, scope)));
    } else if (child) {
      // Among the parent's elements, as in the DOM (text nodes don't count).
      const kind = child.toLowerCase();
      tests.push((n) => {
        const kin = n.parent?.children ?? [n];
        return (kind === "last" || kin[0] === n) && (kind === "first" || kin.at(-1) === n);
      });
    } else if (pseudo) {
      switch (pseudo.toLowerCase()) {
        case "scope": tests.push((n, scope) => n === scope); break;
        case "disabled": tests.push((n) => disabledState(n) === true); break;
        case "enabled": tests.push((n) => disabledState(n) === false); break;
        case "focus": tests.push((n) => n.isFocused?.() === true); break;
        case "focus-visible": tests.push((n) => n.isFocusVisible?.() === true); break;
        case "focus-within": tests.push((n) => n.hasFocusWithin?.() === true); break;
        case "indeterminate": tests.push((n) => n.matchesIndeterminate?.() === true); break;
      }
    }
  }
  if (re.lastIndex !== text.length) tests.push(() => false); // unsupported syntax matches nothing
  // A fragment can anchor :scope but has no tag or attributes of its own, even for `*`.
  const virtualScope = /^(?::scope)+$/i.test(text);
  return (n, scope) => n.tag ? tests.every((t) => t(n, scope)) : virtualScope && n === scope;
}
// The last compound matches `node`, the others the nodes their combinators lead to. As in the
// DOM, `el.querySelectorAll` checks ancestors above `el` too.
export function matchComplex(node: SelectorNode, steps: readonly Step[], scope: SelectorNode = node, i = steps.length - 1): boolean {
  if (!steps[i]?.test(node, scope)) return false;
  if (i === 0) return true;
  const mayMatch = (n?: SelectorNode | null): n is SelectorNode => !!n?.tag || n === scope;
  const before = (n: SelectorNode) => {
    const kin = n.parent?.children ?? [];
    return kin.slice(0, kin.indexOf(n)).reverse();
  };
  switch (steps[i].comb) {
    case ">":
      return mayMatch(node.parent) && matchComplex(node.parent, steps, scope, i - 1);
    case "+":
      return !!before(node)[0] && matchComplex(before(node)[0], steps, scope, i - 1);
    case "~":
      return before(node).some((s) => matchComplex(s, steps, scope, i - 1));
    default:
      for (let p = node.parent; mayMatch(p); p = p.parent) if (matchComplex(p, steps, scope, i - 1)) return true;
      return false;
  }
}

/** Document queries include the root element itself. Element queries only return descendants. */
export function querySelectorTree<Node extends SelectorNode & { kids?: readonly Node[] }>(root: Node, selector: string, includeRoot = false): Node[] {
  const list = parseSelector(selector);
  const out: Node[] = [];
  const matches = (n: Node) => list.some((complex) => matchComplex(n, complex, root));
  const walk = (n: Node) => {
    for (const child of n.kids ?? []) {
      if (!child.tag) continue;
      if (matches(child)) out.push(child);
      walk(child);
    }
  };
  if (includeRoot && matches(root)) out.push(root);
  walk(root);
  return out;
}
