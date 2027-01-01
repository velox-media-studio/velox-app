#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EXT="so"
if [[ "$(uname -s)" == "Darwin" ]]; then
    EXT="dylib"
fi

LIB="${CARGO_TARGET_DIR:-${ROOT_DIR}/target}/debug/libvelox_ffi.${EXT}"

# Kotlin uses pure JNI bindings (no JNA); Swift reads metadata from the compiled host library.
cd "${ROOT_DIR}"
rm -rf "${ROOT_DIR}/apps/android/shared/kotlin/uniffi"
cargo run -p uniffi-bindgen --bin uniffi-bindgen-kotlin-jni -- \
    bindings src:velox-ffi "${ROOT_DIR}/apps/android/shared/kotlin"

cargo build -p velox-ffi --lib
cargo run -p uniffi-bindgen -- generate \
    --library "${LIB}" \
    --language swift \
    --out-dir "${ROOT_DIR}/apps/apple/Generated"
