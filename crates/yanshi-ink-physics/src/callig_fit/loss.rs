//! 渲染缓存、增量代理光栅化（IncrementalSurrogate）、目标场（TargetField）与拟合损失评估。

use super::*;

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

pub(super) struct FitRenderScratch {
    pub(super) seed: u64,
    pub(super) work_size: u32,
    pub(super) paper_kind: XuanPaperKind,
    pub(super) world: InkPhysicsWorld,
    pub(super) white_base: Vec<u8>,
    pub(super) rgba_buf: Vec<u8>,
    pub(super) pts_buf: Vec<StrokeSamplePoint>,
}

impl FitRenderScratch {
    pub(super) fn new(seed: u64, work_size: u32, paper_kind: XuanPaperKind) -> Self {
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

    pub(super) fn prepare(&mut self, seed: u64, work_size: u32, paper_kind: XuanPaperKind) {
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

pub(super) const FIT_RENDER_SCRATCH_POOL_CAP: usize = 8;

std::thread_local! {
    static FIT_RENDER_SCRATCH_POOL: std::cell::RefCell<Vec<FitRenderScratch>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn take_fit_render_scratch(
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

pub(super) fn return_fit_render_scratch(scratch: FitRenderScratch) {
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
pub(super) struct PhysStrokePatch {
    pub(super) x0: usize,
    pub(super) y0: usize,
    pub(super) x1: usize,
    pub(super) y1: usize,
    pub(super) data: Vec<f32>,
}

impl PhysStrokePatch {
    pub(super) fn empty() -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: 0,
            y1: 0,
            data: Vec::new(),
        }
    }
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0 || self.data.is_empty()
    }
}

/// 仅对单根笔画的真实物理 `dirty_rect` 进行合成与亮度提取，复用线程局部宣纸纤维缓存与像素缓冲。
pub(super) fn render_single_stroke_patch_tls(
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
pub(super) fn evaluate_fit_loss_with_stats(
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
        // 灰度软边/渗晕与飞白对总损失权重提高，避免只用实墨硬边覆盖淡虚轮廓。
        + halo_diff * 0.30
        + feibai_diff * 0.25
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
pub(super) fn evaluate_outer_material_loss_with_metrics(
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
        + m.halo_diff * 0.38;
    (outer, m)
}

/// 外环材料搜索专用损失。
pub(super) fn evaluate_outer_material_loss(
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
pub(super) struct StrokePatch {
    pub(super) x0: usize,
    pub(super) y0: usize,
    pub(super) x1: usize,
    pub(super) y1: usize,
    pub(super) vals: Vec<f32>,
}

impl StrokePatch {
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
}

/// 预计算的目标真迹势场（含 Soft Mask 与外部欧氏距离场 EDT，引导偏位笔画快速吸附墨脊）。
pub(super) struct TargetField {
    pub(super) size: usize,
    pub(super) ink: Vec<f32>,
    pub(super) soft_mask: Vec<f32>,
    /// 非墨像素到最近真迹墨迹的归一化距离 [0, 1]（最大截断 24px）
    pub(super) out_dist: Vec<f32>,
}

impl TargetField {
    pub(super) fn new(target_ink: &[f32], size: usize) -> Self {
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
pub(super) fn rasterize_stroke_surrogate(
    st: &PlannedStroke,
    size_scale: f32,
    ink_density: f32,
    size: usize,
) -> StrokePatch {
    let mut patch = StrokePatch::default();
    rasterize_stroke_surrogate_into(st, size_scale, ink_density, size, &mut patch);
    patch
}

pub(super) fn rasterize_stroke_surrogate_into(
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
    // 标定有效半径系数（与 InkPhysicsWorld 毛笔直径对齐），允许细丝下探至亚像素并通过通量守恒核保梯度
    let base_w = (st.brush_size_px * size_scale).clamp(0.40, 64.0);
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
    let mut stack_flux = [1.0f32; 64];
    let mut heap_flux: Vec<f32>;
    let flux_gains: &mut [f32] = if n_pts <= 64 {
        &mut stack_flux[..n_pts]
    } else {
        heap_flux = vec![1.0f32; n_pts];
        &mut heap_flux
    };
    for (i, pt) in st.points.iter().enumerate() {
        let p = pt.pressure.clamp(0.08, 1.0);
        let w = if let Some(wscl) = pt.width_scale {
            (base_w * wscl * (0.58 + 0.42 * p)).clamp(0.28, 56.0)
        } else {
            (base_w * (0.32 + 0.68 * p)).clamp(0.28, 56.0)
        };
        let r_phys = (w * 0.43).clamp(0.12, 26.0);
        // 亚像素细丝（< 0.60px）采用等效 0.60px 核 + 积分墨通量守恒衰减，防止粗尺度截断丢梯度且不影响常规笔画标定
        let (r, flux) = if r_phys < 0.60 {
            (0.60_f32, (r_phys / 0.60_f32).clamp(0.20, 1.0))
        } else {
            (r_phys, 1.0_f32)
        };
        radii[i] = r;
        flux_gains[i] = flux;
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
        let f0 = flux_gains[seg];
        let df = flux_gains[seg + 1] - f0;
        let seg_max_density = density * f0.max(flux_gains[seg + 1]);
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
                if *slot >= seg_max_density {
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
                    let eff_density = density * (f0 + df * t);
                    let r_inner = r_pad - INV_AA;
                    if r_inner > 0.0 && d2 <= r_inner * r_inner {
                        if eff_density > *slot {
                            *slot = eff_density;
                        }
                    } else {
                        let cov = ((r_pad - d2.sqrt()) * 0.72).clamp(0.0, 1.0) * eff_density;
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
pub(super) fn eval_strokes_surrogate_loss_reuse(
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
pub(super) struct IncrementalSurrogate<'a> {
    pub(super) field: &'a TargetField,
    pub(super) size_scale: f32,
    pub(super) ink_density: f32,
    pub(super) patches: Vec<StrokePatch>,
    /// 除当前活动笔画之外的静态合成底图
    pub(super) bg: Vec<f32>,
    /// 当前完整画布的 4 个精确累加统计量
    pub(super) l1_sum: f64,
    pub(super) inter_sum: f64,
    pub(super) uni_sum: f64,
    pub(super) dist_pen_sum: f64,
}

impl<'a> IncrementalSurrogate<'a> {
    pub(super) fn new(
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

    pub(super) fn compose_all(&self) -> Vec<f32> {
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

    pub(super) fn recompute_full_metrics(&mut self) {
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
    pub(super) fn loss_from_sums(&self, l1: f64, inter: f64, uni: f64, dpen: f64, reg: f32) -> f32 {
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
    pub(super) fn current_loss(&self) -> f32 {
        self.loss_from_sums(
            self.l1_sum,
            self.inter_sum,
            self.uni_sum,
            self.dist_pen_sum,
            0.0,
        )
    }

    /// 为优化第 `active_idx` 根笔画预合成其余 `N-1` 根笔画的静态底图。
    pub(super) fn prepare_bg_excluding(&mut self, active_idx: usize) {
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
    pub(super) fn eval_patch_delta(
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
    pub(super) fn commit_patch(
        &mut self,
        active_idx: usize,
        patch: StrokePatch,
        sums: (f64, f64, f64, f64),
    ) {
        self.patches[active_idx] = patch;
        self.l1_sum = sums.0;
        self.inter_sum = sums.1;
        self.uni_sum = sums.2;
        self.dist_pen_sum = sums.3;
    }
}

/// 检测目标墨迹中的封闭内部留白孔隙（如「田」「口」「日」「畫」「幅」「翁」「百」「白」的字肚留白）。
/// 从四边边界对 `target < 0.24` 做 4-连通泛洪，未被触达的背景像素即为内部留白孔隙；同时返回面积 ≥ 4px 的独立孔隙个数。
pub(super) fn compute_internal_white_counter_mask(target: &[f32], ws: usize) -> (Vec<bool>, usize) {
    let n = ws * ws;
    if ws < 8 || target.len() < n {
        return (vec![false; n], 0);
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (ws as u64);
    for &v in &target[..n] {
        h ^= v.to_bits() as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    thread_local! {
        #[allow(clippy::type_complexity)]
        static COUNTER_MASK_CACHE: std::cell::RefCell<Option<(usize, u64, Vec<bool>, usize)>> =
            const { std::cell::RefCell::new(None) };
    }
    if let Some(hit) = COUNTER_MASK_CACHE.with(|c| {
        let borrow = c.borrow();
        if let Some((cws, ch, ref cmask, choles)) = *borrow {
            if cws == ws && ch == h {
                return Some((cmask.clone(), choles));
            }
        }
        None
    }) {
        return hit;
    }
    let res = compute_internal_white_counter_mask_uncached(target, ws);
    COUNTER_MASK_CACHE.with(|c| {
        *c.borrow_mut() = Some((ws, h, res.0.clone(), res.1));
    });
    res
}

fn compute_internal_white_counter_mask_uncached(target: &[f32], ws: usize) -> (Vec<bool>, usize) {
    let n = ws * ws;
    let thresh = 0.24f32;
    let mut exterior = vec![false; n];
    let mut queue: Vec<usize> = Vec::with_capacity(ws * 4);
    for x in 0..ws {
        let top = x;
        if target[top] < thresh && !exterior[top] {
            exterior[top] = true;
            queue.push(top);
        }
        let bot = (ws - 1) * ws + x;
        if target[bot] < thresh && !exterior[bot] {
            exterior[bot] = true;
            queue.push(bot);
        }
    }
    for y in 0..ws {
        let left = y * ws;
        if target[left] < thresh && !exterior[left] {
            exterior[left] = true;
            queue.push(left);
        }
        let right = y * ws + (ws - 1);
        if target[right] < thresh && !exterior[right] {
            exterior[right] = true;
            queue.push(right);
        }
    }
    let mut head = 0usize;
    while head < queue.len() {
        let idx = queue[head];
        head += 1;
        let x = idx % ws;
        let y = idx / ws;
        if x > 0 {
            let ni = idx - 1;
            if !exterior[ni] && target[ni] < thresh {
                exterior[ni] = true;
                queue.push(ni);
            }
        }
        if x + 1 < ws {
            let ni = idx + 1;
            if !exterior[ni] && target[ni] < thresh {
                exterior[ni] = true;
                queue.push(ni);
            }
        }
        if y > 0 {
            let ni = idx - ws;
            if !exterior[ni] && target[ni] < thresh {
                exterior[ni] = true;
                queue.push(ni);
            }
        }
        if y + 1 < ws {
            let ni = idx + ws;
            if !exterior[ni] && target[ni] < thresh {
                exterior[ni] = true;
                queue.push(ni);
            }
        }
    }
    let mut mask = vec![false; n];
    for i in 0..n {
        if !exterior[i] && target[i] < thresh {
            mask[i] = true;
        }
    }
    // 统计有效独立内部留白孔隙数量（面积 >= 4px）
    let mut visited = vec![false; n];
    let mut hole_count = 0usize;
    let min_hole_area = (n / 1600).max(4);
    for i in 0..n {
        if !mask[i] || visited[i] {
            continue;
        }
        visited[i] = true;
        queue.clear();
        queue.push(i);
        let mut h2 = 0usize;
        while h2 < queue.len() {
            let cur = queue[h2];
            h2 += 1;
            let cx = cur % ws;
            let cy = cur / ws;
            let nbrs = [
                (cx > 0).then_some(cur.wrapping_sub(1)),
                (cx + 1 < ws).then_some(cur + 1),
                (cy > 0).then_some(cur.wrapping_sub(ws)),
                (cy + 1 < ws).then_some(cur + ws),
            ];
            for ni in nbrs.into_iter().flatten() {
                if mask[ni] && !visited[ni] {
                    visited[ni] = true;
                    queue.push(ni);
                }
            }
        }
        if queue.len() >= min_hole_area {
            hole_count += 1;
        }
    }
    (mask, hole_count)
}

/// 计算预测墨迹对目标内部留白孔隙的“糊死”比例（0.0 = 完全保留留白，1.0 = 全部涂黑）。
pub(super) fn compute_counter_clog_ratio(pred: &[f32], counter_mask: &[bool]) -> f32 {
    let n = pred.len().min(counter_mask.len());
    let mut total = 0usize;
    let mut clogged = 0.0f32;
    for i in 0..n {
        if counter_mask[i] {
            total += 1;
            if pred[i] > 0.28 {
                clogged += ((pred[i] - 0.28) / 0.45).clamp(0.0, 1.0);
            }
        }
    }
    if total == 0 {
        0.0
    } else {
        clogged / total as f32
    }
}

/// O(ws^2) 精确可分离二值膨胀（行前缀和 + 行主序纵向滑窗，复杂度与 radius 无关）。
fn dilate_binary_separable(src: &[u8], ws: usize, radius: usize) -> Vec<u8> {
    let n = ws * ws;
    let mut horiz = vec![0u8; n];
    let mut pref = vec![0u32; ws + 1];
    for y in 0..ws {
        let row = y * ws;
        pref[0] = 0;
        for x in 0..ws {
            pref[x + 1] = pref[x] + u32::from(src[row + x] != 0);
        }
        for x in 0..ws {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius).min(ws - 1);
            if pref[x1 + 1] > pref[x0] {
                horiz[row + x] = 1;
            }
        }
    }
    let mut dst = vec![0u8; n];
    let mut col_cnt = vec![0u32; ws];
    let init_hi = radius.min(ws - 1);
    for y in 0..=init_hi {
        let row = y * ws;
        for x in 0..ws {
            col_cnt[x] += u32::from(horiz[row + x]);
        }
    }
    for y in 0..ws {
        let row = y * ws;
        for x in 0..ws {
            if col_cnt[x] > 0 {
                dst[row + x] = 1;
            }
        }
        let add_y = y + radius + 1;
        if add_y < ws {
            let add_row = add_y * ws;
            for x in 0..ws {
                col_cnt[x] += u32::from(horiz[add_row + x]);
            }
        }
        if y >= radius {
            let sub_row = (y - radius) * ws;
            for x in 0..ws {
                col_cnt[x] -= u32::from(horiz[sub_row + x]);
            }
        }
    }
    dst
}

/// 在二值墨迹掩码 `is_ink`（1=墨，0=纸白）上检测封闭内部留白孔隙，返回 `(hole_mask, hole_count)`。
fn compute_internal_white_counter_mask_binary(is_ink: &[u8], ws: usize) -> (Vec<u8>, usize) {
    let n = ws * ws;
    let mut exterior = vec![0u8; n];
    let mut queue: Vec<usize> = Vec::with_capacity(ws * 4);
    for x in 0..ws {
        let top = x;
        if is_ink[top] == 0 && exterior[top] == 0 {
            exterior[top] = 1;
            queue.push(top);
        }
        let bot = (ws - 1) * ws + x;
        if is_ink[bot] == 0 && exterior[bot] == 0 {
            exterior[bot] = 1;
            queue.push(bot);
        }
    }
    for y in 0..ws {
        let left = y * ws;
        if is_ink[left] == 0 && exterior[left] == 0 {
            exterior[left] = 1;
            queue.push(left);
        }
        let right = y * ws + (ws - 1);
        if is_ink[right] == 0 && exterior[right] == 0 {
            exterior[right] = 1;
            queue.push(right);
        }
    }
    let mut head = 0usize;
    while head < queue.len() {
        let idx = queue[head];
        head += 1;
        let x = idx % ws;
        let y = idx / ws;
        if x > 0 {
            let ni = idx - 1;
            if exterior[ni] == 0 && is_ink[ni] == 0 {
                exterior[ni] = 1;
                queue.push(ni);
            }
        }
        if x + 1 < ws {
            let ni = idx + 1;
            if exterior[ni] == 0 && is_ink[ni] == 0 {
                exterior[ni] = 1;
                queue.push(ni);
            }
        }
        if y > 0 {
            let ni = idx - ws;
            if exterior[ni] == 0 && is_ink[ni] == 0 {
                exterior[ni] = 1;
                queue.push(ni);
            }
        }
        if y + 1 < ws {
            let ni = idx + ws;
            if exterior[ni] == 0 && is_ink[ni] == 0 {
                exterior[ni] = 1;
                queue.push(ni);
            }
        }
    }
    let mut mask = vec![0u8; n];
    let mut has_any = false;
    for i in 0..n {
        if exterior[i] == 0 && is_ink[i] == 0 {
            mask[i] = 1;
            has_any = true;
        }
    }
    if !has_any {
        return (mask, 0);
    }
    let mut visited = vec![0u8; n];
    let mut hole_count = 0usize;
    let min_hole_area = (n / 1600).max(4);
    for i in 0..n {
        if mask[i] == 0 || visited[i] != 0 {
            continue;
        }
        visited[i] = 1;
        queue.clear();
        queue.push(i);
        let mut h2 = 0usize;
        while h2 < queue.len() {
            let cur = queue[h2];
            h2 += 1;
            let cx = cur % ws;
            let cy = cur / ws;
            if cx > 0 {
                let ni = cur - 1;
                if mask[ni] != 0 && visited[ni] == 0 {
                    visited[ni] = 1;
                    queue.push(ni);
                }
            }
            if cx + 1 < ws {
                let ni = cur + 1;
                if mask[ni] != 0 && visited[ni] == 0 {
                    visited[ni] = 1;
                    queue.push(ni);
                }
            }
            if cy > 0 {
                let ni = cur - ws;
                if mask[ni] != 0 && visited[ni] == 0 {
                    visited[ni] = 1;
                    queue.push(ni);
                }
            }
            if cy + 1 < ws {
                let ni = cur + ws;
                if mask[ni] != 0 && visited[ni] == 0 {
                    visited[ni] = 1;
                    queue.push(ni);
                }
            }
        }
        if queue.len() >= min_hole_area {
            hole_count += 1;
        }
    }
    (mask, hole_count)
}

/// 线程局部直接映射缓存，避免批量 harvest / refine 对同一墨迹图重复运行闭运算与泛洪。
#[derive(Clone, Copy)]
struct InternalWhiteCacheSlot {
    ws: usize,
    ink_px: usize,
    h1: u64,
    h2: u64,
    ratio: f32,
}

impl Default for InternalWhiteCacheSlot {
    fn default() -> Self {
        Self {
            ws: 0,
            ink_px: 0,
            h1: 0,
            h2: 0,
            ratio: 0.0,
        }
    }
}

thread_local! {
    static INTERNAL_WHITE_CACHE: std::cell::RefCell<[InternalWhiteCacheSlot; 64]> =
        std::cell::RefCell::new([InternalWhiteCacheSlot::default(); 64]);
}

/// 计算墨迹图像内部封闭留白占“字形占用面积（墨迹 + 内部留白）”的比例（0.0..1.0）。
/// 用于 `QualityMetricsIr::internal_white_ratio` 诊断“口/日/田/畫/幅”等闭口字是否糊死。
pub fn compute_internal_white_ratio(ink: &[f32], ws: usize) -> f32 {
    let n = ws * ws;
    if ws < 8 || ink.len() < n {
        return 0.0;
    }
    // 单遍构建二值墨迹掩码 + 包围盒 + 128-bit 内容哈希，供快速剪枝与线程局部缓存命中
    let mut is_ink = vec![0u8; n];
    let mut ink_px = 0usize;
    let mut min_x = ws;
    let mut max_x = 0usize;
    let mut min_y = ws;
    let mut max_y = 0usize;
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut word: u64 = 0;
    let mut bit: u32 = 0;
    for y in 0..ws {
        let row = y * ws;
        for x in 0..ws {
            let idx = row + x;
            if ink[idx] >= 0.24 {
                is_ink[idx] = 1;
                ink_px += 1;
                if x < min_x {
                    min_x = x;
                }
                if x > max_x {
                    max_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                if y > max_y {
                    max_y = y;
                }
                word |= 1u64 << bit;
            }
            bit += 1;
            if bit == 64 {
                h1 = (h1 ^ word).wrapping_mul(0x0000_0100_0000_01b3);
                h2 = (h2.rotate_left(17) ^ word).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                word = 0;
                bit = 0;
            }
        }
    }
    if bit > 0 {
        h1 = (h1 ^ word).wrapping_mul(0x0000_0100_0000_01b3);
        h2 = (h2.rotate_left(17) ^ word).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    }

    // 极简无字怀剪枝：墨像素过少或包围盒窄于 3x3 不可能围合内部孔隙
    if ink_px < 12 || max_x.saturating_sub(min_x) < 2 || max_y.saturating_sub(min_y) < 2 {
        return 0.0;
    }

    let slot_idx = ((h1 ^ h2) as usize) & 63;
    let cached = INTERNAL_WHITE_CACHE.with(|c| {
        let s = c.borrow()[slot_idx];
        if s.ws == ws && s.ink_px == ink_px && s.h1 == h1 && s.h2 == h2 {
            Some(s.ratio)
        } else {
            None
        }
    });
    if let Some(r) = cached {
        return r;
    }

    let (mut mask, holes) = compute_internal_white_counter_mask_binary(&is_ink, ws);
    // 书法笔画搭接处常有 ~1.5% 字框宽的透气细缝导致 4-连通泛洪漏入字肚（如「田」「國」）；
    // 若严格封闭检出 0 个孔隙，则按分辨率等比半径（64→1, 128→2, 256→4）做 O(ws^2) 精确可分离二值闭运算
    // 密封搭接细缝后检测孔隙，再将孔隙掩码回膨并与原始非墨像素求交。
    if holes == 0 {
        let radius = (ws / 64).clamp(1, 4);
        let sealed = dilate_binary_separable(&is_ink, ws, radius);
        let (sealed_mask, sealed_holes) = compute_internal_white_counter_mask_binary(&sealed, ws);
        if sealed_holes > 0 {
            mask = dilate_binary_separable(&sealed_mask, ws, radius);
        }
    }
    let mut internal_white = 0usize;
    for i in 0..n {
        if mask[i] != 0 && is_ink[i] == 0 {
            internal_white += 1;
        }
    }
    let denom = internal_white + ink_px;
    let ratio = if denom == 0 {
        0.0
    } else {
        (internal_white as f32 / denom as f32).clamp(0.0, 1.0)
    };
    INTERNAL_WHITE_CACHE.with(|c| {
        c.borrow_mut()[slot_idx] = InternalWhiteCacheSlot {
            ws,
            ink_px,
            h1,
            h2,
            ratio,
        };
    });
    ratio
}

/// 计算拟合墨迹与目标墨迹的总墨量比值（`pred_mass / target_mass`）。
pub(super) fn compute_ink_mass_ratio(pred: &[f32], target: &[f32]) -> f32 {
    let n = pred.len().min(target.len());
    let mut p_sum = 0.0f64;
    let mut t_sum = 0.0f64;
    for i in 0..n {
        if pred[i] > 0.15 {
            p_sum += f64::from(pred[i]);
        }
        if target[i] > 0.15 {
            t_sum += f64::from(target[i]);
        }
    }
    if t_sum <= 1e-3 {
        1.0
    } else {
        (p_sum / t_sum) as f32
    }
}

/// 计算前景墨迹（`ink >= thresh`）到最近背景像素的近似欧氏距离变换（Chamfer 2-pass）。
/// 用于给单笔局部半宽提供严格几何上限，防止交叉口或紧邻笔画法线测宽失控膨胀。
pub(super) fn compute_foreground_edt(ink: &[f32], ws: usize, thresh: f32) -> Vec<f32> {
    let n = ws * ws;
    if ws < 2 || ink.len() < n {
        return vec![0.0; n];
    }
    const INF: f32 = 1e6;
    const DIAG: f32 = std::f32::consts::SQRT_2;
    let mut dt = vec![0.0f32; n];
    for i in 0..n {
        dt[i] = if ink[i] >= thresh { INF } else { 0.0 };
    }
    for y in 0..ws {
        let row = y * ws;
        for x in 0..ws {
            let mut v = dt[row + x];
            if v == 0.0 {
                continue;
            }
            if x > 0 {
                v = v.min(dt[row + x - 1] + 1.0);
            }
            if y > 0 {
                let prow = row - ws;
                v = v.min(dt[prow + x] + 1.0);
                if x > 0 {
                    v = v.min(dt[prow + x - 1] + DIAG);
                }
                if x + 1 < ws {
                    v = v.min(dt[prow + x + 1] + DIAG);
                }
            }
            dt[row + x] = v;
        }
    }
    for y in (0..ws).rev() {
        let row = y * ws;
        for x in (0..ws).rev() {
            let mut v = dt[row + x];
            if v == 0.0 {
                continue;
            }
            if x + 1 < ws {
                v = v.min(dt[row + x + 1] + 1.0);
            }
            if y + 1 < ws {
                let nrow = row + ws;
                v = v.min(dt[nrow + x] + 1.0);
                if x > 0 {
                    v = v.min(dt[nrow + x - 1] + DIAG);
                }
                if x + 1 < ws {
                    v = v.min(dt[nrow + x + 1] + DIAG);
                }
            }
            dt[row + x] = if v >= INF * 0.5 { 0.0 } else { v };
        }
    }
    dt
}

/// 复合高保真几何与物理损失分项（SDF Chamfer + 法向对齐 + 留白防堵 + 洁净 L1/IoU）。
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)]
pub struct CompositeFidelityLoss {
    pub total: f32,
    pub l1_clean: f32,
    pub soft_iou: f32,
    pub sdf_chamfer: f32,
    pub normal_align: f32,
    pub counter_clog: f32,
}

/// 评估预测墨图相对目标预计算 SDF 场与封闭留白规格的复合保真损失（石花噪点自动掩膜置零）。
pub fn eval_composite_fidelity_loss(
    pred_ink: &[f32],
    target_ink: &[f32],
    sdf_target: &crate::callig_fit::sdf_target::PrecomputedSdfTarget,
    stone_flower_mask: Option<&[bool]>,
    ws: usize,
) -> CompositeFidelityLoss {
    let n = ws * ws;
    if n == 0 || pred_ink.len() < n || target_ink.len() < n {
        return CompositeFidelityLoss::default();
    }
    let mut l1_sum = 0.0_f32;
    let mut valid_cnt = 0usize;
    let mut inter = 0.0_f32;
    let mut union = 0.0_f32;
    let mut sdf_edge_sum = 0.0_f32;
    let mut sdf_edge_cnt = 0usize;
    let mut norm_err_sum = 0.0_f32;
    let mut norm_cnt = 0usize;

    for y in 1..ws.saturating_sub(1) {
        let row = y * ws;
        for x in 1..ws.saturating_sub(1) {
            let idx = row + x;
            if stone_flower_mask
                .and_then(|m| m.get(idx))
                .copied()
                .unwrap_or(false)
            {
                continue;
            }
            let p = pred_ink[idx].clamp(0.0, 1.0);
            let t = target_ink[idx].clamp(0.0, 1.0);
            l1_sum += (p - t).abs();
            valid_cnt += 1;
            inter += p.min(t);
            union += p.max(t);

            // 在预测墨迹边界带（0.18..0.82）评估 SDF 距离误差与外法向对齐度
            if p > 0.18 && p < 0.82 && idx < sdf_target.sdf.len() {
                let d = sdf_target.sdf[idx].abs().min(12.0);
                sdf_edge_sum += d / (ws as f32 * 0.08).max(1.0);
                sdf_edge_cnt += 1;

                // 预测边界外法向 = -grad(pred_ink)
                let gx = -(pred_ink[idx + 1] - pred_ink[idx - 1]);
                let gy = -(pred_ink[idx + ws] - pred_ink[idx - ws]);
                let gl = gx.hypot(gy);
                let tnx = sdf_target.boundary_nx[idx];
                let tny = sdf_target.boundary_ny[idx];
                if gl > 0.08 && tnx * tnx + tny * tny > 0.25 {
                    let dot = ((gx / gl) * tnx + (gy / gl) * tny).clamp(-1.0, 1.0);
                    norm_err_sum += 0.5 * (1.0 - dot);
                    norm_cnt += 1;
                }
            }
        }
    }

    // 封闭中宫留白堵死惩罚：任意目标留白核心像素出现预测墨度 > 0.18 即施加重罚
    let mut counter_clog = 0.0_f32;
    if !sdf_target.counters.is_empty() {
        let mut c_pen = 0.0_f32;
        for c in &sdf_target.counters {
            let mut local_ink = 0.0_f32;
            for &px in &c.sample_pixels {
                if px < pred_ink.len() {
                    local_ink += (pred_ink[px] - 0.14).max(0.0);
                }
            }
            if !c.sample_pixels.is_empty() {
                c_pen += local_ink / c.sample_pixels.len() as f32;
            }
        }
        counter_clog = c_pen / sdf_target.counters.len() as f32;
    }

    let l1_clean = if valid_cnt > 0 {
        l1_sum / valid_cnt as f32
    } else {
        0.0
    };
    let soft_iou = if union > 1e-4 {
        (inter / union).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let sdf_chamfer = if sdf_edge_cnt > 0 {
        sdf_edge_sum / sdf_edge_cnt as f32
    } else {
        0.0
    };
    let normal_align = if norm_cnt > 0 {
        norm_err_sum / norm_cnt as f32
    } else {
        0.0
    };

    let total = 0.42 * l1_clean
        + 0.30 * (1.0 - soft_iou)
        + 0.14 * sdf_chamfer
        + 0.06 * normal_align
        + 0.22 * counter_clog;

    CompositeFidelityLoss {
        total,
        l1_clean,
        soft_iou,
        sdf_chamfer,
        normal_align,
        counter_clog,
    }
}

/// 物理校准代理前向步进：沿笔画积分 1D 笔锋滞后 ODE（Tip-Lag ODE）并返回滞后校正后的物理笔锋轨迹。
///
/// 软毫（低刚度 `stiffness`）具有更大的滞后时间常数 $    au_{    ext{lag}}$，转折处产生自然圆润拖尾；
/// 硬毫（高刚度、高 `rebound_speed`）滞后极短，转折利落。
pub fn integrate_tip_lag_ode(
    points: &[PlannedStrokePoint],
    stiffness: f32,
    rebound_speed: f32,
) -> Vec<(f32, f32)> {
    if points.is_empty() {
        return Vec::new();
    }
    let stiff = stiffness.clamp(0.15, 0.95);
    let reb = rebound_speed.clamp(0.15, 0.98);
    // 滞后特征长度（像素）：软毫约 2.8px，硬毫约 0.35px
    let lag_len = (0.25 + 2.8 * (1.0 - stiff) * (1.15 - 0.55 * reb)).clamp(0.2, 4.0);
    let mut out = Vec::with_capacity(points.len());
    let mut cx = points[0].x;
    let mut cy = points[0].y;
    out.push((cx, cy));
    for i in 1..points.len() {
        let px = points[i].x;
        let py = points[i].y;
        let ds = (px - points[i - 1].x).hypot(py - points[i - 1].y).max(0.05);
        // 精确指数积分：c_new = p + (c - p) * exp(-ds / lag_len)
        let alpha = 1.0 - (-ds / lag_len).exp();
        cx += (px - cx) * alpha;
        cy += (py - cy) * alpha;
        out.push((cx, cy));
    }
    out
}

/// 高频起收笔与折笔 32×32 ROI 局部保真损失（Sobel 边缘梯度 + SDF 距离）。
pub fn eval_tip_corner_roi_loss(
    pred_ink: &[f32],
    target_ink: &[f32],
    sdf_target: &crate::callig_fit::sdf_target::PrecomputedSdfTarget,
    strokes: &[PlannedStroke],
    ws: usize,
) -> f32 {
    if ws < 16 || pred_ink.len() < ws * ws || target_ink.len() < ws * ws || strokes.is_empty() {
        return 0.0;
    }
    let mut anchors: Vec<(f32, f32)> = Vec::with_capacity(strokes.len() * 3);
    for st in strokes {
        if let Some(p0) = st.points.first() {
            anchors.push((p0.x, p0.y));
        }
        if let Some(pn) = st.points.last() {
            anchors.push((pn.x, pn.y));
        }
        for w in st.points.windows(3) {
            let v1x = w[1].x - w[0].x;
            let v1y = w[1].y - w[0].y;
            let v2x = w[2].x - w[1].x;
            let v2y = w[2].y - w[1].y;
            let l1 = v1x.hypot(v1y);
            let l2 = v2x.hypot(v2y);
            if l1 > 1.0 && l2 > 1.0 {
                let cos = ((v1x * v2x + v1y * v2y) / (l1 * l2)).clamp(-1.0, 1.0);
                if cos < 0.76 {
                    anchors.push((w[1].x, w[1].y));
                }
            }
        }
    }
    if anchors.is_empty() {
        return 0.0;
    }
    let half_roi = (ws / 8).clamp(6, 16) as isize;
    let mut roi_sum = 0.0_f32;
    let mut roi_cnt = 0usize;
    for &(ax, ay) in anchors.iter().take(18) {
        let cx = ax.round() as isize;
        let cy = ay.round() as isize;
        let x0 = (cx - half_roi).max(1) as usize;
        let x1 = (cx + half_roi).min(ws as isize - 2) as usize;
        let y0 = (cy - half_roi).max(1) as usize;
        let y1 = (cy + half_roi).min(ws as isize - 2) as usize;
        let mut l1_acc = 0.0_f32;
        let mut grad_acc = 0.0_f32;
        let mut sdf_acc = 0.0_f32;
        let mut n_px = 0usize;
        for y in y0..=y1 {
            let row = y * ws;
            for x in x0..=x1 {
                let idx = row + x;
                let p = pred_ink[idx];
                let t = target_ink[idx];
                l1_acc += (p - t).abs();
                let pgx = pred_ink[idx + 1] - pred_ink[idx - 1];
                let pgy = pred_ink[idx + ws] - pred_ink[idx - ws];
                let tgx = target_ink[idx + 1] - target_ink[idx - 1];
                let tgy = target_ink[idx + ws] - target_ink[idx - ws];
                grad_acc += (pgx - tgx).abs() + (pgy - tgy).abs();
                if p > 0.20 && p < 0.80 && idx < sdf_target.sdf.len() {
                    sdf_acc += (sdf_target.sdf[idx].abs().min(8.0)) / 8.0;
                }
                n_px += 1;
            }
        }
        if n_px > 0 {
            let inv = 1.0 / n_px as f32;
            roi_sum +=
                0.50 * (l1_acc * inv) + 0.30 * (grad_acc * inv * 0.5) + 0.20 * (sdf_acc * inv);
            roi_cnt += 1;
        }
    }
    if roi_cnt > 0 {
        roi_sum / roi_cnt as f32
    } else {
        0.0
    }
}

/// `FitSmoothOracle` / `FastSurrogateMode` 局部 L2 残差与 7 维解析梯度聚合器，
/// 供 `yanshi-fit` 内层 Gauss-Newton 精修直接调用（< 0.15 ms / stroke）。
pub fn eval_stroke_surrogate_loss_and_grad(
    target_ink: &[f32],
    work_size: usize,
    canvas_width_mm: f32,
    params: crate::spectral_engine::SurrogateStrokeParams,
    paper_kind: crate::xuan_substrate::XuanPaperKind,
    pigment_name: &str,
) -> (f32, crate::spectral_engine::SurrogatePixelGrad) {
    use crate::spectral_engine::{
        eval_surrogate_pixel_with_jacobian, CanvasPhysicalSpec, PaperPhysicalSpec,
        SurrogatePixelGrad, TileSlotSpec,
    };

    let ws = work_size.max(1);
    let canvas =
        CanvasPhysicalSpec::from_pixels_and_width_mm(ws as u32, ws as u32, canvas_width_mm);
    let paper = PaperPhysicalSpec::for_kind(paper_kind);
    let pigment = TileSlotSpec::from_pigment_name(pigment_name);
    let dx = canvas.dx_mm();

    let r_bound = (params.base_radius_mm * 2.5 + 3.0).max(2.0);
    let x0 = (((params.x_mm - r_bound) / dx).floor() as i32).clamp(0, ws as i32 - 1) as usize;
    let x1 = (((params.x_mm + r_bound) / dx).ceil() as i32).clamp(0, ws as i32 - 1) as usize;
    let y0 = (((params.y_mm - r_bound) / dx).floor() as i32).clamp(0, ws as i32 - 1) as usize;
    let y1 = (((params.y_mm + r_bound) / dx).ceil() as i32).clamp(0, ws as i32 - 1) as usize;

    let mut loss = 0.0f64;
    let mut g = SurrogatePixelGrad::default();
    let mut cnt = 0usize;

    for py in y0..=y1 {
        let py_mm = (py as f32 + 0.5) * dx;
        for px in x0..=x1 {
            let idx = py * ws + px;
            if idx >= target_ink.len() {
                continue;
            }
            let px_mm = (px as f32 + 0.5) * dx;
            let pg = eval_surrogate_pixel_with_jacobian(px_mm, py_mm, params, paper, pigment);
            let pred_ink = (1.0 - pg.luma).clamp(0.0, 1.0);
            let err = pred_ink - target_ink[idx];
            loss += (err * err) as f64;
            let w = -2.0 * err;
            g.dl_dx += w * pg.dl_dx;
            g.dl_dy += w * pg.dl_dy;
            g.dl_dpressure += w * pg.dl_dpressure;
            g.dl_dtilt_x += w * pg.dl_dtilt_x;
            g.dl_dtilt_y += w * pg.dl_dtilt_y;
            g.dl_dwater += w * pg.dl_dwater;
            g.dl_dink_conc += w * pg.dl_dink_conc;
            cnt += 1;
        }
    }
    if cnt > 0 {
        let inv = 1.0 / (cnt as f32);
        g.luma = (loss as f32) * inv;
        g.dl_dx *= inv;
        g.dl_dy *= inv;
        g.dl_dpressure *= inv;
        g.dl_dtilt_x *= inv;
        g.dl_dtilt_y *= inv;
        g.dl_dwater *= inv;
        g.dl_dink_conc *= inv;
        ((loss as f32) * inv, g)
    } else {
        (0.0, g)
    }
}
