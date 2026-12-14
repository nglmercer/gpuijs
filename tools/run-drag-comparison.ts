#!/usr/bin/env bun
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { Bench } from "./capture-frame.ts";
import { Cdp } from "./compare-probe-web.ts";
import { height, width } from "./fixtures/drag/page.ts";

type Rect = { x: number; y: number; width: number; height: number; text: string };
type Pointer = { kind: "move" | "click" | "mousedown" | "mouseup"; x: number; y: number; button?: "left" };
type Timing = { ms: number | null; drawStartMs?: number; presentStartMs?: number; reason?: string };
type Driver = {
  query(selector: string): Promise<Rect | null>;
  input(pointer: Pointer, measured?: boolean): Promise<Timing | undefined>;
  screenshot(path: string): Promise<void>;
};

const root = resolve(import.meta.dir, "..");
const fixture = join(import.meta.dir, "fixtures/drag");
const output = mkdtempSync(join(tmpdir(), "gpuijs-drag-"));
console.log(`Artifacts: ${output}`);

async function until<T>(read: () => Promise<T | null | undefined>, context: string): Promise<T> {
  const end = performance.now() + 8000;
  do {
    const value = await read();
    if (value != null) return value;
    await Bun.sleep(35);
  } while (performance.now() < end);
  throw new Error(`Timed out waiting for ${context}`);
}

async function withNative(run: (driver: Driver) => Promise<unknown>) {
  const socket = process.platform === "win32"
    ? `\\\\.\\pipe\\gpuijs-drag-${process.pid}` : join(output, "bench.sock");
  const binary = process.platform === "win32" ? "gpuijs.exe" : "gpuijs";
  const child = Bun.spawn([process.env.GPUIJS_HOST ?? join(root, "target/debug", binary), join(fixture, "main.ts")], {
    env: { ...process.env, GPUIJS_BENCH_SOCKET: socket, GPUIJS_BENCH_ISOLATE_POINTER: "1", GPUIJS_DATA_DIR: output },
    stdout: "inherit", stderr: "inherit",
  });
  try {
    using bench = await until(() => Bench.connect(socket).catch(() => null), "GPUiJS bench socket");
    return await run({
      async query(selector) {
        return await bench.query(selector) as Rect | null;
      },
      async input(input, measured) {
        const result = await bench.cmd({ cmd: "input", input, acknowledge: !measured }, 3500);
        if (result.error) throw new Error(String(result.error));
        if (!measured) return;
        return result as Timing;
      },
      async screenshot(path) {
        const result = await bench.cmd({ cmd: "screenshot", path }, 5000);
        assert.ok(result.screenshot, JSON.stringify(result));
      },
    });
  } finally {
    child.kill();
    await child.exited;
  }
}

