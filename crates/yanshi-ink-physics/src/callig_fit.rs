//! 真迹图片逆向运笔拟合引擎（Analysis-by-Synthesis）：
//! 输入真迹图像 RGBA 缓冲区与对应释文，完成：
//! 1. 纸底色归一化 + 朱砂印章自动剔除 + 连续灰度墨韵图提取（禁止硬二值化）
//! 2. 竖排/横排自动切字（列行投影 + 偏旁合并）
//! 3. 9,574 汉字骨架先验热启动 + EDT 墨脊吸附（Warm Start）
//! 4. 双环迭代拟合：
//!    - 外环（整帖级）：并行搜索笔类（狼毫/兼毫/羊毫）与 `water_load` / `dry_edge_crispness` / `size_scale` / `tip_ink`
//!    - 内环（单字级）：每笔 5 节点低维 B 样条残差形变（`dx, dy, pressure, speed, roll_deg`）+ 粗到细坐标下降
//! 5. 聚合导出 6-DoF 轨迹 JSON、提取 `MasterStyleDNA` + `MaterialRig`，并生成视觉对比图（原图 | 热启动 | 最终拟合 | 误差热力图）。

use serde::{Deserialize, Serialize};

use crate::bristle3d::{CornerStyle, EdgeMode, EntryStyle, ExitStyle, TipSide};
use crate::hanzi_skeleton::{
    plan_calligraphy_strokes, resolve_master_style_dna, snap_plan_to_ink_ridge, ConnectionStyle,
    MasterStyleDNA, MaterialRig, PlanCalligraphyStrokesRequest, PlannedStroke, PlannedStrokePoint,
    StrokeKind,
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
    /// 排版方向：`vertical_rtl`（默认）| `horizontal_ltr` | `single_char`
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

/// 预处理后的连续墨韵图像（去纸底、去朱砂印章）。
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
    pub characters: Vec<FittedCharResult>,
}

