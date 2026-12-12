import net from "node:net"
import { writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"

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
const assert = (condition, message) => {
  if (!condition) throw new Error(message)
}
async function click(selector, index = 0) {
  const rect = await query(selector, index)
  assert(rect, `${selector} not found`)
  await input({ kind: "click", x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 })
}
async function waitForText(selector, expected, index = 0) {
  for (let attempt = 0; attempt < 30; attempt++) {
    const rect = await query(selector, index)
    if (rect?.text?.includes(expected)) return rect
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  throw new Error(`${selector} never contained ${JSON.stringify(expected)}`)
}

await click("button", 6)
const result = await waitForText("p", "Image clipboard:", 3)
assert(result.text.includes("text/plain+image/png"), `clipboard types mismatch: ${result.text}`)
assert(result.text.includes("70b"), `clipboard image byte length mismatch: ${result.text}`)

const dropPath = process.env.GPUIJS_DROP_FILE ?? join(tmpdir(), "drop-test.txt")
writeFileSync(dropPath, "drop-ok")
const zone = await query(".dropzone")
assert(zone, "drop zone not found")
await input({ kind: "filedrop", x: zone.x + zone.width / 2, y: zone.y + zone.height / 2, paths: [dropPath] })
const dropped = await waitForText(".dropzone", "drop-test.txt:drop-ok")
const path = process.env.GPUIJS_BENCH_SCREENSHOT ?? "gpuijs-clipboard-drop.png"
const shot = await call({ cmd: "screenshot", path, diagnostics: true })
if (shot.error) throw new Error(shot.error)
console.log(JSON.stringify({ ok: true, clipboard: result.text, drop: dropped.text, screenshot: shot.screenshot }, null, 2))
socket.end()
