#!/usr/bin/env python3
"""Pack MakeMeAHanzi graphics.txt + dictionary.txt into compact zlib-compressed binary table.

Binary format (little-endian, before zlib compression):
  - magic:      4 bytes  b"YSHZ"
  - version:    u16      3 (RDP-simplified + delta-encoded + IDS structure_kind + per-stroke comp_slot)
  - flags:      u16      0
  - count:      u32      N (sorted by Unicode scalar value)
  - codepoints: N * u32  sorted Unicode codepoints
  - offsets:    N * u32  byte offsets into payload section
  - payload:    concatenated per-character records:
      structure_kind: u8  (0=Atomic, 1=LR ⿰, 2=TB ⿱, 3=LMR ⿲, 4=TMB ⿳,
                           5=SurroundFull ⿴, 6=SurroundTop ⿵, 7=SurroundBottom ⿶,
                           8=SurroundLeft ⿷, 9=SurroundUL ⿸, 10=SurroundUR ⿹,
                           11=SurroundLL ⿺, 12=Overlaid ⿻)
      stroke_count:   u8
      for each stroke:
        comp_slot:    u8  (0=first/left/top/outer, 1=second/right/bottom/inner, 2=third/middle, 255=unknown)
        point_count:  u8  (>= 2)
        x0: u8, y0: u8    (Y-down [0..255] normalized from MMAH [0..1024]x[-124..900])
        (point_count - 1) * (dx: i8, dy: i8)  # wrapping delta from previous point
"""

import json
import math
import os
import struct
import sys
import zlib


IDS_MAP = {
    "⿰": 1,   # Left-Right
    "⿱": 2,   # Top-Bottom
    "⿲": 3,   # Left-Middle-Right
    "⿳": 4,   # Top-Middle-Bottom
    "⿴": 5,   # Surround Full
    "⿵": 6,   # Surround Above
    "⿶": 7,   # Surround Below
    "⿷": 8,   # Surround Left
    "⿸": 9,   # Surround Upper-Left
    "⿹": 10,  # Surround Upper-Right
    "⿺": 11,  # Surround Lower-Left
    "⿻": 12,  # Overlaid
}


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
    graphics_src = sys.argv[1] if len(sys.argv) > 1 else "/tmp/mmah_graphics.txt"
    dict_src = sys.argv[2] if len(sys.argv) > 2 else "/tmp/mmah_dictionary.txt"
    dst = (
        sys.argv[3]
        if len(sys.argv) > 3
        else "crates/yanshi-ink-physics/assets/hanzi_medians.bin.zlib"
    )

    # Load IDS decomposition & per-stroke component matches
    dict_meta = {}
    if os.path.exists(dict_src):
        with open(dict_src, "r", encoding="utf-8") as f:
            for line in f:
                line = line.strip()
                if not line:
                    continue
                obj = json.loads(line)
                ch = obj.get("character", "")
                if len(ch) != 1:
                    continue
                decomp = obj.get("decomposition", "")
                sk = IDS_MAP.get(decomp[0], 0) if decomp else 0
                raw_matches = obj.get("matches", [])
                slots = []
                for m in raw_matches:
                    if isinstance(m, list) and len(m) > 0 and isinstance(m[0], int):
                        slots.append(min(254, max(0, m[0])))
                    else:
                        slots.append(255)
                dict_meta[ord(ch)] = (sk, slots)

    entries = {}
    with open(graphics_src, "r", encoding="utf-8") as f:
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
            sk, slots = dict_meta.get(cp, (0, []))
            strokes = []
            for idx, m in enumerate(medians[:255]):
                if not m:
                    continue
                q = simplify_points(m)
                if q:
                    comp_slot = slots[idx] if idx < len(slots) else 255
                    strokes.append((comp_slot, q))
            if strokes:
                entries[cp] = (sk, strokes)

    sorted_cps = sorted(entries.keys())
    count = len(sorted_cps)

    payload = bytearray()
    offsets = []
    total_strokes = 0
    total_points = 0
    struct_hist = {}
    for cp in sorted_cps:
        offsets.append(len(payload))
        sk, strokes = entries[cp]
        struct_hist[sk] = struct_hist.get(sk, 0) + 1
        payload.append(sk)
        payload.append(len(strokes))
        total_strokes += len(strokes)
        for comp_slot, pts in strokes:
            payload.append(comp_slot)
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
    header.extend(struct.pack("<HHI", 3, 0, count))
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
        f"Packed v3 {count} hanzi ({total_strokes} strokes, {total_points} pts): "
        f"raw={len(raw):,} B -> zlib={len(compressed):,} B ({dst})"
    )
    print(f"  Structure histogram: {dict(sorted(struct_hist.items()))}")
    for test_ch in "永和国花明亭铎兰":
        cp = ord(test_ch)
        sk, s = entries[cp]
        slots = [c for c, _ in s]
        print(f"  '{test_ch}': struct={sk}, strokes={len(s)}, comp_slots={slots}")


if __name__ == "__main__":
    main()
