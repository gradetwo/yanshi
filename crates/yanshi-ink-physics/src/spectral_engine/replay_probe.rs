//! 逐帧回放失墨、脏区缓存漂移与 64×64 瓦片接缝自动化探针（借鉴 Hanmo `ReplayProbe`）。
//!
//! 工作原理：
//! - 书写回放期间，在每一帧同时采集「局部脏区增量合成画布 (`shown`)」与「全画布从头渲染真值 (`truth`)」；
//! - 利用水墨物理不变量（书写期间墨迹只应加深或极缓蒸发变亮），若单帧亮度突变超过 `lift_threshold`
//!   且像素数达到 `min_bad_pixels`，即判定为失墨（`shown_loss` / `truth_loss`）；
//! - 若 `|shown - truth| > lift_threshold` 达到阈值，即判定为增量脏矩形/瓦片缓存陈旧漂移（`stale`）；
//! - 同时扫描 64px 瓦片边界两侧的亮度阶跃，捕获跨瓦片边界接缝回归。

use crate::spectral_engine::km8::TILE_SIZE;

/// 探针帧间隔抖动模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ProbeJitterMode {
    /// 恒定 1/120 s 步长。
    Steady,
    /// 确定性伪随机抖动（60% 1/120s, 25% 1/60s, 10% 1/30s, 5% 50..100ms 卡顿）。
    #[default]
    Random,
}

/// 逐帧回放探针配置。
#[derive(Clone, Copy, Debug)]
pub struct ReplayProbeConfig {
    /// 判定失墨或缓存漂移的亮度抬升阈值（0..=255，默认 40）。
    pub lift_threshold: u8,
    /// 触发坏帧告警的最少采样像素数（默认 12）。
    pub min_bad_pixels: usize,
    /// 像素采样步长（1=全像素，2=隔点采样 4x 加速）。
    pub stride: usize,
    /// 帧抖动模式。
    pub jitter_mode: ProbeJitterMode,
    /// 确定性随机种子。
    pub jitter_seed: u64,
}

impl Default for ReplayProbeConfig {
    fn default() -> Self {
        Self {
            lift_threshold: 40,
            min_bad_pixels: 12,
            stride: 2,
            jitter_mode: ProbeJitterMode::Random,
            jitter_seed: 1,
        }
    }
}

/// 单项亮度异常统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProbeChangeStats {
    pub count: usize,
    pub worst: u8,
    pub min_x: usize,
    pub min_y: usize,
    pub max_x: usize,
    pub max_y: usize,
}

/// 单帧探针诊断报告。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplayProbeFrameReport {
    pub frame_index: usize,
    pub shown_loss: ProbeChangeStats,
    pub truth_loss: ProbeChangeStats,
    pub stale_diff: ProbeChangeStats,
    pub max_tile_seam_delta: u8,
    pub is_bad: bool,
}

/// 多帧回放探针汇总结论。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplayProbeSummary {
    pub frames: usize,
    pub bad_frames: usize,
    pub bad_shown: usize,
    pub bad_truth: usize,
    pub bad_stale: usize,
    pub max_tile_seam_delta: u8,
    pub passed: bool,
}

/// 逐帧回放失墨与缓存一致性探针。
#[derive(Clone, Debug)]
pub struct ReplayProbe {
    config: ReplayProbeConfig,
    rng: u64,
    prev_shown: Vec<u8>,
    prev_truth: Vec<u8>,
    frames: usize,
    bad_frames: usize,
    bad_shown: usize,
    bad_truth: usize,
    bad_stale: usize,
    max_tile_seam_delta: u8,
}

impl ReplayProbe {
    pub fn new(config: ReplayProbeConfig) -> Self {
        let seed = config.jitter_seed.max(1);
        Self {
            config: ReplayProbeConfig {
                stride: config.stride.max(1),
                ..config
            },
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            prev_shown: Vec::new(),
            prev_truth: Vec::new(),
            frames: 0,
            bad_frames: 0,
            bad_shown: 0,
            bad_truth: 0,
            bad_stale: 0,
            max_tile_seam_delta: 0,
        }
    }

    #[inline]
    fn next_unit_f64(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        ((self.rng % 1_000_000) as f64) / 1_000_000.0
    }

