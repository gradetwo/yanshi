//! 国画水墨物理引擎 V4 MCP 工具桥接层：
//! - `dip_ink`（写入 `AtomKind::DipInk`，支持确定性重放与 `undo_last` 回滚）
//! - `apply_alum`（写入 `AtomKind::ApplyAlum`，涂布不可见胶矾防渗留白掩码）
//! - `brush_stroke` V4 物理路径（`bristle_physics: true` / `use_reservoir: true` / `medium_channel: "alum"`）

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};
use yanshi_core::{AtomKind, ErrorCode, ErrorContext, YanshiError};
use yanshi_ink_physics::bristle3d::{
    CornerStyle, CunCaConfig, CunCaLateralFade, CunCaStyle, EntryStyle, ExitStyle,
    InkLoadDirection, NibOrientation, StrokeSamplePoint, TipSide,
};
use yanshi_ink_physics::pigment_alum::PigmentPhysicsSpec;
use yanshi_ink_physics::reservoir::{BrushReservoirState, DipInkParams};
use yanshi_ink_physics::tile_field::PixelRect;
use yanshi_ink_physics::two_phase_fluid::AdvectionMode;
use yanshi_ink_physics::wash_patch::{
    estimate_polygon_flow_axis_deg, InkWashPatchRequest, WashPatchGradient,
};
use yanshi_ink_physics::xuan_substrate::{InkGlueKind, XuanPaperKind};
use yanshi_ink_physics::{
    compute_delta_metrics_patch, compute_delta_metrics_stroke, InkPhysicsWorld, InkStrokeRequest,
};

use super::*;

const MAX_CACHED_PHYSICS_DOCS: usize = 8;
static PHYSICS_CACHE_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_physics_cache_tick() -> u64 {
    PHYSICS_CACHE_TICK.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

struct CachedPhysicsDoc {
    /// 最近同步时的活跃原子序列指纹（一旦发生 `undo_last` / `Revert` / `Reapply`，指纹即变并自动重建）。
    active_fingerprint: u64,
    last_used_tick: u64,
    world: InkPhysicsWorld,
}

fn physics_worlds() -> &'static Mutex<HashMap<String, CachedPhysicsDoc>> {
    static WORLDS: OnceLock<Mutex<HashMap<String, CachedPhysicsDoc>>> = OnceLock::new();
    WORLDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn evict_physics_worlds_if_needed(map: &mut HashMap<String, CachedPhysicsDoc>, keep_key: &str) {
    while map.len() >= MAX_CACHED_PHYSICS_DOCS {
        let Some(oldest_key) = map
            .iter()
            .filter(|(k, _)| k.as_str() != keep_key)
            .min_by_key(|(_, v)| v.last_used_tick)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        map.remove(&oldest_key);
    }
}

fn hash_doc_seed(doc_id: &str) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for b in doc_id.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// 扫描文档原子日志，提取当前未被撤销的 `DipInk` / `ApplyAlum` 活跃原子列表与指纹。
fn active_v4_fingerprint(ctx: &ToolContext<'_>) -> u64 {
    let Some(doc) = ctx.workspace.document(&ctx.doc_id) else {
        return 0;
    };
    let atoms = doc.log().atoms();
    let has_suppressors = atoms
        .iter()
        .any(|a| matches!(a.kind, AtomKind::Revert | AtomKind::Reapply));
    let suppressed = if has_suppressors {
        Some(yanshi_core::fold::compute_suppressed(atoms))
    } else {
        None
    };
    let mut fp = 0x9E37_79B9_7F4A_7C15u64;
    // 混入文档根原子 ULID，彻底杜绝复用栈/堆地址的独立 Workspace 同 doc_id 串台复用脏物理世界
    if let Some(root) = atoms.first() {
        for b in root.id.as_bytes() {
            fp ^= u64::from(*b).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            fp = fp.rotate_left(11).wrapping_add(0x94D0_49BB_1331_11EB);
        }
    }
    for atom in atoms {
        if suppressed.as_ref().is_some_and(|s| s.contains(&atom.id)) {
            continue;
        }
        if matches!(atom.kind, AtomKind::DipInk | AtomKind::ApplyAlum) {
            fp ^= atom.seq.wrapping_mul(0x517C_C1B7_2722_0A95);
            fp = fp.rotate_left(13).wrapping_add(1);
        } else if atom.kind == AtomKind::ImportImage
            && atom
                .payload
                .get("source")
                .is_some_and(|st| {
                    st.get("v4_physics_reservoir_slot").is_some()
                        || st.get("v4_physics_stroke").is_some()
                })
        {
            fp ^= atom.seq.wrapping_mul(0x94D0_49BB_1331_11EB);
            fp = fp.rotate_left(7).wrapping_add(3);
        }
    }
    fp
}

fn active_v4_atoms(ctx: &ToolContext<'_>) -> (u64, Vec<(u64, AtomKind, Value)>) {
    let Some(doc) = ctx.workspace.document(&ctx.doc_id) else {
        return (0, Vec::new());
    };
    let atoms = doc.log().atoms();
    let suppressed = yanshi_core::fold::compute_suppressed(atoms);
    let mut fp = 0x9E37_79B9_7F4A_7C15u64;
    if let Some(root) = atoms.first() {
        for b in root.id.as_bytes() {
            fp ^= u64::from(*b).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            fp = fp.rotate_left(11).wrapping_add(0x94D0_49BB_1331_11EB);
        }
    }
    let mut out = Vec::new();
    for atom in atoms {
        if suppressed.contains(&atom.id) {
            continue;
        }
        if matches!(atom.kind, AtomKind::DipInk | AtomKind::ApplyAlum) {
            fp ^= atom.seq.wrapping_mul(0x517C_C1B7_2722_0A95);
            fp = fp.rotate_left(13).wrapping_add(1);
            out.push((atom.seq, atom.kind, atom.payload.clone()));
        } else if atom.kind == AtomKind::ImportImage
            && atom
                .payload
                .get("source")
                .is_some_and(|st| {
                    st.get("v4_physics_reservoir_slot").is_some()
                        || st.get("v4_physics_stroke").is_some()
                })
        {
            fp ^= atom.seq.wrapping_mul(0x94D0_49BB_1331_11EB);
            fp = fp.rotate_left(7).wrapping_add(3);
            out.push((atom.seq, atom.kind, atom.payload.clone()));
        }
    }
    (fp, out)
}

fn parse_rgb_value(v: Option<&Value>, fallback: [u8; 3]) -> [u8; 3] {
    v.and_then(|c| brush_color_to_srgb_bytes_with_space(c, None).ok())
        .unwrap_or(fallback)
}

pub(super) fn parse_dip_ink_params(args: &Value) -> DipInkParams {
    let tip_rgb = parse_rgb_value(
        args.get("tip_color").or_else(|| args.get("color")),
        [14, 13, 12],
    );
    let belly_rgb = parse_rgb_value(args.get("belly_color"), tip_rgb);
    DipInkParams {
        brush_slot: args
            .get("brush_slot")
            .and_then(Value::as_str)
            .unwrap_or("primary")
            .to_string(),
        water_load: args
            .get("water_load")
            .and_then(Value::as_f64)
            .unwrap_or(0.72) as f32,
        belly_ink: args
            .get("belly_ink")
            .and_then(Value::as_f64)
            .unwrap_or(0.28) as f32,
        tip_ink: args.get("tip_ink").and_then(Value::as_f64).unwrap_or(0.90) as f32,
        tip_rgb,
        belly_rgb,
        pigment_type: args
            .get("pigment_type")
            .and_then(Value::as_str)
            .unwrap_or("pine_soot")
            .to_string(),
        wipe_excess: args
            .get("wipe_excess")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32,
        reshape_tip: args
            .get("reshape_tip")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    }
}

pub(super) fn parse_cun_ca_value(v: Option<&Value>) -> CunCaConfig {
    let Some(val) = v else {
        return CunCaConfig::default();
    };
    if let Some(s) = val.as_str() {
        return CunCaConfig::from_style(CunCaStyle::parse(Some(s)));
    }
    if let Some(obj) = val.as_object() {
        let style = CunCaStyle::parse(obj.get("style").and_then(Value::as_str));
        let mut cfg = if style != CunCaStyle::None {
            CunCaConfig::from_style(style)
        } else {
            CunCaConfig {
                style: CunCaStyle::FuPi,
                roughness: 0.75,
                paper_skip: 0.55,
                width_jitter: 0.65,
                lateral_fade: CunCaLateralFade::None,
                lateral_fade_strength: 0.75,
            }
        };
        if let Some(r) = obj.get("roughness").and_then(Value::as_f64) {
            cfg.roughness = (r as f32).clamp(0.0, 1.0);
        }
        if let Some(ps) = obj.get("paper_skip").and_then(Value::as_f64) {
            cfg.paper_skip = (ps as f32).clamp(0.0, 1.0);
        }
        if let Some(wj) = obj.get("width_jitter").and_then(Value::as_f64) {
            cfg.width_jitter = (wj as f32).clamp(0.0, 1.0);
        }
        if let Some(lf) = obj.get("lateral_fade").and_then(Value::as_str) {
            cfg.lateral_fade = CunCaLateralFade::parse(Some(lf));
        }
        if let Some(lfs) = obj.get("lateral_fade_strength").and_then(Value::as_f64) {
            cfg.lateral_fade_strength = (lfs as f32).clamp(0.0, 1.0);
        }
        return cfg;
    }
    CunCaConfig::default()
}

pub(super) fn parse_stroke_curve_value(
    v: Option<&Value>,
) -> Option<yanshi_ink_physics::bristle3d::StrokeCurve> {
    let val = v?;
    serde_json::from_value::<yanshi_ink_physics::bristle3d::StrokeCurve>(val.clone()).ok()
}

fn parse_polygon_2d(v: Option<&Value>) -> Vec<[f32; 2]> {
    let Some(arr) = v.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(a) = item.as_array() {
            if a.len() >= 2 {
                if let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64()) {
                    out.push([x as f32, y as f32]);
                }
            }
        } else if let Some(obj) = item.as_object() {
            if let (Some(x), Some(y)) = (
                obj.get("x").and_then(Value::as_f64),
                obj.get("y").and_then(Value::as_f64),
            ) {
                out.push([x as f32, y as f32]);
            }
        }
    }
    out
}

fn parse_holes_2d(v: Option<&Value>) -> Vec<Vec<[f32; 2]>> {
    let Some(arr) = v.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .map(|h| parse_polygon_2d(Some(h)))
        .filter(|ring| ring.len() >= 3)
        .collect()
}

fn parse_xy_points(v: &Value) -> Vec<(f32, f32)> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(a) = item.as_array() {
            if a.len() >= 2 {
                if let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64()) {
                    out.push((x as f32, y as f32));
                }
            }
        } else if let Some(obj) = item.as_object() {
            if let (Some(x), Some(y)) = (
                obj.get("x").and_then(Value::as_f64),
                obj.get("y").and_then(Value::as_f64),
            ) {
                out.push((x as f32, y as f32));
            }
        }
    }
    out
}

pub(super) fn parse_stroke_sample_points(args: &Value) -> Vec<StrokeSamplePoint> {
    let Some(arr) = args.get("points").and_then(Value::as_array) else {
        return Vec::new();
    };
    let explicit_widths: Option<Vec<f32>> = args.get("widths").and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_f64)
            .map(|w| w as f32)
            .collect()
    });
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let w_override = explicit_widths
            .as_ref()
            .and_then(|ws| ws.get(i).copied())
            .filter(|w| *w > 0.0);
        if let Some(a) = item.as_array() {
            if a.len() >= 2 {
                let x = a[0].as_f64().unwrap_or(0.0) as f32;
                let y = a[1].as_f64().unwrap_or(0.0) as f32;
                let pressure = a.get(2).and_then(Value::as_f64).unwrap_or(0.8) as f32;
                out.push(StrokeSamplePoint {
                    x,
                    y,
                    pressure,
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    width: w_override,
                    ..Default::default()
                });
            }
        } else if let Some(obj) = item.as_object() {
            let x = obj.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let y = obj.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let pressure = obj
                .get("pressure")
                .or_else(|| obj.get("p"))
                .and_then(Value::as_f64)
                .unwrap_or(0.8) as f32;
            let tilt_x = obj.get("tilt_x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let tilt_y = obj.get("tilt_y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let width = obj
                .get("width")
                .and_then(Value::as_f64)
                .map(|w| w as f32)
                .or(w_override)
                .filter(|w| *w > 0.0);
            let width_left = obj
                .get("width_left")
                .and_then(Value::as_f64)
                .map(|w| w as f32)
                .filter(|w| *w >= 0.0);
            let width_right = obj
                .get("width_right")
                .and_then(Value::as_f64)
                .map(|w| w as f32)
                .filter(|w| *w >= 0.0);
            let nib_angle_deg = obj
                .get("nib_angle_deg")
                .and_then(Value::as_f64)
                .map(|a| a as f32);
            let dwell = obj
                .get("dwell")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 1.0) as f32;
            let time_ms = obj
                .get("time_ms")
                .or_else(|| obj.get("t_ms"))
                .and_then(Value::as_f64)
                .map(|t| t as f32);
            let dwell_ms = obj
                .get("dwell_ms")
                .and_then(Value::as_f64)
                .map(|t| t as f32);
            let z = obj.get("z").and_then(Value::as_f64).map(|v| v as f32);
            let roll_deg = obj
                .get("roll_deg")
                .or_else(|| obj.get("roll"))
                .and_then(Value::as_f64)
                .map(|v| v as f32);
            let nib_ar = obj
                .get("nib_ar")
                .or_else(|| obj.get("nib_aspect_ratio"))
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.25, 1.0));
            let tilt_angle_deg = obj
                .get("tilt_angle_deg")
                .or_else(|| obj.get("tilt_angle"))
                .and_then(Value::as_f64)
                .map(|v| v as f32);
            out.push(StrokeSamplePoint {
                x,
                y,
                pressure,
                tilt_x,
                tilt_y,
                width,
                width_left,
                width_right,
                nib_angle_deg,
                dwell,
                time_ms,
                dwell_ms,
                z,
                roll_deg,
                nib_ar,
                tilt_angle_deg,
            });
        }
    }
    out
}

fn apply_alum_payload_to_world(world: &mut InkPhysicsWorld, payload: &Value) -> PixelRect {
    let layer_id = payload
        .get("layer_id")
        .and_then(Value::as_str)
        .unwrap_or("ink");
    let paper_kind = XuanPaperKind::parse(
        payload
            .get("paper_type")
            .and_then(Value::as_str)
            .unwrap_or("xuan_raw"),
    );
    let strength = payload
        .get("strength")
        .or_else(|| payload.get("alum_strength"))
        .and_then(Value::as_f64)
        .unwrap_or(0.95) as f32;

    if let Some(reg) = payload.get("region").and_then(Value::as_object) {
        let x = reg.get("x").and_then(Value::as_f64).unwrap_or(0.0) as i32;
        let y = reg.get("y").and_then(Value::as_f64).unwrap_or(0.0) as i32;
        let w = reg
            .get("w")
            .or_else(|| reg.get("width"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as i32;
        let h = reg
            .get("h")
            .or_else(|| reg.get("height"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as i32;
        return world.apply_alum_rect(
            layer_id,
            paper_kind,
            PixelRect {
                x0: x,
                y0: y,
                x1: x + w,
                y1: y + h,
            },
            strength,
        );
    }

    if let Some(pts_val) = payload.get("points") {
        let pts = parse_xy_points(pts_val);
        let radius = payload
            .get("radius")
            .and_then(Value::as_f64)
            .or_else(|| payload.get("size").and_then(Value::as_f64).map(|s| s * 0.5))
            .unwrap_or(16.0) as f32;
        return world.apply_alum_stroke(layer_id, paper_kind, &pts, radius, strength);
    }
    PixelRect::empty()
}

/// 确保文档的 `InkPhysicsWorld` 与当前活跃原子日志一致（若发生撤销/重做则确定性重建）。
fn with_synced_world<F, R>(ctx: &ToolContext<'_>, f: F) -> R
where
    F: FnOnce(&mut InkPhysicsWorld) -> R,
{
    // V12.6 性能优化：热路径零克隆计算指纹，仅在极少数缓存失效重建时才克隆历史原子 payload
    let fp = active_v4_fingerprint(ctx);
    let (cw, ch) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width.max(1), d.state().height.max(1)))
        .unwrap_or((1024, 1024));
    let cache_key = format!("{:p}:{}", ctx.workspace as *const _, ctx.doc_id);
    let mut map = physics_worlds().lock().unwrap_or_else(|e| e.into_inner());
    let needs_rebuild = match map.get(&cache_key) {
        Some(cached) => {
            cached.active_fingerprint != fp
                || cached.world.canvas_w != cw
                || cached.world.canvas_h != ch
        }
        None => true,
    };

    if needs_rebuild {
        let (_fp2, atoms) = active_v4_atoms(ctx);
        let mut world = InkPhysicsWorld::new(hash_doc_seed(&ctx.doc_id), cw, ch);
        for (_seq, kind, payload) in &atoms {
            match kind {
                AtomKind::DipInk => {
                    let dip = parse_dip_ink_params(payload);
                    world.dip_ink(&dip);
                }
                AtomKind::ApplyAlum => {
                    apply_alum_payload_to_world(&mut world, payload);
                }
                AtomKind::ImportImage => {
                    if let (Some(slot), Some(rem)) = (
                        payload
                            .get("source")
                            .and_then(|st| st.get("v4_physics_reservoir_slot"))
                            .and_then(Value::as_str),
                        payload
                            .get("source")
                            .and_then(|st| st.get("v4_physics_reservoir_after")),
                    ) {
                        if let Ok(st) = serde_json::from_value::<BrushReservoirState>(rem.clone()) {
                            world.restore_reservoir(slot, st);
                        }
                    }
                }
                _ => {}
            }
        }
        evict_physics_worlds_if_needed(&mut map, &cache_key);
        map.insert(
            cache_key.clone(),
            CachedPhysicsDoc {
                active_fingerprint: fp,
                last_used_tick: next_physics_cache_tick(),
                world,
            },
        );
    }

    let entry = map.get_mut(&cache_key).expect("world just inserted");
    f(&mut entry.world)
}

fn update_cached_fingerprint(ctx: &ToolContext<'_>) {
    let (fp, _) = active_v4_atoms(ctx);
    let cache_key = format!("{:p}:{}", ctx.workspace as *const _, ctx.doc_id);
    let mut map = physics_worlds().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = map.get_mut(&cache_key) {
        entry.active_fingerprint = fp;
    }
}

/// MCP 工具：`dip_ink` — 有状态毛笔蘸墨（写入 `AtomKind::DipInk`，支持 `undo_last` 回滚）。
pub(super) fn write_dip_ink(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let params = parse_dip_ink_params(args);
    let pigment = PigmentPhysicsSpec::resolve(&params.pigment_type);
    let payload = json!({
        "brush_slot": params.brush_slot,
        "water_load": params.water_load,
        "belly_ink": params.belly_ink,
        "tip_ink": params.tip_ink,
        "tip_color": format!("#{:02X}{:02X}{:02X}", params.tip_rgb[0], params.tip_rgb[1], params.tip_rgb[2]),
        "belly_color": format!("#{:02X}{:02X}{:02X}", params.belly_rgb[0], params.belly_rgb[1], params.belly_rgb[2]),
        "pigment_type": pigment.id,
        "wipe_excess": params.wipe_excess,
        "reshape_tip": params.reshape_tip,
    });
    let state = with_synced_world(ctx, |world| world.dip_ink(&params));
    let commit = ctx.commit(AtomKind::DipInk, payload)?;
    update_cached_fingerprint(ctx);

    Ok(json!({
        "ok": true,
        "atom_seq": commit.seq,
        "brush_slot": params.brush_slot,
        "reservoir_remaining": state.remaining_json(),
        "pigment_physics": {
            "id": pigment.id,
            "name_zh": pigment.name_zh,
            "granulation": pigment.granulation,
            "diffusivity": pigment.diffusivity,
            "is_opaque_mineral": pigment.is_opaque_mineral,
        }
    }))
}

/// MCP 工具：`apply_alum` — 涂布不可见胶矾防渗留白掩码（写入 `AtomKind::ApplyAlum`，支持 `undo_last` 回滚）。
pub(super) fn write_apply_alum(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = args
        .get("layer_id")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail("apply_alum 缺少 layer_id"),
            )
        })?;
    if args.get("points").is_none() && args.get("region").is_none() {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("apply_alum 需要 points 或 region"),
        ));
    }
    let strength = args
        .get("strength")
        .or_else(|| args.get("alum_strength"))
        .and_then(Value::as_f64)
        .unwrap_or(0.95)
        .clamp(0.0, 1.0);
    let mut payload = json!({
        "layer_id": layer_id,
        "strength": strength,
        "paper_type": args.get("paper_type").and_then(Value::as_str).unwrap_or("xuan_raw"),
    });
    if let Some(pts) = args.get("points") {
        payload["points"] = pts.clone();
    }
    if let Some(reg) = args.get("region") {
        payload["region"] = reg.clone();
    }
    if let Some(sz) = args.get("size").and_then(Value::as_f64) {
        payload["size"] = json!(sz);
    }
    if let Some(r) = args.get("radius").and_then(Value::as_f64) {
        payload["radius"] = json!(r);
    }

    let dirty = with_synced_world(ctx, |world| apply_alum_payload_to_world(world, &payload));
    let commit = ctx.commit(AtomKind::ApplyAlum, payload.clone())?;
    update_cached_fingerprint(ctx);

    Ok(json!({
        "ok": true,
        "atom_seq": commit.seq,
        "layer_id": layer_id,
        "alum_strength": strength,
        "dirty_bbox": {
            "x": dirty.x0,
            "y": dirty.y0,
            "w": dirty.width(),
            "h": dirty.height(),
        }
    }))
}

