//! **绘画过程视频导出**（`export_timelapse`）。

use super::*;

use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};

use crate::document::{Document, DocumentSettings};

const DEFAULT_FRAME_EVERY: usize = 10;
const DEFAULT_FPS: u32 = 30;
const DEFAULT_WIDTH: u32 = 2048;
const DEFAULT_CRF: u32 = 20;
const DEFAULT_MAX_FRAMES: usize = 1800;
const TIMELAPSE_JOB_TTL_SECONDS: i64 = 3600;

fn missing_ffmpeg_error() -> YanshiError {
    crate::tools::err_detail!(PreconditionFailed, "导出过程视频需要 ffmpeg（H.264 编码），但在 PATH 里找不到 ffmpeg ⇒ 先安装再重试：Debian/Ubuntu：sudo apt install ffmpeg；macOS：brew install ffmpeg；Windows：winget install Gyan.FFmpeg（或从 ffmpeg.org 下载并把 bin 目录加入 PATH）")
}

fn probe_ffmpeg() -> Result<()> {
    probe_ffmpeg_program("ffmpeg")
}

fn probe_ffmpeg_program(program: &str) -> Result<()> {
    match Command::new(program)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(missing_ffmpeg_error()),
        Err(error) => Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!("启动 ffmpeg 探测失败：{error}")
        )),
    }
}

fn compute_step(
    total_atoms: usize,
    frame_every: Option<u64>,
    duration_sec: Option<f64>,
    fps: u32,
    max_frames: usize,
) -> usize {
    let mut step = match frame_every {
        Some(every) => (every as usize).max(1),
        None => match duration_sec {
            Some(seconds) if seconds > 0.0 => {
                let target_frames = ((fps as f64 * seconds).round() as usize).max(1);
                total_atoms.div_ceil(target_frames).max(1)
            }
            _ => DEFAULT_FRAME_EVERY,
        },
    };
    let floor = total_atoms.div_ceil(max_frames.max(1));
    step = step.max(floor).max(1);
    step
}

fn plan_capture_counts(total_atoms: usize, step: usize) -> Vec<usize> {
    let mut counts = Vec::new();
    if total_atoms == 0 {
        return counts;
    }
    let step = step.max(1);
    let mut k = step;
    while k < total_atoms {
        counts.push(k);
        k += step;
    }
    counts.push(total_atoms);
    counts
}

fn output_size(doc_w: u32, doc_h: u32, width_cap: u32) -> (u32, u32) {
    if doc_w == 0 || doc_h == 0 {
        return (0, 0);
    }
    let scale = ((width_cap.max(2)) as f64 / doc_w as f64).min(1.0);
    let even_floor = |value: f64| -> u32 {
        let rounded = (value.round() as u32).max(2);
        rounded - rounded % 2
    };
    (
        even_floor(doc_w as f64 * scale).max(2),
        even_floor(doc_h as f64 * scale).max(2),
    )
}

#[derive(Debug, Clone)]
struct TimelineSegment {
    from_pct: f64,
    to_pct: f64,
    weight: f64,
    layer_id: Option<String>,
    tag: Option<String>,
}

#[derive(Debug, Clone)]
struct TimelapseExtras {
    hold_frames: usize,
    resume_from_frame: usize,
    show_cursor: bool,
    /// GAP-03: "ring" | "brush_silhouette" | "auto"
    cursor_style: String,
    /// PERF-02: Streaming monotonic replay mode (default true)
    streaming: bool,
    /// BUG-03: "auto" | "off"
    resume_auto: bool,
    /// PERF-03: Directory for 200-frame compressed checkpoints
    checkpoint_dir: Option<std::path::PathBuf>,
    /// ENG-01: Optional JSON progress file updated every 5 seconds
    progress_file: Option<std::path::PathBuf>,
    /// V4.1 BUG-5: 启用帧间实时湿墨晕染步进
    live_wet_bloom: bool,
    /// V4.1 BUG-5: 每视频帧推进的双相流体子步数（默认 2）
    bloom_substeps_per_frame: u8,
    /// V4.1 BUG-5: 末笔结束后收干尾帧时长（秒，默认 1.2）
    drying_tail_sec: f32,
    /// V4.2 ENH-5: 启用人类执笔节奏模型（蘸墨停顿、泼墨慢稳、甩锋疾速）
    human_rhythm: bool,
    /// 输出帧率（供 drying_tail_sec 与 human_rhythm 换算帧数）
    fps: u32,
    /// V4.4 需求 6：单笔渐进落笔生长（默认 false 保持向后兼容）
    substroke_progression: bool,
    /// V4.4 需求 6：每帧推进弧长（像素，默认 36.0）
    substroke_px_per_frame: f32,
    /// V4.4 需求 6：单笔最少生长帧数（默认 2）
    substroke_min_frames: usize,
    /// V4.4 需求 6：单笔最多生长帧数（默认 16）
    substroke_max_frames: usize,
    /// V4.4 需求 6：行笔速度曲线（"calligraphic_ease" | "linear" | "ease_in_out"）
    substroke_speed_curve: String,
    /// V4.4 需求 6：笔间虚空移笔弧线帧数（默认 2）
    cursor_travel_frames: usize,
    /// 智能导演时长编排：按笔画长度/阶段分配的逐笔生长帧数（0 表示沿用默认公式）
    per_atom_substroke_frames: Vec<usize>,
    /// 智能导演时长编排：蘸墨/收干等节奏节点的呼吸停顿帧数
    per_atom_pause_frames: Vec<usize>,
}

impl Default for TimelapseExtras {
    fn default() -> Self {
        Self {
            hold_frames: 0,
            resume_from_frame: 0,
            show_cursor: false,
            cursor_style: "auto".to_owned(),
            streaming: true,
            resume_auto: false,
            checkpoint_dir: None,
            progress_file: None,
            live_wet_bloom: false,
            bloom_substeps_per_frame: 2,
            drying_tail_sec: 1.2,
            human_rhythm: false,
            fps: DEFAULT_FPS,
            substroke_progression: false,
            substroke_px_per_frame: 36.0,
            substroke_min_frames: 2,
            substroke_max_frames: 16,
            substroke_speed_curve: "calligraphic_ease".to_owned(),
            cursor_travel_frames: 2,
            per_atom_substroke_frames: Vec::new(),
            per_atom_pause_frames: Vec::new(),
        }
    }
}

/// V7.5 P1-4：提取书法 3D 骨架写入的空中移笔轨迹（`v4_physics_stroke.airborne_to_next`），
/// 供 `export_timelapse` 在笔间虚空移笔帧沿真实提笔抬锋弧线移动游标。
fn extract_airborne_polyline_from_atom(atom: &Atom) -> Option<Vec<(f64, f64)>> {
    let air_val = atom
        .payload
        .get("object")
        .and_then(|o| o.get("data"))
        .and_then(|d| d.get("source"))
        .and_then(|src| src.get("v4_physics_stroke"))
        .and_then(|v| v.get("airborne_to_next"))
        .or_else(|| {
            atom.payload
                .get("source")
                .and_then(|src| src.get("v4_physics_stroke"))
                .and_then(|v| v.get("airborne_to_next"))
        })?;
    let arr = air_val.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(a) = item.as_array() {
            if a.len() >= 2 {
                if let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64()) {
                    out.push((x, y));
                }
            }
        } else if let Some(obj) = item.as_object() {
            if let (Some(x), Some(y)) = (
                obj.get("x").and_then(Value::as_f64),
                obj.get("y").and_then(Value::as_f64),
            ) {
                out.push((x, y));
            }
        }
    }
    if out.len() >= 2 {
        Some(out)
    } else {
        None
    }
}

fn extract_stroke_polyline_from_atom(atom: &Atom) -> Option<Vec<(f64, f64)>> {
    let pts_val = atom
        .payload
        .get("object")
        .and_then(|o| o.get("data"))
        .and_then(|d| {
            d.get("source")
                .and_then(|src| {
                    src.get("v4_physics_stroke")
                        .and_then(|v| v.get("points"))
                        .or_else(|| {
                            src.get("v4_physics_patch")
                                .and_then(|v| v.get("flow_axis_polyline"))
                        })
                        .or_else(|| src.get("points"))
                })
                .or_else(|| d.get("points"))
        })
        .or_else(|| {
            atom.payload.get("source").and_then(|src| {
                src.get("v4_physics_stroke")
                    .and_then(|v| v.get("points"))
                    .or_else(|| {
                        src.get("v4_physics_patch")
                            .and_then(|v| v.get("flow_axis_polyline"))
                    })
                    .or_else(|| src.get("points"))
            })
        })?;
    let arr = pts_val.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(a) = item.as_array() {
            if a.len() >= 2 {
                if let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64()) {
                    out.push((x, y));
                }
            }
        } else if let Some(obj) = item.as_object() {
            if let (Some(x), Some(y)) = (
                obj.get("x").and_then(Value::as_f64),
                obj.get("y").and_then(Value::as_f64),
            ) {
                out.push((x, y));
            }
        }
    }
    if out.len() >= 2 {
        Some(out)
    } else {
        None
    }
}

fn polyline_arc_length(pts: &[(f64, f64)]) -> f64 {
    let mut total = 0.0;
    for w in pts.windows(2) {
        let dx = w[1].0 - w[0].0;
        let dy = w[1].1 - w[0].1;
        total += (dx * dx + dy * dy).sqrt();
    }
    total
}

fn substroke_ease_progress(u: f64, curve: &str) -> f64 {
    let t = u.clamp(0.0, 1.0);
    match curve {
        "linear" => t,
        "ease_in_out" => t * t * (3.0 - 2.0 * t),
        // "calligraphic_ease": 顿笔入锋慢 -> 行笔中段快 -> 收锋轻稳
        _ => {
            let s1 = t * t * (3.0 - 2.0 * t);
            let s2 = 1.0 - (1.0 - t).powi(3);
            (s1 * 0.65 + s2 * 0.35).clamp(0.0, 1.0)
        }
    }
}

fn sample_polyline_at_len(pts: &[(f64, f64)], target_len: f64) -> (f64, f64) {
    if pts.is_empty() {
        return (0.0, 0.0);
    }
    let mut acc = 0.0;
    for w in pts.windows(2) {
        let dx = w[1].0 - w[0].0;
        let dy = w[1].1 - w[0].1;
        let seg = (dx * dx + dy * dy).sqrt();
        if acc + seg >= target_len && seg > 1e-6 {
            let f = ((target_len - acc) / seg).clamp(0.0, 1.0);
            return (w[0].0 + dx * f, w[0].1 + dy * f);
        }
        acc += seg;
    }
    *pts.last().unwrap()
}

#[allow(clippy::too_many_arguments)]
fn restore_rgb24_rect(
    src: &[u8],
    dst: &mut [u8],
    w: u32,
    h: u32,
    rect: (usize, usize, usize, usize),
) {
    let x0 = rect.0.min(w as usize);
    let y0 = rect.1.min(h as usize);
    let x1 = rect.2.min(w as usize);
    let y1 = rect.3.min(h as usize);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let stride = w as usize * 3;
    let row_bytes = (x1 - x0) * 3;
    for y in y0..y1 {
        let off = y * stride + x0 * 3;
        dst[off..off + row_bytes].copy_from_slice(&src[off..off + row_bytes]);
    }
}

fn cursor_overlay_dirty_rect(
    w: u32,
    h: u32,
    pos: (f64, f64),
    trail: &std::collections::VecDeque<(f64, f64)>,
) -> (usize, usize, usize, usize) {
    let mut min_x = pos.0;
    let mut max_x = pos.0;
    let mut min_y = pos.1;
    let mut max_y = pos.1;
    for &(tx, ty) in trail {
        min_x = min_x.min(tx);
        max_x = max_x.max(tx);
        min_y = min_y.min(ty);
        max_y = max_y.max(ty);
    }
    let pad = 64.0;
    (
        (min_x - pad).floor().max(0.0) as usize,
        (min_y - pad).floor().max(0.0) as usize,
        ((max_x + pad).ceil() as usize).min(w as usize),
        ((max_y + pad).ceil() as usize).min(h as usize),
    )
}

/// 预计算单笔脏矩形内发生变化像素到折线骨架的最近弧长，避免逐帧重复做 O(|dirty_px| × |segs|) 投影。
struct SubstrokeArcCache {
    changed: Vec<(usize, f64)>,
    scale_len: f64,
    feather: f64,
}

impl SubstrokeArcCache {
    #[allow(clippy::too_many_arguments)]
    fn build(
        pre: &[u8],
        post: &[u8],
        w: u32,
        h: u32,
        dirty_doc: Option<Bbox>,
        doc_w: u32,
        doc_h: u32,
        pts: &[(f64, f64)],
        total_len: f64,
    ) -> Self {
        let sx = w as f64 / doc_w.max(1) as f64;
        let sy = h as f64 / doc_h.max(1) as f64;
        let (bx0, by0, bx1, by1) = match dirty_doc {
            Some(b) => (
                ((b.x * sx).floor() as i32 - 2).max(0) as usize,
                ((b.y * sy).floor() as i32 - 2).max(0) as usize,
                (((b.x + b.w) * sx).ceil() as i32 + 2).min(w as i32) as usize,
                (((b.y + b.h) * sy).ceil() as i32 + 2).min(h as i32) as usize,
            ),
            None => (0, 0, w as usize, h as usize),
        };
        if bx1 <= bx0 || by1 <= by0 || pts.len() < 2 {
            return Self {
                changed: Vec::new(),
                scale_len: 1.0,
                feather: 18.0,
            };
        }

        // 将 polyline 转换为输出分辨率并计算累计弧长
        let mut cum = Vec::with_capacity(pts.len());
        let mut spts: Vec<(f64, f64)> = Vec::with_capacity(pts.len());
        let mut acc = 0.0;
        for (i, &(x, y)) in pts.iter().enumerate() {
            let px = x * sx;
            let py = y * sy;
            if i > 0 {
                let (px0, py0) = spts[i - 1];
                acc += ((px - px0).powi(2) + (py - py0).powi(2)).sqrt();
            }
            spts.push((px, py));
            cum.push(acc);
        }
        let scale_len = if total_len > 1e-6 {
            acc / total_len
        } else {
            1.0
        };
        let feather = 18.0_f64.max(acc * 0.08);

        struct SegInfo {
            x0: f64,
            y0: f64,
            vx: f64,
            vy: f64,
            inv_l2: f64,
            c0: f64,
            dc: f64,
            min_x: f64,
            max_x: f64,
            min_y: f64,
            max_y: f64,
        }
        let segs: Vec<SegInfo> = (0..spts.len() - 1)
            .map(|k| {
                let (x0, y0) = spts[k];
                let (x1, y1) = spts[k + 1];
                let vx = x1 - x0;
                let vy = y1 - y0;
                let l2 = vx * vx + vy * vy;
                SegInfo {
                    x0,
                    y0,
                    vx,
                    vy,
                    inv_l2: if l2 > 1e-6 { 1.0 / l2 } else { 0.0 },
                    c0: cum[k],
                    dc: cum[k + 1] - cum[k],
                    min_x: x0.min(x1),
                    max_x: x0.max(x1),
                    min_y: y0.min(y1),
                    max_y: y0.max(y1),
                }
            })
            .collect();

        let stride = w as usize * 3;
        let mut seg_dy2 = vec![0.0_f64; segs.len()];
        let mut changed = Vec::with_capacity(((bx1 - bx0) * (by1 - by0) / 4).min(65_536));
        let mut hint_k: usize = 0;

        for y in by0..by1 {
            let fy = y as f64;
            for (k, seg) in segs.iter().enumerate() {
                let dy_box = if fy < seg.min_y {
                    seg.min_y - fy
                } else if fy > seg.max_y {
                    fy - seg.max_y
                } else {
                    0.0
                };
                seg_dy2[k] = dy_box * dy_box;
            }
            for x in bx0..bx1 {
                let i3 = y * stride + x * 3;
                if pre[i3] == post[i3] && pre[i3 + 1] == post[i3 + 1] && pre[i3 + 2] == post[i3 + 2]
                {
                    continue;
                }
                let fx = x as f64;
                // 先用上一像素的胜出段热启动 best_d2，令 AABB 下界立即剪掉绝大多数无关段，
                // 并严格保留原顺序下最小索引打破平局的语义以保证 0-ULP 一致。
                let hseg = &segs[hint_k];
                let ht = (((fx - hseg.x0) * hseg.vx + (fy - hseg.y0) * hseg.vy) * hseg.inv_l2)
                    .clamp(0.0, 1.0);
                let hcx = hseg.x0 + hseg.vx * ht;
                let hcy = hseg.y0 + hseg.vy * ht;
                let mut best_d2 = (fx - hcx) * (fx - hcx) + (fy - hcy) * (fy - hcy);
                let mut best_s = hseg.c0 + hseg.dc * ht;
                let mut best_k = hint_k;

                for (k, seg) in segs.iter().enumerate() {
                    if k == hint_k {
                        continue;
                    }
                    let dy2 = seg_dy2[k];
                    if dy2 > best_d2 || (dy2 == best_d2 && k > best_k) {
                        continue;
                    }
                    let dx_box = if fx < seg.min_x {
                        seg.min_x - fx
                    } else if fx > seg.max_x {
                        fx - seg.max_x
                    } else {
                        0.0
                    };
                    let box_d2 = dx_box * dx_box + dy2;
                    if box_d2 > best_d2 || (box_d2 == best_d2 && k > best_k) {
                        continue;
                    }
                    let t = (((fx - seg.x0) * seg.vx + (fy - seg.y0) * seg.vy) * seg.inv_l2)
                        .clamp(0.0, 1.0);
                    let cx = seg.x0 + seg.vx * t;
                    let cy = seg.y0 + seg.vy * t;
                    let d2 = (fx - cx) * (fx - cx) + (fy - cy) * (fy - cy);
                    if d2 < best_d2 || (d2 == best_d2 && k < best_k) {
                        best_d2 = d2;
                        best_s = seg.c0 + seg.dc * t;
                        best_k = k;
                    }
                }
                hint_k = best_k;
                changed.push((i3, best_s));
            }
        }

        Self {
            changed,
            scale_len,
            feather,
        }
    }

