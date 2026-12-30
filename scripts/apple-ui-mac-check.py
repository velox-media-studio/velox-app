#!/usr/bin/env python3
"""Automated checks for macOS snapshots: readable custom sidebar and unclipped small-window pages."""
import sys
from pathlib import Path
from PIL import Image

def lum(rgb):
    def lin(c):
        c = c / 255.0
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
    r, g, b = rgb[:3]
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)

def contrast(a, b):
    return (max(a, b) + 0.05) / (min(a, b) + 0.05)

def check_sidebar(path):
    im = Image.open(path).convert('RGB')
    w, h = im.size
    # Selected first sidebar row: x 10..210, y 48..82 (logical pixels, snapshot scale 1)
    vals = []
    for y in range(50, min(80, h)):
        for x in range(14, min(206, w)):
            vals.append(lum(im.getpixel((x, y))))
    vals.sort()
    bg = vals[len(vals) // 2]
    text = vals[int(len(vals) * 0.98)]
    ratio = contrast(bg, text)
    if ratio < 3.0:
        raise SystemExit(f"{path.name}: sidebar selected row contrast {ratio:.2f} < 3.0")

def yellow_runs(path, x0=230):
    im = Image.open(path).convert('RGB')
    w, h = im.size
    rows = []
    for y in range(h):
        count = 0
        for x in range(x0, w, 2):
            r, g, b = im.getpixel((x, y))
            if r > 225 and g > 165 and b < 190:
                count += 1
        rows.append(count > 20)
    runs, cur = [], 0
    for flag in rows:
        if flag:
            cur += 1
        elif cur:
            runs.append(cur); cur = 0
    if cur: runs.append(cur)
    return max(runs) if runs else 0

def check_small_page(path, page):
    im = Image.open(path).convert('RGB')
    w, h = im.size
    run = yellow_runs(path)
    expected = 50
    if run < expected:
        raise SystemExit(f"{path.name}: primary button height {run}px (expected ~{expected}px, clipped?)")
    # Text/icons below the primary button must still be rendered (actions/synopsis or season list).
    bright = 0
    for y in range(min(h - 2, 180), h - 2, 2):
        for x in range(230, w, 3):
            if lum(im.getpixel((x, y))) > 0.55:
                bright += 1
    if bright < 120:
        raise SystemExit(f"{path.name}: content below title/play button appears missing ({bright} bright pixels)")

def main():
    directory = Path(sys.argv[1] if len(sys.argv) > 1 else '/private/tmp/velox-apple-ui-3')
    images = sorted(directory.glob('mac-*.png'))
    if not images:
        raise SystemExit('no mac-*.png snapshots found')
    for path in images:
        check_sidebar(path)
    small_sizes = ['800x600', '900x700', '1024x768', '1280x600']
    for page in ['detail', 'series']:
        for size in small_sizes:
            path = directory / f'mac-{page}-{size}.png'
            if path.exists():
                check_small_page(path, page)
    print(f'mac checks passed for {len(images)} sidebar snapshots and {len(small_sizes) * 2} small-window pages')

if __name__ == '__main__':
    main()
