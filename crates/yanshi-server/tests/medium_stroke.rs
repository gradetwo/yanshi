//! **`medium_stroke`** ✓ —— MCP/工具侧用**介质插件**画画 ✓（真实用户 P1-3 ✓）。
//!
//! **原症状** ✓：油画/水彩只有**浏览器端**能画 ✗（插件是 wasm ✓）⇒ agent 侧只能画"面条线" ✗。
//! **本测试证明** ✓：服务端**原生调用插件** ✓，产出与浏览器端**同形** ✓ ——
//! 一条 `import_image` 补丁 ✓、对象上记着 `{id, version}` ✓、**像素真的非空且有层次** ✓。

mod common;
use common::{registry, workspace};
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};



fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_medium", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

fn setup(workspace: &mut Workspace) {
    workspace
        .create_document(
            NewDocument::new("doc_medium", 200, 200),
            "human:1",
            "session:test",
        )
        .unwrap();
    let mut ctx = context(workspace);
    registry().call(&mut ctx, "create_layer", &json!({ "layer_id": "L" }));
}

/// **六个介质都能经工具画出来** ✓，且对象的 `medium` 记着 **id + version** ✓。
#[test]
fn every_medium_can_be_painted_through_the_tool() {
    let mut workspace = workspace();
    setup(&mut workspace);
    for medium in ["oil", "watercolor", "marker", "pencil", "pixel", "example"] {
        let made = {
            let mut ctx = context(&mut workspace);
            registry().call(
                &mut ctx,
                "medium_stroke",
                &json!({
                    "layer_id": "L",
                    "object_id": format!("m_{medium}"),
                    "medium": medium,
                    "points": [[20.0, 20.0, 1.0], [40.0, 30.0, 0.6], [60.0, 44.0, 0.3]],
                    "size": 22,
                    "color": {"r": 220, "g": 60, "b": 40, "a": 255},
                }),
            )
        };
        assert_eq!(made["ok"], json!(true), "{medium} 应当画得出来：{made}");
        assert_eq!(made["medium"]["id"], json!(medium), "{made}");
        assert!(
            made["medium"]["version"].as_u64().unwrap_or(0) >= 1,
            "{made}"
        );
        let got = {
            let mut ctx = context(&mut workspace);
            registry().call(
                &mut ctx,
                "get_object",
                &json!({ "object_id": format!("m_{medium}") }),
            )
        };
        assert_eq!(got["data"]["medium"]["id"], json!(medium), "{got}");
        assert_eq!(
            got["type"],
            json!("raster_patch"),
            "应当落成光栅补丁：{got}"
        );
        let bbox = got["bbox"].as_array().cloned().unwrap_or_default();
        let w = bbox.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let h = bbox.get(3).and_then(|v| v.as_f64()).unwrap_or(0.0);
        assert!(w > 10.0 && h > 5.0, "{medium} 的补丁应当覆盖笔迹：{got}");
    }
}

/// **压力真的影响介质笔触** ✓（按点给压力 ⇒ 上墨更少 ✓ —— 与内核笔迹同一条语义 ✓）。
///
/// **判据用"渲染出来的墨量差"** ✓，不是"补丁字节数" ✗ —— 后者只反映区域大小 ✓
///（我第一版就是拿它当依据 ✓，而返回里根本没有那个字段 ✗ ⇒ 又是"猜返回结构" ✗）。
#[test]
fn per_point_pressure_thins_a_medium_stroke() {
    let mut workspace = workspace();
    setup(&mut workspace);
    let ink = |workspace: &mut Workspace| -> usize {
        let (_, _, pixels) = workspace
            .document_mut("doc_medium")
            .unwrap()
            .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 200.0, 200.0))
            .expect("区域渲染应成功");
        pixels
            .chunks_exact(4)
            .filter(|pixel| {
                (u32::from(pixel[0]) * 299 + u32::from(pixel[1]) * 587 + u32::from(pixel[2]) * 114)
                    / 1000
                    < 200
            })
            .count()
    };
    let full_before = ink(&mut workspace);
    {
        let mut ctx = context(&mut workspace);
        let made = registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({"layer_id": "L", "object_id": "full", "medium": "oil",
                    "points": [[20.0, 40.0], [50.0, 40.0], [80.0, 40.0]], "size": 20,
                    "color": {"r": 20, "g": 20, "b": 20, "a": 255}}),
        );
        assert_eq!(made["ok"], json!(true), "{made}");
    }
    let full_ink = ink(&mut workspace) - full_before;
    let ramped_before = ink(&mut workspace);
    {
        let mut ctx = context(&mut workspace);
        let made = registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({"layer_id": "L", "object_id": "ramped", "medium": "oil",
                    "points": [[20.0, 140.0, 1.0], [50.0, 140.0, 0.3], [80.0, 140.0, 0.0]], "size": 20,
                    "color": {"r": 20, "g": 20, "b": 20, "a": 255}}),
        );
        assert_eq!(made["ok"], json!(true), "{made}");
    }
    let ramped_ink = ink(&mut workspace) - ramped_before;
    assert!(full_ink > 0, "满压力那条应当有墨（实测 {full_ink}）");
    assert!(
        ramped_ink < full_ink,
        "带压力那条应当更细 ⇒ 墨量更少（满 {full_ink} vs 带压力 {ramped_ink}）"
    );
    assert!(
        ramped_ink * 3 > full_ink,
        "最轻也不该消失（实测 {ramped_ink} vs 满 {full_ink}）"
    );
}

