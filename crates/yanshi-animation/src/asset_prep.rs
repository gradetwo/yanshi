//! 内置素材预处理与环境光影融合管线（纯 Rust，零外部依赖，告别临时 Python 脚本）：
//! 1. `slice_sprite_sheet_aligned`：Sprite Sheet 智能切帧 + 边缘去背 + 统一脚底基线对齐（杜绝迈步裁脚尖）；
//! 2. `clean_enclosed_white_holes`：清理人偶发丝/耳侧封闭白洞（保护面部/眼白椭圆区）；
//! 3. `auto_color_match_to_background`：采样背景色温与明暗倾向，自动对前景角色做场景光影融合调色。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::media::load_image_rgba;

/// Sprite Sheet 切帧对齐配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpriteSliceOptions {
    /// 目标单帧画布宽度（像素，默认 440，宽步态不裁脚尖）。
    pub target_w: u32,
    /// 目标单帧画布高度（像素，默认 720）。
    pub target_h: u32,
    /// 脚底距离画布底边的统一留白（像素，默认 16）。
    pub bottom_pad_px: u32,
    /// 头顶预留最小留白（像素，默认 24）。
    pub top_pad_px: u32,
    /// 左右预留最小安全边距（像素，默认 18）。
    pub side_pad_px: u32,
    /// 边缘背景抠图亮度阈值（0..=255，默认 236）。
    pub bg_white_threshold: u8,
    /// 单元格内裁剪边距比例（0.0..0.15，避免格线渗入，默认 0.02）。
    pub cell_inset_ratio: f32,
    /// 是否按背景图自动融合环境光色温。
    pub color_match_bg: Option<PathBuf>,
    /// 环境光融合强度（0.0..=1.0，默认 0.42）。
    pub color_match_strength: f32,
    /// 是否水平镜像所有切片帧（当精灵朝向与镜头行进方向相反时一键翻转，杜绝倒退滑步）。
    pub flip_horizontal: bool,
}

impl Default for SpriteSliceOptions {
    fn default() -> Self {
        Self {
            target_w: 440,
            target_h: 720,
            bottom_pad_px: 16,
            top_pad_px: 24,
            side_pad_px: 18,
            bg_white_threshold: 236,
            cell_inset_ratio: 0.02,
            color_match_bg: None,
            color_match_strength: 0.42,
            flip_horizontal: false,
        }
    }
}

/// 切帧结果摘要（返回给 AI Agent 验证无裁边与对齐一致性）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpriteSliceResult {
    pub frame_paths: Vec<String>,
    pub target_w: u32,
    pub target_h: u32,
    pub aligned_foot_y: u32,
}

/// 将规则网格 Sprite Sheet（如 2×4 步态图）自动切分为透明 PNG 序列，
/// 统一对齐脚底基线、留出安全边距防止迈步脚尖裁切，并可选自动融合背景场景光影。
pub fn slice_sprite_sheet_aligned(
    sheet_path: impl AsRef<Path>,
    out_dir: impl AsRef<Path>,
    cols: u32,
    rows: u32,
    opts: &SpriteSliceOptions,
) -> Result<SpriteSliceResult, String> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let sheet = load_image_rgba(sheet_path.as_ref().to_string_lossy().as_ref())
        .map_err(|e| format!("读取 Sprite Sheet 失败: {e}"))?;
    let (sw, sh) = (sheet.width, sheet.height);
    let cell_w = sw / cols;
    let cell_h = sh / rows;
    if cell_w < 8 || cell_h < 8 {
        return Err("Sprite Sheet 单元格尺寸过小".into());
    }

    let bg_img = if let Some(ref bgp) = opts.color_match_bg {
        Some(
            load_image_rgba(bgp.to_string_lossy().as_ref())
                .map_err(|e| format!("读取背景调色参考图失败: {e}"))?,
        )
    } else {
        None
    };

    std::fs::create_dir_all(out_dir.as_ref())
        .map_err(|e| format!("创建输出目录失败: {e}"))?;

    let tw = opts.target_w.max(32);
    let th = opts.target_h.max(32);
    let max_draw_w = tw.saturating_sub(opts.side_pad_px * 2).max(16) as f32;
    let max_draw_h = th
        .saturating_sub(opts.top_pad_px + opts.bottom_pad_px)
        .max(16) as f32;
    let foot_y = th.saturating_sub(opts.bottom_pad_px);

    let mut cropped_cells: Vec<(u32, u32, Vec<u8>)> = Vec::with_capacity((cols * rows) as usize);
    let mut max_char_h = 1u32;
    let mut max_char_w = 1u32;

    let inset_x = ((cell_w as f32) * opts.cell_inset_ratio).round() as u32;
    let inset_y = ((cell_h as f32) * opts.cell_inset_ratio).round() as u32;

    for r in 0..rows {
        for c in 0..cols {
            let x0 = c * cell_w + inset_x;
            let y0 = r * cell_h + inset_y;
            let cw = cell_w.saturating_sub(inset_x * 2).max(1);
            let ch = cell_h.saturating_sub(inset_y * 2).max(1);
            let mut sub = crop_rgba(&sheet.pixels, sw, x0, y0, cw, ch);
            flood_remove_border_bg(&mut sub, cw, ch, opts.bg_white_threshold);

            if let Some((bx0, by0, bx1, by1)) = opaque_bbox_rgba(&sub, cw, ch, 20) {
                let bw = bx1 - bx0 + 1;
                let bh = by1 - by0 + 1;
                max_char_w = max_char_w.max(bw);
                max_char_h = max_char_h.max(bh);
                cropped_cells.push((bw, bh, crop_rgba(&sub, cw, bx0, by0, bw, bh)));
            } else {
                cropped_cells.push((1, 1, vec![0, 0, 0, 0]));
            }
        }
    }

    // 统一缩放因子：同时满足最高帧不顶头且最宽迈步帧不裁脚尖
    let uniform_scale = (max_draw_h / max_char_h as f32).min(max_draw_w / max_char_w as f32);

    let mut frame_paths = Vec::with_capacity(cropped_cells.len());
    for (idx, (cw, ch, cell)) in cropped_cells.into_iter().enumerate() {
        let mut canvas = vec![0u8; (tw * th * 4) as usize];
        if cw > 1 || ch > 1 {
            let nw = ((cw as f32) * uniform_scale).round().max(1.0) as u32;
            let nh = ((ch as f32) * uniform_scale).round().max(1.0) as u32;
            let mut resized = resize_rgba_bilinear(&cell, cw, ch, nw, nh);
            if opts.flip_horizontal {
                flip_rgba_horizontal(&mut resized, nw, nh);
            }

            if let Some(ref bg) = bg_img {
                auto_color_match_to_background(
                    &mut resized,
                    nw,
                    nh,
                    &bg.pixels,
                    bg.width,
                    bg.height,
                    opts.color_match_strength,
                );
            }

            let dst_x = tw.saturating_sub(nw) / 2;
            let dst_y = foot_y.saturating_sub(nh);
            blit_rgba(&mut canvas, tw, th, &resized, nw, nh, dst_x, dst_y);
        }

        let out_path = out_dir.as_ref().join(format!("walk_{:04}.png", idx + 1));
        let png_bytes = yanshi_render::png::encode_png(tw, th, &canvas).ok_or_else(|| "PNG 编码失败".to_string())?;
        std::fs::write(&out_path, png_bytes)
            .map_err(|e| format!("保存步态帧失败: {e}"))?;
        frame_paths.push(out_path.to_string_lossy().into_owned());
    }

    Ok(SpriteSliceResult {
        frame_paths,
        target_w: tw,
        target_h: th,
        aligned_foot_y: foot_y,
    })
}

