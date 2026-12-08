//! 选区**约束落笔**（设计 4.4；语义由用户确认为路线 A）。

mod common;
use common::{registry};
use serde_json::json;
use yanshi_core::Bbox;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

fn workspace() -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(assets))
}

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_clip", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

fn render(workspace: &mut Workspace) -> Vec<u8> {
    workspace
        .render_region_raw("doc_clip", Bbox::new(0.0, 0.0, 128.0, 128.0))
        .expect("渲染应成功")
        .2
}

/// 返回与基准相比**被改动**的像素坐标集合。
fn changed(base: &[u8], now: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for index in 0..now.len() / 4 {
        if base[index * 4..index * 4 + 4] != now[index * 4..index * 4 + 4] {
            out.push((index % 128, index / 128));
        }
    }
    out
}

#[test]
fn a_selection_clips_new_painting_and_is_reversible() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_clip", 128, 128),
            "human:1",
            "session:test",
        )
        .unwrap();
    let registry = registry();
    {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
    }
    let filled = {
        let mut ctx = context(&mut workspace);
        registry.call(
            &mut ctx,
            "fill",
            &json!({"layer_id": "L", "object_id": "a_background",
                    "data": {"color": {"r": 40, "g": 120, "b": 200, "a": 255},
                             "region": {"x": 0, "y": 0, "w": 128, "h": 128}}}),
        )
    };
    assert_eq!(filled["ok"], json!(true), "{filled}");
    let baseline = render(&mut workspace);

    {
        let mut ctx = context(&mut workspace);
        let created = registry.call(
            &mut ctx,
            "create_selection",
            &json!({"selection_id": "sel1",
                    "shape": {"kind": "rect", "bbox": {"x": 40.0, "y": 0.0, "w": 48.0, "h": 128.0}},
                    "feather": 0.0, "invert": false, "mode": "new"}),
        );
        assert_eq!(created["ok"], json!(true), "{created}");
    }

    {
        let mut ctx = context(&mut workspace);
        let drawn = registry.call(
            &mut ctx,
            "draw_stroke",
            &json!({"layer_id": "L", "object_id": "z_line1",
                    "data": {"points": [[4.0, 64.0], [124.0, 64.0]], "size": 20.0,
                             "hardness": 1.0,
                             "color": {"r": 250, "g": 240, "b": 20, "a": 255}}}),
        );
        assert_eq!(drawn["ok"], json!(true), "{drawn}");
    }
    let clipped = render(&mut workspace);
    let clipped_changes = changed(&baseline, &clipped);
    assert!(
        !clipped_changes.is_empty(),
        "选区内应当有落笔（否则用例前置条件不成立）"
    );
    let outside: Vec<(usize, usize)> = clipped_changes
        .iter()
        .copied()
        .filter(|(x, _)| *x < 40 || *x >= 88)
        .collect();
    assert!(
        outside.is_empty(),
        "选区外不应有新落笔（越界改动 {} 个像素，例如 {:?}）",
        outside.len(),
        outside.iter().take(5).collect::<Vec<_>>()
    );

    {
        let mut ctx = context(&mut workspace);
        let deleted = registry.call(
            &mut ctx,
            "delete_selection",
            &json!({"selection_id": "sel1"}),
        );
        assert_eq!(deleted["ok"], json!(true), "{deleted}");
    }
    let unclipped = render(&mut workspace);
    let unclipped_changes = changed(&baseline, &unclipped);
    let outside_after: Vec<(usize, usize)> = unclipped_changes
        .iter()
        .copied()
        .filter(|(x, _)| *x < 40 || *x >= 88)
        .collect();
    assert!(
        !outside_after.is_empty(),
        "删除选区后，同一笔画应恢复为不受约束（选区外仍无改动 ⇒ 裁剪被错误地烘焙进了像素）"
    );
}

#[test]
fn without_a_selection_rendering_is_unchanged() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_clip", 128, 128),
            "human:1",
            "session:test",
        )
        .unwrap();
    let registry = registry();
    {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
    }
    let first = render(&mut workspace);
    let second = render(&mut workspace);
    assert_eq!(first, second, "无选区时渲染必须确定");

    {
        let mut ctx = context(&mut workspace);
        registry.call(
            &mut ctx,
            "draw_stroke",
            &json!({"layer_id": "L", "object_id": "z_line2",
                    "data": {"points": [[4.0, 64.0], [124.0, 64.0]], "size": 20.0,
                             "hardness": 1.0,
                             "color": {"r": 250, "g": 240, "b": 20, "a": 255}}}),
        );
    }
    let after = render(&mut workspace);
    let changes = changed(&first, &after);
    assert!(
        changes.iter().any(|(x, _)| *x < 40),
        "没有选区时笔画应铺满（左侧也应有改动）"
    );
}

