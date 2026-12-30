#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EXT="so"
if [[ "$(uname -s)" == "Darwin" ]]; then
    EXT="dylib"
fi

LIB="${ROOT_DIR}/target/debug/libvelox_ffi.${EXT}"

cargo run -p velox-ffi --bin uniffi-bindgen -- generate \
    --library "${LIB}" \
    --language kotlin \
    --out-dir "${ROOT_DIR}/androidApp/src/main/java"

cargo run -p velox-ffi --bin uniffi-bindgen -- generate \
    --library "${LIB}" \
    --language swift \
    --out-dir "${ROOT_DIR}/iosApp/Generated"