/// **服务端会回读画布做混色** ✓（真实用户报告的第 2 条 ✓）。
///
/// **这条测试原来是反的** ✗：我当时如实写着"服务端不回读画布 ✓，混色退化为笔尖自身" ✓，
/// 并断言"它照样是一条 `import_image` 补丁" ✓ —— 那是**如实记录缺陷** ✓，不是期望 ✓。
/// 现在回读做上了 ✓ ⇒ 断言必须**翻过来** ✓：
/// **同一笔、只换已有底色 ⇒ 落下来的像素必须明显不同** ✓。
///
/// **判据为什么要用"两幅文档对比"** ✓：混色是**相对底色**的效应 ✓，
/// 只看一幅图分不出"真混色"与"静态叠加" ✗ ⇒ 必须**控制变量** ✓。
#[test]
fn the_server_side_medium_now_reads_the_canvas_back() {
    let mut workspace = workspace();
    setup(&mut workspace);
    let paint_into = |workspace: &mut Workspace, doc: &str, object: &str| -> usize {
        let made = {
            let mut ctx = ToolContext::new(workspace, doc, "human:1", "session:test")
                .with_owner(true)
                .with_wait_for_render(true, 4_000);
            registry().call(
                &mut ctx,
                "medium_stroke",
                &json!({"layer_id": "L", "object_id": object, "medium": "oil",
                        "points": [[20.0, 20.0, 1.0], [50.0, 30.0, 1.0], [80.0, 40.0, 1.0]],
                        "size": 24, "wetness": 0.9,
                        "color": {"r": 220, "g": 40, "b": 30, "a": 255}}),
            )
        };
        assert_eq!(made["ok"], json!(true), "{made}");
        let (_, _, pixels) = {
            let document = workspace.document_mut(doc).unwrap();
            document
                .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 200.0, 200.0))
                .expect("区域渲染应成功")
        };
        let mut total = 0u64;
        let mut count = 0u64;
        for y in 10..60usize {
            for x in 10..100usize {
                let at = (y * 200 + x) * 4;
                if let Some(pixel) = pixels.get(at..at + 4) {
                    total += u64::from(pixel[0]) + u64::from(pixel[1]) + u64::from(pixel[2]);
                    count += 1;
                }
            }
        }
        (total / count.max(1) / 3) as usize
    };
    let white = paint_into(&mut workspace, "doc_medium", "over_white");
    let mut dark = Workspace::in_memory(DocumentSettings::default());
    {
        let mut request = yanshi_server::NewDocument::new("doc_dark", 200, 200);
        request.background = json!({"r": 0, "g": 0, "b": 0, "a": 255});
        dark.create_document(request, "human:1", "session:test")
            .unwrap();
        let mut ctx = ToolContext::new(&mut dark, "doc_dark", "human:1", "session:test")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        registry().call(&mut ctx, "create_layer", &json!({ "layer_id": "L" }));
    }
    let black = paint_into(&mut dark, "doc_dark", "over_black");
    assert!(
        white > black,
        "白底上的同一笔应当比黑底上更亮 ⇒ 说明插件真的读到了底色 ✓（白 {white} vs 黑 {black}）"
    );
    assert!(
        white.saturating_sub(black) > 8,
        "差距要看得出来 ⇒ 太小说明混色没生效 ✗（白 {white} vs 黑 {black}）"
    );
}

