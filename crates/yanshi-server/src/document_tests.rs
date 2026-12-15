use super::*;
use yanshi_core::blob::MemoryBlobStore;

fn document() -> Document {
    let store = Arc::new(MemoryBlobStore::new());
    Document::create(
        store,
        NewDocument::new("doc_1", 64, 64),
        "human:1",
        "session:a",
        DocumentSettings::default(),
    )
    .unwrap()
}

/// **重复 `seq` 必须能修**（第 1505 轮；外部 `§238` 的数据丢失事故）
#[test]
fn repair_duplicate_seqs_keeps_every_atom_and_only_renumbers() {
    let mut atoms = drawing_atoms();
    let first_seq = atoms[0].seq;
    atoms[1].seq = first_seq;
    let before_ids: Vec<String> = atoms.iter().map(|a| a.id.to_string()).collect();
    let before_len = atoms.len();
    let max_seq = atoms.iter().map(|a| a.seq).max().unwrap();

    let repaired = repair_duplicate_seqs(atoms);

    assert_eq!(repaired.len(), before_len, "修复不许丢原子");
    let after_ids: Vec<String> = repaired.iter().map(|a| a.id.to_string()).collect();
    assert_eq!(after_ids, before_ids, "修复不许改原子顺序或 id");
    let mut seqs: Vec<_> = repaired.iter().map(|a| a.seq).collect();
    let n = seqs.len();
    seqs.sort_unstable();
    seqs.dedup();
    assert_eq!(seqs.len(), n, "修复后不许有重复 seq");
    let pushed = repaired.iter().filter(|a| a.seq > max_seq).count();
    assert_eq!(
        pushed, 1,
        "应当**恰好一个**原子被推到 max 之后，实测 {pushed}"
    );
    assert_eq!(repaired[0].seq, first_seq, "第一个原子不该被动");
}

fn drawing_atoms() -> Vec<Atom> {
    vec![
        Atom::new(
            AtomKind::CreateLayer,
            "human:1",
            "session:a",
            json!({"layer_id": "layer_1"}),
        ),
        Atom::new(
            AtomKind::DrawStroke,
            "human:1",
            "session:a",
            json!({
                "object_id": "obj_1",
                "layer_id": "layer_1",
                "data": {"points": [[8.0, 8.0], [40.0, 24.0]], "size": 5.0, "color": [0.0, 0.0, 0.0, 1.0]},
            }),
        ),
    ]
}

/// 预览降采样档位表（P-01 M1）：档位由长边决定，与短边无关。
#[test]
fn preview_lod_for_caps_long_edge_at_1600() {
    assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 6064.0, 4040.0)), 2);
    assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 1600.0, 900.0)), 0);
    assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 1601.0, 900.0)), 1);
    assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 800.0, 600.0)), 0);
    assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 8192.0, 8192.0)), 3);
    assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 100.0, 5000.0)), 2);
}

/// 预览落后超过上限 ⇒ `dirty_since` 必须直接返回 `Unknown`（第 191 轮）。
#[test]
fn dirty_since_returns_unknown_when_preview_is_far_behind() {
    let mut document = document();
    for atom in drawing_atoms() {
        document.commit(atom).expect("建图层与首笔应当成功");
    }
    for i in 0..(DIRTY_SCAN_LIMIT + 8) {
        let atom = Atom::new(
            AtomKind::DrawStroke,
            "human:1",
            "session:a",
            json!({
                "object_id": format!("obj_extra_{i}"),
                "layer_id": "layer_1",
                "data": {"points": [[8.0, 8.0], [40.0, 24.0]], "size": 5.0,
                         "color": [0.0, 0.0, 0.0, 1.0]}
            }),
        );
        document.commit(atom).expect("后续笔画应当成功");
    }
    let head = document.log.head_seq();
    assert!(head > DIRTY_SCAN_LIMIT, "样本要够大：head={head}");

    dirty_scan_steps_reset();
    let far = document.dirty_since(0);
    let far_steps = dirty_scan_steps();
    assert_eq!(
        far_steps, 0,
        "落后 {head} 步（上限 {DIRTY_SCAN_LIMIT}）⇒ 不许扫描任何一步"
    );
    assert!(
        matches!(far, PreviewDirty::Unknown),
        "早退必须给出 Unknown（整幅）"
    );

    dirty_scan_steps_reset();
    let near_from = head - (DIRTY_SCAN_LIMIT - 1);
    let _ = document.dirty_since(near_from);
    let near_steps = dirty_scan_steps();
    assert!(
        near_steps > 0 && near_steps <= DIRTY_SCAN_LIMIT as usize,
        "落后 {} 步（上限 {DIRTY_SCAN_LIMIT}）⇒ 应当扫 {near_steps} 步，且不超过上限",
        head - near_from
    );

    dirty_scan_steps_reset();
    assert!(
        matches!(document.dirty_since(head), PreviewDirty::Clean),
        "落后 0 ⇒ Clean"
    );
    assert_eq!(dirty_scan_steps(), 0, "落后 0 ⇒ 不扫");
}

