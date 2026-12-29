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


/// 使用 Centripetal Catmull-Rom 样条对水墨控制点进行等弧长平滑重采样，
/// 彻底消除折线硬拐角与渐进运笔接缝处的双倍墨点堆积。
fn resample_catmull_rom_stroke(pts: &[[f32; 3]], spacing_px: f32) -> Vec<[f32; 3]> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let step = spacing_px.clamp(1.0, 12.0);
    let n = pts.len();
    let mut out = Vec::with_capacity(n * 4);
    for i in 0..(n - 1) {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 >= n { pts[n - 1] } else { pts[i + 2] };
        let seg_len = (p2[0] - p1[0]).hypot(p2[1] - p1[1]);
        let sub = ((seg_len / step).ceil() as usize).clamp(1, 24);
        for s in 0..sub {
            if i > 0 && s == 0 {
                continue;
            }
            let t = s as f32 / sub as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let eval = |c0: f32, c1: f32, c2: f32, c3: f32| -> f32 {
                0.5 * ((2.0 * c1)
                    + (-c0 + c2) * t
                    + (2.0 * c0 - 5.0 * c1 + 4.0 * c2 - c3) * t2
                    + (-c0 + 3.0 * c1 - 3.0 * c2 + c3) * t3)
            };
            let x = eval(p0[0], p1[0], p2[0], p3[0]);
            let y = eval(p0[1], p1[1], p2[1], p3[1]);
            let pr = eval(p0[2], p1[2], p2[2], p3[2]).clamp(0.05, 1.0);
            out.push([x, y, pr]);
        }
    }
    if let Some(&last) = pts.last() {
        out.push(last);
    }
    out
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
        let clips: Vec<InkStrokeClip> = clips
            .into_iter()
            .map(|mut c| {
                if c.points.len() >= 3 {
                    let spacing = (c.size_px * 0.16).clamp(1.2, 6.0);
                    c.points = resample_catmull_rom_stroke(&c.points, spacing);
                }
                c
            })
            .collect();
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
            // 渐进分段书写：续接段从上一末尾推进半步衔接并轻微收压，避免接缝重复落墨形成黑点
            let is_continuation = prev_done > 0;
            let seg_start = prev_done.saturating_sub(1);
            let raw_slice = &self.clips[idx].points[seg_start..target_pts];
            let sub_pts: Vec<StrokeSamplePoint> = raw_slice
                .iter()
                .enumerate()
                .map(|(k, p)| {
                    let (mut px, mut py, mut pr) = (p[0], p[1], p[2].clamp(0.05, 1.0));
                    if is_continuation && k == 0 && raw_slice.len() >= 2 {
                        // 沿曲线微步前移 15% 并保持连续笔压插值，避免重复落墨结节与串珠断笔
                        px = px * 0.85 + raw_slice[1][0] * 0.15;
                        py = py * 0.85 + raw_slice[1][1] * 0.15;
                        pr = (pr * 0.85 + raw_slice[1][2] * 0.15).clamp(0.05, 1.0);
                    }
                    StrokeSamplePoint {
                        x: px,
                        y: py,
                        pressure: pr,
                        tilt_x: self.clips[idx].tilt_x.clamp(-1.0, 1.0),
                        tilt_y: self.clips[idx].tilt_y.clamp(-1.0, 1.0),
                        width: None,
                        ..Default::default()
                    }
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
                use_reservoir: clip.use_reservoir,
                fallback_tip_rgb: clip.tip_rgb,
                fallback_belly_rgb: clip.belly_rgb,
                fallback_tip_ink: clip.tip_ink,
                fallback_belly_ink: clip.belly_ink,
                fallback_water: clip.water,
                pigment_type: &clip.pigment_type,
                paper_kind: self.paper_kind,
                asymmetric_feather: clip.asymmetric_feather.clamp(0.0, 1.0),
                po_mo_wet_gate: clip.po_mo_wet_gate,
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
        // 取最大通道衰减量作为 alpha，保证墨色与胭脂/花青等国画颜料均无白边且可透明叠加；
        // 对 1080p/4K 大面积脏区按行带多线程并行反解以加速水墨实时导出。
        let w = self.canvas_w as usize;
        let x0 = r.x0.max(0) as usize;
        let x1 = r.x1.max(0) as usize;
        let y0 = r.y0.max(0) as usize;
        let y1 = r.y1.max(0) as usize;
        let row_bytes = w * 4;
        let process_band = |work_band: &[u8], out_band: &mut [u8]| {
            for (work_row, out_row) in work_band
                .chunks_exact(row_bytes)
                .zip(out_band.chunks_exact_mut(row_bytes))
            {
                for x in x0..x1 {
                    let off = x * 4;
                    let r_u8 = work_row[off];
                    let g_u8 = work_row[off + 1];
                    let b_u8 = work_row[off + 2];
                    // 快路径：水墨画布大面积纯白留白直接零拷贝清零，跳过浮点计算
                    if (r_u8 & g_u8 & b_u8) == 255 {
                        out_row[off..off + 4].fill(0);
                        continue;
                    }
                    let cr = r_u8 as f32;
                    let cg = g_u8 as f32;
                    let cb = b_u8 as f32;
                    let dr = (255.0 - cr) * (1.0 / 255.0);
                    let dg = (255.0 - cg) * (1.0 / 255.0);
                    let db = (255.0 - cb) * (1.0 / 255.0);
                    let alpha = dr.max(dg).max(db).clamp(0.0, 1.0);
                    if alpha < 0.004 {
                        out_row[off] = 0;
                        out_row[off + 1] = 0;
                        out_row[off + 2] = 0;
                        out_row[off + 3] = 0;
                    } else {
                        let inv_a = 1.0 / alpha;
                        let white_rem = 255.0 * (1.0 - alpha);
                        out_row[off] = ((cr - white_rem) * inv_a).clamp(0.0, 255.0).round() as u8;
                        out_row[off + 1] = ((cg - white_rem) * inv_a).clamp(0.0, 255.0).round() as u8;
                        out_row[off + 2] = ((cb - white_rem) * inv_a).clamp(0.0, 255.0).round() as u8;
                        out_row[off + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        };
        let rows = y1.saturating_sub(y0);
        let work_slice = &self.work_rgba[y0 * row_bytes..y1 * row_bytes];
        let out_slice = &mut self.transparent_ink_rgba[y0 * row_bytes..y1 * row_bytes];
        if rows >= 128 {
            let workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(2, 8);
            let band_rows = rows.div_ceil(workers);
            let band_bytes = band_rows * row_bytes;
            std::thread::scope(|scope| {
                for (wb, ob) in work_slice
                    .chunks(band_bytes)
                    .zip(out_slice.chunks_mut(band_bytes))
                {
                    scope.spawn(move || process_band(wb, ob));
                }
            });
        } else {
            process_band(work_slice, out_slice);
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
