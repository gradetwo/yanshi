//! **从 `yanshi-brush-wasm` 照抄过来的笔刷预览内核** ✓（(A)③：让**一份**实现同时服务服务端与浏览器 ✓）。
#![allow(dead_code)]

use serde::Deserialize;
use serde_json::Value;

static LAST_ERROR: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub(crate) fn set_error(reason: &str) {
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = reason.to_owned();
    }
}

pub(crate) fn take_error() -> String {
    LAST_ERROR
        .lock()
        .map(|mut slot| std::mem::take(&mut *slot))
        .unwrap_or_default()
}

#[derive(Deserialize)]
pub(crate) struct Colour {
    #[allow(dead_code)]
    r: u8,
    g: u8,
    b: u8,
    #[serde(default = "opaque_alpha")]
    a: u8,
}

pub(crate) fn opaque_alpha() -> u8 {
    255
}

#[derive(Deserialize)]
pub(crate) struct Region {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[derive(Deserialize)]
pub(crate) struct PaintRequest {
    /// `.myb` 的**全文** ✓（浏览器只要拿到这份文本 ✓）。
    myb: String,
    /// `[[x, y, pressure], ...]` ✓（与服务端 `brush_stroke.points` 同一形状 ✓）。
    points: Vec<[f64; 3]>,
    /// 直径（服务端叫 `size` ✓）。
    size: Option<f64>,
    color: Option<Colour>,
    opacity: Option<f64>,
    hardness: Option<f64>,
    /// 要**读回**的文档区域 ✓（输出就是这块的 `w*h*4` 字节 ✓）。
    region: Region,
    /// **底图**（第 209 轮）：目标区域现有的像素 ✓，行优先 RGBA8 ✓。
    base: Option<Base>,
}

#[derive(Deserialize)]
pub(crate) struct Base {
    width: i32,
    height: i32,
    rgba: Vec<u8>,
}

pub(crate) fn colour_to_hsv(colour: &Colour) -> (f32, f32, f32) {
    yanshi_render::color::rgb_to_hsv(colour.r, colour.g, colour.b)
}

pub(crate) fn configure(mut brush: hokusai::Brush, request: &PaintRequest) -> hokusai::Brush {
    if let Some(opacity) = request.opacity {
        brush.set(
            hokusai::BrushSetting::Opaque,
            hokusai::SettingValue::constant(opacity.clamp(0.0, 1.0) as f32),
        );
    }
    if let Some(hardness) = request.hardness {
        brush.set(
            hokusai::BrushSetting::Hardness,
            hokusai::SettingValue::constant(hardness.clamp(0.0, 1.0) as f32),
        );
    }
    if let Some(colour) = request.color.as_ref() {
        let _alpha_like_the_server = colour.a;
        let (hue, sat, value) = colour_to_hsv(colour);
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
    if let Some(diameter) = request.size {
        if diameter > 0.0 {
            brush.set(
                hokusai::BrushSetting::Radius,
                hokusai::SettingValue::constant(libm::log(diameter / 2.0) as f32),
            );
        }
    }
    brush
}

pub(crate) fn stamp(
    brush: &hokusai::Brush,
    state: &mut hokusai::BrushState,
    surface: &mut hokusai::tile_mem::MemSurface,
    points: &[[f64; 3]],
) -> usize {
    let tuple_points: Vec<(f64, f64, f64)> = points.iter().map(|p| (p[0], p[1], p[2])).collect();
    state.stroke_total_length = yanshi_core::stroke_length::total_length(&tuple_points);
    const STEP_SECONDS: f64 = 0.01;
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
            "stamp_input side=kernel radius={radius:?} opaque={opaque:?} hardness={hard:?} dabs_basic={dabs_basic:?} dabs_actual={dabs_actual:?} points={points:?}"
        );
    }
    let mut previous: Option<(f64, f64, f64)> = None;
    let mut steps = 0usize;
    for point in points {
        let (x, y, pressure) = (point[0], point[1], point[2]);
        match previous {
            None => {
                brush.stroke_to(
                    state,
                    surface,
                    x as f32,
                    y as f32,
                    pressure as f32,
                    0.0,
                    0.0,
                    STEP_SECONDS,
                );
                steps += 1;
            }
            Some((px, py, pp)) => {
                let distance = (((x - px) * (x - px)) + ((y - py) * (y - py))).sqrt();
                let divisions = ((distance / 2.0).ceil() as usize).clamp(1, 4096);
                let (mut last_x, mut last_y) = (px, py);
                for step in 1..=divisions {
                    let t = step as f64 / divisions as f64;
                    let ix = px + (x - px) * t;
                    let iy = py + (y - py) * t;
                    let ip = pp + (pressure - pp) * t;
                    let dx = 0.0 * (ix - last_x);
                    let dy = 0.0 * (iy - last_y);
                    let _ = (last_x, last_y);
                    brush.stroke_to(
                        state,
                        surface,
                        ix as f32,
                        iy as f32,
                        ip as f32,
                        dx as f32,
                        dy as f32,
                        STEP_SECONDS,
                    );
                    last_x = ix;
                    last_y = iy;
                    steps += 1;
                }
            }
        }
        previous = Some((x, y, pressure));
    }
    steps
}

