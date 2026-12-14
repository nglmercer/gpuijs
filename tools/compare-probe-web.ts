#!/usr/bin/env bun
/**
 * Compare the desktop-theme-probe as rendered by gpuijs vs by a web browser
 * (Chromium — Brave headless driven over CDP), element by element.
 *
 * Builds a web copy of the probe (ReactDOM instead of the gpuijs renderer),
 * dumps layout rects for a selector list from both engines, prints the
 * largest geometry differences, measures the select text inset from both
 * screenshots, and writes a pixel-diff image. The gpuijs side is captured
 * with the in-host bench screenshot (capture-frame.ts). No Python, no Xvfb,
 * no ImageMagick: serving is Bun.serve, PNG codec is tools/png.ts, the web
 * side is plain CDP over a WebSocket.
 *
 * Usage: bun tools/compare-probe-web.ts [--limit 25] [--skip-web-build]
 * Outputs: /tmp/ui-diff-report.json, /tmp/ui-diff-web.png,
 *          /tmp/ui-diff-gpuijs.png, /tmp/ui-diff-diff.png
 */
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import {
  cpSync, existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync,
} from "node:fs";
import { dirname, extname, join } from "node:path";
import { captureFrame } from "./capture-frame.ts";
import { decodePng, encodePng, resizeNearest, type PngImage } from "./png.ts";

const HERE = dirname(new URL(import.meta.url).pathname);
const PROBE = join(HERE, "..", "examples", "desktop-theme-probe");
const WEB_DIR = "/tmp/probe-web";
const SIZE = { width: 1400, height: 1000 };
const BRAVE_BIN = process.env.BRAVE_BIN ?? "brave";

const SELECTORS: string[] = [
  ...Array.from({ length: 7 }, (_, i) => `.panel@${i}`),
  ...Array.from({ length: 3 }, (_, i) => `.theme-selector .radio-button-component@${i}`),
  ...Array.from({ length: 3 }, (_, i) => `.theme-selector label > span@${i}`),
  ...Array.from({ length: 3 }, (_, i) => `.theme-selector input[type="radio"]@${i}`),
  "#date-format-select@0", "#time-format-select@0", "#number-format-select@0",
  "#description@0", "#filter@0", "#dialog-form-counts@0",
  "#probe-save@0", "#probe-cancel@0",
  "#modal-probe-dialog@0", "#modal-save@0", "#modal-cancel@0",
  ".abspos-grandparent@0", ".abspos-static@0", "#abspos-child@0",
  "#app-menu-bar@0", "h2@1",
  ...Array.from({ length: 3 }, (_, i) => `.alignment-panel input[type="checkbox"]@${i}`),
];

interface Rect { x: number; y: number; width: number; height: number }

function buildWeb(): void {
  const src = "/tmp/probe-web-src";
  mkdirSync(src, { recursive: true });
  mkdirSync(WEB_DIR, { recursive: true });
  cpSync(join(PROBE, "src/main.tsx"), join(src, "main.tsx"));
  cpSync(join(PROBE, "src/app.css"), join(src, "app.css"));
  for (const svg of ["ghd_light.svg", "ghd_dark.svg"]) {
    cpSync(join(PROBE, "public", svg), join(WEB_DIR, svg));
  }
  const link = join(src, "node_modules");
  if (!existsSync(link)) symlinkSync(join(PROBE, "node_modules"), link);
  let text = readFileSync(join(src, "main.tsx"), "utf8");
  text = text
    .replace("import { render } from '@gpuijs/core/react'", "import { createRoot } from 'react-dom/client'")
    .replace("render(<App />)", "createRoot(document.getElementById('root')!).render(<App />)")
    .replaceAll("file:///__desktop_app__/static/ghd_light.svg", "/ghd_light.svg")
    .replaceAll("file:///__desktop_app__/static/ghd_dark.svg", "/ghd_dark.svg");
  writeFileSync(join(src, "main.tsx"), text);
  const built = spawnSync("bun", ["build", join(src, "main.tsx"), "--outdir", WEB_DIR, "--target=browser"], {
    encoding: "utf8",
  });
  if (built.status !== 0) throw new Error(`bun build failed:\n${built.stderr}\n${built.stdout}`);
  writeFileSync(
    join(WEB_DIR, "index.html"),
    '<!doctype html><html><head><meta charset="utf-8">' +
      '<link rel="stylesheet" href="/main.css"></head>' +
      '<body><div id="root"></div>' +
      '<script type="module" src="/main.js"></script></body></html>',
  );
}

