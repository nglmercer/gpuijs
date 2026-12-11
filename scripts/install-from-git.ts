#!/usr/bin/env bun
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { pathToFileURL } from "node:url";

const marker = "# Managed by GPUiJS install-from-git.ts";
const usage = "Usage: bun scripts/install-from-git.ts --git <repo> --rev <full SHA> [--data-dir <dir>] [--bin-dir <dir>] [--debug]";
const asShellArg = (s: string) => "'" + s.replaceAll("'", "'\"'\"'") + "'";

function run(command: string, args: string[], cwd?: string, capture = false): string {
  const result = spawnSync(command, args, {
    cwd,
    env: { ...process.env, ...(command === "cargo" && { CARGO_NET_GIT_FETCH_WITH_CLI: "true" }) },
    encoding: "utf8",
    stdio: ["ignore", capture ? "pipe" : "inherit", "inherit"],
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} ${args[0]} failed (${result.signal ?? result.status})`);
  return result.stdout?.trim() ?? "";
}

function snapshotPresent(dir: string, revision: string, profile: string): boolean {
  try {
    return readFileSync(join(dir, "revision"), "utf8") === `${revision} ${profile}\n`
      && existsSync(join(dir, "source/js/bin/gpuijs.js"))
      && existsSync(join(dir, "host/bin/gpuijs"));
  } catch {
    return false;
  }
}

function ensureManagedLauncher(path: string) {
  let stat;
  try { stat = lstatSync(path); }
  catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return;
    throw error;
  }
  if (!stat.isFile() || readFileSync(path, "utf8").split("\n")[1] !== marker)
    throw new Error(`Will not replace an unmanaged executable: ${path}. Choose another --bin-dir.`);
}

function makeLauncher(launcher: string, snapshot: string, rev: string, profile: string) {
  const source = join(snapshot, "source");
  const host = join(snapshot, "host/bin/gpuijs");
  const temp = mkdtempSync(join(dirname(launcher), ".gpuijs-launcher-"));
  try {
    const file = join(temp, "gpuijs");
    writeFileSync(file, `#!/bin/sh
${marker}
if [ "$#" -eq 1 ] && [ "$1" = "--print-core-dir" ]; then
  printf '%s\\n' ${asShellArg(join(source, "js"))}
  exit 0
fi
if [ "$#" -eq 1 ] && [ "$1" = "--version" ]; then
  printf '%s\\n' ${asShellArg(`gpuijs ${rev} (${profile})`)}
  exit 0
fi
export GPUIJS_HOST=${asShellArg(host)}
exec ${asShellArg(process.execPath)} ${asShellArg(join(source, "js/bin/gpuijs.js"))} "$@"
`);
    chmodSync(file, 0o755);
    ensureManagedLauncher(launcher);
    renameSync(file, launcher);
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}

function install() {
  const { values } = parseArgs({ options: {
    git: { type: "string" }, rev: { type: "string" },
    "data-dir": { type: "string" }, "bin-dir": { type: "string" },
    debug: { type: "boolean" }, help: { type: "boolean" },
  } });
  if (values.help) { console.log(usage); return; }
  if (process.platform !== "linux" && process.platform !== "darwin") throw new Error("This installer supports Linux and macOS");
  const input = values.git;
  const rev = values.rev?.toLowerCase();
  if (!input || input.startsWith("-") || !rev || !/^[a-f0-9]{40}$/.test(rev)) throw new Error(usage);
  const remote = existsSync(input) ? pathToFileURL(resolve(input)).href : input;
  const profile = values.debug ? "debug" : "release";
  const data = resolve(values["data-dir"] ?? join(process.env.XDG_DATA_HOME || join(homedir(), ".local/share"), "gpuijs"));
  const launcher = join(resolve(values["bin-dir"] ?? join(homedir(), ".local/bin")), "gpuijs");
  const snapshot = join(data, "revisions", rev, profile);
  mkdirSync(dirname(launcher), { recursive: true });
  ensureManagedLauncher(launcher);
  mkdirSync(dirname(snapshot), { recursive: true });
  if (!snapshotPresent(snapshot, rev, profile)) {
    if (existsSync(snapshot)) throw new Error(`Invalid existing snapshot: ${snapshot}; use another --data-dir.`);
    const stage = mkdtempSync(join(dirname(snapshot), ".install-"));
    try {
      const source = join(stage, "source");
      run("git", ["init", "--quiet", source]);
      run("git", ["remote", "add", "origin", remote], source);
      run("git", ["fetch", "--depth=1", "--no-tags", "origin", rev], source);
      run("git", ["checkout", "--quiet", "--detach", "FETCH_HEAD"], source);
      if (run("git", ["rev-parse", "HEAD"], source, true) !== rev) throw new Error("Resolved revision does not match --rev");
      run(process.execPath, ["install", "--frozen-lockfile", "--ignore-scripts"], source);
      run("cargo", [
        "install", "--git", remote, "--rev", rev, "--locked", "--root", join(stage, "host"),
        "--target-dir", join(data, "build"), ...(values.debug ? ["--debug"] : []), "gpuijs",
      ]);
      writeFileSync(join(stage, "revision"), `${rev} ${profile}\n`);
      try { renameSync(stage, snapshot); }
      catch (error) { if (!snapshotPresent(snapshot, rev, profile)) throw error; }
    } finally {
      rmSync(stage, { recursive: true, force: true });
    }
  }
  makeLauncher(launcher, snapshot, rev, profile);
  console.log(`Installed ${launcher}\nPinned revision: ${rev}\nTypeScript package: ${join(snapshot, "source/js")}`);
}

try { install(); }
catch (error) { console.error(`gpuijs install: ${error instanceof Error ? error.message : String(error)}`); process.exitCode = 1; }
