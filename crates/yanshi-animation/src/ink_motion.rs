//! 运动态水墨物理桥接器：将 `yanshi-ink-physics` 接入逐帧动画时间轴。
//!
//! 支持：
//! - 按时间轴帧号触发 `InkStrokeClip` 落笔，支持 `draw_frames > 1` 渐进书写；
//! - `live_wet_bloom` 帧间实时湿墨毛细扩散推进；
//! - 透明墨迹增量提取（可无缝叠加到锁屏宣纸背景与其他动画图层上）。

use yanshi_ink_physics::bristle3d::StrokeSamplePoint;
use yanshi_ink_physics::tile_field::PixelRect;
use yanshi_ink_physics::xuan_substrate::XuanPaperKind;
use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

use crate::timeline::InkStrokeClip;

/// 单个水墨轨道的运行期物理状态机。
pub struct InkTrackRuntime {
    pub canvas_w: u32,
    pub canvas_h: u32,
    paper_kind: XuanPaperKind,
    live_wet_bloom: bool,
    bloom_substeps_per_frame: usize,
    advection_px_per_frame: [f32; 2],
    clips: Vec<InkStrokeClip>,
    /// 记录每个 clip 已经绘制到的最后采样点索引，支持跨帧渐进落笔。
    clip_progress: Vec<usize>,
    world: InkPhysicsWorld,
    base_white_rgba: Vec<u8>,
    work_rgba: Vec<u8>,
    /// 提取出的带透明通道纯墨 RGBA8 缓冲（可直接 `SrcOver` 或 `Multiply` 合成）。
    transparent_ink_rgba: Vec<u8>,
    next_atom_seq: u64,
    last_frame: Option<u32>,
}

fn parse_paper_kind(name: &str) -> XuanPaperKind {
    match name {
        "xuan_sized" | "shu_xuan" => XuanPaperKind::XuanSized,
        "xuan_semi" | "xuan_semi_sized" | "ban_sheng_shu" => XuanPaperKind::XuanSemi,
        "pi_paper" => XuanPaperKind::PiPaper,
        "xuan_aged" => XuanPaperKind::XuanAged,
        "silk_weave" => XuanPaperKind::SilkWeave,
        _ => XuanPaperKind::XuanRaw,
    }
}