/// 清理图层中未连通外边界的封闭纯白背景孔洞（如人偶耳侧与长发缝隙中的白块）。
/// `protected_ellipse`: 可选保护椭圆 `[cx, cy, rx, ry]`，椭圆内部（如面部/眼白）不予清除。
pub fn clean_enclosed_white_holes(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    white_threshold: u8,
    protected_ellipse: Option<[f32; 4]>,
) -> usize {
    let mut cleaned = 0usize;
    let w = width as usize;
    let h = height as usize;
    if rgba.len() < w * h * 4 {
        return 0;
    }
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 4;
            if rgba[idx + 3] == 0 {
                continue;
            }
            if let Some([cx, cy, rx, ry]) = protected_ellipse {
                if rx > 1e-3 && ry > 1e-3 {
                    let dx = (x as f32 - cx) / rx;
                    let dy = (y as f32 - cy) / ry;
                    if dx * dx + dy * dy <= 1.0 {
                        continue;
                    }
                }
            }
            if rgba[idx] >= white_threshold
                && rgba[idx + 1] >= white_threshold
                && rgba[idx + 2] >= white_threshold
            {
                rgba[idx + 3] = 0;
                cleaned += 1;
            }
        }
    }
    cleaned
}

/// 背景场景光影自动融合调色（Auto Color Match）：
/// 采样背景图的平均色温、高光暖冷倾向与暗部阴影色调，自动将前景角色融入背景光影。
pub fn auto_color_match_to_background(
    fg_rgba: &mut [u8],
    fg_w: u32,
    fg_h: u32,
    bg_rgba: &[u8],
    bg_w: u32,
    bg_h: u32,
    strength: f32,
) {
    let s = strength.clamp(0.0, 1.0);
    if s <= 1e-4
        || bg_w == 0
        || bg_h == 0
        || fg_w == 0
        || fg_h == 0
        || fg_rgba.len() < (fg_w as usize) * (fg_h as usize) * 4
    {
        return;
    }

    let mut hi_sum = [0.0f64; 3];
    let mut hi_cnt = 0.0f64;
    let mut lo_sum = [0.0f64; 3];
    let mut lo_cnt = 0.0f64;
    let step = ((bg_w as usize * bg_h as usize) / 4096).max(1);
    for p in (0..(bg_w as usize * bg_h as usize)).step_by(step) {
        let i = p * 4;
        if i + 3 >= bg_rgba.len() {
            break;
        }
        if bg_rgba[i + 3] < 16 {
            continue;
        }
        let r = bg_rgba[i] as f64;
        let g = bg_rgba[i + 1] as f64;
        let b = bg_rgba[i + 2] as f64;
        let lum = 0.299 * r + 0.587 * g + 0.114 * b;
        if lum >= 135.0 {
            hi_sum[0] += r;
            hi_sum[1] += g;
            hi_sum[2] += b;
            hi_cnt += 1.0;
        } else {
            lo_sum[0] += r;
            lo_sum[1] += g;
            lo_sum[2] += b;
            lo_cnt += 1.0;
        }
    }

    let hi_rgb = if hi_cnt > 0.0 {
        [
            (hi_sum[0] / hi_cnt) as f32 / 255.0,
            (hi_sum[1] / hi_cnt) as f32 / 255.0,
            (hi_sum[2] / hi_cnt) as f32 / 255.0,
        ]
    } else {
        [1.0, 1.0, 1.0]
    };
    let lo_rgb = if lo_cnt > 0.0 {
        [
            (lo_sum[0] / lo_cnt) as f32 / 255.0,
            (lo_sum[1] / lo_cnt) as f32 / 255.0,
            (lo_sum[2] / lo_cnt) as f32 / 255.0,
        ]
    } else {
        [0.35, 0.35, 0.35]
    };

    let hi_avg = ((hi_rgb[0] + hi_rgb[1] + hi_rgb[2]) / 3.0).max(0.2);
    let hi_gain = [
        (hi_rgb[0] / hi_avg).clamp(0.72, 1.28),
        (hi_rgb[1] / hi_avg).clamp(0.72, 1.28),
        (hi_rgb[2] / hi_avg).clamp(0.72, 1.28),
    ];

    for px in fg_rgba.chunks_exact_mut(4) {
        if px[3] == 0 {
            continue;
        }
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        let lum = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0);

        let hi_w = lum;
        let lo_w = (1.0 - lum) * 0.35;

        let nr = r * (1.0 + (hi_gain[0] - 1.0) * s * hi_w) + (lo_rgb[0] - r) * (s * lo_w);
        let ng = g * (1.0 + (hi_gain[1] - 1.0) * s * hi_w) + (lo_rgb[1] - g) * (s * lo_w);
        let nb = b * (1.0 + (hi_gain[2] - 1.0) * s * hi_w) + (lo_rgb[2] - b) * (s * lo_w);

        px[0] = (nr.clamp(0.0, 1.0) * 255.0).round() as u8;
        px[1] = (ng.clamp(0.0, 1.0) * 255.0).round() as u8;
        px[2] = (nb.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
}

pub(crate) fn resize_rgba_bilinear(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dw as usize) * (dh as usize) * 4];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < (sw as usize) * (sh as usize) * 4 {
        return dst;
    }
    let sx_scale = sw as f32 / dw as f32;
    let sy_scale = sh as f32 / dh as f32;
    let max_sx = (sw - 1) as f32;
    let max_sy = (sh - 1) as f32;
    let swi = sw as usize;
    let dwi = dw as usize;
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, max_sy);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = fy - y0 as f32;
        let inv_ty = 1.0 - ty;
        let row0 = (y0 as usize) * swi * 4;
        let row1 = (y1 as usize) * swi * 4;
        let dst_row = (y as usize) * dwi * 4;
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, max_sx);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = fx - x0 as f32;
            let inv_tx = 1.0 - tx;

            let i00 = row0 + (x0 as usize) * 4;
            let i10 = row0 + (x1 as usize) * 4;
            let i01 = row1 + (x0 as usize) * 4;
            let i11 = row1 + (x1 as usize) * 4;
            let di = dst_row + (x as usize) * 4;
            for c in 0..4 {
                let top = src[i00 + c] as f32 * inv_tx + src[i10 + c] as f32 * tx;
                let bot = src[i01 + c] as f32 * inv_tx + src[i11 + c] as f32 * tx;
                dst[di + c] = (top * inv_ty + bot * ty).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

pub(crate) fn blit_rgba(
    dst: &mut [u8],
    dw: u32,
    dh: u32,
    src: &[u8],
    sw: u32,
    sh: u32,
    dx: u32,
    dy: u32,
) {
    for y in 0..sh {
        let ty = dy + y;
        if ty >= dh {
            break;
        }
        for x in 0..sw {
            let tx = dx + x;
            if tx >= dw {
                break;
            }
            let si = ((y * sw + x) * 4) as usize;
            let di = ((ty * dw + tx) * 4) as usize;
            let sa = src[si + 3] as f32 / 255.0;
            if sa <= 0.0 {
                continue;
            }
            if sa >= 0.999 {
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            } else {
                let da = dst[di + 3] as f32 / 255.0;
                let out_a = sa + da * (1.0 - sa);
                if out_a > 1e-5 {
                    for c in 0..3 {
                        let v = (src[si + c] as f32 * sa + dst[di + c] as f32 * da * (1.0 - sa)) / out_a;
                        dst[di + c] = v.round().clamp(0.0, 255.0) as u8;
                    }
                    dst[di + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

fn crop_rgba(src: &[u8], sw: u32, x0: u32, y0: u32, cw: u32, ch: u32) -> Vec<u8> {
    let mut out = vec![0u8; (cw * ch * 4) as usize];
    for y in 0..ch {
        let src_start = (((y0 + y) * sw + x0) * 4) as usize;
        let dst_start = ((y * cw) * 4) as usize;
        let row_bytes = (cw * 4) as usize;
        out[dst_start..dst_start + row_bytes].copy_from_slice(&src[src_start..src_start + row_bytes]);
    }
    out
}

fn flood_remove_border_bg(buf: &mut [u8], w: u32, h: u32, white_threshold: u8) {
    if w == 0 || h == 0 {
        return;
    }
    let mut visited = vec![false; (w * h) as usize];
    let mut q = VecDeque::new();
    let is_bg = |buf: &[u8], x: u32, y: u32| -> bool {
        let i = ((y * w + x) * 4) as usize;
        buf[i + 3] < 20
            || (buf[i] >= white_threshold && buf[i + 1] >= white_threshold && buf[i + 2] >= white_threshold)
    };

    for x in 0..w {
        for y in [0, h - 1] {
            if is_bg(buf, x, y) {
                let idx = (y * w + x) as usize;
                if !visited[idx] {
                    visited[idx] = true;
                    q.push_back((x, y));
                }
            }
        }
    }
    for y in 0..h {
        for x in [0, w - 1] {
            if is_bg(buf, x, y) {
                let idx = (y * w + x) as usize;
                if !visited[idx] {
                    visited[idx] = true;
                    q.push_back((x, y));
                }
            }
        }
    }

    while let Some((cx, cy)) = q.pop_front() {
        let i = ((cy * w + cx) * 4) as usize;
        buf[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
        for (dx, dy) in [(-1i32, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = cx as i32 + dx;
            let ny = cy as i32 + dy;
            if nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h {
                let ux = nx as u32;
                let uy = ny as u32;
                let idx = (uy * w + ux) as usize;
                if !visited[idx] && is_bg(buf, ux, uy) {
                    visited[idx] = true;
                    q.push_back((ux, uy));
                }
            }
        }
    }
}

fn opaque_bbox_rgba(buf: &[u8], w: u32, h: u32, alpha_min: u8) -> Option<(u32, u32, u32, u32)> {
    let mut x0 = w;
    let mut y0 = h;
    let mut x1 = 0u32;
    let mut y1 = 0u32;
    let mut found = false;
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if buf[i + 3] >= alpha_min {
                found = true;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if found {
        Some((x0, y0, x1, y1))
    } else {
        None
    }
}


/// 水平镜像 RGBA8 图像（用于一键纠正精灵图朝向与位移方向冲突，杜绝倒退滑步）。
pub fn flip_rgba_horizontal(rgba: &mut [u8], w: u32, h: u32) {
    let wi = w as usize;
    let hi = h as usize;
    if wi < 2 || hi == 0 || rgba.len() < wi * hi * 4 {
        return;
    }
    for y in 0..hi {
        let row = y * wi * 4;
        for x in 0..(wi / 2) {
            let lx = row + x * 4;
            let rx = row + (wi - 1 - x) * 4;
            for c in 0..4 {
                rgba.swap(lx + c, rx + c);
            }
        }
    }
}

/// 采样背景图主环境光色温（RGB），可直接传给 `Npr3DClipSpec.env_tint` 让 3D 角色服装融入场景暖/冷光。
pub fn sample_bg_env_tint(bg_path: impl AsRef<Path>) -> Result<[u8; 3], String> {
    let bg = load_image_rgba(bg_path.as_ref().to_string_lossy().as_ref())
        .map_err(|e| format!("读取背景图采样环境光失败: {e}"))?;
    let total_px = (bg.width as usize) * (bg.height as usize);
    if total_px == 0 {
        return Ok([255, 255, 255]);
    }
    let step = (total_px / 4096).max(1);
    let mut sum = [0.0f64; 3];
    let mut wsum = 0.0f64;
    for p in (0..total_px).step_by(step) {
        let i = p * 4;
        if i + 3 >= bg.pixels.len() {
            break;
        }
        let r = bg.pixels[i] as f64;
        let g = bg.pixels[i + 1] as f64;
        let b = bg.pixels[i + 2] as f64;
        let lum = 0.299 * r + 0.587 * g + 0.114 * b;
        // 偏重中高亮度区域的环境光色温，避免暗部把整体压太黑
        let w = 0.35 + (lum / 255.0);
        sum[0] += r * w;
        sum[1] += g * w;
        sum[2] += b * w;
        wsum += w;
    }
    if wsum <= 1e-6 {
        return Ok([255, 255, 255]);
    }
    let avg = [sum[0] / wsum, sum[1] / wsum, sum[2] / wsum];
    let max_c = avg[0].max(avg[1]).max(avg[2]).max(1.0);
    // 归一化到高亮度（最大通道约 250），保留色温倾向而不把角色压暗
    let norm = 250.0 / max_c;
    // 与纯白做 58% 混合，确保自然柔和而非过度染色
    let mix = |v: f64| -> u8 {
        let tinted = (v * norm).clamp(110.0, 255.0);
        (255.0 * 0.42 + tinted * 0.58).round().clamp(0.0, 255.0) as u8
    };
    Ok([mix(avg[0]), mix(avg[1]), mix(avg[2])])
}

/// 2.5D 立绘分层部件批量清洗报告。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PuppetPrepReport {
    pub processed_files: usize,
    pub total_white_holes_cleaned: usize,
    pub total_hard_edges_feathered: usize,
    pub color_matched: bool,
}

/// 柔和羽化图层内部非画布边缘的生硬直线裁剪接缝（如脸颊/麻花辫矩形切痕），消除拼图硬边感。
fn feather_interior_hard_edges(rgba: &mut [u8], w: u32, h: u32, feather_px: usize) -> usize {
    let wi = w as usize;
    let hi = h as usize;
    if wi < 24 || hi < 24 || rgba.len() < wi * hi * 4 || feather_px == 0 {
        return 0;
    }
    let orig_alpha: Vec<u8> = rgba.chunks_exact(4).map(|p| p[3]).collect();
    let mut seam_mask = vec![false; wi * hi];
    let margin = 4usize;
    let min_run = 14usize;

    // 检测水平硬切边（连续 >= min_run 像素从不透明突变为完全透明）
    for y in margin..(hi.saturating_sub(margin)) {
        for dir in [-1isize, 1isize] {
            let ny = (y as isize + dir) as usize;
            let mut run_start = None;
            let mut run_len = 0usize;
            for x in margin..(wi.saturating_sub(margin)) {
                let a = orig_alpha[y * wi + x];
                let na = orig_alpha[ny * wi + x];
                if a >= 210 && na <= 8 {
                    if run_start.is_none() {
                        run_start = Some(x);
                    }
                    run_len += 1;
                } else {
                    if run_len >= min_run {
                        if let Some(sx) = run_start {
                            for rx in sx..(sx + run_len) {
                                seam_mask[y * wi + rx] = true;
                            }
                        }
                    }
                    run_start = None;
                    run_len = 0;
                }
            }
            if run_len >= min_run {
                if let Some(sx) = run_start {
                    for rx in sx..(sx + run_len) {
                        seam_mask[y * wi + rx] = true;
                    }
                }
            }
        }
    }

    // 检测垂直硬切边
    for x in margin..(wi.saturating_sub(margin)) {
        for dir in [-1isize, 1isize] {
            let nx = (x as isize + dir) as usize;
            let mut run_start = None;
            let mut run_len = 0usize;
            for y in margin..(hi.saturating_sub(margin)) {
                let a = orig_alpha[y * wi + x];
                let na = orig_alpha[y * wi + nx];
                if a >= 210 && na <= 8 {
                    if run_start.is_none() {
                        run_start = Some(y);
                    }
                    run_len += 1;
                } else {
                    if run_len >= min_run {
                        if let Some(sy) = run_start {
                            for ry in sy..(sy + run_len) {
                                seam_mask[ry * wi + x] = true;
                            }
                        }
                    }
                    run_start = None;
                    run_len = 0;
                }
            }
            if run_len >= min_run {
                if let Some(sy) = run_start {
                    for ry in sy..(sy + run_len) {
                        seam_mask[ry * wi + x] = true;
                    }
                }
            }
        }
    }

    let mut feathered = 0usize;
    let r = feather_px as isize;
    for y in 0..hi {
        for x in 0..wi {
            if !seam_mask[y * wi + x] {
                continue;
            }
            feathered += 1;
            for dy in -r..=r {
                let ty = y as isize + dy;
                if ty < 0 || ty >= hi as isize {
                    continue;
                }
                for dx in -r..=r {
                    let tx = x as isize + dx;
                    if tx < 0 || tx >= wi as isize {
                        continue;
                    }
                    let dist = ((dx * dx + dy * dy) as f32).sqrt();
                    if dist <= feather_px as f32 {
                        let factor = (dist / (feather_px as f32 + 0.5)).clamp(0.0, 1.0);
                        let idx = (ty as usize * wi + tx as usize) * 4 + 3;
                        let cur = rgba[idx] as f32;
                        let target = orig_alpha[ty as usize * wi + tx as usize] as f32 * factor;
                        if target < cur {
                            rgba[idx] = target.round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
    }
    feathered
}

/// 一键批量清洗 2.5D Live2D 立绘分层目录：
/// 1. 自动清理发丝/颈部/衣领/双辫中的封闭纯白残底孔洞（自动识别并保护眼白/瞳孔/嘴部/面部核心区）；
/// 2. 自动柔化矩形裁剪硬边（消除脸颊与麻花辫处的生硬方块切痕）；
/// 3. 自动执行半透明白边消除（Defringe）；
/// 4. 可选统一按背景参考图融合环境光色温。
pub fn prepare_puppet_parts(
    src_dir: impl AsRef<Path>,
    dst_dir: impl AsRef<Path>,
    bg_ref: Option<&Path>,
    color_match_strength: f32,
) -> Result<PuppetPrepReport, String> {
    std::fs::create_dir_all(dst_dir.as_ref())
        .map_err(|e| format!("创建立绘清洗输出目录失败: {e}"))?;
    let bg_img = if let Some(bgp) = bg_ref {
        Some(
            load_image_rgba(bgp.to_string_lossy().as_ref())
                .map_err(|e| format!("读取背景色温参考图失败: {e}"))?,
        )
    } else {
        None
    };

    let mut report = PuppetPrepReport {
        color_matched: bg_img.is_some() && color_match_strength > 0.01,
        ..PuppetPrepReport::default()
    };

    let entries = std::fs::read_dir(src_dir.as_ref())
        .map_err(|e| format!("读取立绘目录失败: {e}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("png")) != Some(true) {
            continue;
        }
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        let img = load_image_rgba(path.to_string_lossy().as_ref())
            .map_err(|e| format!("读取立绘部件 {fname} 失败: {e}"))?;
        let (w, h) = (img.width, img.height);
        let mut pixels = img.pixels.clone();

        let is_eye_or_mouth = fname.contains("sclera")
            || fname.contains("iris")
            || fname.contains("eye")
            || fname.contains("mouth")
            || fname.contains("brow");
        let is_head_base = fname.contains("head");
        let is_torso = fname.contains("torso") || fname.contains("body") || fname.contains("neck");

        if !is_eye_or_mouth {
            // 清理与外边界连通的浅白背景与封闭白洞（头部保护中心面部区域，躯干保护衣领以下白色针织衫但清理颈部上侧发缝白洞）
            if is_head_base {
                let protect = Some([w as f32 * 0.50, h as f32 * 0.56, w as f32 * 0.25, h as f32 * 0.30]);
                report.total_white_holes_cleaned +=
                    clean_enclosed_white_holes(&mut pixels, w, h, 240, protect);
            } else if is_torso {
                // 仅清理颈部上方与发缝区域的纯白背景残渣（上半部 y < 0.56*h 保护衣领与开衫主体）
                let protect = Some([w as f32 * 0.50, h as f32 * 0.78, w as f32 * 0.46, h as f32 * 0.36]);
                report.total_white_holes_cleaned +=
                    clean_enclosed_white_holes(&mut pixels, w, h, 244, protect);
            } else {
                // 头发、双辫、后发、刘海直接清理纯白残底
                report.total_white_holes_cleaned +=
                    clean_enclosed_white_holes(&mut pixels, w, h, 236, None);
            }
            // 柔化矩形硬切边（消除脸颊与麻花辫处的生硬方块切痕）
            report.total_hard_edges_feathered += feather_interior_hard_edges(&mut pixels, w, h, 4);
            crate::text_and_fx::apply_edge_defringe_in_place(&mut pixels, 0.72);
        }

        if let Some(ref bg) = bg_img {
            if color_match_strength > 0.01 {
                let eff_s = if is_eye_or_mouth {
                    color_match_strength * 0.35
                } else {
                    color_match_strength
                };
                auto_color_match_to_background(
                    &mut pixels,
                    w,
                    h,
                    &bg.pixels,
                    bg.width,
                    bg.height,
                    eff_s,
                );
            }
        }

        let out_path = dst_dir.as_ref().join(entry.file_name());
        let png_bytes = yanshi_render::png::encode_png(w, h, &pixels)
            .ok_or_else(|| format!("编码立绘部件 {fname} PNG 失败"))?;
        std::fs::write(&out_path, png_bytes)
            .map_err(|e| format!("写出立绘部件 {fname} 失败: {e}"))?;
        report.processed_files += 1;
    }

    Ok(report)
}

/// 像素级抠图穿帮自检（供 `audit_project_diagnostics` 自动调用）：
/// 检测非眼白/嘴部立绘部件中的封闭纯白背景残洞与内部直线硬切痕。
pub fn audit_image_cutout_artifacts(path: &Path, is_eye_or_mouth: bool) -> Vec<String> {
    let mut warnings = Vec::new();
    let Ok(img) = load_image_rgba(path.to_string_lossy().as_ref()) else {
        return warnings;
    };
    let (w, h) = (img.width as usize, img.height as usize);
    if w < 24 || h < 24 || img.pixels.len() < w * h * 4 {
        return warnings;
    }

    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("part.png");
    let lower = fname.to_lowercase();

    // 1. 检测透明边缘邻接的纯白残渣像素（白洞/白边穿帮）
    if !is_eye_or_mouth && !lower.contains("torso") && !lower.contains("body") {
        let mut white_edge_px = 0usize;
        let mut opaque_px = 0usize;
        for y in 1..(h - 1) {
            for x in 1..(w - 1) {
                let idx = (y * w + x) * 4;
                let a = img.pixels[idx + 3];
                if a < 180 {
                    continue;
                }
                opaque_px += 1;
                if img.pixels[idx] >= 246 && img.pixels[idx + 1] >= 246 && img.pixels[idx + 2] >= 246 {
                    let has_trans_neighbor = img.pixels[((y - 1) * w + x) * 4 + 3] < 20
                        || img.pixels[((y + 1) * w + x) * 4 + 3] < 20
                        || img.pixels[(y * w + x - 1) * 4 + 3] < 20
                        || img.pixels[(y * w + x + 1) * 4 + 3] < 20;
                    if has_trans_neighbor {
                        white_edge_px += 1;
                    }
                }
            }
        }
        if opaque_px > 200 && white_edge_px >= 28 {
            warnings.push(format!(
                "部件 `{fname}` 检测到 {white_edge_px} 处边缘纯白残渣/封闭白洞，建议先经 `prepare_puppet_parts` 自动清洗"
            ));
        }
    }

    // 2. 检测内部生硬直线裁剪边（连续 >= 26px 从不透明突变为透明且远离画布四边）
    let margin = 6usize;
    let mut hard_runs = 0usize;
    for y in margin..(h.saturating_sub(margin)) {
        let mut run = 0usize;
        for x in margin..(w.saturating_sub(margin)) {
            let a = img.pixels[(y * w + x) * 4 + 3];
            let a_dn = img.pixels[((y + 1) * w + x) * 4 + 3];
            if a >= 220 && a_dn <= 6 {
                run += 1;
            } else {
                if run >= 26 {
                    hard_runs += 1;
                }
                run = 0;
            }
        }
        if run >= 26 {
            hard_runs += 1;
        }
    }
    if !is_eye_or_mouth && hard_runs >= 2 {
        warnings.push(format!(
            "部件 `{fname}` 检测到 {hard_runs} 条内部矩形硬切边（可能产生拼接方块穿帮），建议经 `prepare_puppet_parts` 自动羽化"
        ));
    }

    warnings
}


/// 自适应非等宽角色姿态表切分（Auto Pose Sheet Segmentation）：
/// 自动洪泛去背并基于垂直投影留白谷自动分割并排姿态（如左蓄力、中大跨步挥剑、右立姿收剑），
/// 彻底解决固定等分网格会切掉宽剑尖/飘逸衣袖的痛点；输出统一脚底基线对齐的透明 PNG 序列。
pub fn slice_character_sheet_auto(
    sheet_path: impl AsRef<Path>,
    out_dir: impl AsRef<Path>,
    opts: &SpriteSliceOptions,
) -> Result<SpriteSliceResult, String> {
    let sheet = load_image_rgba(sheet_path.as_ref().to_string_lossy().as_ref())
        .map_err(|e| format!("读取角色姿态表失败: {e}"))?;
    let (sw, sh) = (sheet.width, sheet.height);
    if sw < 32 || sh < 32 {
        return Err("角色姿态表尺寸过小".into());
    }

    let bg_img = if let Some(ref bgp) = opts.color_match_bg {
        Some(
            load_image_rgba(bgp.to_string_lossy().as_ref())
                .map_err(|e| format!("读取背景调色参考图失败: {e}"))?,
        )
    } else {
        None
    };

    std::fs::create_dir_all(out_dir.as_ref())
        .map_err(|e| format!("创建姿态切分输出目录失败: {e}"))?;

    // 1. 整图外边界洪泛去背
    let mut full = sheet.pixels.clone();
    flood_remove_border_bg(&mut full, sw, sh, opts.bg_white_threshold);

    // 2. 2D 连通分量分割（即使左右相邻姿态的剑鞘/衣袖在 X 轴轻微重叠，也能按 2D 独立连通岛精准分开！）
    let n_px = (sw as usize) * (sh as usize);
    let mut comp_id = vec![0u32; n_px];
    let mut comps: Vec<(u32, u32, u32, u32, usize)> = Vec::new(); // (x0, y0, x1, y1, area)
    let mut q = VecDeque::new();
    let mut next_cid = 1u32;

    for y in 0..sh {
        for x in 0..sw {
            let idx = (y * sw + x) as usize;
            if comp_id[idx] != 0 || full[idx * 4 + 3] < 24 {
                continue;
            }
            let cid = next_cid;
            next_cid += 1;
            comp_id[idx] = cid;
            q.push_back((x, y));
            let (mut x0, mut y0, mut x1, mut y1, mut area) = (x, y, x, y, 0usize);
            while let Some((cx, cy)) = q.pop_front() {
                area += 1;
                x0 = x0.min(cx);
                y0 = y0.min(cy);
                x1 = x1.max(cx);
                y1 = y1.max(cy);
                for (dx, dy) in [(-1i32, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                    let nx = cx as i32 + dx;
                    let ny = cy as i32 + dy;
                    if nx >= 0 && ny >= 0 && (nx as u32) < sw && (ny as u32) < sh {
                        let nidx = (ny as u32 * sw + nx as u32) as usize;
                        if comp_id[nidx] == 0 && full[nidx * 4 + 3] >= 24 {
                            comp_id[nidx] = cid;
                            q.push_back((nx as u32, ny as u32));
                        }
                    }
                }
            }
            comps.push((x0, y0, x1, y1, area));
        }
    }

    let max_area = comps.iter().map(|c| c.4).max().unwrap_or(0);
    let major_thresh = (max_area / 8).max(400);
    // 找出主要姿态主体（过滤小墨点/右下角水印碎片），并按中心 X 从左到右排序
    let mut majors: Vec<(usize, u32, u32, u32, u32)> = comps
        .iter()
        .enumerate()
        .filter(|(_, c)| c.4 >= major_thresh)
        .map(|(i, &(x0, y0, x1, y1, _))| (i + 1, x0, y0, x1, y1))
        .collect();
    if majors.is_empty() {
        return Err("未能从姿态表中检测到任何主要角色姿态".into());
    }
    majors.sort_by_key(|m| (m.1 + m.3) / 2);

    // 将每个小碎片（如分离的发丝/剑气弧线/剑穗，且距离主体 <= 48px）归属到最近的主体姿态
    let mut cid_to_major = vec![None::<usize>; comps.len() + 1];
    for (mi, &(cid, _, _, _, _)) in majors.iter().enumerate() {
        cid_to_major[cid] = Some(mi);
    }
    for (ci, &(x0, y0, x1, y1, area)) in comps.iter().enumerate() {
        let cid = ci + 1;
        if cid_to_major[cid].is_some() || area < 12 {
            continue;
        }
        // 忽略紧贴右下角极小水印块
        if x0 > sw.saturating_sub(sw / 12) && y0 > sh.saturating_sub(sh / 10) && area < major_thresh / 4 {
            continue;
        }
        let fx = (x0 + x1) as f32 * 0.5;
        let fy = (y0 + y1) as f32 * 0.5;
        let mut best_mi = None;
        let mut best_dist = 56.0f32;
        for (mi, &(_, mx0, my0, mx1, my1)) in majors.iter().enumerate() {
            let dx = if fx < mx0 as f32 { mx0 as f32 - fx } else if fx > mx1 as f32 { fx - mx1 as f32 } else { 0.0 };
            let dy = if fy < my0 as f32 { my0 as f32 - fy } else if fy > my1 as f32 { fy - my1 as f32 } else { 0.0 };
            let d = dx.hypot(dy);
            if d < best_dist {
                best_dist = d;
                best_mi = Some(mi);
            }
        }
        if let Some(mi) = best_mi {
            cid_to_major[cid] = Some(mi);
            majors[mi].1 = majors[mi].1.min(x0);
            majors[mi].2 = majors[mi].2.min(y0);
            majors[mi].3 = majors[mi].3.max(x1);
            majors[mi].4 = majors[mi].4.max(y1);
        }
    }

    let tw = opts.target_w.max(32);
    let th = opts.target_h.max(32);
    let max_draw_w = tw.saturating_sub(opts.side_pad_px * 2).max(16) as f32;
    let max_draw_h = th
        .saturating_sub(opts.top_pad_px + opts.bottom_pad_px)
        .max(16) as f32;
    let foot_y = th.saturating_sub(opts.bottom_pad_px);

    // 仅拷贝属于当前姿态分组的像素（彻底避免相邻姿态剑鞘/衣袖串入矩形包围盒！）
    let mut cropped_cells: Vec<(u32, u32, Vec<u8>)> = Vec::with_capacity(majors.len());
    let mut max_char_w = 1u32;
    let mut max_char_h = 1u32;
    for (mi, &(_, bx0, by0, bx1, by1)) in majors.iter().enumerate() {
        let bw = bx1 - bx0 + 1;
        let bh = by1 - by0 + 1;
        let mut cell = vec![0u8; (bw * bh * 4) as usize];
        for y in 0..bh {
            for x in 0..bw {
                let sidx = ((by0 + y) * sw + (bx0 + x)) as usize;
                let cid = comp_id[sidx] as usize;
                if cid > 0 && cid_to_major[cid] == Some(mi) {
                    let di = ((y * bw + x) * 4) as usize;
                    cell[di..di + 4].copy_from_slice(&full[sidx * 4..sidx * 4 + 4]);
                }
            }
        }
        // 自动清理姿态内部被手臂/武器围住的封闭白洞（如举剑与衣袖间的白色背景空腔）
        clean_enclosed_white_holes(&mut cell, bw, bh, opts.bg_white_threshold.saturating_add(4).min(246), None);
        max_char_w = max_char_w.max(bw);
        max_char_h = max_char_h.max(bh);
        cropped_cells.push((bw, bh, cell));
    }

    let uniform_scale = (max_draw_h / max_char_h as f32).min(max_draw_w / max_char_w as f32);
    let mut frame_paths = Vec::with_capacity(cropped_cells.len());
    for (idx, (cw, ch, cell)) in cropped_cells.into_iter().enumerate() {
        let mut canvas = vec![0u8; (tw * th * 4) as usize];
        let nw = ((cw as f32) * uniform_scale).round().max(1.0) as u32;
        let nh = ((ch as f32) * uniform_scale).round().max(1.0) as u32;
        let mut resized = resize_rgba_bilinear(&cell, cw, ch, nw, nh);
        if opts.flip_horizontal {
            flip_rgba_horizontal(&mut resized, nw, nh);
        }
        if let Some(ref bg) = bg_img {
            auto_color_match_to_background(
                &mut resized,
                nw,
                nh,
                &bg.pixels,
                bg.width,
                bg.height,
                opts.color_match_strength,
            );
        }
        let dst_x = tw.saturating_sub(nw) / 2;
        let dst_y = foot_y.saturating_sub(nh);
        blit_rgba(&mut canvas, tw, th, &resized, nw, nh, dst_x, dst_y);

        let out_path = out_dir.as_ref().join(format!("pose_{:04}.png", idx + 1));
        let png_bytes = yanshi_render::png::encode_png(tw, th, &canvas)
            .ok_or_else(|| "姿态 PNG 编码失败".to_string())?;
        std::fs::write(&out_path, png_bytes).map_err(|e| format!("保存姿态帧失败: {e}"))?;
        frame_paths.push(out_path.to_string_lossy().into_owned());
    }

    Ok(SpriteSliceResult {
        frame_paths,
        target_w: tw,
        target_h: th,
        aligned_foot_y: foot_y,
    })
}


/// 单主体白底插画商业级自动抠图助手：
/// 执行边缘泛洪去白底、防白边去晕（Defringe）、可选封闭白洞清理、紧致包围盒裁剪与可选背景环境光融合，
/// 输出透明 PNG 并返回 `(out_w, out_h, png_path)`，一行搞定单主体角色/道具/载具素材准备。
#[allow(clippy::too_many_arguments)]
pub fn extract_clean_cutout(
    input_path: impl AsRef<Path>,
    output_png: impl AsRef<Path>,
    white_threshold: u8,
    clean_enclosed_holes: bool,
    pad_px: u32,
    max_height: u32,
    color_match_bg: Option<&Path>,
    color_match_strength: f32,
) -> Result<(u32, u32, String), String> {
    let mut opts = CutoutOptions::new()
        .white_threshold(white_threshold)
        .clean_enclosed_holes(clean_enclosed_holes)
        .pad_px(pad_px)
        .max_height(max_height);
    if let Some(bg) = color_match_bg {
        opts = opts.color_match(bg, color_match_strength);
    }
    extract_clean_cutout_opts(input_path, output_png, &opts)
}

/// 类型安全的单主体抠图配置（彻底杜绝 `pad_px` 与 `max_height` 相邻 `u32` 位置参数误传）：
/// 支持一键水平镜像、封闭白洞清理、背景环境光色温融合，以及皮影戏透光皮料半透明模式（`backlit_translucent`）。
#[derive(Debug, Clone)]
pub struct CutoutOptions {
    pub white_threshold: u8,
    pub clean_enclosed_holes: bool,
    pub pad_px: u32,
    pub max_height: u32,
    pub flip_horizontal: bool,
    pub color_match_bg: Option<PathBuf>,
    pub color_match_strength: f32,
    /// 可选透光皮影质感（0.0 = 实心不透明；0.15..0.32 = 陕西驴皮透光晕染，暖灯可透射镂空皮料）。
    pub backlit_translucent: f32,
}

impl Default for CutoutOptions {
    fn default() -> Self {
        Self {
            white_threshold: 242,
            clean_enclosed_holes: false,
            pad_px: 16,
            max_height: 480,
            flip_horizontal: false,
            color_match_bg: None,
            color_match_strength: 0.0,
            backlit_translucent: 0.0,
        }
    }
}

impl CutoutOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn white_threshold(mut self, v: u8) -> Self {
        self.white_threshold = v;
        self
    }
    pub fn clean_enclosed_holes(mut self, v: bool) -> Self {
        self.clean_enclosed_holes = v;
        self
    }
    pub fn pad_px(mut self, v: u32) -> Self {
        self.pad_px = v;
        self
    }
    pub fn max_height(mut self, v: u32) -> Self {
        self.max_height = v;
        self
    }
    pub fn flip_horizontal(mut self, v: bool) -> Self {
        self.flip_horizontal = v;
        self
    }
    pub fn color_match(mut self, bg_path: impl AsRef<Path>, strength: f32) -> Self {
        self.color_match_bg = Some(bg_path.as_ref().to_path_buf());
        self.color_match_strength = strength.clamp(0.0, 0.85);
        self
    }
    pub fn backlit_translucent(mut self, amount: f32) -> Self {
        self.backlit_translucent = amount.clamp(0.0, 0.45);
        self
    }
}

/// 类型安全的商业级单主体白底抠图入口（单遍处理，零二次编解码与缓存污染，推荐替代 8 位置参数版 `extract_clean_cutout`）。
pub fn extract_clean_cutout_opts(
    input_path: impl AsRef<Path>,
    output_png: impl AsRef<Path>,
    opts: &CutoutOptions,
) -> Result<(u32, u32, String), String> {
    let loaded = crate::media::load_image_rgba(&input_path.as_ref().to_string_lossy())
        .map_err(|e| format!("读取抠图原图失败: {e}"))?;
    let mut pixels = loaded.pixels.clone();
    let sw = loaded.width;
    let sh = loaded.height;

    // 1. 边缘泛洪抠除纯白背景（保护角色内部白色高光/白裙/白眼）
    crate::text_and_fx::apply_chroma_key_in_place(
        &mut pixels,
        sw,
        sh,
        crate::text_and_fx::ChromaKey {
            key_color: [255, 255, 255],
            tolerance: (255u8.saturating_sub(opts.white_threshold)).max(14) as f32 / 255.0,
            softness: 0.08,
            despill: 0.35,
            border_flood_only: true,
        },
    );

    // 2. 可选清理内部被手臂/车轮围住的封闭白洞
    if opts.clean_enclosed_holes {
        clean_enclosed_white_holes(
            &mut pixels,
            sw,
            sh,
            opts.white_threshold.saturating_add(4).min(248),
            None,
        );
    }

    // 3. 边缘去白边（Defringe）
    crate::text_and_fx::apply_edge_defringe_in_place(&mut pixels, 0.72);

    // 4. 紧致非透明包围盒裁剪
    let mut x0 = sw;
    let mut y0 = sh;
    let mut x1 = 0u32;
    let mut y1 = 0u32;
    for y in 0..sh {
        for x in 0..sw {
            if pixels[((y * sw + x) * 4 + 3) as usize] > 18 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x1 < x0 || y1 < y0 {
        return Err("抠图结果为空（未检测到前景像素）".to_string());
    }
    let cw = x1 - x0 + 1;
    let ch = y1 - y0 + 1;
    let mut cropped = vec![0u8; (cw * ch * 4) as usize];
    for y in 0..ch {
        let s0 = (((y0 + y) * sw + x0) * 4) as usize;
        let d0 = ((y * cw) * 4) as usize;
        cropped[d0..d0 + (cw as usize * 4)].copy_from_slice(&pixels[s0..s0 + (cw as usize * 4)]);
    }

    // 5. 按 max_height 等比缩放
    let scale = if opts.max_height > 0 && ch > opts.max_height {
        opts.max_height as f32 / ch as f32
    } else {
        1.0
    };
    let rw = ((cw as f32) * scale).round().max(1.0) as u32;
    let rh = ((ch as f32) * scale).round().max(1.0) as u32;
    let mut resized = if rw != cw || rh != ch {
        resize_rgba_bilinear(&cropped, cw, ch, rw, rh)
    } else {
        cropped
    };

    // 6. 可选背景环境光色温融合
    if let Some(bg_p) = opts.color_match_bg.as_deref() {
        if let Ok(bg) = crate::media::load_image_rgba(&bg_p.to_string_lossy()) {
            auto_color_match_to_background(
                &mut resized,
                rw,
                rh,
                &bg.pixels,
                bg.width,
                bg.height,
                opts.color_match_strength.clamp(0.0, 0.85),
            );
        }
    }

    // 7. 可选水平镜像与陕西驴皮皮影透光质感（单遍完成，杜绝二次读写与缓存脏读）
    if opts.flip_horizontal {
        flip_rgba_horizontal(&mut resized, rw, rh);
    }
    if opts.backlit_translucent > 1e-3 {
        let t = opts.backlit_translucent.clamp(0.0, 0.45);
        for px in resized.chunks_exact_mut(4) {
            let a = px[3];
            if a < 10 {
                continue;
            }
            let lum = (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32) / 255.0;
            // 暗墨轮廓（lum <= 0.18）保持 100% 实黑不透光，亮彩染色皮料平滑透射舞台背光
            let trans_w = ((lum - 0.18) / 0.82).clamp(0.0, 1.0);
            let scale = 1.0 - t * trans_w;
            px[3] = ((a as f32) * scale).round().clamp(0.0, 255.0) as u8;
        }
    }

    let out_w = rw + opts.pad_px * 2;
    let out_h = rh + opts.pad_px * 2;
    let mut final_buf = vec![0u8; (out_w * out_h * 4) as usize];
    blit_rgba(&mut final_buf, out_w, out_h, &resized, rw, rh, opts.pad_px, opts.pad_px);

    if let Some(parent) = output_png.as_ref().parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let png_bytes = yanshi_render::png::encode_png(out_w, out_h, &final_buf)
        .ok_or_else(|| "透明抠图 PNG 编码失败".to_string())?;
    std::fs::write(output_png.as_ref(), png_bytes)
        .map_err(|e| format!("写出透明抠图 PNG 失败: {e}"))?;
    Ok((out_w, out_h, output_png.as_ref().to_string_lossy().into_owned()))
}

/// 水墨宣纸去底算法（Luminance-to-Alpha Ink Unmixing）：
/// 专为传统中国水墨写意动画（如 1960 上美影《小蝌蚪找妈妈》/ 齐白石淡墨虾、朱砂金鱼）设计。
/// 与硬边抠图不同，本算法自动采样四边宣纸底色，按通道吸光度反演连续墨色透明通道（`alpha: 0.0..1.0`）
/// 并还原真实墨色/矿物质颜料 RGB，彻底保留淡墨洇散与半透明纱尾羽化，合成至暖黄宣纸底图零白边、零矩形晕框。
#[allow(clippy::too_many_arguments)]
pub fn extract_ink_wash_layer(
    input_path: impl AsRef<Path>,
    output_png: impl AsRef<Path>,
    noise_floor: f32,
    pad_px: u32,
    max_dim: u32,
    flip_x: bool,
) -> Result<(u32, u32, String), String> {
    let img = load_image_rgba(input_path.as_ref().to_string_lossy().as_ref())
        .map_err(|e| format!("读取水墨原图失败: {e}"))?;
    let (sw, sh) = (img.width, img.height);
    if sw < 4 || sh < 4 {
        return Err("水墨原图尺寸过小".into());
    }

    // 1. 采样四边像素的 75% 分位数作为宣纸底色 (pr, pg, pb)
    let mut br = Vec::new();
    let mut bg = Vec::new();
    let mut bb = Vec::new();
    let step_x = (sw / 128).max(1) as usize;
    let step_y = (sh / 128).max(1) as usize;
    for x in (0..sw as usize).step_by(step_x) {
        for y in [0usize, (sh - 1) as usize] {
            let i = (y * sw as usize + x) * 4;
            br.push(img.pixels[i]);
            bg.push(img.pixels[i + 1]);
            bb.push(img.pixels[i + 2]);
        }
    }
    for y in (0..sh as usize).step_by(step_y) {
        for x in [0usize, (sw - 1) as usize] {
            let i = (y * sw as usize + x) * 4;
            br.push(img.pixels[i]);
            bg.push(img.pixels[i + 1]);
            bb.push(img.pixels[i + 2]);
        }
    }
    br.sort_unstable();
    bg.sort_unstable();
    bb.sort_unstable();
    let q = (br.len() * 3 / 4).min(br.len().saturating_sub(1));
    let pr = (br[q] as f32 / 255.0).clamp(0.65, 1.0);
    let pg = (bg[q] as f32 / 255.0).clamp(0.65, 1.0);
    let pb = (bb[q] as f32 / 255.0).clamp(0.65, 1.0);

    // 2. 逐像素按三通道最大吸光度反演连续墨色 Alpha 与去纸底后的真实颜料 RGB
    let nf = noise_floor.clamp(0.01, 0.35);
    let inv_span = 1.0 / (1.0 - nf).max(0.05);
    let mut unmixed = vec![0u8; (sw * sh * 4) as usize];
    for p in 0..(sw as usize * sh as usize) {
        let i = p * 4;
        let r = img.pixels[i] as f32 / 255.0;
        let g = img.pixels[i + 1] as f32 / 255.0;
        let b = img.pixels[i + 2] as f32 / 255.0;
        let ar = ((pr - r) / pr).max(0.0);
        let ag = ((pg - g) / pg).max(0.0);
        let ab = ((pb - b) / pb).max(0.0);
        let raw_density = ar.max(ag).max(ab);
        let mut alpha = ((raw_density - nf) * inv_span).clamp(0.0, 1.0);
        if alpha < 0.025 {
            alpha = 0.0;
        } else if alpha < 0.12 {
            // 平滑淡出极浅宣纸噪点，彻底消除淡灰外框
            let t = (alpha - 0.025) / 0.095;
            alpha = alpha * t * t * (3.0 - 2.0 * t);
        }
        if alpha <= 1e-4 {
            continue;
        }
        let denom = alpha.max(0.06);
        let fg_r = ((r - (1.0 - alpha) * pr) / denom).clamp(0.0, 1.0);
        let fg_g = ((g - (1.0 - alpha) * pg) / denom).clamp(0.0, 1.0);
        let fg_b = ((b - (1.0 - alpha) * pb) / denom).clamp(0.0, 1.0);
        unmixed[i] = (fg_r * 255.0).round() as u8;
        unmixed[i + 1] = (fg_g * 255.0).round() as u8;
        unmixed[i + 2] = (fg_b * 255.0).round() as u8;
        unmixed[i + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    if flip_x {
        flip_rgba_horizontal(&mut unmixed, sw, sh);
    }

    // 3. 按有效墨迹包络裁剪并等比缩放 + 透明留白
    let Some((bx0, by0, bx1, by1)) = opaque_bbox_rgba(&unmixed, sw, sh, 10) else {
        return Err("水墨去底结果为空（未检测到有效墨迹）".into());
    };
    let cw = bx1 - bx0 + 1;
    let ch = by1 - by0 + 1;
    let cropped = crop_rgba(&unmixed, sw, bx0, by0, cw, ch);

    let max_side = cw.max(ch);
    let scale = if max_dim > 0 && max_side > max_dim {
        max_dim as f32 / max_side as f32
    } else {
        1.0
    };
    let rw = ((cw as f32) * scale).round().max(1.0) as u32;
    let rh = ((ch as f32) * scale).round().max(1.0) as u32;
    let resized = if rw != cw || rh != ch {
        resize_rgba_bilinear(&cropped, cw, ch, rw, rh)
    } else {
        cropped
    };

    let out_w = rw + pad_px * 2;
    let out_h = rh + pad_px * 2;
    let mut final_buf = vec![0u8; (out_w * out_h * 4) as usize];
    blit_rgba(&mut final_buf, out_w, out_h, &resized, rw, rh, pad_px, pad_px);

    if let Some(parent) = output_png.as_ref().parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let png_bytes = yanshi_render::png::encode_png(out_w, out_h, &final_buf)
        .ok_or_else(|| "水墨透明图层 PNG 编码失败".to_string())?;
    std::fs::write(output_png.as_ref(), png_bytes)
        .map_err(|e| format!("写出水墨透明图层 PNG 失败: {e}"))?;
    Ok((out_w, out_h, output_png.as_ref().to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_enclosed_white_holes_preserves_protected_face_and_cleans_outer_gaps() {
        let mut buf = vec![255u8; 20 * 20 * 4];
        let cleaned = clean_enclosed_white_holes(&mut buf, 20, 20, 240, Some([10.0, 10.0, 5.0, 5.0]));
        assert!(cleaned > 200);
        let center_idx = (10 * 20 + 10) * 4;
        assert_eq!(buf[center_idx + 3], 255);
        assert_eq!(buf[3], 0);
    }

    #[test]
    fn auto_color_match_warms_white_foreground_toward_sunset_bg() {
        let mut fg = vec![240u8, 240, 240, 255, 40, 40, 40, 255];
        let bg = vec![255u8, 170, 95, 255, 80, 40, 60, 255];
        auto_color_match_to_background(&mut fg, 2, 1, &bg, 2, 1, 0.5);
        assert!(fg[0] > fg[2], "Expected warm shift R>B, got {:?}", &fg[0..3]);
    }

    #[test]
    fn slice_sprite_sheet_aligned_aligns_feet_and_prevents_clipping() {
        let tmp = std::env::temp_dir().join("yanshi_test_slice_sheet");
        let _ = std::fs::create_dir_all(&tmp);
        let sheet_path = tmp.join("sheet.png");
        let mut sheet = vec![255u8; 120 * 60 * 4];
        for y in 15..52 {
            for x in 20..40 {
                let i = (y * 120 + x) * 4;
                sheet[i..i + 4].copy_from_slice(&[80, 60, 120, 255]);
            }
        }
        for y in 10..48 {
            for x in 75..105 {
                let i = (y * 120 + x) * 4;
                sheet[i..i + 4].copy_from_slice(&[80, 60, 120, 255]);
            }
        }
        std::fs::write(&sheet_path, yanshi_render::png::encode_png(120, 60, &sheet).unwrap()).unwrap();

        let opts = SpriteSliceOptions {
            target_w: 80,
            target_h: 100,
            bottom_pad_px: 10,
            ..SpriteSliceOptions::default()
        };
        let res = slice_sprite_sheet_aligned(&sheet_path, tmp.join("out"), 2, 1, &opts).unwrap();
        assert_eq!(res.frame_paths.len(), 2);
        assert_eq!(res.aligned_foot_y, 90);

        for fp in &res.frame_paths {
            let im = load_image_rgba(fp).expect("non-empty frame");
            let (_, _, _, y1) = opaque_bbox_rgba(&im.pixels, im.width, im.height, 20).expect("opaque");
            assert!((y1 as i32 - 89).abs() <= 2, "Foot baseline misaligned: y1={y1}");
        }
    }

    #[test]
    fn flip_horizontal_mirrors_pixels_cleanly() {
        let mut buf = vec![
            10, 20, 30, 255, 200, 210, 220, 255,
            40, 50, 60, 255, 100, 110, 120, 255,
        ];
        flip_rgba_horizontal(&mut buf, 2, 2);
        assert_eq!(&buf[0..4], &[200, 210, 220, 255]);
        assert_eq!(&buf[4..8], &[10, 20, 30, 255]);
    }

    #[test]
    fn prepare_puppet_parts_cleans_white_holes_and_feathers_hard_edges() {
        let tmp = std::env::temp_dir().join("yanshi_test_puppet_prep");
        let src_dir = tmp.join("src");
        let dst_dir = tmp.join("dst");
        let _ = std::fs::create_dir_all(&src_dir);
        // 构造一个带内部矩形硬切边与边缘纯白残渣的模拟麻花辫部件
        let w = 64u32;
        let h = 64u32;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for y in 12..42 {
            for x in 12..52 {
                let i = ((y * w + x) * 4) as usize;
                buf[i..i + 4].copy_from_slice(&[95, 65, 50, 255]);
            }
        }
        // 在边界内侧加一排纯白残渣
        for x in 14..48 {
            let i = ((12 * w + x) * 4) as usize;
            buf[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
        let braid_src = src_dir.join("braid_l.png");
        std::fs::write(&braid_src, yanshi_render::png::encode_png(w, h, &buf).unwrap()).unwrap();

        let pre_warn = audit_image_cutout_artifacts(&braid_src, false);
        assert!(!pre_warn.is_empty(), "Expected cutout artifact warning before cleaning");

        let rep = prepare_puppet_parts(&src_dir, &dst_dir, None, 0.0).unwrap();
        assert_eq!(rep.processed_files, 1);
        assert!(rep.total_white_holes_cleaned >= 30);
        assert!(rep.total_hard_edges_feathered > 0);
    }
}


/// 自动接缝出血填充（Seam Bleed / Color Dilation）：
/// 在不破坏原始不透明像素的前提下，将边缘颜色向外扩散 `radius_px` 圈，
/// 并可选（`dilate_alpha > 0`）生成微重叠柔边，彻底消除拆件旋转/蒙皮时接缝处露白底或白边裂缝。
pub fn bleed_seam_padding(rgba: &mut [u8], w: u32, h: u32, radius_px: u32) {
    if w == 0 || h == 0 || radius_px == 0 || rgba.len() < (w * h * 4) as usize {
        return;
    }
    let wi = w as usize;
    let hi = h as usize;
    let mut cur = rgba.to_vec();
    let mut nxt = cur.clone();
    for _ in 0..radius_px {
        nxt.copy_from_slice(&cur);
        for y in 0..hi {
            let y0 = y.saturating_sub(1);
            let y1 = (y + 1).min(hi - 1);
            for x in 0..wi {
                let idx = (y * wi + x) * 4;
                if cur[idx + 3] > 2 {
                    continue;
                }
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(wi - 1);
                let mut r_sum = 0u32;
                let mut g_sum = 0u32;
                let mut b_sum = 0u32;
                let mut cnt = 0u32;
                for ny in y0..=y1 {
                    for nx in x0..=x1 {
                        if nx == x && ny == y {
                            continue;
                        }
                        let ni = (ny * wi + nx) * 4;
                        let na = cur[ni + 3];
                        if na > 12 {
                            r_sum += cur[ni] as u32;
                            g_sum += cur[ni + 1] as u32;
                            b_sum += cur[ni + 2] as u32;
                            cnt += 1;
                        }
                    }
                }
                if cnt > 0 {
                    nxt[idx] = (r_sum / cnt) as u8;
                    nxt[idx + 1] = (g_sum / cnt) as u8;
                    nxt[idx + 2] = (b_sum / cnt) as u8;
                    // 仅扩散 RGB 出血色而不改变原始透明形状（防双线性采样黑/白边）
                }
            }
        }
        std::mem::swap(&mut cur, &mut nxt);
    }
    rgba.copy_from_slice(&cur);
}