/// 若 `brush_stroke` 请求了 V4 物理管线（`bristle_physics: true` / `use_reservoir: true` / `medium_channel: "alum"`），
/// 则接管执行并返回 `Some(Result<Value>)`；否则返回 `None` 走原有 V1–V3 管线。
pub(super) fn try_execute_v4_physics_stroke(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Option<Result<Value>> {
    let medium_channel = args
        .get("medium_channel")
        .and_then(Value::as_str)
        .unwrap_or("ink");
    if medium_channel.eq_ignore_ascii_case("alum") {
        return Some(write_apply_alum(ctx, args));
    }

    let bristle_physics_explicit = args.get("bristle_physics").and_then(Value::as_bool);
    let is_maobi = args
        .get("brush")
        .and_then(Value::as_str)
        .is_some_and(|b| b.starts_with("maobi-"));
    let has_v12_xieyi_param = is_maobi
        && (args
            .get("side_ink_gradient")
            .and_then(Value::as_f64)
            .is_some_and(|v| v > 1e-3)
            || args.get("cun_ca").is_some_and(|v| {
                !v.is_null()
                    && v.as_str()
                        .is_none_or(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"))
            })
            || args
                .get("dry_edge_crispness")
                .and_then(Value::as_f64)
                .is_some_and(|v| v > 1e-3)
            || args.get("ink_floor_luma").and_then(Value::as_f64).is_some()
            || args
                .get("ink_tone")
                .and_then(Value::as_str)
                .is_some_and(|st| !st.trim().is_empty())
            || args.get("paper_bite").and_then(Value::as_f64).is_some()
            || args
                .get("edge_soft")
                .and_then(Value::as_f64)
                .is_some_and(|v| v > 1e-3)
            || args
                .get("exit_style")
                .and_then(Value::as_str)
                .is_some_and(|st| !st.trim().is_empty())
            || args
                .get("tip_taper_ratio")
                .and_then(Value::as_f64)
                .is_some()
            || args
                .get("entry_taper_ratio")
                .and_then(Value::as_f64)
                .is_some()
            || args
                .get("lift_fade_length")
                .and_then(Value::as_f64)
                .is_some()
            || args
                .get("exit_feather_spread")
                .and_then(Value::as_f64)
                .is_some()
            || args
                .get("ink_curve")
                .and_then(Value::as_array)
                .is_some_and(|a| a.len() >= 2)
            || args
                .get("luma_curve")
                .and_then(Value::as_array)
                .is_some_and(|a| a.len() >= 2)
            || args.get("wet_repulsion").and_then(Value::as_f64).is_some()
            || args
                .get("wet_overlap_ceiling")
                .and_then(Value::as_f64)
                .is_some()
            || args
                .get("split_transition_width")
                .and_then(Value::as_f64)
                .is_some()
            || args
                .get("split_fan_spread")
                .and_then(Value::as_f64)
                .is_some()
            || args
                .get("backrun_rim_strength")
                .and_then(Value::as_f64)
                .is_some()
            || args.get("longitudinal_ink_gradient").is_some_and(|v| {
                v.as_f64().is_some_and(|n| n.abs() > 1e-3)
                    || v.as_str()
                        .is_some_and(|st| !st.is_empty() && !st.eq_ignore_ascii_case("none"))
            })
            || args
                .get("water_backrun_strength")
                .and_then(Value::as_f64)
                .is_some_and(|v| v > 1e-3)
            || args
                .get("pomo_diffusion_radius_px")
                .or_else(|| {
                    args.get("wet_ink")
                        .and_then(|v| v.get("pomo_diffusion_radius_px"))
                })
                .and_then(Value::as_f64)
                .is_some_and(|v| v > 1e-3)
            || args
                .get("pomo_feather_softness")
                .or_else(|| {
                    args.get("wet_ink")
                        .and_then(|v| v.get("pomo_feather_softness"))
                })
                .and_then(Value::as_f64)
                .is_some_and(|v| v > 1e-3)
            || args
                .get("split_onset_t")
                .or_else(|| args.get("wet_ink").and_then(|v| v.get("split_onset_t")))
                .and_then(Value::as_f64)
                .is_some()
            || args
                .get("split_cluster_variance")
                .or_else(|| {
                    args.get("wet_ink")
                        .and_then(|v| v.get("split_cluster_variance"))
                })
                .and_then(Value::as_f64)
                .is_some_and(|v| v > 1e-3)
            || args
                .get("bristle_split_channel_depth")
                .or_else(|| args.get("split_channel_depth"))
                .or_else(|| {
                    args.get("wet_ink").and_then(|v| {
                        v.get("bristle_split_channel_depth")
                            .or_else(|| v.get("split_channel_depth"))
                    })
                })
                .or_else(|| {
                    args.get("bristle_split")
                        .and_then(|v| v.get("channel_depth"))
                })
                .and_then(Value::as_f64)
                .is_some_and(|v| v > 1e-3));
    let has_v2_core_preserve = args
        .get("wet_ink")
        .and_then(|v| v.get("core_preserve"))
        .and_then(Value::as_f64)
        .is_some();
    let bristle_physics =
        bristle_physics_explicit.unwrap_or(has_v12_xieyi_param && !has_v2_core_preserve);
    let has_three_tone_dip = args
        .get("three_tone_dip")
        .is_some_and(|v| !v.is_null());
    let use_reservoir = args
        .get("use_reservoir")
        .and_then(Value::as_bool)
        .unwrap_or(has_three_tone_dip);
    let spectral_engine = args
        .get("spectral_engine")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let has_leash_cfg = args.get("leash_cfg").is_some_and(Value::is_object);
    if !bristle_physics && !use_reservoir && !spectral_engine && !has_leash_cfg {
        return None;
    }

    Some(execute_v4_physics_stroke_inner(ctx, args, use_reservoir))
}

fn execute_v4_physics_stroke_inner(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    use_reservoir: bool,
) -> Result<Value> {
    let layer_id = args
        .get("layer_id")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail("brush_stroke 缺少 layer_id"),
            )
        })?;
    let brush_name = args
        .get("brush")
        .and_then(Value::as_str)
        .unwrap_or("maobi-jianhao");
    let brush_slot = args
        .get("brush_slot")
        .and_then(Value::as_str)
        .unwrap_or("primary");
    let mut size_px = args.get("size").and_then(Value::as_f64).unwrap_or(24.0) as f32;
    let mut points = parse_stroke_sample_points(args);
    if points.is_empty() {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("brush_stroke 缺少有效的 points"),
        ));
    }

    let pigment_type = args
        .get("pigment_type")
        .and_then(Value::as_str)
        .unwrap_or("pine_soot");
    let paper_kind = XuanPaperKind::parse(
        args.get("paper_type")
            .and_then(Value::as_str)
            .unwrap_or("xuan_raw"),
    );
    let ink_tone_norm = args
        .get("ink_tone")
        .and_then(Value::as_str)
        .map(|st| st.trim().to_ascii_lowercase());
    let (tone_rgb_opt, tone_opacity_opt, tone_water_opt, tone_dilute_opt) =
        match ink_tone_norm.as_deref() {
            Some("jiao" | "焦" | "焦墨") => (
                Some([10u8, 9, 8]),
                Some(0.98f64),
                Some(0.32f64),
                Some(0.08f32),
            ),
            Some("nong" | "浓" | "浓墨") => {
                (Some([20u8, 19, 18]), Some(0.90), Some(0.46), Some(0.22))
            }
            Some("zhong" | "重" | "重墨") => {
                (Some([44u8, 42, 40]), Some(0.74), Some(0.58), Some(0.52))
            }
            Some("dan" | "淡" | "淡墨") => {
                (Some([92u8, 90, 88]), Some(0.44), Some(0.74), Some(0.72))
            }
            Some("qing" | "清" | "清墨") => {
                (Some([152u8, 149, 145]), Some(0.24), Some(0.84), Some(0.76))
            }
            _ => (None, None, None, None),
        };
    let default_pigment_rgb =
        tone_rgb_opt.unwrap_or_else(|| PigmentPhysicsSpec::resolve(pigment_type).default_rgb);
    let fallback_tip_rgb = parse_rgb_value(
        args.get("ink_load")
            .and_then(|v| v.get("tip_color"))
            .or_else(|| args.get("color")),
        default_pigment_rgb,
    );
    let fallback_belly_rgb = parse_rgb_value(
        args.get("ink_load").and_then(|v| v.get("belly_color")),
        fallback_tip_rgb,
    );
    let inline_dip_obj = args.get("ink_dip").and_then(Value::as_object);
    let fallback_tip_ink = inline_dip_obj
        .and_then(|o| o.get("tip_ink").and_then(Value::as_f64))
        .or_else(|| {
            args.get("ink_load")
                .and_then(|v| v.get("tip_opacity"))
                .and_then(Value::as_f64)
        })
        .or_else(|| args.get("opacity").and_then(Value::as_f64))
        .or(tone_opacity_opt)
        .unwrap_or(0.90) as f32;
    let brush_lower = brush_name.to_ascii_lowercase();
    let is_soft_wash_brush = brush_lower.contains("yanghao")
        || brush_lower.contains("baiyun")
        || brush_lower.contains("wash");
    let tip_luma = 0.299 * f32::from(fallback_tip_rgb[0])
        + 0.587 * f32::from(fallback_tip_rgb[1])
        + 0.114 * f32::from(fallback_tip_rgb[2]);
    let is_high_opacity_dark_ink = fallback_tip_ink >= 0.80
        && tip_luma < 60.0
        && !matches!(
            ink_tone_norm.as_deref(),
            Some("dan" | "淡" | "淡墨" | "qing" | "清" | "清墨")
        );
    let is_high_opacity_dark_wash = is_soft_wash_brush && is_high_opacity_dark_ink;
    let is_jiao_tone = matches!(ink_tone_norm.as_deref(), Some("jiao" | "焦" | "焦墨"));
    let default_belly_ratio = if is_jiao_tone {
        0.94
    } else if is_high_opacity_dark_ink {
        0.86
    } else {
        0.45
    };
    let fallback_belly_ink = inline_dip_obj
        .and_then(|o| o.get("belly_ink").and_then(Value::as_f64))
        .or_else(|| {
            args.get("ink_load")
                .and_then(|v| v.get("belly_opacity"))
                .and_then(Value::as_f64)
        })
        .unwrap_or(fallback_tip_ink as f64 * default_belly_ratio)
        as f32;
    let explicit_water_opt = inline_dip_obj
        .and_then(|o| o.get("water_load").and_then(Value::as_f64))
        .or_else(|| {
            args.get("wet_ink")
                .and_then(|v| v.get("water").and_then(Value::as_f64))
        });
    let dry_brush_arg = args
        .get("dry_brush")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    let raw_fallback_water = explicit_water_opt
        .or_else(|| {
            args.get("wet_ink")
                .and_then(|v| v.as_bool().map(|b| if b { 0.78 } else { 0.25 }))
        })
        .or(tone_water_opt)
        .unwrap_or(if is_high_opacity_dark_wash {
            0.56
        } else if is_high_opacity_dark_ink {
            0.36
        } else {
            0.72
        }) as f32;
    // 解锁 dry_brush 全动态范围（微枯 0.35 -> 焦枯 0.65 -> 散锋干擦 0.90），解除 0.18 顶死截断
    let fallback_water = if explicit_water_opt.is_none() && dry_brush_arg > 0.05 {
        let dry_target = (0.48 - 0.42 * dry_brush_arg).clamp(0.06, 0.48);
        raw_fallback_water.min(dry_target).clamp(0.06, 0.92)
    } else {
        raw_fallback_water
    };
    let asymmetric_feather = args
        .get("ink_load")
        .and_then(|v| v.get("asymmetric_feather"))
        .and_then(Value::as_f64)
        .unwrap_or(0.55) as f32;
    let po_mo_str = args.get("po_mo").and_then(Value::as_str);
    let advection_mode = AdvectionMode::parse(
        args.get("advection_mode")
            .and_then(Value::as_str)
            .or(po_mo_str),
    );
    let default_wet_gate = matches!(po_mo_str, Some("nong_po_dan" | "dan_po_nong"))
        || advection_mode != AdvectionMode::Normal;
    let po_mo_wet_gate = args
        .get("wet_ink")
        .and_then(|v| v.get("contain_in_wet_region"))
        .and_then(Value::as_bool)
        .unwrap_or(default_wet_gate);
    // V4.4 书法快捷语义直通物理参数（不覆盖用户显式传入值）
    let callig_preset = args
        .get("calligraphy")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    let (def_entry, def_exit, def_corner, def_pivot, def_ceil, def_crisp, def_tension, def_nib_ar) =
        match callig_preset.as_deref() {
            Some("cangfeng" | "藏锋") => (
                EntryStyle::CangFeng,
                ExitStyle::HuiFeng,
                CornerStyle::Round,
                0.55f32,
                0.78f32,
                0.72f32,
                0.0f32,
                1.0f32,
            ),
            Some("huifeng" | "回锋") => (
                EntryStyle::CangFeng,
                ExitStyle::HuiFeng,
                CornerStyle::Round,
                0.50,
                0.78,
                0.70,
                0.0,
                1.0,
            ),
            Some("lufeng" | "露锋") => (
                EntryStyle::LuFeng,
                ExitStyle::ChuFeng,
                CornerStyle::Round,
                0.35,
                0.78,
                0.65,
                0.0,
                1.0,
            ),
            Some("kaishu" | "楷书") => (
                EntryStyle::CangFeng,
                ExitStyle::HuiFeng,
                CornerStyle::Auto,
                0.68,
                0.78,
                0.78,
                0.0,
                1.0,
            ),
            Some("weibei" | "魏碑" | "方笔") => (
                EntryStyle::QieFeng,
                ExitStyle::HuiFeng,
                CornerStyle::SquareChisel,
                0.72,
                0.80,
                0.82,
                0.0,
                1.0,
            ),
            Some("erwang" | "二王" | "二王行书") => (
                EntryStyle::QieFeng,
                ExitStyle::ChuFeng,
                CornerStyle::Auto,
                0.52,
                0.76,
                0.72,
                0.48,
                1.0,
            ),
            Some("yanti" | "颜体" | "颜真卿") => (
                EntryStyle::CangFeng,
                ExitStyle::ChuiLu,
                CornerStyle::Round,
                0.64,
                0.82,
                0.76,
                0.08,
                1.0,
            ),
            Some("outi" | "欧体" | "欧阳询") => (
                EntryStyle::QieFeng,
                ExitStyle::XuanZhen,
                CornerStyle::SquareChisel,
                0.76,
                0.80,
                0.86,
                0.0,
                1.0,
            ),
            Some("kuangcao" | "狂草" | "怀素") => (
                EntryStyle::LuFeng,
                ExitStyle::ChuFeng,
                CornerStyle::Round,
                0.38,
                0.74,
                0.54,
                0.72,
                1.0,
            ),
            Some("xingshu" | "行书" | "caoshu" | "草书") => (
                EntryStyle::LuFeng,
                ExitStyle::ChuFeng,
                CornerStyle::Auto,
                0.45,
                0.75,
                0.60,
                0.55,
                1.0,
            ),
            Some("lishu" | "隶书") => (
                EntryStyle::CanTou,
                ExitStyle::YanWei,
                CornerStyle::Round,
                0.32,
                0.78,
                0.74,
                0.25,
                0.62,
            ),
            Some("zhuanshu" | "篆书") => (
                EntryStyle::CangFeng,
                ExitStyle::ZhuanRound,
                CornerStyle::ZhuanUniform,
                0.0,
                0.78,
                0.82,
                0.65,
                1.0,
            ),
            Some("wangduo" | "王铎" | "涨墨") => (
                EntryStyle::CangFeng,
                ExitStyle::ChuFeng,
                CornerStyle::Auto,
                0.42,
                0.74,
                0.56,
                0.65,
                1.0,
            ),
            Some("shoujin" | "瘦金" | "瘦金体") => (
                EntryStyle::QieFeng,
                ExitStyle::XuanZhen,
                CornerStyle::SquareChisel,
                0.78,
                0.82,
                0.90,
                0.0,
                0.85,
            ),
            _ => (
                EntryStyle::Default,
                ExitStyle::Default,
                CornerStyle::Round,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
            ),
        };
    let entry_style = if args.get("entry_style").is_some() {
        EntryStyle::parse(args.get("entry_style").and_then(Value::as_str))
    } else {
        def_entry
    };
    let exit_style = if args.get("exit_style").is_some() {
        ExitStyle::parse(args.get("exit_style").and_then(Value::as_str))
    } else {
        def_exit
    };
    let bristle_split_strength: f32 = args
        .get("bristle_split")
        .filter(|v| !v.is_null())
        .map(|v| {
            if let Some(b) = v.as_bool() {
                if b {
                    0.72
                } else {
                    0.0
                }
            } else if let Some(n) = v.as_f64() {
                n.clamp(0.0, 1.0) as f32
            } else if let Some(obj) = v.as_object() {
                obj.get("split")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.75)
                    .clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);
    let dry_splay_floor = if dry_brush_arg > 0.15 {
        ((dry_brush_arg - 0.15) * 0.88).clamp(0.0, 0.78)
    } else {
        0.0
    };
    let splay_boost = (args
        .get("splay_boost")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32)
        .max(bristle_split_strength)
        .max(dry_splay_floor);
    let ink_load_dir_str = args
        .get("ink_load")
        .and_then(|v| v.get("direction"))
        .and_then(Value::as_str);
    let ink_load_direction = InkLoadDirection::parse(ink_load_dir_str);
    let default_evolve = yanshi_ink_physics::adaptive_evolve_steps(fallback_water, po_mo_wet_gate);
    let evolve_steps = args
        .get("wet_ink")
        .and_then(|v| v.get("evolve_steps"))
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(default_evolve);
    let crisp_tip_edge = args
        .get("wet_ink")
        .and_then(|v| v.get("crisp_tip_edge"))
        .or_else(|| args.get("crisp_tip_edge"))
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(def_crisp)
        .clamp(0.0, 1.0);
    let nib_aspect_ratio = args
        .get("nib_aspect_ratio")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(def_nib_ar)
        .clamp(0.10, 1.0);
    let preserve_stroke_width = args
        .get("preserve_stroke_width")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let nib_angle_deg = args
        .get("nib_angle_deg")
        .and_then(Value::as_f64)
        .map(|a| a as f32);
    let blend_mode_str = args.get("blend_mode").and_then(Value::as_str);
    let wet_overlap_ceiling = args
        .get("wet_overlap_ceiling")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(if blend_mode_str == Some("ink_wet_merge") {
            if is_high_opacity_dark_ink {
                0.95
            } else {
                0.85
            }
        } else {
            def_ceil
        })
        .clamp(0.0, 1.0);
    let corner_pivot_flare = args
        .get("corner_pivot_flare")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(def_pivot)
        .clamp(0.0, 1.0);
    let smooth_xieyi_default = if def_tension <= 1e-3
        && args
            .get("brush")
            .and_then(Value::as_str)
            .is_some_and(|b| b.starts_with("maobi-"))
        && args.get("smooth").and_then(Value::as_bool).unwrap_or(false)
    {
        0.5
    } else {
        def_tension
    };
    let spline_tension = args
        .get("spline_tension")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(smooth_xieyi_default)
        .clamp(0.0, 1.0);
    // 当显式 smooth: true 且未指定 corner_angle_deg 时，放宽写意曲线折角保护阈值至 105°，避免中等折角被硬锁定
    let smooth_flag = args.get("smooth").and_then(Value::as_bool).unwrap_or(false);
    let default_corner_deg = if smooth_flag && spline_tension > 1e-3 {
        105.0
    } else {
        35.0
    };
    let corner_angle_deg = args
        .get("corner_angle_deg")
        .and_then(Value::as_f64)
        .unwrap_or(default_corner_deg)
        .clamp(5.0, 175.0) as f32;
    let edge_darkening = args
        .get("wet_ink")
        .and_then(|v| v.get("edge_darkening"))
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32);
    let pomo_core_sharpness = args
        .get("wet_ink")
        .and_then(|v| v.get("pomo_core_sharpness"))
        .or_else(|| args.get("pomo_core_sharpness"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    let pomo_diffusion_radius_px = args
        .get("wet_ink")
        .and_then(|v| v.get("pomo_diffusion_radius_px"))
        .or_else(|| args.get("pomo_diffusion_radius_px"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 32.0) as f32;
    let pomo_feather_softness = args
        .get("wet_ink")
        .and_then(|v| v.get("pomo_feather_softness"))
        .or_else(|| args.get("pomo_feather_softness"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    let edge_soft = args
        .get("edge_soft")
        .or_else(|| args.get("wet_ink").and_then(|v| v.get("edge_soft")))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    let tip_taper_ratio = args
        .get("tip_taper_ratio")
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32);
    let entry_taper_ratio = args
        .get("entry_taper_ratio")
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32);
    let lift_fade_length = args
        .get("lift_fade_length")
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 0.75) as f32);
    let exit_feather_spread = args
        .get("exit_feather_spread")
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32);
    let ink_curve_vec: Vec<f32> = if let Some(arr) = args.get("ink_curve").and_then(Value::as_array)
    {
        arr.iter()
            .filter_map(Value::as_f64)
            .map(|v| v.clamp(0.02, 1.0) as f32)
            .collect()
    } else if let Some(arr) = args.get("luma_curve").and_then(Value::as_array) {
        arr.iter()
            .filter_map(Value::as_f64)
            .map(|v| (1.0 - v.clamp(0.0, 1.0)).clamp(0.02, 1.0) as f32)
            .collect()
    } else {
        Vec::new()
    };
    let wet_repulsion = args
        .get("wet_repulsion")
        .or_else(|| args.get("wet_ink").and_then(|v| v.get("wet_repulsion")))
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32)
        .unwrap_or_else(|| {
            if evolve_steps > 0
                && !matches!(paper_kind, XuanPaperKind::XuanSized)
                && raw_fallback_water >= 0.45
            {
                0.32
            } else {
                0.0
            }
        });
    let split_onset_t = args
        .get("split_onset_t")
        .or_else(|| args.get("wet_ink").and_then(|v| v.get("split_onset_t")))
        .or_else(|| args.get("bristle_split").and_then(|v| v.get("onset_t")))
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32);
    let split_cluster_variance = args
        .get("split_cluster_variance")
        .or_else(|| {
            args.get("wet_ink")
                .and_then(|v| v.get("split_cluster_variance"))
        })
        .or_else(|| {
            args.get("bristle_split")
                .and_then(|v| v.get("cluster_variance"))
        })
        .and_then(Value::as_f64)
        .unwrap_or(0.62)
        .clamp(0.0, 1.0) as f32;
    let split_channel_depth = args
        .get("bristle_split_channel_depth")
        .or_else(|| args.get("split_channel_depth"))
        .or_else(|| {
            args.get("wet_ink").and_then(|v| {
                v.get("bristle_split_channel_depth")
                    .or_else(|| v.get("split_channel_depth"))
            })
        })
        .or_else(|| {
            args.get("bristle_split")
                .and_then(|v| v.get("channel_depth"))
        })
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32);
    let split_transition_width = args
        .get("split_transition_width")
        .or_else(|| {
            args.get("wet_ink")
                .and_then(|v| v.get("split_transition_width"))
        })
        .or_else(|| {
            args.get("bristle_split")
                .and_then(|v| v.get("transition_width"))
        })
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.05, 0.75) as f32);
    let split_fan_spread = args
        .get("split_fan_spread")
        .or_else(|| args.get("wet_ink").and_then(|v| v.get("split_fan_spread")))
        .or_else(|| args.get("bristle_split").and_then(|v| v.get("fan_spread")))
        .and_then(Value::as_f64)
        .unwrap_or(0.18)
        .clamp(0.0, 1.0) as f32;
    let backrun_rim_strength = args
        .get("backrun_rim_strength")
        .or_else(|| {
            args.get("wet_ink")
                .and_then(|v| v.get("backrun_rim_strength"))
        })
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32);
    let backrun_rim_width_px = args
        .get("backrun_rim_width_px")
        .or_else(|| {
            args.get("wet_ink")
                .and_then(|v| v.get("backrun_rim_width_px"))
        })
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.5, 4.0) as f32);
    let side_edge_asymmetry = args
        .get("side_edge_asymmetry")
        .or_else(|| {
            args.get("wet_ink")
                .and_then(|v| v.get("side_edge_asymmetry"))
        })
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(-1.0, 1.0) as f32;
    // 对齐所有 maobi-* 笔型（含 maobi-jianhao / maobi-langhao 等）：
    // 未显式传 ink_tone 但输入高不透明深墨（opacity>=0.80 且 color 亮度<60）时自动按深墨低稀释，不再静默洗灰
    let default_water_dilute = tone_dilute_opt.unwrap_or(if is_high_opacity_dark_ink {
        if tip_luma < 30.0 && fallback_tip_ink >= 0.88 {
            0.10
        } else {
            0.22
        }
    } else {
        0.72
    });
    let water_dilutes_ink = args
        .get("wet_ink")
        .and_then(|v| {
            v.get("water_dilutes_ink")
                .or_else(|| v.get("water_dilutes"))
        })
        .or_else(|| args.get("water_dilutes_ink"))
        .or_else(|| args.get("water_dilutes"))
        .map(|v| {
            if let Some(b) = v.as_bool() {
                if b {
                    tone_dilute_opt.unwrap_or(0.72)
                } else {
                    0.0
                }
            } else {
                v.as_f64().unwrap_or(f64::from(default_water_dilute)) as f32
            }
        })
        .unwrap_or(default_water_dilute)
        .clamp(0.0, 1.0);
    let fiber_edge_roughness = args
        .get("wet_ink")
        .and_then(|v| v.get("fiber_edge_roughness"))
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.5) as f32;
    let backrun_strength = args
        .get("wet_ink")
        .and_then(|v| v.get("backrun_strength"))
        .and_then(Value::as_f64)
        .unwrap_or(0.35)
        .clamp(0.0, 1.0) as f32;
    let entry_angle_deg = args
        .get("entry_angle_deg")
        .or_else(|| args.get("wet_ink").and_then(|v| v.get("entry_angle_deg")))
        .and_then(Value::as_f64)
        .unwrap_or(45.0)
        .clamp(5.0, 85.0) as f32;
    let corner_style = if let Some(cs) = args
        .get("corner_style")
        .or_else(|| args.get("wet_ink").and_then(|v| v.get("corner_style")))
        .and_then(Value::as_str)
    {
        CornerStyle::parse(Some(cs))
    } else {
        def_corner
    };
    let paper_bite = args
        .get("paper_bite")
        .or_else(|| args.get("wet_ink").and_then(|v| v.get("paper_bite")))
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32);

    let atom_seq = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| d.state().head_seq.saturating_add(1))
        .unwrap_or(1);
    // V4.6 运笔速度动力学、三段蘸色笔根色与墨胶类型
    let def_speed_dyn: f32 = match callig_preset.as_deref() {
        Some("kuangcao" | "狂草" | "怀素") => 0.85,
        Some("caoshu" | "草书" | "erwang" | "二王" | "二王行书") => 0.55,
        Some("xingshu" | "行书") => 0.38,
        Some("weibei" | "魏碑" | "outi" | "欧体" | "yanti" | "颜体") => 0.25,
        _ => 0.0,
    };
    let speed_dynamics = args
        .get("speed_ink")
        .and_then(Value::as_f64)
        .or_else(|| {
            args.get("wet_ink")
                .and_then(Value::as_object)
                .and_then(|o| o.get("speed_dynamics"))
                .and_then(Value::as_f64)
        })
        .map(|v| v as f32)
        .unwrap_or(def_speed_dyn)
        .clamp(0.0, 1.0);
    let root_color: Option<[u8; 3]> = args
        .get("ink_load")
        .and_then(Value::as_object)
        .and_then(|o| o.get("root_color"))
        .or_else(|| {
            args.get("color_gradient")
                .and_then(Value::as_object)
                .and_then(|o| o.get("root_color"))
        })
        .map(|v| parse_rgb_value(Some(v), fallback_belly_rgb));
    let ink_glue = InkGlueKind::parse(args.get("ink_type").and_then(Value::as_str).or_else(|| {
        args.get("wet_ink")
            .and_then(Value::as_object)
            .and_then(|o| o.get("ink_glue"))
            .and_then(Value::as_str)
    }));

    let wet_obj = args.get("wet_ink").and_then(Value::as_object);
    // V4.7：行气列摇曳（CalligraphyColumnRhythm）、涨枯阶段（zhuang_ku_phase）、
    // 大排刷蓄墨容量/耗墨倍率（reservoir_capacity / depletion_scale）与跨层物理耦合（couple_*_layers）
    let column_rhythm_meta: Option<Value> =
        args.get("column_rhythm")
            .and_then(Value::as_object)
            .map(|cr| {
                let char_idx = cr.get("char_index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let style_str = cr
                    .get("style")
                    .and_then(Value::as_str)
                    .or_else(|| args.get("calligraphy").and_then(Value::as_str))
                    .unwrap_or("xingshu");
                let base_sz = cr
                    .get("base_size_px")
                    .and_then(Value::as_f64)
                    .unwrap_or(size_px as f64 * 2.5) as f32;
                let rseed = cr.get("seed").and_then(Value::as_u64).unwrap_or_else(|| {
                    hash_doc_seed(&ctx.doc_id) ^ (atom_seq.wrapping_mul(0x9e37))
                });
                let r = yanshi_ink_physics::rhythm::CalligraphyColumnRhythm::sample(
                    char_idx, style_str, base_sz, rseed,
                );
                let sway_scale = cr.get("sway_scale").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                let dx = r.x_sway_px * sway_scale;
                if dx.abs() > 1e-4 {
                    for pt in &mut points {
                        pt.x += dx;
                    }
                }
                size_px = (size_px * r.size_scale).clamp(1.0, 512.0);
                json!({
                    "char_index": char_idx,
                    "style": style_str,
                    "x_sway_px": (dx * 100.0).round() / 100.0,
                    "spacing_scale": (r.spacing_scale * 1000.0).round() / 1000.0,
                    "size_scale": (r.size_scale * 1000.0).round() / 1000.0,
                })
            });

    let zhuang_ku_owned: Option<String> = args
        .get("zhuang_ku_phase")
        .or_else(|| wet_obj.and_then(|o| o.get("zhuang_ku_phase")))
        .and_then(|v| {
            if let Some(s) = v.as_str() {
                Some(s.to_string())
            } else if let Some(n) = v.as_f64() {
                let s = if n >= 0.72 {
                    "saturated_run"
                } else if n >= 0.46 {
                    "rich_nong"
                } else if n >= 0.24 {
                    "thirsty_ke"
                } else {
                    "dry_feibai"
                };
                Some(s.to_string())
            } else {
                None
            }
        });

    let depletion_scale = args
        .get("depletion_scale")
        .or_else(|| wet_obj.and_then(|o| o.get("depletion_scale")))
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 4.0) as f32;
    let reservoir_capacity = args
        .get("reservoir_capacity")
        .or_else(|| wet_obj.and_then(|o| o.get("reservoir_capacity")))
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.1, 10.0) as f32;
    let ink_floor = args
        .get("ink_floor")
        .or_else(|| wet_obj.and_then(|o| o.get("ink_floor")))
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.0, 0.85))
        .unwrap_or(0.0);

    let parse_str_list = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut couple_alum_owned = parse_str_list(
        args.get("couple_alum_layers")
            .or_else(|| wet_obj.and_then(|o| o.get("couple_alum_layers"))),
    );
    let mut couple_wet_owned = parse_str_list(
        args.get("couple_wetness_layers")
            .or_else(|| wet_obj.and_then(|o| o.get("couple_wetness_layers"))),
    );
    let couple_both = parse_str_list(
        args.get("couple_layers")
            .or_else(|| wet_obj.and_then(|o| o.get("couple_layers"))),
    );
    for id in couple_both {
        if !couple_alum_owned.contains(&id) {
            couple_alum_owned.push(id.clone());
        }
        if !couple_wet_owned.contains(&id) {
            couple_wet_owned.push(id);
        }
    }
    let couple_alum_refs: Vec<&str> = couple_alum_owned.iter().map(String::as_str).collect();
    let couple_wet_refs: Vec<&str> = couple_wet_owned.iter().map(String::as_str).collect();

    let def_centrifugal = if matches!(callig_preset.as_deref(), Some("kuangcao" | "狂草" | "怀素"))
    {
        0.55f32
    } else {
        0.0f32
    };
    let centrifugal_splay = args
        .get("centrifugal_splay")
        .or_else(|| wet_obj.and_then(|o| o.get("centrifugal_splay")))
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(def_centrifugal)
        .clamp(0.0, 1.0);
    let grav_obj = wet_obj
        .and_then(|o| o.get("gravity_tilt"))
        .or_else(|| args.get("gravity_tilt"))
        .and_then(Value::as_object);
    let gravity_angle_deg = grav_obj
        .and_then(|o| o.get("angle_deg"))
        .and_then(Value::as_f64)
        .unwrap_or(90.0) as f32;
    let gravity_strength = grav_obj
        .and_then(|o| o.get("strength"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    let nib_orientation = NibOrientation::parse(
        args.get("nib_orientation")
            .or_else(|| wet_obj.and_then(|o| o.get("nib_orientation")))
            .and_then(Value::as_str),
    );
    let nib_offset_deg = args
        .get("nib_offset_deg")
        .or_else(|| wet_obj.and_then(|o| o.get("nib_offset_deg")))
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;
    let symmetric_wash = wet_obj
        .and_then(|o| o.get("symmetric_wash"))
        .or_else(|| args.get("symmetric_wash"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cun_ca = parse_cun_ca_value(
        args.get("cun_ca")
            .or_else(|| args.get("dry_rub_tremor"))
            .or_else(|| wet_obj.and_then(|o| o.get("cun_ca"))),
    );
    let aged_warmth = args
        .get("aged_warmth")
        .or_else(|| wet_obj.and_then(|o| o.get("aged_warmth")))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    let max_active_tiles_override = args
        .get("max_active_fluid_tiles")
        .or_else(|| wet_obj.and_then(|o| o.get("max_active_fluid_tiles")))
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(32, 1024));
    let edge_mode = {
        let explicit = args
            .get("edge_mode")
            .or_else(|| wet_obj.and_then(|o| o.get("edge_mode")))
            .and_then(Value::as_str);
        if explicit.is_some() {
            yanshi_ink_physics::bristle3d::EdgeMode::parse(explicit)
        } else {
            match callig_preset.as_deref() {
                Some(
                    "yanti" | "颜体" | "颜真卿" | "outi" | "欧体" | "欧阳询" | "lishu" | "隶书"
                    | "zhuanshu" | "篆书",
                ) => yanshi_ink_physics::bristle3d::EdgeMode::ZhongFeng,
                Some("shoujin" | "瘦金" | "瘦金体" | "weibei" | "魏碑" | "方笔") => {
                    yanshi_ink_physics::bristle3d::EdgeMode::CeFeng
                }
                Some("kuangcao" | "狂草" | "怀素" | "wangduo" | "王铎" | "涨墨") => {
                    yanshi_ink_physics::bristle3d::EdgeMode::JiaoFeng
                }
                _ => yanshi_ink_physics::bristle3d::EdgeMode::Default,
            }
        }
    };
    let stroke_carryover = args
        .get("stroke_carryover")
        .or_else(|| wet_obj.and_then(|o| o.get("stroke_carryover")))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let micro_reverse_hook = args
        .get("micro_reverse_hook")
        .or_else(|| wet_obj.and_then(|o| o.get("micro_reverse_hook")))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let qiansi_connect = args
        .get("qiansi_connect")
        .or_else(|| wet_obj.and_then(|o| o.get("qiansi_connect")))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let parse_curve = |key: &str| -> Option<yanshi_ink_physics::bristle3d::StrokeCurve> {
        let val = args.get(key).or_else(|| wet_obj.and_then(|o| o.get(key)))?;
        serde_json::from_value::<yanshi_ink_physics::bristle3d::StrokeCurve>(val.clone()).ok()
    };
    let pressure_curve = parse_curve("pressure_curve");
    let speed_curve = parse_curve("speed_curve");
    let side_ink_gradient = args
        .get("side_ink_gradient")
        .or_else(|| {
            args.get("ink_load")
                .and_then(|v| v.get("side_ink_gradient"))
        })
        .or_else(|| wet_obj.and_then(|o| o.get("side_ink_gradient")))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    let side_ink_min_ratio = args
        .get("side_ink_min_ratio")
        .or_else(|| {
            args.get("ink_load")
                .and_then(|v| v.get("side_ink_min_ratio"))
        })
        .or_else(|| wet_obj.and_then(|o| o.get("side_ink_min_ratio")))
        .and_then(Value::as_f64)
        .unwrap_or(0.28)
        .clamp(0.0, 0.85) as f32;
    let tip_side = TipSide::parse(
        args.get("tip_side")
            .or_else(|| args.get("ink_load").and_then(|v| v.get("tip_side")))
            .or_else(|| wet_obj.and_then(|o| o.get("tip_side")))
            .and_then(Value::as_str),
    );
    let dry_edge_crispness = args
        .get("dry_edge_crispness")
        .or_else(|| wet_obj.and_then(|o| o.get("dry_edge_crispness")))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    let ink_floor_luma = args
        .get("ink_floor_luma")
        .or_else(|| wet_obj.and_then(|o| o.get("ink_floor_luma")))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 0.45) as f32;
    let longitudinal_ink_gradient = args
        .get("longitudinal_ink_gradient")
        .or_else(|| {
            args.get("ink_load")
                .and_then(|v| v.get("longitudinal_ink_gradient"))
        })
        .or_else(|| wet_obj.and_then(|o| o.get("longitudinal_ink_gradient")))
        .map(|v| {
            if let Some(n) = v.as_f64() {
                n.clamp(-1.0, 1.0) as f32
            } else if let Some(st) = v.as_str() {
                match st.trim().to_ascii_lowercase().as_str() {
                    "tip_dark_to_pale" | "dark_to_pale" | "head_dark" => 0.78,
                    "water_tip_to_dark" | "pale_to_dark" | "tail_dark" => -0.78,
                    _ => 0.0,
                }
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);
    let water_backrun_strength = args
        .get("water_backrun_strength")
        .or_else(|| wet_obj.and_then(|o| o.get("water_backrun_strength")))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;

    let req = InkStrokeRequest {
        layer_id,
        atom_seq,
        brush_name,
        brush_slot,
        size_px,
        points: &points,
        use_reservoir,
        fallback_tip_rgb,
        fallback_belly_rgb,
        fallback_tip_ink,
        fallback_belly_ink,
        fallback_water,
        pigment_type,
        paper_kind,
        asymmetric_feather,
        po_mo_wet_gate,
        evolve_steps,
        entry_style,
        exit_style,
        splay_boost,
        advection_mode,
        ink_load_direction,
        crisp_tip_edge,
        nib_aspect_ratio,
        preserve_stroke_width,
        nib_angle_deg,
        wet_overlap_ceiling,
        corner_pivot_flare,
        spline_tension,
        corner_angle_deg,
        edge_darkening,
        pomo_core_sharpness,
        pomo_diffusion_radius_px,
        pomo_feather_softness,
        edge_soft,
        tip_taper_ratio,
        entry_taper_ratio,
        lift_fade_length,
        exit_feather_spread,
        ink_curve: &ink_curve_vec,
        wet_repulsion,
        split_onset_t,
        split_cluster_variance,
        split_channel_depth,
        split_transition_width,
        split_fan_spread,
        backrun_rim_strength,
        backrun_rim_width_px,
        side_edge_asymmetry,
        water_dilutes_ink,
        fiber_edge_roughness,
        backrun_strength,
        entry_angle_deg,
        corner_style,
        paper_bite,
        speed_dynamics,
        root_color,
        ink_glue,
        depletion_scale,
        reservoir_capacity,
        ink_floor,
        zhuang_ku_phase: zhuang_ku_owned.as_deref(),
        couple_alum_layers: &couple_alum_refs,
        couple_wetness_layers: &couple_wet_refs,
        centrifugal_splay,
        gravity_angle_deg,
        gravity_strength,
        nib_orientation,
        nib_offset_deg,
        symmetric_wash,
        cun_ca,
        aged_warmth,
        edge_mode,
        stroke_carryover,
        micro_reverse_hook,
        qiansi_connect,
        pressure_curve,
        speed_curve,
        side_ink_gradient,
        side_ink_min_ratio,
        tip_side,
        dry_edge_crispness,
        ink_floor_luma,
        longitudinal_ink_gradient,
        water_backrun_strength,
        bristle_profile_override: None,
    };

    let fast_batch = args
        .get("fast_batch")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let leash_cfg_opt: Option<yanshi_ink_physics::spectral_engine::LeashBrushConfig> = args
        .get("leash_cfg")
        .filter(|v| v.is_object())
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail(format!("leash_cfg 参数解析失败: {e}")),
            )
        })?;
    let use_spectral_engine = args
        .get("spectral_engine")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let canvas_width_mm_opt = args
        .get("canvas_width_mm")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(20.0, 4000.0));
    let sim_mode_opt = args.get("sim_mode").and_then(Value::as_str).map(|s| {
        match s.trim().to_ascii_lowercase().as_str() {
            "smooth_oracle" | "fit_smooth_oracle" | "oracle" => {
                yanshi_ink_physics::spectral_engine::SimMode::FitSmoothOracle
            }
            _ => yanshi_ink_physics::spectral_engine::SimMode::InteractiveExact,
        }
    });
    let three_tone_dip_val = args.get("three_tone_dip");

    let (outcome, rgba, mem_bytes, resolved_pigment, wetness_window) =
        with_synced_world(ctx, |world| {
            if let Some(mt) = max_active_tiles_override {
                world.max_active_fluid_tiles = mt;
            }
            if let Some(w_mm) = canvas_width_mm_opt {
                world.set_canvas_width_mm(w_mm);
            }
            if let Some(mode) = sim_mode_opt {
                world.set_sim_mode(mode);
            }
            if let Some(dip) = three_tone_dip_val.and_then(Value::as_object) {
                let water = dip
                    .get("water")
                    .and_then(Value::as_f64)
                    .unwrap_or(fallback_water as f64) as f32;
                let belly_mm = world
                    .canvas_physical_spec()
                    .px_to_mm(size_px * 0.5)
                    .clamp(0.4, 30.0);
                let base = dip
                    .get("base")
                    .and_then(Value::as_array)
                    .and_then(|a| Some((a.first()?.as_str()?, a.get(1)?.as_f64()? as f32)));
                let waist = dip.get("waist").and_then(Value::as_array).and_then(|a| {
                    Some((
                        a.first()?.as_str()?,
                        a.get(1)?.as_f64()? as f32,
                        a.get(2).and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    ))
                });
                let tip = dip
                    .get("tip")
                    .and_then(Value::as_array)
                    .and_then(|a| Some((a.first()?.as_str()?, a.get(1)?.as_f64()? as f32)));
                world.dip_spectral_three_tone(brush_slot, belly_mm, water, base, waist, tip);
            }
            let (outcome, rgba) = if let Some(lcfg) = leash_cfg_opt {
                world.apply_stroke_leash(&req, lcfg)
            } else if use_spectral_engine {
                world.apply_stroke_spectral(&req)
            } else {
                world.apply_stroke_with_delta(&req)
            };
            let mem = if fast_batch {
                0
            } else {
                world.estimated_memory_bytes()
            };
            let resolved = PigmentPhysicsSpec::resolve(
                outcome
                    .reservoir_remaining
                    .as_ref()
                    .map(|r| r.pigment_id.as_str())
                    .unwrap_or(pigment_type),
            );
            let wet_win = if fast_batch {
                None
            } else {
                Some(world.query_wetness_window(layer_id, outcome.dirty_rect))
            };
            (outcome, rgba, mem, resolved, wet_win)
        });

    let delta_metrics = if fast_batch {
        let mut cov = 0u32;
        for px in rgba.chunks_exact(4) {
            if px[3] > 2 {
                cov += 1;
            }
        }
        yanshi_ink_physics::StrokeDeltaMetrics {
            ink_coverage_px: cov,
            mean_ink_darkness: 0.0,
            actual_bleed_px: 0.0,
            wet_merge_clamped_ratio: outcome.wet_merge_clamped_ratio,
        }
    } else {
        let geom_len_px: f32 = points
            .windows(2)
            .map(|w| {
                let dx = w[1].x - w[0].x;
                let dy = w[1].y - w[0].y;
                (dx * dx + dy * dy).sqrt()
            })
            .sum();
        compute_delta_metrics_stroke(
            &rgba,
            size_px * 0.5,
            geom_len_px,
            outcome.wet_merge_clamped_ratio,
        )
    };

    if outcome.dirty_rect.is_empty() || rgba.is_empty() {
        return Ok(json!({
            "ok": true,
            "landed": false,
            "painted_pixels": 0,
            "ink_footprint_pixels": 0,
            "layer_id": layer_id,
            "v4_physics": {
                "active_fluid_tiles": outcome.active_fluid_tiles,
                "reclaimed_tiles": outcome.reclaimed_tiles,
                "estimated_memory_bytes": mem_bytes,
                "pigment_type": resolved_pigment.id,
                "ink_coverage_px": 0,
                "mean_ink_darkness": 0.0,
                "actual_bleed_px": 0.0,
                "wet_merge_clamped_ratio": 0.0,
                "effective_ink_density": 0.0,
            },
            "reservoir_remaining": outcome.reservoir_remaining.as_ref().map(BrushReservoirState::remaining_json),
        }));
    }

    let blob = ctx.workspace.store().put(&rgba)?;
    // V4.6.1 修复：V4 物理引擎在 `apply_stroke_with_delta` 中已通过 `wet_overlap_ceiling` 完成同浓度湿墨融合，
    // 导出的 `rgba` 是精确反向增量 Delta（满足 (1-a_old)*(1-a_delta)=(1-a_new)）。
    // 若再用 `ink_wet_merge` 二次叠合增量 Delta，会导致高含水淡墨被二次截断甚至隐形；
    // 因此透明水墨 Delta 统一走精确光学 `ink_multiply` 还原物理层的 `a_new`（非湿墨上限处仍保持墨色叠加）。
    let is_spectral_opaque = |name: &str| {
        let km = yanshi_ink_physics::spectral_engine::km8::TileSlotSpec::from_pigment_name(name);
        let s_avg = km.s_spec.iter().sum::<f32>() / (km.s_spec.len().max(1) as f32);
        s_avg >= 0.35
    };
    let dip_has_opaque_mineral = three_tone_dip_val
        .and_then(Value::as_object)
        .is_some_and(|dip| {
            ["base", "waist", "tip"].iter().any(|k| {
                dip.get(*k)
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
                    .is_some_and(|name| {
                        PigmentPhysicsSpec::resolve(name).is_opaque_mineral
                            || is_spectral_opaque(name)
                    })
            })
        });
    let is_opaque_mineral_stroke = resolved_pigment.is_opaque_mineral
        || is_spectral_opaque(&resolved_pigment.id)
        || dip_has_opaque_mineral;
    let effective_blend = match blend_mode_str {
        Some("ink_wet_merge") if !is_opaque_mineral_stroke => Some("ink_multiply"),
        Some("ink_wet_merge") if use_spectral_engine && is_opaque_mineral_stroke => None,
        Some("ink_wet_merge") => Some("ink_wet_merge"),
        Some("ink_multiply") => Some("ink_multiply"),
        Some(_) => None,
        None if !is_opaque_mineral_stroke => Some("ink_multiply"),
        None => None,
    };

    let mut import_args = json!({
        "layer_id": layer_id,
        "bitmap": {
            "blob_hash": blob.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
            "width": outcome.dirty_rect.width(),
            "height": outcome.dirty_rect.height(),
        },
        "region": {
            "x": outcome.dirty_rect.x0,
            "y": outcome.dirty_rect.y0,
            "w": outcome.dirty_rect.width(),
            "h": outcome.dirty_rect.height(),
        },
        "preview": optional_bool(args, "preview").unwrap_or(false),
        "wait_for_render": optional_bool(args, "wait_for_render").unwrap_or(true),
    });
    if let Some(blend) = effective_blend {
        import_args["blend"] = json!(blend);
    }
    if let Some(oid) = args.get("object_id").and_then(Value::as_str) {
        import_args["object_id"] = json!(oid);
    }
    if let Some(gid) = args.get("group_id").and_then(Value::as_str) {
        import_args["group_id"] = json!(gid);
    }
    if let Some(lbl) = args.get("label").and_then(Value::as_str) {
        import_args["label"] = json!(lbl);
    }
    if let Some(clip) = args.get("clip_to_selection").and_then(Value::as_bool) {
        import_args["clip_to_selection"] = json!(clip);
    }
    if let Some(wait) = args.get("wait_for_render").and_then(Value::as_bool) {
        import_args["wait_for_render"] = json!(wait);
    }
    let mut source_meta = serde_json::Map::new();
    if let Some(rem) = &outcome.reservoir_remaining {
        source_meta.insert("v4_physics_reservoir_slot".into(), json!(brush_slot));
        source_meta.insert(
            "v4_physics_reservoir_after".into(),
            serde_json::to_value(rem).unwrap_or(Value::Null),
        );
    }
    let mut stroke_meta_val = json!({
        "layer_id": layer_id,
        "brush": brush_name,
        "brush_slot": brush_slot,
        "size": size_px,
        "use_reservoir": use_reservoir,
        "pigment_type": resolved_pigment.id,
        "paper_type": args.get("paper_type").and_then(Value::as_str).unwrap_or("xuan_raw"),
        "tip_rgb": fallback_tip_rgb,
        "belly_rgb": fallback_belly_rgb,
        "tip_ink": fallback_tip_ink,
        "belly_ink": fallback_belly_ink,
        "water": fallback_water,
        "asymmetric_feather": asymmetric_feather,
        "ink_load_direction": ink_load_dir_str.unwrap_or("auto"),
        "po_mo_wet_gate": po_mo_wet_gate,
        "entry_style": match entry_style {
            EntryStyle::CangFeng => "cang_feng",
            EntryStyle::LuFeng => "lu_feng",
            EntryStyle::QieFeng => "qie_feng",
            EntryStyle::CanTou => "can_tou",
            EntryStyle::Default => "default",
        },
        "exit_style": match exit_style {
            ExitStyle::HuiFeng => "hui_feng",
            ExitStyle::ChuFeng => "chu_feng",
            ExitStyle::XuanZhen => "xuan_zhen",
            ExitStyle::ChuiLu => "chui_lu",
            ExitStyle::YanWei => "yan_wei",
            ExitStyle::ZhuanRound => "zhuan_round",
            ExitStyle::MistFade => "mist_fade",
            ExitStyle::Default => "default",
        },
        "edge_soft": edge_soft,
        "entry_angle_deg": entry_angle_deg,
        "corner_style": match corner_style {
            CornerStyle::Round => "round",
            CornerStyle::SquareChisel => "square_chisel",
            CornerStyle::Auto => "auto",
            CornerStyle::ZhuanUniform => "zhuan_uniform",
        },
        "paper_bite": paper_bite,
        "splay_boost": splay_boost,
        "advection_mode": args.get("advection_mode").and_then(Value::as_str).or(po_mo_str).unwrap_or("normal"),
        "crisp_tip_edge": crisp_tip_edge,
        "nib_aspect_ratio": nib_aspect_ratio,
        "preserve_stroke_width": preserve_stroke_width,
        "nib_angle_deg": nib_angle_deg,
        "wet_overlap_ceiling": wet_overlap_ceiling,
        "corner_pivot_flare": corner_pivot_flare,
        "spline_tension": spline_tension,
        "corner_angle_deg": corner_angle_deg,
        "edge_darkening": edge_darkening,
        "pomo_core_sharpness": pomo_core_sharpness,
        "water_dilutes_ink": water_dilutes_ink,
        "fiber_edge_roughness": fiber_edge_roughness,
        "backrun_strength": backrun_strength,
        "speed_dynamics": speed_dynamics,
        "root_color": root_color,
        "ink_glue": match ink_glue {
            InkGlueKind::SongYan => "songyan",
            InkGlueKind::YouYan => "youyan",
            InkGlueKind::SuMo => "sumo",
            InkGlueKind::JiMo => "jimo",
            InkGlueKind::ZhangMo => "zhangmo",
            InkGlueKind::Default => "default",
        },
        "points": args.get("points").cloned().unwrap_or(Value::Null),
    });
    if let Some(m) = stroke_meta_val.as_object_mut() {
        m.insert("tip_taper_ratio".into(), json!(tip_taper_ratio));
        m.insert("entry_taper_ratio".into(), json!(entry_taper_ratio));
        m.insert("lift_fade_length".into(), json!(lift_fade_length));
        m.insert("exit_feather_spread".into(), json!(exit_feather_spread));
        m.insert("ink_curve".into(), json!(ink_curve_vec));
        m.insert("wet_repulsion".into(), json!(wet_repulsion));
        m.insert(
            "pomo_diffusion_radius_px".into(),
            json!(pomo_diffusion_radius_px),
        );
        m.insert("pomo_feather_softness".into(), json!(pomo_feather_softness));
        m.insert("split_onset_t".into(), json!(split_onset_t));
        m.insert(
            "split_cluster_variance".into(),
            json!(split_cluster_variance),
        );
        m.insert(
            "bristle_split_channel_depth".into(),
            json!(split_channel_depth),
        );
        m.insert(
            "split_transition_width".into(),
            json!(split_transition_width),
        );
        m.insert("split_fan_spread".into(), json!(split_fan_spread));
        m.insert("backrun_rim_strength".into(), json!(backrun_rim_strength));
        m.insert("backrun_rim_width_px".into(), json!(backrun_rim_width_px));
        m.insert("side_edge_asymmetry".into(), json!(side_edge_asymmetry));
        m.insert("depletion_scale".into(), json!(depletion_scale));
        m.insert("reservoir_capacity".into(), json!(reservoir_capacity));
        if ink_floor > 0.0 {
            m.insert("ink_floor".into(), json!(ink_floor));
        }
        if let Some(air) = args.get("airborne_to_next").filter(|v| v.is_array()) {
            m.insert("airborne_to_next".into(), air.clone());
        }
        m.insert("zhuang_ku_phase".into(), json!(zhuang_ku_owned));
        m.insert("couple_alum_layers".into(), json!(couple_alum_owned));
        m.insert("couple_wetness_layers".into(), json!(couple_wet_owned));
        m.insert("centrifugal_splay".into(), json!(centrifugal_splay));
        m.insert("gravity_angle_deg".into(), json!(gravity_angle_deg));
        m.insert("gravity_strength".into(), json!(gravity_strength));
        m.insert("nib_orientation".into(), json!(nib_orientation.as_str()));
        m.insert("nib_offset_deg".into(), json!(nib_offset_deg));
        m.insert("symmetric_wash".into(), json!(symmetric_wash));
        if aged_warmth > 1e-4 {
            m.insert("aged_warmth".into(), json!(aged_warmth));
        }
        m.insert("edge_mode".into(), json!(edge_mode.as_str()));
        if stroke_carryover {
            m.insert("stroke_carryover".into(), json!(true));
        }
        if micro_reverse_hook {
            m.insert("micro_reverse_hook".into(), json!(true));
        }
        if qiansi_connect {
            m.insert("qiansi_connect".into(), json!(true));
        }
        if let Some(ref pc) = req.pressure_curve {
            if let Ok(v) = serde_json::to_value(pc) {
                m.insert("pressure_curve".into(), v);
            }
        }
        if let Some(ref sc) = req.speed_curve {
            if let Ok(v) = serde_json::to_value(sc) {
                m.insert("speed_curve".into(), v);
            }
        }
        if use_spectral_engine {
            m.insert("spectral_engine".into(), json!(true));
        }
        if let Some(lcfg) = leash_cfg_opt {
            if let Ok(v) = serde_json::to_value(lcfg) {
                m.insert("leash_cfg".into(), v);
            }
        }
        if let Some(w_mm) = canvas_width_mm_opt {
            m.insert("canvas_width_mm".into(), json!(w_mm));
        }
        if let Some(sm) = args.get("sim_mode").and_then(Value::as_str) {
            m.insert("sim_mode".into(), json!(sm));
        }
        if let Some(dip) = three_tone_dip_val {
            m.insert("three_tone_dip".into(), dip.clone());
        }
        if cun_ca.is_enabled() {
            let lf_str = match cun_ca.lateral_fade {
                CunCaLateralFade::None => "none",
                CunCaLateralFade::Left => "left",
                CunCaLateralFade::Right => "right",
                CunCaLateralFade::Both => "both",
            };
            m.insert(
                "cun_ca".into(),
                json!({
                    "style": cun_ca.style.as_str(),
                    "roughness": cun_ca.roughness,
                    "paper_skip": cun_ca.paper_skip,
                    "width_jitter": cun_ca.width_jitter,
                    "lateral_fade": lf_str,
                    "lateral_fade_strength": cun_ca.lateral_fade_strength,
                }),
            );
        }
    }
    if let Some(m) = stroke_meta_val.as_object_mut() {
        m.insert("side_ink_gradient".into(), json!(side_ink_gradient));
        m.insert("dry_edge_crispness".into(), json!(dry_edge_crispness));
        m.insert("ink_floor_luma".into(), json!(ink_floor_luma));
    }
    source_meta.insert("v4_physics_stroke".into(), stroke_meta_val);
    import_args["source"] = Value::Object(source_meta);

    let mut resp = write_import_image(ctx, &import_args)?;
    update_cached_fingerprint(ctx);

    if let Some(obj) = resp.as_object_mut() {
        obj.insert(
            "landed".to_string(),
            json!(delta_metrics.ink_coverage_px > 0),
        );
        obj.insert(
            "painted_pixels".to_string(),
            json!(delta_metrics.ink_coverage_px),
        );
        obj.insert(
            "ink_footprint_pixels".to_string(),
            json!(delta_metrics.ink_coverage_px),
        );
        obj.insert(
            "v4_physics".to_string(),
            json!({
                    "active_fluid_tiles": outcome.active_fluid_tiles,
                    "reclaimed_tiles": outcome.reclaimed_tiles,
                    "estimated_memory_bytes": mem_bytes,
                    "pigment_type": resolved_pigment.id,
                    "wetness_window": wetness_window,
            "column_rhythm": column_rhythm_meta,
            "zhuang_ku_phase": zhuang_ku_owned,
            "depletion_scale": depletion_scale,
            "reservoir_capacity": reservoir_capacity,
            "ink_coverage_px": delta_metrics.ink_coverage_px,
            "mean_ink_darkness": (delta_metrics.mean_ink_darkness * 1000.0).round() / 1000.0,
            "actual_bleed_px": (delta_metrics.actual_bleed_px * 100.0).round() / 100.0,
            "wet_merge_clamped_ratio": (delta_metrics.wet_merge_clamped_ratio * 1000.0).round() / 1000.0,
            "effective_ink_density": (outcome.effective_ink_density * 1000.0).round() / 1000.0,
                }),
        );
        if let Some(rem) = &outcome.reservoir_remaining {
            obj.insert("reservoir_remaining".to_string(), rem.remaining_json());
        }
        if let Some(rep) = &outcome.leash_report {
            // 墨尽/钳位响亮回执：warnings 供 Agent 立即看见，leash_report 回显生效配置。
            let mut warnings: Vec<String> = rep.clamped_inputs.clone();
            if rep.ink_exhausted {
                warnings.push(format!(
                    "ink exhausted at arc {:.1} mm; stroke stopped depositing (final_load={:.3})",
                    rep.exhausted_at_arc_mm.unwrap_or(0.0),
                    rep.final_load
                ));
            }
            if !warnings.is_empty() {
                obj.insert("warnings".to_string(), json!(warnings));
            }
            obj.insert(
                "leash_report".to_string(),
                serde_json::to_value(rep).unwrap_or(Value::Null),
            );
        }
    }
    Ok(resp)
}

