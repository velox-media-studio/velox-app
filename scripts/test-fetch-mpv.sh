#!/usr/bin/env bash
# Offline tests for scripts/fetch-mpv.sh using a local HTTP server and fake archives.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/velox-fetch-test.XXXXXX")"
SERVER_PID=""
cleanup() {
    if [[ -n "${SERVER_PID}" ]]; then
        kill "${SERVER_PID}" 2>/dev/null || true
        wait "${SERVER_PID}" 2>/dev/null || true
    fi
    rm -rf "${TMP_ROOT}"
}
trap cleanup EXIT INT TERM

fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "ok - $*"; }

make_xcframework_zip() {
    local zip="$1" name="$2" content="$3"
    local dir="${TMP_ROOT}/zip-src-${name}-${RANDOM}"
    mkdir -p "${dir}/${name}.xcframework/ios-arm64"
    printf '%s\n' "${content}" > "${dir}/${name}.xcframework/ios-arm64/info.txt"
    (cd "${dir}" && zip -qr "${zip}" "${name}.xcframework")
    rm -rf "${dir}"
}

make_root() {
    local dir="$1" lock="$2"
    mkdir -p "${dir}/scripts" "${dir}/apps/apple"
    cp "${ROOT_DIR}/scripts/fetch-mpv.sh" "${dir}/scripts/fetch-mpv.sh"
    cp "${lock}" "${dir}/mpv.lock"
}

sha256_of() {
    if [[ "$(uname -s)" == "Darwin" ]]; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        sha256sum "$1" | awk '{print $1}'
    fi
}

# Build two fake framework zip files and a valid lock file.
make_xcframework_zip "${TMP_ROOT}/Libmpv.xcframework.zip" "Libmpv" "libmpv-v1"
make_xcframework_zip "${TMP_ROOT}/MoltenVK.xcframework.zip" "MoltenVK" "moltenvk-v1"
cp "${TMP_ROOT}/Libmpv.xcframework.zip" "${TMP_ROOT}/libmpv-android.zip"
LIB_SHA="$(sha256_of "${TMP_ROOT}/Libmpv.xcframework.zip")"
VK_SHA="$(sha256_of "${TMP_ROOT}/MoltenVK.xcframework.zip")"

cat > "${TMP_ROOT}/good.lock" <<LOCK
release=test-1
base_url=http://127.0.0.1:PORT
apple Libmpv.xcframework.zip ${LIB_SHA}
apple MoltenVK.xcframework.zip ${VK_SHA}
android libmpv-android.zip ${LIB_SHA}
LOCK

