//! **每个工具一句「能直接抄走」的调用示例**（`TOOL_EXAMPLES`）——**纯数据**。
//!
//! **为什么拆出来**（色彩体系规划 **Phase 2** + 外部评审报告第 15 项）。
//! 本模块是**纯搬运**：行为**零变化**（全量测试通过即验收）。
//!
//! **可见性**：保持 `pub` ⇒ 父模块 `pub use tools_examples::TOOL_EXAMPLES;` 即可用 ✓
//! （`tools.rs:696` 的 `TOOL_EXAMPLES.iter().find(...)` 依赖它）

/// **每个工具一句"能直接抄走"的调用示例**（目标第 6 条）。
///
/// **生成方式**：参数名取自工具**自己声明的参数面**（`inputSchema.properties`，必填取 `required`），
/// 所以**不可能**写出一个参数面里没有的名字（仍由本文件末尾的测试逐个把关）。
/// **取值**：必填项给有意义的样例值；部分可选项是**占位值**（`x`/`1`）⇒ 抄走前按自己的场景改一下。
///
/// **为什么要有它**：实测踩到过 —— `brush_preview` 的实现读 `opacity`/`hardness`，而参数面里没有，
/// 调用方收到的是「不接受参数 hardness（拼写错误？）」，**只能靠猜**。示例把"该怎么写"直接摆出来，
/// 并由下面的测试保证**示例里的每个参数名都在该工具的参数面里**（示例与参数面不许漂移）。
///
/// 形状：`(工具名, 一段可直接粘贴的 JSON 参数)`。**先给日常最常用的三个**，
/// 其余工具按同一模式补齐（每加一个，测试自动替它把关）。
pub const TOOL_EXAMPLES: &[(&str, &str)] = &[
    ("bake_layer", r#"{"layer_id":"L1"}"#),
    ("bake_document", r#"{}"#),
    ("recover_baked_blobs", r#"{"layer_id":"L1"}"#),
    ("get_bake_status", r#"{}"#),
    ("smart_glaze", r#"{"shape":{},"color":[],"layer_id":"L1"}"#),
    ("smart_erase_shape", r#"{"layer_id":"L1","shape":{}}"#),
    (
        "smart_blend",
        r#"{"shape":{},"color_a":[],"color_b":[],"layer_id":"L1"}"#,
    ),
    ("set_anchor", r#"{"name":"x","x":1,"y":1}"#),
    ("select_opaque_pixels", r#"{"layer_id":"L1"}"#),
    ("get_histogram", r#"{}"#),
    ("fit_background_field", r#"{"layer_id":"L1","mask":{}}"#),
    ("export_timelapse", r#"{"path":"x"}"#),
    // **原生矢量（路线甲 Phase 2）**：先建矢量层、在矢量层上落笔，
    (
        "vector_erase",
        r#"[{"tool":"create_layer","arguments":{"layer_id":"v1","kind":"vector"}},{"tool":"draw_stroke","arguments":{"layer_id":"v1","data":{"points":[[20,60],[140,60]],"size":20,"color":[200,60,40,255]}}},{"tool":"vector_erase","arguments":{"layer_id":"v1","points":[[80,40],[80,80]],"radius":6}}]"#,
    ),
    (
        "vector_hit_test",
        r#"{"layer_id":"v1","x":80,"y":60,"tolerance":2}"#,
    ),
    //   **补丁加了这两个工具却漏了 TOOL_EXAMPLES** ⇒ 被
    (
        "transform_selection",
        r#"{"selection_id":"s1","translate":[10,0],"scale":[1.5,1.5],"rotate_deg":30,"pivot":[100,100]}"#,
    ),
    // smart-select 补丁的说明里主动指出『paint_mask/delete_mask/smart_texture 缺示例，
    // 剩余 3 个需 gradetwo 补』）。
    // **蒙版要先 `create_mask` 建**：`create_selection` 建的 selection 不被 `paint_mask` 认。
    (
        "create_mask",
        r#"{"mask_id":"m1","shape":{"kind":"rect","x":100,"y":0,"w":100,"h":300}}"#,
    ),
    (
        "paint_mask",
        r#"{"mask_id":"m1","mode":"paint","size":60,"points":[[150,20,1],[150,280,1]]}"#,
    ),
    ("delete_mask", r#"{"mask_id":"m1"}"#),
    // **D1-a 范围遮罩**：亮度带示例（暗部 0–0.4 段）；颜色带见工具注册表（hue 必填）。
    (
        "create_range_mask",
        r#"{"mask_id":"m1","layer_id":"L1","range":"luminance","low":0.0,"high":0.4}"#,
    ),
    (
        "smart_texture",
        r#"{"layer_id":"L1","shape":{"kind":"rect","x":20,"y":20,"w":360,"h":360},"texture_type":"stone","density":0.5}"#,
    ),
    // **四个 smart 工具**（2026-10-19 补丁）：颜色一律是 **array** `[r,g,b,a]`（0..1 或 0..255），
    // 不是 `{r,g,b,a}` 对象 —— 传对象会报「类型应为 array」。
    (
        "smart_fill",
        r#"{"layer_id":"L1","shape":{"type":"rect","x":40,"y":40,"w":180,"h":120},"brush":"2B_pencil","color":[0.86,0.24,0.16,1.0]}"#,
    ),
    (
        "smart_edge_soften",
        r#"{"layer_id":"L1","shape":{"type":"rect","x":30,"y":30,"w":120,"h":100}}"#,
    ),
    (
        "smart_select",
        r#"{"seed":[320,240],"tolerance":0.2,"mode":"new"}"#,
    ),
    (
        "smart_sample",
        r#"{"ref":"L_ref","layer_id":"L1","shape":{"type":"rect","x":40,"y":40,"w":180,"h":120},"samples":8}"#,
    ),
    (
        "smart_hatch_follow",
        r#"{"layer_id":"L1","guides":[[[40,200],[120,160],[200,200]]],"color":[0.2,0.15,0.1,1.0],"width":12,"size":22,"density":0.6}"#,
    ),
    ("sample_colors", r#"{"points": [[120, 64], [200, 80]]}"#),
    ("describe_canvas", r#"{}"#),
    ("undo_last", r#"{}"#),
    ("get_undo_status", r#"{}"#),
    ("list_fonts", r#"{}"#),
    // **附录五（P0）**：试笔触 —— 批量但只给一支也能跑（示例拿最小可用形状）。
    (
        "swatch_brush_strokes",
        // **`Blender` 是涂抹类** ⇒ 空画布上没有颜色可抹 ⇒ A6 之后这个示例会 `ok=false` ✗
        r#"{"brushes":["Classic_Paint"],"size":24}"#,
    ),
    (
        "set_reference",
        r#"{"blob_hash":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}"#,
    ),
    ("set_preferences", r#"{"values":{}}"#),
    ("redo_last", r#"{}"#),
    ("new_document", r#"{"width":1,"height":1}"#),
    ("gradient_fill", r#"{"layer_id":"L1","from":{},"to":{}}"#),
    ("get_resolved_state", r#"{"object_id":"o1"}"#),
    ("get_object_history", r#"{"object_id":"o1"}"#),
    ("get_object", r#"{"object_id":"o1"}"#),
    // **A1 路径数据面**：读回 path 几何 / 节点级编辑（先 draw_shape 建 kind=path 对象）。
    ("get_path", r#"{"object_id":"p1"}"#),
    (
        "edit_path",
        r#"{"object_id":"p1","op":"move_node","subpath":0,"node":1,"to":[120,80]}"#,
    ),
    ("get_descendants", r#"{"object_id":"o1"}"#),
    ("get_dependency_graph", r#"{"object_id":"o1"}"#),
    ("get_ancestors", r#"{"object_id":"o1"}"#),
    ("fill", r#"{"layer_id":"L1","data":{}}"#),
    ("export_png", r#"{"path":"x"}"#),
    // **查一个工具怎么调** ✓（第 1561 轮；八处清单里我漏了这一处 ⇒ CI 的
    //   ⇒ **这条判据的价值正在此**：新工具忘了写示例，它立刻红 ✓
    ("explain_tool", r#"{"name":"stroke_path"}"#),
    ("export_svg", r#"{"path":"x"}"#),
    (
        "gradient_blend",
        r##"{"layer_id": "layer_default", "from": {"x": 40, "y": 100, "color": "#2040a0"}, "to": {"x": 260, "y": 100, "color": "#f0e0c0"}, "brush": "classic-brush", "size": 24, "steps": 10}"##,
    ),
    // 真参数是 `kind`（不是 `geometry`）；颜色用**对象写法**而不是 `"#rrggbb"`，
    // 因为 Rust 的 `r#"…"#` 裸字符串不能包含 `"#`（会提前结束、把源码弄坏）。
    ("estimate_dehaze", r#"{}"#),
    // **期 4 D1 频率分离 / D&B**：参数面见工具注册表（layer_id 必填，
    // radius 域 [1,64]，mode 仅 curves/gray）。
    ("frequency_separation", r#"{"layer_id":"L1","radius":8}"#),
    // 示例原先用 `curves`，而当时 curves 那条路改不到像素（纯调整层落在没有像素的层里），
    // 所以第五轮实测把它改成 `gray`；上游 `302d414d`「纯调整层渲染时用下方内容播种」之后
    // curves 真的改得到画面了（截至该轮实测：dodge 蒙版涂白 128→159、burn 涂白 128→98、
    // 端点 0 与 255 不动；权威断言在 `scripts/tool-dodge-burn-effective.mjs`）。
    // 示例仍写 `gray` 只因为「涂就见效」这一条更短，**不再**是因为 curves 无效。
    ("dodge_burn_setup", r#"{"layer_id":"L1","mode":"gray"}"#),
    // **期 4 D3 自动模式**：参数面见工具注册表（layer_id 可缺省，
    // strength 域 [0, 1]，groups 为 8 组白名单子集）。
    ("auto_retouch", r#"{"layer_id":"L1"}"#),
    (
        "erase",
        r#"{"layer_id":"L1","data":{"region":{"x":40,"y":40,"w":120,"h":80},"size":32.0,"hardness":1.0,"opacity":1.0}}"#,
    ),
    ("duplicate_layer", r#"{"layer_id":"L1"}"#),
    ("draw_text", r#"{"layer_id":"L1","data":{}}"#),
    ("draw_stroke", r#"{"layer_id":"L1","data":{}}"#),
    // **末步必须是这个工具自己** ✓、**无参数的工具可给普通对象** ✓。
    ("begin_transaction", r#"{}"#),
    (
        "resolve_conflict",
        r#"[{"tool":"draw_stroke","arguments":{"layer_id":"L1","data":{}}},{"tool":"resolve_conflict","arguments":{"resolution":"keep_ours"}}]"#,
    ),
    (
        "commit_transaction",
        r#"[{"tool":"begin_transaction","arguments":{}},{"tool":"draw_stroke","arguments":{"layer_id":"L1","data":{}}},{"tool":"commit_transaction","arguments":{}}]"#,
    ),
    // 参数照原文抄：`abort_changeset` 无参数；`revert_changeset` 必填 `changeset_id`；
    // `get_ancestors` / `get_descendants` 必填 `object_id`。契约同前：末步是自己、参数在 arguments 里。
    ("abort_changeset", r#"{}"#),
    (
        "revert_changeset",
        r#"[{"tool":"begin_changeset","arguments":{}},{"tool":"commit_changeset","arguments":{}},{"tool":"revert_changeset","arguments":{"changeset_id":"cs1"}}]"#,
    ),
    // `delete_annotation` 与 `get_annotation` 必填 `annotation_id`；`clear_reference` 无参数。
    ("delete_annotation", r#"{"annotation_id":"ann1"}"#),
    ("get_annotation", r#"{"annotation_id":"ann1"}"#),
    ("clear_reference", r#"{}"#),
    // 取值按各自参数说明里的形状照写（`shape` 的字段名就是从说明里抄的），不编造。
    (
        "fill_region",
        r#"{"layer_id":"L1","shape":{"type":"rect","x":10,"y":10,"w":60,"h":60},"color":{"r":200,"g":30,"b":60,"a":255}}"#,
    ),
    (
        "create_selection",
        r#"{"selection_id":"sel1","shape":{"kind":"rect","bbox":{"x":10,"y":10,"w":60,"h":60}}}"#,
    ),
    ("delete_selection", r#"{"selection_id":"sel1"}"#),
    ("commit_changeset", r#"{}"#),
    ("create_group", r#"{"group_id":"x","layer_id":"L1"}"#),
    ("comment", r#"{"text": "x"}"#),
    ("collect_garbage", r#"{}"#),
    ("checkpoint", r#"{}"#),
    ("blob_gc", r#"{}"#),
    ("begin_changeset", r#"{}"#),
    ("put_blob", r#"{"path":"/tmp/red8.png"}"#),
    // **blob 先行**（报告问题 3 收窄后）：`import_image` 的 bitmap 缺 blob_hash 会被
    // 哈希填进 bitmap。哈希是第一步那段 base64 的 SHA-256（1×1 红像素 PNG），两步的
    (
        "import_image",
        r#"[{"tool":"put_blob","arguments":{"data_base64":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==","mime_type":"image/png"}},{"tool":"import_image","arguments":{"layer_id":"L1","bitmap":{"blob_hash":"sha256:4ff6ab670a58c14270e034e2090d9a432caa263a14e0a25785386b0c12f880b5","mime_type":"image/png"},"region":{"x":0,"y":0,"w":32,"h":32}}}]"#,
    ),
    (
        "medium_stroke",
        r#"{"layer_id": "L1", "medium": "oil", "points": [[60, 220, 1], [140, 220, 1]]}"#,
    ),
    ("list_palette_colors", r#"{"palette": "open-color.json"}"#),
    ("delete_layer", r#"{"layer_id": "L1"}"#),
    ("list_textures", r#"{}"#),
    ("list_documents", r#"{}"#),
    ("memory_status", r#"{}"#),
    ("get_state", r#"{"include_objects": true}"#),
    ("list_objects", r#"{}"#),
    (
        "render_region",
        r#"{"region": [0, 0, 64, 64], "include_image": true}"#,
    ),
    (
        "update_layer",
        r#"{"layer_id": "layer_default", "patch": {"blend_mode": "multiply"}}"#,
    ),
    ("get_brush_settings", r#"{"brush": "Clouds"}"#),
    (
        "set_brush_setting",
        r#"{"brush": "Clouds", "setting": "smudge", "value": 0.5}"#,
    ),
    ("list_engine_capabilities", r#"{}"#),
    ("list_assets", r#"{"kind": "brush", "tag": "fur"}"#),
    (
        "draw_shape",
        r#"{"layer_id": "layer_default", "object_id": "box", "data": {"geometry": {"kind": "rect", "bbox": {"x": 40, "y": 40, "w": 30, "h": 30}}, "color": [200, 60, 60, 255]}}"#,
    ),
    ("list_selections", r#"{}"#),
    ("get_diff", r#"{"from_seq": 0}"#),
    ("find_atom", r#"{"object_id": "s1"}"#),
    ("get_log", r#"{}"#),
    ("get_preferences", r#"{}"#),
    ("get_checkpoints", r#"{}"#),
    ("get_changesets", r#"{}"#),
    ("list_stashes", r#"{}"#),
    ("list_effects", r#"{}"#),
    ("list_annotations", r#"{}"#),
    ("list_comments", r#"{}"#),
    ("lock_layer", r#"{"layer_id": "layer_default"}"#),
    ("unlock_layer", r#"{"layer_id": "layer_default"}"#),
    //（要给这类工具做示例，得先支持**多步示例** ✓ —— 那是示例机制的扩展 ✓，不是这一条的事 ✗）。
    ("list_layers", r#"{}"#),
    ("sample_color", r#"{"x": 120, "y": 64}"#),
    ("get_document", r#"{}"#),
    // **★ 命名锚点（真机报告 2026-10-15）★**：起稿定死关键点 ⇒ 跨会话不再重估 ✓。
    ("get_anchors", r#"{}"#),
    ("delete_anchor", r#"{"name": "left_eye"}"#),
    ("calibrate", r#"{}"#),
    ("get_stroke_log", r#"{"limit": 10}"#),
    ("create_layer", r#"{"layer_id": "L1", "name": "Layer 1"}"#),
    (
        "brush_stroke",
        r#"{"brush": "100%_Opaque", "layer_id": "L1", "points": [[100, 100, 1], [180, 140, 1], [260, 100, 1]], "color": {"r": 255, "g": 0, "b": 0, "a": 255}, "size": 40}"#,
    ),
    (
        "stroke_path",
        r#"{"layer_id": "L1", "subpaths": [{"start": [60, 200], "segments": [{"op": "C", "c1": [160, 60], "c2": [300, 60], "to": [400, 200]}]}], "brush": "2B_pencil", "size": 24, "color": {"r": 30, "g": 30, "b": 30, "a": 255}}"#,
    ),
    (
        "combine_shapes",
        r#"{"object_ids": ["shape_a", "shape_b"], "mode": "union", "result_id": "merged"}"#,
    ),
    (
        "brush_preview",
        r#"{"brush": "spray", "size": 24, "hardness": 0.6, "opacity": 0.8, "color": {"r": 0, "g": 64, "b": 255, "a": 255}}"#,
    ),
    (
        "export_book_pngs",
        r#"{"doc_ids": ["page-01", "page-02"], "dir": "book-pages"}"#,
    ),
    ("delete_object", r#"{"object_id": "o1"}"#),
    // 参数照原文抄：`add_to_group` 必填 `group_id` 与 `object_id`；
    // `apply_stash` / `discard_stash` 必填 `stash_id`；`convert_to_shape` 必填 `object_id`（`shape_id` 可选）。
    ("add_to_group", r#"{"group_id":"g1","object_id":"L1"}"#),
    ("apply_stash", r#"{"stash_id":"st1"}"#),
    ("discard_stash", r#"{"stash_id":"st1"}"#),
    ("convert_to_shape", r#"{"object_id":"L1"}"#),
    // 参数照原文抄：`cancel_job` 与 `get_job` 必填 `job_id`；`get_render_status` 必填 `atom_id`；
    // `convert_to_path` 必填 `object_id`；`create_mask` 必填 `mask_id` 与 `shape`（说明里给了 kind/bbox 的形状）。
    ("cancel_job", r#"{"job_id":"job1"}"#),
    ("get_job", r#"{"job_id":"job1"}"#),
    ("get_render_status", r#"{"atom_id":"atom1"}"#),
    ("get_inflight", r#"{}"#),
    ("cancel_operation", r#"{}"#),
    ("convert_to_path", r#"{"object_id":"L1"}"#),
    // **区域分析 / 实例**（第 290 轮）：`analyze_region` 必填 `region`（`{x,y,w,h}`，与 `render_region` 同一形状）；
    // `create_instance` 必填 `instance_id` / `layer_id` / `master_id`（`local_transform` 可选）。
    (
        "analyze_region",
        r#"{"region":{"x":0,"y":0,"w":100,"h":100}}"#,
    ),
    (
        "create_instance",
        r#"{"instance_id":"inst1","layer_id":"L1","master_id":"L1"}"#,
    ),
    // `create_annotation`：`type` ∈ region|object|arrow|text|doodle|highlight、
    // `intent` ∈ modify|add|remove|replace|style|move|resize|color、`target` = {target:"region",bbox}；
    // `batch`：`calls` = [{tool, arguments}]（**参数**里的嵌套形状，不是多步示例的写法）。
    (
        "create_annotation",
        r#"{"type":"region","intent":"add","target":{"target":"region","bbox":{"x":10,"y":10,"w":60,"h":60}}}"#,
    ),
    (
        "batch",
        r#"{"calls":[{"tool":"draw_stroke","arguments":{"layer_id":"L1","data":{}}}]}"#,
    ),
    // `clone_stamp` 与 `heal_stamp` 必填 `layer_id`/`points`/`source_offset`（`points` = [[x,y],…]）；
    // `declare_head` 必填 `base_type`（atom|checkpoint）与 `base_id`；`detach_instance` 必填 `instance_id`；
    // `get_atom` / `accept_suggestion` 各必填一个 id。（`add_adjustment`/`add_filter` 的取值说明写"见工具说明"，仍旧不写。）
    ("accept_suggestion", r#"{"suggestion_id":"sug1"}"#),
    (
        "clone_stamp",
        r#"{"layer_id":"L1","points":[[10,10],[50,50]],"source_offset":[0,-30]}"#,
    ),
    (
        "heal_stamp",
        r#"{"layer_id":"L1","points":[[10,10],[50,50]],"source_offset":[0,-30]}"#,
    ),
    ("declare_head", r#"{"base_type":"atom","base_id":"atom1"}"#),
    ("detach_instance", r#"{"instance_id":"inst1"}"#),
    (
        "try_stroke",
        r#"{"layer_id":"L1","brush":"2B_pencil","points":[[10,10],[40,40]],"size":8}"#,
    ),
    ("revert_group", r#"{"group_id":"g-2026-10-19-1"}"#),
    ("revert_to_seq", r#"{"seq":100}"#),
    ("revert_atoms", r#"{"atom_ids":["a1","a2"]}"#),
    (
        "try_batch",
        r#"{"layer_id":"L1","strokes":[{"brush":"2B_pencil","points":[[10,10],[40,40]]}]}"#,
    ),
    ("commit_batch", r#"{"attempt_ids":["a1","a2"]}"#),
    ("discard_stroke", r#"{"attempt_id":"abc123"}"#),
    (
        "revoke_token",
        r#"{"token":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
    ),
    ("list_attempts", r#"{"limit":10,"status":"pending"}"#),
    ("commit_stroke", r#"{"attempt_id":"abc123"}"#),
    ("list_atoms", r#"{"limit":10,"label":"nose"}"#),
    ("get_atom", r#"{"atom_id":"atom1"}"#),
    // **一批"纯 id / 无参数"的工具**（第 293 轮）：这些的必填参数都是 id 或什么都不需要，
    ("export_project", r#"{"path":"exports/demo.yanshi"}"#),
    ("import_project", r#"{"path":"exports/demo.yanshi"}"#),
    // **期 2 块 3（D2）漏了示例**：`verify_package` 注册时没进 TOOL_EXAMPLES，
    // pre-commit 的注册表清单检查当场红 ⇒ 补上（与 import_project 同一路徑写法）。
    ("verify_package", r#"{"path":"exports/demo.yanshi"}"#),
    ("update_stroke", r#"{"object_id":"L1"}"#),
    ("transform_object", r#"{"object_id":"L1"}"#),
    ("restore_object", r#"{"object_id":"L1"}"#),
    ("move_object", r#"{"object_id":"L1"}"#),
    ("resize_canvas_bounds", r#"{"width":200,"height":100}"#),
    ("scale_canvas", r#"{"scale":2,"anchor_name":"center"}"#),
    ("rotate_canvas", r#"{"degrees":90,"anchor_name":"center"}"#),
    (
        "flip_canvas",
        r#"{"direction":"horizontal","anchor_name":"center"}"#,
    ),
    (
        "crop_canvas",
        r#"{"region":{"x":10,"y":10,"w":100,"h":50}}"#,
    ),
    (
        "extend_canvas",
        r#"{"margins":{"left":10,"top":10,"right":10,"bottom":10}}"#,
    ),
    ("revert", r#"{"atom_id":"atom1"}"#),
    ("reapply", r#"{"atom_id":"atom1"}"#),
    ("revert_to", r#"{"atom_id":"atom1"}"#),
    ("restore_checkpoint", r#"{"checkpoint_id":"cp1"}"#),
    ("update_annotation", r#"{"annotation_id":"ann1"}"#),
    ("resolve_annotation", r#"{"annotation_id":"ann1"}"#),
    ("reject_annotation", r#"{"annotation_id":"ann1"}"#),
    ("remove_from_group", r#"{"group_id":"g1","object_id":"L1"}"#),
    (
        "link_to_master",
        r#"{"instance_id":"inst1","master_id":"L1"}"#,
    ),
    ("update_override", r#"{"instance_id":"inst1"}"#),
    ("reject_suggestion", r#"{"suggestion_id":"sug1"}"#),
    ("accept_suggestions", r#"{"suggestion_ids":["sug1"]}"#),
    ("reject_suggestions", r#"{"suggestion_ids":["sug1"]}"#),
    ("list_suggestions", r#"{}"#),
    ("preview_suggestion", r#"{}"#),
    ("list_brushes", r#"{}"#),
    // `policy` ∈ all|none、`mode` ∈ normal|multiply|screen|overlay|darken|lighten|add、
    // `delta` = {dx,dy}、`source_region` / `area` = {x,y,w,h}、`points` = [[x,y],…]。
    // **颜色一律用对象** {r,g,b,a} —— **不能用 "#rrggbb"**：`"#` 会**提前结束** `r#"…"#` 原始字符串。
    // 仍不写的 7 个：`add_adjustment`/`add_filter`（"见工具说明"）、`set_reference`（占位哈希）、
    // `set_property`（key 未知）、`import_psd`（要先有 blob）、`suggest`（说明被截断）、`set_preferences`（键未知）。
    ("reorder_layers", r#"{"order":["L1"]}"#),
    ("reorder_objects", r#"{"layer_id":"L1","order":["o1"]}"#),
    ("update_object", r#"{"object_id":"L1","patch":{}}"#),
    (
        "submit_offline",
        r#"{"atoms":[{"kind":"draw_stroke","payload":{}}]}"#,
    ),
    ("resample", r#"{"object_id":"L1"}"#),
    ("path_edit", r#"{"op":"reverse","object_id":"L1"}"#),
    (
        "update_sync_policy",
        r#"{"instance_id":"inst1","policy":"all"}"#,
    ),
    (
        "set_group_transform",
        r#"{"group_id":"g1","delta":{"dx":10,"dy":0}}"#,
    ),
    ("replace_object_data", r#"{"object_id":"L1","data":{}}"#),
    ("update_adjustment", r#"{"object_id":"L1","params":{}}"#),
    ("update_filter", r#"{"object_id":"L1","params":{}}"#),
    (
        "liquify_push",
        r#"{"layer_id":"L1","points":[[10,10]],"direction":[10,0]}"#,
    ),
    ("liquify_twirl", r#"{"layer_id":"L1","points":[[10,10]]}"#),
    ("liquify_pinch", r#"{"layer_id":"L1","points":[[10,10]]}"#),
    ("smudge", r#"{"layer_id":"L1","points":[[10,10]]}"#),
    (
        "patch",
        r#"{"layer_id":"L1","source_region":{"x":0,"y":0,"w":20,"h":20},"target":[40,40]}"#,
    ),
    (
        "scatter_strokes",
        r#"{"layer_id":"L1","seed":1,"area":{"x":0,"y":0,"w":100,"h":100},"palette":[{"r":255,"g":0,"b":0,"a":255}],"brush":"100%_Opaque"}"#,
    ),
    (
        "save_palette",
        r#"{"name":"my.gpl","colors":[{"r":255,"g":0,"b":0,"a":255}]}"#,
    ),
    ("import_asset", r#"{"kind":"brush","name":"my.myb"}"#),
    (
        "set_brush_dynamics",
        r#"{"brush":"100%_Opaque","curve":{"size_pressure":[[0,0.2],[1,1]]}}"#,
    ),
    ("get_brush_dynamics", r#"{"brush":"100%_Opaque"}"#),
    (
        "set_brush_curve",
        // 原始偏移口径：hardness 随 pressure 从 -0.2 到 +0.2（.myb 里的原值，不是倍率）。
        r#"{"brush":"100%_Opaque","setting":"hardness","input":"pressure","points":[[0,-0.2],[1,0.2]]}"#,
    ),
    (
        "apply_curve_preset",
        r#"{"brush":"100%_Opaque","shape":"ease-in"}"#,
    ),
    // **无参数工具**（✓，第 404 轮批量补 ✓）：这些 spec 的 `params` 是空数组 ✓
    //（`commit_changeset` / `commit_transaction` 之类确实需要先有开启的变更集 ✓ ⇒ 归"需要前置状态"是**合理**的 ✓）
    (
        "set_property",
        r#"{"layer_id":"layer_default","key":"visible","value":true}"#,
    ),
    ("texture_background", r#"{"texture":"Paper001.png"}"#),
    (
        "rebackground",
        r#"{"color":{"r":30,"g":60,"b":120,"a":255}}"#,
    ),
    (
        "toned_ground",
        r#"{"color":{"r":210,"g":190,"b":160,"a":255}}"#,
    ),
    // 实际用过 ✓）与 `filter_name`（spec 里写"见工具说明" ✗ ⇒ **取值域在渲染层** ✓：
    // `crates/yanshi-render/src/filter.rs` 的解析分支列出了 invert / posterize / blur / sharpen / noise … ✓）。
    (
        "add_filter",
        r#"{"layer_id":"layer_default","filter_name":"invert"}"#,
    ),
    (
        "add_adjustment",
        r#"{"layer_id":"layer_default","adjustment_type":"invert"}"#,
    ),
    (
        "apply_adjustments",
        r#"{"layer_id":"layer_default","adjustments":[{"adjustment_type":"exposure","params":{"ev":0.3}},{"adjustment_type":"vibrance","params":{"amount":0.6}}]}"#,
    ),
    // **风格预设系统**：先 list 查 id、再 get/preview 看展开、最后 apply 落成（二次 apply 同参走更新不叠加）。
    ("list_presets", r#"{"tag":"夜景"}"#),
    ("get_preset", r#"{"preset_id":"hong_kong"}"#),
    (
        "preview_preset",
        r#"{"preset_id":"hong_kong","strength":0.6,"knobs":{"teal":0.3}}"#,
    ),
    (
        "apply_preset",
        r#"{"preset_id":"hong_kong","layer_id":"layer_default","strength":0.8}"#,
    ),
    // **`suggest`**（✓）：唯一必填参数 `patch` 是**非空的工具步骤数组** ✓ ⇒
    (
        "suggest",
        r#"{"patch":[{"tool":"add_filter","arguments":{"layer_id":"layer_default","filter_name":"invert"}}],"summary":"把画面反相"}"#,
    ),
    ("set_layer_blend", r#"{"layer_id":"L1","mode":"multiply"}"#),
    ("collect_diagnostics", r#"{"include_thumbnail":false}"#),
    // 三个工具此前没有示例：删除文档、导入 PSD、设置参考图。
    // 它们都是"用户会问怎么用"的工具，而且各自的坑都写在下面对应的注释里。
    (
        "delete_document",
        // ⚠️ `document_id` 与 `doc_id` **不是一回事**：`doc_id` 是本次调用的会话文档（框架按需创建），
        // `document_id` 才是要被删掉的那一份。所以这条示例**必须显式写 document_id**。
        r##"{"document_id": "sample-oil"}"##,
    ),
    // **release/reopen 薄包装**：参数面只有一个必填 document_id，示例照抄即可；
    // 前置状态是「磁盘上已有这份文档」（先 new_document 建一份，再 release 掉）。
    ("release_document", r#"{"document_id":"sample-oil"}"#),
    ("reopen_document", r#"{"document_id":"sample-oil"}"#),
    (
        "export_psd_layers",
        r##"{"filename": "yanshi-export.psd"}"##,
    ),
    (
        "import_psd_layers",
        r##"{"blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000", "name_prefix": "PSD·"}"##,
    ),
    (
        "import_psd",
        r##"{"layer_id": "layer_default", "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000"}"##,
    ),
    // **stroke_heatmap**（反馈 5.6）：唯一必填参数是 region（与 render_region 同形）⇒ 只给必填项就成立 ✓。
    (
        "stroke_heatmap",
        r#"{"region":{"x":0,"y":0,"w":400,"h":300}}"#,
    ),
    // **yanshi_help**（两级帮助）：查一个工具的完整契约。
    ("yanshi_help", r#"{"names":["brush_stroke"]}"#),
    // **reference_trace_region**（Study 专属，只读参考图分析；须显式 `--profile study` 点名）。
    // 掩膜二选一：这里用 polygon（图像像素坐标）；改用掩膜 PNG 时把 polygon 换成 mask_path。
    // 不读不写任何文档，故示例里没有 doc_id／layer_id。
    (
        "reference_trace_region",
        r#"{"image_path":"ref.png","polygon":[[10,10],[200,10],[200,300],[10,300]]}"#,
    ),
];
