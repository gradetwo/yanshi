//! 碑帖预处理：局部光照归一化、朱砂印章剔除、碑拓自动反相、倾斜校正与保比例单字裁切。

use super::*;

/// 基于 2D 积分图的掩码局部背景均值估计（消除纸折暗带与不均匀光照，同时避免浓墨拉低局部纸白）。
pub(super) fn compute_local_background_luma(
    lumas: &[f32],
    bg_mask: &[u8],
    w: usize,
    h: usize,
    radius: usize,
    fallback_luma: f32,
) -> Vec<f32> {
    let stride = w + 1;
    let mut sum_val = vec![0.0f64; (h + 1) * stride];
    let mut sum_cnt = vec![0u32; (h + 1) * stride];
    for y in 0..h {
        let mut row_v = 0.0f64;
        let mut row_c = 0u32;
        let r_off = y * w;
        let p_cur = (y + 1) * stride;
        let p_prv = y * stride;
        for x in 0..w {
            if bg_mask[r_off + x] != 0 {
                row_v += f64::from(lumas[r_off + x]);
                row_c += 1;
            }
            sum_val[p_cur + x + 1] = sum_val[p_prv + x + 1] + row_v;
            sum_cnt[p_cur + x + 1] = sum_cnt[p_prv + x + 1] + row_c;
        }
    }

    let mut out = vec![fallback_luma; w * h];
    for y in 0..h {
        let y0 = y.saturating_sub(radius);
        let y1 = (y + radius + 1).min(h);
        let r0 = y0 * stride;
        let r1 = y1 * stride;
        let o_row = y * w;
        for x in 0..w {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius + 1).min(w);
            let cnt = sum_cnt[r1 + x1] + sum_cnt[r0 + x0] - sum_cnt[r1 + x0] - sum_cnt[r0 + x1];
            if cnt >= 12 {
                let sv = sum_val[r1 + x1] + sum_val[r0 + x0] - sum_val[r1 + x0] - sum_val[r0 + x1];
                let local_avg = (sv / f64::from(cnt)) as f32;
                out[o_row + x] = local_avg * 0.80 + fallback_luma * 0.20;
            }
        }
    }
    out
}

/// 阶段 1：纸底色估计 + 2D 积分图局部光照/纸折归一化 + 朱砂印章剔除 + 连续墨韵吸光度图提取。
pub fn preprocess_calligraphy_plate(rgba: &[u8], width: u32, height: u32) -> PreprocessedPlate {
    preprocess_calligraphy_plate_impl(rgba, width, height, false)
}

/// 按排版模式预处理：单字紧框裁切本身没有画景干扰，跳过触边画景剥离，避免把贴边的真实笔画误删。
pub fn preprocess_calligraphy_plate_for_layout(
    rgba: &[u8],
    width: u32,
    height: u32,
    layout_mode: &str,
) -> PreprocessedPlate {
    preprocess_calligraphy_plate_impl(rgba, width, height, layout_mode == "single_char")
}

