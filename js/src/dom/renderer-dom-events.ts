import type { HostEventPayload, InputFields } from "../protocol/messages.ts";
import type { Fiber } from "react-reconciler";
import { DataTransfer } from "./data-transfer.ts";
import { propagate } from "./event-dispatch.ts";
import { HANDLERS, NON_BUBBLING, makeDomEvent } from "./event-mapping.ts";
import { type HostElement } from "./host-node.ts";
import { layoutRect } from "./layout-rect.ts";

export type EventFields = InputFields & {
  dataTransfer?: DataTransfer;
  clipboardData?: DataTransfer;
  relatedTarget?: HostElement | null;
};

export type RendererReport = HostEventPayload & EventFields & { t?: "event" };

// React reconciler fiber tag for host elements.
const HOST_COMPONENT = 5;
const noop = () => {};

const pressButtons: Partial<Record<string, number>> = { pointerdown: 1, mousedown: 1, pointerup: 0, mouseup: 0 };

export function createRendererDomEvents(body: HostElement) {
  // Movement and wheel events can reuse the state from the last native button event.
  let buttons = 0;

  // A DOM event at `target`: its listeners, then (if it bubbles) its ancestors', `document`'s and `window`'s.
  function domEvent(type: string, target: HostElement, msg: EventFields, bubbles: boolean) {
    const event = newDomEvent(type, target, msg, bubbles);
    propagate(event, target);
    return event;
  }
  function newDomEvent(type: string, target: HostElement, msg: EventFields, bubbles: boolean, cancelable = true) {
    const pressed = msg.buttons ?? pressButtons[type];
    if (pressed != null && msg.key == null && !type.endsWith("pointercapture")) buttons = pressed;
    const { clientX = 0, clientY = 0, detail } = msg;
    const button = eventButton(type, msg);
    // Page coordinates are <body>'s, which scrolls with the page: what an absolutely positioned
    // child of <body> is placed by (jsVectorMap's tooltip follows `pageY`). Measured from the
    // first pointer event on.
    if (!body.measured) body.measure?.();
    const rect = layoutRect(body);
    const [pageX, pageY] = [clientX - (rect?.x ?? 0), clientY - (rect?.y ?? 0)];
    const { key, ctrlKey = false, metaKey = false, shiftKey = false, altKey = false } = msg;
    const { deltaX = 0, deltaY = 0, deltaZ = 0, deltaMode = 0 } = msg;
    const { animationName, elapsedTime, propertyName } = msg;
    const pointer = type.startsWith("pointer") || type.endsWith("pointercapture");
    const init = { button, buttons: msg.buttons ?? buttons, detail: pointer ? 0 : detail, isPrimary: true, pointerId: 1, pointerType: "mouse", clientX, clientY, pageX, pageY, key, repeat: Boolean(msg.repeat), ctrlKey, metaKey, shiftKey, altKey, deltaX, deltaY, deltaZ, deltaMode, animationName, elapsedTime, propertyName, pseudoElement: msg.pseudoElement ?? "", ...(msg.clipboardData ? { clipboardData: msg.clipboardData } : {}) };
    const event = makeDomEvent(type, { bubbles, cancelable }, init);
    Object.defineProperty(event, "target", { value: target, configurable: true });
    if (type === "pointermove") {
      Object.defineProperty(event, "getCoalescedEvents", {
        value: () => coalescedMoves(target, msg, event.timeStamp, clientX - pageX, clientY - pageY),
      });
    }
    // The DOM path, not the internal EventTarget a listener ran on: FullCalendar reads the target as
    // `composedPath()[0]`.
    const path: object[] = [];
    for (let n: HostElement | null = target; n; n = n.parent) path.push(n);
    if (globalThis.document && !path.includes(globalThis.document)) path.push(globalThis.document);
    if (!path.includes(globalThis)) path.push(globalThis);
    Object.defineProperty(event, "composedPath", { value: () => [...path] });
    return event;
  }
  // The target's and its ancestors' listeners, then (if it bubbles) `document`'s and `window`'s.
  // A `document` that keeps capture listeners apart (`dispatchCapture`) ran those already.
  function bubbleDomEvent(event: Event, target: HostElement) {
    propagate(event, target, true);
  }

  // `target` and the host nodes above it in the component tree, innermost first: as in react-dom, a
  // portal's events bubble to the component that rendered it (a Select list in a Drawer), not to
  // the node it is mounted in. Nodes React didn't create follow the host tree.
  function reactPath(target: HostElement) {
    const path: HostElement[] = [];
    if (!target.fiber) {
      for (let node: HostElement | null = target; node; node = node.parent) path.push(node);
      return path;
    }
    // A detached fiber's stateNode is null (React clears it on deletion): no node to fire on.
    for (let f: Fiber | null = target.fiber; f; f = f.return) if (f.tag === HOST_COMPONENT && f.stateNode) path.push(f.stateNode);
    return path;
  }

  // Runs React handlers for `type` from `target` up through its ancestors, like react-dom.
  function fire(target: HostElement, type: string, msg: EventFields = {}, prevented = false) {
    let stopped = false;
    const { key, clientX = 0, clientY = 0 } = msg;
    const { deltaX = 0, deltaY = 0, deltaZ = 0, deltaMode = 0 } = msg;
    const event = {
      type,
      key,
      repeat: Boolean(msg.repeat),
      clientX,
      clientY,
      pageX: clientX,
      pageY: clientY,
      deltaX,
      deltaY,
      deltaZ,
      deltaMode,
      target,
      currentTarget: target,
      button: eventButton(type, msg),
      buttons: msg.buttons ?? buttons,
      detail: type.startsWith("pointer") || type.endsWith("pointercapture") ? 0 : msg.detail ?? 0,
      pointerId: 1,
      pointerType: "mouse",
      ctrlKey: msg.ctrlKey ?? false,
      metaKey: msg.metaKey ?? false,
      shiftKey: msg.shiftKey ?? false,
      altKey: msg.altKey ?? false,
      animationName: msg.animationName,
      propertyName: msg.propertyName,
      elapsedTime: msg.elapsedTime,
      pseudoElement: msg.pseudoElement,
      // Drag events carry the session's transfer (and the target left/entered); see dnd.ts.
      ...(msg.dataTransfer ? { dataTransfer: msg.dataTransfer } : {}),
      ...(msg.clipboardData ? { clipboardData: msg.clipboardData } : {}),
      ...(msg.relatedTarget !== undefined ? { relatedTarget: msg.relatedTarget } : {}),
      defaultPrevented: prevented,
      preventDefault() {
        event.defaultPrevented = true;
      },
      isDefaultPrevented: () => event.defaultPrevented,
      stopPropagation() {
        stopped = true;
      },
      isPropagationStopped: () => stopped,
      persist: noop,
    };
    Object.assign(event, { nativeEvent: event });
    if (type === "pointermove") {
      const rect = layoutRect(body);
      Object.assign(event, {
        getCoalescedEvents: () => coalescedMoves(target, msg, performance.now(), rect?.x ?? 0, rect?.y ?? 0),
      });
    }
    const invokeReactHandler = (node: HostElement, prop: string) => {
      const handler = node.props?.[prop];
      if (typeof handler === "function") handler.call(node.props, event);
    };
    // Capture phase (`onPointerDownCapture`...) from the root down, then bubbling back up.
    const path = NON_BUBBLING.has(type) ? [target] : reactPath(target);
    for (const node of NON_BUBBLING.has(type) ? [] : [...path].reverse()) {
      if (stopped) break;
      event.currentTarget = node;
      for (const prop of HANDLERS[type] ?? []) invokeReactHandler(node, prop + "Capture");
    }
    for (const node of path) {
      if (stopped) break;
      event.currentTarget = node;
      for (const prop of HANDLERS[type] ?? []) invokeReactHandler(node, prop);
    }
    return event;
  }

  return { domEvent, newDomEvent, bubbleDomEvent, fire };
}

function coalescedMoves(target: HostElement, msg: EventFields, timeStamp: number, left: number, top: number) {
  return [...(msg.coalescedPositions ?? []), [msg.clientX ?? 0, msg.clientY ?? 0]].map(([clientX, clientY]) => {
    const event = makeDomEvent("pointermove", {}, {
      clientX, clientY, pageX: clientX - left, pageY: clientY - top,
      pointerId: 1, pointerType: "mouse", isPrimary: true, button: -1, buttons: msg.buttons ?? 0,
      ctrlKey: msg.ctrlKey ?? false, metaKey: msg.metaKey ?? false,
      shiftKey: msg.shiftKey ?? false, altKey: msg.altKey ?? false,
    });
    Object.defineProperties(event, { target: { value: target }, timeStamp: { value: timeStamp } });
    return event;
  });
}

function eventButton(type: string, msg: EventFields) {
  // A pointermove also reports button changes during overlapping button presses.
  return type === "pointermove" && msg.pointerEvent !== type ? -1 : msg.button ?? 0;
}