async function withBrowser(run: (driver: Driver) => Promise<unknown>) {
  const entry = await Bun.build({ entrypoints: [join(fixture, "page.ts")], target: "browser" });
  assert(entry.success, JSON.stringify(entry.logs));
  const code = await entry.outputs[0]!.text();
  const server = Bun.serve({
    hostname: "127.0.0.1", port: 0,
    fetch(request) {
      if (new URL(request.url).pathname === "/page.js") {
        return new Response(code, { headers: { "content-type": "text/javascript" } });
      }
      return new Response('<!doctype html><meta charset="utf-8"><script type="module">import { mountDragProbe } from "/page.js"; mountDragProbe();</script>', {
        headers: { "content-type": "text/html" },
      });
    },
  });
  const profile = join(output, "chrome");
  let child: ReturnType<typeof Bun.spawn> | undefined;
  try {
    child = Bun.spawn([process.env.CHROME_BIN ?? "chromium", "--headless", "--remote-debugging-port=0",
      `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check", "about:blank"], {
      stdout: "ignore", stderr: "ignore",
    });
    const portFile = join(profile, "DevToolsActivePort");
    const port = await until(async () => {
      const text = await Bun.file(portFile).text().catch(() => "");
      return text.split("\n")[0] || null;
    }, "Chromium CDP");
    const targets = await fetch(`http://127.0.0.1:${port}/json/list`).then(response => response.json()) as { type: string; webSocketDebuggerUrl: string }[];
    const page = await Cdp.connect(targets.find(target => target.type === "page")!.webSocketDebuggerUrl);
    try {
      await page.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
      await page.send("Page.navigate", { url: server.url.href });
      return await run({
        query: (selector) => page.evaluate(`(() => {
          const el = document.querySelector(${JSON.stringify(selector)});
          return el ? { ...el.getBoundingClientRect().toJSON(), text: el.textContent } : null;
        })()`),
        async input(input, measured) {
          if (measured) {
            await page.evaluate(`void (window.frameProbe = new Promise(resolve => window.addEventListener("pointermove", event => {
              requestAnimationFrame(() => requestAnimationFrame(() => resolve(performance.now() - event.timeStamp)));
            }, { once:true, capture:true })))`);
          }
          const send = (type: string, button: string, buttons: number) => page.send("Input.dispatchMouseEvent", {
            type, x: input.x, y: input.y, button, buttons, clickCount: type === "mouseMoved" ? 0 : 1,
          });
          if (input.kind === "move") await send("mouseMoved", "none", input.button ? 1 : 0);
          if (input.kind === "mousedown" || input.kind === "click") await send("mousePressed", "left", 1);
          if (input.kind === "mouseup" || input.kind === "click") await send("mouseReleased", "left", 0);
          if (measured) {
            const result = await page.send("Runtime.evaluate", { expression: "window.frameProbe", awaitPromise: true, returnByValue: true, timeout: 3000 });
            assert(!result.exceptionDetails, JSON.stringify(result.exceptionDetails));
            return { ms: result.result.value };
          }
        },
        async screenshot(path) {
          const { data } = await page.send("Page.captureScreenshot", { format: "png" });
          await Bun.write(path, Buffer.from(data, "base64"));
        },
      });
    } finally {
      page.close();
    }
  } finally {
    child?.kill();
    await child?.exited;
    await server.stop(true);
    rmSync(profile, { recursive: true, force: true });
  }
}

async function compare(driver: Driver, engine: string) {
  const cases = ["single", "group", "dense", "geometry", "burst", "rapid-drop"];
  const results = [];
  for (const scenario of cases) {
    const burst = scenario === "burst" || scenario === "rapid-drop";
    const rapidDrop = scenario === "rapid-drop";
    const button = await until(() => driver.query(`#${burst ? "geometry" : scenario}`), "scenario toolbar");
    await driver.input({ kind: "click", x: button.x + button.width / 2, y: button.y + button.height / 2 });
    await until(async () => (await driver.query("#status"))?.text === "ready" ? true : null, "ready graph");
    const node = await until(() => driver.query("#card-0"), "first card");
    const other = await until(() => driver.query("#card-1"), "neighbor");
    const x = Math.round(node.x + 50);
    const y = Math.round(node.y + 24);
    await driver.input({ kind: "move", x, y });
    await driver.input({ kind: "mousedown", button: "left", x, y });
    await until(async () => (await driver.query("#status"))?.text === "dragging" ? true : null, "drag start");
    const samples: Timing[] = [];
    const steps = burst ? 80 : 10;
    const queued: Promise<Timing | undefined>[] = [];
    const started = performance.now();
    for (let step = 1; step <= steps; step++) {
      const dx = Math.round(step * 280 / steps);
      const dy = Math.round(step * 168 / steps);
      const motion = driver.input({ kind: "move", button: "left", x: x + dx, y: y + dy }, !burst);
      if (burst) {
        queued.push(motion);
        await Bun.sleep(1);
      } else {
        const timing = await motion;
        if (timing) samples.push(timing);
      }
    }
    const release = { kind: "mouseup", button: "left", x: x + 280, y: y + 168 } as const;
    if (rapidDrop) queued.push(driver.input(release));
    await Promise.all(queued);
    const moved = await until(async () => {
      const rect = await driver.query("#card-0");
      return rect && Math.abs(rect.x - node.x - 280) < 1 && Math.abs(rect.y - node.y - 168) < 1 ? rect : null;
    }, `${scenario}: final move`);
    const wallMs = performance.now() - started;
    if (!rapidDrop) {
      await driver.screenshot(join(output, `${engine}-${scenario}-drag.png`));
      await driver.input(release);
    }
    const drop = await until(async () => {
      const text = (await driver.query("#status"))?.text;
      return text?.startsWith("dropped 280,168") ? text : null;
    }, `${scenario}: pointerup`);
    if (engine === "gpuijs") {
      assert.match(drop, new RegExp(`\\(${steps} samples\\)$`), `${scenario}: lost raw pointer positions`);
    }
    await driver.input({ kind: "move", x: x + 325, y: y + 168 });
    const after = await driver.query("#card-0");
    assert.equal(after?.x, moved.x, `${scenario}: card still moved after release`);
    const neighbor = await driver.query("#card-1");
    assert.equal(neighbor?.x, other.x + (scenario === "group" ? 280 : 0), `${scenario}: wrong card moved`);
    await driver.screenshot(join(output, `${engine}-${scenario}-drop.png`));
    const measured = samples.flatMap(sample => sample.ms == null ? [] : [sample.ms]).sort((a, b) => a - b);
    const p = (q: number) => measured.length ? measured[Math.ceil(q * measured.length) - 1] : null;
    const result = { scenario, p50: p(0.5), p95: p(0.95), measured: measured.length, wallMs, drop, samples };
    console.log(engine, scenario, JSON.stringify({ p50: result.p50, p95: result.p95, measured: result.measured, wallMs, drop }));
    results.push(result);
  }
  return results;
}

const report: Record<string, unknown> = {};
const target = process.argv[2];
assert(target == null || target === "native" || target === "web", "Expected an optional native or web argument");
if (target !== "native") report.chromiumNextFrame = await withBrowser(driver => compare(driver, "chromium"));
if (target !== "web") report.gpuijsGpuCompletion = await withNative(driver => compare(driver, "gpuijs"));
await Bun.write(join(output, "report.json"), JSON.stringify(report, null, 2));
