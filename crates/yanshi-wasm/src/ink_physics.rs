//! 浏览器端同源国画水墨与书法物理引擎绑定（V4.6）。
//!
//! 直接复用纯 Rust + `libm` 确定性 `yanshi-ink-physics` 内核（`default-features = false`，零线程依赖），
//! 确保浏览器本地落笔与服务端渲染在每一像素上完全同源。

use serde_json::{json, Value};
use wasm_bindgen::prelude::*;
use yanshi_ink_physics::bristle3d::{
    CornerStyle, EntryStyle, ExitStyle, InkLoadDirection, StrokeSamplePoint,
};
use yanshi_ink_physics::tile_field::PixelRect;
use yanshi_ink_physics::two_phase_fluid::AdvectionMode;
use yanshi_ink_physics::xuan_substrate::{InkGlueKind, XuanPaperKind};
use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

fn parse_rgb_array(v: Option<&Value>, fallback: [u8; 3]) -> [u8; 3] {
    let Some(val) = v else {
        return fallback;
    };
    if let Some(arr) = val.as_array() {
        if arr.len() >= 3 {
            let r = arr[0].as_u64().unwrap_or(u64::from(fallback[0])).min(255) as u8;
            let g = arr[1].as_u64().unwrap_or(u64::from(fallback[1])).min(255) as u8;
            let b = arr[2].as_u64().unwrap_or(u64::from(fallback[2])).min(255) as u8;
            return [r, g, b];
        }
    }
    if let Some(s) = val.as_str() {
        let hex = s.trim().trim_start_matches('#');
        if hex.len() == 6 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&hex[0..2], 16),
                u8::from_str_radix(&hex[2..4], 16),
                u8::from_str_radix(&hex[4..6], 16),
            ) {
                return [r, g, b];
            }
        }
    }
    fallback
}

/// 浏览器端确定性水墨与书法物理世界句柄。
#[wasm_bindgen]
pub struct WasmInkWorld {
    world: InkPhysicsWorld,
    atom_seq: u64,
    last_delta_rgba: Vec<u8>,
}

#[wasm_bindgen]
impl WasmInkWorld {
    /// 新建水墨物理世界（`doc_seed` 决定宣纸纤维与洒金分布，与服务端完全一致）。
    #[wasm_bindgen(constructor)]
    pub fn new(doc_seed: u64, width: u32, height: u32) -> Self {
        Self {
            world: InkPhysicsWorld::new(doc_seed, width.max(1), height.max(1)),
            atom_seq: 0,
            last_delta_rgba: Vec::new(),
        }
    }

