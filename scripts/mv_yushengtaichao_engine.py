#!/usr/bin/env python3
"""
《雨声太吵 (THE RAIN IS TOO LOUD)》— 24fps Living-Cinema Audio-Reactive Visual Engine
为 yanshi-server MCP 渲染 14 幕、6341 帧（264.21s @ 24fps）全动态电影帧序列。
杜绝静态 PPT 幻灯片感：每帧均由真实音频频谱包络 (rms/bass/mid/high/flux) + 148 BPM 节拍相位
驱动物理雨滴折射、卷曲香烟雾、红围巾风场位移、积水涟漪、枯叶/火星粒子、后朋克胶片撕裂与泼墨冲击。
"""

import argparse
import math
import os
import sys
import time
import cv2
import numpy as np

W, H = 1280, 720
FPS = 24
BPM = 148.0
BEAT_SEC = 60.0 / BPM

PLATES_DIR = "/tmp/mv_v2/plates"
FEATURES_PATH = "/tmp/mv_v2/audio_features.npz"

# 14 幕精准声画结构（总帧数 6341 = 264.208s，精准对齐原曲 264.19s）
ACTS = [
    (1,  0,    357,  "intro_bass_pulse"),       # 00:00.00 - 00:14.88
    (2,  357,  1080, "verse1_call_response"),   # 00:14.88 - 00:45.00
    (3,  1080, 1524, "buildup_fuzz_wall"),      # 00:45.00 - 01:03.50
    (4,  1524, 1884, "chorus1_manic_overload"), # 01:03.50 - 01:18.50
    (5,  1884, 2148, "post_chorus_collapse"),   # 01:18.50 - 01:29.50
    (6,  2148, 2239, "breath_void"),            # 01:29.50 - 01:33.30
    (7,  2239, 2856, "verse2_confessional"),    # 01:33.30 - 01:59.00
    (8,  2856, 3288, "bridge1_hits_moonrise"),  # 01:59.00 - 02:17.00
    (9,  3288, 3564, "manic_scratch_zine"),     # 02:17.00 - 02:28.50
    (10, 3564, 4284, "bass_tunnel_roll"),       # 02:28.50 - 02:58.50
    (11, 4284, 4728, "chorus2_eruption"),       # 02:58.50 - 03:17.00
    (12, 4728, 5004, "spoken_word_noir"),       # 03:17.00 - 03:28.50
    (13, 5004, 5784, "final_climax_catharsis"), # 03:28.50 - 04:01.00
    (14, 5784, 6341, "ethereal_dawn_outro"),    # 04:01.00 - 04:24.21
]


def load_plates():
    names = [
        "window_night",
        "rooftop_cat_moon",
        "cigarette_hand",
        "flooded_street",
        "rooftop_dawn",
        "guitar_rain",
        "crowd_leaves",
    ]
    plates = {}
    for n in names:
        p = os.path.join(PLATES_DIR, f"{n}.jpg")
        img = cv2.imread(p, cv2.IMREAD_COLOR)
        if img is None:
            raise FileNotFoundError(f"Missing plate: {p}")
        # 统一到 1440x810 留足手持运镜与微震裁切余量
        plates[n] = cv2.resize(img, (1440, 810), interpolation=cv2.INTER_AREA)
    return plates


def load_audio_features():
    d = np.load(FEATURES_PATH)
    return {
        "rms": d["rms"].astype(np.float32),
        "bass": d["bass"].astype(np.float32),
        "mid": d["mid"].astype(np.float32),
        "high": d["high"].astype(np.float32),
        "flux": d["flux"].astype(np.float32),
    }