    fn apply_prefix(
        &self,
        pre: &[u8],
        post: &[u8],
        reveal_len: f64,
        full_copy_pre: bool,
        out: &mut [u8],
    ) {
        if full_copy_pre {
            out.copy_from_slice(pre);
        }
        if self.changed.is_empty() {
            return;
        }
        let rev_scaled = reveal_len * self.scale_len;
        let rev_end = rev_scaled + self.feather;
        let feather = self.feather;
        for &(i3, best_s) in &self.changed {
            if best_s <= rev_scaled {
                out[i3] = post[i3];
                out[i3 + 1] = post[i3 + 1];
                out[i3 + 2] = post[i3 + 2];
            } else if best_s >= rev_end {
                if !full_copy_pre {
                    out[i3] = pre[i3];
                    out[i3 + 1] = pre[i3 + 1];
                    out[i3 + 2] = pre[i3 + 2];
                }
            } else {
                let e = (best_s - rev_scaled) / feather;
                let m = 1.0 - e * e * (3.0 - 2.0 * e);
                if m > 0.0 {
                    let inv = 1.0 - m;
                    out[i3] = (pre[i3] as f64 * inv + post[i3] as f64 * m).round() as u8;
                    out[i3 + 1] =
                        (pre[i3 + 1] as f64 * inv + post[i3 + 1] as f64 * m).round() as u8;
                    out[i3 + 2] =
                        (pre[i3 + 2] as f64 * inv + post[i3 + 2] as f64 * m).round() as u8;
                } else if !full_copy_pre {
                    out[i3] = pre[i3];
                    out[i3 + 1] = pre[i3 + 1];
                    out[i3 + 2] = pre[i3 + 2];
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn blend_substroke_prefix_rgb24(
    pre: &[u8],
    post: &[u8],
    w: u32,
    h: u32,
    dirty_doc: Option<Bbox>,
    doc_w: u32,
    doc_h: u32,
    pts: &[(f64, f64)],
    reveal_len: f64,
    total_len: f64,
    full_copy_pre: bool,
    out: &mut [u8],
) {
    if full_copy_pre {
        out.copy_from_slice(pre);
    }
    let sx = w as f64 / doc_w.max(1) as f64;
    let sy = h as f64 / doc_h.max(1) as f64;
    let (bx0, by0, bx1, by1) = match dirty_doc {
        Some(b) => (
            ((b.x * sx).floor() as i32 - 2).max(0) as usize,
            ((b.y * sy).floor() as i32 - 2).max(0) as usize,
            (((b.x + b.w) * sx).ceil() as i32 + 2).min(w as i32) as usize,
            (((b.y + b.h) * sy).ceil() as i32 + 2).min(h as i32) as usize,
        ),
        None => (0, 0, w as usize, h as usize),
    };
    if bx1 <= bx0 || by1 <= by0 || pts.len() < 2 {
        return;
    }
    // 将 polyline 转换为输出分辨率并计算累计弧长
    let mut cum = Vec::with_capacity(pts.len());
    let mut spts: Vec<(f64, f64)> = Vec::with_capacity(pts.len());
    let mut acc = 0.0;
    for (i, &(x, y)) in pts.iter().enumerate() {
        let px = x * sx;
        let py = y * sy;
        if i > 0 {
            let (px0, py0) = spts[i - 1];
            acc += ((px - px0).powi(2) + (py - py0).powi(2)).sqrt();
        }
        spts.push((px, py));
        cum.push(acc);
    }
    let scale_len = if total_len > 1e-6 {
        acc / total_len
    } else {
        1.0
    };
    let rev_scaled = reveal_len * scale_len;
    let feather = 18.0_f64.max(acc * 0.08);
    // 预计算每段几何与 AABB，内层按 AABB 下界剪枝且避免重复除法
    struct SegInfo {
        x0: f64,
        y0: f64,
        vx: f64,
        vy: f64,
        inv_l2: f64,
        c0: f64,
        dc: f64,
        min_x: f64,
        max_x: f64,
        min_y: f64,
        max_y: f64,
    }
    let segs: Vec<SegInfo> = (0..spts.len() - 1)
        .map(|k| {
            let (x0, y0) = spts[k];
            let (x1, y1) = spts[k + 1];
            let vx = x1 - x0;
            let vy = y1 - y0;
            let l2 = vx * vx + vy * vy;
            SegInfo {
                x0,
                y0,
                vx,
                vy,
                inv_l2: if l2 > 1e-6 { 1.0 / l2 } else { 0.0 },
                c0: cum[k],
                dc: cum[k + 1] - cum[k],
                min_x: x0.min(x1),
                max_x: x0.max(x1),
                min_y: y0.min(y1),
                max_y: y0.max(y1),
            }
        })
        .collect();
    let stride = w as usize * 3;
    for y in by0..by1 {
        let fy = y as f64;
        for x in bx0..bx1 {
            let i3 = y * stride + x * 3;
            if pre[i3] == post[i3] && pre[i3 + 1] == post[i3 + 1] && pre[i3 + 2] == post[i3 + 2] {
                continue;
            }
            let fx = x as f64;
            let mut best_d2 = f64::MAX;
            let mut best_s = 0.0;
            for seg in &segs {
                let dx_box = if fx < seg.min_x {
                    seg.min_x - fx
                } else if fx > seg.max_x {
                    fx - seg.max_x
                } else {
                    0.0
                };
                let dy_box = if fy < seg.min_y {
                    seg.min_y - fy
                } else if fy > seg.max_y {
                    fy - seg.max_y
                } else {
                    0.0
                };
                if dx_box * dx_box + dy_box * dy_box >= best_d2 {
                    continue;
                }
                let t = (((fx - seg.x0) * seg.vx + (fy - seg.y0) * seg.vy) * seg.inv_l2)
                    .clamp(0.0, 1.0);
                let cx = seg.x0 + seg.vx * t;
                let cy = seg.y0 + seg.vy * t;
                let d2 = (fx - cx) * (fx - cx) + (fy - cy) * (fy - cy);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_s = seg.c0 + seg.dc * t;
                }
            }
            let m = if best_s <= rev_scaled {
                1.0
            } else if best_s >= rev_scaled + feather {
                0.0
            } else {
                let e = (best_s - rev_scaled) / feather;
                1.0 - e * e * (3.0 - 2.0 * e)
            };
            if m > 0.0 {
                let inv = 1.0 - m;
                out[i3] = (pre[i3] as f64 * inv + post[i3] as f64 * m).round() as u8;
                out[i3 + 1] = (pre[i3 + 1] as f64 * inv + post[i3 + 1] as f64 * m).round() as u8;
                out[i3 + 2] = (pre[i3 + 2] as f64 * inv + post[i3 + 2] as f64 * m).round() as u8;
            } else if !full_copy_pre {
                out[i3] = pre[i3];
                out[i3 + 1] = pre[i3 + 1];
                out[i3 + 2] = pre[i3 + 2];
            }
        }
    }
}

fn parse_timeline_segments(args: &Value) -> Result<Option<Vec<TimelineSegment>>> {
    let Some(raw) = args.get("timeline_segments") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let arr = raw.as_array().ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "timeline_segments 必须是数组：[{from_pct, to_pct, weight}, ...]"
        )
    })?;
    if arr.is_empty() {
        crate::tools::bail_invalid!("timeline_segments 不能为空数组");
    }
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let layer_id = item
            .get("layer_id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let tag = item
            .get("tag")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let weight = item.get("weight").and_then(Value::as_f64).ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                format!("timeline_segments[{idx}].weight 必须是正数")
            )
        })?;
        if weight <= 0.0 || !weight.is_finite() {
            crate::tools::bail_invalid!("timeline_segments[{idx}].weight 必须是正数");
        }
        let (from_pct, to_pct) = if layer_id.is_some() || tag.is_some() {
            (
                item.get("from_pct")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0),
                item.get("to_pct")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0),
            )
        } else {
            let fp = item
                .get("from_pct")
                .and_then(Value::as_f64)
                .ok_or_else(|| {
                    crate::tools::err_detail!(
                        InvalidArgument,
                        format!("timeline_segments[{idx}] 需提供 from_pct/to_pct 或 layer_id/tag")
                    )
                })?
                .clamp(0.0, 1.0);
            let tp = item
                .get("to_pct")
                .and_then(Value::as_f64)
                .ok_or_else(|| {
                    crate::tools::err_detail!(
                        InvalidArgument,
                        format!("timeline_segments[{idx}].to_pct 必须是 0..1 数值")
                    )
                })?
                .clamp(0.0, 1.0);
            if tp <= fp {
                crate::tools::bail_invalid!(
                    "timeline_segments[{idx}] 非法：要求 to_pct > from_pct"
                );
            }
            (fp, tp)
        };
        out.push(TimelineSegment {
            from_pct,
            to_pct,
            weight,
            layer_id,
            tag,
        });
    }
    Ok(Some(out))
}

fn plan_capture_counts_advanced(
    total_atoms: usize,
    step: usize,
    max_frames: usize,
    segments: Option<&[TimelineSegment]>,
    easing: Option<&str>,
) -> Vec<usize> {
    if total_atoms == 0 {
        return Vec::new();
    }
    if segments.is_none() && matches!(easing, None | Some("linear")) {
        return plan_capture_counts(total_atoms, step);
    }
    let target_frames = total_atoms
        .div_ceil(step.max(1))
        .clamp(1, max_frames.max(1));
    let mut set = BTreeSet::new();
    if let Some(segs) = segments {
        let total_w: f64 = segs.iter().map(|s| s.weight).sum();
        for seg in segs {
            let n = ((target_frames as f64 * (seg.weight / total_w)).round() as usize).max(1);
            let start_a = (seg.from_pct * total_atoms as f64).floor() as usize;
            let end_a = (seg.to_pct * total_atoms as f64).ceil() as usize;
            let span = end_a.saturating_sub(start_a).max(1);
            for i in 1..=n {
                let pos = start_a + ((i as f64 / n as f64) * span as f64).round() as usize;
                set.insert(pos.clamp(1, total_atoms));
            }
        }
    } else if easing == Some("front_loaded") {
        let segs = [
            TimelineSegment {
                from_pct: 0.0,
                to_pct: 0.15,
                weight: 0.30,
                layer_id: None,
                tag: None,
            },
            TimelineSegment {
                from_pct: 0.15,
                to_pct: 0.60,
                weight: 0.40,
                layer_id: None,
                tag: None,
            },
            TimelineSegment {
                from_pct: 0.60,
                to_pct: 1.0,
                weight: 0.30,
                layer_id: None,
                tag: None,
            },
        ];
        return plan_capture_counts_advanced(total_atoms, step, max_frames, Some(&segs), None);
    } else if easing == Some("ease_in_out") {
        for i in 1..=target_frames {
            let u = i as f64 / target_frames as f64;
            let warped = u * u * (3.0 - 2.0 * u);
            let pos = (warped * total_atoms as f64).round() as usize;
            set.insert(pos.clamp(1, total_atoms));
        }
    }
    set.insert(total_atoms);
    set.into_iter().collect()
}

/// GAP-03: Resolve any `layer_id` or `tag` timeline segments into concrete atom index ranges.
fn resolve_segments_against_atoms(
    atoms: &[Atom],
    segments: &[TimelineSegment],
) -> Vec<TimelineSegment> {
    let total = atoms.len().max(1) as f64;
    let mut resolved = Vec::with_capacity(segments.len());
    for seg in segments {
        if seg.layer_id.is_none() && seg.tag.is_none() {
            resolved.push(seg.clone());
            continue;
        }
        let mut first_idx: Option<usize> = None;
        let mut last_idx: Option<usize> = None;
        for (i, atom) in atoms.iter().enumerate() {
            let layer_ok = match seg.layer_id.as_deref() {
                Some(lid) => {
                    atom.payload
                        .get("layer_id")
                        .and_then(Value::as_str)
                        .is_some_and(|v| v == lid)
                        || atom
                            .payload
                            .get("object")
                            .and_then(|o| o.get("layer_id"))
                            .and_then(Value::as_str)
                            .is_some_and(|v| v == lid)
                }
                None => true,
            };
            let tag_ok = match seg.tag.as_deref() {
                Some(t) => {
                    atom.payload
                        .get("tag")
                        .and_then(Value::as_str)
                        .is_some_and(|v| v == t)
                        || atom
                            .payload
                            .get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|v| v.contains(t))
                        || atom
                            .payload
                            .get("meta")
                            .and_then(|m| m.get("tag"))
                            .and_then(Value::as_str)
                            .is_some_and(|v| v == t)
                }
                None => true,
            };
            if layer_ok && tag_ok {
                if first_idx.is_none() {
                    first_idx = Some(i);
                }
                last_idx = Some(i + 1);
            }
        }
        if let (Some(a), Some(b)) = (first_idx, last_idx) {
            resolved.push(TimelineSegment {
                from_pct: (a as f64 / total).clamp(0.0, 1.0),
                to_pct: (b as f64 / total)
                    .clamp(0.0, 1.0)
                    .max((a as f64 + 1.0) / total),
                weight: seg.weight,
                layer_id: seg.layer_id.clone(),
                tag: seg.tag.clone(),
            });
        }
    }
    resolved
}

fn flatten_to_rgb24_into(rgba: &[u8], out: &mut Vec<u8>) {
    let needed = (rgba.len() / 4) * 3;
    out.resize(needed, 0);
    for (dst, pixel) in out.chunks_exact_mut(3).zip(rgba.chunks_exact(4)) {
        let alpha = pixel[3] as u32;
        if alpha == 255 {
            dst[0] = pixel[0];
            dst[1] = pixel[1];
            dst[2] = pixel[2];
        } else if alpha == 0 {
            dst[0] = 255;
            dst[1] = 255;
            dst[2] = 255;
        } else {
            let bg = 255 * (255 - alpha) + 127;
            dst[0] = ((pixel[0] as u32 * alpha + bg) / 255) as u8;
            dst[1] = ((pixel[1] as u32 * alpha + bg) / 255) as u8;
            dst[2] = ((pixel[2] as u32 * alpha + bg) / 255) as u8;
        }
    }
}

#[cfg(test)]
#[allow(dead_code)]
fn flatten_to_rgb24(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flatten_to_rgb24_into(rgba, &mut out);
    out
}

/// Feat-5 / GAP-03: 在 RGB24 帧上绘制拟真笔尖光标（ring / brush_silhouette / auto）与 3 帧渐隐运动尾迹。
fn draw_cursor_overlay(
    rgb: &mut [u8],
    width: u32,
    height: u32,
    cursor: (f64, f64),
    trail: &std::collections::VecDeque<(f64, f64)>,
    cursor_style: &str,
    brush_hint: Option<&str>,
) {
    draw_cursor_overlay_ex(
        rgb,
        width,
        height,
        cursor,
        trail,
        cursor_style,
        brush_hint,
        false,
    );
}

