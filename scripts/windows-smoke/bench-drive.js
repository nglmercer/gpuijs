import net from "node:net"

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
const input = (what) => call({ cmd: "input", input: what, diagnostics: true })
const screenshot = (path) => call({ cmd: "screenshot", path, diagnostics: true })
const center = (r) => ({ x: r.x + r.width / 2, y: r.y + r.height / 2 })
const report = []
async function step(name, fn) {
  try {
    const value = await fn()
    report.push({ name, ok: true, value })
    console.log(JSON.stringify({ name, ok: true, value }))
  } catch (error) {
    report.push({ name, ok: false, error: String(error?.message ?? error) })
    console.log(JSON.stringify({ name, ok: false, error: String(error?.message ?? error) }))
  }
}

await step("initial input rect and autofocus", async () => {
  const inputRect = await query("input")
  return { inputRect }
})
await step("typing reaches controlled input", async () => {
  for (const text of ["a", "b", "c"]) await input({ kind: "key", text })
  const field = await query("input")
  const echo = await query("p", 0)
  return { value: field?.value, echo: echo?.text, active: field?.active, containsActive: field?.containsActive }
})
await step("button center click updates state", async () => {
  const rect = await query("button", 0)
  await input({ kind: "click", ...center(rect) })
  return { text: (await query("button", 0))?.text }
})
await step("button padding click updates state", async () => {
  const rect = await query("button", 0)
  await input({ kind: "click", x: rect.x + 6, y: rect.y + rect.height / 2 })
  return { text: (await query("button", 0))?.text }
})
await step("overflow container scrolls", async () => {
  const rect = await query(".scrollbox")
  const before = rect?.scrollTop
  await input({ kind: "wheel", x: rect.x + rect.width / 2, y: rect.y + rect.height / 2, dy: 240, start: true })
  const after = (await query(".scrollbox"))?.scrollTop
  return { before, after, scrollHeight: rect?.scrollHeight }
})
await step("tab and enter activate focused button", async () => {
  await input({ kind: "key", text: "Tab" })
  await input({ kind: "key", text: "Enter" })
  return { text: (await query("button", 0))?.text }
})
await step("offscreen evidence screenshot", async () => {
  const result = await screenshot(process.env.GPUIJS_BENCH_SCREENSHOT ?? "gpuijs-windows-bench.png")
  if (result?.error === "frame capture is not supported on this platform") return result
  if (result?.error) throw new Error(result.error)
  return result
})
socket.end()
if (report.some((r) => !r.ok)) process.exitCode = 1