def make_grain_bank(rng, count=12):
    """预生成轻量 16mm 胶片颗粒池，避免逐帧 randn 开销。"""
    bank = []
    for _ in range(count):
        g = rng.normal(0.0, 1.0, (H // 2, W // 2)).astype(np.float32)
        g = cv2.resize(g, (W, H), interpolation=cv2.INTER_LINEAR)
        bank.append(g)
    return bank


def make_cloud_noise(rng):
    """预生成可平铺的柔和云雾/烟雾纹理。"""
    base = np.zeros((H, W), dtype=np.float32)
    for scale, weight in [(16, 0.50), (32, 0.30), (64, 0.20)]:
        small = rng.uniform(0.0, 1.0, (scale, int(scale * W / H))).astype(np.float32)
        up = cv2.resize(small, (W, H), interpolation=cv2.INTER_CUBIC)
        base += up * weight
    base = (base - base.min()) / (base.max() - base.min() + 1e-6)
    return base


def sample_camera(plate, scale=1.08, tx=0.0, ty=0.0, angle_deg=0.0):
    """从 1440x810 底图执行带缩放、平移与微倾角的电影机采样到 1280x720。"""
    ph, pw = plate.shape[:2]
    cx, cy = pw * 0.5, ph * 0.5
    M = cv2.getRotationMatrix2D((cx, cy), angle_deg, scale)
    M[0, 2] += (W * 0.5 - cx) + tx
    M[1, 2] += (H * 0.5 - cy) + ty
    return cv2.warpAffine(
        plate, M, (W, H),
        flags=cv2.INTER_LINEAR,
        borderMode=cv2.BORDER_REFLECT_101,
    )


def apply_wind_scarf_warp(frame, t, strength=1.0):
    """在天台黑猫红围巾与云层区域施加真实的局部风场飘动位移。"""
    # 局部区域：围巾大约在 (360..620, 350..490)
    y0, y1, x0, x1 = 340, 505, 340, 625
    roi = frame[y0:y1, x0:x1]
    rh, rw = roi.shape[:2]
    yy, xx = np.mgrid[0:rh, 0:rw].astype(np.float32)
    # 越靠近围巾左侧尾端（x 越小）摆动幅度越大，右侧靠近猫颈部固定
    weight_x = np.clip((rw - xx) / (rw * 0.85), 0.0, 1.0) ** 1.4
    weight_y = np.exp(-((yy - rh * 0.52) / (rh * 0.36)) ** 2)
    mask = weight_x * weight_y
    wave = np.sin(xx * 0.045 + t * 14.5) * 6.5 + np.sin(xx * 0.095 + t * 23.0) * 2.8
    dy = wave * mask * strength
    dx = np.cos(xx * 0.04 + t * 11.0) * 2.2 * mask * strength
    map_x = np.clip(xx + dx, 0, rw - 1).astype(np.float32)
    map_y = np.clip(yy + dy, 0, rh - 1).astype(np.float32)
    warped = cv2.remap(roi, map_x, map_y, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REFLECT_101)
    out = frame.copy()
    out[y0:y1, x0:x1] = warped
    return out


def apply_water_ripples(frame, t, intensity=1.0, y_start=360):
    """在积水倒影区域施加真实同心雨滴涟漪折射扭曲。"""
    roi = frame[y_start:H, :]
    rh, rw = roi.shape[:2]
    # 降采样网格加速 4 倍
    sh, sw = rh // 2, rw // 2
    yy, xx = np.mgrid[0:sh, 0:sw].astype(np.float32)
    dx = np.zeros_like(xx)
    dy = np.zeros_like(yy)
    # 6 组循环扩散的同心雨滴波纹
    centers = [
        (0.18, 0.35, 0.0), (0.42, 0.62, 0.31), (0.67, 0.45, 0.62),
        (0.83, 0.70, 0.17), (0.31, 0.80, 0.49), (0.55, 0.28, 0.78),
    ]
    for cx_n, cy_n, phase in centers:
        age = (t * 0.95 + phase) % 1.0
        radius = age * 140.0
        dist = np.hypot(xx - cx_n * sw, (yy - cy_n * sh) * 2.1) + 1e-4
        ring = np.exp(-((dist - radius) / 14.0) ** 2) * (1.0 - age)
        amp = np.sin((dist - radius) * 0.55) * ring * 6.0 * intensity
        dx += (xx - cx_n * sw) / dist * amp
        dy += (yy - cy_n * sh) / dist * amp * 0.55
    # 附加缓慢水流横纹
    dx += np.sin(yy * 0.18 + t * 5.2) * 2.2 * intensity
    map_x = cv2.resize(np.clip((xx + dx) * 2.0, 0, rw - 1), (rw, rh), interpolation=cv2.INTER_LINEAR)
    map_y = cv2.resize(np.clip((yy + dy) * 2.0, 0, rh - 1), (rw, rh), interpolation=cv2.INTER_LINEAR)
    warped = cv2.remap(roi, map_x, map_y, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REFLECT_101)
    out = frame.copy()
    out[y_start:H, :] = warped
    return out


class GlassRainSim:
    """物理级玻璃水珠：重力滑落 + 粘滞停顿 + 真实背景折射放大 + 边缘高光。"""
    def __init__(self, seed=42, count=68):
        rng = np.random.default_rng(seed)
        self.n = count
        self.x = rng.uniform(20, W - 20, count).astype(np.float32)
        self.y = rng.uniform(0, H, count).astype(np.float32)
        self.r = rng.uniform(3.2, 8.5, count).astype(np.float32)
        self.vy = rng.uniform(1.8, 7.2, count).astype(np.float32)
        self.phase = rng.uniform(0, 6.28, count).astype(np.float32)
        self.rng = rng

    def step_and_draw(self, frame, dt_speed=1.0, trail_alpha=0.35):
        # 更新位置（带表面张力脉动滑落）
        slip = 0.35 + 0.65 * (np.sin(self.y * 0.025 + self.phase) > -0.15).astype(np.float32)
        self.y += self.vy * slip * dt_speed
        self.x += np.sin(self.y * 0.04 + self.phase) * 0.45
        reset = self.y > H + 15
        if np.any(reset):
            cnt = int(np.sum(reset))
            self.y[reset] = self.rng.uniform(-25, -4, cnt)
            self.x[reset] = self.rng.uniform(20, W - 20, cnt)

        # 生成模糊折射源图
        blurred = cv2.GaussianBlur(frame, (0, 0), 3.0)
        out = frame.copy()
        overlay = np.zeros_like(frame)

        for i in range(self.n):
            xi, yi, ri = int(self.x[i]), int(self.y[i]), int(self.r[i])
            if yi < ri + 2 or yi >= H - ri - 2 or xi < ri + 2 or xi >= W - ri - 2:
                continue
            # 细长水痕轨迹
            trail_len = int(ri * 5.5 + self.vy[i] * 3.0)
            y_top = max(0, yi - trail_len)
            cv2.line(overlay, (xi, y_top), (xi, yi), (150, 175, 200), max(1, ri // 4), cv2.LINE_AA)
            # 折射水珠内部（倒置并提亮局部背景）
            patch = blurred[yi - ri:yi + ri + 1, xi - ri:xi + ri + 1]
            if patch.shape[0] > 2 and patch.shape[1] > 2:
                refracted = cv2.flip(patch, -1)
                refracted = np.clip(refracted.astype(np.int16) + 28, 0, 255).astype(np.uint8)
                yy, xx = np.ogrid[-ri:ri + 1, -ri:ri + 1]
                mask = (xx * xx + (yy * 0.78) ** 2) <= (ri * ri)
                sub = out[yi - ri:yi + ri + 1, xi - ri:xi + ri + 1]
                sub[mask] = refracted[mask]
            # 底部月光/霓虹高光弧
            cv2.ellipse(
                overlay, (xi, yi + max(1, ri // 3)),
                (max(1, int(ri * 0.65)), max(1, int(ri * 0.42))),
                0, 15, 165, (235, 240, 255), 1, cv2.LINE_AA
            )
        return cv2.addWeighted(out, 1.0, overlay, trail_alpha, 0)


def draw_rain_curtains(frame, t, density=1.0, wind_angle=-0.26, speed=1.0, crimson_tint=0.0):
    """三层景深斜向雨幕（远景细雨、中景疾雨、近景虚化高速雨丝）。"""
    rain_layer = np.zeros_like(frame)
    # 确定性高速粒子位置（无状态、完美连续）
    for layer_idx, (count, length, thick, alpha, spd) in enumerate([
        (int(180 * density), 26, 1, 0.22, 920 * speed),
        (int(120 * density), 52, 1, 0.36, 1480 * speed),
        (int(42 * density),  95, 2, 0.24, 2100 * speed),
    ]):
        if count <= 0:
            continue
        idx = np.arange(count, dtype=np.float32) + layer_idx * 1000.0
        # 黄金分割准随机哈希
        h1 = np.mod(idx * 0.61803398875, 1.0)
        h2 = np.mod(idx * 0.38196601125 + 0.17, 1.0)
        h3 = np.mod(idx * 0.7548776662, 1.0)
        y0 = np.mod(h2 * (H + 220) + t * spd * (0.75 + 0.5 * h3), H + 220) - 110
        x0 = np.mod(h1 * (W + 400) + y0 * wind_angle, W + 400) - 200
        x1 = x0 + length * wind_angle
        y1 = y0 + length

        b = int(235 * (1.0 - crimson_tint * 0.65))
        g = int(225 * (1.0 - crimson_tint * 0.72))
        r = int(215 + 40 * crimson_tint)
        col = (b, g, r)
        for i in range(count):
            cv2.line(
                rain_layer,
                (int(x0[i]), int(y0[i])),
                (int(x1[i]), int(y1[i])),
                col, thick, cv2.LINE_AA
            )
    return cv2.addWeighted(frame, 1.0, rain_layer, 0.58, 0)


def draw_curl_smoke(frame, t, cloud_tex, origin=(848, 322), intensity=0.55, mid_e=0.3):
    """香烟微火处袅袅升起并随人声中频扭动消散的体积烟雾。"""
    ox, oy = origin
    h_span, w_span = 360, 260
    x0 = max(0, ox - w_span // 2)
    x1 = min(W, x0 + w_span)
    y1 = min(H, oy + 20)
    y0 = max(0, y1 - h_span)
    rh, rw = y1 - y0, x1 - x0
    yy, xx = np.mgrid[0:rh, 0:rw].astype(np.float32)
    # 距离烟头向上的进度 0(底)->1(顶)
    prog = np.clip((rh - yy) / float(rh), 0.0, 1.0)
    # 随高度变宽并做正弦卷曲摆动
    center_x = rw * 0.5 + np.sin(prog * 7.5 - t * (2.6 + mid_e * 2.2)) * (14.0 + prog * 42.0) \
               + np.cos(prog * 13.0 - t * 4.1) * (6.0 * prog)
    width = 9.0 + prog * 78.0
    plume = np.exp(-((xx - center_x) / width) ** 2) * (prog ** 0.45) * ((1.0 - prog) ** 0.75)

    # 用滚动云雾噪声调制出丝缕感
    shift_y = int(t * 78) % H
    shift_x = int(math.sin(t * 0.8) * 35) % W
    tex = np.roll(cloud_tex, (shift_y, shift_x), axis=(0, 1))[y0:y1, x0:x1]
    smoke = np.clip(plume * (0.45 + 1.15 * tex) * intensity * (0.75 + 0.6 * mid_e), 0.0, 0.72)

    out = frame.copy()
    roi = out[y0:y1, x0:x1].astype(np.float32)
    # 冷青灰带微暖烟色
    smoke_col = np.array([218.0, 212.0, 206.0], dtype=np.float32)
    out[y0:y1, x0:x1] = np.clip(roi * (1.0 - smoke[..., None]) + smoke_col * smoke[..., None], 0, 255).astype(np.uint8)
    return out


def draw_particles(frame, t, mode="embers", count=55, intensity=1.0):
    """三类定制电影粒子：燃烧火星/烟灰、飘零枯黄秋叶、破晓柔焦光斑。"""
    layer = np.zeros_like(frame)
    idx = np.arange(count, dtype=np.float32)
    h1 = np.mod(idx * 0.61803398875, 1.0)
    h2 = np.mod(idx * 0.38196601125 + 0.29, 1.0)
    h3 = np.mod(idx * 0.7548776662 + 0.51, 1.0)

    if mode == "embers":
        for i in range(count):
            spd = 95.0 + 210.0 * h3[i]
            x = (h1[i] * W + t * (80.0 + 180.0 * h2[i]) * (-1.0) + math.sin(t * 3.5 + i) * 35.0) % W
            y = (h2[i] * H - t * spd * 0.65 + math.cos(t * 2.8 + i * 1.7) * 28.0) % H
            rad = int(1 + h3[i] * 3.2)
            # 亮橙红到白炽核心
            col = (int(45 + 60 * h3[i]), int(115 + 120 * h3[i]), 255)
            cv2.line(layer, (int(x + 10 * h3[i]), int(y + 5 * h3[i])), (int(x), int(y)), col, max(1, rad), cv2.LINE_AA)
            cv2.circle(layer, (int(x), int(y)), rad, (180, 220, 255), -1, cv2.LINE_AA)
        glow = cv2.GaussianBlur(layer, (0, 0), 4.5)
        return cv2.addWeighted(frame, 1.0, cv2.add(layer, glow), 0.72 * intensity, 0)

    elif mode == "leaves":
        for i in range(count):
            x = (h1[i] * W + t * (55.0 + 65.0 * h3[i]) + math.sin(t * 1.6 + i) * 45.0) % W
            y = (h2[i] * H + t * (38.0 + 48.0 * h3[i])) % H
            ang = t * (45.0 + 70.0 * h3[i]) + i * 37.0
            rx = int(5 + 9 * h3[i])
            ry = max(2, int(rx * (0.35 + 0.35 * abs(math.sin(t * 2.4 + i)))))
            # 枯黄琥珀色
            col = (int(32 + 25 * h3[i]), int(130 + 65 * h3[i]), int(205 + 45 * h3[i]))
            cv2.ellipse(layer, (int(x), int(y)), (rx, ry), ang, 0, 360, col, -1, cv2.LINE_AA)
        soft = cv2.GaussianBlur(layer, (0, 0), 1.8)
        return cv2.addWeighted(frame, 1.0, soft, 0.75 * intensity, 0)

    else:  # dawn_bokeh
        for i in range(count):
            x = (h1[i] * W + math.sin(t * 0.45 + i * 1.9) * 32.0) % W
            y = (h2[i] * H - t * (16.0 + 24.0 * h3[i])) % H
            rad = int(6 + 18 * h3[i])
            pulse = 0.55 + 0.45 * math.sin(t * 1.8 + i * 2.3)
            col = (int(215 * pulse), int(225 * pulse), int(245 * pulse)) if i % 2 == 0 else (int(155 * pulse), int(205 * pulse), int(255 * pulse))
            cv2.circle(layer, (int(x), int(y)), rad, col, -1, cv2.LINE_AA)
        bokeh = cv2.GaussianBlur(layer, (0, 0), 9.0)
        return cv2.addWeighted(frame, 1.0, bokeh, 0.52 * intensity, 0)


def draw_oscilloscope(frame, t, bass_e, rms_e, y_center=360, color=(225, 232, 245), crimson_glow=True):
    """紧绷的后朋克贝斯琴弦示波线，精准随低频震荡。"""
    xs = np.linspace(0, W - 1, 320, dtype=np.float32)
    nx = xs / float(W)
    env = np.sin(nx * math.pi) ** 1.35
    amp = (6.0 + 72.0 * bass_e + 34.0 * rms_e) * env
    wave = (
        np.sin(nx * 18.0 - t * 24.0) * 0.55
        + np.sin(nx * 41.0 + t * 38.0) * 0.30
        + np.sin(nx * 85.0 - t * 55.0) * 0.15
    ) * amp
    pts = np.stack([xs, y_center + wave], axis=1).astype(np.int32).reshape(-1, 1, 2)
    layer = np.zeros_like(frame)
    if crimson_glow:
        cv2.polylines(layer, [pts], False, (48, 48, 240), 5, cv2.LINE_AA)
    cv2.polylines(layer, [pts], False, color, 2, cv2.LINE_AA)
    glow = cv2.GaussianBlur(layer, (0, 0), 6.0)
    return cv2.addWeighted(frame, 1.0, cv2.add(layer, glow), 0.92, 0)


def draw_ink_slashes(frame, abs_f, flux_e, rng_seed=0):
    """新表现主义泼墨/红黑笔触冲击（仅在嘶吼重拍/瞬态爆发时劈裂画面）。"""
    if flux_e < 0.42:
        return frame
    rng = np.random.default_rng(abs_f * 131 + rng_seed)
    layer = np.zeros_like(frame)
    strength = min(1.0, (flux_e - 0.40) * 2.2)
    n_strokes = int(2 + strength * 5)
    for _ in range(n_strokes):
        x1 = int(rng.uniform(-60, W + 60))
        y1 = int(rng.uniform(40, H - 40))
        angle = rng.uniform(-0.55, 0.55)
        length = rng.uniform(240, 760)
        x2 = int(x1 + math.cos(angle) * length)
        y2 = int(y1 + math.sin(angle) * length)
        is_red = rng.random() < 0.72
        col = (36, 44, 245) if is_red else (245, 242, 238)
        thick = int(rng.uniform(2, 10))
        cv2.line(layer, (x1, y1), (x2, y2), col, thick, cv2.LINE_AA)
        # 飞白墨点
        for _ in range(8):
            px = int(rng.uniform(min(x1, x2) - 40, max(x1, x2) + 40))
            py = int(rng.uniform(min(y1, y2) - 40, max(y1, y2) + 40))
            cv2.circle(layer, (px, py), int(rng.uniform(1, 5)), col, -1, cv2.LINE_AA)
    return cv2.addWeighted(frame, 1.0, layer, 0.42 * strength, 0)


def apply_chromatic_split(frame, shift_px):
    """音画过载 RGB 色散撕裂。"""
    s = int(round(shift_px))
    if s <= 0:
        return frame
    out = frame.copy()
    # OpenCV BGR: R=2 向右偏, B=0 向左偏
    out[:, s:, 2] = frame[:, :-s, 2]
    out[:, :-s, 0] = frame[:, s:, 0]
    return out


def apply_crimson_grade(frame, crimson_amt=0.0, contrast=1.06, brightness=0.0, desat=0.0):
    """电影级色彩情绪调色（冷靛蓝 -> 血红过载 -> 银灰黑白 -> 晨曦微暖）。"""
    f = frame.astype(np.float32)
    if desat > 0.0:
        gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY).astype(np.float32)[..., None]
        f = f * (1.0 - desat) + gray * desat
    if crimson_amt > 0.0:
        # 压暗青绿通道，推高血红暗部与高亮
        f[..., 0] *= (1.0 - 0.52 * crimson_amt)
        f[..., 1] *= (1.0 - 0.58 * crimson_amt)
        f[..., 2] = f[..., 2] * (1.0 + 0.42 * crimson_amt) + 22.0 * crimson_amt
    f = (f - 128.0) * contrast + 128.0 + brightness
    return np.clip(f, 0, 255).astype(np.uint8)


def apply_film_finish(frame, abs_f, grain_bank, grain_amt=6.5, scanline_amt=0.0):
    """统一 16mm/35mm 电影胶片颗粒与暗角微呼吸。"""
    f = frame.astype(np.float32)
    g = grain_bank[abs_f % len(grain_bank)]
    f += g[..., None] * grain_amt
    if scanline_amt > 0.0:
        f[::3, :, :] *= (1.0 - scanline_amt)
    return np.clip(f, 0, 255).astype(np.uint8)


def render_breath_void(abs_f, local_f, t, rms_e, cloud_tex, grain_bank):
    """第 6 幕（01:29.5–01:33.3）：全曲最窒息的喘息真空。
    黑夜冷玻璃上，一团雾气哈气精准随真实喘息声 (rms) 扩张收缩，边缘仅有一点将熄未熄的红烟头。"""
    frame = np.full((H, W, 3), (8, 5, 6), dtype=np.uint8)
    # 哈气雾团半径随 rms 呼吸起伏
    breath = float(np.clip((rms_e - 0.14) * 3.8, 0.08, 1.0))
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    cx, cy = W * 0.5 + math.sin(t * 1.4) * 14.0, H * 0.48 + math.cos(t * 1.1) * 8.0
    rx = 165.0 + 195.0 * breath
    ry = 135.0 + 150.0 * breath
    dist = np.hypot((xx - cx) / rx, (yy - cy) / ry)
    fog_mask = np.clip(1.0 - dist, 0.0, 1.0) ** 1.85
    shift_x = int(t * 18) % W
    shift_y = int(t * 10) % H
    tex = np.roll(cloud_tex, (shift_y, shift_x), axis=(0, 1))
    fog = fog_mask * (0.45 + 0.75 * tex) * (0.28 + 0.58 * breath)
    fog_col = np.array([185.0, 178.0, 172.0], dtype=np.float32)
    f = frame.astype(np.float32) * (1.0 - fog[..., None]) + fog_col * fog[..., None]

    # 右下暗角一点微弱呼吸的香烟红火
    ex, ey = int(W * 0.68), int(H * 0.62)
    ember_r = int(10 + 16 * breath)
    ember_layer = np.zeros_like(frame)
    cv2.circle(ember_layer, (ex, ey), ember_r * 2, (12, 32, 165), -1, cv2.LINE_AA)
    cv2.circle(ember_layer, (ex, ey), max(3, ember_r // 2), (45, 110, 255), -1, cv2.LINE_AA)
    ember_layer = cv2.GaussianBlur(ember_layer, (0, 0), 9.0)
    f = np.clip(f + ember_layer.astype(np.float32) * (0.45 + 0.55 * breath), 0, 255).astype(np.uint8)
    return apply_film_finish(f, abs_f, grain_bank, grain_amt=9.0)


def render_act_frames(act_num, out_dir):
    act_info = next(a for a in ACTS if a[0] == act_num)
    _, start_f, end_f, act_name = act_info
    n_frames = end_f - start_f
    os.makedirs(out_dir, exist_ok=True)

    t0 = time.time()
    plates = load_plates()
    feat = load_audio_features()
    rng = np.random.default_rng(2026 + act_num * 97)
    grain_bank = make_grain_bank(rng)
    cloud_tex = make_cloud_noise(rng)
    glass_rain = GlassRainSim(seed=100 + act_num * 31, count=64)

    for local_f in range(n_frames):
        abs_f = start_f + local_f
        t = abs_f / float(FPS)
        prog = local_f / max(1.0, float(n_frames - 1))
        rms = float(feat["rms"][min(abs_f, len(feat["rms"]) - 1)])
        bass = float(feat["bass"][min(abs_f, len(feat["bass"]) - 1)])
        mid = float(feat["mid"][min(abs_f, len(feat["mid"]) - 1)])
        high = float(feat["high"][min(abs_f, len(feat["high"]) - 1)])
        flux = float(feat["flux"][min(abs_f, len(feat["flux"]) - 1)])

        # 通用手持呼吸漂移
        hx = math.sin(t * 0.72) * 14.0 + math.cos(t * 1.85) * 4.5
        hy = math.cos(t * 0.58) * 9.0 + math.sin(t * 1.42) * 3.5
        kick_punch = max(0.0, flux - 0.35) * 0.055

        # ================= 各幕专属活态电影引擎 =================
        if act_num == 1:
            # 0-4s: 漆黑玻璃 + 紧绷贝斯示波弦; 4-10s: 电吉他琴弦雨滴特写浮现; 10-14.88s: 融切入雨夜窗台折射水珠
            if t < 4.2:
                frame = np.full((H, W, 3), (10, 6, 8), dtype=np.uint8)
                # 极暗中隐约透出电吉他质感
                ghost = sample_camera(plates["guitar_rain"], 1.08 + prog * 0.06, hx, hy, -0.4)
                frame = cv2.addWeighted(frame, 1.0, ghost, 0.14 + 0.18 * bass, 0)
                frame = draw_oscilloscope(frame, t, bass, rms, y_center=H // 2, crimson_glow=True)
                frame = glass_rain.step_and_draw(frame, dt_speed=0.75 + bass * 0.6, trail_alpha=0.30)
            elif t < 10.2:
                p = (t - 4.2) / 6.0
                frame = sample_camera(plates["guitar_rain"], 1.12 - p * 0.06 + kick_punch, hx * 1.1, hy, -0.6 + p * 0.8)
                frame = apply_crimson_grade(frame, crimson_amt=0.18 + 0.15 * bass, contrast=1.10, brightness=-12)
                frame = draw_rain_curtains(frame, t, density=0.85, speed=1.1)
                frame = draw_oscilloscope(frame, t, bass * 0.65, rms * 0.6, y_center=int(H * 0.58), crimson_glow=True)
            else:
                p = (t - 10.2) / 4.68
                f_g = sample_camera(plates["guitar_rain"], 1.06 + kick_punch, hx, hy, 0.2)
                f_w = sample_camera(plates["window_night"], 1.04 + p * 0.05, hx * 0.8, hy * 0.8, 0.0)
                alpha = min(1.0, p * 1.45)
                frame = cv2.addWeighted(f_g, 1.0 - alpha, f_w, alpha, 0)
                frame = draw_rain_curtains(frame, t, density=0.95, speed=1.0)
                frame = glass_rain.step_and_draw(frame, dt_speed=1.0, trail_alpha=0.40)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=6.0)

        elif act_num == 2:
            # Verse 1 (14.88-45.00s): 8 句对唱节奏剪辑（每句约 3.72s 自动切换不同镜头世界！）
            phrase = int((t - 14.88) / 3.72) % 4
            local_p = ((t - 14.88) % 3.72) / 3.72
            if phrase == 0:
                # 窗外枯枝与城市雨夜（物理水珠折射）
                frame = sample_camera(plates["window_night"], 1.05 + local_p * 0.05 + kick_punch * 0.5, hx - 12 + local_p * 24, hy, 0.0)
                frame = draw_rain_curtains(frame, t, density=0.9, speed=0.95)
                frame = glass_rain.step_and_draw(frame, dt_speed=0.95, trail_alpha=0.42)
            elif phrase == 1:
                # 天台黑猫与风中红围巾（风场实时飘动）
                frame = sample_camera(plates["rooftop_cat_moon"], 1.08 + local_p * 0.04, hx * 0.9, hy - local_p * 12, -0.3)
                frame = apply_wind_scarf_warp(frame, t, strength=0.85 + rms * 0.5)
                frame = draw_rain_curtains(frame, t, density=1.0, speed=1.15)
            elif phrase == 2:
                # 窗台近景雨点敲窗 + 暗涌冷暖切换
                frame = sample_camera(plates["window_night"], 1.15 - local_p * 0.06 + kick_punch * 0.6, hx + 18 - local_p * 30, hy + 8, 0.4)
                frame = apply_crimson_grade(frame, crimson_amt=0.10 + 0.12 * mid, contrast=1.08, brightness=-6)
                frame = draw_rain_curtains(frame, t, density=1.1, speed=1.2)
                frame = glass_rain.step_and_draw(frame, dt_speed=1.3, trail_alpha=0.45)
            else:
                # 香烟烟雾弥漫：真实卷曲烟雾随人声中频袅袅升起
                frame = sample_camera(plates["cigarette_hand"], 1.05 + local_p * 0.05, hx * 0.7, hy * 0.7, -0.25)
                frame = draw_curl_smoke(frame, t, cloud_tex, origin=(845, 320), intensity=0.68, mid_e=mid)
                frame = draw_rain_curtains(frame, t, density=0.7, speed=0.85)
                frame = draw_particles(frame, t, mode="embers", count=18, intensity=0.55)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=6.5)

        elif act_num == 3:
            # Buildup (45.0-63.5s): 呜咽与失真吉他墙暴涨！52s 后高频失真翻倍，血红与撕裂步步逼近
            surge = np.clip((t - 45.0) / 18.5, 0.0, 1.0)
            # 剪辑频率随能量加速（从 3s 缩到 1.4s）
            cut_idx = int((t - 45.0) / (2.6 - 1.0 * surge)) % 3
            shake_x = math.sin(t * 29.0) * (3.0 + 18.0 * surge * high)
            shake_y = math.cos(t * 23.0) * (2.0 + 11.0 * surge * high)
            if cut_idx == 0:
                frame = sample_camera(plates["flooded_street"], 1.05 + surge * 0.14 + kick_punch, hx + shake_x, hy + shake_y, -1.2 * surge)
                frame = apply_water_ripples(frame, t, intensity=0.9 + surge * 0.9, y_start=420)
            elif cut_idx == 1:
                frame = sample_camera(plates["guitar_rain"], 1.08 + surge * 0.12 + kick_punch, hx - shake_x, hy + shake_y, 1.5 * surge)
            else:
                frame = sample_camera(plates["rooftop_cat_moon"], 1.06 + surge * 0.12 + kick_punch, hx + shake_x, hy - shake_y, -1.0 * surge)
                frame = apply_wind_scarf_warp(frame, t, strength=1.2 + surge * 1.4)
            frame = draw_rain_curtains(frame, t, density=1.1 + surge * 1.1, wind_angle=-0.32 - 0.15 * surge, speed=1.3 + surge * 0.9, crimson_tint=surge * 0.6)
            frame = draw_particles(frame, t, mode="embers", count=int(25 + 45 * surge), intensity=0.6 + 0.5 * surge)
            frame = apply_crimson_grade(frame, crimson_amt=0.15 + 0.55 * surge * (0.6 + high), contrast=1.08 + 0.18 * surge)
            if surge > 0.35:
                frame = apply_chromatic_split(frame, (surge - 0.3) * 14.0 * (0.5 + high))
            frame = draw_ink_slashes(frame, abs_f, flux * (0.5 + 0.7 * surge), rng_seed=3)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=7.5 + 4.0 * surge, scanline_amt=0.08 * surge)

        elif act_num == 4:
            # Chorus 1 (63.5-78.5s, RMS 0.89 狂躁巅峰！): 1.5s 疾速蒙太奇 + 血红雷暴 + 泼墨冲击 + 色散撕裂
            shot = int((t - 63.5) / 1.65) % 4
            sx = math.sin(t * 37.0) * 15.0 * (0.4 + flux)
            sy = math.cos(t * 31.0) * 10.0 * (0.4 + flux)
            if shot == 0:
                frame = sample_camera(plates["flooded_street"], 1.12 + kick_punch * 1.5, hx + sx, hy + sy, -1.8)
                frame = apply_water_ripples(frame, t, intensity=1.6, y_start=390)
            elif shot == 1:
                frame = sample_camera(plates["rooftop_cat_moon"], 1.14 + kick_punch * 1.4, hx - sx, hy + sy, 1.4)
                frame = apply_wind_scarf_warp(frame, t, strength=2.4)
            elif shot == 2:
                frame = sample_camera(plates["cigarette_hand"], 1.15 + kick_punch * 1.3, hx + sx, hy - sy, -1.2)
                frame = draw_curl_smoke(frame, t, cloud_tex, origin=(845, 320), intensity=0.75, mid_e=1.0)
            else:
                frame = sample_camera(plates["window_night"], 1.13 + kick_punch * 1.5, hx - sx, hy - sy, 1.6)
                frame = glass_rain.step_and_draw(frame, dt_speed=2.1, trail_alpha=0.52)

            frame = draw_rain_curtains(frame, t, density=2.1, wind_angle=-0.45, speed=2.1, crimson_tint=0.85)
            frame = draw_particles(frame, t, mode="embers", count=75, intensity=1.15)
            frame = apply_crimson_grade(frame, crimson_amt=0.55 + 0.30 * rms, contrast=1.22, brightness=4.0 * flux)
            frame = apply_chromatic_split(frame, 4.0 + 13.0 * (high * 0.6 + flux * 0.6))
            frame = draw_ink_slashes(frame, abs_f, flux, rng_seed=4)
            # 重拍瞬间血红闪电过曝（极短 1 帧）
            if flux > 0.78:
                frame = np.clip(frame.astype(np.int16) + np.array([12, 18, 58]), 0, 255).astype(np.uint8)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=10.5, scanline_amt=0.07)

        elif act_num == 5:
            # Post-Chorus Collapse (78.5-89.5s): 嘶吼回授坠落，血红退潮成靛蓝水洼涟漪，末尾骤暗
            decay = 1.0 - prog
            f1 = sample_camera(plates["rooftop_cat_moon"], 1.12 - prog * 0.07, hx, hy, -0.6 * decay)
            f2 = sample_camera(plates["flooded_street"], 1.08 - prog * 0.04, hx * 0.8, hy, 0.3 * decay)
            blend = np.clip(prog * 1.2, 0.0, 1.0)
            frame = cv2.addWeighted(f1, 1.0 - blend, f2, blend, 0)
            frame = apply_water_ripples(frame, t, intensity=1.5 * (0.4 + 0.6 * decay), y_start=320)
            frame = draw_rain_curtains(frame, t, density=1.4 * decay + 0.4, speed=1.4 * decay + 0.6, crimson_tint=0.6 * decay)
            frame = apply_crimson_grade(frame, crimson_amt=0.48 * decay, contrast=1.12, brightness=-28.0 * (prog ** 2))
            frame = apply_chromatic_split(frame, 8.0 * decay * high)
            # 89s 鼓组骤停，画面最后 12 帧迅速坠入真空黑
            if local_f > n_frames - 14:
                fade = max(0.0, (n_frames - local_f) / 14.0)
                frame = (frame.astype(np.float32) * fade).astype(np.uint8)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=8.0)

        elif act_num == 6:
            # Breath Void (89.5-93.3s): 全曲最震撼的喘息真空！
            frame = render_breath_void(abs_f, local_f, t, rms, cloud_tex, grain_bank)

        elif act_num == 7:
            # Verse 2 Confessional (93.3-119.0s): 曾经的梦想(枯叶) / 曾经的爱人(人海) / 寂寞 / 香烟
            phrase = int((t - 93.3) / 3.72) % 4
            lp = ((t - 93.3) % 3.72) / 3.72
            if phrase in (0, 1):
                # 落叶枯黄 & 消失在人海茫茫
                zoom = 1.04 + lp * 0.06 if phrase == 0 else 1.11 + lp * 0.05
                frame = sample_camera(plates["crowd_leaves"], zoom + kick_punch * 0.4, hx - 16 + lp * 32, hy, -0.3 if phrase == 0 else 0.3)
                frame = draw_particles(frame, t, mode="leaves", count=34, intensity=0.95)
                frame = draw_rain_curtains(frame, t, density=0.85, speed=0.9)
            elif phrase == 2:
                # 只剩下寂寞，陪我到天亮
                frame = sample_camera(plates["window_night"], 1.08 + lp * 0.05, hx * 0.8, hy + lp * 10, 0.0)
                frame = glass_rain.step_and_draw(frame, dt_speed=0.85, trail_alpha=0.45)
                frame = draw_rain_curtains(frame, t, density=0.8, speed=0.85)
            else:
                # 还有这香烟，燃烧着迷惘
                frame = sample_camera(plates["cigarette_hand"], 1.06 + lp * 0.06, hx * 0.65, hy * 0.65, -0.2)
                frame = draw_curl_smoke(frame, t, cloud_tex, origin=(845, 320), intensity=0.72, mid_e=mid)
                frame = draw_particles(frame, t, mode="embers", count=24, intensity=0.75)
            frame = apply_crimson_grade(frame, crimson_amt=0.08, contrast=1.08, brightness=-6)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=6.8)

        elif act_num == 8:
            # Bridge 1 (119.0-137.0s): 119-122.5s 四记冷硬金属刮擦重击闪切 -> 122.5-137s 天台明月疾风大合唱！
            if t < 122.4:
                # 4 记锋利黑白/血红负片硬切，直接贴合 4 下金属刮擦鼓击
                hit_idx = int((t - 119.0) / 0.82) % 4
                src = ["guitar_rain", "rooftop_cat_moon", "window_night", "flooded_street"][hit_idx]
                frame = sample_camera(plates[src], 1.14 + kick_punch * 1.8, hx * 2.0, hy * 1.5, (-2.2 if hit_idx % 2 == 0 else 2.2))
                if flux > 0.45:
                    # 高反差银盐负片瞬闪
                    gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
                    inv = 255 - gray
                    frame = cv2.merge([inv // 3, inv // 3, np.clip(inv.astype(np.int16) + 45, 0, 255).astype(np.uint8)])
                else:
                    frame = apply_crimson_grade(frame, crimson_amt=0.35, contrast=1.28, desat=0.65)
                frame = draw_ink_slashes(frame, abs_f, max(flux, 0.52), rng_seed=8)
            else:
                # 冬天过去了，春天它来了：天台明月流云散开，红围巾狂舞！
                bp = (t - 122.4) / 14.6
                # 镜头在广角天台与窗台微光之间优雅交替
                if int((t - 122.4) / 3.65) % 2 == 0:
                    frame = sample_camera(plates["rooftop_cat_moon"], 1.04 + bp * 0.08 + kick_punch * 0.7, hx - 20 + bp * 40, hy - bp * 12, -0.4 + bp * 0.8)
                    frame = apply_wind_scarf_warp(frame, t, strength=1.9 + rms * 0.8)
                    # 流云在夜空中向右疾驰飘散
                    sh_x = int(t * 95) % W
                    sh_y = int(t * 14) % H
                    clouds = np.roll(cloud_tex, (sh_y, sh_x), axis=(0, 1))
                    sky_mask = np.clip((430.0 - np.arange(H, dtype=np.float32)[:, None]) / 430.0, 0.0, 1.0)
                    veil = clouds * sky_mask * 0.24
                    frame = np.clip(frame.astype(np.float32) * (1.0 - veil[..., None]) + np.array([225, 220, 215]) * veil[..., None], 0, 255).astype(np.uint8)
                else:
                    frame = sample_camera(plates["window_night"], 1.06 + bp * 0.06 + kick_punch * 0.6, hx, hy, 0.3)
                    frame = glass_rain.step_and_draw(frame, dt_speed=1.35, trail_alpha=0.42)
                frame = draw_rain_curtains(frame, t, density=1.35, wind_angle=-0.38, speed=1.65, crimson_tint=0.15)
                frame = apply_crimson_grade(frame, crimson_amt=0.12, contrast=1.10, brightness=4)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=7.0)

        elif act_num == 9:
            # Manic Scratch Breakdown (137.0-148.5s): 后朋克拼贴/复印机噪点风暴！每一下吉他刮擦都切帧+地震波形
            beat_step = int((t - 137.0) / BEAT_SEC)  # 严格锁 148 BPM 每一拍！
            src_list = ["guitar_rain", "flooded_street", "rooftop_cat_moon", "cigarette_hand", "window_night"]
            src = src_list[beat_step % len(src_list)]
            sx = math.sin(t * 48.0) * 20.0 * (0.4 + high)
            sy = math.cos(t * 41.0) * 14.0 * (0.4 + high)
            frame = sample_camera(plates[src], 1.15 + kick_punch * 1.8, sx, sy, (-2.8 if beat_step % 2 == 0 else 2.8))
            # 复印机高反差血红黑白跳帧
            if beat_step % 4 == 0 and (local_f % 3 == 0):
                gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
                _, bw = cv2.threshold(gray, 108, 255, cv2.THRESH_BINARY)
                frame = cv2.merge([bw // 6, bw // 6, bw])
            else:
                frame = apply_crimson_grade(frame, crimson_amt=0.62, contrast=1.32, desat=0.35)
            frame = apply_chromatic_split(frame, 8.0 + 14.0 * high)
            frame = draw_oscilloscope(frame, t, bass * 1.3, rms * 1.2, y_center=H // 2 + int(sy * 2), color=(255, 250, 245), crimson_glow=True)
            frame = draw_ink_slashes(frame, abs_f, max(flux, 0.55), rng_seed=9)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=12.5, scanline_amt=0.16)

        elif act_num == 10:
            # Bass Tunnel & Snare Roll (148.5-178.5s): 148.5-164s 极简贝斯暗道 -> 164-177.8s 军鼓滚奏隧道加速 -> 178s 悬崖断电！
            if t > 177.85:
                # 半秒彻底黑屏悬崖断电，为 Chorus 2 蓄满核爆张力！
                frame = np.full((H, W, 3), (6, 3, 4), dtype=np.uint8)
            elif t < 164.0:
                p = (t - 148.5) / 15.5
                frame = sample_camera(plates["guitar_rain"], 1.05 + p * 0.10, hx, hy, -0.5 + p * 1.0)
                frame = apply_crimson_grade(frame, crimson_amt=0.12 + 0.15 * p, contrast=1.14, brightness=-36, desat=0.45)
                frame = draw_oscilloscope(frame, t, bass * 1.15, rms, y_center=H // 2, crimson_glow=True)
                frame = draw_rain_curtains(frame, t, density=0.75, speed=1.0)
            else:
                p = (t - 164.0) / 13.85
                sx = math.sin(t * (24.0 + 25.0 * p)) * (4.0 + 18.0 * p)
                sy = math.cos(t * (19.0 + 22.0 * p)) * (3.0 + 12.0 * p)
                src = "flooded_street" if int(t * (1.0 + p * 1.5)) % 2 == 0 else "window_night"
                frame = sample_camera(plates[src], 1.06 + p * 0.20 + kick_punch, hx + sx, hy + sy, -2.0 * p)
                frame = apply_water_ripples(frame, t, intensity=0.8 + p * 1.2, y_start=400) if src == "flooded_street" else frame
                frame = draw_rain_curtains(frame, t, density=1.1 + p * 1.3, wind_angle=-0.35 - 0.15 * p, speed=1.4 + p * 1.1, crimson_tint=p * 0.75)
                frame = apply_crimson_grade(frame, crimson_amt=0.20 + 0.55 * p, contrast=1.15 + 0.18 * p)
                frame = apply_chromatic_split(frame, 3.0 + 12.0 * p)
                frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=8.0 + 5.0 * p, scanline_amt=0.14 * p)
                out_path = os.path.join(out_dir, f"frame_{local_f:04d}.jpg")
                cv2.imwrite(out_path, frame, [cv2.IMWRITE_JPEG_QUALITY, 92])
                continue
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=7.5)

        elif act_num == 11:
            # Chorus 2 Eruption (178.5-197.0s): 比第一段副歌更暗黑、更快、更撕裂！
            shot = int((t - 178.5) / 1.35) % 4
            sx = math.sin(t * 42.0) * 18.0 * (0.4 + flux)
            sy = math.cos(t * 35.0) * 12.0 * (0.4 + flux)
            if shot == 0:
                frame = sample_camera(plates["window_night"], 1.14 + kick_punch * 1.6, hx + sx, hy + sy, -2.0)
                frame = glass_rain.step_and_draw(frame, dt_speed=2.4, trail_alpha=0.55)
            elif shot == 1:
                frame = sample_camera(plates["flooded_street"], 1.16 + kick_punch * 1.6, hx - sx, hy + sy, 1.8)
                frame = apply_water_ripples(frame, t, intensity=1.8, y_start=360)
            elif shot == 2:
                frame = sample_camera(plates["rooftop_cat_moon"], 1.15 + kick_punch * 1.5, hx + sx, hy - sy, -1.6)
                frame = apply_wind_scarf_warp(frame, t, strength=2.6)
            else:
                frame = sample_camera(plates["cigarette_hand"], 1.16 + kick_punch * 1.4, hx - sx, hy - sy, 1.5)
                frame = draw_curl_smoke(frame, t, cloud_tex, origin=(845, 320), intensity=0.82, mid_e=1.0)
            frame = draw_rain_curtains(frame, t, density=2.2, wind_angle=-0.48, speed=2.2, crimson_tint=0.9)
            frame = draw_particles(frame, t, mode="embers", count=85, intensity=1.2)
            frame = apply_crimson_grade(frame, crimson_amt=0.62 + 0.28 * rms, contrast=1.26)
            frame = apply_chromatic_split(frame, 5.0 + 15.0 * (high * 0.6 + flux * 0.6))
            frame = draw_ink_slashes(frame, abs_f, flux, rng_seed=11)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=11.0, scanline_amt=0.09)

        elif act_num == 12:
            # Cold Spoken-Word Noir (197.0-204.2s) + Jagged Stabs (204.2-208.5s)
            if t < 204.2:
                # 极冷峻黑色电影银蓝质感，微弱荧光灯闪烁，留白给干涩念白排版
                flicker = -14.0 if (abs_f % 17 == 0) else 0.0
                frame = sample_camera(plates["window_night"], 1.06 + prog * 0.05, hx * 0.4, hy * 0.4, 0.0)
                frame = glass_rain.step_and_draw(frame, dt_speed=0.7, trail_alpha=0.45)
                frame = apply_crimson_grade(frame, crimson_amt=0.0, contrast=1.22, brightness=-18.0 + flicker, desat=0.78)
                frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=9.5, scanline_amt=0.14)
            else:
                # 锋利吉他/鼓击切碎画面
                step = int((t - 204.2) / 0.42) % 3
                src = ["guitar_rain", "rooftop_cat_moon", "flooded_street"][step]
                frame = sample_camera(plates[src], 1.18 + kick_punch * 2.0, math.sin(t * 50) * 18, math.cos(t * 44) * 12, -2.5 if step % 2 == 0 else 2.5)
                frame = apply_crimson_grade(frame, crimson_amt=0.72, contrast=1.34)
                frame = apply_chromatic_split(frame, 12.0 + 10.0 * flux)
                frame = draw_ink_slashes(frame, abs_f, max(flux, 0.6), rng_seed=12)
                frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=12.0, scanline_amt=0.15)

        elif act_num == 13:
            # FINAL CLIMAX (208.5-241.0s, RMS 0.94 全曲最高点！): 所有意象以最高电压碰撞爆发，228s 后化作回授余烬
            is_tail = t > 228.5
            tail_p = np.clip((t - 228.5) / 12.5, 0.0, 1.0) if is_tail else 0.0
            cut_dur = 1.15 if not is_tail else 2.2
            shot = int((t - 208.5) / cut_dur) % 5
            sx = math.sin(t * 44.0) * (19.0 * (1.0 - 0.65 * tail_p)) * (0.4 + flux)
            sy = math.cos(t * 36.0) * (13.0 * (1.0 - 0.65 * tail_p)) * (0.4 + flux)
            if shot == 0:
                frame = sample_camera(plates["rooftop_cat_moon"], 1.15 + kick_punch * 1.7, hx + sx, hy + sy, -2.2 * (1.0 - tail_p))
                frame = apply_wind_scarf_warp(frame, t, strength=2.8 - 1.2 * tail_p)
            elif shot == 1:
                frame = sample_camera(plates["flooded_street"], 1.16 + kick_punch * 1.7, hx - sx, hy + sy, 2.0 * (1.0 - tail_p))
                frame = apply_water_ripples(frame, t, intensity=1.9, y_start=360)
            elif shot == 2:
                frame = sample_camera(plates["guitar_rain"], 1.18 + kick_punch * 1.8, hx + sx, hy - sy, -1.8 * (1.0 - tail_p))
            elif shot == 3:
                frame = sample_camera(plates["crowd_leaves"], 1.14 + kick_punch * 1.5, hx - sx, hy - sy, 1.6 * (1.0 - tail_p))
                frame = draw_particles(frame, t, mode="leaves", count=30, intensity=0.8)
            else:
                frame = sample_camera(plates["cigarette_hand"], 1.15 + kick_punch * 1.5, hx + sx, hy + sy, -1.4 * (1.0 - tail_p))
                frame = draw_curl_smoke(frame, t, cloud_tex, origin=(845, 320), intensity=0.85, mid_e=1.0)

            frame = draw_rain_curtains(frame, t, density=2.4 - 1.0 * tail_p, wind_angle=-0.50, speed=2.3 - 0.8 * tail_p, crimson_tint=0.95 - 0.55 * tail_p)
            frame = draw_particles(frame, t, mode="embers", count=95, intensity=1.25 - 0.35 * tail_p)
            frame = apply_crimson_grade(frame, crimson_amt=(0.68 + 0.25 * rms) * (1.0 - 0.65 * tail_p), contrast=1.28 - 0.14 * tail_p)
            frame = apply_chromatic_split(frame, (6.0 + 16.0 * (high * 0.55 + flux * 0.65)) * (1.0 - 0.7 * tail_p))
            if not is_tail:
                frame = draw_ink_slashes(frame, abs_f, flux, rng_seed=13)
                if flux > 0.74:
                    frame = np.clip(frame.astype(np.int16) + np.array([15, 22, 65]), 0, 255).astype(np.uint8)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=11.5 - 4.0 * tail_p, scanline_amt=0.09 * (1.0 - tail_p))

        else:
            # Act 14: Ethereal Dawn Outro (241.0-264.21s): 暴雨退去，从黑夜天台无缝流转为破晓流云散开，04:22 干净淡黑
            dawn_blend = np.clip(prog * 1.45, 0.0, 1.0) ** 0.85
            f_night = sample_camera(plates["rooftop_cat_moon"], 1.06 - prog * 0.04, hx * 0.5, hy * 0.5, 0.0)
            f_dawn = sample_camera(plates["rooftop_dawn"], 1.06 - prog * 0.04, hx * 0.5, hy * 0.5, 0.0)
            frame = cv2.addWeighted(f_night, 1.0 - dawn_blend, f_dawn, dawn_blend, 0)
            # 红围巾在清晨微风中轻柔拂动
            frame = apply_wind_scarf_warp(frame, t, strength=1.1 - 0.55 * prog)
            # 乌云缓缓向右上飘散
            sh_x = int(t * 48) % W
            sh_y = int(-t * 14) % H
            clouds = np.roll(cloud_tex, (sh_y, sh_x), axis=(0, 1))
            sky_mask = np.clip((420.0 - np.arange(H, dtype=np.float32)[:, None]) / 420.0, 0.0, 1.0)
            veil = clouds * sky_mask * (0.20 * (1.0 - prog * 0.7))
            frame = np.clip(frame.astype(np.float32) * (1.0 - veil[..., None]) + np.array([235, 232, 228]) * veil[..., None], 0, 255).astype(np.uint8)
            # 细雨渐止，化作缓缓漂浮的柔焦晨光光斑
            if prog < 0.72:
                frame = draw_rain_curtains(frame, t, density=0.9 * (1.0 - prog / 0.72), wind_angle=-0.18, speed=0.85)
            frame = draw_particles(frame, t, mode="dawn_bokeh", count=38, intensity=0.45 + 0.65 * dawn_blend)
            frame = apply_crimson_grade(frame, crimson_amt=0.0, contrast=1.05, brightness=6.0 * dawn_blend)
            # 04:21.5 - 04:23.5 随最后一个余韵和弦自然渐隐至漆黑静默
            if t > 261.2:
                fade = max(0.0, 1.0 - (t - 261.2) / 2.2)
                frame = (frame.astype(np.float32) * (fade ** 1.4)).astype(np.uint8)
            frame = apply_film_finish(frame, abs_f, grain_bank, grain_amt=5.2)

        out_path = os.path.join(out_dir, f"frame_{local_f:04d}.jpg")
        cv2.imwrite(out_path, frame, [cv2.IMWRITE_JPEG_QUALITY, 92])

    elapsed = time.time() - t0
    print(f"[Act {act_num:02d} | {act_name}] Rendered {n_frames} frames ({start_f}..{end_f}) in {elapsed:.1f}s ({n_frames/max(elapsed,0.01):.1f} fps)", flush=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--act", type=int, required=True, help="Act index 1..14")
    ap.add_argument("--out-dir", type=str, required=True, help="Output directory for JPEG sequence")
    args = ap.parse_args()
    render_act_frames(args.act, args.out_dir)


if __name__ == "__main__":
    main()
