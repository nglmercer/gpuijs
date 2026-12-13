import { equal, progressPrefix, reportPrefix, untilFrame, type Probe } from "./diagnostics.ts";
import { mountLab } from "./page.ts";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { renderSurfaceProbes } from "./render-surfaces.ts";
import { Bench } from "../../../tools/capture-frame.ts";

const bundle = process.env.GPUIJS_COMPAT_RUNTIME || process.env.GPUIJS_EMBEDDED_BUNDLE;
if (!bundle) throw new Error("Launch this entry with the GPUiJS host");
const runtime = await import(bundle) as typeof import("../../../js/embedded-entry.ts");
const { Window, withWindow, app } = runtime;
const startupSupports = {
  grid: CSS.supports("display", "grid"),
  invalid: CSS.supports("display", "unsupported-grid"),
  windows: Window.getAllWindows().length,
};
const startupDocument = new DOMParser().parseFromString("<p>Ready</p>", "text/html");
const startupParsing = {
  text: startupDocument.querySelector("p")?.textContent,
  windows: Window.getAllWindows().length,
};
const window = new Window({ width: 940, height: 720, title: "GPUiJS compatibility lab" });

await withWindow(window, async () => {
  const startupElement = document.createElement("div");
  startupElement.style.display = "grid";
  document.body.append(startupElement);
  const startupDisplay = getComputedStyle(startupElement).display;
  startupElement.remove();

  const style = document.createElement("style");
  style.textContent = readFileSync(new URL("./lab.css", import.meta.url), "utf8");
  document.head.appendChild(style);
  const lab = mountLab();
  if (process.env.GPUIJS_COMPAT_REPORT === "1") {
    const resize: Probe = { name: "CSS · Media queries notify on a native resize", async run(signal) {
      const { width, height } = window.getBounds();
      const query = matchMedia(`(min-width: ${innerWidth + 70}px)`);
      const changes: boolean[] = [];
      const record = (event: MediaQueryListEvent) => changes.push(event.matches);
      query.addListener(record);
      try {
        equal(query.matches, false);
        window.setSize(width + 140, height);
        while (changes.length === 0) await untilFrame(signal);
        equal(changes, [true]);
        equal(query.matches, true);
      } finally {
        query.removeListener(record);
        window.setSize(width, height);
      }
    } };
    const startup: Probe = { name: "Native · Startup records the first app frame", async run(signal) {
      const socket = process.env.GPUIJS_BENCH_SOCKET;
      if (!socket) throw new Error("Startup probe requires a bench socket");
      const bench = await Bench.connect(socket, window.id);
      try {
        for (;;) {
          const reply = await bench.cmd({ cmd: "startup" }, 500);
          if (reply.error) throw new Error(String(reply.error));
          const first = reply.firstFrame as { drawStartMs: number; presentStartMs: number } | null;
          const ready = reply.readyFrame as (NonNullable<typeof first> & { gpuStatus: string; gpuCompleteMs: number | null }) | null;
          if (first && ready && ready.gpuStatus !== "pending") {
            equal(reply.readyId, "queue-title");
            const milestones = [reply.sidecarSpawnedMs, reply.windowReceivedMs, reply.windowRequestedMs, reply.windowOpenedMs,
              first.drawStartMs, first.presentStartMs];
            const readyMilestones = [reply.windowOpenedMs, reply.readyCommitMs, ready.drawStartMs, ready.presentStartMs];
            const ordered = (values: unknown[]) => values.every((value, index) =>
              typeof value === "number" && value >= 0 && (index === 0 || value >= Number(values[index - 1])));
            equal(ordered(milestones), true);
            equal(ordered([reply.sidecarSpawnedMs, reply.eventLoopReadyMs, reply.windowRequestedMs]), true);
            equal(ordered(readyMilestones), true);
            equal(ready.presentStartMs >= first.presentStartMs, true);
            if (ready.gpuStatus === "complete") equal(ordered([ready.presentStartMs, ready.gpuCompleteMs]), true);
            else equal([ready.gpuStatus, ready.gpuCompleteMs], ["unavailable", null]);
            const pending = bench.cmd({ cmd: "startup" }, 500);
            bench.close();
            await pending.then(
              () => { throw new Error("Expected the pending bench request to fail"); },
              (error: Error) => equal(error.message, "GPUiJS bench connection closed"),
            );
            return;
          }
          await untilFrame(signal);
        }
      } finally {
        bench.close();
      }
    } };
    const surfaces: Probe[] = (process.platform === "linux" || process.platform === "win32") && process.env.GPUIJS_BENCH_SOCKET
      ? renderSurfaceProbes(runtime, {
        cmd: async (message, timeoutMs) => {
          const client = await Bench.connect(process.env.GPUIJS_BENCH_SOCKET!, window.id);
          try { return await client.cmd(message, timeoutMs); }
          finally { client.close(); }
        },
      }, process.env.GPUIJS_COMPAT_SURFACE ?? join(dirname(process.env.GPUIJS_BENCH_SOCKET), "compatibility-surface.png"))
      : [];
    const closeAndWait = async (win: InstanceType<typeof Window>) => {
      if (win.isDestroyed()) return;
      const closed = new Promise<void>((resolve) => win.once("closed", () => resolve()));
      win.close();
      await closed;
    };
    const report = await lab.run({
      extraProbes: [...surfaces, startup, resize, { name: "CSS · CSS.supports works before the first window", run() {
        equal(startupSupports, { grid: true, invalid: false, windows: 0 });
      } }, { name: "DOM · DOMParser works before the first window", run() {
        equal(startupParsing, { text: "Ready", windows: 0 });
      } }, { name: "CSS · Computed style works immediately after opening a window", run() {
        equal(startupDisplay, "grid");
      } }, { name: "DOM · Range constructors follow the active native window", timeoutMs: 4000, async run() {
        const second = new Window({ width: 480, height: 360, title: "Range window scope" });
        try {
          const secondRoot = withWindow(second, () => document.documentElement);
          const firstRoot = document.documentElement;
          equal(secondRoot === firstRoot, false);
          equal(document.createRange().startContainer === firstRoot, true);
          equal(new Range().startContainer === firstRoot, true);
          equal(withWindow(second, () => new Range().startContainer === secondRoot), true);
        } finally {
          await closeAndWait(second);
        }
      } }, { name: "DOM · hasFocus reads the current window's activation", timeoutMs: 4000, async run() {
        const second = new Window({ width: 480, height: 360, title: "Document focus scope" });
        const [initial, other] = [window.state.focused, second.state.focused];
        try {
          // Give the two windows distinct snapshots even on compositors that do not activate them.
          window.state.focused = false;
          second.state.focused = true;
          equal(document.hasFocus(), false);
          equal(withWindow(second, () => document.hasFocus()), true);
        } finally {
          window.state.focused = initial;
          second.state.focused = other;
          await closeAndWait(second);
        }
      } }, { name: "DOM · Selection and editing stay in their native window", timeoutMs: 4000, async run(signal) {
        const firstSelection = document.getSelection()!;
        const first = mountEditor("First");
        const secondWindow = new Window({ width: 480, height: 360, title: "Second editor" });
        const second = withWindow(secondWindow, () => mountEditor("Second"));
        const secondSelection = withWindow(secondWindow, () => document.getSelection()!);
        const notices: string[] = [];
        const firstNotice = () => notices.push("first:" + document.getSelection());
        const secondNotice = () => notices.push("second:" + document.getSelection());
        document.addEventListener("selectionchange", firstNotice);
        withWindow(secondWindow, () => { document.onselectionchange = secondNotice; });
        const clients: Bench[] = [];
        try {
          equal(firstSelection === secondSelection, false);
          firstSelection.selectAllChildren(first);
          secondSelection.selectAllChildren(second);
          equal([firstSelection.toString(), secondSelection.toString()], ["First", "Second"]);
          equal(globalThis.getSelection() === firstSelection, true);
          equal(withWindow(secondWindow, () => globalThis.getSelection()) === secondSelection, true);
          while (notices.length < 2) await untilFrame(signal);
          equal(notices.sort(), ["first:First", "second:Second"]);
          firstSelection.collapse(second.firstChild!, 0);
          equal(firstSelection.toString(), "First");

          const socket = process.env.GPUIJS_BENCH_SOCKET;
          if (socket) {
            first.getBoundingClientRect();
            withWindow(secondWindow, () => second.getBoundingClientRect());
            const left = await Bench.connect(socket, window.id);
            clients.push(left);
            const right = await Bench.connect(socket, secondWindow.id);
            clients.push(right);
            const typeIn = async (win: typeof window, node: HTMLElement, bench: Bench, key: string) => {
              withWindow(win, () => {
                win.focus();
                node.focus({ preventScroll: true });
                const box = node.getBoundingClientRect();
                document.elementFromPoint(box.left + 4, box.top + 4);
              });
              const reply = await bench.cmd({ cmd: "input", acknowledge: true, input: { kind: "key", text: key } }, 800);
              if (reply.injected !== true) throw new Error(String(reply.error ?? "Native key was not injected"));
            };
            await typeIn(secondWindow, second, right, "b");
            while (second.textContent !== "b") await withWindow(secondWindow, () => untilFrame(signal));
            equal(first.textContent, "First");
            await typeIn(window, first, left, "a");
            while (first.textContent !== "a") await untilFrame(signal);
            equal(second.textContent, "b");
          }
        } finally {
          for (const bench of clients) bench.close();
          document.removeEventListener("selectionchange", firstNotice);
          withWindow(secondWindow, () => { document.onselectionchange = null; });
          firstSelection.removeAllRanges();
          first.remove();
          await closeAndWait(secondWindow);
        }
      } }],
      match: process.env.GPUIJS_COMPAT_MATCH,
      onStart: (name) => process.stdout.write(progressPrefix + name + "\n"),
    });
    console.log(reportPrefix + JSON.stringify(report));
    app.quit();
  }
});

function mountEditor(text: string) {
  const editor = document.createElement("div");
  editor.contentEditable = "true";
  editor.style.cssText = "position:fixed;left:18px;top:80px;width:200px;height:28px;z-index:20";
  editor.textContent = text;
  document.body.append(editor);
  return editor;
}
