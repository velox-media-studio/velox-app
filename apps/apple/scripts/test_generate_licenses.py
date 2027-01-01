import importlib.util
import pathlib
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("generate-licenses.py")
spec = importlib.util.spec_from_file_location("generate_licenses", SCRIPT)
licenses = importlib.util.module_from_spec(spec)
spec.loader.exec_module(licenses)

TEMPLATE = "MIT License Copyright (c) <year> <copyright holders>\n\nPermission is hereby granted\n"


class FillCopyrightTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = pathlib.Path(folder.name)

    def write(self, name, text):
        (self.folder / name).write_text(text, encoding="utf-8")

    def test_holders_come_from_the_source_headers(self):
        self.write("a.hpp", "/*\n * Copyright 2015-2019 Example Limited\n */\n")
        self.write("b.cpp", "/*\n * Copyright 2018-2021 Example Limited\n"
                            " * Copyright 2016 Another Author\n */\n")
        self.write("c.h", "// Copyright (c) 2014-2016,2020 The Group, Inc.\n")
        self.assertEqual(
            licenses.fill_copyright(TEMPLATE, self.folder),
            "MIT License\n\n"
            "Copyright (c) 2016 Another Author\n"
            "Copyright (c) 2015-2021 Example Limited\n"
            "Copyright (c) 2014-2020 The Group Inc\n"
            "\nPermission is hereby granted\n")

    def test_sources_without_a_holder_are_an_error(self):
        self.write("a.hpp", "/* nothing here */\n")
        with self.assertRaises(SystemExit):
            licenses.fill_copyright(TEMPLATE, self.folder)

    def test_a_text_without_a_blank_is_kept(self):
        self.assertEqual(licenses.fill_copyright("as it is\n", self.folder), "as it is\n")


if __name__ == "__main__":
    unittest.main()
