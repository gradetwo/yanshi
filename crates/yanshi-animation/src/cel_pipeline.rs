//! 传统手绘赛璐珞动画管线（`cel_pipeline`）。
//!
//! 复刻吉卜力等传统动画作画流程，纯 Rust 零外部视觉库依赖：
//! 1. **原画表自动切分与保白去底（`slice_cel_sheet_rgba`）**：
//!    按 `cols × rows` 切分，执行**边界漫水近白去底**（100% 护住角色白围裙/白袜等内部白色像素），
//!    连通域剔除跨格越界碎边（如邻格帽尖），可选**白边去污（Defringe）与 1px 抗锯齿柔边**，
//!    紧致裁剪便于定位尺（Peg-Bar）脚底对齐。
//! 2. **环境光色和谐 + 定向接地接触阴影（`composite_cel_with_shadow_opts`）**：
//!    支持将赛璐珞色温轻柔融入背景阳光环境（`env_tint_rgb` / `env_tint_strength`），
//!    并在脚底绘制随太阳方向偏移的椭圆柔和接触阴影（`shadow_opacity` / `shadow_dx`）。
//! 3. **律表自动路径生成（`build_xsheet_path_entries`）**：
//!    只需给定起止脚底坐标、缩放与循环原画序列，即可自动生成平滑透视 `XSheetEntry` 律表。
//! 4. **多核并行律表合成（`render_xsheet_sequence_opts`）**：
//!    零叠化、零鬼影的多核并行 `1拍2` / `1拍3` 逐帧序列输出。

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// 传统赛璐珞原画表切分配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CelSheetSliceConfig {
    pub cols: u32,
    pub rows: u32,
    /// 判定为近白背景的最小通道下限（0..255，默认 232）。
    #[serde(default = "default_white_thresh")]
    pub white_thresh: u8,
    /// 判定为近白背景的最大 RGB 饱和差（默认 24）。
    #[serde(default = "default_max_sat")]
    pub max_sat: u8,
    /// 触碰格边且面积小于该值的孤立碎边会被自动清除（默认 320）。
    #[serde(default = "default_sliver_max")]
    pub sliver_area_max: usize,
    /// 是否执行 1px 抗锯齿边缘柔化与白边光晕去污（默认 true）。
    #[serde(default = "default_true")]
    pub defringe: bool,
}

fn default_white_thresh() -> u8 {
    232
}
fn default_max_sat() -> u8 {
    24
}
fn default_sliver_max() -> usize {
    320
}
fn default_true() -> bool {
    true
}

impl Default for CelSheetSliceConfig {
    fn default() -> Self {
        Self {
            cols: 4,
            rows: 2,
            white_thresh: default_white_thresh(),
            max_sat: default_max_sat(),
            sliver_area_max: default_sliver_max(),
            defringe: true,
        }
    }
}

/// 赛璐珞合成光照与接地阴影参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CelCompositeOptions {
    /// 脚底椭圆接触阴影强度（0.0..0.85，默认 0.34）。
    #[serde(default = "default_shadow_opacity")]
    pub shadow_opacity: f32,
    /// 接触阴影水平偏移比例（相对角色宽度，负值向左偏，模拟右侧来光，默认 -0.06）。
    #[serde(default = "default_shadow_dx")]
    pub shadow_dx_ratio: f32,
    /// 环境光色融合色（默认午后暖金 `[255, 246, 224]`）。
    #[serde(default = "default_env_tint")]
    pub env_tint_rgb: [u8; 3],
    /// 环境光色融合强度（0.0..0.35，默认 0.08）。
    #[serde(default = "default_env_tint_strength")]
    pub env_tint_strength: f32,
}

fn default_shadow_opacity() -> f32 {
    0.34
}
fn default_shadow_dx() -> f32 {
    -0.06
}
fn default_env_tint() -> [u8; 3] {
    [255, 246, 224]
}
fn default_env_tint_strength() -> f32 {
    0.08
}

impl Default for CelCompositeOptions {
    fn default() -> Self {
        Self {
            shadow_opacity: default_shadow_opacity(),
            shadow_dx_ratio: default_shadow_dx(),
            env_tint_rgb: default_env_tint(),
            env_tint_strength: default_env_tint_strength(),
        }
    }
}