/// Region argument in either `{x, y, w, h}` or `[x, y, w, h]` form.
fn region_xywh(args: &Value) -> Option<(f64, f64, f64, f64)> {
    let reg = args.get("region")?;
    if let Some(a) = reg.as_array() {
        if a.len() != 4 {
            return None;
        }
        let v: Option<Vec<f64>> = a.iter().map(Value::as_f64).collect();
        let v = v?;
        return Some((v[0], v[1], v[2], v[3]));
    }
    let o = reg.as_object()?;
    let get = |keys: &[&str]| keys.iter().find_map(|k| o.get(*k).and_then(Value::as_f64));
    Some((
        get(&["x"]).unwrap_or(0.0),
        get(&["y"]).unwrap_or(0.0),
        get(&["w", "width"]).unwrap_or(f64::MAX),
        get(&["h", "height"]).unwrap_or(f64::MAX),
    ))
}

/// ENH-6：原图/画布水墨结构分析辅助工具（`analyze_ink_structure`）。
///
/// 输入当前文档区域或外部参考图路径，返回：
/// - 建议宣纸底色与纸质类型；
/// - 主墨色与冷暖墨性（松烟/油烟/茶墨）；
/// - 墨分五色（焦/浓/重/淡/清）灰度阈值与面积占比；
/// - 主导笔触方向场摘要（主方向角、各向异性/连贯度、建议笔刷与 V4 参数）。
pub(super) fn read_analyze_ink_structure(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let (img_w, img_h, rgba): (u32, u32, Vec<u8>) =
        if let Some(path_str) = args.get("path").and_then(Value::as_str) {
            let export_dir = export_root_for(ctx.workspace.root_path());
            let (bytes, _) = crate::file_source::resolve_local_image_path(
                path_str,
                ctx.workspace.root_path(),
                &export_dir,
                crate::file_source::max_upload_bytes(),
            )?;
            if let Some((w, h, px)) = yanshi_render::png::decode_png(&bytes) {
                (w, h, px)
            } else {
                let dyn_img = image::load_from_memory(&bytes).map_err(|e| {
                    YanshiError::new(
                        ErrorCode::InvalidArgument,
                        ErrorContext::detail(format!("解码参考图 {path_str} 失败：{e}")),
                    )
                })?;
                let rgba_img = dyn_img.to_rgba8();
                (rgba_img.width(), rgba_img.height(), rgba_img.into_raw())
            }
        } else {
            let doc_id = args
                .get("doc_id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| ctx.doc_id.clone());
            let doc = ctx.workspace.document_mut(&doc_id)?;
            let st = doc.state();
            let (cw, ch) = (st.width, st.height);
            if cw == 0 || ch == 0 {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail("文档画布尺寸为空，无法分析水墨结构"),
                ));
            }
            let region = if let Some((rx, ry, rw, rh)) = region_xywh(args) {
                let rx = rx.max(0.0);
                let ry = ry.max(0.0);
                let rw = rw.min(cw as f64).clamp(1.0, (cw as f64 - rx).max(1.0));
                let rh = rh.min(ch as f64).clamp(1.0, (ch as f64 - ry).max(1.0));
                Bbox::new(rx, ry, rw, rh)
            } else {
                Bbox::new(0.0, 0.0, cw as f64, ch as f64)
            };
            doc.render_region_raw(region)?
        };

    // 若给出了外图 + region，按 region 裁剪
    let (rx0, ry0, rw, rh) = if args.get("path").is_some() {
        if let Some((rx, ry, rw, rh)) = region_xywh(args) {
            let x0 = (rx.max(0.0) as u32).min(img_w.saturating_sub(1));
            let y0 = (ry.max(0.0) as u32).min(img_h.saturating_sub(1));
            let w = (rw.min(img_w as f64) as u32).clamp(1, img_w.saturating_sub(x0).max(1));
            let h = (rh.min(img_h as f64) as u32).clamp(1, img_h.saturating_sub(y0).max(1));
            (x0, y0, w, h)
        } else {
            (0, 0, img_w, img_h)
        }
    } else {
        (0, 0, img_w, img_h)
    };

    // 自适应步长，确保 4K 原图分析也在 < 5ms 内完成
    let stride = (((rw as u64 * rh as u64) as f64 / 65536.0).sqrt().ceil() as u32).max(1);
    let mut lum_hist = [0u64; 256];
    let mut bright_rgb_sum = [0u64; 3];
    let mut bright_cnt = 0u64;
    let mut dark_rgb_sum = [0u64; 3];
    let mut dark_cnt = 0u64;
    let mut total_px = 0u64;

    // 墨分五色统计（焦/浓/重/淡/清/留白）
    let mut c_jiao = 0u64;
    let mut c_nong = 0u64;
    let mut c_zhong = 0u64;
    let mut c_dan = 0u64;
    let mut c_qing = 0u64;
    let mut c_blank = 0u64;

    // 结构张量累加（主导笔触方向场）
    let mut j_xx = 0.0f64;
    let mut j_yy = 0.0f64;
    let mut j_xy = 0.0f64;
    let mut grad_sum = 0.0f64;
    let mut grad_cnt = 0u64;

    let sample_lum = |x: u32, y: u32| -> (u8, u8, u8, u8) {
        let off = ((y as usize) * (img_w as usize) + (x as usize)) * 4;
        let r = rgba[off];
        let g = rgba[off + 1];
        let b = rgba[off + 2];
        let a = rgba[off + 3];
        // 将透明像素视为宣纸底白（246）
        let af = f32::from(a) * (1.0 / 255.0);
        let er = (f32::from(r) * af + 246.0 * (1.0 - af)).round() as u8;
        let eg = (f32::from(g) * af + 241.0 * (1.0 - af)).round() as u8;
        let eb = (f32::from(b) * af + 231.0 * (1.0 - af)).round() as u8;
        let l =
            ((77u32 * u32::from(er) + 150u32 * u32::from(eg) + 29u32 * u32::from(eb)) >> 8) as u8;
        (er, eg, eb, l)
    };

    let y_end = ry0 + rh;
    let x_end = rx0 + rw;
    let mut y = ry0;
    while y < y_end {
        let mut x = rx0;
        while x < x_end {
            let (r, g, b, l) = sample_lum(x, y);
            lum_hist[l as usize] += 1;
            total_px += 1;
            if l >= 218 {
                bright_rgb_sum[0] += u64::from(r);
                bright_rgb_sum[1] += u64::from(g);
                bright_rgb_sum[2] += u64::from(b);
                bright_cnt += 1;
            } else if l <= 68 {
                dark_rgb_sum[0] += u64::from(r);
                dark_rgb_sum[1] += u64::from(g);
                dark_rgb_sum[2] += u64::from(b);
                dark_cnt += 1;
            }
            match l {
                0..=32 => c_jiao += 1,
                33..=78 => c_nong += 1,
                79..=132 => c_zhong += 1,
                133..=188 => c_dan += 1,
                189..=226 => c_qing += 1,
                _ => c_blank += 1,
            }
            if x + stride < x_end
                && y + stride < y_end
                && x >= rx0 + stride
                && y >= ry0 + stride
                && l < 224
            {
                let lx0 = f64::from(sample_lum(x - stride, y).3);
                let lx1 = f64::from(sample_lum(x + stride, y).3);
                let ly0 = f64::from(sample_lum(x, y - stride).3);
                let ly1 = f64::from(sample_lum(x, y + stride).3);
                let gx = (lx1 - lx0) * 0.5;
                let gy = (ly1 - ly0) * 0.5;
                let gmag = (gx * gx + gy * gy).sqrt();
                if gmag > 6.0 {
                    // 笔触切向垂直于灰度梯度 (tx, ty) = (-gy, gx)
                    let tx = -gy;
                    let ty = gx;
                    j_xx += tx * tx;
                    j_yy += ty * ty;
                    j_xy += tx * ty;
                    grad_sum += gmag;
                    grad_cnt += 1;
                }
            }
            x += stride;
        }
        y += stride;
    }

    let paper_rgb = [
        bright_rgb_sum[0].checked_div(bright_cnt).unwrap_or(246) as u8,
        bright_rgb_sum[1].checked_div(bright_cnt).unwrap_or(241) as u8,
        bright_rgb_sum[2].checked_div(bright_cnt).unwrap_or(231) as u8,
    ];
    let ink_rgb = [
        dark_rgb_sum[0].checked_div(dark_cnt).unwrap_or(18) as u8,
        dark_rgb_sum[1].checked_div(dark_cnt).unwrap_or(17) as u8,
        dark_rgb_sum[2].checked_div(dark_cnt).unwrap_or(16) as u8,
    ];

    let warm_delta = i32::from(paper_rgb[0]) - i32::from(paper_rgb[2]);
    let suggested_paper_type = if warm_delta >= 22 {
        "xuan_aged"
    } else if warm_delta >= 8 {
        "xuan_raw"
    } else {
        "xuan_semi"
    };
    let ink_warmth = i32::from(ink_rgb[0]) - i32::from(ink_rgb[2]);
    let suggested_pigment = if ink_warmth >= 8 {
        "tea_ink"
    } else if ink_warmth <= -4 {
        "pine_soot"
    } else {
        "oil_soot"
    };

    let total_f = total_px.max(1) as f64;
    let pct = |c: u64| ((c as f64 / total_f) * 1000.0).round() / 10.0;

    // 计算结构张量主方向角与相干性（anisotropy / coherence）
    let diff = j_xx - j_yy;
    let trace = (j_xx + j_yy).max(1e-9);
    let disc = (diff * diff + 4.0 * j_xy * j_xy).sqrt();
    let coherence = (disc / trace).clamp(0.0, 1.0);
    let dominant_angle_deg = (0.5 * (2.0 * j_xy).atan2(diff).to_degrees()).rem_euclid(180.0);
    let mean_edge_strength = if grad_cnt > 0 {
        grad_sum / grad_cnt as f64
    } else {
        0.0
    };

    let dan_ratio = (c_dan + c_qing) as f64 / total_f;
    let jiao_ratio = (c_jiao + c_nong) as f64 / total_f;
    let recommended_brush = if coherence > 0.65 && mean_edge_strength > 36.0 {
        "maobi-langhao"
    } else if dan_ratio > jiao_ratio * 1.3 {
        "maobi-yanghao-wash"
    } else {
        "maobi-jianhao"
    };
    let recommended_splay_boost = if mean_edge_strength > 42.0 && coherence > 0.5 {
        0.35
    } else {
        0.0
    };
    let recommended_po_mo = if dan_ratio > 0.12 && jiao_ratio > 0.05 {
        "nong_po_dan"
    } else {
        "none"
    };
    let recommended_water_load = if dan_ratio > 0.25 { 0.82 } else { 0.58 };

    Ok(json!({
        "ok": true,
        "region": { "x": rx0, "y": ry0, "w": rw, "h": rh },
        "sampled_pixels": total_px,
        "paper_base_color": {
            "hex": format!("#{:02X}{:02X}{:02X}", paper_rgb[0], paper_rgb[1], paper_rgb[2]),
            "rgb": paper_rgb,
            "suggested_paper_type": suggested_paper_type,
        },
        "primary_ink_color": {
            "hex": format!("#{:02X}{:02X}{:02X}", ink_rgb[0], ink_rgb[1], ink_rgb[2]),
            "rgb": ink_rgb,
            "suggested_pigment_type": suggested_pigment,
        },
        "five_ink_tones": {
            "jiao_mo":  { "lum_range": [0, 32],   "pct": pct(c_jiao) },
            "nong_mo":  { "lum_range": [33, 78],  "pct": pct(c_nong) },
            "zhong_mo": { "lum_range": [79, 132], "pct": pct(c_zhong) },
            "dan_mo":   { "lum_range": [133, 188],"pct": pct(c_dan) },
            "qing_mo":  { "lum_range": [189, 226],"pct": pct(c_qing) },
            "paper_blank_pct": pct(c_blank),
        },
        "orientation_field": {
            "dominant_angle_deg": (dominant_angle_deg * 10.0).round() / 10.0,
            "coherence": (coherence * 1000.0).round() / 1000.0,
            "mean_edge_strength": (mean_edge_strength * 10.0).round() / 10.0,
            "recommended_brush": recommended_brush,
            "recommended_splay_boost": recommended_splay_boost,
            "recommended_po_mo": recommended_po_mo,
            "recommended_water_load": recommended_water_load,
        },
    }))
}