/// 形状/填充同样受选区约束 ✓（与笔触同一"逐像素覆盖度"模式 ✓）。
#[test]
fn a_selection_clips_a_fill_and_is_reversible() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_clip", 128, 128),
            "human:1",
            "session:test",
        )
        .unwrap();
    let registry = registry();
    {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
    }
    let blank = render(&mut workspace);

    {
        let mut ctx = context(&mut workspace);
        let created = registry.call(
            &mut ctx,
            "create_selection",
            &json!({"selection_id": "sel_fill",
                    "shape": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 64.0, "h": 128.0}},
                    "feather": 0.0, "invert": false, "mode": "new"}),
        );
        assert_eq!(created["ok"], json!(true), "{created}");
    }

    {
        let mut ctx = context(&mut workspace);
        let filled = registry.call(
            &mut ctx,
            "fill",
            &json!({"layer_id": "L", "object_id": "z_fill",
                    "data": {"color": {"r": 250, "g": 40, "b": 40, "a": 255},
                             "region": {"x": 0, "y": 0, "w": 128, "h": 128}}}),
        );
        assert_eq!(filled["ok"], json!(true), "{filled}");
    }
    let clipped = render(&mut workspace);
    let changes = changed(&blank, &clipped);
    assert!(!changes.is_empty(), "选区内应当被填充（前置条件）");
    let outside: Vec<(usize, usize)> = changes.iter().copied().filter(|(x, _)| *x >= 64).collect();
    assert!(
        outside.is_empty(),
        "选区外不应被填充（越界 {} 个像素，例如 {:?}）",
        outside.len(),
        outside.iter().take(5).collect::<Vec<_>>()
    );

    {
        let mut ctx = context(&mut workspace);
        let deleted = registry.call(
            &mut ctx,
            "delete_selection",
            &json!({"selection_id": "sel_fill"}),
        );
        assert_eq!(deleted["ok"], json!(true), "{deleted}");
    }
    let unclipped = render(&mut workspace);
    let after = changed(&blank, &unclipped);
    assert!(
        after.iter().any(|(x, _)| *x >= 64),
        "删除选区后填充应恢复为整幅（选区外仍无改动 ⇒ 裁剪被错误地烘焙进像素）"
    );
}

/// 文本对象同样受选区约束 ✓（与笔触/擦除/形状同一"逐像素覆盖度"模式 ✓）。
#[test]
fn a_selection_clips_text() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_clip", 128, 128),
            "human:1",
            "session:test",
        )
        .unwrap();
    let registry = registry();
    {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
    }
    let blank = render(&mut workspace);

    {
        let mut ctx = context(&mut workspace);
        let created = registry.call(
            &mut ctx,
            "create_selection",
            &json!({"selection_id": "sel_text",
                    "shape": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 40.0, "h": 128.0}},
                    "feather": 0.0, "invert": false, "mode": "new"}),
        );
        assert_eq!(created["ok"], json!(true), "{created}");
    }
    {
        let mut ctx = context(&mut workspace);
        let drawn = registry.call(
            &mut ctx,
            "draw_text",
            &json!({"layer_id": "L", "object_id": "z_text",
                    "data": {"text": "ABCDEFGH", "font": "builtin", "size": 14.0,
                             "color": {"r": 250, "g": 250, "b": 250, "a": 255},
                             "position": [4.0, 40.0], "align": "left"}}),
        );
        assert_eq!(drawn["ok"], json!(true), "{drawn}");
    }
    let clipped = render(&mut workspace);
    let changes = changed(&blank, &clipped);
    assert!(!changes.is_empty(), "选区内应当有文本（前置条件）");
    let outside: Vec<(usize, usize)> = changes.iter().copied().filter(|(x, _)| *x >= 40).collect();
    assert!(
        outside.is_empty(),
        "选区外不应有文本像素（越界 {} 个，例如 {:?}）",
        outside.len(),
        outside.iter().take(5).collect::<Vec<_>>()
    );

    {
        let mut ctx = context(&mut workspace);
        let deleted = registry.call(
            &mut ctx,
            "delete_selection",
            &json!({"selection_id": "sel_text"}),
        );
        assert_eq!(deleted["ok"], json!(true), "{deleted}");
    }
    let unclipped = render(&mut workspace);
    let after = changed(&blank, &unclipped);
    assert!(
        after.iter().any(|(x, _)| *x >= 40),
        "删除选区后整行文字都应出现（选区外仍空白 ⇒ 裁剪被错误地烘焙进像素）"
    );
}

