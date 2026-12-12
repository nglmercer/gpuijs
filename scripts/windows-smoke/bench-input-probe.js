import { spawnSync } from "node:child_process"
import net from "node:net"
import { fileURLToPath } from "node:url"

const pipe = process.env.GPUIJS_BENCH_SOCKET ?? String.raw`\\.\pipe\gpuijs-bench-smoke`
const socket = net.connect(pipe)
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
await new Promise((resolve, reject) => {
  socket.once("connect", resolve)
  socket.once("error", reject)
})
function call(command) {
  const id = nextId++
  return new Promise((resolve) => {
    waiting.set(id, resolve)
    socket.write(JSON.stringify({ id, ...command }) + "\n")
  })
}
const query = async (selector, index = 0) => (await call({ cmd: "query", selector, index })).rect
const input = (what, acknowledge = false) => call({ cmd: "input", input: what, acknowledge, diagnostics: true })
const assert = (condition, message) => {
  if (!condition) throw new Error(message)
}
async function focusField() {
  const rect = await query("input")
  assert(rect, "input field not found")
  await input({ kind: "click", x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 })
}
async function clearField() {
  await input({ kind: "key", text: "a", modifiers: { control: true } })
  await input({ kind: "key", text: "Backspace" })
}
async function type(text) {
  const timings = []
  for (const char of text) timings.push(await input({ kind: "key", text: char }))
  return timings
}
function timingSummary(timings) {
  const values = timings.map((timing) => timing.presentStartMs ?? timing.drawStartMs).filter((value) => typeof value === "number")
  return {
    samples: values.length,
    averageMs: values.length ? values.reduce((sum, value) => sum + value, 0) / values.length : null,
    maxMs: values.length ? Math.max(...values) : null,
  }
}
function runPowerShell(args) {
  const result = spawnSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...args], { encoding: "utf8" })
  if (result.error) throw result.error
  if (result.status !== 0) throw new Error(`PowerShell failed: ${result.stderr || result.stdout}`)
  return result.stdout.trim()
}
function postDeadKey(deadChar, composedChar) {
  const hwndText = runPowerShell(["-Command", "(Get-Process gpuijs -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty MainWindowHandle)"])
  const hwnd = Number.parseInt(hwndText, 10)
  assert(Number.isFinite(hwnd) && hwnd !== 0, `gpuijs main window handle not found: ${hwndText}`)
  const script = fileURLToPath(new URL("./bench-deadkey-probe.ps1", import.meta.url))
  const output = runPowerShell(["-File", script, "-Hwnd", String(hwnd), "-DeadChar", String(deadChar), "-ComposedChar", String(composedChar)])
  const posted = JSON.parse(output)
  assert(posted.dead && posted.composed, `WM_DEADCHAR/WM_CHAR post failed: ${output}`)
}

await focusField()
await clearField()
const unicode = "áéíóúñ漢字🙂"
await type(unicode)
let field = await query("input")
let echo = await query("p", 0)
assert(field?.value === unicode, `unicode value mismatch: ${JSON.stringify(field?.value)}`)
assert(echo?.text === `Echo: ${unicode}`, `unicode echo mismatch: ${JSON.stringify(echo?.text)}`)

await clearField()
const burst = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_."
const burstTimings = await type(burst)
field = await query("input")
echo = await query("p", 0)
assert(field?.value === burst, `burst value mismatch at ${field?.value?.length ?? 0} chars`)
assert(echo?.text === `Echo: ${burst}`, "burst echo mismatch")

await clearField()
await type("select me")
await input({ kind: "key", text: "a", modifiers: { control: true } })
await type("replacement")
field = await query("input")
assert(field?.value === "replacement", `ctrl+a replacement mismatch: ${JSON.stringify(field?.value)}`)

// A Spanish dead-key sequence reaches Windows as WM_DEADCHAR (acute accent) followed
// by the already-composed WM_CHAR. The host must replace the marked accent, not append both.
postDeadKey(0x00b4, 0x00e1)
await new Promise((resolve) => setTimeout(resolve, 250))
field = await query("input")
assert(field?.value === "replacementá", `dead-key composition mismatch: ${JSON.stringify(field?.value)}`)

const path = process.env.GPUIJS_BENCH_SCREENSHOT ?? "gpuijs-input-probe.png"
const shot = await call({ cmd: "screenshot", path, diagnostics: true })
if (shot.error) throw new Error(shot.error)
console.log(JSON.stringify({ ok: true, unicode, burstLength: burst.length, burstTiming: timingSummary(burstTimings), finalValue: field.value, screenshot: shot.screenshot }, null, 2))
socket.end()
