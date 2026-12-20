//! 中国水墨画高阶扩展引擎与专项工具：
//! - 中国传统国画色票解析（21 色草色/石色/五墨/泥金）与 Kubelka-Munk 光谱混色；
//! - 跨笔湿破湿 / 撞水 / 撞粉 / 清水推染笔（底层像素 Read-Modify-Write 交互）；
//! - 程序化中式书画纸底（生宣皮纸、熟宣矾绢、仿古茶染、洒金宣、冷金笺）；
//! - 区域定向水墨晕染 / 烘云托月（`wash_region`）；
//! - 竖排题款排版（`draw_text` `direction="vertical_rl"` + `ink_bleed`）；
//! - 程序化篆刻印章（`stamp_seal`：朱文/白文、方印/椭圆引首章/长方闲章、金石残破刀味）；
//! - 中式画幅装裱遮罩与「计白当黑」留白诊断（`chinese_mount`）。

use super::*;
use serde_json::{json, Value};
use yanshi_core::Result;

// ---------------------------------------------------------------------------
// 1. 中国传统国画色票与 Kubelka-Munk 光谱混色
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PigmentKind {
    Ink,
    PlantTransparent,
    MineralOpaque,
    Metallic,
}

#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub(super) struct ChinesePigment {
    pub(super) rgb: [u8; 3],
    pub(super) kind: PigmentKind,
    pub(super) granulation: f64,
}

/// 解析国画传统色名（支持拼音与中文），返回 RGB、颜料性质与颗粒沉降系数。
pub(super) fn resolve_chinese_pigment(name: &str) -> Option<ChinesePigment> {
    let key = name.trim().to_ascii_lowercase();
    match key.as_str() {
        "jiaomo" | "jiao_mo" | "焦墨" => Some(ChinesePigment {
            rgb: [15, 15, 16],
            kind: PigmentKind::Ink,
            granulation: 0.35,
        }),
        "nongmo" | "nong_mo" | "浓墨" => Some(ChinesePigment {
            rgb: [31, 32, 35],
            kind: PigmentKind::Ink,
            granulation: 0.25,
        }),
        "zhongmo" | "zhong_mo" | "重墨" => Some(ChinesePigment {
            rgb: [63, 66, 70],
            kind: PigmentKind::Ink,
            granulation: 0.20,
        }),
        "danmo" | "dan_mo" | "淡墨" => Some(ChinesePigment {
            rgb: [132, 138, 144],
            kind: PigmentKind::Ink,
            granulation: 0.15,
        }),
        "qingmo" | "qing_mo" | "清墨" => Some(ChinesePigment {
            rgb: [194, 198, 202],
            kind: PigmentKind::Ink,
            granulation: 0.10,
        }),
        "huaqing" | "hua_qing" | "花青" => Some(ChinesePigment {
            rgb: [43, 76, 111],
            kind: PigmentKind::PlantTransparent,
            granulation: 0.12,
        }),
        "tenghuang" | "teng_huang" | "藤黄" => Some(ChinesePigment {
            rgb: [230, 180, 34],
            kind: PigmentKind::PlantTransparent,
            granulation: 0.08,
        }),
        "zheshi" | "zhe_shi" | "赭石" => Some(ChinesePigment {
            rgb: [154, 91, 58],
            kind: PigmentKind::PlantTransparent,
            granulation: 0.32,
        }),
        "zhubiao" | "zhu_biao" | "朱磦" | "朱膘" => Some(ChinesePigment {
            rgb: [212, 77, 42],
            kind: PigmentKind::PlantTransparent,
            granulation: 0.22,
        }),
        "zhusha" | "zhu_sha" | "朱砂" => Some(ChinesePigment {
            rgb: [192, 44, 36],
            kind: PigmentKind::MineralOpaque,
            granulation: 0.55,
        }),
        "yinni" | "yin_ni" | "印泥" | "八宝印泥" => Some(ChinesePigment {
            rgb: [184, 41, 30],
            kind: PigmentKind::MineralOpaque,
            granulation: 0.45,
        }),
        "shuhong" | "shu_hong" | "曙红" => Some(ChinesePigment {
            rgb: [209, 62, 82],
            kind: PigmentKind::PlantTransparent,
            granulation: 0.10,
        }),
        "yanzhi" | "yan_zhi" | "胭脂" => Some(ChinesePigment {
            rgb: [138, 34, 56],
            kind: PigmentKind::PlantTransparent,
            granulation: 0.12,
        }),
        "shiqing" | "touqing" | "tou_qing" | "石青" | "头青" => Some(ChinesePigment {
            rgb: [34, 78, 138],
            kind: PigmentKind::MineralOpaque,
            granulation: 0.65,
        }),
        "erqing" | "er_qing" | "二青" => Some(ChinesePigment {
            rgb: [68, 118, 176],
            kind: PigmentKind::MineralOpaque,
            granulation: 0.55,
        }),
        "sanqing" | "san_qing" | "三青" => Some(ChinesePigment {
            rgb: [124, 166, 206],
            kind: PigmentKind::MineralOpaque,
            granulation: 0.45,
        }),
        "shilv" | "toulv" | "tou_lv" | "石绿" | "头绿" => Some(ChinesePigment {
            rgb: [46, 118, 82],
            kind: PigmentKind::MineralOpaque,
            granulation: 0.65,
        }),
        "erlv" | "er_lv" | "二绿" => Some(ChinesePigment {
            rgb: [86, 154, 114],
            kind: PigmentKind::MineralOpaque,
            granulation: 0.55,
        }),
        "sanlv" | "san_lv" | "三绿" => Some(ChinesePigment {
            rgb: [142, 194, 156],
            kind: PigmentKind::MineralOpaque,
            granulation: 0.45,
        }),
        "gafen" | "ga_fen" | "蛤粉" | "胡粉" | "钛白" => Some(ChinesePigment {
            rgb: [244, 241, 234],
            kind: PigmentKind::MineralOpaque,
            granulation: 0.40,
        }),
        "nijin" | "ni_jin" | "泥金" => Some(ChinesePigment {
            rgb: [212, 175, 55],
            kind: PigmentKind::Metallic,
            granulation: 0.50,
        }),
        _ => None,
    }
}

/// 若颜色参数是国画传统色名字符串，转换为 `#RRGGBB` 供后续管线通用消费。
pub(super) fn normalize_chinese_color_value(val: &Value) -> (Value, Option<ChinesePigment>) {
    if let Some(s) = val.as_str() {
        if let Some(p) = resolve_chinese_pigment(s) {
            let hex = format!("#{:02X}{:02X}{:02X}", p.rgb[0], p.rgb[1], p.rgb[2]);
            return (Value::String(hex), Some(p));
        }
    }
    (val.clone(), None)
}

struct KmLuts {
    u8_to_ks: [f32; 256],
    lin_to_u8: [u8; 4097],
}

static KM_LUTS: std::sync::OnceLock<KmLuts> = std::sync::OnceLock::new();

#[inline]
fn km_luts() -> &'static KmLuts {
    KM_LUTS.get_or_init(|| {
        let mut u8_to_ks = [0.0_f32; 256];
        for (i, slot) in u8_to_ks.iter_mut().enumerate() {
            let s = i as f64 / 255.0;
            let lin = if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
            .clamp(0.002, 0.998);
            *slot = ((1.0 - lin) * (1.0 - lin) / (2.0 * lin)) as f32;
        }
        let mut lin_to_u8 = [0u8; 4097];
        for (i, slot) in lin_to_u8.iter_mut().enumerate() {
            let c = i as f64 / 4096.0;
            let s = if c <= 0.003_130_8 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            };
            *slot = (s * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        KmLuts {
            u8_to_ks,
            lin_to_u8,
        }
    })
}

#[inline]
fn km_reflectance_to_srgb_u8(luts: &KmLuts, ks: f32) -> u8 {
    let r = (1.0 + ks - (ks * ks + 2.0 * ks).sqrt()).clamp(0.0, 1.0);
    let idx = (r * 4096.0 + 0.5) as usize;
    luts.lin_to_u8[idx.min(4096)]
}

/// 预计算端点的 Kubelka-Munk 渐变采样器：热循环内零 `powf`，仅一次线性插值 + `sqrt` + 查表。
#[derive(Clone, Copy)]
pub(super) struct KubelkaMunkGradient {
    c1: [u8; 3],
    c2: [u8; 3],
    ks1: [f32; 3],
    ks2: [f32; 3],
}

impl KubelkaMunkGradient {
    #[inline]
    pub(super) fn new(c1: [u8; 3], c2: [u8; 3]) -> Self {
        let luts = km_luts();
        Self {
            c1,
            c2,
            ks1: [
                luts.u8_to_ks[c1[0] as usize],
                luts.u8_to_ks[c1[1] as usize],
                luts.u8_to_ks[c1[2] as usize],
            ],
            ks2: [
                luts.u8_to_ks[c2[0] as usize],
                luts.u8_to_ks[c2[1] as usize],
                luts.u8_to_ks[c2[2] as usize],
            ],
        }
    }

    #[inline]
    pub(super) fn sample(&self, t: f32) -> [u8; 3] {
        if t <= 1e-4 {
            return self.c1;
        }
        if t >= 1.0 - 1e-4 {
            return self.c2;
        }
        let luts = km_luts();
        let inv = 1.0 - t;
        [
            km_reflectance_to_srgb_u8(luts, self.ks1[0] * inv + self.ks2[0] * t),
            km_reflectance_to_srgb_u8(luts, self.ks1[1] * inv + self.ks2[1] * t),
            km_reflectance_to_srgb_u8(luts, self.ks1[2] * inv + self.ks2[2] * t),
        ]
    }
}

/// Kubelka-Munk 反射率 K/S 光谱混色（`t=0` 返回 `c1`，`t=1` 返回 `c2`）。
///
/// 全程 LUT 查表实现（零 `powf`），相比 sRGB 线性插值，花青 + 藤黄可自然混合出透亮「汁绿」。
#[inline]
pub(super) fn mix_kubelka_munk_srgb(c1: [u8; 3], c2: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0) as f32;
    if t <= 1e-4 {
        return c1;
    }
    if t >= 1.0 - 1e-4 {
        return c2;
    }
    let luts = km_luts();
    let inv = 1.0 - t;
    [
        km_reflectance_to_srgb_u8(
            luts,
            luts.u8_to_ks[c1[0] as usize] * inv + luts.u8_to_ks[c2[0] as usize] * t,
        ),
        km_reflectance_to_srgb_u8(
            luts,
            luts.u8_to_ks[c1[1] as usize] * inv + luts.u8_to_ks[c2[1] as usize] * t,
        ),
        km_reflectance_to_srgb_u8(
            luts,
            luts.u8_to_ks[c1[2] as usize] * inv + luts.u8_to_ks[c2[2] as usize] * t,
        ),
    ]
}

