# Velox app icon

The playback progress bar folded into a V, with the bright dot marking the current position.

| File | Use |
| --- | --- |
| `velox-icon.svg` | Master artwork, full-bleed square, layers `background`, `v`, `glow`, `dot` |
| `velox-icon-mono.svg` | One-colour mark on a transparent background |
| `velox-icon-1024.png`, `velox-icon-512.png` | Raster copies for stores and web pages |

Do not round the corners of these files; each platform applies its own mask.

## Changing the icon

Shapes and colours live in `generate.py`. Run it from the repository root (the PNG
export needs `rsvg-convert`):

```sh
python3 docs/brand/generate.py
```

It writes the files above and:

- `apps/apple/Velox/AppIcon.icon` (iPhone, iPad and Mac)
- `apps/android/src/main/res/drawable/ic_launcher_{background,foreground,monochrome}.xml`

Do not edit any of those by hand. `AppIcon.icon` opens in Icon Composer for previews,
but a change saved there is overwritten the next time the script runs.
