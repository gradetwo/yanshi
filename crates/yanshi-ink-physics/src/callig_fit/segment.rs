//! 自动切字：竖排/横排列行投影、动态规划粘连切分与偏旁合并。

use super::*;

/// 合并距离过近的投影区间（避免左右/上下偏旁被误切成两个字）。
pub(super) fn merge_close_spans(spans: &[(usize, usize)], max_gap: usize) -> Vec<(usize, usize)> {
    if spans.is_empty() {
        return Vec::new();
    }
    let mut out = vec![spans[0]];
    for &(s, e) in &spans[1..] {
        let last = out.last_mut().unwrap();
        if s <= last.1 + max_gap {
            last.1 = last.1.max(e);
        } else {
            out.push((s, e));
        }
    }
    out
}

pub(super) fn find_1d_spans(proj: &[f32], thresh: f32, min_len: usize) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut in_span = false;
    let mut start = 0usize;
    for (i, &v) in proj.iter().enumerate() {
        if v > thresh {
            if !in_span {
                in_span = true;
                start = i;
            }
        } else if in_span {
            in_span = false;
            if i - start >= min_len {
                spans.push((start, i));
            }
        }
    }
    if in_span && proj.len() - start >= min_len {
        spans.push((start, proj.len()));
    }
    spans
}

/// 按期望切分数量智能合并最小间距区间（处理偏旁分离或字间距不均）。
pub(super) fn merge_spans_to_target(
    mut spans: Vec<(usize, usize)>,
    target_count: usize,
) -> Vec<(usize, usize)> {
    while spans.len() > target_count && target_count > 0 {
        let mut best_idx = 0usize;
        let mut best_gap = usize::MAX;
        for i in 0..spans.len() - 1 {
            let gap = spans[i + 1].0.saturating_sub(spans[i].1);
            if gap < best_gap {
                best_gap = gap;
                best_idx = i;
            }
        }
        let merged = (spans[best_idx].0, spans[best_idx + 1].1);
        spans[best_idx] = merged;
        spans.remove(best_idx + 1);
    }
    spans
}

/// 估算某个候选列带内的自然纵向字数，用于在石花/纸纹噪声导致列投影无零值时挑选真实列分割。
fn column_natural_rows(
    ink_map: &[f32],
    w: usize,
    h: usize,
    gy0: usize,
    gy1: usize,
    cx0: usize,
    cx1: usize,
) -> (usize, bool) {
    if cx0 >= cx1 || gy0 >= gy1 {
        return (0, false);
    }
    let mut y_proj = vec![0.0f32; h];
    for (y, proj_slot) in y_proj.iter_mut().enumerate().take(gy1).skip(gy0) {
        let row = y * w;
        let mut sum = 0.0f32;
        for &v in &ink_map[row + cx0..row + cx1] {
            if v > 0.10 {
                sum += v;
            }
        }
        *proj_slot = sum;
    }
    let max_y_proj = y_proj.iter().copied().fold(0.0f32, f32::max);
    let y_thresh = (max_y_proj * 0.07).max(0.8);
    let raw_rows = find_1d_spans(&y_proj, y_thresh, 4);
    let rows = merge_close_spans(&raw_rows, ((cx1 - cx0) / 8).max(2));
    let col_w = (cx1 - cx0).max(4);
    let has_merged = rows
        .iter()
        .any(|&(a, b)| (b.saturating_sub(a) as f32) > col_w as f32 * 1.45);
    (rows.len(), has_merged)
}

/// 噪声拓片/深色纸本中列间隙往往没有绝对零墨量，普通固定阈值会把多列粘成一列。
/// 在投影相对谷底/峰值的多个候选阈值上切列，并用「列内自然字数是否吻合期望总字数」挑选最优切法。
#[allow(clippy::too_many_arguments)]
fn adaptive_column_spans(
    ink_map: &[f32],
    w: usize,
    h: usize,
    gy0: usize,
    gy1: usize,
    expected_chars: usize,
    raw: &[f32],
    initial: Vec<(usize, usize)>,
) -> Vec<(usize, usize)> {
    if initial.is_empty() || w < 8 || expected_chars <= 1 {
        return initial;
    }
    let mut sorted: Vec<f32> = raw.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let base = sorted[(sorted.len() / 10).min(sorted.len() - 1)];
    let hi = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
    let col_h_f = gy1.saturating_sub(gy0).max(1) as f32;
    let min_contrast = (col_h_f * 0.04).clamp(3.0, 8.0);
    if hi - base < min_contrast {
        return initial;
    }
    // 轻微平滑，避免单像素石花让投影尖刺把字列切碎
    let mut smooth = vec![0.0f32; w];
    for (x, sm_slot) in smooth.iter_mut().enumerate().take(w) {
        let x0 = x.saturating_sub(2);
        let x1 = (x + 3).min(w);
        *sm_slot = raw[x0..x1].iter().sum::<f32>() / (x1 - x0) as f32;
    }
    let merge_gap = (w / 45).max(3);
    let filter_and_score = |mut spans: Vec<(usize, usize)>| -> (usize, Vec<(usize, usize)>) {
        if spans.is_empty() {
            return (usize::MAX, spans);
        }
        let masses: Vec<f32> = spans
            .iter()
            .map(|&(a, b)| raw[a..b].iter().sum::<f32>())
            .collect();
        let max_mass = masses.iter().copied().fold(0.0f32, f32::max);
        let min_mass = (max_mass * 0.035).max((col_h_f * 0.08).clamp(6.0, 18.0));
        let mut keep = Vec::with_capacity(spans.len());
        for (sp, m) in spans.iter().copied().zip(masses) {
            if sp.1.saturating_sub(sp.0) >= 6 && m >= min_mass {
                keep.push(sp);
            }
        }
        spans = keep;
        if spans.is_empty() {
            return (usize::MAX, spans);
        }
        let mut natural_total = 0usize;
        let mut any_merged = false;
        for &(a, b) in &spans {
            let (n, merged) = column_natural_rows(ink_map, w, h, gy0, gy1, a, b);
            natural_total += n;
            any_merged |= merged;
        }
        let err = natural_total.abs_diff(expected_chars);
        let cost =
            err * 100 + usize::from(any_merged) * 30 + if err == 0 && !any_merged { 0 } else { 10 };
        (cost, spans)
    };

    let (mut best_cost, mut best_spans) = filter_and_score(initial.clone());
    for frac in [0.10f32, 0.16, 0.22, 0.28, 0.35, 0.42, 0.50] {
        let th = base + (hi - base) * frac;
        let cand_raw = find_1d_spans(&smooth, th, 6);
        let cand = merge_close_spans(&cand_raw, merge_gap);
        if cand.is_empty() || cand.len() > expected_chars {
            continue;
        }
        let (cost, spans) = filter_and_score(cand);
        if cost < best_cost || (cost == best_cost && spans.len() < best_spans.len()) {
            best_cost = cost;
            best_spans = spans;
        }
    }
    if best_spans.is_empty() {
        initial
    } else {
        best_spans
    }
}

