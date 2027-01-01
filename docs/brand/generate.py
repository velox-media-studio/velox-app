#!/usr/bin/env python3
"""Writes every Velox app icon file from one set of shapes.

    python3 docs/brand/generate.py

PNG export needs `rsvg-convert` on PATH.
"""
import json
import math
import pathlib
import subprocess

BRAND = pathlib.Path(__file__).resolve().parent
ROOT = BRAND.parent.parent
APPLE = ROOT / "apps/apple/Velox/AppIcon.icon"
ANDROID = ROOT / "apps/android/src/main/res/drawable"

# Geometry, on a 1024 canvas.
A = (268, 310)  # end of the left arm
V = (504, 742)  # bottom of the V
B = (740, 310)  # end of the right arm, where the dot sits
HALF = 54  # half the line width
DOT = 90
GAP_RADIUS = 126  # the one-colour mark stops the arm here, so the dot stays separate
HALO = 260
AMBIENT = 620

# Colours.
BG_TOP, BG_BOTTOM = "#1A1C20", "#0B0C0E"
LIGHT, WARM, AMBER = "#FFF4DF", "#FFD9A0", "#C98A3B"
LINE = [(0, "#B27838"), (0.26, "#C38A40"), (0.54, "#E0A656"), (0.8, WARM), (1, LIGHT)]


def fade(colour, alpha):
    """Stops for a soft round glow with no visible edge."""
    return [(k / 10, colour, round(alpha * (1 - k / 10) ** 2.2, 4)) for k in range(11)]


HALO_STOPS = fade(WARM, 0.88)
AMBIENT_STOPS = fade(AMBER, 0.2)


# ------------------------------------------------------------------ paths
def unit(p, q):
    length = math.dist(p, q)
    return (q[0] - p[0]) / length, (q[1] - p[1]) / length


def add(p, d, k):
    return p[0] + d[0] * k, p[1] + d[1] * k


def outline(gap=False):
    """The V as a filled outline: round ends, round outer corner, sharp inner corner."""
    d1, d2 = unit(A, V), unit(V, B)
    n1 = (-d1[1], d1[0])  # outer side of the left arm
    n2 = (-d2[1], d2[0])  # outer side of the right arm
    start = add(A, n1, HALF)
    inner_a = add(A, n1, -HALF)
    inner = add(inner_a, d1, (V[0] - inner_a[0]) / d1[0])
    ops = [("M", start), ("L", add(V, n1, HALF)), ("A", HALF, 0, 0, add(V, n2, HALF))]
    if gap:
        back = add(B, d2, -math.sqrt(GAP_RADIUS**2 - HALF**2))
        ops += [("L", add(back, n2, HALF)), ("A", GAP_RADIUS, 0, 1, add(back, n2, -HALF))]
    else:
        ops += [("L", add(B, n2, HALF)), ("A", HALF, 0, 0, add(B, n2, -HALF))]
    ops += [("L", inner), ("L", inner_a), ("A", HALF, 0, 0, start), ("Z",)]
    return ops


def circle_ops(c, r):
    return [("M", (c[0] - r, c[1])), ("A", r, 0, 1, (c[0] + r, c[1])),
            ("A", r, 0, 1, (c[0] - r, c[1])), ("Z",)]


def path_data(ops, scale=1.0, move=(0.0, 0.0)):
    def pt(p):
        return f"{p[0] * scale + move[0]:.3f},{p[1] * scale + move[1]:.3f}"

    out = []
    for op in ops:
        if op[0] in "ML":
            out.append(op[0] + pt(op[1]))
        elif op[0] == "A":
            r = f"{op[1] * scale:.3f}"
            out.append(f"A{r},{r} 0 {op[2]} {op[3]} {pt(op[4])}")
        else:
            out.append("Z")
    return "".join(out)


# ------------------------------------------------------------------ SVG
def svg_stops(stops):
    return "".join(
        f'<stop offset="{s[0]}" stop-color="{s[1]}"' + (f' stop-opacity="{s[2]}"' if len(s) > 2 else "") + "/>"
        for s in stops
    )


