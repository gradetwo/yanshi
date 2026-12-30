//! 可复用赛璐珞素材库与律表引擎（Reusable Cel Library & Exposure Sheet / Timesheet Engine）。
//!
//! 为逐帧手绘/赛璐珞动画提供统一的资产清单（Manifest）、播放模式、律表拍数（一拍一/一拍二/一拍三）
//! 与跨镜头复用能力，避免在每个渲染脚本里硬编码帧路径与采样逻辑：
//! - [`CelLibraryManifest`]：持久化 JSON 资产清单，注册并索引所有手绘序列；
//! - [`CelSequenceEntry`]：单个可复用序列元数据（帧路径、基准帧率、默认拍数、定位销锚点、标签）；
//! - [`CelExposureBeat`]：律表节拍（时间窗、引用序列 ID、播放模式、倍速、倒放、水平镜像、子区间切片）；
//! - [`resolve_clip_frame`]：纯函数律表帧解析器，支持 `Once` / `Loop` / `PingPong`、`reverse`、`flip_x`。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 赛璐珞序列播放模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CelPlaybackMode {
    /// 单次播放，播完停在最后一帧（若 `reverse=true` 则停在第 0 帧）。
    #[default]
    Once,
    /// 无缝循环播放。
    Loop,
    /// 往返循环播放（0 → N-1 → 0 → ...）。
    PingPong,
}

/// 赛璐珞序列上的归一化挂点（如 `"muzzle"` 枪口、`"mouth"` 口型、`"eye"` 视线、`"hand"` 道具挂点），
/// 支持逐帧覆盖，供光束起点、口型贴片或粒子发射器自动追踪，避免硬编码屏幕坐标。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CelSocket {
    /// 挂点名（如 `"muzzle"`）。
    pub name: String,
    /// 默认归一化位置 `[u, v]`（0..1，相对单帧宽高）。
    pub default_uv: [f32; 2],
    /// 可选逐帧覆盖位置（键为帧下标，值为 `[u, v]`）。
    #[serde(default)]
    pub frame_overrides: BTreeMap<usize, [f32; 2]>,
}

impl CelSocket {
    /// 创建带默认位置 `[u, v]` 的挂点。
    pub fn new(name: impl Into<String>, u: f32, v: f32) -> Self {
        Self {
            name: name.into(),
            default_uv: [u, v],
            frame_overrides: BTreeMap::new(),
        }
    }

    /// 设置指定帧的覆盖位置。
    pub fn with_frame(mut self, frame_index: usize, u: f32, v: f32) -> Self {
        self.frame_overrides.insert(frame_index, [u, v]);
        self
    }

    /// 查询指定帧生效的归一化位置 `[u, v]`。
    pub fn uv_at(&self, frame_index: usize) -> [f32; 2] {
        self.frame_overrides
            .get(&frame_index)
            .copied()
            .unwrap_or(self.default_uv)
    }
}

/// 将单帧归一化挂点 `[u, v]` 变换为合成画面世界坐标 `[x, y]`（自动处理 `flip_x`、`scale` 与 `pivot`）。
#[allow(clippy::too_many_arguments)]
pub fn resolve_socket_world_pos(
    uv: [f32; 2],
    cel_w: u32,
    cel_h: u32,
    pivot_x: f32,
    pivot_y: f32,
    foot_x: f32,
    foot_y: f32,
    scale: f32,
    flip_x: bool,
) -> [f32; 2] {
    let u = if flip_x { 1.0 - uv[0] } else { uv[0] };
    let v = uv[1];
    let local_x = (u - pivot_x) * cel_w as f32 * scale;
    let local_y = (v - pivot_y) * cel_h as f32 * scale;
    [foot_x + local_x, foot_y + local_y]
}

/// 单个可复用赛璐珞原画序列条目。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CelSequenceEntry {
    /// 唯一序列 ID（如 `"rick_portal_fire_16"`）。
    pub id: String,
    /// 资源分类（如 `"character"`, `"vfx"`, `"portal"`, `"prop"`）。
    #[serde(default)]
    pub category: String,
    /// 可选关联角色/实体名。
    #[serde(default)]
    pub character: Option<String>,
    /// 序列内容说明。
    #[serde(default)]
    pub description: String,
    /// 按播放顺序排列的帧文件路径（相对于清单 `root_dir` 或绝对路径）。
    pub frame_paths: Vec<String>,
    /// 原画设计基准帧率（如一拍二为 12.0，一拍三为 8.0，一拍一为 24.0）。
    #[serde(default = "default_native_fps")]
    pub native_fps: f32,
    /// 默认律表停留帧数（1=一拍一 On-1s，2=一拍二 On-2s，3=一拍三 On-3s）。
    #[serde(default = "default_hold_frames")]
    pub default_hold_frames: u32,
    /// 默认播放模式。
    #[serde(default)]
    pub default_mode: CelPlaybackMode,
    /// 归一化水平锚点（默认 0.5 居中）。
    #[serde(default = "default_pivot_x")]
    pub pivot_x: f32,
    /// 归一化垂直锚点（默认 1.0 鞋底接地锁定）。
    #[serde(default = "default_pivot_y")]
    pub pivot_y: f32,
    /// 检索标签。
    #[serde(default)]
    pub tags: Vec<String>,
    /// 可选挂点表（枪口/口型/视线等归一化坐标，兼容旧清单缺省为空）。
    #[serde(default)]
    pub sockets: Vec<CelSocket>,
}

fn default_native_fps() -> f32 {
    12.0
}

fn default_hold_frames() -> u32 {
    2
}

fn default_pivot_x() -> f32 {
    0.5
}

fn default_pivot_y() -> f32 {
    1.0
}

fn default_speed() -> f32 {
    1.0
}

impl CelSequenceEntry {
    /// 序列帧数。
    pub fn len(&self) -> usize {
        self.frame_paths.len()
    }

    /// 序列是否为空。
    pub fn is_empty(&self) -> bool {
        self.frame_paths.is_empty()
    }

    /// 按名称查询指定帧在世界坐标系下的挂点位置。
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_socket(
        &self,
        socket_name: &str,
        frame_index: usize,
        cel_w: u32,
        cel_h: u32,
        foot_x: f32,
        foot_y: f32,
        scale: f32,
        flip_x: bool,
    ) -> Option<[f32; 2]> {
        let sock = self.sockets.iter().find(|s| s.name == socket_name)?;
        Some(resolve_socket_world_pos(
            sock.uv_at(frame_index),
            cel_w,
            cel_h,
            self.pivot_x,
            self.pivot_y,
            foot_x,
            foot_y,
            scale,
            flip_x,
        ))
    }