/// 支持笔尖提按高度反馈的游标绘制：空中移笔（`is_hover=true`）虚化放大，落纸行笔（`is_hover=false`）实化微缩。
#[allow(clippy::too_many_arguments)]
fn draw_cursor_overlay_ex(
    rgb: &mut [u8],
    width: u32,
    height: u32,
    cursor: (f64, f64),
    trail: &std::collections::VecDeque<(f64, f64)>,
    cursor_style: &str,
    brush_hint: Option<&str>,
    is_hover: bool,
) {
    let w = width as i32;
    let h = height as i32;
    if w <= 0 || h <= 0 {
        return;
    }
    let blend_px = |buf: &mut [u8], px: i32, py: i32, cr: u8, cg: u8, cb: u8, alpha: f32| {
        if px < 0 || py < 0 || px >= w || py >= h || alpha <= 0.0 {
            return;
        }
        let off = ((py * w + px) * 3) as usize;
        if off + 2 >= buf.len() {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        let inv = 1.0 - a;
        buf[off] = (buf[off] as f32 * inv + cr as f32 * a).round() as u8;
        buf[off + 1] = (buf[off + 1] as f32 * inv + cg as f32 * a).round() as u8;
        buf[off + 2] = (buf[off + 2] as f32 * inv + cb as f32 * a).round() as u8;
    };

    // 3-frame fading motion trail
    let mut pts: Vec<(f64, f64)> = trail.iter().copied().collect();
    pts.push(cursor);
    let seg_count = pts.len().saturating_sub(1);
    let mut tangent = (1.0_f64, 0.0_f64);
    for (seg_idx, pair) in pts.windows(2).enumerate() {
        let (px0, py0) = pair[0];
        let (px1, py1) = pair[1];
        let dx = px1 - px0;
        let dy = py1 - py0;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist >= 2.0 {
            tangent = (dx / dist, dy / dist);
        }
        if dist >= 3.0 && dist <= (width as f64 * 0.35) {
            let fade = (seg_idx + 1) as f32 / seg_count.max(1) as f32;
            let steps = (dist as i32).clamp(4, 100);
            for s in 1..steps {
                let t = s as f64 / steps as f64;
                let tx = (px0 + dx * t).round() as i32;
                let ty = (py0 + dy * t).round() as i32;
                let a = (0.38 * fade * t as f32).clamp(0.0, 0.5);
                blend_px(rgb, tx, ty, 255, 255, 255, a);
                blend_px(rgb, tx + 1, ty, 32, 32, 32, a * 0.55);
            }
        }
    }

    let use_silhouette = match cursor_style {
        "brush_silhouette" => true,
        "ring" => false,
        _ => true, // "auto"
    };
    let cx = cursor.0.round() as i32;
    let cy = cursor.1.round() as i32;
    let base_radius = (width as f64 / 210.0).clamp(6.0, 13.0) as f32;
    let radius = if is_hover {
        base_radius * 1.28
    } else {
        base_radius * 0.94
    };
    let alpha_scale = if is_hover { 0.56f32 } else { 1.0f32 };

    if use_silhouette {
        let lowered = brush_hint.unwrap_or("").to_lowercase();
        let (rx, ry) = if lowered.contains("flat")
            || lowered.contains("knife")
            || lowered.contains("oil")
        {
            (radius * 1.45, radius * 0.52) // wide flat brush / palette knife
        } else if lowered.contains("ink") || lowered.contains("water") || lowered.contains("callig")
        {
            (radius * 1.35, radius * 0.72) // tapered brush nib
        } else if lowered.contains("charcoal") || lowered.contains("pencil") {
            (radius * 1.2, radius * 0.45) // angled charcoal/pencil tip
        } else {
            (radius * 1.15, radius * 0.75)
        };
        let (tx, ty) = (tangent.0 as f32, tangent.1 as f32);
        let bound = (rx.max(ry) + 3.0).ceil() as i32;
        for dy in -bound..=bound {
            for dx in -bound..=bound {
                // Rotate into stroke tangent frame
                let lx = dx as f32 * tx + dy as f32 * ty;
                let ly = -dx as f32 * ty + dy as f32 * tx;
                let norm = ((lx / rx).powi(2) + (ly / ry).powi(2)).sqrt();
                if norm <= 0.85 {
                    blend_px(rgb, cx + dx, cy + dy, 250, 248, 242, 0.24 * alpha_scale);
                } else if norm <= 1.05 {
                    let edge = (1.0 - (norm - 0.95).abs() / 0.12).clamp(0.0, 1.0);
                    blend_px(rgb, cx + dx, cy + dy, 28, 28, 28, edge * 0.72 * alpha_scale);
                } else if norm <= 1.22 {
                    let halo = (1.0 - (norm - 1.12).abs() / 0.12).clamp(0.0, 1.0);
                    blend_px(
                        rgb,
                        cx + dx,
                        cy + dy,
                        255,
                        255,
                        255,
                        halo * 0.65 * alpha_scale,
                    );
                }
            }
        }
    } else {
        let r_ceil = (radius + 2.0).ceil() as i32;
        for dy in -r_ceil..=r_ceil {
            for dx in -r_ceil..=r_ceil {
                let d = ((dx * dx + dy * dy) as f32).sqrt();
                if (d - radius).abs() <= 1.2 {
                    let w_a = (1.0 - (d - radius).abs() / 1.2) * 0.85 * alpha_scale;
                    blend_px(rgb, cx + dx, cy + dy, 255, 255, 255, w_a);
                } else if (d - (radius - 1.5)).abs() <= 1.0 {
                    let k_a = (1.0 - (d - (radius - 1.5)).abs()) * 0.75 * alpha_scale;
                    blend_px(rgb, cx + dx, cy + dy, 24, 24, 24, k_a);
                } else if d <= 1.6 {
                    blend_px(rgb, cx + dx, cy + dy, 255, 255, 255, 0.75);
                }
            }
        }
    }
}

fn ffmpeg_args(
    out_w: u32,
    out_h: u32,
    fps: u32,
    crf: u32,
    output: &std::path::Path,
) -> Vec<String> {
    vec![
        "-y".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "rgb24".into(),
        "-s".into(),
        format!("{out_w}x{out_h}"),
        "-r".into(),
        fps.to_string(),
        "-i".into(),
        "-".into(),
        "-an".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "veryfast".into(),
        "-crf".into(),
        crf.to_string(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-movflags".into(),
        // BUG-03: Write fragmented MP4 into .part.mp4 so any sudden crash/SIGKILL still leaves
        // a valid, ffprobe-readable, playable file; final remux converts to +faststart.
        "+frag_keyframe+empty_moov+default_base_moof".into(),
        output.display().to_string(),
    ]
}

/// BUG-03: Probe the exact number of decoded video frames in a fragmented `.part.mp4`.
fn probe_mp4_frame_count(path: &std::path::Path) -> Option<usize> {
    if !path.is_file() {
        return None;
    }
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.trim().parse::<usize>().ok().filter(|&n| n > 0)
}

/// BUG-03: Fast lossless remux from fragmented `.part.mp4` to `+faststart` final MP4.
fn remux_to_faststart(src: &std::path::Path, dst: &std::path::Path) -> Result<()> {
    let status = Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-i"])
        .arg(src)
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(dst)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status();
    match status {
        Ok(s) if s.success() => {
            let _ = std::fs::remove_file(src);
            Ok(())
        }
        _ => std::fs::rename(src, dst).map_err(|error| {
            crate::tools::err_detail!(
                PreconditionFailed,
                format!("视频已编码但封装/改名到 {} 失败：{error}", dst.display())
            )
        }),
    }
}

/// BUG-03: Losslessly concatenate existing `.part.mp4` + newly encoded tail `.part.resume.mp4` into `+faststart` MP4.
fn concat_mp4_parts(
    part1: &std::path::Path,
    part2: &std::path::Path,
    dst: &std::path::Path,
) -> Result<()> {
    let list_path = dst.with_extension("concat.txt");
    let esc = |p: &std::path::Path| p.display().to_string().replace('\'', "'\\''");
    let list_content = format!(
        "file '{}'
file '{}'
",
        esc(part1),
        esc(part2)
    );
    std::fs::write(&list_path, list_content).map_err(|e| {
        crate::tools::err_detail!(PreconditionFailed, format!("写入 concat 列表失败：{e}"))
    })?;
    let out = Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-f", "concat", "-safe", "0", "-i"])
        .arg(&list_path)
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(dst)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    let _ = std::fs::remove_file(&list_path);
    match out {
        Ok(o) if o.status.success() => {
            let _ = std::fs::remove_file(part1);
            let _ = std::fs::remove_file(part2);
            Ok(())
        }
        Ok(o) => Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "断点续导无损合并失败：{}",
                String::from_utf8_lossy(&o.stderr).trim()
            )
        )),
        Err(e) => Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!("启动 ffmpeg concat 失败：{e}")
        )),
    }
}

/// PERF-03: Save a compressed PNG canvas checkpoint every 200 frames for fast resume.
fn save_frame_checkpoint(dir: &std::path::Path, frame_idx: usize, w: u32, h: u32, rgba: &[u8]) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    if let Some(png) = yanshi_render::png::encode_png(w, h, rgba) {
        let p = dir.join(format!("ckpt_{frame_idx:06}.png"));
        let tmp = dir.join(format!("ckpt_{frame_idx:06}.png.tmp"));
        if std::fs::write(&tmp, &png).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

/// PERF-03: Load the latest checkpoint PNG <= `target_frame` if present.
fn load_nearest_checkpoint(
    dir: &std::path::Path,
    target_frame: usize,
) -> Option<(usize, u32, u32, Vec<u8>)> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(usize, std::path::PathBuf)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let s = name.to_string_lossy();
        if let Some(num) = s.strip_prefix("ckpt_").and_then(|r| r.strip_suffix(".png")) {
            if let Ok(idx) = num.parse::<usize>() {
                if idx <= target_frame && best.as_ref().is_none_or(|(b, _)| idx > *b) {
                    best = Some((idx, entry.path()));
                }
            }
        }
    }
    let (idx, path) = best?;
    let bytes = std::fs::read(&path).ok()?;
    let (w, h, rgba) = yanshi_render::png::decode_png(&bytes)?;
    Some((idx, w, h, rgba))
}

struct FfmpegSink {
    child: Child,
    stdin: ChildStdin,
    stderr_drain: Option<std::thread::JoinHandle<String>>,
}

impl FfmpegSink {
    fn spawn(args: &[String]) -> Result<Self> {
        let mut child = Command::new("ffmpeg")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    missing_ffmpeg_error()
                } else {
                    crate::tools::err_detail!(
                        PreconditionFailed,
                        format!("启动 ffmpeg 失败：{error}")
                    )
                }
            })?;
        let stdin = child.stdin.take().expect("stdin 已设为 piped");
        let mut stderr = child.stderr.take().expect("stderr 已设为 piped");
        let stderr_drain = std::thread::spawn(move || {
            use std::io::Read;
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            const KEEP: usize = 4096;
            if text.len() > KEEP {
                text = text[text.len() - KEEP..].to_string();
            }
            text
        });
        Ok(Self {
            child,
            stdin,
            stderr_drain: Some(stderr_drain),
        })
    }

    fn write_frame(&mut self, rgb: &[u8]) -> Result<()> {
        self.stdin.write_all(rgb).map_err(|error| {
            crate::tools::err_detail!(
                PreconditionFailed,
                format!("往 ffmpeg 写帧失败（编码器可能已退出）：{error}")
            )
        })
    }

    /// 关 stdin、等退出；非零退出码 ⇒ 把 stderr 尾巴带进错误。
    fn finish(mut self) -> Result<()> {
        drop(self.stdin);
        let status = self.child.wait().map_err(|error| {
            crate::tools::err_detail!(PreconditionFailed, format!("等 ffmpeg 退出失败：{error}"))
        })?;
        let stderr = self
            .stderr_drain
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        if status.success() {
            Ok(())
        } else {
            Err(crate::tools::err_detail!(
                PreconditionFailed,
                format!(
                    "ffmpeg 编码失败（{status}）。stderr 尾部：{}",
                    stderr.trim()
                )
            ))
        }
    }
}

fn union_bbox(a: Bbox, b: Bbox) -> Bbox {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = (a.x + a.w).max(b.x + b.w);
    let bottom = (a.y + a.h).max(b.y + b.h);
    Bbox::new(x, y, right - x, bottom - y)
}

fn paste_region(frame: &mut [u8], frame_w: u32, x: u32, y: u32, w: u32, h: u32, rgba: &[u8]) {
    let stride = frame_w as usize * 4;
    let row_bytes = w as usize * 4;
    for row in 0..h as usize {
        let dst = (y as usize + row) * stride + x as usize * 4;
        let src = row * row_bytes;
        if dst + row_bytes <= frame.len() && src + row_bytes <= rgba.len() {
            frame[dst..dst + row_bytes].copy_from_slice(&rgba[src..src + row_bytes]);
        }
    }
}

struct ReplayOutcome {
    /// 实际抓到的帧数。
    frames: usize,
    /// 重放时被临时内核拒收的 atom（照 Web 端口径：警告 + 跳过，不中断导出）。
    warnings: Vec<String>,
    /// **缺本体 blob 的个数** ✓（B2 ✓）：重放渲染时报"缺少 blob"的本体引用数 ✓，
    missing_body: usize,
    /// **缺派生 tile 的个数** ✓（B2 ✓）：重放渲染时报"缺少 blob"的派生引用数 ✓，
    missing_derived: usize,
    /// **E3：重放分段账（ms）** —— `apply` 是 `commit_as` 喂原子的累计耗时，
    apply_ms: u64,
    render_ms: u64,
    shrink_ms: u64,
    /// GAP-04: Cursor jump statistics across canvas (>35% diagonal jumps)
    cursor_total_moves: usize,
    cursor_large_jumps: usize,
    cursor_max_jump_pct: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum BlobSource {
    /// 笔画自己的 dab 位图 / 真导入的原图（`bitmap`／`refs`／`mask`／`patch` 路径下）。
    Body,
    /// 派生 tile 索引（`tiles` 路径下）。
    Tile,
    /// 既不在本体路径、也不在 tile 路径下的引用（分类器不认识的落点）。
    Other,
}

fn classify_blob_refs(atoms: &[Atom]) -> std::collections::HashMap<String, BlobSource> {
    fn walk(
        value: &serde_json::Value,
        path: &str,
        sink: &mut std::collections::HashMap<String, std::collections::HashSet<BlobSource>>,
    ) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, child) in map {
                    walk(child, &format!("{path}.{key}"), sink);
                }
            }
            serde_json::Value::Array(items) => {
                for child in items {
                    walk(child, &format!("{path}[]"), sink);
                }
            }
            serde_json::Value::String(text) => {
                let bare = text.strip_prefix("sha256:").unwrap_or(text.as_str());
                if bare.len() == 64 && bare.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    let lowered = path.to_lowercase();
                    let class = if lowered.contains("tiles") {
                        BlobSource::Tile
                    } else if lowered.contains("bitmap")
                        || lowered.contains("refs")
                        || lowered.contains("mask")
                        || lowered.contains("patch")
                    {
                        BlobSource::Body
                    } else {
                        BlobSource::Other
                    };
                    sink.entry(bare.to_owned()).or_default().insert(class);
                }
            }
            _ => {}
        }
    }
    let mut classes: std::collections::HashMap<String, std::collections::HashSet<BlobSource>> =
        std::collections::HashMap::new();
    for atom in atoms {
        if let Ok(value) = serde_json::to_value(atom) {
            walk(&value, "", &mut classes);
        }
    }
    classes
        .into_iter()
        .map(|(hash, kinds)| {
            let class = if kinds.contains(&BlobSource::Body) {
                BlobSource::Body
            } else if kinds.contains(&BlobSource::Tile) {
                BlobSource::Tile
            } else {
                BlobSource::Other
            };
            (hash, class)
        })
        .collect()
}

