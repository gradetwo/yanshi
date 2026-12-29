//! 2.5D 透视投影（单应性变换）、2D 网格自由变形（Mesh Warp）、体积光柱（Tyndall God Rays）与自定义贴图粒子。

use serde::{Deserialize, Serialize};

use crate::keyframe::Easing;
use crate::media::LoadedRgba;

/// 2.5D 卡片透视投影配置。
///
/// 支持两种方式：
/// 1. 直观 3D 欧拉角（`pitch_deg` 俯仰、`yaw_deg` 偏航、`roll_deg` 滚转、`focal_length` 焦距）；
/// 2. 显式四角归一化偏移 `corner_offsets`（顺时针 `[TL, TR, BR, BL]`，单位像素）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerspectiveQuad {
    /// 俯仰角（绕 X 轴，度；正值向后倾倒，如俯拍走廊/倾斜漫画纸）。
    #[serde(default)]
    pub pitch_deg: f32,
    /// 偏航角（绕 Y 轴，度；正值向右转，如斜角摩天楼/侧视招式字）。
    #[serde(default)]
    pub yaw_deg: f32,
    /// 平面滚转角（绕 Z 轴，度）。
    #[serde(default)]
    pub roll_deg: f32,
    /// 虚拟焦距（像素，默认 900.0；越小广角透视越夸张）。
    #[serde(default = "default_focal_length")]
    pub focal_length: f32,
    /// 透视轴心归一化 X（0..1，默认 0.5）。
    #[serde(default = "default_half")]
    pub anchor_x: f32,
    /// 透视轴心归一化 Y（0..1，默认 0.5）。
    #[serde(default = "default_half")]
    pub anchor_y: f32,
    /// 可选显式四角像素偏移 `[TL, TR, BR, BL]`（若非 None 则直接覆盖欧拉角计算）。
    #[serde(default)]
    pub corner_offsets: Option<[[f32; 2]; 4]>,
}

fn default_focal_length() -> f32 {
    900.0
}
fn default_half() -> f32 {
    0.5
}

impl Default for PerspectiveQuad {
    fn default() -> Self {
        Self {
            pitch_deg: 0.0,
            yaw_deg: 0.0,
            roll_deg: 0.0,
            focal_length: 900.0,
            anchor_x: 0.5,
            anchor_y: 0.5,
            corner_offsets: None,
        }
    }
}

/// 2D 网格自由变形关键帧（控制点数量 = `(cols + 1) * (rows + 1)`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshWarpKeyframe {
    pub frame: f32,
    /// 每个网格控制点的 `[dx, dy]` 像素位移，按行主序排列。
    pub offsets: Vec<[f32; 2]>,
    #[serde(default)]
    pub easing: Easing,
}

/// 2D 网格自由变形（适合角色披风/头发飘动、夸张透视拉伸、肌肉蓄力与液化弯曲）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshWarp {
    /// 横向网格分格数（>=1，控制点列数 = `cols + 1`）。
    #[serde(default = "default_mesh_dim")]
    pub cols: u32,
    /// 纵向网格分格数（>=1，控制点行数 = `rows + 1`）。
    #[serde(default = "default_mesh_dim")]
    pub rows: u32,
    #[serde(default)]
    pub keyframes: Vec<MeshWarpKeyframe>,
}

fn default_mesh_dim() -> u32 {
    3
}

/// 体积光柱 / 丁达尔光束参数。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VolumetricRaysParams {
    pub origin_x: f32,
    pub origin_y: f32,
    /// 光束主方向角（度，90 = 向下，45 = 向右下）。
    pub angle_deg: f32,
    /// 光束张角（度，如 45.0）。
    pub spread_deg: f32,
    /// 光柱条数（如 7..18）。
    pub ray_count: u32,
    /// 光柱照射长度（像素）。
    pub length: f32,
    pub color: [u8; 4],
    /// 整体亮度倍率（0.1..2.0）。
    pub intensity: f32,
    /// 光柱缓慢呼吸摇曳频率（Hz）。
    pub shimmer_hz: f32,
    /// 光束内漂浮尘埃强度（0..1）。
    pub dust_strength: f32,
    pub seed: u64,
}

