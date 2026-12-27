//! 日系动画 PV / MV 导演工具箱（BeatGrid 节拍对齐、2.5D 眨眼/发丝物理网格、电影运镜与景深预设）。

use serde::{Deserialize, Serialize};

use crate::camera::Camera2D;
use crate::keyframe::{AnimTrack, Easing, Keyframe, Transform2D};
use crate::timeline::TimelineMarker;
use crate::warp_and_vfx::{MeshWarp, MeshWarpKeyframe};

/// 音乐节拍网格（用于 BPM 踩点剪辑、镜头时长换算与时间轴节拍标记生成）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BeatGrid {
    /// 每分钟节拍数（常见日系 PV：96..150 BPM）。
    pub bpm: f32,
    /// 首拍偏移时间（秒，默认 0.0）。
    #[serde(default)]
    pub offset_sec: f32,
    /// 每小节拍数（默认 4 拍）。
    #[serde(default = "default_beats_per_bar")]
    pub beats_per_bar: u32,
}

fn default_beats_per_bar() -> u32 {
    4
}

impl Default for BeatGrid {
    fn default() -> Self {
        Self {
            bpm: 120.0,
            offset_sec: 0.0,
            beats_per_bar: 4,
        }
    }
}

impl BeatGrid {
    #[must_use]
    pub fn new(bpm: f32, offset_sec: f32, beats_per_bar: u32) -> Self {
        Self {
            bpm: bpm.clamp(30.0, 300.0),
            offset_sec,
            beats_per_bar: beats_per_bar.max(1),
        }
    }

    /// 单拍持续秒数。
    #[must_use]
    pub fn beat_sec(&self) -> f32 {
        60.0 / self.bpm.clamp(30.0, 300.0)
    }

    /// 将第 `beat` 拍（0 起始，支持小数拍如 0.5 / 1.5）换算为帧号。
    #[must_use]
    pub fn beat_to_frame(&self, beat: f32, fps: u32) -> f32 {
        let t = self.offset_sec + beat * self.beat_sec();
        (t * fps.max(1) as f32).max(0.0)
    }

    /// 将第 `bar` 小节（0 起始）换算为帧号。
    #[must_use]
    pub fn bar_to_frame(&self, bar: f32, fps: u32) -> f32 {
        self.beat_to_frame(bar * self.beats_per_bar.max(1) as f32, fps)
    }

    /// 指定拍数对应的整数帧时长（至少 1 帧）。
    #[must_use]
    pub fn beats_to_frames(&self, beats: f32, fps: u32) -> u32 {
        (beats.max(0.0) * self.beat_sec() * fps.max(1) as f32)
            .round()
            .max(1.0) as u32
    }

    /// 将任意帧号吸附到最近的 `subdivision` 分拍（例如 `1.0` 吸附整拍，`0.5` 吸附半拍）。
    #[must_use]
    pub fn snap_frame(&self, frame: f32, fps: u32, subdivision: f32) -> f32 {
        let sub = subdivision.clamp(0.125, 4.0);
        let t = frame / fps.max(1) as f32;
        let beats = (t - self.offset_sec) / self.beat_sec();
        let snapped_beat = (beats / sub).round() * sub;
        self.beat_to_frame(snapped_beat, fps)
    }

    /// 自动生成覆盖整段动画的节拍时间轴标记（每小节首拍标注 `Bar N`）。
    #[must_use]
    pub fn generate_markers(&self, total_frames: u32, fps: u32) -> Vec<TimelineMarker> {
        let mut out = Vec::new();
        let bpb = self.beats_per_bar.max(1);
        let mut beat = 0u32;
        loop {
            let f = self.beat_to_frame(beat as f32, fps).round() as u32;
            if f >= total_frames {
                break;
            }
            let bar = beat / bpb + 1;
            let in_bar = beat % bpb + 1;
            let label = if in_bar == 1 {
                format!("Bar {bar}")
            } else {
                format!("Beat {bar}.{in_bar}")
            };
            out.push(TimelineMarker {
                frame: f,
                label,
                kind: if in_bar == 1 {
                    "bar".to_string()
                } else {
                    "beat".to_string()
                },
            });
            beat += 1;
            if beat > 4096 {
                break;
            }
        }
        out
    }
}

/// 电影级动画 PV 镜头运动与景深预设。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PvCameraPreset {
    /// 缓慢推进特写（情感/人物定格镜）。
    SlowPushIn { start_zoom: f32, end_zoom: f32 },
    /// 荷兰角倾斜漂移（张力/街头酷感镜，如参考视频斜构图）。
    DutchTiltDrift { start_deg: f32, end_deg: f32, pan_x: f32, zoom: f32 },
    /// 节拍冲击推进（前 25% 疾速推进后微缓稳住）。
    WhipZoomBeat { start_zoom: f32, peak_zoom: f32, settle_zoom: f32 },
    /// 景深变焦拉焦（Rack Focus：焦点从背景平滑拉到前景人物，再微推）。
    RackFocusPull {
        start_focus: f32,
        end_focus: f32,
        dof_strength: f32,
        start_zoom: f32,
        end_zoom: f32,
    },
    /// 手持呼吸微晃（近景对话/眼神定格不死帧）。
    HandheldBreath { zoom: f32, amp_px: f32, rot_amp_deg: f32 },
}