/// V4.7 独立只读干湿度窗口探测工具：支持落笔前查询指定图层（及可选跨层耦合图层）区域的实时含水状态与破墨时机。
pub(super) fn read_query_wetness_window(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let (cw_u, ch_u) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width.max(1), d.state().height.max(1)))
        .unwrap_or((1024, 1024));
    let cw = cw_u as i32;
    let ch = ch_u as i32;
    let rect = if let Some(r) = args.get("region").and_then(Value::as_object) {
        let x = r.get("x").and_then(Value::as_f64).unwrap_or(0.0).floor() as i32;
        let y = r.get("y").and_then(Value::as_f64).unwrap_or(0.0).floor() as i32;
        let w = r
            .get("w")
            .and_then(Value::as_f64)
            .unwrap_or(cw as f64)
            .ceil() as i32;
        let h = r
            .get("h")
            .and_then(Value::as_f64)
            .unwrap_or(ch as f64)
            .ceil() as i32;
        PixelRect {
            x0: x.clamp(0, cw),
            y0: y.clamp(0, ch),
            x1: (x + w).clamp(0, cw),
            y1: (y + h).clamp(0, ch),
        }
    } else {
        PixelRect {
            x0: 0,
            y0: 0,
            x1: cw,
            y1: ch,
        }
    };
    let couple_owned: Vec<String> = args
        .get("couple_layers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let couple_refs: Vec<&str> = couple_owned.iter().map(String::as_str).collect();

    let report = with_synced_world(ctx, |world| {
        world.query_wetness_window_coupled(&layer_id, &couple_refs, rect)
    });
    let ready_for_pomo = report.phase == "semi_dry_optimal" || report.phase == "wet";
    Ok(json!({
        "layer_id": layer_id,
        "region": {
            "x": rect.x0,
            "y": rect.y0,
            "w": (rect.x1 - rect.x0).max(0),
            "h": (rect.y1 - rect.y0).max(0),
        },
        "couple_layers": couple_owned,
        "wetness_window": report,
        "ready_for_pomo": ready_for_pomo,
    }))
}

/// V4.8 P1-3 全画布/单层时间轴自然风干推进工具：
/// 按纸性蒸发系数推进活跃湿墨瓦片蒸发与微弱余渗，自动回收已干瓦片，并返回最新 `wetness_window` 与 `ready_for_pomo`。
pub(super) fn write_advance_drying(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let all_layers = optional_bool(args, "all_layers").unwrap_or(false);
    let layer_id_opt = args.get("layer_id").and_then(Value::as_str);
    if !all_layers && layer_id_opt.is_none() {
        let _ = require_str(args, "layer_id")?;
    }
    let blot_strength = args
        .get("blot_strength")
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32)
        .unwrap_or(0.0);
    let explicit_seconds = args.get("seconds").and_then(Value::as_f64);
    let seconds = explicit_seconds
        .unwrap_or(if blot_strength > 1e-4 { 0.0 } else { 18.0 })
        .clamp(0.0, 300.0) as f32;

    let (dirty_rect, reclaimed_tiles, blotted_tiles, report, active_tiles) =
        with_synced_world(ctx, |world| {
            let mut dirty = PixelRect::empty();
            let mut rec = 0usize;
            let mut blotted = 0usize;
            let mut rep = None;
            if blot_strength > 1e-4 {
                let (bd, bt, brep) = if all_layers {
                    world.blot_all_layers(blot_strength)
                } else {
                    world.blot_layer(layer_id_opt.unwrap_or("ink"), blot_strength)
                };
                dirty = dirty.union(bd);
                blotted = bt;
                rep = Some(brep);
            }
            if seconds >= 0.5 || rep.is_none() {
                let eff_sec = seconds.max(0.5);
                let (dd, drec, drep) = if all_layers {
                    world.advance_drying_all(eff_sec)
                } else {
                    world.advance_drying(layer_id_opt.unwrap_or("ink"), eff_sec)
                };
                dirty = dirty.union(dd);
                rec = drec;
                rep = Some(drep);
            }
            (
                dirty,
                rec,
                blotted,
                rep.unwrap(),
                world.total_active_fluid_tiles(),
            )
        });
    let ready_for_pomo = report.phase == "semi_dry_optimal" || report.phase == "wet";
    Ok(json!({
        "ok": true,
        "all_layers": all_layers,
        "layer_id": layer_id_opt,
        "seconds": seconds,
        "blot_strength": blot_strength,
        "blotted_tiles": blotted_tiles,
        "reclaimed_tiles": reclaimed_tiles,
        "active_fluid_tiles": active_tiles,
        "dirty_region": {
            "x": dirty_rect.x0,
            "y": dirty_rect.y0,
            "w": dirty_rect.width(),
            "h": dirty_rect.height(),
        },
        "wetness_window": report,
        "ready_for_pomo": ready_for_pomo,
    }))
}

/// V4.9 P0-2b：原生写意泼墨大块面原语（`ink_wash_patch`）。
/// 直接在双相毛细流体场内按闭合多边形（支持任意 `holes` 留白孔洞）注入水膜与墨量，
/// 内部零排线接缝、外缘经宣纸纤维毛细渗化形成自然有机咬边，并自动记录沿 `flow_axis_deg` 的延时渐进主轴。
pub(super) fn write_ink_wash_patch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let polygon = parse_polygon_2d(args.get("polygon"));
    if polygon.len() < 3 {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("ink_wash_patch 需要至少 3 个顶点的闭合多边形 polygon"),
        ));
    }
    let holes_owned = parse_holes_2d(args.get("holes"));
    let holes_slices: Vec<&[[f32; 2]]> = holes_owned.iter().map(Vec::as_slice).collect();

    let flow_axis_deg = args
        .get("flow_axis_deg")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or_else(|| estimate_polygon_flow_axis_deg(&polygon));

    let rgb = parse_rgb_value(args.get("color"), [22, 22, 24]);
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(0.85)
        .clamp(0.05, 1.0) as f32;
    let pigment_type = args
        .get("pigment_type")
        .or_else(|| args.get("ink_type"))
        .and_then(Value::as_str)
        .unwrap_or("pine_soot");
    let paper_type_str = args
        .get("paper_type")
        .and_then(Value::as_str)
        .unwrap_or("xuan_raw");
    let paper_kind = XuanPaperKind::parse(paper_type_str);

    let wet_obj = args.get("wet_ink").and_then(Value::as_object);
    let water = wet_obj
        .and_then(|o| o.get("water"))
        .or_else(|| args.get("water"))
        .and_then(Value::as_f64)
        .unwrap_or(0.68)
        .clamp(0.05, 1.0) as f32;
    let fiber_edge_roughness = wet_obj
        .and_then(|o| o.get("fiber_edge_roughness"))
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.5) as f32;
    let default_evolve = yanshi_ink_physics::adaptive_evolve_steps(water, false).min(12);
    let evolve_steps = wet_obj
        .and_then(|o| o.get("evolve_steps"))
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(default_evolve);
    let water_dilutes_ink = wet_obj
        .and_then(|o| {
            o.get("water_dilutes_ink")
                .or_else(|| o.get("water_dilutes"))
        })
        .or_else(|| args.get("water_dilutes_ink"))
        .or_else(|| args.get("water_dilutes"))
        .map(|v| {
            if let Some(b) = v.as_bool() {
                if b {
                    0.55
                } else {
                    0.0
                }
            } else {
                v.as_f64().unwrap_or(0.55) as f32
            }
        })
        .unwrap_or(0.55)
        .clamp(0.0, 1.0);
    let backrun_strength = wet_obj
        .and_then(|o| o.get("backrun_strength"))
        .and_then(Value::as_f64)
        .unwrap_or(0.35)
        .clamp(0.0, 1.0) as f32;
    let edge_darkening = wet_obj
        .and_then(|o| o.get("edge_darkening"))
        .and_then(Value::as_f64)
        .map(|v| v.clamp(0.0, 1.0) as f32);

    let ink_gradient = args
        .get("ink_gradient")
        .and_then(Value::as_object)
        .map(|g| WashPatchGradient {
            from_dark: g.get("from_dark").and_then(Value::as_f64).unwrap_or(0.85) as f32,
            to_dark: g.get("to_dark").and_then(Value::as_f64).unwrap_or(0.35) as f32,
            axis_deg: g
                .get("axis_deg")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(flow_axis_deg),
        });

    let grav_obj = wet_obj
        .and_then(|o| o.get("gravity_tilt"))
        .or_else(|| args.get("gravity_tilt"))
        .and_then(Value::as_object);
    let gravity_angle_deg = grav_obj
        .and_then(|o| o.get("angle_deg"))
        .and_then(Value::as_f64)
        .unwrap_or(90.0) as f32;
    let gravity_strength = grav_obj
        .and_then(|o| o.get("strength"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;

    let parse_str_list = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut couple_alum_owned = parse_str_list(
        args.get("couple_alum_layers")
            .or_else(|| wet_obj.and_then(|o| o.get("couple_alum_layers"))),
    );
    let mut couple_wet_owned = parse_str_list(
        args.get("couple_wetness_layers")
            .or_else(|| wet_obj.and_then(|o| o.get("couple_wetness_layers"))),
    );
    for id in parse_str_list(
        args.get("couple_layers")
            .or_else(|| wet_obj.and_then(|o| o.get("couple_layers"))),
    ) {
        if !couple_alum_owned.contains(&id) {
            couple_alum_owned.push(id.clone());
        }
        if !couple_wet_owned.contains(&id) {
            couple_wet_owned.push(id);
        }
    }
    let couple_alum_refs: Vec<&str> = couple_alum_owned.iter().map(String::as_str).collect();
    let couple_wet_refs: Vec<&str> = couple_wet_owned.iter().map(String::as_str).collect();

    let blend_mode_str = args.get("blend_mode").and_then(Value::as_str);
    let wet_overlap_ceiling = args
        .get("wet_overlap_ceiling")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(if blend_mode_str == Some("ink_wet_merge") {
            0.85
        } else {
            0.0
        })
        .clamp(0.0, 1.0);

    let atom_seq = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| d.state().head_seq.saturating_add(1))
        .unwrap_or(1);

    let req = InkWashPatchRequest {
        layer_id: &layer_id,
        atom_seq,
        polygon: &polygon,
        holes: &holes_slices,
        rgb,
        ink_amount: opacity,
        water,
        pigment_type,
        paper_kind,
        fiber_edge_roughness,
        evolve_steps,
        water_dilutes_ink,
        backrun_strength,
        edge_darkening,
        ink_gradient: ink_gradient.clone(),
        gravity_angle_deg,
        gravity_strength,
        couple_alum_layers: &couple_alum_refs,
        couple_wetness_layers: &couple_wet_refs,
        wet_overlap_ceiling,
        flow_axis_deg: Some(flow_axis_deg),
        aged_warmth: args
            .get("aged_warmth")
            .or_else(|| wet_obj.and_then(|o| o.get("aged_warmth")))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 1.0) as f32,
    };
    let max_active_tiles_override = args
        .get("max_active_fluid_tiles")
        .or_else(|| wet_obj.and_then(|o| o.get("max_active_fluid_tiles")))
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(32, 1024));

    let (outcome, rgba, mem_bytes, resolved_pigment, wetness_window) =
        with_synced_world(ctx, |world| {
            if let Some(mt) = max_active_tiles_override {
                world.max_active_fluid_tiles = mt;
            }
            let (outcome, rgba) = world.apply_wash_patch_with_delta(&req);
            let mem = world.estimated_memory_bytes();
            let resolved = PigmentPhysicsSpec::resolve(pigment_type);
            let wet_win = world.query_wetness_window(&layer_id, outcome.dirty_rect);
            (outcome, rgba, mem, resolved, wet_win)
        });

    let delta_metrics = compute_delta_metrics_patch(
        &rgba,
        &polygon,
        &holes_slices,
        outcome.wet_merge_clamped_ratio,
    );

    if outcome.dirty_rect.is_empty() || rgba.is_empty() {
        return Ok(json!({
            "ok": true,
            "layer_id": layer_id,
            "flow_axis_deg": flow_axis_deg,
            "v4_physics": {
                "active_fluid_tiles": outcome.active_fluid_tiles,
                "reclaimed_tiles": outcome.reclaimed_tiles,
                "estimated_memory_bytes": mem_bytes,
                "pigment_type": resolved_pigment.id,
                "ink_coverage_px": 0,
                "mean_ink_darkness": 0.0,
                "actual_bleed_px": 0.0,
                "wet_merge_clamped_ratio": 0.0,
            },
        }));
    }

    // 计算沿 flow_axis_deg 的渐进主轴端点（供 export_timelapse substroke_progression 沿主轴自然刷开）
    let rad = flow_axis_deg.to_radians();
    let (ax, ay) = (rad.cos(), rad.sin());
    let mut cx_sum = 0.0f32;
    let mut cy_sum = 0.0f32;
    let mut pmin = f32::INFINITY;
    let mut pmax = f32::NEG_INFINITY;
    for &[x, y] in &polygon {
        cx_sum += x;
        cy_sum += y;
        let proj = x * ax + y * ay;
        pmin = pmin.min(proj);
        pmax = pmax.max(proj);
    }
    let inv_n = 1.0 / polygon.len() as f32;
    let (mx, my) = (cx_sum * inv_n, cy_sum * inv_n);
    let mproj = mx * ax + my * ay;
    let p_start = [mx + (pmin - mproj) * ax, my + (pmin - mproj) * ay];
    let p_end = [mx + (pmax - mproj) * ax, my + (pmax - mproj) * ay];

    let blob = ctx.workspace.store().put(&rgba)?;
    let km_wash = yanshi_ink_physics::spectral_engine::km8::TileSlotSpec::from_pigment_name(
        &resolved_pigment.id,
    );
    let wash_s_avg = km_wash.s_spec.iter().sum::<f32>() / (km_wash.s_spec.len().max(1) as f32);
    let is_opaque_mineral_wash = resolved_pigment.is_opaque_mineral || wash_s_avg >= 0.35;
    let effective_blend = match blend_mode_str {
        Some("ink_wet_merge") if !is_opaque_mineral_wash => Some("ink_multiply"),
        Some("ink_wet_merge") => Some("ink_wet_merge"),
        Some("ink_multiply") => Some("ink_multiply"),
        Some(_) => None,
        None if !is_opaque_mineral_wash => Some("ink_multiply"),
        None => None,
    };

    let mut import_args = json!({
        "layer_id": layer_id,
        "bitmap": {
            "blob_hash": blob.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
            "width": outcome.dirty_rect.width(),
            "height": outcome.dirty_rect.height(),
        },
        "region": {
            "x": outcome.dirty_rect.x0,
            "y": outcome.dirty_rect.y0,
            "w": outcome.dirty_rect.width(),
            "h": outcome.dirty_rect.height(),
        },
        "preview": optional_bool(args, "preview").unwrap_or(false),
        "wait_for_render": optional_bool(args, "wait_for_render").unwrap_or(true),
    });
    if let Some(blend) = effective_blend {
        import_args["blend"] = json!(blend);
    }
    if let Some(oid) = args.get("object_id").and_then(Value::as_str) {
        import_args["object_id"] = json!(oid);
    }
    if let Some(gid) = args.get("group_id").and_then(Value::as_str) {
        import_args["group_id"] = json!(gid);
    }
    if let Some(lbl) = args.get("label").and_then(Value::as_str) {
        import_args["label"] = json!(lbl);
    }
    if let Some(clip) = args.get("clip_to_selection").and_then(Value::as_bool) {
        import_args["clip_to_selection"] = json!(clip);
    }
    if let Some(wait) = args.get("wait_for_render").and_then(Value::as_bool) {
        import_args["wait_for_render"] = json!(wait);
    }

    let mut patch_meta = serde_json::Map::new();
    patch_meta.insert("layer_id".into(), json!(layer_id));
    patch_meta.insert("polygon".into(), json!(polygon));
    patch_meta.insert("holes".into(), json!(holes_owned));
    patch_meta.insert("flow_axis_deg".into(), json!(flow_axis_deg));
    patch_meta.insert("flow_axis_polyline".into(), json!([p_start, p_end]));
    patch_meta.insert("rgb".into(), json!(rgb));
    patch_meta.insert("ink_amount".into(), json!(opacity));
    patch_meta.insert("water".into(), json!(water));
    patch_meta.insert("pigment_type".into(), json!(resolved_pigment.id));
    patch_meta.insert("paper_type".into(), json!(paper_type_str));
    patch_meta.insert("fiber_edge_roughness".into(), json!(fiber_edge_roughness));
    patch_meta.insert("evolve_steps".into(), json!(evolve_steps));
    patch_meta.insert("water_dilutes_ink".into(), json!(water_dilutes_ink));
    patch_meta.insert("backrun_strength".into(), json!(backrun_strength));
    patch_meta.insert("edge_darkening".into(), json!(edge_darkening));
    if let Some(g) = &ink_gradient {
        patch_meta.insert(
            "ink_gradient".into(),
            json!({
                "from_dark": g.from_dark,
                "to_dark": g.to_dark,
                "axis_deg": g.axis_deg,
            }),
        );
    }
    patch_meta.insert("gravity_angle_deg".into(), json!(gravity_angle_deg));
    patch_meta.insert("gravity_strength".into(), json!(gravity_strength));
    patch_meta.insert("couple_alum_layers".into(), json!(couple_alum_owned));
    patch_meta.insert("couple_wetness_layers".into(), json!(couple_wet_owned));
    patch_meta.insert("wet_overlap_ceiling".into(), json!(wet_overlap_ceiling));
    if req.aged_warmth > 1e-4 {
        patch_meta.insert("aged_warmth".into(), json!(req.aged_warmth));
    }

    let mut source_meta = serde_json::Map::new();
    source_meta.insert("v4_physics_patch".into(), Value::Object(patch_meta));
    import_args["source"] = Value::Object(source_meta);

    let mut resp = write_import_image(ctx, &import_args)?;
    update_cached_fingerprint(ctx);

    if let Some(obj) = resp.as_object_mut() {
        obj.insert(
            "flow_axis_deg".into(),
            json!((flow_axis_deg * 100.0).round() / 100.0),
        );
        obj.insert(
            "v4_physics".to_string(),
            json!({
                "active_fluid_tiles": outcome.active_fluid_tiles,
                "reclaimed_tiles": outcome.reclaimed_tiles,
                "estimated_memory_bytes": mem_bytes,
                "pigment_type": resolved_pigment.id,
                "wetness_window": wetness_window,
                "ink_coverage_px": delta_metrics.ink_coverage_px,
                "mean_ink_darkness": (delta_metrics.mean_ink_darkness * 1000.0).round() / 1000.0,
                "actual_bleed_px": (delta_metrics.actual_bleed_px * 100.0).round() / 100.0,
                "wet_merge_clamped_ratio": (delta_metrics.wet_merge_clamped_ratio * 1000.0).round() / 1000.0,
            }),
        );
    }
    Ok(resp)
}

