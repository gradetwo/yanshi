//! 展开管线（设计 v3 第 5 章）：归一化 → ② 暗角 → WB → 解马赛克 →

use crate::error::{RawError, Result};
use crate::frame::{
    AppliedLensProfile, CalibrationMatrix, CfaGrid, CfaPattern, Channel, Demosaic, DevelopOptions,
    DevelopedImage, HighlightMode, LensCorrectionPlan, RawDevelopRecord, RawFrame, RecordContext,
    ToneMode, WarpModel,
};

/// Bradford 锥响应矩阵（DNG Specification 1.6 第 6 章，设计 5.5 写死常数）。
const BRADFORD_CONE: [[f32; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

/// XYZ(D65) → 线性 sRGB 矩阵（IEC 61966-2-1，设计 5.5 写死常数）。
const XYZ_D65_TO_SRGB: [[f32; 3]; 3] = [
    [3.2404542, -1.5371385, -0.4985314],
    [-0.969266, 1.8760108, 0.0415560],
    [0.0556434, -0.2040259, 1.0572252],
];

/// CIE D65 参考白（Y=1 归一）。
const D65_WHITE_XYZ: [f32; 3] = [0.95047, 1.0, 1.08883];

fn mat3_mul(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

fn mat3_mul_vec(a: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        a[0][0] * v[0] + a[0][1] * v[1] + a[0][2] * v[2],
        a[1][0] * v[0] + a[1][1] * v[1] + a[1][2] * v[2],
        a[2][0] * v[0] + a[2][1] * v[1] + a[2][2] * v[2],
    ]
}

fn mat3_inverse(a: &[[f32; 3]; 3]) -> Result<[[f32; 3]; 3]> {
    let (a00, a01, a02) = (a[0][0], a[0][1], a[0][2]);
    let (a10, a11, a12) = (a[1][0], a[1][1], a[1][2]);
    let (a20, a21, a22) = (a[2][0], a[2][1], a[2][2]);
    let c00 = a11 * a22 - a12 * a21;
    let c01 = a12 * a20 - a10 * a22;
    let c02 = a10 * a21 - a11 * a20;
    let det = a00 * c00 + a01 * c01 + a02 * c02;
    if !det.is_finite() || det.abs() < 1e-12 {
        return Err(RawError::SingularColorMatrix { det });
    }
    let inv_det = 1.0 / det;
    Ok([
        [
            c00 * inv_det,
            (a02 * a21 - a01 * a22) * inv_det,
            (a01 * a12 - a02 * a11) * inv_det,
        ],
        [
            c01 * inv_det,
            (a00 * a22 - a02 * a20) * inv_det,
            (a02 * a10 - a00 * a12) * inv_det,
        ],
        [
            c02 * inv_det,
            (a01 * a20 - a00 * a21) * inv_det,
            (a00 * a11 - a01 * a10) * inv_det,
        ],
    ])
}

/// 正有限数判定（WB 乘子／中性坐标／矩阵行和的合法域）：NaN 与 ±Inf 都不算合法。
fn is_positive_finite(v: f32) -> bool {
    v.is_finite() && v > 0.0
}

/// 逐相位校验电平合法性（white > black），任一相位非法 ⇒ 结构化报错，不除零兜底。
fn validate_levels(frame: &RawFrame) -> Result<()> {
    let phases = frame.cfa.period() * frame.cfa.period();
    if frame.black_levels.len() != phases || frame.white_levels.len() != phases {
        return Err(RawError::InvalidFrame(format!(
            "电平数组长度（黑 {}／白 {}）与 CFA 相位数 {phases} 对不上",
            frame.black_levels.len(),
            frame.white_levels.len()
        )));
    }
    for phase in 0..phases {
        let (black, white) = (frame.black_levels[phase], frame.white_levels[phase]);
        if white.partial_cmp(&black) != Some(std::cmp::Ordering::Greater) {
            return Err(RawError::InvalidLevels {
                phase,
                white,
                black,
            });
        }
    }
    Ok(())
}

/// ① 归一化：输出与马赛克同尺寸的 f32 平面（可含负值、上界截 1）。
pub fn normalize_mosaic(frame: &RawFrame) -> Result<Vec<f32>> {
    validate_levels(frame)?;
    let mut out = Vec::with_capacity(frame.mosaic.len());
    for (i, &raw) in frame.mosaic.iter().enumerate() {
        let x = i % frame.width;
        let y = i / frame.width;
        let phase = frame.cfa.phase_at(x, y);
        let black = frame.black_levels[phase];
        let denom = frame.white_levels[phase] - black;
        out.push(((raw - black) / denom).min(1.0));
    }
    Ok(out)
}

/// 文件口径的原始 WB 乘子（未归一化）：乘子优先；只有中性坐标时取倒数。
pub fn raw_wb_multipliers(frame: &RawFrame) -> Result<[f32; 3]> {
    if let Some(w) = frame.wb_multipliers {
        return Ok(w);
    }
    if let Some(n) = frame.as_shot_neutral {
        if n.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::MissingWhiteBalance);
        }
        return Ok([1.0 / n[0], 1.0 / n[1], 1.0 / n[2]]);
    }
    Err(RawError::MissingWhiteBalance)
}

/// 相机原生中性坐标 n（复合色彩链的 diag(n) 用）：中性坐标优先；
pub fn as_shot_neutral(frame: &RawFrame) -> Result<[f32; 3]> {
    if let Some(n) = frame.as_shot_neutral {
        if n.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::MissingWhiteBalance);
        }
        return Ok(n);
    }
    let w = raw_wb_multipliers(frame)?;
    if w.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::MissingWhiteBalance);
    }
    Ok([1.0 / w[0], 1.0 / w[1], 1.0 / w[2]])
}

/// 重归一化（硬规范）：w_c = w0_c / min(w0)，使 min_c w_c = 1.0——
pub fn renormalized_wb_multipliers(frame: &RawFrame) -> Result<[f32; 3]> {
    let w0 = raw_wb_multipliers(frame)?;
    if w0.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::MissingWhiteBalance);
    }
    let min = w0[0].min(w0[1]).min(w0[2]);
    Ok([w0[0] / min, w0[1] / min, w0[2] / min])
}

/// ③ 把重归一化后的乘子逐像素乘到归一化马赛克平面上（按采样通道）。
pub fn apply_wb(plane: &mut [f32], frame: &RawFrame, multipliers: [f32; 3]) {
    for (i, value) in plane.iter_mut().enumerate() {
        let x = i % frame.width;
        let y = i / frame.width;
        let channel = frame.cfa.channel_at(x, y);
        *value *= multipliers[channel.index()];
    }
}

/// reflect-101 索引：把任意整数坐标折回 [0, n)。n=1 时恒 0。
fn reflect_index(i: isize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let period = (2 * n - 2) as isize;
    let m = i.rem_euclid(period);
    if m >= n as isize {
        (period - m) as usize
    } else {
        m as usize
    }
}

/// ④ 解马赛克：输入归一化 + 已乘 WB 的马赛克平面，输出 RGB 三元组平面。
pub fn demosaic(
    plane: &[f32],
    width: usize,
    height: usize,
    cfa: CfaGrid,
    kind: Demosaic,
) -> Vec<f32> {
    match cfa.bayer() {
        Some(pattern) => demosaic_bayer(plane, width, height, pattern, kind),
        None => demosaic_grid(plane, width, height, &cfa),
    }
}

