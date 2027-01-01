#!/usr/bin/env bash
# Fetch and unpack the pinned libmpv / MoltenVK Apple frameworks.
# Usage: scripts/fetch-mpv.sh [apple|android|all]
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOCK_FILE="${VELOX_MPV_LOCK:-${ROOT_DIR}/mpv.lock}"
TARGET="${1:-apple}"

case "${TARGET}" in
    apple|android|all) ;;
    *) echo "usage: $0 [apple|android|all]" >&2; exit 2 ;;
esac

if [[ -n "${VELOX_CACHE_DIR:-}" ]]; then
    CACHE_ROOT="${VELOX_CACHE_DIR}"
elif [[ "$(uname -s)" == "Darwin" ]]; then
    CACHE_ROOT="${HOME}/Library/Caches/velox"
else
    CACHE_ROOT="${XDG_CACHE_HOME:-${HOME}/.cache}/velox"
fi

if [[ "$(uname -s)" == "Darwin" ]]; then
    SHA256_TOOL="shasum -a 256"
else
    SHA256_TOOL="sha256sum"
fi

sha256_of() {
    # shellcheck disable=SC2086
    ${SHA256_TOOL} "$1" | awk '{print $1}'
}

read_lock() {
    local key="$1"
    awk -F= -v k="${key}" '$1 == k { print substr($0, index($0, "=") + 1); exit }' "${LOCK_FILE}"
}

RELEASE="$(read_lock release)"
BASE_URL="${VELOX_MPV_BASE_URL:-$(read_lock base_url)}"
[[ -n "${RELEASE}" && -n "${BASE_URL}" ]] || { echo "error: invalid lock file ${LOCK_FILE}" >&2; exit 1; }

ARTIFACT_DIR="${CACHE_ROOT}/mpv/${RELEASE}"
FRAMEWORKS_DIR="${ROOT_DIR}/apps/apple/Frameworks"
mkdir -p "${ARTIFACT_DIR}"

# Portable directory lock using mkdir. The owner records its PID so a dead
# process's stale lock can be reclaimed.
acquire_lock() {
    local lock_dir="$1"
    local waited=0
    while ! mkdir "${lock_dir}" 2>/dev/null; do
        if [[ -f "${lock_dir}/pid" ]]; then
            local owner
            owner="$(cat "${lock_dir}/pid" 2>/dev/null || true)"
            if [[ -n "${owner}" ]] && ! kill -0 "${owner}" 2>/dev/null; then
                rm -rf "${lock_dir}"
                continue
            fi
        fi
        sleep 0.2
        waited=$((waited + 1))
        if (( waited > 3000 )); then
            echo "error: timed out waiting for lock ${lock_dir}" >&2
            exit 1
        fi
    done
    printf '%s\n' "$$" > "${lock_dir}/pid"
    LOCK_DIRS+=("${lock_dir}")
}

LOCK_DIRS=()
release_lock() {
    local dir="$1"
    rm -rf "${dir}"
    local next=()
    local entry
    for entry in "${LOCK_DIRS[@]:-}"; do
        if [[ -n "${entry}" && "${entry}" != "${dir}" ]]; then
            next+=("${entry}")
        fi
    done
    LOCK_DIRS=("${next[@]:-}")
    return 0
}
release_locks() {
    local dir
    for dir in "${LOCK_DIRS[@]:-}"; do
        if [[ -n "${dir}" ]]; then
            rm -rf "${dir}"
        fi
    done
    LOCK_DIRS=()
    return 0
}
trap release_locks EXIT INT TERM

download_with_resume() {
    local url="$1" dest="$2"
    local attempt=1
    local max_attempts=8
    while (( attempt <= max_attempts )); do
        if curl -fL --connect-timeout 20 --retry 0 --continue-at - \
            --output "${dest}.part" "${url}"; then
            # A server that ignored Range may append to stale bytes; fall back
            # to a clean download when hashing fails.
            return 0
        fi
        echo "fetch-mpv: download attempt ${attempt}/${max_attempts} failed, retrying..." >&2
        sleep $(( attempt < 4 ? attempt : 4 ))
        attempt=$((attempt + 1))
    done
    return 1
}

