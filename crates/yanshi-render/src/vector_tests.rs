use super::*;
use crate::blend::BlendMode;
use serde_json::json;

fn brush(size: f64) -> BrushSpec {
    BrushSpec {
        size,
        hardness: 1.0,
        flow: 1.0,
        opacity: 1.0,
        spacing: 0.25,
        color: [0.5, 0.05, 0.05, 1.0],
        jitter: 0.0,
        pressure_size: false,
        min_size_ratio: 0.25,
        blend_mode: BlendMode::Normal,
        seed: 0,
        dash: None,
        symmetry: Symmetry::None,
    }
}

fn pt(x: f64, y: f64) -> StrokePoint {
    StrokePoint {
        x,
        y,
        pressure: 1.0,
    }
}

fn line(points: &[(f64, f64)]) -> StrokeGeometry {
    StrokeGeometry {
        points: points.iter().map(|&(x, y)| pt(x, y)).collect(),
        smooth: false,
    }
}

#[test]
fn spine_radius_matches_stamp_pressure_scale() {
    let mut b = brush(40.0);
    b.pressure_size = true;
    assert_eq!(spine_radius(&b, 1.0), 20.0);
    assert_eq!(spine_radius(&b, 0.0), 5.0);
    assert_eq!(spine_radius(&b, 0.5), 12.5);
    b.pressure_size = false;
    assert_eq!(spine_radius(&b, 0.0), 20.0);
    assert_eq!(spine_radius(&b, 1.0), 20.0);
}

#[test]
fn hit_test_measures_clearance_against_profile_radius() {
    let b = brush(20.0); // 半径 10 ✓
    let g = line(&[(0.0, 0.0), (100.0, 0.0)]);
    let center = spine_hit(&b, &g, (50.0, 0.0)).expect("有点必有命中测量");
    assert_eq!(center.distance, 0.0);
    assert_eq!(center.radius, 10.0);
    assert_eq!(center.clearance, -10.0);
    assert!(hit_test(&b, &g, (50.0, 10.0), 0.0));
    assert!(!hit_test(&b, &g, (50.0, 11.0), 0.0));
    assert!(hit_test(&b, &g, (50.0, 11.0), 1.0));
    assert!(hit_test(&b, &g, (-10.0, 0.0), 0.0));
    assert!(!hit_test(&b, &g, (-10.0, 5.0), 0.0));
}

#[test]
fn hit_test_radius_follows_pressure_along_spine() {
    let mut b = brush(20.0);
    b.pressure_size = true; // 半径随压力在 [2.5, 10] 间变 ✓
    let g = StrokeGeometry {
        points: vec![
            StrokePoint {
                x: 0.0,
                y: 0.0,
                pressure: 0.0,
            },
            StrokePoint {
                x: 100.0,
                y: 0.0,
                pressure: 1.0,
            },
        ],
        smooth: false,
    };
    let at_start = spine_hit(&b, &g, (0.0, 3.0)).expect("测量");
    assert!((at_start.radius - 2.5).abs() < 1e-9);
    assert!(!hit_test(&b, &g, (0.0, 3.0), 0.0));
    assert!(hit_test(&b, &g, (100.0, 3.0), 0.0));
}

#[test]
fn erase_miss_leaves_stroke_byte_identical() {
    let b = brush(10.0);
    let g = line(&[(0.0, 0.0), (100.0, 0.0), (200.0, 10.0)]);
    let eraser = vec![pt(0.0, 100.0), pt(200.0, 100.0)];
    let outcome = erase_spine(&b, &g, &eraser, 5.0);
    assert!(!outcome.changed);
    assert_eq!(outcome.samples_erased, 0);
    assert_eq!(outcome.pieces, vec![g.points.clone()]);
}

