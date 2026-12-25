//! 盒式/高斯模糊、导向滤波、降噪、卷积与 GPU 模糊降级/哨兵内核（由 `filter.rs` 拆分）。

use super::*;

pub(super) fn box_blur_scalar_vert_band(
    out_band: &mut [f32],
    snapshot: &[f32],
    w: usize,
    h: usize,
    y0: usize,
    r: i64,
    inv_window: f32,
) {
    let h_max = h as i64 - 1;
    let band_rows = out_band.len() / w;
    let mut acc = vec![0.0f32; w];
    for offset in -r..=r {
        let sy = (y0 as i64 + offset).clamp(0, h_max) as usize;
        crate::simd::add_row(&mut acc, &snapshot[sy * w..(sy + 1) * w]);
    }
    for rel in 0..band_rows {
        let y = y0 + rel;
        let dst_row = &mut out_band[rel * w..(rel + 1) * w];
        if rel + 1 < band_rows {
            let leave = (y as i64 - r).clamp(0, h_max) as usize;
            let enter = (y as i64 + r + 1).clamp(0, h_max) as usize;
            crate::simd::blur_vert_step(
                dst_row,
                &mut acc,
                &snapshot[enter * w..(enter + 1) * w],
                &snapshot[leave * w..(leave + 1) * w],
                inv_window,
            );
        } else {
            crate::simd::scale_row(dst_row, &acc, inv_window);
        }
    }
}

pub(super) fn box_blur_scalar_with_scratch(
    data: &mut [f32],
    scratch: &mut [f32],
    w: u32,
    h: u32,
    radius: u32,
    allow_parallel: bool,
) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let (w, h) = (w as usize, h as usize);
    let n = w * h;
    debug_assert!(scratch.len() >= n);
    let inv_window = 1.0 / (radius as usize * 2 + 1) as f32;
    let r = radius as i64;

    #[allow(unused_mut, unused_assignments)]
    let mut par_workers = 1usize;
    #[cfg(not(target_arch = "wasm32"))]
    if allow_parallel && n >= crate::rows::PARALLEL_MIN_PIXELS {
        par_workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
    }

    // Horizontal pass: 8-row AVX2 sliding window, data (read-only) -> scratch (fully overwritten).
    let mut horiz_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    if par_workers > 1 {
        let bands = crate::rows::split_bands(h as u32, par_workers);
        if bands.len() > 1 {
            let src_all = &data[..n];
            let mut rest_dst = &mut scratch[..n];
            let mut jobs: Vec<(&[f32], &mut [f32])> = Vec::with_capacity(bands.len());
            for &(y0, band_rows) in &bands {
                let count = band_rows as usize * w;
                let s_off = y0 as usize * w;
                let (head, tail) = rest_dst.split_at_mut(count);
                jobs.push((&src_all[s_off..s_off + count], head));
                rest_dst = tail;
            }
            std::thread::scope(|scope| {
                for (s, d) in jobs {
                    scope.spawn(move || {
                        crate::simd::box_blur_scalar_horiz_band_simd(s, d, w, r, inv_window)
                    });
                }
            });
            horiz_done = true;
        }
    }
    if !horiz_done {
        crate::simd::box_blur_scalar_horiz_band_simd(
            &data[..n],
            &mut scratch[..n],
            w,
            r,
            inv_window,
        );
    }

    // Vertical pass: row-major sliding accumulator driven by AVX2 row kernels, scratch -> data.
    let snapshot: &[f32] = &scratch[..n];
    let mut vert_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    if par_workers > 1 {
        let bands = crate::rows::split_bands(h as u32, par_workers);
        if bands.len() > 1 {
            let mut jobs: Vec<(usize, &mut [f32])> = Vec::with_capacity(bands.len());
            let mut rest = &mut data[..n];
            for &(y0, band_rows) in &bands {
                let (head, tail) = rest.split_at_mut(band_rows as usize * w);
                jobs.push((y0 as usize, head));
                rest = tail;
            }
            std::thread::scope(|scope| {
                for (y0, out_band) in jobs {
                    scope.spawn(move || {
                        box_blur_scalar_vert_band(out_band, snapshot, w, h, y0, r, inv_window)
                    });
                }
            });
            vert_done = true;
        }
    }
    if !vert_done {
        box_blur_scalar_vert_band(&mut data[..n], snapshot, w, h, 0, r, inv_window);
    }
}

