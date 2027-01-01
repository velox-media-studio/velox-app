#!/bin/bash
# Builds and tests the Apple app on this Mac. CI does not use Mac runners, so
# run this before merging a change to the app.
#
# Usage: scripts/check-apple.sh [build|test|ui|all] [--ios 18.5|27.0]
#
# Everything is written to build/check-apple/. The simulators it uses are
# created for this run, named velox-check-<pid>-*, and deleted on exit.
# Only one simulator runs on the machine at a time: each is used while holding
# /private/tmp/velox-sim.lock. Building happens outside the lock.
set -u

usage() {
    echo "usage: $0 [build|test|ui|all] [--ios 18.5|27.0]" >&2
    exit 2
}

MODE=all
IOS_VERSION=27.0
while [ $# -gt 0 ]; do
    case "$1" in
        build|test|ui|all) MODE="$1" ;;
        --ios) [ $# -ge 2 ] || usage; IOS_VERSION="$2"; shift ;;
        *) usage ;;
    esac
    shift
done
case "$IOS_VERSION" in
    27.0) PHONE=iPhone-17; PAD=iPad-Pro-11-inch-M5-12GB ;;
    18.5) PHONE=iPhone-16; PAD=iPad-Pro-11-inch-M4-8GB ;;
    *) usage ;;
esac

TIMEOUT="$(command -v timeout || command -v gtimeout)" || {
    echo "error: 'timeout' not found (brew install coreutils)" >&2
    exit 2
}

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/build/check-apple"
DERIVED="$OUT/derived"
LOGS="$OUT/logs"
RESULTS="$OUT/results"
rm -rf "$LOGS" "$RESULTS"
mkdir -p "$LOGS" "$RESULTS"

# A fresh clone has neither libmpv nor the core. Fetch and build whatever is
# missing and skip what is present. build-apple.sh does not run again after
# that: rerun it by hand after changing the Rust core.
ensure_apple_inputs() {
    local frameworks="$ROOT/apps/apple/Frameworks"
    if [ -d "$frameworks/Libmpv.xcframework" ] && [ -d "$frameworks/MoltenVK.xcframework" ]; then
        echo "==> libmpv is present, skipping scripts/fetch-mpv.sh apple"
    else
        echo "==> libmpv is missing, running scripts/fetch-mpv.sh apple"
        "$ROOT/scripts/fetch-mpv.sh" apple || { echo "error: fetch-mpv.sh apple failed" >&2; exit 1; }
    fi
    if [ -d "$frameworks/VeloxCore.xcframework" ] && [ -f "$ROOT/apps/apple/Generated/velox_ffi.swift" ]; then
        echo "==> core and Swift bindings are present, skipping scripts/build-apple.sh"
    else
        echo "==> core and Swift bindings are missing, running scripts/build-apple.sh"
        "$ROOT/scripts/build-apple.sh" || { echo "error: build-apple.sh failed" >&2; exit 1; }
    fi
}
ensure_apple_inputs

SUMMARY=()
FAILED=0
CHILD=""
SIMULATORS=()
UDID=""
SIM_LOCK=/private/tmp/velox-sim.lock
LOCK_PID=""
LOCK_MARK="$OUT/lock-held.$$"

# lockf holds the lock for as long as a helper runs; the helper stops when the
# marker is removed or this script is gone.
lock_simulators() {
    local start=$SECONDS
    /usr/bin/lockf -s -k -t 0 "$SIM_LOCK" true \
        || echo "==> waiting for the simulator lock ($SIM_LOCK); another run is using a simulator"
    rm -f "$LOCK_MARK"
    # shellcheck disable=SC2016
    /usr/bin/lockf -k -t 3000 "$SIM_LOCK" /bin/sh -c \
        ': >"$1"; while [ -e "$1" ] && kill -0 "$2" 2>/dev/null; do sleep 1; done' \
        sh "$LOCK_MARK" "$$" &
    LOCK_PID=$!
    while [ ! -e "$LOCK_MARK" ]; do
        if ! kill -0 "$LOCK_PID" 2>/dev/null; then
            LOCK_PID=""
            record FAIL $((SECONDS - start)) simulator-lock
            return 1
        fi
        sleep 1
    done
}