/// ④ 解马赛克（Bayer 路）：MHC 默认、Bilinear 为回归基线。
fn demosaic_bayer(
    plane: &[f32],
    width: usize,
    height: usize,
    cfa: CfaPattern,
    kind: Demosaic,
) -> Vec<f32> {
    debug_assert_eq!(plane.len(), width * height);
    let (alpha, beta, gamma) = match kind {
        Demosaic::MalvarHeCutler => (0.5f32, 0.625f32, 0.75f32),
        Demosaic::Bilinear => (0.0, 0.0, 0.0),
    };
    let sample = |x: isize, y: isize| -> f32 {
        plane[reflect_index(y, height) * width + reflect_index(x, width)]
    };
    let mut out = vec![0.0f32; width * height * 3];
    for y in 0..height as isize {
        for x in 0..width as isize {
            let here = cfa.channel_at(x as usize, y as usize);
            let center = sample(x, y);
            let lap_axial = center
                - (sample(x - 2, y) + sample(x + 2, y) + sample(x, y - 2) + sample(x, y + 2)) / 4.0;
            let mut rgb = [0.0f32; 3];
            rgb[here.index()] = center;
            for channel in [Channel::R, Channel::G, Channel::B] {
                if channel == here {
                    continue;
                }
                let estimate = if channel == Channel::G {
                    let base =
                        (sample(x - 1, y) + sample(x + 1, y) + sample(x, y - 1) + sample(x, y + 1))
                            / 4.0;
                    base + alpha * lap_axial
                } else if here == Channel::G {
                    let horizontal = cfa.channel_at((x + 1) as usize, y as usize) == channel;
                    let base = if horizontal {
                        (sample(x - 1, y) + sample(x + 1, y)) / 2.0
                    } else {
                        (sample(x, y - 1) + sample(x, y + 1)) / 2.0
                    };
                    let lap_diag = center
                        - (sample(x - 1, y - 1)
                            + sample(x - 1, y + 1)
                            + sample(x + 1, y - 1)
                            + sample(x + 1, y + 1))
                            / 4.0;
                    base + beta * lap_diag
                } else {
                    let base = (sample(x - 1, y - 1)
                        + sample(x - 1, y + 1)
                        + sample(x + 1, y - 1)
                        + sample(x + 1, y + 1))
                        / 4.0;
                    base + gamma * lap_axial
                };
                rgb[channel.index()] = estimate;
            }
            let o = (y as usize * width + x as usize) * 3;
            out[o..o + 3].copy_from_slice(&rgb);
        }
    }
    out
}

/// ④ 解马赛克（通用网格路，ISSUE-3）：非 Bayer 周期网格（X-Trans 等）走
fn demosaic_grid(plane: &[f32], width: usize, height: usize, cfa: &CfaGrid) -> Vec<f32> {
    demosaic_grid_impl(
        plane,
        width,
        height,
        cfa,
        GridTapSet::Full,
        grid_band_count(height),
    )
}

/// C3-d 预览快速档：简化 tap 集（d²≤5、空集回退全窗），只供
fn demosaic_grid_quick(plane: &[f32], width: usize, height: usize, cfa: &CfaGrid) -> Vec<f32> {
    demosaic_grid_impl(
        plane,
        width,
        height,
        cfa,
        GridTapSet::Quick,
        grid_band_count(height),
    )
}

/// 网格路的 tap 集：Full = 全窗（位精确口径）；Quick = 预览简化集。
#[derive(Clone, Copy, PartialEq, Eq)]
enum GridTapSet {
    Full,
    Quick,
}

/// 相位 tap 表：一相位 × 三目标通道的 `(dx, dy, w)` 列表，
type PhaseTaps = [Vec<(isize, isize, f32)>; 3];

/// 预compute 全部相位的 tap 表。权重表达式与旧路逐字相同
fn build_phase_taps(cfa: &CfaGrid, set: GridTapSet) -> Vec<PhaseTaps> {
    let period = cfa.period();
    let radius = period.div_ceil(2) as isize;
    let mut phases: Vec<PhaseTaps> = Vec::with_capacity(period * period);
    for py in 0..period as isize {
        for px in 0..period as isize {
            let mut per_channel: PhaseTaps = [Vec::new(), Vec::new(), Vec::new()];
            for target in [Channel::R, Channel::G, Channel::B] {
                let mut full: Vec<(isize, isize, f32)> = Vec::new();
                let mut quick: Vec<(isize, isize, f32)> = Vec::new();
                for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        let cx = (px + dx).rem_euclid(period as isize) as usize;
                        let cy = (py + dy).rem_euclid(period as isize) as usize;
                        if cfa.channel_at(cx, cy) == target {
                            let w = 1.0 / (1.0 + (dx * dx + dy * dy) as f32);
                            full.push((dx, dy, w));
                            if dx * dx + dy * dy <= 5 {
                                quick.push((dx, dy, w));
                            }
                        }
                    }
                }
                per_channel[target.index()] = match set {
                    GridTapSet::Full => full,
                    GridTapSet::Quick => {
                        if quick.is_empty() {
                            full
                        } else {
                            quick
                        }
                    }
                };
            }
            phases.push(per_channel);
        }
    }
    phases
}

/// 慢路（边界带专用，与旧实现逐字同口径）：reflect 坐标下逐 tap
#[allow(clippy::too_many_arguments)]
fn grid_weighted_slow(
    plane: &[f32],
    green: Option<&[f32]>,
    width: usize,
    height: usize,
    cfa: &CfaGrid,
    radius: isize,
    x: isize,
    y: isize,
    want: Channel,
    diff: bool,
    set: GridTapSet,
) -> f32 {
    let sample = |sx: isize, sy: isize| -> f32 {
        plane[reflect_index(sy, height) * width + reflect_index(sx, width)]
    };
    let value = |sx: isize, sy: isize| -> f32 {
        let base = sample(sx, sy);
        if diff {
            let g = green.expect("差分面必须带 G 面")
                [reflect_index(sy, height) * width + reflect_index(sx, width)];
            base - g
        } else {
            base
        }
    };
    let mut sum = 0.0f32;
    let mut wsum = 0.0f32;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if set == GridTapSet::Quick && dx * dx + dy * dy > 5 {
                continue;
            }
            let cx = reflect_index(x + dx, width);
            let cy = reflect_index(y + dy, height);
            if cfa.channel_at(cx, cy) == want {
                let w = 1.0 / (1.0 + (dx * dx + dy * dy) as f32);
                sum += w * value(x + dx, y + dy);
                wsum += w;
            }
        }
    }
    if wsum == 0.0 && set == GridTapSet::Quick {
        return grid_weighted_slow(
            plane,
            green,
            width,
            height,
            cfa,
            radius,
            x,
            y,
            want,
            diff,
            GridTapSet::Full,
        );
    }
    if wsum > 0.0 {
        sum / wsum
    } else {
        0.0
    }
}

