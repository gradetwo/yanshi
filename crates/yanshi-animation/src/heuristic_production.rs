//! 广播级动画后期与表演启发式增强模块（复用 `yanshi-core::calibration::heuristic_optimize`）：
//!
//! 1. [`optimize_audio_mix_ducking`]：对白 / BGM / 音效多轨侧链闪避与响度（-16 / -24 LUFS）启发式自动混音；
//! 2. [`optimize_cut_continuity`]：跨镜头剪辑连贯性优化（30° 法则、180° 轴线锁定、视觉锚点交接与 J-Cut 声画先行）；
//! 3. [`synthesize_expressive_dialogue_track`]：对白能量驱动的口型 Viseme + 眉毛情绪 + 重音微点头 + 避重音眨眼联动表演轨。

use serde::{Deserialize, Serialize};
use yanshi_core::calibration::{
    heuristic_optimize, CalibrationConfig, CalibrationTarget, ParamBound,
};

use crate::heuristic_creative::optimize_blink_schedule;

// ============================================================================
// 1. 对白 / BGM / 音效侧链闪避与广播响度启发式校准（optimize_audio_mix_ducking）
// ============================================================================

/// 目标母带响度标准。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MixTargetStandard {
    /// 流媒体/B站/YouTube 标准（`-16.0 LUFS`，真峰值 `<= -1.0 dBFS`）。
    StreamingNeg16,
    /// 电视广播标准（`-24.0 LUFS`，真峰值 `<= -2.0 dBFS`）。
    BroadcastNeg24,
}

impl MixTargetStandard {
    #[must_use]
    pub const fn target_lufs(self) -> f32 {
        match self {
            Self::StreamingNeg16 => -16.0,
            Self::BroadcastNeg24 => -24.0,
        }
    }

    #[must_use]
    pub const fn max_peak_dbfs(self) -> f32 {
        match self {
            Self::StreamingNeg16 => -1.0,
            Self::BroadcastNeg24 => -2.0,
        }
    }
}

/// 侧链闪避与多轨混音启发式校准结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioMixCalibrationResult {
    /// 侧链闪避压低深度（dB，正数表示压低量，如 `11.5 dB`）。
    pub duck_depth_db: f32,
    /// 压缩器起音时间（ms）。
    pub attack_ms: f32,
    /// 压缩器释放时间（ms）。
    pub release_ms: f32,
    /// 对白轨增益调整（dB）。
    pub dialogue_gain_db: f32,
    /// BGM 轨基础增益调整（dB）。
    pub bgm_gain_db: f32,
    /// 优化前估算综合响度（LUFS）与对白清晰度余量（dB）。
    pub lufs_before: f32,
    pub speech_margin_before_db: f32,
    /// 优化后估算综合响度（LUFS）、对白清晰度余量（dB）与真峰值（dBFS）。
    pub lufs_after: f32,
    pub speech_margin_after_db: f32,
    pub peak_dbfs_after: f32,
    /// 综合广播混音评分（`0..=100`）。
    pub score: f32,
}

#[inline]
fn db_to_lin(db: f32) -> f32 {
    libm::powf(10.0, db * 0.05)
}

#[inline]
fn lin_to_db(lin: f32) -> f32 {
    20.0 * libm::log10f(lin.max(1e-6))
}

