//! 模块 1：3D 弹性笔毫束力学模型与非对称水滴/散锋接触面光栅化。
//!
//! 取代静态 2D 中心线裁剪：中锋、侧锋、藏锋、露锋、折笔方肩、转锋捻管与枯笔散锋分叉
//! 全部从 3D 笔毫受力形变与宣纸摩擦滞后中自然涌现，且天然满足单笔 max 缓冲不自黑。

use crate::pigment_alum::PigmentPhysicsSpec;
use crate::reservoir::BrushReservoirState;
use crate::tile_field::{
    grid_hash_2d, hash_to_unit_f32, smoothstep, splitmix64, value_noise_2d, PixelRect,
};
use crate::xuan_substrate::{dry_brush_grazing_mask, sample_paper_height, PaperSubstrateSpec};
use serde::{Deserialize, Serialize};

/// 笔毫物理参数（可按毛笔预设自动推断，或序列化写入 `.myb` 的 `bristle_3d` 段）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BristleProfile {
    /// 笔肚最大半径（px）。
    pub belly_radius_px: f32,
    /// 出锋长度（px，决定拖锋滞后与铺毫宽展）。
    pub length_px: f32,
    /// 弹性刚度 `0.0..=1.0`（狼毫 0.78，羊毫 0.35，兼毫 0.58）。
    pub stiffness: f32,
    /// 宣纸摩擦系数（生宣 0.65，熟宣 0.25）。
    pub friction: f32,
    /// 枯笔分叉阈值（含水低于此值且压力较大时分裂为子毫束）。
    pub split_threshold: f32,
    /// 散锋最大子毫束数（默认 3..7）。
    pub sub_tuft_count: u8,
}

impl BristleProfile {
    /// 按毛笔预设名和目标字号（`size_px`）构造 3D 笔毫物理参数。
    pub fn for_brush(brush_name: &str, size_px: f32) -> Self {
        let r = (size_px * 0.5).max(1.0);
        let lower = brush_name.to_ascii_lowercase();
        if lower.contains("yanghao") || lower.contains("baiyun") || lower.contains("wash") {
            Self {
                belly_radius_px: r,
                length_px: (r * 2.4).max(6.0),
                stiffness: 0.35,
                friction: 0.65,
                split_threshold: 0.36,
                sub_tuft_count: 5,
            }
        } else if lower.contains("langhao") || lower.contains("shufa") {
            Self {
                belly_radius_px: r,
                length_px: (r * 2.0).max(5.0),
                stiffness: 0.78,
                friction: 0.58,
                split_threshold: 0.30,
                sub_tuft_count: 4,
            }
        } else if lower.contains("gouxian") || lower.contains("yemao") || lower.contains("hair") {
            Self {
                belly_radius_px: r.min(6.0),
                length_px: (r * 1.8).max(4.0),
                stiffness: 0.86,
                friction: 0.45,
                split_threshold: 0.20,
                sub_tuft_count: 3,
            }
        } else if lower.contains("kubi") || lower.contains("feibai") || lower.contains("dry") {
            Self {
                belly_radius_px: r,
                length_px: (r * 2.2).max(6.0),
                stiffness: 0.68,
                friction: 0.72,
                split_threshold: 0.62,
                sub_tuft_count: 7,
            }
        } else {
            // 兼毫默认
            Self {
                belly_radius_px: r,
                length_px: (r * 2.1).max(5.0),
                stiffness: 0.58,
                friction: 0.62,
                split_threshold: 0.38,
                sub_tuft_count: 5,
            }
        }
    }
}

/// 沿笔画动态演进的 3D 笔毫状态。
#[derive(Clone, Debug)]
pub struct BristleState {
    pub root_pos: [f32; 3],
    pub tip_pos: [f32; 2],
    pub bend_vec: [f32; 2],
    pub flatten_ratio: f32,
    pub twist_rad: f32,
    pub split_factor: f32,
    pub corner_flare: f32,
}

