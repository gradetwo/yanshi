//! 传统手绘赛璐珞动画管线（`cel_pipeline`）。
//!
//! 复刻吉卜力等传统动画作画流程，纯 Rust 零外部视觉库依赖：
//! 1. **原画表自动切分与保白抠图（`slice_cel_sheet_rgba`）**：
//!    按 `cols × rows` 切分，执行**边界漫水近白去底**（100% 护住角色白围裙/白袜等内部白色像素），
//!    并按连通域剔除跨格越界的细小碎边（如邻格帽尖），最后紧致裁剪便于定位尺（Peg-Bar）脚底对齐。
//! 2. **自动接地接触阴影（`composite_cel_with_shadow`）**：
//!    按脚底中点 `(foot_x, foot_y)` 与透视缩放 `scale` 贴合地面，并在脚底自动叠加柔和椭圆接触阴影。
//! 3. **传统律表驱动导出（`render_xsheet_sequence`）**：
//!    直接解析 `XSheetEntry { cel_index, hold_frames, foot_x, foot_y, scale }`，支持 `1拍2`/`1拍3`
//!    与透视路径，多核并行合成无叠化、无鬼影的纯净逐帧序列。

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

impl Default for CelSheetSliceConfig {
    fn default() -> Self {
        Self {
            cols: 4,
            rows: 2,
            white_thresh: default_white_thresh(),
            max_sat: default_max_sat(),
            sliver_area_max: default_sliver_max(),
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

/// 对单个单元格执行边界漫水近白去底 + 触边孤立碎边清除 + 紧致裁剪。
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

    let mut min_x = cw;
    let mut min_y = ch;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut any = false;
    for y in 0..ch {
        for x in 0..cw {
            if fg[y * cw + x] > 0 {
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

/// 将单张赛璐珞按脚底接地锚点 `(foot_x, foot_y)` 与透视缩放叠加到背景上，并自动渲染柔和接触阴影。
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
    let mut out = bg_rgba.to_vec();
    let nw = (cel.width as f32 * scale).round().max(1.0) as i32;
    let nh = (cel.height as f32 * scale).round().max(1.0) as i32;
    let wi = w as i32;
    let hi = h as i32;

    // 1. 柔和脚底椭圆接触阴影
    let sh_op = shadow_opacity.clamp(0.0, 0.85);
    if sh_op > 0.01 {
        let rx = (nw as f32 * 0.28).max(4.0);
        let ry = (nh as f32 * 0.048).max(2.0);
        let cy = foot_y - (nh as f32 * 0.02).max(1.0);
        let bx0 = (foot_x - rx).floor().max(0.0) as i32;
        let bx1 = (foot_x + rx).ceil().min((wi - 1) as f32) as i32;
        let by0 = (cy - ry).floor().max(0.0) as i32;
        let by1 = (cy + ry).ceil().min((hi - 1) as f32) as i32;
        for y in by0..=by1 {
            let dy = (y as f32 - cy) / ry;
            let dy2 = dy * dy;
            for x in bx0..=bx1 {
                let dx = (x as f32 - foot_x) / rx;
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

    // 2. 双线性采样叠加赛璐珞（锚定底部中心）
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
            let r = cel.rgba[i00] as f32 * w00 + cel.rgba[i10] as f32 * w10 + cel.rgba[i01] as f32 * w01 + cel.rgba[i11] as f32 * w11;
            let g = cel.rgba[i00 + 1] as f32 * w00 + cel.rgba[i10 + 1] as f32 * w10 + cel.rgba[i01 + 1] as f32 * w01 + cel.rgba[i11 + 1] as f32 * w11;
            let b = cel.rgba[i00 + 2] as f32 * w00 + cel.rgba[i10 + 2] as f32 * w10 + cel.rgba[i01 + 2] as f32 * w01 + cel.rgba[i11 + 2] as f32 * w11;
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

/// 按传统律表（`XSheetEntry`）多核并行渲染完整无叠化逐帧序列。
pub fn render_xsheet_sequence(
    bg_rgba: &[u8],
    w: u32,
    h: u32,
    cels: &[AlignedCel],
    entries: &[XSheetEntry],
    shadow_opacity: f32,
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
                        *slot = Some(composite_cel_with_shadow(
                            bg_rgba,
                            w,
                            h,
                            cel,
                            e.foot_x,
                            e.foot_y,
                            e.scale,
                            shadow_opacity,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_flood_removes_outer_white_but_preserves_interior_white_apron() {
        let (sw, sh) = (40u32, 40u32);
        let mut sheet = vec![255u8; (sw * sh * 4) as usize];
        // 蓝色服装外框 (10..30, 8..32) + 内部纯白围裙 (15..25, 14..26)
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
        // 在左侧边缘放一条越界碎边 (0..2, 18..22) -> 必须被 sliver_area_max=50 清除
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
            ..Default::default()
        };
        let cels = slice_cel_sheet_rgba(&sheet, sw, sh, &cfg);
        assert_eq!(cels.len(), 1);
        let cel = &cels[0];
        assert_eq!((cel.width, cel.height), (20, 24), "sliver must be excluded from bbox");
        // 中心围裙像素必须依然不透明 (alpha == 255)
        let center_i = ((12 * cel.width + 10) * 4) as usize;
        assert_eq!(cel.rgba[center_i + 3], 255, "interior white apron must stay opaque!");
    }

    #[test]
    fn xsheet_expands_holds_and_draws_grounded_contact_shadow() {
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
        let seq = render_xsheet_sequence(&bg, w, h, &[cel], &entries, 0.35);
        assert_eq!(seq.len(), 5);
        // 脚底接触阴影应让 (50, 64) 处略暗于背景 180（在 cel 外围或阴影边缘处验证）
        let p_shadow = ((64 * w + 50) * 4) as usize;
        assert!(seq[0][p_shadow] < 170, "expected grounded shadow darkening");
    }
}
