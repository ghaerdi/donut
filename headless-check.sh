#!/usr/bin/env bash
# Render one deterministic frame without a desktop session.
#
# GPUI talks to wgpu, which dlopens Vulkan at runtime. The harness removes both
# sources of ambiguity on this host: lavapipe is the only Vulkan ICD (so the
# NVIDIA device cannot be selected), and Xvfb provides a plain X11 surface with
# no compositor. The app is then captured by its own window id, not the X root,
# and the pixels are checked for variance rather than for file size.
set -euo pipefail
export PATH=/run/current-system/sw/bin:$PATH

PROJ=$(cd "$(dirname "$0")" && pwd)
if [ -z "${VICE_HARNESS_ENV:-}" ]; then
  cd "$PROJ"
  exec nix develop --command env VICE_HARNESS_ENV=1 bash "$PROJ/headless-check.sh" "$@"
fi

BIN=${BIN:-$PROJ/target/release/vice-donut}
SHOT=${SHOT:-$PROJ/docs/vice-donut.png}
STATS=${STATS:-$PROJ/docs/last-run.json}
T=${VICE_T:-12}
RUN_SECS=${VICE_RUN_SECS:-15}
GEOMETRY=${XVFB_GEOMETRY:-1600x1000x24}
ICD=${VICE_ICD:-/run/opengl-driver/share/vulkan/icd.d/lvp_icd.x86_64.json}
EGL_VENDOR=${VICE_EGL_VENDOR:-/run/opengl-driver/share/glvnd/egl_vendor.d/50_mesa.json}

for tool in Xvfb import identify xwininfo; do
  command -v "$tool" >/dev/null 2>&1 || { echo "missing capture tool: $tool" >&2; exit 1; }
done
[ -x "$BIN" ] || { echo "missing binary: $BIN (run: nix develop --command cargo build --release)" >&2; exit 1; }

mkdir -p "$PROJ/docs"
LOG=$(mktemp -d "${TMPDIR:-/tmp}/vice-donut-XXXXXX")
DISP=""
XVFB_PID=""
APP_PID=""
cleanup() {
  [ -n "$APP_PID" ] && kill "$APP_PID" 2>/dev/null || true
  [ -n "$XVFB_PID" ] && kill "$XVFB_PID" 2>/dev/null || true
  rm -rf "$LOG"
}
trap cleanup EXIT INT TERM

# Own the display: a stale Xvfb from another run could have another window on
# it, and the capture would silently grab the wrong one.
for n in $(seq 90 140); do
  if [ ! -e "/tmp/.X11-unix/X$n" ]; then
    DISP=":$n"
    break
  fi
done
[ -n "$DISP" ] || { echo "no free X display in :90-:140" >&2; exit 1; }
DISP_NUM=${DISP#:}

Xvfb "$DISP" -screen 0 "$GEOMETRY" -nolisten tcp > "$LOG/xvfb.log" 2>&1 &
XVFB_PID=$!
for _ in $(seq 100); do
  [ -e "/tmp/.X11-unix/X$DISP_NUM" ] && break
  sleep 0.1
done
[ -e "/tmp/.X11-unix/X$DISP_NUM" ] || { echo "Xvfb did not come up on $DISP" >&2; cat "$LOG/xvfb.log" >&2; exit 1; }

export DISPLAY=$DISP
export VK_ICD_FILENAMES=$ICD
export __EGL_VENDOR_LIBRARY_FILENAMES=$EGL_VENDOR
export LIBGL_ALWAYS_SOFTWARE=1
export GALLIUM_DRIVER=llvmpipe
# GPUI takes Wayland whenever WAYLAND_DISPLAY is set, even if DISPLAY points at
# Xvfb. Unset it or the real compositor gets the window and Xvfb stays blank.
unset WAYLAND_DISPLAY
export VICE_T=$T
export VICE_RUN_SECS=$RUN_SECS
export VICE_STATS_PATH=$STATS
# Capture at native 1280x800 rather than the live pixel budget: the screenshot is
# a documentation artifact and can spend the extra milliseconds.
export VICE_RENDER_SCALE=${VICE_RENDER_SCALE:-1.0}
export RUST_LOG=${RUST_LOG:-wgpu_hal=info,wgpu_core=info,gpui_wgpu=info,info}

PARTIAL="${SHOT%.png}.partial.png"
rm -f "$STATS" "$PARTIAL"
"$BIN" > "$LOG/app.log" 2>&1 &
APP_PID=$!

WID=""
for _ in $(seq 200); do
  WID=$(xwininfo -display "$DISP" -root -tree 2>/dev/null \
    | sed -n 's/^ *\(0x[0-9a-f]*\) "Vice City Donut".*/\1/p' | head -1)
  [ -n "$WID" ] && break
  sleep 0.1
done
if [ -z "$WID" ]; then
  echo "the app never mapped a window on $DISP" >&2
  cat "$LOG/app.log" >&2
  exit 1
fi
for _ in $(seq 200); do
  [ -s "$STATS" ] && break
  sleep 0.1
done
if [ ! -s "$STATS" ]; then
  echo "the app never painted a frame" >&2
  cat "$LOG/app.log" >&2
  exit 1
fi

# The canvas callback writing stats is not the same event as the swapchain
# presenting the frame; lavapipe needs a moment. Retry until variance says the
# pixels are real.
captured=0
for _ in $(seq 80); do
  if import -display "$DISP" -window "$WID" -strip "$PARTIAL" 2> "$LOG/import.log"; then
    raw=$(identify -format '%k %[fx:standard_deviation]' "$PARTIAL" 2>/dev/null || true)
    if [ -n "$raw" ]; then
      read -r colors sd <<< "$raw"
      if awk -v c="$colors" -v s="$sd" 'BEGIN { exit !(c >= 16 && s >= 0.01) }'; then
        captured=1
        break
      fi
    fi
  fi
  kill -0 "$APP_PID" 2>/dev/null || break
  sleep 0.25
done
if [ "$captured" -eq 1 ]; then mv -f "$PARTIAL" "$SHOT"; else rm -f "$PARTIAL"; fi

APP_RC=0
wait "$APP_PID" || APP_RC=$?
APP_PID=""

echo "--- app log ---"
grep -E "vice-donut|Selected GPU|adapter|Vulkan|lavapipe|llvmpipe|error|panic" "$LOG/app.log" | tail -30 || true
echo "--- stats ---"
cat "$STATS" 2>/dev/null || true
echo
if [ -s "$SHOT" ]; then
  raw=$(identify -format '%k %[fx:standard_deviation] %wx%h' "$SHOT")
  echo "screenshot: $SHOT ($(stat -c%s "$SHOT") bytes, $raw)"
fi
[ "$captured" -eq 1 ] || { echo "capture was flat or missing" >&2; exit 1; }
[ "$APP_RC" -eq 0 ] || exit "$APP_RC"
exit 0
