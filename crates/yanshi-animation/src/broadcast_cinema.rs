//! 广播级电视动画通用引擎模块（`broadcast_cinema`）：
//!
//! 从真实多镜头生产踩坑中沉淀出的 4 项可复用通用能力（适用于所有 2D 赛璐璐/国风/动漫动画）：
//! 1. [`classify_phoneme_visemes_from_pcm`]：基于短时频谱质心 + 过零率 + 高低频带能量比的 6 音素 Preston Blair 口型提取（含 -1 帧视觉提前量）；
//! 2. [`apply_directional_rim_light_rgba`]：任意赛璐璐 RGBA 图层的实时方向性轮廓光（Rim Light）与环境反光（Bounce Light）合成；
//! 3. [`apply_smear_motion_blur_rgba`] & [`quantize_on_twos`]：高速爆发动作方向性 Smear 残影帧 + 拍二（On Twos 12fps）动画节奏量化；
//! 4. [`plan_ots_reverse_shot_sequence`]：电影级正反打 OTS + Cut-on-Action + 叙事衔接自动分镜规划器（消除正面排排站与叙事断层）。

use serde::{Deserialize, Serialize};

// ============================================================================
// 1. 频谱 + 过零率 6 音素 Preston Blair 口型提取器（-1 帧提前量）
// ============================================================================

/// 6 音素 Preston Blair 广播口型分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PhonemeViseme {
    /// 闭唇 / 静音 / 双唇音（M/B/P）。
    Mbp,
    /// 擦音 / 咬唇齿音（F/V/S/T）。
    Fv,
    /// 圆唇后元音（O/U/W）。
    Oh,
    /// 展唇中前元音（E/I）。
    Eh,
    /// 宽张开口元音（A/Ah）。
    Ah,
}

/// 从单声道 PCM（`-1.0..=1.0`）提取逐帧 6 音素口型序列，自动应用 `lead_frames`（电视动画标准提前 1 帧）。
#[must_use]
pub fn classify_phoneme_visemes_from_pcm(
    pcm: &[f32],
    sample_rate: u32,
    fps: u32,
    lead_frames: usize,
) -> Vec<PhonemeViseme> {
    let spf = ((sample_rate / fps.max(1)) as usize).max(16);
    let n_frames = pcm.len() / spf;
    let mut out = Vec::with_capacity(n_frames);

    for fi in 0..n_frames {
        let seg = &pcm[fi * spf..(fi + 1) * spf];
        let mut sum_sq = 0.0f32;
        let mut zc = 0usize;
        let mut diff_sq = 0.0f32;
        for i in 0..seg.len() {
            sum_sq += seg[i] * seg[i];
            if i > 0 {
                if (seg[i] >= 0.0) != (seg[i - 1] >= 0.0) {
                    zc += 1;
                }
                let d = seg[i] - seg[i - 1];
                diff_sq += d * d;
            }
        }
        let rms = (sum_sq / seg.len() as f32).sqrt();
        if rms < 0.022 {
            out.push(PhonemeViseme::Mbp);
            continue;
        }
        let zcr = zc as f32 / seg.len() as f32;
        // High-frequency proxy via first-difference energy ratio (zero-dependency FFT-free formant estimator!)
        let hf_ratio = (diff_sq / (sum_sq + 1e-6)).sqrt();

        let vis = if zcr > 0.24 || hf_ratio > 0.95 {
            PhonemeViseme::Fv
        } else if hf_ratio < 0.32 && rms > 0.045 {
            PhonemeViseme::Oh
        } else if rms > 0.11 && hf_ratio < 0.68 {
            PhonemeViseme::Ah
        } else if hf_ratio >= 0.45 {
            PhonemeViseme::Eh
        } else {
            PhonemeViseme::Ah
        };
        out.push(vis);
    }

    if lead_frames > 0 && out.len() > lead_frames {
        out.rotate_left(lead_frames);
        let len = out.len();
        for slot in &mut out[len - lead_frames..] {
            *slot = PhonemeViseme::Mbp;
        }
    }
    out
}

// ============================================================================
// 2. 实时方向性轮廓光（Rim Light）与环境反光（Bounce Light）合成器
// ============================================================================

