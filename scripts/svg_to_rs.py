#!/usr/bin/env python3
"""One-shot converter: Keyline SVG stroke icons -> Rust (epaint Painter calls).

Usage:
    python scripts/svg_to_rs.py icon.svg ... > out.rs

No third-party dependencies. Parses path M/m/L/l/H/h/V/v/C/c/Q/q/Z/z and
line/rect/circle/polyline/polygon. Curves are sampled into polylines.
"""
import argparse
import math
import os
import re
import xml.etree.ElementTree as ET

SAMPLES = 16


def parse_path(d):
    """Split one SVG path into subpaths of (x, y) points plus a closed flag."""
    path_re = re.compile(r'([MmLlHhVvCcQqSsZzAa])')
    parts = path_re.split(d)
    seq = []
    for k in range(1, len(parts), 2):
        cmd = parts[k]
        nums = parts[k + 1] if k + 1 < len(parts) else ''
        nums = [float(x) for x in re.findall(r'[-+]?[0-9]*\.?[0-9]+(?:[eE][-+]?[0-9]+)?', nums)]
        seq.append((cmd, nums))

    out = []
    sub = []
    start = None
    pen = (0.0, 0.0)

    def flush(closed):
        nonlocal sub
        if sub:
            out.append((sub[:], closed))
            sub = []

    for cmd, nums in seq:
        if cmd in ('M', 'm'):
            idx = 0
            first = True
            while idx + 1 < len(nums):
                x, y = nums[idx], nums[idx + 1]
                idx += 2
                if cmd == 'm':
                    x += pen[0]
                    y += pen[1]
                if first:
                    flush(False)
                    sub = [(x, y)]
                    start = (x, y)
                else:
                    sub.append((x, y))
                pen = (x, y)
                first = False
        elif cmd in ('L', 'l'):
            idx = 0
            while idx + 1 < len(nums):
                x, y = nums[idx], nums[idx + 1]
                idx += 2
                if cmd == 'l':
                    x += pen[0]
                    y += pen[1]
                sub.append((x, y))
                pen = (x, y)
        elif cmd in ('H', 'h'):
            for v in nums:
                x = v if cmd == 'H' else pen[0] + v
                sub.append((x, pen[1]))
                pen = (x, pen[1])
        elif cmd in ('V', 'v'):
            for v in nums:
                y = v if cmd == 'V' else pen[1] + v
                sub.append((pen[0], y))
                pen = (pen[0], y)
        elif cmd in ('C', 'c'):
            idx = 0
            while idx + 5 < len(nums):
                x1, y1 = nums[idx], nums[idx + 1]
                x2, y2 = nums[idx + 2], nums[idx + 3]
                x, y = nums[idx + 4], nums[idx + 5]
                idx += 6
                if cmd == 'c':
                    x1 += pen[0]; y1 += pen[1]
                    x2 += pen[0]; y2 += pen[1]
                    x += pen[0]; y += pen[1]
                for k in range(1, SAMPLES + 1):
                    t = k / SAMPLES
                    mt = 1 - t
                    px = mt * mt * mt * pen[0] + 3 * mt * mt * t * x1 + 3 * mt * t * t * x2 + t * t * t * x
                    py = mt * mt * mt * pen[1] + 3 * mt * mt * t * y1 + 3 * mt * t * t * y2 + t * t * t * y
                    sub.append((px, py))
                pen = (x, y)
        elif cmd in ('Q', 'q'):
            idx = 0
            while idx + 3 < len(nums):
                x1, y1 = nums[idx], nums[idx + 1]
                x, y = nums[idx + 2], nums[idx + 3]
                idx += 4
                if cmd == 'q':
                    x1 += pen[0]; y1 += pen[1]
                    x += pen[0]; y += pen[1]
                for k in range(1, SAMPLES + 1):
                    t = k / SAMPLES
                    mt = 1 - t
                    px = mt * mt * pen[0] + 2 * mt * t * x1 + t * t * x
                    py = mt * mt * pen[1] + 2 * mt * t * y1 + t * t * y
                    sub.append((px, py))
                pen = (x, y)
        elif cmd in ('Z', 'z'):
            if start is not None and sub:
                sub.append(start)
            flush(True)
            pen = start if start else pen
            start = None
            sub = []
    flush(False)
    return out