/// 阶段 1b：自动裁切整幅真迹中的每个单字包围盒（支持 `vertical_rtl` / `horizontal_ltr` / `horizontal_rtl` / `single_char`）。
pub fn segment_plate_characters(
    plate: &PreprocessedPlate,
    layout_mode: &str,
    expected_chars: usize,
) -> Vec<CharCropBox> {
    let w = plate.width as usize;
    let h = plate.height as usize;
    if w == 0 || h == 0 || plate.ink_map.is_empty() {
        return Vec::new();
    }

    let mut gx0 = w;
    let mut gy0 = h;
    let mut gx1 = 0usize;
    let mut gy1 = 0usize;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            if plate.ink_map[row + x] > 0.10 {
                gx0 = gx0.min(x);
                gy0 = gy0.min(y);
                gx1 = gx1.max(x + 1);
                gy1 = gy1.max(y + 1);
            }
        }
    }
    if gx0 >= gx1 || gy0 >= gy1 {
        return Vec::new();
    }

    let pad_box = |x0: usize, y0: usize, x1: usize, y1: usize, col: usize, row: usize| {
        let bw = x1.saturating_sub(x0).max(4);
        let bh = y1.saturating_sub(y0).max(4);
        let side = bw.max(bh);
        let pad = (side as f32 * 0.14).round() as usize;
        let cx = (x0 + x1) / 2;
        let cy = (y0 + y1) / 2;
        let half = side / 2 + pad;
        let rx0 = cx.saturating_sub(half);
        let ry0 = cy.saturating_sub(half);
        let rx1 = (cx + half).min(w);
        let ry1 = (cy + half).min(h);
        CharCropBox {
            x: rx0 as u32,
            y: ry0 as u32,
            w: rx1.saturating_sub(rx0).max(4) as u32,
            h: ry1.saturating_sub(ry0).max(4) as u32,
            col,
            row,
        }
    };

    if layout_mode == "single_char" || expected_chars == 1 {
        return vec![pad_box(gx0, gy0, gx1, gy1, 0, 0)];
    }

    struct LineBand {
        a0: usize,
        a1: usize,
        proj: Vec<f32>,
        ink0: usize,
        ink1: usize,
        spans: Vec<(usize, usize)>,
        has_merged: bool,
    }

    let apportion_targets = |weights: &[f32], total_chars: usize| -> Vec<usize> {
        let n = weights.len();
        let mut targets = vec![0usize; n];
        if total_chars == 0 || n == 0 {
            return targets;
        }
        if n == 1 {
            targets[0] = total_chars;
            return targets;
        }
        if total_chars < n {
            return targets;
        }
        let w_sum: f32 = weights.iter().sum::<f32>().max(1.0);
        let mut fracs: Vec<(usize, f32)> = Vec::with_capacity(n);
        for (i, &wt) in weights.iter().enumerate() {
            let exact = (wt / w_sum) * total_chars as f32;
            let base = (exact.floor() as usize).max(1);
            targets[i] = base;
            fracs.push((i, exact - exact.floor()));
        }
        let assigned: usize = targets.iter().sum();
        if assigned < total_chars {
            fracs.sort_by(|a, b| b.1.total_cmp(&a.1));
            for &(i, _) in fracs.iter().take(total_chars - assigned) {
                targets[i] += 1;
            }
        } else if assigned > total_chars {
            fracs.sort_by(|a, b| a.1.total_cmp(&b.1));
            let mut excess = assigned - total_chars;
            for &(i, _) in &fracs {
                if excess == 0 {
                    break;
                }
                if targets[i] > 1 {
                    targets[i] -= 1;
                    excess -= 1;
                }
            }
        }
        targets
    };

    let mut boxes = Vec::new();
    if layout_mode == "horizontal_ltr" || layout_mode == "horizontal_rtl" {
        let is_rtl = layout_mode == "horizontal_rtl";
        let mut y_proj = vec![0.0f32; h];
        for (y, yp) in y_proj.iter_mut().enumerate().take(gy1).skip(gy0) {
            let row = y * w;
            let mut sum = 0.0f32;
            for x in gx0..gx1 {
                if plate.ink_map[row + x] > 0.10 {
                    sum += plate.ink_map[row + x];
                }
            }
            *yp = sum;
        }
        let max_y_proj = y_proj.iter().copied().fold(0.0f32, f32::max);
        let y_thresh = (max_y_proj * 0.025).clamp(1.2, 4.5);
        let raw_rows = find_1d_spans(&y_proj, y_thresh, 6);
        let mut rows = merge_close_spans(&raw_rows, (h / 45).max(3));
        let row_masses: Vec<f32> = rows
            .iter()
            .map(|&(ry0, ry1)| y_proj[ry0..ry1].iter().sum::<f32>())
            .collect();
        let max_row_mass = row_masses.iter().copied().fold(0.0f32, f32::max);
        if max_row_mass > 0.0 {
            let min_mass = (max_row_mass * 0.035).max(18.0);
            rows = rows
                .into_iter()
                .zip(row_masses)
                .filter(|&((ry0, ry1), m)| m >= min_mass && ry1.saturating_sub(ry0) >= 6)
                .map(|(r, _)| r)
                .collect();
        }

        // 预先统计每行横向墨量投影、有效横跨 [rx0, rx1] 与自然切分结果
        let mut row_data: Vec<LineBand> = Vec::with_capacity(rows.len());
        for &(ry0, ry1) in &rows {
            let mut x_proj = vec![0.0f32; w];
            let mut rx0 = gx1;
            let mut rx1 = gx0;
            for y in ry0..ry1 {
                let row = y * w;
                for x in gx0..gx1 {
                    if plate.ink_map[row + x] > 0.10 {
                        x_proj[x] += plate.ink_map[row + x];
                    }
                }
            }
            for (x, &v) in x_proj.iter().enumerate().take(gx1).skip(gx0) {
                if v > 0.4 {
                    rx0 = rx0.min(x);
                    rx1 = rx1.max(x + 1);
                }
            }
            if rx0 >= rx1 {
                rx0 = gx0;
                rx1 = gx1;
            }
            let max_x_proj = x_proj.iter().copied().fold(0.0f32, f32::max);
            let x_thresh = (max_x_proj * 0.07).max(0.8);
            let raw_cols = find_1d_spans(&x_proj, x_thresh, 4);
            let cols = merge_close_spans(&raw_cols, ((ry1 - ry0) / 8).max(2));
            let row_h = (ry1 - ry0).max(4);
            let has_merged = cols
                .iter()
                .any(|&(a, b)| (b.saturating_sub(a) as f32) > row_h as f32 * 1.45);
            row_data.push(LineBand {
                a0: ry0,
                a1: ry1,
                proj: x_proj,
                ink0: rx0,
                ink1: rx1,
                spans: cols,
                has_merged,
            });
        }

        let natural_total: usize = row_data.iter().map(|r| r.spans.len()).sum();
        let any_merged = row_data.iter().any(|r| r.has_merged);
        let use_natural_counts =
            expected_chars > 0 && natural_total == expected_chars && !any_merged;
        let row_targets: Vec<usize> = if use_natural_counts {
            row_data.iter().map(|r| r.spans.len()).collect()
        } else {
            let weights: Vec<f32> = row_data
                .iter()
                .map(|r| {
                    r.ink1
                        .saturating_sub(r.ink0)
                        .max(r.a1.saturating_sub(r.a0))
                        .max(1) as f32
                })
                .collect();
            apportion_targets(&weights, expected_chars)
        };

        for (
            ri,
            LineBand {
                a0: ry0,
                a1: ry1,
                proj: x_proj,
                ink0: rx0,
                ink1: rx1,
                spans: mut cols,
                ..
            },
        ) in row_data.into_iter().enumerate()
        {
            let target_k = row_targets.get(ri).copied().unwrap_or(0);
            if target_k > 0 {
                if cols.len() > target_k {
                    cols = merge_spans_to_target(cols, target_k);
                }
                let total_w: usize = cols.iter().map(|&(a, b)| b.saturating_sub(a)).sum();
                let mean_w = if cols.is_empty() {
                    0.0
                } else {
                    total_w as f32 / cols.len() as f32
                };
                let row_h = (ry1 - ry0).max(4);
                let has_tiny_box = cols.len() > 1
                    && cols.iter().any(|&(a, b)| {
                        let cw = b.saturating_sub(a) as f32;
                        cw < mean_w * 0.25 || cw < row_h as f32 * 0.28
                    });
                let has_merged_box = cols
                    .iter()
                    .any(|&(a, b)| (b.saturating_sub(a) as f32) > row_h as f32 * 1.45);
                if cols.len() != target_k || has_tiny_box || has_merged_box {
                    cols = split_column_dp(&x_proj, rx0, rx1, target_k, row_h);
                }
            }
            if is_rtl {
                cols.reverse();
            }
            for (ci, &(cx0, cx1)) in cols.iter().enumerate() {
                let mut ly0 = ry1;
                let mut ly1 = ry0;
                for y in ry0..ry1 {
                    let row = y * w;
                    for x in cx0..cx1 {
                        if plate.ink_map[row + x] > 0.10 {
                            ly0 = ly0.min(y);
                            ly1 = ly1.max(y + 1);
                        }
                    }
                }
                if ly0 < ly1 {
                    boxes.push(pad_box(cx0, ly0, cx1, ly1, ci, ri));
                }
            }
        }
    } else {
        let mut x_proj = vec![0.0f32; w];
        for y in gy0..gy1 {
            let row = y * w;
            for x in gx0..gx1 {
                if plate.ink_map[row + x] > 0.10 {
                    x_proj[x] += plate.ink_map[row + x];
                }
            }
        }
        let max_x_proj = x_proj.iter().copied().fold(0.0f32, f32::max);
        let x_thresh = (max_x_proj * 0.025).clamp(1.2, 4.5);
        let raw_cols = find_1d_spans(&x_proj, x_thresh, 6);
        let mut cols = merge_close_spans(&raw_cols, (w / 45).max(3));
        let col_masses: Vec<f32> = cols
            .iter()
            .map(|&(cx0, cx1)| x_proj[cx0..cx1].iter().sum::<f32>())
            .collect();
        let max_col_mass = col_masses.iter().copied().fold(0.0f32, f32::max);
        let max_col_w = cols
            .iter()
            .map(|&(cx0, cx1)| cx1.saturating_sub(cx0))
            .max()
            .unwrap_or(0);
        if max_col_mass > 0.0 {
            // 保留单字落款/稀疏末列（如仅含“一”字），仅滤除微弱边角噪点
            let min_mass = (max_col_mass * 0.035).max(18.0);
            let min_w = ((max_col_w as f32 * 0.20).round() as usize).max(6);
            cols = cols
                .into_iter()
                .zip(col_masses)
                .filter(|&((cx0, cx1), m)| m >= min_mass && cx1.saturating_sub(cx0) >= min_w)
                .map(|(c, _)| c)
                .collect();
        }
        // 噪声拓片列投影通常没有真正零间隙，若初始投影把多列粘成一列，改用自适应谷底切列
        if cols.len() <= 1 && expected_chars > 1 {
            cols = adaptive_column_spans(
                &plate.ink_map,
                w,
                h,
                gy0,
                gy1,
                expected_chars,
                &x_proj,
                cols,
            );
        }
        cols.reverse();

        // 预先统计每列纵向墨量投影、有效纵跨 [cy0, cy1] 与自然切分结果
        let mut col_data: Vec<LineBand> = Vec::with_capacity(cols.len());
        for &(cx0, cx1) in &cols {
            let mut y_proj = vec![0.0f32; h];
            let mut cy0 = gy1;
            let mut cy1 = gy0;
            for (y, yp) in y_proj.iter_mut().enumerate().take(gy1).skip(gy0) {
                let row = y * w;
                let mut sum = 0.0f32;
                for x in cx0..cx1 {
                    if plate.ink_map[row + x] > 0.10 {
                        sum += plate.ink_map[row + x];
                    }
                }
                *yp = sum;
                if sum > 0.4 {
                    cy0 = cy0.min(y);
                    cy1 = cy1.max(y + 1);
                }
            }
            if cy0 >= cy1 {
                cy0 = gy0;
                cy1 = gy1;
            }
            let max_y_proj = y_proj.iter().copied().fold(0.0f32, f32::max);
            let y_thresh = (max_y_proj * 0.07).max(0.8);
            let raw_rows = find_1d_spans(&y_proj, y_thresh, 4);
            let rows = merge_close_spans(&raw_rows, ((cx1 - cx0) / 8).max(2));
            let col_w = (cx1 - cx0).max(4);
            let has_merged = rows
                .iter()
                .any(|&(a, b)| (b.saturating_sub(a) as f32) > col_w as f32 * 1.45);
            col_data.push(LineBand {
                a0: cx0,
                a1: cx1,
                proj: y_proj,
                ink0: cy0,
                ink1: cy1,
                spans: rows,
                has_merged,
            });
        }

        let natural_total: usize = col_data.iter().map(|c| c.spans.len()).sum();
        let any_merged = col_data.iter().any(|c| c.has_merged);
        let use_natural_counts =
            expected_chars > 0 && natural_total == expected_chars && !any_merged;
        let col_targets: Vec<usize> = if use_natural_counts {
            col_data.iter().map(|c| c.spans.len()).collect()
        } else {
            let weights: Vec<f32> = col_data
                .iter()
                .map(|c| {
                    c.ink1
                        .saturating_sub(c.ink0)
                        .max(c.a1.saturating_sub(c.a0))
                        .max(1) as f32
                })
                .collect();
            apportion_targets(&weights, expected_chars)
        };

        for (
            ci,
            LineBand {
                a0: cx0,
                a1: cx1,
                proj: y_proj,
                ink0: cy0,
                ink1: cy1,
                spans: mut rows,
                ..
            },
        ) in col_data.into_iter().enumerate()
        {
            let target_k = col_targets.get(ci).copied().unwrap_or(0);
            if target_k > 0 {
                if rows.len() > target_k {
                    rows = merge_spans_to_target(rows, target_k);
                }
                let total_h: usize = rows.iter().map(|&(a, b)| b.saturating_sub(a)).sum();
                let mean_h = if rows.is_empty() {
                    0.0
                } else {
                    total_h as f32 / rows.len() as f32
                };
                let col_w = (cx1 - cx0).max(4);
                let has_tiny_box = rows.len() > 1
                    && rows.iter().any(|&(a, b)| {
                        let rh = b.saturating_sub(a) as f32;
                        rh < mean_h * 0.25 || rh < col_w as f32 * 0.28
                    });
                let has_merged_box = rows
                    .iter()
                    .any(|&(a, b)| (b.saturating_sub(a) as f32) > col_w as f32 * 1.45);
                if rows.len() != target_k || has_tiny_box || has_merged_box {
                    let clean_y_proj = build_filtered_column_y_proj(
                        &plate.ink_map,
                        w,
                        h,
                        (cx0, cx1),
                        (cy0, cy1),
                        target_k,
                        &y_proj,
                    );
                    rows = split_column_dp(&clean_y_proj, cy0, cy1, target_k, col_w);
                }
            }
            // 若总格数正确但出现「一高格 + 一矮尾格」并存，先将矮尾格并回相邻字（如「印」长竖尾），
            // 再把超高格按投影谷重新二分为两字（如「三+百」），避免只靠槽位惩罚在粘连处失效。
            if rows.len() == target_k && rows.len() >= 3 {
                let col_w = (cx1 - cx0).max(4);
                let mean_h =
                    rows.iter().map(|&(a, b)| b - a).sum::<usize>() as f32 / rows.len() as f32;
                let tiny_idx = rows
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, &(a, b))| b - a)
                    .map(|(i, &(a, b))| (i, b - a))
                    .filter(|&(_, h)| (h as f32) < mean_h * 0.34)
                    .map(|(i, _)| i);
                let tall_idx = rows
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, &(a, b))| b - a)
                    .map(|(i, &(a, b))| (i, b - a))
                    .filter(|&(_, h)| {
                        (h as f32) > col_w as f32 * 1.38 && (h as f32) > mean_h * 1.25
                    })
                    .map(|(i, _)| i);
                if let (Some(ti), Some(hi)) = (tiny_idx, tall_idx) {
                    if ti != hi {
                        let tiny = rows[ti];
                        if ti > 0 {
                            rows[ti - 1].1 = tiny.1;
                        } else if ti + 1 < rows.len() {
                            rows[ti + 1].0 = tiny.0;
                        }
                        rows.remove(ti);
                        let hi2 = if hi > ti { hi - 1 } else { hi };
                        if hi2 < rows.len() {
                            let (a, b) = rows[hi2];
                            let local_y_proj = build_filtered_column_y_proj(
                                &plate.ink_map,
                                w,
                                h,
                                (cx0, cx1),
                                (a, b),
                                2,
                                &y_proj,
                            );
                            let parts = split_column_dp(&local_y_proj, a, b, 2, col_w);
                            if parts.len() == 2
                                && parts[0].0 <= parts[0].1
                                && parts[1].0 <= parts[1].1
                            {
                                rows.splice(hi2..=hi2, parts);
                            }
                        }
                    }
                }
            }
            // 连通域感知切线微调：避免切穿独立笔画（如「石」起笔落入「白」、「三」底横落入「百」）
            if rows.len() > 1 {
                refine_vertical_cuts_by_cc(&plate.ink_map, w, h, (cx0, cx1), (cy0, cy1), &mut rows);
            }
            let num_rows = rows.len();
            for (ri, &(ry0, ry1)) in rows.iter().enumerate() {
                let mut lx0 = cx1;
                let mut lx1 = cx0;
                let mut ly0 = ry1;
                let mut ly1 = ry0;
                for y in ry0..ry1 {
                    let row = y * w;
                    for x in cx0..cx1 {
                        if plate.ink_map[row + x] > 0.10 {
                            lx0 = lx0.min(x);
                            lx1 = lx1.max(x + 1);
                            ly0 = ly0.min(y);
                            ly1 = ly1.max(y + 1);
                        }
                    }
                }
                if lx0 < lx1 && ly0 < ly1 {
                    if num_rows > 1 {
                        // 多字竖列裁切时严格限制 Y 向留白不越过相邻字切缝，彻底杜绝上下邻字残笔串入
                        let bw = lx1.saturating_sub(lx0).max(4);
                        let bh = ly1.saturating_sub(ly0).max(4);
                        let pad_x = (bw.max(bh) as f32 * 0.12).round() as usize;
                        let pad_y = (bh as f32 * 0.08).round() as usize;
                        let min_y_bound = if ri > 0 { rows[ri - 1].1 } else { 0 };
                        let max_y_bound = if ri + 1 < num_rows { rows[ri + 1].0 } else { h };
                        let rx0 = lx0.saturating_sub(pad_x);
                        let rx1 = (lx1 + pad_x).min(w);
                        let cy_lo = ly0.saturating_sub(pad_y).max(min_y_bound);
                        let cy_hi = (ly1 + pad_y).min(max_y_bound);
                        boxes.push(CharCropBox {
                            x: rx0 as u32,
                            y: cy_lo as u32,
                            w: rx1.saturating_sub(rx0).max(4) as u32,
                            h: cy_hi.saturating_sub(cy_lo).max(4) as u32,
                            col: ci,
                            row: ri,
                        });
                    } else {
                        boxes.push(pad_box(lx0, ly0, lx1, ly1, ci, ri));
                    }
                }
            }
        }
    }

    if boxes.is_empty() {
        boxes.push(pad_box(gx0, gy0, gx1, gy1, 0, 0));
    }
    boxes
}