/// 求解从目标四角 `dst` 到源四角 `src` 的 3×3 单应性矩阵（用于逆向采样）。
fn solve_homography(src: [[f32; 2]; 4], dst: [[f32; 2]; 4]) -> Option<[f64; 9]> {
    // 8×8 线性方程 A * h = b，其中 h8 = 1.0
    let mut a = [[0.0f64; 9]; 8];
    for i in 0..4 {
        let sx = f64::from(src[i][0]);
        let sy = f64::from(src[i][1]);
        let dx = f64::from(dst[i][0]);
        let dy = f64::from(dst[i][1]);

        let r0 = i * 2;
        a[r0] = [sx, sy, 1.0, 0.0, 0.0, 0.0, -dx * sx, -dx * sy, dx];
        let r1 = i * 2 + 1;
        a[r1] = [0.0, 0.0, 0.0, sx, sy, 1.0, -dy * sx, -dy * sy, dy];
    }

    // 高斯主元消元
    for col in 0..8 {
        let mut pivot = col;
        let mut max_v = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            if row[col].abs() > max_v {
                max_v = row[col].abs();
                pivot = r;
            }
        }
        if max_v < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        let div = a[col][col];
        for c in col..9 {
            a[col][c] /= div;
        }
        for r in 0..8 {
            if r != col {
                let factor = a[r][col];
                if factor.abs() > 1e-15 {
                    for c in col..9 {
                        a[r][c] -= factor * a[col][c];
                    }
                }
            }
        }
    }

    Some([
        a[0][8], a[1][8], a[2][8], a[3][8], a[4][8], a[5][8], a[6][8], a[7][8], 1.0,
    ])
}

