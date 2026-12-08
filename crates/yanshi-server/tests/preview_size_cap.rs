//! **`preview_size` 超过 256 时必须"说出来"**（外部 `bug_report.md` BUG-12 的一半）。

mod common;
use common::call_ctx as call;
use serde_json::{json, Value};
use yanshi_server::{DocumentSettings, ToolContext, Workspace};

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_preview_cap", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 8_000)
}

#[test]
fn asking_for_a_huge_preview_says_what_you_actually_got() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    {
        let mut ctx = context(&mut workspace);
        call(
            &mut ctx,
            "new_document",
            &json!({"doc_id": "doc_preview_cap", "width": 512, "height": 512}),
        );
    }
    let mut ctx = context(&mut workspace);

    let capped = call(&mut ctx, "get_document", &json!({"preview_size": 1024}));
    assert_eq!(
        capped.get("preview_size_capped").and_then(Value::as_bool),
        Some(true),
        "要 1024 而实际只有 256 ⇒ 必须打上 `preview_size_capped` ⇒ {capped}"
    );
    assert_eq!(
        capped.get("preview_size_requested").and_then(Value::as_f64),
        Some(1024.0),
        "必须回显**请求的**档位 ⇒ {capped}"
    );
    assert_eq!(
        capped.get("preview_size_effective").and_then(Value::as_f64),
        Some(256.0),
        "必须回显**实际的**档位 ⇒ {capped}"
    );
    let warnings = capped
        .get("warnings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let joined = warnings
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("｜");
    assert!(
        joined.contains("64/128/256") && joined.contains("render_region"),
        "警告必须点名**三档**并给出替代工具 ⇒ 实测 {warnings:?}"
    );

    let exact = call(&mut ctx, "get_document", &json!({"preview_size": 128}));
    assert!(
        exact.get("preview_size_capped").is_none(),
        "没夹的时候不许打 `preview_size_capped`（否则这个字段就没有鉴别力）⇒ {exact}"
    );
}
