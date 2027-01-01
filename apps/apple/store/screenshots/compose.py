#!/usr/bin/env python3
"""Puts a title over each raw screenshot. Needs Google Chrome and Pillow.

  compose.py RAW_DIR OUT_DIR [--sheet sheet.png]

RAW_DIR holds <iphone|ipad>/<locale>/<name>.png, the names being those of
titles.json. OUT_DIR gets <locale>/<iphone|ipad>-<name>.png, opaque and at the
size App Store Connect takes, ready for `store.py screenshots`.
"""

import argparse
import html
import json
import os
import signal
import subprocess
import tempfile
import time
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
# width, height, title area, title size, corner radius
DEVICES = {"iphone": (1320, 2868, 440, 92, 72), "ipad": (2064, 2752, 400, 108, 44)}


def render(page, png, width, height, profile):
    """Headless Chrome is slow to exit, so it is stopped once the picture is written."""
    process = subprocess.Popen(
        [CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--no-first-run",
         "--force-device-scale-factor=1", f"--user-data-dir={profile}",
         f"--window-size={width},{height}", f"--screenshot={png}", page.as_uri()],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    size, end = -1, time.time() + 60
    while time.time() < end:
        time.sleep(.3)
        now = png.stat().st_size if png.exists() else -1
        if now > 0 and now == size:
            break
        size = now
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        process.kill()
    process.wait()
    if not png.exists():
        raise SystemExit(f"Chrome wrote no picture for {page.name}")


def sheet(files, dst):
    """One row a locale and device, in the order of titles.json."""
    height, gap = 700, 24
    rows = [[Image.open(f) for f in row] for row in files]
    rows = [[im.resize((im.width * height // im.height, height), Image.LANCZOS) for im in row]
            for row in rows]
    width = max(sum(im.width + gap for im in row) for row in rows) + gap
    canvas = Image.new("RGB", (width, len(rows) * (height + gap) + gap), (90, 92, 100))
    for y, row in enumerate(rows):
        x = gap
        for im in row:
            canvas.paste(im, (x, gap + y * (height + gap)))
            x += im.width + gap
    canvas.save(dst)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("raw", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--sheet", type=Path)
    args = parser.parse_args()
    template = (HERE / "template.html").read_text(encoding="utf-8")
    titles = json.loads((HERE / "titles.json").read_text(encoding="utf-8"))
    rows = []
    with tempfile.TemporaryDirectory() as temp:
        for device, (width, height, head, size, radius) in DEVICES.items():
            for locale, names in titles.items():
                row = []
                for name, title in names.items():
                    raw = args.raw.resolve() / device / locale / f"{name}.png"
                    if not raw.is_file():
                        print(f"missing {device}/{locale}/{name}")
                        continue
                    values = {"width": width, "height": height, "head": head, "size": size,
                              "radius": radius, "room": height - head - width // 20,
                              "title": html.escape(title), "image": raw.as_uri()}
                    text = template
                    for key, value in values.items():
                        text = text.replace("{{" + key + "}}", str(value))
                    page = Path(temp) / f"{device}-{locale}-{name}.html"
                    page.write_text(text, encoding="utf-8")
                    dst = args.out / locale / f"{device}-{name}.png"
                    dst.parent.mkdir(parents=True, exist_ok=True)
                    dst.unlink(missing_ok=True)
                    render(page, dst, width, height, Path(temp) / "profile")
                    picture = Image.open(dst).convert("RGB")  # no alpha channel
                    if picture.size != (width, height):
                        raise SystemExit(f"{dst.name} is {picture.size}")
                    picture.save(dst)
                    row.append(dst)
                    print(f"wrote {locale}/{dst.name}")
                if row:
                    rows.append(row)
    if args.sheet and rows:
        sheet(rows, args.sheet)


if __name__ == "__main__":
    main()
