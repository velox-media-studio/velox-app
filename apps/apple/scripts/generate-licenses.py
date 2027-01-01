#!/usr/bin/env python3
"""Writes apps/apple/Velox/Licenses.json, the list behind the app's licenses page.

  generate-licenses.py                 write the file
  generate-licenses.py --check         fail if it no longer matches the dependencies
  generate-licenses.py --import-native MPV_BUILDS_DIR SOURCE_DIR...
                                       rewrite apps/apple/licenses/native.json

The Rust packages come from `cargo metadata` and the license files they ship.
The playback library's components come from native.json, which is imported from
THIRD_PARTY.md of velox-mpv-builds and the unpacked sources of each component
(the first SOURCE_DIR that has a component's license wins). Import again
whenever mpv.lock changes.
"""
import argparse
import json
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[3]
NATIVE = ROOT / "apps/apple/licenses/native.json"
OUTPUT = ROOT / "apps/apple/Velox/Licenses.json"
TARGETS = ["aarch64-apple-ios", "aarch64-apple-ios-sim", "aarch64-apple-darwin"]
LICENSE_NAMES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")

# Component in THIRD_PARTY.md: shown name and license files in its sources.
NATIVE_FILES = {
    "mpv": ("mpv", ["Copyright", "LICENSE.LGPL"]),
    "ffmpeg": ("FFmpeg", ["LICENSE.md", "COPYING.LGPLv2.1"]),
    "libplacebo": ("libplacebo", ["LICENSE"]),
    "libass": ("libass", ["COPYING"]),
    "freetype": ("FreeType", ["LICENSE.TXT", "docs/FTL.TXT"]),
    "harfbuzz": ("HarfBuzz", ["COPYING"]),
    "fribidi": ("FriBidi", ["COPYING"]),
    "libunibreak": ("libunibreak", ["LICENCE"]),
    "dav1d": ("dav1d", ["COPYING"]),
    "xxhash": ("xxHash", ["LICENSE"]),
    "glslang": ("glslang", ["LICENSE.txt"]),
    "moltenvk-all": ("MoltenVK", ["LICENSE"]),
    "spirv-cross": ("SPIRV-Cross", ["LICENSES/MIT.txt"]),
}


def clean(text):
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").split("\n")]
    return "\n".join(lines).strip("\n") + "\n"


def read(path):
    return clean(path.read_text(encoding="utf-8", errors="replace"))


PLACEHOLDER = "Copyright (c) <year> <copyright holders>"
COPYRIGHT = re.compile(r"^\s*(?:\*+|//)\s*Copyright:?\s*(?:\(c\)\s*)?(\d{4}(?:\s*[-,]\s*\d{4})*),?\s+(.+?)\s*$")


def source_copyrights(folder):
    """The copyright lines at the top of a component's sources, one per holder."""
    years = {}
    for path in sorted(folder.glob("*")):
        if path.suffix not in (".c", ".cpp", ".h", ".hpp") or not path.is_file():
            continue
        with path.open(encoding="utf-8", errors="replace") as source:
            for _, line in zip(range(10), source):
                match = COPYRIGHT.match(line)
                if match:
                    holder = match[2].replace(", Inc", " Inc").rstrip(".")
                    years.setdefault(holder, []).extend(map(int, re.findall(r"\d{4}", match[1])))
    lines = []
    for holder, found in sorted(years.items()):
        first, last = min(found), max(found)
        span = str(first) if first == last else f"{first}-{last}"
        lines.append(f"Copyright (c) {span} {holder}")
    return lines


def fill_copyright(text, folder):
    """Puts the holders into a license text that only has a blank for them."""
    if "<copyright holders>" not in text:
        return text
    lines = source_copyrights(folder)
    if not lines or PLACEHOLDER not in text:
        sys.exit(f"cannot fill in the copyright holders of {folder.name} from its sources")
    text = text.replace("MIT License " + PLACEHOLDER, "MIT License\n\n" + PLACEHOLDER)
    return text.replace(PLACEHOLDER, "\n".join(lines))


def rust_license(path):
    """The toolchain ships the bare MIT template; rust-lang/rust's LICENSE-MIT names the holder."""
    return read(path).replace(PLACEHOLDER, "Copyright (c) The Rust Project Contributors")


def mpv_release():
    for line in (ROOT / "mpv.lock").read_text().splitlines():
        if line.startswith("release="):
            return line.split("=", 1)[1]
    sys.exit("mpv.lock has no release line")


