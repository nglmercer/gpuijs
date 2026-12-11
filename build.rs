use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    for path in [
        "bun.lock",
        "package.json",
        "js/package.json",
        "js/build-embedded.ts",
        "js/embedded-entry.ts",
        "js/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=GPUIJS_BUN");

    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory"));
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build directory"))
        .join("embedded-runtime.js");
    let bun = env::var_os("GPUIJS_BUN").unwrap_or_else(|| "bun".into());
    let mut install = Command::new(&bun);
    // A Cargo Git install starts with a source checkout that has no JS dependencies.
    if !root.join("node_modules").is_dir() && !root.join("js/node_modules").is_dir() {
        run_bun(
            install
                .current_dir(&root)
                .args(["install", "--frozen-lockfile", "--ignore-scripts"]),
            "install runtime dependencies",
        );
    }
    run_bun(
        Command::new(&bun)
            .current_dir(&root)
            .arg("js/build-embedded.ts")
            .arg(output),
        "bundle the embedded runtime",
    );
}

fn run_bun(command: &mut Command, task: &str) {
    let status = command.status().unwrap_or_else(|error| {
        panic!("Could not {task}: {error}. Install Bun or set GPUIJS_BUN to its executable.");
    });
    assert!(
        status.success(),
        "Bun could not {task} ({status}). Run `bun install --frozen-lockfile` in the GPUiJS checkout."
    );
}