fetch_artifact() {
    local filename="$1" expected="$2"
    local url="${BASE_URL}/${RELEASE}/${filename}"
    local cached="${ARTIFACT_DIR}/${filename}"
    acquire_lock "${ARTIFACT_DIR}/.${filename}.lock"

    if [[ -f "${cached}" ]]; then
        local actual
        actual="$(sha256_of "${cached}")"
        if [[ "${actual}" != "${expected}" ]]; then
            echo "fetch-mpv: cached ${filename} has wrong SHA256 (${actual}); deleting it" >&2
            rm -f "${cached}"
        fi
    fi

    if [[ ! -f "${cached}" ]]; then
        echo "fetch-mpv: downloading ${filename} (${RELEASE})"
        local tries=0
        while true; do
            download_with_resume "${url}" "${cached}" || {
                echo "fetch-mpv: failed to download ${url}" >&2
                exit 1
            }
            local actual
            actual="$(sha256_of "${cached}.part")"
            if [[ "${actual}" == "${expected}" ]]; then
                mv -f "${cached}.part" "${cached}"
                break
            fi
            # A partial/stale prefix or corrupt transfer: discard and retry cleanly.
            rm -f "${cached}.part"
            tries=$((tries + 1))
            if (( tries >= 3 )); then
                echo "fetch-mpv: SHA256 mismatch for ${filename}" >&2
                echo "  expected ${expected}" >&2
                echo "  actual   ${actual}" >&2
                echo "fetch-mpv: deleted the bad download" >&2
                exit 1
            fi
            echo "fetch-mpv: SHA256 mismatch after download, retrying cleanly..." >&2
        done
    fi
    release_lock "${ARTIFACT_DIR}/.${filename}.lock"
}

install_dir_atomic() {
    local staged="$1" dest="$2" stamp="$3"
    local tmp_dest="${dest}.old.$$"
    rm -rf "${tmp_dest}"
    if [[ -e "${dest}" ]]; then
        mv "${dest}" "${tmp_dest}"
    fi
    if ! mv "${staged}" "${dest}"; then
        [[ -e "${tmp_dest}" ]] && mv "${tmp_dest}" "${dest}"
        return 1
    fi
    rm -rf "${tmp_dest}"
    printf '%s\n' "${stamp}" > "${dest}.stamp"
}


normalize_framework_layout() {
    local root="$1"
    local fw
    while IFS= read -r -d '' fw; do
        [[ -d "${fw}/Versions/A" ]] || continue
        if [[ -d "${fw}/Versions/Current" && ! -L "${fw}/Versions/Current" ]]; then
            rm -rf "${fw}/Versions/Current"
            ln -s A "${fw}/Versions/Current"
        fi
        local item
        for item in Headers Modules Resources; do
            if [[ -e "${fw}/${item}" && ! -L "${fw}/${item}" && -e "${fw}/Versions/Current/${item}" ]]; then
                rm -rf "${fw:?}/${item:?}"
                ln -s "Versions/Current/${item}" "${fw}/${item}"
            fi
        done
        local bin
        bin="$(basename "${fw}" .framework)"
        if [[ -f "${fw}/${bin}" && ! -L "${fw}/${bin}" && -e "${fw}/Versions/Current/${bin}" ]]; then
            rm -f "${fw}/${bin}"
            ln -s "Versions/Current/${bin}" "${fw}/${bin}"
        fi
    done < <(find "${root}" -type d -name '*.framework' -print0)
}

extract_xcframework() {
    local zip="$1" framework="$2" expected="$3"
    local dest="${FRAMEWORKS_DIR}/${framework}"
    local stamp="sha256:${expected}"
    acquire_lock "${FRAMEWORKS_DIR}/.${framework}.lock"
    if [[ -d "${dest}" && -f "${dest}.stamp" && "$(cat "${dest}.stamp")" == "${stamp}" ]]; then
        release_lock "${FRAMEWORKS_DIR}/.${framework}.lock"
        return 0
    fi
    local stage
    stage="$(mktemp -d "${FRAMEWORKS_DIR}/.stage.XXXXXX")"
    unzip -q "${zip}" -d "${stage}"
    normalize_framework_layout "${stage}"
    if [[ ! -d "${stage}/${framework}" ]]; then
        rm -rf "${stage}"
        echo "fetch-mpv: ${zip} did not contain ${framework}" >&2
        exit 1
    fi
    install_dir_atomic "${stage}/${framework}" "${dest}" "${stamp}"
    rm -rf "${stage}"
    release_lock "${FRAMEWORKS_DIR}/.${framework}.lock"
    echo "fetch-mpv: installed ${framework}"
}