def import_native(builds, sources):
    components = []
    for line in (builds / "THIRD_PARTY.md").read_text().splitlines():
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if len(cells) != 5 or cells[3] not in ("all", "apple"):
            continue
        key, version, license_id, _, url = cells
        if key not in NATIVE_FILES:
            sys.exit(f"{key} is new: add its license files to NATIVE_FILES")
        name, files = NATIVE_FILES[key]
        texts = []
        for file in files:
            found = next((s / key / file for s in sources if (s / key / file).is_file()), None)
            if found is None:
                sys.exit(f"no source folder has {key}/{file}")
            source = next(s / key for s in sources if found == s / key / file)
            texts.append(fill_copyright(read(found), source))
        components.append({"name": name, "version": version, "license": license_id,
                           "source": url, "texts": texts})
    sysroot = pathlib.Path(subprocess.check_output(
        ["rustc", "--print", "sysroot"], text=True, timeout=60).strip())
    standard = [rust_license(sysroot / "share/doc/rust/licenses" / f) for f in ("MIT.txt", "Apache-2.0.txt")]
    data = {
        "release": mpv_release(),
        "components": components,
        "standardLibrary": {"name": "Rust standard library", "version": "", "license": "MIT OR Apache-2.0",
                            "source": "https://github.com/rust-lang/rust", "texts": standard},
    }
    NATIVE.parent.mkdir(exist_ok=True)
    NATIVE.write_text(json.dumps(data, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"{NATIVE.relative_to(ROOT)}: {len(components)} components")


def license_files(folder):
    found = []
    for entry in sorted(folder.iterdir()):
        if not entry.name.upper().startswith(LICENSE_NAMES):
            continue
        if entry.is_file() and entry.suffix not in (".rs", ".spdx"):
            found.append(entry)
        elif entry.is_dir():
            found += sorted(p for p in entry.iterdir() if p.is_file())
    return found


def rust_packages():
    """The outside packages the core is built from, on the platforms the app ships."""
    command = ["cargo", "metadata", "--format-version", "1", "--locked"]
    for target in TARGETS:
        command += ["--filter-platform", target]
    data = json.loads(subprocess.check_output(command, cwd=ROOT, timeout=600))
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    pending = [i for i in data["workspace_members"] if packages[i]["name"] == "velox-ffi"]
    seen = set()
    while pending:
        current = pending.pop()
        if current in seen:
            continue
        seen.add(current)
        pending += [d["pkg"] for d in nodes[current]["deps"]
                    if any(kind["kind"] is None for kind in d["dep_kinds"])]
    return sorted((packages[i] for i in seen if packages[i]["source"]),
                  key=lambda p: (p["name"].lower(), p["version"]))


def build():
    native = json.loads(NATIVE.read_text(encoding="utf-8"))
    if native["release"] != mpv_release():
        sys.exit(f"native.json is for {native['release']} but mpv.lock says {mpv_release()}: "
                 "run --import-native again")
    packages = rust_packages()
    texts = {p["id"]: [read(f) for f in license_files(pathlib.Path(p["manifest_path"]).parent)]
             for p in packages}
    for package in packages:
        if texts[package["id"]]:
            continue
        # Some crates of a repository ship no license file; a sibling has it.
        sibling = next((p for p in packages if p["repository"] == package["repository"]
                        and p["license"].replace("/", " OR ") == package["license"].replace("/", " OR ")
                        and texts[p["id"]]), None)
        if sibling:
            texts[package["id"]] = texts[sibling["id"]]
        elif package["license"] == "MPL-2.0":
            texts[package["id"]] = [read(ROOT / "LICENSE")]
        else:
            sys.exit(f"{package['name']} {package['version']} ships no license file")

    pool = []

    def entry(group, item, its_texts):
        indexes = []
        for text in its_texts:
            if text not in pool:
                pool.append(text)
            indexes.append(pool.index(text))
        return {"group": group, "name": item["name"], "version": item["version"],
                "license": item["license"], "source": item["source"], "texts": indexes}

    components = [entry("playback", c, c["texts"]) for c in native["components"]]
    for package in packages:
        source = package["repository"] or f"https://crates.io/crates/{package['name']}"
        item = {"name": package["name"], "version": package["version"],
                "license": package["license"].replace("/", " OR "), "source": source}
        components.append(entry("core", item, texts[package["id"]]))
    standard = native["standardLibrary"]
    components.append(entry("core", standard, standard["texts"]))
    data = {"components": components, "texts": pool}
    return json.dumps(data, indent=1, ensure_ascii=False) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--import-native", nargs="+", type=pathlib.Path, metavar="DIR")
    args = parser.parse_args()
    if args.import_native:
        if len(args.import_native) < 2:
            parser.error("--import-native needs MPV_BUILDS_DIR and at least one SOURCE_DIR")
        import_native(args.import_native[0], args.import_native[1:])
        return
    output = build()
    if args.check:
        current = OUTPUT.read_text(encoding="utf-8") if OUTPUT.is_file() else ""
        if current != output:
            sys.exit("apps/apple/Velox/Licenses.json is out of date: run python3 apps/apple/scripts/generate-licenses.py")
        print("Licenses.json matches the dependencies")
        return
    OUTPUT.write_text(output, encoding="utf-8")
    print(f"{OUTPUT.relative_to(ROOT)}: {output.count(chr(34) + 'group' + chr(34))} components")


if __name__ == "__main__":
    main()