#[test]
fn create_commits_document_atom_and_sets_state() {
    let document = document();
    assert_eq!(document.head_seq(), 1);
    assert_eq!(document.state().width, 64);
    assert_eq!(document.atom_count(), 1);
    assert_eq!(document.render_watermark(), 0);
}

#[test]
fn commit_reports_dirty_tiles_and_attributes() {
    let mut document = document();
    for atom in drawing_atoms() {
        let result = document.commit(atom).unwrap();
        assert!(!result.duplicate);
        assert!(result.head_seq >= 2);
    }
    let result = document
        .commit(Atom::new(
            AtomKind::Supersede,
            "human:1",
            "session:a",
            json!({"object_id": "obj_1", "data": {"points": [[8.0, 8.0]], "size": 3.0}}),
        ))
        .unwrap();
    assert_eq!(result.dirty_kind, "geometry");
    assert!(result.dirty_bbox.is_some());
    assert!(!result.dirty_tiles.is_empty(), "修改必须失效 tile");
    assert!(result.job_id.is_none(), "普通原子不产生 job");
}

#[test]
fn duplicate_atom_is_idempotent_and_not_rebroadcast() {
    let mut document = document();
    let atom = drawing_atoms().remove(0);
    let first = document.commit(atom.clone()).unwrap();
    let web = document.subscribe("session:web", PushChannel::WebSocket);
    let second = document.commit(atom).unwrap();
    assert!(second.duplicate);
    assert_eq!(second.seq, first.seq);
    assert_eq!(document.broadcaster().queued(web), 0, "重复提交不广播");
}

#[test]
fn heavy_atoms_create_jobs_and_render_completes_them() {
    let mut document = document();
    for atom in drawing_atoms() {
        document.commit(atom).unwrap();
    }
    let result = document
        .commit(Atom::new(
            AtomKind::Liquify,
            "human:1",
            "session:a",
            json!({"object_id": "obj_1", "region": {"x": 0, "y": 0, "w": 8, "h": 8}}),
        ))
        .unwrap();
    let job_id = result.job_id.expect("重型原子应产生 job");
    let job = document
        .jobs_mut()
        .get(&job_id, yanshi_core::now_ms())
        .unwrap();
    assert_eq!(job.status, JobStatus::Submitted);
    assert_eq!(job.kind, "liquify");

    let completed = document.run_pending_jobs().unwrap();
    assert_eq!(completed, vec![job_id.clone()]);
    let job = document
        .jobs_mut()
        .get(&job_id, yanshi_core::now_ms())
        .unwrap();
    assert_eq!(job.status, JobStatus::Committed);
}

