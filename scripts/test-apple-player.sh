#!/usr/bin/env bash
# One-command player acceptance tests for Apple platforms.
# Usage: scripts/test-apple-player.sh [mac|sim|all]
#
# Run part of the suite with:
#   VELOX_APPLE_ONLY      space-separated steps (default: all of them):
#                         basic bench stress stale cycle wakeups shutdown
#                         quit shot perf unit ipad release
#   VELOX_APPLE_RUNTIMES  simulator iOS versions (default: "27.0 18.5")
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"
OUT="${VELOX_APPLE_TEST_OUT:-/private/tmp/velox-apple-player}"
DERIVED_ROOT="${VELOX_APPLE_DERIVED_DATA:-${ROOT_DIR}/apps/apple/build}"
FINAL="${OUT}/final"
XCODE_JOBS_ARGS=()
if [[ -n "${XCODEBUILD_JOBS:-}" ]]; then
    XCODE_JOBS_ARGS=(-jobs "${XCODEBUILD_JOBS}")
fi

TARGET="${1:-mac}"
case "${TARGET}" in mac|sim|all) ;; *) echo "usage: $0 [mac|sim|all]" >&2; exit 2 ;; esac

ONLY="${VELOX_APPLE_ONLY:-}"
RUNTIMES="${VELOX_APPLE_RUNTIMES:-27.0 18.5}"
for step in ${ONLY}; do
    case "${step}" in
        basic|bench|stress|stale|cycle|wakeups|shutdown|quit|shot|perf|unit|ipad|release) ;;
        *) echo "error: unknown step in VELOX_APPLE_ONLY: ${step}" >&2; exit 2 ;;
    esac
done
want() { [[ -z "${ONLY}" || " ${ONLY} " == *" $1 "* ]]; }

MEDIA="${OUT}/media"
PERF_MEDIA="${OUT}/perf-media"
LOGS="${OUT}/logs"
mkdir -p "${OUT}" "${LOGS}" "${FINAL}"

# Disk space guard: stop if less than 8 GB remains.
AVAIL_KB="$(df -k "${ROOT_DIR}" | awk 'NR==2 {print $4}')"
if (( AVAIL_KB < 8 * 1024 * 1024 )); then
    echo "error: less than 8 GB free ($((AVAIL_KB / 1024 / 1024)) GB); stopping" >&2
    exit 1
fi

fail() {
    echo "FAIL: $*" >&2
    if [[ -n "${SIM_UDID:-}" ]]; then
        xcrun simctl io "${SIM_UDID}" screenshot "${OUT}/failure-sim.png" >/dev/null 2>&1 || true
    fi
    exit 1
}
# Bounds a command when coreutils `timeout` is available.
bounded() {
    local seconds="$1"; shift
    if command -v timeout >/dev/null 2>&1; then
        timeout -k 3 "${seconds}" "$@"
    else
        "$@"
    fi
}
pass() { echo "ok - $*"; }

wait_for_file() {
    local file="$1" timeout="${2:-120}" waited=0
    while [[ ! -f "${file}" ]]; do
        sleep 0.5
        waited=$((waited + 1))
        if (( waited > timeout * 2 )); then
            return 1
        fi
    done
    return 0
}

capture_stable_screenshot() {
    local dest="$1" attempts="${2:-30}"
    local tmp_a="${dest}.tmp-a.png" tmp_b="${dest}.tmp-b.png"
    local prev="" stable=0
    for _ in $(seq 1 "${attempts}"); do
        sleep 0.3
        xcrun simctl io "${SIM_UDID}" screenshot "${tmp_b}" >/dev/null 2>&1 || continue
        local hash
        hash="$(shasum -a 256 "${tmp_b}" | awk '{print $1}')"
        if [[ "${hash}" == "${prev}" ]]; then
            stable=$((stable + 1))
            if (( stable >= 2 )); then
                mv -f "${tmp_b}" "${dest}"
                rm -f "${tmp_a}"
                return 0
            fi
        else
            stable=0
            prev="${hash}"
        fi
        mv -f "${tmp_b}" "${tmp_a}" 2>/dev/null || true
    done
    [[ -f "${tmp_b}" ]] && mv -f "${tmp_b}" "${dest}"
    rm -f "${tmp_a}"
    return 1
}

# The home screen holds as still as a finished page, so check what was captured:
# the player page is mostly dark, and a video page shows the clip's red corner.
shows_player() {
    python3 - "$1" "$2" <<'PYTHON'
import sys
from PIL import Image

raw = Image.open(sys.argv[1]).convert("RGB").resize((200, 200)).tobytes()
pixels = [tuple(raw[i:i + 3]) for i in range(0, len(raw), 3)]
dark = sum(max(p) < 48 for p in pixels) / len(pixels)
red = sum(p[0] > 200 and p[1] < 60 and p[2] < 60 for p in pixels)
sys.exit(0 if dark > 0.6 and (sys.argv[2] == "error" or red > 0) else 1)
PYTHON
}