/// **错参数要能教人改** ✓（未知介质 ⇒ 列出可用值 ✓；空点集 ✓；点写错 ✓；笔尖过小 ✓）。
#[test]
fn bad_arguments_are_refused_with_a_reason() {
    let mut workspace = workspace();
    setup(&mut workspace);
    let cases: Vec<(&str, serde_json::Value, &str)> = vec![
        (
            "未知介质",
            json!({"layer_id": "L", "medium": "gouache", "points": [[0.0, 0.0]]}),
            "oil",
        ),
        (
            "空点集",
            json!({"layer_id": "L", "medium": "oil", "points": []}),
            "至少一个点",
        ),
        (
            "点不是数组",
            json!({"layer_id": "L", "medium": "oil", "points": [1, 2]}),
            "不是数组",
        ),
        (
            "笔尖过小",
            json!({"layer_id": "L", "medium": "oil", "points": [[0.0, 0.0]], "size": 0.2}),
            "≥ 1",
        ),
    ];
    for (label, args, expected) in cases {
        let refused = {
            let mut ctx = context(&mut workspace);
            registry().call(&mut ctx, "medium_stroke", &args)
        };
        assert_eq!(
            refused["ok"],
            json!(false),
            "「{label}」应当被拒：{refused}"
        );
        let detail = refused["context"]["detail"].as_str().unwrap_or_default();
        assert!(
            detail.contains(expected),
            "「{label}」的原因应当提到「{expected}」，实测：{detail}"
        );
    }
}

/// **`texture` 参数经工具层真的生效** ✓（真实用户报告"油画纹理过重" ✓）。
///
/// **为什么在工具层再测一遍** ✓：插件侧的测试（`yanshi-medium-oil` ✓）证明的是**插件**对 ✓；
/// 而用户走的是 `medium_stroke` ✓ ⇒ 参数**有没有被接上**是**另一件事** ✗
///（这一路我已经栽过：能力存在 ≠ 调用方够得着 ✓，就像当初的介质本身 ✓）。
///
/// **判据** ✓：同一笔、只改 `texture` ✓ ⇒ **平滑度必须明显提高** ✓
///（用"水平相邻 alpha 的平均绝对差"衡量 ✓，与插件侧同一口径 ✓）。
///
/// **★ 第 1440 轮：每次测量用独立文档 ✓**（与第 916／1356 轮同一个坑的第三次发现 ✓）：
/// 旧写法把 `texture=0` 与 `texture=1` **同一坐标叠在同一层** ✗ ⇒
/// 第二次量的是**两笔叠加的合成画面** ✗ —— 前一笔的墨污染后一笔的采样 ✓。
/// 当年它靠旧 `bristle_angle` 的随机角**碰巧**拉开了 13% 的差距 ✓；
/// 本修复把角掩回 0..=π 后（每枚 dab 都变 ✓）** realized 角重抽** ✗ ⇒ 叠加测量翻向 ✗
/// ⇒ 红的是**测量的混淆** ✗，不是产品 ✗（插件侧 `texture_reduces_grain` 始终绿 ✓）。
/// **改法只治根**：两次各用**全新工作区** ⇒ 同一 `canvas_seed`（同坐标同尺寸 ⇒ 同角 ✓）⇒
/// **唯一变量回到 `texture` 本身** ✓。门槛**没有松动**（仍是 2% ✓）。
#[test]
fn the_texture_parameter_reaches_the_plugin() {
    let roughness = |object: &str, texture: f64| -> f64 {
        let mut workspace = workspace();
        setup(&mut workspace);
        let made = {
            let mut ctx = context(&mut workspace);
            registry().call(
                &mut ctx,
                "medium_stroke",
                &json!({"layer_id": "L", "object_id": object, "medium": "oil",
                        "points": [[30.0, 30.0, 1.0], [50.0, 30.0, 1.0], [70.0, 30.0, 1.0], [90.0, 30.0, 1.0]],
                        "size": 46, "wetness": 0.65, "texture": texture,
                        "color": {"r": 200, "g": 60, "b": 40, "a": 255}}),
            )
        };
        assert_eq!(made["ok"], json!(true), "{made}");
        let (_, _, pixels) = {
            let document = workspace.document_mut("doc_medium").unwrap();
            document
                .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 200.0, 200.0))
                .expect("区域渲染应成功")
        };
        let mut total = 0f64;
        let mut count = 0f64;
        //
        let lum = |pixel: &[u8]| {
            (f64::from(pixel[0]) * 299.0
                + f64::from(pixel[1]) * 587.0
                + f64::from(pixel[2]) * 114.0)
                / 1000.0
        };
        let inked = |pixel: &[u8]| lum(pixel) < 250.0;
        for y in 0..200usize {
            for x in 0..199usize {
                let a = (y * 200 + x) * 4;
                let b = a + 4;
                if let (Some(left), Some(right)) = (pixels.get(a..a + 4), pixels.get(b..b + 4)) {
                    if inked(left) && inked(right) {
                        total += (lum(left) - lum(right)).abs();
                        count += 1.0;
                    }
                }
            }
        }
        total / count.max(1.0)
    };
    let rough = roughness("rough", 0.0);
    let smooth = roughness("smooth", 1.0);
    eprintln!(
        "  工具层纹理（亮度口径 ✓）：texture=0 粗糙度 {rough:.2} ⇒ texture=1 粗糙度 {smooth:.2}"
    );
    assert!(
        smooth < rough,
        "texture=1 应当明显更平滑 ⇒ 否则说明参数没被接上 ✗（0 ⇒ {rough:.2}，1 ⇒ {smooth:.2}）"
    );
    //
    assert!(
        smooth < rough * 0.98,
        "texture=1 应当至少平滑 2% ⇒ 否则说明参数没被接上 ✗（0 ⇒ {rough:.2}，1 ⇒ {smooth:.2}）"
    );
}

