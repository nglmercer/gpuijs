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
const closeEnough = (a, b, tolerance = 0.51) => Math.abs(a - b) <= tolerance
const assert = (condition, message) => {
  if (!condition) throw new Error(message)
}

const state = await call({ cmd: "renderstate" })
const metrics = state.window
assert(metrics, "renderstate has no native window metrics")
assert(metrics.scaleFactor > 0, "scaleFactor must be positive")
assert(metrics.logicalSize?.[0] > 0 && metrics.logicalSize?.[1] > 0, "logicalSize must be positive")
assert(metrics.deviceSize?.[0] > 0 && metrics.deviceSize?.[1] > 0, "deviceSize must be positive")

const query = await call({ cmd: "query", selector: "button", index: 0 })
assert(closeEnough(query.viewport.width, metrics.logicalSize[0]), `JS viewport width ${query.viewport.width} != native logical width ${metrics.logicalSize[0]}`)
assert(closeEnough(query.viewport.height, metrics.logicalSize[1]), `JS viewport height ${query.viewport.height} != native logical height ${metrics.logicalSize[1]}`)
assert(closeEnough(query.devicePixelRatio, metrics.scaleFactor, 0.001), `JS devicePixelRatio ${query.devicePixelRatio} != native scaleFactor ${metrics.scaleFactor}`)

const before = Number.parseInt(query.rect?.text?.match(/Clicks: (\d+)/)?.[1] ?? "0", 10)
await call({ cmd: "input", input: { kind: "click", x: query.rect.x + query.rect.width / 2, y: query.rect.y + query.rect.height / 2 } })
const afterQuery = await call({ cmd: "query", selector: "button", index: 0 })
const after = Number.parseInt(afterQuery.rect?.text?.match(/Clicks: (\d+)/)?.[1] ?? "0", 10)
assert(after === before + 1, `logical-coordinate click did not increment counter (${before} -> ${after})`)

const path = process.env.GPUIJS_BENCH_SCREENSHOT ?? "gpuijs-display-probe.png"
const shot = await call({ cmd: "screenshot", path, diagnostics: true })
if (shot.error) throw new Error(shot.error)
assert(shot.screenshot.width === metrics.deviceSize[0], `capture width ${shot.screenshot.width} != device width ${metrics.deviceSize[0]}`)
assert(shot.screenshot.height === metrics.deviceSize[1], `capture height ${shot.screenshot.height} != device height ${metrics.deviceSize[1]}`)

console.log(JSON.stringify({
  ok: true,
  native: metrics,
  js: { viewport: query.viewport, devicePixelRatio: query.devicePixelRatio },
  click: { before, after },
  screenshot: shot.screenshot,
}, null, 2))
socket.end()
