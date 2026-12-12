import net from "node:net"
const socket = net.connect(process.env.GPUIJS_BENCH_SOCKET ?? String.raw`\\.\pipe\gpuijs-bench-smoke`)
socket.setEncoding("utf8")
let buffer = "", nextId = 1
const waiting = new Map()
socket.on("data", chunk => {
  buffer += chunk
  let nl
  while ((nl = buffer.indexOf("\n")) >= 0) {
    const line = buffer.slice(0, nl); buffer = buffer.slice(nl + 1)
    if (!line) continue
    const reply = JSON.parse(line)
    waiting.get(reply.id)?.(reply); waiting.delete(reply.id)
  }
})
await new Promise((resolve, reject) => { socket.once("connect", resolve); socket.once("error", reject) })
const call = command => new Promise(resolve => { const id = nextId++; waiting.set(id, resolve); socket.write(JSON.stringify({ id, ...command }) + "\n") })
const query = async (selector, index = 0) => (await call({ cmd: "query", selector, index })).rect
const input = what => call({ cmd: "input", input: what, diagnostics: true })
const center = r => ({ x: r.x + r.width / 2, y: r.y + r.height / 2 })
const clickButton = async index => {
  const rect = await query("button", index)
  await input({ kind: "click", ...center(rect) })
}
const result = async () => (await query("p", 3))?.text
const report = []
async function step(name, fn) {
  try { report.push({ name, ok: true, value: await fn() }) }
  catch (error) { report.push({ name, ok: false, error: String(error?.message ?? error) }) }
  console.log(JSON.stringify(report.at(-1)))
}
await step("clipboard write/read roundtrip", async () => {
  await clickButton(4)
  return await result()
})
await step("protocol registration reports success", async () => {
  await clickButton(5)
  return await result()
})
await step("notification api reports show or error", async () => {
  await clickButton(3)
  await new Promise(resolve => setTimeout(resolve, 500))
  return await result()
})
socket.end()
if (report.some(r => !r.ok)) process.exitCode = 1
