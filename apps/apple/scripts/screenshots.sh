#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
IOS="$ROOT/apps/apple"
OUT="/private/tmp/velox-apple-ui-3"
DERIVED="/private/tmp/velox-apple-ui-dd"
BUNDLE="io.github.veloxmediastudio.velox"
CURRENT_UDID=""

cleanup_device() {
  if [ -n "$CURRENT_UDID" ]; then
    timeout -k 3 20 xcrun simctl terminate "$CURRENT_UDID" "$BUNDLE" >/dev/null 2>&1 || true
    timeout -k 3 30 xcrun simctl shutdown "$CURRENT_UDID" >/dev/null 2>&1 || true
    timeout -k 3 30 xcrun simctl delete "$CURRENT_UDID" >/dev/null 2>&1 || true
    CURRENT_UDID=""
  fi
}
trap cleanup_device EXIT

create_device() {
  local name="$1" type="$2" runtime="$3"
  cleanup_device
  CURRENT_UDID=$(timeout 30 xcrun simctl create "$name" "$type" "$runtime")
  timeout 30 xcrun simctl boot "$CURRENT_UDID" >/dev/null
  timeout 180 xcrun simctl bootstatus "$CURRENT_UDID" -b >/dev/null 2>&1
  timeout 20 xcrun simctl status_bar "$CURRENT_UDID" override --time "21:40" --batteryState charged --batteryLevel 100 --wifiBars 3 --cellularBars 4 >/dev/null 2>&1 || true
}

export_attachments() {
  local result="$1" dest="$2"
  rm -rf "$dest"
  mkdir -p "$dest"
  timeout 60 xcrun xcresulttool export attachments --path "$result" --output-path "$dest" >/dev/null
  python3 - "$dest" "$OUT/raw/native" <<'PY'
import json, shutil, sys
from pathlib import Path
src, dest = Path(sys.argv[1]), Path(sys.argv[2])
dest.mkdir(parents=True, exist_ok=True)
manifest = json.loads((src / 'manifest.json').read_text())
for test in manifest:
    for att in test.get('attachments', []):
        name = att.get('suggestedHumanReadableName') or ''
        base = name.split('_0_')[0]
        base = base.rsplit('.', 1)[0] if base.lower().endswith(('.png', '.jpg', '.jpeg')) else base
        if not base:
            continue
        exported = src / att['exportedFileName']
        if exported.is_file() and exported.suffix.lower() in ('.png', '.jpg', '.jpeg'):
            shutil.copy2(exported, dest / f'{base}.png')
PY
}

run_shots() {
  local device="$1" type="$2" runtime="$3" method="$4" result_name="$5"
  local result="$OUT/raw/$result_name.xcresult"
  local ok=0
  for attempt in 1 2 3; do
    echo "Running $method on $device ($runtime), attempt $attempt..."
    create_device "velox-ui-$device" "$type" "$runtime"
    rm -rf "$result"
    if timeout 900 xcodebuild -project "$IOS/Velox.xcodeproj" -scheme Velox -configuration Debug \
      -destination "platform=iOS Simulator,id=$CURRENT_UDID" -derivedDataPath "$DERIVED" \
      -resultBundlePath "$result" -jobs 4 CODE_SIGNING_ALLOWED=NO \
      -only-testing:"VeloxUITests/ScreenshotUITests/$method" test > "$OUT/raw/$result_name.log" 2>&1; then
      ok=1
      break
    fi
    cleanup_device
  done
  if [ "$ok" -ne 1 ]; then
    echo "Failed $method after retries"
    return 1
  fi
  export_attachments "$result" "$OUT/raw/att-$result_name"
  cleanup_device
}

mkdir -p "$OUT/raw/native" "$OUT/raw/prototype" "$DERIVED"

echo "Building Debug app..."
xcodebuild -project "$IOS/Velox.xcodeproj" -scheme Velox -configuration Debug \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath "$DERIVED" -jobs 4 \
  CODE_SIGNING_ALLOWED=NO build > "$OUT/raw/build-ios.log" 2>&1

run_shots phone "com.apple.CoreSimulator.SimDeviceType.iPhone-16" "com.apple.CoreSimulator.SimRuntime.iOS-27-0" "testMobileScreenshots" "shots-phone"
run_shots pad "com.apple.CoreSimulator.SimDeviceType.iPad-Pro-11-inch-M4-16GB" "com.apple.CoreSimulator.SimRuntime.iOS-27-0" "testPadScreenshots" "shots-pad"
run_shots phone18 "com.apple.CoreSimulator.SimDeviceType.iPhone-16" "com.apple.CoreSimulator.SimRuntime.iOS-18-5" "testIOS18PhoneScreenshots" "shots-ios18-phone"
run_shots pad18 "com.apple.CoreSimulator.SimDeviceType.iPad-Pro-11-inch-M4-16GB" "com.apple.CoreSimulator.SimRuntime.iOS-18-5" "testIOS18PadScreenshots" "shots-ios18-pad"
cleanup_device

