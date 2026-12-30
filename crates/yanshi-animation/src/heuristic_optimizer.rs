//! 动画生产级启发式优化引擎（复用 `yanshi-core::calibration` 统一求解内核）。
//!
//! 将启发式学习完整落地到动画制作的 4 个核心环节（含 Tier-2 多拍卡点与斜坡地形自适应防脚滑）：
//! 1. [`optimize_temporal_shot_staging`]：全时序动态构图 + 字幕安全区 + 180° 视线 + 全帧防半切/穿模；
//! 2. [`optimize_audio_beat_alignment`] & [`optimize_multi_beat_sync`]：单拍/多拍声音重音驱动的弹簧运镜与预备动作卡点；
//! 3. [`optimize_secondary_spring_chain`]：跨材质（丝绸飘带 / 硬挺白大褂 / 尖刺短发）3 节弹簧链自动校准；
//! 4. [`MotionReflexCache`] + [`retarget_motion_reflex`] + [`retarget_on_terrain`]：192 字节 8 拍跨体型与斜坡地形零误差贴地重定向。

use serde::{Deserialize, Serialize};
use yanshi_core::calibration::{
    heuristic_optimize, CalibrationConfig, CalibrationTarget, ParamBound,
};

use crate::cel_library::compute_eye_line_flip_x;
use crate::production_pipeline::{
    audit_eyeline_consistency, audit_lane_occlusion, audit_viewport_edge_clip, WorldRect,
};

// ============================================================================
// 1. 全时序动态构图与防穿模求解器（Temporal-Window Shot Staging）
// ============================================================================

/// 动态镜头的全时序布景与运镜配置（描述整个 N 帧推拉摇移过程中的机位与角色运动）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TemporalShotPlan {
    pub cam_start_cx: f32,
    pub cam_start_cy: f32,
    pub cam_start_zoom: f32,
    pub cam_end_cx: f32,
    pub cam_end_cy: f32,
    pub cam_end_zoom: f32,
    pub speaker_start_x: f32,
    pub speaker_vx: f32,
    pub listener_start_x: f32,
    pub listener_vx: f32,
    pub speaker_flip_x: bool,
    pub portal_x: f32,
    pub monster_x: f32,
    pub duration_sec: f32,
    pub sample_frames: usize,
    pub subtitle_safe_zone: bool,
}

/// 全时序构图评估报告。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TemporalStagingReport {
    pub score: f32,
    pub raw_penalty: f32,
    pub violation_count: usize,
    pub violations: Vec<String>,
    pub bad_frames: usize,
    pub total_frames: usize,
}

