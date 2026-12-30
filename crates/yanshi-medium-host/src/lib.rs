//! **介质插件宿主** ✓ —— 让**服务端/MCP 侧**也能画出油画、水彩等质感 ✓（真实用户 P1-3 ✓）。

pub mod calibration;
use yanshi_core::{Bbox, ErrorCode, ErrorContext, Result, YanshiError};

/// 一个介质的元信息 ✓（**id + version 随对象记录** ✓ —— 设计 11.1 的硬要求 ✓）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediumSpec {
    /// 插件 id ✓。
    pub id: &'static str,
    /// 插件版本 ✓。
    pub version: u32,
    /// 单枚 dab 的最大边长 ✓（插件自报 ✓）。
    pub max_dab: u32,
}

/// 已随仓库发行的六个介质 ✓（与查看器的介质表一致 ✓）。
pub const MEDIUMS: [MediumSpec; 6] = [
    MediumSpec {
        id: "oil",
        version: 2,
        max_dab: 512,
    },
    MediumSpec {
        id: "watercolor",
        version: 2,
        max_dab: 512,
    },
    MediumSpec {
        id: "marker",
        version: 2,
        max_dab: 512,
    },
    MediumSpec {
        id: "pencil",
        version: 2,
        max_dab: 512,
    },
    MediumSpec {
        id: "pixel",
        version: 2,
        max_dab: 512,
    },
    MediumSpec {
        id: "example",
        version: 1,
        max_dab: 512,
    },
];

/// 按名字取介质 ✓（未知 ⇒ `None`，由调用方给出**列出可用值**的报错 ✓）。
pub fn spec(name: &str) -> Option<MediumSpec> {
    MEDIUMS.iter().copied().find(|medium| medium.id == name)
}

/// 可用介质名 ✓（报错时用 ✓）。
pub fn medium_names() -> String {
    MEDIUMS.iter().map(|m| m.id).collect::<Vec<_>>().join(" / ")
}

/// **一笔介质的所有"笔刷参数"** ✓（打包在一起 ✓，免得函数参数越加越长 ✓）。
#[derive(Clone, Debug)]
pub struct StrokeSettings {
    /// 笔尖大小 ✓。
    pub size: f64,
    /// 笔尖色 RGBA ✓（0..1 ✓）。
    pub color: [f32; 4],
    /// 载墨 ✓。
    pub load: f64,
    /// 湿度 ✓。
    pub wetness: f64,
    /// **纹理强度** ✓（0..=1 ✓；`0.0` 与"宿主不写它"逐字节等同 ✓）。
    pub texture: f64,
    /// **每一点的笔尖色（可选；P1 缺口修复）**：给 `Some` 时**按点**决定 dab 的颜色
    pub point_colors: Option<Vec<[f32; 4]>>,
}

impl StrokeSettings {
    /// 常用缺省 ✓（缺省纹理 **0.0** ✓ ⇒ 老行为 ✓）。
    pub fn new(size: f64, color: [f32; 4]) -> Self {
        Self {
            size,
            color,
            point_colors: None,
            load: 1.0,
            wetness: 0.4,
            texture: 0.0,
        }
    }
}

/// 一枚 dab 的上下文 ✓（照 ABI v2 的 10 个 f32 ✓）。
#[derive(Clone, Copy, Debug)]
pub struct DabInput {
    /// 笔尖色 RGBA ✓（0..1 ✓）。
    pub tip: [f32; 4],
    /// 目标处已有色 RGBA ✓（混色用 ✓）。
    pub target: [f32; 4],
    /// 载墨 ✓。
    pub load: f32,
    /// 湿度 ✓。
    pub wetness: f32,
    /// **纹理强度** ✓（0..=1 ✓；真实用户报告"油画纹理过重"✓）。
    pub texture: f32,
}

