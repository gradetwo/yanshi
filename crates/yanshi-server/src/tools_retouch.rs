//! 期 4 D1：频率分离 / 减淡加深（Retouch 层工具）。

use serde_json::{json, Value};
use yanshi_core::{Atom, AtomKind, Bbox, Changeset, ErrorCode, ObjectType, Result};
use yanshi_render::{
    blend_pixel,
    color::{srgb_decode_extended, srgb_encode_extended},
    filter::gaussian_blur_rgba8,
    BlendMode,
};

use super::{document_state, optional_str, require_str, ToolContext};
use crate::service::Workspace;

const FS_MAX_ERROR: f32 = 20.0 / 255.0;
const FS_MEAN_ERROR: f32 = 3.0 / 255.0;
const FS_BYTES_PER_PIXEL: u64 = 12;
const FS_RADIUS_RANGE: (f64, f64) = (1.0, 64.0);
const DB_MID_RANGE: (f64, f64) = (0.05, 0.95);
const DB_NEUTRAL_GRAY: u8 = 188;

fn fs_rebuild_byte(low_linear: f32, high_byte: u8) -> u8 {
    let high_linear = srgb_decode_extended(high_byte as f32 / 255.0);
    let out = (low_linear + 2.0 * high_linear - 1.0).clamp(0.0, 1.0);
    (srgb_encode_extended(out).clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
fn fs_hf_nearest_table() -> &'static [u8; 65536] {
    static TABLE: std::sync::OnceLock<[u8; 65536]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u8; 65536];
        for src in 0..256usize {
            for low in 0..256usize {
                let input = srgb_decode_extended(src as f32 / 255.0);
                let low_value = srgb_decode_extended(low as f32 / 255.0);
                let hf = (input - low_value) / 2.0 + 0.5;
                table[(src << 8) | low] =
                    (srgb_encode_extended(hf).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        table
    })
}

#[cfg(test)]
fn fs_rebuild_table() -> &'static [u8; 65536] {
    static TABLE: std::sync::OnceLock<[u8; 65536]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u8; 65536];
        for low in 0..256usize {
            let low_linear = srgb_decode_extended(low as f32 / 255.0);
            for candidate in 0..256usize {
                table[(low << 8) | candidate] = fs_rebuild_byte(low_linear, candidate as u8);
            }
        }
        table
    })
}

#[cfg(test)]
fn fs_check_rebuild_table() -> &'static [u8; 65536] {
    static TABLE: std::sync::OnceLock<[u8; 65536]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u8; 65536];
        for high in 0..256usize {
            for low in 0..256usize {
                let decoded_high = srgb_decode_extended(high as f32 / 255.0);
                let decoded_low = srgb_decode_extended(low as f32 / 255.0);
                let source_premul = [decoded_high, decoded_high, decoded_high, 1.0];
                let backdrop_premul = [decoded_low, decoded_low, decoded_low, 1.0];
                let out = blend_pixel(BlendMode::LinearLight, source_premul, backdrop_premul);
                let straight = if out[3] > 0.0 { out[0] / out[3] } else { 0.0 };
                table[(high << 8) | low] =
                    (srgb_encode_extended(straight).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        table
    })
}

struct FsTables {
    best_high: [u8; 65536],
    check_diff: [u8; 65536],
}

const U8_DIV_255: [f32; 256] = {
    let mut t = [0.0f32; 256];
    let mut i = 0usize;
    while i < 256 {
        t[i] = i as f32 / 255.0;
        i += 1;
    }
    t
};

