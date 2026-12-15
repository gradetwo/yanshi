//! RAW 高光软饱和与色度重建内核（由 `develop.rs` 拆分）。

use super::*;

/// 解析阈值的饱和系数 τ_clip（设计 5.5 定版）：物理饱和天花板
pub const HIGHLIGHT_TAU_CLIP: f32 = 0.98;

/// 软过渡起点 τ_0（设计 5.5 定版）：`s_c` 在 `τ_0·T_c` 以下为 0、
pub const HIGHLIGHT_TAU_0: f32 = 0.92;

/// μ_ref 下限钳 ε_floor（设计 5.5「规格必补」，附录 A13）：归一化域内
pub const HIGHLIGHT_MU_REF_FLOOR: f32 = 1e-4;

/// 色度门控过渡带下界（本包定版，依据见 `highlight_recover` 门控注释）：
pub const HIGHLIGHT_GATE_CHROMA_LO: f32 = 0.48;

/// 色度门控过渡带上界：κ ≥ 本值 ⇒ 门全关（色度可恢复，禁止 desat）。
pub const HIGHLIGHT_GATE_CHROMA_HI: f32 = 0.62;

/// 单通道软饱和权重 `s = clamp((I − τ_0·T) / ((1 − τ_0)·T), 0, 1)`
pub fn highlight_softness(value: f32, ceiling: f32) -> f32 {
    ((value - HIGHLIGHT_TAU_0 * ceiling) / ((1.0 - HIGHLIGHT_TAU_0) * ceiling)).clamp(0.0, 1.0)
}

pub(super) fn highlight_terms(value: f32, ceiling: f32) -> (f32, f32) {
    let s = highlight_softness(value, ceiling);
    (s, 1.0 - s)
}

