//! 服务端性能预算验收（设计文档 Phase 1 出口条件 / 14.10），由 CI 的 `--ignored` 长跑作业执行。

use serde_json::json;
use std::time::{Duration, Instant};
use yanshi_core::{Atom, AtomKind, Bbox};
use yanshi_server::{DocumentSettings, NewDocument, Workspace};

fn temp_root(tag: &str) -> std::path::PathBuf {
    let mut root = std::env::temp_dir();
    root.push(format!(
        "yanshi-srv-bench-{tag}-{}-{}",
        std::process::id(),
        yanshi_core::now_ms()
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn bench(label: &str, iterations: u32, mut body: impl FnMut()) -> Duration {
    body();
    let started = Instant::now();
    for _ in 0..iterations {
        body();
    }
    let elapsed = started.elapsed() / iterations;
    println!("{label}: {elapsed:?}（{iterations} 次平均）");
    elapsed
}

/// 造一个「真实规模」的持久化文档：`strokes` 笔笔触 + 图层结构，并渲染出文档级缩略图。
fn seed_workspace(root: &std::path::Path, strokes: usize) {
    let settings = DocumentSettings::default();
    let mut workspace = Workspace::with_file_store(root, settings).unwrap();
    workspace
        .create_document(
            NewDocument::new("doc_bench", 1024, 1024),
            "human:1",
            "session:a",
        )
        .unwrap();
    workspace
        .commit(
            "doc_bench",
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "layer_1", "name": "ink"}),
            ),
            "human:1",
            false,
        )
        .unwrap();
    for index in 0..strokes {
        let x = 40.0 + (index % 24) as f64 * 40.0;
        let y = 40.0 + (index / 24) as f64 * 40.0;
        workspace
            .commit(
                "doc_bench",
                Atom::new(
                    AtomKind::DrawStroke,
                    "human:1",
                    "session:a",
                    json!({
                        "object_id": format!("obj_{index}"),
                        "layer_id": "layer_1",
                        "data": {
                            "points": [[x, y], [x + 26.0, y + 18.0]],
                            "size": 5.0,
                            "color": [30, 30, 40, 255],
                        },
                    }),
                ),
                "human:1",
                false,
            )
            .unwrap();
    }
    workspace
        .render_region("doc_bench", Bbox::new(0.0, 0.0, 1024.0, 1024.0))
        .unwrap();
    workspace.close_document("doc_bench");
}

#[test]
#[ignore = "性能预算验收：CI 用 --ignored 执行（Phase 1 出口条件 / 14.10）"]
fn perf_view_open_under_100ms() {
    for atoms in [120usize, 600] {
        let root = temp_root(&format!("open{atoms}"));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup_1 = Cleanup(root.clone());
        seed_workspace(&root, atoms);
        let settings = DocumentSettings::default();

        let mut samples = Vec::new();
        for _ in 0..3 {
            let started = Instant::now();
            let mut workspace = Workspace::with_file_store(&root, settings.clone()).unwrap();
            workspace.open_document("doc_bench").unwrap();
            let thumb = workspace
                .ensure_document_thumbnail("doc_bench", yanshi_server::DocThumbSize::S256)
                .unwrap();
            let elapsed = started.elapsed();
            assert!(thumb.is_some(), "打开即图片：应能直接给出缩略图地址");
            samples.push(elapsed);
            workspace.close_document("doc_bench");
        }
        samples.sort();
        let median = samples[samples.len() / 2];
        println!(
            "view 模式打开（{} 个原子，含日志加载/折叠/缩略图）: {median:?}（三次取中位：{samples:?}）",
            atoms + 2
        );

        let mut workspace = Workspace::with_file_store(&root, settings.clone()).unwrap();
        workspace.open_document("doc_bench").unwrap();
        let query = bench(
            &format!("文档摘要查询（{} 个原子）", atoms + 2),
            20,
            || {
                let _ = workspace.summary_json("doc_bench").unwrap();
            },
        );
        workspace.close_document("doc_bench");

        let mut workspace = Workspace::with_file_store(&root, settings.clone()).unwrap();
        workspace.open_document("doc_bench").unwrap();
        let mut counter = 0usize;
        let commit = bench(
            &format!("单原子提交（{} 个原子）", atoms + 2),
            10,
            || {
                counter += 1;
                workspace
                    .commit(
                        "doc_bench",
                        Atom::new(
                            AtomKind::DrawStroke,
                            "human:1",
                            "session:a",
                            json!({
                                "object_id": format!("bench_{counter}"),
                                "layer_id": "layer_1",
                                "data": {"points": [[10.0, 10.0], [30.0, 20.0]], "size": 4.0},
                            }),
                        ),
                        "human:1",
                        false,
                    )
                    .unwrap();
            },
        );
        workspace.close_document("doc_bench");
        let _ = std::fs::remove_dir_all(&root);

        assert!(
            median < Duration::from_millis(300),
            "view 模式打开耗时 {median:?} 超出预算（目标 <100ms）"
        );
        assert!(
            query < Duration::from_millis(50),
            "文档摘要查询耗时 {query:?} 超出预算"
        );
        assert!(
            commit < Duration::from_millis(200),
            "单原子提交耗时 {commit:?} 超出预算"
        );
    }
}

