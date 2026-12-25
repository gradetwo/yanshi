//! 真迹图片逆向运笔拟合引擎（Analysis-by-Synthesis）：
//! 输入真迹图像 RGBA 缓冲区与对应释文，完成：
//! 1. 2D 积分图局部光照/纸折痕归一化 + 碑拓自动反相 + 朱砂印章剔除 + 连通域去噪
//! 2. 竖排/横排自动切字（列行投影 + 偏旁合并 + 弱噪列过滤）
//! 3. 9,574 汉字骨架先验热启动 + EDT 墨脊吸附 + 中轴细化/共线缝合/端头延伸双拓扑择优
//! 4. 超快双环迭代拟合：
//!    - 外环（整帖级）：64×64 粗筛 + 128×128 真实物理精校，辨识笔类/含水量/墨浓/笔宽/干笔锐度
//!    - 内环（单字级并行）：O(AABB) 逐笔增量图层缓存 + 目标 EDT 距离势场引导 + 全局仿射/微旋转 +
//!      单笔刚性/旋转/笔宽校准 + 7 节点 B 样条位置与逐点压感曲线 + 端头延伸 + 冗余剪枝 + 残差补笔
//!    - 终校（物理闭环）：真实 `InkPhysicsWorld` 对齐后材料复校与高清物理渲染
//! 5. 聚合导出 6-DoF 轨迹 JSON、提取 `MasterStyleDNA` + `MaterialRig`，并生成视觉对比图。

use serde::{Deserialize, Serialize};

use crate::bristle3d::{CornerStyle, EdgeMode, EntryStyle, ExitStyle, TipSide};
pub use crate::hanzi_skeleton::HarvestedRadicalPrototype;
use crate::hanzi_skeleton::{
    lookup_hanzi_record, plan_calligraphy_strokes, resolve_master_style_dna,
    snap_plan_to_ink_ridge, ConnectionStyle, MasterStyleDNA, MaterialRig,
    PlanCalligraphyStrokesRequest, PlannedStroke, PlannedStrokePoint, StrokeKind, StructureKind,
};
use crate::tile_field::PixelRect;
use crate::xuan_substrate::XuanPaperKind;
use crate::{InkPhysicsWorld, InkStrokeRequest, StrokeSamplePoint};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

/// 拟合任务配置。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FitCalligraphyConfig {
    /// 书体：`kaishu` | `xingshu` | `caoshu` | `lishu` | `zhuanshu`
    pub script: String,
    /// 可选初始名家风格先验
    pub master_hint: Option<String>,
    /// 排版方向：`vertical_rtl`（默认）| `horizontal_ltr` | `horizontal_rtl` | `single_char`
    pub layout_mode: String,
    /// 繁简锁定：`auto` | `traditional` | `simplified`
    pub script_variant: String,
    /// 内环拟合工作分辨率（默认 128，平衡速度与细节）
    pub work_size_px: u32,
    /// 内环逐笔坐标下降轮数（默认 3）
    pub inner_passes: usize,
    /// 随机种子
    pub seed: u64,
    /// 自动多分辨率金字塔（当 `work_size_px >= 256` 时先在 `128×128` 收敛，再上采样至全分辨率做局部 ROI 精修；默认开启）
    #[serde(default = "default_enable_multires_pyramid")]
    pub enable_multires_pyramid: bool,
}

fn default_enable_multires_pyramid() -> bool {
    true
}

impl Default for FitCalligraphyConfig {
    fn default() -> Self {
        Self {
            script: "xingshu".into(),
            master_hint: None,
            layout_mode: "vertical_rtl".into(),
            script_variant: "auto".into(),
            work_size_px: 128,
            inner_passes: 3,
            seed: 2026,
            enable_multires_pyramid: true,
        }
    }
}

/// 自动切字包围盒（原图像素坐标）。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct CharCropBox {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub col: usize,
    pub row: usize,
}

/// 原图裁切框到等比居中工作画布的仿射映射（`callig-ir/2.0` 保比例几何基石）。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SourceToWorkAffine {
    pub crop_x: f32,
    pub crop_y: f32,
    pub crop_w: f32,
    pub crop_h: f32,
    pub scale: f32,
    pub pad_x: f32,
    pub pad_y: f32,
    pub scaled_w: f32,
    pub scaled_h: f32,
    pub work_size: u32,
    pub aspect_source: f32,
}

impl Default for SourceToWorkAffine {
    fn default() -> Self {
        Self {
            crop_x: 0.0,
            crop_y: 0.0,
            crop_w: 128.0,
            crop_h: 128.0,
            scale: 1.0,
            pad_x: 0.0,
            pad_y: 0.0,
            scaled_w: 128.0,
            scaled_h: 128.0,
            work_size: 128,
            aspect_source: 1.0,
        }
    }
}

impl SourceToWorkAffine {
    pub fn from_crop(crop: CharCropBox, work_size: u32) -> Self {
        Self::from_crop_with_margin(crop, work_size, 0.0)
    }

    /// 带可选四周安全留白比例（`margin_ratio` ∈ `[0.0, 0.20]`）的等比仿射映射。
    /// 对像素级紧框裁切（如 `--crop-manifest` 中的瘦高字）启用 `0.08` 留白，防止触边去噪误删或笔锋截断。
    pub fn from_crop_with_margin(crop: CharCropBox, work_size: u32, margin_ratio: f32) -> Self {
        let cw = (crop.w.max(1)) as f32;
        let ch = (crop.h.max(1)) as f32;
        let ws = work_size.max(1) as f32;
        let m = margin_ratio.clamp(0.0, 0.20);
        let usable = (ws * (1.0 - 2.0 * m)).max(1.0);
        let scale = usable / cw.max(ch);
        let scaled_w = (cw * scale).clamp(1.0, usable);
        let scaled_h = (ch * scale).clamp(1.0, usable);
        let pad_x = (ws - scaled_w) * 0.5;
        let pad_y = (ws - scaled_h) * 0.5;
        Self {
            crop_x: crop.x as f32,
            crop_y: crop.y as f32,
            crop_w: cw,
            crop_h: ch,
            scale,
            pad_x,
            pad_y,
            scaled_w,
            scaled_h,
            work_size,
            aspect_source: cw / ch,
        }
    }

    #[inline]
    pub fn source_to_work(&self, sx: f32, sy: f32) -> (f32, f32) {
        (
            (sx - self.crop_x) * self.scale + self.pad_x,
            (sy - self.crop_y) * self.scale + self.pad_y,
        )
    }

    #[inline]
    pub fn work_to_source(&self, wx: f32, wy: f32) -> (f32, f32) {
        let inv_s = 1.0 / self.scale.max(1e-6);
        (
            (wx - self.pad_x) * inv_s + self.crop_x,
            (wy - self.pad_y) * inv_s + self.crop_y,
        )
    }
}

/// 预处理后的连续墨韵图像（去纸底、局部光照归一化、去朱砂印章）。
#[derive(Clone, Debug)]
pub struct PreprocessedPlate {
    pub width: u32,
    pub height: u32,
    pub paper_rgb: [u8; 3],
    /// 是否自动识别为黑底白字碑拓本并完成极性反相
    pub is_rubbing_inverted: bool,
    /// 连续吸光度 `0.0`（纸白）..`1.0`（浓墨）
    pub ink_map: Vec<f32>,
    /// 剔除印章红后的干净灰度 RGBA（供 `snap_plan_to_ink_ridge` 和可视化对比使用）
    pub clean_rgba: Vec<u8>,
    pub seal_pixels_removed: usize,
}

/// 图像侧物理先验统计（用于工具参数热启动与边缘水晕损失）。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct InkImageStats {
    pub coverage_ratio: f32,
    pub mean_ink: f32,
    /// 淡灰水晕像素（0.08..0.38）与深墨核心（>0.55）的比值，直接反映含水量与渗化程度
    pub halo_to_core_ratio: f32,
    /// 笔画核心内部露白飞白率
    pub feibai_ratio: f32,
}

/// 拟合出的整帖工具材料参数。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FittedMaterialParams {
    pub brush_name: String,
    pub paper_kind: String,
    pub water_load: f32,
    pub dry_edge_crispness: f32,
    pub ink_floor_luma: f32,
    pub tip_ink: f32,
    pub belly_ink: f32,
    pub size_scale: f32,
    /// 连续弹性刚度 $\kappa_s \in [0.15, 0.95]$（可选，向后兼容 2.0）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stiffness: Option<f32>,
    /// 连续笔锋回弹速率 $\rho_{\text{reb}} \in [0.20, 0.98]$
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebound_speed: Option<f32>,
    /// 连续散锋开叉阈值 $\theta_{\text{split}} \in [0.18, 0.65]$
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_threshold: Option<f32>,
    /// 连续蓄水容量倍率 $\mu_w \in [0.55, 1.85]$
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_capacity_mul: Option<f32>,
    /// 连续锋颖锐度 $\sigma_{\text{tip}} \in [0.30, 0.98]$
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_sharpness: Option<f32>,
    /// 连续耗墨衰减倍率 $\delta_{\text{dep}} \in [0.05, 1.50]$
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depletion_scale: Option<f32>,
}

impl Default for FittedMaterialParams {
    fn default() -> Self {
        Self {
            brush_name: "maobi-jianhao".into(),
            paper_kind: "xuan_raw".into(),
            water_load: 0.44,
            dry_edge_crispness: 0.35,
            ink_floor_luma: 0.08,
            tip_ink: 0.90,
            belly_ink: 0.72,
            size_scale: 1.0,
            stiffness: None,
            rebound_speed: None,
            split_threshold: None,
            water_capacity_mul: None,
            tip_sharpness: None,
            depletion_scale: None,
        }
    }
}

/// 复合损失分项。
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct FitLossMetrics {
    pub total_loss: f32,
    pub l1_fine: f32,
    pub l1_coarse: f32,
    pub soft_iou: f32,
    pub halo_diff: f32,
    pub smooth_reg: f32,
}

/// 单字拟合结果（含完整 6-DoF 轨迹与收敛指标）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FittedCharResult {
    pub ch: String,
    /// 拓扑先验来源：`"skeleton_prior"`（标准汉字骨架）或 `"ink_medial_axis"`（墨迹中轴细化追踪，用于狂草/异体）
    pub topology_source: String,
    /// 大类骨架先验的期望笔画数（0 表示未知，不触发笔画数校验）。
    #[serde(default)]
    pub expected_strokes: usize,
    pub crop_box: CharCropBox,
    #[serde(default)]
    pub source_to_work: SourceToWorkAffine,
    pub target_stats: InkImageStats,
    pub warm_start_metrics: FitLossMetrics,
    pub post_material_metrics: FitLossMetrics,
    pub final_metrics: FitLossMetrics,
    pub iterations: usize,
    pub strokes: Vec<PlannedStroke>,
    /// 供视觉对比图使用：目标裁切灰度图（work_size × work_size）
    #[serde(skip)]
    pub target_work_ink: Vec<f32>,
    /// 热启动渲染灰度图
    #[serde(skip)]
    pub warm_work_ink: Vec<f32>,
    /// 最终拟合渲染灰度图
    #[serde(skip)]
    pub final_work_ink: Vec<f32>,
}

/// 整幅真迹拟合总报告。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FitPlateResult {
    pub text: String,
    pub script: String,
    pub work_size_px: u32,
    pub seal_pixels_removed: usize,
    pub paper_rgb: [u8; 3],
    pub is_rubbing_inverted: bool,
    pub fitted_material: FittedMaterialParams,
    pub extracted_material_rig: MaterialRig,
    pub extracted_dna: MasterStyleDNA,
    pub mean_initial_loss: f32,
    pub mean_final_loss: f32,
    pub mean_final_iou: f32,
    pub mean_final_l1: f32,
    pub outer_evaluations: usize,
    pub total_inner_iterations: usize,
    pub elapsed_ms: u64,
    /// 拟合反推的主导毛笔刀口切角（度，0..180；无显著切锋时为 None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fitted_nib_angle_deg: Option<f32>,
    /// 拟合反推的平均笔锋扁平度（0.35..0.85；无显著切锋时为 None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fitted_nib_ar: Option<f32>,
    /// 拟合反推的侧锋倾倒笔画占比（0.0..1.0）
    #[serde(default)]
    pub side_brush_ratio: f32,
    /// 从高置信度拟合字中自动收割的子字偏旁原型库（可直接传入 `PlanCalligraphyStrokesRequest::harvested_radicals`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harvested_radicals: Vec<HarvestedRadicalPrototype>,
    pub characters: Vec<FittedCharResult>,
}

pub mod banded_linalg;
mod harvest;
mod loss;
pub mod sdf_target;
pub use loss::eval_stroke_surrogate_loss_and_grad;
mod optimizer;
pub use optimizer::detect_compound_stroke_corners;
mod preprocess;
mod segment;
#[cfg(test)]
mod tests;
mod topology;

pub use harvest::{
    harvest_radical_prototypes, merge_fit_plate_results, merge_harvested_radicals,
    render_fit_comparison_sheet, MergedFontProfile,
};
pub use loss::{compute_ink_image_stats, compute_internal_white_ratio, evaluate_fit_loss};
pub(crate) use loss::{render_strokes_to_ink_map, render_strokes_to_ink_map_ex};
pub use preprocess::{
    crop_and_resample_ink_aspect_preserving, preprocess_calligraphy_plate,
    preprocess_calligraphy_plate_for_layout,
};
pub use segment::segment_plate_characters;

use loss::*;
use optimizer::*;
use preprocess::*;
use topology::*;

/// 主入口：对真迹图执行完整「局部光照归一化去底去印 → 切字 → 双拓扑热启动 → 粗到细外环材料 → 增量内环 3D 轨迹精修 & 残差补笔 → 物理终校 → 提炼 DNA」。
pub fn fit_calligraphy_plate(
    rgba: &[u8],
    width: u32,
    height: u32,
    text: &str,
    cfg: &FitCalligraphyConfig,
) -> FitPlateResult {
    fit_calligraphy_plate_with_manifest(rgba, width, height, text, cfg, None)
}