#[test]
fn erase_cuts_stroke_into_two_pieces_at_band_edges() {
    let b = brush(10.0); // 笔半径 5 ✓
    let g = line(&[(0.0, 0.0), (200.0, 0.0)]);
    let eraser = vec![pt(100.0, -30.0), pt(100.0, 30.0)];
    let outcome = erase_spine(&b, &g, &eraser, 5.0);
    assert!(outcome.changed);
    assert_eq!(
        outcome.pieces.len(),
        2,
        "应被截成两段：{:?}",
        outcome.pieces
    );
    assert!(outcome.samples_erased > 0);
    assert!(outcome.samples_total > outcome.samples_erased);
    let (first, second) = (&outcome.pieces[0], &outcome.pieces[1]);
    for piece in [first, second] {
        for p in piece {
            assert!(p.y.abs() < 1e-9, "截断点必须落在原脊线上：{p:?}");
        }
    }
    assert_eq!(first[0], pt(0.0, 0.0));
    assert_eq!(second[second.len() - 1], pt(200.0, 0.0));
    let gap_start = first[first.len() - 1].x;
    let gap_end = second[0].x;
    assert!(gap_start < 100.0 && gap_end > 100.0);
    assert!(
        (gap_start - 90.0).abs() <= 1.0,
        "左切点应在 90 附近：{gap_start}"
    );
    assert!(
        (gap_end - 110.0).abs() <= 1.0,
        "右切点应在 110 附近：{gap_end}"
    );
}

#[test]
fn erase_keeps_untouched_segments_verbatim() {
    let b = brush(10.0);
    let g = line(&[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)]);
    let eraser = vec![pt(150.0, -20.0), pt(150.0, 20.0)];
    let outcome = erase_spine(&b, &g, &eraser, 5.0);
    assert!(outcome.changed);
    assert_eq!(outcome.pieces.len(), 2);
    assert_eq!(outcome.pieces[0][0], pt(0.0, 0.0));
    assert!(
        outcome.pieces[0].contains(&pt(100.0, 0.0)),
        "未触及段的原顶点必须逐字保留：{:?}",
        outcome.pieces[0]
    );
    let gap_start = outcome.pieces[0][outcome.pieces[0].len() - 1].x;
    let gap_end = outcome.pieces[1][0].x;
    assert!((gap_start - 140.0).abs() <= 1.0);
    assert!((gap_end - 160.0).abs() <= 1.0);
}

#[test]
fn erase_covering_whole_stroke_removes_it() {
    let b = brush(10.0);
    let g = line(&[(0.0, 0.0), (50.0, 0.0)]);
    let eraser = vec![pt(25.0, -10.0), pt(25.0, 10.0)];
    let outcome = erase_spine(&b, &g, &eraser, 30.0);
    assert!(outcome.changed);
    assert!(outcome.pieces.is_empty());
    assert!(outcome.samples_total > 0);
    assert_eq!(outcome.samples_erased, outcome.samples_total);
}

#[test]
fn erase_single_point_stroke() {
    let b = brush(10.0);
    let g = line(&[(10.0, 10.0)]);
    let hit = erase_spine(&b, &g, &[pt(12.0, 10.0)], 5.0);
    assert!(hit.changed && hit.pieces.is_empty());
    let miss = erase_spine(&b, &g, &[pt(100.0, 100.0)], 5.0);
    assert!(!miss.changed);
    assert_eq!(miss.pieces, vec![g.points.clone()]);
}

#[test]
fn native_export_straight_stroke_passes_engine_validation() {
    let b = brush(20.0);
    let g = line(&[(20.0, 50.0), (180.0, 50.0)]);
    let appearance = StrokeAppearance::default();
    let exported = export_stroke_native(&b, &g, &appearance, (200, 100));
    let StrokeExport::Vector { layers, .. } = exported else {
        panic!("直出应成功：{exported:?}");
    };
    assert_eq!(layers.len(), 1);
    assert!((layers[0].fill_opacity - 1.0).abs() < 1e-12);
    assert!(!layers[0].contours.is_empty());
    let refs: Vec<(&[svg::FittedContour], f64)> = layers
        .iter()
        .map(|l| (l.contours.as_slice(), l.fill_opacity))
        .collect();
    let metrics =
        svg::validate_stroke(&b, &g, Some(&appearance), (200, 100), &refs).expect("验收应可计算");
    assert!(
        metrics.passes(),
        "原生轮廓未过验收线：E_interior={} E_geom={}",
        metrics.e_interior,
        metrics.e_geom
    );
}