/// 行带数：原生目标按可用并行度（上限 8）与高度决定（矮帧不值
#[cfg(not(target_arch = "wasm32"))]
fn grid_band_count(height: usize) -> usize {
    if height < 64 {
        return 1;
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    threads.min((height / 32).max(1))
}

/// wasm 目标：无线程，标量单带（C3-b 的 wasm 纪律）。
#[cfg(target_arch = "wasm32")]
fn grid_band_count(_height: usize) -> usize {
    1
}

/// 按行带执行 `job(y0, chunk)`：chunk 是该带对应的可变切片
fn run_row_bands<T: Send>(chunks: Vec<&mut [T]>, job: impl Fn(&mut [T], usize) + Sync) {
    if chunks.len() <= 1 {
        for (index, chunk) in chunks.into_iter().enumerate() {
            job(chunk, index);
        }
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let job_ref = &job;
        std::thread::scope(|scope| {
            for (index, chunk) in chunks.into_iter().enumerate() {
                scope.spawn(move || job_ref(chunk, index));
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        for (index, chunk) in chunks.into_iter().enumerate() {
            job(chunk, index);
        }
    }
}

/// 网格路共用实现：两趟（G 全场 → R／B 差分）× 行带并行；
fn demosaic_grid_impl(
    plane: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaGrid,
    set: GridTapSet,
    bands: usize,
) -> Vec<f32> {
    debug_assert_eq!(plane.len(), width * height);
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let period = cfa.period();
    let radius = period.div_ceil(2) as isize;
    let taps = build_phase_taps(cfa, set);
    let bands = bands.max(1).min(height.max(1));
    let band_rows = height.div_ceil(bands);
    let (w_i, h_i) = (width as isize, height as isize);
    let interior = |x: isize, y: isize| -> bool {
        x - radius >= 0 && x + radius < w_i && y - radius >= 0 && y + radius < h_i
    };

    let mut green = vec![0.0f32; width * height];
    {
        let chunks: Vec<&mut [f32]> = green.chunks_mut(band_rows * width).collect();
        run_row_bands(chunks, |chunk, band| {
            let y_start = band * band_rows;
            let rows = chunk.len() / width;
            for ly in 0..rows {
                let y = (y_start + ly) as isize;
                for x in 0..width as isize {
                    let idx = ly * width + x as usize;
                    chunk[idx] = if cfa.channel_at(x as usize, y as usize) == Channel::G {
                        plane[y as usize * width + x as usize]
                    } else if interior(x, y) {
                        let phase = &taps[cfa.phase_at(x as usize, y as usize)];
                        let mut sum = 0.0f32;
                        let mut wsum = 0.0f32;
                        for &(dx, dy, w) in &phase[Channel::G.index()] {
                            sum += w * plane[(y + dy) as usize * width + (x + dx) as usize];
                            wsum += w;
                        }
                        if wsum > 0.0 {
                            sum / wsum
                        } else {
                            0.0
                        }
                    } else {
                        grid_weighted_slow(
                            plane,
                            None,
                            width,
                            height,
                            cfa,
                            radius,
                            x,
                            y,
                            Channel::G,
                            false,
                            set,
                        )
                    };
                }
            }
        });
    }

    let green_ref = &green;
    let mut out = vec![0.0f32; width * height * 3];
    {
        let chunks: Vec<&mut [f32]> = out.chunks_mut(band_rows * width * 3).collect();
        run_row_bands(chunks, |chunk, band| {
            let y_start = band * band_rows;
            let rows = chunk.len() / (width * 3);
            for ly in 0..rows {
                let y = (y_start + ly) as isize;
                for x in 0..width as isize {
                    let here = cfa.channel_at(x as usize, y as usize);
                    let center = y as usize * width + x as usize;
                    let g = green_ref[center];
                    let mut rgb = [0.0f32; 3];
                    rgb[Channel::G.index()] = g;
                    for target in [Channel::R, Channel::B] {
                        rgb[target.index()] = if here == target {
                            plane[center]
                        } else if interior(x, y) {
                            let phase = &taps[cfa.phase_at(x as usize, y as usize)];
                            let mut sum = 0.0f32;
                            let mut wsum = 0.0f32;
                            for &(dx, dy, w) in &phase[target.index()] {
                                let at = (y + dy) as usize * width + (x + dx) as usize;
                                sum += w * (plane[at] - green_ref[at]);
                                wsum += w;
                            }
                            let delta = if wsum > 0.0 { sum / wsum } else { 0.0 };
                            g + delta
                        } else {
                            g + grid_weighted_slow(
                                plane,
                                Some(green_ref),
                                width,
                                height,
                                cfa,
                                radius,
                                x,
                                y,
                                target,
                                true,
                                set,
                            )
                        };
                    }
                    rgb[here.index()] = plane[center];
                    let o = (ly * width + x as usize) * 3;
                    chunk[o..o + 3].copy_from_slice(&rgb);
                }
            }
        });
    }
    out
}

/// 解析阈值的饱和系数 τ_clip（设计 5.5 定版）：物理饱和天花板
pub const HIGHLIGHT_TAU_CLIP: f32 = 0.98;

/// 软过渡起点 τ_0（设计 5.5 定版）：`s_c` 在 `τ_0·T_c` 以下为 0、
pub const HIGHLIGHT_TAU_0: f32 = 0.92;

/// μ_ref 下限钳 ε_floor（设计 5.5「规格必补」，附录 A13）：归一化域内
pub const HIGHLIGHT_MU_REF_FLOOR: f32 = 1e-4;

/// 色度门控过渡带下界（本包定版，依据见 `highlight_recover` 门控注释）：
pub const HIGHLIGHT_GATE_CHROMA_LO: f32 = 0.48;

/// 色度门控过渡带上界：κ ≥ 本值 ⇒ 门全关（色度可恢复，禁止 desat）。
pub const HIGHLIGHT_GATE_CHROMA_HI: f32 = 0.62;

/// 单通道软饱和权重 `s = clamp((I − τ_0·T) / ((1 − τ_0)·T), 0, 1)`
pub fn highlight_softness(value: f32, ceiling: f32) -> f32 {
    ((value - HIGHLIGHT_TAU_0 * ceiling) / ((1.0 - HIGHLIGHT_TAU_0) * ceiling)).clamp(0.0, 1.0)
}

/// 逐像素派生量（④′ 内部）：软饱和权重 s 与其补 u = 1 − s。
fn highlight_terms(value: f32, ceiling: f32) -> (f32, f32) {
    let s = highlight_softness(value, ceiling);
    (s, 1.0 - s)
}

/// ④′ 高光恢复（保底机制）：就地作用于已白平衡的线性相机 RGB 平面。
pub fn highlight_recover(
    rgb: &mut [f32],
    width: usize,
    height: usize,
    wb: [f32; 3],
    vig: Option<&[f32]>,
) -> Result<()> {
    if rgb.len() != width * height * 3 {
        return Err(RawError::InvalidFrame(format!(
            "高光恢复输入长度 {} 与尺寸 {width}×{height}×3 对不上",
            rgb.len()
        )));
    }
    if wb.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::InvalidFrame(format!(
            "高光恢复的 WB 乘子非法（须正有限）：{wb:?}"
        )));
    }
    if let Some(gain) = vig {
        if gain.len() != width * height || gain.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::InvalidFrame(
                "暗角增益场长度不对或含非正／非有限值".to_string(),
            ));
        }
    }
    if width == 0 || height == 0 {
        return Ok(());
    }
    let ceilings = |x: usize, y: usize| -> [f32; 3] {
        let g = vig.map_or(1.0, |field| field[y * width + x]);
        [
            HIGHLIGHT_TAU_CLIP * g * wb[0],
            HIGHLIGHT_TAU_CLIP * g * wb[1],
            HIGHLIGHT_TAU_CLIP * g * wb[2],
        ]
    };
    let pixel_fields = |rgb: &[f32], x: usize, y: usize| -> [f32; 8] {
        let o = (y * width + x) * 3;
        let t = ceilings(x, y);
        let mut fields = [0.0f32; 8];
        for c in 0..3 {
            let value = rgb[o + c];
            let (_, u) = highlight_terms(value, t[c]);
            fields[0] += u * value;
            fields[1] += u;
            fields[2 + 2 * c] = u;
            fields[3 + 2 * c] = u * (value / t[c]);
        }
        fields
    };
    let hsum_row = |fields: &[[f32; 8]]| -> Vec<[f32; 8]> {
        let mut out = vec![[0.0f32; 8]; width];
        for (x, cell) in out.iter_mut().enumerate() {
            let xm = reflect_index(x as isize - 1, width);
            let xp = reflect_index(x as isize + 1, width);
            for k in 0..8 {
                cell[k] = fields[xm][k] + fields[x][k] + fields[xp][k];
            }
        }
        out
    };
    let mut slots: [Vec<[f32; 8]>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut slot_row = [usize::MAX; 3];
    let mut raw_fields: Vec<[f32; 8]> = Vec::new();
    for y in 0..height {
        let rows = [
            reflect_index(y as isize - 1, height),
            y,
            reflect_index(y as isize + 1, height),
        ];
        for &src_row in &rows {
            let slot = src_row % 3;
            if slot_row[slot] != src_row {
                raw_fields.clear();
                raw_fields.reserve(width);
                for x in 0..width {
                    raw_fields.push(pixel_fields(rgb, x, src_row));
                }
                slots[slot] = hsum_row(&raw_fields);
                slot_row[slot] = src_row;
            }
        }
        for x in 0..width {
            let mut win = [0.0f32; 8];
            for &src_row in &rows {
                let slot = &slots[src_row % 3];
                for k in 0..8 {
                    win[k] += slot[x][k];
                }
            }
            let o = (y * width + x) * 3;
            let value = [rgb[o], rgb[o + 1], rgb[o + 2]];
            let t = ceilings(x, y);
            let mut s_sum = 0.0f32;
            for c in 0..3 {
                let (sc, _) = highlight_terms(value[c], t[c]);
                s_sum += sc;
            }
            let alpha_base = (s_sum - 1.0).clamp(0.0, 1.0);
            if alpha_base <= 0.0 {
                continue; // 至多一个通道进软区：desat 不触发，逐位不变。
            }
            let mu_ref = if win[1] > 0.0 {
                (win[0] / win[1]).max(HIGHLIGHT_MU_REF_FLOOR)
            } else {
                HIGHLIGHT_MU_REF_FLOOR
            };
            let mut m = [0.0f32; 3];
            for c in 0..3 {
                let weight = win[2 + 2 * c];
                m[c] = if weight > 0.0 {
                    win[3 + 2 * c] / weight
                } else {
                    value[c] / t[c]
                };
            }
            let m_max = m[0].max(m[1]).max(m[2]);
            let m_min = m[0].min(m[1]).min(m[2]);
            let kappa = if m_max > 0.0 {
                1.0 - m_min / m_max
            } else {
                0.0 // 窗口全负（极端暗场）：无色度断言可依，不拦 desat。
            };
            let gate = ((HIGHLIGHT_GATE_CHROMA_HI - kappa)
                / (HIGHLIGHT_GATE_CHROMA_HI - HIGHLIGHT_GATE_CHROMA_LO))
                .clamp(0.0, 1.0);
            let alpha = alpha_base * gate;
            if alpha <= 0.0 {
                continue; // 门控关：色度可恢复，不许脱色，逐位不变。
            }
            let l_hi = value[0].max(value[1]).max(value[2]).max(mu_ref);
            for c in 0..3 {
                let estimate = (1.0 - alpha) * value[c] + alpha * l_hi;
                rgb[o + c] = value[c].max(estimate);
            }
        }
    }
    Ok(())
}

/// ④′′ 扩散步长表（写死，确定性纪律）：3×3 盒扩散先密后疏
pub const CHROMA_DIFFUSION_STRIDES: [usize; 7] = [1, 1, 2, 4, 8, 16, 32];

/// ④′′ 分块扩散：一个中心块的行数（halo 另计，halo = 步长和 =
pub const CHROMA_TILE_ROWS: usize = 256;

/// 锚点影响的可信下限：扩散权重 W ≤ 此值视为无证据，像素不动。
pub const CHROMA_MIN_ANCHOR_WEIGHT: f32 = 0.02;

/// ④′′ 真色度恢复：就地作用于已白平衡的线性相机 RGB 平面（④′ 之后）。
pub fn highlight_chroma_recover(
    rgb: &mut [f32],
    width: usize,
    height: usize,
    wb: [f32; 3],
    vig: Option<&[f32]>,
) -> Result<()> {
    if rgb.len() != width * height * 3 {
        return Err(RawError::InvalidFrame(format!(
            "真色度恢复输入长度 {} 与尺寸 {width}×{height}×3 对不上",
            rgb.len()
        )));
    }
    if wb.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::InvalidFrame(format!(
            "真色度恢复的 WB 乘子非法（须正有限）：{wb:?}"
        )));
    }
    if let Some(gain) = vig {
        if gain.len() != width * height || gain.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::InvalidFrame(
                "暗角增益场长度不对或含非正／非有限值".to_string(),
            ));
        }
    }
    if width == 0 || height == 0 {
        return Ok(());
    }
    let npix = width * height;
    let ceiling_at = |i: usize| -> [f32; 3] {
        let g = vig.map_or(1.0, |field| field[i]);
        [
            HIGHLIGHT_TAU_CLIP * g * wb[0],
            HIGHLIGHT_TAU_CLIP * g * wb[1],
            HIGHLIGHT_TAU_CLIP * g * wb[2],
        ]
    };
    let mut any_clipped = false;
    let mut any_anchor = false;
    for i in 0..npix {
        let t = ceiling_at(i);
        let (r, g, b) = (rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]);
        let s0 = highlight_softness(r, t[0]);
        let s1 = highlight_softness(g, t[1]);
        let s2 = highlight_softness(b, t[2]);
        if s0 > 0.0 || s1 > 0.0 || s2 > 0.0 {
            any_clipped = true;
        } else if r.max(g).max(b) > 0.0 {
            any_anchor = true;
        }
    }
    if !any_clipped {
        return Ok(()); // 无饱和：逐位不变，早退（常态路径零成本之外的保证）。
    }
    if !any_anchor {
        return Ok(()); // 整帧无锚点（全饱和）：无证据，保留 ④′ 结果。
    }
    let halo: usize = CHROMA_DIFFUSION_STRIDES.iter().sum();
    let mut y0 = 0usize;
    while y0 < height {
        let y1 = (y0 + CHROMA_TILE_ROWS).min(height);
        let a = y0.saturating_sub(halo);
        let b = (y1 + halo).min(height);
        let trows = b - a;
        let mut field = vec![0.0f32; trows * width * 5];
        for gy in a..b {
            let ly = gy - a;
            for x in 0..width {
                let i = gy * width + x;
                let t = ceiling_at(i);
                let (r, g, b) = (rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]);
                if highlight_softness(r, t[0]) == 0.0
                    && highlight_softness(g, t[1]) == 0.0
                    && highlight_softness(b, t[2]) == 0.0
                {
                    let l = r.max(g).max(b);
                    if l > 0.0 {
                        let dst = (ly * width + x) * 5;
                        field[dst] = r / l;
                        field[dst + 1] = g / l;
                        field[dst + 2] = b / l;
                        field[dst + 3] = l;
                        field[dst + 4] = 1.0;
                    }
                }
            }
        }
        let mut next = vec![0.0f32; trows * width * 5];
        for &stride in CHROMA_DIFFUSION_STRIDES.iter() {
            let s = stride as isize;
            for ly in 0..trows {
                let y = (a + ly) as isize;
                let ym = reflect_index(y - s, height).clamp(a, b - 1) - a;
                let yp = reflect_index(y + s, height).clamp(a, b - 1) - a;
                for x in 0..width {
                    let xm = reflect_index(x as isize - s, width);
                    let xp = reflect_index(x as isize + s, width);
                    let mut acc = [0.0f32; 5];
                    for sy in [ym, ly, yp] {
                        for sx in [xm, x, xp] {
                            let src = (sy * width + sx) * 5;
                            for k in 0..5 {
                                acc[k] += field[src + k];
                            }
                        }
                    }
                    let dst = (ly * width + x) * 5;
                    for k in 0..5 {
                        next[dst + k] = acc[k] / 9.0;
                    }
                }
            }
            std::mem::swap(&mut field, &mut next);
        }
        for gy in y0..y1 {
            let ly = gy - a;
            for x in 0..width {
                let i = gy * width + x;
                let t = ceiling_at(i);
                let s = [
                    highlight_softness(rgb[i * 3], t[0]),
                    highlight_softness(rgb[i * 3 + 1], t[1]),
                    highlight_softness(rgb[i * 3 + 2], t[2]),
                ];
                if s[0] == 0.0 && s[1] == 0.0 && s[2] == 0.0 {
                    continue;
                }
                let base = (ly * width + x) * 5;
                let w = field[base + 4];
                if w <= CHROMA_MIN_ANCHOR_WEIGHT {
                    continue;
                }
                let q = [
                    (field[base] / w).max(0.0),
                    (field[base + 1] / w).max(0.0),
                    (field[base + 2] / w).max(0.0),
                ];
                let value = [rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]];
                let mut l_est: Option<f32> = None;
                for c in 0..3 {
                    if s[c] < 1.0 && q[c] > 1e-6 {
                        let candidate = value[c] / q[c];
                        l_est = Some(l_est.map_or(candidate, |l: f32| l.max(candidate)));
                    }
                }
                let l = match l_est {
                    Some(l) => l,
                    None => field[base + 3] / w,
                };
                if !l.is_finite() || l <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    if s[c] <= 0.0 {
                        continue;
                    }
                    let estimate = value[c].max(l * q[c]);
                    rgb[i * 3 + c] = (1.0 - s[c]) * value[c] + s[c] * estimate;
                }
            }
        }
        y0 = y1;
    }
    Ok(())
}

