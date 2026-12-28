//! 前景精灵质心追踪补间（`motion_bridge`）。
//!
//! 解决大跨度关键帧（如角色从画面左侧跑向右侧小屋，位移 > 150px）在传统稠密光流
//! （DIS/Farneback）或直接透明度叠化时出现「双人分身重影 / 鬼影」的问题：
//! 1. 相对锁定背景板（`bg_rgba`）自动抠出每帧运动前景（`ForegroundSprite`），计算质心与包围盒；
//! 2. 插值时把 A、B 两个精灵同步平移/缩放到**同一条运动轨迹上的共享中间点 `(cx_t, cy_t)`** 再融合，
//!    保证任意中间帧 `t` 都只有一个连贯移动的角色，不会在原地分裂出两个半透明残影；
//! 3. 叠加自然奔跑起伏（`stride_bob_px`）与轻微前倾（`lean_deg`），静止背景像素保持锐利锁定。

use serde::{Deserialize, Serialize};

/// 从锁定背景上自动提取的运动前景精灵。
#[derive(Debug, Clone)]
pub struct ForegroundSprite {
    /// 紧致裁剪后的 RGBA 像素（尺寸 `width × height`）。
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// 在原画布中的包围盒左上角。
    pub x0: u32,
    pub y0: u32,
    /// 质心（原画布坐标，按 alpha 加权）。
    pub cx: f32,
    pub cy: f32,
    /// 有效前景像素面积（用于估算缩放与过滤噪点）。
    pub mass: f32,
}

/// 前景精灵轨迹补间参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MotionBridgeConfig {
    /// 相对背景板的 RGB 差异阈值（0..255，推荐 16.0–28.0）。
    #[serde(default = "default_diff_thresh")]
    pub diff_thresh: f32,
    /// 软羽化半径（像素，推荐 2..4）。
    #[serde(default = "default_feather_px")]
    pub feather_px: u32,
    /// 每对相邻关键帧之间生成的过渡帧数。
    #[serde(default = "default_n_between")]
    pub n_between: usize,
    /// 奔跑起伏幅度（像素，0 表示无额外起伏）。
    #[serde(default = "default_stride_bob")]
    pub stride_bob_px: f32,
    /// 单段过渡内的步频周期数（如 2.0 表示两步起伏）。
    #[serde(default = "default_stride_freq")]
    pub stride_freq: f32,
    /// 向前奔跑的轻微前倾角（度，仅在大水平位移时生效）。
    #[serde(default)]
    pub lean_deg: f32,
    /// 是否使用 smoothstep 缓入缓出。
    #[serde(default = "default_true")]
    pub ease_in_out: bool,
}

fn default_diff_thresh() -> f32 {
    20.0
}
fn default_feather_px() -> u32 {
    2
}
fn default_n_between() -> usize {
    18
}
fn default_stride_bob() -> f32 {
    4.5
}
fn default_stride_freq() -> f32 {
    2.0
}
fn default_true() -> bool {
    true
}

