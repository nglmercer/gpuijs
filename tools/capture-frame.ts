#!/usr/bin/env bun
/**
 * Capture one frame of a gpuijs app, deterministically.
 *
 * Uses the in-host bench `screenshot` command: gpuijs renders the scene
 * offscreen and writes the PNG itself (no compositor, no Xvfb, no external
 * capture tools of any kind). Also dumps bench rects for a selector list
 * to JSON. This is the frame source for UI comparisons
 * (see compare-probe-web.ts).
 *
 * Usage:
 *   bun tools/capture-frame.ts --app-dir examples/desktop-theme-probe \
 *       --out /tmp/frame.png --rects-out /tmp/rects.json \
 *       --selectors selectors.txt
 * Selectors file: one CSS selector per line, with an `@N` suffix for
 * index N (e.g. `.panel@1`).
 */
import { spawn, type ChildProcess } from "node:child_process";
import { connect, type Socket } from "node:net";
import { readFileSync, existsSync } from "node:fs";
import { resolve } from "node:path";

type BenchReply = Record<string, unknown> & { id?: number };

export class Bench {
  private sock: Socket;
  private buf = "";
  private nextId = 1;
  private failure: Error | undefined;
  private waiters = new Map<number, { resolve: (r: BenchReply) => void; reject: (e: Error) => void }>();

  private constructor(sock: Socket) {
    this.sock = sock;
    sock.setEncoding("utf8");
    sock.on("data", (chunk: string) => {
      this.buf += chunk;
      let nl: number;
      while ((nl = this.buf.indexOf("\n")) >= 0) {
        const line = this.buf.slice(0, nl);
        this.buf = this.buf.slice(nl + 1);
        if (!line.trim()) continue;
        const reply = JSON.parse(line) as BenchReply;
        const w = this.waiters.get(reply.id ?? -1);
        if (w) {
          this.waiters.delete(reply.id ?? -1);
          w.resolve(reply);
        }
      }
    });
    sock.on("error", (error) => this.disconnect(error));
    sock.once("close", () => this.disconnect());
  }

  private disconnect(error = new Error("GPUiJS bench connection closed")): void {
    if (this.failure) return;
    this.failure = error;
    for (const waiter of this.waiters.values()) waiter.reject(error);
    this.waiters.clear();
  }

  static connect(path: string, windowId = 1): Promise<Bench> {
    return new Promise((res, rej) => {
      const sock = connect(windowId === 1 ? path : `${path}.${windowId}`);
      sock.once("connect", () => res(new Bench(sock)));
      sock.once("error", rej);
    });
  }

  cmd(payload: Record<string, unknown>, timeoutMs = 30_000): Promise<BenchReply> {
    if (this.failure) return Promise.reject(this.failure);
    timeoutMs *= Number(process.env.GPUIJS_COMPAT_TIME_SCALE ?? 1) || 1;
    const id = this.nextId++;
    return new Promise((resolveP, rejectP) => {
      const timer = setTimeout(() => {
        this.waiters.delete(id);
        rejectP(new Error(`bench cmd ${String(payload.cmd)} timed out`));
      }, timeoutMs);
      this.waiters.set(id, {
        resolve: (r) => { clearTimeout(timer); resolveP(r); },
        reject: (e) => { clearTimeout(timer); rejectP(e); },
      });
      this.sock.write(JSON.stringify({ id, ...payload }) + "\n");
    });
  }

  async query(selector: string, index = 0): Promise<unknown> {
    try {
      const reply = await this.cmd({ cmd: "query", selector, index }, 10_000);
      return reply.rect ?? null;
    } catch {
      return null;
    }
  }

  close(): void {
    this.disconnect();
    this.sock.destroy();
  }
}

export function parseSelectors(path: string | undefined): { selector: string; index: number }[] {
  if (!path) return [];
  const out: { selector: string; index: number }[] = [];
  for (const raw of readFileSync(path, "utf8").split("\n")) {
    const line = raw.trim();
    if (!line || line.startsWith("# ")) continue;
    const at = line.lastIndexOf("@");
    if (at > 0 && /^\d+$/.test(line.slice(at + 1))) {
      out.push({ selector: line.slice(0, at), index: Number(line.slice(at + 1)) });
    } else {
      out.push({ selector: line, index: 0 });
    }
  }
  return out;
}

export interface CaptureOptions {
  appDir: string;
  cmd?: string[];
  out: string;
  rectsOut?: string;
  selectorsFile?: string;
  width?: number;
  height?: number;
  timeoutMs?: number;
}

