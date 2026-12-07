//! **笔刷落笔工具**（`brush_stroke`）。
//!
//! **为什么拆出来**（色彩体系规划 **Phase 2** + 外部评审报告第 15 项）。
//! 本模块是**纯搬运**：行为**零变化**（全量测试通过即验收）。
//!
//! **注**：`brush_preview` 不在这里 —— 它与选区 helper 交错，留待后续。
//! 本模块的顶层项/方法/字段是 `pub(super)`（`tools.rs` 的 `#[cfg(test)]` 会引用）。

use super::*;

/// **真实传感器输入**（`brush_stroke` 的 `sensors` 参数）✓。
///
/// 此前宿主把 `stroke_to` 的 xtilt/ytilt 恒喂 0、引擎又把 `viewzoom` /
/// `barrel_rotation` 写死 0 ⇒ 19 个输入里 7 个是死的（C1 现状清单 §3 实测）。
/// 本结构把四路真实信号带进来：xtilt/ytilt 走 `stroke_to` 的既有参数，
/// viewzoom / barrel_rotation 走 `hokusai::Brush` 的宿主字段（不进 `.myb`）。
/// **缺省全 0 = 历史行为逐位一致**（引擎注释与回归测试守住）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct BrushSensors {
    /// 笔尖倾斜 X 分量（-1..1，与引擎 `stroke_to` 的 xtilt 同口径）。
    pub xtilt: f32,
    /// 笔尖倾斜 Y 分量（-1..1）。
    pub ytilt: f32,
    /// 笔杆旋转（度，0..360）⇒ 引擎 `barrel_rotation` 输入。
    pub barrel_rotation_deg: f32,
    /// 视图缩放（`log(倍率)`，1 倍 = 0）⇒ 引擎 `viewzoom` 输入。
    pub viewzoom: f32,
}

/// 从 `sensors` 参数对象解析并校验（越界**报错**，不静默夹紧 —— 与 pressure 同纪律）。
pub(super) fn brush_sensors_from_value(value: &Value) -> Result<BrushSensors> {
    let Some(obj) = value.as_object() else {
        return Err(crate::tools::err_detail!(InvalidArgument, "sensors 必须是对象 {xtilt, ytilt, twist_deg, viewzoom}（都可省略）".to_string()));
    };
    let field = |key: &str, lo: f64, hi: f64| -> Result<f32> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(0.0),
            Some(raw) => {
                let Some(v) = raw.as_f64() else {
                    return Err(crate::tools::err_detail!(InvalidArgument, format!("sensors.{key} 必须是数字")));
                };
                if !v.is_finite() || !(lo..=hi).contains(&v) {
                    return Err(crate::tools::err_detail!(InvalidArgument, format!("sensors.{key} 必须在 {lo}..{hi}（给了 {v}）⇒ 越界不静默夹紧" )));
                }
                Ok(v as f32)
            }
        }
    };
    Ok(BrushSensors {
        xtilt: field("xtilt", -1.0, 1.0)?,
        ytilt: field("ytilt", -1.0, 1.0)?,
        barrel_rotation_deg: field("twist_deg", 0.0, 360.0)?,
        viewzoom: field("viewzoom", -8.0, 8.0)?,
    })
}

/// **`color` 里带了会被忽略的 alpha 吗（B4）**：对象式含 `a` 键，或数组 4 元。
/// （只认 `color.a` 这一处：`#RRGGBBAA` 的 alpha 是颜色值的一部分，不叫 `color.a`。）
fn color_has_alpha(value: &Value) -> bool {
    if let Some(object) = value.as_object() {
        return object.contains_key("a");
    }
    value.as_array().is_some_and(|items| items.len() == 4)
}

