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
        let cw = (crop.w.max(1)) as f32;
        let ch = (crop.h.max(1)) as f32;
        let ws = work_size.max(1) as f32;
        let scale = ws / cw.max(ch);
        let scaled_w = (cw * scale).clamp(1.0, ws);
        let scaled_h = (ch * scale).clamp(1.0, ws);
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

/// 基于 2D 积分图的掩码局部背景均值估计（消除纸折暗带与不均匀光照，同时避免浓墨拉低局部纸白）。
fn compute_local_background_luma(
    lumas: &[f32],
    bg_mask: &[u8],
    w: usize,
    h: usize,
    radius: usize,
    fallback_luma: f32,
) -> Vec<f32> {
    let stride = w + 1;
    let mut sum_val = vec![0.0f64; (h + 1) * stride];
    let mut sum_cnt = vec![0u32; (h + 1) * stride];
    for y in 0..h {
        let mut row_v = 0.0f64;
        let mut row_c = 0u32;
        let r_off = y * w;
        let p_cur = (y + 1) * stride;
        let p_prv = y * stride;
        for x in 0..w {
            if bg_mask[r_off + x] != 0 {
                row_v += f64::from(lumas[r_off + x]);
                row_c += 1;
            }
            sum_val[p_cur + x + 1] = sum_val[p_prv + x + 1] + row_v;
            sum_cnt[p_cur + x + 1] = sum_cnt[p_prv + x + 1] + row_c;
        }
    }

    let mut out = vec![fallback_luma; w * h];
    for y in 0..h {
        let y0 = y.saturating_sub(radius);
        let y1 = (y + radius + 1).min(h);
        let r0 = y0 * stride;
        let r1 = y1 * stride;
        let o_row = y * w;
        for x in 0..w {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius + 1).min(w);
            let cnt = sum_cnt[r1 + x1] + sum_cnt[r0 + x0] - sum_cnt[r1 + x0] - sum_cnt[r0 + x1];
            if cnt >= 12 {
                let sv = sum_val[r1 + x1] + sum_val[r0 + x0] - sum_val[r1 + x0] - sum_val[r0 + x1];
                let local_avg = (sv / f64::from(cnt)) as f32;
                out[o_row + x] = local_avg * 0.80 + fallback_luma * 0.20;
            }
        }
    }
    out
}

/// 阶段 1：纸底色估计 + 2D 积分图局部光照/纸折归一化 + 朱砂印章剔除 + 连续墨韵吸光度图提取。
pub fn preprocess_calligraphy_plate(rgba: &[u8], width: u32, height: u32) -> PreprocessedPlate {
    let w = width as usize;
    let h = height as usize;
    let n = w * h;
    if n == 0 || rgba.len() < n * 4 {
        return PreprocessedPlate {
            width,
            height,
            paper_rgb: [244, 238, 224],
            is_rubbing_inverted: false,
            ink_map: Vec::new(),
            clean_rgba: Vec::new(),
            seal_pixels_removed: 0,
        };
    }

    // 抽样估计背景与前景亮度分布，自动区分「白底黑字墨迹本」与「黑底白字碑刻拓本」
    let stride = (n / 8192).max(1);
    let mut rs = Vec::with_capacity(n / stride + 1);
    let mut gs = Vec::with_capacity(n / stride + 1);
    let mut bs = Vec::with_capacity(n / stride + 1);
    let mut lumas_sample = Vec::with_capacity(n / stride + 1);
    for i in (0..n).step_by(stride) {
        let o = i * 4;
        let (r, g, b) = (rgba[o], rgba[o + 1], rgba[o + 2]);
        let is_red = r > g.saturating_add(32) && r > b.saturating_add(45) && r > 90;
        if !is_red {
            rs.push(r);
            gs.push(g);
            bs.push(b);
            lumas_sample.push(0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32);
        }
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    lumas_sample.sort_by(|a, b| a.total_cmp(b));
    let pick_u8 = |v: &[u8], pct: usize, fb: u8| -> u8 {
        if v.is_empty() {
            fb
        } else {
            v[((v.len() * pct) / 100).min(v.len() - 1)]
        }
    };
    let pick_f32 = |v: &[f32], pct: usize, fb: f32| -> f32 {
        if v.is_empty() {
            fb
        } else {
            v[((v.len() * pct) / 100).min(v.len() - 1)]
        }
    };

    let luma_p04 = pick_f32(&lumas_sample, 4, 30.0);
    let luma_p50 = pick_f32(&lumas_sample, 50, 220.0);
    let luma_p99 = pick_f32(&lumas_sample, 99, 240.0);
    let bright_tail = (luma_p99 - luma_p50).max(0.0);
    let dark_tail = (luma_p50 - luma_p04).max(0.0);
    let is_rubbing_inverted =
        luma_p50 < 132.0 && bright_tail >= 24.0 && bright_tail > dark_tail * 1.05;

    let paper_rgb = if is_rubbing_inverted {
        [
            pick_u8(&rs, 50, 48),
            pick_u8(&gs, 50, 48),
            pick_u8(&bs, 50, 46),
        ]
    } else {
        [
            pick_u8(&rs, 85, 244).max(96),
            pick_u8(&gs, 85, 238).max(88),
            pick_u8(&bs, 85, 224).max(72),
        ]
    };
    let paper_luma =
        (0.299 * paper_rgb[0] as f32 + 0.587 * paper_rgb[1] as f32 + 0.114 * paper_rgb[2] as f32)
            .max(24.0);
    let rubbing_bg = pick_f32(&lumas_sample, 58, luma_p50);
    let rubbing_span = (luma_p99 - rubbing_bg).max(36.0);

    // 预扫描亮度与红印掩码，并构建局部背景光照场
    let mut luma_full = vec![paper_luma; n];
    let mut is_seal_mask = vec![0u8; n];
    let mut bg_mask = vec![0u8; n];
    let mut seal_pixels_removed = 0usize;

    for i in 0..n {
        let o = i * 4;
        let (r, g, b, a) = (rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]);
        let is_red_seal = r > g.saturating_add(20)
            && r > b.saturating_add(26)
            && r > 88
            && (r as f32 - g.max(b) as f32) / (r as f32 + 1.0) > 0.16;
        if is_red_seal || a < 16 {
            if is_red_seal {
                seal_pixels_removed += 1;
            }
            is_seal_mask[i] = 1;
            luma_full[i] = if is_rubbing_inverted {
                rubbing_bg
            } else {
                paper_luma
            };
        } else {
            let luma = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
            luma_full[i] = luma;
            if is_rubbing_inverted {
                if luma <= rubbing_bg + rubbing_span * 0.36 {
                    bg_mask[i] = 1;
                }
            } else if luma >= (paper_luma * 0.48).max(78.0) {
                bg_mask[i] = 1;
            }
        }
    }

    let bg_rad = (w.min(h) / 5).clamp(14, 44);
    let local_bg = if w >= 32 && h >= 32 {
        let coarse_bg = compute_local_background_luma(
            &luma_full,
            &bg_mask,
            w,
            h,
            bg_rad,
            if is_rubbing_inverted {
                rubbing_bg
            } else {
                paper_luma
            },
        );
        if is_rubbing_inverted {
            coarse_bg
        } else {
            // 二阶段平滑阴影/书缝折痕精校：把低梯度暗角与竖向折痕纳入细半径背景场，避免误判为墨列
            let mut bg_mask_fine = vec![0u8; n];
            let min_shadow_luma = (paper_luma * 0.42).max(70.0);
            for y in 0..h {
                let ym = y.saturating_sub(1);
                let yp = (y + 1).min(h - 1);
                let row = y * w;
                for x in 0..w {
                    let idx = row + x;
                    if is_seal_mask[idx] != 0 {
                        continue;
                    }
                    let luma = luma_full[idx];
                    let cbg = coarse_bg[idx].max(24.0);
                    let coarse_drop = (cbg - luma) / cbg;
                    if coarse_drop < 0.08 {
                        bg_mask_fine[idx] = 1;
                    } else if coarse_drop < 0.36 && luma >= min_shadow_luma {
                        let xm = x.saturating_sub(1);
                        let xp = (x + 1).min(w - 1);
                        let gx = (luma_full[row + xp] - luma_full[row + xm]).abs() * 0.5;
                        let gy = (luma_full[yp * w + x] - luma_full[ym * w + x]).abs() * 0.5;
                        if gx.max(gy) < 14.0 {
                            bg_mask_fine[idx] = 1;
                        }
                    }
                }
            }
            let bg_rad_fine = (bg_rad / 3).clamp(8, 12);
            compute_local_background_luma(&luma_full, &bg_mask_fine, w, h, bg_rad_fine, paper_luma)
        }
    } else {
        vec![
            if is_rubbing_inverted {
                rubbing_bg
            } else {
                paper_luma
            };
            n
        ]
    };

    let mut ink_map = vec![0.0f32; n];
    let mut clean_rgba = vec![0u8; n * 4];
    for i in 0..n {
        let o = i * 4;
        if is_seal_mask[i] != 0 {
            ink_map[i] = 0.0;
            clean_rgba[o] = 242;
            clean_rgba[o + 1] = 237;
            clean_rgba[o + 2] = 225;
            clean_rgba[o + 3] = 255;
        } else {
            let luma = luma_full[i];
            let lbg = local_bg[i];
            let abs_v = if is_rubbing_inverted {
                let raw = ((luma - lbg) / rubbing_span).clamp(0.0, 1.0);
                if raw < 0.16 {
                    0.0
                } else {
                    ((raw - 0.16) / 0.84).clamp(0.0, 1.0)
                }
            } else {
                let denom = lbg.max(24.0);
                let raw_abs = ((lbg - luma) / denom).clamp(0.0, 1.0);
                let floor = if paper_luma < 165.0 { 0.115 } else { 0.058 };
                if raw_abs < floor {
                    0.0
                } else {
                    ((raw_abs - floor) / (1.0 - floor)).clamp(0.0, 1.0)
                }
            };
            ink_map[i] = abs_v;
            let gray = ((1.0 - abs_v) * 242.0).clamp(0.0, 255.0) as u8;
            clean_rgba[o] = gray;
            clean_rgba[o + 1] = gray;
            clean_rgba[o + 2] = gray;
            clean_rgba[o + 3] = 255;
        }
    }

    // [P1-3] 极淡古墨 / 银灰枯笔自适应对比度拉伸与阶梯降阈重试：
    // 当前景检出占比 < 1.5% 时，阶梯下探 ΔL 阈值并做局部对比度拉伸，防止退化为无约束纯骨架先验
    if !is_rubbing_inverted && w >= 24 && h >= 24 {
        let fg_cnt = ink_map.iter().filter(|&&v| v > 0.12).count();
        if (fg_cnt as f32) / (n as f32) < 0.015 {
            let mut raw_drops = vec![0.0f32; n];
            let mut pos_drops: Vec<f32> = Vec::new();
            for i in 0..n {
                if is_seal_mask[i] != 0 {
                    continue;
                }
                let denom = local_bg[i].max(24.0);
                let d = ((local_bg[i] - luma_full[i]) / denom).clamp(0.0, 1.0);
                raw_drops[i] = d;
                if d > 0.018 {
                    pos_drops.push(d);
                }
            }
            if pos_drops.len() >= 24 {
                pos_drops.sort_by(|a, b| a.total_cmp(b));
                let p98 = pos_drops[(pos_drops.len() * 98) / 100];
                if p98 >= 0.045 {
                    for &try_floor in &[0.042f32, 0.030, 0.020] {
                        let span = (p98 - try_floor).max(0.035);
                        let mut trial = vec![0.0f32; n];
                        let mut trial_fg = 0usize;
                        for i in 0..n {
                            let d = raw_drops[i];
                            if d > try_floor {
                                let stretched = (((d - try_floor) / span).clamp(0.0, 1.0)) * 0.86;
                                trial[i] = stretched;
                                if stretched > 0.12 {
                                    trial_fg += 1;
                                }
                            }
                        }
                        // 3x3 孤立噪点抑制，避免降阈放大纸纹噪点
                        let mut cleaned = trial.clone();
                        for y in 1..(h - 1) {
                            let row = y * w;
                            for x in 1..(w - 1) {
                                let idx = row + x;
                                if trial[idx] > 0.0 {
                                    let mut nb = 0u32;
                                    for dy in -1isize..=1 {
                                        for dx in -1isize..=1 {
                                            if dx == 0 && dy == 0 {
                                                continue;
                                            }
                                            let ni = ((y as isize + dy) as usize) * w
                                                + (x as isize + dx) as usize;
                                            if trial[ni] > 0.10 {
                                                nb += 1;
                                            }
                                        }
                                    }
                                    if nb < 2 {
                                        cleaned[idx] = 0.0;
                                    }
                                }
                            }
                        }
                        let cleaned_fg = cleaned.iter().filter(|&&v| v > 0.12).count();
                        let ratio = cleaned_fg as f32 / n as f32;
                        if (0.014..=0.38).contains(&ratio) || trial_fg > fg_cnt * 2 {
                            ink_map = cleaned;
                            for (i, &ink_v) in ink_map.iter().enumerate().take(n) {
                                let o = i * 4;
                                let gray = ((1.0 - ink_v) * 242.0).clamp(0.0, 255.0) as u8;
                                clean_rgba[o] = gray;
                                clean_rgba[o + 1] = gray;
                                clean_rgba[o + 2] = gray;
                                clean_rgba[o + 3] = 255;
                            }
                            if ratio >= 0.018 {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    // [P1-1 / Gap 4] 边缘画景干扰自动剥离（剔除裁剪框擦边带入的虾钳/马鬃/竹叶/石边等非文字大连通域）
    strip_edge_painting_intruders(&mut ink_map, &mut clean_rgba, w, h);

    // 碑刻拓本去孤立石花噪点（3x3 邻域内有效墨点 < 2 的孤立白点清零）
    if is_rubbing_inverted && w >= 3 && h >= 3 {
        let orig = ink_map.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let idx = y * w + x;
                if orig[idx] > 0.0 {
                    let mut nbr = 0u32;
                    for dy in -1isize..=1 {
                        for dx in -1isize..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let ni = ((y as isize + dy) as usize) * w + (x as isize + dx) as usize;
                            if orig[ni] > 0.14 {
                                nbr += 1;
                            }
                        }
                    }
                    if nbr < 3 {
                        ink_map[idx] = 0.0;
                        let o = idx * 4;
                        clean_rgba[o] = 242;
                        clean_rgba[o + 1] = 237;
                        clean_rgba[o + 2] = 225;
                    }
                }
            }
        }
    }

    deskew_plate_if_needed(&mut ink_map, &mut clean_rgba, w, h);

    PreprocessedPlate {
        width,
        height,
        paper_rgb,
        is_rubbing_inverted,
        ink_map,
        clean_rgba,
        seal_pixels_removed,
    }
}

/// 边缘画景干扰自动剥离（与朱砂印章剔除平级）：
/// 对触碰图像四边（距边 <= 2px）的墨迹连通域做面积占比、长细比与主轴离群度联合判定，
/// 将擦边带入的虾钳、马鬃、枝条或石边掩膜清零，防止其误占字格或触发稠密大块 O(N*Area) 性能悬崖。
fn strip_edge_painting_intruders(ink_map: &mut [f32], clean_rgba: &mut [u8], w: usize, h: usize) {
    let n = w * h;
    if w < 48 || h < 48 || ink_map.len() < n || clean_rgba.len() < n * 4 {
        return;
    }
    let mut visited = vec![0u8; n];
    struct CcInfo {
        pixels: Vec<usize>,
        min_x: usize,
        max_x: usize,
        min_y: usize,
        max_y: usize,
        touches_border: bool,
    }
    let mut comps: Vec<CcInfo> = Vec::new();
    let mut total_ink_px = 0usize;
    let mut queue: Vec<usize> = Vec::with_capacity(256);

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let idx = row + x;
            if visited[idx] != 0 || ink_map[idx] <= 0.14 {
                continue;
            }
            visited[idx] = 1;
            queue.clear();
            queue.push(idx);
            let mut pixels = Vec::with_capacity(64);
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (x, x, y, y);
            let mut touches_border = x <= 2 || x + 3 >= w || y <= 2 || y + 3 >= h;
            let mut head = 0usize;
            while head < queue.len() {
                let cur = queue[head];
                head += 1;
                pixels.push(cur);
                let cx = cur % w;
                let cy = cur / w;
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);
                if cx <= 2 || cx + 3 >= w || cy <= 2 || cy + 3 >= h {
                    touches_border = true;
                }
                let y0 = cy.saturating_sub(1);
                let y1 = (cy + 1).min(h - 1);
                let x0 = cx.saturating_sub(1);
                let x1 = (cx + 1).min(w - 1);
                for ny in y0..=y1 {
                    let nrow = ny * w;
                    for nx in x0..=x1 {
                        let ni = nrow + nx;
                        if visited[ni] == 0 && ink_map[ni] > 0.14 {
                            visited[ni] = 1;
                            queue.push(ni);
                        }
                    }
                }
            }
            total_ink_px += pixels.len();
            comps.push(CcInfo {
                pixels,
                min_x,
                max_x,
                min_y,
                max_y,
                touches_border,
            });
        }
    }
    if comps.len() < 2 || total_ink_px < 40 {
        return;
    }

    // 仅在存在足够内部文字笔画时，才剔除触边异常画景，防止单字紧贴裁剪框被误删
    let interior_px: usize = comps
        .iter()
        .filter(|c| !c.touches_border)
        .map(|c| c.pixels.len())
        .sum();
    if interior_px < 36 {
        return;
    }
    let mut int_min_x = w;
    let mut int_max_x = 0usize;
    let mut int_min_y = h;
    let mut int_max_y = 0usize;
    for c in comps
        .iter()
        .filter(|c| !c.touches_border && c.pixels.len() >= 8)
    {
        int_min_x = int_min_x.min(c.min_x);
        int_max_x = int_max_x.max(c.max_x);
        int_min_y = int_min_y.min(c.min_y);
        int_max_y = int_max_y.max(c.max_y);
    }

    for c in &comps {
        if !c.touches_border {
            continue;
        }
        let bw = (c.max_x - c.min_x + 1) as f32;
        let bh = (c.max_y - c.min_y + 1) as f32;
        let bbox_area = bw * bh;
        let aspect = (bw / bh.max(1.0)).max(bh / bw.max(1.0));
        let area_ratio = c.pixels.len() as f32 / total_ink_px as f32;
        let fill = c.pixels.len() as f32 / bbox_area.max(1.0);

        // 1) 大块稠密画景（如马鬃/浓墨石角）：触边且占整图面积 > 12% 与墨量 > 18%
        let is_massive_blob = bbox_area > (n as f32) * 0.12 && area_ratio > 0.18 && fill > 0.32;
        // 2) 细长擦边画景（如虾钳/竹枝/枯藤）：触边、极高长细比且偏离内部文字主体带
        let outside_x =
            int_max_x > int_min_x && (c.max_x + 4 < int_min_x || c.min_x > int_max_x + 4);
        let outside_y =
            int_max_y > int_min_y && (c.max_y + 4 < int_min_y || c.min_y > int_max_y + 4);
        // 保护首末字外缘落于主体列带内的短横/点画（如齐白石题款首字「三」上方两横）
        let overlaps_x_band =
            int_max_x > int_min_x && c.max_x + 4 >= int_min_x && c.min_x <= int_max_x + 4;
        let overlaps_y_band =
            int_max_y > int_min_y && c.max_y + 4 >= int_min_y && c.min_y <= int_max_y + 4;
        let likely_char_cap_stroke = ((outside_y && overlaps_x_band)
            || (outside_x && overlaps_y_band))
            && bw <= (int_max_x.saturating_sub(int_min_x) as f32).max(24.0) * 1.15
            && area_ratio < 0.09
            && aspect < 6.5;
        let is_margin_intruder =
            (outside_x || outside_y) && c.pixels.len() >= 18 && !likely_char_cap_stroke;
        let is_long_edge_tendril =
            aspect > 3.8 && bw.max(bh) > (w.min(h) as f32) * 0.34 && area_ratio > 0.04;

        if is_massive_blob || is_margin_intruder || is_long_edge_tendril {
            for &px in &c.pixels {
                ink_map[px] = 0.0;
                let o = px * 4;
                clean_rgba[o] = 242;
                clean_rgba[o + 1] = 237;
                clean_rgba[o + 2] = 225;
                clean_rgba[o + 3] = 255;
            }
        }
    }

    // 3) 碑刻边缘游离细碎划痕净化（借鉴 Mogu v22：墨量占比 < 4.5% 且远离内部文字主体带中心）
    if int_max_x > int_min_x && int_max_y > int_min_y {
        let core_cx = 0.5 * (int_min_x + int_max_x) as f32;
        let core_cy = 0.5 * (int_min_y + int_max_y) as f32;
        let far_thresh = (w.min(h) as f32 * 0.36).max(28.0);
        for c in &comps {
            if c.touches_border || c.pixels.len() > 28 {
                continue;
            }
            let area_ratio = c.pixels.len() as f32 / total_ink_px as f32;
            if area_ratio >= 0.045 {
                continue;
            }
            let ccx = 0.5 * (c.min_x + c.max_x) as f32;
            let ccy = 0.5 * (c.min_y + c.max_y) as f32;
            let dist = (ccx - core_cx).hypot(ccy - core_cy);
            let outside_x = c.max_x + 6 < int_min_x || c.min_x > int_max_x + 6;
            let outside_y = c.max_y + 6 < int_min_y || c.min_y > int_max_y + 6;
            if (outside_x || outside_y) && dist > far_thresh {
                for &px in &c.pixels {
                    ink_map[px] = 0.0;
                    let o = px * 4;
                    clean_rgba[o] = 242;
                    clean_rgba[o + 1] = 237;
                    clean_rgba[o + 2] = 225;
                    clean_rgba[o + 3] = 255;
                }
            }
        }
    }
}

/// 投影方差法自动纠偏：当整页翻拍/扫描存在明显倾斜（≥2.2° 且纠偏后行列投影能量提升 ≥18%）时，
/// 对 `ink_map` 与 `clean_rgba` 执行双线性旋正，避免长卷多列因倾斜在 X 投影上互相叠合。
fn deskew_plate_if_needed(ink_map: &mut [f32], clean_rgba: &mut [u8], w: usize, h: usize) {
    if w < 120 || h < 120 || ink_map.len() < w * h || clean_rgba.len() < w * h * 4 {
        return;
    }
    let step = (w.max(h) / 160).max(1);
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    let mut pts: Vec<(f32, f32, f32)> = Vec::with_capacity(2048);
    let mut min_x = w;
    let mut max_x = 0usize;
    let mut min_y = h;
    let mut max_y = 0usize;
    for y in (0..h).step_by(step) {
        let row = y * w;
        for x in (0..w).step_by(step) {
            let v = ink_map[row + x];
            if v > 0.14 {
                pts.push((x as f32 - cx, y as f32 - cy, v));
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if pts.len() < 120 || max_x.saturating_sub(min_x).max(max_y.saturating_sub(min_y)) < 96 {
        return;
    }

    let diag = ((w * w + h * h) as f32).sqrt();
    let bin_w = (diag / 180.0).max(2.0);
    let n_bins = ((diag / bin_w).ceil() as usize + 4).max(16);
    let half_bins = (n_bins / 2) as f32;
    let mut hist_u = vec![0.0f32; n_bins];
    let mut hist_v = vec![0.0f32; n_bins];

    let mut score_angle = |deg: f32| -> f32 {
        hist_u.fill(0.0);
        hist_v.fill(0.0);
        let rad = deg.to_radians();
        let c = rad.cos();
        let s = rad.sin();
        let inv_bw = 1.0 / bin_w;
        for &(dx, dy, v) in &pts {
            let u = dx * c - dy * s;
            let vv = dx * s + dy * c;
            let bu = (u * inv_bw + half_bins).round() as isize;
            let bv = (vv * inv_bw + half_bins).round() as isize;
            if bu >= 0 && (bu as usize) < n_bins {
                hist_u[bu as usize] += v;
            }
            if bv >= 0 && (bv as usize) < n_bins {
                hist_v[bv as usize] += v;
            }
        }
        let eu: f32 = hist_u.iter().map(|&x| x * x).sum();
        let ev: f32 = hist_v.iter().map(|&x| x * x).sum();
        eu + ev
    };

    let score_0 = score_angle(0.0).max(1e-6);
    let mut best_deg = 0.0f32;
    let mut best_score = score_0;
    for k in -14..=14 {
        let deg = k as f32;
        let sc = score_angle(deg);
        if sc > best_score {
            best_score = sc;
            best_deg = deg;
        }
    }
    let coarse_deg = best_deg;
    for k in -4..=4 {
        let deg = coarse_deg + k as f32 * 0.25;
        let sc = score_angle(deg);
        if sc > best_score {
            best_score = sc;
            best_deg = deg;
        }
    }

    if best_deg.abs() < 2.2 || best_score <= score_0 * 1.18 {
        return;
    }

    let rad = best_deg.to_radians();
    let c = rad.cos();
    let s = rad.sin();
    let src_ink = ink_map.to_vec();
    let src_rgba = clean_rgba.to_vec();
    for y in 0..h {
        let ov = y as f32 - cy;
        let row = y * w;
        for x in 0..w {
            let ou = x as f32 - cx;
            let sx = ou * c + ov * s + cx;
            let sy = -ou * s + ov * c + cy;
            let idx = row + x;
            let o = idx * 4;
            if sx < 0.0 || sy < 0.0 || sx >= (w - 1) as f32 || sy >= (h - 1) as f32 {
                ink_map[idx] = 0.0;
                clean_rgba[o] = 242;
                clean_rgba[o + 1] = 237;
                clean_rgba[o + 2] = 225;
                clean_rgba[o + 3] = 255;
            } else {
                let x0 = sx.floor() as usize;
                let y0 = sy.floor() as usize;
                let fx = sx - x0 as f32;
                let fy = sy - y0 as f32;
                let i00 = y0 * w + x0;
                let i10 = i00 + 1;
                let i01 = i00 + w;
                let i11 = i01 + 1;
                let v = (src_ink[i00] * (1.0 - fx) + src_ink[i10] * fx) * (1.0 - fy)
                    + (src_ink[i01] * (1.0 - fx) + src_ink[i11] * fx) * fy;
                ink_map[idx] = v.clamp(0.0, 1.0);
                for ch in 0..3 {
                    let c00 = src_rgba[i00 * 4 + ch] as f32;
                    let c10 = src_rgba[i10 * 4 + ch] as f32;
                    let c01 = src_rgba[i01 * 4 + ch] as f32;
                    let c11 = src_rgba[i11 * 4 + ch] as f32;
                    let cv = (c00 * (1.0 - fx) + c10 * fx) * (1.0 - fy)
                        + (c01 * (1.0 - fx) + c11 * fx) * fy;
                    clean_rgba[o + ch] = cv.round().clamp(0.0, 255.0) as u8;
                }
                clean_rgba[o + 3] = 255;
            }
        }
    }
}

/// 合并距离过近的投影区间（避免左右/上下偏旁被误切成两个字）。
fn merge_close_spans(spans: &[(usize, usize)], max_gap: usize) -> Vec<(usize, usize)> {
    if spans.is_empty() {
        return Vec::new();
    }
    let mut out = vec![spans[0]];
    for &(s, e) in &spans[1..] {
        let last = out.last_mut().unwrap();
        if s <= last.1 + max_gap {
            last.1 = last.1.max(e);
        } else {
            out.push((s, e));
        }
    }
    out
}

fn find_1d_spans(proj: &[f32], thresh: f32, min_len: usize) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut in_span = false;
    let mut start = 0usize;
    for (i, &v) in proj.iter().enumerate() {
        if v > thresh {
            if !in_span {
                in_span = true;
                start = i;
            }
        } else if in_span {
            in_span = false;
            if i - start >= min_len {
                spans.push((start, i));
            }
        }
    }
    if in_span && proj.len() - start >= min_len {
        spans.push((start, proj.len()));
    }
    spans
}

/// 按期望切分数量智能合并最小间距区间（处理偏旁分离或字间距不均）。
fn merge_spans_to_target(
    mut spans: Vec<(usize, usize)>,
    target_count: usize,
) -> Vec<(usize, usize)> {
    while spans.len() > target_count && target_count > 0 {
        let mut best_idx = 0usize;
        let mut best_gap = usize::MAX;
        for i in 0..spans.len() - 1 {
            let gap = spans[i + 1].0.saturating_sub(spans[i].1);
            if gap < best_gap {
                best_gap = gap;
                best_idx = i;
            }
        }
        let merged = (spans[best_idx].0, spans[best_idx + 1].1);
        spans[best_idx] = merged;
        spans.remove(best_idx + 1);
    }
    spans
}

/// 阶段 1b：自动裁切整幅真迹中的每个单字包围盒（支持 `vertical_rtl` / `horizontal_ltr` / `horizontal_rtl` / `single_char`）。
pub fn segment_plate_characters(
    plate: &PreprocessedPlate,
    layout_mode: &str,
    expected_chars: usize,
) -> Vec<CharCropBox> {
    let w = plate.width as usize;
    let h = plate.height as usize;
    if w == 0 || h == 0 || plate.ink_map.is_empty() {
        return Vec::new();
    }

    let mut gx0 = w;
    let mut gy0 = h;
    let mut gx1 = 0usize;
    let mut gy1 = 0usize;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            if plate.ink_map[row + x] > 0.10 {
                gx0 = gx0.min(x);
                gy0 = gy0.min(y);
                gx1 = gx1.max(x + 1);
                gy1 = gy1.max(y + 1);
            }
        }
    }
    if gx0 >= gx1 || gy0 >= gy1 {
        return Vec::new();
    }

    let pad_box = |x0: usize, y0: usize, x1: usize, y1: usize, col: usize, row: usize| {
        let bw = x1.saturating_sub(x0).max(4);
        let bh = y1.saturating_sub(y0).max(4);
        let side = bw.max(bh);
        let pad = (side as f32 * 0.14).round() as usize;
        let cx = (x0 + x1) / 2;
        let cy = (y0 + y1) / 2;
        let half = side / 2 + pad;
        let rx0 = cx.saturating_sub(half);
        let ry0 = cy.saturating_sub(half);
        let rx1 = (cx + half).min(w);
        let ry1 = (cy + half).min(h);
        CharCropBox {
            x: rx0 as u32,
            y: ry0 as u32,
            w: rx1.saturating_sub(rx0).max(4) as u32,
            h: ry1.saturating_sub(ry0).max(4) as u32,
            col,
            row,
        }
    };

    if layout_mode == "single_char" || expected_chars == 1 {
        return vec![pad_box(gx0, gy0, gx1, gy1, 0, 0)];
    }

    struct LineBand {
        a0: usize,
        a1: usize,
        proj: Vec<f32>,
        ink0: usize,
        ink1: usize,
        spans: Vec<(usize, usize)>,
        has_merged: bool,
    }

    let apportion_targets = |weights: &[f32], total_chars: usize| -> Vec<usize> {
        let n = weights.len();
        let mut targets = vec![0usize; n];
        if total_chars == 0 || n == 0 {
            return targets;
        }
        if n == 1 {
            targets[0] = total_chars;
            return targets;
        }
        if total_chars < n {
            return targets;
        }
        let w_sum: f32 = weights.iter().sum::<f32>().max(1.0);
        let mut fracs: Vec<(usize, f32)> = Vec::with_capacity(n);
        for (i, &wt) in weights.iter().enumerate() {
            let exact = (wt / w_sum) * total_chars as f32;
            let base = (exact.floor() as usize).max(1);
            targets[i] = base;
            fracs.push((i, exact - exact.floor()));
        }
        let assigned: usize = targets.iter().sum();
        if assigned < total_chars {
            fracs.sort_by(|a, b| b.1.total_cmp(&a.1));
            for &(i, _) in fracs.iter().take(total_chars - assigned) {
                targets[i] += 1;
            }
        } else if assigned > total_chars {
            fracs.sort_by(|a, b| a.1.total_cmp(&b.1));
            let mut excess = assigned - total_chars;
            for &(i, _) in &fracs {
                if excess == 0 {
                    break;
                }
                if targets[i] > 1 {
                    targets[i] -= 1;
                    excess -= 1;
                }
            }
        }
        targets
    };

    let mut boxes = Vec::new();
    if layout_mode == "horizontal_ltr" || layout_mode == "horizontal_rtl" {
        let is_rtl = layout_mode == "horizontal_rtl";
        let mut y_proj = vec![0.0f32; h];
        for (y, yp) in y_proj.iter_mut().enumerate().take(gy1).skip(gy0) {
            let row = y * w;
            let mut sum = 0.0f32;
            for x in gx0..gx1 {
                if plate.ink_map[row + x] > 0.10 {
                    sum += plate.ink_map[row + x];
                }
            }
            *yp = sum;
        }
        let max_y_proj = y_proj.iter().copied().fold(0.0f32, f32::max);
        let y_thresh = (max_y_proj * 0.025).clamp(1.2, 4.5);
        let raw_rows = find_1d_spans(&y_proj, y_thresh, 6);
        let mut rows = merge_close_spans(&raw_rows, (h / 45).max(3));
        let row_masses: Vec<f32> = rows
            .iter()
            .map(|&(ry0, ry1)| y_proj[ry0..ry1].iter().sum::<f32>())
            .collect();
        let max_row_mass = row_masses.iter().copied().fold(0.0f32, f32::max);
        if max_row_mass > 0.0 {
            let min_mass = (max_row_mass * 0.035).max(18.0);
            rows = rows
                .into_iter()
                .zip(row_masses)
                .filter(|&((ry0, ry1), m)| m >= min_mass && ry1.saturating_sub(ry0) >= 6)
                .map(|(r, _)| r)
                .collect();
        }

        // 预先统计每行横向墨量投影、有效横跨 [rx0, rx1] 与自然切分结果
        let mut row_data: Vec<LineBand> = Vec::with_capacity(rows.len());
        for &(ry0, ry1) in &rows {
            let mut x_proj = vec![0.0f32; w];
            let mut rx0 = gx1;
            let mut rx1 = gx0;
            for y in ry0..ry1 {
                let row = y * w;
                for x in gx0..gx1 {
                    if plate.ink_map[row + x] > 0.10 {
                        x_proj[x] += plate.ink_map[row + x];
                    }
                }
            }
            for (x, &v) in x_proj.iter().enumerate().take(gx1).skip(gx0) {
                if v > 0.4 {
                    rx0 = rx0.min(x);
                    rx1 = rx1.max(x + 1);
                }
            }
            if rx0 >= rx1 {
                rx0 = gx0;
                rx1 = gx1;
            }
            let max_x_proj = x_proj.iter().copied().fold(0.0f32, f32::max);
            let x_thresh = (max_x_proj * 0.07).max(0.8);
            let raw_cols = find_1d_spans(&x_proj, x_thresh, 4);
            let cols = merge_close_spans(&raw_cols, ((ry1 - ry0) / 8).max(2));
            let row_h = (ry1 - ry0).max(4);
            let has_merged = cols
                .iter()
                .any(|&(a, b)| (b.saturating_sub(a) as f32) > row_h as f32 * 1.45);
            row_data.push(LineBand {
                a0: ry0,
                a1: ry1,
                proj: x_proj,
                ink0: rx0,
                ink1: rx1,
                spans: cols,
                has_merged,
            });
        }

        let natural_total: usize = row_data.iter().map(|r| r.spans.len()).sum();
        let any_merged = row_data.iter().any(|r| r.has_merged);
        let use_natural_counts =
            expected_chars > 0 && natural_total == expected_chars && !any_merged;
        let row_targets: Vec<usize> = if use_natural_counts {
            row_data.iter().map(|r| r.spans.len()).collect()
        } else {
            let weights: Vec<f32> = row_data
                .iter()
                .map(|r| {
                    r.ink1
                        .saturating_sub(r.ink0)
                        .max(r.a1.saturating_sub(r.a0))
                        .max(1) as f32
                })
                .collect();
            apportion_targets(&weights, expected_chars)
        };

        for (
            ri,
            LineBand {
                a0: ry0,
                a1: ry1,
                proj: x_proj,
                ink0: rx0,
                ink1: rx1,
                spans: mut cols,
                ..
            },
        ) in row_data.into_iter().enumerate()
        {
            let target_k = row_targets.get(ri).copied().unwrap_or(0);
            if target_k > 0 {
                if cols.len() > target_k {
                    cols = merge_spans_to_target(cols, target_k);
                }
                let total_w: usize = cols.iter().map(|&(a, b)| b.saturating_sub(a)).sum();
                let mean_w = if cols.is_empty() {
                    0.0
                } else {
                    total_w as f32 / cols.len() as f32
                };
                let row_h = (ry1 - ry0).max(4);
                let has_tiny_box = cols.len() > 1
                    && cols.iter().any(|&(a, b)| {
                        let cw = b.saturating_sub(a) as f32;
                        cw < mean_w * 0.25 || cw < row_h as f32 * 0.28
                    });
                let has_merged_box = cols
                    .iter()
                    .any(|&(a, b)| (b.saturating_sub(a) as f32) > row_h as f32 * 1.45);
                if cols.len() != target_k || has_tiny_box || has_merged_box {
                    cols = split_column_dp(&x_proj, rx0, rx1, target_k, row_h);
                }
            }
            if is_rtl {
                cols.reverse();
            }
            for (ci, &(cx0, cx1)) in cols.iter().enumerate() {
                let mut ly0 = ry1;
                let mut ly1 = ry0;
                for y in ry0..ry1 {
                    let row = y * w;
                    for x in cx0..cx1 {
                        if plate.ink_map[row + x] > 0.10 {
                            ly0 = ly0.min(y);
                            ly1 = ly1.max(y + 1);
                        }
                    }
                }
                if ly0 < ly1 {
                    boxes.push(pad_box(cx0, ly0, cx1, ly1, ci, ri));
                }
            }
        }
    } else {
        let mut x_proj = vec![0.0f32; w];
        for y in gy0..gy1 {
            let row = y * w;
            for x in gx0..gx1 {
                if plate.ink_map[row + x] > 0.10 {
                    x_proj[x] += plate.ink_map[row + x];
                }
            }
        }
        let max_x_proj = x_proj.iter().copied().fold(0.0f32, f32::max);
        let x_thresh = (max_x_proj * 0.025).clamp(1.2, 4.5);
        let raw_cols = find_1d_spans(&x_proj, x_thresh, 6);
        let mut cols = merge_close_spans(&raw_cols, (w / 45).max(3));
        let col_masses: Vec<f32> = cols
            .iter()
            .map(|&(cx0, cx1)| x_proj[cx0..cx1].iter().sum::<f32>())
            .collect();
        let max_col_mass = col_masses.iter().copied().fold(0.0f32, f32::max);
        let max_col_w = cols
            .iter()
            .map(|&(cx0, cx1)| cx1.saturating_sub(cx0))
            .max()
            .unwrap_or(0);
        if max_col_mass > 0.0 {
            // 保留单字落款/稀疏末列（如仅含“一”字），仅滤除微弱边角噪点
            let min_mass = (max_col_mass * 0.035).max(18.0);
            let min_w = ((max_col_w as f32 * 0.20).round() as usize).max(6);
            cols = cols
                .into_iter()
                .zip(col_masses)
                .filter(|&((cx0, cx1), m)| m >= min_mass && cx1.saturating_sub(cx0) >= min_w)
                .map(|(c, _)| c)
                .collect();
        }
        cols.reverse();

        // 预先统计每列纵向墨量投影、有效纵跨 [cy0, cy1] 与自然切分结果
        let mut col_data: Vec<LineBand> = Vec::with_capacity(cols.len());
        for &(cx0, cx1) in &cols {
            let mut y_proj = vec![0.0f32; h];
            let mut cy0 = gy1;
            let mut cy1 = gy0;
            for (y, yp) in y_proj.iter_mut().enumerate().take(gy1).skip(gy0) {
                let row = y * w;
                let mut sum = 0.0f32;
                for x in cx0..cx1 {
                    if plate.ink_map[row + x] > 0.10 {
                        sum += plate.ink_map[row + x];
                    }
                }
                *yp = sum;
                if sum > 0.4 {
                    cy0 = cy0.min(y);
                    cy1 = cy1.max(y + 1);
                }
            }
            if cy0 >= cy1 {
                cy0 = gy0;
                cy1 = gy1;
            }
            let max_y_proj = y_proj.iter().copied().fold(0.0f32, f32::max);
            let y_thresh = (max_y_proj * 0.07).max(0.8);
            let raw_rows = find_1d_spans(&y_proj, y_thresh, 4);
            let rows = merge_close_spans(&raw_rows, ((cx1 - cx0) / 8).max(2));
            let col_w = (cx1 - cx0).max(4);
            let has_merged = rows
                .iter()
                .any(|&(a, b)| (b.saturating_sub(a) as f32) > col_w as f32 * 1.45);
            col_data.push(LineBand {
                a0: cx0,
                a1: cx1,
                proj: y_proj,
                ink0: cy0,
                ink1: cy1,
                spans: rows,
                has_merged,
            });
        }

        let natural_total: usize = col_data.iter().map(|c| c.spans.len()).sum();
        let any_merged = col_data.iter().any(|c| c.has_merged);
        let use_natural_counts =
            expected_chars > 0 && natural_total == expected_chars && !any_merged;
        let col_targets: Vec<usize> = if use_natural_counts {
            col_data.iter().map(|c| c.spans.len()).collect()
        } else {
            let weights: Vec<f32> = col_data
                .iter()
                .map(|c| {
                    c.ink1
                        .saturating_sub(c.ink0)
                        .max(c.a1.saturating_sub(c.a0))
                        .max(1) as f32
                })
                .collect();
            apportion_targets(&weights, expected_chars)
        };

        for (
            ci,
            LineBand {
                a0: cx0,
                a1: cx1,
                proj: y_proj,
                ink0: cy0,
                ink1: cy1,
                spans: mut rows,
                ..
            },
        ) in col_data.into_iter().enumerate()
        {
            let target_k = col_targets.get(ci).copied().unwrap_or(0);
            if target_k > 0 {
                if rows.len() > target_k {
                    rows = merge_spans_to_target(rows, target_k);
                }
                let total_h: usize = rows.iter().map(|&(a, b)| b.saturating_sub(a)).sum();
                let mean_h = if rows.is_empty() {
                    0.0
                } else {
                    total_h as f32 / rows.len() as f32
                };
                let col_w = (cx1 - cx0).max(4);
                let has_tiny_box = rows.len() > 1
                    && rows.iter().any(|&(a, b)| {
                        let rh = b.saturating_sub(a) as f32;
                        rh < mean_h * 0.25 || rh < col_w as f32 * 0.28
                    });
                let has_merged_box = rows
                    .iter()
                    .any(|&(a, b)| (b.saturating_sub(a) as f32) > col_w as f32 * 1.45);
                if rows.len() != target_k || has_tiny_box || has_merged_box {
                    rows = split_column_dp(&y_proj, cy0, cy1, target_k, col_w);
                }
            }
            for (ri, &(ry0, ry1)) in rows.iter().enumerate() {
                let mut lx0 = cx1;
                let mut lx1 = cx0;
                for y in ry0..ry1 {
                    let row = y * w;
                    for x in cx0..cx1 {
                        if plate.ink_map[row + x] > 0.10 {
                            lx0 = lx0.min(x);
                            lx1 = lx1.max(x + 1);
                        }
                    }
                }
                if lx0 < lx1 {
                    boxes.push(pad_box(lx0, ry0, lx1, ry1, ci, ri));
                }
            }
        }
    }

    if boxes.is_empty() {
        boxes.push(pad_box(gx0, gy0, gx1, gy1, 0, 0));
    }
    boxes
}

/// 纵列紧连字动态规划切分器：在列投影 `y_proj` 上寻找 `k` 段接近字宽正方纵横比且切缝墨量最低的分割点。
fn split_column_dp(
    y_proj: &[f32],
    y0: usize,
    y1: usize,
    k: usize,
    col_w: usize,
) -> Vec<(usize, usize)> {
    let span_h = y1.saturating_sub(y0);
    if k == 0 || span_h == 0 {
        return Vec::new();
    }
    if k == 1 || span_h < k * 4 {
        let mut out = Vec::with_capacity(k);
        for i in 0..k {
            let a = y0 + (span_h * i) / k;
            let b = y0 + (span_h * (i + 1)) / k;
            if b > a {
                out.push((a, b));
            }
        }
        return out;
    }

    let max_ink = y_proj[y0..y1]
        .iter()
        .copied()
        .fold(0.0f32, f32::max)
        .max(1.0);
    let ideal_h = (span_h as f32 / k as f32).max(col_w as f32 * 0.65);
    let min_h = ((span_h as f32 / k as f32) * 0.55).round().max(4.0) as usize;
    let max_h = ((span_h as f32 / k as f32) * 1.65)
        .round()
        .max(min_h as f32 + 2.0) as usize;

    // dp[c][y] = 将 [y0..y) 切成 c 个字框的最小代价
    let mut dp = vec![vec![f32::INFINITY; span_h + 1]; k + 1];
    let mut prev = vec![vec![0usize; span_h + 1]; k + 1];
    dp[0][0] = 0.0;

    for c in 1..=k {
        for cur in (c * min_h)..=span_h {
            let lo = cur.saturating_sub(max_h).max((c - 1) * min_h);
            let hi = cur.saturating_sub(min_h);
            if lo > hi {
                continue;
            }
            let cut_ink = if cur < span_h {
                // 3px 平滑切缝墨量
                let gy = y0 + cur;
                let s0 = gy.saturating_sub(1);
                let s1 = (gy + 2).min(y_proj.len());
                let mut sum = 0.0f32;
                let mut cnt = 0usize;
                for &v in &y_proj[s0..s1] {
                    sum += v;
                    cnt += 1;
                }
                (sum / cnt.max(1) as f32) / max_ink
            } else {
                0.0
            };
            for st in lo..=hi {
                let base = dp[c - 1][st];
                if !base.is_finite() {
                    continue;
                }
                let bh = (cur - st) as f32;
                let ratio_err = (bh - ideal_h) / ideal_h;
                let cost = base + cut_ink * 1.35 + ratio_err * ratio_err * 2.20;
                if cost < dp[c][cur] {
                    dp[c][cur] = cost;
                    prev[c][cur] = st;
                }
            }
        }
    }

    if !dp[k][span_h].is_finite() {
        return (0..k)
            .map(|i| (y0 + (span_h * i) / k, y0 + (span_h * (i + 1)) / k))
            .collect();
    }
    let mut cuts = Vec::with_capacity(k);
    let mut cur = span_h;
    for c in (1..=k).rev() {
        let st = prev[c][cur];
        cuts.push((y0 + st, y0 + cur));
        cur = st;
    }
    cuts.reverse();
    cuts
}

/// 单字级连通域去噪：移除字框边界入侵的邻字残笔、碑拓孤立石花碎斑及极微小噪点（保留正常点画）。
fn denoise_char_ink(ink: &mut [f32], rgba: &mut [u8], size: usize, is_rubbing: bool) {
    let n = size * size;
    if size < 16 || ink.len() < n {
        return;
    }
    let min_inner_area = if is_rubbing {
        ((n as f32) * 0.0014).round().clamp(10.0, 28.0) as usize
    } else {
        ((n as f32) * 0.00055).round().clamp(5.0, 14.0) as usize
    };
    let max_border_noise_area = if is_rubbing {
        ((n as f32) * 0.0055).round().clamp(24.0, 96.0) as usize
    } else {
        ((n as f32) * 0.0032).round().clamp(16.0, 56.0) as usize
    };
    let margin = (size / 18).clamp(3, 8);
    let core_lo = (size as f32 * 0.16) as usize;
    let core_hi = (size as f32 * 0.84) as usize;

    let mut visited = vec![false; n];
    let mut queue = Vec::with_capacity(256);
    let mut comp = Vec::with_capacity(256);

    for sy in 0..size {
        for sx in 0..size {
            let sidx = sy * size + sx;
            if visited[sidx] || ink[sidx] <= 0.12 {
                continue;
            }
            visited[sidx] = true;
            queue.clear();
            comp.clear();
            queue.push((sx, sy));
            let mut touches_margin = false;
            let mut touches_outer_rim = false;
            let mut enters_core = false;
            let mut head = 0usize;
            while head < queue.len() {
                let (cx, cy) = queue[head];
                head += 1;
                comp.push(cy * size + cx);
                if cx < margin || cx + margin >= size || cy < margin || cy + margin >= size {
                    touches_margin = true;
                }
                if cx <= 2 || cx + 3 >= size || cy <= 2 || cy + 3 >= size {
                    touches_outer_rim = true;
                }
                if cx >= core_lo && cx <= core_hi && cy >= core_lo && cy <= core_hi {
                    enters_core = true;
                }
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < size && (ny as usize) < size {
                            let ux = nx as usize;
                            let uy = ny as usize;
                            let nidx = uy * size + ux;
                            if !visited[nidx] && ink[nidx] > 0.12 {
                                visited[nidx] = true;
                                queue.push((ux, uy));
                            }
                        }
                    }
                }
            }
            // 紧贴最外框且完全未进入字芯核心区的连通块，基本为上下邻字伸入的残笔或边角石花，直接清除
            let border_intruder = touches_outer_rim && !enters_core && comp.len() < n / 12;
            let drop_it = border_intruder
                || comp.len() < min_inner_area
                || (touches_margin && comp.len() < max_border_noise_area);
            if drop_it {
                for &idx in &comp {
                    ink[idx] = 0.0;
                    let o = idx * 4;
                    if o + 3 < rgba.len() {
                        rgba[o] = 244;
                        rgba[o + 1] = 244;
                        rgba[o + 2] = 244;
                    }
                }
            }
        }
    }
}

/// 将原图裁切框**等比保形**双线性缩放到居中工作画布（`work_size × work_size`），
/// 四周留白以该裁切框的局部纸白均值填充，返回连续墨韵图、干净 RGBA 与精确 `SourceToWorkAffine`。
pub fn crop_and_resample_ink_aspect_preserving(
    plate: &PreprocessedPlate,
    crop: CharCropBox,
    work_size: u32,
) -> (Vec<f32>, Vec<u8>, SourceToWorkAffine) {
    let ws = work_size.max(1) as usize;
    let pw = plate.width.max(1) as usize;
    let ph = plate.height.max(1) as usize;
    let affine = SourceToWorkAffine::from_crop(crop, work_size.max(1));

    // 估计裁切框边缘局部纸白均值（ink 域下的最小底噪）
    let cx0 = (crop.x as usize).min(pw - 1);
    let cy0 = (crop.y as usize).min(ph - 1);
    let cx1 = (crop.x as usize + crop.w.max(1) as usize).min(pw);
    let cy1 = (crop.y as usize + crop.h.max(1) as usize).min(ph);
    let mut border_sum = 0.0f32;
    let mut border_cnt = 0usize;
    for bx in cx0..cx1 {
        let top_v = plate.ink_map[cy0 * pw + bx];
        let bot_v = plate.ink_map[(cy1.saturating_sub(1)) * pw + bx];
        if top_v < 0.20 {
            border_sum += top_v;
            border_cnt += 1;
        }
        if bot_v < 0.20 {
            border_sum += bot_v;
            border_cnt += 1;
        }
    }
    for by in cy0..cy1 {
        let l_v = plate.ink_map[by * pw + cx0];
        let r_v = plate.ink_map[by * pw + cx1.saturating_sub(1)];
        if l_v < 0.20 {
            border_sum += l_v;
            border_cnt += 1;
        }
        if r_v < 0.20 {
            border_sum += r_v;
            border_cnt += 1;
        }
    }
    let pad_ink = if border_cnt > 0 {
        (border_sum / border_cnt as f32).clamp(0.0, 0.06)
    } else {
        0.0
    };
    let pad_gray = ((1.0 - pad_ink) * 244.0).clamp(0.0, 255.0) as u8;

    let mut ink = vec![pad_ink; ws * ws];
    let mut rgba = vec![255u8; ws * ws * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = pad_gray;
        px[1] = pad_gray;
        px[2] = pad_gray;
        px[3] = 255;
    }

    let inv_scale = 1.0 / affine.scale.max(1e-6);
    let wy_start = (libm::floorf(affine.pad_y) as isize).clamp(0, ws as isize) as usize;
    let wy_end =
        (libm::ceilf(affine.pad_y + affine.scaled_h) as isize).clamp(0, ws as isize) as usize;
    let wx_start = (libm::floorf(affine.pad_x) as isize).clamp(0, ws as isize) as usize;
    let wx_end =
        (libm::ceilf(affine.pad_x + affine.scaled_w) as isize).clamp(0, ws as isize) as usize;

    for wy in wy_start..wy_end {
        let local_y = (wy as f32 + 0.5 - affine.pad_y) * inv_scale;
        if local_y < 0.0 || local_y > affine.crop_h {
            continue;
        }
        let sy = affine.crop_y + local_y - 0.5;
        let y0 = (libm::floorf(sy) as isize).clamp(0, ph as isize - 1) as usize;
        let y1 = (y0 + 1).min(ph - 1);
        let fy = (sy - y0 as f32).clamp(0.0, 1.0);
        let row0 = y0 * pw;
        let row1 = y1 * pw;
        let dst_row = wy * ws;
        for wx in wx_start..wx_end {
            let local_x = (wx as f32 + 0.5 - affine.pad_x) * inv_scale;
            if local_x < 0.0 || local_x > affine.crop_w {
                continue;
            }
            let sx = affine.crop_x + local_x - 0.5;
            let x0 = (libm::floorf(sx) as isize).clamp(0, pw as isize - 1) as usize;
            let x1 = (x0 + 1).min(pw - 1);
            let fx = (sx - x0 as f32).clamp(0.0, 1.0);
            let v00 = plate.ink_map[row0 + x0];
            let v10 = plate.ink_map[row0 + x1];
            let v01 = plate.ink_map[row1 + x0];
            let v11 = plate.ink_map[row1 + x1];
            let v = (v00 * (1.0 - fx) + v10 * fx) * (1.0 - fy) + (v01 * (1.0 - fx) + v11 * fx) * fy;
            let idx = dst_row + wx;
            ink[idx] = v;
            let g = ((1.0 - v) * 244.0).clamp(0.0, 255.0) as u8;
            let o = idx * 4;
            rgba[o] = g;
            rgba[o + 1] = g;
            rgba[o + 2] = g;
            rgba[o + 3] = 255;
        }
    }
    denoise_char_ink(&mut ink, &mut rgba, ws, plate.is_rubbing_inverted);
    (ink, rgba, affine)
}

fn crop_and_resample_ink(
    plate: &PreprocessedPlate,
    crop: CharCropBox,
    work_size: u32,
) -> (Vec<f32>, Vec<u8>) {
    let (ink, rgba, _) = crop_and_resample_ink_aspect_preserving(plate, crop, work_size);
    (ink, rgba)
}

/// 将单字墨韵图与笔画轨迹缩放到指定分辨率（用于 64×64 粗筛）。
fn downsample_ink_map(src: &[f32], src_size: usize, dst_size: usize) -> Vec<f32> {
    if src_size == dst_size {
        return src.to_vec();
    }
    let mut dst = vec![0.0f32; dst_size * dst_size];
    let ratio = src_size as f32 / dst_size as f32;
    for dy in 0..dst_size {
        let sy = ((dy as f32 + 0.5) * ratio - 0.5).clamp(0.0, (src_size - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_size - 1);
        let fy = sy - y0 as f32;
        for dx in 0..dst_size {
            let sx = ((dx as f32 + 0.5) * ratio - 0.5).clamp(0.0, (src_size - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_size - 1);
            let fx = sx - x0 as f32;
            let v00 = src[y0 * src_size + x0];
            let v10 = src[y0 * src_size + x1];
            let v01 = src[y1 * src_size + x0];
            let v11 = src[y1 * src_size + x1];
            dst[dy * dst_size + dx] =
                (v00 * (1.0 - fx) + v10 * fx) * (1.0 - fy) + (v01 * (1.0 - fx) + v11 * fx) * fy;
        }
    }
    dst
}

fn rescale_strokes(strokes: &[PlannedStroke], factor: f32) -> Vec<PlannedStroke> {
    strokes
        .iter()
        .map(|st| {
            let mut s = st.clone();
            s.brush_size_px = (s.brush_size_px * factor).clamp(1.0, 64.0);
            for pt in &mut s.points {
                pt.x *= factor;
                pt.y *= factor;
                if let Some(wl) = pt.width_left.as_mut() {
                    *wl *= factor;
                }
                if let Some(wr) = pt.width_right.as_mut() {
                    *wr *= factor;
                }
            }
            s
        })
        .collect()
}

/// 统计单字连续墨韵图的物理特征（覆盖率、均值、水晕/核心比、内部飞白率）。
pub fn compute_ink_image_stats(ink: &[f32], size: usize) -> InkImageStats {
    if ink.is_empty() || size < 4 {
        return InkImageStats {
            coverage_ratio: 0.0,
            mean_ink: 0.0,
            halo_to_core_ratio: 0.0,
            feibai_ratio: 0.0,
        };
    }
    let mut active = 0usize;
    let mut sum_ink = 0.0f64;
    let mut halo_px = 0usize;
    let mut core_px = 0usize;
    let mut feibai_px = 0usize;

    for y in 1..size - 1 {
        let row = y * size;
        for x in 1..size - 1 {
            let v = ink[row + x];
            if v > 0.08 {
                active += 1;
                sum_ink += f64::from(v);
                if v < 0.38 {
                    halo_px += 1;
                } else if v > 0.55 {
                    core_px += 1;
                }
            } else {
                let n_dark = usize::from(ink[row + x - 1] > 0.35)
                    + usize::from(ink[row + x + 1] > 0.35)
                    + usize::from(ink[row - size + x] > 0.35)
                    + usize::from(ink[row + size + x] > 0.35);
                if n_dark >= 2 {
                    feibai_px += 1;
                }
            }
        }
    }
    let total = (size * size) as f32;
    InkImageStats {
        coverage_ratio: active as f32 / total,
        mean_ink: if active > 0 {
            (sum_ink / active as f64) as f32
        } else {
            0.0
        },
        halo_to_core_ratio: halo_px as f32 / (core_px.max(1) as f32),
        feibai_ratio: feibai_px as f32 / (active.max(1) as f32),
    }
}

struct FitRenderScratch {
    seed: u64,
    work_size: u32,
    paper_kind: XuanPaperKind,
    world: InkPhysicsWorld,
    white_base: Vec<u8>,
    rgba_buf: Vec<u8>,
    pts_buf: Vec<StrokeSamplePoint>,
}

impl FitRenderScratch {
    fn new(seed: u64, work_size: u32, paper_kind: XuanPaperKind) -> Self {
        let n_rgba = (work_size as usize) * (work_size as usize) * 4;
        Self {
            seed,
            work_size,
            paper_kind,
            world: InkPhysicsWorld::new(seed, work_size, work_size),
            white_base: vec![255u8; n_rgba],
            rgba_buf: vec![255u8; n_rgba],
            pts_buf: Vec::with_capacity(64),
        }
    }

    fn prepare(&mut self, seed: u64, work_size: u32, paper_kind: XuanPaperKind) {
        let n_rgba = (work_size as usize) * (work_size as usize) * 4;
        if self.seed != seed || self.work_size != work_size || self.paper_kind != paper_kind {
            self.seed = seed;
            self.work_size = work_size;
            self.paper_kind = paper_kind;
            self.world = InkPhysicsWorld::new(seed, work_size, work_size);
            if self.white_base.len() != n_rgba {
                self.white_base.resize(n_rgba, 255);
                self.rgba_buf.resize(n_rgba, 255);
            }
        } else if let Some(layer) = self.world.layers.get_mut("fit") {
            layer.clear_ink_keep_fibers();
        }
        self.rgba_buf.fill(255);
    }
}

const FIT_RENDER_SCRATCH_POOL_CAP: usize = 8;

std::thread_local! {
    static FIT_RENDER_SCRATCH_POOL: std::cell::RefCell<Vec<FitRenderScratch>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn take_fit_render_scratch(
    seed: u64,
    work_size: u32,
    paper_kind: XuanPaperKind,
) -> FitRenderScratch {
    let mut scratch = FIT_RENDER_SCRATCH_POOL
        .with(|cell| {
            let mut pool = cell.borrow_mut();
            if let Some(pos) = pool.iter().position(|s| {
                s.seed == seed && s.work_size == work_size && s.paper_kind == paper_kind
            }) {
                return Some(pool.swap_remove(pos));
            }
            if pool.len() >= FIT_RENDER_SCRATCH_POOL_CAP {
                return Some(pool.remove(0));
            }
            None
        })
        .unwrap_or_else(|| FitRenderScratch::new(seed, work_size, paper_kind));
    scratch.prepare(seed, work_size, paper_kind);
    scratch
}

fn return_fit_render_scratch(scratch: FitRenderScratch) {
    FIT_RENDER_SCRATCH_POOL.with(|cell| {
        let mut pool = cell.borrow_mut();
        if pool.len() >= FIT_RENDER_SCRATCH_POOL_CAP {
            pool.remove(0);
        }
        pool.push(scratch);
    });
}

/// 使用真实 `InkPhysicsWorld` 前向渲染单字候选轨迹，返回 `work_size × work_size` 连续墨韵图。
/// 复用线程局部宣纸纤维缓存与像素缓冲，保持 100% 确定性同时消除重复微地形计算与大内存分配。
pub(crate) fn render_strokes_to_ink_map_ex(
    strokes: &[PlannedStroke],
    mat: &FittedMaterialParams,
    work_size: u32,
    seed: u64,
    fast_eval: bool,
) -> Vec<f32> {
    let ws = work_size as usize;
    let paper_kind = XuanPaperKind::parse(&mat.paper_kind);
    let evolve_steps = if fast_eval || mat.water_load < 0.42 {
        0
    } else if mat.water_load < 0.68 {
        1
    } else {
        3
    };
    let splay_boost = if mat.water_load < 0.20 || mat.tip_ink < 0.42 {
        0.28
    } else if mat.water_load < 0.28 {
        0.08
    } else {
        0.02
    };
    let tip_ink = mat.tip_ink.clamp(0.14, 1.0);
    let belly_ink = mat.belly_ink.clamp(0.10, 0.98);
    let water = mat.water_load.clamp(0.05, 0.96);
    let dry_crisp = mat.dry_edge_crispness.clamp(0.0, 1.0);
    let floor_luma = mat.ink_floor_luma.clamp(0.0, 0.45);

    let mut scratch = take_fit_render_scratch(seed, work_size, paper_kind);

    for (si, st) in strokes.iter().enumerate() {
        if st.points.len() < 2 {
            continue;
        }
        scratch.pts_buf.clear();
        scratch.pts_buf.extend(st.points.iter().map(|p| {
            StrokeSamplePoint {
                x: p.x,
                y: p.y,
                pressure: p.pressure.clamp(0.05, 1.0),
                tilt_x: p.tilt_x.clamp(-1.0, 1.0),
                tilt_y: p.tilt_y.clamp(-1.0, 1.0),
                width: p
                    .width_scale
                    .map(|wscl| (st.brush_size_px * mat.size_scale * wscl).clamp(1.2, 64.0)),
                width_left: p.width_left.map(|w| (w * mat.size_scale).clamp(0.5, 42.0)),
                width_right: p.width_right.map(|w| (w * mat.size_scale).clamp(0.5, 42.0)),
                nib_angle_deg: p.nib_angle_deg,
                dwell: (p.dwell_ms / 180.0).clamp(0.0, 1.0),
                time_ms: Some(p.time_ms),
                dwell_ms: Some(p.dwell_ms),
                z: None,
                roll_deg: Some(p.roll_deg),
                nib_ar: p.nib_ar,
                tilt_angle_deg: p.tilt_angle_deg,
            }
        }));
        let req = InkStrokeRequest {
            layer_id: "fit",
            atom_seq: si as u64 + 1,
            brush_name: &mat.brush_name,
            size_px: (st.brush_size_px * mat.size_scale).clamp(1.4, 64.0),
            points: &scratch.pts_buf,
            use_reservoir: false,
            fallback_tip_rgb: [14, 12, 10],
            fallback_belly_rgb: [24, 22, 20],
            fallback_tip_ink: tip_ink,
            fallback_belly_ink: belly_ink,
            fallback_water: water,
            paper_kind,
            evolve_steps,
            entry_style: EntryStyle::parse(Some(&st.entry_style)),
            exit_style: ExitStyle::parse(Some(&st.exit_style)),
            edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
            corner_style: CornerStyle::parse(Some(&st.corner_style)),
            tip_side: TipSide::Auto,
            splay_boost,
            dry_edge_crispness: dry_crisp,
            ink_floor_luma: floor_luma,
            // 抑制笔画交叉处过度叠墨形成圆点黑块
            wet_overlap_ceiling: 0.94,
            ..InkStrokeRequest::default()
        };
        scratch.world.apply_stroke(&req);
    }

    if let Some(layer) = scratch.world.layers.get("fit") {
        layer.composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: work_size as i32,
                y1: work_size as i32,
            },
            work_size,
            work_size,
            &scratch.white_base,
            &mut scratch.rgba_buf,
        );
    }
    let mut ink = vec![0.0f32; ws * ws];
    for (i, slot) in ink.iter_mut().enumerate() {
        let o = i * 4;
        let luma = 0.299 * scratch.rgba_buf[o] as f32
            + 0.587 * scratch.rgba_buf[o + 1] as f32
            + 0.114 * scratch.rgba_buf[o + 2] as f32;
        *slot = ((255.0 - luma) / 255.0).clamp(0.0, 1.0);
    }
    return_fit_render_scratch(scratch);
    ink
}

pub(crate) fn render_strokes_to_ink_map(
    strokes: &[PlannedStroke],
    mat: &FittedMaterialParams,
    work_size: u32,
    seed: u64,
) -> Vec<f32> {
    render_strokes_to_ink_map_ex(strokes, mat, work_size, seed, false)
}

#[derive(Clone)]
struct PhysStrokePatch {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    data: Vec<f32>,
}

impl PhysStrokePatch {
    fn empty() -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: 0,
            y1: 0,
            data: Vec::new(),
        }
    }
    #[inline]
    fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0 || self.data.is_empty()
    }
}

/// 仅对单根笔画的真实物理 `dirty_rect` 进行合成与亮度提取，复用线程局部宣纸纤维缓存与像素缓冲。
fn render_single_stroke_patch_tls(
    st: &PlannedStroke,
    mat: &FittedMaterialParams,
    work_size: u32,
    seed: u64,
) -> PhysStrokePatch {
    if st.points.len() < 2 {
        return PhysStrokePatch::empty();
    }
    let paper_kind = XuanPaperKind::parse(&mat.paper_kind);
    let splay_boost = if mat.water_load < 0.20 || mat.tip_ink < 0.42 {
        0.28
    } else if mat.water_load < 0.28 {
        0.08
    } else {
        0.02
    };
    let tip_ink = mat.tip_ink.clamp(0.14, 1.0);
    let belly_ink = mat.belly_ink.clamp(0.10, 0.98);
    let water = mat.water_load.clamp(0.05, 0.96);
    let dry_crisp = mat.dry_edge_crispness.clamp(0.0, 1.0);
    let floor_luma = mat.ink_floor_luma.clamp(0.0, 0.45);

    thread_local! {
        static DIRECT_PTS_BUF: std::cell::RefCell<Vec<StrokeSamplePoint>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut pts_buf = DIRECT_PTS_BUF.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    pts_buf.clear();
    pts_buf.extend(st.points.iter().map(|p| {
        StrokeSamplePoint {
            x: p.x,
            y: p.y,
            pressure: p.pressure.clamp(0.05, 1.0),
            tilt_x: p.tilt_x.clamp(-1.0, 1.0),
            tilt_y: p.tilt_y.clamp(-1.0, 1.0),
            width: p
                .width_scale
                .map(|wscl| (st.brush_size_px * mat.size_scale * wscl).clamp(1.2, 64.0)),
            width_left: p.width_left.map(|w| (w * mat.size_scale).clamp(0.5, 42.0)),
            width_right: p.width_right.map(|w| (w * mat.size_scale).clamp(0.5, 42.0)),
            nib_angle_deg: p.nib_angle_deg,
            dwell: (p.dwell_ms / 180.0).clamp(0.0, 1.0),
            time_ms: Some(p.time_ms),
            dwell_ms: Some(p.dwell_ms),
            z: None,
            roll_deg: Some(p.roll_deg),
            nib_ar: p.nib_ar,
            tilt_angle_deg: p.tilt_angle_deg,
        }
    }));
    let req = InkStrokeRequest {
        layer_id: "fit",
        atom_seq: 1,
        brush_name: &mat.brush_name,
        size_px: (st.brush_size_px * mat.size_scale).clamp(1.4, 64.0),
        points: &pts_buf,
        use_reservoir: false,
        fallback_tip_rgb: [14, 12, 10],
        fallback_belly_rgb: [24, 22, 20],
        fallback_tip_ink: tip_ink,
        fallback_belly_ink: belly_ink,
        fallback_water: water,
        paper_kind,
        evolve_steps: 0,
        entry_style: EntryStyle::parse(Some(&st.entry_style)),
        exit_style: ExitStyle::parse(Some(&st.exit_style)),
        edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
        corner_style: CornerStyle::parse(Some(&st.corner_style)),
        tip_side: TipSide::Auto,
        splay_boost,
        dry_edge_crispness: dry_crisp,
        ink_floor_luma: floor_luma,
        wet_overlap_ceiling: 0.94,
        ..InkStrokeRequest::default()
    };
    let (buf, paper_seed) = crate::rasterize_stroke_direct_buffer(seed, work_size, work_size, &req);
    DIRECT_PTS_BUF.with(|cell| {
        *cell.borrow_mut() = pts_buf;
    });
    let dr = buf.rect.clamp_to_canvas(work_size, work_size);
    if dr.is_empty() {
        return PhysStrokePatch::empty();
    }
    let bw = buf.rect.width();
    let cx0 = dr.x0.max(0) as usize;
    let cy0 = dr.y0.max(0) as usize;
    let cx1 = (dr.x1.max(0) as usize).min(work_size as usize);
    let cy1 = (dr.y1.max(0) as usize).min(work_size as usize);
    if cx1 <= cx0 || cy1 <= cy0 {
        return PhysStrokePatch::empty();
    }
    // 计算实际非空像素的紧凑包围盒，避免 score_patch 遍历空 padding
    let bx_base = (cx0 as i32 - buf.rect.x0) as usize;
    let by_base = (cy0 as i32 - buf.rect.y0) as usize;
    let cw_sub = cx1 - cx0;
    let ch_sub = cy1 - cy0;
    let mut tx0 = cw_sub;
    let mut ty0 = ch_sub;
    let mut tx1 = 0usize;
    let mut ty1 = 0usize;
    for ry in 0..ch_sub {
        let brow = (by_base + ry) * bw + bx_base;
        let ms = &buf.pigment_mass[brow..brow + cw_sub];
        let ws_row = &buf.water[brow..brow + cw_sub];
        let mut row_first = cw_sub;
        let mut row_last = 0usize;
        for rx in 0..cw_sub {
            if ms[rx] > 1e-4 || ws_row[rx] > 0.02 {
                if row_first == cw_sub {
                    row_first = rx;
                }
                row_last = rx + 1;
            }
        }
        if row_first < row_last {
            if ty0 == ch_sub {
                ty0 = ry;
            }
            ty1 = ry + 1;
            tx0 = tx0.min(row_first);
            tx1 = tx1.max(row_last);
        }
    }
    if tx0 >= tx1 || ty0 >= ty1 {
        return PhysStrokePatch::empty();
    }
    let x0 = cx0 + tx0;
    let y0 = cy0 + ty0;
    let x1 = cx0 + tx1;
    let y1 = cy0 + ty1;
    let pw = x1 - x0;
    let ph = y1 - y0;
    let mut data = vec![0.0f32; pw * ph];
    let bx_off = bx_base + tx0;
    let by_off = by_base + ty0;
    for ry in 0..ph {
        let py = (y0 + ry) as i32;
        let brow = (by_off + ry) * bw + bx_off;
        let drow = ry * pw;
        for rx in 0..pw {
            let bidx = brow + rx;
            let raw_m = buf.pigment_mass[bidx];
            let raw_w = buf.water[bidx];
            if raw_m <= 1e-4 && raw_w <= 0.02 {
                continue;
            }
            let m = raw_m.min(4.0);
            let w = raw_w.min(2.4);
            let (mut dr_c, mut dg_c, mut db_c) = if m > 1e-4 {
                let wet_sheen = if w > 0.08 {
                    1.0 + (w * 0.06).min(0.05)
                } else {
                    1.0
                };
                let a = crate::xuan_substrate::ink_mass_to_alpha(m * wet_sheen).clamp(0.0, 1.0);
                let sr = buf.pigment_r[bidx].clamp(0.0, 1.0);
                let sg = buf.pigment_g[bidx].clamp(0.0, 1.0);
                let sb = buf.pigment_b[bidx].clamp(0.0, 1.0);
                (1.0 - a + a * sr, 1.0 - a + a * sg, 1.0 - a + a * sb)
            } else {
                let halo = (w * 0.045).min(0.045);
                (1.0 - halo, 1.0 - halo, 1.0 - halo * 0.85)
            };
            (dr_c, dg_c, db_c) = crate::xuan_substrate::LayerXuanState::apply_ink_floor_luma_rgb(
                dr_c,
                dg_c,
                db_c,
                (x0 + rx) as i32,
                py,
                floor_luma,
                paper_seed,
            );
            let r8 = (dr_c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            let g8 = (dg_c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            let b8 = (db_c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            let luma = 0.299 * r8 as f32 + 0.587 * g8 as f32 + 0.114 * b8 as f32;
            data[drow + rx] = ((255.0 - luma) / 255.0).clamp(0.0, 1.0);
        }
    }
    PhysStrokePatch {
        x0,
        y0,
        x1,
        y1,
        data,
    }
}

/// 复合拟合损失：细尺度灰度 L1 + 2×2 粗尺度 L1 + 轮廓 Soft IoU + 水晕边比 + 平滑正则。
fn evaluate_fit_loss_with_stats(
    pred: &[f32],
    target: &[f32],
    target_stats: InkImageStats,
    size: usize,
    smooth_reg: f32,
) -> (FitLossMetrics, InkImageStats) {
    let n = size * size;
    if pred.len() < n || target.len() < n || size < 4 {
        return (
            FitLossMetrics {
                total_loss: 10.0,
                ..Default::default()
            },
            InkImageStats {
                coverage_ratio: 0.0,
                mean_ink: 0.0,
                halo_to_core_ratio: 0.0,
                feibai_ratio: 0.0,
            },
        );
    }
    let inv_035 = 1.0f32 / 0.35;
    let mut l1_sum = 0.0f64;
    let mut inter = 0.0f64;
    let mut uni = 0.0f64;
    for i in 0..n {
        let p = pred[i];
        let t = target[i];
        l1_sum += f64::from((p - t).abs());
        let pm = ((p - 0.08) * inv_035).clamp(0.0, 1.0);
        let tm = ((t - 0.08) * inv_035).clamp(0.0, 1.0);
        inter += f64::from(pm.min(tm));
        uni += f64::from(pm.max(tm));
    }
    let l1_fine = (l1_sum / n as f64) as f32;
    let soft_iou = if uni > 1e-3 {
        (inter / uni) as f32
    } else {
        0.0
    };

    let hs = size / 2;
    let mut coarse_sum = 0.0f64;
    for cy in 0..hs {
        let r0 = (cy * 2) * size;
        let r1 = r0 + size;
        for cx in 0..hs {
            let x0 = cx * 2;
            let p_avg =
                0.25 * (pred[r0 + x0] + pred[r0 + x0 + 1] + pred[r1 + x0] + pred[r1 + x0 + 1]);
            let t_avg = 0.25
                * (target[r0 + x0] + target[r0 + x0 + 1] + target[r1 + x0] + target[r1 + x0 + 1]);
            coarse_sum += f64::from((p_avg - t_avg).abs());
        }
    }
    let l1_coarse = (coarse_sum / (hs * hs).max(1) as f64) as f32;

    let pred_stats = compute_ink_image_stats(pred, size);
    let halo_diff = (pred_stats.halo_to_core_ratio - target_stats.halo_to_core_ratio)
        .abs()
        .min(2.0);
    let feibai_diff = (pred_stats.feibai_ratio - target_stats.feibai_ratio)
        .abs()
        .min(1.0);

    let total_loss = l1_fine * 1.15
        + l1_coarse * 0.85
        + (1.0 - soft_iou) * 0.42
        + halo_diff * 0.08
        + feibai_diff * 0.18
        + smooth_reg;

    (
        FitLossMetrics {
            total_loss,
            l1_fine,
            l1_coarse,
            soft_iou,
            halo_diff,
            smooth_reg,
        },
        pred_stats,
    )
}

pub fn evaluate_fit_loss(
    pred: &[f32],
    target: &[f32],
    target_stats: InkImageStats,
    size: usize,
    smooth_reg: f32,
) -> FitLossMetrics {
    evaluate_fit_loss_with_stats(pred, target, target_stats, size, smooth_reg).0
}

/// 外环材料搜索专用损失（单次计算同时返回外环损失与 FitLossMetrics，消除重复全图统计）。
fn evaluate_outer_material_loss_with_metrics(
    pred: &[f32],
    target: &[f32],
    target_stats: InkImageStats,
    size: usize,
) -> (f32, FitLossMetrics) {
    let (m, pred_stats) = evaluate_fit_loss_with_stats(pred, target, target_stats, size, 0.0);
    let cov_diff = (pred_stats.coverage_ratio - target_stats.coverage_ratio).abs();
    let ink_diff = (pred_stats.mean_ink - target_stats.mean_ink).abs();
    let outer = (1.0 - m.soft_iou) * 0.65
        + cov_diff * 0.55
        + ink_diff * 0.45
        + m.l1_coarse * 0.65
        + m.l1_fine * 0.45
        + m.halo_diff * 0.08;
    (outer, m)
}

/// 外环材料搜索专用损失。
fn evaluate_outer_material_loss(
    pred: &[f32],
    target: &[f32],
    target_stats: InkImageStats,
    size: usize,
) -> f32 {
    evaluate_outer_material_loss_with_metrics(pred, target, target_stats, size).0
}

// ============================================================================
// 超快 O(AABB) 逐笔增量代理光栅化器 + 目标 EDT 距离势场（内环 100x+ 加速核心）
// ============================================================================

/// 单根笔画的紧凑包围盒渲染缓存（仅覆盖自身像素区域，通常几百字节）。
#[derive(Clone, Default)]
struct StrokePatch {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    vals: Vec<f32>,
}

impl StrokePatch {
    #[inline]
    fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
}

/// 预计算的目标真迹势场（含 Soft Mask 与外部欧氏距离场 EDT，引导偏位笔画快速吸附墨脊）。
struct TargetField {
    size: usize,
    ink: Vec<f32>,
    soft_mask: Vec<f32>,
    /// 非墨像素到最近真迹墨迹的归一化距离 [0, 1]（最大截断 24px）
    out_dist: Vec<f32>,
}

impl TargetField {
    fn new(target_ink: &[f32], size: usize) -> Self {
        let n = size * size;
        let mut soft_mask = vec![0.0f32; n];
        for i in 0..n {
            soft_mask[i] = ((target_ink[i] - 0.08) / 0.35).clamp(0.0, 1.0);
        }
        // 精确 O(N) Felzenszwalb-Huttenlocher 欧氏距离场（零八边形各向异性误差）
        let mut dist =
            crate::tile_field::exact_edt_2d(size, size, Some(24.0), |i| target_ink[i] >= 0.14);
        let inv_24 = 1.0f32 / 24.0;
        for d in &mut dist {
            *d *= inv_24;
        }
        Self {
            size,
            ink: target_ink.to_vec(),
            soft_mask,
            out_dist: dist,
        }
    }
}

/// 将单根 `PlannedStroke` 超快光栅化为紧凑 AABB 胶囊补丁（与真实物理引擎笔宽精确标定）。
fn rasterize_stroke_surrogate(
    st: &PlannedStroke,
    size_scale: f32,
    ink_density: f32,
    size: usize,
) -> StrokePatch {
    let mut patch = StrokePatch::default();
    rasterize_stroke_surrogate_into(st, size_scale, ink_density, size, &mut patch);
    patch
}

fn rasterize_stroke_surrogate_into(
    st: &PlannedStroke,
    size_scale: f32,
    ink_density: f32,
    size: usize,
    out: &mut StrokePatch,
) {
    out.x0 = 0;
    out.y0 = 0;
    out.x1 = 0;
    out.y1 = 0;
    out.vals.clear();
    if st.points.len() < 2 {
        return;
    }
    // 标定有效半径系数（与 InkPhysicsWorld 毛笔直径对齐）
    let base_w = (st.brush_size_px * size_scale).clamp(1.2, 64.0);
    let mut min_x = size as f32;
    let mut min_y = size as f32;
    let mut max_x = 0.0f32;
    let mut max_y = 0.0f32;

    let n_pts = st.points.len();
    let mut stack_radii = [0.0f32; 64];
    let mut heap_radii: Vec<f32>;
    let radii: &mut [f32] = if n_pts <= 64 {
        &mut stack_radii[..n_pts]
    } else {
        heap_radii = vec![0.0f32; n_pts];
        &mut heap_radii
    };
    for (i, pt) in st.points.iter().enumerate() {
        let p = pt.pressure.clamp(0.08, 1.0);
        let w = if let Some(wscl) = pt.width_scale {
            (base_w * wscl * (0.58 + 0.42 * p)).clamp(1.0, 56.0)
        } else {
            (base_w * (0.32 + 0.68 * p)).clamp(1.0, 56.0)
        };
        let r = (w * 0.43).max(0.60);
        radii[i] = r;
        let r_ext = r + 1.5;
        min_x = min_x.min(pt.x - r_ext);
        min_y = min_y.min(pt.y - r_ext);
        max_x = max_x.max(pt.x + r_ext);
        max_y = max_y.max(pt.y + r_ext);
    }

    let x0 = (min_x.floor() as isize).clamp(0, size as isize) as usize;
    let y0 = (min_y.floor() as isize).clamp(0, size as isize) as usize;
    let x1 = (max_x.ceil() as isize).clamp(0, size as isize) as usize;
    let y1 = (max_y.ceil() as isize).clamp(0, size as isize) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let pw = x1 - x0;
    let ph = y1 - y0;
    out.x0 = x0;
    out.y0 = y0;
    out.x1 = x1;
    out.y1 = y1;
    out.vals.resize(pw * ph, 0.0f32);
    let vals = &mut out.vals;
    let density = ink_density.clamp(0.45, 0.98);

    for seg in 0..st.points.len() - 1 {
        let p0 = &st.points[seg];
        let p1 = &st.points[seg + 1];
        let r0 = radii[seg];
        let r1 = radii[seg + 1];
        let r_max = r0.max(r1) + 1.1;

        let sx0 =
            ((p0.x.min(p1.x) - r_max).floor() as isize).clamp(x0 as isize, x1 as isize) as usize;
        let sy0 =
            ((p0.y.min(p1.y) - r_max).floor() as isize).clamp(y0 as isize, y1 as isize) as usize;
        let sx1 =
            ((p0.x.max(p1.x) + r_max).ceil() as isize).clamp(x0 as isize, x1 as isize) as usize;
        let sy1 =
            ((p0.y.max(p1.y) + r_max).ceil() as isize).clamp(y0 as isize, y1 as isize) as usize;

        let vx = p1.x - p0.x;
        let vy = p1.y - p0.y;
        let v_len2 = vx * vx + vy * vy;
        let inv_len2 = if v_len2 > 1e-6 { 1.0 / v_len2 } else { 0.0 };

        const INV_AA: f32 = 1.0 / 0.72;
        let dr = r1 - r0;
        let r0_pad = r0 + 0.75;
        let vx_inv = vx * inv_len2;
        let vy_inv = vy * inv_len2;
        for py in sy0..sy1 {
            let fy = py as f32 + 0.5;
            let dy0 = fy - p0.y;
            let dy0_vy = dy0 * vy_inv;
            let row_slice = &mut vals[(py - y0) * pw..];
            for px in sx0..sx1 {
                let slot = &mut row_slice[px - x0];
                if *slot >= density {
                    continue;
                }
                let fx = px as f32 + 0.5;
                let dx0 = fx - p0.x;
                let t = (dx0 * vx_inv + dy0_vy).clamp(0.0, 1.0);
                let ex = dx0 - vx * t;
                let ey = dy0 - vy * t;
                let d2 = ex * ex + ey * ey;
                let r_pad = r0_pad + dr * t;
                if d2 < r_pad * r_pad {
                    let r_inner = r_pad - INV_AA;
                    if r_inner > 0.0 && d2 <= r_inner * r_inner {
                        *slot = density;
                    } else {
                        let cov = ((r_pad - d2.sqrt()) * 0.72).clamp(0.0, 1.0) * density;
                        if cov > *slot {
                            *slot = cov;
                        }
                    }
                }
            }
        }
    }
}

/// 零画布重建的快速整字代理损失评估（复用外部 `canvas` 与 `patch_buf`，用于整体仿射/旋转搜索阶段）。
fn eval_strokes_surrogate_loss_reuse(
    field: &TargetField,
    strokes: &[PlannedStroke],
    size_scale: f32,
    ink_density: f32,
    canvas: &mut [f32],
    patch_buf: &mut StrokePatch,
) -> f32 {
    let ws = field.size;
    let n = ws * ws;
    canvas[..n].fill(0.0);
    for st in strokes {
        rasterize_stroke_surrogate_into(st, size_scale, ink_density, ws, patch_buf);
        if patch_buf.is_empty() {
            continue;
        }
        let pw = patch_buf.x1 - patch_buf.x0;
        for y in patch_buf.y0..patch_buf.y1 {
            let drow = y * ws;
            let srow = (y - patch_buf.y0) * pw;
            for x in patch_buf.x0..patch_buf.x1 {
                let v = patch_buf.vals[srow + (x - patch_buf.x0)];
                if v > canvas[drow + x] {
                    canvas[drow + x] = v;
                }
            }
        }
    }
    let mut l1 = 0.0f64;
    let mut inter = 0.0f64;
    let mut uni = 0.0f64;
    let mut dpen = 0.0f64;
    for i in 0..n {
        let p = canvas[i];
        let t = field.ink[i];
        l1 += f64::from((p - t).abs());
        let pm = ((p - 0.08) / 0.35).clamp(0.0, 1.0);
        let tm = field.soft_mask[i];
        inter += f64::from(pm.min(tm));
        uni += f64::from(pm.max(tm));
        dpen += f64::from(pm * field.out_dist[i]);
    }
    let inv_n = 1.0 / n as f64;
    let l1_fine = (l1 * inv_n) as f32;
    let soft_iou = if uni > 1e-3 {
        (inter / uni) as f32
    } else {
        0.0
    };
    let dist_term = (dpen * inv_n) as f32;
    l1_fine * 1.45 + (1.0 - soft_iou) * 0.62 + dist_term * 0.55
}

/// 增量代理画布：维护各笔画缓存，支持 O(AABB) 精确评估单笔更新后的全局复合损失。
struct IncrementalSurrogate<'a> {
    field: &'a TargetField,
    size_scale: f32,
    ink_density: f32,
    patches: Vec<StrokePatch>,
    /// 除当前活动笔画之外的静态合成底图
    bg: Vec<f32>,
    /// 当前完整画布的 4 个精确累加统计量
    l1_sum: f64,
    inter_sum: f64,
    uni_sum: f64,
    dist_pen_sum: f64,
}

impl<'a> IncrementalSurrogate<'a> {
    fn new(
        field: &'a TargetField,
        strokes: &[PlannedStroke],
        size_scale: f32,
        ink_density: f32,
    ) -> Self {
        let patches: Vec<StrokePatch> = strokes
            .iter()
            .map(|st| rasterize_stroke_surrogate(st, size_scale, ink_density, field.size))
            .collect();
        let n = field.size * field.size;
        let mut s = Self {
            field,
            size_scale,
            ink_density,
            patches,
            bg: vec![0.0f32; n],
            l1_sum: 0.0,
            inter_sum: 0.0,
            uni_sum: 0.0,
            dist_pen_sum: 0.0,
        };
        s.recompute_full_metrics();
        s
    }

    fn compose_all(&self) -> Vec<f32> {
        let n = self.field.size * self.field.size;
        let mut out = vec![0.0f32; n];
        for p in &self.patches {
            if p.is_empty() {
                continue;
            }
            let pw = p.x1 - p.x0;
            for y in p.y0..p.y1 {
                let drow = y * self.field.size;
                let srow = (y - p.y0) * pw;
                for x in p.x0..p.x1 {
                    let v = p.vals[srow + (x - p.x0)];
                    if v > out[drow + x] {
                        out[drow + x] = v;
                    }
                }
            }
        }
        out
    }

    fn recompute_full_metrics(&mut self) {
        let full = self.compose_all();
        let n = self.field.size * self.field.size;
        let mut l1 = 0.0f64;
        let mut inter = 0.0f64;
        let mut uni = 0.0f64;
        let mut dpen = 0.0f64;
        for i in 0..n {
            let p = full[i];
            let t = self.field.ink[i];
            l1 += f64::from((p - t).abs());
            let pm = ((p - 0.08) / 0.35).clamp(0.0, 1.0);
            let tm = self.field.soft_mask[i];
            inter += f64::from(pm.min(tm));
            uni += f64::from(pm.max(tm));
            dpen += f64::from(pm * self.field.out_dist[i]);
        }
        self.l1_sum = l1;
        self.inter_sum = inter;
        self.uni_sum = uni;
        self.dist_pen_sum = dpen;
    }

    #[inline]
    fn loss_from_sums(&self, l1: f64, inter: f64, uni: f64, dpen: f64, reg: f32) -> f32 {
        let inv_n = 1.0 / (self.field.size * self.field.size) as f64;
        let l1_fine = (l1 * inv_n) as f32;
        let soft_iou = if uni > 1e-3 {
            (inter / uni) as f32
        } else {
            0.0
        };
        let dist_term = (dpen * inv_n) as f32;
        l1_fine * 1.45 + (1.0 - soft_iou) * 0.62 + dist_term * 0.55 + reg
    }

    #[inline]
    fn current_loss(&self) -> f32 {
        self.loss_from_sums(
            self.l1_sum,
            self.inter_sum,
            self.uni_sum,
            self.dist_pen_sum,
            0.0,
        )
    }

    /// 为优化第 `active_idx` 根笔画预合成其余 `N-1` 根笔画的静态底图。
    fn prepare_bg_excluding(&mut self, active_idx: usize) {
        self.bg.fill(0.0);
        for (i, p) in self.patches.iter().enumerate() {
            if i == active_idx || p.is_empty() {
                continue;
            }
            let pw = p.x1 - p.x0;
            for y in p.y0..p.y1 {
                let drow = y * self.field.size;
                let srow = (y - p.y0) * pw;
                for x in p.x0..p.x1 {
                    let v = p.vals[srow + (x - p.x0)];
                    if v > self.bg[drow + x] {
                        self.bg[drow + x] = v;
                    }
                }
            }
        }
    }

    /// O(AABB) 精确评估将 `active_idx` 替换为 `cand_patch` 后的新全局损失与增量统计。
    fn eval_patch_delta(
        &self,
        active_idx: usize,
        cand_patch: &StrokePatch,
        reg: f32,
    ) -> (f32, f64, f64, f64, f64) {
        let old_p = &self.patches[active_idx];
        let (x0, y0, x1, y1) = match (old_p.is_empty(), cand_patch.is_empty()) {
            (true, true) => {
                return (
                    self.loss_from_sums(
                        self.l1_sum,
                        self.inter_sum,
                        self.uni_sum,
                        self.dist_pen_sum,
                        reg,
                    ),
                    self.l1_sum,
                    self.inter_sum,
                    self.uni_sum,
                    self.dist_pen_sum,
                );
            }
            (true, false) => (cand_patch.x0, cand_patch.y0, cand_patch.x1, cand_patch.y1),
            (false, true) => (old_p.x0, old_p.y0, old_p.x1, old_p.y1),
            (false, false) => (
                old_p.x0.min(cand_patch.x0),
                old_p.y0.min(cand_patch.y0),
                old_p.x1.max(cand_patch.x1),
                old_p.y1.max(cand_patch.y1),
            ),
        };

        let mut l1 = self.l1_sum;
        let mut inter = self.inter_sum;
        let mut uni = self.uni_sum;
        let mut dpen = self.dist_pen_sum;

        let old_w = old_p.x1.saturating_sub(old_p.x0);
        let new_w = cand_patch.x1.saturating_sub(cand_patch.x0);
        for y in y0..y1 {
            let row = y * self.field.size;
            let old_in_y = y >= old_p.y0 && y < old_p.y1;
            let new_in_y = y >= cand_patch.y0 && y < cand_patch.y1;
            if !old_in_y && !new_in_y {
                continue;
            }
            let old_row = if old_in_y { (y - old_p.y0) * old_w } else { 0 };
            let new_row = if new_in_y {
                (y - cand_patch.y0) * new_w
            } else {
                0
            };
            for x in x0..x1 {
                let v_old = if old_in_y && x >= old_p.x0 && x < old_p.x1 {
                    old_p.vals[old_row + (x - old_p.x0)]
                } else {
                    0.0
                };
                let v_new = if new_in_y && x >= cand_patch.x0 && x < cand_patch.x1 {
                    cand_patch.vals[new_row + (x - cand_patch.x0)]
                } else {
                    0.0
                };
                if (v_new - v_old).abs() < 1e-6 {
                    continue;
                }
                let idx = row + x;
                let b = self.bg[idx];
                let p_old = b.max(v_old);
                let p_new = b.max(v_new);
                if (p_new - p_old).abs() < 1e-6 {
                    continue;
                }
                const INV_MASK: f32 = 1.0 / 0.35;
                let t = self.field.ink[idx];
                l1 += f64::from((p_new - t).abs() - (p_old - t).abs());
                let pm_old = ((p_old - 0.08) * INV_MASK).clamp(0.0, 1.0);
                let pm_new = ((p_new - 0.08) * INV_MASK).clamp(0.0, 1.0);
                let tm = self.field.soft_mask[idx];
                inter += f64::from(pm_new.min(tm) - pm_old.min(tm));
                uni += f64::from(pm_new.max(tm) - pm_old.max(tm));
                dpen += f64::from((pm_new - pm_old) * self.field.out_dist[idx]);
            }
        }
        let loss = self.loss_from_sums(l1, inter, uni, dpen, reg);
        (loss, l1, inter, uni, dpen)
    }

    #[inline]
    fn commit_patch(&mut self, active_idx: usize, patch: StrokePatch, sums: (f64, f64, f64, f64)) {
        self.patches[active_idx] = patch;
        self.l1_sum = sums.0;
        self.inter_sum = sums.1;
        self.uni_sum = sums.2;
        self.dist_pen_sum = sums.3;
    }
}

/// Zhang-Suen 细化 + 连通域去噪 + 毛刺剪枝 + 共线断笔缝合 + 端头延伸到墨迹边界 + EDT 半径反演。
fn extract_strokes_from_ink_skeleton(
    target_ink: &[f32],
    size: usize,
    max_strokes: usize,
    is_cursive: bool,
) -> Vec<PlannedStroke> {
    let n = size * size;
    if size < 16 || target_ink.len() < n {
        return Vec::new();
    }

    let mut active_vals: Vec<f32> = target_ink.iter().copied().filter(|&v| v > 0.08).collect();
    if active_vals.len() < 12 {
        return Vec::new();
    }
    active_vals.sort_by(|a, b| a.total_cmp(b));
    let p90 = active_vals[((active_vals.len() * 90) / 100).min(active_vals.len() - 1)];
    let thresh = if p90 < 0.56 || is_cursive {
        (p90 * 0.22).clamp(0.08, 0.34)
    } else {
        (p90 * 0.28).clamp(0.14, 0.40)
    };

    // Canny 式滞后双阈值：高阈值锚定主干，低阈值沿 8-邻域连通生长吸纳枯笔飞白与细弱牵丝
    let t_low = if is_cursive || p90 < 0.56 {
        (thresh * 0.45).clamp(0.055, 0.16)
    } else {
        (thresh * 0.58).clamp(0.08, 0.22)
    };
    let mut mask = vec![0u8; n];
    let mut hq = Vec::with_capacity(1024);
    for (i, &val) in target_ink.iter().take(n).enumerate() {
        if val >= thresh {
            mask[i] = 1;
            hq.push(i);
        }
    }
    let mut hhead = 0usize;
    while hhead < hq.len() {
        let idx = hq[hhead];
        hhead += 1;
        let cx = idx % size;
        let cy = idx / size;
        for dy in -1isize..=1 {
            for dx in -1isize..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = cx as isize + dx;
                let ny = cy as isize + dy;
                if nx >= 0 && ny >= 0 && (nx as usize) < size && (ny as usize) < size {
                    let nidx = (ny as usize) * size + (nx as usize);
                    if mask[nidx] == 0 && target_ink[nidx] >= t_low {
                        mask[nidx] = 1;
                        hq.push(nidx);
                    }
                }
            }
        }
    }

    // 连通域过滤：移除微小噪点块
    let min_cc_area = ((n as f32) * 0.0007).round().clamp(8.0, 20.0) as usize;
    let mut visited_cc = vec![false; n];
    let mut queue = Vec::with_capacity(256);
    let mut comp = Vec::with_capacity(256);
    for sy in 0..size {
        for sx in 0..size {
            let sidx = sy * size + sx;
            if visited_cc[sidx] || mask[sidx] == 0 {
                continue;
            }
            visited_cc[sidx] = true;
            queue.clear();
            comp.clear();
            queue.push((sx, sy));
            let mut head = 0usize;
            while head < queue.len() {
                let (cx, cy) = queue[head];
                head += 1;
                comp.push(cy * size + cx);
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < size && (ny as usize) < size {
                            let ux = nx as usize;
                            let uy = ny as usize;
                            let nidx = uy * size + ux;
                            if !visited_cc[nidx] && mask[nidx] != 0 {
                                visited_cc[nidx] = true;
                                queue.push((ux, uy));
                            }
                        }
                    }
                }
            }
            if comp.len() < min_cc_area {
                for &idx in &comp {
                    mask[idx] = 0;
                }
            }
        }
    }

    // 3x3 闭运算填补细微飞白针孔
    let mut closed = mask.clone();
    for y in 1..size - 1 {
        for x in 1..size - 1 {
            if mask[y * size + x] == 0 {
                let mut hit = 0u8;
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if mask[((y as isize + dy) as usize) * size + (x as isize + dx) as usize]
                            != 0
                        {
                            hit += 1;
                        }
                    }
                }
                if hit >= 5 {
                    closed[y * size + x] = 1;
                }
            }
        }
    }

    // 精确 O(N) 内部欧氏距离变换（EDT）估计每处局部笔画半径
    let dist = crate::tile_field::exact_edt_2d(size, size, Some(20.0), |i| closed[i] == 0);

    // Zhang-Suen 细化
    let mut skel = closed;
    let mut to_del = Vec::new();
    for _iter in 0..36 {
        let mut changed = false;
        for step in 0..2 {
            to_del.clear();
            for y in 1..size - 1 {
                for x in 1..size - 1 {
                    let idx = y * size + x;
                    if skel[idx] == 0 {
                        continue;
                    }
                    let p2 = skel[(y - 1) * size + x];
                    let p3 = skel[(y - 1) * size + x + 1];
                    let p4 = skel[y * size + x + 1];
                    let p5 = skel[(y + 1) * size + x + 1];
                    let p6 = skel[(y + 1) * size + x];
                    let p7 = skel[(y + 1) * size + x - 1];
                    let p8 = skel[y * size + x - 1];
                    let p9 = skel[(y - 1) * size + x - 1];
                    let b = p2 + p3 + p4 + p5 + p6 + p7 + p8 + p9;
                    if !(2..=6).contains(&b) {
                        continue;
                    }
                    let ring = [p2, p3, p4, p5, p6, p7, p8, p9, p2];
                    let mut a = 0u8;
                    for k in 0..8 {
                        if ring[k] == 0 && ring[k + 1] == 1 {
                            a += 1;
                        }
                    }
                    if a != 1 {
                        continue;
                    }
                    let cond = if step == 0 {
                        p2 * p4 * p6 == 0 && p4 * p6 * p8 == 0
                    } else {
                        p2 * p4 * p8 == 0 && p2 * p6 * p8 == 0
                    };
                    if cond {
                        to_del.push(idx);
                    }
                }
            }
            if !to_del.is_empty() {
                changed = true;
                for &idx in &to_del {
                    skel[idx] = 0;
                }
            }
        }
        if !changed {
            break;
        }
    }

    let nbrs: [(isize, isize); 8] = [
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (-1, 0),
        (-1, -1),
        (0, -1),
        (1, -1),
    ];
    let degree = |x: usize, y: usize, grid: &[u8]| -> usize {
        let mut d = 0usize;
        for &(dx, dy) in &nbrs {
            let nx = x as isize + dx;
            let ny = y as isize + dy;
            if nx >= 0
                && ny >= 0
                && (nx as usize) < size
                && (ny as usize) < size
                && grid[(ny as usize) * size + (nx as usize)] != 0
            {
                d += 1;
            }
        }
        d
    };

    // 短毛刺剪枝（最多 3 轮剥离连接到分叉口的 <= 3px 细毛刺）
    for _ in 0..3 {
        let mut spurs = Vec::new();
        for y in 1..size - 1 {
            for x in 1..size - 1 {
                if skel[y * size + x] != 0 && degree(x, y, &skel) == 1 {
                    let mut branch = vec![(x, y)];
                    let mut cx = x;
                    let mut cy = y;
                    let mut prev = (x, y);
                    let mut hit_junction = false;
                    for _step in 0..3 {
                        let mut next = None;
                        for &(dx, dy) in &nbrs {
                            let nx = (cx as isize + dx) as usize;
                            let ny = (cy as isize + dy) as usize;
                            if (nx, ny) != prev && skel[ny * size + nx] != 0 {
                                next = Some((nx, ny));
                                break;
                            }
                        }
                        if let Some((nx, ny)) = next {
                            if degree(nx, ny, &skel) >= 3 {
                                hit_junction = true;
                                break;
                            }
                            branch.push((nx, ny));
                            prev = (cx, cy);
                            cx = nx;
                            cy = ny;
                        } else {
                            break;
                        }
                    }
                    if hit_junction {
                        spurs.extend(branch);
                    }
                }
            }
        }
        if spurs.is_empty() {
            break;
        }
        for (sx, sy) in spurs {
            skel[sy * size + sx] = 0;
        }
    }

    let mut endpoints = Vec::new();
    let mut others = Vec::new();
    for y in 1..size - 1 {
        for x in 1..size - 1 {
            if skel[y * size + x] != 0 {
                if degree(x, y, &skel) == 1 {
                    endpoints.push((x, y));
                } else {
                    others.push((x, y));
                }
            }
        }
    }
    endpoints.sort_by_key(|&(x, y)| (y, x));
    others.sort_by_key(|&(x, y)| (y, x));

    let mut visited = vec![false; n];
    let mut raw_paths: Vec<Vec<(f32, f32, f32)>> = Vec::new();

    for &(sx, sy) in endpoints.iter().chain(others.iter()) {
        if visited[sy * size + sx] {
            continue;
        }
        let mut path: Vec<(f32, f32, f32)> = Vec::new();
        let mut cx = sx;
        let mut cy = sy;
        let mut prev_dir: Option<(f32, f32)> = None;
        loop {
            let idx = cy * size + cx;
            visited[idx] = true;
            path.push((cx as f32 + 0.5, cy as f32 + 0.5, dist[idx].max(1.0)));

            let mut best: Option<(usize, usize, f32)> = None;
            for &(dx, dy) in &nbrs {
                let nx = cx as isize + dx;
                let ny = cy as isize + dy;
                if nx < 0 || ny < 0 || (nx as usize) >= size || (ny as usize) >= size {
                    continue;
                }
                let ux = nx as usize;
                let uy = ny as usize;
                let nidx = uy * size + ux;
                if skel[nidx] == 0 || visited[nidx] {
                    continue;
                }
                let len = ((dx * dx + dy * dy) as f32).sqrt();
                let ux_d = dx as f32 / len;
                let uy_d = dy as f32 / len;
                let score = if let Some((px, py)) = prev_dir {
                    px * ux_d + py * uy_d + dist[nidx] * 0.02
                } else {
                    dist[nidx] * 0.05
                };
                if best.is_none_or(|b| score > b.2) {
                    best = Some((ux, uy, score));
                }
            }
            if let Some((nx, ny, _)) = best {
                let dx = nx as f32 - cx as f32;
                let dy = ny as f32 - cy as f32;
                let len = (dx * dx + dy * dy).sqrt().max(1e-4);
                prev_dir = Some((dx / len, dy / len));
                cx = nx;
                cy = ny;
            } else {
                break;
            }
        }
        let max_r = path.iter().map(|q| q.2).fold(0.0f32, f32::max);
        if path.len() >= 4 || (path.len() >= 2 && max_r >= 1.8) {
            raw_paths.push(path);
        }
    }

    if raw_paths.is_empty() {
        return Vec::new();
    }

    // 共线断笔缝合：将交叉口处被打断的共线片段重新连成连续长笔画
    let end_tangent = |p: &[(f32, f32, f32)], at_end: bool| -> (f32, f32) {
        let len = p.len();
        let k = 4.min(len - 1);
        let (dx, dy) = if at_end {
            (
                p[len - 1].0 - p[len - 1 - k].0,
                p[len - 1].1 - p[len - 1 - k].1,
            )
        } else {
            (p[0].0 - p[k].0, p[0].1 - p[k].1)
        };
        let d = (dx * dx + dy * dy).sqrt().max(1e-4);
        (dx / d, dy / d)
    };
    loop {
        let mut best_merge: Option<(usize, usize, bool, bool, f32)> = None;
        for i in 0..raw_paths.len() {
            for j in (i + 1)..raw_paths.len() {
                for &i_end in &[true, false] {
                    let pi = if i_end {
                        *raw_paths[i].last().unwrap()
                    } else {
                        raw_paths[i][0]
                    };
                    let ti = end_tangent(&raw_paths[i], i_end);
                    for &j_end in &[false, true] {
                        let pj = if j_end {
                            *raw_paths[j].last().unwrap()
                        } else {
                            raw_paths[j][0]
                        };
                        let dx = pj.0 - pi.0;
                        let dy = pj.1 - pi.1;
                        let gap = (dx * dx + dy * dy).sqrt();
                        let max_stitch_gap = if is_cursive { 10.5 } else { 6.5 };
                        if gap > max_stitch_gap {
                            continue;
                        }
                        let tj = end_tangent(&raw_paths[j], j_end);
                        // 两条向外切线应近似反向（dot < -0.62）
                        let dir_align = -(ti.0 * tj.0 + ti.1 * tj.1);
                        if dir_align < 0.62 {
                            continue;
                        }
                        let bridge_ok = if gap > 1.2 {
                            let bx = dx / gap;
                            let by = dy / gap;
                            ti.0 * bx + ti.1 * by > 0.55
                        } else {
                            true
                        };
                        if !bridge_ok {
                            continue;
                        }
                        let score = dir_align * 2.0 - gap * 0.2;
                        if best_merge.is_none_or(|b| score > b.4) {
                            best_merge = Some((i, j, i_end, j_end, score));
                        }
                    }
                }
            }
        }
        if let Some((i, j, i_end, j_end, _)) = best_merge {
            let mut pj = raw_paths.remove(j);
            let mut pi = raw_paths.remove(i);
            if !i_end {
                pi.reverse();
            }
            if j_end {
                pj.reverse();
            }
            pi.extend(pj);
            raw_paths.push(pi);
        } else {
            break;
        }
    }

    raw_paths.retain(|p| {
        p.len() >= 4 || (p.len() >= 2 && p.iter().map(|q| q.2).fold(0.0f32, f32::max) >= 1.8)
    });
    if raw_paths.is_empty() {
        return Vec::new();
    }

    // 端头精确延伸到真迹墨迹边界（补偿 Zhang-Suen 细化导致的首尾半径缩水）
    let sample_ink = |x: f32, y: f32| -> f32 {
        let ix = x.round() as isize;
        let iy = y.round() as isize;
        if ix < 0 || iy < 0 || ix >= size as isize || iy >= size as isize {
            0.0
        } else {
            target_ink[iy as usize * size + ix as usize]
        }
    };
    for p in &mut raw_paths {
        if p.len() >= 4 {
            // 起点反向延伸
            let t0 = end_tangent(p, false);
            let r0 = p[0].2;
            let max_ext = (r0 * 0.90).clamp(1.0, 7.0);
            let mut ext_start = Vec::new();
            let mut step = 0.8f32;
            while step <= max_ext {
                let nx = (p[0].0 + t0.0 * step).clamp(1.0, size as f32 - 2.0);
                let ny = (p[0].1 + t0.1 * step).clamp(1.0, size as f32 - 2.0);
                if sample_ink(nx, ny) >= thresh * 0.85 {
                    let nr = (r0 * (1.0 - 0.35 * (step / max_ext))).max(1.0);
                    ext_start.push((nx, ny, nr));
                    step += 0.8;
                } else {
                    break;
                }
            }
            if !ext_start.is_empty() {
                ext_start.reverse();
                ext_start.extend(p.iter().copied());
                *p = ext_start;
            }
            // 终点正向延伸
            let t1 = end_tangent(p, true);
            let last = *p.last().unwrap();
            let r1 = last.2;
            let max_ext1 = (r1 * 0.90).clamp(1.0, 7.0);
            let mut step1 = 0.8f32;
            while step1 <= max_ext1 {
                let nx = (last.0 + t1.0 * step1).clamp(1.0, size as f32 - 2.0);
                let ny = (last.1 + t1.1 * step1).clamp(1.0, size as f32 - 2.0);
                if sample_ink(nx, ny) >= thresh * 0.85 {
                    let nr = (r1 * (1.0 - 0.35 * (step1 / max_ext1))).max(1.0);
                    p.push((nx, ny, nr));
                    step1 += 0.8;
                } else {
                    break;
                }
            }
        }
    }

    raw_paths.sort_by(|a, b| {
        let sa: f32 = a.iter().map(|p| p.2).sum();
        let sb: f32 = b.iter().map(|p| p.2).sum();
        sb.total_cmp(&sa)
    });
    raw_paths.truncate(max_strokes);
    raw_paths.sort_by(|a, b| {
        let ay = a[0].1;
        let by = b[0].1;
        ((ay / 16.0).floor() as i32, a[0].0 as i32)
            .cmp(&((by / 16.0).floor() as i32, b[0].0 as i32))
    });

    let mut strokes = Vec::with_capacity(raw_paths.len());
    let mut time_ms = 0.0f32;
    for (si, raw) in raw_paths.iter().enumerate() {
        // 无收缩 Taubin 平滑（lambda=+0.45 去像素台阶，mu=-0.46 反收缩补偿，防止草书大弧线切弦内缩）
        let mut sm = raw.clone();
        if sm.len() >= 3 {
            let prev = sm.clone();
            for i in 1..prev.len() - 1 {
                let lx = 0.5 * (prev[i - 1].0 + prev[i + 1].0) - prev[i].0;
                let ly = 0.5 * (prev[i - 1].1 + prev[i + 1].1) - prev[i].1;
                sm[i].0 = prev[i].0 + 0.45 * lx;
                sm[i].1 = prev[i].1 + 0.45 * ly;
                sm[i].2 = 0.25 * prev[i - 1].2 + 0.5 * prev[i].2 + 0.25 * prev[i + 1].2;
            }
            let mid = sm.clone();
            for i in 1..mid.len() - 1 {
                let lx = 0.5 * (mid[i - 1].0 + mid[i + 1].0) - mid[i].0;
                let ly = 0.5 * (mid[i - 1].1 + mid[i + 1].1) - mid[i].1;
                sm[i].0 = (mid[i].0 - 0.46 * lx).clamp(1.0, size as f32 - 2.0);
                sm[i].1 = (mid[i].1 - 0.46 * ly).clamp(1.0, size as f32 - 2.0);
            }
        }
        let target_pts = if sm.len() <= 4 {
            4
        } else {
            (sm.len() / 3).clamp(7, 24)
        };
        let mut widths: Vec<f32> = sm.iter().map(|p| p.2 * 1.92).collect();
        widths.sort_by(|a, b| a.total_cmp(b));
        let base_brush = widths[((widths.len() * 75) / 100).min(widths.len() - 1)].clamp(2.8, 19.0);

        let mut pts = Vec::with_capacity(target_pts);
        let start_t = time_ms;
        for k in 0..target_pts {
            let u = k as f32 / (target_pts - 1).max(1) as f32;
            let fidx = u * (sm.len() - 1) as f32;
            let i0 = (fidx.floor() as usize).min(sm.len() - 1);
            let i1 = (i0 + 1).min(sm.len() - 1);
            let frac = fidx - i0 as f32;
            let x = sm[i0].0 * (1.0 - frac) + sm[i1].0 * frac;
            let y = sm[i0].1 * (1.0 - frac) + sm[i1].1 * frac;
            let r = sm[i0].2 * (1.0 - frac) + sm[i1].2 * frac;
            let local_w = (r * 1.92).clamp(1.5, 32.0);
            let pressure = (local_w / base_brush).clamp(0.20, 1.0);
            let speed = (165.0 * (1.10 - pressure * 0.45)).clamp(65.0, 220.0);
            let dwell = if k == 0 || k + 1 == target_pts {
                32.0 * pressure
            } else {
                8.0 * pressure
            };
            if k > 0 {
                let prev: &PlannedStrokePoint = &pts[k - 1];
                let seg = ((x - prev.x).powi(2) + (y - prev.y).powi(2)).sqrt();
                time_ms += (seg / speed) * 1000.0 + dwell;
            }
            let roll = if k > 0 {
                let prev: &PlannedStrokePoint = &pts[k - 1];
                ((y - prev.y).atan2(x - prev.x).to_degrees() * 0.25).clamp(-45.0, 45.0)
            } else {
                0.0
            };
            pts.push(PlannedStrokePoint {
                x,
                y,
                z: (1.0 - pressure).clamp(0.05, 0.85),
                pressure,
                tilt_x: 0.0,
                tilt_y: 0.0,
                roll_deg: roll,
                speed_px_s: speed,
                dwell_ms: dwell,
                time_ms,
                width_scale: Some((local_w / base_brush).clamp(0.28, 1.55)),
                width_left: None,
                width_right: None,
                nib_angle_deg: None,
                nib_ar: None,
                tilt_angle_deg: None,
            });
        }
        let dur = (time_ms - start_t).max(20.0);
        time_ms += 22.0;
        strokes.push(PlannedStroke {
            stroke_index: si,
            kind: StrokeKind::Heng,
            is_primary: si == 0,
            component_slot: 255,
            entry_style: "lufeng".into(),
            exit_style: "chufeng".into(),
            edge_mode: "mixed".into(),
            corner_style: "round".into(),
            brush_size_px: base_brush,
            qiansi_from_prev: si > 0,
            duration_ms: dur,
            recommended_pressure_curve: "medial_axis_edt".into(),
            recommended_speed_curve: "fluid_cursive".into(),
            points: pts,
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Flowing,
            key_actions: Vec::new(),
        });
    }
    purify_extracted_strokes(&mut strokes, target_ink, size);
    strokes
}

/// CaliSkel v6.6–v9.0 骨架净化管线：
/// 1) 裁除起收笔 135°+ 骨架尾刺倒刺（micro_hooks）；
/// 2) 交叉口切向连续断笔缝合（split_gap / y_junction_chains）；
/// 3) 清除 ≥82% 落入更长主笔画丝带内的冗余子笔画（contained_dup）；
/// 4) 锁角 Taubin 中轴去锯齿（保持转角 >42° 锐度）；
/// 5) 自然运笔方向约束（横左→右、竖上→下、撇捺下行，翻转时同步对调左右半宽与时间戳）。
fn purify_extracted_strokes(strokes: &mut Vec<PlannedStroke>, target_ink: &[f32], ws: usize) {
    if strokes.is_empty() {
        return;
    }

    // 1) 起收笔 135°+ 尾刺倒刺裁除
    for st in strokes.iter_mut() {
        let mut trimmed = true;
        while trimmed && st.points.len() >= 4 {
            trimmed = false;
            // 首端尾刺检测
            let p0 = &st.points[0];
            let p1 = &st.points[1];
            let p2 = &st.points[2];
            let d01x = p1.x - p0.x;
            let d01y = p1.y - p0.y;
            let l01 = d01x.hypot(d01y);
            let d12x = p2.x - p1.x;
            let d12y = p2.y - p1.y;
            let l12 = d12x.hypot(d12y);
            if l01 < 7.5 && l01 > 1e-3 && l12 > 1e-3 {
                let cos_a = (d01x * d12x + d01y * d12y) / (l01 * l12);
                if cos_a < -0.707 {
                    st.points.remove(0);
                    trimmed = true;
                    continue;
                }
            }
            // 尾端尾刺检测
            let n = st.points.len();
            let q0 = &st.points[n - 3];
            let q1 = &st.points[n - 2];
            let q2 = &st.points[n - 1];
            let e01x = q1.x - q0.x;
            let e01y = q1.y - q0.y;
            let le01 = e01x.hypot(e01y);
            let e12x = q2.x - q1.x;
            let e12y = q2.y - q1.y;
            let le12 = e12x.hypot(e12y);
            if le12 < 7.5 && le01 > 1e-3 && le12 > 1e-3 {
                let cos_b = (e01x * e12x + e01y * e12y) / (le01 * le12);
                if cos_b < -0.707 {
                    st.points.pop();
                    trimmed = true;
                }
            }
        }
    }

    // 2) 交叉口切向连续断笔缝合（仅当两段端点距离 ≤ 6.5px、切向夹角 cos > 0.68 且中点有墨）
    let mut merged = true;
    while merged && strokes.len() >= 2 {
        merged = false;
        'outer: for i in 0..strokes.len() {
            if strokes[i].points.len() < 2 {
                continue;
            }
            let ni = strokes[i].points.len();
            let a_end = &strokes[i].points[ni - 1];
            let a_prev = &strokes[i].points[ni - 2];
            let tax = a_end.x - a_prev.x;
            let tay = a_end.y - a_prev.y;
            let la = tax.hypot(tay);
            if la < 1e-3 {
                continue;
            }
            let (ux, uy) = (tax / la, tay / la);
            for j in 0..strokes.len() {
                if i == j || strokes[j].points.len() < 2 {
                    continue;
                }
                let nj = strokes[j].points.len();
                // 尝试 j 正向（首接尾）或反向（尾接尾）
                for rev_j in [false, true] {
                    let (b_start, b_next) = if !rev_j {
                        (&strokes[j].points[0], &strokes[j].points[1])
                    } else {
                        (&strokes[j].points[nj - 1], &strokes[j].points[nj - 2])
                    };
                    let gap = (b_start.x - a_end.x).hypot(b_start.y - a_end.y);
                    if gap > 6.5 {
                        continue;
                    }
                    let tbx = b_next.x - b_start.x;
                    let tby = b_next.y - b_start.y;
                    let lb = tbx.hypot(tby);
                    if lb < 1e-3 {
                        continue;
                    }
                    let cos_t = ux * (tbx / lb) + uy * (tby / lb);
                    if cos_t < 0.68 {
                        continue;
                    }
                    let mx = ((a_end.x + b_start.x) * 0.5)
                        .round()
                        .clamp(0.0, (ws - 1) as f32) as usize;
                    let my = ((a_end.y + b_start.y) * 0.5)
                        .round()
                        .clamp(0.0, (ws - 1) as f32) as usize;
                    if target_ink[my * ws + mx] < 0.18 {
                        continue;
                    }
                    let mut st_j = strokes.remove(j);
                    let dst_idx = if j < i { i - 1 } else { i };
                    if rev_j {
                        st_j.points.reverse();
                        for pt in &mut st_j.points {
                            std::mem::swap(&mut pt.width_left, &mut pt.width_right);
                        }
                    }
                    // 若端点几乎重合则去重一个点
                    if gap < 1.2 && st_j.points.len() > 1 {
                        strokes[dst_idx]
                            .points
                            .extend(st_j.points.into_iter().skip(1));
                    } else {
                        strokes[dst_idx].points.extend(st_j.points);
                    }
                    merged = true;
                    break 'outer;
                }
            }
        }
    }

    // 3) 清除被更长主笔画丝带完全包裹（≥82% 点落入主笔内部）的冗余子笔画
    let arc_lens: Vec<f32> = strokes
        .iter()
        .map(|st| {
            st.points
                .windows(2)
                .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
                .sum()
        })
        .collect();
    let mut keep = vec![true; strokes.len()];
    for i in 0..strokes.len() {
        if strokes[i].points.len() < 2 {
            keep[i] = false;
            continue;
        }
        let mut inside_other = false;
        for j in 0..strokes.len() {
            if i == j || !keep[j] || arc_lens[j] < arc_lens[i] * 1.18 {
                continue;
            }
            let r_j = (strokes[j].brush_size_px * 0.58).max(2.2);
            let r_j2 = r_j * r_j;
            let mut covered = 0usize;
            for pt in &strokes[i].points {
                if strokes[j].points.iter().any(|q| {
                    let dx = pt.x - q.x;
                    let dy = pt.y - q.y;
                    dx * dx + dy * dy <= r_j2
                }) {
                    covered += 1;
                }
            }
            if covered as f32 / strokes[i].points.len() as f32 >= 0.82 {
                inside_other = true;
                break;
            }
        }
        if inside_other {
            keep[i] = false;
        }
    }
    let mut idx_k = 0usize;
    strokes.retain(|_| {
        let k = keep[idx_k];
        idx_k += 1;
        k
    });

    // 4) 锁角 Taubin 中轴去锯齿（保持 >42° 锐利转折不圆钝）
    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n < 4 {
            continue;
        }
        let mut locked = vec![false; n];
        locked[0] = true;
        locked[n - 1] = true;
        for i in 1..(n - 1) {
            let v1x = st.points[i].x - st.points[i - 1].x;
            let v1y = st.points[i].y - st.points[i - 1].y;
            let v2x = st.points[i + 1].x - st.points[i].x;
            let v2y = st.points[i + 1].y - st.points[i].y;
            let l1 = v1x.hypot(v1y);
            let l2 = v2x.hypot(v2y);
            if l1 > 1e-3 && l2 > 1e-3 {
                let cos_a = (v1x * v2x + v1y * v2y) / (l1 * l2);
                if cos_a < 0.743 {
                    // > 42° 折角锁死
                    locked[i] = true;
                }
            }
        }
        let max_c = (ws as f32 - 2.0).max(2.0);
        for _ in 0..2 {
            for &factor in &[0.42f32, -0.44f32] {
                let snap: Vec<(f32, f32)> = st.points.iter().map(|p| (p.x, p.y)).collect();
                for i in 1..(n - 1) {
                    if locked[i] {
                        continue;
                    }
                    let mx = 0.5 * (snap[i - 1].0 + snap[i + 1].0);
                    let my = 0.5 * (snap[i - 1].1 + snap[i + 1].1);
                    st.points[i].x = (snap[i].0 + factor * (mx - snap[i].0)).clamp(1.0, max_c);
                    st.points[i].y = (snap[i].1 + factor * (my - snap[i].1)).clamp(1.0, max_c);
                }
            }
        }
    }

    // 5) 自然书写运笔方向约束（横左→右、竖上→下、撇捺下行）
    let mut cur_t = 0.0f32;
    for (si, st) in strokes.iter_mut().enumerate() {
        st.stroke_index = si;
        if st.points.len() >= 2 {
            let p0 = &st.points[0];
            let p1 = st.points.last().unwrap();
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let reverse = if dx.abs() > dy.abs() * 1.4 {
                dx < -1.5
            } else if dy.abs() > dx.abs() * 1.4 {
                dy < -1.5
            } else {
                // 斜笔（撇/捺）优先自上而下，保留明显左下→右上的提笔（dx > 0 && dy < 0 && |dx| > |dy|）
                dy < -2.0 && dx <= 0.0
            };
            if reverse {
                st.points.reverse();
                for pt in &mut st.points {
                    std::mem::swap(&mut pt.width_left, &mut pt.width_right);
                }
            }
            // 重算单调递增时间戳
            let start_t = cur_t;
            for k in 0..st.points.len() {
                if k > 0 {
                    let prev = &st.points[k - 1];
                    let seg = (st.points[k].x - prev.x).hypot(st.points[k].y - prev.y);
                    let spd = st.points[k].speed_px_s.max(80.0);
                    cur_t += (seg / spd) * 1000.0 + st.points[k].dwell_ms;
                }
                st.points[k].time_ms = cur_t;
            }
            st.duration_ms = (cur_t - start_t).max(20.0);
            cur_t += 20.0;
        }
    }
}

/// 对单笔应用 7 节点光滑残差形变（`dx[7], dy[7], press_mul[7]`）。
#[allow(dead_code)]
fn apply_stroke_knot7_delta(
    base: &PlannedStroke,
    dx: &[f32; 7],
    dy: &[f32; 7],
    pm: &[f32; 7],
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 2 {
        return st;
    }
    let denom = (n - 1) as f32;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = (i as f32 / denom) * 6.0;
        let k0 = (u.floor() as usize).min(5);
        let k1 = k0 + 1;
        let f = (u - k0 as f32).clamp(0.0, 1.0);
        let sf = f * f * (3.0 - 2.0 * f);
        let d_x = dx[k0] * (1.0 - sf) + dx[k1] * sf;
        let d_y = dy[k0] * (1.0 - sf) + dy[k1] * sf;
        let p_m = pm[k0] * (1.0 - sf) + pm[k1] * sf;
        pt.x = (pt.x + d_x).clamp(1.0, work_size - 2.0);
        pt.y = (pt.y + d_y).clamp(1.0, work_size - 2.0);
        pt.pressure = (pt.pressure * p_m).clamp(0.10, 1.0);
        if let Some(ws) = pt.width_scale.as_mut() {
            *ws = (*ws * p_m.sqrt()).clamp(0.22, 2.2);
        } else if (p_m - 1.0).abs() > 1e-4 {
            pt.width_scale = Some(p_m.sqrt().clamp(0.22, 2.2));
        }
    }
    st
}

/// 零分配 7 节点单点局部形变（复用外部 `out` 缓冲区，仅更新第 `k` 节点的局部支撑点）。
fn apply_stroke_knot7_single_into(
    base: &PlannedStroke,
    k: usize,
    dx_k: f32,
    dy_k: f32,
    pm_k: f32,
    work_size: f32,
    out: &mut PlannedStroke,
) {
    out.clone_from(base);
    let n = out.points.len();
    if n < 2 {
        return;
    }
    let denom = (n - 1) as f32;
    let kf = k as f32;
    let i_min = (((kf - 1.0).max(0.0) / 6.0) * denom).floor() as usize;
    let i_max = ((((kf + 1.0).min(6.0) / 6.0) * denom).ceil() as usize).min(n - 1);
    let max_c = work_size - 2.0;
    let has_xy = dx_k != 0.0 || dy_k != 0.0;
    let has_pm = (pm_k - 1.0).abs() > 1e-6;
    for (i, pt) in out
        .points
        .iter_mut()
        .enumerate()
        .take(i_max + 1)
        .skip(i_min)
    {
        let u = (i as f32 / denom) * 6.0;
        let dist = (u - kf).abs();
        if dist < 1.0 {
            let t = 1.0 - dist;
            let w = t * t * (3.0 - 2.0 * t);
            if has_xy {
                pt.x = (pt.x + dx_k * w).clamp(1.0, max_c);
                pt.y = (pt.y + dy_k * w).clamp(1.0, max_c);
            }
            if has_pm {
                let p_m = 1.0 + (pm_k - 1.0) * w;
                pt.pressure = (pt.pressure * p_m).clamp(0.10, 1.0);
                let p_sqrt = p_m.sqrt();
                if let Some(ws) = pt.width_scale.as_mut() {
                    *ws = (*ws * p_sqrt).clamp(0.22, 2.2);
                } else if (p_m - 1.0).abs() > 1e-4 {
                    pt.width_scale = Some(p_sqrt.clamp(0.22, 2.2));
                }
            }
        }
    }
}

/// 零分配 11 节点单点局部形变（复用外部 `out` 缓冲区）。
fn apply_stroke_knot11_single_into(
    base: &PlannedStroke,
    k: usize,
    dx_k: f32,
    dy_k: f32,
    work_size: f32,
    out: &mut PlannedStroke,
) {
    out.clone_from(base);
    let n = out.points.len();
    if n < 2 {
        return;
    }
    let denom = (n - 1) as f32;
    let kf = k as f32;
    let i_min = (((kf - 1.0).max(0.0) / 10.0) * denom).floor() as usize;
    let i_max = ((((kf + 1.0).min(10.0) / 10.0) * denom).ceil() as usize).min(n - 1);
    let max_c = work_size - 2.0;
    for (i, pt) in out
        .points
        .iter_mut()
        .enumerate()
        .take(i_max + 1)
        .skip(i_min)
    {
        let u = (i as f32 / denom) * 10.0;
        let dist = (u - kf).abs();
        if dist < 1.0 {
            let t = 1.0 - dist;
            let w = t * t * (3.0 - 2.0 * t);
            pt.x = (pt.x + dx_k * w).clamp(1.0, max_c);
            pt.y = (pt.y + dy_k * w).clamp(1.0, max_c);
        }
    }
}

/// 11 节点单点局部精细样条形变：仅扰动第 `k` 个节点的局部支撑区 `[k-1, k+1]`，
/// 专用于长折笔（横折竖钩/竖折折钩）与草书大弧线，使挑钩尖端、折角、弧顶可独立贴合。
#[allow(dead_code)]
fn apply_stroke_knot11_single(
    base: &PlannedStroke,
    k: usize,
    dx_k: f32,
    dy_k: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 2 {
        return st;
    }
    let denom = (n - 1) as f32;
    let kf = k as f32;
    let i_min = (((kf - 1.0).max(0.0) / 10.0) * denom).floor() as usize;
    let i_max = ((((kf + 1.0).min(10.0) / 10.0) * denom).ceil() as usize).min(n - 1);
    let max_c = work_size - 2.0;
    for (i, pt) in st.points.iter_mut().enumerate().take(i_max + 1).skip(i_min) {
        let u = (i as f32 / denom) * 10.0;
        let dist = (u - kf).abs();
        if dist < 1.0 {
            let t = 1.0 - dist;
            let w = t * t * (3.0 - 2.0 * t);
            pt.x = (pt.x + dx_k * w).clamp(1.0, max_c);
            pt.y = (pt.y + dy_k * w).clamp(1.0, max_c);
        }
    }
    st
}

/// 单笔绕自身质心微旋转。
fn rotate_stroke_around_centroid(
    base: &PlannedStroke,
    angle_deg: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    if st.points.len() < 2 {
        return st;
    }
    let inv_n = 1.0 / st.points.len() as f32;
    let cx: f32 = st.points.iter().map(|p| p.x).sum::<f32>() * inv_n;
    let cy: f32 = st.points.iter().map(|p| p.y).sum::<f32>() * inv_n;
    let rad = angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    for pt in &mut st.points {
        let rx = pt.x - cx;
        let ry = pt.y - cy;
        pt.x = (cx + rx * c - ry * s).clamp(1.0, work_size - 2.0);
        pt.y = (cy + rx * s + ry * c).clamp(1.0, work_size - 2.0);
    }
    st
}

/// 沿切线方向延伸或收缩笔画起笔或收笔端头（精准拟合蚕头燕尾、悬针垂露）。
fn extend_stroke_end(
    base: &PlannedStroke,
    at_end: bool,
    delta_px: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 2 {
        return st;
    }
    // 检测端头急转弯（如竖钩/横折钩收尾）：若有急弯，只沿最末单段切线微调钩尖，避免把拐角拉直
    let is_sharp_hook = if n >= 3 {
        let (a0, a1, a2) = if at_end {
            (&st.points[n - 3], &st.points[n - 2], &st.points[n - 1])
        } else {
            (&st.points[2], &st.points[1], &st.points[0])
        };
        let v1x = a1.x - a0.x;
        let v1y = a1.y - a0.y;
        let v2x = a2.x - a1.x;
        let v2y = a2.y - a1.y;
        let l1 = v1x.hypot(v1y);
        let l2 = v2x.hypot(v2y);
        l1 > 1.0 && l2 > 1.0 && ((v1x * v2x + v1y * v2y) / (l1 * l2)) < 0.35
    } else {
        false
    };
    let k = if is_sharp_hook { 1 } else { 2.min(n - 1) };
    let (tx, ty) = if at_end {
        (
            st.points[n - 1].x - st.points[n - 1 - k].x,
            st.points[n - 1].y - st.points[n - 1 - k].y,
        )
    } else {
        (
            st.points[0].x - st.points[k].x,
            st.points[0].y - st.points[k].y,
        )
    };
    let len = (tx * tx + ty * ty).sqrt();
    if len < 1e-3 {
        return st;
    }
    let ux = tx / len;
    let uy = ty / len;
    let span = if is_sharp_hook { 0.18f32 } else { 0.35f32 };
    // 平滑衰减作用到靠近端头的局部采样点
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = i as f32 / (n - 1) as f32;
        let w = if at_end {
            ((u - (1.0 - span)) / span).clamp(0.0, 1.0)
        } else {
            ((span - u) / span).clamp(0.0, 1.0)
        };
        if w > 0.0 {
            let sw = w * w * (3.0 - 2.0 * w);
            pt.x = (pt.x + ux * delta_px * sw).clamp(1.0, work_size - 2.0);
            pt.y = (pt.y + uy * delta_px * sw).clamp(1.0, work_size - 2.0);
        }
    }
    st
}

/// 根据拟合后的位置与目标墨度反演真实物理压感、提按高度 z 与运笔速度曲线。
fn refine_stroke_dynamics_from_target(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
) {
    let sample_ink = |x: f32, y: f32| -> f32 {
        let ix = (x.round() as isize).clamp(0, size as isize - 1) as usize;
        let iy = (y.round() as isize).clamp(0, size as isize - 1) as usize;
        target_ink[iy * size + ix]
    };
    for st in strokes.iter_mut() {
        let mut t_ms = 0.0f32;
        let n = st.points.len();
        for i in 0..n {
            let ink_v = sample_ink(st.points[i].x, st.points[i].y);
            let p = st.points[i].pressure.clamp(0.12, 1.0);
            // 墨淡/飞白区域提速、提笔；浓墨重按区域减速、驻笔
            let speed = (420.0 * (1.20 - 0.45 * p - 0.35 * ink_v)).clamp(75.0, 560.0);
            let dwell = if i == 0 || i + 1 == n {
                (28.0 * (0.4 + 0.6 * p) * (0.5 + 0.5 * ink_v)).clamp(5.0, 48.0)
            } else {
                (6.0 * p * ink_v).clamp(1.0, 16.0)
            };
            if i > 0 {
                let seg = ((st.points[i].x - st.points[i - 1].x).powi(2)
                    + (st.points[i].y - st.points[i - 1].y).powi(2))
                .sqrt();
                t_ms += (seg / speed) * 1000.0 + dwell;
            }
            st.points[i].z = (1.0 - p).clamp(0.05, 0.88);
            st.points[i].speed_px_s = speed;
            st.points[i].dwell_ms = dwell;
            st.points[i].time_ms = t_ms;
        }
        st.duration_ms = t_ms.max(20.0);
    }
}

/// 双线性采样连续墨韵图（供法线亚像素测宽使用）。
#[inline]
fn sample_ink_bilinear(ink: &[f32], size: usize, x: f32, y: f32) -> f32 {
    if x < 0.0 || y < 0.0 || x >= (size - 1) as f32 || y >= (size - 1) as f32 {
        return 0.0;
    }
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let r0 = y0 * size;
    let r1 = r0 + size;
    let v00 = ink[r0 + x0];
    let v10 = ink[r0 + x0 + 1];
    let v01 = ink[r1 + x0];
    let v11 = ink[r1 + x0 + 1];
    (v00 * (1.0 - fx) + v10 * fx) * (1.0 - fy) + (v01 * (1.0 - fx) + v11 * fx) * fy
}

/// 1D 3 点中值滤波（剔除笔画交叉口射线穿透产生的单点尖峰）。
fn median3_smooth(vals: &[f32]) -> Vec<f32> {
    let n = vals.len();
    if n < 3 {
        return vals.to_vec();
    }
    let mut out = vals.to_vec();
    for i in 1..n - 1 {
        let mut t = [vals[i - 1], vals[i], vals[i + 1]];
        t.sort_by(|a, b| a.total_cmp(b));
        out[i] = t[1];
    }
    out
}

/// 按书体特征计算基于标准字库先验笔画数的合理上限：
/// - 规整书体（楷/隶/篆/魏碑）严格抑制破损/噪点导致的“多笔碎裂”（最多允许 +1 笔）；
/// - 行书/草书天然存在连笔减笔，允许笔数低于先验，但同样约束上限防止过度碎片化。
fn max_strokes_for_script(script: &str, prior_count: usize) -> usize {
    if prior_count == 0 {
        return 22;
    }
    match script {
        "kaishu" | "lishu" | "zhuanshu" | "weibei" => (prior_count + 1).min(22),
        "caoshu" => (prior_count + 1).clamp(8, 22),
        _ => (prior_count + 2).min(22),
    }
}

/// 反转单根笔画的运笔方向（同步对调左右非对称半宽与起收笔风格）。
fn reverse_stroke_direction(st: &mut PlannedStroke) {
    st.points.reverse();
    for pt in &mut st.points {
        std::mem::swap(&mut pt.width_left, &mut pt.width_right);
        pt.tilt_x = -pt.tilt_x;
        pt.tilt_y = -pt.tilt_y;
    }
    std::mem::swap(&mut st.entry_style, &mut st.exit_style);
}

/// 计算点 `(px, py)` 到折线 `pts` 的最近距离与归一化弧长参数 `t ∈ [0, 1]`。
fn project_point_to_polyline(px: f32, py: f32, pts: &[PlannedStrokePoint]) -> (f32, f32) {
    if pts.is_empty() {
        return (f32::MAX, 0.0);
    }
    if pts.len() == 1 {
        return ((px - pts[0].x).hypot(py - pts[0].y), 0.0);
    }
    let mut cum = Vec::with_capacity(pts.len());
    cum.push(0.0f32);
    for w in pts.windows(2) {
        let seg = (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
        cum.push(cum.last().copied().unwrap_or(0.0) + seg);
    }
    let total_len = cum.last().copied().unwrap_or(0.0).max(1e-4);
    let mut best_d2 = f32::MAX;
    let mut best_s = 0.0f32;
    for i in 0..pts.len() - 1 {
        let ax = pts[i].x;
        let ay = pts[i].y;
        let vx = pts[i + 1].x - ax;
        let vy = pts[i + 1].y - ay;
        let l2 = vx * vx + vy * vy;
        let u = if l2 > 1e-6 {
            (((px - ax) * vx + (py - ay) * vy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = ax + vx * u;
        let cy = ay + vy * u;
        let d2 = (px - cx) * (px - cx) + (py - cy) * (py - cy);
        if d2 < best_d2 {
            best_d2 = d2;
            best_s = cum[i] + u * l2.sqrt();
        }
    }
    (best_d2.sqrt(), (best_s / total_len).clamp(0.0, 1.0))
}

/// 合并两段归属同一先验笔画的前后断笔，并在缺口处平滑插值过渡点。
fn merge_two_broken_segments(
    first: &PlannedStroke,
    second: &PlannedStroke,
    prior: &PlannedStroke,
) -> PlannedStroke {
    let mut a = first.clone();
    let mut b = second.clone();
    // 统一将两段方向对齐到先验起止方向
    if prior.points.len() >= 2 {
        let p0 = &prior.points[0];
        let p1 = prior.points.last().unwrap();
        let pdx = p1.x - p0.x;
        let pdy = p1.y - p0.y;
        let plen = pdx.hypot(pdy).max(1e-4);
        for st in [&mut a, &mut b] {
            if st.points.len() >= 2 {
                let s0 = &st.points[0];
                let s1 = st.points.last().unwrap();
                let sdx = s1.x - s0.x;
                let sdy = s1.y - s0.y;
                let slen = sdx.hypot(sdy).max(1e-4);
                let cos_d = (sdx * pdx + sdy * pdy) / (slen * plen);
                if cos_d < -0.25 {
                    reverse_stroke_direction(st);
                }
            }
        }
    }
    let a_end = a.points.last().cloned();
    let b_start = b.points.first().cloned();
    let mut merged_pts = a.points.clone();
    if let (Some(ae), Some(bs)) = (a_end, b_start) {
        let gap = (bs.x - ae.x).hypot(bs.y - ae.y);
        if gap > 2.0 {
            let n_bridge = ((gap / 4.5).round() as usize).clamp(1, 4);
            for k in 1..=n_bridge {
                let t = k as f32 / (n_bridge + 1) as f32;
                let mut bp = ae.clone();
                bp.x = ae.x + (bs.x - ae.x) * t;
                bp.y = ae.y + (bs.y - ae.y) * t;
                bp.pressure = (0.5 * (ae.pressure + bs.pressure) * 0.88).clamp(0.18, 0.95);
                bp.width_scale = match (ae.width_scale, bs.width_scale) {
                    (Some(wa), Some(wb)) => Some(wa + (wb - wa) * t),
                    (Some(w), None) | (None, Some(w)) => Some(w),
                    (None, None) => None,
                };
                bp.width_left = None;
                bp.width_right = None;
                merged_pts.push(bp);
            }
        }
    }
    merged_pts.extend(b.points);
    let mut out = a;
    out.brush_size_px = 0.5 * (out.brush_size_px + b.brush_size_px);
    out.exit_style = b.exit_style;
    out.points = merged_pts;
    out
}

/// 先验引导断笔桥接：检测因碑刻风化/残缺被劈成多段、但共轨归属同一规范先验笔画的前后断段，
/// 在不重叠且缺口合理时合并为连续单笔，避免断笔浪费名额或导致笔画数虚高。
fn bridge_broken_strokes_by_prior(
    strokes: &mut Vec<PlannedStroke>,
    prior_strokes: &[PlannedStroke],
    script: &str,
    work_size: f32,
) -> usize {
    if script == "caoshu" || prior_strokes.is_empty() || strokes.len() < 2 {
        return 0;
    }
    let dist_thresh = (work_size * 0.085).max(5.5);
    let max_gap = (work_size * 0.26).max(16.0);
    let mut merged_count = 0usize;

    loop {
        // 为当前每笔寻找强共轨先验归属: (prior_idx, t_min, t_max)
        let mut assigned: Vec<Option<(usize, f32, f32)>> = vec![None; strokes.len()];
        for (si, st) in strokes.iter().enumerate() {
            let n = st.points.len();
            if n < 2 {
                continue;
            }
            let sa = &st.points[0];
            let sm = &st.points[n / 2];
            let sb = &st.points[n - 1];
            let sdx = sb.x - sa.x;
            let sdy = sb.y - sa.y;
            let slen = sdx.hypot(sdy);
            if slen < 2.5 {
                continue;
            }
            let mut best: Option<(usize, f32, f32, f32)> = None;
            for (pi, pst) in prior_strokes.iter().enumerate() {
                if pst.points.len() < 2 {
                    continue;
                }
                let pa = &pst.points[0];
                let pb = pst.points.last().unwrap();
                let pdx = pb.x - pa.x;
                let pdy = pb.y - pa.y;
                let plen = pdx.hypot(pdy);
                if plen < 4.0 {
                    continue;
                }
                let cos_abs = ((sdx * pdx + sdy * pdy) / (slen * plen)).abs();
                if cos_abs < 0.78 {
                    continue;
                }
                let (da, ta) = project_point_to_polyline(sa.x, sa.y, &pst.points);
                let (dm, _tm) = project_point_to_polyline(sm.x, sm.y, &pst.points);
                let (db, tb) = project_point_to_polyline(sb.x, sb.y, &pst.points);
                let mean_d = (da + dm + db) / 3.0;
                if mean_d <= dist_thresh && best.is_none_or(|(_, bd, _, _)| mean_d < bd) {
                    best = Some((pi, mean_d, ta.min(tb), ta.max(tb)));
                }
            }
            if let Some((pi, _, t0, t1)) = best {
                assigned[si] = Some((pi, t0, t1));
            }
        }

        // 查找同一 prior_idx 上最适合桥接的一对前后断段
        let mut best_pair: Option<(usize, usize, usize, f32)> = None; // (first_si, second_si, pi, gap)
        for i in 0..strokes.len() {
            let Some((pi, a0, a1)) = assigned[i] else {
                continue;
            };
            for (j, slot_j) in assigned.iter().enumerate().skip(i + 1) {
                let Some((pj, b0, b1)) = *slot_j else {
                    continue;
                };
                if pi != pj {
                    continue;
                }
                let (first, second, f_end_t, s_start_t) = if a0 <= b0 {
                    (i, j, a1, b0)
                } else {
                    (j, i, b1, a0)
                };
                // 前后区间基本不重叠（排除两条平行相邻笔画误并）
                if s_start_t < f_end_t - 0.12 {
                    continue;
                }
                // 计算真实端点最小间距
                let p_f0 = &strokes[first].points[0];
                let p_f1 = strokes[first].points.last().unwrap();
                let p_s0 = &strokes[second].points[0];
                let p_s1 = strokes[second].points.last().unwrap();
                let gap = (p_f1.x - p_s0.x)
                    .hypot(p_f1.y - p_s0.y)
                    .min((p_f1.x - p_s1.x).hypot(p_f1.y - p_s1.y))
                    .min((p_f0.x - p_s0.x).hypot(p_f0.y - p_s0.y))
                    .min((p_f0.x - p_s1.x).hypot(p_f0.y - p_s1.y));
                if gap <= max_gap && best_pair.is_none_or(|(_, _, _, bg)| gap < bg) {
                    best_pair = Some((first, second, pi, gap));
                }
            }
        }

        if let Some((first, second, pi, _)) = best_pair {
            let merged =
                merge_two_broken_segments(&strokes[first], &strokes[second], &prior_strokes[pi]);
            let keep = first.min(second);
            let drop = first.max(second);
            strokes[keep] = merged;
            strokes.remove(drop);
            merged_count += 1;
        } else {
            break;
        }
    }
    merged_count
}

/// 利用标准骨架先验笔顺 + 汉字自然书写习惯（先上后下、先左后右；横左→右、竖上→下、撇捺下行）
/// 校准拟合笔画的书写方向与先后笔顺，并重排 `stroke_index` 与连续单调 `time_ms`。
fn canonicalize_stroke_order_and_direction(
    strokes: &mut [PlannedStroke],
    prior_strokes: &[PlannedStroke],
    script: &str,
    work_size: f32,
) {
    if strokes.is_empty() {
        return;
    }
    let is_caoshu = script == "caoshu";
    let match_thresh = (work_size * 0.24).max(14.0);
    let prior_n = prior_strokes.len();

    type Pt2 = (f32, f32);
    let stroke_endpoints_mid = |st: &PlannedStroke| -> Option<(Pt2, Pt2, Pt2)> {
        let n = st.points.len();
        if n < 2 {
            return None;
        }
        let a = (st.points[0].x, st.points[0].y);
        let b = (st.points[n - 1].x, st.points[n - 1].y);
        let m = (st.points[n / 2].x, st.points[n / 2].y);
        Some((a, m, b))
    };

    let mut any_flipped = false;
    let mut sort_keys: Vec<(usize, f32, f32)> = Vec::with_capacity(strokes.len());
    for (idx, st) in strokes.iter_mut().enumerate() {
        let Some((sa, sm, sb)) = stroke_endpoints_mid(st) else {
            sort_keys.push((idx, prior_n as f32 + idx as f32, 0.0));
            continue;
        };

        let mut best_match: Option<(usize, f32, bool)> = None;
        if !prior_strokes.is_empty() && !is_caoshu {
            for (pi, pst) in prior_strokes.iter().enumerate() {
                let Some((pa, pm, pb)) = stroke_endpoints_mid(pst) else {
                    continue;
                };
                let d_mid = (sm.0 - pm.0).hypot(sm.1 - pm.1);
                let d_fwd =
                    (sa.0 - pa.0).hypot(sa.1 - pa.1) + (sb.0 - pb.0).hypot(sb.1 - pb.1) + d_mid;
                let d_rev =
                    (sa.0 - pb.0).hypot(sa.1 - pb.1) + (sb.0 - pa.0).hypot(sb.1 - pa.1) + d_mid;
                let (d_best, rev) = if d_fwd <= d_rev {
                    (d_fwd / 3.0, false)
                } else {
                    (d_rev / 3.0, true)
                };
                if best_match.is_none_or(|(_, bd, _)| d_best < bd) {
                    best_match = Some((pi, d_best, rev));
                }
            }
        }

        // 运笔方向校正：非草书强匹配先验时对齐先验方向；未匹配笔画按自然书写习惯（横左→右、竖上→下、撇捺下行，保留左下→右上提笔）
        let mut matched_prior: Option<usize> = None;
        if let Some((pi, dist, rev)) = best_match {
            if dist < match_thresh {
                matched_prior = Some(pi);
                if rev {
                    let sdx = sb.0 - sa.0;
                    let sdy = sb.1 - sa.1;
                    let slen = sdx.hypot(sdy);
                    if let Some((pa, _, pb)) = stroke_endpoints_mid(&prior_strokes[pi]) {
                        let pdx = pb.0 - pa.0;
                        let pdy = pb.1 - pa.1;
                        let plen = pdx.hypot(pdy);
                        if slen > 4.0 && plen > 4.0 {
                            let cos_dir = (sdx * pdx + sdy * pdy) / (slen * plen);
                            if cos_dir < -0.55 {
                                reverse_stroke_direction(st);
                                any_flipped = true;
                            }
                        }
                    }
                }
            }
        }
        if matched_prior.is_none() && !is_caoshu {
            let dx = sb.0 - sa.0;
            let dy = sb.1 - sa.1;
            let need_reverse = if dx.abs() > dy.abs() * 1.4 {
                dx < -2.0
            } else if dy.abs() > dx.abs() * 1.4 {
                dy < -2.0
            } else {
                let is_ti = dx > 2.0 && dy < -1.5 && dx > dy.abs() * 0.85;
                !is_ti && dy < -2.0
            };
            if need_reverse {
                reverse_stroke_direction(st);
                any_flipped = true;
            }
        }

        // 全局笔顺排序键（先验笔顺为主；无强匹配或草书中轴时按先上后下、先左后右书写习惯）
        let (sa2, sm2, _) = stroke_endpoints_mid(st).unwrap_or((sa, sm, sb));
        let spatial_norm =
            ((sa2.1 * 1.20 + sa2.0 * 0.80) / (work_size * 2.0).max(1.0)).clamp(0.0, 1.0);
        let (k1, k2) = if let Some(pi) = matched_prior {
            let proj = if let Some((pa, _, pb)) = stroke_endpoints_mid(&prior_strokes[pi]) {
                let pdx = pb.0 - pa.0;
                let pdy = pb.1 - pa.1;
                let plen = pdx.hypot(pdy).max(1.0);
                ((sm2.0 - pa.0) * pdx + (sm2.1 - pa.1) * pdy) / plen
            } else {
                sa2.1 * 1.2 + sa2.0 * 0.8
            };
            (pi as f32, proj)
        } else {
            let k_spatial = if prior_n > 0 && !is_caoshu {
                spatial_norm * (prior_n as f32)
            } else {
                sa2.1 * 1.20 + sa2.0 * 0.80
            };
            (k_spatial, sa2.0)
        };
        sort_keys.push((idx, k1, k2));
    }

    sort_keys.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.2.total_cmp(&b.2)));
    let order_changed = sort_keys
        .iter()
        .enumerate()
        .any(|(new_i, &(old_i, _, _))| new_i != old_i);
    if order_changed {
        let ordered: Vec<PlannedStroke> = sort_keys
            .into_iter()
            .map(|(old_idx, _, _)| strokes[old_idx].clone())
            .collect();
        strokes.clone_from_slice(&ordered);
    }

    for (si, st) in strokes.iter_mut().enumerate() {
        st.stroke_index = si;
    }
    if order_changed || any_flipped {
        // 仅平移每笔起始时间偏移，保持笔内原有步间 dt 速度曲线不变（避免扰动物理枯润/飞白）
        let mut cur_t = 0.0f32;
        for st in strokes.iter_mut() {
            if st.points.is_empty() {
                continue;
            }
            let dts: Vec<f32> = (1..st.points.len())
                .map(|j| {
                    let raw = (st.points[j].time_ms - st.points[j - 1].time_ms).abs();
                    if raw > 0.5 && raw < 250.0 {
                        raw
                    } else {
                        let seg = (st.points[j].x - st.points[j - 1].x)
                            .hypot(st.points[j].y - st.points[j - 1].y);
                        (seg * 3.2).clamp(6.0, 28.0)
                    }
                })
                .collect();
            st.points[0].time_ms = cur_t;
            for (j, dt) in dts.into_iter().enumerate() {
                cur_t += dt;
                st.points[j + 1].time_ms = cur_t;
            }
            cur_t += 36.0;
        }
    }
}

/// 9 射线自适应起收笔端帽扇（-72°..+72°）：
/// - 若端头落在墨外（过冲），沿切线回缩至真迹过零点边界，消除粗笔尖角过冲；
/// - 若前方仍有墨迹延伸（欠冲），沿中轴切线前探至边界，补齐针锋/出锋/燕尾；
/// - 用外侧射线与中心射线之比（扇面钝度）精细判定 cangfeng/huifeng（圆钝/方切）与 lufeng/chufeng（尖锋）。
fn snap_stroke_tips_9ray(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
    mean_ink: f32,
    script: &str,
) {
    if size < 16 || target_ink.len() < size * size {
        return;
    }
    const ANGLES_DEG: [f32; 9] = [-72.0, -54.0, -36.0, -18.0, 0.0, 18.0, 36.0, 54.0, 72.0];
    let edge_thresh = (mean_ink * 0.40).clamp(0.10, 0.34);
    let max_coord = (size as f32) - 2.0;

    let cast_ray = |ox: f32, oy: f32, dx: f32, dy: f32, max_d: f32| -> f32 {
        let c0 = sample_ink_bilinear(target_ink, size, ox, oy);
        if c0 < edge_thresh {
            return 0.0;
        }
        let step = 0.25f32;
        let mut prev_v = c0;
        let mut d = step;
        while d <= max_d {
            let v = sample_ink_bilinear(target_ink, size, ox + dx * d, oy + dy * d);
            if v < edge_thresh {
                let frac = ((prev_v - edge_thresh) / (prev_v - v).max(1e-4)).clamp(0.0, 1.0);
                return (d - step + frac * step).max(0.0);
            }
            prev_v = v;
            d += step;
        }
        max_d
    };

    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n < 2 {
            continue;
        }
        let max_probe = (st.brush_size_px * 0.85).clamp(2.5, 11.0);
        for is_start in [true, false] {
            let (i0, i1) = if is_start { (0, 1) } else { (n - 1, n - 2) };
            let ox = st.points[i0].x;
            let oy = st.points[i0].y;
            let tx_raw = ox - st.points[i1].x;
            let ty_raw = oy - st.points[i1].y;
            let tlen = (tx_raw * tx_raw + ty_raw * ty_raw).sqrt();
            if tlen < 0.75 {
                continue;
            }
            let (tx, ty) = (tx_raw / tlen, ty_raw / tlen);
            let is_hook_tip = !is_start && n >= 3 && tlen < 16.0 && {
                let p_prev = &st.points[n - 3];
                let p_mid = &st.points[n - 2];
                let v1x = p_mid.x - p_prev.x;
                let v1y = p_mid.y - p_prev.y;
                let l1 = v1x.hypot(v1y);
                l1 > 1.5 && ((v1x * tx_raw + v1y * ty_raw) / (l1 * tlen)) < 0.35
            };
            let cur_ink = sample_ink_bilinear(target_ink, size, ox, oy);
            let retract_thresh = if is_hook_tip {
                edge_thresh * 0.42
            } else {
                edge_thresh * 0.85
            };
            if cur_ink < retract_thresh {
                // 过冲：沿反切线向内回缩到墨内（细锋钩尖保守回缩，避免吃掉挑钩）
                let max_ret = (tlen * if is_hook_tip { 0.30 } else { 0.65 }).min(max_probe);
                let mut d = 0.35f32;
                while d <= max_ret {
                    let nx = ox - tx * d;
                    let ny = oy - ty * d;
                    if sample_ink_bilinear(target_ink, size, nx, ny) >= edge_thresh {
                        st.points[i0].x = nx.clamp(1.0, max_coord);
                        st.points[i0].y = ny.clamp(1.0, max_coord);
                        break;
                    }
                    d += 0.35;
                }
                continue;
            }

            let mut rays = [0.0f32; 9];
            for (k, &deg) in ANGLES_DEG.iter().enumerate() {
                let rad = deg.to_radians();
                let (sn, cs) = rad.sin_cos();
                let rx = tx * cs - ty * sn;
                let ry = tx * sn + ty * cs;
                rays[k] = cast_ray(ox, oy, rx, ry, max_probe);
            }
            let center_r = rays[4];
            let outer_avg = (rays[0] + rays[1] + rays[7] + rays[8]) * 0.25;
            let bluntness = if center_r > 0.25 {
                outer_avg / center_r
            } else {
                1.0
            };
            if script == "zhuanshu" {
                // 小篆藏锋圆起、玉筋圆收：禁止尖锋前推与出锋削尖
                if is_start {
                    st.entry_style = "cangfeng".into();
                } else {
                    st.exit_style = "zhuan_round".into();
                }
                continue;
            }
            // 若端头沿切线仍有明显尖锋延伸（且未撞进大块圆墨），轻推端头至过零点
            if center_r > 0.5 && center_r < max_probe * 0.88 && bluntness < 0.72 {
                let push = (center_r * 0.55).min(4.5);
                st.points[i0].x = (ox + tx * push).clamp(1.0, max_coord);
                st.points[i0].y = (oy + ty * push).clamp(1.0, max_coord);
            }
            let taper_cap = (bluntness / 0.62).clamp(0.42, 1.0);
            if is_start {
                if bluntness >= 0.62 {
                    st.entry_style = "cangfeng".into();
                } else {
                    st.entry_style = "lufeng".into();
                    let ws0 = st.points[i0].width_scale.unwrap_or(1.0);
                    st.points[i0].width_scale = Some(ws0.min(taper_cap));
                }
            } else if bluntness >= 0.60 {
                st.exit_style = "huifeng".into();
            } else {
                st.exit_style = "chufeng".into();
                let ws0 = st.points[i0].width_scale.unwrap_or(1.0);
                st.points[i0].width_scale = Some(ws0.min(taper_cap));
            }
        }
    }
}

/// 借鉴墨骨（Mogu）抗波浪单峰弓形先验：在真实折角（>= 42°）处拆分几何子臂，
/// 将非折角主干的 S 型高频波浪平滑拉向零拐点单峰弓形 d(t) = 4at(1-t)，
/// 完整保留扛肩倾角与单向覆仰弧度，按书体分层加权。
fn smooth_stroke_axial_tautness(strokes: &mut [PlannedStroke], script: &str, work_size: f32) {
    let alpha = match script {
        "kaishu" | "weibei" | "lishu" => 0.58f32,
        "zhuanshu" => 0.48f32,
        "xingshu" => 0.22f32,
        _ => return,
    };
    let max_c = (work_size - 2.0).max(2.0);
    // 真实结构折角（横折/竖钩/撇点）需满足单步锐折 > 60°（cos < 0.50）或两步持续转向 > 45°（cos < 0.707），避免将 S 型微锯齿误判为折角
    const SHARP_CORNER_COS: f32 = 0.50;
    const SUSTAINED_CORNER_COS: f32 = std::f32::consts::FRAC_1_SQRT_2;

    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n < 5 {
            continue;
        }
        let mut splits: Vec<usize> = Vec::with_capacity(6);
        splits.push(0);
        for i in 1..(n - 1) {
            let v0x = st.points[i].x - st.points[i - 1].x;
            let v0y = st.points[i].y - st.points[i - 1].y;
            let v1x = st.points[i + 1].x - st.points[i].x;
            let v1y = st.points[i + 1].y - st.points[i].y;
            let l0 = v0x.hypot(v0y);
            let l1 = v1x.hypot(v1y);
            if l0 > 1.2 && l1 > 1.2 {
                let cos1 = (v0x * v1x + v0y * v1y) / (l0 * l1);
                let is_sustained = if i >= 2 && i + 2 < n {
                    let b0x = st.points[i].x - st.points[i - 2].x;
                    let b0y = st.points[i].y - st.points[i - 2].y;
                    let b1x = st.points[i + 2].x - st.points[i].x;
                    let b1y = st.points[i + 2].y - st.points[i].y;
                    let bl0 = b0x.hypot(b0y);
                    let bl1 = b1x.hypot(b1y);
                    bl0 > 2.0
                        && bl1 > 2.0
                        && (b0x * b1x + b0y * b1y) / (bl0 * bl1) < SUSTAINED_CORNER_COS
                } else {
                    cos1 < SUSTAINED_CORNER_COS
                };
                // 末段 25% 放宽切角识别阈值，保护短促锐收锋（如王铎顿笔出锋）不被圆弧拉弯
                let near_exit = i * 4 >= n * 3;
                let corner_thr = if near_exit { 0.65 } else { SHARP_CORNER_COS };
                if cos1 < corner_thr || (cos1 < SUSTAINED_CORNER_COS && is_sustained) {
                    splits.push(i);
                }
            }
        }
        splits.push(n - 1);

        for win in splits.windows(2) {
            let (s, e) = (win[0], win[1]);
            if e < s + 3 {
                continue;
            }
            let p_s = (st.points[s].x, st.points[s].y);
            let p_e = (st.points[e].x, st.points[e].y);
            let cx = p_e.0 - p_s.0;
            let cy = p_e.1 - p_s.1;
            let chord = cx.hypot(cy);
            // 末段短促收锋（< 16% 格宽）直接保持原始锐利轨迹，不向内拉直或卷弯
            if chord < 8.0 || (e == n - 1 && chord < work_size * 0.16) {
                continue;
            }
            let mut arc = 0.0f32;
            for k in s..e {
                arc += (st.points[k + 1].x - st.points[k].x)
                    .hypot(st.points[k + 1].y - st.points[k].y);
            }
            if arc / chord > 1.26 {
                continue;
            }
            let (ux, uy) = (cx / chord, cy / chord);
            let (nx, ny) = (-uy, ux);

            let mut num = 0.0f32;
            let mut den = 0.0f32;
            let mut min_d = 0.0f32;
            let mut max_d = 0.0f32;
            let mut proj_buf: Vec<(usize, f32, f32)> = Vec::with_capacity(e - s - 1);
            for (k, pt) in st.points.iter().enumerate().take(e).skip(s + 1) {
                let dx = pt.x - p_s.0;
                let dy = pt.y - p_s.1;
                let u = ((dx * ux + dy * uy) / chord).clamp(0.0, 1.0);
                let d = dx * nx + dy * ny;
                let b = 4.0 * u * (1.0 - u);
                num += d * b;
                den += b * b;
                min_d = min_d.min(d);
                max_d = max_d.max(d);
                proj_buf.push((k, b, d));
            }
            if den < 1e-4 {
                continue;
            }
            let a = (num / den).clamp(-chord * 0.18, chord * 0.18);
            let has_s_wave = min_d < -0.40 && max_d > 0.40;
            let rms = (proj_buf
                .iter()
                .map(|&(_, b, d)| {
                    let r = d - a * b;
                    r * r
                })
                .sum::<f32>()
                / proj_buf.len().max(1) as f32)
                .sqrt();
            if !has_s_wave && rms < 0.35 {
                continue;
            }
            for (k, b, d) in proj_buf {
                let target_d = a * b;
                let delta_d = (target_d - d) * alpha;
                st.points[k].x = (st.points[k].x + nx * delta_d).clamp(1.0, max_c);
                st.points[k].y = (st.points[k].y + ny * delta_d).clamp(1.0, max_c);
            }
        }
    }
}

/// 借鉴墨骨（Mogu）T/L 交点封口吸附：若标准先验中某笔端点与邻笔相接（距离 <= 3.8px），
/// 而拟合后端点沿切线短缺 1.2–5.5px 且目标墨迹在缝隙处连续有墨，则平滑吸附封口消除框体微断缝。
fn seal_prior_junction_gaps(
    strokes: &mut [PlannedStroke],
    prior_strokes: &[PlannedStroke],
    target_ink: &[f32],
    size: usize,
    mean_ink: f32,
) {
    let n_st = strokes.len();
    if n_st < 2 || prior_strokes.len() != n_st || size < 16 || target_ink.len() < size * size {
        return;
    }
    let bridge_thresh = (mean_ink * 0.34).clamp(0.09, 0.26);
    let max_c = (size as f32) - 2.0;

    let closest_pt_on_polyline =
        |px: f32, py: f32, pts: &[PlannedStrokePoint]| -> (f32, f32, f32) {
            let mut best_d2 = f32::MAX;
            let mut best_q = (px, py);
            for w in pts.windows(2) {
                let vx = w[1].x - w[0].x;
                let vy = w[1].y - w[0].y;
                let len2 = vx * vx + vy * vy;
                let t = if len2 > 1e-5 {
                    (((px - w[0].x) * vx + (py - w[0].y) * vy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let qx = w[0].x + vx * t;
                let qy = w[0].y + vy * t;
                let d2 = (px - qx) * (px - qx) + (py - qy) * (py - qy);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_q = (qx, qy);
                }
            }
            (best_d2.sqrt(), best_q.0, best_q.1)
        };

    for i in 0..n_st {
        if strokes[i].points.len() < 3 || prior_strokes[i].points.len() < 2 {
            continue;
        }
        for is_start in [true, false] {
            let p_prior = if is_start {
                &prior_strokes[i].points[0]
            } else {
                prior_strokes[i].points.last().unwrap()
            };
            let mut touch_j: Option<usize> = None;
            let mut best_prior_d = 3.8f32;
            for (j, pj) in prior_strokes.iter().enumerate() {
                if j == i || pj.points.len() < 2 {
                    continue;
                }
                let (d, _, _) = closest_pt_on_polyline(p_prior.x, p_prior.y, &pj.points);
                if d < best_prior_d {
                    best_prior_d = d;
                    touch_j = Some(j);
                }
            }
            let Some(j) = touch_j else {
                continue;
            };
            if strokes[j].points.len() < 2 {
                continue;
            }
            let ni = strokes[i].points.len();
            let (i0, i1) = if is_start { (0, 1) } else { (ni - 1, ni - 2) };
            let p0 = (strokes[i].points[i0].x, strokes[i].points[i0].y);
            let p1 = (strokes[i].points[i1].x, strokes[i].points[i1].y);
            let (gap, qx, qy) = closest_pt_on_polyline(p0.0, p0.1, &strokes[j].points);
            if !(1.2..=5.5).contains(&gap) {
                continue;
            }
            let tx = p0.0 - p1.0;
            let ty = p0.1 - p1.1;
            let tlen = tx.hypot(ty);
            if tlen < 0.75 {
                continue;
            }
            let gx = qx - p0.0;
            let gy = qy - p0.1;
            let align = (tx * gx + ty * gy) / (tlen * gap);
            if align < 0.28 {
                continue;
            }
            let ink1 = sample_ink_bilinear(target_ink, size, p0.0 + gx * 0.35, p0.1 + gy * 0.35);
            let ink2 = sample_ink_bilinear(target_ink, size, p0.0 + gx * 0.70, p0.1 + gy * 0.70);
            if ink1 < bridge_thresh || ink2 < bridge_thresh {
                continue;
            }
            let sx = gx * 0.85;
            let sy = gy * 0.85;
            strokes[i].points[i0].x = (p0.0 + sx).clamp(1.0, max_c);
            strokes[i].points[i0].y = (p0.1 + sy).clamp(1.0, max_c);
            strokes[i].points[i1].x = (p1.0 + sx * 0.30).clamp(1.0, max_c);
            strokes[i].points[i1].y = (p1.1 + sy * 0.30).clamp(1.0, max_c);
        }
    }
}

/// 借鉴墨骨（Mogu）字内跨笔墨宽协同：抑制交叉口膨胀导致的单笔异常黑柱（> 2.15× 字内中位笔宽）。
fn harmonize_intra_char_widths(strokes: &mut [PlannedStroke]) {
    if strokes.len() < 4 {
        return;
    }
    let mut stroke_meds: Vec<f32> = Vec::with_capacity(strokes.len());
    for st in strokes.iter() {
        let mut ws_vals: Vec<f32> = st
            .points
            .iter()
            .filter_map(|pt| match (pt.width_left, pt.width_right) {
                (Some(wl), Some(wr)) => Some(wl + wr),
                _ => None,
            })
            .collect();
        if ws_vals.is_empty() {
            stroke_meds.push(st.brush_size_px);
        } else {
            ws_vals.sort_by(|a, b| a.total_cmp(b));
            stroke_meds.push(ws_vals[ws_vals.len() / 2]);
        }
    }
    let mut sorted = stroke_meds.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let char_med = sorted[sorted.len() / 2].max(2.0);
    // 双向收敛（借鉴 Mogu v22）：抑制 >1.75× 的异常黑柱至 1.52×，同时托举非点画 <0.48× 的脆断细笔至 0.58×
    let max_allowed = char_med * 1.75;
    let target_cap = char_med * 1.52;
    let min_allowed = char_med * 0.48;
    let target_floor = char_med * 0.58;
    for (st, &sw) in strokes.iter_mut().zip(stroke_meds.iter()) {
        let scale = if sw > max_allowed {
            Some((target_cap / sw).clamp(0.55, 0.96))
        } else if sw < min_allowed && sw > 0.5 && st.kind != StrokeKind::Dian {
            Some((target_floor / sw).clamp(1.04, 1.45))
        } else {
            None
        };
        if let Some(sc) = scale {
            for pt in &mut st.points {
                if let Some(wl) = pt.width_left.as_mut() {
                    *wl = ((*wl * sc) * 10.0).round() / 10.0;
                }
                if let Some(wr) = pt.width_right.as_mut() {
                    *wr = ((*wr * sc) * 10.0).round() / 10.0;
                }
            }
        }
    }
}

/// 同字多横扛肩倾角协同（借鉴 Mogu v22）：
/// 仅针对规整书体（楷/瘦金/隶）中的真实横画，将偏离同字中位扛肩角超过 7.5° 的横画绕中点柔和拉齐 72%，
/// 行草保留自然笔势不做强制对齐。
fn harmonize_intra_char_heng_tilts(strokes: &mut [PlannedStroke], script: &str) {
    let (min_deg, max_deg) = match script {
        "kaishu" | "shoujin" => (-2.0f32, 11.0f32),
        "lishu" => (-4.0f32, 4.0f32),
        _ => return,
    };
    let mut heng_angles: Vec<(usize, f32)> = Vec::new();
    for (idx, st) in strokes.iter().enumerate() {
        if st.kind != StrokeKind::Heng || st.points.len() < 2 {
            continue;
        }
        let p0 = &st.points[0];
        let p1 = &st.points[st.points.len() - 1];
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        if dx > 6.0 {
            let deg = (-dy).atan2(dx).to_degrees();
            heng_angles.push((idx, deg));
        }
    }
    if heng_angles.len() < 2 {
        return;
    }
    let mut sorted: Vec<f32> = heng_angles.iter().map(|&(_, a)| a).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let med_deg = sorted[sorted.len() / 2].clamp(min_deg, max_deg);
    for (idx, deg) in heng_angles {
        let diff = deg - med_deg;
        if diff.abs() <= 7.5 {
            continue;
        }
        // 屏幕坐标 Y 向下，正扛肩（右高左低）对应逆时针旋转（负角度）
        let delta_rad = (diff * 0.72).to_radians();
        let (sin_a, cos_a) = delta_rad.sin_cos();
        let pts = &mut strokes[idx].points;
        let mx = 0.5 * (pts[0].x + pts[pts.len() - 1].x);
        let my = 0.5 * (pts[0].y + pts[pts.len() - 1].y);
        for pt in pts.iter_mut() {
            let rx = pt.x - mx;
            let ry = pt.y - my;
            pt.x = mx + rx * cos_a - ry * sin_a;
            pt.y = my + rx * sin_a + ry * cos_a;
        }
    }
}

/// 跨留白墨迹测地最短路修复：对跨过空白纸面的线段在局部包围盒内运行墨量加权 Dijkstra，
/// 将偶然的“跨白飞线”拉回真实墨迹脊线上（懒加载局部建图，开销极小）。
fn repair_white_gap_bridges(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
    mean_ink: f32,
) {
    if size < 16 || target_ink.len() < size * size {
        return;
    }
    let gap_thresh = (mean_ink * 0.22).clamp(0.06, 0.16);
    let max_coord = (size as f32) - 2.0;

    for st in strokes.iter_mut() {
        if st.points.len() < 2 {
            continue;
        }
        let mut changed = false;
        let mut new_pts = Vec::with_capacity(st.points.len() + 2);
        new_pts.push(st.points[0].clone());
        for w in st.points.windows(2) {
            let a = &w[0];
            let b = &w[1];
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let seg_len = (dx * dx + dy * dy).sqrt();
            if seg_len >= 5.0 {
                let samples = (seg_len / 1.5).ceil().clamp(3.0, 24.0) as usize;
                let mut blank_hits = 0usize;
                for s in 1..samples {
                    let t = s as f32 / samples as f32;
                    let v = sample_ink_bilinear(target_ink, size, a.x + dx * t, a.y + dy * t);
                    if v < gap_thresh {
                        blank_hits += 1;
                    }
                }
                if blank_hits * 3 >= samples {
                    if let Some(mid) = local_geodesic_midpoint(
                        target_ink,
                        size,
                        (a.x, a.y),
                        (b.x, b.y),
                        gap_thresh,
                    ) {
                        let mut mpt = a.clone();
                        mpt.x = mid.0.clamp(1.0, max_coord);
                        mpt.y = mid.1.clamp(1.0, max_coord);
                        mpt.pressure = 0.5 * (a.pressure + b.pressure);
                        mpt.time_ms = 0.5 * (a.time_ms + b.time_ms);
                        new_pts.push(mpt);
                        changed = true;
                    }
                }
            }
            new_pts.push(b.clone());
        }
        if changed && new_pts.len() <= 24 {
            st.points = new_pts;
        }
    }
}

/// 在起止点局部裁剪框内运行墨量加权 Dijkstra，返回连接两端的墨脊中点（若优于直线穿白）。
fn local_geodesic_midpoint(
    target_ink: &[f32],
    size: usize,
    a: (f32, f32),
    b: (f32, f32),
    gap_thresh: f32,
) -> Option<(f32, f32)> {
    use std::cmp::Ordering;
    use std::collections::BinaryHeap;

    #[derive(Copy, Clone)]
    struct Node {
        cost: f32,
        idx: usize,
    }
    impl Eq for Node {}
    impl PartialEq for Node {
        fn eq(&self, other: &Self) -> bool {
            self.cost.to_bits() == other.cost.to_bits()
        }
    }
    impl Ord for Node {
        fn cmp(&self, other: &Self) -> Ordering {
            other
                .cost
                .partial_cmp(&self.cost)
                .unwrap_or(Ordering::Equal)
        }
    }
    impl PartialOrd for Node {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    let pad = 12i32;
    let x0 = (a.0.min(b.0).floor() as i32 - pad).max(0) as usize;
    let y0 = (a.1.min(b.1).floor() as i32 - pad).max(0) as usize;
    let x1 = (a.0.max(b.0).ceil() as i32 + pad).min(size as i32 - 1) as usize;
    let y1 = (a.1.max(b.1).ceil() as i32 + pad).min(size as i32 - 1) as usize;
    let cw = x1 - x0 + 1;
    let ch = y1 - y0 + 1;
    if cw < 3 || ch < 3 || cw * ch > 4096 {
        return None;
    }

    let ax = (a.0.round() as i32).clamp(x0 as i32, x1 as i32) as usize - x0;
    let ay = (a.1.round() as i32).clamp(y0 as i32, y1 as i32) as usize - y0;
    let bx = (b.0.round() as i32).clamp(x0 as i32, x1 as i32) as usize - x0;
    let by = (b.1.round() as i32).clamp(y0 as i32, y1 as i32) as usize - y0;
    let start = ay * cw + ax;
    let goal = by * cw + bx;
    if start == goal {
        return None;
    }

    let n = cw * ch;
    let mut dist = vec![f32::INFINITY; n];
    let mut prev = vec![usize::MAX; n];
    let mut heap = BinaryHeap::new();
    dist[start] = 0.0;
    heap.push(Node {
        cost: 0.0,
        idx: start,
    });

    const DIRS: [(i32, i32, f32); 8] = [
        (-1, 0, 1.0),
        (1, 0, 1.0),
        (0, -1, 1.0),
        (0, 1, 1.0),
        (-1, -1, 1.414),
        (1, -1, 1.414),
        (-1, 1, 1.414),
        (1, 1, 1.414),
    ];

    while let Some(Node { cost, idx }) = heap.pop() {
        if cost > dist[idx] {
            continue;
        }
        if idx == goal {
            break;
        }
        let cx = (idx % cw) as i32;
        let cy = (idx / cw) as i32;
        for &(dx, dy, step_len) in &DIRS {
            let nx = cx + dx;
            let ny = cy + dy;
            if nx < 0 || ny < 0 || nx >= cw as i32 || ny >= ch as i32 {
                continue;
            }
            let nidx = ny as usize * cw + nx as usize;
            let ink_v = target_ink[(y0 + ny as usize) * size + (x0 + nx as usize)];
            let penalty = if ink_v >= gap_thresh {
                1.0 + (1.0 - ink_v.clamp(0.0, 1.0)) * 0.8
            } else {
                14.0
            };
            let nc = cost + step_len * penalty;
            if nc < dist[nidx] {
                dist[nidx] = nc;
                prev[nidx] = idx;
                heap.push(Node {
                    cost: nc,
                    idx: nidx,
                });
            }
        }
    }

    if !dist[goal].is_finite() {
        return None;
    }
    let mut path = Vec::new();
    let mut cur = goal;
    while cur != usize::MAX {
        path.push(cur);
        if cur == start {
            break;
        }
        cur = prev[cur];
    }
    if path.len() < 4 {
        return None;
    }
    // 检查测地路径中点确实落在墨上，且与直线中点有明显偏移
    let mid_idx = path[path.len() / 2];
    let mx = (x0 + mid_idx % cw) as f32;
    let my = (y0 + mid_idx / cw) as f32;
    if target_ink[my as usize * size + mx as usize] < gap_thresh {
        return None;
    }
    let lx = 0.5 * (a.0 + b.0);
    let ly = 0.5 * (a.1 + b.1);
    let shift = ((mx - lx).powi(2) + (my - ly).powi(2)).sqrt();
    if shift >= 1.5 {
        Some((mx, my))
    } else {
        None
    }
}

/// 法线方向亚像素解析测宽：沿每根笔画各采样点的左右法线直接扫描真迹墨迹边界，
/// 精确写入 `width_left` / `width_right` 以亚像素级贴合侧锋、方折、蚕头燕尾等非对称轮廓。
fn profile_stroke_asymmetric_widths(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
    mean_ink: f32,
    script: &str,
) {
    if size < 16 || target_ink.len() < size * size {
        return;
    }
    let edge_thresh = (mean_ink * 0.42).clamp(0.11, 0.34);

    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n < 2 {
            continue;
        }
        let mut raw_wl = vec![0.0f32; n];
        let mut raw_wr = vec![0.0f32; n];

        for i in 0..n {
            let p = &st.points[i];
            let (tx, ty) = if i == 0 {
                (st.points[1].x - p.x, st.points[1].y - p.y)
            } else if i + 1 == n {
                (p.x - st.points[i - 1].x, p.y - st.points[i - 1].y)
            } else {
                (
                    st.points[i + 1].x - st.points[i - 1].x,
                    st.points[i + 1].y - st.points[i - 1].y,
                )
            };
            let tlen = (tx * tx + ty * ty).sqrt();
            let base_r = {
                let wscl = p.width_scale.unwrap_or(1.0);
                (st.brush_size_px * wscl * 0.48).clamp(0.8, 16.0)
            };
            if tlen < 1e-3 {
                raw_wl[i] = base_r;
                raw_wr[i] = base_r;
                continue;
            }
            let nx_m = -ty / tlen;
            let ny_m = tx / tlen;
            let max_scan = if script == "lishu" {
                (base_r * 2.40).clamp(3.0, 22.0)
            } else {
                (base_r * 1.65).clamp(2.4, 15.0)
            };

            let scan_side = |dir_x: f32, dir_y: f32| -> f32 {
                let c_ink = sample_ink_bilinear(target_ink, size, p.x, p.y);
                if c_ink < edge_thresh * 0.45 {
                    return (base_r * 0.72).max(0.65);
                }
                let step = 0.25f32;
                let mut prev_v = c_ink;
                let mut d = step;
                while d <= max_scan {
                    let v = sample_ink_bilinear(target_ink, size, p.x + dir_x * d, p.y + dir_y * d);
                    if v < edge_thresh {
                        let frac =
                            ((prev_v - edge_thresh) / (prev_v - v).max(1e-4)).clamp(0.0, 1.0);
                        return (d - step + frac * step).max(0.6);
                    }
                    prev_v = v;
                    d += step;
                }
                (base_r * 1.12).min(max_scan)
            };

            raw_wr[i] = scan_side(nx_m, ny_m);
            raw_wl[i] = scan_side(-nx_m, -ny_m);
        }

        let mut wl = median3_smooth(&raw_wl);
        let mut wr = median3_smooth(&raw_wr);
        if n >= 3 {
            // 保边双边半径滤波：仅在相邻半径差 < 1.8*(size/128) px 时平滑微抖动，保留顿笔/折肩/蚕头燕尾锋棱
            let edge_gap = 1.8 * (size as f32 / 128.0).max(0.5);
            let wl_c = wl.clone();
            let wr_c = wr.clone();
            for i in 1..n - 1 {
                let mut sum_l = wl_c[i] * 0.56;
                let mut w_l = 0.56f32;
                for &j in &[i - 1, i + 1] {
                    if (wl_c[j] - wl_c[i]).abs() < edge_gap {
                        sum_l += wl_c[j] * 0.22;
                        w_l += 0.22;
                    }
                }
                wl[i] = sum_l / w_l;

                let mut sum_r = wr_c[i] * 0.56;
                let mut w_r = 0.56f32;
                for &j in &[i - 1, i + 1] {
                    if (wr_c[j] - wr_c[i]).abs() < edge_gap {
                        sum_r += wr_c[j] * 0.22;
                        w_r += 0.22;
                    }
                }
                wr[i] = sum_r / w_r;
            }
        }

        // CaliSkel v6.6+v8.0：交叉口半径防膨胀限幅（中段 ≤ 1.85×中位半宽，起收笔保留至 2.25× 以护住顿笔/蚕头燕尾）
        // + 前后向 Lipschitz 相邻比值收敛（消除交叉口台阶突刺 r_jump）
        if n >= 3 {
            let mut all_r: Vec<f32> = Vec::with_capacity(n * 2);
            for i in 0..n {
                all_r.push(wl[i]);
                all_r.push(wr[i]);
            }
            all_r.sort_by(|a, b| a.total_cmp(b));
            let med_r = all_r[all_r.len() / 2].max(0.8);
            let denom_u = (n - 1) as f32;
            for i in 0..n {
                let u = i as f32 / denom_u;
                let cap = if script == "lishu" && (u <= 0.20 || u >= 0.65) {
                    (med_r * 2.85).max(2.2)
                } else if u > 0.14 && u < 0.86 {
                    (med_r * 1.85).max(1.5)
                } else {
                    (med_r * 2.25).max(1.8)
                };
                wl[i] = wl[i].min(cap);
                wr[i] = wr[i].min(cap);
            }
            for i in 1..n {
                let u = i as f32 / denom_u;
                let fwd_lim = if script == "lishu" && u >= 0.65 {
                    1.85
                } else {
                    1.52
                };
                wl[i] = wl[i].min(wl[i - 1] * fwd_lim);
                wr[i] = wr[i].min(wr[i - 1] * fwd_lim);
            }
            for i in (0..(n - 1)).rev() {
                let u = i as f32 / denom_u;
                // 汉隶雁尾收笔前段（u >= 0.65）允许厚腹后急收尖锋，防止末端细尖反向压扁雁尾笔腹
                if script == "lishu" && i + 2 >= n && wl[i + 1] + wr[i + 1] < (wl[i] + wr[i]) * 0.78
                {
                    continue;
                }
                let bwd_lim = if script == "lishu" && u >= 0.65 {
                    2.25
                } else {
                    1.52
                };
                wl[i] = wl[i].min(wl[i + 1] * bwd_lim);
                wr[i] = wr[i].min(wr[i + 1] * bwd_lim);
            }
            if script == "zhuanshu" {
                // 小篆玉筋圆起圆收：保护首尾端头半宽不塌缩为尖刺
                let end_floor = (med_r * 0.68).max(1.1);
                wl[0] = wl[0].max(end_floor);
                wr[0] = wr[0].max(end_floor);
                wl[n - 1] = wl[n - 1].max(end_floor);
                wr[n - 1] = wr[n - 1].max(end_floor);
            }
        }

        // 补偿 bristle3d 边缘羽化半像素内缩，并根据实测首尾宽度自动判定顿笔/藏锋/出锋，避免把厚重蚕头或顿笔强行削尖
        let mid_w = wl[n / 2] + wr[n / 2];
        let start_w = wl[0] + wr[0];
        let end_w = wl[n - 1] + wr[n - 1];
        if script == "zhuanshu" {
            st.entry_style = "cangfeng".into();
            st.exit_style = "zhuan_round".into();
        } else {
            st.entry_style = if start_w >= mid_w * 0.58 {
                "cangfeng".into()
            } else {
                "lufeng".into()
            };
            let lishu_flare = script == "lishu" && n >= 4 && {
                let tail_start = (n * 3) / 5;
                let tail_peak = (tail_start..n.saturating_sub(1))
                    .map(|k| wl[k] + wr[k])
                    .fold(0.0f32, f32::max);
                tail_peak >= mid_w * 1.10
            };
            st.exit_style = if end_w >= mid_w * 0.55 {
                "huifeng".into()
            } else if lishu_flare {
                // 汉隶雁尾波磔：实测非对称半宽已刻画尾腹膨大，用 default（u>0.82 轻收）替代 chufeng（u>0.70 过早削瘦）
                "default".into()
            } else {
                "chufeng".into()
            };
        }
        // 笔宽自适应羽化补偿：细笔（<3.6px）零偏置避免虚胖，粗重楷隶/拓本按笔宽平滑补偿外晕
        let feather_pad = if mean_ink < 0.45 {
            0.02
        } else if mid_w < 3.6 {
            0.0
        } else {
            ((mid_w - 3.6) * 0.045).clamp(0.04, 0.28)
        };
        for i in 0..n {
            let l_v = ((wl[i] + feather_pad) * 10.0).round() / 10.0;
            let r_v = ((wr[i] + feather_pad) * 10.0).round() / 10.0;
            st.points[i].width_left = Some(l_v.clamp(0.5, 24.0));
            st.points[i].width_right = Some(r_v.clamp(0.5, 24.0));
        }
    }
}

/// 沿笔画中段法线方向做平滑拱起/内凹微弯（用于真实物理精修贴合弧度与一波三折）。
fn bend_stroke_midpoint_normal(
    base: &PlannedStroke,
    offset_px: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 3 {
        return st;
    }
    let dx = st.points[n - 1].x - st.points[0].x;
    let dy = st.points[n - 1].y - st.points[0].y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 2.0 {
        return st;
    }
    let nx = -dy / len;
    let ny = dx / len;
    let max_c = work_size - 2.0;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = i as f32 / (n - 1) as f32;
        let bell = (std::f32::consts::PI * u).sin();
        pt.x = (pt.x + nx * offset_px * bell).clamp(1.0, max_c);
        pt.y = (pt.y + ny * offset_px * bell).clamp(1.0, max_c);
    }
    st
}

/// 沿局部切线法向对 `[center_u - half_span, center_u + half_span]` 区间做平滑余弦鼓包微调，
/// 专用于横折钩/多折笔/大弧线的局部贴合（解决长折笔各段独立错位与弧线切弦内缩）。
fn bend_stroke_local_normal(
    base: &PlannedStroke,
    center_u: f32,
    half_span: f32,
    offset_px: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 4 || half_span <= 1e-3 {
        return st;
    }
    let max_c = work_size - 2.0;
    let orig: Vec<(f32, f32)> = st.points.iter().map(|p| (p.x, p.y)).collect();
    for i in 1..(n - 1) {
        let u = i as f32 / (n - 1) as f32;
        let dist = (u - center_u).abs();
        if dist >= half_span {
            continue;
        }
        let w = 0.5 * (1.0 + (std::f32::consts::PI * dist / half_span).cos());
        let tx = orig[i + 1].0 - orig[i - 1].0;
        let ty = orig[i + 1].1 - orig[i - 1].1;
        let tlen = tx.hypot(ty);
        if tlen < 0.5 {
            continue;
        }
        let nx = -ty / tlen;
        let ny = tx / tlen;
        st.points[i].x = (orig[i].0 + nx * offset_px * w).clamp(1.0, max_c);
        st.points[i].y = (orig[i].1 + ny * offset_px * w).clamp(1.0, max_c);
    }
    st
}

/// 收笔末端局部法向摆锋（仅作用于最末 22% 采样点），专用于校正挑钩、出锋、捺脚的末端偏角。
fn swing_stroke_tail_normal(base: &PlannedStroke, offset_px: f32, work_size: f32) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 3 {
        return st;
    }
    let tx = st.points[n - 1].x - st.points[n - 2].x;
    let ty = st.points[n - 1].y - st.points[n - 2].y;
    let tlen = tx.hypot(ty);
    if tlen < 0.8 {
        return st;
    }
    let nx = -ty / tlen;
    let ny = tx / tlen;
    let max_c = work_size - 2.0;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = i as f32 / (n - 1) as f32;
        if u > 0.78 {
            let w = ((u - 0.78) / 0.22).clamp(0.0, 1.0);
            let sw = w * w * (3.0 - 2.0 * w);
            pt.x = (pt.x + nx * offset_px * sw).clamp(1.0, max_c);
            pt.y = (pt.y + ny * offset_px * sw).clamp(1.0, max_c);
        }
    }
    st
}

/// 检测笔画尾部（后 38% 区间）最锐利的挑钩转折点索引（cos < 0.52）。
fn find_tail_hook_corner(pts: &[PlannedStrokePoint]) -> Option<usize> {
    let n = pts.len();
    if n < 4 {
        return None;
    }
    let start = ((n as f32 * 0.58).floor() as usize).max(1);
    let mut best: Option<(usize, f32)> = None;
    for i in start..(n - 1) {
        let v1x = pts[i].x - pts[i - 1].x;
        let v1y = pts[i].y - pts[i - 1].y;
        let v2x = pts[i + 1].x - pts[i].x;
        let v2y = pts[i + 1].y - pts[i].y;
        let l1 = v1x.hypot(v1y);
        let l2 = v2x.hypot(v2y);
        if l1 > 0.8 && l2 > 0.8 {
            let cos_a = (v1x * v2x + v1y * v2y) / (l1 * l2);
            if cos_a < 0.52 && best.is_none_or(|(_, bc)| cos_a < bc) {
                best = Some((i, cos_a));
            }
        }
    }
    best.map(|(idx, _)| idx)
}

/// 钩尖局部压感精调：独立调节钩跟顿笔（`corner_idx` 邻域）与出锋钩尖（`corner_idx` 之后）的压感及笔宽。
fn modulate_hook_pressure(
    base: &PlannedStroke,
    corner_idx: usize,
    heel_mul: f32,
    tip_mul: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 4 || corner_idx == 0 || corner_idx >= n - 1 {
        return st;
    }
    let tail_len = (n - 1 - corner_idx).max(1) as f32;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let mul = if i + 1 == corner_idx || i == corner_idx {
            let w = if i == corner_idx { 1.0 } else { 0.55 };
            1.0 + (heel_mul - 1.0) * w
        } else if i > corner_idx {
            let frac = (i - corner_idx) as f32 / tail_len;
            1.0 + (tip_mul - 1.0) * frac
        } else {
            continue;
        };
        pt.pressure = (pt.pressure * mul).clamp(0.08, 1.0);
        let w_mul = mul.sqrt();
        if let Some(ws) = pt.width_scale.as_mut() {
            *ws = (*ws * w_mul).clamp(0.18, 2.2);
        } else if (w_mul - 1.0).abs() > 1e-3 {
            pt.width_scale = Some(w_mul.clamp(0.18, 2.2));
        }
        if let Some(wl) = pt.width_left.as_mut() {
            *wl = (*wl * w_mul).clamp(0.4, 24.0);
        }
        if let Some(wr) = pt.width_right.as_mut() {
            *wr = (*wr * w_mul).clamp(0.4, 24.0);
        }
    }
    st
}

/// 出锋挑钩延伸与微偏角校正：沿旋转后的钩尖切向延伸末端，并按 `tip_pressure_mul` 自然收细笔锋。
fn extend_hook_tip_tapered(
    base: &PlannedStroke,
    extra_len: f32,
    angle_deg: f32,
    tip_pressure_mul: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 3 {
        return st;
    }
    let tx = st.points[n - 1].x - st.points[n - 2].x;
    let ty = st.points[n - 1].y - st.points[n - 2].y;
    let tlen = tx.hypot(ty);
    if tlen < 0.6 {
        return st;
    }
    let ux = tx / tlen;
    let uy = ty / tlen;
    let (sa, ca) = angle_deg.to_radians().sin_cos();
    let rx = ux * ca - uy * sa;
    let ry = ux * sa + uy * ca;
    let max_c = work_size - 2.0;
    let last = &mut st.points[n - 1];
    last.x = (last.x + rx * extra_len).clamp(1.0, max_c);
    last.y = (last.y + ry * extra_len).clamp(1.0, max_c);
    last.pressure = (last.pressure * tip_pressure_mul).clamp(0.08, 0.95);
    let wm = tip_pressure_mul.sqrt();
    if let Some(ws) = last.width_scale.as_mut() {
        *ws = (*ws * wm).clamp(0.16, 2.0);
    } else if (wm - 1.0).abs() > 1e-3 {
        last.width_scale = Some(wm.clamp(0.16, 2.0));
    }
    st
}

/// 查找笔画中段（`u ∈ [0.15, 0.85]`）曲率最尖锐的连笔转折位置 `u_bend`（要求转角余弦 `< 0.88`）。
fn find_peak_bend_u(pts: &[PlannedStrokePoint]) -> Option<f32> {
    let n = pts.len();
    if n < 5 {
        return None;
    }
    let denom = (n - 1) as f32;
    let mut best: Option<(f32, f32)> = None;
    for i in 1..(n - 1) {
        let u = i as f32 / denom;
        if !(0.15..=0.85).contains(&u) {
            continue;
        }
        let v1x = pts[i].x - pts[i - 1].x;
        let v1y = pts[i].y - pts[i - 1].y;
        let v2x = pts[i + 1].x - pts[i].x;
        let v2y = pts[i + 1].y - pts[i].y;
        let l1 = v1x.hypot(v1y);
        let l2 = v2x.hypot(v2y);
        if l1 > 0.8 && l2 > 0.8 {
            let cos_a = (v1x * v2x + v1y * v2y) / (l1 * l2);
            if cos_a < 0.88 && best.is_none_or(|(_, bc)| cos_a < bc) {
                best = Some((u, cos_a));
            }
        }
    }
    best.map(|(u, _)| u)
}

/// 连笔转折处侧锋笔腹宽度与扁平度局部衰减/补偿：
/// 在曲率峰值 `center_u ± half_span` 窗口内以升余弦平滑调制局部压感、笔腹宽度与 `nib_aspect_ratio`，
/// 消除侧锋过弯时因笔毫切角旋转导致的外沿 1-2px 变薄缺墨或过宽溢墨。
fn modulate_stroke_bend_belly(
    base: &PlannedStroke,
    center_u: f32,
    half_span: f32,
    width_mul: f32,
    ar_mul: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 4 || half_span <= 1e-3 {
        return st;
    }
    let denom = (n - 1) as f32;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = i as f32 / denom;
        let dist = (u - center_u).abs();
        if dist >= half_span {
            continue;
        }
        let w = 0.5 * (1.0 + (std::f32::consts::PI * dist / half_span).cos());
        let wm = 1.0 + (width_mul - 1.0) * w;
        pt.pressure = (pt.pressure * wm).clamp(0.10, 1.0);
        let ws_m = wm.sqrt();
        if let Some(ws) = pt.width_scale.as_mut() {
            *ws = (*ws * ws_m).clamp(0.22, 2.2);
        } else if (ws_m - 1.0).abs() > 1e-3 {
            pt.width_scale = Some(ws_m.clamp(0.22, 2.2));
        }
        if let Some(wl) = pt.width_left.as_mut() {
            *wl = (*wl * ws_m).clamp(0.45, 24.0);
        }
        if let Some(wr) = pt.width_right.as_mut() {
            *wr = (*wr * ws_m).clamp(0.45, 24.0);
        }
        if (ar_mul - 1.0).abs() > 1e-3 {
            if let Some(base_ar) = pt.nib_ar {
                let target_ar = (base_ar * (1.0 + (ar_mul - 1.0) * w)).clamp(0.42, 1.0);
                pt.nib_ar = Some(target_ar);
            }
        }
    }
    st
}

/// 真实物理引擎单笔底图缓存精修（10x 提速）：
/// 对误差最高的 Top-12 笔画，先缓存其余 N-1 根笔画的真实物理渲染底图，每次仅物理渲染当前 1 根笔画，
/// 联合微调左右非对称半宽、端头延伸、中段弧度与亚像素平移，最后统一执行一次完整物理终渲。
/// 基于 2×2 局部梯度结构张量（Structure Tensor）解析估计目标墨迹在指定控制点邻域的主边缘刀口切角（度，0..180）与各向异性相干度（0..1）。
fn estimate_local_chisel_angle_deg(
    target_ink: &[f32],
    ws: usize,
    pts: &[PlannedStrokePoint],
    radius: i32,
) -> Option<(f32, f32)> {
    if ws < 5 || pts.is_empty() {
        return None;
    }
    let mut j_xx = 0.0f64;
    let mut j_yy = 0.0f64;
    let mut j_xy = 0.0f64;
    let mut weight_sum = 0.0f64;
    let r2 = (radius * radius) as f64;
    let max_i = (ws as i32) - 2;

    for pt in pts {
        let cx = pt.x.round() as i32;
        let cy = pt.y.round() as i32;
        let y0 = (cy - radius).max(1);
        let y1 = (cy + radius).min(max_i);
        let x0 = (cx - radius).max(1);
        let x1 = (cx + radius).min(max_i);
        for y in y0..=y1 {
            let dy = (y - cy) as f64;
            let row_u = (y as usize - 1) * ws;
            let row_m = (y as usize) * ws;
            let row_d = (y as usize + 1) * ws;
            for x in x0..=x1 {
                let dx = (x - cx) as f64;
                let d2 = dx * dx + dy * dy;
                if d2 > r2 {
                    continue;
                }
                let xu = x as usize;
                // 3×3 Sobel 梯度
                let gx = (-target_ink[row_u + xu - 1] + target_ink[row_u + xu + 1]
                    - 2.0 * target_ink[row_m + xu - 1]
                    + 2.0 * target_ink[row_m + xu + 1]
                    - target_ink[row_d + xu - 1]
                    + target_ink[row_d + xu + 1]) as f64;
                let gy = (-target_ink[row_u + xu - 1]
                    - 2.0 * target_ink[row_u + xu]
                    - target_ink[row_u + xu + 1]
                    + target_ink[row_d + xu - 1]
                    + 2.0 * target_ink[row_d + xu]
                    + target_ink[row_d + xu + 1]) as f64;
                let g2 = gx * gx + gy * gy;
                if g2 < 1e-3 {
                    continue;
                }
                let w = (-d2 / (r2 * 0.65).max(1.0)).exp();
                j_xx += w * gx * gx;
                j_yy += w * gy * gy;
                j_xy += w * gx * gy;
                weight_sum += w * g2;
            }
        }
    }
    if weight_sum < 0.05 {
        return None;
    }
    let trace = j_xx + j_yy;
    if trace < 1e-6 {
        return None;
    }
    let diff = j_xx - j_yy;
    let aniso = (diff * diff + 4.0 * j_xy * j_xy).sqrt();
    let coherence = (aniso / trace).clamp(0.0, 1.0) as f32;
    if coherence < 0.22 {
        return None;
    }
    // 梯度主方向垂直于边缘切向，+90° 即为刀口切锋方向
    let grad_rad = 0.5 * (2.0 * j_xy).atan2(diff);
    let blade_deg = ((grad_rad + std::f64::consts::FRAC_PI_2)
        .to_degrees()
        .rem_euclid(180.0)) as f32;
    Some((blade_deg, coherence))
}

#[allow(clippy::too_many_arguments)]
fn real_physics_topk_polish(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    stats: InkImageStats,
    unit_mat: &FittedMaterialParams,
    work_size: u32,
    seed: u64,
    script: &str,
    cur_ink: &mut Vec<f32>,
    cur_metrics: &mut FitLossMetrics,
    iters: &mut usize,
) {
    let ws = work_size as usize;
    let n_st = strokes.len();
    if n_st == 0 {
        return;
    }
    let mut ranked: Vec<(usize, f32)> = strokes
        .iter()
        .enumerate()
        .map(|(si, st)| {
            let mut x0 = ws;
            let mut y0 = ws;
            let mut x1 = 0usize;
            let mut y1 = 0usize;
            let pad = (st.brush_size_px * 0.8 + 4.0) as usize;
            for pt in &st.points {
                let px = pt.x.clamp(0.0, (ws - 1) as f32) as usize;
                let py = pt.y.clamp(0.0, (ws - 1) as f32) as usize;
                x0 = x0.min(px.saturating_sub(pad));
                y0 = y0.min(py.saturating_sub(pad));
                x1 = x1.max((px + pad + 1).min(ws));
                y1 = y1.max((py + pad + 1).min(ws));
            }
            let mut err = 0.0f32;
            for y in y0..y1 {
                let row = y * ws;
                for x in x0..x1 {
                    err += (cur_ink[row + x] - target_ink[row + x]).abs();
                }
            }
            (si, err)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let max_err = ranked.first().map(|x| x.1).unwrap_or(0.0);
    ranked.retain(|&(_, err)| err >= max_err * 0.18);
    ranked.truncate(7);

    let max_c = work_size as f32 - 2.0;
    let prev_strokes = strokes.to_vec();
    let mut any_changed = false;
    // 一次性并行渲染全部 N 根笔画的局部物理 patch，复用线程局部宣纸纤维缓存与 O(AABB) 增量损失评估
    #[cfg(feature = "parallel")]
    let mut patches: Vec<PhysStrokePatch> = {
        use rayon::prelude::*;
        strokes
            .par_iter()
            .map(|st| render_single_stroke_patch_tls(st, unit_mat, work_size, seed))
            .collect()
    };
    #[cfg(not(feature = "parallel"))]
    let mut patches: Vec<PhysStrokePatch> = strokes
        .iter()
        .map(|st| render_single_stroke_patch_tls(st, unit_mat, work_size, seed))
        .collect();

    let mut phys_bg = vec![0.0f32; ws * ws];
    let mut phys_bg_mask = vec![0.0f32; ws * ws];
    let inv_035 = 1.0f32 / 0.35;
    let target_mask: Vec<f32> = target_ink
        .iter()
        .map(|&t| ((t - 0.08) * inv_035).clamp(0.0, 1.0))
        .collect();
    let inv_n = 1.0 / (ws * ws) as f64;

    let apply_patch_max = |dst: &mut [f32], p: &PhysStrokePatch| {
        if p.is_empty() {
            return;
        }
        let pw = p.x1 - p.x0;
        for ry in 0..(p.y1 - p.y0) {
            let drow = (p.y0 + ry) * ws + p.x0;
            let srow = ry * pw;
            for rx in 0..pw {
                let v = p.data[srow + rx];
                if v > dst[drow + rx] {
                    dst[drow + rx] = v;
                }
            }
        }
    };

    for (rank_idx, (si, stroke_err)) in ranked.into_iter().enumerate() {
        // 用其余 N-1 个局部 patch 合成静态物理底图，并预计算全局 (bg_l1, bg_inter, bg_uni)
        phys_bg.fill(0.0);
        for (j, p) in patches.iter().enumerate() {
            if j != si {
                apply_patch_max(&mut phys_bg, p);
            }
        }
        let mut bg_l1 = 0.0f64;
        let mut bg_inter = 0.0f64;
        let mut bg_uni = 0.0f64;
        for i in 0..(ws * ws) {
            let p = phys_bg[i];
            let t = target_ink[i];
            bg_l1 += f64::from((p - t).abs());
            let pm = ((p - 0.08) * inv_035).clamp(0.0, 1.0);
            phys_bg_mask[i] = pm;
            let tm = target_mask[i];
            bg_inter += f64::from(pm.min(tm));
            bg_uni += f64::from(pm.max(tm));
        }

        let score_patch = |patch: &PhysStrokePatch| -> f32 {
            let mut l1 = bg_l1;
            let mut inter = bg_inter;
            let mut uni = bg_uni;
            if !patch.is_empty() {
                let pw = patch.x1 - patch.x0;
                for ry in 0..(patch.y1 - patch.y0) {
                    let row = (patch.y0 + ry) * ws + patch.x0;
                    let srow = ry * pw;
                    for rx in 0..pw {
                        let pv = patch.data[srow + rx];
                        let idx = row + rx;
                        let old_p = phys_bg[idx];
                        if pv > old_p {
                            let t = target_ink[idx];
                            l1 += f64::from((pv - t).abs() - (old_p - t).abs());
                            let old_m = phys_bg_mask[idx];
                            let new_m = ((pv - 0.08) * inv_035).clamp(0.0, 1.0);
                            let tm = target_mask[idx];
                            inter += f64::from(new_m.min(tm) - old_m.min(tm));
                            uni += f64::from(new_m.max(tm) - old_m.max(tm));
                        }
                    }
                }
            }
            let l1_fine = (l1 * inv_n) as f32;
            let soft_iou = if uni > 1e-3 {
                (inter / uni) as f32
            } else {
                0.0
            };
            l1_fine * 2.0 + (1.0 - soft_iou) * 0.42
        };

        let eval_cand = |cand: &PlannedStroke| -> (f32, PhysStrokePatch) {
            let patch = render_single_stroke_patch_tls(cand, unit_mat, work_size, seed);
            let sc = score_patch(&patch);
            (sc, patch)
        };

        // 对称双向候选对（parallel 模式下用 rayon::join 并行求值并择优，严格确定性）
        let try_pair = |c0: PlannedStroke,
                        c1: PlannedStroke,
                        cur_st: &mut PlannedStroke,
                        cur_patch: &mut PhysStrokePatch,
                        base_loss: &mut f32,
                        changed: &mut bool,
                        iters: &mut usize| {
            #[cfg(feature = "parallel")]
            {
                let ((l0, p0), (l1, p1)) = rayon::join(|| eval_cand(&c0), || eval_cand(&c1));
                *iters += 2;
                let (bl, bc, bp) = if l0 <= l1 { (l0, c0, p0) } else { (l1, c1, p1) };
                if bl + 1.5e-4 < *base_loss {
                    *cur_st = bc;
                    *cur_patch = bp;
                    *base_loss = bl;
                    *changed = true;
                }
            }
            #[cfg(not(feature = "parallel"))]
            {
                for cand in [c0, c1] {
                    let (cl, cp) = eval_cand(&cand);
                    *iters += 1;
                    if cl + 1.5e-4 < *base_loss {
                        *cur_st = cand;
                        *cur_patch = cp;
                        *base_loss = cl;
                        *changed = true;
                        break;
                    }
                }
            }
        };

        let mut base_loss = score_patch(&patches[si]);

        // 1) 左右非对称半宽粗+细两档独立精调；若当前笔画为对称模式（width_left/right 为 None），改为精调 brush_size_px（避免 8 次空转渲染）
        let has_asym_width = strokes[si]
            .points
            .iter()
            .any(|pt| pt.width_left.is_some() || pt.width_right.is_some());
        if has_asym_width {
            let make_width_cand = |base: &PlannedStroke, (l_mul, r_mul): (f32, f32)| {
                let mut cand = base.clone();
                for pt in &mut cand.points {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = (*wl * l_mul).clamp(0.5, 24.0);
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = (*wr * r_mul).clamp(0.5, 24.0);
                    }
                }
                cand
            };
            let width_groups: &[[(f32, f32); 2]] = if rank_idx < 3 {
                &[
                    [(1.16f32, 1.0f32), (0.86, 1.0)],
                    [(1.0, 1.16), (1.0, 0.86)],
                    [(1.07, 1.0), (0.93, 1.0)],
                    [(1.0, 1.07), (1.0, 0.93)],
                ]
            } else {
                &[[(1.11f32, 1.0f32), (0.90, 1.0)], [(1.0, 1.11), (1.0, 0.90)]]
            };
            for &group in width_groups {
                let c0 = make_width_cand(&strokes[si], group[0]);
                let c1 = make_width_cand(&strokes[si], group[1]);
                try_pair(
                    c0,
                    c1,
                    &mut strokes[si],
                    &mut patches[si],
                    &mut base_loss,
                    &mut any_changed,
                    iters,
                );
            }
        } else {
            let make_size_cand = |base: &PlannedStroke, mul: f32| {
                let mut cand = base.clone();
                cand.brush_size_px = (cand.brush_size_px * mul).clamp(1.4, 64.0);
                cand
            };
            for &(up, dn) in &[(1.18f32, 0.84f32), (1.07, 0.93)] {
                let c0 = make_size_cand(&strokes[si], up);
                let c1 = make_size_cand(&strokes[si], dn);
                try_pair(
                    c0,
                    c1,
                    &mut strokes[si],
                    &mut patches[si],
                    &mut base_loss,
                    &mut any_changed,
                    iters,
                );
            }
        }
        // 2) 首尾端头延伸/收缩（对急转弯钩尖额外允许大幅前探以补齐锐利挑钩）
        for &at_end in &[false, true] {
            let c0 = extend_stroke_end(&strokes[si], at_end, 2.2, work_size as f32);
            let c1 = extend_stroke_end(&strokes[si], at_end, -1.8, work_size as f32);
            try_pair(
                c0,
                c1,
                &mut strokes[si],
                &mut patches[si],
                &mut base_loss,
                &mut any_changed,
                iters,
            );
            if at_end && strokes[si].points.len() >= 5 {
                // 收笔末端法向摆锋（校正挑钩、捺脚、收锋角度）
                let s0 = swing_stroke_tail_normal(&strokes[si], 3.2, work_size as f32);
                let s1 = swing_stroke_tail_normal(&strokes[si], -3.2, work_size as f32);
                try_pair(
                    s0,
                    s1,
                    &mut strokes[si],
                    &mut patches[si],
                    &mut base_loss,
                    &mut any_changed,
                    iters,
                );
                if script == "zhuanshu" {
                    // 小篆无挑钩出锋，跳过钩尖延伸与补钩
                } else if let Some(corner_idx) = find_tail_hook_corner(&strokes[si].points) {
                    // 1) 钩尖延伸与自然出锋收细（解决挑钩过短或末端发钝）
                    let h0 =
                        extend_hook_tip_tapered(&strokes[si], 4.6, 0.0, 0.72, work_size as f32);
                    let h1 =
                        extend_hook_tip_tapered(&strokes[si], 2.6, 0.0, 0.82, work_size as f32);
                    try_pair(
                        h0,
                        h1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                    // 2) 挑钩出锋偏角微调（±14° 同步延伸，贴合行书/楷书斜向上挑钩）
                    let a0 =
                        extend_hook_tip_tapered(&strokes[si], 2.8, 14.0, 0.78, work_size as f32);
                    let a1 =
                        extend_hook_tip_tapered(&strokes[si], 2.8, -14.0, 0.78, work_size as f32);
                    try_pair(
                        a0,
                        a1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                    // 3) 钩跟顿笔压感与钩尖提锋压感独立精调
                    let p0 = modulate_hook_pressure(&strokes[si], corner_idx, 1.26, 0.68);
                    let p1 = modulate_hook_pressure(&strokes[si], corner_idx, 0.82, 1.32);
                    try_pair(
                        p0,
                        p1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                } else {
                    // 若竖画末端因代理平滑丢失挑钩，沿末端真实下行弦向检测左上方漏墨质心并数据驱动恢复挑钩
                    let n = strokes[si].points.len();
                    let p_last = &strokes[si].points[n - 1];
                    let mut back = n - 2;
                    while back > 0
                        && (p_last.x - strokes[si].points[back].x)
                            .hypot(p_last.y - strokes[si].points[back].y)
                            < 4.0
                    {
                        back -= 1;
                    }
                    let dy_end = p_last.y - strokes[si].points[back].y;
                    let dx_end = p_last.x - strokes[si].points[back].x;
                    if dy_end > 1.8 && dy_end > dx_end.abs() * 0.75 {
                        let lx = p_last.x.round() as i32;
                        let ly = p_last.y.round() as i32;
                        let mut miss_ul = 0.0f32;
                        let mut sum_wx = 0.0f32;
                        let mut sum_wy = 0.0f32;
                        for oy in -7..=1 {
                            for ox in -10..=-1 {
                                let gx = lx + ox;
                                let gy = ly + oy;
                                if gx >= 0 && gx < ws as i32 && gy >= 0 && gy < ws as i32 {
                                    let idx = gy as usize * ws + gx as usize;
                                    let pred_v = phys_bg[idx].max(
                                        if !patches[si].is_empty()
                                            && gx >= patches[si].x0 as i32
                                            && gx < patches[si].x1 as i32
                                            && gy >= patches[si].y0 as i32
                                            && gy < patches[si].y1 as i32
                                        {
                                            let pw = patches[si].x1 - patches[si].x0;
                                            patches[si].data[(gy as usize - patches[si].y0) * pw
                                                + (gx as usize - patches[si].x0)]
                                        } else {
                                            0.0
                                        },
                                    );
                                    let m = (target_ink[idx] - pred_v - 0.12).max(0.0);
                                    if m > 0.0 {
                                        miss_ul += m;
                                        sum_wx += ox as f32 * m;
                                        sum_wy += oy as f32 * m;
                                    }
                                }
                            }
                        }
                        if miss_ul > 0.55 {
                            let cx = (sum_wx / miss_ul).clamp(-9.0, -2.0);
                            let cy = (sum_wy / miss_ul).clamp(-6.5, 0.5);
                            let make_hook = |base: &PlannedStroke, scale: f32| {
                                let mut cand = base.clone();
                                if let Some(last) = cand.points.last().cloned() {
                                    let mut tip = last;
                                    tip.x = (tip.x + cx * scale).clamp(1.0, max_c);
                                    tip.y = (tip.y + cy * scale).clamp(1.0, max_c);
                                    tip.pressure = (tip.pressure * 0.45).clamp(0.12, 0.55);
                                    tip.width_scale = Some(0.52);
                                    if let Some(wl) = tip.width_left.as_mut() {
                                        *wl = (*wl * 0.55).clamp(0.5, 24.0);
                                    }
                                    if let Some(wr) = tip.width_right.as_mut() {
                                        *wr = (*wr * 0.55).clamp(0.5, 24.0);
                                    }
                                    tip.time_ms += 18.0;
                                    cand.points.push(tip);
                                }
                                cand
                            };
                            let h0 = make_hook(&strokes[si], 1.15);
                            let h1 = make_hook(&strokes[si], 1.55);
                            try_pair(
                                h0,
                                h1,
                                &mut strokes[si],
                                &mut patches[si],
                                &mut base_loss,
                                &mut any_changed,
                                iters,
                            );
                        }
                    } else if dy_end < -1.8 && (-dy_end) > dx_end.abs() * 0.75 {
                        // 竖弯钩（乚）向上出锋末端补齐：探测末端正上方漏墨质心并渐细延伸
                        let lx = p_last.x.round() as i32;
                        let ly = p_last.y.round() as i32;
                        let mut miss_up = 0.0f32;
                        let mut sum_wx = 0.0f32;
                        let mut sum_wy = 0.0f32;
                        for oy in -9..=-1 {
                            for ox in -3..=3 {
                                let gx = lx + ox;
                                let gy = ly + oy;
                                if gx >= 0 && gx < ws as i32 && gy >= 0 && gy < ws as i32 {
                                    let idx = gy as usize * ws + gx as usize;
                                    let pred_v = phys_bg[idx].max(
                                        if !patches[si].is_empty()
                                            && gx >= patches[si].x0 as i32
                                            && gx < patches[si].x1 as i32
                                            && gy >= patches[si].y0 as i32
                                            && gy < patches[si].y1 as i32
                                        {
                                            let pw = patches[si].x1 - patches[si].x0;
                                            patches[si].data[(gy as usize - patches[si].y0) * pw
                                                + (gx as usize - patches[si].x0)]
                                        } else {
                                            0.0
                                        },
                                    );
                                    let m = (target_ink[idx] - pred_v - 0.12).max(0.0);
                                    if m > 0.0 {
                                        miss_up += m;
                                        sum_wx += ox as f32 * m;
                                        sum_wy += oy as f32 * m;
                                    }
                                }
                            }
                        }
                        if miss_up > 0.28 {
                            let cx = (sum_wx / miss_up).clamp(-3.0, 3.0);
                            let cy = (sum_wy / miss_up).clamp(-8.5, -1.8);
                            let make_up_hook = |base: &PlannedStroke, scale: f32| {
                                let mut cand = base.clone();
                                if let Some(last) = cand.points.last().cloned() {
                                    let mut tip = last;
                                    tip.x = (tip.x + cx * scale).clamp(1.0, max_c);
                                    tip.y = (tip.y + cy * scale).clamp(1.0, max_c);
                                    tip.pressure = (tip.pressure * 0.45).clamp(0.12, 0.52);
                                    tip.width_scale = Some(0.50);
                                    if let Some(wl) = tip.width_left.as_mut() {
                                        *wl = (*wl * 0.55).clamp(0.5, 24.0);
                                    }
                                    if let Some(wr) = tip.width_right.as_mut() {
                                        *wr = (*wr * 0.55).clamp(0.5, 24.0);
                                    }
                                    tip.time_ms += 16.0;
                                    cand.points.push(tip);
                                }
                                cand
                            };
                            let h0 = make_up_hook(&strokes[si], 1.15);
                            let h1 = make_up_hook(&strokes[si], 1.55);
                            try_pair(
                                h0,
                                h1,
                                &mut strokes[si],
                                &mut patches[si],
                                &mut base_loss,
                                &mut any_changed,
                                iters,
                            );
                        }
                    }
                }
            }
        }
        // 3) 中段及长折笔/大弧线局部法线微弯（贴合弧度/横折钩竖段/多折笔）
        {
            let c0 = bend_stroke_midpoint_normal(&strokes[si], 1.6, work_size as f32);
            let c1 = bend_stroke_midpoint_normal(&strokes[si], -1.6, work_size as f32);
            try_pair(
                c0,
                c1,
                &mut strokes[si],
                &mut patches[si],
                &mut base_loss,
                &mut any_changed,
                iters,
            );
            let arc_len: f32 = strokes[si]
                .points
                .windows(2)
                .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
                .sum();
            if rank_idx < 5 && arc_len >= 46.0 && strokes[si].points.len() >= 6 {
                for &cu in &[0.26f32, 0.74f32] {
                    let b0 =
                        bend_stroke_local_normal(&strokes[si], cu, 0.28, 2.0, work_size as f32);
                    let b1 =
                        bend_stroke_local_normal(&strokes[si], cu, 0.28, -2.0, work_size as f32);
                    try_pair(
                        b0,
                        b1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                }
                // 连笔转折峰值处的法向外扩与侧锋笔腹宽度衰减/补偿
                if let Some(u_bend) = find_peak_bend_u(&strokes[si].points) {
                    let bn0 =
                        bend_stroke_local_normal(&strokes[si], u_bend, 0.24, 1.8, work_size as f32);
                    let bn1 = bend_stroke_local_normal(
                        &strokes[si],
                        u_bend,
                        0.24,
                        -1.8,
                        work_size as f32,
                    );
                    try_pair(
                        bn0,
                        bn1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                    let bw0 = modulate_stroke_bend_belly(&strokes[si], u_bend, 0.24, 1.24, 1.12);
                    let bw1 = modulate_stroke_bend_belly(&strokes[si], u_bend, 0.24, 0.78, 0.84);
                    try_pair(
                        bw0,
                        bw1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                }
            }
        }
        // 4) 亚像素平移：先用 O(AABB) ±1px 零开销位移预判下降方向，再单次并行精评 1.4px 与 0.65px 两档
        let score_shifted_1px = |patch: &PhysStrokePatch, dx: isize, dy: isize| -> f32 {
            let mut l1 = bg_l1;
            let mut inter = bg_inter;
            let mut uni = bg_uni;
            if !patch.is_empty() {
                let pw = patch.x1 - patch.x0;
                for ry in 0..(patch.y1 - patch.y0) {
                    let ny = (patch.y0 + ry) as isize + dy;
                    if ny < 0 || ny >= ws as isize {
                        continue;
                    }
                    let row = (ny as usize) * ws;
                    let srow = ry * pw;
                    for rx in 0..pw {
                        let nx = (patch.x0 + rx) as isize + dx;
                        if nx < 0 || nx >= ws as isize {
                            continue;
                        }
                        let pv = patch.data[srow + rx];
                        let idx = row + nx as usize;
                        let old_p = phys_bg[idx];
                        if pv > old_p {
                            let t = target_ink[idx];
                            l1 += f64::from((pv - t).abs() - (old_p - t).abs());
                            let old_m = ((old_p - 0.08) / 0.35).clamp(0.0, 1.0);
                            let new_m = ((pv - 0.08) / 0.35).clamp(0.0, 1.0);
                            let tm = target_mask[idx];
                            inter += f64::from(new_m.min(tm) - old_m.min(tm));
                            uni += f64::from(new_m.max(tm) - old_m.max(tm));
                        }
                    }
                }
            }
            let l1_fine = (l1 * inv_n) as f32;
            let soft_iou = if uni > 1e-3 {
                (inter / uni) as f32
            } else {
                0.0
            };
            l1_fine * 2.0 + (1.0 - soft_iou) * 0.42
        };
        let make_shift_cand = |base: &PlannedStroke, (sdx, sdy): (f32, f32)| {
            let mut cand = base.clone();
            for pt in &mut cand.points {
                pt.x = (pt.x + sdx).clamp(1.0, max_c);
                pt.y = (pt.y + sdy).clamp(1.0, max_c);
            }
            cand
        };
        for is_y in [false, true] {
            let (s_pos, s_neg) = if !is_y {
                (
                    score_shifted_1px(&patches[si], 1, 0),
                    score_shifted_1px(&patches[si], -1, 0),
                )
            } else {
                (
                    score_shifted_1px(&patches[si], 0, 1),
                    score_shifted_1px(&patches[si], 0, -1),
                )
            };
            // 若 ±1px 两方向均显著差于当前基线，说明该轴向已处于局部极小谷底，直接跳过物理渲染
            if s_pos.min(s_neg) > base_loss + 0.0025 {
                continue;
            }
            let dir = if s_pos <= s_neg { 1.0f32 } else { -1.0f32 };
            let (d0, d1) = if !is_y {
                ((1.4 * dir, 0.0), (0.65 * dir, 0.0))
            } else {
                ((0.0, 1.4 * dir), (0.0, 0.65 * dir))
            };
            let c0 = make_shift_cand(&strokes[si], d0);
            let c1 = make_shift_cand(&strokes[si], d1);
            try_pair(
                c0,
                c1,
                &mut strokes[si],
                &mut patches[si],
                &mut base_loss,
                &mut any_changed,
                iters,
            );
        }
        // 5) 基于局部结构张量解析连续切角（0..180°）的毛笔刀口切锋 + 扁平度精调 + 笔杆侧倾 + 单端切锋零回退择优
        // 小篆为中锋圆笔（无方切刀口），直接跳过切锋搜索；其余书体仅对主要误差笔画（前 4 笔或误差 >= 30%）执行切锋/侧倾精调
        if script == "zhuanshu" || (rank_idx >= 4 && stroke_err < max_err * 0.30) {
            continue;
        }
        let mut whole_chisel_adopted = false;
        let mut adopted_ang = 45.0f32;
        let mut body_angles: Vec<f32> = Vec::with_capacity(2);
        if let Some((est_ang, _coh)) =
            estimate_local_chisel_angle_deg(target_ink, ws, &strokes[si].points, 4)
        {
            body_angles.push(est_ang);
            body_angles.push((est_ang + 90.0).rem_euclid(180.0));
        } else {
            body_angles.push(45.0);
            body_angles.push(135.0);
        }
        // 椭圆扁锋法向投影宽度补偿：避免启用 nib_ar 后笔画法向投影变细导致误拒
        let stroke_tangent_rad = if strokes[si].points.len() >= 2 {
            let p0 = &strokes[si].points[0];
            let p1 = strokes[si].points.last().unwrap();
            (p1.y - p0.y).atan2(p1.x - p0.x)
        } else {
            0.0f32
        };
        let chisel_width_comp = |ang_deg: f32, ar: f32, tan_rad: f32| -> f32 {
            let normal_rad = tan_rad + std::f32::consts::FRAC_PI_2;
            let delta = ang_deg.to_radians() - normal_rad;
            let c = delta.cos();
            let s = delta.sin();
            let proj = (c * c + ar * ar * s * s).sqrt().max(0.28);
            (1.0 / proj).clamp(1.0, 1.38)
        };
        let mut adopted_comp = 1.0f32;
        let chisel_cands: Vec<(f32, f32, PlannedStroke)> = body_angles
            .iter()
            .map(|&ang| {
                let comp = chisel_width_comp(ang, 0.48, stroke_tangent_rad);
                let mut cand = strokes[si].clone();
                cand.brush_size_px = (cand.brush_size_px * comp).clamp(1.4, 64.0);
                for pt in &mut cand.points {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = (*wl * comp).clamp(0.5, 24.0);
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = (*wr * comp).clamp(0.5, 24.0);
                    }
                    pt.nib_ar = Some(0.48);
                    pt.nib_angle_deg = Some(ang);
                }
                (ang, comp, cand)
            })
            .collect();
        #[cfg(feature = "parallel")]
        let chisel_evals: Vec<(f32, f32, PlannedStroke, f32, PhysStrokePatch)> = {
            use rayon::prelude::*;
            chisel_cands
                .into_par_iter()
                .map(|(ang, comp, cand)| {
                    let (cl, cp) = eval_cand(&cand);
                    (ang, comp, cand, cl, cp)
                })
                .collect()
        };
        #[cfg(not(feature = "parallel"))]
        let chisel_evals: Vec<(f32, f32, PlannedStroke, f32, PhysStrokePatch)> = chisel_cands
            .into_iter()
            .map(|(ang, comp, cand)| {
                let (cl, cp) = eval_cand(&cand);
                (ang, comp, cand, cl, cp)
            })
            .collect();
        *iters += chisel_evals.len();
        // 墨心镂空防护：若切锋候选在实心真迹墨区（target > 0.50）制造了明显的笔毫开叉露白，则拒绝
        let core_hollow_regression = |old_p: &PhysStrokePatch, new_p: &PhysStrokePatch| -> bool {
            if old_p.is_empty() || new_p.is_empty() {
                return false;
            }
            let ox0 = old_p.x0.max(new_p.x0);
            let oy0 = old_p.y0.max(new_p.y0);
            let ox1 = old_p.x1.min(new_p.x1);
            let oy1 = old_p.y1.min(new_p.y1);
            if ox0 >= ox1 || oy0 >= oy1 {
                return false;
            }
            let ow = old_p.x1 - old_p.x0;
            let nw = new_p.x1 - new_p.x0;
            let mut solid_cnt = 0usize;
            let mut hollow_drop = 0.0f32;
            for y in oy0..oy1 {
                let trow = y * ws;
                let orow = (y - old_p.y0) * ow;
                let nrow = (y - new_p.y0) * nw;
                for x in ox0..ox1 {
                    if target_ink[trow + x] > 0.50 {
                        let ov = old_p.data[orow + (x - old_p.x0)];
                        let nv = new_p.data[nrow + (x - new_p.x0)];
                        if ov > 0.45 {
                            solid_cnt += 1;
                            if ov - nv > 0.16 {
                                hollow_drop += ov - nv;
                            }
                        }
                    }
                }
            }
            solid_cnt >= 10 && (hollow_drop / solid_cnt as f32) > 0.032
        };
        if let Some((best_ang, best_comp, best_cand, best_cl, best_cp)) =
            chisel_evals.into_iter().min_by(|a, b| a.3.total_cmp(&b.3))
        {
            if best_cl + 1.5e-4 < base_loss && !core_hollow_regression(&patches[si], &best_cp) {
                strokes[si] = best_cand;
                patches[si] = best_cp;
                base_loss = best_cl;
                any_changed = true;
                whole_chisel_adopted = true;
                adopted_ang = best_ang;
                adopted_comp = best_comp;
            }
        }
        // 仅对已采纳整笔切锋的笔画做 1D 扁平度精调（0.38 锐刀口 vs 0.64 柔扁锋，同步重算投影宽度补偿）
        if whole_chisel_adopted {
            let make_ar_cand = |ar_try: f32| {
                let new_comp = chisel_width_comp(adopted_ang, ar_try, stroke_tangent_rad);
                let rel = (new_comp / adopted_comp.max(1e-3)).clamp(0.75, 1.32);
                let mut cand = strokes[si].clone();
                cand.brush_size_px = (cand.brush_size_px * rel).clamp(1.4, 64.0);
                for pt in &mut cand.points {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = (*wl * rel).clamp(0.5, 24.0);
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = (*wr * rel).clamp(0.5, 24.0);
                    }
                    pt.nib_ar = Some(ar_try);
                    pt.nib_angle_deg = Some(adopted_ang);
                }
                cand
            };
            let c0 = make_ar_cand(0.38);
            let c1 = make_ar_cand(0.64);
            #[cfg(feature = "parallel")]
            let ((l0, p0), (l1, p1)) = rayon::join(|| eval_cand(&c0), || eval_cand(&c1));
            #[cfg(not(feature = "parallel"))]
            let ((l0, p0), (l1, p1)) = (eval_cand(&c0), eval_cand(&c1));
            *iters += 2;
            let best_ar = [(l0, c0, p0), (l1, c1, p1)]
                .into_iter()
                .filter(|(_, _, cp)| !core_hollow_regression(&patches[si], cp))
                .min_by(|x, y| x.0.total_cmp(&y.0));
            if let Some((bl, bc, bp)) = best_ar {
                if bl + 1.5e-4 < base_loss {
                    strokes[si] = bc;
                    patches[si] = bp;
                    base_loss = bl;
                    any_changed = true;
                }
            }
        }
        // 5b) 笔杆侧倾向量 (tilt_x, tilt_y) 沿笔画法向零回退择优（驱动真实侧锋笔毫弯折与枯润不对称）
        if strokes[si].points.len() >= 2 {
            let p0 = &strokes[si].points[0];
            let p1 = strokes[si].points.last().unwrap();
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let len = (dx * dx + dy * dy).sqrt();
            if len > 2.0 {
                let nx = -dy / len;
                let ny = dx / len;
                let make_tilt_cand = |sign: f32| {
                    let mut cand = strokes[si].clone();
                    for pt in &mut cand.points {
                        pt.tilt_x = (pt.tilt_x + nx * sign * 0.30).clamp(-0.65, 0.65);
                        pt.tilt_y = (pt.tilt_y + ny * sign * 0.30).clamp(-0.65, 0.65);
                    }
                    cand
                };
                let c0 = make_tilt_cand(1.0);
                let c1 = make_tilt_cand(-1.0);
                try_pair(
                    c0,
                    c1,
                    &mut strokes[si],
                    &mut patches[si],
                    &mut base_loss,
                    &mut any_changed,
                    iters,
                );
            }
        }
        // 5c) 若整笔未采用固定切锋，用端面梯度主方向直接反推起笔/收笔单端切锋（1 次/端，提速且连续角度）
        if !whole_chisel_adopted && strokes[si].points.len() >= 3 {
            let n_pts = strokes[si].points.len();
            for idxs in [[0usize, 1usize], [n_pts - 2, n_pts - 1]] {
                let end_ang = estimate_local_chisel_angle_deg(
                    target_ink,
                    ws,
                    &strokes[si].points[idxs[0]..=idxs[1]],
                    4,
                )
                .map(|(a, _)| a)
                .unwrap_or(45.0);
                let ep0 = &strokes[si].points[idxs[0]];
                let ep1 = &strokes[si].points[idxs[1]];
                let end_tan = (ep1.y - ep0.y).atan2(ep1.x - ep0.x);
                let end_comp = chisel_width_comp(end_ang, 0.44, end_tan).min(1.28);
                let mut cand = strokes[si].clone();
                for idx in idxs {
                    if let Some(wl) = cand.points[idx].width_left.as_mut() {
                        *wl = (*wl * end_comp).clamp(0.5, 24.0);
                    }
                    if let Some(wr) = cand.points[idx].width_right.as_mut() {
                        *wr = (*wr * end_comp).clamp(0.5, 24.0);
                    }
                    cand.points[idx].nib_ar = Some(0.44);
                    cand.points[idx].nib_angle_deg = Some(end_ang);
                }
                let (cl, cp) = eval_cand(&cand);
                *iters += 1;
                if cl + 1.5e-4 < base_loss {
                    strokes[si] = cand;
                    patches[si] = cp;
                    base_loss = cl;
                    any_changed = true;
                }
            }
        }
    }

    if any_changed {
        let full_ink = render_strokes_to_ink_map(strokes, unit_mat, work_size, seed);
        let full_m = evaluate_fit_loss(&full_ink, target_ink, stats, ws, 0.0);
        if full_m.total_loss + 1e-5 < cur_metrics.total_loss {
            *cur_ink = full_ink;
            *cur_metrics = full_m;
        } else {
            strokes.clone_from_slice(&prev_strokes);
        }
    }
}

/// 将单字骨架按目标墨迹包围盒做解析仿射对齐。
fn align_strokes_to_target_ink_bbox(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
) {
    if strokes.is_empty() || target_ink.len() < size * size || size < 8 {
        return;
    }
    // 8-邻域连通域过滤：屏蔽碑刻边角石花/孤立小噪点，避免拉偏骨架先验包围盒对齐
    let mut visited = vec![false; size * size];
    let mut comps: Vec<(usize, usize, usize, usize, usize, f32, f32)> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut total_ink_px = 0usize;
    let mut sum_x = 0.0f64;
    let mut sum_y = 0.0f64;
    for y in 0..size {
        for x in 0..size {
            let idx = y * size + x;
            if target_ink[idx] <= 0.14 || visited[idx] {
                continue;
            }
            visited[idx] = true;
            stack.clear();
            stack.push((x, y));
            let (mut cx0, mut cy0, mut cx1, mut cy1) = (x, y, x, y);
            let mut area = 0usize;
            let mut csx = 0.0f32;
            let mut csy = 0.0f32;
            while let Some((qx, qy)) = stack.pop() {
                area += 1;
                csx += qx as f32;
                csy += qy as f32;
                cx0 = cx0.min(qx);
                cy0 = cy0.min(qy);
                cx1 = cx1.max(qx);
                cy1 = cy1.max(qy);
                let y_lo = qy.saturating_sub(1);
                let y_hi = (qy + 1).min(size - 1);
                let x_lo = qx.saturating_sub(1);
                let x_hi = (qx + 1).min(size - 1);
                for ny in y_lo..=y_hi {
                    let row = ny * size;
                    for nx in x_lo..=x_hi {
                        let nidx = row + nx;
                        if !visited[nidx] && target_ink[nidx] > 0.14 {
                            visited[nidx] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            total_ink_px += area;
            sum_x += f64::from(csx);
            sum_y += f64::from(csy);
            comps.push((
                area,
                cx0,
                cy0,
                cx1,
                cy1,
                csx / area as f32,
                csy / area as f32,
            ));
        }
    }
    let mut tx0 = size as f32;
    let mut ty0 = size as f32;
    let mut tx1 = 0.0f32;
    let mut ty1 = 0.0f32;
    if total_ink_px > 0 {
        let gcx = (sum_x / total_ink_px as f64) as f32;
        let gcy = (sum_y / total_ink_px as f64) as f32;
        let small_thresh = (total_ink_px / 50).clamp(14, 36);
        let border = (size / 20).max(4);
        let far_dist = size as f32 * 0.34;
        for &(area, cx0, cy0, cx1, cy1, mx, my) in &comps {
            let near_border =
                cx0 <= border || cy0 <= border || cx1 + border >= size || cy1 + border >= size;
            let is_far_speck =
                area <= small_thresh && (near_border || (mx - gcx).hypot(my - gcy) > far_dist);
            if !is_far_speck {
                tx0 = tx0.min(cx0 as f32);
                ty0 = ty0.min(cy0 as f32);
                tx1 = tx1.max(cx1 as f32);
                ty1 = ty1.max(cy1 as f32);
            }
        }
        // 若全部被过滤（极端小字），回退全量连通域
        if tx1 <= tx0 + 4.0 || ty1 <= ty0 + 4.0 {
            for &(_, cx0, cy0, cx1, cy1, _, _) in &comps {
                tx0 = tx0.min(cx0 as f32);
                ty0 = ty0.min(cy0 as f32);
                tx1 = tx1.max(cx1 as f32);
                ty1 = ty1.max(cy1 as f32);
            }
        }
    }
    if tx1 <= tx0 + 4.0 || ty1 <= ty0 + 4.0 {
        return;
    }
    let mut sx0 = f32::MAX;
    let mut sy0 = f32::MAX;
    let mut sx1 = f32::MIN;
    let mut sy1 = f32::MIN;
    let mut avg_r = 0.0f32;
    let mut cnt = 0usize;
    for st in strokes.iter() {
        avg_r += st.brush_size_px * 0.42;
        cnt += 1;
        for pt in &st.points {
            sx0 = sx0.min(pt.x);
            sy0 = sy0.min(pt.y);
            sx1 = sx1.max(pt.x);
            sy1 = sy1.max(pt.y);
        }
    }
    if sx1 <= sx0 + 2.0 || sy1 <= sy0 + 2.0 || cnt == 0 {
        return;
    }
    let pad = (avg_r / cnt as f32).clamp(2.0, size as f32 * 0.09);
    let tw = ((tx1 - tx0) - pad * 1.4).max(8.0);
    let th = ((ty1 - ty0) - pad * 1.4).max(8.0);
    let sw = (sx1 - sx0).max(6.0);
    let sh = (sy1 - sy0).max(6.0);
    let scale_x = (tw / sw).clamp(0.72, 1.48);
    let scale_y = (th / sh).clamp(0.72, 1.48);
    let t_cx = 0.5 * (tx0 + tx1);
    let t_cy = 0.5 * (ty0 + ty1);
    let s_cx = 0.5 * (sx0 + sx1);
    let s_cy = 0.5 * (sy0 + sy1);
    let max_coord = (size as f32) - 2.0;
    for st in strokes.iter_mut() {
        for pt in &mut st.points {
            pt.x = (t_cx + (pt.x - s_cx) * scale_x).clamp(1.0, max_coord);
            pt.y = (t_cy + (pt.y - s_cy) * scale_y).clamp(1.0, max_coord);
        }
    }
}

/// 多尺度相干非刚性预对齐：沿 3 阶高斯速度场将偏离的偏旁/部件平滑拉入真迹墨迹盆地（保持笔画连通）。
fn coherent_nonrigid_prealign(
    strokes: &mut [PlannedStroke],
    field: &TargetField,
    target_ink: &[f32],
    size: usize,
) {
    if strokes.is_empty() || size < 16 || target_ink.len() < size * size {
        return;
    }
    let s_f = size as f32;
    let max_coord = s_f - 2.0;
    // 每笔最多取 5 个控制点作为位移源
    let mut knots: Vec<[f32; 2]> = Vec::new();
    for st in strokes.iter() {
        let n = st.points.len();
        if n == 0 {
            continue;
        }
        let samples = n.min(5);
        for k in 0..samples {
            let idx = if samples == 1 {
                0
            } else {
                (k * (n - 1)) / (samples - 1)
            };
            knots.push([st.points[idx].x, st.points[idx].y]);
        }
    }
    if knots.len() < 4 {
        return;
    }
    let scales = [
        (s_f * 0.24, s_f * 0.14, 0.55f32),
        (s_f * 0.13, s_f * 0.08, 0.45f32),
        (s_f * 0.07, s_f * 0.05, 0.30f32),
    ];
    for &(sigma, search_r, damping) in &scales {
        let inv_2s2 = 0.5 / (sigma * sigma).max(1.0);
        let max_disp = sigma * 0.55;
        let mut disp: Vec<[f32; 2]> = Vec::with_capacity(knots.len());
        let sr_i = search_r.round().clamp(2.0, 22.0) as i32;
        for &[kx, ky] in &knots {
            let kxi = kx.round().clamp(0.0, (size - 1) as f32) as usize;
            let kyi = ky.round().clamp(0.0, (size - 1) as f32) as usize;
            let cur_dist = field.out_dist[kyi * size + kxi] * 24.0;
            let cur_ink = sample_ink_bilinear(target_ink, size, kx, ky);
            if cur_dist <= 0.4 && cur_ink >= 0.45 {
                disp.push([0.0, 0.0]);
                continue;
            }
            let cx = kx.round() as i32;
            let cy = ky.round() as i32;
            let mut best_score = cur_ink - cur_dist * 0.18;
            let mut bx = kx;
            let mut by = ky;
            let step = (sr_i / 5).max(1);
            let mut dy = -sr_i;
            while dy <= sr_i {
                let ny = cy + dy;
                if ny >= 1 && ny < size as i32 - 1 {
                    let mut dx = -sr_i;
                    while dx <= sr_i {
                        let nx = cx + dx;
                        if nx >= 1 && nx < size as i32 - 1 {
                            let d2 = (dx * dx + dy * dy) as f32;
                            if d2 <= search_r * search_r {
                                let ink_v = target_ink[ny as usize * size + nx as usize];
                                if ink_v > 0.25 {
                                    let score = ink_v - d2.sqrt() * 0.032;
                                    if score > best_score {
                                        best_score = score;
                                        bx = nx as f32;
                                        by = ny as f32;
                                    }
                                }
                            }
                        }
                        dx += step;
                    }
                }
                dy += step;
            }
            let ux = (bx - kx).clamp(-max_disp, max_disp);
            let uy = (by - ky).clamp(-max_disp, max_disp);
            disp.push([ux, uy]);
        }
        // 高斯相干核插值并平滑应用到所有节点与笔画点
        let eval_v = |px: f32, py: f32| -> (f32, f32) {
            let mut sx = 0.0f32;
            let mut sy = 0.0f32;
            let mut sw = 1e-4f32;
            for (i, &[kx, ky]) in knots.iter().enumerate() {
                let dx = px - kx;
                let dy = py - ky;
                let w = (-(dx * dx + dy * dy) * inv_2s2).exp();
                sx += disp[i][0] * w;
                sy += disp[i][1] * w;
                sw += w;
            }
            ((sx / sw) * damping, (sy / sw) * damping)
        };
        for st in strokes.iter_mut() {
            for p in &mut st.points {
                let (vx, vy) = eval_v(p.x, p.y);
                p.x = (p.x + vx).clamp(1.0, max_coord);
                p.y = (p.y + vy).clamp(1.0, max_coord);
            }
        }
        let knot_deltas: Vec<(f32, f32)> = knots.iter().map(|k| eval_v(k[0], k[1])).collect();
        for (k, (vx, vy)) in knots.iter_mut().zip(knot_deltas) {
            k[0] = (k[0] + vx).clamp(1.0, max_coord);
            k[1] = (k[1] + vy).clamp(1.0, max_coord);
        }
    }
}

/// 仿射微调单字整体偏移、缩放与微旋转。
fn apply_char_affine_rot(
    base: &[PlannedStroke],
    tx: f32,
    ty: f32,
    sx: f32,
    sy: f32,
    rot_deg: f32,
    work_size: f32,
) -> Vec<PlannedStroke> {
    let mid = work_size * 0.5;
    let (sin_r, cos_r) = rot_deg.to_radians().sin_cos();
    base.iter()
        .map(|st| {
            let mut s = st.clone();
            s.brush_size_px = (s.brush_size_px * ((sx + sy) * 0.5)).clamp(1.4, 64.0);
            for pt in &mut s.points {
                let rx = (pt.x - mid) * sx;
                let ry = (pt.y - mid) * sy;
                let nx = rx * cos_r - ry * sin_r;
                let ny = rx * sin_r + ry * cos_r;
                pt.x = (mid + nx + tx).clamp(1.0, work_size - 2.0);
                pt.y = (mid + ny + ty).clamp(1.0, work_size - 2.0);
            }
            s
        })
        .collect()
}

/// 在增量代理画布上对单根笔画 `si` 执行全方位精修（刚性平移 + 旋转 + 笔宽 + 端头 + 7 节点样条）。
fn optimize_single_stroke_incremental(
    cur_strokes: &mut [PlannedStroke],
    surr: &mut IncrementalSurrogate<'_>,
    si: usize,
    passes: usize,
    work_size: f32,
    do_rigid: bool,
    allow_large_jump: bool,
) -> usize {
    let mut iters = 0usize;
    let ws = surr.field.size;
    surr.prepare_bg_excluding(si);

    let mut patch_scratch = StrokePatch::default();
    let mut cand_scratch = cur_strokes[si].clone();
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn eval_and_commit_cand(
        cand: &mut PlannedStroke,
        reg: f32,
        min_improve: f32,
        cur_st: &mut PlannedStroke,
        surr: &mut IncrementalSurrogate<'_>,
        si: usize,
        ws: usize,
        patch_scratch: &mut StrokePatch,
        iters: &mut usize,
    ) -> bool {
        rasterize_stroke_surrogate_into(cand, surr.size_scale, surr.ink_density, ws, patch_scratch);
        let cur_l = surr.current_loss();
        let (nl, l1, inter, uni, dpen) = surr.eval_patch_delta(si, patch_scratch, reg);
        *iters += 1;
        if nl + min_improve < cur_l {
            std::mem::swap(cur_st, cand);
            std::mem::swap(&mut surr.patches[si], patch_scratch);
            surr.l1_sum = l1;
            surr.inter_sum = inter;
            surr.uni_sum = uni;
            surr.dist_pen_sum = dpen;
            true
        } else {
            false
        }
    }

    if do_rigid {
        // 1) 刚性平移（大步滑入墨脊，先验拓扑限制最大单步以防跨缝跳到相邻平行横画）
        let shifts: &[f32] = if allow_large_jump {
            &[8.5f32, 3.8, 1.5]
        } else {
            &[3.8f32, 1.5]
        };
        for &shift in shifts {
            for axis in 0..2 {
                let mut improved_pos = false;
                for &sign in &[1.0f32, -1.0] {
                    if sign < 0.0 && improved_pos {
                        continue;
                    }
                    let (sdx, sdy) = if axis == 0 {
                        (shift * sign, 0.0)
                    } else {
                        (0.0, shift * sign)
                    };
                    let mut cand = cur_strokes[si].clone();
                    for pt in &mut cand.points {
                        pt.x = (pt.x + sdx).clamp(1.0, work_size - 2.0);
                        pt.y = (pt.y + sdy).clamp(1.0, work_size - 2.0);
                    }
                    if eval_and_commit_cand(
                        &mut cand,
                        0.0002,
                        1.5e-4,
                        &mut cur_strokes[si],
                        surr,
                        si,
                        ws,
                        &mut patch_scratch,
                        &mut iters,
                    ) && sign > 0.0
                    {
                        improved_pos = true;
                    }
                }
            }
        }
        // 2) 单笔微旋转
        for &ang in &[9.0f32, 3.5] {
            let mut improved_pos = false;
            for &sign in &[1.0f32, -1.0] {
                if sign < 0.0 && improved_pos {
                    continue;
                }
                let mut cand =
                    rotate_stroke_around_centroid(&cur_strokes[si], ang * sign, work_size);
                if eval_and_commit_cand(
                    &mut cand,
                    0.0002,
                    1.5e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && sign > 0.0
                {
                    improved_pos = true;
                }
            }
        }
        // 3) 单笔基础笔宽倍率
        for &(up, dn) in &[(1.28f32, 0.78f32), (1.12, 0.89)] {
            let mut cand_up = cur_strokes[si].clone();
            cand_up.brush_size_px = (cand_up.brush_size_px * up).clamp(1.4, 52.0);
            if !eval_and_commit_cand(
                &mut cand_up,
                0.0002,
                1.5e-4,
                &mut cur_strokes[si],
                surr,
                si,
                ws,
                &mut patch_scratch,
                &mut iters,
            ) {
                let mut cand_dn = cur_strokes[si].clone();
                cand_dn.brush_size_px = (cand_dn.brush_size_px * dn).clamp(1.4, 52.0);
                eval_and_commit_cand(
                    &mut cand_dn,
                    0.0002,
                    1.5e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                );
            }
        }
    }

    // 4) 端头切线延伸/收缩 + 7 节点光滑样条（位置 + 逐点压感粗细）
    for pass in 0..passes {
        let decay = 0.54f32.powi(pass as i32);
        let step_xy = (5.0 * decay).max(0.75);
        let step_p = (0.24 * decay).max(0.06);
        let step_ext = (4.2 * decay).max(0.8);

        // 起笔与收笔端头延伸/收缩
        for &at_end in &[false, true] {
            let mut improved_pos = false;
            for &sign in &[1.0f32, -1.0] {
                if sign < 0.0 && improved_pos {
                    continue;
                }
                let mut cand =
                    extend_stroke_end(&cur_strokes[si], at_end, step_ext * sign, work_size);
                if eval_and_commit_cand(
                    &mut cand,
                    0.0002,
                    1.2e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && sign > 0.0
                {
                    improved_pos = true;
                }
            }
        }

        let knots: &[usize] = if pass == 0 {
            &[0, 3, 6]
        } else {
            &[0, 1, 2, 3, 4, 5, 6]
        };
        for &k in knots {
            // X 轴（带反向跳过，零堆分配原地复用）
            let mut imp_x = false;
            for &sign in &[1.0f32, -1.0] {
                if sign < 0.0 && imp_x {
                    continue;
                }
                apply_stroke_knot7_single_into(
                    &cur_strokes[si],
                    k,
                    step_xy * sign,
                    0.0,
                    1.0,
                    work_size,
                    &mut cand_scratch,
                );
                let reg = step_xy * 0.00025;
                if eval_and_commit_cand(
                    &mut cand_scratch,
                    reg,
                    1.0e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && sign > 0.0
                {
                    imp_x = true;
                }
            }
            // Y 轴（带反向跳过，零堆分配原地复用）
            let mut imp_y = false;
            for &sign in &[1.0f32, -1.0] {
                if sign < 0.0 && imp_y {
                    continue;
                }
                apply_stroke_knot7_single_into(
                    &cur_strokes[si],
                    k,
                    0.0,
                    step_xy * sign,
                    1.0,
                    work_size,
                    &mut cand_scratch,
                );
                let reg = step_xy * 0.00025;
                if eval_and_commit_cand(
                    &mut cand_scratch,
                    reg,
                    1.0e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && sign > 0.0
                {
                    imp_y = true;
                }
            }
            // 局部压感/粗细（带反向跳过，零堆分配原地复用）
            let mut imp_p = false;
            for &pm_v in &[1.0 + step_p, (1.0 - step_p).max(0.50)] {
                if pm_v < 1.0 && imp_p {
                    continue;
                }
                apply_stroke_knot7_single_into(
                    &cur_strokes[si],
                    k,
                    0.0,
                    0.0,
                    pm_v,
                    work_size,
                    &mut cand_scratch,
                );
                let reg = (pm_v - 1.0).abs() * 0.0005;
                if eval_and_commit_cand(
                    &mut cand_scratch,
                    reg,
                    1.0e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && pm_v > 1.0
                {
                    imp_p = true;
                }
            }
        }
    }
    // 5) 长折笔/大弧线自适应 11 节点局部精修（仅对弯曲/转折长笔启用 + 活跃节点二次聚焦，避免直笔无效评估）
    if !do_rigid && cur_strokes[si].points.len() >= 9 {
        let pts = &cur_strokes[si].points;
        let arc_len: f32 = pts
            .windows(2)
            .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
            .sum();
        if arc_len >= 62.0 {
            let chord = (pts[pts.len() - 1].x - pts[0].x).hypot(pts[pts.len() - 1].y - pts[0].y);
            let mut has_bend = chord < 1.0 || (arc_len / chord) >= 1.07;
            if !has_bend {
                for w in pts.windows(3) {
                    let v0x = w[1].x - w[0].x;
                    let v0y = w[1].y - w[0].y;
                    let v1x = w[2].x - w[1].x;
                    let v1y = w[2].y - w[1].y;
                    let l0 = v0x.hypot(v0y);
                    let l1 = v1x.hypot(v1y);
                    if l0 > 1e-3 && l1 > 1e-3 && (v0x * v1x + v0y * v1y) / (l0 * l1) < 0.86 {
                        has_bend = true;
                        break;
                    }
                }
            }
            if has_bend {
                let mut active = [false; 11];
                for (pass_idx, &step_xy) in [2.5f32, 1.15f32].iter().enumerate() {
                    let reg = step_xy * 0.0002;
                    for k in 1..11usize {
                        if pass_idx > 0 && !active[k] {
                            continue;
                        }
                        let mut moved = false;
                        let mut imp_x = false;
                        for &sign in &[1.0f32, -1.0] {
                            if sign < 0.0 && imp_x {
                                continue;
                            }
                            apply_stroke_knot11_single_into(
                                &cur_strokes[si],
                                k,
                                step_xy * sign,
                                0.0,
                                work_size,
                                &mut cand_scratch,
                            );
                            if eval_and_commit_cand(
                                &mut cand_scratch,
                                reg,
                                9.0e-5,
                                &mut cur_strokes[si],
                                surr,
                                si,
                                ws,
                                &mut patch_scratch,
                                &mut iters,
                            ) {
                                moved = true;
                                if sign > 0.0 {
                                    imp_x = true;
                                }
                            }
                        }
                        let mut imp_y = false;
                        for &sign in &[1.0f32, -1.0] {
                            if sign < 0.0 && imp_y {
                                continue;
                            }
                            apply_stroke_knot11_single_into(
                                &cur_strokes[si],
                                k,
                                0.0,
                                step_xy * sign,
                                work_size,
                                &mut cand_scratch,
                            );
                            if eval_and_commit_cand(
                                &mut cand_scratch,
                                reg,
                                9.0e-5,
                                &mut cur_strokes[si],
                                surr,
                                si,
                                ws,
                                &mut patch_scratch,
                                &mut iters,
                            ) {
                                moved = true;
                                if sign > 0.0 {
                                    imp_y = true;
                                }
                            }
                        }
                        if pass_idx == 0 && moved {
                            active[k] = true;
                            if k > 1 {
                                active[k - 1] = true;
                            }
                            if k + 1 < 11 {
                                active[k + 1] = true;
                            }
                        }
                    }
                }
            }
        }
    }
    iters
}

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

    let plate = preprocess_calligraphy_plate(rgba, width, height);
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
            segment_plate_characters(&plate, &cfg.layout_mode, chars.len())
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
        target_ink: Vec<f32>,
        field: TargetField,
        stats: InkImageStats,
        strokes: Vec<PlannedStroke>,
        prior_strokes: Vec<PlannedStroke>,
    }

    let probe_mat = FittedMaterialParams::default();
    let build_warm_char = |(idx, &ch): (usize, &char)| -> WarmChar {
        let crop = crops[idx.min(crops.len() - 1)];
        let (target_ink, target_rgba) = crop_and_resample_ink(&plate, crop, work_size);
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
        let field = TargetField::new(&target_ink, ws);
        {
            let before_surr = IncrementalSurrogate::new(&field, &strokes, 1.0, 0.88);
            let before_iou =
                evaluate_fit_loss(&before_surr.compose_all(), &target_ink, stats, ws, 0.0).soft_iou;
            let mut aligned = strokes.clone();
            coherent_nonrigid_prealign(&mut aligned, &field, &target_ink, ws);
            let after_surr = IncrementalSurrogate::new(&field, &aligned, 1.0, 0.88);
            let after_iou =
                evaluate_fit_loss(&after_surr.compose_all(), &target_ink, stats, ws, 0.0).soft_iou;
            if after_iou >= before_iou {
                strokes = aligned;
            }
        }
        let prior_strokes = strokes.clone();
        let mut topology_source = "skeleton_prior".to_string();

        // 使用极速代理光栅化完成双拓扑初筛，书体感知覆盖阈值（草书优先中轴，正书优先保留标准笔顺）
        let prior_surr = IncrementalSurrogate::new(&field, &strokes, 1.0, 0.88);
        let prior_ink = prior_surr.compose_all();
        let prior_m = evaluate_fit_loss(&prior_ink, &target_ink, stats, ws, 0.0);
        let iou_margin = if cfg.script == "caoshu" { 0.04 } else { 0.22 };
        if cfg.script == "caoshu" || prior_m.soft_iou < 0.24 || strokes.is_empty() {
            let medial_cap = max_strokes_for_script(&cfg.script, prior_strokes.len());
            // 先保留充足原始段供 purify_extracted_strokes 共线缝合，缝合完成后再按书体先验上限截断
            let trace_cap = (medial_cap + 8).min(22);
            let mut medial = extract_strokes_from_ink_skeleton(
                &target_ink,
                ws,
                trace_cap,
                cfg.script == "caoshu",
            );
            // 截断前先做先验引导断笔桥接，避免碑刻风化断口浪费笔画名额
            let _ = bridge_broken_strokes_by_prior(
                &mut medial,
                &prior_strokes,
                &cfg.script,
                work_size as f32,
            );
            if medial.len() > medial_cap {
                medial.truncate(medial_cap);
            }
            if !medial.is_empty() {
                let med_surr = IncrementalSurrogate::new(&field, &medial, 1.0, 0.88);
                let med_ink = med_surr.compose_all();
                let med_m = evaluate_fit_loss(&med_ink, &target_ink, stats, ws, 0.0);
                if med_m.soft_iou > prior_m.soft_iou + iou_margin || strokes.is_empty() {
                    strokes = medial;
                    topology_source = "ink_medial_axis".to_string();
                }
            }
        }

        WarmChar {
            ch,
            topology_source,
            crop,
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
        let ink_density = (wc.stats.mean_ink * 1.12).clamp(0.35, 0.96);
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
                            0.0085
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

        // 4b) 补笔后并轨冗余剪枝：若新补齐的完整笔画已覆盖原有错位/塌缩碎笔，则清理多余重笔以保持标准笔数
        if added_residual > 0 && cur_strokes.len() > 2 {
            let is_reg = matches!(
                cfg.script.as_str(),
                "kaishu" | "lishu" | "zhuanshu" | "weibei"
            );
            let empty_patch = StrokePatch::default();
            let mut si = cur_strokes.len();
            while si > 0 && cur_strokes.len() > 2 {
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
                    && nl <= cur_l + 0.009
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
                    (cov * 100 >= pts_n * 55 && nl <= cur_l + 0.0045)
                        || (cov * 100 >= pts_n * 70 && nl <= cur_l + 0.009)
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
        if cfg.script != "caoshu" && !wc.prior_strokes.is_empty() && cur_strokes.len() >= 2 {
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

        FittedCharResult {
            ch: wc.ch.to_string(),
            topology_source: wc.topology_source.clone(),
            crop_box: wc.crop,
            source_to_work: SourceToWorkAffine::from_crop(wc.crop, work_size),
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

/// 从高置信度拟合单字（`topology_source == "skeleton_prior"` 且 `soft_iou >= 0.72`）中
/// 按 `component_slot < 3` 分组收割子字偏旁/部件原型，按 `(slot, structure_kind, stroke_kinds)` 去重择优。
pub fn harvest_radical_prototypes(
    fitted_chars: &[FittedCharResult],
) -> Vec<HarvestedRadicalPrototype> {
    let mut best_by_key: Vec<HarvestedRadicalPrototype> = Vec::new();

    for fc in fitted_chars {
        if fc.topology_source != "skeleton_prior" || fc.final_metrics.soft_iou < 0.72 {
            continue;
        }
        let mut cx0 = f32::INFINITY;
        let mut cy0 = f32::INFINITY;
        let mut cx1 = f32::NEG_INFINITY;
        let mut cy1 = f32::NEG_INFINITY;
        for st in &fc.strokes {
            for pt in &st.points {
                cx0 = cx0.min(pt.x);
                cy0 = cy0.min(pt.y);
                cx1 = cx1.max(pt.x);
                cy1 = cy1.max(pt.y);
            }
        }
        let char_w = (cx1 - cx0).max(1.0);
        let char_h = (cy1 - cy0).max(1.0);
        // 计算该字有效笔宽中位数，用于归一化偏旁内各笔的相对轻重比例
        let eff_stroke_width = |st: &PlannedStroke| -> f32 {
            let mut sum = 0.0f32;
            let mut cnt = 0usize;
            for pt in &st.points {
                if let (Some(wl), Some(wr)) = (pt.width_left, pt.width_right) {
                    sum += wl + wr;
                    cnt += 1;
                }
            }
            if cnt > 0 {
                (sum / cnt as f32).max(1.0)
            } else {
                st.brush_size_px.max(1.0)
            }
        };
        let mut char_widths: Vec<f32> = fc.strokes.iter().map(eff_stroke_width).collect();
        char_widths.sort_by(|a, b| a.total_cmp(b));
        let char_med_w = if char_widths.is_empty() {
            8.0
        } else {
            char_widths[char_widths.len() / 2].max(1.0)
        };
        let Some(ch) = fc.ch.chars().next() else {
            continue;
        };
        let structure_kind = lookup_hanzi_record(ch)
            .map(|r| r.structure_kind)
            .unwrap_or(StructureKind::Atomic);

        for slot in 0u8..3u8 {
            let group: Vec<&PlannedStroke> = fc
                .strokes
                .iter()
                .filter(|st| st.component_slot == slot && st.points.len() >= 2)
                .collect();
            if group.len() < 2 {
                continue;
            }
            let mut rx0 = f32::INFINITY;
            let mut ry0 = f32::INFINITY;
            let mut rx1 = f32::NEG_INFINITY;
            let mut ry1 = f32::NEG_INFINITY;
            for st in &group {
                for pt in &st.points {
                    rx0 = rx0.min(pt.x);
                    ry0 = ry0.min(pt.y);
                    rx1 = rx1.max(pt.x);
                    ry1 = ry1.max(pt.y);
                }
            }
            let rw = rx1 - rx0;
            let rh = ry1 - ry0;
            if rw < 4.0 || rh < 4.0 {
                continue;
            }
            // 顶层主部件面积门禁（借鉴宣和瘦金 V28.1 depth==1 原则）：过滤嵌套过小/挤压子部件，防止污染偏旁库
            if (rw * rh) < (char_w * char_h) * 0.035 && rw < char_w * 0.18 && rh < char_h * 0.28 {
                continue;
            }
            let is_dense_roof = structure_kind == StructureKind::TopBottom
                && slot == 0
                && group.len() >= 4
                && (rh / rw.max(1.0)) < 0.38;

            let mut stroke_kinds = Vec::with_capacity(group.len());
            let mut strokes_norm = Vec::with_capacity(group.len());
            let mut entry_styles = Vec::with_capacity(group.len());
            let mut exit_styles = Vec::with_capacity(group.len());
            let mut stroke_width_ratios = Vec::with_capacity(group.len());
            let mut tilt_sum = 0.0f32;
            let mut tilt_cnt = 0usize;

            for st in &group {
                stroke_kinds.push(st.kind);
                entry_styles.push(st.entry_style.clone());
                exit_styles.push(st.exit_style.clone());
                let max_wr = if is_dense_roof { 1.02 } else { 1.55 };
                let w_ratio = (eff_stroke_width(st) / char_med_w).clamp(0.65, max_wr);
                stroke_width_ratios.push((w_ratio * 1000.0).round() / 1000.0);

                if st.kind == StrokeKind::Heng {
                    let p0 = &st.points[0];
                    let p1 = &st.points[st.points.len() - 1];
                    let dx = p1.x - p0.x;
                    let dy = p1.y - p0.y;
                    if dx.abs() > 2.0 {
                        let deg = (-dy).atan2(dx.abs()).to_degrees().clamp(-25.0, 25.0);
                        tilt_sum += deg;
                        tilt_cnt += 1;
                    }
                }

                // 均匀下采样至最多 9 点并归一化到部件局部包围盒 [0, 1] x [0, 1]
                let n_src = st.points.len();
                let n_out = n_src.min(9);
                let mut norm_pts = Vec::with_capacity(n_out);
                for k in 0..n_out {
                    let idx = if n_out <= 1 {
                        0
                    } else {
                        ((k * (n_src - 1)) + (n_out - 1) / 2) / (n_out - 1)
                    };
                    let pt = &st.points[idx.min(n_src - 1)];
                    norm_pts.push([
                        ((pt.x - rx0) / rw).clamp(0.0, 1.0),
                        ((pt.y - ry0) / rh).clamp(0.0, 1.0),
                    ]);
                }
                strokes_norm.push(norm_pts);
            }

            let proto = HarvestedRadicalPrototype {
                source_char: ch,
                component_slot: slot,
                structure_kind,
                stroke_kinds,
                strokes_norm,
                entry_styles,
                exit_styles,
                stroke_width_ratios,
                aspect_ratio: ((rh / rw.max(1.0)).clamp(0.20, 5.0) * 1000.0).round() / 1000.0,
                mean_heng_tilt_deg: if tilt_cnt > 0 {
                    ((tilt_sum / tilt_cnt as f32) * 100.0).round() / 100.0
                } else {
                    0.0
                },
                width_ratio: ((rw / char_w).clamp(0.10, 1.0) * 1000.0).round() / 1000.0,
                source_iou: (fc.final_metrics.soft_iou * 10000.0).round() / 10000.0,
            };

            if let Some(existing) = best_by_key.iter_mut().find(|e| {
                e.component_slot == proto.component_slot
                    && e.structure_kind == proto.structure_kind
                    && e.stroke_kinds == proto.stroke_kinds
            }) {
                if proto.source_iou > existing.source_iou {
                    *existing = proto;
                }
            } else {
                best_by_key.push(proto);
            }
        }
    }

    best_by_key.sort_by(|a, b| {
        a.component_slot
            .cmp(&b.component_slot)
            .then_with(|| a.source_char.cmp(&b.source_char))
    });
    best_by_key
}

/// 合并多幅同书家碑帖拟合收割的子字偏旁原型库，按 `(slot, structure_kind, stroke_kinds)` 保留最高 IoU 原型。
pub fn merge_harvested_radicals(
    libraries: &[&[HarvestedRadicalPrototype]],
) -> Vec<HarvestedRadicalPrototype> {
    let mut merged: Vec<HarvestedRadicalPrototype> = Vec::new();
    for lib in libraries {
        for proto in *lib {
            if let Some(existing) = merged.iter_mut().find(|e| {
                e.component_slot == proto.component_slot
                    && e.structure_kind == proto.structure_kind
                    && e.stroke_kinds == proto.stroke_kinds
            }) {
                if proto.source_iou > existing.source_iou {
                    *existing = proto.clone();
                }
            } else {
                merged.push(proto.clone());
            }
        }
    }
    merged.sort_by(|a, b| {
        a.component_slot
            .cmp(&b.component_slot)
            .then_with(|| a.source_char.cmp(&b.source_char))
    });
    merged
}

/// 多页/多幅同书家碑帖逆向分析聚合出的完整字体风格包（可直接驱动整篇未见新字生成）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergedFontProfile {
    pub script: String,
    pub plate_count: usize,
    pub total_chars: usize,
    pub mean_soft_iou: f32,
    pub dna: MasterStyleDNA,
    pub material_rig: MaterialRig,
    pub harvested_radicals: Vec<HarvestedRadicalPrototype>,
}

/// 将多幅同书家碑帖的 `FitPlateResult` 按 IoU×字数加权聚合为统一字体风格包，
/// 连续结字/笔法/材料参数加权平均，离散笔法属性按权重投票，子字偏旁库自动去重择优合并。
pub fn merge_fit_plate_results(plates: &[&FitPlateResult]) -> Option<MergedFontProfile> {
    if plates.is_empty() {
        return None;
    }
    let best_plate = *plates
        .iter()
        .max_by(|a, b| a.mean_final_iou.total_cmp(&b.mean_final_iou))?;
    let mut dna = best_plate.extracted_dna.clone();
    let mut rig = best_plate.extracted_material_rig.clone();

    let mut w_total = 0.0f32;
    let mut total_chars = 0usize;
    let mut iou_sum = 0.0f32;
    let mut heng_w = 0.0f32;
    let mut shu_w = 0.0f32;
    let mut heng_tilt = 0.0f32;
    let mut aspect = 0.0f32;
    let mut lr_bal = 0.0f32;
    let mut palace = 0.0f32;
    let mut slant = 0.0f32;
    let mut cg_y = 0.0f32;
    let mut press_amp = 0.0f32;
    let mut water = 0.0f32;
    let mut tip_ink = 0.0f32;
    let mut belly_ink = 0.0f32;

    let mut brush_votes: Vec<(String, f32)> = Vec::new();
    let mut edge_votes: Vec<(String, f32)> = Vec::new();
    let mut corner_votes: Vec<(String, f32)> = Vec::new();
    let add_vote = |votes: &mut Vec<(String, f32)>, key: &str, w: f32| {
        if let Some((_, acc)) = votes.iter_mut().find(|(k, _)| k == key) {
            *acc += w;
        } else {
            votes.push((key.to_string(), w));
        }
    };

    let mut rad_slices: Vec<&[HarvestedRadicalPrototype]> = Vec::with_capacity(plates.len());
    for p in plates {
        let n_c = p.characters.len().max(1);
        let w = (n_c as f32) * p.mean_final_iou.clamp(0.20, 1.0);
        w_total += w;
        total_chars += p.characters.len();
        iou_sum += p.mean_final_iou * n_c as f32;

        heng_w += p.extracted_dna.stroke_metrics.heng_weight * w;
        shu_w += p.extracted_dna.stroke_metrics.shu_weight * w;
        heng_tilt += p.extracted_dna.stroke_metrics.heng_tilt_deg * w;
        aspect += p.extracted_dna.structure.aspect_ratio * w;
        lr_bal += p.extracted_dna.structure.lr_balance * w;
        palace += p.extracted_dna.temperament.palace_tension * w;
        slant += p.extracted_dna.temperament.axis_slant_deg * w;
        cg_y += p.extracted_dna.temperament.center_of_gravity_y * w;
        press_amp += p.extracted_dna.brushwork.press_lift_amp * w;

        water += p.extracted_material_rig.water_load * w;
        tip_ink += p.extracted_material_rig.tip_ink * w;
        belly_ink += p.extracted_material_rig.belly_ink * w;

        add_vote(&mut brush_votes, &p.extracted_material_rig.brush_name, w);
        add_vote(&mut edge_votes, &p.extracted_dna.brushwork.default_edge, w);
        add_vote(
            &mut corner_votes,
            &p.extracted_dna.brushwork.corner_style,
            w,
        );
        rad_slices.push(&p.harvested_radicals);
    }

    let inv_w = 1.0 / w_total.max(1e-4);
    dna.stroke_metrics.heng_weight = (heng_w * inv_w).clamp(0.55, 1.45);
    dna.stroke_metrics.shu_weight = (shu_w * inv_w).clamp(0.65, 1.55);
    dna.stroke_metrics.heng_tilt_deg = (heng_tilt * inv_w).clamp(-4.0, 16.0);
    dna.structure.aspect_ratio = (aspect * inv_w).clamp(0.66, 1.38);
    dna.structure.lr_balance = (lr_bal * inv_w).clamp(-0.35, 0.45);
    dna.temperament.palace_tension = (palace * inv_w).clamp(-0.95, 0.95);
    dna.temperament.axis_slant_deg = (slant * inv_w).clamp(-10.0, 10.0);
    dna.temperament.center_of_gravity_y = (cg_y * inv_w).clamp(0.38, 0.60);
    dna.brushwork.press_lift_amp = (press_amp * inv_w).clamp(0.22, 0.95);

    if let Some((best_edge, _)) = edge_votes.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
        dna.brushwork.default_edge = best_edge.clone();
    }
    if let Some((best_corner, _)) = corner_votes.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
        dna.brushwork.corner_style = best_corner.clone();
    }

    rig.water_load = (water * inv_w).clamp(0.08, 0.92);
    rig.tip_ink = (tip_ink * inv_w).clamp(0.18, 1.0);
    rig.belly_ink = (belly_ink * inv_w).clamp(0.14, 0.96);
    if let Some((best_brush, _)) = brush_votes.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
        rig.brush_name = best_brush.clone();
    }

    let harvested_radicals = merge_harvested_radicals(&rad_slices);
    let mean_soft_iou = iou_sum / total_chars.max(1) as f32;
    Some(MergedFontProfile {
        script: best_plate.script.clone(),
        plate_count: plates.len(),
        total_chars,
        mean_soft_iou,
        dna,
        material_rig: rig,
        harvested_radicals,
    })
}

/// 生成四列视觉对比图 RGBA（每行一个字：`[真迹原图 | 骨架热启动 | 迭代拟合结果 | 像素误差热力图]`）。
pub fn render_fit_comparison_sheet(res: &FitPlateResult) -> (u32, u32, Vec<u8>) {
    let cell = res.work_size_px.max(64) as usize;
    let gap = 8usize;
    let cols = 4usize;
    let rows = res.characters.len().max(1);
    let out_w = cols * cell + (cols + 1) * gap;
    let out_h = rows * cell + (rows + 1) * gap;
    let mut rgba = vec![235u8; out_w * out_h * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 236;
        px[1] = 231;
        px[2] = 219;
        px[3] = 255;
    }

    let blit_ink = |dst: &mut [u8], src: &[f32], ox: usize, oy: usize| {
        if src.len() < cell * cell {
            return;
        }
        for y in 0..cell {
            for x in 0..cell {
                let v = src[y * cell + x].clamp(0.0, 1.0);
                let r = (246.0 * (1.0 - v) + 14.0 * v).clamp(0.0, 255.0) as u8;
                let g = (241.0 * (1.0 - v) + 12.0 * v).clamp(0.0, 255.0) as u8;
                let b = (229.0 * (1.0 - v) + 10.0 * v).clamp(0.0, 255.0) as u8;
                let o = ((oy + y) * out_w + (ox + x)) * 4;
                dst[o] = r;
                dst[o + 1] = g;
                dst[o + 2] = b;
                dst[o + 3] = 255;
            }
        }
    };

    for (ri, ch) in res.characters.iter().enumerate() {
        let oy = gap + ri * (cell + gap);
        blit_ink(&mut rgba, &ch.target_work_ink, gap, oy);
        blit_ink(&mut rgba, &ch.warm_work_ink, gap + (cell + gap), oy);
        blit_ink(&mut rgba, &ch.final_work_ink, gap + 2 * (cell + gap), oy);

        let ox = gap + 3 * (cell + gap);
        if ch.target_work_ink.len() >= cell * cell && ch.final_work_ink.len() >= cell * cell {
            for y in 0..cell {
                for x in 0..cell {
                    let t = ch.target_work_ink[y * cell + x];
                    let p = ch.final_work_ink[y * cell + x];
                    let diff = p - t;
                    let (r, g, b) = if diff.abs() < 0.06 {
                        let base = (246.0 - t * 170.0).clamp(40.0, 246.0) as u8;
                        (base, base, base)
                    } else if diff > 0.0 {
                        let s = (diff * 2.2).clamp(0.0, 1.0);
                        (235, (210.0 * (1.0 - s)) as u8, (200.0 * (1.0 - s)) as u8)
                    } else {
                        let s = ((-diff) * 2.2).clamp(0.0, 1.0);
                        ((200.0 * (1.0 - s)) as u8, (210.0 * (1.0 - s)) as u8, 235)
                    };
                    let o = ((oy + y) * out_w + (ox + x)) * 4;
                    rgba[o] = r;
                    rgba[o + 1] = g;
                    rgba[o + 2] = b;
                    rgba[o + 3] = 255;
                }
            }
        }
    }

    (out_w as u32, out_h as u32, rgba)
}

#[cfg(test)]
mod broken_bridge_tests {
    use super::*;

    fn mk_pt(x: f32, y: f32, t: f32) -> PlannedStrokePoint {
        PlannedStrokePoint {
            x,
            y,
            z: 0.0,
            pressure: 0.72,
            speed_px_s: 120.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
            dwell_ms: 0.0,
            time_ms: t,
            roll_deg: 0.0,
            width_scale: None,
            width_left: None,
            width_right: None,
            nib_angle_deg: None,
            nib_ar: None,
            tilt_angle_deg: None,
        }
    }

    fn mk_stroke(pts: Vec<PlannedStrokePoint>) -> PlannedStroke {
        let mut st = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "一".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters[0]
            .strokes[0]
            .clone();
        st.brush_size_px = 8.0;
        st.points = pts;
        st
    }

    #[test]
    fn bridge_broken_strokes_merges_split_segments_on_same_prior() {
        let prior = vec![mk_stroke(vec![
            mk_pt(20.0, 64.0, 0.0),
            mk_pt(64.0, 64.0, 20.0),
            mk_pt(108.0, 64.0, 40.0),
        ])];
        // 模拟风化断口把一根横画劈成左右两段（右段还带反向）
        let mut strokes = vec![
            mk_stroke(vec![
                mk_pt(22.0, 63.5, 0.0),
                mk_pt(40.0, 64.2, 10.0),
                mk_pt(54.0, 64.0, 20.0),
            ]),
            mk_stroke(vec![
                mk_pt(106.0, 64.3, 30.0),
                mk_pt(88.0, 63.8, 40.0),
                mk_pt(70.0, 64.1, 50.0),
            ]),
        ];
        let merged = bridge_broken_strokes_by_prior(&mut strokes, &prior, "kaishu", 128.0);
        assert_eq!(merged, 1, "expected 1 broken-stroke merge");
        assert_eq!(strokes.len(), 1, "two split halves should become 1 stroke");
        let pts = &strokes[0].points;
        assert!(pts.first().unwrap().x < 30.0);
        assert!(pts.last().unwrap().x > 100.0);
    }

    #[test]
    fn multi_col_vertical_rubbing_segments_uneven_stone_cleanly() {
        let (w, h) = (280usize, 280usize);
        let mut rgba = vec![255u8; w * h * 4];
        // Uneven dark stone gradient (30..74) with 2 columns x 2 bright carved blocks + bottom-left red seal
        for y in 0..h {
            for x in 0..w {
                let off = (y * w + x) * 4;
                let stone =
                    (30.0 + (x as f32 / w as f32) * 26.0 + (y as f32 / h as f32) * 18.0) as u8;
                rgba[off] = stone;
                rgba[off + 1] = stone;
                rgba[off + 2] = stone.saturating_sub(2);
                rgba[off + 3] = 255;
            }
        }
        // 4 sparse carved character strokes in 2 columns (right col: x=175..245, left col: x=45..115)
        for &(bx, by) in &[(175usize, 35usize), (175, 160), (45, 35), (45, 160)] {
            for dy in 0..76 {
                for dx in 0..64 {
                    if dy < 6 || (35..40).contains(&dy) || !(6..=57).contains(&dx) {
                        let off = ((by + dy) * w + (bx + dx)) * 4;
                        rgba[off] = 232;
                        rgba[off + 1] = 232;
                        rgba[off + 2] = 228;
                    }
                }
            }
        }
        // Red seal in bottom-left margin
        for y in 248..272 {
            for x in 8..32 {
                let off = (y * w + x) * 4;
                rgba[off] = 200;
                rgba[off + 1] = 32;
                rgba[off + 2] = 28;
            }
        }
        let plate = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        assert!(plate.is_rubbing_inverted);
        assert!(plate.seal_pixels_removed >= 400);
        // Bottom-right illuminated blank stone must not leak as false ink
        let mut corner_ink = 0.0f32;
        for y in 250..278 {
            for x in 250..278 {
                corner_ink += plate.ink_map[y * w + x];
            }
        }
        assert!(
            corner_ink / (28.0 * 28.0) < 0.02,
            "illuminated dark stone corner leaked as ink: {}",
            corner_ink / (28.0 * 28.0)
        );
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 4);
        assert_eq!(
            boxes.len(),
            4,
            "expected 4 char boxes across 2 columns, got {:?}",
            boxes
        );
        assert_eq!(boxes[0].col, 0);
        assert_eq!(boxes[1].col, 0);
        assert_eq!(boxes[2].col, 1);
        assert_eq!(boxes[3].col, 1);
        for b in &boxes {
            assert!(b.w < 150 && b.h < 150, "box over-expanded: {:?}", b);
        }
    }

    #[test]
    fn horizontal_multi_row_ltr_and_rtl_dp_segmentation() {
        let (w, h) = (360usize, 240usize);
        let mut rgba = vec![240u8; w * h * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 240;
            px[1] = 234;
            px[2] = 220;
            px[3] = 255;
        }
        let stamp_box = |buf: &mut [u8], x0: usize, y0: usize, bw: usize, bh: usize| {
            for y in y0..(y0 + bh).min(h) {
                for x in x0..(x0 + bw).min(w) {
                    let o = (y * w + x) * 4;
                    buf[o] = 22;
                    buf[o + 1] = 20;
                    buf[o + 2] = 18;
                }
            }
        };
        stamp_box(&mut rgba, 40, 30, 60, 64);
        stamp_box(&mut rgba, 145, 30, 60, 64);
        stamp_box(&mut rgba, 205, 58, 45, 4);
        stamp_box(&mut rgba, 250, 30, 60, 64);
        stamp_box(&mut rgba, 40, 140, 60, 64);
        stamp_box(&mut rgba, 145, 140, 60, 64);
        stamp_box(&mut rgba, 250, 140, 60, 64);

        let plate = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        let ltr = segment_plate_characters(&plate, "horizontal_ltr", 6);
        assert_eq!(
            ltr.len(),
            6,
            "2x3 bridged horizontal_ltr should split into 6 boxes"
        );
        assert!(ltr[0].x < ltr[1].x && ltr[1].x < ltr[2].x);
        assert!(ltr[3].y > ltr[0].y && ltr[3].x < ltr[4].x && ltr[4].x < ltr[5].x);

        let rtl = segment_plate_characters(&plate, "horizontal_rtl", 6);
        assert_eq!(
            rtl.len(),
            6,
            "2x3 bridged horizontal_rtl should split into 6 boxes"
        );
        assert!(rtl[0].x > rtl[1].x && rtl[1].x > rtl[2].x);
        assert!(rtl[3].y > rtl[0].y && rtl[3].x > rtl[4].x && rtl[4].x > rtl[5].x);
    }

    #[test]
    fn uneven_vertical_columns_preserve_single_stroke_colophon() {
        let (w, h) = (360usize, 360usize);
        let mut rgba = vec![240u8; w * h * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 240;
            px[1] = 234;
            px[2] = 220;
            px[3] = 255;
        }
        let stamp_box = |buf: &mut [u8], x0: usize, y0: usize, bw: usize, bh: usize| {
            for y in y0..(y0 + bh).min(h) {
                for x in x0..(x0 + bw).min(w) {
                    let o = (y * w + x) * 4;
                    buf[o] = 20;
                    buf[o + 1] = 18;
                    buf[o + 2] = 16;
                }
            }
        };
        stamp_box(&mut rgba, 260, 30, 60, 72);
        stamp_box(&mut rgba, 260, 140, 60, 72);
        stamp_box(&mut rgba, 260, 250, 60, 72);
        stamp_box(&mut rgba, 150, 30, 60, 72);
        stamp_box(&mut rgba, 150, 140, 60, 72);
        stamp_box(&mut rgba, 40, 64, 62, 8);

        let plate = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 6);
        assert_eq!(
            boxes.len(),
            6,
            "3-2-1 uneven vertical scroll must preserve single-stroke colophon"
        );
        assert_eq!(boxes[0].col, 0);
        assert_eq!(boxes[2].col, 0);
        assert_eq!(boxes[3].col, 1);
        assert_eq!(boxes[4].col, 1);
        assert_eq!(boxes[5].col, 2);
        assert!(
            boxes[5].x < 80,
            "colophon '一' should be on the leftmost column"
        );
    }

    #[test]
    fn preprocess_suppresses_heavy_vignette_and_vertical_book_crease() {
        let (w, h) = (320usize, 360usize);
        let mut rgba = vec![255u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let nx = (x as f32 / w as f32 - 0.5) * 2.0;
                let ny = (y as f32 / h as f32 - 0.5) * 2.0;
                let vig = ((nx * nx + ny * ny) * 44.0).min(86.0);
                let dx_fold = (x as f32 - 160.0) / 14.0;
                let fold = 58.0 * (-dx_fold * dx_fold).exp();
                let drop = vig + fold;
                let o = (y * w + x) * 4;
                rgba[o] = (238.0 - drop).clamp(90.0, 245.0) as u8;
                rgba[o + 1] = (230.0 - drop).clamp(85.0, 240.0) as u8;
                rgba[o + 2] = (212.0 - drop).clamp(76.0, 225.0) as u8;
                rgba[o + 3] = 255;
            }
        }
        let stamp = |buf: &mut [u8], x0: usize, y0: usize, bw: usize, bh: usize| {
            for y in y0..(y0 + bh).min(h) {
                for x in x0..(x0 + bw).min(w) {
                    let o = (y * w + x) * 4;
                    buf[o] = 18;
                    buf[o + 1] = 16;
                    buf[o + 2] = 14;
                }
            }
        };
        for &cy in &[40usize, 150, 260] {
            stamp(&mut rgba, 215, cy, 56, 64);
            stamp(&mut rgba, 48, cy, 56, 64);
        }

        let plate = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        // 书缝中心（x=160）与四角暗区不得产生假墨列
        let mean_crease_ink: f32 =
            (0..h).map(|y| plate.ink_map[y * w + 160]).sum::<f32>() / h as f32;
        assert!(
            mean_crease_ink < 0.08,
            "vertical book-gutter fold crease leaked high mean ink: {mean_crease_ink:.4}"
        );
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 6);
        assert_eq!(
            boxes.len(),
            6,
            "2x3 scroll with crease and vignette should yield 6 boxes"
        );
        assert!(
            boxes.iter().all(|b| b.col <= 1),
            "crease must not become a fake 3rd column"
        );
    }

    #[test]
    fn deskew_recovers_ten_degree_tilted_two_column_scroll() {
        let (w, h) = (300usize, 520usize);
        let mut straight = vec![255u8; w * h * 4];
        for px in straight.chunks_exact_mut(4) {
            px[0] = 238;
            px[1] = 232;
            px[2] = 216;
            px[3] = 255;
        }
        let stamp = |buf: &mut [u8], x0: usize, y0: usize, bw: usize, bh: usize| {
            for y in y0..(y0 + bh).min(h) {
                for x in x0..(x0 + bw).min(w) {
                    let o = (y * w + x) * 4;
                    buf[o] = 18;
                    buf[o + 1] = 16;
                    buf[o + 2] = 14;
                }
            }
        };
        for &cy in &[55usize, 145, 235, 325, 415] {
            stamp(&mut straight, 172, cy, 50, 56);
            stamp(&mut straight, 82, cy, 50, 56);
        }
        // 旋转 +10° 使两列在原图 X 投影上完全叠合
        let rad = 10.0f32.to_radians();
        let (c, sn) = (rad.cos(), rad.sin());
        let (cx, cy) = ((w as f32 - 1.0) * 0.5, (h as f32 - 1.0) * 0.5);
        let mut tilted = vec![255u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let sx = dx * c + dy * sn + cx;
                let sy = -dx * sn + dy * c + cy;
                let o = (y * w + x) * 4;
                if sx < 0.0 || sy < 0.0 || sx >= (w - 1) as f32 || sy >= (h - 1) as f32 {
                    tilted[o] = 238;
                    tilted[o + 1] = 232;
                    tilted[o + 2] = 216;
                    tilted[o + 3] = 255;
                } else {
                    let si = (sy.round() as usize * w + sx.round() as usize) * 4;
                    tilted[o..o + 4].copy_from_slice(&straight[si..si + 4]);
                }
            }
        }

        let plate = preprocess_calligraphy_plate(&tilted, w as u32, h as u32);
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 10);
        assert_eq!(
            boxes.len(),
            10,
            "10-deg tilted 2x5 scroll should deskew and segment into 10 boxes"
        );
        let col0 = boxes.iter().filter(|b| b.col == 0).count();
        let col1 = boxes.iter().filter(|b| b.col == 1).count();
        assert_eq!(
            (col0, col1),
            (5, 5),
            "deskewed scroll should yield 5 chars per column"
        );
    }

    #[test]
    fn zhuanshu_enforces_blunt_round_ends_and_lishu_preserves_yanwei_flare() {
        let ws = 128usize;
        // 1) 小篆：合成带尖细末梢噪声的横画，验证 snap_stroke_tips_9ray 与 profile_stroke_asymmetric_widths 强制藏锋圆收且端宽不塌缩
        let mut zh_ink = vec![0.0f32; ws * ws];
        for y in 58..=68 {
            for x in 24..=100 {
                let half_h = if x > 94 { 1.4f32 } else { 4.2f32 };
                if (y as f32 - 63.0).abs() <= half_h {
                    zh_ink[y * ws + x] = 0.90;
                }
            }
        }
        let mk_pts = |xs: &[f32]| -> Vec<PlannedStrokePoint> {
            xs.iter()
                .enumerate()
                .map(|(i, &x)| PlannedStrokePoint {
                    x,
                    y: 63.0,
                    z: 0.3,
                    pressure: 0.72,
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    roll_deg: 0.0,
                    speed_px_s: 200.0,
                    dwell_ms: 8.0,
                    time_ms: i as f32 * 12.0,
                    width_scale: Some(1.0),
                    width_left: None,
                    width_right: None,
                    nib_angle_deg: None,
                    nib_ar: None,
                    tilt_angle_deg: None,
                })
                .collect()
        };
        let mk_stroke = |brush_size_px: f32, entry: &str, exit: &str, xs: &[f32]| PlannedStroke {
            stroke_index: 0,
            kind: StrokeKind::Heng,
            is_primary: true,
            component_slot: 255,
            entry_style: entry.into(),
            exit_style: exit.into(),
            edge_mode: "zhongfeng".into(),
            corner_style: "round".into(),
            brush_size_px,
            qiansi_from_prev: false,
            duration_ms: 120.0,
            recommended_pressure_curve: "test".into(),
            recommended_speed_curve: "test".into(),
            points: mk_pts(xs),
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Airborne,
            key_actions: Vec::new(),
        };
        let mut zh_strokes = vec![mk_stroke(
            10.0,
            "lufeng",
            "chufeng",
            &[26.0, 38.0, 50.0, 62.0, 74.0, 86.0, 96.0],
        )];
        snap_stroke_tips_9ray(&mut zh_strokes, &zh_ink, ws, 0.85, "zhuanshu");
        profile_stroke_asymmetric_widths(&mut zh_strokes, &zh_ink, ws, 0.85, "zhuanshu");
        assert_eq!(zh_strokes[0].entry_style, "cangfeng");
        assert_eq!(zh_strokes[0].exit_style, "zhuan_round");
        let end_pt = zh_strokes[0].points.last().unwrap();
        assert!(
            end_pt.width_left.unwrap_or(0.0) >= 2.5 && end_pt.width_right.unwrap_or(0.0) >= 2.5,
            "zhuanshu end width should remain blunt, got wl={:?} wr={:?}",
            end_pt.width_left,
            end_pt.width_right
        );

        // 2) 汉隶：合成中腰细（±3px）、尾腹膨大（±7.6px，雁尾）后末端收尖（±1.2px）的波磔横画
        let mut li_ink = vec![0.0f32; ws * ws];
        for x in 20..=108 {
            let half_h = if x < 80 {
                3.0f32
            } else if x <= 98 {
                7.6f32
            } else {
                1.2f32
            };
            for y in 48..=78 {
                if (y as f32 - 63.0).abs() <= half_h {
                    li_ink[y * ws + x] = 0.90;
                }
            }
        }
        let mut li_strokes = vec![mk_stroke(
            7.5,
            "cangfeng",
            "chufeng",
            &[24.0, 36.0, 48.0, 60.0, 72.0, 84.0, 93.0, 103.0],
        )];
        profile_stroke_asymmetric_widths(&mut li_strokes, &li_ink, ws, 0.85, "lishu");
        let mid_w = li_strokes[0].points[3].width_left.unwrap_or(0.0)
            + li_strokes[0].points[3].width_right.unwrap_or(0.0);
        let flare_w = li_strokes[0].points[6].width_left.unwrap_or(0.0)
            + li_strokes[0].points[6].width_right.unwrap_or(0.0);
        assert!(
            flare_w > mid_w * 1.45,
            "lishu yanwei belly should preserve wide flare (mid={mid_w:.2}, flare={flare_w:.2})"
        );
        assert_ne!(
            li_strokes[0].exit_style, "chufeng",
            "lishu flared tail must not use early-pinching chufeng exit style"
        );
    }

    #[test]
    fn axial_tautness_junction_sealing_and_width_harmony_priors_work() {
        let mk_pt = |x: f32, y: f32, wl: Option<f32>, wr: Option<f32>| PlannedStrokePoint {
            x,
            y,
            z: 0.3,
            pressure: 0.72,
            tilt_x: 0.0,
            tilt_y: 0.0,
            roll_deg: 0.0,
            speed_px_s: 200.0,
            dwell_ms: 8.0,
            time_ms: 10.0,
            width_scale: Some(1.0),
            width_left: wl,
            width_right: wr,
            nib_angle_deg: None,
            nib_ar: None,
            tilt_angle_deg: None,
        };
        let mk_st = |pts: Vec<PlannedStrokePoint>, bs: f32| PlannedStroke {
            stroke_index: 0,
            kind: StrokeKind::Heng,
            is_primary: false,
            component_slot: 255,
            entry_style: "cangfeng".into(),
            exit_style: "huifeng".into(),
            edge_mode: "zhongfeng".into(),
            corner_style: "round".into(),
            brush_size_px: bs,
            qiansi_from_prev: false,
            duration_ms: 100.0,
            recommended_pressure_curve: "test".into(),
            recommended_speed_curve: "test".into(),
            points: pts,
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Airborne,
            key_actions: Vec::new(),
        };

        // 1) 抗波浪单峰弓形：S 型扭动横画应显著衰减（RMS 下降），同时端点扛肩斜率保持不变
        let mut wavy = vec![mk_st(
            vec![
                mk_pt(20.0, 64.0, None, None),
                mk_pt(36.0, 60.0, None, None),
                mk_pt(52.0, 66.0, None, None),
                mk_pt(68.0, 58.0, None, None),
                mk_pt(84.0, 64.0, None, None),
                mk_pt(100.0, 60.0, None, None),
            ],
            8.0,
        )];
        let y0_before = wavy[0].points[0].y;
        let y1_before = wavy[0].points[5].y;
        smooth_stroke_axial_tautness(&mut wavy, "kaishu", 128.0);
        assert_eq!(wavy[0].points[0].y, y0_before);
        assert_eq!(wavy[0].points[5].y, y1_before);
        // S 型中段 (index 2, 3) 应明显向连线收敛
        assert!(
            (wavy[0].points[2].y - 62.4).abs() < 2.2 && (wavy[0].points[3].y - 61.6).abs() < 2.2,
            "S-wave interior should relax toward single-arc bow: {:?}",
            wavy[0].points.iter().map(|p| p.y).collect::<Vec<_>>()
        );

        // 2) T/L 交点封口吸附：先验相接于 x=90，拟合底横短缺 3.5px 停在 x=86.5，且目标墨迹连续有墨
        let ws = 128usize;
        let mut box_ink = vec![0.0f32; ws * ws];
        for y in 86..=94 {
            for x in 36..=94 {
                box_ink[y * ws + x] = 0.88;
            }
        }
        let prior = vec![
            mk_st(
                vec![
                    mk_pt(90.0, 40.0, None, None),
                    mk_pt(90.0, 65.0, None, None),
                    mk_pt(90.0, 90.0, None, None),
                ],
                8.0,
            ),
            mk_st(
                vec![
                    mk_pt(40.0, 90.0, None, None),
                    mk_pt(65.0, 90.0, None, None),
                    mk_pt(90.0, 90.0, None, None),
                ],
                8.0,
            ),
        ];
        let mut fitted = vec![
            prior[0].clone(),
            mk_st(
                vec![
                    mk_pt(40.0, 90.0, None, None),
                    mk_pt(65.0, 90.0, None, None),
                    mk_pt(86.5, 90.0, None, None),
                ],
                8.0,
            ),
        ];
        seal_prior_junction_gaps(&mut fitted, &prior, &box_ink, ws, 0.85);
        assert!(
            fitted[1].points.last().unwrap().x >= 89.2,
            "T/L junction gap should seal toward x=90, got {}",
            fitted[1].points.last().unwrap().x
        );

        // 3) 字内跨笔宽协同：3 根正常笔（总宽 6.0）+ 1 根膨胀黑柱（总宽 18.0）应被平滑压回
        let mut harm = vec![
            mk_st(vec![mk_pt(20.0, 20.0, Some(3.0), Some(3.0))], 6.0),
            mk_st(vec![mk_pt(20.0, 40.0, Some(3.0), Some(3.0))], 6.0),
            mk_st(vec![mk_pt(20.0, 60.0, Some(3.0), Some(3.0))], 6.0),
            mk_st(vec![mk_pt(20.0, 80.0, Some(9.0), Some(9.0))], 18.0),
        ];
        harmonize_intra_char_widths(&mut harm);
        let capped = harm[3].points[0].width_left.unwrap() + harm[3].points[0].width_right.unwrap();
        assert!(
            capped < 12.5,
            "outlier bloated stroke width should be harmonized down, got {capped:.2}"
        );
    }

    #[test]
    fn context_restraint_and_box_sculpting_rules_work() {
        let plan_one = |ch: &str, script: &str| {
            plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
                text: ch.into(),
                script: script.into(),
                canvas_w: 128.0,
                canvas_h: 128.0,
                layout_mode: Some("single_char".into()),
                char_size_px: Some(96.0),
                ..Default::default()
            })
            .characters
            .into_iter()
            .next()
            .unwrap()
        };

        // 1) 盖捺克制（金/合人字头捺画不滥用燕尾） vs 主捺保留（太/大）
        for ch in ["金", "合"] {
            let c = plan_one(ch, "lishu");
            let na_strokes: Vec<_> = c
                .strokes
                .iter()
                .filter(|s| s.kind == StrokeKind::Na)
                .collect();
            assert!(!na_strokes.is_empty(), "{ch} should contain Na stroke");
            for st in na_strokes {
                assert_ne!(
                    st.exit_style, "yanwei",
                    "roof-Na in {ch} should suppress yanwei exit"
                );
            }
        }
        // 主捺字（人/之/大/太）在隶书中保留主笔雁尾（不因盖捺克制被误伤）
        let ren = plan_one("人", "lishu");
        assert!(
            ren.strokes
                .iter()
                .any(|s| s.kind == StrokeKind::Na && s.exit_style == "yanwei"),
            "hero Na in 人 should preserve yanwei exit in lishu: {:?}",
            ren.strokes
                .iter()
                .map(|s| (s.kind, s.is_primary, &s.exit_style))
                .collect::<Vec<_>>()
        );
        // 金的底主横在隶书中保留唯一雁尾（雁不双飞），同时顶部盖捺被克制
        let jin = plan_one("金", "lishu");
        assert!(
            jin.strokes
                .iter()
                .any(|s| s.kind == StrokeKind::Heng && s.exit_style == "yanwei"),
            "primary bottom Heng in 金 should preserve yanwei exit in lishu"
        );

        // 2) 悬钩上横与框内横克制（可/日不出现蚕头鼓包或燕尾）
        for ch in ["可", "日"] {
            let c = plan_one(ch, "lishu");
            let hengs: Vec<_> = c
                .strokes
                .iter()
                .filter(|s| s.kind == StrokeKind::Heng)
                .collect();
            assert!(!hengs.is_empty());
            for st in hengs {
                assert_ne!(
                    st.entry_style, "cantou",
                    "restrained Heng in {ch} should suppress cantou entry"
                );
                assert_ne!(
                    st.exit_style, "yanwei",
                    "restrained Heng in {ch} should suppress yanwei exit"
                );
            }
        }

        // 3) 瘦长方框字（白/日）高宽比校准与右折壁倒梯形内收
        for ch in ["白", "日"] {
            let c = plan_one(ch, "kaishu");
            let mut x0 = f32::INFINITY;
            let mut x1 = f32::NEG_INFINITY;
            let mut y0 = f32::INFINITY;
            let mut y1 = f32::NEG_INFINITY;
            for st in &c.strokes {
                for pt in &st.points {
                    x0 = x0.min(pt.x);
                    x1 = x1.max(pt.x);
                    y0 = y0.min(pt.y);
                    y1 = y1.max(pt.y);
                }
            }
            let ratio = (x1 - x0) / (y1 - y0).max(1.0);
            assert!(
                ratio < 0.80,
                "narrow box char {ch} should stay slender in kaishu, got w/h={ratio:.3}"
            );
        }
    }

    #[test]
    fn harvest_and_transfer_sub_character_radicals_to_unseen_chars() {
        // 构造合成高置信度拟合字「明」（slot 0 = 日，slot 1 = 月），修改左旁日呈显著右上斜势，验证收割与向未见字「晴」迁移
        let mut ming = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "明".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        // 给左旁（slot 0 = 日）赋予鲜明真迹特征（向上偏移 + 自定义起收笔势）
        for st in &mut ming.strokes {
            if st.component_slot == 0 {
                st.entry_style = "lufeng".into();
                st.exit_style = "chufeng".into();
                for pt in &mut st.points {
                    // 在局部包围盒内拉出独特左低右高弧势
                    pt.y -= (pt.x - 30.0) * 0.25;
                }
            }
        }

        let fc = FittedCharResult {
            ch: "明".into(),
            topology_source: "skeleton_prior".into(),
            crop_box: CharCropBox {
                x: 16,
                y: 16,
                w: 96,
                h: 96,
                col: 0,
                row: 0,
            },
            source_to_work: SourceToWorkAffine::default(),
            target_stats: InkImageStats {
                coverage_ratio: 0.25,
                mean_ink: 0.65,
                halo_to_core_ratio: 0.15,
                feibai_ratio: 0.02,
            },
            warm_start_metrics: FitLossMetrics {
                soft_iou: 0.80,
                ..Default::default()
            },
            post_material_metrics: FitLossMetrics {
                soft_iou: 0.82,
                ..Default::default()
            },
            final_metrics: FitLossMetrics {
                soft_iou: 0.89,
                ..Default::default()
            },
            iterations: 10,
            strokes: ming.strokes,
            target_work_ink: Vec::new(),
            warm_work_ink: Vec::new(),
            final_work_ink: Vec::new(),
        };

        let harvested = harvest_radical_prototypes(&[fc]);
        assert!(
            harvested
                .iter()
                .any(|p| p.source_char == '明' && p.component_slot == 0),
            "should harvest left radical (slot 0) from high-IoU fitted 明, got {harvested:?}"
        );

        let base_qing = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "晴".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        let transferred_qing = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "晴".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            harvested_radicals: harvested,
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        // 验证未见字「晴」的左旁（slot 0 = 日）几何确实发生迁移且继承起笔风格
        let mut max_delta = 0.0f32;
        let mut inherited_lufeng = false;
        for (a, b) in base_qing
            .strokes
            .iter()
            .zip(transferred_qing.strokes.iter())
        {
            if a.component_slot == 0 {
                if b.entry_style == "lufeng" {
                    inherited_lufeng = true;
                }
                for (pa, pb) in a.points.iter().zip(b.points.iter()) {
                    let d = ((pa.x - pb.x).powi(2) + (pa.y - pb.y).powi(2)).sqrt();
                    max_delta = max_delta.max(d);
                }
            }
        }
        assert!(
            max_delta > 0.8,
            "unseen char 晴 left radical should shift toward harvested 明 prototype, max_delta={max_delta:.3}"
        );
        assert!(
            inherited_lufeng,
            "unseen char 晴 left radical should inherit harvested lufeng entry style"
        );
    }

    #[test]
    fn radical_weight_cadence_family_match_and_library_merge_work() {
        // 1) 构造同族兼容偏旁原型（把左旁「日」的后两横标为 Dian/Ti，并赋予加粗相对笔宽 1.28）
        let proto_low = HarvestedRadicalPrototype {
            source_char: '明',
            component_slot: 0,
            structure_kind: StructureKind::LeftRight,
            stroke_kinds: vec![
                StrokeKind::Shu,
                StrokeKind::Zhe,
                StrokeKind::Dian,
                StrokeKind::Ti,
            ],
            strokes_norm: vec![
                vec![[0.10, 0.10], [0.10, 0.90]],
                vec![[0.10, 0.10], [0.90, 0.10], [0.85, 0.90]],
                vec![[0.15, 0.50], [0.82, 0.45]],
                vec![[0.15, 0.88], [0.82, 0.85]],
            ],
            entry_styles: vec!["lufeng".into(); 4],
            exit_styles: vec!["chufeng".into(); 4],
            stroke_width_ratios: vec![1.28, 1.25, 0.82, 0.82],
            aspect_ratio: 1.8,
            mean_heng_tilt_deg: 6.0,
            width_ratio: 0.34,
            source_iou: 0.81,
        };
        let mut proto_high = proto_low.clone();
        proto_high.source_char = '时';
        proto_high.source_iou = 0.91;

        // 2) 跨帖偏旁库合并应去重并保留更高 IoU 的「时」
        let merged = merge_harvested_radicals(&[&[proto_low], &[proto_high]]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].source_char, '时');

        // 3) 未见字「晴」应通过同族匹配命中并继承左竖加粗笔宽韵律
        let base_qing = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "晴".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        let transferred = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "晴".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            harvested_radicals: merged,
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        let base_zhe_w = base_qing
            .strokes
            .iter()
            .find(|s| s.component_slot == 0 && s.kind == StrokeKind::Zhe)
            .unwrap()
            .brush_size_px;
        let trans_zhe_w = transferred
            .strokes
            .iter()
            .find(|s| s.component_slot == 0 && s.kind == StrokeKind::Zhe)
            .unwrap()
            .brush_size_px;
        assert!(
            trans_zhe_w > base_zhe_w,
            "transferred left radical Zhe should inherit heavier stroke weight cadence: base={base_zhe_w}, trans={trans_zhe_w}"
        );

        // 4) 几何拓扑门禁回归测试：「好」的右旁「子」绝不能劫持同笔顺签名的「妈」右旁「马」
        let hao = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "好".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();
        let fc_hao = FittedCharResult {
            ch: "好".into(),
            topology_source: "skeleton_prior".into(),
            crop_box: CharCropBox {
                x: 16,
                y: 16,
                w: 96,
                h: 96,
                col: 0,
                row: 0,
            },
            source_to_work: SourceToWorkAffine::default(),
            target_stats: InkImageStats {
                coverage_ratio: 0.22,
                mean_ink: 0.65,
                halo_to_core_ratio: 0.14,
                feibai_ratio: 0.02,
            },
            warm_start_metrics: FitLossMetrics {
                soft_iou: 0.80,
                ..Default::default()
            },
            post_material_metrics: FitLossMetrics {
                soft_iou: 0.82,
                ..Default::default()
            },
            final_metrics: FitLossMetrics {
                soft_iou: 0.88,
                ..Default::default()
            },
            iterations: 8,
            strokes: hao.strokes,
            target_work_ink: Vec::new(),
            warm_work_ink: Vec::new(),
            final_work_ink: Vec::new(),
        };
        let hao_rads = harvest_radical_prototypes(&[fc_hao]);
        let base_ma = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "妈".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();
        let trans_ma = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "妈".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            harvested_radicals: hao_rads,
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();
        let mut right_max_delta = 0.0f32;
        for (a, b) in base_ma.strokes.iter().zip(trans_ma.strokes.iter()) {
            if a.component_slot == 1 {
                for (pa, pb) in a.points.iter().zip(b.points.iter()) {
                    let d = ((pa.x - pb.x).powi(2) + (pa.y - pb.y).powi(2)).sqrt();
                    right_max_delta = right_max_delta.max(d);
                }
            }
        }
        assert!(
            right_max_delta < 1.5,
            "right radical 马 in 妈 must not be hijacked by 子 from 好, right_max_delta={right_max_delta:.2}"
        );
    }

    #[test]
    fn stage4_blind_dna_inversion_recovers_shoujin_tilt_and_tall_aspect() {
        // 用瘦金体渲染两字「河林」为真迹图，不传 master_hint 盲反演，验证能自动反推出显著扛肩角与瘦长高宽比
        let cell = 96u32;
        let w = cell * 2;
        let h = cell;
        let mut world = InkPhysicsWorld::new(77, w, h);
        let mut atom_seq = 1u64;
        for (idx, ch) in ['河', '林'].iter().enumerate() {
            let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
                text: ch.to_string(),
                script: "kaishu".into(),
                master: Some("shoujin".into()),
                canvas_w: cell as f32,
                canvas_h: cell as f32,
                layout_mode: Some("single_char".into()),
                char_size_px: Some(cell as f32 * 0.78),
                ..Default::default()
            });
            let ox = idx as f32 * cell as f32;
            for st in &plan.characters[0].strokes {
                if st.points.len() < 2 {
                    continue;
                }
                let pts: Vec<StrokeSamplePoint> = st
                    .points
                    .iter()
                    .map(|p| StrokeSamplePoint {
                        x: ox + p.x,
                        y: p.y,
                        pressure: p.pressure.clamp(0.05, 1.0),
                        tilt_x: 0.0,
                        tilt_y: 0.0,
                        width: None,
                        width_left: None,
                        width_right: None,
                        nib_angle_deg: None,
                        dwell: 0.2,
                        time_ms: Some(p.time_ms),
                        dwell_ms: Some(p.dwell_ms),
                        z: None,
                        roll_deg: Some(p.roll_deg),
                        nib_ar: None,
                        tilt_angle_deg: None,
                    })
                    .collect();
                world.apply_stroke(&InkStrokeRequest {
                    layer_id: "truth",
                    atom_seq,
                    brush_name: "maobi-langhao",
                    size_px: st.brush_size_px.clamp(2.0, 40.0),
                    points: &pts,
                    use_reservoir: false,
                    fallback_tip_rgb: [14, 12, 10],
                    fallback_belly_rgb: [24, 22, 20],
                    fallback_tip_ink: 0.92,
                    fallback_belly_ink: 0.76,
                    fallback_water: 0.26,
                    paper_kind: XuanPaperKind::parse("xuan_raw"),
                    evolve_steps: 1,
                    entry_style: EntryStyle::parse(Some(&st.entry_style)),
                    exit_style: ExitStyle::parse(Some(&st.exit_style)),
                    edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
                    corner_style: CornerStyle::parse(Some(&st.corner_style)),
                    tip_side: TipSide::Auto,
                    dry_edge_crispness: 0.55,
                    ink_floor_luma: 0.06,
                    ..InkStrokeRequest::default()
                });
                atom_seq += 1;
            }
        }
        let base_rgba = vec![242u8; (w * h * 4) as usize];
        let mut rgba = base_rgba.clone();
        if let Some(layer) = world.layer("truth") {
            layer.composite_rect_over_base(
                PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: w as i32,
                    y1: h as i32,
                },
                w,
                h,
                &base_rgba,
                &mut rgba,
            );
        }

        let res = fit_calligraphy_plate(
            &rgba,
            w,
            h,
            "河林",
            &FitCalligraphyConfig {
                script: "kaishu".into(),
                master_hint: None,
                layout_mode: "horizontal_ltr".into(),
                script_variant: "auto".into(),
                work_size_px: 64,
                inner_passes: 1,
                seed: 77,
            },
        );
        assert!(
            res.extracted_dna.stroke_metrics.heng_tilt_deg >= 6.5,
            "blind shoujin fit should recover steep heng_tilt_deg >= 6.5, got {:.2}",
            res.extracted_dna.stroke_metrics.heng_tilt_deg
        );
        assert!(
            res.extracted_dna.structure.aspect_ratio >= 1.05,
            "blind shoujin fit should recover tall aspect_ratio >= 1.05, got {:.2}",
            res.extracted_dna.structure.aspect_ratio
        );
        assert!(
            res.extracted_dna
                .style_brief
                .iter()
                .any(|s| s.contains("反演结字DNA") && s.contains("中宫") && s.contains("提按")),
            "style_brief should record full inverted geometric DNA summary"
        );
        assert!(
            res.fitted_material.tip_ink >= 0.72,
            "core-ink p90 estimation should keep thin dark shoujin tip_ink >= 0.72, got {:.3}",
            res.fitted_material.tip_ink
        );
        assert!(
            res.extracted_dna.brushwork.press_lift_amp > 0.0
                && res.extracted_dna.brushwork.press_lift_amp <= 1.2,
            "inverted press_lift_amp should be in valid range, got {:.2}",
            res.extracted_dna.brushwork.press_lift_amp
        );
    }

    #[test]
    fn merge_fit_plate_results_aggregates_dna_material_and_radicals() {
        assert!(merge_fit_plate_results(&[]).is_none());

        let mut p1 = FitPlateResult {
            text: "河林".into(),
            script: "kaishu".into(),
            work_size_px: 128,
            seal_pixels_removed: 0,
            paper_rgb: [242, 232, 210],
            is_rubbing_inverted: false,
            fitted_material: FittedMaterialParams::default(),
            extracted_material_rig: MaterialRig {
                brush_name: "maobi-langhao".into(),
                water_load: 0.28,
                tip_ink: 0.90,
                belly_ink: 0.72,
                paper_kind: "xuan_raw".into(),
                ink_glue: "pine_soot".into(),
            },
            extracted_dna: resolve_master_style_dna("kaishu", Some("shoujin")),
            mean_initial_loss: 0.35,
            mean_final_loss: 0.14,
            mean_final_iou: 0.85,
            mean_final_l1: 0.02,
            outer_evaluations: 20,
            total_inner_iterations: 1000,
            elapsed_ms: 400,
            fitted_nib_angle_deg: None,
            fitted_nib_ar: None,
            side_brush_ratio: 0.0,
            harvested_radicals: vec![HarvestedRadicalPrototype {
                source_char: '河',
                component_slot: 0,
                structure_kind: StructureKind::LeftRight,
                stroke_kinds: vec![StrokeKind::Dian, StrokeKind::Dian, StrokeKind::Ti],
                strokes_norm: vec![
                    vec![[0.2, 0.1], [0.5, 0.25]],
                    vec![[0.15, 0.4], [0.45, 0.52]],
                    vec![[0.2, 0.88], [0.6, 0.68]],
                ],
                entry_styles: vec!["lufeng".into(); 3],
                exit_styles: vec!["chuilu".into(); 3],
                mean_heng_tilt_deg: 12.0,
                stroke_width_ratios: vec![0.9, 1.0, 1.1],
                width_ratio: 1.0,
                aspect_ratio: 2.8,
                source_iou: 0.86,
            }],
            characters: Vec::new(),
        };
        p1.extracted_dna.stroke_metrics.heng_tilt_deg = 14.0;
        p1.extracted_dna.structure.aspect_ratio = 1.30;
        p1.extracted_dna.temperament.palace_tension = 0.20;
        p1.extracted_dna.temperament.axis_slant_deg = 4.0;
        p1.extracted_dna.brushwork.press_lift_amp = 0.70;
        p1.extracted_dna.brushwork.default_edge = "zhefeng".into();

        let mut p2 = p1.clone();
        p2.text = "明好".into();
        p2.mean_final_iou = 0.65;
        p2.extracted_material_rig.brush_name = "maobi-jianhao".into();
        p2.extracted_material_rig.water_load = 0.40;
        p2.extracted_material_rig.tip_ink = 0.80;
        p2.extracted_dna.stroke_metrics.heng_tilt_deg = 8.0;
        p2.extracted_dna.structure.aspect_ratio = 1.10;
        p2.extracted_dna.temperament.palace_tension = -0.10;
        p2.extracted_dna.temperament.axis_slant_deg = 1.0;
        p2.extracted_dna.brushwork.press_lift_amp = 0.50;
        p2.extracted_dna.brushwork.default_edge = "zhongfeng".into();
        p2.harvested_radicals = vec![HarvestedRadicalPrototype {
            source_char: '林',
            component_slot: 0,
            structure_kind: StructureKind::LeftRight,
            stroke_kinds: vec![
                StrokeKind::Heng,
                StrokeKind::Shu,
                StrokeKind::Pie,
                StrokeKind::Dian,
            ],
            strokes_norm: vec![
                vec![[0.1, 0.3], [0.9, 0.22]],
                vec![[0.5, 0.05], [0.5, 0.95]],
                vec![[0.5, 0.3], [0.1, 0.78]],
                vec![[0.5, 0.38], [0.85, 0.58]],
            ],
            entry_styles: vec!["lufeng".into(); 4],
            exit_styles: vec!["chuilu".into(); 4],
            mean_heng_tilt_deg: 15.0,
            stroke_width_ratios: vec![0.9, 1.1, 1.0, 0.8],
            width_ratio: 1.0,
            aspect_ratio: 2.5,
            source_iou: 0.82,
        }];

        let merged = merge_fit_plate_results(&[&p1, &p2]).expect("merged profile");
        assert_eq!(merged.plate_count, 2);
        assert_eq!(
            merged.material_rig.brush_name, "maobi-langhao",
            "higher-IoU plate should win weighted brush vote"
        );
        assert_eq!(
            merged.dna.brushwork.default_edge, "zhefeng",
            "higher-IoU plate should win weighted edge vote"
        );
        assert!(
            merged.dna.stroke_metrics.heng_tilt_deg > 11.0
                && merged.dna.stroke_metrics.heng_tilt_deg < 12.0,
            "weighted heng_tilt_deg should lean toward higher-IoU plate, got {:.2}",
            merged.dna.stroke_metrics.heng_tilt_deg
        );
        assert!(
            merged.dna.temperament.palace_tension > 0.05
                && merged.dna.temperament.palace_tension < 0.10,
            "weighted palace_tension should be ~0.07, got {:.3}",
            merged.dna.temperament.palace_tension
        );
        assert_eq!(
            merged.harvested_radicals.len(),
            2,
            "distinct radicals from both plates should be merged"
        );
    }

    #[test]
    fn mogu_v22_bidirectional_width_and_formal_heng_tilt_harmonization_work() {
        let mk_pt = |x: f32, y: f32, wl: f32, wr: f32| PlannedStrokePoint {
            x,
            y,
            z: 0.3,
            pressure: 0.72,
            tilt_x: 0.0,
            tilt_y: 0.0,
            roll_deg: 0.0,
            speed_px_s: 200.0,
            dwell_ms: 8.0,
            time_ms: 10.0,
            width_scale: Some(1.0),
            width_left: Some(wl),
            width_right: Some(wr),
            nib_angle_deg: None,
            nib_ar: None,
            tilt_angle_deg: None,
        };
        let mk_st = |kind: StrokeKind, pts: Vec<PlannedStrokePoint>, bs: f32| PlannedStroke {
            stroke_index: 0,
            kind,
            is_primary: false,
            component_slot: 255,
            entry_style: "cangfeng".into(),
            exit_style: "huifeng".into(),
            edge_mode: "zhongfeng".into(),
            corner_style: "round".into(),
            brush_size_px: bs,
            qiansi_from_prev: false,
            duration_ms: 100.0,
            recommended_pressure_curve: "test".into(),
            recommended_speed_curve: "test".into(),
            points: pts,
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Airborne,
            key_actions: Vec::new(),
        };

        // 1) Bidirectional width harmony: 1 thick outlier (24px vs 10px med) + 1 thin outlier (3px vs 10px med)
        let mut ws = vec![
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(10.0, 20.0, 5.0, 5.0), mk_pt(90.0, 16.0, 5.0, 5.0)],
                10.0,
            ),
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(10.0, 50.0, 5.0, 5.0), mk_pt(90.0, 46.0, 5.0, 5.0)],
                10.0,
            ),
            mk_st(
                StrokeKind::Shu,
                vec![mk_pt(50.0, 10.0, 12.0, 12.0), mk_pt(50.0, 90.0, 12.0, 12.0)],
                24.0,
            ),
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(10.0, 80.0, 1.5, 1.5), mk_pt(90.0, 76.0, 1.5, 1.5)],
                3.0,
            ),
        ];
        harmonize_intra_char_widths(&mut ws);
        let w_thick = ws[2].points[0].width_left.unwrap() + ws[2].points[0].width_right.unwrap();
        let w_thin = ws[3].points[0].width_left.unwrap() + ws[3].points[0].width_right.unwrap();
        assert!(
            w_thick < 16.0,
            "thick outlier should converge <= 1.52x med, got {w_thick}"
        );
        assert!(
            w_thin > 3.5,
            "thin non-dot outlier should lift toward 0.58x med, got {w_thin}"
        );

        // 2) Formal kaishu multi-heng tilt harmonization pulls a -18 deg outlier toward median (~3 deg)
        let mut hs = vec![
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(20.0, 22.0, 4.0, 4.0), mk_pt(100.0, 18.0, 4.0, 4.0)],
                8.0,
            ),
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(20.0, 52.0, 4.0, 4.0), mk_pt(100.0, 48.0, 4.0, 4.0)],
                8.0,
            ),
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(20.0, 75.0, 4.0, 4.0), mk_pt(100.0, 101.0, 4.0, 4.0)],
                8.0,
            ),
        ];
        let mut hs_xingshu = hs.clone();
        harmonize_intra_char_heng_tilts(&mut hs, "kaishu");
        harmonize_intra_char_heng_tilts(&mut hs_xingshu, "xingshu");
        let dy_kaishu = (hs[2].points[1].y - hs[2].points[0].y).abs();
        let dy_xingshu = (hs_xingshu[2].points[1].y - hs_xingshu[2].points[0].y).abs();
        assert!(
            dy_kaishu < 12.0,
            "kaishu outlier heng should align closer to median, dy={dy_kaishu}"
        );
        assert!(
            (dy_xingshu - 26.0).abs() < 0.01,
            "xingshu heng should remain untouched, dy={dy_xingshu}"
        );
    }
}