def linear(name, start, end, stops):
    return (f'<linearGradient id="{name}" gradientUnits="userSpaceOnUse" x1="{start[0]}" y1="{start[1]}" '
            f'x2="{end[0]}" y2="{end[1]}">{svg_stops(stops)}</linearGradient>')


def radial(name, centre, radius, stops):
    return (f'<radialGradient id="{name}" gradientUnits="userSpaceOnUse" cx="{centre[0]}" cy="{centre[1]}" '
            f'r="{radius}">{svg_stops(stops)}</radialGradient>')


def svg(body, defs=""):
    head = '<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">'
    defs = f"<defs>{defs}</defs>" if defs else ""
    return f"{head}{defs}{body}</svg>\n"


def shape(ops, fill):
    return f'<path fill="{fill}" d="{path_data(ops)}"/>'


LINE_DEF = linear("line", (A[0], 0), (B[0], 0), LINE)
HALO_DEF = radial("halo", B, HALO, HALO_STOPS)
AMBIENT_DEF = radial("ambient", B, AMBIENT, AMBIENT_STOPS)


def master():
    defs = linear("sky", (0, 0), (0, 1024), [(0, BG_TOP), (1, BG_BOTTOM)]) + AMBIENT_DEF + LINE_DEF + HALO_DEF
    body = (
        '<g id="background"><rect width="1024" height="1024" fill="url(#sky)"/>'
        '<rect width="1024" height="1024" fill="url(#ambient)"/></g>'
        f'<g id="v">{shape(outline(), "url(#line)")}</g>'
        f'<g id="glow">{shape(circle_ops(B, HALO), "url(#halo)")}</g>'
        f'<g id="dot">{shape(circle_ops(B, DOT), LIGHT)}</g>'
    )
    return svg(body, defs)


def mono():
    return svg(shape(outline(gap=True), "#000000") + shape(circle_ops(B, DOT), "#000000"))


# ------------------------------------------------------------------ Apple (.icon)
def rgb(colour, alpha=1.0):
    r, g, b = (int(colour[i:i + 2], 16) / 255 for i in (1, 3, 5))
    return f"srgb:{r:.5f},{g:.5f},{b:.5f},{alpha:.5f}"


def layer(name, image, **extra):
    return {"name": name, "image-name": image, "glass": False, **extra}


def group(layers, **extra):
    base = {
        "layers": layers,
        "shadow": {"kind": "none", "opacity": 0},
        "specular": False,
        "translucency": {"enabled": False, "value": 0},
    }
    return {**base, **extra}


def apple():
    assets = APPLE / "Assets"
    assets.mkdir(parents=True, exist_ok=True)
    files = {
        "dot.svg": svg(shape(circle_ops(B, DOT), LIGHT)),
        "halo.svg": svg(shape(circle_ops(B, HALO), "url(#halo)"), HALO_DEF),
        "v.svg": svg(shape(outline(), "url(#line)"), LINE_DEF),
        # One colour, so tinted and clear appearances read by shape and brightness.
        "v-mono.svg": svg(shape(outline(gap=True), "url(#grey)"),
                          linear("grey", (A[0], 0), (B[0], 0), [(0, "#C6C6C6"), (1, "#F2F2F2")])),
        "ambient.svg": svg('<rect width="1024" height="1024" fill="url(#ambient)"/>', AMBIENT_DEF),
    }
    for name, text in files.items():
        (assets / name).write_text(text)

    # Glows would turn into a grey haze once the system recolours the icon.
    no_haze = [{"value": False}, {"appearance": "tinted", "value": True}]
    document = {
        "fill": {
            "linear-gradient": [rgb(BG_TOP), rgb(BG_BOTTOM)],
            "orientation": {"start": {"x": 0.5, "y": 0}, "stop": {"x": 0.5, "y": 1}},
        },
        # Front to back.
        "groups": [
            group([layer("dot", "dot.svg")]),
            group([layer("halo", "halo.svg", **{"hidden-specializations": no_haze})]),
            group([
                layer("v", "v.svg", **{"hidden-specializations": no_haze}),
                layer("v-mono", "v-mono.svg", **{"hidden-specializations": [
                    {"value": True}, {"appearance": "tinted", "value": False}]}),
            ]),
            group([layer("ambient", "ambient.svg", **{"hidden-specializations": no_haze})]),
        ],
        "supported-platforms": {"squares": "shared"},
    }
    (APPLE / "icon.json").write_text(json.dumps(document, indent=2) + "\n")


