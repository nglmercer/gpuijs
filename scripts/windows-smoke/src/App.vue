<script setup lang="ts">
import { ClipboardItem, Menu, Notification, Tray, app, clipboard, dialog } from "@gpuijs/core/vue"
import type { Window as GpuWindow } from "@gpuijs/core/vue"
import { onMounted, ref } from "vue"

const props = defineProps<{ win: GpuWindow }>()
const input = ref("")
const clicks = ref(0)
const choice = ref("one")
const scrolled = ref(0)
const dropped = ref("")
const webgl = ref("WebGL: pending")
const glcanvas = ref()
const result = ref("No selection")
function report(value) {
  result.value = result.value === "No selection" ? value : result.value + " | " + value
}
async function open() {
  const picked = await dialog.showOpenDialog({
    title: "GPUiJS choose text",
    properties: ["openFile"],
    filters: [{ name: "Text", extensions: ["txt"] }],
  })
  report(picked.error || (picked.canceled ? "Canceled" : picked.filePaths[0]))
}
async function save() {
  const picked = await dialog.showSaveDialog({
    title: "GPUiJS save text",
    defaultPath: "gpuijs-save-test.txt",
    filters: [{ name: "Text", extensions: ["txt"] }],
  })
  report(picked.error || (picked.canceled ? "Save canceled" : picked.filePath))
}
function notify() {
  const toast = new Notification("GPUiJS", { body: input.value || "Windows smoke", silent: true })
  for (const name of ["show", "error", "close", "click"]) {
    toast.addEventListener(name, () => { report("Notification " + name) })
  }
}
async function copyRoundtrip() {
  const text = input.value || "Windows smoke clipboard"
  await clipboard.writeText(text)
  report("Clipboard: " + await clipboard.readText())
}
const PNG_1PX = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
async function imageRoundtrip() {
  const png = new Blob([Buffer.from(PNG_1PX, "base64")], { type: "image/png" })
  await clipboard.write([new ClipboardItem({ "text/plain": "gpuijs image caption", "image/png": png })])
  const [item] = await clipboard.read()
  const blob = await item.getType("image/png")
  const bytes = new Uint8Array(await blob.arrayBuffer())
  report(`Image clipboard: ${item.types.join("+")} ${bytes.length}b`)
}
async function dropFiles(event) {
  event.preventDefault()
  const file = event.dataTransfer?.files?.[0]
  if (!file) {
    dropped.value = event.dataTransfer?.getData("text/plain") || "drop without file"
    return
  }
  dropped.value = `${file.name}:${await file.text()}`
}
async function registerProtocol() {
  report(await app.setAsDefaultProtocolClient("gpuijs-smoke")
    ? "Protocol registered"
    : "Protocol registration failed")
}
app.on("open-url", (_event, url) => { report("URL: " + url) })

const describeFocused = () => {
  const el = document.activeElement
  return el ? el.tagName + (el.placeholder ? "/" + el.placeholder : "") : "none"
}
document.addEventListener("focusin", (event) => report("focusin " + describeFocused() + (event.relatedTarget ? " (related " + event.relatedTarget.tagName + ")" : "")))
document.addEventListener("focusout", (event) => report("focusout to " + describeFocused() + (event.relatedTarget ? " (related " + event.relatedTarget.tagName + ")" : "")))
function enterInInput() {
  report("enter in input, activeElement " + describeFocused())
}

function shader(gl, type, source) {
  const compiled = gl.createShader(type)
  gl.shaderSource(compiled, source)
  gl.compileShader(compiled)
  if (!gl.getShaderParameter(compiled, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(compiled))
  return compiled
}
onMounted(() => {
  const gl = glcanvas.value?.getContext?.("webgl2", { antialias: false })
  if (!gl) {
    webgl.value = "WebGL: unavailable"
    return
  }
  try {
    const program = gl.createProgram()
    gl.attachShader(program, shader(gl, gl.VERTEX_SHADER, "#version 300 es\nin vec2 position; void main() { gl_Position = vec4(position, 0.0, 1.0); }"))
    gl.attachShader(program, shader(gl, gl.FRAGMENT_SHADER, "#version 300 es\nprecision highp float; out vec4 outColor; void main() { outColor = vec4(1.0, 0.0, 0.0, 1.0); }"))
    gl.linkProgram(program)
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program))
    gl.useProgram(program)
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer())
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW)
    const position = gl.getAttribLocation(program, "position")
    gl.enableVertexAttribArray(position)
    gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0)
    gl.drawArrays(gl.TRIANGLES, 0, 3)
    const px = new Uint8Array(4)
    gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px)
    webgl.value = `WebGL: ${[...px].join(",")}`
  } catch (error) {
    webgl.value = `WebGL error: ${error instanceof Error ? error.message : String(error)}`
  }
})

