#!/usr/bin/env python3
"""Pack MakeMeAHanzi graphics.txt medians into compact zlib-compressed binary table.

Binary format (little-endian, before zlib compression):
  - magic:      4 bytes  b"YSHZ"
  - version:    u16      2 (RDP-simplified + delta-encoded stroke points)
  - flags:      u16      0
  - count:      u32      N (sorted by Unicode scalar value)
  - codepoints: N * u32  sorted Unicode codepoints
  - offsets:    N * u32  byte offsets into payload section
  - payload:    concatenated per-character records:
      stroke_count: u8
      for each stroke:
        point_count: u8   (>= 2)
        x0: u8, y0: u8    (Y-down [0..255] normalized from MMAH [0..1024]x[-124..900])
        (point_count - 1) * (dx: i8, dy: i8)  # wrapping delta from previous point
"""

import json
import math
import os
import struct
import sys
import zlib


def clamp_u8(val: float) -> int:
    iv = int(round(val))
    if iv < 0:
        return 0
    if iv > 255:
        return 255
    return iv


def point_line_dist_sq(p, a, b) -> float:
    dx = b[0] - a[0]
    dy = b[1] - a[1]
    len_sq = dx * dx + dy * dy
    if len_sq == 0.0:
        return (p[0] - a[0]) ** 2 + (p[1] - a[1]) ** 2
    t = max(0.0, min(1.0, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len_sq))
    px = a[0] + t * dx
    py = a[1] + t * dy
    return (p[0] - px) ** 2 + (p[1] - py) ** 2


def rdp(pts, eps_sq: float):
    if len(pts) <= 2:
        return pts
    max_d = -1.0
    max_i = 0
    a, b = pts[0], pts[-1]
    for i in range(1, len(pts) - 1):
        d = point_line_dist_sq(pts[i], a, b)
        if d > max_d:
            max_d = d
            max_i = i
    if max_d > eps_sq:
        left = rdp(pts[: max_i + 1], eps_sq)
        right = rdp(pts[max_i:], eps_sq)
        return left[:-1] + right
    return [a, b]


def simplify_points(pts, eps: float = 2.0):
    """Normalize to Y-down [0..255], RDP-simplify, and subdivide any step > 120 for i8 delta."""
    fpts = []
    for x, y in pts:
        nx = max(0.0, min(255.0, x / 1024.0 * 255.0))
        ny = max(0.0, min(255.0, (900.0 - y) / 1024.0 * 255.0))
        fpts.append((nx, ny))
    if len(fpts) > 2:
        fpts = rdp(fpts, eps * eps)

    q = []
    for nx, ny in fpts:
        pt = (clamp_u8(nx), clamp_u8(ny))
        if not q or q[-1] != pt:
            q.append(pt)
    if len(q) == 1:
        q.append(q[0])

    # Ensure every consecutive delta fits cleanly in signed i8 [-127, 127].
    out = [q[0]]
    for nx, ny in q[1:]:
        px, py = out[-1]
        dx = nx - px
        dy = ny - py
        max_step = max(abs(dx), abs(dy))
        if max_step > 120:
            segs = int(math.ceil(max_step / 120.0))
            for k in range(1, segs + 1):
                ix = clamp_u8(px + dx * k / segs)
                iy = clamp_u8(py + dy * k / segs)
                if (ix, iy) != out[-1]:
                    out.append((ix, iy))
        else:
            out.append((nx, ny))

    if len(out) == 1:
        out.append(out[0])
    if len(out) > 255:
        step = (len(out) - 1) / 254.0
        out = [out[int(round(i * step))] for i in range(255)]
    return out


def main():
    src = sys.argv[1] if len(sys.argv) > 1 else "/tmp/mmah_graphics.txt"
    dst = (
        sys.argv[2]
        if len(sys.argv) > 2
        else "crates/yanshi-ink-physics/assets/hanzi_medians.bin.zlib"
    )

    entries = {}
    with open(src, "r", encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            obj = json.loads(line)
            ch = obj.get("character", "")
            medians = obj.get("medians", [])
            if len(ch) != 1 or not medians:
                continue
            cp = ord(ch)
            strokes = []
            for m in medians[:255]:
                if not m:
                    continue
                q = simplify_points(m)
                if q:
                    strokes.append(q)
            if strokes:
                entries[cp] = strokes

    sorted_cps = sorted(entries.keys())
    count = len(sorted_cps)

    payload = bytearray()
    offsets = []
    total_strokes = 0
    total_points = 0
    for cp in sorted_cps:
        offsets.append(len(payload))
        strokes = entries[cp]
        payload.append(len(strokes))
        total_strokes += len(strokes)
        for pts in strokes:
            payload.append(len(pts))
            total_points += len(pts)
            x0, y0 = pts[0]
            payload.append(x0)
            payload.append(y0)
            px, py = x0, y0
            for nx, ny in pts[1:]:
                dx = nx - px
                dy = ny - py
                assert -127 <= dx <= 127 and -127 <= dy <= 127, (dx, dy)
                payload.append(dx & 0xFF)
                payload.append(dy & 0xFF)
                px, py = nx, ny

    header = bytearray()
    header.extend(b"YSHZ")
    header.extend(struct.pack("<HHI", 2, 0, count))
    for cp in sorted_cps:
        header.extend(struct.pack("<I", cp))
    for off in offsets:
        header.extend(struct.pack("<I", off))

    raw = bytes(header) + bytes(payload)
    compressed = zlib.compress(raw, level=9)

    os.makedirs(os.path.dirname(dst), exist_ok=True)
    with open(dst, "wb") as out:
        out.write(compressed)

    print(
        f"Packed {count} hanzi ({total_strokes} strokes, {total_points} pts): "
        f"raw={len(raw):,} B -> zlib={len(compressed):,} B ({dst})"
    )
    for test_ch in "永和九年王铎兰亭":
        cp = ord(test_ch)
        s = entries.get(cp)
        print(f"  '{test_ch}' (U+{cp:04X}): {len(s) if s else 0} strokes")


if __name__ == "__main__":
    main()