const MIME: Record<string, string> = {
  ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml",
};

function serveWebDir(): { port: number; stop: () => void } {
  const server = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    fetch(req) {
      const path = new URL(req.url).pathname;
      const file = join(WEB_DIR, path === "/" ? "index.html" : path);
      if (!existsSync(file)) return new Response("not found", { status: 404 });
      return new Response(Bun.file(file), { headers: { "content-type": MIME[extname(file)] ?? "application/octet-stream" } });
    },
  });
  return { port: server.port, stop: () => { void server.stop(true); } };
}

async function freePort(): Promise<number> {
  const srv = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch: () => new Response("ok") });
  const port = srv.port;
  await srv.stop(true);
  return port;
}

export class Cdp {
  private ws: WebSocket;
  private nextId = 1;
  private waiters = new Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }>();
  private eventWaiters = new Map<string, ((v: any) => void)[]>();

  constructor(ws: WebSocket) {
    this.ws = ws;
    ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(String(ev.data));
      if (msg.id != null) {
        const w = this.waiters.get(msg.id);
        if (w) {
          this.waiters.delete(msg.id);
          if (msg.error) w.reject(new Error(`CDP error: ${JSON.stringify(msg.error)}`));
          else w.resolve(msg.result);
        }
      } else if (msg.method) {
        const list = this.eventWaiters.get(msg.method) ?? [];
        this.eventWaiters.delete(msg.method);
        for (const fn of list) fn(msg.params);
      }
    });
  }

  static connect(url: string): Promise<Cdp> {
    return new Promise((res, rej) => {
      const ws = new WebSocket(url);
      ws.addEventListener("open", () => res(new Cdp(ws)), { once: true });
      ws.addEventListener("error", (e) => rej(new Error(`CDP websocket failed: ${String(e)}`)), { once: true });
    });
  }

  send(method: string, params: Record<string, unknown> = {}): Promise<any> {
    const id = this.nextId++;
    return new Promise((resolveP, rejectP) => {
      this.waiters.set(id, { resolve: resolveP, reject: rejectP });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  waitEvent(method: string, timeoutMs: number): Promise<any> {
    return new Promise((resolveP) => {
      const timer = setTimeout(() => resolveP(null), timeoutMs);
      const list = this.eventWaiters.get(method) ?? [];
      list.push((v) => { clearTimeout(timer); resolveP(v); });
      this.eventWaiters.set(method, list);
    });
  }

  async evaluate(expression: string): Promise<any> {
    const r = await this.send("Runtime.evaluate", { expression, returnByValue: true });
    if (r.exceptionDetails) throw new Error(`page JS failed: ${JSON.stringify(r.exceptionDetails)}`);
    return r.result?.value;
  }

  close(): void {
    this.ws.close();
  }
}

function rectsExpression(): string {
  return (
    `(() => { const SELECTORS = ${JSON.stringify(SELECTORS)}; const out = {};` +
    " for (const spec of SELECTORS) {" +
    " const at = spec.lastIndexOf('@'); const sel = spec.slice(0, at), idx = Number(spec.slice(at + 1));" +
    " const el = document.querySelectorAll(sel)[idx];" +
    " if (!el) { out[spec] = null; continue; }" +
    " const r = el.getBoundingClientRect();" +
    " out[spec] = { x: r.x, y: r.y, width: r.width, height: r.height }; }" +
    " return JSON.stringify(out); })()"
  );
}

async function webCapture(url: string): Promise<Record<string, Rect | null>> {
  const port = await freePort();
  const profile = `/tmp/gpuijs-brave-profile-${process.pid}`;
  const proc: ChildProcess = spawn(BRAVE_BIN, [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--hide-scrollbars",
    `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`,
    `--window-size=${SIZE.width},${SIZE.height}`, "about:blank",
  ], { detached: true, stdio: "ignore" });

  try {
    let wsUrl: string | null = null;
    const deadline = Date.now() + 30_000;
    while (Date.now() < deadline && !wsUrl) {
      try {
        const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
        const page = (targets as any[]).find((t) => t.type === "page");
        if (page?.webSocketDebuggerUrl) wsUrl = page.webSocketDebuggerUrl;
      } catch { /* not up yet */ }
      if (!wsUrl) await Bun.sleep(300);
    }
    if (!wsUrl) throw new Error("Brave CDP endpoint never came up");

    const cdp = await Cdp.connect(wsUrl);
    try {
      await cdp.send("Page.enable");
      await cdp.send("Runtime.enable");
      await cdp.send("Emulation.setDeviceMetricsOverride", {
        width: SIZE.width, height: SIZE.height, deviceScaleFactor: 1, mobile: false,
      });
      const loaded = cdp.waitEvent("Page.loadEventFired", 30_000);
      await cdp.send("Page.navigate", { url });
      await loaded;
      // Wait until the app rendered the measured elements, then settle.
      const readyDeadline = Date.now() + 30_000;
      let rects: Record<string, Rect | null> = {};
      while (Date.now() < readyDeadline) {
        const raw = await cdp.evaluate(rectsExpression());
        rects = JSON.parse(raw) as Record<string, Rect | null>;
        if (rects["#date-format-select@0"]) break;
        await Bun.sleep(400);
      }
      await Bun.sleep(1500); // let images/fonts settle
      const raw = await cdp.evaluate(rectsExpression());
      rects = JSON.parse(raw) as Record<string, Rect | null>;
      const shot = await cdp.send("Page.captureScreenshot", { format: "png" });
      await Bun.write("/tmp/ui-diff-web.png", Buffer.from(shot.data, "base64"));
      return rects;
    } finally {
      cdp.close();
    }
  } finally {
    if (proc.pid != null) {
      try { process.kill(-proc.pid, "SIGTERM"); } catch { /* gone */ }
      setTimeout(() => {
        try { process.kill(-(proc.pid ?? 0), "SIGKILL"); } catch { /* gone */ }
      }, 3000).unref?.();
    }
  }
}

async function gpuijsCapture(): Promise<Record<string, Rect | null>> {
  const selFile = "/tmp/ui-diff-selectors.txt";
  await Bun.write(selFile, SELECTORS.join("\n") + "\n");
  const result = await captureFrame({
    appDir: PROBE,
    out: "/tmp/ui-diff-gpuijs.png",
    rectsOut: "/tmp/ui-diff-gpuijs-rects.json",
    selectorsFile: selFile,
    width: SIZE.width,
    height: SIZE.height,
    timeoutMs: 180_000,
  });
  return result.rects as Record<string, Rect | null>;
}

function grayAt(img: PngImage, x: number, y: number): number {
  const i = (y * img.width + x) * 4;
  return Math.round(
    0.299 * img.data[i]! + 0.587 * img.data[i + 1]! + 0.114 * img.data[i + 2]!,
  );
}

/** Pixels from the rect's left edge to the first dark text column. */
function inkInset(img: PngImage, rect: Rect): number | null {
  const x = Math.round(rect.x), y = Math.round(rect.y);
  const w = Math.round(rect.width), h = Math.round(rect.height);
  // Text ink is near-black; the border is mid-gray. Scan just inside the
  // border rows for the first column with dark ink.
  for (let cx = 2; cx < w; cx++) {
    let dark = 0;
    for (let cy = 2; cy < h - 1; cy++) {
      const px = x + cx, py = y + cy;
      if (px < 0 || py < 0 || px >= img.width || py >= img.height) continue;
      if (grayAt(img, px, py) < 90) dark++;
    }
    if (dark >= 2) return cx;
  }
  return null;
}

/**
 * Pixel difference approximating ImageMagick `compare -metric AE` (so the
 * numbers stay roughly comparable with earlier reports; verified within
 * ~10% against ImageMagick on the same files): per pixel, take the max
 * absolute per-channel difference; differences <= 2 (fuzz) count as zero,
 * larger ones contribute maxDiff/255. AE is the mean over all pixels, and
 * the reported count is AE * pixelCount.
 */
function pixelDiff(web: PngImage, gpu: PngImage): { ae: number; aeNormalized: number; diff: PngImage } {
  const g = resizeNearest(gpu, web.width, web.height);
  const total = web.width * web.height;
  const diffData = new Uint8Array(web.data.length);
  let sum = 0;
  for (let i = 0; i < total; i++) {
    const o = i * 4;
    let m = 0;
    for (let c = 0; c < 4; c++) {
      const d = Math.abs(web.data[o + c]! - g.data[o + c]!);
      if (d > m) m = d;
    }
    if (m > 2) {
      sum += m / 255;
      diffData[o] = 255; diffData[o + 1] = 0; diffData[o + 2] = 0; diffData[o + 3] = 255;
    } else {
      diffData[o] = Math.round(g.data[o]! * 0.4);
      diffData[o + 1] = Math.round(g.data[o + 1]! * 0.4);
      diffData[o + 2] = Math.round(g.data[o + 2]! * 0.4);
      diffData[o + 3] = 255;
    }
  }
  const aeNormalized = sum / total;
  return {
    ae: aeNormalized * total,
    aeNormalized,
    diff: { width: web.width, height: web.height, data: diffData },
  };
}

type RectFields = Partial<Record<"x" | "y" | "width" | "height", unknown>>;

function pick(r: RectFields | null): RectFields | null {
  if (!r) return null;
  const out: RectFields = {};
  for (const k of ["x", "y", "width", "height"] as const) {
    const v = r[k];
    out[k] = typeof v === "number" ? Math.round(v * 10) / 10 : v;
  }
  return out;
}

async function main(): Promise<void> {
  const argv = process.argv.slice(2);
  let limit = 25;
  let skipBuild = false;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--limit") limit = Number(argv[++i]);
    else if (argv[i] === "--skip-web-build") skipBuild = true;
    else throw new Error(`unknown argument: ${argv[i]}`);
  }

  if (!skipBuild) buildWeb();
  const server = serveWebDir();
  let web: Record<string, Rect | null>;
  try {
    web = await webCapture(`http://127.0.0.1:${server.port}/`);
  } finally {
    server.stop();
  }
  const gpu = await gpuijsCapture();

  const rows = SELECTORS.map((spec) => {
    const w = web[spec] as RectFields | null | undefined;
    const g = gpu[spec] as RectFields | null | undefined;
    if (!w || !g) return { selector: spec, web: pick(w ?? null), gpuijs: pick(g ?? null), delta: null as any };
    const delta: Record<string, number> = {};
    for (const k of ["x", "y", "width", "height"] as const) {
      const wv = w[k], gv = g[k];
      delta[k] = typeof wv === "number" && typeof gv === "number"
        ? Math.round((gv - wv) * 10) / 10
        : Number.NaN;
    }
    delta.max = Math.max(...["x", "y", "width", "height"].map((k) => Math.abs(delta[k]!)).filter((v) => !Number.isNaN(v)));
    return { selector: spec, web: pick(w), gpuijs: pick(g), delta };
  });
  rows.sort((a, b) => (b.delta?.max ?? -1) - (a.delta?.max ?? -1));

  const webImg = decodePng(new Uint8Array(await readFileSync("/tmp/ui-diff-web.png")));
  const gpuImg = decodePng(new Uint8Array(await readFileSync("/tmp/ui-diff-gpuijs.png")));
  const insets: Record<string, number | null> = {};
  for (const [name, rects, img] of [["web", web, webImg], ["gpuijs", gpu, gpuImg]] as const) {
    const rect = rects["#date-format-select@0"];
    insets[name] = rect ? inkInset(img, rect) : null;
  }

  const { ae, aeNormalized, diff } = pixelDiff(webImg, gpuImg);
  await Bun.write("/tmp/ui-diff-diff.png", encodePng(diff));

  const report = {
    rows,
    select_text_inset_px: insets,
    differing_pixels: { ae, ae_normalized: aeNormalized },
  };
  await Bun.write("/tmp/ui-diff-report.json", JSON.stringify(report, null, 1));

  console.log(`${"selector".padEnd(52)} ${"dx".padStart(6)} ${"dy".padStart(6)} ${"dw".padStart(6)} ${"dh".padStart(6)}`);
  for (const r of rows.slice(0, limit)) {
    if (!r.delta) {
      console.log(`${r.selector.padEnd(52)}  web=${JSON.stringify(r.web)} gpuijs=${JSON.stringify(r.gpuijs)}`);
    } else {
      const f = (n: number) => n.toFixed(1).padStart(6);
      console.log(`${r.selector.padEnd(52)} ${f(r.delta.x)} ${f(r.delta.y)} ${f(r.delta.width)} ${f(r.delta.height)}`);
    }
  }
  console.log(`select text inset: web=${insets.web}px gpuijs=${insets.gpuijs}px`);
  console.log(`differing pixels (AE): ${ae} (${aeNormalized})`);
  console.log("report: /tmp/ui-diff-report.json  diff: /tmp/ui-diff-diff.png");
}

if (import.meta.main) {
  main().catch((e) => {
    console.error(e instanceof Error ? e.stack ?? e.message : e);
    process.exit(1);
  });
}