# ------------------------------------------------------------------ Android
def enclosing_centre():
    """Centre of the smallest circle around the mark."""
    parts = [(A, HALF), (V, HALF), (B, DOT)]
    best = min(
        (max(math.dist((x, y), p) + r for p, r in parts), x, y)
        for x in range(440, 580)
        for y in range(380, 580)
    )
    return (best[1], best[2]), best[0]


def android_colour(colour, alpha=1.0):
    return f"#{round(alpha * 255):02X}{colour[1:]}"


def android_vector(paths):
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        "<!-- Generated by docs/brand/generate.py. -->\n"
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    xmlns:aapt="http://schemas.android.com/aapt"\n'
        '    android:width="108dp"\n    android:height="108dp"\n'
        '    android:viewportWidth="108"\n    android:viewportHeight="108">\n'
        + "".join(paths)
        + "</vector>\n"
    )


def android_path(data, fill=None, gradient=None):
    if fill:
        return f'    <path\n        android:fillColor="{fill}"\n        android:pathData="{data}" />\n'
    attrs, stops = gradient
    items = "".join(
        f'                <item android:offset="{s[0]}" android:color="{android_colour(s[1], *s[2:])}" />\n'
        for s in stops
    )
    head = " ".join(f'android:{k}="{v}"' for k, v in attrs.items())
    return (
        f'    <path android:pathData="{data}">\n'
        '        <aapt:attr name="android:fillColor">\n'
        f"            <gradient {head}>\n{items}            </gradient>\n"
        "        </aapt:attr>\n    </path>\n"
    )


def android():
    centre, radius = enclosing_centre()
    scale = 28 / radius  # inside the 66dp safe circle, with room to breathe
    move = (54 - centre[0] * scale, 54 - centre[1] * scale)

    def x(value):
        return round(value * scale + move[0], 3)

    def y(value):
        return round(value * scale + move[1], 3)

    def data(ops):
        return path_data(ops, scale, move)

    def glow(c, r, stops):
        return ({"type": "radial", "centerX": x(c[0]), "centerY": y(c[1]),
                 "gradientRadius": round(r * scale, 3)}, stops)

    full = "M0,0H108V108H0Z"
    sky = ({"type": "linear", "startX": 0, "startY": 0, "endX": 0, "endY": 108},
           [(0, BG_TOP), (1, BG_BOTTOM)])
    line = ({"type": "linear", "startX": x(A[0]), "startY": 0, "endX": x(B[0]), "endY": 0}, LINE)
    files = {
        "ic_launcher_background.xml": [
            android_path(full, gradient=sky),
            android_path(full, gradient=glow(B, AMBIENT, AMBIENT_STOPS)),
        ],
        "ic_launcher_foreground.xml": [
            android_path(data(outline()), gradient=line),
            android_path(data(circle_ops(B, HALO)), gradient=glow(B, HALO, HALO_STOPS)),
            android_path(data(circle_ops(B, DOT)), fill=LIGHT),
        ],
        "ic_launcher_monochrome.xml": [
            android_path(data(outline(gap=True)), fill="#FFFFFF"),
            android_path(data(circle_ops(B, DOT)), fill="#FFFFFF"),
        ],
    }
    for name, paths in files.items():
        (ANDROID / name).write_text(android_vector(paths))


def main():
    (BRAND / "velox-icon.svg").write_text(master())
    (BRAND / "velox-icon-mono.svg").write_text(mono())
    for size in (1024, 512):
        subprocess.run(
            ["rsvg-convert", "-w", str(size), "-h", str(size), "-o",
             str(BRAND / f"velox-icon-{size}.png"), str(BRAND / "velox-icon.svg")],
            check=True, timeout=60,
        )
    apple()
    android()


if __name__ == "__main__":
    main()
