//! 纯 Rust 零依赖程序化动作音效 / 拟音合成器（Foley & Ambient SFX）：
//! 让 AI Agent 无需外部音频素材或手写底层 PCM，即可按镜头时间戳精准对齐
//! 拔剑、斩击、重击冲击、水墨泼洒、竹林风声、木鱼/竹梆等立体声音效，直接输出 `AudioClip`。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::export::AudioClip;

/// 内置程序化音效类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FoleyKind {
    /// 贯穿全片的竹林微风/宣纸氛围底噪（适合 3–15 秒长持续铺底）。
    BambooWind,
    /// 金属长剑出鞘/收剑清鸣（高频金属泛音 + 摩擦滑音）。
    SwordUnsheathe,
    /// 高速剑气破空斩击（带通滤波瞬态风噪 + 锐利金属啸叫）。
    SwordSlash,
    /// Sakuga 冲击帧低频重击（Sub-bass 下潜 + 瞬态冲击噪声）。
    ImpactBoom,
    /// 水墨泼洒/湿墨飞溅（多簇短促水滴共振）。
    InkSplash,
    /// 日式/武侠竹筒敲击（鹿威/木梆清脆共鸣，适合转场或定格收尾）。
    BambooClack,
}

/// 单个时间轴音效事件。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FoleyCue {
    pub kind: FoleyKind,
    /// 触发时刻（秒）。
    pub time_sec: f32,
    /// 可选持续时长（秒；对 `BambooWind` 有效，其它瞬态音效可填 `0.0` 使用默认时长）。
    #[serde(default)]
    pub duration_sec: f32,
    /// 音量增益（0.0..=2.0，默认 0.8）。
    #[serde(default = "default_gain")]
    pub gain: f32,
    /// 音高倍率（0.5..=2.0，默认 1.0）。
    #[serde(default = "default_pitch")]
    pub pitch: f32,
    /// 立体声声像（-1.0 左声道 .. 0.0 居中 .. +1.0 右声道）。
    #[serde(default)]
    pub pan: f32,
}

fn default_gain() -> f32 {
    0.8
}
fn default_pitch() -> f32 {
    1.0
}

impl FoleyCue {
    pub fn new(kind: FoleyKind, time_sec: f32) -> Self {
        Self {
            kind,
            time_sec,
            duration_sec: 0.0,
            gain: 0.8,
            pitch: 1.0,
            pan: 0.0,
        }
    }

    pub fn duration(mut self, sec: f32) -> Self {
        self.duration_sec = sec.max(0.0);
        self
    }

    pub fn gain(mut self, g: f32) -> Self {
        self.gain = g.clamp(0.0, 2.5);
        self
    }

    pub fn pitch(mut self, p: f32) -> Self {
        self.pitch = p.clamp(0.4, 2.5);
        self
    }

    pub fn pan(mut self, p: f32) -> Self {
        self.pan = p.clamp(-1.0, 1.0);
        self
    }
}

/// 确定性 xorshift32 白噪声生成器（保证音频渲染 100% 可复现）。
struct Rng32(u32);
impl Rng32 {
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        ((x as f32) / (u32::MAX as f32)) * 2.0 - 1.0
    }
}