#[test]
fn render_region_stages_png_into_cas_and_updates_watermark() {
    let mut document = document();
    for atom in drawing_atoms() {
        document.commit(atom).unwrap();
    }
    let preview = document
        .render_region(Bbox::new(0.0, 0.0, 16.0, 16.0))
        .unwrap();
    assert_eq!((preview.width, preview.height), (16, 16));
    assert_eq!(preview.mime_type, "image/png");
    assert!(preview.bytes > 0);
    assert!(preview.url.starts_with("yanshi://blob/sha256:"));
    assert!(document.store().exists(&preview.blob_hash));
    let png = document.store().get(&preview.blob_hash).unwrap();
    assert_eq!(
        &png[0..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
    );
    assert_eq!(document.render_watermark(), document.head_seq());

    let status = document
        .render_status(&preview_status_atom(&document))
        .unwrap();
    assert!(status.rendered);
}

fn preview_status_atom(document: &Document) -> String {
    document.log().head_atom().unwrap().id.clone()
}

#[test]
fn render_status_reports_unrendered_atoms() {
    let mut document = document();
    for atom in drawing_atoms() {
        document.commit(atom).unwrap();
    }
    let head = document.log().head_atom().unwrap().id.clone();
    let status = document.render_status(&head).unwrap();
    assert!(!status.rendered, "提交后未渲染，水位落后");
    assert_eq!(status.rendered_seq, 0);

    document
        .render_region(Bbox::new(0.0, 0.0, 8.0, 8.0))
        .unwrap();
    let status = document.render_status(&head).unwrap();
    assert!(status.rendered);
    assert_eq!(status.rendered_seq, document.head_seq());
    assert!(document.render_status("atom_missing").is_err());
}

#[test]
fn thumbnails_are_staged_and_broadcast() {
    let mut document = document();
    for atom in drawing_atoms() {
        document.commit(atom).unwrap();
    }
    let web = document.subscribe("session:web", PushChannel::WebSocket);
    let thumb = document.thumbnail(ThumbKind::Doc64, None).unwrap();
    assert_eq!((thumb.width, thumb.height), (64, 64));
    assert_eq!(thumb.thumb_kind, Some(ThumbKind::Doc64));
    assert!(document.store().exists(&thumb.blob_hash));
    assert_eq!(
        document.broadcaster().queued(web),
        1,
        "缩略图更新是数据流事件"
    );
}

#[test]
fn declare_head_jumps_evaluation_origin_and_full_invalidates() {
    let mut document = document();
    for atom in drawing_atoms() {
        document.commit(atom).unwrap();
    }
    let layer_atom = document
        .log()
        .atoms()
        .iter()
        .find(|atom| atom.kind == AtomKind::CreateLayer)
        .unwrap()
        .id
        .clone();
    let declare = document.declare_head_atom(
        "human:1",
        "session:a",
        HeadBase::Atom(layer_atom),
        Some("revert_to"),
    );
    let result = document.commit(declare).unwrap();
    assert_eq!(result.dirty_kind, "full");
    assert_eq!(result.dirty_tiles.len(), 1, "64×64 文档只有一个 tile");
    assert_eq!(document.state().eval_origin_seq(), result.seq);
}

#[test]
fn reopen_from_log_reproduces_state() {
    let store = Arc::new(MemoryBlobStore::new());
    let mut document = Document::create(
        store.clone(),
        NewDocument::new("doc_1", 32, 32)
            .with_background(json!({"r": 0, "g": 0, "b": 0, "a": 255})),
        "human:1",
        "session:a",
        DocumentSettings::default(),
    )
    .unwrap();
    for atom in drawing_atoms() {
        document.commit(atom).unwrap();
    }
    let atoms = document.log().atoms().to_vec();
    let mut reopened = Document::open(store, "doc_1", atoms, DocumentSettings::default()).unwrap();
    assert_eq!(reopened.head_seq(), document.head_seq());
    assert_eq!(reopened.state(), document.state());
    assert_eq!(reopened.render_watermark(), reopened.head_seq());
    reopened.mark_rendered(reopened.head_seq(), None);
    assert_eq!(reopened.render_watermark(), reopened.head_seq());
}

#[test]
fn tokens_gate_remote_access_but_not_stdio() {
    let mut document = document();
    let (token, evicted) = document.issue_token("human:2", Role::Viewer);
    assert_eq!(evicted, 0, "一枚令牌不该触发淘汰");
    let principal = document
        .authorize(None, TransportKind::Stdio, "local:stdio")
        .unwrap();
    assert_eq!(principal.role, Role::Owner);
    assert!(document.authorize(None, TransportKind::Http, "x").is_err());
    let principal = document
        .authorize(Some(&token), TransportKind::Http, "x")
        .unwrap();
    assert_eq!(principal.actor, "human:2");
    assert!(!principal.role.can_edit());
}

#[test]
fn blob_gc_keeps_history_after_revert() {
    let mut document = document();
    for atom in drawing_atoms() {
        document.commit(atom).unwrap();
    }
    let head_before = document.head_seq();
    let (report, plan) = document
        .collect_garbage(yanshi_core::now_ms() + 30 * 24 * 60 * 60 * 1000)
        .unwrap();
    assert_eq!(report.deleted.len(), 0, "没有孤儿可清理");
    assert_eq!(plan.historical.len(), 0, "当前状态没有历史级 blob");
    assert_eq!(head_before, document.head_seq());
}

/// **P2-7**：分块刷新缩略图必须与整幅刷新**逐字节相同** ✓。
#[test]
fn document_preview_thumb_banded_matches_whole() {
    fn synthetic_render(width: u32, height: u32) -> RegionRender {
        let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let checker = if (x / 3 + y / 3) % 2 == 0 { 0u8 } else { 255u8 };
                rgba8.extend_from_slice(&[
                    ((x * 7 + y * 13) % 256) as u8 ^ checker,
                    ((x * 3 + y * 11) % 256) as u8,
                    ((x * 5 + y * 17) % 256) as u8 ^ checker,
                    255,
                ]);
            }
        }
        RegionRender {
            bbox: Bbox::new(0.0, 0.0, width as f64, height as f64),
            width,
            height,
            rgba8,
            buffer: None,
            tiles: Vec::new(),
            stats: RenderStats::default(),
        }
    }

    fn check_case(doc_w: u32, doc_h: u32, region: Bbox, render: &RegionRender) {
        let doc_size = Bbox::new(0.0, 0.0, doc_w as f64, doc_h as f64);
        let mut whole = Thumb::new(ThumbKind::Doc256);
        let blocks = whole.dirty_blocks_for(&region, doc_size);
        let buffer = Buffer::from_f32(
            0,
            0,
            render.width,
            render.height,
            &linear_premul_from_u8x4(&render.rgba8),
        )
        .expect("整幅缓冲尺寸应当匹配");
        whole.update_blocks_from_region(&buffer, region, doc_size, &blocks);
        let mut banded = Thumb::new(ThumbKind::Doc256);
        let blocks = banded.dirty_blocks_for(&region, doc_size);
        Document::refresh_thumb_banded(&mut banded, render, region, doc_size, &blocks)
            .expect("分带刷新应当成功");
        assert_eq!(
            banded.rgba8, whole.rgba8,
            "分带与整幅的缩略图像素必须逐字节相同（{doc_w}×{doc_h}，region {region:?}）"
        );
        assert_eq!(
            banded.stats, whole.stats,
            "分带与整幅的 stats 必须相同（{doc_w}×{doc_h}，region {region:?}）"
        );
    }

    for (w, h) in [(4000, 3200), (2000, 1600), (1999, 1237), (64, 48)] {
        let render = synthetic_render(w, h);
        let region = Bbox::new(0.0, 0.0, w as f64, h as f64);
        check_case(w, h, region, &render);
    }
    let render = synthetic_render(1000, 800);
    let mut partial = render;
    partial.bbox = Bbox::new(500.0, 400.0, 1000.0, 800.0);
    check_case(2000, 1600, partial.bbox, &partial);
}