#[test]
fn native_export_rejects_what_it_cannot_represent() {
    let g = line(&[(20.0, 50.0), (180.0, 50.0)]);
    let appearance = StrokeAppearance::default();
    let mut b = brush(20.0);
    b.blend_mode = BlendMode::Add;
    assert_eq!(
        export_stroke_native(&b, &g, &appearance, (200, 100)),
        StrokeExport::Raster {
            reason: "blend_mode"
        }
    );
    let mut b = brush(20.0);
    b.jitter = 1.0;
    assert_eq!(
        export_stroke_native(&b, &g, &appearance, (200, 100)),
        StrokeExport::Raster {
            reason: "native_jitter"
        }
    );
    let mut b = brush(20.0);
    b.symmetry = Symmetry::Vertical;
    assert_eq!(
        export_stroke_native(&b, &g, &appearance, (200, 100)),
        StrokeExport::Raster {
            reason: "native_symmetry"
        }
    );
    let mut b = brush(40.0);
    b.hardness = 0.5;
    assert_eq!(
        export_stroke_native(&b, &g, &appearance, (200, 100)),
        StrokeExport::Raster {
            reason: "soft_edge"
        }
    );
    let b = brush(20.0);
    let cross = line(&[(20.0, 20.0), (180.0, 80.0), (20.0, 80.0), (180.0, 20.0)]);
    assert_eq!(
        export_stroke_native(&b, &cross, &appearance, (200, 100)),
        StrokeExport::Raster {
            reason: "native_self_intersection"
        }
    );
}

#[test]
fn raster_cache_freezes_committed_strokes() {
    let b = brush(20.0);
    let g = line(&[(20.0, 50.0), (180.0, 50.0)]);
    let mut cache = VectorRasterCache::new();
    let fp = stroke_fingerprint(&json!({"size": 20.0, "opacity": 1.0}), &[]);
    let first_pixels: Vec<f32> = {
        let buffer = cache
            .get_or_raster(("L1", "obj1"), fp, &b, &g, None, (200, 100))
            .expect("画布内笔触应可光栅化");
        buffer.pixels().to_vec()
    };
    let after_first = cache.stats();
    assert_eq!(after_first.misses, 1);
    assert_eq!(after_first.hits, 0);
    assert!(after_first.dabs_stamped > 0);
    {
        let buffer = cache
            .get_or_raster(("L1", "obj1"), fp, &b, &g, None, (200, 100))
            .expect("缓存应可取");
        assert_eq!(buffer.pixels(), first_pixels.as_slice());
    }
    let after_second = cache.stats();
    assert_eq!(after_second.hits, 1);
    assert_eq!(after_second.misses, 1);
    assert_eq!(after_second.dabs_stamped, after_first.dabs_stamped);
    let fp2 = stroke_fingerprint(&json!({"size": 20.0, "opacity": 0.5}), &[]);
    assert_ne!(fp, fp2);
    cache
        .get_or_raster(("L1", "obj1"), fp2, &b, &g, None, (200, 100))
        .expect("应可光栅化");
    let after_third = cache.stats();
    assert_eq!(after_third.misses, 2);
    assert_eq!(
        after_third.dabs_stamped,
        after_first.dabs_stamped * 2,
        "同笔重栅格化应再盖同样多的 dab"
    );
    cache.retain_layer_objects("L1", &HashSet::new());
    assert_eq!(cache.stats().entries, 0);
}

#[test]
fn raster_cache_budget_parses_like_batch_watermark() {
    assert_eq!(parse_vector_raster_cache_bytes(None), usize::MAX);
    assert_eq!(parse_vector_raster_cache_bytes(Some("")), usize::MAX);
    assert_eq!(parse_vector_raster_cache_bytes(Some("abc")), usize::MAX);
    assert_eq!(parse_vector_raster_cache_bytes(Some("0")), usize::MAX);
    assert_eq!(
        parse_vector_raster_cache_bytes(Some("64")),
        64 * 1024 * 1024
    );
    assert_eq!(
        parse_vector_raster_cache_bytes(Some(" 128 ")),
        128 * 1024 * 1024
    );
}