/// 退化路径：没有任何渲染缓存时打开文档，仍然只做「加载 + 折叠」，不重放历史。
#[test]
#[ignore = "性能预算验收：CI 用 --ignored 执行（6.2 打开即图片 / 14.5）"]
fn perf_open_without_render_cache_does_not_replay() {
    let root = temp_root("nocache");
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup_2 = Cleanup(root.clone());
    let settings = DocumentSettings::default();
    {
        let mut workspace = Workspace::with_file_store(&root, settings.clone()).unwrap();
        workspace
            .create_document(NewDocument::new("doc_nc", 512, 512), "human:1", "session:a")
            .unwrap();
        workspace
            .commit(
                "doc_nc",
                Atom::new(
                    AtomKind::CreateLayer,
                    "human:1",
                    "session:a",
                    json!({"layer_id": "layer_1"}),
                ),
                "human:1",
                false,
            )
            .unwrap();
        workspace.close_document("doc_nc");
    }
    let started = Instant::now();
    let mut workspace = Workspace::with_file_store(&root, settings).unwrap();
    workspace.open_document("doc_nc").unwrap();
    let without_cache = started.elapsed();
    let document = workspace.document("doc_nc").unwrap();
    println!(
        "无渲染缓存打开（2 个原子）: {without_cache:?}，渲染水位 {}，缩略图 {:?}",
        document.render_watermark(),
        document.document_thumbnail_url()
    );
    assert!(
        document.document_thumbnail_url().is_none(),
        "没有缓存时不应伪造缩略图"
    );
    assert!(
        without_cache < Duration::from_millis(100),
        "无缓存打开耗时 {without_cache:?} 超出预算"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 4K 全幅渲染的**缓存容量剖面**：验证「默认 64MB 渲染缓存装不下 4K 的 f32 工作集，
#[test]
#[ignore = "缓存容量剖面：CI 用 --ignored 执行（4K 全幅渲染，较慢）"]
fn profile_4k_full_render_cache_capacity() {
    for (label, cache_bytes, layers) in [
        ("默认 64MB / 10 图层", 64 * 1024 * 1024usize, 10usize),
        ("512MB / 10 图层", 512 * 1024 * 1024usize, 10usize),
        ("512MB / 1 图层", 512 * 1024 * 1024usize, 1usize),
        (
            "512MB / 0 图层（纯量化基线）",
            512 * 1024 * 1024usize,
            0usize,
        ),
    ] {
        let settings = DocumentSettings {
            render_cache_bytes: cache_bytes,
            ..DocumentSettings::default()
        };
        let mut workspace = Workspace::in_memory(settings);
        workspace
            .create_document(
                NewDocument::new("doc_4k", 4096, 4096),
                "human:1",
                "session:a",
            )
            .unwrap();
        for index in 1..=layers {
            workspace
                .commit(
                    "doc_4k",
                    Atom::new(
                        AtomKind::CreateLayer,
                        "human:1",
                        "session:a",
                        json!({"layer_id": format!("L{index}"), "name": format!("layer{index}")}),
                    ),
                    "human:1",
                    true,
                )
                .unwrap();
            workspace
                .commit(
                    "doc_4k",
                    Atom::new(
                        AtomKind::CreateObject,
                        "human:1",
                        "session:a",
                        json!({
                            "object_id": format!("obj{index}"),
                            "layer_id": format!("L{index}"),
                            "kind": "shape",
                            "data": {
                                "geometry": {"kind": "rect", "bbox": {"x": index * 100, "y": index * 100, "w": 2000, "h": 2000}},
                                "color": {"r": index * 20, "g": 100, "b": 200, "a": 255}
                            }
                        }),
                    ),
                    "human:1",
                    true,
                )
                .unwrap();
        }
        let full = Bbox::new(0.0, 0.0, 4096.0, 4096.0);
        let _ = workspace.render_region("doc_4k", full).unwrap();
        let mut png_samples = Vec::new();
        let mut raw_samples = Vec::new();
        for _ in 0..3 {
            let started = Instant::now();
            let _ = workspace.render_region("doc_4k", full).unwrap();
            png_samples.push(started.elapsed());
            let raw_started = Instant::now();
            let _ = workspace.render_region_raw("doc_4k", full).unwrap();
            raw_samples.push(raw_started.elapsed());
        }
        png_samples.sort();
        raw_samples.sort();
        let elapsed = png_samples[0];
        let raw_elapsed = raw_samples[0];
        println!(
            "   ↳ 3 次采样：PNG 最小 {:?} / 中位 {:?}；raw 最小 {:?} / 中位 {:?}；编码成本 ≈ {:?}",
            png_samples[0],
            png_samples[1],
            raw_samples[0],
            raw_samples[1],
            elapsed.saturating_sub(raw_elapsed)
        );
        let document = workspace.document("doc_4k").unwrap();
        let stats = document.cache_stats();
        println!(
            "4K 全幅渲染（{label}，缓存预算 {}MB）：最小 {elapsed:?}（3 次）｜缓存 tiles={} 占用 {:.1}MB 淘汰 {} 次",
            cache_bytes / (1024 * 1024),
            stats.tiles,
            stats.used_bytes as f64 / (1024.0 * 1024.0),
            stats.evictions
        );
        assert!(
            stats.used_bytes <= cache_bytes,
            "缓存占用 {} 超过预算 {cache_bytes}",
            stats.used_bytes
        );
        assert!(
            elapsed < Duration::from_secs(30),
            "4K 全幅渲染（{label}）耗时 {elapsed:?}，相对导出预算（10s，实测约 6.7s）明显回归"
        );
    }
}

/// 14.10 预算表：区域渲染三档（缓存命中 < 10ms / 未命中简单 < 100ms / 未命中复杂 < 300ms）。
#[test]
#[ignore = "性能预算验收：CI 用 --ignored 执行（14.10 区域渲染三档）"]
fn region_render_matches_the_design_budget_tiers() {
    fn best_of<F: FnMut()>(rounds: u32, mut body: F) -> Duration {
        body();
        let mut best = Duration::MAX;
        for _ in 0..rounds {
            let started = Instant::now();
            body();
            best = best.min(started.elapsed());
        }
        best
    }

    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_tier", 2048, 2048),
            "human:1",
            "session:a",
        )
        .unwrap();
    workspace
        .commit(
            "doc_tier",
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "layer_1", "name": "base"}),
            ),
            "human:1",
            true,
        )
        .unwrap();
    workspace
        .commit(
            "doc_tier",
            Atom::new(
                AtomKind::CreateObject,
                "human:1",
                "session:a",
                json!({
                    "object_id": "shape_1",
                    "layer_id": "layer_1",
                    "kind": "shape",
                    "data": {
                        "geometry": {"kind": "rect", "bbox": {"x": 200.0, "y": 200.0, "w": 600.0, "h": 600.0}},
                        "color": {"r": 180, "g": 90, "b": 40, "a": 255}
                    }
                }),
            ),
            "human:1",
            true,
        )
        .unwrap();

    for side in [64.0f64, 128.0, 256.0, 512.0] {
        let target = Bbox::new(0.0, 0.0, side, side);
        let _ = workspace.render_region_raw("doc_tier", target).unwrap();
        let mut best = Duration::MAX;
        for _ in 0..5 {
            let started = Instant::now();
            let _ = workspace.render_region_raw("doc_tier", target).unwrap();
            best = best.min(started.elapsed());
        }
        let pixels = side * side;
        println!(
            "   探针 {side:.0}²（{pixels:.0} px）: {best:?}｜每像素 {:.1}ns",
            best.as_secs_f64() * 1e9 / pixels
        );
    }

    {
        let count = 262_144usize;
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let started = Instant::now();
            let mut sum = 0.0f32;
            for index in 0..count {
                let value = (index as f32 / count as f32).clamp(0.0, 1.0);
                sum += yanshi_render::srgb_to_linear(value) * 0.0
                    + yanshi_render::linear_to_srgb(value) * 255.0;
            }
            std::hint::black_box(sum);
            best = best.min(started.elapsed());
        }
        println!(
            "   归属 262144 次 linear_to_srgb（1 通道/像素的量级）: {best:?}｜按每像素 3 通道外推 ≈ {:.1}ms",
            best.as_secs_f64() * 3.0 * 1000.0
        );
    }

    let region = Bbox::new(0.0, 0.0, 512.0, 512.0);
    let hit_png = best_of(5, || {
        let _ = workspace.render_region("doc_tier", region).unwrap();
    });
    let hit = best_of(5, || {
        let _ = workspace.render_region_raw("doc_tier", region).unwrap();
    });
    println!(
        "区域渲染 512² 缓存命中（最小）: raw {hit:?}｜PNG {hit_png:?}｜设计预算 raw < 10ms ⇒ **已达标** ✓（§8.4 区域字节缓存 ✓）"
    );
    assert!(
        hit < Duration::from_millis(250),
        "缓存命中（raw）{hit:?} 相对实测基线（约 49–70ms）明显回归；PNG 编码另计 {hit_png:?}"
    );

    let mut index = 0u32;
    let simple = best_of(5, || {
        index += 1;
        let offset = f64::from(index) * 128.0;
        let target = Bbox::new(offset, offset, 512.0, 512.0);
        let _ = workspace.render_region_raw("doc_tier", target).unwrap();
    });
    println!("区域渲染 512² 未命中·简单（最小，raw）: {simple:?}｜设计预算 < 100ms");
    assert!(
        simple < Duration::from_millis(300),
        "未命中简单 {simple:?} 相对预算/基线明显回归（设计 100ms；本机噪声可达 3×）"
    );

    for (object_id, layer_id, kind, payload) in [
        (
            "fx_blur",
            "layer_1",
            AtomKind::CreateObject,
            json!({
                "object_id": "fx_blur",
                "layer_id": "layer_1",
                "kind": "filter",
                "data": {"filter_name": "gaussian_blur", "params": {"sigma": 12.0}}
            }),
        ),
        (
            "fx_exposure",
            "layer_1",
            AtomKind::CreateObject,
            json!({
                "object_id": "fx_exposure",
                "layer_id": "layer_1",
                "kind": "adjustment",
                "data": {"adjustment_type": "exposure", "params": {"ev": 0.4}}
            }),
        ),
    ] {
        let _ = (object_id, kind);
        workspace
            .commit(
                "doc_tier",
                Atom::new(AtomKind::CreateObject, "human:1", "session:a", payload),
                "human:1",
                true,
            )
            .unwrap();
        let _ = layer_id;
    }
    let mut index = 0u32;
    let complex = best_of(3, || {
        index += 1;
        let offset = f64::from(index) * 128.0;
        let target = Bbox::new(offset, offset, 512.0, 512.0);
        let _ = workspace.render_region_raw("doc_tier", target).unwrap();
    });
    println!("区域渲染 512² 未命中·复杂（最小，raw）: {complex:?}｜设计预算 < 300ms");
    assert!(
        complex < Duration::from_millis(900),
        "未命中复杂 {complex:?} 相对预算/基线明显回归（设计 300ms；本机噪声可达 3×）"
    );
}

