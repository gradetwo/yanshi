//! **服务端阶段耗时（P2）与在飞操作/取消（P1）** —— 外部测试报告的两条发现。
//!
//! 背景（报告原话）：
//! * **P2**：响应里没有任何服务端阶段耗时 ⇒ 没人知道一次慢的 `brush_stroke` 把时间花在哪
//!   （dab 生成 / 合成 / 日志持久化）⇒ 测试方只能从外部实验反推模型；
//! * **P1**：客户端超时**不会**让服务端停下来 ⇒ 文档仍被独占、用户分不清"慢"与"挂死" ⇒
//!   重试造成**重复落笔**（真实事故：seq 477/478 的孤儿原子）；
//!   相关的还有：`scatter_strokes` 在 `batch` 里 0 s 返回，真正的合成发生在下一次渲染 ⇒
//!   日志里的"每笔耗时"是假的。
//!
//! **本文件的判据全部是语义断言** ✓ —— 没有一条依赖挂钟阈值 ✓
//!（"耗时 > 0"是"这一相真的被量到了"的存在性断言 ✓，不是性能门槛 ✓）。

mod common;
use common::{registry};
use serde_json::{json, Value};
use yanshi_server::{
    DocumentSettings, NewDocument, Role, ToolContext, Workspace,
};

/// **跑完即删临时目录** ✓（第 817 轮；`/tmp` 是 1.9 GB tmpfs ✓，夹具留着会写满 ✓）
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}