fn floats_of(input: DabInput) -> [f32; 11] {
    [
        input.tip[0],
        input.tip[1],
        input.tip[2],
        input.tip[3],
        input.target[0],
        input.target[1],
        input.target[2],
        input.target[3],
        input.load,
        input.wetness,
        input.texture,
    ]
}

/// 一笔介质里**相邻两枚印章的间距** ✓（真实用户反馈调过一次 ✓）。
pub const fn spacing_divisor() -> f64 {
    8.0
}

/// **细笔尖 + 压力换算** ✓（与浏览器端**同一公式** ✓）。
pub fn dab_size_for(size: f64, pressure: f64) -> u32 {
    let scaled = size * (0.45 + 0.55 * pressure.clamp(0.0, 1.0));
    (scaled.round() as i64).max(2) as u32
}

/// **★ 画布锚定的 dab 种子（P1 ⑦）★**（第 254 轮）
#[must_use]
pub fn canvas_seed(medium_id: &str, x: f64, y: f64, size: u32) -> u32 {
    let mut hash: u32 = 0x811C_9DC5;
    let mut mix = |value: u32| {
        hash ^= value;
        hash = hash.wrapping_mul(0x0100_0193);
    };
    for byte in medium_id.as_bytes() {
        mix(u32::from(*byte));
    }
    mix(size);
    let xi = x.round() as i64;
    let yi = y.round() as i64;
    mix(xi as u32);
    mix((xi >> 32) as u32);
    mix(yi as u32);
    mix((yi >> 32) as u32);
    hash
}

/// 无锁可重入画一枚 dab 到可复用缓冲区 `out`（PF-04：消除全局 `MEDIUM_LOCK` 与每 dab 拷贝）。
pub fn dab_into(
    medium: &MediumSpec,
    seed: u32,
    size: u32,
    pressure_milli: u32,
    input: DabInput,
    out: &mut Vec<u8>,
) -> Option<u32> {
    let clamped = size.clamp(1, medium.max_dab);
    let needed = (clamped as usize) * (clamped as usize) * 4;
    out.resize(needed, 0);
    let floats = floats_of(input);
    let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match medium.id {
        "oil" => yanshi_medium_oil::render_dab_into(seed, clamped, pressure_milli, &floats, out),
        "watercolor" => {
            yanshi_medium_watercolor::render_dab_into(seed, clamped, pressure_milli, &floats, out)
        }
        "marker" => {
            yanshi_medium_marker::render_dab_into(seed, clamped, pressure_milli, &floats, out)
        }
        "pencil" => {
            yanshi_medium_pencil::render_dab_into(seed, clamped, pressure_milli, &floats, out)
        }
        "pixel" => {
            yanshi_medium_pixel::render_dab_into(seed, clamped, pressure_milli, &floats, out)
        }
        "example" => yanshi_medium_example::render_dab_into(seed, clamped, pressure_milli, out),
        _ => 0,
    }))
    .unwrap_or(0);
    if written == 0 {
        out.clear();
        return None;
    }
    out.truncate(written as usize);
    Some(written / 4)
}

/// 画**一枚** dab ⇒ `(像素个数, RGBA 字节)` ✓。
pub fn dab(
    medium: &MediumSpec,
    seed: u32,
    size: u32,
    pressure_milli: u32,
    input: DabInput,
) -> Option<(u32, Vec<u8>)> {
    let mut bytes = Vec::new();
    let count = dab_into(medium, seed, size, pressure_milli, input, &mut bytes)?;
    Some((count, bytes))
}

