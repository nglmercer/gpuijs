#!/bin/sh
# Run on Linux x64 after cargo build --release. Pack without publishing,
# then install the tarballs outside the checkout and build a portable Vue demo.
set -eu
cd "$(dirname "$0")/.."
root=$(pwd)
if [ -n "${GPUIJS_HOST:-}" ]; then echo 'Unset GPUIJS_HOST to test package resolution' >&2; exit 1; fi
if [ "$(uname -sm)" != "Linux x86_64" ]; then echo 'Run the package check on Linux x64' >&2; exit 1; fi
arch=x64
machine=x86_64
elf_machine='Advanced Micro Devices X86-64'
if [ "$(bun -p 'process.arch')" != "$arch" ]; then
  echo "Use Linux $arch Bun to verify the package" >&2
  exit 1
fi

host="$root/target/release/gpuijs"
host_dir="npm/linux-$arch"
package_name="@gpuijs/linux-$arch"
[ -x "$host" ] || { echo 'Run cargo build --release first' >&2; exit 1; }
if ! LC_ALL=C readelf -h "$host" | grep -Eq "Machine:[[:space:]]+$elf_machine$"; then
  echo "Expected a Linux $arch ELF host at $host" >&2
  exit 1
fi
bun -e '
  const [name, dir, arch] = process.argv.slice(1);
  const core = await Bun.file("js/package.json").json();
  const host = await Bun.file(dir + "/package.json").json();
  if (host.name !== name || host.os?.[0] !== "linux" || host.cpu?.[0] !== arch ||
      core.optionalDependencies?.[name] !== host.version) {
    throw new Error("Linux host metadata must match its platform and the core optional dependency");
  }
' "$package_name" "$host_dir" "$arch"
install -m 755 "$host" "$host_dir/gpuijs"
cp LICENSE "$host_dir/"
cp LICENSE js/

stage="$root/target/linux-pack"
mkdir -p "$stage"
# Pack with Bun rather than npm: Bun is already a runtime requirement, while WSL can otherwise
# resolve npm to the Windows installation through interop and write tarballs with UNC paths.
host_tgz=gpuijs-linux-host.tgz
core_tgz=gpuijs-core.tgz
(cd "$host_dir" && bun pm pack --quiet --filename "$stage/$host_tgz" >/dev/null)
(cd js && bun pm pack --quiet --filename "$stage/$core_tgz" >/dev/null)

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cp -R examples/vue-demo/src "$scratch/"
bun -e '
  const [scratch, name, core, host] = process.argv.slice(1);
  const manifest = await Bun.file("examples/vue-demo/package.json").json();
  manifest.dependencies["@gpuijs/core"] = "file:" + core;
  manifest.overrides = { [name]: "file:" + host };
  await Bun.write(scratch + "/package.json", JSON.stringify(manifest));
' "$scratch" "$package_name" "$stage/$core_tgz" "$stage/$host_tgz"
cd "$scratch"
bun install
bun node_modules/@gpuijs/core/bin/gpuijs.js build .

portable=".gpuijs/vue-demo-linux-$machine"
if [ ! -x "$portable/AppRun" ] || [ ! -x "$portable/Resources/app" ] ||
   ! cmp -s "$host" "$portable/bin/vue-demo"; then
  echo 'Portable app is missing the compiled sidecar or contains the wrong native host' >&2
  exit 1
fi
mkdir -p "$stage/smoke"
rm -rf "$stage/smoke/${portable##*/}"
mv "$portable" "$stage/smoke/"
echo "Vue smoke app ready at $stage/smoke/${portable##*/}/AppRun"