fn temp_dir(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("yanshi_timing_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

/// 落盘工作区 ＋ 仓库里的 `assets/`（`brush_stroke` 需要真实笔刷 ✓）。
fn brush_workspace(root: &std::path::Path, doc_id: &str) -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("落盘工作区应当能建")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(
            NewDocument::new(doc_id, 320, 200),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

fn call_on(workspace: &mut Workspace, doc_id: &str, tool: &str, args: Value) -> Value {
    call_on_with(workspace, doc_id, tool, args, true, Role::Owner)
}

/// 带 `wait_for_render` / 角色的一次调用（P1 的推迟与权限判据要用 ✓）。
fn call_on_with(
    workspace: &mut Workspace,
    doc_id: &str,
    tool: &str,
    args: Value,
    wait_for_render: bool,
    role: Role,
) -> Value {
    let mut ctx = ToolContext::new(workspace, doc_id, "human:1", "session:test")
        .with_owner(true)
        .with_role(role)
        .with_wait_for_render(wait_for_render, 4_000);
    registry().call(&mut ctx, tool, &args)
}

/// `timings` 的字段名（10.1 的附加对象 ✓）。
///
/// **`render_ms` / `png_ms` 是导出路径的两相** ✓（其余工具恒为 0 ✓）；它们**必须在这里** ✓ ——
///
const PHASES: [&str; 8] = [
    "prep_ms",
    "raster_ms",
    "dirty_ms",
    "fold_ms",
    "log_ms",
    "preview_ms",
    "render_ms",
    "png_ms",
];

fn sum_of_phases(timings: &Value) -> f64 {
    PHASES
        .iter()
        .map(|key| {
            timings[*key]
                .as_f64()
                .unwrap_or_else(|| panic!("timings.{key} 必须是数字：{timings}"))
        })
        .sum::<f64>()
        + timings["other_ms"]
            .as_f64()
            .unwrap_or_else(|| panic!("timings.other_ms 必须是数字：{timings}"))
}

/// **已量各相之和** ✓（不含残差 ✓）—— 判据 ③ 要看的就是"残差之外到底量到了多少" ✓。
fn sum_of_measured_phases(timings: &Value) -> f64 {
    PHASES
        .iter()
        .map(|key| {
            timings[*key]
                .as_f64()
                .unwrap_or_else(|| panic!("timings.{key} 必须是数字：{timings}"))
        })
        .sum::<f64>()
}

// ---------------------------------------------------------------------------
// P2：阶段耗时
// ---------------------------------------------------------------------------

/// **判据（P2）**：写路径响应带 `timings` ✓，且**各相之和 == 报告的总时长** ✓。
///
#[test]
fn a_write_response_carries_a_self_consistent_timing_breakdown() {
    let root = temp_dir("timings");
    let _cleanup_1 = Cleanup(root.clone());
    let mut workspace = brush_workspace(&root, "doc_timings");
    assert_eq!(
        call_on(
            &mut workspace,
            "doc_timings",
            "create_layer",
            json!({"layer_id": "L"})
        )["ok"],
        json!(true)
    );
    let made = call_on(
        &mut workspace,
        "doc_timings",
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "b1", "brush": "2B_pencil", "size": 24,
            "points": [[20.0, 40.0, 0.4], [160.0, 120.0, 0.9], [300.0, 60.0, 0.4]]
        }),
    );
    assert_eq!(made["ok"], json!(true), "{made}");

    let timings = made
        .get("timings")
        .unwrap_or_else(|| panic!("写路径响应必须带 timings：{made}"));
    for key in PHASES.iter().chain(["total_ms", "other_ms"].iter()) {
        assert!(
            timings[*key].as_f64().is_some(),
            "timings.{key} 应当是数字：{timings}"
        );
        assert!(
            timings[*key].as_f64().unwrap() >= 0.0,
            "timings.{key} 不该是负数：{timings}"
        );
    }
    let total = timings["total_ms"].as_f64().unwrap();
    for key in PHASES {
        assert!(
            timings[key].as_f64().unwrap() <= total + 1e-6,
            "单项 {key} 不该超过总时长：{timings}"
        );
    }
    let sum = sum_of_phases(timings);
    assert!(
        (sum - total).abs() < 0.01,
        "各相之和（含残差）必须等于总时长：sum={sum} total={total} {timings}"
    );
    let measured = timings["raster_ms"].as_f64().unwrap() + timings["fold_ms"].as_f64().unwrap();
    assert!(
        measured > 0.0,
        "落笔至少要有光栅或折叠耗时（否则插桩没生效）：{timings}"
    );
    let _ = std::fs::remove_dir_all(&root);

    for key in ["atom_id", "seq", "changeset_id", "head", "dirty_bbox"] {
        assert!(made.get(key).is_some(), "既有字段 {key} 不该消失：{made}");
    }
}

// ---------------------------------------------------------------------------
// P1：在飞拒绝
// ---------------------------------------------------------------------------

/// **判据（P1）**：同文档已有在飞变更操作时，**第二个变更请求被拒绝**（`busy` ✓），
/// 而且**没有被执行** ✓（图层没有真的建出来 ✓）；**只读工具照常** ✓。
///
/// * 把 `ToolRegistry::call` 里的 `begin` 去掉 ⇒ 第二次调用返回 `ok:true` ⇒ 第二条断言失败 ✓；
/// * 把只读工具也拦掉 ⇒ 最后一条断言失败 ✓。
#[test]
fn a_second_mutating_request_is_rejected_while_the_same_document_is_busy() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    let doc = "doc_busy";
    workspace
        .create_document(NewDocument::new(doc, 64, 48), "human:1", "session:test")
        .unwrap();

    let registry_handle = workspace.inflight().clone();
    let guard = registry_handle
        .begin(doc, "brush_stroke", "human:2", "session:other", 1_000)
        .expect("空登记表应当能登记");

    let rejected = call_on(
        &mut workspace,
        doc,
        "create_layer",
        json!({"layer_id": "L_busy"}),
    );
    assert_eq!(rejected["ok"], json!(false), "{rejected}");
    assert_eq!(rejected["error_code"], json!("busy"), "{rejected}");
    assert_eq!(
        rejected["retryable"],
        json!(false),
        "busy 不该被当成可盲目重试：{rejected}"
    );
    assert_eq!(
        rejected["context"]["extra"]["status"],
        json!("busy"),
        "{rejected}"
    );
    assert_eq!(
        rejected["context"]["extra"]["inflight"]["tool"],
        json!("brush_stroke"),
        "busy 必须说清是哪个操作：{rejected}"
    );
    assert!(
        rejected["context"]["extra"]["inflight"]["running_ms"]
            .as_u64()
            .is_some(),
        "busy 必须给出已运行时长（这是'慢'与'挂死'的唯一区分依据）：{rejected}"
    );

    let layers = call_on(&mut workspace, doc, "list_layers", json!({}));
    let names = layers["layers"].to_string();
    assert!(
        !names.contains("L_busy"),
        "被 busy 拒绝的请求**绝不能**已经改过文档：{layers}"
    );

    // ③ 只读工具不受影响 ✓（排查"卡在哪"时还得能读 ✓）。
    let read = call_on(&mut workspace, doc, "get_state", json!({}));
    assert_eq!(read["ok"], json!(true), "只读工具不该被 busy 拦住：{read}");

    drop(guard);
    let allowed = call_on(
        &mut workspace,
        doc,
        "create_layer",
        json!({"layer_id": "L_ok"}),
    );
    assert_eq!(allowed["ok"], json!(true), "{allowed}");
}

