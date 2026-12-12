// Import the adapter before Vue captures the document.
import { Window, app, render } from "@gpuijs/core/vue"
import App from "./App.vue"

const singleInstance = process.env.GPUIJS_SINGLE_INSTANCE === "1"
const lockKey = process.env.GPUIJS_SINGLE_INSTANCE_KEY ?? "gpuijs-windows-smoke"
const ownsLock = !singleInstance || await app.requestSingleInstanceLock(lockKey)

if (ownsLock) {
  const win = new Window({ title: "GPUiJS Windows smoke", width: 520, height: 700 })
  render(App, { win }, win)
  if (singleInstance) {
    const marker = document.createElement("pre")
    marker.id = "single-instance-lock"
    marker.textContent = `lock-owned:${lockKey}`
    document.body.insertBefore(marker, document.body.firstChild)
    app.on("second-instance", (_event, args, cwd) => {
      const marker = document.createElement("pre")
      marker.id = "second-instance"
      const url = args.find((arg) => String(arg).startsWith("gpuijs-test://"))
      marker.textContent = encodeURIComponent(JSON.stringify({
        url,
        flag: args.includes("--forwarded-flag"),
        argc: args.length,
        cwd,
      }))
      document.body.insertBefore(marker, document.body.firstChild)
    })
    app.on("open-url", (_event, url) => {
      const marker = document.createElement("pre")
      marker.id = "forwarded-open-url"
      marker.textContent = String(url)
      document.body.insertBefore(marker, document.body.firstChild)
    })
  }
} else {
  app.quit()
}