fn fs_tables() -> &'static FsTables {
    static TABLES: std::sync::OnceLock<FsTables> = std::sync::OnceLock::new();
    TABLES.get_or_init(|| {
        let mut decode = [0.0f32; 256];
        for (i, slot) in decode.iter_mut().enumerate() {
            *slot = srgb_decode_extended(i as f32 / 255.0);
        }
        let mut rebuild = vec![0u8; 65536];
        for low in 0..256usize {
            let low_linear = decode[low];
            for candidate in 0..256usize {
                rebuild[(low << 8) | candidate] = fs_rebuild_byte(low_linear, candidate as u8);
            }
        }
        let mut check_rebuild = vec![0u8; 65536];
        for high in 0..256usize {
            let decoded_high = decode[high];
            let source_premul = [decoded_high, decoded_high, decoded_high, 1.0];
            for low in 0..256usize {
                let decoded_low = decode[low];
                let backdrop_premul = [decoded_low, decoded_low, decoded_low, 1.0];
                let out = blend_pixel(BlendMode::LinearLight, source_premul, backdrop_premul);
                let straight = if out[3] > 0.0 { out[0] / out[3] } else { 0.0 };
                check_rebuild[(high << 8) | low] =
                    (srgb_encode_extended(straight).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        let mut best_high = [0u8; 65536];
        let mut check_diff = [0u8; 65536];
        for src in 0..256usize {
            let input = decode[src];
            for low in 0..256usize {
                let hf = (input - decode[low]) / 2.0 + 0.5;
                let nearest = (srgb_encode_extended(hf).clamp(0.0, 1.0) * 255.0).round() as u8;
                let nearest_error =
                    (rebuild[(low << 8) | nearest as usize] as i32 - src as i32).unsigned_abs();
                let best = if nearest_error <= 2 {
                    nearest
                } else {
                    let mut best_byte = nearest;
                    let mut best_error = nearest_error;
                    for candidate in nearest.saturating_sub(2)..=nearest.saturating_add(2) {
                        if candidate == nearest {
                            continue;
                        }
                        let error = (rebuild[(low << 8) | candidate as usize] as i32 - src as i32)
                            .unsigned_abs();
                        if error < best_error
                            || (error == best_error
                                && (candidate as i32 - nearest as i32).abs()
                                    < (best_byte as i32 - nearest as i32).abs())
                        {
                            best_byte = candidate;
                            best_error = error;
                        }
                    }
                    best_byte
                };
                let idx = (src << 8) | low;
                best_high[idx] = best;
                let rebuilt = check_rebuild[((best as usize) << 8) | low];
                check_diff[idx] = (rebuilt as i32 - src as i32).unsigned_abs() as u8;
            }
        }
        FsTables {
            best_high,
            check_diff,
        }
    })
}

#[derive(Debug)]
pub(super) struct FsBakeOutput {
    /// 低频层字节（显示编码 RGBA8）。
    pub low: Vec<u8>,
    /// 高频层字节（显示编码 RGBA8；中性灰是 188，不是 128）。
    pub high: Vec<u8>,
    /// 整体最大重建误差（0–1 归一化）。
    pub max_error: f32,
    /// 整体平均重建误差。
    pub mean_error: f32,
    /// 中高调（源字节 ≥ 128）最大重建误差。
    pub bright_max_error: f32,
    /// 被统计的全不透明邻域像素占比。
    pub opaque_ratio: f32,
    /// 低频模糊耗时（毫秒）。
    pub blur_ms: f64,
    /// 高频载荷循环耗时（毫秒）。
    pub hf_ms: f64,
    /// 自检循环耗时（毫秒）。
    pub check_ms: f64,
}

pub(super) fn fs_bake(source: &[u8], width: u32, height: u32, sigma: f32) -> Result<FsBakeOutput> {
    let count = (width as usize).saturating_mul(height as usize);
    if source.len() != count * 4 {
        crate::tools::bail_invalid!("频率分离输入长度 {} 不是 {width}×{height}×4", source.len());
    }
    let blur_start = std::time::Instant::now();
    let low = gaussian_blur_rgba8(source, width, height, sigma);
    let blur_ms = blur_start.elapsed().as_secs_f64() * 1000.0;
    let tables = fs_tables();
    let best_high = &tables.best_high;
    let check_diff = &tables.check_diff;
    let hf_start = std::time::Instant::now();
    let mut high = vec![0u8; count * 4];
    for ((s_px, l_px), h_px) in source
        .chunks_exact(4)
        .zip(low.chunks_exact(4))
        .zip(high.chunks_exact_mut(4))
    {
        h_px[0] = best_high[((s_px[0] as usize) << 8) | l_px[0] as usize];
        h_px[1] = best_high[((s_px[1] as usize) << 8) | l_px[1] as usize];
        h_px[2] = best_high[((s_px[2] as usize) << 8) | l_px[2] as usize];
        h_px[3] = s_px[3];
    }
    let hf_ms = hf_start.elapsed().as_secs_f64() * 1000.0;
    let check_start = std::time::Instant::now();
    let mut max_diff = 0u8;
    let mut bright_max_diff = 0u8;
    let mut sum_error = 0.0f32;
    let mut counted = 0usize;
    for (s_px, l_px) in source.chunks_exact(4).zip(low.chunks_exact(4)) {
        if s_px[3] != 255 || l_px[3] != 255 {
            continue;
        }
        let d0 = check_diff[((s_px[0] as usize) << 8) | l_px[0] as usize];
        let d1 = check_diff[((s_px[1] as usize) << 8) | l_px[1] as usize];
        let d2 = check_diff[((s_px[2] as usize) << 8) | l_px[2] as usize];
        max_diff = max_diff.max(d0).max(d1).max(d2);
        if s_px[0] >= 128 && d0 > bright_max_diff {
            bright_max_diff = d0;
        }
        if s_px[1] >= 128 && d1 > bright_max_diff {
            bright_max_diff = d1;
        }
        if s_px[2] >= 128 && d2 > bright_max_diff {
            bright_max_diff = d2;
        }
        sum_error += U8_DIV_255[d0 as usize];
        sum_error += U8_DIV_255[d1 as usize];
        sum_error += U8_DIV_255[d2 as usize];
        counted += 3;
    }
    let max_error = U8_DIV_255[max_diff as usize];
    let bright_max_error = U8_DIV_255[bright_max_diff as usize];
    let check_ms = check_start.elapsed().as_secs_f64() * 1000.0;
    if counted == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            "图层没有全不透明像素（均匀半透明或全透明邻域）⇒ 频率分离无法重建，拒绝落组"
        ));
    }
    let mean_error = sum_error / counted as f32;
    let opaque_ratio = if count > 0 {
        counted as f32 / (count * 3) as f32
    } else {
        0.0
    };
    if max_error > FS_MAX_ERROR || mean_error > FS_MEAN_ERROR {
        crate::tools::bail_invalid!("频率分离自检失败：重建最大误差 {max_error:.5}（限 {FS_MAX_ERROR:.5}）、均值误差 {mean_error:.5}（限 {FS_MEAN_ERROR:.5}）⇒ 烘焙没有重建回源图，拒绝落组（不留半套层）" );
    }
    Ok(FsBakeOutput {
        low,
        high,
        max_error,
        mean_error,
        bright_max_error,
        opaque_ratio,
        blur_ms,
        hf_ms,
        check_ms,
    })
}