/// ④′ 高光恢复（保底机制）：就地作用于已白平衡的线性相机 RGB 平面。
pub fn highlight_recover(
    rgb: &mut [f32],
    width: usize,
    height: usize,
    wb: [f32; 3],
    vig: Option<&[f32]>,
) -> Result<()> {
    if rgb.len() != width * height * 3 {
        return Err(RawError::InvalidFrame(format!(
            "高光恢复输入长度 {} 与尺寸 {width}×{height}×3 对不上",
            rgb.len()
        )));
    }
    if wb.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::InvalidFrame(format!(
            "高光恢复的 WB 乘子非法（须正有限）：{wb:?}"
        )));
    }
    if let Some(gain) = vig {
        if gain.len() != width * height || gain.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::InvalidFrame(
                "暗角增益场长度不对或含非正／非有限值".to_string(),
            ));
        }
    }
    if width == 0 || height == 0 {
        return Ok(());
    }
    #[inline(always)]
    fn pixel_fields_from(p: [f32; 3], t: [f32; 3]) -> [f32; 8] {
        let mut fields = [0.0f32; 8];
        for c in 0..3 {
            let value = p[c];
            let tc = t[c];
            if value <= HIGHLIGHT_TAU_0 * tc {
                fields[0] += value;
                fields[1] += 1.0;
                fields[2 + 2 * c] = 1.0;
                fields[3 + 2 * c] = value / tc;
            } else {
                let (_, u) = highlight_terms(value, tc);
                fields[0] += u * value;
                fields[1] += u;
                fields[2 + 2 * c] = u;
                fields[3 + 2 * c] = u * (value / tc);
            }
        }
        fields
    }
    let hsum_row_into = |fields: &[[f32; 8]], out: &mut Vec<[f32; 8]>| {
        out.resize(width, [0.0f32; 8]);
        if width == 1 {
            for k in 0..8 {
                out[0][k] = fields[0][k] + fields[0][k] + fields[0][k];
            }
            return;
        }
        // x = 0 (reflect(-1) == 1)
        for k in 0..8 {
            out[0][k] = fields[1][k] + fields[0][k] + fields[1][k];
        }
        for x in 1..width - 1 {
            let fm = &fields[x - 1];
            let fc = &fields[x];
            let fp = &fields[x + 1];
            let dst = &mut out[x];
            for k in 0..8 {
                dst[k] = fm[k] + fc[k] + fp[k];
            }
        }
        // x = width - 1 (reflect(width) == width - 2)
        let last = width - 1;
        for k in 0..8 {
            out[last][k] = fields[last - 1][k] + fields[last][k] + fields[last - 1][k];
        }
    };
    let row_len = width * 3;
    let base_ceil = [
        HIGHLIGHT_TAU_CLIP * wb[0],
        HIGHLIGHT_TAU_CLIP * wb[1],
        HIGHLIGHT_TAU_CLIP * wb[2],
    ];
    let base_thresh = [
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[0],
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[1],
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[2],
    ];
    let bands = if width * height >= 65_536 && height >= 4 {
        grid_band_count(height)
    } else {
        1
    };
    let rows_per_band = height.div_ceil(bands);
    // Snapshot only the 1-row top/bottom boundary halo of each band before mutating in place.
    let mut halos: Vec<(Vec<f32>, Vec<f32>)> = Vec::new();
    if bands > 1 {
        halos.reserve(bands);
        for b in 0..bands {
            let y_start = b * rows_per_band;
            let y_end = (y_start + rows_per_band).min(height);
            let top_halo = if y_start > 0 {
                let r = y_start - 1;
                rgb[r * row_len..(r + 1) * row_len].to_vec()
            } else {
                Vec::new()
            };
            let bot_halo = if y_end < height {
                rgb[y_end * row_len..(y_end + 1) * row_len].to_vec()
            } else {
                Vec::new()
            };
            halos.push((top_halo, bot_halo));
        }
    }
    let halos_ref = &halos;
    let chunks: Vec<&mut [f32]> = rgb.chunks_mut(rows_per_band * row_len).collect();
    run_row_bands(chunks, |band_rgb, band_idx| {
        let y_start = band_idx * rows_per_band;
        let band_rows = band_rgb.len() / row_len;
        let y_end = y_start + band_rows;
        let mut slots: [Vec<[f32; 8]>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        let mut slot_row = [usize::MAX; 3];
        let mut raw_fields: Vec<[f32; 8]> = Vec::new();
        for local_y in 0..band_rows {
            let y = y_start + local_y;
            let row_slice = &band_rgb[local_y * row_len..(local_y + 1) * row_len];
            let row_has_active = match vig {
                None => row_slice.chunks_exact(3).any(|p| {
                    let c0 = (p[0] > base_thresh[0] || p[0].is_nan()) as u8;
                    let c1 = (p[1] > base_thresh[1] || p[1].is_nan()) as u8;
                    let c2 = (p[2] > base_thresh[2] || p[2].is_nan()) as u8;
                    c0 + c1 + c2 >= 2
                }),
                Some(field) => {
                    let vrow = &field[y * width..(y + 1) * width];
                    row_slice.chunks_exact(3).zip(vrow.iter()).any(|(p, &g)| {
                        let c0 = (p[0] > base_thresh[0] * g || p[0].is_nan()) as u8;
                        let c1 = (p[1] > base_thresh[1] * g || p[1].is_nan()) as u8;
                        let c2 = (p[2] > base_thresh[2] * g || p[2].is_nan()) as u8;
                        c0 + c1 + c2 >= 2
                    })
                }
            };
            if !row_has_active {
                continue;
            }
            let rows = [
                reflect_index(y as isize - 1, height),
                y,
                reflect_index(y as isize + 1, height),
            ];
            for &src_row in &rows {
                let slot = src_row % 3;
                if slot_row[slot] != src_row {
                    let src_slice: &[f32] = if src_row < y_start {
                        &halos_ref[band_idx].0
                    } else if src_row >= y_end {
                        &halos_ref[band_idx].1
                    } else {
                        let ly = src_row - y_start;
                        &band_rgb[ly * row_len..(ly + 1) * row_len]
                    };
                    raw_fields.clear();
                    raw_fields.reserve(width);
                    match vig {
                        None => {
                            for p in src_slice.chunks_exact(3) {
                                raw_fields.push(pixel_fields_from([p[0], p[1], p[2]], base_ceil));
                            }
                        }
                        Some(field) => {
                            let vrow = &field[src_row * width..(src_row + 1) * width];
                            for (p, &g) in src_slice.chunks_exact(3).zip(vrow.iter()) {
                                let t = [
                                    HIGHLIGHT_TAU_CLIP * g * wb[0],
                                    HIGHLIGHT_TAU_CLIP * g * wb[1],
                                    HIGHLIGHT_TAU_CLIP * g * wb[2],
                                ];
                                raw_fields.push(pixel_fields_from([p[0], p[1], p[2]], t));
                            }
                        }
                    }
                    hsum_row_into(&raw_fields, &mut slots[slot]);
                    slot_row[slot] = src_row;
                }
            }
            let s0 = &slots[rows[0] % 3];
            let s1 = &slots[rows[1] % 3];
            let s2 = &slots[rows[2] % 3];
            let dst_row = &mut band_rgb[local_y * row_len..(local_y + 1) * row_len];
            for (x, pixel) in dst_row.chunks_exact_mut(3).enumerate() {
                let value = [pixel[0], pixel[1], pixel[2]];
                let t = match vig {
                    None => base_ceil,
                    Some(field) => {
                        let g = field[y * width + x];
                        [
                            HIGHLIGHT_TAU_CLIP * g * wb[0],
                            HIGHLIGHT_TAU_CLIP * g * wb[1],
                            HIGHLIGHT_TAU_CLIP * g * wb[2],
                        ]
                    }
                };
                let active_c = (value[0] > HIGHLIGHT_TAU_0 * t[0] || value[0].is_nan()) as u8
                    + (value[1] > HIGHLIGHT_TAU_0 * t[1] || value[1].is_nan()) as u8
                    + (value[2] > HIGHLIGHT_TAU_0 * t[2] || value[2].is_nan()) as u8;
                if active_c < 2 {
                    continue;
                }
                let mut s_sum = 0.0f32;
                for c in 0..3 {
                    let (sc, _) = highlight_terms(value[c], t[c]);
                    s_sum += sc;
                }
                let alpha_base = (s_sum - 1.0).clamp(0.0, 1.0);
                if alpha_base <= 0.0 {
                    continue; // 至多一个通道进软区：desat 不触发，逐位不变。
                }
                let a0 = &s0[x];
                let a1 = &s1[x];
                let a2 = &s2[x];
                let mut win = [0.0f32; 8];
                for k in 0..8 {
                    win[k] = (a0[k] + a1[k]) + a2[k];
                }
                let mu_ref = if win[1] > 0.0 {
                    (win[0] / win[1]).max(HIGHLIGHT_MU_REF_FLOOR)
                } else {
                    HIGHLIGHT_MU_REF_FLOOR
                };
                let mut m = [0.0f32; 3];
                for c in 0..3 {
                    let weight = win[2 + 2 * c];
                    m[c] = if weight > 0.0 {
                        win[3 + 2 * c] / weight
                    } else {
                        value[c] / t[c]
                    };
                }
                let m_max = m[0].max(m[1]).max(m[2]);
                let m_min = m[0].min(m[1]).min(m[2]);
                let kappa = if m_max > 0.0 {
                    1.0 - m_min / m_max
                } else {
                    0.0 // 窗口全负（极端暗场）：无色度断言可依，不拦 desat。
                };
                let gate = ((HIGHLIGHT_GATE_CHROMA_HI - kappa)
                    / (HIGHLIGHT_GATE_CHROMA_HI - HIGHLIGHT_GATE_CHROMA_LO))
                    .clamp(0.0, 1.0);
                let alpha = alpha_base * gate;
                if alpha <= 0.0 {
                    continue; // 门控关：色度可恢复，不许脱色，逐位不变。
                }
                let l_hi = value[0].max(value[1]).max(value[2]).max(mu_ref);
                for c in 0..3 {
                    let estimate = (1.0 - alpha) * value[c] + alpha * l_hi;
                    pixel[c] = value[c].max(estimate);
                }
            }
        }
    });
    Ok(())
}

