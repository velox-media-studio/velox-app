#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JNI_OUT="${ROOT_DIR}/androidApp/src/main/jniLibs"
KT_OUT="${ROOT_DIR}/androidApp/src/main/java"

mkdir -p "${JNI_OUT}" "${KT_OUT}"

echo "==> Building libvelox_ffi.so for Android ABIs..."
cargo ndk \
    -t arm64-v8a \
    -t armeabi-v7a \
    -t x86_64 \
    -o "${JNI_OUT}" \
    build --release -p velox-ffi

echo "==> Generating Kotlin UniFFI bindings..."
cargo run -p velox-ffi --bin uniffi-bindgen -- generate \
    --library "${JNI_OUT}/arm64-v8a/libvelox_ffi.so" \
    --language kotlin \
    --out-dir "${KT_OUT}"

echo "==> Building debug APK..."
python3 "${ROOT_DIR}/androidApp/build.py" debug

echo "Done:"
echo "  JNI libs : ${JNI_OUT}"
echo "  Kotlin   : ${KT_OUT}"
