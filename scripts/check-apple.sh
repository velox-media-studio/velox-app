#!/bin/bash
# Builds and tests the Apple app on this Mac. CI does not use Mac runners, so
# run this before merging a change to the app.
#
# Usage: scripts/check-apple.sh [build|test|ui|all] [--ios 18.5|27.0]
#        scripts/check-apple.sh ui [TestClass[/testName] ...] [--changed]
#
# Names after "ui" run only those UI tests. --changed picks them from what the
# committed changes since public/main (or origin/main) touch.
#
# Variables named TEST_RUNNER_* reach the tests, without that prefix, through
# xcodebuild. Many UI tests skip themselves without their media folders.
#
# Everything is written to build/check-apple/. The simulators it uses are
# created for this run, named velox-check-<pid>-*, and deleted on exit.
# Only one simulator runs on the machine at a time: each is used while holding
# /private/tmp/velox-sim.lock. Building happens outside the lock.
set -u

usage() {
    echo "usage: $0 [build|test|ui|all] [--ios 18.5|27.0]" >&2
    echo "       $0 ui [TestClass[/testName] ...] [--changed]" >&2
    exit 2
}

MODE=all
IOS_VERSION=27.0
SELECTED=()
CHANGED=0
while [ $# -gt 0 ]; do
    case "$1" in
        build|test|ui|all) MODE="$1" ;;
        --ios) [ $# -ge 2 ] || usage; IOS_VERSION="$2"; shift ;;
        --changed) CHANGED=1 ;;
        -*) usage ;;
        *UITests | *UITests/*) [ "$MODE" = ui ] || usage; SELECTED+=("$1") ;;
        *) usage ;;
    esac
    shift
done
[ "$CHANGED" -eq 0 ] || [ "$MODE" = ui ] || usage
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
# Which UI tests look at which part of the app. Anything else under apps/apple
# or crates runs them all.
classes_for() { # changed-path
    case "$1" in
        apps/apple/VeloxUITests/UITest*) echo all ;;
        apps/apple/VeloxUITests/*UITests.swift) basename "$1" .swift ;;
        apps/apple/Velox/Features/Player/* | apps/apple/Sources/VeloxPlayer/*)
            echo PlayerUITests PlayerAdjustUITests PlayerFinishUITests PlayerInfoUITests \
                PlayerPictureUITests PlayerSoundSubtitleUITests PlayerUprightUITests ;;
        apps/apple/Velox/Features/Library/* | apps/apple/Velox/Features/Detail/* | apps/apple/Velox/Features/Series/*)
            echo LibraryUITests VeloxUITests ;;
        apps/apple/Velox/Features/Search/*) echo SearchUITests ;;
        apps/apple/Velox/Features/Settings/*) echo SettingsUITests ;;
        apps/apple/Velox/Features/Sources/*) echo SourcesUITests ;;
        apps/apple/Velox/Features/AddSource/*) echo AddSourceUITests NearbyUITests ;;
        *.md) ;;
        apps/apple/* | crates/*) echo all ;;
    esac
}

if [ "$CHANGED" -eq 1 ]; then
    base=public/main
    git -C "$ROOT" rev-parse -q --verify "$base" >/dev/null || base=origin/main
    paths="$(git -C "$ROOT" diff --name-only "$base...")" || exit 2
    picked="$(while IFS= read -r path; do classes_for "$path"; done <<<"$paths" | tr ' ' '\n' | sort -u)"
    if grep -qx all <<<"$picked"; then
        echo "==> --changed: running every UI test"
        SELECTED=()
    else
        while IFS= read -r name; do
            [ -n "$name" ] && SELECTED+=("$name")
        done <<<"$picked"
        if [ ${#SELECTED[@]} -eq 0 ]; then
            echo "==> --changed: nothing since $base has UI tests to run"
            exit 0
        fi
        echo "==> --changed: ${SELECTED[*]}"
    fi
fi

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
SIMULATOR_COUNT=0
PHONE_UDID=""
PHONE_SUSPECT=0
BUILT_TESTS=0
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
        report_waits
    fi
    [ "$status" -eq 0 ] && [ "$FAILED" -ne 0 ] && status=1
    exit "$status"
}
# Where a run's time went: the slowest tests, and how often XCTest gave up
# waiting for the app to go idle, which costs a minute or more each time.
report_waits() {
    local slow missed
    slow="$(cat "$LOGS"/*.log 2>/dev/null \
        | sed -n "s/^Test Case '-\[\(.*\)\]' [a-z]* (\([0-9.]*\) seconds).*/\2 \1/p" \
        | sort -rn | head -n 10)"
    [ -n "$slow" ] || return 0
    echo
    echo "Slowest tests (seconds)"
    printf '%s\n' "$slow" | sed 's/^/  /'
    missed="$(cat "$LOGS"/*.log 2>/dev/null | grep -c 'not received')"
    echo "Idle or animation notifications not received: $missed"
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

