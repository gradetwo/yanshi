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
    if s <= 1e-4 || bg_w == 0 || bg_h == 0 || fg_w == 0 || fg_h == 0 {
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
        [1.0, 0.92, 0.82]
    };
    let lo_rgb = if lo_cnt > 0.0 {
        [
            (lo_sum[0] / lo_cnt) as f32 / 255.0,
            (lo_sum[1] / lo_cnt) as f32 / 255.0,
            (lo_sum[2] / lo_cnt) as f32 / 255.0,
        ]
    } else {
        [0.35, 0.28, 0.36]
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
    let mut dst = vec![0u8; (dw * dh * 4) as usize];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return dst;
    }
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * (sh as f32) / (dh as f32) - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = fy - y0 as f32;
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * (sw as f32) / (dw as f32) - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = fx - x0 as f32;

            let i00 = ((y0 * sw + x0) * 4) as usize;
            let i10 = ((y0 * sw + x1) * 4) as usize;
            let i01 = ((y1 * sw + x0) * 4) as usize;
            let i11 = ((y1 * sw + x1) * 4) as usize;
            let di = ((y * dw + x) * 4) as usize;
            for c in 0..4 {
                let top = src[i00 + c] as f32 * (1.0 - tx) + src[i10 + c] as f32 * tx;
                let bot = src[i01 + c] as f32 * (1.0 - tx) + src[i11 + c] as f32 * tx;
                dst[di + c] = (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8;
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
}