capture_player_screenshot() {
    local dest="$1" kind="${2:-video}"
    for _ in $(seq 1 30); do
        if capture_stable_screenshot "${dest}" 30 && shows_player "${dest}" "${kind}"; then
            return 0
        fi
        sleep 2
    done
    return 1
}

json_ok() {
    python3 - "$1" <<'PY'
import json, sys
path = sys.argv[1]
with open(path) as f:
    data = json.load(f)
if not data.get('ok'):
    print(json.dumps(data, indent=2, ensure_ascii=False))
    sys.exit(1)
print(json.dumps(data, ensure_ascii=False))
PY
}

mkdir -p "${MEDIA}"
if [[ ! -f "${MEDIA}/manifest.json" ]]; then
    echo "==> Generating test media..."
    swift "${ROOT_DIR}/scripts/gen-test-media.swift" --out "${MEDIA}"
fi

echo "==> Fetching pinned libmpv..."
"${ROOT_DIR}/scripts/fetch-mpv.sh" apple

echo "==> Building VeloxCore debug framework (all slices)..."
"${ROOT_DIR}/scripts/build-apple.sh" --slice all --profile debug

# Compiler warnings from our own Swift targets and app.
report_warnings() {
    local count
    count="$(awk '/warning:/ && !/libtool|appintentsmetadataprocessor|Metadata extraction skipped|not stripping/ { n++ } END { print n+0 }' "$2")"
    echo "$1 build warnings: ${count}"
}

