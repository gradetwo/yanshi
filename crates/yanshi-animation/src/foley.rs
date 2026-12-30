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
    /// 雨夜窗玻璃细雨与低频环境铺底（适合赛博雨夜、室内咖啡馆、夜景空镜）。
    RainAmbience,
    /// 温暖模拟合成器五度和弦铺底（适合赛博/复古 Motion Graphics 与科技宣传片）。
    SynthPad,
    /// 120 BPM 脉冲模拟合成器低音（适合数据 HUD、动态图形节奏推进）。
    SynthBassPulse,
    /// 赛博/HUD 双音确认提示音（适合仪表激活、按钮弹窗、数据加载完成）。
    UiBeep,
    /// 电影感平滑风切转场音（适合 BlurSlide / ZoomBlur / Wipe 切镜）。
    WhooshTransition,
    /// 2D 角色对话气泡轻快拟声发声（复古动画/游戏对话弹泡同步）。
    SpeechBlip,
    /// 卡通气泡弹出/喜剧感叹音效（高频上滑波普弹跳音）。
    ComicPop,
    /// 港口/灯塔黄铜雾钟余韵（FM 金属钟鸣，适合海港/绘本/回忆开场）。
    HarborBell,
    /// 卡通弹簧弹跳/喜剧绊倒音效（频率颤音滑音，适合追逐喜剧）。
    ComicBoing,
    /// 卡通急促脚步哒哒声（适合奔跑追逐节奏铺底）。
    FootstepPatter,
    /// 科幻/科普水晶和弦提示音（适合矢量形变切换与数据卡片揭示）。
    SciFiChime,
    /// 中国传统五声古琴丝弦拨奏（含温润泛音与吟猱颤音，适合水墨写意动画配乐）。
    GuqinPluck,
    /// 池塘清澈水滴与涟漪荡漾声（适合《小蝌蚪找妈妈》/《牧笛》水墨荷塘意境）。
    WaterRipple,
    /// 盛唐琵琶清脆轮指/弹挑拨弦（适合敦煌飞天壁画乐舞配乐）。
    PipaPluck,
    /// 宋代编磬/玉磬清越空灵余韵（适合工笔花鸟与敦煌天界转场）。
    JadeChime,
    /// 中国戏曲/皮影戏大锣小锣（金属非谐泛音 + 经典上扬/下沉锣音颤动）。
    PekingGong,
    /// 传统戏曲/皮影檀板脆响（短促高辨识度木板击节）。
    ClapperWood,
    /// 单反/胶片机械快门两段咔嚓声（适合 FlashCut、定格切镜与画册翻拍）。
    CameraShutter,
    /// 低频双搏心跳声（lub-dub，适合悬疑推进、特写与情绪张力）。
    Heartbeat,
    /// 干脆脚步踩踏声（适合角色行走循环与入场节奏同步）。
    Footstep,
    /// 清越寺钟/风铃泛音余韵（适合片头揭示、吉卜力/水墨意境收尾）。
    BellChime,
    /// 科幻武器机械上膛/充能咔哒声（适合举枪、机关触发）。
    SciFiGunClick,
    /// 异次元传送枪撕裂爆开音效（充能扫频 + FM 等离子撕裂 + 低频重击 + 噪点余韵）。
    PortalTear,
    /// 虫洞穿越漩涡呼啸音效（钟形包络频率扫荡 + 低频脉动）。
    WarpWhoosh,
    /// 外星怪兽低吼咆哮（共振峰调制喉音 + 湿滑孢子嘶鸣）。
    MonsterRoar,
    /// 车库荧光灯镇流器 60Hz/120Hz 微弱环境底噪。
    FluorescentHum,
    /// 轻快科幻喜剧模拟合成器铺底配乐（适合 Adult Swim/美漫对话背景，配合侧链闪避使用）。
    SciFiUnderscore,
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
        let mut rng = Rng32(0x9E37_79B9u32.wrapping_add((ci as u32 + 1).wrapping_mul(747796405)));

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
            FoleyKind::RainAmbience => {
                let len_sec = if cue.duration_sec > 0.1 { cue.duration_sec } else { dur };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut lp1_l = 0.0f32;
                let mut lp2_l = 0.0f32;
                let mut lp1_r = 0.0f32;
                let mut lp2_r = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.5).min(1.0) * ((len_sec - t) / 0.6).clamp(0.0, 1.0);
                    let nl = rng.next_f32();
                    let nr = rng.next_f32();
                    lp1_l += 0.22 * (nl - lp1_l);
                    lp2_l += 0.03 * (nl - lp2_l);
                    lp1_r += 0.22 * (nr - lp1_r);
                    lp2_r += 0.03 * (nr - lp2_r);
                    let drop_phase = (t * 7.5 + ci as f32 * 0.23).fract();
                    let drop = (-drop_phase * 55.0).exp()
                        * (tau * (1550.0 + ((ci % 5) as f32) * 190.0) * pitch * t).sin()
                        * 0.07;
                    left[start_idx + i] += ((lp1_l - lp2_l) * 0.36 + lp2_l * 0.20 + drop) * env * gl;
                    right[start_idx + i] += ((lp1_r - lp2_r) * 0.36 + lp2_r * 0.20 + drop * 0.8) * env * gr;
                }
            }
            FoleyKind::SynthPad => {
                let len_sec = if cue.duration_sec > 0.1 { cue.duration_sec } else { dur };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let root = 110.0 * pitch;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.65).min(1.0) * ((len_sec - t) / 0.85).clamp(0.0, 1.0);
                    let lfo = 0.55 + 0.45 * (tau * 0.35 * t).sin();
                    let sl = (tau * root * t).sin() * 0.36
                        + (tau * root * 1.004 * t).sin() * 0.22
                        + (tau * root * 1.498 * t).sin() * 0.22
                        + (tau * root * 2.0 * t).sin() * 0.14 * lfo;
                    let sr_sig = (tau * root * t).sin() * 0.36
                        + (tau * root * 0.996 * t).sin() * 0.22
                        + (tau * root * 1.502 * t).sin() * 0.22
                        + (tau * root * 2.0 * t).sin() * 0.14 * lfo;
                    left[start_idx + i] += sl * 0.48 * env * gl;
                    right[start_idx + i] += sr_sig * 0.48 * env * gr;
                }
            }
            FoleyKind::SynthBassPulse => {
                let len_sec = if cue.duration_sec > 0.1 { cue.duration_sec } else { 4.0 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let base_f = 55.0 * pitch;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.12).min(1.0) * ((len_sec - t) / 0.3).clamp(0.0, 1.0);
                    let beat_t = (t * 2.0).fract();
                    let gate = (-beat_t * 7.2).exp();
                    let s = ((tau * base_f * t).sin() * 0.65
                        + (tau * base_f * 2.0 * t).sin() * 0.28 * gate
                        + (tau * base_f * 3.0 * t).sin() * 0.12 * gate * gate)
                        * gate
                        * 0.58
                        * env;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::UiBeep => {
                let len_sec = if cue.duration_sec > 0.03 { cue.duration_sec } else { 0.18 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.006).min(1.0) * (-t * 20.0).exp();
                    let f = if t < 0.06 { 880.0 * pitch } else { 1318.5 * pitch };
                    let s = ((tau * f * t).sin() * 0.72 + (tau * f * 2.0 * t).sin() * 0.18) * env * 0.52;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::WhooshTransition => {
                let len_sec = if cue.duration_sec > 0.05 { cue.duration_sec } else { 0.45 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut lp1 = 0.0f32;
                let mut lp2 = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let norm = (t / len_sec).clamp(0.0, 1.0);
                    let bell = (std::f32::consts::PI * norm).sin();
                    let cutoff = 0.04 + 0.30 * bell;
                    let wn = rng.next_f32();
                    lp1 += cutoff * (wn - lp1);
                    lp2 += (cutoff * 0.35) * (lp1 - lp2);
                    let s = ((lp1 - lp2) * 1.15 + (tau * (180.0 + 440.0 * norm) * pitch * t).sin() * 0.14) * bell * 0.62;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::SpeechBlip => {
                let len_sec = if cue.duration_sec > 0.05 { cue.duration_sec } else { 0.9 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let syl = (t * 10.5).floor() as u32;
                    let st = (t * 10.5).fract();
                    let env = (st / 0.08).min(1.0) * (-st * 7.5).exp();
                    let fade_out = ((len_sec - t) / 0.08).clamp(0.0, 1.0);
                    let f = (380.0 + ((syl.wrapping_mul(73) + ci as u32 * 19) % 5) as f32 * 52.0) * pitch;
                    let s = ((tau * f * t).sin() * 0.65
                        + (tau * f * 2.0 * t).sin() * 0.25
                        + (tau * f * 3.0 * t).sin() * 0.10)
                        * env
                        * fade_out
                        * 0.45;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::ComicPop => {
                let len_sec = if cue.duration_sec > 0.03 { cue.duration_sec } else { 0.16 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.005).min(1.0) * (-t * 28.0).exp();
                    let f = (260.0 + t * 2300.0) * pitch;
                    let s = ((tau * f * t).sin() * 0.8 + (tau * f * 1.5 * t).sin() * 0.2) * env * 0.68;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::HarborBell => {
                let len_sec = if cue.duration_sec > 0.1 { cue.duration_sec } else { 2.2 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let f = 293.66 * pitch;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.012).min(1.0) * (-t * 1.65).exp();
                    let mod_sig = (tau * f * 2.41 * t).sin() * (-t * 3.5).exp() * 1.8;
                    let s = ((tau * f * t + mod_sig).sin() * 0.58
                        + (tau * f * 2.0 * t).sin() * 0.24 * (-t * 2.6).exp()
                        + (tau * f * 3.12 * t).sin() * 0.12 * (-t * 4.5).exp())
                        * env
                        * 0.62;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::ComicBoing => {
                let len_sec = if cue.duration_sec > 0.08 { cue.duration_sec } else { 0.52 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut phase = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.008).min(1.0) * (-t * 5.2).exp();
                    let vib = (tau * 18.0 * t).sin() * 75.0 * (-t * 2.5).exp();
                    let freq = (190.0 + 280.0 * (t / len_sec) + vib).max(60.0) * pitch;
                    phase += tau * freq / sr as f32;
                    let s = (phase.sin() * 0.72 + (phase * 2.0).sin() * 0.22) * env * 0.70;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::FootstepPatter => {
                let len_sec = if cue.duration_sec > 0.1 { cue.duration_sec } else { 2.0 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let step_hz = 6.5 * pitch;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let fade = (t / 0.1).min(1.0) * ((len_sec - t) / 0.15).clamp(0.0, 1.0);
                    let st = (t * step_hz).fract();
                    let hit = (-st * 42.0).exp();
                    let thud = (tau * 145.0 * pitch * t).sin() * 0.55 + rng.next_f32() * 0.35;
                    let s = thud * hit * fade * 0.48;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::SciFiChime => {
                let len_sec = if cue.duration_sec > 0.08 { cue.duration_sec } else { 0.85 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let f = 587.33 * pitch;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.01).min(1.0) * (-t * 4.0).exp();
                    let s = ((tau * f * t).sin() * 0.45
                        + (tau * f * 1.498 * t).sin() * 0.30
                        + (tau * f * 2.0 * t).sin() * 0.20 * (-t * 5.5).exp())
                        * env
                        * 0.58;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::GuqinPluck => {
                let len_sec = if cue.duration_sec > 0.15 { cue.duration_sec } else { 2.4 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let f0 = 220.0 * pitch;
                let mut phase = 0.0f32;
                let mut lp = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let atk = (t / 0.014).min(1.0);
                    let decay = (-t * 1.45).exp();
                    // 传统古琴吟猱微滑音与轻柔揉弦
                    let slide = 1.0 - 0.022 * (-t * 18.0).exp();
                    let yin = 1.0 + 0.0045 * (tau * 4.2 * t).sin() * (t / 0.25).min(1.0);
                    let freq = f0 * slide * yin;
                    phase += tau * freq / sr as f32;
                    // 丝弦拨动瞬态摩擦音
                    lp += 0.16 * (rng.next_f32() - lp);
                    let pluck_noise = lp * (-t * 52.0).exp() * 0.22;
                    let body = phase.sin() * 0.56
                        + (phase * 2.0).sin() * 0.26 * (-t * 2.3).exp()
                        + (phase * 3.0).sin() * 0.12 * (-t * 3.8).exp()
                        + (phase * 4.0).sin() * 0.06 * (-t * 5.4).exp();
                    let s = (body + pluck_noise) * atk * decay * 0.64;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::WaterRipple => {
                let len_sec = if cue.duration_sec > 0.08 { cue.duration_sec } else { 0.42 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut phase = 0.0f32;
                let mut lp = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let u = t / len_sec;
                    // 水珠入池上扬气泡共振（520Hz -> 1240Hz）
                    let chirp_f = (520.0 + 720.0 * (1.0 - (-t * 22.0).exp())) * pitch;
                    phase += tau * chirp_f / sr as f32;
                    let drop_env = (t / 0.004).min(1.0) * (-t * 19.0).exp();
                    let bubble = phase.sin() * drop_env * 0.62;
                    // 涟漪轻漾水纹微噪
                    lp += 0.09 * (rng.next_f32() - lp);
                    let lap = lp * (1.0 - u).powf(1.8) * (u / 0.15).min(1.0) * 0.18;
                    let s = bubble + lap;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::PipaPluck => {
                let len_sec = if cue.duration_sec > 0.1 { cue.duration_sec } else { 1.15 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let f0 = 329.63 * pitch;
                let mut lp = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let atk = (t / 0.004).min(1.0);
                    let dec = (-t * 4.2).exp();
                    // 义甲弹挑瞬态清脆声
                    lp += 0.35 * (rng.next_f32() - lp);
                    let pick = lp * (-t * 85.0).exp() * 0.42;
                    // 琵琶明亮高次泛音 + 轻微轮指颤动
                    let trem = 0.88 + 0.12 * (tau * 11.5 * t).sin();
                    let body = ((tau * f0 * t).sin() * 0.48
                        + (tau * f0 * 2.0 * t).sin() * 0.32 * (-t * 2.0).exp()
                        + (tau * f0 * 3.01 * t).sin() * 0.18 * (-t * 3.6).exp()
                        + (tau * f0 * 4.98 * t).sin() * 0.09 * (-t * 5.2).exp())
                        * trem;
                    let s = (body + pick) * atk * dec * 0.68;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::JadeChime => {
                let len_sec = if cue.duration_sec > 0.15 { cue.duration_sec } else { 2.6 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let f0 = 880.0 * pitch;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let atk = (t / 0.008).min(1.0);
                    let dec = (-t * 1.55).exp();
                    let shimmer = 0.92 + 0.08 * (tau * 3.8 * t).sin();
                    let s = ((tau * f0 * t).sin() * 0.52
                        + (tau * f0 * 2.756 * t).sin() * 0.24 * (-t * 2.4).exp()
                        + (tau * f0 * 4.12 * t).sin() * 0.12 * (-t * 4.2).exp())
                        * shimmer
                        * atk
                        * dec
                        * 0.56;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::PekingGong => {
                let len_sec = if cue.duration_sec > 0.15 { cue.duration_sec } else { 1.45 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut ph1 = 0.0f32;
                let mut ph2 = 0.0f32;
                let mut ph3 = 0.0f32;
                let mut lp = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let atk = (t / 0.006).min(1.0);
                    let dec = (-t * 2.35).exp();
                    // 戏曲锣标志性下滑再微扬音高轨迹
                    let bend = 1.0 - 0.14 * (1.0 - (-t * 6.5).exp()) + 0.03 * (tau * 5.2 * t).sin() * (-t * 1.8).exp();
                    let f0 = 265.0 * pitch * bend;
                    ph1 += tau * f0 / sr as f32;
                    ph2 += tau * (f0 * 1.47) / sr as f32;
                    ph3 += tau * (f0 * 2.18) / sr as f32;
                    lp += 0.30 * (rng.next_f32() - lp);
                    let crash = lp * (-t * 16.0).exp() * 0.45;
                    let metal = ph1.sin() * 0.44 + ph2.sin() * 0.30 + ph3.sin() * 0.22;
                    let s = (metal + crash).tanh() * atk * dec * 0.68;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::ClapperWood => {
                let len_sec = if cue.duration_sec > 0.03 { cue.duration_sec } else { 0.14 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.002).min(1.0) * (-t * 48.0).exp();
                    let f0 = 1280.0 * pitch;
                    let s = ((tau * f0 * t).sin() * 0.55
                        + (tau * f0 * 1.62 * t).sin() * 0.30
                        + rng.next_f32() * 0.25)
                        * env
                        * 0.72;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::CameraShutter => {
                let len_sec = if cue.duration_sec > 0.03 { cue.duration_sec } else { 0.16 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let click1 = (-t * 140.0).exp() * (rng.next_f32() * 0.7 + (tau * 2400.0 * pitch * t).sin() * 0.3);
                    let t2 = (t - 0.055).max(0.0);
                    let click2 = if t >= 0.055 {
                        (-t2 * 110.0).exp() * (rng.next_f32() * 0.6 + (tau * 1850.0 * pitch * t2).sin() * 0.4) * 0.85
                    } else {
                        0.0
                    };
                    let s = (click1 + click2) * 0.75;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::Heartbeat => {
                let len_sec = if cue.duration_sec > 0.05 { cue.duration_sec } else { 0.65 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let lub = (t / 0.015).min(1.0) * (-t * 18.0).exp() * (tau * (58.0 - 18.0 * t).max(32.0) * pitch * t).sin();
                    let t2 = (t - 0.22).max(0.0);
                    let dub = if t >= 0.22 {
                        (t2 / 0.012).min(1.0) * (-t2 * 22.0).exp() * (tau * (50.0 - 14.0 * t2).max(28.0) * pitch * t2).sin() * 0.72
                    } else {
                        0.0
                    };
                    let s = (lub + dub) * 0.90;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::Footstep => {
                let len_sec = if cue.duration_sec > 0.03 { cue.duration_sec } else { 0.14 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let thud = (-t * 42.0).exp() * (tau * 115.0 * pitch * t).sin() * 0.55;
                    let scuff = (-t * 55.0).exp() * rng.next_f32() * 0.45;
                    let s = (thud + scuff) * 0.75;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::BellChime => {
                let len_sec = if cue.duration_sec > 0.1 { cue.duration_sec } else { 1.6 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let f0 = 880.0 * pitch;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let atk = (t / 0.004).min(1.0);
                    let s = atk
                        * ((tau * f0 * t).sin() * (-t * 2.2).exp() * 0.55
                            + (tau * f0 * 2.0 * t).sin() * (-t * 3.8).exp() * 0.25
                            + (tau * f0 * 2.756 * t).sin() * (-t * 5.2).exp() * 0.15
                            + (tau * f0 * 4.07 * t).sin() * (-t * 7.5).exp() * 0.08)
                        * 0.72;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::SciFiGunClick => {
                let len_sec = if cue.duration_sec > 0.05 { cue.duration_sec } else { 0.22 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let click = (-t * 95.0).exp() * ((tau * 1850.0 * pitch * t).sin() * 0.5 + rng.next_f32() * 0.4);
                    let chirp = if t > 0.05 {
                        let td = t - 0.05;
                        (-td * 16.0).exp() * (tau * (620.0 + 1800.0 * td) * pitch * td).sin() * 0.45
                    } else { 0.0 };
                    let s = (click + chirp) * 0.78;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::PortalTear => {
                let len_sec = if cue.duration_sec > 0.3 { cue.duration_sec } else { 2.2 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut ph_rip = 0.0f32;
                let mut ph_sub = 0.0f32;
                let mut lp = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let chg = (t / 0.09).min(1.0) * (-(t - 0.09).max(0.0) * 35.0).exp()
                        * (tau * (440.0 + 1900.0 * (t / 0.10).min(1.0)) * pitch * t).sin() * 0.24;
                    let mut rip = 0.0f32;
                    let mut sub = 0.0f32;
                    let mut nz = 0.0f32;
                    if t >= 0.14 {
                        let td = t - 0.14;
                        let env = (1.0 - (-td * 100.0).exp()) * (-td * 1.9).exp();
                        let sf = (170.0 + 2200.0 * (-td * 4.8).exp() + 88.0 * (tau * 16.0 * td).sin()) * pitch;
                        ph_rip += tau * sf / sr as f32;
                        rip = 0.60 * env * (2.1 * ph_rip.sin()).tanh();
                        let sub_f = (110.0 * (-td * 2.5).exp() + 38.0) * pitch;
                        ph_sub += tau * sub_f / sr as f32;
                        sub = 0.68 * (-td * 3.4).exp() * ph_sub.sin();
                        let raw_n = rng.next_f32();
                        lp += 0.25 * (raw_n - lp);
                        nz = 0.30 * env * (raw_n * 0.35 + lp * 0.85);
                    }
                    let s = ((chg + rip + sub + nz) * 1.05).tanh();
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::WarpWhoosh => {
                let len_sec = if cue.duration_sec > 0.3 { cue.duration_sec } else { 1.5 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut ph = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let u = (t / len_sec).clamp(0.0, 1.0);
                    let env = (u * std::f32::consts::PI).sin().powf(1.35);
                    let f_cur = (120.0 + 1850.0 * (u * std::f32::consts::PI).sin().powi(2)) * pitch;
                    ph += tau * f_cur / sr as f32;
                    let sub = (tau * (55.0 + 38.0 * (u * std::f32::consts::PI).sin()) * t).sin();
                    let s = (env * (0.48 * ph.sin() + 0.42 * sub + 0.16 * rng.next_f32())).tanh();
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::MonsterRoar => {
                let len_sec = if cue.duration_sec > 0.3 { cue.duration_sec } else { 2.4 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                let mut ph = 0.0f32;
                let mut lp = 0.0f32;
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let u = (t / len_sec).clamp(0.0, 1.0);
                    let env = (u / 0.12).min(1.0) * ((1.0 - u) / 0.25).min(1.0);
                    let growl_f = (92.0 - 28.0 * u + 16.0 * (tau * 23.0 * t).sin()) * pitch;
                    ph += tau * growl_f / sr as f32;
                    let raw = rng.next_f32();
                    lp += 0.18 * (raw - lp);
                    let formant = (2.8 * ph.sin() + 1.4 * (ph * 2.13).sin()).tanh();
                    let s = env * (0.62 * formant + 0.38 * lp) * 0.85;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::FluorescentHum => {
                let len_sec = if cue.duration_sec > 0.2 { cue.duration_sec } else { 4.0 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.2).min(1.0) * ((len_sec - t) / 0.2).clamp(0.0, 1.0);
                    let s = env * ((tau * 120.0 * t).sin() * 0.65 + (tau * 60.0 * t).sin() * 0.35) * 0.18;
                    left[start_idx + i] += s * gl;
                    right[start_idx + i] += s * gr;
                }
            }
            FoleyKind::SciFiUnderscore => {
                let len_sec = if cue.duration_sec > 0.5 { cue.duration_sec } else { 8.0 };
                let n = ((len_sec * sr as f32) as usize).min(total_samples.saturating_sub(start_idx));
                // Quirky Adult Swim-inspired minor sci-fi synth bass + plucky arpeggio @ 126 BPM
                let notes = [110.0f32, 130.81, 146.83, 155.56, 146.83, 130.81, 98.0, 110.0];
                let step_dur = 60.0 / 126.0 / 2.0; // 8th-note groove
                for i in 0..n {
                    let t = i as f32 / sr as f32;
                    let env = (t / 0.35).min(1.0) * ((len_sec - t) / 0.5).clamp(0.0, 1.0);
                    let step_idx = (t / step_dur) as usize;
                    let step_t = t - step_idx as f32 * step_dur;
                    let f0 = notes[step_idx % notes.len()] * pitch;
                    let pluck = (-step_t * 14.0).exp();
                    let bass = (tau * f0 * t).sin() * 0.55 + (tau * f0 * 2.0 * t).sin() * 0.20;
                    let arp = (tau * f0 * 4.0 * t).sin() * pluck * 0.22;
                    let s = env * (bass * (0.4 + 0.6 * pluck) + arp) * 0.32;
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
        ..Default::default()
    })
}

/// 构建 `ffmpeg atempo` 串联滤镜字符串（单级安全范围 `[0.5, 2.0]`，自动拆分以支持任意倍率）。
pub fn build_atempo_filter_chain(tempo: f32) -> String {
    let mut rem = tempo.clamp(0.25, 4.0);
    let mut parts = Vec::new();
    while rem > 2.0 {
        parts.push("atempo=2.0".to_string());
        rem *= 0.5;
    }
    while rem < 0.5 {
        parts.push("atempo=0.5".to_string());
        rem *= 2.0;
    }
    parts.push(format!("atempo={rem:.4}"));
    parts.join(",")
}

/// 调用 `ffmpeg atempo` 对 WAV 配音进行**保音高**变速处理（避免线性重采样导致的音调变尖/变粗）。
pub fn time_stretch_wav_pitch_safe(
    input_wav: &Path,
    output_wav: &Path,
    tempo: f32,
    sample_rate: u32,
) -> Result<(), String> {
    if let Some(parent) = output_wav.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create output dir {}: {e}", parent.display()))?;
        }
    }
    let filter = build_atempo_filter_chain(tempo);
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-i",
            &input_wav.to_string_lossy(),
            "-af",
            &filter,
            "-ar",
            &sample_rate.max(8000).to_string(),
            "-ac",
            "1",
            &output_wav.to_string_lossy(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("spawn ffmpeg atempo: {e}"))?;
    if !status.success() {
        return Err(format!("ffmpeg atempo failed with status {status}"));
    }
    Ok(())
}

/// 广播级侧链闪避混音器（Sidechain Ducking Mixer）：
/// 当干声对白 `dialogue_mono` 发声时，平滑压低背景配乐/环境底噪 `bed_mono`（`duck_gain` 如 `0.28`），
/// 对白停顿或动作爆发时平滑回升，彻底消除“干瘪无配乐”或“配乐盖过人声”的问题。
pub fn mix_dialogue_with_ducking(
    dialogue_mono: &[f32],
    bed_mono: &[f32],
    sample_rate: u32,
    duck_gain: f32,
    attack_sec: f32,
    release_sec: f32,
) -> Vec<f32> {
    let n = dialogue_mono.len().max(bed_mono.len());
    let sr = sample_rate.max(8000) as f32;
    let atk_a = 1.0 - (-2.3026 / (attack_sec.max(0.005) * sr)).exp();
    let rel_a = 1.0 - (-2.3026 / (release_sec.max(0.02) * sr)).exp();
    let floor_g = duck_gain.clamp(0.05, 1.0);
    let mut env = 0.0f32;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let d = dialogue_mono.get(i).copied().unwrap_or(0.0);
        let b = bed_mono.get(i).copied().unwrap_or(0.0);
        let mag = d.abs();
        let coeff = if mag > env { atk_a } else { rel_a };
        env += coeff * (mag - env);
        let voice_active = ((env - 0.015) / 0.045).clamp(0.0, 1.0);
        let g = 1.0 - voice_active * (1.0 - floor_g);
        out.push((d + b * g).clamp(-1.0, 1.0));
    }
    out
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
            FoleyCue::new(FoleyKind::RainAmbience, 0.0).duration(1.5).gain(0.25),
            FoleyCue::new(FoleyKind::SynthPad, 0.0).duration(1.5).gain(0.3),
            FoleyCue::new(FoleyKind::SynthBassPulse, 0.0).duration(1.5).gain(0.35),
            FoleyCue::new(FoleyKind::UiBeep, 0.3),
            FoleyCue::new(FoleyKind::WhooshTransition, 0.5),
            FoleyCue::new(FoleyKind::SpeechBlip, 0.7).duration(0.5),
            FoleyCue::new(FoleyKind::ComicPop, 0.9),
            FoleyCue::new(FoleyKind::HarborBell, 0.1).duration(1.2),
            FoleyCue::new(FoleyKind::CameraShutter, 0.35),
            FoleyCue::new(FoleyKind::Heartbeat, 0.55),
            FoleyCue::new(FoleyKind::Footstep, 0.85),
            FoleyCue::new(FoleyKind::BellChime, 0.4).duration(1.0),
        ];
        let clip = render_foley_wav(&cues, 1.5, &out).expect("render foley wav");
        assert_eq!(clip.path, out.to_string_lossy());
        let bytes = std::fs::read(&out).expect("read wav");
        assert!(bytes.len() > 44 + 44100 * 4);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
    }

    #[test]
    fn atempo_filter_chain_handles_wide_range() {
        assert_eq!(build_atempo_filter_chain(1.25), "atempo=1.2500");
        assert_eq!(build_atempo_filter_chain(3.0), "atempo=2.0,atempo=1.5000");
        assert_eq!(build_atempo_filter_chain(0.3), "atempo=0.5,atempo=0.6000");
    }

    #[test]
    fn sci_fi_foley_and_sidechain_ducking_work() {
        let out = std::env::temp_dir().join("yanshi_test_scifi_foley.wav");
        let cues = vec![
            FoleyCue::new(FoleyKind::SciFiGunClick, 0.05),
            FoleyCue::new(FoleyKind::PortalTear, 0.2).duration(1.0),
            FoleyCue::new(FoleyKind::WarpWhoosh, 0.5).duration(0.8),
            FoleyCue::new(FoleyKind::MonsterRoar, 0.3).duration(0.9),
            FoleyCue::new(FoleyKind::FluorescentHum, 0.0).duration(1.2),
            FoleyCue::new(FoleyKind::SciFiUnderscore, 0.0).duration(1.2),
        ];
        let _ = render_foley_wav(&cues, 1.5, &out).expect("render scifi foley");
        let _ = std::fs::remove_file(&out);

        // Ducking reduces bed during loud speech and restores it during silence
        let mut dlg = vec![0.0f32; 4800];
        for s in &mut dlg[0..2400] { *s = 0.4; }
        let bed = vec![0.2f32; 4800];
        let mixed = mix_dialogue_with_ducking(&dlg, &bed, 24000, 0.25, 0.01, 0.05);
        // During speech (around sample 1200), bed should be ducked near 0.2 * 0.25 = 0.05 -> total ~0.45
        assert!(mixed[1200] < 0.50, "expected ducked mix, got {}", mixed[1200]);
        // During silence (end), bed should recover near 0.20
        assert!(mixed[4700] > 0.14, "expected recovered bed, got {}", mixed[4700]);
    }
}