/// 根据 PV 运镜预设直接构建 `Camera2D`。
#[must_use]
pub fn build_pv_camera(w: u32, h: u32, total_frames: u32, preset: PvCameraPreset) -> Camera2D {
    let mut cam = Camera2D::centered(w, h);
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let end_f = total_frames.saturating_sub(1).max(1) as f32;

    match preset {
        PvCameraPreset::SlowPushIn { start_zoom, end_zoom } => {
            cam.zoom = AnimTrack::from_keyframes(
                start_zoom,
                vec![
                    Keyframe { frame: 0.0, value: start_zoom, easing: Easing::EaseInOutQuad },
                    Keyframe { frame: end_f, value: end_zoom, easing: Easing::Linear },
                ],
            );
        }
        PvCameraPreset::DutchTiltDrift { start_deg, end_deg, pan_x, zoom } => {
            cam.zoom = AnimTrack::from_keyframes(
                zoom,
                vec![
                    Keyframe { frame: 0.0, value: zoom, easing: Easing::EaseInOutQuad },
                    Keyframe { frame: end_f, value: zoom * 1.04, easing: Easing::Linear },
                ],
            );
            cam.rotation_deg = AnimTrack::from_keyframes(
                start_deg,
                vec![
                    Keyframe { frame: 0.0, value: start_deg, easing: Easing::EaseInOutQuad },
                    Keyframe { frame: end_f, value: end_deg, easing: Easing::Linear },
                ],
            );
            cam.x = AnimTrack::from_keyframes(
                cx - pan_x * 0.5,
                vec![
                    Keyframe { frame: 0.0, value: cx - pan_x * 0.5, easing: Easing::EaseInOutQuad },
                    Keyframe { frame: end_f, value: cx + pan_x * 0.5, easing: Easing::Linear },
                ],
            );
        }
        PvCameraPreset::WhipZoomBeat { start_zoom, peak_zoom, settle_zoom } => {
            let hit = (end_f * 0.24).max(3.0);
            cam.zoom = AnimTrack::from_keyframes(
                start_zoom,
                vec![
                    Keyframe { frame: 0.0, value: start_zoom, easing: Easing::EaseOutCubic },
                    Keyframe { frame: hit, value: peak_zoom, easing: Easing::EaseInOutQuad },
                    Keyframe { frame: end_f, value: settle_zoom, easing: Easing::Linear },
                ],
            );
        }
        PvCameraPreset::RackFocusPull {
            start_focus,
            end_focus,
            dof_strength,
            start_zoom,
            end_zoom,
        } => {
            let pull_end = (end_f * 0.45).max(4.0);
            cam.focus_depth = AnimTrack::from_keyframes(
                start_focus,
                vec![
                    Keyframe { frame: 0.0, value: start_focus, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: pull_end, value: end_focus, easing: Easing::Linear },
                    Keyframe { frame: end_f, value: end_focus, easing: Easing::Linear },
                ],
            );
            cam.dof_strength = AnimTrack::constant(dof_strength.max(0.0));
            cam.zoom = AnimTrack::from_keyframes(
                start_zoom,
                vec![
                    Keyframe { frame: 0.0, value: start_zoom, easing: Easing::EaseInOutQuad },
                    Keyframe { frame: end_f, value: end_zoom, easing: Easing::Linear },
                ],
            );
        }
        PvCameraPreset::HandheldBreath { zoom, amp_px, rot_amp_deg } => {
            cam.zoom = AnimTrack::constant(zoom);
            let mut tx = AnimTrack::constant(cx);
            let mut ty = AnimTrack::constant(cy);
            let mut rot = AnimTrack::constant(0.0);
            let step = (total_frames / 8).clamp(3, 10) as usize;
            for f in (0..=total_frames as usize).step_by(step) {
                let t = f as f32 / end_f;
                let a1 = t * std::f32::consts::TAU * 1.0;
                let a2 = t * std::f32::consts::TAU * 1.5;
                tx.set_keyframe(f as f32, cx + a1.sin() * amp_px, Easing::EaseInOutQuad);
                ty.set_keyframe(f as f32, cy + a2.cos() * amp_px * 0.75, Easing::EaseInOutQuad);
                rot.set_keyframe(f as f32, a1.cos() * rot_amp_deg, Easing::EaseInOutQuad);
            }
            cam.x = tx;
            cam.y = ty;
            cam.rotation_deg = rot;
        }
    }
    cam
}

