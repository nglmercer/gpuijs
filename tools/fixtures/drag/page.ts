export const width = 960;
export const height = 640;

export function mountDragProbe() {
  const style = document.createElement("style");
  style.textContent = `
    body { margin: 0; color: #eef4ff; background: #191f29; font: 14px sans-serif; user-select: none; }
    #toolbar { position: absolute; left: 24px; top: 16px; display: flex; gap: 10px; }
    button { background: #364961; color: #eef4ff; padding: 8px; border: 1px solid #63748c; }
    #status { position: absolute; left: 24px; top: 66px; }
    #board { position: absolute; left: 24px; top: 104px; width: 912px; height: 512px; overflow: hidden;
      background: #222c39; border: 1px solid #3e4e65; touch-action: none; }
    .card { position: absolute; left: 0; top: 0; width: 124px; height: 54px; padding: 8px;
      box-sizing: border-box; border: 1px solid #6992b7; background: #38516a; border-radius: 4px; }
    .selected { background: #226c87; border-color: #72ecff; }
    svg { position: absolute; left: 0; top: 0; width: 912px; height: 512px; pointer-events: none; }
  `;
  document.head.append(style);
  const toolbar = document.createElement("div");
  toolbar.id = "toolbar";
  const status = document.createElement("output");
  status.id = "status";
  const board = document.createElement("div");
  board.id = "board";
  document.body.append(toolbar, status, board);

  let selected: HTMLElement[] = [];
  let active: { pointerId: number; x: number; y: number; dx: number; dy: number } | null = null;
  let reading = false;
  let links: SVGPathElement[] = [];
  let moves = 0;
  let samples = 0;
  let lastSampleX = -Infinity;
  let outOfOrder = false;

  function configure(count: number, group: number, readGeometry: boolean) {
    active = null;
    reading = readGeometry;
    moves = 0;
    samples = 0;
    lastSampleX = -Infinity;
    outOfOrder = false;
    status.textContent = "ready";
    board.replaceChildren();
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    board.append(svg);
    links = [];
    selected = [];
    for (let i = 0; i < count; i++) {
      const card = document.createElement("div");
      card.id = `card-${i}`;
      card.className = i < group ? "card selected" : "card";
      card.textContent = `Node ${i + 1}`;
      card.style.left = `${24 + (i % 6) * 145}px`;
      card.style.top = `${24 + Math.floor(i / 6) * 56}px`;
      board.append(card);
      if (i < group) {
        selected.push(card);
        const edge = document.createElementNS(svg.namespaceURI, "path") as SVGPathElement;
        edge.setAttribute("fill", "none");
        edge.setAttribute("stroke", "#7adee5");
        edge.setAttribute("stroke-width", "2");
        svg.append(edge);
        links.push(edge);
      }
    }
    paint(0, 0);
  }

  function paint(dx: number, dy: number) {
    for (const [index, card] of selected.entries()) {
      card.style.transform = `translate(${dx}px, ${dy}px)`;
      const x = 148 + index * 145 + dx;
      const y = 50 + dy;
      links[index]!.setAttribute("d", `M ${x} ${y} C ${x + 20} ${y}, ${760 - index * 18} 260, ${800 - index * 18} 260`);
    }
    if (reading) board.getBoundingClientRect();
  }

  const variants = [
    { id: "single", label: "Single card", count: 2, group: 1, read: false },
    { id: "group", label: "Group over cards", count: 18, group: 3, read: false },
    { id: "dense", label: "Dense graph", count: 48, group: 1, read: false },
    { id: "geometry", label: "Dense + sync geometry", count: 48, group: 1, read: true },
  ];
  for (const { id, label, count, group, read } of variants) {
    const button = document.createElement("button");
    button.id = id;
    button.textContent = label;
    button.addEventListener("click", () => configure(count, group, read));
    toolbar.append(button);
  }

  board.addEventListener("pointerdown", event => {
    if (event.button !== 0 || event.target !== selected[0]) return;
    active = { pointerId: event.pointerId, x: event.clientX, y: event.clientY, dx: 0, dy: 0 };
    selected[0]!.setPointerCapture(event.pointerId);
    status.textContent = "dragging";
  });
  window.addEventListener("pointermove", event => {
    if (!active || active.pointerId !== event.pointerId) return;
    active.dx = event.clientX - active.x;
    active.dy = event.clientY - active.y;
    moves++;
    const coalesced = event.getCoalescedEvents?.();
    for (const point of coalesced?.length ? coalesced : [event]) {
      outOfOrder ||= point.clientX <= lastSampleX;
      lastSampleX = point.clientX;
      samples++;
    }
    paint(active.dx, active.dy);
    status.textContent = `dragging ${active.dx},${active.dy}`;
  });
  window.addEventListener("pointerup", event => {
    if (!active || active.pointerId !== event.pointerId || event.button !== 0) return;
    status.textContent = `dropped ${active.dx},${active.dy} after ${moves} moves (${samples} samples)${outOfOrder ? " out of order" : ""}`;
    active = null;
  });
  configure(2, 1, false);
}