impl Default for MotionBridgeConfig {
    fn default() -> Self {
        Self {
            diff_thresh: default_diff_thresh(),
            feather_px: default_feather_px(),
            n_between: default_n_between(),
            stride_bob_px: default_stride_bob(),
            stride_freq: default_stride_freq(),
            lean_deg: 0.0,
            ease_in_out: true,
        }
    }
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// 相对于锁定背景板 `bg_rgba`，从 `frame_rgba` 自动提取运动前景精灵。
pub fn extract_foreground_sprite(
    frame_rgba: &[u8],
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    diff_thresh: f32,
    feather_px: u32,
) -> Option<ForegroundSprite> {
    let n = (w as usize) * (h as usize);
    if frame_rgba.len() < n * 4 || bg_rgba.len() < n * 4 || w == 0 || h == 0 {
        return None;
    }

    let mut mask = vec![0.0f32; n];
    let hi = (diff_thresh * 1.9).max(diff_thresh + 6.0);
    for i in 0..n {
        let p = i * 4;
        let dr = (frame_rgba[p] as f32 - bg_rgba[p] as f32).abs();
        let dg = (frame_rgba[p + 1] as f32 - bg_rgba[p + 1] as f32).abs();
        let db = (frame_rgba[p + 2] as f32 - bg_rgba[p + 2] as f32).abs();
        let d = dr.max(dg).max(db) * 0.55 + (dr + dg + db) * 0.15;
        if d > diff_thresh {
            mask[i] = ((d - diff_thresh) / (hi - diff_thresh)).clamp(0.0, 1.0);
        }
    }

    // 简单 3×3 膨胀填补细微内部孔洞，避免角色衣服内部出现透孔
    let mut dil = vec![0.0f32; n];
    for y in 0..h {
        let y0 = y.saturating_sub(1);
        let y1 = (y + 1).min(h - 1);
        for x in 0..w {
            let x0 = x.saturating_sub(1);
            let x1 = (x + 1).min(w - 1);
            let mut m = 0.0f32;
            for ny in y0..=y1 {
                let row = (ny * w) as usize;
                for nx in x0..=x1 {
                    let v = mask[row + nx as usize];
                    if v > m {
                        m = v;
                    }
                }
            }
            dil[(y * w + x) as usize] = m;
        }
    }

    // 可选轻量盒式羽化
    let alpha_map = if feather_px > 0 {
        let r = feather_px.min(6) as i32;
        let mut out = vec![0.0f32; n];
        for y in 0..h as i32 {
            let y0 = (y - r).max(0);
            let y1 = (y + r).min(h as i32 - 1);
            for x in 0..w as i32 {
                let x0 = (x - r).max(0);
                let x1 = (x + r).min(w as i32 - 1);
                let mut sum = 0.0f32;
                let mut cnt = 0.0f32;
                for ny in y0..=y1 {
                    let row = (ny as u32 * w) as usize;
                    for nx in x0..=x1 {
                        sum += dil[row + nx as usize];
                        cnt += 1.0;
                    }
                }
                out[(y as u32 * w + x as u32) as usize] = if cnt > 0.0 { sum / cnt } else { 0.0 };
            }
        }
        out
    } else {
        dil
    };

    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut sum_w = 0.0f64;
    let mut sum_x = 0.0f64;
    let mut sum_y = 0.0f64;
    let mut has_any = false;

    for y in 0..h {
        let row = (y * w) as usize;
        for x in 0..w {
            let a = alpha_map[row + x as usize];
            if a > 0.08 {
                has_any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                let wa = a as f64;
                sum_w += wa;
                sum_x += wa * x as f64;
                sum_y += wa * y as f64;
            }
        }
    }

    if !has_any || sum_w < 8.0 {
        return None;
    }

    let cw = (max_x - min_x + 1).max(1);
    let ch = (max_y - min_y + 1).max(1);
    let mut rgba = vec![0u8; (cw * ch * 4) as usize];
    for cy in 0..ch {
        let sy = min_y + cy;
        for cx in 0..cw {
            let sx = min_x + cx;
            let si = (sy * w + sx) as usize;
            let di = (cy * cw + cx) as usize * 4;
            let a = (alpha_map[si] * 255.0).round().clamp(0.0, 255.0) as u8;
            rgba[di] = frame_rgba[si * 4];
            rgba[di + 1] = frame_rgba[si * 4 + 1];
            rgba[di + 2] = frame_rgba[si * 4 + 2];
            rgba[di + 3] = a;
        }
    }

    Some(ForegroundSprite {
        rgba,
        width: cw,
        height: ch,
        x0: min_x,
        y0: min_y,
        cx: (sum_x / sum_w) as f32,
        cy: (sum_y / sum_w) as f32,
        mass: sum_w as f32,
    })
}

/// 将精灵以指定中心 `(dst_cx, dst_cy)`、缩放 `(sx, sy)`、旋转 `rot_deg` 与不透明度 `opacity`
/// 双线性采样叠加到目标 RGBA 画布上。
fn composite_sprite_transformed(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    sp: &ForegroundSprite,
    dst_cx: f32,
    dst_cy: f32,
    scale_x: f32,
    scale_y: f32,
    rot_deg: f32,
    opacity: f32,
) {
    if opacity <= 0.002 || scale_x.abs() < 1e-3 || scale_y.abs() < 1e-3 {
        return;
    }
    let op = opacity.clamp(0.0, 1.0);
    let rad = rot_deg.to_radians();
    let cos_r = rad.cos();
    let sin_r = rad.sin();
    let inv_sx = 1.0 / scale_x;
    let inv_sy = 1.0 / scale_y;

    let scx = sp.cx - sp.x0 as f32;
    let scy = sp.cy - sp.y0 as f32;

    // 估算输出包围盒以减少遍历
    let hw = (sp.width as f32 * scale_x.abs()).max(1.0);
    let hh = (sp.height as f32 * scale_y.abs()).max(1.0);
    let rad_bound = (hw * hw + hh * hh).sqrt() * 0.65 + 4.0;
    let bx0 = (dst_cx - rad_bound).floor().max(0.0) as u32;
    let by0 = (dst_cy - rad_bound).floor().max(0.0) as u32;
    let bx1 = (dst_cx + rad_bound).ceil().min(dst_w as f32 - 1.0).max(0.0) as u32;
    let by1 = (dst_cy + rad_bound).ceil().min(dst_h as f32 - 1.0).max(0.0) as u32;

    let sw_i = sp.width as i32;
    let sh_i = sp.height as i32;

    for y in by0..=by1 {
        let dy = y as f32 - dst_cy;
        for x in bx0..=bx1 {
            let dx = x as f32 - dst_cx;
            // 逆旋转 + 逆缩放回到精灵局部坐标
            let lx = (dx * cos_r + dy * sin_r) * inv_sx + scx;
            let ly = (-dx * sin_r + dy * cos_r) * inv_sy + scy;
            if lx < 0.0 || ly < 0.0 || lx > (sw_i - 1) as f32 || ly > (sh_i - 1) as f32 {
                continue;
            }
            let x0 = lx.floor() as i32;
            let y0 = ly.floor() as i32;
            let x1 = (x0 + 1).min(sw_i - 1);
            let y1 = (y0 + 1).min(sh_i - 1);
            let fx = lx - x0 as f32;
            let fy = ly - y0 as f32;

            let idx00 = ((y0 * sw_i + x0) * 4) as usize;
            let idx10 = ((y0 * sw_i + x1) * 4) as usize;
            let idx01 = ((y1 * sw_i + x0) * 4) as usize;
            let idx11 = ((y1 * sw_i + x1) * 4) as usize;

            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            let a = (sp.rgba[idx00 + 3] as f32 * w00
                + sp.rgba[idx10 + 3] as f32 * w10
                + sp.rgba[idx01 + 3] as f32 * w01
                + sp.rgba[idx11 + 3] as f32 * w11)
                / 255.0
                * op;
            if a <= 0.004 {
                continue;
            }
            let r = sp.rgba[idx00] as f32 * w00
                + sp.rgba[idx10] as f32 * w10
                + sp.rgba[idx01] as f32 * w01
                + sp.rgba[idx11] as f32 * w11;
            let g = sp.rgba[idx00 + 1] as f32 * w00
                + sp.rgba[idx10 + 1] as f32 * w10
                + sp.rgba[idx01 + 1] as f32 * w01
                + sp.rgba[idx11 + 1] as f32 * w11;
            let b = sp.rgba[idx00 + 2] as f32 * w00
                + sp.rgba[idx10 + 2] as f32 * w10
                + sp.rgba[idx01 + 2] as f32 * w01
                + sp.rgba[idx11 + 2] as f32 * w11;

            let di = ((y * dst_w + x) * 4) as usize;
            let inv_a = 1.0 - a;
            dst[di] = (r * a + dst[di] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[di + 1] = (g * a + dst[di + 1] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[di + 2] = (b * a + dst[di + 2] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[di + 3] = 255;
        }
    }
}

/// 在两个前景精灵之间生成 `n_between` 帧**质心对齐、零分身重影**的过渡画面。
pub fn interpolate_sprite_bridge(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    sp_a: &ForegroundSprite,
    sp_b: &ForegroundSprite,
    cfg: &MotionBridgeConfig,
) -> Vec<Vec<u8>> {
    let mut frames = Vec::with_capacity(cfg.n_between);
    let dist_x = sp_b.cx - sp_a.cx;
    let dist_all = (dist_x * dist_x + (sp_b.cy - sp_a.cy) * (sp_b.cy - sp_a.cy)).sqrt();

    // 按精灵高度比例估算相对透视缩放（远离镜头时平滑缩小，避免跳变）
    let h_ratio = (sp_b.height as f32 / sp_a.height.max(1) as f32).clamp(0.25, 4.0);
    let lean_sign = if dist_x.abs() > 16.0 {
        dist_x.signum()
    } else {
        0.0
    };

    for k in 1..=cfg.n_between {
        let raw_t = k as f32 / (cfg.n_between + 1) as f32;
        let t = if cfg.ease_in_out {
            smoothstep(raw_t)
        } else {
            raw_t
        };

        // 共享运动质心：A 和 B 始终叠加在同一位置上，彻底杜绝原地双影
        let cx = sp_a.cx + (sp_b.cx - sp_a.cx) * t;
        let bob = if dist_all > 18.0 && cfg.stride_bob_px > 0.0 {
            -cfg.stride_bob_px * (std::f32::consts::PI * cfg.stride_freq * raw_t).sin().abs()
        } else {
            0.0
        };
        let cy = sp_a.cy + (sp_b.cy - sp_a.cy) * t + bob;

        // 统一过渡缩放：A 从 1.0 平滑过渡到 h_ratio，B 从 1/h_ratio 平滑过渡到 1.0
        let scale_a = 1.0 + (h_ratio - 1.0) * t;
        let scale_b = (1.0 / h_ratio) + (1.0 - 1.0 / h_ratio) * t;
        let rot = lean_sign * cfg.lean_deg * (std::f32::consts::PI * raw_t).sin();

        let mut canvas = bg_rgba.to_vec();
        // 先画弱权重的一方，再画强权重的一方，保证主体始终饱满清晰
        if t < 0.5 {
            composite_sprite_transformed(&mut canvas, w, h, sp_b, cx, cy, scale_b, scale_b, rot, t);
            composite_sprite_transformed(&mut canvas, w, h, sp_a, cx, cy, scale_a, scale_a, rot, 1.0 - t);
        } else {
            composite_sprite_transformed(&mut canvas, w, h, sp_a, cx, cy, scale_a, scale_a, rot, 1.0 - t);
            composite_sprite_transformed(&mut canvas, w, h, sp_b, cx, cy, scale_b, scale_b, rot, t);
        }
        frames.push(canvas);
    }
    frames
}

/// 批量将一系列同背景关键帧转化为质心对齐的连续帧序列。
pub fn build_sprite_bridge_sequence(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    keyframes: &[&[u8]],
    cfg: &MotionBridgeConfig,
) -> Vec<Vec<u8>> {
    if keyframes.is_empty() {
        return Vec::new();
    }
    if keyframes.len() == 1 {
        return vec![keyframes[0].to_vec()];
    }

    let sprites: Vec<Option<ForegroundSprite>> = keyframes
        .iter()
        .map(|kf| extract_foreground_sprite(kf, bg_rgba, w, h, cfg.diff_thresh, cfg.feather_px))
        .collect();

    let mut out = Vec::new();
    for i in 0..keyframes.len() - 1 {
        out.push(keyframes[i].to_vec());
        if let (Some(sa), Some(sb)) = (&sprites[i], &sprites[i + 1]) {
            out.extend(interpolate_sprite_bridge(bg_rgba, w, h, sa, sb, cfg));
        }
    }
    out.push(keyframes[keyframes.len() - 1].to_vec());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_solid(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for px in buf.chunks_exact_mut(4) {
            px[0] = rgb[0];
            px[1] = rgb[1];
            px[2] = rgb[2];
            px[3] = 255;
        }
        buf
    }

    fn draw_rect(buf: &mut [u8], w: u32, x0: u32, y0: u32, x1: u32, y1: u32, rgb: [u8; 3]) {
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * w + x) * 4) as usize;
                buf[i] = rgb[0];
                buf[i + 1] = rgb[1];
                buf[i + 2] = rgb[2];
                buf[i + 3] = 255;
            }
        }
    }

