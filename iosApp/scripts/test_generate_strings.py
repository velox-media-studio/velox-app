import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "generate_strings", Path(__file__).with_name("generate-strings.py")
)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def unit(value, state="translated"):
    return {"stringUnit": {"state": state, "value": value}}


def catalog(strings, **extra):
    return json.dumps({"sourceLanguage": "en", "version": "1.0", "strings": strings, **extra})


GOOD = {"a": {"localizations": {"en": unit('Say "hi"\n'), "zh-Hans": unit("你好 \\ %lld")}}}


class GenerateStringsTests(unittest.TestCase):
    def assert_rejected(self, text, message):
        with self.assertRaisesRegex(module.CatalogError, message):
            module.parse(text)

    def test_writes_escaped_tables_and_removes_stale_languages(self):
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder, "Localizable.xcstrings")
            source.write_text(catalog(GOOD), encoding="utf-8")
            output = Path(folder, "out")
            Path(output, "fr.lproj").mkdir(parents=True)
            module.generate(source, output)
            self.assertEqual(sorted(p.name for p in output.iterdir()), ["en.lproj", "zh-Hans.lproj"])
            english = Path(output, "en.lproj", "Localizable.strings").read_text(encoding="utf-8")
            chinese = Path(output, "zh-Hans.lproj", "Localizable.strings").read_text(encoding="utf-8")
            self.assertEqual(english, '"a" = "Say \\"hi\\"\\n";\n')
            self.assertEqual(chinese, '"a" = "你好 \\\\ %lld";\n')

    def test_missing_translation(self):
        strings = dict(GOOD, b={"localizations": {"en": unit("B")}})
        self.assert_rejected(catalog(strings), "missing zh-Hans translation for: b")

    def test_key_without_localizations(self):
        self.assert_rejected(catalog({"a": {}}), "no localizations")

    def test_untranslated_state(self):
        self.assert_rejected(catalog({"a": {"localizations": {"en": unit("A", "new")}}}), "state is 'new'")

    def test_empty_value(self):
        self.assert_rejected(catalog({"a": {"localizations": {"en": unit("")}}}), "empty value")

    def test_plural_variations(self):
        entry = {"localizations": {"en": {"variations": {"plural": {"one": unit("A")}}}}}
        self.assert_rejected(catalog({"a": entry}), "unsupported field.*variations")

    def test_substitutions(self):
        entry = {"localizations": {"en": dict(unit("A"), substitutions={})}}
        self.assert_rejected(catalog({"a": entry}), "unsupported field.*substitutions")

    def test_unknown_fields_and_version(self):
        self.assert_rejected(catalog(GOOD, extra=1), "unsupported field.*extra")
        self.assert_rejected(catalog({"a": {"shouldTranslate": False}}), "shouldTranslate")
        self.assert_rejected(catalog(GOOD).replace('"1.0"', '"2.0"'), "unsupported version")

    def test_duplicate_key(self):
        self.assert_rejected('{"version": "1.0", "version": "1.0"}', "duplicate key")

    def test_app_catalog_is_complete(self):
        values = module.parse(module.CATALOG.read_text(encoding="utf-8"))
        self.assertEqual(sorted(values), ["en", "zh-Hans"])


if __name__ == "__main__":
    unittest.main()
