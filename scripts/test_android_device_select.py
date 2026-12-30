#!/usr/bin/env python3
"""Device-selection tests that do not require a connected device."""
from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from android_device_select import select_serial  # noqa: E402

HEADER = "List of devices attached\n"
EMU = "emulator-5554"


class SelectSerialTests(unittest.TestCase):
    def test_no_devices(self):
        with self.assertRaises(SystemExit) as ctx:
            select_serial(HEADER)
        self.assertIn("SERIAL=<serial>", str(ctx.exception))
        self.assertIn("Online: none", str(ctx.exception))

    def test_one_emulator(self):
        self.assertEqual(select_serial(HEADER + f"{EMU}\tdevice\n"), EMU)

    def test_two_emulators(self):
        output = HEADER + f"{EMU}\tdevice\nemulator-5556\tdevice\n"
        with self.assertRaises(SystemExit) as ctx:
            select_serial(output)
        self.assertIn("SERIAL=<serial>", str(ctx.exception))
        self.assertIn(f"{EMU}, emulator-5556", str(ctx.exception))

    def test_one_physical_device(self):
        with self.assertRaises(SystemExit) as ctx:
            select_serial(HEADER + "some-handset\tdevice usb:1X\n")
        self.assertIn("SERIAL=<serial>", str(ctx.exception))
        self.assertIn("some-handset", str(ctx.exception))

    def test_one_physical_plus_one_emulator(self):
        output = HEADER + f"some-handset\tdevice usb:1X\n{EMU}\tdevice\n"
        self.assertEqual(select_serial(output), EMU)

    def test_explicit_serial(self):
        self.assertEqual(select_serial(HEADER + "some-handset\tdevice\n", "127.0.0.1:6555"),
                         "127.0.0.1:6555")
        self.assertEqual(select_serial(HEADER, "some-handset"), "some-handset")

    def test_ignores_offline_and_unauthorized(self):
        output = HEADER + "some-handset\tunauthorized\nemulator-5554\toffline\n"
        with self.assertRaises(SystemExit):
            select_serial(output)


if __name__ == "__main__":
    unittest.main()