fn composite_over(
    dst: &mut [u8],
    src: &[u8],
    width: usize,
    height: usize,
    x: isize,
    y: isize,
    dab: usize,
) {
    let dab_i = dab as isize;
    let w_i = width as isize;
    let h_i = height as isize;
    let row_start = (-y).clamp(0, dab_i) as usize;
    let row_end = (h_i - y).clamp(0, dab_i) as usize;
    let col_start = (-x).clamp(0, dab_i) as usize;
    let col_end = (w_i - x).clamp(0, dab_i) as usize;
    if row_start >= row_end || col_start >= col_end {
        return;
    }
    let span = col_end - col_start;
    let dst_x0 = (x + col_start as isize) as usize;
    for row in row_start..row_end {
        let sy = (y + row as isize) as usize;
        let s_off = (row * dab + col_start) * 4;
        let d_off = (sy * width + dst_x0) * 4;
        let s_slice = &src[s_off..s_off + span * 4];
        let d_slice = &mut dst[d_off..d_off + span * 4];
        for (s, d) in s_slice.chunks_exact(4).zip(d_slice.chunks_exact_mut(4)) {
            let sa_u8 = s[3];
            if sa_u8 == 0 {
                continue;
            }
            if sa_u8 == 255 {
                d.copy_from_slice(s);
                continue;
            }
            let sa = f32::from(sa_u8) / 255.0;
            let da = f32::from(d[3]) / 255.0;
            let inv = 1.0 - sa;
            let out_a = sa + da * inv;
            if out_a <= 0.0 {
                d[0] = 0;
                d[1] = 0;
                d[2] = 0;
                d[3] = 0;
                continue;
            }
            // Straight-alpha source-over: keep RGB un-premultiplied so the
            // later raster-patch blit does not multiply by alpha a second time.
            for channel in 0..3 {
                let src = f32::from(s[channel]);
                let dst = f32::from(d[channel]);
                let out = (src * sa + dst * da * inv) / out_a;
                d[channel] = (out + 0.5).clamp(0.0, 255.0) as u8;
            }
            d[3] = (out_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}

/// **一整笔介质** ✓：折线走一遍 ✓，每个采样点盖一枚 dab ✓。
pub fn plan_region(points: &[(f64, f64, f64)], size: f64) -> Result<(Bbox, usize, usize)> {
    if points.is_empty() {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("介质笔触需要至少一个点"),
        ));
    }
    if size < 1.0 {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!("笔尖大小要 ≥ 1（实测 {size}）")),
        ));
    }
    let half = size / 2.0 + 2.0;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (x, y, _) in points {
        min_x = min_x.min(*x);
        min_y = min_y.min(*y);
        max_x = max_x.max(*x);
        max_y = max_y.max(*y);
    }
    let origin_x = (min_x - half).floor();
    let origin_y = (min_y - half).floor();
    let width = ((max_x + half).ceil() - origin_x).max(1.0) as usize;
    let height = ((max_y + half).ceil() - origin_y).max(1.0) as usize;
    if width.saturating_mul(height) > 4096 * 4096 {
        return Err(YanshiError::new(
            ErrorCode::ResourceExhausted,
            ErrorContext::detail(format!(
                "介质笔触区域过大（{width}×{height}）⇒ 请缩小笔尖或拆成几笔"
            )),
        ));
    }
    Ok((
        Bbox::new(origin_x, origin_y, width as f64, height as f64),
        width,
        height,
    ))
}

/// **没有底色可读时的入口** ✓ —— 保持原语义（混色退化为笔尖自身 ✓）。
pub fn paint_stroke(
    medium_name: &str,
    points: &[(f64, f64, f64)],
    size: f64,
    color: [f32; 4],
    load: f64,
    wetness: f64,
) -> Result<(Bbox, Vec<u8>)> {
    let settings = StrokeSettings {
        size,
        color,
        load,
        wetness,
        texture: 0.0,
        point_colors: None,
    };
    paint_stroke_over(medium_name, points, settings, None)
}

/// 单线程复用的 dab 临时缓冲上限（4 MiB）；单笔超过该容量时不常驻 TLS，防止大笔刷长期占用内存。
const MAX_DAB_SCRATCH_CAP: usize = 4 * 1024 * 1024;