/// 主入口（支持外部 `CropManifest` 精确单字裁切框输入，跳过自动切字以提高复杂碑帖鲁棒性）。
/// 当 `work_size_px >= 256` 且 `enable_multires_pyramid == true` 时，自动执行 `128 → work_size_px` 多分辨率金字塔：
/// 先在 `128×128` 完成热启动/多假设拓扑/外环材料/内环轨迹收敛，再将收敛笔画等比上采样至全分辨率做零回退局部 ROI 精修。
pub fn fit_calligraphy_plate_with_manifest(
    rgba: &[u8],
    width: u32,
    height: u32,
    text: &str,
    cfg: &FitCalligraphyConfig,
    crop_manifest: Option<&crate::callig_fit_ir::CropManifest>,
) -> FitPlateResult {
    let t0 = std::time::Instant::now();
    let work_size = cfg.work_size_px.clamp(64, 512);
    let plate = preprocess_calligraphy_plate_for_layout(rgba, width, height, &cfg.layout_mode);

    if work_size >= 256 && cfg.enable_multires_pyramid {
        let coarse_cfg = FitCalligraphyConfig {
            work_size_px: 128,
            enable_multires_pyramid: false,
            ..cfg.clone()
        };
        let mut res = fit_calligraphy_plate_with_plate(
            &plate,
            width,
            height,
            text,
            &coarse_cfg,
            crop_manifest,
        );
        if !res.characters.is_empty() {
            let scale = work_size as f32 / res.work_size_px.max(1) as f32;
            let ws = work_size as usize;
            // 每笔 brush_size_px 与半宽已在粗分辨率拟合末尾吸收 size_scale，高分辨率阶段严格使用 size_scale = 1.0，防止二次膨胀
            let unit_mat = FittedMaterialParams {
                size_scale: 1.0,
                ..res.fitted_material.clone()
            };
            let hi_steps = if work_size >= 512 { 4usize } else { 8usize };
            let empty_constraints = crate::callig_fit_ir::AgentConstraints::default();

            let refine_hi = |(idx, mut fc): (usize, FittedCharResult)| -> FittedCharResult {
                let (target_hi, _rgba_hi, affine_hi) =
                    crop_and_resample_ink_aspect_preserving(&plate, fc.crop_box, work_size);
                let stats_hi = compute_ink_image_stats(&target_hi, ws);
                let upscaled_strokes = rescale_strokes(&fc.strokes, scale);
                fc.strokes = upscaled_strokes;
                fc.source_to_work = affine_hi;
                fc.target_stats = stats_hi;
                fc.target_work_ink = target_hi;

                let seed = cfg.seed + idx as u64;
                let warm_hi_ink =
                    render_strokes_to_ink_map(&fc.strokes, &unit_mat, work_size, seed);
                let warm_hi_m =
                    evaluate_fit_loss(&warm_hi_ink, &fc.target_work_ink, stats_hi, ws, 0.0);
                fc.warm_work_ink = warm_hi_ink.clone();
                fc.post_material_metrics = warm_hi_m;
                fc.final_work_ink = warm_hi_ink;
                fc.final_metrics = warm_hi_m;

                // 高分辨率 EDT 限宽法线截宽校准（严格零回退 + 留白孔隙守卫）
                if !fc.strokes.is_empty() {
                    let (cmask, holes) =
                        compute_internal_white_counter_mask(&fc.target_work_ink, ws);
                    let base_clog = if holes > 0 {
                        compute_counter_clog_ratio(&fc.final_work_ink, &cmask)
                    } else {
                        0.0
                    };
                    let mut cal_strokes = fc.strokes.clone();
                    calibrate_stroke_normal_widths(&mut cal_strokes, &fc.target_work_ink, ws);
                    let cal_ink =
                        render_strokes_to_ink_map(&cal_strokes, &unit_mat, work_size, seed);
                    let cal_m = evaluate_fit_loss(&cal_ink, &fc.target_work_ink, stats_hi, ws, 0.0);
                    let cal_clog = if holes > 0 {
                        compute_counter_clog_ratio(&cal_ink, &cmask)
                    } else {
                        0.0
                    };
                    if cal_m.total_loss + 1e-4 < fc.final_metrics.total_loss
                        && cal_m.soft_iou >= fc.final_metrics.soft_iou - 0.002
                        && cal_clog <= base_clog + 0.03
                    {
                        fc.strokes = cal_strokes;
                        fc.final_work_ink = cal_ink;
                        fc.final_metrics = cal_m;
                    }
                }

                // 仅在有提升空间或含极细游丝（半宽 < 0.022 em）时执行高分辨率局部 ROI 精修（严格使用 unit_mat 且带零回退护栏）
                let hairline_thresh_px = 0.022_f32 * work_size as f32;
                let has_hairline = fc.strokes.iter().any(|st| {
                    let mean_hw = if !st.points.is_empty() {
                        st.points
                            .iter()
                            .map(|p| {
                                let wl = p.width_left.unwrap_or(st.brush_size_px * 0.5);
                                let wr = p.width_right.unwrap_or(st.brush_size_px * 0.5);
                                0.5 * (wl + wr)
                            })
                            .sum::<f32>()
                            / st.points.len() as f32
                    } else {
                        st.brush_size_px * 0.5
                    };
                    mean_hw < hairline_thresh_px
                });
                if (warm_hi_m.soft_iou < 0.96 || has_hairline) && !fc.strokes.is_empty() {
                    let backup_strokes = fc.strokes.clone();
                    let backup_ink = fc.final_work_ink.clone();
                    let backup_m = fc.final_metrics;
                    let out = crate::callig_fit_refine::refine_glyph_roi(
                        &mut fc,
                        &unit_mat,
                        work_size,
                        seed,
                        &empty_constraints,
                        None,
                        hi_steps,
                    );
                    if out.improved
                        && (fc.final_metrics.total_loss > backup_m.total_loss + 1e-4
                            || fc.final_metrics.soft_iou + 0.005 < backup_m.soft_iou)
                    {
                        fc.strokes = backup_strokes;
                        fc.final_work_ink = backup_ink;
                        fc.final_metrics = backup_m;
                    }
                }

                // 高分辨率导出前总墨量与留白孔隙守卫
                enforce_ink_mass_and_counter_guard(
                    &mut fc.strokes,
                    &mut fc.final_work_ink,
                    &mut fc.final_metrics,
                    &fc.target_work_ink,
                    stats_hi,
                    &unit_mat,
                    work_size,
                    seed,
                );
                // 高分辨率系统性笔画膨胀校正
                correct_systematic_width_bias(
                    &mut fc.strokes,
                    &mut fc.final_work_ink,
                    &mut fc.final_metrics,
                    &fc.target_work_ink,
                    stats_hi,
                    &unit_mat,
                    work_size,
                    seed,
                );
                fc
            };

            #[cfg(feature = "parallel")]
            let hi_chars: Vec<FittedCharResult> = res
                .characters
                .into_par_iter()
                .enumerate()
                .map(refine_hi)
                .collect();
            #[cfg(not(feature = "parallel"))]
            let hi_chars: Vec<FittedCharResult> = res
                .characters
                .into_iter()
                .enumerate()
                .map(refine_hi)
                .collect();

            let n_f = hi_chars.len().max(1) as f32;
            res.mean_final_loss = hi_chars
                .iter()
                .map(|c| c.final_metrics.total_loss)
                .sum::<f32>()
                / n_f;
            res.mean_final_iou = hi_chars
                .iter()
                .map(|c| c.final_metrics.soft_iou)
                .sum::<f32>()
                / n_f;
            res.mean_final_l1 = hi_chars
                .iter()
                .map(|c| c.final_metrics.l1_fine)
                .sum::<f32>()
                / n_f;
            res.total_inner_iterations = hi_chars.iter().map(|c| c.iterations).sum();
            res.harvested_radicals = harvest_radical_prototypes(&hi_chars);
            res.characters = hi_chars;
            res.work_size_px = work_size;
            res.elapsed_ms = t0.elapsed().as_millis() as u64;
        }
        return res;
    }

    fit_calligraphy_plate_with_plate(&plate, width, height, text, cfg, crop_manifest)
}

