#!/usr/bin/env python3
"""Check docs/postmortems: a report whose test was renamed or removed still reads as if it were guarded.

Read-only. A test name counts wherever the named file has it outside comments. Whether CI runs the test,
and whether it still tests that failure, is for the person reading the change.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DIRECTORY = "docs/postmortems"
MAX_BYTES = 5000
GUARDS = "What guards it"
SECTIONS = ["Symptom", "Root cause", "Dead ends", "What we do now", GUARDS, "Not covered", "Lesson"]
NO_CHECK = "No automated check."
NAME = re.compile(r"(\d+)(?:-[a-z0-9]+)+\.md")
FENCE = re.compile(r"^```.*?^```[ \t]*$", re.M | re.S)
# A backticked path with a directory and an extension, or anything with "::".
REFERENCE = re.compile(r"`([^`\s]*::[^`]*|[\w.+-]+(?:/[\w.+-]+)+\.\w+)`")


def code_of(path):
    """The file's text without comments."""
    text = path.read_text(encoding="utf-8", errors="replace")
    if path.suffix in (".py", ".sh", ".yml", ".toml"):
        return re.sub(r"(^|\s)#.*", "", text)
    text = re.sub(r"^[ \t]*/\*.*?\*/", "", text, flags=re.M | re.S)
    return re.sub(r"(?<!:)//.*", "", text)


def check_references(root, text):
    for reference in REFERENCE.findall(text):
        path, *names = reference.split("::")
        if not (root / path).is_file():
            yield f"{path} does not exist"
            continue
        code = code_of(root / path)
        for name in names:
            if not re.search(rf"(?<!\w){re.escape(name)}(?!\w)", code):
                yield f"{path} has no {name}"


def check_report(root, path):
    if len(path.read_bytes()) > MAX_BYTES:
        yield f"longer than {MAX_BYTES} bytes"
    text = FENCE.sub("", path.read_text(encoding="utf-8"))
    head, *parts = re.split(r"^## +(.*?)[ \t]*$", text, flags=re.M)
    titles, bodies = parts[::2], [body.strip() for body in parts[1::2]]
    if titles != SECTIONS:
        yield "the sections must be, in this order: " + ", ".join(SECTIONS)
    yield from (f"section {title} is empty" for title, body in zip(titles, bodies) if not body)
    yield from check_references(root, head)
    guards = dict(zip(titles, bodies)).get(GUARDS, "")
    if not guards.startswith(NO_CHECK) and not REFERENCE.search(guards):
        yield f'{GUARDS} names no file; name one or start with "{NO_CHECK}"'
    yield from check_references(root, guards)


def scan(root):
    directory = root / DIRECTORY
    index = directory / "README.md"
    if not index.is_file():
        return [f"{DIRECTORY}/README.md is missing"]
    rows = "\n".join(line for line in FENCE.sub("", index.read_text(encoding="utf-8")).splitlines()
                     if line.startswith("|"))
    listed = set(re.findall(r"\]\(([^)/#]+\.md)\)", rows))
    problems, numbers = [], {}
    reports = sorted(p for p in directory.iterdir() if p.name != "README.md" and not p.name.startswith("."))
    for path in reports:
        match = NAME.fullmatch(path.name)
        if not match:
            problems.append(f"{path.name}: the name must be <issue or PR number>-<short-name>.md")
            continue
        other = numbers.setdefault(match[1], path.name)
        if other != path.name:
            problems.append(f"{path.name}: {other} is already about #{match[1]}; add to that one")
        if path.name not in listed:
            problems.append(f"{path.name}: not in the table of README.md")
        problems += [f"{path.name}: {problem}" for problem in check_report(root, path)]
    problems += [f"README.md: lists {name}, which does not exist"
                 for name in sorted(listed - {p.name for p in reports})]
    return problems


def main():
    problems = scan(ROOT)
    print("\n".join(problems) if problems else "postmortems: no problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
