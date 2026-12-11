use std::time::Instant;
use yanshi_core::Bbox;
use yanshi_core::Selection;
use yanshi_render::blend::BlendMode;
use yanshi_render::brush::draw_stamp;
use yanshi_render::buffer::Buffer;
use yanshi_render::filter::{
    black_and_white_with_ranges, brightness_contrast, clarity_adjustment, color_balance, color_lut,
    curves, dehaze, denoise, edge_detect, estimate_atmospheric_light, film_grain, gaussian_blur,
    gaussian_blur_rgba8, glow, gradient_map, high_pass, hsl_with_ranges, lens_correction, levels,
    motion_blur, pixelate, radial_blur, relief, relief_with_height_source, selective_color,
    shadows_highlights, sharpen, split_toning, vignette, HeightSource, HslRangeOffset,
};
use yanshi_render::geometry::{
    ellipse_coverage_clipped, polygon_coverage_clipped, rings_coverage_clipped,
};
use yanshi_render::histogram::histogram_rgba8;
use yanshi_render::path::FillRule;
use yanshi_render::png::{decode_png, encode_png};
use yanshi_render::selection::CompiledMask;
use yanshi_render::thumb::{Thumb, ThumbKind};

fn fill_buf(buf: &mut Buffer, seed: u32) {
    let mut st = seed | 1;
    for px in buf.pixels_mut().chunks_exact_mut(4) {
        st = st.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let a = ((st >> 9) & 0xff) as f32 / 255.0;
        let b = ((st >> 17) & 0xff) as f32 / 255.0;
        px.copy_from_slice(&[a * b, a * (1.0 - b), a * 0.5, a]);
    }
}

fn fill_rgba8(w: u32, h: u32, seed: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut st = seed | 1;
    for (i, px) in out.chunks_exact_mut(4).enumerate() {
        st = st.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let x = (i % w as usize) as u8;
        let y = (i / w as usize) as u8;
        px[0] = x.wrapping_add((st >> 24) as u8 & 0x0f);
        px[1] = y.wrapping_add((st >> 16) as u8 & 0x0f);
        px[2] = x.wrapping_add(y);
        px[3] = 255;
    }
    out
}

fn measure_min_ms<F: FnMut()>(rounds: usize, mut f: F) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..rounds {
        let t = Instant::now();
        f();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if ms < best {
            best = ms;
        }
    }
    best
}

