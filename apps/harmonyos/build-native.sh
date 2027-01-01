#!/usr/bin/env bash
# Compiles the HarmonyOS NEXT native XComponent + libmpv bridge directly with
# the OHOS NDK clang++ toolchain (no CMake/Ninja layer) and stages the .so
# artifacts under entry/libs/arm64-v8a/ for hvigorw HAP packaging.
#
# Usage:
#   ./build-native.sh [--mode debug|release]
set -euo pipefail

APP_DIR="$(cd "$(dirname "$0")" && pwd)"
MODE="debug"

while [ $# -gt 0 ]; do
    case "$1" in
        --mode)
            MODE="${2:?--mode requires debug or release}"
            shift 2
            ;;
        -h|--help)
            sed -n '2,7p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "error: unknown argument: $1" >&2
            exit 2
            ;;
    esac
done

case "$MODE" in
    debug)
        OPT_FLAGS=(-O0 -g)
        ;;
    release)
        OPT_FLAGS=(-O2 -DNDEBUG)
        ;;
    *)
        echo "error: invalid --mode '$MODE' (expected debug or release)" >&2
        exit 2
        ;;
esac

resolve_native_dir() {
    local candidates=()
    if [ -n "${OHOS_NDK_HOME:-}" ]; then
        candidates+=("${OHOS_NDK_HOME}/native" "${OHOS_NDK_HOME}")
    fi
    if [ -n "${HOS_SDK_HOME:-}" ]; then
        candidates+=("${HOS_SDK_HOME}/default/openharmony/native")
    fi
    if [ -n "${DEVECO_SDK_HOME:-}" ]; then
        candidates+=("${DEVECO_SDK_HOME}/default/openharmony/native")
    fi
    if command -v hvigorw >/dev/null 2>&1; then
        local cli_bin
        cli_bin="$(cd "$(dirname "$(command -v hvigorw)")" && pwd)"
        candidates+=("${cli_bin}/../sdk/default/openharmony/native")
    fi

    local dir
    for dir in ${candidates[@]+"${candidates[@]}"}; do
        if [ -x "${dir}/llvm/bin/clang++" ] && [ -d "${dir}/sysroot" ]; then
            (cd "$dir" && pwd)
            return 0
        fi
    done
    return 1
}

NATIVE_DIR="$(resolve_native_dir)" || {
    echo "error: OHOS NDK not found; set OHOS_NDK_HOME or HOS_SDK_HOME" >&2
    exit 1
}

CLANGXX="${NATIVE_DIR}/llvm/bin/clang++"
SYSROOT="${NATIVE_DIR}/sysroot"
SRC="${APP_DIR}/entry/src/main/cpp/mpv_ohos_surface.cpp"
OUT_DIR="${APP_DIR}/entry/libs/arm64-v8a"
OUT_SO="${OUT_DIR}/libvelox_ohos_bridge.so"

mkdir -p "$OUT_DIR"

"$CLANGXX" \
    --target=aarch64-linux-ohos \
    --sysroot="$SYSROOT" \
    -std=c++17 \
    -fPIC \
    -shared \
    -D__MUSL__ \
    "${OPT_FLAGS[@]}" \
    -Wl,-soname,libvelox_ohos_bridge.so \
    "$SRC" \
    -o "$OUT_SO" \
    -lace_napi.z \
    -lace_ndk.z \
    -lnative_window

LIBCXX=""
for candidate in \
    "${NATIVE_DIR}/llvm/lib/aarch64-linux-ohos/libc++_shared.so" \
    "${SYSROOT}/usr/lib/aarch64-linux-ohos/libc++_shared.so"; do
    if [ -f "$candidate" ]; then
        LIBCXX="$candidate"
        break
    fi
done

if [ -z "$LIBCXX" ]; then
    echo "error: libc++_shared.so not found under ${NATIVE_DIR}" >&2
    exit 1
fi

cp -f "$LIBCXX" "${OUT_DIR}/libc++_shared.so"
echo "Built ${OUT_SO} (${MODE})"