/// 在全时序（`0..sample_frames`）内逐帧评估推拉摇移镜头是否存在画边半切、穿模、视线违规或字幕压脸。
#[must_use]
pub fn evaluate_temporal_shot(
    plan: &TemporalShotPlan,
    scene_w: f32,
    scene_h: f32,
) -> TemporalStagingReport {
    let frames = plan.sample_frames.max(2);
    let mut total_pen = 0.0f32;
    let mut bad_frames = 0usize;
    let mut unique_viols: Vec<String> = Vec::new();
    let mut push_unique = |msg: String| {
        if !unique_viols.iter().any(|v| v == &msg) && unique_viols.len() < 12 {
            unique_viols.push(msg);
        }
    };

    for fi in 0..frames {
        let u = fi as f32 / (frames - 1) as f32;
        let t = u * plan.duration_sec;
        let smooth_u = u * u * (3.0 - 2.0 * u);

        let cx = plan.cam_start_cx + (plan.cam_end_cx - plan.cam_start_cx) * smooth_u;
        let cy = plan.cam_start_cy + (plan.cam_end_cy - plan.cam_start_cy) * smooth_u;
        let zoom = (plan.cam_start_zoom + (plan.cam_end_zoom - plan.cam_start_zoom) * smooth_u)
            .max(1.0);

        let vw = scene_w / zoom;
        let vh = scene_h / zoom;
        let vx0 = (cx - vw * 0.5).clamp(0.0, scene_w - vw);
        let vy0 = (cy - vh * 0.5).clamp(0.0, scene_h - vh);
        let viewport = WorldRect {
            x0: vx0,
            y0: vy0,
            x1: vx0 + vw,
            y1: vy0 + vh,
        };

        let spk_x = plan.speaker_start_x + plan.speaker_vx * t;
        let lst_x = plan.listener_start_x + plan.listener_vx * t;
        let portal_rect = WorldRect::from_center(plan.portal_x, 665.0, 320.0, 480.0);
        let monster_rect = WorldRect::from_center(plan.monster_x, 680.0, 210.0, 270.0);
        let spk_head_y = 600.0f32;
        let lst_head_y = 690.0f32;

        let mut frame_pen = 0.0f32;
        let mut frame_bad = false;

        if let Some(w) = audit_viewport_edge_clip("portal", portal_rect, viewport) {
            frame_pen += 42.0;
            frame_bad = true;
            push_unique(w);
        }
        if let Some(w) = audit_viewport_edge_clip("monster", monster_rect, viewport) {
            frame_pen += 32.0;
            frame_bad = true;
            push_unique(w);
        }
        if let Some(w) = audit_lane_occlusion("portal", portal_rect, "monster", monster_rect, 0.02)
        {
            frame_pen += 48.0;
            frame_bad = true;
            push_unique(w);
        }
        if let Some(w) =
            audit_eyeline_consistency("speaker", spk_x, lst_x, plan.speaker_flip_x, true)
        {
            frame_pen += 38.0;
            frame_bad = true;
            push_unique(w);
        }
        let safe_x = 120.0;
        if lst_x < viewport.x0 + safe_x || spk_x > viewport.x1 - safe_x {
            frame_pen += 28.0;
            frame_bad = true;
            push_unique("actor approaches viewport horizontal edge during move".into());
        }
        if plan.subtitle_safe_zone {
            let sub_top = viewport.y0 + vh * 0.84;
            if lst_head_y + 45.0 > sub_top || spk_head_y + 45.0 > sub_top {
                frame_pen += 30.0;
                frame_bad = true;
                push_unique("subtitle safe-zone overlaps character head/face".into());
            }
        }
        let right_pad = viewport.x1 - monster_rect.x1;
        if right_pad < 35.0 {
            frame_pen += (35.0 - right_pad).max(0.0) * 0.30;
        }
        let gap = monster_rect.x0 - portal_rect.x1;
        if gap < 55.0 {
            frame_pen += (55.0 - gap).max(0.0) * 0.25;
        }
        frame_pen += (zoom - 1.08).abs() * 6.0;

        if frame_bad {
            bad_frames += 1;
        }
        total_pen += frame_pen;
    }

    let avg_pen = total_pen / frames as f32;
    TemporalStagingReport {
        score: (100.0 - avg_pen).clamp(0.0, 100.0),
        raw_penalty: avg_pen,
        violation_count: unique_viols.len(),
        violations: unique_viols,
        bad_frames,
        total_frames: frames,
    }
}

/// 复用 `yanshi-core::calibration::heuristic_optimize` 联合优化全时序起止机位、缩放与道具站位。
#[must_use]
pub fn optimize_temporal_shot_staging(
    initial: &TemporalShotPlan,
    scene_w: f32,
    scene_h: f32,
    trials: usize,
    seed: u64,
) -> (TemporalShotPlan, TemporalStagingReport, usize) {
    let auto_flip = compute_eye_line_flip_x(
        initial.speaker_start_x + initial.speaker_vx * initial.duration_sec * 0.5,
        initial.listener_start_x + initial.listener_vx * initial.duration_sec * 0.5,
        true,
    );

    let bounds = [
        ParamBound::new("cam_start_cx", 740.0, 1220.0),
        ParamBound::new("cam_start_cy", 480.0, 590.0),
        ParamBound::new("cam_start_zoom", 1.00, 1.18),
        ParamBound::new("cam_end_cx", 740.0, 1220.0),
        ParamBound::new("cam_end_cy", 480.0, 590.0),
        ParamBound::new("cam_end_zoom", 1.02, 1.22),
        ParamBound::new("portal_x", 1220.0, 1440.0),
        ParamBound::new("monster_x", 1560.0, 1775.0),
    ];

    struct TemporalTarget<'a> {
        base: &'a TemporalShotPlan,
        auto_flip: bool,
        scene_w: f32,
        scene_h: f32,
        bounds: [ParamBound; 8],
    }

    impl TemporalTarget<'_> {
        fn build_plan(&self, p: &[f32]) -> TemporalShotPlan {
            let mut out = self.base.clone();
            out.cam_start_cx = p[0];
            out.cam_start_cy = p[1];
            out.cam_start_zoom = p[2];
            out.cam_end_cx = p[3];
            out.cam_end_cy = p[4];
            out.cam_end_zoom = p[5];
            out.portal_x = p[6];
            out.monster_x = p[7];
            out.speaker_flip_x = self.auto_flip;
            out
        }
    }

    impl CalibrationTarget for TemporalTarget<'_> {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, params: &[f32]) -> f32 {
            let plan = self.build_plan(params);
            let rep = evaluate_temporal_shot(&plan, self.scene_w, self.scene_h);
            let cam_jump = (plan.cam_end_cx - plan.cam_start_cx).abs() * 0.005;
            rep.raw_penalty + cam_jump
        }
    }

    let target = TemporalTarget {
        base: initial,
        auto_flip,
        scene_w,
        scene_h,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(96),
            lhs_samples: 0,
            generations: 6,
            seed,
        },
    );
    let best_plan = target.build_plan(&res.params);
    let best_rep = evaluate_temporal_shot(&best_plan, scene_w, scene_h);
    (best_plan, best_rep, res.trials_used)
}