impl InkTrackRuntime {
    /// 初始化水墨物理轨道运行期状态。
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        canvas_w: u32,
        canvas_h: u32,
        seed: u64,
        paper_kind_name: &str,
        live_wet_bloom: bool,
        bloom_substeps_per_frame: usize,
        advection_px_per_frame: [f32; 2],
        clips: Vec<InkStrokeClip>,
    ) -> Self {
        let px_count = (canvas_w as usize) * (canvas_h as usize);
        let base_white_rgba = vec![255u8; px_count * 4];
        let work_rgba = base_white_rgba.clone();
        let transparent_ink_rgba = vec![0u8; px_count * 4];
        let clip_progress = vec![0usize; clips.len()];
        Self {
            canvas_w,
            canvas_h,
            paper_kind: parse_paper_kind(paper_kind_name),
            live_wet_bloom,
            bloom_substeps_per_frame: bloom_substeps_per_frame.max(1),
            advection_px_per_frame,
            clips,
            clip_progress,
            world: InkPhysicsWorld::new(seed, canvas_w, canvas_h),
            base_white_rgba,
            work_rgba,
            transparent_ink_rgba,
            next_atom_seq: 1,
            last_frame: None,
        }
    }

    /// 推进水墨物理世界到目标帧 `target_frame`，返回当前透明底水墨 RGBA8 缓冲。
    pub fn advance_to_frame(&mut self, target_frame: u32) -> &[u8] {
        let start_f = match self.last_frame {
            None => 0,
            Some(prev) if target_frame <= prev => return &self.transparent_ink_rgba,
            Some(prev) => prev + 1,
        };

        for f in start_f..=target_frame {
            self.step_single_frame(f);
        }
        self.last_frame = Some(target_frame);
        &self.transparent_ink_rgba
    }

    /// 获取到 `frame` 帧为止的累计水流/云雾平流偏移（像素）。
    #[must_use]
    pub fn advection_offset(&self, frame: u32) -> (f32, f32) {
        (
            self.advection_px_per_frame[0] * frame as f32,
            self.advection_px_per_frame[1] * frame as f32,
        )
    }

    fn step_single_frame(&mut self, frame: u32) {
        let mut dirty = PixelRect::empty();
        let clip_count = self.clips.len();

        for idx in 0..clip_count {
            let start_frame = self.clips[idx].start_frame;
            let draw_frames = self.clips[idx].draw_frames.max(1);
            let total_pts = self.clips[idx].points.len();
            if frame < start_frame || total_pts < 2 || self.clip_progress[idx] >= total_pts {
                continue;
            }

            let elapsed = frame - start_frame + 1;
            let target_pts = if draw_frames <= 1 || elapsed >= draw_frames {
                total_pts
            } else {
                (((elapsed as f32 / draw_frames as f32) * total_pts as f32).ceil() as usize)
                    .clamp(2, total_pts)
            };

            let prev_done = self.clip_progress[idx];
            if target_pts <= prev_done {
                continue;
            }
            // 为保证分段渐进书写衔接连续，从上一段末尾向前重叠 1 个采样点
            let seg_start = prev_done.saturating_sub(1);
            let sub_pts: Vec<StrokeSamplePoint> = self.clips[idx].points[seg_start..target_pts]
                .iter()
                .map(|p| StrokeSamplePoint {
                    x: p[0],
                    y: p[1],
                    pressure: p[2].clamp(0.05, 1.0),
                    tilt_x: 0.0,
                    tilt_y: 0.12,
                    width: None,
                    ..Default::default()
                })
                .collect();

            let clip = &self.clips[idx];
            let evolve_steps = if self.live_wet_bloom {
                1
            } else {
                clip.evolve_steps.max(1)
            };
            let seq = self.next_atom_seq;
            self.next_atom_seq += 1;

            let req = InkStrokeRequest {
                layer_id: "ink_anim",
                atom_seq: seq,
                brush_name: &clip.brush_name,
                brush_slot: "primary",
                size_px: clip.size_px,
                points: &sub_pts,
                use_reservoir: false,
                fallback_tip_rgb: clip.tip_rgb,
                fallback_belly_rgb: clip.belly_rgb,
                fallback_tip_ink: clip.tip_ink,
                fallback_belly_ink: clip.belly_ink,
                fallback_water: clip.water,
                pigment_type: &clip.pigment_type,
                paper_kind: self.paper_kind,
                asymmetric_feather: 0.45,
                po_mo_wet_gate: false,
                evolve_steps,
                ..Default::default()
            };

            let outcome = self.world.apply_stroke(&req);
            dirty = union_rect(dirty, outcome.dirty_rect);
            self.clip_progress[idx] = target_pts;
        }

        // 推进帧间湿墨毛细扩散
        if self.live_wet_bloom && self.world.total_active_fluid_tiles() > 0 {
            let (step_dirty, _, _) = self.world.step_active_tiles(self.bloom_substeps_per_frame);
            dirty = union_rect(dirty, step_dirty);
        }

        self.refresh_dirty_rect(dirty);
    }

    fn refresh_dirty_rect(&mut self, dirty: PixelRect) {
        let r = dirty.clamp_to_canvas(self.canvas_w, self.canvas_h);
        if r.is_empty() {
            return;
        }
        if let Some(layer) = self.world.layer("ink_anim") {
            layer.composite_rect_over_base(
                r,
                self.canvas_w,
                self.canvas_h,
                &self.base_white_rgba,
                &mut self.work_rgba,
            );
        }

        // 从白底合成结果反解透明纯墨 RGBA（白底 RGB = (1 - a) * 255 + a * ink_rgb）
        // 取最大通道衰减量作为 alpha，保证墨色与胭脂/花青等国画颜料均无白边且可透明叠加
        let w = self.canvas_w as usize;
        for y in (r.y0.max(0) as usize)..(r.y1.max(0) as usize) {
            let row_off = y * w;
            for x in (r.x0.max(0) as usize)..(r.x1.max(0) as usize) {
                let off = (row_off + x) * 4;
                let cr = self.work_rgba[off] as f32;
                let cg = self.work_rgba[off + 1] as f32;
                let cb = self.work_rgba[off + 2] as f32;
                let dr = (255.0 - cr) / 255.0;
                let dg = (255.0 - cg) / 255.0;
                let db = (255.0 - cb) / 255.0;
                let alpha = dr.max(dg).max(db).clamp(0.0, 1.0);
                if alpha < 0.004 {
                    self.transparent_ink_rgba[off] = 0;
                    self.transparent_ink_rgba[off + 1] = 0;
                    self.transparent_ink_rgba[off + 2] = 0;
                    self.transparent_ink_rgba[off + 3] = 0;
                } else {
                    let unpremul = |c: f32| -> u8 {
                        let v = (c - 255.0 * (1.0 - alpha)) / alpha;
                        v.clamp(0.0, 255.0).round() as u8
                    };
                    self.transparent_ink_rgba[off] = unpremul(cr);
                    self.transparent_ink_rgba[off + 1] = unpremul(cg);
                    self.transparent_ink_rgba[off + 2] = unpremul(cb);
                    self.transparent_ink_rgba[off + 3] =
                        (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

fn union_rect(a: PixelRect, b: PixelRect) -> PixelRect {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    PixelRect {
        x0: a.x0.min(b.x0),
        y0: a.y0.min(b.y0),
        x1: a.x1.max(b.x1),
        y1: a.y1.max(b.y1),
    }
}
