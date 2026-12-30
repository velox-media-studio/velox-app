#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="${ROOT_DIR}/target/apple-xcframework"
SWIFT_OUT="${ROOT_DIR}/iosApp/Generated"
XCFRAMEWORK_OUT="${ROOT_DIR}/iosApp/Frameworks/VeloxCore.xcframework"

rm -rf "${BUILD_DIR}" "${XCFRAMEWORK_OUT}"
mkdir -p "${BUILD_DIR}/headers" "${SWIFT_OUT}" "$(dirname "${XCFRAMEWORK_OUT}")"

TARGETS=(
    "aarch64-apple-ios"
    "aarch64-apple-ios-sim"
    "aarch64-apple-darwin"
)

for target in "${TARGETS[@]}"; do
    echo "==> Building velox-ffi for ${target}..."
    cargo build --release -p velox-ffi --target "${target}"
done

echo "==> Generating Swift UniFFI bindings & C headers..."
cargo run -p velox-ffi --bin uniffi-bindgen -- generate \
    --library "${ROOT_DIR}/target/aarch64-apple-darwin/release/libvelox_ffi.a" \
    --language swift \
    --out-dir "${SWIFT_OUT}"

cp "${SWIFT_OUT}/velox_ffiFFI.h" "${BUILD_DIR}/headers/"
cp "${SWIFT_OUT}/velox_ffiFFI.modulemap" "${BUILD_DIR}/headers/module.modulemap"

echo "==> Packaging VeloxCore.xcframework..."
xcodebuild -create-xcframework \
    -library "${ROOT_DIR}/target/aarch64-apple-ios/release/libvelox_ffi.a" \
    -headers "${BUILD_DIR}/headers" \
    -library "${ROOT_DIR}/target/aarch64-apple-ios-sim/release/libvelox_ffi.a" \
    -headers "${BUILD_DIR}/headers" \
    -library "${ROOT_DIR}/target/aarch64-apple-darwin/release/libvelox_ffi.a" \
    -headers "${BUILD_DIR}/headers" \
    -output "${XCFRAMEWORK_OUT}"

echo "Done:"
echo "  XCFramework : ${XCFRAMEWORK_OUT}"
echo "  Swift       : ${SWIFT_OUT}"
