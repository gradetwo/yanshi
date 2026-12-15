use super::*;

fn rect_atom(layer: &str, object: &str, x: f64, y: f64, w: f64, h: f64, green: u8) -> Atom {
    Atom::new(
        AtomKind::DrawShape,
        "human:1".to_owned(),
        "session:test".to_owned(),
        json!({
            "layer_id": layer,
            "object_id": object,
            "data": {
                "geometry": {"kind": "rect", "bbox": {"x": x, "y": y, "w": w, "h": h}},
                "color": {"r": 200, "g": green, "b": 40, "a": 255},
            },
        }),
    )
}

#[test]
fn step_comes_from_frame_every_then_duration_then_default() {
    assert_eq!(compute_step(1000, Some(10), None, 30, 1800), 10);
    assert_eq!(compute_step(1000, Some(10), Some(5.0), 30, 1800), 10);
    assert_eq!(compute_step(1000, None, Some(5.0), 30, 1800), 7);
    assert_eq!(compute_step(1000, None, None, 30, 1800), 10);
    assert_eq!(compute_step(50, Some(0), None, 30, 1800), 1);
}

#[test]
fn max_frames_enlarges_the_step_instead_of_truncating() {
    let step = compute_step(1_000_000, Some(10), None, 30, 1800);
    assert_eq!(step, 556);
    let plan = plan_capture_counts(1_000_000, step);
    assert!(plan.len() <= 1800, "帧数应被压回上限内：{}", plan.len());
    assert_eq!(plan.last(), Some(&1_000_000), "最后一帧恒为终态");
}

#[test]
fn capture_plan_always_ends_at_the_final_atom() {
    assert_eq!(plan_capture_counts(0, 10), Vec::<usize>::new());
    assert_eq!(plan_capture_counts(1, 10), vec![1]);
    assert_eq!(plan_capture_counts(20, 10), vec![10, 20]);
    assert_eq!(plan_capture_counts(25, 10), vec![10, 20, 25]);
    assert_eq!(plan_capture_counts(105, 10).last(), Some(&105));
}

#[test]
fn output_size_never_upscales_and_stays_even() {
    assert_eq!(output_size(800, 600, 2048), (800, 600));
    assert_eq!(output_size(4096, 2048, 2048), (2048, 1024));
    assert_eq!(output_size(801, 601, 2048), (800, 600));
    let (w, h) = output_size(3840, 2160, 1000);
    assert_eq!(w % 2, 0);
    assert_eq!(h % 2, 0);
    assert!(w <= 1000 && h <= 2160, "只缩不放：{w}×{h}");
    assert_eq!(output_size(0, 100, 2048), (0, 0));
}

#[test]
fn flatten_composites_transparency_onto_white() {
    let rgba = vec![
        10, 20, 30, 0, // 透明
        10, 20, 30, 255, // 不透明
        255, 0, 0, 128, // 半透明
    ];
    let rgb = flatten_to_rgb24(&rgba);
    assert_eq!(rgb.len(), 9);
    assert_eq!(&rgb[0..3], &[255, 255, 255]);
    assert_eq!(&rgb[3..6], &[10, 20, 30]);
    assert_eq!(&rgb[6..9], &[255, 127, 127]);
}

#[test]
fn ffmpeg_args_pin_the_encoder_contract() {
    let args = ffmpeg_args(640, 480, 30, 20, std::path::Path::new("out.part.mp4"));
    let joined = args.join(" ");
    assert!(joined.contains("-f rawvideo -pix_fmt rgb24 -s 640x480 -r 30 -i -"));
    assert!(joined.contains("-c:v libx264 -preset veryfast -crf 20"));
    assert!(joined.contains("-pix_fmt yuv420p"));
    assert!(args.last().map(String::as_str) == Some("out.part.mp4"));
}