/// **画布尺寸每次都回；越界过半就明确警告** ✓（真实用户画作的**头号原因** ✓）。
///
/// **他的实测** ✓：一条笔触的范围是 `x=-45, y=-45, w=1114, h=100` ✓，而画布只有 **1024×1024** ✓
/// ⇒ 四处越界 ✓、画面四边被裁 ✓、中间大片空白 ✓ ⇒ 他形容"一塌糊涂" ✓。
/// **工具此前从不告诉他画布多大** ✗ ⇒ 调用方只能猜 ✓ ⇒ 猜错就整幅错位 ✓。
#[test]
fn a_stroke_outside_the_canvas_is_reported_with_the_canvas_size() {
    let mut workspace = workspace();
    setup(&mut workspace);
    let normal = {
        let mut ctx = context(&mut workspace);
        registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({"layer_id": "L", "object_id": "normal", "medium": "oil",
                    "points": [[20.0, 20.0, 1.0], [60.0, 40.0, 1.0]], "size": 20}),
        )
    };
    assert_eq!(normal["ok"], json!(true), "{normal}");
    assert_eq!(
        normal["canvas"]["width"],
        json!(200.0),
        "必须回画布宽：{normal}"
    );
    assert_eq!(
        normal["canvas"]["height"],
        json!(200.0),
        "必须回画布高：{normal}"
    );
    assert!(
        normal["outside_fraction"].as_f64().unwrap_or(1.0) < 0.5,
        "画布内的笔触不该被判越界：{normal}"
    );
    assert!(
        normal["coordinate_warning"].is_null() || normal.get("coordinate_warning").is_none(),
        "画布内的笔触不该警告：{normal}"
    );

    let outside = {
        let mut ctx = context(&mut workspace);
        registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({"layer_id": "L", "object_id": "outside", "medium": "oil",
                    "points": [[-45.0, -45.0, 1.0], [1069.0, -45.0, 1.0]], "size": 40}),
        )
    };
    assert_eq!(outside["ok"], json!(true), "仍然画（不是拒绝）：{outside}");
    assert_eq!(outside["canvas"]["width"], json!(200.0), "{outside}");
    let warning = outside["coordinate_warning"].as_str().unwrap_or_default();
    assert!(!warning.is_empty(), "越界过半必须给出警告：{outside}");
    assert!(warning.contains("200"), "警告里要带画布尺寸：{warning}");
    assert!(
        outside["outside_fraction"].as_f64().unwrap_or(0.0) > 0.5,
        "越界比例应当过半：{outside}"
    );
}