#[test]
fn raster_cache_evicts_lru_within_budget_and_rerasters_identically() {
    let b = brush(20.0);
    let g = line(&[(20.0, 50.0), (180.0, 50.0)]);
    let fp = stroke_fingerprint(&json!({"size": 20.0, "opacity": 1.0}), &[]);
    let mut cache = VectorRasterCache::with_byte_budget(160_000);
    let first_pixels: Vec<f32> = {
        let buffer = cache
            .get_or_raster(("L1", "obj1"), fp, &b, &g, None, (200, 100))
            .expect("画布内笔触应可光栅化");
        buffer.pixels().to_vec()
    };
    let one_entry_bytes = cache.bytes();
    assert!(one_entry_bytes > 0);
    cache
        .get_or_raster(("L1", "obj2"), fp, &b, &g, None, (200, 100))
        .expect("第二笔应可光栅化");
    assert_eq!(cache.stats().entries, 2);
    cache
        .get_or_raster(("L1", "obj3"), fp, &b, &g, None, (200, 100))
        .expect("第三笔应可光栅化");
    let after_evict = cache.stats();
    assert_eq!(after_evict.entries, 2);
    assert!(after_evict.evicted >= 1);
    assert!(after_evict.bytes <= 160_000);
    let misses_before = cache.stats().misses;
    let buffer = cache
        .get_or_raster(("L1", "obj1"), fp, &b, &g, None, (200, 100))
        .expect("被逐笔触应可重算");
    assert_eq!(buffer.pixels(), first_pixels.as_slice());
    assert_eq!(cache.stats().misses, misses_before + 1);
}

#[test]
fn raster_cache_evicts_least_recently_used_not_oldest_inserted() {
    let b = brush(20.0);
    let g = line(&[(20.0, 50.0), (180.0, 50.0)]);
    let fp = stroke_fingerprint(&json!({"size": 20.0, "opacity": 1.0}), &[]);
    let mut cache = VectorRasterCache::with_byte_budget(160_000);
    for obj in ["obj1", "obj2"] {
        cache
            .get_or_raster(("L1", obj), fp, &b, &g, None, (200, 100))
            .expect("笔触应可光栅化");
    }
    cache
        .get_or_raster(("L1", "obj1"), fp, &b, &g, None, (200, 100))
        .expect("命中应可取");
    cache
        .get_or_raster(("L1", "obj3"), fp, &b, &g, None, (200, 100))
        .expect("第三笔应可光栅化");
    assert_eq!(cache.stats().evicted, 1);
    let hits_before = cache.stats().hits;
    cache
        .get_or_raster(("L1", "obj1"), fp, &b, &g, None, (200, 100))
        .expect("obj1 应仍在缓存");
    assert_eq!(cache.stats().hits, hits_before + 1, "obj1 被命中才算 LRU");
    let misses_before = cache.stats().misses;
    cache
        .get_or_raster(("L1", "obj2"), fp, &b, &g, None, (200, 100))
        .expect("obj2 应已被逐出、可重算");
    assert_eq!(cache.stats().misses, misses_before + 1);
}

#[test]
fn raster_cache_set_max_bytes_shrinks_live_cache_and_keeps_accounting() {
    let b = brush(20.0);
    let g = line(&[(20.0, 50.0), (180.0, 50.0)]);
    let fp = stroke_fingerprint(&json!({"size": 20.0, "opacity": 1.0}), &[]);
    let mut cache = VectorRasterCache::with_byte_budget(usize::MAX);
    assert_eq!(cache.max_bytes(), usize::MAX, "缺省口径 = 无上限");
    for obj in ["obj1", "obj2", "obj3"] {
        cache
            .get_or_raster(("L1", obj), fp, &b, &g, None, (200, 100))
            .expect("笔触应可光栅化");
    }
    assert_eq!(cache.stats().evicted, 0, "无上限时不逐出");
    assert_eq!(cache.stats().entries, 3);
    cache.set_max_bytes(160_000);
    assert!(cache.bytes() <= 160_000);
    assert_eq!(cache.stats().entries, 2);
    assert!(cache.stats().evicted >= 1);
    let bytes_before = cache.bytes();
    let fp2 = stroke_fingerprint(&json!({"size": 20.0, "opacity": 0.5}), &[]);
    cache
        .get_or_raster(("L1", "obj3"), fp2, &b, &g, None, (200, 100))
        .expect("指纹变应重算");
    assert_eq!(cache.stats().entries, 2);
    assert_eq!(
        cache.bytes(),
        bytes_before,
        "同几何同笔尺 ⇒ 替换前后字节应相等（不双倍计）"
    );
}