/// 在多帧 RMS 包络沙盒中启发式求解最佳侧链闪避与对白/BGM 平衡参数，
/// 同时满足目标响度（-16/-24 LUFS）、对白清晰度余量（>= +9.5 dB）与防削波峰值限制。
#[must_use]
pub fn optimize_audio_mix_ducking(
    dialogue_rms: &[f32],
    bgm_rms: &[f32],
    sfx_rms: &[f32],
    frame_rate: f32,
    standard: MixTargetStandard,
    trials: usize,
    seed: u64,
) -> AudioMixCalibrationResult {
    let n = dialogue_rms.len().min(bgm_rms.len()).min(sfx_rms.len()).max(1);
    let dt_ms = 1000.0 / frame_rate.max(1.0);

    let sim_mix = |p: &[f32]| -> (f32, f32, f32, f32) {
        let duck_db = p[0];
        let atk_ms = p[1].max(5.0);
        let rel_ms = p[2].max(30.0);
        let dlg_g = db_to_lin(p[3]);
        let bgm_g = db_to_lin(p[4]);

        let atk_alpha = 1.0 - libm::expf(-dt_ms / atk_ms);
        let rel_alpha = 1.0 - libm::expf(-dt_ms / rel_ms);

        let mut env = 0.0f32;
        let mut total_sq = 0.0f32;
        let mut peak = 0.0f32;
        let mut dlg_active_sq = 0.0f32;
        let mut bgm_under_dlg_sq = 0.0f32;
        let mut dlg_frames = 0usize;
        let mut pump_delta = 0.0f32;
        let mut prev_gr = 0.0f32;

        for i in 0..n {
            let d = dialogue_rms[i] * dlg_g;
            let b_raw = bgm_rms[i] * bgm_g;
            let s = sfx_rms[i] * 0.85;

            let target_env = if d > 0.05 { 1.0 } else { 0.0 };
            let alpha = if target_env > env { atk_alpha } else { rel_alpha };
            env += (target_env - env) * alpha;

            let gr_db = duck_db * env;
            pump_delta += (gr_db - prev_gr).abs();
            prev_gr = gr_db;

            let b_ducked = b_raw * db_to_lin(-gr_db);
            let mix_rms = (d * d + b_ducked * b_ducked + s * s).sqrt();
            // Approximate crest factor (~2.2x RMS for animated speech+music mix)
            let est_peak = (d + b_ducked + s) * 1.45;
            total_sq += mix_rms * mix_rms;
            if est_peak > peak {
                peak = est_peak;
            }
            if dialogue_rms[i] > 0.08 {
                dlg_active_sq += d * d;
                bgm_under_dlg_sq += b_ducked * b_ducked;
                dlg_frames += 1;
            }
        }

        let lufs = lin_to_db((total_sq / n as f32).sqrt()) - 0.69;
        let peak_dbfs = lin_to_db(peak);
        let speech_margin = if dlg_frames > 0 {
            lin_to_db((dlg_active_sq / dlg_frames as f32).sqrt())
                - lin_to_db((bgm_under_dlg_sq / dlg_frames as f32).sqrt())
        } else {
            12.0
        };
        let avg_pump = pump_delta / n as f32;
        (lufs, speech_margin, peak_dbfs, avg_pump)
    };

    // Baseline before optimization: 0 dB ducking, 0 dB gains
    let (lufs_b, margin_b, _, _) = sim_mix(&[0.0, 20.0, 180.0, 0.0, 0.0]);

    let bounds = [
        ParamBound::new("duck_depth_db", 2.0, 18.0),
        ParamBound::new("attack_ms", 8.0, 65.0),
        ParamBound::new("release_ms", 90.0, 480.0),
        ParamBound::new("dialogue_gain_db", -6.0, 9.0),
        ParamBound::new("bgm_gain_db", -12.0, 4.0),
    ];

    struct MixTarget<'a, F: Fn(&[f32]) -> (f32, f32, f32, f32)> {
        sim: &'a F,
        target_lufs: f32,
        max_peak: f32,
        bounds: [ParamBound; 5],
    }

    impl<F: Fn(&[f32]) -> (f32, f32, f32, f32)> CalibrationTarget for MixTarget<'_, F> {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, p: &[f32]) -> f32 {
            let (lufs, margin, peak, pump) = (self.sim)(p);
            let lufs_err = (lufs - self.target_lufs).abs() * 0.08;
            // Ideal speech-to-BGM intelligibility margin: +10.5 dB (penalize heavily if < +9.5 dB)
            let margin_err = (10.5 - margin).max(0.0) * 0.14 + (margin - 16.0).max(0.0) * 0.03;
            let clip_pen = (peak - self.max_peak).max(0.0) * 0.65;
            let pump_pen = (pump - 1.4).max(0.0) * 0.08;
            lufs_err + margin_err + clip_pen + pump_pen
        }
    }

    let target = MixTarget {
        sim: &sim_mix,
        target_lufs: standard.target_lufs(),
        max_peak: standard.max_peak_dbfs(),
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
    let (lufs_a, margin_a, peak_a, _) = sim_mix(&res.params);
    AudioMixCalibrationResult {
        duck_depth_db: res.params[0],
        attack_ms: res.params[1],
        release_ms: res.params[2],
        dialogue_gain_db: res.params[3],
        bgm_gain_db: res.params[4],
        lufs_before: lufs_b,
        speech_margin_before_db: margin_b,
        lufs_after: lufs_a,
        speech_margin_after_db: margin_a,
        peak_dbfs_after: peak_a,
        score: res.score,
    }
}