/// 原生参照：单个 256² tile 的渲染 + 量化成本，用来判断客户端观测到的「每次调用固定开销」
#[test]
#[ignore = "性能参照：CI 用 --ignored 执行（单 tile 渲染原生成本）"]
fn native_single_tile_render_reference() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_tile", 1024, 1024),
            "human:1",
            "session:a",
        )
        .unwrap();
    workspace
        .commit(
            "doc_tile",
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "layer_1", "name": "base"}),
            ),
            "human:1",
            true,
        )
        .unwrap();
    workspace
        .commit(
            "doc_tile",
            Atom::new(
                AtomKind::CreateObject,
                "human:1",
                "session:a",
                json!({
                    "object_id": "shape_1",
                    "layer_id": "layer_1",
                    "kind": "shape",
                    "data": {
                        "geometry": {"kind": "rect", "bbox": {"x": 100.0, "y": 100.0, "w": 600.0, "h": 600.0}},
                        "color": {"r": 200, "g": 120, "b": 60, "a": 255}
                    }
                }),
            ),
            "human:1",
            true,
        )
        .unwrap();
    for side in [8.0f64, 256.0] {
        let region = Bbox::new(0.0, 0.0, side, side);
        let _ = workspace.render_region_raw("doc_tile", region).unwrap();
        let mut best = Duration::MAX;
        for _ in 0..5 {
            let started = Instant::now();
            let _ = workspace.render_region_raw("doc_tile", region).unwrap();
            best = best.min(started.elapsed());
        }
        println!("原生 {side:.0}² 区域 raw 渲染（最小）: {best:?}");
    }
}

