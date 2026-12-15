# Packaging

`gpuijs build` turns an app directory into a self-contained package — a `.app` bundle on macOS, a portable directory on Linux and Windows. The user doesn't need Bun, Node or Rust installed.

```sh
bunx gpuijs build .                                                   # unsigned, for this machine
bunx gpuijs build . --sign "Developer ID Application: Jane Doe (TEAMID)"   # macOS only
```

The result is `<app-dir>/.gpuijs/<Name>.app` on macOS, `<app-dir>/.gpuijs/<Name>-linux-<arch>` on Linux, or `<app-dir>/.gpuijs/<Name>-windows-<arch>` on Windows.

## Name, identifier and version

They come from the app's `package.json`:

```json
{
  "name": "my-app",
  "version": "1.0.0",
  "gpuijs": { "name": "My App", "id": "com.example.myapp" }
}
```

| Field | Becomes | Default |
| --- | --- | --- |
| `gpuijs.name` | The bundle name, `CFBundleName`, `CFBundleDisplayName`, the executable name and `app.getName()` | `productName`, then `name`, then the directory name |
| `gpuijs.id` | `CFBundleIdentifier`, and the name of the data and cache directories | `dev.gpuijs.<name>` |
| `version` | `CFBundleVersion` and `CFBundleShortVersionString` | `0.0.0` |

The name can't contain `/` or `:`. The id may only use letters, digits, `.` and `-`. The build stops with an error otherwise.

## Deep links (URL schemes)

Declare the schemes the app handles in the same object, and the build writes them into `Info.plist` as `CFBundleURLTypes`:

```json
{ "gpuijs": { "protocols": ["myapp"] } }
```

