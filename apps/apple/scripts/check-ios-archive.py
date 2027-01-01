#!/usr/bin/env python3
"""Checks an iOS release archive without going online. Run by release-ios.sh."""
import argparse
import json
import pathlib
import plistlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[3]
VERSION = "1.0.0"
SIZE_LIMIT_MB = 200
# Launch arguments and variables only debug builds may read. Swift keeps strings
# of up to 15 bytes inside the code, where this cannot see them, so the sources
# are scanned as well.
DEBUG_STRINGS = re.compile(r"^(-(ui[A-Z]|velox[A-Z]|playFile|snapshot|flatGlass|memorySecrets)|VELOX_(FLAT|DATA|STRESS|LOG))")
READS_LAUNCH = re.compile(r"processInfo\.(arguments|environment)|process\.(arguments|environment)")
HARMLESS = ("XCTestConfigurationFilePath", "SIMULATOR_MODEL_IDENTIFIER", "init(arguments:")

failures = []


def report(ok, title, detail=""):
    print(f"{'PASS' if ok else 'FAIL'}  {title}" + (f": {detail}" if detail else ""))
    if not ok:
        failures.append(title)


def run(*command):
    return subprocess.check_output(command, text=True, timeout=120, errors="replace")


def load(path):
    try:
        with open(path, "rb") as file:
            return plistlib.load(file)
    except (OSError, ValueError):
        return None


def apple_languages(locales):
    entries = locales["locales"] if isinstance(locales, dict) and "locales" in locales else locales
    if isinstance(entries, dict):
        entries = list(entries.values())
    return [entry["apple"] for entry in entries]


def tmdb_images(app):
    """Loose files and asset catalog entries of the app that are named after TMDB."""
    names = {p.name for p in app.rglob("*") if "tmdb" in p.name.lower()}
    for catalog in app.rglob("Assets.car"):
        for asset in json.loads(run("xcrun", "assetutil", "--info", str(catalog))):
            name = asset.get("Name", "")
            if "tmdb" in name.lower():
                names.add(name)
    return sorted(names)


def ungated_reads():
    """Places where a release build would read launch arguments or the environment."""
    found = []
    for source in sorted((ROOT / "apps/apple/Velox").rglob("*.swift")) + sorted((ROOT / "apps/apple/Sources").rglob("*.swift")):
        stack = []
        for number, line in enumerate(source.read_text().splitlines(), 1):
            text = line.strip()
            if text.startswith("#if"):
                stack.append(text[3:].strip())
            elif text.startswith("#else") or text.startswith("#elseif"):
                stack[-1] = "!" + stack[-1]
            elif text.startswith("#endif"):
                stack.pop()
            elif (READS_LAUNCH.search(text) and not text.startswith("//")
                  and not any("DEBUG" in c and not c.startswith("!") for c in stack)
                  and not any(word in text for word in HARMLESS)):
                found.append(f"{source.relative_to(ROOT)}:{number}")
    return found


def loads_playback_library_later(app, executable, frameworks):
    """The app starts without the playback library and loads it when it plays."""
    linked = run("otool", "-L", str(executable))
    for name in ("Libmpv", "MoltenVK"):
        report(f"{name}.framework/" not in linked, f"{name} is not loaded at launch")
        bundle = frameworks / f"{name}.framework"
        signed = (bundle / name).is_file() and subprocess.run(
            ["codesign", "--verify", "--strict", str(bundle)], timeout=120).returncode == 0
        report(signed, f"{name} is embedded and signed")


