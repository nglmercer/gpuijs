#!/usr/bin/env bun
import { fileURLToPath } from "node:url";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { progressPrefix, reportPrefix, type Report } from "../tests/fixtures/compatibility/diagnostics.ts";

let match = "";
let json = false;
let runtime = process.env.GPUIJS_COMPAT_RUNTIME;
const args = process.argv.slice(2);
for (let i = 0; i < args.length; i++) {
  if (args[i] === "--json") json = true;
  else if (args[i] === "--match" && args[i + 1] && !args[i + 1].startsWith("--")) match = args[++i];
  else if (args[i] === "--runtime" && args[i + 1] && !args[i + 1].startsWith("--")) runtime = resolve(args[++i]);
  else {
    console.error("Usage: bun tools/run-compatibility.ts [--match substring] [--runtime bundle.js] [--json]");
    process.exit(2);
  }
}

const host = process.env.GPUIJS_HOST ?? fileURLToPath(new URL(`../target/debug/gpuijs${process.platform === "win32" ? ".exe" : ""}`, import.meta.url));
const entry = fileURLToPath(new URL("../tests/fixtures/compatibility/main.ts", import.meta.url));
const profile = mkdtempSync(join(tmpdir(), "gpuijs-compat-"));
const benchSocket = process.platform === "win32" ? `\\\\.\\pipe\\gpuijs-compat-${process.pid}` : join(profile, "bench.sock");
const surfacePath = process.env.GPUIJS_COMPAT_SURFACE ?? join(profile, "compatibility-surface.png");
const cleanProfile = () => rmSync(profile, { recursive: true, force: true });
process.once("exit", cleanProfile);
const child = Bun.spawn([host, entry], {
  env: {
    ...process.env, GPUIJS_COMPAT_REPORT: "1", GPUIJS_COMPAT_MATCH: match, GPUIJS_COMPAT_RUNTIME: runtime,
    GPUIJS_DATA_DIR: profile, GPUIJS_INDEXEDDB: join(profile, "indexeddb.sqlite"),
    GPUIJS_BENCH_SOCKET: benchSocket,
    GPUIJS_COMPAT_SURFACE: surfacePath,
    GPUIJS_COMPAT_CAPTURE_DIR: dirname(surfacePath),
    GPUIJS_BENCH_ISOLATE_POINTER: "1",
    GPUIJS_BENCH_STARTUP: "queue-title",
  },
  detached: true,
  stdout: "pipe",
  stderr: "pipe",
});

const stop = (signal: NodeJS.Signals) => {
  try { process.kill(-child.pid, signal); } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
  }
};
let expired = false;
let forceStop: ReturnType<typeof setTimeout> | undefined;
const timeoutMs = Number(process.env.GPUIJS_COMPAT_TIMEOUT_MS ?? 40_000);
if (!Number.isFinite(timeoutMs) || timeoutMs <= 0) {
  console.error("GPUIJS_COMPAT_TIMEOUT_MS expects a positive number of milliseconds");
  process.exit(2);
}
const timeout = setTimeout(() => {
  expired = true;
  stop("SIGTERM");
  forceStop = setTimeout(() => stop("SIGKILL"), 1000);
}, timeoutMs);
const interrupts = ["SIGINT", "SIGTERM"] as const;
const interrupt = () => {
  stop("SIGTERM");
  forceStop ??= setTimeout(() => stop("SIGKILL"), 1000);
};
for (const signal of interrupts) process.once(signal, interrupt);
const [stdout, stderr, code] = await Promise.all([
  new Response(child.stdout).text(),
  new Response(child.stderr).text(),
  child.exited,
]).finally(() => {
  clearTimeout(timeout);
  clearTimeout(forceStop);
  for (const signal of interrupts) process.removeListener(signal, interrupt);
});
const lines = stdout.split("\n");
const line = lines.find((row) => row.startsWith(reportPrefix));
if (expired || code !== 0 || !line) {
  console.error(expired ? "GPUiJS timed out collecting compatibility results" : `GPUiJS exited with code ${code} before completing the report`);
  const lastProbe = lines.findLast((row) => row.startsWith(progressPrefix));
  if (lastProbe) console.error(`Last started probe: ${lastProbe.slice(progressPrefix.length)}`);
  const log = lines.filter((row) => !row.startsWith(progressPrefix)).join("\n").trim();
  if (log) console.error(log);
  if (stderr) console.error(stderr.trim());
  process.exit(1);
}

const report = JSON.parse(line.slice(reportPrefix.length)) as Report;
if (!report.results.length) {
  console.error(`No compatibility probes match ${JSON.stringify(match)}`);
  process.exit(2);
}
const ok = report.results.every((r) => r.status === "passed") && report.errors.length === 0;
if (json) {
  console.log(JSON.stringify(report, null, 2));
} else {
  console.log(`GPUiJS compatibility lab · ${report.viewport.width} × ${report.viewport.height}`);
  for (const { name, status, ms, detail } of report.results) {
    console.log(`${status.padEnd(7)} ${name} (${ms} ms)${detail ? " — " + detail : ""}`);
  }
  for (const error of report.errors) console.error(error);
  console.log(`${report.results.filter((r) => r.status === "passed").length}/${report.results.length} passed`);
}
process.exitCode = ok ? 0 : 1;
