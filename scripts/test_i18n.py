#!/usr/bin/env python3
"""Unit tests for scripts/i18n.py using only the Python standard library."""
from __future__ import annotations

import json
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import i18n  # noqa: E402


class I18nFormatAndValidationTests(unittest.TestCase):
    def test_android_formatting_and_escaping(self):
        self.assertEqual(i18n.format_android_text("{1}% watched", ["d"]), "%1$d%% watched")
        self.assertEqual(i18n.format_android_text("100% ready", []), "100% ready")
        self.assertEqual(i18n.format_android_text(", ", []), '", "')
        self.assertEqual(i18n.format_android_text("Movies & Shows", []), "Movies &amp; Shows")
        self.assertEqual(i18n.format_android_text("L'audio d'origine", []), "L\\'audio d\\'origine")
        self.assertEqual(i18n.format_android_text("DOMAIN\\user", []), "DOMAIN\\\\user")
        self.assertEqual(i18n.format_android_text("{2} of {1}", ["s", "d"]), "%2$d of %1$s")
        self.assertEqual(i18n.format_android_text("{1}h {2:02}m", ["lld", "lld"]), "%1$dh %2$02dm")

    def test_apple_formatting_positional_and_reordered(self):
        self.assertEqual(i18n.format_apple_text("Episode {1}", ["lld"], positional=False), "Episode %lld")
        self.assertEqual(i18n.format_apple_text("{1} hr {2:02} min", ["lld", "lld"], positional=False), "%lld hr %02lld min")
        # Reordered arguments automatically switch to positional specifiers.
        self.assertEqual(i18n.format_apple_text("{2}: {1}", ["s", "d"], positional=False), "%2$d: %1$@")
        self.assertEqual(i18n.format_apple_text("{1} — {2}", ["s", "s"], positional=True), "%1$@ — %2$@")
        self.assertEqual(i18n.format_apple_text("{1}% done", ["d"], positional=False), "%d%% done")

    def test_validate_placeholders_rejects_mismatch_and_stray_braces(self):
        i18n.validate_placeholders("k", "en", "Hello {1}", ["s"])
        i18n.validate_placeholders("k", "zh-Hans", "本地", ["s"], allow_omitted=True)
        with self.assertRaises(i18n.I18nError):
            i18n.validate_placeholders("k", "en", "Hello", ["s"])
        with self.assertRaises(i18n.I18nError):
            i18n.validate_placeholders("k", "en", "Hello {2}", ["s"], allow_omitted=True)
        with self.assertRaises(i18n.I18nError):
            i18n.validate_placeholders("k", "en", "Broken {brace", [])
        with self.assertRaises(i18n.I18nError):
            i18n.validate_placeholders("k", "en", "   ", [])

    def test_render_android_and_apple_and_exports(self):
        locales = [
            {
                "id": "en",
                "name": "English",
                "nativeName": "English",
                "apple": "en",
                "androidDir": "values",
                "androidConfig": "en",
                "androidLocaleTag": "en",
            },
            {
                "id": "ja",
                "name": "Japanese",
                "nativeName": "日本語",
                "apple": "ja",
                "androidDir": "values-ja",
                "androidConfig": "ja",
                "androidLocaleTag": "ja",
            },
        ]
        targets = {
            "version": 1,
            "domains": ["common"],
            "androidOrder": ["hello_user", "sep"],
            "entries": {
                "hello.user": {
                    "domain": "common",
                    "args": ["s", "d"],
                    "android": {"key": "hello_user"},
                    "apple": {"table": "Localizable", "key": "hello.user", "positional": False},
                },
                "sep": {
                    "domain": "common",
                    "args": [],
                    "android": {"key": "sep"},
                    "apple": {"table": "Localizable", "key": "sep", "positional": False},
                },
            },
        }
        locale_strings = {
            "en": {"hello.user": "{1} has {2}%", "sep": ", "},
            "ja": {"hello.user": "{2}% - {1}", "sep": "、"},
        }

        en_xml = i18n.render_android_strings_xml(locale_strings["en"], targets)
        root = ET.fromstring(en_xml)
        by_name = {el.attrib["name"]: el.text for el in root.findall("string")}
        self.assertEqual(by_name["hello_user"], "%1$s has %2$d%%")
        self.assertEqual(by_name["sep"], '", "')

        cfg_xml = i18n.render_android_locales_config(locales)
        cfg_root = ET.fromstring(cfg_xml)
        self.assertEqual(len(list(cfg_root)), 2)

        xc = json.loads(i18n.render_apple_xcstrings("Localizable", "en", locales, locale_strings, targets))
        self.assertEqual(xc["strings"]["hello.user"]["localizations"]["en"]["stringUnit"]["value"], "%@ has %d%%")
        self.assertEqual(xc["strings"]["hello.user"]["localizations"]["ja"]["stringUnit"]["value"], "%2$d%% - %1$@")

        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            i18n.export_portable_json(tmp_path / "json", "en", locales, locale_strings)
            self.assertEqual(json.loads((tmp_path / "json" / "ja.json").read_text(encoding="utf-8"))["sep"], "、")

            rust_out = tmp_path / "i18n.rs"
            i18n.export_rust_module(rust_out, "en", locales, locale_strings)
            rust_src = rust_out.read_text(encoding="utf-8")
            self.assertIn('pub const SOURCE_LOCALE: &str = "en";', rust_src)
            self.assertIn('"hello.user" => Some("{2}% - {1}")', rust_src)


if __name__ == "__main__":
    unittest.main()
