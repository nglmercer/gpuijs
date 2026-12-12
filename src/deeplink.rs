//! Deep links: `app.setAsDefaultProtocolClient(scheme)` and the argv URLs a desktop
//! launch arrives with (`js/src/native/native.ts` turns those into `open-url` events).
//!
//! Linux has no runtime registration API: a scheme is claimed by writing a
//! `.desktop` entry whose `MimeType` lists `x-scheme-handler/<scheme>` and making
//! it the default handler with `xdg-mime default`. That entry's `Exec` launches
//! this host binary (plus the dev bundle, in development) with the URL appended,
//! so a click starts a fresh instance whose sidecar sees the URL in its argv.
//! There is no single-instance machinery to forward it to a running instance.
//!
//! A desktop launch does not inherit the environment the CLI launched the app
//! with, so a dev-mode entry must reproduce that launch itself: when the bundle
//! lives in an app's `.gpuijs/` directory and the CLI is locatable, the entry
//! re-runs `gpuijs dev <app-dir>` under an absolute Bun (which re-bundles,
//! recompiles CSS and re-sets every `GPUIJS_*` variable); otherwise it launches
//! the host directly behind `env` assignments capturing the `GPUIJS_*` values
//! the sidecar reads. Bun is named by absolute path whenever it can be located
//! at registration time, never sought through the desktop session's `PATH`.
//! Entry ids carry a hash of the launch
//! command, so two apps sharing a display name (or one app re-registering with
//! a different launch target) never share — and silently overwrite — an entry.
//! Every path written into an entry — the host, the CLI script, the bundle,
//! Bun, and the path-valued `GPUIJS_*` assignments (`GPUIJS_HOST` above all) —
//! is absolutized against the registering process's cwd before it is hashed or
//! written, canonicalized when the file exists, because a desktop launch runs
//! from an unrelated cwd with a different `PATH`. The `env` prefix is likewise
//! the canonical `/usr/bin/env` (or `/bin/env`) when one exists, and
//! re-registration compares launch targets semantically (see
//! `semantic_exec_key`), so an entry written from a terminal whose `PATH`
//! resolved a different `env` still merges instead of being refused.
//!
//! macOS registration/delivery goes through gpui's `register_url_scheme` /
//! `on_open_urls` (see `native::protocol` and `main`); the pure helpers here are
//! platform-independent and tested everywhere.

/// A scheme as handlers register it: lowercase, or `None` when it is not a valid
/// RFC 3986 scheme (`ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )`).
pub fn normalized_scheme(scheme: &str) -> Option<String> {
    let scheme = scheme.trim();
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

/// The scheme of a URL-looking argument (`myapp://open`, `myapp:open`), if it is
/// one. A bundle path is not one: it starts with `/` or has no `:` before any
/// `/`, and `:` is not a scheme character, so the split fails there.
pub fn url_scheme(arg: &str) -> Option<String> {
    let (scheme, rest) = arg.split_once(':')?;
    if rest.is_empty() {
        return None;
    }
    // Windows absolute paths have a one-letter drive before the colon (`C:\app.js` or
    // `C:/app.js`); the drive letter is not a URL scheme.
    if scheme.len() == 1 && (rest.starts_with('/') || rest.starts_with('\\')) {
        return None;
    }
    normalized_scheme(scheme)
}

/// Splits a launch's arguments into the dev bundle (when the first argument is
/// one) and everything to forward to the JS sidecar. A URL first means a
/// packaged app launched by a desktop entry (`Exec=… %u`): no bundle argument,
/// every argument is forwarded.
pub fn split_launch_args(args: &[String]) -> (Option<String>, Vec<String>) {
    match args.first() {
        None => (None, Vec::new()),
        Some(first) if url_scheme(first).is_some() => (None, args.to_vec()),
        Some(first) => (Some(first.clone()), args[1..].to_vec()),
    }
}

/// The `.desktop` file name for an app: its name lowercased to letters, digits,
/// `-` and `.`, or `gpuijs.desktop` when nothing usable remains.
pub fn desktop_id(app_name: &str) -> String {
    let mut id = String::new();
    for c in app_name.chars() {
        let c = if c.is_ascii_alphanumeric() || matches!(c, '-' | '.') {
            c.to_ascii_lowercase()
        } else {
            '-'
        };
        // Collapse runs the substitution creates and keep the name file-safe.
        if c == '-' && (id.is_empty() || id.ends_with('-')) {
            continue;
        }
        id.push(c);
    }
    let id = id.trim_matches(['-', '.']);
    format!("{}.desktop", if id.is_empty() { "gpuijs" } else { id })
}

/// The `.desktop` file name for one launch of an app: the sanitized display
/// name plus a stable hash of the launch key (the canonical launch command).
/// Two apps that share a display name but launch different paths therefore get
/// distinct entries whose schemes cannot merge into one another, while the
/// same app re-registering the same launch target gets the same id and its
/// schemes merge into its own entry as before. The human-readable `Name=`
/// line inside the file is unaffected.
pub fn desktop_entry_id(app_name: &str, launch_key: &str) -> String {
    let base = desktop_id(app_name);
    let stem = base.strip_suffix(".desktop").unwrap_or(&base);
    // FNV-1a, written out: the id must be the same in every build that reads
    // this entry back, which `DefaultHasher` (unspecified across releases)
    // does not promise.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in launch_key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{stem}-{hash:016x}.desktop")
}

/// One `Exec` token, desktop-entry quoted. `%` is a field code there, so it is
/// doubled first; inside quotes `\ " $ \`` are backslash-escaped.
fn exec_token(token: &str) -> String {
    let token = token.replace('%', "%%");
    let safe = !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '+' | '=' | ':' | ',' | '.' | '/' | '-' | '%'));
    if safe {
        return token;
    }
    let mut out = String::from("\"");
    for c in token.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// The `Exec` line launching `executable` with `leading` arguments and the
/// clicked URL (`%u`) last.
pub fn exec_line(executable: &str, leading: &[String]) -> String {
    let mut line = exec_token(executable);
    for arg in leading {
        line.push(' ');
        line.push_str(&exec_token(arg));
    }
    line.push_str(" %u");
    line
}

/// What a desktop entry launches: an executable, its leading arguments, and
/// environment assignments to prefix through `env` — the settings a CLI launch
/// would have put in this process's environment, which a desktop launch does
/// not inherit. With no assignments the `Exec` line is exactly `exec_line`'s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub executable: String,
    pub leading: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl LaunchSpec {
    pub fn new(executable: String, leading: Vec<String>) -> Self {
        LaunchSpec { executable, leading, env: Vec::new() }
    }

    /// The canonical string hashed into the entry id: same launch (env,
    /// executable and arguments) hashes the same, any change hashes differently.
    pub fn key(&self) -> String {
        let mut parts: Vec<String> = self.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        parts.push(self.executable.clone());
        parts.extend(self.leading.iter().cloned());
        parts.join("\u{0}")
    }

    /// The full `Exec` line. `env_bin` runs the assignments when there are any.
    pub fn exec_line(&self, env_bin: &str) -> String {
        if self.env.is_empty() {
            return exec_line(&self.executable, &self.leading);
        }
        let mut line = exec_token(env_bin);
        for (name, value) in &self.env {
            line.push(' ');
            line.push_str(&exec_token(&format!("{name}={value}")));
        }
        line.push(' ');
        line.push_str(&exec_token(&self.executable));
        for arg in &self.leading {
            line.push(' ');
            line.push_str(&exec_token(arg));
        }
        line.push_str(" %u");
        line
    }
}

/// The `GPUIJS_*` variables a direct host launch needs in the sidecar's
/// environment — everything the CLI sets for `dev` (plus `GPUIJS_INDEXEDDB`,
/// which an app may pin) that the host or JS actually reads. Per-launch
/// plumbing the relaunched host sets itself (`GPUIJS_SOCKET`, `GPUIJS_IN`,
/// `GPUIJS_SYNC`, `GPUIJS_EMBEDDED_BUNDLE`) and session-specific pins
/// (`GPUIJS_BENCH_SOCKET`, `GPUIJS_HOST`) are deliberately not captured here.
pub const CAPTURED_ENV_VARS: &[&str] = &[
    "GPUIJS_APP_NAME",
    "GPUIJS_BUN",
    "GPUIJS_BODY_CLASS",
    "GPUIJS_BUNDLE_ID",
    "GPUIJS_CACHE_DIR",
    "GPUIJS_CSS",
    "GPUIJS_DATA_DIR",
    "GPUIJS_INDEXEDDB",
    "GPUIJS_PRODUCTION",
    "GPUIJS_PUBLIC",
    "GPUIJS_WINDOW_SIZE",
    "GPUIJS_PROFILE",
];

