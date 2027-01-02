#!/usr/bin/env bash
# Generates the SMB integration test fixture tree under the given base directory.
# No large binary test files are stored in the repository.
set -euo pipefail

base="${1:?usage: seed.sh <base-dir>}"
mkdir -p "$base"

python3 - "$base" <<'PY'
import hashlib
import os
import shutil
import sys

base = sys.argv[1]

def reset(path):
    if os.path.islink(path) or os.path.isfile(path):
        os.unlink(path)
    elif os.path.isdir(path):
        shutil.rmtree(path)
    os.makedirs(path, exist_ok=True)

def write(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)

media = os.path.join(base, "media")
reset(media)
os.makedirs(os.path.join(media, "rw"), exist_ok=True)
os.makedirs(os.path.join(media, "subdir", "nested"), exist_ok=True)

# Deterministic 1 MiB pattern used by read correctness tests.
pattern = bytearray(1024 * 1024)
for i in range(0, len(pattern), 4):
    v = (i * 2654435761) & 0xFFFFFFFF
    pattern[i:i + 4] = v.to_bytes(4, "little")
pattern = bytes(pattern)
write(os.path.join(media, "pattern.bin"), pattern)
write(os.path.join(media, "subdir", "nested", "leaf.txt"), b"leaf")
write(os.path.join(media, "visible.txt"), b"visible")
write(os.path.join(media, ".dot-hidden.txt"), b"dot-hidden")
write(os.path.join(media, "empty.txt"), b"")

# A sparse file that exercises offsets above 4 GiB without storing 5 GiB of data.
sparse = os.path.join(media, "sparse5g.bin")
with open(sparse, "wb") as f:
    f.write(b"START" * 1024)
    f.seek(1024 * 1024 * 1024)
    f.write(b"AT1GB" * 1024)
    f.seek(4 * 1024 * 1024 * 1024 + 12345)
    f.write(b"ABOVE4GB" * 2048)
    f.truncate(5 * 1024 * 1024 * 1024)

# 8 MiB playback file and its expected SHA-256.
playback = pattern * 8
write(os.path.join(media, "playback.bin"), playback)
write(os.path.join(media, "playback.bin.sha256"),
      hashlib.sha256(playback).hexdigest().encode())

# 64 MiB file for the scan/playback concurrency test.
with open(os.path.join(media, "big64m.bin"), "wb") as f:
    for _ in range(64):
        f.write(pattern)

# Unicode and SMB1/macOS private-use mapping names.
unicode_dir = os.path.join(media, "unicode")
os.makedirs(unicode_dir, exist_ok=True)
unicode_names = [
    "中文 文件.txt",
    "日本語のファイル.txt",
    "emoji-😀.txt",
    "space name.txt",
    "hash#percent%question\uf025.txt",
    "mac-question\uf025.txt",
    "café-nfc.txt",
    "cafe\u0301-nfd.txt",
    "pua-\uf022\uf03a.txt",
]
for name in unicode_names:
    display = name.replace("\uf022", ":").replace("\uf025", "?")
    write(os.path.join(unicode_dir, name), ("content:" + display).encode("utf-8"))

# A release folder as groups name them: brackets, "&", CJK and dots in the
# folder, spaces and brackets in the files, archives beside the videos.
release = "[Group A&Group B]中文标题 abc op.Example [01-12][WebRip 1080p HEVC-10bit AAC]"
release_dir = os.path.join(media, "release", release)
os.makedirs(release_dir, exist_ok=True)
for name in [
    "[Group A&Group B] abc op.Example - 01 [WebRip 1080p HEVC-10bit AAC].mkv",
    "[Group A&Group B] abc op.Example - 02 [WebRip 1080p HEVC-10bit AAC].mkv",
    "[Group A&Group B] abc op.Example - Fonts.7z",
]:
    write(os.path.join(release_dir, name), name.encode("utf-8"))

# DOS hidden attribute (works where user xattrs are available; dot-hidden always works).
hidden_file = os.path.join(media, "dos-hidden.txt")
write(hidden_file, b"dos-hidden")
try:
    os.setxattr(hidden_file, b"user.DOSATTRIB", b"0x20")
except OSError:
    pass

# A small folder tree used by the velox-scan disconnect test.
scan = os.path.join(media, "scan")
reset(scan)
for i in range(6):
    folder = os.path.join(scan, f"f{i:02}")
    os.makedirs(folder, exist_ok=True)
    with open(os.path.join(folder, f"clip{i:02}.mkv"), "wb") as f:
        f.truncate(2 * 1024 * 1024)

# One 10,000-entry directory and four 5,000-entry directories for scan tests.
bigdir = os.path.join(media, "bigdir")
os.makedirs(bigdir, exist_ok=True)
for i in range(10000):
    open(os.path.join(bigdir, f"entry-{i:05d}.txt"), "wb").close()
for suffix in ("b", "c", "d"):
    d = os.path.join(media, f"bigdir_{suffix}")
    os.makedirs(d, exist_ok=True)
    for i in range(5000):
        open(os.path.join(d, f"entry-{i:05d}.txt"), "wb").close()

# Additional shares.
restricted = os.path.join(base, "restricted")
reset(restricted)
write(os.path.join(restricted, "secret.txt"), b"restricted")
guest = os.path.join(base, "guest")
reset(guest)
write(os.path.join(guest, "public.txt"), b"guest-public")
hidden = os.path.join(base, "hidden")
reset(hidden)
write(os.path.join(hidden, "hidden.txt"), b"hidden-share")
encrypted = os.path.join(base, "encrypted")
reset(encrypted)
write(os.path.join(encrypted, "secret.txt"), b"encrypted-content")
PY
