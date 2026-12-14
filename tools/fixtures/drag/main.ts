import { height, mountDragProbe, width } from "./page.ts";

const bundle = process.env.GPUIJS_EMBEDDED_BUNDLE;
if (!bundle) throw new Error("Launch this probe with the GPUiJS host");
const { Window, withWindow } = await import(bundle) as typeof import("../../../js/embedded-entry.ts");
const window = new Window({ width, height, title: "GPUiJS drag probe" });
withWindow(window, mountDragProbe);