/// The variables a CLI-routed relaunch (`gpuijs dev …`, which re-sets the
/// `GPUIJS_*` bundle variables itself) still needs from the original session:
/// which host binary the CLI used, production bundling, and the window size.
pub const CLI_ENV_VARS: &[&str] = &["GPUIJS_HOST", "GPUIJS_PRODUCTION", "GPUIJS_WINDOW_SIZE"];

/// The captured variables whose values are filesystem paths. A desktop launch
/// starts from an unrelated cwd, so each one must be absolutized against the
/// registering process's cwd before it is written into an `Exec` line: a
/// relative `GPUIJS_HOST=target/debug/gpuijs` (the documented checkout form)
/// otherwise names a different (missing) file from the desktop session.
pub const PATH_ENV_VARS: &[&str] = &[
    "GPUIJS_HOST",
    "GPUIJS_BUN",
    "GPUIJS_CSS",
    "GPUIJS_PUBLIC",
    "GPUIJS_DATA_DIR",
    "GPUIJS_CACHE_DIR",
    "GPUIJS_INDEXEDDB",
];

/// Absolutizes the path-valued variables in a captured environment in place
/// (see `PATH_ENV_VARS`); every other value — names, flags, sizes — is left
/// exactly as captured. `GPUIJS_HOST`/`GPUIJS_BUN` are executables, so a bare
/// name is resolved as a command (see `absolutize_executable_path`); the rest
/// are files/directories, so even a bare relative name means the file beside
/// the registering process.
pub fn absolutize_captured_env(env: &mut Vec<(String, String)>, cwd: &std::path::Path, get: &dyn Fn(&str) -> Option<String>) {
    for (name, value) in env.iter_mut() {
        *value = if matches!(name.as_str(), "GPUIJS_HOST" | "GPUIJS_BUN") {
            absolutize_executable_path(cwd, value, get)
        } else if PATH_ENV_VARS.contains(&name.as_str()) {
            absolutize(cwd, value)
        } else {
            value.clone()
        };
    }
}

/// The captured values among `vars` that `get` reports, in list order. Empty
/// values and values containing newlines (which cannot ride an `Exec` line)
/// are skipped, as the JS consumers treat empty as unset.
pub fn captured_env_from(vars: &[&str], get: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    vars.iter()
        .filter_map(|name| {
            let value = get(name).filter(|v| !v.is_empty() && !v.contains(['\n', '\r']))?;
            Some((name.to_string(), value))
        })
        .collect()
}

/// The `CAPTURED_ENV_VARS` present in the current launch (`get` lookups).
pub fn captured_env(get: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    captured_env_from(CAPTURED_ENV_VARS, get)
}

fn upsert_env(env: &mut Vec<(String, String)>, name: &str, value: String) {
    if let Some(pair) = env.iter_mut().find(|(k, _)| k == name) {
        pair.1 = value;
    } else {
        env.push((name.to_string(), value));
    }
}

fn has_env(env: &[(String, String)], name: &str) -> bool {
    env.iter().any(|(k, _)| k == name)
}

/// The app directory of a dev bundle (`<app>/.gpuijs/app.js` → `<app>`), or
/// `None` for a bundle that does not live in a `.gpuijs/` directory.
pub fn dev_appdir(bundle: &str) -> Option<std::path::PathBuf> {
    let dir = std::path::Path::new(bundle).parent()?;
    if !dir.file_name().is_some_and(|n| n == ".gpuijs") {
        return None;
    }
    dir.parent().map(|p| p.to_path_buf())
}

/// Fills in, for a direct host relaunch of a dev bundle, the settings the CLI
/// would have supplied but a host launched without it (or a desktop session)
/// lacks: the app name the JS side reported, an absolute Bun, `public/` beside
/// the app, and the compiled stylesheet beside the bundle when the CLI wrote
/// one. Values already captured from the environment always win.
pub fn synthesized_dev_env(
    bundle: &str,
    app_name: &str,
    env: &mut Vec<(String, String)>,
    css_exists: bool,
    bun: Option<&str>,
) {
    if !has_env(env, "GPUIJS_APP_NAME") && !app_name.is_empty() {
        upsert_env(env, "GPUIJS_APP_NAME", app_name.to_string());
    }
    if !has_env(env, "GPUIJS_BUN")
        && let Some(bun) = bun.filter(|v| !v.is_empty())
    {
        upsert_env(env, "GPUIJS_BUN", bun.to_string());
    }
    if let Some(appdir) = dev_appdir(bundle) {
        if !has_env(env, "GPUIJS_PUBLIC") {
            upsert_env(env, "GPUIJS_PUBLIC", appdir.join("public").to_string_lossy().into_owned());
        }
        if !has_env(env, "GPUIJS_CSS")
            && css_exists
            && let Some(dir) = std::path::Path::new(bundle).parent()
        {
            upsert_env(env, "GPUIJS_CSS", dir.join("app.css").to_string_lossy().into_owned());
        }
    }
}

fn is_executable_file(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// The first `name` that is an executable file in any of `dirs`.
pub fn find_on_path_dirs(name: &str, dirs: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    let mut candidates = vec![name.to_string()];
    #[cfg(windows)]
    if std::path::Path::new(name).extension().is_none() {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        candidates.extend(
            pathext
                .split(';')
                .filter(|ext| !ext.is_empty())
                .map(|ext| format!("{name}{ext}")),
        );
    }
    dirs.iter()
        .flat_map(|d| candidates.iter().map(move |candidate| d.join(candidate)))
        .find(|p| is_executable_file(p))
}

fn path_dirs(get: &dyn Fn(&str) -> Option<String>) -> Vec<std::path::PathBuf> {
    match get("PATH") {
        Some(path) => std::env::split_paths(std::ffi::OsStr::new(&path)).collect(),
        // No PATH to consult: the directories a desktop session starts with.
        #[cfg(unix)]
        None => ["/usr/local/bin", "/usr/bin", "/bin"].iter().map(std::path::PathBuf::from).collect(),
        #[cfg(not(unix))]
        None => Vec::new(),
    }
}

/// Lexically collapses `.`/`..` in `path` (no filesystem access, so it also
/// works for a path that does not exist yet, as a staged entry's may).
fn normalize_path(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => out.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                // Pop a normal component; at the root of an absolute path
                // `..` stays at the root, and in a relative path an
                // unmatched `..` (empty, or after another `..`) is kept.
                match out.components().last() {
                    Some(Component::Normal(_)) => {
                        out.pop();
                    }
                    Some(Component::RootDir) => {}
                    _ => out.push(".."),
                }
            }
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// `path` canonicalized when it exists (symlinks and any remaining `.`/`..`
/// resolved against the real filesystem), else lexically normalized. Callers
/// join relative paths against a base first, so the result is absolute
/// whenever the input was made absolute.
fn canonical_or_normalized(path: &std::path::Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| normalize_path(path))
}

/// Makes a *file* path absolute against `base` (canonicalized when it exists).
/// A bare name is a file beside the registering process here — bundles, CLI
/// scripts and the path-valued `GPUIJS_*` settings are files, not commands —
/// so it is joined too. Executable/command names go through
/// `absolutize_executable_path` instead.
fn absolutize(base: &std::path::Path, path: &str) -> String {
    if path.is_empty() {
        return path.to_string();
    }
    let p = std::path::Path::new(path);
    let joined = if p.is_absolute() { p.to_path_buf() } else { base.join(p) };
    canonical_or_normalized(&joined).to_string_lossy().into_owned()
}

/// Makes an *executable* path absolute against `base` for a desktop entry.
/// A path carrying a `/` is a file path and is absolutized as such. A bare
/// command name is resolved the way the registering process would run it —
/// on its `PATH` (relative `PATH` entries against `base`), then as a file in
/// `base` — and only left bare when neither resolves, so the desktop
/// session's `PATH` remains the fallback of last resort rather than the
/// (different) primary lookup.
pub fn absolutize_executable_path(base: &std::path::Path, path: &str, get: &dyn Fn(&str) -> Option<String>) -> String {
    if path.is_empty() {
        return path.to_string();
    }
    if path.contains('/') || path.contains('\\') {
        return absolutize(base, path);
    }
    if let Some(found) = resolve_on_path(path, get, base) {
        return found;
    }
    let in_base = base.join(path);
    if in_base.is_file() {
        return canonical_or_normalized(&in_base).to_string_lossy().into_owned();
    }
    path.to_string()
}