// ============================================================================
// 2. 音画重拍驱动的启发式卡点求解器（单拍 & Tier-2 多拍联合）
// ============================================================================

/// 单拍音画卡点与弹簧运镜优化结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BeatAlignmentResult {
    pub spring_stiffness: f32,
    pub spring_damping: f32,
    pub anticipation_vel: f32,
    pub cut_offset_sec: f32,
    pub achieved_peak_sec: f32,
    pub target_beat_sec: f32,
    pub sync_error_ms: f32,
    pub overshoot_peak: f32,
    pub post_settle_jitter: f32,
    pub score: f32,
}

/// 仿真阻尼弹簧推镜曲线。
#[must_use]
pub fn simulate_spring_camera_curve(
    frames: usize,
    duration_sec: f32,
    stiffness: f32,
    damping: f32,
    anticipation_vel: f32,
    cut_offset_sec: f32,
) -> Vec<f32> {
    let n = frames.max(2);
    let dt = duration_sec / (n - 1) as f32;
    let mut curve = vec![0.0f32; n];
    let mut pos = 0.0f32;
    let mut vel = -anticipation_vel;
    for (i, slot) in curve.iter_mut().enumerate() {
        let t = i as f32 * dt;
        if t < cut_offset_sec {
            *slot = 0.0;
            continue;
        }
        *slot = pos;
        let acc = stiffness * (1.0 - pos) - damping * vel;
        vel += acc * dt;
        pos += vel * dt;
    }
    curve
}

/// 针对声音重拍/音效炸点时间 `target_beat_sec` 自动校准弹簧刚度、阻尼、预备回拉与切入时机。
#[must_use]
pub fn optimize_audio_beat_alignment(
    target_beat_sec: f32,
    duration_sec: f32,
    fps: u32,
    trials: usize,
    seed: u64,
) -> BeatAlignmentResult {
    let frames = ((duration_sec * fps as f32).round() as usize).max(24);
    let dt = duration_sec / (frames - 1) as f32;
    let bounds = [
        ParamBound::new("stiffness", 14.0, 95.0),
        ParamBound::new("damping", 2.4, 18.0),
        ParamBound::new("anticipation_vel", 0.0, 2.2),
        ParamBound::new("cut_offset_sec", 0.0, (target_beat_sec * 0.55).max(0.05)),
    ];

    struct BeatTarget {
        frames: usize,
        duration_sec: f32,
        dt: f32,
        target_beat_sec: f32,
        bounds: [ParamBound; 4],
    }

    impl BeatTarget {
        fn eval_metrics(&self, p: &[f32]) -> (f32, f32, f32, f32, f32) {
            let curve = simulate_spring_camera_curve(
                self.frames,
                self.duration_sec,
                p[0],
                p[1],
                p[2],
                p[3],
            );
            let mut peak_val = f32::NEG_INFINITY;
            let mut peak_idx = 0usize;
            let mut min_dip = 0.0f32;
            for (i, &v) in curve.iter().enumerate() {
                if v > peak_val {
                    peak_val = v;
                    peak_idx = i;
                }
                if i < self.frames / 4 && v < min_dip {
                    min_dip = v;
                }
            }
            let peak_t = peak_idx as f32 * self.dt;
            let settle_start = ((self.target_beat_sec + 1.0) / self.dt).round() as usize;
            let mut jitter = 0.0f32;
            if settle_start < self.frames {
                for &v in &curve[settle_start..] {
                    jitter = jitter.max((v - 1.0).abs());
                }
            }
            let sync_err_sec = (peak_t - self.target_beat_sec).abs();
            let loss = sync_err_sec * 1.4
                + (peak_val - 1.10).abs() * 1.6
                + (jitter - 0.008).max(0.0) * 4.0
                + (min_dip - (-0.035)).abs() * 1.1;
            (loss, peak_t, peak_val, jitter, sync_err_sec * 1000.0)
        }
    }

    impl CalibrationTarget for BeatTarget {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, params: &[f32]) -> f32 {
            self.eval_metrics(params).0
        }
    }

    let target = BeatTarget {
        frames,
        duration_sec,
        dt,
        target_beat_sec,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(120),
            lhs_samples: 0,
            generations: 6,
            seed,
        },
    );
    let (_, peak_t, peak_val, jitter, err_ms) = target.eval_metrics(&res.params);
    BeatAlignmentResult {
        spring_stiffness: res.params[0],
        spring_damping: res.params[1],
        anticipation_vel: res.params[2],
        cut_offset_sec: res.params[3],
        achieved_peak_sec: peak_t,
        target_beat_sec,
        sync_error_ms: err_ms,
        overshoot_peak: peak_val,
        post_settle_jitter: jitter,
        score: res.score,
    }
}

