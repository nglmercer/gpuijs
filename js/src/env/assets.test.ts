import { expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createCssAssetResolver } from "./assets.ts";
import { testGlobals } from "../../test-fixtures.ts";

test("stylesheet image URLs resolve into public/ like image srcs", () => {
  const pub = process.env.GPUIJS_PUBLIC;
  process.env.GPUIJS_PUBLIC = mkdtempSync(join(tmpdir(), "gpuijs-css-public-"));
  mkdirSync(`${process.env.GPUIJS_PUBLIC}/images`, { recursive: true });
  writeFileSync(`${process.env.GPUIJS_PUBLIC}/images/bg.png`, "png");
  const location = globalThis.location;
  testGlobals.location = new URL("http://localhost/app/index.html");
  try {
    const assets = createCssAssetResolver(() => {});
    const out = assets.rewrite('.x { background: url("./images/bg.png") }');
    const expected = join(process.env.GPUIJS_PUBLIC, "images", "bg.png").replaceAll("\\", "/");
    expect(out).toContain(`url("${expected}")`);
    expect(assets.rewrite('.x { fill: url("#grad") }')).toContain('url("#grad")');
  } finally {
    testGlobals.location = location;
    rmSync(process.env.GPUIJS_PUBLIC, { recursive: true });
    if (pub === undefined) delete process.env.GPUIJS_PUBLIC;
    else process.env.GPUIJS_PUBLIC = pub;
  }
});

test("remote stylesheet images download and then rewrite to their cache file", async () => {
  const png = Buffer.from("89504e470d0a1a0a", "hex");
  let hits = 0;
  const server = Bun.serve({ port: 0, fetch: () => (hits++, new Response(png)) });
  const url = `http://localhost:${server.port}/bg.png?${Math.random()}`;
  try {
    let changes = 0;
    const assets = createCssAssetResolver(() => changes++);
    const css = `.x { background-image: url("${url}") }`;
    expect(assets.rewrite(css)).toBe(css);
    const deadline = Date.now() + 3000;
    let out = css;
    while (out === css && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 10));
      out = assets.rewrite(css);
    }
    expect(out).not.toBe(css);
    const file = out.match(/url\("([^"]+)"\)/)?.[1];
    expect(file).toBeTruthy();
    expect<unknown>(readFileSync(file!)).toEqual(png);
    expect(changes).toBe(1);
    expect(hits).toBe(1);
  } finally {
    server.stop(true);
  }
});

test("font URLs are left for the font resolver", async () => {
  let hits = 0;
  const server = Bun.serve({ port: 0, fetch: () => (hits++, new Response("font")) });
  const url = `http://localhost:${server.port}/font.woff2?${Math.random()}`;
  try {
    const assets = createCssAssetResolver(() => {});
    const css = `@font-face { font-family: X; src: url("${url}") }`;
    expect(assets.rewrite(css)).toBe(css);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(hits).toBe(0);
  } finally {
    server.stop(true);
  }
});