/// ④′′ 扩散步长表（写死，确定性纪律）：3×3 盒扩散先密后疏
pub const CHROMA_DIFFUSION_STRIDES: [usize; 7] = [1, 1, 2, 4, 8, 16, 32];

/// ④′′ 分块扩散：一个中心块的行数（halo 另计，halo = 步长和 =
pub const CHROMA_TILE_ROWS: usize = 256;

/// 锚点影响的可信下限：扩散权重 W ≤ 此值视为无证据，像素不动。
pub const CHROMA_MIN_ANCHOR_WEIGHT: f32 = 0.02;

/// ④′′ 真色度恢复：就地作用于已白平衡的线性相机 RGB 平面（④′ 之后）。
pub fn highlight_chroma_recover(
    rgb: &mut [f32],
    width: usize,
    height: usize,
    wb: [f32; 3],
    vig: Option<&[f32]>,
) -> Result<()> {
    if rgb.len() != width * height * 3 {
        return Err(RawError::InvalidFrame(format!(
            "真色度恢复输入长度 {} 与尺寸 {width}×{height}×3 对不上",
            rgb.len()
        )));
    }
    if wb.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::InvalidFrame(format!(
            "真色度恢复的 WB 乘子非法（须正有限）：{wb:?}"
        )));
    }
    if let Some(gain) = vig {
        if gain.len() != width * height || gain.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::InvalidFrame(
                "暗角增益场长度不对或含非正／非有限值".to_string(),
            ));
        }
    }
    if width == 0 || height == 0 {
        return Ok(());
    }
    let npix = width * height;
    let ceiling_at = |i: usize| -> [f32; 3] {
        let g = vig.map_or(1.0, |field| field[i]);
        [
            HIGHLIGHT_TAU_CLIP * g * wb[0],
            HIGHLIGHT_TAU_CLIP * g * wb[1],
            HIGHLIGHT_TAU_CLIP * g * wb[2],
        ]
    };
    let base_thresh = [
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[0],
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[1],
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[2],
    ];
    let mut any_clipped = false;
    let mut any_anchor = false;
    match vig {
        None => {
            for p in rgb.chunks_exact(3) {
                let (r, g, b) = (p[0], p[1], p[2]);
                if r > base_thresh[0] || g > base_thresh[1] || b > base_thresh[2] {
                    any_clipped = true;
                } else if r.max(g).max(b) > 0.0 {
                    any_anchor = true;
                }
                if any_clipped && any_anchor {
                    break;
                }
            }
        }
        Some(field_v) => {
            for i in 0..npix {
                let gv = field_v[i];
                let (r, g, b) = (rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]);
                if r > base_thresh[0] * gv || g > base_thresh[1] * gv || b > base_thresh[2] * gv {
                    any_clipped = true;
                } else if r.max(g).max(b) > 0.0 {
                    any_anchor = true;
                }
                if any_clipped && any_anchor {
                    break;
                }
            }
        }
    }
    if !any_clipped {
        return Ok(()); // 无饱和：逐位不变，早退（常态路径零成本之外的保证）。
    }
    if !any_anchor {
        return Ok(()); // 整帧无锚点（全饱和）：无证据，保留 ④′ 结果。
    }
    let halo: usize = CHROMA_DIFFUSION_STRIDES.iter().sum();
    let row_len = width * 5;
    let mut field: Vec<f32> = Vec::new();
    let mut next: Vec<f32> = Vec::new();
    let mut y0 = 0usize;
    while y0 < height {
        let y1 = (y0 + CHROMA_TILE_ROWS).min(height);
        let tile_has_clipped = match vig {
            None => rgb[y0 * width * 3..y1 * width * 3]
                .chunks_exact(3)
                .any(|p| p[0] > base_thresh[0] || p[1] > base_thresh[1] || p[2] > base_thresh[2]),
            Some(field_v) => rgb[y0 * width * 3..y1 * width * 3]
                .chunks_exact(3)
                .zip(field_v[y0 * width..y1 * width].iter())
                .any(|(p, &gv)| {
                    p[0] > base_thresh[0] * gv
                        || p[1] > base_thresh[1] * gv
                        || p[2] > base_thresh[2] * gv
                }),
        };
        if !tile_has_clipped {
            y0 = y1;
            continue;
        }
        let a = y0.saturating_sub(halo);
        let b = (y1 + halo).min(height);
        let trows = b - a;
        let needed = trows * row_len;
        if field.len() < needed {
            field.resize(needed, 0.0f32);
        }
        if next.len() < needed {
            next.resize(needed, 0.0f32);
        }
        let init_bands = if trows * width >= 65_536 {
            grid_band_count(trows)
        } else {
            1
        };
        let init_rpb = trows.div_ceil(init_bands);
        let rgb_ro: &[f32] = &*rgb;
        {
            let chunks: Vec<&mut [f32]> = field[..needed].chunks_mut(init_rpb * row_len).collect();
            run_row_bands(chunks, |band, band_idx| {
                let ly_start = band_idx * init_rpb;
                for (off_y, dst_row) in band.chunks_exact_mut(row_len).enumerate() {
                    let gy = a + ly_start + off_y;
                    let src_row = &rgb_ro[gy * width * 3..(gy + 1) * width * 3];
                    match vig {
                        None => {
                            for (dst, p) in dst_row.chunks_exact_mut(5).zip(src_row.chunks_exact(3))
                            {
                                let (r, g, b) = (p[0], p[1], p[2]);
                                if r <= base_thresh[0] && g <= base_thresh[1] && b <= base_thresh[2]
                                {
                                    let l = r.max(g).max(b);
                                    if l > 0.0 {
                                        dst[0] = r / l;
                                        dst[1] = g / l;
                                        dst[2] = b / l;
                                        dst[3] = l;
                                        dst[4] = 1.0;
                                        continue;
                                    }
                                }
                                dst[0] = 0.0;
                                dst[1] = 0.0;
                                dst[2] = 0.0;
                                dst[3] = 0.0;
                                dst[4] = 0.0;
                            }
                        }
                        Some(field_v) => {
                            let vrow = &field_v[gy * width..(gy + 1) * width];
                            for ((dst, p), &gv) in dst_row
                                .chunks_exact_mut(5)
                                .zip(src_row.chunks_exact(3))
                                .zip(vrow.iter())
                            {
                                let (r, g, b) = (p[0], p[1], p[2]);
                                if r <= base_thresh[0] * gv
                                    && g <= base_thresh[1] * gv
                                    && b <= base_thresh[2] * gv
                                {
                                    let l = r.max(g).max(b);
                                    if l > 0.0 {
                                        dst[0] = r / l;
                                        dst[1] = g / l;
                                        dst[2] = b / l;
                                        dst[3] = l;
                                        dst[4] = 1.0;
                                        continue;
                                    }
                                }
                                dst[0] = 0.0;
                                dst[1] = 0.0;
                                dst[2] = 0.0;
                                dst[3] = 0.0;
                                dst[4] = 0.0;
                            }
                        }
                    }
                }
            });
        }
        let mut rem_halo = halo;
        for &stride in CHROMA_DIFFUSION_STRIDES.iter() {
            rem_halo -= stride;
            let ly_lo = y0.saturating_sub(rem_halo) - a;
            let ly_hi = (y1 + rem_halo).min(height) - a;
            let active_rows = ly_hi - ly_lo;
            let s_usize = stride;
            let s = stride as isize;
            let left_end = s_usize.min(width);
            let right_start = width.saturating_sub(s_usize).max(left_end);
            let off = s_usize * 5;
            let interior_start = left_end * 5;
            let interior_len = (right_start - left_end) * 5;
            let diff_bands = if active_rows * width >= 32_768 {
                grid_band_count(active_rows)
            } else {
                1
            };
            let diff_rpb = active_rows.div_ceil(diff_bands);
            let src_field: &[f32] = &field[..needed];
            {
                let dst_slice = &mut next[ly_lo * row_len..ly_hi * row_len];
                let chunks: Vec<&mut [f32]> = dst_slice.chunks_mut(diff_rpb * row_len).collect();
                run_row_bands(chunks, |band, band_idx| {
                    let band_ly_start = ly_lo + band_idx * diff_rpb;
                    for (off_y, dst_row) in band.chunks_exact_mut(row_len).enumerate() {
                        let ly = band_ly_start + off_y;
                        let y = (a + ly) as isize;
                        let ym = reflect_index(y - s, height).clamp(a, b - 1) - a;
                        let yp = reflect_index(y + s, height).clamp(a, b - 1) - a;
                        let rm = &src_field[ym * row_len..(ym + 1) * row_len];
                        let rc = &src_field[ly * row_len..(ly + 1) * row_len];
                        let rp = &src_field[yp * row_len..(yp + 1) * row_len];
                        // Left border
                        for x in 0..left_end {
                            let xm = reflect_index(x as isize - s, width) * 5;
                            let xc = x * 5;
                            let xp = reflect_index(x as isize + s, width) * 5;
                            for k in 0..5 {
                                let acc = (((((((rm[xm + k] + rm[xc + k]) + rm[xp + k])
                                    + rc[xm + k])
                                    + rc[xc + k])
                                    + rc[xp + k])
                                    + rp[xm + k])
                                    + rp[xc + k])
                                    + rp[xp + k];
                                dst_row[xc + k] = acc / 9.0;
                            }
                        }
                        // Interior: flat contiguous slices for auto-vectorization with zero bounds checks
                        if interior_len > 0 {
                            let rm_m =
                                &rm[interior_start - off..interior_start - off + interior_len];
                            let rm_c = &rm[interior_start..interior_start + interior_len];
                            let rm_p =
                                &rm[interior_start + off..interior_start + off + interior_len];
                            let rc_m =
                                &rc[interior_start - off..interior_start - off + interior_len];
                            let rc_c = &rc[interior_start..interior_start + interior_len];
                            let rc_p =
                                &rc[interior_start + off..interior_start + off + interior_len];
                            let rp_m =
                                &rp[interior_start - off..interior_start - off + interior_len];
                            let rp_c = &rp[interior_start..interior_start + interior_len];
                            let rp_p =
                                &rp[interior_start + off..interior_start + off + interior_len];
                            let dst = &mut dst_row[interior_start..interior_start + interior_len];
                            for i in 0..interior_len {
                                let acc = (((((((rm_m[i] + rm_c[i]) + rm_p[i]) + rc_m[i])
                                    + rc_c[i])
                                    + rc_p[i])
                                    + rp_m[i])
                                    + rp_c[i])
                                    + rp_p[i];
                                dst[i] = acc / 9.0;
                            }
                        }
                        // Right border
                        for x in right_start..width {
                            let xm = reflect_index(x as isize - s, width) * 5;
                            let xc = x * 5;
                            let xp = reflect_index(x as isize + s, width) * 5;
                            for k in 0..5 {
                                let acc = (((((((rm[xm + k] + rm[xc + k]) + rm[xp + k])
                                    + rc[xm + k])
                                    + rc[xc + k])
                                    + rc[xp + k])
                                    + rp[xm + k])
                                    + rp[xc + k])
                                    + rp[xp + k];
                                dst_row[xc + k] = acc / 9.0;
                            }
                        }
                    }
                });
            }
            std::mem::swap(&mut field, &mut next);
        }
        let tile_rows = y1 - y0;
        let wb_bands = if tile_rows * width >= 65_536 {
            grid_band_count(tile_rows)
        } else {
            1
        };
        let wb_rpb = tile_rows.div_ceil(wb_bands);
        let field_ro: &[f32] = &field[..needed];
        let tile_rgb = &mut rgb[y0 * width * 3..y1 * width * 3];
        let chunks: Vec<&mut [f32]> = tile_rgb.chunks_mut(wb_rpb * width * 3).collect();
        run_row_bands(chunks, |band, band_idx| {
            let gy_start = y0 + band_idx * wb_rpb;
            for (off_y, rgb_row) in band.chunks_exact_mut(width * 3).enumerate() {
                let gy = gy_start + off_y;
                let ly = gy - a;
                let field_row = &field_ro[ly * row_len..(ly + 1) * row_len];
                for (x, pixel) in rgb_row.chunks_exact_mut(3).enumerate() {
                    let i = gy * width + x;
                    let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
                    let gv = vig.map_or(1.0, |v| v[i]);
                    if r <= base_thresh[0] * gv
                        && g <= base_thresh[1] * gv
                        && b <= base_thresh[2] * gv
                    {
                        continue;
                    }
                    let t = ceiling_at(i);
                    let s = [
                        highlight_softness(r, t[0]),
                        highlight_softness(g, t[1]),
                        highlight_softness(b, t[2]),
                    ];
                    if s[0] == 0.0 && s[1] == 0.0 && s[2] == 0.0 {
                        continue;
                    }
                    let base = x * 5;
                    let w = field_row[base + 4];
                    if w <= CHROMA_MIN_ANCHOR_WEIGHT {
                        continue;
                    }
                    let q = [
                        (field_row[base] / w).max(0.0),
                        (field_row[base + 1] / w).max(0.0),
                        (field_row[base + 2] / w).max(0.0),
                    ];
                    let value = [r, g, b];
                    let mut l_est: Option<f32> = None;
                    for c in 0..3 {
                        if s[c] < 1.0 && q[c] > 1e-6 {
                            let candidate = value[c] / q[c];
                            l_est = Some(l_est.map_or(candidate, |l: f32| l.max(candidate)));
                        }
                    }
                    let l = match l_est {
                        Some(l) => l,
                        None => field_row[base + 3] / w,
                    };
                    if !l.is_finite() || l <= 0.0 {
                        continue;
                    }
                    for c in 0..3 {
                        if s[c] <= 0.0 {
                            continue;
                        }
                        let estimate = value[c].max(l * q[c]);
                        pixel[c] = (1.0 - s[c]) * value[c] + s[c] * estimate;
                    }
                }
            }
        });
        y0 = y1;
    }
    Ok(())
}