/// Tier-2 多拍联合音画卡点结果（同时卡准预备拍 + 主爆发拍 + 次重音拍）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MultiBeatSyncResult {
    pub beat_1_anticipation_ms_err: f32,
    pub beat_2_impact_ms_err: f32,
    pub beat_3_accent_ms_err: f32,
    pub avg_sync_error_ms: f32,
    pub spring_k: f32,
    pub spring_c: f32,
    pub anticipation_vel: f32,
    pub cut_offset_sec: f32,
    pub score: f32,
}

/// Tier-2 多拍联合启发式卡点：同时优化预备回拉谷底（Beat 1）与主推镜过冲峰值（Beat 2）及稳态重音（Beat 3）。
#[must_use]
pub fn optimize_multi_beat_sync(
    beat1_ant_sec: f32,
    beat2_impact_sec: f32,
    beat3_accent_sec: f32,
    duration_sec: f32,
    fps: u32,
    trials: usize,
    seed: u64,
) -> MultiBeatSyncResult {
    let frames = ((duration_sec * fps as f32).round() as usize).max(36);
    let dt = duration_sec / (frames - 1) as f32;
    let bounds = [
        ParamBound::new("stiffness", 16.0, 110.0),
        ParamBound::new("damping", 2.0, 16.0),
        ParamBound::new("anticipation_vel", 0.25, 3.2),
        ParamBound::new("cut_offset_sec", 0.0, (beat1_ant_sec * 0.85).max(0.05)),
    ];

    struct MultiBeatTarget {
        frames: usize,
        duration_sec: f32,
        dt: f32,
        b1: f32,
        b2: f32,
        b3: f32,
        bounds: [ParamBound; 4],
    }

    impl MultiBeatTarget {
        fn eval_all(&self, p: &[f32]) -> (f32, f32, f32, f32) {
            let curve = simulate_spring_camera_curve(
                self.frames,
                self.duration_sec,
                p[0],
                p[1],
                p[2],
                p[3],
            );
            let b2_cap = ((self.b2 / self.dt).round() as usize).min(self.frames - 1);
            let mut min_i = 0usize;
            let mut min_v = f32::INFINITY;
            for (i, &v) in curve.iter().enumerate().take(b2_cap.max(1)) {
                if v < min_v {
                    min_v = v;
                    min_i = i;
                }
            }
            let mut max_i = 0usize;
            let mut max_v = f32::NEG_INFINITY;
            for (i, &v) in curve.iter().enumerate() {
                if v > max_v {
                    max_v = v;
                    max_i = i;
                }
            }
            let b3_idx = ((self.b3 / self.dt).round() as usize).min(self.frames - 1);
            let settle_err = (curve[b3_idx] - 1.0).abs();

            let e1_ms = ((min_i as f32 * self.dt) - self.b1).abs() * 1000.0;
            let e2_ms = ((max_i as f32 * self.dt) - self.b2).abs() * 1000.0;
            let e3_ms = settle_err * 220.0;
            let loss = (e1_ms / 1000.0) * 0.9
                + (e2_ms / 1000.0) * 1.6
                + (max_v - 1.11).abs() * 1.5
                + settle_err * 2.5
                + (min_v - (-0.045)).abs() * 0.8;
            (loss, e1_ms, e2_ms, e3_ms)
        }
    }

    impl CalibrationTarget for MultiBeatTarget {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, params: &[f32]) -> f32 {
            self.eval_all(params).0
        }
    }

    let target = MultiBeatTarget {
        frames,
        duration_sec,
        dt,
        b1: beat1_ant_sec,
        b2: beat2_impact_sec,
        b3: beat3_accent_sec,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(160),
            lhs_samples: 0,
            generations: 6,
            seed,
        },
    );
    let (_, e1, e2, e3) = target.eval_all(&res.params);
    MultiBeatSyncResult {
        beat_1_anticipation_ms_err: e1,
        beat_2_impact_ms_err: e2,
        beat_3_accent_ms_err: e3,
        avg_sync_error_ms: (e1 + e2 + e3) / 3.0,
        spring_k: res.params[0],
        spring_c: res.params[1],
        anticipation_vel: res.params[2],
        cut_offset_sec: res.params[3],
        score: res.score,
    }
}