/// 输入轨迹采样点（兼容 MCP `brush_stroke` 的 `points`）。
#[derive(Copy, Clone, Debug)]
pub struct StrokeSamplePoint {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub tilt_x: f32,
    pub tilt_y: f32,
    /// 可选显式像素宽度（`> 0` 时覆盖 `belly_radius_px * 2`）。
    pub width: Option<f32>,
}

/// 单笔局部物理沉积缓冲（天然满足 V3 P0-2 单笔 `max` 缓冲，起收笔/折角绝不自加深结块）。
#[derive(Clone, Debug)]
pub struct StrokeDepositBuffer {
    pub rect: PixelRect,
    pub water: Vec<f32>,
    pub pigment_mass: Vec<f32>,
    pub pigment_r: Vec<f32>,
    pub pigment_g: Vec<f32>,
    pub pigment_b: Vec<f32>,
    pub coverage: Vec<f32>,
    pub granulation: f32,
    pub diffusivity: f32,
    pub is_opaque_mineral: bool,
}

impl StrokeDepositBuffer {
    pub fn new(rect: PixelRect, pigment: &PigmentPhysicsSpec) -> Self {
        let len = rect.width() * rect.height();
        Self {
            rect,
            water: vec![0.0; len],
            pigment_mass: vec![0.0; len],
            pigment_r: vec![0.0; len],
            pigment_g: vec![0.0; len],
            pigment_b: vec![0.0; len],
            coverage: vec![0.0; len],
            granulation: pigment.granulation,
            diffusivity: pigment.diffusivity,
            is_opaque_mineral: pigment.is_opaque_mineral,
        }
    }
}

/// 起笔运笔语义（V4.2 ENH-2）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryStyle {
    #[default]
    Default,
    /// 藏锋逆入：起笔圆厚沉稳。
    CangFeng,
    /// 露锋切入：起笔尖锐明快。
    LuFeng,
}

impl EntryStyle {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("cang_feng" | "cangfeng" | "hidden" | "藏锋") => Self::CangFeng,
            Some("lu_feng" | "lufeng" | "exposed" | "露锋") => Self::LuFeng,
            _ => Self::Default,
        }
    }
}

/// 收笔运笔语义（V4.2 ENH-2）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitStyle {
    #[default]
    Default,
    /// 回锋收束：收笔圆润沉实。
    HuiFeng,
    /// 出锋甩尖：收笔凌厉如兰叶/虾须。
    ChuFeng,
}

impl ExitStyle {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("hui_feng" | "huifeng" | "return" | "回锋") => Self::HuiFeng,
            Some("chu_feng" | "chufeng" | "flick" | "出锋") => Self::ChuFeng,
            _ => Self::Default,
        }
    }
}

/// 侧锋一笔浓淡横向方向（统一 V3 `ink_load.direction` 与 V4 `bristle3d` 足迹）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InkLoadDirection {
    /// 自动：优先跟随笔毫自然侧锋/拖锋弯曲轴。
    #[default]
    Auto,
    /// 行笔左侧为浓墨锐利笔锋，右侧为淡墨羽化笔肚（与 V3 `ink_load.direction="left"` 符号一致）。
    Left,
    /// 行笔右侧为浓墨锐利笔锋，左侧为淡墨羽化笔肚（与 V3 `ink_load.direction="right"` 符号一致）。
    Right,
    /// 严格跟随压感笔倾角 `(tilt_x, tilt_y)`：倾角反侧为笔锋、倾角侧为笔肚。
    Tilt,
    /// 画布上方为浓墨笔锋，下方为淡墨羽化笔肚。
    Top,
    /// 画布下方为浓墨笔锋，上方为淡墨羽化笔肚。
    Bottom,
}

impl InkLoadDirection {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("left" | "左") => Self::Left,
            Some("right" | "右") => Self::Right,
            Some("tilt" | "侧锋" | "倾角") => Self::Tilt,
            Some("top" | "up" | "上") => Self::Top,
            Some("bottom" | "down" | "下") => Self::Bottom,
            _ => Self::Auto,
        }
    }
}