/// **照用户报告的原参数，在工具层验插值** ✓（他说"依然是离散的盖章圆点" ✗）。
///
/// **为什么这条必须存在** ✓：我此前的插值证据只在**宿主层**（`yanshi-medium-host` ✓：
/// 两点相距 160px、笔尖 24 ⇒ 最长空列 2 列 ✓），而你走的是 **`medium_stroke`** ✓ ⇒
/// **层的差别正是"能力存在"与"调用方够得着"的差别** ✗ —— 这个坑我在本项目里已经栽过好几次 ✓
///（介质本身 ✓、`texture` ✓、吸管 ✓）⇒ 所以**必须在你用的那一层测** ✓。
///
/// **照抄他的参数** ✓：`watercolor`、三点 `[[50,150],[400,150],[750,150]]`、`size:80`、`texture:1` ✓。
/// 判据 ✓：沿笔触中线，**连续空列**不得超过笔尖的很小一部分 ✓（断了的话会是几十列 ✓）。
#[test]
fn the_users_three_point_watercolour_stroke_is_interpolated() {
    let mut workspace = workspace();
    setup(&mut workspace);
    let made = {
        let mut ctx = context(&mut workspace);
        registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({
                "layer_id": "L", "object_id": "interp", "medium": "watercolor",
                "points": [[50.0, 150.0, 1.0], [400.0, 150.0, 1.0], [750.0, 150.0, 1.0]],
                "size": 80, "texture": 1,
                "color": {"r": 40, "g": 80, "b": 160, "a": 255}
            }),
        )
    };
    assert_eq!(made["ok"], json!(true), "{made}");
    let bbox: Vec<f64> = {
        let got = {
            let mut ctx = context(&mut workspace);
            registry().call(&mut ctx, "get_object", &json!({ "object_id": "interp" }))
        };
        got["bbox"]
            .as_array()
            .map(|values| values.iter().filter_map(|value| value.as_f64()).collect())
            .unwrap_or_default()
    };
    assert_eq!(bbox.len(), 4, "应当有包围盒：{bbox:?}");
    assert!(
        bbox[2] > 600.0,
        "补丁应当横跨整条笔触（实测宽 {}）",
        bbox[2]
    );
    let (_, _, pixels) = workspace
        .document_mut("doc_medium")
        .unwrap()
        .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 200.0, 200.0))
        .expect("区域渲染应成功");
    let mut inked = [false; 200];
    for (x, slot) in inked.iter_mut().enumerate() {
        for y in 0..200usize {
            let at = (y * 200 + x) * 4;
            let pixel = &pixels[at..at + 4];
            let lum =
                (u32::from(pixel[0]) * 299 + u32::from(pixel[1]) * 587 + u32::from(pixel[2]) * 114)
                    / 1000;
            if lum < 220 {
                *slot = true;
                break;
            }
        }
    }
    let first = inked.iter().position(|has| *has);
    let last = inked.iter().rposition(|has| *has);
    let mut worst_gap = 0usize;
    let mut current = 0usize;
    if let (Some(first), Some(last)) = (first, last) {
        for has in &inked[first..=last] {
            if *has {
                current = 0;
            } else {
                current += 1;
                worst_gap = worst_gap.max(current);
            }
        }
    }
    eprintln!(
        "  工具层插值：上墨列 {first:?}..{last:?}，**跨度之内**最长空列 {worst_gap} ✓（修之前会是几十列 ✗）"
    );
    assert!(
        worst_gap < 20,
        "笔触跨度之内不该有可见断裂 ⇒ 说明点与点之间**没有补间** ✗（实测 {worst_gap} 列）"
    );
    if let (Some(first), Some(last)) = (first, last) {
        assert!(
            last - first > 60,
            "笔触应当横跨一段（实测 {first}..{last}）"
        );
    }
}

