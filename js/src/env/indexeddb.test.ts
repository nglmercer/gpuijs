import { expect, test } from "bun:test";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const dbName = "gpuijs-indexeddb-test";

if (process.env.GPUIJS_IDB_WRITE || process.env.GPUIJS_IDB_READ) {
  await import("./env.ts");
  const open = indexedDB.open(dbName, 1);
  open.onupgradeneeded = () => {
    const db = open.result;
    if (!db.objectStoreNames.contains("kv")) db.createObjectStore("kv");
  };
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error);
  });
  if (process.env.GPUIJS_IDB_WRITE) {
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction("kv", "readwrite");
      tx.objectStore("kv").put({ answer: 42, nested: { ok: true } }, "key");
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error);
    });
    console.log("written");
  } else {
    const value = await new Promise((resolve, reject) => {
      const request = db.transaction("kv", "readonly").objectStore("kv").get("key");
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    console.log(JSON.stringify(value));
  }
  db.close();
  process.exit(0);
}

test("IndexedDB persists records through SQLite across processes", () => {
  const dir = mkdtempSync(join(tmpdir(), "gpuijs-idb-"));
  try {
    const env = { ...process.env, GPUIJS_DATA_DIR: dir };
    const write = Bun.spawnSync([process.execPath, import.meta.path], { env: { ...env, GPUIJS_IDB_WRITE: "1" } });
    if (write.exitCode !== 0) throw new Error(write.stderr.toString());
    const read = Bun.spawnSync([process.execPath, import.meta.path], { env: { ...env, GPUIJS_IDB_READ: "1" } });
    if (read.exitCode !== 0) throw new Error(read.stderr.toString());
    expect(JSON.parse(read.stdout.toString().trim().split("\n").at(-1) ?? "")).toEqual({ answer: 42, nested: { ok: true } });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