/// 纵列紧连字动态规划切分器：在列投影 `y_proj` 上寻找 `k` 段接近字宽正方纵横比且切缝墨量最低的分割点。
pub(super) fn split_column_dp(
    y_proj: &[f32],
    y0: usize,
    y1: usize,
    k: usize,
    col_w: usize,
) -> Vec<(usize, usize)> {
    let span_h = y1.saturating_sub(y0);
    if k == 0 || span_h == 0 {
        return Vec::new();
    }
    if k == 1 || span_h < k * 4 {
        let mut out = Vec::with_capacity(k);
        for i in 0..k {
            let a = y0 + (span_h * i) / k;
            let b = y0 + (span_h * (i + 1)) / k;
            if b > a {
                out.push((a, b));
            }
        }
        return out;
    }

    let max_ink = y_proj[y0..y1]
        .iter()
        .copied()
        .fold(0.0f32, f32::max)
        .max(1.0);
    let ideal_h = (span_h as f32 / k as f32).max(col_w as f32 * 0.55);
    let min_h = ((span_h as f32 / k as f32) * 0.44).round().max(4.0) as usize;
    let max_h = ((span_h as f32 / k as f32) * 1.72)
        .round()
        .max(min_h as f32 + 2.0) as usize;

    // 预计算投影前缀和以 O(1) 获取候选字槽总墨量，用于惩罚“单竖尾/杂线占位”与“双字合并”
    let mut y_prefix = vec![0.0f32; span_h + 1];
    for idx in 0..span_h {
        y_prefix[idx + 1] = y_prefix[idx] + y_proj[y0 + idx];
    }
    let avg_slot_ink = (y_prefix[span_h] / k as f32).max(1e-3);

    // 预计算每个纵向位置的连续白谷宽度（字间宽空白缝优先于字内窄横画间隙，避免把「百」顶横切进「三」）
    let valley_thresh = max_ink * 0.03;
    let mut valley_w = vec![0usize; span_h + 1];
    let mut idx = 0usize;
    while idx < span_h {
        if y_proj[y0 + idx] <= valley_thresh {
            let start = idx;
            while idx < span_h && y_proj[y0 + idx] <= valley_thresh {
                idx += 1;
            }
            let len = idx - start;
            for v in valley_w.iter_mut().take(idx).skip(start) {
                *v = len;
            }
        } else {
            idx += 1;
        }
    }
    let max_valley_w = valley_w
        .iter()
        .enumerate()
        .filter(|&(pos, _)| pos >= min_h && pos + min_h <= span_h)
        .map(|(_, &w)| w)
        .max()
        .unwrap_or(0);

    // dp[c][y] = 将 [y0..y) 切成 c 个字框的最小代价
    let mut dp = vec![vec![f32::INFINITY; span_h + 1]; k + 1];
    let mut prev = vec![vec![0usize; span_h + 1]; k + 1];
    dp[0][0] = 0.0;

    for c in 1..=k {
        for cur in (c * min_h)..=span_h {
            let lo = cur.saturating_sub(max_h).max((c - 1) * min_h);
            let hi = cur.saturating_sub(min_h);
            if lo > hi {
                continue;
            }
            let cut_ink = if cur < span_h {
                // 3px 平滑切缝墨量
                let gy = y0 + cur;
                let s0 = gy.saturating_sub(1);
                let s1 = (gy + 2).min(y_proj.len());
                let mut sum = 0.0f32;
                let mut cnt = 0usize;
                for &v in &y_proj[s0..s1] {
                    sum += v;
                    cnt += 1;
                }
                (sum / cnt.max(1) as f32) / max_ink
            } else {
                0.0
            };
            let valley_bonus = if cur < span_h && max_valley_w > 0 && valley_w[cur] > 0 {
                (valley_w[cur] as f32 / max_valley_w as f32) * 0.95
            } else {
                0.0
            };
            for st in lo..=hi {
                let base = dp[c - 1][st];
                if !base.is_finite() {
                    continue;
                }
                let bh = (cur - st) as f32;
                let h_ratio = bh / ideal_h;
                let ratio_err = h_ratio - 1.0;
                let slot_ink = (y_prefix[cur] - y_prefix[st]).max(0.0);
                let ink_ratio = slot_ink / avg_slot_ink;
                // 极低墨量或过矮字槽惩罚（阻止「印」长竖尾、虾须细线或噪点独占一格）
                let tiny_ink_pen = if ink_ratio < 0.28 {
                    let d = (0.28 - ink_ratio) / 0.28;
                    d * d * 5.2
                } else {
                    0.0
                };
                let short_tail_pen = if h_ratio < 0.42 && ink_ratio < 0.35 {
                    let d = (0.42 - h_ratio) / 0.42;
                    d * d * 4.5
                } else {
                    0.0
                };
                // 超高字槽陡峭惩罚（强化相对中位字高约束，严防「三+百」「八+十」双字合并）
                let merge_height_pen = if h_ratio > 1.44 {
                    let d = h_ratio - 1.44;
                    d * d * 12.0
                } else {
                    0.0
                };
                let ink_slice_pen = if cut_ink > 0.08 {
                    (cut_ink - 0.08) * 3.0
                } else {
                    0.0
                };
                let cost = base + cut_ink * 3.20 + ink_slice_pen - valley_bonus
                    + ratio_err * ratio_err * 1.45
                    + tiny_ink_pen
                    + short_tail_pen
                    + merge_height_pen;
                if cost < dp[c][cur] {
                    dp[c][cur] = cost;
                    prev[c][cur] = st;
                }
            }
        }
    }

    if !dp[k][span_h].is_finite() {
        return (0..k)
            .map(|i| (y0 + (span_h * i) / k, y0 + (span_h * (i + 1)) / k))
            .collect();
    }
    let mut cuts = Vec::with_capacity(k);
    let mut cur = span_h;
    for c in (1..=k).rev() {
        let st = prev[c][cur];
        cuts.push((y0 + st, y0 + cur));
        cur = st;
    }
    cuts.reverse();
    cuts
}

