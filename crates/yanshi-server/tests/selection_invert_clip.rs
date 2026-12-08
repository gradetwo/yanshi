//! **`invert:true` 的选区拿来做裁剪**（外部评测包 B2）—— 覆盖度不许恒 0。

mod common;
use common::call_ctx as call;
use serde_json::{json, Value};
use yanshi_server::{DocumentSettings, ToolContext, Workspace};

fn workspace() -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(assets))
}

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_invert_clip", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 8_000)
}

#[test]
fn an_inverted_selection_clips_the_inside_out_not_everything() {
    let mut workspace = workspace();
    {
        let mut ctx = context(&mut workspace);
        call(
            &mut ctx,
            "new_document",
            &json!({"doc_id": "doc_invert_clip", "width": 128, "height": 96}),
        );
        let layers = call(&mut ctx, "list_layers", &json!({}));
        let layer = layers
            .get("layers")
            .and_then(Value::as_array)
            .and_then(|layers| layers.first())
            .and_then(|layer| layer.get("layer_id").or_else(|| layer.get("id")))
            .and_then(Value::as_str)
            .expect("新文档应有图层")
            .to_string();
        let selection = call(
            &mut ctx,
            "create_selection",
            &json!({
                "selection_id": "sel_inv",
                "shape": {"kind": "rect", "bbox": {"x": 40, "y": 30, "w": 40, "h": 36}},
                "invert": true
            }),
        );
        assert_eq!(
            selection.get("ok").and_then(Value::as_bool),
            Some(true),
            "前置：反选创建失败：{selection}"
        );
        let drawn = call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer,
                "object_id": "inv_line",
                "clip_to_selection": "sel_inv",
                "brush": "2B_pencil",
                "size": 12,
                "points": [[10.0, 10.0, 1.0], [118.0, 10.0, 1.0]]
            }),
        );
        assert_eq!(
            drawn.get("ok").and_then(Value::as_bool),
            Some(true),
            "brush_stroke 失败：{drawn}"
        );
        let inside = call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer,
                "object_id": "inv_inside",
                "clip_to_selection": "sel_inv",
                "brush": "2B_pencil",
                "size": 12,
                "points": [[54.0, 48.0, 1.0], [66.0, 48.0, 1.0]]
            }),
        );
        assert_eq!(
            inside.get("ok").and_then(Value::as_bool),
            Some(true),
            "内测那一笔调用本身不该失败：{inside}"
        );
        let painted_of = |value: &Value| -> u64 {
            value
                .get("painted_pixels")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| panic!("响应里没有 painted_pixels：{value}"))
        };
        let kept_of = |value: &Value| -> u64 {
            value
                .get("painted_pixels_clipped")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| panic!("响应里没有 painted_pixels_clipped：{value}"))
        };
        assert!(
            painted_of(&drawn) > 0,
            "外侧那一笔本身就该盖到像素（前置）：{drawn}"
        );
        assert!(
            kept_of(&drawn) > 0,
            "反选选区之外必须能落墨（外部 B2：覆盖度恒 0 ⇒ 一点墨都没有）⇒ {drawn}"
        );
        assert!(
            painted_of(&inside) > 0,
            "内侧那一笔必须真的盖到了像素（否则②只是「什么都没做」✗）：{inside}"
        );
        assert_eq!(kept_of(&inside), 0, "反选选区**之内**不许落墨 ⇒ {inside}");
    }
}
