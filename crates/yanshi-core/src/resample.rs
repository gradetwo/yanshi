//! **重采样** ✓（设计 777 的 `resample` ✓）。

/// 重采样滤镜 ✓。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResampleFilter {
    /// 最近邻 ✓（保硬边 ✓，放大像素画用 ✓）。
    Nearest,
    /// 双线性 ✓（缩放照片类内容用 ✓）。
    Bilinear,
}

impl ResampleFilter {
    /// 解析滤镜名 ✓（`nearest` / `bilinear` ✓，大小写不敏感 ✓）。
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "nearest" | "nearest-neighbor" | "point" => Some(Self::Nearest),
            "bilinear" | "linear" => Some(Self::Bilinear),
            _ => None,
        }
    }

    /// 名字 ✓（回包与日志用 ✓）。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nearest => "nearest",
            Self::Bilinear => "bilinear",
        }
    }
}

/// 把 RGBA 像素重采样到 `dst_w × dst_h` ✓。
#[inline]
fn round_u8_nonneg(v: f64) -> u8 {
    // `v` is a convex combination of `u8` values in [0, 255], so `v` is in [0.0, 255.0 + eps].
    // `v as u8` saturates at 255 and truncates toward zero; `v - t` is exact by Sterbenz's lemma.
    let t = v as u8;
    t + u8::from(v - f64::from(t) >= 0.5)
}

#[inline]
fn interp_hrow(src_row: &[u8], x_table: &[(usize, usize, f64, f64)], out: &mut [[f64; 4]]) {
    for (slot, &(ox0, ox1, inv_wx, wx)) in out.iter_mut().zip(x_table.iter()) {
        let p0 = &src_row[ox0..ox0 + 4];
        let p1 = &src_row[ox1..ox1 + 4];
        slot[0] = f64::from(p0[0]) * inv_wx + f64::from(p1[0]) * wx;
        slot[1] = f64::from(p0[1]) * inv_wx + f64::from(p1[1]) * wx;
        slot[2] = f64::from(p0[2]) * inv_wx + f64::from(p1[2]) * wx;
        slot[3] = f64::from(p0[3]) * inv_wx + f64::from(p1[3]) * wx;
    }
}