/// 液化同样受选区约束 ✓（按**增量**衰减 ⇒ 选区外逐字节不变 ✓、可逆 ✓）。
#[test]
fn a_selection_clips_liquify() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_clip", 128, 128),
            "human:1",
            "session:test",
        )
        .unwrap();
    let registry = registry();
    {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
        for index in 0..8 {
            let x = 8.0 + index as f64 * 16.0;
            registry.call(
                &mut ctx,
                "draw_stroke",
                &json!({"layer_id": "L", "object_id": format!("a_{index:02}"),
                        "data": {"points": [[x, 0.0], [x, 128.0]], "size": 6.0, "hardness": 1.0,
                                 "color": {"r": 30, "g": 30, "b": 200, "a": 255}}}),
            );
        }
    }
    let before = render(&mut workspace);

    {
        let mut ctx = context(&mut workspace);
        let created = registry.call(
            &mut ctx,
            "create_selection",
            &json!({"selection_id": "sel_liquify",
                    "shape": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 64.0, "h": 128.0}},
                    "feather": 0.0, "invert": false, "mode": "new"}),
        );
        assert_eq!(created["ok"], json!(true), "{created}");
    }
    {
        let mut ctx = context(&mut workspace);
        let pushed = registry.call(
            &mut ctx,
            "liquify_push",
            &json!({"layer_id": "L", "object_id": "z_push",
                    "points": [[30.0, 64.0], [90.0, 64.0]], "size": 60.0,
                    "strength": 1.5, "direction": [0.0, -1.0]}),
        );
        assert_eq!(pushed["ok"], json!(true), "{pushed}");
    }
    let after = render(&mut workspace);
    let changes = changed(&before, &after);
    assert!(!changes.is_empty(), "选区内应被液化（前置条件）");
    let outside: Vec<(usize, usize)> = changes.iter().copied().filter(|(x, _)| *x >= 64).collect();
    assert!(
        outside.is_empty(),
        "选区外不应被液化（越界 {} 个像素，例如 {:?}）",
        outside.len(),
        outside.iter().take(5).collect::<Vec<_>>()
    );

    {
        let mut ctx = context(&mut workspace);
        let deleted = registry.call(
            &mut ctx,
            "delete_selection",
            &json!({"selection_id": "sel_liquify"}),
        );
        assert_eq!(deleted["ok"], json!(true), "{deleted}");
    }
    let unclipped = render(&mut workspace);
    let after_delete = changed(&before, &unclipped);
    assert!(
        after_delete.iter().any(|(x, _)| *x >= 64),
        "删除选区后液化应恢复为不受约束（选区外仍无变化 ⇒ 裁剪被错误地烘焙进像素）"
    );
}

/// 修图（仿制/修复/涂抹）同样受选区约束 ✓ —— 最后一个图元 ✓。
#[test]
fn a_selection_clips_retouch() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_clip", 128, 128),
            "human:1",
            "session:test",
        )
        .unwrap();
    let registry = registry();
    {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
        registry.call(
            &mut ctx,
            "draw_shape",
            &json!({"layer_id": "L", "object_id": "a_left",
                    "data": {"geometry": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 64.0, "h": 128.0}},
                             "color": {"r": 20, "g": 40, "b": 220, "a": 255}}}),
        );
        registry.call(
            &mut ctx,
            "draw_shape",
            &json!({"layer_id": "L", "object_id": "a_right",
                    "data": {"geometry": {"kind": "rect", "bbox": {"x": 64.0, "y": 0.0, "w": 64.0, "h": 128.0}},
                             "color": {"r": 230, "g": 30, "b": 30, "a": 255}}}),
        );
    }
    let before = render(&mut workspace);

    {
        let mut ctx = context(&mut workspace);
        let created = registry.call(
            &mut ctx,
            "create_selection",
            &json!({"selection_id": "sel_retouch",
                    "shape": {"kind": "rect", "bbox": {"x": 64.0, "y": 0.0, "w": 64.0, "h": 128.0}},
                    "feather": 0.0, "invert": false, "mode": "new"}),
        );
        assert_eq!(created["ok"], json!(true), "{created}");
    }
    {
        let mut ctx = context(&mut workspace);
        let cloned = registry.call(
            &mut ctx,
            "clone_stamp",
            &json!({"layer_id": "L", "points": [[72.0, 40.0], [120.0, 40.0]],
                    "source_offset": [-56.0, 0.0], "size": 24.0, "hardness": 1.0, "opacity": 1.0}),
        );
        if cloned["ok"] != json!(true) {
            panic!("clone_stamp 调用失败：{cloned}");
        }
    }
    let after = render(&mut workspace);
    let changes = changed(&before, &after);
    assert!(!changes.is_empty(), "选区内应被仿制（前置条件）");
    let outside: Vec<(usize, usize)> = changes.iter().copied().filter(|(x, _)| *x < 64).collect();
    assert!(
        outside.is_empty(),
        "选区外不应被修图改动（越界 {} 个像素，例如 {:?}）",
        outside.len(),
        outside.iter().take(5).collect::<Vec<_>>()
    );
}

