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

#[inline]
fn srgb_u8_to_linear(v: u8) -> f64 {
    let s = f64::from(v) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb_u8(l: f64) -> u8 {
    let c = l.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Kubelka-Munk 反射率 K/S 光谱混色（`t=0` 返回 `c1`，`t=1` 返回 `c2`）。
///
/// 相比 sRGB 线性插值，花青 + 藤黄可自然混合出透亮「汁绿」而非发灰泥色。
#[inline]
pub(super) fn mix_kubelka_munk_srgb(c1: [u8; 3], c2: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    if t <= 1e-4 {
        return c1;
    }
    if t >= 1.0 - 1e-4 {
        return c2;
    }
    let mut out = [0u8; 3];
    for ch in 0..3 {
        let r1 = srgb_u8_to_linear(c1[ch]).clamp(0.002, 0.998);
        let r2 = srgb_u8_to_linear(c2[ch]).clamp(0.002, 0.998);
        let ks1 = (1.0 - r1) * (1.0 - r1) / (2.0 * r1);
        let ks2 = (1.0 - r2) * (1.0 - r2) / (2.0 * r2);
        let ks = ks1 * (1.0 - t) + ks2 * t;
        let r = (1.0 + ks - (ks * ks + 2.0 * ks).sqrt()).clamp(0.0, 1.0);
        out[ch] = linear_to_srgb_u8(r);
    }
    out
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
    let stroke_alpha: Vec<f32> = rgba
        .chunks_exact(4)
        .map(|p| f32::from(p[3]) / 255.0)
        .collect();

    let mut out = under_rgba[..n * 4].to_vec();
    let w_strength = water.clamp(0.25, 1.0) as f32;

    for sy in 0..height {
        let row = sy * width;
        for sx in 0..width {
            let idx = row + sx;
            let sa = stroke_alpha[idx];
            if sa <= 0.005 {
                continue;
            }
            let off = idx * 4;
            let wet = existing_wet[idx].max(if water_brush { 0.45 } else { 0.25 });
            let ua = f32::from(under_rgba[off + 3]) / 255.0;

            if is_water_push {
                // 计算局部笔触边缘梯度：高梯度处形成深色水线（撞水痕），内部冲淡推开底层浓墨
                let a_l = if sx > 0 { stroke_alpha[idx - 1] } else { 0.0 };
                let a_r = if sx + 1 < width {
                    stroke_alpha[idx + 1]
                } else {
                    0.0
                };
                let a_u = if sy > 0 {
                    stroke_alpha[idx - width]
                } else {
                    0.0
                };
                let a_d = if sy + 1 < height {
                    stroke_alpha[idx + width]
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
                    // 局部邻域平均（清水柔和推开底层墨色）
                    let mut sum_rgb = [0.0_f32; 3];
                    let mut sum_a = 0.0_f32;
                    let mut cnt = 0.0_f32;
                    let rad = 2isize;
                    for dy in -rad..=rad {
                        let ny = (sy as isize + dy).clamp(0, height as isize - 1) as usize;
                        for dx in -rad..=rad {
                            let nx = (sx as isize + dx).clamp(0, width as isize - 1) as usize;
                            let noff = (ny * width + nx) * 4;
                            let na = f32::from(under_rgba[noff + 3]) / 255.0;
                            sum_rgb[0] += f32::from(under_rgba[noff]) * na;
                            sum_rgb[1] += f32::from(under_rgba[noff + 1]) * na;
                            sum_rgb[2] += f32::from(under_rgba[noff + 2]) * na;
                            sum_a += na;
                            cnt += 1.0;
                        }
                    }
                    let avg_a = (sum_a / cnt).clamp(0.0, 1.0);
                    let avg_rgb = if sum_a > 1e-4 {
                        [
                            (sum_rgb[0] / sum_a).clamp(0.0, 255.0),
                            (sum_rgb[1] / sum_a).clamp(0.0, 255.0),
                            (sum_rgb[2] / sum_a).clamp(0.0, 255.0),
                        ]
                    } else {
                        [
                            f32::from(under_rgba[off]),
                            f32::from(under_rgba[off + 1]),
                            f32::from(under_rgba[off + 2]),
                        ]
                    };

                    // 中心冲淡系数（水破墨推开浓墨）
                    let push = (sa * w_strength * (0.45 + 0.45 * wet)).clamp(0.0, 0.85);
                    let lift = if water_brush {
                        0.28 * push * (1.0 - edge_grad * 0.7)
                    } else {
                        0.42 * push * (1.0 - edge_grad * 0.65)
                    };
                    // 边缘撞水痕加深（墨渣随水流在边缘沉积）
                    let ring_dark =
                        (edge_grad * w_strength * (0.45 + 0.35 * grain)).clamp(0.0, 0.55);

                    let mut r = avg_rgb[0] + (242.0 - avg_rgb[0]) * lift;
                    let mut g = avg_rgb[1] + (238.0 - avg_rgb[1]) * lift;
                    let mut b = avg_rgb[2] + (230.0 - avg_rgb[2]) * lift;
                    r *= 1.0 - ring_dark;
                    g *= 1.0 - ring_dark;
                    b *= 1.0 - ring_dark;

                    // 若非纯清水笔（如淡破浓），混入新笔的墨/色
                    if !water_brush {
                        let mix_t = (sa * 0.48).clamp(0.0, 0.65) as f64;
                        let base_u8 = [
                            r.round().clamp(0.0, 255.0) as u8,
                            g.round().clamp(0.0, 255.0) as u8,
                            b.round().clamp(0.0, 255.0) as u8,
                        ];
                        let top_u8 = [rgba[off], rgba[off + 1], rgba[off + 2]];
                        let mixed = if pigment_mix {
                            mix_kubelka_munk_srgb(base_u8, top_u8, mix_t)
                        } else {
                            [
                                (f64::from(base_u8[0]) * (1.0 - mix_t)
                                    + f64::from(top_u8[0]) * mix_t)
                                    .round() as u8,
                                (f64::from(base_u8[1]) * (1.0 - mix_t)
                                    + f64::from(top_u8[1]) * mix_t)
                                    .round() as u8,
                                (f64::from(base_u8[2]) * (1.0 - mix_t)
                                    + f64::from(top_u8[2]) * mix_t)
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
                    out[off] = r.round().clamp(0.0, 255.0) as u8;
                    out[off + 1] = g.round().clamp(0.0, 255.0) as u8;
                    out[off + 2] = b.round().clamp(0.0, 255.0) as u8;
                    out[off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                } else if !water_brush {
                    out[off..off + 4].copy_from_slice(&rgba[off..off + 4]);
                }
            } else if is_powder {
                // 撞粉（蛤粉/钛白在湿色中形成颗粒沉淀与柔和乳白过渡）
                let fleck = value_noise_2d(
                    f64::from(x0 + sx as i32) * 0.28,
                    f64::from(y0 + sy as i32) * 0.28,
                    seed ^ 0xF0F0_1234,
                ) as f32;
                let powder_cov =
                    (sa * (0.42 + 0.48 * fleck) * (0.55 + 0.45 * wet)).clamp(0.0, 0.92);
                let pr = f32::from(rgba[off]).max(232.0);
                let pg = f32::from(rgba[off + 1]).max(229.0);
                let pb = f32::from(rgba[off + 2]).max(222.0);
                if ua > 0.01 {
                    out[off] = (f32::from(under_rgba[off]) * (1.0 - powder_cov) + pr * powder_cov)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    out[off + 1] = (f32::from(under_rgba[off + 1]) * (1.0 - powder_cov)
                        + pg * powder_cov)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    out[off + 2] = (f32::from(under_rgba[off + 2]) * (1.0 - powder_cov)
                        + pb * powder_cov)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    out[off + 3] = (ua.max(powder_cov) * 255.0).round().clamp(0.0, 255.0) as u8;
                } else {
                    out[off] = pr as u8;
                    out[off + 1] = pg as u8;
                    out[off + 2] = pb as u8;
                    out[off + 3] = (powder_cov * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    rgba[..n * 4].copy_from_slice(&out);
    true
}

// ---------------------------------------------------------------------------
// 3. 程序化中式书画纸底（生宣皮纸、熟宣矾绢、仿古茶染、洒金宣、冷金笺）
// ---------------------------------------------------------------------------

/// 根据 `paper_substrate` 返回 `(推荐 paper_type, RGBA 位图)`。
pub(super) fn generate_chinese_paper_substrate_rgba(
    substrate: &str,
    width: u32,
    height: u32,
    seed: u64,
) -> Result<(&'static str, Vec<u8>)> {
    let w = width as usize;
    let h = height as usize;
    let mode = substrate.trim().to_ascii_lowercase();
    let (paper_type, base_rgb): (&'static str, [f64; 3]) = match mode.as_str() {
        "xuan_raw_fiber" | "生宣皮纸" | "生宣" => ("xuan_raw", [247.0, 243.0, 234.0]),
        "xuan_sized_silk" | "熟宣矾绢" | "矾绢" | "绢本" => {
            ("xuan_sized", [241.0, 234.0, 218.0])
        }
        "antique_tea" | "仿古茶染" | "仿古宣" | "茶染纸" => {
            ("xuan_semi", [228.0, 212.0, 184.0])
        }
        "gold_fleck" | "洒金宣" | "洒金" => ("xuan_semi", [245.0, 237.0, 218.0]),
        "cold_gold" | "冷金笺" => ("xuan_sized", [235.0, 224.0, 194.0]),
        other => {
            return Err(err_detail!(
                InvalidArgument,
                format!("未知 paper_substrate「{other}」⇒ 可用：xuan_raw_fiber（生宣皮纸）/ xuan_sized_silk（熟宣矾绢）/ antique_tea（仿古茶染）/ gold_fleck（洒金宣）/ cold_gold（冷金笺）")
            ));
        }
    };

    let mut rgba = vec![0u8; w * h * 4];
    let is_silk = matches!(
        mode.as_str(),
        "xuan_sized_silk" | "熟宣矾绢" | "矾绢" | "绢本"
    );
    let is_tea = matches!(
        mode.as_str(),
        "antique_tea" | "仿古茶染" | "仿古宣" | "茶染纸"
    );
    let is_gold = matches!(
        mode.as_str(),
        "gold_fleck" | "洒金宣" | "洒金" | "cold_gold" | "冷金笺"
    );
    let is_cold_gold = matches!(mode.as_str(), "cold_gold" | "冷金笺");

    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8))
        .unwrap_or(1)
        .min((h / 16).max(1));

    let fill_band = |band: &mut [u8], y_start: usize| {
        let rows = band.len() / (w * 4);
        for local_y in 0..rows {
            let y = y_start + local_y;
            let yf = y as f64;
            let row_off = local_y * w * 4;
            for x in 0..w {
                let xf = x as f64;
                let mut r = base_rgb[0];
                let mut g = base_rgb[1];
                let mut b = base_rgb[2];

                // 宣纸长纤维 / 绢本经纬纹
                if is_silk {
                    let warp = ((xf * 1.57).sin() * 0.5 + 0.5) * 4.2;
                    let weft = ((yf * 1.57).sin() * 0.5 + 0.5) * 4.2;
                    let fine = (value_noise_2d(xf * 0.12, yf * 0.12, seed ^ 0x31) - 0.5) * 5.0;
                    let delta = (warp + weft - 4.2) + fine;
                    r += delta;
                    g += delta * 0.96;
                    b += delta * 0.88;
                } else {
                    // 生宣/半熟宣：纵横交错树皮纤维 + 细腻帘纹
                    let fiber_h = value_noise_2d(xf * 0.035, yf * 0.24, seed ^ 0x11) - 0.5;
                    let fiber_v = value_noise_2d(xf * 0.22, yf * 0.04, seed ^ 0x22) - 0.5;
                    let fine = value_noise_2d(xf * 0.35, yf * 0.35, seed ^ 0x33) - 0.5;
                    let delta = fiber_h * 9.0 + fiber_v * 6.0 + fine * 4.0;
                    r += delta;
                    g += delta * 0.95;
                    b += delta * 0.86;
                }

                // 仿古茶染云状做旧色斑
                if is_tea {
                    let stain = value_noise_2d(xf * 0.008, yf * 0.008, seed ^ 0x44) - 0.5;
                    let vig_x = (xf / w.max(1) as f64 - 0.5).abs() * 2.0;
                    let vig_y = (yf / h.max(1) as f64 - 0.5).abs() * 2.0;
                    let edge_age = (vig_x.max(vig_y)).powi(2) * 14.0;
                    r += stain * 18.0 - edge_age * 0.7;
                    g += stain * 15.0 - edge_age * 0.9;
                    b += stain * 11.0 - edge_age * 1.1;
                }

                // 洒金宣 / 冷金笺金箔碎点
                if is_gold {
                    let cell = if is_cold_gold { 18 } else { 28 };
                    let cx = (x / cell) as i32;
                    let cy = (y / cell) as i32;
                    let hcell = hash_2d(cx, cy, seed ^ 0x7777);
                    let prob = if is_cold_gold { 0.22 } else { 0.14 };
                    if hcell < prob {
                        let lx = (x % cell) as f64;
                        let ly = (y % cell) as f64;
                        let fx = (0.2 + 0.6 * hash_2d(cx + 17, cy, seed ^ 0x7778)) * cell as f64;
                        let fy = (0.2 + 0.6 * hash_2d(cx, cy + 31, seed ^ 0x7779)) * cell as f64;
                        let rad = if is_cold_gold { 1.4 } else { 2.6 }
                            * (0.6 + 0.8 * hash_2d(cx, cy, seed ^ 0x777A));
                        let dx = (lx - fx).abs();
                        let dy = (ly - fy).abs();
                        if dx < rad && dy < rad * 0.85 {
                            let shimmer = 0.75 + 0.25 * hash_2d(x as i32, y as i32, seed ^ 0x777B);
                            r = r * 0.15 + 216.0 * shimmer * 0.85;
                            g = g * 0.15 + 178.0 * shimmer * 0.85;
                            b = b * 0.15 + 62.0 * shimmer * 0.85;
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
    let half_span = ((rw as f64 * dx.abs() + rh as f64 * dy.abs()) * 0.5).max(1.0);

    for sy in 0..height {
        let doc_y = f64::from(y0 + sy as i32);
        for sx in 0..width {
            let doc_x = f64::from(x0 + sx as i32);
            // 计算区域软遮罩（支持矩形与任意多边形）
            let mask = if let Some(ref pts) = polygon {
                if yanshi_render::geometry::point_in_polygon(doc_x, doc_y, pts) {
                    1.0
                } else {
                    0.0
                }
            } else {
                let ix = (doc_x - f64::from(rx)).min(f64::from(rx + rw as i32) - doc_x);
                let iy = (doc_y - f64::from(ry)).min(f64::from(ry + rh as i32) - doc_y);
                let d_edge = ix.min(iy);
                if d_edge <= 0.0 {
                    0.0
                } else {
                    (d_edge / feather).clamp(0.0, 1.0)
                }
            };
            if mask <= 0.0 {
                continue;
            }
            let proj = ((doc_x - cx) * dx + (doc_y - cy) * dy) / half_span;
            let t = (proj * 0.5 + 0.5).clamp(0.0, 1.0);
            let n_fiber = value_noise_2d(doc_x * 0.03, doc_y * 0.03, seed ^ 0xA1B2);
            let n_fine = value_noise_2d(doc_x * 0.14, doc_y * 0.14, seed ^ 0xC3D4);
            let t_mod = (t + (n_fiber - 0.5) * 0.18).clamp(0.0, 1.0);

            // 烘云托月模式：外缘浓染、中心自然留白托出云雾/明月
            let alpha_curve = if cloud_reserve {
                let nx = (doc_x - cx) / (rw as f64 * 0.5).max(1.0);
                let ny = (doc_y - cy) / (rh as f64 * 0.5).max(1.0);
                let rad = (nx * nx + ny * ny).sqrt();
                let cloud_hole = ((rad - 0.25 + (n_fiber - 0.5) * 0.25) / 0.55).clamp(0.0, 1.0);
                let outer_fade = (1.0 - ((rad - 0.72) / 0.35).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                cloud_hole * outer_fade * mask
            } else {
                // 传统分染/罩染：从浓到淡自然融于宣纸（尾端 alpha 归零）
                let fade = (1.0 - t_mod).powf(1.25);
                fade * mask
            };
            let a = (alpha_curve * opacity * (0.88 + 0.24 * n_fine)).clamp(0.0, 1.0);
            if a <= 0.004 {
                continue;
            }
            let rgb = if pigment_mix {
                mix_kubelka_munk_srgb(from_rgb, to_rgb, t_mod)
            } else {
                [
                    (f64::from(from_rgb[0]) * (1.0 - t_mod) + f64::from(to_rgb[0]) * t_mod).round()
                        as u8,
                    (f64::from(from_rgb[1]) * (1.0 - t_mod) + f64::from(to_rgb[1]) * t_mod).round()
                        as u8,
                    (f64::from(from_rgb[2]) * (1.0 - t_mod) + f64::from(to_rgb[2]) * t_mod).round()
                        as u8,
                ]
            };
            let off = (sy * width + sx) * 4;
            rgba[off] = rgb[0];
            rgba[off + 1] = rgb[1];
            rgba[off + 2] = rgb[2];
            rgba[off + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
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
            po_mo: super::tools_chinese_ink::PoMoMode::Auto,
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
                let a0 = f64::from(orig[off + 3]);
                let nbr = (f64::from(orig[off - 4 + 3])
                    + f64::from(orig[off + 4 + 3])
                    + f64::from(orig[off - w * 4 + 3])
                    + f64::from(orig[off + w * 4 + 3]))
                    * 0.25;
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

    let mut glyph_buf = yanshi_render::buffer::Buffer::new(0, 0, w_px as u32, h_px as u32);
    let full_cov = |_x: f64, _y: f64| 1.0_f32;
    for (idx, &ch) in chars.iter().enumerate() {
        let col = idx / rows;
        let row = idx % rows;
        // 印章同样右起左行、自上而下
        let draw_col = cols.saturating_sub(1).saturating_sub(col);
        let gx = border + draw_col as f64 * cell_w + (cell_w - glyph_size) * 0.5;
        let gy = border + row as f64 * cell_h + (cell_h - glyph_size) * 0.5;
        let mut s = [0u8; 4];
        let _ = yanshi_render::font::draw_text_sized(
            &mut glyph_buf,
            ch.encode_utf8(&mut s),
            gx,
            gy,
            glyph_size,
            [1.0, 1.0, 1.0, 1.0],
            "left",
            cell_w,
            &full_cov,
        );
    }
    let glyph_rgba = glyph_buf.to_rgba8(None);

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

    let x0 = (cx - hw).round() as i32;
    let y0 = (cy - hh).round() as i32;
    let blob = ctx.workspace.store().put(&rgba)?;
    let import_args = json!({
        "source": {
            "kind": "stamp_seal",
            "text": text,
            "style": if is_zhuwen { "zhuwen" } else { "baiwen" },
            "shape": shape,
            "carve_wear": carve_wear,
            "seed": seed,
        },
        "layer_id": layer_id,
        "bitmap": {
            "blob_hash": blob.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": x0, "y": y0, "w": w_px, "h": h_px},
        "preview": optional_bool(args, "preview").unwrap_or(false),
        "wait_for_render": optional_bool(args, "wait_for_render").unwrap_or(true),
    });
    let mut res = write_import_image(ctx, &import_args)?;
    res["seal_style"] = json!(if is_zhuwen { "zhuwen" } else { "baiwen" });
    res["seal_shape"] = json!(shape);
    res["region"] = json!({"x": x0, "y": y0, "w": w_px, "h": h_px});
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

    let w = doc_w as usize;
    let h = doc_h as usize;
    let mut rgba = vec![0u8; w * h * 4];
    let hw = w as f64 * 0.5;
    let hh = h as f64 * 0.5;
    let fmt_key = format.trim().to_ascii_lowercase();

    for y in 0..h {
        let fy = y as f64 + 0.5;
        for x in 0..w {
            let fx = x as f64 + 0.5;
            let (outside, on_trim) = match fmt_key.as_str() {
                "tuanshan" | "团扇" => {
                    let rad = (hw.min(hh) - border_w).max(16.0);
                    let d = (fx - hw).hypot(fy - hh) - rad;
                    (d > 0.0, d.abs() <= 2.5)
                }
                "zheshan" | "折扇" => {
                    let pivot_x = hw;
                    let pivot_y = h as f64 * 1.18;
                    let r_outer = (h as f64 * 1.08 - border_w * 0.5).max(32.0);
                    let r_inner = r_outer * 0.44;
                    let dx = fx - pivot_x;
                    let dy = fy - pivot_y;
                    let dist = dx.hypot(dy);
                    let ang = dy.atan2(dx); // 顶部约为 -PI/2
                    let spread = 1.02_f64; // 约 117° 折扇张角
                    let in_arc = dist >= r_inner
                        && dist <= r_outer
                        && (ang + std::f64::consts::FRAC_PI_2).abs() <= spread;
                    let near_edge = (dist - r_outer).abs() <= 2.5
                        || (dist - r_inner).abs() <= 2.5
                        || ((ang + std::f64::consts::FRAC_PI_2).abs() - spread).abs() * dist <= 2.5;
                    (
                        !in_arc,
                        near_edge && dist >= r_inner - 2.5 && dist <= r_outer + 2.5,
                    )
                }
                "lizhou" | "立轴" => {
                    let top = border_w * 1.8;
                    let bot = border_w * 1.4;
                    let side = border_w * 0.85;
                    let inside =
                        fx >= side && fx <= w as f64 - side && fy >= top && fy <= h as f64 - bot;
                    let trim = !inside
                        && fx >= side - 3.0
                        && fx <= w as f64 - side + 3.0
                        && fy >= top - 3.0
                        && fy <= h as f64 - bot + 3.0;
                    (!inside, trim)
                }
                "doufang" | "斗方" | "shoujuan" | "手卷" => {
                    let side = if matches!(fmt_key.as_str(), "shoujuan" | "手卷") {
                        border_w * 1.6
                    } else {
                        border_w
                    };
                    let top_bot = border_w;
                    let inside = fx >= side
                        && fx <= w as f64 - side
                        && fy >= top_bot
                        && fy <= h as f64 - top_bot;
                    let trim = !inside
                        && fx >= side - 3.0
                        && fx <= w as f64 - side + 3.0
                        && fy >= top_bot - 3.0
                        && fy <= h as f64 - top_bot + 3.0;
                    (!inside, trim)
                }
                other => {
                    return Err(err_detail!(
                        InvalidArgument,
                        format!("未知 chinese_mount format「{other}」⇒ 可用：tuanshan（团扇）/ zheshan（折扇）/ lizhou（立轴）/ doufang（斗方）/ shoujuan（手卷）")
                    ));
                }
            };
            if on_trim {
                let off = (y * w + x) * 4;
                rgba[off] = gold_line[0];
                rgba[off + 1] = gold_line[1];
                rgba[off + 2] = gold_line[2];
                rgba[off + 3] = 255;
            } else if outside {
                // 仿古绫缎细纹
                let silk = ((fx * 0.9).sin() + (fy * 0.9).sin()) * 2.2;
                let off = (y * w + x) * 4;
                rgba_write_px(
                    &mut rgba,
                    off,
                    f64::from(border_rgb[0]) + silk,
                    f64::from(border_rgb[1]) + silk * 0.95,
                    f64::from(border_rgb[2]) + silk * 0.88,
                    255,
                );
            }
        }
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
