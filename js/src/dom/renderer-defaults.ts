import type { AppFrame } from "../protocol/messages.ts";
import { allocateDialogRequest } from "../dialog-requests.ts";
import type { StyleDecl } from "./style.ts";
import type { createEditing } from "./editing-controller.ts";
import { captureOutside, setEventPhase, STOPPED, type TrackedEvent } from "./event-dispatch.ts";
import { DOM_EVENTS } from "./event-mapping.ts";
import { checkable, disabledState, inputTypeOf, isFileInput, on } from "./form-fields.ts";
import { controlType, createForms } from "./forms.ts";
import { INTERACTIVE, type HostElement } from "./host-node.ts";
import { subtree } from "./wire-props.ts";
import type { RendererEventState } from "./renderer-events.ts";
import type { createRendererDomEvents, RendererReport } from "./renderer-dom-events.ts";

interface DefaultActionsOptions {
  send(frame: AppFrame): void;
  instances: ReadonlyMap<number | null | undefined, HostElement>;
  body: HostElement;
  state: RendererEventState;
  domEvents: ReturnType<typeof createRendererDomEvents>;
  forms: ReturnType<typeof createForms<HostElement>>;
  editKeydown: ReturnType<typeof createEditing>["keydown"];
  emitProps(node: HostElement): void;
  flush(): void;
}