/// **介质也收三种颜色写法** ✓（`{r,g,b,a}` / `[r,g,b,(a)]` / `"#RRGGBB"` ✓）——
/// 与画笔、形状、笔迹**同一个解析器** ✗（三条路各写一套，用户就得多记三套 ✓，
/// 而"三套系统机制不清晰"正是用户报过的 ✓）。
///
/// **判据** ✓：**同一个颜色、两种写法 ⇒ 画面必须逐字节相同** ✓
///（这比"两种都能跑通"强得多 ✗ —— 它同时钉住"hex 解析对不对" ✓ 与"老写法没被改坏" ✓）。
///
/// **量法** ✓：每种写法各用**一个全新的文档**（`object_id` / 图层都干净 ✓）——
/// 若把两笔放进同一个文档 ✓，插件可能按对象 id 播种 ✗ ⇒ 两笔本就不同 ✓，那会**冤判**成"hex 解析错" ✓。
#[test]
fn three_colour_spellings_paint_the_same_pixels() {
    let paint = |colour: serde_json::Value| -> Vec<u8> {
        let mut workspace = workspace();
        setup(&mut workspace);
        let made = {
            let mut ctx = context(&mut workspace);
            registry().call(
                &mut ctx,
                "medium_stroke",
                &json!({"layer_id": "L", "object_id": "obj_colour", "medium": "marker",
                        "points": [[40.0, 60.0, 1.0], [120.0, 60.0, 1.0]],
                        "size": 24, "color": colour}),
            )
        };
        assert_eq!(made["ok"], json!(true), "两种写法都该能画：{made}");
        workspace
            .document_mut("doc_medium")
            .unwrap()
            .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 200.0, 200.0))
            .expect("区域渲染应成功")
            .2
    };
    let object_form = paint(json!({"r": 220, "g": 60, "b": 40, "a": 255}));
    let hex_form = paint(json!("#dc3c28"));
    let inked = object_form.iter().filter(|byte| **byte != 255).count();
    assert!(
        inked > 0,
        "对象写法应当真的画上东西 ✓（实测非白字节 {inked}）"
    );
    let differing = object_form
        .iter()
        .zip(hex_form.iter())
        .filter(|(left, right)| left != right)
        .count();
    let first = object_form
        .iter()
        .zip(hex_form.iter())
        .position(|(left, right)| left != right);
    assert_eq!(
        differing, 0,
        "同一颜色的两种写法必须逐字节相同 ✓（实测不同 {differing} 字节 ✓，第一处在 {first:?}）"
    );
}