/// `name` resolved against the `PATH` `get` reports, as an absolute string.
/// Relative `PATH` entries are read against `cwd` (the registering process's
/// cwd), which is what running the name from that process would mean.
pub fn resolve_on_path(name: &str, get: &dyn Fn(&str) -> Option<String>, cwd: &std::path::Path) -> Option<String> {
    let dirs: Vec<std::path::PathBuf> = path_dirs(get)
        .iter()
        .map(|d| if d.is_absolute() { d.clone() } else { cwd.join(d) })
        .collect();
    find_on_path_dirs(name, &dirs).map(|p| canonical_or_normalized(&p).to_string_lossy().into_owned())
}

/// The `env` binary to prefix an entry's `Exec` line with. The canonical
/// `/usr/bin/env` (or `/bin/env`, the same file on merged-`/usr` systems)
/// wins over whatever this session's `PATH` happens to offer, so a terminal
/// launch and a desktop launch write the *same* `Exec` line for the same
/// launch instead of differing only in which `env` they found — the
/// mismatch `plan_registration` used to refuse. `semantic_exec_key` covers
/// entries already written with a session-specific `env`.
pub fn resolve_env_bin(get: &dyn Fn(&str) -> Option<String>, cwd: &std::path::Path) -> String {
    for candidate in ["/usr/bin/env", "/bin/env"] {
        let path = std::path::Path::new(candidate);
        if is_executable_file(path) {
            return canonical_or_normalized(path).to_string_lossy().into_owned();
        }
    }
    resolve_on_path("env", get, cwd).unwrap_or_else(|| "env".to_string())
}

/// The Bun executable to name absolutely in a regenerated launch: the CLI's
/// `GPUIJS_BUN` (already the absolute `process.execPath` in a CLI launch) when
/// it resolves, else a `bun` found on the registering process's `PATH`. This
/// is what keeps a relaunch working when the desktop session's `PATH` has no
/// Bun at all. Every form — absolute, relative-with-slash, bare-on-`PATH`
/// (including via a relative `PATH` entry) — comes back absolute.
pub fn resolve_bun(get: &dyn Fn(&str) -> Option<String>, cwd: &std::path::Path) -> Option<String> {
    if let Some(value) = get("GPUIJS_BUN").filter(|v| !v.is_empty()) {
        let path = std::path::Path::new(&value);
        if path.is_absolute() && is_executable_file(path) {
            return Some(canonical_or_normalized(path).to_string_lossy().into_owned());
        }
        if !path.is_absolute() && value.contains('/') {
            let joined = cwd.join(path);
            if is_executable_file(&joined) {
                return Some(canonical_or_normalized(&joined).to_string_lossy().into_owned());
            }
        }
        if !value.contains('/')
            && let Some(found) = resolve_on_path(&value, get, cwd).or_else(|| {
                let in_cwd = cwd.join(path);
                in_cwd.is_file().then(|| canonical_or_normalized(&in_cwd).to_string_lossy().into_owned())
            })
        {
            return Some(found);
        }
    }
    resolve_on_path("bun", get, cwd)
}

/// Where the `gpuijs` CLI script lives for a relaunch through it: the path the
/// CLI itself exported as `GPUIJS_CLI` when it launched this host, else the
/// well-known spots beside this host binary (a checkout's `js/bin/`, an npm
/// install's sibling `@gpuijs/core`) or in the app's `node_modules`. The
/// returned path is absolute (canonicalized when it exists) in every branch —
/// a relative `GPUIJS_CLI`, or a relative host/`appdir` the well-known spots
/// are joined onto, would name a different file from a desktop launch's cwd.
pub fn resolve_cli(
    get: &dyn Fn(&str) -> Option<String>,
    exe: &std::path::Path,
    appdir: Option<&std::path::Path>,
    cwd: &std::path::Path,
) -> Option<std::path::PathBuf> {
    if let Some(value) = get("GPUIJS_CLI").filter(|v| !v.is_empty()) {
        let candidate = std::path::PathBuf::from(absolutize(cwd, &value));
        if is_executable_file(&candidate) || candidate.is_file() {
            return Some(candidate);
        }
    }
    let exe_dir = exe.parent()?;
    let mut candidates = vec![
        exe_dir.join("../../js/bin/gpuijs.js"),
        exe_dir.join("../core/js/bin/gpuijs.js"),
    ];
    if let Some(appdir) = appdir {
        candidates.push(appdir.join("node_modules/@gpuijs/core/js/bin/gpuijs.js"));
    }
    candidates.into_iter().find_map(|p| {
        let joined = if p.is_absolute() { p } else { cwd.join(p) };
        let normalized = canonical_or_normalized(&joined);
        normalized.is_file().then_some(normalized)
    })
}

/// The `.desktop` entry claiming `schemes` (lowercase) for an app. Newlines in
/// the name are flattened so it cannot inject extra keys.
pub fn desktop_file(app_name: &str, schemes: &[String], exec: &str) -> String {
    let name: String = app_name
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let mime: String = schemes
        .iter()
        .map(|s| format!("x-scheme-handler/{s};"))
        .collect();
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\nTerminal=false\nCategories=Utility;\nMimeType={mime}\n"
    )
}

/// The schemes an existing `.desktop` file already claims, from its `MimeType`
/// line, plus `scheme` when new — registering a second scheme must not drop
/// the first.
pub fn merged_schemes(existing: Option<&str>, scheme: &str) -> Vec<String> {
    let mut schemes: Vec<String> = Vec::new();
    if let Some(content) = existing {
        for line in content.lines() {
            if let Some(mime) = line.strip_prefix("MimeType=") {
                for part in mime.split(';') {
                    if let Some(s) = part.strip_prefix("x-scheme-handler/")
                        && let Some(s) = normalized_scheme(s)
                        && !schemes.contains(&s)
                    {
                        schemes.push(s);
                    }
                }
            }
        }
    }
    if let Some(s) = normalized_scheme(scheme)
        && !schemes.contains(&s)
    {
        schemes.push(s);
    }
    schemes
}

/// The `Exec` line an existing `.desktop` file launches, if it has one.
pub fn existing_exec(content: &str) -> Option<String> {
    content
        .lines()
        .find_map(|line| line.strip_prefix("Exec="))
        .map(|exec| exec.trim().to_string())
        .filter(|exec| !exec.is_empty())
}

/// The tokens of an `Exec` line, unquoted (desktop-entry quoting undone:
/// a quoted token and its unquoted spelling are the same token), or `None`
/// for an unterminated quote.
fn parse_exec_line(exec: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut started = false;
    let mut quoted = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' => quoted = false,
                '\\' => token.push(chars.next()?),
                _ => token.push(c),
            }
        } else if c == '"' {
            quoted = true;
            started = true;
        } else if c.is_whitespace() {
            if started {
                tokens.push(std::mem::take(&mut token));
                started = false;
            }
        } else if c == '\\' {
            token.push(chars.next()?);
            started = true;
        } else {
            token.push(c);
            started = true;
        }
    }
    if quoted {
        return None;
    }
    if started {
        tokens.push(token);
    }
    Some(tokens)
}