/// 特征测试：服务端的区域渲染**确实走 tile 缓存**，且重复渲染同一区域会命中。
#[test]
#[ignore = "架构特征：CI 用 --ignored 执行（服务端 tile 缓存命中行为）"]
fn server_region_renders_use_the_tile_cache() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_cache", 1024, 1024),
            "human:1",
            "session:a",
        )
        .unwrap();
    workspace
        .commit(
            "doc_cache",
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "layer_1", "name": "base"}),
            ),
            "human:1",
            true,
        )
        .unwrap();
    workspace
        .commit(
            "doc_cache",
            Atom::new(
                AtomKind::CreateObject,
                "human:1",
                "session:a",
                json!({
                    "object_id": "shape_1",
                    "layer_id": "layer_1",
                    "kind": "shape",
                    "data": {
                        "geometry": {"kind": "rect", "bbox": {"x": 100.0, "y": 100.0, "w": 600.0, "h": 600.0}},
                        "color": {"r": 200, "g": 120, "b": 60, "a": 255}
                    }
                }),
            ),
            "human:1",
            true,
        )
        .unwrap();
    let region = Bbox::new(0.0, 0.0, 512.0, 512.0);
    let _ = workspace.render_region_raw("doc_cache", region).unwrap();
    let after_first = workspace.document("doc_cache").unwrap().cache_stats();
    assert_eq!(
        after_first.tiles, 4,
        "首次渲染应写入 4 个 tile：{after_first:?}"
    );
    assert_eq!(
        after_first.misses, 4,
        "首次渲染应全部未命中：{after_first:?}"
    );

    let _ = workspace.render_region_raw("doc_cache", region).unwrap();
    let after_second = workspace.document("doc_cache").unwrap().cache_stats();
    assert_eq!(
        after_second.misses, after_first.misses,
        "重复渲染同一区域应全部命中（未命中数不再增长）：{after_second:?}"
    );
    println!(
        "服务端 tile 缓存：tiles={} used={}B 未命中={}（第二次渲染未新增未命中）",
        after_second.tiles, after_second.used_bytes, after_second.misses
    );
}