/// **数组写法的选区必须和对象写法等价**（补丁 E 的回归用例 ✓）。
#[test]
fn an_array_bbox_selection_clips_rather_than_eating_every_stroke() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_clip", 128, 128),
            "human:1",
            "session:test",
        )
        .unwrap();
    let registry = registry();
    {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
        let filled = registry.call(
            &mut ctx,
            "fill",
            &json!({"layer_id": "L", "object_id": "a_background",
                    "data": {"color": {"r": 40, "g": 120, "b": 200, "a": 255},
                             "region": {"x": 0, "y": 0, "w": 128, "h": 128}}}),
        );
        assert_eq!(filled["ok"], json!(true), "{filled}");
    }
    let baseline = render(&mut workspace);

    let created = {
        let mut ctx = context(&mut workspace);
        registry.call(
            &mut ctx,
            "create_selection",
            &json!({"selection_id": "sel_arr",
                    "shape": {"kind": "rect", "bbox": [40.0, 0.0, 48.0, 128.0]},
                    "feather": 0.0}),
        )
    };
    assert_eq!(created["ok"], json!(true), "{created}");
    let listed = {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "list_selections", &json!({}))
    };
    let area = listed["selections"][0]["area"].as_f64().unwrap_or(-1.0);
    assert!(
        (area - 48.0 * 128.0).abs() < 1.0,
        "数组写法的选区面积应当读得出 6144（补丁 E 归一为平铺 ✓），得到 {area} ✗"
    );

    {
        let mut ctx = context(&mut workspace);
        let drawn = registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({"layer_id": "L", "object_id": "z_line_arr", "clip_to_selection": "sel_arr",
                    "brush": "2B_pencil", "size": 20,
                    "points": [[4.0, 64.0, 1.0], [64.0, 64.0, 1.0], [124.0, 64.0, 1.0]]}),
        );
        assert_eq!(drawn["ok"], json!(true), "{drawn}");
    }
    let changes = changed(&baseline, &render(&mut workspace));
    assert!(
        !changes.is_empty(),
        "数组选区里应当留下落墨（修复前：整笔被 0×0 包围盒吃掉 ✗）"
    );
    let outside: Vec<(usize, usize)> = changes
        .iter()
        .copied()
        .filter(|(x, _)| *x < 40 || *x >= 88)
        .collect();
    assert!(
        outside.is_empty(),
        "裁剪仍然要成立：选区外不应改动（越界 {} 个像素，例如 {:?}）",
        outside.len(),
        outside.iter().take(5).collect::<Vec<_>>()
    );
}

/// **非法数组必须响**，不许静默存成一个永远框不住东西的空选区 ✗。
#[test]
fn a_malformed_array_bbox_is_rejected_not_stored() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_clip", 128, 128),
            "human:1",
            "session:test",
        )
        .unwrap();
    let registry = registry();
    for (tag, shape) in [
        (
            "个数不对",
            json!({"kind": "rect", "bbox": [40.0, 0.0, 48.0]}),
        ),
        (
            "零宽度",
            json!({"kind": "rect", "bbox": [40.0, 0.0, 0.0, 128.0]}),
        ),
        (
            "非数字",
            json!({"kind": "rect", "bbox": [40.0, "x", 48.0, 128.0]}),
        ),
    ] {
        let mut ctx = context(&mut workspace);
        let answer = registry.call(
            &mut ctx,
            "create_selection",
            &json!({"selection_id": format!("bad_{tag}"), "shape": shape}),
        );
        assert_ne!(answer["ok"], json!(true), "{tag} 的非法数组被静默接受了 ✗");
        let detail = answer.to_string();
        assert!(
            detail.contains("shape.bbox") && detail.contains("[x, y, w, h]"),
            "{tag}：错误信息应当告诉调用者两种合法写法，得到 {detail}"
        );
    }
}