unlock_simulators() {
    [ -n "$LOCK_PID" ] || return 0
    if [ -e "$LOCK_MARK" ]; then
        rm -f "$LOCK_MARK"
    else
        kill "$LOCK_PID" 2>/dev/null
    fi
    wait "$LOCK_PID" 2>/dev/null
    LOCK_PID=""
}

# A run that was killed outright cannot delete its simulator. Remove those whose
# script is no longer running.
delete_leftovers() {
    local name pid
    while read -r name; do
        [ -n "$name" ] || continue
        pid="${name#velox-check-}"
        pid="${pid%%-*}"
        kill -0 "$pid" 2>/dev/null && continue
        "$TIMEOUT" -k 5 60 xcrun simctl delete "$name" >/dev/null 2>&1
    done <<<"$("$TIMEOUT" -k 5 60 xcrun simctl list devices \
        | sed -n 's/^ *\(velox-check-[0-9][0-9a-z-]*\) (.*/\1/p')"
}

delete_simulators() {
    local name
    for name in ${SIMULATORS[@]+"${SIMULATORS[@]}"}; do
        "$TIMEOUT" -k 5 60 xcrun simctl shutdown "$name" >/dev/null 2>&1
        "$TIMEOUT" -k 5 60 xcrun simctl delete "$name" >/dev/null 2>&1 \
            || echo "warning: could not delete simulator $name" >&2
    done
    SIMULATORS=()
}