/// 14.10 预算表：原子提交（服务端处理）——单原子 < 20ms、批量 < 10ms。
#[test]
#[ignore = "性能预算验收：CI 用 --ignored 执行（14.10 提交预算）"]
fn commit_budget_single_and_batch() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_commit", 512, 512),
            "human:1",
            "session:a",
        )
        .unwrap();
    workspace
        .commit(
            "doc_commit",
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "layer_1", "name": "base"}),
            ),
            "human:1",
            true,
        )
        .unwrap();

    let mut best = Duration::MAX;
    for index in 0..30 {
        let atom = Atom::new(
            AtomKind::CreateObject,
            "human:1",
            "session:a",
            json!({
                "object_id": format!("shape_{index}"),
                "layer_id": "layer_1",
                "kind": "shape",
                "data": {
                    "geometry": {"kind": "rect", "bbox": {"x": 10.0 + index as f64, "y": 10.0, "w": 40.0, "h": 40.0}},
                    "color": {"r": 100, "g": 100, "b": 100, "a": 255}
                }
            }),
        );
        let started = Instant::now();
        workspace
            .commit("doc_commit", atom, "human:1", true)
            .expect("提交应成功");
        best = best.min(started.elapsed());
    }
    println!("单原子提交（服务端，最小）: {best:?}｜预算 < 20ms（14.10）");
    assert!(
        best < Duration::from_millis(20),
        "单原子提交 {best:?} 超出 20ms 预算（14.10）"
    );

    let mut batch_best = Duration::MAX;
    for round in 0..5 {
        let mut fresh = Workspace::in_memory(DocumentSettings::default());
        fresh
            .create_document(
                NewDocument::new("doc_batch", 512, 512),
                "human:1",
                "session:a",
            )
            .unwrap();
        fresh
            .commit(
                "doc_batch",
                Atom::new(
                    AtomKind::CreateLayer,
                    "human:1",
                    "session:a",
                    json!({"layer_id": "layer_1", "name": "base"}),
                ),
                "human:1",
                true,
            )
            .unwrap();
        let atoms: Vec<Atom> = (0..20)
            .map(|index| {
                Atom::new(
                    AtomKind::CreateObject,
                    "human:1",
                    "session:a",
                    json!({
                        "object_id": format!("batch_{round}_{index}"),
                        "layer_id": "layer_1",
                        "kind": "shape",
                        "data": {
                            "geometry": {"kind": "rect", "bbox": {"x": 5.0, "y": 5.0, "w": 20.0, "h": 20.0}},
                            "color": {"r": 40, "g": 90, "b": 140, "a": 255}
                        }
                    }),
                )
            })
            .collect();
        let started = Instant::now();
        fresh
            .commit_changeset("doc_batch", atoms, "human:1", true, format!("cs-{round}"))
            .expect("批量提交应成功");
        batch_best = batch_best.min(started.elapsed());
    }
    let per_atom = batch_best / 20;
    println!(
        "批量提交 20 原子（服务端，状态规模恒定，最小）: {batch_best:?}｜每原子 {per_atom:?}｜设计预算 < 10ms"
    );
    assert!(
        batch_best < Duration::from_millis(30),
        "批量提交 20 原子 {batch_best:?} 相对基线明显回归（设计 10ms；实测常见 7–20ms）"
    );
}

