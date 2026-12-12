import net from "node:net"
import path from "node:path"
import { fileURLToPath } from "node:url"

const here = path.dirname(fileURLToPath(import.meta.url))
const repo = path.resolve(here, "../..")
const runId = `${process.pid}-${Date.now()}`
const key = `gpuijs-single-test-${runId}`
const benchPipe = String.raw`\\.\pipe\gpuijs-single-bench-${runId}`
const screenshotPath = process.env.GPUIJS_BENCH_SCREENSHOT ?? path.join(process.env.USERPROFILE ?? here, "gpuijs-single-instance.png")
const logPath = process.env.GPUIJS_SINGLE_INSTANCE_LOG ?? path.join(process.env.USERPROFILE ?? here, "gpuijs-single-instance.log")
const cli = path.join(repo, "js/bin/gpuijs.js")
const host = path.join(repo, "target/debug/gpuijs.exe")
const bundle = path.join(here, ".gpuijs/app.js")
const css = path.join(here, ".gpuijs/app.css")
const publicDir = path.join(here, "public")
const output = []
const report = []

function watch(proc, label) {
  for (const stream of [proc.stdout, proc.stderr]) {
    if (!stream) continue
    ;(async () => {
      for await (const chunk of stream) output.push(`[${label}] ${new TextDecoder().decode(chunk)}`)
    })()
  }
}

function connectOnce(pipe) {
  return new Promise((resolve) => {
    const socket = net.connect(pipe)
    socket.once("connect", () => resolve(socket))
    socket.once("error", () => {
      socket.destroy()
      resolve(null)
    })
  })
}

async function waitForBench(pipe, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    const socket = await connectOnce(pipe)
    if (socket) return socket
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  throw new Error(`bench pipe did not appear: ${pipe}`)
}

async function benchClient(pipe) {
  const socket = await waitForBench(pipe)
  socket.setEncoding("utf8")
  let buffer = ""
  let nextId = 1
  const waiting = new Map()
  socket.on("data", (chunk) => {
    buffer += chunk
    let nl
    while ((nl = buffer.indexOf("\n")) >= 0) {
      const line = buffer.slice(0, nl)
      buffer = buffer.slice(nl + 1)
      if (!line) continue
      const reply = JSON.parse(line)
      waiting.get(reply.id)?.(reply)
      waiting.delete(reply.id)
    }
  })
  return {
    socket,
    call(command) {
      const id = nextId++
      return new Promise((resolve) => {
        waiting.set(id, resolve)
        socket.write(JSON.stringify({ id, ...command }) + "\n")
      })
    },
  }
}

async function queryText(bench, selector, timeoutMs = 10000) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    const result = await bench.call({ cmd: "query", selector, index: 0 })
    if (result.rect?.text) return result.rect.text
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  throw new Error(`selector ${selector} did not produce text`)
}

function step(name, value) {
  report.push({ name, value })
  console.log(JSON.stringify({ name, value }))
}

const env = {
  ...process.env,
  GPUIJS_SINGLE_INSTANCE: "1",
  GPUIJS_SINGLE_INSTANCE_KEY: key,
  GPUIJS_BENCH_SOCKET: benchPipe,
  GPUIJS_BENCH_ISOLATE_POINTER: "1",
}

const first = Bun.spawn([process.execPath, cli, "dev", here], {
  cwd: here,
  env,
  stdout: "pipe",
  stderr: "pipe",
})
watch(first, "first")

let bench
try {
  bench = await benchClient(benchPipe)
  const lockText = await queryText(bench, "#single-instance-lock")
  step("first instance owns lock", lockText)
  if (lockText !== `lock-owned:${key}`) throw new Error(`unexpected lock marker: ${lockText}`)

  const secondEnv = {
    ...process.env,
    GPUIJS_BUN: process.execPath,
    GPUIJS_APP_NAME: "gpuijs-windows-smoke",
    GPUIJS_CSS: css,
    GPUIJS_PUBLIC: publicDir,
    GPUIJS_SINGLE_INSTANCE: "1",
    GPUIJS_SINGLE_INSTANCE_KEY: key,
    GPUIJS_BENCH_SOCKET: String.raw`\\.\pipe\gpuijs-single-second-${runId}`,
  }
  const url = `gpuijs-test://forwarded/${runId}`
  const second = Bun.spawn([host, bundle, url, "--forwarded-flag"], {
    cwd: here,
    env: secondEnv,
    stdout: "pipe",
    stderr: "pipe",
  })
  watch(second, "second")
  const secondExit = await Promise.race([
    second.exited,
    new Promise((resolve) => setTimeout(() => resolve("timeout"), 10000)),
  ])
  step("second instance exited", secondExit)
  if (secondExit !== 0) throw new Error(`second instance exit was ${secondExit}, expected 0`)

  const forwardedText = await queryText(bench, "#second-instance")
  step("forwarded argv encoded text", forwardedText)
  const forwarded = JSON.parse(decodeURIComponent(forwardedText))
  step("first instance received forwarded argv", forwarded)
  if (forwarded.url !== url) throw new Error(`forwarded URL was ${forwarded.url}, expected ${url}`)
  if (forwarded.flag !== true) throw new Error("forwarded args did not include --forwarded-flag")
  if (forwarded.argc < 4) throw new Error(`forwarded argc was ${forwarded.argc}, expected at least 4`)
  if (path.resolve(forwarded.cwd).toLowerCase() !== path.resolve(here).toLowerCase()) {
    throw new Error(`forwarded cwd was ${forwarded.cwd}, expected ${here}`)
  }

  const openUrl = await queryText(bench, "#forwarded-open-url")
  step("first instance received forwarded open-url", openUrl)
  if (openUrl !== url) throw new Error(`forwarded open-url was ${openUrl}, expected ${url}`)

  const shot = await bench.call({ cmd: "screenshot", path: screenshotPath, diagnostics: true })
  if (shot.error) throw new Error(`screenshot failed: ${shot.error}`)
  step("single-instance evidence screenshot", screenshotPath)
} finally {
  bench?.socket?.end()
  Bun.spawnSync(["taskkill", "/PID", String(first.pid), "/T", "/F"], { stdout: "ignore", stderr: "ignore" })
  await Promise.race([first.exited, new Promise((resolve) => setTimeout(resolve, 2000))])
  await Bun.write(logPath, output.join(""))
}

if (!report.length) process.exitCode = 1