fn extract_hex64(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut run = String::new();
    for ch in text.chars() {
        if ch.is_ascii_hexdigit() {
            run.push(ch);
        } else {
            if run.len() == 64 {
                found.push(std::mem::take(&mut run));
            } else {
                run.clear();
            }
        }
    }
    if run.len() == 64 {
        found.push(run);
    }
    found
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
fn replay_frames(
    atoms: &[Atom],
    store: std::sync::Arc<dyn yanshi_core::BlobStore>,
    settings: DocumentSettings,
    scratch_id: &str,
    capture_counts: &BTreeSet<usize>,
    out_w: u32,
    out_h: u32,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_progress: &mut dyn FnMut(usize, usize),
    sink: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<ReplayOutcome> {
    replay_frames_owned(
        atoms.to_vec(),
        store,
        settings,
        scratch_id,
        capture_counts,
        out_w,
        out_h,
        &TimelapseExtras::default(),
        cancel,
        on_progress,
        sink,
    )
}

fn sync_atom_to_bloom_world(world: &mut yanshi_ink_physics::InkPhysicsWorld, atom: &Atom) {
    use yanshi_ink_physics::bristle3d::{
        CornerStyle, EdgeMode, EntryStyle, ExitStyle, InkLoadDirection, NibOrientation,
    };
    use yanshi_ink_physics::two_phase_fluid::AdvectionMode;
    use yanshi_ink_physics::xuan_substrate::{InkGlueKind, XuanPaperKind};
    use yanshi_ink_physics::InkStrokeRequest;

    match atom.kind {
        AtomKind::DipInk => {
            let dp = crate::tools::tools_chinese_ink_v4::parse_dip_ink_params(&atom.payload);
            world.dip_ink(&dp);
        }
        AtomKind::ApplyAlum => {
            let layer_id = atom
                .payload
                .get("layer_id")
                .and_then(Value::as_str)
                .unwrap_or("ink");
            let paper = XuanPaperKind::parse(
                atom.payload
                    .get("paper_type")
                    .and_then(Value::as_str)
                    .unwrap_or("xuan_raw"),
            );
            let strength = atom
                .payload
                .get("strength")
                .or_else(|| atom.payload.get("alum_strength"))
                .and_then(Value::as_f64)
                .unwrap_or(0.95) as f32;
            if let Some(reg) = atom.payload.get("region").and_then(Value::as_object) {
                let x = reg.get("x").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                let y = reg.get("y").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                let w = reg
                    .get("w")
                    .or_else(|| reg.get("width"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as i32;
                let h = reg
                    .get("h")
                    .or_else(|| reg.get("height"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as i32;
                world.apply_alum_rect(
                    layer_id,
                    paper,
                    yanshi_ink_physics::tile_field::PixelRect {
                        x0: x,
                        y0: y,
                        x1: x + w,
                        y1: y + h,
                    },
                    strength,
                );
            } else if let Some(pts_v) = atom.payload.get("points").and_then(Value::as_array) {
                let mut pts = Vec::with_capacity(pts_v.len());
                for item in pts_v {
                    if let Some(a) = item.as_array() {
                        if a.len() >= 2 {
                            if let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64()) {
                                pts.push((x as f32, y as f32));
                            }
                        }
                    } else if let Some(obj) = item.as_object() {
                        if let (Some(x), Some(y)) = (
                            obj.get("x").and_then(Value::as_f64),
                            obj.get("y").and_then(Value::as_f64),
                        ) {
                            pts.push((x as f32, y as f32));
                        }
                    }
                }
                let radius = atom
                    .payload
                    .get("radius")
                    .and_then(Value::as_f64)
                    .unwrap_or(16.0) as f32;
                world.apply_alum_stroke(layer_id, paper, &pts, radius, strength);
            }
        }
        AtomKind::ImportImage => {
            if let Some(pmeta) = atom
                .payload
                .get("source")
                .and_then(|src| src.get("v4_physics_patch"))
            {
                let parse_ring = |v: Option<&Value>| -> Vec<[f32; 2]> {
                    v.and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|it| {
                                    let a = it.as_array()?;
                                    if a.len() >= 2 {
                                        Some([a[0].as_f64()? as f32, a[1].as_f64()? as f32])
                                    } else {
                                        None
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let polygon = parse_ring(pmeta.get("polygon"));
                if polygon.len() >= 3 {
                    let holes_owned: Vec<Vec<[f32; 2]>> = pmeta
                        .get("holes")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .map(|h| parse_ring(Some(h)))
                                .filter(|r| r.len() >= 3)
                                .collect()
                        })
                        .unwrap_or_default();
                    let holes_slices: Vec<&[[f32; 2]]> =
                        holes_owned.iter().map(Vec::as_slice).collect();
                    let rgb = pmeta
                        .get("rgb")
                        .and_then(Value::as_array)
                        .filter(|a| a.len() >= 3)
                        .map(|a| {
                            [
                                a[0].as_u64().unwrap_or(22) as u8,
                                a[1].as_u64().unwrap_or(22) as u8,
                                a[2].as_u64().unwrap_or(24) as u8,
                            ]
                        })
                        .unwrap_or([22, 22, 24]);
                    let parse_sl = |key: &str| -> Vec<String> {
                        pmeta
                            .get(key)
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default()
                    };
                    let ca = parse_sl("couple_alum_layers");
                    let cw = parse_sl("couple_wetness_layers");
                    let ca_refs: Vec<&str> = ca.iter().map(String::as_str).collect();
                    let cw_refs: Vec<&str> = cw.iter().map(String::as_str).collect();
                    let grad = pmeta
                        .get("ink_gradient")
                        .and_then(Value::as_object)
                        .map(|g| yanshi_ink_physics::wash_patch::WashPatchGradient {
                            from_dark: g.get("from_dark").and_then(Value::as_f64).unwrap_or(0.85)
                                as f32,
                            to_dark: g.get("to_dark").and_then(Value::as_f64).unwrap_or(0.35)
                                as f32,
                            axis_deg: g.get("axis_deg").and_then(Value::as_f64).unwrap_or(0.0)
                                as f32,
                        });
                    let preq = yanshi_ink_physics::wash_patch::InkWashPatchRequest {
                        layer_id: pmeta
                            .get("layer_id")
                            .and_then(Value::as_str)
                            .unwrap_or("ink"),
                        atom_seq: atom.seq,
                        polygon: &polygon,
                        holes: &holes_slices,
                        rgb,
                        ink_amount: pmeta
                            .get("ink_amount")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.72) as f32,
                        water: pmeta.get("water").and_then(Value::as_f64).unwrap_or(0.68) as f32,
                        pigment_type: pmeta
                            .get("pigment_type")
                            .and_then(Value::as_str)
                            .unwrap_or("pine_soot"),
                        paper_kind: XuanPaperKind::parse(
                            pmeta
                                .get("paper_type")
                                .and_then(Value::as_str)
                                .unwrap_or("xuan_raw"),
                        ),
                        fiber_edge_roughness: pmeta
                            .get("fiber_edge_roughness")
                            .and_then(Value::as_f64)
                            .unwrap_or(1.0) as f32,
                        evolve_steps: 1,
                        water_dilutes_ink: pmeta
                            .get("water_dilutes_ink")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.55) as f32,
                        backrun_strength: pmeta
                            .get("backrun_strength")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.35) as f32,
                        edge_darkening: pmeta
                            .get("edge_darkening")
                            .and_then(Value::as_f64)
                            .map(|v| v as f32),
                        ink_gradient: grad,
                        gravity_angle_deg: pmeta
                            .get("gravity_angle_deg")
                            .and_then(Value::as_f64)
                            .unwrap_or(90.0) as f32,
                        gravity_strength: pmeta
                            .get("gravity_strength")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0) as f32,
                        couple_alum_layers: &ca_refs,
                        couple_wetness_layers: &cw_refs,
                        wet_overlap_ceiling: pmeta
                            .get("wet_overlap_ceiling")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0) as f32,
                        flow_axis_deg: pmeta
                            .get("flow_axis_deg")
                            .and_then(Value::as_f64)
                            .map(|v| v as f32),
                        aged_warmth: pmeta
                            .get("aged_warmth")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0) as f32,
                    };
                    world.apply_wash_patch(&preq);
                }
                return;
            }
            let Some(meta) = atom
                .payload
                .get("source")
                .and_then(|src| src.get("v4_physics_stroke"))
            else {
                return;
            };
            let pts = crate::tools::tools_chinese_ink_v4::parse_stroke_sample_points(meta);
            if pts.is_empty() {
                return;
            }
            let parse_rgb3 = |key: &str, def: [u8; 3]| -> [u8; 3] {
                meta.get(key)
                    .and_then(Value::as_array)
                    .filter(|a| a.len() >= 3)
                    .map(|a| {
                        [
                            a[0].as_u64().unwrap_or(def[0] as u64) as u8,
                            a[1].as_u64().unwrap_or(def[1] as u64) as u8,
                            a[2].as_u64().unwrap_or(def[2] as u64) as u8,
                        ]
                    })
                    .unwrap_or(def)
            };
            let parse_str_list = |key: &str| -> Vec<String> {
                meta.get(key)
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let couple_alum_owned = parse_str_list("couple_alum_layers");
            let couple_wet_owned = parse_str_list("couple_wetness_layers");
            let couple_alum_refs: Vec<&str> =
                couple_alum_owned.iter().map(String::as_str).collect();
            let couple_wet_refs: Vec<&str> = couple_wet_owned.iter().map(String::as_str).collect();
            let ink_curve_vec: Vec<f32> = meta
                .get("ink_curve")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_f64)
                        .map(|v| v.clamp(0.02, 1.0) as f32)
                        .collect()
                })
                .unwrap_or_default();
            let req = InkStrokeRequest {
                layer_id: meta
                    .get("layer_id")
                    .and_then(Value::as_str)
                    .unwrap_or("ink"),
                atom_seq: atom.seq,
                brush_name: meta
                    .get("brush")
                    .and_then(Value::as_str)
                    .unwrap_or("maobi-jianhao"),
                brush_slot: meta
                    .get("brush_slot")
                    .and_then(Value::as_str)
                    .unwrap_or("primary"),
                size_px: meta.get("size").and_then(Value::as_f64).unwrap_or(24.0) as f32,
                points: &pts,
                use_reservoir: meta
                    .get("use_reservoir")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                fallback_tip_rgb: parse_rgb3("tip_rgb", [14, 13, 12]),
                fallback_belly_rgb: parse_rgb3("belly_rgb", [14, 13, 12]),
                fallback_tip_ink: meta.get("tip_ink").and_then(Value::as_f64).unwrap_or(0.9) as f32,
                fallback_belly_ink: meta
                    .get("belly_ink")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.45) as f32,
                fallback_water: meta.get("water").and_then(Value::as_f64).unwrap_or(0.72) as f32,
                pigment_type: meta
                    .get("pigment_type")
                    .and_then(Value::as_str)
                    .unwrap_or("pine_soot"),
                paper_kind: XuanPaperKind::parse(
                    meta.get("paper_type")
                        .and_then(Value::as_str)
                        .unwrap_or("xuan_raw"),
                ),
                asymmetric_feather: meta
                    .get("asymmetric_feather")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.55) as f32,
                po_mo_wet_gate: meta
                    .get("po_mo_wet_gate")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                evolve_steps: 1,
                entry_style: EntryStyle::parse(meta.get("entry_style").and_then(Value::as_str)),
                exit_style: ExitStyle::parse(meta.get("exit_style").and_then(Value::as_str)),
                edge_soft: meta.get("edge_soft").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                tip_taper_ratio: meta
                    .get("tip_taper_ratio")
                    .and_then(Value::as_f64)
                    .map(|v| v.clamp(0.0, 1.0) as f32),
                entry_taper_ratio: meta
                    .get("entry_taper_ratio")
                    .and_then(Value::as_f64)
                    .map(|v| v.clamp(0.0, 1.0) as f32),
                lift_fade_length: meta
                    .get("lift_fade_length")
                    .and_then(Value::as_f64)
                    .map(|v| v.clamp(0.0, 0.75) as f32),
                exit_feather_spread: meta
                    .get("exit_feather_spread")
                    .and_then(Value::as_f64)
                    .map(|v| v.clamp(0.0, 1.0) as f32),
                ink_curve: &ink_curve_vec,
                wet_repulsion: meta
                    .get("wet_repulsion")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                splay_boost: meta
                    .get("splay_boost")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                advection_mode: AdvectionMode::parse(
                    meta.get("advection_mode").and_then(Value::as_str),
                ),
                ink_load_direction: InkLoadDirection::parse(
                    meta.get("ink_load_direction").and_then(Value::as_str),
                ),
                crisp_tip_edge: meta
                    .get("crisp_tip_edge")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                nib_aspect_ratio: meta
                    .get("nib_aspect_ratio")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0) as f32,
                preserve_stroke_width: meta
                    .get("preserve_stroke_width")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                nib_angle_deg: meta
                    .get("nib_angle_deg")
                    .and_then(Value::as_f64)
                    .map(|v| v as f32),
                wet_overlap_ceiling: meta
                    .get("wet_overlap_ceiling")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                corner_pivot_flare: meta
                    .get("corner_pivot_flare")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                spline_tension: meta
                    .get("spline_tension")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                corner_angle_deg: meta
                    .get("corner_angle_deg")
                    .and_then(Value::as_f64)
                    .unwrap_or(35.0) as f32,
                edge_darkening: meta
                    .get("edge_darkening")
                    .and_then(Value::as_f64)
                    .map(|v| v as f32),
                pomo_core_sharpness: meta
                    .get("pomo_core_sharpness")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                pomo_diffusion_radius_px: meta
                    .get("pomo_diffusion_radius_px")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                pomo_feather_softness: meta
                    .get("pomo_feather_softness")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                split_onset_t: meta
                    .get("split_onset_t")
                    .and_then(Value::as_f64)
                    .map(|v| v.clamp(0.0, 1.0) as f32),
                split_cluster_variance: meta
                    .get("split_cluster_variance")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.62) as f32,
                split_channel_depth: meta
                    .get("bristle_split_channel_depth")
                    .or_else(|| meta.get("split_channel_depth"))
                    .and_then(Value::as_f64)
                    .map(|v| v.clamp(0.0, 1.0) as f32),
                split_transition_width: meta
                    .get("split_transition_width")
                    .and_then(Value::as_f64)
                    .map(|v| v.clamp(0.05, 0.50) as f32),
                split_fan_spread: meta
                    .get("split_fan_spread")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.18)
                    .clamp(0.0, 1.0) as f32,
                backrun_rim_strength: meta
                    .get("backrun_rim_strength")
                    .and_then(Value::as_f64)
                    .map(|v| v.clamp(0.0, 1.0) as f32),
                backrun_rim_width_px: meta
                    .get("backrun_rim_width_px")
                    .and_then(Value::as_f64)
                    .map(|v| v.clamp(0.5, 4.0) as f32),
                side_edge_asymmetry: meta
                    .get("side_edge_asymmetry")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .clamp(-1.0, 1.0) as f32,
                water_dilutes_ink: meta
                    .get("water_dilutes_ink")
                    .or_else(|| meta.get("water_dilutes"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.72) as f32,
                fiber_edge_roughness: meta
                    .get("fiber_edge_roughness")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0) as f32,
                backrun_strength: meta
                    .get("backrun_strength")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.35) as f32,
                entry_angle_deg: meta
                    .get("entry_angle_deg")
                    .and_then(Value::as_f64)
                    .unwrap_or(45.0) as f32,
                corner_style: CornerStyle::parse(meta.get("corner_style").and_then(Value::as_str)),
                paper_bite: meta
                    .get("paper_bite")
                    .and_then(Value::as_f64)
                    .map(|v| v as f32),
                speed_dynamics: meta
                    .get("speed_dynamics")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                root_color: meta
                    .get("root_color")
                    .and_then(Value::as_array)
                    .and_then(|a| {
                        if a.len() == 3 {
                            Some([
                                a[0].as_u64()? as u8,
                                a[1].as_u64()? as u8,
                                a[2].as_u64()? as u8,
                            ])
                        } else {
                            None
                        }
                    }),
                ink_glue: InkGlueKind::parse(meta.get("ink_glue").and_then(Value::as_str)),
                depletion_scale: meta
                    .get("depletion_scale")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0) as f32,
                reservoir_capacity: meta
                    .get("reservoir_capacity")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0) as f32,
                ink_floor: meta.get("ink_floor").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                zhuang_ku_phase: meta.get("zhuang_ku_phase").and_then(Value::as_str),
                couple_alum_layers: &couple_alum_refs,
                couple_wetness_layers: &couple_wet_refs,
                centrifugal_splay: meta
                    .get("centrifugal_splay")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                gravity_angle_deg: meta
                    .get("gravity_angle_deg")
                    .and_then(Value::as_f64)
                    .unwrap_or(90.0) as f32,
                gravity_strength: meta
                    .get("gravity_strength")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                nib_orientation: NibOrientation::parse(
                    meta.get("nib_orientation").and_then(Value::as_str),
                ),
                nib_offset_deg: meta
                    .get("nib_offset_deg")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                symmetric_wash: meta
                    .get("symmetric_wash")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                cun_ca: crate::tools::tools_chinese_ink_v4::parse_cun_ca_value(meta.get("cun_ca")),
                aged_warmth: meta
                    .get("aged_warmth")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32,
                edge_mode: EdgeMode::parse(meta.get("edge_mode").and_then(Value::as_str)),
                stroke_carryover: meta
                    .get("stroke_carryover")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                micro_reverse_hook: meta
                    .get("micro_reverse_hook")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                qiansi_connect: meta
                    .get("qiansi_connect")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                pressure_curve: crate::tools::tools_chinese_ink_v4::parse_stroke_curve_value(
                    meta.get("pressure_curve"),
                ),
                speed_curve: crate::tools::tools_chinese_ink_v4::parse_stroke_curve_value(
                    meta.get("speed_curve"),
                ),
                side_ink_gradient: meta
                    .get("side_ink_gradient")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0) as f32,
                side_ink_min_ratio: meta
                    .get("side_ink_min_ratio")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.28)
                    .clamp(0.0, 0.85) as f32,
                tip_side: yanshi_ink_physics::TipSide::parse(
                    meta.get("tip_side").and_then(Value::as_str),
                ),
                dry_edge_crispness: meta
                    .get("dry_edge_crispness")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0) as f32,
                ink_floor_luma: meta
                    .get("ink_floor_luma")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .clamp(0.0, 0.45) as f32,
                longitudinal_ink_gradient: meta
                    .get("longitudinal_ink_gradient")
                    .map(|v| {
                        if let Some(n) = v.as_f64() {
                            n.clamp(-1.0, 1.0) as f32
                        } else if let Some(st) = v.as_str() {
                            match st.trim().to_ascii_lowercase().as_str() {
                                "tip_dark_to_pale" | "dark_to_pale" | "head_dark" => 0.78,
                                "water_tip_to_dark" | "pale_to_dark" | "tail_dark" => -0.78,
                                _ => 0.0,
                            }
                        } else {
                            0.0
                        }
                    })
                    .unwrap_or(0.0),
                water_backrun_strength: meta
                    .get("water_backrun_strength")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0) as f32,
                bristle_profile_override: None,
            };
            if let Some(w_mm) = meta.get("canvas_width_mm").and_then(Value::as_f64) {
                world.set_canvas_width_mm((w_mm as f32).clamp(20.0, 4000.0));
            }
            if let Some(sm) = meta.get("sim_mode").and_then(Value::as_str) {
                let mode = match sm.trim().to_ascii_lowercase().as_str() {
                    "smooth_oracle" | "fit_smooth_oracle" | "oracle" => {
                        yanshi_ink_physics::spectral_engine::SimMode::FitSmoothOracle
                    }
                    _ => yanshi_ink_physics::spectral_engine::SimMode::InteractiveExact,
                };
                world.set_sim_mode(mode);
            }
            if let Some(dip) = meta.get("three_tone_dip").and_then(Value::as_object) {
                let water = dip
                    .get("water")
                    .and_then(Value::as_f64)
                    .unwrap_or(req.fallback_water as f64) as f32;
                let belly_mm = world
                    .canvas_physical_spec()
                    .px_to_mm(req.size_px * 0.5)
                    .clamp(0.4, 30.0);
                let base = dip
                    .get("base")
                    .and_then(Value::as_array)
                    .and_then(|a| Some((a.first()?.as_str()?, a.get(1)?.as_f64()? as f32)));
                let waist = dip.get("waist").and_then(Value::as_array).and_then(|a| {
                    Some((
                        a.first()?.as_str()?,
                        a.get(1)?.as_f64()? as f32,
                        a.get(2).and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    ))
                });
                let tip = dip
                    .get("tip")
                    .and_then(Value::as_array)
                    .and_then(|a| Some((a.first()?.as_str()?, a.get(1)?.as_f64()? as f32)));
                world.dip_spectral_three_tone(req.brush_slot, belly_mm, water, base, waist, tip);
            }
            if let Some(lcfg) = meta
                .get("leash_cfg")
                .filter(|v| v.is_object())
                .and_then(|v| {
                    serde_json::from_value::<yanshi_ink_physics::spectral_engine::LeashBrushConfig>(
                        v.clone(),
                    )
                    .ok()
                })
            {
                let _ = world.apply_stroke_leash(&req, lcfg);
            } else if meta
                .get("spectral_engine")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                let _ = world.apply_stroke_spectral(&req);
            } else {
                world.apply_stroke(&req);
            }
        }
        _ => {}
    }
}