/// 切分、去底、去碎边并紧致裁剪后的单张赛璐珞原画。
#[derive(Debug, Clone)]
pub struct AlignedCel {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// 传统动画律表（X-Sheet）单条曝光记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XSheetEntry {
    /// 0-based 原画索引。
    pub cel_index: usize,
    /// 该原画停留帧数（如 2 = `1拍2`、3 = `1拍3`）。
    pub hold_frames: u32,
    /// 脚底中点在画布上的 X 坐标。
    pub foot_x: f32,
    /// 脚底在画布上的 Y 坐标（接地线）。
    pub foot_y: f32,
    /// 透视缩放系数。
    pub scale: f32,
}

/// 沿着平滑直线/缓动透视路径自动生成一串循环律表（大幅减少手填 X-Sheet 工作量）。
pub fn build_xsheet_path_entries(
    cel_cycle: &[usize],
    hold_frames: u32,
    start_pos_scale: (f32, f32, f32),
    end_pos_scale: (f32, f32, f32),
) -> Vec<XSheetEntry> {
    let n = cel_cycle.len();
    if n == 0 {
        return Vec::new();
    }
    let denom = (n.saturating_sub(1)).max(1) as f32;
    let hold = hold_frames.max(1);
    cel_cycle
        .iter()
        .enumerate()
        .map(|(i, &cel_index)| {
            let t = i as f32 / denom;
            XSheetEntry {
                cel_index,
                hold_frames: hold,
                foot_x: start_pos_scale.0 + (end_pos_scale.0 - start_pos_scale.0) * t,
                foot_y: start_pos_scale.1 + (end_pos_scale.1 - start_pos_scale.1) * t,
                scale: start_pos_scale.2 + (end_pos_scale.2 - start_pos_scale.2) * t,
            }
        })
        .collect()
}