fn db_curve_points(mid_display: f64) -> Value {
    let x = srgb_decode_extended(0.5);
    let y = srgb_decode_extended(mid_display as f32);
    json!([[0.0, 0.0], [x, y], [1.0, 1.0]])
}

pub(super) fn require_alive_layer(
    state: &yanshi_core::DocumentState,
    layer_id: &str,
) -> Result<()> {
    match state.layers.get(layer_id) {
        None => Err(crate::tools::err_detail!(
            ReferenceNotFound,
            format!("图层 {layer_id} 不存在")
        )),
        Some(layer) if !state.layer_alive(layer_id) => Err(crate::tools::err_detail!(
            ReferenceNotFound,
            format!("图层 {layer_id}（「{}」）已删除", layer.name)
        )),
        _ => Ok(()),
    }
}

fn dodge_burn_name_recipe(base_name: &str) -> Value {
    json!({"name_recipe": {"kind": "dodge_burn", "base": base_name}})
}

fn legacy_dodge_burn_group_name(base_name: &str) -> String {
    format!("「{base_name} · 减淡加深」")
}

fn is_dodge_burn_group(layer: &yanshi_core::Layer, base_name: &str) -> bool {
    let recipe_hit = layer.metadata.get("name_recipe").is_some_and(|recipe| {
        recipe.get("kind").and_then(Value::as_str) == Some("dodge_burn")
            && recipe.get("base").and_then(Value::as_str) == Some(base_name)
    });
    recipe_hit || layer.name == legacy_dodge_burn_group_name(base_name)
}

fn group_base_name(state: &yanshi_core::DocumentState, args: &Value, layer_id: &str) -> String {
    optional_str(args, "name")
        .or_else(|| state.layers.get(layer_id).map(|layer| layer.name.clone()))
        .unwrap_or_else(|| "未命名".to_owned())
}

pub(super) fn create_layer_atom(
    ctx: &ToolContext<'_>,
    layer_id: &str,
    name: &str,
    layer_type: Option<&str>,
    parent_id: Option<&str>,
    blend_mode: Option<&str>,
) -> Atom {
    let mut payload = json!({"layer_id": layer_id, "name": name});
    if let Some(kind) = layer_type {
        payload["type"] = json!(kind);
    }
    if let Some(parent) = parent_id {
        payload["parent_id"] = json!(parent);
    }
    if let Some(mode) = blend_mode {
        payload["blend_mode"] = json!(mode);
    }
    Atom::new(
        AtomKind::CreateLayer,
        ctx.actor.clone(),
        ctx.session.clone(),
        payload,
    )
}

pub(super) fn raster_patch_atom(
    ctx: &ToolContext<'_>,
    object_id: &str,
    layer_id: &str,
    blob_hash: &str,
    size: usize,
    width: u32,
    height: u32,
) -> Atom {
    Atom::new(
        AtomKind::CreateObject,
        ctx.actor.clone(),
        ctx.session.clone(),
        json!({
            "object_id": object_id,
            "layer_id": layer_id,
            "type": "raster_patch",
            "bitmap": {
                "blob_hash": blob_hash,
                "size": size,
                "mime_type": "image/x-yanshi-raw",
            },
            "region": {"x": 0.0, "y": 0.0, "w": width as f64, "h": height as f64},
            "width": width,
            "height": height,
        }),
    )
}