/// 把 RGBA 像素重采样到 `dst_w × dst_h` ✓。
pub fn resample_rgba(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    filter: ResampleFilter,
) -> Option<Vec<u8>> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    if src.len() != sw * sh * 4 {
        return None;
    }
    match filter {
        ResampleFilter::Nearest => {
            if src_w == dst_w && src_h == dst_h {
                return Some(src.to_vec());
            }
            let mut out = vec![0u8; dw * dh * 4];
            let mut sx_offs = Vec::with_capacity(dw);
            let sw_f = src_w as f64;
            let dw_f = dst_w as f64;
            let max_sx = src_w - 1;
            for x in 0..dst_w {
                let sx = (((x as f64 + 0.5) * sw_f / dw_f) as u32).min(max_sx) as usize;
                sx_offs.push(sx * 4);
            }
            let sh_f = src_h as f64;
            let dh_f = dst_h as f64;
            let max_sy = src_h - 1;
            let src_stride = sw * 4;
            let dst_stride = dw * 4;
            for y in 0..dst_h {
                let sy = (((y as f64 + 0.5) * sh_f / dh_f) as u32).min(max_sy) as usize;
                let src_row = &src[sy * src_stride..(sy + 1) * src_stride];
                let dst_row = &mut out[y as usize * dst_stride..(y as usize + 1) * dst_stride];
                for (dst_px, &sx_off) in dst_row.chunks_exact_mut(4).zip(sx_offs.iter()) {
                    dst_px.copy_from_slice(&src_row[sx_off..sx_off + 4]);
                }
            }
            Some(out)
        }
        ResampleFilter::Bilinear => {
            let mut out = vec![0u8; dw * dh * 4];
            let sw_f = src_w as f64;
            let dw_f = dst_w as f64;
            let max_sx = src_w - 1;
            let mut x_table: Vec<(usize, usize, f64, f64)> = Vec::with_capacity(dw);
            for x in 0..dst_w {
                let fx = (x as f64 + 0.5) * sw_f / dw_f - 0.5;
                let fl = fx.floor();
                let x0 = fl.max(0.0) as u32;
                let x1 = (x0 + 1).min(max_sx);
                let wx = (fx - fl).clamp(0.0, 1.0);
                x_table.push((x0 as usize * 4, x1 as usize * 4, 1.0 - wx, wx));
            }
            let sh_f = src_h as f64;
            let dh_f = dst_h as f64;
            let max_sy = src_h - 1;
            let src_stride = sw * 4;
            let dst_stride = dw * 4;

            if dst_h >= src_h {
                // Upscaling / 1:1: reuse horizontally interpolated rows across consecutive output rows.
                let mut hrow0 = vec![[0.0f64; 4]; dw];
                let mut hrow1 = vec![[0.0f64; 4]; dw];
                let mut cached_y0 = usize::MAX;
                let mut cached_y1 = usize::MAX;
                for y in 0..dst_h {
                    let fy = (y as f64 + 0.5) * sh_f / dh_f - 0.5;
                    let fl = fy.floor();
                    let y0 = fl.max(0.0) as u32;
                    let y1 = (y0 + 1).min(max_sy);
                    let y0_u = y0 as usize;
                    let y1_u = y1 as usize;
                    let wy = (fy - fl).clamp(0.0, 1.0);
                    let inv_wy = 1.0 - wy;

                    if cached_y0 != y0_u {
                        if cached_y1 == y0_u {
                            std::mem::swap(&mut hrow0, &mut hrow1);
                            std::mem::swap(&mut cached_y0, &mut cached_y1);
                        } else {
                            let s0 = &src[y0_u * src_stride..(y0_u + 1) * src_stride];
                            interp_hrow(s0, &x_table, &mut hrow0);
                            cached_y0 = y0_u;
                        }
                    }
                    let dst_row = &mut out[y as usize * dst_stride..(y as usize + 1) * dst_stride];
                    if y0_u == y1_u {
                        for (dst_px, top) in dst_row.chunks_exact_mut(4).zip(hrow0.iter()) {
                            dst_px[0] = round_u8_nonneg(top[0] * inv_wy + top[0] * wy);
                            dst_px[1] = round_u8_nonneg(top[1] * inv_wy + top[1] * wy);
                            dst_px[2] = round_u8_nonneg(top[2] * inv_wy + top[2] * wy);
                            dst_px[3] = round_u8_nonneg(top[3] * inv_wy + top[3] * wy);
                        }
                    } else {
                        if cached_y1 != y1_u {
                            let s1 = &src[y1_u * src_stride..(y1_u + 1) * src_stride];
                            interp_hrow(s1, &x_table, &mut hrow1);
                            cached_y1 = y1_u;
                        }
                        for ((dst_px, top), bot) in dst_row
                            .chunks_exact_mut(4)
                            .zip(hrow0.iter())
                            .zip(hrow1.iter())
                        {
                            dst_px[0] = round_u8_nonneg(top[0] * inv_wy + bot[0] * wy);
                            dst_px[1] = round_u8_nonneg(top[1] * inv_wy + bot[1] * wy);
                            dst_px[2] = round_u8_nonneg(top[2] * inv_wy + bot[2] * wy);
                            dst_px[3] = round_u8_nonneg(top[3] * inv_wy + bot[3] * wy);
                        }
                    }
                }
            } else {
                // Downscaling: source rows rarely repeat, so fuse horizontal + vertical passes in registers.
                for y in 0..dst_h {
                    let fy = (y as f64 + 0.5) * sh_f / dh_f - 0.5;
                    let fl = fy.floor();
                    let y0 = fl.max(0.0) as u32;
                    let y1 = (y0 + 1).min(max_sy);
                    let wy = (fy - fl).clamp(0.0, 1.0);
                    let inv_wy = 1.0 - wy;
                    let row0 = &src[y0 as usize * src_stride..(y0 as usize + 1) * src_stride];
                    let row1 = &src[y1 as usize * src_stride..(y1 as usize + 1) * src_stride];
                    let dst_row = &mut out[y as usize * dst_stride..(y as usize + 1) * dst_stride];
                    for (dst_px, &(ox0, ox1, inv_wx, wx)) in
                        dst_row.chunks_exact_mut(4).zip(x_table.iter())
                    {
                        let p00 = &row0[ox0..ox0 + 4];
                        let p01 = &row0[ox1..ox1 + 4];
                        let p10 = &row1[ox0..ox0 + 4];
                        let p11 = &row1[ox1..ox1 + 4];

                        let top0 = f64::from(p00[0]) * inv_wx + f64::from(p01[0]) * wx;
                        let bot0 = f64::from(p10[0]) * inv_wx + f64::from(p11[0]) * wx;
                        dst_px[0] = round_u8_nonneg(top0 * inv_wy + bot0 * wy);

                        let top1 = f64::from(p00[1]) * inv_wx + f64::from(p01[1]) * wx;
                        let bot1 = f64::from(p10[1]) * inv_wx + f64::from(p11[1]) * wx;
                        dst_px[1] = round_u8_nonneg(top1 * inv_wy + bot1 * wy);

                        let top2 = f64::from(p00[2]) * inv_wx + f64::from(p01[2]) * wx;
                        let bot2 = f64::from(p10[2]) * inv_wx + f64::from(p11[2]) * wx;
                        dst_px[2] = round_u8_nonneg(top2 * inv_wy + bot2 * wy);

                        let top3 = f64::from(p00[3]) * inv_wx + f64::from(p01[3]) * wx;
                        let bot3 = f64::from(p10[3]) * inv_wx + f64::from(p11[3]) * wx;
                        dst_px[3] = round_u8_nonneg(top3 * inv_wy + bot3 * wy);
                    }
                }
            }
            Some(out)
        }
    }
}

