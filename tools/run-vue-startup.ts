#!/usr/bin/env bun
// Exercise the Vue demo through the public dev command or a portable launcher.
import assert from "node:assert/strict";
import { cpSync, mkdirSync, mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { Bench } from "./capture-frame.ts";

const root = resolve(import.meta.dir, "..");
const profile = mkdtempSync(join(tmpdir(), "gpuijs-vue-"));
const cli = join(root, "js/bin/gpuijs.js");
const screenshot = process.env.GPUIJS_VUE_SCREENSHOT;
const timeoutMs = 30_000;
const benchPath = join(profile, "view.sock");
const { GPUIJS_WINDOW_SIZE: _fixedSize, ...env } = process.env;

async function withApp<T>(app: string, run: (app: Bun.Subprocess<"ignore", "pipe", "pipe">) => Promise<T>, launcher?: string) {
  const data = join(profile, "data-" + basename(app));
  const state = join(profile, "state");
  mkdirSync(data);
  const child = Bun.spawn(launcher ? [launcher] : [process.execPath, cli, "dev", app], {
    env: {
      ...env,
      GPUIJS_DATA_DIR: data,
      GPUIJS_INDEXEDDB: join(data, "indexeddb.sqlite"),
      GPUIJS_BENCH_SOCKET: benchPath,
      ...(launcher && { XDG_DATA_HOME: data, XDG_CACHE_HOME: join(profile, "cache"), XDG_STATE_HOME: state }),
    },
    detached: true, stdin: "ignore", stdout: "pipe", stderr: "pipe",
  });
  const output = Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text()]);
  let failure: unknown;
  let result: T | undefined;
  try {
    result = await run(child);
  } catch (error) {
    failure = error;
  } finally {
    if (child.exitCode === null) {
      try { process.kill(-child.pid, "SIGKILL"); }
      catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
    }
    await child.exited;
  }
  const [out, err] = await output;
  if (failure && launcher) {
    const log = Bun.file(join(state, "vue-demo.log"));
    if (await log.exists()) return { result, out, err: `${err}\n${await log.text()}`, failure };
  }
  return { result, out, err, failure };
}

async function captureDemo(child: Bun.Subprocess) {
  const deadline = Date.now() + timeoutMs;
  const query = async (bench: Bench, selector: string, index = 0) => {
    const reply = await bench.cmd({ cmd: "query", selector, index }, 1000);
    return reply.rect as { x: number; y: number; width: number; height: number; text: string; value: string | null } | null;
  };
  while (child.exitCode === null && Date.now() < deadline) {
    try {
      using bench = await Bench.connect(benchPath);
      const title = await query(bench, "h1");
      if (title?.text !== "Todos" || title.height <= 0) {
        await Bun.sleep(80);
        continue;
      }
      const firstTodo = await query(bench, "li");
      assert.match(firstTodo?.text ?? "", /Render Vue with GPUI/);
      // There is deliberately no GPUIJS_WINDOW_SIZE override: the capture comes from
      // the size chosen by the app's constructor, not a bench option.
      const shot = await bench.cmd({ cmd: "screenshot", path: screenshot ? resolve(screenshot) : join(profile, "vue.png") }, 5000);
      const size = shot.screenshot as { width: number; height: number } | undefined;
      assert.ok(size, JSON.stringify(shot));
      assert.deepEqual([size.width, size.height], [480, 560], "the native window must use the demo's constructor options");
      const field = "input[placeholder]";
      const draft = await query(bench, field);
      assert.ok(draft && draft.width > 0 && draft.height > 0);
      const inject = async (input: Record<string, unknown>) => {
        const reply = await bench.cmd({ cmd: "input", acknowledge: true, input }, 2000);
        assert.equal(reply.injected, true, JSON.stringify(reply));
      };
      const type = async (word: string) => {
        for (const text of word) await inject({ kind: "key", text });
      };
      const waitForValue = async (expected: string) => {
        const deadline = Date.now() + 4000;
        let value = (await query(bench, field))?.value;
        while (value !== expected && Date.now() < deadline) {
          await Bun.sleep(50);
          value = (await query(bench, field))?.value;
        }
        assert.equal(value, expected);
      };
      await inject({ kind: "click", x: draft.x + draft.width / 2, y: draft.y + draft.height / 2 });
      await type("midi");
      await waitForValue("midi");
      const modifiers = process.platform === "darwin" ? { platform: true } : { control: true };
      await inject({ kind: "key", text: "a", modifiers });
      // A modified shortcut must select the draft without inserting its key character;
      // the next typed character then replaces the whole selection.
      await type("x");
      await waitForValue("x");
      await inject({ kind: "key", text: "a", modifiers });
      await inject({ kind: "key", text: "backspace" });
      await waitForValue("");
      await type("midi");
      await inject({ kind: "key", text: "enter" });
      // An input acknowledgement arrives before Vue's updated list can reach the host.
      const commitDeadline = Date.now() + 5000;
      let addedTodo = "";
      let draftValue: string | null | undefined;
      do {
        addedTodo = (await query(bench, "li", 2))?.text ?? "";
        draftValue = (await query(bench, field))?.value;
        if (/^midi/.test(addedTodo) && draftValue === "") break;
        await Bun.sleep(50);
      } while (Date.now() < commitDeadline);
      assert.match(addedTodo, /^midi/);
      assert.equal(draftValue, "");
      return { viewport: [size.width, size.height], heading: title.text, firstTodo: firstTodo!.text };
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT" && (error as NodeJS.ErrnoException).code !== "ECONNREFUSED") throw error;
      await Bun.sleep(80);
    }
  }
  throw new Error(`The Vue demo never rendered (exit: ${child.exitCode})`);
}