fn fit_calligraphy_plate_with_plate(
    plate: &PreprocessedPlate,
    width: u32,
    height: u32,
    text: &str,
    cfg: &FitCalligraphyConfig,
    crop_manifest: Option<&crate::callig_fit_ir::CropManifest>,
) -> FitPlateResult {
    let t0 = std::time::Instant::now();
    let work_size = cfg.work_size_px.clamp(64, 512);
    let ws = work_size as usize;
    let mut chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        if let Some(cm) = crop_manifest {
            for e in &cm.crops {
                if let Some(ch) = e.ch.chars().find(|c| !c.is_whitespace()) {
                    chars.push(ch);
                }
            }
        }
    }
    let mut crops: Vec<CharCropBox> =
        if let Some(cm) = crop_manifest.filter(|m| !m.crops.is_empty()) {
            cm.crops
                .iter()
                .enumerate()
                .map(|(idx, e)| {
                    let x = e.x.min(width.saturating_sub(1));
                    let y = e.y.min(height.saturating_sub(1));
                    let w = e.w.max(4).min(width.saturating_sub(x).max(1));
                    let h = e.h.max(4).min(height.saturating_sub(y).max(1));
                    CharCropBox {
                        x,
                        y,
                        w,
                        h,
                        col: e.col,
                        row: if e.row == 0 { idx } else { e.row },
                    }
                })
                .collect()
        } else {
            segment_plate_characters(plate, &cfg.layout_mode, chars.len())
        };
    if crops.len() < chars.len() {
        crops.clear();
        let n = chars.len().max(1);
        for i in 0..n {
            if cfg.layout_mode == "horizontal_ltr" || cfg.layout_mode == "horizontal_rtl" {
                let cw = (width / n as u32).max(8);
                let idx = if cfg.layout_mode == "horizontal_rtl" {
                    n - 1 - i
                } else {
                    i
                };
                crops.push(CharCropBox {
                    x: (idx as u32 * cw).min(width.saturating_sub(cw)),
                    y: 0,
                    w: cw,
                    h: height,
                    col: i,
                    row: 0,
                });
            } else {
                let ch_h = (height / n as u32).max(8);
                crops.push(CharCropBox {
                    x: 0,
                    y: (i as u32 * ch_h).min(height.saturating_sub(ch_h)),
                    w: width,
                    h: ch_h,
                    col: 0,
                    row: i,
                });
            }
        }
    }

    // 阶段 2：单字骨架先验 + EDT 墨脊热启动 + 书体感知双拓扑择优
    struct WarmChar {
        ch: char,
        topology_source: String,
        crop: CharCropBox,
        source_to_work: SourceToWorkAffine,
        target_ink: Vec<f32>,
        field: TargetField,
        stats: InkImageStats,
        strokes: Vec<PlannedStroke>,
        prior_strokes: Vec<PlannedStroke>,
    }

    let probe_mat = FittedMaterialParams::default();
    let build_warm_char = |(idx, &ch): (usize, &char)| -> WarmChar {
        let crop = crops[idx.min(crops.len() - 1)];
        let (target_ink, target_rgba, source_to_work) =
            crop_and_resample_ink_aspect_preserving(plate, crop, work_size);
        let stats = compute_ink_image_stats(&target_ink, ws);
        let mut plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: ch.to_string(),
            script: cfg.script.clone(),
            master: cfg.master_hint.clone(),
            canvas_w: work_size as f32,
            canvas_h: work_size as f32,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(work_size as f32 * 0.74),
            script_variant: Some(cfg.script_variant.clone()),
            seed: cfg.seed + idx as u64 * 17,
            ..PlanCalligraphyStrokesRequest::default()
        });
        let _ = snap_plan_to_ink_ridge(&mut plan, &target_rgba, work_size, work_size, None);
        let mut strokes = plan
            .characters
            .into_iter()
            .next()
            .map(|c| c.strokes)
            .unwrap_or_default();
        // 热启动骨架的合成侧倾角可能与真迹方向相反，拟合起点先归零，由真实物理精修阶段按零回退法则择优反推
        for st in &mut strokes {
            for pt in &mut st.points {
                pt.tilt_x = 0.0;
                pt.tilt_y = 0.0;
            }
        }
        align_strokes_to_target_ink_bbox(&mut strokes, &target_ink, ws);
        let prior_raw = strokes.clone();
        let field = TargetField::new(&target_ink, ws);
        let mut prior_nonrigid = strokes.clone();
        coherent_nonrigid_prealign(&mut prior_nonrigid, &field, &target_ink, ws);

        // H1 / H2 / H3 多假设拓扑择优（候选总数 ≤ 12）：联合比较标准先验、非刚性先验、幻影剪枝、牵丝合并、中轴细化与混合残差补全
        let topo_sel = select_best_topology_hypothesis(
            &prior_raw,
            &prior_nonrigid,
            &target_ink,
            &field,
            stats,
            ws,
            &cfg.script,
        );
        let prior_strokes = if prior_nonrigid.is_empty() {
            prior_raw
        } else {
            prior_nonrigid
        };
        let strokes = topo_sel.strokes;
        let topology_source = topo_sel.topology_source;

        WarmChar {
            ch,
            topology_source,
            crop,
            source_to_work,
            target_ink,
            field,
            stats,
            strokes,
            prior_strokes,
        }
    };

    #[cfg(feature = "parallel")]
    let warm_chars: Vec<WarmChar> = chars
        .iter()
        .enumerate()
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(build_warm_char)
        .collect();
    #[cfg(not(feature = "parallel"))]
    let warm_chars: Vec<WarmChar> = chars.iter().enumerate().map(build_warm_char).collect();

    if warm_chars.is_empty() {
        let base_dna = resolve_master_style_dna(&cfg.script, cfg.master_hint.as_deref());
        let def_mat = FittedMaterialParams::default();
        return FitPlateResult {
            text: text.to_string(),
            script: cfg.script.clone(),
            work_size_px: work_size,
            seal_pixels_removed: plate.seal_pixels_removed,
            paper_rgb: plate.paper_rgb,
            is_rubbing_inverted: plate.is_rubbing_inverted,
            extracted_material_rig: MaterialRig {
                brush_name: def_mat.brush_name.clone(),
                paper_kind: def_mat.paper_kind.clone(),
                ink_glue: "songyan".into(),
                water_load: def_mat.water_load,
                tip_ink: def_mat.tip_ink,
                belly_ink: def_mat.belly_ink,
            },
            fitted_material: def_mat,
            extracted_dna: base_dna,
            mean_initial_loss: 0.0,
            mean_final_loss: 0.0,
            mean_final_iou: 0.0,
            mean_final_l1: 0.0,
            outer_evaluations: 0,
            total_inner_iterations: 0,
            elapsed_ms: t0.elapsed().as_millis() as u64,
            fitted_nib_angle_deg: None,
            fitted_nib_ar: None,
            side_brush_ratio: 0.0,
            harvested_radicals: Vec::new(),
            characters: Vec::new(),
        };
    }

    let avg_halo: f32 = warm_chars
        .iter()
        .map(|c| c.stats.halo_to_core_ratio)
        .sum::<f32>()
        / warm_chars.len() as f32;
    let init_mat = FittedMaterialParams {
        water_load: (0.22 + avg_halo * 0.45).clamp(0.16, 0.84),
        ..probe_mat
    };

    // 并行计算热启动真实物理渲染基线
    #[cfg(feature = "parallel")]
    let warm_renders: Vec<(Vec<f32>, FitLossMetrics)> = warm_chars
        .par_iter()
        .enumerate()
        .map(|(i, wc)| {
            let ink =
                render_strokes_to_ink_map(&wc.strokes, &init_mat, work_size, cfg.seed + i as u64);
            let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, 0.0);
            (ink, m)
        })
        .collect();
    #[cfg(not(feature = "parallel"))]
    let warm_renders: Vec<(Vec<f32>, FitLossMetrics)> = warm_chars
        .iter()
        .enumerate()
        .map(|(i, wc)| {
            let ink =
                render_strokes_to_ink_map(&wc.strokes, &init_mat, work_size, cfg.seed + i as u64);
            let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, 0.0);
            (ink, m)
        })
        .collect();

    // 阶段 3a：外环（64×64 极速初筛 27 组材料 -> Top-4 128×128 真实物理精评）
    let sample_indices: Vec<usize> = {
        let max_reps = 3usize.min(warm_chars.len());
        (0..max_reps)
            .map(|k| (k * warm_chars.len()) / max_reps)
            .collect()
    };
    let coarse_size = (work_size / 2).clamp(48, 64);
    let cs = coarse_size as usize;
    let coarse_factor = coarse_size as f32 / work_size as f32;
    let coarse_samples: Vec<(Vec<f32>, InkImageStats, Vec<PlannedStroke>, u64)> = sample_indices
        .iter()
        .map(|&si| {
            let wc = &warm_chars[si];
            let c_ink = downsample_ink_map(&wc.target_ink, ws, cs);
            let c_stats = compute_ink_image_stats(&c_ink, cs);
            let c_strokes = rescale_strokes(&wc.strokes, coarse_factor);
            (c_ink, c_stats, c_strokes, cfg.seed + si as u64)
        })
        .collect();

    let avg_mean_ink: f32 =
        warm_chars.iter().map(|c| c.stats.mean_ink).sum::<f32>() / warm_chars.len() as f32;
    // 用前景笔画核心墨度 p90 估计真实笔锋墨浓，避免瘦金/细楷等细笔画因 1px 边缘抗锯齿拉低均值导致 tip_ink 系统性偏淡
    // 优先在剔除 1px 抗锯齿过渡带的 4-邻域内部墨核上采样 P90（对应实拍图 P10 最暗核心墨度），
    // 兼顾瘦金细笔与实拍古画浓墨重笔，避免抗锯齿与 JPEG 压缩把浓墨误判为浅灰
    let avg_p90_ink: f32 = {
        let mut p90_sum = 0.0f32;
        let mut p90_cnt = 0usize;
        for wc in &warm_chars {
            let mut core: Vec<f32> = Vec::new();
            if ws >= 4 && wc.target_ink.len() >= ws * ws {
                for y in 1..(ws - 1) {
                    let row = y * ws;
                    for x in 1..(ws - 1) {
                        let v = wc.target_ink[row + x];
                        if v > 0.18
                            && wc.target_ink[row + x - 1] > 0.14
                            && wc.target_ink[row + x + 1] > 0.14
                            && wc.target_ink[row - ws + x] > 0.14
                            && wc.target_ink[row + ws + x] > 0.14
                        {
                            core.push(v);
                        }
                    }
                }
            }
            if core.len() < 12 {
                core = wc
                    .target_ink
                    .iter()
                    .copied()
                    .filter(|&v| v > 0.12)
                    .collect();
            }
            if core.len() >= 12 {
                core.sort_by(|a, b| a.total_cmp(b));
                p90_sum += core[(core.len() * 9) / 10];
                p90_cnt += 1;
            }
        }
        if p90_cnt > 0 {
            p90_sum / p90_cnt as f32
        } else {
            avg_mean_ink
        }
    };
    let is_faint_plate = avg_p90_ink < 0.52;
    let init_tip = if is_faint_plate {
        (avg_p90_ink * 1.04).clamp(0.22, 0.58)
    } else if avg_p90_ink > 0.78 {
        (avg_p90_ink * 1.09).clamp(0.84, 0.98)
    } else {
        (avg_p90_ink * 1.06).clamp(0.58, 0.98)
    };
    let max_water: f32 = if is_faint_plate {
        0.36
    } else if avg_p90_ink > 0.80 && avg_halo < 0.72 {
        // 浓墨重笔古画（如齐白石金石题款）限制高含水稀释，避免墨色发灰
        0.44
    } else if avg_halo > 0.85 {
        0.78
    } else if avg_halo > 0.48 {
        0.54
    } else {
        0.38
    };
    let water_grid: [f32; 3] = if is_faint_plate {
        [0.10, 0.20, 0.34]
    } else {
        [0.16, (max_water * 0.65).clamp(0.24, 0.48), max_water]
    };
    let avg_cov: f32 = warm_chars
        .iter()
        .map(|c| c.stats.coverage_ratio)
        .sum::<f32>()
        / warm_chars.len() as f32;
    let size_grid: [f32; 3] = if avg_cov < 0.11 {
        [0.54f32, 0.74, 0.98]
    } else if avg_cov > 0.22 {
        [0.88f32, 1.16, 1.48]
    } else {
        [0.82f32, 1.02, 1.26]
    };
    let mut outer_candidates: Vec<FittedMaterialParams> = Vec::new();
    for brush in ["maobi-langhao", "maobi-jianhao", "maobi-yanghao"] {
        for &water in &water_grid {
            for &sz_scale in &size_grid {
                outer_candidates.push(FittedMaterialParams {
                    brush_name: brush.into(),
                    paper_kind: "xuan_raw".into(),
                    water_load: water,
                    dry_edge_crispness: if is_faint_plate || water < 0.32 {
                        0.72
                    } else {
                        0.32
                    },
                    ink_floor_luma: if is_faint_plate {
                        0.0
                    } else if avg_mean_ink > 0.65 {
                        0.04
                    } else {
                        0.08
                    },
                    tip_ink: init_tip,
                    belly_ink: (init_tip * 0.88).clamp(0.20, 0.96),
                    size_scale: sz_scale,
                    ..FittedMaterialParams::default()
                });
            }
        }
    }

    let eval_outer_coarse = |cand: &FittedMaterialParams| -> f32 {
        let mut s = 0.0f32;
        for (c_ink, c_stats, c_strokes, seed) in &coarse_samples {
            let ink = render_strokes_to_ink_map_ex(c_strokes, cand, coarse_size, *seed, true);
            s += evaluate_outer_material_loss(&ink, c_ink, *c_stats, cs);
        }
        s / coarse_samples.len().max(1) as f32
    };

    let eval_outer_full = |cand: &FittedMaterialParams| -> (f32, Vec<(usize, FitLossMetrics)>) {
        let mut s = 0.0f32;
        let mut cached = Vec::with_capacity(sample_indices.len());
        for &si in &sample_indices {
            let wc = &warm_chars[si];
            let ink = render_strokes_to_ink_map(&wc.strokes, cand, work_size, cfg.seed + si as u64);
            let (outer_l, fit_m) =
                evaluate_outer_material_loss_with_metrics(&ink, &wc.target_ink, wc.stats, ws);
            s += outer_l;
            cached.push((si, fit_m));
        }
        (s / sample_indices.len().max(1) as f32, cached)
    };

    #[cfg(feature = "parallel")]
    let mut scored_coarse: Vec<(f32, FittedMaterialParams)> = outer_candidates
        .into_par_iter()
        .map(|c| (eval_outer_coarse(&c), c))
        .collect();
    #[cfg(not(feature = "parallel"))]
    let mut scored_coarse: Vec<(f32, FittedMaterialParams)> = outer_candidates
        .into_iter()
        .map(|c| (eval_outer_coarse(&c), c))
        .collect();
    let mut outer_evaluations = scored_coarse.len();
    scored_coarse.sort_by(|a, b| a.0.total_cmp(&b.0));
    let top_cands: Vec<(f32, FittedMaterialParams)> = scored_coarse.into_iter().take(3).collect();

    type OuterFullEval = (f32, f32, Vec<(usize, FitLossMetrics)>, FittedMaterialParams);
    #[cfg(feature = "parallel")]
    let scored_full: Vec<OuterFullEval> = top_cands
        .into_par_iter()
        .map(|(coarse_l, c)| {
            let (l, cached) = eval_outer_full(&c);
            (l, coarse_l, cached, c)
        })
        .collect();
    #[cfg(not(feature = "parallel"))]
    let scored_full: Vec<OuterFullEval> = top_cands
        .into_iter()
        .map(|(coarse_l, c)| {
            let (l, cached) = eval_outer_full(&c);
            (l, coarse_l, cached, c)
        })
        .collect();
    outer_evaluations += scored_full.len();

    let (best_full_loss, mut best_coarse_loss, mut best_post_mat_metrics, full_best_mat) =
        scored_full
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or((f32::MAX, f32::MAX, Vec::new(), init_mat.clone()));
    let mut best_mat = full_best_mat.clone();

    // 粗尺度快速微调 water_load / size_scale（复用已算粗尺度基线 + parallel 并行评估双向步长）
    let mut coarse_changed = false;
    {
        let (step_w, step_s) = (0.09f32, 0.10f32);
        let mut cw0 = best_mat.clone();
        cw0.water_load = (cw0.water_load + step_w).clamp(0.08, max_water);
        let mut cw1 = best_mat.clone();
        cw1.water_load = (cw1.water_load - step_w).clamp(0.08, max_water);
        #[cfg(feature = "parallel")]
        let (lw0, lw1) = rayon::join(|| eval_outer_coarse(&cw0), || eval_outer_coarse(&cw1));
        #[cfg(not(feature = "parallel"))]
        let (lw0, lw1) = (eval_outer_coarse(&cw0), eval_outer_coarse(&cw1));
        outer_evaluations += 2;
        let (blw, bcw) = if lw0 <= lw1 { (lw0, cw0) } else { (lw1, cw1) };
        if blw + 1e-4 < best_coarse_loss {
            best_coarse_loss = blw;
            best_mat = bcw;
            coarse_changed = true;
        }

        let mut cs0 = best_mat.clone();
        cs0.size_scale = (cs0.size_scale + step_s).clamp(0.45, 2.2);
        let mut cs1 = best_mat.clone();
        cs1.size_scale = (cs1.size_scale - step_s).clamp(0.45, 2.2);
        #[cfg(feature = "parallel")]
        let (ls0, ls1) = rayon::join(|| eval_outer_coarse(&cs0), || eval_outer_coarse(&cs1));
        #[cfg(not(feature = "parallel"))]
        let (ls0, ls1) = (eval_outer_coarse(&cs0), eval_outer_coarse(&cs1));
        outer_evaluations += 2;
        let (bls, bcs) = if ls0 <= ls1 { (ls0, cs0) } else { (ls1, cs1) };
        if bls + 1e-4 < best_coarse_loss {
            best_mat = bcs;
            coarse_changed = true;
        }
    }
    // 全分辨率零回退校验：若粗尺度微调在全分辨率下未带来净收益，则回退至全分辨率最优材料
    if coarse_changed {
        let (refined_full_loss, refined_cached) = eval_outer_full(&best_mat);
        outer_evaluations += 1;
        if refined_full_loss < best_full_loss {
            best_post_mat_metrics = refined_cached;
        } else {
            best_mat = full_best_mat;
        }
    }

    // 阶段 3a+：整版蘸墨衰减锯齿校准（剥离单页涨墨/枯笔波动对固有骨架压感的污染）
    let plate_ink_dip_muls: Vec<f32> = if warm_chars.len() >= 3 {
        let maps: Vec<Vec<f32>> = warm_chars.iter().map(|wc| wc.target_ink.clone()).collect();
        estimate_plate_ink_dip_multipliers(&maps)
    } else {
        vec![1.0f32; warm_chars.len()]
    };

    // 阶段 3b：内环（各单字并行：增量 O(AABB) 代理光栅化 + EDT 势场 + 7 节点 + 剪枝 + 残差补笔）
    let is_long_plate = warm_chars.len() >= 16;
    let fit_one_char = |(idx, wc): (usize, &WarmChar)| -> FittedCharResult {
        let seed = cfg.seed + idx as u64;
        let (warm_ink, warm_metrics) = warm_renders[idx].clone();
        let mut cur_strokes = wc.strokes.clone();
        let post_material_metrics = best_post_mat_metrics
            .iter()
            .find(|(si, _)| *si == idx)
            .map(|(_, m)| *m)
            .unwrap_or_else(|| {
                let post_mat_ink =
                    render_strokes_to_ink_map(&cur_strokes, &best_mat, work_size, seed);
                evaluate_fit_loss(&post_mat_ink, &wc.target_ink, wc.stats, ws, 0.0)
            });

        let field = &wc.field;
        let dip_mul = plate_ink_dip_muls
            .get(idx)
            .copied()
            .unwrap_or(1.0)
            .clamp(0.75, 1.25);
        let char_mat = FittedMaterialParams {
            tip_ink: (best_mat.tip_ink * dip_mul).clamp(0.18, 0.99),
            belly_ink: (best_mat.belly_ink * dip_mul).clamp(0.15, 0.98),
            ..best_mat.clone()
        };
        let ink_density = (wc.stats.mean_ink * 1.12 * dip_mul).clamp(0.32, 0.98);
        // 折笔重节点运动学算子检测（对复合折笔识别曲率极大值点并微调顿压峰值）
        for st in &mut cur_strokes {
            if st.points.len() >= 5 {
                let corners = detect_compound_stroke_corners(st, 35.0);
                for c in corners {
                    let k = ((c.s_norm * (st.points.len().saturating_sub(1)) as f32).round()
                        as usize)
                        .min(st.points.len().saturating_sub(1));
                    let p_boost = (1.0 + 0.12 * c.press_dz.clamp(0.0, 1.0)).clamp(1.0, 1.14);
                    st.points[k].pressure = (st.points[k].pressure * p_boost).clamp(0.08, 1.0);
                }
            }
        }
        let _ = &char_mat;
        let mut iters = 0usize;

        // 1) 单字整体仿射 + 微旋转对齐（tx, ty, sx, sy, rot_deg，复用画布零堆分配评估）
        let mut affine_canvas = vec![0.0f32; ws * ws];
        let mut affine_patch = StrokePatch::default();
        let mut cur_loss = eval_strokes_surrogate_loss_reuse(
            field,
            &cur_strokes,
            best_mat.size_scale,
            ink_density,
            &mut affine_canvas,
            &mut affine_patch,
        );
        let (mut tx, mut ty, mut sx, mut sy, mut rot) = (0.0f32, 0.0f32, 1.0f32, 1.0f32, 0.0f32);
        for &(st_t, st_s, st_r) in &[
            (6.0f32, 0.12f32, 6.0f32),
            (2.4, 0.045, 2.5),
            (1.0, 0.02, 1.0),
        ] {
            let axes: [(f32, f32, f32, f32, f32); 5] = [
                (st_t, 0.0, 0.0, 0.0, 0.0),
                (0.0, st_t, 0.0, 0.0, 0.0),
                (0.0, 0.0, st_s, 0.0, 0.0),
                (0.0, 0.0, 0.0, st_s, 0.0),
                (0.0, 0.0, 0.0, 0.0, st_r),
            ];
            for (dtx, dty, dsx, dsy, drot) in axes {
                let mut imp_pos = false;
                for &sign in &[1.0f32, -1.0] {
                    if sign < 0.0 && imp_pos {
                        continue;
                    }
                    let nsx = (sx + dsx * sign).clamp(0.72, 1.38);
                    let nsy = (sy + dsy * sign).clamp(0.72, 1.38);
                    let nrot = (rot + drot * sign).clamp(-14.0, 14.0);
                    let cand = apply_char_affine_rot(
                        &wc.strokes,
                        tx + dtx * sign,
                        ty + dty * sign,
                        nsx,
                        nsy,
                        nrot,
                        work_size as f32,
                    );
                    let nl = eval_strokes_surrogate_loss_reuse(
                        field,
                        &cand,
                        best_mat.size_scale,
                        ink_density,
                        &mut affine_canvas,
                        &mut affine_patch,
                    );
                    iters += 1;
                    if nl + 1.5e-4 < cur_loss {
                        tx += dtx * sign;
                        ty += dty * sign;
                        sx = nsx;
                        sy = nsy;
                        rot = nrot;
                        cur_strokes = cand;
                        cur_loss = nl;
                        if sign > 0.0 {
                            imp_pos = true;
                        }
                    }
                }
            }
        }
        let mut cur_surr =
            IncrementalSurrogate::new(field, &cur_strokes, best_mat.size_scale, ink_density);

        // 2) 逐笔增量全自由度精修（刚性平移 + 旋转 + 笔宽 + 端头延伸 + 7 节点样条）
        let passes = if is_long_plate {
            cfg.inner_passes.clamp(2, 2)
        } else {
            cfg.inner_passes.clamp(2, 5)
        };
        let allow_large_jump = wc.topology_source != "skeleton_prior";
        for si in 0..cur_strokes.len() {
            iters += optimize_single_stroke_incremental(
                &mut cur_strokes,
                &mut cur_surr,
                si,
                passes,
                work_size as f32,
                true,
                allow_large_jump,
            );
        }

        // 3) 冗余笔画剪枝（若某根异体/错位先验笔画移除后显著降低损失，自动剪枝）
        if cur_strokes.len() > 2 {
            let mut si = cur_strokes.len();
            while si > 0 && cur_strokes.len() > 2 {
                si -= 1;
                cur_surr.prepare_bg_excluding(si);
                let empty_patch = StrokePatch::default();
                let cur_l = cur_surr.current_loss();
                let (nl, l1, inter, uni, dpen) = cur_surr.eval_patch_delta(si, &empty_patch, 0.0);
                iters += 1;
                if nl + 0.004 < cur_l {
                    cur_strokes.remove(si);
                    cur_surr.patches.remove(si);
                    cur_surr.l1_sum = l1;
                    cur_surr.inter_sum = inter;
                    cur_surr.uni_sum = uni;
                    cur_surr.dist_pen_sum = dpen;
                }
            }
        }

        // 4) 残差补笔（Residual Ink Discovery）：受书体感知先验笔画上限约束（规整书体防碎裂多笔，行草允许少笔连笔）
        let prior_cnt = wc.prior_strokes.len();
        let max_allowed_strokes = max_strokes_for_script(&cfg.script, prior_cnt);
        let mut added_residual = 0usize;
        if cur_strokes.len() < max_allowed_strokes {
            let cur_pred = cur_surr.compose_all();
            let mut residual = vec![0.0f32; ws * ws];
            let mut res_px = 0usize;
            for i in 0..ws * ws {
                let r = (wc.target_ink[i] - cur_pred[i] - 0.14).max(0.0);
                if r > 0.08 {
                    residual[i] = r;
                    res_px += 1;
                }
            }
            if res_px >= 24 {
                let extra_budget = (max_allowed_strokes - cur_strokes.len()).min(5);
                let extra = extract_strokes_from_ink_skeleton(
                    &residual,
                    ws,
                    extra_budget,
                    cfg.script == "caoshu",
                );
                // 计算当前主字形包围盒，过滤边角孤立石花噪点，避免补出虚假碎笔
                let (mut gx0, mut gy0, mut gx1, mut gy1) = (ws as f32, ws as f32, 0.0f32, 0.0f32);
                for st in &cur_strokes {
                    for pt in &st.points {
                        gx0 = gx0.min(pt.x);
                        gy0 = gy0.min(pt.y);
                        gx1 = gx1.max(pt.x);
                        gy1 = gy1.max(pt.y);
                    }
                }
                let margin_out = (work_size as f32 * 0.08).max(6.0);
                for mut est in extra {
                    if cur_strokes.len() >= max_allowed_strokes {
                        break;
                    }
                    if est.points.len() >= 2 && gx1 > gx0 {
                        let p0 = &est.points[0];
                        let p1 = est.points.last().unwrap();
                        let span = (p1.x - p0.x).hypot(p1.y - p0.y);
                        let outside_all = est.points.iter().all(|pt| {
                            pt.x < gx0 - margin_out
                                || pt.x > gx1 + margin_out
                                || pt.y < gy0 - margin_out
                                || pt.y > gy1 + margin_out
                        });
                        if outside_all && span < work_size as f32 * 0.14 {
                            continue;
                        }
                    }
                    // 同轨寄生重笔抑制：若候选残差笔 >= 65% 的采样点落在已有笔画墨带内，说明只是边缘偏移而非新笔画，直接跳过
                    if !est.points.is_empty() && !cur_strokes.is_empty() {
                        let mut covered_pts = 0usize;
                        for pt in &est.points {
                            let near_existing = cur_strokes.iter().any(|exist| {
                                let (d, _) = project_point_to_polyline(pt.x, pt.y, &exist.points);
                                let band = (exist.brush_size_px * best_mat.size_scale * 0.62)
                                    .clamp(4.2, 12.0);
                                d <= band
                            });
                            if near_existing {
                                covered_pts += 1;
                            }
                        }
                        if covered_pts * 100 >= est.points.len() * 65 {
                            continue;
                        }
                    }
                    // 按当前 size_scale 反缩放以保持统一坐标系
                    est.brush_size_px =
                        (est.brush_size_px / best_mat.size_scale.max(0.45)).clamp(1.6, 22.0);
                    let base_l = cur_surr.current_loss();
                    let new_idx = cur_strokes.len();
                    let new_patch =
                        rasterize_stroke_surrogate(&est, best_mat.size_scale, ink_density, ws);
                    cur_strokes.push(est);
                    cur_surr.patches.push(StrokePatch::default());
                    cur_surr.prepare_bg_excluding(new_idx);
                    let (nl, l1, inter, uni, dpen) =
                        cur_surr.eval_patch_delta(new_idx, &new_patch, 0.0);
                    iters += 1;
                    // 已达到或超过标准先验笔数时严格抑制短小碎笔（规整书体拒绝 < 14% 跨度的寄生补笔）
                    let is_regular_at_prior = prior_cnt > 0
                        && matches!(
                            cfg.script.as_str(),
                            "kaishu" | "lishu" | "zhuanshu" | "weibei"
                        )
                        && new_idx >= prior_cnt;
                    let pts_ref = &cur_strokes[new_idx].points;
                    let cand_span = if pts_ref.len() >= 2 {
                        let p0 = &pts_ref[0];
                        let p1 = pts_ref.last().unwrap();
                        (p1.x - p0.x).hypot(p1.y - p0.y)
                    } else {
                        0.0
                    };
                    let min_gain = if is_regular_at_prior {
                        if cand_span < work_size as f32 * 0.14 {
                            1.0 // 拒绝规整书体超笔数短碎笔
                        } else {
                            // 规整书体已达标准先验笔数时，仅在缺失大主笔（loss 显著下降 >= 3.5%）才允许超笔数补笔，
                            // 避免边缘微偏移滋生寄生重笔导致 topology_count_ok 误判失败。
                            0.035
                        }
                    } else if prior_cnt > 0 && cfg.script != "caoshu" && new_idx >= prior_cnt {
                        0.0055
                    } else {
                        0.002
                    };
                    if nl + min_gain < base_l {
                        added_residual += 1;
                        cur_surr.commit_patch(new_idx, new_patch, (l1, inter, uni, dpen));
                        iters += optimize_single_stroke_incremental(
                            &mut cur_strokes,
                            &mut cur_surr,
                            new_idx,
                            2,
                            work_size as f32,
                            false,
                            false,
                        );
                    } else {
                        cur_strokes.pop();
                        cur_surr.patches.pop();
                    }
                }
            }
        }

        // 4b) 并轨冗余剪枝：无论是阶段4补笔还是初始 H3 混合残差引入的超先验笔数，
        // 若主优化收敛后多余笔画已被标准笔画覆盖，则清理多余重笔以恢复标准拓扑笔数（兼容一/乙等单笔字）。
        let min_keep_strokes = if prior_cnt > 0 { prior_cnt } else { 2 };
        if (added_residual > 0 || (prior_cnt > 0 && cur_strokes.len() > prior_cnt))
            && cur_strokes.len() > min_keep_strokes
        {
            let is_reg = matches!(
                cfg.script.as_str(),
                "kaishu" | "lishu" | "zhuanshu" | "weibei"
            );
            let empty_patch = StrokePatch::default();
            let mut si = cur_strokes.len();
            while si > 0 && cur_strokes.len() > min_keep_strokes {
                si -= 1;
                cur_surr.prepare_bg_excluding(si);
                let cur_l = cur_surr.current_loss();
                let (nl, l1, inter, uni, dpen) = cur_surr.eval_patch_delta(si, &empty_patch, 0.0);
                iters += 1;
                let strictly_better = nl + 0.002 < cur_l;
                let parasitic_over_prior = if !strictly_better
                    && is_reg
                    && prior_cnt > 0
                    && cur_strokes.len() > prior_cnt
                    && nl <= cur_l + 0.018
                    && !cur_strokes[si].points.is_empty()
                {
                    let mut cov = 0usize;
                    let pts_n = cur_strokes[si].points.len();
                    for pt in &cur_strokes[si].points {
                        let covered = cur_strokes.iter().enumerate().any(|(sj, other)| {
                            if sj == si || other.points.is_empty() {
                                return false;
                            }
                            let (d, _) = project_point_to_polyline(pt.x, pt.y, &other.points);
                            let band =
                                (other.brush_size_px * best_mat.size_scale * 0.72).clamp(4.5, 13.0);
                            d <= band
                        });
                        if covered {
                            cov += 1;
                        }
                    }
                    (cov * 100 >= pts_n * 45 && nl <= cur_l + 0.008)
                        || (cov * 100 >= pts_n * 65 && nl <= cur_l + 0.018)
                } else {
                    false
                };
                if strictly_better || parasitic_over_prior {
                    cur_strokes.remove(si);
                    cur_surr.patches.remove(si);
                    cur_surr.l1_sum = l1;
                    cur_surr.inter_sum = inter;
                    cur_surr.uni_sum = uni;
                    cur_surr.dist_pen_sum = dpen;
                }
            }
        }

        // 5) 联合二次精细回扫（全局笔画已到位且残差已补齐，再做一轮精细 7 节点微调消除接缝）
        // 长帖（>=16字）在单字已高置信收敛（loss < 0.22）时跳过冗余二次全字回扫以大幅提升吞吐
        if !is_long_plate || cur_surr.current_loss() >= 0.22 {
            for si in 0..cur_strokes.len() {
                iters += optimize_single_stroke_incremental(
                    &mut cur_strokes,
                    &mut cur_surr,
                    si,
                    1,
                    work_size as f32,
                    false,
                    false,
                );
            }
        }

        // 若残差补笔或中轴提取后仍存在归属同一先验的断笔，在零显著回退保护下桥接合并
        if cfg.script != "caoshu"
            && wc.topology_source != "ink_medial_axis"
            && !wc.prior_strokes.is_empty()
            && cur_strokes.len() >= 2
        {
            let mut bridged = cur_strokes.clone();
            let merged_n = bridge_broken_strokes_by_prior(
                &mut bridged,
                &wc.prior_strokes,
                &cfg.script,
                work_size as f32,
            );
            if merged_n > 0 {
                let before_l = cur_surr.current_loss();
                let after_l = eval_strokes_surrogate_loss_reuse(
                    field,
                    &bridged,
                    best_mat.size_scale,
                    ink_density,
                    &mut affine_canvas,
                    &mut affine_patch,
                );
                if after_l <= before_l + 0.008 {
                    cur_strokes = bridged;
                }
            }
        }

        // 依据先验笔顺与汉字自然书写习惯（先上后下、先左后右；横左→右、竖上→下）校准笔顺、运笔方向与单调时间戳
        canonicalize_stroke_order_and_direction(
            &mut cur_strokes,
            &wc.prior_strokes,
            &cfg.script,
            work_size as f32,
        );
        refine_stroke_dynamics_from_target(&mut cur_strokes, &wc.target_ink, ws);

        // 将当前 size_scale 写回每笔 brush_size_px，确保导出 JSON 可直接 1:1 回放
        for st in &mut cur_strokes {
            st.brush_size_px = ((st.brush_size_px * best_mat.size_scale) * 10.0).round() / 10.0;
        }

        // 真实物理渲染基线 + 法线亚像素非对称测宽择优 + 全局半宽校准 + Top-5 真实物理精修
        let unit_mat = FittedMaterialParams {
            size_scale: 1.0,
            ..best_mat.clone()
        };
        let mut final_ink = render_strokes_to_ink_map(&cur_strokes, &unit_mat, work_size, seed);
        let mut final_metrics = evaluate_fit_loss(&final_ink, &wc.target_ink, wc.stats, ws, 0.0);

        // 尝试 CaliSkel 跨留白测地修复 + 9 射线自适应端帽扇 + 法线亚像素解析测宽，在真实物理引擎上择优接受
        let mut asym_strokes = cur_strokes.clone();
        smooth_stroke_axial_tautness(&mut asym_strokes, &cfg.script, work_size as f32);
        repair_white_gap_bridges(&mut asym_strokes, &wc.target_ink, ws, wc.stats.mean_ink);
        let is_dense_blob = wc.stats.coverage_ratio > 0.40;
        let is_long_plate = warm_chars.len() >= 16;
        if wc.topology_source == "skeleton_prior"
            && !is_dense_blob
            && !(is_long_plate && final_metrics.soft_iou >= 0.80)
        {
            seal_prior_junction_gaps(
                &mut asym_strokes,
                &wc.prior_strokes,
                &wc.target_ink,
                ws,
                wc.stats.mean_ink,
            );
        }
        snap_stroke_tips_9ray(
            &mut asym_strokes,
            &wc.target_ink,
            ws,
            wc.stats.mean_ink,
            &cfg.script,
        );
        profile_stroke_asymmetric_widths(
            &mut asym_strokes,
            &wc.target_ink,
            ws,
            wc.stats.mean_ink,
            &cfg.script,
        );
        harmonize_intra_char_widths(&mut asym_strokes);
        harmonize_intra_char_heng_tilts(&mut asym_strokes, &cfg.script);
        let asym_ink = render_strokes_to_ink_map(&asym_strokes, &unit_mat, work_size, seed);
        let asym_m = evaluate_fit_loss(&asym_ink, &wc.target_ink, wc.stats, ws, 0.0);
        iters += 1;
        if asym_m.total_loss < final_metrics.total_loss {
            cur_strokes = asym_strokes;
            final_ink = asym_ink;
            final_metrics = asym_m;
        }

        // Stage 2 闭环 MDL 拓扑自动纠偏 + Stage 3 冲突图分块信赖域（SDF + 留白防堵 + Tip-Lag）
        if final_metrics.soft_iou < 0.88 && !cur_strokes.is_empty() && !is_long_plate {
            let mut topo_cand = cur_strokes.clone();
            let rect_stats = auto_rectify_topology_from_residuals(
                &mut topo_cand,
                &final_ink,
                &wc.target_ink,
                ws,
            );
            if rect_stats.xjunctions_rewired
                + rect_stats.bridges_split
                + rect_stats.collinear_merged
                + rect_stats.missing_spawned
                > 0
            {
                let t_ink = render_strokes_to_ink_map(&topo_cand, &unit_mat, work_size, seed);
                let t_m = evaluate_fit_loss(&t_ink, &wc.target_ink, wc.stats, ws, 0.0);
                if t_m.total_loss + 0.002 < final_metrics.total_loss {
                    cur_strokes = topo_cand;
                    final_ink = t_ink;
                    final_metrics = t_m;
                }
            }

            let sdf_target = sdf_target::PrecomputedSdfTarget::from_ink_map(
                &wc.target_ink,
                ws,
                ws,
                (wc.stats.mean_ink * 0.42).clamp(0.14, 0.38),
            );
            let carrier_diag = sdf_target::diagnose_carrier_degradation(
                &wc.target_ink,
                ws,
                ws,
                plate.is_rubbing_inverted,
            );
            let mut blk_cand = cur_strokes.clone();
            if optimize_conflict_block_trust_region(
                &mut blk_cand,
                &wc.target_ink,
                &sdf_target,
                Some(&carrier_diag.stone_flower_mask),
                &unit_mat,
                ws,
                seed,
            ) {
                let b_ink = render_strokes_to_ink_map(&blk_cand, &unit_mat, work_size, seed);
                let b_m = evaluate_fit_loss(&b_ink, &wc.target_ink, wc.stats, ws, 0.0);
                if b_m.total_loss + 1e-4 < final_metrics.total_loss {
                    cur_strokes = blk_cand;
                    final_ink = b_ink;
                    final_metrics = b_m;
                }
            }
            // 对最终收口几何重算耦合动力学（严格零回退门控）
            let mut dyn_cand = cur_strokes.clone();
            solve_coupled_stroke_dynamics(
                &mut dyn_cand,
                &wc.target_ink,
                ws,
                carrier_diag.degradation_score,
            );
            let d_ink = render_strokes_to_ink_map(&dyn_cand, &unit_mat, work_size, seed);
            let d_m = evaluate_fit_loss(&d_ink, &wc.target_ink, wc.stats, ws, 0.0);
            if d_m.total_loss <= final_metrics.total_loss + 1e-4 {
                cur_strokes = dyn_cand;
                final_ink = d_ink;
                final_metrics = d_m;
            }
        }
        // 单独评估 EDT 限宽法线截宽校准：严格零回退 + 留白孔隙不恶化才接受
        if !cur_strokes.is_empty() {
            let (cmask, holes) = compute_internal_white_counter_mask(&wc.target_ink, ws);
            let base_clog = if holes > 0 {
                compute_counter_clog_ratio(&final_ink, &cmask)
            } else {
                0.0
            };
            let mut cal_strokes = cur_strokes.clone();
            calibrate_stroke_normal_widths(&mut cal_strokes, &wc.target_ink, ws);
            let cal_ink = render_strokes_to_ink_map(&cal_strokes, &unit_mat, work_size, seed);
            let cal_m = evaluate_fit_loss(&cal_ink, &wc.target_ink, wc.stats, ws, 0.0);
            let cal_clog = if holes > 0 {
                compute_counter_clog_ratio(&cal_ink, &cmask)
            } else {
                0.0
            };
            iters += 1;
            if cal_m.total_loss + 1e-4 < final_metrics.total_loss
                && cal_m.soft_iou >= final_metrics.soft_iou - 0.002
                && cal_clog <= base_clog + 0.03
            {
                cur_strokes = cal_strokes;
                final_ink = cal_ink;
                final_metrics = cal_m;
            }
        }

        // 单字真实物理全局笔宽/半宽微校准（water_load < 0.42 时 fast 与 full 字节级等价，直接复用省去 2 次全字渲染）
        let fast_is_exact = unit_mat.water_load < 0.42;
        let mut fast_base_loss = if fast_is_exact {
            final_metrics.total_loss
        } else {
            evaluate_fit_loss(
                &render_strokes_to_ink_map_ex(&cur_strokes, &unit_mat, work_size, seed, true),
                &wc.target_ink,
                wc.stats,
                ws,
                0.0,
            )
            .total_loss
        };
        let prev_strokes = cur_strokes.clone();
        let mut wcal_changed = false;
        let mut wcal_best_ink: Option<(Vec<f32>, FitLossMetrics)> = None;
        let scale_strokes = |base: &[PlannedStroke], mul: f32| {
            let mut cand_st = base.to_vec();
            for st in &mut cand_st {
                st.brush_size_px = ((st.brush_size_px * mul) * 10.0).round() / 10.0;
                for pt in &mut st.points {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = ((*wl * mul) * 10.0).round() / 10.0;
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = ((*wr * mul) * 10.0).round() / 10.0;
                    }
                }
            }
            cand_st
        };
        let wcal_steps: &[(f32, f32)] = if is_dense_blob {
            &[]
        } else if is_long_plate || asym_m.total_loss < final_metrics.total_loss + 1e-6 {
            &[(1.08f32, 0.92f32)]
        } else {
            &[(1.14f32, 0.88f32), (1.06, 0.94)]
        };
        for &(up, dn) in wcal_steps {
            #[cfg(feature = "parallel")]
            {
                let c0 = scale_strokes(&cur_strokes, up);
                let c1 = scale_strokes(&cur_strokes, dn);
                let ((ink0, m0), (ink1, m1)) = rayon::join(
                    || {
                        let ink =
                            render_strokes_to_ink_map_ex(&c0, &unit_mat, work_size, seed, true);
                        let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, 0.0);
                        (ink, m)
                    },
                    || {
                        let ink =
                            render_strokes_to_ink_map_ex(&c1, &unit_mat, work_size, seed, true);
                        let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, 0.0);
                        (ink, m)
                    },
                );
                iters += 2;
                let (bm, bi, bc) = if m0.total_loss <= m1.total_loss {
                    (m0, ink0, c0)
                } else {
                    (m1, ink1, c1)
                };
                if bm.total_loss + 2e-4 < fast_base_loss {
                    cur_strokes = bc;
                    fast_base_loss = bm.total_loss;
                    wcal_changed = true;
                    wcal_best_ink = Some((bi, bm));
                }
            }
            #[cfg(not(feature = "parallel"))]
            {
                for &mul in &[up, dn] {
                    let cand_st = scale_strokes(&cur_strokes, mul);
                    let c_ink =
                        render_strokes_to_ink_map_ex(&cand_st, &unit_mat, work_size, seed, true);
                    let c_m = evaluate_fit_loss(&c_ink, &wc.target_ink, wc.stats, ws, 0.0);
                    iters += 1;
                    if c_m.total_loss + 2e-4 < fast_base_loss {
                        cur_strokes = cand_st;
                        fast_base_loss = c_m.total_loss;
                        wcal_changed = true;
                        wcal_best_ink = Some((c_ink, c_m));
                        break;
                    }
                }
            }
        }
        if wcal_changed {
            let (full_ink, full_m) = if fast_is_exact {
                wcal_best_ink.unwrap_or_else(|| {
                    let ink = render_strokes_to_ink_map(&cur_strokes, &unit_mat, work_size, seed);
                    let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, 0.0);
                    (ink, m)
                })
            } else {
                let ink = render_strokes_to_ink_map(&cur_strokes, &unit_mat, work_size, seed);
                let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, 0.0);
                (ink, m)
            };
            if full_m.total_loss + 1e-4 < final_metrics.total_loss {
                final_ink = full_ink;
                final_metrics = full_m;
            } else {
                cur_strokes = prev_strokes;
            }
        }

        // 真实物理引擎 Top-5 误差笔画局部精修（稠密画景误入或长题款已达高 IoU 时按需跳过，防止 O(N*Area) 耗时悬崖）
        if !is_dense_blob && !(is_long_plate && final_metrics.soft_iou >= 0.78) {
            real_physics_topk_polish(
                &mut cur_strokes,
                &wc.target_ink,
                wc.stats,
                &unit_mat,
                work_size,
                seed,
                &cfg.script,
                &mut final_ink,
                &mut final_metrics,
                &mut iters,
            );
        }

        // 导出前总墨量与字肚留白守卫（防止单笔膨胀导致总墨量偏离目标超过 ±15% 或糊死白格）
        enforce_ink_mass_and_counter_guard(
            &mut cur_strokes,
            &mut final_ink,
            &mut final_metrics,
            &wc.target_ink,
            wc.stats,
            &unit_mat,
            work_size,
            seed,
        );

        // 密集含封闭留白字（如「畫」「矣」）的硬性单笔最大宽度守卫：
        // 原图短边尺度下限制单笔全宽 <= 13.9%（115px 宽原图约 16px），防止局部残差靠拉肥主笔吸收。
        let (_counter_mask_guard, guard_holes) =
            compute_internal_white_counter_mask(&wc.target_ink, ws);
        if guard_holes > 0 && !cur_strokes.is_empty() {
            let cw = wc.crop.w.max(wc.source_to_work.crop_w as u32);
            let ch = wc.crop.h.max(wc.source_to_work.crop_h as u32);
            let src_span = cw.min(ch).max(1) as f32;
            let max_full_src = (src_span * 0.139).clamp(8.0, 26.0);
            let max_half_work = (max_full_src * 0.5 * wc.source_to_work.scale).max(1.2);
            let saved_strokes = cur_strokes.clone();
            let mut width_clamped = false;
            for st in &mut cur_strokes {
                for pt in &mut st.points {
                    let cur_half = st.brush_size_px * 0.5 * pt.pressure.clamp(0.15, 1.0);
                    let wl = pt.width_left.unwrap_or(cur_half);
                    let wr = pt.width_right.unwrap_or(cur_half);
                    if wl > max_half_work || wr > max_half_work {
                        width_clamped = true;
                    }
                    pt.width_left = Some(wl.min(max_half_work).max(0.5));
                    pt.width_right = Some(wr.min(max_half_work).max(0.5));
                }
                if st.brush_size_px > max_half_work * 2.0 {
                    st.brush_size_px = (max_half_work * 2.0).max(1.4);
                    width_clamped = true;
                }
            }
            if width_clamped {
                let cand_ink = render_strokes_to_ink_map(&cur_strokes, &unit_mat, work_size, seed);
                let cand_metrics = evaluate_fit_loss(&cand_ink, &wc.target_ink, wc.stats, ws, 0.0);
                // 仅在未引发严重拟合退化时接受硬钳制，否则回滚
                if cand_metrics.total_loss <= final_metrics.total_loss + 0.08
                    && cand_metrics.soft_iou + 0.05 >= final_metrics.soft_iou
                {
                    final_ink = cand_ink;
                    final_metrics = cand_metrics;
                } else {
                    cur_strokes = saved_strokes;
                }
            }
        }

        // 系统性笔画膨胀校正：若中位 pred/target 法向宽比 > 1.08，预采样法向目标宽度并定向收细
        correct_systematic_width_bias(
            &mut cur_strokes,
            &mut final_ink,
            &mut final_metrics,
            &wc.target_ink,
            wc.stats,
            &unit_mat,
            work_size,
            seed,
        );

        FittedCharResult {
            ch: wc.ch.to_string(),
            topology_source: wc.topology_source.clone(),
            expected_strokes: wc.prior_strokes.len(),
            crop_box: wc.crop,
            source_to_work: wc.source_to_work,
            target_stats: wc.stats,
            warm_start_metrics: warm_metrics,
            post_material_metrics,
            final_metrics,
            iterations: iters,
            strokes: cur_strokes,
            target_work_ink: wc.target_ink.clone(),
            warm_work_ink: warm_ink,
            final_work_ink: final_ink,
        }
    };

    #[cfg(feature = "parallel")]
    let mut fitted_chars: Vec<FittedCharResult> = warm_chars
        .iter()
        .enumerate()
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(fit_one_char)
        .collect();
    #[cfg(not(feature = "parallel"))]
    let mut fitted_chars: Vec<FittedCharResult> =
        warm_chars.iter().enumerate().map(fit_one_char).collect();

    // 阶段 3c：真实物理引擎对齐后材料复校（多字帖仅抽样代表字搜索全局材料，收敛后再单次全帖渲染）
    let polish_indices: Vec<usize> = if fitted_chars.len() <= 2 {
        (0..fitted_chars.len()).collect()
    } else {
        vec![0, fitted_chars.len() - 1]
    };
    let use_subset_polish = polish_indices.len() < fitted_chars.len();
    let mut aligned_loss: f32 = polish_indices
        .iter()
        .map(|&idx| fitted_chars[idx].final_metrics.total_loss)
        .sum::<f32>()
        / polish_indices.len().max(1) as f32;
    let eval_aligned_indices = |chars_ref: &[FittedCharResult],
                                indices: &[usize],
                                cand: &FittedMaterialParams|
     -> (f32, Vec<(Vec<f32>, FitLossMetrics)>) {
        #[cfg(feature = "parallel")]
        let renders: Vec<(Vec<f32>, FitLossMetrics)> = indices
            .par_iter()
            .map(|&idx| {
                let fc = &chars_ref[idx];
                let ink =
                    render_strokes_to_ink_map(&fc.strokes, cand, work_size, cfg.seed + idx as u64);
                let m = evaluate_fit_loss(&ink, &fc.target_work_ink, fc.target_stats, ws, 0.0);
                (ink, m)
            })
            .collect();
        #[cfg(not(feature = "parallel"))]
        let renders: Vec<(Vec<f32>, FitLossMetrics)> = indices
            .iter()
            .map(|&idx| {
                let fc = &chars_ref[idx];
                let ink =
                    render_strokes_to_ink_map(&fc.strokes, cand, work_size, cfg.seed + idx as u64);
                let m = evaluate_fit_loss(&ink, &fc.target_work_ink, fc.target_stats, ws, 0.0);
                (ink, m)
            })
            .collect();
        let s: f32 = renders.iter().map(|(_, m)| m.total_loss).sum();
        (s / indices.len().max(1) as f32, renders)
    };

    // 因为每笔 brush_size_px 已吸收初始 size_scale，这里相对 1.0 做微调
    let mut rel_mat = FittedMaterialParams {
        size_scale: 1.0,
        ..best_mat.clone()
    };
    let polish_groups: [&[(f32, f32, f32, f32)]; 3] = [
        &[(0.07, 0.0, 0.0, 0.0), (-0.07, 0.0, 0.0, 0.0)],
        &[(0.0, 0.09, 0.0, 0.0), (0.0, -0.09, 0.0, 0.0)],
        &[(0.0, 0.0, 0.10, -0.10), (0.0, 0.0, -0.10, 0.10)],
    ];
    let make_cand = |base: &FittedMaterialParams, (ds, dt, dw, dc): (f32, f32, f32, f32)| {
        let mut cand = base.clone();
        cand.size_scale = (cand.size_scale + ds).clamp(0.65, 1.55);
        cand.tip_ink = (cand.tip_ink + dt).clamp(0.18, 1.0);
        cand.belly_ink = (cand.tip_ink * 0.78).clamp(0.14, 0.96);
        cand.water_load = (cand.water_load + dw).clamp(0.08, max_water);
        cand.dry_edge_crispness = (cand.dry_edge_crispness + dc).clamp(0.0, 0.95);
        cand
    };
    let mat_same = |a: &FittedMaterialParams, b: &FittedMaterialParams| -> bool {
        (a.size_scale - b.size_scale).abs() < 1e-4
            && (a.tip_ink - b.tip_ink).abs() < 1e-4
            && (a.water_load - b.water_load).abs() < 1e-4
            && (a.dry_edge_crispness - b.dry_edge_crispness).abs() < 1e-4
    };
    let mut polished_changed = false;
    for group in polish_groups {
        #[cfg(feature = "parallel")]
        if group.len() == 2 && polish_indices.len() <= 2 {
            let c0 = make_cand(&rel_mat, group[0]);
            let c1 = make_cand(&rel_mat, group[1]);
            let s0 = mat_same(&rel_mat, &c0);
            let s1 = mat_same(&rel_mat, &c1);
            if s0 && s1 {
                continue;
            }
            let (best_l, best_c, best_r) = if s0 {
                outer_evaluations += 1;
                let (l1, r1) = eval_aligned_indices(&fitted_chars, &polish_indices, &c1);
                (l1, c1, r1)
            } else if s1 {
                outer_evaluations += 1;
                let (l0, r0) = eval_aligned_indices(&fitted_chars, &polish_indices, &c0);
                (l0, c0, r0)
            } else {
                outer_evaluations += 2;
                let ((l0, r0), (l1, r1)) = rayon::join(
                    || eval_aligned_indices(&fitted_chars, &polish_indices, &c0),
                    || eval_aligned_indices(&fitted_chars, &polish_indices, &c1),
                );
                if l0 <= l1 {
                    (l0, c0, r0)
                } else {
                    (l1, c1, r1)
                }
            };
            if best_l + 1e-4 < aligned_loss {
                aligned_loss = best_l;
                rel_mat = best_c;
                polished_changed = true;
                for (&idx, (ink, m)) in polish_indices.iter().zip(best_r) {
                    fitted_chars[idx].final_work_ink = ink;
                    fitted_chars[idx].final_metrics = m;
                }
            }
            continue;
        }
        for &delta in group {
            let cand = make_cand(&rel_mat, delta);
            if mat_same(&rel_mat, &cand) {
                continue;
            }
            let (l, renders) = eval_aligned_indices(&fitted_chars, &polish_indices, &cand);
            outer_evaluations += 1;
            if l + 1e-4 < aligned_loss {
                aligned_loss = l;
                rel_mat = cand;
                polished_changed = true;
                for (&idx, (ink, m)) in polish_indices.iter().zip(renders) {
                    fitted_chars[idx].final_work_ink = ink;
                    fitted_chars[idx].final_metrics = m;
                }
                break; // 反向跳过
            }
        }
    }
    if use_subset_polish && polished_changed {
        let rest_indices: Vec<usize> = (0..fitted_chars.len())
            .filter(|i| !polish_indices.contains(i))
            .collect();
        let (_, renders) = eval_aligned_indices(&fitted_chars, &rest_indices, &rel_mat);
        for (&idx, (ink, m)) in rest_indices.iter().zip(renders) {
            fitted_chars[idx].final_work_ink = ink;
            fitted_chars[idx].final_metrics = m;
        }
    }
    // 同步最终的微调笔宽到 strokes 与 best_mat
    if (rel_mat.size_scale - 1.0).abs() > 1e-3 {
        for fc in &mut fitted_chars {
            for st in &mut fc.strokes {
                st.brush_size_px = ((st.brush_size_px * rel_mat.size_scale) * 10.0).round() / 10.0;
                for pt in &mut st.points {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = ((*wl * rel_mat.size_scale) * 10.0).round() / 10.0;
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = ((*wr * rel_mat.size_scale) * 10.0).round() / 10.0;
                    }
                }
            }
        }
    }
    best_mat.size_scale *= rel_mat.size_scale;
    best_mat.tip_ink = rel_mat.tip_ink;
    best_mat.belly_ink = rel_mat.belly_ink;
    best_mat.water_load = rel_mat.water_load;
    best_mat.dry_edge_crispness = rel_mat.dry_edge_crispness;

    // 整帖级连续 6 维虚拟毛笔毫性解析初始化 + 压感规范固定（Gauge-Fixing: p50≈0.44, p95≈0.86）
    initialize_continuous_bristle_and_gauge_fix(
        &mut fitted_chars,
        &mut best_mat,
        plate.is_rubbing_inverted,
    );
    refine_continuous_bristle_real_physics(
        &fitted_chars,
        &mut best_mat,
        work_size,
        cfg.seed,
        plate.is_rubbing_inverted,
    );

    // 阶段 4：聚合提炼 MasterStyleDNA + MaterialRig（横竖粗细、扛肩倾角、相对高宽比、左右收放、视觉重心）
    let mut dna = resolve_master_style_dna(&cfg.script, cfg.master_hint.as_deref());
    dna.id = format!("fitted_{}", cfg.script);
    dna.display_name = format!("真迹逆向拟合 ({})", cfg.script);
    let eff_width_of = |st: &PlannedStroke| -> f32 {
        let mut s = 0.0f32;
        let mut c = 0usize;
        for pt in &st.points {
            if let (Some(wl), Some(wr)) = (pt.width_left, pt.width_right) {
                s += wl + wr;
                c += 1;
            }
        }
        if c > 0 {
            (s / c as f32).max(1.0)
        } else {
            st.brush_size_px.max(1.0)
        }
    };
    let mut heng_w_sum = 0.0f32;
    let mut heng_cnt = 0usize;
    let mut shu_w_sum = 0.0f32;
    let mut shu_cnt = 0usize;
    let mut heng_tilts: Vec<f32> = Vec::new();
    let mut shu_slants: Vec<f32> = Vec::new();
    let mut rel_aspects: Vec<f32> = Vec::new();
    let mut palace_deltas: Vec<f32> = Vec::new();
    let mut lr_deltas: Vec<f32> = Vec::new();
    let mut cg_ys: Vec<f32> = Vec::new();
    let mut press_mods: Vec<f32> = Vec::new();

    for fc in &fitted_chars {
        let high_conf = fc.topology_source == "skeleton_prior" && fc.final_metrics.soft_iou >= 0.65;
        let mut fx0 = f32::INFINITY;
        let mut fy0 = f32::INFINITY;
        let mut fx1 = f32::NEG_INFINITY;
        let mut fy1 = f32::NEG_INFINITY;
        let mut s0x0 = f32::INFINITY;
        let mut s0x1 = f32::NEG_INFINITY;
        let mut s1x0 = f32::INFINITY;
        let mut s1x1 = f32::NEG_INFINITY;

        for st in &fc.strokes {
            let ew = eff_width_of(st);
            match st.kind {
                StrokeKind::Heng => {
                    heng_w_sum += ew;
                    heng_cnt += 1;
                    if high_conf && st.points.len() >= 2 {
                        let p0 = &st.points[0];
                        let p1 = &st.points[st.points.len() - 1];
                        let dx = p1.x - p0.x;
                        let dy = p1.y - p0.y;
                        if dx >= (ws as f32 * 0.11).max(7.0) {
                            let deg = (-dy).atan2(dx).to_degrees().clamp(-8.0, 20.0);
                            heng_tilts.push(deg);
                        }
                    }
                }
                StrokeKind::Shu => {
                    shu_w_sum += ew;
                    shu_cnt += 1;
                    if high_conf && st.points.len() >= 2 {
                        let p0 = &st.points[0];
                        let p1 = &st.points[st.points.len() - 1];
                        let dx = p1.x - p0.x;
                        let dy = p1.y - p0.y;
                        if dy >= (ws as f32 * 0.22).max(14.0) {
                            let deg = dx.atan2(dy).to_degrees().clamp(-12.0, 12.0);
                            shu_slants.push(deg);
                        }
                    }
                }
                _ => {}
            }
            if high_conf && st.points.len() >= 5 {
                let mut pw: Vec<f32> = st
                    .points
                    .iter()
                    .filter_map(|pt| match (pt.width_left, pt.width_right) {
                        (Some(wl), Some(wr)) => Some((wl + wr).max(0.5)),
                        _ => None,
                    })
                    .collect();
                if pw.len() >= 5 {
                    pw.sort_by(|a, b| a.total_cmp(b));
                    let p15 = pw[pw.len() / 6];
                    let p50 = pw[pw.len() / 2].max(0.5);
                    let p90 = pw[(pw.len() * 9) / 10];
                    press_mods.push(((p90 - p15) / p50).clamp(0.0, 2.2));
                }
            }
            for pt in &st.points {
                fx0 = fx0.min(pt.x);
                fy0 = fy0.min(pt.y);
                fx1 = fx1.max(pt.x);
                fy1 = fy1.max(pt.y);
                if st.component_slot == 0 {
                    s0x0 = s0x0.min(pt.x);
                    s0x1 = s0x1.max(pt.x);
                } else if st.component_slot == 1 {
                    s1x0 = s1x0.min(pt.x);
                    s1x1 = s1x1.max(pt.x);
                }
            }
        }

        // 相对高宽比（消除字形本身宽窄偏差）与左右结构收放比反推
        if high_conf && fx1 > fx0 + 8.0 && fy1 > fy0 + 8.0 {
            if let Some(ch) = fc.ch.chars().next() {
                if let Some(rec) = lookup_hanzi_record(ch) {
                    let mut cx0 = f32::INFINITY;
                    let mut cy0 = f32::INFINITY;
                    let mut cx1 = f32::NEG_INFINITY;
                    let mut cy1 = f32::NEG_INFINITY;
                    let mut c0x0 = f32::INFINITY;
                    let mut c0x1 = f32::NEG_INFINITY;
                    let mut c1x0 = f32::INFINITY;
                    let mut c1x1 = f32::NEG_INFINITY;
                    for (si, st) in rec.strokes.iter().enumerate() {
                        let slot = rec.comp_slots.get(si).copied().unwrap_or(255);
                        for p in st {
                            cx0 = cx0.min(p[0]);
                            cy0 = cy0.min(p[1]);
                            cx1 = cx1.max(p[0]);
                            cy1 = cy1.max(p[1]);
                            if slot == 0 {
                                c0x0 = c0x0.min(p[0]);
                                c0x1 = c0x1.max(p[0]);
                            } else if slot == 1 {
                                c1x0 = c1x0.min(p[0]);
                                c1x1 = c1x1.max(p[0]);
                            }
                        }
                    }
                    let cw = cx1 - cx0;
                    let ch_h = cy1 - cy0;
                    if cw > 0.25 && ch_h > 0.25 && fc.strokes.len() >= 4 {
                        let fit_ar = (fy1 - fy0) / (fx1 - fx0).max(1.0);
                        let can_ar = ch_h / cw;
                        let rel_ar = (fit_ar / can_ar).clamp(0.62, 1.48);
                        rel_aspects.push(rel_ar);

                        // 中宫收放反推：比较拟合笔画相对字心的归一化径向均距与标准骨架径向均距
                        let fcx = (fx0 + fx1) * 0.5;
                        let fcy = (fy0 + fy1) * 0.5;
                        let fdiag = ((fx1 - fx0).hypot(fy1 - fy0)).max(1.0);
                        let mut fr_sum = 0.0f32;
                        let mut fr_cnt = 0usize;
                        for st in &fc.strokes {
                            for pt in &st.points {
                                fr_sum += (pt.x - fcx).hypot(pt.y - fcy) / fdiag;
                                fr_cnt += 1;
                            }
                        }
                        let ccx = (cx0 + cx1) * 0.5;
                        let ccy = (cy0 + cy1) * 0.5;
                        let cdiag = cw.hypot(ch_h).max(1e-4);
                        let mut cr_sum = 0.0f32;
                        let mut cr_cnt = 0usize;
                        for st in &rec.strokes {
                            for p in st {
                                cr_sum += (p[0] - ccx).hypot(p[1] - ccy) / cdiag;
                                cr_cnt += 1;
                            }
                        }
                        if fr_cnt >= 8 && cr_cnt >= 8 {
                            let r_fit = fr_sum / fr_cnt as f32;
                            let r_can = (cr_sum / cr_cnt as f32).max(0.05);
                            palace_deltas.push(((r_fit - r_can) / r_can).clamp(-0.35, 0.35));
                        }
                    }
                    if rec.structure_kind == StructureKind::LeftRight
                        && s0x1 > s0x0
                        && s1x1 > s1x0
                        && c0x1 > c0x0
                        && c1x1 > c1x0
                    {
                        let fw0 = s0x1 - s0x0;
                        let fw1 = s1x1 - s1x0;
                        let cw0 = c0x1 - c0x0;
                        let cw1 = c1x1 - c1x0;
                        let fit_l = fw0 / (fw0 + fw1).max(1.0);
                        let can_l = cw0 / (cw0 + cw1).max(1e-4);
                        lr_deltas.push(can_l - fit_l);
                    }
                }
            }
        }

        // 视觉墨量重心 Y
        if fc.target_work_ink.len() == ws * ws {
            let mut sum_ink = 0.0f32;
            let mut sum_y = 0.0f32;
            let mut iy0 = ws;
            let mut iy1 = 0usize;
            for y in 0..ws {
                for x in 0..ws {
                    let v = fc.target_work_ink[y * ws + x];
                    if v > 0.15 {
                        sum_ink += v;
                        sum_y += v * y as f32;
                        iy0 = iy0.min(y);
                        iy1 = iy1.max(y);
                    }
                }
            }
            if sum_ink > 10.0 && iy1 > iy0 + 8 {
                let cy = (sum_y / sum_ink - iy0 as f32) / (iy1 - iy0) as f32;
                cg_ys.push(cy.clamp(0.32, 0.68));
            }
        }
    }
    if heng_cnt > 0 && shu_cnt > 0 {
        let avg_h = heng_w_sum / heng_cnt as f32;
        let avg_s = shu_w_sum / shu_cnt as f32;
        let mean_w = ((avg_h + avg_s) * 0.5).max(1.0);
        dna.stroke_metrics.heng_weight = (avg_h / mean_w).clamp(0.55, 1.45);
        dna.stroke_metrics.shu_weight = (avg_s / mean_w).clamp(0.65, 1.55);
    }
    if heng_tilts.len() >= 2 {
        heng_tilts.sort_by(|a, b| a.total_cmp(b));
        let med_tilt = heng_tilts[heng_tilts.len() / 2];
        dna.stroke_metrics.heng_tilt_deg =
            (med_tilt * 0.80 + dna.stroke_metrics.heng_tilt_deg * 0.20).clamp(-4.0, 16.0);
    }
    if !rel_aspects.is_empty() {
        rel_aspects.sort_by(|a, b| a.total_cmp(b));
        let med_ar = rel_aspects[rel_aspects.len() / 2];
        dna.structure.aspect_ratio =
            (med_ar * 0.78 + dna.structure.aspect_ratio * 0.22).clamp(0.66, 1.38);
    }
    if !lr_deltas.is_empty() {
        lr_deltas.sort_by(|a, b| a.total_cmp(b));
        let med_lr = lr_deltas[lr_deltas.len() / 2];
        dna.structure.lr_balance = (dna.structure.lr_balance * 0.35
            + (med_lr * 2.5).clamp(-0.35, 0.45) * 0.65)
            .clamp(-0.35, 0.45);
    }
    // 经验贝叶斯小样本收缩权重（借鉴 Mogu OS）：样本少时向书风基座收缩防过拟合，样本充足时逼近真迹实测
    let eb_n = fitted_chars.len() as f32;
    let eb_w = (eb_n / (eb_n + 6.0)).clamp(0.42, 0.86);
    if !cg_ys.is_empty() {
        cg_ys.sort_by(|a, b| a.total_cmp(b));
        let med_cg = cg_ys[cg_ys.len() / 2];
        dna.temperament.center_of_gravity_y =
            (med_cg * eb_w + dna.temperament.center_of_gravity_y * (1.0 - eb_w)).clamp(0.38, 0.60);
    }
    if shu_slants.len() >= 2 {
        shu_slants.sort_by(|a, b| a.total_cmp(b));
        let med_slant = shu_slants[shu_slants.len() / 2];
        dna.temperament.axis_slant_deg =
            (med_slant * eb_w + dna.temperament.axis_slant_deg * (1.0 - eb_w)).clamp(-10.0, 10.0);
    }
    if !palace_deltas.is_empty() {
        palace_deltas.sort_by(|a, b| a.total_cmp(b));
        let med_pal = palace_deltas[palace_deltas.len() / 2];
        let pal_w = (eb_w * 0.92).clamp(0.38, 0.80);
        dna.temperament.palace_tension = (dna.temperament.palace_tension * (1.0 - pal_w)
            + (med_pal * 3.2).clamp(-0.90, 0.90) * pal_w)
            .clamp(-0.95, 0.95);
    }
    if press_mods.len() >= 3 {
        press_mods.sort_by(|a, b| a.total_cmp(b));
        let med_mod = press_mods[press_mods.len() / 2];
        // 将实测笔宽起伏比 (0.15..1.20) 映射到提按幅度 (0.25..0.92)
        let est_amp = (0.22 + med_mod * 0.58).clamp(0.25, 0.92);
        dna.brushwork.press_lift_amp =
            (est_amp * eb_w + dna.brushwork.press_lift_amp * (1.0 - eb_w)).clamp(0.22, 0.95);
    }
    dna.style_brief.push(format!(
        "反演结字DNA：扛肩 {:.1}° | 高宽比 {:.2} | 中宫 {:+.2} | 轴倾 {:+.1}° | 提按 {:.2} | 横竖比 {:.2}/{:.2} | 左右收放 {:+.2} | 重心Y {:.2}",
        dna.stroke_metrics.heng_tilt_deg,
        dna.structure.aspect_ratio,
        dna.temperament.palace_tension,
        dna.temperament.axis_slant_deg,
        dna.brushwork.press_lift_amp,
        dna.stroke_metrics.heng_weight,
        dna.stroke_metrics.shu_weight,
        dna.structure.lr_balance,
        dna.temperament.center_of_gravity_y
    ));

    // 汇总拟合出的毛笔切角、扁平度与侧锋倾倒占比，回写至 MasterStyleDNA 与总报告
    let mut total_fitted_strokes = 0usize;
    let mut chisel_strokes = 0usize;
    let mut entry_chisel_strokes = 0usize;
    let mut side_tilt_strokes = 0usize;
    let mut ang_sin2 = 0.0f64;
    let mut ang_cos2 = 0.0f64;
    let mut nib_ar_sum = 0.0f64;
    let mut nib_ar_cnt = 0usize;
    for fc in &fitted_chars {
        for st in &fc.strokes {
            total_fitted_strokes += 1;
            let has_chisel = st
                .points
                .iter()
                .any(|p| p.nib_ar.is_some_and(|a| a < 0.85) || p.nib_angle_deg.is_some());
            if has_chisel {
                chisel_strokes += 1;
            }
            if st
                .points
                .first()
                .is_some_and(|p| p.nib_ar.is_some_and(|a| a < 0.70))
            {
                entry_chisel_strokes += 1;
            }
            if st.points.iter().any(|p| p.tilt_x.hypot(p.tilt_y) > 0.12) {
                side_tilt_strokes += 1;
            }
            for pt in &st.points {
                if let Some(ang) = pt.nib_angle_deg {
                    let r2 = (ang as f64).to_radians() * 2.0;
                    ang_sin2 += r2.sin();
                    ang_cos2 += r2.cos();
                }
                if let Some(ar) = pt.nib_ar {
                    if ar < 0.90 {
                        nib_ar_sum += ar as f64;
                        nib_ar_cnt += 1;
                    }
                }
            }
        }
    }
    let denom_st = total_fitted_strokes.max(1) as f32;
    let chisel_ratio = chisel_strokes as f32 / denom_st;
    let entry_chisel_ratio = entry_chisel_strokes as f32 / denom_st;
    let side_brush_ratio = side_tilt_strokes as f32 / denom_st;
    let fitted_nib_angle_deg = if (ang_sin2 * ang_sin2 + ang_cos2 * ang_cos2).sqrt() > 0.5 {
        Some(
            ((0.5 * ang_sin2.atan2(ang_cos2))
                .to_degrees()
                .rem_euclid(180.0)) as f32,
        )
    } else {
        None
    };
    let fitted_nib_ar = if nib_ar_cnt > 0 {
        Some((nib_ar_sum / nib_ar_cnt as f64) as f32)
    } else {
        None
    };
    if side_brush_ratio >= 0.35 {
        dna.brushwork.default_edge = "cefeng".into();
    }
    if chisel_ratio >= 0.35 && fitted_nib_ar.is_some_and(|a| a < 0.62) {
        dna.brushwork.corner_style = "square_chisel".into();
        if entry_chisel_ratio >= 0.30 {
            dna.brushwork.default_entry = "lufeng".into();
        }
    }
    if let Some(ang) = fitted_nib_angle_deg {
        let ar_val = fitted_nib_ar.unwrap_or(0.50);
        dna.style_brief.push(format!(
            "拟合笔锋主切角 {:.0}°（扁平度 {:.2}，方切占比 {:.0}%，侧锋占比 {:.0}%）",
            ang,
            ar_val,
            chisel_ratio * 100.0,
            side_brush_ratio * 100.0
        ));
    } else if side_brush_ratio >= 0.15 {
        dna.style_brief.push(format!(
            "拟合侧锋倾倒笔画占比 {:.0}%（以圆锋侧行为主）",
            side_brush_ratio * 100.0
        ));
    }

    let extracted_material_rig = MaterialRig {
        brush_name: best_mat.brush_name.clone(),
        paper_kind: best_mat.paper_kind.clone(),
        ink_glue: if best_mat.water_load > 0.65 {
            "zhangmo".into()
        } else {
            "songyan".into()
        },
        water_load: best_mat.water_load,
        tip_ink: best_mat.tip_ink,
        belly_ink: best_mat.belly_ink,
    };

    let n_f = fitted_chars.len().max(1) as f32;
    let mean_initial_loss = fitted_chars
        .iter()
        .map(|c| c.warm_start_metrics.total_loss)
        .sum::<f32>()
        / n_f;
    let mean_final_loss = fitted_chars
        .iter()
        .map(|c| c.final_metrics.total_loss)
        .sum::<f32>()
        / n_f;
    let mean_final_iou = fitted_chars
        .iter()
        .map(|c| c.final_metrics.soft_iou)
        .sum::<f32>()
        / n_f;
    let mean_final_l1 = fitted_chars
        .iter()
        .map(|c| c.final_metrics.l1_fine)
        .sum::<f32>()
        / n_f;
    let total_inner_iterations = fitted_chars.iter().map(|c| c.iterations).sum();
    let harvested_radicals = harvest_radical_prototypes(&fitted_chars);

    FitPlateResult {
        text: text.to_string(),
        script: cfg.script.clone(),
        work_size_px: work_size,
        seal_pixels_removed: plate.seal_pixels_removed,
        paper_rgb: plate.paper_rgb,
        is_rubbing_inverted: plate.is_rubbing_inverted,
        fitted_material: best_mat,
        extracted_material_rig,
        extracted_dna: dna,
        mean_initial_loss,
        mean_final_loss,
        mean_final_iou,
        mean_final_l1,
        outer_evaluations,
        total_inner_iterations,
        elapsed_ms: t0.elapsed().as_millis() as u64,
        fitted_nib_angle_deg,
        fitted_nib_ar,
        side_brush_ratio,
        harvested_radicals,
        characters: fitted_chars,
    }
}

