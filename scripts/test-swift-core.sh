#!/bin/bash
# Tests the app's core layer against the real Rust core, on Linux or a Mac:
# builds velox-ffi as a debug dynamic library, generates its Swift bindings and
# runs `swift test` with the targets that need them.
#
# Usage: scripts/test-swift-core.sh [extra `swift test` arguments]
# VELOX_CARGO_JOBS limits cargo, VELOX_SWIFT_JOBS limits SwiftPM.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TIMEOUT="$(command -v timeout || command -v gtimeout)" || {
    echo "error: 'timeout' not found (brew install coreutils)" >&2
    exit 2
}

export CARGO_INCREMENTAL=0
export CARGO_PROFILE_DEV_DEBUG=line-tables-only
# A Mac build must not pick up a deployment target from the caller.
unset IPHONEOS_DEPLOYMENT_TARGET
if [[ "$(uname -s)" == "Darwin" ]]; then
    export MACOSX_DEPLOYMENT_TARGET=15.0
    EXT=dylib
else
    EXT=so
fi

CARGO_JOBS=()
[[ -z "${VELOX_CARGO_JOBS:-}" ]] || CARGO_JOBS=(-j "$VELOX_CARGO_JOBS")
SWIFT_JOBS=()
[[ -z "${VELOX_SWIFT_JOBS:-}" ]] || SWIFT_JOBS=(--jobs "$VELOX_SWIFT_JOBS")

cd "$ROOT"
"$TIMEOUT" -k 30 2400 cargo build --locked -p velox-ffi --lib ${CARGO_JOBS[@]+"${CARGO_JOBS[@]}"}
LIB_DIR="${CARGO_TARGET_DIR:-$ROOT/target}/debug"
[[ -f "$LIB_DIR/libvelox_ffi.$EXT" ]] || {
    echo "error: $LIB_DIR/libvelox_ffi.$EXT was not built" >&2
    exit 1
}

# Kept apart from apps/apple/Generated, which the Xcode project compiles.
OUT="$ROOT/apps/apple/.core-test"
rm -rf "$OUT/generated"
mkdir -p "$OUT/swift" "$OUT/ffi"
"$TIMEOUT" -k 30 1200 cargo run --locked -p uniffi-bindgen ${CARGO_JOBS[@]+"${CARGO_JOBS[@]}"} \
    -- generate \
    --library "$LIB_DIR/libvelox_ffi.$EXT" --language swift --out-dir "$OUT/generated"
cp "$OUT/generated/velox_ffi.swift" "$OUT/swift/"
cp "$OUT/generated/velox_ffiFFI.h" "$OUT/ffi/"
cat >"$OUT/ffi/module.modulemap" <<'MAP'
module velox_ffiFFI {
    header "velox_ffiFFI.h"
    export *
}
MAP

"$TIMEOUT" -k 30 120 python3 apps/apple/scripts/generate-strings.py
VELOX_CORE_LIB_DIR="$LIB_DIR" "$TIMEOUT" -k 30 1800 swift test --package-path apps/apple \
    --scratch-path "$OUT/build" ${SWIFT_JOBS[@]+"${SWIFT_JOBS[@]}"} "$@"