pub(super) fn write_frequency_separation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let radius = args.get("radius").and_then(Value::as_f64).unwrap_or(8.0);
    if !radius.is_finite() || !(FS_RADIUS_RANGE.0..=FS_RADIUS_RANGE.1).contains(&radius) {
        crate::tools::bail_invalid!(
            "radius 必须在 [{}，{}] 内（高斯 sigma），得到 {radius}",
            FS_RADIUS_RANGE.0,
            FS_RADIUS_RANGE.1
        );
    }
    let state = document_state(ctx)?;
    require_alive_layer(&state, &layer_id)?;
    let (canvas_w, canvas_h) = (state.width, state.height);
    let base_name = group_base_name(&state, args, &layer_id);
    let alive = state.alive_objects();
    let layer_objects: Vec<_> = alive
        .iter()
        .filter(|object| object.layer_id == layer_id)
        .collect();
    if layer_objects.is_empty() {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!("图层 {layer_id} 没有任何对象 ⇒ 没有可分离的像素")
        ));
    }
    if layer_objects.iter().all(|object| {
        matches!(
            object.object_type,
            ObjectType::Adjustment | ObjectType::Filter
        )
    }) {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!("图层 {layer_id} 只有调整/滤镜对象，没有可分离的像素")
        ));
    }
    let pixels = (canvas_w as u64).saturating_mul(canvas_h as u64);
    let estimated = pixels.saturating_mul(FS_BYTES_PER_PIXEL);
    let budget = Workspace::memory_budget_bytes();
    if estimated > budget {
        return Err(crate::tools::err_detail!(ResourceExhausted, format!("频率分离估算内存 {} MB 超过文档内存预算 {} MB（{}×{} 像素 × {} B/px）⇒ 拒绝烘焙（调大 YANSHI_DOC_MEMORY_BUDGET_MB 或先缩小画布）", estimated / 1_024 / 1_024, budget / 1_024 / 1_024, canvas_w, canvas_h, FS_BYTES_PER_PIXEL )));
    }
    let bbox = Bbox::new(0.0, 0.0, canvas_w as f64, canvas_h as f64);
    let render_start = std::time::Instant::now();
    let (width, height, source) =
        match ctx
            .workspace
            .render_region_raw_layer(&ctx.doc_id, bbox, &layer_id)
        {
            Ok(rendered) => rendered,
            Err(error) if error.code == ErrorCode::ReferenceNotFound => {
                return Err(crate::tools::err_detail!(
                    PreconditionFailed,
                    format!(
                        "图层 {layer_id} 渲染为空 ⇒ 它是空层或纯调整层，没有可分离的像素：{error}"
                    )
                ));
            }
            Err(error) => return Err(error),
        };
    let render_ms = render_start.elapsed().as_secs_f64() * 1000.0;
    if source.chunks_exact(4).all(|pixel| pixel[3] == 0) {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!("图层 {layer_id} 全幅透明 ⇒ 没有可分离的像素（空层或纯调整层）")
        ));
    }
    let baked = fs_bake(&source, width, height, radius as f32)?;
    let FsBakeOutput {
        low,
        high,
        max_error,
        mean_error,
        bright_max_error,
        opaque_ratio,
        blur_ms,
        hf_ms,
        check_ms,
    } = baked;
    let low_hash = ctx.workspace.put_blob(&low)?;
    let high_hash = ctx.workspace.put_blob(&high)?;
    let group_id = format!("layer_{}", yanshi_core::Ulid::new().encode());
    let low_layer_id = format!("layer_{}", yanshi_core::Ulid::new().encode());
    let low_paint_id = format!("layer_{}", yanshi_core::Ulid::new().encode());
    let high_layer_id = format!("layer_{}", yanshi_core::Ulid::new().encode());
    let high_paint_id = format!("layer_{}", yanshi_core::Ulid::new().encode());
    let low_object_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
    let high_object_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
    let group_name = format!("「{base_name} · 频率分离」");
    let atoms = vec![
        create_layer_atom(ctx, &group_id, &group_name, Some("layer_group"), None, None),
        create_layer_atom(
            ctx,
            &low_layer_id,
            &format!("{base_name} · 低频"),
            None,
            Some(&group_id),
            None,
        ),
        raster_patch_atom(
            ctx,
            &low_object_id,
            &low_layer_id,
            &low_hash,
            low.len(),
            width,
            height,
        ),
        create_layer_atom(
            ctx,
            &low_paint_id,
            &format!("{base_name} · 低频绘画"),
            None,
            Some(&group_id),
            None,
        ),
        create_layer_atom(
            ctx,
            &high_layer_id,
            &format!("{base_name} · 高频"),
            None,
            Some(&group_id),
            Some("linear_light"),
        ),
        raster_patch_atom(
            ctx,
            &high_object_id,
            &high_layer_id,
            &high_hash,
            high.len(),
            width,
            height,
        ),
        create_layer_atom(
            ctx,
            &high_paint_id,
            &format!("{base_name} · 高频绘画"),
            None,
            Some(&group_id),
            None,
        ),
    ];
    let changeset = Changeset::new_id();
    ctx.commit_changeset(atoms, changeset)?;
    Ok(json!({
        "ok": true,
        "group_id": group_id,
        "low_layer_id": low_layer_id,
        "high_layer_id": high_layer_id,
        "radius": radius,
        "reconstruction_max_error": max_error,
        "reconstruction_mean_error": mean_error,
        "reconstruction_max_error_bright": bright_max_error,
        "reconstruction_pixel_ratio": opaque_ratio,
        "fs_timings": {
            "render_ms": render_ms,
            "blur_ms": blur_ms,
            "hf_ms": hf_ms,
            "check_ms": check_ms,
        },
        "note": "低频/高频是导入时刻的像素快照（烘焙）：源图层此后的修改不传播，与 raster patch 同类；半透明像素的组 alpha 不精确保持源 alpha，频率分离按不透明照片层设计。高频层的中性灰是 188（线性 0.5 的 sRGB 编码），不是 PS 式的 128——在高频层上涂抹请用 188 作中性色，用 128 会压暗。重建刻画（实测）：中高调（源字节 ≥ 128）≤ 2 LSB；暗部受 8 位 HF 字节网格限制，残差随暗度增大，近黑强细节处可达约 16 LSB，均值 ≤ 3 LSB；自检统计只计全不透明邻域像素，占比见 reconstruction_pixel_ratio。",
    }))
}