async function checkDevStartup() {
  const source = join(root, "examples/vue-demo");
  const demo = join(profile, "demo");
  mkdirSync(join(demo, "node_modules/@gpuijs"), { recursive: true });
  cpSync(join(source, "src"), join(demo, "src"), { recursive: true });
  cpSync(join(source, "package.json"), join(demo, "package.json"));
  symlinkSync(join(root, "js"), join(demo, "node_modules/@gpuijs/core"), "dir");
  for (const name of ["vue", "tailwindcss"]) {
    symlinkSync(dirname(Bun.resolveSync(`${name}/package.json`, source)), join(demo, "node_modules", name), "dir");
  }
  const vue = await withApp(demo, captureDemo);
  if (vue.failure) throw new Error(`${vue.failure}\n${vue.out}\n${vue.err}`);
  console.log("Vue demo:", vue.result);

  const fail = join(profile, "fatal");
  mkdirSync(join(fail, "src"), { recursive: true });
  await Bun.write(join(fail, "src/main.ts"), `
    const { Window } = await import(process.env.GPUIJS_EMBEDDED_BUNDLE!);
    new Window({ width: 320, height: 240 });
    // A frame proves the host connected and opened the window; this is not the
    // already-handled case where startup throws before the host connects.
    await new Promise(resolve => requestAnimationFrame(resolve));
    throw new Error("Vue startup test: intentional connected sidecar failure");
  `);
  const fatal = await withApp(fail, async (child) => {
    const deadline = Date.now() + timeoutMs;
    while (child.exitCode === null && Date.now() < deadline) await Bun.sleep(50);
    assert.equal(child.exitCode, 1, "a fatal sidecar error after connecting must fail gpuijs dev");
    return child.exitCode;
  });
  assert.match(fatal.err, /Vue startup test: intentional connected sidecar failure/);
  if (fatal.failure) throw new Error(`${fatal.failure}\n${fatal.out}\n${fatal.err}`);
  console.log("Connected sidecar startup failure:", fatal.result);
}

try {
  const args = process.argv.slice(2);
  if (!args.length) {
    await checkDevStartup();
  } else if (args[0] === "--packaged" && args.length === 2) {
    const launcher = resolve(args[1]);
    const portable = await withApp(dirname(launcher), captureDemo, launcher);
    if (portable.failure) throw new Error(`${portable.failure}\n${portable.out}\n${portable.err}`);
    console.log("Packaged Vue demo:", portable.result);
  } else {
    throw new Error("Usage: tools/run-vue-startup.ts [--packaged <AppRun>]");
  }
} finally {
  rmSync(profile, { recursive: true, force: true });
}