finish() {
    local status=$?
    trap - EXIT
    trap '' INT TERM HUP
    if [ -n "$CHILD" ]; then
        kill -TERM "$CHILD" 2>/dev/null
        wait "$CHILD" 2>/dev/null
    fi
    delete_simulators
    unlock_simulators
    if [ ${#SUMMARY[@]} -gt 0 ]; then
        echo
        echo "Summary (logs in $LOGS)"
        printf '  %s\n' "${SUMMARY[@]}"
    fi
    [ "$status" -eq 0 ] && [ "$FAILED" -ne 0 ] && status=1
    exit "$status"
}
trap finish EXIT
trap 'record FAIL $SECONDS interrupted; exit 130' INT
trap 'record FAIL $SECONDS interrupted; exit 143' TERM
trap 'record FAIL $SECONDS interrupted; exit 129' HUP

record() { # result seconds name
    SUMMARY+=("$(printf '%-4s %5ss  %s' "$1" "$2" "$3")")
    [ "$1" = PASS ] || FAILED=1
}

# Runs one command with a time limit, logging to a file. It runs in the
# background so that an interrupt is handled at once.
step() { # log-name seconds command...
    local name="$1" limit="$2" start=$SECONDS status
    shift 2
    echo "==> $name"
    "$TIMEOUT" -k 30 "$limit" nice -n 10 "$@" >"$LOGS/$name.log" 2>&1 &
    CHILD=$!
    wait "$CHILD"
    status=$?
    CHILD=""
    if [ "$status" -eq 0 ]; then
        record PASS $((SECONDS - start)) "$name"
    else
        record FAIL $((SECONDS - start)) "$name"
        echo "    failed with status $status; last lines of $LOGS/$name.log:" >&2
        grep -E "error:|failed|TEST .*FAILED|BUILD FAILED" "$LOGS/$name.log" | tail -n 15 >&2
    fi
    return "$status"
}

xcb() { # log-name seconds args...
    local name="$1" limit="$2"
    shift 2
    step "$name" "$limit" xcodebuild -project "$ROOT/apps/apple/Velox.xcodeproj" -scheme Velox \
        -derivedDataPath "$DERIVED" -jobs 4 "$@"
}

# Creates and boots a simulator, leaving its identifier in UDID. A busy Mac
# sometimes fails to boot one, so a failed attempt starts over with a new one.
simulator() { # kind device-type
    local start attempt name
    local runtime="com.apple.CoreSimulator.SimRuntime.iOS-${IOS_VERSION/./-}"
    lock_simulators || return 1
    delete_leftovers
    start=$SECONDS
    for attempt in 1 2 3; do
        name="velox-check-$$-$1-$attempt"
        # Remember the name first, so an interrupt during creation still cleans up.
        SIMULATORS+=("$name")
        echo "==> boot $1 simulator (iOS $IOS_VERSION), attempt $attempt"
        if UDID="$("$TIMEOUT" -k 5 60 xcrun simctl create "$name" \
                "com.apple.CoreSimulator.SimDeviceType.$2" "$runtime" 2>>"$LOGS/boot-$1.log")"; then
            "$TIMEOUT" -k 30 900 xcrun simctl bootstatus "$UDID" -b >>"$LOGS/boot-$1.log" 2>&1 &
            CHILD=$!
            if wait "$CHILD"; then
                CHILD=""
                record PASS $((SECONDS - start)) "boot-$1"
                return 0
            fi
            CHILD=""
        fi
        delete_simulators
    done
    record FAIL $((SECONDS - start)) "boot-$1"
    tail -n 5 "$LOGS/boot-$1.log" >&2
    return 1
}

release_simulator() {
    delete_simulators
    unlock_simulators
}

build_ios_tests() {
    xcb build-ios-tests 1800 -configuration Debug \
        -destination 'generic/platform=iOS Simulator' \
        ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO build-for-testing
}

ui_test() { # log-name seconds test-identifier
    xcb "$1" "$2" -configuration Debug -destination "platform=iOS Simulator,id=$UDID" \
        -parallel-testing-enabled NO -test-timeouts-enabled YES \
        -maximum-test-execution-time-allowance 600 -only-testing:"$3" \
        -resultBundlePath "$RESULTS/$1.xcresult" CODE_SIGNING_ALLOWED=NO test-without-building
}

run_build() {
    local config
    for config in Debug Release; do
        xcb "build-ios-simulator-$config" 1200 -configuration "$config" \
            -destination 'generic/platform=iOS Simulator' \
            ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO build
        xcb "build-macos-$config" 1200 -configuration "$config" \
            -destination 'platform=macOS,arch=arm64' CODE_SIGNING_ALLOWED=NO build
    done
    # A real device compiles code that the simulator leaves out.
    xcb build-ios-device-Release 1200 -configuration Release \
        -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO build
}

run_test() {
    # The Mac tests run inside the app, which shows no window while they do.
    xcb test-macos 900 -configuration Debug -destination 'platform=macOS,arch=arm64' \
        -only-testing:VeloxTests -resultBundlePath "$RESULTS/test-macos.xcresult" test
    build_ios_tests || return
    if simulator phone-unit "$PHONE"; then
        ui_test test-ios 900 VeloxTests
    fi
    release_simulator
}

run_ui() {
    build_ios_tests || return
    if simulator phone "$PHONE"; then
        ui_test ui-behaviour 1800 VeloxUITests/VeloxUITests
        ui_test ui-appearance 1500 VeloxUITests/AppearanceUITests
        ui_test ui-screenshots 900 VeloxUITests/ScreenshotUITests
    fi
    release_simulator
    # The sidebar test skips itself on a phone.
    if simulator pad "$PAD"; then
        ui_test ui-ipad-sidebar 900 VeloxUITests/VeloxUITests/testPadLandscapeHidesAndRestoresSidebar
    fi
    release_simulator
}

case "$MODE" in
    build) run_build ;;
    test) run_test ;;
    ui) run_ui ;;
    all) run_build; run_test; run_ui ;;
esac
exit 0
