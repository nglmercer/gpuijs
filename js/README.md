# gpuijs

React, Vue and Solid apps rendered natively by [GPUI](https://gpui.rs). The app runs under Bun; a Rust host lays it out with the app's CSS (Tailwind included) and draws it on the GPU. Prebuilt hosts are supplied by platform packages for macOS and Windows 10/11 x64. Linux supports source builds.

```sh
bun add @gpuijs/core react
bunx gpuijs dev .      # run the app in this directory (src/main.tsx)
bunx gpuijs build .    # package it under .gpuijs/ for the current platform
```

```tsx
import { render } from "@gpuijs/core/react" // or gpuijs/vue, gpuijs/solid
render(<App />)
```

Documentation: [docs.gpuijs.dev](https://docs.gpuijs.dev)