/// 双线性采样单通道（reflect-101 边界）。
fn sample_bilinear(
    plane: &[f32],
    width: usize,
    height: usize,
    channel: usize,
    sx: f32,
    sy: f32,
) -> f32 {
    let x0 = libm::floorf(sx);
    let y0 = libm::floorf(sy);
    let fx = sx - x0;
    let fy = sy - y0;
    let xi = [x0 as isize, x0 as isize + 1];
    let yi = [y0 as isize, y0 as isize + 1];
    let mut acc = 0.0f32;
    for (row, &yy) in yi.iter().enumerate() {
        let ry = reflect_index(yy, height);
        for (col, &xx) in xi.iter().enumerate() {
            let rx = reflect_index(xx, width);
            let weight =
                (if col == 0 { 1.0 - fx } else { fx }) * (if row == 0 { 1.0 - fy } else { fy });
            acc += weight * plane[(ry * width + rx) * 3 + channel];
        }
    }
    acc
}

/// ⑤ 把 warp 模型作用于 RGB 三元组平面（一次重采样，逐通道各自
pub fn warp_rgb(rgb: &[f32], width: usize, height: usize, model: &WarpModel) -> Vec<f32> {
    debug_assert_eq!(rgb.len(), width * height * 3);
    if model.is_identity() {
        return rgb.to_vec();
    }
    let scale = crate::lens::auto_crop_scale(model, width, height);
    let mut out = vec![0.0f32; rgb.len()];
    for y in 0..height {
        for x in 0..width {
            for channel in 0..3 {
                let (sx, sy) = crate::lens::warp_source_coord(
                    model, channel, x as f32, y as f32, width, height, scale,
                );
                out[(y * width + x) * 3 + channel] =
                    sample_bilinear(rgb, width, height, channel, sx, sy);
            }
        }
    }
    out
}

