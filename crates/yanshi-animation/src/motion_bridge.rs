//! 高性能多连通域前景追踪补间（`motion_bridge`）。
//!
//! 解决大跨度关键帧（如角色从画面左侧跑向右侧小屋、草帽飞离身体、蹲下捡帽等）在传统稠密光流
//! （DIS/Farneback）或直接透明度叠化时出现「双人分身重影 / 鬼影 / 脚底飘浮 / 渲染缓慢」的问题：
//! 1. **自动空底板估算（`estimate_clean_background`）**：给定 3 张及以上固定机位关键帧，
//!    多线程并行计算逐像素时间中位数，无需手动画空背景即可自动合成干净无人的空底板；
//! 2. **O(W×H) 可分离滑动窗口羽化 + 多连通域去噪**：用 O(1) 滑动窗口替代 O(r²) 二维盒式模糊，
//!    自动过滤草屑等微小噪点，并按空间距离与面积相似度独立配对追踪（身体追身体、飞帽追飞帽）；
//! 3. **脚底锚定（`AnchorMode::BottomCenter`）**：主主体默认按脚底中点对齐，蹲下/起跑脚底不飘浮；
//!    空中道具（如飞帽）自动使用质心对齐；
//! 4. **不透明保真姿态切换（`OpaqueSigmoid` / `SmearHandoff` / `SteppedCel`）**：
//!    归一化前景不透明度杜绝“半透明鬼影”，配合陡峭 S 曲线或速度方向残影（Sakuga Smear）完成利落换姿；
//! 5. **零额外依赖多线程并行合成（`std::thread::scope`）**：多核并行渲染所有过渡帧与镜头裁剪缩放。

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
    /// 脚底中点（原画布坐标 `(cx, y0 + height)`），用于站立/奔跑/蹲下接地锁定。
    pub foot_y: f32,
    /// 有效前景像素面积（用于过滤噪点与估算缩放）。
    pub mass: f32,
}

/// 精灵运动锚点模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorMode {
    /// 脚底接地对齐（主主体默认：起跑/蹲下/站起脚底稳贴地面，空中次要部件自动用质心）。
    BottomCenter,
    /// 质心对齐（适合悬浮、飞行物体）。
    Centroid,
}

impl Default for AnchorMode {
    fn default() -> Self {
        Self::BottomCenter
    }
}

/// 姿态过渡混合模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionBlendMode {
    /// 不透明保真 S 曲线切换（默认）：前后 70% 行程保持 100% 实色锐利，中段快速换姿且前景不透底。
    OpaqueSigmoid,
    /// 日漫作画残影换姿：在高速运动中段叠加轻微速度方向残影（Sakuga Smear），动感更强且无半透明鬼影。
    SmearHandoff,
    /// 经典赛璐璐硬切滑行：沿轨迹平滑位移缩放，在 t=0.5 处利落切姿，零叠影。
    SteppedCel,
    /// 传统线性柔和过渡。
    Linear,
}

impl Default for TransitionBlendMode {
    fn default() -> Self {
        Self::OpaqueSigmoid
    }
}

/// 前景精灵轨迹补间参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MotionBridgeConfig {
    /// 相对背景板的 RGB 差异阈值（0..255，推荐 20.0–28.0）。
    #[serde(default = "default_diff_thresh")]
    pub diff_thresh: f32,
    /// 软羽化半径（像素，推荐 1..3）。
    #[serde(default = "default_feather_px")]
    pub feather_px: u32,
    /// 最小有效连通域像素面积（过滤草屑噪点，默认 220）。
    #[serde(default = "default_min_area")]
    pub min_component_area: usize,
    /// 最多保留的独立运动连通域数量（如 身体+飞帽 -> 3）。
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
    /// 主体对齐锚点模式（默认脚底接地 `BottomCenter`）。
    #[serde(default)]
    pub anchor_mode: AnchorMode,
    /// 姿态切换混合模式（默认 `OpaqueSigmoid` 实色保真）。
    #[serde(default)]
    pub blend_mode: TransitionBlendMode,
    /// `OpaqueSigmoid` / `SmearHandoff` 的 S 曲线陡峭度（默认 10.0，越大换姿越利落）。
    #[serde(default = "default_sigmoid_sharpness")]
    pub sigmoid_sharpness: f32,
    /// `SmearHandoff` 速度方向残影强度（0.0..1.0，默认 0.35）。
    #[serde(default = "default_smear_strength")]
    pub smear_strength: f32,
}