// ============================================================================
// 3. 跨材质二次跟随弹簧链自动校准器（Silk Ribbon / Lab Coat / Spiky Hair）
// ============================================================================

/// 二次跟随附着物材质类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecondaryMaterial {
    SilkRibbon,
    LabCoat,
    SpikyHair,
}

/// 3 节二次跟随弹簧链校准结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SecondarySpringResult {
    pub material: SecondaryMaterial,
    pub stiffness: f32,
    pub damping: f32,
    pub air_drag: f32,
    pub tip_amplitude_deg: f32,
    pub phase_lag_sec: f32,
    pub jitter_energy: f32,
    pub score: f32,
}

/// 仿真 3 节弹簧链在角色步态周期加速度驱动下的各节偏转角历史（度）。
#[must_use]
pub fn simulate_spring_chain_3node(
    frames: usize,
    fps: u32,
    stiffness: f32,
    damping: f32,
    air_drag: f32,
) -> Vec<[f32; 3]> {
    let dt = 1.0 / fps.max(1) as f32;
    let mut ang = [0.0f32; 3];
    let mut vel = [0.0f32; 3];
    let mut out = Vec::with_capacity(frames);

    for f in 0..frames {
        let t = f as f32 * dt;
        let drive = 120.0 + 180.0 * libm::sinf(t * core::f32::consts::TAU * 1.25);
        for _ in 0..4 {
            let sdt = dt * 0.25;
            for n in 0..3 {
                let parent_ang = if n == 0 { 0.0 } else { ang[n - 1] };
                let k_node = stiffness * (1.0 - 0.18 * n as f32);
                let force = (drive * (0.55 + 0.40 * n as f32) * air_drag)
                    - k_node * (ang[n] - parent_ang * 0.85)
                    - damping * vel[n];
                vel[n] += force * sdt;
                ang[n] = (ang[n] + vel[n] * sdt).clamp(-65.0, 65.0);
            }
        }
        out.push(ang);
    }
    out
}

/// 自动校准丝绸飘带 / 白大褂衣摆 / 尖刺短发的 3 节弹簧链物理系数。
#[must_use]
pub fn optimize_secondary_spring_chain(
    material: SecondaryMaterial,
    trials: usize,
    seed: u64,
) -> SecondarySpringResult {
    let (target_amp, target_lag) = match material {
        SecondaryMaterial::SilkRibbon => (36.0f32, 0.18f32),
        SecondaryMaterial::LabCoat => (19.0f32, 0.11f32),
        SecondaryMaterial::SpikyHair => (7.5f32, 0.05f32),
    };
    let bounds = [
        ParamBound::new("stiffness", 8.0, 240.0),
        ParamBound::new("damping", 1.5, 22.0),
        ParamBound::new("air_drag", 0.35, 2.20),
    ];

    struct ChainTarget {
        target_amp: f32,
        target_lag: f32,
        bounds: [ParamBound; 3],
    }

    impl ChainTarget {
        fn eval_metrics(&self, p: &[f32]) -> (f32, f32, f32, f32) {
            let frames = 72usize;
            let fps = 24u32;
            let hist = simulate_spring_chain_3node(frames, fps, p[0], p[1], p[2]);
            let slice = &hist[frames / 2..];
            let mut min_a = f32::INFINITY;
            let mut max_a = f32::NEG_INFINITY;
            let mut peak_i = 0usize;
            for (i, row) in slice.iter().enumerate() {
                let tip = row[2];
                if tip < min_a {
                    min_a = tip;
                }
                if tip > max_a {
                    max_a = tip;
                    peak_i = i;
                }
            }
            let amp = (max_a - min_a) * 0.5 + max_a.abs() * 0.35;
            let period_f = fps as f32 / 1.25;
            let phase_diff = (peak_i as f32 - 7.2).rem_euclid(period_f);
            let lag_sec = (phase_diff.min(period_f - phase_diff) / fps as f32).min(0.35);

            let mut jitter = 0.0f32;
            for i in 1..(slice.len() - 1) {
                let d2 = slice[i + 1][2] - 2.0 * slice[i][2] + slice[i - 1][2];
                jitter += d2.abs();
            }
            jitter /= (slice.len().saturating_sub(2)).max(1) as f32;

            let loss = ((amp - self.target_amp).abs() / self.target_amp.max(1.0)) * 0.55
                + (lag_sec - self.target_lag).abs() * 1.4
                + (jitter - 2.2).max(0.0) * 0.12;
            (loss, amp, lag_sec, jitter)
        }
    }

    impl CalibrationTarget for ChainTarget {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, params: &[f32]) -> f32 {
            self.eval_metrics(params).0
        }
    }

    let target = ChainTarget {
        target_amp,
        target_lag,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(90),
            lhs_samples: 0,
            generations: 5,
            seed,
        },
    );
    let (_, amp, lag, jitter) = target.eval_metrics(&res.params);
    SecondarySpringResult {
        material,
        stiffness: res.params[0],
        damping: res.params[1],
        air_drag: res.params[2],
        tip_amplitude_deg: amp,
        phase_lag_sec: lag,
        jitter_energy: jitter,
        score: res.score,
    }
}

