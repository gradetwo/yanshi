//! 模块 6：延时视频帧间实时湿墨晕染步进器（`WetBloomStepper`）。
//!
//! 让 `export_timelapse` 呈现“毛笔落下 → 抬笔移动期间，刚才那笔湿墨在生宣上继续缓缓晕开并收干”
//! 的纪录片级视觉演化，同时仅对每帧脏区调用 `scale_rgb_region` 做局部增量缩放，并保证
//! 末帧与静态 `export_png` 逐像素一致（`MAE = 0.0`）。

use crate::scale_rgb_region;
use yanshi_ink_physics::reservoir::DipInkParams;
use yanshi_ink_physics::tile_field::PixelRect;
use yanshi_ink_physics::xuan_substrate::XuanPaperKind;
use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

/// 延时视频实时湿墨晕染配置。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TimelapseBloomConfig {
    /// 是否启用帧间湿墨持续晕染（默认对 `xuan_raw` 图层为 `true`）。
    pub live_wet_bloom: bool,
    /// 每视频帧（1/30s）推进的双相流体步数（默认 `2`）。
    pub bloom_substeps_per_frame: u8,
    /// 最后一笔结束后继续演化收干的尾帧时长（秒，默认 `1.2`）。
    pub drying_tail_sec: f32,
}

impl Default for TimelapseBloomConfig {
    fn default() -> Self {
        Self {
            live_wet_bloom: true,
            bloom_substeps_per_frame: 2,
            drying_tail_sec: 1.2,
        }
    }
}

/// 单帧晕染步进结果。
#[derive(Copy, Clone, Debug)]
pub struct FrameBloomStep {
    pub dirty_rect: PixelRect,
    pub active_tiles: usize,
    pub reclaimed_tiles: usize,
}

/// 延时视频实时湿墨晕染步进器。
pub struct WetBloomStepper {
    pub config: TimelapseBloomConfig,
    pub world: InkPhysicsWorld,
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub out_w: u32,
    pub out_h: u32,
    layer_id: String,
    base_rgba: Vec<u8>,
    work_rgba: Vec<u8>,
    out_rgb: Vec<u8>,
}