/// V5.0 P1-2：整篇书法智能章法与行气规划只读工具（`layout_calligraphy_sheet`）。
pub(super) fn read_layout_calligraphy_sheet(ctx: &ToolContext<'_>, args: &Value) -> Result<Value> {
    let (doc_w, doc_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width as f32, d.state().height as f32))
        .unwrap_or((1200.0, 1600.0));
    let canvas_w = args
        .get("canvas_w")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(doc_w);
    let canvas_h = args
        .get("canvas_h")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(doc_h);
    let columns_text: Vec<String> = args
        .get("columns_text")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if columns_text.is_empty() {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(
                "layout_calligraphy_sheet 需要非空数组 columns_text（每元素为一列竖排文字）",
            ),
        ));
    }
    let style = args
        .get("style")
        .and_then(Value::as_str)
        .unwrap_or("erwang")
        .to_string();
    let margin = args.get("margin").and_then(Value::as_f64).map(|v| v as f32);
    let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(5000);

    let format = args
        .get("format")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let colophon_text = args
        .get("colophon_text")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let enable_grouping = args
        .get("enable_grouping")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let include_timelapse = args
        .get("include_timelapse")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let timelapse_duration_ms = args
        .get("timelapse_duration_ms")
        .and_then(Value::as_u64)
        .unwrap_or(12_000)
        .clamp(1_000, 300_000) as u32;

    let layout = yanshi_ink_physics::rhythm::layout_calligraphy_sheet(
        &yanshi_ink_physics::rhythm::CalligraphySheetRequest {
            canvas_w,
            canvas_h,
            columns_text,
            style,
            margin,
            seed,
            format,
            colophon_text,
            enable_grouping,
        },
    );
    let mut out = json!({
        "ok": true,
        "layout": layout,
    });
    if include_timelapse {
        let schedule = yanshi_ink_physics::rhythm::build_calligraphy_timelapse_schedule(
            &layout,
            timelapse_duration_ms,
        );
        out["timelapse_schedule"] = json!(schedule);
    }
    Ok(out)
}

fn parse_blend_masters(v: Option<&Value>) -> Option<Vec<(String, f32)>> {
    let arr = v?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(pair) = item.as_array() {
            if let (Some(name), Some(w)) = (
                pair.first().and_then(Value::as_str),
                pair.get(1).and_then(Value::as_f64),
            ) {
                out.push((name.to_string(), w as f32));
            }
        } else if let Some(obj) = item.as_object() {
            if let (Some(name), Some(w)) = (
                obj.get("master")
                    .or_else(|| obj.get("id"))
                    .and_then(Value::as_str),
                obj.get("weight").and_then(Value::as_f64),
            ) {
                out.push((name.to_string(), w as f32));
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn parse_material_override_strict(
    args: &Value,
) -> Result<Option<yanshi_ink_physics::hanzi_skeleton::MaterialRigOverride>> {
    use yanshi_ink_physics::hanzi_skeleton::MaterialRigOverride;
    let Some(v) = args.get("material_override") else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    if !v.is_object() {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("material_override 必须为对象（支持局部字段覆写）"),
        ));
    }
    let ov: MaterialRigOverride = serde_json::from_value(v.clone()).map_err(|e| {
        YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!("material_override 参数解析失败：{e}")),
        )
    })?;
    ov.validate()
        .map_err(|msg| YanshiError::new(ErrorCode::InvalidArgument, ErrorContext::detail(msg)))?;
    Ok(Some(ov))
}

/// V7.0 / V7.2.1：全量 9,574 汉字 3D 书写骨架规划、名家风格 DNA（含融合/反向抽取/自我修正）与临摹比对只读工具（`plan_calligraphy_strokes`）。
pub(super) fn read_plan_calligraphy_strokes(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    use yanshi_ink_physics::hanzi_skeleton::{
        apply_dna_delta, compare_stroke_plan, extract_master_dna, hanzi_db_count,
        list_master_style_dnas, parse_attempted_strokes_flexible, plan_calligraphy_strokes,
        MasterStyleDNA, PlanCalligraphyStrokesRequest, PlannedStrokePoint,
    };

    let list_masters = args
        .get("list_masters")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    // V7.2 反向名家风格特征抽取：允许单独传 extract_from_samples 或与 text 同时传
    let extracted_dna = args
        .get("extract_from_samples")
        .and_then(Value::as_array)
        .and_then(|arr| {
            let mut samples: Vec<(String, Vec<Vec<PlannedStrokePoint>>)> =
                Vec::with_capacity(arr.len());
            for item in arr {
                let ch = item
                    .get("char")
                    .and_then(Value::as_str)
                    .unwrap_or("永")
                    .to_string();
                let strokes: Vec<Vec<PlannedStrokePoint>> = item
                    .get("strokes")
                    .and_then(Value::as_array)
                    .and_then(|sa| parse_attempted_strokes_flexible(sa).ok())
                    .unwrap_or_default();
                if !strokes.is_empty() {
                    samples.push((ch, strokes));
                }
            }
            if samples.is_empty() {
                None
            } else {
                let name = args
                    .get("master")
                    .and_then(Value::as_str)
                    .unwrap_or("自定义抽取风格");
                Some(extract_master_dna(&samples, name))
            }
        });

    if text.trim().is_empty() && (list_masters || extracted_dna.is_some()) {
        let mut out = json!({
            "ok": true,
            "hanzi_db_count": hanzi_db_count(),
        });
        if list_masters {
            out["masters"] = json!(list_master_style_dnas());
        }
        if let Some(dna) = extracted_dna {
            out["extracted_dna"] = json!(dna);
        }
        return Ok(out);
    }
    if text.trim().is_empty() {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(
                "plan_calligraphy_strokes 需要非空文本 text（或传 list_masters: true / extract_from_samples）",
            ),
        ));
    }

    let (doc_w, doc_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width as f32, d.state().height as f32))
        .unwrap_or((1024.0, 1024.0));
    let canvas_w = args
        .get("canvas_w")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(doc_w);
    let canvas_h = args
        .get("canvas_h")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(doc_h);

    let material_override = parse_material_override_strict(args)?;
    let dna_override: Option<MasterStyleDNA> = args
        .get("dna_override")
        .filter(|v| v.is_object())
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .or_else(|| extracted_dna.clone());
    let blend_masters = parse_blend_masters(args.get("blend_masters"));

    let req = PlanCalligraphyStrokesRequest {
        text,
        script: args
            .get("script")
            .and_then(Value::as_str)
            .unwrap_or("kaishu")
            .to_string(),
        master: args
            .get("master")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        practice_mode: args
            .get("practice_mode")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        material_override,
        canvas_w,
        canvas_h,
        layout_mode: args
            .get("layout_mode")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        format: args
            .get("format")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        char_size_px: args
            .get("char_size_px")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        origin_x: args
            .get("origin_x")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        origin_y: args
            .get("origin_y")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        include_airborne: args
            .get("include_airborne")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        sample_step_px: args
            .get("sample_step_px")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        seed: args.get("seed").and_then(Value::as_u64).unwrap_or(7000),
        colophon_text: args
            .get("colophon_text")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        colophon_script: args
            .get("colophon_script")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(ToOwned::to_owned),
        enable_inter_char_qiansi: args
            .get("enable_inter_char_qiansi")
            .and_then(Value::as_bool),
        blend_masters,
        dna_override,
        column_spacing_px: args
            .get("column_spacing_px")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        row_spacing_px: args
            .get("row_spacing_px")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        target_box: parse_rect4(args.get("target_box")),
        enable_intra_char_qiansi: args
            .get("enable_intra_char_qiansi")
            .and_then(Value::as_bool),
        dip_every_n_chars: args
            .get("dip_every_n_chars")
            .and_then(Value::as_u64)
            .map(|v| v as usize),
        script_variant: args
            .get("script_variant")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        harvested_radicals: args
            .get("harvested_radicals")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default(),
        taming: args
            .get("taming")
            .and_then(Value::as_f64)
            .map(|v| (v as f32).clamp(0.0, 1.0)),
        rhythm: args
            .get("rhythm")
            .and_then(Value::as_f64)
            .map(|v| (v as f32).clamp(0.0, 1.0)),
    };

    let mut plan = plan_calligraphy_strokes(&req);
    let reference_bbox = parse_rect4(args.get("reference_bbox"));
    let mut reference_snap_val: Option<Value> = None;
    if let Some(ref_layer_id) = args
        .get("reference_layer_id")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
    {
        if let Ok(doc) = ctx.workspace.document_mut(&ctx.doc_id) {
            let bbox = yanshi_core::Bbox {
                x: 0.0,
                y: 0.0,
                w: doc.state().width as f64,
                h: doc.state().height as f64,
            };
            if let Ok((rw, rh, rgba)) = doc.render_region_raw_layer(bbox, ref_layer_id) {
                let report = yanshi_ink_physics::hanzi_skeleton::snap_plan_to_ink_ridge(
                    &mut plan,
                    &rgba,
                    rw,
                    rh,
                    reference_bbox,
                );
                reference_snap_val = Some(json!(report));
            }
        }
    }
    let mut out = json!({
        "ok": true,
        "hanzi_db_count": hanzi_db_count(),
        "plan": plan,
    });
    if let Some(rs) = reference_snap_val {
        out["reference_snap"] = rs;
    }

    if let Some(cmp_arr) = args.get("compare_strokes").and_then(Value::as_array) {
        if let Some(first_char) = plan.characters.first() {
            let attempted = parse_attempted_strokes_flexible(cmp_arr).map_err(|msg| {
                YanshiError::new(ErrorCode::InvalidArgument, ErrorContext::detail(msg))
            })?;
            let report = compare_stroke_plan(first_char, &attempted, &plan.master);
            let patched_dna = apply_dna_delta(&plan.master_dna, &report.suggested_dna_delta);
            out["comparison"] = json!(report);
            out["comparison_patched_dna"] = json!(patched_dna);
        }
    }
    if let Some(dna) = extracted_dna {
        out["extracted_dna"] = json!(dna);
    }
    if list_masters {
        out["masters"] = json!(list_master_style_dnas());
    }
    Ok(out)
}

fn parse_rect4(v: Option<&Value>) -> Option<[f32; 4]> {
    let arr = v?.as_array()?;
    if arr.len() < 4 {
        return None;
    }
    Some([
        arr[0].as_f64()? as f32,
        arr[1].as_f64()? as f32,
        arr[2].as_f64()? as f32,
        arr[3].as_f64()? as f32,
    ])
}

/// V7.5 P1-1：扫描画幅已有墨迹（lod=1 快速下采样）并将题款整体微调至低墨留白区（“字画相让、不压主景”）。
fn apply_avoid_existing_ink(
    plan: &mut yanshi_ink_physics::hanzi_skeleton::CalligraphyStrokePlan,
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    lod_scale: f32,
    canvas_w: f32,
    canvas_h: f32,
) -> Value {
    let w = img_w as usize;
    let h = img_h as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 || plan.characters.is_empty() {
        return json!({ "applied": false, "shift_dx": 0.0, "shift_dy": 0.0 });
    }

    // 计算当前题款整体包围盒
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for ch in plan
        .characters
        .iter()
        .chain(plan.colophon_characters.iter())
    {
        min_x = min_x.min(ch.box_rect[0]);
        min_y = min_y.min(ch.box_rect[1]);
        max_x = max_x.max(ch.box_rect[0] + ch.box_rect[2]);
        max_y = max_y.max(ch.box_rect[1] + ch.box_rect[3]);
    }
    if !min_x.is_finite() {
        return json!({ "applied": false, "shift_dx": 0.0, "shift_dy": 0.0 });
    }

    let inv_scale = 1.0 / lod_scale.max(1.0);
    let sample_overlap = |dx: f32, dy: f32| -> f32 {
        let mut ink_hits = 0u64;
        let mut total = 0u64;
        for ch in plan
            .characters
            .iter()
            .chain(plan.colophon_characters.iter())
        {
            let x0 = (((ch.box_rect[0] + dx) * inv_scale).floor() as isize).clamp(0, w as isize - 1)
                as usize;
            let y0 = (((ch.box_rect[1] + dy) * inv_scale).floor() as isize).clamp(0, h as isize - 1)
                as usize;
            let x1 = (((ch.box_rect[0] + ch.box_rect[2] + dx) * inv_scale).ceil() as isize)
                .clamp(0, w as isize) as usize;
            let y1 = (((ch.box_rect[1] + ch.box_rect[3] + dy) * inv_scale).ceil() as isize)
                .clamp(0, h as isize) as usize;
            let step = ((x1.saturating_sub(x0)).max(y1.saturating_sub(y0)) / 12).max(1);
            let mut y = y0;
            while y < y1 {
                let row = y * w * 4;
                let mut x = x0;
                while x < x1 {
                    let off = row + x * 4;
                    let a = rgba[off + 3];
                    if a > 24 {
                        let luma = (rgba[off] as u32 * 3
                            + rgba[off + 1] as u32 * 6
                            + rgba[off + 2] as u32)
                            / 10;
                        if luma < 210 {
                            ink_hits += 1;
                        }
                    }
                    total += 1;
                    x += step;
                }
                y += step;
            }
        }
        if total == 0 {
            0.0
        } else {
            ink_hits as f32 / total as f32
        }
    };

    let init_overlap = sample_overlap(0.0, 0.0);
    if init_overlap <= 0.035 {
        return json!({
            "applied": false,
            "shift_dx": 0.0,
            "shift_dy": 0.0,
            "initial_overlap_ratio": (init_overlap * 1000.0).round() / 1000.0,
            "final_overlap_ratio": (init_overlap * 1000.0).round() / 1000.0,
        });
    }

    let margin = 16.0f32;
    let dx_min = (margin - min_x).min(0.0);
    let dx_max = (canvas_w - margin - max_x).max(0.0);
    let dy_min = (margin - min_y).min(0.0);
    let dy_max = (canvas_h - margin - max_y).max(0.0);

    let mut best_dx = 0.0f32;
    let mut best_dy = 0.0f32;
    let mut best_score = init_overlap;
    let norm_span = canvas_w.max(canvas_h).max(1.0);

    for &step_px in &[18.0f32, 42.0, 76.0, 118.0] {
        for &(sx, sy) in &[
            (-1.0f32, 0.0f32),
            (1.0, 0.0),
            (0.0, -1.0),
            (0.0, 1.0),
            (-1.0, -1.0),
            (1.0, -1.0),
            (-1.0, 1.0),
            (1.0, 1.0),
        ] {
            let dx = (sx * step_px).clamp(dx_min, dx_max);
            let dy = (sy * step_px).clamp(dy_min, dy_max);
            let ov = sample_overlap(dx, dy);
            let dist_pen = ((dx * dx + dy * dy).sqrt() / norm_span) * 0.04;
            let sc = ov + dist_pen;
            if sc < best_score {
                best_score = sc;
                best_dx = dx;
                best_dy = dy;
            }
        }
    }

    if best_score > 0.055 {
        let steps_x = 7isize;
        let steps_y = 5isize;
        for ix in 0..=steps_x {
            let tx = ix as f32 / steps_x as f32;
            let dx = dx_min + (dx_max - dx_min) * tx;
            for iy in 0..=steps_y {
                let ty = iy as f32 / steps_y as f32;
                let dy = dy_min + (dy_max - dy_min) * ty;
                let ov = sample_overlap(dx, dy);
                let dist_pen = ((dx * dx + dy * dy).sqrt() / norm_span) * 0.04;
                let sc = ov + dist_pen;
                if sc < best_score {
                    best_score = sc;
                    best_dx = dx;
                    best_dy = dy;
                }
            }
        }
    }

    let final_overlap = sample_overlap(best_dx, best_dy);
    if (best_dx.abs() > 1.0 || best_dy.abs() > 1.0) && final_overlap + 0.015 < init_overlap {
        for ch in plan
            .characters
            .iter_mut()
            .chain(plan.colophon_characters.iter_mut())
        {
            ch.box_rect[0] = ((ch.box_rect[0] + best_dx) * 10.0).round() / 10.0;
            ch.box_rect[1] = ((ch.box_rect[1] + best_dy) * 10.0).round() / 10.0;
            for pt in &mut ch.inter_char_qiansi {
                pt.x = ((pt.x + best_dx) * 100.0).round() / 100.0;
                pt.y = ((pt.y + best_dy) * 100.0).round() / 100.0;
            }
            for st in &mut ch.strokes {
                for pt in &mut st.points {
                    pt.x = ((pt.x + best_dx) * 100.0).round() / 100.0;
                    pt.y = ((pt.y + best_dy) * 100.0).round() / 100.0;
                }
                for pt in &mut st.qiansi_bridge_from_prev {
                    pt.x = ((pt.x + best_dx) * 100.0).round() / 100.0;
                    pt.y = ((pt.y + best_dy) * 100.0).round() / 100.0;
                }
                for pt in &mut st.airborne_to_next {
                    pt.x = ((pt.x + best_dx) * 100.0).round() / 100.0;
                    pt.y = ((pt.y + best_dy) * 100.0).round() / 100.0;
                }
            }
        }
        for sl in &mut plan.seal_slots {
            sl.center_x = ((sl.center_x + best_dx) * 10.0).round() / 10.0;
            sl.center_y = ((sl.center_y + best_dy) * 10.0).round() / 10.0;
        }
        for pd in &mut plan.punctuation_dots {
            pd[0] = ((pd[0] + best_dx) * 100.0).round() / 100.0;
            pd[1] = ((pd[1] + best_dy) * 100.0).round() / 100.0;
        }
        json!({
            "applied": true,
            "shift_dx": (best_dx * 10.0).round() / 10.0,
            "shift_dy": (best_dy * 10.0).round() / 10.0,
            "initial_overlap_ratio": (init_overlap * 1000.0).round() / 1000.0,
            "final_overlap_ratio": (final_overlap * 1000.0).round() / 1000.0,
        })
    } else {
        json!({
            "applied": false,
            "shift_dx": 0.0,
            "shift_dy": 0.0,
            "initial_overlap_ratio": (init_overlap * 1000.0).round() / 1000.0,
            "final_overlap_ratio": (init_overlap * 1000.0).round() / 1000.0,
        })
    }
}