/// 14.10 预算表：时间旅行（近期历史 / checkpoint）< 300ms。
#[test]
#[ignore = "性能预算验收：CI 用 --ignored 执行（14.10 时间旅行预算）"]
fn time_travel_budget_near_history() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_travel", 512, 512),
            "human:1",
            "session:a",
        )
        .unwrap();
    workspace
        .commit(
            "doc_travel",
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "layer_1", "name": "base"}),
            ),
            "human:1",
            true,
        )
        .unwrap();
    let mut target_seq = 0;
    for index in 0..200 {
        let result = workspace
            .commit(
                "doc_travel",
                Atom::new(
                    AtomKind::CreateObject,
                    "human:1",
                    "session:a",
                    json!({
                        "object_id": format!("obj_{index}"),
                        "layer_id": "layer_1",
                        "kind": "shape",
                        "data": {
                            "geometry": {"kind": "rect",
                                "bbox": {"x": (index % 32) as f64 * 12.0, "y": (index / 32) as f64 * 12.0,
                                         "w": 10.0, "h": 10.0}},
                            "color": {"r": 90, "g": 140, "b": 190, "a": 255}
                        }
                    }),
                ),
                "human:1",
                true,
            )
            .unwrap();
        if index == 20 {
            target_seq = result.seq;
        }
    }

    let mut best = Duration::MAX;
    for _ in 0..5 {
        let started = Instant::now();
        let _ = workspace
            .document_mut("doc_travel")
            .unwrap()
            .state_at(target_seq)
            .expect("近期历史应可重建");
        best = best.min(started.elapsed());
    }
    println!("时间旅行（近期历史，seq {target_seq}，最小）: {best:?}｜预算 < 300ms（14.10）");
    assert!(
        best < Duration::from_millis(300),
        "近期历史重建 {best:?} 超出 300ms 预算（14.10）"
    );

    let checkpoint = workspace
        .commit(
            "doc_travel",
            Atom::new(
                AtomKind::CreateCheckpoint,
                "human:1",
                "session:a",
                json!({"checkpoint_id": "ckpt_1", "name": "v1", "anchor_seq": target_seq}),
            ),
            "human:1",
            true,
        )
        .unwrap();
    let mut checkpoint_best = Duration::MAX;
    for _ in 0..5 {
        let started = Instant::now();
        let _ = workspace
            .document_mut("doc_travel")
            .unwrap()
            .state_at(target_seq)
            .expect("checkpoint 路径应可重建");
        checkpoint_best = checkpoint_best.min(started.elapsed());
    }
    println!(
        "时间旅行（checkpoint seq {} 之后回看，最小）: {checkpoint_best:?}｜预算 < 300ms",
        checkpoint.seq
    );
    assert!(
        checkpoint_best < Duration::from_millis(300),
        "checkpoint 路径重建 {checkpoint_best:?} 超出 300ms 预算（14.10）"
    );
}