def parse_svg(path):
    tree = ET.parse(path)
    root = tree.getroot()
    vb = root.get('viewBox')
    if vb:
        vx, vy, vw, vh = [float(x) for x in vb.replace(',', ' ').split()]
    else:
        vx, vy = 0.0, 0.0
        vw = float(root.get('width', '24').replace('px', ''))
        vh = float(root.get('height', '24').replace('px', ''))
    elements = []

    def walk(node, transform=(1.0, 0.0, 0.0, 1.0, 0.0, 0.0)):
        tag = node.tag.split('}')[-1]
        tr = node.get('transform')
        t = transform
        if tr:
            m = re.search(r'translate\(([^)]+)\)', tr)
            if m:
                vals = [float(x) for x in m.group(1).replace(',', ' ').split()]
                tx = vals[0]
                ty = vals[1] if len(vals) > 1 else 0.0
                t = (t[0], t[1], t[2], t[3], t[4] + tx, t[5] + ty)
            m = re.search(r'scale\(([^)]+)\)', tr)
            if m:
                vals = [float(x) for x in m.group(1).replace(',', ' ').split()]
                sx = vals[0]
                sy = vals[1] if len(vals) > 1 else sx
                t = (t[0] * sx, t[1] * sy, t[2] * sx, t[3] * sy, t[4] * sx, t[5] * sy)
        norm = lambda x, y: (
            ((x - vx) / vw) * t[0] + t[4] / vw,
            ((y - vy) / vh) * t[3] + t[5] / vh,
        )
        if tag == 'path':
            for pts, closed in parse_path(node.get('d', '')):
                elements.append(([norm(x, y) for x, y in pts], closed, tag))
        elif tag == 'line':
            pts = [(float(node.get('x1')), float(node.get('y1'))),
                   (float(node.get('x2')), float(node.get('y2')))]
            elements.append(([norm(*p) for p in pts], False, tag))
        elif tag == 'rect':
            x = float(node.get('x', 0)); y = float(node.get('y', 0))
            w = float(node.get('width')); h = float(node.get('height'))
            pts = [(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]
            elements.append(([norm(*p) for p in pts], True, tag))
        elif tag == 'circle':
            cx = float(node.get('cx')); cy = float(node.get('cy')); r = float(node.get('r'))
            pts = []
            for k in range(SAMPLES + 1):
                a = 2 * math.pi * k / SAMPLES
                pts.append((cx + r * math.cos(a), cy + r * math.sin(a)))
            elements.append(([norm(*p) for p in pts], True, tag))
        elif tag in ('polyline', 'polygon'):
            nums = [float(x) for x in re.findall(r'[-+]?[0-9]*\.?[0-9]+', node.get('points', ''))]
            pts = [(nums[i], nums[i + 1]) for i in range(0, len(nums) - 1, 2)]
            elements.append(([norm(*p) for p in pts], tag == 'polygon', tag))
        for child in node:
            walk(child, t)

    walk(root)
    return vw, vh, elements


def rust_for(name, elements):
    lines = [
        "// Auto-generated from Keyline Icons (MIT). Do not edit by hand.",
        f"pub fn paint_{name}(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32, width: f32) {{",
        "    let p = |x: f32, y: f32| egui::pos2(rect.left() + x * rect.width(), rect.top() + y * rect.height());",
        "    let stroke = egui::Stroke::new(width, color);",
    ]
    for pts, closed, _tag in elements:
        if len(pts) < 2:
            continue
        arr = ", ".join(f"p({x:.4}, {y:.4})" for x, y in pts)
        shape = "closed_line" if closed else "line"
        lines.append(f"    painter.add(egui::Shape::{shape}(vec![{arr}], stroke));")
    lines.append("}")
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('svgs', nargs='+')
    ap.add_argument('--name', default=None)
    args = ap.parse_args()
    for svg in args.svgs:
        name = args.name or os.path.splitext(os.path.basename(svg))[0].replace('-', '_')
        _, _, elems = parse_svg(svg)
        print(rust_for(name, elems))
        print()


if __name__ == '__main__':
    main()
