#!/usr/bin/env python3
"""Converts every string catalog under Velox/ into per-language .strings files.

Each <table>.xcstrings becomes <language>.lproj/<table>.strings.

SwiftPM on Linux cannot read string catalogs. Anything this script does not
understand, including plural variations and missing translations, is an error.
"""

import json
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCES = ROOT / "Velox"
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


def find_catalogs(folder):
    return sorted(Path(folder).rglob("*.xcstrings"))


def load(catalogs):
    """Returns {table: {language: {key: value}}}; a table is a catalog's file name."""
    tables = {}
    for catalog in map(Path, catalogs):
        if catalog.stem in tables:
            raise CatalogError(f"{catalog.name}: two catalogs have this name")
        try:
            tables[catalog.stem] = parse(catalog.read_text(encoding="utf-8"))
        except (CatalogError, ValueError) as error:
            raise CatalogError(f"{catalog.name}: {error}") from error
    if not tables:
        raise CatalogError("no string catalogs found")
    languages = set().union(*tables.values())
    for table, values in tables.items():
        missing = sorted(languages - set(values))
        if missing:
            raise CatalogError(f"{table}.xcstrings: no {', '.join(missing)} translations")
    return tables


def generate(catalogs, output):
    tables = load(catalogs)
    shutil.rmtree(output, ignore_errors=True)
    for table, values in tables.items():
        for language, strings in values.items():
            folder = Path(output) / f"{language}.lproj"
            folder.mkdir(parents=True, exist_ok=True)
            lines = [f"{_quote(key)} = {_quote(value)};\n" for key, value in sorted(strings.items())]
            (folder / f"{table}.strings").write_text("".join(lines), encoding="utf-8")
    return tables


if __name__ == "__main__":
    try:
        result = generate(find_catalogs(SOURCES), OUTPUT)
    except (CatalogError, OSError) as error:
        sys.exit(f"error: {error}")
    for table, values in sorted(result.items()):
        for language, strings in sorted(values.items()):
            print(f"{table} {language}: {len(strings)} strings")
