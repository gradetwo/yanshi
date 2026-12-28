//! 前景精灵多连通域追踪补间（`motion_bridge`）。
//!
//! 解决大跨度关键帧（如角色从画面左侧跑向右侧小屋、草帽飞离身体等）在传统稠密光流
//! （DIS/Farneback）或直接透明度叠化时出现「双人分身重影 / 鬼影 / 质心被飞帽拉偏」的问题：
//! 1. 相对锁定背景板（`bg_rgba`）自动提取所有显著运动前景连通域（`extract_foreground_components`），
//!    过滤草屑等微小噪点；
//! 2. 插值时按连通域**独立配对追踪**（身体追身体、飞帽追飞帽），各自沿着共享轨迹中点 `(cx_t, cy_t)`
//!    同步平移/缩放后再融合，静止背景像素保持 100% 锐利锁定；
//! 3. 叠加自然奔跑起伏（`stride_bob_px`）与轻微前倾（`lean_deg`）。

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// 从锁定背景上自动提取的单个运动前景精灵。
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
    /// 有效前景像素面积（用于过滤噪点与估算缩放）。
    pub mass: f32,
}

/// 前景精灵轨迹补间参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MotionBridgeConfig {
    /// 相对背景板的 RGB 差异阈值（0..255，推荐 20.0–30.0）。
    #[serde(default = "default_diff_thresh")]
    pub diff_thresh: f32,
    /// 软羽化半径（像素，推荐 1..3）。
    #[serde(default = "default_feather_px")]
    pub feather_px: u32,
    /// 最小有效连通域像素面积（过滤草屑噪点，默认 180）。
    #[serde(default = "default_min_area")]
    pub min_component_area: usize,
    /// 最多保留的独立运动连通域数量（如 身体+飞帽+阴影 -> 4）。
    #[serde(default = "default_max_components")]
    pub max_components: usize,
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
    22.0
}
fn default_feather_px() -> u32 {
    2
}
fn default_min_area() -> usize {
    180
}
fn default_max_components() -> usize {
    4
}
fn default_n_between() -> usize {
    20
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
            min_component_area: default_min_area(),
            max_components: default_max_components(),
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

fn build_diff_alpha(
    frame_rgba: &[u8],
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    diff_thresh: f32,
    feather_px: u32,
) -> Vec<f32> {
    let n = (w as usize) * (h as usize);
    let mut mask = vec![0.0f32; n];
    let hi = (diff_thresh * 1.9).max(diff_thresh + 8.0);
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

    // 3×3 膨胀填补角色衣服内部细小孔洞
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

    if feather_px == 0 {
        return dil;
    }

    let r = feather_px.min(5) as i32;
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
}

/// 提取所有显著运动前景连通域（按面积降序排列），自动过滤微小草屑噪点。
pub fn extract_foreground_components(
    frame_rgba: &[u8],
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    diff_thresh: f32,
    feather_px: u32,
    min_area: usize,
    max_components: usize,
) -> Vec<ForegroundSprite> {
    let n = (w as usize) * (h as usize);
    if frame_rgba.len() < n * 4 || bg_rgba.len() < n * 4 || w == 0 || h == 0 {
        return Vec::new();
    }

    let alpha_map = build_diff_alpha(frame_rgba, bg_rgba, w, h, diff_thresh, feather_px);
    let mut visited = vec![false; n];
    let mut components: Vec<ForegroundSprite> = Vec::new();
    let mut q: VecDeque<usize> = VecDeque::new();

    for y in 0..h {
        for x in 0..w {
            let start = (y * w + x) as usize;
            if visited[start] || alpha_map[start] <= 0.14 {
                continue;
            }
            visited[start] = true;
            q.clear();
            q.push_back(start);

            let mut pixels: Vec<usize> = Vec::new();
            let mut min_x = x;
            let mut min_y = y;
            let mut max_x = x;
            let mut max_y = y;
            let mut sum_w = 0.0f64;
            let mut sum_x = 0.0f64;
            let mut sum_y = 0.0f64;

            while let Some(idx) = q.pop_front() {
                pixels.push(idx);
                let py = (idx as u32) / w;
                let px = (idx as u32) % w;
                let wa = alpha_map[idx] as f64;
                sum_w += wa;
                sum_x += wa * px as f64;
                sum_y += wa * py as f64;
                min_x = min_x.min(px);
                min_y = min_y.min(py);
                max_x = max_x.max(px);
                max_y = max_y.max(py);

                let ny0 = py.saturating_sub(1);
                let ny1 = (py + 1).min(h - 1);
                let nx0 = px.saturating_sub(1);
                let nx1 = (px + 1).min(w - 1);
                for ny in ny0..=ny1 {
                    let row = (ny * w) as usize;
                    for nx in nx0..=nx1 {
                        let ni = row + nx as usize;
                        if !visited[ni] && alpha_map[ni] > 0.10 {
                            visited[ni] = true;
                            q.push_back(ni);
                        }
                    }
                }
            }

            if pixels.len() < min_area || sum_w < 8.0 {
                continue;
            }

            let cw = (max_x - min_x + 1).max(1);
            let ch = (max_y - min_y + 1).max(1);
            let mut rgba = vec![0u8; (cw * ch * 4) as usize];
            for &idx in &pixels {
                let sy = (idx as u32) / w;
                let sx = (idx as u32) % w;
                let cy = sy - min_y;
                let cx = sx - min_x;
                let di = (cy * cw + cx) as usize * 4;
                let a = (alpha_map[idx] * 255.0).round().clamp(0.0, 255.0) as u8;
                rgba[di] = frame_rgba[idx * 4];
                rgba[di + 1] = frame_rgba[idx * 4 + 1];
                rgba[di + 2] = frame_rgba[idx * 4 + 2];
                rgba[di + 3] = a;
            }

            components.push(ForegroundSprite {
                rgba,
                width: cw,
                height: ch,
                x0: min_x,
                y0: min_y,
                cx: (sum_x / sum_w) as f32,
                cy: (sum_y / sum_w) as f32,
                mass: sum_w as f32,
            });
        }
    }

    components.sort_by(|a, b| b.mass.partial_cmp(&a.mass).unwrap_or(std::cmp::Ordering::Equal));
    components.truncate(max_components.max(1));
    components
}

/// 兼容单主体接口：返回面积最大的那个运动前景精灵。
pub fn extract_foreground_sprite(
    frame_rgba: &[u8],
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    diff_thresh: f32,
    feather_px: u32,
) -> Option<ForegroundSprite> {
    extract_foreground_components(frame_rgba, bg_rgba, w, h, diff_thresh, feather_px, 40, 1)
        .into_iter()
        .next()
}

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

/// 在两个单主体精灵之间生成 `n_between` 帧**质心对齐、零分身重影**的过渡画面。
pub fn interpolate_sprite_bridge(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    sp_a: &ForegroundSprite,
    sp_b: &ForegroundSprite,
    cfg: &MotionBridgeConfig,
) -> Vec<Vec<u8>> {
    interpolate_multi_sprite_bridge(
        bg_rgba,
        w,
        h,
        std::slice::from_ref(sp_a),
        std::slice::from_ref(sp_b),
        cfg,
    )
}

/// 多连通域独立配对追踪补间（身体追身体、飞帽追飞帽）。
/// 按面积降序优先配对共享运动主体，未配对的临时部件（如刚起飞或落地的草帽）在自身位置平滑淡入/淡出。
pub fn interpolate_multi_sprite_bridge(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    comps_a: &[ForegroundSprite],
    comps_b: &[ForegroundSprite],
    cfg: &MotionBridgeConfig,
) -> Vec<Vec<u8>> {
    let mut frames = Vec::with_capacity(cfg.n_between);
    // Greedy pairing: always pair primary body (#0 -> #0), then match remaining components
    // by spatial proximity & area similarity to avoid false cross-region swaps.
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut used_a = vec![false; comps_a.len()];
    let mut used_b = vec![false; comps_b.len()];
    if !comps_a.is_empty() && !comps_b.is_empty() {
        pairs.push((0, 0));
        used_a[0] = true;
        used_b[0] = true;
    }
    for ia in 1..comps_a.len() {
        let mut best: Option<(usize, f32)> = None;
        for ib in 1..comps_b.len() {
            if used_b[ib] {
                continue;
            }
            let sa = &comps_a[ia];
            let sb = &comps_b[ib];
            let mass_ratio = (sa.mass.min(sb.mass)) / (sa.mass.max(sb.mass).max(1.0));
            if mass_ratio < 0.30 {
                continue;
            }
            let dist = ((sa.cx - sb.cx).powi(2) + (sa.cy - sb.cy).powi(2)).sqrt();
            if dist > 260.0 {
                continue;
            }
            let cost = dist * (1.5 - mass_ratio);
            if best.map_or(true, |(_, bc)| cost < bc) {
                best = Some((ib, cost));
            }
        }
        if let Some((ib, _)) = best {
            pairs.push((ia, ib));
            used_a[ia] = true;
            used_b[ib] = true;
        }
    }

    for k in 1..=cfg.n_between {
        let raw_t = k as f32 / (cfg.n_between + 1) as f32;
        let t = if cfg.ease_in_out {
            smoothstep(raw_t)
        } else {
            raw_t
        };

        let mut canvas = bg_rgba.to_vec();

        // 1. 先绘制次要配对部件（如飞帽），再绘制主主体（确保角色身体层次清晰）
        for (p_idx, &(ia, ib)) in pairs.iter().enumerate().rev() {
            let sp_a = &comps_a[ia];
            let sp_b = &comps_b[ib];
            let dist_x = sp_b.cx - sp_a.cx;
            let dist_all = (dist_x * dist_x + (sp_b.cy - sp_a.cy) * (sp_b.cy - sp_a.cy)).sqrt();
            let h_ratio = (sp_b.height as f32 / sp_a.height.max(1) as f32).clamp(0.25, 4.0);
            let lean_sign = if dist_x.abs() > 16.0 {
                dist_x.signum()
            } else {
                0.0
            };
            let bob = if dist_all > 18.0 && cfg.stride_bob_px > 0.0 && p_idx == 0 {
                -cfg.stride_bob_px * (std::f32::consts::PI * cfg.stride_freq * raw_t).sin().abs()
            } else {
                0.0
            };

            let cx = sp_a.cx + (sp_b.cx - sp_a.cx) * t;
            let cy = sp_a.cy + (sp_b.cy - sp_a.cy) * t + bob;
            let scale_a = 1.0 + (h_ratio - 1.0) * t;
            let scale_b = (1.0 / h_ratio) + (1.0 - 1.0 / h_ratio) * t;
            let rot = if p_idx == 0 {
                lean_sign * cfg.lean_deg * (std::f32::consts::PI * raw_t).sin()
            } else {
                lean_sign * 14.0 * (std::f32::consts::PI * raw_t).sin()
            };

            if t < 0.5 {
                composite_sprite_transformed(&mut canvas, w, h, sp_b, cx, cy, scale_b, scale_b, rot, t);
                composite_sprite_transformed(&mut canvas, w, h, sp_a, cx, cy, scale_a, scale_a, rot, 1.0 - t);
            } else {
                composite_sprite_transformed(&mut canvas, w, h, sp_a, cx, cy, scale_a, scale_a, rot, 1.0 - t);
                composite_sprite_transformed(&mut canvas, w, h, sp_b, cx, cy, scale_b, scale_b, rot, t);
            }
        }

        // 2. 处理未配对的临时连通域（A 中独有则渐出，B 中独有则渐入）
        for (ia, sp_a) in comps_a.iter().enumerate() {
            if !used_a[ia] {
                composite_sprite_transformed(&mut canvas, w, h, sp_a, sp_a.cx, sp_a.cy, 1.0, 1.0, 0.0, 1.0 - t);
            }
        }
        for (ib, sp_b) in comps_b.iter().enumerate() {
            if !used_b[ib] {
                composite_sprite_transformed(&mut canvas, w, h, sp_b, sp_b.cx, sp_b.cy, 1.0, 1.0, 0.0, t);
            }
        }

        frames.push(canvas);
    }
    frames
}

/// 批量将一系列同背景关键帧转化为多连通域独立对齐的连续帧序列。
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

    let comps: Vec<Vec<ForegroundSprite>> = keyframes
        .iter()
        .map(|kf| {
            extract_foreground_components(
                kf,
                bg_rgba,
                w,
                h,
                cfg.diff_thresh,
                cfg.feather_px,
                cfg.min_component_area,
                cfg.max_components,
            )
        })
        .collect();

    let mut out = Vec::new();
    for i in 0..keyframes.len() - 1 {
        out.push(keyframes[i].to_vec());
        if !comps[i].is_empty() && !comps[i + 1].is_empty() {
            out.extend(interpolate_multi_sprite_bridge(bg_rgba, w, h, &comps[i], &comps[i + 1], cfg));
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
        draw_rect(&mut kf_a, w, 20, 30, 36, 70, [220, 60, 60]);
        draw_rect(&mut kf_b, w, 116, 30, 132, 70, [60, 200, 90]);

        let sa = extract_foreground_sprite(&kf_a, &bg, w, h, 20.0, 1).expect("sprite A");
        let sb = extract_foreground_sprite(&kf_b, &bg, w, h, 20.0, 1).expect("sprite B");
        assert!((sa.cx - 27.5).abs() < 2.0, "sa.cx={}", sa.cx);
        assert!((sb.cx - 123.5).abs() < 2.0, "sb.cx={}", sb.cx);

        let cfg = MotionBridgeConfig {
            n_between: 3,
            stride_bob_px: 0.0,
            ..Default::default()
        };
        let mids = interpolate_sprite_bridge(&bg, w, h, &sa, &sb, &cfg);
        assert_eq!(mids.len(), 3);
        let mid = &mids[1];
        let p_left = ((50 * w + 28) * 4) as usize;
        let p_right = ((50 * w + 124) * 4) as usize;
        let p_center = ((50 * w + 75) * 4) as usize;
        assert!((mid[p_left] as i32 - 100).abs() < 4);
        assert!((mid[p_right] as i32 - 100).abs() < 4);
        assert!(mid[p_center] != 100 || mid[p_center + 1] != 160);
    }

    #[test]
    fn multi_component_tracks_body_and_flying_hat_independently_and_filters_speckles() {
        let (w, h) = (180u32, 100u32);
        let bg = make_solid(w, h, [110, 170, 230]);
        let mut kf_a = bg.clone();
        let mut kf_b = bg.clone();
        // 大主体（身体）
        draw_rect(&mut kf_a, w, 20, 40, 40, 80, [70, 120, 210]);
        draw_rect(&mut kf_b, w, 100, 40, 120, 80, [70, 120, 210]);
        // 第二大部件（飞帽）
        draw_rect(&mut kf_a, w, 46, 18, 60, 28, [230, 190, 90]);
        draw_rect(&mut kf_b, w, 134, 10, 148, 20, [230, 190, 90]);
        // 微小噪点（必须被 min_component_area 过滤）
        draw_rect(&mut kf_a, w, 5, 5, 7, 7, [255, 255, 255]);

        let ca = extract_foreground_components(&kf_a, &bg, w, h, 20.0, 0, 50, 4);
        let cb = extract_foreground_components(&kf_b, &bg, w, h, 20.0, 0, 50, 4);
        assert_eq!(ca.len(), 2, "expected body + hat without speckle");
        assert_eq!(cb.len(), 2, "expected body + hat");
        // 最大的一定是身体
        assert!(ca[0].mass > ca[1].mass);
        assert!((ca[0].cx - 29.5).abs() < 2.0);
        assert!((ca[1].cx - 52.5).abs() < 2.0);

        let cfg = MotionBridgeConfig {
            n_between: 1,
            stride_bob_px: 0.0,
            lean_deg: 0.0,
            ..Default::default()
        };
        let mids = interpolate_multi_sprite_bridge(&bg, w, h, &ca, &cb, &cfg);
        assert_eq!(mids.len(), 1);
        let mid = &mids[0];
        // 中间帧身体应位于 x≈70, y≈60；飞帽应位于 x≈97, y≈19
        let p_body = ((60 * w + 70) * 4) as usize;
        let p_hat = ((19 * w + 97) * 4) as usize;
        assert!(mid[p_body + 2] > 180 && mid[p_body] < 100, "body missing at center: {:?}", &mid[p_body..p_body+3]);
        assert!(mid[p_hat] > 190 && mid[p_hat + 1] > 160 && mid[p_hat + 2] < 130, "hat missing at center: {:?}", &mid[p_hat..p_hat+3]);
    }
}
