#!/usr/bin/env bash
# Starts the real Samba and WebDAV (Apache) servers the Swift tests talk to, on
# Linux, and prints the settings the tests read. In a GitHub job they are also
# written to the job's environment. Needs `samba` and `apache2` installed, and
# sudo for Samba.
#
# Usage: scripts/start-live-servers.sh <base-dir>
set -euo pipefail

base="${1:?usage: start-live-servers.sh <base-dir>}"
root="$(cd "$(dirname "$0")/.." && pwd)"
password="velox-test-alice-pass"
http_port=18080
https_port=18443
other_https_port=18444

VELOX_SMB_TEST_PASSWORD="$password" \
    VELOX_SMB_TEST_RESTRICTED_PASSWORD="velox-test-bob-pass" \
    VELOX_SMB_TEST_DISABLED_PASSWORD="velox-test-disabled-pass" \
    bash "$root/crates/velox-smb/tests/samba/setup.sh" "$base/smb" >&2

dav="$base/dav"
mkdir -p "$dav/data" "$dav/run"
printf 'alice:%s\n' "$(openssl passwd -apr1 "$password")" >"$dav/passwd"
for name in first second; do
    openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=velox-test-$name" \
        -addext "subjectAltName=IP:127.0.0.1" \
        -keyout "$dav/$name.key" -out "$dav/$name.pem" 2>/dev/null
done

{
    echo "ServerRoot \"$dav\""
    echo "ServerName 127.0.0.1"
    echo "PidFile \"$dav/run/httpd.pid\""
    echo "DefaultRuntimeDir \"$dav/run\""
    echo "Mutex file:$dav/run default"
    echo "ErrorLog \"$dav/error.log\""
    echo "DavLockDB \"$dav/run/davlock\""
    for module in mpm_event authn_core authn_file authz_core authz_user auth_basic dav dav_fs socache_shmcb ssl; do
        echo "LoadModule ${module}_module /usr/lib/apache2/modules/mod_${module}.so"
    done
    echo "KeepAliveTimeout 2"
    echo "DocumentRoot \"$dav/data\""
    echo "<Directory \"$dav/data\">"
    echo "  Dav On"
    echo "  AuthType Basic"
    echo "  AuthName velox-test"
    echo "  AuthUserFile \"$dav/passwd\""
    echo "  Require valid-user"
    echo "</Directory>"
    echo "Listen 127.0.0.1:$http_port http"
    for pair in "$https_port:first" "$other_https_port:second"; do
        port="${pair%:*}"
        name="${pair#*:}"
        echo "Listen 127.0.0.1:$port https"
        echo "<VirtualHost 127.0.0.1:$port>"
        echo "  SSLEngine on"
        echo "  SSLCertificateFile \"$dav/$name.pem\""
        echo "  SSLCertificateKeyFile \"$dav/$name.key\""
        echo "</VirtualHost>"
    done
} >"$dav/httpd.conf"
/usr/sbin/apache2 -d "$dav" -f "$dav/httpd.conf" -k start >&2

for port in "$http_port" "$https_port" "$other_https_port"; do
    ready=0
    for _ in $(seq 1 100); do
        if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
            ready=1
            break
        fi
        sleep 0.1
    done
    if [[ "$ready" != 1 ]]; then
        echo "Apache did not start on port $port" >&2
        cat "$dav/error.log" >&2 || true
        exit 1
    fi
done

settings="VELOX_LIVE_REQUIRED=1
VELOX_SMB_TEST_PASSWORD=$password
VELOX_LIVE_SMB_PORT=1445
VELOX_LIVE_SMB_DIR=$base/smb/data/media
VELOX_LIVE_DAV_PORT=$http_port
VELOX_LIVE_DAVS_PORT=$https_port
VELOX_LIVE_DAVS_OTHER_PORT=$other_https_port
VELOX_LIVE_DAV_DIR=$dav/data"
echo "$settings"
if [[ -n "${GITHUB_ENV:-}" ]]; then
    echo "$settings" >>"$GITHUB_ENV"
fi