fn is_env_token(token: &str) -> bool {
    std::path::Path::new(token).file_name().is_some_and(|name| name == "env")
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else { return false };
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The launch target an `Exec` line names, for comparison across sessions:
/// the token list with a leading `env` *assignment prefix* normalized away.
/// `env` is the same program however a session's `PATH` resolved it (`env`,
/// `/bin/env`, `/usr/local/bin/env` …), and `resolve_env_bin` now picks one
/// canonical `env` for new entries; entries written before that (or from a
/// session with a different `PATH`) differ only in that token, not in what
/// they launch. Only the assignment-prefix role is normalized — every
/// generated entry uses `env` solely to carry assignments, and an `env`
/// with none following compares literally. Everything after the prefix —
/// the `NAME=value` assignments in their given order, the executable, its
/// arguments and the trailing `%u` — is preserved verbatim, so a genuinely
/// different target still differs. An unparseable line compares as itself.
pub fn semantic_exec_key(exec: &str) -> String {
    let Some(tokens) = parse_exec_line(exec) else { return exec.to_string() };
    let mut parts: Vec<String> = Vec::new();
    let mut rest: &[String] = &tokens;
    if tokens.len() > 1 && is_env_token(&tokens[0]) {
        let mut idx = 1;
        while idx < tokens.len() && is_env_assignment(&tokens[idx]) {
            idx += 1;
        }
        if idx > 1 {
            parts.push("env".to_string());
            parts.extend(tokens[1..idx].iter().cloned());
            rest = &tokens[idx..];
        }
    }
    parts.extend(rest.iter().cloned());
    parts.join("\u{0}")
}

/// The existing launch command when writing `new_exec` over `existing` would
/// silently change what the schemes it already claims launch with. Compared
/// semantically (`semantic_exec_key`): a difference only in how `env` was
/// resolved is the same launch, not a conflict.
pub fn exec_conflict(existing: &str, new_exec: &str) -> Option<String> {
    match existing_exec(existing) {
        Some(old) if semantic_exec_key(&old) != semantic_exec_key(new_exec) => Some(old),
        _ => None,
    }
}

/// Plans one registration against the entry file already on disk (if any):
/// the merged scheme list and the file content to write. Re-registering the
/// same launch target is idempotent — schemes merge as before. A conflicting
/// launch command for the same entry is an error rather than a silent
/// overwrite, so schemes registered earlier keep launching what they claimed.
/// (With launch-hashed entry ids a different launch normally lands in a
/// different file; this guards a hand-edited entry, a hash collision, and any
/// entry left under this id by other means.)
pub fn plan_registration(
    existing: Option<&str>,
    scheme: &str,
    app_name: &str,
    exec: &str,
) -> Result<(Vec<String>, String), String> {
    let scheme = normalized_scheme(scheme).ok_or_else(|| format!("invalid protocol scheme: {scheme:?}"))?;
    if let Some(existing) = existing
        && let Some(old) = exec_conflict(existing, exec)
    {
        return Err(format!(
            "desktop entry already launches {old:?}; refusing to replace it with {exec:?} \
             (remove the existing entry or register the conflicting launch under its own entry)"
        ));
    }
    let schemes = merged_schemes(existing, &scheme);
    Ok((schemes.clone(), desktop_file(app_name, &schemes, exec)))
}

/// What a protocol launch starts. Electron's override is honored exactly (the
/// caller chose a launch target; nothing of this host's is injected). Otherwise
/// a dev bundle re-runs the CLI when it can be located with an absolute Bun —
/// the CLI rebuilds the bundle and stylesheet and re-sets the bundle variables
/// itself, so the relaunch matches a CLI launch even though the desktop session
/// lacks that environment and may lack Bun on its PATH. Without a locatable CLI
/// the host launches the bundle directly behind the captured GPUIJS_*
/// assignments (plus the few the CLI would have synthesized). A packaged launch
/// (no bundle) needs neither: `packaged` in main.rs sets the sidecar's
/// environment itself.
fn registration_launch_spec(
    app_name: &str,
    path: Option<&str>,
    args: &[&str],
) -> Result<LaunchSpec, String> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let get_env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let extra_args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    Ok(match path {
        // The override's executable is absolutized like every other path in
        // the registration (a relative override otherwise breaks from the
        // desktop session's cwd); its arguments are the caller's and stay as given.
        Some(p) => LaunchSpec::new(absolutize_executable_path(&cwd, p, &get_env), extra_args),
        None => {
            let exe_path = std::env::current_exe()
                .map_err(|e| format!("locating this app's executable: {e}"))?;
            let exe = canonical_or_normalized(&exe_path)
                .to_string_lossy()
                .into_owned();
            let argv: Vec<String> = std::env::args().skip(1).collect();
            let bundle = split_launch_args(&argv).0.map(|b| absolutize(&cwd, &b));
            match bundle {
                Some(bundle) => {
                    let appdir = dev_appdir(&bundle);
                    let bun = resolve_bun(&get_env, &cwd);
                    let cli = resolve_cli(&get_env, &exe_path, appdir.as_deref(), &cwd);
                    if let (Some(appdir), Some(cli), Some(bun)) = (&appdir, &cli, &bun) {
                        // resolve_* already absolutize, but every path that
                        // reaches the registration is absolutized here at the
                        // point of use too, so no branch can leak a relative
                        // path into the launch command.
                        let mut leading = vec![
                            absolutize(&cwd, &cli.to_string_lossy()),
                            "dev".to_string(),
                            absolutize(&cwd, &appdir.to_string_lossy()),
                            "--".to_string(),
                        ];
                        leading.extend(extra_args);
                        let mut env = captured_env_from(CLI_ENV_VARS, &get_env);
                        absolutize_captured_env(&mut env, &cwd, &get_env);
                        LaunchSpec {
                            executable: absolutize_executable_path(&cwd, bun, &get_env),
                            leading,
                            env,
                        }
                    } else {
                        let mut env = captured_env(&get_env);
                        let css_exists = std::path::Path::new(&bundle)
                            .parent()
                            .map(|d| d.join("app.css"))
                            .is_some_and(|p| p.is_file());
                        synthesized_dev_env(
                            &bundle,
                            app_name,
                            &mut env,
                            css_exists,
                            bun.as_deref(),
                        );
                        absolutize_captured_env(&mut env, &cwd, &get_env);
                        let mut leading = vec![bundle];
                        leading.extend(extra_args);
                        LaunchSpec {
                            executable: exe,
                            leading,
                            env,
                        }
                    }
                }
                None => LaunchSpec::new(exe, extra_args),
            }
        }
    })
}

/// `CreateProcess` and PowerShell do not accept Win32 paths in the `\\?\`
/// verbatim form that Rust's `canonicalize` returns. Registry commands need the
/// ordinary spelling; UNC verbatim paths collapse to their normal UNC form.
fn windows_shell_path(path: &str) -> std::borrow::Cow<'_, str> {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        std::borrow::Cow::Owned(format!(r"\\{rest}"))
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        std::borrow::Cow::Borrowed(rest)
    } else {
        std::borrow::Cow::Borrowed(path)
    }
}

/// One token in a Windows command line, quoted as `CommandLineToArgvW` reads it.
fn windows_command_token(token: &str) -> String {
    let token = windows_shell_path(token);
    let token = token.as_ref();
    if !token.is_empty() && token.chars().all(|c| !c.is_whitespace() && c != '"') {
        return token.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in token.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                out.push(c);
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

/// `executable` and `leading` as one Windows command line. Callers append the
/// protocol placeholder (`"%1"`) themselves: it is shell syntax, not an argument
/// already in hand.
pub fn windows_command_line(executable: &str, leading: &[String]) -> String {
    std::iter::once(executable)
        .chain(leading.iter().map(String::as_str))
        .map(windows_command_token)
        .collect::<Vec<_>>()
        .join(" ")
}

/// A PowerShell single-quoted string literal.
fn powershell_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// The per-launch PowerShell script behind a Windows protocol registration.
/// Environment assignments cannot ride a registry command directly, so they are
/// materialized here; the clicked URL arrives as the script's first argument.
/// Keeping the launch target in script arguments (not string interpolation)
/// preserves it as exactly one argv entry however the URL is spelled.
pub fn windows_launcher_script(spec: &LaunchSpec) -> String {
    let mut script = String::from("\u{feff}param([string]$url = '')\n");
    for (name, value) in &spec.env {
        script.push_str(&format!("$env:{name} = {}\n", powershell_string(value)));
    }
    script.push_str("& ");
    script.push_str(&powershell_string(&windows_shell_path(&spec.executable)));
    for arg in &spec.leading {
        script.push(' ');
        script.push_str(&powershell_string(&windows_shell_path(arg)));
    }
    script.push_str(" $url\nexit $LASTEXITCODE\n");
    script
}

/// The PowerShell executable used for a scripted protocol launch.
#[cfg(target_os = "windows")]
fn powershell_exe() -> String {
    let exe = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if exe.is_file() {
        exe.to_string_lossy().into_owned()
    } else {
        "powershell.exe".to_string()
    }
}

/// The hashed launcher filename for one Windows protocol launch target.
pub fn windows_launcher_filename(app_name: &str, launch_key: &str) -> String {
    let id = desktop_entry_id(app_name, launch_key);
    format!("{}.ps1", id.strip_suffix(".desktop").unwrap_or(&id))
}


/// Registers `scheme` for this app on Linux: writes (or extends) the app's
/// `.desktop` entry under the user's applications directory, makes it the
/// default `x-scheme-handler/<scheme>` handler with `xdg-mime`, and refreshes
/// the desktop database where that tool exists. `path`/`args` are Electron's
/// optional executable override: the executable is absolutized against this
/// process's cwd (like every path in the entry), the arguments are launched
/// exactly as given; without them a
/// dev launch re-runs the CLI (`gpuijs dev <app-dir>`) when it is locatable,
/// else launches this host with the dev bundle behind the captured
/// `GPUIJS_*` environment — and a packaged launch (no bundle) launches this
/// host, which sets its own environment. The URL is appended last (`%u`).
///
/// Other platforms are handled by the caller (macOS goes through gpui); this
/// answers an error there rather than writing anything.
pub fn register(scheme: &str, app_name: &str, path: Option<&str>, args: &[&str]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        register_linux(scheme, app_name, path, args)
    }
    #[cfg(target_os = "windows")]
    {
        register_windows(scheme, app_name, path, args)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (scheme, app_name, path, args);
        Err("protocol registration is not supported on this platform".into())
    }
}

#[cfg(target_os = "linux")]
fn register_linux(scheme: &str, app_name: &str, path: Option<&str>, args: &[&str]) -> Result<(), String> {
    let scheme = normalized_scheme(scheme).ok_or_else(|| format!("invalid protocol scheme: {scheme:?}"))?;

    let spec = registration_launch_spec(app_name, path, args)?;
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let get_env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    // One canonical `env` whatever the launching session's `PATH` offered;
    // entries written with a different `env` token still merge semantically
    // in `plan_registration` (see `semantic_exec_key`).
    let env_bin = resolve_env_bin(&get_env, &cwd);
    let exec = spec.exec_line(&env_bin);

    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty() && std::path::Path::new(v).is_absolute())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")))
        .ok_or("neither XDG_DATA_HOME nor HOME is set")?;
    let applications = data_home.join("applications");
    std::fs::create_dir_all(&applications).map_err(|e| format!("creating {}: {e}", applications.display()))?;

    // Keyed by this launch command: another app with the same display name —
    // or this app re-registering from a different path — gets its own entry.
    let id = desktop_entry_id(app_name, &spec.key());
    let file = applications.join(&id);
    let existing = std::fs::read_to_string(&file).ok();
    let (_schemes, content) = plan_registration(existing.as_deref(), &scheme, app_name, &exec)?;
    // Written aside and renamed: a handler lookup mid-write must not see half a file.
    let staging = applications.join(format!(".{id}.staging-{}", std::process::id()));
    std::fs::write(&staging, &content).map_err(|e| format!("writing {}: {e}", staging.display()))?;
    std::fs::rename(&staging, &file).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("installing {}: {e}", file.display())
    })?;

    let mime = format!("x-scheme-handler/{scheme}");
    let looked_up = std::process::Command::new("xdg-mime")
        .args(["default", &id, &mime])
        .output()
        .map_err(|e| format!("running xdg-mime: {e}"))?;
    if !looked_up.status.success() {
        return Err(format!(
            "xdg-mime default {id} {mime} failed: {}",
            String::from_utf8_lossy(&looked_up.stderr).trim()
        ));
    }
    // Best effort: the entry and mimeapps.list are already in place, and not
    // every system ships update-desktop-database.
    match std::process::Command::new("update-desktop-database")
        .arg(&applications)
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(status) => eprintln!("[gpuijs] update-desktop-database exited with {status}"),
        Err(e) => eprintln!("[gpuijs] update-desktop-database: {e}"),
    }
    Ok(())
}

