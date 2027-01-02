import importlib.util
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("check_postmortems", Path(__file__).with_name("check-postmortems.py"))
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

NAME = "7-example.md"
REPORT = "# Example\n" + "".join(
    f"\n## {title}\n\n{'`src/lib.rs::the_test`' if title == check.GUARDS else 'Text.'}\n"
    for title in check.SECTIONS
)


class CheckPostmortemsTest(unittest.TestCase):
    def scan(self, report=REPORT, code="fn the_test() {}\n", table=f"| x | [7]({NAME}) |\n"):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "src").mkdir()
            (root / "src/lib.rs").write_text(code)
            (root / check.DIRECTORY).mkdir(parents=True)
            (root / check.DIRECTORY / NAME).write_text(report)
            (root / check.DIRECTORY / "README.md").write_text(table)
            return check.scan(root)

    def test_a_complete_report_passes(self):
        self.assertEqual(self.scan(), [])

    def test_a_renamed_test_fails_even_if_a_comment_keeps_the_name(self):
        problems = self.scan(code="// was the_test\nfn another_test() {}\n")
        self.assertEqual(problems, [f"{NAME}: src/lib.rs has no the_test"])

    def test_a_missing_section_fails(self):
        problems = self.scan(report=REPORT.replace("\n## Dead ends\n\nText.\n", ""))
        self.assertEqual(len(problems), 1)
        self.assertIn("sections must be", problems[0])

    def test_a_report_left_out_of_the_table_fails(self):
        self.assertEqual(self.scan(table=""), [f"{NAME}: not in the table of README.md"])


if __name__ == "__main__":
    unittest.main()
