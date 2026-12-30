#!/usr/bin/env python3
"""Prints the UDID of the named iOS 27.0 simulator that comes with the runner."""

import json
import subprocess
import sys

name = sys.argv[1]
listing = subprocess.check_output(["xcrun", "simctl", "list", "devices", "available", "-j"])
devices = json.loads(listing)["devices"]
for runtime, entries in devices.items():
    if runtime.endswith("iOS-27-0"):
        for entry in entries:
            if entry["name"] == name:
                print(entry["udid"])
                sys.exit(0)
sys.exit(f"no iOS 27.0 simulator named {name!r}")