    /// 将指定帧下标解析为完整文件路径。
    pub fn resolve_path(&self, root_dir: &Path, frame_index: usize) -> Option<PathBuf> {
        let rel = self.frame_paths.get(frame_index)?;
        let p = Path::new(rel);
        if p.is_absolute() {
            Some(p.to_path_buf())
        } else {
            Some(root_dir.join(p))
        }
    }
}

/// 律表（Exposure Sheet / Timesheet）上的单个动作节拍。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CelExposureBeat {
    /// 引用的素材序列 ID。
    pub clip_id: String,
    /// 节拍起始时间（秒）。
    pub start_sec: f32,
    /// 节拍结束时间（秒）。
    pub end_sec: f32,
    /// 本拍停留帧数（1=一拍一，2=一拍二，3=一拍三）。
    #[serde(default = "default_hold_frames")]
    pub hold_frames: u32,
    /// 播放模式。
    #[serde(default)]
    pub mode: CelPlaybackMode,
    /// 播放倍速（1.0 为原速，>1.0 加速，<1.0 慢放）。
    #[serde(default = "default_speed")]
    pub speed: f32,
    /// 是否倒放。
    #[serde(default)]
    pub reverse: bool,
    /// 是否水平镜像翻转（X 轴）。
    #[serde(default)]
    pub flip_x: bool,
    /// 起始帧偏移（在子区间内生效）。
    #[serde(default)]
    pub frame_offset: usize,
    /// 可选子区间起始帧（含，索引基于序列全长）。
    #[serde(default)]
    pub start_frame: Option<usize>,
    /// 可选子区间结束帧（含，索引基于序列全长）。
    #[serde(default)]
    pub end_frame: Option<usize>,
}

impl CelExposureBeat {
    /// 创建覆盖 `[start_sec, end_sec]` 的默认律表节拍。
    pub fn new(clip_id: impl Into<String>, start_sec: f32, end_sec: f32) -> Self {
        Self {
            clip_id: clip_id.into(),
            start_sec,
            end_sec,
            hold_frames: default_hold_frames(),
            mode: CelPlaybackMode::Once,
            speed: 1.0,
            reverse: false,
            flip_x: false,
            frame_offset: 0,
            start_frame: None,
            end_frame: None,
        }
    }

    /// 指定时间 `t_sec` 是否落在该节拍区间 `[start_sec, end_sec)` 内（若 `end_sec <= start_sec` 则不匹配）。
    pub fn contains(&self, t_sec: f32) -> bool {
        self.end_sec > self.start_sec && t_sec >= self.start_sec && t_sec < self.end_sec
    }
}

/// 律表解析结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCelFrame {
    /// 对应的序列 ID。
    pub clip_id: String,
    /// 最终应采样的原画帧下标（已映射回序列全长坐标系）。
    pub frame_index: usize,
    /// 当前在律表上推进的暴露步数（未取模前）。
    pub exposure_step: usize,
    /// 是否应水平镜像翻转。
    pub flip_x: bool,
    /// 对于 `Once` 模式，是否已播放到最后一帧并处于定格状态。
    pub is_finished: bool,
}

/// 纯函数律表帧解析器。
///
/// 按输出时间轴帧率 `timeline_fps` 与本拍停留帧数 `hold_frames`（一拍一/二/三）推进原画下标，
/// 支持 [`CelPlaybackMode::Once`]、[`CelPlaybackMode::Loop`]、[`CelPlaybackMode::PingPong`]、
/// 倒放 `reverse` 与水平镜像 `flip_x`。
#[allow(clippy::too_many_arguments)]
pub fn resolve_clip_frame(
    clip_id: &str,
    frame_count: usize,
    local_time_sec: f32,
    timeline_fps: u32,
    hold_frames: u32,
    mode: CelPlaybackMode,
    speed: f32,
    reverse: bool,
    flip_x: bool,
    frame_offset: usize,
) -> Option<ResolvedCelFrame> {
    if frame_count == 0 {
        return None;
    }

    let fps = timeline_fps.max(1) as f32;
    let hold = hold_frames.max(1) as f32;
    let t = local_time_sec.max(0.0);
    let spd = speed.max(0.0);

    let tl_frame = (t * fps).floor();
    let exposure_step = ((tl_frame * spd) / hold).floor() as usize;
    let shifted = exposure_step.saturating_add(frame_offset);

    let (raw_idx, is_finished) = match mode {
        CelPlaybackMode::Once => {
            if shifted >= frame_count {
                (frame_count - 1, true)
            } else {
                (shifted, false)
            }
        }
        CelPlaybackMode::Loop => (shifted % frame_count, false),
        CelPlaybackMode::PingPong => {
            if frame_count == 1 {
                (0, false)
            } else {
                let period = 2 * (frame_count - 1);
                let m = shifted % period;
                let idx = if m < frame_count { m } else { period - m };
                (idx, false)
            }
        }
    };

    let frame_index = if reverse {
        (frame_count - 1) - raw_idx
    } else {
        raw_idx
    };

    Some(ResolvedCelFrame {
        clip_id: clip_id.to_string(),
        frame_index,
        exposure_step,
        flip_x,
        is_finished,
    })
}

/// 可复用赛璐珞素材库清单（可序列化为 JSON 跨镜头/跨项目共享）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CelLibraryManifest {
    /// 清单格式版本号。
    pub version: u32,
    /// 素材库名称。
    pub name: String,
    /// 相对帧路径的根目录。
    pub root_dir: String,
    /// 所有注册的可复用原画序列。
    pub sequences: Vec<CelSequenceEntry>,
}

impl CelLibraryManifest {
    /// 创建一个新的空素材库清单。
    pub fn new(name: impl Into<String>, root_dir: impl Into<String>) -> Self {
        Self {
            version: 1,
            name: name.into(),
            root_dir: root_dir.into(),
            sequences: Vec::new(),
        }
    }

    /// 注册或覆盖（按 `id` 匹配）一个赛璐珞序列。
    pub fn register(&mut self, entry: CelSequenceEntry) {
        if let Some(existing) = self.sequences.iter_mut().find(|s| s.id == entry.id) {
            *existing = entry;
        } else {
            self.sequences.push(entry);
        }
    }