// ============================================================================
// 2. 跨镜头剪辑连贯性优化器（30° 法则 + 180° 轴线 + 视觉锚点 + J-Cut）
// ============================================================================

/// 单个镜头在切点处的构图状态。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct ShotEndpoint {
    /// 机位视角偏转角（度，用于校验 30° 法则，避免轻微跳切）。
    pub camera_angle_deg: f32,
    /// 镜头景别缩放（`1.0` 全景 .. `2.4` 特写）。
    pub camera_zoom: f32,
    /// 主角眼睛在视口中的归一化位置 `(x, y)`（`0..1`）。
    pub eye_screen_x: f32,
    pub eye_screen_y: f32,
    /// 主角面朝方向（`+1.0` 朝右，`-1.0` 朝左）。
    pub facing_dir: f32,
}

/// 跨镜头切点连贯性优化结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CutContinuityResult {
    /// 优化后的下镜头入场构图状态。
    pub optimized_next: ShotEndpoint,
    /// 推荐的 J-Cut 声音先行时间（ms，对话镜头常用 `120–320 ms`）。
    pub j_cut_audio_lead_ms: f32,
    /// 优化前跳切/轴线违规评分与优化后评分（`0..=100`）。
    pub score_before: f32,
    pub score_after: f32,
    /// 优化后检出的剩余剪辑违规项（目标为空）。
    pub remaining_violations: Vec<String>,
}

fn eval_cut_pair(prev: ShotEndpoint, next: ShotEndpoint, j_cut_ms: f32) -> (f32, Vec<String>) {
    let mut pen = 0.0f32;
    let mut viols = Vec::new();

    // 1. 30-degree rule (or clear shot-size change >= 0.35x) to prevent awkward jump-cuts
    let angle_diff = (next.camera_angle_deg - prev.camera_angle_deg).abs();
    let zoom_diff = (next.camera_zoom - prev.camera_zoom).abs();
    if angle_diff < 30.0 && zoom_diff < 0.35 {
        pen += (30.0 - angle_diff) * 0.04 + (0.35 - zoom_diff) * 1.2;
        viols.push(format!(
            "30° jump-cut violation: angle_diff={angle_diff:.1}°, zoom_diff={zoom_diff:.2}"
        ));
    }

    // 2. 180-degree axis lock: character facing direction must not flip arbitrarily on a match cut
    if prev.facing_dir * next.facing_dir < 0.0 {
        pen += 1.5;
        viols.push("180° axis flip across cut".into());
    }

    // 3. Eye-line vertical anchor continuity (audience eyes shouldn't hunt vertically across cuts)
    let eye_dy = (next.eye_screen_y - prev.eye_screen_y).abs();
    if eye_dy > 0.12 {
        pen += (eye_dy - 0.12) * 3.5;
        viols.push(format!("eye-line vertical jump ({:.0}%)", eye_dy * 100.0));
    }

    // 4. Rule-of-thirds horizontal lead room (facing right -> anchor near x=0.33; facing left -> x=0.67)
    let ideal_x = if next.facing_dir >= 0.0 { 0.35 } else { 0.65 };
    pen += (next.eye_screen_x - ideal_x).abs() * 0.45;

    // 5. Natural dialogue J-cut lead (sweet spot 150..280ms)
    pen += ((j_cut_ms - 210.0).abs() / 210.0) * 0.12;
    (pen, viols)
}