/// 阶段 1：纸底色估计 + 朱砂印章剔除 + 连续墨韵吸光度图提取（保留水晕与飞白灰度，不做硬二值化）。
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
    let mut lumas = Vec::with_capacity(n / stride + 1);
    for i in (0..n).step_by(stride) {
        let o = i * 4;
        let (r, g, b) = (rgba[o], rgba[o + 1], rgba[o + 2]);
        // 排除明显红印像素（兼顾浅宣与深黄古绢）
        let is_red = r > g.saturating_add(22) && r > b.saturating_add(28) && r > 90;
        if !is_red {
            rs.push(r);
            gs.push(g);
            bs.push(b);
            lumas.push(0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32);
        }
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    lumas.sort_by(|a, b| a.total_cmp(b));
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

    let luma_p04 = pick_f32(&lumas, 4, 30.0);
    let luma_p50 = pick_f32(&lumas, 50, 220.0);
    let luma_p96 = pick_f32(&lumas, 96, 240.0);
    let bright_tail = (luma_p96 - luma_p50).max(0.0);
    let dark_tail = (luma_p50 - luma_p04).max(0.0);
    // 黑/灰底白字碑拓本判定：背景中位偏暗（< 132）且亮部字口拉升显著大于暗部墨迹拉降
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
    let rubbing_bg = pick_f32(&lumas, 58, luma_p50);
    let rubbing_span = (luma_p96 - rubbing_bg).max(28.0);

    let mut ink_map = vec![0.0f32; n];
    let mut clean_rgba = vec![0u8; n * 4];
    let mut seal_pixels_removed = 0usize;

    for (i, ink_slot) in ink_map.iter_mut().enumerate().take(n) {
        let o = i * 4;
        let (r, g, b, a) = (rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]);
        // 识别朱砂/印泥红像素（兼容泛黄纸底与深色绢本）并用纸底替换
        let is_red_seal = r > g.saturating_add(20)
            && r > b.saturating_add(26)
            && r > 88
            && (r as f32 - g.max(b) as f32) / (r as f32 + 1.0) > 0.16;
        if is_red_seal || a < 16 {
            if is_red_seal {
                seal_pixels_removed += 1;
            }
            *ink_slot = 0.0;
            clean_rgba[o] = 242;
            clean_rgba[o + 1] = 237;
            clean_rgba[o + 2] = 225;
            clean_rgba[o + 3] = 255;
        } else {
            let luma = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
            let abs_v = if is_rubbing_inverted {
                // 碑刻拓本：亮字口转为连续墨度，滤除拓纸灰白石花底噪
                let raw = ((luma - rubbing_bg) / rubbing_span).clamp(0.0, 1.0);
                if raw < 0.16 {
                    0.0
                } else {
                    ((raw - 0.16) / 0.84).clamp(0.0, 1.0)
                }
            } else {
                // 墨迹本：连续吸光度，保留浅灰水晕与飞白过渡，仅滤除纸纹/绢纹底噪
                let raw_abs = ((paper_luma - luma) / paper_luma).clamp(0.0, 1.0);
                let floor = if paper_luma < 165.0 { 0.12 } else { 0.055 };
                if raw_abs < floor {
                    0.0
                } else {
                    ((raw_abs - floor) / (1.0 - floor)).clamp(0.0, 1.0)
                }
            };
            *ink_slot = abs_v;
            let gray = ((1.0 - abs_v) * 242.0).clamp(0.0, 255.0) as u8;
            clean_rgba[o] = gray;
            clean_rgba[o + 1] = gray;
            clean_rgba[o + 2] = gray;
            clean_rgba[o + 3] = 255;
        }
    }

    // 碑刻拓本去孤立石花噪点（3x3 邻域内有效墨点 < 3 的孤立白点清零）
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
                    if nbr < 2 {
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

/// 阶段 1b：自动裁切整幅真迹中的每个单字包围盒（支持 `vertical_rtl` / `horizontal_ltr` / `single_char`）。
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

    // 紧致墨迹总包围盒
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

    let mut boxes = Vec::new();
    if layout_mode == "horizontal_ltr" {
        let mut y_proj = vec![0.0f32; h];
        for (y, yp) in y_proj.iter_mut().enumerate().take(gy1).skip(gy0) {
            let row = y * w;
            let mut s = 0.0f32;
            for x in gx0..gx1 {
                if plate.ink_map[row + x] > 0.10 {
                    s += plate.ink_map[row + x];
                }
            }
            *yp = s;
        }
        let raw_rows = find_1d_spans(&y_proj, 1.2, 6);
        let rows = merge_close_spans(&raw_rows, (h / 45).max(3));
        for (ri, &(ry0, ry1)) in rows.iter().enumerate() {
            let mut x_proj = vec![0.0f32; w];
            for y in ry0..ry1 {
                let row = y * w;
                for x in gx0..gx1 {
                    if plate.ink_map[row + x] > 0.10 {
                        x_proj[x] += plate.ink_map[row + x];
                    }
                }
            }
            let raw_cols = find_1d_spans(&x_proj, 0.8, 4);
            let mut cols = merge_close_spans(&raw_cols, ((ry1 - ry0) / 8).max(2));
            if rows.len() == 1 && expected_chars > 0 && cols.len() > expected_chars {
                cols = merge_spans_to_target(cols, expected_chars);
            }
            for (ci, &(cx0, cx1)) in cols.iter().enumerate() {
                boxes.push(pad_box(cx0, ry0, cx1, ry1, ci, ri));
            }
        }
    } else {
        // 传统竖排：先投影 X 分列（自右向左），列内投影 Y 分字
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
        let x_thresh = (max_x_proj * 0.06).max(1.2);
        let raw_cols = find_1d_spans(&x_proj, x_thresh, 6);
        let mut cols = merge_close_spans(&raw_cols, (w / 45).max(3));
        // 过滤页边残印/纸影等极弱噪声列（总墨量 < 主列 22%）
        let col_masses: Vec<f32> = cols
            .iter()
            .map(|&(cx0, cx1)| x_proj[cx0..cx1].iter().sum::<f32>())
            .collect();
        let max_col_mass = col_masses.iter().copied().fold(0.0f32, f32::max);
        if max_col_mass > 0.0 {
            cols = cols
                .into_iter()
                .zip(col_masses)
                .filter(|&(_, m)| m >= max_col_mass * 0.22)
                .map(|(c, _)| c)
                .collect();
        }
        cols.reverse(); // vertical_rtl: 右列优先
        for (ci, &(cx0, cx1)) in cols.iter().enumerate() {
            let mut y_proj = vec![0.0f32; h];
            for (y, yp) in y_proj.iter_mut().enumerate().take(gy1).skip(gy0) {
                let row = y * w;
                let mut s = 0.0f32;
                for x in cx0..cx1 {
                    if plate.ink_map[row + x] > 0.10 {
                        s += plate.ink_map[row + x];
                    }
                }
                *yp = s;
            }
            let max_y_proj = y_proj.iter().copied().fold(0.0f32, f32::max);
            let y_thresh = (max_y_proj * 0.07).max(0.8);
            let raw_rows = find_1d_spans(&y_proj, y_thresh, 4);
            let mut rows = merge_close_spans(&raw_rows, ((cx1 - cx0) / 8).max(2));
            if cols.len() == 1 && expected_chars > 0 && rows.len() > expected_chars {
                rows = merge_spans_to_target(rows, expected_chars);
            }
            for (ri, &(ry0, ry1)) in rows.iter().enumerate() {
                // 在字框内收紧 X 范围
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

/// 将原图裁切框双线性缩放到工作分辨率（`work_size × work_size`），返回连续墨韵图与干净 RGBA。
fn crop_and_resample_ink(
    plate: &PreprocessedPlate,
    crop: CharCropBox,
    work_size: u32,
) -> (Vec<f32>, Vec<u8>) {
    let ws = work_size as usize;
    let pw = plate.width as usize;
    let ph = plate.height as usize;
    let mut ink = vec![0.0f32; ws * ws];
    let mut rgba = vec![255u8; ws * ws * 4];
    for wy in 0..ws {
        let sy = crop.y as f32 + ((wy as f32 + 0.5) / ws as f32) * crop.h as f32 - 0.5;
        let y0 = (sy.floor() as isize).clamp(0, ph as isize - 1) as usize;
        let y1 = (y0 + 1).min(ph - 1);
        let fy = (sy - y0 as f32).clamp(0.0, 1.0);
        for wx in 0..ws {
            let sx = crop.x as f32 + ((wx as f32 + 0.5) / ws as f32) * crop.w as f32 - 0.5;
            let x0 = (sx.floor() as isize).clamp(0, pw as isize - 1) as usize;
            let x1 = (x0 + 1).min(pw - 1);
            let fx = (sx - x0 as f32).clamp(0.0, 1.0);
            let v00 = plate.ink_map[y0 * pw + x0];
            let v10 = plate.ink_map[y0 * pw + x1];
            let v01 = plate.ink_map[y1 * pw + x0];
            let v11 = plate.ink_map[y1 * pw + x1];
            let v = (v00 * (1.0 - fx) + v10 * fx) * (1.0 - fy) + (v01 * (1.0 - fx) + v11 * fx) * fy;
            let idx = wy * ws + wx;
            ink[idx] = v;
            let g = ((1.0 - v) * 244.0).clamp(0.0, 255.0) as u8;
            let o = idx * 4;
            rgba[o] = g;
            rgba[o + 1] = g;
            rgba[o + 2] = g;
            rgba[o + 3] = 255;
        }
    }
    (ink, rgba)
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
                // 四邻域至少两侧有较深墨迹而中心露白 => 笔画内部飞白微隙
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

/// 使用 `InkPhysicsWorld` 前向渲染单字候选轨迹，返回 `work_size × work_size` 连续墨韵图。
fn render_strokes_to_ink_map(
    strokes: &[PlannedStroke],
    mat: &FittedMaterialParams,
    work_size: u32,
    seed: u64,
) -> Vec<f32> {
    let ws = work_size as usize;
    let mut world = InkPhysicsWorld::new(seed, work_size, work_size);
    let paper_kind = XuanPaperKind::parse(&mat.paper_kind);
    let evolve_steps = if mat.water_load < 0.25 {
        0
    } else if mat.water_load < 0.55 {
        2
    } else {
        5
    };

    for (si, st) in strokes.iter().enumerate() {
        if st.points.len() < 2 {
            continue;
        }
        let pts: Vec<StrokeSamplePoint> = st
            .points
            .iter()
            .map(|p| StrokeSamplePoint {
                x: p.x,
                y: p.y,
                pressure: p.pressure.clamp(0.05, 1.0),
                tilt_x: 0.0,
                tilt_y: 0.0,
                width: p
                    .width_scale
                    .map(|wscl| (st.brush_size_px * mat.size_scale * wscl).clamp(1.2, 64.0)),
                width_left: None,
                width_right: None,
                nib_angle_deg: None,
                dwell: (p.dwell_ms / 180.0).clamp(0.0, 1.0),
                time_ms: Some(p.time_ms),
                dwell_ms: Some(p.dwell_ms),
                z: None,
                roll_deg: Some(p.roll_deg),
            })
            .collect();
        let req = InkStrokeRequest {
            layer_id: "fit",
            atom_seq: si as u64 + 1,
            brush_name: &mat.brush_name,
            size_px: (st.brush_size_px * mat.size_scale).clamp(1.4, 64.0),
            points: &pts,
            use_reservoir: false,
            fallback_tip_rgb: [14, 12, 10],
            fallback_belly_rgb: [24, 22, 20],
            fallback_tip_ink: mat.tip_ink.clamp(0.25, 1.0),
            fallback_belly_ink: mat.belly_ink.clamp(0.18, 0.98),
            fallback_water: mat.water_load.clamp(0.05, 0.96),
            paper_kind,
            evolve_steps,
            entry_style: EntryStyle::parse(Some(&st.entry_style)),
            exit_style: ExitStyle::parse(Some(&st.exit_style)),
            edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
            corner_style: CornerStyle::parse(Some(&st.corner_style)),
            tip_side: TipSide::Auto,
            splay_boost: if mat.water_load < 0.30 { 0.30 } else { 0.08 },
            dry_edge_crispness: mat.dry_edge_crispness.clamp(0.0, 1.0),
            ink_floor_luma: mat.ink_floor_luma.clamp(0.0, 0.45),
            ..InkStrokeRequest::default()
        };
        world.apply_stroke(&req);
    }

    let mut base = vec![255u8; ws * ws * 4];
    let mut out = base.clone();
    if let Some(layer) = world.layers.get("fit") {
        layer.composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: work_size as i32,
                y1: work_size as i32,
            },
            work_size,
            work_size,
            &base,
            &mut out,
        );
    }
    base.clear();
    let mut ink = vec![0.0f32; ws * ws];
    for (i, slot) in ink.iter_mut().enumerate() {
        let o = i * 4;
        let luma = 0.299 * out[o] as f32 + 0.587 * out[o + 1] as f32 + 0.114 * out[o + 2] as f32;
        *slot = ((255.0 - luma) / 255.0).clamp(0.0, 1.0);
    }
    ink
}

/// 复合拟合损失：细尺度灰度 L1 + 2×2 粗尺度 L1 + 轮廓 Soft IoU + 水晕边比 + 平滑正则。
pub fn evaluate_fit_loss(
    pred: &[f32],
    target: &[f32],
    target_stats: InkImageStats,
    size: usize,
    smooth_reg: f32,
) -> FitLossMetrics {
    let n = size * size;
    if pred.len() < n || target.len() < n || size < 4 {
        return FitLossMetrics {
            total_loss: 10.0,
            ..Default::default()
        };
    }
    let mut l1_sum = 0.0f64;
    let mut inter = 0.0f64;
    let mut uni = 0.0f64;
    for i in 0..n {
        let p = pred[i];
        let t = target[i];
        l1_sum += f64::from((p - t).abs());
        // Soft IoU（连续值，避免硬阈值梯度突变）
        let pm = ((p - 0.08) / 0.35).clamp(0.0, 1.0);
        let tm = ((t - 0.08) / 0.35).clamp(0.0, 1.0);
        inter += f64::from(pm.min(tm));
        uni += f64::from(pm.max(tm));
    }
    let l1_fine = (l1_sum / n as f64) as f32;
    let soft_iou = if uni > 1e-3 {
        (inter / uni) as f32
    } else {
        0.0
    };

    // 2×2 降采样粗尺度 L1（提供更宽的轨迹平移吸引盆）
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

    FitLossMetrics {
        total_loss,
        l1_fine,
        l1_coarse,
        soft_iou,
        halo_diff,
        smooth_reg,
    }
}

/// 外环材料搜索专用损失：在骨架尚未逐笔精修前，优先用 Soft IoU + 墨迹覆盖率 + 均值墨浓解耦笔宽与墨色，
/// 避免未对齐笔画在细尺度 L1 下把整帖笔宽压瘦、墨色压淡。
fn evaluate_outer_material_loss(
    pred: &[f32],
    target: &[f32],
    target_stats: InkImageStats,
    size: usize,
) -> f32 {
    let m = evaluate_fit_loss(pred, target, target_stats, size, 0.0);
    let pred_stats = compute_ink_image_stats(pred, size);
    let cov_diff = (pred_stats.coverage_ratio - target_stats.coverage_ratio).abs();
    let ink_diff = (pred_stats.mean_ink - target_stats.mean_ink).abs();
    (1.0 - m.soft_iou) * 0.65
        + cov_diff * 0.55
        + ink_diff * 0.45
        + m.l1_coarse * 0.65
        + m.l1_fine * 0.45
        + m.halo_diff * 0.08
}

/// Zhang-Suen 细化 + 局部距离变换（EDT）中轴笔画追踪：
/// 面向狂草连笔（如怀素《苦笋帖》）及碑刻异体字，当标准骨架先验拓扑失配时，
/// 直接从墨迹连续吸光度图提取 1px 中轴路径并将局部笔画半径反演为压感与笔宽曲线。
fn extract_strokes_from_ink_skeleton(target_ink: &[f32], size: usize) -> Vec<PlannedStroke> {
    let n = size * size;
    if size < 16 || target_ink.len() < n {
        return Vec::new();
    }

    let mut active_vals: Vec<f32> = target_ink.iter().copied().filter(|&v| v > 0.08).collect();
    if active_vals.len() < 16 {
        return Vec::new();
    }
    active_vals.sort_by(|a, b| a.total_cmp(b));
    let p90 = active_vals[((active_vals.len() * 90) / 100).min(active_vals.len() - 1)];
    let thresh = (p90 * 0.30).clamp(0.16, 0.42);

    let mut mask = vec![0u8; n];
    for (slot, &val) in mask.iter_mut().zip(target_ink.iter().take(n)) {
        if val >= thresh {
            *slot = 1;
        }
    }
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

    let mut dist = vec![0.0f32; n];
    for (d, &m) in dist.iter_mut().zip(closed.iter()) {
        *d = if m != 0 { 999.0 } else { 0.0 };
    }
    for y in 1..size - 1 {
        for x in 1..size - 1 {
            let idx = y * size + x;
            if dist[idx] > 0.0 {
                let mut d = dist[idx];
                d = d.min(dist[idx - 1] + 1.0);
                d = d.min(dist[idx - size] + 1.0);
                d = d.min(dist[idx - size - 1] + 1.414);
                d = d.min(dist[idx - size + 1] + 1.414);
                dist[idx] = d;
            }
        }
    }
    for y in (1..size - 1).rev() {
        for x in (1..size - 1).rev() {
            let idx = y * size + x;
            if dist[idx] > 0.0 {
                let mut d = dist[idx];
                d = d.min(dist[idx + 1] + 1.0);
                d = d.min(dist[idx + size] + 1.0);
                d = d.min(dist[idx + size + 1] + 1.414);
                d = d.min(dist[idx + size - 1] + 1.414);
                dist[idx] = d.min(24.0);
            }
        }
    }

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
        if path.len() >= 4 {
            raw_paths.push(path);
        }
    }

    if raw_paths.is_empty() {
        return Vec::new();
    }

    raw_paths.sort_by(|a, b| {
        let sa: f32 = a.iter().map(|p| p.2).sum();
        let sb: f32 = b.iter().map(|p| p.2).sum();
        sb.total_cmp(&sa)
    });
    raw_paths.truncate(16);
    raw_paths.sort_by(|a, b| {
        let ay = a[0].1;
        let by = b[0].1;
        ((ay / 16.0).floor() as i32, a[0].0 as i32)
            .cmp(&((by / 16.0).floor() as i32, b[0].0 as i32))
    });

    let mut strokes = Vec::with_capacity(raw_paths.len());
    let mut time_ms = 0.0f32;
    for (si, raw) in raw_paths.iter().enumerate() {
        let mut sm = raw.clone();
        for i in 1..raw.len() - 1 {
            sm[i].0 = 0.25 * raw[i - 1].0 + 0.5 * raw[i].0 + 0.25 * raw[i + 1].0;
            sm[i].1 = 0.25 * raw[i - 1].1 + 0.5 * raw[i].1 + 0.25 * raw[i + 1].1;
            sm[i].2 = 0.25 * raw[i - 1].2 + 0.5 * raw[i].2 + 0.25 * raw[i + 1].2;
        }
        let target_pts = (sm.len() / 3).clamp(6, 22);
        let mut widths: Vec<f32> = sm.iter().map(|p| p.2 * 2.1).collect();
        widths.sort_by(|a, b| a.total_cmp(b));
        let base_brush = widths[((widths.len() * 75) / 100).min(widths.len() - 1)].clamp(3.2, 26.0);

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
            let local_w = (r * 2.1).clamp(1.6, 36.0);
            let pressure = (local_w / base_brush).clamp(0.22, 1.0);
            let speed = (380.0 * (1.15 - pressure * 0.55)).clamp(90.0, 520.0);
            let dwell = if k == 0 || k + 1 == target_pts {
                35.0 * pressure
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
                width_scale: Some((local_w / base_brush).clamp(0.32, 1.48)),
            });
        }
        let dur = (time_ms - start_t).max(20.0);
        time_ms += 25.0;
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
    strokes
}

/// 对单笔应用 5 节点平滑残差形变（`dx[5], dy[5], press_mul[5]`）。
fn apply_stroke_knot_delta(
    base: &PlannedStroke,
    dx: &[f32; 5],
    dy: &[f32; 5],
    pm: &[f32; 5],
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 2 {
        return st;
    }
    let denom = (n - 1) as f32;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = (i as f32 / denom) * 4.0;
        let k0 = (u.floor() as usize).min(3);
        let k1 = k0 + 1;
        let f = (u - k0 as f32).clamp(0.0, 1.0);
        // Smoothstep 插值保证形变连续光滑
        let sf = f * f * (3.0 - 2.0 * f);
        let d_x = dx[k0] * (1.0 - sf) + dx[k1] * sf;
        let d_y = dy[k0] * (1.0 - sf) + dy[k1] * sf;
        let p_m = pm[k0] * (1.0 - sf) + pm[k1] * sf;
        pt.x = (pt.x + d_x).clamp(1.0, work_size - 2.0);
        pt.y = (pt.y + d_y).clamp(1.0, work_size - 2.0);
        pt.pressure = (pt.pressure * p_m).clamp(0.10, 1.0);
        if let Some(ws) = pt.width_scale.as_mut() {
            *ws = (*ws * p_m.sqrt()).clamp(0.25, 2.0);
        }
    }
    st
}

