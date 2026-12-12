<script setup>
import { Menu, Notification, dialog } from "@gpuijs/core/vue"
import { ref } from "vue"

const input = ref("")
const clicks = ref(0)
const result = ref("No selection")
async function open() {
  const picked = await dialog.showOpenDialog({
    title: "GPUiJS choose text",
    properties: ["openFile"],
    filters: [{ name: "Text", extensions: ["txt"] }],
  })
  result.value = picked.error || (picked.canceled ? "Canceled" : picked.filePaths[0])
}
function notify() {
  const toast = new Notification("GPUiJS", { body: input.value || "Windows smoke", silent: true })
  for (const name of ["show", "error", "close", "click"]) {
    toast.addEventListener(name, () => { result.value = "Notification " + name })
  }
}
Menu.setApplicationMenu(Menu.buildFromTemplate([
  { label: "File", submenu: [{ label: "Open", accelerator: "CmdOrCtrl+O", click: open }] },
]))
const popup = Menu.buildFromTemplate([{ label: "Reset", click: () => { clicks.value = 0 } }])
</script>

<template>
  <main>
    <input v-model="input" placeholder="Type here">
    <p>Echo: {{ input }}</p>
    <button :class="{ active: clicks % 2 }" @click="clicks++" @contextmenu.prevent="popup.popup()">
      Clicks: {{ clicks }}
    </button>
    <button @click="open">Choose text file</button>
    <button @click="notify">Notify</button>
    <p>{{ result }}</p>
  </main>
</template>

<style>
main { padding: 20px; background: white; color: #172635; height: 100vh; }
button, input { display: block; width: 300px; height: 46px; padding: 8px; margin: 6px; border: 1px solid #345; }
button { background: #2563eb; color: white; }
button.active { background: #16803c; }
p { margin: 6px; min-height: 22px; }
</style>