/// McCamy (1992) 相关色温近似，**标准符号形式**（设计 5.5／附录 A20）：
pub fn cct_mccamy(x: f32, y: f32) -> f32 {
    let ne = (x - 0.3320) / (y - 0.1858);
    let t = -449.0 * ne * ne * ne + 3525.0 * ne * ne - 6823.3 * ne + 5520.33;
    t.clamp(1500.0, 25000.0)
}

/// Bradford 色适应矩阵：把参考白从 `src_white` 搬到 `dst_white`（XYZ 域）。
fn bradford_adaptation(src_white: [f32; 3], dst_white: [f32; 3]) -> Result<[[f32; 3]; 3]> {
    let src_cone = mat3_mul_vec(&BRADFORD_CONE, src_white);
    let dst_cone = mat3_mul_vec(&BRADFORD_CONE, dst_white);
    if src_cone.iter().any(|&v| v == 0.0 || !v.is_finite()) {
        return Err(RawError::InvalidFrame(
            "场景白点的 Bradford 锥响应含零／非有限分量".to_string(),
        ));
    }
    let scale = [
        [dst_cone[0] / src_cone[0], 0.0, 0.0],
        [0.0, dst_cone[1] / src_cone[1], 0.0],
        [0.0, 0.0, dst_cone[2] / src_cone[2]],
    ];
    let cone_inv = mat3_inverse(&BRADFORD_CONE)?;
    Ok(mat3_mul(&mat3_mul(&cone_inv, &scale), &BRADFORD_CONE))
}

/// 在两组标定之间按 mired 域权重 α 逐元素线性插值（先插后逆，DNG 标准路线）。
fn interpolate_cm(low: &CalibrationMatrix, high: &CalibrationMatrix, alpha: f32) -> [[f32; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = alpha * low.xyz_to_cam[i][j] + (1.0 - alpha) * high.xyz_to_cam[i][j];
        }
    }
    out
}

/// 复合色彩链的产物：矩阵本体 + 实际插值权重 + 场景白点。
pub struct CompositeColor {
    /// 复合矩阵 M_total（已逐行行和归一化）。
    pub matrix: [[f32; 3]; 3],
    /// 双标定插值实际用的 α（单矩阵时 `None`）。
    pub alpha: Option<f32>,
    /// 场景白点 w_XYZ（Y=1 归一）。
    pub white_xyz: [f32; 3],
}

/// 构造复合色彩矩阵。
pub fn composite_color_matrix(
    calibrations: &[CalibrationMatrix],
    neutral: [f32; 3],
    notes: &mut Vec<String>,
) -> Result<CompositeColor> {
    if calibrations.is_empty() {
        return Err(RawError::MissingColorMatrix);
    }
    let (cm, alpha) = if calibrations.len() == 1 {
        (calibrations[0].xyz_to_cam, None)
    } else {
        let mut sorted: Vec<&CalibrationMatrix> = calibrations.iter().collect();
        sorted.sort_by(|a, b| {
            a.illuminant_kelvin
                .unwrap_or(f32::INFINITY)
                .partial_cmp(&b.illuminant_kelvin.unwrap_or(f32::INFINITY))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let low = sorted[0];
        let high = sorted[sorted.len() - 1];
        match (low.illuminant_kelvin, high.illuminant_kelvin) {
            (Some(t_low), Some(t_high)) if t_high > t_low => {
                let m1 = 1.0e6 / t_low;
                let m2 = 1.0e6 / t_high;
                let (mut x, mut y) = (0.3127f32, 0.3290f32); // D65 初值（DNG 规范）
                let mut cm = low.xyz_to_cam;
                let mut alpha = 1.0f32;
                for _ in 0..5 {
                    let t = cct_mccamy(x, y);
                    let mired = 1.0e6 / t;
                    alpha = ((mired - m2) / (m1 - m2)).clamp(0.0, 1.0);
                    cm = interpolate_cm(low, high, alpha);
                    let w = mat3_mul_vec(&mat3_inverse(&cm)?, neutral);
                    let sum = w[0] + w[1] + w[2];
                    if !is_positive_finite(sum) {
                        return Err(RawError::InvalidFrame(
                            "场景白点色度迭代发散（XYZ 和非正）".to_string(),
                        ));
                    }
                    x = w[0] / sum;
                    y = w[1] / sum;
                }
                (cm, Some(alpha))
            }
            _ => {
                notes.push(
                    "双标定矩阵有一端缺色温（无 CCT 定版值），未做插值、退为单矩阵展开".to_string(),
                );
                (low.xyz_to_cam, None)
            }
        }
    };
    let cm_inv = mat3_inverse(&cm)?;
    let w_raw = mat3_mul_vec(&cm_inv, neutral);
    if !is_positive_finite(w_raw[1]) {
        return Err(RawError::InvalidFrame(format!(
            "场景白点 Y 分量非法：{w_raw:?}"
        )));
    }
    let w_xyz = [w_raw[0] / w_raw[1], 1.0, w_raw[2] / w_raw[1]];
    let bradford = bradford_adaptation(w_xyz, D65_WHITE_XYZ)?;
    let mut cm_inv_diag = cm_inv;
    for row in cm_inv_diag.iter_mut() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell *= neutral[j];
        }
    }
    let mut m_total = mat3_mul(&XYZ_D65_TO_SRGB, &mat3_mul(&bradford, &cm_inv_diag));
    for row in m_total.iter_mut() {
        let sum: f32 = row.iter().sum();
        if !is_positive_finite(sum) {
            return Err(RawError::InvalidFrame(format!(
                "复合色彩矩阵行和非法：{row:?}"
            )));
        }
        for cell in row.iter_mut() {
            *cell /= sum;
        }
    }
    Ok(CompositeColor {
        matrix: m_total,
        alpha,
        white_xyz: w_xyz,
    })
}

/// ⑨ 出口截零 + 有限性守门。`f32::max` 在一侧为 NaN 时返回另一侧，
pub fn clamp_exit(values: &mut [f32]) -> Result<()> {
    for (i, v) in values.iter_mut().enumerate() {
        *v = v.max(0.0);
        if !v.is_finite() {
            return Err(RawError::NonFiniteOutput(format!("像素分量 #{i} = {v}")));
        }
    }
    Ok(())
}

/// ⑧ 把方向变换作用于线性 RGB 三元组平面，返回（新宽，新高，新平面）。
pub fn apply_orientation_rgb(
    rgb: &[f32],
    width: usize,
    height: usize,
    orientation: u32,
) -> (usize, usize, Vec<f32>) {
    debug_assert_eq!(rgb.len(), width * height * 3);
    if !(2..=8).contains(&orientation) {
        return (width, height, rgb.to_vec());
    }
    let (out_w, out_h) = yanshi_core::orientation::output_size(width, height, orientation);
    let mut out = vec![0.0f32; out_w * out_h * 3];
    for y in 0..out_h {
        for x in 0..out_w {
            let (sx, sy) = yanshi_core::orientation::source_coord(x, y, width, height, orientation);
            let src = (sy * width + sx) * 3;
            let dst = (y * out_w + x) * 3;
            out[dst..dst + 3].copy_from_slice(&rgb[src..src + 3]);
        }
    }
    (out_w, out_h, out)
}

