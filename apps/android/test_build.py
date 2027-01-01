#!/usr/bin/env python3
"""Unit tests for apps/android/build.py using only the Python standard library."""
from __future__ import annotations

import contextlib
import hashlib
import io
import json
import os
import re
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import build  # noqa: E402

ATTR = build.MODULE_ATTR_PREFIX


class FakeLoader:
    def __init__(self, modules):
        self.modules = modules

    def load_metadata(self, group, artifact, version, prefer_android=True):
        key = f"{group}:{artifact}:{version}"
        if key not in self.modules:
            raise build.BuildError(f"missing fake module {key}")
        return self.modules[key]


def module(group, artifact, version, deps=(), constraints=(), filename=None):
    coord = f"{group}:{artifact}:{version}"
    name = filename or f"{artifact}-{version}.jar"
    return {
        "coordinate": coord,
        "deps": list(deps),
        "constraints": list(constraints),
        "artifact": {
            "coordinate": coord,
            "url": f"https://repo1.maven.org/maven2/{group.replace('.', '/')}/{artifact}/{version}/{name}",
            "sha256": "0" * 64,
            "size": 1,
            "filename": name,
            "packaging": "jar",
        },
    }


class FakeStream:
    def __init__(self, url: str, data: bytes):
        self._url = url
        self._data = io.BytesIO(data)

    def __enter__(self):
        return self

    def __exit__(self, *args):
        return False

    def geturl(self):
        return self._url

    def read(self, size: int = -1) -> bytes:
        return self._data.read(size)


