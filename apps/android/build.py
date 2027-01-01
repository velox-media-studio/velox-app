#!/usr/bin/env python3
"""Direct Android SDK builder for the Velox Android app (directly with the Android SDK).

Commands:
  build.py debug   [--install [-s SERIAL]] [--offline] [--jobs N]
  build.py release [--install [-s SERIAL]] [--offline] [--jobs N] [--without-core-libraries]
  build.py trial   [--install [-s SERIAL]] [--offline] [--jobs N]
  build.py test    [--offline] [--jobs N]
  build.py lock    [--cache-dir DIR]

`release` and `trial` fail when a packaged ABI lacks a core library.
`--without-core-libraries` is for checking that the release build compiles and
shrinks where there are no native libraries; that APK cannot play and must not
be shipped.

Only `lock` talks to a Maven repository to resolve versions. Builds download
only the exact, SHA-256-pinned files listed in dependencies.json.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import contextlib
import fcntl
import hashlib
import http.client
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
import zipfile

sys.dont_write_bytecode = True

APP_ROOT = Path(__file__).resolve().parent
REPO_ROOT = APP_ROOT.parent.parent
SHARED_ROOT = APP_ROOT / "shared"
MOBILE_ROOT = APP_ROOT / "mobile"
TV_ROOT = APP_ROOT / "tv"
BUILD_ROOT = APP_ROOT / "build"
LOCK_PATH = APP_ROOT / "dependencies.json"
PROGUARD_PATH = APP_ROOT / "proguard-rules.pro"

APP_ID = "io.github.veloxmediastudio.velox"
NAMESPACE = APP_ID
VERSION_NAME = "0.1.0"
VERSION_CODE = 1
MIN_SDK = 26
TARGET_SDK = 37
KOTLIN_VERSION = "2.5.0"
BUILD_TOOLS_VERSION = "37.0.0"
COMPILE_SDK = 37
ABIS = ("arm64-v8a", "armeabi-v7a", "x86_64")
# A trial build is the release build with diagnostics, signed with the debug key
# so that it installs over a debug build and keeps the app's data.
TRIAL_ABIS = ("arm64-v8a",)
CORE_LIBRARIES = ("libmpv.so", "libvelox_ffi.so")
def _load_release_resource_configs(locales_path: Path = REPO_ROOT / "i18n" / "locales.json") -> str:
    try:
        data = json.loads(locales_path.read_text(encoding="utf-8"))
        configs = [loc["androidConfig"] for loc in data.get("locales", []) if loc.get("androidConfig")]
        if configs:
            return ",".join(configs)
    except (OSError, ValueError, KeyError, TypeError):
        pass
    return "en,zh-rCN"


RELEASE_RESOURCE_CONFIGS = _load_release_resource_configs()

ALLOWED_HOSTS = frozenset({"dl.google.com", "repo1.maven.org"})
REPOS = {
    "google": "https://dl.google.com/dl/android/maven2",
    "central": "https://repo1.maven.org/maven2",
}
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
COORD_PART_RE = re.compile(r"^[A-Za-z0-9._-]+$")
MIB = 1024 * 1024
MAX_ARCHIVE_ENTRIES = 20000
MAX_DOWNLOAD_BYTES = 512 * MIB
MAX_EXPANDED_BYTES = 512 * MIB
MAX_META_BYTES = 8 * MIB
DEX_CACHE_VERSION = "v1"
SHORT_JVM_FLAGS = ("-XX:+TieredCompilation", "-XX:TieredStopAtLevel=1")
# Official library metadata uses this attribute name; the build only reads it.
MODULE_ATTR_PREFIX = "org.gradle."

# Versions for direct dependencies come from the former version catalog.
# Each Compose artifact is pinned to its own version here; no BOM is used.
COMPOSE_VERSION = "1.12.1"
MATERIAL3_VERSION = "1.4.0"
MATERIAL_ICONS_VERSION = "1.7.8"
METRO_VERSION = "1.6.1"
RUNTIME_DIRECT = [
    ("androidx.activity", "activity-compose", "1.13.1"),
    ("androidx.lifecycle", "lifecycle-runtime-compose", "2.11.1"),
    ("androidx.lifecycle", "lifecycle-viewmodel-compose", "2.11.1"),
    ("androidx.compose.ui", "ui", COMPOSE_VERSION),
    ("androidx.compose.foundation", "foundation", COMPOSE_VERSION),
    ("androidx.compose.material3", "material3", MATERIAL3_VERSION),
    ("androidx.compose.material3", "material3-adaptive-navigation-suite", MATERIAL3_VERSION),
    ("androidx.compose.material", "material-icons-core", MATERIAL_ICONS_VERSION),
    ("androidx.navigation3", "navigation3-runtime", "1.2.2"),
    ("androidx.navigation3", "navigation3-ui", "1.2.2"),
    ("dev.zacsweers.metro", "runtime", METRO_VERSION),
    ("org.jetbrains.kotlin", "kotlin-stdlib", KOTLIN_VERSION),
]
COMPILER_DIRECT = [
    ("org.jetbrains.kotlin", "kotlin-compiler-embeddable", KOTLIN_VERSION),
    ("org.jetbrains.kotlin", "kotlin-script-runtime", KOTLIN_VERSION),
    ("org.jetbrains.kotlin", "kotlin-compose-compiler-plugin-embeddable", KOTLIN_VERSION),
    ("org.jetbrains.kotlin", "kotlin-serialization-compiler-plugin-embeddable", KOTLIN_VERSION),
    ("dev.zacsweers.metro", "compiler", METRO_VERSION),
    ("org.jetbrains.intellij.deps", "trove4j", "1.0.20200330"),
    ("com.android.tools", "r8", "9.6.3"),
]
MANIFEST_MERGER_DIRECT = [
    ("com.android.tools.build", "manifest-merger", "32.5.3"),
]
TEST_DIRECT = [
    ("junit", "junit", "4.13.2"),
    ("org.jetbrains.kotlinx", "kotlinx-coroutines-test", "1.11.0"),
]
DIRECT_GROUPS = {
    "runtime": RUNTIME_DIRECT,
    "compiler": COMPILER_DIRECT,
    "manifest_merger": MANIFEST_MERGER_DIRECT,
    "test": TEST_DIRECT,
}


class BuildError(RuntimeError):
    pass


def require(condition: bool, message: str) -> None:
    if not condition:
        raise BuildError(message)


def log(message: str) -> None:
    print(f"==> {message}", flush=True)


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        while chunk := stream.read(MIB):
            digest.update(chunk)
    return digest.hexdigest()


def verify_file_sha256(path: Path, expected: str, label: str = "artifact") -> str:
    require(bool(SHA256_RE.fullmatch(expected)), f"invalid expected sha256 for {label}: {expected!r}")
    actual = sha256_file(path)
    require(actual == expected, f"sha256 mismatch for {label}: expected {expected}, got {actual}")
    return actual


def hash_parts(*parts: object) -> str:
    digest = hashlib.sha256()
    for part in parts:
        if isinstance(part, Path):
            digest.update(part.as_posix().encode())
            digest.update(b"\0")
            if part.is_dir():
                for path in sorted(p for p in part.rglob("*") if p.is_file()):
                    digest.update(path.relative_to(part).as_posix().encode())
                    digest.update(b"\0")
                    digest.update(sha256_file(path).encode())
                    digest.update(b"\0")
            elif part.is_file():
                digest.update(sha256_file(part).encode())
            else:
                digest.update(b"<missing>")
            digest.update(b"\0")
        elif isinstance(part, bytes):
            digest.update(part)
            digest.update(b"\0")
        else:
            digest.update(str(part).encode())
            digest.update(b"\0")
    return digest.hexdigest()


def validate_safe_relpath(name: str) -> PurePosixPath:
    require(
        bool(name)
        and "\x00" not in name
        and "\\" not in name
        and not name.startswith("/"),
        f"unsafe archive member path: {name!r}",
    )
    segments = [seg for seg in name.split("/") if seg != ""]
    require(
        bool(segments) and all(seg not in (".", "..") for seg in segments),
        f"unsafe archive member path: {name!r}",
    )
    return PurePosixPath(*segments)


def validate_url(url: str, label: str) -> None:
    parsed = urllib.parse.urlparse(url)
    try:
        port = parsed.port
    except ValueError as exc:
        raise BuildError(f"disallowed URL for {label}: {url!r}") from exc
    require(
        parsed.scheme == "https"
        and parsed.hostname in ALLOWED_HOSTS
        and parsed.username is None
        and parsed.password is None
        and port in (None, 443),
        f"disallowed URL for {label}: {url!r}",
    )


def validate_coord_part(value: str, label: str) -> None:
    require(
        bool(value)
        and value not in (".", "..")
        and ".." not in value
        and bool(COORD_PART_RE.fullmatch(value)),
        f"invalid coordinate {label}: {value!r}",
    )


def _format_cmd(cmd: list[str]) -> str:
    out: list[str] = []
    redact = False
    for arg in cmd:
        if redact:
            out.append("<redacted>")
            redact = False
            continue
        if arg in ("--ks-pass", "--key-pass"):
            out.append(arg)
            redact = True
            continue
        out.append(arg)
    return " ".join(out)


def _redact_env_secrets(text: str, env: dict[str, str] | None) -> str:
    if not env:
        return text
    for key, value in env.items():
        if "PASSWORD" in key.upper() and value:
            text = text.replace(value, "<redacted>")
    return text


def run_cmd(cmd: list[str], *, cwd: Path | None = None, env: dict[str, str] | None = None,
            timeout: float = 600, capture: bool = True) -> str:
    """Run a command in its own process group; kill the group on failure/timeout."""
    try:
        proc = subprocess.Popen(
            cmd,
            cwd=str(cwd) if cwd else None,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE if capture else None,
            stderr=subprocess.PIPE if capture else None,
            text=True,
            encoding="utf-8",
            errors="replace",
            start_new_session=True,
        )
    except OSError as exc:
        raise BuildError(f"failed to execute {_format_cmd(cmd)}: {exc}") from exc
    try:
        stdout, stderr = proc.communicate(timeout=timeout)
    except BaseException as exc:
        with contextlib.suppress(OSError):
            os.killpg(proc.pid, signal.SIGTERM)
        with contextlib.suppress(Exception):
            proc.wait(timeout=2)
        with contextlib.suppress(OSError):
            os.killpg(proc.pid, signal.SIGKILL)
        with contextlib.suppress(Exception):
            proc.wait(timeout=2)
        if isinstance(exc, subprocess.TimeoutExpired):
            raise BuildError(f"command timed out after {timeout:g}s: {_format_cmd(cmd)}") from exc
        raise
    if proc.returncode != 0:
        detail = _redact_env_secrets(((stderr or "") + "\n" + (stdout or "")).strip(), env)
        raise BuildError(f"command failed ({proc.returncode}): {_format_cmd(cmd)}\n{detail}")
    return stdout or ""


# ----------------------------- cache and network -----------------------------

def cache_root() -> Path:
    override = os.environ.get("VELOX_ANDROID_CACHE")
    if override:
        return Path(override).expanduser().resolve()
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Caches" / "velox-android-build"
    xdg = os.environ.get("XDG_CACHE_HOME")
    return (Path(xdg).expanduser() if xdg else Path.home() / ".cache") / "velox-android-build"


class DiskCache:
    def __init__(self, root: Path):
        self.root = root
        self.root.mkdir(parents=True, exist_ok=True)
        self._meta_mem: dict[str, bytes | None] = {}
        self._meta_missing: set[str] = set()

    def _fetch_metadata(self, url: str) -> bytes | None:
        if url in self._meta_mem:
            return self._meta_mem[url]
        if url in self._meta_missing:
            return None
        meta_dir = self.root / "metadata"
        meta_dir.mkdir(parents=True, exist_ok=True)
        path = meta_dir / sha256_bytes(url.encode())
        if path.is_file():
            data = path.read_bytes()
            if data == b"\0MISSING":
                # Older builds cached 404s forever; ignore and remove that sentinel.
                with contextlib.suppress(OSError):
                    path.unlink()
            else:
                self._meta_mem[url] = data
                return data
        validate_url(url, "metadata")
        data = http_fetch(url, MAX_META_BYTES, allow_404=True)
        if data is None:
            # A 404 is only remembered for this cache instance (one resolution run).
            self._meta_missing.add(url)
            self._meta_mem[url] = None
            return None
        self._write_atomic(path, data)
        self._meta_mem[url] = data
        return data

    @staticmethod
    def _write_atomic(path: Path, data: bytes) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(prefix=path.name + ".", dir=str(path.parent))
        try:
            with os.fdopen(fd, "wb") as stream:
                stream.write(data)
            os.replace(tmp, path)
        finally:
            with contextlib.suppress(OSError):
                os.unlink(tmp)


class PinnedRedirectHandler(urllib.request.HTTPRedirectHandler):
    def __init__(self, label: str):
        self.label = label

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        target = urllib.parse.urljoin(req.full_url, newurl)
        validate_url(target, f"{self.label} redirect")
        return super().redirect_request(req, fp, code, msg, headers, target)


def http_fetch(url: str, max_bytes: int = MAX_META_BYTES, allow_404: bool = False) -> bytes | None:
    validate_url(url, "download")
    opener = urllib.request.build_opener(PinnedRedirectHandler(url))
    req = urllib.request.Request(url, headers={"User-Agent": "Velox-Android-Builder/1"})
    last: Exception | None = None
    for attempt in range(3):
        try:
            with opener.open(req, timeout=60) as resp:
                if resp.geturl():
                    validate_url(resp.geturl(), "download response")
                chunks: list[bytes] = []
                total = 0
                while chunk := resp.read(64 * 1024):
                    total += len(chunk)
                    require(total <= max_bytes, f"download exceeds size limit: {url}")
                    chunks.append(chunk)
                return b"".join(chunks)
        except urllib.error.HTTPError as exc:
            if exc.code == 404 and allow_404:
                return None
            last = exc
        except (urllib.error.URLError, http.client.HTTPException, TimeoutError, OSError) as exc:
            last = exc
        if attempt < 2:
            time.sleep(0.5 * (attempt + 1))
    raise BuildError(f"failed to fetch {url}: {last}")


def _open_artifact_stream(url: str, timeout: float = 120):
    opener = urllib.request.build_opener(PinnedRedirectHandler(url))
    req = urllib.request.Request(url, headers={"User-Agent": "Velox-Android-Builder/1"})
    return opener.open(req, timeout=timeout)


def _artifact_url_index(cache: DiskCache, url: str) -> Path:
    return cache.root / "artifacts" / (".url-" + sha256_bytes(url.encode()))


def download_to_cache(cache: DiskCache, url: str, expected_sha: str | None) -> tuple[Path, str, int]:
    validate_url(url, "artifact")
    filename = PurePosixPath(urllib.parse.urlparse(url).path).name
    require(bool(filename) and "/" not in filename and "\\" not in filename, f"invalid artifact URL: {url}")
    artifact_dir = cache.root / "artifacts"
    if expected_sha is not None:
        require(bool(SHA256_RE.fullmatch(expected_sha)), f"invalid expected sha256: {expected_sha!r}")
        dest = artifact_dir / f"{expected_sha}-{filename}"
        if dest.is_file() and sha256_file(dest) == expected_sha:
            return dest, expected_sha, dest.stat().st_size
    else:
        # Without an expected hash, reuse only an artifact previously downloaded from
        # this exact URL. Matching by filename alone can return a different group's file.
        index = _artifact_url_index(cache, url)
        if index.is_file():
            try:
                cached_sha = index.read_text(encoding="utf-8").strip()
            except (OSError, UnicodeDecodeError):
                cached_sha = ""
            if SHA256_RE.fullmatch(cached_sha):
                candidate = artifact_dir / f"{cached_sha}-{filename}"
                if candidate.is_file() and sha256_file(candidate) == cached_sha:
                    return candidate, cached_sha, candidate.stat().st_size
    dest = artifact_dir / f"{expected_sha or 'pending'}-{filename}"
    dest.parent.mkdir(parents=True, exist_ok=True)
    last: Exception | None = None
    for attempt in range(3):
        tmp: Path | None = None
        try:
            with _open_artifact_stream(url, timeout=120) as resp:
                if resp.geturl():
                    validate_url(resp.geturl(), "artifact response")
                fd, tmp_name = tempfile.mkstemp(prefix=filename + ".", suffix=".tmp", dir=str(dest.parent))
                tmp = Path(tmp_name)
                digest = hashlib.sha256()
                total = 0
                with os.fdopen(fd, "wb") as out:
                    while chunk := resp.read(64 * 1024):
                        total += len(chunk)
                        require(total <= MAX_DOWNLOAD_BYTES, f"download exceeds size limit: {url}")
                        digest.update(chunk)
                        out.write(chunk)
            actual = digest.hexdigest()
            if expected_sha is not None:
                require(actual == expected_sha, f"sha256 mismatch for {url}: expected {expected_sha}, got {actual}")
            os.chmod(tmp, 0o644)
            final = artifact_dir / f"{actual}-{filename}"
            os.replace(tmp, final)
            index = _artifact_url_index(cache, url)
            DiskCache._write_atomic(index, actual.encode("utf-8"))
            return final, actual, total
        except (urllib.error.URLError, http.client.HTTPException, TimeoutError, OSError) as exc:
            last = exc
            if tmp is not None:
                with contextlib.suppress(OSError):
                    tmp.unlink()
            if attempt < 2:
                time.sleep(0.5 * (attempt + 1))
        finally:
            if tmp is not None:
                with contextlib.suppress(OSError):
                    tmp.unlink()
    raise BuildError(f"failed to download {url}: {last}")


# ----------------------------- version and metadata -----------------------------

def _version_tokens(version: str) -> list[int | str]:
    tokens: list[int | str] = []
    for num, word in re.findall(r"(\d+)|([A-Za-z]+)", version.lower()):
        if num:
            tokens.append(int(num))
        else:
            word = {"a": "alpha", "b": "beta", "m": "milestone", "cr": "rc", "ga": "", "final": "", "release": ""}.get(word, word)
            if word:
                tokens.append(word)
    return tokens


_QUALIFIER_RANK = {"alpha": 0, "beta": 1, "milestone": 2, "rc": 3, "snapshot": 4, "": 5, "sp": 6}


def compare_versions(left: str, right: str) -> int:
    """Maven-like version ordering; returns -1, 0, or 1."""
    a = _version_tokens(left)
    b = _version_tokens(right)
    for x, y in zip(a, b):
        if isinstance(x, int) and isinstance(y, int):
            if x != y:
                return -1 if x < y else 1
        elif isinstance(x, str) and isinstance(y, str):
            rx = _QUALIFIER_RANK.get(x, 4)
            ry = _QUALIFIER_RANK.get(y, 4)
            if rx != ry:
                return -1 if rx < ry else 1
            if x != y:
                return -1 if x < y else 1
        else:
            return 1 if isinstance(x, int) else -1
    if len(a) == len(b):
        return 0
    rest = a[len(b):] if len(a) > len(b) else b[len(a):]
    first = rest[0]
    if isinstance(first, int):
        return 1 if len(a) > len(b) else -1
    return -1 if len(a) > len(b) else 1


def select_highest_version(versions: list[str] | set[str]) -> str:
    require(bool(versions), "cannot select version from empty list")
    best = sorted(versions)[0]
    for version in sorted(versions)[1:]:
        if compare_versions(version, best) > 0:
            best = version
    return best


def _repo_order(group: str) -> list[str]:
    if group.startswith(("androidx.", "com.android.", "com.google.android.")):
        return ["google", "central"]
    return ["central", "google"]


def _tag(el: ET.Element) -> str:
    return el.tag.rsplit("}", 1)[-1]


def _child(el: ET.Element | None, name: str) -> ET.Element | None:
    if el is None:
        return None
    for item in el:
        if _tag(item) == name:
            return item
    return None


def _children(el: ET.Element | None, name: str) -> list[ET.Element]:
    if el is None:
        return []
    return [item for item in el if _tag(item) == name]


def _text(el: ET.Element | None, *names: str) -> str | None:
    current = el
    for name in names:
        current = _child(current, name)
        if current is None:
            return None
    return (current.text or "").strip() if current is not None else None


def _subst(value: str | None, props: dict[str, str]) -> str | None:
    if value is None:
        return None
    for _ in range(8):
        new = re.sub(r"\$\{([^}]+)\}", lambda m: props.get(m.group(1), m.group(0)), value)
        if new == value:
            break
        value = new
    return value


def _pom_artifact_base(group: str, artifact: str, version: str, repo: str) -> str:
    return f"{REPOS[repo]}/{group.replace('.', '/')}/{artifact}/{version}"


class MetadataLoader:
    def __init__(self, cache: DiskCache):
        self.cache = cache
        self._pom_cache: dict[tuple[str, str, str, str], dict] = {}
        self._meta_cache: dict[tuple[str, str, str], dict] = {}

    def fetch_module_json(self, url: str) -> dict | None:
        raw = self.cache._fetch_metadata(url)
        if raw is None:
            return None
        try:
            return json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise BuildError(f"invalid module metadata {url}: {exc}") from exc

    def fetch_pom_raw(self, group: str, artifact: str, version: str, repo: str) -> ET.Element:
        url = f"{_pom_artifact_base(group, artifact, version, repo)}/{artifact}-{version}.pom"
        raw = self.cache._fetch_metadata(url)
        if raw is None:
            raise FileNotFoundError(url)
        try:
            return ET.fromstring(raw)
        except ET.ParseError as exc:
            raise BuildError(f"invalid POM {url}: {exc}") from exc

    def _effective_pom_any(self, group: str, artifact: str, version: str, preferred: str,
                           stack: tuple) -> dict:
        order = [preferred] + [r for r in _repo_order(group) + ["google", "central"] if r != preferred]
        seen: set[str] = set()
        last: Exception | None = None
        for repo in order:
            if repo in seen:
                continue
            seen.add(repo)
            try:
                return self.effective_pom(group, artifact, version, repo, stack)
            except FileNotFoundError as exc:
                last = exc
        raise FileNotFoundError(str(last))

    def effective_pom(self, group: str, artifact: str, version: str, repo: str,
                      _stack: tuple = ()) -> dict:
        key = (group, artifact, version, repo)
        if key in self._pom_cache:
            return self._pom_cache[key]
        require(key not in _stack, f"cyclic POM parent/import: {group}:{artifact}:{version}")
        stack = _stack + (key,)
        root = self.fetch_pom_raw(group, artifact, version, repo)
        parent = _child(root, "parent")
        p_group = _text(parent, "groupId")
        p_artifact = _text(parent, "artifactId")
        p_version = _text(parent, "version")
        parent_data = None
        if p_group and p_artifact and p_version:
            try:
                parent_data = self._effective_pom_any(p_group, p_artifact, p_version, repo, stack)
            except FileNotFoundError:
                parent_data = None
        own_group = _text(root, "groupId") or p_group or group
        own_version = _text(root, "version") or p_version or version
        props: dict[str, str] = {}
        if parent_data:
            props.update(parent_data["props"])
        props_node = _child(root, "properties")
        if props_node is not None:
            for item in props_node:
                props[_tag(item)] = (item.text or "").strip()
        props.update({
            "project.groupId": own_group,
            "project.version": own_version,
            "project.artifactId": artifact,
            "pom.groupId": own_group,
            "pom.version": own_version,
            "pom.artifactId": artifact,
        })
        if p_group and p_artifact and p_version:
            props.setdefault("project.parent.groupId", p_group)
            props.setdefault("project.parent.version", p_version)
        for _ in range(6):
            changed = False
            for k, v in list(props.items()):
                nv = _subst(v, props)
                if nv != v:
                    props[k] = nv or ""
                    changed = True
            if not changed:
                break

        def parse_dep(node: ET.Element) -> dict:
            scope = _subst(_text(node, "scope"), props) or "compile"
            optional = (_subst(_text(node, "optional"), props) or "").lower() == "true"
            return {
                "group": _subst(_text(node, "groupId"), props) or "",
                "artifact": _subst(_text(node, "artifactId"), props) or "",
                "version": _subst(_text(node, "version"), props),
                "type": _subst(_text(node, "type"), props) or "jar",
                "scope": scope,
                "optional": optional,
            }

        managed: dict[tuple[str, str], str] = {}
        if parent_data:
            managed.update(parent_data["managed"])
        dm_node = _child(root, "dependencyManagement")
        if dm_node is not None:
            for deps_node in _children(dm_node, "dependencies"):
                for node in _children(deps_node, "dependency"):
                    dep = parse_dep(node)
                    if not dep["group"] or not dep["artifact"]:
                        continue
                    if dep["scope"] == "import" and dep["type"] == "pom" and dep["version"]:
                        imported = self._effective_pom_any(dep["group"], dep["artifact"], dep["version"], repo, stack)
                        managed.update(imported["managed"])
                    elif dep["version"]:
                        managed[(dep["group"], dep["artifact"])] = dep["version"]

        deps_map: dict[tuple[str, str], str | None] = {}
        if parent_data:
            for item in parent_data["deps"]:
                deps_map[(item[0], item[1])] = item[2]
        deps_node = _child(root, "dependencies")
        for node in _children(deps_node, "dependency"):
            dep = parse_dep(node)
            if not dep["group"] or not dep["artifact"]:
                continue
            if dep["scope"] in ("test", "provided", "system") or dep["optional"]:
                continue
            ver = dep["version"] or managed.get((dep["group"], dep["artifact"]))
            deps_map[(dep["group"], dep["artifact"])] = ver
        deps = [(g, a, v) for (g, a), v in sorted(deps_map.items())]
        packaging = _subst(_text(root, "packaging"), props) or "jar"
        data = {
            "packaging": packaging,
            "deps": deps,
            "managed": managed,
            "props": props,
        }
        self._pom_cache[key] = data
        return data

    @staticmethod
    def _select_variant(module: dict, prefer_android: bool = True) -> dict | None:
        best = None
        best_score = -10**9
        for variant in module.get("variants", []):
            attrs = variant.get("attributes", {})
            category = attrs.get(MODULE_ATTR_PREFIX + "category")
            name = str(variant.get("name", "")).lower()
            if "source" in name or "doc" in name or category == "documentation":
                continue
            if category != "library":
                continue
            if not variant.get("files") and not variant.get("available-at"):
                continue
            score = 0
            usage = attrs.get(MODULE_ATTR_PREFIX + "usage")
            if usage == "java-runtime":
                score += 30
            elif usage == "java-api":
                score += 10
            else:
                score -= 20
            elems = attrs.get(MODULE_ATTR_PREFIX + "libraryelements")
            if elems in ("aar", "jar"):
                score += 12
            else:
                score -= 10
            env = attrs.get(MODULE_ATTR_PREFIX + "jvm.environment")
            if env == "android":
                score += 20 if prefer_android else -20
            elif env == "standard-jvm":
                score += 4 if prefer_android else 15
            platform_type = attrs.get("org.jetbrains.kotlin.platform.type")
            if platform_type == "androidJvm":
                score += 30 if prefer_android else -30
            elif platform_type in ("jvm", "java"):
                score += 20 if not prefer_android else -20
            if "release" in name:
                score += 3
            if variant.get("files"):
                score += 5
            else:
                score += 4
            if score > best_score:
                best_score = score
                best = variant
        return best

    def _module_from_json(self, module: dict, base_url: str, prefer_android: bool) -> dict:
        chosen = self._select_variant(module, prefer_android)
        require(chosen is not None, "module metadata has no Android/JVM library variant")
        if chosen.get("available-at"):
            target = chosen["available-at"]
            target_url = urllib.parse.urljoin(base_url + "/", target["url"])
            target_json = self.fetch_module_json(target_url)
            require(target_json is not None, f"missing redirected module metadata: {target_url}")
            target_base = target_url.rsplit("/", 1)[0]
            info = self._module_from_json(target_json, target_base, prefer_android)
            return info
        comp = module.get("component", {})
        coord = f"{comp.get('group')}:{comp.get('module')}:{comp.get('version')}"
        files = chosen.get("files") or []
        require(bool(files), f"module variant has no files: {coord}")
        artifact_file = files[0]
        url = urllib.parse.urljoin(base_url + "/", artifact_file["url"])
        deps = []
        for item in chosen.get("dependencies", []):
            ver_obj = item.get("version") or {}
            version = ver_obj.get("strictly") or ver_obj.get("requires") or ver_obj.get("prefers")
            deps.append((item["group"], item["module"], version))
        constraints = []
        for item in chosen.get("dependencyConstraints", []):
            ver_obj = item.get("version") or {}
            version = ver_obj.get("strictly") or ver_obj.get("requires") or ver_obj.get("prefers")
            if version:
                constraints.append((item["group"], item["module"], version))
        packaging = "aar" if url.endswith(".aar") else "jar"
        return {
            "coordinate": coord,
            "deps": deps,
            "constraints": constraints,
            "artifact": {
                "coordinate": coord,
                "url": url,
                "sha256": artifact_file.get("sha256"),
                "size": artifact_file.get("size"),
                "filename": artifact_file.get("name") or PurePosixPath(urllib.parse.urlparse(url).path).name,
                "packaging": packaging,
            },
        }

    def load_metadata(self, group: str, artifact: str, version: str, prefer_android: bool = True) -> dict:
        key = (group, artifact, version, prefer_android)
        if key in self._meta_cache:
            return self._meta_cache[key]
        last: Exception | None = None
        for repo in _repo_order(group):
            base = f"{REPOS[repo]}/{group.replace('.', '/')}/{artifact}/{version}"
            module_url = f"{base}/{artifact}-{version}.module"
            try:
                module = self.fetch_module_json(module_url)
            except BuildError:
                module = None
            if module is not None:
                chosen = self._select_variant(module, prefer_android)
                if chosen is not None:
                    info = self._module_from_json(module, base, prefer_android)
                    self._meta_cache[key] = info
                    return info
            try:
                pom = self.effective_pom(group, artifact, version, repo)
            except FileNotFoundError as exc:
                last = exc
                continue
            packaging = pom["packaging"]
            artifact_info = None
            if packaging != "pom":
                ext = "aar" if packaging in ("aar", "android-aar") else "jar"
                url = f"{base}/{artifact}-{version}.{ext}"
                artifact_info = {
                    "coordinate": f"{group}:{artifact}:{version}",
                    "url": url,
                    "sha256": None,
                    "size": None,
                    "filename": f"{artifact}-{version}.{ext}",
                    "packaging": ext,
                }
            info = {
                "coordinate": f"{group}:{artifact}:{version}",
                "deps": pom["deps"],
                "constraints": [],
                "artifact": artifact_info,
            }
            self._meta_cache[key] = info
            return info
        raise BuildError(f"dependency metadata not found for {group}:{artifact}:{version}: {last}")


def resolve_group(direct: list[tuple[str, ...]], loader: MetadataLoader,
                  prefer_android: bool = True) -> list[dict]:
    dep_requests: dict[tuple[str, str], set[str]] = {}
    cons_requests: dict[tuple[str, str], set[str]] = {}
    packaging_overrides: dict[tuple[str, str], str] = {}
    processed: set[tuple[tuple[str, str], str]] = set()
    infos: dict[tuple[tuple[str, str], str], dict] = {}

    for entry in direct:
        g, a, v = entry[0], entry[1], entry[2]
        pkg = entry[3] if len(entry) > 3 else None
        require(bool(v), f"no version for direct dependency {g}:{a}")
        dep_requests.setdefault((g, a), set()).add(v)
        if pkg:
            packaging_overrides[(g, a)] = pkg

    chosen: dict[tuple[str, str], str] = {}
    while True:
        new_work = False
        for key, versions in dep_requests.items():
            all_versions = set(versions) | cons_requests.get(key, set())
            require(bool(all_versions), f"no version for {key[0]}:{key[1]}")
            current = chosen.get(key)
            best = select_highest_version(all_versions)
            if current != best:
                chosen[key] = best
                new_work = True
        for key, version in sorted(chosen.items()):
            marker = (key, version)
            if marker in processed:
                continue
            processed.add(marker)
            info = loader.load_metadata(key[0], key[1], version, prefer_android)
            infos[marker] = info
            for g, a, v in info.get("deps", []):
                dep_key = (g, a)
                resolved = v
                if not resolved:
                    # Some POM dependencies omit versions and rely on the version already chosen.
                    if dep_key in dep_requests and chosen.get(dep_key):
                        resolved = chosen[dep_key]
                require(bool(resolved), f"missing version for transitive dependency {g}:{a} (from {key[0]}:{key[1]}:{version})")
                dep_requests.setdefault(dep_key, set()).add(resolved)
                new_work = True
            for g, a, v in info.get("constraints", []):
                cons_requests.setdefault((g, a), set()).add(v)
                new_work = True
        if not new_work:
            break

    by_actual: dict[str, dict] = {}
    for key, version in sorted(chosen.items()):
        info = infos[(key, version)]
        artifact = info.get("artifact")
        if not artifact:
            continue
        artifact = dict(artifact)
        override = packaging_overrides.get(key)
        if override and artifact["packaging"] != override:
            old_ext = f".{artifact['packaging']}"
            new_ext = f".{override}"
            if artifact["url"].endswith(old_ext):
                artifact["url"] = artifact["url"][:-len(old_ext)] + new_ext
            if artifact["filename"].endswith(old_ext):
                artifact["filename"] = artifact["filename"][:-len(old_ext)] + new_ext
            artifact["packaging"] = override
            artifact["sha256"] = None
            artifact["size"] = None
        coord = artifact["coordinate"]
        if coord in by_actual:
            require(
                by_actual[coord]["url"] == artifact["url"]
                and by_actual[coord]["sha256"] == artifact["sha256"],
                f"conflicting artifacts for {coord}",
            )
        else:
            by_actual[coord] = artifact
    return [by_actual[coord] for coord in sorted(by_actual)]


def load_dependency_lock(path: Path = LOCK_PATH) -> dict[str, list[dict]]:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise BuildError(f"failed to read dependency lock {path}: {exc}") from exc
    require(isinstance(data, dict) and data.get("format_version") == 1, "unsupported dependencies.json format_version")
    groups = data.get("groups")
    require(isinstance(groups, dict), "dependencies.json missing groups object")
    result: dict[str, list[dict]] = {}
    for group, entries in groups.items():
        require(group in DIRECT_GROUPS, f"unknown dependency group: {group}")
        require(isinstance(entries, list), f"dependency group {group} must be a list")
        seen: set[str] = set()
        validated: list[dict] = []
        for entry in entries:
            require(isinstance(entry, dict), f"invalid lock entry in {group}")
            coord = entry.get("coordinate", "")
            sha = entry.get("sha256", "")
            url = entry.get("official_url", "")
            require(isinstance(coord, str) and len(coord.split(":")) == 3, f"invalid coordinate: {coord!r}")
            parts = coord.split(":")
            for value, label in zip(parts, ("group", "artifact", "version")):
                validate_coord_part(value, label)
            require(coord not in seen, f"duplicate coordinate in {group}: {coord}")
            seen.add(coord)
            require(isinstance(url, str), f"invalid URL for {coord}")
            validate_url(url, coord)
            require(isinstance(sha, str) and bool(SHA256_RE.fullmatch(sha)), f"invalid sha256 for {coord}")
            fname = PurePosixPath(urllib.parse.urlparse(url).path).name
            require(
                bool(fname) and "." in fname and fname.endswith((".aar", ".jar", ".pom")),
                f"invalid dependency filename for {coord}",
            )
            validated.append({
                "coordinate": coord,
                "official_url": url,
                "sha256": sha,
                "bytes": entry.get("bytes"),
            })
        result[group] = validated
    for group in DIRECT_GROUPS:
        require(group in result, f"dependencies.json missing group: {group}")
    return result


def write_lock(cache: DiskCache, path: Path = LOCK_PATH) -> None:
    loader = MetadataLoader(cache)
    groups: dict[str, list[dict]] = {}
    total = 0
    for group_name, direct in DIRECT_GROUPS.items():
        log(f"Resolving {group_name} dependencies")
        artifacts = resolve_group(direct, loader, prefer_android=(group_name == "runtime"))
        entries = []
        for artifact in artifacts:
            url = artifact["url"]
            sha = artifact.get("sha256")
            size = artifact.get("size")
            if not sha:
                _, sha, size = download_to_cache(cache, url, None)
            entry = {
                "coordinate": artifact["coordinate"],
                "official_url": url,
                "sha256": sha,
            }
            if size is not None:
                entry["bytes"] = int(size)
            entries.append(entry)
        entries.sort(key=lambda e: e["coordinate"])
        groups[group_name] = entries
        total += len(entries)
    payload = {"format_version": 1, "groups": groups}
    text = json.dumps(payload, indent=2, ensure_ascii=False) + "\n"
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix=path.name + ".", dir=str(path.parent))
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as stream:
            stream.write(text)
        os.replace(tmp, path)
    finally:
        with contextlib.suppress(OSError):
            os.unlink(tmp)
    log(f"Wrote {path} ({total} locked artifacts)")


# ----------------------------- tools and cache stages -----------------------------

def find_sdk() -> Path:
    candidates = []
    for var in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        if os.environ.get(var):
            candidates.append(Path(os.environ[var]))
    candidates.append(Path.home() / ("Library/Android/sdk" if sys.platform == "darwin" else "Android/Sdk"))
    for path in candidates:
        if path.is_dir():
            return path
    raise BuildError(
        "Android SDK not found. Install Android SDK cmdline-tools and set ANDROID_HOME "
        "(for example: sdkmanager 'platforms;android-37.0' 'build-tools;37.0.0')."
    )


def find_platform_dir(sdk: Path) -> Path:
    platforms = sdk / "platforms"
    exact = [platforms / f"android-{COMPILE_SDK}.0", platforms / f"android-{COMPILE_SDK}"]
    for path in exact:
        if (path / "android.jar").is_file():
            return path
    if platforms.is_dir():
        matches = sorted(
            (p for p in platforms.iterdir() if p.name.startswith(f"android-{COMPILE_SDK}") and (p / "android.jar").is_file()),
            reverse=True,
        )
        if matches:
            return matches[0]
    installed = sorted(p.name for p in platforms.iterdir()) if platforms.is_dir() else []
    raise BuildError(
        f"Android SDK platform {COMPILE_SDK} (android.jar) is not installed under {platforms} "
        f"(found: {', '.join(installed) or 'none'}). Install it with: sdkmanager 'platforms;android-{COMPILE_SDK}.0'"
    )


def find_build_tools(sdk: Path) -> Path:
    path = sdk / "build-tools" / BUILD_TOOLS_VERSION
    needed = ("aapt2", "d8" if False else "zipalign", "apksigner")
    if not path.is_dir() or not all((path / name).is_file() for name in needed):
        raise BuildError(
            f"Android SDK Build-Tools {BUILD_TOOLS_VERSION} is not installed under {sdk / 'build-tools'}. "
            f"Install it with: sdkmanager 'build-tools;{BUILD_TOOLS_VERSION}'"
        )
    return path


def find_jdk() -> tuple[Path | None, str, str, str]:
    java_home = Path(os.environ["JAVA_HOME"]) if os.environ.get("JAVA_HOME") else None
    if java_home is not None:
        java = java_home / "bin" / "java"
        javac = java_home / "bin" / "javac"
        keytool = java_home / "bin" / "keytool"
        paths = (str(java), str(javac), str(keytool))
        if java.is_file() and javac.is_file() and keytool.is_file():
            return java_home, *paths
        raise BuildError(
            f"JAVA_HOME is set to {java_home} but java/javac/keytool were not found there. "
            "Install JDK 21 (for example Temurin 21) and point JAVA_HOME to it."
        )
    java = shutil.which("java")
    javac = shutil.which("javac")
    keytool = shutil.which("keytool")
    if not (java and javac and keytool):
        raise BuildError(
            "JDK 21 not found (java/javac/keytool missing). Install Temurin 21 or another JDK 17+ "
            "and set JAVA_HOME."
        )
    return None, java, javac, keytool


def tool_env(java_home: Path | None) -> dict[str, str]:
    env = dict(os.environ)
    if java_home is not None:
        env["JAVA_HOME"] = str(java_home)
        current = env.get("PATH", "")
        env["PATH"] = f"{java_home / 'bin'}{os.pathsep}{current}" if current else str(java_home / "bin")
    return env


class AndroidTools:
    def __init__(self):
        self.sdk = find_sdk()
        self.platform = find_platform_dir(self.sdk)
        self.android_jar = self.platform / "android.jar"
        self.build_tools = find_build_tools(self.sdk)
        self.aapt2 = self.build_tools / "aapt2"
        self.zipalign = self.build_tools / "zipalign"
        self.apksigner = self.build_tools / "apksigner"
        self.adb = self.sdk / "platform-tools" / "adb"
        self.java_home, self.java, self.javac, self.keytool = find_jdk()
        self.env = tool_env(self.java_home)


@contextlib.contextmanager
def _file_lock(path: Path):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a+") as lock_file:
        fcntl.flock(lock_file.fileno(), fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(lock_file.fileno(), fcntl.LOCK_UN)


STAGE_CACHE_KEEP = 5
STAGE_KEY_RE = re.compile(r"^[0-9a-f]{64}$")
_ACTIVE_STAGE_DIRS: set[Path] = set()
_STAGE_LOCK = threading.Lock()


def prune_stage_cache(cache: DiskCache, category: str, keep: int = STAGE_CACHE_KEEP,
                      protect: Path | None = None) -> None:
    """Keep only recent hash-named stage directories in this category."""
    parent = cache.root / "stages" / category
    if not parent.is_dir():
        return
    entries: list[tuple[float, str, Path]] = []
    for path in parent.iterdir():
        if path.is_symlink() or not path.is_dir():
            continue
        if not STAGE_KEY_RE.fullmatch(path.name):
            continue
        if path.parent.resolve() != parent.resolve():
            continue
        try:
            mtime = path.stat().st_mtime
        except OSError:
            continue
        entries.append((mtime, path.name, path))
    entries.sort(key=lambda item: (item[0], item[1]), reverse=True)
    keep_paths: set[Path] = set()
    if protect is not None and protect.parent.resolve() == parent.resolve():
        keep_paths.add(protect)
    with _STAGE_LOCK:
        active_snapshot = list(_ACTIVE_STAGE_DIRS)
    for active in active_snapshot:
        if active.parent.resolve() == parent.resolve():
            keep_paths.add(active)
    for _, _, path in entries:
        if len(keep_paths) >= keep:
            break
        keep_paths.add(path)
    for _, _, path in entries:
        if path in keep_paths:
            continue
        if not STAGE_KEY_RE.fullmatch(path.name) or path.parent.resolve() != parent.resolve():
            continue
        shutil.rmtree(path, ignore_errors=True)


def cache_stage(cache: DiskCache, category: str, key: str, producer, *,
                keep: int = STAGE_CACHE_KEEP) -> Path:
    dest = cache.root / "stages" / category / key
    marker = dest / ".complete"
    if marker.is_file():
        with _STAGE_LOCK:
            _ACTIVE_STAGE_DIRS.add(dest)
        with contextlib.suppress(OSError):
            os.utime(dest, None)
        prune_stage_cache(cache, category, keep=keep, protect=dest)
        return dest
    lock_path = cache.root / "locks" / f"{category}-{key}.lock"
    with _file_lock(lock_path):
        if marker.is_file():
            with _STAGE_LOCK:
                _ACTIVE_STAGE_DIRS.add(dest)
            with contextlib.suppress(OSError):
                os.utime(dest, None)
            prune_stage_cache(cache, category, keep=keep, protect=dest)
            return dest
        parent = dest.parent
        parent.mkdir(parents=True, exist_ok=True)
        tmp = Path(tempfile.mkdtemp(prefix=key[:12] + ".", dir=str(parent)))
        try:
            producer(tmp)
            (tmp / ".complete").write_text("ok\n", encoding="utf-8")
            if dest.exists():
                shutil.rmtree(dest)
            os.replace(tmp, dest)
        except BaseException:
            shutil.rmtree(tmp, ignore_errors=True)
            raise
        with _STAGE_LOCK:
            _ACTIVE_STAGE_DIRS.add(dest)
        with contextlib.suppress(OSError):
            os.utime(dest, None)
        prune_stage_cache(cache, category, keep=keep, protect=dest)
    return dest


def publish_file_atomically(src: Path, dst: Path) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix=dst.name + ".", suffix=".tmp", dir=str(dst.parent))
    os.close(fd)
    try:
        shutil.copyfile(src, tmp)
        os.chmod(tmp, 0o644)
        os.replace(tmp, dst)
    finally:
        with contextlib.suppress(OSError):
            os.unlink(tmp)


def fetch_locked(cache: DiskCache, entries: list[dict], offline: bool, jobs: int = 1) -> dict[str, Path]:
    paths: dict[str, Path] = {}
    todo: list[tuple[str, str, str]] = []
    for entry in entries:
        coord = entry["coordinate"]
        url = entry["official_url"]
        sha = entry["sha256"]
        filename = PurePosixPath(urllib.parse.urlparse(url).path).name
        existing = cache.root / "artifacts" / f"{sha}-{filename}"
        if existing.is_file() and sha256_file(existing) == sha:
            paths[coord] = existing
            continue
        if offline:
            raise BuildError(
                f"offline build is missing cached artifact {coord} ({sha}); "
                f"cache is {cache.root}"
            )
        todo.append((coord, url, sha))
    if todo:
        def fetch_one(item: tuple[str, str, str]) -> tuple[str, Path]:
            coord, url, sha = item
            path, actual, _ = download_to_cache(cache, url, sha)
            require(actual == sha, f"sha256 mismatch for {coord}")
            return coord, path
        workers = max(1, min(jobs, len(todo)))
        if workers == 1:
            for item in todo:
                coord, path = fetch_one(item)
                paths[coord] = path
        else:
            with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
                for coord, path in pool.map(fetch_one, todo):
                    paths[coord] = path
    return paths


def safe_extract_zip(archive_path: Path, dest: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(archive_path) as archive:
        infos = archive.infolist()
        require(len(infos) <= MAX_ARCHIVE_ENTRIES, f"archive has too many entries: {archive_path}")
        total = 0
        for info in infos:
            if info.is_dir():
                continue
            rel = validate_safe_relpath(info.filename)
            mode = (info.external_attr >> 16) & 0o170000
            require(mode != 0o120000, f"symlink entry rejected: {info.filename!r}")
            target = dest.joinpath(*rel.parts)
            target.parent.mkdir(parents=True, exist_ok=True)
            with archive.open(info) as src, target.open("wb") as out:
                while chunk := src.read(64 * 1024):
                    total += len(chunk)
                    require(total <= MAX_EXPANDED_BYTES, f"archive expands beyond limit: {archive_path}")
                    out.write(chunk)


def extract_runtime_artifacts(cache: DiskCache, entries: list[dict], artifact_paths: dict[str, Path]) -> dict:
    """Return runtime library jars, extracted AAR dirs, manifests, resources, native libs."""
    jars: list[Path] = []
    coord_jars: dict[str, Path] = {}
    aar_dirs: list[Path] = []
    manifest_files: list[Path] = []
    res_dirs: list[Path] = []
    jni_dirs: list[Path] = []
    asset_dirs: list[Path] = []
    rules: list[Path] = []
    for entry in entries:
        coord = entry["coordinate"]
        path = artifact_paths[coord]
        if path.name.endswith(".jar"):
            jars.append(path)
            coord_jars[coord] = path
            continue
        require(path.name.endswith(".aar"), f"unsupported runtime artifact type for {coord}: {path.name}")
        sha = entry["sha256"]

        def do_extract(tmp: Path, src: Path = path) -> None:
            safe_extract_zip(src, tmp)

        out = cache_stage(cache, "aar", sha, do_extract, keep=200)
        aar_dirs.append(out)
        classes = out / "classes.jar"
        if classes.is_file():
            jars.append(classes)
            coord_jars[coord] = classes
        libs_dir = out / "libs"
        if libs_dir.is_dir():
            jars.extend(sorted(libs_dir.glob("*.jar")))
        manifest = out / "AndroidManifest.xml"
        if manifest.is_file():
            manifest_files.append(manifest)
        res = out / "res"
        if res.is_dir() and any(p.is_file() for p in res.rglob("*")):
            res_dirs.append(res)
        jni = out / "jni"
        if jni.is_dir():
            jni_dirs.append(jni)
        assets = out / "assets"
        if assets.is_dir():
            asset_dirs.append(assets)
        pg = out / "proguard.txt"
        if pg.is_file() and pg.stat().st_size > 0:
            rules.append(pg)
    return {
        "jars": jars,
        "coord_jars": coord_jars,
        "aar_dirs": aar_dirs,
        "manifests": manifest_files,
        "res_dirs": res_dirs,
        "jni_dirs": jni_dirs,
        "asset_dirs": asset_dirs,
        "rules": rules,
    }


def lock_hash(lock: dict[str, list[dict]]) -> str:
    return hash_parts(json.dumps(lock, sort_keys=True, separators=(",", ":")).encode())


def create_jar_from_dir(source: Path, jar_path: Path) -> None:
    files = sorted(p for p in source.rglob("*") if p.is_file())
    with zipfile.ZipFile(jar_path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for path in files:
            info = zipfile.ZipInfo(path.relative_to(source).as_posix(), date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            archive.writestr(info, path.read_bytes())


def _preprocess_main_manifest(variant: str, out_path: Path) -> None:
    main = MOBILE_ROOT / "AndroidManifest.xml"
    require(main.is_file(), f"missing main manifest: {main}")
    tree = ET.parse(main)
    root = tree.getroot()
    android_ns = "http://schemas.android.com/apk/res/android"
    ET.register_namespace("android", android_ns)
    root.set("package", APP_ID)
    root.set(f"{{{android_ns}}}versionCode", str(VERSION_CODE))
    root.set(f"{{{android_ns}}}versionName", VERSION_NAME)
    for child in list(root):
        if _tag(child) == "uses-sdk":
            root.remove(child)
    app = None
    for child in root:
        if _tag(child) == "application":
            app = child
            break
    if app is not None and variant == "debug":
        app.set(f"{{{android_ns}}}debuggable", "true")
    out_path.write_bytes(b'<?xml version="1.0" encoding="utf-8"?>\n' + ET.tostring(root, encoding="utf-8"))


def manifest_packages(manifest_files: list[Path]) -> set[str]:
    packages: set[str] = set()
    for path in manifest_files:
        try:
            root = ET.parse(path).getroot()
        except ET.ParseError as exc:
            raise BuildError(f"invalid library manifest {path}: {exc}") from exc
        pkg = root.attrib.get("package")
        if pkg:
            packages.add(pkg)
    return packages


def compile_resources_dir(tools: AndroidTools, res_dir: Path, out_zip: Path) -> None:
    run_cmd(
        [str(tools.aapt2), "compile", "--dir", str(res_dir), "-o", str(out_zip)],
        env=tools.env,
        timeout=180,
    )


# ----------------------------- per-variant build -----------------------------

VARIANT_CONFIG = {
    "debug": {"debug": True},
    "release": {"debug": False},
}


UNIFFI_BINDINGS_DIR = SHARED_ROOT / "kotlin" / "uniffi"


def _package_roots(variant: str, scope: str = "mobile") -> list[Path]:
    roots = [SHARED_ROOT, SHARED_ROOT / variant]
    if scope == "mobile":
        roots += [MOBILE_ROOT, MOBILE_ROOT / variant]
    elif scope == "tv":
        roots += [TV_ROOT, TV_ROOT / variant]
    elif scope != "shared":
        raise BuildError(f"unknown source scope: {scope}")
    return roots


def _is_within(path: Path, parent: Path) -> bool:
    try:
        path.relative_to(parent)
        return True
    except ValueError:
        return False


def variant_sources(variant: str, *, include_uniffi: bool = False, scope: str = "mobile") -> list[Path]:
    files: list[Path] = []
    uniffi_resolved = UNIFFI_BINDINGS_DIR.resolve()
    for base in _package_roots(variant, scope):
        root = base / "kotlin"
        if root.is_dir():
            for path in sorted(root.rglob("*.kt")):
                if not include_uniffi and _is_within(path.resolve(), uniffi_resolved):
                    continue
                files.append(path)
    return files


def variant_res_dirs(variant: str, scope: str = "mobile") -> list[Path]:
    dirs = []
    for base in _package_roots(variant, scope):
        path = base / "res"
        if path.is_dir() and any(p.is_file() for p in path.rglob("*")):
            dirs.append(path)
    return dirs


def compile_library_res_cached(cache: DiskCache, tools: AndroidTools, res_dir: Path) -> Path:
    """Cache aapt2 compile output per extracted library AAR directory."""
    aar_sha = res_dir.parent.name
    key = hash_parts("aapt-lib-v1", aar_sha, BUILD_TOOLS_VERSION, tools.aapt2.stat().st_size)

    def produce(tmp: Path) -> None:
        compile_resources_dir(tools, res_dir, tmp / "res.zip")

    stage = cache_stage(cache, "aapt_lib", key, produce, keep=200)
    return stage / "res.zip"


def prepare_resources(cache: DiskCache, tools: AndroidTools, lock: dict, variant: str,
                      artifact_paths: dict[str, Path], jobs: int,
                      runtime: dict | None = None) -> Path:
    libs = runtime if runtime is not None else extract_runtime_artifacts(cache, lock["runtime"], artifact_paths)
    res_inputs = [(p, "lib") for p in libs["res_dirs"]]
    own_res = variant_res_dirs(variant)
    res_inputs += [(p, "own") for p in own_res]
    main_manifest = MOBILE_ROOT / "AndroidManifest.xml"
    variant_manifest = MOBILE_ROOT / variant / "AndroidManifest.xml"
    own_resource_files = sorted(
        (f for root in own_res for f in root.rglob("*") if f.is_file()),
        key=lambda f: str(f),
    )
    key = hash_parts(
        "resources-v6", variant, lock_hash(lock), build_py_hash(),
        tools.aapt2.stat().st_size, BUILD_TOOLS_VERSION, COMPILE_SDK, TARGET_SDK, MIN_SDK,
        APP_ID, VERSION_NAME, VERSION_CODE, main_manifest,
        variant_manifest if variant_manifest.is_file() else "no-variant-manifest",
        [p for p, _ in res_inputs],
        [(str(f), sha256_file(f)) for f in own_resource_files],
        [p.stat().st_size for p in libs["manifests"]],
    )

    def produce(tmp: Path) -> None:
        merged_manifest = tmp / "AndroidManifest.xml"
        main_processed = tmp / "main-manifest.xml"
        _preprocess_main_manifest(variant, main_processed)
        merger_entries = lock["manifest_merger"]
        merger_jars = [str(artifact_paths[e["coordinate"]]) for e in merger_entries]
        libs_arg = os.pathsep.join(str(p) for p in sorted(libs["manifests"]))
        cmd = [
            tools.java, "-Xmx1536m", "-cp", os.pathsep.join(merger_jars),
            "com.android.manifmerger.Merger",
            "--main", str(main_processed),
            "--out", str(merged_manifest),
            "--placeholder", f"applicationId={APP_ID}",
            "--placeholder", f"packageName={APP_ID}",
            "--remove-tools-declarations",
            "--disable-minSdkLibrary-check",
        ]
        if libs_arg:
            cmd += ["--libs", libs_arg]
        run_cmd(cmd, env=tools.env, timeout=240)
        # Manifest Merger 32.x rejects <uses-sdk> in the main manifest; inject it into
        # the merged result as aapt2 link still needs the final SDK range.
        merged_tree = ET.parse(merged_manifest)
        merged_root = merged_tree.getroot()
        ET.register_namespace("android", "http://schemas.android.com/apk/res/android")
        for child in list(merged_root):
            if _tag(child) == "uses-sdk":
                merged_root.remove(child)
        uses_sdk = ET.Element("uses-sdk")
        android_ns = "http://schemas.android.com/apk/res/android"
        uses_sdk.set(f"{{{android_ns}}}minSdkVersion", str(MIN_SDK))
        uses_sdk.set(f"{{{android_ns}}}targetSdkVersion", str(TARGET_SDK))
        merged_root.insert(0, uses_sdk)
        merged_tree.write(merged_manifest, encoding="utf-8", xml_declaration=True)
        merged_text = merged_manifest.read_text(encoding="utf-8")
        required = (
            "androidx.startup.InitializationProvider",
            "androidx.profileinstaller.ProfileInstallReceiver",
            f"{APP_ID}.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION",
        )
        for needle in required:
            require(needle in merged_text, f"merged manifest is missing required component/permission: {needle}")

        compiled_lib: list[Path] = []
        compiled_own: list[Path] = []
        with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
            lib_futures = [
                pool.submit(compile_library_res_cached, cache, tools, res_dir)
                for res_dir, kind in res_inputs if kind == "lib"
            ]
            own_jobs: list[tuple[Path, Path]] = []
            for idx, (res_dir, kind) in enumerate(res_inputs):
                if kind == "own":
                    out_zip = tmp / f"own-res-{idx:03d}.zip"
                    own_jobs.append((res_dir, out_zip))
            own_futures = [
                pool.submit(compile_resources_dir, tools, res_dir, out_zip)
                for res_dir, out_zip in own_jobs
            ]
            compiled_lib = [fut.result() for fut in lib_futures]
            for fut in own_futures:
                fut.result()
            compiled_own = [out_zip for _, out_zip in own_jobs]

        gen_dir = tmp / "gen"
        gen_dir.mkdir()
        aapt_rules = tmp / "aapt_rules.txt"
        base_apk = tmp / "base.apk"
        packages = manifest_packages(libs["manifests"])
        extra = [p for p in sorted(packages) if p != APP_ID]
        link = [
            str(tools.aapt2), "link",
            "-I", str(tools.android_jar),
            "--manifest", str(merged_manifest),
            "--java", str(gen_dir),
            "--proguard", str(aapt_rules),
            "--auto-add-overlay",
            "--min-sdk-version", str(MIN_SDK),
            "--target-sdk-version", str(TARGET_SDK),
            "--version-code", str(VERSION_CODE),
            "--version-name", VERSION_NAME,
        ]
        if variant == "release":
            # Keep R.* IDs non-final during Kotlin compilation so R8's resource shrinker
            # sees every R.string / R.drawable field reference before inlining them.
            link.append("--non-final-ids")
        if extra:
            link += ["--extra-packages", ":".join(extra)]
        for path in compiled_lib + compiled_own:
            link += ["-R", str(path)]
        link += ["-o", str(base_apk)]
        run_cmd(link, env=tools.env, timeout=300)

        java_sources = sorted(str(p) for p in gen_dir.rglob("*.java"))
        require(bool(java_sources), "aapt2 link generated no R.java files")
        r_classes = tmp / "r_classes"
        r_classes.mkdir()
        run_cmd(
            [tools.javac, "-encoding", "UTF-8", "--release", "17",
             "-classpath", str(tools.android_jar), "-d", str(r_classes), *java_sources],
            env=tools.env,
            timeout=180,
        )
        create_jar_from_dir(r_classes, tmp / "R.jar")

    out = cache_stage(cache, "resources", key, produce)
    return out


def build_py_hash() -> str:
    return sha256_file(Path(__file__).resolve())


def compiler_paths(artifact_paths: dict[str, Path], lock: dict) -> tuple[list[Path], list[Path], Path]:
    compiler_jars: list[Path] = []
    plugins: list[Path] = []
    r8: Path | None = None
    for entry in lock["compiler"]:
        coord = entry["coordinate"]
        path = artifact_paths[coord]
        if coord.startswith("com.android.tools:r8:"):
            r8 = path
        elif coord.startswith(("org.jetbrains.kotlin:kotlin-compose-compiler-plugin-embeddable:",
                               "org.jetbrains.kotlin:kotlin-serialization-compiler-plugin-embeddable:",
                               "dev.zacsweers.metro:compiler:")):
            plugins.append(path)
        else:
            compiler_jars.append(path)
    require(len(plugins) == 3, "compiler lock must include Compose, serialization, and Metro compiler plugins")
    require(r8 is not None, "compiler lock must include com.android.tools:r8")
    return sorted(compiler_jars), sorted(plugins), r8


def kotlin_plugin_flags(plugins: list[Path]) -> list[str]:
    flags = [f"-Xplugin={plugin}" for plugin in plugins]
    flags += ["-P", "plugin:dev.zacsweers.metro.compiler:enabled=true"]
    return flags


def compile_uniffi_stage(cache: DiskCache, tools: AndroidTools, lock: dict,
                         artifact_paths: dict[str, Path], runtime: dict, jobs: int = 1) -> Path:
    """Precompile generated UniFFI Kotlin JNI bindings once without Compose/Metro/Serialization plugins."""
    uniffi_sources = sorted(UNIFFI_BINDINGS_DIR.rglob("*.kt")) if UNIFFI_BINDINGS_DIR.is_dir() else []
    require(
        bool(uniffi_sources),
        "UniFFI Kotlin JNI bindings are missing (apps/android/shared/kotlin/uniffi/). "
        "Generate them with ./scripts/generate-bindings.sh or ./scripts/build-android.sh",
    )
    compiler_jars, _, _ = compiler_paths(artifact_paths, lock)
    uniffi_cp_jars = [
        path for coord, path in sorted(runtime["coord_jars"].items())
        if coord.startswith((
            "org.jetbrains.kotlin:kotlin-stdlib:",
            "org.jetbrains.kotlinx:kotlinx-coroutines-core",
            "org.jetbrains:annotations:",
        ))
    ]
    key = hash_parts(
        "uniffi-v2", KOTLIN_VERSION,
        [(str(p.relative_to(UNIFFI_BINDINGS_DIR)), sha256_file(p)) for p in uniffi_sources],
        [(p.name, p.stat().st_size) for p in uniffi_cp_jars],
    )

    def produce(tmp: Path) -> None:
        classes = tmp / "classes"
        classes.mkdir()
        classpath = [str(tools.android_jar)] + [str(p) for p in uniffi_cp_jars]
        cmd = [
            tools.java, "-Xmx2048m", *SHORT_JVM_FLAGS,
            "-cp", os.pathsep.join(str(p) for p in compiler_jars),
            "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
            "-no-stdlib", "-no-reflect", "-jvm-target", "17",
            f"-Xbackend-threads={max(1, jobs)}",
            "-classpath", os.pathsep.join(classpath),
            "-d", str(classes),
            *[str(p) for p in uniffi_sources],
        ]
        run_cmd(cmd, env=tools.env, timeout=300)
        require(
            any(p.relative_to(classes).as_posix().startswith("uniffi/") for p in classes.rglob("*.class")),
            "Kotlin compiler produced no UniFFI binding classes",
        )
        create_jar_from_dir(classes, tmp / "uniffi-classes.jar")

    return cache_stage(cache, "uniffi", key, produce)


def compile_kotlin_stage(cache: DiskCache, tools: AndroidTools, lock: dict, variant: str,
                         artifact_paths: dict[str, Path], runtime: dict, r_jar: Path,
                         uniffi_jar: Path, jobs: int, scope: str = "mobile",
                         diagnostics: bool = False) -> Path:
    sources = variant_sources(variant, include_uniffi=False, scope=scope)
    require(bool(sources), f"no Kotlin sources found for {scope}/{variant}")
    compiler_jars, plugins, _ = compiler_paths(artifact_paths, lock)
    key = hash_parts(
        "kotlin-v7", scope, variant, diagnostics, KOTLIN_VERSION, METRO_VERSION, build_py_hash(),
        lock_hash({k: lock[k] for k in ("runtime", "compiler")}),
        [sha256_file(p) for p in sources],
        r_jar, uniffi_jar,
        [p.stat().st_size for p in runtime["jars"]],
    )

    def produce(tmp: Path) -> None:
        build_config = tmp / "BuildConfig.kt"
        build_config.write_text(
            "package io.github.veloxmediastudio.velox\n\n"
            "object BuildConfig {\n"
            f"    const val DEBUG: Boolean = {'true' if variant == 'debug' else 'false'}\n"
            f"    const val DIAGNOSTICS: Boolean = {'true' if diagnostics or variant == 'debug' else 'false'}\n"
            f"    const val APPLICATION_ID: String = {json.dumps(APP_ID)}\n"
            f"    const val VERSION_NAME: String = {json.dumps(VERSION_NAME)}\n"
            f"    const val VERSION_CODE: Int = {VERSION_CODE}\n"
            "}\n",
            encoding="utf-8",
        )
        classes = tmp / "classes"
        classes.mkdir()
        plugin_flags = kotlin_plugin_flags(plugins)
        classpath = [str(tools.android_jar), str(r_jar), str(uniffi_jar)] + [str(p) for p in runtime["jars"]]
        cmd = [
            tools.java, "-Xmx2048m", *SHORT_JVM_FLAGS,
            "-cp", os.pathsep.join(str(p) for p in compiler_jars),
            "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
            "-no-stdlib", "-no-reflect", "-jvm-target", "17",
            f"-Xbackend-threads={max(1, jobs)}",
            *plugin_flags,
            "-classpath", os.pathsep.join(classpath),
            "-d", str(classes),
            *[str(p) for p in sources],
            str(build_config),
        ]
        run_cmd(cmd, env=tools.env, timeout=420)
        expected_prefix = NAMESPACE.replace(".", "/") + "/"
        require(
            any(p.relative_to(classes).as_posix().startswith(expected_prefix) for p in classes.rglob("*.class")),
            "Kotlin compiler produced no application classes",
        )
        create_jar_from_dir(classes, tmp / "app-classes.jar")

    return cache_stage(cache, "kotlin", key, produce)


def library_jars(runtime: dict) -> list[Path]:
    return sorted(runtime["jars"])


def debug_library_dex_stage(cache: DiskCache, tools: AndroidTools, lock: dict, runtime: dict,
                            artifact_paths: dict[str, Path], jobs: int) -> Path:
    _, _, r8 = compiler_paths(artifact_paths, lock)
    jars = library_jars(runtime)
    key = hash_parts("libdex-v4", DEX_CACHE_VERSION, lock_hash({"runtime": lock["runtime"]}),
                     r8.stat().st_size, MIN_SDK, sha256_file(r8))

    def produce(tmp: Path) -> None:
        out = tmp / "dex"
        out.mkdir()
        cmd = [
            tools.java, "-Xmx2048m", "-cp", str(r8), "com.android.tools.r8.D8",
            "--thread-count", str(max(1, jobs)),
            "--min-api", str(MIN_SDK), "--lib", str(tools.android_jar),
            "--output", str(out), *[str(p) for p in jars],
        ]
        run_cmd(cmd, env=tools.env, timeout=420)
        require(bool(list(out.glob("classes*.dex"))), "D8 produced no dex files for libraries")

    return cache_stage(cache, "libdex", key, produce)


def uniffi_dex_stage(cache: DiskCache, tools: AndroidTools, lock: dict,
                     artifact_paths: dict[str, Path], uniffi_jar: Path,
                     runtime_jars: list[Path], jobs: int = 1) -> Path:
    """Pre-dex generated UniFFI classes once so incremental app edits never re-dex them."""
    _, _, r8 = compiler_paths(artifact_paths, lock)
    key = hash_parts("uniffidex-v1", DEX_CACHE_VERSION, uniffi_jar, MIN_SDK, sha256_file(r8))

    def produce(tmp: Path) -> None:
        out = tmp / "dex"
        out.mkdir()
        cmd = [
            tools.java, "-Xmx2048m", *SHORT_JVM_FLAGS,
            "-cp", str(r8), "com.android.tools.r8.D8",
            "--thread-count", str(max(1, jobs)),
            "--min-api", str(MIN_SDK), "--lib", str(tools.android_jar),
            *[arg for p in runtime_jars for arg in ("--classpath", str(p))],
            "--output", str(out), str(uniffi_jar),
        ]
        run_cmd(cmd, env=tools.env, timeout=300)
        require(bool(list(out.glob("classes*.dex"))), "D8 produced no dex files for UniFFI classes")

    return cache_stage(cache, "uniffidex", key, produce)


def own_dex_stage(cache: DiskCache, tools: AndroidTools, lock: dict, variant: str,
                  artifact_paths: dict[str, Path], app_jar: Path, uniffi_jar: Path, r_jar: Path,
                  runtime_jars: list[Path], jobs: int = 1) -> Path:
    _, _, r8 = compiler_paths(artifact_paths, lock)
    key = hash_parts("owndex-v5", variant, DEX_CACHE_VERSION, app_jar, r_jar, MIN_SDK,
                     sha256_file(r8), build_py_hash())

    def produce(tmp: Path) -> None:
        out = tmp / "dex"
        out.mkdir()
        cp_jars = list(runtime_jars) + [uniffi_jar]
        cmd = [
            tools.java, "-Xmx2048m", *SHORT_JVM_FLAGS,
            "-cp", str(r8), "com.android.tools.r8.D8",
            "--thread-count", str(max(1, jobs)),
            "--min-api", str(MIN_SDK), "--lib", str(tools.android_jar),
            *[arg for p in cp_jars for arg in ("--classpath", str(p))],
            "--output", str(out), str(app_jar), str(r_jar),
        ]
        run_cmd(cmd, env=tools.env, timeout=300)
        require(bool(list(out.glob("classes*.dex"))), "D8 produced no dex files for app classes")

    return cache_stage(cache, "owndex", key, produce)


DEFAULT_PROGUARD_RULES = """\
# Native methods
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
# Enums
-keepclassmembers enum * {
    public static **[] values();
    public static ** valueOf(java.lang.String);
}
# Parcelable
-keepclassmembers class * implements android.os.Parcelable {
    public static final android.os.Parcelable$Creator CREATOR;
}
# @Keep
-keep @androidx.annotation.Keep class * { *; }
-keepclasseswithmembers class * {
    @androidx.annotation.Keep <methods>;
}
-keepclasseswithmembers class * {
    @androidx.annotation.Keep <fields>;
}
# kotlinx.serialization
-keepattributes *Annotation*, InnerClasses, Signature, Exceptions, EnclosingMethod
-keepclassmembers class * {
    @kotlinx.serialization.SerializeWith <methods>;
}
-keep,includedescriptorclasses class **$$serializer { *; }
-keepclassmembers class * implements kotlinx.serialization.KSerializer { *; }
-keepclassmembers @kotlinx.serialization.Serializable class ** {
    *** Companion;
    *** serializer(...);
}
-keepclasseswithmembers class ** {
    kotlinx.serialization.KSerializer serializer(...);
}
-dontwarn kotlinx.serialization.**
-dontwarn androidx.window.**
"""


def release_r8_stage(cache: DiskCache, tools: AndroidTools, lock: dict, artifact_paths: dict[str, Path],
                     runtime: dict, app_jar: Path, uniffi_jar: Path, r_jar: Path, resources_dir: Path,
                     jobs: int = 1) -> Path:
    _, _, r8 = compiler_paths(artifact_paths, lock)
    aapt_rules = resources_dir / "aapt_rules.txt"
    base_apk = resources_dir / "base.apk"
    lib_rules = list(runtime["rules"])
    own_rules = PROGUARD_PATH if PROGUARD_PATH.is_file() else None
    jars = [app_jar, uniffi_jar, r_jar] + library_jars(runtime)
    key = hash_parts(
        "r8-v5", build_py_hash(), lock_hash(lock), DEX_CACHE_VERSION, MIN_SDK,
        RELEASE_RESOURCE_CONFIGS,
        sha256_file(r8), aapt_rules, base_apk, own_rules if own_rules else "default-rules",
        [sha256_file(p) for p in lib_rules], app_jar, uniffi_jar, r_jar,
    )

    def produce(tmp: Path) -> None:
        combined = tmp / "rules.pro"
        parts = [DEFAULT_PROGUARD_RULES]
        if own_rules is not None:
            parts.append(own_rules.read_text(encoding="utf-8"))
        for path in lib_rules:
            parts.append(path.read_text(encoding="utf-8"))
        if aapt_rules.is_file():
            parts.append(aapt_rules.read_text(encoding="utf-8"))
        combined.write_text("\n\n".join(parts) + "\n", encoding="utf-8")
        proto_in = tmp / "resources-proto-in.apk"
        proto_out = tmp / "resources-proto-out.apk"
        binary_out = tmp / "resources-binary-out.apk"
        optimized_base = tmp / "base-optimized.apk"
        run_cmd(
            [str(tools.aapt2), "convert", "--output-format", "proto", "-o", str(proto_in), str(base_apk)],
            env=tools.env,
            timeout=120,
        )
        out = tmp / "dex"
        out.mkdir()
        mapping = tmp / "mapping.txt"
        cmd = [
            tools.java, "-Xmx2048m", "-cp", str(r8), "com.android.tools.r8.R8",
            "--thread-count", str(max(1, jobs)),
            "--release", "--min-api", str(MIN_SDK),
            "--lib", str(tools.android_jar),
            "--pg-conf", str(combined),
            "--pg-map-output", str(mapping),
            "--android-resources", str(proto_in), str(proto_out),
            "--output", str(out),
            *[str(p) for p in jars],
        ]
        run_cmd(cmd, env=tools.env, timeout=600)
        require(bool(list(out.glob("classes*.dex"))), "R8 produced no dex files")
        require(mapping.is_file(), "R8 did not produce mapping.txt")
        require(proto_out.is_file(), "R8 did not produce shrunk Android resources")
        run_cmd(
            [str(tools.aapt2), "convert", "--output-format", "binary", "-o", str(binary_out), str(proto_out)],
            env=tools.env,
            timeout=120,
        )
        run_cmd(
            [
                str(tools.aapt2), "optimize",
                "-c", RELEASE_RESOURCE_CONFIGS,
                "--collapse-resource-names",
                "--shorten-resource-paths",
                "--deduplicate-entry-values",
                "-o", str(optimized_base),
                str(binary_out),
            ],
            env=tools.env,
            timeout=120,
        )
        for intermediate in (proto_in, proto_out, binary_out):
            with contextlib.suppress(OSError):
                intermediate.unlink()

    return cache_stage(cache, "r8", key, produce)


def _is_license_or_signature(name: str) -> bool:
    upper = name.upper()
    base = upper.rsplit("/", 1)[-1]
    if name.startswith("META-INF/"):
        if base in ("MANIFEST.MF", "AL2.0", "LGPL2.1"):
            return True
        if base.startswith(("LICENSE", "NOTICE")):
            return True
        if base.endswith((".SF", ".RSA", ".DSA", ".EC")):
            return True
        if base == "INDEX.LIST":
            return True
    if base in ("LICENSE", "LICENSE.TXT", "NOTICE", "NOTICE.TXT"):
        return True
    return False


def _zip_add_bytes(archive: zipfile.ZipFile, name: str, data: bytes, compress: int) -> None:
    info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
    info.compress_type = compress
    info.external_attr = 0o644 << 16
    archive.writestr(info, data)


def ensure_debug_keystore(tools: AndroidTools) -> Path:
    user_keystore = Path.home() / ".android" / "debug.keystore"
    if user_keystore.is_file():
        return user_keystore
    local = BUILD_ROOT / "keystore" / "debug.keystore"
    if local.is_file():
        return local
    local.parent.mkdir(parents=True, exist_ok=True)
    tmp = local.with_suffix(".tmp")
    with contextlib.suppress(OSError):
        tmp.unlink()
    run_cmd(
        [
            tools.keytool, "-genkeypair", "-noprompt",
            "-keystore", str(tmp), "-storepass", "android", "-keypass", "android",
            "-alias", "androiddebugkey", "-keyalg", "RSA", "-keysize", "2048",
            "-validity", "10000", "-dname", "CN=Android Debug,O=Android,C=US",
        ],
        env=tools.env,
        timeout=120,
    )
    os.replace(tmp, local)
    return local


def release_signing_config() -> dict | None:
    names = ("VELOX_RELEASE_STORE_FILE", "VELOX_RELEASE_STORE_PASSWORD",
             "VELOX_RELEASE_KEY_ALIAS", "VELOX_RELEASE_KEY_PASSWORD")
    values = {name: os.environ.get(name) for name in names}
    if not values["VELOX_RELEASE_STORE_FILE"]:
        return None
    missing = [name for name in names if not values[name]]
    if missing:
        log("Release signing environment is incomplete (missing " + ", ".join(missing) + "); writing unsigned APK")
        return None
    store = Path(values["VELOX_RELEASE_STORE_FILE"]).expanduser()
    if not store.is_file():
        raise BuildError(f"release keystore not found: {store}")
    return {
        "store": store,
        "store_password": values["VELOX_RELEASE_STORE_PASSWORD"],
        "alias": values["VELOX_RELEASE_KEY_ALIAS"],
        "key_password": values["VELOX_RELEASE_KEY_PASSWORD"],
    }


STORE_PASS_ENV = "VELOX_RELEASE_STORE_PASSWORD"
KEY_PASS_ENV = "VELOX_RELEASE_KEY_PASSWORD"


def sign_apk(tools: AndroidTools, aligned: Path, signed: Path, keystore: Path,
             alias: str, store_pass: str, key_pass: str) -> None:
    env = dict(tools.env)
    env[STORE_PASS_ENV] = store_pass
    env[KEY_PASS_ENV] = key_pass
    run_cmd(
        [
            str(tools.apksigner), "sign",
            "--ks", str(keystore),
            "--ks-key-alias", alias,
            "--ks-pass", f"env:{STORE_PASS_ENV}",
            "--key-pass", f"env:{KEY_PASS_ENV}",
            "--out", str(signed),
            str(aligned),
        ],
        env=env,
        timeout=180,
    )
    verify_env = dict(tools.env)
    run_cmd([str(tools.apksigner), "verify", str(signed)], env=verify_env, timeout=120)


def collect_jni(runtime: dict, variant: str, abis: tuple[str, ...] = ABIS) -> dict[str, Path]:
    files: dict[str, Path] = {}
    for jni_root in runtime["jni_dirs"]:
        for abi in abis:
            abi_dir = jni_root / abi
            if not abi_dir.is_dir():
                continue
            for so in sorted(abi_dir.glob("*.so")):
                name = f"lib/{abi}/{so.name}"
                require(name not in files, f"duplicate native library: {name}")
                files[name] = so
    for base in _package_roots(variant):
        jni_root = base / "jniLibs"
        for abi in abis:
            abi_dir = jni_root / abi
            if not abi_dir.is_dir():
                continue
            for so in sorted(abi_dir.glob("*.so")):
                files[f"lib/{abi}/{so.name}"] = so
    return files


def require_core_libraries(files: dict[str, Path], abis: tuple[str, ...]) -> None:
    """Fail when an APK would ship an ABI without a library the app cannot start playing without."""
    missing = [f"lib/{abi}/{name}" for abi in abis for name in CORE_LIBRARIES if f"lib/{abi}/{name}" not in files]
    require(not missing, "missing native libraries: " + ", ".join(missing))


def collect_assets(runtime: dict, variant: str) -> dict[str, Path]:
    files: dict[str, Path] = {}
    for asset_root in runtime["asset_dirs"]:
        for path in sorted(p for p in asset_root.rglob("*") if p.is_file()):
            files["assets/" + path.relative_to(asset_root).as_posix()] = path
    for base in _package_roots(variant):
        asset_root = base / "assets"
        if asset_root.is_dir():
            for path in sorted(p for p in asset_root.rglob("*") if p.is_file()):
                files["assets/" + path.relative_to(asset_root).as_posix()] = path
    return files


def _is_non_runtime_release_resource(name: str) -> bool:
    if name.startswith("META-INF/services/"):
        return False
    if name.endswith((".kotlin_module", ".kotlin_builtins", ".version")):
        return True
    if name in ("DebugProbesKt.bin", "kotlin-tooling-metadata.json"):
        return True
    if name.startswith(("META-INF/proguard/", "META-INF/com.android.tools/", "META-INF/maven/")):
        return True
    if name.startswith("META-INF/") and name.endswith((".properties", ".pro", ".xml", ".txt", ".bin")):
        return True
    return False


def collect_jar_resources(jars: list[Path], *, release: bool = False) -> dict[str, bytes]:
    resources: dict[str, bytes] = {}
    for jar in jars:
        try:
            with zipfile.ZipFile(jar) as archive:
                for info in sorted(archive.infolist(), key=lambda i: i.filename):
                    name = info.filename
                    if info.is_dir() or name.endswith(".class") or name.startswith("META-INF/versions/"):
                        continue
                    if _is_license_or_signature(name):
                        continue
                    if release and _is_non_runtime_release_resource(name):
                        continue
                    if name in resources:
                        continue
                    if not name.startswith("META-INF/") and not _looks_like_resource(name):
                        continue
                    resources[name] = archive.read(info)
        except (zipfile.BadZipFile, OSError) as exc:
            raise BuildError(f"failed to read resources from {jar}: {exc}") from exc
    return resources


def _looks_like_resource(name: str) -> bool:
    return name.endswith((".properties", ".json", ".xml", ".txt", ".kotlin_module", ".version")) or "/services/" in name


def apk_source_hash(variant: str) -> str:
    """Hash app-owned native libraries and assets that are packaged into the APK."""
    roots = []
    for base in _package_roots(variant):
        roots.append(base / "jniLibs")
        roots.append(base / "assets")
    return hash_parts(*roots)


def apk_cache_key(variant: str, lock: dict, base_apk: Path, dex_dirs: list[Path],
                  keystore: Path | None, signing: dict | None, abis: tuple[str, ...] = ABIS) -> str:
    key = hash_parts(
        "package-v5", variant, build_py_hash(), lock_hash(lock),
        base_apk, [p for p in dex_dirs],
        keystore if keystore else "no-keystore",
        signing["alias"] if signing else "no-signing",
        apk_source_hash(variant),
        ",".join(abis),
    )
    if keystore is not None:
        key = hash_parts(key, sha256_file(keystore))
    return key


def package_apk_stage(cache: DiskCache, tools: AndroidTools, lock: dict, variant: str,
                      artifact_paths: dict[str, Path], runtime: dict, resources_dir: Path,
                      dex_dirs: list[Path], keystore: Path | None, signing: dict | None,
                      jobs: int, base_apk_override: Path | None = None,
                      abis: tuple[str, ...] = ABIS, without_core_libraries: bool = False) -> Path:
    # Checked before the cache, so that an APK packaged without the libraries
    # is not handed to a later build that asks for them.
    if variant == "release":
        if without_core_libraries:
            log("WARNING: not checking for core libraries; this APK may be unable to play. Do not ship it.")
        else:
            require_core_libraries(collect_jni(runtime, variant, abis), abis)
    base_apk = base_apk_override or (resources_dir / "base.apk")
    lib_dex_key = apk_cache_key(variant, lock, base_apk, dex_dirs, keystore, signing, abis)
    dest = cache.root / "stages" / "apk" / lib_dex_key
    if (dest / ".complete").is_file():
        return dest

    def produce(tmp: Path) -> None:
        unsigned = tmp / "unsigned.apk"
        shutil.copyfile(base_apk, unsigned)
        with zipfile.ZipFile(unsigned, "a") as archive:
            existing = set(archive.namelist())
            dex_index = 1
            for dex_dir in dex_dirs:
                for dex in sorted(dex_dir.glob("classes*.dex"), key=lambda p: int(re.sub(r"\D", "", p.stem) or 1)):
                    name = "classes.dex" if dex_index == 1 else f"classes{dex_index}.dex"
                    dex_index += 1
                    if name in existing:
                        continue
                    _zip_add_bytes(archive, name, dex.read_bytes(), zipfile.ZIP_DEFLATED)
                    existing.add(name)
            jni = collect_jni(runtime, variant, abis)
            for name, path in sorted(jni.items()):
                if name in existing:
                    continue
                _zip_add_bytes(archive, name, path.read_bytes(), zipfile.ZIP_STORED)
                existing.add(name)
            assets = collect_assets(runtime, variant)
            for name, path in sorted(assets.items()):
                if name in existing:
                    continue
                _zip_add_bytes(archive, name, path.read_bytes(), zipfile.ZIP_DEFLATED)
                existing.add(name)
            jar_resources = collect_jar_resources(library_jars(runtime), release=(variant == "release"))
            for name, data in sorted(jar_resources.items()):
                if name in existing:
                    continue
                _zip_add_bytes(archive, name, data, zipfile.ZIP_DEFLATED)
                existing.add(name)
        aligned = tmp / "aligned.apk"
        run_cmd(
            [str(tools.zipalign), "-f", "-P", "16", "4", str(unsigned), str(aligned)],
            env=tools.env,
            timeout=120,
        )
        final = tmp / "final.apk"
        if keystore is not None and signing is not None:
            sign_apk(tools, aligned, final, keystore, signing["alias"],
                     signing["store_password"], signing["key_password"])
        else:
            shutil.copyfile(aligned, final)
        if keystore is not None and signing is not None:
            run_cmd([str(tools.apksigner), "verify", str(final)], env=tools.env, timeout=120)
        run_cmd([str(tools.zipalign), "-c", "-P", "16", "4", str(final)], env=tools.env, timeout=120)
        badging = run_cmd([str(tools.aapt2), "dump", "badging", str(final)], env=tools.env, timeout=120)
        require(f"package: name='{APP_ID}'" in badging, f"APK package mismatch (expected {APP_ID})")
        shutil.copyfile(final, tmp / "androidApp.apk")

    return cache_stage(cache, "apk", lib_dex_key, produce)


def build_variant(variant: str, cache: DiskCache, jobs: int, offline: bool, install: bool,
                  serial: str | None, trial: bool = False, without_core_libraries: bool = False) -> Path:
    require(not trial or variant == "release", "only a release build can be a trial build")
    abis = TRIAL_ABIS if trial else ABIS
    started = time.time()
    tools = AndroidTools()
    lock = load_dependency_lock()
    needed_groups = ("runtime", "compiler", "manifest_merger")
    artifact_paths: dict[str, Path] = {}
    for group in needed_groups:
        artifact_paths.update(fetch_locked(cache, lock[group], offline, jobs))
    runtime = extract_runtime_artifacts(cache, lock["runtime"], artifact_paths)
    log(f"Prepared {len(lock['runtime'])} runtime artifacts")

    # Run independent stages in parallel: resources, UniFFI bindings compile, and
    # (for debug) library D8 dexing.
    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as stage_pool:
        res_fut = stage_pool.submit(
            prepare_resources, cache, tools, lock, variant, artifact_paths, jobs, runtime,
        )
        uniffi_fut = stage_pool.submit(
            compile_uniffi_stage, cache, tools, lock, artifact_paths, runtime, jobs,
        )
        lib_dex_fut = (
            stage_pool.submit(debug_library_dex_stage, cache, tools, lock, runtime, artifact_paths, jobs)
            if variant == "debug" else None
        )
        resources_dir = res_fut.result()
        uniffi_dir = uniffi_fut.result()
        r_jar = resources_dir / "R.jar"
        uniffi_jar = uniffi_dir / "uniffi-classes.jar"
        uniffi_dex_fut = (
            stage_pool.submit(
                uniffi_dex_stage, cache, tools, lock, artifact_paths, uniffi_jar, library_jars(runtime), jobs,
            )
            if variant == "debug" else None
        )
        kotlin_dir = compile_kotlin_stage(
            cache, tools, lock, variant, artifact_paths, runtime, r_jar, uniffi_jar, jobs,
            diagnostics=trial,
        )
        app_jar = kotlin_dir / "app-classes.jar"
        lib_dex = lib_dex_fut.result() if lib_dex_fut is not None else None
        uniffi_dex = uniffi_dex_fut.result() if uniffi_dex_fut is not None else None

    base_apk_override: Path | None = None
    if variant == "debug":
        assert lib_dex is not None and uniffi_dex is not None
        own_dex = own_dex_stage(cache, tools, lock, variant, artifact_paths, app_jar, uniffi_jar, r_jar,
                                library_jars(runtime), jobs)
        dex_dirs = [lib_dex / "dex", uniffi_dex / "dex", own_dex / "dex"]
        keystore = ensure_debug_keystore(tools)
        signing = {
            "store_password": "android",
            "alias": "androiddebugkey",
            "key_password": "android",
        }
        signed_keystore: Path | None = keystore
        output_name = "androidApp-debug.apk"
    else:
        r8_dir = release_r8_stage(cache, tools, lock, artifact_paths, runtime, app_jar, uniffi_jar, r_jar, resources_dir, jobs)
        dex_dirs = [r8_dir / "dex"]
        base_apk_override = r8_dir / "base-optimized.apk"
        if trial:
            signing = {
                "store": ensure_debug_keystore(tools),
                "store_password": "android",
                "alias": "androiddebugkey",
                "key_password": "android",
            }
        else:
            signing = release_signing_config()
        if signing is None:
            log("Release signing not configured; writing unsigned release APK")
            keystore = None
            signed_keystore = None
            output_name = "androidApp-release-unsigned.apk"
        else:
            keystore = signing["store"]
            signed_keystore = keystore
            output_name = "androidApp-trial.apk" if trial else "androidApp-release.apk"
            log(f"Signing release APK with {keystore} (alias {signing['alias']})")
        mapping_src = r8_dir / "mapping.txt"
        if mapping_src.is_file():
            publish_file_atomically(mapping_src, BUILD_ROOT / "outputs" / "mapping" / "release" / "mapping.txt")

    apk_dir = package_apk_stage(cache, tools, lock, variant, artifact_paths, runtime,
                                resources_dir, dex_dirs, signed_keystore, signing, jobs,
                                base_apk_override=base_apk_override, abis=abis,
                                without_core_libraries=without_core_libraries)
    out_apk = BUILD_ROOT / "outputs" / "apk" / variant / output_name
    publish_file_atomically(apk_dir / "androidApp.apk", out_apk)
    elapsed = time.time() - started
    log(f"Built {out_apk} ({out_apk.stat().st_size} bytes) in {elapsed:.1f}s")
    if install:
        require(tools.adb.is_file(), f"adb not found at {tools.adb}")
        cmd = [str(tools.adb)]
        if serial:
            cmd += ["-s", serial]
        cmd += ["install", "-r", str(out_apk)]
        log(f"Installing {out_apk} on {serial or 'default device'}")
        out = run_cmd(cmd, env=tools.env, timeout=180)
        print(out.strip())
    return out_apk


# ----------------------------- unit tests -----------------------------

def merge_classpath_entries(lock: dict, group_names: tuple[str, ...], path_by_coord: dict[str, Path]) -> list[Path]:
    chosen: dict[tuple[str, str], tuple[str, Path]] = {}
    for group in group_names:
        for entry in lock[group]:
            coord = entry["coordinate"]
            g, a, v = coord.split(":")
            key = (g, a)
            path = path_by_coord[coord]
            if key not in chosen or compare_versions(v, chosen[key][0]) > 0:
                chosen[key] = (v, path)
    return [p for _, p in sorted(chosen.values(), key=lambda item: item[0])]


def run_tests(cache: DiskCache, tools: AndroidTools, jobs: int, offline: bool) -> None:
    lock = load_dependency_lock()
    needed = ("runtime", "compiler", "manifest_merger", "test")
    artifact_paths: dict[str, Path] = {}
    for group in needed:
        artifact_paths.update(fetch_locked(cache, lock[group], offline, jobs))
    runtime = extract_runtime_artifacts(cache, lock["runtime"], artifact_paths)
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as stage_pool:
        res_fut = stage_pool.submit(
            prepare_resources, cache, tools, lock, "debug", artifact_paths, jobs, runtime,
        )
        uniffi_fut = stage_pool.submit(
            compile_uniffi_stage, cache, tools, lock, artifact_paths, runtime, jobs,
        )
        resources_dir = res_fut.result()
        uniffi_dir = uniffi_fut.result()
    r_jar = resources_dir / "R.jar"
    uniffi_jar = uniffi_dir / "uniffi-classes.jar"
    kotlin_dir = compile_kotlin_stage(cache, tools, lock, "debug", artifact_paths, runtime, r_jar, uniffi_jar, jobs)
    main_jar = kotlin_dir / "app-classes.jar"

    test_sources = sorted((SHARED_ROOT / "test" / "kotlin").rglob("*.kt"))
    require(bool(test_sources), "no unit test sources found")
    compiler_jars, plugins, _ = compiler_paths(artifact_paths, lock)
    combined_paths = dict(runtime["coord_jars"])
    for entry in lock["test"]:
        combined_paths[entry["coordinate"]] = artifact_paths[entry["coordinate"]]
    test_runtime_jars = merge_classpath_entries(lock, ("runtime", "test"), combined_paths)
    key = hash_parts(
        "testclasses-v4", build_py_hash(), KOTLIN_VERSION, lock_hash(lock),
        [sha256_file(p) for p in test_sources], main_jar, uniffi_jar, r_jar,
    )

    def produce(tmp: Path) -> None:
        classes = tmp / "classes"
        classes.mkdir()
        classpath = [str(tools.android_jar), str(main_jar), str(uniffi_jar), str(r_jar)] + [str(p) for p in test_runtime_jars]
        cmd = [
            tools.java, "-Xmx2048m", *SHORT_JVM_FLAGS,
            "-cp", os.pathsep.join(str(p) for p in compiler_jars),
            "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
            "-no-stdlib", "-no-reflect", "-jvm-target", "17",
            f"-Xbackend-threads={max(1, jobs)}",
            *kotlin_plugin_flags(plugins),
            "-classpath", os.pathsep.join(classpath),
            "-d", str(classes),
            *[str(p) for p in test_sources],
        ]
        run_cmd(cmd, env=tools.env, timeout=300)
        create_jar_from_dir(classes, tmp / "test-classes.jar")

    test_dir = cache_stage(cache, "testclasses", key, produce)
    test_jar = test_dir / "test-classes.jar"
    with zipfile.ZipFile(test_jar) as archive:
        test_classes = sorted(
            name[:-6].replace("/", ".")
            for name in archive.namelist()
            if name.endswith("Test.class") and "$" not in name
        )
    require(bool(test_classes), "no JUnit test classes found")
    classpath = [str(test_jar), str(main_jar), str(uniffi_jar), str(r_jar), str(tools.android_jar)] + [
        str(p) for p in test_runtime_jars
    ]
    cmd = [tools.java, "-Xmx1024m", *SHORT_JVM_FLAGS, "-cp", os.pathsep.join(classpath),
           "org.junit.runner.JUnitCore", *test_classes]
    result = run_cmd(cmd, cwd=APP_ROOT, env=tools.env, timeout=300)
    match = re.search(r"OK \((\d+) tests?\)", result)
    require(match is not None, f"unexpected JUnit output:\n{result}")
    count = int(match.group(1))
    require(count > 0, "JUnit ran zero tests")
    print(result.strip())
    print(f"Unit tests passed: {count}")


def check_tv(cache: DiskCache, tools: AndroidTools, jobs: int, offline: bool) -> None:
    tv_sources = sorted((TV_ROOT / "kotlin").rglob("*.kt"))
    require(bool(tv_sources), "no Android TV Kotlin sources found under apps/android/tv/kotlin")
    lock = load_dependency_lock()
    needed = ("runtime", "compiler", "manifest_merger")
    artifact_paths: dict[str, Path] = {}
    for group in needed:
        artifact_paths.update(fetch_locked(cache, lock[group], offline, jobs))
    runtime = extract_runtime_artifacts(cache, lock["runtime"], artifact_paths)
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as stage_pool:
        res_fut = stage_pool.submit(
            prepare_resources, cache, tools, lock, "debug", artifact_paths, jobs, runtime,
        )
        uniffi_fut = stage_pool.submit(
            compile_uniffi_stage, cache, tools, lock, artifact_paths, runtime, jobs,
        )
        resources_dir = res_fut.result()
        uniffi_dir = uniffi_fut.result()
    r_jar = resources_dir / "R.jar"
    uniffi_jar = uniffi_dir / "uniffi-classes.jar"
    shared_dir = compile_kotlin_stage(
        cache, tools, lock, "debug", artifact_paths, runtime, r_jar, uniffi_jar, jobs, scope="shared",
    )
    shared_jar = shared_dir / "app-classes.jar"

    compiler_jars, plugins, _ = compiler_paths(artifact_paths, lock)
    classpath = [str(tools.android_jar), str(shared_jar), str(uniffi_jar), str(r_jar)] + [
        str(p) for p in runtime["jars"]
    ]
    with tempfile.TemporaryDirectory(prefix="velox-tv-check-") as tmp_str:
        classes = Path(tmp_str) / "classes"
        classes.mkdir()
        cmd = [
            tools.java, "-Xmx2048m", *SHORT_JVM_FLAGS,
            "-cp", os.pathsep.join(str(p) for p in compiler_jars),
            "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
            "-no-stdlib", "-no-reflect", "-jvm-target", "17",
            f"-Xbackend-threads={max(1, jobs)}",
            *kotlin_plugin_flags(plugins),
            "-classpath", os.pathsep.join(classpath),
            "-d", str(classes),
            *[str(p) for p in tv_sources],
        ]
        run_cmd(cmd, env=tools.env, timeout=300)
        compiled = list(classes.rglob("*.class"))
        require(bool(compiled), "Android TV Kotlin check produced no class files")
        print(f"Android TV shell check OK: {len(compiled)} class file(s)")


# ----------------------------- CLI -----------------------------

def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Build the Velox Android app directly with the Android SDK.")
    parser.add_argument("--cache-dir", default=None, help="override shared user cache directory")
    parser.add_argument("--offline", action="store_true", help="only use already cached, verified artifacts")
    parser.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1), help="parallel jobs (clamped to 8)")
    sub = parser.add_subparsers(dest="command", required=True)

    def add_common(p: argparse.ArgumentParser) -> None:
        p.add_argument("--cache-dir", default=argparse.SUPPRESS, help=argparse.SUPPRESS)
        p.add_argument("--offline", action="store_true", default=argparse.SUPPRESS, help=argparse.SUPPRESS)
        p.add_argument("--jobs", type=int, default=argparse.SUPPRESS, help=argparse.SUPPRESS)

    for name in ("debug", "release", "trial"):
        p = sub.add_parser(name, help=f"build {name} APK")
        add_common(p)
        p.add_argument("--install", action="store_true", help="install APK with adb after building")
        p.add_argument("-s", "--serial", default=None, help="adb device serial for --install")
    sub.choices["release"].add_argument(
        "--without-core-libraries", action="store_true",
        help="package even when libmpv.so or libvelox_ffi.so is missing (compile checks only; never ship)",
    )
    add_common(sub.add_parser("test", help="compile and run JVM unit tests"))
    add_common(sub.add_parser("check-tv", help="compile-check apps/android/tv Kotlin sources"))
    add_common(sub.add_parser("lock", help="resolve dependencies and rewrite dependencies.json"))
    args = parser.parse_args(argv)
    if args.jobs < 1:
        parser.error("--jobs must be >= 1")
    args.jobs = min(8, args.jobs)
    return args

def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    if args.cache_dir:
        os.environ["VELOX_ANDROID_CACHE"] = str(Path(args.cache_dir).expanduser().resolve())
    cache = DiskCache(cache_root())
    started = time.time()
    try:
        if args.command == "lock":
            write_lock(cache)
        elif args.command in ("debug", "release", "trial"):
            trial = args.command == "trial"
            build_variant("release" if trial else args.command, cache, args.jobs, args.offline,
                          getattr(args, "install", False), getattr(args, "serial", None), trial=trial,
                          without_core_libraries=getattr(args, "without_core_libraries", False))
        elif args.command == "test":
            tools = AndroidTools()
            run_tests(cache, tools, args.jobs, args.offline)
        elif args.command == "check-tv":
            tools = AndroidTools()
            check_tv(cache, tools, args.jobs, args.offline)
        else:
            raise BuildError(f"unknown command: {args.command}")
    except BuildError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