/// 启发式优化下镜头入场机位角、景别、视线锚点与 J-Cut 声画先行，消除跳切与 180° 轴线穿帮。
#[must_use]
pub fn optimize_cut_continuity(
    prev_out: ShotEndpoint,
    candidate_next: ShotEndpoint,
    trials: usize,
    seed: u64,
) -> CutContinuityResult {
    let (pen_b, _) = eval_cut_pair(prev_out, candidate_next, 0.0);
    let score_before = yanshi_core::calibration::loss_to_score(pen_b);

    let bounds = [
        ParamBound::new("camera_angle_deg", -65.0, 65.0),
        ParamBound::new("camera_zoom", 1.00, 2.20),
        ParamBound::new("eye_screen_x", 0.24, 0.76),
        ParamBound::new("eye_screen_y", 0.24, 0.46),
        ParamBound::new("j_cut_ms", 80.0, 340.0),
    ];

    struct CutTarget {
        prev: ShotEndpoint,
        bounds: [ParamBound; 5],
    }

    impl CalibrationTarget for CutTarget {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, p: &[f32]) -> f32 {
            let nxt = ShotEndpoint {
                camera_angle_deg: p[0],
                camera_zoom: p[1],
                eye_screen_x: p[2],
                eye_screen_y: p[3],
                facing_dir: self.prev.facing_dir,
            };
            eval_cut_pair(self.prev, nxt, p[4]).0
        }
    }

    let target = CutTarget {
        prev: prev_out,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(140),
            lhs_samples: 0,
            generations: 6,
            seed,
        },
    );
    let opt_next = ShotEndpoint {
        camera_angle_deg: res.params[0],
        camera_zoom: res.params[1],
        eye_screen_x: res.params[2],
        eye_screen_y: res.params[3],
        facing_dir: prev_out.facing_dir,
    };
    let (_, viols) = eval_cut_pair(prev_out, opt_next, res.params[4]);
    CutContinuityResult {
        optimized_next: opt_next,
        j_cut_audio_lead_ms: res.params[4],
        score_before,
        score_after: res.score,
        remaining_violations: viols,
    }
}

// ============================================================================
// 3. 对白能量驱动的口型 Viseme + 眉毛 + 微点头 + 避重音眨眼表演轨
// ============================================================================

/// 表演情绪基调。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DialogueEmotion {
    Calm,
    Excited,
    Angry,
    Nervous,
}

/// 动画口型 Viseme 枚举。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum DialogueViseme {
    Closed,
    Eh,
    Oh,
    Ah,
}

/// 单帧面部联动表演参数（可直接驱动赛璐璐头部与 2.5D 角色）。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct ExpressiveFaceFrame {
    pub frame: usize,
    pub viseme: DialogueViseme,
    pub mouth_open: f32,
    pub blink: bool,
    pub brow_tilt_deg: f32,
    pub head_nod_deg: f32,
    pub squash_y: f32,
}

/// 完整对白表演轨生成结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExpressiveTrackResult {
    pub frames: Vec<ExpressiveFaceFrame>,
    pub detected_stress_peaks_sec: Vec<f32>,
    pub blink_times_sec: Vec<f32>,
    pub stress_blink_collisions: usize,
}

