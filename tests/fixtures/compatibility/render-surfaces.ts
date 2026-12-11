import type { IframeOutput } from "../../../js/embedded-entry.ts";
import type { Bench } from "../../../tools/capture-frame.ts";
import { decodePng } from "../../../tools/png.ts";
import { equal, untilFrame, type Probe } from "./diagnostics.ts";

type Runtime = Pick<typeof import("../../../js/embedded-entry.ts"), "registerIframeProvider">;
type BenchCommands = Pick<Bench, "cmd">;
type Color = readonly [number, number, number, number];
const background = [239, 243, 248, 255] as const;
const red = [223, 53, 61, 255] as const;
const teal = [13, 148, 136, 255] as const;

function opts(node: HTMLElement, x: number) {
  node.style.cssText = `position:fixed;left:${x}px;top:22px;width:64px;height:48px;display:block;background:#eff3f8;z-index:999`;
  return node;
}

type PixelSample = readonly [x: number, y: number, color: Color];

async function visiblePixels(bench: BenchCommands, path: string, points: ReadonlyArray<readonly [HTMLElement, Color]>, signal: AbortSignal) {
  const samples = points.map(([el, color]): PixelSample => {
    const { x, y, width, height } = el.getBoundingClientRect();
    if (width <= 0 || height <= 0) throw new Error("Surface fixture has no visible bounds");
    return [x + width / 2, y + height / 2, color];
  });
  await checkPixels(bench, path, samples, signal);
}

async function checkPixels(bench: BenchCommands, path: string, samples: readonly PixelSample[], signal: AbortSignal) {
  const scale = devicePixelRatio;
  let last: unknown;
  for (let i = 0; i < 20; i++) {
    await untilFrame(signal);
    const reply = await bench.cmd({ cmd: "screenshot", path }, 2000);
    if (!reply.screenshot) throw new Error(String(reply.error ?? "Native frame capture is unavailable"));
    const png = decodePng(new Uint8Array(await Bun.file(path).arrayBuffer()));
    const actual = samples.map(([x, y]) => {
      const offset = (Math.floor(y * scale) * png.width + Math.floor(x * scale)) * 4;
      return Array.from(png.data.subarray(offset, offset + 4));
    });
    try {
      equal(actual, samples.map(([, , color]) => [...color]));
      return;
    } catch (e) { last = e; }
  }
  throw last;
}