/// 预乘 Alpha 双线性采样。
#[inline]
fn sample_bilinear_premul(src: &[u8], w: u32, h: u32, fx: f32, fy: f32) -> [u8; 4] {
    if fx < -0.5 || fy < -0.5 || fx > w as f32 - 0.5 || fy > h as f32 - 0.5 {
        return [0, 0, 0, 0];
    }
    let x0 = fx.floor() as i32;
    let y0 = fy.floor() as i32;
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let mut pr = 0.0f32;
    let mut pg = 0.0f32;
    let mut pb = 0.0f32;
    let mut pa = 0.0f32;
    for dy in 0..=1 {
        let wy = if dy == 0 { 1.0 - ty } else { ty };
        let yy = y0 + dy;
        if yy < 0 || yy >= h as i32 {
            continue;
        }
        for dx in 0..=1 {
            let wx = if dx == 0 { 1.0 - tx } else { tx };
            let xx = x0 + dx;
            if xx < 0 || xx >= w as i32 {
                continue;
            }
            let off = ((yy as u32 * w + xx as u32) * 4) as usize;
            let weight = wx * wy;
            let a = f32::from(src[off + 3]) / 255.0;
            pr += f32::from(src[off]) * a * weight;
            pg += f32::from(src[off + 1]) * a * weight;
            pb += f32::from(src[off + 2]) * a * weight;
            pa += a * weight;
        }
    }
    if pa < 1e-5 {
        return [0, 0, 0, 0];
    }
    [
        (pr / pa).round().clamp(0.0, 255.0) as u8,
        (pg / pa).round().clamp(0.0, 255.0) as u8,
        (pb / pa).round().clamp(0.0, 255.0) as u8,
        (pa * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// 对整张 RGBA8 图层应用 2.5D 透视投影变换。
#[must_use]
pub fn apply_perspective_quad(src: &[u8], w: u32, h: u32, quad: &PerspectiveQuad) -> Vec<u8> {
    if w == 0 || h == 0 || src.len() < (w as usize) * (h as usize) * 4 {
        return src.to_vec();
    }
    let wf = w as f32;
    let hf = h as f32;
    let src_corners = [[0.0, 0.0], [wf, 0.0], [wf, hf], [0.0, hf]];

    let dst_corners = if let Some(offsets) = quad.corner_offsets {
        [
            [src_corners[0][0] + offsets[0][0], src_corners[0][1] + offsets[0][1]],
            [src_corners[1][0] + offsets[1][0], src_corners[1][1] + offsets[1][1]],
            [src_corners[2][0] + offsets[2][0], src_corners[2][1] + offsets[2][1]],
            [src_corners[3][0] + offsets[3][0], src_corners[3][1] + offsets[3][1]],
        ]
    } else {
        let ax = wf * quad.anchor_x;
        let ay = hf * quad.anchor_y;
        let f = quad.focal_length.max(120.0);
        let rx = quad.pitch_deg.to_radians();
        let ry = quad.yaw_deg.to_radians();
        let rz = quad.roll_deg.to_radians();
        let (sx, cx) = rx.sin_cos();
        let (sy, cy) = ry.sin_cos();
        let (sz, cz) = rz.sin_cos();

        let mut out = [[0.0f32; 2]; 4];
        for (i, &[px, py]) in src_corners.iter().enumerate() {
            let x0 = px - ax;
            let y0 = py - ay;
            // Rz
            let x1 = x0 * cz - y0 * sz;
            let y1 = x0 * sz + y0 * cz;
            // Rx (pitch)
            let y2 = y1 * cx;
            let z2 = y1 * sx;
            // Ry (yaw)
            let x3 = x1 * cy + z2 * sy;
            let z3 = -x1 * sy + z2 * cy;
            let denom = (f + z3).max(f * 0.15);
            let scale = f / denom;
            out[i] = [ax + x3 * scale, ay + y2 * scale];
        }
        out
    };

    // 求 dst -> src 逆单应性矩阵
    let Some(h_inv) = solve_homography(dst_corners, src_corners) else {
        return src.to_vec();
    };

    let mut out = vec![0u8; src.len()];
    let min_x = dst_corners
        .iter()
        .map(|p| p[0])
        .fold(f32::INFINITY, f32::min)
        .floor()
        .max(0.0)
        .min(wf) as u32;
    let max_x = dst_corners
        .iter()
        .map(|p| p[0])
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil()
        .max(0.0)
        .min(wf) as u32;
    let min_y = dst_corners
        .iter()
        .map(|p| p[1])
        .fold(f32::INFINITY, f32::min)
        .floor()
        .max(0.0)
        .min(hf) as u32;
    let max_y = dst_corners
        .iter()
        .map(|p| p[1])
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil()
        .max(0.0)
        .min(hf) as u32;
    if min_x >= max_x || min_y >= max_y {
        return out;
    }

    let x_start = min_x as f64 + 0.5;
    let wi = w as usize;
    for y in min_y..max_y {
        let yf = y as f64 + 0.5;
        let mut num_u = h_inv[0] * x_start + h_inv[1] * yf + h_inv[2];
        let mut num_v = h_inv[3] * x_start + h_inv[4] * yf + h_inv[5];
        let mut denom = h_inv[6] * x_start + h_inv[7] * yf + h_inv[8];
        let dst_row = (y as usize) * wi * 4;
        for x in min_x..max_x {
            if denom.abs() >= 1e-9 {
                let inv_d = 1.0 / denom;
                let u = (num_u * inv_d) as f32 - 0.5;
                let v = (num_v * inv_d) as f32 - 0.5;
                if u >= -1.0 && v >= -1.0 && u <= wf && v <= hf {
                    let px = sample_bilinear_premul(src, w, h, u, v);
                    if px[3] > 0 {
                        let off = dst_row + (x as usize) * 4;
                        out[off..off + 4].copy_from_slice(&px);
                    }
                }
            }
            num_u += h_inv[0];
            num_v += h_inv[3];
            denom += h_inv[6];
        }
    }
    out
}

/// 采样指定帧的 2D 网格控制点位移表。
fn sample_mesh_offsets(warp: &MeshWarp, frame: f32) -> Vec<[f32; 2]> {
    let cols = warp.cols.max(1) as usize;
    let rows = warp.rows.max(1) as usize;
    let count = (cols + 1) * (rows + 1);
    if warp.keyframes.is_empty() {
        return vec![[0.0, 0.0]; count];
    }
    let mut sorted: Vec<&MeshWarpKeyframe> = warp.keyframes.iter().collect();
    sorted.sort_by(|a, b| a.frame.total_cmp(&b.frame));

    let pad = |src: &[[f32; 2]]| -> Vec<[f32; 2]> {
        let mut v = vec![[0.0, 0.0]; count];
        for (dst, &s) in v.iter_mut().zip(src.iter()) {
            *dst = s;
        }
        v
    };

    if frame <= sorted[0].frame {
        return pad(&sorted[0].offsets);
    }
    let last = sorted[sorted.len() - 1];
    if frame >= last.frame {
        return pad(&last.offsets);
    }
    for pair in sorted.windows(2) {
        let a = pair[0];
        let b = pair[1];
        if frame >= a.frame && frame <= b.frame {
            let span = (b.frame - a.frame).max(1e-5);
            let t = b.easing.eval(((frame - a.frame) / span).clamp(0.0, 1.0));
            let va = pad(&a.offsets);
            let vb = pad(&b.offsets);
            return va
                .into_iter()
                .zip(vb)
                .map(|([ax, ay], [bx, by])| [ax + (bx - ax) * t, ay + (by - ay) * t])
                .collect();
        }
    }
    vec![[0.0, 0.0]; count]
}

/// 对整张 RGBA8 图层应用 2D 网格自由变形（支持随时间关键帧插值）。
#[must_use]
pub fn apply_mesh_warp(src: &[u8], w: u32, h: u32, warp: &MeshWarp, frame: f32) -> Vec<u8> {
    if warp.keyframes.is_empty() || w == 0 || h == 0 || src.len() < (w as usize) * (h as usize) * 4 {
        return src.to_vec();
    }
    let cols = warp.cols.max(1) as usize;
    let rows = warp.rows.max(1) as usize;
    let offsets = sample_mesh_offsets(warp, frame);
    if offsets.iter().all(|&[dx, dy]| dx.abs() < 1e-3 && dy.abs() < 1e-3) {
        return src.to_vec();
    }

    let stride = cols + 1;
    let wf = (w.max(1) - 1).max(1) as f32;
    let hf = (h.max(1) - 1).max(1) as f32;
    let wi = w as usize;
    let mut out = vec![0u8; src.len()];

    // 预计算水平列索引与 Hermite 权重，避免每行重复计算
    let mut x_lut = Vec::with_capacity(wi);
    let cols_scale = cols as f32 / wf;
    for x in 0..w {
        let u_norm = x as f32 * cols_scale;
        let c0 = (u_norm.floor() as usize).min(cols - 1);
        let tx = (u_norm - c0 as f32).clamp(0.0, 1.0);
        let sx = tx * tx * (3.0 - 2.0 * tx);
        x_lut.push((c0, sx));
    }

    let rows_scale = rows as f32 / hf;
    for y in 0..h {
        let v_norm = y as f32 * rows_scale;
        let r0 = (v_norm.floor() as usize).min(rows - 1);
        let ty = (v_norm - r0 as f32).clamp(0.0, 1.0);
        // 平滑 Hermite 权重避免网格折痕
        let sy = ty * ty * (3.0 - 2.0 * ty);
        let r0_row = r0 * stride;
        let r1_row = (r0 + 1) * stride;
        let yf = y as f32;
        let dst_row = (y as usize) * wi * 4;

        for (x, &(c0, sx)) in x_lut.iter().enumerate() {
            let c1 = c0 + 1;
            let o00 = offsets[r0_row + c0];
            let o10 = offsets[r0_row + c1];
            let o01 = offsets[r1_row + c0];
            let o11 = offsets[r1_row + c1];

            let dx0 = o00[0] + (o10[0] - o00[0]) * sx;
            let dx1 = o01[0] + (o11[0] - o01[0]) * sx;
            let dy0 = o00[1] + (o10[1] - o00[1]) * sx;
            let dy1 = o01[1] + (o11[1] - o01[1]) * sx;

            let dx = dx0 + (dx1 - dx0) * sy;
            let dy = dy0 + (dy1 - dy0) * sy;

            // 逆向位移采样：正向偏移 dx 表示图像向 +dx 移动
            let px = sample_bilinear_premul(src, w, h, x as f32 - dx, yf - dy);
            if px[3] > 0 {
                let off = dst_row + x * 4;
                out[off..off + 4].copy_from_slice(&px);
            }
        }
    }
    out
}

#[inline]
fn hash_u64(mut x: u64) -> f32 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ceb9fe1a85ec53);
    x ^= x >> 33;
    ((x >> 40) as f32) / ((1u32 << 24) as f32)
}

/// 渲染体积光柱（丁达尔光束 + 空气悬浮尘埃），适合逆光暗室、天降神光、领域展开等动漫镜头。
pub fn rasterize_volumetric_rays(
    buf: &mut [u8],
    w: u32,
    h: u32,
    p: &VolumetricRaysParams,
    frame: f32,
    fps: u32,
) {
    let t_sec = frame / fps.max(1) as f32;
    let base_rad = p.angle_deg.to_radians();
    let half_spread = (p.spread_deg.clamp(4.0, 360.0) * 0.5).to_radians();
    let len = p.length.max(32.0);
    let ray_count = p.ray_count.clamp(2, 48);

    // 预生成各条光束的角偏移、宽度与相位
    let mut beams = Vec::with_capacity(ray_count as usize);
    for i in 0..ray_count {
        let u = (i as f32 + 0.5) / ray_count as f32;
        let jitter = (hash_u64(p.seed ^ (u64::from(i) * 0x9e3779b9)) - 0.5) * 0.65 / ray_count as f32;
        let ang_off = ((u + jitter) * 2.0 - 1.0) * half_spread;
        let width_rad = (half_spread / ray_count as f32)
            * (0.65 + 0.9 * hash_u64(p.seed ^ (u64::from(i) * 0x517cc1b7)));
        let phase = hash_u64(p.seed ^ (u64::from(i) * 0x2545f491)) * std::f32::consts::TAU;
        let amp = 0.55 + 0.45 * hash_u64(p.seed ^ (u64::from(i) * 0x94d049bb));
        let shimmer = 0.78 + 0.22 * (t_sec * p.shimmer_hz * std::f32::consts::TAU + phase).sin();
        beams.push((ang_off, width_rad.max(0.01), amp * shimmer));
    }

    let wi = w as usize;
    let hi = h as usize;
    let base_a = (f32::from(p.color[3]) / 255.0) * p.intensity.clamp(0.0, 2.5);
    if wi == 0 || hi == 0 || buf.len() < wi * hi * 4 || base_a <= 1e-4 {
        return;
    }
    let cr_u8 = p.color[0];
    let cg_u8 = p.color[1];
    let cb_u8 = p.color[2];

    // 预计算 1D 角度光束强度查找表，将内循环中最多 48 次 exp() 降至 1 次线性查表
    const ANG_LUT_N: usize = 1024;
    let max_ang = half_spread * 1.15;
    let inv_env_span = 1.0 / (half_spread * 1.05).max(1e-4);
    let mut beam_lut = [0.0f32; ANG_LUT_N];
    for i in 0..ANG_LUT_N {
        let frac = (i as f32) / ((ANG_LUT_N - 1) as f32);
        let diff = (frac * 2.0 - 1.0) * max_ang;
        let t_env = diff.abs() * inv_env_span;
        let env = (1.0 - t_env * t_env).max(0.0);
        let mut beam_sum = 0.14 * env; // 柔和底光雾
        for &(b_ang, b_w, b_amp) in &beams {
            let d_ang = (diff - b_ang) / b_w;
            if d_ang.abs() < 3.0 {
                beam_sum += (-0.5 * d_ang * d_ang).exp() * b_amp * 0.55;
            }
        }
        beam_lut[i] = beam_sum;
    }

    let inv_len = 1.0 / len;
    let len_sq = len * len;
    let lut_scale = ((ANG_LUT_N - 1) as f32) / (2.0 * max_ang).max(1e-5);
    let min_x = (p.origin_x - len).floor().max(0.0).min(w as f32) as u32;
    let max_x = (p.origin_x + len).ceil().max(0.0).min(w as f32) as u32;
    let min_y = (p.origin_y - len).floor().max(0.0).min(h as f32) as u32;
    let max_y = (p.origin_y + len).ceil().max(0.0).min(h as f32) as u32;

    for y in min_y..max_y {
        let dy = y as f32 - p.origin_y;
        let dy2 = dy * dy;
        let dst_row = (y as usize) * wi * 4;
        for x in min_x..max_x {
            let dx = x as f32 - p.origin_x;
            let dist_sq = dx * dx + dy2;
            if dist_sq > len_sq || dist_sq < 1.0 {
                continue;
            }
            let ang = dy.atan2(dx);
            let mut diff = ang - base_rad;
            while diff > std::f32::consts::PI {
                diff -= std::f32::consts::TAU;
            }
            while diff < -std::f32::consts::PI {
                diff += std::f32::consts::TAU;
            }
            if diff.abs() > max_ang {
                continue;
            }

            let dist = dist_sq.sqrt();
            // 径向距离衰减（近光源柔和过渡，远端幂次衰减）
            let d_norm = dist * inv_len;
            let radial = (1.0 - d_norm).powf(1.6) * (dist * (1.0 / 24.0)).min(1.0);
            let lut_f = ((diff + max_ang) * lut_scale).clamp(0.0, (ANG_LUT_N - 1) as f32);
            let idx0 = lut_f as usize;
            let idx1 = (idx0 + 1).min(ANG_LUT_N - 1);
            let frac = lut_f - idx0 as f32;
            let beam_sum = beam_lut[idx0] + (beam_lut[idx1] - beam_lut[idx0]) * frac;

            let alpha = (beam_sum * radial * base_a).clamp(0.0, 1.0);
            if alpha < 0.004 {
                continue;
            }
            let off = dst_row + (x as usize) * 4;
            // 叠加写入透明缓冲，后续由轨道 BlendMode::Add/Screen 合成
            let a_u8 = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            if a_u8 > buf[off + 3] {
                buf[off] = cr_u8;
                buf[off + 1] = cg_u8;
                buf[off + 2] = cb_u8;
                buf[off + 3] = a_u8;
            }
        }
    }

    // 空气尘埃粒子（沿光束缓慢飘浮）
    if p.dust_strength > 0.01 {
        let mote_count = (40.0 * p.dust_strength.clamp(0.0, 1.5)) as u32;
        let wf = w as f32;
        let hf = h as f32;
        for i in 0..mote_count {
            let r1 = hash_u64(p.seed ^ (u64::from(i) * 0x12345679 + 11));
            let r2 = hash_u64(p.seed ^ (u64::from(i) * 0x87654321 + 23));
            let r3 = hash_u64(p.seed ^ (u64::from(i) * 0x31415927 + 37));
            let dist = (0.1 + 0.85 * r1) * len;
            let ang = base_rad + (r2 * 2.0 - 1.0) * half_spread * 0.85;
            let drift_x = (t_sec * (8.0 + 10.0 * r3) + r1 * 12.0).sin() * 14.0;
            let drift_y = -t_sec * (6.0 + 12.0 * r2);
            let mx = p.origin_x + ang.cos() * dist + drift_x;
            let my = p.origin_y + ang.sin() * dist + drift_y;
            let radius = 1.2 + 2.2 * r3;
            if mx + radius < 0.0 || mx - radius >= wf || my + radius < 0.0 || my - radius >= hf {
                continue;
            }
            let fade = (0.45 + 0.55 * (t_sec * 2.5 + r1 * std::f32::consts::TAU).sin()) * p.dust_strength.min(1.0);
            let x0 = (mx - radius - 1.0).floor().max(0.0) as u32;
            let x1 = (mx + radius + 1.0).ceil().min(w.saturating_sub(1) as f32) as u32;
            let y0 = (my - radius - 1.0).floor().max(0.0) as u32;
            let y1 = (my + radius + 1.0).ceil().min(h.saturating_sub(1) as f32) as u32;
            let r_sq = radius * radius;
            let inv_r = 1.0 / radius;
            for yy in y0..=y1 {
                let ddy = yy as f32 - my;
                let ddy2 = ddy * ddy;
                let row = (yy as usize) * wi * 4;
                for xx in x0..=x1 {
                    let ddx = xx as f32 - mx;
                    let dd2 = ddx * ddx + ddy2;
                    if dd2 <= r_sq {
                        let cov = (1.0 - dd2.sqrt() * inv_r).powf(1.5) * fade * 0.85;
                        let off = row + (xx as usize) * 4;
                        let new_a = (f32::from(buf[off + 3]) + cov * 255.0).min(255.0) as u8;
                        buf[off] = cr_u8;
                        buf[off + 1] = cg_u8;
                        buf[off + 2] = cb_u8;
                        buf[off + 3] = new_a;
                    }
                }
            }
        }
    }
}

/// 渲染自定义位图贴图粒子（如飞舞钞票、碎石、火星、树叶、烟雾团）。
#[allow(clippy::too_many_arguments)]
pub fn render_custom_sprite_particles(
    buf: &mut [u8],
    w: u32,
    h: u32,
    sprite: &LoadedRgba,
    seed: u64,
    count: u32,
    min_size: f32,
    max_size: f32,
    speed_px_per_sec: f32,
    drift_x: f32,
    drift_y: f32,
    spin_deg_per_sec: f32,
    region: Option<[f32; 4]>,
    frame: f32,
    fps: u32,
) {
    let t_sec = frame / fps.max(1) as f32;
    let [rx, ry, rw, rh] = region.unwrap_or([0.0, 0.0, w as f32, h as f32]);
    let rw = rw.max(1.0);
    let rh = rh.max(1.0);
    let sp_max = sprite.width.max(sprite.height).max(1) as f32;

    for i in 0..count.min(400) {
        let u0 = hash_u64(seed ^ (u64::from(i) * 0x9e3779b9 + 1));
        let u1 = hash_u64(seed ^ (u64::from(i) * 0x85ebca6b + 2));
        let u2 = hash_u64(seed ^ (u64::from(i) * 0xc2b2ae35 + 3));
        let u3 = hash_u64(seed ^ (u64::from(i) * 0x27d4eb2f + 4));

        let size = min_size.max(4.0) + (max_size.max(min_size) - min_size.max(4.0)) * u2;
        let scale = size / sp_max;
        let vx = drift_x + (u0 - 0.5) * speed_px_per_sec * 0.8;
        let vy = drift_y + (0.4 + 0.6 * u1) * speed_px_per_sec;

        let cx = rx + ((u0 * rw + vx * t_sec + (t_sec * (1.8 + u3) + u1 * std::f32::consts::TAU).sin() * 18.0).rem_euclid(rw + size * 2.0) - size);
        let cy = ry + ((u1 * rh + vy * t_sec).rem_euclid(rh + size * 2.0) - size);
        let rot_rad = (u3 * 360.0 + spin_deg_per_sec * t_sec * (0.5 + u2)).to_radians();
        // 模拟钞票/花瓣翻转的 2.5D 压扁感
        let flip_scale = (0.35 + 0.65 * (t_sec * (2.5 + u0 * 3.0) + u2 * std::f32::consts::TAU).cos().abs()).max(0.25);

        let (sin_r, cos_r) = rot_rad.sin_cos();
        let half_w = sprite.width as f32 * 0.5 * scale;
        let half_h = sprite.height as f32 * 0.5 * scale * flip_scale;
        let bound = (half_w * half_w + half_h * half_h).sqrt().ceil();

        let x0 = (cx - bound).floor().max(0.0) as u32;
        let x1 = (cx + bound).ceil().min(w.saturating_sub(1) as f32) as u32;
        let y0 = (cy - bound).floor().max(0.0) as u32;
        let y1 = (cy + bound).ceil().min(h.saturating_sub(1) as f32) as u32;

        let sp_cx = sprite.width as f32 * 0.5;
        let sp_cy = sprite.height as f32 * 0.5;

        for yy in y0..=y1 {
            let dy = yy as f32 - cy;
            for xx in x0..=x1 {
                let dx = xx as f32 - cx;
                let lx = (dx * cos_r + dy * sin_r) / scale + sp_cx;
                let ly = (-dx * sin_r + dy * cos_r) / (scale * flip_scale) + sp_cy;
                if lx < 0.0 || ly < 0.0 || lx >= sprite.width as f32 || ly >= sprite.height as f32 {
                    continue;
                }
                let spx = sample_bilinear_premul(&sprite.pixels, sprite.width, sprite.height, lx, ly);
                if spx[3] == 0 {
                    continue;
                }
                let sa = f32::from(spx[3]) / 255.0;
                let off = ((yy * w + xx) * 4) as usize;
                let da = f32::from(buf[off + 3]) / 255.0;
                let out_a = sa + da * (1.0 - sa);
                if out_a > 1e-5 {
                    for c in 0..3 {
                        let sc = f32::from(spx[c]);
                        let dc = f32::from(buf[off + c]);
                        buf[off + c] = ((sc * sa + dc * da * (1.0 - sa)) / out_a)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    }
                    buf[off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perspective_and_mesh_warp_transform_pixels_cleanly() {
        let w = 64u32;
        let h = 64u32;
        let mut src = vec![0u8; (w * h * 4) as usize];
        for y in 16..48 {
            for x in 16..48 {
                let o = ((y * w + x) * 4) as usize;
                src[o..o + 4].copy_from_slice(&[240, 180, 40, 255]);
            }
        }
        let persp = apply_perspective_quad(
            &src,
            w,
            h,
            &PerspectiveQuad {
                pitch_deg: 28.0,
                yaw_deg: -18.0,
                focal_length: 220.0,
                ..Default::default()
            },
        );
        assert_ne!(persp, src);

        let warp = MeshWarp {
            cols: 2,
            rows: 2,
            keyframes: vec![
                MeshWarpKeyframe {
                    frame: 0.0,
                    offsets: vec![[0.0, 0.0]; 9],
                    easing: Easing::Linear,
                },
                MeshWarpKeyframe {
                    frame: 10.0,
                    offsets: vec![
                        [0.0, 0.0], [0.0, -6.0], [0.0, 0.0],
                        [-4.0, 0.0], [8.0, 6.0], [4.0, 0.0],
                        [0.0, 0.0], [0.0, 6.0], [0.0, 0.0],
                    ],
                    easing: Easing::Linear,
                },
            ],
        };
        let warped = apply_mesh_warp(&src, w, h, &warp, 10.0);
        assert_ne!(warped, src);
    }

    #[test]
    fn volumetric_rays_render_visible_shafts() {
        let mut buf = vec![0u8; 128 * 96 * 4];
        rasterize_volumetric_rays(
            &mut buf,
            128,
            96,
            &VolumetricRaysParams {
                origin_x: 64.0,
                origin_y: 0.0,
                angle_deg: 90.0,
                spread_deg: 55.0,
                ray_count: 8,
                length: 110.0,
                color: [255, 240, 200, 255],
                intensity: 0.9,
                shimmer_hz: 0.5,
                dust_strength: 0.8,
                seed: 42,
            },
            5.0,
            24,
        );
        let lit = buf.chunks_exact(4).filter(|p| p[3] > 20).count();
        assert!(lit > 500, "volumetric rays must illuminate pixels, got {lit}");
    }
}
