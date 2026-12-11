use std::time::Instant;
use yanshi_core::Bbox;
use yanshi_core::Selection;
use yanshi_render::blend::BlendMode;
use yanshi_render::buffer::Buffer;
use yanshi_render::filter::{
    clarity_adjustment, color_lut, dehaze, denoise, hsl_with_ranges, pixelate, HslRangeOffset,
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
}
