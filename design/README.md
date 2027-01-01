# Velox Design System (`design/`)

Single source of truth for visual tokens (colors, radii, spacing/metrics, typography, motion) and the interactive UI prototype across **Apple**, **Android**, **Windows**, **Linux**, and **HarmonyOS** clients.

## Layout

- `tokens.json` — Canonical design tokens (`colors`, `radii`, `spacing`, `typography`, `motion`, and WCAG `contrastRules`).
- `ui.html` — Interactive multi-device UI design prototype (phone, tablet, desktop, TV). Its palette CSS variables, Liquid Glass variables, and color swatches are synchronized automatically from `tokens.json`.
- `scripts/theme.py` / `scripts/test_theme.py` — Cross-platform generator, contrast validator, drift checker, and unit tests.

## Generated Platform Files

Running `python3 design/scripts/theme.py sync` regenerates all platform artifacts from `design/tokens.json`:

| Target | Generated File(s) |
|---|---|
| Prototype | `design/ui.html` (CSS custom property blocks + swatch legend between marker comments) |
| Apple | `apps/apple/Velox/Design/ThemeTokens.generated.swift`, `apps/apple/Velox/Assets.xcassets/AccentColor.colorset/Contents.json` |
| Android | `apps/android/src/main/java/io/github/veloxmediastudio/velox/ui/theme/ThemeTokens.generated.kt`, `apps/android/src/main/res/values/colors.xml`, `apps/android/src/main/res/values-night/colors.xml` |
| Windows | `apps/windows/Themes/VeloxTheme.generated.xaml` |
| Linux | `apps/linux/data/style/velox-theme.generated.css` |
| HarmonyOS | `apps/harmonyos/entry/src/main/resources/base/element/color.json`, `apps/harmonyos/entry/src/main/resources/dark/element/color.json`, `apps/harmonyos/entry/src/main/resources/base/element/float.json`, `apps/harmonyos/entry/src/main/ets/theme/VeloxTheme.generated.ets` |

## Common Commands

```bash
# Regenerate all platform theme files and sync design/ui.html
python3 design/scripts/theme.py sync
# or: just theme-sync

# Validate token schema, WCAG contrast rules, and verify generated files have no drift
python3 design/scripts/theme.py check
# or: just theme-check

# Inspect token counts, contrast ratios, and managed targets
python3 design/scripts/theme.py stats

# Export portable bundles for tools or future frontends
python3 design/scripts/theme.py export --format json --out build/theme.json
python3 design/scripts/theme.py export --format css --out build/theme.css
python3 design/scripts/theme.py export --format rust --out build/theme.rs
```

## Editing Tokens or Adding a Theme

1. Edit `design/tokens.json` (never edit `*.generated.*` files or the marked blocks in `design/ui.html` by hand).
2. Run `python3 design/scripts/theme.py sync`.
3. Run `python3 design/scripts/theme.py check` to verify schema validity, WCAG contrast ratios (≥ 4.5:1 for body/accent text, ≥ 3:1 for status indicators), and zero drift across all targets.