/// **判据（P1）**：`get_inflight` 能看到在飞操作 ✓，`cancel_operation` 置位取消标志 ✓。
///
#[test]
fn inflight_state_is_observable_and_cancel_is_actually_requested() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    let doc = "doc_observe";
    workspace
        .create_document(NewDocument::new(doc, 64, 48), "human:1", "session:test")
        .unwrap();

    let registry_handle = workspace.inflight().clone();
    let guard = registry_handle
        .begin(doc, "batch", "human:2", "session:other", 2_000)
        .expect("空登记表应当能登记");

    let status = call_on(&mut workspace, doc, "get_inflight", json!({}));
    assert_eq!(status["ok"], json!(true), "{status}");
    assert_eq!(status["count"], json!(1), "{status}");
    assert_eq!(status["inflight"][0]["tool"], json!("batch"), "{status}");
    assert_eq!(
        status["inflight"][0]["cancel_requested"],
        json!(false),
        "{status}"
    );

    let cancelled = call_on(&mut workspace, doc, "cancel_operation", json!({}));
    assert_eq!(cancelled["ok"], json!(true), "{cancelled}");
    assert_eq!(cancelled["cancelled"], json!(true), "{cancelled}");
    assert!(
        guard.op().cancel_requested(),
        "cancel_operation 必须真的置位取消标志：{cancelled}"
    );

    let status = call_on(&mut workspace, doc, "get_inflight", json!({}));
    assert_eq!(
        status["inflight"][0]["cancel_requested"],
        json!(true),
        "取消之后必须观察得到：{status}"
    );
    assert!(
        status["cancel_requests"].as_u64().unwrap() >= 1,
        "取消请求应当被计数：{status}"
    );
}

/// **判据（P1）**：`cancel_operation` 是控制面动作 ⇒ **viewer 不许打断别人** ✓。
///
/// **怎么变红** ✗：去掉实现里的 `role.can_edit()` 检查 ⇒ 返回 `ok:true` ⇒ 失败 ✓。
#[test]
fn a_viewer_cannot_cancel_someone_elses_operation() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    let doc = "doc_viewer_cancel";
    workspace
        .create_document(NewDocument::new(doc, 64, 48), "human:1", "session:test")
        .unwrap();
    let refused = call_on_with(
        &mut workspace,
        doc,
        "cancel_operation",
        json!({}),
        true,
        Role::Viewer,
    );
    assert_eq!(refused["ok"], json!(false), "{refused}");
    assert_eq!(
        refused["error_code"],
        json!("permission_denied"),
        "{refused}"
    );
}

