import type { LayoutRect } from "../protocol/messages.ts";
import type { HostElement } from "./host-node.ts";
import { layoutRect } from "./layout-rect.ts";

export function scrollport(rect: Partial<LayoutRect>) {
  const [top, right, bottom, left] = rect.layoutBorder ?? rect.border ?? [0, 0, 0, 0];
  return {
    x: (rect.x ?? 0) + left,
    y: (rect.y ?? 0) + top,
    width: Math.max(0, (rect.width ?? 0) - left - right),
    height: Math.max(0, (rect.height ?? 0) - top - bottom),
  };
}

export function scrollGeometry(node: HostElement) {
  // A native scroller can report its limits without measuring every child.
  if (node.rect?.scrollMax && node.dom.treeLayoutPending?.()) node.measureNow?.();
  const rect = node.rect || process.env.GPUIJS_SYNC ? node.laidOut() : undefined;
  if (node.rect?.hasBox === false) {
    return { ...scrollport({}), max: [0, 0] as const, behavior: undefined };
  }
  if (rect?.scrollMax) return { ...scrollport(rect), max: rect.scrollMax, behavior: rect.scrollBehavior };
  // Older hosts lack scroll extents. Untracked overflow boxes (e.g. a collapsed panel)
  // still need content measurements for scrollHeight and scrollWidth.
  const children = node.children;
  const measured = node.laidOut(children);
  const view = scrollport(measured);
  if (measured.scrollMax) return { ...view, max: measured.scrollMax, behavior: measured.scrollBehavior };
  let maxX = 0;
  let maxY = 0;
  for (const child of children) {
    const box = layoutRect(child);
    if (!box || box.x == null || box.y == null) continue;
    maxX = Math.max(maxX, box.x + (box.width ?? 0) - view.x - view.width + node.scrollLeft);
    maxY = Math.max(maxY, box.y + (box.height ?? 0) - view.y - view.height + node.scrollTop);
  }
  return { ...view, max: [maxX, maxY] as const, behavior: undefined };
}

export function scrollNode(node: HostElement, options: ScrollToOptions): [number, number] {
  const { max: [maxX, maxY], behavior } = scrollGeometry(node);
  if (node.rect?.hasBox === false) return [0, 0];
  const clamp = (value: number | undefined, current: number, max: number) => {
    const number = Number(value);
    return Math.min(Math.round(Math.max(0, Number.isFinite(number) ? number : current)), max);
  };
  const next: [number, number] = [clamp(options.left, node.scrollLeft, maxX), clamp(options.top, node.scrollTop, maxY)];
  // The host advertises animation support on native scroll containers. Older hosts
  // use the original scroll op even when the caller requests smooth behavior.
  const requested = options.behavior === "auto" ? behavior : options.behavior ?? behavior;
  const smooth = behavior !== undefined && requested === "smooth";
  if (!smooth) {
    // document.scrollingElement can share this array.
    const offset = node.scrolled ??= [0, 0];
    [offset[0], offset[1]] = next;
  }
  node.dom.scroll(node, next, smooth);
  return next;
}

/** Page keys scroll the innermost vertical scroll container that can move. */
export function scrollPage(target: HostElement, direction: -1 | 1) {
  const ancestors: HostElement[] = [];
  for (let parent = target.parent; parent; parent = parent.parent) ancestors.push(parent);
  target.ensureLayout(ancestors);
  for (const node of [target, ...ancestors]) {
    const rect = layoutRect(node);
    if (!rect?.userScrollY || !rect.scrollMax) continue;
    const limit = rect.scrollMax[1];
    const offset = node.scrollTop;
    if (direction < 0 ? offset <= 0 : offset >= limit) continue;
    const { height } = scrollport(rect);
    if (height <= 0) continue;
    scrollNode(node, { top: offset + direction * height, behavior: "instant" });
    return;
  }
}

type ScrollOptions = ScrollIntoViewOptions & { container?: "all" | "nearest" };

export function reveal(node: HostElement, options: boolean | ScrollOptions) {
  const { block = options === false ? "end" : "start", inline = "nearest", container = "all", behavior } =
    typeof options === "object" && options ? options : {};
  const ancestors: HostElement[] = [];
  for (let parent = node.parent; parent; parent = parent.parent) ancestors.push(parent);
  if (!ancestors.length) return;
  const target = node.clientRect(false, ancestors);
  if (!target) return;
  let x = target.x ?? 0;
  let y = target.y ?? 0;
  for (const ancestor of ancestors) {
    const rect = layoutRect(ancestor);
    if (!rect || (!rect.scrollMax && !ancestor.scrolled)) continue;
    const view = scrollport(rect);
    const fromX = ancestor.scrollLeft;
    const fromY = ancestor.scrollTop;
    const toX = fromX + alignment(x, target.width ?? 0, view.x, view.width, inline);
    const toY = fromY + alignment(y, target.height ?? 0, view.y, view.height, block);
    if (toX !== fromX || toY !== fromY) {
      const [left, top] = scrollNode(ancestor, { left: toX, top: toY, behavior });
      // Inner scrolls affect the target's position in all remaining scrollports.
      x += fromX - left;
      y += fromY - top;
    }
    if (container === "nearest") break;
  }
}

function alignment(start: number, size: number, viewStart: number, viewSize: number, where: ScrollLogicalPosition) {
  const before = start - viewStart;
  const after = before + size - viewSize;
  if (where === "start") return before;
  if (where === "end") return after;
  if (where === "center") return (before + after) / 2;
  if ((before >= 0 && after <= 0) || (before < 0 && after > 0)) return 0;
  return (before < 0) === (size <= viewSize) ? before : after;
}