/// **`color.a` 折成的透明度系数** ✓（P-19：把 `a` 乘进有效 opacity ✓）。
///
/// **口径与颜色解析一致** ✓：
/// * 对象式 `{a}` 按 0..255 字节（与 `parse_colour_value` 同款；浮点 `a` 解析器同样不认 ✓）；
/// * 数组 4 元按 `parse_spec_color` 的量级切换：任一分量 > 1 ⇒ 字节域
///   （`a == 1.0` 例外按不透明，第 948 轮的陷阱同款处理 ✓）；全 ≤ 1 ⇒ 线性域，`a` 直接是 0..1；
/// * `color_space: "linear"` 时数组不做量级切换，`a` 直接是 0..1（与
///   `parse_spec_color_with_space` 的 Linear 分支同款 ✓）。
/// * hex 写法（`#RRGGBBAA`）**不在这里** ✓：它的 alpha 仍按 P2-8 只警告、不生效 ✓，
///   别把两个口径混在一起 ✓。
/// * 无 `a` ⇒ `None`（不碰 opacity ✓）；`a = 255` / `1.0` ⇒ `Some(1.0)` ⇒ 调用方跳过设置 ✓
///   （与修前逐位相同，连 `.myb` 里 `opaque` 随压力的曲线都不动 ✓）。
fn color_alpha_factor(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Option<f64> {
    if let Some(object) = value.as_object() {
        let a = object.get("a")?.as_u64()?;
        return Some(a.min(255) as f64 / 255.0);
    }
    let items = value.as_array()?;
    if items.len() != 4 {
        return None;
    }
    let numbers: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
    if numbers.len() != 4 {
        return None;
    }
    let a = numbers[3];
    if space == Some(yanshi_render::color::ColorSpace::Linear) {
        return Some(a.clamp(0.0, 1.0));
    }
    if numbers.iter().any(|component| *component > 1.0) {
        if a == 1.0 {
            Some(1.0)
        } else {
            Some(a.clamp(0.0, 255.0) / 255.0)
        }
    } else {
        Some(a.clamp(0.0, 1.0))
    }
}

/// **画一段并提交** ✓（反馈期 4：涂抹预算闸自动拆分的落点 ✓）。
///
/// 原先 `write_brush_stroke` 里“单次 `paint_brush` → 单次提交”的一段，原样抽出：
/// 选区裁剪、位图对称合并、blob 落库、`write_import_image` 提交全在里面 ⇒
/// 单笔与拆分段走**同一段代码**，不存在“拆分专用落笔路”与主路漂移的可能 ✓。
/// 调用方责任：
/// * 每段提交前必须重设 `ctx.pending_group_id`（`commit` 里 `take()` 只取走一次 ⇒
///   不重设就只有首段带组）；本函数在提交前统一设成 `seg_group_id`（`Some` 时），
///   单笔调用传 `None` ⇒ 沿用主函数开头已设的调用方 `group_id`，行为一位不动 ✓。
/// * `seg_points_source` 记该段的**落笔后点列**（拆分点列是变换后的最终点列，
///   无法可靠映回变换前控制点；`smooth` 记 `seg_smooth`，拆分段一律 `false` ⇒
///   重放时不再对已平滑点列二次平滑，见 `write_brush_stroke` 的拆分分支注释）。
#[allow(clippy::too_many_arguments)]
fn paint_and_commit_brush_segment(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    seg_points: &[(f64, f64, f64)],
    seg_dtimes: &[f64],
    seg_points_source: &Value,
    seg_times_source: &Value,
    seg_smooth: bool,
    seg_glaze_opacity: Option<f64>,
    seg_brush_params: Option<&Value>,
    seg_color_mixing: yanshi_render::color::ColorMixing,
    seg_sensors: BrushSensors,
    seg_color_space: Option<yanshi_render::color::ColorSpace>,
    seg_symmetry: yanshi_render::Symmetry,
    seg_group_id: Option<&str>,
    seg_force_fresh_object: bool,
) -> Result<BrushSegmentPainted> {
    let mut clipped_away = 0usize;
    let mut clip_coverage: Option<f64> = None;
    let seg_brush_name = require_str(args, "brush")?;
    let layer_id =
        require_str(args, "layer_id").map_err(|error| missing_layer_id_with_layers(ctx, error))?;
    let size_source = args.get("size").cloned().unwrap_or(Value::Null);
    let color_source = args.get("color").cloned().unwrap_or(Value::Null);
    let color_to_source = args.get("color_to").cloned().unwrap_or(Value::Null);
    let smooth_source = json!(seg_smooth);
    let opacity_source = args.get("opacity").cloned().unwrap_or(Value::Null);
    let hardness_source = args.get("hardness").cloned().unwrap_or(Value::Null);
    let symmetry_name = optional_str(args, "symmetry").unwrap_or_else(|| "none".to_owned());
    let sensors_source = args.get("sensors").cloned().unwrap_or(Value::Null);
    // **组 id 每提交必重设** ✓（`commit` 的 `take()` 语义，见本函数文档）：
    if let Some(group_id) = seg_group_id {
        ctx.pending_group_id = Some(group_id.to_owned());
    }
    let paint = paint_brush(
        ctx,
        &seg_brush_name,
        seg_points,
        args.get("size").and_then(Value::as_f64),
        args.get("color"),
        args.get("color_to"),
        seg_glaze_opacity,
        args.get("hardness").and_then(Value::as_f64),
        true,
        Some(&layer_id),
        seg_brush_params,
        seg_color_mixing,
        seg_dtimes,
        None,
        seg_sensors,
        seg_color_space,
    )?;
    let BrushPaint {
        name,
        x0,
        y0,
        width,
        height,
        mut rgba,
        steps,
        painted,
        max_delta,
        delta_distribution,
        fed_base,
        short_stroke_hint,
        is_erase,
    } = paint;
    let composite_started = std::time::Instant::now();
    //     任何调用者传了空串（`unwrap_or_default()` 的常见写法）都会去找 `id=""` 的选区
    if let Some(id) = optional_str(args, "clip_to_selection").filter(|s| !s.trim().is_empty()) {
        let state = document_state(ctx)?;
        // Q4 快路径：`smart_*` 预热的缓存命中时，直接从缓存网格采样，
        // 跳过下面的慢速光栅化（document_state 拉取 + 形状光栅化 + 羽化模糊）。
        // （"latest" 在预热时已解析为具体 id；"combined" 不进缓存，走慢路径。）
        let fast_mask: Option<std::sync::Arc<PrecomputedClipMask>> = ctx
            .cached_clip_mask
            .clone()
            .and_then(|(cid, m)| if cid == id { Some(m) } else { None });
        // ②(b)：组合选区裁剪。当 id 为 "combined"，或为 "latest"/"1"/"true"/"all"
        // 且存在 Add/Subtract/Intersect 组合链时，用渲染层现成的 SelectionSet
        // 做逐像素组合覆盖度（每个子选区有 bbox 快速剔除，2~3 个选区仅 +2ns）。
        // 单选区或无组合链时走原有的单选区 O(1) 路径，零性能影响。
        let want_combined = id.as_str() == "combined" || {
            let mut count = 0usize;
            let mut has_chain = false;
            for s in state.selections.values().filter(|s| !s.is_deleted()) {
                count += 1;
                if s.mode != "new" {
                    has_chain = true;
                }
            }
            matches!(id.as_str(), "1" | "true" | "latest" | "all") && count >= 2 && has_chain
        };
        let combined_set: Option<yanshi_render::selection::SelectionSet> = if want_combined {
            let mut ordered: Vec<_> = state
                .selections
                .values()
                .filter(|s| !s.is_deleted())
                .collect();
            ordered.sort_by(|a, b| a.created_by.as_str().cmp(b.created_by.as_str()));
            let mut set = yanshi_render::selection::SelectionSet::new();
            for s in ordered {
                set.push(yanshi_render::selection::SelectionShape::from_selection(s));
            }
            Some(set)
        } else {
            None
        };
        let alive: Vec<(String, yanshi_core::Bbox)> = state
            .selections
            .iter()
            .filter(|(_, selection)| !selection.is_deleted())
            .filter_map(|(selection_id, selection)| {
                let owned_bbox;
                let bbox = match selection.shape.get("bbox") {
                    Some(bbox) => bbox,
                    None => {
                        let num = |k: &str| selection.shape.get(k).and_then(Value::as_f64);
                        let wh = |k1: &str, k2: &str| num(k1).or_else(|| num(k2));
                        if let (Some(x), Some(y), Some(w), Some(h)) =
                            (num("x"), num("y"), wh("w", "width"), wh("h", "height"))
                        {
                            owned_bbox = json!({"x": x, "y": y, "w": w, "h": h});
                            &owned_bbox
                        } else if let (Some(cx), Some(cy), Some(rx), Some(ry)) =
                            (num("cx"), num("cy"), num("rx"), num("ry"))
                        {
                            owned_bbox =
                                json!({"x": cx - rx, "y": cy - ry, "w": rx * 2.0, "h": ry * 2.0});
                            &owned_bbox
                        } else if selection.shape.get("kind").and_then(Value::as_str)
                            == Some("bitmap")
                        {
                            //     （`kind: bitmap` 形如 `{blob_hash, width?, height?}`；
                            let num = |k: &str| selection.shape.get(k).and_then(Value::as_f64);
                            let (w, h) = (num("width"), num("height"));
                            match (w, h) {
                                (Some(w), Some(h)) if w > 0.0 && h > 0.0 => {
                                    owned_bbox = json!({"x": 0.0, "y": 0.0, "w": w, "h": h});
                                }
                                _ => {
                                    owned_bbox = json!({
                                        "x": 0.0, "y": 0.0,
                                        "w": state.width as f64, "h": state.height as f64,
                                    });
                                }
                            }
                            &owned_bbox
                        } else if selection.shape.get("subpaths").is_some()
                            || selection.shape.get("d").is_some()
                        {
                            let geometry: Option<Value> =
                                if let Some(subpaths) = selection.shape.get("subpaths") {
                                    Some(json!({
                                        "subpaths": subpaths,
                                        "fill_rule": selection.shape.get("fill_rule")
                                            .cloned()
                                            .unwrap_or_else(|| json!("evenodd")),
                                    }))
                                } else {
                                    selection
                                        .shape
                                        .get("d")
                                        .and_then(Value::as_str)
                                        .and_then(|d| crate::tools::parse_svg_d(d).ok())
                                        .map(|subpaths| json!({"subpaths": subpaths}))
                                };
                            let parsed = geometry.and_then(|g| {
                                yanshi_render::object::parse_path_subpaths(&g).ok()
                            })?;
                            let (ax, ay, bx, by) =
                                yanshi_render::object::path_control_bbox(&parsed.subpaths)?;
                            owned_bbox = json!({"x": ax, "y": ay, "w": bx - ax, "h": by - ay});
                            &owned_bbox
                        } else {
                            let points = selection.shape.get("points")?.as_array()?;
                            let (mut ax, mut ay) = (f64::INFINITY, f64::INFINITY);
                            let (mut bx, mut by) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
                            for point in points {
                                let pair = point.as_array()?;
                                let x = pair.first()?.as_f64()?;
                                let y = pair.get(1)?.as_f64()?;
                                ax = ax.min(x);
                                ay = ay.min(y);
                                bx = bx.max(x);
                                by = by.max(y);
                            }
                            if !ax.is_finite() || !bx.is_finite() {
                                return None;
                            }
                            owned_bbox = json!({"x": ax, "y": ay, "w": bx - ax, "h": by - ay});
                            &owned_bbox
                        }
                    }
                };
                let parsed = bbox
                    .as_array()
                    .and_then(|values| {
                        Some(yanshi_core::Bbox::new(
                            values.first()?.as_f64()?,
                            values.get(1)?.as_f64()?,
                            values.get(2)?.as_f64()?,
                            values.get(3)?.as_f64()?,
                        ))
                    })
                    .or_else(|| yanshi_core::Bbox::from_value(bbox));
                let number = |key: &str| bbox.get(key).and_then(Value::as_f64).unwrap_or(0.0);
                let bbox_value = match parsed {
                    Some(value) => value,
                    None => {
                        yanshi_core::Bbox::new(number("x"), number("y"), number("w"), number("h"))
                    }
                };
                Some((selection_id.clone(), bbox_value))
            })
            .collect();
        let wanted = matches!(id.as_str(), "1" | "true" | "latest" | "all");
        // ②(b)："combined" 不找名字叫 combined 的选区，直接用组合集。
        let picked = if combined_set.is_some() && id.as_str() == "combined" {
            // 占位：组合路径不需要单个选区；alive 非空已由 want_combined 保证。
            alive.last().cloned()
        } else if wanted {
            alive.last().cloned()
        } else {
            alive.iter().find(|(name, _)| name == &id).cloned()
        };
        let Some((name, bbox)) = picked else {
            return Err(crate::tools::err_detail!(ReferenceNotFound, format!("找不到可裁剪的选区 {id} ⇒ 现有：{}（也可用 \"latest\" 取最新那个 ✓）", if alive.is_empty() { "（一个都没有 ✓）".to_string() } else { alive .iter() .map(|(name, _)| name.clone()) .collect::<Vec<_>>() .join(", ") } )));
        };
        let clip = yanshi_core::Bbox::new(x0 as f64, y0 as f64, width as f64, height as f64);
        // 只读 shape 会静默丢弃二者（mode 对单个选区裁剪无意义，故不处理）。
        // ②(b)：组合路径时跳过单选区网格构建（逐像素走 SelectionSet）。
        // Q2：选区带 paint_mask 增量（patches 非空）时，用 CompiledMask 求值
        // （「几何底座 + patch 链」语义；SelectionShape 不读 patches）。
        // CompiledMask 已内含 invert/feather，故跳过后面的二次处理。
        // Q4 快路径：缓存命中时直接采样（已含全部语义），跳过慢速光栅化。
        let coverage = if let Some(mask) = fast_mask {
            let gw = width.max(1) as u32;
            let gh = height.max(1) as u32;
            let mut data = vec![0.0f32; (gw * gh) as usize];
            for (i, v) in data.iter_mut().enumerate() {
                let px = x0 + (i % gw as usize) as i32;
                let py = y0 + (i / gw as usize) as i32;
                let cx = px - mask.x0;
                let cy = py - mask.y0;
                *v = if cx >= 0 && cy >= 0 && (cx as u32) < mask.width && (cy as u32) < mask.height
                {
                    mask.data[cy as usize * mask.width as usize + cx as usize]
                } else {
                    0.0
                };
            }
            Some(yanshi_render::geometry::Coverage {
                bbox: clip,
                width: gw,
                height: gh,
                data,
            })
        } else if combined_set.is_none() {
            let sel = state.selections.get(&name);
            let (coverage, skip_post) = if let Some(sel) = sel.filter(|s| !s.patches.is_empty()) {
                let load_blob = |h: &str| {
                    h.parse::<yanshi_core::BlobHash>()
                        .ok()
                        .and_then(|hash| ctx.workspace.store().get(&hash).ok())
                };
                let compiled = yanshi_render::selection::CompiledMask::build(
                    sel,
                    state.width as i32,
                    state.height as i32,
                    &load_blob,
                );
                let gw = width.max(1) as u32;
                let gh = height.max(1) as u32;
                let mut data = vec![0.0f32; (gw * gh) as usize];
                for (i, v) in data.iter_mut().enumerate() {
                    let px = x0 + (i % gw as usize) as i32;
                    let py = y0 + (i / gw as usize) as i32;
                    *v = compiled.sample(px, py);
                }
                (
                    yanshi_render::geometry::Coverage {
                        bbox: clip,
                        width: gw,
                        height: gh,
                        data,
                    },
                    true,
                )
            } else {
                let shape = sel.map(|s| s.shape.clone()).unwrap_or(Value::Null);
                let shape_kind = shape.get("kind").and_then(Value::as_str).unwrap_or("rect");
                let shape_points: Vec<(f64, f64)> = shape
                    .get("points")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| {
                                let pair = item.as_array()?;
                                Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let coverage = match shape_kind {
                    "polygon" if shape_points.len() >= 3 => {
                        yanshi_render::geometry::polygon_coverage_clipped(&shape_points, 4, &clip)
                    }
                    "ellipse" => yanshi_render::geometry::ellipse_coverage_clipped(bbox, 4, &clip),
                    "bitmap" => {
                        // 位图选区（`smart_select`）：先确保 blob 已解码注册，再逐像素查表。
                        // 未注册成功时覆盖率全 0（宁可不落笔，不可错落笔）。
                        let gw = width.max(1) as u32;
                        let gh = height.max(1) as u32;
                        let mut data = vec![0.0f32; (gw * gh) as usize];
                        if let Some(sel) = sel {
                            let report = yanshi_render::selection::ensure_bitmap_masks_registered(
                                &[&sel.shape],
                                &|h| {
                                    h.parse::<yanshi_core::BlobHash>()
                                        .ok()
                                        .and_then(|hash| ctx.workspace.store().get(&hash).ok())
                                },
                            );
                            if let Some(blob) = report.failed.first() {
                                return Err(crate::tools::err_detail!(InvalidArgument, format!("位图选区的蒙版 blob 解不开：{blob} ⇒ 支持 **8 位灰度 PNG**、**RGBA PNG（取 alpha）**、**raw RGBA（w×h×4，取 alpha）**、**raw L8（w×h）**；raw 形态必须在 shape 里给 `width`/`height` ✓ —— 以前这里**静默**当成「什么都没选」⇒ `ok:true` 而一个像素不落 ✗" )));
                            }
                            let shape =
                                yanshi_render::selection::SelectionShape::from_selection(sel);
                            for (i, v) in data.iter_mut().enumerate() {
                                let px = x0 as f64 + (i % gw as usize) as f64;
                                let py = y0 as f64 + (i / gw as usize) as f64;
                                *v = shape.coverage(px, py);
                            }
                        }
                        yanshi_render::geometry::Coverage {
                            bbox: clip,
                            width: gw,
                            height: gh,
                            data,
                        }
                    }
                    "path" => {
                        // **先拿到 `subpaths`（已有或从 `d` 解析），再交给与 `draw_shape`
                        let geometry: Option<Value> = if let Some(subpaths) = shape.get("subpaths")
                        {
                            Some(json!({
                                "subpaths": subpaths,
                                "fill_rule": shape.get("fill_rule")
                                    .cloned()
                                    .unwrap_or_else(|| json!("evenodd")),
                            }))
                        } else {
                            shape
                                .get("d")
                                .and_then(Value::as_str)
                                .and_then(|d| crate::tools::parse_svg_d(d).ok())
                                .map(|subpaths| json!({"subpaths": subpaths}))
                        };
                        let fallback =
                            || yanshi_render::geometry::rect_coverage_clipped(bbox, &clip);
                        match geometry
                            .and_then(|g| yanshi_render::object::parse_path_subpaths(&g).ok())
                        {
                            Some(parsed) => yanshi_render::geometry::path_coverage_clipped(
                                &parsed.subpaths,
                                4,
                                &clip,
                                parsed.fill_rule,
                            ),
                            None => fallback(),
                        }
                    }
                    _ => yanshi_render::geometry::rect_coverage_clipped(bbox, &clip),
                };
                (coverage, false)
            };
            // ★ 应用之前被静默丢弃的 invert/feather（与蒙版路径 render.rs apply_layer_mask 一致：
            // 反选逐像素取反；羽化对方框模糊，半径取 feather/2）。
            // Q2：CompiledMask 路径（skip_post）已内含二者，跳过。
            let mut coverage = coverage;
            if !skip_post {
                if let Some(sel) = sel {
                    if sel.invert {
                        for v in coverage.data.iter_mut() {
                            *v = 1.0 - *v;
                        }
                    }
                    if sel.feather > 0.0 {
                        let radius = (sel.feather / 2.0).round().max(1.0) as u32;
                        box_blur_coverage(&mut coverage, radius);
                    }
                }
            }
            Some(coverage)
        } else {
            None
        };
        let invert_selection = state
            .selections
            .get(&name)
            .map(|s| s.invert)
            .unwrap_or(false);
        let mut dropped = 0usize;
        for index in (0..rgba.len()).step_by(4) {
            let pixel = index / 4;
            let step = width.max(1);
            let document_x = f64::from(x0) + (pixel % step) as f64;
            let document_y = f64::from(y0) + (pixel / step) as f64;
            // ②(b)：组合选区时逐像素查 SelectionSet（各形状自带 mode/invert/feather）；
            // 否则走原有的单选区 Coverage 网格采样。
            let inside = if let Some(set) = combined_set.as_ref() {
                f64::from(set.coverage(document_x, document_y)).clamp(0.0, 1.0)
            } else if let Some(coverage) = coverage.as_ref() {
                let column = (document_x - coverage.bbox.x).floor();
                let row = (document_y - coverage.bbox.y).floor();
                let inside_bounds = column >= 0.0
                    && row >= 0.0
                    && column < coverage.width as f64
                    && row < coverage.height as f64;
                if inside_bounds {
                    f64::from(
                        coverage.data[row as usize * coverage.width as usize + column as usize]
                            .clamp(0.0, 1.0),
                    )
                } else {
                    if invert_selection {
                        1.0
                    } else {
                        0.0
                    }
                }
            } else {
                1.0
            };
            if inside <= 0.0 {
                //   被裁掉的透明像素本来就没画，数进来会让 `painted_pixels_clipped = painted - dropped`
                if rgba[index] != 0
                    || rgba[index + 1] != 0
                    || rgba[index + 2] != 0
                    || rgba[index + 3] != 0
                {
                    dropped += 1;
                }
                rgba[index] = 0;
                rgba[index + 1] = 0;
                rgba[index + 2] = 0;
                rgba[index + 3] = 0;
            } else if inside < 1.0 {
                rgba[index + 3] = (f64::from(rgba[index + 3]) * inside)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
        eprintln!("  选区 {name} 裁剪：清掉 {dropped} 个选区外像素 ✓");
        clipped_away += dropped;
        let kept = painted.saturating_sub(dropped) as f64;
        let total = painted.max(1) as f64;
        clip_coverage = Some(kept / total);
    }
    let (mut rgba, mut x0, mut y0, mut width, mut height) = (rgba, x0, y0, width, height);
    if seg_symmetry != yanshi_render::Symmetry::None {
        let (doc_w, doc_h) = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| {
                (
                    document.state().width as i64,
                    document.state().height as i64,
                )
            })
            .unwrap_or((0, 0));
        if doc_w > 0 && doc_h > 0 {
            let (x0i, y0i) = (x0 as i64, y0 as i64);
            let (wi, hi) = (width as i64, height as i64);
            let (mirror_x0, mirror_y0) = match seg_symmetry {
                yanshi_render::Symmetry::Vertical => (doc_w - (x0i + wi), y0i),
                yanshi_render::Symmetry::Horizontal => (x0i, doc_h - (y0i + hi)),
                yanshi_render::Symmetry::None => (x0i, y0i),
            };
            let nx0 = x0i.min(mirror_x0);
            let ny0 = y0i.min(mirror_y0);
            let nx1 = (x0i + wi).max(mirror_x0 + wi);
            let ny1 = (y0i + hi).max(mirror_y0 + hi);
            let nw = usize::try_from((nx1 - nx0).max(0)).unwrap_or(0);
            let nh = usize::try_from((ny1 - ny0).max(0)).unwrap_or(0);
            if nw > 0 && nh > 0 {
                let mut merged = vec![0u8; nw * nh * 4];
                let mut paste =
                    |src: &[u8], sw: usize, sh: usize, at_x: i64, at_y: i64, flip: bool| {
                        for row in 0..sh {
                            for col in 0..sw {
                                let src_col = if flip { sw - 1 - col } else { col };
                                let si = (row * sw + src_col) * 4;
                                if si + 3 >= src.len() {
                                    continue;
                                }
                                let a = src[si + 3];
                                if a == 0 {
                                    continue;
                                }
                                let dx = at_x - nx0 + col as i64;
                                let dy = at_y - ny0 + row as i64;
                                if dx < 0 || dy < 0 || dx >= nw as i64 || dy >= nh as i64 {
                                    continue;
                                }
                                let di = (dy as usize * nw + dx as usize) * 4;
                                if a >= merged[di + 3] {
                                    merged[di..di + 4].copy_from_slice(&src[si..si + 4]);
                                }
                            }
                        }
                    };
                let vertical = seg_symmetry == yanshi_render::Symmetry::Vertical;
                paste(&rgba, width, height, x0i, y0i, false);
                paste(&rgba, width, height, mirror_x0, mirror_y0, vertical);
                rgba = merged;
                x0 = i32::try_from(nx0).unwrap_or(0);
                y0 = i32::try_from(ny0).unwrap_or(0);
                width = nw;
                height = nh;
            }
        }
    }
    let composite = ctx.workspace.store().put(&rgba)?;
    ctx.time(Phase::Raster, composite_started);
    let mut import_args = json!({
        "source": {
            "kind": "brush",
            "brush": name,
            // **`brush_params` 也要进 `source`**（X-14）：落笔时合并后的 dab 密度等覆盖
            "brush_params": seg_brush_params.cloned().unwrap_or(Value::Null),
            "points": seg_points_source,
            "times": seg_times_source,
            "size": size_source,
            "color": color_source,
            "color_to": color_to_source,
            // **显式 `color_space` 也要进 `source`**（C1）：否则 `update_stroke` / 重放时
            // 丢掉空间、笔变色；没传记 `null`，与其它来源字段同例。
            "color_space": args.get("color_space").cloned().unwrap_or(Value::Null),
            // **混色模式也要进 `source`**（P-2）：`pigment` / `linear` 的笔，重放用缺省
            "color_mixing": args.get("color_mixing").cloned().unwrap_or(Value::Null),
            "smooth": smooth_source,
            "opacity": opacity_source,
            "hardness": hardness_source,
            //（`render/src/brush.rs:4` 明说"同一份历史在任何平台重放出相同笔迹"），
            // 而它从**对象 `data`** 读 `seed`（`brush.rs:206/229`），**缺省 0**（`:199`）。
            // **不写会依赖默认值**：一旦默认值变了，同一份历史就重放不出同样的像素 ——
            // 这里的默认值与引擎保持一致（0），调用方给了就用调用方的。
            "seed": args.get("seed").and_then(serde_json::Value::as_u64).unwrap_or(0),
            "symmetry": symmetry_name,
            "sensors": sensors_source,
        },
        "layer_id": layer_id,
        "object_id": if seg_force_fresh_object {
            None
        } else {
            optional_str(args, "object_id")
        },
        "bitmap": {
            "blob_hash": composite.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": x0, "y": y0, "w": width, "h": height},
    });
    // **擦除标记**（Y26-001 路线 B）：纯橡皮段的系数缓冲必须带 `blend: "erase"`，
    // 否则 fold 侧按 source-over 合成，黑底系数会被当成黑墨贴回去。
    // `write_import_image` 按 `medium`／`source` 的同例把它写进对象数据。
    if is_erase {
        import_args["blend"] = json!("erase");
    }
    let value = write_import_image(ctx, &import_args)?;

    let (ink_footprint_pixels, ink_mass) =
        rgba.chunks_exact(4)
            .fold((0usize, 0u64), |(footprint, mass), px| {
                if px[3] != 0 {
                    (footprint + 1, mass + u64::from(px[3]))
                } else {
                    (footprint, mass)
                }
            });
    Ok(BrushSegmentPainted {
        value,
        brush: name,
        steps,
        painted,
        dropped: clipped_away,
        clip_coverage,
        ink_footprint_pixels,
        ink_mass,
        max_delta,
        delta_distribution,
        fed_base,
        short_stroke_hint,
        region_x: x0,
        region_y: y0,
        region_w: width,
        region_h: height,
    })
}

/// **一段落笔 + 提交的产物** ✓（`write_brush_stroke` 的回执尾段据此组装；拆分时按段聚合）。
struct BrushSegmentPainted {
    /// `write_import_image` 的回执（含该段提交的 `atom_id`／`seq`／`dirty_bbox`／`preview`）。
    value: Value,
    /// 笔刷名（`paint_brush` 回的解析后资产名）。
    brush: String,
    /// 引擎步数。
    steps: usize,
    /// 裁剪前铺开面积。
    painted: usize,
    /// 选区裁掉的落墨像素数（该段）。
    dropped: usize,
    /// 选区内覆盖率（该段；未裁剪时 `None`）。
    clip_coverage: Option<f64>,
    /// 足迹像素数（裁剪后缓冲的 alpha 非零数）。
    ink_footprint_pixels: usize,
    /// 墨量（`Σalpha`）。
    ink_mass: u64,
    /// 最大通道改变量。
    max_delta: u8,
    /// 差值分布。
    delta_distribution: DeltaDistribution,
    /// 是否吃了底图。
    fed_base: bool,
    /// 短笔触兜底提示（反馈期 1：路径撑不满 dab 间距时延长落一枚 dab 的诊断事实；无兜底时 `None`）。
    short_stroke_hint: Option<String>,
    /// 该段提交区域（文档坐标）。
    region_x: i32,
    region_y: i32,
    region_w: usize,
    region_h: usize,
}

/// **拆分决策** ✓（反馈期 4）：返回 `Some` 当且仅当同时满足——
/// * 探针笔刷（`size` + `brush_params` 覆盖后）按 `check_smudge_budget` 本会 Err；
/// * 可达 `drag + size/2 + 2 ≤ MAX_EFFECT_PADDING`（期 2 新上限，当前值 512，
///   这里直接读渲染常量、不另写一个数 ⇒ 期 2 改上限时此处自动跟上）；
/// * 拆分计划成立，且每段重算成本 ≤ 预算（否则不拆）。
///
/// 其余一切情形返回 `None` ⇒ 主函数走原单笔路，行为一位不动：
/// 探针取不到笔刷／覆盖失败时也返回 `None`（原路会报出真正的错，不在这里改写错因）；
/// 可达超限时同样 `None` ⇒ 原路的预算 Err 就是任务说的“可达超限仍走原 Err”。
struct SmudgeSplitDecision {
    /// 沿用的调用方 `group_id`，或服务端生成的 `split_<ulid>`。
    group_id: String,
    /// 按弧长均分的段点列（相邻段共享接点）。
    segments: Vec<Vec<(f64, f64, f64)>>,
    /// 与段点列对齐的段时间（长度不对齐时为空 ⇒ 距离步进老行为）。
    segment_dtimes: Vec<Vec<f64>>,
    /// 每段预测成本（毫秒，皆 ≤ 预算）。
    segment_costs_ms: Vec<f64>,
    /// 每段弧长（px）。
    segment_path_lengths_px: Vec<f64>,
    /// 可达量（px，≤ 期 2 上限）。
    reach_px: f64,
}

fn decide_smudge_split(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    points: &[(f64, f64, f64)],
    dtimes: &[f64],
    merged_brush_params: &Option<Value>,
    sensors: BrushSensors,
    size: Option<f64>,
) -> Option<SmudgeSplitDecision> {
    let brush_name = require_str(args, "brush").ok()?;
    // 载笔刷 → 传感器 → `size` 改半径 → `brush_params` 最后覆盖（它优先）。
    // 颜色／不透明度／硬度不影响预算输入，不探。
    let (_, mut brush) = load_brush(ctx.workspace, &brush_name).ok()?;
    brush.viewzoom = sensors.viewzoom;
    brush.barrel_rotation = sensors.barrel_rotation_deg;
    if let Some(diameter) = size {
        if diameter <= 0.0 {
            return None;
        }
        brush.set(
            hokusai::BrushSetting::Radius,
            hokusai::SettingValue::constant(libm::log(diameter / 2.0) as f32),
        );
    }
    if let Some(params) = merged_brush_params {
        apply_brush_params(&mut brush, params).ok()?;
    }
    check_smudge_budget(&brush, points, size).err()?;
    let radius_px = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
    let reach_px = smudge_reach_px(&brush)?;
    if reach_px > yanshi_render::MAX_EFFECT_PADDING as f64 {
        return None;
    }
    let path_len = brush_points_path_len_px(points);
    let plan = smudge_split_plan(path_len, radius_px)?;
    let segments = split_points_by_arclength(points, plan.segments);
    if segments.len() != plan.segments {
        return None;
    }
    let mut segment_costs_ms = Vec::with_capacity(segments.len());
    let mut segment_path_lengths_px = Vec::with_capacity(segments.len());
    for seg in &segments {
        let seg_len = brush_points_path_len_px(seg);
        let seg_cost = smudge_stroke_cost_ms(seg_len, radius_px);
        if seg_cost > SMUDGE_BUDGET_MS {
            return None;
        }
        segment_path_lengths_px.push(seg_len);
        segment_costs_ms.push(seg_cost);
    }
    let segment_dtimes = split_dtimes_by_arclength(points, dtimes, plan.segments)
        .unwrap_or_else(|| vec![Vec::new(); plan.segments]);
    let group_id = optional_str(args, "group_id")
        .unwrap_or_else(|| format!("split_{}", yanshi_core::Ulid::new().encode()));
    Some(SmudgeSplitDecision {
        group_id,
        segments,
        segment_dtimes,
        segment_costs_ms,
        segment_path_lengths_px,
        reach_px,
    })
}

pub(super) fn write_brush_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    // **裁剪累计量现由 `paint_and_commit_brush_segment` 按段返回、分支处聚合** ✓
    // Validate output options before rasterization or committing a stroke.
    let anchor_mode = optional_str(args, "anchor_mode").unwrap_or_else(|| "data".to_owned());
    if anchor_mode != "data" {
        return Err(crate::tools::err_detail!(InvalidArgument, format!("anchor_mode 只支持 data（缺省）—— {anchor_mode} 还没实现：dual（两张图：干净 ＋ 带 Overlay）需要额外的缩略图合成通道，已记录在需求文档 P1 #12" )));
    }
    // **笔迹标签**：`brush_stroke` 最终走 `write_import_image` 的 `ctx.commit` ⇒ 那里会取走它 ✓。
    ctx.pending_label = optional_str(args, "label");
    ctx.pending_group_id = optional_str(args, "group_id");
    // ★ **`wait_for_render` 参数 ✗**：**∴ 缺省不给 ⇒ 保持 true（现有行为 ✓）**
    if let Some(wait) = args.get("wait_for_render").and_then(Value::as_bool) {
        ctx.set_wait_for_render(wait);
    }

    if !optional_bool(args, "preview").unwrap_or(true) {
        ctx.preview = false;
    }

    require_str(args, "layer_id").map_err(|error| missing_layer_id_with_layers(ctx, error))?;
    let brush_name = require_str(args, "brush")?;
    let points = parse_brush_points(args)?;
    let points = expand_degenerate_points(points, args.get("size").and_then(Value::as_f64));
    let dtimes = parse_brush_point_times(args)?;
    let sensors = match args.get("sensors") {
        Some(value) if !value.is_null() => brush_sensors_from_value(value)?,
        _ => BrushSensors::default(),
    };
    let points = apply_brush_style(points, args)?;
    // **曲线尺吸附**（二期 `path_guide`）：只拉落点坐标 (x, y)，压感逐位不动；
    // 来源（含下方 `points_source` 的回放记录），与 style 变换同例。
    let points: Vec<(f64, f64, f64)> = if args.get("path_guide").is_some() {
        let coords: Vec<(f64, f64)> = points.iter().map(|p| (p.0, p.1)).collect();
        let snapped = apply_path_guide_xy(ctx, args, coords)?;
        points
            .into_iter()
            .zip(snapped)
            .map(|((_, _, pressure), (x, y))| (x, y, pressure))
            .collect()
    } else {
        points
    };
    //     ＋ **∴ 而** `yanshi-render::brush` 是**渲染那条路**用的** ✓
    let symmetry = parse_symmetry_arg(args)?;
    let points_source = json!(points
        .iter()
        .map(|(x, y, pressure)| json!([x, y, pressure]))
        .collect::<Vec<_>>());
    let times_source = args
        .get("points")
        .and_then(Value::as_array)
        .map(|items| {
            Value::Array(
                items
                    .iter()
                    .map(|item| {
                        item.as_array()
                            .and_then(|pair| pair.get(3))
                            .cloned()
                            .unwrap_or(Value::Null)
                    })
                    .collect(),
            )
        })
        .unwrap_or(Value::Null);
    let color_source = args.get("color").cloned().unwrap_or(Value::Null);
    let color_to_source = args.get("color_to").cloned().unwrap_or(Value::Null);
    if let Some(raw) = args.get("opacity").and_then(Value::as_f64) {
        if !(0.0..=1.0).contains(&raw) {
            return Err(crate::tools::err_detail!(InvalidArgument, format!("opacity 必须在 0..1（给了 {raw}）⇒ 越界不再静默夹紧；0 = 全透明，1 = 全不透明" )));
        }
    }
    //
    let (doc_width, doc_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| {
            (
                document.state().width as i32,
                document.state().height as i32,
            )
        })
        .unwrap_or((0, 0));
    let (x0, y0, x1, y1, _, _) =
        brush_stroke_region(&points, args.get("size").and_then(Value::as_f64));
    let entirely_outside = x1 <= 0 || y1 <= 0 || x0 >= doc_width || y0 >= doc_height;
    let clipped = x0 < 0 || y0 < 0 || x1 > doc_width || y1 > doc_height;
    if entirely_outside {
        return Err(crate::tools::err_detail!(InvalidArgument, format!("整条笔迹都在画布**外面** ⇒ 一枚 dab 都不会落上 ✓。画布是 {doc_width}×{doc_height} （原点在**左上角** ✓，坐标就是**文档像素** ✓），而这条笔迹的范围是 x {x0}..{x1}、y {y0}..{y1}（含笔尖半径）⇒ 把坐标挪进画布内即可 ✓ —— 这不是笔刷的问题 ✗，**别去换笔刷** ✓" )));
    }
    let points = if optional_bool(args, "smooth").unwrap_or(false) {
        smooth_stroke_points(&points)
    } else {
        points
    };
    //   需求文档附录二：非对称起收笔包络 —— 起笔 12%（快升）、行笔 60%（平稳）、收笔 28%（长尾）。
    //   **爆炸半径怎么控住**（本轮的设计决定，写清楚免得后人踩）：
    //     * **调用方显式给了每个点的压力** => `humanize` **什么都不做**（一个像素都不改）
    //       => 既有的像素级判据不受影响；
    //     * **没给压力（缺省 0.5）** => 才套包络 —— 这就是「默认就好用」：AI 通常只给坐标。
    //   **包络施加在**平滑之后**的点上**：Catmull-Rom 已经把压力插值平滑过，再套包络才不会出折角。
    let points = match args.get("dwell").and_then(Value::as_f64) {
        Some(strength) => apply_curvature_dwell(&points, strength),
        None => points,
    };
    //   给了才叠**带限**的 1D value noise（手腕 λ≈90px ＋ 震颤 λ≈28px，沿局部法向）——
    //   与仓库既有的**白噪声**抖动（`apply_brush_style` 的 `scatter_next`）不同：
    //   白噪声相邻点独立（像砂纸），带限噪声相邻点相关（像手）。
    let points = match args.get("tremor").and_then(Value::as_f64) {
        Some(amount) => {
            let seed = args.get("tremor_seed").and_then(Value::as_u64).unwrap_or(0);
            apply_tremor(&points, amount, seed)
        }
        None => points,
    };
    let mut points = points;
    //
    // **现在**：
    let pressure_curve = optional_str(args, "pressure_curve").unwrap_or_else(|| "flat".to_owned());
    //   **正确语义**：
    let envelope_wanted = if !all_points_have_pressure(args) {
        true
    } else {
        matches!(pressure_curve.as_str(), "auto") && points_are_flat(&points)
    };
    // **B4：包络没补上时要出声**（只回显，不改行为、不改缺省）——**必须在套包络之前算**：
    //   `apply_humanize_envelope` 就地改压力，算晚了就看不出原来是起伏还是恒定。
    //   只在显式传了才信号（缺省调用不刷警告）：
    //     （起伏压力 / 恒定压力 + `flat` 缺省）；`humanize:false` 是显式关包络，不出声。
    let envelope_warning: Option<String> = {
        let auto_explicit = args.get("pressure_curve").and_then(Value::as_str) == Some("auto");
        let humanize_explicit = optional_bool(args, "humanize") == Some(true);
        let has_pressure = all_points_have_pressure(args);
        let flat = points_are_flat(&points);
        let envelope_applied = optional_bool(args, "humanize").unwrap_or(true) && envelope_wanted;
        if auto_explicit && has_pressure && !flat {
            Some(if humanize_explicit {
                "`pressure_curve:auto` 不生效：点里压力已有起伏，包络只在恒定压力时补；`humanize:true` 也因此不生效".to_owned()
            } else {
                "`pressure_curve:auto` 不生效：点里压力已有起伏，包络只在恒定压力时补".to_owned()
            })
        } else if humanize_explicit && has_pressure && !envelope_applied {
            Some(if flat {
                "`humanize:true` 不生效：点里压力恒定但 `pressure_curve` 不是 `auto`（缺省 `flat`），包络只在恒定压力 + `auto` 时补".to_owned()
            } else {
                "`humanize:true` 不生效：点里压力已有起伏，包络只在恒定压力 + `pressure_curve:auto` 时补".to_owned()
            })
        } else {
            None
        }
    };
    if optional_bool(args, "humanize").unwrap_or(true) && envelope_wanted {
        apply_humanize_envelope(&mut points);
    }
    //   `glaze: true` => 3 遍（可调 `glaze_passes`）**微偏移薄涂**：几何由
    //   `apply_glaze_passes` **交错展开**（p1(A),p2(B),p3(C),p4(A)…）—— 先整遍 A 再整遍 B 会在
    //   `rgb`（**缺省**）=> 与仓库既有的 `lerp_srgb` 完全同口径 => **逐字节不变**；
    //   `pigment` => 光谱 K/S 混色（黄+蓝=绿，而不是灰）。
    let color_mixing = match optional_str(args, "color_mixing") {
        Some(name) => yanshi_render::color::ColorMixing::parse(&name).ok_or_else(|| {
            crate::tools::err_detail!(InvalidArgument, format!("未知 color_mixing {name} ⇒ 可用：rgb（缺省）/ linear（物理正确混色）/ pigment（光谱颜料）" ))
        })?,
        None => yanshi_render::color::ColorMixing::Rgb,
    };
    let (points, glaze_passes) = if optional_bool(args, "glaze").unwrap_or(false) {
        let passes = args
            .get("glaze_passes")
            .and_then(Value::as_u64)
            .unwrap_or(3)
            .clamp(1, 8) as usize;
        // "微偏移"：间距与笔尖尺寸成比例（缺省 size 24 => 间距约 4.3px）
        let size = args
            .get("size")
            .and_then(Value::as_f64)
            .unwrap_or(24.0)
            .max(1.0);
        (apply_glaze_passes(&points, passes, size * 0.18), passes)
    } else {
        (points, 1usize)
    };
    let glaze_opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .map(|value| value / glaze_passes as f64);
    // 意图参数（hand_tremor 等）展开成 brush_params 别名，与显式 brush_params 合并（显式优先）
    let merged_brush_params = merge_intent_brush_params(args)?;

    // 作用于 `color` 与 `color_to` 两处；非法值在这里就 `invalid_argument`（落笔前拒绝）。
    let color_space = parse_color_space_arg(args)?;
    //
    // 之后 `value["brush"]` 起的全部回执字段（`landed`／`anchors`／`warnings`／`delta_regime`
    //
    // * 每段一次 `paint_brush` + 一次 `write_import_image` 提交（段内喂底图读的是
    // * 各段同属一次 `brush_stroke` 调用 ⇒ 天然同一变更集（`commit` 的变更集复用）；
    //   组 id 每段提交前由 helper 重设（`take()` 只取走一次，不重设就只有首段带组）；
    //   等价物（回执 `undo_note` 明说整组撤销走 `revert_group`，不改 `collect_gestures` 语义）；
    // * 段 `source` 记该段的落笔后点列、`smooth: false`（点列已是平滑后结果，重放时
    //   不再二次平滑；`glaze`／`tremor`／`dwell` 本就不进 `source`，与单笔路同例）
    let (
        mut value,
        name,
        steps,
        painted,
        clipped_away,
        clip_coverage,
        ink_footprint_pixels,
        ink_mass,
        max_delta,
        delta_distribution,
        fed_base,
        x0,
        y0,
        width,
        height,
        short_stroke_hint,
    ) = if let Some(plan) = decide_smudge_split(
        ctx,
        args,
        &points,
        &dtimes,
        &merged_brush_params,
        sensors,
        args.get("size").and_then(Value::as_f64),
    ) {
        let mut seg_values: Vec<BrushSegmentPainted> = Vec::with_capacity(plan.segments.len());
        let mut committed = 0usize;
        let mut failed: Option<YanshiError> = None;
        for (index, seg_points) in plan.segments.iter().enumerate() {
            let seg_points_source = json!(seg_points
                .iter()
                .map(|(x, y, pressure)| json!([x, y, pressure]))
                .collect::<Vec<_>>());
            let seg = paint_and_commit_brush_segment(
                ctx,
                args,
                seg_points,
                &plan.segment_dtimes[index],
                &seg_points_source,
                &Value::Null,
                false,
                glaze_opacity,
                merged_brush_params.as_ref(),
                color_mixing,
                sensors,
                color_space,
                symmetry,
                Some(&plan.group_id),
                true,
            );
            match seg {
                Ok(seg) => {
                    committed += 1;
                    seg_values.push(seg);
                }
                Err(error) => {
                    failed = Some(error);
                    break;
                }
            }
        }
        if let Some(error) = failed {
            // 再以同组 `revert_group` 收回已提交段；回滚本身失败也不掩盖原错。
            ctx.pending_group_id = None;
            ctx.pending_label = None;
            let rolled_back = write_revert_group(ctx, &json!({"group_id": plan.group_id}))
                .ok()
                .and_then(|v| v["reverted_count"].as_u64())
                .unwrap_or(0);
            let message = format!("{error}");
            return Err(YanshiError::new(
                error.code,
                ErrorContext::detail(format!(
                    "涂抹拆分落笔第 {} 段失败（已提交 {committed} 段，已同组 revert {rolled_back} 段，不留半截笔画）⇒ 原错：{message}",
                    committed + 1
                )),
            ));
        }
        // 覆盖率按“总留存／总铺开”合并（与单笔路 `kept / total` 同口径）。
        let total_painted: usize = seg_values.iter().map(|s| s.painted).sum();
        let total_dropped: usize = seg_values.iter().map(|s| s.dropped).sum();
        let any_clipped = seg_values.iter().any(|s| s.clip_coverage.is_some());
        let merged_coverage = if any_clipped {
            Some(
                (total_painted.saturating_sub(total_dropped) as f64)
                    / (total_painted.max(1) as f64),
            )
        } else {
            None
        };
        let (ux0, uy0, ux1, uy1) = seg_values.iter().fold(
            (i32::MAX, i32::MAX, i32::MIN, i32::MIN),
            |(ax0, ay0, ax1, ay1), s| {
                (
                    ax0.min(s.region_x),
                    ay0.min(s.region_y),
                    ax1.max(s.region_x + s.region_w as i32),
                    ay1.max(s.region_y + s.region_h as i32),
                )
            },
        );
        // 脏区改写成各段区域并集（末段一家的脏区会漏掉前面段的区域）。
        let mut value = seg_values
            .last()
            .expect("拆分至少两段，末段必在")
            .value
            .clone();
        value["dirty_bbox"] = json!([ux0, uy0, ux1 - ux0, uy1 - uy0]);
        value["split"] = json!(true);
        value["split_segments"] = json!(plan.segments.len());
        value["split_group_id"] = json!(plan.group_id);
        value["segment_costs_ms"] = json!(plan.segment_costs_ms);
        value["segment_path_lengths_px"] = json!(plan.segment_path_lengths_px);
        value["segment_atom_ids"] = json!(seg_values
            .iter()
            .map(|s| s.value["atom_id"].clone())
            .collect::<Vec<_>>());
        value["reach_cap_px"] = json!(yanshi_render::MAX_EFFECT_PADDING);
        value["reach_px"] = json!(plan.reach_px);
        value["undo_note"] = json!(format!(
            "本次落笔已拆成 {} 段、同属一组 {}：整组撤销请调 revert_group（素 undo_last 只撤最后一段，不是整组撤销）",
            plan.segments.len(),
            plan.group_id
        ));
        let all = &seg_values;
        let steps = all.iter().map(|s| s.steps).sum();
        let painted = all.iter().map(|s| s.painted).sum();
        let ink_footprint_pixels = all.iter().map(|s| s.ink_footprint_pixels).sum();
        let ink_mass = all.iter().map(|s| s.ink_mass).sum();
        let max_delta = all.iter().map(|s| s.max_delta).max().unwrap_or(0);
        let delta_distribution = DeltaDistribution {
            median: all
                .iter()
                .map(|s| s.delta_distribution.median)
                .max()
                .unwrap_or(0),
            p90: all
                .iter()
                .map(|s| s.delta_distribution.p90)
                .max()
                .unwrap_or(0),
            p99: all
                .iter()
                .map(|s| s.delta_distribution.p99)
                .max()
                .unwrap_or(0),
            changed_pixels: all
                .iter()
                .map(|s| s.delta_distribution.changed_pixels)
                .sum(),
        };
        let fed_base = all.iter().any(|s| s.fed_base);
        let name = all.last().map(|s| s.brush.clone()).unwrap_or_default();
        (
            value,
            name,
            steps,
            painted,
            total_dropped,
            merged_coverage,
            ink_footprint_pixels,
            ink_mass,
            max_delta,
            delta_distribution,
            fed_base,
            ux0,
            uy0,
            (ux1 - ux0).max(0) as usize,
            (uy1 - uy0).max(0) as usize,
            all.iter().find_map(|s| s.short_stroke_hint.clone()),
        )
    } else {
        let seg = paint_and_commit_brush_segment(
            ctx,
            args,
            &points,
            &dtimes,
            &points_source,
            &times_source,
            optional_bool(args, "smooth").unwrap_or(false),
            glaze_opacity,
            merged_brush_params.as_ref(),
            color_mixing,
            sensors,
            color_space,
            symmetry,
            None,
            false,
        )?;
        (
            seg.value,
            seg.brush,
            seg.steps,
            seg.painted,
            seg.dropped,
            seg.clip_coverage,
            seg.ink_footprint_pixels,
            seg.ink_mass,
            seg.max_delta,
            seg.delta_distribution,
            seg.fed_base,
            seg.region_x,
            seg.region_y,
            seg.region_w,
            seg.region_h,
            seg.short_stroke_hint,
        )
    };
    value["brush"] = json!(name);
    value["steps"] = json!(steps);
    value["painted_pixels"] = json!(painted);
    value["painted_pixels_raw"] = json!(painted);
    value["painted_pixels_clipped"] = json!(painted.saturating_sub(clipped_away));
    //   恒等式 `0 ≤ ink_mass ≤ ink_footprint_pixels × 255`；现由
    //   `paint_and_commit_brush_segment` 在段内从**裁剪后**缓冲算出（拆分路为各段求和）⇒
    value["ink_footprint_pixels"] = json!(ink_footprint_pixels);
    value["ink_mass"] = json!(ink_mass);
    value["ink_pixels"] = json!(ink_footprint_pixels);
    if let Some(coverage) = clip_coverage {
        value["clip_coverage"] = json!(coverage);
    }
    value["max_channel_delta"] = json!(max_delta);
    //   单像素最大值会被边缘伪影主导（255 可能只来自个别像素），而 `delta_median`
    value["delta_median"] = json!(delta_distribution.median);
    value["delta_p90"] = json!(delta_distribution.p90);
    value["delta_p99"] = json!(delta_distribution.p99);
    value["changed_pixels"] = json!(delta_distribution.changed_pixels);
    let (landed_reason, landed) = landed_reason(
        painted.saturating_sub(clipped_away) as u64,
        ink_footprint_pixels as u64,
        u64::from(max_delta),
    );
    value["landed"] = json!(landed);
    value["landed_reason"] = json!(landed_reason);
    // **本次调用生效参数的回显** ✓（A5）：`wait_for_render`／`wait_budget_ms`／`preview`／
    //   `silent`／`doc_id` 读 `ctx`（本函数开头已把当次调用的 `wait_for_render`／`preview`
    value["applied"] = applied_echo(ctx, args);
    let background_from_state = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| {
            document
                .state()
                .background
                .get("r")
                .and_then(Value::as_u64)
                .is_some()
        })
        .unwrap_or(false);
    value["delta_regime"] = json!(if fed_base {
        "canvas_base"
    } else if background_from_state {
        "document_background_base"
    } else {
        "white_base"
    });
    if args.get("sensors").is_some_and(|v| !v.is_null()) {
        value["sensors_applied"] = json!({
            "xtilt": sensors.xtilt,
            "ytilt": sensors.ytilt,
            "twist_deg": sensors.barrel_rotation_deg,
            "viewzoom": sensors.viewzoom,
        });
    }
    // ★ **`render_backend`：这台机器走的是哪条渲染路** ✗**（第 108 轮 ✓）
    //
    //     **∴ 两地的 `render_backend` **都是 `cpu`**✗** ⇒ **∴ 所以**真实原因**仍未定**✗**
    //
    // **∴ 与 `medium_stroke` 的 `render_backend` **同一个函数**✗**（`backend_label` ✓）⇒ **∴ 两族一致 ✓**
    value["render_backend"] = json!(backend_label());
    value["region"] = json!({"x": x0, "y": y0, "w": width, "h": height});
    // **★ P1 #12 视觉锚点（data 模式）★**（第 254 轮）
    //   需求："AI 看缩略图要能精准接下一笔，不能盲猜坐标"。文档自己说缩略图那一半**已经有了**
    //   （框架在 `ctx.commit` 时附）=> 这里补的是**结构化锚点**那一半：
    //     * `last_stroke.start/end`：这一笔的首末控制点（**精确坐标**，不用从像素里估）；
    //     * `last_stroke.bbox`：这一笔的脏区（复用上面已经算好的 region）；
    //     * `grid`：坐标标尺（`grid_spacing` 可调，缺省 200 —— 与需求文档里的示例一致）；
    //     * `canvas`：画布尺寸（AI 好把锚点映射回缩略图）。
    //
    // 只有配了 `dabs_per_second` 的笔刷（或速度敏感项 `speed1_*`/`speed2_*` 非 0）才吃时间戳；
    if dtimes.iter().any(|seconds| *seconds > 0.0) {
        let time_sensitive = load_brush(ctx.workspace, &brush_name)
            .map(|(_, mut brush)| {
                if let Some(params) = merged_brush_params.as_ref() {
                    let _ = apply_brush_params(&mut brush, params);
                }
                brush.get(hokusai::BrushSetting::DabsPerSecond).base_value > 0.0
            })
            .unwrap_or(true);
        if !time_sensitive
            && !ctx
                .workspace
                .mark_time_warning_shown(&ctx.session, &brush_name)
        {
            value["warning"] = json!(
                "这支笔刷**不按时间出 dab** ✗：它的 `dabs_per_second` 是 0 ⇒ 它按**几何距离**出 dab，\
                 你给的时间戳**不会改变 dab 的密度**（笔迹的疏密不听时间）。\
                 **注意**：如果这支笔刷的 `speed1_*` 非零，时间仍会**通过速度映射**影响笔迹 \
                 （那是另一条通路 ✓，不是这条警告说的东西）。\
                 **想按时间出 dab** ⇒ 换一支 `dabs_per_second > 0` 的笔刷（`list_brushes` 可查），\
                 或用 `brush_params` 给这支设上（例如 `{\"dabs_per_second\": 200}` ✓）。"
            );
        }
    }
    // **★ 视觉锚点（P1 ⑫）★**：`data`（缺省）＝ 一张干净图 ＋ 结构化锚点；
    //   `dual`（两张图：干净 ＋ 带 Overlay）**本版未实现** => 明确报错，不静默当 data。
    {
        let spacing = args
            .get("grid_spacing")
            .and_then(Value::as_f64)
            .unwrap_or(200.0);
        let (canvas_w, canvas_h) = ctx
            .workspace
            .document_mut(&ctx.doc_id)
            .map(|document| (document.state().width, document.state().height))
            .unwrap_or((0, 0));
        value["anchors"] = json!({
            "mode": "data",
            "last_stroke": {
                "start": points.first().map(|(x, y, _)| json!([x, y])).unwrap_or(Value::Null),
                "end": points.last().map(|(x, y, _)| json!([x, y])).unwrap_or(Value::Null),
                "bbox": [x0, y0, width, height],
            },
            "grid": {"spacing": spacing, "origin": [0, 0]},
            "canvas": {"width": canvas_w, "height": canvas_h},
            "note": "锚点是**画布坐标**；缩略图与画布等比缩放，按 canvas 尺寸换算即可",
        });
    }
    value["fed_base"] = json!(fed_base);
    value["clipped"] = json!(clipped);
    if clipped {
        value["warnings"] = json!([format!(
            "笔迹有一部分在画布外 ⇒ 已被裁掉 ✓（画布 {doc_width}×{doc_height}，笔迹范围 \
             x {x0}..{x1}、y {y0}..{y1}）—— 画布外的墨不会落上，这不是坐标偏移 ✗"
        )]);
    }
    // **B4：传了却不生效的参数进 `warnings`**（与上面"部分越界"那条同一形态：已有就 push，没有就建）。
    let mut b4_notes: Vec<String> = Vec::new();
    if let Some(note) = envelope_warning {
        b4_notes.push(note);
    }
    if args.get("color_to").is_some_and(color_has_alpha) {
        b4_notes.push(
            "`color_to.a` 目前被忽略：渐变只用单一 opacity，透明度请用 `opacity` 参数".to_owned(),
        );
    }
    if !b4_notes.is_empty() {
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.extend(b4_notes.into_iter().map(|note| json!(note))),
            _ => value["warnings"] = json!(b4_notes),
        }
    }
    // **反馈期 1（3.6a）：短笔触兜底提示** —— 路径撑不满 dab 间距时不再拒绝，
    // 而是延长落一枚 dab；诊断事实（原长／间距／size）降为 `warnings` 里的一条提示，
    // 与“部分越界”／B4 同形态（已有就 push，没有就建）。
    // 旧拒绝文案仍留在 `paint_brush` 的 0 墨分支里，那是其它真 0 墨情形（透明／涂抹／不可见色）
    // 的最后防线，不是本兜底的残留。
    if let Some(hint) = short_stroke_hint {
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(hint)),
            _ => value["warnings"] = json!([hint]),
        }
    }
    if value["ink_footprint_pixels"].as_u64().unwrap_or(0) > 0 && max_delta == 0 {
        let note = format!(
            "这一笔**落了 {} 个像素的墨，但画面一个像素都没变**（`max_channel_delta = 0`，基准见 `delta_regime`）\
             ⇒ 常见原因：① **太细**（`size` 小于一像素覆盖）② **太透明**（`opacity`／笔刷自带 opacity 太低）\
             ③ **颜色与背景几乎相同**（`color` 与文档背景差得太少）\
             **判据：`ink_footprint_pixels > 0` 只说明「墨落在足迹上」；`max_channel_delta = 0` 才说明「看不见」** ✓",
            value["ink_footprint_pixels"]
        );
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(note)),
            _ => value["warnings"] = json!([note]),
        }
    }
    for (key, source) in [("color", &color_source), ("color_to", &color_to_source)] {
        if let Some(alpha) = hex_alpha_dropped(source) {
            let note = format!(
                "`{key}` 用的 `#RRGGBBAA` 带半透明 alpha（{alpha}/255）⇒ 画笔颜色只取 RGB，\
                 这个 alpha **被忽略**（画面不会变透明）；透明度请用 `opacity` 参数"
            );
            match value.get_mut("warnings") {
                Some(Value::Array(items)) => items.push(json!(note)),
                _ => value["warnings"] = json!([note]),
            }
        }
    }
    // **报告 5/6 第 6 项：显式 linear 下渐变两端混写 warning**（只加回执字段，不改像素与现有字段）：
    //   显式 `color_space="linear"` 且 `color`／`color_to` 一端数组、一端对象式／hex 时进已有的
    //   `warnings` 数组（与上面各条同一形态：已有就 push，没有就建）；不传空间、显式 srgb、
    //   两端同族、只给一端时判据函数返回 None，不报。判据见 `mixed_color_space_warning`。
    //   调用点在提交之后：只改回执 `Value`，已落库的像素不受影响。
    if let Some(note) =
        mixed_color_space_warning(Some(&color_source), Some(&color_to_source), color_space)
    {
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(note)),
            _ => value["warnings"] = json!([note]),
        }
    }
    // **报告 4 P4：缺省线性直通 warning**（只加回执字段，不改像素与现有字段）：
    //   不传 color_space 且 color / color_to 实际走了线性直通解释时进已有的 `warnings`
    //   数组（与上面各条同一形态：已有就 push，没有就建）；显式传空间、字节色、
    //   对象式 / hex、没给颜色时判据函数返回 None，不报。判据见 `default_linear_color_warning`。
    //   调用点在提交之后：只改回执 `Value`，已落库的像素不受影响。
    if let Some(note) =
        default_linear_color_warning(Some(&color_source), Some(&color_to_source), color_space)
    {
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(note)),
            _ => value["warnings"] = json!([note]),
        }
    }
    Ok(value)
}

