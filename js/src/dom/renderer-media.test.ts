import { commitOps, elementOp, hostId, isFrame, isOp, requireFrame, requireOp } from "../../test-validation.ts";
import { waitForRender as tick, captureRender as setup, testListener, testGlobals, h } from "../../test-fixtures.ts";
import type { HostElement } from "./host-node.ts";
import { expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { assetPath, fetchAsset } from "../env/assets.ts";
import { CanvasNode, skia } from "../env/media.ts";

test("remote image sources are downloaded and handed to the host as local files", async () => {
  const png = Buffer.from("89504e470d0a1a0a", "hex");
  const server = Bun.serve({ port: 0, fetch: (req) => (req.url.endsWith("/missing") ? new Response("no", { status: 404 }) : new Response(png)) });
  const url = `http://localhost:${server.port}/portrait.png?${Math.random()}`;
  try {
    const { sent } = setup(h("img", { src: url }));
    await tick();
    const first = requireOp(commitOps(sent[0]).find(isOp("el")), "el")[2];
    expect(first.src).toBe(url);
    expect(await fetchAsset(url)).not.toBeNull();
    await tick();
    const local = requireOp(commitOps(sent.at(-1)).find(isOp("set")), "set")[1].src;
    expect(local).not.toBe(url);
    expect<unknown>(readFileSync(local!)).toEqual(png);
    expect<unknown>(assetPath(url)).toBe(local);
    expect(await fetchAsset(`http://localhost:${server.port}/missing`)).toBeNull();
  } finally {
    server.stop(true);
  }
});

test("relative image URLs resolve against the page's URL into public/, as a browser does", () => {
  const pub = process.env.GPUIJS_PUBLIC;
  process.env.GPUIJS_PUBLIC = mkdtempSync(join(tmpdir(), "gpuijs-public-"));
  mkdirSync(`${process.env.GPUIJS_PUBLIC}/images/user`, { recursive: true });
  writeFileSync(`${process.env.GPUIJS_PUBLIC}/images/user/owner.png`, "");
  const location = globalThis.location;
  testGlobals.location = new URL("http://localhost/profile");
  try {
    const owner = join(process.env.GPUIJS_PUBLIC, "images", "user", "owner.png");
    expect(assetPath("./images/user/owner.png")).toBe(owner);
    expect(assetPath("/images/user/owner.png")).toBe(owner);
    expect(assetPath("./missing.png")).toBe("./missing.png");
    // A shell serving the app under its own mount (`file:///__desktop_app__/…`):
    // the public dir is still the web root, so segments drop until the file hits.
    mkdirSync(`${process.env.GPUIJS_PUBLIC}/static`, { recursive: true });
    writeFileSync(`${process.env.GPUIJS_PUBLIC}/static/ghd_light.svg`, "");
    const swatch = join(process.env.GPUIJS_PUBLIC, "static", "ghd_light.svg");
    expect(assetPath("file:///__desktop_app__/static/ghd_light.svg")).toBe(swatch);
    expect(assetPath("file:///__desktop_app__/static/missing.svg")).toBe("file:///__desktop_app__/static/missing.svg");
    // A file: URL naming a real file passes through untouched.
    const ownerUrl = pathToFileURL(owner).href;
    expect(assetPath(ownerUrl)).toBe(ownerUrl);
  } finally {
    testGlobals.location = location;
    rmSync(process.env.GPUIJS_PUBLIC, { recursive: true });
    if (pub === undefined) delete process.env.GPUIJS_PUBLIC;
    else process.env.GPUIJS_PUBLIC = pub;
  }
});

test("a canvas drawn on sends its pixels once after the task, at its size", async () => {
  let canvas!: HostElement;
  const { sent } = setup(h("canvas", { width: 2, height: 1, ref: (n) => (canvas = n) }));
  await tick();
  expect(elementOp(commitOps(sent[0]), "canvas")[2].attrs).toEqual({ width: "2", height: "1" });
  const canvasNode = canvas as HostElement & Pick<typeof CanvasNode, "getContext">;
  const ctx = canvasNode.getContext("2d");
  if (!ctx || !("fillRect" in ctx)) throw new Error("Expected a 2D canvas context");
  expect<unknown>(ctx.canvas).toBe(canvas);
  expect(canvasNode.getContext("webgl")).toBeNull();
  ctx.fillStyle = "rgba(255, 0, 0, 0.5)";
  ctx.fillRect(0, 0, 1, 1);
  ctx.fillRect(0, 0, 1, 1);
  ctx.measureText("not drawing");
  await tick();
  const pixels = sent.filter(isFrame("pixels"));
  expect(pixels.length).toBe(1);
  expect({ ...pixels[0], data: [...pixels[0].data] }).toEqual({ t: "pixels", id: hostId(canvas), width: 2, height: 1, data: [255, 0, 0, 192, 0, 0, 0, 0] });
  // Resizing clears it and tells the host the new size.
  canvas.width = 3;
  await tick();
  expect(requireFrame(sent.at(-1), "pixels").data.length).toBe(3 * 4);
  expect(requireOp(commitOps(sent.findLast(isFrame("commit"))).at(-1), "set")[1].attrs?.width).toBe("3");
});

test("media calls go to the host after the element's commit, and its reports update state and fire events", async () => {
  let video!: HostElement;
  const heard: unknown[] = [];
  const { r, sent } = setup(
    h("video", { src: "https://example.com/a.mp4", loop: true, ref: (n) => (video = n), onPlay: () => heard.push("onPlay"), onLoadedMetadata: () => heard.push("onLoadedMetadata") }),
  );
  await tick();
  // Streamed by the host, not downloaded first.
  expect(elementOp(commitOps(sent[0]), "video")[2]).toMatchObject({ src: "https://example.com/a.mp4", attrs: { loop: "true" } });
  video.addEventListener("ended", () => heard.push("ended"));
  expect(video.paused).toBe(true);
  const played = video.play!();
  expect(sent.at(-1)).toEqual({ t: "media", id: hostId(video), op: "play", value: 0 });
  expect(video.paused).toBe(false);
  let settled = "";
  void played.then(() => (settled = "resolved"), () => (settled = "rejected"));
  r.dispatch({ type: "media", id: video.hid, event: "loadedmetadata", duration: 12, videoWidth: 640, videoHeight: 360 });
  await tick();
  // Metadata alone does not start playback: the promise is still pending.
  expect(settled).toBe("");
  r.dispatch({ type: "media", id: video.hid, event: "ended", currentTime: 12 });
  await played;
  expect(settled).toBe("resolved");
  expect([video.duration, video.videoWidth, video.currentTime, video.ended, video.paused]).toEqual([12, 640, 12, true, true]);
  expect(heard).toEqual(["onPlay", "onLoadedMetadata", "ended"]);
  expect(sent.filter(isFrame("settled"))).toEqual([]);
});

test("play() stays pending until playback starts and rejects on a terminal error (#109)", async () => {
  let audio!: HostElement;
  const events: string[] = [];
  const { r } = setup(h("audio", { src: "http://127.0.0.1/stall.wav", ref: (n) => (audio = n) }));
  await tick();
  for (const name of ["play", "playing", "error"]) audio.addEventListener(name, () => events.push(name));

  let settled = "";
  const played = audio.play!().then(() => (settled = "resolved"), () => (settled = "rejected"));
  await tick();
  // A stalled source: `play` fires, but neither `playing` nor a resolution before data.
  expect(events).toEqual(["play"]);
  expect(settled).toBe("");
  r.dispatch({ type: "media", id: audio.hid, event: "error" });
  await played;
  expect(settled).toBe("rejected");
  expect(events).toEqual(["play", "error"]);
});

test("reinserting the element in the same batch does not interrupt a pending play()", async () => {
  const { r } = setup(h("div", null));
  await tick();
  const audio = r.createElement("audio") as HostElement;
  (audio as HostElement & { src: string }).src = "http://127.0.0.1/stall.wav";
  const body = r.body as HostElement;
  body.appendChild(audio);
  let settled = "";
  audio.play!().then(
    () => (settled = "resolved"),
    () => (settled = "rejected"),
  );
  // replaceChildren removes and reinserts synchronously, as a measuring swap or reorder does.
  body.replaceChildren(audio);
  await tick();
  expect(settled).toBe("");
  expect(audio.media?.playWaits?.length).toBe(1);
});

test("removing the element interrupts a pending play() with an AbortError", async () => {
  const { r } = setup(h("div", null));
  await tick();
  const audio = r.createElement("audio") as HostElement;
  (audio as HostElement & { src: string }).src = "http://127.0.0.1/stall.wav";
  (r.body as HostElement).appendChild(audio);
  let settled = "";
  let kind = "";
  const played = audio.play!().then(
    () => (settled = "resolved"),
    (error) => {
      settled = "rejected";
      kind = (error as DOMException).name;
    },
  );
  audio.remove();
  await played;
  expect([settled, kind]).toEqual(["rejected", "AbortError"]);
});

test("playing fires once playback genuinely starts, and again after a pause and resume", async () => {
  let audio!: HostElement;
  const events: string[] = [];
  const { r } = setup(h("audio", { src: "http://127.0.0.1/tone.wav", ref: (n) => (audio = n) }));
  await tick();
  for (const name of ["play", "playing", "pause"]) audio.addEventListener(name, () => events.push(name));

  const first = audio.play!();
  r.dispatch({ type: "media", id: audio.hid, event: "timeupdate", currentTime: 0.3 });
  await first;
  expect(events).toEqual(["play", "playing"]);
  // Further time updates do not re-fire it.
  r.dispatch({ type: "media", id: audio.hid, event: "timeupdate", currentTime: 0.6 });
  expect(events).toEqual(["play", "playing"]);
  // Resolving immediately when already playing.
  await audio.play!();
  audio.pause!();
  expect(events).toEqual(["play", "playing", "pause"]);
  const second = audio.play!();
  r.dispatch({ type: "media", id: audio.hid, event: "timeupdate", currentTime: 0.9 });
  await second;
  expect(events).toEqual(["play", "playing", "pause", "play", "playing"]);
});

test("a detached media element reaches the host before its first play call and receives reports", async () => {
  const { r, sent } = setup(h("div", null));
  await tick();
  const audio = r.createElement("audio") as HostElement;
  const heard: string[] = [];
  (audio as HostElement & { src: string }).src = "/tone.m4a";
  audio.addEventListener("ended", () => heard.push("ended"));

  const played = audio.play!();
  const playIndex = sent.findIndex((frame) => frame.t === "media" && frame.id === hostId(audio) && frame.op === "play");
  expect(playIndex).toBeGreaterThanOrEqual(0);
  const beforePlay = sent.slice(0, playIndex).filter(isFrame("commit")).flatMap(commitOps);
  expect(beforePlay.some((op) => isOp("el")(op) && op.el[0] === hostId(audio) && op.el[1] === "audio")).toBe(true);
  expect(beforePlay.some((op) => isOp("set")(op) && op.set[0] === hostId(audio) && op.set[1].src === "/tone.m4a")).toBe(true);

  r.dispatch({ type: "media", id: audio.hid, event: "ended", currentTime: 8 });
  await played;
  expect([audio.currentTime, audio.ended, audio.paused, heard]).toEqual([8, true, true, ["ended"]]);
});

function jpegWithOrientation(jpeg: Buffer, orientation: number) {
  const tiff = Buffer.alloc(26);
  tiff.write("II", 0, "latin1");
  tiff.writeUInt16LE(42, 2);
  tiff.writeUInt32LE(8, 4);
  tiff.writeUInt16LE(1, 8);
  tiff.writeUInt16LE(0x0112, 10);
  tiff.writeUInt16LE(3, 12);
  tiff.writeUInt32LE(1, 14);
  tiff.writeUInt16LE(orientation, 18);
  const payload = Buffer.concat([Buffer.from("Exif\0\0", "latin1"), tiff]);
  const segment = Buffer.alloc(4);
  segment[0] = 0xff;
  segment[1] = 0xe1;
  segment.writeUInt16BE(payload.length + 2, 2);
  return Buffer.concat([jpeg.subarray(0, 2), segment, payload, jpeg.subarray(2)]);
}

test("an <img> without load listeners still completes its load", async () => {
  const canvas = skia().createCanvas(3, 2);
  const dir = mkdtempSync(join(tmpdir(), "gpuijs-img-complete-"));
  const file = join(dir, "a.png");
  writeFileSync(file, canvas.toBuffer("image/png"));
  try {
    let img!: HostElement;
    setup(h("img", { src: file, ref: (n) => (img = n) }));
    await tick();
    const sized = img as unknown as { complete: boolean; naturalWidth: number; naturalHeight: number };
    expect([sized.complete, sized.naturalWidth, sized.naturalHeight]).toEqual([true, 3, 2]);
    expect(img._image?.complete).toBe(true);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("an <img> reports natural size and both attached and detached images decode before load", async () => {
  const { imageSize } = await import("./elements.ts");
  const canvas = skia().createCanvas(3, 2);
  canvas.getContext("2d").fillRect(0, 0, 3, 2);
  for (const encoded of [canvas.toBuffer("image/png"), canvas.toBuffer("image/jpeg"), canvas.toBuffer("image/webp")]) {
    expect(imageSize(encoded)).toEqual({ width: 3, height: 2 });
  }
  expect(imageSize(jpegWithOrientation(canvas.toBuffer("image/jpeg"), 6))).toEqual({ width: 2, height: 3 });
  expect(imageSize(jpegWithOrientation(canvas.toBuffer("image/jpeg"), 3))).toEqual({ width: 3, height: 2 });
  expect(imageSize(Buffer.from("GIF89a\x03\x00\x02\x00", "latin1"))).toEqual({ width: 3, height: 2 });
  expect(imageSize(Buffer.from("<svg/>"))).toBeNull();

  const dir = mkdtempSync(join(tmpdir(), "gpuijs-img-"));
  const file = join(dir, "a.png");
  writeFileSync(file, canvas.toBuffer("image/png"));
  try {
    // One in the page: the image can be drawn as soon as load fires.
    let img!: HostElement;
    const loaded: unknown[] = [];
    setup(h("img", { src: file, ref: (n) => (img = n), onLoad: () => loaded.push(img.naturalWidth) }));
    await tick();
    expect(loaded).toEqual([3]);
    expect([img.complete, img.width, img.height]).toEqual([true, 3, 2]);
    expect(img._image?.complete).toBe(true);
    // A detached one, as a texture loader makes: drawable once loaded.
    const loader = img.dom.createElement("img");
    const pixels = new Promise((resolve) =>
      loader.addEventListener("load", testListener(() => {
        const out = skia().createCanvas(3, 2).getContext("2d");
        out.drawImage(loader.decoded!()!, 0, 0);
        resolve([...out.getImageData(0, 0, 1, 1).data]);
      })),
    );
    loader.setAttribute("src", file);
    expect(await pixels).toEqual([0, 0, 0, 255]);
  } finally {
    rmSync(dir, { recursive: true });
  }
});