pub(super) fn box_blur_scalar_inner(
    data: &mut [f32],
    w: u32,
    h: u32,
    radius: u32,
    allow_parallel: bool,
) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let n = w as usize * h as usize;
    // Retain initialized length across calls to avoid 8.3 MB memset(0) on every blur;
    // the horizontal pass overwrites every element of `snapshot_vec[..n]`.
    thread_local! {
        static SCALAR_VERT_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut snapshot_vec = SCALAR_VERT_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if snapshot_vec.len() < n {
        snapshot_vec.resize(n, 0.0);
    }
    struct ScalarVertGuard(Vec<f32>);
    impl Drop for ScalarVertGuard {
        fn drop(&mut self) {
            let v = std::mem::take(&mut self.0);
            if v.capacity() <= 8 * 1024 * 1024 {
                SCALAR_VERT_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut snapshot_guard = ScalarVertGuard(snapshot_vec);
    box_blur_scalar_with_scratch(
        data,
        &mut snapshot_guard.0[..n],
        w,
        h,
        radius,
        allow_parallel,
    );
}

pub(super) fn box_blur_scalar(data: &mut [f32], w: u32, h: u32, radius: u32) {
    box_blur_scalar_inner(data, w, h, radius, true);
}

/// 计算自引导滤波的平滑线性系数 `(mean_a, mean_b)`，结果分别写回 `mean_ii`（即 `mean_a`）与 `mean_i`（即 `mean_b`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn guided_filter_self_ab_with_scratch(
    y: &[f32],
    mean_i: &mut [f32],
    mean_ii: &mut [f32],
    blur_s0: &mut [f32],
    blur_s1: &mut [f32],
    w: u32,
    h: u32,
    radius: u32,
    epsilon: f32,
) -> usize {
    let n = (w as usize) * (h as usize);

    #[allow(unused_mut, unused_assignments)]
    let mut gf_workers = 1usize;
    #[cfg(not(target_arch = "wasm32"))]
    if n >= crate::rows::PARALLEL_MIN_PIXELS {
        gf_workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
    }

    if gf_workers > 1 {
        let chunk = n.div_ceil(gf_workers);
        std::thread::scope(|scope| {
            for ((yc, mi_c), mii_c) in y
                .chunks(chunk)
                .zip(mean_i.chunks_mut(chunk))
                .zip(mean_ii.chunks_mut(chunk))
            {
                scope.spawn(move || crate::simd::guided_init_sq_slice(yc, mi_c, mii_c));
            }
        });
    } else {
        crate::simd::guided_init_sq_slice(y, mean_i, mean_ii);
    }

    #[allow(unused_mut, unused_assignments)]
    let mut did_par_mean = false;
    #[cfg(not(target_arch = "wasm32"))]
    if gf_workers > 1 {
        std::thread::scope(|scope| {
            let h1 =
                scope.spawn(|| box_blur_scalar_with_scratch(mean_i, blur_s0, w, h, radius, false));
            box_blur_scalar_with_scratch(mean_ii, blur_s1, w, h, radius, false);
            let _ = h1.join();
        });
        did_par_mean = true;
    }
    if !did_par_mean {
        box_blur_scalar_with_scratch(mean_i, blur_s0, w, h, radius, false);
        box_blur_scalar_with_scratch(mean_ii, blur_s0, w, h, radius, false);
    }

    if gf_workers > 1 {
        let chunk = n.div_ceil(gf_workers);
        std::thread::scope(|scope| {
            for (mi_c, mii_c) in mean_i.chunks_mut(chunk).zip(mean_ii.chunks_mut(chunk)) {
                scope.spawn(move || crate::simd::guided_ab_slice(mi_c, mii_c, epsilon));
            }
        });
    } else {
        crate::simd::guided_ab_slice(mean_i, mean_ii, epsilon);
    }
    let a = mean_ii;
    let b = mean_i;

    #[allow(unused_mut, unused_assignments)]
    let mut did_par_ab = false;
    #[cfg(not(target_arch = "wasm32"))]
    if gf_workers > 1 {
        std::thread::scope(|scope| {
            let h1 = scope.spawn(|| box_blur_scalar_with_scratch(a, blur_s0, w, h, radius, false));
            box_blur_scalar_with_scratch(b, blur_s1, w, h, radius, false);
            let _ = h1.join();
        });
        did_par_ab = true;
    }
    if !did_par_ab {
        box_blur_scalar_with_scratch(a, blur_s0, w, h, radius, false);
        box_blur_scalar_with_scratch(b, blur_s0, w, h, radius, false);
    }
    gf_workers
}

#[allow(clippy::too_many_arguments)]
pub(super) fn guided_filter_self_blend_with_scratch(
    y: &mut [f32],
    mean_i: &mut [f32],
    mean_ii: &mut [f32],
    blur_s0: &mut [f32],
    blur_s1: &mut [f32],
    w: u32,
    h: u32,
    radius: u32,
    epsilon: f32,
    blend: f32,
) {
    let n = (w as usize) * (h as usize);
    let gf_workers = guided_filter_self_ab_with_scratch(
        y, mean_i, mean_ii, blur_s0, blur_s1, w, h, radius, epsilon,
    );
    let a = mean_ii;
    let b = mean_i;

    if gf_workers > 1 {
        let chunk = n.div_ceil(gf_workers);
        std::thread::scope(|scope| {
            for ((yc, ac), bc) in y
                .chunks_mut(chunk)
                .zip(a.chunks(chunk))
                .zip(b.chunks(chunk))
            {
                scope.spawn(move || crate::simd::guided_apply_slice(yc, ac, bc, blend));
            }
        });
    } else {
        crate::simd::guided_apply_slice(y, a, b, blend);
    }
}

/// **降噪**（专家路线：自引导滤波 + √Linear 感知映射 + 亮色分离）。
pub fn denoise(buffer: &mut Buffer, luminance: f32, detail: f32, color: f32) {
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 {
        return;
    }
    let luminance = luminance.clamp(0.0, 1.0);
    let detail = detail.clamp(0.0, 1.0);
    let color = color.clamp(0.0, 1.0);
    if luminance == 0.0 && color == 0.0 {
        return;
    }
    let (wu, hu) = (w as usize, h as usize);
    let n = wu * hu;
    // Lease 7 planes (y, cb, cr, mean_i, mean_ii, blur_s0, blur_s1) from one thread-local pool
    // without clearing/zeroing on warm calls, avoiding ~91 MB of memset(0) + worker OS allocs.
    thread_local! {
        static DENOISE_YCBCR_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut ycbcr_vec = DENOISE_YCBCR_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if ycbcr_vec.len() < n * 7 {
        ycbcr_vec.resize(n * 7, 0.0);
    }
    struct DenoiseYcbcrGuard(Vec<f32>);
    impl Drop for DenoiseYcbcrGuard {
        fn drop(&mut self) {
            let v = std::mem::take(&mut self.0);
            if v.capacity() <= 32 * 1024 * 1024 {
                DENOISE_YCBCR_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut ycbcr_guard = DenoiseYcbcrGuard(ycbcr_vec);
    let (ycbcr_planes, gf_planes) = ycbcr_guard.0[..n * 7].split_at_mut(n * 3);
    let (y, cb_cr) = ycbcr_planes.split_at_mut(n);
    let (cb, cr) = cb_cr.split_at_mut(n);
    let (mean_pair, blur_pair) = gf_planes.split_at_mut(n * 2);
    let (mean_i, mean_ii) = mean_pair.split_at_mut(n);
    let (blur_s0, blur_s1) = blur_pair.split_at_mut(n);

    // Fused RGBA -> √Linear -> YCbCr encode (eliminates r, g, b, alpha intermediate buffers).
    let encode_chunk = |src: &[f32], y_dst: &mut [f32], cb_dst: &mut [f32], cr_dst: &mut [f32]| {
        crate::simd::denoise_rgba_to_ycbcr_row(src, y_dst, cb_dst, cr_dst);
    };

    #[allow(unused_mut, unused_assignments)]
    let mut did_parallel_encode = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        did_parallel_encode = {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && n >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(h, workers);
                if bands.len() > 1 {
                    let src_all = buffer.pixels();
                    let mut rest_y = &mut *y;
                    let mut rest_cb = &mut *cb;
                    let mut rest_cr = &mut *cr;
                    let mut jobs = Vec::with_capacity(bands.len());
                    for &(y0, band_rows) in &bands {
                        let count = band_rows as usize * wu;
                        let src_slice =
                            &src_all[y0 as usize * wu * 4..(y0 as usize * wu + count) * 4];
                        let (yh, yt) = rest_y.split_at_mut(count);
                        let (cbh, cbt) = rest_cb.split_at_mut(count);
                        let (crh, crt) = rest_cr.split_at_mut(count);
                        jobs.push((src_slice, yh, cbh, crh));
                        rest_y = yt;
                        rest_cb = cbt;
                        rest_cr = crt;
                    }
                    let enc_ref = &encode_chunk;
                    std::thread::scope(|scope| {
                        for (s, ys, cbs, crs) in jobs {
                            scope.spawn(move || enc_ref(s, ys, cbs, crs));
                        }
                    });
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
    }

    if !did_parallel_encode {
        encode_chunk(buffer.pixels(), y, cb, cr);
    }

    let chroma_r = (color * 12.0).round() as u32;
    let luma_r = (1.0 + detail * 8.0).round() as u32;
    let epsilon = 1e-4 + luminance * 5e-3;

    // Run balanced 2-way parallel phases reusing pre-leased blur_s0/blur_s1 (zero OS allocs, zero oversubscription).
    if luminance > 0.0 {
        guided_filter_self_blend_with_scratch(
            y, mean_i, mean_ii, blur_s0, blur_s1, w, h, luma_r, epsilon, luminance,
        );
    }
    if chroma_r > 0 {
        #[allow(unused_mut, unused_assignments)]
        let mut did_par_chroma = false;
        #[cfg(not(target_arch = "wasm32"))]
        if n >= crate::rows::PARALLEL_MIN_PIXELS && crate::render::workers(None) > 1 {
            std::thread::scope(|scope| {
                let h_cb = scope
                    .spawn(|| box_blur_scalar_with_scratch(cb, blur_s0, w, h, chroma_r, false));
                box_blur_scalar_with_scratch(cr, blur_s1, w, h, chroma_r, false);
                let _ = h_cb.join();
            });
            did_par_chroma = true;
        }
        if !did_par_chroma {
            box_blur_scalar_with_scratch(cb, blur_s0, w, h, chroma_r, false);
            box_blur_scalar_with_scratch(cr, blur_s0, w, h, chroma_r, false);
        }
    }

    // Parallel YCbCr -> Linear RGBA decode (alpha preserved in-place from buffer.pixels()).
    let y_ref: &[f32] = &*y;
    let cb_ref: &[f32] = &*cb;
    let cr_ref: &[f32] = &*cr;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        let start = y0 * wu;
        let len = band.len() / 4;
        crate::simd::denoise_ycbcr_to_rgba_row(
            &y_ref[start..start + len],
            &cb_ref[start..start + len],
            &cr_ref[start..start + len],
            band,
        );
    });
}

pub(super) fn estimate_air_from_buffer(buffer: &Buffer) -> [f32; 3] {
    const BINS: usize = 512;
    const SCALE: f32 = (BINS - 1) as f32;
    let accumulate_slice =
        |pixels: &[f32]| -> ([u64; BINS], [f64; BINS], [f64; BINS], [f64; BINS], u64) {
            let mut hist = [0u64; BINS];
            let mut sum_r = [0.0f64; BINS];
            let mut sum_g = [0.0f64; BINS];
            let mut sum_b = [0.0f64; BINS];
            let mut total = 0u64;
            for pixel in pixels.chunks_exact(4) {
                let alpha = pixel[3];
                if alpha <= 0.0 {
                    continue;
                }
                let (r, g, b) = if alpha == 1.0 {
                    (pixel[0], pixel[1], pixel[2])
                } else {
                    let inv_a = 1.0 / alpha;
                    (pixel[0] * inv_a, pixel[1] * inv_a, pixel[2] * inv_a)
                };
                let dark = r.min(g).min(b).clamp(0.0, 1.0);
                let bin = ((dark * SCALE) as usize).min(BINS - 1);
                hist[bin] += 1;
                sum_r[bin] += f64::from(r);
                sum_g[bin] += f64::from(g);
                sum_b[bin] += f64::from(b);
                total += 1;
            }
            (hist, sum_r, sum_g, sum_b, total)
        };
    let pixels = buffer.pixels();
    let n_px = pixels.len() / 4;
    let (mut hist, mut sum_r, mut sum_g, mut sum_b, mut total) = (
        [0u64; BINS],
        [0.0f64; BINS],
        [0.0f64; BINS],
        [0.0f64; BINS],
        0u64,
    );
    #[allow(unused_mut, unused_assignments)]
    let mut did_par = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && n_px >= crate::rows::PARALLEL_MIN_PIXELS {
            let chunk_floats = n_px.div_ceil(workers) * 4;
            let partials: Option<Vec<_>> = std::thread::scope(|scope| {
                let handles: Vec<_> = pixels
                    .chunks(chunk_floats)
                    .map(|slice| scope.spawn(move || accumulate_slice(slice)))
                    .collect();
                handles.into_iter().map(|h| h.join().ok()).collect()
            });
            if let Some(partials) = partials {
                for (ph, pr, pg, pb, pt) in partials {
                    total += pt;
                    for i in 0..BINS {
                        hist[i] += ph[i];
                        sum_r[i] += pr[i];
                        sum_g[i] += pg[i];
                        sum_b[i] += pb[i];
                    }
                }
                did_par = true;
            }
        }
    }
    if !did_par {
        let res = accumulate_slice(pixels);
        hist = res.0;
        sum_r = res.1;
        sum_g = res.2;
        sum_b = res.3;
        total = res.4;
    }
    if total == 0 {
        return [0.95, 0.95, 0.95];
    }
    let need = ((total as f64 * 0.001).ceil() as u64).max(1);
    let mut acc = 0u64;
    let mut ar = 0.0f64;
    let mut ag = 0.0f64;
    let mut ab = 0.0f64;
    for bin in (0..BINS).rev() {
        let c = hist[bin];
        if c > 0 {
            acc += c;
            ar += sum_r[bin];
            ag += sum_g[bin];
            ab += sum_b[bin];
            if acc >= need {
                break;
            }
        }
    }
    if acc == 0 {
        return [0.95, 0.95, 0.95];
    }
    let scale = 1.0 / acc as f64;
    let air = [
        (ar * scale) as f32,
        (ag * scale) as f32,
        (ab * scale) as f32,
    ]
    .map(|v| v.clamp(0.05, 1.0));
    damp_air_chromaticity(air)
}

/// **去雾调整（Presence）**：`amount` −1..1，0 = 逐位恒等 ✓。
pub fn dehaze_adjustment(buffer: &mut Buffer, amount: f32) {
    let amount = amount.clamp(-1.0, 1.0);
    if amount == 0.0 {
        return;
    }
    let air = estimate_air_from_buffer(buffer);
    if amount > 0.0 {
        dehaze(buffer, air, amount * 0.95, 0.1);
    } else {
        let haze = -amount * 0.6;
        for_each_straight_color(buffer, |color| {
            for (channel, slot) in color.iter_mut().enumerate() {
                *slot = (*slot * (1.0 - haze) + air[channel] * haze).clamp(0.0, 1.0);
            }
        });
    }
}

pub(super) fn guided_detail_adjust(
    buffer: &mut Buffer,
    amount: f32,
    radius: u32,
    epsilon: f32,
    midtone_weighted: bool,
) {
    let amount = amount.clamp(-1.0, 1.0);
    if amount == 0.0 {
        return;
    }
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 {
        return;
    }
    let (wu, hu) = (w as usize, h as usize);
    let n = wu * hu;
    // 5 平面零 memset 缓冲池：(luma, mean_i/b, mean_ii/a, blur_s0, blur_s1)，
    // 直接把导向滤波系数 (mean_a, mean_b) 融进最终应用核，省去 base 拷贝与 guided_apply 整帧写回。
    thread_local! {
        static GUIDED_DETAIL_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut scratch = GUIDED_DETAIL_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if scratch.len() < n * 5 {
        scratch.resize(n * 5, 0.0);
    }
    struct GuidedDetailScratchGuard(Vec<f32>);
    impl Drop for GuidedDetailScratchGuard {
        fn drop(&mut self) {
            let v = std::mem::take(&mut self.0);
            if v.capacity() <= 30 * 1024 * 1024 {
                GUIDED_DETAIL_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut scratch_guard = GuidedDetailScratchGuard(scratch);
    let (luma, gf_planes) = scratch_guard.0[..n * 5].split_at_mut(n);
    let (mean_pair, blur_pair) = gf_planes.split_at_mut(n * 2);
    let (mean_i, mean_ii) = mean_pair.split_at_mut(n);
    let (blur_s0, blur_s1) = blur_pair.split_at_mut(n);

    let extract_luma = |src: &[f32], dst: &mut [f32]| {
        crate::simd::extract_srgb_luma_row(src, dst);
    };
    #[allow(unused_mut, unused_assignments)]
    let mut did_parallel_luma = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        did_parallel_luma = {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && n >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(h, workers);
                if bands.len() > 1 {
                    let src_all = buffer.pixels();
                    let mut rest = &mut *luma;
                    let mut jobs = Vec::with_capacity(bands.len());
                    for &(y0, band_rows) in &bands {
                        let count = band_rows as usize * wu;
                        let src_slice =
                            &src_all[y0 as usize * wu * 4..(y0 as usize * wu + count) * 4];
                        let (head, tail) = rest.split_at_mut(count);
                        jobs.push((src_slice, head));
                        rest = tail;
                    }
                    let ext_ref = &extract_luma;
                    std::thread::scope(|scope| {
                        for (src_slice, dst_slice) in jobs {
                            scope.spawn(move || ext_ref(src_slice, dst_slice));
                        }
                    });
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
    }
    if !did_parallel_luma {
        extract_luma(buffer.pixels(), luma);
    }

    guided_filter_self_ab_with_scratch(
        luma, mean_i, mean_ii, blur_s0, blur_s1, w, h, radius, epsilon,
    );

    let luma_ref: &[f32] = luma;
    let mean_a_ref: &[f32] = mean_ii;
    let mean_b_ref: &[f32] = mean_i;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        let start = y0 * wu;
        let count = band.len() / 4;
        crate::simd::guided_detail_apply_ab_row(
            band,
            &luma_ref[start..start + count],
            &mean_a_ref[start..start + count],
            &mean_b_ref[start..start + count],
            amount,
            midtone_weighted,
        );
    });
}

/// **局部对比调整（Presence Clarity）**：`amount` −1..1，0 = 逐位恒等 ✓。
pub fn clarity_adjustment(buffer: &mut Buffer, amount: f32) {
    guided_detail_adjust(buffer, amount, 16, 0.005, true);
}

/// **纹理调整（Presence Texture）**：`amount` −1..1，0 = 逐位恒等 ✓。
pub fn texture_adjustment(buffer: &mut Buffer, amount: f32) {
    guided_detail_adjust(buffer, amount, 3, 0.001, false);
}

/// 可分离方框模糊（`passes` 趟近似高斯；边缘按 clamp 复制）。
pub fn box_blur(buffer: &mut Buffer, radius: u32, passes: u32) {
    let radius = clamp_blur_radius(radius);
    let passes = clamp_blur_passes(passes);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    #[cfg(feature = "gpu")]
    if radius <= 64 {
        let total_px = w.saturating_mul(h);
        if let Some(gpu) = crate::filter::spatial_blur_gpu_cache()
            .get_or_init(|| yanshi_gpu::spatial_blur::SpatialBlurGpu::new().ok())
        {
            let (bw, bh) = (buffer.width(), buffer.height());
            if total_px >= yanshi_gpu::spatial_blur::spatial_blur_min_pixels(gpu.device_class())
                && gpu
                    .apply_box_blur(buffer.pixels_mut(), bw, bh, radius, passes)
                    .is_ok()
            {
                return;
            }
        }
    }
    let Some((mut cur_y0, mut cur_y1)) = nonzero_row_span(buffer.pixels(), w * 4, h) else {
        return;
    };
    thread_local! {
        static BOX_BLUR_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let r = radius as usize;
    let snapshot = BOX_BLUR_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    struct BoxBlurScratchGuard(Vec<f32>);
    impl Drop for BoxBlurScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                BOX_BLUR_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let row_len = w * 4;
    let total_floats = h * row_len;
    let mut snapshot_guard = BoxBlurScratchGuard(snapshot);
    if snapshot_guard.0.len() != total_floats {
        snapshot_guard.0.resize(total_floats, 0.0);
    }
    let inv_window = 1.0f32 / (radius * 2 + 1) as f32;
    let radius_i64 = radius as i64;
    for _ in 0..passes {
        let h_y0 = cur_y0;
        let h_y1 = cur_y1 + 1;
        let next_y0 = cur_y0.saturating_sub(r);
        let next_y1 = (cur_y1 + r).min(h - 1);
        let v_y0 = next_y0;
        let v_y1 = next_y1 + 1;
        // Zero only the vertical margin rows outside [h_y0, h_y1) that vertical pass can read.
        if h_y0 > 0 {
            let z0 = v_y0.saturating_sub(r);
            snapshot_guard.0[z0 * row_len..h_y0 * row_len].fill(0.0);
        }
        if h_y1 < h {
            let z1 = (v_y1 + r).min(h);
            snapshot_guard.0[h_y1 * row_len..z1 * row_len].fill(0.0);
        }
        // Pass 1: horizontal blur directly buffer -> snapshot (zero full-frame / per-row copy).
        {
            let src_all: &[f32] = buffer.pixels();
            parallel_row_bands(
                &mut snapshot_guard.0[h_y0 * row_len..h_y1 * row_len],
                w,
                h_y1 - h_y0,
                |rel_y, out_band| {
                    let src_off = (h_y0 + rel_y) * row_len;
                    blur_horizontal_band_into(
                        out_band,
                        &src_all[src_off..src_off + out_band.len()],
                        w,
                        radius,
                    );
                },
            );
        }
        // Pass 2: vertical blur directly snapshot -> buffer.
        #[allow(unused_mut, unused_assignments)]
        let mut workers = 1usize;
        #[cfg(not(target_arch = "wasm32"))]
        if w * (v_y1 - v_y0) >= crate::rows::PARALLEL_MIN_PIXELS {
            workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        }
        crate::simd::blur_vertical_strips(
            buffer.pixels_mut(),
            &snapshot_guard.0,
            row_len,
            h,
            v_y0,
            v_y1,
            radius_i64,
            inv_window,
            workers,
        );
        cur_y0 = next_y0;
        cur_y1 = next_y1;
    }
}

pub(super) fn clamp_blur_radius(radius: u32) -> u32 {
    radius.min(MAX_BLUR_RADIUS)
}

pub(super) fn clamp_blur_passes(passes: u32) -> u32 {
    passes.clamp(1, MAX_BLUR_PASSES)
}

/// 高斯模糊（按 `sigma` 生成一维核，可分离；核为确定性浮点权重）。
pub fn gaussian_blur(buffer: &mut Buffer, sigma: f32) {
    if sigma <= 0.0 {
        return;
    }
    let sigma = sigma.min(MAX_BLUR_SIGMA);
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    {
        let count = (buffer.width() as usize).saturating_mul(buffer.height() as usize);
        let min_pixels = match crate::buffer::quantizer_device_class() {
            Some(class) => gpu_blur_min_pixels(class),
            None => GPU_BLUR_MIN_PIXELS,
        };
        if count >= min_pixels {
            if let Some(out) = try_gpu_gaussian_blur(buffer, sigma) {
                buffer.pixels_mut().copy_from_slice(&out);
                return;
            }
        }
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w == 0 || h == 0 {
        return;
    }
    let Some((nz_y0, nz_y1)) = nonzero_row_span(buffer.pixels(), w * 4, h) else {
        return;
    };
    let radius = (sigma * 3.0).ceil().max(1.0) as i32;
    let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
    let mut sum = 0.0f32;
    for offset in -radius..=radius {
        let value = libm::expf(-((offset * offset) as f32) / (2.0 * sigma * sigma));
        kernel.push(value);
        sum += value;
    }
    for weight in kernel.iter_mut() {
        *weight /= sum;
    }
    let v_y0 = nz_y0.saturating_sub(radius as usize);
    let v_y1 = (nz_y1 + 1 + radius as usize).min(h);
    convolve_separable_ranges(buffer, &kernel, radius, nz_y0, nz_y1 + 1, v_y0, v_y1);
}

/// 对显示编码 RGBA8 缓冲施加高斯模糊（期 4 D1，频率分离的低频层用）。
pub fn gaussian_blur_rgba8(pixels: &[u8], width: u32, height: u32, sigma: f32) -> Vec<u8> {
    let count = (width as usize).saturating_mul(height as usize);
    assert_eq!(
        pixels.len(),
        count * 4,
        "gaussian_blur_rgba8 输入长度必须是 width × height × 4"
    );
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let (w, h) = (width as usize, height as usize);
    let row_len = w * 4;
    thread_local! {
        static GAUSS_RGBA8_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut scratch = GAUSS_RGBA8_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if scratch.len() != count * 4 {
        scratch.resize(count * 4, 0.0);
    }
    let mut buffer = Buffer::from_f32_vec(0, 0, width, height, scratch)
        .expect("gaussian_blur_rgba8 scratch len");
    parallel_row_bands(buffer.pixels_mut(), w, h, |rel_y, dst_band| {
        let src_band = &pixels[rel_y * row_len..rel_y * row_len + dst_band.len()];
        crate::simd::rgba8_to_premul_f32_row(src_band, dst_band);
    });
    gaussian_blur(&mut buffer, sigma);
    let mut out = vec![0u8; count * 4];
    let src_f32 = buffer.pixels();
    let convert_out = |row_start: usize, rows: usize, dst_band: &mut [u8]| {
        let src_band = &src_f32[row_start * row_len..(row_start + rows) * row_len];
        crate::simd::premul_f32_to_rgba8_row(src_band, dst_band);
    };
    let mut par_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && count >= crate::rows::PARALLEL_MIN_PIXELS {
            crate::rows::for_each_band_mut(h, row_len, workers, &mut out, convert_out);
            par_done = true;
        }
    }
    if !par_done {
        convert_out(0, h, &mut out);
    }
    let recycled = buffer.into_pixels();
    if recycled.capacity() <= 16 * 1024 * 1024 {
        GAUSS_RGBA8_SCRATCH.with(|c| *c.borrow_mut() = recycled);
    }
    out
}

#[inline]
pub(super) fn blur_horizontal_border_init(
    src_row: &[f32],
    out_row: &mut [f32],
    width: usize,
    r_i64: i64,
    last: i64,
    inner_start: usize,
    inv_window: f32,
) -> [f32; 4] {
    let mut acc = [0.0f32; 4];
    for offset in -r_i64..=r_i64 {
        let base = (offset.clamp(0, last) as usize) * 4;
        acc[0] += src_row[base];
        acc[1] += src_row[base + 1];
        acc[2] += src_row[base + 2];
        acc[3] += src_row[base + 3];
    }
    for x in 0..inner_start {
        let dst = x * 4;
        out_row[dst] = acc[0] * inv_window;
        out_row[dst + 1] = acc[1] * inv_window;
        out_row[dst + 2] = acc[2] * inv_window;
        out_row[dst + 3] = acc[3] * inv_window;
        if x + 1 < width {
            let leave = ((x as i64 - r_i64).clamp(0, last) as usize) * 4;
            let enter = ((x as i64 + r_i64 + 1).clamp(0, last) as usize) * 4;
            acc[0] += src_row[enter] - src_row[leave];
            acc[1] += src_row[enter + 1] - src_row[leave + 1];
            acc[2] += src_row[enter + 2] - src_row[leave + 2];
            acc[3] += src_row[enter + 3] - src_row[leave + 3];
        }
    }
    acc
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn blur_horizontal_border_tail(
    src_row: &[f32],
    out_row: &mut [f32],
    mut acc: [f32; 4],
    width: usize,
    r_i64: i64,
    last: i64,
    inner_end: usize,
    inv_window: f32,
) {
    for x in inner_end..width {
        let dst = x * 4;
        out_row[dst] = acc[0] * inv_window;
        out_row[dst + 1] = acc[1] * inv_window;
        out_row[dst + 2] = acc[2] * inv_window;
        out_row[dst + 3] = acc[3] * inv_window;
        if x + 1 < width {
            let leave = ((x as i64 - r_i64).clamp(0, last) as usize) * 4;
            let enter = ((x as i64 + r_i64 + 1).clamp(0, last) as usize) * 4;
            acc[0] += src_row[enter] - src_row[leave];
            acc[1] += src_row[enter + 1] - src_row[leave + 1];
            acc[2] += src_row[enter + 2] - src_row[leave + 2];
            acc[3] += src_row[enter + 3] - src_row[leave + 3];
        }
    }
}

pub(super) fn blur_horizontal_band_into(
    out_band: &mut [f32],
    src_band: &[f32],
    width: usize,
    radius: u32,
) {
    let row_len = width * 4;
    let rows = out_band.len() / row_len;
    let inv_window = 1.0f32 / (radius * 2 + 1) as f32;
    let r = radius as usize;
    let r_i64 = radius as i64;
    let last = width as i64 - 1;
    let inner_start = r.min(width);
    let inner_end = width.saturating_sub(r + 1).max(inner_start);

    let mut ry = 0usize;
    while ry + 4 <= rows {
        let s0 = &src_band[ry * row_len..(ry + 1) * row_len];
        let s1 = &src_band[(ry + 1) * row_len..(ry + 2) * row_len];
        let s2 = &src_band[(ry + 2) * row_len..(ry + 3) * row_len];
        let s3 = &src_band[(ry + 3) * row_len..(ry + 4) * row_len];
        let chunk = &mut out_band[ry * row_len..(ry + 4) * row_len];
        let (d0, rest) = chunk.split_at_mut(row_len);
        let (d1, rest) = rest.split_at_mut(row_len);
        let (d2, d3) = rest.split_at_mut(row_len);

        let mut a0 =
            blur_horizontal_border_init(s0, d0, width, r_i64, last, inner_start, inv_window);
        let mut a1 =
            blur_horizontal_border_init(s1, d1, width, r_i64, last, inner_start, inv_window);
        let mut a2 =
            blur_horizontal_border_init(s2, d2, width, r_i64, last, inner_start, inv_window);
        let mut a3 =
            blur_horizontal_border_init(s3, d3, width, r_i64, last, inner_start, inv_window);

        crate::simd::blur_horizontal_4rows_interior(
            s0,
            s1,
            s2,
            s3,
            d0,
            d1,
            d2,
            d3,
            &mut a0,
            &mut a1,
            &mut a2,
            &mut a3,
            inner_start,
            inner_end,
            r,
            inv_window,
        );

        blur_horizontal_border_tail(s0, d0, a0, width, r_i64, last, inner_end, inv_window);
        blur_horizontal_border_tail(s1, d1, a1, width, r_i64, last, inner_end, inv_window);
        blur_horizontal_border_tail(s2, d2, a2, width, r_i64, last, inner_end, inv_window);
        blur_horizontal_border_tail(s3, d3, a3, width, r_i64, last, inner_end, inv_window);
        ry += 4;
    }
    while ry < rows {
        let s = &src_band[ry * row_len..(ry + 1) * row_len];
        let d = &mut out_band[ry * row_len..(ry + 1) * row_len];
        let mut acc =
            blur_horizontal_border_init(s, d, width, r_i64, last, inner_start, inv_window);
        crate::simd::blur_horizontal_interior(
            s,
            d,
            &mut acc,
            inner_start,
            inner_end,
            r,
            inv_window,
        );
        blur_horizontal_border_tail(s, d, acc, width, r_i64, last, inner_end, inv_window);
        ry += 1;
    }
}

#[cfg(test)]
pub(super) fn convolve_horizontal_serial(buffer: &mut Buffer, kernel: &[f32], radius: i32) {
    let width = buffer.width() as usize;
    if width == 0 || buffer.height() == 0 {
        return;
    }
    convolve_horizontal_band(buffer.pixels_mut(), width, kernel, radius);
}

pub(super) fn convolve_horizontal_row_into(
    out_row: &mut [f32],
    src_row: &[f32],
    width: usize,
    kernel: &[f32],
    r_usize: usize,
) {
    let inner_start = r_usize.min(width);
    let inner_end = width.saturating_sub(r_usize).max(inner_start);
    let inner_floats = (inner_end - inner_start) * 4;
    let center_w = kernel[r_usize];
    // Left & right borders: same symmetric accumulation order as the interior.
    for x in (0..inner_start).chain(inner_end..width) {
        let center = &src_row[x * 4..x * 4 + 4];
        let mut acc = [
            center[0] * center_w,
            center[1] * center_w,
            center[2] * center_w,
            center[3] * center_w,
        ];
        for k in 1..=r_usize {
            let weight = kernel[r_usize - k];
            let left = (x as i64 - k as i64).clamp(0, width as i64 - 1) as usize;
            let right = (x as i64 + k as i64).clamp(0, width as i64 - 1) as usize;
            for c in 0..4 {
                acc[c] += (src_row[left * 4 + c] + src_row[right * 4 + c]) * weight;
            }
        }
        out_row[x * 4..x * 4 + 4].copy_from_slice(&acc);
    }
    if inner_floats > 0 {
        crate::simd::convolve_horizontal_interior(
            out_row,
            src_row,
            inner_start * 4,
            inner_floats,
            kernel,
            r_usize,
        );
    }
}

pub(super) fn convolve_horizontal_band_into(
    out_band: &mut [f32],
    src_band: &[f32],
    width: usize,
    kernel: &[f32],
    radius: i32,
) {
    let row_len = width * 4;
    let rows = out_band.len() / row_len;
    let r_usize = radius.max(0) as usize;
    for r in 0..rows {
        let off = r * row_len;
        convolve_horizontal_row_into(
            &mut out_band[off..off + row_len],
            &src_band[off..off + row_len],
            width,
            kernel,
            r_usize,
        );
    }
}

#[cfg(test)]
pub(super) fn convolve_horizontal_band(
    pixels: &mut [f32],
    width: usize,
    kernel: &[f32],
    radius: i32,
) {
    let row_len = width * 4;
    let rows = pixels.len() / row_len;
    let r_usize = radius.max(0) as usize;
    let mut snapshot = vec![0.0f32; row_len];
    for r in 0..rows {
        let off = r * row_len;
        snapshot.copy_from_slice(&pixels[off..off + row_len]);
        convolve_horizontal_row_into(
            &mut pixels[off..off + row_len],
            &snapshot,
            width,
            kernel,
            r_usize,
        );
    }
}

pub(super) fn convolve_separable_ranges(
    buffer: &mut Buffer,
    kernel: &[f32],
    radius: i32,
    h_y0: usize,
    h_y1: usize,
    v_y0: usize,
    v_y1: usize,
) {
    let width = buffer.width() as usize;
    let height = buffer.height() as usize;
    let h_rows = h_y1.saturating_sub(h_y0);
    let v_rows = v_y1.saturating_sub(v_y0);
    if width == 0 || height == 0 || h_rows == 0 || v_rows == 0 {
        return;
    }
    thread_local! {
        static CONVOLVE_V_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let row_len = width * 4;
    let total_floats = height * row_len;
    let mut snap_buf = CONVOLVE_V_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if snap_buf.len() != total_floats {
        snap_buf.resize(total_floats, 0.0);
    }
    struct ConvolveVScratchGuard(Vec<f32>);
    impl Drop for ConvolveVScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                CONVOLVE_V_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut snap_guard = ConvolveVScratchGuard(snap_buf);
    // Rows outside [h_y0, h_y1) in buffer are all zeros; zero the vertical margin in snap_buf.
    if h_y0 > 0 {
        let z0 = v_y0.saturating_sub(radius.max(0) as usize);
        snap_guard.0[z0 * row_len..h_y0 * row_len].fill(0.0);
    }
    if h_y1 < height {
        let z1 = (v_y1 + radius.max(0) as usize).min(height);
        snap_guard.0[h_y1 * row_len..z1 * row_len].fill(0.0);
    }
    // Pass 1: horizontal convolution directly buffer -> snap_buf (zero full-frame copy).
    {
        let src_all: &[f32] = buffer.pixels();
        parallel_row_bands(
            &mut snap_guard.0[h_y0 * row_len..h_y1 * row_len],
            width,
            h_rows,
            |rel_y, out_band| {
                let src_off = (h_y0 + rel_y) * row_len;
                convolve_horizontal_band_into(
                    out_band,
                    &src_all[src_off..src_off + out_band.len()],
                    width,
                    kernel,
                    radius,
                );
            },
        );
    }
    // Pass 2: vertical convolution snap_buf -> buffer.
    let snapshot: &[f32] = &snap_guard.0;
    parallel_row_bands(
        &mut buffer.pixels_mut()[v_y0 * row_len..v_y1 * row_len],
        width,
        v_rows,
        |rel_y, band| {
            convolve_vertical_band(band, snapshot, width, height, v_y0 + rel_y, kernel, radius);
        },
    );
}

#[cfg(test)]
pub(super) fn convolve_vertical_serial(buffer: &mut Buffer, kernel: &[f32], radius: i32) {
    let width = buffer.width() as usize;
    let height = buffer.height() as usize;
    if width == 0 || height == 0 {
        return;
    }
    let snapshot = buffer.pixels().to_vec();
    convolve_vertical_band(
        buffer.pixels_mut(),
        &snapshot,
        width,
        height,
        0,
        kernel,
        radius,
    );
}

pub(super) fn convolve_vertical_band(
    out_pixels: &mut [f32],
    snapshot: &[f32],
    width: usize,
    height: usize,
    row_start: usize,
    kernel: &[f32],
    radius: i32,
) {
    let row_len = width * 4;
    let rows = out_pixels.len() / row_len;
    let r_usize = radius.max(0) as usize;
    for r in 0..rows {
        let y = row_start + r;
        let out_row = &mut out_pixels[r * row_len..(r + 1) * row_len];
        crate::simd::convolve_vertical_row(out_row, snapshot, row_len, height, y, kernel, r_usize);
    }
}

#[cfg(feature = "gpu")]
const GPU_BLUR_MIN_PIXELS: usize = 2_000_000;

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
const GPU_BLUR_MIN_PIXELS_DISCRETE: usize = 307_200;

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[must_use]
pub(super) fn gpu_blur_min_pixels(class: yanshi_gpu::DeviceClass) -> usize {
    match class {
        yanshi_gpu::DeviceClass::Discrete => GPU_BLUR_MIN_PIXELS_DISCRETE,
        _ => GPU_BLUR_MIN_PIXELS,
    }
}

/// **∴ 当前缓存设备的**模糊门槛**✗**（**`None` ＝ 还没有设备 ✓）**（**第 246 轮 ✓；判据用 ✓）
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[doc(hidden)]
#[must_use]
pub fn blur_min_pixels_for_cached_device() -> Option<usize> {
    crate::buffer::quantizer_device_class().map(gpu_blur_min_pixels)
}
#[cfg(all(test, feature = "gpu", not(target_arch = "wasm32")))]
mod blur_threshold_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};

    #[test]
    fn the_blur_threshold_is_per_device_class_and_backed_by_measurement() {
        use yanshi_gpu::DeviceClass;
        assert_eq!(
            gpu_blur_min_pixels(DeviceClass::Discrete),
            307_200,
            "独显档应当是 640×480 ＝ 307 200（**L4 实测过的最小仍赢尺寸 ✓）"
        );
        for class in [
            DeviceClass::Integrated,
            DeviceClass::Virtual,
            DeviceClass::Cpu,
            DeviceClass::Other,
        ] {
            assert_eq!(
                gpu_blur_min_pixels(class),
                GPU_BLUR_MIN_PIXELS,
                "**{class:?}** 没有实测 ⇒ 必须留在保守档（不许把没量过的当收益）"
            );
        }
        assert!(
            GPU_BLUR_MIN_PIXELS_DISCRETE < GPU_BLUR_MIN_PIXELS,
            "独显档必须**严格低于**保守档 ⇒ 否则「分档」等于没做"
        );
    }
}

#[cfg(feature = "gpu")]
const GPU_BLUR_BUDGET_MS: u128 = 150;

#[cfg(feature = "gpu")]
#[must_use]
pub(super) fn gpu_blur_budget_ms() -> u128 {
    std::env::var("YANSHI_GPU_BLUR_BUDGET_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u128>().ok())
        .unwrap_or(GPU_BLUR_BUDGET_MS)
}

#[cfg(feature = "gpu")]
const GPU_BLUR_COOLDOWN_FRAMES: u32 = 60;

#[cfg(feature = "gpu")]
static GPU_BLUR_COOLDOWN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(feature = "gpu")]
static GPU_BLUR_DEGRADES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// **∴ 读取降级次数 ✗** ★
#[cfg(feature = "gpu")]
#[must_use]
pub fn blur_degrade_count() -> usize {
    GPU_BLUR_DEGRADES.load(std::sync::atomic::Ordering::Relaxed)
}

/// **∴ 清零降级计数 ＋ 冷却 ✗**（**判据用 ✓）★
#[cfg(feature = "gpu")]
pub fn reset_blur_degrade() {
    GPU_BLUR_DEGRADES.store(0, std::sync::atomic::Ordering::Relaxed);
    GPU_BLUR_COOLDOWN.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// **∴ 当前是否处于降级期 ✗**（**供判据与诊断 ✓）★
#[cfg(feature = "gpu")]
#[must_use]
pub fn blur_degraded() -> bool {
    GPU_BLUR_COOLDOWN.load(std::sync::atomic::Ordering::Relaxed) > 0
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(super) fn try_gpu_gaussian_blur(buffer: &Buffer, sigma: f32) -> Option<Vec<f32>> {
    let remaining = GPU_BLUR_COOLDOWN.load(std::sync::atomic::Ordering::Relaxed);
    if remaining > 0 {
        GPU_BLUR_COOLDOWN.store(remaining - 1, std::sync::atomic::Ordering::Relaxed);
        return None;
    }
    if !crate::buffer::ensure_quantizer(crate::color::srgb_encode_table()) {
        return None;
    }
    let cache = crate::buffer::quantizer_cache();
    let guard = cache.lock().ok()?;
    let quantizer = guard.as_ref()?;
    let started = crate::probe::ProbeClock::now();
    let out = quantizer.blur_gaussian(buffer.pixels(), buffer.width(), buffer.height(), sigma)?;
    let elapsed_ms = started.elapsed().as_millis();
    if elapsed_ms > gpu_blur_budget_ms() {
        GPU_BLUR_DEGRADES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        GPU_BLUR_COOLDOWN.store(
            GPU_BLUR_COOLDOWN_FRAMES,
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    let width = buffer.width();
    let height = buffer.height();
    let kernel = gaussian_kernel(sigma)?;
    let radius = ((kernel.len() - 1) / 2) as i64;
    let count = (width as usize) * (height as usize);
    let step = 7919usize; // **∴ 质数 ⇒ **∴ 分散 ✓
    let mut sampled = 0usize;
    let mut index = 0usize;
    while sampled < 256 && index < count {
        let x = (index % width as usize) as u32;
        let y = (index / width as usize) as u32;
        let expect = gaussian_pixel_at(buffer.pixels(), width, height, &kernel, radius, x, y);
        let base = (index % count) * 4;
        for c in 0..4 {
            if out[base + c].to_bits() != expect[c].to_bits() {
                BLUR_SENTINEL_FAILURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return None;
            }
        }
        sampled += 1;
        index += step;
    }
    Some(out)
}

static BLUR_SENTINEL_FAILURES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// **∴ 读取抽检失败次数 ✗**（**判据与诊断用 ✓）★
#[must_use]
pub fn blur_sentinel_failures() -> usize {
    BLUR_SENTINEL_FAILURES.load(std::sync::atomic::Ordering::Relaxed)
}

/// **∴ 清零抽检失败计数 ✗**（**判据用 ✓）★
pub fn reset_blur_sentinel_failures() {
    BLUR_SENTINEL_FAILURES.store(0, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(any(feature = "gpu", test))]
#[must_use]
pub(super) fn gaussian_kernel(sigma: f32) -> Option<Vec<f32>> {
    if sigma <= 0.0 {
        return None;
    }
    let radius = (sigma * 3.0).ceil().max(1.0) as i32;
    let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
    let mut sum = 0.0f32;
    for offset in -radius..=radius {
        let value = libm::expf(-((offset * offset) as f32) / (2.0 * sigma * sigma));
        kernel.push(value);
        sum += value;
    }
    for weight in kernel.iter_mut() {
        *weight /= sum;
    }
    Some(kernel)
}

#[cfg(feature = "gpu")]
#[must_use]
pub(super) fn gaussian_pixel_at(
    input: &[f32],
    width: u32,
    height: u32,
    kernel: &[f32],
    radius: i64,
    x: u32,
    y: u32,
) -> [f32; 4] {
    // Mirror the full CPU path bit for bit: separable passes, each in
    // symmetric order (center * w0, then (clamped pair sum) * w_k for
    // k = 1..=radius). A plain kernel-order sum differs in float
    // association and would make the sentinel reject every GPU result.
    let r = radius as usize;
    let center_w = kernel[r];
    let horizontal = |sy: u32| {
        let base = ((sy * width + x) * 4) as usize;
        let mut row = [
            input[base] * center_w,
            input[base + 1] * center_w,
            input[base + 2] * center_w,
            input[base + 3] * center_w,
        ];
        for k in 1..=r {
            let weight = kernel[r - k];
            let left = (x as i64 - k as i64).clamp(0, width as i64 - 1) as u32;
            let right = (x as i64 + k as i64).clamp(0, width as i64 - 1) as u32;
            let lb = ((sy * width + left) * 4) as usize;
            let rb = ((sy * width + right) * 4) as usize;
            for c in 0..4 {
                row[c] += (input[lb + c] + input[rb + c]) * weight;
            }
        }
        row
    };
    let center = horizontal(y);
    let mut acc = [
        center[0] * center_w,
        center[1] * center_w,
        center[2] * center_w,
        center[3] * center_w,
    ];
    for k in 1..=r {
        let weight = kernel[r - k];
        let top = horizontal((y as i64 - k as i64).clamp(0, height as i64 - 1) as u32);
        let bottom = horizontal((y as i64 + k as i64).clamp(0, height as i64 - 1) as u32);
        for c in 0..4 {
            acc[c] += (top[c] + bottom[c]) * weight;
        }
    }
    acc
}

#[cfg(all(test, feature = "gpu"))]
mod sentinel_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};

    #[test]
    fn the_sentinel_reference_matches_the_full_cpu_path() {
        let (w, h) = (48u32, 32u32);
        for &sigma in &[1.0f32, 2.0, 4.0] {
            let mut cpu = Buffer::new(0, 0, w, h);
            {
                let mut st = 0x5E17_1E01u32 | 1;
                for px in cpu.pixels_mut().chunks_exact_mut(4) {
                    st = st.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let a = ((st >> 9) & 0xff) as f32 / 255.0;
                    let b = ((st >> 17) & 0xff) as f32 / 255.0;
                    px.copy_from_slice(&[a * b, a * (1.0 - b), a * 0.5, a]);
                }
            }
            let input = cpu.pixels().to_vec();
            gaussian_blur(&mut cpu, sigma);
            let kernel = gaussian_kernel(sigma).expect("核必须能生成");
            let radius = ((kernel.len() - 1) / 2) as i64;
            let mut diff = 0usize;
            for y in 0..h {
                for x in 0..w {
                    let expect = gaussian_pixel_at(&input, w, h, &kernel, radius, x, y);
                    let got = cpu.pixel(x, y);
                    for c in 0..4 {
                        if expect[c].to_bits() != got[c].to_bits() {
                            diff += 1;
                        }
                    }
                }
            }
            println!("  ★ sigma={sigma} 单点重算 vs 整帧：逐位差异 {diff}");
            assert_eq!(
                diff, 0,
                "单点重算必须与整帧 CPU 路径逐位相同（sigma={sigma}）"
            );
        }
    }
}
