#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="${VELOX_APPLE_BUILD_DIR:-${ROOT_DIR}/target/apple-xcframework}"
SWIFT_OUT="${VELOX_APPLE_SWIFT_OUT:-${ROOT_DIR}/apps/apple/Generated}"
FRAMEWORKS_OUT="${VELOX_APPLE_FRAMEWORKS_OUT:-${ROOT_DIR}/apps/apple/Frameworks}"
XCFRAMEWORK_OUT="${FRAMEWORKS_OUT}/VeloxCore.xcframework"
STAMP="${BUILD_DIR}/build.stamp"

SLICE="all"
PROFILE="release"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --slice)
            [[ $# -ge 2 ]] || { echo "error: --slice requires mac|sim|device|all" >&2; exit 2; }
            SLICE="$2"; shift 2 ;;
        --slice=*) SLICE="${1#*=}"; shift ;;
        --profile)
            [[ $# -ge 2 ]] || { echo "error: --profile requires debug|release" >&2; exit 2; }
            PROFILE="$2"; shift 2 ;;
        --profile=*) PROFILE="${1#*=}"; shift ;;
        --help|-h)
            echo "usage: $0 [--slice mac|sim|device|all] [--profile debug|release]"
            exit 0 ;;
        *)
            echo "error: unknown argument: $1" >&2
            echo "usage: $0 [--slice mac|sim|device|all] [--profile debug|release]" >&2
            exit 2 ;;
    esac
done

case "${SLICE}" in mac|sim|device|all) ;; *) echo "error: invalid --slice ${SLICE}" >&2; exit 2 ;; esac
case "${PROFILE}" in debug|release) ;; *) echo "error: invalid --profile ${PROFILE}" >&2; exit 2 ;; esac

TARGETS=()
SLICE_DIRS=()
case "${SLICE}" in
    mac) TARGETS=("aarch64-apple-darwin"); SLICE_DIRS=("macos-arm64") ;;
    sim) TARGETS=("aarch64-apple-ios-sim"); SLICE_DIRS=("ios-arm64-simulator") ;;
    device) TARGETS=("aarch64-apple-ios"); SLICE_DIRS=("ios-arm64") ;;
    all)
        TARGETS=("aarch64-apple-ios" "aarch64-apple-ios-sim" "aarch64-apple-darwin")
        SLICE_DIRS=("ios-arm64" "ios-arm64-simulator" "macos-arm64")
        ;;
esac

if [[ "$(uname -s)" == "Darwin" ]]; then
    SHA256_TOOL="shasum -a 256"
else
    SHA256_TOOL="sha256sum"
fi

hash_inputs() {
    {
        printf 'slice=%s\nprofile=%s\n' "${SLICE}" "${PROFILE}"
        # shellcheck disable=SC2086
        ${SHA256_TOOL} "${ROOT_DIR}/scripts/build-apple.sh"
        rustc --version
        find \
            "${ROOT_DIR}/crates" \
            -type f \( -name '*.rs' -o -name 'Cargo.toml' \) -print
        printf '%s\n' "${ROOT_DIR}/Cargo.toml" "${ROOT_DIR}/Cargo.lock"
    } | while IFS= read -r line; do
        if [[ -f "${line}" ]]; then
            # shellcheck disable=SC2086
            ${SHA256_TOOL} "${line}"
        else
            printf '%s\n' "${line}"
        fi
    done | sort | ${SHA256_TOOL} | awk '{print $1}'
}

outputs_valid() {
    [[ -f "${STAMP}" ]] || return 1
    [[ -d "${XCFRAMEWORK_OUT}" ]] || return 1
    [[ -f "${SWIFT_OUT}/velox_ffi.swift" ]] || return 1
    [[ -f "${SWIFT_OUT}/velox_ffiFFI.h" ]] || return 1
    [[ -f "${SWIFT_OUT}/velox_ffiFFI.modulemap" ]] || return 1
    local dir
    for dir in "${SLICE_DIRS[@]}"; do
        [[ -d "${XCFRAMEWORK_OUT}/${dir}" ]] || return 1
    done
    return 0
}