cp "$OUT/raw/native"/case-*.png "$OUT/" 2>/dev/null || true
cp "$OUT/raw/native"/ios18-*.png "$OUT/" 2>/dev/null || true

echo "Building Debug Mac app and capturing window snapshots..."
xcodebuild -project "$IOS/Velox.xcodeproj" -scheme Velox -configuration Debug \
  -destination 'platform=macOS' -derivedDataPath "$DERIVED" -jobs 4 \
  CODE_SIGNING_ALLOWED=NO build > "$OUT/raw/build-mac.log" 2>&1
MAC_APP="$DERIVED/Build/Products/Debug/Velox.app"
for page in detail series; do
  for size in 1280x800 1280x600 1024x768 900x700 800x600; do
    case_name="default"
    if [ "$page" = "series" ]; then case_name="default"; fi
    timeout 30 open -g -W -n -a "$MAC_APP" --args -uiLang zh-Hans -uiPage "$page" -uiCase "$case_name" \
      -uiAppearance dark -snapshot "$OUT/mac-$page-$size.png" -snapshotSize "$size" || true
  done
done
timeout 30 open -g -W -n -a "$MAC_APP" --args -uiLang zh-Hans -uiPage series -uiCase default \
  -uiAppearance dark -snapshot "$OUT/mac-window.png" -snapshotSize 1280x800 || true

echo "Capturing prototype reference images..."
proto_shot() {
  local file="$1" hash="$2" width="$3" height="$4" scale="$5"
  if [ ! -f "$file" ]; then
    timeout 60 node "$IOS/scripts/prototype-shot.mjs" --output "$file" --hash "$hash" --width "$width" --height "$height" --scale "$scale"
  fi
}
for theme in dark light; do
  for device in phone pad port; do
    case "$device" in
      phone) w=393; h=852; scale=3 ;;
      pad) w=1194; h=834; scale=2 ;;
      port) w=834; h=1194; scale=2 ;;
    esac
    proto_shot "$OUT/raw/prototype/detail-$device-$theme.png" "#detail//$device/$theme" "$w" "$h" "$scale"
    proto_shot "$OUT/raw/prototype/series-$device-$theme.png" "#series//$device/$theme" "$w" "$h" "$scale"
  done
done
proto_shot "$OUT/raw/prototype/quality-phone-dark.png" "#detail/q/phone/dark" 393 852 3
proto_shot "$OUT/raw/prototype/quality-pad-dark.png" "#detail/q/pad/dark" 1194 834 2

python3 - "$OUT" <<'PY'
import sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageOps
out = Path(sys.argv[1])
pairs = []
for page in ['detail', 'series']:
    for device in ['phone', 'pad', 'port']:
        for theme in ['dark', 'light']:
            pairs.append((f'{page}-{device}-{theme}', f'{page}-{device}-{theme}'))
pairs.append(('quality-phone-dark', 'quality-phone-dark'))
pairs.append(('quality-pad-dark', 'quality-pad-dark'))
for name, native_name in pairs:
    proto_path = out / 'raw' / 'prototype' / f'{name}.png'
    native_path = out / 'raw' / 'native' / f'{native_name}.png'
    if not proto_path.exists() or not native_path.exists():
        print('missing', name, proto_path.exists(), native_path.exists())
        continue
    proto = ImageOps.exif_transpose(Image.open(proto_path)).convert('RGB')
    native = ImageOps.exif_transpose(Image.open(native_path)).convert('RGB')
    if native.size != proto.size:
        native = native.resize(proto.size, Image.LANCZOS)
    gap = 16
    header = 36
    canvas = Image.new('RGB', (proto.width + native.width + gap, max(proto.height, native.height) + header), (24, 24, 27))
    canvas.paste(proto, (0, header))
    canvas.paste(native, (proto.width + gap, header))
    draw = ImageDraw.Draw(canvas)
    draw.text((12, 10), 'prototype', fill=(230, 230, 230))
    draw.text((proto.width + gap + 12, 10), 'native', fill=(230, 230, 230))
    canvas.save(out / f'compare-{name}.png')
print('compare images written')
PY

echo "All screenshots written to $OUT"