export function createRendererDefaults({
  send, instances, body, state, domEvents, forms, editKeydown, emitProps, flush,
}: DefaultActionsOptions) {
  const { fire, domEvent, newDomEvent, bubbleDomEvent } = domEvents;
  const { formControls, ownerForm, validateForm } = forms;

  const filePickers = new Map<number, HostElement>();
  const WILDCARD_EXTENSIONS: Record<string, string[]> = {
    image: ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg", "ico"],
    audio: ["mp3", "wav", "ogg", "m4a", "flac", "aac"],
    video: ["mp4", "webm", "mov", "mkv", "avi"],
  };
  const MIME_EXTENSIONS: Record<string, string[]> = {
    "application/pdf": ["pdf"],
    "text/plain": ["txt", "text", "md"],
    "text/csv": ["csv"],
    "application/json": ["json"],
    "image/png": ["png"],
    "image/jpeg": ["jpg", "jpeg"],
    "image/gif": ["gif"],
    "image/webp": ["webp"],
    "image/svg+xml": ["svg"],
  };
  function acceptExtensions(input: HostElement) {
    const accept = String(input.props.accept ?? input.getAttribute?.("accept") ?? "").trim();
    if (!accept) return [];
    const extensions: string[] = [];
    for (const part of accept.split(",")) {
      const token = part.trim().toLowerCase();
      const found = token.startsWith(".") ? [token.slice(1)]
        : token.endsWith("/*") ? WILDCARD_EXTENSIONS[token.slice(0, -2)] ?? []
        : MIME_EXTENSIONS[token] ?? [];
      for (const extension of found) if (extension && !extensions.includes(extension)) extensions.push(extension);
    }
    return extensions;
  }
  function openFilePicker(input: HostElement) {
    if (disabledState(input)) return;
    const req = allocateDialogRequest();
    filePickers.set(req, input);
    const multiple = on(input.props.multiple ?? input.getAttribute?.("multiple"));
    const extensions = acceptExtensions(input);
    send({
      t: "dialog", req, kind: "open",
      options: {
        properties: ["openFile", ...(multiple ? ["multiSelections"] : [])],
        ...(extensions.length ? { filters: [{ name: "Accepted files", extensions }] } : {}),
      },
    });
  }
  function filePickerAnswer(msg: { req?: unknown; canceled?: unknown; error?: unknown; filePath?: unknown; filePaths?: unknown }) {
    if (typeof msg.req !== "number") return false;
    const input = filePickers.get(msg.req);
    if (!input) return false;
    filePickers.delete(msg.req);
    if (!input.isConnected || !isFileInput(input) || msg.error != null || msg.canceled !== false) return true;
    const paths = Array.isArray(msg.filePaths) ? msg.filePaths.filter((p): p is string => typeof p === "string")
      : typeof msg.filePath === "string" ? [msg.filePath]
      : [];
    input._setFilePaths?.(paths);
    // Picking files is user input: React's change handler and DOM input/change listeners all run.
    fire(input, "change");
    for (const type of ["input", "change"]) domEvent(type, input, {}, true);
    flush();
    return true;
  }

  function textareaResize(msg: { id?: unknown; dx?: unknown; dy?: unknown; resizeX?: unknown; resizeY?: unknown }) {
    if (typeof msg.id !== "number") return false;
    const target = instances.get(msg.id);
    if (!target || target.tag !== "textarea" || disabledState(target)) return false;
    const number = (v: unknown) => typeof v === "number" && Number.isFinite(v) ? v : 0;
    const rect = target.getBoundingClientRect();
    if (msg.resizeX === true) target.style.width = `${Math.max(0, rect.width + number(msg.dx))}px`;
    if (msg.resizeY === true) target.style.height = `${Math.max(0, rect.height + number(msg.dy))}px`;
    flush();
    return true;
  }

  // A click's default actions for checkable inputs: one toggles itself, and a label clicks its
  // control (a radio hidden `sr-only` behind a styled dot) or focuses a text field.
  function activate(target: HostElement, preInput: HostElement | null = null) {
    for (let n: HostElement | null = target; n?.tag; n = n.parent) {
      if (checkable(n)) {
        // Already flipped before the click dispatched (preFlip): only the
        // input/change tail remains. Otherwise this is a label-forwarded toggle.
        if (n === preInput) return postToggle(n);
        return toggle(n);
      }
      if (isFileInput(n)) {
        openFilePicker(n);
        return;
      }
      // A details' summary opens and closes it.
      if (n.tag === "summary" && n.parent?.tag === "details" && n.parent.kids?.find((k) => k.tag) === n) {
        n.parent.open = !n.parent.open;
        return flush();
      }
      if (n.tag === "label") {
        const control = n.control;
        if (control && checkable(control)) {
          if (disabledState(control)) return;
          const pre = flipCheckable(control);
          const ev = fire(control, "click");
          if (pre) {
            if (ev.defaultPrevented) pre.undo();
            else postToggle(control);
          }
        } else if (control && isFileInput(control) && !disabledState(control)) {
          // Label activation forwards a click to the control; its ordinary activation opens the chooser.
          control.click();
        } else control?.focus();
        return;
      }
      // A button or link inside a label is what was clicked.
      if (INTERACTIVE.has(n.tag ?? "")) return;
    }
  }
  // The flip half of a toggle: guards, radio peers, and the `checked` flip itself,
  // with no events. Clicks run this BEFORE dispatching (legacy pre-activation: click
  // handlers read the new `checked`, and ReactDOM dispatches its synthetic `change`
  // during the click); `undo` restores it when the click is canceled.
  function flipCheckable(input: HostElement) {
    const radio = inputTypeOf(input) === "radio";
    if (disabledState(input) || (radio && input.checked)) return null;
    // Uncontrolled radios in the group give up their check; React re-renders controlled ones.
    const peers: HostElement[] = [];
    if (radio && input.props.name != null)
      for (const n of instances.values())
        if (n !== input && checkable(n) && n.props.name === input.props.name && n.checked && n.props.checked == null) peers.push(n);
    for (const n of peers) {
      n.checked = false;
      emitProps(n);
    }
    const before = input.checked;
    const checkbox = inputTypeOf(input) === "checkbox";
    const beforeIndeterminate = checkbox && Boolean(input._indeterminate);
    if (beforeIndeterminate) input.indeterminate = false;
    input.checked = !before;
    return {
      input,
      undo() {
        if (beforeIndeterminate) input.indeterminate = true;
        input.checked = before;
        for (const n of peers) {
          n.checked = true;
          emitProps(n);
        }
        emitProps(input);
      },
    };
  }
  // The checkable under a click target, resolved the way `activate` resolves it, or
  // null when activation belongs to a label, summary, or interactive element instead.
  function preFlip(target: HostElement) {
    for (let n: HostElement | null = target; n?.tag; n = n.parent) {
      if (checkable(n)) return flipCheckable(n);
      if (n.tag === "summary" && n.parent?.tag === "details" && n.parent.kids?.find((k) => k.tag) === n) return null;
      if (n.tag === "label") return null;
      if (INTERACTIVE.has(n.tag ?? "")) return null;
    }
    return null;
  }
  // The event tail of a toggle whose flip already happened: `change` to React
  // handlers, then DOM `input`/`change` (Vue's checkbox v-model listens for `change`).
  function postToggle(input: HostElement) {
    fire(input, "change");
    for (const type of ["input", "change"]) domEvent(type, input, {}, true);
    // A controlled input keeps the optimistic `_checked` until React commits the new
    // `checked` prop: deleting it here reverts the host's `:checked` before a concurrent
    // re-render (often multi-pass) lands.
    if (input.props.checked != null) input._restoreChecked = true;
    emitProps(input);
    flush();
  }
  function toggle(input: HostElement) {
    if (!flipCheckable(input)) return;
    postToggle(input);
  }

  // A key's default action once its listeners let it: Escape closes the topmost modal
  // dialog, and Tab moves focus through the focusable elements.
  // A press in a native field is reported twice — targeted at the field, and at the window —
  // so the field-targeted copy never runs the default: the window copy always follows, and a
  // held key's repeats then count in full, wherever focus is.
  // A press a field listener cancelled suppresses the default its window copy would run.
  const suppressedKeys = new Map<string, number>();
  function suppressKey(msg: RendererReport) {
    suppressedKeys.set(msg.key + (msg.shiftKey ? "+shift" : ""), performance.now());
  }

  function keyDefault(msg: RendererReport, prevented: boolean, copy: "window" | "input" = "window") {
    if (copy !== "window" || prevented || (msg.key != null && editKeydown({ ...msg, key: msg.key }))) return;
    const sig0 = msg.key + (msg.shiftKey ? "+shift" : "");
    if (performance.now() - (suppressedKeys.get(sig0) ?? -1000) < 100) return;
    const menuKey = msg.key === "ContextMenu" || (msg.key === "F10" && msg.shiftKey);
    if (menuKey && !msg.repeat && !msg.ctrlKey && !msg.metaKey && !msg.altKey) {
      const target = state.focused && instances.has(state.focused.hid) ? state.focused : body;
      const { left, bottom } = target.getBoundingClientRect();
      const fields = { ...msg, button: 0, buttons: 0, detail: 0, clientX: left, clientY: bottom };
      const dom = newDomEvent("contextmenu", target, fields, true);
      captureOutside(dom);
      const event = fire(target, "contextmenu", fields, dom.defaultPrevented);
      if (event.defaultPrevented) dom.preventDefault();
      if (!event.isPropagationStopped()) bubbleDomEvent(dom, target);
      return;
    }
    // Enter or Space presses the focused summary, button or link: its click handlers run, then
    // the click's default actions (a summary toggles its details), exactly as a mouse click's.
    if ((msg.key === "Enter" || msg.key === " ") && state.focused && instances.has(state.focused.hid)) {
      // The pressed element is fixed now: a handler moving focus must not retarget the click.
      const pressed = state.focused;
      // Links answer Enter only: Space scrolls the page in a browser, it never clicks them.
      const activatable =
        pressed.tag === "summary" ||
        pressed.tag === "button" ||
        isFileInput(pressed) ||
        (msg.key === "Enter" && pressed.tag === "a" && (pressed.props.href || pressed.hasAttribute?.("href")));
      if (activatable && !disabledState(pressed)) {
        // The same pipeline as a host click: DOM listeners (Vue's, Solid's) hear it too.
        const dom = DOM_EVENTS.click.map(([type, bubbles]) => newDomEvent(type, pressed, msg, bubbles));
        for (const e of dom) captureOutside(e);
        const event = fire(pressed, "click", {}, dom.some((e) => e.defaultPrevented));
        for (const e of dom) bubbleDomEvent(e, pressed);
        if (!event.defaultPrevented && !dom.some((e) => e.defaultPrevented)) {
          submitFrom(pressed, { type: "click" });
          activate(pressed);
        }
      }
      return;
    }
    if (msg.key !== "Escape" && msg.key !== "Tab") return;
    if (msg.key === "Escape") {
      [...instances.values()].findLast((n) => n.tag === "dialog" && n.isModal)?.requestClose?.();
    } else {
      tabNavigate(msg.shiftKey);
    }
  }

  // Tab moves focus as a browser's does: positive `tabindex` first in ascending order, then the
  // interactive elements and `tabindex="0"` ones in tree order. `Shift+Tab` walks backwards.
  function tabNavigate(backward?: boolean) {
    // Hidden means no box, so nothing to focus: a closed dialog or details (their summary
    // excepted), a `hidden` attribute or `display: none` on the node or an ancestor.
    const hidden = (n: HostElement) => {
      for (let e: HostElement | null = n; e?.tag; e = e.parent) {
        if (e !== n && e.tag === "details" && !e.open) {
          // The first summary shows even closed — and so does everything inside it.
          let inside = false;
          for (let a: HostElement | null = n; a && a !== e; a = a.parent) if (a.tag === "summary" && a.parent === e) inside = true;
          if (!inside && !(n.tag === "summary" && n.parent === e)) return true;
        }
        if (e.tag === "dialog" && !e.open) return true;
        if (on(e.props.hidden) || e.hasAttribute?.("hidden")) return true;
        if (((e.props.style as StyleDecl | undefined)?.display ?? e.style?.display) === "none") return true;
      }
      return false;
    };
    const focusable = (n: HostElement) => n.isConnected && !hidden(n) && n.tabIndex >= 0 && !disabledState(n);
    // A modal dialog traps focus: Tab cycles inside it, as the pointer is blocked outside it.
    const modal = [...instances.values()].findLast((n) => n.tag === "dialog" && n.isModal);
    const order = subtree(modal ?? body).filter((n) => n !== body && focusable(n));
    order.sort((a, b) => {
      const [ta, tb] = [a.tabIndex, b.tabIndex].map((t) => (t > 0 ? t : Number.MAX_SAFE_INTEGER));
      return ta - tb;
    });
    if (!order.length) return;
    const at = state.focused ? order.indexOf(state.focused) : -1;
    const next = backward
      ? order[(at <= 0 ? order.length : at) - 1]
      : order[(at + 1) % order.length];
    next?.focus();
  }

  // Delegated `$$submit` handlers (Solid's form) on the form and its ancestors, innermost
  // first, as Solid's document handler would run them. Skipped when Solid registered its own
  // document delegation for submit, which runs them during `domEvent`'s bubble instead.
  function delegatedSubmit(form: HostElement, event: TrackedEvent) {
    if ((globalThis.document as (Document & { _$DX_DELEGATE?: Set<string> }) | undefined)?._$DX_DELEGATE?.has("submit")) return;
    for (let n: HostElement | null = form; n && !event[STOPPED]; n = n.parent) {
      const fn = n.delegated?.submit;
      if (!fn) continue;
      setEventPhase(event, n, 3);
      typeof fn === "function" ? fn.call(n, event) : fn.handleEvent?.(event);
    }
    setEventPhase(event, null, 0);
  }

  // One submit dispatch for every framework: the DOM event (Vue's and Solid's `addEventListener`
  // handlers, a react-dom app's root listener, and an assigned `form.onsubmit`, whose setter
  // registers it as a DOM listener), delegated `$$submit` handlers, then the React `onSubmit`
  // handlers (and the lowercase `onsubmit` prop spelling), seeded with whether the DOM side
  // prevented it.
  function dispatchSubmit(form: HostElement) {
    const domSubmitted = domEvent("submit", form, {}, true);
    delegatedSubmit(form, domSubmitted);
    return fire(form, "submit", {}, domSubmitted.defaultPrevented);
  }

  // One reset dispatch, mirroring `dispatchSubmit`: DOM listeners first, then the React
  // `onReset` handlers (and the lowercase `onreset` spelling).
  function dispatchReset(form: HostElement) {
    const domReset = domEvent("reset", form, {}, true);
    return fire(form, "reset", {}, domReset.defaultPrevented);
  }

  // A reset's other half: every control of the form goes back to its default value (its
  // `defaultValue`/`defaultChecked`, a select's `defaultSelected` option or its first).
  function resetFormControls(form: HostElement) {
    for (const c of formControls(form)) {
      if (c.tag === "button") continue;
      if (c.tag === "select") {
        const options: HostElement[] = [];
        const walk = (n: HostElement): void => {
          for (const k of n.kids ?? []) (k.tag === "option" ? options.push(k) : walk(k));
        };
        walk(c);
        const chosen = options.find((o) => o.props?.defaultSelected ?? o.props?.selected) ?? options[0];
        c.value = chosen ? String(chosen.props?.value ?? chosen.getAttribute?.("value") ?? (chosen.kids ?? []).map((k) => k.text ?? "").join("")) : "";
      } else if (controlType(c) === "checkbox" || controlType(c) === "radio") {
        c.checked = Boolean(c.props?.defaultChecked ?? (c.getAttribute?.("checked") != null && c.getAttribute?.("checked") !== "false"));
        if (c.props?.checked != null) c._restoreChecked = true;
      } else {
        c.value = String(c.props?.defaultValue ?? c.getAttribute?.("value") ?? "");
      }
      emitProps(c);
    }
    flush();
  }

  // The browser's default actions for form buttons: clicking a submit button submits its
  // form, clicking a reset button resets it, and Enter in a text field submits.
  function submitFrom(target: HostElement, msg: Pick<RendererReport, "type" | "key">) {
    let source: HostElement | null = null;
    if (msg.type === "click") {
      for (let n: HostElement | null = target; n && !source; n = n.parent)
        if (n.tag === "button" || (n.tag === "input" && ["submit", "reset"].includes(String(n.props?.type ?? n.getAttribute?.("type") ?? "").trim().toLowerCase()))) source = n;
      const buttonType = String(source?.props?.type ?? source?.getAttribute?.("type") ?? "submit").trim().toLowerCase();
      if (source && disabledState(source)) return;
      if (source && buttonType === "reset") {
        const form = ownerForm(source);
        if (form && !dispatchReset(form).defaultPrevented) resetFormControls(form);
        return;
      }
      if (source && buttonType !== "submit") return;
    } else if (msg.type === "keydown" && msg.key === "Enter" && target.tag === "input") {
      source = target;
    }
    if (!source || disabledState(source)) return;
    const formId = source.props.form;
    let form: HostElement | null | undefined = null;
    if (formId) form = [...instances.values()].find((i) => i.tag === "form" && i.props.id === formId);
    else for (let n = source.parent; n && !form; n = n.parent) if (n.tag === "form") form = n;
    if (!form) return;
    // Constraint validation runs first, unless the form or submitter opts out; an invalid
    // control blocks the submit event itself.
    const noValidate = form.props?.noValidate || form.hasAttribute("novalidate") || source.props?.formNoValidate || source.hasAttribute?.("formnovalidate");
    if (!noValidate && !validateForm(form)) return;
    const submitted = dispatchSubmit(form);
    // `<form method="dialog">` closes its dialog instead, returning the submit button's value.
    if (submitted.defaultPrevented || String(form.props.method ?? "").toLowerCase() !== "dialog") return;
    let dialog = form.parent;
    while (dialog && dialog.tag !== "dialog") dialog = dialog.parent;
    dialog?.close?.(source.tag === "button" ? (source.getAttribute("value") ?? undefined) : undefined);
  }

  return { activate, preFlip, suppressKey, keyDefault, filePickerAnswer, textareaResize, delegatedSubmit, dispatchSubmit, dispatchReset, resetFormControls, submitFrom };
}
