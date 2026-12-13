# CLI

The `gpuijs` command has two subcommands: `dev` runs an app, and `build` packages it.

```text
gpuijs dev <app-dir> [args...]
gpuijs build <app-dir> [--sign <identity>] [--deb]
```

`<app-dir>` defaults to the current directory. The `@gpuijs/core` package installs it: an app calls `gpuijs` from its `package.json` scripts, or runs `bunx gpuijs`. In the gpuijs repository, call the CLI as `bun js/bin/gpuijs.js`.

## `gpuijs dev`

```sh
gpuijs dev examples/shadcn-demo
```

`dev` builds the app and launches it in four steps.

### 1. Bundle the JavaScript

`src/main.*` is bundled with `Bun.build` into `.gpuijs/app.js`:

- **Target `bun`, with the `browser` export condition.** Packages resolve to their browser builds, because the app is a client UI. Their "node" builds are often server renderers (react-resizable-panels' has no layout effects, for example).
- **CSS imports are dropped from the bundle.** Step 2 compiles them instead.
- **`*.svg?react` imports become components,** as with `vite-plugin-svgr` (see [SVG as components](assets.html#svg-files-as-components)).
- **Development builds by default.** Set `GPUIJS_PRODUCTION=1` to bundle production builds (`NODE_ENV=production` for React, Vue and Solid) and minify, as `build` does. Use it for benchmarks.

### 2. Compile the CSS

The CLI collects the app's stylesheets in the order a browser would apply them:

1. `src/app.css`, if it exists.
2. Every `.css` file the JavaScript imports, depth-first in module evaluation order, as Vite applies them. Files that `app.css` already `@import`s are skipped.

It writes `.gpuijs/entry.css` with one `@import` per sheet and runs the Tailwind v4 CLI on it, with the app's directory as the working directory. Tailwind scans the app's sources for class names, and plain CSS passes through unchanged. The result is `.gpuijs/app.css`.

### 3. Read the page settings

- The `class` attribute of `<body>` in `index.html`, if any, is passed to the app as `GPUIJS_BODY_CLASS`. The renderer adds those classes to `<body>`.
- The app name from `package.json` goes to the app as `GPUIJS_APP_NAME`.
- `public/` is passed as `GPUIJS_PUBLIC`.

### 4. Launch the host

The CLI starts the host binary with the bundle's path. The host opens a socket and two pipes, starts Bun on the bundle, waits for it to connect and opens each window the app asks for. When the last window closes, the app is told and normally quits; an app that handles `window-all-closed` decides itself.

The host binary is `GPUIJS_HOST` if set, else `target/debug/gpuijs` (or `gpuijs.exe`) in a gpuijs checkout, else the one in the matching `@gpuijs/<platform>-<arch>` package installed with `@gpuijs/core`. Stopping the CLI with Ctrl+C (or `SIGTERM`) closes the window too.

> [!NOTE]
> There's no hot reload yet. Restart `gpuijs dev` to see changes.

Arguments after `<app-dir>` are forwarded to the host and reach the app in its `process.argv`, as does a clicked deep link in a packaged or desktop-registered launch. That makes `gpuijs dev . myapp://open` a way to test [deep links](api.html#deep-links-app-setasdefaultprotocolclient-and-open-url) by hand; a leading `--` separator is dropped.

## Install from a pinned Git revision

On Linux and macOS, use Cargo for the native host and Bun for the CLI without publishing GPUiJS to npm. Install Git, Bun, Rust/Cargo and the platform's native build libraries first.

```sh
git clone <repository-url> gpuijs
cd gpuijs
git checkout --detach <full-commit-sha>
bun scripts/install-from-git.ts --git "$(git remote get-url origin)" --rev "$(git rev-parse HEAD)"
~/.local/bin/gpuijs --version
~/.local/bin/gpuijs dev /path/to/app
```

Start at a revision that contains this installer. It fetches the exact SHA, installs the JS workspace with its lockfile, and runs `cargo install --git … --rev … --locked` at that same SHA. The launcher automatically selects the matching host and forwards arguments to the CLI. The default build is release; pass `--debug` for development, or `--bin-dir` and `--data-dir` to install side by side. The installer won't replace an unmanaged `gpuijs` executable.

If your app imports `@gpuijs/core`, use the absolute directory returned by `gpuijs --print-core-dir` as the app's `file:` dependency and run `bun install` there. Keep that directory on the same SHA as the launcher. A Cargo install alone only installs the Rust executable, not the JS adapter.

## `gpuijs build`

```sh
gpuijs build examples/shadcn-demo
gpuijs build examples/shadcn-demo --sign "Developer ID Application: Jane Doe (TEAMID)"
```

`build` runs the same bundling and CSS steps with production builds and minification. It then:

1. Takes the release host: `GPUIJS_HOST` if set, else the installed `@gpuijs/<platform>-*` package's. In a gpuijs checkout it runs `cargo build --release` and takes `target/release/gpuijs`.
2. Creates the package: `.gpuijs/<Name>.app` on macOS with the host as its executable, `.gpuijs/<Name>-linux-<arch>` on Linux with the host at `bin/<Name>`, or [a Windows portable directory](shipping.html#windows) with the host at `bin/<Name>.exe`.
3. Compiles the bundle into a standalone Bun executable at `Resources/app` (`Contents/Resources/app` on macOS, `Resources/app.exe` on Windows), so the user doesn't need Bun installed.
4. Copies `app.css`, `public/` and a small `gpuijs.json` (name and bundle id) into the resources.
5. Writes the platform metadata: `Info.plist` from `package.json` on macOS, an `AppRun` launcher and a `<id>.desktop` entry on Linux, or a `<Name>.cmd` launcher on Windows.
6. With `--sign` (macOS only), signs the sidecar and then the bundle with the hardened runtime and the JIT entitlements Bun needs.

The full story, notarization included, is in [Packaging](shipping.html).

## Exit codes and errors

| Situation | Result |
| --- | --- |
| Unknown command, `build` flags other than `--sign <identity>`, or `--sign` with `dev` | Prints usage, exits 1 |
| No `src/main.*` | `gpuijs: no src/main.{tsx,jsx,ts,js} in <dir>`, exits 1 |
| Bundling fails | Bun's build log, exits 1 |
| Tailwind fails | Tailwind's exit code |
| Host binary missing | `host binary not found at …; run cargo build or set GPUIJS_HOST`, exits 1 |
| No host package for this platform | Explains that the host is missing and points Linux users to the pinned/source install, exits 1 |
| App exits | The host's exit code |

## Environment variables

The CLI reads `GPUIJS_HOST` and `GPUIJS_PRODUCTION`, and passes several variables on to the host and the app. [Environment variables](env-vars.html) lists them all.