/// 整版蘸墨衰减锯齿模型（Piecewise Exponential Sawtooth）：
/// 按阅读顺序统计每字平均墨迹深度、局部脊宽代理与飞白空隙率，检测蘸墨跳变点，
/// 返回每字局部含墨倍率 `eta_k in [0.75, 1.25]`，剥离单页涨墨/枯笔波动对固有骨架压感的污染。
pub fn estimate_plate_ink_dip_multipliers(glyph_ink_maps: &[Vec<f32>]) -> Vec<f32> {
    let m = glyph_ink_maps.len();
    if m == 0 {
        return Vec::new();
    }
    if m < 3 {
        return vec![1.0; m];
    }
    let mut depths = Vec::with_capacity(m);
    let mut flying_white = Vec::with_capacity(m);
    for ink in glyph_ink_maps {
        let mut fg_sum = 0.0f32;
        let mut fg_cnt = 0usize;
        let mut mid_cnt = 0usize;
        for &v in ink {
            if v > 0.12 {
                fg_sum += v;
                fg_cnt += 1;
                if v < 0.55 {
                    mid_cnt += 1;
                }
            }
        }
        let d = if fg_cnt > 0 {
            fg_sum / fg_cnt as f32
        } else {
            0.5
        };
        let fw = if fg_cnt > 0 {
            mid_cnt as f32 / fg_cnt as f32
        } else {
            0.0
        };
        depths.push(d);
        flying_white.push(fw);
    }
    let mut sorted_d = depths.clone();
    sorted_d.sort_by(|a, b| a.total_cmp(b));
    let med_d = sorted_d[m / 2].max(0.15);

    // Detect ink-dip changepoints where depth jumps up and flying-white drops
    let mut seg_start = 0usize;
    let mut mults = vec![1.0f32; m];
    for k in 0..m {
        if k > 0 && (depths[k] - depths[k - 1] > 0.08 && flying_white[k] < flying_white[k - 1]) {
            seg_start = k;
        }
        let steps_since_dip = (k - seg_start) as f32;
        let decay_prior = (-0.055 * steps_since_dip).exp();
        let obs_ratio = (depths[k] / med_d).clamp(0.75, 1.25);
        // Blend observed depth ratio with piecewise exponential sawtooth decay
        let eta =
            (0.65 * obs_ratio + 0.35 * (1.08 * decay_prior).clamp(0.78, 1.20)).clamp(0.75, 1.25);
        mults[k] = eta;
    }
    mults
}

