#!/bin/sh
# Builds the release host for the platform packages into npm/<platform>-<arch>, then publishes
# those packages and js/ to npm. Bump the version in js/package.json, its optionalDependencies
# and npm/*/package.json together first. `scripts/publish.sh --dry-run` packs without publishing.
#
# macOS builds both darwin architectures on one Mac. Build Linux hosts on matching Linux
# machines with scripts/pack-linux.sh, and Windows hosts with scripts/pack-windows.ps1.
# Copy the staged binaries onto the publishing machine or publish the host packages there.
set -e
cd "$(dirname "$0")/.."
if [ "$(uname)" = "Darwin" ]; then
  for arch in arm64:aarch64 x64:x86_64; do
    cargo build --release --target "${arch#*:}-apple-darwin"
    cp "target/${arch#*:}-apple-darwin/release/gpuijs" "npm/darwin-${arch%%:*}/gpuijs"
  done
fi
dirs=""
for plat in darwin-arm64 darwin-x64 linux-arm64 linux-x64 win32-arm64 win32-x64; do
  [ -f "npm/$plat/package.json" ] || continue
  # A package only publishes from a checkout whose binary exists: stale or empty hosts never ship.
  case $plat in win32*) bin=gpuijs.exe ;; *) bin=gpuijs ;; esac
  [ -f "npm/$plat/$bin" ] || continue
  dirs="$dirs npm/$plat"
done
for dir in $dirs js; do cp LICENSE "$dir/"; (cd "$dir" && npm publish --access public "$@"); done