/// 将单字骨架按目标墨迹包围盒做解析仿射对齐（中心与宽高比例对齐），大幅提升热启动重合度与外环材料辨识精度。
fn align_strokes_to_target_ink_bbox(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
) {
    if strokes.is_empty() || target_ink.len() < size * size || size < 8 {
        return;
    }
    let mut tx0 = size as f32;
    let mut ty0 = size as f32;
    let mut tx1 = 0.0f32;
    let mut ty1 = 0.0f32;
    for y in 0..size {
        for x in 0..size {
            if target_ink[y * size + x] > 0.14 {
                tx0 = tx0.min(x as f32);
                ty0 = ty0.min(y as f32);
                tx1 = tx1.max(x as f32);
                ty1 = ty1.max(y as f32);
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

/// 仿射微调单字整体偏移与缩放，消除切字残留误差。
fn apply_char_affine(
    base: &[PlannedStroke],
    tx: f32,
    ty: f32,
    sx: f32,
    sy: f32,
    work_size: f32,
) -> Vec<PlannedStroke> {
    let mid = work_size * 0.5;
    base.iter()
        .map(|st| {
            let mut s = st.clone();
            s.brush_size_px = (s.brush_size_px * ((sx + sy) * 0.5)).clamp(1.4, 64.0);
            for pt in &mut s.points {
                pt.x = (mid + (pt.x - mid) * sx + tx).clamp(1.0, work_size - 2.0);
                pt.y = (mid + (pt.y - mid) * sy + ty).clamp(1.0, work_size - 2.0);
            }
            s
        })
        .collect()
}

/// 主入口：对真迹图执行完整「去底去印 → 切字 → 骨架热启动 → 外环工具拟合 → 内环 3D 轨迹精修 → 提炼 DNA」。
pub fn fit_calligraphy_plate(
    rgba: &[u8],
    width: u32,
    height: u32,
    text: &str,
    cfg: &FitCalligraphyConfig,
) -> FitPlateResult {
    let t0 = std::time::Instant::now();
    let work_size = cfg.work_size_px.clamp(64, 256);
    let ws = work_size as usize;
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();

    let plate = preprocess_calligraphy_plate(rgba, width, height);
    let mut crops = segment_plate_characters(&plate, &cfg.layout_mode, chars.len());
    if crops.len() < chars.len() {
        // 保底均分，确保每个字都有合法裁切框
        crops.clear();
        let n = chars.len().max(1);
        for i in 0..n {
            if cfg.layout_mode == "horizontal_ltr" {
                let cw = (width / n as u32).max(8);
                crops.push(CharCropBox {
                    x: (i as u32 * cw).min(width.saturating_sub(cw)),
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

    // 阶段 2：单字骨架先验 + EDT 墨脊热启动（狂草或低重合异体自动择优切换至墨迹中轴追踪拓扑）
    struct WarmChar {
        ch: char,
        topology_source: String,
        crop: CharCropBox,
        target_ink: Vec<f32>,
        stats: InkImageStats,
        strokes: Vec<PlannedStroke>,
    }

    let probe_mat = FittedMaterialParams::default();
    let warm_chars: Vec<WarmChar> = chars
        .iter()
        .enumerate()
        .map(|(idx, &ch)| {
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
            align_strokes_to_target_ink_bbox(&mut strokes, &target_ink, ws);
            let mut topology_source = "skeleton_prior".to_string();

            // 狂草书体或标准骨架初始重合度过低时，引入墨迹中轴细化追踪候选，双拓扑择优
            let prior_ink =
                render_strokes_to_ink_map(&strokes, &probe_mat, work_size, cfg.seed + idx as u64);
            let prior_m = evaluate_fit_loss(&prior_ink, &target_ink, stats, ws, 0.0);
            if cfg.script == "caoshu" || prior_m.soft_iou < 0.24 || strokes.is_empty() {
                let medial = extract_strokes_from_ink_skeleton(&target_ink, ws);
                if !medial.is_empty() {
                    let med_ink = render_strokes_to_ink_map(
                        &medial,
                        &probe_mat,
                        work_size,
                        cfg.seed + idx as u64,
                    );
                    let med_m = evaluate_fit_loss(&med_ink, &target_ink, stats, ws, 0.0);
                    if med_m.soft_iou > prior_m.soft_iou + 0.04
                        || med_m.total_loss + 0.02 < prior_m.total_loss
                    {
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
                stats,
                strokes,
            }
        })
        .collect();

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
            characters: Vec::new(),
        };
    }

    // 根据代表字水晕统计生成初始材料参数
    let avg_halo: f32 = warm_chars
        .iter()
        .map(|c| c.stats.halo_to_core_ratio)
        .sum::<f32>()
        / warm_chars.len() as f32;
    let init_mat = FittedMaterialParams {
        water_load: (0.22 + avg_halo * 0.45).clamp(0.16, 0.84),
        ..FittedMaterialParams::default()
    };

    // 记录热启动渲染与基线误差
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

    // 阶段 3a：外环（整帖级笔类 + 含水量 + 笔宽倍率 + 边缘锐度网格并行搜索）
    let sample_indices: Vec<usize> = {
        let max_reps = 4usize.min(warm_chars.len());
        (0..max_reps)
            .map(|k| (k * warm_chars.len()) / max_reps)
            .collect()
    };

    let mut outer_candidates: Vec<FittedMaterialParams> = Vec::new();
    for brush in ["maobi-langhao", "maobi-jianhao", "maobi-yanghao"] {
        for &water in &[0.18f32, 0.44, 0.72] {
            for &sz_scale in &[0.78f32, 1.0, 1.28] {
                outer_candidates.push(FittedMaterialParams {
                    brush_name: brush.into(),
                    paper_kind: "xuan_raw".into(),
                    water_load: water,
                    dry_edge_crispness: if water < 0.30 { 0.65 } else { 0.25 },
                    ink_floor_luma: 0.08,
                    tip_ink: 0.92,
                    belly_ink: 0.74,
                    size_scale: sz_scale,
                });
            }
        }
    }

    let eval_outer = |cand: &FittedMaterialParams| -> f32 {
        let mut s = 0.0f32;
        for &si in &sample_indices {
            let wc = &warm_chars[si];
            let ink = render_strokes_to_ink_map(&wc.strokes, cand, work_size, cfg.seed + si as u64);
            s += evaluate_outer_material_loss(&ink, &wc.target_ink, wc.stats, ws);
        }
        s / sample_indices.len().max(1) as f32
    };

    #[cfg(feature = "parallel")]
    let scored_outer: Vec<(f32, FittedMaterialParams)> = outer_candidates
        .into_par_iter()
        .map(|c| (eval_outer(&c), c))
        .collect();
    #[cfg(not(feature = "parallel"))]
    let scored_outer: Vec<(f32, FittedMaterialParams)> = outer_candidates
        .into_iter()
        .map(|c| (eval_outer(&c), c))
        .collect();

    let mut outer_evaluations = scored_outer.len();
    let (mut best_outer_loss, mut best_mat) = scored_outer
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap_or((f32::MAX, init_mat.clone()));

    // 外环精细坐标下降（微调 water_load / size_scale / dry_edge_crispness / tip_ink）
    for &(step_w, step_s, step_c, step_t) in &[
        (0.12f32, 0.14f32, 0.20f32, 0.10f32),
        (0.05, 0.06, 0.10, 0.05),
    ] {
        for &dw in &[-step_w, step_w] {
            let mut c = best_mat.clone();
            c.water_load = (c.water_load + dw).clamp(0.08, 0.94);
            let l = eval_outer(&c);
            outer_evaluations += 1;
            if l + 1e-4 < best_outer_loss {
                best_outer_loss = l;
                best_mat = c;
            }
        }
        for &ds in &[-step_s, step_s] {
            let mut c = best_mat.clone();
            c.size_scale = (c.size_scale + ds).clamp(0.45, 2.2);
            let l = eval_outer(&c);
            outer_evaluations += 1;
            if l + 1e-4 < best_outer_loss {
                best_outer_loss = l;
                best_mat = c;
            }
        }
        for &dc in &[-step_c, step_c] {
            let mut c = best_mat.clone();
            c.dry_edge_crispness = (c.dry_edge_crispness + dc).clamp(0.0, 0.95);
            let l = eval_outer(&c);
            outer_evaluations += 1;
            if l + 1e-4 < best_outer_loss {
                best_outer_loss = l;
                best_mat = c;
            }
        }
        for &dt in &[-step_t, step_t] {
            let mut c = best_mat.clone();
            c.tip_ink = (c.tip_ink + dt).clamp(0.35, 1.0);
            c.belly_ink = (c.tip_ink * 0.80).clamp(0.25, 0.96);
            let l = eval_outer(&c);
            outer_evaluations += 1;
            if l + 1e-4 < best_outer_loss {
                best_outer_loss = l;
                best_mat = c;
            }
        }
    }

    // 阶段 3b：内环（各单字并行：先仿射对齐，再逐笔 5 节点 3D 轨迹 & 力度曲线坐标下降）
    let fit_one_char = |(idx, wc): (usize, &WarmChar)| -> FittedCharResult {
        let seed = cfg.seed + idx as u64;
        let (warm_ink, warm_metrics) = warm_renders[idx].clone();
        let mut cur_strokes = wc.strokes.clone();
        let post_mat_ink = render_strokes_to_ink_map(&cur_strokes, &best_mat, work_size, seed);
        let post_material_metrics =
            evaluate_fit_loss(&post_mat_ink, &wc.target_ink, wc.stats, ws, 0.0);
        let mut cur_metrics = post_material_metrics;
        let mut cur_ink = post_mat_ink;
        let mut iters = 0usize;

        // 1) 单字整体仿射微调（tx, ty, sx, sy）
        let (mut tx, mut ty, mut sx, mut sy) = (0.0f32, 0.0f32, 1.0f32, 1.0f32);
        for &(step_t, step_s) in &[(6.0f32, 0.12f32), (2.4, 0.045)] {
            for &(dtx, dty, dsx, dsy) in &[
                (step_t, 0.0, 0.0, 0.0),
                (-step_t, 0.0, 0.0, 0.0),
                (0.0, step_t, 0.0, 0.0),
                (0.0, -step_t, 0.0, 0.0),
                (0.0, 0.0, step_s, 0.0),
                (0.0, 0.0, -step_s, 0.0),
                (0.0, 0.0, 0.0, step_s),
                (0.0, 0.0, 0.0, -step_s),
            ] {
                let cand = apply_char_affine(
                    &wc.strokes,
                    tx + dtx,
                    ty + dty,
                    (sx + dsx).clamp(0.75, 1.32),
                    (sy + dsy).clamp(0.75, 1.32),
                    work_size as f32,
                );
                let ink = render_strokes_to_ink_map(&cand, &best_mat, work_size, seed);
                let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, 0.0);
                iters += 1;
                if m.total_loss + 2e-4 < cur_metrics.total_loss {
                    tx += dtx;
                    ty += dty;
                    sx = (sx + dsx).clamp(0.75, 1.32);
                    sy = (sy + dsy).clamp(0.75, 1.32);
                    cur_strokes = cand;
                    cur_ink = ink;
                    cur_metrics = m;
                }
            }
        }

        // 1.5) 逐笔刚性平动 + 单笔笔宽倍率校准（优先把偏位偏旁如氵/口/月整体滑入墨脊，再做弯曲形变）
        {
            let n_st = cur_strokes.len();
            for si in 0..n_st {
                for &shift in &[7.0f32, 3.0f32] {
                    for &(sdx, sdy) in
                        &[(shift, 0.0f32), (-shift, 0.0), (0.0, shift), (0.0, -shift)]
                    {
                        let saved = cur_strokes[si].clone();
                        for pt in &mut cur_strokes[si].points {
                            pt.x = (pt.x + sdx).clamp(1.0, work_size as f32 - 2.0);
                            pt.y = (pt.y + sdy).clamp(1.0, work_size as f32 - 2.0);
                        }
                        let ink =
                            render_strokes_to_ink_map(&cur_strokes, &best_mat, work_size, seed);
                        let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, 0.0005);
                        iters += 1;
                        if m.total_loss + 2e-4 < cur_metrics.total_loss {
                            cur_ink = ink;
                            cur_metrics = m;
                        } else {
                            cur_strokes[si] = saved;
                        }
                    }
                }
                for &wmul in &[1.22f32, 0.82f32] {
                    let saved = cur_strokes[si].clone();
                    cur_strokes[si].brush_size_px =
                        (cur_strokes[si].brush_size_px * wmul).clamp(1.4, 56.0);
                    let ink = render_strokes_to_ink_map(&cur_strokes, &best_mat, work_size, seed);
                    let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, 0.0004);
                    iters += 1;
                    if m.total_loss + 2e-4 < cur_metrics.total_loss {
                        cur_ink = ink;
                        cur_metrics = m;
                    } else {
                        cur_strokes[si] = saved;
                    }
                }
            }
        }

        // 2) 逐笔 5 节点 B 样条残差精修（先起/中/收三关键节点，后续细调 5 节点）
        let passes = cfg.inner_passes.clamp(1, 5);
        for pass in 0..passes {
            let decay = 0.52f32.powi(pass as i32);
            let step_xy = (4.8 * decay).max(0.9);
            let step_p = (0.18 * decay).max(0.05);
            let n_st = cur_strokes.len();
            for si in 0..n_st {
                // 关键节点：pass 0 调起/中/收 3 节点（0,2,4），后续细调 5 节点
                let knots: &[usize] = if pass == 0 {
                    &[0, 2, 4]
                } else {
                    &[0, 1, 2, 3, 4]
                };
                for &k in knots {
                    for &(ddx, ddy, dpm) in &[
                        (step_xy, 0.0f32, 1.0f32),
                        (-step_xy, 0.0, 1.0),
                        (0.0, step_xy, 1.0),
                        (0.0, -step_xy, 1.0),
                        (0.0, 0.0, 1.0 + step_p),
                        (0.0, 0.0, (1.0 - step_p).max(0.55)),
                    ] {
                        let mut dx = [0.0f32; 5];
                        let mut dy = [0.0f32; 5];
                        let mut pm = [1.0f32; 5];
                        dx[k] = ddx;
                        dy[k] = ddy;
                        pm[k] = dpm;
                        let saved = cur_strokes[si].clone();
                        cur_strokes[si] =
                            apply_stroke_knot_delta(&saved, &dx, &dy, &pm, work_size as f32);
                        let reg = (ddx.abs() + ddy.abs()) * 0.0004 + (dpm - 1.0).abs() * 0.001;
                        let ink =
                            render_strokes_to_ink_map(&cur_strokes, &best_mat, work_size, seed);
                        let m = evaluate_fit_loss(&ink, &wc.target_ink, wc.stats, ws, reg);
                        iters += 1;
                        if m.total_loss + 1.5e-4 < cur_metrics.total_loss {
                            cur_ink = ink;
                            cur_metrics = m;
                        } else {
                            cur_strokes[si] = saved;
                        }
                    }
                }
            }
        }

        // 将最终 size_scale 写回每笔 brush_size_px，确保导出 JSON 可直接 1:1 回放
        for st in &mut cur_strokes {
            st.brush_size_px = ((st.brush_size_px * best_mat.size_scale) * 10.0).round() / 10.0;
        }

        FittedCharResult {
            ch: wc.ch.to_string(),
            topology_source: wc.topology_source.clone(),
            crop_box: wc.crop,
            target_stats: wc.stats,
            warm_start_metrics: warm_metrics,
            post_material_metrics,
            final_metrics: cur_metrics,
            iterations: iters,
            strokes: cur_strokes,
            target_work_ink: wc.target_ink.clone(),
            warm_work_ink: warm_ink,
            final_work_ink: cur_ink,
        }
    };

    #[cfg(feature = "parallel")]
    let fitted_chars: Vec<FittedCharResult> = warm_chars
        .iter()
        .enumerate()
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(fit_one_char)
        .collect();
    #[cfg(not(feature = "parallel"))]
    let fitted_chars: Vec<FittedCharResult> =
        warm_chars.iter().enumerate().map(fit_one_char).collect();

    let mut fitted_chars = fitted_chars;

    // 阶段 3c：对齐后材料复校（在已精准对齐的轨迹上微调 size_scale / tip_ink / water_load，进一步贴合真迹粗细与墨色）
    let mut aligned_loss: f32 = fitted_chars
        .iter()
        .map(|c| c.final_metrics.total_loss)
        .sum::<f32>()
        / fitted_chars.len().max(1) as f32;
    let eval_aligned_mat = |chars_ref: &[FittedCharResult],
                            cand: &FittedMaterialParams|
     -> (f32, Vec<(Vec<f32>, FitLossMetrics)>) {
        let mut renders = Vec::with_capacity(chars_ref.len());
        let mut s = 0.0f32;
        for (idx, fc) in chars_ref.iter().enumerate() {
            let ink =
                render_strokes_to_ink_map(&fc.strokes, cand, work_size, cfg.seed + idx as u64);
            let m = evaluate_fit_loss(&ink, &fc.target_work_ink, fc.target_stats, ws, 0.0);
            s += m.total_loss;
            renders.push((ink, m));
        }
        (s / chars_ref.len().max(1) as f32, renders)
    };
    let polish_deltas: &[(f32, f32, f32)] = &[
        (0.14, 0.0, 0.0),
        (-0.14, 0.0, 0.0),
        (0.06, 0.0, 0.0),
        (-0.06, 0.0, 0.0),
        (0.0, 0.10, 0.0),
        (0.0, -0.10, 0.0),
        (0.0, 0.0, 0.10),
        (0.0, 0.0, -0.10),
    ];
    for &(ds, dt, dw) in polish_deltas {
        let mut cand = best_mat.clone();
        cand.size_scale = (cand.size_scale + ds).clamp(0.45, 2.2);
        cand.tip_ink = (cand.tip_ink + dt).clamp(0.35, 1.0);
        cand.belly_ink = (cand.tip_ink * 0.80).clamp(0.25, 0.96);
        cand.water_load = (cand.water_load + dw).clamp(0.08, 0.94);
        let (l, renders) = eval_aligned_mat(&fitted_chars, &cand);
        outer_evaluations += 1;
        if l + 1e-4 < aligned_loss {
            aligned_loss = l;
            best_mat = cand;
            for (fc, (ink, m)) in fitted_chars.iter_mut().zip(renders) {
                fc.final_work_ink = ink;
                fc.final_metrics = m;
            }
        }
    }

    // 阶段 4：聚合提炼 MasterStyleDNA + MaterialRig
    let mut dna = resolve_master_style_dna(&cfg.script, cfg.master_hint.as_deref());
    dna.id = format!("fitted_{}", cfg.script);
    dna.display_name = format!("真迹逆向拟合 ({})", cfg.script);
    let mut heng_w_sum = 0.0f32;
    let mut heng_cnt = 0usize;
    let mut shu_w_sum = 0.0f32;
    let mut shu_cnt = 0usize;
    for fc in &fitted_chars {
        for st in &fc.strokes {
            match st.kind {
                StrokeKind::Heng => {
                    heng_w_sum += st.brush_size_px;
                    heng_cnt += 1;
                }
                StrokeKind::Shu => {
                    shu_w_sum += st.brush_size_px;
                    shu_cnt += 1;
                }
                _ => {}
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
        characters: fitted_chars,
    }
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

        // 第 4 列：误差热力图（绿=重合，红=多画，蓝=漏画）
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
                        // 多画（偏红）
                        let s = (diff * 2.2).clamp(0.0, 1.0);
                        (235, (210.0 * (1.0 - s)) as u8, (200.0 * (1.0 - s)) as u8)
                    } else {
                        // 漏画（偏蓝）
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
