#!/usr/bin/env bash
# Sets up a self-contained Samba server on high ports for velox-smb tests.
# Users/passdb setup uses sudo (Samba's local passdb tool requires root);
# smbd itself runs as the current (non-root) user.
set -euo pipefail

base="${1:?usage: setup.sh <base-dir>}"
script_dir="$(cd "$(dirname "$0")" && pwd)"
user="$(id -un)"
group="$(id -gn)"

alice_pw="${VELOX_SMB_TEST_PASSWORD:?}"
bob_pw="${VELOX_SMB_TEST_RESTRICTED_PASSWORD:?}"
disabled_pw="${VELOX_SMB_TEST_DISABLED_PASSWORD:?}"

for u in alice bob empty locked disabled; do
  if ! id "$u" >/dev/null 2>&1; then
    sudo useradd -M -s /usr/sbin/nologin "$u"
  fi
done

bash "$script_dir/../scripts/seed.sh" "$base/data"

ports=(1445 1446 1447 1448 1449 1450 1451 1452 1460)
mkdir -p "$base/samba"

write_config() {
  local port="$1" min="$2" max="$3" signing="$4" encrypt="$5"
  local conf="$base/samba/smb-$port.conf"
  local dir="$base/samba/$port"
  mkdir -p "$dir"/{private,lock,state,cache,run,run/ncalrpc,log}
  cat > "$conf" <<CONF
[global]
  workgroup = WORKGROUP
  security = user
  passdb backend = tdbsam:$dir/private/passdb.tdb
  server role = standalone server
  map to guest = Bad User
  guest account = nobody
  null passwords = yes
  obey pam restrictions = no
  unix password sync = no
  pam password change = no
  lock directory = $dir/lock
  pid directory = $dir/run
  state directory = $dir/state
  cache directory = $dir/cache
  private dir = $dir/private
  ncalrpc dir = $dir/run/ncalrpc
  log file = $dir/log/smbd.log
  log level = 2
  load printers = no
  printing = bsd
  printcap name = /dev/null
  disable spoolss = yes
  smb ports = $port
  server min protocol = $min
  server max protocol = $max
  server signing = $signing
  smb encrypt = $encrypt
  kernel oplocks = no
  oplocks = no
  level2 oplocks = no

[media]
  path = $base/data/media
  read only = no
  valid users = alice, bob
  browseable = yes
  force user = $user

[restricted]
  path = $base/data/restricted
  read only = yes
  valid users = alice
  browseable = yes
  force user = $user

[hidden\$]
  path = $base/data/hidden
  read only = yes
  valid users = alice
  browseable = yes
  force user = $user

[guest]
  path = $base/data/guest
  read only = yes
  guest ok = yes
  browseable = yes
  force user = $user

[encrypted]
  path = $base/data/encrypted
  read only = yes
  valid users = alice
  smb encrypt = required
  browseable = yes
  force user = $user
CONF
}

write_config 1445 SMB2_02 SMB3_11 auto default
write_config 1446 SMB2_02 SMB2_02 auto default
write_config 1447 SMB2_10 SMB2_10 auto default
write_config 1448 SMB3_00 SMB3_00 auto default
write_config 1449 SMB3_11 SMB3_11 auto default
write_config 1450 SMB2_02 SMB3_11 mandatory default
write_config 1451 SMB2_02 SMB3_11 auto required
write_config 1452 NT1 NT1 auto default
write_config 1460 SMB2_02 SMB3_11 auto default

template_conf="$base/samba/smb-1445.conf"
printf '%s\n%s\n' "$alice_pw" "$alice_pw" | sudo smbpasswd -c "$template_conf" -s -a alice
printf '%s\n%s\n' "$bob_pw" "$bob_pw" | sudo smbpasswd -c "$template_conf" -s -a bob
printf '%s\n%s\n' "$disabled_pw" "$disabled_pw" | sudo smbpasswd -c "$template_conf" -s -a locked
printf '%s\n%s\n' "$disabled_pw" "$disabled_pw" | sudo smbpasswd -c "$template_conf" -s -a disabled
printf '\n\n' | sudo smbpasswd -c "$template_conf" -s -a empty || true
sudo smbpasswd -c "$template_conf" -d locked || true
sudo smbpasswd -c "$template_conf" -d disabled || true
sudo chown -R "$user:$group" "$base/samba"

for port in "${ports[@]}"; do
  if [ "$port" != "1445" ]; then
    cp "$base/samba/1445/private/passdb.tdb" "$base/samba/$port/private/passdb.tdb"
  fi
done
sudo chown -R "$user:$group" "$base/data"
# Samba 4.19's smbstatus only runs as root and refuses lock directories
# owned by another user. When the workflow runs as a normal user, start
# smbd as root (high ports need no root; smbstatus needs it for handle
# accounting in the tests) with share access forced to the normal user.
sudo chown -R root:root "$base/samba"

for port in "${ports[@]}"; do
  conf="$base/samba/smb-$port.conf"
  log="$base/samba/$port/stdout.log"
  if [ "$(id -u)" = 0 ]; then
    setsid smbd -F --no-process-group -s "$conf" >"$log" 2>&1 < /dev/null &
  else
    sudo -n bash -c "setsid smbd -F --no-process-group -s '$conf' >'$log' 2>&1 < /dev/null &"
  fi
done

for port in "${ports[@]}"; do
  ready=0
  for _ in $(seq 1 100); do
    if python3 - "$port" <<'PY' 2>/dev/null
import socket, sys
s = socket.create_connection(("127.0.0.1", int(sys.argv[1])), 0.2)
s.close()
PY
    then
      ready=1
      break
    fi
    sleep 0.1
  done
  if [ "$ready" != 1 ]; then
    echo "Samba did not start on port $port" >&2
    cat "$base/samba/$port/stdout.log" >&2 || true
    exit 1
  fi
done
echo "Samba test servers started under $base"
