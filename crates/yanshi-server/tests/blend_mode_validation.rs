//! **`blend_mode` 的值必须校验** ✓（真实用户报告 ✓）。

mod common;
use common::{registry};
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

fn workspace() -> Workspace {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_blend", 120, 90),
            "human:1",
            "session:test",
        )
        .unwrap();
    {
        let mut ctx = ToolContext::new(&mut workspace, "doc_blend", "human:1", "session:test")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        let made = registry().call(&mut ctx, "create_layer", &json!({ "layer_id": "L" }));
        assert_eq!(made["ok"], json!(true), "{made}");
    }
    workspace
}

fn set_blend(workspace: &mut Workspace, value: serde_json::Value) -> serde_json::Value {
    let mut ctx = ToolContext::new(workspace, "doc_blend", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    registry().call(
        &mut ctx,
        "update_layer",
        &json!({ "layer_id": "L", "patch": { "blend_mode": value } }),
    )
}

/// **非法值被拒，且报错列出可用值** ✓（而不是 `ok: true` 之后静默失效 ✗）。
#[test]
fn an_unknown_blend_mode_is_refused_with_the_available_list() {
    let mut workspace = workspace();
    for bad in [json!("invalid_str"), json!("color_burn"), json!("")] {
        let refused = set_blend(&mut workspace, bad.clone());
        assert_eq!(refused["ok"], json!(false), "{bad} 应当被拒：{refused}");
        assert_eq!(
            refused["error_code"],
            json!("invalid_argument"),
            "{refused}"
        );
        let detail = refused["context"]["detail"].as_str().unwrap_or_default();
        assert!(detail.contains("normal"), "报错应当列出可用值：{detail}");
        assert!(detail.contains("multiply"), "报错应当列出可用值：{detail}");
    }
    let got = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_blend", "human:1", "session:test")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        registry().call(&mut ctx, "list_layers", &json!({}))
    };
    let mode = got["layers"]
        .as_array()
        .and_then(|layers| layers.first())
        .and_then(|layer| layer["blend_mode"].as_str())
        .unwrap_or("?")
        .to_owned();
    assert_eq!(mode, "normal", "被拒的值不该落进文档（实测 {mode}）");
}

/// **非字符串也被拒** ✓（`{"blend_mode": 42}` 这种写法必须说出来 ✓）。
#[test]
fn a_non_string_blend_mode_is_refused_too() {
    let mut workspace = workspace();
    let refused = set_blend(&mut workspace, json!(42));
    assert_eq!(refused["ok"], json!(false), "{refused}");
    let detail = refused["context"]["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("字符串"), "要说清必须是字符串：{detail}");
}

/// **合法的九种都能设** ✓ —— 尤其 **`difference`** ✓（它在受支持清单里 ✓，但以前**写进去等于没写** ✗）。
#[test]
fn every_supported_blend_mode_can_actually_be_set() {
    let mut workspace = workspace();
    for name in [
        "normal",
        "multiply",
        "screen",
        "overlay",
        "darken",
        "lighten",
        "add",
        "subtract",
        "difference",
    ] {
        let made = set_blend(&mut workspace, json!(name));
        assert_eq!(made["ok"], json!(true), "{name} 应当可设：{made}");
        let got = {
            let mut ctx = ToolContext::new(&mut workspace, "doc_blend", "human:1", "session:test")
                .with_owner(true)
                .with_wait_for_render(true, 4_000);
            registry().call(&mut ctx, "list_layers", &json!({}))
        };
        let stored = got["layers"]
            .as_array()
            .and_then(|layers| {
                layers
                    .iter()
                    .find(|layer| layer["id"] == json!("L") || layer["layer_id"] == json!("L"))
            })
            .and_then(|layer| layer["blend_mode"].as_str())
            .unwrap_or("?")
            .to_owned();
        assert_eq!(stored, name, "{name} 应当真的写进图层（实测 {stored}）");
    }
}
