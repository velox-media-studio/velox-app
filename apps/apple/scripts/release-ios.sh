#!/usr/bin/env bash
# Builds, checks and uploads the iPhone and iPad release.
#
#   release-ios.sh archive [--team ID] [--bundle-id ID] [--allow-provisioning-updates]
#   release-ios.sh check   [--bundle-id ID]
#   release-ios.sh upload  --yes
#
# The team comes from --team or VELOX_TEAM. Everything is written below
# build/release of this checkout.
# Without --allow-provisioning-updates nothing is created in the developer
# account: signing uses the certificates and profiles already on this Mac.
# upload signs with the account signed in to Xcode and may make the store profile.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
OUT="${ROOT}/build/release"
ARCHIVE="${OUT}/Velox.xcarchive"
PROJECT="${ROOT}/apps/apple/Velox.xcodeproj"

usage() { sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }

[ $# -ge 1 ] || usage
command="$1"
shift

team="${VELOX_TEAM:-}"
bundle="io.github.veloxmediastudio.velox"
provisioning=0
yes=0
while [ $# -gt 0 ]; do
    case "$1" in
        --team) team="${2:?--team needs a value}"; shift 2 ;;
        --bundle-id) bundle="${2:?--bundle-id needs a value}"; shift 2 ;;
        --allow-provisioning-updates) provisioning=1; shift ;;
        --yes) yes=1; shift ;;
        *) usage ;;
    esac
done

check() {
    python3 "${ROOT}/apps/apple/scripts/check-ios-archive.py" "$ARCHIVE" --bundle-id "$bundle"
}

archive() {
    [ -n "$team" ] || { echo "Give the development team with --team or VELOX_TEAM." >&2; exit 2; }
    mkdir -p "$OUT"
    python3 "${ROOT}/apps/apple/scripts/generate-strings.py" >/dev/null
    python3 "${ROOT}/apps/apple/scripts/generate-licenses.py" --check

    local settings=(
        -project "$PROJECT" -scheme Velox -configuration Release
        -destination 'generic/platform=iOS' -derivedDataPath "${OUT}/DerivedData"
        DEVELOPMENT_TEAM="$team" CODE_SIGN_STYLE=Automatic "CODE_SIGN_IDENTITY=Apple Development"
        PRODUCT_BUNDLE_IDENTIFIER="$bundle"
        CURRENT_PROJECT_VERSION="$(date +%y%m%d.%H%M)"
        DEBUG_INFORMATION_FORMAT=dwarf-with-dsym VELOX_PLAYBACK_RECORD=NO
    )
    [ "$provisioning" = 0 ] || settings+=(-allowProvisioningUpdates)
    rm -rf "$ARCHIVE"
    local log="${OUT}/archive.log" status=0
    xcodebuild archive "${settings[@]}" -archivePath "$ARCHIVE" -jobs 4 > "$log" 2>&1 || status=$?
    if [ "$status" != 0 ]; then
        grep -E 'error:|ARCHIVE FAILED' "$log" | head -20 >&2 || true
        echo "Archive failed; full log: $log" >&2
        exit 1
    fi
    echo "Archived: $ARCHIVE"
}

# The export signs and uploads with the account signed in to Xcode: an API key
# without access to cloud signing cannot make the App Store profile.
upload() {
    [ "$yes" = 1 ] || { echo "upload sends the archive to App Store Connect; pass --yes to do it." >&2; exit 2; }
    # Only a release that passes every check goes out.
    bundle="io.github.veloxmediastudio.velox"
    check

    local options="${OUT}/ExportOptions.plist"
    cat > "$options" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>method</key>
    <string>app-store-connect</string>
    <key>destination</key>
    <string>upload</string>
    <key>signingStyle</key>
    <string>automatic</string>
    <key>uploadSymbols</key>
    <true/>
    <key>manageAppVersionAndBuildNumber</key>
    <false/>
</dict>
</plist>
PLIST
    # Only system tools on PATH: the export calls rsync by name, and another
    # rsync than the system one fails with "Copy failed".
    PATH=/usr/bin:/bin:/usr/sbin:/sbin xcodebuild -exportArchive -archivePath "$ARCHIVE" \
        -exportOptionsPlist "$options" -exportPath "${OUT}/export" -allowProvisioningUpdates 2>&1 \
        | sed -E 's/[^[:space:]"<>]+@[^[:space:]"<>]+\.[A-Za-z]+/<email>/g'
}

case "$command" in
    archive) archive ;;
    check) check ;;
    upload) upload ;;
    *) usage ;;
esac
