import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const isRemote = (src: string) => /^https?:\/\//i.test(src);
// The host only reads local files, so remote images are downloaded once, keyed by URL.
// The app's cache directory once packaged (`gpuijs build`), else the system's temp one.
const remoteDir = process.env.GPUIJS_CACHE_DIR ?? path.join(tmpdir(), "gpuijs-assets");
const cached = (url: string) => path.join(remoteDir, createHash("sha1").update(url).digest("hex"));
const downloads = new Map<string, Promise<string | null>>();

/** Downloads a remote `src` into the asset cache; resolves to the local file, or null when it fails. */
export function fetchAsset(url: string): Promise<string | null> {
  const file = cached(url);
  if (existsSync(file)) return Promise.resolve(file);
  let download = downloads.get(url);
  if (!download) {
    download = fetch(url)
      .then(async (res) => {
        if (!res.ok) return null;
        mkdirSync(remoteDir, { recursive: true });
        // Written aside and renamed, so a half-written file is never taken for a cached one.
        const part = `${file}.${process.pid}.part`;
        writeFileSync(part, Buffer.from(await res.arrayBuffer()));
        renameSync(part, file);
        return file;
      })
      .catch(() => null);
    downloads.set(url, download);
    // Failures are retried the next time something asks.
    download.then((f) => f ?? downloads.delete(url));
  }
  return download;
}

/**
 * `/images/a.png` -> the file under the app's public/ dir when it exists; a remote URL -> its
 * downloaded copy once `fetchAsset` has it; other values pass through.
 */
export function assetPath(src: string) {
  if (isRemote(src)) {
    const file = cached(src);
    return existsSync(file) ? file : src;
  }
  if (!process.env.GPUIJS_PUBLIC) return src;
  // Resolved against the page's URL, as a browser does: `./images/a.png` on `/profile` is `/images/a.png`.
  const url = new URL(src, globalThis.location?.href ?? "http://localhost/");
  const pathname = decodeURIComponent(url.pathname);
  // A `file:` (or absolute-path) URL naming a real file stays as it is. `url.pathname` keeps a
  // leading slash before a Windows drive (`/C:/…`), so file URLs go through `fileURLToPath`.
  if (url.protocol === "file:") {
    try {
      if (existsSync(fileURLToPath(url))) return src;
    } catch {
      // A custom-protocol-looking file URL (the shell mount below) is not a local file.
    }
  }
  if ((src.startsWith("/") || /^[A-Za-z]:[\\/]/.test(src) || src.startsWith("\\\\")) && existsSync(src)) return src;
  if (!url.protocol.startsWith("http") && url.protocol !== "file:") return src;
  // The public dir is the web root. A shell may serve the app under a mount the
  // page URL doesn't know (`file:///__desktop_app__/static/x.png` for a wry
  // custom-protocol root): drop leading segments until the path hits a file
  // under public/, as that mount would have served it.
  const parts = pathname.split("/").filter(Boolean);
  for (let i = 0; i < parts.length; i++) {
    const pub = path.join(process.env.GPUIJS_PUBLIC, ...parts.slice(i));
    if (existsSync(pub)) return pub;
  }
  return src;
}

// A data: URL's bytes, base64 or percent-encoded.
export function dataBytes(url: string) {
  const m = url.match(/^data:([^,]*?)(;base64)?,(.*)$/s);
  if (!m) return null;
  return m[2] ? Buffer.from(m[3], "base64") : Buffer.from(decodeURIComponent(m[3]));
}
// An <img>'s file, read now: null while a remote one isn't downloaded, or if it isn't there.
export function imageBytes(source: unknown) {
  const src = String(source ?? "");
  if (src.startsWith("data:")) return dataBytes(src);
  const file = assetPath(src);
  if (isRemote(file)) return null;
  try {
    return readFileSync(file);
  } catch {
    return null;
  }
}

// Stylesheet `url()`s the host can't read. Remote images download through the same cache as
// `<img src>`; public/relative paths are rewritten to the local file they already mean. Font
// files are left for the font resolver, which may also have to decode WOFF2.
export function createCssAssetResolver(onchange: () => void) {
  const cache = new Map<string, string>();
  const pending = new Set<string>();
  const fontFile = (src: string) => /\.(woff2?|ttf|otf)(?:[?#]|$)/i.test(src);
  const skip = (src: string) => !src || src.startsWith("data:") || src.startsWith("#") || fontFile(src);

  function resolve(src: string) {
    if (skip(src)) return;
    if (!isRemote(src)) {
      const file = assetPath(src);
      if (file !== src) cache.set(src, file);
      return;
    }
    pending.add(src);
    void fetchAsset(src).then((file) => {
      pending.delete(src);
      if (!file) return; // a later rewrite asks again, as fetchAsset does for `<img>`
      cache.set(src, file);
      onchange();
    });
  }

  /** css with resolved image/asset URLs replaced by local files; unresolved remote URLs start downloading. */
  function rewrite(css: string) {
    for (const m of css.matchAll(/url\(\s*(?:"([^"]+)"|'([^']+)'|([^\)"'\s]+))\s*\)/g)) {
      const src = m[1] ?? m[2] ?? m[3];
      if (src && !cache.has(src) && !pending.has(src)) resolve(src);
    }
    if (!cache.size) return css;
    return css.replace(
      /url\(\s*(?:"([^"]+)"|'([^']+)'|([^\)"'\s]+))\s*\)/g,
      (whole, quoted, squo, bare) => {
        const src = quoted ?? squo ?? bare;
        const hit = cache.get(src);
        // CSS treats backslashes as escapes; Windows paths are valid with forward slashes.
        return hit ? `url("${hit.replaceAll("\\", "/")}")` : whole;
      },
    );
  }

  return { rewrite };
}