run_mac() {
    echo "==> Building macOS Debug app..."
    local dd="${DERIVED_ROOT}/dd-mac"
    rm -rf "${dd}"
    xcodebuild -project "${ROOT_DIR}/apps/apple/Velox.xcodeproj" -scheme Velox -configuration Debug \
        -destination 'platform=macOS' -derivedDataPath "${dd}" ${XCODE_JOBS_ARGS[@]+"${XCODE_JOBS_ARGS[@]}"} \
        CODE_SIGNING_ALLOWED=NO VELOX_TEST_MEDIA_DIR="${MEDIA}" \
        build > "${LOGS}/build-mac-debug.log" 2>&1 || { tail -n 100 "${LOGS}/build-mac-debug.log" >&2; fail "macOS Debug build failed"; }
    local app="${dd}/Build/Products/Debug/Velox.app"
    [[ -d "${app}" ]] || fail "missing built macOS app"
    report_warnings "macOS Debug" "${LOGS}/build-mac-debug.log"

    local assets="${OUT}/mac-assets"
    rm -rf "${assets}"
    mkdir -p "${assets}"

    mac_run_scenario() {
        local scenario="$1" timeout="$2"; shift 2
        local out="${OUT}/mac-${scenario}.json"
        rm -f "${out}"
        open -g -n -a "${app}" --args -veloxSelfTest "${scenario}" -veloxTestOut "${out}" \
            -veloxTestAssets "${assets}" -muteForTesting "$@"
        if ! wait_for_file "${out}" "${timeout}"; then
            echo "macOS scenario ${scenario} timed out" >&2
            pkill -f "${app}/Contents/MacOS/Velox" 2>/dev/null || true
            fail "macOS ${scenario} timed out"
        fi
        if ! json_ok "${out}" > /dev/null; then
            json_ok "${out}" || true
            fail "macOS ${scenario} failed"
        fi
        pass "macOS ${scenario}: $(json_ok "${out}" | head -c 400)"
    }

    local entry
    for entry in basic:180 bench:120 stress:300 stale:180 cycle:300 wakeups:90; do
        if want "${entry%:*}"; then
            mac_run_scenario "${entry%:*}" "${entry#*:}"
        fi
    done

    if want shutdown; then
        # Shutdown + leaks check.
        local shutdown_out="${OUT}/mac-shutdown.json"
        rm -f "${shutdown_out}"
        open -g -n -a "${app}" --args -veloxSelfTest shutdown -veloxTestOut "${shutdown_out}" -muteForTesting
        wait_for_file "${shutdown_out}" 60 || fail "macOS shutdown result timeout"
        local pid=""
        for _ in $(seq 1 40); do
            pid="$(pgrep -f "${app}/Contents/MacOS/Velox" | tail -n 1 || true)"
            [[ -n "${pid}" ]] && break
            sleep 0.25
        done
        if [[ -n "${pid}" ]]; then
            leaks "${pid}" > "${OUT}/mac-leaks.txt" 2>&1 || true
            if grep -Eq "MpvSwiftBridge|PlayerEngine|PlayerModel|velox_ffi|VeloxCoreBindings|PlayerSelfTest" "${OUT}/mac-leaks.txt"; then
                fail "leaks reported Velox-owned objects (see ${OUT}/mac-leaks.txt)"
            fi
            pass "leaks found no Velox-owned objects"
        else
            echo "warning: could not find macOS app pid for leaks check" >&2
        fi
        json_ok "${shutdown_out}" > /dev/null || { json_ok "${shutdown_out}" || true; fail "macOS shutdown failed"; }
        pass "macOS shutdown: $(cat "${shutdown_out}" | tr '\n' ' ' | head -c 300)"
        sleep 1

        # Wait for the shutdown selftest instance to finish its hold period.
        for _ in $(seq 1 160); do
            pgrep -f "${app}/Contents/MacOS/Velox" >/dev/null 2>&1 || break
            sleep 0.1
        done
    fi

    if want quit; then
        # Quit while playing, while paused, and while an open is in progress.
        echo "==> Running macOS quit tests (10x playing, paused, opening)..."
        local quit_report="${OUT}/mac-quit.json"
        local crash_dir="${HOME}/Library/Logs/DiagnosticReports"
        local crashes_before
        crashes_before="$(ls "${crash_dir}" 2>/dev/null | grep -c '^Velox-' || true)"
        local quit_failures=0
        local quit_max_ms=0
        local quit_trace="${OUT}/mac-quit-trace.txt"
        rm -f "${quit_trace}"
        for mode in playing paused opening; do
            for i in $(seq 1 10); do
                local started_ms
                started_ms="$(python3 -c 'import time; print(int(time.time()*1000))')"
                # Half quit from the run loop (as Command-Q does), half from a task.
                local from_args=()
                if (( i % 2 == 0 )); then from_args=(-veloxQuitFromTask); fi
                open -g -n -a "${app}" --args -veloxQuitTest "${mode}" ${from_args[@]+"${from_args[@]}"} \
                    -veloxTestFile "${MEDIA}/h264_1080p.mov" -veloxTestOut "${quit_trace}" -muteForTesting
                local pid=""
                for _ in $(seq 1 60); do
                    pid="$(pgrep -n -f "${app}/Contents/MacOS/Velox" || true)"
                    [[ -n "${pid}" ]] && break
                    sleep 0.1
                done
                if [[ -z "${pid}" ]]; then
                    echo "quit test ${mode} #${i}: app did not start" >&2
                    quit_failures=$((quit_failures + 1))
                    continue
                fi
                local exited=0
                for _ in $(seq 1 80); do
                    if ! kill -0 "${pid}" 2>/dev/null; then
                        exited=1
                        break
                    fi
                    sleep 0.1
                done
                local elapsed_ms
                elapsed_ms="$(python3 -c "import time; print(int(time.time()*1000) - ${started_ms})")"
                if (( elapsed_ms > quit_max_ms )); then quit_max_ms="${elapsed_ms}"; fi
                if (( exited == 0 )); then
                    kill -9 "${pid}" 2>/dev/null || true
                    echo "quit test ${mode} #${i}: process ${pid} still running after 8s" >&2
                    quit_failures=$((quit_failures + 1))
                fi
            done
        done
        local residual
        residual="$(pgrep -f "${app}/Contents/MacOS/Velox" || true)"
        if [[ -n "${residual}" ]]; then
            echo "quit test left residual process(es): ${residual}" >&2
            quit_failures=$((quit_failures + 1))
        fi
        local crashes_after
        crashes_after="$(ls "${crash_dir}" 2>/dev/null | grep -c '^Velox-' || true)"
        if (( crashes_after > crashes_before )); then
            echo "quit test produced new crash reports (${crashes_before} -> ${crashes_after})" >&2
            quit_failures=$((quit_failures + 1))
        fi
        python3 - "${quit_report}" "${quit_failures}" "${quit_max_ms}" "${crashes_before}" "${crashes_after}" "${quit_trace}" <<'PY'
import collections, json, re, sys
trace = open(sys.argv[6]).read().splitlines()
# Each run writes the state it quit in, then how the teardown ended.
states = collections.Counter(line.rsplit(" dispatched=", 1)[0] for line in trace if line.startswith("mode="))
teardowns = [re.match(r"teardown=(\w+) ms=(\d+)", line) for line in trace if line.startswith("teardown=")]
finished = sum(1 for m in teardowns if m and m.group(1) == "done")
dispatched = sum(1 for line in trace if line.endswith("dispatched=true"))
failures = int(sys.argv[2]) + (30 - finished) + (30 - dispatched)
report = {
    "ok": failures == 0,
    "failures": failures,
    "teardownsFinished": finished,
    "teardownMaxMilliseconds": max((int(m.group(2)) for m in teardowns if m), default=None),
    "quitAfterOpenDispatched": dispatched,
    "statesAtQuit": dict(states),
    "maxExitMilliseconds": int(sys.argv[3]),
    "crashReportsBefore": int(sys.argv[4]),
    "crashReportsAfter": int(sys.argv[5]),
    "runsPerMode": 10,
    "modes": ["playing", "paused", "opening"],
}
open(sys.argv[1], "w").write(json.dumps(report, indent=2) + "\n")
print(json.dumps(report))
PY
        json_ok "${quit_report}" > /dev/null || { cat "${quit_report}" >&2; fail "macOS quit tests failed"; }
        pass "macOS quit tests: $(cat "${quit_report}" | tr '\n' ' ')"
    fi

    if want shot; then
        # macOS final screenshot with subtitles.
        local shot_out="${OUT}/mac-shot.json"
        rm -f "${shot_out}"
        open -g -n -a "${app}" --args -veloxSelfTest shot -veloxTestOut "${shot_out}" \
            -veloxTestAssets "${assets}" -veloxTestFile h264_1080p.mov -veloxTestAtMs 1200 \
            -veloxTestSubtitle 1 -veloxTestLabel mac -muteForTesting
        wait_for_file "${shot_out}" 60 || fail "macOS shot timeout"
        cp -f "${assets}/mac.png" "${OUT}/mac.png" 2>/dev/null || fail "missing macOS subtitle screenshot"
        cp -f "${OUT}/mac.png" "${FINAL}/mac.png"
        pass "macOS screenshot written to ${OUT}/mac.png"
    fi

    if want perf; then
        # Performance: 4K HEVC 10-bit 60 s.
        mkdir -p "${PERF_MEDIA}"
        if [[ ! -f "${PERF_MEDIA}/perf4k_hevc10_60s.mov" ]]; then
            echo "==> Generating 4K HEVC 10-bit 60s perf clip..."
            swift "${ROOT_DIR}/scripts/gen-test-media.swift" --out "${PERF_MEDIA}" --perf-only
        fi
        local perf_out="${OUT}/mac-perf.json"
        rm -f "${perf_out}"
        open -g -n -a "${app}" --args -veloxSelfTest perf -veloxTestOut "${perf_out}" \
            -veloxTestFile "${PERF_MEDIA}/perf4k_hevc10_60s.mov" -muteForTesting
        local cpu_log="${OUT}/mac-perf-cpu.txt"
        : > "${cpu_log}"
        for _ in $(seq 1 90); do
            [[ -f "${perf_out}" ]] && break
            local p
            p="$(pgrep -f "${app}/Contents/MacOS/Velox" | tail -n 1 || true)"
            if [[ -n "${p}" ]]; then
                ps -p "${p}" -o %cpu= 2>/dev/null | tr -d ' ' >> "${cpu_log}" || true
                echo "" >> "${cpu_log}"
            fi
            sleep 1
        done
        [[ -f "${perf_out}" ]] || fail "macOS perf scenario timed out"
        json_ok "${perf_out}" > /dev/null || { json_ok "${perf_out}" || true; fail "macOS perf failed"; }
        python3 - "${perf_out}" "${cpu_log}" <<'PY'
import json, sys
data = json.load(open(sys.argv[1]))
cpus = [float(x) for x in open(sys.argv[2]).read().split() if x.strip()]
data["cpuSamples"] = len(cpus)
data["cpuAvgPercent"] = round(sum(cpus) / len(cpus), 1) if cpus else None
data["cpuMaxPercent"] = round(max(cpus), 1) if cpus else None
open(sys.argv[1], "w").write(json.dumps(data, indent=2, ensure_ascii=False))
print("perf:", json.dumps(data, ensure_ascii=False))
PY
        pass "macOS perf results recorded"
    fi

    if want release; then
        # Release builds: macOS signed/verified, simulator and device unsigned.
        echo "==> Building VeloxCore release framework (all slices)..."
        "${ROOT_DIR}/scripts/build-apple.sh" --slice all --profile release
        local rel_mac_dd="${DERIVED_ROOT}/dd-release-mac"
        xcodebuild -project "${ROOT_DIR}/apps/apple/Velox.xcodeproj" -scheme Velox -configuration Release \
            -destination 'platform=macOS' -derivedDataPath "${rel_mac_dd}" ${XCODE_JOBS_ARGS[@]+"${XCODE_JOBS_ARGS[@]}"} \
            ARCHS=arm64 ONLY_ACTIVE_ARCH=YES build > "${LOGS}/build-mac-release.log" 2>&1 || { tail -n 100 "${LOGS}/build-mac-release.log" >&2; fail "macOS Release build failed"; }
        local rel_app="${rel_mac_dd}/Build/Products/Release/Velox.app"
        codesign --verify --deep --strict --verbose=2 "${rel_app}" > "${OUT}/mac-codesign.txt" 2>&1 || { cat "${OUT}/mac-codesign.txt" >&2; fail "codesign verify failed"; }
        if strings "${rel_app}/Contents/MacOS/Velox" | grep -Eq "veloxSelfTest|veloxTestOut|veloxTestFile|veloxProbe|playFile"; then
            fail "Release binary contains debug player test entry"
        fi
        pass "macOS Release codesign verified and debug entry absent"

        xcodebuild -project "${ROOT_DIR}/apps/apple/Velox.xcodeproj" -scheme Velox -configuration Release \
            -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES -derivedDataPath "${DERIVED_ROOT}/dd-release-sim" \
            ${XCODE_JOBS_ARGS[@]+"${XCODE_JOBS_ARGS[@]}"} CODE_SIGNING_ALLOWED=NO build > "${LOGS}/build-sim-release.log" 2>&1 || { tail -n 100 "${LOGS}/build-sim-release.log" >&2; fail "iOS Simulator Release build failed"; }
        xcodebuild -project "${ROOT_DIR}/apps/apple/Velox.xcodeproj" -scheme Velox -configuration Release \
            -destination 'generic/platform=iOS' -derivedDataPath "${DERIVED_ROOT}/dd-release-device" \
            ${XCODE_JOBS_ARGS[@]+"${XCODE_JOBS_ARGS[@]}"} CODE_SIGNING_ALLOWED=NO ARCHS=arm64 ONLY_ACTIVE_ARCH=YES build > "${LOGS}/build-device-release.log" 2>&1 || { tail -n 100 "${LOGS}/build-device-release.log" >&2; fail "iOS device Release build failed"; }
        pass "iOS Simulator and device Release builds succeeded"
        report_warnings "macOS Release" "${LOGS}/build-mac-release.log"
    fi
}