/// 时间基笔刷插值入口：`points` 每项为 `[x, y, pressure, time_sec]`，按真实时间差 `dt`
/// 喂给 `brush.stroke_to`，使 `dabs_per_second` 等笔速动力学参数响应真实快慢笔（FG-03）。
pub fn stamp_points_timed(
    brush: &mut hokusai::Brush,
    state: &mut hokusai::BrushState,
    surface: &mut hokusai::tile_mem::MemSurface,
    points: &[[f64; 4]],
) -> usize {
    let tuple_points: Vec<(f64, f64, f64)> = points.iter().map(|p| (p[0], p[1], p[2])).collect();
    state.stroke_total_length = yanshi_core::stroke_length::total_length(&tuple_points);
    const MIN_DT: f64 = 1e-4;
    const DEFAULT_STEP_SECONDS: f64 = 0.01;
    let mut previous: Option<(f64, f64, f64, f64)> = None;
    let mut steps = 0usize;
    for point in points {
        let (x, y, pressure, time_s) = (point[0], point[1], point[2], point[3]);
        match previous {
            None => {
                brush.stroke_to(
                    state,
                    surface,
                    x as f32,
                    y as f32,
                    pressure as f32,
                    0.0,
                    0.0,
                    DEFAULT_STEP_SECONDS,
                );
                steps += 1;
            }
            Some((px, py, pp, pt)) => {
                let distance = (((x - px) * (x - px)) + ((y - py) * (y - py))).sqrt();
                let seg_dt = (time_s - pt).max(MIN_DT);
                let dist_divs = (distance / 2.0).ceil() as usize;
                let time_divs = (seg_dt / DEFAULT_STEP_SECONDS).ceil() as usize;
                let divisions = dist_divs.max(time_divs).clamp(1, 4096);
                let step_dt = (seg_dt / divisions as f64).max(MIN_DT);
                for step in 1..=divisions {
                    let t = step as f64 / divisions as f64;
                    let ix = px + (x - px) * t;
                    let iy = py + (y - py) * t;
                    let ip = pp + (pressure - pp) * t;
                    brush.stroke_to(
                        state,
                        surface,
                        ix as f32,
                        iy as f32,
                        ip as f32,
                        0.0,
                        0.0,
                        step_dt,
                    );
                    steps += 1;
                }
            }
        }
        previous = Some((x, y, pressure, time_s));
    }
    steps
}

pub(crate) fn read_back(surface: &hokusai::tile_mem::MemSurface, region: &Region) -> Vec<u8> {
    let mut out = Vec::with_capacity((region.w.max(0) * region.h.max(0) * 4) as usize);
    for row in 0..region.h.max(0) {
        for column in 0..region.w.max(0) {
            let x = region.x + column;
            let y = region.y + row;
            let tile_x = x.div_euclid(64);
            let tile_y = y.div_euclid(64);
            let in_x = x.rem_euclid(64) as usize;
            let in_y = y.rem_euclid(64) as usize;
            let (r, g, b, a) = match surface.tile(tile_x, tile_y) {
                None => (0u8, 0u8, 0u8, 0u8),
                Some(tile) => {
                    let pixel = tile[in_y][in_x];
                    let alpha15 = u32::from(pixel[3]);
                    if row == 1 && column == 27 && std::env::var_os("YANSHI_OPEN_TIMING").is_some()
                    {
                        eprintln!("fix15_dump side=kernel pixel={:?}", pixel);
                    }
                    let straight = |channel: u16| -> u8 {
                        (u32::from(channel) * 32767)
                            .checked_div(alpha15)
                            .map(|value| (value.min(32767) >> 7) as u8)
                            .unwrap_or(0)
                    };
                    (
                        straight(pixel[0]),
                        straight(pixel[1]),
                        straight(pixel[2]),
                        (pixel[3] >> 7) as u8,
                    )
                }
            };
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    out
}

pub(crate) fn paint(request_json: &str) -> Result<Vec<u8>, String> {
    let request: PaintRequest = match serde_json::from_str(request_json) {
        Ok(request) => request,
        Err(error) => {
            let reason = format!("请求不是合法 JSON：{error}");
            set_error(&reason);
            return Err(reason);
        }
    };
    let brush = hokusai::myb::from_str(&request.myb)
        .map_err(|error| format!("不是能解析的 .myb：{error}"))?;
    let brush = configure(brush, &request);
    let mut state = hokusai::BrushState::default();
    let mut surface = hokusai::tile_mem::MemSurface::new();
    if let Some(base) = request.base.as_ref() {
        let region = &request.region;
        let _ = yanshi_render::brush::feed_base(
            &mut surface,
            region.x,
            region.y,
            region.w,
            region.h,
            &base.rgba,
        );
    }
    let steps = stamp(&brush, &mut state, &mut surface, &request.points);
    if std::env::var_os("YANSHI_OPEN_TIMING").is_some() {
        eprintln!(
            "stamp_steps side=kernel steps={steps} region=({},{},{},{})",
            request.region.x, request.region.y, request.region.w, request.region.h
        );
    }
    Ok(read_back(&surface, &request.region))
}

pub(crate) fn smooth_points_json(points_json: &str) -> Result<Value, String> {
    let raw: Vec<[f64; 3]> =
        serde_json::from_str(points_json).map_err(|error| format!("点列不是合法 JSON：{error}"))?;
    let points: Vec<yanshi_render::brush::StrokePoint> = raw
        .iter()
        .map(|point| yanshi_render::brush::StrokePoint {
            x: point[0],
            y: point[1],
            pressure: point[2].clamp(0.0, 1.0),
        })
        .collect();
    let smoothed = yanshi_render::brush::catmull_rom_smooth(
        &points,
        yanshi_render::brush::SMOOTH_SUBDIVISIONS,
    );
    let out: Vec<[f64; 3]> = smoothed
        .into_iter()
        .map(|point| [point.x, point.y, point.pressure])
        .collect();
    serde_json::to_value(out).map_err(|error| error.to_string())
}