const tray = new Tray("/tray.png")
tray.setToolTip("GPUiJS Windows smoke")
function showWindow() {
  props.win.show()
  report("Window shown")
}
function hideWindow() {
  props.win.hide()
  report("Window hidden")
}
tray.setContextMenu(Menu.buildFromTemplate([
  { label: "Show", click: showWindow },
  { label: "Hide", click: hideWindow },
  { label: "Reset counter", click: () => { clicks.value = 0 } },
  { type: "separator" },
  { label: "Quit", role: "quit" },
]))
tray.on("click", () => {
  props.win.show()
  report("Tray click")
})
tray.on("unavailable", () => {
  if (!props.win.isVisible()) props.win.show()
  report("Tray unavailable")
})
tray.on("ready", () => { report("Tray ready") })
props.win.on("close", (event) => {
  if (!tray.isAvailable()) return
  event.preventDefault()
  props.win.hide()
  report("Closed to tray")
})

Menu.setApplicationMenu(Menu.buildFromTemplate([
  { label: "File", submenu: [{ label: "Open", accelerator: "CmdOrCtrl+O", click: open }] },
]))
const popup = Menu.buildFromTemplate([{ label: "Reset", click: () => { clicks.value = 0 } }])
</script>

<template>
  <main>
    <input v-model="input" placeholder="Type here" autofocus @keydown.enter="enterInInput">
    <div class="dropzone" @dragover.prevent @drop="dropFiles">Drop files here<br>{{ dropped }}</div>
    <p>Echo: {{ input }}</p>
    <button :class="{ active: clicks % 2 }" @click="clicks++" @contextmenu.prevent="popup.popup()">
      Clicks: {{ clicks }}
    </button>
    <button @click="open">Choose text file</button>
    <button @click="save">Choose save path</button>
    <button @click="notify">Notify</button>
    <button @click="copyRoundtrip">Copy roundtrip</button>
    <button @click="registerProtocol">Register protocol</button>
    <select v-model="choice">
      <option value="one">One</option>
      <option value="two">Two</option>
      <option value="three">Three</option>
    </select>
    <p>Choice: {{ choice }}</p>
    <div class="scrollbox" @scroll="scrolled = $event.target.scrollTop">
      <div v-for="n in 20" :key="n" class="row">Scroll row {{ n }}</div>
    </div>
    <button class="small-button" @click="imageRoundtrip">Image clipboard roundtrip</button>
    <canvas ref="glcanvas" class="webgl-canvas" width="96" height="64"></canvas>
    <p class="webgl-result">{{ webgl }}</p>
    <p>Scroll: {{ scrolled }}</p>
    <p>{{ result }}</p>
  </main>
</template>

<style>
main { padding: 20px; background: white; color: #172635; height: 100vh; overflow-y: auto; }
button, input, select { display: block; width: 300px; height: 46px; padding: 8px; margin: 6px; border: 1px solid #345; box-sizing: border-box; }
button { background: #2563eb; color: white; }
button.active { background: #16803c; }
.small-button { height: 30px; padding: 3px 8px; }
p { margin: 6px; min-height: 22px; }
.dropzone { position: fixed; right: 12px; top: 32px; width: 160px; height: 96px; border: 2px dashed #2563eb; padding: 8px; box-sizing: border-box; overflow: hidden; background: #eff6ff; }
.webgl-canvas { width: 96px; height: 64px; margin: 6px; border: 1px solid #345; }
.scrollbox { width: 300px; height: 78px; margin: 6px; overflow-y: auto; border: 1px solid #345; }
.row { height: 28px; padding: 4px 8px; box-sizing: border-box; }
</style>