copy_local_xcframework() {
    local source="$1" framework="$2"
    local dest="${FRAMEWORKS_DIR}/${framework}"
    local stamp="local:${source}"
    if [[ -d "${dest}" && -f "${dest}.stamp" && "$(cat "${dest}.stamp")" == "${stamp}" ]]; then
        return 0
    fi
    acquire_lock "${FRAMEWORKS_DIR}/.${framework}.lock"
    local stage
    stage="$(mktemp -d "${FRAMEWORKS_DIR}/.stage.XXXXXX")"
    cp -R "${source}" "${stage}/${framework}"
    normalize_framework_layout "${stage}"
    install_dir_atomic "${stage}/${framework}" "${dest}" "${stamp}"
    rm -rf "${stage}"
    release_lock "${FRAMEWORKS_DIR}/.${framework}.lock"
    echo "fetch-mpv: installed local ${framework}"
}

install_local_zip() {
    local zip="$1" framework="$2"
    local dest="${FRAMEWORKS_DIR}/${framework}"
    local mtime
    mtime="$(stat -f '%m' "${zip}" 2>/dev/null || stat -c '%Y' "${zip}")"
    local stamp="local-zip:${zip}:${mtime}"
    if [[ -d "${dest}" && -f "${dest}.stamp" && "$(cat "${dest}.stamp")" == "${stamp}" ]]; then
        return 0
    fi
    acquire_lock "${FRAMEWORKS_DIR}/.${framework}.lock"
    local stage
    stage="$(mktemp -d "${FRAMEWORKS_DIR}/.stage.XXXXXX")"
    unzip -q "${zip}" -d "${stage}"
    normalize_framework_layout "${stage}"
    if [[ ! -d "${stage}/${framework}" ]]; then
        rm -rf "${stage}"
        echo "fetch-mpv: local ${zip} did not contain ${framework}" >&2
        exit 1
    fi
    install_dir_atomic "${stage}/${framework}" "${dest}" "${stamp}"
    rm -rf "${stage}"
    release_lock "${FRAMEWORKS_DIR}/.${framework}.lock"
    echo "fetch-mpv: installed local ${framework}"
}

install_apple_artifacts() {
    mkdir -p "${FRAMEWORKS_DIR}"
    local lock_entries
    lock_entries="$(awk '$1 == "apple" { print $2" "$3 }' "${LOCK_FILE}")"
    while read -r filename expected; do
        [[ -n "${filename}" ]] || continue
        local framework
        case "${filename}" in
            Libmpv.xcframework.zip) framework="Libmpv.xcframework" ;;
            MoltenVK.xcframework.zip) framework="MoltenVK.xcframework" ;;
            *) echo "fetch-mpv: unknown apple artifact ${filename}" >&2; exit 1 ;;
        esac

        if [[ -n "${VELOX_MPV_LOCAL:-}" ]]; then
            local local_path="${VELOX_MPV_LOCAL}"
            if [[ -d "${local_path}/${framework}" ]]; then
                copy_local_xcframework "${local_path}/${framework}" "${framework}"
            elif [[ -f "${local_path}/${filename}" ]]; then
                install_local_zip "${local_path}/${filename}" "${framework}"
            elif [[ "${local_path}" == *"/${framework}" && -d "${local_path}" ]]; then
                copy_local_xcframework "${local_path}" "${framework}"
            else
                echo "fetch-mpv: VELOX_MPV_LOCAL=${local_path} has neither ${framework} nor ${filename}" >&2
                exit 1
            fi
        else
            fetch_artifact "${filename}" "${expected}"
            extract_xcframework "${ARTIFACT_DIR}/${filename}" "${framework}" "${expected}"
        fi
    done <<< "${lock_entries}"
}

download_android_artifacts() {
    local lock_entries
    lock_entries="$(awk '$1 == "android" { print $2" "$3 }' "${LOCK_FILE}")"
    while read -r filename expected; do
        [[ -n "${filename}" ]] || continue
        if [[ -n "${VELOX_MPV_LOCAL:-}" && -f "${VELOX_MPV_LOCAL}/${filename}" ]]; then
            echo "fetch-mpv: local android artifact ${filename} left at ${VELOX_MPV_LOCAL}/${filename}; extraction is not configured yet" >&2
            local actual
            actual="$(sha256_of "${VELOX_MPV_LOCAL}/${filename}")"
            if [[ "${actual}" != "${expected}" ]]; then
                echo "fetch-mpv: local ${filename} SHA256 mismatch" >&2
                exit 1
            fi
        else
            fetch_artifact "${filename}" "${expected}"
        fi
    done <<< "${lock_entries}"
}

case "${TARGET}" in
    apple) install_apple_artifacts ;;
    android) download_android_artifacts ;;
    all) install_apple_artifacts; download_android_artifacts ;;
esac