#[test]
fn fingerprint_is_stable_and_sensitive() {
    let data = json!({"size": 20.0, "points": [[0, 0], [10, 10]]});
    assert_eq!(
        stroke_fingerprint(&data, &[1.0, 0.0]),
        stroke_fingerprint(&data, &[1.0, 0.0])
    );
    assert_ne!(
        stroke_fingerprint(&data, &[1.0, 0.0]),
        stroke_fingerprint(
            &json!({"size": 21.0, "points": [[0, 0], [10, 10]]}),
            &[1.0, 0.0]
        )
    );
    assert_ne!(
        stroke_fingerprint(&data, &[1.0, 0.0]),
        stroke_fingerprint(&data, &[2.0, 0.0])
    );
}

#[test]
fn native_export_thin_line_contour_stays_on_capsule_across_phases() {
    let appearance = StrokeAppearance::default();
    let capsule_dev = |b: &BrushSpec, g: &StrokeGeometry, canvas: (u32, u32), r: f64| {
        let exported = export_stroke_native(b, g, &appearance, canvas);
        let StrokeExport::Vector { layers, .. } = exported else {
            panic!("细线应可直出：{exported:?}");
        };
        let a = (g.points[0].x, g.points[0].y);
        let z = (
            g.points[g.points.len() - 1].x,
            g.points[g.points.len() - 1].y,
        );
        let mut worst = 0.0f64;
        for layer in &layers {
            for c in &layer.contours {
                let mut cur = c.start;
                for cu in &c.cubics {
                    for i in 1..=40 {
                        let t = f64::from(i) / 40.0;
                        let mt = 1.0 - t;
                        let p = (
                            mt * mt * mt * cur.0
                                + 3.0 * mt * mt * t * cu.p1.0
                                + 3.0 * mt * t * t * cu.p2.0
                                + t * t * t * cu.p3.0,
                            mt * mt * mt * cur.1
                                + 3.0 * mt * mt * t * cu.p1.1
                                + 3.0 * mt * t * t * cu.p2.1
                                + t * t * t * cu.p3.1,
                        );
                        let dev = (segment_closest(a, z, p).2 - r).abs();
                        if dev > worst {
                            worst = dev;
                        }
                    }
                    cur = cu.p3;
                }
            }
        }
        worst
    };
    let mut thin = brush(3.0);
    thin.spacing = 0.1;
    let original = line(&[(356.0, 88.0), (356.0, 272.0)]);
    let dev = capsule_dev(&thin, &original, (1120, 360), 1.5);
    assert!(dev <= 0.25, "原案轮廓偏差 {dev:.3}px 超线");
    for k in 0..=90 {
        let y0 = 40.0 + f64::from(k);
        let g = line(&[(356.0, y0), (356.0, y0 + 184.0)]);
        let dev = capsule_dev(&thin, &g, (1120, 400), 1.5);
        assert!(dev <= 0.25, "竖线 y0={y0} 轮廓偏差 {dev:.3}px 超线");
    }
    for k in 0..=40 {
        let x0 = 40.0 + f64::from(k) * 2.0;
        let g = line(&[(x0, 200.0), (x0 + 184.0, 200.0)]);
        let dev = capsule_dev(&thin, &g, (1120, 400), 1.5);
        assert!(dev <= 0.25, "横线 x0={x0} 轮廓偏差 {dev:.3}px 超线");
    }
}

#[test]
fn native_export_thick_line_matches_legacy_fit() {
    let appearance = StrokeAppearance::default();
    let b = brush(20.0);
    let g = line(&[(20.0, 50.0), (180.0, 50.0)]);
    let exported = export_stroke_native(&b, &g, &appearance, (200, 100));
    let StrokeExport::Vector { layers, .. } = exported else {
        panic!("粗线应可直出：{exported:?}");
    };
    let clusters = svg::stroke_dab_clusters(&b, &g, (200, 100));
    assert_eq!(clusters.len(), 1);
    let loop_pts = svg::envelope_contour(&clusters[0]);
    let legacy = svg::fit_closed_contour(&loop_pts, &[]).expect("包络线应可拟合");
    assert_eq!(layers[0].contours, vec![legacy]);
}