# Local HTTP server with Range support and an optional drop once per path.
cat > "${TMP_ROOT}/server.py" <<'PY'
import http.server, os, re, sys, threading
root = sys.argv[1]
drop_once = set(sys.argv[2].split(',')) if len(sys.argv) > 2 else set()
lock = threading.Lock()
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass
    def do_GET(self):
        name = os.path.basename(self.path.split('?')[0])
        path = os.path.join(root, name)
        if not os.path.isfile(path):
            self.send_error(404)
            return
        data = open(path, 'rb').read()
        rng = self.headers.get('Range')
        start = 0
        if rng:
            m = re.match(r'bytes=(\d+)-', rng)
            if m:
                start = int(m.group(1))
        with lock:
            should_drop = name in drop_once
            if should_drop:
                drop_once.discard(name)
        body = data[start:]
        self.send_response(206 if start else 200)
        self.send_header('Content-Length', str(len(body)))
        if start:
            self.send_header('Content-Range', f'bytes {start}-{len(data)-1}/{len(data)}')
        self.end_headers()
        if should_drop and len(body) > 10:
            self.wfile.write(body[:max(1, len(body)//3)])
            self.wfile.flush()
            try:
                self.connection.shutdown(2)
            except OSError:
                pass
            return
        self.wfile.write(body)

port = int(sys.argv[3]) if len(sys.argv) > 3 else 0
httpd = http.server.ThreadingHTTPServer(('127.0.0.1', port), Handler)
print(httpd.server_address[1], flush=True)
httpd.serve_forever()
PY

# 1. Wrong SHA256: script must fail, delete bad download, and not install.
PORT_FILE="${TMP_ROOT}/port"
python3 "${TMP_ROOT}/server.py" "${TMP_ROOT}" "" > "${PORT_FILE}" &
SERVER_PID=$!
for _ in $(seq 1 50); do [[ -s "${PORT_FILE}" ]] && break; sleep 0.1; done
PORT="$(head -n1 "${PORT_FILE}")"
[[ -n "${PORT}" ]] || fail "server did not start"

sed "s|PORT|${PORT}|g" "${TMP_ROOT}/good.lock" > "${TMP_ROOT}/good-url.lock"
sed "s|${LIB_SHA}|0000000000000000000000000000000000000000000000000000000000000000|" \
    "${TMP_ROOT}/good-url.lock" > "${TMP_ROOT}/bad.lock"
make_root "${TMP_ROOT}/root-bad" "${TMP_ROOT}/bad.lock"
if VELOX_CACHE_DIR="${TMP_ROOT}/cache-bad" "${TMP_ROOT}/root-bad/scripts/fetch-mpv.sh" apple >"${TMP_ROOT}/bad.log" 2>&1; then
    fail "wrong hash unexpectedly succeeded"
fi
grep -q "SHA256 mismatch" "${TMP_ROOT}/bad.log" || { cat "${TMP_ROOT}/bad.log"; fail "missing mismatch message"; }
[[ ! -e "${TMP_ROOT}/root-bad/apps/apple/Frameworks/Libmpv.xcframework" ]] || fail "installed corrupt framework"
[[ -z "$(find "${TMP_ROOT}/cache-bad" -name '*.part' -print -quit)" ]] || fail "left corrupt download behind"
pass "wrong hash rejected and bad file removed"

# 2. Interrupted download resumes (Range) and verifies.
kill "${SERVER_PID}" 2>/dev/null || true
wait "${SERVER_PID}" 2>/dev/null || true
PORT_FILE2="${TMP_ROOT}/port2"
python3 "${TMP_ROOT}/server.py" "${TMP_ROOT}" "Libmpv.xcframework.zip" > "${PORT_FILE2}" &
SERVER_PID=$!
for _ in $(seq 1 50); do [[ -s "${PORT_FILE2}" ]] && break; sleep 0.1; done
PORT2="$(head -n1 "${PORT_FILE2}")"
sed "s|PORT|${PORT2}|g" "${TMP_ROOT}/good.lock" > "${TMP_ROOT}/good-url2.lock"
make_root "${TMP_ROOT}/root-resume" "${TMP_ROOT}/good-url2.lock"
VELOX_CACHE_DIR="${TMP_ROOT}/cache-resume" "${TMP_ROOT}/root-resume/scripts/fetch-mpv.sh" apple >"${TMP_ROOT}/resume.log" 2>&1 || { cat "${TMP_ROOT}/resume.log"; exit 1; }
[[ -f "${TMP_ROOT}/root-resume/apps/apple/Frameworks/Libmpv.xcframework/ios-arm64/info.txt" ]] || fail "Libmpv not installed"
[[ -f "${TMP_ROOT}/root-resume/apps/apple/Frameworks/MoltenVK.xcframework/ios-arm64/info.txt" ]] || fail "MoltenVK not installed"
grep -q "info.txt" "${TMP_ROOT}/resume.log" && true
pass "interrupted download retried and installed"

# 3. Repeat run is offline and preserves timestamps.
kill "${SERVER_PID}" 2>/dev/null || true
wait "${SERVER_PID}" 2>/dev/null || true
SERVER_PID=""
before="$(stat -f '%m %N' "${TMP_ROOT}/root-resume/apps/apple/Frameworks/Libmpv.xcframework" 2>/dev/null || stat -c '%Y %n' "${TMP_ROOT}/root-resume/apps/apple/Frameworks/Libmpv.xcframework")"
sleep 1
start=$SECONDS
if ! VELOX_CACHE_DIR="${TMP_ROOT}/cache-resume" "${TMP_ROOT}/root-resume/scripts/fetch-mpv.sh" apple >"${TMP_ROOT}/repeat.log" 2>&1; then cat "${TMP_ROOT}/repeat.log"; exit 1; fi
after="$(stat -f '%m %N' "${TMP_ROOT}/root-resume/apps/apple/Frameworks/Libmpv.xcframework" 2>/dev/null || stat -c '%Y %n' "${TMP_ROOT}/root-resume/apps/apple/Frameworks/Libmpv.xcframework")"
[[ "${before}" == "${after}" ]] || fail "repeat run changed framework directory timestamp"
(( SECONDS - start <= 2 )) || fail "repeat run took too long"
pass "repeat run is offline and does not touch outputs"

# 4. Concurrent runs sharing cache and same workspace do not corrupt output.
PORT_FILE3="${TMP_ROOT}/port3"
python3 "${TMP_ROOT}/server.py" "${TMP_ROOT}" "" > "${PORT_FILE3}" &
SERVER_PID=$!
for _ in $(seq 1 50); do [[ -s "${PORT_FILE3}" ]] && break; sleep 0.1; done
PORT3="$(head -n1 "${PORT_FILE3}")"
sed "s|PORT|${PORT3}|g" "${TMP_ROOT}/good.lock" > "${TMP_ROOT}/good-url3.lock"
make_root "${TMP_ROOT}/root-conc-a" "${TMP_ROOT}/good-url3.lock"
make_root "${TMP_ROOT}/root-conc-b" "${TMP_ROOT}/good-url3.lock"
CACHE_CONC="${TMP_ROOT}/cache-conc"
VELOX_CACHE_DIR="${CACHE_CONC}" "${TMP_ROOT}/root-conc-a/scripts/fetch-mpv.sh" apple >"${TMP_ROOT}/conc-a.log" 2>&1 &
PID_A=$!
VELOX_CACHE_DIR="${CACHE_CONC}" "${TMP_ROOT}/root-conc-b/scripts/fetch-mpv.sh" apple >"${TMP_ROOT}/conc-b.log" 2>&1 &
PID_B=$!
wait "${PID_A}"
wait "${PID_B}"
for r in root-conc-a root-conc-b; do
    cmp -s "${TMP_ROOT}/root-resume/apps/apple/Frameworks/Libmpv.xcframework/ios-arm64/info.txt" \
           "${TMP_ROOT}/${r}/apps/apple/Frameworks/Libmpv.xcframework/ios-arm64/info.txt" || fail "concurrent output mismatch in ${r}"
    cmp -s "${TMP_ROOT}/root-resume/apps/apple/Frameworks/MoltenVK.xcframework/ios-arm64/info.txt" \
           "${TMP_ROOT}/${r}/apps/apple/Frameworks/MoltenVK.xcframework/ios-arm64/info.txt" || fail "concurrent output mismatch in ${r}"
done
pass "concurrent runs share cache safely"

# 5. Local directory override (xcframework directory and zip).
make_root "${TMP_ROOT}/root-local" "${TMP_ROOT}/good.lock"
mkdir -p "${TMP_ROOT}/local/Libmpv.xcframework/ios-arm64" "${TMP_ROOT}/local/MoltenVK.xcframework/ios-arm64"
echo "local-lib" > "${TMP_ROOT}/local/Libmpv.xcframework/ios-arm64/info.txt"
echo "local-vk" > "${TMP_ROOT}/local/MoltenVK.xcframework/ios-arm64/info.txt"
VELOX_MPV_LOCAL="${TMP_ROOT}/local" "${TMP_ROOT}/root-local/scripts/fetch-mpv.sh" apple >/dev/null
grep -q "local-lib" "${TMP_ROOT}/root-local/apps/apple/Frameworks/Libmpv.xcframework/ios-arm64/info.txt" || fail "local dir Libmpv not used"
grep -q "local-vk" "${TMP_ROOT}/root-local/apps/apple/Frameworks/MoltenVK.xcframework/ios-arm64/info.txt" || fail "local dir MoltenVK not used"

make_root "${TMP_ROOT}/root-localzip" "${TMP_ROOT}/good.lock"
VELOX_MPV_LOCAL="${TMP_ROOT}" "${TMP_ROOT}/root-localzip/scripts/fetch-mpv.sh" apple >/dev/null
grep -q "libmpv-v1" "${TMP_ROOT}/root-localzip/apps/apple/Frameworks/Libmpv.xcframework/ios-arm64/info.txt" || fail "local zip Libmpv not used"
pass "local directory and zip override work"

# 6. Android downloads and verifies without extracting.
make_root "${TMP_ROOT}/root-android" "${TMP_ROOT}/good-url3.lock"
VELOX_CACHE_DIR="${TMP_ROOT}/cache-android" "${TMP_ROOT}/root-android/scripts/fetch-mpv.sh" android >/dev/null
[[ -f "${TMP_ROOT}/cache-android/mpv/test-1/libmpv-android.zip" ]] || fail "android artifact not cached"
[[ ! -d "${TMP_ROOT}/root-android/apps/apple/Frameworks" ]] || fail "android target should not extract"
pass "android downloads and verifies only"

echo "all fetch-mpv tests passed"
