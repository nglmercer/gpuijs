import { expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// env.ts replaces globals, so each check runs in its own Bun process.
const run = (code: string): unknown => {
  const env = new URL("./env.ts", import.meta.url).href;
  const p = Bun.spawnSync([process.execPath, "-e", `await import(${JSON.stringify(env)}); ${code}`]);
  if (p.exitCode !== 0) throw new Error(p.stderr.toString());
  return JSON.parse(p.stdout.toString());
};

test("a document without a rendered viewport has no element at a point", () => {
  expect(run(`
    let rejected = false;
    try { document.elementFromPoint(Infinity, 10); }
    catch (error) { rejected = error instanceof TypeError; }
    console.log(JSON.stringify([
      document.elementFromPoint(10, 10),
      document.elementFromPoint(-1, 10),
      rejected,
    ]));
  `)).toEqual([null, null, true]);
});

test("document.onmouseup is replaceable and clears through the event listener path", () => {
  expect(run(`
    const calls = [];
    document.addEventListener("mouseup", () => calls.push("listener"));
    document.onmouseup = () => calls.push("replaced");
    document.onmouseup = function (event) {
      calls.push(this === document && event.type === "mouseup");
      return false;
    };
    const result = document.dispatchEvent(new MouseEvent("mouseup", { cancelable: true }));
    document.onmouseup = null;
    document.dispatchEvent(new MouseEvent("mouseup"));
    console.log(JSON.stringify([result, document.onmouseup, calls]));
  `)).toEqual([false, null, ["listener", true, "listener"]]);
});

test("the host's plain events are instances of the event class their type belongs to", () => {
  const out = run(`
    const key = new Event("keydown"), click = new Event("click"), focus = new Event("focusin");
    const made = new KeyboardEvent("keydown", { key: "a", bubbles: true });
    console.log(JSON.stringify([
      key instanceof KeyboardEvent, key instanceof MouseEvent,
      click instanceof MouseEvent, click instanceof PointerEvent,
      focus instanceof FocusEvent, focus instanceof UIEvent,
      made instanceof KeyboardEvent, made instanceof Event, made.key, made.bubbles,
      window.KeyboardEvent === KeyboardEvent,
      made.code, made.keyCode, made.which, made.location, made.repeat, made.isComposing,
      made.getModifierState("Control"),
      new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true }).code,
      new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true }).keyCode,
      new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true }).getModifierState("Control"),
      new PointerEvent("pointerdown", { clientX: 7 }).pointerId,
      new PointerEvent("pointerdown", { clientX: 7 }).pressure,
      new PointerEvent("pointermove", { buttons: 1 }).pressure,
      new PointerEvent("pointerdown", { clientX: 7 }).screenX,
      new MouseEvent("click", { clientX: 7 }).detail,
      new WheelEvent("wheel").deltaMode,
      new Event("gotpointercapture") instanceof PointerEvent,
      new Event("lostpointercapture") instanceof MouseEvent,
      new PointerEvent("lostpointercapture").pointerId,
    ]));
  `);
  expect(out).toEqual([
    true, false, true, false, true, true, true, true, "a", true, true,
    "KeyA", 65, 65, 0, false, false, false,
    "Enter", 13, true,
    1, 0, 0.5, 7, 1, 0,
    true, true, 1,
  ]);
});

test("navigator.clipboard is the async clipboard API, and without a host its calls reject", () => {
  const out = run(`
    const c = navigator.clipboard;
    const item = new ClipboardItem({ "text/plain": "x", "text/html": "<b>x</b>" });
    let rejected = "";
    try { await c.writeText("x"); } catch (e) { rejected = e.message; }
    console.log(JSON.stringify([
      typeof c.writeText, typeof c.readText, typeof c.write, typeof c.read,
      typeof ClipboardItem, item.types, rejected.includes("GPUIJS_SOCKET"),
    ]));
  `);
  expect(out).toEqual(["function", "function", "function", "function", "function", ["text/plain", "text/html"], true]);
});

test("sessionStorage is a separate in-memory Storage, empty in a fresh run", () => {
  const code = `
    sessionStorage.setItem("theme", "dark");
    localStorage.setItem("theme", "light");
    console.log(JSON.stringify([
      sessionStorage.getItem("theme"), localStorage.getItem("theme"),
      sessionStorage.length, sessionStorage.key(0), typeof sessionStorage.clear,
      window.sessionStorage === sessionStorage,
    ]));
  `;
  expect(run(code)).toEqual(["dark", "light", 1, "theme", "function", true]);
  // A new run (a new session) starts empty, and nothing above reached localStorage's store.
  expect(run(`console.log(JSON.stringify([sessionStorage.length, sessionStorage.getItem("theme")]));`)).toEqual([0, null]);
});

test("sibling framework modules see document while IndexedDB initializes", () => {
  const dir = mkdtempSync(join(tmpdir(), "gpuijs-env-order-"));
  try {
    const env = new URL("./env.ts", import.meta.url).href;
    writeFileSync(join(dir, "capture.js"), `console.log(JSON.stringify([
      typeof document !== "undefined",
      typeof document?.createElement === "function",
      typeof window !== "undefined",
    ]));`);
    writeFileSync(join(dir, "entry.js"), `import ${JSON.stringify(env)}; import "./capture.js";`);
    const p = Bun.spawnSync([process.execPath, join(dir, "entry.js")], { env: { ...process.env, GPUIJS_DATA_DIR: join(dir, "data") } });
    if (p.exitCode !== 0) throw new Error(p.stderr.toString());
    expect(JSON.parse(p.stdout.toString())).toEqual([true, true, true]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