/// 智能导演时长编排：在零跳笔（frame_every=1）前提下，按笔画弧长与创作阶段动态分配每笔渐进帧数，
/// 并在蘸墨（dip_ink）或收干（advance_drying）节点自动插入 0.3~0.5s 呼吸停顿，使成片时长贴近 `target_duration_sec`。
pub(crate) fn plan_target_duration_pacing(
    atoms: &[Atom],
    target_duration_sec: f64,
    fps: u32,
    hold_frames: usize,
    max_substroke: usize,
) -> (Vec<usize>, Vec<usize>) {
    let n = atoms.len();
    let mut sub_frames = vec![0usize; n];
    let mut pause_frames = vec![0usize; n];
    if n == 0 || target_duration_sec <= 0.0 || fps == 0 {
        return (sub_frames, pause_frames);
    }

    let target_total = ((target_duration_sec * f64::from(fps)).round() as usize).max(1);
    let body_budget = target_total
        .saturating_sub(hold_frames)
        .max(n.min(target_total));

    let single_pause = ((0.35 * f64::from(fps)).round() as usize).clamp(2, 16);
    let mut pause_indices = Vec::new();
    let mut stroke_weights: Vec<(usize, f64)> = Vec::new();
    for (i, atom) in atoms.iter().enumerate() {
        let kind_l = atom.kind.as_str().to_ascii_lowercase();
        if kind_l.contains("dip_ink")
            || kind_l.contains("advance_drying")
            || kind_l.contains("drying")
        {
            pause_indices.push(i);
            continue;
        }
        if let Some(poly) = extract_stroke_polyline_from_atom(atom) {
            let arc = polyline_arc_length(&poly).max(8.0);
            let progress = i as f64 / (n.max(1) as f64);
            let v4_stroke = atom
                .payload
                .get("object")
                .and_then(|o| o.get("data"))
                .and_then(|d| d.get("source"))
                .and_then(|s| s.get("v4_physics_stroke"));
            let stroke_size = v4_stroke
                .and_then(|s| s.get("size"))
                .and_then(|v| v.as_f64())
                .or_else(|| {
                    v4_stroke
                        .and_then(|s| s.get("radius"))
                        .and_then(|v| v.as_f64())
                        .map(|r| r * 2.0)
                })
                .or_else(|| atom.payload.get("size").and_then(|v| v.as_f64()))
                .unwrap_or(18.0);
            let is_large_wash = stroke_size >= 28.0
                || v4_stroke
                    .and_then(|s| s.get("wet_ink"))
                    .and_then(|w| w.get("water"))
                    .and_then(|v| v.as_f64())
                    .map(|w| w >= 0.65 && stroke_size >= 22.0)
                    .unwrap_or(false);
            let is_fine_finish = progress > 0.78 || (progress > 0.65 && stroke_size <= 14.0);
            // 按创作阶段加权变速：起稿中速(1.05)、大面积铺底快扫(0.72)、中景常态(1.0)、点睛/题款慢放(1.45)
            let stage_mul = if is_fine_finish {
                1.45
            } else if progress < 0.15 {
                1.05
            } else if is_large_wash {
                0.72
            } else {
                1.0
            };
            stroke_weights.push((i, arc.sqrt() * stage_mul));
        }
    }

    let max_pause_total = body_budget / 5;
    let mut used_pause = 0usize;
    for idx in pause_indices {
        if used_pause + single_pause <= max_pause_total {
            pause_frames[idx] = single_pause;
            used_pause += single_pause;
        }
    }

    let stroke_count = stroke_weights.len();
    if stroke_count == 0 {
        return (sub_frames, pause_frames);
    }
    let non_stroke_frames = n.saturating_sub(stroke_count);
    let stroke_budget = body_budget
        .saturating_sub(used_pause)
        .saturating_sub(non_stroke_frames)
        .max(stroke_count);
    let cap = max_substroke.max(24);
    let weight_sum: f64 = stroke_weights
        .iter()
        .map(|(_, w)| *w)
        .sum::<f64>()
        .max(1e-6);

    let mut assigned_sum = 0usize;
    for &(idx, w) in &stroke_weights {
        let share = ((stroke_budget as f64) * (w / weight_sum)).round() as usize;
        let clamped = share.clamp(1, cap);
        sub_frames[idx] = clamped;
        assigned_sum += clamped;
    }

    if assigned_sum < stroke_budget {
        let mut rem = stroke_budget - assigned_sum;
        let mut order = stroke_weights.clone();
        order.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        for &(idx, _) in &order {
            if rem == 0 {
                break;
            }
            if sub_frames[idx] < cap {
                let add = rem.min(cap - sub_frames[idx]);
                sub_frames[idx] += add;
                rem -= add;
            }
        }
    } else if assigned_sum > stroke_budget {
        let mut excess = assigned_sum - stroke_budget;
        let mut order = stroke_weights;
        order.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        for &(idx, _) in &order {
            if excess == 0 {
                break;
            }
            if sub_frames[idx] > 1 {
                let sub = excess.min(sub_frames[idx] - 1);
                sub_frames[idx] -= sub;
                excess -= sub;
            }
        }
    }

    (sub_frames, pause_frames)
}

/// 精确均匀抽帧：从 `1..=total_atoms` 中均匀采样恰好 `target_count` 个不重复帧位（必含末帧），
/// 避免整数步长 `ceil(total/budget)` 在导演模式下出现高达 2x 的时长偏差。
pub(crate) fn plan_exact_capture_counts(
    total_atoms: usize,
    target_count: usize,
) -> BTreeSet<usize> {
    let mut set = BTreeSet::new();
    if total_atoms == 0 || target_count == 0 {
        return set;
    }
    if target_count >= total_atoms {
        return (1..=total_atoms).collect();
    }
    if target_count == 1 {
        set.insert(total_atoms);
        return set;
    }
    let denom = (target_count - 1) as f64;
    let span = (total_atoms - 1) as f64;
    for i in 0..target_count {
        let pos = 1 + ((i as f64 / denom) * span).round() as usize;
        set.insert(pos.clamp(1, total_atoms));
    }
    set.insert(total_atoms);
    set
}

/// 导演模式（`target_duration_sec`）统一预算调度：
/// 将 `hold_frames`、湿墨收干尾帧（`drying_tail_sec`）、虚空移笔帧（`cursor_travel_frames`）、
/// 呼吸停顿帧与逐笔生长帧全部纳入 `target_duration_sec * fps` 总帧预算，
/// 并关闭预算外的 `human_rhythm` 叠加及超预算时的 `substroke_progression` 回退，杜绝成片时长超标。
fn configure_director_mode_schedule(
    atoms: &[Atom],
    target_duration_sec: f64,
    fps: u32,
    max_frames: usize,
    extras: &mut TimelapseExtras,
) -> (usize, usize, Option<BTreeSet<usize>>) {
    let total = atoms.len();
    let target_total = ((target_duration_sec * f64::from(fps)).round() as usize).max(1);
    // 导演模式由 per_atom_pause_frames 统一预算停顿，关闭预算外 human_rhythm 随机叠加
    extras.human_rhythm = false;

    let tail_overhead = if extras.live_wet_bloom && extras.drying_tail_sec > 0.0 {
        let raw_tail = ((extras.drying_tail_sec * fps.max(1) as f32).round() as usize).min(180);
        let capped_tail = raw_tail.min(target_total / 4);
        extras.drying_tail_sec = capped_tail as f32 / fps.max(1) as f32;
        capped_tail + 1
    } else if extras.live_wet_bloom {
        1
    } else {
        0
    };

    let body_budget = target_total
        .saturating_sub(extras.hold_frames)
        .saturating_sub(tail_overhead)
        .max(1);

    if total > body_budget {
        // 笔数超过正片帧预算：必须同步关闭逐笔渐进与移笔插帧，否则空 per_atom_substroke_frames
        // 会回退到 raw_n（每帧多插 2~16 帧）导致导演模式严重超标。
        extras.substroke_progression = false;
        extras.cursor_travel_frames = 0;
        extras.per_atom_substroke_frames.clear();
        extras.per_atom_pause_frames.clear();
        let exact = plan_exact_capture_counts(total, body_budget);
        (
            1usize,
            body_budget.min(max_frames.max(body_budget)),
            Some(exact),
        )
    } else {
        extras.substroke_progression = true;
        let stroke_atoms = atoms
            .iter()
            .filter(|a| extract_stroke_polyline_from_atom(a).is_some())
            .count();
        let travel_budget =
            if extras.show_cursor && extras.cursor_travel_frames > 0 && stroke_atoms > 1 {
                let transitions = stroke_atoms - 1;
                let slack = body_budget.saturating_sub(total);
                let max_travel = (slack / 2) / transitions;
                extras.cursor_travel_frames = extras.cursor_travel_frames.min(max_travel);
                transitions * extras.cursor_travel_frames
            } else {
                0
            };
        let overhead = extras.hold_frames + tail_overhead + travel_budget;
        let (per_sub, per_pause) = plan_target_duration_pacing(
            atoms,
            target_duration_sec,
            fps,
            overhead,
            extras.substroke_max_frames,
        );
        extras.per_atom_substroke_frames = per_sub;
        extras.per_atom_pause_frames = per_pause;
        (1usize, max_frames.max(target_total), None)
    }
}