/// **智能填充**：输入形状 + 主方向，自动生成带人味的排线填充。
///
/// 与 `fill_region` 的区别：`fill_region` 是 flat 的塑料感填充；
/// `smart_fill` 是一笔一笔用真实笔刷画出来的排线，每条线带方向抖动 +
/// `hand_tremor` + `pressure_shape`，像真人排线。
///
/// smart_* 共享：带孔形状解析（② 带孔形状的基础设施）。
///
/// 把原来散落在 5 个 `write_smart_*` 里的 shape 解析收敛到一处，
/// 并支持 `"holes"`（outer − inner）：`contains()` 自动减去孔洞。
/// 排线类工具用 `contains()` 做游程切分时，穿过孔洞的线会在孔边缘
/// 自然断开成独立笔触（带起收压感），而不是被选区硬裁成刀切边。
#[derive(Debug, Clone)]
pub enum PrimShape {
    /// 轴对齐矩形：左上角 `(x, y)`，宽 `w`、高 `h`。
    Rect {
        /// 左上角 x。
        x: f64,
        /// 左上角 y。
        y: f64,
        /// 宽。
        w: f64,
        /// 高。
        h: f64,
    },
    /// 椭圆：中心 `(cx, cy)`，半轴 `rx`、`ry`（`rx == ry` 时即圆）。
    Ellipse {
        /// 中心 x。
        cx: f64,
        /// 中心 y。
        cy: f64,
        /// x 半轴。
        rx: f64,
        /// y 半轴。
        ry: f64,
    },
    /// 任意多边形：顶点序列，隐式闭合。
    Polygon {
        /// 顶点序列。
        points: Vec<(f64, f64)>,
    },
    /// 任意路径（曲线/路径一、二期的数据模型）：结构化子路径 + 填充规则。
    ///
    /// `rings` 是构造时用**同一份展平**（`path::flatten_subpath`）得到的
    /// 折线环，`contains` 走**同一份多环填充判定**（`path::rings_fill_contains`，
    /// 即渲染层 `path_fill_contains` 的后半段）——工具层不另起展平/命中实现。
    Path {
        /// 结构化子路径（已过 `object::parse_path_subpaths` 校验）。
        subpaths: Vec<yanshi_render::path::Subpath>,
        /// 填充规则。
        fill_rule: yanshi_render::path::FillRule,
        /// 展平折线环（与 `subpaths` 一一对应，构造时派生，不单独落库）。
        rings: Vec<Vec<(f64, f64)>>,
    },
}