    /// 按 `id` 查找序列元数据。
    pub fn get(&self, id: &str) -> Option<&CelSequenceEntry> {
        self.sequences.iter().find(|s| s.id == id)
    }

    /// 校验清单内所有序列的帧文件是否存在、非空且无重复 ID，返回所有缺失或异常项列表。
    pub fn validate_files(&self) -> Vec<String> {
        let mut issues = Vec::new();
        let root = Path::new(&self.root_dir);
        let mut seen = std::collections::BTreeSet::new();
        for seq in &self.sequences {
            if !seen.insert(seq.id.as_str()) {
                issues.push(format!("duplicate sequence id: {}", seq.id));
            }
            if seq.frame_paths.is_empty() {
                issues.push(format!("sequence '{}' has zero frames", seq.id));
                continue;
            }
            for i in 0..seq.frame_paths.len() {
                if let Some(p) = seq.resolve_path(root, i) {
                    if !p.exists() {
                        issues.push(format!("missing frame {}[{}]: {}", seq.id, i, p.display()));
                    }
                }
            }
        }
        issues
    }

    /// 按标签筛选所有匹配的序列。
    pub fn find_by_tag(&self, tag: &str) -> Vec<&CelSequenceEntry> {
        self.sequences
            .iter()
            .filter(|s| s.tags.iter().any(|t| t == tag))
            .collect()
    }

    /// 在指定时间 `t_sec` 解析单个律表节拍（自动处理子区间 `start_frame..=end_frame`）。
    pub fn resolve_beat(
        &self,
        beat: &CelExposureBeat,
        t_sec: f32,
        timeline_fps: u32,
    ) -> Option<ResolvedCelFrame> {
        let entry = self.get(&beat.clip_id)?;
        if entry.is_empty() {
            return None;
        }
        let max_idx = entry.len() - 1;
        let sub_start = beat.start_frame.unwrap_or(0).min(max_idx);
        let sub_end = beat.end_frame.unwrap_or(max_idx).min(max_idx);
        if sub_end < sub_start {
            return None;
        }
        let sub_len = sub_end - sub_start + 1;
        let local_t = (t_sec - beat.start_sec).max(0.0);

        let mut resolved = resolve_clip_frame(
            &beat.clip_id,
            sub_len,
            local_t,
            timeline_fps,
            beat.hold_frames,
            beat.mode,
            beat.speed,
            beat.reverse,
            beat.flip_x,
            beat.frame_offset,
        )?;
        resolved.frame_index += sub_start;
        Some(resolved)
    }

    /// 在一组律表节拍中查找 `t_sec` 命中的当前节拍并解析出原画帧。
    pub fn evaluate_timesheet(
        &self,
        beats: &[CelExposureBeat],
        t_sec: f32,
        timeline_fps: u32,
    ) -> Option<ResolvedCelFrame> {
        let beat = beats.iter().find(|b| b.contains(t_sec))?;
        self.resolve_beat(beat, t_sec, timeline_fps)
    }

    /// 将清单保存为格式化的 JSON 文件。
    pub fn save_json(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create manifest dir {}: {e}", parent.display()))?;
            }
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize cel library manifest: {e}"))?;
        std::fs::write(path, json)
            .map_err(|e| format!("write manifest {}: {e}", path.display()))
    }

    /// 从 JSON 文件读取清单。
    pub fn load_json(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("read manifest {}: {e}", path.display()))?;
        serde_json::from_str(&text)
            .map_err(|e| format!("parse manifest {}: {e}", path.display()))
    }
}