/// 方向值的生效口径：文件值在 1..=8 时原样，其余（缺失／损坏）按 1。
pub fn effective_orientation(file_value: u32) -> u32 {
    if (1..=8).contains(&file_value) {
        file_value
    } else {
        1
    }
}

/// 组装 `raw_develop` 留痕记录（设计 5.6）：`develop` 与导入计划
#[allow(clippy::too_many_arguments)]
pub fn assemble_record(
    frame: &RawFrame,
    options: &DevelopOptions,
    ctx: &RecordContext,
    wb_multipliers: [f32; 3],
    baseline_exposure_ev: f32,
    color_alpha: Option<f32>,
    lens_match: Option<String>,
    applied_lens_profile: Option<AppliedLensProfile>,
) -> RawDevelopRecord {
    RawDevelopRecord {
        version: 1,
        source_blob: None,
        source_format: ctx.source_format.clone(),
        camera_make: ctx.camera_make.clone(),
        camera_model: ctx.camera_model.clone(),
        lens: ctx.lens.clone(),
        wb: options.wb,
        highlight_recovery: options.highlight,
        demosaic: options.demosaic,
        pre_exposure_ev: options.pre_exposure_ev,
        baseline_exposure_ev,
        wb_multipliers,
        black_levels: frame.black_levels.clone(),
        white_levels: frame.white_levels.clone(),
        cfa: frame.cfa.name().to_string(),
        orientation_applied: effective_orientation(frame.orientation),
        decoder_name: ctx.decoder_name.clone(),
        decoder_version: ctx.decoder_version.clone(),
        color_alpha,
        lens_exif: ctx.lens_exif.clone(),
        lens_match,
        applied_lens_profile,
        developed_max_edge: options.max_output_edge,
        tone: options.tone,
        tone_strength: options.tone_strength,
    }
}

/// 展开输出尺寸（B3 回显用）：与 `develop()` 的 ⑧⑨ 两步同口径——先按
pub fn developed_dimensions(
    width: u32,
    height: u32,
    orientation: u32,
    max_edge: Option<u32>,
) -> (u32, u32) {
    let (w, h) =
        yanshi_core::orientation::output_size(width as usize, height as usize, orientation);
    let (w, h) = match max_edge {
        Some(edge) => downscale_dimensions(w, h, edge),
        None => (w, h),
    };
    (w as u32, h as u32)
}

/// 预览档降采样的尺寸口径（`downscale_rgb_to_edge` 与
fn downscale_dimensions(width: usize, height: usize, max_edge: u32) -> (usize, usize) {
    let max_dim = width.max(height);
    if max_dim <= max_edge as usize {
        return (width, height);
    }
    let new_w = ((width as u64 * u64::from(max_edge)) / max_dim as u64).max(1) as usize;
    let new_h = ((height as u64 * u64::from(max_edge)) / max_dim as u64).max(1) as usize;
    (new_w, new_h)
}

/// C1-b 预览档的链尾降采样：面积加权盒式滤波把三元组平面压到
fn downscale_rgb_to_edge(
    rgb: Vec<f32>,
    width: usize,
    height: usize,
    max_edge: u32,
) -> (usize, usize, Vec<f32>) {
    let max_dim = width.max(height);
    if max_dim <= max_edge as usize {
        return (width, height, rgb);
    }
    let (new_w, new_h) = downscale_dimensions(width, height, max_edge);
    let scale_x = width as f64 / new_w as f64;
    let scale_y = height as f64 / new_h as f64;
    let mut out = vec![0.0f32; new_w * new_h * 3];
    for oy in 0..new_h {
        let y0 = oy as f64 * scale_y;
        let y1 = (oy + 1) as f64 * scale_y;
        let sy_from = y0.floor() as usize;
        let sy_to = (y1.ceil() as usize).min(height);
        for ox in 0..new_w {
            let x0 = ox as f64 * scale_x;
            let x1 = (ox + 1) as f64 * scale_x;
            let sx_from = x0.floor() as usize;
            let sx_to = (x1.ceil() as usize).min(width);
            let mut acc = [0.0f64; 3];
            let mut wsum = 0.0f64;
            for sy in sy_from..sy_to {
                let wy = (y1.min((sy + 1) as f64) - y0.max(sy as f64)).max(0.0);
                if wy == 0.0 {
                    continue;
                }
                for sx in sx_from..sx_to {
                    let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
                    if wx == 0.0 {
                        continue;
                    }
                    let wgt = wx * wy;
                    let src = (sy * width + sx) * 3;
                    for (c, slot) in acc.iter_mut().enumerate() {
                        *slot += f64::from(rgb[src + c]) * wgt;
                    }
                    wsum += wgt;
                }
            }
            let dst = (oy * new_w + ox) * 3;
            for (c, slot) in out[dst..dst + 3].iter_mut().enumerate() {
                *slot = (acc[c] / wsum) as f32;
            }
        }
    }
    (new_w, new_h, out)
}

/// 基调曲线控制点（设计 §3.3 初值表，线性域）：温和 S 形——暗部在恒等线
pub const TONE_CURVE_POINTS: &[(f32, f32)] = &[
    (0.00, 0.000),
    (0.02, 0.015),
    (0.05, 0.038),
    (0.18, 0.175),
    (0.40, 0.415),
    (0.70, 0.725),
    (0.90, 0.885),
    (1.00, 1.000),
];

/// 基调曲线求值：分段线性插值 + 强度混合 `lerp(in, curve(in), strength)`。
pub fn tone_curve_value(x: f32, strength: f32) -> f32 {
    if strength == 0.0 || !x.is_finite() || x <= 0.0 {
        return x;
    }
    let points = TONE_CURVE_POINTS;
    let curved = if x <= 1.0 {
        let mut y = points[points.len() - 1].1;
        for w in points.windows(2) {
            let (x0, y0) = w[0];
            let (x1, y1) = w[1];
            if x >= x0 && x <= x1 {
                let t = (x - x0) / (x1 - x0);
                y = y0 + t * (y1 - y0);
                break;
            }
        }
        y
    } else {
        let (x0, y0) = points[points.len() - 2];
        let (x1, y1) = points[points.len() - 1];
        y1 + (x - x1) * (y1 - y0) / (x1 - x0)
    };
    x + (curved - x) * strength
}

/// ⑧′ 把基调曲线作用于线性 RGB 三元组平面（原地，不新增缓冲，
pub fn apply_baseline_tone(rgb: &mut [f32], strength: f32) {
    for v in rgb.iter_mut() {
        *v = tone_curve_value(*v, strength);
    }
}

/// 展开一帧（无镜头校正）：设计 5.1 主链，行为与前三包逐位一致。
pub fn develop(
    frame: &RawFrame,
    options: &DevelopOptions,
    ctx: &RecordContext,
) -> Result<DevelopedImage> {
    develop_with_lens(frame, options, ctx, None)
}

/// 一次带镜头校正的展开所需的三件套（计划 + 留痕 + 匹配状态标签）：
pub struct LensExecution<'a> {
    pub plan: &'a LensCorrectionPlan,
    pub profile: &'a AppliedLensProfile,
    /// 五态标签：matched / manual（develop 路径只会出现这两种；
    pub lens_match: &'a str,
}