/// V7.1 / V7.2.1 一键闭环书法创作工具（`write_calligraphy`）：
/// 直通 V4–V6 水墨物理引擎（`bristle_physics: true` + 6-DoF `z` + 松烟/涨墨/宣纸纤维边），
/// 自动完成“可选界格铺底 → 9,574字 IDS 部首结字 + 五体/名家/融合 DNA + 折扇径向倾侧 + 跨字牵丝 + 落款列 → 自动蘸墨 → 逐笔物理落墨 → 自动避让盖印”。
pub(super) fn write_calligraphy(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    use yanshi_ink_physics::hanzi_skeleton::{
        plan_calligraphy_strokes, MasterStyleDNA, PlanCalligraphyStrokesRequest, PlannedHanziChar,
    };

    let layer_id = args
        .get("layer_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail("write_calligraphy 需要非空字符串 layer_id"),
            )
        })?
        .to_string();
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail("write_calligraphy 需要非空汉字文本 text"),
            )
        })?
        .to_string();

    let (doc_w, doc_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width as f32, d.state().height as f32))
        .unwrap_or((1024.0, 1024.0));
    let canvas_w = args
        .get("canvas_w")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(doc_w);
    let canvas_h = args
        .get("canvas_h")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(doc_h);

    let mut material_override = parse_material_override_strict(args)?;
    let mut dna_override: Option<MasterStyleDNA> = args
        .get("dna_override")
        .filter(|v| v.is_object())
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let mut harvested_radicals_in: Vec<
        yanshi_ink_physics::hanzi_skeleton::HarvestedRadicalPrototype,
    > = args
        .get("harvested_radicals")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let mut style_reference_fit_summary: Option<Value> = None;
    if let Some(ref_img_path) = args
        .get("style_reference_image_path")
        .or_else(|| args.get("reference_image_path"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let ref_text = args
            .get("style_reference_text")
            .or_else(|| args.get("reference_text"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&text);
        let ref_layout = args
            .get("style_reference_layout")
            .and_then(Value::as_str)
            .unwrap_or("vertical_rtl");
        let ref_script = args
            .get("script")
            .and_then(Value::as_str)
            .unwrap_or("kaishu");
        let (ref_w, ref_h, ref_rgba) =
            decode_reference_image_rgba(ctx.workspace.root_path(), ref_img_path)?;
        let fit_res = yanshi_ink_physics::callig_fit::fit_calligraphy_plate(
            &ref_rgba,
            ref_w,
            ref_h,
            ref_text,
            &yanshi_ink_physics::callig_fit::FitCalligraphyConfig {
                script: ref_script.to_string(),
                master_hint: args
                    .get("master")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                layout_mode: ref_layout.to_string(),
                script_variant: args
                    .get("script_variant")
                    .and_then(Value::as_str)
                    .unwrap_or("auto")
                    .to_string(),
                work_size_px: 128,
                inner_passes: 2,
                seed: args.get("seed").and_then(Value::as_u64).unwrap_or(2026),
                enable_multires_pyramid: true,
            },
        );
        if dna_override.is_none() {
            dna_override = Some(fit_res.extracted_dna.clone());
        }
        if material_override.is_none() {
            material_override = Some(yanshi_ink_physics::hanzi_skeleton::MaterialRigOverride {
                brush_name: Some(fit_res.extracted_material_rig.brush_name.clone()),
                paper_kind: Some(fit_res.extracted_material_rig.paper_kind.clone()),
                ink_glue: Some(fit_res.extracted_material_rig.ink_glue.clone()),
                water_load: Some(fit_res.extracted_material_rig.water_load),
                tip_ink: Some(fit_res.extracted_material_rig.tip_ink),
                belly_ink: Some(fit_res.extracted_material_rig.belly_ink),
            });
        }
        if !fit_res.harvested_radicals.is_empty() {
            harvested_radicals_in = yanshi_ink_physics::callig_fit::merge_harvested_radicals(&[
                &fit_res.harvested_radicals,
                &harvested_radicals_in,
            ]);
        }
        style_reference_fit_summary = Some(json!({
            "reference_image_path": ref_img_path,
            "reference_text": ref_text,
            "mean_final_iou": (fit_res.mean_final_iou * 1000.0).round() / 1000.0,
            "mean_final_loss": (fit_res.mean_final_loss * 1000.0).round() / 1000.0,
            "harvested_radicals_count": fit_res.harvested_radicals.len(),
            "elapsed_ms": fit_res.elapsed_ms,
        }));
    }
    let blend_masters = parse_blend_masters(args.get("blend_masters"));
    let colophon_text = args
        .get("colophon_text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);
    let colophon_script = args
        .get("colophon_script")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);
    let grid_style = args
        .get("grid_style")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);
    let seal_text = args
        .get("seal_text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);
    let yinshou_seal_text = args
        .get("yinshou_seal_text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);
    let zizhang_seal_text = args
        .get("zizhang_seal_text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);
    let yajiao_seal_text = args
        .get("yajiao_seal_text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);
    let punctuation_style = args
        .get("punctuation_style")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "none".to_string());
    let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(7100);
    // V7.5 P1-4：默认生成空中移笔轨线以直通 export_timelapse 虚空移笔游标（仍可显式设 false 关闭）
    let include_airborne = args
        .get("include_airborne")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let avoid_existing_ink = args
        .get("avoid_existing_ink")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let reference_layer_id = args
        .get("reference_layer_id")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .map(ToOwned::to_owned);
    let reference_bbox = parse_rect4(args.get("reference_bbox"));
    let dip_every_n_chars = args
        .get("dip_every_n_chars")
        .and_then(Value::as_u64)
        .map(|v| v as usize);

    let req = PlanCalligraphyStrokesRequest {
        text,
        script: args
            .get("script")
            .and_then(Value::as_str)
            .unwrap_or("kaishu")
            .to_string(),
        master: args
            .get("master")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        practice_mode: args
            .get("practice_mode")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        material_override,
        canvas_w,
        canvas_h,
        layout_mode: args
            .get("layout_mode")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        format: args
            .get("format")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        char_size_px: args
            .get("char_size_px")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        origin_x: args
            .get("origin_x")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        origin_y: args
            .get("origin_y")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        include_airborne,
        sample_step_px: args
            .get("sample_step_px")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        seed,
        colophon_text,
        colophon_script,
        enable_inter_char_qiansi: args
            .get("enable_inter_char_qiansi")
            .and_then(Value::as_bool),
        blend_masters,
        dna_override,
        column_spacing_px: args
            .get("column_spacing_px")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        row_spacing_px: args
            .get("row_spacing_px")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        target_box: parse_rect4(args.get("target_box")),
        enable_intra_char_qiansi: args
            .get("enable_intra_char_qiansi")
            .and_then(Value::as_bool),
        dip_every_n_chars,
        script_variant: args
            .get("script_variant")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        harvested_radicals: harvested_radicals_in,
        taming: args
            .get("taming")
            .and_then(|v| v.as_f64())
            .map(|v| (v as f32).clamp(0.0, 1.0)),
        rhythm: args
            .get("rhythm")
            .and_then(|v| v.as_f64())
            .map(|v| (v as f32).clamp(0.0, 1.0)),
    };

    let mut plan = plan_calligraphy_strokes(&req);
    // V7.5 P1-1：画幅避墨防重叠扫描（avoid_existing_ink）
    let mut ink_avoidance_val: Option<Value> = None;
    if avoid_existing_ink {
        if let Ok(doc) = ctx.workspace.document_mut(&ctx.doc_id) {
            let bbox = yanshi_core::Bbox {
                x: 0.0,
                y: 0.0,
                w: doc.state().width as f64,
                h: doc.state().height as f64,
            };
            if let Ok((rw, rh, rgba)) = doc.render_region_raw_with_lod(bbox, 1) {
                ink_avoidance_val = Some(apply_avoid_existing_ink(
                    &mut plan, &rgba, rw, rh, 2.0, canvas_w, canvas_h,
                ));
            }
        }
    }
    // V7.5 P1-3：参考字帖图层墨脊弹性对齐（reference_layer_id）
    let mut reference_snap_val: Option<Value> = None;
    if let Some(ref ref_lid) = reference_layer_id {
        if let Ok(doc) = ctx.workspace.document_mut(&ctx.doc_id) {
            let bbox = yanshi_core::Bbox {
                x: 0.0,
                y: 0.0,
                w: doc.state().width as f64,
                h: doc.state().height as f64,
            };
            if let Ok((rw, rh, rgba)) = doc.render_region_raw_layer(bbox, ref_lid) {
                let report = yanshi_ink_physics::hanzi_skeleton::snap_plan_to_ink_ridge(
                    &mut plan,
                    &rgba,
                    rw,
                    rh,
                    reference_bbox,
                );
                reference_snap_val = Some(json!(report));
            }
        }
    } else if let Some(ref_img_path) = args.get("reference_image_path").and_then(Value::as_str) {
        // V11.0 1:1 碑帖对临闭环：Otsu 自动去背 -> 投影切字框（auto_segment_rubbing_boxes）-> 骨架重映射 -> 墨脊+EDT 真实笔宽采样
        let export_dir = export_root_for(ctx.workspace.root_path());
        let (bytes, _) = crate::file_source::resolve_local_image_path(
            ref_img_path,
            ctx.workspace.root_path(),
            &export_dir,
            crate::file_source::max_upload_bytes(),
        )?;
        {
            let decoded = yanshi_render::png::decode_png(&bytes)
                .or_else(|| yanshi_render::decode_jpeg(&bytes));
            if let Some((rw, rh, rgba_buf)) = decoded {
                if reference_bbox.is_none() && !plan.characters.is_empty() {
                    let vertical_rtl =
                        req.layout_mode.as_deref().unwrap_or("vertical_rtl") != "horizontal_ltr";
                    let max_col = plan.characters.iter().map(|c| c.col).max().unwrap_or(0);
                    let mut col_counts = vec![0usize; max_col + 1];
                    for ch in &plan.characters {
                        col_counts[ch.col] += 1;
                    }
                    let seg_boxes =
                        yanshi_ink_physics::hanzi_skeleton::auto_segment_rubbing_boxes_by_columns(
                            &rgba_buf,
                            rw,
                            rh,
                            &col_counts,
                            vertical_rtl,
                        );
                    if seg_boxes.len() == plan.characters.len() {
                        for (ch, &[tx, ty, tw, th]) in
                            plan.characters.iter_mut().zip(seg_boxes.iter())
                        {
                            let (mut sx0, mut sy0, mut sx1, mut sy1) = (
                                f32::INFINITY,
                                f32::INFINITY,
                                f32::NEG_INFINITY,
                                f32::NEG_INFINITY,
                            );
                            for st in &ch.strokes {
                                for pt in &st.points {
                                    sx0 = sx0.min(pt.x);
                                    sy0 = sy0.min(pt.y);
                                    sx1 = sx1.max(pt.x);
                                    sy1 = sy1.max(pt.y);
                                }
                            }
                            let [ox, oy, ow, oh] = if sx1 > sx0 + 4.0 && sy1 > sy0 + 4.0 {
                                [sx0, sy0, sx1 - sx0, sy1 - sy0]
                            } else {
                                ch.box_rect
                            };
                            if ow > 1.0 && oh > 1.0 {
                                // V11.1 纵横比防拉扁保护：限制 sx/sy 在 [0.62, 1.60]，围绕字框中心平滑缩放
                                let mut sx = tw / ow;
                                let mut sy = th / oh;
                                if sy > 1e-4 {
                                    let ratio = sx / sy;
                                    if ratio > 1.60 {
                                        sx = sy * 1.60;
                                    } else if ratio < 0.62 {
                                        sy = sx / 0.62;
                                    }
                                }
                                let eff_tw = ow * sx;
                                let eff_th = oh * sy;
                                let eff_tx = tx + (tw - eff_tw) * 0.5;
                                let eff_ty = ty + (th - eff_th) * 0.5;
                                for st in &mut ch.strokes {
                                    st.brush_size_px =
                                        (st.brush_size_px * ((sx + sy) * 0.5)).clamp(2.5, 64.0);
                                    for pt in &mut st.points {
                                        pt.x = eff_tx + (pt.x - ox) * sx;
                                        pt.y = eff_ty + (pt.y - oy) * sy;
                                    }
                                }
                                ch.box_rect = [eff_tx, eff_ty, eff_tw, eff_th];
                            }
                        }
                    }
                }
                let report = yanshi_ink_physics::hanzi_skeleton::snap_plan_to_ink_ridge(
                    &mut plan,
                    &rgba_buf,
                    rw,
                    rh,
                    reference_bbox,
                );
                // When both reference_image_path and target_box are provided, remap the ridge-snapped
                // characters from reference-plate pixel space into target_box (and keep colophon cleanly to its left).
                if let Some([bx, by, bw, bh]) = req.target_box {
                    if bw > 8.0 && bh > 8.0 && !plan.characters.is_empty() {
                        let (mut px0, mut py0, mut px1, mut py1) = (
                            f32::INFINITY,
                            f32::INFINITY,
                            f32::NEG_INFINITY,
                            f32::NEG_INFINITY,
                        );
                        for ch in &plan.characters {
                            for st in &ch.strokes {
                                for pt in &st.points {
                                    px0 = px0.min(pt.x);
                                    py0 = py0.min(pt.y);
                                    px1 = px1.max(pt.x);
                                    py1 = py1.max(pt.y);
                                }
                            }
                        }
                        let span_x = (px1 - px0).max(1.0);
                        let span_y = (py1 - py0).max(1.0);
                        let has_colophon = !plan.colophon_characters.is_empty();
                        let colophon_reserve = if has_colophon { bw * 0.20 } else { 0.0 };
                        let avail_w = (bw - colophon_reserve).max(16.0);
                        let scale = (avail_w / span_x).min(bh / span_y).clamp(0.15, 4.0);
                        let dst_w = span_x * scale;
                        let dst_h = span_y * scale;
                        // Right-align main vertical_rtl poem inside target_box
                        let dst_x0 = bx + bw - dst_w;
                        let dst_y0 = by + (bh - dst_h) * 0.15;
                        for ch in &mut plan.characters {
                            for pt in &mut ch.inter_char_qiansi {
                                pt.x = dst_x0 + (pt.x - px0) * scale;
                                pt.y = dst_y0 + (pt.y - py0) * scale;
                            }
                            for st in &mut ch.strokes {
                                st.brush_size_px = (st.brush_size_px * scale).clamp(2.2, 64.0);
                                for pt in &mut st.points {
                                    pt.x = dst_x0 + (pt.x - px0) * scale;
                                    pt.y = dst_y0 + (pt.y - py0) * scale;
                                }
                                for pt in &mut st.qiansi_bridge_from_prev {
                                    pt.x = dst_x0 + (pt.x - px0) * scale;
                                    pt.y = dst_y0 + (pt.y - py0) * scale;
                                }
                                for pt in &mut st.airborne_to_next {
                                    pt.x = dst_x0 + (pt.x - px0) * scale;
                                    pt.y = dst_y0 + (pt.y - py0) * scale;
                                }
                            }
                            ch.box_rect = [
                                dst_x0 + (ch.box_rect[0] - px0) * scale,
                                dst_y0 + (ch.box_rect[1] - py0) * scale,
                                ch.box_rect[2] * scale,
                                ch.box_rect[3] * scale,
                            ];
                        }
                        if has_colophon {
                            let (mut cx0, mut cy0, mut cx1, mut cy1) = (
                                f32::INFINITY,
                                f32::INFINITY,
                                f32::NEG_INFINITY,
                                f32::NEG_INFINITY,
                            );
                            for ch in &plan.colophon_characters {
                                for st in &ch.strokes {
                                    for pt in &st.points {
                                        cx0 = cx0.min(pt.x);
                                        cy0 = cy0.min(pt.y);
                                        cx1 = cx1.max(pt.x);
                                        cy1 = cy1.max(pt.y);
                                    }
                                }
                            }
                            if cx1 > cx0 && cy1 > cy0 {
                                let c_w = cx1 - cx0;
                                let gap = (colophon_reserve * 0.28).clamp(8.0, 24.0);
                                let target_cx = (dst_x0 - gap - c_w).max(bx);
                                let target_cy = dst_y0 + dst_h * 0.08;
                                let dx = target_cx - cx0;
                                let dy = target_cy - cy0;
                                for ch in &mut plan.colophon_characters {
                                    for pt in &mut ch.inter_char_qiansi {
                                        pt.x += dx;
                                        pt.y += dy;
                                    }
                                    for st in &mut ch.strokes {
                                        for pt in &mut st.points {
                                            pt.x += dx;
                                            pt.y += dy;
                                        }
                                        for pt in &mut st.qiansi_bridge_from_prev {
                                            pt.x += dx;
                                            pt.y += dy;
                                        }
                                        for pt in &mut st.airborne_to_next {
                                            pt.x += dx;
                                            pt.y += dy;
                                        }
                                    }
                                    ch.box_rect[0] += dx;
                                    ch.box_rect[1] += dy;
                                }
                            }
                        }
                    }
                }
                reference_snap_val = Some(json!(report));
            }
        }
    }
    let auto_dip = args
        .get("auto_dip")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let brush_slot = args
        .get("brush_slot")
        .and_then(Value::as_str)
        .unwrap_or("calligraphy_v7");
    // V12.4 修复默认偏暖松烟墨：直接传 sRGB "#0E0C0A"（真 sRGB 14,12,10），避免浮点数组被按 linear 转 sRGB 变成灰褐 (68,63,58)
    let explicit_ink_color = args
        .get("ink_color")
        .or_else(|| args.get("color"))
        .is_some();
    let explicit_opacity = args.get("opacity").is_some();
    let color = args
        .get("ink_color")
        .or_else(|| args.get("color"))
        .cloned()
        .unwrap_or_else(|| json!("#0E0C0A"));
    let callig_opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.05, 1.0))
        .unwrap_or(1.0);
    let callig_dry_edge_crispness = args
        .get("dry_edge_crispness")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.0, 1.0));
    let callig_ink_floor_luma = args
        .get("ink_floor_luma")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.0, 0.45));
    let wait_for_render = args
        .get("wait_for_render")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let include_plan = args
        .get("include_plan")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    // 1. 可选界格铺底（乌丝栏/朱丝栏/扇骨格）
    let mut grid_applied: Option<Value> = None;
    if let Some(gs) = grid_style.as_deref() {
        let grid_layer_id = format!("{layer_id}_grid");
        let grid_cols = plan.characters.iter().map(|c| c.col).max().unwrap_or(0)
            + 1
            + usize::from(!plan.colophon_characters.is_empty());
        let grid_args = json!({
            "mode": "grid",
            "grid_style": gs,
            "columns": grid_cols.clamp(1, 32),
            "layer_id": grid_layer_id,
            "format": req.format,
            "wait_for_render": false,
            "preview": false
        });
        if let Ok(gres) = super::tools_chinese_ink_ext::write_chinese_mount(ctx, &grid_args) {
            grid_applied = Some(json!({
                "layer_id": grid_layer_id,
                "grid_style": gs,
                "columns": gres["columns"],
            }));
        }
    }

    let total_strokes_planned: usize = plan
        .characters
        .iter()
        .chain(plan.colophon_characters.iter())
        .map(|c| c.strokes.len())
        .sum();
    let mut strokes_written = 0usize;
    let mut intra_char_qiansi_written = 0usize;
    let mut inter_char_qiansi_written = 0usize;
    let mut dips_performed = 0usize;
    let has_post_decor = seal_text.is_some()
        || yinshou_seal_text.is_some()
        || zizhang_seal_text.is_some()
        || yajiao_seal_text.is_some()
        || ((punctuation_style == "zhudian" || punctuation_style == "modian")
            && !plan.punctuation_dots.is_empty());
    let mut total_ink_footprint_pixels = 0u64;
    let mut char_summaries = Vec::with_capacity(plan.characters.len());

    let brush_name = plan.material.brush_name.clone();
    let paper_kind = plan.material.paper_kind.clone();
    let ink_glue = plan.material.ink_glue.clone();
    let pigment_type = match ink_glue.as_str() {
        "youyan" => "oil_soot",
        _ => "pine_soot",
    };
    let is_zhangmo = ink_glue.eq_ignore_ascii_case("zhangmo") || plan.master == "wangduo";
    let crisp_tip_edge: f32 = match plan.master.as_str() {
        "shoujin" => 0.92,
        "outi" | "yanti" | "kaishu" => 0.86,
        "wangduo" => 0.70,
        "kuangcao" => 0.68,
        _ => 0.80,
    };
    let fiber_edge_roughness: f32 = if is_zhangmo {
        0.40
    } else if plan.script == "kaishu" || plan.master == "shoujin" {
        0.26
    } else {
        0.34
    };
    let evolve_steps: u64 = if is_zhangmo { 2 } else { 0 };
    let aged_warmth: f32 = match paper_kind.as_str() {
        "xuan_raw" | "antique_hemp" => 0.22,
        "xuan_semi" => 0.16,
        _ => 0.10,
    };
    let water_load = args
        .get("water_load")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.0, 1.0))
        .unwrap_or(plan.material.water_load);
    let has_explicit_ink_cap =
        explicit_ink_color || explicit_opacity || callig_ink_floor_luma.is_some_and(|v| v > 1e-4);
    let dip_tip_ink = if has_explicit_ink_cap {
        (plan.material.tip_ink.clamp(0.35, 1.0) * callig_opacity)
            .min(callig_opacity)
            .clamp(0.05, 1.0)
    } else {
        ((plan.material.tip_ink + 0.06).clamp(0.92, 1.0) * callig_opacity).clamp(0.08, 1.0)
    };
    let dip_belly_ink = if has_explicit_ink_cap {
        (plan.material.belly_ink.clamp(0.30, 0.98) * callig_opacity)
            .min(callig_opacity)
            .clamp(0.05, 0.98)
    } else {
        ((plan.material.belly_ink + 0.26).clamp(0.86, 0.98) * callig_opacity).clamp(0.06, 0.98)
    };
    // V7.5 P0-1 & P2-3：高续航蓄墨池（4.5 / 0.14）+ 书体墨底保护（楷隶篆 0.55 / 行草 0.38）
    let callig_reservoir_capacity = args
        .get("reservoir_capacity")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.5, 10.0))
        .unwrap_or(4.5);
    let callig_depletion_scale = args
        .get("depletion_scale")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.0, 2.0))
        .unwrap_or(0.14);
    let callig_ink_floor = args
        .get("ink_floor")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.0, 0.85))
        .unwrap_or_else(|| {
            let base = if matches!(plan.script.as_str(), "kaishu" | "lishu" | "zhuanshu") {
                0.55
            } else {
                0.38
            };
            if has_explicit_ink_cap {
                (base * callig_opacity).min(callig_opacity)
            } else {
                base
            }
        });
    let dip_stroke_budget: usize = if let Some(n) = dip_every_n_chars.filter(|&v| v >= 1) {
        (n * 14).clamp(14, 120)
    } else {
        match plan.master.as_str() {
            "kuangcao" | "wangduo" => 36,
            "erwang" | "mi_fu" | "su_shi" | "huang_tingjian" | "zheng_banqiao" | "qi_baishi"
            | "bada_shanren" | "wu_changshuo" => 26,
            _ => 20,
        }
    };
    let reshape_tip =
        plan.script == "kaishu" || plan.script == "lishu" || plan.script == "zhuanshu";
    let qiansi_color = match color.as_array() {
        Some(arr) if arr.len() >= 4 => json!([
            arr[0].as_f64().unwrap_or(0.055),
            arr[1].as_f64().unwrap_or(0.047),
            arr[2].as_f64().unwrap_or(0.039),
            (arr[3].as_f64().unwrap_or(1.0) * 0.18).clamp(0.10, 0.24),
        ]),
        _ => json!([0.055, 0.047, 0.039, 0.18]),
    };
    let intra_qiansi_color = match color.as_array() {
        Some(arr) if arr.len() >= 4 => json!([
            arr[0].as_f64().unwrap_or(0.055),
            arr[1].as_f64().unwrap_or(0.047),
            arr[2].as_f64().unwrap_or(0.039),
            (arr[3].as_f64().unwrap_or(1.0) * 0.16).clamp(0.09, 0.22),
        ]),
        _ => json!([0.055, 0.047, 0.039, 0.16]),
    };
    let qiansi_roughness = (fiber_edge_roughness + 0.22).min(0.75);
    let callig_leash_override = args.get("leash_cfg").filter(|v| v.is_object());
    let callig_use_leash = args
        .get("use_leash")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || callig_leash_override.is_some();
    let callig_leash_softness = callig_leash_override
        .and_then(|o| o.get("softness"))
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.05, 0.95))
        .unwrap_or_else(|| if reshape_tip { 0.28 } else { 0.38 });
    let callig_leash_friction = callig_leash_override
        .and_then(|o| o.get("paper_friction"))
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.05, 0.95))
        .unwrap_or(0.42);
    let callig_leash_grain = callig_leash_override
        .and_then(|o| o.get("paper_grain"))
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.05, 0.95))
        .unwrap_or(0.36);
    let callig_leash_load_base = callig_leash_override
        .and_then(|o| o.get("initial_load"))
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.15, 1.0))
        .unwrap_or(0.84);
    let callig_leash_capacity = callig_leash_override
        .and_then(|o| o.get("capacity"))
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.2, 4.0))
        .unwrap_or(1.15);
    let callig_leash_pigment_str = callig_leash_override
        .and_then(|o| o.get("pigment_strength"))
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.15, 2.0))
        .unwrap_or(0.88);
    let callig_leash_seed = callig_leash_override
        .and_then(|o| o.get("seed"))
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(0.41);

    let mut render_char_seq = |chars: &[PlannedHanziChar],
                               force_first_dip: bool,
                               collect_summary: bool|
     -> Result<()> {
        let mut strokes_since_dip = 0usize;
        for (idx, ch) in chars.iter().enumerate() {
            // 跨字行气牵丝游丝：按空中提笔点（z >= 1.0）分段为“意连笔断”触纸游丝，杜绝铁丝挂字
            if ch.qiansi_from_prev_char && ch.inter_char_qiansi.len() >= 2 {
                let mut q_segments: Vec<Vec<Value>> = Vec::new();
                let mut cur_seg: Vec<Value> = Vec::new();
                for p in &ch.inter_char_qiansi {
                    if p.z >= 1.0 {
                        if cur_seg.len() >= 2 {
                            q_segments.push(std::mem::take(&mut cur_seg));
                        } else {
                            cur_seg.clear();
                        }
                        continue;
                    }
                    cur_seg.push(json!({
                        "x": p.x,
                        "y": p.y,
                        "z": p.z,
                        "pressure": p.pressure,
                        "dwell_ms": p.dwell_ms,
                        "time_ms": p.time_ms,
                        "roll_deg": p.roll_deg
                    }));
                }
                if cur_seg.len() >= 2 {
                    q_segments.push(cur_seg);
                }
                let qsize = ch
                    .strokes
                    .first()
                    .map(|s| (s.brush_size_px * 0.10).clamp(0.95, 2.2))
                    .unwrap_or(1.8);
                let mut wrote_any_qseg = false;
                for qpts in q_segments {
                    let q_args = json!({
                        "layer_id": layer_id,
                        "brush": brush_name,
                        "size": qsize,
                        "opacity": 0.34,
                        "color": qiansi_color,
                        "ink_load": { "tip_opacity": 0.26, "belly_opacity": 0.16 },
                        "points": qpts,
                        "bristle_physics": true,
                        "use_reservoir": false,
                        "brush_slot": brush_slot,
                        "reservoir_capacity": callig_reservoir_capacity,
                        "depletion_scale": callig_depletion_scale,
                        "ink_floor": 0.0,
                        "paper_type": paper_kind,
                        "blend_mode": "ink_wet_merge",
                        "wet_overlap_ceiling": 0.96,
                        "ink_type": ink_glue,
                        "pigment_type": pigment_type,
                        "calligraphy": plan.master,
                        "entry_style": "lufeng",
                        "exit_style": "chufeng",
                        "edge_mode": "zhongfeng",
                        "corner_style": "round",
                        "stroke_carryover": true,
                        "qiansi_connect": true,
                        "zhuang_ku_phase": ch.zhuang_ku_phase,
                        "aged_warmth": aged_warmth,
                        "fast_batch": true,
                        "wet_ink": {
                            "water": water_load * 0.48,
                            "water_dilutes_ink": false,
                            "crisp_tip_edge": crisp_tip_edge,
                            "fiber_edge_roughness": qiansi_roughness,
                            "evolve_steps": 0
                        },
                        "wait_for_render": false,
                        "preview": false
                    });
                    let qres = execute_v4_physics_stroke_inner(ctx, &q_args, false)?;
                    total_ink_footprint_pixels += qres["v4_physics"]["ink_coverage_px"]
                        .as_u64()
                        .or_else(|| qres["ink_footprint_pixels"].as_u64())
                        .unwrap_or(0);
                    wrote_any_qseg = true;
                }
                if wrote_any_qseg {
                    inter_char_qiansi_written += 1;
                }
            }

            if auto_dip
                && (ch.dip_before
                    || (force_first_dip && idx == 0)
                    || strokes_since_dip >= dip_stroke_budget)
            {
                let dip_args = json!({
                    "brush_slot": brush_slot,
                    "tip_ink": dip_tip_ink,
                    "belly_ink": dip_belly_ink,
                    "water_load": water_load,
                    "tip_color": color,
                    "pigment_type": pigment_type,
                    "reshape_tip": reshape_tip
                });
                let _ = write_dip_ink(ctx, &dip_args)?;
                dips_performed += 1;
                strokes_since_dip = 0;
            }

            for st in &ch.strokes {
                // V7.3 字内连笔牵丝游丝落墨（高连带倾向行草相邻笔画轻提游丝）
                if st.qiansi_bridge_from_prev.len() >= 2 {
                    let bpts: Vec<Value> = st
                        .qiansi_bridge_from_prev
                        .iter()
                        .map(|p| {
                            json!({
                                "x": p.x,
                                "y": p.y,
                                "z": p.z,
                                "pressure": p.pressure,
                                "dwell_ms": p.dwell_ms,
                                "time_ms": p.time_ms,
                                "roll_deg": p.roll_deg
                            })
                        })
                        .collect();
                    let b_args = json!({
                        "layer_id": layer_id,
                        "brush": brush_name,
                        "size": (st.brush_size_px * 0.11).clamp(1.0, 2.4),
                        "opacity": 0.40,
                        "color": intra_qiansi_color,
                        "ink_load": { "tip_opacity": 0.34, "belly_opacity": 0.22 },
                        "points": bpts,
                        "bristle_physics": true,
                        "use_reservoir": false,
                        "brush_slot": brush_slot,
                        "reservoir_capacity": callig_reservoir_capacity,
                        "depletion_scale": callig_depletion_scale,
                        "ink_floor": 0.0,
                        "paper_type": paper_kind,
                        "blend_mode": "ink_wet_merge",
                        "wet_overlap_ceiling": 0.96,
                        "ink_type": ink_glue,
                        "pigment_type": pigment_type,
                        "calligraphy": plan.master,
                        "entry_style": "lufeng",
                        "exit_style": "chufeng",
                        "edge_mode": "zhongfeng",
                        "corner_style": "round",
                        "stroke_carryover": true,
                        "qiansi_connect": true,
                        "zhuang_ku_phase": ch.zhuang_ku_phase,
                        "aged_warmth": aged_warmth,
                        "fast_batch": true,
                        "wet_ink": {
                            "water": water_load * 0.52,
                            "water_dilutes_ink": false,
                            "crisp_tip_edge": crisp_tip_edge,
                            "fiber_edge_roughness": qiansi_roughness,
                            "evolve_steps": 0
                        },
                        "wait_for_render": false,
                        "preview": false
                    });
                    let bres = execute_v4_physics_stroke_inner(ctx, &b_args, false)?;
                    total_ink_footprint_pixels += bres["v4_physics"]["ink_coverage_px"]
                        .as_u64()
                        .or_else(|| bres["ink_footprint_pixels"].as_u64())
                        .unwrap_or(0);
                    intra_char_qiansi_written += 1;
                }

                strokes_written += 1;
                strokes_since_dip += 1;
                let is_last = strokes_written == total_strokes_planned && !has_post_decor;
                // V9.0 A5：蘸墨首字视觉重音（墨气波峰）——每蘸首字微增 1.07x 丰腴度与微润水感
                let dip_anchor_boost = if ch.dip_before && collect_summary {
                    1.07f32
                } else {
                    1.0f32
                };
                let eff_brush_size = ((st.brush_size_px * dip_anchor_boost) * 10.0).round() / 10.0;
                let eff_water_load = if ch.dip_before && collect_summary {
                    let bump = if is_zhangmo || plan.master == "kuangcao" {
                        0.08
                    } else {
                        0.04
                    };
                    (water_load + bump).min(0.88)
                } else {
                    water_load
                };
                // V12.5 仅涨墨/狂草在蘸墨首字启用 2 步湿晕演化；二王/苏轼/米芾/楷书保持利落清润锋芒，杜绝脏灰模糊边
                let eff_evolve_steps = if ch.dip_before
                    && collect_summary
                    && (is_zhangmo || plan.master == "kuangcao")
                {
                    evolve_steps.max(2)
                } else {
                    evolve_steps
                };
                let has_width_scale = st.points.iter().any(|p| p.width_scale.is_some());
                let pts: Vec<Value> = st
                    .points
                    .iter()
                    .map(|p| {
                        let mut obj = serde_json::Map::with_capacity(11);
                        obj.insert("x".into(), json!(p.x));
                        obj.insert("y".into(), json!(p.y));
                        obj.insert("z".into(), json!(p.z));
                        let eff_p = if callig_use_leash {
                            let ws = p.width_scale.unwrap_or(1.0).clamp(0.22, 1.65);
                            (p.pressure * (0.45 + 0.55 * ws)).clamp(0.08, 1.0)
                        } else {
                            p.pressure
                        };
                        obj.insert("pressure".into(), json!((eff_p * 1000.0).round() / 1000.0));
                        if callig_use_leash {
                            let roll_rad = (p.roll_deg - 38.0).to_radians();
                            obj.insert(
                                "tilt_x".into(),
                                json!((roll_rad.cos() * 0.34 * 1000.0).round() / 1000.0),
                            );
                            obj.insert(
                                "tilt_y".into(),
                                json!((roll_rad.sin() * 0.34 * 1000.0).round() / 1000.0),
                            );
                        }
                        if has_width_scale {
                            let w = (eff_brush_size * p.width_scale.unwrap_or(1.0)).max(1.0);
                            obj.insert("width".into(), json!((w * 100.0).round() / 100.0));
                        }
                        obj.insert("dwell_ms".into(), json!(p.dwell_ms));
                        obj.insert("time_ms".into(), json!(p.time_ms));
                        obj.insert("roll_deg".into(), json!(p.roll_deg));
                        if let Some(ang) = p.nib_angle_deg {
                            obj.insert("nib_angle_deg".into(), json!(ang));
                        }
                        if let Some(ar) = p.nib_ar {
                            obj.insert("nib_ar".into(), json!(ar));
                        }
                        Value::Object(obj)
                    })
                    .collect();
                let airborne_json: Value = if st.airborne_to_next.len() >= 2 {
                    Value::Array(
                        st.airborne_to_next
                            .iter()
                            .map(|p| json!([p.x, p.y]))
                            .collect(),
                    )
                } else {
                    Value::Null
                };
                let mut stroke_args = json!({
                    "layer_id": layer_id,
                    "brush": brush_name,
                    "size": eff_brush_size,
                    "opacity": callig_opacity,
                    "color": color,
                    "ink_load": { "tip_opacity": dip_tip_ink, "belly_opacity": dip_belly_ink },
                    "points": pts,
                    "bristle_physics": true,
                    "use_reservoir": auto_dip,
                    "brush_slot": brush_slot,
                    "reservoir_capacity": callig_reservoir_capacity,
                    "depletion_scale": callig_depletion_scale,
                    "ink_floor": callig_ink_floor,
                    "ink_floor_luma": callig_ink_floor_luma.unwrap_or(0.0),
                    "paper_type": paper_kind,
                    "blend_mode": "ink_wet_merge",
                    "wet_overlap_ceiling": 0.96,
                    "ink_type": ink_glue,
                    "pigment_type": pigment_type,
                    "calligraphy": plan.master,
                    "entry_style": st.entry_style,
                    "exit_style": st.exit_style,
                    "edge_mode": st.edge_mode,
                    "corner_style": st.corner_style,
                    "stroke_carryover": true,
                    "qiansi_connect": false,
                    "zhuang_ku_phase": ch.zhuang_ku_phase,
                    "aged_warmth": aged_warmth,
                    "fast_batch": !is_last,
                    "wet_ink": {
                        "water": eff_water_load,
                        "water_dilutes_ink": false,
                        "crisp_tip_edge": crisp_tip_edge,
                        "fiber_edge_roughness": fiber_edge_roughness,
                        "evolve_steps": eff_evolve_steps,
                        "dry_edge_crispness": callig_dry_edge_crispness.unwrap_or(0.0),
                        "ink_floor_luma": callig_ink_floor_luma.unwrap_or(0.0)
                    },
                    "wait_for_render": is_last && wait_for_render,
                    "preview": false
                });
                if airborne_json.is_array() {
                    stroke_args["airborne_to_next"] = airborne_json;
                }
                if callig_use_leash {
                    let dip_progress = (strokes_since_dip as f32 / dip_stroke_budget.max(1) as f32)
                        .clamp(0.0, 1.0);
                    let colophon_ink_scale = if collect_summary { 1.0f32 } else { 0.78f32 };
                    let colophon_width_scale = if collect_summary { 1.0f32 } else { 0.76f32 };
                    let dyn_load =
                        (callig_leash_load_base * (1.0 - 0.42 * dip_progress) * colophon_ink_scale)
                            .clamp(0.28, 0.96);
                    let dyn_grain = (callig_leash_grain + 0.24 * dip_progress).clamp(0.12, 0.85);
                    stroke_args["leash_cfg"] = json!({
                        "max_width_mm": (eff_brush_size * 0.45 * colophon_width_scale).clamp(1.0, 24.0),
                        "softness": callig_leash_softness,
                        "paper_friction": callig_leash_friction,
                        "paper_grain": dyn_grain,
                        "initial_load": dyn_load,
                        "capacity": callig_leash_capacity,
                        "pigment_strength": (callig_leash_pigment_str * callig_opacity * colophon_ink_scale).clamp(0.18, 1.6),
                        "seed": callig_leash_seed + (strokes_written as f32) * 0.137,
                    });
                }
                let res = execute_v4_physics_stroke_inner(ctx, &stroke_args, auto_dip)?;
                total_ink_footprint_pixels += res["v4_physics"]["ink_coverage_px"]
                    .as_u64()
                    .or_else(|| res["ink_footprint_pixels"].as_u64())
                    .unwrap_or(0);
            }

            if collect_summary {
                char_summaries.push(json!({
                    "char": ch.char,
                    "structure_kind": ch.structure_kind,
                    "topology_source": ch.topology_source,
                    "stroke_count": ch.stroke_count,
                    "dip_before": ch.dip_before,
                    "zhuang_ku_phase": ch.zhuang_ku_phase,
                    "qiansi_from_prev_char": ch.qiansi_from_prev_char,
                    "box_rect": ch.box_rect,
                }));
            }
        }
        Ok(())
    };

    // 2. 书写正文与可选落款列
    render_char_seq(&plan.characters, false, true)?;
    if !plan.colophon_characters.is_empty() {
        render_char_seq(&plan.colophon_characters, true, false)?;
    }

    // 3. V7.3 可选传统句读朱点/墨点落墨（zhudian / modian）
    let mut punctuation_dots_written = 0usize;
    if (punctuation_style == "zhudian" || punctuation_style == "modian")
        && !plan.punctuation_dots.is_empty()
    {
        let dot_color = if punctuation_style == "zhudian" {
            json!([0.74, 0.14, 0.11, 0.94])
        } else {
            color.clone()
        };
        let dot_pigment = if punctuation_style == "zhudian" {
            "cinnabar"
        } else {
            pigment_type
        };
        let dot_size = plan
            .characters
            .first()
            .map(|c| (c.box_rect[2].min(c.box_rect[3]) * 0.14).clamp(5.0, 18.0))
            .unwrap_or(8.0);
        let dot_count = plan.punctuation_dots.len();
        for (di, &[dx, dy]) in plan.punctuation_dots.iter().enumerate() {
            let is_final_op = di + 1 == dot_count
                && seal_text.is_none()
                && yinshou_seal_text.is_none()
                && zizhang_seal_text.is_none()
                && yajiao_seal_text.is_none();
            let d_args = json!({
                "layer_id": layer_id,
                "brush": "maobi-langhao",
                "size": dot_size,
                "color": dot_color,
                "points": [
                    {"x": dx, "y": dy - dot_size * 0.12, "z": 0.40, "pressure": 0.55, "dwell_ms": 10.0, "time_ms": 0.0},
                    {"x": dx + dot_size * 0.14, "y": dy + dot_size * 0.12, "z": 0.18, "pressure": 0.85, "dwell_ms": 35.0, "time_ms": 25.0}
                ],
                "bristle_physics": true,
                "use_reservoir": false,
                "paper_type": paper_kind,
                "blend_mode": "ink_wet_merge",
                "wet_overlap_ceiling": 0.96,
                "pigment_type": dot_pigment,
                "entry_style": "cangfeng",
                "exit_style": "huifeng",
                "fast_batch": !is_final_op,
                "wet_ink": {
                    "water": 0.32,
                    "water_dilutes_ink": false,
                    "crisp_tip_edge": 0.85,
                    "fiber_edge_roughness": 0.25,
                    "evolve_steps": 0
                },
                "wait_for_render": is_final_op && wait_for_render,
                "preview": false
            });
            let dres = execute_v4_physics_stroke_inner(ctx, &d_args, false)?;
            total_ink_footprint_pixels += dres["v4_physics"]["ink_coverage_px"]
                .as_u64()
                .or_else(|| dres["ink_footprint_pixels"].as_u64())
                .unwrap_or(0);
            punctuation_dots_written += 1;
        }
    }

    // 4. V7.3 可选右上角引首章（椭圆形朱文）
    let mut yinshou_seal_applied: Option<Value> = None;
    if let Some(ytext) = yinshou_seal_text.as_deref() {
        let chosen_slot = plan.seal_slots.iter().find(|s| s.role == "yinshou");
        let (yx, yy, ysz) = chosen_slot
            .map(|s| (s.center_x, s.center_y, s.size_px))
            .unwrap_or((
                canvas_w * 0.90,
                canvas_h * 0.14,
                (canvas_w * 0.058).clamp(24.0, 84.0),
            ));
        let y_args = json!({
            "layer_id": layer_id,
            "text": ytext,
            "x": yx,
            "y": yy,
            "size": ysz.clamp(24.0, 256.0),
            "style": "zhuwen",
            "shape": "oval",
            "seed": seed.wrapping_add(66),
            "wait_for_render": seal_text.is_none()
                && zizhang_seal_text.is_none()
                && yajiao_seal_text.is_none()
                && wait_for_render,
            "preview": false
        });
        let yres = super::tools_chinese_ink_ext::write_stamp_seal(ctx, &y_args)?;
        yinshou_seal_applied = Some(json!({
            "text": ytext,
            "x": yx,
            "y": yy,
            "size": ysz,
            "style": "zhuwen",
            "shape": "oval",
            "ok": yres["ok"],
        }));
    }

    // 5. 可选自动避让盖印（优先取 mingzhang 印位）
    let mut seal_applied: Option<Value> = None;
    if let Some(stext) = seal_text.as_deref() {
        let chosen_slot = plan
            .seal_slots
            .iter()
            .find(|s| s.role == "mingzhang")
            .or_else(|| plan.seal_slots.first());
        let (sx, sy, ssz, sstyle) = chosen_slot
            .map(|s| (s.center_x, s.center_y, s.size_px, s.style.as_str()))
            .unwrap_or((
                canvas_w * 0.14,
                canvas_h * 0.80,
                (canvas_w * 0.065).clamp(28.0, 96.0),
                "baiwen",
            ));
        let seal_args = json!({
            "layer_id": layer_id,
            "text": stext,
            "x": sx,
            "y": sy,
            "size": ssz.clamp(24.0, 256.0),
            "style": sstyle,
            "shape": "square",
            "seed": seed.wrapping_add(88),
            "wait_for_render": zizhang_seal_text.is_none()
                && yajiao_seal_text.is_none()
                && wait_for_render,
            "preview": false
        });
        let sres = super::tools_chinese_ink_ext::write_stamp_seal(ctx, &seal_args)?;
        seal_applied = Some(json!({
            "text": stext,
            "x": sx,
            "y": sy,
            "size": ssz,
            "style": sstyle,
            "ok": sres["ok"],
        }));
    }

    // 6. V7.4 可选字章（朱文方印，与名章白文组成传统“一白一朱”联珠双印）
    let mut zizhang_seal_applied: Option<Value> = None;
    if let Some(ztext) = zizhang_seal_text.as_deref() {
        let chosen_slot = plan.seal_slots.iter().find(|s| s.role == "zizhang");
        let (zx, zy, zsz) = chosen_slot
            .map(|s| (s.center_x, s.center_y, s.size_px))
            .unwrap_or((
                canvas_w * 0.14,
                canvas_h * 0.88,
                (canvas_w * 0.062).clamp(24.0, 92.0),
            ));
        let z_args = json!({
            "layer_id": layer_id,
            "text": ztext,
            "x": zx,
            "y": zy,
            "size": zsz.clamp(24.0, 256.0),
            "style": "zhuwen",
            "shape": "square",
            "seed": seed.wrapping_add(108),
            "wait_for_render": yajiao_seal_text.is_none() && wait_for_render,
            "preview": false
        });
        let zres = super::tools_chinese_ink_ext::write_stamp_seal(ctx, &z_args)?;
        zizhang_seal_applied = Some(json!({
            "text": ztext,
            "x": zx,
            "y": zy,
            "size": zsz,
            "style": "zhuwen",
            "shape": "square",
            "ok": zres["ok"],
        }));
    }

    // 7. V7.4 可选右下角压角章（朱文方印）
    let mut yajiao_seal_applied: Option<Value> = None;
    if let Some(atext) = yajiao_seal_text.as_deref() {
        let chosen_slot = plan.seal_slots.iter().find(|s| s.role == "yajiao");
        let (ax, ay, asz) = chosen_slot
            .map(|s| (s.center_x, s.center_y, s.size_px))
            .unwrap_or((
                canvas_w * 0.90,
                canvas_h * 0.90,
                (canvas_w * 0.060).clamp(24.0, 88.0),
            ));
        let a_args = json!({
            "layer_id": layer_id,
            "text": atext,
            "x": ax,
            "y": ay,
            "size": asz.clamp(24.0, 256.0),
            "style": "zhuwen",
            "shape": "square",
            "seed": seed.wrapping_add(128),
            "wait_for_render": wait_for_render,
            "preview": false
        });
        let ares = super::tools_chinese_ink_ext::write_stamp_seal(ctx, &a_args)?;
        yajiao_seal_applied = Some(json!({
            "text": atext,
            "x": ax,
            "y": ay,
            "size": asz,
            "style": "zhuwen",
            "shape": "square",
            "ok": ares["ok"],
        }));
    }

    let mut out = json!({
        "ok": true,
        "layer_id": layer_id,
        "script": plan.script,
        "master": plan.master,
        "practice_mode": plan.practice_mode,
        "style_brief": plan.style_brief,
        "material": plan.material,
        "v4_physics_enabled": true,
        "total_chars": plan.total_chars,
        "colophon_chars_written": plan.colophon_characters.len(),
        "strokes_written": strokes_written,
        "intra_char_qiansi_written": intra_char_qiansi_written,
        "inter_char_qiansi_written": inter_char_qiansi_written,
        "punctuation_dots_written": punctuation_dots_written,
        "dips_performed": dips_performed,
        "total_ink_footprint_pixels": total_ink_footprint_pixels,
        "missing_chars": plan.missing_chars,
        "seal_slots": plan.seal_slots,
        "characters": char_summaries,
    });
    if !plan.layout_warnings.is_empty() {
        out["layout_warnings"] = json!(plan.layout_warnings);
    }
    if let Some(g) = grid_applied {
        out["grid_applied"] = g;
    }
    if let Some(ys) = yinshou_seal_applied {
        out["yinshou_seal_applied"] = ys;
    }
    if let Some(s) = seal_applied {
        out["seal_applied"] = s;
    }
    if let Some(zs) = zizhang_seal_applied {
        out["zizhang_seal_applied"] = zs;
    }
    if let Some(ya) = yajiao_seal_applied {
        out["yajiao_seal_applied"] = ya;
    }
    if let Some(ia) = ink_avoidance_val {
        out["ink_avoidance"] = ia;
    }
    if let Some(srf) = style_reference_fit_summary {
        out["style_reference_fit"] = srf;
    }
    if !plan.missing_chars.is_empty() {
        out["warning"] = json!(format!(
            "以下字符在骨架库中未收录，已跳过渲染：{}",
            plan.missing_chars.join("、")
        ));
    }
    if let Some(rs) = reference_snap_val {
        out["reference_snap"] = rs;
    }
    if include_plan {
        out["plan"] = json!(plan);
    }
    Ok(out)
}