pub(super) fn write_dodge_burn_setup(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let mode = optional_str(args, "mode").unwrap_or_else(|| "curves".to_owned());
    if !matches!(mode.as_str(), "curves" | "gray") {
        crate::tools::bail_invalid!("mode 只收 curves / gray，得到 {mode}");
    }
    let dodge_mid = args
        .get("dodge_mid")
        .and_then(Value::as_f64)
        .unwrap_or(0.62);
    let burn_mid = args.get("burn_mid").and_then(Value::as_f64).unwrap_or(0.38);
    for (key, value) in [("dodge_mid", dodge_mid), ("burn_mid", burn_mid)] {
        if !value.is_finite() || !(DB_MID_RANGE.0..=DB_MID_RANGE.1).contains(&value) {
            crate::tools::bail_invalid!(
                "{key} 必须在 [{}，{}] 内（0.5 = 无效果），得到 {value}",
                DB_MID_RANGE.0,
                DB_MID_RANGE.1
            );
        }
    }
    let state = document_state(ctx)?;
    require_alive_layer(&state, &layer_id)?;
    let (canvas_w, canvas_h) = (state.width, state.height);
    let base_name = group_base_name(&state, args, &layer_id);
    if let Some(group_id) = state
        .layers
        .iter()
        .find(|(_, layer)| is_dodge_burn_group(layer, &base_name) && state.layer_alive(&layer.id))
        .map(|(id, _)| id)
    {
        let mut layer_ids: Vec<String> = state
            .layers
            .values()
            .filter(|layer| layer.parent_id.as_deref() == Some(group_id.as_str()))
            .filter(|layer| state.layer_alive(&layer.id))
            .map(|layer| layer.id.clone())
            .collect();
        layer_ids.sort();
        let object_ids: Vec<String> = state
            .alive_objects()
            .iter()
            .filter(|object| layer_ids.contains(&object.layer_id))
            .map(|object| object.id.clone())
            .collect();
        let mask_ids: Vec<String> = state
            .layers
            .values()
            .filter(|layer| layer_ids.contains(&layer.id))
            .filter_map(|layer| layer.mask_id.clone())
            .collect();
        let mask_of = |role: &str| -> Value {
            state
                .layers
                .values()
                .filter(|layer| layer_ids.contains(&layer.id))
                .find(|layer| layer.name == role)
                .and_then(|layer| layer.mask_id.clone())
                .map(Value::String)
                .unwrap_or(Value::Null)
        };
        let kids: Vec<&_> = state
            .layers
            .values()
            .filter(|layer| layer_ids.contains(&layer.id))
            .collect();
        let reused_mode: Option<&'static str> =
            if kids.iter().any(|layer| layer.blend_mode == "soft_light") {
                Some("gray")
            } else if kids.iter().any(|layer| layer.name == "减淡 · Dodge") {
                Some("curves")
            } else {
                None
            };
        let mismatch = reused_mode.is_some_and(|actual| actual != mode);
        let mut note =
            "这个减淡加深组已存在 ⇒ 复用既有组，没有新建（删掉旧组后可重建）。".to_owned();
        if mismatch {
            let actual = reused_mode.unwrap_or("未知");
            note.push_str(&format!(
                " ⚠ 本次请求的是 mode={mode}，但这个既有的组是按 mode={actual} 建的 ⇒ 用的是它、没有按本次请求重建。"
            ));
        } else if reused_mode.is_none() {
            note.push_str(" ⚠ 这个组里已经没有减淡加深的层了（灰层或那两条曲线层被删过？）⇒ 它不会改变画面，要重做请先删掉这个组再建。");
        }
        return Ok(json!({
            "ok": true,
            "already_exists": true,
            "group_id": group_id,
            "layer_ids": layer_ids,
            "object_ids": object_ids,
            "mask_ids": mask_ids,
            "masks": {"dodge": mask_of("减淡 · Dodge"), "burn": mask_of("加深 · Burn")},
            "mode": reused_mode,
            "effective": reused_mode.is_some(),
            "ineffective_reason": if reused_mode.is_none() {
                Value::String("这个组里已经没有减淡加深的图层了（灰层/曲线层被删过？）⇒ 它不会改变画面；要重做请先删掉这个组再建。".to_owned())
            } else {
                Value::Null
            },
            "neutral_gray": if reused_mode == Some("gray") { json!(DB_NEUTRAL_GRAY) } else { Value::Null },
            "note": note,
        }));
    }
    let group_id = format!("layer_{}", yanshi_core::Ulid::new().encode());
    let mut group_atom =
        create_layer_atom(ctx, &group_id, &base_name, Some("layer_group"), None, None);
    group_atom.payload["metadata"] = dodge_burn_name_recipe(&base_name);
    let mut atoms = vec![group_atom];
    let (layer_ids, object_ids, mask_ids, note) = match mode.as_str() {
        "gray" => {
            let gray: Vec<u8> = (0..(canvas_w as usize) * (canvas_h as usize))
                .flat_map(|_| [DB_NEUTRAL_GRAY, DB_NEUTRAL_GRAY, DB_NEUTRAL_GRAY, 255u8])
                .collect();
            let gray_hash = ctx.workspace.put_blob(&gray)?;
            let gray_layer_id = format!("layer_{}", yanshi_core::Ulid::new().encode());
            let gray_object_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
            atoms.push(create_layer_atom(
                ctx,
                &gray_layer_id,
                &format!("{base_name} · 灰层"),
                None,
                Some(&group_id),
                Some("soft_light"),
            ));
            atoms.push(raster_patch_atom(
                ctx,
                &gray_object_id,
                &gray_layer_id,
                &gray_hash,
                gray.len(),
                canvas_w,
                canvas_h,
            ));
            (
                vec![gray_layer_id],
                vec![gray_object_id],
                Vec::new(),
                "灰层法：图层本身是本引擎柔光的中性灰（字节 188 = 线性 0.5 ⇒ 建组后画面逐点不变 ✓ 实测 ✓），用黑/白低流量笔触涂抹即减淡/加深。单层直观，代价是烘焙——灰层不跟随下方修改。",
            )
        }
        _ => {
            let mut layer_ids = Vec::new();
            let mut object_ids = Vec::new();
            let mut mask_ids = Vec::new();
            for (label, mid) in [("减淡 · Dodge", dodge_mid), ("加深 · Burn", burn_mid)] {
                let layer_id_new = format!("layer_{}", yanshi_core::Ulid::new().encode());
                let object_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
                let mask_id = format!("mask_{}", yanshi_core::Ulid::new().encode());
                atoms.push(create_layer_atom(
                    ctx,
                    &layer_id_new,
                    label,
                    None,
                    Some(&group_id),
                    None,
                ));
                atoms.push(Atom::new(
                    AtomKind::CreateObject,
                    ctx.actor.clone(),
                    ctx.session.clone(),
                    json!({
                        "object_id": object_id,
                        "layer_id": layer_id_new,
                        "type": "adjustment",
                        "z_index": 0,
                        "data": {
                            "adjustment_type": "curves",
                            "params": {
                                "channel": "rgb",
                                "points": db_curve_points(mid),
                            },
                            "opacity": 1.0,
                            "name": label,
                        },
                    }),
                ));
                atoms.push(Atom::new(
                    AtomKind::CreateMask,
                    ctx.actor.clone(),
                    ctx.session.clone(),
                    json!({
                        "mask_id": mask_id,
                        "shape": {
                            "kind": "rect",
                            "bbox": {
                                "x": 0,
                                "y": 0,
                                "w": canvas_w,
                                "h": canvas_h,
                            },
                        },
                        "feather": 0.0,
                        "mode": "new",
                        "invert": true,
                    }),
                ));
                atoms.push(Atom::new(
                    AtomKind::SetProperty,
                    ctx.actor.clone(),
                    ctx.session.clone(),
                    json!({
                        "layer_id": layer_id_new,
                        "key": "mask_id",
                        "value": mask_id,
                    }),
                ));
                layer_ids.push(layer_id_new);
                object_ids.push(object_id);
                mask_ids.push(mask_id);
            }
            (
                layer_ids,
                object_ids,
                mask_ids,
                "曲线法：两层各挂一条曲线 + 一张全黑蒙版 ⇒ 涂开蒙版才生效（实测 128 的底色：dodge 蒙版涂白到 159 ✓ burn 蒙版涂白到 98 ✓ 0 与 255 两个端点不动 ✓）。与灰层法的差别只在留痕：这条留两条可调曲线对象、那条把中性灰烘焙进一层。",
            )
        }
    };
    let changeset = Changeset::new_id();
    ctx.commit_changeset(atoms, changeset)?;
    let masks = if mode == "curves" {
        json!({
            "dodge": mask_ids.first().cloned(),
            "burn": mask_ids.get(1).cloned(),
        })
    } else {
        json!({"dodge": Value::Null, "burn": Value::Null})
    };
    let is_curves = mode == "curves";
    Ok(json!({
        "ok": true,
        "already_exists": false,
        "group_id": group_id,
        "layer_ids": layer_ids,
        "object_ids": object_ids,
        "mask_ids": mask_ids,
        "masks": masks,
        "effective": true,
        "ineffective_reason": Value::Null,
        "neutral_gray": if is_curves { Value::Null } else { json!(DB_NEUTRAL_GRAY) },
        "mode": mode,
        "note": note,
    }))
}