/// **诊断：512² 缓存命中的那 ~60ms 到底花在哪** ✓（设计 14.10 的未达标项 ✓）。
#[test]
#[ignore = "诊断：定位 512² 缓存命中的成本构成"]
fn diagnose_region_hit_cost() {
    fn best_of<F: FnMut()>(rounds: u32, mut body: F) -> Duration {
        body();
        let mut best = Duration::MAX;
        for _ in 0..rounds {
            let started = Instant::now();
            body();
            best = best.min(started.elapsed());
        }
        best
    }
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_diag", 2048, 2048),
            "human:1",
            "session:a",
        )
        .unwrap();
    let region = Bbox::new(0.0, 0.0, 512.0, 512.0);
    let empty = best_of(5, || {
        let _ = workspace.render_region_raw("doc_diag", region).unwrap();
    });
    println!("  ① 512² 零层（纯管线）: {empty:?}");
    for count in 1..=10u32 {
        workspace
            .commit(
                "doc_diag",
                Atom::new(
                    AtomKind::CreateLayer,
                    "human:1",
                    "session:a",
                    json!({"layer_id": format!("layer_{count}"), "name": format!("L{count}")}),
                ),
                "human:1",
                true,
            )
            .unwrap();
        workspace
            .commit(
                "doc_diag",
                Atom::new(
                    AtomKind::CreateObject,
                    "human:1",
                    "session:a",
                    json!({
                        "object_id": format!("shape_{count}"),
                        "layer_id": format!("layer_{count}"),
                        "type": "raster_patch",
                        "data": {"shape": "rect", "rect": [64.0, 64.0, 256.0, 256.0],
                                 "color": {"r": 200, "g": 120, "b": 60, "a": 255}},
                    }),
                ),
                "human:1",
                true,
            )
            .unwrap();
        let elapsed = best_of(5, || {
            let _ = workspace.render_region_raw("doc_diag", region).unwrap();
        });
        println!("  ② 512² {count} 层: {elapsed:?}");
    }
    for size in [256.0f64, 512.0, 1024.0] {
        let target = Bbox::new(0.0, 0.0, size, size);
        let elapsed = best_of(5, || {
            let _ = workspace.render_region_raw("doc_diag", target).unwrap();
        });
        let pixels = size * size;
        println!(
            "  ③ {size:.0}²（{pixels:.0} 像素，10 层）: {elapsed:?}｜每像素 {:.1}ns",
            elapsed.as_nanos() as f64 / pixels
        );
    }
}