/// 高层写意国画笔迹规划只读工具（`plan_xieyi_strokes`）：输出可直接送入 `brush_stroke` / `batch_ops` 的真实物理手绘笔迹序列。
pub(super) fn read_plan_xieyi_strokes(_ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    use yanshi_ink_physics::xieyi_planner::{plan_xieyi_strokes, PlanXieyiStrokesRequest};

    let subject = args
        .get("subject")
        .and_then(Value::as_str)
        .unwrap_or("tree_branches")
        .to_string();
    let req = PlanXieyiStrokesRequest {
        subject,
        layer_id: args
            .get("layer_id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        bbox: parse_rect4(args.get("bbox")),
        style: args
            .get("style")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        density: args
            .get("density")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        scale: args.get("scale").and_then(Value::as_f64).map(|v| v as f32),
        ink_color: args
            .get("ink_color")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        seed: args.get("seed").and_then(Value::as_u64),
        head_pos: args.get("head_pos").and_then(|v| {
            let arr = v.as_array()?;
            if arr.len() >= 2 {
                Some([arr[0].as_f64()? as f32, arr[1].as_f64()? as f32])
            } else {
                None
            }
        }),
        spine_curve: args
            .get("spine_curve")
            .and_then(Value::as_f64)
            .map(|v| v as f32),
        ink_tone_tier: args
            .get("ink_tone_tier")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    };
    let plan = plan_xieyi_strokes(&req);
    Ok(json!({
        "ok": true,
        "subject": plan.subject,
        "style": plan.style,
        "bbox": plan.bbox,
        "total_strokes": plan.total_strokes,
        "stage_counts": plan.stage_counts,
        "strokes": plan.strokes,
    }))
}

/// 纯笔触大块面写意铺墨规划工具（`plan_wash_strokes`）：输出 100% 纯 `brush_stroke` 铺墨序列，零整块瞬现。
pub(super) fn read_plan_wash_strokes(_ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    use yanshi_ink_physics::xieyi_planner::{plan_wash_strokes, PlanWashStrokesRequest};
    let req: PlanWashStrokesRequest = serde_json::from_value(args.clone()).map_err(|e| {
        YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!("plan_wash_strokes 参数解析失败: {e}")),
        )
    })?;
    let plan = plan_wash_strokes(&req);
    serde_json::to_value(plan).map_err(|e| {
        YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!("plan_wash_strokes 序列化失败: {e}")),
        )
    })
}

/// 便捷工具：`plan_rock_cun`（默认国画创作 profile 直接暴露山石斧劈/折带皴规划）。
pub(super) fn read_plan_rock_cun(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mut forwarded = args.clone();
    if let Some(obj) = forwarded.as_object_mut() {
        let style = obj
            .get("style")
            .or_else(|| obj.get("cun_type"))
            .and_then(Value::as_str)
            .unwrap_or("fupi")
            .to_ascii_lowercase();
        let subj = if style.contains("pima") || style.contains("披麻") {
            "pima_cun"
        } else if style.contains("zhedai") || style.contains("折带") {
            "rock_zhedai"
        } else {
            "rock_fupi"
        };
        obj.insert("subject".to_string(), json!(subj));
    }
    read_plan_xieyi_strokes(ctx, &forwarded)
}

/// 写意绘画局部逆向拟合工具（`fit_xieyi_region_strokes`）：
/// 对参考图给定语义 ROI 提取保角长笔骨架、法向隔离变宽、边缘软硬非对称度与分叉参数。
pub(super) fn read_fit_xieyi_region_strokes(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    use yanshi_ink_physics::xieyi_planner::{fit_xieyi_region_strokes, FitXieyiRegionRequest};

    let ref_path = args
        .get("reference_image")
        .or_else(|| args.get("reference_image_path"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail("fit_xieyi_region_strokes 缺少 reference_image"),
            )
        })?;
    let (img_w, img_h, ref_rgba) =
        decode_reference_image_rgba(ctx.workspace.root_path(), ref_path)?;
    let roi_bbox = if let Some(r) = parse_rect4(args.get("roi_bbox")) {
        [
            r[0].max(0.0).round() as u32,
            r[1].max(0.0).round() as u32,
            r[2].max(0.0).round() as u32,
            r[3].max(0.0).round() as u32,
        ]
    } else {
        [0, 0, img_w, img_h]
    };
    let req = FitXieyiRegionRequest {
        roi_bbox,
        stroke_budget: args
            .get("stroke_budget")
            .and_then(Value::as_u64)
            .unwrap_or(6) as usize,
        preserve_corners: args
            .get("preserve_corners")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        min_stroke_length_px: args
            .get("min_stroke_length_px")
            .and_then(Value::as_f64)
            .unwrap_or(12.0) as f32,
        ink_threshold: args
            .get("ink_threshold")
            .and_then(Value::as_f64)
            .unwrap_or(0.18) as f32,
        layer_id: args
            .get("layer_id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        tone_tiers: args
            .get("tone_tiers")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_else(|| FitXieyiRegionRequest::default().tone_tiers),
        protect_negative_space: args
            .get("protect_negative_space")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        separate_thin_bones: args
            .get("separate_thin_bones")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    };
    let result = fit_xieyi_region_strokes(&ref_rgba, img_w, img_h, &req);
    Ok(json!({
        "ok": true,
        "reference_image": ref_path,
        "image_size": [img_w, img_h],
        "roi_bbox": result.roi_bbox,
        "stroke_budget": result.stroke_budget,
        "preserve_corners": result.preserve_corners,
        "paper_luma": result.paper_luma,
        "residual_coverage": result.residual_coverage,
        "negative_space_px": result.negative_space_px,
        "chromatic_strokes": result.chromatic_strokes,
        "stroke_count": result.strokes.len(),
        "strokes": result.strokes,
    }))
}