/// **判据（P1）**：取消标志被置位后，`batch` 在**下一个安全点**停手，
///
#[test]
fn a_cancelled_batch_stops_and_rolls_its_changeset_back() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    let doc = "doc_cancel_batch";
    workspace
        .create_document(NewDocument::new(doc, 64, 48), "human:1", "session:test")
        .unwrap();

    let response = call_on(
        &mut workspace,
        doc,
        "batch",
        json!({"calls": [
            {"tool": "create_layer", "arguments": {"layer_id": "L_first"}},
            {"tool": "cancel_operation", "arguments": {}},
            {"tool": "create_layer", "arguments": {"layer_id": "L_second"}}
        ]}),
    );
    assert_eq!(response["ok"], json!(false), "{response}");
    assert_eq!(response["error_code"], json!("cancelled"), "{response}");
    assert_eq!(
        response["context"]["extra"]["status"],
        json!("cancelled"),
        "{response}"
    );
    assert_eq!(response["rolled_back"]["reverted"], json!(1), "{response}");
    assert_eq!(
        response["rolled_back"]["completed_calls"],
        json!(2),
        "{response}"
    );
    assert_eq!(
        response["rolled_back"]["total_calls"],
        json!(3),
        "{response}"
    );
    assert_eq!(response["rolled_back"]["ok"], json!(true), "{response}");

    let layers = call_on(&mut workspace, doc, "list_layers", json!({}));
    let names = layers["layers"].to_string();
    assert!(
        !names.contains("L_first"),
        "取消后第一个子调用的落子必须被撤销：{layers}"
    );
    assert!(
        !names.contains("L_second"),
        "取消后不该再执行后面的子调用：{layers}"
    );
}

// ---------------------------------------------------------------------------
// P1 相关：同步 vs 推迟
// ---------------------------------------------------------------------------

