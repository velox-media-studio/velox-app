#!/usr/bin/env python3
"""Interactive checks on a running Android device using only the standard library.

Uses adb + uiautomator dump for assertions, plus a PNG decoder for contrast and
status-bar uniformity checks (macOS `sips` when present, otherwise stdlib zlib).

Usage: SERIAL=<serial> ./scripts/android-ui-check.py
Auto-selection only picks a single emulator- device. Set SERIAL explicitly for
a physical device (including a loopback adb device) or multiple emulators:
  SERIAL=<serial> ./scripts/android-ui-check.py
"""
from __future__ import annotations

import json
import math
import os
import re
import struct
import subprocess
import sys
import tempfile
import time
from collections import Counter
import xml.etree.ElementTree as ET
import zlib
from pathlib import Path

PKG = "io.github.veloxmediastudio.velox"
ACT = f"{PKG}/.MainActivity"
BOUNDS_RE = re.compile(r"\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]")

SDK = Path(os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT") or (Path.home() / "Library/Android/sdk"))
ADB = Path(os.environ.get("ADB") or (SDK / "platform-tools" / "adb"))
if "-h" in sys.argv or "--help" in sys.argv:
    print(__doc__)
    raise SystemExit(0)

sys.path.insert(0, str(Path(__file__).resolve().parent))
from android_device_select import select_serial  # noqa: E402

_explicit_serial = os.environ.get("SERIAL") or ""
SERIAL = (_explicit_serial.strip() if _explicit_serial.strip()
          else select_serial(subprocess.run([str(ADB), "devices"], capture_output=True,
                                            text=True, timeout=20).stdout))

failures: list[str] = []
checks: list[str] = []


def check(name: str, condition: bool, detail: str = "") -> None:
    checks.append(name)
    if condition:
        print(f"PASS {name}")
    else:
        failures.append(name)
        print(f"FAIL {name} {detail}")


def adb(*args: str, timeout: float = 60, binary: bool = False):
    cmd = [str(ADB), "-s", SERIAL, *args]
    try:
        res = subprocess.run(cmd, capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError(f"adb timed out: {' '.join(cmd)}") from exc
    if res.returncode != 0:
        raise RuntimeError(f"adb failed ({res.returncode}): {' '.join(cmd)}\n{res.stderr.decode('utf-8', 'replace')}")
    return res.stdout if binary else res.stdout.decode("utf-8", "replace")


_cached_dump = None
_MUTATING_PREFIXES = ("input ", "am ", "wm ", "settings put", "settings delete", "cmd locale set",
                      "svc ", "logcat -c", "for i in ")


def shell(cmd: str, timeout: float = 60, binary: bool = False):
    global _cached_dump
    if cmd.startswith(_MUTATING_PREFIXES):
        _cached_dump = None
    return adb("shell", cmd, timeout=timeout, binary=binary)


def save_display_state():
    size_out = shell("wm size")
    density_out = shell("wm density")
    size = None
    for line in size_out.splitlines():
        if "Override size:" in line:
            size = line.split(":", 1)[1].strip()
    density = None
    for line in density_out.splitlines():
        if "Override density:" in line:
            density = line.split(":", 1)[1].strip()
    return size, density


def restore_display_state(size, density):
    if size:
        shell(f"wm size {size}")
    else:
        shell("wm size reset")
    if density:
        shell(f"wm density {density}")
    else:
        shell("wm density reset")


def set_phone():
    shell("wm size 1080x2340")
    shell("wm density 440")
    time.sleep(0.1)


def set_pad():
    shell("wm size 2388x1668")
    shell("wm density 320")
    time.sleep(0.1)


def set_landscape_phone():
    shell("wm size 2340x1080")
    time.sleep(0.1)


def density_scale() -> float:
    out = shell("wm density")
    override = re.search(r"Override density:\s*(\d+)", out)
    if override:
        return int(override.group(1)) / 160.0
    match = re.search(r"Physical density:\s*(\d+)", out)
    density = int(match.group(1)) if match else 440
    return density / 160.0


def uiautomator_dump() -> ET.Element:
    for attempt in range(3):
        try:
            shell("uiautomator dump /sdcard/velox-window.xml", timeout=30)
            raw = adb("exec-out", "cat", "/sdcard/velox-window.xml", timeout=30)
            start = raw.find("<hierarchy")
            if start >= 0:
                root = ET.fromstring(raw[start:])
                global _cached_dump
                _cached_dump = (root, time.monotonic())
                return root
        except Exception:
            if attempt == 2:
                raise
        time.sleep(0.5)
    raise RuntimeError("uiautomator dump failed")


def nodes(root: ET.Element):
    return list(root.iter("node"))


def node_bounds(node: ET.Element):
    m = BOUNDS_RE.fullmatch(node.attrib.get("bounds", ""))
    if not m:
        return None
    return tuple(int(v) for v in m.groups())


def has_text(root: ET.Element, needle: str) -> bool:
    for n in nodes(root):
        if needle in n.attrib.get("text", "") or needle in n.attrib.get("content-desc", ""):
            return True
    return False


def find_text(root: ET.Element, needle: str, exact: bool = False):
    for n in nodes(root):
        t = n.attrib.get("text", "")
        if (t == needle) if exact else (needle in t):
            if n.attrib.get("bounds"):
                return n
    return None


def find_desc(root: ET.Element, needle: str, exact: bool = False):
    for n in nodes(root):
        d = n.attrib.get("content-desc", "")
        if (d == needle) if exact else (needle in d):
            if n.attrib.get("bounds"):
                return n
    return None


def tap(node: ET.Element) -> None:
    b = node_bounds(node)
    if not b:
        raise RuntimeError("node has no bounds")
    x = (b[0] + b[2]) // 2
    y = (b[1] + b[3]) // 2
    shell(f"input tap {x} {y}")


def tap_text(needle: str, exact: bool = False, desc: bool = False) -> None:
    root = None
    if _cached_dump is not None and time.monotonic() - _cached_dump[1] < 2.5:
        root = _cached_dump[0]
    if root is None:
        root = uiautomator_dump()
    node = find_desc(root, needle, exact) if desc else find_text(root, needle, exact)
    if node is None:
        raise AssertionError(f"node not found: {needle!r}\n" + summary(root))
    tap(node)
    time.sleep(0.1)


def wait_for(predicate, timeout: float = 25.0, interval: float = 0.15):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            last = uiautomator_dump()
            if predicate(last):
                return last
        except Exception:
            pass
        time.sleep(interval)
    raise AssertionError("wait_for timed out\n" + summary(last) if last is not None else "wait_for timed out (no dump)")


def bounds_dp(node: ET.Element):
    b = node_bounds(node)
    if not b:
        return None
    scale = density_scale()
    return tuple(v / scale for v in b)


def find_title_node(root: ET.Element, title: str):
    for n in nodes(root):
        desc = n.attrib.get("content-desc", "")
        if desc.endswith("标题图") or desc == title or n.attrib.get("text", "") == title:
            return n
    return None


def clickable_for_text(root: ET.Element, needle: str, exact: bool = False):
    text_node = find_text(root, needle, exact)
    if text_node is None:
        text_node = find_desc(root, needle, exact)
    if text_node is None:
        return None
    b = node_bounds(text_node)
    if not b:
        return None
    cx, cy = (b[0] + b[2]) / 2, (b[1] + b[3]) / 2
    best = None
    best_area = None
    for n in nodes(root):
        if n.attrib.get("clickable") != "true":
            continue
        nb = node_bounds(n)
        if not nb:
            continue
        if nb[0] <= cx <= nb[2] and nb[1] <= cy <= nb[3]:
            area = (nb[2] - nb[0]) * (nb[3] - nb[1])
            if best_area is None or area < best_area:
                best, best_area = n, area
    return best if best is not None else text_node


def rect_overlap(a, b) -> float:
    if a is None or b is None:
        return 0.0
    w = min(a[2], b[2]) - max(a[0], b[0])
    h = min(a[3], b[3]) - max(a[1], b[1])
    return max(0.0, min(w, h))


PROTO_FALLBACK = {
    "detail//phone/dark": {"lg": {"top": 324.0}, "mt": {"top": 428.53}, "spec": {"top": 458.28}, "play": {"top": 496.58}, "acts": {"top": 562.58}},
    "detail//phone/light": {"lg": {"top": 356.0}, "mt": {"top": 460.53}, "spec": {"top": 490.28}, "play": {"top": 528.58}, "acts": {"top": 594.58}},
    "series//phone/dark": {"lg": {"top": 324.0}, "mt": {"top": 394.31}, "spec": None, "play": {"top": 434.06}, "acts": {"top": 500.06}},
    "series//phone/light": {"lg": {"top": 356.0}, "mt": {"top": 426.31}, "spec": None, "play": {"top": 466.06}, "acts": {"top": 532.06}},
    "detail/poster/phone/dark": {"pst": {"x": 108.5, "y": 66.0, "w": 176.0, "h": 264.0}, "lg": {"top": 352.0}},
    "detail/poster/phone/light": {"pst": {"x": 108.5, "y": 66.0, "w": 176.0, "h": 264.0}, "lg": {"top": 352.0}},
    "series/poster/phone/dark": {"pst": {"x": 108.5, "y": 66.0, "w": 176.0, "h": 264.0}, "lg": {"top": 352.0}},
    "series/poster/phone/light": {"pst": {"x": 108.5, "y": 66.0, "w": 176.0, "h": 264.0}, "lg": {"top": 352.0}},
}


def load_prototype_metrics(hashes: list[str]) -> dict:
    result = {h: PROTO_FALLBACK.get(h) for h in hashes}
    script = Path(__file__).with_name("ui-prototype-metrics.mjs")
    node = "node"
    chrome = Path(os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"))
    if not chrome.exists():
        return result
    try:
        proc = subprocess.run([node, str(script), *hashes], capture_output=True, text=True, timeout=180)
        if proc.returncode == 0:
            parsed = json.loads(proc.stdout)
            for h in hashes:
                if parsed.get(h):
                    result[h] = parsed[h]
    except Exception:
        pass
    return result


def layout_metrics_check(proto: dict) -> None:
    states = [
        ("电影 深色", "detail", "default", "dark", "detail//phone/dark", "雾港", "movie"),
        ("电影 浅色", "detail", "default", "light", "detail//phone/light", "雾港", "movie"),
        ("剧集 深色", "series", "default", "dark", "series//phone/dark", "第七个信号", "series"),
        ("剧集 浅色", "series", "default", "light", "series//phone/light", "第七个信号", "series"),
    ]
    for label, screen, scenario, theme, hash_key, title, kind in states:
        set_phone()
        launch(screen, scenario, theme, settle=1.2)
        d = wait_for(lambda x: find_title_node(x, title) is not None and has_text(x, "标为看过"), timeout=10)
        title_node = find_title_node(d, title)
        meta_node = find_text(d, " · ")
        play_node = clickable_for_text(d, "接着放")
        actions_node = find_desc(d, "标为看过", exact=True)
        spec_node = None
        if kind == "movie":
            candidates = [find_text(d, label, exact=True) for label in ("4K", "杜比视界", "全景声", "1080p")]
            candidates = [n for n in candidates if n is not None and bounds_dp(n)]
            if candidates:
                spec_node = min(candidates, key=lambda n: bounds_dp(n)[1])
        expected = proto.get(hash_key) or {}
        actual = {
            "lg": bounds_dp(title_node)[1] if title_node is not None and bounds_dp(title_node) else None,
            "mt": bounds_dp(meta_node)[1] if meta_node is not None and bounds_dp(meta_node) else None,
            "spec": bounds_dp(spec_node)[1] if spec_node is not None and bounds_dp(spec_node) else None,
            "play": bounds_dp(play_node)[1] if play_node is not None and bounds_dp(play_node) else None,
            "acts": bounds_dp(actions_node)[1] if actions_node is not None and bounds_dp(actions_node) else None,
        }
        diffs = {}
        ok = True
        for key in ("lg", "mt", "spec", "play", "acts"):
            if key == "spec" and kind == "series":
                continue
            target = (expected.get(key) or {}).get("top")
            value = actual.get(key)
            if target is None or value is None:
                ok = False
                diffs[key] = "missing"
            else:
                diff = abs(value - target)
                diffs[key] = f"{value:.2f}/{target:.2f} ({diff:.2f})"
                if diff > 2.0:
                    ok = False
        check(f"手机 {label} 标题/年份/规格/播放/动作位置误差<=2dp", ok, f"{diffs}")
        if kind == "movie":
            quality_node = find_desc(d, "选择画质")
            qb = bounds_dp(quality_node) if quality_node is not None else None
            qw = (qb[2] - qb[0]) if qb else 0.0
            qh = (qb[3] - qb[1]) if qb else 0.0
            check(f"手机 {label} 画质触控区>=48dp", qb is not None and qw >= 47.5 and qh >= 47.5,
                  f"w={qw:.1f} h={qh:.1f}")


def layout_200_check() -> None:
    states = [
        ("电影 深色", "detail", "dark", "雾港", "movie"),
        ("电影 浅色", "detail", "light", "雾港", "movie"),
        ("剧集 深色", "series", "dark", "第七个信号", "series"),
        ("剧集 浅色", "series", "light", "第七个信号", "series"),
    ]
    for label, screen, theme, title, kind in states:
        set_phone()
        launch(screen, "default", theme, font_scale=2.0, settle=1.2)
        d = wait_for(lambda x: find_title_node(x, title) is not None and has_text(x, "标为看过"), timeout=10)
        root_bounds = bounds_dp(root_node(d))
        width_dp, height_dp = root_bounds[2], root_bounds[3]
        title_node = find_title_node(d, title)
        meta_node = find_text(d, " · ")
        play_node = clickable_for_text(d, "接着放")
        actions_node = find_desc(d, "标为看过", exact=True)
        blocks = {}
        for name, node in (("title", title_node), ("meta", meta_node), ("play", play_node), ("actions", actions_node)):
            blocks[name] = bounds_dp(node) if node is not None else None
        if kind == "movie":
            spec_nodes = []
            for needle in ("4K", "杜比视界", "全景声", "原画"):
                n = find_text(d, needle, exact=True)
                if n is not None:
                    spec_nodes.append(n)
            rects = [bounds_dp(n) for n in spec_nodes if bounds_dp(n)]
            blocks["spec"] = (min(r[0] for r in rects), min(r[1] for r in rects),
                              max(r[2] for r in rects), max(r[3] for r in rects)) if rects else None
        order = ["title", "meta", "spec", "play", "actions"] if kind == "movie" else ["title", "meta", "play", "actions"]
        missing = [name for name in order if blocks.get(name) is None]
        overlap = []
        for i in range(len(order) - 1):
            a, b = blocks.get(order[i]), blocks.get(order[i + 1])
            if a is None or b is None:
                continue
            if rect_overlap(a, b) > 0.5:
                overlap.append(f"{order[i]}-{order[i + 1]}")
        clipped = []
        for name in order:
            r = blocks.get(name)
            if r is None:
                continue
            if r[0] < -0.5 or r[2] > width_dp + 0.5 or r[1] < -0.5 or r[3] > height_dp + 0.5:
                clipped.append(name)
        check(
            f"200% 字号 {label} 各行不重叠不截断",
            not missing and not overlap and not clipped,
            f"missing={missing} overlap={overlap} clipped={clipped} blocks={blocks}",
        )


def poster_geometry_check(proto: dict) -> None:
    states = [
        ("电影 海报 深色", "detail", "poster", "dark", "detail/poster/phone/dark"),
        ("电影 海报 浅色", "detail", "poster", "light", "detail/poster/phone/light"),
        ("剧集 海报 深色", "series", "poster", "dark", "series/poster/phone/dark"),
        ("剧集 海报 浅色", "series", "poster", "light", "series/poster/phone/light"),
    ]
    for label, screen, scenario, theme, hash_key in states:
        set_phone()
        launch(screen, scenario, theme, settle=1.2)
        d = wait_for(lambda x: find_desc(x, "海报", exact=True) is not None, timeout=20)
        poster = find_desc(d, "海报", exact=True)
        b = bounds_dp(poster)
        root_bounds = bounds_dp(root_node(d))
        target = (proto.get(hash_key) or {}).get("pst")
        ok = b is not None and target is not None
        detail = ""
        if ok:
            dx = abs(b[0] - target["x"])
            dy = abs(b[1] - target["y"])
            dw = abs((b[2] - b[0]) - target["w"])
            dh = abs((b[3] - b[1]) - target["h"])
            center_err = abs((b[0] + b[2]) / 2 - root_bounds[2] / 2)
            ok = max(dx, dy, dw, dh, center_err) <= 2.0
            detail = f"x={b[0]:.1f} y={b[1]:.1f} w={b[2]-b[0]:.1f} h={b[3]-b[1]:.1f} centerErr={center_err:.1f}"
        check(f"手机 {label} 176x264 居中 y≈66", ok, detail)


def is_cjk_char(ch: str) -> bool:
    code = ord(ch)
    return (0x2E80 <= code <= 0x9FFF or 0xF900 <= code <= 0xFAFF
            or 0x3040 <= code <= 0x30FF or 0xAC00 <= code <= 0xD7AF)


def title_font_dp(text: str) -> int:
    units = sum(1.0 if is_cjk_char(ch) else 0.55 for ch in text)
    count = math.ceil(units)
    if count <= 2:
        return 85
    if count <= 4:
        return 64
    if count == 5:
        return 55
    if count <= 10:
        return 47
    return 36


def set_device(device: str) -> None:
    if device == "phone":
        set_phone()
    elif device == "pad":
        set_pad()
    else:
        shell("wm size 1668x2388")
        shell("wm density 320")
        time.sleep(0.1)


def ink_rows_in_bounds(png, bounds, threshold: int = 330):
    width, height, bpp, rows = png
    x1, y1, x2, y2 = bounds
    x1 = max(0, x1); y1 = max(0, y1); x2 = min(width, x2); y2 = min(height, y2)
    ink = []
    for y in range(y1, y2):
        row = rows[y]
        for x in range(x1, x2):
            i = x * bpp
            if row[i] + row[i + 1] + row[i + 2] > threshold:
                ink.append((x, y))
    return ink


def title_pixel_check() -> None:
    set_phone()
    bases = {
        "zh": "雾港长夜信号灯下守望者海边来信",
        "en": "jHarborFogNight",
    }
    scale = density_scale()
    for lang, base in bases.items():
        for length in range(1, 13):
            title = base[:length]
            launch("detail", f"title_{lang}_{length}", "dark", settle=0.9)
            root = wait_for(lambda x, t=title: find_desc(x, t, exact=True) is not None, timeout=15)
            node = find_desc(root, title, exact=True)
            b = node_bounds(node)
            png = screenshot_png()
            ink = ink_rows_in_bounds(png, b)
            width, height, bpp, rows = png
            ok = bool(ink)
            detail = ""
            if ok:
                ys = [p[1] for p in ink]
                ink_h = max(ys) - min(ys) + 1
                need = 0.8 * title_font_dp(title) * scale
                bottom_ink = 0
                for y in range(max(b[1], b[3] - 2), min(height, b[3])):
                    row = rows[y]
                    for x in range(max(0, b[0]), min(width, b[2])):
                        i = x * bpp
                        if row[i] + row[i + 1] + row[i + 2] > 330:
                            bottom_ink += 1
                ok = ink_h >= need and bottom_ink == 0
                detail = f"ink={ink_h / scale:.2f}dp need>={need / scale:.2f}dp bottomInk={bottom_ink}"
            check(f"片名像素 {lang} {length} 字完整且底部无笔画", ok, detail)


def spec_baseline_check() -> None:
    set_phone()
    scale = density_scale()
    labels = ["4K", "杜比视界", "全景声", "原画"]
    for font in (1.0, 1.3, 2.0):
        launch("detail", "noart", "dark", font_scale=font, settle=1.1)
        root = wait_for(lambda x: all(has_text(x, label) for label in labels), timeout=10)
        png = screenshot_png()
        centers = {}
        label_ys = []
        for label in labels:
            if label == "原画":
                continue
            node = find_text(root, label, exact=True)
            if node is not None:
                label_ys.extend(p[1] for p in ink_rows_in_bounds(png, node_bounds(node)))
        y_lo = min(label_ys) - int(6 * scale) if label_ys else 0
        y_hi = max(label_ys) + int(6 * scale) if label_ys else 10**9
        for label in labels:
            node = find_text(root, label, exact=True)
            if node is None and label == "原画":
                node = find_desc(root, "选择画质")
            if node is None:
                centers[label] = None
                continue
            bounds = node_bounds(node)
            ink = ink_rows_in_bounds(png, bounds)
            if label == "原画":
                ink = [(x, y) for (x, y) in ink if y_lo <= y <= y_hi]
            if label == "原画" and ink and node.attrib.get("content-desc"):
                by_x = {}
                for x, y in ink:
                    by_x.setdefault(x, []).append(y)
                xs = sorted(by_x)
                gap_px = 5.0 * scale
                clusters = []
                start = prev = xs[0]
                for x in xs[1:]:
                    if x - prev > gap_px:
                        clusters.append((start, prev))
                        start = x
                    prev = x
                clusters.append((start, prev))
                a, b = clusters[0]
                ys = [y for (x, y) in ink if a <= x <= b]
                ink = [(a, y) for y in ys] if ys else ink
            if ink:
                ys = [p[1] for p in ink]
                centers[label] = ((min(ys) + max(ys)) / 2.0) / scale
            else:
                centers[label] = None
        vals = list(centers.values())
        ok = all(v is not None for v in vals)
        spread = (max(vals) - min(vals)) if ok else 999.0
        ok = ok and spread <= 1.0
        check(f"规格行文字基线一致 <=1dp ({int(font*100)}%)", ok,
              f"spread={spread:.2f}dp centers={ {k: (round(v, 2) if v is not None else None) for k, v in centers.items()} }")


def tablet_poster_checks() -> None:
    scale = density_scale()
    for device in ("pad", "port"):
        set_device(device)
        scale = density_scale()
        for screen in ("detail", "series"):
            for theme in ("dark", "light"):
                launch(screen, "poster", theme, settle=1.2)
                root = wait_for(lambda x: find_desc(x, "海报", exact=True) is not None
                                and find_desc(x, "返回", exact=True) is not None, timeout=10)
                poster = bounds_dp(find_desc(root, "海报", exact=True))
                back = bounds_dp(find_desc(root, "返回", exact=True))
                gap = poster[1] - back[3]
                check(f"平板 {device} {screen}/{theme} 海报在返回键下 >=16dp", gap >= 15.9, f"gap={gap:.2f}dp")

    set_pad()
    # Landscape poster-only right card must align with the left column bottom like backdrop pages;
    # only the no-artwork page starts at the top.
    launch("detail", "default", "dark", settle=1.2)
    root = wait_for(lambda x: find_desc(x, "版本卡片", exact=True) is not None, timeout=10)
    default_card = bounds_dp(find_desc(root, "版本卡片", exact=True))
    launch("detail", "poster", "dark", settle=1.2)
    root = wait_for(lambda x: find_desc(x, "版本卡片", exact=True) is not None
                    and find_desc(x, "海报", exact=True) is not None, timeout=10)
    poster_card = bounds_dp(find_desc(root, "版本卡片", exact=True))
    synopsis = find_text(root, "干涸三十年")
    synopsis_bottom = bounds_dp(synopsis)[3] if synopsis is not None and bounds_dp(synopsis) else None
    launch("detail", "noart", "dark", settle=1.2)
    root = wait_for(lambda x: find_desc(x, "版本卡片", exact=True) is not None, timeout=10)
    noart_card = bounds_dp(find_desc(root, "版本卡片", exact=True))
    ok = abs(poster_card[3] - default_card[3]) <= 2.0
    detail = f"poster_bottom={poster_card[3]:.1f} default_bottom={default_card[3]:.1f}"
    if synopsis_bottom is not None:
        ok = ok and abs(poster_card[3] - synopsis_bottom) <= 2.0
        detail += f" synopsis_bottom={synopsis_bottom:.1f}"
    check("平板横屏只有海报时右卡片与左栏底边对齐", ok, detail)
    check("平板横屏没有图时右卡片从顶上开始排", noart_card[1] <= 130.0 and poster_card[1] > 250.0,
          f"noart_top={noart_card[1]:.1f} poster_top={poster_card[1]:.1f}")


def tablet_title_200_check() -> None:
    for device in ("pad", "port"):
        set_device(device)
        scale = density_scale()
        for screen in ("detail", "series"):
            heights = {}
            for font in (1.0, 2.0):
                launch(screen, "default", "dark", font_scale=font, settle=1.2)
                title = "雾港" if screen == "detail" else "第七个信号"
                root = wait_for(lambda x: find_title_node(x, title) is not None, timeout=10)
                node = find_title_node(root, title)
                b = bounds_dp(node)
                heights[font] = b[3] - b[1]
            check(f"平板 {device} {screen} 200% 片名不小于 100%",
                  heights[2.0] >= heights[1.0] - 0.5,
                  f"100%={heights[1.0]:.1f}dp 200%={heights[2.0]:.1f}dp")


def version_row_pixel_checks() -> None:
    set_phone()
    scale = density_scale()
    for theme in ("dark", "light"):
        launch("detail", "default", theme, settle=1.2)
        wait_for(lambda x: has_text(x, "标为看过"), timeout=15)
        shell("input swipe 20 1900 20 700 420")
        time.sleep(0.2)
        try:
            root = wait_for(lambda x: any(n.attrib.get("checkable") == "true" and n.attrib.get("checked") == "true"
                                          for n in nodes(x)), timeout=8)
        except AssertionError:
            shell("input swipe 20 1800 20 900 420")
            time.sleep(0.2)
            root = wait_for(lambda x: any(n.attrib.get("checkable") == "true" and n.attrib.get("checked") == "true"
                                          for n in nodes(x)), timeout=15)
        row = next(n for n in nodes(root) if n.attrib.get("checkable") == "true" and n.attrib.get("checked") == "true")
        rb = node_bounds(row)
        png = screenshot_png()
        width, height, bpp, rows = png
        # Solid phone card color, no selected row highlight.
        expected = (22, 22, 25) if theme == "dark" else (255, 255, 255)
        sx = min(width - 1, rb[2] - int(8 * scale))
        sy = (rb[1] + rb[3]) // 2
        rgb = pixel_rgb(rows, bpp, sx, sy)
        color_err = max(abs(rgb[i] - expected[i]) for i in range(3))
        check(f"手机版本卡片{theme}为原型实色且选中行无灰底", color_err <= 4,
              f"rgb={rgb} expected={expected}")
        # Thick ring: outer diameter 20dp, ring width 6dp.
        expected_ring = (255, 217, 160) if theme == "dark" else (221, 146, 38)
        cx = rb[0] + int(26 * scale)
        cy = (rb[1] + rb[3]) // 2
        colored_radii = []
        for radius_dp in [i / 4.0 for i in range(0, 49)]:
            x = cx + int(radius_dp * scale)
            if x >= width:
                continue
            r, g, b = pixel_rgb(rows, bpp, x, cy)
            dist = max(abs(r - expected_ring[0]), abs(g - expected_ring[1]), abs(b - expected_ring[2]))
            if dist <= 90:
                colored_radii.append(radius_dp)
        outer = max(colored_radii) if colored_radii else 0.0
        inner = min(colored_radii) if colored_radii else 999.0
        thickness = outer - inner + 0.25
        ok = 9.0 <= outer <= 11.0 and 3.0 <= inner <= 5.0 and 5.0 <= thickness <= 7.0
        check(f"手机版本选中圆圈外径20/环宽6 ({theme})", ok,
              f"inner={inner:.2f}dp outer={outer:.2f}dp thickness={thickness:.2f}dp")


def offline_cloud_pixel_check() -> None:
    set_phone()
    launch("detail", "voff", "dark", settle=1.2)
    wait_for(lambda x: has_text(x, "从 1:12:40 接着放"), timeout=10)
    shell("input swipe 20 1900 20 800 420")
    time.sleep(0.2)
    root = wait_for(lambda x: has_text(x, "62.4 GB，老家 WebDAV，离线"), timeout=10)
    row = None
    for n in nodes(root):
        if n.attrib.get("checkable") == "true" and n.attrib.get("checked") != "true":
            b = node_bounds(n)
            if b and b[1] < b[3] and has_text(root, "4K 杜比视界"):
                row = n
                break
    ok = False
    detail = "row/icon not found"
    if row is not None:
        rb = node_bounds(row)
        png = screenshot_png()
        width, height, bpp, rows = png
        scale = density_scale()
        cx = rb[0] + int(26 * scale)
        cy = (rb[1] + rb[3]) // 2
        samples = [pixel_rgb(rows, bpp, cx + dx, cy + dy) for dx in range(-2, 3) for dy in range(-2, 3)]
        avg = tuple(sum(c[i] for c in samples) / len(samples) for i in range(3))
        ok = max(avg) < 110
        detail = f"icon center rgb={tuple(round(v, 1) for v in avg)}"
    check("离线云图标为线条样式（中心透出卡片底色）", ok, detail)


def root_node(root: ET.Element) -> ET.Element:
    for n in nodes(root):
        b = node_bounds(n)
        if b and b[2] > b[0] and b[3] > b[1]:
            return n
    return root


def summary(root: ET.Element | None) -> str:
    if root is None:
        return "<no dump>"
    items = []
    for n in nodes(root):
        t = n.attrib.get("text", "")
        d = n.attrib.get("content-desc", "")
        if t or d:
            items.append(f"{t!r}/{d!r}@{n.attrib.get('bounds')}")
    return " | ".join(items[:40])


def launch(screen: str, scenario: str = "default", theme: str = "dark", open_extra: str | None = None,
           font_scale: float | None = None, settle: float = 1.0) -> None:
    cmd = [
        "am", "start", "--activity-clear-top", "-W", "-n", ACT,
        "--es", "screen", screen, "--es", "scenario", scenario, "--es", "theme", theme,
    ]
    if open_extra:
        cmd += ["--es", "open", open_extra]
    if font_scale is not None:
        cmd += ["--ef", "fontScale", str(font_scale)]
    shell(" ".join(cmd), timeout=60)
    time.sleep(min(settle, 0.1))


def current_focus_is_app() -> bool:
    out = shell("dumpsys activity activities | grep -E 'mResumedActivity|topResumedActivity'")
    return f"{PKG}/.MainActivity" in out


def swipe_up(duration_ms: int = 400) -> None:
    shell(f"input swipe 540 1900 540 400 {duration_ms}")
    time.sleep(0.1)


def current_version_selected(root: ET.Element, text_fragment: str) -> bool:
    # Selected Compose rows surface as checked/selected on an ancestor node.
    selected_bounds = []
    for n in nodes(root):
        if n.attrib.get("selected") == "true" or n.attrib.get("checked") == "true":
            b = node_bounds(n)
            if b:
                selected_bounds.append(b)
    if not selected_bounds:
        return False
    for target in nodes(root):
        if text_fragment not in target.attrib.get("text", ""):
            continue
        tb = node_bounds(target)
        if not tb:
            continue
        for b in selected_bounds:
            if b[0] <= tb[0] and b[1] <= tb[1] and b[2] >= tb[2] and b[3] >= tb[3]:
                return True
    return False


# ------------------------------- PNG decoding -------------------------------

LINEAR = []
for _i in range(256):
    _c = _i / 255.0
    LINEAR.append(_c / 12.92 if _c <= 0.04045 else ((_c + 0.055) / 1.055) ** 2.4)


def decode_png(data: bytes):
    if sys.platform == "darwin" and os.path.exists("/usr/bin/sips"):
        fast = _decode_png_sips(data)
        if fast is not None:
            return fast
    return _decode_png_python(data)


def _decode_png_sips(data: bytes):
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        return None
    src = dst = None
    try:
        with tempfile.NamedTemporaryFile(suffix=".png", delete=False) as f:
            f.write(data)
            src = f.name
        dst = src[:-4] + ".bmp"
        res = subprocess.run(["/usr/bin/sips", "-s", "format", "bmp", src, "--out", dst],
                             capture_output=True, timeout=20)
        if res.returncode != 0:
            return None
        blob = Path(dst).read_bytes()
    except Exception:
        return None
    finally:
        for name in (src, dst):
            if name:
                try:
                    os.unlink(name)
                except OSError:
                    pass
    if len(blob) < 54 or blob[:2] != b"BM":
        return None
    offset = struct.unpack_from("<I", blob, 10)[0]
    width, height = struct.unpack_from("<ii", blob, 18)
    bits = struct.unpack_from("<H", blob, 28)[0]
    if width <= 0 or height == 0 or bits not in (24, 32):
        return None
    channels = bits // 8
    stride = ((width * channels + 3) // 4) * 4
    rows = []
    top_down = height < 0
    h = abs(height)
    if offset + stride * h > len(blob):
        return None
    for y in range(h):
        src_y = y if top_down else h - 1 - y
        i = offset + src_y * stride
        raw = blob[i:i + width * channels]
        row = bytearray(width * 3)
        row[0::3] = raw[2::channels]
        row[1::3] = raw[1::channels]
        row[2::3] = raw[0::channels]
        rows.append(row)
    return width, h, 3, rows


def _decode_png_python(data: bytes):
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG")
    pos = 8
    width = height = bit = ctype = None
    idat = bytearray()
    while pos < len(data):
        length, kind = struct.unpack(">I4s", data[pos:pos + 8])
        chunk = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height, bit, ctype, comp, filt, interlace = struct.unpack(">IIBBBBB", chunk)
            if bit != 8 or interlace != 0 or ctype not in (2, 6):
                raise ValueError(f"unsupported PNG format bit={bit} ctype={ctype} interlace={interlace}")
        elif kind == b"IDAT":
            idat += chunk
        elif kind == b"IEND":
            break
    bpp = 3 if ctype == 2 else 4
    stride = width * bpp
    raw = zlib.decompress(bytes(idat))
    rows = []
    prev = bytearray(stride)
    idx = 0
    for _ in range(height):
        f = raw[idx]
        idx += 1
        line = bytearray(raw[idx:idx + stride])
        idx += stride
        if f == 1:
            for i in range(bpp, stride):
                line[i] = (line[i] + line[i - bpp]) & 255
        elif f == 2:
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 255
        elif f == 3:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + ((a + prev[i]) >> 1)) & 255
        elif f == 4:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                line[i] = (line[i] + pr) & 255
        elif f != 0:
            raise ValueError(f"unsupported PNG filter {f}")
        rows.append(line)
        prev = line
    return width, height, bpp, rows


def screenshot_png() -> tuple[int, int, int, list[bytearray]]:
    data = adb("exec-out", "screencap", "-p", timeout=40, binary=True)
    return decode_png(data)


def pixel_lum(rows, bpp, x, y):
    row = rows[y]
    i = x * bpp
    return 0.2126 * LINEAR[row[i]] + 0.7152 * LINEAR[row[i + 1]] + 0.0722 * LINEAR[row[i + 2]]


def pixel_rgb(rows, bpp, x, y):
    row = rows[y]
    i = x * bpp
    return row[i], row[i + 1], row[i + 2]


def check_contrast_scene(name: str, title: str, dump: ET.Element, png) -> None:
    width, height, bpp, rows = png
    scale = density_scale()
    worst_body = (99.0, "")
    worst_large = (99.0, "")
    checked = 0
    seen_bounds = set()
    for n in nodes(dump):
        text = n.attrib.get("text", "")
        desc = n.attrib.get("content-desc", "")
        if not text and not desc:
            continue
        b = node_bounds(n)
        if not b:
            continue
        x1, y1, x2, y2 = b
        x1 = max(0, x1); y1 = max(0, y1); x2 = min(width, x2); y2 = min(height, y2)
        if x2 - x1 < 8 or y2 - y1 < 8:
            continue
        key = (x1, y1, x2, y2, text[:12], desc[:12])
        if key in seen_bounds:
            continue
        seen_bounds.add(key)
        # Skip nodes that are mostly clipped off screen.
        if (b[2] - b[0]) <= 0 or (b[3] - b[1]) <= 0:
            continue
        samples = []
        step_y = max(1, (y2 - y1) // 90)
        step_x = max(1, (x2 - x1) // 180)
        for y in range(y1, y2, step_y):
            for x in range(x1, x2, step_x):
                r, g, b = pixel_rgb(rows, bpp, x, y)
                samples.append((r, g, b))
        if len(samples) < 12:
            continue
        buckets = Counter((r >> 3, g >> 3, b >> 3) for r, g, b in samples)
        bg_bucket = buckets.most_common(1)[0][0]
        bg_pixels = [p for p in samples if (p[0] >> 3, p[1] >> 3, p[2] >> 3) == bg_bucket]
        bg_r = sum(p[0] for p in bg_pixels) / len(bg_pixels)
        bg_g = sum(p[1] for p in bg_pixels) / len(bg_pixels)
        bg_b = sum(p[2] for p in bg_pixels) / len(bg_pixels)
        def dist(p):
            return (p[0] - bg_r) ** 2 + (p[1] - bg_g) ** 2 + (p[2] - bg_b) ** 2
        ordered = sorted(samples, key=dist, reverse=True)
        take = max(4, len(ordered) // 100)
        fg = ordered[:take]
        fg_r = sum(p[0] for p in fg) / len(fg)
        fg_g = sum(p[1] for p in fg) / len(fg)
        fg_b = sum(p[2] for p in fg) / len(fg)
        lo = 0.2126 * LINEAR[int(bg_r)] + 0.7152 * LINEAR[int(bg_g)] + 0.0722 * LINEAR[int(bg_b)]
        hi = 0.2126 * LINEAR[int(fg_r)] + 0.7152 * LINEAR[int(fg_g)] + 0.0722 * LINEAR[int(fg_b)]
        if hi < lo:
            lo, hi = hi, lo
        contrast = (hi + 0.05) / (lo + 0.05)
        large = (text == title) or (not text and bool(desc))
        checked += 1
        if large:
            if contrast < worst_large[0]:
                worst_large = (contrast, f"{text!r}/{desc!r}")
        else:
            if contrast < worst_body[0]:
                worst_body = (contrast, f"{text[:20]!r}")
    check(f"{name} 正文对比度 >= 4.5:1 ({checked} nodes, worst {worst_body[0]:.2f} {worst_body[1]})",
          worst_body[0] >= 4.5, f"worst={worst_body}")
    check(f"{name} 大标题/图标对比度 >= 3:1 (worst {worst_large[0]:.2f} {worst_large[1]})",
          worst_large[0] >= 3.0, f"worst={worst_large}")


def check_status_uniform(name: str, png) -> None:
    width, height, bpp, rows = png
    # Status bar middle band, away from clock and system icons.
    x1 = int(width * 0.38)
    x2 = int(width * 0.62)
    y1 = 8
    y2 = 52
    rs, gs, bs = [], [], []
    for y in range(y1, y2, 2):
        for x in range(x1, x2, 2):
            r, g, b = pixel_rgb(rows, bpp, x, y)
            rs.append(r); gs.append(g); bs.append(b)
    spread = max(max(rs) - min(rs), max(gs) - min(gs), max(bs) - min(bs))
    check(f"{name} 状态栏中间颜色均匀 (spread={spread})", spread <= 6, f"spread={spread}")


def assert_focus_alive(app_name: str) -> None:
    check(f"{app_name} 仍在页面", current_focus_is_app(), shell("dumpsys activity activities | grep -E 'mResumedActivity|topResumedActivity'"))


def main() -> int:
    original_size, original_density = save_display_state()
    original_always_finish = shell("settings get global always_finish_activities").strip()
    original_app_locales = ""
    try:
        original_app_locales = shell(f"cmd locale get-app-locales {PKG}").strip()
    except Exception:
        pass
    try:
        shell(f"cmd locale set-app-locales {PKG} --user 0 --locales zh-CN", timeout=20)
    except Exception:
        pass
    shell("logcat -c")
    try:
        shell("svc power stayon true")
    except Exception:
        pass
    try:
        proto_hashes = [
            "detail//phone/dark", "detail//phone/light",
            "series//phone/dark", "series//phone/light",
            "detail/poster/phone/dark", "detail/poster/phone/light",
            "series/poster/phone/dark", "series/poster/phone/light",
        ]
        proto = load_prototype_metrics(proto_hashes)
        check("原型行位置与海报数据可用", all(proto.get(h) for h in proto_hashes))
        layout_metrics_check(proto)
        layout_200_check()
        poster_geometry_check(proto)
        title_pixel_check()
        spec_baseline_check()
        tablet_poster_checks()
        tablet_title_200_check()
        version_row_pixel_checks()
        offline_cloud_pixel_check()

        # ---------------- 1. Version switching and offline version ----------------
        set_pad()
        launch("detail", "default", "dark")
        d = wait_for(lambda d: has_text(d, "从 1:12:40 接着放") and has_text(d, "fog-2160p.mkv"))
        check("版本切换前显示 4K 规格与文件名", has_text(d, "4K 杜比视界") and has_text(d, "fog-2160p.mkv") and has_text(d, "62.4 GB，书房 Jellyfin"))
        tap_text("1080p")
        d = wait_for(lambda x: has_text(x, "从 20:00 接着放") and has_text(x, "fog-1080p.mkv"))
        check("切换版本后规格变为 1080p / 5.1", has_text(d, "5.1") and has_text(d, "1080p"))
        check("切换版本后续播时间变为 20:00", has_text(d, "从 20:00 接着放"))
        check("切换版本后文件名变为 fog-1080p.mkv", has_text(d, "fog-1080p.mkv") and not has_text(d, "fog-2160p.mkv"))
        check("切换版本后音轨跟着变为 5.1", has_text(d, "国语 5.1") and not has_text(d, "国语 全景声 7.1"))

        launch("detail", "mixedOffline", "dark")
        d = wait_for(lambda x: has_text(x, "从 1:12:40 接着放") and has_text(x, "1080p"))
        check(
            "离线版本自动换到可播放最高画质并保留进度",
            has_text(d, "5.1") and has_text(d, "62.4 GB，老家 WebDAV，离线")
                and has_text(d, "fog-1080p.mkv") and not has_text(d, "fog-2160p.mkv"),
        )
        hint_seen = False
        for _attempt in range(2):
            node = find_text(d, "4K 杜比视界", exact=True)
            if node is None:
                break
            tap(node)
            time.sleep(0.2)
            try:
                d = wait_for(lambda x: has_text(x, "离线，暂时放不了"), timeout=12)
                hint_seen = True
                break
            except AssertionError:
                d = uiautomator_dump()
        check(
            "点击离线版本提示放不了且不切换",
            hint_seen and has_text(d, "从 1:12:40 接着放")
                and has_text(d, "1080p") and has_text(d, "fog-1080p.mkv"),
        )

        # ---------------- 1b. Phone voff / off / series off ----------------
        set_phone()
        launch("detail", "voff", "dark")
        d = wait_for(lambda x: has_text(x, "从 1:12:40 接着放") and has_text(x, "1080p"))
        check("手机 voff 自动换到 1080p / 5.1 且进度不变", has_text(d, "5.1"))
        check("手机 voff 显示普通原画文字且没有画质入口", has_text(d, "原画") and find_desc(d, "选择画质") is None)
        swipe_up()
        d = wait_for(lambda x: has_text(x, "62.4 GB，老家 WebDAV，离线"))
        check("手机 voff 版本行写来源离线", has_text(d, "4K 杜比视界") and has_text(d, "1080p"))
        tap_text("4K 杜比视界", exact=True)
        d = wait_for(lambda x: has_text(x, "离线，暂时放不了"), timeout=15)
        check("手机 voff 点离线版本只提示不切换", has_text(d, "离线，暂时放不了") and has_text(d, "从 1:12:40 接着放"))
        shell("input swipe 20 2000 20 500 400")
        d = wait_for(lambda x: has_text(x, "国语 5.1"), timeout=8)
        check("手机 voff 音轨跟随 1080p", has_text(d, "国语 5.1") and not has_text(d, "国语 全景声 7.1"))

        launch("detail", "off", "dark")
        d = wait_for(lambda x: has_text(x, "重新连接") and has_text(x, "标为看过"))
        movie_off_notice = "老家 WebDAV 离线，上次连上是 12 月 26 日。看到 1:12:40，连上就能接着放。"
        check("电影整片离线显示重新连接与说明并收起从头放", has_text(d, movie_off_notice) and not has_text(d, "从头放"))
        check("电影整片离线规格仍显示普通原画", has_text(d, "原画") and find_desc(d, "选择画质") is None)
        tap_text("标为看过", exact=True)
        d = wait_for(lambda x: find_desc(x, "标为没看过") is not None, timeout=6)
        check("电影整片离线时标为看过照常可用", find_desc(d, "标为没看过") is not None and has_text(d, "重新连接"))

        launch("series", "seriesOff", "dark")
        d = wait_for(lambda x: has_text(x, "重新连接") and has_text(x, "标为看过"))
        series_off_notice = "老家 WebDAV 离线，上次连上是 12 月 26 日。看到第 4 集，连上就能接着放。"
        check("剧集离线显示重新连接与说明", has_text(d, series_off_notice))
        tap_text("1. 静默", exact=True)
        d = wait_for(lambda x: has_text(x, "离线，暂时放不了"), timeout=15)
        check("剧集离线点一集只提示且留在本页", has_text(d, "离线，暂时放不了") and current_focus_is_app() and has_text(d, "第 1 季"))
        tap_text("标为看过", exact=True)
        d = wait_for(lambda x: find_desc(x, "标为没看过") is not None, timeout=6)
        check("剧集离线时标为看过照常可用", find_desc(d, "标为没看过") is not None and has_text(d, "重新连接"))

        # ---------------- 2. Quality menu ----------------
        set_phone()
        launch("detail", "default", "dark")
        d = wait_for(lambda x: find_desc(x, "选择画质") is not None and has_text(x, "从 1:12:40 接着放"))
        outer = find_desc(d, "选择画质")
        tap(outer)
        d = wait_for(lambda x: has_text(x, "由 书房 Jellyfin 转码") and has_text(x, "480p"))
        tap_text("720p", exact=True)
        d = wait_for(lambda x: find_desc(x, "720p 选择画质") is not None)
        check("画质选中后菜单关闭并显示 720p", not has_text(d, "由 书房 Jellyfin 转码") and has_text(d, "720p"))
        tap(find_desc(d, "选择画质"))
        wait_for(lambda x: has_text(x, "由 书房 Jellyfin 转码"))
        shell("input tap 40 1000")
        d = wait_for(lambda x: not has_text(x, "由 书房 Jellyfin 转码"))
        check("画质菜单点外面关闭", not has_text(d, "由 书房 Jellyfin 转码"))
        tap(find_desc(d, "选择画质"))
        wait_for(lambda x: has_text(x, "由 书房 Jellyfin 转码"))
        shell("input keyevent 4")
        d = wait_for(lambda x: not has_text(x, "由 书房 Jellyfin 转码"))
        check("按返回键只关闭画质菜单不退出页面", current_focus_is_app() and has_text(d, "版本"))
        launch("detail", "singleVersion", "dark")
        d = wait_for(lambda x: has_text(x, "从 20:00 接着放") or has_text(x, "20:00"))
        check("单档画质没有画质入口但仍显示普通原画文字", find_desc(d, "选择画质") is None and has_text(d, "原画"))
        play_node = find_text(d, "从 20:00 接着放")
        if play_node is not None:
            b = node_bounds(play_node)
            x = (b[0] + b[2]) // 2; y = (b[1] + b[3]) // 2
            shell(f"input swipe {x} {y} {x} {y} 900")
            time.sleep(0.2)
            d2 = uiautomator_dump()
            check("单档画质长按播放键不弹画质菜单", not has_text(d2, "由 书房 Jellyfin 转码") and not has_text(d2, "画质"))

        # Season segments: 300dp wide, 44dp high on phone and tablet.
        set_phone()
        launch("series", "default", "dark", settle=1.1)
        d = wait_for(lambda x: find_desc(x, "季分段", exact=True) is not None, timeout=10)
        sb = bounds_dp(find_desc(d, "季分段", exact=True))
        check("手机 2 季分段条 300x44dp", abs((sb[2] - sb[0]) - 300.0) <= 1.0 and abs((sb[3] - sb[1]) - 44.0) <= 1.0,
              f"w={sb[2]-sb[0]:.1f} h={sb[3]-sb[1]:.1f}")
        set_pad()
        launch("series", "default", "dark", settle=1.1)
        d = wait_for(lambda x: find_desc(x, "季分段", exact=True) is not None, timeout=10)
        sb = bounds_dp(find_desc(d, "季分段", exact=True))
        check("平板 2 季分段条 300x44dp", abs((sb[2] - sb[0]) - 300.0) <= 1.0 and abs((sb[3] - sb[1]) - 44.0) <= 1.0,
              f"w={sb[2]-sb[0]:.1f} h={sb[3]-sb[1]:.1f}")
        set_phone()

        # ---------------- 3. Mark watched success / failure ----------------
        launch("detail", "default", "dark")
        wait_for(lambda x: find_desc(x, "标为看过") is not None)
        tap_text("标为看过", exact=True)
        d = wait_for(lambda x: find_desc(x, "标为没看过") is not None and has_text(x, "重看"))
        check("标为看过切换为标为没看过/重看", has_text(d, "重看") and not has_text(d, "从头放"))
        tap_text("标为没看过", exact=True)
        d = wait_for(lambda x: find_desc(x, "标为看过") is not None and not has_text(x, "重看"))
        check("标为没看过恢复为标为看过", find_desc(d, "标为看过") is not None)

        launch("detail", "markFail", "dark")
        wait_for(lambda x: find_desc(x, "标为看过") is not None)
        tap_text("标为看过", exact=True)
        d = wait_for(lambda x: has_text(x, "保存失败，请重试"), timeout=12)
        check("保存失败给出提示并恢复原状", has_text(d, "保存失败，请重试") and find_desc(d, "标为看过") is not None and not has_text(d, "重看"))

        launch("series", "default", "dark")
        wait_for(lambda x: find_desc(x, "标为看过") is not None and has_text(x, "接着放第 4 集"))
        tap_text("标为看过", exact=True)
        d = wait_for(lambda x: find_desc(x, "标为没看过") is not None and has_text(x, "重看第 1 集"))
        check("剧集标为看过变为重看第 1 集", has_text(d, "重看第 1 集"))
        tap_text("标为没看过", exact=True)
        d = wait_for(lambda x: find_desc(x, "标为看过") is not None and has_text(x, "播放第 1 集"))
        check("剧集取消看过变为播放第 1 集", has_text(d, "播放第 1 集"))

        # ---------------- 4. More menu and file info ----------------
        launch("detail", "default", "dark")
        wait_for(lambda x: find_desc(x, "更多") is not None)
        tap_text("更多", exact=True, desc=True)
        d = wait_for(lambda x: has_text(x, "文件信息"))
        check("更多菜单只显示已实现项", has_text(d, "文件信息") and not has_text(d, "改匹配") and not has_text(d, "在文件源里显示"))
        tap_text("文件信息", exact=True)
        d = wait_for(lambda x: has_text(x, "fog-2160p.mkv") and has_text(x, "位置"))
        info_ok = all(has_text(d, s) for s in [
            "fog-2160p.mkv", "书房 Jellyfin / movies", "62.4 GB", "1 小时 58 分",
            "4K · HEVC · 杜比视界", "Dolby Atmos · 全景声",
        ])
        check("文件信息内容正确", info_ok, summary(d))

        # ---------------- 5. State survives rotation and activity recreation ----------------
        # Detail version selection
        launch("detail", "default", "dark")
        wait_for(lambda x: has_text(x, "从 1:12:40 接着放"))
        swipe_up()
        tap_text("1080p")
        d = wait_for(lambda x: has_text(x, "从 20:00 接着放"))
        check("手机上选中第二个版本", has_text(d, "从 20:00 接着放"))
        set_landscape_phone()
        d = wait_for(lambda x: has_text(x, "从 20:00 接着放"))
        check("旋转到平板横屏后版本选择保留", has_text(d, "从 20:00 接着放") and current_version_selected(d, "1080p"))
        set_phone()
        d = wait_for(lambda x: has_text(x, "从 20:00 接着放"))
        check("旋转回手机后版本选择保留", has_text(d, "从 20:00 接着放") and current_version_selected(d, "1080p"))

        # Quality selection survives rotation
        launch("detail", "default", "dark")
        d = wait_for(lambda x: find_desc(x, "选择画质") is not None)
        tap(find_desc(d, "选择画质"))
        wait_for(lambda x: has_text(x, "480p"))
        tap_text("720p", exact=True)
        wait_for(lambda x: find_desc(x, "720p 选择画质") is not None)
        set_landscape_phone()
        set_phone()
        d = wait_for(lambda x: find_desc(x, "720p 选择画质") is not None)
        check("旋转后画质选择保留", find_desc(d, "720p 选择画质") is not None)

        # Series season selection
        launch("series", "default", "dark")
        wait_for(lambda x: has_text(x, "接着放第 4 集") and has_text(x, "第 2 季"))
        tap_text("第 2 季", exact=True)
        d = wait_for(lambda x: has_text(x, "延迟"))
        check("手机上选中第 2 季", has_text(d, "延迟"))
        set_landscape_phone()
        d = wait_for(lambda x: has_text(x, "延迟"))
        check("旋转到平板横屏后季选择保留", has_text(d, "延迟"))
        set_phone()
        d = wait_for(lambda x: has_text(x, "延迟") and has_text(x, "第 2 季"))
        check("旋转回手机后季选择保留", has_text(d, "延迟"))

        # Don't keep activities: detail version selection and series season selection
        shell("settings put global always_finish_activities 1")
        time.sleep(0.1)
        launch("detail", "default", "dark")
        wait_for(lambda x: has_text(x, "从 1:12:40 接着放"))
        swipe_up()
        tap_text("1080p")
        wait_for(lambda x: has_text(x, "从 20:00 接着放"))
        shell("input keyevent 3")
        time.sleep(0.2)
        shell("am start -W -n " + ACT + " --es screen detail --es scenario default --es theme dark")
        d = wait_for(lambda x: has_text(x, "从 20:00 接着放"), timeout=15)
        check("不保留活动回来版本选择保留", has_text(d, "从 20:00 接着放"))

        launch("series", "default", "dark")
        d = wait_for(lambda x: has_text(x, "第 2 季") and has_text(x, "接着放第 4 集"))
        for attempt in range(3):
            try:
                if attempt > 0:
                    d = uiautomator_dump()
                if has_text(d, "延迟"):
                    break
                tap_text("第 2 季", exact=True)
                wait_for(lambda x: has_text(x, "延迟"), timeout=12)
                break
            except AssertionError:
                if attempt == 2:
                    raise
        shell("input keyevent 3")
        time.sleep(0.2)
        shell("am start -W -n " + ACT + " --es screen series --es scenario default --es theme dark")
        d = wait_for(lambda x: has_text(x, "延迟"), timeout=15)
        check("不保留活动回来季选择保留", has_text(d, "延迟"))
        shell(f"settings put global always_finish_activities {original_always_finish or '0'}")
        time.sleep(0.1)

        # ---------------- 6. 1200 episodes and duplicate cast ----------------
        set_phone()
        shell("logcat -c")
        launch("series", "manyEpisodes", "dark")
        d = wait_for(lambda x: has_text(x, "千夜档案馆") and has_text(x, "第 1 夜"))
        check("1200 集剧集可以打开", has_text(d, "千夜档案馆"))
        reached = False
        swipes = 0
        lost_page = ""
        for _batch in range(25):
            # Start in the empty left margin (outside every episode row) and
            # use a normal swipe duration so the gesture can never be a tap.
            shell("for i in $(seq 1 10); do input swipe 20 2100 20 350 100; sleep 0.05; done", timeout=90)
            swipes += 10
            time.sleep(0.4)
            try:
                d = uiautomator_dump()
                on_series = current_focus_is_app() and (
                    has_text(d, "千夜档案馆") or any(
                        re.search(r"第 \d+ 夜", n.attrib.get("text", "")) for n in nodes(d)
                    )
                )
                if not on_series:
                    lost_page = summary(d)
                    break
                if has_text(d, "第 1200 夜"):
                    reached = True
                    break
            except Exception as exc:
                lost_page = f"dump failed: {exc}"
                break
        check(f"1200 集可以滚到底不崩溃 ({swipes} swipes)", reached and not lost_page, lost_page)
        log = adb("logcat", "-d", timeout=60)
        crash_lines = [line for line in log.splitlines() if "FATAL EXCEPTION" in line or f"ANR in {PKG}" in line]
        check("1200 集滚动期间无崩溃或 ANR", not crash_lines, "\n".join(crash_lines[:5]))
        launch("detail", "duplicateCast", "dark")
        wait_for(lambda x: has_text(x, "环形山来信"))
        shell("input swipe 540 1900 540 500 500")
        time.sleep(0.2)
        d = wait_for(lambda x: has_text(x, "演员"))
        shen = sum(1 for n in nodes(d) if n.attrib.get("text") == "沈叙")
        check("同一人两个职务的影片不崩溃且演员去重", current_focus_is_app() and shen == 1, f"shen nodes={shen}")

        # ---------------- 7. Contrast checks ----------------
        for theme in ("dark", "light"):
            launch("detail", "noArtwork", theme)
            d = wait_for(lambda x: has_text(x, "回声井") and has_text(x, "标为看过"))
            check_contrast_scene(f"detail/{theme}", "回声井", d, screenshot_png())
        for theme in ("dark", "light"):
            launch("series", "allWatched", theme)
            d = wait_for(lambda x: has_text(x, "第七个信号") or has_text(x, "重看第 1 集"))
            check_contrast_scene(f"series/{theme}", "第七个信号", d, screenshot_png())

        # ---------------- 8. Scrolled status bar uniformity ----------------
        for screen, theme_name in (("detail", "dark"), ("detail", "light"), ("series", "dark"), ("series", "light")):
            launch(screen, "default", theme_name)
            if screen == "detail":
                wait_for(lambda x: has_text(x, "版本"))
            else:
                wait_for(lambda x: has_text(x, "第 2 季"))
            shell("input swipe 540 1900 540 350 500")
            time.sleep(0.4)
            png = screenshot_png()
            width, height, bpp, rows = png
            def status_spread(image):
                w, h, bp, rr = image
                vals = [pixel_rgb(rr, bp, x, y) for y in range(8, 52, 2) for x in range(int(w * 0.38), int(w * 0.62), 2)]
                return max(max(c[i] for c in vals) - min(c[i] for c in vals) for i in range(3))
            if status_spread(png) > 6:
                time.sleep(0.4)
                png = screenshot_png()
            check_status_uniform(f"{screen}/{theme_name}", png)

        # ---------------- 9. No crash / ANR in logcat ----------------
        log = adb("logcat", "-d", timeout=60)
        bad_lines = []
        for line in log.splitlines():
            if "FATAL EXCEPTION" in line or f"ANR in {PKG}" in line:
                bad_lines.append(line)
            elif f"Process: {PKG}" in line:
                bad_lines.append(line)
        check("logcat 无本应用崩溃和 ANR", not bad_lines, "\n".join(bad_lines[:5]))
    finally:
        try:
            shell(f"settings put global always_finish_activities {original_always_finish or '0'}")
        except Exception:
            pass
        try:
            restore_display_state(original_size, original_density)
        except Exception:
            pass
        try:
            if original_app_locales and "[]" not in original_app_locales:
                shell(f"cmd locale set-app-locales {PKG} --user 0 {original_app_locales}")
            else:
                shell(f"cmd locale set-app-locales {PKG} --user 0 --locales ''")
        except Exception:
            pass
    print()
    print(f"{len(checks) - len(failures)}/{len(checks)} checks passed")
    if failures:
        print("FAILED:")
        for item in failures:
            print(" -", item)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