#[allow(clippy::too_many_arguments)]
fn replay_frames_owned(
    atoms: Vec<Atom>,
    store: std::sync::Arc<dyn yanshi_core::BlobStore>,
    settings: DocumentSettings,
    scratch_id: &str,
    capture_counts: &BTreeSet<usize>,
    out_w: u32,
    out_h: u32,
    extras: &TimelapseExtras,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_progress: &mut dyn FnMut(usize, usize),
    sink: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<ReplayOutcome> {
    let mut scratch = Document::open(store, scratch_id, Vec::new(), settings)?;
    let mut outcome = ReplayOutcome {
        frames: 0,
        warnings: Vec::new(),
        missing_body: 0,
        missing_derived: 0,
        apply_ms: 0,
        render_ms: 0,
        shrink_ms: 0,
        cursor_total_moves: 0,
        cursor_large_jumps: 0,
        cursor_max_jump_pct: 0.0,
    };
    let blob_classes = classify_blob_refs(&atoms);
    let total_atoms = atoms.len();
    let mut missing_body_hashes: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut missing_derived_hashes: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut frame: Option<(u32, u32, Vec<u8>)> = None;
    let mut pending: Option<Bbox> = None;
    let mut pending_full = true;
    let mut last_dirty_center: Option<(f64, f64)> = None;
    let mut last_brush_hint: Option<String> = None;
    let mut cursor_trail: std::collections::VecDeque<(f64, f64)> =
        std::collections::VecDeque::with_capacity(4);
    let mut prev_doc_cursor: Option<(f64, f64)> = None;
    let mut rgb_buf: Vec<u8> = Vec::new();
    let mut capture_index: usize = 0;
    let replay_started = std::time::Instant::now();
    let mut last_progress_file_write = std::time::Instant::now();
    // PERF-03: If resuming from a frame > 0 and a checkpoint exists, preload `frame` so we skip all pre-checkpoint renders.
    let mut restored_ckpt_frame: Option<usize> = None;
    if extras.resume_from_frame > 0 {
        if let Some(ref dir) = extras.checkpoint_dir {
            if let Some((ckpt_idx, cw, ch, crgba)) =
                load_nearest_checkpoint(dir, extras.resume_from_frame)
            {
                frame = Some((cw, ch, crgba));
                pending_full = false;
                restored_ckpt_frame = Some(ckpt_idx);
            }
        }
    }
    let mut segment: Vec<Atom> = Vec::new();
    let mut segment_kinds: Vec<&'static str> = Vec::new();
    let mut segment_start = 0usize;
    let mut bloom_world: Option<yanshi_ink_physics::InkPhysicsWorld> = None;
    let mut pending_bloom_atoms: Vec<Atom> = Vec::new();
    let mut bloom_rgb_buf: Vec<u8> = Vec::new();
    let mut segment_rhythm_extra: usize = 0usize;
    let mut segment_polyline: Option<Vec<(f64, f64)>> = None;
    let mut segment_airborne: Option<Vec<(f64, f64)>> = None;
    let mut prev_airborne_poly: Option<Vec<(f64, f64)>> = None;
    let mut prev_clean_rgb: Option<Vec<u8>> = None;
    let mut substroke_rgb_buf: Vec<u8> = Vec::new();
    let mut apply_ns: u128 = 0;
    let mut render_ns: u128 = 0;
    for (index, atom) in atoms.into_iter().enumerate() {
        if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(crate::tools::err_detail!(Conflict, "过程视频导出已取消"));
        }
        let committed = index + 1;
        if let Some(b) = atom
            .payload
            .get("object")
            .and_then(|o| o.get("data"))
            .and_then(|d| d.get("brush"))
            .and_then(Value::as_str)
        {
            last_brush_hint = Some(b.to_owned());
        }
        if extras.human_rhythm {
            segment_rhythm_extra = segment_rhythm_extra.saturating_add(
                yanshi_ink_physics::rhythm::human_rhythm_extra_frames(
                    atom.kind.as_str(),
                    &atom.payload,
                    extras.fps,
                ),
            );
        }
        if extras.live_wet_bloom {
            if let Some(ref mut bw) = bloom_world {
                sync_atom_to_bloom_world(bw, &atom);
            } else {
                pending_bloom_atoms.push(atom.clone());
            }
        }
        if extras.substroke_progression {
            if let Some(poly) = extract_stroke_polyline_from_atom(&atom) {
                segment_polyline = Some(poly);
                segment_airborne = extract_airborne_polyline_from_atom(&atom);
            }
        }
        segment_kinds.push(atom.kind.as_str());
        segment.push(atom);
        let is_capture = capture_counts.contains(&committed);
        let is_last = index + 1 == total_atoms;
        if !is_capture && !is_last {
            continue;
        }
        let kinds = std::mem::take(&mut segment_kinds);
        let t_apply = std::time::Instant::now();
        let committed_result = scratch.commit_segment_as(
            std::mem::take(&mut segment),
            true,
            &mut crate::timings::CommitPhases::default(),
        );
        apply_ns += t_apply.elapsed().as_nanos();
        match committed_result {
            Ok(result) => {
                for (offset, seg_outcome) in result.atoms.iter().enumerate() {
                    let atom_committed = segment_start + offset + 1;
                    let atom_kind = kinds.get(offset).copied().unwrap_or("unknown");
                    match &seg_outcome.error {
                        Some(error) => {
                            outcome.warnings.push(format!(
                                "第 {atom_committed} 个 atom（{atom_kind}）重放时被拒：{}",
                                error.context.detail.as_deref().unwrap_or("")
                            ));
                            if error.code == ErrorCode::ReferenceNotFound {
                                if let Some(hash) = error.context.blob_hash.as_deref() {
                                    let bare = hash.strip_prefix("sha256:").unwrap_or(hash);
                                    match blob_classes.get(bare) {
                                        Some(BlobSource::Tile) => {
                                            missing_derived_hashes.insert(bare.to_string());
                                        }
                                        _ => {
                                            missing_body_hashes.insert(bare.to_string());
                                        }
                                    }
                                }
                            }
                        }
                        None => {
                            if !seg_outcome.duplicate {
                                match seg_outcome.dirty_bbox {
                                    Some([x, y, w, h]) => {
                                        let dirty = Bbox::new(x, y, w, h);
                                        last_dirty_center = Some((x + w * 0.5, y + h * 0.5));
                                        pending = Some(match pending {
                                            Some(previous) => union_bbox(previous, dirty),
                                            None => dirty,
                                        });
                                    }
                                    None => pending_full = true,
                                }
                            }
                        }
                    }
                }
            }
            Err(error) => {
                outcome.warnings.push(format!(
                    "第 {}..{committed} 个 atom 段提交失败：{}",
                    segment_start + 1,
                    error.context.detail.as_deref().unwrap_or("")
                ));
            }
        }
        segment_start = committed;
        if !is_capture {
            continue;
        }
        let state = scratch.state();
        let (doc_w, doc_h) = (state.width, state.height);
        if doc_w == 0 || doc_h == 0 {
            continue;
        }
        // PERF-03: When resuming (`resume_from_frame > 0`), skip expensive 4K pixel renders for
        // already-encoded frames; if a checkpoint was loaded, accumulate dirty regions only after it.
        if capture_index < extras.resume_from_frame {
            if let Some(ckpt_idx) = restored_ckpt_frame {
                if capture_index < ckpt_idx {
                    pending = None;
                    pending_full = false;
                }
            } else {
                pending_full = true;
            }
            capture_index += 1;
            continue;
        }
        let size_changed = frame
            .as_ref()
            .map(|(w, h, _)| *w != doc_w || *h != doc_h)
            .unwrap_or(false);
        if pending_full || size_changed || frame.is_none() {
            let region = Bbox::new(0.0, 0.0, doc_w as f64, doc_h as f64);
            let t_render = std::time::Instant::now();
            let (width, height, rgba) = scratch.render_region_raw(region)?;
            render_ns += t_render.elapsed().as_nanos();
            frame = Some((width, height, rgba));
        } else if let (Some(dirty), Some((frame_w, _, buffer))) = (pending, &mut frame) {
            let x0 = ((dirty.x.floor() as i64) - 1).max(0);
            let y0 = ((dirty.y.floor() as i64) - 1).max(0);
            let x1 = ((dirty.x + dirty.w).ceil() as i64 + 1).min(doc_w as i64);
            let y1 = ((dirty.y + dirty.h).ceil() as i64 + 1).min(doc_h as i64);
            if x1 > x0 && y1 > y0 {
                let region = Bbox::new(x0 as f64, y0 as f64, (x1 - x0) as f64, (y1 - y0) as f64);
                let t_render = std::time::Instant::now();
                let (width, height, rgba) = scratch.render_region_raw(region)?;
                render_ns += t_render.elapsed().as_nanos();
                paste_region(buffer, *frame_w, x0 as u32, y0 as u32, width, height, &rgba);
            }
        }
        for warning in scratch.last_render_warnings() {
            if !outcome.warnings.contains(warning) {
                outcome.warnings.push(warning.clone());
            }
            if warning.contains("缺少 blob") {
                for hash in extract_hex64(warning) {
                    match blob_classes.get(&hash) {
                        Some(BlobSource::Tile) => {
                            missing_derived_hashes.insert(hash);
                        }
                        Some(BlobSource::Body) | Some(BlobSource::Other) | None => {
                            missing_body_hashes.insert(hash);
                        }
                    }
                }
            }
        }
        // PERF-02: In streaming replay mode, periodically trim scratch transient caches
        // whenever pixel cache exceeds 128 MB so 4K export stays bounded in RAM.
        if extras.streaming && scratch.pixel_bytes() > 128 * 1024 * 1024 {
            scratch.clear_transient_caches();
        }
        let seg_dirty_for_sub = pending;
        pending = None;
        pending_full = false;
        let current_capture_idx = capture_index;
        capture_index += 1;
        if current_capture_idx < extras.resume_from_frame {
            continue;
        }
        if extras.live_wet_bloom && bloom_world.is_none() && doc_w > 0 && doc_h > 0 {
            let mut seed = 0xCBF2_9CE4_8422_2325u64;
            for b in scratch_id.as_bytes() {
                seed ^= u64::from(*b);
                seed = seed.wrapping_mul(0x0000_0100_0000_01B3);
            }
            let mut bw = yanshi_ink_physics::InkPhysicsWorld::new(seed, doc_w, doc_h);
            for pa in pending_bloom_atoms.drain(..) {
                sync_atom_to_bloom_world(&mut bw, &pa);
            }
            bloom_world = Some(bw);
        }
        if extras.live_wet_bloom {
            if let Some(ref mut bw) = bloom_world {
                if bw.total_active_fluid_tiles() > 0 {
                    bw.step_active_tiles(extras.bloom_substeps_per_frame.max(1) as usize);
                }
            }
        }
        let (_, _, buffer) = frame.as_ref().expect("抓帧前帧缓冲必然已建");
        let scaled_owned;
        let scaled: &[u8] = if doc_w == out_w && doc_h == out_h {
            buffer.as_slice()
        } else {
            scaled_owned = yanshi_core::resample::resample_rgba(
                buffer,
                doc_w,
                doc_h,
                out_w,
                out_h,
                yanshi_core::resample::ResampleFilter::Bilinear,
            )
            .ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("帧缩放失败（{doc_w}×{doc_h} ⇒ {out_w}×{out_h}）")
                )
            })?;
            scaled_owned.as_slice()
        };
        let seg_poly_owned = segment_polyline.take();
        let seg_airborne_owned = segment_airborne.take();
        flatten_to_rgb24_into(scaled, &mut rgb_buf);
        if extras.substroke_progression && current_capture_idx >= extras.resume_from_frame {
            if let (Some(ref pre_rgb), Some(ref poly)) = (&prev_clean_rgb, &seg_poly_owned) {
                if pre_rgb.len() == rgb_buf.len() {
                    let total_len = polyline_arc_length(poly);
                    let raw_n = if extras.substroke_px_per_frame > 0.0 {
                        (total_len / f64::from(extras.substroke_px_per_frame)).ceil() as usize
                    } else {
                        extras.substroke_min_frames
                    };
                    let n_frames = if !extras.per_atom_substroke_frames.is_empty() {
                        extras
                            .per_atom_substroke_frames
                            .get(index)
                            .copied()
                            .unwrap_or(1)
                            .max(1)
                    } else {
                        raw_n
                            .max(extras.substroke_min_frames)
                            .min(extras.substroke_max_frames)
                    };
                    // 笔间虚空移笔弧线（V7.5 P1-4：优先沿书法 3D 规划的 airborne_to_next 真实空中轨迹插值）
                    if extras.show_cursor && extras.cursor_travel_frames > 0 {
                        let scale_x = out_w as f64 / doc_w.max(1) as f64;
                        let scale_y = out_h as f64 / doc_h.max(1) as f64;
                        if let Some(ref air_poly) = prev_airborne_poly {
                            let air_len = polyline_arc_length(air_poly);
                            if air_len * scale_x.max(scale_y) > 4.0 {
                                substroke_rgb_buf.resize(pre_rgb.len(), 0);
                                substroke_rgb_buf.copy_from_slice(pre_rgb);
                                let mut prev_c_rect: Option<(usize, usize, usize, usize)> = None;
                                for ti in 1..=extras.cursor_travel_frames {
                                    if let Some(r) = prev_c_rect.take() {
                                        restore_rgb24_rect(
                                            pre_rgb,
                                            &mut substroke_rgb_buf,
                                            out_w,
                                            out_h,
                                            r,
                                        );
                                    }
                                    let u = ti as f64 / (extras.cursor_travel_frames + 1) as f64;
                                    let (tx, ty) = sample_polyline_at_len(air_poly, air_len * u);
                                    let mx = tx * scale_x;
                                    let my = ty * scale_y;
                                    draw_cursor_overlay_ex(
                                        &mut substroke_rgb_buf,
                                        out_w,
                                        out_h,
                                        (mx, my),
                                        &cursor_trail,
                                        &extras.cursor_style,
                                        last_brush_hint.as_deref(),
                                        true,
                                    );
                                    prev_c_rect = Some(cursor_overlay_dirty_rect(
                                        out_w,
                                        out_h,
                                        (mx, my),
                                        &cursor_trail,
                                    ));
                                    sink(&substroke_rgb_buf)?;
                                    outcome.frames += 1;
                                }
                            }
                        } else if let Some((px, py)) = prev_doc_cursor {
                            let (sx0, sy0) = (px * scale_x, py * scale_y);
                            let (sx1, sy1) = (poly[0].0 * scale_x, poly[0].1 * scale_y);
                            let dist = ((sx1 - sx0).powi(2) + (sy1 - sy0).powi(2)).sqrt();
                            if dist > 8.0 {
                                substroke_rgb_buf.resize(pre_rgb.len(), 0);
                                substroke_rgb_buf.copy_from_slice(pre_rgb);
                                let mut prev_c_rect: Option<(usize, usize, usize, usize)> = None;
                                for ti in 1..=extras.cursor_travel_frames {
                                    if let Some(r) = prev_c_rect.take() {
                                        restore_rgb24_rect(
                                            pre_rgb,
                                            &mut substroke_rgb_buf,
                                            out_w,
                                            out_h,
                                            r,
                                        );
                                    }
                                    let u = ti as f64 / (extras.cursor_travel_frames + 1) as f64;
                                    let lift =
                                        (u * std::f64::consts::PI).sin() * (dist * 0.08).min(24.0);
                                    let mx = sx0 + (sx1 - sx0) * u;
                                    let my = sy0 + (sy1 - sy0) * u - lift;
                                    draw_cursor_overlay_ex(
                                        &mut substroke_rgb_buf,
                                        out_w,
                                        out_h,
                                        (mx, my),
                                        &cursor_trail,
                                        &extras.cursor_style,
                                        last_brush_hint.as_deref(),
                                        true,
                                    );
                                    prev_c_rect = Some(cursor_overlay_dirty_rect(
                                        out_w,
                                        out_h,
                                        (mx, my),
                                        &cursor_trail,
                                    ));
                                    sink(&substroke_rgb_buf)?;
                                    outcome.frames += 1;
                                }
                            }
                        }
                    }
                    // 渐进落笔生长帧（单笔预计算弧长缓存 + 脏矩形增量更新，避免逐帧 O(|dirty_px| × |segs|) 投影与整画布拷贝）
                    if n_frames > 1 {
                        let arc_cache = SubstrokeArcCache::build(
                            pre_rgb,
                            &rgb_buf,
                            out_w,
                            out_h,
                            seg_dirty_for_sub,
                            doc_w,
                            doc_h,
                            poly,
                            total_len,
                        );
                        substroke_rgb_buf.resize(rgb_buf.len(), 0);
                        substroke_rgb_buf.copy_from_slice(pre_rgb);
                        let mut prev_c_rect: Option<(usize, usize, usize, usize)> = None;
                        for fi in 1..n_frames {
                            if let Some(r) = prev_c_rect.take() {
                                restore_rgb24_rect(
                                    pre_rgb,
                                    &mut substroke_rgb_buf,
                                    out_w,
                                    out_h,
                                    r,
                                );
                            }
                            let u = fi as f64 / n_frames as f64;
                            let p = substroke_ease_progress(u, &extras.substroke_speed_curve);
                            let rev_len = total_len * p;
                            arc_cache.apply_prefix(
                                pre_rgb,
                                &rgb_buf,
                                rev_len,
                                false,
                                &mut substroke_rgb_buf,
                            );
                            if extras.show_cursor {
                                let (tx, ty) = sample_polyline_at_len(poly, rev_len);
                                let sx = tx * (out_w as f64 / doc_w.max(1) as f64);
                                let sy = ty * (out_h as f64 / doc_h.max(1) as f64);
                                draw_cursor_overlay(
                                    &mut substroke_rgb_buf,
                                    out_w,
                                    out_h,
                                    (sx, sy),
                                    &cursor_trail,
                                    &extras.cursor_style,
                                    last_brush_hint.as_deref(),
                                );
                                prev_c_rect = Some(cursor_overlay_dirty_rect(
                                    out_w,
                                    out_h,
                                    (sx, sy),
                                    &cursor_trail,
                                ));
                            }
                            sink(&substroke_rgb_buf)?;
                            outcome.frames += 1;
                        }
                    }
                }
            }
        }
        if extras.substroke_progression {
            match prev_clean_rgb.as_mut() {
                Some(buf) => {
                    buf.resize(rgb_buf.len(), 0);
                    buf.copy_from_slice(&rgb_buf);
                }
                None => {
                    prev_clean_rgb = Some(rgb_buf.clone());
                }
            }
        }
        let clean_last_rgb = if is_last
            && ((extras.hold_frames > 0 && extras.show_cursor) || extras.live_wet_bloom)
        {
            Some(rgb_buf.clone())
        } else {
            None
        };
        let clean_base_for_bloom = if extras.live_wet_bloom
            && bloom_world
                .as_ref()
                .is_some_and(|bw| bw.total_active_fluid_tiles() > 0)
        {
            Some(rgb_buf.clone())
        } else {
            None
        };
        if let (Some(ref bw), Some(ref base_rgb)) = (&bloom_world, &clean_base_for_bloom) {
            if bw.total_active_fluid_tiles() > 0 {
                rgb_buf.copy_from_slice(base_rgb);
                bw.composite_active_fluid_onto_rgb24(out_w, out_h, &mut rgb_buf);
            }
        }
        if let Some((cx, cy)) = last_dirty_center {
            if let Some((px, py)) = prev_doc_cursor {
                let diag = ((doc_w as f64).powi(2) + (doc_h as f64).powi(2))
                    .sqrt()
                    .max(1.0);
                let dist = ((cx - px).powi(2) + (cy - py).powi(2)).sqrt();
                let pct = dist / diag;
                outcome.cursor_total_moves += 1;
                if pct > outcome.cursor_max_jump_pct {
                    outcome.cursor_max_jump_pct = pct;
                }
                if pct > 0.35 {
                    outcome.cursor_large_jumps += 1;
                }
            }
            prev_doc_cursor = Some((cx, cy));
            prev_airborne_poly = seg_airborne_owned;
            if extras.show_cursor {
                let sx = cx * (out_w as f64 / doc_w.max(1) as f64);
                let sy = cy * (out_h as f64 / doc_h.max(1) as f64);
                draw_cursor_overlay(
                    &mut rgb_buf,
                    out_w,
                    out_h,
                    (sx, sy),
                    &cursor_trail,
                    &extras.cursor_style,
                    last_brush_hint.as_deref(),
                );
                if cursor_trail.len() >= 3 {
                    cursor_trail.pop_front();
                }
                cursor_trail.push_back((sx, sy));
            }
        }
        // PERF-03: Save a compressed canvas checkpoint every 200 captured frames for instant resume
        if let Some(ref ckpt_dir) = extras.checkpoint_dir {
            if current_capture_idx > 0 && current_capture_idx % 200 == 0 {
                if let Some((fw, fh, ref fbuf)) = frame {
                    save_frame_checkpoint(ckpt_dir, current_capture_idx, fw, fh, fbuf);
                }
            }
        }
        sink(&rgb_buf)?;
        outcome.frames += 1;
        if let Some(&pause_n) = extras.per_atom_pause_frames.get(index) {
            segment_rhythm_extra = segment_rhythm_extra.max(pause_n);
        }
        if (extras.human_rhythm || !extras.per_atom_pause_frames.is_empty())
            && segment_rhythm_extra > 0
            && !is_last
        {
            let extra_n = segment_rhythm_extra.min(24);
            for _ in 0..extra_n {
                if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
                    return Err(crate::tools::err_detail!(Conflict, "过程视频导出已取消"));
                }
                if extras.live_wet_bloom {
                    if let Some(ref mut bw) = bloom_world {
                        if bw.total_active_fluid_tiles() > 0 {
                            bw.step_active_tiles(extras.bloom_substeps_per_frame.max(1) as usize);
                            if let Some(ref base_rgb) = clean_base_for_bloom {
                                bloom_rgb_buf.clear();
                                bloom_rgb_buf.extend_from_slice(base_rgb);
                                bw.composite_active_fluid_onto_rgb24(
                                    out_w,
                                    out_h,
                                    &mut bloom_rgb_buf,
                                );
                                sink(&bloom_rgb_buf)?;
                                outcome.frames += 1;
                                continue;
                            }
                        }
                    }
                }
                sink(&rgb_buf)?;
                outcome.frames += 1;
            }
        }
        segment_rhythm_extra = 0;
        let planned_remaining = capture_counts
            .len()
            .saturating_sub(extras.resume_from_frame)
            .max(1);
        on_progress(outcome.frames, planned_remaining);
        if let Some(ref pf) = extras.progress_file {
            if last_progress_file_write.elapsed() >= std::time::Duration::from_secs(5) {
                let elapsed_sec = replay_started.elapsed().as_secs_f64();
                let rate = outcome.frames as f64 / elapsed_sec.max(0.001);
                let eta_sec = ((planned_remaining.saturating_sub(outcome.frames)) as f64
                    / rate.max(0.001))
                .max(0.0);
                crate::tools::tools_batch::write_progress_json_atomic(
                    pf,
                    &json!({
                        "phase": "export_timelapse",
                        "done_frames": outcome.frames,
                        "total_frames": planned_remaining,
                        "percent": (((outcome.frames as f64 / planned_remaining as f64) * 100.0).min(100.0) * 10.0).round() / 10.0,
                        "elapsed_sec": (elapsed_sec * 10.0).round() / 10.0,
                        "eta_sec": (eta_sec * 10.0).round() / 10.0,
                        "rss_mb": crate::tools::tools_batch::current_process_rss_mb(),
                    }),
                );
                last_progress_file_write = std::time::Instant::now();
            }
        }
        // B-03: 每 60 帧按块释放 scratch 瞬态缓存，防止 4K 重放内存峰值持续增长
        if outcome.frames % 60 == 0 {
            scratch.clear_transient_caches();
        }
        if is_last && extras.live_wet_bloom {
            if let Some(ref mut bw) = bloom_world {
                let tail_frames = ((extras.drying_tail_sec.max(0.0) * extras.fps.max(1) as f32)
                    .round() as usize)
                    .min(180);
                for _ in 0..tail_frames {
                    if bw.total_active_fluid_tiles() == 0 {
                        break;
                    }
                    if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
                        return Err(crate::tools::err_detail!(Conflict, "过程视频导出已取消"));
                    }
                    bw.step_active_tiles(extras.bloom_substeps_per_frame.max(1) as usize);
                    let base_tail = clean_last_rgb.as_deref().unwrap_or(&rgb_buf);
                    bloom_rgb_buf.clear();
                    bloom_rgb_buf.extend_from_slice(base_tail);
                    bw.composite_active_fluid_onto_rgb24(out_w, out_h, &mut bloom_rgb_buf);
                    sink(&bloom_rgb_buf)?;
                    outcome.frames += 1;
                }
                if bw.total_active_fluid_tiles() > 0 {
                    bw.dry_all_layers(120);
                }
                // 末帧以精确干燥静态帧收尾，保证与 export_png 逐像素 MAE == 0
                let final_rgb = clean_last_rgb.as_deref().unwrap_or(&rgb_buf);
                sink(final_rgb)?;
                outcome.frames += 1;
            }
        }
        if is_last && extras.hold_frames > 0 {
            let hold_rgb = clean_last_rgb.as_deref().unwrap_or(&rgb_buf);
            for _ in 0..extras.hold_frames {
                if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
                    return Err(crate::tools::err_detail!(Conflict, "过程视频导出已取消"));
                }
                sink(hold_rgb)?;
                outcome.frames += 1;
            }
        }
    }
    outcome.missing_body = missing_body_hashes.len();
    outcome.missing_derived = missing_derived_hashes.len();
    outcome.apply_ms = (apply_ns / 1_000_000) as u64;
    outcome.render_ms = (render_ns / 1_000_000) as u64;
    if outcome.missing_body > 0 {
        return Err(crate::tools::err_detail!(ReferenceNotFound, format!("过程视频缺本体 blob ⇒ 无法导出（missing_body={}，missing_derived={}）⇒ 补齐被引用的本体 blob 再导出；只缺派生 tile 时仍可导出", outcome.missing_body, outcome.missing_derived )));
    }
    Ok(outcome)
}

