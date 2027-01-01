# Velox Internationalization (`i18n/`)

Single source of truth for UI copy across **Android**, **Apple (iOS / iPadOS / macOS)**, and future **Windows / Linux / TV** clients.

## Layout

- `locales.json` — Supported locales and platform identifiers (`apple`, `androidDir`, `androidConfig`, `androidLocaleTag`).
- `targets.json` — Canonical keys, argument types (`s`, `d`, `lld`), and bindings to existing platform keys (`apple`, `android`).
- `strings/<locale>/<domain>.json` — Per-locale translation dictionaries split by feature domain (`common`, `library`, `sources`, `add_source`, `search`, `settings`, `player`).

## Placeholder Rules

Translations use platform-neutral 1-indexed placeholders:

- `{1}`, `{2}`, … — Positional argument matching `args` in `targets.json`. Translators may reorder placeholders to fit target grammar; platform emitters automatically emit positional specifiers (`%1$s`, `%2$@`, `%1$d`, `%2$lld`, etc.).
- `{2:02}` — Optional zero-padded numeric width override (for example, `"{1} 小时 {2:02} 分"`).
- Literal `%` — Always write a single `%` (for example, `"{1}% watched"`). The Android and Apple emitters escape literal `%` to `%%` automatically whenever a string has format arguments.

## Common Commands

```bash
# Regenerate Android XML, Android locales_config.xml, and Apple .xcstrings
python3 scripts/i18n.py sync

# Validate all locales, placeholders, and check that generated files are up to date
python3 scripts/i18n.py check

# Validate a single locale while translating
python3 scripts/i18n.py check --locale ja

# Inspect coverage and key counts
python3 scripts/i18n.py stats

# Export bundles for future desktop / TV / web frontends
python3 scripts/i18n.py export --format json --out build/i18n-json
python3 scripts/i18n.py export --format rust --out build/i18n.rs
```

## Adding a New Language

1. Add the locale entry to `i18n/locales.json`.
2. Create `i18n/strings/<locale>/<domain>.json` for all 7 domains.
3. Update `L10n.supportedLanguages` / `L10n.languageFolder(for:)` in `apps/apple/Velox/Support/Formatting.swift` and `knownRegions` in `apps/apple/Velox.xcodeproj/project.pbxproj`.
4. Run `python3 scripts/i18n.py sync` and `python3 scripts/i18n.py check`.
   - Android `values-*/strings.xml`, `res/xml/locales_config.xml`, `build.py` release resource configs, and Apple `*.xcstrings` update automatically.

## Adding a Future Platform (Windows / Linux / TV)

Future frontends read canonical keys directly (no platform alias needed):
- Use `python3 scripts/i18n.py export --format rust --out ...` for zero-dependency compiled Rust lookup tables, or
- Use `python3 scripts/i18n.py export --format json --out ...` for runtime JSON / Web / Tauri / Flutter bundles, or
- Add a dedicated emitter directly in `scripts/i18n.py`.