#[test]
fn revert_and_reapply_use_incremental_fold_without_full_replay() {
    let mut doc = document();
    let mut stroke_atom_id = None;
    for atom in drawing_atoms() {
        if atom.kind == AtomKind::DrawStroke {
            stroke_atom_id = Some(atom.id.clone());
        }
        doc.commit(atom).unwrap();
    }
    let target_id = stroke_atom_id.expect("drawing_atoms should include DrawStroke");
    let (inc_before, reb_before, full_before, replayed_before) = doc.fold_counters();

    let revert = Atom::new(
        AtomKind::Revert,
        "human:1",
        "sess:1",
        json!({ "target": target_id }),
    );
    let revert_res = doc.commit_as(revert, "human:1", true, None).unwrap();
    assert!(!revert_res.duplicate);
    assert!(doc.state().objects.is_empty());

    let reapply = Atom::new(
        AtomKind::Reapply,
        "human:1",
        "sess:1",
        json!({ "target": target_id }),
    );
    let reapply_res = doc.commit_as(reapply, "human:1", true, None).unwrap();
    assert!(!reapply_res.duplicate);
    assert_eq!(doc.state().objects.len(), 1);

    let (inc_after, reb_after, full_after, replayed_after) = doc.fold_counters();
    assert_eq!(
        inc_after,
        inc_before + 2,
        "revert & reapply should fold incrementally"
    );
    assert_eq!(reb_after, reb_before, "no rebase expected");
    assert_eq!(full_after, full_before, "no full fold replay expected");
    assert_eq!(
        replayed_after,
        replayed_before + 2,
        "only the 2 incremental atoms should be accounted"
    );
}

