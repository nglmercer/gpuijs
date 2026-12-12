import net from "node:net"

const pipe = process.env.GPUIJS_BENCH_SOCKET ?? String.raw`\\.\pipe\gpuijs-bench-webgl`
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
async function waitForText(selector, expected, index = 0) {
  for (let attempt = 0; attempt < 30; attempt++) {
    const rect = await query(selector, index)
    if (rect?.text?.includes(expected)) return rect
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  throw new Error(`${selector} never contained ${JSON.stringify(expected)}`)
}

const result = await waitForText(".webgl-result", "WebGL: 255,0,0,255")
const canvas = await query(".webgl-canvas")
if (!canvas) throw new Error("webgl canvas not found")
const path = process.env.GPUIJS_BENCH_SCREENSHOT ?? "gpuijs-webgl.png"
const shot = await call({ cmd: "screenshot", path, diagnostics: true })
if (shot.error) throw new Error(shot.error)
console.log(JSON.stringify({ ok: true, webgl: result.text, canvas, screenshot: shot.screenshot }, null, 2))
socket.end()