fn default_diff_thresh() -> f32 {
    22.0
}
fn default_feather_px() -> u32 {
    2
}
fn default_min_area() -> usize {
    220
}
fn default_max_components() -> usize {
    3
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
fn default_sigmoid_sharpness() -> f32 {
    10.0
}
fn default_smear_strength() -> f32 {
    0.35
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
            anchor_mode: AnchorMode::default(),
            blend_mode: TransitionBlendMode::default(),
            sigmoid_sharpness: default_sigmoid_sharpness(),
            smear_strength: default_smear_strength(),
        }
    }
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[inline]
fn normalized_sigmoid(t: f32, k: f32) -> f32 {
    let k = k.clamp(1.0, 30.0);
    let s0 = 1.0 / (1.0 + (k * 0.5).exp());
    let s1 = 1.0 / (1.0 + (-k * 0.5).exp());
    let s = 1.0 / (1.0 + (-k * (t - 0.5)).exp());
    ((s - s0) / (s1 - s0).max(1e-6)).clamp(0.0, 1.0)
}

/// 从 3 张及以上固定机位关键帧自动估算干净的无人空底板（多线程逐像素时间中位数）。
pub fn estimate_clean_background(frames: &[&[u8]], w: u32, h: u32) -> Option<Vec<u8>> {
    let n_frames = frames.len();
    let n_px = (w as usize) * (h as usize);
    if n_frames == 0 || n_px == 0 {
        return None;
    }
    if n_frames == 1 {
        return Some(frames[0].to_vec());
    }
    let expected = n_px * 4;
    if frames.iter().any(|f| f.len() < expected) {
        return None;
    }

    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(16)
        .max(1);
    let mut out = vec![255u8; expected];
    let chunk_px = (n_px + threads - 1) / threads;
    let chunk_bytes = chunk_px * 4;

    std::thread::scope(|s| {
        for (ti, out_chunk) in out.chunks_mut(chunk_bytes).enumerate() {
            let start_px = ti * chunk_px;
            let count_px = out_chunk.len() / 4;
            s.spawn(move || {
                if n_frames == 3 {
                    let (f0, f1, f2) = (frames[0], frames[1], frames[2]);
                    #[inline]
                    fn med3(a: u8, b: u8, c: u8) -> u8 {
                        a.max(b).min(c).max(a.min(b))
                    }
                    for local_i in 0..count_px {
                        let p = (start_px + local_i) * 4;
                        let di = local_i * 4;
                        out_chunk[di] = med3(f0[p], f1[p], f2[p]);
                        out_chunk[di + 1] = med3(f0[p + 1], f1[p + 1], f2[p + 1]);
                        out_chunk[di + 2] = med3(f0[p + 2], f1[p + 2], f2[p + 2]);
                        out_chunk[di + 3] = 255;
                    }
                } else {
                    let mut rs = vec![0u8; n_frames];
                    let mut gs = vec![0u8; n_frames];
                    let mut bs = vec![0u8; n_frames];
                    let mid = n_frames / 2;
                    for local_i in 0..count_px {
                        let p = (start_px + local_i) * 4;
                        for fi in 0..n_frames {
                            let f = frames[fi];
                            rs[fi] = f[p];
                            gs[fi] = f[p + 1];
                            bs[fi] = f[p + 2];
                        }
                        rs.select_nth_unstable(mid);
                        gs.select_nth_unstable(mid);
                        bs.select_nth_unstable(mid);
                        let di = local_i * 4;
                        out_chunk[di] = rs[mid];
                        out_chunk[di + 1] = gs[mid];
                        out_chunk[di + 2] = bs[mid];
                        out_chunk[di + 3] = 255;
                    }
                }
            });
        }
    });
    Some(out)
}

