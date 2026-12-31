#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JNI_OUT="${ROOT_DIR}/androidApp/src/main/jniLibs"
KT_OUT="${ROOT_DIR}/androidApp/src/main/java"

mkdir -p "${JNI_OUT}" "${KT_OUT}"

echo "==> Fetching libmpv for Android..."
"${ROOT_DIR}/scripts/fetch-mpv.sh" android
MPV_RELEASE="$(awk -F= '$1 == "release" { print $2; exit }' "${ROOT_DIR}/mpv.lock")"
if [[ -n "${VELOX_MPV_LOCAL:-}" && -f "${VELOX_MPV_LOCAL}/libmpv-android.zip" ]]; then
    MPV_ZIP="${VELOX_MPV_LOCAL}/libmpv-android.zip"
else
    if [[ -n "${VELOX_CACHE_DIR:-}" ]]; then
        CACHE_ROOT="${VELOX_CACHE_DIR}"
    elif [[ "$(uname -s)" == "Darwin" ]]; then
        CACHE_ROOT="${HOME}/Library/Caches/velox"
    else
        CACHE_ROOT="${XDG_CACHE_HOME:-${HOME}/.cache}/velox"
    fi
    MPV_ZIP="${CACHE_ROOT}/mpv/${MPV_RELEASE}/libmpv-android.zip"
fi
echo "==> Extracting libmpv.so into ${JNI_OUT}..."
python3 - "${MPV_ZIP}" "${ROOT_DIR}/androidApp/src/main" <<'PY'
import os, sys, zipfile
zip_path, dst_root = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(zip_path) as zf:
    for info in zf.infolist():
        if info.is_dir():
            continue
        if info.filename.startswith("jniLibs/") and info.filename.endswith(".so"):
            out = os.path.join(dst_root, info.filename)
            os.makedirs(os.path.dirname(out), exist_ok=True)
            with zf.open(info) as src, open(out, "wb") as dst:
                dst.write(src.read())
        elif info.filename == "fonts.conf":
            out = os.path.join(dst_root, "assets", "fonts.conf")
            os.makedirs(os.path.dirname(out), exist_ok=True)
            with zf.open(info) as src, open(out, "wb") as dst:
                dst.write(src.read())
PY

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