#[test]
fn missing_ffmpeg_error_names_the_tool_and_the_install_paths() {
    let error = probe_ffmpeg_program("ffmpeg-that-does-not-exist-yanshi").unwrap_err();
    let detail = error.context.detail.as_deref().unwrap_or("");
    assert!(detail.contains("ffmpeg"), "要明说缺什么：{detail}");
    assert!(
        detail.contains("apt install ffmpeg"),
        "要有 Debian 装法：{detail}"
    );
    assert!(
        detail.contains("brew install ffmpeg"),
        "要有 macOS 装法：{detail}"
    );
    assert!(detail.contains("winget"), "要有 Windows 装法：{detail}");
}

#[test]
fn replay_with_a_fake_sink_produces_planned_frames_without_ffmpeg() {
    let store = std::sync::Arc::new(yanshi_core::MemoryBlobStore::new());
    let mut source = Document::create(
        store.clone(),
        crate::document::NewDocument::new("doc_tl", 64, 48),
        "human:1",
        "session:test",
        DocumentSettings::default(),
    )
    .unwrap();
    source
        .commit(Atom::new(
            AtomKind::CreateLayer,
            "human:1".to_owned(),
            "session:test".to_owned(),
            json!({"layer_id": "L1", "name": "图层1"}),
        ))
        .unwrap();
    for index in 0..9 {
        source
            .commit(rect_atom(
                "L1",
                &format!("s{index}"),
                4.0 + index as f64 * 6.0,
                8.0,
                5.0,
                24.0,
                (30 + index * 20) as u8,
            ))
            .unwrap();
    }
    let atoms = source.log().atoms().to_vec();
    let capture: BTreeSet<usize> = plan_capture_counts(atoms.len(), 5).into_iter().collect();
    assert_eq!(capture.len(), 3);
    let mut frames: Vec<Vec<u8>> = Vec::new();
    let mut progress: Vec<(usize, usize)> = Vec::new();
    let outcome = replay_frames(
        &atoms,
        store,
        DocumentSettings::default(),
        "doc_tl·timelapse-test",
        &capture,
        64,
        48,
        None,
        &mut |done, planned| progress.push((done, planned)),
        &mut |rgb| {
            frames.push(rgb.to_vec());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(outcome.frames, 3);
    assert!(
        outcome.warnings.is_empty(),
        "重放不应有拒收：{:?}",
        outcome.warnings
    );
    assert_eq!(progress, vec![(1, 3), (2, 3), (3, 3)]);
    for frame in &frames {
        assert_eq!(frame.len(), 64 * 48 * 3, "rgb24 帧大小 = 宽×高×3");
    }
    assert_ne!(frames[0], frames[2], "过程帧应当互不相同");
    let last = frames.last().unwrap();
    let has_last_color = last
        .chunks_exact(3)
        .any(|pixel| pixel[0] > 180 && pixel[1] > 170 && pixel[2] < 80);
    assert!(has_last_color, "最后一帧应包含最后一个形状的颜色");
    let (full_w, full_h, full_rgba) = source
        .render_region_raw(Bbox::new(0.0, 0.0, 64.0, 48.0))
        .unwrap();
    assert_eq!((full_w, full_h), (64, 48));
    assert_eq!(
        &flatten_to_rgb24(&full_rgba),
        last,
        "脏区增量帧必须与整幅渲染逐像素一致"
    );
}

/// **E2：段提交的终态必须与逐原子提交逐字段一致**（`replay_frames` 的
#[test]
fn commit_segment_as_matches_commit_as_and_counts_folds_by_segment() {
    let store = std::sync::Arc::new(yanshi_core::MemoryBlobStore::new());
    let mut source = Document::create(
        store.clone(),
        crate::document::NewDocument::new("doc_tl_seg", 64, 48),
        "human:1",
        "session:test",
        DocumentSettings::default(),
    )
    .unwrap();
    source
        .commit(Atom::new(
            AtomKind::CreateLayer,
            "human:1".to_owned(),
            "session:test".to_owned(),
            json!({"layer_id": "L1", "name": "图层1"}),
        ))
        .unwrap();
    for index in 0..9 {
        source
            .commit(rect_atom(
                "L1",
                &format!("s{index}"),
                4.0 + index as f64 * 6.0,
                8.0,
                5.0,
                24.0,
                (30 + index * 20) as u8,
            ))
            .unwrap();
    }
    let atoms = source.log().atoms().to_vec();
    let source_state = source.state().clone();

    let mut scratch = Document::open(
        store,
        "doc_tl_seg·scratch",
        Vec::new(),
        DocumentSettings::default(),
    )
    .unwrap();
    let mut phases = crate::timings::CommitPhases::default();
    let mut submitted = 0usize;
    for chunk in atoms.chunks(5) {
        let result = scratch
            .commit_segment_as(chunk.to_vec(), true, &mut phases)
            .unwrap();
        assert!(
            result.warnings.is_empty(),
            "段提交不应有折叠警告：{:?}",
            result.warnings
        );
        assert_eq!(
            result.atoms.len(),
            chunk.len(),
            "结果必须与段内原子一一对应"
        );
        assert!(
            result.atoms.iter().all(|outcome| outcome.error.is_none()),
            "段内原子不应被拒"
        );
        submitted += result.atoms.len();
    }
    assert_eq!(submitted, atoms.len());
    assert_eq!(
        scratch.state(),
        &source_state,
        "段提交终态必须与逐原子提交逐字段一致"
    );
    let (inc, _reb, full, replayed) = scratch.fold_counters();
    assert_eq!(
        full, 1,
        "`open()` 的 `rebuild()` 做一次空全量折叠 ⇒ 全量恰好 1 次（实测 {full}）"
    );
    assert_eq!(inc, 3, "3 段 ⇒ 增量步数应为 3（每段一次，实测 {inc}）");
    assert_eq!(
        replayed,
        atoms.len(),
        "重放原子数必须 ≈ N（实测 {replayed}，N={}）",
        atoms.len()
    );
}

/// **E2：含 revert 的段走逐原子回退，终态仍须一致**。
#[test]
fn commit_segment_with_revert_falls_back_and_still_matches() {
    let store = std::sync::Arc::new(yanshi_core::MemoryBlobStore::new());
    let mut source = Document::create(
        store.clone(),
        crate::document::NewDocument::new("doc_tl_rev", 64, 48),
        "human:1",
        "session:test",
        DocumentSettings::default(),
    )
    .unwrap();
    source
        .commit(Atom::new(
            AtomKind::CreateLayer,
            "human:1".to_owned(),
            "session:test".to_owned(),
            json!({"layer_id": "L1", "name": "图层1"}),
        ))
        .unwrap();
    let first = rect_atom("L1", "s0", 4.0, 8.0, 5.0, 24.0, 30);
    let target = first.id.clone();
    source.commit(first).unwrap();
    for index in 1..5 {
        source
            .commit(rect_atom(
                "L1",
                &format!("s{index}"),
                4.0 + index as f64 * 6.0,
                8.0,
                5.0,
                24.0,
                (30 + index * 20) as u8,
            ))
            .unwrap();
    }
    source
        .commit_as(
            Atom::new(
                AtomKind::Revert,
                "human:1".to_owned(),
                "session:test".to_owned(),
                json!({"target": target}),
            ),
            "human:1",
            true,
            None,
        )
        .unwrap();
    for index in 5..9 {
        source
            .commit(rect_atom(
                "L1",
                &format!("s{index}"),
                4.0 + index as f64 * 6.0,
                8.0,
                5.0,
                24.0,
                (30 + index * 20) as u8,
            ))
            .unwrap();
    }
    let atoms = source.log().atoms().to_vec();
    let source_state = source.state().clone();

    let mut scratch = Document::open(
        store,
        "doc_tl_rev·scratch",
        Vec::new(),
        DocumentSettings::default(),
    )
    .unwrap();
    let mut phases = crate::timings::CommitPhases::default();
    let result = scratch
        .commit_segment_as(atoms.clone(), true, &mut phases)
        .unwrap();
    assert_eq!(result.atoms.len(), atoms.len());
    assert_eq!(
        scratch.state(),
        &source_state,
        "含 revert 的段回退逐原子后，终态必须与逐原子提交一致"
    );
}

#[test]
fn blob_refs_are_classified_by_json_path_like_check_package() {
    let body = "a".repeat(64);
    let tile = "b".repeat(64);
    let other = "c".repeat(64);
    let both = "d".repeat(64);
    let atoms = vec![
        Atom::new(
            AtomKind::ImportImage,
            "human:1".to_owned(),
            "session:test".to_owned(),
            json!({
                "layer_id": "L1", "object_id": "o1",
                "bitmap": {"blob_hash": format!("sha256:{body}"), "mime_type": "image/x-yanshi-raw"},
                "tiles": format!("sha256:{tile}"),
                "refs": {"blobs": [format!("sha256:{both}")]}
            }),
        ),
        Atom::new(
            AtomKind::ImportImage,
            "human:1".to_owned(),
            "session:test".to_owned(),
            json!({
                "layer_id": "L1", "object_id": "o2",
                "tiles": format!("sha256:{both}"),
                "note": format!("sha256:{other}")
            }),
        ),
    ];
    let classes = classify_blob_refs(&atoms);
    assert_eq!(
        classes.get(&body),
        Some(&BlobSource::Body),
        "bitmap 路径 ⇒ 本体"
    );
    assert_eq!(
        classes.get(&tile),
        Some(&BlobSource::Tile),
        "tiles 路径 ⇒ 派生"
    );
    assert_eq!(
        classes.get(&other),
        Some(&BlobSource::Other),
        "无落点 ⇒ 其它"
    );
    assert_eq!(
        classes.get(&both),
        Some(&BlobSource::Body),
        "同一哈希既在 refs 又在 tiles ⇒ 本体胜出"
    );
}

#[test]
fn warning_hashes_are_extracted_with_or_without_prefix() {
    let hash = "e".repeat(64);
    let warning =
        format!("位图补丁缺少 blob ⇒ 这一块**没有画**（对象 o1，blob sha256:{hash}）：找不到");
    assert_eq!(extract_hex64(&warning), vec![hash.clone()]);
    assert_eq!(extract_hex64(&hash), vec![hash]);
    assert_eq!(
        extract_hex64("对象 01M5R960Z6599AZW81JSHEY000 没有哈希"),
        Vec::<String>::new(),
        "ULID 不是 64 位十六进制 ⇒ 不能误认成 blob"
    );
}

#[test]
fn replay_outcome_carries_apply_render_shrink_ms() {
    let store = std::sync::Arc::new(yanshi_core::MemoryBlobStore::new());
    let mut source = Document::create(
        store.clone(),
        crate::document::NewDocument::new("doc_tl_seg", 1024, 768),
        "human:1",
        "session:test",
        DocumentSettings::default(),
    )
    .unwrap();
    source
        .commit(Atom::new(
            AtomKind::CreateLayer,
            "human:1".to_owned(),
            "session:test".to_owned(),
            json!({"layer_id": "L1", "name": "图层1"}),
        ))
        .unwrap();
    for index in 0..400 {
        source
            .commit(rect_atom(
                "L1",
                &format!("s{index}"),
                f64::from(index % 40) * 25.0 + 4.0,
                f64::from(index / 40) * 70.0 + 8.0,
                5.0,
                24.0,
                (30 + index % 200) as u8,
            ))
            .unwrap();
    }
    let atoms = source.log().atoms().to_vec();
    let capture: BTreeSet<usize> = plan_capture_counts(atoms.len(), 10).into_iter().collect();
    assert_eq!(capture.len(), 41);
    let mut frames: Vec<Vec<u8>> = Vec::new();
    let wall = std::time::Instant::now();
    let outcome = replay_frames(
        &atoms,
        store,
        DocumentSettings::default(),
        "doc_tl_seg·timelapse-test",
        &capture,
        1024,
        768,
        None,
        &mut |_, _| {},
        &mut |rgb| {
            frames.push(rgb.to_vec());
            Ok(())
        },
    )
    .unwrap();
    let wall_ms = wall.elapsed().as_millis() as u64;
    assert_eq!(outcome.frames, 41);
    assert!(
        outcome.apply_ms + outcome.render_ms > 0,
        "400 原子 + 41 帧的重放必须量到时间（apply {} ms + render {} ms）：\
             否则这条断言测不出计时",
        outcome.apply_ms,
        outcome.render_ms
    );
    assert!(
        outcome.apply_ms <= wall_ms,
        "apply 段不能超过整趟墙钟（单位错成纳秒就会爆：apply {} ms vs 墙钟 {wall_ms} ms）",
        outcome.apply_ms
    );
    assert!(
        outcome.render_ms <= wall_ms,
        "render 段不能超过整趟墙钟（单位错成纳秒就会爆：render {} ms vs 墙钟 {wall_ms} ms）",
        outcome.render_ms
    );
    assert_eq!(
        outcome.shrink_ms, 0,
        "MCP 重放全分辨率应用原子、没有原子级 shrink ⇒ shrink_ms 恒为 0\
             （帧 resample 对应二进制的 scale 段，不在这三段内）"
    );
}

#[test]
fn front_loaded_and_segments_allocate_more_frames_to_early_atoms() {
    let total = 1000;
    let linear = plan_capture_counts_advanced(total, 10, 100, None, Some("linear"));
    let front = plan_capture_counts_advanced(total, 10, 100, None, Some("front_loaded"));
    let early_linear = linear.iter().filter(|&&n| n <= 150).count();
    let early_front = front.iter().filter(|&&n| n <= 150).count();
    assert!(
            early_front > early_linear,
            "front_loaded should allocate more frames to first 15%: front={early_front}, linear={early_linear}"
        );
    assert_eq!(front.last().copied(), Some(total));
}

#[test]
fn hold_end_resume_and_cursor_overlay_work_without_ffmpeg() {
    let store: std::sync::Arc<dyn yanshi_core::BlobStore> =
        std::sync::Arc::new(yanshi_core::blob::MemoryBlobStore::new());
    let mut atoms = vec![
        Atom::new(
            AtomKind::CreateDocument,
            "a",
            "s",
            json!({"width": 64, "height": 64, "background": {"r": 255, "g": 255, "b": 255, "a": 255}}),
        ),
        Atom::new(
            AtomKind::CreateLayer,
            "a",
            "s",
            json!({"layer_id": "L1", "name": "paint"}),
        ),
    ];
    for i in 0..6 {
        atoms.push(rect_atom(
            "L1",
            &format!("r{i}"),
            (i * 8) as f64,
            16.0,
            12.0,
            12.0,
            40,
        ));
    }
    let capture: BTreeSet<usize> = [4, 6, 8].into_iter().collect();
    let extras = TimelapseExtras {
        hold_frames: 2,
        resume_from_frame: 1,
        show_cursor: true,
        ..TimelapseExtras::default()
    };
    let mut captured = Vec::new();
    let outcome = replay_frames_owned(
        atoms,
        store,
        DocumentSettings::default(),
        "doc_tl_ext·scratch",
        &capture,
        64,
        64,
        &extras,
        None,
        &mut |_, _| {},
        &mut |rgb| {
            captured.push(rgb.to_vec());
            Ok(())
        },
    )
    .expect("replay with extras");
    // 3 planned frames - 1 skipped by resume_from_frame + 2 hold_frames = 4 emitted frames
    assert_eq!(outcome.frames, 4);
    assert_eq!(captured.len(), 4);
    // The two hold frames must be clean (identical to each other) and differ from the cursor-overlaid active frame
    assert_eq!(captured[2], captured[3]);
    assert_ne!(captured[1], captured[2]);
}
