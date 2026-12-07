//! **撤销粒度：`undo_last`** ✓（目标 ⑦ ✓）—— "撤销我刚画的那一笔" ✓。
//!
//! **为什么要它** ✓：`revert` 是**原子级**的 ✓（得先知道 atom id ✗），而人说的是"撤销这一笔" ✓。
//! **判据（用像素 ✓，不看返回值 ✓）**：
//! **撤掉的必须恰好是最后一笔** ✓ —— 前三笔的画面减去第三笔 ⇒ 与"只画前两笔"的画面**逐字节相同** ✓；
//! 而"再撤一次没有可撤"必须**明说** ✗（不能静默成功 ✓）。

mod common;
use common::{registry};
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

/// **跑完即删临时目录** ✓（第 817 轮；`/tmp` 是 1.9 GB tmpfs ✓，夹具留着会写满 ✓）
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}


fn temp_dir(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("yanshi_undo_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

fn workspace(root: &std::path::Path) -> Workspace {
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("落盘工作区应当能建");
    workspace
        .create_document(
            NewDocument::new("doc_u", 200, 120),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

fn call(workspace: &mut Workspace, tool: &str, args: serde_json::Value) -> serde_json::Value {
    let mut ctx = ToolContext::new(workspace, "doc_u", "human:1", "session:test");
    registry().call(&mut ctx, tool, &args)
}

fn render_bytes(workspace: &mut Workspace, path: &std::path::Path) -> Vec<u8> {
    let exported = call(
        workspace,
        "export_png",
        json!({ "path": path.display().to_string() }),
    );
    assert_eq!(exported["ok"], json!(true), "导出应当成功：{exported}");
    std::fs::read(path).expect("导出的 PNG 应当存在")
}

fn shape(workspace: &mut Workspace, object_id: &str, y: f64, color: serde_json::Value) {
    let made = call(
        workspace,
        "draw_shape",
        json!({
            "layer_id": "L", "object_id": object_id,
            "data": {
                "geometry": { "kind": "rect", "bbox": { "x": 20, "y": y, "w": 160, "h": 20 } },
                "color": color
            }
        }),
    );
    assert_eq!(made["ok"], json!(true), "画形状应当成功：{made}");
}

/// **`undo_last` 撤掉的恰好是最后一笔** ✓ —— 与"只画前两笔"的画面**逐字节相同** ✓。
#[test]
fn undo_last_removes_exactly_the_last_gesture() {
    let root = temp_dir("last");
    let _cleanup_1 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    shape(
        &mut workspace,
        "one",
        10.0,
        json!({"r": 220, "g": 40, "b": 40, "a": 255}),
    );
    shape(
        &mut workspace,
        "two",
        45.0,
        json!({"r": 40, "g": 200, "b": 60, "a": 255}),
    );
    let two_only = render_bytes(&mut workspace, &root.join("two.png"));
    shape(
        &mut workspace,
        "three",
        80.0,
        json!({"r": 40, "g": 60, "b": 220, "a": 255}),
    );
    let with_three = render_bytes(&mut workspace, &root.join("three.png"));
    assert_ne!(
        two_only, with_three,
        "第三笔应当改变画面（否则本测试测不到东西 ✗）"
    );

    let undone = call(&mut workspace, "undo_last", json!({}));
    assert_eq!(undone["ok"], json!(true), "{undone}");
    assert_eq!(
        undone["gestures_undone"],
        json!(1),
        "应当只撤一笔：{undone}"
    );
    assert_eq!(
        undone["undone_count"],
        json!(1),
        "应当撤掉一个原子：{undone}"
    );

    let after = render_bytes(&mut workspace, &root.join("after.png"));
    let left = yanshi_render::png::decode_png(&after).unwrap();
    let right = yanshi_render::png::decode_png(&two_only).unwrap();
    assert_eq!(left.0, right.0);
    assert_eq!(
        left.2, right.2,
        "撤销一笔之后应当**恰好**回到「只画两笔」的样子 ✗"
    );
}

/// **可以一次撤多笔** ✓；**撤到没有了再说一次 ⇒ 明确报"没有可撤的"** ✗（不静默成功 ✓）。
#[test]
fn undo_last_can_take_several_and_says_when_there_is_nothing_left() {
    let root = temp_dir("several");
    let _cleanup_2 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let blank = root.join("blank.png");
    let _ = render_bytes(&mut workspace, &blank);
    shape(
        &mut workspace,
        "a",
        10.0,
        json!({"r": 200, "g": 0, "b": 0, "a": 255}),
    );
    shape(
        &mut workspace,
        "b",
        45.0,
        json!({"r": 0, "g": 200, "b": 0, "a": 255}),
    );
    shape(
        &mut workspace,
        "c",
        80.0,
        json!({"r": 0, "g": 0, "b": 200, "a": 255}),
    );

    let undone = call(&mut workspace, "undo_last", json!({ "count": 10 }));
    assert_eq!(undone["ok"], json!(true), "{undone}");
    assert_eq!(
        undone["gestures_undone"],
        json!(3),
        "三笔笔迹应当都撤掉（建层不算 ✓）：{undone}"
    );
    assert!(
        undone["ignored_non_content_atoms"].as_u64().unwrap_or(0) >= 1,
        "要如实报出被跳过的非内容原子（至少那个建层 ✓）：{undone}"
    );
    assert_eq!(undone["remaining_gestures"], json!(0), "{undone}");
    let after_all = render_bytes(&mut workspace, &root.join("after_all.png"));
    let left = yanshi_render::png::decode_png(&after_all).unwrap();
    let blank_bytes = std::fs::read(&blank).unwrap();
    let right = yanshi_render::png::decode_png(&blank_bytes).unwrap();
    let ink = |pixels: &[u8]| {
        pixels
            .chunks(4)
            .filter(|px| px[0] != 255 || px[1] != 255 || px[2] != 255)
            .count()
    };
    let differing = left
        .2
        .chunks(4)
        .zip(right.2.chunks(4))
        .filter(|(a, b)| a[0] != b[0] || a[1] != b[1] || a[2] != b[2])
        .count();
    assert!(
        left.2 == right.2,
        "撤完三笔应当与「还没画」时逐字节相同 ✗（撤后非白 {} 像素；基准非白 {} 像素；不同 {} 像素）",
        ink(&left.2),
        ink(&right.2),
        differing
    );

    let again = call(&mut workspace, "undo_last", json!({}));
    assert_eq!(again["ok"], json!(true), "{again}");
    assert_eq!(
        again["undone_count"],
        json!(0),
        "没有可撤的了就该是 0：{again}"
    );
    let message = again["message"].as_str().unwrap_or_default();
    assert!(message.contains("没有可撤销"), "要说清没有可撤的：{again}");
}

/// **重做：把最近撤掉的那一笔恢复回来** ✓（`redo_last` ✓ —— 设计的 `revert(revert(x)) ≡ reapply(x)` ✓）。
///
/// **判据** ✓：三笔 ⇒ 全撤 ⇒ 空白 ✓；再重做一笔 ⇒ **恰好回到"只有一笔"的画面** ✓（逐字节 ✓）。
/// **另外** ✓：撤到底之后**再撤**必须报"没有可撤的" ✗（不能对已经撤过的原子再撤一次而报成功 ✓ ——
/// 我第一版正是那样 ✓，实测日志里多出一条**没有任何效果的** revert ✗）。
#[test]
fn redo_last_brings_back_exactly_one_gesture() {
    let root = temp_dir("redo");
    let _cleanup_3 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    shape(
        &mut workspace,
        "a",
        10.0,
        json!({"r": 220, "g": 40, "b": 40, "a": 255}),
    );
    shape(
        &mut workspace,
        "b",
        45.0,
        json!({"r": 40, "g": 200, "b": 60, "a": 255}),
    );
    shape(
        &mut workspace,
        "c",
        80.0,
        json!({"r": 40, "g": 60, "b": 220, "a": 255}),
    );

    let undone = call(&mut workspace, "undo_last", json!({ "count": 3 }));
    assert_eq!(undone["ok"], json!(true), "{undone}");
    assert_eq!(
        undone["undone_count"],
        json!(3),
        "三笔应当真的都撤掉：{undone}"
    );

    let nothing = call(&mut workspace, "undo_last", json!({}));
    assert_eq!(
        nothing["undone_count"],
        json!(0),
        "已经撤到底了就不该再撤：{nothing}"
    );
    assert!(
        nothing["message"]
            .as_str()
            .unwrap_or_default()
            .contains("没有可撤销"),
        "要说清没有可撤的：{nothing}"
    );

    //
    let redone = call(&mut workspace, "redo_last", json!({}));
    assert_eq!(redone["ok"], json!(true), "{redone}");
    assert_eq!(
        redone["redone_count"],
        json!(1),
        "应当恢复一条原子：{redone}"
    );
    let after = render_bytes(&mut workspace, &root.join("after_redo.png"));
    let (width, _height, rgba) = yanshi_render::png::decode_png(&after).unwrap();
    let mut in_band_c = 0usize;
    let mut in_band_a = 0usize;
    let mut ink = 0usize;
    for (index, px) in rgba.chunks(4).enumerate() {
        if px[0] == 255 && px[1] == 255 && px[2] == 255 {
            continue;
        }
        ink += 1;
        let y = index / width as usize;
        if (80..100).contains(&y) {
            in_band_c += 1;
        }
        if (10..30).contains(&y) {
            in_band_a += 1;
        }
    }
    assert_eq!(ink, 160 * 20, "墨量应当正好是**一笔**的面积（实测 {ink}）");
    assert!(
        in_band_c > 0,
        "重做回来的应当是**最近撤掉的 c**（y 80..100 有墨 ✓，实测 {in_band_c}）"
    );
    assert_eq!(
        in_band_a, 0,
        "a 那一笔还没重做 ⇒ 它的位置不该有墨（实测 {in_band_a}）"
    );

    let _ = call(&mut workspace, "redo_last", json!({ "count": 5 }));
    let again = call(&mut workspace, "redo_last", json!({}));
    assert_eq!(
        again["redone_count"],
        json!(0),
        "没有可重做的就该是 0：{again}"
    );
    assert!(
        again["message"]
            .as_str()
            .unwrap_or_default()
            .contains("没有可重做"),
        "要说清没有可重做的：{again}"
    );
}

/// **蒙版涂抹也算"一笔"** ✓ —— 实测逼出来的回归（网页里"撤销"按钮撤错了对象 ✓）。
///
/// ** bug 长这样** ✓：`paint_mask` 落的是 `UpdateMask` 原子 ✓，它的 payload 带 `mask_id` 而**没有
/// `object_id`** ✓ ⇒ 归并"笔"时它被当成**结构原子跳过** ✗ ⇒ 用户点"撤销最后一笔" ✓
/// 撤的却是**更早的那条笔迹** ✓ —— 整个内容消失 ✓，而刚涂的蒙版纹丝不动 ✗。
/// **判据（像素 ✓）**：涂一笔 ⇒ 撤销 ⇒ 画面必须**逐字节回到"涂之前"** ✓（内容还在 ✓），
/// 重做 ⇒ 再**逐字节回到"涂之后"** ✓。
#[test]
fn undo_last_reverts_the_mask_stroke_itself() {
    let root = temp_dir("mask_stroke");
    let _cleanup_4 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    assert_eq!(
        call(
            &mut workspace,
            "draw_stroke",
            json!({
                "layer_id": "L", "object_id": "s1",
                "data": {
                    "points": [[8.0, 60.0], [190.0, 60.0]],
                    "size": 12.0, "hardness": 1.0,
                    "color": {"r": 0, "g": 0, "b": 0, "a": 255}
                }
            })
        )["ok"],
        json!(true)
    );
    assert_eq!(
        call(
            &mut workspace,
            "create_mask",
            json!({"mask_id": "m1",
                   "shape": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 100, "h": 120}}})
        )["ok"],
        json!(true)
    );
    assert_eq!(
        call(
            &mut workspace,
            "set_property",
            json!({"layer_id": "L", "key": "mask_id", "value": "m1"})
        )["ok"],
        json!(true)
    );

    let base = render_raw(&mut workspace);
    assert!(
        pixel(&base, 60, 60)[0] < 120,
        "蒙版内、涂之前应当是深色笔触：{:?}",
        pixel(&base, 60, 60)
    );

    let painted = call(
        &mut workspace,
        "paint_mask",
        json!({"mask_id": "m1", "points": [[56.0, 60.0], [64.0, 60.0]], "mode": "erase", "size": 30.0}),
    );
    assert_eq!(painted["ok"], json!(true), "{painted}");
    assert_eq!(
        painted["deposited"],
        json!(true),
        "应当有实际沉积：{painted}"
    );
    let erased = render_raw(&mut workspace);
    assert!(
        pixel(&erased, 60, 60)[0] > 200,
        "擦除区应当恢复背景：{:?}",
        pixel(&erased, 60, 60)
    );

    let status = call(&mut workspace, "get_undo_status", json!({}));
    assert_eq!(status["ok"], json!(true), "{status}");
    assert!(
        status["remaining_gestures"].as_u64().unwrap_or(0) >= 2,
        "笔迹 + 蒙版涂抹应当都算一笔：{status}"
    );

    let undone = call(&mut workspace, "undo_last", json!({}));
    assert_eq!(undone["ok"], json!(true), "{undone}");
    assert_eq!(undone["undone_count"], json!(1), "{undone}");
    assert_eq!(
        undone["undone"][0]["kind"],
        json!("UpdateMask"),
        "撤掉的必须是**刚涂的那一笔蒙版** ✓，不是更早的笔迹：{undone}"
    );
    assert_eq!(
        render_raw(&mut workspace),
        base,
        "撤销一笔蒙版涂抹之后应当**恰好**回到涂抹前的画面 ✗"
    );

    let redone = call(&mut workspace, "redo_last", json!({}));
    assert_eq!(redone["ok"], json!(true), "{redone}");
    assert_eq!(redone["redone_count"], json!(1), "{redone}");
    assert_eq!(redone["redone"][0]["kind"], json!("UpdateMask"), "{redone}");
    assert_eq!(
        render_raw(&mut workspace),
        erased,
        "重做应当把擦除恢复回来 ✗"
    );
}

/// 直接取原始 RGBA（蒙版/撤销的像素判据不需要落盘 ✓）。
fn render_raw(workspace: &mut Workspace) -> Vec<u8> {
    workspace
        .render_region_raw("doc_u", yanshi_core::Bbox::new(0.0, 0.0, 200.0, 120.0))
        .expect("渲染应当成功")
        .2
}

fn pixel(data: &[u8], x: usize, y: usize) -> [u8; 4] {
    let index = (y * 200 + x) * 4;
    [
        data[index],
        data[index + 1],
        data[index + 2],
        data[index + 3],
    ]
}
