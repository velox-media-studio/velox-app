import importlib.util
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("check_docs", Path(__file__).with_name("check-docs.py"))
check_docs = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check_docs)

PAGE = '<script type="application/json" id="deps">{"a": [], "b": ["a"]}</script> apps/x'
README = "| `crates/a` | |\n| `crates/b` | |\n| [x](apps/x/) | |\n[page](docs/architecture.html)\n"


class CheckDocs(unittest.TestCase):
    def problems(self, **changed):
        files = {
            "crates/a/Cargo.toml": "",
            "crates/b/Cargo.toml": '[dependencies]\na = { path = "../a" }\n',
            "apps/x/main": "",
            "docs/architecture.html": PAGE,
            "README.md": README,
            "README.zh-CN.md": README,
        }
        files.update({key.replace("__", "/"): value for key, value in changed.items()})
        with tempfile.TemporaryDirectory() as directory:
            for name, text in files.items():
                path = Path(directory, name)
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text, encoding="utf-8")
            return check_docs.check(Path(directory))

    def test_matching_documents_pass(self):
        self.assertEqual(self.problems(), [])

    def test_new_crate_is_missed_everywhere(self):
        found = self.problems(**{"crates__c__Cargo.toml": ""})
        self.assertEqual(len(found), 3, found)

    def test_changed_dependency(self):
        found = self.problems(**{"crates__b__Cargo.toml": ""})
        self.assertIn("dependencies of b", found[0])

    def test_app_missing_from_page_and_table(self):
        found = self.problems(**{"apps__y__main": ""})
        self.assertEqual(len(found), 3, found)

    def test_broken_link(self):
        found = self.problems(**{"docs__a.md": "[gone](no.md) `[code](no.md)` [web](https://example.com)"})
        self.assertEqual(found, ["docs/a.md: broken link no.md"])


if __name__ == "__main__":
    unittest.main()
