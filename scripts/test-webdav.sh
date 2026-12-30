#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HTTPD=/usr/sbin/httpd
MOD_DIR=/usr/libexec/apache2

if [[ ! -x "$HTTPD" || ! -f "$MOD_DIR/mod_dav.so" ]]; then
  echo "Apache httpd or mod_dav.so not found; cannot run the real-server WebDAV test." >&2
  exit 1
fi

TMP="$(mktemp -d)"
PIDS=()
cleanup() {
  local status=$?
  if [[ $status -ne 0 ]]; then
    for log in "$TMP"/error-*.log "$TMP"/stdout-*.log; do
      if [[ -f "$log" ]]; then
        echo "--- $log ---" >&2
        tail -40 "$log" >&2 || true
      fi
    done
  fi
  for pid in "${PIDS[@]:-}"; do
    kill -KILL "$pid" 2>/dev/null || true
  done
  rm -rf "$TMP"
}
trap cleanup EXIT

mkdir -p "$TMP/root/sub"
printf 'hello webdav\n' > "$TMP/root/hello.txt"
printf 'nested\n' > "$TMP/root/sub/nested.bin"
python3 - "$TMP/root/media.bin" <<'PY'
import sys
data = bytes(i % 251 for i in range(1024 * 1024))
with open(sys.argv[1], "wb") as f:
    f.write(data)
PY

python3 - "$TMP/htpasswd" "$TMP/htdigest" "维洛克斯" "密码123" <<'PY'
import base64, hashlib, sys
user, password, realm = sys.argv[3], sys.argv[4], "Velox Test"
sha1 = base64.b64encode(hashlib.sha1(password.encode()).digest()).decode()
with open(sys.argv[1], "w") as f:
    f.write(user + ":{SHA}" + sha1 + "\n")
md5 = hashlib.md5((user + ":" + realm + ":" + password).encode()).hexdigest()
with open(sys.argv[2], "w") as f:
    f.write(user + ":" + realm + ":" + md5 + "\n")
PY

PORTS=$(python3 - <<'PY'
import socket
ports = []
for _ in range(2):
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    ports.append(s.getsockname()[1])
    s.close()
print(*ports)
PY
)
read -r BASIC_PORT DIGEST_PORT <<< "$PORTS"

export CARGO_TARGET_DIR="$ROOT/target"
cargo build -j 2 -p velox-protocol --example webdav_probe --locked
BIN="$CARGO_TARGET_DIR/debug/examples/webdav_probe"

write_conf() {
  local mode="$1" port="$2" conf="$3"
  local auth_block
  if [[ "$mode" == "basic" ]]; then
    auth_block=$(cat <<CONF
AuthType Basic
AuthName "Velox Test"
AuthBasicProvider file
AuthUserFile "$TMP/htpasswd"
Require valid-user
CONF
)
  else
    auth_block=$(cat <<CONF
AuthType Digest
AuthName "Velox Test"
AuthDigestProvider file
AuthUserFile "$TMP/htdigest"
AuthDigestDomain "/"
Require valid-user
CONF
)
  fi
  cat > "$conf" <<CONF
ServerRoot "/usr"
ServerName 127.0.0.1
Listen 127.0.0.1:$port
PidFile "$TMP/httpd-$port.pid"
ErrorLog "$TMP/error-$port.log"
DefaultRuntimeDir "$TMP"
Mutex file:$TMP default
LogLevel warn
LoadModule mpm_prefork_module $MOD_DIR/mod_mpm_prefork.so
LoadModule authn_core_module $MOD_DIR/mod_authn_core.so
LoadModule authz_core_module $MOD_DIR/mod_authz_core.so
LoadModule authz_user_module $MOD_DIR/mod_authz_user.so
LoadModule authz_host_module $MOD_DIR/mod_authz_host.so
LoadModule authn_file_module $MOD_DIR/mod_authn_file.so
LoadModule auth_basic_module $MOD_DIR/mod_auth_basic.so
LoadModule auth_digest_module $MOD_DIR/mod_auth_digest.so
LoadModule dav_module $MOD_DIR/mod_dav.so
LoadModule dav_fs_module $MOD_DIR/mod_dav_fs.so
LoadModule mime_module $MOD_DIR/mod_mime.so
LoadModule unixd_module $MOD_DIR/mod_unixd.so
LoadModule log_config_module $MOD_DIR/mod_log_config.so
DavLockDB "$TMP/DavLock-$port"
DocumentRoot "$TMP/root"
<Directory "$TMP/root">
  Dav On
  Options None
  AllowOverride None
  $auth_block
</Directory>
CONF
}

start_httpd() {
  local conf="$1" logfile="$2"
  python3 - "$logfile" "$HTTPD" -f "$conf" -DFOREGROUND <<'PY'
import subprocess, sys
logfile = sys.argv[1]
log = open(logfile, "ab")
proc = subprocess.Popen(
    sys.argv[2:],
    stdin=subprocess.DEVNULL,
    stdout=log,
    stderr=log,
    start_new_session=True,
)
print(proc.pid)
PY
}

stop_httpd() {
  local pid="$1"
  python3 - "$pid" <<'PY'
import os, signal, sys, time
pid = int(sys.argv[1])
try:
    os.killpg(pid, signal.SIGTERM)
except OSError:
    pass
for _ in range(100):
    try:
        os.killpg(pid, 0)
    except OSError:
        sys.exit(0)
    time.sleep(0.05)
try:
    os.killpg(pid, signal.SIGKILL)
except OSError:
    pass
PY
}

run_mode() {
  local mode="$1" port="$2"
  local conf="$TMP/httpd-$mode.conf"
  write_conf "$mode" "$port" "$conf"
  "$HTTPD" -t -f "$conf"
  local pid
  pid="$(start_httpd "$conf" "$TMP/stdout-$mode.log")"
  PIDS+=("$pid")
  python3 - "$port" <<'PY'
import socket, sys, time
port = int(sys.argv[1])
deadline = time.time() + 10
while time.time() < deadline:
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=0.2):
            sys.exit(0)
    except OSError:
        time.sleep(0.05)
sys.exit(1)
PY
  cp "$TMP/root/media.bin" "$TMP/root/fresh.bin"
  touch "$TMP/root/fresh.bin"
  "$BIN" "$mode" "http://127.0.0.1:$port/" "维洛克斯" "密码123"
  stop_httpd "$pid"
  PIDS=()
}

run_mode basic "$BASIC_PORT"
run_mode digest "$DIGEST_PORT"
echo "Apache WebDAV Basic and Digest checks passed"