/// 整帖级连续 6 维虚拟毛笔毫性解析初始化 + 压感规范固定（Gauge-Fixing）。
///
/// 1. 依据全帖笔画的粗细起伏动态范围、折笔锐利度、水晕/核心比与飞白率解析估计连续毫性
///    $(\kappa_s,
/// 2. 对全帖压感执行分位数规范固定（目标中位 $p_{50} pprox 0.44$、高分位 $p_{95} pprox 0.86$），
///    消除压感与笔径/刚度之间的尺度不可辨识漂移，同步更新 $z = 1 - p^{0.85}$。
pub fn initialize_continuous_bristle_and_gauge_fix(
    fitted_chars: &mut [FittedCharResult],
    mat: &mut FittedMaterialParams,
    is_rubbing_inverted: bool,
) {
    let base_prof = crate::bristle3d::BristleProfile::for_brush(&mat.brush_name, 16.0);
    let mut halo_sum = 0.0_f32;
    let mut feibai_sum = 0.0_f32;
    let mut mean_ink_sum = 0.0_f32;
    let mut char_cnt = 0usize;
    let mut all_pressures: Vec<f32> = Vec::new();
    let mut width_ratios: Vec<f32> = Vec::new();
    let mut sharp_corners = 0usize;
    let mut total_strokes = 0usize;

    for fc in fitted_chars.iter() {
        halo_sum += fc.target_stats.halo_to_core_ratio;
        feibai_sum += fc.target_stats.feibai_ratio;
        mean_ink_sum += fc.target_stats.mean_ink;
        char_cnt += 1;
        for st in &fc.strokes {
            total_strokes += 1;
            let mut w_min = f32::INFINITY;
            let mut w_max = 0.0_f32;
            for pt in &st.points {
                all_pressures.push(pt.pressure.clamp(0.08, 1.0));
                if let (Some(wl), Some(wr)) = (pt.width_left, pt.width_right) {
                    let w = (wl + wr).max(0.5);
                    w_min = w_min.min(w);
                    w_max = w_max.max(w);
                }
            }
            if w_max > 0.5 && w_min.is_finite() {
                width_ratios.push((w_min / w_max).clamp(0.05, 1.0));
            }
            if st.corner_style.contains("square") || st.corner_style.contains("chisel") {
                sharp_corners += 1;
            }
        }
    }

    let n_c = char_cnt.max(1) as f32;
    let avg_halo = halo_sum / n_c;
    let avg_feibai = feibai_sum / n_c;
    let avg_ink = mean_ink_sum / n_c;
    let sharp_ratio = sharp_corners as f32 / total_strokes.max(1) as f32;

    // 粗细极差越大说明提按弹性与锋颖锐度越高（硬毫/兼毫特征）；粗细浑厚均匀偏向羊毫
    let mean_taper = if !width_ratios.is_empty() {
        width_ratios.iter().sum::<f32>() / width_ratios.len() as f32
    } else {
        0.55
    };
    let dynamic_taper = (1.0 - mean_taper).clamp(0.0, 0.9);

    let est_stiffness = (0.50 * base_prof.stiffness
        + 0.30 * (0.28 + 0.65 * dynamic_taper)
        + 0.20 * (0.35 + 0.55 * sharp_ratio))
        .clamp(0.15, 0.95);
    let est_rebound =
        (0.50 * base_prof.rebound_speed + 0.50 * (0.25 + 0.72 * est_stiffness)).clamp(0.20, 0.98);
    let est_tip_sharp = (0.45 * base_prof.tip_sharpness
        + 0.35 * (0.32 + 0.68 * dynamic_taper)
        + 0.20 * (0.40 + 0.55 * sharp_ratio))
        .clamp(0.30, 0.98);

    // 碑拓下含水/飞白/耗墨被二值化破坏，强向基础毫性先验收缩
    let mat_trust = if is_rubbing_inverted {
        0.15_f32
    } else {
        0.60_f32
    };
    let obs_water_cap =
        (0.72 + 1.15 * avg_halo.clamp(0.0, 0.9) + 0.35 * mat.water_load).clamp(0.55, 1.85);
    let obs_split_thr = (0.52 - 0.85 * avg_feibai.clamp(0.0, 0.40)).clamp(0.18, 0.65);
    let obs_depletion =
        (0.18 + 0.45 * avg_feibai.clamp(0.0, 0.5) + 0.25 * (1.0 - avg_ink).clamp(0.0, 0.7))
            .clamp(0.05, 1.50);

    mat.stiffness = Some(est_stiffness);
    mat.rebound_speed = Some(est_rebound);
    mat.tip_sharpness = Some(est_tip_sharp);
    mat.water_capacity_mul = Some(
        (mat_trust * obs_water_cap + (1.0 - mat_trust) * base_prof.water_capacity_mul)
            .clamp(0.55, 1.85),
    );
    mat.split_threshold = Some(
        (mat_trust * obs_split_thr + (1.0 - mat_trust) * base_prof.split_threshold)
            .clamp(0.18, 0.65),
    );
    mat.depletion_scale =
        Some((mat_trust * obs_depletion + (1.0 - mat_trust) * 0.28).clamp(0.05, 1.50));

    // 整帖压感规范固定（Gauge-Fixing：当样本量 >= 16 时线性仿射校准至 p50≈0.44, p95≈0.86）
    if all_pressures.len() >= 16 {
        all_pressures.sort_by(|a, b| a.total_cmp(b));
        let p50 = all_pressures[all_pressures.len() / 2];
        let p95 = all_pressures[(all_pressures.len() * 95) / 100];
        let span = (p95 - p50).max(0.08);
        // 温和阻尼（0.50 混合），防止破坏已对齐的真实物理压感梯度
        for fc in fitted_chars.iter_mut() {
            for st in &mut fc.strokes {
                for pt in &mut st.points {
                    let norm_p = (0.44 + (pt.pressure - p50) * (0.42 / span)).clamp(0.10, 1.0);
                    let blended = (0.50 * pt.pressure + 0.50 * norm_p).clamp(0.10, 1.0);
                    pt.pressure = blended;
                    pt.z = (1.0 - blended.powf(0.85)).clamp(0.04, 0.90);
                }
            }
        }
    }
}