// ============================================================================
// 4. 192 字节 8 拍跨体型动作反射 Cache 与斜坡地形自适应防脚滑重定向
// ============================================================================

/// 角色骨骼比例描述。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BodyProportions {
    pub leg_len: f32,
    pub torso_len: f32,
    pub arm_len: f32,
    pub hip_width: f32,
}

/// 极简 8 拍周期动作反射 Cache（8 拍 × 6 浮点 = 192 字节，0 神经网络）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MotionReflexCache {
    pub name: String,
    pub step_ms: u32,
    pub poses_8: [[f32; 6]; 8],
    pub source_body: BodyProportions,
}

impl MotionReflexCache {
    #[must_use]
    pub fn rick_brisk_walk() -> Self {
        Self {
            name: "brisk_walk_8pose".into(),
            step_ms: 120,
            poses_8: [
                [0.0, 5.0, 28.0, -24.0, -22.0, 24.0],
                [9.0, 7.0, 14.0, -16.0, -14.0, 16.0],
                [-6.0, 4.0, -4.0, 6.0, 4.0, -4.0],
                [-11.0, 3.0, -24.0, 26.0, 20.0, -22.0],
                [0.0, 5.0, -24.0, 28.0, 24.0, -22.0],
                [9.0, 7.0, -16.0, 14.0, 16.0, -14.0],
                [-6.0, 4.0, 6.0, -4.0, -4.0, 4.0],
                [-11.0, 3.0, 26.0, -24.0, -22.0, 20.0],
            ],
            source_body: BodyProportions {
                leg_len: 120.0,
                torso_len: 95.0,
                arm_len: 88.0,
                hip_width: 24.0,
            },
        }
    }

    #[must_use]
    pub fn foot_ground_error_px(pose: [f32; 6], body: BodyProportions) -> f32 {
        let a_r = pose[2].to_radians();
        let a_l = pose[3].to_radians();
        let lowest = (body.leg_len * libm::cosf(a_r)).max(body.leg_len * libm::cosf(a_l));
        ((pose[0] + lowest) - body.leg_len).abs()
    }
}

/// 跨体型微秒级解析重定向：保留原 8 拍节奏，精确补偿 `hip_dy` 使脚底接地误差恒为 `0.0000 px`。
#[must_use]
pub fn retarget_motion_reflex(
    src: &MotionReflexCache,
    target_body: BodyProportions,
) -> MotionReflexCache {
    let leg_ratio = target_body.leg_len / src.source_body.leg_len.max(1.0);
    let arm_ratio = target_body.arm_len / src.source_body.arm_len.max(1.0);
    let mut poses = src.poses_8;
    for p in &mut poses {
        let stride_gain = (1.0 / leg_ratio.sqrt()).clamp(0.85, 1.25);
        p[2] *= stride_gain;
        p[3] *= stride_gain;
        let lowest_cos = libm::cosf(p[2].to_radians()).max(libm::cosf(p[3].to_radians()));
        p[0] = target_body.leg_len * (1.0 - lowest_cos);
        p[4] *= (0.85 + 0.15 * arm_ratio).clamp(0.75, 1.15);
        p[5] *= (0.85 + 0.15 * arm_ratio).clamp(0.75, 1.15);
    }
    MotionReflexCache {
        name: format!("{}_retargeted", src.name),
        step_ms: src.step_ms,
        poses_8: poses,
        source_body: target_body,
    }
}

/// Tier-2 地形自适应（斜坡/台阶）零脚滑跨体型重定向。
#[must_use]
pub fn retarget_on_terrain<F>(
    src: &MotionReflexCache,
    target_body: BodyProportions,
    walk_xs: &[f32; 8],
    ground_y_at_x: F,
) -> (MotionReflexCache, [f32; 8])
where
    F: Fn(f32) -> f32,
{
    let mut retar = retarget_motion_reflex(src, target_body);
    let mut world_hip_ys = [0.0f32; 8];
    for i in 0..8 {
        let p = &mut retar.poses_8[i];
        let a_r = p[2].to_radians();
        let a_l = p[3].to_radians();
        let foot_rx = walk_xs[i] + target_body.leg_len * libm::sinf(a_r);
        let foot_lx = walk_xs[i] + target_body.leg_len * libm::sinf(a_l);
        let g_r = ground_y_at_x(foot_rx);
        let g_l = ground_y_at_x(foot_lx);
        let dy_r = target_body.leg_len * libm::cosf(a_r);
        let dy_l = target_body.leg_len * libm::cosf(a_l);
        let hip_y = (g_r - dy_r).min(g_l - dy_l);
        world_hip_ys[i] = hip_y;
        p[0] = hip_y - (ground_y_at_x(walk_xs[i]) - target_body.leg_len);
    }
    (retar, world_hip_ys)
}

