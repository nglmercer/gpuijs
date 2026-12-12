<script setup lang="ts">
import { Menu, Notification, Tray, app, clipboard, dialog } from "@gpuijs/core/vue"
import type { Window as GpuWindow } from "@gpuijs/core/vue"
import { ref } from "vue"

const props = defineProps<{ win: GpuWindow }>()
const input = ref("")
const clicks = ref(0)
const choice = ref("one")
const scrolled = ref(0)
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
async function registerProtocol() {
  report(await app.setAsDefaultProtocolClient("gpuijs-smoke")
    ? "Protocol registered"
    : "Protocol registration failed")
}
app.on("open-url", (_event, url) => { report("URL: " + url) })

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
    <input v-model="input" placeholder="Type here" autofocus>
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
    <p>Scroll: {{ scrolled }}</p>
    <p>{{ result }}</p>
  </main>
</template>

<style>
main { padding: 20px; background: white; color: #172635; height: 100vh; overflow-y: auto; }
button, input, select { display: block; width: 300px; height: 46px; padding: 8px; margin: 6px; border: 1px solid #345; box-sizing: border-box; }
button { background: #2563eb; color: white; }
button.active { background: #16803c; }
p { margin: 6px; min-height: 22px; }
.scrollbox { width: 300px; height: 78px; margin: 6px; overflow-y: auto; border: 1px solid #345; }
.row { height: 28px; padding: 4px 8px; box-sizing: border-box; }
</style>