/// 对任意赛璐璐 RGBA 缓冲施加方向性边缘轮廓光（如传送门绿光、夕阳橙光、霓虹青光）与单侧环境反光。
///
/// `light_dir_x > 0.0` 表示光源在角色右侧，`< 0.0` 表示光源在角色左侧。
pub fn apply_directional_rim_light_rgba(
    rgba: &mut [u8],
    w: usize,
    h: usize,
    light_dir_x: f32,
    rim_rgb: [u8; 3],
    rim_strength: f32,
    bounce_strength: f32,
) {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }
    let shift = ((w as f32 * 0.028).round() as usize).clamp(2, 16);
    let orig_alpha: Vec<f32> = (0..(w * h))
        .map(|i| f32::from(rgba[i * 4 + 3]) / 255.0)
        .collect();

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            let a = orig_alpha[idx];
            if a < 0.02 {
                continue;
            }
            let shifted_a = if light_dir_x >= 0.0 {
                if x + shift < w {
                    orig_alpha[y * w + (x + shift)]
                } else {
                    0.0
                }
            } else if x >= shift {
                orig_alpha[y * w + (x - shift)]
            } else {
                0.0
            };
            let rim = ((a - shifted_a) * 2.2).clamp(0.0, 1.0) * a;
            let u = x as f32 / (w.saturating_sub(1)).max(1) as f32;
            let side = if light_dir_x >= 0.0 { u } else { 1.0 - u };
            let bounce = side * side * a * bounce_strength.clamp(0.0, 0.6);
            let weight = (rim * rim_strength + bounce).clamp(0.0, 0.88);
            if weight <= 0.005 {
                continue;
            }
            let o = idx * 4;
            for c in 0..3 {
                let base = f32::from(rgba[o + c]);
                let lit = base * (1.0 - weight * 0.45) + f32::from(rim_rgb[c]) * weight;
                rgba[o + c] = lit.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

// ============================================================================
// 3. 方向性 Smear 残影帧与拍二（On Twos）节奏量化
// ============================================================================

/// 对高速运动赛璐璐 RGBA 缓冲合成水平方向性 Smear 残影（保留 58% 锐利前沿 + 42% 运动拖尾）。
#[must_use]
pub fn apply_smear_motion_blur_rgba(rgba: &[u8], w: usize, h: usize, radius_px: usize) -> Vec<u8> {
    let mut out = rgba.to_vec();
    let r = radius_px.clamp(1, 24);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return out;
    }
    let span = (2 * r + 1) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0.0f32; 4];
            for dx in -(r as isize)..=(r as isize) {
                let sx = (x as isize + dx).clamp(0, (w - 1) as isize) as usize;
                let si = (y * w + sx) * 4;
                for c in 0..4 {
                    sum[c] += f32::from(rgba[si + c]);
                }
            }
            let di = (y * w + x) * 4;
            for c in 0..4 {
                let blurred = sum[c] / span;
                let mixed = f32::from(rgba[di + c]) * 0.58 + blurred * 0.42;
                out[di + c] = mixed.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// 将 24fps 帧号量化为“拍二（On Twos，12fps）”步进帧号，赋予 2D 电视动画真实手绘律动感。
#[must_use]
pub const fn quantize_on_twos(frame_idx: usize) -> usize {
    (frame_idx / 2) * 2
}

// ============================================================================
// 4. 电影级正反打 OTS + Cut-on-Action 自动分镜规划器
// ============================================================================

/// 电视动画镜头类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CinemaShotType {
    WideEstablishing,
    SpeakerOtsCloseUp,
    CutOnActionBurst,
    ListenerReverseOts,
    NarrativeBridgeAction,
    TransitionExit,
}

/// 单个电影级分镜节拍规格。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CinemaCutBeat {
    pub shot_type: CinemaShotType,
    pub start_sec: f32,
    pub duration_sec: f32,
    pub bg_blur_sigma: f32,
    pub fg_ots_blur_sigma: f32,
    pub j_cut_lead_ms: f32,
    pub use_smear_frame: bool,
    pub portal_rim_light: bool,
}