    /// 生成本帧的物理步长（秒），用于在回放中注入抖动与卡顿压力测试。
    pub fn next_frame_dt(&mut self) -> f32 {
        match self.config.jitter_mode {
            ProbeJitterMode::Steady => 1.0 / 120.0,
            ProbeJitterMode::Random => {
                let u = self.next_unit_f64();
                if u < 0.60 {
                    1.0 / 120.0
                } else if u < 0.85 {
                    1.0 / 60.0
                } else if u < 0.95 {
                    1.0 / 30.0
                } else {
                    (0.05 + 0.05 * self.next_unit_f64()) as f32
                }
            }
        }
    }

    /// 重置上一帧基线（例如开启新一轮循环回放或清纸后调用）。
    pub fn reset_baseline(&mut self) {
        self.prev_shown.clear();
        self.prev_truth.clear();
    }

    /// 检查当前帧的增量缓存画面 `shown_rgba` 与全量真值画面 `truth_rgba`（均为 RGBA8）。
    pub fn inspect_frame(
        &mut self,
        shown_rgba: &[u8],
        truth_rgba: &[u8],
        width: usize,
        height: usize,
    ) -> ReplayProbeFrameReport {
        debug_assert_eq!(shown_rgba.len(), width * height * 4);
        debug_assert_eq!(truth_rgba.len(), width * height * 4);

        self.frames += 1;
        let stride = self.config.stride;
        let shown_luma = extract_luma(shown_rgba, width, height, stride);
        let truth_luma = extract_luma(truth_rgba, width, height, stride);

        let shown_loss = diff_luma(
            &shown_luma,
            &self.prev_shown,
            width,
            stride,
            self.config.lift_threshold,
            false,
        );
        let truth_loss = diff_luma(
            &truth_luma,
            &self.prev_truth,
            width,
            stride,
            self.config.lift_threshold,
            false,
        );
        let stale_diff = diff_luma(
            &shown_luma,
            &truth_luma,
            width,
            stride,
            self.config.lift_threshold,
            true,
        );
        let seam_delta = measure_tile_seam_max_delta(shown_rgba, truth_rgba, width, height);
        self.max_tile_seam_delta = self.max_tile_seam_delta.max(seam_delta);

        let min_px = self.config.min_bad_pixels;
        let mut is_bad = false;
        if shown_loss.count >= min_px {
            self.bad_shown += 1;
            is_bad = true;
        }
        if truth_loss.count >= min_px {
            self.bad_truth += 1;
            is_bad = true;
        }
        if stale_diff.count >= min_px {
            self.bad_stale += 1;
            is_bad = true;
        }
        if is_bad {
            self.bad_frames += 1;
        }

        self.prev_shown = shown_luma;
        self.prev_truth = truth_luma;

        ReplayProbeFrameReport {
            frame_index: self.frames,
            shown_loss,
            truth_loss,
            stale_diff,
            max_tile_seam_delta: seam_delta,
            is_bad,
        }
    }

    pub fn summary(&self) -> ReplayProbeSummary {
        ReplayProbeSummary {
            frames: self.frames,
            bad_frames: self.bad_frames,
            bad_shown: self.bad_shown,
            bad_truth: self.bad_truth,
            bad_stale: self.bad_stale,
            max_tile_seam_delta: self.max_tile_seam_delta,
            passed: self.bad_frames == 0,
        }
    }
}

fn extract_luma(rgba: &[u8], width: usize, height: usize, stride: usize) -> Vec<u8> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let cols = width.div_ceil(stride);
    let rows = height.div_ceil(stride);
    let mut out = vec![0u8; cols * rows];
    for r in 0..rows {
        let y = r * stride;
        let row_off = y * width;
        for c in 0..cols {
            let x = c * stride;
            let i = (row_off + x) * 4;
            let r_ch = rgba[i] as u32;
            let g_ch = rgba[i + 1] as u32;
            let b_ch = rgba[i + 2] as u32;
            out[r * cols + c] = ((r_ch * 77 + g_ch * 150 + b_ch * 29) >> 8) as u8;
        }
    }
    out
}