pub(super) fn write_export_timelapse(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let started = std::time::Instant::now();
    let doc_id = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &doc_id)?;
    let raw_path = optional_str(args, "path")
        .or_else(|| optional_str(args, "output_path"))
        .ok_or_else(|| crate::tools::err_detail!(InvalidArgument, "缺少必填参数 path（或别名 output_path）"))?;
    let path = guarded_output_path(ctx, &raw_path)?;
    let mut delete_on_failure = DeleteTargetOnFailure::new(Some(path.clone()));

    let fps = optional_count(args, "fps")?
        .map(|value| value as u32)
        .unwrap_or(DEFAULT_FPS)
        .clamp(1, 60);
    let frame_every = optional_count(args, "frame_every")?;
    let duration_sec = args.get("duration_sec").and_then(Value::as_f64);
    let target_duration_sec = args
        .get("target_duration_sec")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| v.clamp(1.0, 600.0));
    let width_cap = match optional_count(args, "width")? {
        Some(v) => v as u32,
        None => optional_count(args, "max_dim")?
            .map(|v| v as u32)
            .unwrap_or(DEFAULT_WIDTH),
    }
    .max(16);
    let crf = optional_count(args, "crf")?
        .map(|value| value as u32)
        .unwrap_or(DEFAULT_CRF)
        .min(51);
    let max_frames = optional_count(args, "max_frames")?
        .map(|value| value as usize)
        .unwrap_or(DEFAULT_MAX_FRAMES)
        .max(1);
    let run_async = args.get("async").and_then(Value::as_bool).unwrap_or(false);
    let timeline_segments = parse_timeline_segments(args)?;
    let easing = optional_str(args, "easing");
    if let Some(ref e) = easing {
        if !matches!(e.as_str(), "linear" | "front_loaded" | "ease_in_out") {
            crate::tools::bail_invalid!(
                "未知 easing「{e}」⇒ 可用：linear / front_loaded / ease_in_out"
            );
        }
    }
    let hold_end_sec = args
        .get("hold_end_sec")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| {
            target_duration_sec
                .map(|td| (td * 0.12).clamp(0.8, 2.0))
                .unwrap_or(0.0)
        })
        .clamp(0.0, 30.0);
    let hold_frames = if hold_end_sec > 0.0 {
        (hold_end_sec * fps as f64).round() as usize
    } else {
        0
    };
    let mut resume_from_frame = optional_count(args, "resume_from_frame")?.unwrap_or(0) as usize;
    let resume_auto = optional_str(args, "resume")
        .map(|s| s == "auto")
        .unwrap_or(false);
    let show_cursor = args
        .get("show_cursor")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cursor_style = match optional_str(args, "cursor_style") {
        Some(s) if s == "brush_tip" => "brush_silhouette".to_owned(),
        Some(s) => {
            if !matches!(s.as_str(), "ring" | "brush_silhouette" | "auto") {
                crate::tools::bail_invalid!(
                    "未知 cursor_style「{s}」⇒ 可用：ring / brush_silhouette / brush_tip / auto"
                );
            }
            s
        }
        None => "auto".to_owned(),
    };
    let streaming = args
        .get("streaming")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let progress_file = optional_str(args, "progress_file").map(std::path::PathBuf::from);
    let tmp_path = path.with_extension("part.mp4");
    let ckpt_dir = path.with_extension("ckpt");
    if resume_auto && resume_from_frame == 0 {
        if let Some(existing_frames) = probe_mp4_frame_count(&tmp_path) {
            resume_from_frame = existing_frames;
        }
    }
    let live_wet_bloom = args
        .get("live_wet_bloom")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let bloom_substeps_per_frame = args
        .get("bloom_substeps_per_frame")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(1, 16) as u8;
    let drying_tail_sec = args
        .get("drying_tail_sec")
        .and_then(Value::as_f64)
        .unwrap_or(1.2)
        .clamp(0.0, 10.0) as f32;
    let human_rhythm = args
        .get("human_rhythm")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let substroke_progression = args
        .get("substroke_progression")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let substroke_px_per_frame = args
        .get("substroke_px_per_frame")
        .and_then(Value::as_f64)
        .unwrap_or(36.0)
        .clamp(4.0, 512.0) as f32;
    let substroke_min_frames = args
        .get("substroke_min_frames")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(1, 32) as usize;
    let substroke_max_frames = args
        .get("substroke_max_frames")
        .and_then(Value::as_u64)
        .unwrap_or(16)
        .clamp(substroke_min_frames as u64, 64) as usize;
    let substroke_speed_curve = args
        .get("substroke_speed_curve")
        .and_then(Value::as_str)
        .unwrap_or("calligraphic_ease")
        .to_owned();
    let cursor_travel_frames = args
        .get("cursor_travel_frames")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(0, 12) as usize;
    let mut extras = TimelapseExtras {
        hold_frames,
        resume_from_frame,
        show_cursor,
        cursor_style,
        streaming,
        resume_auto,
        checkpoint_dir: Some(ckpt_dir),
        progress_file,
        live_wet_bloom,
        bloom_substeps_per_frame,
        drying_tail_sec,
        human_rhythm: if target_duration_sec.is_some() {
            false
        } else {
            human_rhythm
        },
        fps,
        substroke_progression: substroke_progression || target_duration_sec.is_some(),
        substroke_px_per_frame,
        substroke_min_frames,
        substroke_max_frames,
        substroke_speed_curve,
        cursor_travel_frames,
        per_atom_substroke_frames: Vec::new(),
        per_atom_pause_frames: Vec::new(),
    };

    let (atoms, store, settings, source_w, source_h) = {
        let document = ctx.workspace.document_mut(&doc_id).map_err(|_| {
            crate::tools::err_detail!(
                ReferenceNotFound,
                format!("文档 {doc_id} 未打开 ⇒ 无法导出过程视频")
            )
        })?;
        // B-03: 导出前释放主文档渲染/区域瞬态缓存，防止同进程 4K 双倍内存占用触发 OOM / EOF
        document.clear_transient_caches();
        let state = document.state();
        let atoms_vec = document.log().atoms().to_vec();
        let (w, h) = (state.width, state.height);
        (
            atoms_vec,
            ctx.workspace.store(),
            ctx.workspace.settings().clone(),
            w,
            h,
        )
    };
    if atoms.len() <= 1 {
        crate::tools::bail_invalid!(
            "文档 {doc_id} 里还没有绘画过程（只有 {} 个 atom）⇒ 先画几笔再导出",
            atoms.len()
        );
    }
    if source_w == 0 || source_h == 0 {
        crate::tools::bail_invalid!("文档 {doc_id} 尺寸不可用（{source_w}×{source_h}）");
    }

    probe_ffmpeg()?;

    let total = atoms.len();
    let (step, effective_max_frames, director_exact_capture) = if let Some(td) = target_duration_sec
    {
        configure_director_mode_schedule(&atoms, td, fps, max_frames, &mut extras)
    } else {
        (
            compute_step(total, frame_every, duration_sec, fps, max_frames),
            max_frames,
            None,
        )
    };
    let resolved_segments = timeline_segments
        .as_deref()
        .map(|segs| resolve_segments_against_atoms(&atoms, segs));
    let capture: BTreeSet<usize> = if let Some(exact) = director_exact_capture {
        if resolved_segments.is_none() && matches!(easing.as_deref(), None | Some("linear")) {
            exact
        } else {
            plan_capture_counts_advanced(
                total,
                step,
                effective_max_frames,
                resolved_segments.as_deref(),
                easing.as_deref(),
            )
            .into_iter()
            .collect()
        }
    } else {
        plan_capture_counts_advanced(
            total,
            step,
            effective_max_frames,
            resolved_segments.as_deref(),
            easing.as_deref(),
        )
        .into_iter()
        .collect()
    };
    let (out_w, out_h) = output_size(source_w, source_h, width_cap);

    let job_id = {
        let document = ctx.workspace.document_mut(&doc_id)?;
        let id = document.jobs_mut().submit_with_ttl(
            "export_timelapse",
            ctx.session.clone(),
            ctx.now,
            TIMELAPSE_JOB_TTL_SECONDS,
        );
        let _ = document.jobs_mut().begin(&id, ctx.now);
        id
    };
    if run_async {
        let live = {
            let document = ctx.workspace.document_mut(&doc_id)?;
            document.jobs_mut().attach_live(&job_id)?
        };
        delete_on_failure.disarm();
        let bg_job_id = job_id.clone();
        let bg_doc_id = doc_id.clone();
        let bg_path = path.clone();
        let planned_frames = capture.len();
        std::thread::Builder::new()
            .name(format!("yanshi-timelapse-{bg_job_id}"))
            .spawn(move || {
                let outcome = encode_timelapse_to_disk(
                    atoms,
                    store,
                    settings,
                    &bg_doc_id,
                    &bg_job_id,
                    &capture,
                    total,
                    step,
                    fps,
                    crf,
                    out_w,
                    out_h,
                    source_w,
                    source_h,
                    &extras,
                    &tmp_path,
                    &bg_path,
                    started,
                    Some(live.cancel_flag()),
                    &mut |done, planned| {
                        let pct = ((done as f64 / planned.max(1) as f64) * 100.0).min(100.0);
                        live.set_progress(json!({
                            "phase": "render",
                            "frames_done": done,
                            "frames_total": planned,
                            "percent": (pct * 10.0).round() / 10.0,
                        }));
                    },
                );
                match outcome {
                    Ok(result) => live.complete_with_result(result),
                    Err(error) => {
                        if !extras.resume_auto {
                            let _ = std::fs::remove_file(&tmp_path);
                        }
                        live.fail(&error);
                    }
                }
            })
            .map_err(|error| {
                crate::tools::err_detail!(
                    ResourceExhausted,
                    format!("启动后台过程视频渲染线程失败：{error}")
                )
            })?;
        return Ok(json!({
            "path": path,
            "job_id": job_id,
            "job_status": "running",
            "async": true,
            "frames_planned": planned_frames,
            "atoms": total,
            "step": step,
            "fps": fps,
            "width": out_w,
            "height": out_h,
            "note": "过程视频已在后台渲染；请调用 get_job 查询进度与最终结果，或调用 cancel_job 取消",
        }));
    }

    let fail_job = |ctx: &mut ToolContext<'_>, error: &YanshiError| {
        if let Ok(document) = ctx.workspace.document_mut(&doc_id) {
            let _ = document.jobs_mut().fail(&job_id, error, ctx.now);
        }
    };

    let mut on_progress = |done: usize, planned: usize| {
        if let Ok(document) = ctx.workspace.document_mut(&doc_id) {
            let _ = document.jobs_mut().set_progress(
                &job_id,
                json!({
                    "phase": "render",
                    "frames_done": done,
                    "frames_total": planned,
                    "percent": (((done as f64 / planned.max(1) as f64) * 100.0).min(100.0) * 10.0).round() / 10.0,
                }),
                ctx.now,
            );
        }
    };
    let result = match encode_timelapse_to_disk(
        atoms,
        store,
        settings,
        &doc_id,
        &job_id,
        &capture,
        total,
        step,
        fps,
        crf,
        out_w,
        out_h,
        source_w,
        source_h,
        &extras,
        &tmp_path,
        &path,
        started,
        None,
        &mut on_progress,
    ) {
        Ok(result) => result,
        Err(error) => {
            if !extras.resume_auto {
                let _ = std::fs::remove_file(&tmp_path);
            }
            fail_job(ctx, &error);
            return Err(error);
        }
    };
    delete_on_failure.disarm();
    if let Ok(document) = ctx.workspace.document_mut(&doc_id) {
        let _ = document
            .jobs_mut()
            .complete_with_result(&job_id, result.clone(), ctx.now);
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
fn encode_timelapse_to_disk(
    atoms: Vec<Atom>,
    store: std::sync::Arc<dyn yanshi_core::BlobStore>,
    settings: DocumentSettings,
    doc_id: &str,
    job_id: &str,
    capture: &BTreeSet<usize>,
    total: usize,
    step: usize,
    fps: u32,
    crf: u32,
    out_w: u32,
    out_h: u32,
    source_w: u32,
    source_h: u32,
    extras: &TimelapseExtras,
    tmp_path: &std::path::Path,
    path: &std::path::Path,
    started: std::time::Instant,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_progress: &mut dyn FnMut(usize, usize),
) -> Result<Value> {
    let resuming_concat = extras.resume_auto && extras.resume_from_frame > 0 && tmp_path.is_file();
    let encode_target = if resuming_concat {
        path.with_extension("part.resume.mp4")
    } else {
        tmp_path.to_path_buf()
    };
    // 双缓冲异步编码流水线：帧渲染与 ffmpeg 编码并发执行，降低 2K/4K 导出阻塞耗时
    let mut sink = FfmpegSink::spawn(&ffmpeg_args(out_w, out_h, fps, crf, &encode_target))?;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(4);
    let encoder_handle = std::thread::spawn(move || -> Result<()> {
        while let Ok(frame_rgb) = rx.recv() {
            sink.write_frame(&frame_rgb)?;
        }
        sink.finish()
    });
    let mut write_frame = |rgb: &[u8]| -> Result<()> {
        tx.send(rgb.to_vec()).map_err(|_| {
            crate::tools::err_detail!(PreconditionFailed, "ffmpeg 异步编码通道提前关闭")
        })
    };
    let replay_res = replay_frames_owned(
        atoms,
        store,
        settings,
        &format!("{doc_id}·timelapse"),
        capture,
        out_w,
        out_h,
        extras,
        cancel,
        on_progress,
        &mut write_frame,
    );
    drop(tx);
    let encode_res = encoder_handle.join().map_err(|_| {
        crate::tools::err_detail!(PreconditionFailed, "ffmpeg 异步编码线程异常退出")
    })?;
    let outcome = replay_res?;
    encode_res?;
    if outcome.frames == 0 && !resuming_concat {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "文档 {doc_id} 重放后一帧都没抓到（{} 个 atom）⇒ 没有可导出的过程",
                total
            )
        ));
    }
    if resuming_concat {
        if outcome.frames == 0 {
            let _ = std::fs::remove_file(&encode_target);
            remux_to_faststart(tmp_path, path)?;
        } else {
            concat_mp4_parts(tmp_path, &encode_target, path)?;
        }
    } else {
        remux_to_faststart(&encode_target, path)?;
    }
    // PERF-03: Clean up temporary 200-frame checkpoints on successful completion
    if let Some(ref ckpt_dir) = extras.checkpoint_dir {
        let _ = std::fs::remove_dir_all(ckpt_dir);
    }
    if let Some(ref pf) = extras.progress_file {
        crate::tools::tools_batch::write_progress_json_atomic(
            pf,
            &json!({
                "phase": "completed",
                "done_frames": outcome.frames + if resuming_concat { extras.resume_from_frame } else { 0 },
                "total_frames": outcome.frames + if resuming_concat { extras.resume_from_frame } else { 0 },
                "percent": 100.0,
                "elapsed_sec": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
                "eta_sec": 0.0,
                "rss_mb": crate::tools::tools_batch::current_process_rss_mb(),
            }),
        );
    }
    let bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    Ok(json!({
        "path": path,
        "job_id": job_id,
        "job_status": "committed",
        "frames": outcome.frames,
        "hold_frames": extras.hold_frames,
        "show_cursor": extras.show_cursor,
        "resume_from_frame": extras.resume_from_frame,
        "atoms": total,
        "step": step,
        "fps": fps,
        "duration_sec": (outcome.frames as f64 / fps as f64 * 100.0).round() / 100.0,
        "width": out_w,
        "height": out_h,
        "source_width": source_w,
        "source_height": source_h,
        "bytes": bytes,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "apply_ms": outcome.apply_ms,
        "render_ms": outcome.render_ms,
        "shrink_ms": outcome.shrink_ms,
        "scale_ms": Value::Null,
        "write_ms": Value::Null,
        "warnings": outcome.warnings,
        "cursor_style": extras.cursor_style,
        "resumed_auto": resuming_concat,
        "cursor_jump_stats": {
            "total_moves": outcome.cursor_total_moves,
            "large_jumps_gt_35pct": outcome.cursor_large_jumps,
            "jump_ratio": if outcome.cursor_total_moves > 0 {
                ((outcome.cursor_large_jumps as f64 / outcome.cursor_total_moves as f64) * 1000.0).round() / 1000.0
            } else {
                0.0
            },
            "max_jump_pct": (outcome.cursor_max_jump_pct * 1000.0).round() / 1000.0,
        },
        "missing_body": outcome.missing_body,
        "missing_derived": outcome.missing_derived,
    }))
}