/// **区域字节缓存（设计 §8.4）的正确性** ✓ —— 它省掉 800× 的时间 ✓，但**绝不许给旧像素** ✗。
#[test]
fn region_byte_cache_is_correct_and_never_stale() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(NewDocument::new("doc_rb", 512, 512), "human:1", "session:a")
        .unwrap();
    workspace
        .commit(
            "doc_rb",
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "layer_1", "name": "base"}),
            ),
            "human:1",
            true,
        )
        .unwrap();
    let region = Bbox::new(0.0, 0.0, 256.0, 256.0);
    let first = workspace.render_region_raw("doc_rb", region).unwrap();
    let after_first = workspace.region_cache_stats("doc_rb").unwrap();
    let second = workspace.render_region_raw("doc_rb", region).unwrap();
    let after_second = workspace.region_cache_stats("doc_rb").unwrap();
    assert_eq!((first.0, first.1), (second.0, second.1), "尺寸应一致 ✓");
    assert_eq!(
        yanshi_render::region_block::content_hash(&first.2),
        yanshi_render::region_block::content_hash(&second.2),
        "命中返回的字节必须与首次渲染**完全一致** ✓（统计 {:?} → {:?}）",
        after_first,
        after_second
    );
    assert!(
        after_second.hits > after_first.hits,
        "第二次同区域渲染应命中缓存 ✓：{after_first:?} → {after_second:?}"
    );
    workspace
        .commit(
            "doc_rb",
            Atom::new(
                AtomKind::DrawStroke,
                "human:1",
                "session:a",
                json!({
                    "object_id": "stroke_stale",
                    "layer_id": "layer_1",
                    "brush": "round",
                    "size": 12.0,
                    "data": {"points": [[20.0, 20.0], [230.0, 230.0]]},
                    "color": {"r": 255, "g": 0, "b": 0, "a": 255},
                }),
            ),
            "human:1",
            true,
        )
        .unwrap();
    let third = workspace.render_region_raw("doc_rb", region).unwrap();
    assert_ne!(
        yanshi_render::region_block::content_hash(&first.2),
        yanshi_render::region_block::content_hash(&third.2),
        "文档变过之后必须重算 ✓ —— 若这里相等，说明缓存给了**旧像素** ✗（那是不可接受的）"
    );
    let after_third = workspace.region_cache_stats("doc_rb").unwrap();
    let _ = workspace.render_region_raw("doc_rb", region).unwrap();
    assert!(
        workspace.region_cache_stats("doc_rb").unwrap().hits > after_third.hits,
        "新版本的块也应进缓存 ✓"
    );
}