fn diff_luma(
    now: &[u8],
    before: &[u8],
    width: usize,
    stride: usize,
    lift_threshold: u8,
    both_directions: bool,
) -> ProbeChangeStats {
    if now.len() != before.len() || now.is_empty() {
        return ProbeChangeStats::default();
    }
    let cols = width.div_ceil(stride);
    let mut stats = ProbeChangeStats {
        min_x: usize::MAX,
        min_y: usize::MAX,
        ..Default::default()
    };
    let lift = lift_threshold as i32;
    for (i, (&a, &b)) in now.iter().zip(before.iter()).enumerate() {
        let mut d = (a as i32) - (b as i32);
        if both_directions {
            d = d.abs();
        }
        if d <= lift {
            continue;
        }
        stats.count += 1;
        stats.worst = stats.worst.max(d.min(255) as u8);
        let x = (i % cols) * stride;
        let y = (i / cols) * stride;
        stats.min_x = stats.min_x.min(x);
        stats.min_y = stats.min_y.min(y);
        stats.max_x = stats.max_x.max(x);
        stats.max_y = stats.max_y.max(y);
    }
    if stats.count == 0 {
        stats.min_x = 0;
        stats.min_y = 0;
    }
    stats
}

/// 测量 64×64 瓦片边界两侧相对于真值的最大接缝误差（仅比较 `shown` 与 `truth` 在瓦片边界处的差值变化）。
fn measure_tile_seam_max_delta(
    shown_rgba: &[u8],
    truth_rgba: &[u8],
    width: usize,
    height: usize,
) -> u8 {
    let luma_at = |buf: &[u8], x: usize, y: usize| -> i32 {
        let i = (y * width + x) * 4;
        ((buf[i] as i32) * 77 + (buf[i + 1] as i32) * 150 + (buf[i + 2] as i32) * 29) >> 8
    };
    let mut max_delta = 0u8;
    // 纵向 64px 瓦片边界
    let mut bx = TILE_SIZE;
    while bx < width {
        for y in 0..height {
            let ds = (luma_at(shown_rgba, bx, y) - luma_at(shown_rgba, bx - 1, y)).abs();
            let dt = (luma_at(truth_rgba, bx, y) - luma_at(truth_rgba, bx - 1, y)).abs();
            let excess = (ds - dt).max(0).min(255) as u8;
            if excess > max_delta {
                max_delta = excess;
            }
        }
        bx += TILE_SIZE;
    }
    // 横向 64px 瓦片边界
    let mut by = TILE_SIZE;
    while by < height {
        for x in 0..width {
            let ds = (luma_at(shown_rgba, x, by) - luma_at(shown_rgba, x, by - 1)).abs();
            let dt = (luma_at(truth_rgba, x, by) - luma_at(truth_rgba, x, by - 1)).abs();
            let excess = (ds - dt).max(0).min(255) as u8;
            if excess > max_delta {
                max_delta = excess;
            }
        }
        by += TILE_SIZE;
    }
    max_delta
}

/// 将 `render_rect_transparent_delta_rgba8` 输出的局部透明增量按线性空间 `ink_multiply` 合成到持久画布上，
/// 供 `ReplayProbe` 验证增量局部刷新与全画布真值的一致性。
pub fn composite_transparent_delta_over_srgb(
    canvas_rgba: &mut [u8],
    canvas_w: usize,
    x0: usize,
    y0: usize,
    rect_w: usize,
    rect_h: usize,
    delta_rgba: &[u8],
) {
    use crate::spectral_engine::km8::{linear_to_srgb_u8, srgb_u8_to_linear};
    for ry in 0..rect_h {
        let cy = y0 + ry;
        for rx in 0..rect_w {
            let cx = x0 + rx;
            let di = (ry * rect_w + rx) * 4;
            let a = (delta_rgba[di + 3] as f32) / 255.0;
            if a <= 0.0 {
                continue;
            }
            let ci = (cy * canvas_w + cx) * 4;
            for ch in 0..3 {
                let dst = srgb_u8_to_linear(canvas_rgba[ci + ch]);
                let src = srgb_u8_to_linear(delta_rgba[di + ch]);
                // ink_multiply: dst * (1 - a + a * src)
                let out = (dst * (1.0 - a + a * src)).clamp(0.0, 1.0);
                canvas_rgba[ci + ch] = linear_to_srgb_u8(out);
            }
            canvas_rgba[ci + 3] = 255;
        }
    }
}
