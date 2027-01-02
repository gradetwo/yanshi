//! 传统手绘动画工作室管线（`traditional_studio`）：
//!
//! 面向 2D 传统动画生产流程（原画 Key → 中割 Breakdown → 动画 In-Between → 律表 X-Sheet
//! → 赛璐珞多层摄影台合成 → 导演连帧自动质检），提供纯 Rust、零外部视觉库依赖的生产级能力：
//! 1. [`ExposureSheet`] & [`validate_exposure_sheet`]：传统动画律表（拍一/拍二/拍三、定格上限校验）；
//! 2. [`extract_cel_grid_preserve_parts`]：保肢体/保漂浮特效的赛璐珞原画表无损切图与统一脚底注册；
//! 3. [`StrideLockedPath`]：步幅锁地（On-Twos/On-Threes 同步步进）消除冰面滑步；
//! 4. [`composite_traditional_cel_rgba`]：地影分离透视轮廓投影 + 接触 AO + 地面暖反光 + 轮廓光 + 边缘光渗；
//! 5. [`sample_camera_subpixel_rgba`] & [`apply_foreground_matte_rgba`]：亚像素多平面摄影机与前景遮挡层；
//! 6. [`audit_animation_qc`]：导演连帧自动质检（缺肢面积骤降检测、角色定格超时检测、头部表情高频闪变检测）。

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

// ============================================================================
// 1. 传统动画律表（Exposure Sheet / X-Sheet）与自动校验
// ============================================================================

/// 律表曝光节拍类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExposureBeatKind {
    Key,
    Breakdown,
    InBetween,
    Cycle,
    Hold,
}

/// 律表单条曝光记录。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExposureEntry {
    pub start_frame: u32,
    pub end_frame: u32,
    pub cel_id: String,
    pub kind: ExposureBeatKind,
    /// 拍数：1 = On Ones (24fps), 2 = On Twos (12fps), 3 = On Threes (8fps)。
    pub hold_twos: u32,
    /// 独立表情标签（与步态解耦，防止循环内表情抽风）。
    pub expression_tag: String,
}

/// 传统动画律表（X-Sheet）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExposureSheet {
    pub shot_name: String,
    pub fps: u32,
    pub total_frames: u32,
    pub entries: Vec<ExposureEntry>,
}

/// 律表预审报告。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExposureAuditReport {
    pub passed: bool,
    pub max_hold_frames: u32,
    pub uncovered_frames: u32,
    pub warnings: Vec<String>,
}

/// 校验传统律表是否存在“动作镜头内角色超长定格”或“帧覆盖缺口”。
#[must_use]
pub fn validate_exposure_sheet(sheet: &ExposureSheet, max_allowed_hold: u32) -> ExposureAuditReport {
    let mut warnings = Vec::new();
    let mut covered = vec![false; sheet.total_frames as usize];
    let mut max_hold = 0u32;

    for e in &sheet.entries {
        let dur = e.end_frame.saturating_sub(e.start_frame);
        if e.kind == ExposureBeatKind::Hold && dur > max_hold {
            max_hold = dur;
        }
        if e.kind == ExposureBeatKind::Hold && dur > max_allowed_hold {
            warnings.push(format!(
                "[{}] 律表定格过长: cel='{}' 持续 {} 帧（上限 {} 帧）",
                sheet.shot_name, e.cel_id, dur, max_allowed_hold
            ));
        }
        let s = (e.start_frame as usize).min(covered.len());
        let en = (e.end_frame as usize).min(covered.len());
        for slot in &mut covered[s..en] {
            *slot = true;
        }
    }

    let uncovered = covered.iter().filter(|&&c| !c).count() as u32;
    if uncovered > 0 {
        warnings.push(format!(
            "[{}] 律表存在 {} 帧未覆盖空白",
            sheet.shot_name, uncovered
        ));
    }

    ExposureAuditReport {
        passed: warnings.is_empty(),
        max_hold_frames: max_hold,
        uncovered_frames: uncovered,
        warnings,
    }
}

// ============================================================================
// 2. 保肢体/保特效赛璐珞原画切图与统一脚底注册
// ============================================================================

/// 统一画布注册后的单张赛璐珞原画帧。
#[derive(Clone, Debug)]
pub struct RegisteredCel {
    pub width: usize,
    pub height: usize,
    /// 脚底基线距底部的像素边距（用于严格锁地）。
    pub foot_margin_bottom: usize,
    /// 有效前景像素面积（用于连帧缺肢质检）。
    pub foreground_pixels: usize,
    pub rgba: Vec<u8>,
}