fn preprocess_calligraphy_plate_impl(
    rgba: &[u8],
    width: u32,
    height: u32,
    single_char_mode: bool,
) -> PreprocessedPlate {
    let w = width as usize;
    let h = height as usize;
    let n = w * h;
    if n == 0 || rgba.len() < n * 4 {
        return PreprocessedPlate {
            width,
            height,
            paper_rgb: [244, 238, 224],
            is_rubbing_inverted: false,
            ink_map: Vec::new(),
            clean_rgba: Vec::new(),
            seal_pixels_removed: 0,
        };
    }

    // 抽样估计背景与前景亮度分布，自动区分「白底黑字墨迹本」与「黑底白字碑刻拓本」
    let stride = (n / 8192).max(1);
    let mut samples = Vec::with_capacity(n / stride + 1);
    for i in (0..n).step_by(stride) {
        let o = i * 4;
        samples.push([rgba[o], rgba[o + 1], rgba[o + 2]]);
    }
    // 以全图抽样中位色估计纸色红度，朱印必须显著红于纸底，避免暖褐古纸被整片当成印章剔除
    let mut cr: Vec<u8> = samples.iter().map(|s| s[0]).collect();
    let mut cg: Vec<u8> = samples.iter().map(|s| s[1]).collect();
    let mut cb: Vec<u8> = samples.iter().map(|s| s[2]).collect();
    cr.sort_unstable();
    cg.sort_unstable();
    cb.sort_unstable();
    let sample_median = |v: &[u8], fb: u8| -> u8 {
        if v.is_empty() {
            fb
        } else {
            v[(v.len() / 2).min(v.len() - 1)]
        }
    };
    let mr = sample_median(&cr, 200) as f32;
    let mg = sample_median(&cg, 180) as f32;
    let mb = sample_median(&cb, 150) as f32;
    let paper_red_ratio = (mr - mg.max(mb)) / (mr + 1.0);
    let seal_red_threshold = (paper_red_ratio + 0.12).max(0.38);
    let is_seal_red = |r: u8, g: u8, b: u8| -> bool {
        let rf = f32::from(r);
        let ratio = (rf - f32::from(g.max(b))) / (rf + 1.0);
        r > 90 && r > g.saturating_add(26) && r > b.saturating_add(38) && ratio > seal_red_threshold
    };
    let mut rs = Vec::with_capacity(samples.len());
    let mut gs = Vec::with_capacity(samples.len());
    let mut bs = Vec::with_capacity(samples.len());
    let mut lumas_sample = Vec::with_capacity(samples.len());
    for &[r, g, b] in &samples {
        if !is_seal_red(r, g, b) {
            rs.push(r);
            gs.push(g);
            bs.push(b);
            lumas_sample.push(0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32);
        }
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    lumas_sample.sort_by(|a, b| a.total_cmp(b));
    let pick_u8 = |v: &[u8], pct: usize, fb: u8| -> u8 {
        if v.is_empty() {
            fb
        } else {
            v[((v.len() * pct) / 100).min(v.len() - 1)]
        }
    };
    let pick_f32 = |v: &[f32], pct: usize, fb: f32| -> f32 {
        if v.is_empty() {
            fb
        } else {
            v[((v.len() * pct) / 100).min(v.len() - 1)]
        }
    };

    let luma_p04 = pick_f32(&lumas_sample, 4, 30.0);
    let luma_p50 = pick_f32(&lumas_sample, 50, 220.0);
    let luma_p99 = pick_f32(&lumas_sample, 99, 240.0);
    let bright_tail = (luma_p99 - luma_p50).max(0.0);
    let dark_tail = (luma_p50 - luma_p04).max(0.0);
    let is_rubbing_inverted =
        luma_p50 < 132.0 && bright_tail >= 24.0 && bright_tail > dark_tail * 1.05;

    let paper_rgb = if is_rubbing_inverted {
        [
            pick_u8(&rs, 50, 48),
            pick_u8(&gs, 50, 48),
            pick_u8(&bs, 50, 46),
        ]
    } else {
        [
            pick_u8(&rs, 85, 244).max(96),
            pick_u8(&gs, 85, 238).max(88),
            pick_u8(&bs, 85, 224).max(72),
        ]
    };
    let paper_luma =
        (0.299 * paper_rgb[0] as f32 + 0.587 * paper_rgb[1] as f32 + 0.114 * paper_rgb[2] as f32)
            .max(24.0);
    let rubbing_bg = pick_f32(&lumas_sample, 58, luma_p50);
    let rubbing_span = (luma_p99 - rubbing_bg).max(36.0);

    // 预扫描亮度与红印掩码，并构建局部背景光照场
    let mut luma_full = vec![paper_luma; n];
    let mut is_seal_mask = vec![0u8; n];
    let mut bg_mask = vec![0u8; n];
    let mut seal_pixels_removed = 0usize;

    for i in 0..n {
        let o = i * 4;
        let (r, g, b, a) = (rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]);
        let is_red_seal = is_seal_red(r, g, b);
        if is_red_seal || a < 16 {
            if is_red_seal {
                seal_pixels_removed += 1;
            }
            is_seal_mask[i] = 1;
            luma_full[i] = if is_rubbing_inverted {
                rubbing_bg
            } else {
                paper_luma
            };
        } else {
            let luma = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
            luma_full[i] = luma;
            if is_rubbing_inverted {
                if luma <= rubbing_bg + rubbing_span * 0.36 {
                    bg_mask[i] = 1;
                }
            } else if luma >= (paper_luma * 0.48).max(78.0) {
                bg_mask[i] = 1;
            }
        }
    }

    let bg_rad = (w.min(h) / 5).clamp(14, 44);
    let local_bg = if w >= 32 && h >= 32 {
        let coarse_bg = compute_local_background_luma(
            &luma_full,
            &bg_mask,
            w,
            h,
            bg_rad,
            if is_rubbing_inverted {
                rubbing_bg
            } else {
                paper_luma
            },
        );
        if is_rubbing_inverted {
            coarse_bg
        } else {
            // 二阶段平滑阴影/书缝折痕精校：把低梯度暗角与竖向折痕纳入细半径背景场，避免误判为墨列
            let mut bg_mask_fine = vec![0u8; n];
            let min_shadow_luma = (paper_luma * 0.42).max(70.0);
            for y in 0..h {
                let ym = y.saturating_sub(1);
                let yp = (y + 1).min(h - 1);
                let row = y * w;
                for x in 0..w {
                    let idx = row + x;
                    if is_seal_mask[idx] != 0 {
                        continue;
                    }
                    let luma = luma_full[idx];
                    let cbg = coarse_bg[idx].max(24.0);
                    let coarse_drop = (cbg - luma) / cbg;
                    if coarse_drop < 0.08 {
                        bg_mask_fine[idx] = 1;
                    } else if coarse_drop < 0.36 && luma >= min_shadow_luma {
                        let xm = x.saturating_sub(1);
                        let xp = (x + 1).min(w - 1);
                        let gx = (luma_full[row + xp] - luma_full[row + xm]).abs() * 0.5;
                        let gy = (luma_full[yp * w + x] - luma_full[ym * w + x]).abs() * 0.5;
                        if gx.max(gy) < 14.0 {
                            bg_mask_fine[idx] = 1;
                        }
                    }
                }
            }
            let bg_rad_fine = (bg_rad / 3).clamp(8, 12);
            compute_local_background_luma(&luma_full, &bg_mask_fine, w, h, bg_rad_fine, paper_luma)
        }
    } else {
        vec![
            if is_rubbing_inverted {
                rubbing_bg
            } else {
                paper_luma
            };
            n
        ]
    };

    // 自适应纸面噪声/暗角基底估计：抽样背景像素相对 local_bg 的正向亮度跌落，
    // 洁净白纸时 bg_noise_p98 ≈ 0（保持 0.058 灵敏度）；泛黄噪点/暗角古纸时自动抬高去雾门槛（≤0.20），
    // 防止暗角灰雾渗入 target_ink 拉低软 IoU 与墨色浓度估计。
    let adaptive_floor = if is_rubbing_inverted {
        0.16f32
    } else {
        let base_floor = if paper_luma < 165.0 {
            0.115f32
        } else {
            0.058f32
        };
        let mut bg_drops = Vec::with_capacity(n / stride + 1);
        let mut max_fg_drop = 0.0f32;
        for i in (0..n).step_by(stride) {
            if is_seal_mask[i] != 0 {
                continue;
            }
            let lbg = local_bg[i].max(24.0);
            let d = ((lbg - luma_full[i]) / lbg).clamp(0.0, 1.0);
            if d > max_fg_drop {
                max_fg_drop = d;
            }
            if d < 0.24 {
                bg_drops.push(d);
            }
        }
        if bg_drops.len() >= 64 && max_fg_drop >= 0.42 {
            bg_drops.sort_by(|a, b| a.total_cmp(b));
            let p98 = bg_drops[(bg_drops.len() * 98) / 100];
            base_floor.max((p98 * 1.25).clamp(base_floor, 0.20))
        } else {
            base_floor
        }
    };

    let mut ink_map = vec![0.0f32; n];
    let mut clean_rgba = vec![0u8; n * 4];
    for i in 0..n {
        let o = i * 4;
        if is_seal_mask[i] != 0 {
            ink_map[i] = 0.0;
            clean_rgba[o] = 242;
            clean_rgba[o + 1] = 237;
            clean_rgba[o + 2] = 225;
            clean_rgba[o + 3] = 255;
        } else {
            let luma = luma_full[i];
            let lbg = local_bg[i];
            let abs_v = if is_rubbing_inverted {
                let raw = ((luma - lbg) / rubbing_span).clamp(0.0, 1.0);
                if raw < 0.16 {
                    0.0
                } else {
                    ((raw - 0.16) / 0.84).clamp(0.0, 1.0)
                }
            } else {
                let denom = lbg.max(24.0);
                let raw_abs = ((lbg - luma) / denom).clamp(0.0, 1.0);
                let floor = adaptive_floor;
                if raw_abs < floor {
                    0.0
                } else {
                    ((raw_abs - floor) / (1.0 - floor)).clamp(0.0, 1.0)
                }
            };
            ink_map[i] = abs_v;
            let gray = ((1.0 - abs_v) * 242.0).clamp(0.0, 255.0) as u8;
            clean_rgba[o] = gray;
            clean_rgba[o + 1] = gray;
            clean_rgba[o + 2] = gray;
            clean_rgba[o + 3] = 255;
        }
    }

    // [P1-3] 极淡古墨 / 银灰枯笔自适应对比度拉伸与阶梯降阈重试：
    // 当前景检出占比 < 1.5% 时，阶梯下探 ΔL 阈值并做局部对比度拉伸，防止退化为无约束纯骨架先验
    if !is_rubbing_inverted && w >= 24 && h >= 24 {
        let fg_cnt = ink_map.iter().filter(|&&v| v > 0.12).count();
        if (fg_cnt as f32) / (n as f32) < 0.015 {
            let mut raw_drops = vec![0.0f32; n];
            let mut pos_drops: Vec<f32> = Vec::new();
            for i in 0..n {
                if is_seal_mask[i] != 0 {
                    continue;
                }
                let denom = local_bg[i].max(24.0);
                let d = ((local_bg[i] - luma_full[i]) / denom).clamp(0.0, 1.0);
                raw_drops[i] = d;
                if d > 0.018 {
                    pos_drops.push(d);
                }
            }
            if pos_drops.len() >= 24 {
                pos_drops.sort_by(|a, b| a.total_cmp(b));
                let p98 = pos_drops[(pos_drops.len() * 98) / 100];
                if p98 >= 0.045 {
                    for &try_floor in &[0.042f32, 0.030, 0.020] {
                        let span = (p98 - try_floor).max(0.035);
                        let mut trial = vec![0.0f32; n];
                        let mut trial_fg = 0usize;
                        for i in 0..n {
                            let d = raw_drops[i];
                            if d > try_floor {
                                let stretched = (((d - try_floor) / span).clamp(0.0, 1.0)) * 0.86;
                                trial[i] = stretched;
                                if stretched > 0.12 {
                                    trial_fg += 1;
                                }
                            }
                        }
                        // 3x3 孤立噪点抑制，避免降阈放大纸纹噪点
                        let mut cleaned = trial.clone();
                        for y in 1..(h - 1) {
                            let row = y * w;
                            for x in 1..(w - 1) {
                                let idx = row + x;
                                if trial[idx] > 0.0 {
                                    let mut nb = 0u32;
                                    for dy in -1isize..=1 {
                                        for dx in -1isize..=1 {
                                            if dx == 0 && dy == 0 {
                                                continue;
                                            }
                                            let ni = ((y as isize + dy) as usize) * w
                                                + (x as isize + dx) as usize;
                                            if trial[ni] > 0.10 {
                                                nb += 1;
                                            }
                                        }
                                    }
                                    if nb < 2 {
                                        cleaned[idx] = 0.0;
                                    }
                                }
                            }
                        }
                        let cleaned_fg = cleaned.iter().filter(|&&v| v > 0.12).count();
                        let ratio = cleaned_fg as f32 / n as f32;
                        if (0.014..=0.38).contains(&ratio) || trial_fg > fg_cnt * 2 {
                            ink_map = cleaned;
                            for (i, &ink_v) in ink_map.iter().enumerate().take(n) {
                                let o = i * 4;
                                let gray = ((1.0 - ink_v) * 242.0).clamp(0.0, 255.0) as u8;
                                clean_rgba[o] = gray;
                                clean_rgba[o + 1] = gray;
                                clean_rgba[o + 2] = gray;
                                clean_rgba[o + 3] = 255;
                            }
                            if ratio >= 0.018 {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    // [P1-1 / Gap 4] 边缘画景干扰自动剥离（剔除裁剪框擦边带入的虾钳/马鬃/竹叶/石边等非文字大连通域）。
    // 单字模式仅在「墨迹紧框同时贴住 >=2 条画幅边」时跳过：此时贴边连通域就是字的顶横/底横/长撇；
    // 若只贴一条边且内部另有字芯，则仍剥离游离入侵残笔（如裁剪带入的邻字顶笔）。
    let skip_for_tight_single = if single_char_mode {
        let hit = |v: f32| v > 0.14;
        let top = (0..w).any(|x| hit(ink_map[x]));
        let bottom = (0..w).any(|x| hit(ink_map[(h - 1) * w + x]));
        let left = (0..h).any(|y| hit(ink_map[y * w]));
        let right = (0..h).any(|y| hit(ink_map[y * w + w - 1]));
        usize::from(top) + usize::from(bottom) + usize::from(left) + usize::from(right) >= 2
    } else {
        false
    };
    if !skip_for_tight_single {
        strip_edge_painting_intruders(&mut ink_map, &mut clean_rgba, w, h);
    }

    // 碑刻拓本去孤立石花噪点（3x3 邻域内有效墨点 < 2 的孤立白点清零）
    if is_rubbing_inverted && w >= 3 && h >= 3 {
        let orig = ink_map.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let idx = y * w + x;
                if orig[idx] > 0.0 {
                    let mut nbr = 0u32;
                    for dy in -1isize..=1 {
                        for dx in -1isize..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let ni = ((y as isize + dy) as usize) * w + (x as isize + dx) as usize;
                            if orig[ni] > 0.14 {
                                nbr += 1;
                            }
                        }
                    }
                    if nbr < 3 {
                        ink_map[idx] = 0.0;
                        let o = idx * 4;
                        clean_rgba[o] = 242;
                        clean_rgba[o + 1] = 237;
                        clean_rgba[o + 2] = 225;
                    }
                }
            }
        }
    }

    deskew_plate_if_needed(&mut ink_map, &mut clean_rgba, w, h);

    PreprocessedPlate {
        width,
        height,
        paper_rgb,
        is_rubbing_inverted,
        ink_map,
        clean_rgba,
        seal_pixels_removed,
    }
}

/// 边缘画景干扰自动剥离（与朱砂印章剔除平级）：
/// 对触碰图像四边（距边 <= 2px）的墨迹连通域做面积占比、长细比与主轴离群度联合判定，
/// 将擦边带入的虾钳、马鬃、枝条或石边掩膜清零，防止其误占字格或触发稠密大块 O(N*Area) 性能悬崖。
pub(super) fn strip_edge_painting_intruders(
    ink_map: &mut [f32],
    clean_rgba: &mut [u8],
    w: usize,
    h: usize,
) {
    let n = w * h;
    if w < 48 || h < 48 || ink_map.len() < n || clean_rgba.len() < n * 4 {
        return;
    }
    let mut visited = vec![0u8; n];
    struct CcInfo {
        pixels: Vec<usize>,
        min_x: usize,
        max_x: usize,
        min_y: usize,
        max_y: usize,
        touches_border: bool,
    }
    let mut comps: Vec<CcInfo> = Vec::new();
    let mut total_ink_px = 0usize;
    let mut queue: Vec<usize> = Vec::with_capacity(256);

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let idx = row + x;
            if visited[idx] != 0 || ink_map[idx] <= 0.14 {
                continue;
            }
            visited[idx] = 1;
            queue.clear();
            queue.push(idx);
            let mut pixels = Vec::with_capacity(64);
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (x, x, y, y);
            let mut touches_border = x <= 2 || x + 3 >= w || y <= 2 || y + 3 >= h;
            let mut head = 0usize;
            while head < queue.len() {
                let cur = queue[head];
                head += 1;
                pixels.push(cur);
                let cx = cur % w;
                let cy = cur / w;
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);
                if cx <= 2 || cx + 3 >= w || cy <= 2 || cy + 3 >= h {
                    touches_border = true;
                }
                let y0 = cy.saturating_sub(1);
                let y1 = (cy + 1).min(h - 1);
                let x0 = cx.saturating_sub(1);
                let x1 = (cx + 1).min(w - 1);
                for ny in y0..=y1 {
                    let nrow = ny * w;
                    for nx in x0..=x1 {
                        let ni = nrow + nx;
                        if visited[ni] == 0 && ink_map[ni] > 0.14 {
                            visited[ni] = 1;
                            queue.push(ni);
                        }
                    }
                }
            }
            total_ink_px += pixels.len();
            comps.push(CcInfo {
                pixels,
                min_x,
                max_x,
                min_y,
                max_y,
                touches_border,
            });
        }
    }
    if comps.len() < 2 || total_ink_px < 40 {
        return;
    }

    // 仅在存在足够内部文字笔画时，才剔除触边异常画景，防止单字紧贴裁剪框被误删
    let interior_px: usize = comps
        .iter()
        .filter(|c| !c.touches_border)
        .map(|c| c.pixels.len())
        .sum();
    if interior_px < 36 {
        return;
    }
    let mut int_min_x = w;
    let mut int_max_x = 0usize;
    let mut int_min_y = h;
    let mut int_max_y = 0usize;
    for c in comps
        .iter()
        .filter(|c| !c.touches_border && c.pixels.len() >= 8)
    {
        int_min_x = int_min_x.min(c.min_x);
        int_max_x = int_max_x.max(c.max_x);
        int_min_y = int_min_y.min(c.min_y);
        int_max_y = int_max_y.max(c.max_y);
    }

    for c in &comps {
        if !c.touches_border {
            continue;
        }
        let bw = (c.max_x - c.min_x + 1) as f32;
        let bh = (c.max_y - c.min_y + 1) as f32;
        let bbox_area = bw * bh;
        let aspect = (bw / bh.max(1.0)).max(bh / bw.max(1.0));
        let area_ratio = c.pixels.len() as f32 / total_ink_px as f32;
        let fill = c.pixels.len() as f32 / bbox_area.max(1.0);

        // 1) 大块稠密画景（如马鬃/浓墨石角）：触边且占整图面积 > 12% 与墨量 > 18%
        let is_massive_blob = bbox_area > (n as f32) * 0.12 && area_ratio > 0.18 && fill > 0.32;
        // 2) 细长擦边画景（如虾钳/竹枝/枯藤）：触边、极高长细比且偏离内部文字主体带
        let outside_x =
            int_max_x > int_min_x && (c.max_x + 4 < int_min_x || c.min_x > int_max_x + 4);
        let outside_y =
            int_max_y > int_min_y && (c.max_y + 4 < int_min_y || c.min_y > int_max_y + 4);
        // 保护首末字外缘落于主体列带内的短横/点画（如齐白石题款首字「三」上方两横）
        let overlaps_x_band =
            int_max_x > int_min_x && c.max_x + 4 >= int_min_x && c.min_x <= int_max_x + 4;
        let overlaps_y_band =
            int_max_y > int_min_y && c.max_y + 4 >= int_min_y && c.min_y <= int_max_y + 4;
        let likely_char_cap_stroke = ((outside_y && overlaps_x_band)
            || (outside_x && overlaps_y_band))
            && bw <= (int_max_x.saturating_sub(int_min_x) as f32).max(24.0) * 1.15
            && area_ratio < 0.09
            && aspect < 6.5;
        let is_margin_intruder =
            (outside_x || outside_y) && c.pixels.len() >= 18 && !likely_char_cap_stroke;
        let is_long_edge_tendril =
            aspect > 3.8 && bw.max(bh) > (w.min(h) as f32) * 0.34 && area_ratio > 0.04;

        if is_massive_blob || is_margin_intruder || is_long_edge_tendril {
            for &px in &c.pixels {
                ink_map[px] = 0.0;
                let o = px * 4;
                clean_rgba[o] = 242;
                clean_rgba[o + 1] = 237;
                clean_rgba[o + 2] = 225;
                clean_rgba[o + 3] = 255;
            }
        }
    }

    // 3) 碑刻边缘游离细碎划痕净化（借鉴 Mogu v22：墨量占比 < 4.5% 且远离内部文字主体带中心）
    if int_max_x > int_min_x && int_max_y > int_min_y {
        let core_cx = 0.5 * (int_min_x + int_max_x) as f32;
        let core_cy = 0.5 * (int_min_y + int_max_y) as f32;
        let far_thresh = (w.min(h) as f32 * 0.36).max(28.0);
        for c in &comps {
            if c.touches_border || c.pixels.len() > 28 {
                continue;
            }
            let area_ratio = c.pixels.len() as f32 / total_ink_px as f32;
            if area_ratio >= 0.045 {
                continue;
            }
            let ccx = 0.5 * (c.min_x + c.max_x) as f32;
            let ccy = 0.5 * (c.min_y + c.max_y) as f32;
            let dist = (ccx - core_cx).hypot(ccy - core_cy);
            let outside_x = c.max_x + 6 < int_min_x || c.min_x > int_max_x + 6;
            let outside_y = c.max_y + 6 < int_min_y || c.min_y > int_max_y + 6;
            if (outside_x || outside_y) && dist > far_thresh {
                for &px in &c.pixels {
                    ink_map[px] = 0.0;
                    let o = px * 4;
                    clean_rgba[o] = 242;
                    clean_rgba[o + 1] = 237;
                    clean_rgba[o + 2] = 225;
                    clean_rgba[o + 3] = 255;
                }
            }
        }
    }
}

/// 投影方差法自动纠偏：当整页翻拍/扫描存在明显倾斜（≥2.2° 且纠偏后行列投影能量提升 ≥18%）时，
/// 对 `ink_map` 与 `clean_rgba` 执行双线性旋正，避免长卷多列因倾斜在 X 投影上互相叠合。
pub(super) fn deskew_plate_if_needed(
    ink_map: &mut [f32],
    clean_rgba: &mut [u8],
    w: usize,
    h: usize,
) {
    if w < 120 || h < 120 || ink_map.len() < w * h || clean_rgba.len() < w * h * 4 {
        return;
    }
    let step = (w.max(h) / 160).max(1);
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    let mut pts: Vec<(f32, f32, f32)> = Vec::with_capacity(2048);
    let mut min_x = w;
    let mut max_x = 0usize;
    let mut min_y = h;
    let mut max_y = 0usize;
    for y in (0..h).step_by(step) {
        let row = y * w;
        for x in (0..w).step_by(step) {
            let v = ink_map[row + x];
            if v > 0.14 {
                pts.push((x as f32 - cx, y as f32 - cy, v));
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if pts.len() < 120 || max_x.saturating_sub(min_x).max(max_y.saturating_sub(min_y)) < 96 {
        return;
    }

    let diag = ((w * w + h * h) as f32).sqrt();
    let bin_w = (diag / 180.0).max(2.0);
    let n_bins = ((diag / bin_w).ceil() as usize + 4).max(16);
    let half_bins = (n_bins / 2) as f32;
    let mut hist_u = vec![0.0f32; n_bins];
    let mut hist_v = vec![0.0f32; n_bins];

    let mut score_angle = |deg: f32| -> f32 {
        hist_u.fill(0.0);
        hist_v.fill(0.0);
        let rad = deg.to_radians();
        let c = rad.cos();
        let s = rad.sin();
        let inv_bw = 1.0 / bin_w;
        for &(dx, dy, v) in &pts {
            let u = dx * c - dy * s;
            let vv = dx * s + dy * c;
            let bu = (u * inv_bw + half_bins).round() as isize;
            let bv = (vv * inv_bw + half_bins).round() as isize;
            if bu >= 0 && (bu as usize) < n_bins {
                hist_u[bu as usize] += v;
            }
            if bv >= 0 && (bv as usize) < n_bins {
                hist_v[bv as usize] += v;
            }
        }
        let eu: f32 = hist_u.iter().map(|&x| x * x).sum();
        let ev: f32 = hist_v.iter().map(|&x| x * x).sum();
        eu + ev
    };

    let score_0 = score_angle(0.0).max(1e-6);
    let mut best_deg = 0.0f32;
    let mut best_score = score_0;
    for k in -14..=14 {
        let deg = k as f32;
        let sc = score_angle(deg);
        if sc > best_score {
            best_score = sc;
            best_deg = deg;
        }
    }
    let coarse_deg = best_deg;
    for k in -4..=4 {
        let deg = coarse_deg + k as f32 * 0.25;
        let sc = score_angle(deg);
        if sc > best_score {
            best_score = sc;
            best_deg = deg;
        }
    }

    if best_deg.abs() < 2.2 || best_score <= score_0 * 1.18 {
        return;
    }

    let rad = best_deg.to_radians();
    let c = rad.cos();
    let s = rad.sin();
    let src_ink = ink_map.to_vec();
    let src_rgba = clean_rgba.to_vec();
    for y in 0..h {
        let ov = y as f32 - cy;
        let row = y * w;
        for x in 0..w {
            let ou = x as f32 - cx;
            let sx = ou * c + ov * s + cx;
            let sy = -ou * s + ov * c + cy;
            let idx = row + x;
            let o = idx * 4;
            if sx < 0.0 || sy < 0.0 || sx >= (w - 1) as f32 || sy >= (h - 1) as f32 {
                ink_map[idx] = 0.0;
                clean_rgba[o] = 242;
                clean_rgba[o + 1] = 237;
                clean_rgba[o + 2] = 225;
                clean_rgba[o + 3] = 255;
            } else {
                let x0 = sx.floor() as usize;
                let y0 = sy.floor() as usize;
                let fx = sx - x0 as f32;
                let fy = sy - y0 as f32;
                let i00 = y0 * w + x0;
                let i10 = i00 + 1;
                let i01 = i00 + w;
                let i11 = i01 + 1;
                let v = (src_ink[i00] * (1.0 - fx) + src_ink[i10] * fx) * (1.0 - fy)
                    + (src_ink[i01] * (1.0 - fx) + src_ink[i11] * fx) * fy;
                ink_map[idx] = v.clamp(0.0, 1.0);
                for ch in 0..3 {
                    let c00 = src_rgba[i00 * 4 + ch] as f32;
                    let c10 = src_rgba[i10 * 4 + ch] as f32;
                    let c01 = src_rgba[i01 * 4 + ch] as f32;
                    let c11 = src_rgba[i11 * 4 + ch] as f32;
                    let cv = (c00 * (1.0 - fx) + c10 * fx) * (1.0 - fy)
                        + (c01 * (1.0 - fx) + c11 * fx) * fy;
                    clean_rgba[o + ch] = cv.round().clamp(0.0, 255.0) as u8;
                }
                clean_rgba[o + 3] = 255;
            }
        }
    }
}

/// 单字级连通域去噪：移除字框边界入侵的邻字残笔、碑拓孤立石花碎斑及极微小噪点（保留正常点画）。
pub(super) fn denoise_char_ink(ink: &mut [f32], rgba: &mut [u8], size: usize, is_rubbing: bool) {
    let n = size * size;
    if size < 16 || ink.len() < n {
        return;
    }
    let min_inner_area = if is_rubbing {
        ((n as f32) * 0.0014).round().clamp(10.0, 28.0) as usize
    } else {
        ((n as f32) * 0.00055).round().clamp(5.0, 14.0) as usize
    };
    let max_border_noise_area = if is_rubbing {
        ((n as f32) * 0.0055).round().clamp(24.0, 96.0) as usize
    } else {
        ((n as f32) * 0.0032).round().clamp(16.0, 56.0) as usize
    };
    let margin = (size / 18).clamp(3, 8);
    let core_lo = (size as f32 * 0.16) as usize;
    let core_hi = (size as f32 * 0.84) as usize;

    let mut visited = vec![false; n];
    let mut queue = Vec::with_capacity(256);
    let mut comp = Vec::with_capacity(256);

    for sy in 0..size {
        for sx in 0..size {
            let sidx = sy * size + sx;
            if visited[sidx] || ink[sidx] <= 0.12 {
                continue;
            }
            visited[sidx] = true;
            queue.clear();
            comp.clear();
            queue.push((sx, sy));
            let mut touches_margin = false;
            let mut touches_outer_rim = false;
            let mut enters_core = false;
            let mut head = 0usize;
            while head < queue.len() {
                let (cx, cy) = queue[head];
                head += 1;
                comp.push(cy * size + cx);
                if cx < margin || cx + margin >= size || cy < margin || cy + margin >= size {
                    touches_margin = true;
                }
                if cx <= 2 || cx + 3 >= size || cy <= 2 || cy + 3 >= size {
                    touches_outer_rim = true;
                }
                if cx >= core_lo && cx <= core_hi && cy >= core_lo && cy <= core_hi {
                    enters_core = true;
                }
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < size && (ny as usize) < size {
                            let ux = nx as usize;
                            let uy = ny as usize;
                            let nidx = uy * size + ux;
                            if !visited[nidx] && ink[nidx] > 0.12 {
                                visited[nidx] = true;
                                queue.push((ux, uy));
                            }
                        }
                    }
                }
            }
            // 紧贴最外框且完全未进入字芯核心区的连通块，基本为上下邻字伸入的残笔或边角石花，直接清除
            let border_intruder = touches_outer_rim && !enters_core && comp.len() < n / 12;
            let drop_it = border_intruder
                || comp.len() < min_inner_area
                || (touches_margin && comp.len() < max_border_noise_area);
            if drop_it {
                for &idx in &comp {
                    ink[idx] = 0.0;
                    let o = idx * 4;
                    if o + 3 < rgba.len() {
                        rgba[o] = 244;
                        rgba[o + 1] = 244;
                        rgba[o + 2] = 244;
                    }
                }
            }
        }
    }
}

/// 将原图裁切框**等比保形**双线性缩放到居中工作画布（`work_size × work_size`），
/// 四周留白以该裁切框的局部纸白均值填充，返回连续墨韵图、干净 RGBA 与精确 `SourceToWorkAffine`。
pub fn crop_and_resample_ink_aspect_preserving(
    plate: &PreprocessedPlate,
    crop: CharCropBox,
    work_size: u32,
) -> (Vec<f32>, Vec<u8>, SourceToWorkAffine) {
    let ws = work_size.max(1) as usize;
    let pw = plate.width.max(1) as usize;
    let ph = plate.height.max(1) as usize;

    // 估计裁切框边缘局部纸白均值（ink 域下的最小底噪）并检测是否为贴墨紧框裁切
    let cx0 = (crop.x as usize).min(pw - 1);
    let cy0 = (crop.y as usize).min(ph - 1);
    let cx1 = (crop.x as usize + crop.w.max(1) as usize).min(pw);
    let cy1 = (crop.y as usize + crop.h.max(1) as usize).min(ph);
    let mut top_ink_hit = false;
    let mut bot_ink_hit = false;
    let mut left_ink_hit = false;
    let mut right_ink_hit = false;
    let mut top_hits = 0usize;
    let mut bot_hits = 0usize;
    let mut left_hits = 0usize;
    let mut right_hits = 0usize;
    let rim = 2usize;
    for bx in cx0..cx1 {
        let mut top_one = false;
        let mut bot_one = false;
        for d in 0..rim {
            if cy0 + d < cy1 && plate.ink_map[(cy0 + d) * pw + bx] > 0.25 {
                top_one = true;
            }
            if cy1 > d && cy1 - 1 - d >= cy0 && plate.ink_map[(cy1 - 1 - d) * pw + bx] > 0.25 {
                bot_one = true;
            }
        }
        if top_one {
            top_ink_hit = true;
            top_hits += 1;
        }
        if bot_one {
            bot_ink_hit = true;
            bot_hits += 1;
        }
    }
    for by in cy0..cy1 {
        let mut left_one = false;
        let mut right_one = false;
        for d in 0..rim {
            if cx0 + d < cx1 && plate.ink_map[by * pw + (cx0 + d)] > 0.25 {
                left_one = true;
            }
            if cx1 > d && cx1 - 1 - d >= cx0 && plate.ink_map[by * pw + (cx1 - 1 - d)] > 0.25 {
                right_one = true;
            }
        }
        if left_one {
            left_ink_hit = true;
            left_hits += 1;
        }
        if right_one {
            right_ink_hit = true;
            right_hits += 1;
        }
    }
    // 对边同时触墨，或单边触墨覆盖该边 >=22%（真实贴边横/竖主笔）时补足 8% 安全留白；
    // 避免把仅贴边的一小块游离邻字残笔误当成整字紧框而缩小主字。
    let span_x = (cx1.saturating_sub(cx0)).max(1) as f32;
    let span_y = (cy1.saturating_sub(cy0)).max(1) as f32;
    let strong_single_edge = (top_hits as f32 / span_x) >= 0.22
        || (bot_hits as f32 / span_x) >= 0.22
        || (left_hits as f32 / span_y) >= 0.22
        || (right_hits as f32 / span_y) >= 0.22;
    let is_tight_crop =
        (top_ink_hit && bot_ink_hit) || (left_ink_hit && right_ink_hit) || strong_single_edge;
    let affine = if is_tight_crop {
        SourceToWorkAffine::from_crop_with_margin(crop, work_size.max(1), 0.08)
    } else {
        SourceToWorkAffine::from_crop(crop, work_size.max(1))
    };
    let mut border_sum = 0.0f32;
    let mut border_cnt = 0usize;
    for bx in cx0..cx1 {
        let top_v = plate.ink_map[cy0 * pw + bx];
        let bot_v = plate.ink_map[(cy1.saturating_sub(1)) * pw + bx];
        if top_v < 0.20 {
            border_sum += top_v;
            border_cnt += 1;
        }
        if bot_v < 0.20 {
            border_sum += bot_v;
            border_cnt += 1;
        }
    }
    for by in cy0..cy1 {
        let l_v = plate.ink_map[by * pw + cx0];
        let r_v = plate.ink_map[by * pw + cx1.saturating_sub(1)];
        if l_v < 0.20 {
            border_sum += l_v;
            border_cnt += 1;
        }
        if r_v < 0.20 {
            border_sum += r_v;
            border_cnt += 1;
        }
    }
    let pad_ink = if border_cnt > 0 {
        (border_sum / border_cnt as f32).clamp(0.0, 0.06)
    } else {
        0.0
    };
    let pad_gray = ((1.0 - pad_ink) * 244.0).clamp(0.0, 255.0) as u8;

    let mut ink = vec![pad_ink; ws * ws];
    let mut rgba = vec![255u8; ws * ws * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = pad_gray;
        px[1] = pad_gray;
        px[2] = pad_gray;
        px[3] = 255;
    }

    let inv_scale = 1.0 / affine.scale.max(1e-6);
    let wy_start = (libm::floorf(affine.pad_y) as isize).clamp(0, ws as isize) as usize;
    let wy_end =
        (libm::ceilf(affine.pad_y + affine.scaled_h) as isize).clamp(0, ws as isize) as usize;
    let wx_start = (libm::floorf(affine.pad_x) as isize).clamp(0, ws as isize) as usize;
    let wx_end =
        (libm::ceilf(affine.pad_x + affine.scaled_w) as isize).clamp(0, ws as isize) as usize;

    for wy in wy_start..wy_end {
        let local_y = (wy as f32 + 0.5 - affine.pad_y) * inv_scale;
        if local_y < 0.0 || local_y > affine.crop_h {
            continue;
        }
        let sy = affine.crop_y + local_y - 0.5;
        let y0 = (libm::floorf(sy) as isize).clamp(0, ph as isize - 1) as usize;
        let y1 = (y0 + 1).min(ph - 1);
        let fy = (sy - y0 as f32).clamp(0.0, 1.0);
        let row0 = y0 * pw;
        let row1 = y1 * pw;
        let dst_row = wy * ws;
        for wx in wx_start..wx_end {
            let local_x = (wx as f32 + 0.5 - affine.pad_x) * inv_scale;
            if local_x < 0.0 || local_x > affine.crop_w {
                continue;
            }
            let sx = affine.crop_x + local_x - 0.5;
            let x0 = (libm::floorf(sx) as isize).clamp(0, pw as isize - 1) as usize;
            let x1 = (x0 + 1).min(pw - 1);
            let fx = (sx - x0 as f32).clamp(0.0, 1.0);
            let v00 = plate.ink_map[row0 + x0];
            let v10 = plate.ink_map[row0 + x1];
            let v01 = plate.ink_map[row1 + x0];
            let v11 = plate.ink_map[row1 + x1];
            let v = (v00 * (1.0 - fx) + v10 * fx) * (1.0 - fy) + (v01 * (1.0 - fx) + v11 * fx) * fy;
            let idx = dst_row + wx;
            ink[idx] = v;
            let g = ((1.0 - v) * 244.0).clamp(0.0, 255.0) as u8;
            let o = idx * 4;
            rgba[o] = g;
            rgba[o + 1] = g;
            rgba[o + 2] = g;
            rgba[o + 3] = 255;
        }
    }
    denoise_char_ink(&mut ink, &mut rgba, ws, plate.is_rubbing_inverted);
    (ink, rgba, affine)
}

/// 将单字墨韵图与笔画轨迹缩放到指定分辨率（用于 64×64 粗筛）。
pub(super) fn downsample_ink_map(src: &[f32], src_size: usize, dst_size: usize) -> Vec<f32> {
    if src_size == dst_size {
        return src.to_vec();
    }
    let mut dst = vec![0.0f32; dst_size * dst_size];
    let ratio = src_size as f32 / dst_size as f32;
    for dy in 0..dst_size {
        let sy = ((dy as f32 + 0.5) * ratio - 0.5).clamp(0.0, (src_size - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_size - 1);
        let fy = sy - y0 as f32;
        for dx in 0..dst_size {
            let sx = ((dx as f32 + 0.5) * ratio - 0.5).clamp(0.0, (src_size - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_size - 1);
            let fx = sx - x0 as f32;
            let v00 = src[y0 * src_size + x0];
            let v10 = src[y0 * src_size + x1];
            let v01 = src[y1 * src_size + x0];
            let v11 = src[y1 * src_size + x1];
            dst[dy * dst_size + dx] =
                (v00 * (1.0 - fx) + v10 * fx) * (1.0 - fy) + (v01 * (1.0 - fx) + v11 * fx) * fy;
        }
    }
    dst
}

pub(super) fn rescale_strokes(strokes: &[PlannedStroke], factor: f32) -> Vec<PlannedStroke> {
    strokes
        .iter()
        .map(|st| {
            let mut s = st.clone();
            s.brush_size_px = (s.brush_size_px * factor).clamp(1.0, 64.0);
            for pt in &mut s.points {
                pt.x *= factor;
                pt.y *= factor;
                if let Some(wl) = pt.width_left.as_mut() {
                    *wl *= factor;
                }
                if let Some(wr) = pt.width_right.as_mut() {
                    *wr *= factor;
                }
            }
            s
        })
        .collect()
}
