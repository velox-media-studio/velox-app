#!/usr/bin/env python3
"""Converts Localizable.xcstrings into per-language Localizable.strings files.

SwiftPM on Linux cannot read string catalogs. Anything this script does not
understand, including plural variations and missing translations, is an error.
"""

import json
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CATALOG = ROOT / "Velox" / "Localizable.xcstrings"
OUTPUT = ROOT / "Generated" / "L10n"


class CatalogError(Exception):
    pass


def _unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise CatalogError(f"duplicate key {key!r}")
        result[key] = value
    return result


def _fields(value, allowed, where):
    if not isinstance(value, dict):
        raise CatalogError(f"{where}: expected an object")
    unknown = set(value) - set(allowed)
    if unknown:
        raise CatalogError(f"{where}: unsupported field(s) {', '.join(sorted(unknown))}")
    return value


def parse(text):
    """Returns {language: {key: value}} for a catalog's JSON text."""
    catalog = _fields(
        json.loads(text, object_pairs_hook=_unique),
        ("sourceLanguage", "strings", "version"),
        "catalog",
    )
    if catalog.get("version") != "1.0":
        raise CatalogError(f"catalog: unsupported version {catalog.get('version')!r}")
    source = catalog.get("sourceLanguage")
    strings = catalog.get("strings")
    if not isinstance(source, str) or not isinstance(strings, dict) or not strings:
        raise CatalogError("catalog: sourceLanguage and a non-empty strings object are required")

    values = {}
    for key, entry in strings.items():
        _fields(entry, ("comment", "extractionState", "localizations"), key)
        localizations = entry.get("localizations")
        if not isinstance(localizations, dict) or not localizations:
            raise CatalogError(f"{key}: no localizations")
        for language, localization in localizations.items():
            where = f"{key} [{language}]"
            _fields(localization, ("stringUnit",), where)
            unit = _fields(localization.get("stringUnit"), ("state", "value"), where)
            if unit.get("state") != "translated":
                raise CatalogError(f"{where}: state is {unit.get('state')!r}, not 'translated'")
            if not isinstance(unit.get("value"), str) or not unit["value"]:
                raise CatalogError(f"{where}: empty value")
            values.setdefault(language, {})[key] = unit["value"]

    values.setdefault(source, {})
    for language, table in values.items():
        missing = sorted(set(strings) - set(table))
        if missing:
            raise CatalogError(f"missing {language} translation for: {', '.join(missing)}")
    return values


def _quote(text):
    for plain, escaped in (("\\", "\\\\"), ('"', '\\"'), ("\n", "\\n"), ("\r", "\\r"), ("\t", "\\t")):
        text = text.replace(plain, escaped)
    return f'"{text}"'


def generate(catalog, output):
    values = parse(Path(catalog).read_text(encoding="utf-8"))
    shutil.rmtree(output, ignore_errors=True)
    for language, table in values.items():
        folder = Path(output) / f"{language}.lproj"
        folder.mkdir(parents=True)
        lines = [f"{_quote(key)} = {_quote(value)};\n" for key, value in sorted(table.items())]
        (folder / "Localizable.strings").write_text("".join(lines), encoding="utf-8")
    return values


if __name__ == "__main__":
    try:
        result = generate(CATALOG, OUTPUT)
    except (CatalogError, OSError, ValueError) as error:
        sys.exit(f"error: {CATALOG.name}: {error}")
    for language, table in sorted(result.items()):
        print(f"{language}: {len(table)} strings")