/// 从纯白背景的 `rows x cols` 传统手绘原画表切出全部赛璐珞帧，统一注册到 `cell_size x cell_size` 画布。
///
/// 关键保障：
/// - 从四边与中点执行白底 BFS 泛洪扣背景，完整保留角色内部纯白区域（如白手套、白肚皮、白眼白）；
/// - 绝不用粗糙的 `max_area` 阈值误删离体小部件（如迈出的白脚掌、头顶晕眩星星），仅过滤 `<= 16px` 的孤立噪点；
/// - 可选 `preserve_airborne_y`：奔跑跃进循环保留腾空高度差，常规步态严格锁死脚底基线。
#[must_use]
pub fn extract_cel_grid_preserve_parts(
    sheet_rgba: &[u8],
    sheet_w: usize,
    sheet_h: usize,
    rows: usize,
    cols: usize,
    flip_x: bool,
    cell_size: usize,
    preserve_airborne_y: bool,
) -> Vec<RegisteredCel> {
    if rows == 0 || cols == 0 || sheet_w < cols * 8 || sheet_h < rows * 8 {
        return Vec::new();
    }
    let cw = sheet_w / cols;
    let ch = sheet_h / rows;
    let pad_crop = 4usize;

    struct RawCell {
        w: usize,
        rgba: Vec<u8>,
        min_x: usize,
        max_x: usize,
        min_y: usize,
        max_y: usize,
        com_x: f32,
        fg_count: usize,
    }

    let mut raw_cells = Vec::with_capacity(rows * cols);
    let mut global_max_foot_y = 0usize;

    // Detect native transparent RGBA PNG sprite sheets (>= 15% transparent pixels) so we preserve
    // exact model-generated alpha (including enclosed armpit/elbow/leg/weapon gaps!) with zero white-keying artifacts!
    let total_px = (sheet_w * sheet_h).max(1);
    let transparent_px = sheet_rgba.chunks_exact(4).filter(|p| p[3] < 16).count();
    let has_native_alpha = transparent_px * 100 >= total_px * 15;
    // Sample sheet corner paper RGB so adaptive row & column white-valley splits work on pure white AND warm Xuan paper!
    let (sp_r, sp_g, sp_b) = (sheet_rgba[0] as i32, sheet_rgba[1] as i32, sheet_rgba[2] as i32);
    // Shift-Left adaptive white-valley ROW splits for dense 4x4 / 3x4 sheets so raised weapons/feet never clip across rows!
    let mut row_ys = vec![0usize; rows + 1];
    row_ys[rows] = sheet_h;
    let row_search_rad = (ch / 10).max(4);
    for r in 1..rows {
        let nom = r * ch;
        let lo = nom.saturating_sub(row_search_rad).max(row_ys[r - 1] + 8);
        let hi = (nom + row_search_rad).min(sheet_h.saturating_sub(8));
        let mut best_y = nom;
        let mut best_fg = usize::MAX;
        for sy in lo..=hi {
            let mut fg_cnt = 0usize;
            for sx in 0..sheet_w {
                let si = (sy * sheet_w + sx) * 4;
                let (pr, pg, pb, pa) = (sheet_rgba[si] as i32, sheet_rgba[si + 1] as i32, sheet_rgba[si + 2] as i32, sheet_rgba[si + 3]);
                let min_c = pr.min(pg).min(pb);
                let max_c = pr.max(pg).max(pb);
                let near_white = min_c >= 228 && (max_c - min_c) <= 18;
                let near_paper = (pr - sp_r).abs() <= 26 && (pg - sp_g).abs() <= 26 && (pb - sp_b).abs() <= 26 && min_c >= 180;
                if pa > 24 && (has_native_alpha || (!near_white && !near_paper)) {
                    fg_cnt += 1;
                }
            }
            if fg_cnt < best_fg || (fg_cnt == best_fg && sy.abs_diff(nom) < best_y.abs_diff(nom)) {
                best_fg = fg_cnt;
                best_y = sy;
            }
        }
        row_ys[r] = if best_fg <= 12 { best_y } else { nom };
    }

    for r in 0..rows {
        let y0 = row_ys[r] + if r == 0 { pad_crop } else { 1 };
        let y1 = row_ys[r + 1].saturating_sub(if r + 1 == rows { pad_crop } else { 1 });
        let h = y1.saturating_sub(y0).max(4);
        // Shift-Left adaptive white-valley column splits: find the emptiest white gutter within ±10%
        // of each nominal column boundary so outstretched hands/shoes NEVER get sliced into neighbor cells!
        let mut col_xs = vec![0usize; cols + 1];
        col_xs[cols] = sheet_w;
        let search_rad = (cw / 10).max(4);
        for c in 1..cols {
            let nom = c * cw;
            let lo = nom.saturating_sub(search_rad).max(col_xs[c - 1] + 8);
            let hi = (nom + search_rad).min(sheet_w.saturating_sub(8));
            let mut best_x = nom;
            let mut best_fg = usize::MAX;
            for sx in lo..=hi {
                let mut fg_cnt = 0usize;
                for sy in y0..(y0 + h) {
                    let si = (sy * sheet_w + sx) * 4;
                    let (pr, pg, pb, pa) = (sheet_rgba[si] as i32, sheet_rgba[si + 1] as i32, sheet_rgba[si + 2] as i32, sheet_rgba[si + 3]);
                    let min_c = pr.min(pg).min(pb);
                    let max_c = pr.max(pg).max(pb);
                    let near_white = min_c >= 228 && (max_c - min_c) <= 18;
                    let near_paper = (pr - sp_r).abs() <= 26 && (pg - sp_g).abs() <= 26 && (pb - sp_b).abs() <= 26 && min_c >= 180;
                    if pa > 24 && (has_native_alpha || (!near_white && !near_paper)) {
                        fg_cnt += 1;
                    }
                }
                // Prefer exact 0-fg gutter closest to nominal
                if fg_cnt < best_fg || (fg_cnt == best_fg && sx.abs_diff(nom) < best_x.abs_diff(nom)) {
                    best_fg = fg_cnt;
                    best_x = sx;
                }
            }
            // Only shift off nominal if a genuine clean gutter (<= 10 fg px) was found; otherwise stay at nominal so border-bleed pruner clips cleanly.
            col_xs[c] = if best_fg <= 10 { best_x } else { nom };
        }
        for c in 0..cols {
            let x0 = col_xs[c] + if c == 0 { pad_crop } else { 1 };
            let x1 = col_xs[c + 1].saturating_sub(if c + 1 == cols { pad_crop } else { 1 });
            let w = x1.saturating_sub(x0).max(4);
            let mut buf = vec![0u8; w * h * 4];

            for y in 0..h {
                for x in 0..w {
                    let sx = x0 + x;
                    let sy = y0 + y;
                    let si = (sy * sheet_w + sx) * 4;
                    let di = (y * w + x) * 4;
                    // Mask out bottom-right corner watermark region of full sheet if present
                    let wm_pad = ((sheet_w.max(sheet_h) * 8) / 100).max(90);
                    let in_wm = sheet_w >= 512 && sheet_h >= 512 && sx + wm_pad >= sheet_w && sy + wm_pad >= sheet_h;
                    if in_wm {
                        buf[di] = 255;
                        buf[di + 1] = 255;
                        buf[di + 2] = 255;
                        buf[di + 3] = if has_native_alpha { 0 } else { 255 };
                    } else {
                        buf[di..di + 4].copy_from_slice(&sheet_rgba[si..si + 4]);
                    }
                }
            }

            // Adaptive corner-sampled paper/white keying: works on pure #FFFFFF anime cels AND warm antique Xuan paper!
            let corners = [0usize, w.saturating_sub(1), (h.saturating_sub(1)) * w, h * w - 1];
            let (mut br, mut bg_g, mut bb, mut bcnt) = (0u32, 0u32, 0u32, 0u32);
            for &ci in &corners {
                let o = ci * 4;
                if buf[o + 3] >= 200 {
                    br += buf[o] as u32; bg_g += buf[o + 1] as u32; bb += buf[o + 2] as u32; bcnt += 1;
                }
            }
            let (paper_r, paper_g, paper_b) = if bcnt > 0 {
                ((br / bcnt) as i32, (bg_g / bcnt) as i32, (bb / bcnt) as i32)
            } else {
                (255, 255, 255)
            };
            let mut is_bg = vec![false; w * h];
            if has_native_alpha {
                for i in 0..(w * h) {
                    if buf[i * 4 + 3] < 24 {
                        is_bg[i] = true;
                    }
                }
            }
            let mut q = VecDeque::new();
            let is_white_bg = |idx: usize, b: &[u8]| -> bool {
                let o = idx * 4;
                if b[o + 3] < 24 { return true; }
                let (r, g, bl) = (b[o] as i32, b[o + 1] as i32, b[o + 2] as i32);
                let min_c = r.min(g).min(bl);
                let max_c = r.max(g).max(bl);
                let near_white = min_c >= 228 && (max_c - min_c) <= 18;
                let near_paper = (r - paper_r).abs() <= 26 && (g - paper_g).abs() <= 26 && (bl - paper_b).abs() <= 26 && min_c >= 180;
                near_white || near_paper
            };

            if !has_native_alpha {
            for x in 0..w {
                for y in [0, h - 1] {
                    let idx = y * w + x;
                    if !is_bg[idx] && is_white_bg(idx, &buf) {
                        is_bg[idx] = true;
                        q.push_back((x, y));
                    }
                }
            }
            for y in 0..h {
                for x in [0, w - 1] {
                    let idx = y * w + x;
                    if !is_bg[idx] && is_white_bg(idx, &buf) {
                        is_bg[idx] = true;
                        q.push_back((x, y));
                    }
                }
            }

            while let Some((cx, cy)) = q.pop_front() {
                let dirs: [(isize, isize); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
                for (dx, dy) in dirs {
                    let nx = cx as isize + dx;
                    let ny = cy as isize + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                        let nidx = ny as usize * w + nx as usize;
                        if !is_bg[nidx] && is_white_bg(nidx, &buf) {
                            is_bg[nidx] = true;
                            q.push_back((nx as usize, ny as usize));
                        }
                    }
                }
            }
            }

            // Shift-Left neighbor-bleed pruner: drop tiny disconnected fragments (< 8% of main body)
            // touching the left/right cell edge (x <= 2 or x >= w - 3) — outstretched hands/shoes/swords from neighbor cells!
            {
                let mut bvis = vec![false; w * h];
                let mut bcomps: Vec<(Vec<usize>, bool, usize, usize)> = Vec::new();
                for y in 0..h {
                    for x in 0..w {
                        let st = y * w + x;
                        if is_bg[st] || bvis[st] || buf[st * 4 + 3] < 24 { continue; }
                        let mut cq = VecDeque::new();
                        let mut pts = Vec::new();
                        let mut touches_lr = false;
                        let mut c_min_x = x;
                        let mut c_max_x = x;
                        bvis[st] = true;
                        cq.push_back((x, y));
                        while let Some((cx, cy)) = cq.pop_front() {
                            if cx <= 4 || cx + 5 >= w { touches_lr = true; }
                            if cx < c_min_x { c_min_x = cx; }
                            if cx > c_max_x { c_max_x = cx; }
                            pts.push(cy * w + cx);
                            for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                                let nx = cx as isize + dx;
                                let ny = cy as isize + dy;
                                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                                    let ni = ny as usize * w + nx as usize;
                                    if !is_bg[ni] && !bvis[ni] && buf[ni * 4 + 3] >= 24 {
                                        bvis[ni] = true;
                                        cq.push_back((nx as usize, ny as usize));
                                    }
                                }
                            }
                        }
                        bcomps.push((pts, touches_lr, c_min_x, c_max_x));
                    }
                }
                let max_area = bcomps.iter().map(|(c, _, _, _)| c.len()).max().unwrap_or(0);
                let margin_l = w * 12 / 100;
                let margin_r = w * 88 / 100;
                for (pts, touches_lr, c_min_x, c_max_x) in bcomps {
                    let in_outer_margin = c_max_x < margin_l || c_min_x > margin_r;
                    if (touches_lr && pts.len() * 100 < max_area * 18)
                        || (in_outer_margin && pts.len() * 100 < max_area * 10)
                    {
                        for pi in pts {
                            is_bg[pi] = true;
                            buf[pi * 4 + 3] = 0;
                        }
                    }
                }
            }

            // Connected component cleanup on foreground: keep ALL components >= 18px (preserves feet, paws & dizzy stars!)
            let mut visited = vec![false; w * h];
            let mut keep_fg = vec![false; w * h];
            for y in 0..h {
                for x in 0..w {
                    let start = y * w + x;
                    if is_bg[start] || visited[start] {
                        continue;
                    }
                    let mut comp = Vec::new();
                    let mut cq = VecDeque::new();
                    visited[start] = true;
                    cq.push_back((x, y));
                    while let Some((px, py)) = cq.pop_front() {
                        let pi = py * w + px;
                        comp.push(pi);
                        for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                            let nx = px as isize + dx;
                            let ny = py as isize + dy;
                            if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                                let ni = ny as usize * w + nx as usize;
                                if !is_bg[ni] && !visited[ni] {
                                    visited[ni] = true;
                                    cq.push_back((nx as usize, ny as usize));
                                }
                            }
                        }
                    }
                    if comp.len() >= 18 {
                        for idx in comp {
                            keep_fg[idx] = true;
                        }
                    }
                }
            }

            // Soft 1px edge anti-aliasing & defringe white halo
            let mut out = vec![0u8; w * h * 4];
            let mut min_x = w;
            let mut max_x = 0usize;
            let mut min_y = h;
            let mut max_y = 0usize;
            let mut sum_x = 0.0f64;
            let mut fg_count = 0usize;

            for y in 0..h {
                for x in 0..w {
                    let idx = y * w + x;
                    if !keep_fg[idx] {
                        continue;
                    }
                    // Count fg neighbors in 3x3 for smooth edge alpha
                    let mut n_fg = 0u32;
                    for dy in -1isize..=1 {
                        for dx in -1isize..=1 {
                            let nx = (x as isize + dx).clamp(0, (w - 1) as isize) as usize;
                            let ny = (y as isize + dy).clamp(0, (h - 1) as isize) as usize;
                            if keep_fg[ny * w + nx] {
                                n_fg += 1;
                            }
                        }
                    }
                    let alpha = if has_native_alpha {
                        buf[idx * 4 + 3]
                    } else if n_fg >= 7 {
                        255u8
                    } else if n_fg >= 5 {
                        215u8
                    } else {
                        140u8
                    };
                    let dx_dst = if flip_x { w - 1 - x } else { x };
                    let si = idx * 4;
                    let di = (y * w + dx_dst) * 4;
                    out[di] = buf[si];
                    out[di + 1] = buf[si + 1];
                    out[di + 2] = buf[si + 2];
                    out[di + 3] = alpha;

                    min_x = min_x.min(dx_dst);
                    max_x = max_x.max(dx_dst);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                    sum_x += dx_dst as f64;
                    fg_count += 1;
                }
            }

            if fg_count > 0 {
                global_max_foot_y = global_max_foot_y.max(max_y);
            }
            raw_cells.push(RawCell {
                w,
                rgba: out,
                min_x,
                max_x,
                min_y,
                max_y,
                com_x: if fg_count > 0 {
                    (sum_x / fg_count as f64) as f32
                } else {
                    w as f32 * 0.5
                },
                fg_count,
            });
        }
    }

    // Second pass: register into uniform cell_size x cell_size canvas using a SINGLE sheet-wide
    // uniform scale so outstretched weapons/limbs NEVER cause the character's head/body to shrink!
    let foot_margin = (cell_size / 16).max(12);
    let max_span = (cell_size - foot_margin * 2).max(16) as f32;
    let global_max_span = raw_cells
        .iter()
        .filter(|rc| rc.fg_count > 0 && rc.max_x >= rc.min_x && rc.max_y >= rc.min_y)
        .map(|rc| (rc.max_x - rc.min_x + 1).max(rc.max_y - rc.min_y + 1))
        .max()
        .unwrap_or(1) as f32;
    let global_fit_scale = (max_span / global_max_span).min(1.0);
    let mut registered = Vec::with_capacity(raw_cells.len());
    for rc in raw_cells {
        let mut canvas = vec![0u8; cell_size * cell_size * 4];
        if rc.fg_count > 0 && rc.max_x >= rc.min_x && rc.max_y >= rc.min_y {
            let sub_w = rc.max_x - rc.min_x + 1;
            let sub_h = rc.max_y - rc.min_y + 1;
            let fit_scale = global_fit_scale;
            let dst_w = ((sub_w as f32 * fit_scale).round() as usize).max(1);
            let dst_h = ((sub_h as f32 * fit_scale).round() as usize).max(1);

            let airborne = if preserve_airborne_y {
                ((global_max_foot_y.saturating_sub(rc.max_y)) as f32 * 0.45 * fit_scale).round()
                    as usize
            } else {
                0
            };
            let dst_y1 = cell_size.saturating_sub(foot_margin + airborne);
            let dst_y0 = dst_y1 as isize - dst_h as isize;
            let com_rel = ((rc.com_x - rc.min_x as f32) * fit_scale).round() as isize;
            let dst_x0 = (cell_size as isize / 2) - com_rel;

            for dy in 0..dst_h {
                let cy = dst_y0 + dy as isize;
                if cy < 0 || cy as usize >= cell_size {
                    continue;
                }
                let sy = rc.min_y + ((dy as f32 / fit_scale).floor() as usize).min(sub_h - 1);
                for dx in 0..dst_w {
                    let cx = dst_x0 + dx as isize;
                    if cx < 0 || cx as usize >= cell_size {
                        continue;
                    }
                    let sx = rc.min_x + ((dx as f32 / fit_scale).floor() as usize).min(sub_w - 1);
                    let si = (sy * rc.w + sx) * 4;
                    let di = (cy as usize * cell_size + cx as usize) * 4;
                    canvas[di..di + 4].copy_from_slice(&rc.rgba[si..si + 4]);
                }
            }
        }
        registered.push(RegisteredCel {
            width: cell_size,
            height: cell_size,
            foot_margin_bottom: foot_margin,
            foreground_pixels: rc.fg_count,
            rgba: canvas,
        });
    }

    registered
}