class BuildScriptHardeningTests(unittest.TestCase):
    def test_module_attr_prefix_reads_official_attribute(self):
        self.assertEqual(build.MODULE_ATTR_PREFIX, "org." + "gra" + "dle.")

    def test_download_without_sha_distinguishes_full_url(self):
        url1 = "https://repo1.maven.org/maven2/group/one/shared/1.0/shared-1.0.jar"
        url2 = "https://repo1.maven.org/maven2/group/two/shared/1.0/shared-1.0.jar"
        data1 = b"first group artifact"
        data2 = b"second group artifact"
        sha1 = build.sha256_bytes(data1)
        with tempfile.TemporaryDirectory() as tmp:
            cache = build.DiskCache(Path(tmp))
            artifacts = cache.root / "artifacts"
            artifacts.mkdir(parents=True, exist_ok=True)
            # Old code reused this by filename even for the second URL.
            (artifacts / f"{sha1}-shared-1.0.jar").write_bytes(data1)
            calls: list[str] = []

            def fake_open(url, timeout=120):
                calls.append(url)
                return FakeStream(url, data1 if url == url1 else data2)

            with mock.patch.object(build, "_open_artifact_stream", side_effect=fake_open):
                p1, got1, _ = build.download_to_cache(cache, url1, None)
                p2, got2, _ = build.download_to_cache(cache, url2, None)
                # Same URL is reused from cache without another request.
                build.download_to_cache(cache, url2, None)
            self.assertEqual(got1, sha1)
            self.assertEqual(p1.read_bytes(), data1)
            self.assertEqual(got2, build.sha256_bytes(data2))
            self.assertEqual(p2.read_bytes(), data2)
            self.assertEqual(calls, [url1, url2])

    def test_apk_cache_key_includes_own_jnilibs_and_assets(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shared = root / "shared"
            mobile = root / "mobile"
            jni = shared / "jniLibs" / "arm64-v8a"
            assets = shared / "assets"
            jni.mkdir(parents=True)
            assets.mkdir(parents=True)
            so = jni / "libmpv.so"
            asset = assets / "sample.txt"
            so.write_bytes(b"native-v1")
            asset.write_bytes(b"asset-v1")
            with mock.patch.object(build, "SHARED_ROOT", shared), mock.patch.object(build, "MOBILE_ROOT", mobile):
                h1 = build.apk_source_hash("debug")
                so.write_bytes(b"native-v2")
                h2 = build.apk_source_hash("debug")
                asset.write_bytes(b"asset-v2")
                h3 = build.apk_source_hash("debug")
                rel = shared / "release" / "assets"
                rel.mkdir(parents=True)
                (rel / "only-release.txt").write_bytes(b"r")
                h4 = build.apk_source_hash("release")
            self.assertNotEqual(h1, h2)
            self.assertNotEqual(h2, h3)
            self.assertNotEqual(h3, h4)

    def test_variant_sources_separates_shared_mobile_and_tv(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shared = root / "shared"
            mobile = root / "mobile"
            tv = root / "tv"
            for rel in (
                "shared/kotlin/Core.kt",
                "shared/debug/kotlin/DebugBindings.kt",
                "shared/release/kotlin/ReleaseBindings.kt",
                "mobile/kotlin/MainActivity.kt",
                "tv/kotlin/TvMainActivity.kt",
            ):
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text("package test\n", encoding="utf-8")
            with (
                mock.patch.object(build, "SHARED_ROOT", shared),
                mock.patch.object(build, "MOBILE_ROOT", mobile),
                mock.patch.object(build, "TV_ROOT", tv),
                mock.patch.object(build, "UNIFFI_BINDINGS_DIR", shared / "kotlin" / "uniffi"),
            ):
                shared_names = [p.name for p in build.variant_sources("debug", scope="shared")]
                mobile_names = [p.name for p in build.variant_sources("debug", scope="mobile")]
                tv_names = [p.name for p in build.variant_sources("debug", scope="tv")]
                release_names = [p.name for p in build.variant_sources("release", scope="mobile")]
            self.assertEqual(shared_names, ["Core.kt", "DebugBindings.kt"])
            self.assertEqual(mobile_names, ["Core.kt", "DebugBindings.kt", "MainActivity.kt"])
            self.assertEqual(tv_names, ["Core.kt", "DebugBindings.kt", "TvMainActivity.kt"])
            self.assertEqual(release_names, ["Core.kt", "ReleaseBindings.kt", "MainActivity.kt"])

    def test_signing_uses_env_and_errors_redact_passwords(self):
        class FakeTools:
            env = {"PATH": os.environ.get("PATH", "")}
            apksigner = "apksigner"

        calls = []

        def fake_run(cmd, *, cwd=None, env=None, timeout=600, capture=True):
            calls.append((list(cmd), dict(env or {})))
            return ""

        store_secret = "store-pw-do-not-leak"
        key_secret = "key-pw-do-not-leak"
        with mock.patch.object(build, "run_cmd", side_effect=fake_run):
            build.sign_apk(FakeTools(), Path("aligned.apk"), Path("signed.apk"),
                           Path("release.jks"), "upload", store_secret, key_secret)
        self.assertTrue(calls)
        cmd, env = calls[0]
        joined = " ".join(cmd)
        self.assertNotIn(store_secret, joined)
        self.assertNotIn(key_secret, joined)
        self.assertEqual(cmd[cmd.index("--ks-pass") + 1], f"env:{build.STORE_PASS_ENV}")
        self.assertEqual(cmd[cmd.index("--key-pass") + 1], f"env:{build.KEY_PASS_ENV}")
        self.assertEqual(build.STORE_PASS_ENV, "VELOX_RELEASE_STORE_PASSWORD")
        self.assertEqual(env[build.STORE_PASS_ENV], store_secret)
        self.assertEqual(env[build.KEY_PASS_ENV], key_secret)

        key1 = build.apk_cache_key(
            "release", {"runtime": []}, Path("base.apk"), [Path("dex")], None,
            {"alias": "upload", "store_pass": store_secret, "key_pass": key_secret},
        )
        key2 = build.apk_cache_key(
            "release", {"runtime": []}, Path("base.apk"), [Path("dex")], None,
            {"alias": "upload", "store_pass": "other", "key_pass": "other"},
        )
        self.assertEqual(key1, key2)

        env = dict(os.environ)
        env["VELOX_RELEASE_STORE_PASSWORD"] = "redact-me-123"
        with self.assertRaises(build.BuildError) as ctx:
            build.run_cmd(
                [sys.executable, "-c",
                 "import os,sys; sys.stderr.write(os.environ['VELOX_RELEASE_STORE_PASSWORD']); sys.exit(3)"],
                env=env, timeout=20,
            )
        self.assertNotIn("redact-me-123", str(ctx.exception))

    def test_stage_cache_keeps_recent_five_and_preserves_other_entries(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache = build.DiskCache(Path(tmp))
            category = "tests"
            created = []
            for i in range(5):
                key = hashlib.sha256(f"stage-{i}".encode()).hexdigest()
                path = build.cache_stage(
                    cache, category, key,
                    lambda out, value=i: (out / "value.txt").write_text(str(value)),
                )
                os.utime(path, (1000 + i, 1000 + i))
                created.append(path)
            parent = cache.root / "stages" / category
            other = parent / "keep-this-dir"
            other.mkdir()
            (other / "notes.txt").write_text("not a cache key")
            # Simulate a later build: nothing from the previous run is active anymore.
            build._ACTIVE_STAGE_DIRS.clear()
            key6 = hashlib.sha256(b"stage-5").hexdigest()
            current = build.cache_stage(
                cache, category, key6,
                lambda out: (out / "value.txt").write_text("5"),
            )
            self.assertTrue(current.exists())
            self.assertFalse(created[0].exists())
            for path in created[1:]:
                self.assertTrue(path.exists())
            self.assertTrue(other.exists())
            # The in-use directory is never removed even if it looks oldest.
            build.prune_stage_cache(cache, category, keep=5, protect=created[1])
            self.assertTrue(created[1].exists())
            build._ACTIVE_STAGE_DIRS.clear()
            hash_dirs = [
                p for p in parent.iterdir()
                if p.is_dir() and re.fullmatch(r"[0-9a-f]{64}", p.name)
            ]
            self.assertLessEqual(len(hash_dirs), 5)

    def test_metadata_404_only_cached_for_current_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            url = "https://dl.google.com/dl/android/maven2/x/y/1.0/y-1.0.module"
            responses = [None, b"{\"ok\": true}"]
            calls = []

            def fake_http(target, max_bytes=0, allow_404=False):
                calls.append(target)
                return responses.pop(0)

            with mock.patch.object(build, "http_fetch", side_effect=fake_http):
                first = build.DiskCache(root)
                self.assertIsNone(first._fetch_metadata(url))
                self.assertIsNone(first._fetch_metadata(url))
                self.assertEqual(len(calls), 1)
                second = build.DiskCache(root)
                self.assertEqual(second._fetch_metadata(url), b"{\"ok\": true}")
                self.assertEqual(len(calls), 2)
                self.assertEqual(first._fetch_metadata(url), None)
                self.assertEqual(len(calls), 2)

    def test_release_resource_filter_preserves_services_and_strips_metadata(self):
        self.assertFalse(build._is_non_runtime_release_resource(
            "META-INF/services/kotlinx.coroutines.internal.MainDispatcherFactory"
        ))
        self.assertTrue(build._is_non_runtime_release_resource("META-INF/material-icons-extended_release.kotlin_module"))
        self.assertTrue(build._is_non_runtime_release_resource("META-INF/androidx.core_core.version"))
        self.assertTrue(build._is_non_runtime_release_resource("META-INF/proguard/coroutines.pro"))
        self.assertTrue(build._is_non_runtime_release_resource("META-INF/com.android.tools/r8/kotlinx-serialization-common.pro"))
        self.assertTrue(build._is_non_runtime_release_resource("DebugProbesKt.bin"))

    def test_kotlin_plugin_flags_enables_metro_compiler_plugin(self):
        flags = build.kotlin_plugin_flags([Path("/a/compose.jar"), Path("/b/metro.jar")])
        self.assertIn("-Xplugin=/a/compose.jar", flags)
        self.assertIn("-Xplugin=/b/metro.jar", flags)
        self.assertIn("-P", flags)
        self.assertIn("plugin:dev.zacsweers.metro.compiler:enabled=true", flags)


class VersionTests(unittest.TestCase):
    def test_version_comparison(self):
        self.assertEqual(build.compare_versions("1.12.1", "1.12.0"), 1)
        self.assertEqual(build.compare_versions("1.12.0", "1.12.1"), -1)
        self.assertEqual(build.compare_versions("2.5.0", "2.5.0"), 0)
        self.assertEqual(build.compare_versions("1.12.1-rc1", "1.12.1"), -1)
        self.assertEqual(build.compare_versions("1.12.1-alpha1", "1.12.1-beta1"), -1)
        self.assertEqual(build.compare_versions("2.5.0", "2.4.99"), 1)

    def test_select_highest(self):
        self.assertEqual(build.select_highest_version(["1.0.0", "1.12.1", "1.9.9"]), "1.12.1")
        self.assertEqual(build.select_highest_version(["2.0.0-rc1", "2.0.0"]), "2.0.0")


class ResolveTests(unittest.TestCase):
    def test_conflict_selects_highest(self):
        modules = {
            "g:a:1.0": module("g", "a", "1.0", deps=[("g", "c", "1.0")]),
            "g:b:1.0": module("g", "b", "1.0", deps=[("g", "c", "2.0")]),
            "g:c:1.0": module("g", "c", "1.0"),
            "g:c:2.0": module("g", "c", "2.0"),
        }
        direct = [("g", "a", "1.0"), ("g", "b", "1.0")]
        result = build.resolve_group(direct, FakeLoader(modules), prefer_android=False)
        self.assertEqual([entry["coordinate"] for entry in result], ["g:a:1.0", "g:b:1.0", "g:c:2.0"])

    def test_constraint_raises_version(self):
        modules = {
            "g:a:1.0": module("g", "a", "1.0", deps=[("g", "c", "1.0")]),
            "g:b:1.0": module("g", "b", "1.0", constraints=[("g", "c", "2.0")]),
            "g:c:1.0": module("g", "c", "1.0"),
            "g:c:2.0": module("g", "c", "2.0"),
        }
        direct = [("g", "a", "1.0"), ("g", "b", "1.0")]
        result = build.resolve_group(direct, FakeLoader(modules), prefer_android=False)
        self.assertIn("g:c:2.0", [entry["coordinate"] for entry in result])

    def test_module_available_at_redirect_and_android_variant(self):
        base = "https://dl.google.com/dl/android/maven2/g/root/1.0"
        leaf_url = "https://dl.google.com/dl/android/maven2/g/leaf/1.0/leaf-1.0.module"
        leaf = {
            "component": {"group": "g", "module": "leaf", "version": "1.0"},
            "variants": [
                {
                    "name": "jvmRuntimeElements",
                    "attributes": {
                        ATTR + "category": "library",
                        ATTR + "usage": "java-runtime",
                        ATTR + "libraryelements": "jar",
                        "org.jetbrains.kotlin.platform.type": "jvm",
                    },
                    "files": [{"name": "leaf-1.0.jar", "url": "leaf-1.0.jar", "sha256": "1" * 64, "size": 10}],
                },
                {
                    "name": "androidRuntimeElements",
                    "attributes": {
                        ATTR + "category": "library",
                        ATTR + "usage": "java-runtime",
                        ATTR + "libraryelements": "aar",
                        "org.jetbrains.kotlin.platform.type": "androidJvm",
                    },
                    "files": [{"name": "leaf-1.0.aar", "url": "leaf-1.0.aar", "sha256": "2" * 64, "size": 20}],
                    "dependencies": [{"group": "g", "module": "dep", "version": {"requires": "3.0"}}],
                },
            ],
        }
        root = {
            "component": {"group": "g", "module": "root", "version": "1.0"},
            "variants": [
                {
                    "name": "releaseRuntimeElements-published",
                    "attributes": {
                        ATTR + "category": "library",
                        ATTR + "usage": "java-runtime",
                        "org.jetbrains.kotlin.platform.type": "androidJvm",
                    },
                    "available-at": {"url": "../../leaf/1.0/leaf-1.0.module"},
                }
            ],
        }

        class RedirectLoader(build.MetadataLoader):
            def __init__(self):
                pass

            def fetch_module_json(self, url):
                if url == leaf_url:
                    return leaf
                if url == base + "/root-1.0.module":
                    return root
                raise AssertionError(url)

        loader = RedirectLoader()
        info = loader._module_from_json(root, base, prefer_android=True)
        self.assertEqual(info["coordinate"], "g:leaf:1.0")
        self.assertTrue(info["artifact"]["url"].endswith("leaf-1.0.aar"))
        self.assertEqual(info["artifact"]["sha256"], "2" * 64)
        self.assertIn(("g", "dep", "3.0"), info["deps"])


class SecurityTests(unittest.TestCase):
    def test_zip_path_traversal_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / "bad.aar"
            with zipfile.ZipFile(archive, "w") as zf:
                zf.writestr("../escape.txt", "no")
            with self.assertRaises(build.BuildError):
                build.safe_extract_zip(archive, root / "out")
            self.assertFalse((root / "escape.txt").exists())

            archive2 = root / "abs.aar"
            with zipfile.ZipFile(archive2, "w") as zf:
                zf.writestr("/tmp/evil", "no")
            with self.assertRaises(build.BuildError):
                build.safe_extract_zip(archive2, root / "out2")

    def test_sha256_mismatch_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "file.bin"
            path.write_bytes(b"hello")
            expected = "0" * 64
            with self.assertRaises(build.BuildError) as ctx:
                build.verify_file_sha256(path, expected, "test-file")
            self.assertIn("sha256 mismatch", str(ctx.exception))
            good = build.sha256_file(path)
            self.assertEqual(build.verify_file_sha256(path, good, "test-file"), good)


class LockTests(unittest.TestCase):
    def test_lock_has_no_desktop_or_jvmstubs_runtime_entries(self):
        lock = build.load_dependency_lock()
        runtime = lock["runtime"]
        self.assertTrue(runtime)
        for entry in runtime:
            self.assertNotIn("-desktop", entry["official_url"], entry["coordinate"])
            self.assertNotIn("-jvmstubs", entry["official_url"], entry["coordinate"])
            self.assertFalse(
                entry["coordinate"].startswith("net.java.dev.jna:"),
                f"Runtime lock must not depend on JNA: {entry['coordinate']}",
            )
        coords = [entry["coordinate"] for entry in runtime]
        self.assertEqual(coords, sorted(coords))

    def test_lock_is_valid_json_with_expected_groups(self):
        data = json.loads((Path(__file__).resolve().parent / "dependencies.json").read_text())
        self.assertEqual(data["format_version"], 1)
        self.assertEqual(set(data["groups"]), set(build.DIRECT_GROUPS))

    def test_release_resource_configs_match_i18n_locales(self):
        locales_path = build.REPO_ROOT / "i18n" / "locales.json"
        locales = json.loads(locales_path.read_text(encoding="utf-8"))["locales"]
        expected = ",".join(loc["androidConfig"] for loc in locales)
        self.assertEqual(build.RELEASE_RESOURCE_CONFIGS, expected)
        self.assertIn("zh-rCN", build.RELEASE_RESOURCE_CONFIGS)
        self.assertIn("ja", build.RELEASE_RESOURCE_CONFIGS)


class CoreLibraryTests(unittest.TestCase):
    def test_every_packaged_abi_needs_both_libraries(self) -> None:
        files = {f"lib/arm64-v8a/{name}": Path(name) for name in build.CORE_LIBRARIES}
        build.require_core_libraries(files, build.TRIAL_ABIS)
        with self.assertRaisesRegex(build.BuildError, "lib/x86_64/libvelox_ffi.so"):
            build.require_core_libraries(files, ("arm64-v8a", "x86_64"))

    def test_only_a_release_build_can_leave_the_libraries_out(self) -> None:
        self.assertFalse(build.parse_args(["release"]).without_core_libraries)
        self.assertTrue(build.parse_args(["release", "--without-core-libraries"]).without_core_libraries)
        for command in ("trial", "debug"):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                build.parse_args([command, "--without-core-libraries"])


if __name__ == "__main__":
    unittest.main()
