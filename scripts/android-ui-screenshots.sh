#!/usr/bin/env bash
# Usage: SERIAL=<serial> [SKIP_BUILD=1] [OUT_DIR=...] [JOBS=2] ./scripts/android-ui-screenshots.sh
# Auto-selection only picks a single emulator- device; set SERIAL explicitly for a
# physical device (including a loopback adb device) or multiple emulators.
set -euo pipefail

if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
  sed -n '2,4p' "${BASH_SOURCE[0]}"
  exit 0
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ADB="${ADB:-${ANDROID_HOME:-$HOME/Library/Android/sdk}/platform-tools/adb}"
SERIAL="${SERIAL:-}"
if [ -z "$SERIAL" ]; then
  SERIAL="$(python3 "$ROOT/scripts/android_device_select.py" "$ADB")" || {
    echo "Set SERIAL=<serial> to choose the target device explicitly." >&2
    exit 2
  }
fi
OUT="${OUT_DIR:-${TMPDIR:-/tmp}/velox-android-ui}"
PKG="io.github.veloxmediastudio.velox"
ACT="$PKG/.MainActivity"
adb() { "$ADB" -s "$SERIAL" "$@"; }
if [ "${SKIP_BUILD:-0}" != "1" ]; then
  ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}" \
    python3 "$ROOT/apps/android/build.py" debug --install -s "$SERIAL" --jobs "${JOBS:-2}"
fi
mkdir -p "$OUT"

adb shell settings put system system_locales zh-CN >/dev/null 2>&1 || true
adb shell cmd locale set-app-locales "$PKG" --user 0 --locales zh-CN >/dev/null 2>&1 || true
sleep 1

configure() { # device
  case "$1" in
    phone) adb shell wm size 1080x2340 >/dev/null; adb shell wm density 440 >/dev/null ;;
    pad) adb shell wm size 2388x1668 >/dev/null; adb shell wm density 320 >/dev/null ;;
    port) adb shell wm size 1668x2388 >/dev/null; adb shell wm density 320 >/dev/null ;;
  esac
  sleep 1.2
}

launch() { # screen scenario theme font extra...
  local screen="$1" scenario="$2" theme="$3" font="$4"; shift 4
  adb shell am start --activity-clear-top -W -n "$ACT" --es screen "$screen" --es scenario "$scenario" \
    --es theme "$theme" --ef fontScale "$font" "$@" >/dev/null
  sleep "${SETTLE:-2.0}"
}

snap() { adb exec-out screencap -p > "$OUT/$1.png"; echo "native $1"; }

capture_case() { # filename screen scenario theme font proto_hash
  local name="$1" screen="$2" scenario="$3" theme="$4" font="$5" proto="$6"
  launch "$screen" "$scenario" "$theme" "$font"
  snap "native_${name}"
  if command -v node >/dev/null 2>&1 && [ -x "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" ]; then
    local proto_file="$OUT/proto_${name}.png"
    if [ ! -f "$proto_file" ]; then
      node "$ROOT/scripts/ui-prototype-shot.mjs" "$proto" "$proto_file" >/dev/null
    fi
    python3 "$ROOT/scripts/stitch-ui-shots.py" "$proto_file" "$OUT/native_${name}.png" "$OUT/compare_${name}.png" >/dev/null
  fi
}

for device in phone pad port; do
  configure "$device"
  for theme in dark light; do
    # Movie detail states.
    capture_case "detail_${device}_${theme}" detail default "$theme" 1.0 "detail//${device}/${theme}"
    capture_case "detail_${device}_${theme}_poster" detail poster "$theme" 1.0 "detail/poster/${device}/${theme}"
    capture_case "detail_${device}_${theme}_noart" detail noart "$theme" 1.0 "detail/noart/${device}/${theme}"
    capture_case "detail_${device}_${theme}_voff" detail voff "$theme" 1.0 "detail/voff/${device}/${theme}"
    capture_case "detail_${device}_${theme}_off" detail off "$theme" 1.0 "detail/off/${device}/${theme}"
    capture_case "detail_${device}_${theme}_font200" detail default "$theme" 2.0 "detail//${device}/${theme}"

    # Series states.
    capture_case "series_${device}_${theme}" series default "$theme" 1.0 "series//${device}/${theme}"
    capture_case "series_${device}_${theme}_poster" series poster "$theme" 1.0 "series/poster/${device}/${theme}"
    capture_case "series_${device}_${theme}_noart" series seriesNoart "$theme" 1.0 "series/noart/${device}/${theme}"
    capture_case "series_${device}_${theme}_off" series seriesOff "$theme" 1.0 "series/off/${device}/${theme}"
    capture_case "series_${device}_${theme}_font200" series default "$theme" 2.0 "series//${device}/${theme}"
  done
done

echo "Done: $OUT"