    #[test]
    fn sprite_bridge_keeps_single_centered_subject_without_double_ghost() {
        let (w, h) = (160u32, 90u32);
        let bg = make_solid(w, h, [100, 160, 220]);
        let mut kf_a = bg.clone();
        let mut kf_b = bg.clone();
        // 角色在 A 中位于左侧 x=20..36，在 B 中大幅移动到右侧 x=116..132
        draw_rect(&mut kf_a, w, 20, 30, 36, 70, [220, 60, 60]);
        draw_rect(&mut kf_b, w, 116, 30, 132, 70, [60, 200, 90]);

        let sa = extract_foreground_sprite(&kf_a, &bg, w, h, 18.0, 1).expect("sprite A");
        let sb = extract_foreground_sprite(&kf_b, &bg, w, h, 18.0, 1).expect("sprite B");
        assert!((sa.cx - 27.5).abs() < 2.0, "sa.cx={}", sa.cx);
        assert!((sb.cx - 123.5).abs() < 2.0, "sb.cx={}", sb.cx);

        let cfg = MotionBridgeConfig {
            n_between: 3,
            stride_bob_px: 0.0,
            ..Default::default()
        };
        let mids = interpolate_sprite_bridge(&bg, w, h, &sa, &sb, &cfg);
        assert_eq!(mids.len(), 3);
        // 中间帧 t=0.5 应只在中心 x≈75 处有一个角色，A/B 原位置必须完全恢复干净背景！
        let mid = &mids[1];
        let p_left = ((50 * w + 28) * 4) as usize;
        let p_right = ((50 * w + 124) * 4) as usize;
        let p_center = ((50 * w + 75) * 4) as usize;
        assert!((mid[p_left] as i32 - 100).abs() < 4, "left bg leaked: {:?}", &mid[p_left..p_left + 3]);
        assert!((mid[p_right] as i32 - 100).abs() < 4, "right bg leaked: {:?}", &mid[p_right..p_right + 3]);
        assert!(mid[p_center] != 100 || mid[p_center + 1] != 160, "missing centered subject");
    }
}