With that declaration, LaunchServices routes `myapp://…` clicks to the app: a running app hears `open-url` at once, and a cold click launches the app and delivers the URL to its first `open-url` listener (see [Deep links](api.html#deep-links-app-setasdefaultprotocolclient-and-open-url)). Each entry must be a valid scheme (letters, digits, `+`, `-`, `.`); the build errors otherwise. `app.setAsDefaultProtocolClient(scheme)` at runtime additionally makes the installed bundle the *default* handler for a scheme; the declaration above is what makes the app a candidate in the first place.

To add schemes by hand instead, put a `CFBundleURLTypes` array in `Contents/Info.plist` after building and re-sign the bundle.

The window's size, minimum size and title bar style come from `new Window(...)` in your code, as in development.

## Windows

The validated target is Windows 10 (22H2) and Windows 11 on x64 with Direct3D 11. Windows ARM64 host packages are defined for `@gpuijs/win32-arm64`, but their portable-app and runtime validation still require Windows ARM64 hardware or a suitable runner. Use a matching Bun build and keep optional dependencies enabled so the package manager installs `@gpuijs/win32-x64` or `@gpuijs/win32-arm64` with `@gpuijs/core`. Until matching releases are published, build from the checkout.

`bunx gpuijs build .` produces a portable directory. Start `bin/<Name>.exe` or the top-level `<Name>.cmd` launcher. Ship that directory intact, including `Resources/app.exe`, `gpuijs.json`, compiled CSS and any native modules and public files. The build provides no installer, signing or protocol registration. Windows stores app data in `%APPDATA%\<id>`, cached files in `%LOCALAPPDATA%\<id>` and sidecar output in `%LOCALAPPDATA%\<id>\Logs\<Name>.log`.

### Build and verify the Windows package

Use PowerShell 7 in a checkout with x64 Bun, npm, stable Rust for `x86_64-pc-windows-msvc`, Visual Studio C++ Build Tools and a Windows SDK. For a release build, set `GPUI_FXC_PATH` to the SDK's x64 `fxc.exe` if it is outside the search path. ARM64 cross-builds additionally need the MSVC ARM64 component, LLVM `clang` on `PATH`, and the `aarch64-pc-windows-msvc` Rust target.

```powershell
bun install --frozen-lockfile
cargo test --locked --release
cargo build --locked --release --bin gpuijs
./scripts/pack-windows.ps1
```

The Windows x64 CI job also cross-builds and packs the ARM64 host artifact. The packer writes the npm tarballs to `target/windows-pack`. When Bun matches the target architecture, it installs the tarballs in a temporary Vue app, builds the portable app, checks the bundled executables, and prints the app directory. With `-VerifyPortable`, it launches the app and checks text input, a button click, and native frame capture. The Windows platform tarballs are the release artifacts. Publish them at the version named in the core optional dependencies before releasing core.

For the ARM64 host package, initialize the x64-to-ARM64 MSVC environment, put LLVM `clang` first on `PATH`, build the target, then run the packer in ARM64 mode:

```powershell
./scripts/build-windows-arm64.cmd
./scripts/pack-windows.ps1 -Arch arm64
```

On Windows ARM64 with native ARM64 Bun, the Windows SDK and MSVC ARM64 tools, build for the ARM64 target and run the portable-app check. CI runs these commands and the native compatibility lab on a Windows ARM64 runner.

```powershell
bun install --frozen-lockfile
cargo build --locked --release --target aarch64-pc-windows-msvc --bin gpuijs
./scripts/pack-windows.ps1 -Arch arm64 -VerifyPortable
```

In an interactive Windows desktop, change into the printed directory and run both launch paths, closing the first window before starting the second.

```powershell
bun node_modules/@gpuijs/core/bin/gpuijs.js dev .
& .\.gpuijs\gpuijs-windows-smoke-windows-x64\bin\gpuijs-windows-smoke.exe
```

For both launches, verify the following.

1. Type into the input, select all with Ctrl+A and replace the text. The echo should follow each edit.
2. Click the counter twice. Its color should change from blue to green and back, and the count should reach two. Clicking beside it should leave the count unchanged. Right-click the counter and choose Reset.
3. Choose File → Open, cancel and check the Canceled result. Press Ctrl+O or use Choose text file, select a text file and check that its path appears.
4. Resize, minimize and restore the window. Verify the controls repaint and still respond. With notifications enabled, click Notify and select the toast to focus the app.

## What's in the Linux package

The Linux platform host package is `@gpuijs/linux-x64`. Keep optional dependencies enabled so the package manager can install the matching host with `@gpuijs/core`. Until matching releases are published, use a [source build](cli.html#install-from-a-pinned-git-revision).

Build on Linux x86_64 with Bun, npm, Rust and the [Linux build libraries](contributing.html). The packer also uses `readelf` from binutils.

```sh
bun install --frozen-lockfile
cargo build --locked --release --bin gpuijs
scripts/pack-linux.sh
```

The packer writes the host and core npm tarballs under `target/linux-pack`. It installs them in a temporary project and builds the Vue demo through the installed CLI. On a Wayland or X11 desktop, run the printed `AppRun` path to start the portable demo. Linux CI runs the packaging checks and exercises the portable demo under Wayland on x64.

```text
My App-linux-x86_64/
├── bin/
│   └── My App            the release host
├── Resources/
│   ├── app               the app compiled into a standalone Bun executable
│   ├── app.css           the compiled stylesheet
│   ├── public/           a copy of the app's public/ directory
│   └── gpuijs.json       { "name", "id" }, read by the host at launch
├── AppRun                double-clickable entry point, execs bin/My App
└── dev.example.myapp.desktop   desktop entry — copy into ~/.local/share/applications to install
```

The directory is portable: it runs from wherever the user puts it (`./AppRun` or `bin/My App`). The desktop entry's `Exec` line points at where the package was built, so rewrite it if the package moves; with `gpuijs.protocols` set it also declares the `x-scheme-handler` MimeTypes, and the runtime registration keeps them updated (see [Deep links](api.html#deep-links-app-setasdefaultprotocolclient-and-open-url)). Distribute it as a tarball (`tar czf MyApp.tgz -C .gpuijs "My App-linux-x86_64"`); there is no AppImage output yet.

`gpuijs build --deb` also writes a Debian package next to the directory (`<name>_<version>_<arch>.deb`): the payload installs into `/usr/lib/<package>`, a launcher into `/usr/bin` and the desktop entry into `/usr/share/applications`, so after `dpkg -i` the app is on the menu and the path (remove it with `dpkg -r`). The package name is the lowercase npm `name` (Debian's rules: lowercase letters, digits, `+`, `-`, `.`), the version and description come from package.json.

## What's in the macOS bundle

```text
My App.app/
└── Contents/
    ├── Info.plist          name, id, version, NSHighResolutionCapable, CFBundleURLTypes when gpuijs.protocols is set
    ├── MacOS/
    │   └── My App          the release host (from @gpuijs/darwin-*)
    └── Resources/
        ├── app             the app compiled into a standalone Bun executable
        ├── app.css         the compiled stylesheet
        ├── public/         a copy of the app's public/ directory
        └── gpuijs.json     { "name", "id" }, read by the host at launch
```

At launch, the host finds `gpuijs.json` next to it, starts `Resources/app` as its JavaScript sidecar, and gives it the paths below. The bundle is built in production mode (`NODE_ENV=production`) and minified. Classes from `index.html`'s `<body>` are compiled into it.

## Where the app keeps things

| What | macOS | Linux |
| --- | --- | --- |
| `localStorage` | `~/Library/Application Support/<id>/localStorage.json` | `$XDG_DATA_HOME/<id>/` (`~/.local/share/<id>/`) |
| Downloaded remote images | `~/Library/Caches/<id>/` | `$XDG_CACHE_HOME/<id>/` (`~/.cache/<id>/`) |
| Output from the host and the app, errors included | `~/Library/Logs/<Name>.log`, replaced each launch | `$XDG_STATE_HOME/<Name>.log` (`~/.local/state/<Name>.log`) |

Apps launched from Finder have no terminal, so `console.log` and uncaught errors go to the log file. Check it first when a packaged app misbehaves:

```sh
tail -f ~/Library/Logs/"My App.log"
```

## Signing (macOS)

`--sign <identity>` signs the app with the **hardened runtime**, which notarization requires, and the entitlements in `js/bin/entitlements.plist`. Those entitlements allow JIT and unsigned executable memory, which Bun's JavaScriptCore needs. The sidecar (`Resources/app`) is signed first, then the bundle that seals it.

List your signing identities with:

```sh
security find-identity -v -p codesigning
```

Use a **Developer ID Application** identity for apps you distribute outside the App Store. An **Apple Development** identity is enough for testing on your own machines.

## Notarizing

Gatekeeper blocks downloaded apps that aren't notarized. Notarize the signed app, then staple the ticket:

```sh
cd examples/my-app/.gpuijs
ditto -c -k --keepParent "My App.app" app.zip
xcrun notarytool submit app.zip --keychain-profile <profile> --wait
xcrun stapler staple "My App.app"
```

Create the keychain profile once with `xcrun notarytool store-credentials`.

## Distributing

Zip the stapled app (`ditto -c -k --keepParent`) or put it on a disk image (`hdiutil create -srcfolder "My App.app" -volname "My App" MyApp.dmg`), then sign and notarize the disk image too if you ship one.

## Not yet supported

- **App icons.** No `.icns` is generated yet. Add one yourself as `Contents/Resources/AppIcon.icns`, add `CFBundleIconFile` to `Info.plist`, and re-sign.
- **Universal binaries.** The host is built for the machine's architecture. For Apple silicon and Intel, build on each, or build the host with `--target` and `lipo`, and point `GPUIJS_HOST` at the result.
- **Auto-update, file associations** and other `Info.plist` keys. Add them by hand after building, and re-sign. (URL schemes are the `gpuijs.protocols` exception above.)

## Build options

| Variable | Effect |
| --- | --- |
| `GPUIJS_HOST` | Package this host binary instead of the installed platform package (or, in a gpuijs checkout, a fresh `cargo build --release`) |