/// 轨道 B：单步增量反演工具（`fit_delta_strokes`）：
/// 对比两帧（`prev_image` 与 `target_image`），自动做刚体平移配准消除拍照漂移，
/// 提取新增墨迹中的 1..=budget 条真实单笔中轴、实测宽度 `widths[]` 与纵向亮度/墨浓度曲线 `luma_curve[]` / `ink_curve[]`。
pub(super) fn read_fit_delta_strokes(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    use yanshi_ink_physics::xieyi_planner::{fit_delta_strokes, FitDeltaStrokesRequest};

    let prev_path = args
        .get("prev_image")
        .or_else(|| args.get("prev_image_path"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail("fit_delta_strokes 缺少 prev_image"),
            )
        })?;
    let target_path = args
        .get("target_image")
        .or_else(|| args.get("target_image_path"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail("fit_delta_strokes 缺少 target_image"),
            )
        })?;
    let (pw, ph, prev_rgba) = decode_reference_image_rgba(ctx.workspace.root_path(), prev_path)?;
    let (tw, th, target_rgba) =
        decode_reference_image_rgba(ctx.workspace.root_path(), target_path)?;
    if pw != tw || ph != th {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!(
                "fit_delta_strokes 要求 prev_image ({pw}x{ph}) 与 target_image ({tw}x{th}) 尺寸一致"
            )),
        ));
    }
    let roi_bbox = parse_rect4(args.get("roi_bbox")).map(|r| {
        [
            r[0].max(0.0).round() as u32,
            r[1].max(0.0).round() as u32,
            r[2].max(0.0).round() as u32,
            r[3].max(0.0).round() as u32,
        ]
    });
    let req = FitDeltaStrokesRequest {
        roi_bbox,
        layer_id: args
            .get("layer_id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        stroke_budget: args
            .get("stroke_budget")
            .and_then(Value::as_u64)
            .unwrap_or(3) as usize,
        max_shift_px: args
            .get("max_shift_px")
            .and_then(Value::as_i64)
            .unwrap_or(64) as i32,
        max_angle_deg: args
            .get("max_angle_deg")
            .and_then(Value::as_f64)
            .unwrap_or(6.0) as f32,
        max_scale_delta: args
            .get("max_scale_delta")
            .and_then(Value::as_f64)
            .unwrap_or(0.06) as f32,
        prev_edge_tolerance_px: args
            .get("prev_edge_tolerance_px")
            .and_then(Value::as_u64)
            .unwrap_or(2) as u32,
        delta_threshold: args
            .get("delta_threshold")
            .and_then(Value::as_f64)
            .unwrap_or(0.10) as f32,
        min_stroke_length_px: args
            .get("min_stroke_length_px")
            .and_then(Value::as_f64)
            .unwrap_or(10.0) as f32,
        curve_samples: args
            .get("curve_samples")
            .and_then(Value::as_u64)
            .unwrap_or(12) as usize,
        output_in_prev_frame: args
            .get("output_in_prev_frame")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    };
    let result = fit_delta_strokes(&prev_rgba, &target_rgba, tw, th, &req);
    Ok(json!({
        "ok": true,
        "prev_image": prev_path,
        "target_image": target_path,
        "image_size": [tw, th],
        "roi_bbox": result.roi_bbox,
        "output_in_prev_frame": result.output_in_prev_frame,
        "aligned_shift_px": result.aligned_shift_px,
        "dx": result.dx,
        "dy": result.dy,
        "angle_deg": result.angle_deg,
        "scale": result.scale,
        "pivot_xy": result.pivot_xy,
        "prev_to_target_matrix": result.prev_to_target_matrix,
        "target_to_prev_matrix": result.target_to_prev_matrix,
        "alignment_score": result.alignment_score,
        "alignment_confidence": result.alignment_confidence,
        "delta_ink_px": result.delta_ink_px,
        "paper_luma": result.paper_luma,
        "stroke_count": result.strokes.len(),
        "strokes": result.strokes,
    }))
}

/// 统一解码 PNG / JPEG 参考图到 RGBA8（优先使用内置 `yanshi_render::png::decode_png`，回退 `image` JPEG 解码）。
fn decode_reference_image_rgba(
    workspace_root: Option<&std::path::Path>,
    path: &str,
) -> Result<(u32, u32, Vec<u8>)> {
    let export_dir = export_root_for(workspace_root);
    let (bytes, _) = crate::file_source::resolve_local_image_path(
        path,
        workspace_root,
        &export_dir,
        crate::file_source::max_upload_bytes(),
    )?;
    if let Some((w, h, px)) = yanshi_render::png::decode_png(&bytes) {
        return Ok((w, h, px));
    }
    let img = image::load_from_memory(&bytes)
        .map_err(|e| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail(format!("无法解码参考图 {path}: {e}")),
            )
        })?
        .to_rgba8();
    Ok((img.width(), img.height(), img.into_raw()))
}

/// 只读批量沙盒试画与局部逆向评估工具（`evaluate_stroke_candidates`）：
/// 零画布污染、零蓄墨污染、零磁盘 PNG I/O；采用 O(dirty_rect) 局部脏矩形合成与增量 Sobel + `f64` 精确累加，
/// 与全图评估数学等价且消除 `f32` 大图累加漂移与整画布克隆开销。
pub(super) fn read_evaluate_stroke_candidates(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    use std::time::Instant;
    let t0 = Instant::now();

    let ref_path = args
        .get("reference_image_path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail("evaluate_stroke_candidates 缺少 reference_image_path"),
            )
        })?;
    let candidates = args
        .get("candidates")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail("evaluate_stroke_candidates 缺少 candidates 数组"),
            )
        })?;
    if candidates.is_empty() {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("evaluate_stroke_candidates candidates 不能为空"),
        ));
    }

    let (img_w, img_h, ref_rgba) =
        decode_reference_image_rgba(ctx.workspace.root_path(), ref_path)?;

    let (rx, ry, rw, rh) = if let Some(reg) = args.get("region").and_then(Value::as_object) {
        let x = reg.get("x").and_then(Value::as_u64).unwrap_or(0) as u32;
        let y = reg.get("y").and_then(Value::as_u64).unwrap_or(0) as u32;
        let w = reg.get("w").and_then(Value::as_u64).unwrap_or(img_w as u64) as u32;
        let h = reg.get("h").and_then(Value::as_u64).unwrap_or(img_h as u64) as u32;
        let x = x.min(img_w.saturating_sub(1));
        let y = y.min(img_h.saturating_sub(1));
        let w = w.max(1).min(img_w - x);
        let h = h.max(1).min(img_h - y);
        (x, y, w, h)
    } else {
        (0, 0, img_w.max(1), img_h.max(1))
    };

    let rw_u = rw as usize;
    let rh_u = rh as usize;
    let img_w_u = img_w as usize;
    let n_px = rw_u * rh_u;
    let mut ref_lum = vec![0.0f32; n_px];
    for py in 0..rh_u {
        let src_row = (ry as usize + py) * img_w_u + rx as usize;
        let dst_row = py * rw_u;
        for px in 0..rw_u {
            let o = (src_row + px) * 4;
            ref_lum[dst_row + px] = 0.299 * f32::from(ref_rgba[o])
                + 0.587 * f32::from(ref_rgba[o + 1])
                + 0.114 * f32::from(ref_rgba[o + 2]);
        }
    }

    let sobel_mag = |lum: &[f32], w: usize, h: usize| -> Vec<f32> {
        let mut g = vec![0.0f32; w * h];
        if w < 3 || h < 3 {
            return g;
        }
        for y in 1..h - 1 {
            let r_prev = &lum[(y - 1) * w..y * w];
            let r_curr = &lum[y * w..(y + 1) * w];
            let r_next = &lum[(y + 1) * w..(y + 2) * w];
            let out_row = &mut g[y * w..(y + 1) * w];
            for x in 1..w - 1 {
                let gx = -r_prev[x - 1] + r_prev[x + 1] - 2.0 * r_curr[x - 1] + 2.0 * r_curr[x + 1]
                    - r_next[x - 1]
                    + r_next[x + 1];
                let gy = -r_prev[x - 1] - 2.0 * r_prev[x] - r_prev[x + 1]
                    + r_next[x - 1]
                    + 2.0 * r_next[x]
                    + r_next[x + 1];
                out_row[x] = (gx * gx + gy * gy).sqrt() * 0.25;
            }
        }
        g
    };
    let ref_grad = sobel_mag(&ref_lum, rw_u, rh_u);

    let highlight_weight = args
        .get("highlight_weight")
        .and_then(Value::as_f64)
        .unwrap_or(1.8)
        .clamp(0.0, 8.0);
    let edge_weight = args
        .get("edge_weight")
        .and_then(Value::as_f64)
        .unwrap_or(0.35)
        .clamp(0.0, 2.0);
    let stroke_count_penalty = args
        .get("stroke_count_penalty")
        .and_then(Value::as_f64)
        .unwrap_or(0.008)
        .clamp(0.0, 1.0);
    let paper_kind = XuanPaperKind::parse(
        args.get("paper_type")
            .and_then(Value::as_str)
            .unwrap_or("xuan_raw"),
    );
    let reject_fragment_patches = args
        .get("reject_fragment_patches")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let min_stroke_length_px = args
        .get("min_stroke_length_px")
        .and_then(Value::as_f64)
        .unwrap_or(if reject_fragment_patches { 28.0 } else { 0.0 })
        .clamp(0.0, 2000.0) as f32;
    let allow_dots = args
        .get("allow_dots")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let base_strokes: Vec<Value> = args
        .get("base_strokes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    // 仅生成一次基础宣纸底图（若有 base_strokes 先预渲染现有骨架底图），再预计算亮度、Sobel 梯度与精确 f64 基准总损失
    let doc_seed = hash_doc_seed(&ctx.doc_id);
    let mut base_rgba: Vec<u8> = yanshi_ink_physics::xuan_substrate::generate_xuan_paper_rgba(
        rw, rh, paper_kind, doc_seed, 0.35,
    );
    let apply_eval_stroke =
        |world: &mut InkPhysicsWorld, si: usize, st_val: &Value| -> (PixelRect, f32, f32, bool) {
            let mut pts = parse_stroke_sample_points(st_val);
            if pts.is_empty() {
                return (PixelRect::empty(), 0.0, 0.0, false);
            }
            let mut arc_len = 0.0f32;
            for w in pts.windows(2) {
                let dx = w[1].x - w[0].x;
                let dy = w[1].y - w[0].y;
                arc_len += (dx * dx + dy * dy).sqrt();
            }
            for p in &mut pts {
                p.x -= rx as f32;
                p.y -= ry as f32;
            }
            let size_px = st_val.get("size").and_then(Value::as_f64).unwrap_or(18.0) as f32;
            let brush_name = st_val
                .get("brush")
                .and_then(Value::as_str)
                .unwrap_or("maobi-jianhao");
            let pigment_type = st_val
                .get("pigment_type")
                .and_then(Value::as_str)
                .unwrap_or("pine_soot");
            let ink_tone_s = st_val
                .get("ink_tone")
                .and_then(Value::as_str)
                .map(|t| t.trim().to_ascii_lowercase());
            let (def_rgb, def_op, def_dil) = match ink_tone_s.as_deref() {
                Some("jiao" | "焦" | "焦墨") => ([10u8, 9, 8], 0.98f64, 0.08f32),
                Some("nong" | "浓" | "浓墨") => ([20u8, 19, 18], 0.90, 0.22),
                Some("zhong" | "重" | "重墨") => ([44u8, 42, 40], 0.74, 0.52),
                Some("dan" | "淡" | "淡墨") => ([92u8, 90, 88], 0.44, 0.72),
                Some("qing" | "清" | "清墨") => ([152u8, 149, 145], 0.24, 0.76),
                _ => ([18u8, 16, 14], 0.90, 0.72),
            };
            let tip_rgb = parse_rgb_value(st_val.get("color"), def_rgb);
            let dip_o = st_val.get("ink_dip").and_then(Value::as_object);
            let tip_ink = dip_o
                .and_then(|o| o.get("tip_ink").and_then(Value::as_f64))
                .or_else(|| st_val.get("opacity").and_then(Value::as_f64))
                .unwrap_or(def_op) as f32;
            let belly_ink = dip_o
                .and_then(|o| o.get("belly_ink").and_then(Value::as_f64))
                .unwrap_or(tip_ink as f64 * 0.60) as f32;
            let eval_dry_brush = st_val
                .get("dry_brush")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 1.0) as f32;
            let eval_explicit_water = dip_o
                .and_then(|o| o.get("water_load").and_then(Value::as_f64))
                .or_else(|| {
                    st_val
                        .get("wet_ink")
                        .and_then(|w| w.get("water"))
                        .and_then(Value::as_f64)
                });
            let raw_eval_water = eval_explicit_water.unwrap_or(0.62) as f32;
            let water = if eval_explicit_water.is_none() && eval_dry_brush > 0.05 {
                let dry_target = (0.48 - 0.42 * eval_dry_brush).clamp(0.06, 0.48);
                raw_eval_water.min(dry_target).clamp(0.06, 0.92)
            } else {
                raw_eval_water
            };
            let eval_splay_boost = (st_val
                .get("splay_boost")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 1.0) as f32)
                .max(if eval_dry_brush > 0.15 {
                    ((eval_dry_brush - 0.15) * 0.88).clamp(0.0, 0.78)
                } else {
                    0.0
                });
            let water_dilutes_ink = st_val
                .get("wet_ink")
                .and_then(|w| {
                    w.get("water_dilutes_ink")
                        .or_else(|| w.get("water_dilutes"))
                })
                .or_else(|| st_val.get("water_dilutes_ink"))
                .or_else(|| st_val.get("water_dilutes"))
                .map(|v| {
                    if let Some(b) = v.as_bool() {
                        if b {
                            def_dil
                        } else {
                            0.0
                        }
                    } else {
                        v.as_f64().unwrap_or(f64::from(def_dil)) as f32
                    }
                })
                .unwrap_or(def_dil)
                .clamp(0.0, 1.0);
            let nib_ar = st_val
                .get("nib_aspect_ratio")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32;
            let preserve_w = st_val
                .get("preserve_stroke_width")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let side_grad = st_val
                .get("side_ink_gradient")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let dry_crisp = st_val
                .get("dry_edge_crispness")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let symmetric_wash = st_val
                .get("symmetric_wash")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let long_grad = st_val
                .get("longitudinal_ink_gradient")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let edge_soft = st_val
                .get("edge_soft")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let paper_bite = st_val
                .get("paper_bite")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 1.0));
            let eval_tip_taper = st_val
                .get("tip_taper_ratio")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 1.0));
            let eval_entry_taper = st_val
                .get("entry_taper_ratio")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 1.0));
            let eval_lift_fade = st_val
                .get("lift_fade_length")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 0.85));
            let eval_exit_feather = st_val
                .get("exit_feather_spread")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.5, 3.0));
            let eval_wet_repel = st_val
                .get("wet_repulsion")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 1.0))
                .unwrap_or(0.0);
            let eval_entry_style = match st_val.get("entry_style").and_then(Value::as_str) {
                Some("cang_feng") => EntryStyle::CangFeng,
                Some("lu_feng") => EntryStyle::LuFeng,
                Some("qie_feng") => EntryStyle::QieFeng,
                Some("can_tou") => EntryStyle::CanTou,
                _ => EntryStyle::Default,
            };
            let eval_exit_style = match st_val.get("exit_style").and_then(Value::as_str) {
                Some("hui_feng") => ExitStyle::HuiFeng,
                Some("chu_feng") => ExitStyle::ChuFeng,
                Some("xuan_zhen") => ExitStyle::XuanZhen,
                Some("chui_lu") => ExitStyle::ChuiLu,
                Some("yan_wei") => ExitStyle::YanWei,
                Some("zhuan_round") => ExitStyle::ZhuanRound,
                Some("mist_fade") => ExitStyle::MistFade,
                _ => ExitStyle::Default,
            };
            let eval_ink_curve: Vec<f32> =
                if let Some(arr) = st_val.get("ink_curve").and_then(Value::as_array) {
                    arr.iter()
                        .filter_map(|v| v.as_f64().map(|x| (x as f32).clamp(0.02, 1.0)))
                        .collect()
                } else if let Some(arr) = st_val.get("luma_curve").and_then(Value::as_array) {
                    arr.iter()
                        .filter_map(|v| v.as_f64().map(|x| (1.0 - x as f32).clamp(0.02, 1.0)))
                        .collect()
                } else {
                    Vec::new()
                };
            let eval_floor_luma = st_val
                .get("ink_floor_luma")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 0.92))
                .unwrap_or(0.0);
            let is_explicit_dot = st_val
                .get("is_dot")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || (allow_dots && size_px <= 10.0 && arc_len <= 14.0);
            let outcome = world.apply_stroke(&InkStrokeRequest {
                layer_id: "eval",
                atom_seq: (si + 1) as u64,
                brush_name,
                size_px,
                points: &pts,
                use_reservoir: false,
                fallback_tip_rgb: tip_rgb,
                fallback_belly_rgb: tip_rgb,
                fallback_tip_ink: tip_ink,
                fallback_belly_ink: belly_ink,
                fallback_water: water,
                water_dilutes_ink,
                pigment_type,
                paper_kind,
                entry_style: eval_entry_style,
                exit_style: eval_exit_style,
                edge_soft,
                paper_bite,
                tip_taper_ratio: eval_tip_taper,
                entry_taper_ratio: eval_entry_taper,
                lift_fade_length: eval_lift_fade,
                exit_feather_spread: eval_exit_feather,
                ink_curve: &eval_ink_curve,
                splay_boost: eval_splay_boost,
                wet_repulsion: eval_wet_repel,
                longitudinal_ink_gradient: long_grad,
                ink_floor_luma: eval_floor_luma,
                nib_aspect_ratio: nib_ar,
                preserve_stroke_width: preserve_w,
                side_ink_gradient: side_grad,
                dry_edge_crispness: dry_crisp,
                symmetric_wash,
                evolve_steps: 2,
                ..InkStrokeRequest::default()
            });
            (outcome.dirty_rect, arc_len, size_px, is_explicit_dot)
        };
    if !base_strokes.is_empty() {
        let mut base_world = InkPhysicsWorld::new(doc_seed, rw, rh);
        base_world.ensure_layer("eval", paper_kind);
        let mut base_dr = PixelRect::empty();
        for (si, st_val) in base_strokes.iter().enumerate() {
            let (dr, _, _, _) = apply_eval_stroke(&mut base_world, si, st_val);
            base_dr = base_dr.union(dr);
        }
        let bdr = base_dr.clamp_to_canvas(rw, rh);
        if !bdr.is_empty() {
            if let Some(layer) = base_world.layer("eval") {
                let paper_copy = base_rgba.clone();
                layer.composite_rect_over_base(bdr, rw, rh, &paper_copy, &mut base_rgba);
            }
        }
    }
    let mut base_lum = vec![0.0f32; n_px];
    let mut base_l1_sum = 0.0f64;
    let mut base_hl_sum = 0.0f64;
    const INV_255: f64 = 1.0 / 255.0;
    for i in 0..n_px {
        let o = i * 4;
        let bl = 0.299 * f32::from(base_rgba[o])
            + 0.587 * f32::from(base_rgba[o + 1])
            + 0.114 * f32::from(base_rgba[o + 2]);
        base_lum[i] = bl;
        let rl = ref_lum[i];
        let diff = f64::from((bl - rl).abs()) * INV_255;
        base_l1_sum += diff;
        if rl > 228.0 && bl < rl - 6.0 {
            base_hl_sum += diff;
        }
    }
    let base_grad = sobel_mag(&base_lum, rw_u, rh_u);
    let mut base_g_sum = 0.0f64;
    for i in 0..n_px {
        base_g_sum += f64::from((base_grad[i] - ref_grad[i]).abs()) * INV_255;
    }
    let inv_n = 1.0 / n_px.max(1) as f64;
    let base_l1 = base_l1_sum * inv_n;
    let base_hl = base_hl_sum * inv_n;
    let base_edge = base_g_sum * inv_n;
    let base_loss = base_l1 + highlight_weight * base_hl + edge_weight * base_edge;

    // 单候选 O(dirty_rect) 局部增量评估（复用水墨子缓冲，零整图克隆、零全图 Sobel）
    let eval_one = |ci: usize,
                    cand: &Value,
                    sub_rgba: &mut Vec<u8>,
                    sub_lum: &mut Vec<f32>|
     -> Value {
        let stroke_specs: Vec<&Value> =
            if let Some(arr) = cand.get("strokes").and_then(Value::as_array) {
                arr.iter().collect()
            } else {
                vec![cand]
            };
        let mut world = InkPhysicsWorld::new(doc_seed ^ (ci as u64 + 1), rw, rh);
        world.ensure_layer("eval", paper_kind);
        let mut valid_strokes = 0usize;
        let mut dirty_rect = PixelRect::empty();
        let mut fragment_patch_count = 0usize;
        for (si, st_val) in stroke_specs.iter().enumerate() {
            let (dr, arc_len, _size_px, is_dot) = apply_eval_stroke(&mut world, si, st_val);
            if dr.is_empty() && arc_len <= 0.0 {
                continue;
            }
            if min_stroke_length_px > 0.0 && !is_dot && arc_len < min_stroke_length_px {
                fragment_patch_count += 1;
            }
            dirty_rect = dirty_rect.union(dr);
            valid_strokes += 1;
        }

        let dr = dirty_rect.clamp_to_canvas(rw, rh);
        let (l1, hl, edge_l) = if dr.is_empty() {
            (base_l1, base_hl, base_edge)
        } else if let Some(layer) = world.layer("eval") {
            let dx0 = dr.x0 as usize;
            let dy0 = dr.y0 as usize;
            let dw = dr.width();
            let dh = dr.height();
            let sub_n = dw * dh;
            sub_rgba.resize(sub_n * 4, 0);
            sub_lum.resize(sub_n, 0.0);
            layer.composite_rect_into_subrect(dr, rw, rh, &base_rgba, sub_rgba);

            let mut l1_delta = 0.0f64;
            let mut hl_delta = 0.0f64;
            for ly in 0..dh {
                let gy = dy0 + ly;
                let g_row = gy * rw_u + dx0;
                let s_row = ly * dw;
                for lx in 0..dw {
                    let s_idx = s_row + lx;
                    let o = s_idx * 4;
                    let cl = 0.299 * f32::from(sub_rgba[o])
                        + 0.587 * f32::from(sub_rgba[o + 1])
                        + 0.114 * f32::from(sub_rgba[o + 2]);
                    sub_lum[s_idx] = cl;
                    let g_idx = g_row + lx;
                    let bl = base_lum[g_idx];
                    if (cl - bl).abs() < 1e-6 {
                        continue;
                    }
                    let rl = ref_lum[g_idx];
                    let old_diff = f64::from((bl - rl).abs()) * INV_255;
                    let new_diff = f64::from((cl - rl).abs()) * INV_255;
                    l1_delta += new_diff - old_diff;
                    if rl > 228.0 {
                        let old_hl = if bl < rl - 6.0 { old_diff } else { 0.0 };
                        let new_hl = if cl < rl - 6.0 { new_diff } else { 0.0 };
                        hl_delta += new_hl - old_hl;
                    }
                }
            }

            // 仅对脏矩形外扩 1px 的 Sobel 3×3 支撑域计算精确梯度增量
            let mut g_delta = 0.0f64;
            if rw_u >= 3 && rh_u >= 3 {
                let sy0 = dy0.saturating_sub(1).max(1);
                let sy1 = (dy0 + dh + 1).min(rh_u - 1);
                let sx0 = dx0.saturating_sub(1).max(1);
                let sx1 = (dx0 + dw + 1).min(rw_u - 1);
                let dx1 = dx0 + dw;
                let dy1 = dy0 + dh;
                let lum_at = |x: usize, y: usize| -> f32 {
                    if x >= dx0 && x < dx1 && y >= dy0 && y < dy1 {
                        sub_lum[(y - dy0) * dw + (x - dx0)]
                    } else {
                        base_lum[y * rw_u + x]
                    }
                };
                for y in sy0..sy1 {
                    let row = y * rw_u;
                    for x in sx0..sx1 {
                        let tl = lum_at(x - 1, y - 1);
                        let tc = lum_at(x, y - 1);
                        let tr = lum_at(x + 1, y - 1);
                        let ml = lum_at(x - 1, y);
                        let mr = lum_at(x + 1, y);
                        let bl = lum_at(x - 1, y + 1);
                        let bc = lum_at(x, y + 1);
                        let br = lum_at(x + 1, y + 1);
                        let gx = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
                        let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
                        let cand_g = (gx * gx + gy * gy).sqrt() * 0.25;
                        let idx = row + x;
                        let rg = ref_grad[idx];
                        let old_g = f64::from((base_grad[idx] - rg).abs()) * INV_255;
                        let new_g = f64::from((cand_g - rg).abs()) * INV_255;
                        g_delta += new_g - old_g;
                    }
                }
            }

            (
                ((base_l1_sum + l1_delta).max(0.0)) * inv_n,
                ((base_hl_sum + hl_delta).max(0.0)) * inv_n,
                ((base_g_sum + g_delta).max(0.0)) * inv_n,
            )
        } else {
            (base_l1, base_hl, base_edge)
        };

        let rejected = fragment_patch_count > 0;
        let total = l1
            + highlight_weight * hl
            + edge_weight * edge_l
            + stroke_count_penalty * valid_strokes as f64
            + if rejected { 10.0 } else { 0.0 };
        json!({
            "index": ci,
            "score": (total * 10000.0).round() / 10000.0,
            "l1_loss": (l1 * 10000.0).round() / 10000.0,
            "highlight_penalty": (hl * 10000.0).round() / 10000.0,
            "edge_loss": (edge_l * 10000.0).round() / 10000.0,
            "stroke_count": valid_strokes,
            "improved": !rejected && total < base_loss,
            "rejected": rejected,
            "reject_reason": if rejected { Value::String("fragment_patch".into()) } else { Value::Null },
        })
    };

    let scores: Vec<Value> = if candidates.len() >= 4 {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(candidates.len())
            .clamp(1, 8);
        let chunk_size = candidates.len().div_ceil(workers);
        let mut results: Vec<Vec<Value>> = Vec::with_capacity(workers);
        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers);
            for (wi, chunk) in candidates.chunks(chunk_size).enumerate() {
                let start = wi * chunk_size;
                let eval_ref = &eval_one;
                handles.push(scope.spawn(move || {
                    let mut sub_rgba = Vec::new();
                    let mut sub_lum = Vec::new();
                    chunk
                        .iter()
                        .enumerate()
                        .map(|(li, c)| eval_ref(start + li, c, &mut sub_rgba, &mut sub_lum))
                        .collect::<Vec<Value>>()
                }));
            }
            for h in handles {
                results.push(h.join().unwrap_or_default());
            }
        });
        results.into_iter().flatten().collect()
    } else {
        let mut sub_rgba = Vec::new();
        let mut sub_lum = Vec::new();
        candidates
            .iter()
            .enumerate()
            .map(|(i, c)| eval_one(i, c, &mut sub_rgba, &mut sub_lum))
            .collect()
    };

    let mut best_index = 0usize;
    let mut best_score = f64::INFINITY;
    for s in &scores {
        let idx = s.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        let sc = s
            .get("score")
            .and_then(Value::as_f64)
            .unwrap_or(f64::INFINITY);
        if sc < best_score {
            best_score = sc;
            best_index = idx;
        }
    }

    let rejected_count = scores
        .iter()
        .filter(|sc| sc.get("rejected").and_then(Value::as_bool).unwrap_or(false))
        .count();
    Ok(json!({
        "ok": true,
        "region": { "x": rx, "y": ry, "w": rw, "h": rh },
        "base_loss": (base_loss * 10000.0).round() / 10000.0,
        "best_index": best_index,
        "best_score": (best_score * 10000.0).round() / 10000.0,
        "candidate_count": scores.len(),
        "rejected_count": rejected_count,
        "base_stroke_count": base_strokes.len(),
        "elapsed_ms": (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
        "scores": scores,
    }))
}
