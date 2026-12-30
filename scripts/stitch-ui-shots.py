#!/usr/bin/env python3
"""Stitch prototype (left) and native (right) screenshots side by side."""
import sys
from PIL import Image

proto, native, out = sys.argv[1:4]
a = Image.open(proto).convert('RGB')
b = Image.open(native).convert('RGB')
# Scale both to the prototype's logical height so the split is easy to compare.
h = a.height
b = b.resize((round(b.width * h / b.height), h), Image.LANCZOS)
canvas = Image.new('RGB', (a.width + b.width, h), (0, 0, 0))
canvas.paste(a, (0, 0))
canvas.paste(b, (a.width, 0))
canvas.save(out, optimize=True)
print(f'comparison -> {out} ({canvas.width}x{canvas.height})')
