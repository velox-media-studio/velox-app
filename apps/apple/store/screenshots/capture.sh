#!/bin/bash
# Takes the raw screenshots and the App Review recording on simulators of its
# own, against an SMB share on this computer with made-up films.
#
#   capture.sh DERIVED OUT JOB...
#
# DERIVED: from `xcodebuild build-for-testing`, scheme Velox, for the simulator.
# JOB: iphone:en, iphone:zh, ipad:en, ipad:zh (screenshots) or record.
# Needs SMBSERVER (a Python that has impacket, and its smbserver.py, as two
# words), LIBRARY_EN and LIBRARY_ZH (folders of videos to share).
# One simulator at a time: run it under the machine's simulator lock.
set -u
derived="$1" out="$2"
shift 2
apple="$(cd "$(dirname "$0")/../.." && pwd)"
: "${SMBSERVER:?}" "${LIBRARY_EN:?}" "${LIBRARY_ZH:?}"
runtime="${RUNTIME:-com.apple.CoreSimulator.SimRuntime.iOS-27-2}"
udid="" pids=""

stop_servers() {
    for pid in $pids; do kill "$pid" 2>/dev/null; done
    pids=""
}
drop_device() {
    [ -n "$udid" ] || return 0
    timeout 60 xcrun simctl shutdown "$udid" >/dev/null 2>&1
    timeout 60 xcrun simctl delete "$udid" >/dev/null 2>&1
    udid=""
}
trap 'stop_servers; drop_device' EXIT

serve() { # language
    local library="$LIBRARY_EN" nas="Home NAS" other="Media Box"
    if [ "$1" = zh ]; then library="$LIBRARY_ZH" nas="家里的 NAS" other="书房电脑"; fi
    stop_servers
    # shellcheck disable=SC2086
    $SMBSERVER -smb2support -ip 127.0.0.1 -port 14455 -username demo -password lantern-42 \
        demo "$library" >"$out/smb.log" 2>&1 &
    pids="$!"
    dns-sd -P "$nas" _smb._tcp local 14455 home-nas.local 127.0.0.1 >/dev/null 2>&1 &
    pids="$pids $!"
    dns-sd -P "$other" _webdav._tcp local 80 media-box.local 192.168.1.31 >/dev/null 2>&1 &
    pids="$pids $!"
    sleep 2
}

new_device() { # iphone|ipad
    local type=com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro-Max
    [ "$1" = ipad ] && type=com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13-inch-M5-12GB
    drop_device
    udid="$(timeout 60 xcrun simctl create velox-store "$type" "$runtime")"
    timeout 60 xcrun simctl boot "$udid"
    timeout 300 xcrun simctl bootstatus "$udid" -b >/dev/null
    xcrun simctl ui "$udid" appearance dark
    xcrun simctl status_bar "$udid" override --time "9:41" --batteryState charged \
        --batteryLevel 100 --wifiBars 3 --cellularBars 4
}

run_test() { # test language shots-folder
    rm -rf "$3/result.xcresult"
    TEST_RUNNER_VELOX_STORE_LANG="$2" TEST_RUNNER_VELOX_SHOTS="$3" \
        nice -n 10 timeout 900 xcodebuild -project "$apple/Velox.xcodeproj" -scheme Velox \
        -derivedDataPath "$derived" -destination "id=$udid" -resultBundlePath "$3/result.xcresult" \
        "-only-testing:VeloxUITests/StoreShotUITests/$1" test-without-building >"$3/test.log" 2>&1
    local code=$?
    echo "$1 $2: exit $code"
    [ $code = 0 ] || grep -E "error:|failed" "$3/test.log" | head -12
    return $code
}

failed=0
for job in "$@"; do
    if [ "$job" = record ]; then
        shots="$out/recording"
        mkdir -p "$shots"
        rm -f "$shots/start" "$shots/stop" "$shots/full.mp4"
        serve en
        new_device iphone
        (
            until [ -f "$shots/start" ]; do sleep 0.3; done
            xcrun simctl io "$udid" recordVideo --codec=h264 --force "$shots/full.mp4" &
            recorder=$!
            until [ -f "$shots/stop" ]; do sleep 0.3; done
            kill -INT "$recorder"
            wait "$recorder"
        ) >"$shots/record.log" 2>&1 &
        watcher=$!
        run_test testReviewRecording en "$shots" || failed=1
        touch "$shots/start" "$shots/stop"
        wait "$watcher"
    else
        device="${job%:*}" language="${job#*:}"
        locale=en-US
        [ "$language" = zh ] && locale=zh-Hans
        shots="$out/raw/$device/$locale"
        mkdir -p "$shots"
        serve "$language"
        new_device "$device"
        run_test testScreenshots "$language" "$shots" || failed=1
    fi
    drop_device
done
exit $failed
