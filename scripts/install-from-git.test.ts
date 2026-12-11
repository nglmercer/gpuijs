import { afterEach, expect, test } from "bun:test";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const dirs: string[] = [];
afterEach(() => { for (const path of dirs.splice(0)) rmSync(path, { recursive: true, force: true }); });

function fixture() {
  const dir = mkdtempSync(join(tmpdir(), "gpuijs-pin-test-"));
  dirs.push(dir);
  const repo = join(dir, "repo");
  const fakeTools = join(dir, "tools");
  const cli = join(repo, "js/bin");
  const data = join(dir, "data's folder");
  const bin = join(dir, "bin folder");
  const launcher = join(bin, "gpuijs");
  mkdirSync(cli, { recursive: true });
  mkdirSync(fakeTools);
  const git = (...args: string[]) => {
    const result = Bun.spawnSync(["git", ...args], { cwd: repo });
    if (result.exitCode !== 0) throw new Error(result.stderr.toString());
    return result.stdout.toString().trim();
  };
  writeFileSync(join(repo, "package.json"), '{"name":"install-fixture","private":true}');
  const lock = Bun.spawnSync([process.execPath, "install", "--lockfile-only", "--ignore-scripts"], { cwd: repo });
  if (lock.exitCode !== 0) throw new Error(lock.stderr.toString());
  writeFileSync(join(cli, "gpuijs.js"), 'console.log(JSON.stringify({ host: process.env.GPUIJS_HOST, args: process.argv.slice(2), label: "first" }));\n');
  git("init", "-q");
  git("add", ".");
  git("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "First");
  const rev = git("rev-parse", "HEAD");
  writeFileSync(join(cli, "gpuijs.js"), 'console.log("second");\n');
  git("add", ".");
  git("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "Second");
  const newer = git("rev-parse", "HEAD");
  writeFileSync(join(fakeTools, "cargo"), [
    "#!/bin/sh",
    "set -eu",
    "printf '%s\\n' \"$@\" >> \"$PIN_TEST_CARGO_LOG\"",
    '[ -z "${PIN_TEST_FAIL:-}" ] || exit 42',
    'while [ "$#" -gt 0 ]; do',
    '  if [ "$1" = --root ]; then',
    '    mkdir -p "$2/bin"',
    '    printf \'#!/bin/sh\\nexit 0\\n\' > "$2/bin/gpuijs"',
    '    chmod +x "$2/bin/gpuijs"',
    '    exit 0',
    '  fi',
    '  shift',
    'done',
    'exit 99',
    '',
  ].join("\n"));
  chmodSync(join(fakeTools, "cargo"), 0o755);
  const cargoLog = join(dir, "cargo.log");
  const install = (sha: string, fail = false) => Bun.spawnSync([
    process.execPath, join(import.meta.dir, "install-from-git.ts"), "--git", pathToFileURL(repo).href,
    "--rev", sha, "--debug", "--data-dir", data, "--bin-dir", bin,
  ], { env: { ...process.env, PATH: `${fakeTools}:${process.env.PATH}`, PIN_TEST_CARGO_LOG: cargoLog, PIN_TEST_FAIL: fail ? "1" : "" } });
  return { data, bin, launcher, rev, newer, cargoLog, install };
}

test("pins both sides to a revision, quotes paths, and reuses completed installs", () => {
  const f = fixture();
  const result = f.install(f.rev);
  if (result.exitCode !== 0) throw new Error(result.stderr.toString());
  expect(Bun.spawnSync([f.launcher, "--version"]).stdout.toString()).toBe(`gpuijs ${f.rev} (debug)\n`);
  expect(Bun.spawnSync([f.launcher, "--print-core-dir"]).stdout.toString().trim()).toBe(join(f.data, "revisions", f.rev, "debug/source/js"));
  const caller = Bun.spawnSync([f.launcher, "dev", "path with spaces", "--", "a'b"]);
  expect(JSON.parse(caller.stdout.toString())).toEqual({
    label: "first",
    args: ["dev", "path with spaces", "--", "a'b"],
    host: join(f.data, "revisions", f.rev, "debug/host/bin/gpuijs"),
  });
  const recorded = readFileSync(f.cargoLog, "utf8");
  expect(recorded).toContain(`--rev\n${f.rev}\n--locked\n`);
  expect(f.install(f.rev).exitCode).toBe(0);
  expect(readFileSync(f.cargoLog, "utf8")).toBe(recorded);
});

test("failed upgrades do not replace the active launcher, and no floating ref is accepted", () => {
  const f = fixture();
  expect(f.install(f.rev).exitCode).toBe(0);
  const before = readFileSync(f.launcher, "utf8");
  expect(f.install(f.newer, true).exitCode).toBe(1);
  expect(f.install("main").exitCode).toBe(1);
  expect(readFileSync(f.launcher, "utf8")).toBe(before);
  expect(readdirSync(join(f.data, "revisions", f.newer))).toEqual([]);
});

test("does not overwrite an unmanaged launcher or follow a symlink", () => {
  const f = fixture();
  mkdirSync(f.bin);
  const untracked = join(f.bin, "other");
  writeFileSync(untracked, "user data");
  symlinkSync(untracked, f.launcher);
  expect(f.install(f.rev).exitCode).toBe(1);
  expect(readFileSync(untracked, "utf8")).toBe("user data");
  expect(existsSync(f.cargoLog)).toBe(false);
});