/// 整帖级连续毫性真实物理引擎闭环 1 轮坐标精校：
/// 在代表性高置信度范字上，直接通过 `InkPhysicsWorld` 真实 3D 笔毫仿真微调
/// `(stiffness, tip_sharpness, depletion_scale)`，严格零回退提交，打破开环猜测。
pub fn refine_continuous_bristle_real_physics(
    fitted_chars: &[FittedCharResult],
    mat: &mut FittedMaterialParams,
    work_size: u32,
    seed: u64,
    is_rubbing_inverted: bool,
) {
    let ws = work_size as usize;
    let Some(exemplar) = fitted_chars
        .iter()
        .filter(|c| !c.strokes.is_empty() && c.target_work_ink.len() == ws * ws)
        .max_by(|a, b| {
            a.final_metrics
                .soft_iou
                .total_cmp(&b.final_metrics.soft_iou)
        })
    else {
        return;
    };
    let mut unit_mat = mat.clone();
    unit_mat.size_scale = 1.0;

    let base_ink = render_strokes_to_ink_map(&exemplar.strokes, &unit_mat, work_size, seed);
    let mut best_loss = evaluate_fit_loss(
        &base_ink,
        &exemplar.target_work_ink,
        exemplar.target_stats,
        ws,
        0.0,
    )
    .total_loss;

    // 1. 刚度 stiffness 坐标微调（几何敏感，真迹与碑拓均有效）
    if let Some(s0) = unit_mat.stiffness {
        for delta in [-0.12_f32, 0.12_f32] {
            let mut cand = unit_mat.clone();
            cand.stiffness = Some((s0 + delta).clamp(0.15, 0.95));
            let ink = render_strokes_to_ink_map(&exemplar.strokes, &cand, work_size, seed);
            let l = evaluate_fit_loss(
                &ink,
                &exemplar.target_work_ink,
                exemplar.target_stats,
                ws,
                0.0,
            )
            .total_loss;
            if l + 1e-4 < best_loss {
                best_loss = l;
                unit_mat.stiffness = cand.stiffness;
                break;
            }
        }
    }
    // 2. 锋颖锐度 tip_sharpness 坐标微调
    if let Some(t0) = unit_mat.tip_sharpness {
        for delta in [-0.12_f32, 0.12_f32] {
            let mut cand = unit_mat.clone();
            cand.tip_sharpness = Some((t0 + delta).clamp(0.30, 0.98));
            let ink = render_strokes_to_ink_map(&exemplar.strokes, &cand, work_size, seed);
            let l = evaluate_fit_loss(
                &ink,
                &exemplar.target_work_ink,
                exemplar.target_stats,
                ws,
                0.0,
            )
            .total_loss;
            if l + 1e-4 < best_loss {
                best_loss = l;
                unit_mat.tip_sharpness = cand.tip_sharpness;
                break;
            }
        }
    }
    // 3. 耗墨衰减 depletion_scale 仅在非碑拓纸本真迹下精校
    if !is_rubbing_inverted {
        if let Some(d0) = unit_mat.depletion_scale {
            for delta in [-0.10_f32, 0.10_f32] {
                let mut cand = unit_mat.clone();
                cand.depletion_scale = Some((d0 + delta).clamp(0.05, 1.50));
                let ink = render_strokes_to_ink_map(&exemplar.strokes, &cand, work_size, seed);
                let l = evaluate_fit_loss(
                    &ink,
                    &exemplar.target_work_ink,
                    exemplar.target_stats,
                    ws,
                    0.0,
                )
                .total_loss;
                if l + 1e-4 < best_loss {
                    unit_mat.depletion_scale = cand.depletion_scale;
                    break;
                }
            }
        }
    }

    mat.stiffness = unit_mat.stiffness;
    mat.tip_sharpness = unit_mat.tip_sharpness;
    mat.depletion_scale = unit_mat.depletion_scale;
}