/// 生成自然非对称日系动画眨眼曲线（2 帧快闭、1 帧停顿、3 帧柔开），驱动闭合眼皮覆层的不透明度与纵向压合。
#[must_use]
pub fn build_anime_blink_track(
    blink_frames: &[f32],
    base_tx: f32,
    base_ty: f32,
    base_sx: f32,
    base_sy: f32,
) -> AnimTrack<Transform2D> {
    let base_open = Transform2D {
        tx: base_tx,
        ty: base_ty,
        sx: base_sx,
        sy: base_sy * 0.12,
        opacity: 0.0,
        ..Default::default()
    };
    let mut tr = AnimTrack::constant(base_open);
    tr.set_keyframe(0.0, base_open, Easing::Linear);
    for &bf in blink_frames {
        let start = (bf - 2.0).max(0.0);
        let closed = Transform2D {
            tx: base_tx,
            ty: base_ty,
            sx: base_sx,
            sy: base_sy,
            opacity: 1.0,
            ..Default::default()
        };
        tr.set_keyframe(start, base_open, Easing::EaseInQuad);
        tr.set_keyframe(bf, closed, Easing::Linear);
        tr.set_keyframe(bf + 1.0, closed, Easing::EaseOutQuad);
        tr.set_keyframe(bf + 4.0, base_open, Easing::Linear);
    }
    tr
}

/// 生成 2.5D 发丝/衣摆微风波动 `MeshWarp`（顶部锚定不动、中下部按相位滞后轻柔摆动，适合特写/半身立绘呼吸感）。
#[must_use]
pub fn build_hair_sway_mesh_warp(
    total_frames: u32,
    amp_x: f32,
    amp_y: f32,
    cycles: f32,
) -> MeshWarp {
    let cols = 3u32;
    let rows = 3u32;
    let mut keyframes = Vec::new();
    let step = (total_frames / 10).clamp(3, 8);
    let denom = total_frames.max(1) as f32;

    let mut f = 0u32;
    while f <= total_frames {
        let phase = (f as f32 / denom) * cycles.max(0.25) * std::f32::consts::TAU;
        let mut offsets = Vec::with_capacity(((cols + 1) * (rows + 1)) as usize);
        for r in 0..=rows {
            // 顶部发根/肩线权重 0，向下逐行增大，且带相位滞后呈现“波浪传递”
            let v = r as f32 / rows as f32;
            let weight = v * v;
            let row_phase = phase - v * 1.15;
            for c in 0..=cols {
                let u = c as f32 / cols as f32;
                let side_boost = 0.65 + 0.55 * (u - 0.5).abs() * 2.0;
                let dx = (row_phase + u * 0.45).sin() * amp_x * weight * side_boost;
                let dy = (row_phase * 2.0).cos() * amp_y * weight * 0.4;
                offsets.push([dx, dy]);
            }
        }
        keyframes.push(MeshWarpKeyframe {
            frame: f as f32,
            offsets,
            easing: Easing::EaseInOutQuad,
        });
        if f == total_frames {
            break;
        }
        f = (f + step).min(total_frames);
    }

    MeshWarp {
        cols,
        rows,
        keyframes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beat_grid_converts_and_snaps_accurately() {
        let grid = BeatGrid::new(120.0, 0.0, 4);
        assert!((grid.beat_to_frame(2.0, 24) - 24.0).abs() < 1e-3);
        assert!((grid.bar_to_frame(1.0, 24) - 48.0).abs() < 1e-3);
        assert_eq!(grid.beats_to_frames(4.0, 24), 48);
        assert!((grid.snap_frame(25.0, 24, 1.0) - 24.0).abs() < 1e-3);
        let markers = grid.generate_markers(96, 24);
        assert_eq!(markers.len(), 8);
        assert_eq!(markers[0].label, "Bar 1");
        assert_eq!(markers[4].label, "Bar 2");
    }

    #[test]
    fn pv_camera_rack_focus_and_hair_warp_produce_valid_motion() {
        let cam = build_pv_camera(
            1280,
            720,
            48,
            PvCameraPreset::RackFocusPull {
                start_focus: -1.0,
                end_focus: 0.0,
                dof_strength: 7.0,
                start_zoom: 1.0,
                end_zoom: 1.08,
            },
        );
        let s0 = cam.sample(0.0);
        let s_end = cam.sample(47.0);
        assert!(s0.dof_blur_radius(0.0) > 5.0);
        assert!(s_end.dof_blur_radius(0.0) < 0.2);
        assert!(s_end.dof_blur_radius(-1.0) > 5.0);

        let warp = build_hair_sway_mesh_warp(48, 8.0, 3.0, 1.5);
        assert!(warp.keyframes.len() >= 6);
        // 顶行锚点始终为 0
        assert_eq!(warp.keyframes[2].offsets[0], [0.0, 0.0]);
    }
}
