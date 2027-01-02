#!/usr/bin/env python3
"""Check that the documentation still matches the layout of the repository.

Every crates/* and apps/* directory is in the tables of both READMEs and in
docs/architecture.html, the dependencies on that page are those of the
Cargo.toml files, and relative links in the documents lead somewhere.
"""
import json
import re
import sys
import tomllib
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
PAGE = "docs/architecture.html"
READMES = ("README.md", "README.zh-CN.md")
DATA = re.compile(r'<script type="application/json" id="deps">(.*?)</script>', re.S)
LINK = re.compile(r"\]\(<?([^)<>\s]+)>?[^)]*\)")
CODE = re.compile(r"^```.*?^```[ \t]*$|`[^`\n]*`", re.M | re.S)


def directories(root, parent):
    return sorted(f"{parent}/{path.name}" for path in (root / parent).iterdir() if path.is_dir())


def dependencies(root):
    """Normal dependencies between the crates; dev and build ones are left out."""
    crates = [name.split("/")[1] for name in directories(root, "crates")]
    found = {}
    for crate in crates:
        manifest = tomllib.loads((root / "crates" / crate / "Cargo.toml").read_text(encoding="utf-8"))
        tables = [manifest, *manifest.get("target", {}).values()]
        names = (name for table in tables for name in table.get("dependencies", {}))
        found[crate] = sorted({name for name in names if name in crates})
    return found


def check(root):
    problems = []
    page = (root / PAGE).read_text(encoding="utf-8")
    block = DATA.search(page)
    shown = {k: sorted(v) for k, v in json.loads(block.group(1)).items()} if block else {}
    actual = dependencies(root)
    for crate in sorted(actual.keys() | shown.keys()):
        if actual.get(crate) != shown.get(crate):
            problems.append(f"{PAGE}: dependencies of {crate} are {shown.get(crate)}, Cargo.toml says {actual.get(crate)}")
    names = directories(root, "crates") + directories(root, "apps")
    # Crates are on the page through the data above; apps are written out.
    for name in directories(root, "apps"):
        if not re.search(re.escape(name) + r"(?![\w-])", page):
            problems.append(f"{PAGE}: {name} is missing")
    for readme in READMES:
        text = (root / readme).read_text(encoding="utf-8")
        rows = "\n".join(line for line in text.splitlines() if line.startswith("|"))
        for name in names:
            if not re.search(r"[`(]" + re.escape(name) + r"/?[`)]", rows):
                problems.append(f"{readme}: {name} is not in a table")
    for path in [root / readme for readme in READMES] + sorted((root / "docs").rglob("*.md")):
        for target in LINK.findall(CODE.sub("", path.read_text(encoding="utf-8"))):
            file = unquote(target.split("#")[0])
            if file and not re.match(r"[a-z][a-z0-9+.-]*:", file) and not (path.parent / file).exists():
                problems.append(f"{path.relative_to(root).as_posix()}: broken link {target}")
    return problems


def main():
    problems = check(ROOT)
    for problem in problems:
        print(problem, file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