impl PrimShape {
    /// 由结构化子路径构造 path 形状：展平只在这里做一次（同一份
    /// `path::flatten_subpath`），之后 contains/bbox/area 都读折线环。
    pub fn from_path(
        subpaths: Vec<yanshi_render::path::Subpath>,
        fill_rule: yanshi_render::path::FillRule,
    ) -> PrimShape {
        let rings = subpaths
            .iter()
            .map(|sub| yanshi_render::path::flatten_subpath(sub, yanshi_render::path::FLATTEN_TOL))
            .collect();
        PrimShape::Path {
            subpaths,
            fill_rule,
            rings,
        }
    }

    /// 外接盒 `(x0, y0, x1, y1)`。
    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        match self {
            PrimShape::Rect { x, y, w, h } => (*x, *y, x + w, y + h),
            PrimShape::Ellipse { cx, cy, rx, ry } => (cx - rx, cy - ry, cx + rx, cy + ry),
            PrimShape::Polygon { points } => {
                if points.is_empty() {
                    (0.0, 0.0, 100.0, 100.0)
                } else {
                    let mut x0 = f64::MAX;
                    let mut y0 = f64::MAX;
                    let mut x1 = f64::MIN;
                    let mut y1 = f64::MIN;
                    for (px, py) in points {
                        x0 = x0.min(*px);
                        y0 = y0.min(*py);
                        x1 = x1.max(*px);
                        y1 = y1.max(*py);
                    }
                    (x0, y0, x1, y1)
                }
            }
            PrimShape::Path { rings, .. } => {
                let mut x0 = f64::INFINITY;
                let mut y0 = f64::INFINITY;
                let mut x1 = f64::NEG_INFINITY;
                let mut y1 = f64::NEG_INFINITY;
                for ring in rings {
                    for (px, py) in ring {
                        x0 = x0.min(*px);
                        y0 = y0.min(*py);
                        x1 = x1.max(*px);
                        y1 = y1.max(*py);
                    }
                }
                if x0.is_finite() {
                    (x0, y0, x1, y1)
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                }
            }
        }
    }

    /// 点是否在形状内。退化多边形（<3 点）退化为外接盒判定（与旧行为一致）。
    pub fn contains(&self, px: f64, py: f64) -> bool {
        match self {
            PrimShape::Rect { x, y, w, h } => px >= *x && px <= x + w && py >= *y && py <= y + h,
            PrimShape::Ellipse { cx, cy, rx, ry } => {
                if *rx <= 0.0 || *ry <= 0.0 {
                    return false;
                }
                let dx = (px - cx) / rx;
                let dy = (py - cy) / ry;
                dx * dx + dy * dy <= 1.0
            }
            PrimShape::Polygon { points } => {
                if points.len() < 3 {
                    let (bx0, by0, bx1, by1) = self.bbox();
                    return px >= bx0 && px <= bx1 && py >= by0 && py <= by1;
                }
                // Ray casting
                let mut inside = false;
                let n = points.len();
                let mut j = n - 1;
                for i in 0..n {
                    let (xi, yi) = points[i];
                    let (xj, yj) = points[j];
                    if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi) {
                        inside = !inside;
                    }
                    j = i;
                }
                inside
            }
            PrimShape::Path {
                rings, fill_rule, ..
            } => {
                let refs: Vec<&[(f64, f64)]> = rings.iter().map(Vec::as_slice).collect();
                yanshi_render::path::rings_fill_contains(&refs, *fill_rule, (px, py))
            }
        }
    }

    /// 形状面积（rect 精确；ellipse π·rx·ry；polygon 鞋带公式）。
    pub fn area(&self) -> f64 {
        match self {
            PrimShape::Rect { w, h, .. } => w.max(0.0) * h.max(0.0),
            PrimShape::Ellipse { rx, ry, .. } => std::f64::consts::PI * rx.max(0.0) * ry.max(0.0),
            PrimShape::Polygon { points } => {
                let n = points.len();
                if n < 3 {
                    return 0.0;
                }
                let mut a = 0.0;
                for i in 0..n {
                    let (x0, y0) = points[i];
                    let (x1, y1) = points[(i + 1) % n];
                    a += x0 * y1 - x1 * y0;
                }
                a.abs() / 2.0
            }
            PrimShape::Path {
                subpaths,
                fill_rule,
                ..
            } => {
                // 面积 = 填充覆盖率之和，走渲染层同一条光栅路
                // （`geometry::path_coverage_clipped`，与 filled_pixels 同口径）。
                // 不用鞋带公式：边界自交的路径（波浪线 + 闭合弦那种双叶形）
                // 带符号鞋带会把两叶相减，而填充语义要的是两叶之和。
                let (x0, y0, x1, y1) = self.bbox();
                if x1 <= x0 || y1 <= y0 {
                    return 0.0;
                }
                let clip = yanshi_core::Bbox::new(x0.floor(), y0.floor(), x1.ceil(), y1.ceil());
                let coverage =
                    yanshi_render::geometry::path_coverage_clipped(subpaths, 4, &clip, *fill_rule);
                coverage.data.iter().map(|v| f64::from(*v)).sum()
            }
        }
    }

    /// 与旧代码 `shape_type` 字符串的对应：rect / circle / ellipse / polygon。
    /// circle 是 rx==ry 的 ellipse 的别名（旧 smart_* 只认 circle）。
    pub fn kind_str(&self) -> &'static str {
        match self {
            PrimShape::Rect { .. } => "rect",
            PrimShape::Ellipse { rx, ry, .. } => {
                if (rx - ry).abs() < 1e-9 {
                    "circle"
                } else {
                    "ellipse"
                }
            }
            PrimShape::Polygon { .. } => "polygon",
            PrimShape::Path { .. } => "path",
        }
    }

    /// 外层为多边形时返回顶点（非多边形返回空）。
    pub fn polygon_points(&self) -> Vec<(f64, f64)> {
        match self {
            PrimShape::Polygon { points } => points.clone(),
            _ => vec![],
        }
    }
}