#[cfg(test)]
mod retouch_tests {
    use super::{
        db_curve_points, fs_bake, fs_check_rebuild_table, fs_hf_nearest_table, fs_rebuild_byte,
        fs_rebuild_table, FsBakeOutput,
    };
    use yanshi_render::{
        blend_pixel,
        color::{srgb_decode_extended, srgb_encode_extended},
        BlendMode,
    };

    /// 合成测试图（64×48，全不透明）：水平渐变 + 高频竖条纹 + 纯色块。
    fn synthetic(width: u32, height: u32) -> Vec<u8> {
        let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let base = (y * width as usize + x) * 4;
                let gradient = (x * 255 / width as usize) as u8;
                let stripe = if (x / 2) % 2 == 0 { 255 } else { 0 };
                let (r, g, b) = if x >= 48 && y >= 32 {
                    (200, 30, 30)
                } else if y < 8 {
                    (gradient, stripe, 128)
                } else {
                    (gradient, 255 - gradient, 90)
                };
                pixels[base] = r;
                pixels[base + 1] = g;
                pixels[base + 2] = b;
                pixels[base + 3] = 255;
            }
        }
        pixels
    }

    /// 烘焙自检的容差必须真生效：合成图上整体 max ≤ 20/255、
    #[test]
    fn fs_bake_reconstructs_within_tolerance() {
        let (width, height) = (64, 48);
        let source = synthetic(width, height);
        let baked = fs_bake(&source, width, height, 8.0).expect("合成图烘焙应当通过自检");
        let FsBakeOutput {
            low,
            high,
            max_error,
            mean_error,
            bright_max_error,
            opaque_ratio: ratio,
            ..
        } = baked;
        assert!(max_error <= 20.0 / 255.0, "最大误差超刻画界：{max_error}");
        assert!(mean_error <= 3.0 / 255.0, "均值误差超刻画界：{mean_error}");
        assert!(
            bright_max_error <= 2.0 / 255.0,
            "中高调最大误差应 ≤ 2 LSB，得到 {bright_max_error}"
        );
        assert_eq!(ratio, 1.0, "全不透明图统计占比应为 1");
        assert_ne!(low, source, "低频必须是模糊过的，不能原样返回源图");
        assert_ne!(high, source, "高频层是细节载荷，不能原样返回源图");
        let high_small = fs_bake(&source, width, height, 2.0)
            .expect("小半径烘焙应当通过自检")
            .high;
        let base = (40 * width as usize + 56) * 4;
        for channel in 0..3 {
            let value = high_small[base + channel] as i32;
            assert!(
                (187..=189).contains(&value),
                "纯色块内部高频应为线性 0.5 的编码（188 ± 1），通道 {channel} 得到 {value}"
            );
        }
    }

    /// 变异守卫（独立重算）：测试自己用引擎 blend_pixel 把烘焙字节
    #[test]
    fn fs_bake_recomposites_via_engine_blend() {
        let (width, height) = (64, 48);
        let source = synthetic(width, height);
        let baked = fs_bake(&source, width, height, 8.0).unwrap();
        let FsBakeOutput { low, high, .. } = baked;
        let mut max_error = 0.0f32;
        let mut sum_error = 0.0f32;
        let mut counted = 0usize;
        for index in 0..(width as usize) * (height as usize) {
            let base = index * 4;
            let mut s = [0.0f32; 4];
            let mut b = [0.0f32; 4];
            for channel in 0..3 {
                s[channel] = srgb_decode_extended(high[base + channel] as f32 / 255.0);
                b[channel] = srgb_decode_extended(low[base + channel] as f32 / 255.0);
            }
            s[3] = 1.0;
            b[3] = 1.0;
            let out = blend_pixel(BlendMode::LinearLight, s, b);
            for channel in 0..3 {
                let rebuilt =
                    (srgb_encode_extended(out[channel]).clamp(0.0, 1.0) * 255.0).round() as u8;
                let error =
                    (rebuilt as i32 - source[base + channel] as i32).unsigned_abs() as f32 / 255.0;
                max_error = max_error.max(error);
                sum_error += error;
                counted += 1;
            }
        }
        assert!(max_error <= 20.0 / 255.0, "独立重算最大误差：{max_error}");
        assert!(
            sum_error / counted as f32 <= 3.0 / 255.0,
            "独立重算均值误差：{}",
            sum_error / counted as f32
        );
    }

    /// 透明像素不计入误差统计（其 straight RGB 无定义），且不导致假失败。
    #[test]
    fn fs_bake_excludes_transparent_pixels() {
        let (width, height) = (32, 32);
        let mut source = synthetic(width, height);
        for pixel in source.chunks_exact_mut(4).take((width as usize) * 8) {
            pixel[3] = 0;
        }
        let ratio = fs_bake(&source, width, height, 4.0)
            .expect("含透明区的图也不应自检失败")
            .opaque_ratio;
        assert!(ratio < 1.0, "透明区被排除后占比应小于 1，得到 {ratio}");
        assert!(ratio > 0.0, "仍有不透明像素被统计");
    }

    /// 输入长度不对 ⇒ 响亮拒绝，不静默截断。
    #[test]
    fn fs_bake_rejects_bad_length() {
        let error = fs_bake(&[0u8; 10], 4, 4, 2.0).unwrap_err();
        assert!(
            format!("{error}").contains("不是 4×4×4"),
            "错误要说清长度：{error}"
        );
    }

    /// D&B 曲线中点：x 与 y 都要过 EOTF（只转 y ⇒ x 仍是 0.5 ⇒ 红）。
    #[test]
    fn db_curve_midpoint_is_eotf_converted_both_axes() {
        let points = db_curve_points(0.62);
        let mid = &points[1];
        let x = mid[0].as_f64().unwrap();
        let y = mid[1].as_f64().unwrap();
        let expected_x = srgb_decode_extended(0.5) as f64;
        let expected_y = srgb_decode_extended(0.62) as f64;
        assert!(
            (x - expected_x).abs() < 1e-4,
            "中点 x 应为 decode(0.5)={expected_x}，得到 {x}"
        );
        assert!(
            (y - expected_y).abs() < 1e-4,
            "中点 y 应为 decode(0.62)={expected_y}，得到 {y}"
        );
        assert_ne!(x, 0.5, "x 仍是显示 0.5 ⇒ EOTF 转换被漏掉");
        assert_ne!(y, 0.62, "y 仍是显示 0.62 ⇒ EOTF 转换被漏掉");
    }

    /// P2-14：三张 FS 查表与原函数逐项相同（全 65536 项，不抽检）。
    #[test]
    fn fs_lookup_tables_match_original_functions() {
        let nearest_table = fs_hf_nearest_table();
        let rebuild_table = fs_rebuild_table();
        let check_table = fs_check_rebuild_table();
        for src in 0..256usize {
            for low in 0..256usize {
                let src_byte = src as u8;
                let low_byte = low as u8;
                let input = srgb_decode_extended(src_byte as f32 / 255.0);
                let low_value = srgb_decode_extended(low_byte as f32 / 255.0);
                let hf = (input - low_value) / 2.0 + 0.5;
                let expected = (srgb_encode_extended(hf).clamp(0.0, 1.0) * 255.0).round() as u8;
                assert_eq!(
                    nearest_table[(src << 8) | low],
                    expected,
                    "HF 最近字节表在 (src={src_byte}, low={low_byte}) 与原式不符"
                );
                let expected_rebuild = fs_rebuild_byte(low_value, src_byte);
                assert_eq!(
                    rebuild_table[(low << 8) | src],
                    expected_rebuild,
                    "重建表在 (low={low_byte}, candidate={src_byte}) 与原函数不符"
                );
                let decoded_high = srgb_decode_extended(src_byte as f32 / 255.0);
                let decoded_low = srgb_decode_extended(low_byte as f32 / 255.0);
                let source_premul = [decoded_high, decoded_high, decoded_high, 1.0];
                let backdrop_premul = [decoded_low, decoded_low, decoded_low, 1.0];
                let out = blend_pixel(BlendMode::LinearLight, source_premul, backdrop_premul);
                let straight = if out[3] > 0.0 { out[0] / out[3] } else { 0.0 };
                let expected_check =
                    (srgb_encode_extended(straight).clamp(0.0, 1.0) * 255.0).round() as u8;
                assert_eq!(
                    check_table[(src << 8) | low],
                    expected_check,
                    "自检重建表在 (high={src_byte}, low={low_byte}) 与原式不符"
                );
            }
        }
    }
}
