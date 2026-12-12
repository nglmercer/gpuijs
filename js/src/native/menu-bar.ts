import type { Menu, MenuItem } from "./native.ts";

// The app chooses where to reserve space for the bar. Keep the dropdown in
// that document so multiple windows each receive their own pointer events.
export function menuBar(container: HTMLElement, choose: (item: MenuItem) => void) {
  const doc = container.ownerDocument;
  const bar = doc.createElement("div");
  bar.setAttribute("role", "menubar");
  bar.style.cssText = "position:relative;z-index:1000;display:flex;flex-direction:row;background:#f5f5f5;color:#202020;font-size:14px";
  let open: HTMLElement | undefined;
  let panel: HTMLElement | undefined;

  function close() {
    if (open) {
      open.setAttribute("aria-expanded", "false");
      open.style.background = "transparent";
    }
    panel?.remove();
    open = panel = undefined;
  }

  function button(text: string, enabled: boolean, run: () => void) {
    const node = doc.createElement("button");
    node.type = "button";
    node.setAttribute("role", "menuitem");
    node.style.cssText = "display:flex;align-items:center;justify-content:space-between;height:30px;padding:0 12px;border:0;border-radius:0;background:transparent;color:inherit;font-size:14px;white-space:nowrap";
    node.textContent = text;
    if (!enabled) {
      node.disabled = true;
      node.style.color = "#858585";
    } else {
      node.style.cursor = "pointer";
      node.addEventListener("mouseenter", () => node.style.background = "#dae8fc");
      node.addEventListener("mouseleave", () => { if (node !== open) node.style.background = "transparent"; });
      node.addEventListener("click", (event) => {
        event.stopPropagation();
        run();
      });
    }
    return node;
  }

  function entries(menu: Menu, back?: () => void): HTMLElement[] {
    const rows: HTMLElement[] = back ? [button("‹ Back", true, back)] : [];
    for (const item of menu.items) {
      if (!item.visible) continue;
      if (item.type === "separator") {
        const line = doc.createElement("div");
        line.setAttribute("role", "separator");
        line.style.cssText = "background:#cdcdcd;height:1px;margin:4px 8px";
        rows.push(line);
        continue;
      }
      const row = button((item.checked ? "✓ " : "") + item.label, item.enabled, () => {
        if (item.submenu) {
          panel?.replaceChildren(...entries(item.submenu, () => panel?.replaceChildren(...entries(menu, back))));
        } else {
          close();
          choose(item);
        }
      });
      // Both the accelerator field and accelerator-format sublabels show the normalized
      // platform form: `CmdOrCtrl+S` renders as `Ctrl+S` (or `⌘S` on macOS), never raw.
      const normalizeAccel = (s?: string) =>
        s?.replace(/CommandOrControl|CmdOrCtrl/gi, process.platform === "darwin" ? "⌘" : "Ctrl");
      const hint = item.submenu ? "›" : normalizeAccel(item.sublabel) || normalizeAccel(item.accelerator);
      if (hint) {
        const suffix = doc.createElement("span");
        suffix.style.cssText = "color:#626262;margin-left:18px;font-size:12px";
        suffix.textContent = hint;
        row.appendChild(suffix);
      }
      rows.push(row);
    }
    return rows;
  }

  function render(menu: Menu | null) {
    close();
    bar.replaceChildren();
    if (!menu) return bar.remove();
    if (bar.parentNode !== container) container.appendChild(bar);
    for (const item of menu.items) {
      if (!item.visible || item.type === "separator") continue;
      const slot = doc.createElement("div");
      slot.style.position = "relative";
      const top = button(item.label, item.enabled, () => {
        const toggle = open === top;
        close();
        if (toggle) return;
        if (!item.submenu) return choose(item);
        open = top;
        top.style.background = "#dae8fc";
        top.setAttribute("aria-expanded", "true");
        panel = doc.createElement("div");
        panel.setAttribute("role", "menu");
        panel.style.cssText = "position:absolute;top:30px;left:0;display:flex;flex-direction:column;min-width:200px;max-height:75vh;overflow-y:auto;padding:4px;border:1px solid #bcbcbc;background:#fff;box-shadow:0 4px 10px #0002";
        panel.append(...entries(item.submenu));
        slot.appendChild(panel);
      });
      if (item.submenu) {
        top.setAttribute("aria-haspopup", "menu");
        top.setAttribute("aria-expanded", "false");
      }
      slot.appendChild(top);
      bar.appendChild(slot);
    }
  }

  const outside = (event: Event) => { if (open && !bar.contains(event.target as Node)) close(); };
  const escape = (event: KeyboardEvent) => { if (event.key === "Escape") close(); };
  doc.addEventListener("pointerdown", outside, true);
  doc.addEventListener("keydown", escape, true);
  return {
    render,
    destroy() {
      doc.removeEventListener("pointerdown", outside, true);
      doc.removeEventListener("keydown", escape, true);
      bar.remove();
    },
  };
}