def finish():
    print(f"\n{len(failures)} failed" + (f": {'; '.join(failures)}" if failures else ""))
    sys.exit(1 if failures else 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=pathlib.Path)
    parser.add_argument("--bundle-id")
    args = parser.parse_args()
    # A built Mac app is only checked for how it loads the playback library.
    if args.archive.suffix == ".app":
        contents = args.archive / "Contents"
        executable = contents / "MacOS" / load(contents / "Info.plist")["CFBundleExecutable"]
        loads_playback_library_later(args.archive, executable, contents / "Frameworks")
        finish()
    if not args.bundle_id:
        parser.error("--bundle-id is required for an archive")
    apps = list((args.archive / "Products/Applications").glob("*.app"))
    if len(apps) != 1:
        sys.exit(f"no app in {args.archive}; run release-ios.sh archive first")
    app = apps[0]
    info = load(app / "Info.plist")

    got = info.get("CFBundleIdentifier")
    report(got == args.bundle_id, "bundle identifier", got)
    got = info.get("CFBundleShortVersionString")
    report(got == VERSION, "version", got)
    got = info.get("CFBundleVersion", "")
    report(bool(re.fullmatch(r"\d{6}\.\d{4}", got)), "build number", got)
    icon = info.get("CFBundleIcons", {}).get("CFBundlePrimaryIcon")
    report(bool(icon) and (app / "Assets.car").is_file(), "app icon")
    report("UILaunchScreen" in info or "UILaunchStoryboardName" in info, "launch screen")
    orientations = info.get("UISupportedInterfaceOrientations~ipad", [])
    report(len(set(orientations)) == 4, "iPad orientations", f"{len(set(orientations))} of 4")

    frameworks = sorted((app / "Frameworks").glob("*.framework"))
    for bundle in [app] + frameworks:
        manifest = load(bundle / "PrivacyInfo.xcprivacy")
        ok = manifest is not None and manifest.get("NSPrivacyTracking") is False
        detail = ""
        if manifest:
            detail = ", ".join(
                f"{a['NSPrivacyAccessedAPIType'].removeprefix('NSPrivacyAccessedAPICategory')}"
                f" {'+'.join(a['NSPrivacyAccessedAPITypeReasons'])}"
                for a in manifest.get("NSPrivacyAccessedAPITypes", []))
        report(ok, f"privacy manifest of {bundle.name}", detail or ("missing" if manifest is None else ""))

    report(info.get("ITSAppUsesNonExemptEncryption") is False, "encryption key is NO")
    usage = [key for key in info if key.endswith("UsageDescription")]
    locales = json.loads((ROOT / "i18n/locales.json").read_text())
    for language in apple_languages(locales):
        strings = load(app / f"{language}.lproj/InfoPlist.strings") or {}
        missing = [key for key in usage if not strings.get(key)]
        report(bool(usage) and not missing, f"permission texts in {language}", ", ".join(missing or usage))

    report(info.get("VeloxPlaybackRecord") == "NO", "playback record is off")
    # This release looks nothing up online: no key for it, and none of its art.
    report("VeloxTMDBKey" not in info, "no TMDB key field")
    images = tmdb_images(app)
    report(not images, "no TMDB images", ", ".join(images))
    report((app / "Licenses.json").is_file(), "license list")

    binaries = [app / info["CFBundleExecutable"]] + [f / f.stem for f in frameworks]
    strings = run("strings", "-a", str(binaries[0])).splitlines()
    debug = sorted({line for line in strings if DEBUG_STRINGS.match(line)})
    report(not debug, "no debug arguments in the binary", ", ".join(debug))
    reads = ungated_reads()
    report(not reads, "launch arguments are read in debug builds only", ", ".join(reads))

    private, foreign = [], []
    for binary in binaries:
        for line in run("otool", "-L", str(binary)).splitlines()[1:]:
            library = line.split(" (")[0].strip()
            if "PrivateFrameworks" in library:
                private.append(library)
            elif library.startswith("@rpath/"):
                inside = (app / "Frameworks" / library.removeprefix("@rpath/")).is_file()
                # The Swift runtime is also found on the system.
                if not inside and not library.startswith("@rpath/libswift"):
                    foreign.append(library)
            elif not library.startswith(("/usr/lib/", "/System/Library/Frameworks/")):
                foreign.append(library)
        architectures = run("lipo", "-archs", str(binary)).split()
        report(architectures == ["arm64"], f"architecture of {binary.name}", " ".join(architectures))
    report(not private and not foreign, "links public libraries only", ", ".join(private + foreign))

    loads_playback_library_later(app, binaries[0], app / "Frameworks")

    size = sum(p.stat().st_size for p in app.rglob("*") if p.is_file() and not p.is_symlink()) / 1e6
    report(size <= SIZE_LIMIT_MB, "size of the app", f"{size:.1f} MB (limit {SIZE_LIMIT_MB})")

    symbols = args.archive / "dSYMs" / f"{app.name}.dSYM"
    uuid = re.compile(r"UUID: (\S+)")
    same = symbols.is_dir() and set(uuid.findall(run("dwarfdump", "--uuid", str(symbols)))) == set(
        uuid.findall(run("dwarfdump", "--uuid", str(binaries[0]))))
    report(same, "dSYM of the app")

    finish()


if __name__ == "__main__":
    main()