/// 3D 笔毫光栅化配置。
#[derive(Clone, Debug)]
pub struct BristleRasterConfig {
    pub profile: BristleProfile,
    pub pigment: PigmentPhysicsSpec,
    pub paper: PaperSubstrateSpec,
    pub seed: u64,
    pub canvas_w: u32,
    pub canvas_h: u32,
    /// 基础墨浓缩放 `0.05..=2.0`。
    pub ink_density: f32,
    /// 非对称笔肚羽化强度 `0.0..=1.0`。
    pub asymmetric_feather: f32,
    /// 起笔语义（藏锋/露锋）。
    pub entry_style: EntryStyle,
    /// 收笔语义（回锋/出锋）。
    pub exit_style: ExitStyle,
    /// 主动散锋开叉增强 `0.0..=1.0`（用于马鬃马尾、干皴飞白）。
    pub splay_boost: f32,
    /// 横向侧锋一笔浓淡方向（统一 V3 `ink_load.direction`）。
    pub ink_load_direction: InkLoadDirection,
}

/// 按 3D 弹性笔毫动力学沿轨迹光栅化出单笔独立 `StrokeDepositBuffer`，同时更新可选蓄墨器。
pub fn rasterize_stroke_buffer(
    points: &[StrokeSamplePoint],
    cfg: &BristleRasterConfig,
    reservoir: &mut BrushReservoirState,
) -> StrokeDepositBuffer {
    if points.is_empty() {
        return StrokeDepositBuffer::new(PixelRect::empty(), &cfg.pigment);
    }

    // 1. 估算紧致局部包围盒（按最大笔肚半径 + 拖锋铺毫余量）
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut max_r = cfg.profile.belly_radius_px;
    for pt in points {
        min_x = min_x.min(pt.x);
        min_y = min_y.min(pt.y);
        max_x = max_x.max(pt.x);
        max_y = max_y.max(pt.y);
        if let Some(w) = pt.width {
            max_r = max_r.max(w * 0.5);
        }
    }
    let pad = (max_r * 2.4 + cfg.profile.length_px * 0.75 + 6.0).ceil() as i32;
    let rect = PixelRect {
        x0: libm::floorf(min_x) as i32 - pad,
        y0: libm::floorf(min_y) as i32 - pad,
        x1: libm::ceilf(max_x) as i32 + pad,
        y1: libm::ceilf(max_y) as i32 + pad,
    }
    .clamp_to_canvas(cfg.canvas_w, cfg.canvas_h);

    let mut buf = StrokeDepositBuffer::new(rect, &cfg.pigment);
    if rect.is_empty() {
        return buf;
    }

    let p0 = points[0];
    let init_dir = if points.len() >= 2 {
        let dx = points[1].x - p0.x;
        let dy = points[1].y - p0.y;
        let d = (dx * dx + dy * dy).sqrt();
        if d > 1e-4 {
            [dx / d, dy / d]
        } else {
            [1.0, 0.0]
        }
    } else {
        [1.0, 0.0]
    };

    let total_stroke_len: f32 = points
        .windows(2)
        .map(|seg| {
            let dx = seg[1].x - seg[0].x;
            let dy = seg[1].y - seg[0].y;
            (dx * dx + dy * dy).sqrt()
        })
        .sum::<f32>()
        .max(1.0);

    // BUG-1 修复：初始 bend_vec 模长设为 0.6 沿 -init_dir，彻底消除首帧 90° 旋转耳垂畸变
    let mut state = BristleState {
        root_pos: [
            p0.x,
            p0.y,
            cfg.profile.length_px * (1.0 - libm::powf(p0.pressure.clamp(0.05, 1.0), 0.85)),
        ],
        tip_pos: [p0.x - init_dir[0] * 0.6, p0.y - init_dir[1] * 0.6],
        bend_vec: [-init_dir[0] * 0.6, -init_dir[1] * 0.6],
        flatten_ratio: 1.0,
        twist_rad: libm::atan2f(init_dir[1], init_dir[0]),
        split_factor: 0.0,
        corner_flare: 0.0,
    };

    let mut prev_dir = init_dir;
    let mut step_counter = 0u64;
    let mut travel_px = 0.0f32;
    let splay_boost = cfg.splay_boost.clamp(0.0, 1.0);

    let stamp_step = |pt: StrokeSamplePoint,
                      move_dir: [f32; 2],
                      step_len: f32,
                      turn_cos: f32,
                      cur_travel: f32,
                      st: &mut BristleState,
                      res: &mut BrushReservoirState,
                      out: &mut StrokeDepositBuffer| {
        let p = pt.pressure.clamp(0.04, 1.0);
        let l = cfg.profile.length_px.max(2.0);
        let stiff = cfg.profile.stiffness.clamp(0.05, 0.98);
        let r_base = pt
            .width
            .filter(|w| *w > 0.0)
            .map(|w| w * 0.5)
            .unwrap_or(cfg.profile.belly_radius_px)
            .max(0.6);

        // 1) 笔管高度 z、起收锋包络（ENH-2）与铺毫宽度 w_contact
        let z = l * (1.0 - libm::powf(p, 0.85));
        let w_factor = ((l - z) / l * (1.2 - 0.45 * stiff)).clamp(0.08, 1.0);
        let stroke_u = (cur_travel / total_stroke_len).clamp(0.0, 1.0);
        let entry_ramp = (0.5 * l).clamp(2.0, 12.0);
        let entry_env = smoothstep(0.0, entry_ramp, cur_travel);
        let style_width_mul = {
            let em = match cfg.entry_style {
                EntryStyle::LuFeng => {
                    0.34 + 0.66 * smoothstep(0.0, (0.45 * l).max(4.0), cur_travel)
                }
                EntryStyle::CangFeng => 0.88 + 0.12 * entry_env,
                EntryStyle::Default => 1.0,
            };
            let xm = match cfg.exit_style {
                ExitStyle::ChuFeng => {
                    let tail = smoothstep(0.72, 1.0, stroke_u);
                    1.0 - 0.90 * tail
                }
                ExitStyle::HuiFeng => {
                    let tail = smoothstep(0.84, 1.0, stroke_u);
                    1.0 - 0.25 * tail
                }
                ExitStyle::Default => 1.0,
            };
            (em * xm).clamp(0.08, 1.05)
        };
        // V4.3 1:1 FWHM 笔宽标定：抵消柔边衰减与比尔-朗伯光学展宽，使 width=20px 实测 FWHM 严格落在 18–22px
        let w_contact = if pt.width.is_some() {
            (r_base * 1.02 * style_width_mul).max(0.55)
        } else {
            (r_base * w_factor * 1.06 * style_width_mul).max(0.55)
        };

        // 2) 拖锋摩擦滞后与拐角急转方折
        let max_bend =
            ((l - z) * (0.45 + 0.55 * (1.0 - stiff)) * (0.5 + 0.5 * cfg.profile.friction))
                .clamp(0.5, l * 0.85);
        st.root_pos = [pt.x, pt.y, z];
        let lag_x = st.tip_pos[0] - pt.x;
        let lag_y = st.tip_pos[1] - pt.y;
        let lag_len = (lag_x * lag_x + lag_y * lag_y).sqrt();
        if lag_len > max_bend && lag_len > 1e-5 {
            let pull = (lag_len - max_bend) / lag_len;
            st.tip_pos[0] -= lag_x * pull;
            st.tip_pos[1] -= lag_y * pull;
        }
        // 转角大于 35°（cos < 0.819）触发方折顿笔压扁，随后在 0.4 * L 行程内平滑回正
        if turn_cos < 0.819 {
            let turn_strength = ((0.819 - turn_cos) / 1.819).clamp(0.0, 1.0);
            st.corner_flare = st.corner_flare.max(turn_strength * (0.65 + 0.35 * p));
        } else if step_len > 0.0 {
            let decay = libm::expf(-step_len / (0.4 * l).max(2.0));
            st.corner_flare *= decay;
        }

        // 结合 tilt_x / tilt_y 与拖锋向量计算侧锋弯曲向量
        let tilt_scale = w_contact * (0.85 + 0.65 * (1.0 - stiff));
        let target_bend_x = (st.tip_pos[0] - pt.x) + pt.tilt_x * tilt_scale;
        let target_bend_y = (st.tip_pos[1] - pt.y) + pt.tilt_y * tilt_scale;
        let blend_b = (step_len / (0.35 * l).max(1.5)).clamp(0.18, 0.75);
        st.bend_vec[0] += (target_bend_x - st.bend_vec[0]) * blend_b;
        st.bend_vec[1] += (target_bend_y - st.bend_vec[1]) * blend_b;

        let bend_mag = (st.bend_vec[0] * st.bend_vec[0] + st.bend_vec[1] * st.bend_vec[1]).sqrt();
        let tilt_mag = (pt.tilt_x * pt.tilt_x + pt.tilt_y * pt.tilt_y)
            .sqrt()
            .min(1.0);
        // BUG-1 修复：起笔前 min(12, 0.5*L) 行程平滑铺毫（入纸—铺毫），出锋收尖同步衰减侧锋展宽
        let exit_att = if cfg.exit_style == ExitStyle::ChuFeng {
            1.0 - smoothstep(0.72, 1.0, stroke_u)
        } else {
            1.0
        };
        let raw_flatten =
            (1.0 + p * (1.0 - stiff) * 1.65 + tilt_mag * 1.15 + st.corner_flare * 0.65)
                .clamp(1.0, 3.8);
        st.flatten_ratio = 1.0 + (raw_flatten - 1.0) * entry_env * exit_att;
        st.twist_rad = libm::atan2f(move_dir[1], move_dir[0]);

        // 3) 蓄墨消耗
        let (tip_ink, belly_ink, water_load) =
            res.deplete_step(step_len, w_contact * 2.0, cfg.paper.absorb_rate);

        // 4) 散锋分叉度（低含水 + 高压力，叠加 splay_boost 主动控制）
        let dry_deficit = (cfg.profile.split_threshold - water_load).max(0.0)
            / cfg.profile.split_threshold.max(0.05);
        st.split_factor = (dry_deficit * (0.45 + 0.55 * p) + splay_boost * 0.85).clamp(0.0, 1.0);

        // 5) 局部坐标系：主轴 u 沿笔肚弯曲/侧锋方向；回退方向保持与 -move_dir 连续一致（杜绝 90° 突变）
        let (ux, uy) = if bend_mag > 0.25 {
            (st.bend_vec[0] / bend_mag, st.bend_vec[1] / bend_mag)
        } else {
            (-move_dir[0], -move_dir[1])
        };
        let (vx, vy) = (-uy, ux);

        // 笔锋半轴与笔肚展宽半轴（标定后杜绝铺毫把 20px 笔触撑大 1.35–1.5x）
        let r_minor = w_contact.max(0.55);
        let major_gain = if pt.width.is_some() {
            ((st.flatten_ratio - 1.0) * 0.14).min(0.18)
        } else {
            ((st.flatten_ratio - 1.0) * 0.22).min(0.32)
        };
        let r_major = (w_contact * (1.0 + major_gain)).max(r_minor);
        let max_ext = (r_major.max(r_minor) + 2.0).ceil() as i32;

        let cx = pt.x + st.bend_vec[0] * 0.18;
        let cy = pt.y + st.bend_vec[1] * 0.18;

        let bx0 = (libm::floorf(cx) as i32 - max_ext).max(out.rect.x0);
        let by0 = (libm::floorf(cy) as i32 - max_ext).max(out.rect.y0);
        let bx1 = (libm::ceilf(cx) as i32 + max_ext).min(out.rect.x1);
        let by1 = (libm::ceilf(cy) as i32 + max_ext).min(out.rect.y1);
        if bx0 >= bx1 || by0 >= by1 {
            return;
        }

        let tip_rgb = [
            res.tip_rgb[0] as f32 * (1.0 / 255.0),
            res.tip_rgb[1] as f32 * (1.0 / 255.0),
            res.tip_rgb[2] as f32 * (1.0 / 255.0),
        ];
        let belly_rgb = [
            res.belly_rgb[0] as f32 * (1.0 / 255.0),
            res.belly_rgb[1] as f32 * (1.0 / 255.0),
            res.belly_rgb[2] as f32 * (1.0 / 255.0),
        ];

        let tufts = if st.split_factor > 0.12 || splay_boost > 0.15 {
            let base_t = cfg.profile.sub_tuft_count.clamp(3, 7);
            let extra = if splay_boost > 0.35 { 1 } else { 0 };
            (base_t + extra).min(8) as usize
        } else {
            1
        };
        // 预计算当前步各子毫束沿行笔切向缓慢漂移的连续槽沟参数（BUG-3：丝状拉丝而非椒盐噪点）
        let mut tuft_drift = [0.0f32; 8];
        let mut tuft_widths = [0.65f32; 8];
        if tufts > 1 {
            let travel_slow = cur_travel * 0.011;
            for ti in 0..tufts {
                let n_pos =
                    value_noise_2d(ti as f32 * 1.73 + 0.5, travel_slow, cfg.seed ^ 0x41C6_4E6D);
                let n_w = value_noise_2d(
                    ti as f32 * 2.31 + 7.1,
                    travel_slow * 0.75,
                    cfg.seed ^ 0x6073_9B25,
                );
                tuft_drift[ti] = (n_pos - 0.5) * 0.32;
                let h_tuft = hash_to_unit_f32(splitmix64(
                    cfg.seed ^ ((ti as u64).wrapping_mul(0x9E37_79B9)),
                ));
                tuft_widths[ti] = (0.38 + 0.34 * h_tuft + 0.22 * (n_w - 0.5)).clamp(0.24, 0.88);
            }
        }
        // 笔毫法向（用于横向连续子毫束坐标，沿行笔切向拉出长条飞白）
        let (nx_m, ny_m) = (-move_dir[1], move_dir[0]);
        let inv_lat = 1.0 / r_minor.max(0.6);

        let rw = out.rect.width();
        let inv_major = 1.0 / r_major.max(0.5);
        let inv_minor = 1.0 / r_minor.max(0.5);
        let feather = cfg.asymmetric_feather.clamp(0.0, 1.0);
        // 方折时采用近似超椭圆轮廓，产出书法硬朗方肩
        let squareness = st.corner_flare.clamp(0.0, 1.0);

        for py in by0..by1 {
            let dy = py as f32 + 0.5 - cy;
            let row_off = (py - out.rect.y0) as usize * rw;
            for px in bx0..bx1 {
                let dx = px as f32 + 0.5 - cx;
                // 投影到笔毫局部坐标：u_n ∈ [-1, 1]（负端=笔锋锐端，正端=笔肚拖尾端）
                let u_n = (dx * ux + dy * uy) * inv_major;
                let v_n = (dx * vx + dy * vy) * inv_minor;

                // 非对称水滴轮廓：笔锋前端（u_n < 0）收尖、笔肚后端（u_n > 0）宽平
                let v_scale = if u_n < 0.0 {
                    1.0 / (1.0 + 0.45 * u_n).max(0.35)
                } else {
                    1.0 / (1.0 + 0.15 * u_n)
                };
                let vs = v_n * v_scale;

                let dist = if squareness > 0.15 {
                    let e2 = u_n * u_n + vs * vs;
                    let e4 = (u_n * u_n) * (u_n * u_n) + (vs * vs) * (vs * vs);
                    let d2 = e2.sqrt();
                    let d4 = e4.sqrt().sqrt();
                    d2 + (d4 - d2) * (squareness * 0.72)
                } else {
                    (u_n * u_n + vs * vs).sqrt()
                };

                if dist >= 1.04 {
                    continue;
                }

                // 统一 V3 ink_load 横向侧锋一笔浓淡与 V4 3D 笔毫足迹
                let lat_n = ((dx * nx_m + dy * ny_m) * inv_lat).clamp(-1.0, 1.0);
                let side_t = match cfg.ink_load_direction {
                    InkLoadDirection::Auto => ((u_n + 1.0) * 0.5).clamp(0.0, 1.0),
                    InkLoadDirection::Left => ((lat_n + 1.0) * 0.5).clamp(0.0, 1.0),
                    InkLoadDirection::Right => ((1.0 - lat_n) * 0.5).clamp(0.0, 1.0),
                    InkLoadDirection::Tilt => {
                        if tilt_mag > 0.05 {
                            let inv_tm = 1.0 / tilt_mag;
                            let proj =
                                (dx * pt.tilt_x * inv_tm + dy * pt.tilt_y * inv_tm) * inv_lat;
                            ((proj + 1.0) * 0.5).clamp(0.0, 1.0)
                        } else {
                            ((u_n + 1.0) * 0.5).clamp(0.0, 1.0)
                        }
                    }
                    InkLoadDirection::Top => ((dy * inv_lat + 1.0) * 0.5).clamp(0.0, 1.0),
                    InkLoadDirection::Bottom => ((-dy * inv_lat + 1.0) * 0.5).clamp(0.0, 1.0),
                };

                // 非对称边缘软度：笔锋侧锐利（0.07），笔肚侧按 asymmetric_feather 柔和羽化
                // 叠加微量确定性亚像素抖动（BUG-4a），消除大面积平滑晕染中的同心椭圆阶梯环
                let edge_soft = 0.07 + side_t * (0.14 + 0.44 * feather);
                let dither = (grid_hash_2d(px, py, cfg.seed ^ 0xD174_E201) - 0.5) * 0.016;
                let mut cov = (((1.00 - dist) / edge_soft.max(0.06)) + dither).clamp(0.0, 1.0);
                if cov <= 1e-4 {
                    continue;
                }

                // BUG-3 + V4.3 枯笔飞白凌厉露白纸：低含水/高 split_factor 时沟槽彻底切穿至 0.0（纯白宣纸露底）
                let is_dry_zone = water_load * 0.72 + p * 0.48 < 0.78;
                if tufts > 1 || is_dry_zone {
                    let dryness = if is_dry_zone {
                        ((0.78 - (water_load * 0.72 + p * 0.48)) / 0.78).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let split_drive = st.split_factor.max(dryness * 0.90);
                    if split_drive > 0.05 {
                        let eff_tufts = if tufts > 1 {
                            tufts
                        } else {
                            cfg.profile.sub_tuft_count.clamp(4, 6) as usize
                        };
                        let tuft_coord = ((lat_n + 1.0) * 0.5 * eff_tufts as f32)
                            .clamp(0.0, eff_tufts as f32 - 0.001);
                        let tuft_idx = tuft_coord as usize;
                        let drift = if tufts > 1 { tuft_drift[tuft_idx] } else { 0.0 };
                        let base_tw = if tufts > 1 {
                            tuft_widths[tuft_idx]
                        } else {
                            0.54
                        };
                        // 越枯笔毫束越收窄，沟槽自然拉宽露出清晰白纸通道
                        let eff_tw = (base_tw * (1.0 - 0.42 * split_drive)).clamp(0.14, 0.76);
                        let local_f =
                            ((tuft_coord - tuft_idx as f32 - 0.5 + drift).abs() * 2.0).min(1.0);
                        let groove_mask =
                            smoothstep(eff_tw + 0.12, (eff_tw - 0.12).max(0.0), local_f);

                        let paper_mask = if is_dry_zone {
                            let paper_h = sample_paper_height(px, py, &cfg.paper, cfg.seed);
                            dry_brush_grazing_mask(water_load, p, paper_h, cfg.paper.roughness_amp)
                        } else {
                            1.0
                        };
                        let groove_depth = smoothstep(0.10, 0.55, split_drive);
                        let paper_cut = if is_dry_zone {
                            smoothstep(0.16, 0.70, paper_mask)
                        } else {
                            1.0
                        };
                        let strand = groove_mask * (0.70 + 0.30 * paper_cut);
                        let kept = (1.0 - groove_depth * (1.0 - strand)).clamp(0.0, 1.0);
                        // 沟槽深切直接归零露纯白宣纸，避免中灰夹浅灰的发闷感
                        let sharp_kept = if groove_depth > 0.42 && kept < 0.28 {
                            0.0
                        } else {
                            kept
                        };
                        cov *= sharp_kept;
                        if cov <= 1e-4 {
                            continue;
                        }
                    }
                }

                // ENH-3：真「色墨同蘸」笔锋→笔肚 + 笔尖→笔尾 二维双色透明渐变
                let lateral_mix = side_t * side_t * (3.0 - 2.0 * side_t);
                let color_mix = (lateral_mix * 0.72 + stroke_u * 0.28).clamp(0.0, 1.0);
                // 笔锋核心段保留高浓 tip_ink，笔肚平滑过渡至 belly_ink（支撑 BUG-2 焦墨上限）
                let ink_grad = tip_ink + (belly_ink - tip_ink) * lateral_mix;
                let col_r = tip_rgb[0] + (belly_rgb[0] - tip_rgb[0]) * color_mix;
                let col_g = tip_rgb[1] + (belly_rgb[1] - tip_rgb[1]) * color_mix;
                let col_b = tip_rgb[2] + (belly_rgb[2] - tip_rgb[2]) * color_mix;

                let mass = cov * ink_grad * cfg.ink_density.clamp(0.05, 2.5);
                let water = cov * water_load * (0.45 + 0.55 * side_t);

                let idx = row_off + (px - out.rect.x0) as usize;
                // 单笔 max-alpha 语义：同一笔内重叠 dab 取最大覆盖与最大墨量，绝不自加深结块！
                if cov > out.coverage[idx] {
                    out.coverage[idx] = cov;
                }
                if water > out.water[idx] {
                    out.water[idx] = water;
                }
                if mass > out.pigment_mass[idx] {
                    out.pigment_mass[idx] = mass;
                    out.pigment_r[idx] = col_r;
                    out.pigment_g[idx] = col_g;
                    out.pigment_b[idx] = col_b;
                }
            }
        }
    };

    if points.len() == 1 {
        stamp_step(p0, init_dir, 0.0, 1.0, 0.0, &mut state, reservoir, &mut buf);
        return buf;
    }

    for seg in points.windows(2) {
        let a = seg[0];
        let b = seg[1];
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let seg_len = (dx * dx + dy * dy).sqrt();
        let cur_dir = if seg_len > 1e-4 {
            [dx / seg_len, dy / seg_len]
        } else {
            prev_dir
        };
        let turn_cos = (prev_dir[0] * cur_dir[0] + prev_dir[1] * cur_dir[1]).clamp(-1.0, 1.0);
        let r_ref = a
            .width
            .map(|w| w * 0.5)
            .unwrap_or(cfg.profile.belly_radius_px);
        // BUG-4a：步进上限锁在 2.5px 内，消除宽笔晕染（如石青）同心椭圆阶梯环
        let ds = (r_ref * 0.14).clamp(0.75, 2.5);
        let steps = (libm::ceilf(seg_len / ds) as usize).max(1);
        let sub_len = seg_len / steps as f32;

        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let pt = StrokeSamplePoint {
                x: a.x + dx * t,
                y: a.y + dy * t,
                pressure: a.pressure + (b.pressure - a.pressure) * t,
                tilt_x: a.tilt_x + (b.tilt_x - a.tilt_x) * t,
                tilt_y: a.tilt_y + (b.tilt_y - a.tilt_y) * t,
                width: match (a.width, b.width) {
                    (Some(wa), Some(wb)) => Some(wa + (wb - wa) * t),
                    (Some(w), None) | (None, Some(w)) => Some(w),
                    (None, None) => None,
                },
            };
            let tc = if s == 0 { turn_cos } else { 1.0 };
            stamp_step(
                pt, cur_dir, sub_len, tc, travel_px, &mut state, reservoir, &mut buf,
            );
            travel_px += sub_len;
            step_counter = step_counter.wrapping_add(1);
        }
        prev_dir = cur_dir;
    }
    // 落笔终点补齐最后一帧
    let last = *points.last().unwrap();
    stamp_step(
        last, prev_dir, 0.0, 1.0, travel_px, &mut state, reservoir, &mut buf,
    );
    let _ = step_counter;
    buf
}