export interface CaptureResult {
  png: string;
  window: { x: number; y: number; width: number; height: number };
  rects: Record<string, unknown>;
}

function killGroup(proc: ChildProcess): void {
  if (proc.pid == null) return;
  try {
    process.kill(-proc.pid, "SIGTERM");
  } catch {
    try { proc.kill("SIGTERM"); } catch { /* already gone */ }
  }
  setTimeout(() => {
    try { process.kill(-(proc.pid ?? 0), "SIGKILL"); } catch { /* already gone */ }
  }, 5000).unref?.();
}

export async function captureFrame(opts: CaptureOptions): Promise<CaptureResult> {
  const width = opts.width ?? 1400;
  const height = opts.height ?? 1000;
  const timeoutMs = opts.timeoutMs ?? 60_000;
  const sockPath = `/tmp/gpuijs-capture-${process.pid}.sock`;
  const command = opts.cmd ?? ["bun", "./node_modules/.bin/gpuijs", "dev", "."];
  const [bin, ...args] = command;

  const proc = spawn(bin!, args, {
    cwd: opts.appDir,
    detached: true,
    stdio: ["ignore", "ignore", "inherit"],
    env: {
      ...process.env,
      GPUIJS_BENCH_SOCKET: sockPath,
      GPUIJS_WINDOW_SIZE: `${width}x${height}`,
    },
  });

  try {
    let bench: Bench | null = null;
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (proc.exitCode !== null) {
        throw new Error(`app exited early (${proc.exitCode}); see stderr above`);
      }
      try {
        bench = await Bench.connect(sockPath);
        await bench.cmd({ cmd: "query", selector: "div", index: 0 }, 5000);
        break;
      } catch {
        bench?.close();
        bench = null;
        await Bun.sleep(400);
      }
    }
    if (!bench) throw new Error("bench socket never answered");
    await Bun.sleep(1500); // let the first frames settle

    const rects: Record<string, unknown> = {};
    for (const { selector, index } of parseSelectors(opts.selectorsFile)) {
      rects[`${selector}@${index}`] = await bench.query(selector, index);
    }

    const absOut = resolve(opts.out);
    const shot = await bench.cmd({ cmd: "screenshot", path: absOut }, 60_000);
    bench.close();
    if (!existsSync(absOut)) {
      throw new Error(`bench screenshot failed: ${JSON.stringify(shot)}`);
    }
    const info = (shot.screenshot ?? {}) as { width?: number; height?: number };
    const geo = { x: 0, y: 0, width: info.width ?? width, height: info.height ?? height };
    const result: CaptureResult = { png: opts.out, window: geo, rects };
    if (opts.rectsOut) {
      await Bun.write(opts.rectsOut, JSON.stringify({ window: geo, rects }, null, 1));
    }
    return result;
  } finally {
    killGroup(proc);
  }
}

async function main(): Promise<void> {
  const argv = process.argv.slice(2);
  const opts: CaptureOptions = { appDir: "", out: "" };
  const cmd: string[] = [];
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]!;
    const next = () => argv[++i]!;
    switch (a) {
      case "--app-dir": opts.appDir = next(); break;
      case "--out": opts.out = next(); break;
      case "--rects-out": opts.rectsOut = next(); break;
      case "--selectors": opts.selectorsFile = next(); break;
      case "--timeout": opts.timeoutMs = Number(next()) * 1000; break;
      case "--size": {
        const [w, h] = next().split("x").map(Number);
        opts.width = w; opts.height = h;
        break;
      }
      case "--cmd":
        while (i + 1 < argv.length && !argv[i + 1]!.startsWith("--")) cmd.push(argv[++i]!);
        if (cmd.length) opts.cmd = cmd;
        break;
      default:
        throw new Error(`unknown argument: ${a}`);
    }
  }
  if (!opts.appDir || !opts.out) {
    throw new Error("usage: capture-frame.ts --app-dir DIR --out PNG [--rects-out JSON] [--selectors FILE] [--size WxH] [--timeout SECONDS] [--cmd CMD...]");
  }
  const result = await captureFrame(opts);
  console.log(JSON.stringify({
    png: result.png,
    window: result.window,
    ...(opts.rectsOut ? { rects: opts.rectsOut } : {}),
  }));
}

if (import.meta.main) {
  main().catch((e) => {
    console.error(e instanceof Error ? e.message : e);
    process.exit(1);
  });
}