/// 展开一帧（可带镜头校正计划）：`lens` 为 None 时与 `develop`
pub fn develop_with_lens(
    frame: &RawFrame,
    options: &DevelopOptions,
    ctx: &RecordContext,
    lens: Option<LensExecution<'_>>,
) -> Result<DevelopedImage> {
    let lens_plan = lens.as_ref().map(|exec| exec.plan);
    options.validate()?;
    if frame.width == 0 || frame.height == 0 || frame.mosaic.len() != frame.width * frame.height {
        return Err(RawError::InvalidFrame(format!(
            "帧尺寸 {}×{} 与像素数 {} 对不上",
            frame.width,
            frame.height,
            frame.mosaic.len()
        )));
    }
    let mut notes = Vec::new();
    let mut plane = normalize_mosaic(frame)?;
    let vig_field: Option<Vec<f32>> = lens_plan.and_then(|plan| {
        plan.vignette
            .as_ref()
            .map(|model| crate::lens::vignette_gain_field(model, frame.width, frame.height))
    });
    if let Some(field) = &vig_field {
        for (value, gain) in plane.iter_mut().zip(field.iter()) {
            *value *= gain;
        }
    }
    let multipliers = renormalized_wb_multipliers(frame)?;
    apply_wb(&mut plane, frame, multipliers);
    let quick_grid = options.max_output_edge.is_some() && frame.cfa.bayer().is_none();
    if quick_grid {
        notes.push(
            "预览档快速解马赛克（C3-d 简化 tap 集）：预览像素与全档成品不同源，勿当成品用"
                .to_string(),
        );
    }
    let mut rgb_camera = if quick_grid {
        demosaic_grid_quick(&plane, frame.width, frame.height, &frame.cfa)
    } else {
        demosaic(
            &plane,
            frame.width,
            frame.height,
            frame.cfa.clone(),
            options.demosaic,
        )
    };
    drop(plane);
    highlight_recover(
        &mut rgb_camera,
        frame.width,
        frame.height,
        multipliers,
        vig_field.as_deref(),
    )?;
    if options.highlight == HighlightMode::Chroma {
        highlight_chroma_recover(
            &mut rgb_camera,
            frame.width,
            frame.height,
            multipliers,
            vig_field.as_deref(),
        )?;
    }
    drop(vig_field);
    let rgb_camera = match lens_plan.and_then(|plan| plan.warp.as_ref()) {
        Some(model) => warp_rgb(&rgb_camera, frame.width, frame.height, model),
        None => rgb_camera,
    };
    let neutral = as_shot_neutral(frame)?;
    let composite = composite_color_matrix(&frame.color_matrices, neutral, &mut notes)?;
    let m_total = composite.matrix;
    let alpha = composite.alpha;
    let mut rgb = rgb_camera;
    for pixel in rgb.chunks_exact_mut(3) {
        let out = mat3_mul_vec(&m_total, [pixel[0], pixel[1], pixel[2]]);
        pixel.copy_from_slice(&out);
    }
    let baseline = match frame.baseline_exposure_ev {
        Some(ev) => ev,
        None => {
            notes.push(
                "BaselineExposure 不可得（rawler 0.7.2 未暴露该标签），按 0 EV 处理".to_string(),
            );
            0.0
        }
    };
    let gain = libm::powf(2.0, baseline + options.pre_exposure_ev);
    for v in rgb.iter_mut() {
        *v *= gain;
    }
    let orientation = effective_orientation(frame.orientation);
    let (out_w, out_h, mut rgb) = if orientation == 1 {
        (frame.width, frame.height, rgb)
    } else {
        apply_orientation_rgb(&rgb, frame.width, frame.height, orientation)
    };
    if options.tone == ToneMode::Standard && options.tone_strength != 0.0 {
        apply_baseline_tone(&mut rgb, options.tone_strength);
        notes.push(format!(
            "基调曲线 standard 已应用（tone_strength={}）",
            options.tone_strength
        ));
    } else if options.tone == ToneMode::Off
        && options.tone_strength != 0.0
        && options.tone_strength != 1.0
    {
        notes.push(format!(
            "tone=off：已给 tone_strength={}，已忽略",
            options.tone_strength
        ));
    }
    let (out_w, out_h, mut rgb) = match options.max_output_edge {
        Some(edge) => {
            let shrunk = downscale_rgb_to_edge(rgb, out_w, out_h, edge);
            notes.push(format!(
                "预览档展开（max_output_edge={edge}）：输出 {}×{}，预览像素与全档成品不同源，勿当成品用",
                shrunk.0, shrunk.1
            ));
            shrunk
        }
        None => (out_w, out_h, rgb),
    };
    clamp_exit(&mut rgb)?;
    let (lens_match, applied) = match &lens {
        Some(exec) => (
            Some(exec.lens_match.to_string()),
            Some(exec.profile.clone()),
        ),
        None => (None, None),
    };
    let record = assemble_record(
        frame,
        options,
        ctx,
        multipliers,
        baseline,
        alpha,
        lens_match,
        applied,
    );
    Ok(DevelopedImage {
        width: out_w as u32,
        height: out_h as u32,
        rgb_linear: rgb,
        record,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflect_index_mirrors_without_repeating_edge() {
        let cases = [
            (-4, 2usize),
            (-3, 3),
            (-2, 2),
            (-1, 1),
            (0, 0),
            (3, 3),
            (4, 2),
            (5, 1),
            (6, 0),
            (7, 1),
        ];
        for (input, expected) in cases {
            assert_eq!(reflect_index(input, 4), expected, "reflect({input})");
        }
        assert_eq!(reflect_index(-7, 1), 0);
        assert_eq!(reflect_index(9, 2), 1);
    }

    #[test]
    fn mccamy_calibration_points() {
        let d65 = cct_mccamy(0.31271, 0.32902);
        assert!((d65 - 6504.0).abs() < 25.0, "D65 算得 {d65}K");
        let a = cct_mccamy(0.44757, 0.40745);
        assert!((a - 2857.0).abs() < 25.0, "光源 A 算得 {a}K");
    }

    #[test]
    fn clamp_exit_zeroes_negatives_and_nan_but_rejects_inf() {
        let mut values = [-0.25, 0.5, f32::NAN, 2.0];
        clamp_exit(&mut values).unwrap();
        assert_eq!(values, [0.0, 0.5, 0.0, 2.0]);
        let mut with_inf = [1.0, f32::INFINITY];
        assert!(clamp_exit(&mut with_inf).is_err());
    }

    fn xtrans_grid_for_test() -> CfaGrid {
        let pattern = "GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG";
        let cells: Vec<Channel> = pattern
            .chars()
            .map(|c| match c {
                'R' => Channel::R,
                'G' => Channel::G,
                'B' => Channel::B,
                other => panic!("pattern 含未知字符 {other}"),
            })
            .collect();
        CfaGrid::new(6, cells, pattern.to_string()).expect("6×6 网格必须可构造")
    }

    fn random_plane(w: usize, h: usize, seed: u32) -> Vec<f32> {
        let mut state = seed.max(1);
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state % 10_000) as f32 / 10_000.0
        };
        (0..w * h).map(|_| next()).collect()
    }

    fn demosaic_grid_reference(
        plane: &[f32],
        width: usize,
        height: usize,
        cfa: &CfaGrid,
    ) -> Vec<f32> {
        let radius = cfa.period().div_ceil(2) as isize;
        let sample = |x: isize, y: isize| -> f32 {
            plane[reflect_index(y, height) * width + reflect_index(x, width)]
        };
        let chan = |x: isize, y: isize| -> Channel {
            cfa.channel_at(reflect_index(x, width), reflect_index(y, height))
        };
        let weighted =
            |x: isize, y: isize, want: Channel, value: &dyn Fn(isize, isize) -> f32| -> f32 {
                let mut sum = 0.0f32;
                let mut wsum = 0.0f32;
                for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        if chan(x + dx, y + dy) == want {
                            let w = 1.0 / (1.0 + (dx * dx + dy * dy) as f32);
                            sum += w * value(x + dx, y + dy);
                            wsum += w;
                        }
                    }
                }
                if wsum > 0.0 {
                    sum / wsum
                } else {
                    0.0
                }
            };
        let mut green = vec![0.0f32; width * height];
        for y in 0..height as isize {
            for x in 0..width as isize {
                green[y as usize * width + x as usize] = if chan(x, y) == Channel::G {
                    sample(x, y)
                } else {
                    weighted(x, y, Channel::G, &|sx, sy| sample(sx, sy))
                };
            }
        }
        let g_at = |x: isize, y: isize| -> f32 {
            green[reflect_index(y, height) * width + reflect_index(x, width)]
        };
        let mut out = vec![0.0f32; width * height * 3];
        for y in 0..height as isize {
            for x in 0..width as isize {
                let here = chan(x, y);
                let g = g_at(x, y);
                let mut rgb = [0.0f32; 3];
                rgb[Channel::G.index()] = g;
                for target in [Channel::R, Channel::B] {
                    rgb[target.index()] = if here == target {
                        sample(x, y)
                    } else {
                        g + weighted(x, y, target, &|sx, sy| sample(sx, sy) - g_at(sx, sy))
                    };
                }
                rgb[here.index()] = sample(x, y);
                let o = (y as usize * width + x as usize) * 3;
                out[o..o + 3].copy_from_slice(&rgb);
            }
        }
        out
    }

    #[test]
    fn demosaic_grid_phase_table_bit_identical() {
        let grid = xtrans_grid_for_test();
        for (w, h, seed) in [
            (7usize, 5usize, 11u32),
            (13, 11, 22),
            (36, 24, 33),
            (61, 47, 44),
        ] {
            let plane = random_plane(w, h, seed);
            let reference = demosaic_grid_reference(&plane, w, h, &grid);
            let tabled = demosaic_grid_impl(&plane, w, h, &grid, GridTapSet::Full, 1);
            assert_eq!(
                tabled, reference,
                "相位表路径与旧实现必须逐位一致（{w}×{h}）"
            );
            let via_entry = demosaic_grid(&plane, w, h, &grid);
            assert_eq!(via_entry, reference, "公开入口必须逐位一致（{w}×{h}）");
        }
    }

    #[test]
    fn demosaic_grid_parallel_bit_identical() {
        let grid = xtrans_grid_for_test();
        let (w, h) = (120usize, 90usize);
        let plane = random_plane(w, h, 77);
        let reference = demosaic_grid_reference(&plane, w, h, &grid);
        for bands in [1usize, 2, 4, 7] {
            let out = demosaic_grid_impl(&plane, w, h, &grid, GridTapSet::Full, bands);
            assert_eq!(out, reference, "带数 {bands} 必须与标量旧实现逐位一致");
        }
    }

    #[test]
    fn demosaic_grid_quick_keeps_constant_field_and_differs_on_texture() {
        let grid = xtrans_grid_for_test();
        let (w, h) = (24usize, 18usize);
        let mut plane = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                plane[y * w + x] = match grid.channel_at(x, y) {
                    Channel::R => 0.8,
                    Channel::G => 0.5,
                    Channel::B => 0.3,
                };
            }
        }
        let quick = demosaic_grid_impl(&plane, w, h, &grid, GridTapSet::Quick, 2);
        for pixel in quick.chunks_exact(3) {
            assert!(
                (pixel[0] - 0.8).abs() < 1e-6
                    && (pixel[1] - 0.5).abs() < 1e-6
                    && (pixel[2] - 0.3).abs() < 1e-6,
                "快速档恒色场应逐像素 ≈ [0.8, 0.5, 0.3]，实得 {pixel:?}"
            );
        }
        let plane = random_plane(48, 36, 99);
        let full = demosaic_grid_impl(&plane, 48, 36, &grid, GridTapSet::Full, 1);
        let quick = demosaic_grid_impl(&plane, 48, 36, &grid, GridTapSet::Quick, 1);
        assert_ne!(quick, full, "快速档在纹理上应与全档不同（过滤未生效？）");
    }

    #[test]
    fn tone_curve_is_monotone_anchored() {
        assert_eq!(tone_curve_value(0.0, 1.0).to_bits(), 0.0f32.to_bits());
        for (x, y) in TONE_CURVE_POINTS {
            let got = tone_curve_value(*x, 1.0);
            assert!(
                (got - y).abs() < 1e-6,
                "控制点 ({x}, {y}) 处应 ≈ {y}，实得 {got}"
            );
        }
        let mut prev = tone_curve_value(0.0, 1.0);
        for i in 1..=1000 {
            let x = i as f32 / 1000.0;
            let y = tone_curve_value(x, 1.0);
            assert!(y + 1e-6 >= prev, "曲线在 x={x} 处回落：{prev} → {y}");
            prev = y;
        }
        for x in [
            -0.0f32,
            -1.5,
            0.0,
            0.18,
            0.5,
            1.0,
            2.0,
            f32::NAN,
            f32::INFINITY,
        ] {
            assert_eq!(
                tone_curve_value(x, 0.0).to_bits(),
                x.to_bits(),
                "强度 0 时 x={x} 应逐位直通"
            );
        }
        let pts = TONE_CURVE_POINTS;
        assert_eq!(pts.first(), Some(&(0.0, 0.0)));
        assert_eq!(pts.last(), Some(&(1.0, 1.0)));
        for w in pts.windows(2) {
            assert!(
                w[1].0 > w[0].0 && w[1].1 >= w[0].1,
                "控制点表必须单调：{w:?}"
            );
        }
        let y_at = |x: f32| tone_curve_value(x, 1.0);
        assert!(y_at(0.02) >= 0.01, "toe 不许把近黑压成 0");
        assert!(y_at(0.9) >= 0.85, "肩部滚降不许吃掉一档以上");
    }

    #[test]
    fn tone_preserves_signed_passthrough() {
        let mut buf = [-0.5f32, -0.0, 0.25, f32::NAN, f32::INFINITY];
        let before = buf;
        apply_baseline_tone(&mut buf, 1.0);
        assert_eq!(buf[0].to_bits(), before[0].to_bits(), "负值须直通");
        assert_eq!(buf[1].to_bits(), before[1].to_bits(), "-0.0 须直通");
        assert!(buf[3].is_nan(), "NaN 须直通");
        assert_eq!(buf[4], f32::INFINITY, "+Inf 须直通");
        let mut out = buf.to_vec();
        assert!(
            clamp_exit(&mut out).is_err(),
            "+Inf 到出口应报错，实得 {out:?}"
        );
        let mut nan_only = [f32::NAN];
        clamp_exit(&mut nan_only).unwrap();
        assert_eq!(nan_only[0], 0.0);
    }

    #[test]
    fn tone_extrapolates_above_one() {
        let v15 = tone_curve_value(1.5, 1.0);
        let v20 = tone_curve_value(2.0, 1.0);
        assert!((v15 - 1.575).abs() < 1e-6, "x=1.5 应 ≈ 1.575，实得 {v15}");
        assert!((v20 - 2.15).abs() < 1e-6, "x=2.0 应 ≈ 2.15，实得 {v20}");
        assert!((v20 - v15 - 0.575).abs() < 1e-6, "外推斜率应为 1.15");
        assert!(v15.is_finite() && v20.is_finite(), "有限输入 ⇒ 有限输出");
        assert!(v15 > 1.0, "外推值不许钳到 1");
    }

    #[test]
    fn tone_strength_is_continuous() {
        let mut prev = tone_curve_value(0.4, 0.0);
        for i in 1..=100 {
            let s = i as f32 / 100.0;
            let y = tone_curve_value(0.4, s);
            assert!((y - prev).abs() < 0.01, "强度 {s} 处跳变：{prev} → {y}");
            prev = y;
        }
        let mut prev = tone_curve_value(0.0, 1.0);
        for i in 1..=1000 {
            let y = tone_curve_value(i as f32 / 1000.0, 1.0);
            assert!(
                (y - prev).abs() < 0.005,
                "x={} 处跳变：{prev} → {y}",
                i as f32 / 1000.0
            );
            prev = y;
        }
    }

    #[test]
    fn tone_evaluator_matches_its_control_table() {
        let mut buf: Vec<f32> = (0..=20).map(|i| i as f32 / 20.0).collect();
        let mut expected = buf.clone();
        for v in expected.iter_mut() {
            *v = tone_curve_value(*v, 1.0);
        }
        apply_baseline_tone(&mut buf, 1.0);
        assert_eq!(buf, expected, "⑧′ 步必须与 tone_curve_value 逐位一致");
    }

    #[test]
    fn developed_dimensions_applies_orientation_then_preview_edge() {
        assert_eq!(developed_dimensions(24, 16, 1, None), (24, 16));
        assert_eq!(developed_dimensions(24, 16, 8, None), (16, 24));
        assert_eq!(developed_dimensions(24, 16, 5, None), (16, 24));
        assert_eq!(developed_dimensions(24, 16, 3, None), (24, 16));
        assert_eq!(developed_dimensions(24, 16, 9, None), (24, 16));
        assert_eq!(developed_dimensions(24, 16, 1, Some(12)), (12, 8));
        assert_eq!(developed_dimensions(24, 16, 8, Some(12)), (8, 12));
        assert_eq!(developed_dimensions(24, 16, 1, Some(64)), (24, 16));
    }
}