/// **判据（P1 相关）**：`batch` / `scatter_strokes` 必须说清自己是
///
#[test]
fn a_deferred_batch_says_so_instead_of_pretending_it_finished() {
    let root = temp_dir("deferred");
    let _cleanup_2 = Cleanup(root.clone());
    let mut workspace = brush_workspace(&root, "doc_deferred");
    // **两台文档** ✓：job 队列是**按文档**的 ✓ ⇒ 推迟那一档遗留的 pending job
    // 不会污染同步那一档的判定 ✓（否则测的就不是 `wait_for_render` 而是"前面的残留"✗）。
    workspace
        .create_document(
            NewDocument::new("doc_deferred_sync", 320, 200),
            "human:1",
            "session:test",
        )
        .unwrap();
    for doc in ["doc_deferred", "doc_deferred_sync"] {
        assert_eq!(
            call_on(
                &mut workspace,
                doc,
                "create_layer",
                json!({"layer_id": "L"})
            )["ok"],
            json!(true)
        );
    }
    let batch_of = |object_id: &str| {
        json!({
            "silent": true,
            "calls": [
                {"tool": "brush_stroke", "arguments": {
                    "layer_id": "L", "object_id": object_id, "brush": "2B_pencil", "size": 16,
                    "points": [[20.0, 40.0, 0.5], [120.0, 90.0, 0.8]]}}
            ]
        })
    };

    // ① **推迟**：`wait_for_render=false` ⇒ 重型原子的渲染 job 留在队列里 ✓。
    let deferred = call_on_with(
        &mut workspace,
        "doc_deferred",
        "batch",
        batch_of("d1"),
        false,
        Role::Owner,
    );
    assert_eq!(deferred["ok"], json!(true), "{deferred}");
    assert_eq!(
        deferred["execution"]["mode"],
        json!("deferred"),
        "推迟时必须如实说推迟：{deferred}"
    );
    assert_eq!(deferred["execution"]["deferred"], json!(true), "{deferred}");
    assert!(
        deferred["execution"]["pending_jobs"].as_u64().unwrap() >= 1,
        "推迟时应当有未完成的渲染 job：{deferred}"
    );

    // ② **同步**：默认 `wait_for_render=true` ⇒ job 在本次调用内跑完 ✓。
    let synchronous = call_on_with(
        &mut workspace,
        "doc_deferred_sync",
        "batch",
        batch_of("d2"),
        true,
        Role::Owner,
    );
    assert_eq!(synchronous["ok"], json!(true), "{synchronous}");
    assert_eq!(
        synchronous["execution"]["mode"],
        json!("synchronous"),
        "{synchronous}"
    );
    assert_eq!(
        synchronous["execution"]["pending_jobs"],
        json!(0),
        "{synchronous}"
    );

    let first = &synchronous["calls"][0]["result"];
    assert!(
        first["timings"]["total_ms"].as_f64().is_some(),
        "batch 子调用必须带自己的 timings：{first}"
    );
    assert!(
        first["timings"]["raster_ms"].as_f64().unwrap() > 0.0,
        "子调用的光栅耗时必须真的被量到：{first}"
    );

    let scattered = call_on_with(
        &mut workspace,
        "doc_deferred",
        "scatter_strokes",
        json!({
            "layer_id": "L", "brush": "2B_pencil", "seed": 7,
            "area": {"x": 10.0, "y": 10.0, "w": 60.0, "h": 40.0},
            "count": 2,
            "palette": ["#102030"]
        }),
        false,
        Role::Owner,
    );
    assert_eq!(scattered["ok"], json!(true), "{scattered}");
    assert_eq!(
        scattered["execution"]["deferred"],
        json!(true),
        "{scattered}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// P2 续：导出路径的两相（render_ms / png_ms）
// ---------------------------------------------------------------------------

/// **判据（导出两相，② + ③）**：一次真实 `export_png` 的报告里
///
/// `total_ms=1027.474`、`render_ms=755.328`、`png_ms=271.845`、`other_ms=0.294`
///
#[test]
fn an_export_reports_render_and_encode_phases_and_a_small_residual() {
    const MIN_RENDER_PLUS_PNG_SHARE: f64 = 0.5;
    const MAX_OTHER_SHARE: f64 = 0.5;

    let doc = "doc_export_timings";
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(NewDocument::new(doc, 800, 600), "human:1", "session:test")
        .unwrap();
    let path =
        std::env::temp_dir().join(format!("yanshi_timing_export_{}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);

    let exported = {
        let mut ctx = ToolContext::new(&mut workspace, doc, "human:1", "session:test")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        let registry = registry();
        assert_eq!(
            registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}))["ok"],
            json!(true)
        );
        assert_eq!(
            registry.call(
                &mut ctx,
                "draw_shape",
                &json!({"layer_id": "L", "object_id": "sq",
                        "data": {"geometry": {"kind": "rect",
                                              "bbox": {"x": 40, "y": 40, "w": 300, "h": 200}},
                                 "color": {"r": 220, "g": 60, "b": 40, "a": 255}}})
            )["ok"],
            json!(true)
        );
        registry.call(
            &mut ctx,
            "export_png",
            &json!({ "path": path.to_string_lossy() }),
        )
    };
    assert_eq!(exported["ok"], json!(true), "{exported}");

    let timings = exported
        .get("timings")
        .unwrap_or_else(|| panic!("导出响应必须带 timings：{exported}"));
    let total = timings["total_ms"].as_f64().expect("total_ms 是数字");
    let render = timings["render_ms"].as_f64().expect("render_ms 是数字");
    let png = timings["png_ms"].as_f64().expect("png_ms 是数字");
    let other = timings["other_ms"].as_f64().expect("other_ms 是数字");
    eprintln!(
        "MEASURED-EXPORT-INMEMORY-800x600-DEBUG: {timings}  render+png share={:.4}",
        (render + png) / total
    );

    assert!(render > 0.0, "导出的渲染相必须真的被量到：{timings}");
    assert!(png > 0.0, "导出的编码相必须真的被量到：{timings}");

    let render_png_share = (render + png) / total;
    assert!(
        render_png_share >= MIN_RENDER_PLUS_PNG_SHARE,
        "渲染＋编码至少应占总时长的 {MIN_RENDER_PLUS_PNG_SHARE}，实测 {render_png_share}：{timings}"
    );

    let other_share = other / total;
    assert!(
        other_share <= MAX_OTHER_SHARE,
        "残差最多应占总时长的 {MAX_OTHER_SHARE}（已量各相至少一半），实测 other 占比 {other_share}：{timings}"
    );
    assert!(
        sum_of_measured_phases(timings) >= total * (1.0 - MAX_OTHER_SHARE),
        "已量各相之和至少应占总时长的一半：{timings}"
    );

    let sum = sum_of_phases(timings);
    assert!(
        (sum - total).abs() < 0.01,
        "各相之和（含残差）必须等于总时长：sum={sum} total={total} {timings}"
    );
    let _ = std::fs::remove_file(&path);
}

// ---------------------------------------------------------------------------
// 手动探针：真实 4K 导出的读数
// ---------------------------------------------------------------------------

/// **真实 4K 导出的读数探针**（**默认 ignore** ✓，只在有真实工程时手动跑 ✓）。
///
/// 用法：
/// ```text
/// YANSHI_COLD_DOC_ROOT=/tmp/cold4k YANSHI_COLD_DOC_ID=parrot-4k-bold \
///   cargo test -p yanshi-server --test timings_and_cancel \
///     measure_real_4k_export_timings -- --ignored --nocapture
/// ```
///
#[test]
#[ignore = "需要真实 4K 工程（约 4 分钟 / debug），手动运行"]
fn measure_real_4k_export_timings() {
    let root = std::env::var("YANSHI_COLD_DOC_ROOT").unwrap_or_else(|_| "/tmp/cold4k".to_owned());
    let doc_id =
        std::env::var("YANSHI_COLD_DOC_ID").unwrap_or_else(|_| "parrot-4k-bold".to_owned());
    let store = match yanshi_server::persist::FileStore::open(&root) {
        Ok(store) => store,
        Err(error) => {
            eprintln!("跳过：文件存储 {root} 打不开（{error}）");
            return;
        }
    };
    if store
        .load_atoms(&doc_id)
        .map(|atoms| atoms.is_empty())
        .unwrap_or(true)
    {
        eprintln!("跳过：{root} 里没有文档 {doc_id}");
        return;
    }

    let path = std::env::temp_dir().join(format!("yanshi_4k_export_{}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let started = std::time::Instant::now();
    let mut workspace =
        Workspace::with_file_store(&root, DocumentSettings::default()).expect("打开落盘工作区");
    workspace.open_document(&doc_id).expect("打开 4K 文档");
    let exported = {
        let mut ctx = ToolContext::new(&mut workspace, &doc_id, "human:1", "session:measure")
            .with_owner(true)
            .with_wait_for_render(true, 600_000);
        registry().call(
            &mut ctx,
            "export_png",
            &json!({ "path": path.to_string_lossy() }),
        )
    };
    let wall = started.elapsed();
    eprintln!(
        "4K-EXPORT wall={wall:?} ok={} width={} height={} bytes={}",
        exported["ok"], exported["width"], exported["height"], exported["bytes"]
    );
    eprintln!("4K-EXPORT timings={}", exported["timings"]);
    assert_eq!(exported["ok"], json!(true), "{exported}");
    let timings = &exported["timings"];
    assert!(
        timings["render_ms"].as_f64().unwrap_or(0.0) > 0.0,
        "4K 导出的渲染相必须被量到：{exported}"
    );
    assert!(
        timings["png_ms"].as_f64().unwrap_or(0.0) > 0.0,
        "4K 导出的编码相必须被量到：{exported}"
    );
    let _ = std::fs::remove_file(&path);
}
