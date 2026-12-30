#!/usr/bin/env python3
"""Host-side screenshot probe for simulator player self-tests.

Watches `<container>/Documents/velox-probe/request.json`, takes a full-screen
simulator screenshot with `xcrun simctl io screenshot`, decodes the frame
number encoded by the generated test clip, and writes `ack-<id>.json`.
"""
import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

try:
    from PIL import Image
except ImportError:
    print("error: Pillow is required for screenshot analysis", file=sys.stderr)
    sys.exit(2)


def analyze(path: Path):
    im = Image.open(path).convert("RGB")
    w, h = im.size
    pix = im.load()

    def is_content(p):
        # Saturated corner patches identify the video rect; white UI/status bar
        # text and black letterbox bars are excluded.
        return max(p) - min(p) > 60

    min_x, max_x, min_y, max_y = w, 0, h, 0
    for y in range(0, h, 2):
        for x in range(0, w, 2):
            if is_content(pix[x, y]):
                if x < min_x: min_x = x
                if x > max_x: max_x = x
                if y < min_y: min_y = y
                if y > max_y: max_y = y
    if max_x <= min_x or max_y <= min_y:
        return {"frame": None, "cornerErrors": [999, 999, 999, 999]}
    bw = max_x - min_x + 1
    bh = max_y - min_y + 1
    expected = [(255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0)]
    inset_x = max(4, bw // 20)
    inset_y = max(4, bh // 20)
    points = [
        (min_x + inset_x, min_y + inset_y),
        (max_x - inset_x, min_y + inset_y),
        (min_x + inset_x, max_y - inset_y),
        (max_x - inset_x, max_y - inset_y),
    ]
    errors = []
    for i, (x, y) in enumerate(points):
        p = pix[x, y]
        e = expected[i]
        errors.append(max(abs(p[0] - e[0]), abs(p[1] - e[1]), abs(p[2] - e[2])))
    short_side = min(bw, bh)
    block = short_side / 18.0
    gap = block / 8.0
    cx = min_x + bw / 2.0
    cy = min_y + bh / 2.0
    frame = 0
    for bit in range(12):
        col = bit % 4
        row = bit // 4
        px = int(round(cx + (col - 1.5) * (block + gap)))
        py = int(round(cy + (row - 1.0) * (block + gap)))
        px = max(0, min(w - 1, px))
        py = max(0, min(h - 1, py))
        p = pix[px, py]
        luma = sum(p) / 3.0
        if luma > 128:
            frame |= 1 << bit
    return {
        "frame": frame,
        "cornerErrors": errors,
        "content": [min_x, min_y, bw, bh],
        "screen": [w, h],
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--probe-dir", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--udid", required=True)
    ap.add_argument("--stop-file", required=True)
    ap.add_argument("--log", required=True)
    args = ap.parse_args()
    probe_dir = Path(args.probe_dir)
    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    log_path = Path(args.log)
    stop_file = Path(args.stop_file)
    results = []
    deadline = time.time() + 600
    while time.time() < deadline and not stop_file.exists():
        req_path = probe_dir / "request.json"
        if not req_path.exists():
            time.sleep(0.05)
            continue
        try:
            req = json.loads(req_path.read_text())
        except Exception:
            time.sleep(0.05)
            continue
        req_id = req.get("id")
        ack_path = probe_dir / f"ack-{req_id}.json"
        if ack_path.exists():
            time.sleep(0.05)
            continue
        label = str(req.get("label", f"probe-{req_id}")).replace("/", "_")
        shot_path = out_dir / f"{label}.png"
        subprocess.run(
            ["xcrun", "simctl", "io", args.udid, "screenshot", str(shot_path)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        info = analyze(shot_path)
        info["id"] = req_id
        info["label"] = label
        info["expectedFrame"] = req.get("expectedFrame")
        results.append(info)
        log_path.write_text(json.dumps(results, indent=2))
        tmp = probe_dir / f"ack-{req_id}.json.tmp"
        tmp.write_text(json.dumps({"id": req_id, "actualFrame": info["frame"], "cornerErrors": info["cornerErrors"]}))
        os.replace(tmp, probe_dir / f"ack-{req_id}.json")
        try:
            req_path.unlink()
        except FileNotFoundError:
            pass
    print(f"probe server handled {len(results)} screenshots", flush=True)


if __name__ == "__main__":
    main()