/// Registers `scheme` under `HKCU\Software\Classes\<scheme>`. The open command
/// launches a fresh instance with the clicked URL as its final argv entry; as
/// on Linux, there is no single-instance forwarding. A launch with captured
/// environment uses a per-target PowerShell launcher under the user's local
/// application data, because registry commands cannot carry environment
/// assignments directly. A launch without captured environment is registered
/// as its direct command line.
#[cfg(target_os = "windows")]
fn register_windows(
    scheme: &str,
    app_name: &str,
    path: Option<&str>,
    args: &[&str],
) -> Result<(), String> {
    let scheme =
        normalized_scheme(scheme).ok_or_else(|| format!("invalid protocol scheme: {scheme:?}"))?;
    let spec = registration_launch_spec(app_name, path, args)?;
    let command = if spec.env.is_empty() {
        format!(
            "{} \"%1\"",
            windows_command_line(&spec.executable, &spec.leading)
        )
    } else {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("APPDATA").map(std::path::PathBuf::from))
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|home| std::path::PathBuf::from(home).join(r"AppData\Local"))
            })
            .ok_or("neither LOCALAPPDATA, APPDATA nor USERPROFILE is set")?;
        let launchers = base.join("gpuijs").join("protocols");
        std::fs::create_dir_all(&launchers)
            .map_err(|e| format!("creating {}: {e}", launchers.display()))?;
        let launcher = launchers.join(windows_launcher_filename(app_name, &spec.key()));
        std::fs::write(&launcher, windows_launcher_script(&spec))
            .map_err(|e| format!("writing {}: {e}", launcher.display()))?;
        let launcher = launcher.to_string_lossy().into_owned();
        let leading = vec![
            "-NoProfile".to_string(),
            "-ExecutionPolicy".to_string(),
            "Bypass".to_string(),
            "-File".to_string(),
            launcher,
        ];
        format!(
            "{} \"%1\"",
            windows_command_line(&powershell_exe(), &leading)
        )
    };

    let class = format!(r"Software\Classes\{scheme}");
    let root = windows_registry::CURRENT_USER
        .create(&class)
        .map_err(|e| format!("creating HKCU\\{class}: {e}"))?;
    root.set_string("", format!("URL:{app_name} Protocol"))
        .map_err(|e| format!("writing HKCU\\{class}: {e}"))?;
    root.set_string("URL Protocol", "")
        .map_err(|e| format!("writing HKCU\\{class} URL Protocol: {e}"))?;
    let open = root
        .create(r"shell\open\command")
        .map_err(|e| format!("creating HKCU\\{class}\\shell\\open\\command: {e}"))?;
    open.set_string("", &command)
        .map_err(|e| format!("writing HKCU\\{class}\\shell\\open\\command: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemes_are_validated_and_lowercased() {
        assert_eq!(normalized_scheme("MyApp"), Some("myapp".into()));
        assert_eq!(normalized_scheme("a+b-c.d9"), Some("a+b-c.d9".into()));
        for bad in ["", "1app", "+app", "my app", "my/app", "my:app", "my_app"] {
            assert_eq!(normalized_scheme(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn url_arguments_are_recognized() {
        assert_eq!(url_scheme("gpuijs-test://open/1"), Some("gpuijs-test".into()));
        assert_eq!(url_scheme("MyApp:open"), Some("myapp".into()));
        // Bundle paths and flags are not URLs: no valid scheme before the `:`.
        for not_url in [
            "/home/u/app/.gpuijs/app.js",
            ".gpuijs/app.js",
            "C:\\Users\\app\\.gpuijs\\app.js",
            "C:/Users/app/.gpuijs/app.js",
            "--flag",
            "focused:",
            "",
        ] {
            assert_eq!(url_scheme(not_url), None, "{not_url:?}");
        }
    }

    #[test]
    fn launch_args_split_around_the_bundle() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Dev: bundle first, the clicked URL forwarded after it.
        assert_eq!(
            split_launch_args(&args(&[".gpuijs/app.js", "myapp://x"])),
            (Some(".gpuijs/app.js".into()), args(&["myapp://x"])),
        );
        // Packaged via a desktop entry: the URL is first, and there is no bundle.
        assert_eq!(
            split_launch_args(&args(&["myapp://x"])),
            (None, args(&["myapp://x"])),
        );
        // Plain launches keep working as before.
        assert_eq!(split_launch_args(&args(&[".gpuijs/app.js"])), (Some(".gpuijs/app.js".into()), vec![]));
        assert_eq!(split_launch_args(&[]), (None, vec![]));
    }

    #[test]
    fn desktop_ids_are_file_names() {
        assert_eq!(desktop_id("My App"), "my-app.desktop");
        assert_eq!(desktop_id("com.example.My_App"), "com.example.my-app.desktop");
        assert_eq!(desktop_id("///"), "gpuijs.desktop");
        assert_eq!(desktop_id(""), "gpuijs.desktop");
    }

    #[test]
    fn exec_lines_quote_tokens_and_escape_field_codes() {
        assert_eq!(
            exec_line("/opt/my app/gpuijs", &["/home/u/a b/app.js".into(), "--flag=%s".into()]),
            "\"/opt/my app/gpuijs\" \"/home/u/a b/app.js\" --flag=%%s %u",
        );
        assert_eq!(
            exec_line("/usr/bin/gpuijs", &["\"quoted\"".to_string(), "$HOME".into(), "a`b".into(), "".into()]),
            "/usr/bin/gpuijs \"\\\"quoted\\\"\" \"\\$HOME\" \"a\\`b\" \"\" %u",
        );
        assert_eq!(exec_line("/usr/bin/gpuijs", &[]), "/usr/bin/gpuijs %u");
    }

    #[test]
    fn windows_command_lines_quote_arguments_for_commandlineargvw() {
        assert_eq!(
            windows_command_line(
                r"C:\Program Files\gpuijs\gpuijs.exe",
                &[r"C:\app with space\.gpuijs\app.js".into(), "--flag".into()],
            ),
            r#""C:\Program Files\gpuijs\gpuijs.exe" "C:\app with space\.gpuijs\app.js" --flag"#,
        );
        assert_eq!(
            windows_command_line(
                r"C:\plain\gpuijs.exe",
                &[r#"a"b"#.into(), r"C:\trailing space\".into(), "".into()]
            ),
            r#"C:\plain\gpuijs.exe "a\"b" "C:\trailing space\\" """#,
        );
        assert_eq!(
            windows_command_line(
                r"\\?\C:\tools\bun.exe",
                &[
                    r"\\?\C:\repo\app.js".into(),
                    r"\\?\UNC\server\share\app".into()
                ]
            ),
            r"C:\tools\bun.exe C:\repo\app.js \\server\share\app",
        );
    }

    #[test]
    fn windows_launcher_scripts_carry_environment_and_quote_power_shell_strings() {
        let spec = LaunchSpec {
            executable: r"C:\Program Files\bun\bun.exe".into(),
            leading: vec![
                r"C:\repo\it's\gpuijs.js".into(),
                "dev".into(),
                r"C:\app with space".into(),
                "--".into(),
            ],
            env: vec![(
                "GPUIJS_HOST".into(),
                r"C:\repo\target\debug\gpuijs.exe".into(),
            )],
        };
        let script = windows_launcher_script(&spec);
        assert!(script.starts_with('\u{feff}'), "{script:?}");
        assert!(
            script.contains("$env:GPUIJS_HOST = 'C:\\repo\\target\\debug\\gpuijs.exe'"),
            "{script}"
        );
        assert!(script.contains("& 'C:\\Program Files\\bun\\bun.exe' 'C:\\repo\\it''s\\gpuijs.js' 'dev' 'C:\\app with space' '--' $url"), "{script}");
        assert!(script.ends_with("exit $LASTEXITCODE\n"), "{script}");
        assert!(windows_launcher_filename("My App", &spec.key()).ends_with(".ps1"));
    }

    #[test]
    fn desktop_files_claim_schemes_and_keep_the_name_on_one_line() {
        let file = desktop_file("Fixture", &["myapp".into()], "/usr/bin/gpuijs %u");
        assert!(file.contains("MimeType=x-scheme-handler/myapp;"), "{file}");
        assert!(file.contains("Exec=/usr/bin/gpuijs %u"), "{file}");
        let injected = desktop_file("Evil\nName=x", &["myapp".into()], "x %u");
        assert_eq!(injected.lines().filter(|l| l.starts_with("Name=")).count(), 1);
    }

    #[test]
    fn a_second_scheme_extends_the_first_rather_than_replacing_it() {
        let existing = desktop_file("Fixture", &["one".into()], "x %u");
        assert_eq!(merged_schemes(Some(&existing), "two"), ["one", "two"]);
        assert_eq!(merged_schemes(Some(&existing), "ONE"), ["one"]);
        assert_eq!(merged_schemes(None, "Two"), ["two"]);
        assert_eq!(merged_schemes(Some(&existing), "bad scheme"), ["one"]);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn relative_file_paths_become_absolute_including_bare_names() {
        // Regression: a file path written into a desktop entry as-is (the
        // bundle, a bare `app.js`, `GPUIJS_HOST=target/debug/gpuijs`) cannot
        // be found from the unrelated cwd a desktop launch starts in.
        let base = std::path::Path::new("/home/u/app");
        assert_eq!(absolutize(base, ".gpuijs/app.js"), "/home/u/app/.gpuijs/app.js");
        assert_eq!(absolutize(base, "/abs/app.js"), "/abs/app.js");
        assert_eq!(absolutize(base, "gpuijs"), "/home/u/app/gpuijs");
        assert_eq!(absolutize(base, "../shared/app.js"), "/home/u/shared/app.js");
        assert_eq!(absolutize(base, "./a/./b/../app.js"), "/home/u/app/a/app.js");
        assert_eq!(absolutize(base, "/abs/./app.js"), "/abs/app.js");
        assert_eq!(absolutize(base, ""), "");
        // Lexical normalization itself: unmatched `..` in a relative path is
        // kept, `..` at an absolute root stays at the root.
        assert_eq!(normalize_path(std::path::Path::new("../../x")), std::path::PathBuf::from("../../x"));
        assert_eq!(normalize_path(std::path::Path::new("/../x")), std::path::PathBuf::from("/x"));
        assert_eq!(normalize_path(std::path::Path::new("rel/base/../../x")), std::path::PathBuf::from("x"));
    }

    #[test]
    fn same_name_apps_with_different_launches_get_distinct_entries() {
        // Two apps sharing the display name but launching different paths.
        let one = LaunchSpec::new("/home/a/app/gpuijs".into(), vec!["/home/a/app/.gpuijs/app.js".into()]);
        let two = LaunchSpec::new("/home/b/app/gpuijs".into(), vec!["/home/b/app/.gpuijs/app.js".into()]);
        let id_one = desktop_entry_id("My App", &one.key());
        let id_two = desktop_entry_id("My App", &two.key());
        assert_ne!(id_one, id_two);
        assert!(id_one.starts_with("my-app-") && id_one.ends_with(".desktop"), "{id_one}");
        assert!(id_two.starts_with("my-app-") && id_two.ends_with(".desktop"), "{id_two}");
        // The same app re-registering the same launch is stable (idempotent),
        // and each entry still carries the human-readable name.
        assert_eq!(desktop_entry_id("My App", &one.key()), id_one);
        assert_ne!(desktop_entry_id("My App", &LaunchSpec::new(one.executable.clone(), vec![]).key()), id_one);
        let file = desktop_file("My App", &["myapp".into()], &one.exec_line("env"));
        assert!(file.contains("Name=My App\n"), "{file}");
        assert!(file.contains("Exec=/home/a/app/gpuijs /home/a/app/.gpuijs/app.js %u"), "{file}");
    }

    #[test]
    fn reregistering_the_same_launch_merges_schemes_and_a_conflicting_launch_is_refused() {
        let exec = "/opt/fixture/gpuijs /opt/fixture/.gpuijs/app.js %u";
        let (schemes, content) = plan_registration(None, "one", "Fixture", exec).unwrap();
        assert_eq!(schemes, ["one"]);
        // Same app, same launch target: idempotent, the second scheme merges in.
        let (schemes, merged) = plan_registration(Some(&content), "two", "Fixture", exec).unwrap();
        assert_eq!(schemes, ["one", "two"]);
        assert!(merged.contains("MimeType=x-scheme-handler/one;x-scheme-handler/two;"), "{merged}");
        assert_eq!(plan_registration(Some(&merged), "one", "Fixture", exec).unwrap().0, ["one", "two"]);
        // A different launch command for the same entry must not silently
        // clobber what the earlier schemes launch with.
        let err = plan_registration(Some(&merged), "three", "Fixture", "/opt/other/gpuijs %u").unwrap_err();
        assert!(err.contains("refusing to replace"), "{err}");
        assert!(err.contains("/opt/fixture/gpuijs"), "{err}");
        assert_eq!(exec_conflict(&merged, "/opt/other/gpuijs %u"), Some(exec.into()));
        assert_eq!(exec_conflict(&merged, exec), None);
        assert_eq!(existing_exec(&merged), Some(exec.into()));
        assert!(plan_registration(Some(&merged), "bad scheme", "Fixture", exec).is_err());
    }

    #[test]
    fn captured_env_is_the_cli_settings_the_sidecar_reads_and_nothing_per_launch() {
        let get = |name: &str| -> Option<String> {
            Some(
                match name {
                    "GPUIJS_CSS" => "/app/.gpuijs/app.css",
                    "GPUIJS_PUBLIC" => "/app/public",
                    "GPUIJS_APP_NAME" => "Fixture",
                    "GPUIJS_BUN" => "/home/u/.bun/bin/bun",
                    "GPUIJS_BODY_CLASS" => "dark",
                    "GPUIJS_INDEXEDDB" => "/data/indexeddb.sqlite",
                    "GPUIJS_DATA_DIR" => "",
                    "GPUIJS_SOCKET" => "/tmp/stale.sock",
                    "GPUIJS_IN" => "/tmp/stale.in",
                    "GPUIJS_BENCH_SOCKET" => "/tmp/bench.sock",
                    "GPUIJS_HOST" => "/opt/host",
                    _ => return None,
                }
                .to_string(),
            )
        };
        let env = captured_env(&get);
        assert_eq!(
            env,
            [
                ("GPUIJS_APP_NAME".into(), "Fixture".into()),
                ("GPUIJS_BUN".into(), "/home/u/.bun/bin/bun".into()),
                ("GPUIJS_BODY_CLASS".into(), "dark".into()),
                ("GPUIJS_CSS".into(), "/app/.gpuijs/app.css".into()),
                ("GPUIJS_INDEXEDDB".into(), "/data/indexeddb.sqlite".into()),
                ("GPUIJS_PUBLIC".into(), "/app/public".into()),
            ]
        );
        // The CLI-routed relaunch carries only the session choices the CLI
        // itself does not re-derive.
        assert_eq!(
            captured_env_from(CLI_ENV_VARS, &get),
            [("GPUIJS_HOST".into(), "/opt/host".into())]
        );
        // A value with a newline cannot ride an Exec line and is dropped.
        let newline = |_: &str| Some("a\nb".to_string());
        assert!(captured_env(&newline).is_empty());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn synthesized_dev_env_fills_only_what_the_environment_lacks() {
        let bundle = "/home/u/app/.gpuijs/app.js";
        let mut env = vec![("GPUIJS_CSS".into(), "/elsewhere/app.css".into())];
        synthesized_dev_env(bundle, "Fixture", &mut env, true, Some("/home/u/.bun/bin/bun"));
        // Explicit values win; the rest is what `gpuijs dev` would have set.
        assert!(env.contains(&("GPUIJS_CSS".into(), "/elsewhere/app.css".into())), "{env:?}");
        assert!(env.contains(&("GPUIJS_APP_NAME".into(), "Fixture".into())), "{env:?}");
        assert!(env.contains(&("GPUIJS_BUN".into(), "/home/u/.bun/bin/bun".into())), "{env:?}");
        assert!(env.contains(&("GPUIJS_PUBLIC".into(), "/home/u/app/public".into())), "{env:?}");
        // No compiled stylesheet beside the bundle: no GPUIJS_CSS is invented.
        let mut bare = Vec::new();
        synthesized_dev_env(bundle, "Fixture", &mut bare, false, None);
        assert!(!bare.iter().any(|(k, _)| k == "GPUIJS_CSS"), "{bare:?}");
        // A bundle outside a `.gpuijs/` directory has no app dir to derive from.
        assert_eq!(dev_appdir("/home/u/app/bundle.js"), None);
        assert_eq!(dev_appdir(bundle), Some("/home/u/app".into()));
        assert_eq!(dev_appdir("/home/u/app/.gpuijs/sub/app.js"), None);
    }

    #[test]
    fn exec_lines_carry_env_assignments_before_the_executable() {
        let spec = LaunchSpec {
            executable: "/opt/my app/gpuijs".into(),
            leading: vec!["/home/u/a b/app.js".into()],
            env: vec![
                ("GPUIJS_CSS".into(), "/home/u/app/.gpuijs/app.css".into()),
                ("GPUIJS_PUBLIC".into(), "/home/u/my app/public".into()),
                ("GPUIJS_BUN".into(), "/home/u/.bun/bin/bun".into()),
            ],
        };
        assert_eq!(
            spec.exec_line("/usr/bin/env"),
            "/usr/bin/env GPUIJS_CSS=/home/u/app/.gpuijs/app.css \"GPUIJS_PUBLIC=/home/u/my app/public\" \
             GPUIJS_BUN=/home/u/.bun/bin/bun \"/opt/my app/gpuijs\" \"/home/u/a b/app.js\" %u",
        );
        // No assignments: the plain line, as packaged and override launches use.
        assert_eq!(LaunchSpec::new("/usr/bin/gpuijs".into(), vec![]).exec_line("/usr/bin/env"), "/usr/bin/gpuijs %u");
        // A different captured environment is a different launch (keyed entry).
        let other = LaunchSpec { env: vec![("GPUIJS_CSS".into(), "/other/app.css".into())], ..spec.clone() };
        assert_ne!(desktop_entry_id("Fixture", &other.key()), desktop_entry_id("Fixture", &spec.key()));
    }

    #[test]
    fn cli_routed_relaunch_goes_through_gpuijs_dev_with_the_url_last() {
        let spec = LaunchSpec {
            executable: "/home/u/.bun/bin/bun".into(),
            leading: vec![
                "/home/u/repo/js/bin/gpuijs.js".into(),
                "dev".into(),
                "/home/u/app".into(),
                "--".into(),
            ],
            env: vec![("GPUIJS_HOST".into(), "/home/u/repo/target/debug/gpuijs".into())],
        };
        assert_eq!(
            spec.exec_line("/usr/bin/env"),
            "/usr/bin/env GPUIJS_HOST=/home/u/repo/target/debug/gpuijs /home/u/.bun/bin/bun \
             /home/u/repo/js/bin/gpuijs.js dev /home/u/app -- %u",
        );
    }

    #[test]
    fn path_lookup_finds_executables_only() {
        let dir = std::env::temp_dir().join(format!("gpuijs-deeplink-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bun = dir.join("bun");
        std::fs::write(&bun, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bun, std::fs::Permissions::from_mode(0o755)).unwrap();
            let plain = dir.join("plain");
            std::fs::write(&plain, "x").unwrap();
            std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(find_on_path_dirs("plain", &[dir.clone()]), None);
        }
        std::fs::create_dir(dir.join("subdir")).unwrap();
        assert_eq!(find_on_path_dirs("bun", &[dir.clone()]), Some(bun.clone()));
        assert_eq!(find_on_path_dirs("subdir", &[dir.clone()]), None);
        assert_eq!(find_on_path_dirs("missing", &[dir.clone()]), None);
        // GPUIJS_BUN as an absolute path wins over PATH; an unresolvable one
        // falls back to a `bun` on PATH rather than pinning a dead path.
        let get = |name: &str| match name {
            "GPUIJS_BUN" => Some("/nonexistent/bun".to_string()),
            "PATH" => Some(dir.to_string_lossy().into_owned()),
            _ => None,
        };
        // Resolved paths come back canonicalized (they exist), so compare
        // against the canonical form rather than the temp-dir spelling.
        assert_eq!(
            resolve_bun(&get, &dir),
            Some(std::fs::canonicalize(&bun).unwrap().to_string_lossy().into_owned())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn relative_host_bun_cli_and_bundle_paths_become_absolute_for_desktop_entries() {
        // Regression (item 1): with the registering process in the app dir, a
        // relative GPUIJS_HOST (and relative bundle/CLI/Bun) used to be
        // written into the entry unchanged, then fail from a desktop cwd.
        let base = std::path::Path::new("/home/u/app");
        let get = |name: &str| match name {
            "PATH" => Some("/usr/bin:/bin".to_string()),
            _ => None,
        };
        // The CLI-routed env: GPUIJS_HOST is the reported bug; the
        // session choices beside it are not paths and must not change.
        let mut cli_env = vec![
            ("GPUIJS_HOST".to_string(), "target/debug/gpuijs".to_string()),
            ("GPUIJS_PRODUCTION".to_string(), "1".to_string()),
            ("GPUIJS_WINDOW_SIZE".to_string(), "800x600".to_string()),
        ];
        absolutize_captured_env(&mut cli_env, base, &get);
        assert_eq!(cli_env[0], ("GPUIJS_HOST".into(), "/home/u/app/target/debug/gpuijs".into()));
        assert_eq!(cli_env[1], ("GPUIJS_PRODUCTION".into(), "1".into()));
        assert_eq!(cli_env[2], ("GPUIJS_WINDOW_SIZE".into(), "800x600".into()));
        // The direct-launch env: every path-valued variable absolutizes,
        // including bare relative names; non-paths are untouched.
        let mut env = vec![
            ("GPUIJS_BUN".into(), ".bun/bin/bun".into()),
            ("GPUIJS_CSS".into(), ".gpuijs/app.css".into()),
            ("GPUIJS_PUBLIC".into(), "public".into()),
            ("GPUIJS_DATA_DIR".into(), "data".into()),
            ("GPUIJS_CACHE_DIR".into(), "../cache".into()),
            ("GPUIJS_INDEXEDDB".into(), "/abs/indexeddb.sqlite".into()),
            ("GPUIJS_APP_NAME".into(), "My App".into()),
            ("GPUIJS_BUNDLE_ID".into(), "com.example.my-app".into()),
            ("GPUIJS_BODY_CLASS".into(), "dark".into()),
        ];
        absolutize_captured_env(&mut env, base, &get);
        assert_eq!(
            env,
            [
                ("GPUIJS_BUN".into(), "/home/u/app/.bun/bin/bun".into()),
                ("GPUIJS_CSS".into(), "/home/u/app/.gpuijs/app.css".into()),
                ("GPUIJS_PUBLIC".into(), "/home/u/app/public".into()),
                ("GPUIJS_DATA_DIR".into(), "/home/u/app/data".into()),
                ("GPUIJS_CACHE_DIR".into(), "/home/u/cache".into()),
                ("GPUIJS_INDEXEDDB".into(), "/abs/indexeddb.sqlite".into()),
                ("GPUIJS_APP_NAME".into(), "My App".into()),
                ("GPUIJS_BUNDLE_ID".into(), "com.example.my-app".into()),
                ("GPUIJS_BODY_CLASS".into(), "dark".into()),
            ]
        );
        // A CLI-routed spec built the way register_linux builds it carries no
        // relative path into its Exec line (executable, CLI, app dir, host).
        let spec = LaunchSpec {
            executable: absolutize_executable_path(base, ".bun/bin/bun", &get),
            leading: vec![
                absolutize(base, "js/bin/gpuijs.js"),
                "dev".into(),
                absolutize(base, "."),
                "--".into(),
            ],
            env: cli_env.clone(),
        };
        let exec = spec.exec_line("/usr/bin/env");
        assert_eq!(
            exec,
            "/usr/bin/env GPUIJS_HOST=/home/u/app/target/debug/gpuijs GPUIJS_PRODUCTION=1 GPUIJS_WINDOW_SIZE=800x600 \
             /home/u/app/.bun/bin/bun /home/u/app/js/bin/gpuijs.js dev /home/u/app -- %u",
            "{exec}"
        );
        assert!(!exec.contains("GPUIJS_HOST=target/"), "{exec}");
        // The bundle itself (direct branch): relative and bare both absolute.
        assert_eq!(absolutize(base, ".gpuijs/app.js"), "/home/u/app/.gpuijs/app.js");
        assert_eq!(absolutize(base, "app.js"), "/home/u/app/app.js");
        // A bare command name stays a command when it resolves on PATH to a
        // real (here: not-under-the-fake-base) executable: host overrides
        // keep PATH semantics, resolved once, absolutely.
        assert_eq!(absolutize_executable_path(base, "env", &get), resolve_on_path("env", &get, base).unwrap());
    }

    #[test]
    fn relative_bun_cli_and_path_entries_resolve_against_the_registering_cwd() {
        // Real files under a temp app dir: resolve_bun/resolve_cli must
        // absolutize (a) a relative-with-slash GPUIJS_BUN, (b) a bare
        // GPUIJS_BUN found via a *relative* PATH entry, and (c) a relative
        // GPUIJS_CLI — all read against the registering cwd, not the test
        // process's cwd.
        let dir = std::env::temp_dir().join(format!("gpuijs-deeplink-relpaths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rebins = dir.join("rebins");
        std::fs::create_dir_all(&rebins).unwrap();
        let bun = rebins.join("bun");
        std::fs::write(&bun, "#!/bin/sh\n").unwrap();
        let cli_rel = std::path::Path::new("js/bin/gpuijs.js");
        let cli = dir.join(cli_rel);
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, "// cli\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bun, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let canonical_bun = std::fs::canonicalize(&bun).unwrap();
        let get_slash = |name: &str| match name {
            "GPUIJS_BUN" => Some("./rebins/bun".to_string()),
            _ => None,
        };
        assert_eq!(resolve_bun(&get_slash, &dir), Some(canonical_bun.to_string_lossy().into_owned()));
        let path = std::env::join_paths([std::path::Path::new("rebins"), std::path::Path::new("/nonexistent")])
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let get_bare_relative_path = |name: &str| match name {
            "GPUIJS_BUN" => Some("bun".to_string()),
            "PATH" => Some(path.clone()),
            _ => None,
        };
        assert_eq!(resolve_bun(&get_bare_relative_path, &dir), Some(canonical_bun.to_string_lossy().into_owned()));
        let get_cli = |name: &str| match name {
            "GPUIJS_CLI" => Some("js/bin/gpuijs.js".to_string()),
            _ => None,
        };
        let resolved_cli = resolve_cli(&get_cli, std::path::Path::new("/nonexistent/gpuijs"), None, &dir).unwrap();
        assert!(resolved_cli.is_absolute(), "{resolved_cli:?}");
        assert_eq!(resolved_cli, std::fs::canonicalize(&cli).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reregistration_differing_only_in_env_resolution_merges_conflicts_do_not() {
        // Regression (item 2): the entry was written from a session whose
        // PATH resolved `env` one way; a desktop-launched app (another PATH)
        // re-registering the same launch must merge, not be refused.
        let target = "/home/u/.bun/bin/bun /home/u/repo/js/bin/gpuijs.js dev /home/u/app -- %u";
        let with_assignments = format!("GPUIJS_HOST=/opt/host GPUIJS_PRODUCTION=1 {target}");
        let existing = desktop_file("Fixture", &["one".into()], &format!("/usr/bin/env {with_assignments}"));
        for env_bin in ["env", "/bin/env", "/usr/local/bin/env", "/home/u/.bun/bin/env"] {
            let exec = format!("{env_bin} {with_assignments}");
            let (schemes, merged) = plan_registration(Some(&existing), "two", "Fixture", &exec)
                .unwrap_or_else(|e| panic!("{env_bin} re-registration refused: {e}"));
            assert_eq!(schemes, ["one", "two"], "{env_bin}");
            assert!(merged.contains("MimeType=x-scheme-handler/one;x-scheme-handler/two;"), "{merged}");
            assert_eq!(exec_conflict(&existing, &exec), None, "{env_bin}");
            assert_eq!(semantic_exec_key(&exec), semantic_exec_key(&existing_exec(&existing).unwrap()), "{env_bin}");
        }
        // Quoting differences are the same tokens, hence the same launch.
        let quoted_existing = desktop_file("Fixture", &["one".into()], "/usr/bin/env \"GPUIJS_PUBLIC=/home/u/my app/public\" /opt/host %u");
        assert_eq!(
            exec_conflict(&quoted_existing, "env \"GPUIJS_PUBLIC=/home/u/my app/public\" /opt/host %u"),
            None
        );
        // Only the assignment-prefix role is normalized: an `env` carrying
        // no assignments (never generated) compares literally.
        let bare_env_existing = desktop_file("Fixture", &["one".into()], "env /opt/host %u");
        assert_eq!(exec_conflict(&bare_env_existing, "/usr/bin/env /opt/host %u"), Some("env /opt/host %u".into()));
        // Genuinely different targets still conflict — each dimension of the
        // semantic target (assignments, executable, arguments) is preserved.
        for conflicting in [
            format!("env GPUIJS_HOST=/other/host GPUIJS_PRODUCTION=1 {target}"), // host value
            format!("env GPUIJS_HOST=/opt/host {target}"),                       // dropped assignment
            "env GPUIJS_HOST=/opt/host GPUIJS_PRODUCTION=1 /usr/bin/bun /home/u/repo/js/bin/gpuijs.js dev /home/u/app -- %u".to_string(), // executable
            "env GPUIJS_HOST=/opt/host GPUIJS_PRODUCTION=1 /home/u/.bun/bin/bun /home/u/repo/js/bin/gpuijs.js dev /home/u/other -- %u".to_string(), // app dir
            "/opt/other/gpuijs %u".to_string(), // no env prefix at all, different launch
        ] {
            let err = plan_registration(Some(&existing), "two", "Fixture", &conflicting).unwrap_err();
            assert!(err.contains("refusing to replace"), "{conflicting}: {err}");
            assert_eq!(exec_conflict(&existing, &conflicting), Some(format!("/usr/bin/env {with_assignments}")));
        }
    }

    #[test]
    fn env_bin_resolution_prefers_the_canonical_env_over_the_session_path() {
        // A session PATH offering its own `env` first must not change the
        // written Exec line when the canonical env exists.
        let dir = std::env::temp_dir().join(format!("gpuijs-deeplink-envbin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake_env = dir.join("env");
        std::fs::write(&fake_env, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_env, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let get = |name: &str| match name {
            "PATH" => Some(dir.to_string_lossy().into_owned()),
            _ => None,
        };
        let resolved = resolve_env_bin(&get, &dir);
        if let Some(canonical) = ["/usr/bin/env", "/bin/env"]
            .into_iter()
            .find_map(|path| std::fs::canonicalize(path).ok())
        {
            assert_eq!(resolved, canonical.to_string_lossy());
            assert_ne!(resolved, fake_env.to_string_lossy().into_owned());
        } else {
            // No canonical env on this platform: fall back to PATH, absolutized.
            assert_eq!(resolved, std::fs::canonicalize(&fake_env).unwrap().to_string_lossy().into_owned());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