/// 计算赛璐珞图像的不透明像素紧密包围盒 `(min_x, min_y, max_x, max_y)`（含边界）。
pub fn alpha_bbox(rgba: &[u8], w: u32, h: u32, alpha_thresh: u8) -> Option<(u32, u32, u32, u32)> {
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;
    for y in 0..h {
        let row = (y * w * 4) as usize;
        for x in 0..w {
            let idx = row + (x * 4) as usize;
            if idx + 3 < rgba.len() && rgba[idx + 3] > alpha_thresh {
                found = true;
                if x < min_x { min_x = x; }
                if y < min_y { min_y = y; }
                if x > max_x { max_x = x; }
                if y > max_y { max_y = y; }
            }
        }
    }
    if found {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

/// 将单帧赛璐珞的可见内容等比归一化缩放到目标包围盒 `(target_w, target_h)` 并居中贴入 `canvas_w × canvas_h` 画布，
/// 消除跨序列切换（如 `portal_bloom` → `portal_vortex`）时的尺寸跳变。
#[allow(clippy::too_many_arguments)]
pub fn normalize_cel_to_bbox(
    rgba: &[u8],
    w: u32,
    h: u32,
    target_w: u32,
    target_h: u32,
    canvas_w: u32,
    canvas_h: u32,
    alpha_thresh: u8,
) -> Vec<u8> {
    let mut out = vec![0u8; (canvas_w as usize) * (canvas_h as usize) * 4];
    if w == 0 || h == 0 || canvas_w == 0 || canvas_h == 0 || rgba.len() < (w as usize) * (h as usize) * 4 {
        return out;
    }
    let Some((x0, y0, x1, y1)) = alpha_bbox(rgba, w, h, alpha_thresh) else {
        return out;
    };
    let cw = (x1 - x0 + 1).max(1) as f32;
    let ch = (y1 - y0 + 1).max(1) as f32;
    let sc = (0.5 * (target_w as f32 / cw + target_h as f32 / ch)).max(1e-4);
    let inv_sc = 1.0 / sc;
    let nw = (cw * sc).round().max(1.0) as u32;
    let nh = (ch * sc).round().max(1.0) as u32;
    let dst_x0 = (canvas_w as i32 - nw as i32) / 2;
    let dst_y0 = (canvas_h as i32 - nh as i32) / 2;
    let wi = w as usize;
    let cwi = canvas_w as usize;
    let max_sx = (w - 1) as f32;
    let max_sy = (h - 1) as f32;

    // 预计算水平有效采样表，避免每行重复计算
    let mut x_lut = Vec::with_capacity(nw as usize);
    for dx in 0..nw {
        let ox = dst_x0 + dx as i32;
        if ox < 0 || ox >= canvas_w as i32 {
            continue;
        }
        let fx = x0 as f32 + (dx as f32 + 0.5) * inv_sc - 0.5;
        let sx0 = fx.floor().clamp(0.0, max_sx) as usize;
        let sx1 = (sx0 + 1).min(wi - 1);
        let tx = (fx - sx0 as f32).clamp(0.0, 1.0);
        x_lut.push((ox as usize * 4, sx0 * 4, sx1 * 4, tx, 1.0 - tx));
    }

    for dy in 0..nh {
        let oy = dst_y0 + dy as i32;
        if oy < 0 || oy >= canvas_h as i32 {
            continue;
        }
        let fy = y0 as f32 + (dy as f32 + 0.5) * inv_sc - 0.5;
        let sy0 = fy.floor().clamp(0.0, max_sy) as usize;
        let sy1 = (sy0 + 1).min((h - 1) as usize);
        let ty = (fy - sy0 as f32).clamp(0.0, 1.0);
        let inv_ty = 1.0 - ty;
        let row0 = sy0 * wi * 4;
        let row1 = sy1 * wi * 4;
        let dst_row = (oy as usize) * cwi * 4;

        for &(ox_off, sx0_off, sx1_off, tx, inv_tx) in &x_lut {
            let i00 = row0 + sx0_off;
            let i10 = row0 + sx1_off;
            let i01 = row1 + sx0_off;
            let i11 = row1 + sx1_off;
            let a00 = rgba[i00 + 3] as f32 * (inv_tx * inv_ty);
            let a10 = rgba[i10 + 3] as f32 * (tx * inv_ty);
            let a01 = rgba[i01 + 3] as f32 * (inv_tx * ty);
            let a11 = rgba[i11 + 3] as f32 * (tx * ty);
            let a_sum = a00 + a10 + a01 + a11;
            if a_sum <= 0.25 {
                continue;
            }
            // 预乘 Alpha 双线性插值，避免透明赛璐璐缩放产生黑边
            let inv_a = 1.0 / a_sum;
            let di = dst_row + ox_off;
            for c in 0..3 {
                let pm = rgba[i00 + c] as f32 * a00
                    + rgba[i10 + c] as f32 * a10
                    + rgba[i01 + c] as f32 * a01
                    + rgba[i11 + c] as f32 * a11;
                out[di + c] = (pm * inv_a).round().clamp(0.0, 255.0) as u8;
            }
            out[di + 3] = a_sum.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// 生成 `#FF00FF` 品红底全量验洞/去白边 QA 拼图，返回 `(sheet_w, sheet_h, rgba)`。
pub fn render_magenta_qa_sheet(
    cels: &[(u32, u32, &[u8])],
    cols: u32,
    cell_px: u32,
) -> (u32, u32, Vec<u8>) {
    if cels.is_empty() || cols == 0 || cell_px == 0 {
        return (0, 0, Vec::new());
    }
    let rows = (cels.len() as u32).div_ceil(cols);
    let sw = cols * cell_px;
    let sh = rows * cell_px;
    let mut out = vec![0u8; (sw * sh * 4) as usize];
    // Fill solid #FF00FF magenta
    for px in out.chunks_exact_mut(4) {
        px[0] = 255;
        px[1] = 0;
        px[2] = 255;
        px[3] = 255;
    }
    let pad = 2u32.min(cell_px / 8);
    let inner = cell_px.saturating_sub(pad * 2).max(1);
    for (idx, &(cw, ch, rgba)) in cels.iter().enumerate() {
        if cw == 0 || ch == 0 || rgba.len() < (cw as usize) * (ch as usize) * 4 {
            continue;
        }
        let r = idx as u32 / cols;
        let c = idx as u32 % cols;
        // 等比居中缩放，避免非正方形赛璐璐在品红 QA 拼图中被拉伸变形
        let fit = (inner as f32 / cw as f32).min(inner as f32 / ch as f32);
        let draw_w = ((cw as f32 * fit).round() as u32).clamp(1, inner);
        let draw_h = ((ch as f32 * fit).round() as u32).clamp(1, inner);
        let ox0 = c * cell_px + pad + (inner - draw_w) / 2;
        let oy0 = r * cell_px + pad + (inner - draw_h) / 2;
        let sx_step = cw as f32 / draw_w as f32;
        let sy_step = ch as f32 / draw_h as f32;
        for y in 0..draw_h {
            let sy = (y as f32 * sy_step).floor().clamp(0.0, (ch - 1) as f32) as u32;
            let src_row = (sy * cw) as usize * 4;
            let dst_row = ((oy0 + y) * sw) as usize * 4;
            for x in 0..draw_w {
                let sx = (x as f32 * sx_step).floor().clamp(0.0, (cw - 1) as f32) as u32;
                let si = src_row + (sx as usize) * 4;
                let sa = rgba[si + 3];
                if sa == 0 {
                    continue;
                }
                let a = sa as f32 * (1.0 / 255.0);
                let inv_a = 1.0 - a;
                let di = dst_row + ((ox0 + x) as usize) * 4;
                out[di] = (rgba[si] as f32 * a + 255.0 * inv_a).round().clamp(0.0, 255.0) as u8;
                out[di + 1] = (rgba[si + 1] as f32 * a).round().clamp(0.0, 255.0) as u8;
                out[di + 2] = (rgba[si + 2] as f32 * a + 255.0 * inv_a).round().clamp(0.0, 255.0) as u8;
                out[di + 3] = 255;
            }
        }
    }
    (sw, sh, out)
}

/// 计算两帧同尺寸赛璐珞的剪影交并比（Silhouette IoU，`0.0..=1.0`），用于自动识别不适合 `Loop`/`PingPong` 的大跨度跳帧。
pub fn silhouette_iou(a: &[u8], b: &[u8], w: u32, h: u32, alpha_thresh: u8) -> f32 {
    let n = (w as usize) * (h as usize);
    let mut inter = 0u64;
    let mut union = 0u64;
    for i in 0..n {
        let ai = i * 4 + 3;
        let oa = ai < a.len() && a[ai] > alpha_thresh;
        let ob = ai < b.len() && b[ai] > alpha_thresh;
        if oa && ob {
            inter += 1;
        }
        if oa || ob {
            union += 1;
        }
    }
    if union == 0 {
        1.0
    } else {
        inter as f32 / union as f32
    }
}

/// 自动静态/像素级律表体检（Linter）：
/// 1. 检出 `PingPong` / `Loop` 节拍内剪影 IoU 低于 `min_loop_iou` 的鬼畜大跳帧（如站↔蹲、举枪↔竖拇指）；
/// 2. 检出相邻 `Once` 节拍在同序列上的非预期倒退重复（如开火后再退回开火帧形成“二次开火”）；
/// 3. 检出跨序列切换（如 `portal_bloom` → `portal_vortex`）首尾包围盒高度突变超过 `max_height_jump_ratio`。
pub fn audit_beat_continuity(
    manifest: &CelLibraryManifest,
    beats: &[CelExposureBeat],
    loaded_frames: &std::collections::BTreeMap<String, Vec<(u32, u32, Vec<u8>)>>,
    min_loop_iou: f32,
    max_height_jump_ratio: f32,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for b in beats {
        let Some(seq) = manifest.get(&b.clip_id) else {
            warnings.push(format!("beat references unknown clip '{}'", b.clip_id));
            continue;
        };
        if seq.is_empty() {
            continue;
        }
        let max_i = seq.len() - 1;
        let sf = b.start_frame.unwrap_or(0).min(max_i);
        let ef = b.end_frame.unwrap_or(max_i).min(max_i);
        if matches!(b.mode, CelPlaybackMode::Loop | CelPlaybackMode::PingPong) && ef > sf {
            if let Some(frames) = loaded_frames.get(&b.clip_id) {
                for idx in sf..ef {
                    if let (Some((wa, ha, pa)), Some((wb, hb, pb))) = (frames.get(idx), frames.get(idx + 1)) {
                        if wa == wb && ha == hb {
                            let iou = silhouette_iou(pa, pb, *wa, *ha, 32);
                            if iou < min_loop_iou {
                                warnings.push(format!(
                                    "strobe risk in {:?} beat '{}' [{}..={}] at {}<->{}: silhouette IoU={:.2} < {:.2}",
                                    b.mode, b.clip_id, sf, ef, idx, idx + 1, iou, min_loop_iou
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    for pair in beats.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        let Some(sa) = manifest.get(&a.clip_id) else { continue };
        let Some(sb) = manifest.get(&b.clip_id) else { continue };
        if sa.is_empty() || sb.is_empty() { continue; }
        let a_end = a.end_frame.unwrap_or(sa.len() - 1).min(sa.len() - 1);
        let b_start = b.start_frame.unwrap_or(0).min(sb.len() - 1);
        if a.clip_id == b.clip_id && matches!(a.mode, CelPlaybackMode::Once) && b_start < a_end {
            warnings.push(format!(
                "backward regression on '{}' from frame {} -> {} at t={:.2}s",
                a.clip_id, a_end, b_start, b.start_sec
            ));
        } else if a.clip_id != b.clip_id {
            if let (Some(fa), Some(fb)) = (loaded_frames.get(&a.clip_id), loaded_frames.get(&b.clip_id)) {
                if let (Some((wa, ha, pa)), Some((wb, hb, pb))) = (fa.get(a_end), fb.get(b_start)) {
                    let bba = alpha_bbox(pa, *wa, *ha, 32);
                    let bbb = alpha_bbox(pb, *wb, *hb, 32);
                    if let (Some((_, ay0, _, ay1)), Some((_, by0, _, by1))) = (bba, bbb) {
                        let ah = (ay1 - ay0 + 1).max(1) as f32;
                        let bh = (by1 - by0 + 1).max(1) as f32;
                        let diff = ((bh - ah).abs() / ah).max(0.0);
                        if diff > max_height_jump_ratio {
                            warnings.push(format!(
                                "cross-clip height pop '{}' [{}] ({}px) -> '{}' [{}] ({}px): {:.1}% > {:.1}%",
                                a.clip_id, a_end, ah as u32, b.clip_id, b_start, bh as u32, diff * 100.0, max_height_jump_ratio * 100.0
                            ));
                        }
                    }
                }
            }
        }
    }
    warnings
}

/// 防止“人为拉长时长/PPT 式死停”：检查律表内是否有**单帧静止节拍停留超过 `max_hold_sec`**。
/// 返回所有超限节拍告警，在长片渲染前强制暴露内容密度不足问题。
pub fn audit_max_hold_duration(beats: &[CelExposureBeat], max_hold_sec: f32) -> Vec<String> {
    let mut warnings = Vec::new();
    for (i, b) in beats.iter().enumerate() {
        let dur = (b.end_sec - b.start_sec).max(0.0);
        let single_frame = b.start_frame.is_some() && b.start_frame == b.end_frame;
        if single_frame && dur > max_hold_sec {
            warnings.push(format!(
                "static hold beat #{i} '{}' [{}] lasts {:.2}s > {:.2}s max ({:.2}..{:.2}s)",
                b.clip_id,
                b.start_frame.unwrap_or(0),
                dur,
                max_hold_sec,
                b.start_sec,
                b.end_sec
            ));
        }
    }
    warnings
}

/// 一维阻尼弹簧物理引擎（临界/欠阻尼二次运动）：
/// 用于角色点头/衣摆跟随、后坐力回弹与镜头惯性推拉，彻底替代生硬的正弦波或线性插值。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpringDamper1D {
    pub value: f32,
    pub velocity: f32,
    /// 弹性刚度（典型 60.0..240.0，越大响应越快）。
    pub stiffness: f32,
    /// 阻尼系数（典型 10.0..28.0，略小于 `2*sqrt(stiffness)` 可产生自然过冲回弹）。
    pub damping: f32,
}

impl SpringDamper1D {
    pub fn new(initial: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            stiffness: stiffness.max(1.0),
            damping: damping.max(0.1),
        }
    }

    /// 推进一个时间步长 `dt`（秒），返回更新后的值。
    pub fn step(&mut self, target: f32, dt: f32) -> f32 {
        let dt = dt.clamp(0.0, 0.05);
        let force = (target - self.value) * self.stiffness - self.velocity * self.damping;
        self.velocity += force * dt;
        self.value += self.velocity * dt;
        self.value
    }

    /// 施加瞬时冲量（如开火后坐力、落地冲击）。
    pub fn impulse(&mut self, delta_v: f32) {
        self.velocity += delta_v;
    }
}

/// 带阻尼惯性与冲量震屏的电影级 2D 弹簧机位（`cx`, `cy`, `zoom`, `shake`）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraSpringRig {
    pub cx: SpringDamper1D,
    pub cy: SpringDamper1D,
    pub zoom: SpringDamper1D,
    pub shake_amp: f32,
    pub shake_decay: f32,
}

impl CameraSpringRig {
    pub fn new(cx: f32, cy: f32, zoom: f32) -> Self {
        Self {
            cx: SpringDamper1D::new(cx, 55.0, 13.5),
            cy: SpringDamper1D::new(cy, 55.0, 13.5),
            zoom: SpringDamper1D::new(zoom, 48.0, 13.0),
            shake_amp: 0.0,
            shake_decay: 4.5,
        }
    }

    /// 硬切机位（瞬间跳转不拖泥带水，适合广播级正反打切镜）。
    pub fn snap(&mut self, cx: f32, cy: f32, zoom: f32) {
        self.cx.value = cx;
        self.cx.velocity = 0.0;
        self.cy.value = cy;
        self.cy.velocity = 0.0;
        self.zoom.value = zoom;
        self.zoom.velocity = 0.0;
    }

    /// 施加爆炸/开枪震屏冲量。
    pub fn trigger_shake(&mut self, amplitude_px: f32) {
        self.shake_amp = self.shake_amp.max(amplitude_px.max(0.0));
    }

    /// 按 `dt` 推进弹簧机位并返回 `(cx, cy, zoom, shake_x, shake_y)`。
    pub fn step(&mut self, target_cx: f32, target_cy: f32, target_zoom: f32, dt: f32, frame_idx: u32) -> (f32, f32, f32, f32, f32) {
        let cx = self.cx.step(target_cx, dt);
        let cy = self.cy.step(target_cy, dt);
        let zoom = self.zoom.step(target_zoom, dt).max(1.0);
        let sx = (frame_idx as f32 * 4.7).sin() * self.shake_amp;
        let sy = (frame_idx as f32 * 5.9).cos() * self.shake_amp;
        self.shake_amp *= (-self.shake_decay * dt.max(0.0)).exp();
        if self.shake_amp < 0.05 {
            self.shake_amp = 0.0;
        }
        (cx, cy, zoom, sx, sy)
    }
}

/// 影视 180° 轴线与视线对焦法则：根据角色位置 `actor_x`、注视目标 `look_target_x` 与原画默认朝向，
/// 自动计算是否需要 `flip_x`，彻底杜绝“背对着对方对空气说话”。
#[inline]
pub fn compute_eye_line_flip_x(actor_x: f32, look_target_x: f32, sprite_faces_right: bool) -> bool {
    let target_is_right = look_target_x >= actor_x;
    target_is_right != sprite_faces_right
}

/// 广播级多机位分镜语法类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BroadcastShotKind {
    /// 双人面对面中/全景（自动应用 180° 视线对焦）。
    TwoShotFacing,
    /// 过肩正反打（前景虚化听者肩背，中景清晰拍说话者）。
    OverTheShoulder,
    /// 浅景深大头口型特写。
    ReactionCloseUp,
    /// 低角度压迫感推镜（怪兽/危机揭示）。
    LowAngleThreat,
}

/// 全景/中景通用“肤色擦除 + 独立口型叠加”工具：
/// 在已渲染的画面缓冲上，先用角色肤色柔和覆盖原画嘴部区域，再绘制实时 `Viseme` 音素口型，
/// 彻底解决“全景说话不张嘴”和“原嘴未擦导致双嘴穿帮”两大顽疾。
#[allow(clippy::too_many_arguments)]
pub fn composite_wide_shot_mouth_patch(
    buf: &mut [u8],
    w: u32,
    h: u32,
    mouth_x: f32,
    mouth_y: f32,
    scale: f32,
    viseme: crate::Viseme,
    skin_rgb: [u8; 3],
    ink_rgba: [u8; 4],
    is_rick: bool,
) {
    // Only erase & paint over when mouth is actively open (keeps pristine hand-drawn closed expression at rest!)
    if matches!(viseme, crate::Viseme::Closed) {
        return;
    }
    let mut cb = crate::CelDrawBuf { w, h, px: buf };
    let erx = 13.5 * scale;
    let ery = 7.5 * scale;
    cb.fill_ellipse(
        mouth_x,
        mouth_y,
        erx,
        ery,
        [skin_rgb[0], skin_rgb[1], skin_rgb[2], 255],
        None,
    );
    crate::draw_viseme_mouth(&mut cb, mouth_x, mouth_y, scale * 0.72, viseme, ink_rgba, is_rick);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest() -> CelLibraryManifest {
        let mut m = CelLibraryManifest::new("rm_garage_64", "/tmp/rm_64");
        m.register(CelSequenceEntry {
            id: "rick_action".into(),
            category: "character".into(),
            character: Some("rick".into()),
            description: "16-frame raise-charge-fire-recoil-recover".into(),
            frame_paths: (0..16).map(|i| format!("rick_{i:02}.png")).collect(),
            native_fps: 12.0,
            default_hold_frames: 2,
            default_mode: CelPlaybackMode::Once,
            pivot_x: 0.5,
            pivot_y: 1.0,
            tags: vec!["rick".into(), "portal_gun".into()],
            sockets: vec![CelSocket::new("muzzle", 0.75, 0.35).with_frame(8, 0.85, 0.32)],
        });
        m.register(CelSequenceEntry {
            id: "portal_vortex".into(),
            category: "portal".into(),
            character: None,
            description: "16-frame seamless swirling vortex".into(),
            frame_paths: (0..16).map(|i| format!("portal_vortex_{i:02}.png")).collect(),
            native_fps: 12.0,
            default_hold_frames: 2,
            default_mode: CelPlaybackMode::Loop,
            pivot_x: 0.5,
            pivot_y: 1.0,
            tags: vec!["vfx".into(), "loop".into()],
            sockets: Vec::new(),
        });
        m
    }

    #[test]
    fn once_mode_holds_last_frame_and_marks_finished() {
        // 24fps, on-2s (hold=2): step advances every 2 frames (1/12s).
        let f0 = resolve_clip_frame("c", 4, 0.0, 24, 2, CelPlaybackMode::Once, 1.0, false, false, 0).unwrap();
        let f1 = resolve_clip_frame("c", 4, 1.0 / 24.0, 24, 2, CelPlaybackMode::Once, 1.0, false, false, 0).unwrap();
        let f2 = resolve_clip_frame("c", 4, 2.0 / 24.0, 24, 2, CelPlaybackMode::Once, 1.0, false, false, 0).unwrap();
        let f_end = resolve_clip_frame("c", 4, 1.0, 24, 2, CelPlaybackMode::Once, 1.0, false, false, 0).unwrap();
        assert_eq!(f0.frame_index, 0);
        assert_eq!(f1.frame_index, 0);
        assert_eq!(f2.frame_index, 1);
        assert!(!f2.is_finished);
        assert_eq!(f_end.frame_index, 3);
        assert!(f_end.is_finished);
    }

    #[test]
    fn loop_mode_wraps_on_threes() {
        // 24fps, on-3s (hold=3): 0..2 -> 0, 3..5 -> 1, 6..8 -> 2, 9..11 -> 3, 12..14 -> 0
        let seq: Vec<usize> = [0, 2, 3, 5, 6, 9, 12, 15]
            .iter()
            .map(|&fr| {
                resolve_clip_frame(
                    "v",
                    4,
                    fr as f32 / 24.0,
                    24,
                    3,
                    CelPlaybackMode::Loop,
                    1.0,
                    false,
                    false,
                    0,
                )
                .unwrap()
                .frame_index
            })
            .collect();
        assert_eq!(seq, vec![0, 0, 1, 1, 2, 3, 0, 1]);
    }

    #[test]
    fn ping_pong_mode_bounces_smoothly() {
        // 4 frames -> period = 6: 0, 1, 2, 3, 2, 1, 0, 1
        let seq: Vec<usize> = (0..8)
            .map(|step| {
                resolve_clip_frame(
                    "pp",
                    4,
                    step as f32 / 24.0,
                    24,
                    1,
                    CelPlaybackMode::PingPong,
                    1.0,
                    false,
                    false,
                    0,
                )
                .unwrap()
                .frame_index
            })
            .collect();
        assert_eq!(seq, vec![0, 1, 2, 3, 2, 1, 0, 1]);
    }

    #[test]
    fn reverse_and_flip_x_apply_correctly() {
        let f0 = resolve_clip_frame(
            "r",
            4,
            0.0,
            24,
            1,
            CelPlaybackMode::Once,
            1.0,
            true,
            true,
            0,
        )
        .unwrap();
        let f_end = resolve_clip_frame(
            "r",
            4,
            1.0,
            24,
            1,
            CelPlaybackMode::Once,
            1.0,
            true,
            true,
            0,
        )
        .unwrap();
        assert_eq!(f0.frame_index, 3);
        assert!(f0.flip_x);
        assert!(!f0.is_finished);
        assert_eq!(f_end.frame_index, 0);
        assert!(f_end.flip_x);
        assert!(f_end.is_finished);
    }

    #[test]
    fn zero_frames_returns_none() {
        assert!(resolve_clip_frame("empty", 0, 0.5, 24, 2, CelPlaybackMode::Loop, 1.0, false, false, 0).is_none());
    }

    #[test]
    fn manifest_timesheet_and_subrange_slice() {
        let manifest = sample_manifest();
        let beats = vec![
            CelExposureBeat {
                clip_id: "rick_action".into(),
                start_sec: 0.0,
                end_sec: 1.0,
                hold_frames: 2,
                mode: CelPlaybackMode::Once,
                speed: 1.0,
                reverse: false,
                flip_x: false,
                frame_offset: 0,
                start_frame: Some(4),
                end_frame: Some(9),
            },
            CelExposureBeat {
                clip_id: "portal_vortex".into(),
                start_sec: 1.0,
                end_sec: 3.0,
                hold_frames: 2,
                mode: CelPlaybackMode::Loop,
                speed: 1.0,
                reverse: false,
                flip_x: true,
                frame_offset: 0,
                start_frame: None,
                end_frame: None,
            },
        ];

        // At t=0.0 -> subrange start 4
        let a = manifest.evaluate_timesheet(&beats, 0.0, 24).unwrap();
        assert_eq!(a.clip_id, "rick_action");
        assert_eq!(a.frame_index, 4);
        assert!(!a.flip_x);

        // At t=0.5 (12 frames, step 6 >= sub_len 6) -> clamped to subrange end 9
        let b = manifest.evaluate_timesheet(&beats, 0.5, 24).unwrap();
        assert_eq!(b.frame_index, 9);
        assert!(b.is_finished);

        // At t=1.0 -> switches to portal_vortex with flip_x=true
        let c = manifest.evaluate_timesheet(&beats, 1.0, 24).unwrap();
        assert_eq!(c.clip_id, "portal_vortex");
        assert_eq!(c.frame_index, 0);
        assert!(c.flip_x);
    }

    #[test]
    fn manifest_roundtrip_json() {
        let manifest = sample_manifest();
        let tmp = std::env::temp_dir().join("yanshi_cel_library_ut.json");
        manifest.save_json(&tmp).unwrap();
        let loaded = CelLibraryManifest::load_json(&tmp).unwrap();
        assert_eq!(manifest, loaded);
        assert_eq!(loaded.find_by_tag("portal_gun").len(), 1);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn bbox_normalize_and_magenta_qa_sheet() {
        let mut src = vec![0u8; (16 * 16 * 4) as usize];
        for y in 4..12 {
            for x in 6..10 {
                let i = ((y * 16 + x) * 4) as usize;
                src[i] = 40;
                src[i + 1] = 220;
                src[i + 2] = 60;
                src[i + 3] = 255;
            }
        }
        assert_eq!(alpha_bbox(&src, 16, 16, 32), Some((6, 4, 9, 11)));
        let norm = normalize_cel_to_bbox(&src, 16, 16, 8, 16, 24, 24, 32);
        let nbb = alpha_bbox(&norm, 24, 24, 32).unwrap();
        let nh = nbb.3 - nbb.1 + 1;
        assert!((14..=18).contains(&nh), "normalized height={nh}");

        let (sw, sh, qa) = render_magenta_qa_sheet(&[(16, 16, &src)], 2, 16);
        assert_eq!((sw, sh), (32, 16));
        // Background corner pixel must be pure magenta #FF00FF
        assert_eq!(&qa[0..4], &[255, 0, 255, 255]);
    }

    #[test]
    fn socket_world_pos_handles_override_and_flip_x() {
        let m = sample_manifest();
        let entry = m.get("rick_action").unwrap();
        let p_norm = entry.resolve_socket("muzzle", 8, 512, 512, 1000.0, 900.0, 1.0, false).unwrap();
        let p_flip = entry.resolve_socket("muzzle", 8, 512, 512, 1000.0, 900.0, 1.0, true).unwrap();
        // override u=0.85 -> (0.85 - 0.5) * 512 = +179.2; flipped u=0.15 -> -179.2
        assert!((p_norm[0] - (1000.0 + 0.35 * 512.0)).abs() < 0.01);
        assert!((p_flip[0] - (1000.0 - 0.35 * 512.0)).abs() < 0.01);
        assert!((p_norm[1] - p_flip[1]).abs() < 0.01);
        assert!(entry.resolve_socket("nonexistent", 0, 512, 512, 0.0, 0.0, 1.0, false).is_none());
    }

    #[test]
    fn validate_files_reports_missing_and_empty_sequences() {
        let mut m = CelLibraryManifest::new("broken", "/nonexistent_yanshi_dir");
        m.register(CelSequenceEntry {
            id: "empty".into(),
            category: "fx".into(),
            character: None,
            description: String::new(),
            frame_paths: Vec::new(),
            native_fps: 12.0,
            default_hold_frames: 2,
            default_mode: CelPlaybackMode::Once,
            pivot_x: 0.5,
            pivot_y: 1.0,
            tags: Vec::new(),
            sockets: Vec::new(),
        });
        m.register(CelSequenceEntry {
            id: "missing_png".into(),
            category: "fx".into(),
            character: None,
            description: String::new(),
            frame_paths: vec!["nope_00.png".into()],
            native_fps: 12.0,
            default_hold_frames: 2,
            default_mode: CelPlaybackMode::Once,
            pivot_x: 0.5,
            pivot_y: 1.0,
            tags: Vec::new(),
            sockets: Vec::new(),
        });
        let issues = m.validate_files();
        assert_eq!(issues.len(), 2);
        assert!(issues[0].contains("zero frames"));
        assert!(issues[1].contains("missing frame"));
    }

    #[test]
    fn audit_catches_strobe_loop_and_backward_regression() {
        let mut m = CelLibraryManifest::new("lint_test", "/tmp");
        m.register(CelSequenceEntry {
            id: "actor".into(),
            category: "character".into(),
            character: Some("rick".into()),
            description: String::new(),
            frame_paths: (0..4).map(|i| format!("a_{i}.png")).collect(),
            native_fps: 12.0,
            default_hold_frames: 2,
            default_mode: CelPlaybackMode::Once,
            pivot_x: 0.5,
            pivot_y: 1.0,
            tags: Vec::new(),
            sockets: Vec::new(),
        });
        let make_rect = |x0: usize, x1: usize| {
            let mut px = vec![0u8; 16 * 16 * 4];
            for y in 2..14 {
                for x in x0..x1 {
                    px[(y * 16 + x) * 4 + 3] = 255;
                }
            }
            (16u32, 16u32, px)
        };
        let mut loaded = std::collections::BTreeMap::new();
        loaded.insert("actor".to_string(), vec![
            make_rect(0, 6),   // 0
            make_rect(10, 16), // 1 (IoU = 0.0 -> strobe!)
            make_rect(10, 16), // 2
            make_rect(10, 16), // 3
        ]);
        let beats = vec![
            CelExposureBeat {
                clip_id: "actor".into(),
                start_sec: 0.0,
                end_sec: 1.0,
                hold_frames: 2,
                mode: CelPlaybackMode::PingPong,
                speed: 1.0,
                reverse: false,
                flip_x: false,
                frame_offset: 0,
                start_frame: Some(0),
                end_frame: Some(1),
            },
            CelExposureBeat {
                clip_id: "actor".into(),
                start_sec: 1.0,
                end_sec: 2.0,
                hold_frames: 2,
                mode: CelPlaybackMode::Once,
                speed: 1.0,
                reverse: false,
                flip_x: false,
                frame_offset: 0,
                start_frame: Some(2),
                end_frame: Some(3),
            },
            CelExposureBeat {
                clip_id: "actor".into(),
                start_sec: 2.0,
                end_sec: 3.0,
                hold_frames: 2,
                mode: CelPlaybackMode::Once,
                speed: 1.0,
                reverse: false,
                flip_x: false,
                frame_offset: 0,
                start_frame: Some(1), // backward regression from 3 -> 1!
                end_frame: Some(2),
            },
        ];
        let warnings = audit_beat_continuity(&m, &beats, &loaded, 0.72, 0.15);
        assert!(warnings.iter().any(|w| w.contains("strobe risk")), "warnings={warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("backward regression")), "warnings={warnings:?}");
    }

    #[test]
    fn audit_max_hold_duration_flags_stretched_beats() {
        let beats = vec![
            CelExposureBeat {
                clip_id: "rick_talk".into(),
                start_sec: 0.0,
                end_sec: 1.5,
                hold_frames: 2,
                mode: CelPlaybackMode::Once,
                speed: 1.0,
                reverse: false,
                flip_x: false,
                frame_offset: 0,
                start_frame: Some(1),
                end_frame: Some(1),
            },
            CelExposureBeat {
                clip_id: "rick_talk".into(),
                start_sec: 1.5,
                end_sec: 6.0, // 4.5s static hold -> MUST warn!
                hold_frames: 2,
                mode: CelPlaybackMode::Once,
                speed: 1.0,
                reverse: false,
                flip_x: false,
                frame_offset: 0,
                start_frame: Some(2),
                end_frame: Some(2),
            },
        ];
        let w = audit_max_hold_duration(&beats, 2.5);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("4.50s"));
    }

    #[test]
    fn spring_damper_and_eye_line_staging_work() {
        let mut cam = CameraSpringRig::new(960.0, 540.0, 1.0);
        cam.trigger_shake(12.0);
        let mut last_cx = 960.0;
        for f in 0..30 {
            let (cx, _cy, zoom, _sx, _sy) = cam.step(1200.0, 540.0, 1.25, 1.0 / 24.0, f);
            last_cx = cx;
            assert!(zoom >= 1.0);
        }
        assert!((last_cx - 1200.0).abs() < 20.0, "spring should converge near target, got {last_cx}");
        assert!(cam.shake_amp < 2.0, "shake should decay cleanly");

        // Rick at x=1020 looking left at Morty x=620 with right-facing sprite -> MUST flip_x=true!
        assert!(compute_eye_line_flip_x(1020.0, 620.0, true));
        // Rick at x=1020 looking right at Portal x=1545 -> flip_x=false!
        assert!(!compute_eye_line_flip_x(1020.0, 1545.0, true));
    }
}
