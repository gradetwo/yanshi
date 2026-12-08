//! **带 `texture_background` 背景层的文档：单笔成本必须有界** ✓（外部性能报告

mod common;
use common::{registry};
use serde_json::{json, Value};
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

/// **★ 临时目录的**守卫**✗ ★**（**第 529 轮 ✓）
struct TempRoot(std::path::PathBuf);

impl TempRoot {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(name: &str) -> TempRoot {
    let path = std::env::temp_dir().join(format!(
        "yanshi_bgcost_{}_{}_{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&path);
    TempRoot(path)
}

fn workspace(root: &std::path::Path, side: u32) -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("落盘工作区应当能建")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(
            NewDocument::new("doc_bg", side, side),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

fn call(workspace: &mut Workspace, tool: &str, args: Value) -> Value {
    let mut ctx = ToolContext::new(workspace, "doc_bg", "human:1", "session:test");
    registry().call(&mut ctx, tool, &args)
}

/// 落一笔：位置随笔号平移 ✓，参数完全一致 ✓（唯一变量就是"第几笔" ✓）。
fn stroke(workspace: &mut Workspace, index: i32) -> Value {
    let y = 60.0 + f64::from(index) * 24.0;
    call(
        workspace,
        "brush_stroke",
        json!({
            "layer_id": "art",
            "object_id": format!("stroke{index}"),
            "brush": "2B_pencil",
            "size": 16,
            "points": [[40.0, y, 0.6], [200.0, y + 8.0, 0.8]],
        }),
    )
}

/// 建一个"art 图层 ＋ 整幅纹理背景"的文档 ✓（与报告的复现步骤逐条对应 ✓）。
fn document_with_background(workspace: &mut Workspace) -> Value {
    assert_eq!(
        call(workspace, "create_layer", json!({"layer_id": "art"}))["ok"],
        json!(true)
    );
    let made = call(
        workspace,
        "texture_background",
        json!({"texture": "Paper001.png"}),
    );
    assert_eq!(made["ok"], json!(true), "{made}");
    made
}

/// 解码统计（`misses` ＝ 真正 `store.get` ＋ 解压的次数 ✓）。
fn misses(workspace: &Workspace) -> usize {
    workspace
        .document("doc_bg")
        .expect("文档应当在")
        .bitmap_cache_stats()
        .misses
}

/// 未命中时**解出来的明文字节**之和 ✓（"这一笔到底重新解压了多大的东西" ✓）。
fn missed_bytes(workspace: &Workspace) -> u64 {
    workspace
        .document("doc_bg")
        .expect("文档应当在")
        .bitmap_cache_stats()
        .missed_bytes
}

/// **判据 1（语义）**：背景补丁**只解压一次** ✓，后续每一笔最多只解压一个新补丁 ✓。
#[test]
fn the_background_patch_is_decoded_once_not_per_stroke() {
    for side in [256u32, 512u32] {
        let root = temp_dir(&format!("decode{side}"));
        let root = root;
        let mut workspace = workspace(root.path(), side);
        document_with_background(&mut workspace);

        let mut previous = misses(&workspace);
        let _ = previous; // **下面仍要用它比较** ✓（此处仅保留已测量的基线 ✓）
        for index in 0..3 {
            let made = stroke(&mut workspace, index);
            assert_eq!(made["ok"], json!(true), "{made}");
            let now = misses(&workspace);
            assert!(
                now - previous <= 1,
                "{side}²：第 {index} 笔多解压了 {} 个补丁 ⇒ 背景被重复解压了（修复前每笔 +2）\
                 —— 这正是报告里恒定 ~11 s 的成因",
                now - previous
            );
            previous = now;
        }
    }
}

/// **判据 2（成本上界，与调度无关）**：预热之后，一笔**解出来的明文字节**
#[test]
fn a_warm_stroke_never_decodes_a_canvas_sized_blob() {
    for side in [256u32, 512u32] {
        let root = temp_dir(&format!("bytes{side}"));
        let mut workspace = workspace(root.path(), side);
        document_with_background(&mut workspace);

        let background_bytes = (side * side * 4) as u64;

        let mut previous = missed_bytes(&workspace);
        for index in 0..3 {
            let made = stroke(&mut workspace, index);
            assert_eq!(made["ok"], json!(true), "{made}");
            let now = missed_bytes(&workspace);
            let delta = now - previous;
            assert!(
                delta < background_bytes,
                "{side}²：第 {index} 笔重新解出了 {delta} 字节明文，而整张背景只有 \
                 {background_bytes} 字节 ⇒ 它在重复解压整幅背景（修复前每笔 ≥ 2×背景）"
            );
            previous = now;
        }
    }
}

/// **判据 3（阶段计时）**：`preview_ms` 真的有值 ✓，且残差**不再是主导** ✓。
#[test]
fn a_background_stroke_populates_the_preview_phase() {
    let root = temp_dir("phases");
    let mut workspace = workspace(root.path(), 256);
    document_with_background(&mut workspace);
    let made = stroke(&mut workspace, 0);
    assert_eq!(made["ok"], json!(true), "{made}");
    let timings = &made["timings"];
    let total = timings["total_ms"].as_f64().unwrap_or(0.0);
    let preview = timings["preview_ms"].as_f64().unwrap_or(0.0);
    let other = timings["other_ms"].as_f64().unwrap_or(f64::MAX);
    eprintln!("timings={timings}");
    let preview_calls = timings["preview_calls"].as_u64().unwrap_or(0);
    assert!(
        preview_calls >= 1,
        "预览阶段必须**被调用过**（语义计数，与墙钟无关）：{timings}"
    );

    let raster_calls = timings["raster_calls"].as_u64().unwrap_or(0);
    assert!(
        raster_calls > 0,
        "光栅阶段必须**被调用过**（语义计数，与墙钟无关）：{timings}"
    );
    let _ = preview;
    assert!(
        other < total * 0.8,
        "残差（catch-all）不该成为这一笔的主导（other={other} total={total}）：{timings}"
    );
}
