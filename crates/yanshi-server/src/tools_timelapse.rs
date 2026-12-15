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
}

#[derive(Debug, Clone, Default)]
struct TimelapseExtras {
    hold_frames: usize,
    resume_from_frame: usize,
    show_cursor: bool,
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
        let from_pct = item
            .get("from_pct")
            .and_then(Value::as_f64)
            .ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("timeline_segments[{idx}].from_pct 必须是 0..1 数值")
                )
            })?
            .clamp(0.0, 1.0);
        let to_pct = item
            .get("to_pct")
            .and_then(Value::as_f64)
            .ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("timeline_segments[{idx}].to_pct 必须是 0..1 数值")
                )
            })?
            .clamp(0.0, 1.0);
        let weight = item.get("weight").and_then(Value::as_f64).ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                format!("timeline_segments[{idx}].weight 必须是正数")
            )
        })?;
        if to_pct <= from_pct || weight <= 0.0 || !weight.is_finite() {
            crate::tools::bail_invalid!(
                "timeline_segments[{idx}] 非法：要求 to_pct > from_pct 且 weight > 0"
            );
        }
        out.push(TimelineSegment {
            from_pct,
            to_pct,
            weight,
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
            },
            TimelineSegment {
                from_pct: 0.15,
                to_pct: 0.60,
                weight: 0.40,
            },
            TimelineSegment {
                from_pct: 0.60,
                to_pct: 1.0,
                weight: 0.30,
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

fn flatten_to_rgb24_into(rgba: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let needed = rgba.len() / 4 * 3;
    if out.capacity() < needed {
        out.reserve(needed - out.len());
    }
    for pixel in rgba.chunks_exact(4) {
        let alpha = pixel[3] as u32;
        if alpha == 255 {
            out.extend_from_slice(&pixel[..3]);
        } else if alpha == 0 {
            out.extend_from_slice(&[255, 255, 255]);
        } else {
            for channel in &pixel[..3] {
                let value = (*channel as u32 * alpha + 255 * (255 - alpha) + 127) / 255;
                out.push(value as u8);
            }
        }
    }
}

#[cfg(test)]
fn flatten_to_rgb24(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flatten_to_rgb24_into(rgba, &mut out);
    out
}

/// Feat-5: 在 RGB24 帧上绘制轻量笔尖指示环与微运笔残影。
fn draw_cursor_overlay(
    rgb: &mut [u8],
    width: u32,
    height: u32,
    cursor: (f64, f64),
    prev_cursor: Option<(f64, f64)>,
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

    if let Some((px0, py0)) = prev_cursor {
        let dx = cursor.0 - px0;
        let dy = cursor.1 - py0;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist >= 3.0 && dist <= (width as f64 * 0.35) {
            let steps = (dist as i32).clamp(4, 120);
            for s in 1..steps {
                let t = s as f64 / steps as f64;
                let tx = (px0 + dx * t).round() as i32;
                let ty = (py0 + dy * t).round() as i32;
                let a = (0.35 * t) as f32;
                blend_px(rgb, tx, ty, 255, 255, 255, a);
                blend_px(rgb, tx + 1, ty, 40, 40, 40, a * 0.5);
            }
        }
    }

    let radius = (width as f64 / 220.0).clamp(5.0, 11.0) as f32;
    let cx = cursor.0.round() as i32;
    let cy = cursor.1.round() as i32;
    let r_ceil = (radius + 2.0).ceil() as i32;
    for dy in -r_ceil..=r_ceil {
        for dx in -r_ceil..=r_ceil {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if (d - radius).abs() <= 1.2 {
                let w_a = (1.0 - (d - radius).abs() / 1.2) * 0.85;
                blend_px(rgb, cx + dx, cy + dy, 255, 255, 255, w_a);
            } else if (d - (radius - 1.5)).abs() <= 1.0 {
                let k_a = (1.0 - (d - (radius - 1.5)).abs()) * 0.75;
                blend_px(rgb, cx + dx, cy + dy, 24, 24, 24, k_a);
            } else if d <= 1.6 {
                blend_px(rgb, cx + dx, cy + dy, 255, 255, 255, 0.75);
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
        "+faststart".into(),
        output.display().to_string(),
    ]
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
    let mut prev_cursor: Option<(f64, f64)> = None;
    let mut rgb_buf: Vec<u8> = Vec::new();
    let mut capture_index: usize = 0;
    let mut segment: Vec<Atom> = Vec::new();
    let mut segment_kinds: Vec<&'static str> = Vec::new();
    let mut segment_start = 0usize;
    let mut apply_ns: u128 = 0;
    let mut render_ns: u128 = 0;
    for (index, atom) in atoms.into_iter().enumerate() {
        if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(crate::tools::err_detail!(Conflict, "过程视频导出已取消"));
        }
        let committed = index + 1;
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
        pending = None;
        pending_full = false;
        let current_capture_idx = capture_index;
        capture_index += 1;
        if current_capture_idx < extras.resume_from_frame {
            continue;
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
        flatten_to_rgb24_into(scaled, &mut rgb_buf);
        let clean_last_rgb = if is_last && extras.hold_frames > 0 && extras.show_cursor {
            Some(rgb_buf.clone())
        } else {
            None
        };
        if extras.show_cursor {
            if let Some((cx, cy)) = last_dirty_center {
                let sx = cx * (out_w as f64 / doc_w.max(1) as f64);
                let sy = cy * (out_h as f64 / doc_h.max(1) as f64);
                draw_cursor_overlay(&mut rgb_buf, out_w, out_h, (sx, sy), prev_cursor);
                prev_cursor = Some((sx, sy));
            }
        }
        sink(&rgb_buf)?;
        outcome.frames += 1;
        on_progress(
            outcome.frames,
            capture_counts
                .len()
                .saturating_sub(extras.resume_from_frame),
        );
        // B-03: 每 60 帧按块释放 scratch 瞬态缓存，防止 4K 重放内存峰值持续增长
        if outcome.frames % 60 == 0 {
            scratch.clear_transient_caches();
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
    let path = guarded_output_path(ctx, &require_str(args, "path")?)?;
    let mut delete_on_failure = DeleteTargetOnFailure::new(Some(path.clone()));
    let doc_id = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());

    let fps = optional_count(args, "fps")?
        .map(|value| value as u32)
        .unwrap_or(DEFAULT_FPS)
        .clamp(1, 60);
    let frame_every = optional_count(args, "frame_every")?;
    let duration_sec = args.get("duration_sec").and_then(Value::as_f64);
    let width_cap = optional_count(args, "width")?
        .map(|value| value as u32)
        .unwrap_or(DEFAULT_WIDTH)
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
        .unwrap_or(0.0)
        .clamp(0.0, 30.0);
    let hold_frames = if hold_end_sec > 0.0 {
        (hold_end_sec * fps as f64).round() as usize
    } else {
        0
    };
    let resume_from_frame = optional_count(args, "resume_from_frame")?.unwrap_or(0) as usize;
    let show_cursor = args
        .get("show_cursor")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let extras = TimelapseExtras {
        hold_frames,
        resume_from_frame,
        show_cursor,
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
    let step = compute_step(total, frame_every, duration_sec, fps, max_frames);
    let capture: BTreeSet<usize> = plan_capture_counts_advanced(
        total,
        step,
        max_frames,
        timeline_segments.as_deref(),
        easing.as_deref(),
    )
    .into_iter()
    .collect();
    let (out_w, out_h) = output_size(source_w, source_h, width_cap);

    let tmp_path = path.with_extension("part.mp4");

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
                        let _ = std::fs::remove_file(&tmp_path);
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
            let _ = std::fs::remove_file(&tmp_path);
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
    let mut sink = FfmpegSink::spawn(&ffmpeg_args(out_w, out_h, fps, crf, tmp_path))?;
    let mut write_frame = |rgb: &[u8]| sink.write_frame(rgb);
    let outcome = replay_frames_owned(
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
    )?;
    sink.finish()?;
    if outcome.frames == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "文档 {doc_id} 重放后一帧都没抓到（{} 个 atom）⇒ 没有可导出的过程",
                total
            )
        ));
    }
    std::fs::rename(tmp_path, path).map_err(|error| {
        crate::tools::err_detail!(
            PreconditionFailed,
            format!("视频已编码但改名到 {} 失败：{error}", path.display())
        )
    })?;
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
        "missing_body": outcome.missing_body,
        "missing_derived": outcome.missing_derived,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_atom(layer: &str, object: &str, x: f64, y: f64, w: f64, h: f64, green: u8) -> Atom {
        Atom::new(
            AtomKind::DrawShape,
            "human:1".to_owned(),
            "session:test".to_owned(),
            json!({
                "layer_id": layer,
                "object_id": object,
                "data": {
                    "geometry": {"kind": "rect", "bbox": {"x": x, "y": y, "w": w, "h": h}},
                    "color": {"r": 200, "g": green, "b": 40, "a": 255},
                },
            }),
        )
    }

    #[test]
    fn step_comes_from_frame_every_then_duration_then_default() {
        assert_eq!(compute_step(1000, Some(10), None, 30, 1800), 10);
        assert_eq!(compute_step(1000, Some(10), Some(5.0), 30, 1800), 10);
        assert_eq!(compute_step(1000, None, Some(5.0), 30, 1800), 7);
        assert_eq!(compute_step(1000, None, None, 30, 1800), 10);
        assert_eq!(compute_step(50, Some(0), None, 30, 1800), 1);
    }

    #[test]
    fn max_frames_enlarges_the_step_instead_of_truncating() {
        let step = compute_step(1_000_000, Some(10), None, 30, 1800);
        assert_eq!(step, 556);
        let plan = plan_capture_counts(1_000_000, step);
        assert!(plan.len() <= 1800, "帧数应被压回上限内：{}", plan.len());
        assert_eq!(plan.last(), Some(&1_000_000), "最后一帧恒为终态");
    }

    #[test]
    fn capture_plan_always_ends_at_the_final_atom() {
        assert_eq!(plan_capture_counts(0, 10), Vec::<usize>::new());
        assert_eq!(plan_capture_counts(1, 10), vec![1]);
        assert_eq!(plan_capture_counts(20, 10), vec![10, 20]);
        assert_eq!(plan_capture_counts(25, 10), vec![10, 20, 25]);
        assert_eq!(plan_capture_counts(105, 10).last(), Some(&105));
    }

    #[test]
    fn output_size_never_upscales_and_stays_even() {
        assert_eq!(output_size(800, 600, 2048), (800, 600));
        assert_eq!(output_size(4096, 2048, 2048), (2048, 1024));
        assert_eq!(output_size(801, 601, 2048), (800, 600));
        let (w, h) = output_size(3840, 2160, 1000);
        assert_eq!(w % 2, 0);
        assert_eq!(h % 2, 0);
        assert!(w <= 1000 && h <= 2160, "只缩不放：{w}×{h}");
        assert_eq!(output_size(0, 100, 2048), (0, 0));
    }

    #[test]
    fn flatten_composites_transparency_onto_white() {
        let rgba = vec![
            10, 20, 30, 0, // 透明
            10, 20, 30, 255, // 不透明
            255, 0, 0, 128, // 半透明
        ];
        let rgb = flatten_to_rgb24(&rgba);
        assert_eq!(rgb.len(), 9);
        assert_eq!(&rgb[0..3], &[255, 255, 255]);
        assert_eq!(&rgb[3..6], &[10, 20, 30]);
        assert_eq!(&rgb[6..9], &[255, 127, 127]);
    }

    #[test]
    fn ffmpeg_args_pin_the_encoder_contract() {
        let args = ffmpeg_args(640, 480, 30, 20, std::path::Path::new("out.part.mp4"));
        let joined = args.join(" ");
        assert!(joined.contains("-f rawvideo -pix_fmt rgb24 -s 640x480 -r 30 -i -"));
        assert!(joined.contains("-c:v libx264 -preset veryfast -crf 20"));
        assert!(joined.contains("-pix_fmt yuv420p"));
        assert!(args.last().map(String::as_str) == Some("out.part.mp4"));
    }

    #[test]
    fn missing_ffmpeg_error_names_the_tool_and_the_install_paths() {
        let error = probe_ffmpeg_program("ffmpeg-that-does-not-exist-yanshi").unwrap_err();
        let detail = error.context.detail.as_deref().unwrap_or("");
        assert!(detail.contains("ffmpeg"), "要明说缺什么：{detail}");
        assert!(
            detail.contains("apt install ffmpeg"),
            "要有 Debian 装法：{detail}"
        );
        assert!(
            detail.contains("brew install ffmpeg"),
            "要有 macOS 装法：{detail}"
        );
        assert!(detail.contains("winget"), "要有 Windows 装法：{detail}");
    }

    #[test]
    fn replay_with_a_fake_sink_produces_planned_frames_without_ffmpeg() {
        let store = std::sync::Arc::new(yanshi_core::MemoryBlobStore::new());
        let mut source = Document::create(
            store.clone(),
            crate::document::NewDocument::new("doc_tl", 64, 48),
            "human:1",
            "session:test",
            DocumentSettings::default(),
        )
        .unwrap();
        source
            .commit(Atom::new(
                AtomKind::CreateLayer,
                "human:1".to_owned(),
                "session:test".to_owned(),
                json!({"layer_id": "L1", "name": "图层1"}),
            ))
            .unwrap();
        for index in 0..9 {
            source
                .commit(rect_atom(
                    "L1",
                    &format!("s{index}"),
                    4.0 + index as f64 * 6.0,
                    8.0,
                    5.0,
                    24.0,
                    (30 + index * 20) as u8,
                ))
                .unwrap();
        }
        let atoms = source.log().atoms().to_vec();
        let capture: BTreeSet<usize> = plan_capture_counts(atoms.len(), 5).into_iter().collect();
        assert_eq!(capture.len(), 3);
        let mut frames: Vec<Vec<u8>> = Vec::new();
        let mut progress: Vec<(usize, usize)> = Vec::new();
        let outcome = replay_frames(
            &atoms,
            store,
            DocumentSettings::default(),
            "doc_tl·timelapse-test",
            &capture,
            64,
            48,
            None,
            &mut |done, planned| progress.push((done, planned)),
            &mut |rgb| {
                frames.push(rgb.to_vec());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(outcome.frames, 3);
        assert!(
            outcome.warnings.is_empty(),
            "重放不应有拒收：{:?}",
            outcome.warnings
        );
        assert_eq!(progress, vec![(1, 3), (2, 3), (3, 3)]);
        for frame in &frames {
            assert_eq!(frame.len(), 64 * 48 * 3, "rgb24 帧大小 = 宽×高×3");
        }
        assert_ne!(frames[0], frames[2], "过程帧应当互不相同");
        let last = frames.last().unwrap();
        let has_last_color = last
            .chunks_exact(3)
            .any(|pixel| pixel[0] > 180 && pixel[1] > 170 && pixel[2] < 80);
        assert!(has_last_color, "最后一帧应包含最后一个形状的颜色");
        let (full_w, full_h, full_rgba) = source
            .render_region_raw(Bbox::new(0.0, 0.0, 64.0, 48.0))
            .unwrap();
        assert_eq!((full_w, full_h), (64, 48));
        assert_eq!(
            &flatten_to_rgb24(&full_rgba),
            last,
            "脏区增量帧必须与整幅渲染逐像素一致"
        );
    }

    /// **E2：段提交的终态必须与逐原子提交逐字段一致**（`replay_frames` 的
    #[test]
    fn commit_segment_as_matches_commit_as_and_counts_folds_by_segment() {
        let store = std::sync::Arc::new(yanshi_core::MemoryBlobStore::new());
        let mut source = Document::create(
            store.clone(),
            crate::document::NewDocument::new("doc_tl_seg", 64, 48),
            "human:1",
            "session:test",
            DocumentSettings::default(),
        )
        .unwrap();
        source
            .commit(Atom::new(
                AtomKind::CreateLayer,
                "human:1".to_owned(),
                "session:test".to_owned(),
                json!({"layer_id": "L1", "name": "图层1"}),
            ))
            .unwrap();
        for index in 0..9 {
            source
                .commit(rect_atom(
                    "L1",
                    &format!("s{index}"),
                    4.0 + index as f64 * 6.0,
                    8.0,
                    5.0,
                    24.0,
                    (30 + index * 20) as u8,
                ))
                .unwrap();
        }
        let atoms = source.log().atoms().to_vec();
        let source_state = source.state().clone();

        let mut scratch = Document::open(
            store,
            "doc_tl_seg·scratch",
            Vec::new(),
            DocumentSettings::default(),
        )
        .unwrap();
        let mut phases = crate::timings::CommitPhases::default();
        let mut submitted = 0usize;
        for chunk in atoms.chunks(5) {
            let result = scratch
                .commit_segment_as(chunk.to_vec(), true, &mut phases)
                .unwrap();
            assert!(
                result.warnings.is_empty(),
                "段提交不应有折叠警告：{:?}",
                result.warnings
            );
            assert_eq!(
                result.atoms.len(),
                chunk.len(),
                "结果必须与段内原子一一对应"
            );
            assert!(
                result.atoms.iter().all(|outcome| outcome.error.is_none()),
                "段内原子不应被拒"
            );
            submitted += result.atoms.len();
        }
        assert_eq!(submitted, atoms.len());
        assert_eq!(
            scratch.state(),
            &source_state,
            "段提交终态必须与逐原子提交逐字段一致"
        );
        let (inc, _reb, full, replayed) = scratch.fold_counters();
        assert_eq!(
            full, 1,
            "`open()` 的 `rebuild()` 做一次空全量折叠 ⇒ 全量恰好 1 次（实测 {full}）"
        );
        assert_eq!(inc, 3, "3 段 ⇒ 增量步数应为 3（每段一次，实测 {inc}）");
        assert_eq!(
            replayed,
            atoms.len(),
            "重放原子数必须 ≈ N（实测 {replayed}，N={}）",
            atoms.len()
        );
    }

    /// **E2：含 revert 的段走逐原子回退，终态仍须一致**。
    #[test]
    fn commit_segment_with_revert_falls_back_and_still_matches() {
        let store = std::sync::Arc::new(yanshi_core::MemoryBlobStore::new());
        let mut source = Document::create(
            store.clone(),
            crate::document::NewDocument::new("doc_tl_rev", 64, 48),
            "human:1",
            "session:test",
            DocumentSettings::default(),
        )
        .unwrap();
        source
            .commit(Atom::new(
                AtomKind::CreateLayer,
                "human:1".to_owned(),
                "session:test".to_owned(),
                json!({"layer_id": "L1", "name": "图层1"}),
            ))
            .unwrap();
        let first = rect_atom("L1", "s0", 4.0, 8.0, 5.0, 24.0, 30);
        let target = first.id.clone();
        source.commit(first).unwrap();
        for index in 1..5 {
            source
                .commit(rect_atom(
                    "L1",
                    &format!("s{index}"),
                    4.0 + index as f64 * 6.0,
                    8.0,
                    5.0,
                    24.0,
                    (30 + index * 20) as u8,
                ))
                .unwrap();
        }
        source
            .commit_as(
                Atom::new(
                    AtomKind::Revert,
                    "human:1".to_owned(),
                    "session:test".to_owned(),
                    json!({"target": target}),
                ),
                "human:1",
                true,
                None,
            )
            .unwrap();
        for index in 5..9 {
            source
                .commit(rect_atom(
                    "L1",
                    &format!("s{index}"),
                    4.0 + index as f64 * 6.0,
                    8.0,
                    5.0,
                    24.0,
                    (30 + index * 20) as u8,
                ))
                .unwrap();
        }
        let atoms = source.log().atoms().to_vec();
        let source_state = source.state().clone();

        let mut scratch = Document::open(
            store,
            "doc_tl_rev·scratch",
            Vec::new(),
            DocumentSettings::default(),
        )
        .unwrap();
        let mut phases = crate::timings::CommitPhases::default();
        let result = scratch
            .commit_segment_as(atoms.clone(), true, &mut phases)
            .unwrap();
        assert_eq!(result.atoms.len(), atoms.len());
        assert_eq!(
            scratch.state(),
            &source_state,
            "含 revert 的段回退逐原子后，终态必须与逐原子提交一致"
        );
    }

    #[test]
    fn blob_refs_are_classified_by_json_path_like_check_package() {
        let body = "a".repeat(64);
        let tile = "b".repeat(64);
        let other = "c".repeat(64);
        let both = "d".repeat(64);
        let atoms = vec![
            Atom::new(
                AtomKind::ImportImage,
                "human:1".to_owned(),
                "session:test".to_owned(),
                json!({
                    "layer_id": "L1", "object_id": "o1",
                    "bitmap": {"blob_hash": format!("sha256:{body}"), "mime_type": "image/x-yanshi-raw"},
                    "tiles": format!("sha256:{tile}"),
                    "refs": {"blobs": [format!("sha256:{both}")]}
                }),
            ),
            Atom::new(
                AtomKind::ImportImage,
                "human:1".to_owned(),
                "session:test".to_owned(),
                json!({
                    "layer_id": "L1", "object_id": "o2",
                    "tiles": format!("sha256:{both}"),
                    "note": format!("sha256:{other}")
                }),
            ),
        ];
        let classes = classify_blob_refs(&atoms);
        assert_eq!(
            classes.get(&body),
            Some(&BlobSource::Body),
            "bitmap 路径 ⇒ 本体"
        );
        assert_eq!(
            classes.get(&tile),
            Some(&BlobSource::Tile),
            "tiles 路径 ⇒ 派生"
        );
        assert_eq!(
            classes.get(&other),
            Some(&BlobSource::Other),
            "无落点 ⇒ 其它"
        );
        assert_eq!(
            classes.get(&both),
            Some(&BlobSource::Body),
            "同一哈希既在 refs 又在 tiles ⇒ 本体胜出"
        );
    }

    #[test]
    fn warning_hashes_are_extracted_with_or_without_prefix() {
        let hash = "e".repeat(64);
        let warning =
            format!("位图补丁缺少 blob ⇒ 这一块**没有画**（对象 o1，blob sha256:{hash}）：找不到");
        assert_eq!(extract_hex64(&warning), vec![hash.clone()]);
        assert_eq!(extract_hex64(&hash), vec![hash]);
        assert_eq!(
            extract_hex64("对象 01M5R960Z6599AZW81JSHEY000 没有哈希"),
            Vec::<String>::new(),
            "ULID 不是 64 位十六进制 ⇒ 不能误认成 blob"
        );
    }

    #[test]
    fn replay_outcome_carries_apply_render_shrink_ms() {
        let store = std::sync::Arc::new(yanshi_core::MemoryBlobStore::new());
        let mut source = Document::create(
            store.clone(),
            crate::document::NewDocument::new("doc_tl_seg", 1024, 768),
            "human:1",
            "session:test",
            DocumentSettings::default(),
        )
        .unwrap();
        source
            .commit(Atom::new(
                AtomKind::CreateLayer,
                "human:1".to_owned(),
                "session:test".to_owned(),
                json!({"layer_id": "L1", "name": "图层1"}),
            ))
            .unwrap();
        for index in 0..400 {
            source
                .commit(rect_atom(
                    "L1",
                    &format!("s{index}"),
                    f64::from(index % 40) * 25.0 + 4.0,
                    f64::from(index / 40) * 70.0 + 8.0,
                    5.0,
                    24.0,
                    (30 + index % 200) as u8,
                ))
                .unwrap();
        }
        let atoms = source.log().atoms().to_vec();
        let capture: BTreeSet<usize> = plan_capture_counts(atoms.len(), 10).into_iter().collect();
        assert_eq!(capture.len(), 41);
        let mut frames: Vec<Vec<u8>> = Vec::new();
        let wall = std::time::Instant::now();
        let outcome = replay_frames(
            &atoms,
            store,
            DocumentSettings::default(),
            "doc_tl_seg·timelapse-test",
            &capture,
            1024,
            768,
            None,
            &mut |_, _| {},
            &mut |rgb| {
                frames.push(rgb.to_vec());
                Ok(())
            },
        )
        .unwrap();
        let wall_ms = wall.elapsed().as_millis() as u64;
        assert_eq!(outcome.frames, 41);
        assert!(
            outcome.apply_ms + outcome.render_ms > 0,
            "400 原子 + 41 帧的重放必须量到时间（apply {} ms + render {} ms）：\
             否则这条断言测不出计时",
            outcome.apply_ms,
            outcome.render_ms
        );
        assert!(
            outcome.apply_ms <= wall_ms,
            "apply 段不能超过整趟墙钟（单位错成纳秒就会爆：apply {} ms vs 墙钟 {wall_ms} ms）",
            outcome.apply_ms
        );
        assert!(
            outcome.render_ms <= wall_ms,
            "render 段不能超过整趟墙钟（单位错成纳秒就会爆：render {} ms vs 墙钟 {wall_ms} ms）",
            outcome.render_ms
        );
        assert_eq!(
            outcome.shrink_ms, 0,
            "MCP 重放全分辨率应用原子、没有原子级 shrink ⇒ shrink_ms 恒为 0\
             （帧 resample 对应二进制的 scale 段，不在这三段内）"
        );
    }

    #[test]
    fn front_loaded_and_segments_allocate_more_frames_to_early_atoms() {
        let total = 1000;
        let linear = plan_capture_counts_advanced(total, 10, 100, None, Some("linear"));
        let front = plan_capture_counts_advanced(total, 10, 100, None, Some("front_loaded"));
        let early_linear = linear.iter().filter(|&&n| n <= 150).count();
        let early_front = front.iter().filter(|&&n| n <= 150).count();
        assert!(
            early_front > early_linear,
            "front_loaded should allocate more frames to first 15%: front={early_front}, linear={early_linear}"
        );
        assert_eq!(front.last().copied(), Some(total));
    }

    #[test]
    fn hold_end_resume_and_cursor_overlay_work_without_ffmpeg() {
        let store: std::sync::Arc<dyn yanshi_core::BlobStore> =
            std::sync::Arc::new(yanshi_core::blob::MemoryBlobStore::new());
        let mut atoms = vec![
            Atom::new(
                AtomKind::CreateDocument,
                "a",
                "s",
                json!({"width": 64, "height": 64, "background": {"r": 255, "g": 255, "b": 255, "a": 255}}),
            ),
            Atom::new(
                AtomKind::CreateLayer,
                "a",
                "s",
                json!({"layer_id": "L1", "name": "paint"}),
            ),
        ];
        for i in 0..6 {
            atoms.push(rect_atom(
                "L1",
                &format!("r{i}"),
                (i * 8) as f64,
                16.0,
                12.0,
                12.0,
                40,
            ));
        }
        let capture: BTreeSet<usize> = [4, 6, 8].into_iter().collect();
        let extras = TimelapseExtras {
            hold_frames: 2,
            resume_from_frame: 1,
            show_cursor: true,
        };
        let mut captured = Vec::new();
        let outcome = replay_frames_owned(
            atoms,
            store,
            DocumentSettings::default(),
            "doc_tl_ext·scratch",
            &capture,
            64,
            64,
            &extras,
            None,
            &mut |_, _| {},
            &mut |rgb| {
                captured.push(rgb.to_vec());
                Ok(())
            },
        )
        .expect("replay with extras");
        // 3 planned frames - 1 skipped by resume_from_frame + 2 hold_frames = 4 emitted frames
        assert_eq!(outcome.frames, 4);
        assert_eq!(captured.len(), 4);
        // The two hold frames must be clean (identical to each other) and differ from the cursor-overlaid active frame
        assert_eq!(captured[2], captured[3]);
        assert_ne!(captured[1], captured[2]);
    }
}
