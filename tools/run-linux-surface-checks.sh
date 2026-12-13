#!/usr/bin/env bash
# Run real GPUI presentation assertions without opening a window in the active desktop.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
backend=${GPUIJS_TEST_COMPOSITOR:-auto}
if [[ "$backend" == auto ]]; then
  if command -v kwin_wayland >/dev/null; then backend=kwin; else backend=weston; fi
fi
if [[ "${1:-}" != "--private-session" ]]; then
  if [[ "$backend" == weston ]]; then
    # Weston's headless backend has no wl_seat. Its X11 backend creates a seat
    # from a virtual X server, without opening a window in the active desktop.
    exec xvfb-run --auto-servernum --server-args="-screen 0 1280x960x24" \
      dbus-run-session -- bash "$PWD/tools/run-linux-surface-checks.sh" --private-session "$@"
  fi
  exec dbus-run-session -- bash "$PWD/tools/run-linux-surface-checks.sh" --private-session "$@"
fi
shift
directory=$(mktemp -d "${TMPDIR:-/tmp}/gpuijs-wayland.XXXXXX")
export XDG_RUNTIME_DIR="$directory/wayland" XDG_CONFIG_HOME="$directory/config"
export XDG_CACHE_HOME="$directory/cache" XDG_DATA_HOME="$directory/data"
export XDG_STATE_HOME="$directory/state"
export XDG_SESSION_TYPE=wayland WAYLAND_DISPLAY=gpuijs-surface
export GPUIJS_COMPAT_TIME_SCALE="${GPUIJS_COMPAT_TIME_SCALE:-3}"
export GPUIJS_COMPAT_TIMEOUT_MS="${GPUIJS_COMPAT_TIMEOUT_MS:-90000}"
x_display=${DISPLAY:-}
unset DISPLAY WAYLAND_SOCKET
mkdir -m 700 "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME"
compositor=
cleanup() {
  if [[ -n "$compositor" ]]; then
    kill "$compositor" 2>/dev/null || true
    wait "$compositor" 2>/dev/null || true
  fi
  rm -rf -- "$directory"
}
trap cleanup EXIT
log="$directory/compositor.log"
if [[ "$backend" == kwin ]]; then
  kwin_wayland --virtual --socket "$WAYLAND_DISPLAY" --width 1200 --height 900 \
    --no-lockscreen --no-kactivities --no-global-shortcuts >"$log" 2>&1 &
elif [[ "$backend" == weston ]] && command -v weston >/dev/null; then
  DISPLAY="$x_display" weston --no-config --backend=x11-backend.so --use-pixman --socket="$WAYLAND_DISPLAY" \
    --width=1200 --height=900 --idle-time=0 --log="$log" &
else
  echo "Select KWin or install Weston, Xvfb, and xauth to run native Wayland checks" >&2
  exit 2
fi
compositor=$!
for _ in {1..100}; do
  [[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] && break
  kill -0 "$compositor" 2>/dev/null || break
  sleep .05
done
if [[ ! -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]]; then
  cat "$log" >&2
  exit 1
fi
if [[ "${1:-}" == "--vue" ]]; then
  shift
  bun tools/run-vue-startup.ts "$@"
elif [[ "${1:-}" == "--3d" ]]; then
  shift
  bun examples/webgl-demo/pixi-3d-smoke/tools/run.ts "$@"
else
  if (( $# == 0 )); then set -- --match Surfaces; fi
  bun tools/run-compatibility.ts "$@"
fi