#[test]
#[ignore = "基准：用 cargo test --release --test pipeline_hotspots_bench -- --ignored --nocapture 显式运行"]
fn pipeline_hotspots_benchmark() {
    // 1. Thumb downsampling: 1600x1600 -> 256x256
    let mut src_thumb = Buffer::new(0, 0, 1600, 1600);
    fill_buf(&mut src_thumb, 0x1234_5678);
    let doc_box = Bbox::new(0.0, 0.0, 1600.0, 1600.0);
    let mut thumb = Thumb::new(ThumbKind::Doc256);
    let thumb_ms = measure_min_ms(5, || {
        thumb.update_full(&src_thumb, doc_box);
        std::hint::black_box(&thumb.rgba8);
    });
    println!("BENCH thumb_update_full_1600_to_256: {thumb_ms:.2} ms");

    // 2. PNG decode: 2048x2048 RGBA
    let rgba = fill_rgba8(2048, 2048, 0xABCD_1234);
    let png_bytes = encode_png(2048, 2048, &rgba).expect("encode_png");
    let png_ms = measure_min_ms(5, || {
        let decoded = decode_png(&png_bytes).expect("decode_png");
        std::hint::black_box(decoded);
    });
    println!("BENCH png_decode_2048x2048: {png_ms:.2} ms");

    // 3. Denoise: 1024x1024 & 1920x1080
    let mut base_1k = Buffer::new(0, 0, 1024, 1024);
    fill_buf(&mut base_1k, 0xDEAD_BEEF);
    let denoise_1k_ms = measure_min_ms(5, || {
        let mut buf = base_1k.clone();
        denoise(&mut buf, 0.6, 0.5, 0.5);
        std::hint::black_box(&buf);
    });
    println!("BENCH denoise_1024x1024: {denoise_1k_ms:.2} ms");

    let mut base_1080p = Buffer::new(0, 0, 1920, 1080);
    fill_buf(&mut base_1080p, 0xCAFE_BABE);
    let denoise_1080p_ms = measure_min_ms(3, || {
        let mut buf = base_1080p.clone();
        denoise(&mut buf, 0.6, 0.5, 0.5);
        std::hint::black_box(&buf);
    });
    println!("BENCH denoise_1920x1080: {denoise_1080p_ms:.2} ms");

    // 4. Dehaze: 1920x1080
    let dehaze_ms = measure_min_ms(3, || {
        let mut buf = base_1080p.clone();
        dehaze(&mut buf, [0.9, 0.92, 0.95], 0.85, 0.1);
        std::hint::black_box(&buf);
    });
    println!("BENCH dehaze_1920x1080: {dehaze_ms:.2} ms");

    // 5. Ellipse coverage: 1024x1024 ss=4
    let clip_1k = Bbox::new(0.0, 0.0, 1024.0, 1024.0);
    let ellipse_box = Bbox::new(12.3, 18.7, 998.4, 985.2);
    let ellipse_ms = measure_min_ms(5, || {
        let cov = ellipse_coverage_clipped(ellipse_box, 4, &clip_1k);
        std::hint::black_box(cov);
    });
    println!("BENCH ellipse_coverage_1024_ss4: {ellipse_ms:.2} ms");

    // 6. Polygon coverage: 64-vertex star on 1024x1024 ss=4
    let mut star = Vec::with_capacity(64);
    for i in 0..64 {
        let angle = (i as f64) * std::f64::consts::TAU / 64.0;
        let r = if i % 2 == 0 { 480.0 } else { 220.0 };
        star.push((512.0 + r * angle.cos(), 512.0 + r * angle.sin()));
    }
    let poly_ms = measure_min_ms(5, || {
        let cov = polygon_coverage_clipped(&star, 4, &clip_1k);
        std::hint::black_box(cov);
    });
    println!("BENCH polygon_coverage_1024_ss4: {poly_ms:.2} ms");

    // 7. Rings coverage (compound path with hole, NonZero, 1024x1024 ss=4)
    let mut inner_ring = Vec::with_capacity(64);
    for i in 0..64 {
        let angle = -(i as f64) * std::f64::consts::TAU / 64.0;
        let r = if i % 2 == 0 { 160.0 } else { 90.0 };
        inner_ring.push((512.0 + r * angle.cos(), 512.0 + r * angle.sin()));
    }
    let rings: [&[(f64, f64)]; 2] = [star.as_slice(), inner_ring.as_slice()];
    let rings_ms = measure_min_ms(5, || {
        let cov = rings_coverage_clipped(&rings, 4, &clip_1k, FillRule::NonZero);
        std::hint::black_box(cov);
    });
    println!("BENCH rings_coverage_1024_nonzero_ss4: {rings_ms:.2} ms");

    // 8. Clarity adjustment (guided_detail_adjust, 1920x1080)
    let clarity_ms = measure_min_ms(3, || {
        let mut buf = base_1080p.clone();
        clarity_adjustment(&mut buf, 0.55);
        std::hint::black_box(&buf);
    });
    println!("BENCH clarity_adjustment_1920x1080: {clarity_ms:.2} ms");

    // 9. fill_coverage (1920x1080 Normal)
    let cov_1080p = ellipse_coverage_clipped(
        Bbox::new(20.0, 20.0, 1880.0, 1040.0),
        4,
        &Bbox::new(0.0, 0.0, 1920.0, 1080.0),
    );
    let fill_cov_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.fill_coverage(&cov_1080p, [0.8, 0.3, 0.2, 0.7], BlendMode::Normal, 0.85);
        std::hint::black_box(&buf);
    });
    println!("BENCH fill_coverage_1920x1080_normal: {fill_cov_ms:.2} ms");

    // 10. CompiledMask::build (feathered 64-vertex star selection on 1024x1024)
    let pts_json: Vec<serde_json::Value> = star
        .iter()
        .map(|&(x, y)| serde_json::json!([x, y]))
        .collect();
    let sel = Selection {
        id: "bench-sel".to_string(),
        shape: serde_json::json!({"kind": "polygon", "points": pts_json}),
        feather: 12.0,
        mode: "new".to_string(),
        invert: false,
        linked_layer: None,
        refined_edges: false,
        blobs: Vec::new(),
        patches: Vec::new(),
        created_by: "bench".to_string(),
        deleted_by: None,
    };
    let mask_ms = measure_min_ms(3, || {
        let m = CompiledMask::build(&sel, 1024, 1024, &|_| None);
        std::hint::black_box(m);
    });
    println!("BENCH compiled_mask_feathered_poly_1024: {mask_ms:.2} ms");

    // 11. histogram_rgba8 (4K 3840x2160)
    let rgba_4k = fill_rgba8(3840, 2160, 0x55AA_1234);
    let hist_ms = measure_min_ms(5, || {
        let h = histogram_rgba8(&rgba_4k);
        std::hint::black_box(h);
    });
    println!("BENCH histogram_rgba8_4k: {hist_ms:.2} ms");

    // 12. pixelate (1920x1080, block=16)
    let pix_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        pixelate(&mut buf, 16);
        std::hint::black_box(&buf);
    });
    println!("BENCH pixelate_1920x1080_b16: {pix_ms:.2} ms");

    // 13. CompiledMask::build (feathered multi-ring Path selection, 1024x1024, nonzero)
    let mut path_rings = Vec::new();
    for (cx, cy, r_out, r_in) in [(360.0, 512.0, 260.0, 120.0), (680.0, 512.0, 240.0, 110.0)] {
        let mut segs = Vec::new();
        let mut start_pt = [0.0, 0.0];
        for i in 0..32 {
            let ang = (i as f64) * std::f64::consts::TAU / 32.0;
            let r = if i % 2 == 0 { r_out } else { r_in };
            let pt = [cx + r * ang.cos(), cy + r * ang.sin()];
            if i == 0 {
                start_pt = pt;
            } else {
                segs.push(serde_json::json!({"op": "L", "to": pt}));
            }
        }
        path_rings.push(serde_json::json!({
            "start": start_pt,
            "closed": true,
            "segments": segs
        }));
    }
    let path_sel = Selection {
        id: "bench-path-sel".to_string(),
        shape: serde_json::json!({"kind": "path", "fill_rule": "nonzero", "subpaths": path_rings}),
        feather: 12.0,
        mode: "new".to_string(),
        invert: false,
        linked_layer: None,
        refined_edges: false,
        blobs: Vec::new(),
        patches: Vec::new(),
        created_by: "bench".to_string(),
        deleted_by: None,
    };
    let path_mask_ms = measure_min_ms(3, || {
        let m = CompiledMask::build(&path_sel, 1024, 1024, &|_| None);
        std::hint::black_box(m);
    });
    println!("BENCH compiled_mask_feathered_path_1024: {path_mask_ms:.2} ms");

    // 14. hsl_with_ranges (1920x1080, 8-range per-channel HSL)
    let mut hsl_ranges = [HslRangeOffset::default(); 8];
    hsl_ranges[0] = HslRangeOffset {
        hue: 12.0,
        saturation: 18.0,
        lightness: -5.0,
    };
    hsl_ranges[3] = HslRangeOffset {
        hue: -15.0,
        saturation: 25.0,
        lightness: 8.0,
    };
    hsl_ranges[5] = HslRangeOffset {
        hue: 8.0,
        saturation: -20.0,
        lightness: 10.0,
    };
    let hsl_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        hsl_with_ranges(&mut buf, 5.0, 1.15, 0.03, &hsl_ranges);
        std::hint::black_box(&buf);
    });
    println!("BENCH hsl_with_ranges_1920x1080: {hsl_ms:.2} ms");

    // 15. color_lut (1920x1080, 33^3 3D LUT)
    let lut_n = 33usize;
    let mut lut_table = Vec::with_capacity(lut_n * lut_n * lut_n * 3);
    for b in 0..lut_n {
        for g in 0..lut_n {
            for r in 0..lut_n {
                lut_table.push((r as f32 / (lut_n - 1) as f32).powf(0.92));
                lut_table.push((g as f32 / (lut_n - 1) as f32).powf(1.03));
                lut_table.push((b as f32 / (lut_n - 1) as f32).powf(1.08));
            }
        }
    }
    let lut_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        color_lut(&mut buf, lut_n as u32, &lut_table);
        std::hint::black_box(&buf);
    });
    println!("BENCH color_lut_33_1920x1080: {lut_ms:.2} ms");

    // 16. fill_coverage_sampled (1920x1080 textured/gradient fill)
    let sampled_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.fill_coverage_sampled(
            &cov_1080p,
            |x, y| {
                let u = (x as f32) * (1.0 / 1920.0);
                let v = (y as f32) * (1.0 / 1080.0);
                [u, v, (1.0 - u) * 0.6, 0.85]
            },
            BlendMode::Normal,
            0.9,
        );
        std::hint::black_box(&buf);
    });
    println!("BENCH fill_coverage_sampled_1920x1080: {sampled_ms:.2} ms");

    // 17. shadows_highlights (1920x1080)
    let sh_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        shadows_highlights(&mut buf, 0.45, -0.35);
        std::hint::black_box(&buf);
    });
    println!("BENCH shadows_highlights_1920x1080: {sh_ms:.2} ms");

    // 18. levels (1920x1080)
    let lvl_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        levels(&mut buf, 0.05, 0.92, 1.18);
        std::hint::black_box(&buf);
    });
    println!("BENCH levels_1920x1080: {lvl_ms:.2} ms");

    // 19. curves RGB (1920x1080, 5 control points)
    let curve_pts = [
        (0.0, 0.0),
        (0.25, 0.18),
        (0.5, 0.54),
        (0.75, 0.84),
        (1.0, 1.0),
    ];
    let crv_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        curves(&mut buf, &curve_pts, "rgb");
        std::hint::black_box(&buf);
    });
    println!("BENCH curves_rgb_1920x1080: {crv_ms:.2} ms");

    // 20. brightness_contrast (1920x1080)
    let bc_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        brightness_contrast(&mut buf, 0.15, 1.25);
        std::hint::black_box(&buf);
    });
    println!("BENCH brightness_contrast_1920x1080: {bc_ms:.2} ms");

    // 21. selective_color (1920x1080)
    let mut sel_ranges = [[0.0f32; 4]; 9];
    sel_ranges[0] = [0.2, -0.1, 0.15, 0.0];
    sel_ranges[4] = [-0.15, 0.1, -0.2, 0.05];
    sel_ranges[7] = [0.05, -0.05, 0.08, 0.0];
    let sc_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        selective_color(&mut buf, &sel_ranges);
        std::hint::black_box(&buf);
    });
    println!("BENCH selective_color_1920x1080: {sc_ms:.2} ms");

    // 22. gradient_map (1920x1080, 5 stops)
    let gm_stops = [
        (0.0, [0.05, 0.02, 0.12]),
        (0.25, [0.22, 0.08, 0.35]),
        (0.5, [0.75, 0.25, 0.20]),
        (0.75, [0.95, 0.72, 0.22]),
        (1.0, [1.0, 0.98, 0.92]),
    ];
    let gm_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        gradient_map(&mut buf, &gm_stops);
        std::hint::black_box(&buf);
    });
    println!("BENCH gradient_map_1920x1080: {gm_ms:.2} ms");

    // 23. relief (1920x1080)
    let rel_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        relief(&mut buf, 45.0, 35.0, 0.8, 1.2);
        std::hint::black_box(&buf);
    });
    println!("BENCH relief_1920x1080: {rel_ms:.2} ms");

    // 24. erase_rgba8 (1920x1080)
    let rgba_1080p = fill_rgba8(1920, 1080, 0x3377_99BB);
    let erase_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.erase_rgba8(0, 0, 1920, 1080, &rgba_1080p, 0.75);
        std::hint::black_box(&buf);
    });
    println!("BENCH erase_rgba8_1920x1080: {erase_ms:.2} ms");

    // 25. gaussian_blur_rgba8 (1920x1080, sigma=3.0)
    let gblur8_ms = measure_min_ms(3, || {
        let out = gaussian_blur_rgba8(&rgba_1080p, 1920, 1080, 3.0);
        std::hint::black_box(out);
    });
    println!("BENCH gaussian_blur_rgba8_1920x1080: {gblur8_ms:.2} ms");

    // 26. CompiledMask::build (feathered ellipse, 1024x1024)
    let ell_sel = Selection {
        id: "bench-ell-sel".to_string(),
        shape: serde_json::json!({"kind": "ellipse", "bbox": {"x": 64.0, "y": 64.0, "w": 896.0, "h": 896.0}}),
        feather: 16.0,
        mode: "new".to_string(),
        invert: false,
        linked_layer: None,
        refined_edges: false,
        blobs: Vec::new(),
        patches: Vec::new(),
        created_by: "bench".to_string(),
        deleted_by: None,
    };
    let ell_mask_ms = measure_min_ms(5, || {
        let m = CompiledMask::build(&ell_sel, 1024, 1024, &|_| None);
        std::hint::black_box(m);
    });
    println!("BENCH compiled_mask_feathered_ellipse_1024: {ell_mask_ms:.2} ms");

    // 27. draw_stamp (200 dabs of radius 48 on 1024x1024)
    let stamp_ms = measure_min_ms(5, || {
        let mut buf = Buffer::new(0, 0, 1024, 1024);
        for i in 0..200 {
            let x = 100.0 + (i as f64) * 4.0;
            let y = 512.0 + ((i as f64) * 0.15).sin() * 180.0;
            draw_stamp(
                &mut buf,
                x,
                y,
                48.0,
                0.4,
                [0.2, 0.5, 0.8, 0.35],
                BlendMode::Normal,
            );
        }
        std::hint::black_box(&buf);
    });
    println!("BENCH draw_stamp_200_r48: {stamp_ms:.2} ms");

    // 28. estimate_atmospheric_light (1920x1080 RGBA8)
    let atm_ms = measure_min_ms(5, || {
        let res = estimate_atmospheric_light(1920, 1080, &rgba_1080p);
        std::hint::black_box(res);
    });
    println!("BENCH estimate_atmospheric_light_1080p: {atm_ms:.2} ms");

    // 29. black_and_white_with_ranges (1920x1080)
    let bw_ranges = [1.2, 1.1, 0.9, 0.85, 1.0, 1.3, 1.15, 0.95];
    let bw_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        black_and_white_with_ranges(&mut buf, [0.2126, 0.7152, 0.0722], None, 1.0, &bw_ranges);
        std::hint::black_box(&buf);
    });
    println!("BENCH bw_with_ranges_1920x1080: {bw_ms:.2} ms");

    // 30. color_balance (1920x1080)
    let cb_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        color_balance(
            &mut buf,
            [0.15, -0.05, -0.1],
            [0.05, 0.08, -0.04],
            [-0.08, 0.02, 0.12],
            0.8,
        );
        std::hint::black_box(&buf);
    });
    println!("BENCH color_balance_1920x1080: {cb_ms:.2} ms");

    // 31. split_toning (1920x1080)
    let st_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        split_toning(&mut buf, [-0.1, 0.0, 0.2], [0.2, 0.1, -0.05], 0.15, 0.6);
        std::hint::black_box(&buf);
    });
    println!("BENCH split_toning_1920x1080: {st_ms:.2} ms");

    // 32. radial_blur (1920x1080, samples=16)
    let rb_ms = measure_min_ms(3, || {
        let mut buf = base_1080p.clone();
        radial_blur(&mut buf, 0.12, 16, (1920.0, 1080.0));
        std::hint::black_box(&buf);
    });
    println!("BENCH radial_blur_1920x1080_s16: {rb_ms:.2} ms");

    // 33. edge_detect (1920x1080)
    let ed_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        edge_detect(&mut buf, 1.5);
        std::hint::black_box(&buf);
    });
    println!("BENCH edge_detect_1920x1080: {ed_ms:.2} ms");

    // 34. gaussian_blur (1920x1080, sigma=4.0)
    let gb_ms = measure_min_ms(3, || {
        let mut buf = base_1080p.clone();
        gaussian_blur(&mut buf, 4.0);
        std::hint::black_box(&buf);
    });
    println!("BENCH gaussian_blur_1920x1080_s4: {gb_ms:.2} ms");

    // 35. encode_png (2048x2048 RGBA8)
    let png_enc_ms = measure_min_ms(3, || {
        let bytes = encode_png(1920, 1080, &rgba_1080p).unwrap();
        std::hint::black_box(bytes);
    });
    println!("BENCH png_encode_1920x1080: {png_enc_ms:.2} ms");

    // 36. vignette (1920x1080)
    let vig_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        vignette(&mut buf, 0.75, 0.45, 0.5, (1920.0, 1080.0));
        std::hint::black_box(&buf);
    });
    println!("BENCH vignette_1920x1080: {vig_ms:.2} ms");

    // 37. motion_blur (1920x1080, samples=16)
    let mb_ms = measure_min_ms(3, || {
        let mut buf = base_1080p.clone();
        motion_blur(&mut buf, 30.0, 24.0, 16);
        std::hint::black_box(&buf);
    });
    println!("BENCH motion_blur_1920x1080_s16: {mb_ms:.2} ms");

    // 38. glow (1920x1080)
    let glow_ms = measure_min_ms(3, || {
        let mut buf = base_1080p.clone();
        glow(&mut buf, 0.4, 12, 1.2);
        std::hint::black_box(&buf);
    });
    println!("BENCH glow_1920x1080: {glow_ms:.2} ms");

    // 39. sharpen (1920x1080)
    let shp_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        sharpen(&mut buf, 1.5, 3);
        std::hint::black_box(&buf);
    });
    println!("BENCH sharpen_1920x1080: {shp_ms:.2} ms");

    // 40. high_pass (1920x1080)
    let hp_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        high_pass(&mut buf, 8);
        std::hint::black_box(&buf);
    });
    println!("BENCH high_pass_1920x1080: {hp_ms:.2} ms");

    // 41. lens_correction (1920x1080, warp_buffer + Catmull-Rom)
    let lc_ms = measure_min_ms(3, || {
        let mut buf = base_1080p.clone();
        lens_correction(
            &mut buf,
            -0.25,
            0.1,
            0.02,
            -0.02,
            0.3,
            false,
            (1920.0, 1080.0),
        );
        std::hint::black_box(&buf);
    });
    println!("BENCH lens_correction_1920x1080: {lc_ms:.2} ms");

    // 42. to_rgba8 (1920x1080 with background)
    let to8_ms = measure_min_ms(5, || {
        let out = base_1080p.to_rgba8(Some([255, 255, 255, 255]));
        std::hint::black_box(out);
    });
    println!("BENCH to_rgba8_1920x1080: {to8_ms:.2} ms");

    // 43. Buffer::composite (1920x1080 Normal)
    let mut comp_src = Buffer::new(0, 0, 1920, 1080);
    fill_buf(&mut comp_src, 0xFACE_B00C);
    let comp_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.composite(&comp_src, BlendMode::Normal, 0.75);
        std::hint::black_box(&buf);
    });
    println!("BENCH composite_1920x1080_normal: {comp_ms:.2} ms");

    // 44. Buffer::composite Overlay (1920x1080)
    let ov_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.composite(&comp_src, BlendMode::Overlay, 0.8);
        std::hint::black_box(&buf);
    });
    println!("BENCH composite_1920x1080_overlay: {ov_ms:.2} ms");

    // 45. Buffer::composite HardLight (1920x1080)
    let hl_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.composite(&comp_src, BlendMode::HardLight, 0.8);
        std::hint::black_box(&buf);
    });
    println!("BENCH composite_1920x1080_hardlight: {hl_ms:.2} ms");

    // 46. Buffer::composite LinearLight (1920x1080)
    let ll_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.composite(&comp_src, BlendMode::LinearLight, 0.8);
        std::hint::black_box(&buf);
    });
    println!("BENCH composite_1920x1080_linearlight: {ll_ms:.2} ms");

    // 47. Buffer::composite SoftLight (1920x1080)
    let sl_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.composite(&comp_src, BlendMode::SoftLight, 0.8);
        std::hint::black_box(&buf);
    });
    println!("BENCH composite_1920x1080_softlight: {sl_ms:.2} ms");

    // 48. Buffer::composite ColorDodge (1920x1080)
    let cd_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.composite(&comp_src, BlendMode::ColorDodge, 0.8);
        std::hint::black_box(&buf);
    });
    println!("BENCH composite_1920x1080_colordodge: {cd_ms:.2} ms");

    // 49. Buffer::composite ColorBurn (1920x1080)
    let cb_blend_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        buf.composite(&comp_src, BlendMode::ColorBurn, 0.8);
        std::hint::black_box(&buf);
    });
    println!("BENCH composite_1920x1080_colorburn: {cb_blend_ms:.2} ms");

    // 50. curves Lab L channel (1920x1080)
    let crv_l_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        curves(&mut buf, &curve_pts, "l");
        std::hint::black_box(&buf);
    });
    println!("BENCH curves_lab_l_1920x1080: {crv_l_ms:.2} ms");

    // 51. relief_with_height_source Luminance (1920x1080)
    let rel_lum_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        relief_with_height_source(&mut buf, 45.0, 35.0, 0.8, 1.2, HeightSource::Luminance);
        std::hint::black_box(&buf);
    });
    println!("BENCH relief_luminance_1920x1080: {rel_lum_ms:.2} ms");

    // 52. film_grain (1920x1080, size=2)
    let fg_ms = measure_min_ms(5, || {
        let mut buf = base_1080p.clone();
        film_grain(&mut buf, 0.4, 2, 42);
        std::hint::black_box(&buf);
    });
    println!("BENCH film_grain_1920x1080: {fg_ms:.2} ms");
}
