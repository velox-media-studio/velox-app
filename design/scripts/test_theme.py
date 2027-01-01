#!/usr/bin/env python3
"""Unit tests for design/scripts/theme.py using only the Python standard library."""
from __future__ import annotations

import copy
import json
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import theme  # noqa: E402


class ThemeColorAndValidationTests(unittest.TestCase):
    def test_parse_color_and_formats(self):
        opaque = theme.parse_color("#FFD9A0", "lamp")
        self.assertEqual(opaque.to_hex6_upper(), "#FFD9A0")
        self.assertEqual(opaque.to_argb_hex(), "0xFFFFD9A0")
        self.assertEqual(opaque.to_swift(), "Color(hex: 0xFFD9A0)")
        self.assertEqual(opaque.to_kotlin(), "Color(0xFFFFD9A0)")
        self.assertEqual(opaque.to_css_compact(), "#ffd9a0")
        self.assertEqual(opaque.to_xaml_hex(), "#FFD9A0")
        self.assertEqual(opaque.to_rgb_triplet(), "255 217 160")

        white = theme.parse_color("#FFFFFF", "white")
        self.assertEqual(white.to_css_compact(), "#fff")

        translucent_white = theme.parse_color("rgba(255, 255, 255, 0.10)", "hl")
        self.assertEqual(translucent_white.to_argb_hex(), "0x1AFFFFFF")
        self.assertEqual(translucent_white.to_swift(), "Color.white.opacity(0.10)")
        self.assertEqual(translucent_white.to_css_compact(), "rgba(255,255,255,.1)")
        self.assertEqual(translucent_white.to_xaml_hex(), "#1AFFFFFF")

        glass = theme.parse_color("rgba(28, 28, 33, 0.70)", "gl")
        self.assertEqual(glass.to_argb_hex(), "0xB31C1C21")
        self.assertEqual(
            glass.to_swift(),
            "Color(red: 28 / 255, green: 28 / 255, blue: 33 / 255).opacity(0.70)",
        )
        self.assertEqual(glass.to_css_compact(), "rgba(28,28,33,.7)")

    def test_parse_color_rejects_invalid(self):
        for bad in ("#FFF", "#12345678", "rgb(1,2,3)", "rgba(300,0,0,0.5)", "rgba(0,0,0,1.5)", 123):
            with self.assertRaises(theme.ThemeError):
                theme.parse_color(bad, "bad")

    def test_contrast_validation_catches_low_contrast(self):
        raw = theme.read_json(theme.TOKENS_PATH)
        broken = copy.deepcopy(raw)
        broken["colors"]["modes"]["light"]["text"] = "#E5E2DC"
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "tokens.json"
            p.write_text(json.dumps(broken), encoding="utf-8")
            with self.assertRaises(theme.ThemeError) as ctx:
                theme.load_tokens(p)
            self.assertIn("contrast check failed", str(ctx.exception))

    def test_renderers_and_exports(self):
        tokens = theme.load_tokens()

        # Prototype HTML marker replacement
        sample_html = (
            "head\n"
            "/* BEGIN GENERATED VELOX THEME TOKENS */\nold\n/* END GENERATED VELOX THEME TOKENS */\n"
            "/* BEGIN GENERATED VELOX LIQUID GLASS TOKENS */\nold\n/* END GENERATED VELOX LIQUID GLASS TOKENS */\n"
            "<!-- BEGIN GENERATED VELOX SWATCHES -->\nold\n<!-- END GENERATED VELOX SWATCHES -->\n"
            "tail\n"
        )
        rendered_html = theme.render_prototype_html(tokens, sample_html, Path("sample.html"))
        self.assertIn("--g:#0a0a0c;--gr:10 10 12;", rendered_html)
        self.assertIn("--dm:#625f58;", rendered_html)
        self.assertIn("--lq:rgba(24,24,30,.44);", rendered_html)
        self.assertIn("#8A5200", rendered_html)

        # Apple Swift + AccentColor.colorset
        swift_src = theme.render_apple_swift(tokens)
        self.assertIn("extension VeloxPalette {", swift_src)
        self.assertIn("static let lampInk = Color(hex: 0x1E1506)", swift_src)
        self.assertIn("static let posterTitle = VeloxFontSpec(size: 15, weight: .bold, design: .serif, relativeTo: .subheadline)", swift_src)
        accent = json.loads(theme.render_apple_accent_colorset(tokens))
        self.assertEqual(accent["colors"][0]["color"]["components"]["red"], "0x8A")
        self.assertEqual(accent["colors"][1]["color"]["components"]["red"], "0xFF")
        launch = json.loads(theme.render_apple_launch_colorset(tokens))
        self.assertEqual(launch["colors"][0]["color"]["components"]["red"], "0xF5")
        self.assertEqual(launch["colors"][1]["color"]["components"]["red"], "0x0A")

        # Android Kotlin + XML
        kt_src = theme.render_android_kt(tokens)
        self.assertIn("val VeloxDarkColors = VeloxColors(", kt_src)
        self.assertIn("dm = Color(0xFF625F58),", kt_src)
        self.assertIn("knob = Color(0xFFFFFFFF),", kt_src)
        self.assertIn("val PlayInk = Color(0xFF1E1506)", kt_src)
        xml_root = ET.fromstring(theme.render_android_colors_xml(tokens["modes"]["light"]["colors"]["background"]))
        self.assertEqual(xml_root.find("color").text, "#F5F3EF")

        # Windows WinUI 3 XAML
        xaml_root = ET.fromstring(theme.render_windows_xaml(tokens))
        self.assertTrue(xaml_root.tag.endswith("ResourceDictionary"))

        # Linux GTK4 CSS
        css_src = theme.render_linux_css(tokens)
        self.assertIn("@define-color velox_dark_background #0a0a0c;", css_src)
        self.assertIn("@define-color velox_light_background #f5f3ef;", css_src)

        # HarmonyOS resources + ArkTS
        ohos_base = json.loads(theme.render_harmony_color_json(tokens["modes"]["light"]["colors"], tokens["fixed"]))
        ohos_map = {e["name"]: e["value"] for e in ohos_base["color"]}
        self.assertEqual(ohos_map["start_window_background"], "#F5F3EF")
        self.assertEqual(ohos_map["velox_lamp_ink"], "#1E1506")
        ohos_float = json.loads(theme.render_harmony_float_json(tokens))
        self.assertTrue(any(e["name"] == "velox_radius_panel" and e["value"] == "26vp" for e in ohos_float["float"]))
        ets_src = theme.render_harmony_ets(tokens)
        self.assertIn("export const VELOX_DARK_PALETTE: VeloxPalette =", ets_src)

        # Portable exports
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            theme.export_json(tmp_path / "theme.json", tokens)
            exported_json = json.loads((tmp_path / "theme.json").read_text(encoding="utf-8"))
            self.assertEqual(exported_json["colors"]["fixed"]["lampInk"]["argb"], "0xFF1E1506")

            theme.export_css(tmp_path / "theme.css", tokens)
            self.assertIn("--velox-background: #0a0a0c;", (tmp_path / "theme.css").read_text(encoding="utf-8"))

            theme.export_rust(tmp_path / "theme.rs", tokens)
            rust_src = (tmp_path / "theme.rs").read_text(encoding="utf-8")
            self.assertIn("pub const FIXED_LAMP_INK: Argb = 0xFF_1E_15_06;", rust_src)
            self.assertIn("pub const DARK: VeloxPalette = VeloxPalette {", rust_src)


if __name__ == "__main__":
    unittest.main()
