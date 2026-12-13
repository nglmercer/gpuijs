#!/usr/bin/env bun
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Bench } from "./capture-frame.ts";

const root = resolve(import.meta.dir, "..");
const profile = mkdtempSync(join(tmpdir(), "gpuijs-input-order-"));
const app = join(profile, "app");
mkdirSync(join(app, "src"), { recursive: true });
mkdirSync(join(app, "node_modules/@gpuijs"), { recursive: true });
writeFileSync(join(app, "package.json"), JSON.stringify({ type: "module" }));
writeFileSync(join(app, "src/main.ts"), `
import "@gpuijs/core/env";
import { Window } from "@gpuijs/core";
new Window({ width: 480, height: 560 });
const open = document.createElement("button");
open.id = "open";
open.textContent = "open";
open.style.position = "absolute";
open.style.left = "20px";
open.style.top = "20px";
open.style.width = "120px";
open.style.height = "44px";
document.body.appendChild(open);
open.addEventListener("click", () => {
  const start = performance.now();
  while (performance.now() - start < 600) {}
  const target = document.createElement("button");
  target.id = "target";
  target.textContent = "target";
  target.style.position = "absolute";
  target.style.left = "180px";
  target.style.top = "180px";
  target.style.width = "160px";
  target.style.height = "80px";
  target.addEventListener("click", () => { target.textContent = "hit"; });
  document.body.appendChild(target);
});
`);
symlinkSync(join(root, "js"), join(app, "node_modules/@gpuijs/core"), "dir");

const benchPath = process.platform === "win32" ? "\\\\.\\pipe\\gpuijs-input-order-" + process.pid : join(profile, "bench.sock");
const cli = join(root, "js/bin/gpuijs.js");
const child = Bun.spawn([process.execPath, cli, "dev", app], {
  env: { ...process.env, GPUIJS_BENCH_SOCKET: benchPath, GPUIJS_BENCH_ISOLATE_POINTER: "1" },
  detached: process.platform !== "win32", stdin: "ignore", stdout: "pipe", stderr: "pipe",
});
const output = Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text()]);
try {
  let bench: Bench | null = null;
  const connectDeadline = Date.now() + 10000;
  while (!bench && Date.now() < connectDeadline) {
    try { bench = await Bench.connect(benchPath); } catch { await Bun.sleep(100); }
  }
  assert.ok(bench, "bench socket did not open");
  using _bench = bench;
  const query = async (selector: string) => {
    const reply = await bench.cmd({ cmd: "query", selector }, 1000);
    return reply.rect as { x: number; y: number; width: number; height: number; text: string } | null;
  };
  const deadline = Date.now() + 10000;
  let open = await query("#open");
  while ((!open || open.width <= 0) && Date.now() < deadline) {
    await Bun.sleep(80);
    open = await query("#open");
  }
  assert.ok(open && open.width > 0, "open button did not render");
  const inject = async (input: Record<string, unknown>) => {
    const reply = await bench.cmd({ cmd: "input", acknowledge: true, input }, 2000);
    assert.equal(reply.injected, true, JSON.stringify(reply));
  };
  await inject({ kind: "click", x: open.x + open.width / 2, y: open.y + open.height / 2 });
  // This coordinate is empty before the first click's work settles. Input ordering must hold it
  // until the commit that creates #target, not hit-test it against the pre-click tree.
  await inject({ kind: "click", x: 220, y: 220 });
  let text = "";
  const hitDeadline = Date.now() + 5000;
  while (text !== "hit" && Date.now() < hitDeadline) {
    await Bun.sleep(50);
    text = (await query("#target"))?.text ?? "";
  }
  assert.equal(text, "hit");
  console.log("input order probe: hit");
} finally {
  if (child.exitCode === null) {
    if (process.platform === "win32") child.kill();
    else {
      try { process.kill(-child.pid, "SIGKILL"); }
      catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
    }
  }
  await child.exited;
  const [out, err] = await output;
  if (out.trim()) console.log(out);
  if (err.trim()) console.error(err);
  rmSync(profile, { recursive: true, force: true });
}