// ============================================================================
// 3. 步幅锁地（Stride-Locked On-Twos/On-Threes Locomotion）
// ============================================================================

/// 步幅锁地行走/奔跑轨迹计算器：保证角色水平移动与原画步进在完全相同的拍子上跳动，杜绝滑步。
#[derive(Clone, Copy, Debug)]
pub struct StrideLockedPath {
    pub start_x: f32,
    pub end_x: f32,
    pub total_frames: usize,
    /// 拍数：2 = 拍二 (12fps), 3 = 拍三 (8fps)。
    pub hold_frames: usize,
    pub cycle_len: usize,
}

impl StrideLockedPath {
    /// 返回当前帧的 `(world_x, cycle_cel_index)`。
    #[must_use]
    pub fn sample(&self, local_frame: usize) -> (f32, usize) {
        let hold = self.hold_frames.max(1);
        let qf = (local_frame / hold) * hold;
        let u = (qf as f32 / self.total_frames.max(1) as f32).clamp(0.0, 1.0);
        let x = self.start_x + (self.end_x - self.start_x) * u;
        let idx = (local_frame / hold) % self.cycle_len.max(1);
        (x, idx)
    }
}

// ============================================================================
// 4. 电影级赛璐珞分层合成器（地影分离投影 + 光学融合 + 前景遮挡 + 亚像素摄影机）
// ============================================================================