/// **介质也认 `smooth`** ✓（与画笔 / `draw_stroke` **同一个实现** ✓）。
///
/// **判据** ✓：`smooth: true` ⇒ **交给插件的点数必须显著变多** ✓
///（插件那条路的结果里直接带 `dabs` = 收到的点数 ✓）——
/// 没接上时它等于控制点数 ✓ ⇒ **能红** ✓。
///
/// **判据两条** ✓（都能红 ✓）：① 交给插件的点数**显著变多** ✓；② **画面必须变** ✓
///（"两个不同的输入 ⇒ 两个不同的输出" ✓ —— 这条才是本项目认的形状 ✓）。
/// 实测：`dabs 5 ⇒ 33` ✓、像素**不同 29775 字节** ✓；把插件的 smooth 关掉 ⇒ ① **当场红** ✓。
///
/// **记一条我自己踩的坑** ✗：我第一次测这条判据时得到"像素 0 字节不同" ✗，
/// 差点写下"介质这条路上平滑看不见"这种**错的结论** ✗ ——
/// 真因是**我的临时关闭补丁根本没打上** ✗（锚点在三个工具里都一样 ✓ ⇒ `assert count == 1` 拦住了 ✓，
/// 而我把"没打上"当成了"打了也没差别" ✓）。**判据报"没差别"时，先怀疑判据本身** ✓。
#[test]
fn a_smoothed_medium_stroke_hands_more_points_to_the_plugin() {
    let paint = |points: serde_json::Value, smooth: bool| -> (u64, Vec<u8>) {
        let mut workspace = workspace();
        setup(&mut workspace);
        let made = {
            let mut ctx = context(&mut workspace);
            registry().call(
                &mut ctx,
                "medium_stroke",
                &json!({"layer_id": "L", "object_id": "obj_smooth", "medium": "oil", "size": 20,
                        "points": points, "smooth": smooth}),
            )
        };
        assert_eq!(made["ok"], json!(true), "{made}");
        let pixels = workspace
            .document_mut("doc_medium")
            .unwrap()
            .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 200.0, 200.0))
            .expect("区域渲染应成功")
            .2;
        (made["dabs"].as_u64().unwrap_or(0), pixels)
    };
    let control = json!([
        [30.0, 40.0, 1.0],
        [70.0, 150.0, 1.0],
        [110.0, 40.0, 1.0],
        [150.0, 150.0, 1.0],
        [180.0, 40.0, 1.0]
    ]);
    let (plain_dabs, plain_pixels) = paint(control.clone(), false);
    let (smoothed_dabs, smoothed_pixels) = paint(control, true);
    eprintln!(
        "  介质 smooth：不平滑 dabs={plain_dabs} ⇒ 平滑 dabs={smoothed_dabs}（像素不同 {} 字节）",
        smoothed_pixels
            .iter()
            .zip(plain_pixels.iter())
            .filter(|(left, right)| left != right)
            .count()
    );
    assert_eq!(plain_dabs, 5, "不平滑时交给插件的就是 5 个控制点 ✓");
    assert!(
        smoothed_dabs > plain_dabs * 3,
        "`smooth: true` 必须把手里的点**加密**再交给插件 ✗（实测 {plain_dabs} ⇒ {smoothed_dabs}）"
    );
    let inked = smoothed_pixels.iter().filter(|byte| **byte != 255).count();
    assert!(
        inked > 0,
        "平滑那一笔应当真的画上东西 ✓（实测非白字节 {inked}）"
    );
    let differing = smoothed_pixels
        .iter()
        .zip(plain_pixels.iter())
        .filter(|(left, right)| left != right)
        .count();
    assert!(
        differing > 0,
        "`smooth: true` 必须改到画面 ✗（实测两条路径逐字节相同 ✓ ⇒ 平滑没生效 ✓）"
    );
}

/// **P2-8（介质笔触臂）**：`medium_stroke` 的 `color`／`color_to` 同样只取 RGB ⇒
/// `#RRGGBBAA` 的半透明 alpha 被静默丢掉（`color` 只认对象式 `a`，`color_to` 只取 RGB）⇒
/// 进 `warnings`，与 `brush_stroke` 同一条信号。
/// **⇒ 变异**：`hex_alpha_dropped` 恒回 `None` ⇒ 半透明臂红 ✓。
#[test]
fn medium_stroke_warns_on_semi_transparent_hex_alpha() {
    let mut workspace = workspace();
    setup(&mut workspace);
    let stroke = |workspace: &mut Workspace, color: serde_json::Value| {
        let mut ctx = context(workspace);
        registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({
                "layer_id": "L", "medium": "oil",
                "points": [[20.0, 20.0, 1.0], [40.0, 30.0, 0.6], [60.0, 44.0, 0.3]],
                "size": 22, "color": color,
            }),
        )
    };
    let has_alpha_note = |result: &serde_json::Value| {
        result["warnings"]
            .as_array()
            .map(|items| {
                items.iter().any(|item| {
                    item.as_str()
                        .map(|text| text.contains("alpha") && text.contains("被忽略"))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    };
    let semi = stroke(&mut workspace, json!("#ff000080"));
    assert_eq!(semi["ok"], json!(true), "{semi}");
    assert!(
        has_alpha_note(&semi),
        "半透明 #RRGGBBAA 必须进 warnings（alpha 被忽略）：{semi}"
    );
    let hex6 = stroke(&mut workspace, json!("#ff0000"));
    assert_eq!(hex6["ok"], json!(true), "{hex6}");
    assert!(
        !has_alpha_note(&hex6),
        "6 位 hex 没有 alpha，不许报 alpha 警告：{hex6}"
    );
}

/// **P-4（P-7）：`size` 420 真的落成 420 宽** ✓ —— 六个介质的 `max_dab` 从 64 提到 512 之前，
/// `size_used` 被夹到 64，带宽恒 64（回执已明示夹紧，`dirty_bbox` 却按请求值算，第 1416 轮修过一半）。
/// **⇒ 变异**：任一插件的 `MAX_DAB` 改回 64 ⇒ `size_used` 回 64，本测试红；宿主表改回 64 ⇒ 同样红。
#[test]
fn medium_stroke_size_420_is_really_420_wide() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_medium420", 1000, 500),
            "human:1",
            "session:test",
        )
        .unwrap();
    let mut ctx = ToolContext::new(&mut workspace, "doc_medium420", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    registry().call(&mut ctx, "create_layer", &json!({ "layer_id": "L" }));
    let made = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_medium420", "human:1", "session:test")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({
                "layer_id": "L",
                "object_id": "m_oil420",
                "medium": "oil",
                "points": [[100.0, 250.0, 1.0], [900.0, 250.0, 1.0]],
                "size": 420,
                "color": {"r": 200, "g": 90, "b": 40, "a": 255},
            }),
        )
    };
    assert_eq!(made["ok"], json!(true), "{made}");
    assert_eq!(
        made["size_used"],
        json!(420.0),
        "size 420 不许再夹到 64：{made}"
    );
    assert!(
        made.get("size_clamped").is_none(),
        "size 420 在上限内，不许报夹紧：{made}"
    );
    // 带宽（dirty_bbox 的高）≈ 420：横笔的带高就是笔宽。
    let bbox = made["dirty_bbox"].as_array().cloned().unwrap_or_default();
    let h = bbox.get(3).and_then(|v| v.as_f64()).unwrap_or(0.0);
    assert!(
        (400.0..=440.0).contains(&h),
        "带宽应当 ≈420（实测 {h}）：{made}"
    );
    assert!(
        made["painted_pixels"].as_u64().unwrap_or(0) > 100_000,
        "420 宽的带必须真的落墨：{made}"
    );
}