FINGERPRINT="$(hash_inputs)"
if outputs_valid && [[ "$(cat "${STAMP}")" == "${FINGERPRINT}" ]]; then
    echo "build-apple: up to date (${SLICE}/${PROFILE})"
    exit 0
fi

rm -rf "${BUILD_DIR}"
mkdir -p "${BUILD_DIR}/headers" "${SWIFT_OUT}" "${FRAMEWORKS_OUT}"

export CARGO_INCREMENTAL=0
export CARGO_PROFILE_DEV_DEBUG=line-tables-only
export CARGO_PROFILE_TEST_DEBUG=line-tables-only
export IPHONEOS_DEPLOYMENT_TARGET=18.0
export MACOSX_DEPLOYMENT_TARGET=15.0

CARGO_JOBS_ARGS=()
if [[ -n "${CARGO_BUILD_JOBS:-}" ]]; then
    CARGO_JOBS_ARGS=(-j "${CARGO_BUILD_JOBS}")
fi

PROFILE_DIR="release"
BUILD_FLAGS=()
if [[ "${PROFILE}" == "debug" ]]; then
    PROFILE_DIR="debug"
else
    BUILD_FLAGS+=(--release)
fi

for target in "${TARGETS[@]}"; do
    echo "==> Building velox-ffi (${PROFILE} staticlib) for ${target}..."
    cargo rustc ${CARGO_JOBS_ARGS[@]+"${CARGO_JOBS_ARGS[@]}"} -p velox-ffi --lib --crate-type staticlib --target "${target}" ${BUILD_FLAGS[@]+"${BUILD_FLAGS[@]}"}
done

echo "==> Generating Swift UniFFI bindings & C headers..."
BINDGEN_LIB="${ROOT_DIR}/target/${TARGETS[0]}/${PROFILE_DIR}/libvelox_ffi.a"
cargo run ${CARGO_JOBS_ARGS[@]+"${CARGO_JOBS_ARGS[@]}"} -p uniffi-bindgen -- generate \
    --library "${BINDGEN_LIB}" \
    --language swift \
    --out-dir "${SWIFT_OUT}"

cp "${SWIFT_OUT}/velox_ffiFFI.h" "${BUILD_DIR}/headers/"
cp "${SWIFT_OUT}/velox_ffiFFI.modulemap" "${BUILD_DIR}/headers/module.modulemap"

echo "==> Packaging VeloxCore.xcframework (${SLICE})..."
CREATE_ARGS=()
for target in "${TARGETS[@]}"; do
    CREATE_ARGS+=(
        -library "${ROOT_DIR}/target/${target}/${PROFILE_DIR}/libvelox_ffi.a"
        -headers "${BUILD_DIR}/headers"
    )
done
PACKAGE_TMP="${FRAMEWORKS_OUT}/.VeloxCoreStage.$$.xcframework"
OLD_TMP="${FRAMEWORKS_OUT}/.VeloxCoreOld.$$.xcframework"
rm -rf "${PACKAGE_TMP}" "${OLD_TMP}"
xcodebuild -create-xcframework "${CREATE_ARGS[@]}" -output "${PACKAGE_TMP}"
if [[ -e "${XCFRAMEWORK_OUT}" ]]; then
    mv "${XCFRAMEWORK_OUT}" "${OLD_TMP}"
fi
mv "${PACKAGE_TMP}" "${XCFRAMEWORK_OUT}"
rm -rf "${OLD_TMP}"

printf '%s\n' "${FINGERPRINT}" > "${STAMP}"

echo "Done:"
echo "  XCFramework : ${XCFRAMEWORK_OUT}"
echo "  Swift       : ${SWIFT_OUT}"
