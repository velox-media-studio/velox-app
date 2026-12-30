#!/usr/bin/env python3
"""Shared adb device selection.

Auto-selects only when exactly one `emulator-*` device is online. Any other
device (a physical device, no device, or multiple emulators) requires SERIAL.
"""
from __future__ import annotations

import subprocess
import sys


def parse_online(devices_output: str) -> list[str]:
    online = []
    for line in devices_output.splitlines()[1:]:
        parts = line.split()
        if len(parts) >= 2 and parts[1] == "device":
            online.append(parts[0])
    return online


def select_serial(devices_output: str, explicit: str = "") -> str:
    """Return the chosen serial or raise SystemExit with SERIAL instructions."""
    explicit = (explicit or "").strip()
    if explicit:
        return explicit
    online = parse_online(devices_output)
    emulators = [serial for serial in online if serial.startswith("emulator-")]
    if len(emulators) == 1:
        return emulators[0]
    found = ", ".join(online) or "none"
    raise SystemExit(
        "Auto-selection only picks a single emulator- device; set SERIAL=<serial> "
        "explicitly for a physical device or multiple emulators "
        f"(for example: SERIAL=<serial> ./scripts/android-ui-check.py). Online: {found}"
    )


def main(argv: list[str]) -> int:
    adb = argv[1] if len(argv) > 1 else "adb"
    explicit = argv[2] if len(argv) > 2 else ""
    if explicit.strip():
        print(explicit.strip())
        return 0
    output = subprocess.run([adb, "devices"], capture_output=True, text=True, timeout=20).stdout
    try:
        print(select_serial(output))
        return 0
    except SystemExit as exc:
        print(exc, file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
