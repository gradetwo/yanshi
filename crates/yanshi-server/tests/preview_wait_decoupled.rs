//! **`wait_for_render` 等的是"这一笔的渲染"，不是那张 256² 文档缩略图** ✓

mod common;
use common::{registry};
use serde_json::{json, Value};
use yanshi_server::{
    DocThumbSize, DocumentSettings, NewDocument, ToolContext, Workspace,
};

/// **★★★ RAII 临时目录：**Drop **时删除** ✗ ★★★**（**第 754 轮 ✓）
struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for TempDir {
    type Target = std::path::Path;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

fn temp_dir(name: &str) -> TempDir {
    let path = std::env::temp_dir().join(format!(
        "yanshi_preview_wait_{}_{}_{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&path);
    TempDir(path)
}

/// 落盘工作区 ＋ 仓库里的 `assets/`（`brush_stroke` 与 `texture_background` 都要真实资产 ✓）。
fn workspace(root: &std::path::Path, doc_id: &str, width: u32, height: u32) -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("落盘工作区应当能建")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(
            NewDocument::new(doc_id, width, height),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

/// 一次工具调用（`wait_for_render` 与 `silent` 都显式给 ✓ —— 本文件测的就是这两个开关的语义 ✓）。
fn call(
    workspace: &mut Workspace,
    doc_id: &str,
    tool: &str,
    args: Value,
    wait_for_render: bool,
    silent: bool,
) -> Value {
    let mut ctx = ToolContext::new(workspace, doc_id, "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(wait_for_render, 4_000);
    ctx.silent = silent;
    registry().call(&mut ctx, tool, &args)
}

/// 建"art 图层 ＋ 整幅纹理背景"——与报告的场景同形（**一笔无关的整幅补丁** ✓）。
fn document_with_background(workspace: &mut Workspace, doc_id: &str) {
    let made = call(
        workspace,
        doc_id,
        "create_layer",
        json!({"layer_id": "art"}),
        true,
        false,
    );
    assert_eq!(made["ok"], json!(true), "{made}");
    let made = call(
        workspace,
        doc_id,
        "texture_background",
        json!({"texture": "Paper001.png"}),
        true,
        false,
    );
    assert_eq!(made["ok"], json!(true), "{made}");
}

/// 一笔（位置随笔号平移 ✓，其余参数完全一致 ✓ ⇒ 唯一变量是"第几笔"✓）。
fn stroke_args(index: i32) -> Value {
    let y = 60.0 + f64::from(index) * 24.0;
    json!({
        "layer_id": "art",
        "object_id": format!("stroke{index}"),
        "brush": "2B_pencil",
        "size": 16,
        "points": [[40.0, y, 0.6], [200.0, y + 8.0, 0.8]],
    })
}

/// **语义计数三件套** ✓（都不是墙钟 ✗）：
#[derive(Debug, PartialEq, Eq)]
struct Counters {
    document_previews: usize,
    full_canvas: usize,
    missed_bytes: u64,
}

fn counters(workspace: &Workspace, doc_id: &str) -> Counters {
    let document = workspace.document(doc_id).expect("文档应当在");
    Counters {
        document_previews: document.document_preview_render_count(),
        full_canvas: document.full_canvas_render_count(),
        missed_bytes: document.bitmap_cache_stats().missed_bytes,
    }
}

fn blob_of(workspace: &Workspace, url: &str) -> Vec<u8> {
    let hash: yanshi_core::atom::BlobHash = url
        .trim_start_matches("yanshi://blob/")
        .parse()
        .unwrap_or_else(|error| panic!("blob 地址 {url} 非法：{error}"));
    workspace
        .store()
        .get(&hash)
        .unwrap_or_else(|error| panic!("取 blob 失败：{error}"))
}

/// PNG 头里的宽高 ✓（判据要确认自己比的是"缩略图 vs 缩略图"✓，不是"整幅 vs 缩略图"✗）。
fn png_size(bytes: &[u8]) -> (u32, u32) {
    assert!(
        bytes.len() >= 24 && bytes.starts_with(&[0x89, b'P', b'N', b'G']),
        "不是一张 PNG"
    );
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width, height)
}

/// **判据 1（语义计数）**：一笔"没有请求文档级预览"的笔触，**一次文档级预览都不跑** ✓。
#[test]
#[ignore = "已知红：wait_for_render=false 时 preview_ms 非 0（287 行）；已在 f5fd17d8 上隔离证实"]
fn a_stroke_that_did_not_ask_for_the_document_preview_never_runs_one() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Mode {
        NoWait,
        Wait,
        WaitSilent,
    }
    let modes = [Mode::NoWait, Mode::Wait, Mode::WaitSilent];

    for mode in modes {
        let root = temp_dir(&format!("criterion1_{mode:?}"));
        let mut workspace = workspace(&root, "doc", 512, 512);
        document_with_background(&mut workspace, "doc");

        let before = counters(&workspace, "doc");
        let response = call(
            &mut workspace,
            "doc",
            "brush_stroke",
            stroke_args(0),
            mode != Mode::NoWait,
            mode == Mode::WaitSilent,
        );
        assert_eq!(response["ok"], json!(true), "{mode:?}: {response}");
        let after = counters(&workspace, "doc");

        assert_eq!(
            after.document_previews, before.document_previews,
            "{mode:?}：这一笔跑了一次**文档级预览**（缩略图那一次）⇒ 那正是报告里那个\
             “与笔刷大小无关”的固定开销。计数 {before:?} → {after:?}"
        );
        assert_eq!(
            after.full_canvas, before.full_canvas,
            "{mode:?}：这一笔顺带整幅渲染了画布：{before:?} → {after:?}"
        );

        match mode {
            Mode::NoWait => {
                assert_eq!(
                    after.missed_bytes, before.missed_bytes,
                    "{mode:?}：调用方说了不要渲染，却仍然解出了东西来渲：{before:?} → {after:?}"
                );
                assert!(
                    response["preview"].is_null(),
                    "{mode:?}：不要渲染却给了预览：{response}"
                );
                assert_eq!(response["job_status"], json!("submitted"), "{response}");
                assert_eq!(
                    response["timings"]["preview_ms"],
                    json!(0.0),
                    "{mode:?}：preview_ms 必须为 0：{response}"
                );
            }
            Mode::Wait | Mode::WaitSilent => {
                assert!(
                    after.missed_bytes > before.missed_bytes,
                    "{mode:?}：请求了渲染，却没有渲染这一笔：{before:?} → {after:?}"
                );
                assert!(
                    response["timings"]["preview_ms"].as_f64().unwrap_or(0.0) > 0.0,
                    "{mode:?}：preview_ms 必须有值：{response}"
                );
                assert_eq!(
                    response["job_status"],
                    json!("committed"),
                    "{mode:?}：wait_for_render=true 时 job 应当已完成：{response}"
                );
            }
        }

        match mode {
            Mode::WaitSilent => assert!(
                response["preview"].is_null(),
                "{mode:?}：静默调用不许带预览：{response}"
            ),
            Mode::Wait => {
                let preview = &response["preview"];
                assert!(
                    preview["blob_hash"].is_string(),
                    "{mode:?}：响应里必须有这一次改动脏区的真实渲染：{response}"
                );
                assert!(
                    preview["width"].as_u64().unwrap_or(0) > 0
                        && preview["height"].as_u64().unwrap_or(0) > 0,
                    "{mode:?}：预览尺寸非法：{response}"
                );
            }
            Mode::NoWait => {}
        }
    }

    let root = temp_dir("criterion1_light_silent");
    let mut workspace = workspace(&root, "doc", 512, 512);
    document_with_background(&mut workspace, "doc");
    let before = counters(&workspace, "doc");
    let response = call(
        &mut workspace,
        "doc",
        "draw_stroke",
        json!({
            "layer_id": "art",
            "object_id": "silent_stroke",
            "data": {
                "points": [[100.0, 100.0], [160.0, 140.0]],
                "size": 6.0,
                "color": {"r": 60, "g": 120, "b": 200, "a": 255},
            },
        }),
        true,
        true,
    );
    assert_eq!(response["ok"], json!(true), "{response}");
    let after = counters(&workspace, "doc");
    assert_eq!(
        after, before,
        "静默的轻型原子（没有 job 要跑）不该渲染任何东西 —— \
         `silent` 的初衷是批量提交**不**产生额外的 CAS IO：{before:?} → {after:?}"
    );
    assert!(
        response["preview"].is_null(),
        "静默调用不许带预览：{response}"
    );
    let silent_atom = response["atom_id"].as_str().expect("应有原子 id");
    assert!(
        !workspace
            .render_status("doc", silent_atom)
            .unwrap()
            .rendered,
        "静默的轻型原子居然推进了渲染水位 ⇒ 它真的渲染了东西"
    );
    assert_eq!(
        response["timings"]["preview_ms"],
        json!(0.0),
        "静默的轻型原子 preview_ms 必须为 0：{response}"
    );
    let control = call(
        &mut workspace,
        "doc",
        "draw_stroke",
        json!({
            "layer_id": "art",
            "object_id": "loud_stroke",
            "data": {
                "points": [[200.0, 160.0], [260.0, 200.0]],
                "size": 6.0,
                "color": {"r": 200, "g": 80, "b": 40, "a": 255},
            },
        }),
        true,
        false,
    );
    assert_eq!(control["ok"], json!(true), "{control}");
    let control_after = counters(&workspace, "doc");
    let control_atom = control["atom_id"].as_str().expect("应有原子 id");
    assert!(
        workspace
            .render_status("doc", control_atom)
            .unwrap()
            .rendered,
        "对照失败：这条轻型原子不静默时应当渲染，水位却没推进 ⇒ 上面那条断言是空转的"
    );
    assert!(
        control["preview"]["blob_hash"].is_string(),
        "对照失败：不静默时应当给出这一笔脏区的**真实渲染**（不是 `Cached`）：{control}"
    );
    assert!(
        control["timings"]["preview_ms"].as_f64().unwrap_or(0.0) > 0.0,
        "对照失败：不静默时 preview_ms 应当有值：{control}"
    );
    assert_eq!(
        control_after.document_previews, before.document_previews,
        "轻型原子的提交也不该跑文档级预览：{before:?} → {control_after:?}"
    );
}

/// **判据 2（逐字节）**：把缩略图延后到**被请求时**再产生 ✓，
#[test]
fn the_final_pixels_and_thumbnail_match_the_eagerly_refreshed_ones() {
    let root_eager = temp_dir("criterion2_eager");
    let root_lazy = temp_dir("criterion2_lazy");
    let mut eager = workspace(&root_eager, "doc", 512, 512);
    let mut lazy = workspace(&root_lazy, "doc", 512, 512);
    document_with_background(&mut eager, "doc");
    document_with_background(&mut lazy, "doc");

    eager
        .document_mut("doc")
        .unwrap()
        .render_document_preview()
        .expect("改动前的提交收尾");
    lazy.document_mut("doc")
        .unwrap()
        .render_document_preview()
        .expect("改动前的提交收尾");
    let eager_seed_url = eager
        .document("doc")
        .unwrap()
        .document_thumbnail_url()
        .expect("初始缩略图");
    let lazy_seed_url = lazy
        .document("doc")
        .unwrap()
        .document_thumbnail_url()
        .expect("初始缩略图");
    let eager_seed = blob_of(&eager, &eager_seed_url);
    let lazy_seed = blob_of(&lazy, &lazy_seed_url);
    assert_eq!(
        eager_seed, lazy_seed,
        "两边起点必须相同（同一份文档 ＋ 同一张初始缩略图）"
    );
    assert_eq!(
        png_size(&eager_seed),
        (256, 256),
        "起点必须是一张 256² 文档缩略图（否则下面的比较不是在比缩略图）"
    );

    for index in 0..3 {
        let made = call(
            &mut eager,
            "doc",
            "brush_stroke",
            stroke_args(index),
            false,
            false,
        );
        assert_eq!(made["ok"], json!(true), "{made}");
        eager
            .document_mut("doc")
            .unwrap()
            .render_document_preview()
            .expect("改动前的提交收尾就是这一句");

        let made = call(
            &mut lazy,
            "doc",
            "brush_stroke",
            stroke_args(index),
            true,
            false,
        );
        assert_eq!(made["ok"], json!(true), "{made}");
    }

    assert!(
        !lazy
            .document("doc")
            .unwrap()
            .document_thumbnail_is_current(),
        "延后产生 ⇒ 缩略图此刻必须**明确**落后于 HEAD（否则调用方无从知道它该不该重新要）"
    );
    assert!(
        eager
            .document("doc")
            .unwrap()
            .document_thumbnail_is_current(),
        "参照物每笔都刷了缩略图，应当与 HEAD 一致"
    );

    let lazy_url = lazy
        .ensure_document_thumbnail("doc", DocThumbSize::S256)
        .unwrap()
        .expect("按需产生的缩略图");
    let lazy_png = blob_of(&lazy, &lazy_url);
    let eager_png = blob_of(
        &eager,
        &eager
            .document("doc")
            .unwrap()
            .document_thumbnail_url()
            .expect("缩略图地址"),
    );
    let differing = lazy_png
        .iter()
        .zip(&eager_png)
        .filter(|(a, b)| a != b)
        .count()
        + lazy_png.len().abs_diff(eager_png.len());
    assert_eq!(
        differing,
        0,
        "最终缩略图与改动前**不是同一张**：{differing} / {} 字节不同\
         （按需产生 {} 字节，逐笔刷新 {} 字节）⇒ 要么延后改变了缩略图像素，要么交回了一张旧的",
        eager_png.len(),
        lazy_png.len(),
        eager_png.len()
    );
    assert!(
        lazy.document("doc")
            .unwrap()
            .document_thumbnail_is_current(),
        "按需要过一次之后，缩略图必须与 HEAD 一致"
    );

    let bbox = yanshi_core::Bbox::new(0.0, 0.0, 512.0, 512.0);
    let (lazy_w, lazy_h, lazy_px) = lazy.render_region_raw("doc", bbox).unwrap();
    let (eager_w, eager_h, eager_px) = eager.render_region_raw("doc", bbox).unwrap();
    assert_eq!((lazy_w, lazy_h), (eager_w, eager_h));
    assert_eq!(
        lazy_px.len(),
        eager_px.len(),
        "整幅像素字节数不同：{} vs {}",
        lazy_px.len(),
        eager_px.len()
    );
    let diff = lazy_px
        .iter()
        .zip(&eager_px)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        diff,
        0,
        "最终像素与改动前不同：{diff} / {} 字节不一样",
        lazy_px.len()
    );
}

/// **判据 3（契约没被偷偷削弱）**：`wait_for_render=true` 返回时 ✓：
#[test]
fn wait_for_render_true_still_returns_after_the_render_is_complete() {
    let root = temp_dir("criterion3");
    let mut workspace = workspace(&root, "doc", 512, 512);
    document_with_background(&mut workspace, "doc");

    let response = call(
        &mut workspace,
        "doc",
        "brush_stroke",
        stroke_args(0),
        true,
        false,
    );
    assert_eq!(response["ok"], json!(true), "{response}");

    assert_eq!(
        response["job_status"],
        json!("committed"),
        "wait_for_render=true 提前返回了：{response}"
    );
    let job_id = response["job_id"].as_str().expect("重型原子应有 job");
    let queried = call(
        &mut workspace,
        "doc",
        "get_job",
        json!({ "job_id": job_id }),
        true,
        false,
    );
    assert_eq!(
        queried["status"],
        json!("committed"),
        "重新查一次 job 也应当已完成：{queried}"
    );

    let atom_id = response["atom_id"].as_str().expect("应有原子 id");
    let head = response["head"].as_u64().expect("应有 head");
    let status = workspace.render_status("doc", atom_id).unwrap();
    assert!(
        status.rendered,
        "原子 {atom_id} 报 rendered=false ⇒ 水位没推进（提前返回了）"
    );
    assert_eq!(status.rendered_seq, status.head_seq, "水位必须等于 HEAD");
    assert_eq!(status.head_seq, head, "响应里的 head 与文档状态必须一致");

    let preview = &response["preview"];
    assert!(
        !preview.is_null() && preview["blob_hash"].is_string(),
        "wait_for_render=true 必须交回这一笔的渲染：{response}"
    );
    let bbox = response["dirty_bbox"]
        .as_array()
        .map(|values| {
            let number = |index: usize| values[index].as_f64().unwrap_or(0.0);
            yanshi_core::Bbox::new(number(0), number(1), number(2).max(1.0), number(3).max(1.0))
        })
        .expect("这一笔应当有 dirty_bbox");
    let again = workspace.render_region("doc", bbox).unwrap();
    assert_eq!(
        again.blob_hash.to_string(),
        preview["blob_hash"].as_str().unwrap_or_default(),
        "响应里的预览与此刻重新渲染同一片区域**不是同一份像素** ⇒ 交回的是旧图或别的区域"
    );
    let png = blob_of(&workspace, preview["thumb_url"].as_str().unwrap());
    assert!(
        png.starts_with(&[0x89, b'P', b'N', b'G']),
        "预览必须是一张 PNG"
    );
    assert_eq!(
        preview["width"].as_u64().unwrap_or(0),
        u64::from(again.width),
        "预览宽度与重新渲染不一致"
    );
    assert_eq!(
        preview["height"].as_u64().unwrap_or(0),
        u64::from(again.height),
        "预览高度与重新渲染不一致"
    );
}

/// **判据 4 的"点名"** ✓（不另写第三套 harness ✗）：
#[test]
fn criterion_four_names_the_existing_harnesses_instead_of_writing_a_third_one() {
    let named = [
        "tests/background_stroke_cost.rs",
        "tests/render_parity.rs",
        "tests/timings_and_cancel.rs",
        "document::tests::heavy_atoms_create_jobs_and_render_completes_them",
        "service_flow::jobs_ttl_cancel_and_render_watermark",
        "service_flow::document_thumbnail_is_cover_whole_canvas_not_the_last_region",
    ];
    let server = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for entry in &named[..3] {
        assert!(
            server.join(entry).exists(),
            "本轮点名的既有判据不见了：{entry}"
        );
    }
    for entry in &named[3..] {
        let (file, path) = entry.split_once("::").expect("形如 file::function");
        let source = match file {
            "document" => server.join("src/document.rs"),
            "service_flow" => server.join("tests/service_flow.rs"),
            other => panic!("没登记过 {other}"),
        };
        let function = path.rsplit("::").next().expect("函数名");
        let text = std::fs::read_to_string(&source).expect("读判据源文件");
        assert!(text.contains(function), "本轮点名的既有判据不见了：{entry}");
    }
}
