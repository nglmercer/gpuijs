import { expect, test } from "bun:test";
import { body, head, withWindow } from "./index.ts";

test("the document window scope follows async framework work", async () => {
  const first = body();
  const second = withWindow({ id: 2 }, () =>
    new Promise<[ReturnType<typeof body>, ReturnType<typeof head>]>((resolve) => setTimeout(() => resolve([body(), head()]), 0)),
  );

  expect((await second)[0]).not.toBe(first);
  expect((await second)[0]).toBe(withWindow({ id: 2 }, () => body()));
  expect((await second)[1]).toBe(withWindow({ id: 2 }, () => head()));
  expect((await second)[1]).not.toBe(head());
  expect(body()).toBe(first);
});

test("Vue and detached asynchronous DOM work do not need a native window", async () => {
  const { GPUIJS_SOCKET: _socket, GPUIJS_IN: _input, GPUIJS_SYNC: _sync, ...env } = process.env;
  const child = Bun.spawn([process.execPath, "-e", `
    const { Window } = await import(${JSON.stringify(new URL("./vue.ts", import.meta.url).href)});
    const template = document.createElement("template");
    const item = document.createElement("span");
    item.textContent = "not mounted";
    template.content.append(item);
    const style = document.createElement("style");
    style.textContent = "span { color: green }";
    document.head.append(style);
    await new Promise(r => setTimeout(r, 0));
    if (item.getBoundingClientRect().width !== 0 || Window.getAllWindows().length !== 0) {
      throw Error("detached Vue template reached the host");
    }
  `], { env, stdout: "ignore", stderr: "pipe" });
  const [code, error] = await Promise.all([child.exited, new Response(child.stderr).text()]);
  expect(error).toBe("");
  expect(code).toBe(0);
});