#[cfg(test)]
mod pacing_tests {
    use super::*;

    #[test]
    fn target_duration_pacing_preserves_all_strokes_and_pauses_at_dips() {
        let mut atoms = Vec::new();
        for i in 0..10 {
            let atom = Atom::new(
                AtomKind::ImportImage,
                "a",
                "s",
                json!({
                    "source": {
                        "points": [
                            { "x": 10.0, "y": 10.0 + i as f64 * 12.0 },
                            { "x": 40.0 + i as f64 * 25.0, "y": 10.0 + i as f64 * 12.0 }
                        ]
                    }
                }),
            );
            atoms.push(atom);
            if i == 4 {
                atoms.push(Atom::new(AtomKind::DipInk, "a", "s", json!({})));
            }
        }
        let (subs, pauses) = plan_target_duration_pacing(&atoms, 6.0, 24, 24, 24);
        assert_eq!(subs.len(), atoms.len());
        assert_eq!(pauses.len(), atoms.len());
        for (i, a) in atoms.iter().enumerate() {
            if a.kind == AtomKind::ImportImage {
                assert!(subs[i] >= 1, "stroke {i} must have >= 1 frame");
            }
        }
        assert!(
            pauses[5] >= 4,
            "dip_ink should receive breathing pause, got {}",
            pauses[5]
        );
        let total_assigned: usize = subs.iter().sum::<usize>() + pauses.iter().sum::<usize>() + 24;
        assert!(
            (total_assigned as isize - 144).abs() <= 16,
            "total frames should track target_duration_sec*fps (~144), got {total_assigned}"
        );
    }

    #[test]
    fn director_mode_caps_budget_when_atoms_exceed_target_frames() {
        let mut atoms = Vec::new();
        for i in 0..300 {
            atoms.push(Atom::new(
                AtomKind::ImportImage,
                "a",
                "s",
                json!({
                    "source": {
                        "points": [
                            { "x": 10.0, "y": (i % 100) as f64 * 4.0 },
                            { "x": 180.0, "y": (i % 100) as f64 * 4.0 }
                        ]
                    }
                }),
            ));
        }
        let mut extras = TimelapseExtras {
            hold_frames: 18,
            show_cursor: true,
            live_wet_bloom: true,
            drying_tail_sec: 1.2,
            human_rhythm: true,
            fps: 24,
            substroke_progression: true,
            cursor_travel_frames: 2,
            ..Default::default()
        };
        let (_step, _max_f, exact) =
            configure_director_mode_schedule(&atoms, 5.0, 24, 600, &mut extras);
        assert!(
            !extras.substroke_progression,
            "substroke_progression must be disabled when atoms exceed body_budget"
        );
        assert_eq!(extras.cursor_travel_frames, 0);
        assert!(!extras.human_rhythm);
        let cap = exact.expect("exact capture set expected when total > body_budget");
        let tail_frames = ((extras.drying_tail_sec * 24.0).round() as usize) + 1;
        let planned_total = cap.len() + tail_frames + extras.hold_frames;
        assert!(
            (114..=120).contains(&planned_total),
            "director mode must track 5s*24fps=120 without overshoot, got {planned_total}"
        );
    }

    #[test]
    fn director_mode_accounts_for_cursor_travel_and_drying_tail_within_budget() {
        let mut atoms = Vec::new();
        for i in 0..40 {
            atoms.push(Atom::new(
                AtomKind::ImportImage,
                "a",
                "s",
                json!({
                    "source": {
                        "points": [
                            { "x": 20.0, "y": 20.0 + i as f64 * 6.0 },
                            { "x": 160.0, "y": 20.0 + i as f64 * 6.0 }
                        ]
                    }
                }),
            ));
            if i == 15 || i == 30 {
                atoms.push(Atom::new(AtomKind::DipInk, "a", "s", json!({})));
            }
        }
        let mut extras = TimelapseExtras {
            hold_frames: 18,
            show_cursor: true,
            live_wet_bloom: true,
            drying_tail_sec: 1.2,
            human_rhythm: true,
            fps: 24,
            substroke_progression: true,
            cursor_travel_frames: 2,
            ..Default::default()
        };
        let (_step, _max_f, exact) =
            configure_director_mode_schedule(&atoms, 6.0, 24, 600, &mut extras);
        assert!(exact.is_none());
        assert!(!extras.human_rhythm);
        let stroke_frames: usize = extras.per_atom_substroke_frames.iter().sum();
        let pause_frames: usize = extras.per_atom_pause_frames.iter().sum();
        let non_stroke_frames = atoms
            .iter()
            .filter(|a| extract_stroke_polyline_from_atom(a).is_none())
            .count();
        let travel_frames = 39 * extras.cursor_travel_frames;
        let tail_frames = ((extras.drying_tail_sec * 24.0).round() as usize) + 1;
        let total_planned = stroke_frames
            + non_stroke_frames
            + pause_frames
            + travel_frames
            + tail_frames
            + extras.hold_frames;
        assert!(
            (total_planned as isize - 144).abs() <= 6,
            "total planned frames with cursor travel + drying tail must track 144, got {total_planned}"
        );
    }

    #[test]
    fn substroke_arc_cache_matches_reference_bit_for_bit() {
        let w = 256u32;
        let h = 256u32;
        let pre = vec![240u8; (w * h * 3) as usize];
        let mut post = pre.clone();
        // 构造一条多段曲线，包含水平、斜线与回折（容易触发段间等距平局）
        let pts: Vec<(f64, f64)> = (0..40)
            .map(|i| {
                let t = i as f64 / 39.0;
                let x = 20.0 + t * 210.0;
                let y = 128.0 + (t * std::f64::consts::PI * 3.0).sin() * 60.0;
                (x, y)
            })
            .collect();
        let total_len = polyline_arc_length(&pts);
        for y in 40..220usize {
            for x in 15..240usize {
                if (x + y * 3) % 2 == 0 {
                    let i3 = (y * w as usize + x) * 3;
                    post[i3] = ((x * 7) & 0xff) as u8;
                    post[i3 + 1] = ((y * 5) & 0xff) as u8;
                    post[i3 + 2] = (((x ^ y) * 3) & 0xff) as u8;
                }
            }
        }
        let dirty = Some(Bbox::new(15.0, 40.0, 225.0, 180.0));
        let cache = SubstrokeArcCache::build(&pre, &post, w, h, dirty, w, h, &pts, total_len);

        // 1) full_copy_pre = true 多帧对比
        for fi in 0..=12 {
            let rev = total_len * (fi as f64 / 12.0);
            let mut out_ref = vec![0u8; pre.len()];
            let mut out_fast = vec![0u8; pre.len()];
            blend_substroke_prefix_rgb24(
                &pre,
                &post,
                w,
                h,
                dirty,
                w,
                h,
                &pts,
                rev,
                total_len,
                true,
                &mut out_ref,
            );
            cache.apply_prefix(&pre, &post, rev, true, &mut out_fast);
            assert_eq!(out_ref, out_fast, "mismatch on full_copy_pre=true fi={fi}");
        }

        // 2) full_copy_pre = false（模拟真实增量缓冲与光标恢复后的回写）
        let mut out_ref = pre.clone();
        let mut out_fast = pre.clone();
        for fi in [1usize, 3, 6, 9, 4, 11] {
            let rev = total_len * (fi as f64 / 12.0);
            blend_substroke_prefix_rgb24(
                &pre,
                &post,
                w,
                h,
                dirty,
                w,
                h,
                &pts,
                rev,
                total_len,
                false,
                &mut out_ref,
            );
            cache.apply_prefix(&pre, &post, rev, false, &mut out_fast);
            assert_eq!(out_ref, out_fast, "mismatch on full_copy_pre=false fi={fi}");
        }
    }

    #[test]
    fn flatten_to_rgb24_into_matches_exact_alpha_compositing() {
        let mut rgba = Vec::with_capacity(256 * 4);
        for a in 0..=255u8 {
            rgba.extend_from_slice(&[a.wrapping_mul(3), a.wrapping_mul(5), a.wrapping_mul(7), a]);
        }
        let mut out = Vec::new();
        flatten_to_rgb24_into(&rgba, &mut out);
        assert_eq!(out.len(), 256 * 3);
        for a in 0..=255usize {
            let r = (a as u8).wrapping_mul(3) as u32;
            let g = (a as u8).wrapping_mul(5) as u32;
            let b = (a as u8).wrapping_mul(7) as u32;
            let au = a as u32;
            let exp_r = ((r * au + 255 * (255 - au) + 127) / 255) as u8;
            let exp_g = ((g * au + 255 * (255 - au) + 127) / 255) as u8;
            let exp_b = ((b * au + 255 * (255 - au) + 127) / 255) as u8;
            assert_eq!(&out[a * 3..a * 3 + 3], &[exp_r, exp_g, exp_b], "alpha={a}");
        }
    }
}