#[inline]
fn hash_u64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[inline]
fn hash_2d(x: i32, y: i32, seed: u64) -> f64 {
    let h = hash_u64(
        (x as i64 as u64).wrapping_mul(0x517C_C1B7_2722_0A95)
            ^ (y as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ seed,
    );
    (h >> 40) as f64 / ((1u64 << 24) as f64)
}

#[inline]
fn value_noise_2d(x: f64, y: f64, seed: u64) -> f64 {
    let xi = x.floor() as i32;
    let yi = y.floor() as i32;
    let xf = x - f64::from(xi);
    let yf = y - f64::from(yi);
    let u = xf * xf * (3.0 - 2.0 * xf);
    let v = yf * yf * (3.0 - 2.0 * yf);
    let a = hash_2d(xi, yi, seed);
    let b = hash_2d(xi + 1, yi, seed);
    let c = hash_2d(xi, yi + 1, seed);
    let d = hash_2d(xi + 1, yi + 1, seed);
    (a + (b - a) * u) + ((c + (d - c) * u) - (a + (b - a) * u)) * v
}

/// V8.3 扫描线级精确缓存值噪声（与 `value_noise_2d` 数学等价，消除 90–99% 重复 `hash_2d` 开销）。
struct RowValueNoise {
    yi: i32,
    v: f64,
    seed: u64,
    cached_xi: i32,
    c0: f64,
    c1: f64,
}

impl RowValueNoise {
    #[inline]
    fn new(y: f64, seed: u64) -> Self {
        let yi = y.floor() as i32;
        let yf = y - f64::from(yi);
        let v = yf * yf * (3.0 - 2.0 * yf);
        Self {
            yi,
            v,
            seed,
            cached_xi: i32::MIN,
            c0: 0.0,
            c1: 0.0,
        }
    }

    #[inline]
    fn sample(&mut self, x: f64) -> f64 {
        let xi = x.floor() as i32;
        if xi != self.cached_xi {
            if xi == self.cached_xi.wrapping_add(1) {
                self.c0 = self.c1;
                let b = hash_2d(xi + 1, self.yi, self.seed);
                let d = hash_2d(xi + 1, self.yi + 1, self.seed);
                self.c1 = b + (d - b) * self.v;
            } else {
                let a = hash_2d(xi, self.yi, self.seed);
                let b = hash_2d(xi + 1, self.yi, self.seed);
                let c = hash_2d(xi, self.yi + 1, self.seed);
                let d = hash_2d(xi + 1, self.yi + 1, self.seed);
                self.c0 = a + (c - a) * self.v;
                self.c1 = b + (d - b) * self.v;
            }
            self.cached_xi = xi;
        }
        let xf = x - f64::from(xi);
        let u = xf * xf * (3.0 - 2.0 * xf);
        self.c0 + (self.c1 - self.c0) * u
    }
}

/// V8.3 旋转纤维坐标单格精确缓存值噪声（与 `value_noise_2d` 数学等价，命中同格零哈希）。
struct CellValueNoise2D {
    seed: u64,
    cached_xi: i32,
    cached_yi: i32,
    a: f64,
    b: f64,
    c: f64,
    d: f64,
}

impl CellValueNoise2D {
    #[inline]
    fn new(seed: u64) -> Self {
        Self {
            seed,
            cached_xi: i32::MIN,
            cached_yi: i32::MIN,
            a: 0.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
        }
    }

    #[inline]
    fn sample(&mut self, x: f64, y: f64) -> f64 {
        let xi = x.floor() as i32;
        let yi = y.floor() as i32;
        if xi != self.cached_xi || yi != self.cached_yi {
            self.a = hash_2d(xi, yi, self.seed);
            self.b = hash_2d(xi + 1, yi, self.seed);
            self.c = hash_2d(xi, yi + 1, self.seed);
            self.d = hash_2d(xi + 1, yi + 1, self.seed);
            self.cached_xi = xi;
            self.cached_yi = yi;
        }
        let xf = x - f64::from(xi);
        let yf = y - f64::from(yi);
        let u = xf * xf * (3.0 - 2.0 * xf);
        let v = yf * yf * (3.0 - 2.0 * yf);
        let top = self.a + (self.b - self.a) * u;
        let bot = self.c + (self.d - self.c) * u;
        top + (bot - top) * v
    }
}

// ---------------------------------------------------------------------------
// 2. 跨笔湿破湿 / 撞水 / 撞粉 / 清水推染笔（底层像素 Read-Modify-Write）
// ---------------------------------------------------------------------------

/// 将当前湿笔/清水笔与目标图层已有未干像素执行真实物理交互：
/// - `water_brush` / `ShuiPoMo` / `DanPoNong` / `ZhuangShui`：高水分笔芯向外推挤底层浓墨，
///   中心冲淡清透，湿区边缘凝聚深色水线（撞水痕）；
/// - `ZhuangFen`：趁湿在底层湿色上沉淀半透明蛤粉颗粒并柔和晕开；
/// - 返回 `true` 表示 `rgba` 已融合底层像素，落盘时应直接覆盖该区域而非再次 Alpha Over。
#[allow(clippy::too_many_arguments)]
pub(super) fn blend_wet_on_wet_with_under_layer(
    rgba: &mut [u8],
    under_rgba: &[u8],
    existing_wet: &[f32],
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    po_mo: super::tools_chinese_ink::PoMoMode,
    water_brush: bool,
    water: f64,
    pigment_mix: bool,
    seed: u64,
) -> bool {
    let n = width * height;
    if rgba.len() < n * 4 || under_rgba.len() < n * 4 || existing_wet.len() < n {
        return false;
    }
    let is_water_push = water_brush
        || matches!(
            po_mo,
            super::tools_chinese_ink::PoMoMode::ShuiPoMo
                | super::tools_chinese_ink::PoMoMode::DanPoNong
                | super::tools_chinese_ink::PoMoMode::ZhuangShui
        );
    let is_powder = po_mo == super::tools_chinese_ink::PoMoMode::ZhuangFen;
    if !is_water_push && !is_powder {
        return false;
    }

    // 预存当前笔的 alpha 场用于计算边缘梯度（撞水痕聚集在笔触外缘）
    let stroke_alpha: Vec<f32> = rgba[..n * 4]
        .chunks_exact(4)
        .map(|p| f32::from(p[3]) * (1.0 / 255.0))
        .collect();

    // 若为清水/水破墨模式，用可分离 5-tap 横+纵盒式滤波预计算底层预乘均色（相比每像素 5x5 嵌套循环快 2.5x）
    let blurred_under: Vec<[f32; 4]> = if is_water_push {
        let mut h_pass = vec![[0.0_f32; 4]; n];
        for sy in 0..height {
            let row = sy * width;
            for sx in 0..width {
                let mut acc = [0.0_f32; 4];
                for dx in -2isize..=2 {
                    let nx = (sx as isize + dx).clamp(0, width as isize - 1) as usize;
                    let off = (row + nx) * 4;
                    let a = f32::from(under_rgba[off + 3]) * (1.0 / 255.0);
                    acc[0] += f32::from(under_rgba[off]) * a;
                    acc[1] += f32::from(under_rgba[off + 1]) * a;
                    acc[2] += f32::from(under_rgba[off + 2]) * a;
                    acc[3] += a;
                }
                h_pass[row + sx] = [acc[0] * 0.2, acc[1] * 0.2, acc[2] * 0.2, acc[3] * 0.2];
            }
        }
        let mut v_pass = vec![[0.0_f32; 4]; n];
        for sy in 0..height {
            let row = sy * width;
            for sx in 0..width {
                let mut acc = [0.0_f32; 4];
                for dy in -2isize..=2 {
                    let ny = (sy as isize + dy).clamp(0, height as isize - 1) as usize;
                    let v = h_pass[ny * width + sx];
                    acc[0] += v[0];
                    acc[1] += v[1];
                    acc[2] += v[2];
                    acc[3] += v[3];
                }
                v_pass[row + sx] = [acc[0] * 0.2, acc[1] * 0.2, acc[2] * 0.2, acc[3] * 0.2];
            }
        }
        v_pass
    } else {
        Vec::new()
    };

    // 仅对当前笔触覆盖像素（sa > 0.005）写入输出，笔触外保持透明（避免重复叠加底层半透明像素并支持紧裁）
    let mut out = vec![0u8; n * 4];
    let w_strength = water.clamp(0.25, 1.0) as f32;
    let workers = if n >= 32_768 && height >= 16 {
        std::thread::available_parallelism()
            .map(|k| k.get().clamp(1, 8))
            .unwrap_or(1)
            .min((height / 16).max(1))
    } else {
        1
    };

    let stroke_rgba_ref: &[u8] = &rgba[..n * 4];
    let under_ref: &[u8] = &under_rgba[..n * 4];
    let sa_ref: &[f32] = &stroke_alpha;
    let blur_ref: &[[f32; 4]] = &blurred_under;

    let process_band = |out_band: &mut [u8], y_start: usize| {
        let rows = out_band.len() / (width * 4);
        for local_y in 0..rows {
            let sy = y_start + local_y;
            let row = sy * width;
            let out_row = local_y * width * 4;
            for sx in 0..width {
                let idx = row + sx;
                let sa = sa_ref[idx];
                if sa <= 0.005 {
                    continue;
                }
                let off = idx * 4;
                let out_off = out_row + sx * 4;
                let wet = existing_wet[idx].max(if water_brush { 0.45 } else { 0.25 });
                let ua = f32::from(under_ref[off + 3]) * (1.0 / 255.0);

                if is_water_push {
                    let a_l = if sx > 0 { sa_ref[idx - 1] } else { 0.0 };
                    let a_r = if sx + 1 < width { sa_ref[idx + 1] } else { 0.0 };
                    let a_u = if sy > 0 { sa_ref[idx - width] } else { 0.0 };
                    let a_d = if sy + 1 < height {
                        sa_ref[idx + width]
                    } else {
                        0.0
                    };
                    let edge_grad = ((a_l - a_r).abs() + (a_u - a_d).abs()).clamp(0.0, 1.0);
                    let grain = value_noise_2d(
                        f64::from(x0 + sx as i32) * 0.16,
                        f64::from(y0 + sy as i32) * 0.16,
                        seed ^ 0x55AA_7733,
                    ) as f32;

                    if ua > 0.02 {
                        let bpx = blur_ref[idx];
                        let avg_a = bpx[3].clamp(0.0, 1.0);
                        let avg_rgb = if bpx[3] > 1e-4 {
                            let inv_a = 1.0 / bpx[3];
                            [
                                (bpx[0] * inv_a).clamp(0.0, 255.0),
                                (bpx[1] * inv_a).clamp(0.0, 255.0),
                                (bpx[2] * inv_a).clamp(0.0, 255.0),
                            ]
                        } else {
                            [
                                f32::from(under_ref[off]),
                                f32::from(under_ref[off + 1]),
                                f32::from(under_ref[off + 2]),
                            ]
                        };

                        let push = (sa * w_strength * (0.45 + 0.45 * wet)).clamp(0.0, 0.85);
                        let lift = if water_brush {
                            0.28 * push * (1.0 - edge_grad * 0.7)
                        } else {
                            0.42 * push * (1.0 - edge_grad * 0.65)
                        };
                        let ring_dark =
                            (edge_grad * w_strength * (0.45 + 0.35 * grain)).clamp(0.0, 0.55);

                        let mut r = (avg_rgb[0] + (242.0 - avg_rgb[0]) * lift) * (1.0 - ring_dark);
                        let mut g = (avg_rgb[1] + (238.0 - avg_rgb[1]) * lift) * (1.0 - ring_dark);
                        let mut b = (avg_rgb[2] + (230.0 - avg_rgb[2]) * lift) * (1.0 - ring_dark);

                        if !water_brush {
                            let mix_t = (sa * 0.48).clamp(0.0, 0.65) as f64;
                            let base_u8 = [
                                r.round().clamp(0.0, 255.0) as u8,
                                g.round().clamp(0.0, 255.0) as u8,
                                b.round().clamp(0.0, 255.0) as u8,
                            ];
                            let top_u8 = [
                                stroke_rgba_ref[off],
                                stroke_rgba_ref[off + 1],
                                stroke_rgba_ref[off + 2],
                            ];
                            let mixed = if pigment_mix {
                                mix_kubelka_munk_srgb(base_u8, top_u8, mix_t)
                            } else {
                                let inv_m = 1.0 - mix_t;
                                [
                                    (f64::from(base_u8[0]) * inv_m + f64::from(top_u8[0]) * mix_t)
                                        .round() as u8,
                                    (f64::from(base_u8[1]) * inv_m + f64::from(top_u8[1]) * mix_t)
                                        .round() as u8,
                                    (f64::from(base_u8[2]) * inv_m + f64::from(top_u8[2]) * mix_t)
                                        .round() as u8,
                                ]
                            };
                            r = f32::from(mixed[0]);
                            g = f32::from(mixed[1]);
                            b = f32::from(mixed[2]);
                        }

                        let out_a = if water_brush {
                            (avg_a * (1.0 - 0.18 * push) + ring_dark * 0.25).clamp(0.0, 1.0)
                        } else {
                            (avg_a.max(sa * 0.65) * (1.0 - 0.15 * lift) + ring_dark * 0.20)
                                .clamp(0.0, 1.0)
                        };
                        out_band[out_off] = r.round().clamp(0.0, 255.0) as u8;
                        out_band[out_off + 1] = g.round().clamp(0.0, 255.0) as u8;
                        out_band[out_off + 2] = b.round().clamp(0.0, 255.0) as u8;
                        out_band[out_off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                    } else if !water_brush {
                        out_band[out_off..out_off + 4]
                            .copy_from_slice(&stroke_rgba_ref[off..off + 4]);
                    }
                } else if is_powder {
                    let fleck = value_noise_2d(
                        f64::from(x0 + sx as i32) * 0.28,
                        f64::from(y0 + sy as i32) * 0.28,
                        seed ^ 0xF0F0_1234,
                    ) as f32;
                    let powder_cov =
                        (sa * (0.42 + 0.48 * fleck) * (0.55 + 0.45 * wet)).clamp(0.0, 0.92);
                    let pr = f32::from(stroke_rgba_ref[off]).max(232.0);
                    let pg = f32::from(stroke_rgba_ref[off + 1]).max(229.0);
                    let pb = f32::from(stroke_rgba_ref[off + 2]).max(222.0);
                    if ua > 0.01 {
                        let inv_p = 1.0 - powder_cov;
                        out_band[out_off] = (f32::from(under_ref[off]) * inv_p + pr * powder_cov)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        out_band[out_off + 1] =
                            (f32::from(under_ref[off + 1]) * inv_p + pg * powder_cov)
                                .round()
                                .clamp(0.0, 255.0) as u8;
                        out_band[out_off + 2] =
                            (f32::from(under_ref[off + 2]) * inv_p + pb * powder_cov)
                                .round()
                                .clamp(0.0, 255.0) as u8;
                        out_band[out_off + 3] =
                            (ua.max(powder_cov) * 255.0).round().clamp(0.0, 255.0) as u8;
                    } else {
                        out_band[out_off] = pr as u8;
                        out_band[out_off + 1] = pg as u8;
                        out_band[out_off + 2] = pb as u8;
                        out_band[out_off + 3] =
                            (powder_cov * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    };

    if workers <= 1 {
        process_band(&mut out, 0);
    } else {
        let rows_per = height.div_ceil(workers);
        std::thread::scope(|s| {
            for (ci, chunk) in out.chunks_mut(rows_per * width * 4).enumerate() {
                let y_start = ci * rows_per;
                s.spawn(move || process_band(chunk, y_start));
            }
        });
    }

    rgba[..n * 4].copy_from_slice(&out);
    true
}

// ---------------------------------------------------------------------------
// 3. 程序化中式书画纸底（生宣皮纸、熟宣矾绢、仿古茶染、洒金宣、冷金笺）
// ---------------------------------------------------------------------------

/// 根据 `paper_substrate` 返回 `(推荐 paper_type, RGBA 位图)`。
#[allow(dead_code)]
pub(super) fn generate_chinese_paper_substrate_rgba(
    substrate: &str,
    width: u32,
    height: u32,
    seed: u64,
) -> Result<(&'static str, Vec<u8>)> {
    generate_chinese_paper_substrate_rgba_with_base(substrate, width, height, seed, None)
}

pub(super) fn generate_chinese_paper_substrate_rgba_with_base(
    substrate: &str,
    width: u32,
    height: u32,
    seed: u64,
    custom_base_rgb: Option<[f64; 3]>,
) -> Result<(&'static str, Vec<u8>)> {
    generate_chinese_paper_substrate_rgba_full(
        substrate,
        width,
        height,
        seed,
        custom_base_rgb,
        0.35,
    )
}

pub(super) fn generate_chinese_paper_substrate_rgba_full(
    substrate: &str,
    width: u32,
    height: u32,
    seed: u64,
    custom_base_rgb: Option<[f64; 3]>,
    patina_strength: f64,
) -> Result<(&'static str, Vec<u8>)> {
    let patina_s = patina_strength.clamp(0.0, 1.0);
    let w = width as usize;
    let h = height as usize;
    let mode = substrate.trim().to_ascii_lowercase();
    let (paper_type, default_base_rgb): (&'static str, [f64; 3]) = match mode.as_str() {
        "xuan_raw_fiber" | "生宣皮纸" | "生宣" => ("xuan_raw", [248.0, 244.0, 232.0]),
        "xuan_sized_silk" | "silk_weave" | "silk" | "熟宣矾绢" | "矾绢" | "绢本" => {
            ("xuan_sized", [241.0, 234.0, 218.0])
        }
        "antique_tea" | "仿古茶染" | "仿古宣" | "茶染纸" => {
            ("xuan_semi", [228.0, 212.0, 184.0])
        }
        "antique_hemp_laid" | "古麻硬黄帘纹纸" | "硬黄纸" | "古麻纸" | "帘纹纸" => {
            ("xuan_semi", [241.0, 217.0, 171.0])
        }
        "gold_fleck" | "洒金宣" | "洒金" => ("xuan_semi", [245.0, 237.0, 218.0]),
        "gold_fleck_xuan" => ("gold_fleck_xuan", [245.0, 237.0, 218.0]),
        "cold_gold" | "冷金笺" => ("xuan_sized", [235.0, 224.0, 194.0]),
        other => {
            return Err(err_detail!(
                InvalidArgument,
                format!("未知 paper_substrate「{other}」⇒ 可用：xuan_raw_fiber（生宣皮纸）/ xuan_sized_silk（熟宣矾绢）/ antique_tea（仿古茶染）/ antique_hemp_laid（古麻硬黄帘纹纸）/ gold_fleck（洒金宣）/ cold_gold（冷金笺）")
            ));
        }
    };
    // V4.5 需求 4：用户显式指定 init_color 时以用户色为精确零均值基准，不向默认冷白预设拉偏（误差 ≤ ±2 灰阶）
    let base_rgb = custom_base_rgb.unwrap_or(default_base_rgb);

    let mut rgba = vec![0u8; w * h * 4];
    let is_silk = matches!(
        mode.as_str(),
        "xuan_sized_silk" | "silk_weave" | "silk" | "熟宣矾绢" | "矾绢" | "绢本"
    );
    let is_tea = matches!(
        mode.as_str(),
        "antique_tea" | "仿古茶染" | "仿古宣" | "茶染纸"
    );
    let is_hemp_laid = matches!(
        mode.as_str(),
        "antique_hemp_laid" | "古麻硬黄帘纹纸" | "硬黄纸" | "古麻纸" | "帘纹纸"
    );
    let keep_exact_base = custom_base_rgb.is_some();
    let is_gold = matches!(
        mode.as_str(),
        "gold_fleck" | "gold_fleck_xuan" | "洒金宣" | "洒金" | "cold_gold" | "冷金笺"
    );
    let is_cold_gold = matches!(mode.as_str(), "cold_gold" | "冷金笺");

    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8))
        .unwrap_or(1)
        .min((h / 16).max(1));

    let warp_lut: Vec<f64> = if is_silk {
        (0..w)
            .map(|x| ((x as f64 * 1.57).sin() * 0.5 + 0.5) * 4.2)
            .collect()
    } else {
        Vec::new()
    };
    let warp_ref: &[f64] = &warp_lut;
    let inv_w = 1.0 / w.max(1) as f64;
    let inv_h = 1.0 / h.max(1) as f64;
    let gold_cell = if is_cold_gold { 18usize } else { 28usize };
    let gold_prob = if is_cold_gold { 0.22 } else { 0.14 };
    let gold_base_rad = if is_cold_gold { 1.4 } else { 2.6 };

    let fill_band = |band: &mut [u8], y_start: usize| {
        let rows = band.len() / (w * 4);
        for local_y in 0..rows {
            let y = y_start + local_y;
            let yf = y as f64;
            let weft = if is_silk {
                ((yf * 1.57).sin() * 0.5 + 0.5) * 4.2 - 4.2
            } else {
                0.0
            };
            let vig_y = (yf * inv_h - 0.5).abs() * 2.0;
            let cy = (y / gold_cell) as i32;
            let ly = (y % gold_cell) as f64;
            let mut cached_cx = i32::MIN;
            let mut cell_fleck: Option<(f64, f64, f64)> = None;
            let row_off = local_y * w * 4;

            // V8.3 扫描线级精确缓存噪声器与行不变量外提（零视觉退化，4K 宣纸提速 3-4x）
            const C23: f64 = 0.920_504_85;
            const S23: f64 = 0.390_731_13;
            const C71: f64 = 0.325_568_15;
            const S71: f64 = 0.945_518_58;
            const C37: f64 = 0.798_635_51;
            const S37: f64 = 0.601_815_02;
            let mut silk_fine_n = is_silk.then(|| RowValueNoise::new(yf * 0.12, seed ^ 0x31));
            let mut f1_n = CellValueNoise2D::new(seed ^ 0x11);
            let mut f2_n = CellValueNoise2D::new(seed ^ 0x22);
            let mut gr_n = CellValueNoise2D::new(seed ^ 0x33);
            let mut cloud_n = (!is_silk).then(|| RowValueNoise::new(yf * 0.011, seed ^ 0x55));
            let mut tea_n = is_tea.then(|| {
                (
                    RowValueNoise::new(yf * 0.008, seed ^ 0x44),
                    RowValueNoise::new(yf * 0.0035, seed ^ 0x45),
                )
            });
            let mut hemp_ns = is_hemp_laid.then(|| {
                (
                    RowValueNoise::new(yf * 0.007, seed ^ 0x611A),
                    RowValueNoise::new(yf * 0.015, seed ^ 0x611B),
                    RowValueNoise::new(yf * 0.005, seed ^ 0x611C),
                    RowValueNoise::new(yf * 0.012, seed ^ 0x611D),
                    RowValueNoise::new(yf * 0.0055, seed ^ 0x611E),
                    RowValueNoise::new(yf * 0.004, seed ^ 0x611F),
                    RowValueNoise::new(yf * 0.032, seed ^ 0x6120),
                )
            });
            let u1_y = yf * S23 * 0.078;
            let v1_y = yf * C23 * 0.155;
            let u2_y = yf * S71 * 0.088;
            let v2_y = yf * C71 * 0.148;
            let u3_y = yf * S37 * 0.26;
            let v3_y = yf * C37 * 0.26;
            let tea_p_mul = 0.45 + patina_s * 1.55;
            let hemp_p_scale = 0.25 + patina_s * 2.15;

            #[allow(clippy::needless_range_loop)]
            for x in 0..w {
                let xf = x as f64;
                let mut r = base_rgb[0];
                let mut g = base_rgb[1];
                let mut b = base_rgb[2];

                // 宣纸长纤维 / 绢本经纬纹
                if let Some(ref mut sfn) = silk_fine_n {
                    let fine = (sfn.sample(xf * 0.12) - 0.5) * 5.0;
                    let delta = warp_ref[x] + weft + fine;
                    r += delta;
                    g += delta * 0.96;
                    b += delta * 0.88;
                } else {
                    // 各向同性生宣短纤维交织场：压低单向长条斜纹权重并强化随机短纤维与柔和云状纸浆感，消除斜向瓦楞条纹
                    let fiber_1 =
                        f1_n.sample(xf * (C23 * 0.078) + u1_y, -xf * (S23 * 0.155) + v1_y) - 0.5;
                    let fiber_2 =
                        f2_n.sample(xf * (C71 * 0.088) + u2_y, -xf * (S71 * 0.148) + v2_y) - 0.5;
                    let grain =
                        gr_n.sample(xf * (C37 * 0.26) + u3_y, -xf * (S37 * 0.26) + v3_y) - 0.5;
                    let cloud = cloud_n.as_mut().unwrap().sample(xf * 0.011) - 0.5;
                    let delta = fiber_1 * 2.6 + fiber_2 * 2.1 + grain * 3.8 + cloud * 3.2;
                    r += delta * 1.02;
                    g += delta * 0.97;
                    b += delta * 0.86;
                }

                // 仿古茶染云状做旧色斑（V5.0 P1-3：patina_strength 可控，显式 init_color 时做零均值中心化，误差 ≤ ±1.5）
                if let Some((ref mut stain_n, ref mut mottle_n)) = tea_n {
                    let stain = stain_n.sample(xf * 0.008) - 0.5;
                    let mottle = mottle_n.sample(xf * 0.0035) - 0.5;
                    let vig_x = (xf * inv_w - 0.5).abs() * 2.0;
                    let raw_age = vig_x.max(vig_y).powi(2) * 14.0;
                    let edge_age = if keep_exact_base {
                        raw_age - 7.0
                    } else {
                        raw_age
                    };
                    let p_delta = (stain * 14.0 + mottle * 12.0) * tea_p_mul;
                    r += p_delta * 1.04 - edge_age * 0.55;
                    g += p_delta * 0.90 - edge_age * 0.72;
                    b += p_delta * 0.70 - edge_age * 0.88;
                }

                // Calligraphy V4.5 & V5.0 P1-3：古麻硬黄帘纹纸（手工竹帘纹 + 零均值低频岁月包浆斑驳 + 极淡纵向折痕与纤维丝缕）
                if let Some((
                    ref mut warp_n,
                    ref mut pitch_n,
                    ref mut chain_n,
                    ref mut pat_hi_n,
                    ref mut pat_lo_n,
                    ref mut crease_n,
                    ref mut hemp_n,
                )) = hemp_ns
                {
                    let warp = (warp_n.sample(xf * 0.007) - 0.5) * 2.6;
                    let pitch_mod = 0.68 + 0.32 * pitch_n.sample(xf * 0.025);
                    let laid =
                        ((xf + warp) * (core::f64::consts::TAU / 5.2)).sin() * 2.4 * pitch_mod;
                    let chain_w = (chain_n.sample(xf * 0.005) - 0.5) * 3.0;
                    let chain = ((yf + chain_w) * (core::f64::consts::TAU / 38.0)).sin() * 1.1;
                    // V5.0 P1-3：零均值岁月茶渍低频斑驳 + 极淡纵向古纸折痕与麻纤维丝缕（patina_strength=0.4 时低频 std_dev ≈ 4.5..6.5）
                    let patina_hi = pat_hi_n.sample(xf * 0.012) - 0.5;
                    let patina_lo = pat_lo_n.sample(xf * 0.0055) - 0.5;
                    let crease = (crease_n.sample(xf * 0.045) - 0.5) * 5.0;
                    let hemp_thread = (hemp_n.sample(xf * 0.14) - 0.5) * 3.6;
                    let patina =
                        (patina_hi * 12.0 + patina_lo * 14.5 + crease + hemp_thread * 0.65)
                            * hemp_p_scale;
                    let total_l = laid + chain;
                    r += total_l * 1.02 + patina * 1.06;
                    g += total_l * 0.96 + patina * 0.93;
                    b += total_l * 0.84 + patina * 0.72;
                }

                // 洒金宣 / 冷金笺金箔碎点（按 cell 缓存哈希，减少 ~96% 重复哈希）
                if is_gold {
                    let cx = (x / gold_cell) as i32;
                    if cx != cached_cx {
                        cached_cx = cx;
                        let hcell = hash_2d(cx, cy, seed ^ 0x7777);
                        cell_fleck = if hcell < gold_prob {
                            let fx = (0.2 + 0.6 * hash_2d(cx + 17, cy, seed ^ 0x7778))
                                * gold_cell as f64;
                            let fy = (0.2 + 0.6 * hash_2d(cx, cy + 31, seed ^ 0x7779))
                                * gold_cell as f64;
                            let rad = gold_base_rad * (0.6 + 0.8 * hash_2d(cx, cy, seed ^ 0x777A));
                            Some((fx, fy, rad))
                        } else {
                            None
                        };
                    }
                    if let Some((fx, fy, rad)) = cell_fleck {
                        let dy = (ly - fy).abs();
                        if dy < rad * 0.85 {
                            let lx = (x % gold_cell) as f64;
                            if (lx - fx).abs() < rad {
                                let shimmer =
                                    0.75 + 0.25 * hash_2d(x as i32, y as i32, seed ^ 0x777B);
                                r = r * 0.15 + 216.0 * shimmer * 0.85;
                                g = g * 0.15 + 178.0 * shimmer * 0.85;
                                b = b * 0.15 + 62.0 * shimmer * 0.85;
                            }
                        }
                    }
                }

                let off = row_off + x * 4;
                rgba_write_px(band, off, r, g, b, 255);
            }
        }
    };

    if workers <= 1 {
        fill_band(&mut rgba, 0);
    } else {
        let rows_per = h.div_ceil(workers);
        std::thread::scope(|s| {
            for (idx, chunk) in rgba.chunks_mut(rows_per * w * 4).enumerate() {
                let y0 = idx * rows_per;
                s.spawn(move || fill_band(chunk, y0));
            }
        });
    }

    // V5.0 P1-3：对古麻纸 / 仿古茶染执行精确零均值校色，消除低频斑驳在小尺幅上的采样均值漂移（误差 < 0.5 灰阶）
    if (is_hemp_laid || (is_tea && keep_exact_base)) && !rgba.is_empty() {
        let px_count = (w * h) as f64;
        let (mut sr, mut sg, mut sb) = (0u64, 0u64, 0u64);
        for px in rgba.chunks_exact(4) {
            sr += u64::from(px[0]);
            sg += u64::from(px[1]);
            sb += u64::from(px[2]);
        }
        let dr = (base_rgb[0] - (sr as f64 / px_count)).round() as i32;
        let dg = (base_rgb[1] - (sg as f64 / px_count)).round() as i32;
        let db = (base_rgb[2] - (sb as f64 / px_count)).round() as i32;
        if dr != 0 || dg != 0 || db != 0 {
            for px in rgba.chunks_exact_mut(4) {
                px[0] = (i32::from(px[0]) + dr).clamp(0, 255) as u8;
                px[1] = (i32::from(px[1]) + dg).clamp(0, 255) as u8;
                px[2] = (i32::from(px[2]) + db).clamp(0, 255) as u8;
            }
        }
    }

    Ok((paper_type, rgba))
}

#[inline]
fn rgba_write_px(buf: &mut [u8], off: usize, r: f64, g: f64, b: f64, a: u8) {
    buf[off] = r.round().clamp(0.0, 255.0) as u8;
    buf[off + 1] = g.round().clamp(0.0, 255.0) as u8;
    buf[off + 2] = b.round().clamp(0.0, 255.0) as u8;
    buf[off + 3] = a;
}

// ---------------------------------------------------------------------------
// 4. 区域定向水墨晕染 / 烘云托月工具（`wash_region`）
// ---------------------------------------------------------------------------

fn parse_rgb_or_pigment(val: Option<&Value>, default_rgb: [u8; 3]) -> [u8; 3] {
    let Some(v) = val.filter(|v| !v.is_null()) else {
        return default_rgb;
    };
    if let Some(s) = v.as_str() {
        if let Some(p) = resolve_chinese_pigment(s) {
            return p.rgb;
        }
        let hex = s.trim().trim_start_matches('#');
        if hex.len() >= 6 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&hex[0..2], 16),
                u8::from_str_radix(&hex[2..4], 16),
                u8::from_str_radix(&hex[4..6], 16),
            ) {
                return [r, g, b];
            }
        }
    }
    if let Some(obj) = v.as_object() {
        let r = obj
            .get("r")
            .and_then(Value::as_f64)
            .unwrap_or(f64::from(default_rgb[0]));
        let g = obj
            .get("g")
            .and_then(Value::as_f64)
            .unwrap_or(f64::from(default_rgb[1]));
        let b = obj
            .get("b")
            .and_then(Value::as_f64)
            .unwrap_or(f64::from(default_rgb[2]));
        return [
            r.round().clamp(0.0, 255.0) as u8,
            g.round().clamp(0.0, 255.0) as u8,
            b.round().clamp(0.0, 255.0) as u8,
        ];
    }
    default_rgb
}

pub(super) fn write_wash_region(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let region = args.get("region").ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "wash_region 需要 region（{x, y, w, h} 或 {points: [[x,y],...]}）"
        )
    })?;
    let polygon: Option<Vec<(f64, f64)>> = region
        .get("points")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let a = p.as_array()?;
                    Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))
                })
                .collect::<Vec<_>>()
        })
        .filter(|pts| pts.len() >= 3);

    let (rx, ry, rw, rh) = if let Some(ref pts) = polygon {
        let min_x = pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let max_x = pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
        let min_y = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let max_y = pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
        (
            min_x.floor() as i32,
            min_y.floor() as i32,
            (max_x - min_x).ceil().max(4.0) as usize,
            (max_y - min_y).ceil().max(4.0) as usize,
        )
    } else {
        (
            region
                .get("x")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .floor() as i32,
            region
                .get("y")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .floor() as i32,
            region
                .get("w")
                .and_then(Value::as_f64)
                .unwrap_or(200.0)
                .ceil()
                .max(4.0) as usize,
            region
                .get("h")
                .and_then(Value::as_f64)
                .unwrap_or(200.0)
                .ceil()
                .max(4.0) as usize,
        )
    };

    let default_from = if let Some(tone) = optional_str(args, "ink_tone") {
        let (c_val, _, _) = resolve_ink_tone_preset(&tone)?;
        parse_rgb_or_pigment(Some(&c_val), [64, 68, 72])
    } else {
        [64, 68, 72]
    };
    let from_rgb = parse_rgb_or_pigment(
        args.get("from_color").or_else(|| args.get("color")),
        default_from,
    );
    let to_rgb = parse_rgb_or_pigment(args.get("to_color"), [232, 228, 220]);
    let angle_rad = args
        .get("angle_deg")
        .and_then(Value::as_f64)
        .unwrap_or(90.0)
        .to_radians();
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(0.75)
        .clamp(0.02, 1.0);
    let feather = args
        .get("feather_px")
        .and_then(Value::as_f64)
        .unwrap_or(18.0)
        .clamp(1.0, 128.0);
    let cloud_reserve = optional_bool(args, "cloud_reserve").unwrap_or(false);
    let pigment_mix = optional_bool(args, "pigment_mix").unwrap_or(true);
    let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(42);
    let bleed_radius_px = args
        .get("bleed_radius_px")
        .and_then(Value::as_f64)
        .unwrap_or(8.0)
        .clamp(0.0, 24.0);

    let pad = (bleed_radius_px.ceil() as usize + 6).min(32);
    let x0 = rx - pad as i32;
    let y0 = ry - pad as i32;
    let width = rw + pad * 2;
    let height = rh + pad * 2;
    let mut rgba = vec![0u8; width * height * 4];

    let dx = angle_rad.cos();
    let dy = angle_rad.sin();
    let cx = f64::from(rx) + rw as f64 * 0.5;
    let cy = f64::from(ry) + rh as f64 * 0.5;
    let inv_half_span = 1.0 / ((rw as f64 * dx.abs() + rh as f64 * dy.abs()) * 0.5).max(1.0);
    let inv_half_w = 1.0 / (rw as f64 * 0.5).max(1.0);
    let inv_half_h = 1.0 / (rh as f64 * 0.5).max(1.0);
    let inv_feather = 1.0 / feather;
    let km_grad = KubelkaMunkGradient::new(from_rgb, to_rgb);
    let poly_ref = polygon.as_deref();
    let rx_f = f64::from(rx);
    let ry_f = f64::from(ry);
    let rx_end_f = f64::from(rx + rw as i32);
    let ry_end_f = f64::from(ry + rh as i32);

    let workers = if width * height >= 32_768 && height >= 16 {
        std::thread::available_parallelism()
            .map(|k| k.get().clamp(1, 8))
            .unwrap_or(1)
            .min((height / 16).max(1))
    } else {
        1
    };

    let fill_wash_band = |band: &mut [u8], y_start: usize| {
        let rows = band.len() / (width * 4);
        for local_y in 0..rows {
            let sy = y_start + local_y;
            let doc_y = f64::from(y0 + sy as i32);
            let iy = (doc_y - ry_f).min(ry_end_f - doc_y);
            if poly_ref.is_none() && iy <= 0.0 {
                continue;
            }
            let row_off = local_y * width * 4;
            let ny = (doc_y - cy) * inv_half_h;
            let dy_proj = (doc_y - cy) * dy;
            let mut wash_fiber_n = RowValueNoise::new(doc_y * 0.03, seed ^ 0xA1B2);
            let mut wash_fine_n = RowValueNoise::new(doc_y * 0.14, seed ^ 0xC3D4);
            for sx in 0..width {
                let doc_x = f64::from(x0 + sx as i32);
                let mask = if let Some(pts) = poly_ref {
                    if yanshi_render::geometry::point_in_polygon(doc_x, doc_y, pts) {
                        1.0
                    } else {
                        0.0
                    }
                } else {
                    let ix = (doc_x - rx_f).min(rx_end_f - doc_x);
                    let d_edge = ix.min(iy);
                    if d_edge <= 0.0 {
                        0.0
                    } else {
                        (d_edge * inv_feather).clamp(0.0, 1.0)
                    }
                };
                if mask <= 0.0 {
                    continue;
                }
                let proj = ((doc_x - cx) * dx + dy_proj) * inv_half_span;
                let t = (proj * 0.5 + 0.5).clamp(0.0, 1.0);
                let n_fiber = wash_fiber_n.sample(doc_x * 0.03);
                let n_fine = wash_fine_n.sample(doc_x * 0.14);
                let t_mod = (t + (n_fiber - 0.5) * 0.18).clamp(0.0, 1.0);

                let alpha_curve = if cloud_reserve {
                    let nx = (doc_x - cx) * inv_half_w;
                    let rad = (nx * nx + ny * ny).sqrt();
                    let cloud_hole = ((rad - 0.25 + (n_fiber - 0.5) * 0.25) / 0.55).clamp(0.0, 1.0);
                    let outer_fade = (1.0 - ((rad - 0.72) / 0.35).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                    cloud_hole * outer_fade * mask
                } else {
                    // 精确 x^1.25 = x * sqrt(sqrt(x))，避免 powf 开销
                    let u = (1.0 - t_mod).max(0.0);
                    let fade = u * u.sqrt().sqrt();
                    fade * mask
                };
                let a = (alpha_curve * opacity * (0.88 + 0.24 * n_fine)).clamp(0.0, 1.0);
                if a <= 0.004 {
                    continue;
                }
                let rgb = if pigment_mix {
                    km_grad.sample(t_mod as f32)
                } else {
                    let inv_t = 1.0 - t_mod;
                    [
                        (f64::from(from_rgb[0]) * inv_t + f64::from(to_rgb[0]) * t_mod).round()
                            as u8,
                        (f64::from(from_rgb[1]) * inv_t + f64::from(to_rgb[1]) * t_mod).round()
                            as u8,
                        (f64::from(from_rgb[2]) * inv_t + f64::from(to_rgb[2]) * t_mod).round()
                            as u8,
                    ]
                };
                let off = row_off + sx * 4;
                band[off] = rgb[0];
                band[off + 1] = rgb[1];
                band[off + 2] = rgb[2];
                band[off + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    };

    if workers <= 1 {
        fill_wash_band(&mut rgba, 0);
    } else {
        let rows_per = height.div_ceil(workers);
        std::thread::scope(|s| {
            for (ci, chunk) in rgba.chunks_mut(rows_per * width * 4).enumerate() {
                let y_start = ci * rows_per;
                s.spawn(move || fill_wash_band(chunk, y_start));
            }
        });
    }

    // 若开启生宣渗化，复用 4K 并行湿墨渗化引擎
    if bleed_radius_px > 0.5 {
        let (doc_w, doc_h) = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|d| (d.state().width, d.state().height))
            .unwrap_or((0, 0));
        let paper_type = resolve_paper_type(ctx, args, &layer_id)?
            .unwrap_or(super::tools_chinese_ink::PaperType::XuanRaw);
        let wet_cfg = super::tools_chinese_ink::WetInkConfig {
            _paper_type: paper_type,
            water: 0.78,
            bleed_radius_px,
            edge_darkening: 0.26,
            fiber_anisotropy: 0.65,
            core_preserve: 0.65,
            po_mo: super::tools_chinese_ink::PoMoMode::Auto,
            contain_in_wet_region: false,
            pomo_spread_px: 8.0,
        };
        let _ = apply_wet_ink_diffusion_rgba(
            &ctx.doc_id,
            &layer_id,
            doc_w,
            doc_h,
            &mut rgba,
            x0,
            y0,
            width,
            height,
            &wet_cfg,
            seed,
        );
    }

    let (rgba, cx0, cy0, cw, ch) = tight_crop_rgba_region(rgba, x0, y0, width, height);
    let blob = ctx.workspace.store().put(&rgba)?;
    let import_args = json!({
        "source": {
            "kind": "wash_region",
            "cloud_reserve": cloud_reserve,
            "pigment_mix": pigment_mix,
            "angle_deg": angle_rad.to_degrees(),
            "seed": seed,
        },
        "layer_id": layer_id,
        "bitmap": {
            "blob_hash": blob.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": cx0, "y": cy0, "w": cw, "h": ch},
        "preview": optional_bool(args, "preview").unwrap_or(false),
        "wait_for_render": optional_bool(args, "wait_for_render").unwrap_or(true),
    });
    let mut res = write_import_image(ctx, &import_args)?;
    res["wash_mode"] = json!(if cloud_reserve {
        "cloud_reserve"
    } else {
        "directional_wash"
    });
    res["region"] = json!({"x": cx0, "y": cy0, "w": cw, "h": ch});
    Ok(res)
}

// ---------------------------------------------------------------------------
// 5. 竖排题款排版（`draw_text` `direction="vertical_rl"` + `ink_bleed`）
// ---------------------------------------------------------------------------

pub(super) fn write_draw_vertical_text(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let data = args
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| err_detail!(InvalidArgument, "draw_text 竖排模式需要 data 对象"))?;
    let text = data
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err_detail!(InvalidArgument, "data.text 不能为空"))?;
    let origin_x = data
        .get("position")
        .and_then(|p| p.get("x").or_else(|| p.get(0)))
        .and_then(Value::as_f64)
        .or_else(|| data.get("x").and_then(Value::as_f64))
        .unwrap_or(120.0);
    let origin_y = data
        .get("position")
        .and_then(|p| p.get("y").or_else(|| p.get(1)))
        .and_then(Value::as_f64)
        .or_else(|| data.get("y").and_then(Value::as_f64))
        .unwrap_or(80.0);
    let size = data
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(28.0)
        .clamp(12.0, 256.0);
    let col_gap_mul = data
        .get("column_gap")
        .and_then(Value::as_f64)
        .unwrap_or(1.45)
        .clamp(1.0, 3.0);
    let ink_bleed = data
        .get("ink_bleed")
        .and_then(Value::as_f64)
        .unwrap_or(0.25)
        .clamp(0.0, 1.0);
    let rgb = parse_rgb_or_pigment(data.get("color"), [28, 30, 34]);

    let columns: Vec<Vec<char>> = text
        .split('\n')
        .map(|line| line.chars().collect::<Vec<_>>())
        .filter(|c| !c.is_empty())
        .collect();
    if columns.is_empty() {
        return Err(err_detail!(InvalidArgument, "data.text 不含有效字符"));
    }
    let max_chars = columns.iter().map(Vec::len).max().unwrap_or(1);
    let col_step = (size * col_gap_mul).ceil();
    let row_step = (size * 1.18).ceil();
    let pad = (size * 0.45).ceil().max(8.0);
    let total_w = (columns.len() as f64 * col_step + pad * 2.0).ceil() as u32;
    let total_h = (max_chars as f64 * row_step + pad * 2.0).ceil() as u32;

    let mut buf = yanshi_render::buffer::Buffer::new(0, 0, total_w, total_h);
    let color_f32 = [
        f32::from(rgb[0]) / 255.0,
        f32::from(rgb[1]) / 255.0,
        f32::from(rgb[2]) / 255.0,
        1.0,
    ];
    let full_cov = |_x: f64, _y: f64| 1.0_f32;

    // 传统国画题款：右起左行（第 0 列在最右侧，后续列依次向左）
    for (col_idx, chars) in columns.iter().enumerate() {
        let col_x = pad + (columns.len() - 1 - col_idx) as f64 * col_step;
        for (row_idx, &ch) in chars.iter().enumerate() {
            let mut s = [0u8; 4];
            let ch_str = ch.encode_utf8(&mut s);
            let cy = pad + row_idx as f64 * row_step;
            let _ = yanshi_render::font::draw_text_sized(
                &mut buf, ch_str, col_x, cy, size, color_f32, "left", col_step, &full_cov,
            );
        }
    }

    let mut rgba = buf.to_rgba8(None);
    // 叠加轻微宣纸渗墨与墨色起伏（消除生硬机打字感）
    if ink_bleed > 0.01 {
        let w = total_w as usize;
        let h = total_h as usize;
        let orig = rgba.clone();
        for y in 1..h.saturating_sub(1) {
            for x in 1..w.saturating_sub(1) {
                let off = (y * w + x) * 4;
                let a0_u8 = orig[off + 3];
                let nbr_sum = u16::from(orig[off - 4 + 3])
                    + u16::from(orig[off + 4 + 3])
                    + u16::from(orig[off - w * 4 + 3])
                    + u16::from(orig[off + w * 4 + 3]);
                if a0_u8 == 0 && nbr_sum == 0 {
                    continue;
                }
                let a0 = f64::from(a0_u8);
                let nbr = f64::from(nbr_sum) * 0.25;
                let n = value_noise_2d(x as f64 * 0.22, y as f64 * 0.22, 0x517C_9999);
                let out_a = (a0 * (0.86 + 0.14 * n) + nbr * ink_bleed * 0.35).clamp(0.0, 255.0);
                if out_a > 2.0 {
                    rgba[off] = rgb[0];
                    rgba[off + 1] = rgb[1];
                    rgba[off + 2] = rgb[2];
                    rgba[off + 3] = out_a.round() as u8;
                }
            }
        }
    }

    let x0 = (origin_x - f64::from(total_w) + pad).round() as i32;
    let y0 = (origin_y - pad).round() as i32;
    let (rgba, cx0, cy0, cw, ch) =
        tight_crop_rgba_region(rgba, x0, y0, total_w as usize, total_h as usize);
    let blob = ctx.workspace.store().put(&rgba)?;
    let import_args = json!({
        "source": {
            "kind": "draw_text_vertical_rl",
            "text": text,
            "size": size,
            "columns": columns.len(),
            "ink_bleed": ink_bleed,
        },
        "layer_id": layer_id,
        "bitmap": {
            "blob_hash": blob.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": cx0, "y": cy0, "w": cw, "h": ch},
        "preview": optional_bool(args, "preview").unwrap_or(false),
        "wait_for_render": optional_bool(args, "wait_for_render").unwrap_or(true),
    });
    let mut res = write_import_image(ctx, &import_args)?;
    res["direction"] = json!("vertical_rl");
    res["columns"] = json!(columns.len());
    Ok(res)
}

// ---------------------------------------------------------------------------
// 6. 程序化篆刻印章工具（`stamp_seal`）
// ---------------------------------------------------------------------------

pub(super) fn write_stamp_seal(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let text = require_str(args, "text")?;
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() || chars.len() > 6 {
        return Err(err_detail!(
            InvalidArgument,
            "stamp_seal 的 text 需包含 1..6 个汉字（如「偃师」「云山清趣」）"
        ));
    }
    let cx = args.get("x").and_then(Value::as_f64).unwrap_or(100.0);
    let cy = args.get("y").and_then(Value::as_f64).unwrap_or(100.0);
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(64.0)
        .clamp(24.0, 256.0);
    let style = optional_str(args, "style").unwrap_or_else(|| "baiwen".to_owned());
    let is_zhuwen = match style.trim().to_ascii_lowercase().as_str() {
        "zhuwen" | "朱文" | "阳文" => true,
        "baiwen" | "白文" | "阴文" => false,
        other => {
            return Err(err_detail!(
                InvalidArgument,
                format!(
                    "未知 seal style「{other}」⇒ 可用：baiwen（白文/阴文）/ zhuwen（朱文/阳文）"
                )
            ));
        }
    };
    let shape = optional_str(args, "shape").unwrap_or_else(|| "square".to_owned());
    let (w_px, h_px, is_oval) = match shape.trim().to_ascii_lowercase().as_str() {
        "square" | "方印" => (size.round() as usize, size.round() as usize, false),
        "oval" | "椭圆" | "引首章" => (
            (size * 0.62).round().max(20.0) as usize,
            size.round() as usize,
            true,
        ),
        "rect" | "长方" | "闲章" => (
            (size * 0.68).round().max(20.0) as usize,
            (size * 1.15).round() as usize,
            false,
        ),
        other => {
            return Err(err_detail!(
                InvalidArgument,
                format!("未知 seal shape「{other}」⇒ 可用：square（方印）/ oval（椭圆引首章）/ rect（长方闲章）")
            ));
        }
    };
    let seal_rgb = parse_rgb_or_pigment(args.get("color"), [184, 41, 30]); // 八宝印泥朱砂
    let carve_wear = args
        .get("carve_wear")
        .and_then(Value::as_f64)
        .unwrap_or(0.32)
        .clamp(0.0, 1.0);
    let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(88);

    // 1. 按传统右起竖排布局把汉字光栅化到字模缓冲
    let (cols, rows) = match chars.len() {
        1 => (1usize, 1usize),
        2 => (1, 2),
        3 => (1, 3),
        4 => (2, 2),
        5 | 6 => (2, 3),
        _ => (2, 3),
    };
    let border = (w_px.min(h_px) as f64 * 0.10).clamp(2.0, 8.0);
    let inner_w = (w_px as f64 - border * 2.0).max(8.0);
    let inner_h = (h_px as f64 - border * 2.0).max(8.0);
    let cell_w = inner_w / cols as f64;
    let cell_h = inner_h / rows as f64;
    let glyph_size = (cell_w.min(cell_h) * 0.86).clamp(10.0, 128.0);

    // V12.2-A：金石篆刻印字引擎——优先使用内置 9,574 字篆书骨架（含常用繁简映射），彻底消灭系统无衬线体与缺字问号「?」
    fn seal_trad_to_simp(c: char) -> char {
        match c {
            '師' => '师',
            '風' => '风',
            '雲' => '云',
            '書' => '书',
            '畫' => '画',
            '齋' => '斋',
            '閣' => '阁',
            '樓' => '楼',
            '軒' => '轩',
            '館' => '馆',
            '長' => '长',
            '壽' => '寿',
            '萬' => '万',
            '歲' => '岁',
            '龍' => '龙',
            '鳳' => '凤',
            '蘭' => '兰',
            '蓮' => '莲',
            '東' => '东',
            '華' => '华',
            '國' => '国',
            '學' => '学',
            '藝' => '艺',
            '園' => '园',
            '廬' => '庐',
            '漢' => '汉',
            '晉' => '晋',
            '齊' => '齐',
            '張' => '张',
            '趙' => '赵',
            '陳' => '陈',
            '劉' => '刘',
            '黃' => '黄',
            '吳' => '吴',
            '鄭' => '郑',
            '蘇' => '苏',
            '陸' => '陆',
            '葉' => '叶',
            '馬' => '马',
            '鳥' => '鸟',
            '魚' => '鱼',
            '無' => '无',
            '為' => '为',
            '樂' => '乐',
            '氣' => '气',
            '韻' => '韵',
            '筆' => '笔',
            '紙' => '纸',
            '硯' => '砚',
            '詩' => '诗',
            '詞' => '词',
            '賦' => '赋',
            '記' => '记',
            '銘' => '铭',
            '鑒' => '鉴',
            '賞' => '赏',
            '寶' => '宝',
            '覽' => '览',
            '審' => '审',
            '歸' => '归',
            '來' => '来',
            '去' => '去',
            '門' => '门',
            '間' => '间',
            '開' => '开',
            '關' => '关',
            '聽' => '听',
            '見' => '见',
            '觀' => '观',
            '靜' => '静',
            '禪' => '禅',
            '靈' => '灵',
            '飛' => '飞',
            '鳴' => '鸣',
            '鶴' => '鹤',
            '松' => '松',
            '楓' => '枫',
            '煙' => '烟',
            '波' => '波',
            '濤' => '涛',
            '溪' => '溪',
            '嶺' => '岭',
            '嶽' => '岳',
            '嶼' => '屿',
            '陽' => '阳',
            '陰' => '阴',
            '晴' => '晴',
            '曉' => '晓',
            '夢' => '梦',
            '懷' => '怀',
            '傳' => '传',
            '經' => '经',
            '緯' => '纬',
            '綠' => '绿',
            '紅' => '红',
            '藍' => '蓝',
            '銀' => '银',
            '鐵' => '铁',
            '銅' => '铜',
            _ => c,
        }
    }
    let mut glyph_alpha = vec![0.0f32; w_px * h_px];
    let mut fallback_buf: Option<yanshi_render::buffer::Buffer> = None;
    let full_cov = |_x: f64, _y: f64| 1.0_f32;
    for (idx, &ch) in chars.iter().enumerate() {
        let col = idx / rows;
        let row = idx % rows;
        // 印章同样右起左行、自上而下
        let draw_col = cols.saturating_sub(1).saturating_sub(col);
        let pad_x = cell_w * 0.10;
        let pad_y = cell_h * 0.10;
        let gx = border + draw_col as f64 * cell_w + pad_x;
        let gy = border + row as f64 * cell_h + pad_y;
        let gw = (cell_w - pad_x * 2.0).max(6.0);
        let gh = (cell_h - pad_y * 2.0).max(6.0);

        let resolved_ch = if yanshi_ink_physics::hanzi_skeleton::lookup_hanzi_record(ch).is_some() {
            Some(ch)
        } else {
            let simp = seal_trad_to_simp(ch);
            if simp != ch && yanshi_ink_physics::hanzi_skeleton::lookup_hanzi_record(simp).is_some()
            {
                Some(simp)
            } else {
                None
            }
        };

        let mut drew_zhuanshu = false;
        if let Some(zch) = resolved_ch {
            let mut s = [0u8; 4];
            let req = yanshi_ink_physics::hanzi_skeleton::PlanCalligraphyStrokesRequest {
                text: zch.encode_utf8(&mut s).to_string(),
                script: "zhuanshu".to_string(),
                master: Some("zhuanshu".to_string()),
                practice_mode: Some("slow_copy".to_string()),
                canvas_w: 128.0,
                canvas_h: 128.0,
                format: None,
                layout_mode: Some("horizontal_ltr".to_string()),
                char_size_px: Some(100.0),
                origin_x: Some(14.0),
                origin_y: Some(14.0),
                include_airborne: false,
                sample_step_px: Some(2.5),
                seed: seed ^ (idx as u64).wrapping_mul(0x9E37_79B9),
                colophon_text: None,
                colophon_script: None,
                enable_inter_char_qiansi: Some(false),
                blend_masters: None,
                dna_override: None,
                column_spacing_px: None,
                row_spacing_px: None,
                target_box: None,
                enable_intra_char_qiansi: Some(false),
                dip_every_n_chars: None,
                script_variant: None,
                material_override: None,
                harvested_radicals: Vec::new(),
                taming: None,
                rhythm: None,
            };
            let plan = yanshi_ink_physics::hanzi_skeleton::plan_calligraphy_strokes(&req);
            if let Some(pchar) = plan.characters.first() {
                let mut min_x = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let mut min_y = f32::INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                for st in &pchar.strokes {
                    for pt in &st.points {
                        min_x = min_x.min(pt.x);
                        max_x = max_x.max(pt.x);
                        min_y = min_y.min(pt.y);
                        max_y = max_y.max(pt.y);
                    }
                }
                if min_x.is_finite() && max_x > min_x + 1.0 && max_y > min_y + 1.0 {
                    // 印章满格法（撑满印格四周，秦汉印典型方正饱满感）
                    let span_x = (max_x - min_x).max(1.0) as f64;
                    let span_y = (max_y - min_y).max(1.0) as f64;
                    // 篆刻铁线统一粗细（白文略粗饱满、朱文略挺劲）
                    let stroke_r =
                        (gw.min(gh) * if is_zhuwen { 0.064 } else { 0.072 }).clamp(1.05, 4.2);
                    let map_pt = |px: f32, py: f32| -> (f64, f64) {
                        let nx = (px as f64 - min_x as f64) / span_x;
                        let ny = (py as f64 - min_y as f64) / span_y;
                        (
                            gx + stroke_r + nx * (gw - stroke_r * 2.0).max(2.0),
                            gy + stroke_r + ny * (gh - stroke_r * 2.0).max(2.0),
                        )
                    };
                    for st in &pchar.strokes {
                        for win in st.points.windows(2) {
                            let (ax, ay) = map_pt(win[0].x, win[0].y);
                            let (bx, by) = map_pt(win[1].x, win[1].y);
                            let bx0 = (ax.min(bx) - stroke_r - 1.5).floor().max(0.0) as usize;
                            let bx1 = (ax.max(bx) + stroke_r + 1.5)
                                .ceil()
                                .min((w_px.saturating_sub(1)) as f64)
                                as usize;
                            let by0 = (ay.min(by) - stroke_r - 1.5).floor().max(0.0) as usize;
                            let by1 = (ay.max(by) + stroke_r + 1.5)
                                .ceil()
                                .min((h_px.saturating_sub(1)) as f64)
                                as usize;
                            let dx = bx - ax;
                            let dy = by - ay;
                            let len2 = (dx * dx + dy * dy).max(1e-6);
                            for py in by0..=by1 {
                                let fy = py as f64 + 0.5;
                                for px in bx0..=bx1 {
                                    let fx = px as f64 + 0.5;
                                    let t =
                                        (((fx - ax) * dx + (fy - ay) * dy) / len2).clamp(0.0, 1.0);
                                    let dist =
                                        ((fx - (ax + t * dx)).hypot(fy - (ay + t * dy))) as f32;
                                    let cov =
                                        ((stroke_r as f32 + 0.65 - dist) / 1.15).clamp(0.0, 1.0);
                                    if cov > 0.0 {
                                        let slot = &mut glyph_alpha[py * w_px + px];
                                        if cov > *slot {
                                            *slot = cov;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    drew_zhuanshu = true;
                }
            }
        }
        if !drew_zhuanshu {
            let buf = fallback_buf.get_or_insert_with(|| {
                yanshi_render::buffer::Buffer::new(0, 0, w_px as u32, h_px as u32)
            });
            let fx = border + draw_col as f64 * cell_w + (cell_w - glyph_size) * 0.5;
            let fy = border + row as f64 * cell_h + (cell_h - glyph_size) * 0.5;
            let mut s = [0u8; 4];
            let _ = yanshi_render::font::draw_text_sized(
                buf,
                ch.encode_utf8(&mut s),
                fx,
                fy,
                glyph_size,
                [1.0, 1.0, 1.0, 1.0],
                "left",
                cell_w,
                &full_cov,
            );
        }
    }
    let fallback_rgba = fallback_buf.map(|b| b.to_rgba8(None));
    let mut glyph_rgba = vec![0u8; w_px * h_px * 4];
    for i in 0..(w_px * h_px) {
        let fa = fallback_rgba
            .as_ref()
            .map_or(0.0, |fb| f32::from(fb[i * 4 + 3]) / 255.0);
        let a = glyph_alpha[i].max(fa).clamp(0.0, 1.0);
        glyph_rgba[i * 4 + 3] = (a * 255.0).round() as u8;
    }

    // 2. 合成朱文 / 白文印面 + 金石残破边栏 + 宣纸印泥吃色肌理
    let mut rgba = vec![0u8; w_px * h_px * 4];
    let hw = w_px as f64 * 0.5;
    let hh = h_px as f64 * 0.5;
    let corner_r = (w_px.min(h_px) as f64 * 0.08).max(2.0);

    for y in 0..h_px {
        for x in 0..w_px {
            let fx = x as f64 + 0.5;
            let fy = y as f64 + 0.5;
            // 形状有符号距离（< 0 在印内）
            let sdf = if is_oval {
                let nx = (fx - hw) / hw.max(1.0);
                let ny = (fy - hh) / hh.max(1.0);
                ((nx * nx + ny * ny).sqrt() - 1.0) * hw.min(hh)
            } else {
                let qx = (fx - hw).abs() - (hw - corner_r);
                let qy = (fy - hh).abs() - (hh - corner_r);
                (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - corner_r
            };
            // 金石刀味：边缘轻微残破抖动
            let edge_chip =
                (value_noise_2d(fx * 0.24, fy * 0.24, seed ^ 0x1357) - 0.5) * carve_wear * 3.6;
            let sdf_worn = sdf + edge_chip;
            if sdf_worn > 0.5 {
                continue;
            }

            let off = (y * w_px + x) * 4;
            let glyph_cov = f64::from(glyph_rgba[off + 3]) / 255.0;
            let on_border = sdf_worn > -(border * 0.85);

            // 朱文：红框 + 红字；白文：红底镂空字
            let ink_mask = if is_zhuwen {
                if on_border {
                    1.0
                } else {
                    glyph_cov
                }
            } else {
                (1.0 - glyph_cov * 0.96).clamp(0.0, 1.0)
            };
            if ink_mask <= 0.04 {
                continue;
            }

            // 印泥宣纸吃色微粒（白点残破感）
            let grain = value_noise_2d(fx * 0.42, fy * 0.42, seed ^ 0x2468);
            let chip_hole = value_noise_2d(fx * 0.18, fy * 0.18, seed ^ 0x9988);
            if chip_hole < carve_wear * 0.22 && on_border {
                continue;
            }
            let a = (ink_mask * (0.82 + 0.18 * grain) * (1.0 - carve_wear * 0.16 * (1.0 - grain)))
                .clamp(0.0, 1.0);
            rgba[off] = seal_rgb[0];
            rgba[off + 1] = seal_rgb[1];
            rgba[off + 2] = seal_rgb[2];
            rgba[off + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    // V4.7：朱砂印泥在生宣纤维上的微油边毛细渗透（oil_bleed，默认 0.35，0.0 关闭）
    let oil_bleed = args
        .get("oil_bleed")
        .and_then(Value::as_f64)
        .unwrap_or(0.35)
        .clamp(0.0, 1.0);
    let pad = if oil_bleed > 0.01 { 5usize } else { 0usize };
    let out_w = w_px + pad * 2;
    let out_h = h_px + pad * 2;
    let final_rgba = if pad > 0 {
        let mut out = vec![0u8; out_w * out_h * 4];
        for y in 0..h_px {
            for x in 0..w_px {
                let src_off = (y * w_px + x) * 4;
                let dst_off = ((y + pad) * out_w + (x + pad)) * 4;
                out[dst_off..dst_off + 4].copy_from_slice(&rgba[src_off..src_off + 4]);
            }
        }
        let oil_rgb = [
            (f64::from(seal_rgb[0]) * 0.92 + 255.0 * 0.08).min(255.0) as u8,
            (f64::from(seal_rgb[1]) * 0.55 + 150.0 * 0.45).min(255.0) as u8,
            (f64::from(seal_rgb[2]) * 0.50 + 82.0 * 0.50).min(255.0) as u8,
        ];
        // V5.3 性能优化：1D 预计算衰减核 + 两趟可分离（水平→垂直）油边毛细扩张，消除 O(r²) 像素内 sqrt/powf
        let reach = 1.2 + oil_bleed * 3.0;
        let max_r = (1.5 + oil_bleed * 3.2).ceil() as isize;
        let w_lut: Vec<f64> = (0..=max_r as usize)
            .map(|d| {
                let df = d as f64;
                if df <= reach {
                    (1.0 - df / (reach + 0.35)).powf(1.65)
                } else {
                    0.0
                }
            })
            .collect();
        let mut h_infl = vec![0.0f64; out_w * out_h];
        for y in 0..h_px {
            let src_row = y * w_px;
            let dst_row = (y + pad) * out_w;
            for x in 0..out_w {
                let mut best = 0.0f64;
                for dx in -max_r..=max_r {
                    let sx = x as isize + dx - pad as isize;
                    if sx < 0 || sx >= w_px as isize {
                        continue;
                    }
                    let sa = f64::from(rgba[(src_row + sx as usize) * 4 + 3]) / 255.0;
                    if sa < 0.25 {
                        continue;
                    }
                    let v = sa * w_lut[dx.unsigned_abs()];
                    if v > best {
                        best = v;
                    }
                }
                h_infl[dst_row + x] = best;
            }
        }
        for y in 0..out_h {
            let dst_row = y * out_w;
            for x in 0..out_w {
                let dst_off = (dst_row + x) * 4;
                if out[dst_off + 3] > 20 {
                    continue;
                }
                let mut best_infl = 0.0f64;
                for dy in -max_r..=max_r {
                    let ny = y as isize + dy;
                    if ny < 0 || ny >= out_h as isize {
                        continue;
                    }
                    let hv = h_infl[ny as usize * out_w + x];
                    if hv > 0.0 {
                        let v = hv * w_lut[dy.unsigned_abs()];
                        if v > best_infl {
                            best_infl = v;
                        }
                    }
                }
                if best_infl > 0.03 {
                    let fiber =
                        value_noise_2d((x as f64) * 0.35, (y as f64) * 0.55, seed ^ 0x51a7_c1a0);
                    let oil_a = (best_infl * oil_bleed * (0.20 + 0.34 * fiber)).clamp(0.0, 0.38);
                    if oil_a > 0.015 {
                        out[dst_off] = oil_rgb[0];
                        out[dst_off + 1] = oil_rgb[1];
                        out[dst_off + 2] = oil_rgb[2];
                        out[dst_off + 3] = (oil_a * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
        out
    } else {
        rgba
    };

    // V6.0 半遮盖厚重朱砂印泥（opaque_cinnabar=true 时提升朱砂实色不透明度，盖压下方墨迹）
    let opaque_cinnabar = optional_bool(args, "opaque_cinnabar").unwrap_or(false);
    let mut final_rgba = final_rgba;
    if opaque_cinnabar {
        for px in final_rgba.chunks_exact_mut(4) {
            if px[3] > 120 {
                px[0] = px[0].saturating_add(10);
                px[3] = px[3].max(246);
            }
        }
    }

    let x0 = (cx - hw).round() as i32 - pad as i32;
    let y0 = (cy - hh).round() as i32 - pad as i32;
    let blob = ctx.workspace.store().put(&final_rgba)?;
    let import_args = json!({
        "source": {
            "kind": "stamp_seal",
            "text": text,
            "style": if is_zhuwen { "zhuwen" } else { "baiwen" },
            "shape": shape,
            "carve_wear": carve_wear,
            "oil_bleed": oil_bleed,
            "seed": seed,
        },
        "layer_id": layer_id,
        "bitmap": {
            "blob_hash": blob.to_string(),
            "size": final_rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": x0, "y": y0, "w": out_w, "h": out_h},
        "preview": optional_bool(args, "preview").unwrap_or(false),
        "wait_for_render": optional_bool(args, "wait_for_render").unwrap_or(true),
    });
    let mut res = write_import_image(ctx, &import_args)?;
    res["seal_style"] = json!(if is_zhuwen { "zhuwen" } else { "baiwen" });
    res["seal_shape"] = json!(shape);
    res["opaque_cinnabar"] = json!(opaque_cinnabar);
    res["region"] = json!({"x": x0, "y": y0, "w": w_px, "h": h_px});

    // V6.0 双印（朱白文引伴联钤）：自动在主印正下方留半印间距、反转朱白文并微偏 ±1.5° 手盖倾角
    if let Some(comp_text) = optional_str(args, "companion_text") {
        let comp_trim = comp_text.trim();
        if !comp_trim.is_empty() {
            let mut comp_args = args.clone();
            if let Some(map) = comp_args.as_object_mut() {
                map.remove("companion_text");
                map.insert("text".into(), json!(comp_trim));
                map.insert(
                    "style".into(),
                    json!(if is_zhuwen { "baiwen" } else { "zhuwen" }),
                );
                let gap_y = (h_px as f64) * 1.48;
                let jitter_x = (((seed ^ 0xA5A5_5A5A) % 5) as f64 - 2.0) * 0.6;
                map.insert("x".into(), json!(cx + jitter_x));
                map.insert("y".into(), json!(cy + gap_y));
                map.insert("seed".into(), json!(seed.wrapping_add(131)));
            }
            if let Ok(comp_res) = write_stamp_seal(ctx, &comp_args) {
                res["companion_seal"] = comp_res;
            }
        }
    }
    Ok(res)
}

// ---------------------------------------------------------------------------
// 7. 中式画幅装裱遮罩与「计白当黑」留白分析（`chinese_mount`）
// ---------------------------------------------------------------------------

pub(super) fn write_chinese_mount(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mode = optional_str(args, "mode").unwrap_or_else(|| "mount".to_owned());
    let (doc_w, doc_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width, d.state().height))
        .unwrap_or((0, 0));
    if doc_w == 0 || doc_h == 0 {
        return Err(err_detail!(PreconditionFailed, "当前文档尺寸无效"));
    }

    if mode.trim().eq_ignore_ascii_case("grid") {
        let grid_style_str =
            optional_str(args, "grid_style").unwrap_or_else(|| "zhusilan".to_owned());
        let grid_style =
            yanshi_ink_physics::rhythm::CalligraphyGridStyle::parse(Some(&grid_style_str))
                .unwrap_or(yanshi_ink_physics::rhythm::CalligraphyGridStyle::ZhuSiLan);
        let columns = args
            .get("columns")
            .and_then(Value::as_u64)
            .unwrap_or(6)
            .clamp(1, 32) as usize;
        let line_alpha = args
            .get("line_alpha")
            .and_then(Value::as_f64)
            .unwrap_or(0.72)
            .clamp(0.05, 1.0) as f32;
        let fmt_opt = if grid_style == yanshi_ink_physics::rhythm::CalligraphyGridStyle::FanGrid {
            Some("fan".to_string())
        } else {
            optional_str(args, "format")
        };
        let dummy_cols: Vec<String> = (0..columns).map(|_| "永和九年".to_string()).collect();
        let layout = yanshi_ink_physics::rhythm::layout_calligraphy_sheet(
            &yanshi_ink_physics::rhythm::CalligraphySheetRequest {
                canvas_w: doc_w as f32,
                canvas_h: doc_h as f32,
                columns_text: dummy_cols,
                style: "erwang".to_string(),
                margin: None,
                seed: 6100,
                format: fmt_opt,
                colophon_text: None,
                enable_grouping: false,
            },
        );
        let rgba = yanshi_ink_physics::rhythm::render_calligraphy_grid_rgba(
            doc_w, doc_h, &layout, grid_style, line_alpha,
        );
        let layer_id = optional_str(args, "layer_id").unwrap_or_else(|| "L_grid".to_owned());
        let exists = ctx
            .workspace
            .document(&ctx.doc_id)
            .is_some_and(|d| d.state().layer_alive(&layer_id));
        if !exists {
            let _ = write_create_layer(
                ctx,
                &json!({
                    "layer_id": layer_id,
                    "name": format!("书法界格({grid_style_str})"),
                }),
            )?;
        }
        let blob = ctx.workspace.store().put(&rgba)?;
        let import_args = json!({
            "source": {
                "kind": "calligraphy_grid",
                "grid_style": grid_style_str,
                "columns": columns,
                "line_alpha": line_alpha,
            },
            "layer_id": layer_id,
            "bitmap": {
                "blob_hash": blob.to_string(),
                "size": rgba.len(),
                "mime_type": "image/x-yanshi-raw",
            },
            "region": {"x": 0, "y": 0, "w": doc_w, "h": doc_h},
            "preview": optional_bool(args, "preview").unwrap_or(false),
            "wait_for_render": optional_bool(args, "wait_for_render").unwrap_or(true),
        });
        let mut res = write_import_image(ctx, &import_args)?;
        res["mode"] = json!("grid");
        res["grid_style"] = json!(grid_style_str);
        res["columns"] = json!(columns);
        return Ok(res);
    }

    if mode.trim().eq_ignore_ascii_case("analyze_whitespace") {
        let bbox = yanshi_core::Bbox::new(0.0, 0.0, f64::from(doc_w), f64::from(doc_h));
        let (rw, rh, canvas) = ctx.workspace.render_region_raw(&ctx.doc_id, bbox)?;
        let (w, h) = (rw as usize, rh as usize);
        let step = ((w.max(h)) / 256).max(1);
        let mut total = 0usize;
        let mut white_cnt = 0usize;
        let mut ink_mass_sum = 0.0_f64;
        let mut cx_sum = 0.0_f64;
        let mut cy_sum = 0.0_f64;
        let mut quad = [0.0_f64; 4]; // TL, TR, BL, BR

        let mut y = 0usize;
        while y < h {
            let mut x = 0usize;
            while x < w {
                let off = (y * w + x) * 4;
                let lum = 0.299 * f64::from(canvas[off])
                    + 0.587 * f64::from(canvas[off + 1])
                    + 0.114 * f64::from(canvas[off + 2]);
                let darkness = ((245.0 - lum) / 245.0).clamp(0.0, 1.0);
                total += 1;
                if lum >= 218.0 {
                    white_cnt += 1;
                }
                if darkness > 0.06 {
                    let nx = x as f64 / w.max(1) as f64;
                    let ny = y as f64 / h.max(1) as f64;
                    ink_mass_sum += darkness;
                    cx_sum += nx * darkness;
                    cy_sum += ny * darkness;
                    let qi = (if ny >= 0.5 { 2 } else { 0 }) + (if nx >= 0.5 { 1 } else { 0 });
                    quad[qi] += darkness;
                }
                x += step;
            }
            y += step;
        }
        let whitespace_ratio = if total > 0 {
            white_cnt as f64 / total as f64
        } else {
            1.0
        };
        let (cx, cy) = if ink_mass_sum > 1e-6 {
            (cx_sum / ink_mass_sum, cy_sum / ink_mass_sum)
        } else {
            (0.5, 0.5)
        };
        let q_total = quad.iter().sum::<f64>().max(1e-6);
        let advice = if whitespace_ratio < 0.28 {
            "画面偏满（留白不足 28%），建议适当留出云气/水面以符合「计白当黑」呼吸感"
        } else if whitespace_ratio > 0.78 {
            "留白偏大（>78%），可于虚处补题款、印章或远山淡墨平衡气脉"
        } else {
            "留白比例处于中国画经典区间（35%–68%），虚实相生得当"
        };
        return Ok(json!({
            "ok": true,
            "mode": "analyze_whitespace",
            "whitespace_ratio": (whitespace_ratio * 1000.0).round() / 1000.0,
            "ink_centroid": [(cx * 1000.0).round() / 1000.0, (cy * 1000.0).round() / 1000.0],
            "quadrant_ink_share": {
                "top_left": (quad[0] / q_total * 1000.0).round() / 1000.0,
                "top_right": (quad[1] / q_total * 1000.0).round() / 1000.0,
                "bottom_left": (quad[2] / q_total * 1000.0).round() / 1000.0,
                "bottom_right": (quad[3] / q_total * 1000.0).round() / 1000.0,
            },
            "advice": advice,
        }));
    }

    let format = optional_str(args, "format").unwrap_or_else(|| "tuanshan".to_owned());
    let border_rgb = parse_rgb_or_pigment(args.get("border_color"), [232, 222, 200]); // 仿古绫色
    let gold_line = [188u8, 158, 92]; // 细锦线
    let border_w = args
        .get("border_width")
        .and_then(Value::as_f64)
        .unwrap_or((f64::from(doc_w.min(doc_h)) * 0.06).clamp(12.0, 96.0));
    let layer_id = optional_str(args, "layer_id").unwrap_or_else(|| "L_mount".to_owned());

    // 若目标装裱层不存在，自动创建在最顶层
    let exists = ctx
        .workspace
        .document(&ctx.doc_id)
        .is_some_and(|d| d.state().layer_alive(&layer_id));
    if !exists {
        let _ = write_create_layer(
            ctx,
            &json!({
                "layer_id": layer_id,
                "name": format!("中式装裱({format})"),
            }),
        )?;
    }

    #[derive(Clone, Copy)]
    enum MountKind {
        Tuanshan {
            rad: f64,
        },
        Zheshan {
            pivot_x: f64,
            pivot_y: f64,
            r_outer: f64,
            r_inner: f64,
        },
        Rect {
            left: f64,
            right: f64,
            top: f64,
            bot: f64,
        },
    }

    let w = doc_w as usize;
    let h = doc_h as usize;
    let hw = w as f64 * 0.5;
    let hh = h as f64 * 0.5;
    let fmt_key = format.trim().to_ascii_lowercase();
    let mount_kind = match fmt_key.as_str() {
        "tuanshan" | "团扇" => MountKind::Tuanshan {
            rad: (hw.min(hh) - border_w).max(16.0),
        },
        "zheshan" | "折扇" => {
            let r_outer = (h as f64 * 1.08 - border_w * 0.5).max(32.0);
            MountKind::Zheshan {
                pivot_x: hw,
                pivot_y: h as f64 * 1.18,
                r_outer,
                r_inner: r_outer * 0.44,
            }
        }
        "lizhou" | "立轴" => MountKind::Rect {
            left: border_w * 0.85,
            right: w as f64 - border_w * 0.85,
            top: border_w * 1.8,
            bot: h as f64 - border_w * 1.4,
        },
        "doufang" | "斗方" => MountKind::Rect {
            left: border_w,
            right: w as f64 - border_w,
            top: border_w,
            bot: h as f64 - border_w,
        },
        "shoujuan" | "手卷" => MountKind::Rect {
            left: border_w * 1.6,
            right: w as f64 - border_w * 1.6,
            top: border_w,
            bot: h as f64 - border_w,
        },
        other => {
            return Err(err_detail!(
                InvalidArgument,
                format!("未知 chinese_mount format「{other}」⇒ 可用：tuanshan（团扇）/ zheshan（折扇）/ lizhou（立轴）/ doufang（斗方）/ shoujuan（手卷）")
            ));
        }
    };

    let mut rgba = vec![0u8; w * h * 4];
    let fx_sin: Vec<f64> = (0..w).map(|x| ((x as f64 + 0.5) * 0.9).sin()).collect();
    let fx_sin_ref: &[f64] = &fx_sin;
    let workers = if w * h >= 32_768 && h >= 16 {
        std::thread::available_parallelism()
            .map(|k| k.get().clamp(1, 8))
            .unwrap_or(1)
            .min((h / 16).max(1))
    } else {
        1
    };

    let fill_mount_band = |band: &mut [u8], y_start: usize| {
        let rows = band.len() / (w * 4);
        for local_y in 0..rows {
            let y = y_start + local_y;
            let fy = y as f64 + 0.5;
            let fy_sin = (fy * 0.9).sin();
            let row_off = local_y * w * 4;

            if let MountKind::Rect {
                left,
                right,
                top,
                bot,
            } = mount_kind
            {
                let in_y = fy >= top && fy <= bot;
                let in_y_trim = fy >= top - 3.0 && fy <= bot + 3.0;
                let skip_x0 = if in_y {
                    (left.ceil() as usize).min(w)
                } else {
                    w
                };
                let skip_x1 = if in_y {
                    (right.floor() as usize).min(w)
                } else {
                    w
                };
                for (x, &fx_s) in fx_sin_ref.iter().enumerate() {
                    if in_y && x >= skip_x0 && x < skip_x1 {
                        continue;
                    }
                    let fx = x as f64 + 0.5;
                    let inside = in_y && fx >= left && fx <= right;
                    if inside {
                        continue;
                    }
                    let on_trim = in_y_trim && fx >= left - 3.0 && fx <= right + 3.0;
                    let off = row_off + x * 4;
                    if on_trim {
                        band[off] = gold_line[0];
                        band[off + 1] = gold_line[1];
                        band[off + 2] = gold_line[2];
                        band[off + 3] = 255;
                    } else {
                        let silk = (fx_s + fy_sin) * 2.2;
                        rgba_write_px(
                            band,
                            off,
                            f64::from(border_rgb[0]) + silk,
                            f64::from(border_rgb[1]) + silk * 0.95,
                            f64::from(border_rgb[2]) + silk * 0.88,
                            255,
                        );
                    }
                }
                continue;
            }

            for (x, &fx_s) in fx_sin_ref.iter().enumerate() {
                let fx = x as f64 + 0.5;
                let (outside, on_trim) = match mount_kind {
                    MountKind::Tuanshan { rad } => {
                        let dx = fx - hw;
                        let dy = fy - hh;
                        let d = (dx * dx + dy * dy).sqrt() - rad;
                        (d > 0.0, d.abs() <= 2.5)
                    }
                    MountKind::Zheshan {
                        pivot_x,
                        pivot_y,
                        r_outer,
                        r_inner,
                    } => {
                        let dx = fx - pivot_x;
                        let dy = fy - pivot_y;
                        let dist = (dx * dx + dy * dy).sqrt();
                        let ang = dy.atan2(dx);
                        let spread = 1.02_f64;
                        let ang_diff = (ang + std::f64::consts::FRAC_PI_2).abs();
                        let in_arc = dist >= r_inner && dist <= r_outer && ang_diff <= spread;
                        let near_edge = (dist - r_outer).abs() <= 2.5
                            || (dist - r_inner).abs() <= 2.5
                            || (ang_diff - spread).abs() * dist <= 2.5;
                        (
                            !in_arc,
                            near_edge && dist >= r_inner - 2.5 && dist <= r_outer + 2.5,
                        )
                    }
                    MountKind::Rect { .. } => unreachable!(),
                };
                if on_trim {
                    let off = row_off + x * 4;
                    band[off] = gold_line[0];
                    band[off + 1] = gold_line[1];
                    band[off + 2] = gold_line[2];
                    band[off + 3] = 255;
                } else if outside {
                    let silk = (fx_s + fy_sin) * 2.2;
                    let off = row_off + x * 4;
                    rgba_write_px(
                        band,
                        off,
                        f64::from(border_rgb[0]) + silk,
                        f64::from(border_rgb[1]) + silk * 0.95,
                        f64::from(border_rgb[2]) + silk * 0.88,
                        255,
                    );
                }
            }
        }
    };

    if workers <= 1 {
        fill_mount_band(&mut rgba, 0);
    } else {
        let rows_per = h.div_ceil(workers);
        std::thread::scope(|s| {
            for (ci, chunk) in rgba.chunks_mut(rows_per * w * 4).enumerate() {
                let y_start = ci * rows_per;
                s.spawn(move || fill_mount_band(chunk, y_start));
            }
        });
    }

    let blob = ctx.workspace.store().put(&rgba)?;
    let import_args = json!({
        "source": {
            "kind": "chinese_mount",
            "format": format,
            "border_width": border_w,
        },
        "layer_id": layer_id,
        "bitmap": {
            "blob_hash": blob.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": 0, "y": 0, "w": w, "h": h},
        "preview": optional_bool(args, "preview").unwrap_or(false),
        "wait_for_render": optional_bool(args, "wait_for_render").unwrap_or(true),
    });
    let mut res = write_import_image(ctx, &import_args)?;
    res["format"] = json!(format);
    res["layer_id"] = json!(layer_id);
    Ok(res)
}

#[cfg(test)]
mod v83_noise_cache_tests {
    use super::*;

    #[test]
    fn row_and_cell_value_noise_match_reference_exactly() {
        let seed = 0xDEAD_BEEF_1234_5678u64;
        for &y in &[-13.7, -0.25, 0.0, 4.13, 128.9] {
            let mut rn = RowValueNoise::new(y, seed);
            let mut cn = CellValueNoise2D::new(seed);
            for ix in -20..120 {
                let x = ix as f64 * 0.173;
                let ref_v = value_noise_2d(x, y, seed);
                let row_v = rn.sample(x);
                let cell_v = cn.sample(x, y);
                assert!(
                    (ref_v - row_v).abs() < 1e-12,
                    "RowValueNoise mismatch at ({x},{y}): ref={ref_v}, row={row_v}"
                );
                assert!(
                    (ref_v - cell_v).abs() < 1e-12,
                    "CellValueNoise2D mismatch at ({x},{y}): ref={ref_v}, cell={cell_v}"
                );
            }
        }
    }
}
