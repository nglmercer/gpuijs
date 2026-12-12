#!/bin/sh
# Builds the release host for the platform packages into npm/<platform>-<arch>, then publishes
# those packages and js/ to npm. Bump the version in js/package.json, its optionalDependencies
# and npm/*/package.json together first. `scripts/publish.sh --dry-run` packs without publishing.
#
# macOS builds both darwin architectures on one Mac. Linux x64 must be built on Linux x86_64
# (scripts/pack-linux.sh stages and verifies exactly these artifacts); copy npm/linux-x64/gpuijs
# onto the publishing machine or publish that package there. win32 follows scripts/pack-windows.ps1.
set -e
cd "$(dirname "$0")/.."
if [ "$(uname)" = "Darwin" ]; then
  for arch in arm64:aarch64 x64:x86_64; do
    cargo build --release --target "${arch#*:}-apple-darwin"
    cp "target/${arch#*:}-apple-darwin/release/gpuijs" "npm/darwin-${arch%%:*}/gpuijs"
  done
fi
dirs="js"
for plat in darwin-arm64 darwin-x64 linux-x64 win32-arm64 win32-x64; do
  [ -f "npm/$plat/package.json" ] || continue
  # A package only publishes from a checkout whose binary exists: stale or empty hosts never ship.
  case $plat in win32*) bin=gpuijs.exe ;; *) bin=gpuijs ;; esac
  [ -f "npm/$plat/$bin" ] || continue
  dirs="$dirs npm/$plat"
done
for dir in $dirs; do cp LICENSE "$dir/"; (cd "$dir" && npm publish --access public "$@"); done