/// 连通域感知竖列切线微调：若切线 `y_cut` 横穿非跨字长牵丝的普通笔画连通域，
/// 按该连通域在切线上/下方的墨量归属将切线移至笔画边缘，防止「石」起笔切入「白」或「三」底横切入「百」。
fn refine_vertical_cuts_by_cc(
    ink_map: &[f32],
    w: usize,
    h: usize,
    (cx0, cx1): (usize, usize),
    (cy0, cy1): (usize, usize),
    rows: &mut [(usize, usize)],
) {
    let bw = cx1.saturating_sub(cx0);
    let bh = cy1.saturating_sub(cy0);
    if rows.len() < 2 || bw < 4 || bh < 8 || w == 0 || h == 0 {
        return;
    }
    let avg_char_h = (bh as f32 / rows.len() as f32).max(8.0);
    let max_single_stroke_h = (avg_char_h * 0.78).max(6.0) as usize;
    let min_char_h = (avg_char_h * 0.30).max(6.0) as usize;

    struct StrokeCc {
        min_y: usize,
        max_y: usize,
        ys_and_ink: Vec<(usize, f32)>,
    }

    let n = bw * bh;
    let mut visited = vec![false; n];
    let mut queue = Vec::with_capacity(128);
    let mut ccs: Vec<StrokeCc> = Vec::new();
    for ly in 0..bh {
        let gy = cy0 + ly;
        for lx in 0..bw {
            let gx = cx0 + lx;
            let li = ly * bw + lx;
            if visited[li] || ink_map[gy * w + gx] <= 0.12 {
                continue;
            }
            visited[li] = true;
            queue.clear();
            queue.push((lx, ly));
            let mut head = 0usize;
            let mut min_y = gy;
            let mut max_y = gy;
            let mut ys_and_ink = Vec::new();
            while head < queue.len() {
                let (ux, uy) = queue[head];
                head += 1;
                let ggy = cy0 + uy;
                let ggx = cx0 + ux;
                let v = ink_map[ggy * w + ggx];
                min_y = min_y.min(ggy);
                max_y = max_y.max(ggy);
                ys_and_ink.push((ggy, v));
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = ux as isize + dx;
                        let ny = uy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < bw && (ny as usize) < bh {
                            let nux = nx as usize;
                            let nuy = ny as usize;
                            let nli = nuy * bw + nux;
                            if !visited[nli] && ink_map[(cy0 + nuy) * w + (cx0 + nux)] > 0.12 {
                                visited[nli] = true;
                                queue.push((nux, nuy));
                            }
                        }
                    }
                }
            }
            if ys_and_ink.len() >= 6 {
                ccs.push(StrokeCc {
                    min_y,
                    max_y,
                    ys_and_ink,
                });
            }
        }
    }

    for i in 0..(rows.len() - 1) {
        let y_cut = rows[i].1;
        let lo_bound = rows[i].0 + min_char_h;
        let hi_bound = rows[i + 1].1.saturating_sub(min_char_h);
        if lo_bound >= hi_bound {
            continue;
        }
        // 查找被 y_cut 横穿的独立笔画连通域（高度小于单字 78%，排除跨字长牵丝）
        let mut best_shift: Option<usize> = None;
        let mut best_mass = 0.0f32;
        for cc in &ccs {
            if cc.min_y < y_cut && cc.max_y >= y_cut {
                let span = cc.max_y.saturating_sub(cc.min_y) + 1;
                if span > max_single_stroke_h {
                    continue;
                }
                let mut above = 0.0f32;
                let mut below = 0.0f32;
                for &(gy, v) in &cc.ys_and_ink {
                    if gy < y_cut {
                        above += v;
                    } else {
                        below += v;
                    }
                }
                let tot = above + below;
                if tot > best_mass {
                    let cand = if above >= below * 1.15 {
                        (cc.max_y + 1).min(hi_bound)
                    } else {
                        cc.min_y.max(lo_bound)
                    };
                    if cand >= lo_bound && cand <= hi_bound {
                        best_mass = tot;
                        best_shift = Some(cand);
                    }
                }
            }
        }
        if let Some(new_cut) = best_shift {
            rows[i].1 = new_cut;
            rows[i + 1].0 = new_cut;
        }
    }
}