/// 对单个单元格执行边界漫水近白去底 + 触边孤立碎边清除 + 可选白边去污抗锯齿 + 紧致裁剪。
fn process_single_cell(
    cell: &[u8],
    cw: usize,
    ch: usize,
    cfg: &CelSheetSliceConfig,
) -> Option<AlignedCel> {
    let n = cw * ch;
    let mut is_white = vec![false; n];
    for i in 0..n {
        let p = i * 4;
        let r = cell[p];
        let g = cell[p + 1];
        let b = cell[p + 2];
        let mn = r.min(g).min(b);
        let mx = r.max(g).max(b);
        if cell[p + 3] < 20 || (mn >= cfg.white_thresh && mx - mn <= cfg.max_sat) {
            is_white[i] = true;
        }
    }

    // 仅从四条外边界漫水填充背景白 -> 100% 保护角色内部白色围裙、白袜、高光！
    let mut is_bg = vec![false; n];
    let mut q: VecDeque<usize> = VecDeque::new();
    for x in 0..cw {
        let top = x;
        let bot = (ch - 1) * cw + x;
        if is_white[top] && !is_bg[top] {
            is_bg[top] = true;
            q.push_back(top);
        }
        if is_white[bot] && !is_bg[bot] {
            is_bg[bot] = true;
            q.push_back(bot);
        }
    }
    for y in 0..ch {
        let left = y * cw;
        let right = y * cw + (cw - 1);
        if is_white[left] && !is_bg[left] {
            is_bg[left] = true;
            q.push_back(left);
        }
        if is_white[right] && !is_bg[right] {
            is_bg[right] = true;
            q.push_back(right);
        }
    }
    while let Some(idx) = q.pop_front() {
        let y = idx / cw;
        let x = idx % cw;
        if x > 0 {
            let ni = idx - 1;
            if is_white[ni] && !is_bg[ni] {
                is_bg[ni] = true;
                q.push_back(ni);
            }
        }
        if x + 1 < cw {
            let ni = idx + 1;
            if is_white[ni] && !is_bg[ni] {
                is_bg[ni] = true;
                q.push_back(ni);
            }
        }
        if y > 0 {
            let ni = idx - cw;
            if is_white[ni] && !is_bg[ni] {
                is_bg[ni] = true;
                q.push_back(ni);
            }
        }
        if y + 1 < ch {
            let ni = idx + cw;
            if is_white[ni] && !is_bg[ni] {
                is_bg[ni] = true;
                q.push_back(ni);
            }
        }
    }

    let mut fg: Vec<u8> = is_bg.iter().map(|&b| if b { 0 } else { 255 }).collect();

    // 连通域清除触碰左右边界的孤立细小碎边（如邻格帽尖越界）
    let mut visited = vec![false; n];
    for start in 0..n {
        if visited[start] || fg[start] == 0 {
            continue;
        }
        visited[start] = true;
        q.clear();
        q.push_back(start);
        let mut comp = Vec::new();
        let mut touches_side = false;
        while let Some(idx) = q.pop_front() {
            comp.push(idx);
            let y = idx / cw;
            let x = idx % cw;
            if x <= 1 || x + 2 >= cw {
                touches_side = true;
            }
            let y0 = y.saturating_sub(1);
            let y1 = (y + 1).min(ch - 1);
            let x0 = x.saturating_sub(1);
            let x1 = (x + 1).min(cw - 1);
            for ny in y0..=y1 {
                for nx in x0..=x1 {
                    let ni = ny * cw + nx;
                    if !visited[ni] && fg[ni] > 0 {
                        visited[ni] = true;
                        q.push_back(ni);
                    }
                }
            }
        }
        if touches_side && comp.len() < cfg.sliver_area_max {
            for idx in comp {
                fg[idx] = 0;
            }
        }
    }

    // 1px 抗锯齿柔边与浅白边去污（消除贴在深色草地背景上的锯齿白边）
    if cfg.defringe {
        let orig_fg = fg.clone();
        for y in 1..ch.saturating_sub(1) {
            for x in 1..cw.saturating_sub(1) {
                let idx = y * cw + x;
                if orig_fg[idx] == 0 {
                    continue;
                }
                let bg_n = (orig_fg[idx - 1] == 0) as u8
                    + (orig_fg[idx + 1] == 0) as u8
                    + (orig_fg[idx - cw] == 0) as u8
                    + (orig_fg[idx + cw] == 0) as u8;
                if bg_n > 0 {
                    let p = idx * 4;
                    let mn = cell[p].min(cell[p + 1]).min(cell[p + 2]);
                    if mn > 205 {
                        fg[idx] = fg[idx].saturating_sub(bg_n * 38);
                    } else {
                        fg[idx] = fg[idx].saturating_sub(bg_n * 18);
                    }
                }
            }
        }
    }

    let mut min_x = cw;
    let mut min_y = ch;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut any = false;
    for y in 0..ch {
        for x in 0..cw {
            if fg[y * cw + x] > 16 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return None;
    }

    let out_w = (max_x - min_x + 1) as u32;
    let out_h = (max_y - min_y + 1) as u32;
    let mut rgba = vec![0u8; (out_w * out_h * 4) as usize];
    for oy in 0..out_h as usize {
        for ox in 0..out_w as usize {
            let si = (min_y + oy) * cw + (min_x + ox);
            let di = (oy * out_w as usize + ox) * 4;
            rgba[di] = cell[si * 4];
            rgba[di + 1] = cell[si * 4 + 1];
            rgba[di + 2] = cell[si * 4 + 2];
            rgba[di + 3] = fg[si];
        }
    }
    Some(AlignedCel {
        rgba,
        width: out_w,
        height: out_h,
    })
}

/// 将 `cols × rows` 的手绘原画表自动切分为对齐的透明赛璐珞原画数组。
pub fn slice_cel_sheet_rgba(
    sheet_rgba: &[u8],
    sw: u32,
    sh: u32,
    cfg: &CelSheetSliceConfig,
) -> Vec<AlignedCel> {
    let cols = cfg.cols.max(1) as usize;
    let rows = cfg.rows.max(1) as usize;
    let cw = sw as usize / cols;
    let ch = sh as usize / rows;
    if cw < 4 || ch < 4 || sheet_rgba.len() < (sw * sh * 4) as usize {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(cols * rows);
    let mut cell = vec![0u8; cw * ch * 4];
    for r in 0..rows {
        for c in 0..cols {
            let x0 = c * cw;
            let y0 = r * ch;
            for cy in 0..ch {
                let src_row = ((y0 + cy) * sw as usize + x0) * 4;
                let dst_row = cy * cw * 4;
                let len = cw * 4;
                cell[dst_row..dst_row + len].copy_from_slice(&sheet_rgba[src_row..src_row + len]);
            }
            if let Some(cel) = process_single_cell(&cell, cw, ch, cfg) {
                out.push(cel);
            }
        }
    }
    out
}

/// 带环境光色和谐与定向接触阴影的赛璐珞叠加。
pub fn composite_cel_with_shadow_opts(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    cel: &AlignedCel,
    foot_x: f32,
    foot_y: f32,
    scale: f32,
    opts: &CelCompositeOptions,
) -> Vec<u8> {
    let mut out = bg_rgba.to_vec();
    let nw = (cel.width as f32 * scale).round().max(1.0) as i32;
    let nh = (cel.height as f32 * scale).round().max(1.0) as i32;
    let wi = w as i32;
    let hi = h as i32;

    // 1. 定向柔和脚底椭圆接触阴影
    let sh_op = opts.shadow_opacity.clamp(0.0, 0.85);
    if sh_op > 0.01 {
        let rx = (nw as f32 * 0.30).max(4.0);
        let ry = (nh as f32 * 0.048).max(2.0);
        let cx = foot_x + nw as f32 * opts.shadow_dx_ratio.clamp(-0.5, 0.5);
        let cy = foot_y - (nh as f32 * 0.02).max(1.0);
        let bx0 = (cx - rx).floor().max(0.0) as i32;
        let bx1 = (cx + rx).ceil().min((wi - 1) as f32) as i32;
        let by0 = (cy - ry).floor().max(0.0) as i32;
        let by1 = (cy + ry).ceil().min((hi - 1) as f32) as i32;
        for y in by0..=by1 {
            let dy = (y as f32 - cy) / ry;
            let dy2 = dy * dy;
            for x in bx0..=bx1 {
                let dx = (x as f32 - cx) / rx;
                let d2 = dx * dx + dy2;
                if d2 < 1.0 {
                    let falloff = (1.0 - d2) * (1.0 - d2);
                    let m = 1.0 - sh_op * falloff;
                    let i = ((y * wi + x) * 4) as usize;
                    out[i] = (out[i] as f32 * m) as u8;
                    out[i + 1] = (out[i + 1] as f32 * (m * 0.98 + 0.02)) as u8;
                    out[i + 2] = (out[i + 2] as f32 * (m * 0.95 + 0.05)) as u8;
                }
            }
        }
    }

    // 2. 双线性采样叠加赛璐珞（锚定底部中心 + 可选环境光色和谐）
    let tint_s = opts.env_tint_strength.clamp(0.0, 0.45);
    let tr = opts.env_tint_rgb[0] as f32 / 255.0;
    let tg = opts.env_tint_rgb[1] as f32 / 255.0;
    let tb = opts.env_tint_rgb[2] as f32 / 255.0;

    let x0 = (foot_x - nw as f32 * 0.5).round() as i32;
    let y0 = (foot_y - nh as f32).round() as i32;
    let inv_s = 1.0 / scale.max(1e-4);
    let dx0 = x0.max(0);
    let dy0 = y0.max(0);
    let dx1 = (x0 + nw).min(wi);
    let dy1 = (y0 + nh).min(hi);
    let cw_i = cel.width as i32;
    let ch_i = cel.height as i32;

    for dy in dy0..dy1 {
        let sy = ((dy - y0) as f32 * inv_s).clamp(0.0, (ch_i - 1) as f32);
        let sy0 = sy as i32;
        let sy1 = (sy0 + 1).min(ch_i - 1);
        let fy = sy - sy0 as f32;
        for dx in dx0..dx1 {
            let sx = ((dx - x0) as f32 * inv_s).clamp(0.0, (cw_i - 1) as f32);
            let sx0 = sx as i32;
            let sx1 = (sx0 + 1).min(cw_i - 1);
            let fx = sx - sx0 as f32;
            let i00 = ((sy0 * cw_i + sx0) * 4) as usize;
            let i10 = ((sy0 * cw_i + sx1) * 4) as usize;
            let i01 = ((sy1 * cw_i + sx0) * 4) as usize;
            let i11 = ((sy1 * cw_i + sx1) * 4) as usize;
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;
            let a = (cel.rgba[i00 + 3] as f32 * w00
                + cel.rgba[i10 + 3] as f32 * w10
                + cel.rgba[i01 + 3] as f32 * w01
                + cel.rgba[i11 + 3] as f32 * w11)
                * (1.0 / 255.0);
            if a <= 0.004 {
                continue;
            }
            let mut r = cel.rgba[i00] as f32 * w00 + cel.rgba[i10] as f32 * w10 + cel.rgba[i01] as f32 * w01 + cel.rgba[i11] as f32 * w11;
            let mut g = cel.rgba[i00 + 1] as f32 * w00 + cel.rgba[i10 + 1] as f32 * w10 + cel.rgba[i01 + 1] as f32 * w01 + cel.rgba[i11 + 1] as f32 * w11;
            let mut b = cel.rgba[i00 + 2] as f32 * w00 + cel.rgba[i10 + 2] as f32 * w10 + cel.rgba[i01 + 2] as f32 * w01 + cel.rgba[i11 + 2] as f32 * w11;
            if tint_s > 0.001 {
                r *= 1.0 - tint_s + tint_s * tr;
                g *= 1.0 - tint_s + tint_s * tg;
                b *= 1.0 - tint_s + tint_s * tb;
            }
            let di = ((dy * wi + dx) * 4) as usize;
            let inv_a = 1.0 - a;
            out[di] = (r * a + out[di] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            out[di + 1] = (g * a + out[di + 1] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            out[di + 2] = (b * a + out[di + 2] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            out[di + 3] = 255;
        }
    }
    out
}

/// 简化接口：使用默认环境光色和谐并指定阴影透明度叠加赛璐珞。
pub fn composite_cel_with_shadow(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    cel: &AlignedCel,
    foot_x: f32,
    foot_y: f32,
    scale: f32,
    shadow_opacity: f32,
) -> Vec<u8> {
    let opts = CelCompositeOptions {
        shadow_opacity,
        env_tint_strength: 0.0,
        shadow_dx_ratio: 0.0,
        ..Default::default()
    };
    composite_cel_with_shadow_opts(bg_rgba, w, h, cel, foot_x, foot_y, scale, &opts)
}

/// 按传统律表（`XSheetEntry`）多核并行渲染完整无叠化逐帧序列（支持光照与阴影参数）。
pub fn render_xsheet_sequence_opts(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    cels: &[AlignedCel],
    entries: &[XSheetEntry],
    opts: &CelCompositeOptions,
) -> Vec<Vec<u8>> {
    if cels.is_empty() || entries.is_empty() {
        return Vec::new();
    }
    let mut rendered: Vec<Option<Vec<u8>>> = vec![None; entries.len()];
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(entries.len())
        .max(1);
    let chunk = (entries.len() + threads - 1) / threads;

    std::thread::scope(|s| {
        for (ci, slot_slice) in rendered.chunks_mut(chunk).enumerate() {
            let start = ci * chunk;
            s.spawn(move || {
                for (off, slot) in slot_slice.iter_mut().enumerate() {
                    let e = &entries[start + off];
                    if let Some(cel) = cels.get(e.cel_index) {
                        *slot = Some(composite_cel_with_shadow_opts(
                            bg_rgba,
                            w,
                            h,
                            cel,
                            e.foot_x,
                            e.foot_y,
                            e.scale,
                            opts,
                        ));
                    }
                }
            });
        }
    });

    let mut out = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        if let Some(frame) = rendered[i].take() {
            for _ in 0..e.hold_frames.max(1) {
                out.push(frame.clone());
            }
        }
    }
    out
}

/// 简化接口：按默认选项渲染律表序列。
pub fn render_xsheet_sequence(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    cels: &[AlignedCel],
    entries: &[XSheetEntry],
    shadow_opacity: f32,
) -> Vec<Vec<u8>> {
    let opts = CelCompositeOptions {
        shadow_opacity,
        env_tint_strength: 0.0,
        shadow_dx_ratio: 0.0,
        ..Default::default()
    };
    render_xsheet_sequence_opts(bg_rgba, w, h, cels, entries, &opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_flood_removes_outer_white_but_preserves_interior_white_apron() {
        let (sw, sh) = (40u32, 40u32);
        let mut sheet = vec![255u8; (sw * sh * 4) as usize];
        for y in 8..32 {
            for x in 10..30 {
                let i = ((y * sw + x) * 4) as usize;
                let inside_apron = (15..25).contains(&x) && (14..26).contains(&y);
                if inside_apron {
                    sheet[i] = 255;
                    sheet[i + 1] = 255;
                    sheet[i + 2] = 255;
                } else {
                    sheet[i] = 60;
                    sheet[i + 1] = 120;
                    sheet[i + 2] = 210;
                }
                sheet[i + 3] = 255;
            }
        }
        for y in 18..22 {
            for x in 0..2 {
                let i = ((y * sw + x) * 4) as usize;
                sheet[i] = 220;
                sheet[i + 1] = 180;
                sheet[i + 2] = 70;
                sheet[i + 3] = 255;
            }
        }

        let cfg = CelSheetSliceConfig {
            cols: 1,
            rows: 1,
            sliver_area_max: 50,
            defringe: true,
            ..Default::default()
        };
        let cels = slice_cel_sheet_rgba(&sheet, sw, sh, &cfg);
        assert_eq!(cels.len(), 1);
        let cel = &cels[0];
        assert_eq!((cel.width, cel.height), (20, 24), "sliver must be excluded from bbox");
        let center_i = ((12 * cel.width + 10) * 4) as usize;
        assert_eq!(cel.rgba[center_i + 3], 255, "interior white apron must stay opaque!");
        // 边界像素应经过 1px 抗锯齿柔化 (0 < alpha < 255)
        let edge_i = (0 * cel.width + 10) as usize * 4;
        assert!(cel.rgba[edge_i + 3] > 0 && cel.rgba[edge_i + 3] < 255, "edge should be anti-aliased");
    }

    #[test]
    fn build_xsheet_path_generates_smooth_perspective_entries() {
        let entries = build_xsheet_path_entries(&[0, 1, 2, 3], 2, (100.0, 600.0, 1.0), (400.0, 500.0, 0.4));
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].hold_frames, 2);
        assert!((entries[0].foot_x - 100.0).abs() < 1e-3);
        assert!((entries[3].foot_x - 400.0).abs() < 1e-3);
        assert!((entries[3].scale - 0.4).abs() < 1e-3);
    }

    #[test]
    fn xsheet_expands_holds_and_draws_grounded_contact_shadow_with_env_tint() {
        let (w, h) = (100u32, 80u32);
        let bg = vec![180u8; (w * h * 4) as usize];
        let cel = AlignedCel {
            rgba: {
                let mut r = vec![0u8; 20 * 30 * 4];
                for px in r.chunks_exact_mut(4) {
                    px[0] = 50;
                    px[1] = 100;
                    px[2] = 200;
                    px[3] = 255;
                }
                r
            },
            width: 20,
            height: 30,
        };
        let entries = vec![
            XSheetEntry { cel_index: 0, hold_frames: 2, foot_x: 50.0, foot_y: 65.0, scale: 1.0 },
            XSheetEntry { cel_index: 0, hold_frames: 3, foot_x: 60.0, foot_y: 65.0, scale: 1.0 },
        ];
        let opts = CelCompositeOptions {
            shadow_opacity: 0.35,
            shadow_dx_ratio: -0.1,
            env_tint_rgb: [255, 230, 180],
            env_tint_strength: 0.15,
        };
        let seq = render_xsheet_sequence_opts(&bg, w, h, &[cel], &entries, &opts);
        assert_eq!(seq.len(), 5);
        let p_shadow = ((64 * w + 48) * 4) as usize;
        assert!(seq[0][p_shadow] < 170, "expected grounded shadow darkening");
        // 环境光色暖化应让蓝色通道略低于原始 200
        let p_body = ((50 * w + 50) * 4) as usize;
        assert!(seq[0][p_body + 2] < 196, "expected warm env tint on blue channel, got {}", seq[0][p_body + 2]);
    }
}