#[test]
fn region_cache_version_tracks_mutations_and_hits() {
    let mut doc = document();
    for atom in drawing_atoms() {
        doc.commit(atom).unwrap();
    }
    let v1 = doc.state_version;
    let full = Bbox::new(
        0.0,
        0.0,
        doc.state().width as f64,
        doc.state().height as f64,
    );
    let _ = doc.render_region_raw(full).unwrap();
    let hits_before = doc.region_cache_stats().hits;
    let _ = doc.render_region_raw(full).unwrap();
    assert_eq!(doc.region_cache_stats().hits, hits_before + 1);

    let obj_id = doc.state().objects.keys().next().unwrap().clone();
    let mv = Atom::new(
        AtomKind::Move,
        "human:1",
        "sess:1",
        json!({ "object_id": obj_id, "delta": { "dx": 12.0, "dy": -5.0 } }),
    );
    doc.commit(mv).unwrap();
    assert!(doc.state_version > v1);
    let v2 = doc.state_version;
    let _ = doc.render_region_raw(full).unwrap();
    assert_eq!(doc.region_cache_stats().hits, hits_before + 1);

    doc.rebuild().unwrap();
    assert!(doc.state_version > v2);
}

#[test]
fn log_since_matches_full_filter_across_boundaries() {
    let mut doc = document();
    for atom in drawing_atoms() {
        doc.commit(atom).unwrap();
    }
    let head = doc.head_seq();
    for since in [0, 1, head.saturating_sub(1), head, head + 5] {
        let fast: Vec<Seq> = doc.log_since(since).into_iter().map(|a| a.seq).collect();
        let full: Vec<Seq> = doc
            .log()
            .iter()
            .filter(|a| a.seq > since)
            .map(|a| a.seq)
            .collect();
        assert_eq!(fast, full, "mismatch for since={since}");
    }
}

#[test]
fn incremental_tile_cache_draw_move_layer_prop_matches_fresh_rebuild() {
    let mut doc = document();
    for atom in drawing_atoms() {
        doc.commit(atom).unwrap();
    }
    let full = Bbox::new(
        0.0,
        0.0,
        doc.state().width as f64,
        doc.state().height as f64,
    );
    let (_w0, _h0, _px0) = doc.render_region_raw(full).unwrap();
    assert!(
        !doc.complete_tiles.is_empty(),
        "warming full canvas should populate complete_tiles"
    );
    let tiles_after_warm = doc.complete_tiles.len();

    let stroke = Atom::new(
        AtomKind::DrawStroke,
        "human:1",
        "sess:1",
        json!({
            "object_id": "stroke_inc_1",
            "layer_id": "layer_1",
            "brush": "round",
            "color": { "r": 20, "g": 120, "b": 220, "a": 255 },
            "size": 10.0,
            "points": [
                { "x": 40.0, "y": 40.0, "pressure": 1.0 },
                { "x": 120.0, "y": 80.0, "pressure": 1.0 }
            ]
        }),
    );
    doc.commit_as(stroke, "human:1", true, None).unwrap();
    assert_eq!(
        doc.complete_tiles.len(),
        tiles_after_warm,
        "DrawStroke should update cached tiles without evicting complete_tiles"
    );
    let (w1, h1, inc_px_draw) = doc.render_region_raw(full).unwrap();

    let mv = Atom::new(
        AtomKind::Move,
        "human:1",
        "sess:1",
        json!({ "object_id": "stroke_inc_1", "delta": { "dx": 24.0, "dy": 16.0 } }),
    );
    doc.commit_as(mv, "human:1", true, None).unwrap();
    assert_eq!(
        doc.complete_tiles.len(),
        tiles_after_warm,
        "Move should recomposite cached tiles without evicting complete_tiles"
    );
    let (w2, h2, inc_px_move) = doc.render_region_raw(full).unwrap();

    let set_op = Atom::new(
        AtomKind::SetProperty,
        "human:1",
        "sess:1",
        json!({ "layer_id": "layer_1", "key": "opacity", "value": 0.6 }),
    );
    doc.commit_as(set_op, "human:1", true, None).unwrap();
    assert_eq!(
        doc.complete_tiles.len(),
        tiles_after_warm,
        "layer opacity SetProperty should recomposite without evicting complete_tiles"
    );
    let (w3, h3, inc_px_prop) = doc.render_region_raw(full).unwrap();
    assert_eq!((w1, h1), (w2, h2));
    assert_eq!((w2, h2), (w3, h3));
    assert_ne!(inc_px_draw, inc_px_move);
    assert_ne!(inc_px_move, inc_px_prop);

    doc.rebuild().unwrap();
    assert!(doc.complete_tiles.is_empty());
    let (wf, hf, fresh_px) = doc.render_region_raw(full).unwrap();
    assert_eq!((w3, h3), (wf, hf));
    let max_diff = inc_px_prop
        .iter()
        .zip(fresh_px.iter())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(
        max_diff <= 1,
        "incremental tile-cached render must match fresh rebuild within <= 1 LSB, got {max_diff}"
    );
}