/// 根据逐帧对白能量包络（`0..=1`）自动合成口型 Viseme + 重音微点头 + 情绪眉角 + 避重音眨眼表演轨。
#[must_use]
pub fn synthesize_expressive_dialogue_track(
    dialogue_energy: &[f32],
    fps: u32,
    emotion: DialogueEmotion,
    seed: u64,
) -> ExpressiveTrackResult {
    let n = dialogue_energy.len().max(1);
    let fps_f = fps.max(1) as f32;
    let duration_sec = n as f32 / fps_f;

    // 1. Detect local speech stress peaks (punchlines)
    let mut peaks_sec = Vec::new();
    for i in 2..n.saturating_sub(2) {
        let e = dialogue_energy[i];
        if e > 0.62
            && e >= dialogue_energy[i - 1]
            && e >= dialogue_energy[i + 1]
            && e > dialogue_energy[i - 2]
        {
            let t = i as f32 / fps_f;
            if peaks_sec
                .last()
                .map_or(true, |&prev_t: &f32| (t - prev_t) > 0.45)
            {
                peaks_sec.push(t);
            }
        }
    }

    // 2. Optimize stress-avoidant blink schedule via heuristic solver
    let blink_res = optimize_blink_schedule(&peaks_sec, duration_sec.max(3.0), 120, seed);
    let (base_brow, nod_gain) = match emotion {
        DialogueEmotion::Calm => (0.0f32, 3.5f32),
        DialogueEmotion::Excited => (7.5, 8.0),
        DialogueEmotion::Angry => (-11.0, 9.5),
        DialogueEmotion::Nervous => (5.5, 5.0),
    };

    let mut frames = Vec::with_capacity(n);
    let mut smooth_nod = 0.0f32;
    for (i, &raw_e) in dialogue_energy.iter().enumerate() {
        let t = i as f32 / fps_f;
        let e = raw_e.clamp(0.0, 1.0);
        let viseme = if e < 0.14 {
            DialogueViseme::Closed
        } else if e < 0.40 {
            DialogueViseme::Eh
        } else if e < 0.68 {
            DialogueViseme::Oh
        } else {
            DialogueViseme::Ah
        };
        let is_blink = blink_res
            .blink_times_sec
            .iter()
            .any(|&bt| (t - bt).abs() <= (1.5 / fps_f));
        let target_nod = if e > 0.50 { (e - 0.45) * nod_gain } else { 0.0 };
        smooth_nod += (target_nod - smooth_nod) * 0.45;
        let brow = base_brow + (e - 0.3).max(0.0) * 6.0;
        let squash = 1.0 + (e - 0.5).max(0.0) * 0.04;
        frames.push(ExpressiveFaceFrame {
            frame: i,
            viseme,
            mouth_open: e,
            blink: is_blink,
            brow_tilt_deg: brow,
            head_nod_deg: smooth_nod,
            squash_y: squash,
        });
    }

    ExpressiveTrackResult {
        frames,
        detected_stress_peaks_sec: peaks_sec,
        blink_times_sec: blink_res.blink_times_sec,
        stress_blink_collisions: blink_res.stress_collisions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_mix_ducking_hits_streaming_lufs_and_speech_margin() {
        // 4 seconds @ 24fps = 96 frames
        let mut dlg = vec![0.0f32; 96];
        let bgm = vec![0.24f32; 96];
        let mut sfx = vec![0.02f32; 96];
        for i in 12..36 {
            dlg[i] = 0.22;
        }
        for i in 54..82 {
            dlg[i] = 0.25;
        }
        sfx[42] = 0.35;

        let res = optimize_audio_mix_ducking(
            &dlg,
            &bgm,
            &sfx,
            24.0,
            MixTargetStandard::StreamingNeg16,
            180,
            707,
        );
        assert!(
            res.speech_margin_after_db >= 9.0,
            "对白清晰度余量应 >= 9dB，实得 {:.1}dB",
            res.speech_margin_after_db
        );
        assert!(
            (res.lufs_after - (-16.0)).abs() < 2.0,
            "综合响度应接近 -16 LUFS，实得 {:.1}",
            res.lufs_after
        );
        assert!(
            res.peak_dbfs_after <= -0.8,
            "真峰值不得削波，实得 {:.1} dBFS",
            res.peak_dbfs_after
        );
    }

    #[test]
    fn cut_continuity_eliminates_jump_cut_and_axis_flip() {
        let prev = ShotEndpoint {
            camera_angle_deg: 10.0,
            camera_zoom: 1.10,
            eye_screen_x: 0.35,
            eye_screen_y: 0.34,
            facing_dir: 1.0,
        };
        // Bad cut: only 8 deg shift, 0.05 zoom shift, flipped axis, huge eye vertical jump!
        let bad_next = ShotEndpoint {
            camera_angle_deg: 18.0,
            camera_zoom: 1.15,
            eye_screen_x: 0.72,
            eye_screen_y: 0.62,
            facing_dir: -1.0,
        };
        let res = optimize_cut_continuity(prev, bad_next, 160, 808);
        assert!(res.score_before < 30.0);
        assert!(
            res.remaining_violations.is_empty(),
            "优化后应 0 剪辑违规: {:?}",
            res.remaining_violations
        );
        assert!(res.score_after > 90.0, "剪辑连贯性评分应 > 90，实得 {}", res.score_after);
    }

    #[test]
    fn expressive_dialogue_track_syncs_visemes_and_avoids_stress_blinks() {
        let n = 144usize;
        let mut energy = vec![0.05f32; n];
        for &peak_f in &[24usize, 60, 96, 124] {
            for i in 0..n {
                let d = (i as f32 - peak_f as f32) / 5.0;
                energy[i] = (energy[i] + libm::expf(-d * d) * 0.85).min(1.0);
            }
        }
        let tr = synthesize_expressive_dialogue_track(&energy, 24, DialogueEmotion::Excited, 909);
        assert_eq!(tr.frames.len(), n);
        assert_eq!(tr.stress_blink_collisions, 0);
        assert!(tr.frames.iter().any(|f| f.viseme == DialogueViseme::Ah));
        assert!(tr.frames.iter().any(|f| f.head_nod_deg > 1.5));
    }
}