#[cfg(test)]
mod bilinear_parity_tests {
    use super::*;

    /// **∴ 朴素参考实现 ✗**（**故意写得慢而直白 ✓）★
    fn naive_bilinear(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
        let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
        for y in 0..dst_h {
            let fy = (y as f64 + 0.5) * src_h as f64 / dst_h as f64 - 0.5;
            let y0 = fy.floor().max(0.0) as u32;
            let y1 = (y0 + 1).min(src_h - 1);
            let wy = (fy - fy.floor()).clamp(0.0, 1.0);
            for x in 0..dst_w {
                let fx = (x as f64 + 0.5) * src_w as f64 / dst_w as f64 - 0.5;
                let x0 = fx.floor().max(0.0) as u32;
                let x1 = (x0 + 1).min(src_w - 1);
                let wx = (fx - fx.floor()).clamp(0.0, 1.0);
                let to = ((y * dst_w + x) * 4) as usize;
                for channel in 0..4 {
                    let at = |px: u32, py: u32| -> f64 {
                        src[((py * src_w + px) * 4 + channel as u32) as usize] as f64
                    };
                    let top = at(x0, y0) * (1.0 - wx) + at(x1, y0) * wx;
                    let bottom = at(x0, y1) * (1.0 - wx) + at(x1, y1) * wx;
                    out[to + channel] =
                        (top * (1.0 - wy) + bottom * wy).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    }

    /// **∴ 确定性的伪随机输入 ✗**（**不依赖 rand crate ✓）★
    fn pattern(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for byte in out.iter_mut() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = (state >> 24) as u8;
        }
        out
    }

    fn compare(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) {
        let src = pattern(src_w, src_h);
        let want = naive_bilinear(&src, src_w, src_h, dst_w, dst_h);
        let got = resample_rgba(&src, src_w, src_h, dst_w, dst_h, ResampleFilter::Bilinear)
            .expect("应当成功");
        assert_eq!(got.len(), want.len(), "长度必须一致");
        let diff = got.iter().zip(want.iter()).filter(|(a, b)| a != b).count();
        assert_eq!(
            diff, 0,
            "{src_w}x{src_h} → {dst_w}x{dst_h}：**有 {diff} 个字节与参考实现不一致** ⇒ 优化改变了输出"
        );
    }

    /// **★ 缩小（**生产默认路径：4K → 512 ✓）★
    #[test]
    fn downscale_matches_the_reference_implementation_exactly() {
        compare(1920, 1080, 256, 256);
        compare(640, 480, 213, 160);
    }

    /// **∴ 放大 ＋ 非整数比 ＋ 极端比 ✗**：**∴ 那些**最容易暴露边界处理差异** ✓ ★
    #[test]
    fn upscale_and_odd_ratios_match_exactly() {
        compare(37, 23, 128, 96);
        compare(512, 512, 512, 512);
        compare(1000, 3, 7, 999);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一张 `w × h` 的图 ✓，每个像素按坐标给一个可判别的颜色 ✓。
    fn pattern(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                out.extend_from_slice(&[(x * 40 % 256) as u8, (y * 60 % 256) as u8, 30, 255]);
            }
        }
        out
    }

    /// **最近邻放大 2 倍 ⇒ 每个像素成 2×2 的同色块** ✓（且中心对齐 ✓）。
    #[test]
    fn nearest_doubling_repeats_each_pixel() {
        let src = pattern(2, 2);
        let out = resample_rgba(&src, 2, 2, 4, 4, ResampleFilter::Nearest).expect("应成功");
        assert_eq!(out.len(), 4 * 4 * 4);
        for y in 0..4u32 {
            for x in 0..4u32 {
                let from = (((y / 2) * 2 + (x / 2)) * 4) as usize;
                let to = ((y * 4 + x) * 4) as usize;
                assert_eq!(
                    &out[to..to + 4],
                    &src[from..from + 4],
                    "({x},{y}) 应与源像素 ({},{}) 一致",
                    x / 2,
                    y / 2
                );
            }
        }
    }

    /// **双线性缩小 ⇒ 取平均** ✓（2×2 合成 1×1 ⇒ 四个角的均值 ✓）。
    #[test]
    fn bilinear_shrinking_averages() {
        let src = vec![
            0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 255,
        ];
        let out = resample_rgba(&src, 2, 2, 1, 1, ResampleFilter::Bilinear).expect("应成功");
        assert_eq!(out.len(), 4);
        for (channel, value) in out.iter().enumerate() {
            assert!(
                (*value as i32 - 128).abs() <= 2,
                "第 {channel} 通道应约为 128，实测 {value}（四个像素的均值 ✓）"
            );
        }
    }

    /// **同尺寸 + nearest ⇒ 原样返回** ✓（不该有任何漂移 ✓）。
    #[test]
    fn same_size_nearest_is_identity() {
        let src = pattern(5, 3);
        let out = resample_rgba(&src, 5, 3, 5, 3, ResampleFilter::Nearest).expect("应成功");
        assert_eq!(out, src, "同尺寸最近邻必须是恒等 ✓");
    }

    /// **坏输入明确失败** ✗（不猜、不补 ✗）。
    #[test]
    fn bad_input_is_refused() {
        assert!(
            resample_rgba(&[0; 8], 3, 3, 1, 1, ResampleFilter::Nearest).is_none(),
            "长度不符应拒绝 ✓"
        );
        assert!(
            resample_rgba(&[0; 16], 2, 2, 0, 2, ResampleFilter::Nearest).is_none(),
            "零尺寸应拒绝 ✓"
        );
        assert_eq!(
            ResampleFilter::parse("bilinear"),
            Some(ResampleFilter::Bilinear)
        );
        assert_eq!(
            ResampleFilter::parse("NEAREST"),
            Some(ResampleFilter::Nearest)
        );
        assert_eq!(ResampleFilter::parse("wat"), None);
    }
}