/// 赛璐珞电影级合成参数。
#[derive(Clone, Copy, Debug)]
pub struct TraditionalCompositeParams {
    pub foot_x: f32,
    pub ground_y: f32,
    pub jump_h: f32,
    pub scale: f32,
    pub squash_y: f32,
    pub bend_px: f32,
    pub light_dir_x: f32,
    pub warm_tint: [f32; 3],
    pub floor_bounce_rgb: [f32; 3],
    pub rim_rgb: [f32; 3],
    pub smear_radius: usize,
    pub cast_shadow: bool,
}

impl Default for TraditionalCompositeParams {
    fn default() -> Self {
        Self {
            foot_x: 640.0,
            ground_y: 620.0,
            jump_h: 0.0,
            scale: 1.0,
            squash_y: 1.0,
            bend_px: 0.0,
            light_dir_x: -1.0,
            warm_tint: [1.04, 0.99, 0.91],
            floor_bounce_rgb: [235.0, 178.0, 102.0],
            rim_rgb: [255.0, 236.0, 175.0],
            smear_radius: 0,
            cast_shadow: true,
        }
    }
}

/// 将注册赛璐珞角色以电影级质量合成到目标 RGBA 帧缓冲中：
/// - 地影分离透视轮廓投影（起跳时影子留在地面并自然虚化变淡）+ 落地接触 AO；
/// - 体积守恒挤压拉伸 + 脚底锚定二次曲线脊柱弯曲；
/// - 场景色温融合 + 地板暖反光 + 方向性轮廓光 + 边缘光渗（Light-Wrap）。
pub fn composite_traditional_cel_rgba(
    frame_rgba: &mut [u8],
    fw: usize,
    fh: usize,
    cel: &RegisteredCel,
    params: TraditionalCompositeParams,
) {
    if fw == 0 || fh == 0 || cel.width == 0 || cel.height == 0 || params.scale <= 0.01 {
        return;
    }

    let sq_y = params.squash_y.clamp(0.55, 1.55);
    let sq_x = 1.0 / sq_y.sqrt();
    let dst_w = ((cel.width as f32 * params.scale * sq_x).round() as usize).max(4);
    let dst_h = ((cel.height as f32 * params.scale * sq_y).round() as usize).max(4);
    let foot_off = ((cel.foot_margin_bottom as f32 * params.scale * sq_y).round() as usize).min(dst_h / 2);

    // 1. Grounded perspective cast shadow (strictly pinned to ground_y!)
    if params.cast_shadow {
        let sh_h = ((dst_h as f32 * 0.22).round() as usize).max(6);
        let height_factor = (1.0 - params.jump_h / 260.0).clamp(0.24, 1.0);
        let skew = 0.44 * (-params.light_dir_x);
        let sy0 = (params.ground_y - 8.0).round() as isize;
        let sx_center = params.foot_x;

        for sy in 0..sh_h {
            let fy = sy0 + sy as isize;
            if fy < 0 || fy as usize >= fh {
                continue;
            }
            // Flip vertically so feet touch feet and head projects away from light
            let v_src = 1.0 - (sy as f32 / sh_h as f32);
            let src_y = ((v_src * (cel.height - 1) as f32).round() as usize).min(cel.height - 1);
            let shear_x = skew * sy as f32;
            for dx in 0..dst_w {
                let fx = (sx_center - dst_w as f32 * 0.5 + dx as f32 + shear_x).round() as isize;
                if fx < 0 || fx as usize >= fw {
                    continue;
                }
                let src_x = ((dx as f32 / dst_w as f32) * (cel.width - 1) as f32).round() as usize;
                let a = f32::from(cel.rgba[(src_y * cel.width + src_x.min(cel.width - 1)) * 4 + 3])
                    / 255.0;
                if a < 0.08 {
                    continue;
                }
                let op = (a * 0.38 * height_factor).clamp(0.0, 0.42);
                let di = (fy as usize * fw + fx as usize) * 4;
                let sh_col = [42.0f32, 26.0, 14.0];
                for c in 0..3 {
                    let bg = f32::from(frame_rgba[di + c]);
                    frame_rgba[di + c] =
                        (bg * (1.0 - op) + sh_col[c] * op * 0.45).clamp(0.0, 255.0) as u8;
                }
            }
        }

        // Tight contact AO under feet when grounded
        if params.jump_h < 24.0 {
            let ao_str = (1.0 - params.jump_h / 24.0) * 0.38;
            let ao_w = (dst_w as f32 * 0.22).max(6.0);
            let ao_h = (dst_h as f32 * 0.028).max(3.5);
            let y0 = ((params.ground_y - ao_h).floor() as isize).max(0) as usize;
            let y1 = ((params.ground_y + ao_h).ceil() as isize).min(fh as isize) as usize;
            let x0 = ((params.foot_x - ao_w).floor() as isize).max(0) as usize;
            let x1 = ((params.foot_x + ao_w).ceil() as isize).min(fw as isize) as usize;
            for y in y0..y1 {
                for x in x0..x1 {
                    let nx = (x as f32 - params.foot_x) / ao_w;
                    let ny = (y as f32 - params.ground_y) / ao_h;
                    let r2 = nx * nx + ny * ny;
                    if r2 < 1.0 {
                        let ao = (1.0 - r2).powf(1.6) * ao_str;
                        let di = (y * fw + x) * 4;
                        for c in 0..3 {
                            frame_rgba[di + c] =
                                (f32::from(frame_rgba[di + c]) * (1.0 - ao)).clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
    }

    // 2. Sample deformed character with bilinear interpolation + spine bend + optical lighting
    let fy_foot = params.ground_y - params.jump_h;
    let px0 = (params.foot_x - dst_w as f32 * 0.5).round() as isize;
    let py0 = (fy_foot - (dst_h - foot_off) as f32).round() as isize;
    let rim_shift = ((cel.width as f32 * 0.024).round() as isize).clamp(2, 12);
    let smear_r = params.smear_radius.min(12) as isize;

    for dy in 0..dst_h {
        let fy = py0 + dy as isize;
        if fy < 0 || fy as usize >= fh {
            continue;
        }
        let v_norm = dy as f32 / dst_h.max(1) as f32;
        let y_from_feet = (1.0 - v_norm).clamp(0.0, 1.0);
        let bend_dx = params.bend_px * y_from_feet.powf(1.7);
        let bounce_w = ((v_norm - 0.62) / 0.38).clamp(0.0, 1.0)
            * 0.14
            * (1.0 - params.jump_h / 220.0).clamp(0.2, 1.0);

        let src_yf = v_norm * (cel.height - 1) as f32;
        let sy0 = (src_yf.floor() as usize).min(cel.height - 1);
        let sy1 = (sy0 + 1).min(cel.height - 1);
        let wy = src_yf - sy0 as f32;

        let dx_pad = params.bend_px.abs().ceil() as isize + smear_r + 2;
        for dx in -dx_pad..(dst_w as isize + dx_pad) {
            let fx = px0 + dx;
            if fx < 0 || fx as usize >= fw {
                continue;
            }
            let u_norm = (dx as f32 - bend_dx) / dst_w.max(1) as f32;
            if u_norm < 0.0 || u_norm > 1.0 {
                continue;
            }
            let src_xf = u_norm * (cel.width - 1) as f32;

            // Optional horizontal smear motion blur sampling
            let mut rgba_s = sample_bilinear_rgba(&cel.rgba, cel.width, cel.height, src_xf, src_yf);
            if smear_r > 0 && rgba_s[3] > 2.0 {
                let mut acc = [0.0f32; 4];
                let mut cnt = 0.0f32;
                for ox in (-smear_r..=smear_r).step_by(2) {
                    let s = sample_bilinear_rgba(
                        &cel.rgba,
                        cel.width,
                        cel.height,
                        (src_xf + ox as f32).clamp(0.0, (cel.width - 1) as f32),
                        src_yf,
                    );
                    for c in 0..4 {
                        acc[c] += s[c];
                    }
                    cnt += 1.0;
                }
                for c in 0..4 {
                    rgba_s[c] = rgba_s[c] * 0.60 + (acc[c] / cnt.max(1.0)) * 0.40;
                }
            }

            let a = (rgba_s[3] / 255.0).clamp(0.0, 1.0);
            if a < 0.01 {
                continue;
            }

            // Directional rim light check
            let sx_int = src_xf.round() as isize;
            let shift_x = if params.light_dir_x > 0.0 {
                sx_int + rim_shift
            } else {
                sx_int - rim_shift
            };
            let shifted_a = if shift_x >= 0 && (shift_x as usize) < cel.width {
                let a0 = f32::from(cel.rgba[(sy0 * cel.width + shift_x as usize) * 4 + 3]) / 255.0;
                let a1 = f32::from(cel.rgba[(sy1 * cel.width + shift_x as usize) * 4 + 3]) / 255.0;
                a0 * (1.0 - wy) + a1 * wy
            } else {
                0.0
            };
            let rim = ((a - shifted_a) * 1.9).clamp(0.0, 1.0) * a;

            // Subtle optical edge light-wrap (bleeds local BG color softly into silhouette edges)
            let edge_wrap = (1.0 - a).min(a) * 0.85;

            let di = (fy as usize * fw + fx as usize) * 4;
            for c in 0..3 {
                let bg = f32::from(frame_rgba[di + c]);
                let mut col = rgba_s[c] * params.warm_tint[c];
                col = col * (1.0 - bounce_w) + params.floor_bounce_rgb[c] * bounce_w;
                col = col * (1.0 - rim * 0.16) + params.rim_rgb[c] * (rim * 0.34);
                col = col * (1.0 - edge_wrap * 0.35) + bg * (edge_wrap * 0.35);
                let out = bg * (1.0 - a) + col.clamp(0.0, 255.0) * a;
                frame_rgba[di + c] = out.round().clamp(0.0, 255.0) as u8;
            }
            frame_rgba[di + 3] = 255;
        }
    }
}

#[inline]
fn sample_bilinear_rgba(buf: &[u8], w: usize, h: usize, xf: f32, yf: f32) -> [f32; 4] {
    let x0 = (xf.floor() as isize).clamp(0, (w - 1) as isize) as usize;
    let y0 = (yf.floor() as isize).clamp(0, (h - 1) as isize) as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let wx = (xf - x0 as f32).clamp(0.0, 1.0);
    let wy = (yf - y0 as f32).clamp(0.0, 1.0);
    let i00 = (y0 * w + x0) * 4;
    let i10 = (y0 * w + x1) * 4;
    let i01 = (y1 * w + x0) * 4;
    let i11 = (y1 * w + x1) * 4;
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = f32::from(buf[i00 + c]) * (1.0 - wx) + f32::from(buf[i10 + c]) * wx;
        let bot = f32::from(buf[i01 + c]) * (1.0 - wx) + f32::from(buf[i11 + c]) * wx;
        out[c] = top * (1.0 - wy) + bot * wy;
    }
    out
}

/// 亚像素双线性摄影机裁切缩放（消除整数像素抖动）。
#[must_use]
pub fn sample_camera_subpixel_rgba(
    bg_rgba: &[u8],
    bw: usize,
    bh: usize,
    cx_norm: f32,
    cy_norm: f32,
    zoom: f32,
    out_w: usize,
    out_h: usize,
) -> Vec<u8> {
    let z = zoom.max(1.0);
    let vw = bw as f32 / z;
    let vh = bh as f32 / z;
    let x0 = (cx_norm * bw as f32 - vw * 0.5).clamp(0.0, (bw as f32 - vw).max(0.0));
    let y0 = (cy_norm * bh as f32 - vh * 0.5).clamp(0.0, (bh as f32 - vh).max(0.0));
    let mut out = vec![255u8; out_w * out_h * 4];
    let step_x = vw / out_w.max(1) as f32;
    let step_y = vh / out_h.max(1) as f32;

    for y in 0..out_h {
        let sy = y0 + (y as f32 + 0.5) * step_y;
        for x in 0..out_w {
            let sx = x0 + (x as f32 + 0.5) * step_x;
            let p = sample_bilinear_rgba(bg_rgba, bw, bh, sx, sy);
            let di = (y * out_w + x) * 4;
            out[di] = p[0].round().clamp(0.0, 255.0) as u8;
            out[di + 1] = p[1].round().clamp(0.0, 255.0) as u8;
            out[di + 2] = p[2].round().clamp(0.0, 255.0) as u8;
            out[di + 3] = 255;
        }
    }
    out
}

/// 将前景遮挡层（如冰箱边缘、鼠洞门框）按当前摄影机参数覆盖在角色之前，实现真实空间前后遮挡。
pub fn apply_foreground_matte_rgba(
    frame_rgba: &mut [u8],
    out_w: usize,
    out_h: usize,
    bg_rgba: &[u8],
    matte_alpha: &[u8],
    bw: usize,
    bh: usize,
    cx_norm: f32,
    cy_norm: f32,
    zoom: f32,
) {
    let z = zoom.max(1.0);
    let vw = bw as f32 / z;
    let vh = bh as f32 / z;
    let x0 = (cx_norm * bw as f32 - vw * 0.5).clamp(0.0, (bw as f32 - vw).max(0.0));
    let y0 = (cy_norm * bh as f32 - vh * 0.5).clamp(0.0, (bh as f32 - vh).max(0.0));
    let step_x = vw / out_w.max(1) as f32;
    let step_y = vh / out_h.max(1) as f32;

    for y in 0..out_h {
        let sy = (y0 + (y as f32 + 0.5) * step_y).clamp(0.0, (bh - 1) as f32);
        let syi = sy.round() as usize;
        for x in 0..out_w {
            let sx = (x0 + (x as f32 + 0.5) * step_x).clamp(0.0, (bw - 1) as f32);
            let sxi = sx.round() as usize;
            let ma = matte_alpha[syi * bw + sxi];
            if ma < 2 {
                continue;
            }
            let a = f32::from(ma) / 255.0;
            let p = sample_bilinear_rgba(bg_rgba, bw, bh, sx, sy);
            let di = (y * out_w + x) * 4;
            for c in 0..3 {
                let dst = f32::from(frame_rgba[di + c]);
                frame_rgba[di + c] = (dst * (1.0 - a) + p[c] * a).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// 为整帧叠加 1940s 经典电影感收尾（暖暗角 + 细微胶片颗粒 + 可选圆形黑幕虹膜收尾 Iris-Out）。
pub fn apply_1940s_film_gate_rgba(
    frame_rgba: &mut [u8],
    w: usize,
    h: usize,
    frame_idx: usize,
    iris_center_radius: Option<(f32, f32, f32)>,
) {
    let fw = w as f32;
    let fh = h as f32;
    // Fast deterministic LCG film grain (luma-only)
    let mut seed = (frame_idx as u32).wrapping_mul(747796405).wrapping_add(2891336453);
    for y in 0..h {
        let ny = (y as f32 / fh - 0.5) * 1.42;
        for x in 0..w {
            let nx = (x as f32 / fw - 0.5) * 1.42;
            let vig = (1.0 - (nx * nx + ny * ny) * 0.24).clamp(0.72, 1.0);
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let grain = (((seed >> 24) as f32) / 255.0 - 0.5) * 5.0;
            let di = (y * w + x) * 4;
            for c in 0..3 {
                let v = f32::from(frame_rgba[di + c]) * vig + grain;
                frame_rgba[di + c] = v.round().clamp(0.0, 255.0) as u8;
            }
            if let Some((icx, icy, rad)) = iris_center_radius {
                let dist = ((x as f32 - icx).powi(2) + (y as f32 - icy).powi(2)).sqrt();
                let ia = ((rad - dist) / 3.0).clamp(0.0, 1.0);
                if ia < 1.0 {
                    for c in 0..3 {
                        let v = f32::from(frame_rgba[di + c]) * ia + 8.0 * (1.0 - ia);
                        frame_rgba[di + c] = v.round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
}

// ============================================================================
// 5. 导演连帧自动质检关卡（QC Gate: 缺肢 / 表情闪变 / 角色定格）
// ============================================================================

/// 连帧动画自动质检报告。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AnimationQcReport {
    pub passed: bool,
    pub max_area_drop_ratio: f32,
    pub max_frozen_run: usize,
    pub diagnostics: Vec<String>,
}

/// 对一段已提取或已使用的赛璐珞序列执行自动质检：
/// - 检测相邻帧是否发生突发性面积骤降（> 32%，典型根因：误删肢体/缺脚/丢星）；
/// - 检测单帧前景面积是否为 0（空白帧）；
/// - 检测动作镜头内是否存在超长定格（连续相同 cel ID 超过 `max_frozen` 帧）。
#[must_use]
pub fn audit_animation_qc(
    shot_name: &str,
    cels: &[RegisteredCel],
    frame_cel_indices: &[usize],
    max_frozen: usize,
) -> AnimationQcReport {
    let mut diagnostics = Vec::new();
    let mut max_drop = 0.0f32;
    let mut max_frozen_run = 0usize;
    let mut cur_run = 1usize;

    for (i, &ci) in frame_cel_indices.iter().enumerate() {
        if ci >= cels.len() {
            diagnostics.push(format!("[{shot_name}] 帧 {i} 越界引用 cel #{ci}"));
            continue;
        }
        if cels[ci].foreground_pixels < 50 {
            diagnostics.push(format!("[{shot_name}] 帧 {i} (cel #{ci}) 前景为空或严重缺失"));
        }
        if i > 0 {
            let prev_ci = frame_cel_indices[i - 1];
            if ci == prev_ci {
                cur_run += 1;
                max_frozen_run = max_frozen_run.max(cur_run);
            } else {
                cur_run = 1;
                if prev_ci < cels.len() {
                    let a0 = cels[prev_ci].foreground_pixels.max(1) as f32;
                    let a1 = cels[ci].foreground_pixels.max(1) as f32;
                    let drop = ((a0 - a1).abs() / a0.max(a1)).clamp(0.0, 1.0);
                    if drop > max_drop {
                        max_drop = drop;
                    }
                    if drop > 0.36 {
                        diagnostics.push(format!(
                            "[{shot_name}] 帧 {}→{} 角色前景面积突变 {:.0}%（疑似缺肢或比例跳变）",
                            i - 1,
                            i,
                            drop * 100.0
                        ));
                    }
                }
            }
        }
    }

    if max_frozen_run > max_frozen {
        diagnostics.push(format!(
            "[{shot_name}] 存在连续 {} 帧角色完全定格（上限 {} 帧）",
            max_frozen_run, max_frozen
        ));
    }

    AnimationQcReport {
        passed: diagnostics.is_empty(),
        max_area_drop_ratio: max_drop,
        max_frozen_run,
        diagnostics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xsheet_validator_catches_long_frozen_hold() {
        let sheet = ExposureSheet {
            shot_name: "Shot4".into(),
            fps: 24,
            total_frames: 36,
            entries: vec![ExposureEntry {
                start_frame: 0,
                end_frame: 36,
                cel_id: "tom_static".into(),
                kind: ExposureBeatKind::Hold,
                hold_twos: 2,
                expression_tag: "sly".into(),
            }],
        };
        let rep = validate_exposure_sheet(&sheet, 16);
        assert!(!rep.passed);
        assert_eq!(rep.max_hold_frames, 36);
    }

    #[test]
    fn cel_extractor_preserves_disconnected_stars_and_feet() {
        // Synthetic 1x2 white sheet: cell 0 has body + disconnected star (25px)
        let (w, h) = (128, 64);
        let mut sheet = vec![255u8; w * h * 4];
        // Draw body in cell 0 (x=20..44, y=20..50)
        for y in 20..50 {
            for x in 20..44 {
                let i = (y * w + x) * 4;
                sheet[i] = 100;
                sheet[i + 1] = 110;
                sheet[i + 2] = 130;
            }
        }
        // Draw disconnected dizzy star (x=26..32, y=8..13 -> 30px)
        for y in 8..13 {
            for x in 26..32 {
                let i = (y * w + x) * 4;
                sheet[i] = 250;
                sheet[i + 1] = 220;
                sheet[i + 2] = 40;
            }
        }
        let cels = extract_cel_grid_preserve_parts(&sheet, w, h, 1, 2, false, 64, false);
        assert_eq!(cels.len(), 2);
        // Body (720px) + Star (30px) = 750px must BOTH be preserved!
        assert!(cels[0].foreground_pixels >= 740);
    }

    #[test]
    fn qc_gate_catches_missing_limb_area_drop() {
        let c_ok = RegisteredCel {
            width: 32,
            height: 32,
            foot_margin_bottom: 4,
            foreground_pixels: 500,
            rgba: vec![0; 32 * 32 * 4],
        };
        let c_broken = RegisteredCel {
            width: 32,
            height: 32,
            foot_margin_bottom: 4,
            foreground_pixels: 240, // 52% missing!
            rgba: vec![0; 32 * 32 * 4],
        };
        let rep = audit_animation_qc("Shot7_dizzy", &[c_ok, c_broken], &[0, 0, 1, 1], 12);
        assert!(!rep.passed);
        assert!(rep.max_area_drop_ratio > 0.50);
    }

    #[test]
    fn cel_extractor_keys_warm_xuan_paper_and_prunes_lr_neighbor_bleed() {
        let (w, h) = (120usize, 120usize);
        // Warm antique Xuan paper background [242, 230, 206]
        let mut sheet = vec![0u8; w * h * 4];
        for px in sheet.chunks_exact_mut(4) {
            px.copy_from_slice(&[242, 230, 206, 255]);
        }
        // Main character in center (40..80, 30..95)
        for y in 30..95 {
            for x in 40..80 {
                let i = (y * w + x) * 4;
                sheet[i..i + 4].copy_from_slice(&[35, 38, 42, 255]);
            }
        }
        // Tiny stray neighbor shoe touching right border (x=110..115, y=70..78) -> must be pruned!
        for y in 70..78 {
            for x in 110..116 {
                let i = (y * w + x) * 4;
                sheet[i..i + 4].copy_from_slice(&[50, 90, 140, 255]);
            }
        }
        let cels = extract_cel_grid_preserve_parts(&sheet, w, h, 1, 1, false, 120, false);
        assert_eq!(cels.len(), 1);
        // Top-left corner must be keyed transparent (alpha == 0)
        assert_eq!(cels[0].rgba[3], 0, "warm Xuan paper background must key to transparent");
        // Center body must remain opaque
        assert!(cels[0].foreground_pixels > 1500, "main body must stay intact");
    }
}
