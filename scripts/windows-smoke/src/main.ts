// Import the adapter before Vue captures the document.
import { Window, render } from "@gpuijs/core/vue"
import App from "./App.vue"
const win = new Window({ title: "GPUiJS Windows smoke", width: 520, height: 700 })
render(App, { win }, win)
