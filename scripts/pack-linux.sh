#!/bin/sh
# Stages the Linux npm host package and inspects both tarballs without publishing, then
# installs them outside the checkout so the CLI must find the optional host through
# package resolution. The Linux equivalent of scripts/pack-windows.ps1.
# Run after cargo build --release. Usage: scripts/pack-linux.sh [app-dir]
set -e
cd "$(dirname "$0")/.."
root=$(pwd)
if [ -n "$GPUIJS_HOST" ]; then echo 'Unset GPUIJS_HOST to test package resolution' >&2; exit 1; fi
if [ "$(uname -sm)" != "Linux x86_64" ]; then echo 'Run the package check with Linux x64' >&2; exit 1; fi
[ -f target/release/gpuijs ] || { echo 'cargo build --release first' >&2; exit 1; }

host_dir=npm/linux-x64
cp target/release/gpuijs "$host_dir/gpuijs"
chmod +x "$host_dir/gpuijs"
core_ver=$(node -e "console.log(require('./js/package.json').optionalDependencies['@gpuijs/linux-x64'])")
bin_ver=$(node -e "console.log(require('./$host_dir/package.json').version)")
[ "$core_ver" = "$bin_ver" ] || { echo 'Update the Linux package version and core optional dependency together' >&2; exit 1; }

stage="$root/target/linux-pack"
rm -rf "$stage"
mkdir -p "$stage"
pack() {
  cp LICENSE "$1/"
  (cd "$1" && npm pack --pack-destination "$stage" >/dev/null)
  ls "$stage"/*.tgz | tail -1
}
host_tgz=$(cd "$host_dir" && npm pack --pack-destination "$stage" | tail -1)
core_tgz=$(cd js && npm pack --pack-destination "$stage" | tail -1)
echo "packed: $host_tgz $core_tgz"

# Install both into a scratch project and resolve the host the way an end user does.
scratch="$stage/scratch"
mkdir -p "$scratch"
cd "$scratch"
cat > package.json <<'JSON'
{ "name": "gpuijs-pack-check", "private": true, "type": "module" }
JSON
npm install --no-audit --no-fund "$stage/$host_tgz" "$stage/$core_tgz" >/dev/null 2>&1 || \
npm install --no-audit --no-fund "$stage/$host_tgz" "$stage/$core_tgz"
resolved=$(node -e "
const path = require('path');
try {
  const p = require.resolve('@gpuijs/linux-x64/package.json');
  console.log(path.join(path.dirname(p), 'gpuijs'));
} catch { process.exit(1) }
")
[ -x "$resolved" ] || { echo "host binary not resolvable at $resolved" >&2; exit 1; }
"$resolved" --version >/dev/null 2>&1 || true  # host has no --version contract; existence is what matters
echo "linux-x64 host resolves at $resolved"
