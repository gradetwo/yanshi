//! 浏览器端同源国画水墨与书法物理引擎绑定（V4.6）。
//!
//! 直接复用纯 Rust + `libm` 确定性 `yanshi-ink-physics` 内核（`default-features = false`，零线程依赖），
//! 确保浏览器本地落笔与服务端渲染在每一像素上完全同源。

use serde_json::{json, Value};
use wasm_bindgen::prelude::*;
use yanshi_ink_physics::bristle3d::{
    analyze_stroke_telemetry, CornerStyle, CunCaConfig, CunCaLateralFade, CunCaStyle, EntryStyle,
    ExitStyle, InkLoadDirection, StrokeCurve, StrokeSamplePoint,
};
use yanshi_ink_physics::reservoir::BrushReservoirState;
use yanshi_ink_physics::rhythm::CalligraphyPreset;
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
        let callig_preset = v
            .get("calligraphy")
            .and_then(Value::as_str)
            .map(CalligraphyPreset::for_style);
        let brush_name = v
            .get("brush")
            .and_then(Value::as_str)
            .or_else(|| callig_preset.as_ref().map(|p| p.brush_name.as_str()))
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
                    tilt_x: obj.get("tilt_x").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    tilt_y: obj.get("tilt_y").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    width: obj.get("width").and_then(Value::as_f64).map(|w| w as f32),
                    dwell: obj.get("dwell").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    time_ms: obj.get("time_ms").and_then(Value::as_f64).map(|x| x as f32),
                    dwell_ms: obj
                        .get("dwell_ms")
                        .and_then(Value::as_f64)
                        .map(|x| x as f32),
                    z: obj.get("z").and_then(Value::as_f64).map(|x| x as f32),
                    roll_deg: obj
                        .get("roll_deg")
                        .or_else(|| obj.get("roll"))
                        .and_then(Value::as_f64)
                        .map(|x| x as f32),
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
                .or_else(|| callig_preset.as_ref().map(|p| p.paper_type.as_str()))
                .unwrap_or("xuan_raw"),
        );
        let ink_glue = InkGlueKind::parse(
            v.get("ink_glue")
                .or_else(|| v.get("ink_type"))
                .and_then(Value::as_str)
                .or_else(|| callig_preset.as_ref().map(|p| p.ink_glue.as_str())),
        );
        let is_preview = v.get("preview").and_then(Value::as_bool).unwrap_or(false);
        let default_evolve_steps: u64 = if is_preview { 1 } else { 2 };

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
            evolve_steps: v
                .get("evolve_steps")
                .and_then(Value::as_u64)
                .unwrap_or(default_evolve_steps) as usize,
            entry_style: EntryStyle::parse(
                v.get("entry_style")
                    .and_then(Value::as_str)
                    .or_else(|| callig_preset.as_ref().map(|p| p.entry_style.as_str())),
            ),
            exit_style: ExitStyle::parse(
                v.get("exit_style")
                    .and_then(Value::as_str)
                    .or_else(|| callig_preset.as_ref().map(|p| p.exit_style.as_str())),
            ),
            corner_style: CornerStyle::parse(
                v.get("corner_style")
                    .and_then(Value::as_str)
                    .or_else(|| callig_preset.as_ref().map(|p| p.corner_style.as_str())),
            ),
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
                .map(|x| x as f32)
                .or_else(|| callig_preset.as_ref().map(|p| p.speed_dynamics))
                .unwrap_or(0.0),
            root_color,
            ink_glue,
            ink_load_direction: InkLoadDirection::parse(
                v.get("ink_load_direction").and_then(Value::as_str),
            ),
            advection_mode: AdvectionMode::parse(
                v.get("advection_mode")
                    .or_else(|| v.get("po_mo"))
                    .and_then(Value::as_str),
            ),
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
                .map(|x| x as f32)
                .or_else(|| callig_preset.as_ref().map(|p| p.centrifugal_splay))
                .unwrap_or(0.0),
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
            cun_ca: v
                .get("cun_ca")
                .map(|cc| {
                    if let Some(st) = cc.as_str() {
                        CunCaConfig::from_style(CunCaStyle::parse(Some(st)))
                    } else if let Some(obj) = cc.as_object() {
                        let style = CunCaStyle::parse(obj.get("style").and_then(Value::as_str));
                        let mut p = CunCaConfig::from_style(style);
                        if let Some(r) = obj.get("roughness").and_then(Value::as_f64) {
                            p.roughness = (r as f32).clamp(0.0, 1.0);
                        }
                        if let Some(sk) = obj.get("paper_skip").and_then(Value::as_f64) {
                            p.paper_skip = (sk as f32).clamp(0.0, 1.0);
                        }
                        if let Some(wj) = obj.get("width_jitter").and_then(Value::as_f64) {
                            p.width_jitter = (wj as f32).clamp(0.0, 1.0);
                        }
                        if let Some(lf) = obj.get("lateral_fade").and_then(Value::as_str) {
                            p.lateral_fade = CunCaLateralFade::parse(Some(lf));
                        }
                        if let Some(lfs) = obj.get("lateral_fade_strength").and_then(Value::as_f64)
                        {
                            p.lateral_fade_strength = (lfs as f32).clamp(0.0, 1.0);
                        }
                        p
                    } else {
                        CunCaConfig::default()
                    }
                })
                .unwrap_or_default(),
            aged_warmth: v
                .get("aged_warmth")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 1.0) as f32,
            edge_mode: yanshi_ink_physics::bristle3d::EdgeMode::parse(
                v.get("edge_mode")
                    .and_then(Value::as_str)
                    .or_else(|| callig_preset.as_ref().map(|p| p.edge_mode.as_str())),
            ),
            stroke_carryover: v
                .get("stroke_carryover")
                .and_then(Value::as_bool)
                .or_else(|| callig_preset.as_ref().map(|p| p.stroke_carryover))
                .unwrap_or(false),
            micro_reverse_hook: v
                .get("micro_reverse_hook")
                .and_then(Value::as_bool)
                .or_else(|| callig_preset.as_ref().map(|p| p.micro_reverse_hook))
                .unwrap_or(false),
            qiansi_connect: v
                .get("qiansi_connect")
                .and_then(Value::as_bool)
                .or_else(|| callig_preset.as_ref().map(|p| p.qiansi_connect))
                .unwrap_or(false),
            pressure_curve: v
                .get("pressure_curve")
                .and_then(|c| serde_json::from_value(c.clone()).ok())
                .or_else(|| {
                    callig_preset.as_ref().map(|p| {
                        yanshi_ink_physics::bristle3d::StrokeCurve::Named(p.pressure_curve.clone())
                    })
                }),
            speed_curve: v
                .get("speed_curve")
                .and_then(|c| serde_json::from_value(c.clone()).ok())
                .or_else(|| {
                    callig_preset.as_ref().map(|p| {
                        yanshi_ink_physics::bristle3d::StrokeCurve::Named(p.speed_curve.clone())
                    })
                }),
            ..Default::default()
        };
        if let Some(max_tiles) = v.get("max_active_fluid_tiles").and_then(Value::as_u64) {
            self.world.max_active_fluid_tiles = (max_tiles as usize).clamp(16, 4096);
        }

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

    /// V6.4 查询单个传统书法名家/书体预设（返回笔毫、纸性、墨胶、锋势、力度与速度曲线配方 JSON）。
    pub fn calligraphy_preset_json(&self, style: &str) -> String {
        let preset = CalligraphyPreset::for_style(style);
        json!({ "ok": true, "preset": preset }).to_string()
    }

    /// V6.4 列出全部 9 套内置传统书法预设配方（供浏览器 PWA 书体选择器与实时预览直连）。
    pub fn list_calligraphy_presets_json(&self) -> String {
        const STYLES: [&str; 9] = [
            "erwang",
            "yanti",
            "outi",
            "shoujin",
            "kuangcao",
            "wangduo",
            "lishu",
            "zhuanshu",
            "zheng_banqiao",
        ];
        let presets: Vec<CalligraphyPreset> = STYLES
            .iter()
            .map(|st| CalligraphyPreset::for_style(st))
            .collect();
        json!({ "ok": true, "presets": presets }).to_string()
    }

    /// V6.4 无损恢复浏览器端指定笔槽的完整蓄墨器状态（含跨笔锋势 `carryover` 与行笔里程），用于撤销/重做同源冷重放。
    pub fn restore_reservoir_json(&mut self, brush_slot: &str, state_json: &str) -> String {
        match serde_json::from_str::<BrushReservoirState>(state_json) {
            Ok(state) => {
                let rem = state.remaining_json();
                self.world.restore_reservoir(brush_slot, state);
                json!({
                    "ok": true,
                    "brush_slot": brush_slot,
                    "reservoir_remaining": rem,
                })
                .to_string()
            }
            Err(e) => {
                json!({ "ok": false, "error": format!("invalid reservoir state: {e}") }).to_string()
            }
        }
    }

    /// V6.5 零光栅化评估 6-DoF 运笔物理遥测（返回毫性参数、提按动态范围、行笔速度、捻管跨度、驻笔时长与飞白预估，供 PWA 实时 HUD 显示）。
    pub fn evaluate_stroke_telemetry_json(&self, request_json: &str) -> String {
        let v: Value = match serde_json::from_str(request_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let callig_preset = v
            .get("calligraphy")
            .and_then(Value::as_str)
            .map(CalligraphyPreset::for_style);
        let brush_name = v
            .get("brush")
            .and_then(Value::as_str)
            .or_else(|| callig_preset.as_ref().map(|p| p.brush_name.as_str()))
            .unwrap_or("maobi-shufa");
        let size_px = v.get("size").and_then(Value::as_f64).unwrap_or(18.0) as f32;
        let Some(pts_val) = v.get("points").and_then(Value::as_array) else {
            return json!({ "ok": false, "error": "points array is required" }).to_string();
        };
        let mut points = Vec::with_capacity(pts_val.len());
        for pt in pts_val {
            if let Some(arr) = pt.as_array() {
                if arr.len() >= 2 {
                    points.push(StrokeSamplePoint {
                        x: arr[0].as_f64().unwrap_or(0.0) as f32,
                        y: arr[1].as_f64().unwrap_or(0.0) as f32,
                        pressure: arr.get(2).and_then(Value::as_f64).unwrap_or(0.75) as f32,
                        ..Default::default()
                    });
                }
            } else if let Some(obj) = pt.as_object() {
                points.push(StrokeSamplePoint {
                    x: obj.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    y: obj.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    pressure: obj.get("pressure").and_then(Value::as_f64).unwrap_or(0.75) as f32,
                    time_ms: obj.get("time_ms").and_then(Value::as_f64).map(|x| x as f32),
                    dwell_ms: obj
                        .get("dwell_ms")
                        .and_then(Value::as_f64)
                        .map(|x| x as f32),
                    z: obj.get("z").and_then(Value::as_f64).map(|x| x as f32),
                    roll_deg: obj
                        .get("roll_deg")
                        .or_else(|| obj.get("roll"))
                        .and_then(Value::as_f64)
                        .map(|x| x as f32),
                    ..Default::default()
                });
            }
        }
        let pressure_curve: Option<StrokeCurve> = v
            .get("pressure_curve")
            .and_then(|c| serde_json::from_value(c.clone()).ok())
            .or_else(|| {
                callig_preset
                    .as_ref()
                    .map(|p| StrokeCurve::Named(p.pressure_curve.clone()))
            });
        let speed_curve: Option<StrokeCurve> = v
            .get("speed_curve")
            .and_then(|c| serde_json::from_value(c.clone()).ok())
            .or_else(|| {
                callig_preset
                    .as_ref()
                    .map(|p| StrokeCurve::Named(p.speed_curve.clone()))
            });
        let telemetry = analyze_stroke_telemetry(
            &points,
            brush_name,
            size_px,
            pressure_curve.as_ref(),
            speed_curve.as_ref(),
        );
        json!({ "ok": true, "telemetry": telemetry }).to_string()
    }

    /// V7.0 全量 9,574 汉字 3D 骨架与名家风格轨迹规划（返回 6-DoF 运动轨迹、读帖特征清单与可选临摹比对）。
    pub fn plan_calligraphy_strokes_json(&self, request_json: &str) -> String {
        use yanshi_ink_physics::hanzi_skeleton::{
            compare_stroke_plan, hanzi_db_count, list_master_style_dnas,
            parse_attempted_strokes_flexible, plan_calligraphy_strokes, MaterialRigOverride,
            PlanCalligraphyStrokesRequest,
        };

        let v: Value = match serde_json::from_str(request_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let list_masters = v
            .get("list_masters")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text = v
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if text.trim().is_empty() && list_masters {
            return json!({
                "ok": true,
                "hanzi_db_count": hanzi_db_count(),
                "masters": list_master_style_dnas(),
            })
            .to_string();
        }
        if text.trim().is_empty() {
            return json!({ "ok": false, "error": "text is required" }).to_string();
        }
        let material_override: Option<MaterialRigOverride> = if let Some(mo) =
            v.get("material_override").filter(|x| !x.is_null())
        {
            match serde_json::from_value::<MaterialRigOverride>(mo.clone()) {
                Ok(ov) => match ov.validate() {
                    Ok(()) => Some(ov),
                    Err(e) => return json!({ "ok": false, "error": e }).to_string(),
                },
                Err(e) => {
                    return json!({ "ok": false, "error": format!("invalid material_override: {e}") })
                        .to_string()
                }
            }
        } else {
            None
        };
        let req = PlanCalligraphyStrokesRequest {
            text,
            script: v
                .get("script")
                .and_then(Value::as_str)
                .unwrap_or("kaishu")
                .to_string(),
            master: v
                .get("master")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            practice_mode: v
                .get("practice_mode")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            material_override,
            canvas_w: v.get("canvas_w").and_then(Value::as_f64).unwrap_or(1024.0) as f32,
            canvas_h: v.get("canvas_h").and_then(Value::as_f64).unwrap_or(1024.0) as f32,
            layout_mode: v
                .get("layout_mode")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            format: v
                .get("format")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            char_size_px: v
                .get("char_size_px")
                .and_then(Value::as_f64)
                .map(|x| x as f32),
            origin_x: v.get("origin_x").and_then(Value::as_f64).map(|x| x as f32),
            origin_y: v.get("origin_y").and_then(Value::as_f64).map(|x| x as f32),
            include_airborne: v
                .get("include_airborne")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            sample_step_px: v
                .get("sample_step_px")
                .and_then(Value::as_f64)
                .map(|x| x as f32),
            seed: v.get("seed").and_then(Value::as_u64).unwrap_or(7000),
            colophon_text: v
                .get("colophon_text")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            colophon_script: v
                .get("colophon_script")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(ToOwned::to_owned),
            enable_inter_char_qiansi: v.get("enable_inter_char_qiansi").and_then(Value::as_bool),
            blend_masters: v.get("blend_masters").and_then(Value::as_array).map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        if let Some(pair) = item.as_array() {
                            Some((
                                pair.first()?.as_str()?.to_string(),
                                pair.get(1)?.as_f64()? as f32,
                            ))
                        } else {
                            let obj = item.as_object()?;
                            Some((
                                obj.get("master")
                                    .or_else(|| obj.get("id"))?
                                    .as_str()?
                                    .to_string(),
                                obj.get("weight")?.as_f64()? as f32,
                            ))
                        }
                    })
                    .collect()
            }),
            dna_override: v
                .get("dna_override")
                .filter(|x| x.is_object())
                .and_then(|x| serde_json::from_value(x.clone()).ok()),
            column_spacing_px: v
                .get("column_spacing_px")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            row_spacing_px: v
                .get("row_spacing_px")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            target_box: v
                .get("target_box")
                .and_then(Value::as_array)
                .filter(|a| a.len() >= 4)
                .and_then(|a| {
                    Some([
                        a[0].as_f64()? as f32,
                        a[1].as_f64()? as f32,
                        a[2].as_f64()? as f32,
                        a[3].as_f64()? as f32,
                    ])
                }),
            enable_intra_char_qiansi: v.get("enable_intra_char_qiansi").and_then(Value::as_bool),
            dip_every_n_chars: v
                .get("dip_every_n_chars")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            script_variant: v
                .get("script_variant")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            harvested_radicals: v
                .get("harvested_radicals")
                .cloned()
                .and_then(|val| serde_json::from_value(val).ok())
                .unwrap_or_default(),
            taming: v
                .get("taming")
                .and_then(Value::as_f64)
                .map(|x| (x as f32).clamp(0.0, 1.0)),
            rhythm: v
                .get("rhythm")
                .and_then(Value::as_f64)
                .map(|x| (x as f32).clamp(0.0, 1.0)),
        };
        let plan = plan_calligraphy_strokes(&req);
        let mut out = json!({
            "ok": true,
            "hanzi_db_count": hanzi_db_count(),
            "plan": plan,
        });
        if let Some(cmp_arr) = v.get("compare_strokes").and_then(Value::as_array) {
            if let Some(first_char) = plan.characters.first() {
                match parse_attempted_strokes_flexible(cmp_arr) {
                    Ok(attempted) => {
                        out["comparison"] =
                            json!(compare_stroke_plan(first_char, &attempted, &plan.master));
                    }
                    Err(e) => return json!({ "ok": false, "error": e }).to_string(),
                }
            }
        }
        if list_masters {
            out["masters"] = json!(list_master_style_dnas());
        }
        out.to_string()
    }

    /// V7.0 查询内置名家风格 DNA 画像（传 `script="all"` 返回全部内置名家列表）。
    pub fn master_style_dna_json(&self, script: &str, master: Option<String>) -> String {
        use yanshi_ink_physics::hanzi_skeleton::{
            hanzi_db_count, list_master_style_dnas, resolve_master_style_dna,
        };

        if script.eq_ignore_ascii_case("all") {
            return json!({
                "ok": true,
                "hanzi_db_count": hanzi_db_count(),
                "masters": list_master_style_dnas(),
            })
            .to_string();
        }
        let dna = resolve_master_style_dna(script, master.as_deref());
        json!({
            "ok": true,
            "hanzi_db_count": hanzi_db_count(),
            "master_dna": dna,
        })
        .to_string()
    }

    /// V7.0 临摹四维对比诊断：输入参考字与临摹轨迹数组，返回起收/转折/重心/横斜四维得分与修正建议。
    pub fn compare_stroke_plan_json(&self, request_json: &str) -> String {
        use yanshi_ink_physics::hanzi_skeleton::{
            compare_stroke_plan, PlannedHanziChar, PlannedStrokePoint,
        };

        let v: Value = match serde_json::from_str(request_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let Some(ref_val) = v.get("reference") else {
            return json!({ "ok": false, "error": "reference is required" }).to_string();
        };
        let reference: PlannedHanziChar = match serde_json::from_value(ref_val.clone()) {
            Ok(r) => r,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid reference: {e}") })
                    .to_string()
            }
        };
        let attempted: Vec<Vec<PlannedStrokePoint>> =
            match v.get("attempted_strokes").and_then(Value::as_array) {
                Some(arr) => {
                    match yanshi_ink_physics::hanzi_skeleton::parse_attempted_strokes_flexible(arr)
                    {
                        Ok(a) => a,
                        Err(e) => return json!({ "ok": false, "error": e }).to_string(),
                    }
                }
                None => Vec::new(),
            };
        let master = v.get("master").and_then(Value::as_str).unwrap_or("kaishu");
        let report = compare_stroke_plan(&reference, &attempted, master);
        json!({
            "ok": true,
            "comparison": report,
        })
        .to_string()
    }

    /// V7.1 渲染 3D 书写骨架、压力热力线与空中移位虚线预览叠加层（RGBA8 字节数组，供 PWA 画布实时显示）。
    pub fn render_skeleton_preview_rgba(
        &self,
        plan_json: &str,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        use yanshi_ink_physics::hanzi_skeleton::CalligraphyStrokePlan;
        use yanshi_ink_physics::script_topology::render_skeleton_preview_rgba;

        let Ok(plan) = serde_json::from_str::<CalligraphyStrokePlan>(plan_json) else {
            return vec![0u8; (width.max(1) as usize) * (height.max(1) as usize) * 4];
        };
        render_skeleton_preview_rgba(&plan, width, height)
    }

    /// V7.2 多名家风格 DNA 加权融合（输入 `{weights: [["erwang", 0.7], ["yanti", 0.3]], custom_id?}` 返回融合后的 `MasterStyleDNA` JSON）。
    pub fn blend_master_dna_json(&self, request_json: &str) -> String {
        use yanshi_ink_physics::hanzi_skeleton::blend_master_dna;

        let v: Value = match serde_json::from_str(request_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let mut owned: Vec<(String, f32)> = Vec::new();
        if let Some(arr) = v.get("weights").and_then(Value::as_array) {
            for item in arr {
                if let Some(pair) = item.as_array() {
                    if let (Some(n), Some(w)) = (
                        pair.first().and_then(Value::as_str),
                        pair.get(1).and_then(Value::as_f64),
                    ) {
                        owned.push((n.to_string(), w as f32));
                    }
                } else if let Some(obj) = item.as_object() {
                    if let (Some(n), Some(w)) = (
                        obj.get("master")
                            .or_else(|| obj.get("id"))
                            .and_then(Value::as_str),
                        obj.get("weight").and_then(Value::as_f64),
                    ) {
                        owned.push((n.to_string(), w as f32));
                    }
                }
            }
        }
        let pairs: Vec<(&str, f32)> = owned.iter().map(|(s, w)| (s.as_str(), *w)).collect();
        let custom_id = v.get("custom_id").and_then(Value::as_str);
        let dna = blend_master_dna(&pairs, custom_id);
        json!({ "ok": true, "master_dna": dna }).to_string()
    }

    /// V7.2 反向风格 DNA 抽取（从若干字轨迹样本 `{samples: [{char, strokes}], display_name?}` 提取可复用 `MasterStyleDNA` JSON）。
    pub fn extract_master_dna_json(&self, request_json: &str) -> String {
        use yanshi_ink_physics::hanzi_skeleton::{extract_master_dna, PlannedStrokePoint};

        let v: Value = match serde_json::from_str(request_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let samples: Vec<(String, Vec<Vec<PlannedStrokePoint>>)> = v
            .get("samples")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let ch = item
                            .get("char")
                            .and_then(Value::as_str)
                            .unwrap_or("永")
                            .to_string();
                        let strokes: Vec<Vec<PlannedStrokePoint>> = item
                            .get("strokes")
                            .and_then(Value::as_array)?
                            .iter()
                            .filter_map(|st| {
                                serde_json::from_value::<Vec<PlannedStrokePoint>>(st.clone()).ok()
                            })
                            .collect();
                        if strokes.is_empty() {
                            None
                        } else {
                            Some((ch, strokes))
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let display_name = v
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or("自定义抽取风格");
        let dna = extract_master_dna(&samples, display_name);
        json!({ "ok": true, "master_dna": dna }).to_string()
    }

    /// V7.2 将临摹诊断返回的 `SuggestedDnaDelta` 自动修补到基础 `MasterStyleDNA`（输入 `{base_dna, delta}`）。
    pub fn apply_dna_delta_json(&self, request_json: &str) -> String {
        use yanshi_ink_physics::hanzi_skeleton::{
            apply_dna_delta, MasterStyleDNA, SuggestedDnaDelta,
        };

        let v: Value = match serde_json::from_str(request_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let Ok(base) = serde_json::from_value::<MasterStyleDNA>(
            v.get("base_dna").cloned().unwrap_or(Value::Null),
        ) else {
            return json!({ "ok": false, "error": "invalid base_dna" }).to_string();
        };
        let Ok(delta) = serde_json::from_value::<SuggestedDnaDelta>(
            v.get("delta").cloned().unwrap_or(Value::Null),
        ) else {
            return json!({ "ok": false, "error": "invalid delta" }).to_string();
        };
        let patched = apply_dna_delta(&base, &delta);
        json!({ "ok": true, "master_dna": patched }).to_string()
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
            flow_axis_deg: v
                .get("flow_axis_deg")
                .and_then(Value::as_f64)
                .map(|x| x as f32),
            aged_warmth: v
                .get("aged_warmth")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 1.0) as f32,
            ..Default::default()
        };
        if let Some(max_tiles) = v.get("max_active_fluid_tiles").and_then(Value::as_u64) {
            self.world.max_active_fluid_tiles = (max_tiles as usize).clamp(16, 4096);
        }
        let (out, delta) = self.world.apply_wash_patch_with_delta(&req);
        let metrics = yanshi_ink_physics::compute_delta_metrics_patch(
            &delta,
            &polygon,
            &holes_slices,
            out.wet_merge_clamped_ratio,
        );
        self.last_delta_rgba = delta;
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

    /// V5.0 P2-1：WASM 端泼墨大块面沿 `flow_axis_deg` 主轴的渐进生长回放（`progress ∈ (0, 1]`）。
    pub fn apply_wash_patch_progressive_json(&mut self, req_json: &str, progress: f32) -> String {
        let mut v: Value = match serde_json::from_str(req_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let p = progress.clamp(0.05, 1.0);
        if p >= 0.999 {
            return self.apply_wash_patch_json(req_json);
        }
        let Some(poly_arr) = v.get("polygon").and_then(Value::as_array) else {
            return json!({ "ok": false, "error": "polygon requires >= 3 points" }).to_string();
        };
        let pts: Vec<[f32; 2]> = poly_arr
            .iter()
            .filter_map(|it| {
                let a = it.as_array()?;
                if a.len() >= 2 {
                    Some([a[0].as_f64()? as f32, a[1].as_f64()? as f32])
                } else {
                    None
                }
            })
            .collect();
        if pts.len() < 3 {
            return json!({ "ok": false, "error": "polygon requires >= 3 points" }).to_string();
        }
        let axis_deg = v
            .get("flow_axis_deg")
            .and_then(Value::as_f64)
            .map(|d| d as f32)
            .unwrap_or(0.0);
        let rad = axis_deg.to_radians();
        let (ax, ay) = (libm::cosf(rad), libm::sinf(rad));
        let mut min_t = f32::INFINITY;
        let mut max_t = f32::NEG_INFINITY;
        for &[x, y] in &pts {
            let t = x * ax + y * ay;
            if t < min_t {
                min_t = t;
            }
            if t > max_t {
                max_t = t;
            }
        }
        let cut_t = min_t + (max_t - min_t) * p;
        let clipped = clip_polygon_halfplane(&pts, ax, ay, cut_t);
        if clipped.len() < 3 {
            self.last_delta_rgba.clear();
            return json!({ "ok": true, "dirty": { "x": 0, "y": 0, "w": 0, "h": 0 }, "ink_coverage_px": 0 }).to_string();
        }
        v["polygon"] = Value::Array(clipped.into_iter().map(|[x, y]| json!([x, y])).collect());
        self.apply_wash_patch_json(&v.to_string())
    }

    /// V5.0 P2-1：WASM 端只读书法章法布局规划器（与服务端 `layout_calligraphy_sheet` 逐字节同源）。
    pub fn layout_calligraphy_sheet_json(&self, req_json: &str) -> String {
        let v: Value = match serde_json::from_str(req_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let columns_text: Vec<String> = v
            .get("columns_text")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if columns_text.is_empty() {
            return json!({ "ok": false, "error": "columns_text must be a non-empty array" })
                .to_string();
        }
        let req = yanshi_ink_physics::rhythm::CalligraphySheetRequest {
            canvas_w: v.get("canvas_w").and_then(Value::as_f64).unwrap_or(1200.0) as f32,
            canvas_h: v.get("canvas_h").and_then(Value::as_f64).unwrap_or(1600.0) as f32,
            columns_text,
            style: v
                .get("style")
                .and_then(Value::as_str)
                .unwrap_or("erwang")
                .to_string(),
            margin: v.get("margin").and_then(Value::as_f64).map(|m| m as f32),
            seed: v.get("seed").and_then(Value::as_u64).unwrap_or(5000),
            format: v
                .get("format")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            colophon_text: v
                .get("colophon_text")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            enable_grouping: v
                .get("enable_grouping")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        let layout = yanshi_ink_physics::rhythm::layout_calligraphy_sheet(&req);
        let mut out = json!({
            "ok": true,
            "layout": layout,
        });
        if v.get("include_timelapse")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let dur_ms = v
                .get("timelapse_duration_ms")
                .and_then(Value::as_u64)
                .unwrap_or(12_000)
                .clamp(1_000, 300_000) as u32;
            let schedule =
                yanshi_ink_physics::rhythm::build_calligraphy_timelapse_schedule(&layout, dur_ms);
            out["timelapse_schedule"] = json!(schedule);
        }
        out.to_string()
    }

    /// V6.0：渲染古法朱丝栏 / 乌丝栏 / 折扇界格为透明底 RGBA 像素字节流。
    pub fn render_calligraphy_grid_rgba(&self, req_json: &str) -> Vec<u8> {
        let v: Value = match serde_json::from_str(req_json) {
            Ok(val) => val,
            Err(_) => return Vec::new(),
        };
        let cw = v
            .get("canvas_w")
            .and_then(Value::as_u64)
            .unwrap_or(512)
            .clamp(64, 4096) as u32;
        let ch = v
            .get("canvas_h")
            .and_then(Value::as_u64)
            .unwrap_or(512)
            .clamp(64, 4096) as u32;
        let grid_style = yanshi_ink_physics::rhythm::CalligraphyGridStyle::parse(
            v.get("grid_style").and_then(Value::as_str),
        )
        .unwrap_or(yanshi_ink_physics::rhythm::CalligraphyGridStyle::ZhuSiLan);
        let line_alpha = v.get("line_alpha").and_then(Value::as_f64).unwrap_or(0.75) as f32;
        let columns_text: Vec<String> = v
            .get("columns_text")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_else(|| vec!["永和九年".into(), "岁在癸丑".into()]);
        let layout = yanshi_ink_physics::rhythm::layout_calligraphy_sheet(
            &yanshi_ink_physics::rhythm::CalligraphySheetRequest {
                canvas_w: cw as f32,
                canvas_h: ch as f32,
                columns_text,
                style: v
                    .get("style")
                    .and_then(Value::as_str)
                    .unwrap_or("erwang")
                    .to_string(),
                margin: v.get("margin").and_then(Value::as_f64).map(|m| m as f32),
                seed: v.get("seed").and_then(Value::as_u64).unwrap_or(5000),
                format: v
                    .get("format")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                colophon_text: v
                    .get("colophon_text")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                enable_grouping: v
                    .get("enable_grouping")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
        );
        yanshi_ink_physics::rhythm::render_calligraphy_grid_rgba(
            cw, ch, &layout, grid_style, line_alpha,
        )
    }

    /// 推进所有图层干燥收水（`steps` 为演进步数，0 时直接彻底收干）。
    /// V5.6：查询指定图层的轻量化物理引擎遥测统计（JSON）。
    pub fn query_layer_stats_json(&self, layer_id: &str) -> String {
        let stats = self.world.query_layer_stats(layer_id);
        serde_json::to_string(&stats).unwrap_or_else(|_| "{}".to_string())
    }

    /// 推进所有图层干燥。
    pub fn dry_all_layers(&mut self, steps: u32) {
        self.world.dry_all_layers(steps as usize);
    }

    /// 设置物理画布宽度（毫米），驱动 `spectral_engine` 全管线 DPI 分辨率无关标定。
    pub fn set_canvas_width_mm(&mut self, width_mm: f32) {
        self.world.set_canvas_width_mm(width_mm);
    }

    /// 一笔蘸三色初始化（JSON：`{ "brush_slot", "belly_radius_mm", "water", "base": [name, conc], "waist": [name, conc, bias], "tip": [name, conc] }`）。
    pub fn dip_spectral_three_tone_json(&mut self, dip_json: &str) -> String {
        let v: Value = match serde_json::from_str(dip_json) {
            Ok(val) => val,
            Err(e) => {
                return json!({ "ok": false, "error": format!("invalid json: {e}") }).to_string()
            }
        };
        let slot = v
            .get("brush_slot")
            .and_then(Value::as_str)
            .unwrap_or("primary");
        let belly_mm = v
            .get("belly_radius_mm")
            .and_then(Value::as_f64)
            .unwrap_or(3.5) as f32;
        let water = v.get("water").and_then(Value::as_f64).unwrap_or(0.75) as f32;
        let base = v
            .get("base")
            .and_then(Value::as_array)
            .and_then(|a| Some((a.first()?.as_str()?, a.get(1)?.as_f64()? as f32)));
        let waist = v.get("waist").and_then(Value::as_array).and_then(|a| {
            Some((
                a.first()?.as_str()?,
                a.get(1)?.as_f64()? as f32,
                a.get(2).and_then(Value::as_f64).unwrap_or(0.0) as f32,
            ))
        });
        let tip = v
            .get("tip")
            .and_then(Value::as_array)
            .and_then(|a| Some((a.first()?.as_str()?, a.get(1)?.as_f64()? as f32)));
        self.world
            .dip_spectral_three_tone(slot, belly_mm, water, base, waist, tip);
        json!({ "ok": true, "brush_slot": slot }).to_string()
    }

    /// 查询光谱引擎当前 GPU/CPU 计算后端状态（含自动回退原因与最近一次执行后端）。
    pub fn spectral_compute_status_json(&self) -> String {
        let status = self.world.spectral_compute_status();
        let pref = match self.world.spectral_backend_preference {
            yanshi_ink_physics::spectral_engine::ComputeBackendPreference::Auto => "auto",
            yanshi_ink_physics::spectral_engine::ComputeBackendPreference::ForceCpu => "cpu",
            yanshi_ink_physics::spectral_engine::ComputeBackendPreference::ForceGpu {
                allow_software: false,
            } => "gpu",
            yanshi_ink_physics::spectral_engine::ComputeBackendPreference::ForceGpu {
                allow_software: true,
            } => "gpu_software",
        };
        let last_backend = match status.last_backend {
            yanshi_ink_physics::spectral_engine::ActiveComputeBackend::Cpu => "cpu",
            yanshi_ink_physics::spectral_engine::ActiveComputeBackend::GpuHardware => {
                "gpu_hardware"
            }
            yanshi_ink_physics::spectral_engine::ActiveComputeBackend::GpuSoftware => {
                "gpu_software"
            }
        };
        json!({
            "ok": true,
            "preference": pref,
            "compiled_with_gpu": status.compiled_with_gpu,
            "gpu_available": status.gpu_available,
            "is_hardware_accelerated": status.is_hardware_accelerated,
            "adapter_note": status.adapter_note,
            "last_backend": last_backend,
        })
        .to_string()
    }

    /// 设置光谱引擎计算后端偏好：`auto` / `cpu` / `gpu` / `gpu_software`（或 JSON 对象）。
    pub fn set_spectral_backend_preference_json(&mut self, request_json: &str) -> String {
        use yanshi_ink_physics::spectral_engine::ComputeBackendPreference;
        let trimmed = request_json.trim();
        let pref = if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            let mode = v
                .get("preference")
                .or_else(|| v.get("mode"))
                .and_then(Value::as_str)
                .or_else(|| v.as_str())
                .unwrap_or("auto");
            let allow_sw = v
                .get("allow_software")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match mode.to_ascii_lowercase().as_str() {
                "cpu" | "force_cpu" => ComputeBackendPreference::ForceCpu,
                "gpu_software" | "force_gpu_software" => ComputeBackendPreference::ForceGpu {
                    allow_software: true,
                },
                "gpu" | "force_gpu" => ComputeBackendPreference::ForceGpu {
                    allow_software: allow_sw,
                },
                _ => ComputeBackendPreference::Auto,
            }
        } else {
            match trimmed.to_ascii_lowercase().as_str() {
                "cpu" | "force_cpu" => ComputeBackendPreference::ForceCpu,
                "gpu_software" | "force_gpu_software" => ComputeBackendPreference::ForceGpu {
                    allow_software: true,
                },
                "gpu" | "force_gpu" => ComputeBackendPreference::ForceGpu {
                    allow_software: false,
                },
                _ => ComputeBackendPreference::Auto,
            }
        };
        self.world.set_spectral_backend_preference(pref);
        self.spectral_compute_status_json()
    }

    /// 使用第一性原理 `spectral_engine`（8 波段 K-M + 4 槽 PME + 9×6 XPBD + 2D 蓄墨池）执行一笔提交，
    /// 随后调用 `take_last_delta_rgba()` 获取无色偏 sRGB RGBA8 脏矩形缓冲。
    pub fn apply_stroke_spectral_json(&mut self, request_json: &str) -> String {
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
            .unwrap_or("maobi-jianhao");
        let brush_slot = v
            .get("brush_slot")
            .and_then(Value::as_str)
            .unwrap_or("primary");
        let size_px = v.get("size").and_then(Value::as_f64).unwrap_or(18.0) as f32;
        let pigment_type = v
            .get("pigment_type")
            .and_then(Value::as_str)
            .unwrap_or("pine_soot");
        let paper_kind = XuanPaperKind::parse(
            v.get("paper_type")
                .and_then(Value::as_str)
                .unwrap_or("xuan_raw"),
        );
        let use_reservoir = v
            .get("use_reservoir")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let evolve_steps = v.get("evolve_steps").and_then(Value::as_u64).unwrap_or(6) as usize;
        let fallback_water = v.get("water").and_then(Value::as_f64).unwrap_or(0.72) as f32;
        let fallback_tip_ink = v.get("tip_ink").and_then(Value::as_f64).unwrap_or(0.9) as f32;
        let fallback_belly_ink = v.get("belly_ink").and_then(Value::as_f64).unwrap_or(0.5) as f32;
        let entry_style = yanshi_ink_physics::bristle3d::EntryStyle::parse(
            v.get("entry_style").and_then(Value::as_str),
        );
        let exit_style = yanshi_ink_physics::bristle3d::ExitStyle::parse(
            v.get("exit_style").and_then(Value::as_str),
        );
        let splay_boost = v
            .get("splay_boost")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 1.0) as f32;
        if let Some(cw_mm) = v.get("canvas_width_mm").and_then(Value::as_f64) {
            if cw_mm > 1.0 {
                self.world.set_canvas_width_mm(cw_mm as f32);
            }
        }
        if let Some(mode_str) = v.get("sim_mode").and_then(Value::as_str) {
            let mode = match mode_str.to_ascii_lowercase().as_str() {
                "fit" | "smooth" | "smooth_oracle" | "fit_smooth_oracle" => {
                    yanshi_ink_physics::spectral_engine::SimMode::FitSmoothOracle
                }
                _ => yanshi_ink_physics::spectral_engine::SimMode::InteractiveExact,
            };
            self.world.set_sim_mode(mode);
        }
        if let Some(dip_obj) = v.get("three_tone_dip").and_then(Value::as_object) {
            let belly_mm = dip_obj
                .get("belly_radius_mm")
                .or_else(|| dip_obj.get("belly_mm"))
                .and_then(Value::as_f64)
                .unwrap_or(3.5) as f32;
            let dip_water = dip_obj
                .get("water")
                .and_then(Value::as_f64)
                .unwrap_or(fallback_water as f64) as f32;
            let parse_pair = |key: &str| -> Option<(&str, f32)> {
                let arr = dip_obj.get(key)?.as_array()?;
                Some((arr.first()?.as_str()?, arr.get(1)?.as_f64()? as f32))
            };
            let waist = dip_obj
                .get("waist")
                .and_then(Value::as_array)
                .and_then(|a| {
                    Some((
                        a.first()?.as_str()?,
                        a.get(1)?.as_f64()? as f32,
                        a.get(2).and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    ))
                });
            self.world.dip_spectral_three_tone(
                brush_slot,
                belly_mm,
                dip_water,
                parse_pair("base"),
                waist,
                parse_pair("tip"),
            );
        }
        let use_reservoir = use_reservoir || v.get("three_tone_dip").is_some();
        let preserve_stroke_width = v
            .get("preserve_stroke_width")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let paper_bite = v
            .get("paper_bite")
            .and_then(Value::as_f64)
            .map(|b| (b as f32).clamp(0.0, 1.5));
        let water_dilutes_ink = {
            let raw = v
                .get("wet_ink")
                .and_then(Value::as_object)
                .and_then(|o| {
                    o.get("water_dilutes_ink")
                        .or_else(|| o.get("water_dilutes"))
                })
                .or_else(|| v.get("water_dilutes_ink"))
                .or_else(|| v.get("water_dilutes"));
            match raw {
                Some(Value::Bool(b)) => {
                    if *b {
                        0.72
                    } else {
                        0.0
                    }
                }
                Some(Value::Number(n)) => (n.as_f64().unwrap_or(0.72) as f32).clamp(0.0, 1.0),
                _ => 0.72,
            }
        };
        let side_ink_gradient = v
            .get("side_ink_gradient")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 1.0) as f32;
        let side_ink_min_ratio = v
            .get("side_ink_min_ratio")
            .and_then(Value::as_f64)
            .unwrap_or(0.28)
            .clamp(0.05, 0.85) as f32;
        let longitudinal_ink_gradient = v
            .get("longitudinal_ink_gradient")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0) as f32;
        let parse_rgb = |key: &str, default: [u8; 3]| -> [u8; 3] {
            v.get(key)
                .and_then(Value::as_array)
                .and_then(|a| {
                    if a.len() >= 3 {
                        Some([
                            a[0].as_u64()? as u8,
                            a[1].as_u64()? as u8,
                            a[2].as_u64()? as u8,
                        ])
                    } else {
                        None
                    }
                })
                .unwrap_or(default)
        };
        let def_req = InkStrokeRequest::default();
        let fallback_tip_rgb = parse_rgb("fallback_tip_rgb", def_req.fallback_tip_rgb);
        let fallback_belly_rgb = parse_rgb("fallback_belly_rgb", def_req.fallback_belly_rgb);

        let Some(pts_val) = v.get("points").and_then(Value::as_array) else {
            return json!({ "ok": false, "error": "points array required" }).to_string();
        };
        let mut pts = Vec::with_capacity(pts_val.len());
        for p in pts_val {
            let x = p.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let y = p.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let pressure = p.get("pressure").and_then(Value::as_f64).unwrap_or(0.6) as f32;
            let tilt_x = p.get("tilt_x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let tilt_y = p.get("tilt_y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let roll_deg = p.get("roll_deg").and_then(Value::as_f64).map(|r| r as f32);
            let time_ms = p.get("time_ms").and_then(Value::as_f64).map(|t| t as f32);
            let width = p.get("width").and_then(Value::as_f64).map(|w| w as f32);
            pts.push(StrokeSamplePoint {
                x,
                y,
                pressure,
                tilt_x,
                tilt_y,
                roll_deg,
                time_ms,
                width,
                ..StrokeSamplePoint::default()
            });
        }
        self.atom_seq += 1;
        let req = InkStrokeRequest {
            layer_id,
            atom_seq: self.atom_seq,
            brush_name,
            brush_slot,
            size_px,
            points: &pts,
            use_reservoir,
            fallback_tip_rgb,
            fallback_belly_rgb,
            fallback_tip_ink,
            fallback_belly_ink,
            fallback_water,
            pigment_type,
            paper_kind,
            evolve_steps,
            entry_style,
            exit_style,
            splay_boost,
            preserve_stroke_width,
            paper_bite,
            water_dilutes_ink,
            side_ink_gradient,
            side_ink_min_ratio,
            longitudinal_ink_gradient,
            ..InkStrokeRequest::default()
        };
        let (outcome, rgba) = self.world.apply_stroke_spectral(&req);
        self.last_delta_rgba = rgba;
        json!({
            "ok": true,
            "layer_id": layer_id,
            "dirty_rect": {
                "x0": outcome.dirty_rect.x0,
                "y0": outcome.dirty_rect.y0,
                "x1": outcome.dirty_rect.x1,
                "y1": outcome.dirty_rect.y1,
            },
            "active_fluid_tiles": outcome.active_fluid_tiles,
        })
        .to_string()
    }

    /// 推进第一性原理 `spectral_engine` 流体步进。
    pub fn step_spectral_fluid(
        &mut self,
        layer_id: &str,
        steps: u32,
        dt_s: f32,
        evaporation: bool,
    ) {
        self.world
            .step_spectral_fluid(layer_id, steps as usize, dt_s, evaporation);
    }

    /// 干透并烘焙 `spectral_engine` 湿瓦片到 68 KB `SpectralFixtureTile`。
    pub fn dry_spectral_layer(&mut self, layer_id: &str, micro_cov_scale: f32) {
        self.world.dry_spectral_layer(layer_id, micro_cov_scale);
    }
}

fn clip_polygon_halfplane(poly: &[[f32; 2]], ax: f32, ay: f32, max_t: f32) -> Vec<[f32; 2]> {
    let mut out = Vec::with_capacity(poly.len() + 2);
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let ta = a[0] * ax + a[1] * ay - max_t;
        let tb = b[0] * ax + b[1] * ay - max_t;
        let ina = ta <= 0.0;
        let inb = tb <= 0.0;
        if ina && inb {
            out.push(b);
        } else if ina && !inb {
            let denom = (ta - tb).abs().max(1e-6);
            let frac = (ta.abs() / denom).clamp(0.0, 1.0);
            out.push([a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac]);
        } else if !ina && inb {
            let denom = (tb - ta).abs().max(1e-6);
            let frac = (ta.abs() / denom).clamp(0.0, 1.0);
            out.push([a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac]);
            out.push(b);
        }
    }
    out
}

/// 异步初始化光谱引擎 WebGPU Compute 管线（仅在启用 `gpu` feature 时导出；失败时自动保持 CPU 回退）。
#[cfg(feature = "gpu")]
#[wasm_bindgen]
pub async fn init_spectral_gpu_async(allow_software: bool) -> String {
    match yanshi_ink_physics::spectral_engine::gpu_backend::init_spectral_gpu_async(allow_software)
        .await
    {
        Ok(adapter) => json!({
            "ok": true,
            "gpu_available": true,
            "adapter_note": adapter,
        })
        .to_string(),
        Err(e) => json!({
            "ok": false,
            "gpu_available": false,
            "error": e,
            "note": "WebGPU 初始化失败或已跳过软件渲染器，自动保持 CPU 管线",
        })
        .to_string(),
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

    #[test]
    fn wasm_v50_layout_sheet_and_progressive_wash_patch() {
        let mut w_early = WasmInkWorld::new(5050, 256, 256);
        let sheet_res: Value = serde_json::from_str(&w_early.layout_calligraphy_sheet_json(
            r#"{"canvas_w":1024,"canvas_h":1536,"columns_text":["山高月小水落石出","清风徐来水波不兴"],"style":"erwang","seed":5050}"#,
        ))
        .unwrap();
        assert_eq!(sheet_res["ok"], json!(true));
        let boxes = sheet_res["layout"]["chars"].as_array().unwrap();
        assert_eq!(boxes.len(), 16);

        let patch = r#"{
            "layer_id": "wash",
            "polygon": [[32, 48], [224, 48], [224, 200], [32, 200]],
            "flow_axis_deg": 0.0,
            "water": 0.72,
            "aged_warmth": 0.25,
            "max_active_fluid_tiles": 256
        }"#;
        let r_half: Value =
            serde_json::from_str(&w_early.apply_wash_patch_progressive_json(patch, 0.45)).unwrap();
        assert_eq!(r_half["ok"], json!(true));
        let cov_half = r_half["ink_coverage_px"].as_u64().unwrap_or(0);

        let mut w_full = WasmInkWorld::new(5050, 256, 256);
        let r_full: Value =
            serde_json::from_str(&w_full.apply_wash_patch_progressive_json(patch, 1.0)).unwrap();
        assert_eq!(r_full["ok"], json!(true));
        let cov_full = r_full["ink_coverage_px"].as_u64().unwrap_or(0);
        assert!(
            cov_half > 200 && cov_full > cov_half + 1000,
            "WASM 泼墨块面渐进回放应单调扩张：half={cov_half}, full={cov_full}"
        );
    }

    #[test]
    fn wasm_v6_calligraphy_6dof_grid_and_timelapse() {
        let mut w = WasmInkWorld::new(6202, 256, 256);
        let sheet_str = w.layout_calligraphy_sheet_json(
            r##"{
                "canvas_w": 256,
                "canvas_h": 256,
                "columns_text": ["山高月小", "水落石出"],
                "style": "wangduo",
                "format": "fan",
                "colophon_text": "觉斯",
                "enable_grouping": true,
                "include_timelapse": true,
                "timelapse_duration_ms": 6000,
                "seed": 62
            }"##,
        );
        let sheet: Value = serde_json::from_str(&sheet_str).unwrap();
        assert_eq!(sheet["ok"], json!(true));
        assert_eq!(sheet["layout"]["format"], json!("fan"));
        assert_eq!(
            sheet["layout"]["recommended_brush_params"]["ink_glue"],
            json!("zhangmo")
        );
        assert_eq!(sheet["timelapse_schedule"].as_array().unwrap().len(), 10);

        let grid_rgba = w.render_calligraphy_grid_rgba(
            r##"{"canvas_w":128,"canvas_h":128,"grid_style":"zhusilan","columns_text":["永和","九年"]}"##,
        );
        assert_eq!(grid_rgba.len(), 128 * 128 * 4);
        assert!(grid_rgba.chunks_exact(4).filter(|p| p[3] > 0).count() > 200);

        let s_res: Value = serde_json::from_str(&w.apply_stroke_json(
            r##"{
                "layer_id": "cal",
                "brush": "shufa_zihao",
                "size": 14.0,
                "color": "#141210",
                "edge_mode": "ce_feng",
                "stroke_carryover": true,
                "pressure_curve": "press_lift_press",
                "speed_curve": "fast_flick",
                "evolve_steps": 1,
                "water": 0.40,
                "points": [
                    {"x": 24, "y": 64, "pressure": 0.78, "z": 0.2, "roll_deg": 0.0, "dwell_ms": 80},
                    {"x": 110, "y": 64, "pressure": 0.74, "z": 0.25, "roll_deg": 45.0}
                ]
            }"##,
        ))
        .unwrap();
        assert_eq!(s_res["ok"], json!(true));
        assert!(!w.take_last_delta_rgba().is_empty());
    }

    #[test]
    fn wasm_v64_calligraphy_presets_preview_and_reservoir_restore() {
        let mut w = WasmInkWorld::new(6401, 256, 256);

        // 1. 列出全部 9 套预设并查询单体预设
        let list_val: Value = serde_json::from_str(&w.list_calligraphy_presets_json()).unwrap();
        assert_eq!(list_val["ok"], json!(true));
        assert_eq!(list_val["presets"].as_array().unwrap().len(), 9);

        let wd_val: Value = serde_json::from_str(&w.calligraphy_preset_json("wangduo")).unwrap();
        assert_eq!(wd_val["ok"], json!(true));
        assert_eq!(wd_val["preset"]["ink_glue"], json!("zhangmo"));
        assert_eq!(wd_val["preset"]["edge_mode"], json!("jiao_feng"));

        // 2. 通过 calligraphy 快捷预设 + preview=true 快速实时预览 6-DoF 运笔
        let p_res: Value = serde_json::from_str(&w.apply_stroke_json(
            r##"{
                "layer_id": "cal_preview",
                "calligraphy": "lishu",
                "preview": true,
                "size": 16.0,
                "points": [
                    {"x": 24, "y": 96, "pressure": 0.72, "z": 0.22, "roll_deg": 0.0, "dwell_ms": 60},
                    {"x": 160, "y": 96, "pressure": 0.80, "z": 0.16, "roll_deg": 18.0}
                ]
            }"##,
        ))
        .unwrap();
        assert_eq!(p_res["ok"], json!(true));
        assert!(!w.take_last_delta_rgba().is_empty());

        // 3. 验证 restore_reservoir_json 完整恢复跨笔锋势 carryover 与累计里程
        let snap = r##"{
            "tip_ink": 0.62,
            "belly_ink": 0.48,
            "water_load": 0.35,
            "tip_rgb": [14, 13, 12],
            "belly_rgb": [18, 17, 16],
            "pigment_id": "pine_soot",
            "total_travel_px": 240.0,
            "carryover": {
                "last_end_pos": [160.0, 96.0],
                "last_dir": [1.0, 0.0],
                "tip_torsion": 0.35,
                "splay_accum": 0.22,
                "valid": true
            }
        }"##;
        let r_val: Value =
            serde_json::from_str(&w.restore_reservoir_json("slot_wasm", snap)).unwrap();
        assert_eq!(r_val["ok"], json!(true));
        assert!(
            (r_val["reservoir_remaining"]["total_travel_px"]
                .as_f64()
                .unwrap()
                - 240.0)
                .abs()
                < 1e-3
        );
        assert!(
            (r_val["reservoir_remaining"]["splay_accum"]
                .as_f64()
                .unwrap()
                - 0.22)
                .abs()
                < 1e-3
        );

        // 4. V6.5 6-DoF 零光栅化遥测诊断（含紫毫识别、悬空占比、捻管跨度、驻笔时长与飞白预估）
        let t_val: Value = serde_json::from_str(&w.evaluate_stroke_telemetry_json(
            r##"{
                "brush": "shufa_zihao",
                "size": 14.0,
                "pressure_curve": "press_lift_press",
                "speed_curve": "fast_flick",
                "points": [
                    {"x": 20, "y": 40, "pressure": 0.85, "z": 0.15, "roll_deg": -10.0, "dwell_ms": 120.0, "time_ms": 0.0},
                    {"x": 100, "y": 44, "pressure": 0.45, "z": 0.45, "roll_deg": 45.0, "time_ms": 40.0},
                    {"x": 180, "y": 42, "pressure": 0.15, "z": 1.0, "roll_deg": 70.0, "time_ms": 65.0}
                ]
            }"##,
        ))
        .unwrap();
        assert_eq!(t_val["ok"], json!(true));
        assert_eq!(t_val["telemetry"]["hair_kind"], json!("zi_hao"));
        assert_eq!(t_val["telemetry"]["has_time_ms"], json!(true));
        assert!(t_val["telemetry"]["arc_length_px"].as_f64().unwrap() > 155.0);
        assert!((t_val["telemetry"]["max_roll_delta_deg"].as_f64().unwrap() - 80.0).abs() < 1e-3);
        assert!((t_val["telemetry"]["total_dwell_ms"].as_f64().unwrap() - 120.0).abs() < 1e-3);
        assert!(t_val["telemetry"]["airborne_ratio"].as_f64().unwrap() > 0.3);
        assert!(
            t_val["telemetry"]["estimated_feibai_risk"]
                .as_f64()
                .unwrap()
                > 0.4
        );
    }

    #[test]
    fn v70_wasm_plan_calligraphy_strokes_and_compare() {
        let w = WasmInkWorld::new(7001, 512, 512);
        let dna_all: Value = serde_json::from_str(&w.master_style_dna_json("all", None)).unwrap();
        assert_eq!(dna_all["ok"], json!(true));
        assert!(dna_all["hanzi_db_count"].as_u64().unwrap() >= 9500);
        assert!(dna_all["masters"].as_array().unwrap().len() >= 10);

        let plan_str = w.plan_calligraphy_strokes_json(
            &json!({
                "text": "永和",
                "script": "xingshu",
                "master": "wangduo",
                "practice_mode": "fast_momentum",
                "canvas_w": 512,
                "canvas_h": 512,
                "include_airborne": true
            })
            .to_string(),
        );
        let pv: Value = serde_json::from_str(&plan_str).unwrap();
        assert_eq!(pv["ok"], json!(true));
        assert_eq!(pv["plan"]["total_chars"], json!(2));
        assert_eq!(pv["plan"]["master"], json!("wangduo"));

        let ref_char = &pv["plan"]["characters"][0];
        let strokes: Vec<Value> = ref_char["strokes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|st| st["points"].clone())
            .collect();
        let cmp_str = w.compare_stroke_plan_json(
            &json!({
                "reference": ref_char,
                "attempted_strokes": strokes,
                "master": "wangduo"
            })
            .to_string(),
        );
        let cv: Value = serde_json::from_str(&cmp_str).unwrap();
        assert_eq!(cv["ok"], json!(true));
        assert!(cv["comparison"]["overall_score"].as_f64().unwrap() >= 99.0);

        let rgba = w.render_skeleton_preview_rgba(&pv["plan"].to_string(), 256, 256);
        assert_eq!(rgba.len(), 256 * 256 * 4);
        let non_zero = rgba.chunks_exact(4).filter(|px| px[3] > 0).count();
        assert!(
            non_zero > 200,
            "skeleton preview should draw visible strokes, got {non_zero}"
        );

        // V7.2: blend_master_dna_json + extract_master_dna_json + apply_dna_delta_json
        let blend_v: Value = serde_json::from_str(
            &w.blend_master_dna_json(
                &json!({"weights": [["erwang", 0.6], ["yanti", 0.4]], "custom_id": "erwang_yanti"})
                    .to_string(),
            ),
        )
        .unwrap();
        assert_eq!(blend_v["ok"], json!(true));
        assert_eq!(blend_v["master_dna"]["id"], json!("erwang_yanti"));

        let ext_v: Value = serde_json::from_str(
            &w.extract_master_dna_json(
                &json!({
                    "display_name": "测试抽取体",
                    "samples": [{"char": "永", "strokes": strokes}]
                })
                .to_string(),
            ),
        )
        .unwrap();
        assert_eq!(ext_v["ok"], json!(true));
        assert_eq!(ext_v["master_dna"]["display_name"], json!("测试抽取体"));

        let patch_v: Value = serde_json::from_str(
            &w.apply_dna_delta_json(
                &json!({
                    "base_dna": blend_v["master_dna"],
                    "delta": cv["comparison"]["suggested_dna_delta"]
                })
                .to_string(),
            ),
        )
        .unwrap();
        assert_eq!(patch_v["ok"], json!(true));
    }
}
