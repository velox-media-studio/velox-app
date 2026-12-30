#!/usr/bin/env bash
set -euo pipefail
cmd="${1:?usage: smb_ctl.sh <stop|start|freeze|thaw|handles|sessions|hide-share|show-share> <port> [share]}"
port="${2:?usage: smb_ctl.sh <cmd> <port> [share]}"
share="${3:-media}"
base="${VELOX_SMB_TEST_SAMBA_DIR:?VELOX_SMB_TEST_SAMBA_DIR is not set}"
conf="$base/samba/smb-$port.conf"
log="$base/samba/$port/stdout.log"

as_root() {
  if [ "$(id -u)" = 0 ]; then
    "$@"
  else
    sudo -n "$@"
  fi
}

master_pid() {
  pgrep -f "^smbd -F --no-process-group -s ${conf}$" | head -1 || true
}

collect_tree() {
  local pid="$1"
  echo "$pid"
  local child
  for child in $(pgrep -P "$pid" 2>/dev/null || true); do
    collect_tree "$child"
  done
}

case "$cmd" in
  stop)
    pid="$(master_pid)"
    if [ -n "$pid" ]; then
      for p in $(collect_tree "$pid"); do
        as_root kill -9 "$p" 2>/dev/null || true
      done
    fi
    sleep 0.2
    ;;
  start)
    if [ "$(id -u)" = 0 ]; then
      setsid smbd -F --no-process-group -s "$conf" >"$log" 2>&1 < /dev/null &
    else
      sudo -n bash -c "setsid smbd -F --no-process-group -s '$conf' >'$log' 2>&1 < /dev/null &"
    fi
    for _ in $(seq 1 100); do
      if python3 - "$port" <<'PY' 2>/dev/null
import socket, sys
s = socket.create_connection(("127.0.0.1", int(sys.argv[1])), 0.2)
s.close()
PY
      then
        exit 0
      fi
      sleep 0.1
    done
    echo "failed to start Samba on port $port" >&2
    cat "$log" >&2 || true
    exit 1
    ;;
  freeze)
    pid="$(master_pid)"
    if [ -n "$pid" ]; then
      for p in $(collect_tree "$pid"); do
        as_root kill -STOP "$p" 2>/dev/null || true
      done
    fi
    ;;
  thaw)
    pid="$(master_pid)"
    if [ -n "$pid" ]; then
      for p in $(collect_tree "$pid"); do
        as_root kill -CONT "$p" 2>/dev/null || true
      done
    fi
    ;;
  handles)
    count="$(as_root smbstatus -s "$conf" -L -j 2>/dev/null | grep -o '"share_file_id"' | wc -l | tr -d ' ' || true)"
    echo "${count:-0}"
    ;;
  sessions)
    out="$(as_root smbstatus -s "$conf" -j 2>/dev/null || true)"
    if [ -z "$out" ]; then
      echo 0
    else
      printf '%s' "$out" | python3 -c 'import sys,json; d=json.load(sys.stdin); print(len(d.get("sessions", {})))' 2>/dev/null || echo 0
    fi
    ;;
  hide-share)
    if [ -d "$base/data/$share" ]; then
      mv "$base/data/$share" "$base/data/.velox-hidden-$share"
    fi
    ;;
  show-share)
    if [ -d "$base/data/.velox-hidden-$share" ]; then
      mv "$base/data/.velox-hidden-$share" "$base/data/$share"
    fi
    ;;
  *)
    echo "unknown command $cmd" >&2
    exit 2
    ;;
esac