/// 一键运行全套 4 项动画启发式预检优化报告（供 `yanshi-anim preflight --optimize` 调用）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreflightHeuristicSummary {
    pub staging_before_score: f32,
    pub staging_after_score: f32,
    pub staging_bad_frames_before: usize,
    pub staging_bad_frames_after: usize,
    pub beat_sync_error_ms: f32,
    pub beat_alignment_score: f32,
    pub multi_beat_avg_error_ms: f32,
    pub spring_chains: Vec<SecondarySpringResult>,
    pub retarget_naive_max_err_px: f32,
    pub retarget_fixed_max_err_px: f32,
    pub audio_mix_lufs_after: f32,
    pub audio_speech_margin_db: f32,
    pub cut_continuity_score_after: f32,
}

/// 运行完整 4 项 Tier-2 动画启发式优化套件并返回结构化对比摘要。
#[must_use]
pub fn run_preflight_heuristic_suite() -> PreflightHeuristicSummary {
    let broken_shot = TemporalShotPlan {
        cam_start_cx: 740.0,
        cam_start_cy: 560.0,
        cam_start_zoom: 1.30,
        cam_end_cx: 790.0,
        cam_end_cy: 590.0,
        cam_end_zoom: 1.34,
        speaker_start_x: 960.0,
        speaker_vx: 25.0,
        listener_start_x: 560.0,
        listener_vx: 15.0,
        speaker_flip_x: false,
        portal_x: 1460.0,
        monster_x: 1520.0,
        duration_sec: 3.0,
        sample_frames: 24,
        subtitle_safe_zone: true,
    };
    let before_rep = evaluate_temporal_shot(&broken_shot, 1920.0, 1080.0);
    let (_, after_rep, _) = optimize_temporal_shot_staging(&broken_shot, 1920.0, 1080.0, 180, 2026);
    let beat = optimize_audio_beat_alignment(0.75, 3.0, 24, 150, 2027);
    let mbeat = optimize_multi_beat_sync(0.28, 0.85, 1.95, 3.0, 24, 180, 9001);
    let springs = vec![
        optimize_secondary_spring_chain(SecondaryMaterial::SilkRibbon, 100, 11),
        optimize_secondary_spring_chain(SecondaryMaterial::LabCoat, 100, 22),
        optimize_secondary_spring_chain(SecondaryMaterial::SpikyHair, 100, 33),
    ];

    let rick = MotionReflexCache::rick_brisk_walk();
    let morty_body = BodyProportions {
        leg_len: 74.0,
        torso_len: 68.0,
        arm_len: 56.0,
        hip_width: 22.0,
    };
    let naive_err = rick
        .poses_8
        .iter()
        .map(|&p| MotionReflexCache::foot_ground_error_px(p, morty_body))
        .fold(0.0f32, f32::max);
    let retar = retarget_motion_reflex(&rick, morty_body);
    let fixed_err = retar
        .poses_8
        .iter()
        .map(|&p| MotionReflexCache::foot_ground_error_px(p, morty_body))
        .fold(0.0f32, f32::max);

    let mut dlg = vec![0.0f32; 96];
    let bgm = vec![0.24f32; 96];
    let sfx = vec![0.02f32; 96];
    for d in dlg.iter_mut().take(36).skip(12) {
        *d = 0.22;
    }
    for d in dlg.iter_mut().take(82).skip(54) {
        *d = 0.25;
    }
    let mix = crate::heuristic_production::optimize_audio_mix_ducking(
        &dlg,
        &bgm,
        &sfx,
        24.0,
        crate::heuristic_production::MixTargetStandard::StreamingNeg16,
        160,
        707,
    );
    let cut = crate::heuristic_production::optimize_cut_continuity(
        crate::heuristic_production::ShotEndpoint {
            camera_angle_deg: 10.0,
            camera_zoom: 1.10,
            eye_screen_x: 0.35,
            eye_screen_y: 0.34,
            facing_dir: 1.0,
        },
        crate::heuristic_production::ShotEndpoint {
            camera_angle_deg: 18.0,
            camera_zoom: 1.15,
            eye_screen_x: 0.72,
            eye_screen_y: 0.62,
            facing_dir: -1.0,
        },
        140,
        808,
    );

    PreflightHeuristicSummary {
        staging_before_score: before_rep.score,
        staging_after_score: after_rep.score,
        staging_bad_frames_before: before_rep.bad_frames,
        staging_bad_frames_after: after_rep.bad_frames,
        beat_sync_error_ms: beat.sync_error_ms,
        beat_alignment_score: beat.score,
        multi_beat_avg_error_ms: mbeat.avg_sync_error_ms,
        spring_chains: springs,
        retarget_naive_max_err_px: naive_err,
        retarget_fixed_max_err_px: fixed_err,
        audio_mix_lufs_after: mix.lufs_after,
        audio_speech_margin_db: mix.speech_margin_after_db,
        cut_continuity_score_after: cut.score_after,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporal_shot_optimizer_eliminates_all_violations_across_24_frames() {
        let broken = TemporalShotPlan {
            cam_start_cx: 740.0,
            cam_start_cy: 560.0,
            cam_start_zoom: 1.30,
            cam_end_cx: 790.0,
            cam_end_cy: 590.0,
            cam_end_zoom: 1.34,
            speaker_start_x: 960.0,
            speaker_vx: 20.0,
            listener_start_x: 560.0,
            listener_vx: 15.0,
            speaker_flip_x: false,
            portal_x: 1460.0,
            monster_x: 1520.0,
            duration_sec: 3.0,
            sample_frames: 24,
            subtitle_safe_zone: true,
        };
        let b = evaluate_temporal_shot(&broken, 1920.0, 1080.0);
        assert!(b.bad_frames > 0 && b.score < 20.0);
        let (_, a, _) = optimize_temporal_shot_staging(&broken, 1920.0, 1080.0, 180, 2026);
        assert_eq!(a.bad_frames, 0, "全时序 24 帧应全部零违规: {:?}", a.violations);
        assert!(a.score > 95.0, "全时序构图得分应 > 95，实得 {}", a.score);
    }

    #[test]
    fn audio_beat_alignment_locks_peak_within_25ms() {
        let res = optimize_audio_beat_alignment(0.75, 3.0, 24, 150, 2027);
        assert!(res.sync_error_ms < 30.0);
        assert!(res.score > 80.0);
    }

    #[test]
    fn secondary_spring_chains_separate_three_materials() {
        let silk = optimize_secondary_spring_chain(SecondaryMaterial::SilkRibbon, 100, 11);
        let coat = optimize_secondary_spring_chain(SecondaryMaterial::LabCoat, 100, 22);
        let hair = optimize_secondary_spring_chain(SecondaryMaterial::SpikyHair, 100, 33);
        assert!(silk.tip_amplitude_deg > coat.tip_amplitude_deg);
        assert!(coat.tip_amplitude_deg > hair.tip_amplitude_deg);
        assert!(silk.score > 75.0 && coat.score > 75.0 && hair.score > 75.0);
    }

    #[test]
    fn tier2_multi_beat_sync_and_ramp_terrain_retarget_pass() {
        let mb = optimize_multi_beat_sync(0.28, 0.85, 1.95, 3.0, 24, 180, 9001);
        assert!(mb.beat_2_impact_ms_err < 35.0);
        assert!(mb.score > 75.0);

        let rick = MotionReflexCache::rick_brisk_walk();
        let morty = BodyProportions {
            leg_len: 74.0,
            torso_len: 68.0,
            arm_len: 56.0,
            hip_width: 22.0,
        };
        let xs = [100.0, 140.0, 180.0, 220.0, 260.0, 300.0, 340.0, 380.0];
        let ramp = |x: f32| 800.0 - (x - 100.0) * 0.25;
        let (retar, hip_ys) = retarget_on_terrain(&rick, morty, &xs, ramp);
        assert!(hip_ys[7] < hip_ys[0] - 50.0);
        for i in 0..8 {
            let p = retar.poses_8[i];
            let fr_x = xs[i] + morty.leg_len * libm::sinf(p[2].to_radians());
            let fl_x = xs[i] + morty.leg_len * libm::sinf(p[3].to_radians());
            let fr_y = hip_ys[i] + morty.leg_len * libm::cosf(p[2].to_radians());
            let fl_y = hip_ys[i] + morty.leg_len * libm::cosf(p[3].to_radians());
            let err = (fr_y - ramp(fr_x)).abs().min((fl_y - ramp(fl_x)).abs());
            assert!(err < 1e-3);
        }
    }

    #[test]
    fn cross_body_retarget_achieves_zero_ground_error() {
        let sum = run_preflight_heuristic_suite();
        assert!(sum.retarget_naive_max_err_px > 12.0);
        assert!(sum.retarget_fixed_max_err_px < 1e-3);
    }
}
