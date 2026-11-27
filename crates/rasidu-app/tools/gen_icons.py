"""Converts Lucide SVG files to one Slint file with path data.

Usage: python3 tools/gen_icons.py tools/lucide ui/icons.slint
"""
import os
import re
import sys

src, out = sys.argv[1], sys.argv[2]


def attrs(tag):
    return dict(re.findall(r'([a-zA-Z0-9:-]+)="([^"]*)"', tag))


def f(v):
    s = ("%.3f" % float(v)).rstrip("0").rstrip(".")
    return s if s else "0"


def circle(cx, cy, r):
    cx, cy, r = float(cx), float(cy), float(r)
    return f"M{f(cx - r)} {f(cy)}a{f(r)} {f(r)} 0 1 0 {f(2 * r)} 0a{f(r)} {f(r)} 0 1 0 {f(-2 * r)} 0z"


def rect(a):
    x, y, w, h = float(a.get("x", 0)), float(a.get("y", 0)), float(a["width"]), float(a["height"])
    rx = float(a.get("rx", a.get("ry", 0)))
    ry = float(a.get("ry", rx))
    if rx == 0 and ry == 0:
        return f"M{f(x)} {f(y)}h{f(w)}v{f(h)}h{f(-w)}z"
    return (
        f"M{f(x + rx)} {f(y)}h{f(w - 2 * rx)}a{f(rx)} {f(ry)} 0 0 1 {f(rx)} {f(ry)}v{f(h - 2 * ry)}"
        f"a{f(rx)} {f(ry)} 0 0 1 {f(-rx)} {f(ry)}h{f(-(w - 2 * rx))}a{f(rx)} {f(ry)} 0 0 1 {f(-rx)} {f(-ry)}"
        f"v{f(-(h - 2 * ry))}a{f(rx)} {f(ry)} 0 0 1 {f(rx)} {f(-ry)}z"
    )


def absolute_start(d):
    """A path that starts with a relative `m` is relative to the origin in its own element.
    After the paths are joined, it must be an absolute `M`, and the implicit pairs must stay relative."""
    d = d.strip()
    if not d.startswith("m"):
        return d
    m = re.match(r"m\s*(-?[\d.]+)[\s,]*(-?[\d.]+)\s*", d)
    rest = d[m.end():]
    out = f"M{m.group(1)} {m.group(2)}"
    if rest and (rest[0].isdigit() or rest[0] in "-."):
        out += "l" + rest
    else:
        out += rest
    return out


icons = {}
for fn in sorted(os.listdir(src)):
    if not fn.endswith(".svg"):
        continue
    text = open(os.path.join(src, fn)).read()
    parts = []
    for m in re.finditer(r"<(path|circle|rect|line|polyline|polygon|ellipse)\b([^>]*)>", text):
        kind, a = m.group(1), attrs(m.group(2))
        if kind == "path":
            parts.append(absolute_start(a["d"]))
        elif kind == "circle":
            parts.append(circle(a["cx"], a["cy"], a["r"]))
        elif kind == "ellipse":
            cx, cy, rx, ry = float(a["cx"]), float(a["cy"]), float(a["rx"]), float(a["ry"])
            parts.append(f"M{f(cx - rx)} {f(cy)}a{f(rx)} {f(ry)} 0 1 0 {f(2 * rx)} 0a{f(rx)} {f(ry)} 0 1 0 {f(-2 * rx)} 0z")
        elif kind == "rect":
            parts.append(rect(a))
        elif kind == "line":
            parts.append(f"M{a['x1']} {a['y1']}L{a['x2']} {a['y2']}")
        elif kind in ("polyline", "polygon"):
            nums = re.findall(r"-?[\d.]+", a["points"])
            pts = [f"{nums[i]} {nums[i + 1]}" for i in range(0, len(nums), 2)]
            parts.append("M" + "L".join(pts) + ("z" if kind == "polygon" else ""))
        else:
            raise SystemExit(f"unsupported element {kind} in {fn}")
    icons[fn[:-4]] = " ".join(parts)

lines = [
    "// GENERATED FILE. Do not edit by hand. Source: Lucide icons (ISC licence), https://lucide.dev",
    "// To add an icon: put the Lucide SVG in tools/lucide/, then run tools/gen_icons.py. See NOTICE.",
    'import { Theme } from "theme.slint";',
    "",
    "export global Icons {",
    "    // SVG path data for an icon name. The view box is 24 x 24.",
    "    pure public function d(name: string) -> string {",
]
for name, d in icons.items():
    lines.append(f'        if (name == "{name}") {{ return "{d}"; }}')
lines += [
    '        return "";',
    "    }",
    "}",
    "",
    "// Line icon. `name` is a Lucide icon name. The icon is decorative: the parent gives the accessible label.",
    "export component Icon inherits Rectangle {",
    "    in property <string> name;",
    "    in property <length> size: 16px;",
    "    in property <brush> colour: Theme.icon-secondary;",
    "    width: root.size;",
    "    height: root.size;",
    "    horizontal-stretch: 0;",
    "    vertical-stretch: 0;",
    "    Path {",
    "        width: 100%;",
    "        height: 100%;",
    "        viewbox-width: 24;",
    "        viewbox-height: 24;",
    "        commands: Icons.d(root.name);",
    "        stroke: root.colour;",
    "        stroke-width: max(1.2px, root.size / 12);",
    "        stroke-line-cap: round;",
    "        stroke-line-join: round;",
    "        fill: transparent;",
    "    }",
    "}",
    "",
]
open(out, "w").write("\n".join(lines))
print(len(icons), "icons")