runtime_id_for() {
    local version="$1"
    xcrun simctl list runtimes | sed -n "s/^iOS ${version} .* - //p" | head -n 1
}

device_type() {
    local candidates=("$@")
    local listing
    listing="$(xcrun simctl list devicetypes)"
    local candidate
    for candidate in "${candidates[@]}"; do
        if grep -Fq "${candidate}" <<< "${listing}"; then
            echo "${candidate}"
            return 0
        fi
    done
    return 1
}

SIM_UDID=""
cleanup_sim() {
    if [[ -n "${SIM_UDID}" ]]; then
        bounded 20 xcrun simctl terminate "${SIM_UDID}" io.github.veloxmediastudio.velox >/dev/null 2>&1 || true
        bounded 30 xcrun simctl shutdown "${SIM_UDID}" >/dev/null 2>&1 || true
        bounded 30 xcrun simctl delete "${SIM_UDID}" >/dev/null 2>&1 || true
        SIM_UDID=""
    fi
}

create_sim() {
    local name="$1" type="$2" runtime="$3"
    cleanup_sim
    SIM_UDID="$(xcrun simctl create "${name}" "${type}" "${runtime}")"
    xcrun simctl boot "${SIM_UDID}" >/dev/null
    xcrun simctl bootstatus "${SIM_UDID}" -b >/dev/null 2>&1
}

