#!/usr/bin/env bash
# Builds, checks and uploads the iPhone and iPad release.
#
#   release-ios.sh archive [--team ID] [--bundle-id ID] [--without-tmdb] [--allow-provisioning-updates]
#   release-ios.sh check   [--bundle-id ID] [--without-tmdb]
#   release-ios.sh upload  --conf asc.conf --yes
#
# The team comes from --team or VELOX_TEAM. The TMDB key comes from
# Config/Local.xcconfig or the VELOX_TMDB_KEY environment variable; it is never
# printed. Everything is written below build/release of this checkout.
# Without --allow-provisioning-updates nothing is created in the developer
# account: signing uses the certificates and profiles already on this Mac.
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
conf="${VELOX_ASC_CONF:-}"
without_tmdb=0
provisioning=0
yes=0
while [ $# -gt 0 ]; do
    case "$1" in
        --team) team="${2:?--team needs a value}"; shift 2 ;;
        --bundle-id) bundle="${2:?--bundle-id needs a value}"; shift 2 ;;
        --conf) conf="${2:?--conf needs a file}"; shift 2 ;;
        --without-tmdb) without_tmdb=1; shift ;;
        --allow-provisioning-updates) provisioning=1; shift ;;
        --yes) yes=1; shift ;;
        *) usage ;;
    esac
done

check() {
    local tmdb=()
    [ "$without_tmdb" = 0 ] || tmdb=(--without-tmdb)
    python3 "${ROOT}/apps/apple/scripts/check-ios-archive.py" "$ARCHIVE" --bundle-id "$bundle" ${tmdb[@]+"${tmdb[@]}"}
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
    if [ "$without_tmdb" = 1 ]; then
        settings+=(VELOX_TMDB_KEY=)
    elif ! xcodebuild -showBuildSettings "${settings[@]}" 2>/dev/null \
        | grep -E '^ *VELOX_TMDB_KEY = [^ ]' >/dev/null; then
        echo "No TMDB key (Config/Local.xcconfig or VELOX_TMDB_KEY). Pass --without-tmdb to build without it." >&2
        exit 1
    fi

    rm -rf "$ARCHIVE"
    local log="${OUT}/archive.log" status=0
    xcodebuild archive "${settings[@]}" -archivePath "$ARCHIVE" -jobs 4 > "$log" 2>&1 || status=$?
    # The build log lists build settings, the key among them.
    sed -i '' '/VELOX_TMDB/d' "$log"
    if [ "$status" != 0 ]; then
        grep -E 'error:|ARCHIVE FAILED' "$log" | head -20 >&2 || true
        echo "Archive failed; full log: $log" >&2
        exit 1
    fi
    echo "Archived: $ARCHIVE"
}

conf_value() {
    sed -n "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*//p" "$conf" | head -1 | tr -d "\"' \r"
}

upload() {
    [ "$yes" = 1 ] || { echo "upload sends the archive to App Store Connect; pass --yes to do it." >&2; exit 2; }
    [ -f "$conf" ] || { echo "Give the file with KEY_ID and ISSUER_ID with --conf or VELOX_ASC_CONF." >&2; exit 2; }
    local key_id issuer key_file
    key_id="$(conf_value KEY_ID)"
    issuer="$(conf_value ISSUER_ID)"
    key_file="${HOME}/.appstoreconnect/private_keys/AuthKey_${key_id}.p8"
    [ -n "$key_id" ] && [ -n "$issuer" ] || { echo "KEY_ID or ISSUER_ID is missing." >&2; exit 2; }
    [ -f "$key_file" ] || { echo "The key file for KEY_ID is not in ~/.appstoreconnect/private_keys." >&2; exit 2; }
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
    xcodebuild -exportArchive -archivePath "$ARCHIVE" -exportOptionsPlist "$options" \
        -exportPath "${OUT}/export" -allowProvisioningUpdates \
        -authenticationKeyPath "$key_file" -authenticationKeyID "$key_id" \
        -authenticationKeyIssuerID "$issuer" 2>&1 \
        | sed -e "s/${key_id}/<key id>/g" -e "s/${issuer}/<issuer>/g"
}

case "$command" in
    archive) archive ;;
    check) check ;;
    upload) upload ;;
    *) usage ;;
esac