/// 过滤竖列中细长弱连通干扰线（如斜穿题款列的虾须/画景细线），避免其占据独立字槽引发后续字错位合并。
/// 仅滤除同时满足“平均线宽明显低于本列中位线宽、极低填充率、大长宽比/触边斜线且总墨量极小”的细弱连通域，
/// 不会误伤正常笔宽的「一」「三」「十」等单横字。
fn build_filtered_column_y_proj(
    ink_map: &[f32],
    w: usize,
    h: usize,
    (cx0, cx1): (usize, usize),
    (cy0, cy1): (usize, usize),
    target_k: usize,
    fallback_proj: &[f32],
) -> Vec<f32> {
    let bw = cx1.saturating_sub(cx0);
    let bh = cy1.saturating_sub(cy0);
    if bw < 6 || bh < 16 || target_k < 2 || w == 0 || h == 0 || ink_map.len() < w * h {
        return fallback_proj.to_vec();
    }
    struct ColCc {
        pixels: Vec<(usize, usize, f32)>,
        min_x: usize,
        max_x: usize,
        min_y: usize,
        max_y: usize,
        ink_sum: f32,
        mean_thickness: f32,
    }
    let n = bw * bh;
    let mut visited = vec![false; n];
    let mut queue = Vec::with_capacity(128);
    let mut ccs: Vec<ColCc> = Vec::new();
    let mut total_ink = 0.0f32;
    for ly in 0..bh {
        let gy = cy0 + ly;
        for lx in 0..bw {
            let gx = cx0 + lx;
            let li = ly * bw + lx;
            if visited[li] || ink_map[gy * w + gx] <= 0.12 {
                continue;
            }
            visited[li] = true;
            queue.clear();
            queue.push((lx, ly));
            let mut head = 0usize;
            let mut min_x = gx;
            let mut max_x = gx;
            let mut min_y = gy;
            let mut max_y = gy;
            let mut ink_sum = 0.0f32;
            let mut pixels = Vec::new();
            while head < queue.len() {
                let (ux, uy) = queue[head];
                head += 1;
                let ggx = cx0 + ux;
                let ggy = cy0 + uy;
                let v = ink_map[ggy * w + ggx];
                min_x = min_x.min(ggx);
                max_x = max_x.max(ggx);
                min_y = min_y.min(ggy);
                max_y = max_y.max(ggy);
                ink_sum += v;
                pixels.push((ggx, ggy, v));
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = ux as isize + dx;
                        let ny = uy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < bw && (ny as usize) < bh {
                            let nux = nx as usize;
                            let nuy = ny as usize;
                            let nli = nuy * bw + nux;
                            if !visited[nli] && ink_map[(cy0 + nuy) * w + (cx0 + nux)] > 0.12 {
                                visited[nli] = true;
                                queue.push((nux, nuy));
                            }
                        }
                    }
                }
            }
            let cw = (max_x - min_x + 1) as f32;
            let ch = (max_y - min_y + 1) as f32;
            let major = cw.hypot(ch).max(1.0);
            let mean_thickness = pixels.len() as f32 / major;
            total_ink += ink_sum;
            ccs.push(ColCc {
                pixels,
                min_x,
                max_x,
                min_y,
                max_y,
                ink_sum,
                mean_thickness,
            });
        }
    }
    if ccs.len() <= 2 || total_ink <= 1e-3 {
        return fallback_proj.to_vec();
    }
    let avg_char_ink = total_ink / target_k as f32;
    let mut thicks: Vec<f32> = ccs
        .iter()
        .filter(|c| c.pixels.len() >= 18)
        .map(|c| c.mean_thickness)
        .collect();
    if thicks.is_empty() {
        return fallback_proj.to_vec();
    }
    thicks.sort_by(|a, b| a.total_cmp(b));
    let median_thick = thicks[thicks.len() / 2].max(2.0);
    let col_mid_x = (cx0 + cx1) as f32 * 0.5;

    let mut clean_proj = fallback_proj.to_vec();
    let mut removed_any = false;
    for cc in &ccs {
        let cw = (cc.max_x - cc.min_x + 1) as f32;
        let ch = (cc.max_y - cc.min_y + 1) as f32;
        let area_box = (cw * ch).max(1.0);
        let fill = cc.pixels.len() as f32 / area_box;
        let touches_lr = cc.min_x <= cx0 + 1 || cc.max_x + 2 >= cx1;
        let cx_mid = (cc.min_x + cc.max_x) as f32 * 0.5;
        let off_axis = (cx_mid - col_mid_x).abs() > bw as f32 * 0.24;
        let is_diagonal_whisker = cw >= bw as f32 * 0.35
            && ch >= bw as f32 * 0.25
            && fill < 0.16
            && cc.mean_thickness < (median_thick * 0.45).max(2.4);
        let is_thin_edge_intruder = touches_lr
            && off_axis
            && cc.mean_thickness < (median_thick * 0.42).max(2.2)
            && fill < 0.24;
        if (is_diagonal_whisker || is_thin_edge_intruder) && cc.ink_sum < avg_char_ink * 0.28 {
            for &(_, gy, v) in &cc.pixels {
                if gy < clean_proj.len() {
                    clean_proj[gy] = (clean_proj[gy] - v).max(0.0);
                }
            }
            removed_any = true;
        }
    }
    if removed_any {
        clean_proj
    } else {
        fallback_proj.to_vec()
    }
}