/// **反馈报告 5 §2**：`medium_stroke` 的 size 超限被夹紧时，顶层 `warnings`
/// 必须出现一条警告，写明请求值、夹紧后 `size_used` 与上限 512；不夹紧时
/// 不触发。夹紧行为与 `size_used` 本身不动（500→500、512→512、700→512、
/// 1024→512，与分诊探针一致）。
/// **⇒ 变异**：删掉夹紧警告逻辑 ⇒ 700/1024 两臂红；把警告改成无条件 ⇒
/// 500/512 两臂红。
#[test]
fn medium_stroke_warns_on_top_level_when_size_is_clamped() {
    let mut workspace = workspace();
    setup(&mut workspace);
    let stroke = |workspace: &mut Workspace, size: f64| {
        let mut ctx = context(workspace);
        registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({
                "layer_id": "L", "medium": "oil",
                "points": [[20.0, 20.0, 1.0], [40.0, 30.0, 0.6], [60.0, 44.0, 0.3]],
                "size": size, "color": {"r": 220, "g": 60, "b": 40, "a": 255},
            }),
        )
    };
    let clamp_warnings = |result: &serde_json::Value| -> Vec<String> {
        result["warnings"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .filter(|text| text.contains("夹紧"))
            .collect()
    };
    for (size, expected_used) in [(500.0, 500.0), (512.0, 512.0)] {
        let made = stroke(&mut workspace, size);
        assert_eq!(made["ok"], json!(true), "{made}");
        assert_eq!(made["size_used"], json!(expected_used), "{made}");
        assert!(
            made.get("size_clamped").is_none(),
            "size {size} 在上限内，不许报夹紧：{made}"
        );
        assert!(
            clamp_warnings(&made).is_empty(),
            "size {size} 未夹紧，不许出现夹紧警告：{made}"
        );
    }
    for size in [700.0, 1024.0] {
        let made = stroke(&mut workspace, size);
        assert_eq!(made["ok"], json!(true), "{made}");
        assert_eq!(made["size_used"], json!(512.0), "{made}");
        assert_eq!(made["size_clamped"], json!(true), "{made}");
        let warnings = clamp_warnings(&made);
        assert_eq!(warnings.len(), 1, "超限一笔只许一条夹紧警告：{made}");
        let warning = &warnings[0];
        assert!(
            warning.contains(&format!("请求 size={size}"))
                && warning.contains("上限 512")
                && warning.contains("size_used=512"),
            "夹紧警告须写明请求值、夹紧后 size_used 与上限 512：{warning}（{made}）"
        );
    }
}