/// 将一组 `FoleyCue` 合成 44.1kHz 16-bit 立体声 WAV 文件，并直接返回可接入 `ShotSequence.audio_tracks` 的 `AudioClip`。
pub fn render_foley_wav(
    cues: &[FoleyCue],
    total_duration_sec: f32,
    output_wav: impl AsRef<Path>,
) -> Result<AudioClip, String> {
    let sr = 44_100u32;
    let dur = total_duration_sec.max(0.25);
    let total_samples = (dur * sr as f32).ceil() as usize;
    let mut left = vec![0.0f32; total_samples];
    let mut right = vec![0.0f32; total_samples];
    let tau = std::f32::consts::TAU;

    for (ci, cue) in cues.iter().enumerate() {
        let start_idx = ((cue.time_sec.max(0.0) * sr as f32).round() as usize).min(total_samples);
        let gain = cue.gain.clamp(0.0, 2.5);
        let pitch = cue.pitch.clamp(0.4, 2.5);
        let pan = cue.pan.clamp(-1.0, 1.0);
        let gl = gain * ((1.0 - pan) * 0.5).sqrt();
        let gr = gain * ((1.0 + pan) * 0.5).sqrt();
        let mut rng = Rng32(0x9E37_79B9u32.wrapping_add((ci as u32 + 1) * 747796405));

        match cue.kind {
            FoleyKind::BambooWind => {
                let len_sec = if cue.duration_sec > 0.1 { cue.duration_sec } else { dur };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut lp_l = 0.0f32;
                let mut lp_r = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.6).min(1.0) * ((len_sec - t) / 0.8).clamp(0.0, 1.0);
                    let gust = 0.55 + 0.45 * (t * 0.85 * tau).sin() * (t * 0.31 * tau).cos();
                    let cutoff = 0.025 + 0.035 * gust;
                    lp_l += cutoff * (rng.next_f32() - lp_l);
                    lp_r += cutoff * (rng.next_f32() - lp_r);
                    // 极淡远山竹笛/风鸣共振
                    let flute = (tau * 293.66 * pitch * t).sin() * 0.045 * (0.5 + 0.5 * (t * 0.42 * tau).sin());
                    left[start_idx + i] += (lp_l * 0.42 + flute) * env * gl;
                    right[start_idx + i] += (lp_r * 0.42 + flute) * env * gr;
                }
            }
            FoleyKind::SwordUnsheathe => {
                let len_sec = if cue.duration_sec > 0.05 { cue.duration_sec } else { 0.72 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut bp = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let u = t / len_sec;
                    let env = (t / 0.025).min(1.0) * (1.0 - u).powf(1.8);
                    // 金属滑出泛音（频率随拔出微升）
                    let f1 = (1820.0 + u * 620.0) * pitch;
                    let f2 = (3480.0 + u * 980.0) * pitch;
                    let f3 = (5310.0 + u * 420.0) * pitch;
                    let ring = (tau * f1 * t).sin() * 0.32
                        + (tau * f2 * t).sin() * 0.24
                        + (tau * f3 * t).sin() * 0.14;
                    let scrape = rng.next_f32();
                    bp = bp * 0.72 + scrape * 0.28;
                    let s = (ring + (scrape - bp) * 0.25) * env;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::SwordSlash => {
                let len_sec = if cue.duration_sec > 0.05 { cue.duration_sec } else { 0.46 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut lp = 0.0f32;
                let mut prev = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let u = t / len_sec;
                    // 快速尖峰破空包络
                    let env = (u / 0.16).min(1.0) * (1.0 - u).powf(2.1);
                    let noise = rng.next_f32();
                    let cut = (0.08 + (1.0 - u) * 0.42).clamp(0.05, 0.65);
                    lp += cut * (noise - lp);
                    let hp = lp - prev * 0.78;
                    prev = lp;
                    // 剑锋破空高频啸叫
                    let whistle_f = (2600.0 * (1.0 - u * 0.55)) * pitch;
                    let whistle = (tau * whistle_f * t).sin() * 0.22 * (1.0 - u).powf(1.4);
                    let s = (hp * 1.45 + whistle) * env;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::ImpactBoom => {
                let len_sec = if cue.duration_sec > 0.05 { cue.duration_sec } else { 0.68 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut phase = 0.0f32;
                let mut lp = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let u = t / len_sec;
                    // Sub-bass 瞬态下潜 155Hz -> 38Hz
                    let freq = (38.0 + 118.0 * (-t * 14.0).exp()) * pitch;
                    phase += tau * freq / sr as f32;
                    let sub = phase.sin() * (1.0 - u).powf(1.6);
                    let hit_env = (-t * 28.0).exp();
                    lp += 0.18 * (rng.next_f32() - lp);
                    let crack = lp * hit_env * 0.75;
                    let s = (sub * 0.85 + crack).tanh();
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::InkSplash => {
                let len_sec = if cue.duration_sec > 0.05 { cue.duration_sec } else { 0.34 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut lp = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let u = t / len_sec;
                    let env = (u / 0.08).min(1.0) * (1.0 - u).powf(2.4);
                    lp += 0.25 * (rng.next_f32() - lp);
                    let drop1 = (tau * (420.0 + u * 680.0) * pitch * t).sin() * (-t * 22.0).exp();
                    let s = (lp * 0.65 + drop1 * 0.35) * env;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::BambooClack => {
                let len_sec = if cue.duration_sec > 0.05 { cue.duration_sec } else { 0.32 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (-t * 18.0).exp();
                    let f0 = 680.0 * pitch;
                    let s = ((tau * f0 * t).sin() * 0.55
                        + (tau * f0 * 2.13 * t).sin() * 0.28
                        + (tau * f0 * 3.41 * t).sin() * 0.14)
                        * env;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
        }
    }

    // 软限幅防削波（Soft Limiter）
    let mut wav = Vec::with_capacity(44 + total_samples * 4);
    let data_bytes = (total_samples * 4) as u32;
    let riff_size = 36 + data_bytes;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&2u16.to_le_bytes()); // Stereo
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    for i in 0..total_samples {
        let l = (left[i] * 0.85).tanh();
        let r = (right[i] * 0.85).tanh();
        let il = (l * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        let ir = (r * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        wav.extend_from_slice(&il.to_le_bytes());
        wav.extend_from_slice(&ir.to_le_bytes());
    }

    if let Some(parent) = output_wav.as_ref().parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建音频输出目录失败: {e}"))?;
        }
    }
    std::fs::write(output_wav.as_ref(), &wav).map_err(|e| format!("写出程序化音效 WAV 失败: {e}"))?;

    Ok(AudioClip {
        path: output_wav.as_ref().to_string_lossy().into_owned(),
        start_sec: 0.0,
        trim_in_sec: 0.0,
        duration_sec: None,
        volume: 0.92,
        fade_in_sec: 0.05,
        fade_out_sec: 0.4,
        loop_audio: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_foley_wav_generates_valid_stereo_pcm_wav() {
        let out = std::env::temp_dir().join("yanshi_test_foley.wav");
        let cues = vec![
            FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(1.5).gain(0.5),
            FoleyCue::new(FoleyKind::SwordUnsheathe, 0.2),
            FoleyCue::new(FoleyKind::SwordSlash, 0.6).pan(0.3),
            FoleyCue::new(FoleyKind::ImpactBoom, 0.72),
            FoleyCue::new(FoleyKind::BambooClack, 1.1),
        ];
        let clip = render_foley_wav(&cues, 1.5, &out).expect("render foley wav");
        assert_eq!(clip.path, out.to_string_lossy());
        let bytes = std::fs::read(&out).expect("read wav");
        assert!(bytes.len() > 44 + 44100 * 4);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
    }
}