impl WetBloomStepper {
    /// 构造步进器：`base_rgba` 为底纸（如生宣背景）RGBA8 像素缓冲。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        doc_seed: u64,
        layer_id: impl Into<String>,
        canvas_w: u32,
        canvas_h: u32,
        out_w: u32,
        out_h: u32,
        base_rgba: Vec<u8>,
        config: TimelapseBloomConfig,
    ) -> Self {
        let expected = canvas_w as usize * canvas_h as usize * 4;
        assert_eq!(base_rgba.len(), expected, "base_rgba 尺寸与画布不符");
        let work_rgba = base_rgba.clone();
        let mut out_rgb = vec![0u8; out_w as usize * out_h as usize * 3];
        scale_rgb_region(
            &work_rgba,
            (canvas_w, canvas_h),
            &mut out_rgb,
            (out_w, out_h),
            (0, out_h),
            (0, out_w),
        );
        Self {
            config,
            world: InkPhysicsWorld::new(doc_seed, canvas_w, canvas_h),
            canvas_w,
            canvas_h,
            out_w,
            out_h,
            layer_id: layer_id.into(),
            base_rgba,
            work_rgba,
            out_rgb,
        }
    }

    /// 同步一次 `dip_ink` 蘸墨原子。
    pub fn apply_dip_ink(&mut self, params: &DipInkParams) {
        self.world.dip_ink(params);
    }

    /// 同步一次胶矾防渗掩码涂布。
    pub fn apply_alum_stroke(
        &mut self,
        paper_kind: XuanPaperKind,
        points: &[(f32, f32)],
        radius_px: f32,
        strength: f32,
    ) {
        self.world
            .apply_alum_stroke(&self.layer_id, paper_kind, points, radius_px, strength);
    }

    /// 落笔沉积：在 `live_wet_bloom` 模式下仅推进 1 步初始渗透（留待后续视频帧持续晕开）。
    pub fn deposit_stroke(&mut self, req: &InkStrokeRequest<'_>) -> FrameBloomStep {
        let mut live_req = req.clone();
        if self.config.live_wet_bloom {
            live_req.evolve_steps = 1;
        }
        let outcome = self.world.apply_stroke(&live_req);
        self.refresh_dirty_rect(outcome.dirty_rect);
        FrameBloomStep {
            dirty_rect: outcome.dirty_rect,
            active_tiles: outcome.active_fluid_tiles,
            reclaimed_tiles: outcome.reclaimed_tiles,
        }
    }

    /// 推进 1 个视频帧的湿墨晕染，并仅对脏区调用 `scale_rgb_region` 做局部增量缩放。
    pub fn step_video_frame(&mut self) -> FrameBloomStep {
        let substeps = if self.config.live_wet_bloom {
            self.config.bloom_substeps_per_frame.max(1) as usize
        } else {
            0
        };
        if substeps == 0 || self.world.total_active_fluid_tiles() == 0 {
            return FrameBloomStep {
                dirty_rect: PixelRect::empty(),
                active_tiles: self.world.total_active_fluid_tiles(),
                reclaimed_tiles: 0,
            };
        }
        let (dirty, reclaimed, remaining) = self.world.step_active_tiles(substeps);
        self.refresh_dirty_rect(dirty);
        FrameBloomStep {
            dirty_rect: dirty,
            active_tiles: remaining,
            reclaimed_tiles: reclaimed,
        }
    }

    /// 收尾干燥演进：在 `drying_tail_sec` 时间内逐帧步进，并确保最终全部瓦片干透定影
    /// （保证末帧与静态 `export_png` 逐像素 `MAE = 0.0`）。
    /// 每生成一帧回调 `on_frame(&rgb24)`。
    pub fn finish_drying_tail<F: FnMut(&[u8])>(&mut self, fps: u32, mut on_frame: F) {
        let tail_frames =
            ((self.config.drying_tail_sec.max(0.0) * fps.max(1) as f32).round() as usize).max(1);
        for _ in 0..tail_frames {
            if self.world.total_active_fluid_tiles() == 0 {
                break;
            }
            self.step_video_frame();
            on_frame(&self.out_rgb);
        }
        if self.world.total_active_fluid_tiles() > 0 {
            let (dirty, _) = self.world.dry_all_layers(120);
            self.refresh_dirty_rect(dirty);
            on_frame(&self.out_rgb);
        }
    }

    /// 当前全分辨率合成 RGBA8 画面。
    #[inline]
    pub fn current_rgba(&self) -> &[u8] {
        &self.work_rgba
    }

    /// 当前输出分辨率 RGB24 视频帧。
    #[inline]
    pub fn current_rgb_frame(&self) -> &[u8] {
        &self.out_rgb
    }

    fn refresh_dirty_rect(&mut self, dirty: PixelRect) {
        let r = dirty.clamp_to_canvas(self.canvas_w, self.canvas_h);
        if r.is_empty() {
            return;
        }
        if let Some(layer) = self.world.layer(&self.layer_id) {
            layer.composite_rect_over_base(
                r,
                self.canvas_w,
                self.canvas_h,
                &self.base_rgba,
                &mut self.work_rgba,
            );
        }
        // 将画布脏区映射到输出视频帧的脏行/脏列，仅局部更新 RGB24
        let ow = self.out_w as u64;
        let oh = self.out_h as u64;
        let sw = self.canvas_w.max(1) as u64;
        let sh = self.canvas_h.max(1) as u64;
        let col0 = ((r.x0.max(0) as u64) * ow / sw) as u32;
        let col1 = (((r.x1.max(0) as u64) * ow).div_ceil(sw)).min(ow) as u32;
        let row0 = ((r.y0.max(0) as u64) * oh / sh) as u32;
        let row1 = (((r.y1.max(0) as u64) * oh).div_ceil(sh)).min(oh) as u32;
        scale_rgb_region(
            &self.work_rgba,
            (self.canvas_w, self.canvas_h),
            &mut self.out_rgb,
            (self.out_w, self.out_h),
            (row0, row1),
            (col0, col1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yanshi_ink_physics::bristle3d::StrokeSamplePoint;

    #[test]
    fn wet_bloom_stepper_evolves_across_frames_and_matches_static_export_zero_mae() {
        let w = 256u32;
        let h = 256u32;
        let base = vec![248u8; (w * h * 4) as usize];
        let pts = vec![
            StrokeSamplePoint {
                x: 64.0,
                y: 128.0,
                pressure: 0.9,
                tilt_x: 0.0,
                tilt_y: 0.15,
                width: None,
            },
            StrokeSamplePoint {
                x: 192.0,
                y: 128.0,
                pressure: 0.85,
                tilt_x: 0.0,
                tilt_y: 0.15,
                width: None,
            },
        ];
        let req = InkStrokeRequest {
            layer_id: "ink",
            atom_seq: 1,
            brush_name: "maobi-yanghao-wash",
            brush_slot: "primary",
            size_px: 30.0,
            points: &pts,
            use_reservoir: false,
            fallback_tip_rgb: [16, 15, 14],
            fallback_belly_rgb: [16, 15, 14],
            fallback_tip_ink: 0.85,
            fallback_belly_ink: 0.45,
            fallback_water: 0.92,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            asymmetric_feather: 0.5,
            po_mo_wet_gate: false,
            evolve_steps: 1,
        };

        // 1) 延时步进器：落笔后逐帧演化直至干燥
        let mut stepper = WetBloomStepper::new(
            2026,
            "ink",
            w,
            h,
            128,
            128,
            base.clone(),
            TimelapseBloomConfig {
                live_wet_bloom: true,
                bloom_substeps_per_frame: 2,
                drying_tail_sec: 1.5,
            },
        );
        stepper.deposit_stroke(&req);
        let frame0 = stepper.current_rgb_frame().to_vec();
        let step1 = stepper.step_video_frame();
        let frame1 = stepper.current_rgb_frame().to_vec();
        assert!(!step1.dirty_rect.is_empty(), "帧间湿墨必须持续演化产生脏区");
        assert_ne!(frame0, frame1, "抬笔后下一帧必须可见湿墨继续晕开的变化");

        let mut tail_frames = 0usize;
        stepper.finish_drying_tail(30, |_| {
            tail_frames += 1;
        });
        assert!(tail_frames > 0);
        assert_eq!(stepper.world.total_active_fluid_tiles(), 0);

        // 2) 静态干透参考：同一种子与序列直接演化至干透
        let mut static_world = InkPhysicsWorld::new(2026, w, h);
        static_world.apply_stroke(&req);
        static_world.dry_all_layers(200);
        let mut static_rgba = base.clone();
        static_world.layer("ink").unwrap().composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: w as i32,
                y1: h as i32,
            },
            w,
            h,
            &base,
            &mut static_rgba,
        );

        // 验证末帧与静态导出逐像素 MAE == 0.0！
        let diff_sum: u64 = stepper
            .current_rgba()
            .iter()
            .zip(static_rgba.iter())
            .map(|(&a, &b)| u64::from(a.abs_diff(b)))
            .sum();
        let mae = diff_sum as f64 / static_rgba.len() as f64;
        assert_eq!(mae, 0.0, "延时末帧与静态导出必须逐像素一致，实测 MAE={mae}");
    }
}