thread_local! {
    static DAB_SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

struct DabScratchGuard(Vec<u8>);

impl DabScratchGuard {
    fn take() -> Self {
        let buf = DAB_SCRATCH.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
        Self(buf)
    }
}

impl Drop for DabScratchGuard {
    fn drop(&mut self) {
        if self.0.capacity() <= MAX_DAB_SCRATCH_CAP {
            let buf = std::mem::take(&mut self.0);
            let _ = DAB_SCRATCH.try_with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut() {
                    if slot.capacity() < buf.capacity() {
                        *slot = buf;
                    }
                }
            });
        }
    }
}

pub fn paint_stroke_over(
    medium_name: &str,
    points: &[(f64, f64, f64)],
    settings: StrokeSettings,
    base: Option<&[u8]>,
) -> Result<(Bbox, Vec<u8>)> {
    let StrokeSettings {
        size,
        color,
        load,
        wetness,
        texture,
        point_colors,
    } = settings;
    let medium = spec(medium_name).ok_or_else(|| {
        YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!("未知介质 {medium_name} ⇒ 可用：{}", medium_names())),
        )
    })?;
    if points.is_empty() {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("介质笔触需要至少一个点"),
        ));
    }
    if size < 1.0 {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!("笔尖大小要 ≥ 1（实测 {size}）")),
        ));
    }
    let (bbox, width, height) = plan_region(points, size)?;
    let origin_x = bbox.x;
    let origin_y = bbox.y;
    let base = base.filter(|pixels| pixels.len() >= width * height * 4);
    let mut region = vec![0u8; width * height * 4];
    let track_wet_physics = medium.id == "watercolor" && wetness > 0.15;
    let mut wetness_map = if track_wet_physics {
        let mut map = vec![0.0f32; width * height];
        if let Some(bg) = base {
            let base_wet = (wetness as f32 * 0.35).clamp(0.0, 0.5);
            for (dst, px) in map.iter_mut().zip(bg.chunks_exact(4)) {
                if px[3] > 0 {
                    *dst = (f32::from(px[3]) / 255.0) * base_wet;
                }
            }
        }
        map
    } else {
        Vec::new()
    };
    let mut path: Vec<(f64, f64, f64)> = Vec::with_capacity(points.len() * 4);
    let mut path_colors: Vec<[f32; 4]> = Vec::with_capacity(points.len() * 4);
    for (index, point) in points.iter().enumerate() {
        if index > 0 {
            let (px, py, pp) = points[index - 1];
            let (cx, cy, cp) = *point;
            let distance = ((cx - px).powi(2) + (cy - py).powi(2)).sqrt();
            let spacing = (dab_size_for(size, (pp + cp) / 2.0) as f64 / spacing_divisor()).max(1.0);
            let raw_steps = (distance / spacing).floor() as usize;
            if raw_steps > 4096 {
                return Err(YanshiError::new(
                    ErrorCode::ResourceExhausted,
                    ErrorContext::detail(format!(
                        "介质笔触单段插值步数超限（{raw_steps} > 4096）⇒ 请拆分长笔画或增大笔尖尺寸"
                    )),
                ));
            }
            let steps = raw_steps;
            for step in 1..steps {
                let t = step as f64 / steps as f64;
                path.push((px + (cx - px) * t, py + (cy - py) * t, pp + (cp - pp) * t));
                let (c0, c1) = match point_colors.as_ref() {
                    Some(colors) if colors.len() == points.len() => {
                        (colors[index - 1], colors[index])
                    }
                    _ => (color, color),
                };
                let tf = t as f32;
                path_colors.push([
                    c0[0] + (c1[0] - c0[0]) * tf,
                    c0[1] + (c1[1] - c0[1]) * tf,
                    c0[2] + (c1[2] - c0[2]) * tf,
                    c0[3] + (c1[3] - c0[3]) * tf,
                ]);
            }
        }
        path.push(*point);
        path_colors.push(
            point_colors
                .as_ref()
                .filter(|colors| colors.len() == points.len())
                .map(|colors| colors[index])
                .unwrap_or(color),
        );
    }
    let points = &path[..];
    let mut counter: u32 = 0;
    let mut painted = 0usize;
    let mut dab_guard = DabScratchGuard::take();
    let dab_buf = &mut dab_guard.0;
    for (index, (x, y, pressure)) in points.iter().enumerate() {
        let pressure = pressure.clamp(0.0, 1.0);
        let dab_size = dab_size_for(size, pressure).min(medium.max_dab);
        counter = counter.wrapping_add(1);
        let _ = counter;
        let seed = canvas_seed(medium.id, *x, *y, dab_size);
        let target = base
            .and_then(|pixels| {
                let center_x = (*x - origin_x).round() as isize;
                let center_y = (*y - origin_y).round() as isize;
                let sample_x = center_x.clamp(0, width as isize - 1) as usize;
                let sample_y = center_y.clamp(0, height as isize - 1) as usize;
                let at = (sample_y * width + sample_x) * 4;
                pixels.get(at..at + 4).map(|pixel| {
                    [
                        f32::from(pixel[0]) / 255.0,
                        f32::from(pixel[1]) / 255.0,
                        f32::from(pixel[2]) / 255.0,
                        f32::from(pixel[3]) / 255.0,
                    ]
                })
            })
            .unwrap_or(color);
        let dab_color = path_colors.get(index).copied().unwrap_or(color);
        let input = DabInput {
            tip: dab_color,
            target,
            load: (load * (1.0 - 0.3 * index as f64 / points.len().max(1) as f64)).clamp(0.0, 1.0)
                as f32,
            wetness: wetness.clamp(0.0, 1.0) as f32,
            texture: texture.clamp(0.0, 1.0) as f32,
        };
        let Some(pixels) = dab_into(
            &medium,
            seed,
            dab_size,
            (pressure * 1000.0) as u32,
            input,
            dab_buf,
        ) else {
            continue;
        };
        if pixels == 0 {
            continue;
        }
        let side = (pixels as f64).sqrt().round() as usize;
        if side == 0 || dab_buf.len() < side * side * 4 {
            continue;
        }
        let inset = ((size - side as f64) / 2.0).round();
        let cx = (*x - origin_x - size / 2.0 + inset).round() as isize;
        let cy = (*y - origin_y - size / 2.0 + inset).round() as isize;
        composite_over(&mut region, dab_buf, width, height, cx, cy, side);
        if track_wet_physics {
            accumulate_wetness(
                &mut wetness_map,
                dab_buf,
                width,
                height,
                cx,
                cy,
                side,
                wetness.clamp(0.0, 1.0) as f32,
            );
        }
        painted += 1;
    }
    if painted == 0 {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("介质一笔都没落上（载墨为 0？）"),
        ));
    }
    if track_wet_physics {
        apply_watercolor_wet_physics(
            &mut region,
            &wetness_map,
            base,
            width,
            height,
            wetness.clamp(0.0, 1.0) as f32,
        );
    }
    Ok((
        Bbox::new(origin_x, origin_y, width as f64, height as f64),
        region,
    ))
}