export function renderSurfaceProbes(runtime: Runtime, bench: BenchCommands, png: string): Probe[] {
  return [
    { name: "Surfaces · Canvas 2D draws DOM images and clears the presented bitmap", timeoutMs: 6500, async run(signal) {
      const canvas = document.createElement("canvas");
      canvas.width = 24;
      canvas.height = 16;
      const image = new Image();
      document.body.append(opts(canvas, 24));
      try {
        const ctx = canvas.getContext("2d");
        if (!ctx) throw new Error("No Canvas 2D context");
        const bitmap = document.createElement("canvas");
        bitmap.width = 2;
        bitmap.height = 2;
        const brush = bitmap.getContext("2d")!;
        brush.fillStyle = "#df353d";
        brush.fillRect(0, 0, 2, 2);
        image.src = bitmap.toDataURL();
        await image.decode();
        ctx.drawImage(image, 0, 0, 24, 16);
        await visiblePixels(bench, png, [[canvas, red]], signal);
        canvas.setAttribute("width", "24");
        equal(Array.from(ctx.getImageData(12, 8, 1, 1).data), [0, 0, 0, 0]);
        await visiblePixels(bench, png, [[canvas, background]], signal);
        ctx.fillStyle = "#df353d";
        ctx.fillRect(0, 0, 24, 16);
        await visiblePixels(bench, png, [[canvas, red]], signal);
        canvas.width = 0;
        await visiblePixels(bench, png, [[canvas, background]], signal);
      } finally { canvas.remove(); }
    } },
    { name: "Surfaces · Large gradient backgrounds keep their tile phase as a clipped canvas scrolls", timeoutMs: 6500, async run(signal) {
      const panel = document.createElement("div");
      const viewport = document.createElement("div");
      const grid = document.createElement("div");
      panel.style.cssText = "position:fixed;left:24px;top:24px;width:210px;height:160px;background:#eff3f8;z-index:999";
      viewport.style.cssText = "position:absolute;left:0;top:0;width:180px;height:120px;overflow:scroll";
      grid.style.cssText = "width:1000px;height:1000px;background-color:white;"
        + "background-image:radial-gradient(circle at 6px 6px, black 0 2px, transparent 2px);"
        + "background-size:12px 12px;background-position:2px 3px;background-repeat:repeat";
      viewport.append(grid);
      panel.append(viewport);
      document.body.append(panel);
      try {
        const { x, y } = viewport.getBoundingClientRect();
        const black = [0, 0, 0, 255] as const;
        const white = [255, 255, 255, 255] as const;
        const outside = [x + 188, y + 8, background] as const;
        await checkPixels(bench, png, [[x + 8, y + 9, black], [x + 14, y + 9, white], outside], signal);
        viewport.scrollTo({ left: 5, top: 4 });
        equal([viewport.scrollLeft, viewport.scrollTop], [5, 4]);
        await checkPixels(bench, png, [[x + 3, y + 5, black], [x + 8, y + 9, white], outside], signal);
      } finally { panel.remove(); }
    } },
    { name: "Surfaces · A fully visible gradient grid paints within its tile budget", timeoutMs: 6500, async run(signal) {
      const grid = document.createElement("div");
      grid.style.cssText = "position:fixed;left:24px;top:24px;width:720px;height:620px;z-index:999;background-color:white;"
        + "background-image:radial-gradient(circle at 4px 4px, black 0 2px, transparent 2px);"
        + "background-size:8px 8px;background-repeat:repeat";
      document.body.append(grid);
      try {
        const { x, y } = grid.getBoundingClientRect();
        const black = [0, 0, 0, 255] as const;
        const white = [255, 255, 255, 255] as const;
        // 7,020 visible tiles. Sample both ends to catch partial painting or offscreen culling.
        await checkPixels(bench, png, [[x + 4, y + 4, black], [x + 8, y + 4, white], [x + 716, y + 612, black]], signal);
        grid.style.backgroundSize = "5px 5px";
        // Going over the budget skips the gradient layer, but leaves its background color.
        await checkPixels(bench, png, [[x + 4, y + 4, white], [x + 716, y + 612, white]], signal);
      } finally { grid.remove(); }
    } },
    { name: "Surfaces · iframe opt-in paints, and a native click unregisters and clears it", timeoutMs: 6500, async run(signal) {
      const source = "<p>trusted local fixture</p>";
      const off = document.createElement("iframe");
      const on = document.createElement("iframe");
      const button = document.createElement("button");
      for (const frame of [off, on]) {
        frame.srcdoc = source;
        frame.width = "64";
        frame.height = "48";
        frame.title = "Fixture";
      }
      opts(off, 24);
      opts(on, 104);
      opts(button, 184);
      button.textContent = "Detach";
      on.setAttribute("data-gpuijs-iframe-provider", "native-probe");
      let opens = 0;
      let disposes = 0;
      let loads = 0;
      let output: IframeOutput | undefined;
      off.addEventListener("load", () => { throw new Error("An unconfigured iframe loaded"); });
      on.addEventListener("load", () => loads++);
      const unregister = runtime.registerIframeProvider("native-probe", {
        allows: (input) => input.kind === "srcdoc" && input.html === source,
        open(_input, sink) {
          opens++;
          output = sink;
          if (!sink.present({ width: 2, height: 2, data: new Uint8Array([...teal, ...teal, ...teal, ...teal]) })) {
            throw new Error("The provider frame was not accepted");
          }
          return { dispose() { disposes++; } };
        },
      });
      button.addEventListener("click", unregister);
      document.body.append(off, on, button);
      try {
        await visiblePixels(bench, png, [[off, background], [on, teal]], signal);
        equal([opens, loads], [1, 1]);
        const rect = button.getBoundingClientRect();
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: {
          kind: "click", x: rect.x + rect.width / 2, y: rect.y + rect.height / 2,
        } }, 3000);
        equal(reply.injected, true);
        await visiblePixels(bench, png, [[off, background], [on, background]], signal);
        equal([disposes, output?.signal.aborted], [1, true]);
        equal(output?.present({ width: 1, height: 1, data: new Uint8Array(teal) }), false);
      } finally {
        unregister();
        off.remove();
        on.remove();
        button.remove();
      }
    } },
  ];
}