/// O(W×H) 可分离一维滑动窗口盒式模糊（比朴素二维嵌套循环快 8–15 倍）。
fn separable_box_blur(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 || src.len() < w * h {
        return src.to_vec();
    }
    let r = radius.min(32);
    let mut tmp = vec![0.0f32; w * h];
    let mut dst = vec![0.0f32; w * h];

    // 水平滑动窗口（行主序）
    for y in 0..h {
        let row = y * w;
        let mut sum = 0.0f32;
        let mut cnt = 0usize;
        for x in 0..=(r.min(w - 1)) {
            sum += src[row + x];
            cnt += 1;
        }
        for x in 0..w {
            tmp[row + x] = sum / cnt as f32;
            let add_x = x + r + 1;
            if add_x < w {
                sum += src[row + add_x];
                cnt += 1;
            }
            if x >= r {
                sum -= src[row + x - r];
                cnt -= 1;
            }
        }
    }

    // 垂直滑动窗口（行主序滑动列累加器，消除跨行 stride 缓存抖动）
    let mut col_sum = vec![0.0f32; w];
    let init_end = r.min(h - 1);
    for y in 0..=init_end {
        let row = &tmp[y * w..(y + 1) * w];
        for x in 0..w {
            col_sum[x] += row[x];
        }
    }
    let mut cnt = init_end + 1;
    for y in 0..h {
        let inv_cnt = 1.0 / cnt as f32;
        let dst_row = &mut dst[y * w..(y + 1) * w];
        for x in 0..w {
            dst_row[x] = col_sum[x] * inv_cnt;
        }
        let add_y = y + r + 1;
        if add_y < h {
            let add_row = &tmp[add_y * w..(add_y + 1) * w];
            for x in 0..w {
                col_sum[x] += add_row[x];
            }
            cnt += 1;
        }
        if y >= r {
            let sub_row = &tmp[(y - r) * w..(y - r + 1) * w];
            for x in 0..w {
                col_sum[x] -= sub_row[x];
            }
            cnt -= 1;
        }
    }
    dst
}

/// O(W×H) 可分离 3×3 膨胀（先水平 max 再垂直 max，比 9 邻域嵌套更快）。
fn separable_dilate_3x3(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; w * h];
    let mut dst = vec![0.0f32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut m = src[row + x];
            if x > 0 {
                m = m.max(src[row + x - 1]);
            }
            if x + 1 < w {
                m = m.max(src[row + x + 1]);
            }
            tmp[row + x] = m;
        }
    }
    for y in 0..h {
        let row = y * w;
        let up = if y > 0 { (y - 1) * w } else { row };
        let dn = if y + 1 < h { (y + 1) * w } else { row };
        for x in 0..w {
            dst[row + x] = tmp[row + x].max(tmp[up + x]).max(tmp[dn + x]);
        }
    }
    dst
}