/// **涂抹笔触的成本预算** ✓（P-4）：`smudge > 0` 且拖曳长度 > 0 的笔，印章成本 ≈
/// 路径长 × 半径² × k（每步在 `(2r)²` 盘里逐像素涂抹；k 由修后实测标定，见下）。
/// 预测超过 30 秒 ⇒ 报 `invalid_argument`（不静默跑 7 分钟），并写明数值与改法。
pub(super) const SMUDGE_BUDGET_MS: f64 = 30_000.0;
/// 标定（2026-10-28，修后，yanshi-4）：watercolor-02 size 100/200/300 给
/// 2.57e-4～2.71e-4 ms/px³；取 3.5e-4 留约 30% 余量（盖住压力导致的半径上浮）。
pub(super) const SMUDGE_COST_PER_PX3_MS: f64 = 3.5e-4;

/// 涂抹印章的预测耗时（毫秒）：路径长（px）× 半径²（px²）× k。
pub(super) fn smudge_stroke_cost_ms(path_len_px: f64, radius_px: f64) -> f64 {
    path_len_px * radius_px * radius_px * SMUDGE_COST_PER_PX3_MS
}

/// **拆分安全系数** ✓（反馈期 4）：段长上限 = 预算 ÷ (r² × k) × 本系数。
/// 0.9 吸收压力致半径上浮（k 本身已有约 30% 余量，见 `SMUDGE_COST_PER_PX3_MS` 注释；
/// 系数再小就会把段数虚增一个量级，0.9 是“刚好盖住上浮”的取舍）。
pub(super) const SMUDGE_SPLIT_SAFETY: f64 = 0.9;
/// **拆分段数上限** ✓（反馈期 4）：段数超过它 ⇒ 拆分无意义，保留原 Err 路径。
/// 64 段在半径 130px 时覆盖约 29 万 px 路径（整幅 4K 对角线的 50 倍以上）；
/// 超过它的长笔不是“涂抹一笔”，而是调用方该分批的作业。
pub(super) const SMUDGE_SPLIT_MAX_SEGMENTS: usize = 64;
/// **拆分段长下限** ✓（反馈期 4）：段长上限低于它 ⇒ 段比一枚 dab 间距还短，
/// 拆出来可能是 0-dab 空段 ⇒ 不拆分，保留原 Err 路径。
pub(super) const SMUDGE_SPLIT_MIN_SEGMENT_PX: f64 = 100.0;