validate_probes() {
    local out_dir="$1"
    python3 - "${out_dir}/probe.json" "${out_dir}/probes" "${MEDIA}/manifest.json" <<'PY'
import json, sys
from pathlib import Path
try:
    from PIL import Image
except ImportError:
    raise SystemExit("Pillow is required")
probe_path, shots_dir, manifest_path = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
data = json.loads(probe_path.read_text())
assert len(data) >= 30, f"expected at least 30 probes, got {len(data)}"
max_corner = max(max(x["cornerErrors"]) for x in data)
assert max_corner <= 12, f"corner color error {max_corner} > 12"
for x in data:
    if (x.get("expectedFrame") or -1) >= 0 and not x["label"].startswith("fast-"):
        assert x["frame"] == x["expectedFrame"], f"{x['label']}: frame {x['frame']} != {x['expectedFrame']}"
aspects = {
    "basic-h264_1080p.mov-f12": 16/9,
    "basic-hevc10_1080p.mov-f12": 16/9,
    "basic-portrait_90.mov-f12": 1080/1920,
    "basic-ratio_4_3.mov-f12": 4/3,
}
for label, expected_aspect in aspects.items():
    entry = next((x for x in data if x["label"] == label), None)
    assert entry is not None, f"missing {label}"
    w, h = entry["content"][2], entry["content"][3]
    aspect = w / h
    assert abs(aspect - expected_aspect) < 0.04, f"{label}: aspect {aspect:.3f} != {expected_aspect:.3f}"
    sw, sh = entry["screen"]
    if abs(sw / sh - expected_aspect) > 0.05:
        assert w < sw * 0.98 or h < sh * 0.98, f"{label}: expected letterbox/pillarbox bars"
on_imgs = []
for name in ["subtitle-1.png", "subtitle-2.png"]:
    p = shots_dir / name
    assert p.exists(), f"missing {name}"
    on_imgs.append(Image.open(p).convert("RGB"))
off_img = Image.open(shots_dir / "subtitle-off.png").convert("RGB")
sw, sh = off_img.size
x0, x1 = sw // 10, sw * 9 // 10
y0, y1 = sh * 45 // 100, sh
for idx, on in enumerate(on_imgs, 1):
    diff = 0
    for y in range(y0, y1, 4):
        for x in range(x0, x1, 4):
            a, b = on.getpixel((x, y)), off_img.getpixel((x, y))
            if max(abs(a[0]-b[0]), abs(a[1]-b[1]), abs(a[2]-b[2])) > 25:
                diff += 1
    assert diff > 40, f"subtitle track {idx} not visible in screenshot (diff={diff})"
print(f"probes ok: {len(data)} screenshots, max corner error {max_corner}")
PY
}