# Like `simctl bootstatus -b`, which can wait for ever: on iOS 27.0 the
# CoreSimulatorBridge inside a new simulator sometimes deadlocks in
# NanoRegistry. End that one process, of this simulator only, and launchd_sim
# starts another.
wait_for_boot() { # udid log
    local udid="$1" log="$2" start=$SECONDS waited sim bridge sample_file status
    "$TIMEOUT" -k 30 300 xcrun simctl bootstatus "$udid" -b >>"$log" 2>&1 &
    CHILD=$!
    while kill -0 "$CHILD" 2>/dev/null; do
        sleep 5
        waited=$((SECONDS - start))
        [ "$waited" -ge 45 ] && [ $((waited % 15)) -lt 5 ] || continue
        sim="$(ps -Ao pid=,command= | awk -v u="$udid" '$2=="launchd_sim" && index($0,u){print $1}')"
        [ -n "$sim" ] || continue
        bridge="$(ps -Ao pid=,ppid=,command= \
            | awk -v p="$sim" '$2==p && $3=="/usr/libexec/CoreSimulatorBridge"{print $1}')"
        [ -n "$bridge" ] || continue
        sample_file="$OUT/bridge-sample.$$"
        "$TIMEOUT" -k 5 30 sample "$bridge" 2 -file "$sample_file" >/dev/null 2>&1
        if grep -q NRPairedDeviceRegistry "$sample_file" 2>/dev/null; then
            echo "    ${waited}s: CoreSimulatorBridge $bridge is stuck in NanoRegistry, ending it" | tee -a "$log"
            kill "$bridge"
        fi
        rm -f "$sample_file"
    done
    wait "$CHILD"
    status=$?
    CHILD=""
    return "$status"
}

# Booted and able to open an app. The app is closed again: one left in front
# never goes idle, and the first test waits two minutes for it.
usable() { # udid
    "$TIMEOUT" -k 5 60 xcrun simctl list devices | grep "$1" | grep -q Booted \
        && "$TIMEOUT" -k 5 60 xcrun simctl launch "$1" com.apple.Preferences >/dev/null 2>&1 \
        && "$TIMEOUT" -k 5 60 xcrun simctl terminate "$1" com.apple.Preferences >/dev/null 2>&1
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
        SIMULATOR_COUNT=$((SIMULATOR_COUNT + 1))
        name="velox-check-$$-$1-$SIMULATOR_COUNT"
        # Remember the name first, so an interrupt during creation still cleans up.
        SIMULATORS+=("$name")
        echo "==> boot $1 simulator (iOS $IOS_VERSION), attempt $attempt"
        if UDID="$("$TIMEOUT" -k 5 60 xcrun simctl create "$name" \
                "com.apple.CoreSimulator.SimDeviceType.$2" "$runtime" 2>>"$LOGS/boot-$1.log")" \
            && wait_for_boot "$UDID" "$LOGS/boot-$1.log" && usable "$UDID"; then
            record PASS $((SECONDS - start)) "boot-$1"
            return 0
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
    PHONE_UDID=""
}

# The one iPhone simulator of this run, kept from group to group and replaced
# only when it no longer works after a failed step.
phone() {
    if [ -n "$PHONE_UDID" ]; then
        UDID="$PHONE_UDID"
        [ "$PHONE_SUSPECT" -eq 1 ] || return 0
        PHONE_SUSPECT=0
        usable "$UDID" && return 0
        echo "==> the iPhone simulator no longer answers, replacing it"
        release_simulator
    fi
    PHONE_SUSPECT=0
    simulator phone "$PHONE" || return 1
    PHONE_UDID="$UDID"
}

build_ios_tests() {
    [ "$BUILT_TESTS" -eq 0 ] || return 0
    xcb build-ios-tests 1800 -configuration Debug \
        -destination 'generic/platform=iOS Simulator' \
        ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO build-for-testing || return
    BUILT_TESTS=1
}

ui_test() { # log-name seconds test-identifier...
    local name="$1" limit="$2" test only=()
    shift 2
    for test in "$@"; do only+=("-only-testing:$test"); done
    xcb "$name" "$limit" -configuration Debug -destination "platform=iOS Simulator,id=$UDID" \
        -parallel-testing-enabled NO -test-timeouts-enabled YES \
        -maximum-test-execution-time-allowance 480 "${only[@]}" \
        -resultBundlePath "$RESULTS/$name.xcresult" CODE_SIGNING_ALLOWED=NO test-without-building
}

phone_test() { # log-name seconds test-identifier...
    phone || return 1
    ui_test "$@" || PHONE_SUSPECT=1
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
    phone_test test-ios 900 VeloxTests
    # "all" keeps the simulator for the UI tests.
    [ "$MODE" = all ] || release_simulator
}

# Tests that skip themselves on a phone.
PAD_TESTS=(VeloxUITests/VeloxUITests/testPadLandscapeHidesAndRestoresSidebar
    VeloxUITests/LibraryUITests/testPadSidebarSwitchingKeepsThePlace)

run_ui() {
    local name test phone_only=() pad_only=()
    build_ios_tests || return
    if [ ${#SELECTED[@]} -eq 0 ]; then
        phone_test ui-behaviour 1800 VeloxUITests/VeloxUITests
        phone_test ui-appearance 1500 VeloxUITests/AppearanceUITests
        phone_test ui-screenshots 900 VeloxUITests/ScreenshotUITests
        pad_only=("${PAD_TESTS[@]}")
    else
        for name in "${SELECTED[@]}"; do
            phone_only+=("VeloxUITests/$name")
            for test in "${PAD_TESTS[@]}"; do
                case "$test/" in "VeloxUITests/$name/"*) pad_only+=("$test") ;; esac
            done
        done
        phone_test ui-selected 5400 "${phone_only[@]}"
    fi
    release_simulator
    [ ${#pad_only[@]} -gt 0 ] || return 0
    if simulator pad "$PAD"; then
        ui_test ui-ipad-sidebar 900 "${pad_only[@]}"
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