/// **拆分计划** ✓（反馈期 4）：超预算长笔按预算切成的段数。
/// 均分（而非按上限切出末段余数）⇒ 各段成本均衡，且每段成本 ≤ 预算 × 安全系数。
pub(super) struct SmudgeSplitPlan {
    /// 段数（≥ 2）。
    pub segments: usize,
}

/// **拆分段长上限** ✓：预算 ÷ (r² × k) × 安全系数（毫秒与 k 的单位约掉，得 px）。
pub(super) fn smudge_split_segment_limit_px(radius_px: f64) -> f64 {
    SMUDGE_BUDGET_MS / (radius_px * radius_px * SMUDGE_COST_PER_PX3_MS) * SMUDGE_SPLIT_SAFETY
}

/// **拆分计划** ✓（反馈期 4；纯函数，可单测）：
/// * 预算内 ⇒ `None`（不拆分，走原单笔路）；
/// * 段长上限 < 下限，或段数 > 上限 ⇒ `None`（退化，保留原 Err 路径）；
/// * 否则 `Some`（段数 = 向上取整，段长 = 路径均分 ⇒ 每段成本 ≤ 预算 × 0.9）。
pub(super) fn smudge_split_plan(path_len_px: f64, radius_px: f64) -> Option<SmudgeSplitPlan> {
    if path_len_px <= 0.0 || radius_px <= 0.0 {
        return None;
    }
    if smudge_stroke_cost_ms(path_len_px, radius_px) <= SMUDGE_BUDGET_MS {
        return None;
    }
    let limit = smudge_split_segment_limit_px(radius_px);
    if limit < SMUDGE_SPLIT_MIN_SEGMENT_PX {
        return None;
    }
    let segments = (path_len_px / limit).ceil() as usize;
    if !(2..=SMUDGE_SPLIT_MAX_SEGMENTS).contains(&segments) {
        return None;
    }
    Some(SmudgeSplitPlan { segments })
}

/// **涂抹可达量** ✓（反馈期 4；与期 2 同口径）：
/// `drag + size/2 + 2`，其中 `drag` = 求值后 `smudge_length` × 半径（与
/// `check_smudge_budget` 里的拖曳算法逐字一致），`size/2` = 半径。
/// 预算闸不生效的笔（`smudge = 0` 或拖曳 0）⇒ `None`（拆分决策不调用它）。
pub(super) fn smudge_reach_px(brush: &hokusai::Brush) -> Option<f64> {
    let smudge_amount = brush.get(hokusai::BrushSetting::Smudge).base_value;
    if smudge_amount <= 0.0 {
        return None;
    }
    let radius_px = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
    let drag_length =
        radius_evaluated_value(brush, hokusai::BrushSetting::SmudgeLength).max(0.0) * radius_px;
    if drag_length <= 0.0 {
        return None;
    }
    Some(drag_length + radius_px + 2.0)
}

/// **按累计弧长均分点列** ✓（反馈期 4；纯函数，可单测）：
/// 每段 = 接点（起）＋ 段内全部原点 ＋ 接点（止）；相邻段**共享接点**
/// （接点坐标与压力线性插值 ⇒ 不留缝隙，折线不被拉直）；
/// 零长腿（连续重复点）跳过，不除零；`segments < 2` 或总长 0 ⇒ 原样返回一整段。
pub(super) fn split_points_by_arclength(
    points: &[(f64, f64, f64)],
    segments: usize,
) -> Vec<Vec<(f64, f64, f64)>> {
    if segments < 2 || points.len() < 2 {
        return vec![points.to_vec()];
    }
    let mut cumulative = Vec::with_capacity(points.len());
    cumulative.push(0.0);
    for w in points.windows(2) {
        let leg = ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
        cumulative.push(cumulative.last().copied().unwrap_or(0.0) + leg);
    }
    let total = cumulative.last().copied().unwrap_or(0.0);
    if total <= 0.0 {
        return vec![points.to_vec()];
    }
    let at = |distance: f64| -> (f64, f64, f64) {
        if distance <= 0.0 {
            return points[0];
        }
        if distance >= total {
            return points[points.len() - 1];
        }
        for i in 0..points.len() - 1 {
            let (a, b) = (cumulative[i], cumulative[i + 1]);
            if b > a && distance >= a && distance <= b {
                let t = (distance - a) / (b - a);
                return (
                    points[i].0 + (points[i + 1].0 - points[i].0) * t,
                    points[i].1 + (points[i + 1].1 - points[i].1) * t,
                    points[i].2 + (points[i + 1].2 - points[i].2) * t,
                );
            }
        }
        points[points.len() - 1]
    };
    (0..segments)
        .map(|i| {
            let start = total * i as f64 / segments as f64;
            let end = total * (i + 1) as f64 / segments as f64;
            let mut seg = vec![at(start)];
            for (j, point) in points.iter().enumerate() {
                if cumulative[j] > start && cumulative[j] < end {
                    seg.push(*point);
                }
            }
            seg.push(at(end));
            seg
        })
        .collect()
}

/// **点列时间按同一弧长切分** ✓（反馈期 4；与点列切分同接点、同插值）：
/// 长度与点列不对齐（平滑改了点数时）⇒ `None`（调用方改传空切片 ⇒ 距离步进老行为）。
pub(super) fn split_dtimes_by_arclength(
    points: &[(f64, f64, f64)],
    dtimes: &[f64],
    segments: usize,
) -> Option<Vec<Vec<f64>>> {
    if dtimes.len() != points.len() {
        return None;
    }
    let triples: Vec<(f64, f64, f64)> = points
        .iter()
        .zip(dtimes.iter())
        .map(|(&(x, y, _), &t)| (x, y, t))
        .collect();
    Some(
        split_points_by_arclength(&triples, segments)
            .into_iter()
            .map(|seg| seg.into_iter().map(|(_, _, t)| t).collect())
            .collect(),
    )
}

/// **折线总长** ✓（与 `check_smudge_budget` 里的路径算法逐字一致）。
pub(super) fn brush_points_path_len_px(points: &[(f64, f64, f64)]) -> f64 {
    points
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum()
}

/// **每步涂抹量（D 期，项 14）**：`stamp_stroke_from` 每 2px 插值步调一次
/// `smudge_dab`，而引擎每 dab 间距才盖一枚 dab ⇒ 旧实现把一名义量施加了
/// `间距 / 2px` 倍（水彩 size 300：间距 18.75px ⇒ 约 9.4 倍），且每像素累计
/// 步数 = 直径 / 2px 随半径增长 ⇒ 大笔拖曳更重（探针列均变异系数 size 300
/// 为 0.38、size 600 为 0.76 的尺寸 scaling 根源）。
/// 归一：`amount_step = 1 - (1 - amount)^(2 / spacing)`，使每 dab 间距内的
/// 累计拖曳恰为一名义量（与间距无关 ⇒ 与尺寸无关；`amount = 0/1` 时恒等）。
/// `spacing` 取引擎 `count_dabs_to` 的同一口径：`dpar / actual_radius +
/// dpbr / base_radius`（`dabs_per_second` 项：三支涉事笔刷皆为 0，见 .myb；
/// 其它笔刷若有时间项，本式只计距离项，量取下界，不放大）。
/// `actual_radius = base_radius = radius_px`（引擎注记：实际半径不受随机扰动）。
/// 边界：`spacing ≤ 0` 或两率皆 0（引擎不盖 dab）时返回原量，不放大不缩小。
pub(super) fn smudge_step_amount(amount: f64, radius_px: f64, brush: &hokusai::Brush) -> f64 {
    if amount <= 0.0 || amount >= 1.0 || radius_px <= 0.0 {
        return amount.clamp(0.0, 1.0);
    }
    let dpar = f64::from(
        brush
            .get(hokusai::BrushSetting::DabsPerActualRadius)
            .base_value,
    );
    let dpbr = f64::from(
        brush
            .get(hokusai::BrushSetting::DabsPerBasicRadius)
            .base_value,
    );
    let dabs_per_px = (dpar + dpbr) / radius_px;
    if dabs_per_px <= 0.0 || !dabs_per_px.is_finite() {
        return amount;
    }
    let spacing_px = 1.0 / dabs_per_px;
    1.0 - (1.0 - amount).powf(2.0 / spacing_px)
}