run_sim_runtime() {
    local version="$1"
    local runtime_id type
    runtime_id="$(runtime_id_for "${version}")"
    [[ -n "${runtime_id}" ]] || fail "iOS ${version} simulator runtime not installed"
    type="$(device_type \
        com.apple.CoreSimulator.SimDeviceType.iPhone-16-Pro \
        com.apple.CoreSimulator.SimDeviceType.iPhone-16 \
        com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro \
        com.apple.CoreSimulator.SimDeviceType.iPhone-17)" || fail "no iPhone simulator device type"
    echo "==> iOS ${version} simulator (${type})"
    create_sim "velox-player-${version//./-}-$$" "${type}" "${runtime_id}"
    local app="${DERIVED_ROOT}/dd-sim/Build/Products/Debug-iphonesimulator/Velox.app"
    xcrun simctl install "${SIM_UDID}" "${app}"
    local container
    container="$(xcrun simctl get_app_container "${SIM_UDID}" io.github.veloxmediastudio.velox data)"
    local sim_out="${OUT}/sim-${version}"
    mkdir -p "${sim_out}"

    if want basic; then
        # Basic scenario with host screenshot probes.
        local probe_dir="${container}/Documents/velox-probe"
        local stop_file="${sim_out}/probe.stop"
        rm -f "${stop_file}" "${container}/Documents/selftest-basic.json"
        xcrun simctl launch "${SIM_UDID}" io.github.veloxmediastudio.velox \
            -veloxSelfTest basic -veloxTestOut selftest-basic.json -muteForTesting -veloxProbe -veloxHideControls \
            > "${sim_out}/launch-basic.log" 2>&1
        python3 "${ROOT_DIR}/scripts/apple-player-probe.py" \
            --probe-dir "${probe_dir}" --out "${sim_out}/probes" --udid "${SIM_UDID}" \
            --stop-file "${stop_file}" --log "${sim_out}/probe.json" > "${sim_out}/probe-server.log" 2>&1 &
        local probe_pid=$!
        if ! wait_for_file "${container}/Documents/selftest-basic.json" 300; then
            touch "${stop_file}"
            wait "${probe_pid}" 2>/dev/null || true
            fail "iOS ${version} basic selftest timed out"
        fi
        touch "${stop_file}"
        wait "${probe_pid}" 2>/dev/null || true
        cp "${container}/Documents/selftest-basic.json" "${sim_out}/selftest-basic.json"
        if ! json_ok "${sim_out}/selftest-basic.json" > /dev/null; then
            json_ok "${sim_out}/selftest-basic.json" || true
            fail "iOS ${version} basic selftest failed"
        fi
        validate_probes "${sim_out}" || fail "iOS ${version} screenshot probes failed"
        pass "iOS ${version} basic: $(json_ok "${sim_out}/selftest-basic.json" | head -c 300)"
        xcrun simctl terminate "${SIM_UDID}" io.github.veloxmediastudio.velox >/dev/null 2>&1 || true
    fi

    if [[ "${version}" == "27.0" ]]; then
        if want bench; then
            # Bench.
            rm -f "${container}/Documents/selftest-bench.json"
            xcrun simctl launch "${SIM_UDID}" io.github.veloxmediastudio.velox \
                -veloxSelfTest bench -veloxTestOut selftest-bench.json -muteForTesting \
                > "${sim_out}/launch-bench.log" 2>&1
            wait_for_file "${container}/Documents/selftest-bench.json" 120 || fail "iOS bench timed out"
            cp "${container}/Documents/selftest-bench.json" "${sim_out}/selftest-bench.json"
            json_ok "${sim_out}/selftest-bench.json" > /dev/null || { json_ok "${sim_out}/selftest-bench.json" || true; fail "iOS bench failed"; }
            pass "iOS bench: $(json_ok "${sim_out}/selftest-bench.json" | head -c 300)"
            xcrun simctl terminate "${SIM_UDID}" io.github.veloxmediastudio.velox >/dev/null 2>&1 || true
        fi

        if want stress; then
            # Stress.
            rm -f "${container}/Documents/selftest-stress.json"
            xcrun simctl launch "${SIM_UDID}" io.github.veloxmediastudio.velox \
                -veloxSelfTest stress -veloxTestOut selftest-stress.json -muteForTesting \
                > "${sim_out}/launch-stress.log" 2>&1
            wait_for_file "${container}/Documents/selftest-stress.json" 300 || fail "iOS stress timed out"
            cp "${container}/Documents/selftest-stress.json" "${sim_out}/selftest-stress.json"
            json_ok "${sim_out}/selftest-stress.json" > /dev/null || { json_ok "${sim_out}/selftest-stress.json" || true; fail "iOS stress failed"; }
            pass "iOS stress: $(json_ok "${sim_out}/selftest-stress.json" | head -c 300)"
            xcrun simctl terminate "${SIM_UDID}" io.github.veloxmediastudio.velox >/dev/null 2>&1 || true
        fi

        if want shutdown; then
            # Shutdown timing.
            rm -f "${container}/Documents/selftest-shutdown.json"
            xcrun simctl launch "${SIM_UDID}" io.github.veloxmediastudio.velox \
                -veloxSelfTest shutdown -veloxTestOut selftest-shutdown.json -muteForTesting \
                > "${sim_out}/launch-shutdown.log" 2>&1
            wait_for_file "${container}/Documents/selftest-shutdown.json" 60 || fail "iOS shutdown timed out"
            cp "${container}/Documents/selftest-shutdown.json" "${sim_out}/selftest-shutdown.json"
            json_ok "${sim_out}/selftest-shutdown.json" > /dev/null || { json_ok "${sim_out}/selftest-shutdown.json" || true; fail "iOS shutdown failed"; }
            pass "iOS shutdown: $(json_ok "${sim_out}/selftest-shutdown.json" | head -c 300)"
            xcrun simctl terminate "${SIM_UDID}" io.github.veloxmediastudio.velox >/dev/null 2>&1 || true
        fi

        # Stale open state, repeated open/close timing, and idle wakeups.
        for scenario in stale cycle wakeups; do
            want "${scenario}" || continue
            rm -f "${container}/Documents/selftest-${scenario}.json"
            xcrun simctl launch "${SIM_UDID}" io.github.veloxmediastudio.velox \
                -veloxSelfTest "${scenario}" -veloxTestOut "selftest-${scenario}.json" -muteForTesting \
                > "${sim_out}/launch-${scenario}.log" 2>&1
            case "${scenario}" in
                stale) wait_timeout=180 ;;
                cycle) wait_timeout=300 ;;
                *) wait_timeout=90 ;;
            esac
            wait_for_file "${container}/Documents/selftest-${scenario}.json" "${wait_timeout}" || fail "iOS ${scenario} timed out"
            cp "${container}/Documents/selftest-${scenario}.json" "${sim_out}/selftest-${scenario}.json"
            json_ok "${sim_out}/selftest-${scenario}.json" > /dev/null || { json_ok "${sim_out}/selftest-${scenario}.json" || true; fail "iOS ${scenario} failed"; }
            pass "iOS ${scenario}: $(json_ok "${sim_out}/selftest-${scenario}.json" | head -c 300)"
            xcrun simctl terminate "${SIM_UDID}" io.github.veloxmediastudio.velox >/dev/null 2>&1 || true
        done

        if want shot; then
            # Final phone portrait + landscape screenshots with subtitles.
            sim_shot() {
                local orientation="$1" dest="$2"; shift 2
                rm -f "${container}/Documents/shot-ready.json" "${container}/Documents/shot-quit"
                local args=(-veloxSelfTest shot -veloxWaitForHost -muteForTesting -uiLang zh-Hans -veloxKeepControls)
                if [[ -n "${orientation}" ]]; then
                    args+=(-veloxOrientation "${orientation}")
                fi
                args+=("$@")
                xcrun simctl launch "${SIM_UDID}" io.github.veloxmediastudio.velox "${args[@]}" > /dev/null 2>&1
                wait_for_file "${container}/Documents/shot-ready.json" 60 || fail "shot ready timeout"
                sleep 0.8
                local kind=video
                [[ " $* " == *" -veloxTestError "* ]] && kind=error
                capture_player_screenshot "${dest}" "${kind}" || fail "player page not captured: ${dest}"
                touch "${container}/Documents/shot-quit"
                sleep 0.5
                xcrun simctl terminate "${SIM_UDID}" io.github.veloxmediastudio.velox >/dev/null 2>&1 || true
                rm -f "${container}/Documents/shot-ready.json"
            }
            sim_shot "" "${OUT}/phone-portrait.png" -veloxTestFile h264_1080p.mov -veloxTestAtMs 1200 -veloxTestSubtitle 1
            sim_shot landscape "${OUT}/phone-landscape.png" -veloxTestFile h264_1080p.mov -veloxTestAtMs 1200 -veloxTestSubtitle 1
            sim_shot landscape "${OUT}/phone-landscape-error.png" -veloxTestError
            cp -f "${OUT}/phone-portrait.png" "${FINAL}/phone-portrait.png"
            cp -f "${OUT}/phone-landscape.png" "${FINAL}/phone-landscape.png"
            cp -f "${OUT}/phone-landscape-error.png" "${FINAL}/phone-landscape-error.png"
            pass "phone portrait/landscape/error screenshots written"
        fi

    fi

    if want unit; then
        # Swift unit tests and iOS UI tests on every supported runtime.
        echo "==> Running Swift unit tests and iOS UI tests on iOS ${version}..."
        local test_dd="${DERIVED_ROOT}/dd-uitests-${version}"
        local results="${OUT}/results/ios-${version}.xcresult"
        rm -rf "${results}"
        rm -rf "${test_dd}"
        xcodebuild -project "${ROOT_DIR}/apps/apple/Velox.xcodeproj" -scheme Velox -configuration Debug \
            -destination "platform=iOS Simulator,id=${SIM_UDID}" ARCHS=arm64 ONLY_ACTIVE_ARCH=YES -derivedDataPath "${test_dd}" \
            ${XCODE_JOBS_ARGS[@]+"${XCODE_JOBS_ARGS[@]}"} CODE_SIGNING_ALLOWED=NO VELOX_TEST_MEDIA_DIR="${MEDIA}" \
            -only-testing:VeloxTests -only-testing:VeloxUITests -resultBundlePath "${results}" test > "${LOGS}/uitests-${version}.log" 2>&1 \
            || { tail -n 160 "${LOGS}/uitests-${version}.log" >&2; fail "Swift unit tests/UI tests failed on iOS ${version}"; }
        pass "Swift unit tests and iOS UI tests passed on iOS ${version}"
    fi

    cleanup_sim
}

