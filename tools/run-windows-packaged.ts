#!/usr/bin/env bun
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Bench } from "./capture-frame.ts";

const launcher = process.argv[2];
if (!launcher || process.platform !== "win32") {
  throw new Error("Usage on Windows: bun tools/run-windows-packaged.ts <portable host.exe>");
}

const profile = mkdtempSync(join(tmpdir(), "gpuijs-portable-"));
const pipe = "\\\\.\\pipe\\gpuijs-portable-" + process.pid;
const child = Bun.spawn([resolve(launcher)], {
  env: {
    ...process.env,
    GPUIJS_BENCH_SOCKET: pipe,
    GPUIJS_BENCH_ISOLATE_POINTER: "1",
    GPUIJS_DATA_DIR: profile,
    GPUIJS_INDEXEDDB: join(profile, "indexeddb.sqlite"),
  },
  stdin: "ignore", stdout: "inherit", stderr: "inherit",
});

async function connect() {
  const deadline = Date.now() + 30_000;
  while (child.exitCode === null && Date.now() < deadline) {
    try {
      return await Bench.connect(pipe);
    } catch (error) {
      const { code } = error as NodeJS.ErrnoException;
      if (code !== "ENOENT" && code !== "ECONNREFUSED" && code !== "EBUSY") throw error;
      await Bun.sleep(100);
    }
  }
  throw new Error("Portable app did not open its bench pipe (exit: " + child.exitCode + ")");
}

type Rect = { x: number; y: number; width: number; height: number; text: string; value: string | null };

try {
  using bench = await connect();
  const waitFor = async (selector: string, found: (rect: Rect) => boolean) => {
    const deadline = Date.now() + 10_000;
    let rect: Rect | null = null;
    do {
      rect = (await bench.cmd({ cmd: "query", selector }, 5000)).rect as Rect | null;
      if (rect && found(rect)) return rect;
      await Bun.sleep(100);
    } while (child.exitCode === null && Date.now() < deadline);
    throw new Error("Portable app did not update " + selector + ": " + JSON.stringify(rect));
  };
  const inject = async (input: Record<string, unknown>) => {
    const reply = await bench.cmd({ cmd: "input", acknowledge: true, input }, 5000);
    assert.equal(reply.injected, true, JSON.stringify(reply));
  };
  const click = (rect: Rect) => inject({
    kind: "click", x: rect.x + rect.width / 2, y: rect.y + rect.height / 2,
  });

  const field = "input[placeholder]";
  await click(await waitFor(field, (rect) => rect.width > 0 && rect.height > 0));
  for (const text of "hello") await inject({ kind: "key", text });
  await waitFor(field, (rect) => rect.value === "hello");
  const counter = "main > button";
  await click(await waitFor(counter, (rect) => rect.text.trim() === "Clicks: 0"));
  await waitFor(counter, (rect) => rect.text.trim() === "Clicks: 1");

  const shot = await bench.cmd({ cmd: "screenshot", path: join(profile, "portable.png") });
  const size = shot.screenshot as { width: number; height: number } | undefined;
  assert.ok(size && size.width > 0 && size.height > 0, JSON.stringify(shot));
  console.log("Portable Windows app passed input, button click, and frame capture:", size.width, size.height);
} finally {
  if (child.exitCode === null) {
    Bun.spawnSync(["taskkill.exe", "/pid", String(child.pid), "/t", "/f"], {
      stdout: "ignore", stderr: "ignore",
    });
    if (child.exitCode === null) child.kill();
  }
  await child.exited;
  rmSync(profile, { recursive: true, force: true, maxRetries: 4, retryDelay: 100 });
}