/// 涂抹预算检查 ✓：只对「涂抹真的会跑」的笔生效（`smudge > 0` 且拖曳长度 > 0）。
/// `smudge_length = 0` 的笔（如 oil-01-paint）涂抹是空操作，不在此列。
/// 半径与涂抹量都取**覆盖后**的笔刷值（`size`／`brush_params` 已应用）。
pub(super) fn check_smudge_budget(
    brush: &hokusai::Brush,
    points: &[(f64, f64, f64)],
    size: Option<f64>,
) -> Result<()> {
    let smudge_amount = brush.get(hokusai::BrushSetting::Smudge).base_value;
    if smudge_amount <= 0.0 {
        return Ok(());
    }
    let radius_px = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
    // 拖曳长度取求值后值（`radius_evaluated_value`）：`brush_radius` 曲线
    // 要算进去，大尺寸下它等于 base，小尺寸下它更大——预算的闸门与报错数字
    // 都要与实际跑的拖曳一致。
    let drag_length =
        radius_evaluated_value(brush, hokusai::BrushSetting::SmudgeLength).max(0.0) * radius_px;
    if drag_length <= 0.0 {
        return Ok(());
    }
    let path_len: f64 = points
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum();
    let predicted_ms = smudge_stroke_cost_ms(path_len, radius_px);
    if predicted_ms > SMUDGE_BUDGET_MS {
        return Err(crate::tools::err_detail!(InvalidArgument, format!("这一笔涂抹成本太高：预测约 {:.0} 秒（路径 {:.0} px × 半径 {:.0} px，预算 30 秒）⇒ 涂抹笔刷的印章成本随半径平方增长。改法（任选）：把 size 从 {:.0} 改小，或把路径拆成几笔，或把 brush_params.smudge_length 改小。（smudge = {smudge_amount}，拖曳长度 {drag_length:.1} px）", predicted_ms / 1000.0, path_len, radius_px, size.unwrap_or(radius_px * 2.0), )));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_brush(
    ctx: &mut ToolContext<'_>,
    brush_name: &str,
    points: &[(f64, f64, f64)],
    size: Option<f64>,
    color: Option<&Value>,
    color_to: Option<&Value>,
    opacity: Option<f64>,
    hardness: Option<f64>,
    feed_base: bool,
    read_layer: Option<&str>,
    brush_params: Option<&Value>,
    color_mixing: yanshi_render::color::ColorMixing,
    dtimes: &[f64],
    background: Option<[u8; 4]>,
    // `stamp_stroke_from`，viewzoom / barrel_rotation 在下面写到 Brush 宿主字段）。
    sensors: BrushSensors,
    color_space: Option<yanshi_render::color::ColorSpace>,
) -> Result<BrushPaint> {
    let (name, mut brush) = load_brush(ctx.workspace, brush_name)?;
    brush.viewzoom = sensors.viewzoom;
    brush.barrel_rotation = sensors.barrel_rotation_deg;
    if let Some(opacity) = opacity {
        brush.set(
            hokusai::BrushSetting::Opaque,
            hokusai::SettingValue::constant(opacity.clamp(0.0, 1.0) as f32),
        );
    }
    if let Some(hardness) = hardness {
        brush.set(
            hokusai::BrushSetting::Hardness,
            hokusai::SettingValue::constant(hardness.clamp(0.0, 1.0) as f32),
        );
    }
    if let Some(value) = color {
        if !value.is_null() {
            let (hue, sat, value) = brush_color_to_hsv_with_space(value, color_space)?;
            brush.set(
                hokusai::BrushSetting::ColorH,
                hokusai::SettingValue::constant(hue),
            );
            brush.set(
                hokusai::BrushSetting::ColorS,
                hokusai::SettingValue::constant(sat),
            );
            brush.set(
                hokusai::BrushSetting::ColorV,
                hokusai::SettingValue::constant(value),
            );
        }
    }
    if let Some(diameter) = size {
        if diameter <= 0.0 {
            return Err(crate::tools::err_detail!(InvalidArgument, "size 必须大于 0"));
        }
        brush.set(
            hokusai::BrushSetting::Radius,
            // 内核注释早记过这条教训（"这一层里也曾有 `.ln(` 与 `.powi(2)`"）。
            hokusai::SettingValue::constant(libm::log(diameter / 2.0) as f32),
        );
    }

    // **反馈期 1（3.6a）：短笔画单 dab 兜底** —— 原路径撑不满一枚 dab 间距时，
    // 轻点至少落一枚 dab，不再 0 落墨报错；诊断事实降为回执里的提示（见 `short_stroke_hint`）。
    // 间距口径：引擎每 dab 的位移 ≈ 半径 / (dabs_per_actual_radius + dabs_per_basic_radius)
    // （`count_dabs_to`：dist/radius*dpar + dist/base_radius*dpbr；起笔时 actual=base）。
    // 延长到 1.5× 间距（留余量对冲压感曲线造成的半径变化）；视觉上仍是一次轻点，不是拉出一条线。
    // 落点语义：起笔处不动（`extend_short_path`：多点沿末段方向延长，单点沿 +x 延长）。
    // 总长 ≥ 间距的正常笔画原样不动。只对会落墨的笔生效（opaque > 0）：
    // 透明笔（P-19）与纯涂抹笔的 0 墨仍是正确行为，不由这里兜底。
    // 注意：`brush_params` 在下面才事后覆盖（它能改 dabs/opaque），本处用的是覆盖前的值；
    // 覆盖后才把间距改大的笔，兜底可能不够，仍走下面的 0 墨分支（残留，见包说明）。
    // 位置：必须在区域计算之前（延长后的端点要进区域），且在 `size` 已写入半径之后。
    let owned_points: Vec<(f64, f64, f64)>;
    let mut short_stroke_hint: Option<String> = None;
    let points: &[(f64, f64, f64)] = {
        let radius = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
        let opaque = brush.get(hokusai::BrushSetting::Opaque).base_value;
        let dabs_sum = f64::from(
            brush
                .get(hokusai::BrushSetting::DabsPerActualRadius)
                .base_value,
        ) + f64::from(
            brush
                .get(hokusai::BrushSetting::DabsPerBasicRadius)
                .base_value,
        );
        let total_len: f64 = points
            .windows(2)
            .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
            .sum();
        if radius.is_finite()
            && radius > 0.0
            && opaque > 0.0
            && dabs_sum > 0.0
            && total_len.is_finite()
            && total_len < radius / dabs_sum
        {
            let spacing = radius / dabs_sum;
            match extend_short_path(points, spacing, spacing * 1.5) {
                Some(extended) => {
                    let n = points.len();
                    let size_text = match size {
                        Some(sz) => format!("{sz}"),
                        None => format!("{:.1}", radius * 2.0),
                    };
                    short_stroke_hint = Some(format!(
                        "短笔触兜底：原路径太短（{n} 个点、路径总长 {total_len:.1}px，撑不满一个 dab 间距约 {spacing:.1}px，size={size_text}）⇒ 起笔处不动、沿末段方向延长至 {:.1}px，已落下一枚 dab；这不代表整支笔刷不可用，想要更长的笔触请加长路径",
                        spacing * 1.5
                    ));
                    owned_points = extended;
                    &owned_points
                }
                None => points,
            }
        } else {
            points
        }
    };

    if let Some(factor) = color.and_then(|value| color_alpha_factor(value, color_space)) {
        if factor < 1.0 {
            let base = match opacity {
                Some(given) => given,
                None => brush.get(hokusai::BrushSetting::Opaque).base_value as f64,
            };
            brush.set(
                hokusai::BrushSetting::Opaque,
                hokusai::SettingValue::constant((base * factor).clamp(0.0, 1.0) as f32),
            );
        }
    }

    let mut state = hokusai::BrushState::default();
    prime_stroke_total_length(&mut state, points);
    let mut surface = hokusai::tile_mem::MemSurface::new();
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .unwrap_or((0, 0));
    let seed_region = PaintRegion::from_bounds(brush_stroke_region(points, size))
        .clamped(canvas_width, canvas_height);
    if let Some([r, g, b, a]) = background {
        let (w, h) = (seed_region.width as i32, seed_region.height as i32);
        if w > 0 && h > 0 {
            let mut flat = Vec::with_capacity(w as usize * h as usize * 4);
            for _ in 0..(w * h) {
                flat.extend_from_slice(&[r, g, b, a]);
            }
            yanshi_render::brush::feed_base(
                &mut surface,
                seed_region.x0,
                seed_region.y0,
                w,
                h,
                &flat,
            );
        }
    }
    //
    // **做法与介质那条路完全一致** ✓：`render_region_raw` 取底图 ✓（那边叫 `base` ✓），
    // **`render_region_raw` 回的是 `(宽, 高, rgba)`** ✗（不是裸像素 ✓）⇒ 解构 ✓，
    if let Some(params) = brush_params {
        let applied = apply_brush_params(&mut brush, params)?;
        let _ = applied;
    }
    let reads_canvas = feed_base && brush_reads_the_canvas(&brush);
    //   只对「涂抹真的会跑」的笔生效（`smudge > 0` 且拖曳长度 > 0；`smudge_length = 0` 的笔
    //   如 oil-01-paint 的涂抹是空操作，走 `smudge_dab` 早返，成本不在此列）。
    check_smudge_budget(&brush, points, size)?;
    // **光栅阶段之一：喂底图** ✓（P2）—— `render_region_raw` 是真正的渲染，
    let base_started = std::time::Instant::now();
    if reads_canvas {
        let bbox = yanshi_core::Bbox::new(
            seed_region.x0 as f64,
            seed_region.y0 as f64,
            seed_region.width as f64,
            seed_region.height as f64,
        );
        // A paint operation samples its own layer; layerless previews retain
        // their explicit document-context semantics.
        // `render_region_raw_layer` 叠文档背景 ⇒ 空层取回不透明白底 ⇒ 在白底上落笔
        // 会把不透明白晕烘进笔触对象（jitter C⑧ 实测：空层红笔 fringe [255,244,242,255]，
        // 与白底上门面输出逐字节同值；种子区外两者全同、种子区内才分叉）。
        // `render_region_layer_rgba` 只带本层自身像素（透明底），空层即全零 ⇒ 与门面空底图等价。
        let base_result = match read_layer {
            Some(layer_id) => ctx
                .workspace
                .render_region_layer_rgba(&ctx.doc_id, bbox, layer_id),
            None => ctx.workspace.render_region_raw(&ctx.doc_id, bbox),
        };
        if let Ok((base_width, base_height, base)) = base_result {
            let base_ok = base_width as usize == seed_region.width
                && base_height as usize == seed_region.height
                && base.len() >= seed_region.width * seed_region.height * 4;
            if !base_ok {
                eprintln!(
                    "  底图尺寸不符（要 {}×{}，拿到 {}×{}）⇒ 这次不喂底图（涂抹类笔刷将没有东西可抹）",
                    seed_region.width, seed_region.height, base_width, base_height
                );
            }
            if base_ok {
                // 内核那一份已在第 245 轮改成调 yanshi_render::brush::feed_base ✓。
                let fed = yanshi_render::brush::feed_base(
                    &mut surface,
                    seed_region.x0,
                    seed_region.y0,
                    seed_region.width as i32,
                    seed_region.height as i32,
                    &base,
                );
                if !fed {
                    eprintln!("  底图尺寸不符 ⇒ 这次不喂底图（涂抹类笔刷将没有东西可抹）");
                }
            }
        }
    }
    ctx.time(Phase::Raster, base_started);
    let before_pixels = if reads_canvas {
        Some(read_surface_region(&surface, seed_region).0)
    } else {
        None
    };
    let stamp_started = std::time::Instant::now();
    let steps = match color_to {
        //
        Some(color_to) => {
            let Some(from) = color else {
                return Err(crate::tools::err_detail!(InvalidArgument, "要给 color_to（一笔多色）就必须同时给 color ✓：起点色不猜 —— 不给的话只能拿 .myb 自带色当起点 ✗，画面会与调用方以为的不一样 ✓"));
            };
            let from_bytes = brush_color_to_srgb_bytes_with_space(from, color_space)?;
            let to_bytes = brush_color_to_srgb_bytes_with_space(color_to, color_space)?;
            let dense = densify_for_ramp(points, 4.0, 128);
            let seats = dense.len().saturating_sub(1);
            let mut previous: Option<(f64, f64, f64)> = None;
            let mut steps = 0usize;
            let mut cursor = 0usize;
            while cursor < seats {
                ctx.check_cancelled()?;
                let t = if seats == 0 {
                    0.0
                } else {
                    cursor as f64 / seats as f64
                };
                // **P2 #16**：`Rgb` => 与仓库既有的 `lerp_srgb` 同口径（逐字节相同）；
                // `Pigment` => 光谱 K/S 混色（黄+蓝=绿，而不是灰）。
                let bytes =
                    yanshi_render::color::mix_colors(color_mixing, from_bytes, to_bytes, t as f32);
                let (hue, saturation, value) =
                    yanshi_render::color::rgb_to_hsv(bytes[0], bytes[1], bytes[2]);
                brush.set(
                    hokusai::BrushSetting::ColorH,
                    hokusai::SettingValue::constant(hue),
                );
                brush.set(
                    hokusai::BrushSetting::ColorS,
                    hokusai::SettingValue::constant(saturation),
                );
                brush.set(
                    hokusai::BrushSetting::ColorV,
                    hokusai::SettingValue::constant(value),
                );
                steps += stamp_stroke_from(
                    &brush,
                    &mut state,
                    &mut surface,
                    &dense[cursor..=cursor + 1],
                    &mut previous,
                    dtimes,
                    sensors,
                    false,
                );
                cursor += 1;
            }
            steps
        }
        None => {
            if std::env::var_os("YANSHI_OPEN_TIMING").is_some() {
                let radius = brush.get(hokusai::BrushSetting::Radius).base_value;
                let opaque = brush.get(hokusai::BrushSetting::Opaque).base_value;
                let hard = brush.get(hokusai::BrushSetting::Hardness).base_value;
                let dabs_basic = brush
                    .get(hokusai::BrushSetting::DabsPerBasicRadius)
                    .base_value;
                let dabs_actual = brush
                    .get(hokusai::BrushSetting::DabsPerActualRadius)
                    .base_value;
                eprintln!(
                    "stamp_input side=server radius={radius:?} opaque={opaque:?} hardness={hard:?} dabs_basic={dabs_basic:?} dabs_actual={dabs_actual:?} points={points:?}"
                );
            }
            {
                //   之前这里调的是 `stamp_stroke(...)`，那个包装内部固定传 `&[]`
                //   => 走这条分支时 `time_ms` 白传了（判据实测：几何相同、只改间隔，画面
                //   逐字节相同）。改成显式走 `stamp_stroke_from(..., dtimes)`，用局部
                //   `previous` 保持「每次调用从头开始」的语义（与 `stamp_stroke` 一致）。
                let mut previous_here = None;
                let steps = stamp_stroke_from(
                    &brush,
                    &mut state,
                    &mut surface,
                    points,
                    &mut previous_here,
                    dtimes,
                    sensors,
                    false,
                );
                if std::env::var_os("YANSHI_OPEN_TIMING").is_some() {
                    eprintln!("stamp_steps side=server steps={steps}");
                }
                steps
            }
        }
    };
    ctx.time(Phase::Raster, stamp_started);

    let background_rgb: Vec<u8> = {
        let background = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| document.state().background.clone())
            .unwrap_or(Value::Null);
        (0..3)
            .map(|channel| {
                background
                    .get(["r", "g", "b"][channel])
                    .and_then(Value::as_u64)
                    .map(|value| value.min(255) as u8)
                    .unwrap_or(255)
            })
            .collect()
    };
    let region = seed_region;
    let read_started = std::time::Instant::now();
    let (mut rgba, mut painted) = read_surface_region(&surface, region);
    if reads_canvas {
        // `scripts/check-deposit-mask-time-base.mjs` 的 ③ 号检查**匹配不到 `dtimes`**
        let paint_size = size.unwrap_or(20.0);
        let deposit = brush_deposit_mask(&brush, paint_size, points, region, dtimes);
        let before = before_pixels.as_deref().unwrap_or(&[]);
        const CANVAS_DRIFT_TOLERANCE: i32 = 3;
        for index in (0..rgba.len()).step_by(4) {
            let deposited = deposit.get(index + 3).copied().unwrap_or(0) > 0;
            let moved = before.len() >= index + 4
                && (0..4).any(|channel| {
                    (i32::from(rgba[index + channel]) - i32::from(before[index + channel])).abs()
                        > CANVAS_DRIFT_TOLERANCE
                });
            if !(deposited || moved) {
                if rgba[index] != 0
                    || rgba[index + 1] != 0
                    || rgba[index + 2] != 0
                    || rgba[index + 3] != 0
                {
                    painted -= 1;
                }
                rgba[index] = 0;
                rgba[index + 1] = 0;
                rgba[index + 2] = 0;
                rgba[index + 3] = 0;
            }
        }
    }
    // **纯橡皮：surface → 擦除系数缓冲**（Y26-001 路线 B）—— 必须在掩膜之后、
    // `max_delta` 之前：掩膜已把「没碰过的底图」清零，剩下的就是本笔真的擦过的
    // 像素；`max_delta` 的 source-over 公式对系数缓冲恰好给出擦除幅度
    // 系数 `s = 1 − surf_a/base_a`（直通 alpha 空间算：补丁 blob 本来就是直通
    // RGBA8，`read_surface_region` 已反预乘，RGB 不参与）。`base_a = 0` 的像素
    // `painted` 按系数重数：`s > 0` 才算擦到，否则空层上的橡皮仍走下面的 0 墨诊断。
    let is_erase = reads_canvas && brush_is_pure_eraser(&brush);
    if is_erase {
        if let Some(before) = before_pixels.as_deref() {
            let mut erased = 0usize;
            for index in (0..rgba.len()).step_by(4) {
                let base_a = before.get(index + 3).copied().unwrap_or(0) as u32;
                if base_a == 0 {
                    rgba[index] = 0;
                    rgba[index + 1] = 0;
                    rgba[index + 2] = 0;
                    rgba[index + 3] = 0;
                    continue;
                }
                let surf_a = u32::from(rgba[index + 3]);
                let s = if surf_a >= base_a {
                    0
                } else {
                    ((base_a - surf_a) * 255 / base_a) as u8
                };
                rgba[index] = 0;
                rgba[index + 1] = 0;
                rgba[index + 2] = 0;
                rgba[index + 3] = s;
                if s != 0 {
                    erased += 1;
                }
            }
            painted = erased;
        }
    }
    //
    //
    let (max_delta, delta_distribution) = {
        let mut max_delta: u8 = 0;
        let mut hist = [0u32; 256];
        // **Y26 pale_wash：delta 参照是画前合成，不是绘画底图**（与绘画底图脱钩）：
        // 喂底图（`before_pixels`）在 6fe383bf 后是本层透明底：空层上近白漆对透明黑
        // 差 ≈ 218，而白画布上淡色洗染肉眼几乎不变，报 218 会误导（`canvas_base` 的
        // 长期含义是“对画布（合成后可见画面）的变化量”）。所以喂底图的笔另取参照：
        // 落笔前整幅合成（`render_region_raw`，含背景与全部图层）裁剪到笔触区。
        // 退回旧参照（喂底图），不报凑数的数。非喂底图的笔（`reads_canvas=false`）
        // 保持旧口径（背景兜底），不动重放／预览等不读画布的路。
        let delta_before: Option<Vec<u8>> = if reads_canvas {
            let bbox = yanshi_core::Bbox::new(
                region.x0 as f64,
                region.y0 as f64,
                region.width as f64,
                region.height as f64,
            );
            match ctx.workspace.render_region_raw(&ctx.doc_id, bbox) {
                Ok((width, height, pixels))
                    if width as usize == region.width
                        && height as usize == region.height
                        && pixels.len() >= region.width * region.height * 4 =>
                {
                    Some(pixels)
                }
                _ => None,
            }
        } else {
            None
        };
        let before = delta_before.as_deref().or(before_pixels.as_deref());
        for index in (0..rgba.len()).step_by(4) {
            //
            if before.is_none() && rgba[index + 3] == 0 {
                continue;
            }
            //
            let mut delta: u8 = 0;
            for channel in 0..4 {
                let background_byte =
                    |channel: usize| -> u8 { *background_rgb.get(channel).unwrap_or(&255) };
                let old_byte = before
                    .and_then(|pixels| pixels.get(index + channel))
                    .copied()
                    .unwrap_or_else(|| background_byte(channel));
                let current = if before.is_some() {
                    if channel == 3 {
                        continue;
                    }
                    let alpha = i32::from(rgba[index + 3]);
                    (i32::from(rgba[index + channel]) * alpha + i32::from(old_byte) * (255 - alpha))
                        / 255
                } else if channel == 3 {
                    continue;
                } else {
                    let alpha = i32::from(rgba[index + 3]);
                    let base = i32::from(background_byte(channel));
                    (i32::from(rgba[index + channel]) * alpha + base * (255 - alpha)) / 255
                };
                let diff = current - i32::from(old_byte);
                let diff = u8::try_from(diff.unsigned_abs().min(255)).unwrap_or(255);
                delta = delta.max(diff);
            }
            max_delta = max_delta.max(delta);
            if delta > 0 {
                hist[delta as usize] += 1;
            }
        }
        (max_delta, delta_distribution(&hist))
    };

    ctx.time(Phase::Raster, read_started);
    // **反馈期 1 注**：撑不满 dab 间距的短笔触已在上面兜底（延长落一枚 dab），
    // 走到这里的 0 墨是**其它**真 0 墨情形（透明／涂抹／不可见色等），下面的分因诊断仍适用。
    if painted == 0 {
        let smudge = brush.get(hokusai::BrushSetting::Smudge).base_value;
        if smudge > 0.0 {
            return Err(crate::tools::err_detail!(PreconditionFailed, format!("这一笔没落下任何像素 ⇒ 笔刷「{name}」是**涂抹类**（smudge={smudge}）✓：它靠**抹开画布上已有的颜色**工作 ⇒ 这块区域上大概**还没有颜色**可抹 ✓。**怎么改（三条，按省事排序）**：① **先铺底色再抹** —— 用一支不透明的笔刷（如 `100%_Opaque`）在这块地方画一笔，然后再用这支涂抹笔刷抹 ✓（湿画法里「先铺后揉」就是这个顺序 ✓）；② **用 `swatch_brush_strokes` 试它之前，也先铺一层底色** ✓（swatch 不写文档 ⇒ 铺底色那笔可以随便画 ✓）；③ 换一块**已经有颜色**的区域试，或换一支 **非涂抹**（`smudge = 0`）的笔刷 ✓。" )));
        }
        let opaque = brush.get(hokusai::BrushSetting::Opaque).base_value;
        if opaque <= 0.0 {
            return Err(crate::tools::err_detail!(PreconditionFailed, "这一笔没落下任何像素 ⇒ 有效 opacity 是 0（`color.a=0` 或 `opacity: 0`）✓：透明度为 0 的笔本来就不会落墨 ✓，不是路径太短、也不是笔刷不对 ✓。**想要墨** ⇒ 把 `color.a` / `opacity` 设大；**想要的就是透明** ⇒ 这笔不用画 ✓。" .to_owned()));
        }
        // 橡皮在空 surface 上不会增加 alpha；不能由零墨推断路径太短。
        // 这里修正恢复建议，不冒充已经补齐跨对象的 MyPaint 橡皮合成。
        if brush.get(hokusai::BrushSetting::Eraser).base_value > 0.0 {
            return Err(crate::tools::err_detail!(PreconditionFailed, format!("笔刷「{name}」启用了 eraser，但这次没有产生可提交的擦除结果。这不能证明路径太短，继续加长路径不是可靠的恢复办法。请先确认目标图层已有颜料；若仍无变化，请用专用 erase 工具（data.points/size/hardness/opacity）擦除同一图层，并保留本次参数供排查。" )));
        }
        //
        let dabs_basic = brush
            .get(hokusai::BrushSetting::DabsPerBasicRadius)
            .base_value;
        // **兜底消息要落在真实根因上**（外部独立测试 DEF-04）：调用方**往往已经给了 size**，
        // "试试给 size" 会把人引向已经试过的路。真实机制是：dab 间距随 size 增大
        // （间距 ≈ 半径 / dabs_per_basic_radius），路径总长撑不满一枚 dab 间距时就是 0 dab。
        //
        //     抗锯齿那档的原因已修掉——`hardness_new <= 0` 时跳过 AA 调整，
        let hint: String = if dabs_basic <= 0.0 {
            let n = points.len();
            let path_len: f64 = points
                .windows(2)
                .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
                .sum();
            let advice: String = match size {
                Some(sz) if path_len < sz => format!(
                    "① **加长路径**（本笔 {n} 点、总长 {path_len:.1}px，而 size={sz}px ⇒ 比值 {:.2} ⇒ \
                     **路径撑不满一个 dab 间距**）✓；② 若确实想用大笔刷，再**加大 size**（但对本笔无用）；\
                     ③ 换一支能画的笔刷",
                    path_len / sz
                ),
                _ => format!(
                    "① **加长路径**（本笔 {n} 点、总长 {path_len:.1}px）✓；② 加大 size；③ 换一支能画的笔刷"
                ),
            };
            let cause: String = match size {
                Some(sz) if path_len < sz => format!(
                    "**路径太短**（撑不满一个 dab 间距：总长 {path_len:.1}px，size={sz}px ⇒ 比值 {:.2}）",
                    path_len / sz
                ),
                _ => "**这一笔没落下任何像素**".to_string(),
            };
            format!(
                "（`painted_pixels=0`）⇒ {cause} ⇒ \
                 `size={size:?}` ⇒ 半径约 size/2 px ⇒ 0 墨的原因是**路径撑不满 dab 间距** \
                 （间距 ≈ 半径 / dabs_per_basic_radius，本笔 dabs_per_basic_radius=0 时间距钳在下限 1.0px）。\
                 **不是抗锯齿**：P2-13 已修掉 AA 那档——`stroke.rs` 的抗锯齿分支在 `hardness` 将变负时\
                 **跳过调整**，保留原半径/硬度，小 size 也能落墨 \
                 （`calligraphy` size=1/2/3 在短/长路径上都落墨，见 `tool-calligraphy-small-size.mjs`）。\
                 **这不代表整支笔刷不可用** ✗：同一支笔在**更长路径**上通常能落墨 \
                 （本次 {n} 个点、路径总长 {path_len:.1}px）。\
                 **怎么改（按**本笔的真实比值**排序，不是一律先加大 size）**：{advice}\
                 注：`dabs_per_basic_radius=0` **不是**原因 —— `stroke.rs` 把间距钳在下限 1.0，不会趋于无穷。"
            )
        } else {
            let n = points.len();
            let path_len: f64 = points
                .windows(2)
                .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
                .sum();
            match size {
                Some(sz) => format!(
                    "size 已经是 {sz}px ⇒ 问题不在缺参数，而在**路径撑不满 dab 间距**：\
                     本笔 {n} 个点、路径总长 {:.0}px；dab 间距随 size 增大 \
                     （≈ 笔刷半径 / dabs_per_basic_radius）⇒ 两条出路：\
                     ① 加长路径 / 加密点数（让总长达到间距的数倍）；\
                     ② 减小 size 或换 dab 更密的笔刷 ✓",
                    path_len.max(0.0)
                ),
                None => "试试给 size，或换一支笔刷 ✓".to_owned(),
            }
        };
        return Err(crate::tools::err_detail!(PreconditionFailed, format!("这一笔没落下任何像素 ⇒ 笔刷「{name}」{hint}")));
    }
    Ok(BrushPaint {
        name,
        x0: region.x0,
        y0: region.y0,
        width: region.width,
        height: region.height,
        rgba,
        steps,
        painted,
        max_delta,
        delta_distribution,
        fed_base: reads_canvas,
        short_stroke_hint,
        is_erase,
    })
}

/// **笔触风格** ✓（AI 画家需求 P2-8）：**只改压感/位置，不碰渲染** ✓。
/// **缺省（没给 `style`）⇒ 原样返回** ⇒ 老行为**逐字节不变** ✓（本仓库的老规矩 ✓）。
/// `sketchy` 的抖动由**确定性 PRNG** 生成 ✓（同输入 ⇒ 同结果 ✓，否则与本仓库底线冲突 ✗）。
pub(super) fn apply_brush_style(
    mut points: Vec<(f64, f64, f64)>,
    args: &Value,
) -> Result<Vec<(f64, f64, f64)>> {
    let Some(style) = optional_str(args, "style") else {
        return Ok(points);
    };
    match style.as_str() {
        "confident" => {
            let last = points.len().max(2) - 1;
            for (index, point) in points.iter_mut().enumerate() {
                let t = index as f64 / last as f64;
                point.2 = (point.2 * (1.15 - 0.60 * t)).clamp(0.0, 1.0);
            }
            Ok(points)
        }
        "sketchy" => {
            let mut state = 0x5DEE_CE66_D000_0000_u64 ^ (points.len() as u64);
            for point in points.iter_mut() {
                let jitter_x = (scatter_next(&mut state) - 0.5) * 2.5;
                let jitter_y = (scatter_next(&mut state) - 0.5) * 2.5;
                point.0 += jitter_x;
                point.1 += jitter_y;
                point.2 = (point.2 * (0.55 + 0.50 * scatter_next(&mut state))).clamp(0.0, 1.0);
            }
            Ok(points)
        }
        other => Err(crate::tools::err_detail!(InvalidArgument, format!("未知笔触风格 {other} ⇒ 可用：confident / sketchy（不给 = 原样 ✓）" ))),
    }
}
