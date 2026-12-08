//! **真包 + `SHRINK=1`：缩样必须真的跑，并且不产生黑块**（第 853 轮；`D188`）
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, Profile, ToolContext, ToolRegistry, Workspace};

#[test]
fn a_real_package_shrinks_and_has_no_black_blocks() {
    let root = std::env::temp_dir().join(format!("yanshi_real_shrink_{}", std::process::id()));
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("根");
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets");
    let mut ws = Workspace::with_file_store(root.clone(), DocumentSettings::default())
        .expect("ws")
        .with_assets_dir(Some(assets));
    ws.create_document(NewDocument::new("d", 2560, 2160), "human:1", "s")
        .expect("create");
    let registry = ToolRegistry::with_profiles(&Profile::ALL);
    let mut ctx = ToolContext::new(&mut ws, "d", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 30_000);
    for i in 0..3u32 {
        let out = registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": "layer_default", "object_id": format!("o{i}"),
                "brush": "2B_pencil.myb",
                "points": [
                    [100.0 + f64::from(i) * 300.0, 100.0, 0.5],
                    [400.0 + f64::from(i) * 300.0, 900.0, 0.9],
                ],
                "size": 40.0, "color": {"r": 20, "g": 20, "b": 200, "a": 255},
            }),
        );
        assert_eq!(out["ok"], json!(true), "{out}");
    }
    let pack = root.join("real.yanshi");
    let packed = registry.call(
        &mut ctx,
        "export_project",
        &json!({"path": pack.to_string_lossy(), "include_bitmaps": true}),
    );
    assert_eq!(packed["ok"], json!(true), "{packed}");
    assert_eq!(
        packed["omitted"],
        json!(0),
        "`include_bitmaps: true` 不许再省位图（否则 timelapse 会拒收）：{packed}"
    );
    assert!(
        packed["blob_count"].as_u64().unwrap_or(0) > 0,
        "完整包里必须有位图（否则这条判据没有意义）：{packed}"
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_yanshi-timelapse"))
        .arg(&pack)
        .arg(root.join("out.mp4"))
        .arg("0")
        .env("YANSHI_TIMELAPSE_SHRINK", "1")
        .env("YANSHI_TIMELAPSE_PROBE", "1")
        .env("YANSHI_TIMELAPSE_RAW_DIR", root.join("frames"))
        .output()
        .expect("跑");
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout
        .lines()
        .filter(|l| l.contains("分段账") || l.contains("画布"))
    {
        eprintln!("REAL={line}");
    }
    assert!(
        out.status.success(),
        "timelapse 必须成功：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("缺 blob 0 个"),
        "带全位图的包不该缺 blob（`include_bitmaps: true` 的闭环）：\n{stderr}"
    );
    for line in stdout
        .lines()
        .filter(|line| line.contains("分段账") || line.contains("画布"))
    {
        eprintln!("REAL={line}");
    }
    assert!(
        stdout.contains("shrink 放弃 0 个原子（原因 无）"),
        "真包上 `shrink_atom` 必须每一行都能缩：\n{stdout}"
    );
    let shrink_ms: f64 = stdout
        .split("shrink ")
        .nth(1)
        .and_then(|rest| rest.split('｜').next())
        .and_then(|value| value.trim().parse::<f64>().ok())
        .unwrap_or(0.0);
    assert!(
        shrink_ms > 0.0,
        "缩样必须真的花时间（实测 {shrink_ms} ms）：\n{stdout}"
    );
    assert!(
        stdout.contains("缩小前全零 0"),
        "真包上不许有「缩小前就全零」的块：\n{stdout}"
    );
}