    /// 执行一笔同源 V4.6 水墨/书法物理落笔，返回 JSON 元数据（脏矩形、干湿窗口与蓄墨余量）；
    /// 随后调用 [`Self::take_last_delta_rgba`] 获取增量 RGBA 像素缓冲。
    pub fn apply_stroke_json(&mut self, request_json: &str) -> String {
        let v: Value = match serde_json::from_str(request_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let layer_id = v.get("layer_id").and_then(Value::as_str).unwrap_or("ink");
        let brush_name = v
            .get("brush")
            .and_then(Value::as_str)
            .unwrap_or("maobi-shufa");
        let size_px = v.get("size").and_then(Value::as_f64).unwrap_or(18.0) as f32;
        let pts_val = match v.get("points").and_then(Value::as_array) {
            Some(a) if a.len() >= 2 => a,
            _ => {
                return json!({ "ok": false, "error": "points requires at least 2 entries" })
                    .to_string()
            }
        };
        let mut points = Vec::with_capacity(pts_val.len());
        for pt in pts_val {
            if let Some(arr) = pt.as_array() {
                if arr.len() >= 2 {
                    let x = arr[0].as_f64().unwrap_or(0.0) as f32;
                    let y = arr[1].as_f64().unwrap_or(0.0) as f32;
                    let pressure = arr.get(2).and_then(Value::as_f64).unwrap_or(0.75) as f32;
                    points.push(StrokeSamplePoint {
                        x,
                        y,
                        pressure,
                        ..Default::default()
                    });
                }
            } else if let Some(obj) = pt.as_object() {
                points.push(StrokeSamplePoint {
                    x: obj.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    y: obj.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    pressure: obj.get("pressure").and_then(Value::as_f64).unwrap_or(0.75) as f32,
                    width: obj.get("width").and_then(Value::as_f64).map(|w| w as f32),
                    ..Default::default()
                });
            }
        }
        if points.len() < 2 {
            return json!({ "ok": false, "error": "parsed fewer than 2 valid points" }).to_string();
        }

        self.atom_seq = self.atom_seq.wrapping_add(1);
        let tip_rgb = parse_rgb_array(v.get("color").or_else(|| v.get("tip_rgb")), [18, 16, 14]);
        let belly_rgb = parse_rgb_array(v.get("belly_rgb"), tip_rgb);
        let root_color = v
            .get("root_color")
            .map(|rv| parse_rgb_array(Some(rv), belly_rgb));
        let paper_kind = XuanPaperKind::parse(
            v.get("paper_type")
                .and_then(Value::as_str)
                .unwrap_or("xuan_raw"),
        );
        let ink_glue = InkGlueKind::parse(
            v.get("ink_glue")
                .or_else(|| v.get("ink_type"))
                .and_then(Value::as_str),
        );

        let req = InkStrokeRequest {
            layer_id,
            atom_seq: self.atom_seq,
            brush_name,
            size_px,
            points: &points,
            use_reservoir: v
                .get("use_reservoir")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            brush_slot: v
                .get("brush_slot")
                .and_then(Value::as_str)
                .unwrap_or("primary"),
            pigment_type: v
                .get("pigment_type")
                .and_then(Value::as_str)
                .unwrap_or("pine_soot"),
            fallback_tip_rgb: tip_rgb,
            fallback_belly_rgb: belly_rgb,
            fallback_tip_ink: v.get("tip_ink").and_then(Value::as_f64).unwrap_or(0.92) as f32,
            fallback_belly_ink: v.get("belly_ink").and_then(Value::as_f64).unwrap_or(0.82) as f32,
            fallback_water: v.get("water").and_then(Value::as_f64).unwrap_or(0.35) as f32,
            paper_kind,
            evolve_steps: v.get("evolve_steps").and_then(Value::as_u64).unwrap_or(2) as usize,
            entry_style: EntryStyle::parse(v.get("entry_style").and_then(Value::as_str)),
            exit_style: ExitStyle::parse(v.get("exit_style").and_then(Value::as_str)),
            corner_style: CornerStyle::parse(v.get("corner_style").and_then(Value::as_str)),
            entry_angle_deg: v
                .get("entry_angle_deg")
                .and_then(Value::as_f64)
                .unwrap_or(45.0) as f32,
            paper_bite: v
                .get("paper_bite")
                .and_then(Value::as_f64)
                .map(|x| x as f32),
            speed_dynamics: v
                .get("speed_dynamics")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32,
            root_color,
            ink_glue,
            ink_load_direction: InkLoadDirection::parse(
                v.get("ink_load_direction").and_then(Value::as_str),
            ),
            advection_mode: AdvectionMode::parse(v.get("advection_mode").and_then(Value::as_str)),
            depletion_scale: v
                .get("depletion_scale")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
            reservoir_capacity: v
                .get("reservoir_capacity")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
            zhuang_ku_phase: v.get("zhuang_ku_phase").and_then(Value::as_str),
            centrifugal_splay: v
                .get("centrifugal_splay")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32,
            gravity_angle_deg: v
                .get("gravity_tilt")
                .and_then(|g| g.get("angle_deg"))
                .and_then(Value::as_f64)
                .unwrap_or(90.0) as f32,
            gravity_strength: v
                .get("gravity_tilt")
                .and_then(|g| g.get("strength"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32,
            ..Default::default()
        };

        let (outcome, rgba) = self.world.apply_stroke_with_delta(&req);
        let wetness = self
            .world
            .query_wetness_window(layer_id, outcome.dirty_rect);
        self.last_delta_rgba = rgba;
        json!({
            "ok": true,
            "dirty_rect": {
                "x": outcome.dirty_rect.x0,
                "y": outcome.dirty_rect.y0,
                "w": outcome.dirty_rect.width(),
                "h": outcome.dirty_rect.height(),
            },
            "active_fluid_tiles": outcome.active_fluid_tiles,
            "wetness_window": wetness,
            "reservoir_remaining": outcome.reservoir_remaining.as_ref().map(|r| r.remaining_json()),
        })
        .to_string()
    }

    /// 取走上一笔产生的增量 RGBA 像素缓冲（移交所有权，零额外拷贝）。
    pub fn take_last_delta_rgba(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.last_delta_rgba)
    }

    /// 查询图层指定区域的干湿度窗口诊断（JSON）。
    pub fn query_wetness_window_json(
        &self,
        layer_id: &str,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    ) -> String {
        let rep = self
            .world
            .query_wetness_window(layer_id, PixelRect { x0, y0, x1, y1 });
        serde_json::to_string(&rep).unwrap_or_else(|_| "{}".to_string())
    }

    /// V4.8 时间轴自然风干推进（支持浏览器端实时蒸发至 semi_dry_optimal 黄金窗口）。
    /// V4.9 P0-2b：WASM 端原生泼墨大块面（`ink_wash_patch`）同源渲染。
    pub fn apply_wash_patch_json(&mut self, req_json: &str) -> String {
        let v: Value = match serde_json::from_str(req_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let parse_ring = |val: Option<&Value>| -> Vec<[f32; 2]> {
            val.and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|it| {
                            let a = it.as_array()?;
                            if a.len() >= 2 {
                                Some([a[0].as_f64()? as f32, a[1].as_f64()? as f32])
                            } else {
                                None
                            }
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let polygon = parse_ring(v.get("polygon"));
        if polygon.len() < 3 {
            return json!({ "ok": false, "error": "polygon requires >= 3 points" }).to_string();
        }
        let holes_owned: Vec<Vec<[f32; 2]>> = v
            .get("holes")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|h| parse_ring(Some(h)))
                    .filter(|r| r.len() >= 3)
                    .collect()
            })
            .unwrap_or_default();
        let holes_slices: Vec<&[[f32; 2]]> = holes_owned.iter().map(Vec::as_slice).collect();
        let rgb = v
            .get("rgb")
            .and_then(Value::as_array)
            .filter(|a| a.len() >= 3)
            .map(|a| {
                [
                    a[0].as_u64().unwrap_or(22) as u8,
                    a[1].as_u64().unwrap_or(22) as u8,
                    a[2].as_u64().unwrap_or(24) as u8,
                ]
            })
            .unwrap_or([22, 22, 24]);
        let req = yanshi_ink_physics::wash_patch::InkWashPatchRequest {
            layer_id: v.get("layer_id").and_then(Value::as_str).unwrap_or("ink"),
            atom_seq: v.get("atom_seq").and_then(Value::as_u64).unwrap_or(1),
            polygon: &polygon,
            holes: &holes_slices,
            rgb,
            ink_amount: v.get("ink_amount").and_then(Value::as_f64).unwrap_or(0.72) as f32,
            water: v.get("water").and_then(Value::as_f64).unwrap_or(0.68) as f32,
            pigment_type: v
                .get("pigment_type")
                .and_then(Value::as_str)
                .unwrap_or("pine_soot"),
            paper_kind: XuanPaperKind::parse(
                v.get("paper_type")
                    .and_then(Value::as_str)
                    .unwrap_or("xuan_raw"),
            ),
            fiber_edge_roughness: v
                .get("fiber_edge_roughness")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
            evolve_steps: v.get("evolve_steps").and_then(Value::as_u64).unwrap_or(6) as usize,
            ..Default::default()
        };
        let (out, delta) = self.world.apply_wash_patch_with_delta(&req);
        let metrics = yanshi_ink_physics::compute_delta_metrics_patch(
            &delta,
            &polygon,
            &holes_slices,
            out.wet_merge_clamped_ratio,
        );
        json!({
            "ok": true,
            "dirty": { "x": out.dirty_rect.x0, "y": out.dirty_rect.y0, "w": out.dirty_rect.width(), "h": out.dirty_rect.height() },
            "active_fluid_tiles": out.active_fluid_tiles,
            "ink_coverage_px": metrics.ink_coverage_px,
            "mean_ink_darkness": metrics.mean_ink_darkness,
            "actual_bleed_px": metrics.actual_bleed_px,
            "wet_merge_clamped_ratio": metrics.wet_merge_clamped_ratio,
        })
        .to_string()
    }

    /// V4.8 P1-3：WASM 端按秒推进图层自然风干蒸发。
    pub fn advance_drying_json(&mut self, layer_id: &str, seconds: f32) -> String {
        let (dirty, reclaimed, report) = if layer_id.is_empty() || layer_id == "*" {
            self.world.advance_drying_all(seconds)
        } else {
            self.world.advance_drying(layer_id, seconds)
        };
        json!({
            "ok": true,
            "seconds": seconds.clamp(0.5, 300.0),
            "reclaimed_tiles": reclaimed,
            "dirty_rect": { "x": dirty.x0, "y": dirty.y0, "w": dirty.width(), "h": dirty.height() },
            "wetness_window": report,
        })
        .to_string()
    }

    /// V4.7 跨层干湿度窗口查询（支持浏览器端与服务端一致的跨层破墨时机判断）。
    pub fn query_wetness_window_coupled_json(
        &self,
        layer_id: &str,
        couple_layers_json: &str,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    ) -> String {
        let owned: Vec<String> = serde_json::from_str(couple_layers_json).unwrap_or_default();
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let rep =
            self.world
                .query_wetness_window_coupled(layer_id, &refs, PixelRect { x0, y0, x1, y1 });
        serde_json::to_string(&rep).unwrap_or_else(|_| "{}".to_string())
    }

    /// V4.7 浏览器端逐笔实时生长回放（对齐服务端 `substroke_progression`）：
    /// 按弧长与速度曲线（`calligraphy` 起收慢中段疾 / `ease_in_out` / `linear`）截取 `0..=progress` 子轨迹并输出增量 RGBA。
    pub fn apply_stroke_progressive_json(
        &mut self,
        req_json: &str,
        progress: f32,
        speed_curve: &str,
    ) -> String {
        let mut v: Value = match serde_json::from_str(req_json) {
            Ok(val) => val,
            Err(e) => return json!({ "ok": false, "error": e.to_string() }).to_string(),
        };
        let p = progress.clamp(0.0, 1.0);
        let mapped_p = match speed_curve.trim().to_ascii_lowercase().as_str() {
            "linear" => p,
            "ease_in_out" => p * p * (3.0 - 2.0 * p),
            _ => {
                // calligraphy 速度曲线：起笔顿挫慢、中段行笔疾、收笔回锋慢
                let s = p * p * (3.0 - 2.0 * p);
                (s * 0.72 + p * 0.28).clamp(0.0, 1.0)
            }
        };
        let Some(raw_pts) = v.get("points").and_then(Value::as_array) else {
            return json!({ "ok": false, "error": "missing points" }).to_string();
        };
        let parsed: Vec<(f32, f32, f32)> = raw_pts
            .iter()
            .filter_map(|item| {
                let arr = item.as_array()?;
                let x = arr.first()?.as_f64()? as f32;
                let y = arr.get(1)?.as_f64()? as f32;
                let pr = arr.get(2).and_then(Value::as_f64).unwrap_or(0.75) as f32;
                Some((x, y, pr))
            })
            .collect();
        if parsed.len() < 2 {
            return self.apply_stroke_json(req_json);
        }
        let mut cum = vec![0.0f32; parsed.len()];
        for i in 1..parsed.len() {
            let dx = parsed[i].0 - parsed[i - 1].0;
            let dy = parsed[i].1 - parsed[i - 1].1;
            cum[i] = cum[i - 1] + (dx * dx + dy * dy).sqrt();
        }
        let total_len = *cum.last().unwrap_or(&0.0);
        let target_len = (total_len * mapped_p).max(1e-3);
        let mut sliced: Vec<Value> = vec![json!([parsed[0].0, parsed[0].1, parsed[0].2])];
        for i in 1..parsed.len() {
            if cum[i] <= target_len {
                sliced.push(json!([parsed[i].0, parsed[i].1, parsed[i].2]));
            } else {
                let seg = (cum[i] - cum[i - 1]).max(1e-5);
                let t = ((target_len - cum[i - 1]) / seg).clamp(0.0, 1.0);
                let nx = parsed[i - 1].0 + (parsed[i].0 - parsed[i - 1].0) * t;
                let ny = parsed[i - 1].1 + (parsed[i].1 - parsed[i - 1].1) * t;
                let np = parsed[i - 1].2 + (parsed[i].2 - parsed[i - 1].2) * t;
                sliced.push(json!([nx, ny, np]));
                break;
            }
        }
        v["points"] = Value::Array(sliced);
        let sliced_json = v.to_string();
        self.apply_stroke_json(&sliced_json)
    }

    /// 推进所有图层干燥收水（`steps` 为演进步数，0 时直接彻底收干）。
    pub fn dry_all_layers(&mut self, steps: u32) {
        self.world.dry_all_layers(steps as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_ink_world_matches_native_physics_bit_for_bit() {
        let mut wasm_w = WasmInkWorld::new(20260406, 128, 128);
        let res: Value = serde_json::from_str(&wasm_w.apply_stroke_json(
            r##"{
                "layer_id": "cal",
                "brush": "maobi-shufa",
                "size": 16.0,
                "color": "#141210",
                "entry_style": "qie_feng",
                "corner_style": "square_chisel",
                "paper_bite": 0.4,
                "speed_dynamics": 0.5,
                "ink_glue": "sumo",
                "evolve_steps": 3,
                "water": 0.45,
                "points": [[24, 32, 0.78], [96, 32, 0.80], [96, 100, 0.82]]
            }"##,
        ))
        .unwrap();
        assert_eq!(res["ok"], json!(true));
        let wasm_rgba = wasm_w.take_last_delta_rgba();
        assert!(!wasm_rgba.is_empty());

        let mut native_w = InkPhysicsWorld::new(20260406, 128, 128);
        let pts = vec![
            StrokeSamplePoint {
                x: 24.0,
                y: 32.0,
                pressure: 0.78,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 96.0,
                y: 32.0,
                pressure: 0.80,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 96.0,
                y: 100.0,
                pressure: 0.82,
                ..Default::default()
            },
        ];
        let (_, native_rgba) = native_w.apply_stroke_with_delta(&InkStrokeRequest {
            layer_id: "cal",
            atom_seq: 1,
            brush_name: "maobi-shufa",
            size_px: 16.0,
            points: &pts,
            fallback_tip_rgb: [20, 18, 16],
            fallback_belly_rgb: [20, 18, 16],
            fallback_tip_ink: 0.92,
            fallback_belly_ink: 0.82,
            fallback_water: 0.45,
            evolve_steps: 3,
            entry_style: EntryStyle::QieFeng,
            corner_style: CornerStyle::SquareChisel,
            paper_bite: Some(0.4),
            speed_dynamics: 0.5,
            ink_glue: InkGlueKind::SuMo,
            ..Default::default()
        });
        assert_eq!(
            wasm_rgba, native_rgba,
            "WASM 与服务端水墨物理引擎必须逐字节一致"
        );
    }

    #[test]
    fn wasm_progressive_substroke_grows_monotonically_with_calligraphy_curve() {
        let stroke = r##"{
            "layer_id": "cal",
            "brush": "maobi-shufa",
            "size": 14.0,
            "color": "#141210",
            "evolve_steps": 1,
            "water": 0.35,
            "points": [[16, 64, 0.78], [112, 64, 0.80]]
        }"##;
        let mut w_early = WasmInkWorld::new(4701, 128, 128);
        let r1: Value = serde_json::from_str(&w_early.apply_stroke_progressive_json(
            stroke,
            0.35,
            "calligraphy",
        ))
        .unwrap();
        assert_eq!(r1["ok"], json!(true));
        let inked_early = w_early
            .take_last_delta_rgba()
            .chunks_exact(4)
            .filter(|p| p[3] > 30)
            .count();

        let mut w_full = WasmInkWorld::new(4701, 128, 128);
        let r2: Value =
            serde_json::from_str(&w_full.apply_stroke_progressive_json(stroke, 1.0, "calligraphy"))
                .unwrap();
        assert_eq!(r2["ok"], json!(true));
        let inked_full = w_full
            .take_last_delta_rgba()
            .chunks_exact(4)
            .filter(|p| p[3] > 30)
            .count();

        assert!(
            inked_early > 80 && inked_full > inked_early * 2,
            "WASM 逐笔生长回放应单调推进：early={inked_early}, full={inked_full}"
        );
    }
}
