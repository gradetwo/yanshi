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
                    rows = split_column_dp(&y_proj, cy0, cy1, target_k, col_w);
                }
            }
            for (ri, &(ry0, ry1)) in rows.iter().enumerate() {
                let mut lx0 = cx1;
                let mut lx1 = cx0;
                for y in ry0..ry1 {
                    let row = y * w;
                    for x in cx0..cx1 {
                        if plate.ink_map[row + x] > 0.10 {
                            lx0 = lx0.min(x);
                            lx1 = lx1.max(x + 1);
                        }
                    }
                }
                if lx0 < lx1 {
                    boxes.push(pad_box(lx0, ry0, lx1, ry1, ci, ri));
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
    let ideal_h = (span_h as f32 / k as f32).max(col_w as f32 * 0.65);
    let min_h = ((span_h as f32 / k as f32) * 0.55).round().max(4.0) as usize;
    let max_h = ((span_h as f32 / k as f32) * 1.65)
        .round()
        .max(min_h as f32 + 2.0) as usize;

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
            for st in lo..=hi {
                let base = dp[c - 1][st];
                if !base.is_finite() {
                    continue;
                }
                let bh = (cur - st) as f32;
                let ratio_err = (bh - ideal_h) / ideal_h;
                let cost = base + cut_ink * 1.35 + ratio_err * ratio_err * 2.20;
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