#[allow(clippy::too_many_arguments)]
fn accumulate_wetness(
    wetness_map: &mut [f32],
    dab: &[u8],
    width: usize,
    height: usize,
    x: isize,
    y: isize,
    side: usize,
    wetness: f32,
) {
    let side_i = side as isize;
    let w_i = width as isize;
    let h_i = height as isize;
    let row_start = (-y).clamp(0, side_i) as usize;
    let row_end = (h_i - y).clamp(0, side_i) as usize;
    let col_start = (-x).clamp(0, side_i) as usize;
    let col_end = (w_i - x).clamp(0, side_i) as usize;
    if row_start >= row_end || col_start >= col_end {
        return;
    }
    for row in row_start..row_end {
        let dy = (y + row as isize) as usize;
        let dst_row = dy * width;
        let src_row = row * side;
        for col in col_start..col_end {
            let a = dab[(src_row + col) * 4 + 3];
            if a == 0 {
                continue;
            }
            let dx = (x + col as isize) as usize;
            let deposit = (f32::from(a) / 255.0) * wetness;
            let cur = wetness_map[dst_row + dx];
            wetness_map[dst_row + dx] = (cur + deposit * (1.0 - cur)).clamp(0.0, 1.0);
        }
    }
}

/// Feat-1: 水彩/宣纸物理湿画模型 —— 含水量场驱动的毛细扩散 + 水痕沉淀边（Backrun / Edge Darkening）。
fn apply_watercolor_wet_physics(
    region: &mut [u8],
    wetness_map: &[f32],
    base: Option<&[u8]>,
    width: usize,
    height: usize,
    wetness: f32,
) {
    if width < 3 || height < 3 || wetness_map.len() < width * height {
        return;
    }
    // PERF-01: 扫描非零像素/湿区的紧致包围盒，跳过大面积透明空白行列，显著加速 4K 水彩湿画结算。
    let passes = if wetness >= 0.65 { 2 } else { 1 };
    let mut min_y = height;
    let mut max_y = 0usize;
    let mut min_x = width;
    let mut max_x = 0usize;
    for y in 0..height {
        let row_off = y * width * 4;
        let row = &region[row_off..row_off + width * 4];
        let wrow = &wetness_map[y * width..y * width + width];
        for x in 0..width {
            if row[x * 4 + 3] != 0 || wrow[x] >= 0.05 {
                if y < min_y {
                    min_y = y;
                }
                if y > max_y {
                    max_y = y;
                }
                if x < min_x {
                    min_x = x;
                }
                if x > max_x {
                    max_x = x;
                }
            }
        }
    }
    if min_y > max_y || min_x > max_x {
        return;
    }
    let pad = passes + 2;
    let ay0 = min_y.saturating_sub(pad).max(1);
    let ay1 = (max_y + pad + 1).min(height - 1);
    let ax0 = min_x.saturating_sub(pad).max(1);
    let ax1 = (max_x + pad + 1).min(width - 1);
    if ay0 >= ay1 || ax0 >= ax1 {
        return;
    }

    // 1. 湿画毛细扩散（1～2 轮按含水量加权的 3×3 邻域扩散，使颜料沿湿区自然晕开并混入底色）
    let diffuse_strength = ((wetness - 0.15) * 0.45).clamp(0.0, 0.36);
    let mut scratch = vec![0u8; region.len()];
    let copy_start = ay0.saturating_sub(1) * width * 4;
    let copy_end = (ay1 + 1).min(height) * width * 4;
    for _ in 0..passes {
        scratch[copy_start..copy_end].copy_from_slice(&region[copy_start..copy_end]);
        for y in ay0..ay1 {
            let row = y * width;
            for x in ax0..ax1 {
                let idx = row + x;
                let mut max_w = wetness_map[idx];
                let n_indices = [
                    idx - width,
                    idx + width,
                    idx - 1,
                    idx + 1,
                    idx - width - 1,
                    idx - width + 1,
                    idx + width - 1,
                    idx + width + 1,
                ];
                for &ni in &n_indices {
                    max_w = max_w.max(wetness_map[ni]);
                }
                if max_w < 0.05 {
                    continue;
                }
                let k = (diffuse_strength * max_w).clamp(0.0, 0.42);
                let c_off = idx * 4;
                let ca = f32::from(scratch[c_off + 3]) / 255.0;
                let mut sum_r = f32::from(scratch[c_off]) * ca * 4.0;
                let mut sum_g = f32::from(scratch[c_off + 1]) * ca * 4.0;
                let mut sum_b = f32::from(scratch[c_off + 2]) * ca * 4.0;
                let mut sum_a = ca * 4.0;
                let mut total_w = 4.0f32;
                for (ni_pos, &ni) in n_indices.iter().enumerate() {
                    let wt = if ni_pos < 4 { 1.0f32 } else { 0.5f32 };
                    let noff = ni * 4;
                    let na = f32::from(scratch[noff + 3]) / 255.0;
                    sum_r += f32::from(scratch[noff]) * na * wt;
                    sum_g += f32::from(scratch[noff + 1]) * na * wt;
                    sum_b += f32::from(scratch[noff + 2]) * na * wt;
                    sum_a += na * wt;
                    total_w += wt;
                }
                let avg_a = sum_a / total_w;
                let out_a = (ca * (1.0 - k) + avg_a * k).clamp(0.0, 1.0);
                if out_a <= 1.0 / 510.0 {
                    continue;
                }
                let avg_r = if sum_a > 1e-5 {
                    sum_r / sum_a
                } else {
                    f32::from(scratch[c_off])
                };
                let avg_g = if sum_a > 1e-5 {
                    sum_g / sum_a
                } else {
                    f32::from(scratch[c_off + 1])
                };
                let avg_b = if sum_a > 1e-5 {
                    sum_b / sum_a
                } else {
                    f32::from(scratch[c_off + 2])
                };
                let mut out_r = if ca > 1e-5 {
                    f32::from(scratch[c_off]) * (1.0 - k) + avg_r * k
                } else {
                    avg_r
                };
                let mut out_g = if ca > 1e-5 {
                    f32::from(scratch[c_off + 1]) * (1.0 - k) + avg_g * k
                } else {
                    avg_g
                };
                let mut out_b = if ca > 1e-5 {
                    f32::from(scratch[c_off + 2]) * (1.0 - k) + avg_b * k
                } else {
                    avg_b
                };
                // 湿画底色混融（破墨 / 湿接色）
                if let Some(bg) = base {
                    let ba = f32::from(bg[c_off + 3]) / 255.0;
                    if ba > 0.02 {
                        let mix_bg = (0.18 * wetness * ba).clamp(0.0, 0.25);
                        out_r = out_r * (1.0 - mix_bg) + f32::from(bg[c_off]) * mix_bg;
                        out_g = out_g * (1.0 - mix_bg) + f32::from(bg[c_off + 1]) * mix_bg;
                        out_b = out_b * (1.0 - mix_bg) + f32::from(bg[c_off + 2]) * mix_bg;
                    }
                }
                region[c_off] = out_r.round().clamp(0.0, 255.0) as u8;
                region[c_off + 1] = out_g.round().clamp(0.0, 255.0) as u8;
                region[c_off + 2] = out_b.round().clamp(0.0, 255.0) as u8;
                region[c_off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    // 2. 水痕沉淀边（Backrun / Edge Darkening）：在湿区边界（局部 alpha 高于邻域均值）聚集更深、更浓的颜料边缘
    let backrun_strength = (wetness * 0.32).clamp(0.0, 0.35);
    scratch[copy_start..copy_end].copy_from_slice(&region[copy_start..copy_end]);
    for y in ay0..ay1 {
        let row = y * width;
        for x in ax0..ax1 {
            let idx = row + x;
            let c_off = idx * 4;
            let ca = f32::from(scratch[c_off + 3]) / 255.0;
            if ca < 0.04 {
                continue;
            }
            let n_avg = (f32::from(scratch[(idx - width) * 4 + 3])
                + f32::from(scratch[(idx + width) * 4 + 3])
                + f32::from(scratch[(idx - 1) * 4 + 3])
                + f32::from(scratch[(idx + 1) * 4 + 3]))
                / (4.0 * 255.0);
            let edge_grad = (ca - n_avg).max(0.0);
            if edge_grad > 0.015 {
                let rim = (edge_grad * 3.5 * backrun_strength).clamp(0.0, 0.42);
                let darken = 1.0 - rim * 0.45;
                region[c_off] = (f32::from(scratch[c_off]) * darken)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                region[c_off + 1] = (f32::from(scratch[c_off + 1]) * darken)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                region[c_off + 2] = (f32::from(scratch[c_off + 2]) * darken)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                region[c_off + 3] = ((ca + rim * (1.0 - ca) * 0.55) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod lib_tests;
