#!/usr/bin/env bash
set -euo pipefail

PROJ=$(cd "$(dirname "$0")" && pwd)
if [ -z "${VICE_HARNESS_ENV:-}" ]; then
  cd "$PROJ"
  exec devenv shell env VICE_HARNESS_ENV=1 bash "$PROJ/headless-check.sh" "$@"
fi

BIN=${BIN:-$PROJ/target/release/vice-donut}
SHOT=${SHOT:-$PROJ/target/headless/vice-donut.png}
STATS=${STATS:-$PROJ/target/headless/last-run.json}
T=${VICE_T:-12}
RUN_SECS=${VICE_RUN_SECS:-15}
GEOMETRY=${XVFB_GEOMETRY:-1600x1000x24}
ICD=${VICE_ICD:-/run/opengl-driver/share/vulkan/icd.d/lvp_icd.x86_64.json}
EGL_VENDOR=${VICE_EGL_VENDOR:-/run/opengl-driver/share/glvnd/egl_vendor.d/50_mesa.json}

for tool in Xvfb import identify xwininfo; do
  command -v "$tool" >/dev/null 2>&1 || { echo "missing capture tool: $tool" >&2; exit 1; }
done
[ -x "$BIN" ] || { echo "missing binary: $BIN (run: devenv shell cargo build --release)" >&2; exit 1; }

mkdir -p "$(dirname "$SHOT")" "$(dirname "$STATS")"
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
unset WAYLAND_DISPLAY
export VICE_T=$T
export VICE_RUN_SECS=$RUN_SECS
export VICE_STATS_PATH=$STATS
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