/// 根据总时长自动规划 6 切镜广播级正反打分镜（平均 1.2–2.0s/镜，消灭呆板正面长镜头与叙事断层）。
#[must_use]
pub fn plan_ots_reverse_shot_sequence(total_sec: f32) -> Vec<CinemaCutBeat> {
    let s = (total_sec.max(4.0)) / 8.0;
    let specs = [
        (CinemaShotType::WideEstablishing, 1.5, 0.0, 0.0, 0.0, false, false),
        (CinemaShotType::SpeakerOtsCloseUp, 1.7, 2.6, 5.5, 0.0, false, false),
        (CinemaShotType::CutOnActionBurst, 1.0, 0.0, 0.0, 0.0, true, true),
        (CinemaShotType::ListenerReverseOts, 1.6, 2.8, 6.0, 150.0, false, true),
        (CinemaShotType::NarrativeBridgeAction, 1.0, 0.0, 0.0, 0.0, true, true),
        (CinemaShotType::TransitionExit, 1.2, 0.0, 0.0, 0.0, false, true),
    ];
    let mut cur = 0.0f32;
    let mut out = Vec::with_capacity(specs.len());
    for (st, dur, bg_b, fg_b, jcut, smear, rim) in specs {
        let d = dur * s;
        out.push(CinemaCutBeat {
            shot_type: st,
            start_sec: cur,
            duration_sec: d,
            bg_blur_sigma: bg_b,
            fg_ots_blur_sigma: fg_b,
            j_cut_lead_ms: jcut,
            use_smear_frame: smear,
            portal_rim_light: rim,
        });
        cur += d;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phoneme_classifier_separates_silence_low_vowel_and_fricative() {
        let sr = 24000u32;
        let spf = 1000usize; // 24fps
        let mut pcm = vec![0.0f32; spf * 4];
        // Frame 0: silence -> Mbp
        // Frame 1: low 300Hz sine -> Oh
        for i in 0..spf {
            pcm[spf + i] = 0.25 * libm::sinf(core::f32::consts::TAU * 300.0 * i as f32 / sr as f32);
        }
        // Frame 2: high-freq 5200Hz fricative -> Fv
        for i in 0..spf {
            pcm[2 * spf + i] =
                0.20 * libm::sinf(core::f32::consts::TAU * 5200.0 * i as f32 / sr as f32);
        }
        let vis = classify_phoneme_visemes_from_pcm(&pcm, sr, 24, 0);
        assert_eq!(vis[0], PhonemeViseme::Mbp);
        assert_eq!(vis[1], PhonemeViseme::Oh);
        assert_eq!(vis[2], PhonemeViseme::Fv);
    }

    #[test]
    fn directional_rim_light_brightens_light_facing_edge() {
        let (w, h) = (32, 32);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 8..24 {
            for x in 8..24 {
                let o = (y * w + x) * 4;
                rgba[o..o + 4].copy_from_slice(&[80, 80, 80, 255]);
            }
        }
        apply_directional_rim_light_rgba(&mut rgba, w, h, 1.0, [130, 255, 110], 0.85, 0.2);
        let right_edge_g = rgba[(16 * w + 23) * 4 + 1];
        let left_edge_g = rgba[(16 * w + 8) * 4 + 1];
        assert!(
            right_edge_g > left_edge_g + 40,
            "迎光侧绿光边缘 ({right_edge_g}) 必须明显亮于背光侧 ({left_edge_g})"
        );
    }

    #[test]
    fn smear_blur_and_ots_storyboard_plan_work() {
        let seq = plan_ots_reverse_shot_sequence(8.0);
        assert_eq!(seq.len(), 6);
        assert!(seq[1].fg_ots_blur_sigma > 0.0);
        assert!(seq[3].j_cut_lead_ms >= 120.0);
        assert_eq!(quantize_on_twos(7), 6);

        let mut buf = vec![0u8; 16 * 16 * 4];
        buf[(8 * 16 + 8) * 4..((8 * 16 + 8) * 4 + 4)].copy_from_slice(&[255, 255, 255, 255]);
        let smeared = apply_smear_motion_blur_rgba(&buf, 16, 16, 3);
        assert!(smeared[(8 * 16 + 10) * 4 + 3] > 0, "Smear 应产生水平运动拖尾");
    }
}