fn build_diff_alpha(
    frame_rgba: &[u8],
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    diff_thresh: f32,
    feather_px: u32,
) -> Vec<f32> {
    let wu = w as usize;
    let hu = h as usize;
    let n = wu * hu;
    let mut mask = vec![0.0f32; n];
    let hi = (diff_thresh * 1.85).max(diff_thresh + 8.0);
    let inv_span = 1.0 / (hi - diff_thresh).max(1e-4);

    for i in 0..n {
        let p = i * 4;
        let dr = (frame_rgba[p] as f32 - bg_rgba[p] as f32).abs();
        let dg = (frame_rgba[p + 1] as f32 - bg_rgba[p + 1] as f32).abs();
        let db = (frame_rgba[p + 2] as f32 - bg_rgba[p + 2] as f32).abs();
        let d = dr.max(dg).max(db) * 0.55 + (dr + dg + db) * 0.15;
        if d > diff_thresh {
            mask[i] = ((d - diff_thresh) * inv_span).min(1.0);
        }
    }

    let dil = separable_dilate_3x3(&mask, wu, hu);
    if feather_px == 0 {
        dil
    } else {
        separable_box_blur(&dil, wu, hu, feather_px as usize)
    }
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
                foot_y: (min_y + ch) as f32,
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

#[inline]
fn sample_sprite_bilinear(
    sp: &ForegroundSprite,
    lx: f32,
    ly: f32,
) -> Option<(f32, f32, f32, f32)> {
    let sw_i = sp.width as i32;
    let sh_i = sp.height as i32;
    if lx < 0.0 || ly < 0.0 || lx > (sw_i - 1) as f32 || ly > (sh_i - 1) as f32 {
        return None;
    }
    let x0 = lx as i32;
    let y0 = ly as i32;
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
        * (1.0 / 255.0);
    if a <= 0.004 {
        return None;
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
    Some((r, g, b, a))
}

#[allow(clippy::too_many_arguments)]
fn composite_sprite_transformed(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    sp: &ForegroundSprite,
    local_ax: f32,
    local_ay: f32,
    dst_ax: f32,
    dst_ay: f32,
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

    let max_lx = local_ax.max(sp.width as f32 - local_ax) * scale_x.abs();
    let max_ly = local_ay.max(sp.height as f32 - local_ay) * scale_y.abs();
    let rx = max_lx * cos_r.abs() + max_ly * sin_r.abs() + 3.0;
    let ry = max_lx * sin_r.abs() + max_ly * cos_r.abs() + 3.0;
    let bx0 = (dst_ax - rx).floor().max(0.0) as u32;
    let by0 = (dst_ay - ry).floor().max(0.0) as u32;
    let bx1 = (dst_ax + rx).ceil().min(dst_w as f32 - 1.0).max(0.0) as u32;
    let by1 = (dst_ay + ry).ceil().min(dst_h as f32 - 1.0).max(0.0) as u32;

    for y in by0..=by1 {
        let dy = y as f32 - dst_ay;
        let row_base = (y * dst_w) as usize;
        for x in bx0..=bx1 {
            let dx = x as f32 - dst_ax;
            let lx = (dx * cos_r + dy * sin_r) * inv_sx + local_ax;
            let ly = (-dx * sin_r + dy * cos_r) * inv_sy + local_ay;
            if let Some((r, g, b, sa)) = sample_sprite_bilinear(sp, lx, ly) {
                let a = sa * op;
                let di = (row_base + x as usize) * 4;
                let inv_a = 1.0 - a;
                dst[di] = (r * a + dst[di] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
                dst[di + 1] = (g * a + dst[di + 1] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
                dst[di + 2] = (b * a + dst[di + 2] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
                dst[di + 3] = 255;
            }
        }
    }
}

/// 实色保真双精灵融合：在共享锚点上同时采样 A 与 B，保持前景不透明度饱满，杜绝半透明透底鬼影。
#[allow(clippy::too_many_arguments)]
fn composite_pair_opaque_preserve(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    sp_a: &ForegroundSprite,
    la_x: f32,
    la_y: f32,
    scale_a: f32,
    sp_b: &ForegroundSprite,
    lb_x: f32,
    lb_y: f32,
    scale_b: f32,
    dst_ax: f32,
    dst_ay: f32,
    rot_deg: f32,
    w_b: f32,
) {
    let wb = w_b.clamp(0.0, 1.0);
    let wa = 1.0 - wb;
    if wb <= 0.004 {
        composite_sprite_transformed(dst, dst_w, dst_h, sp_a, la_x, la_y, dst_ax, dst_ay, scale_a, scale_a, rot_deg, 1.0);
        return;
    }
    if wa <= 0.004 {
        composite_sprite_transformed(dst, dst_w, dst_h, sp_b, lb_x, lb_y, dst_ax, dst_ay, scale_b, scale_b, rot_deg, 1.0);
        return;
    }

    let rad = rot_deg.to_radians();
    let cos_r = rad.cos();
    let sin_r = rad.sin();
    let inv_sa = 1.0 / scale_a.max(1e-3);
    let inv_sb = 1.0 / scale_b.max(1e-3);

    let max_a = (la_x.max(sp_a.width as f32 - la_x).hypot(la_y.max(sp_a.height as f32 - la_y))) * scale_a;
    let max_b = (lb_x.max(sp_b.width as f32 - lb_x).hypot(lb_y.max(sp_b.height as f32 - lb_y))) * scale_b;
    let rad_bound = max_a.max(max_b) + 4.0;
    let bx0 = (dst_ax - rad_bound).floor().max(0.0) as u32;
    let by0 = (dst_ay - rad_bound).floor().max(0.0) as u32;
    let bx1 = (dst_ax + rad_bound).ceil().min(dst_w as f32 - 1.0).max(0.0) as u32;
    let by1 = (dst_ay + rad_bound).ceil().min(dst_h as f32 - 1.0).max(0.0) as u32;

    for y in by0..=by1 {
        let dy = y as f32 - dst_ay;
        let row_base = (y * dst_w) as usize;
        for x in bx0..=bx1 {
            let dx = x as f32 - dst_ax;
            let rdx = dx * cos_r + dy * sin_r;
            let rdy = -dx * sin_r + dy * cos_r;

            let sa = sample_sprite_bilinear(sp_a, rdx * inv_sa + la_x, rdy * inv_sa + la_y);
            let sb = sample_sprite_bilinear(sp_b, rdx * inv_sb + lb_x, rdy * inv_sb + lb_y);

            let (r, g, b, out_a) = match (sa, sb) {
                (Some((ra, ga, ba, aa)), Some((rb, gb, bb, ab))) => {
                    // 双方重叠处：颜色按权重混合，不透明度取加权上限保真（绝不透出背景！）
                    let w1 = aa * wa;
                    let w2 = ab * wb;
                    let denom = (w1 + w2).max(1e-5);
                    let cov = aa.max(ab).min(1.0);
                    (
                        (ra * w1 + rb * w2) / denom,
                        (ga * w1 + gb * w2) / denom,
                        (ba * w1 + bb * w2) / denom,
                        cov,
                    )
                }
                (Some((ra, ga, ba, aa)), None) => (ra, ga, ba, aa * wa),
                (None, Some((rb, gb, bb, ab))) => (rb, gb, bb, ab * wb),
                (None, None) => continue,
            };

            if out_a <= 0.004 {
                continue;
            }
            let di = (row_base + x as usize) * 4;
            let inv_a = 1.0 - out_a;
            dst[di] = (r * out_a + dst[di] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[di + 1] = (g * out_a + dst[di + 1] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[di + 2] = (b * out_a + dst[di + 2] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[di + 3] = 255;
        }
    }
}

/// 在两个单主体精灵之间生成 `n_between` 帧过渡画面。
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

/// 多核并行多连通域独立配对追踪补间（身体按脚底接地追身体、飞帽按质心追飞帽）。
pub fn interpolate_multi_sprite_bridge(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    comps_a: &[ForegroundSprite],
    comps_b: &[ForegroundSprite],
    cfg: &MotionBridgeConfig,
) -> Vec<Vec<u8>> {
    if cfg.n_between == 0 {
        return Vec::new();
    }

    // 贪心配对：主主体 (#0 -> #0) 固定配对；其余部件按空间邻近度与面积相似度匹配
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

    let render_one = |k: usize| -> Vec<u8> {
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
            let use_foot = p_idx == 0 && cfg.anchor_mode == AnchorMode::BottomCenter;

            let (ax_a, ay_a, la_x, la_y) = if use_foot {
                (sp_a.cx, sp_a.foot_y, sp_a.cx - sp_a.x0 as f32, sp_a.height as f32)
            } else {
                (sp_a.cx, sp_a.cy, sp_a.cx - sp_a.x0 as f32, sp_a.cy - sp_a.y0 as f32)
            };
            let (ax_b, ay_b, lb_x, lb_y) = if use_foot {
                (sp_b.cx, sp_b.foot_y, sp_b.cx - sp_b.x0 as f32, sp_b.height as f32)
            } else {
                (sp_b.cx, sp_b.cy, sp_b.cx - sp_b.x0 as f32, sp_b.cy - sp_b.y0 as f32)
            };

            let dist_x = ax_b - ax_a;
            let dist_y = ay_b - ay_a;
            let dist_all = dist_x.hypot(dist_y);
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

            let dst_ax = ax_a + dist_x * t;
            let dst_ay = ay_a + dist_y * t + bob;
            let scale_a = 1.0 + (h_ratio - 1.0) * t;
            let scale_b = (1.0 / h_ratio) + (1.0 - 1.0 / h_ratio) * t;
            let rot = if p_idx == 0 {
                lean_sign * cfg.lean_deg * (std::f32::consts::PI * raw_t).sin()
            } else {
                lean_sign * 14.0 * (std::f32::consts::PI * raw_t).sin()
            };

            match cfg.blend_mode {
                TransitionBlendMode::SteppedCel => {
                    if t < 0.5 {
                        composite_sprite_transformed(&mut canvas, w, h, sp_a, la_x, la_y, dst_ax, dst_ay, scale_a, scale_a, rot, 1.0);
                    } else {
                        composite_sprite_transformed(&mut canvas, w, h, sp_b, lb_x, lb_y, dst_ax, dst_ay, scale_b, scale_b, rot, 1.0);
                    }
                }
                TransitionBlendMode::OpaqueSigmoid => {
                    let wb = normalized_sigmoid(t, cfg.sigmoid_sharpness);
                    composite_pair_opaque_preserve(
                        &mut canvas, w, h, sp_a, la_x, la_y, scale_a, sp_b, lb_x, lb_y, scale_b, dst_ax, dst_ay, rot, wb,
                    );
                }
                TransitionBlendMode::SmearHandoff => {
                    let wb = normalized_sigmoid(t, cfg.sigmoid_sharpness);
                    // 高速移动中段叠加轻微速度方向残影（Sakuga Smear）
                    let smear_env = (std::f32::consts::PI * raw_t).sin().powi(2);
                    if dist_all > 24.0 && cfg.smear_strength > 0.01 && smear_env > 0.25 {
                        let ux = dist_x / dist_all;
                        let uy = dist_y / dist_all;
                        let lag = (dist_all * 0.045).min(12.0) * smear_env;
                        let sm_op = cfg.smear_strength.clamp(0.0, 0.7) * smear_env * 0.45;
                        let (sp_trail, lt_x, lt_y, st_s) = if wb < 0.5 {
                            (sp_a, la_x, la_y, scale_a)
                        } else {
                            (sp_b, lb_x, lb_y, scale_b)
                        };
                        composite_sprite_transformed(
                            &mut canvas, w, h, sp_trail, lt_x, lt_y,
                            dst_ax - ux * lag, dst_ay - uy * lag, st_s, st_s, rot, sm_op,
                        );
                    }
                    composite_pair_opaque_preserve(
                        &mut canvas, w, h, sp_a, la_x, la_y, scale_a, sp_b, lb_x, lb_y, scale_b, dst_ax, dst_ay, rot, wb,
                    );
                }
                TransitionBlendMode::Linear => {
                    if t < 0.5 {
                        composite_sprite_transformed(&mut canvas, w, h, sp_b, lb_x, lb_y, dst_ax, dst_ay, scale_b, scale_b, rot, t);
                        composite_sprite_transformed(&mut canvas, w, h, sp_a, la_x, la_y, dst_ax, dst_ay, scale_a, scale_a, rot, 1.0 - t);
                    } else {
                        composite_sprite_transformed(&mut canvas, w, h, sp_a, la_x, la_y, dst_ax, dst_ay, scale_a, scale_a, rot, 1.0 - t);
                        composite_sprite_transformed(&mut canvas, w, h, sp_b, lb_x, lb_y, dst_ax, dst_ay, scale_b, scale_b, rot, t);
                    }
                }
            }
        }

        // 2. 处理未配对的临时连通域（如单侧刚离手/落地的帽子）
        let fade_w = match cfg.blend_mode {
            TransitionBlendMode::OpaqueSigmoid | TransitionBlendMode::SmearHandoff => {
                normalized_sigmoid(t, cfg.sigmoid_sharpness * 0.7)
            }
            TransitionBlendMode::SteppedCel => if t < 0.5 { 0.0 } else { 1.0 },
            TransitionBlendMode::Linear => t,
        };
        for (ia, sp_a) in comps_a.iter().enumerate() {
            if !used_a[ia] {
                composite_sprite_transformed(
                    &mut canvas, w, h, sp_a,
                    sp_a.cx - sp_a.x0 as f32, sp_a.cy - sp_a.y0 as f32,
                    sp_a.cx, sp_a.cy, 1.0, 1.0, 0.0, 1.0 - fade_w,
                );
            }
        }
        for (ib, sp_b) in comps_b.iter().enumerate() {
            if !used_b[ib] {
                composite_sprite_transformed(
                    &mut canvas, w, h, sp_b,
                    sp_b.cx - sp_b.x0 as f32, sp_b.cy - sp_b.y0 as f32,
                    sp_b.cx, sp_b.cy, 1.0, 1.0, 0.0, fade_w,
                );
            }
        }

        canvas
    };

    // 使用 std::thread::scope 多核并行渲染过渡帧（零外部依赖！）
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(cfg.n_between)
        .max(1);

    if threads <= 1 || cfg.n_between <= 2 {
        return (1..=cfg.n_between).map(render_one).collect();
    }

    let mut results: Vec<Option<Vec<u8>>> = vec![None; cfg.n_between];
    let chunk = (cfg.n_between + threads - 1) / threads;
    std::thread::scope(|s| {
        for (ci, slot_slice) in results.chunks_mut(chunk).enumerate() {
            let start_idx = ci * chunk;
            let render_ref = &render_one;
            s.spawn(move || {
                for (offset, slot) in slot_slice.iter_mut().enumerate() {
                    let k = start_idx + offset + 1;
                    *slot = Some(render_ref(k));
                }
            });
        }
    });
    results.into_iter().map(Option::unwrap).collect()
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

    // 并行提取每帧前景连通域
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(keyframes.len())
        .max(1);

    let mut comps: Vec<Option<Vec<ForegroundSprite>>> = vec![None; keyframes.len()];
    let chunk = (keyframes.len() + threads - 1) / threads;
    std::thread::scope(|s| {
        for (ci, slot_slice) in comps.chunks_mut(chunk).enumerate() {
            let start_i = ci * chunk;
            s.spawn(move || {
                for (off, slot) in slot_slice.iter_mut().enumerate() {
                    let kf = keyframes[start_i + off];
                    *slot = Some(extract_foreground_components(
                        kf,
                        bg_rgba,
                        w,
                        h,
                        cfg.diff_thresh,
                        cfg.feather_px,
                        cfg.min_component_area,
                        cfg.max_components,
                    ));
                }
            });
        }
    });
    let comps: Vec<Vec<ForegroundSprite>> = comps.into_iter().map(Option::unwrap).collect();

    let mut out = Vec::with_capacity(keyframes.len() + (keyframes.len() - 1) * cfg.n_between);
    for i in 0..keyframes.len() - 1 {
        out.push(keyframes[i].to_vec());
        if !comps[i].is_empty() && !comps[i + 1].is_empty() {
            out.extend(interpolate_multi_sprite_bridge(bg_rgba, w, h, &comps[i], &comps[i + 1], cfg));
        }
    }
    out.push(keyframes[keyframes.len() - 1].to_vec());
    out
}

/// 多线程并行双线性镜头裁切缩放（供推拉跟拍管线复用）。
pub fn crop_scale_rgba_parallel(
    src: &[u8],
    w: u32,
    h: u32,
    x0: f32,
    y0: f32,
    cw: f32,
    ch: f32,
) -> Vec<u8> {
    let wu = w as usize;
    let hu = h as usize;
    let mut out = vec![0u8; wu * hu * 4];
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(16)
        .max(1);
    let rows_per = (hu + threads - 1) / threads;
    let inv_w = cw / w.max(1) as f32;
    let inv_h = ch / h.max(1) as f32;
    let max_x = (w.saturating_sub(1)) as f32;
    let max_y = (h.saturating_sub(1)) as f32;

    std::thread::scope(|s| {
        for (ti, out_chunk) in out.chunks_mut(rows_per * wu * 4).enumerate() {
            let y_start = ti * rows_per;
            let n_rows = out_chunk.len() / (wu * 4);
            s.spawn(move || {
                for local_y in 0..n_rows {
                    let dy = y_start + local_y;
                    let sy = (y0 + dy as f32 * inv_h).clamp(0.0, max_y);
                    let sy0 = sy as usize;
                    let sy1 = (sy0 + 1).min(hu - 1);
                    let fy = sy - sy0 as f32;
                    let row0 = sy0 * wu;
                    let row1 = sy1 * wu;
                    let out_row = local_y * wu * 4;
                    for dx in 0..wu {
                        let sx = (x0 + dx as f32 * inv_w).clamp(0.0, max_x);
                        let sx0 = sx as usize;
                        let sx1 = (sx0 + 1).min(wu - 1);
                        let fx = sx - sx0 as f32;
                        let i00 = (row0 + sx0) * 4;
                        let i10 = (row0 + sx1) * 4;
                        let i01 = (row1 + sx0) * 4;
                        let i11 = (row1 + sx1) * 4;
                        let w00 = (1.0 - fx) * (1.0 - fy);
                        let w10 = fx * (1.0 - fy);
                        let w01 = (1.0 - fx) * fy;
                        let w11 = fx * fy;
                        let di = out_row + dx * 4;
                        out_chunk[di] = (src[i00] as f32 * w00 + src[i10] as f32 * w10 + src[i01] as f32 * w01 + src[i11] as f32 * w11) as u8;
                        out_chunk[di + 1] = (src[i00 + 1] as f32 * w00 + src[i10 + 1] as f32 * w10 + src[i01 + 1] as f32 * w01 + src[i11 + 1] as f32 * w11) as u8;
                        out_chunk[di + 2] = (src[i00 + 2] as f32 * w00 + src[i10 + 2] as f32 * w10 + src[i01 + 2] as f32 * w01 + src[i11 + 2] as f32 * w11) as u8;
                        out_chunk[di + 3] = 255;
                    }
                }
            });
        }
    });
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
    fn estimate_clean_background_recovers_static_plate_via_median() {
        let (w, h) = (64u32, 48u32);
        let bg = make_solid(w, h, [80, 140, 210]);
        let mut f1 = bg.clone();
        let mut f2 = bg.clone();
        let mut f3 = bg.clone();
        draw_rect(&mut f1, w, 4, 10, 14, 30, [240, 40, 40]);
        draw_rect(&mut f2, w, 24, 10, 34, 30, [240, 40, 40]);
        draw_rect(&mut f3, w, 44, 10, 54, 30, [240, 40, 40]);

        let est = estimate_clean_background(&[&f1, &f2, &f3], w, h).expect("median bg");
        assert_eq!(est, bg, "3-frame temporal median must completely erase moving subject");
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
        let cfg = MotionBridgeConfig {
            n_between: 3,
            stride_bob_px: 0.0,
            blend_mode: TransitionBlendMode::OpaqueSigmoid,
            anchor_mode: AnchorMode::BottomCenter,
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
        // OpaqueSigmoid 保证中心位置完全不透蓝底 (b=220)
        assert!(mid[p_center + 2] < 130, "center should be opaque foreground, got {:?}", &mid[p_center..p_center+3]);
    }

    #[test]
    fn bottom_center_anchor_locks_feet_when_crouching() {
        let (w, h) = (120u32, 100u32);
        let bg = make_solid(w, h, [120, 180, 120]);
        let mut stand = bg.clone();
        let mut crouch = bg.clone();
        // 站立：高度 50 (y=30..80)，脚底 y=80
        draw_rect(&mut stand, w, 40, 30, 60, 80, [40, 80, 200]);
        // 蹲下：高度 26 (y=54..80)，脚底依然 y=80
        draw_rect(&mut crouch, w, 50, 54, 70, 80, [40, 80, 200]);

        let sa = extract_foreground_sprite(&stand, &bg, w, h, 20.0, 0).unwrap();
        let sb = extract_foreground_sprite(&crouch, &bg, w, h, 20.0, 0).unwrap();
        assert!((sa.foot_y - sb.foot_y).abs() <= 2.0, "foot_y mismatch: {} vs {}", sa.foot_y, sb.foot_y);
        let cfg = MotionBridgeConfig {
            n_between: 1,
            stride_bob_px: 0.0,
            anchor_mode: AnchorMode::BottomCenter,
            blend_mode: TransitionBlendMode::SteppedCel,
            ..Default::default()
        };
        let mid = &interpolate_sprite_bridge(&bg, w, h, &sa, &sb, &cfg)[0];
        // 脚底上方 3px (y=77, x=55) 必须是角色蓝色，下方 y=85 必须是草地绿
        let p_foot = ((77 * w + 55) * 4) as usize;
        let p_below = ((85 * w + 55) * 4) as usize;
        assert!(mid[p_foot + 2] > 160, "foot should stay grounded at y=77");
        assert!(mid[p_below + 1] > 160 && mid[p_below + 2] < 140, "ground below y=85 must stay clean");
    }

    #[test]
    fn multi_component_tracks_body_and_flying_hat_independently_and_filters_speckles() {
        let (w, h) = (180u32, 100u32);
        let bg = make_solid(w, h, [110, 170, 230]);
        let mut kf_a = bg.clone();
        let mut kf_b = bg.clone();
        draw_rect(&mut kf_a, w, 20, 40, 40, 80, [70, 120, 210]);
        draw_rect(&mut kf_b, w, 100, 40, 120, 80, [70, 120, 210]);
        draw_rect(&mut kf_a, w, 46, 18, 60, 28, [230, 190, 90]);
        draw_rect(&mut kf_b, w, 134, 10, 148, 20, [230, 190, 90]);
        draw_rect(&mut kf_a, w, 5, 5, 7, 7, [255, 255, 255]);

        let ca = extract_foreground_components(&kf_a, &bg, w, h, 20.0, 0, 50, 4);
        let cb = extract_foreground_components(&kf_b, &bg, w, h, 20.0, 0, 50, 4);
        assert_eq!(ca.len(), 2);
        assert_eq!(cb.len(), 2);

        let cfg = MotionBridgeConfig {
            n_between: 1,
            stride_bob_px: 0.0,
            lean_deg: 0.0,
            blend_mode: TransitionBlendMode::OpaqueSigmoid,
            anchor_mode: AnchorMode::Centroid,
            ..Default::default()
        };
        let mid = &interpolate_multi_sprite_bridge(&bg, w, h, &ca, &cb, &cfg)[0];
        let p_body = ((60 * w + 70) * 4) as usize;
        let p_hat = ((19 * w + 97) * 4) as usize;
        assert!(mid[p_body + 2] > 180 && mid[p_body] < 100);
        assert!(mid[p_hat] > 190 && mid[p_hat + 1] > 160 && mid[p_hat + 2] < 130);
    }
}