run_sim() {
    echo "==> Building iOS Simulator Debug app..."
    local dd="${DERIVED_ROOT}/dd-sim"
    rm -rf "${dd}"
    xcodebuild -project "${ROOT_DIR}/apps/apple/Velox.xcodeproj" -scheme Velox -configuration Debug \
        -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES -derivedDataPath "${dd}" ${XCODE_JOBS_ARGS[@]+"${XCODE_JOBS_ARGS[@]}"} \
        CODE_SIGNING_ALLOWED=NO VELOX_TEST_MEDIA_DIR="${MEDIA}" \
        build > "${LOGS}/build-sim-debug.log" 2>&1 || { tail -n 120 "${LOGS}/build-sim-debug.log" >&2; fail "iOS Simulator Debug build failed"; }

    report_warnings "iOS Simulator Debug" "${LOGS}/build-sim-debug.log"

    local version
    for version in ${RUNTIMES}; do
        run_sim_runtime "${version}"
    done

    if want ipad; then
        # iPad final screenshot (iOS 27.0).
        local runtime_id pad_type
        runtime_id="$(runtime_id_for "27.0")"
        pad_type="$(device_type \
            com.apple.CoreSimulator.SimDeviceType.iPad-Pro-11-inch-M4-16GB \
            com.apple.CoreSimulator.SimDeviceType.iPad-Pro-11-inch-M4 \
            com.apple.CoreSimulator.SimDeviceType.iPad-Air-11-inch-M2 \
            com.apple.CoreSimulator.SimDeviceType.iPad-Pro-11-inch-3rd-generation)" || fail "no iPad simulator device type"
        create_sim "velox-player-ipad-$$" "${pad_type}" "${runtime_id}"
        local app="${DERIVED_ROOT}/dd-sim/Build/Products/Debug-iphonesimulator/Velox.app"
        xcrun simctl install "${SIM_UDID}" "${app}"
        local container
        container="$(xcrun simctl get_app_container "${SIM_UDID}" io.github.veloxmediastudio.velox data)"
        xcrun simctl launch "${SIM_UDID}" io.github.veloxmediastudio.velox \
            -veloxSelfTest shot -veloxTestFile h264_1080p.mov -veloxTestAtMs 1200 -veloxTestSubtitle 1 \
            -veloxWaitForHost -muteForTesting -uiLang zh-Hans -veloxKeepControls > /dev/null 2>&1
        wait_for_file "${container}/Documents/shot-ready.json" 60 || fail "iPad shot timeout"
        sleep 0.8
        capture_player_screenshot "${OUT}/ipad.png" || fail "iPad player page not captured"
        cp -f "${OUT}/ipad.png" "${FINAL}/ipad.png"
        touch "${container}/Documents/shot-quit"
        sleep 0.5
        cleanup_sim
        pass "iPad screenshot written to ${OUT}/ipad.png"
    fi

    if want release; then
        # Release simulator build.
        "${ROOT_DIR}/scripts/build-apple.sh" --slice all --profile release
        xcodebuild -project "${ROOT_DIR}/apps/apple/Velox.xcodeproj" -scheme Velox -configuration Release \
            -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES -derivedDataPath "${DERIVED_ROOT}/dd-release-sim" \
            ${XCODE_JOBS_ARGS[@]+"${XCODE_JOBS_ARGS[@]}"} CODE_SIGNING_ALLOWED=NO build > "${LOGS}/build-sim-release.log" 2>&1 \
            || { tail -n 100 "${LOGS}/build-sim-release.log" >&2; fail "iOS Simulator Release build failed"; }
        pass "iOS Simulator Release build succeeded"
        report_warnings "iOS Simulator Release" "${LOGS}/build-sim-release.log"
    fi
}

trap cleanup_sim EXIT INT TERM

case "${TARGET}" in
    mac) run_mac ;;
    sim) run_sim ;;
    all) run_mac; run_sim ;;
esac

echo "All requested Apple player tests passed. Outputs in ${OUT}"
