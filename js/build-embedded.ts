import { mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

const output = resolve(process.argv[2] ?? join(import.meta.dir, "dist/embedded-runtime.js"));
mkdirSync(dirname(output), { recursive: true });

const result = Bun.spawnSync([
  process.execPath, "build", join(import.meta.dir, "embedded-entry.ts"),
  "--target=bun", "--packages=bundle", "--external", "@napi-rs/canvas",
  "--outfile", output,
], { stdout: "inherit", stderr: "inherit" });
process.exitCode = result.exitCode;
