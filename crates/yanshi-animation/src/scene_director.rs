//! 偃师多角色互动导演编排器（`scene_director`）：
//!
//! 将单角色自动分件 + DQS 软蒙皮 + 表情口型替换 + 多动作状态机升级为**多角色互动场景导演系统**：
//! - 支持在一个场景中同时编排任意数量的 Yanshi 画作角色（自动分件、自动左右镜像朝向、各自独立多动作状态机、
//!   各自独立接地阴影轨与真实 WAV 音频驱动的 5 音素对口型）；
//! - 内置 3 种电影级虚拟摄影机导演模式（`StaticWide` / `FollowLead` 平滑跟随主角 / `TwoShotZoom` 推镜特写）；
//! - 纯 Rust 读取 16-bit PCM WAV 并接入 `broadcast_cinema::classify_phoneme_visemes_from_pcm`（-1 帧视觉提前量）。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::broadcast_cinema::{classify_phoneme_visemes_from_pcm, PhonemeViseme};
use crate::camera::Camera2D;
use crate::keyframe::{AnimTrack, Easing, Keyframe};
use crate::media::load_image_rgba;
use crate::part_splitter::{
    auto_split_character_parts, build_sequenced_skinned_rig_project_ex, generate_facial_swap_frames,
    parse_action_sequence_spec, save_split_parts_to_dir, ActionSegment, CharacterProfile,
    PartSplitConfig,
};
use crate::timeline::{AnimationProject, TrackKind};

/// 场景虚拟摄影机导演模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraDirectorMode {
    StaticWide,
    FollowLead,
    TwoShotZoom,
}

impl Default for CameraDirectorMode {
    fn default() -> Self {
        Self::FollowLead
    }
}

/// 场景中单个可动角色的导演配置。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActorRigSpec {
    pub id: String,
    pub image_path: String,
    #[serde(default)]
    pub profile: CharacterProfile,
    #[serde(default)]
    pub flip_x: bool,
    pub start_x: f32,
    pub ground_y: f32,
    #[serde(default = "default_scale")]
    pub scale: f32,
    #[serde(default = "default_actions")]
    pub actions: String,
    #[serde(default = "default_true")]
    pub facial_acting: bool,
    #[serde(default)]
    pub audio_wav_path: Option<String>,
}

fn default_scale() -> f32 {
    1.0
}
fn default_actions() -> String {
    "idle_wave:72".to_string()
}
fn default_true() -> bool {
    true
}

/// 多角色互动场景导演工程规格。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StudioSceneSpec {
    #[serde(default = "default_title")]
    pub title: String,
    #[serde(default = "default_w")]
    pub width: u32,
    #[serde(default = "default_h")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default)]
    pub bg_image_path: Option<String>,
    #[serde(default)]
    pub camera_mode: CameraDirectorMode,
    /// 多角色最小防重叠间距（像素，默认 235.0，防止追逐时后方角色穿模叠到前方角色身上）。
    #[serde(default = "default_spacing")]
    pub min_actor_spacing_px: f32,
    pub actors: Vec<ActorRigSpec>,
}

fn default_title() -> String {
    "Yanshi Multi-Actor Studio Scene".to_string()
}
fn default_w() -> u32 {
    1280
}
fn default_h() -> u32 {
    720
}
fn default_fps() -> u32 {
    24
}
fn default_spacing() -> f32 {
    235.0
}

/// 纯 Rust 读取标准 16-bit PCM WAV 文件为单声道 `-1.0..=1.0` 浮点采样与采样率。
pub fn read_wav_mono_f32(path: &Path) -> Result<(Vec<f32>, u32), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取 WAV 失败: {e}"))?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("无效的 RIFF/WAVE 音频头".into());
    }
    let mut pos = 12usize;
    let mut channels = 1u16;
    let mut sample_rate = 24_000u32;
    let mut bits_per_sample = 16u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let cid = &bytes[pos..pos + 4];
        let clen = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        pos += 8;
        if pos + clen > bytes.len() {
            break;
        }
        if cid == b"fmt " && clen >= 16 {
            channels = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]).max(1);
            sample_rate = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]).max(8000);
            bits_per_sample = u16::from_le_bytes([bytes[pos + 14], bytes[pos + 15]]);
        } else if cid == b"data" {
            data_slice = Some(&bytes[pos..pos + clen]);
        }
        pos += clen + (clen & 1);
    }

    let data = data_slice.ok_or_else(|| "WAV 文件缺少 data 块".to_string())?;
    if bits_per_sample != 16 {
        return Err(format!("目前仅支持 16-bit PCM WAV，实际为 {bits_per_sample}-bit"));
    }
    let frame_bytes = (channels as usize) * 2;
    let n_frames = data.len() / frame_bytes;
    let mut pcm = Vec::with_capacity(n_frames);
    for i in 0..n_frames {
        let mut acc = 0.0f32;
        for ch in 0..(channels as usize) {
            let o = i * frame_bytes + ch * 2;
            let s = i16::from_le_bytes([data[o], data[o + 1]]) as f32 / 32768.0;
            acc += s;
        }
        pcm.push(acc / channels as f32);
    }
    Ok((pcm, sample_rate))
}

/// 从 WAV 文件提取逐帧 Preston Blair 音素口型序列（-1 帧视觉提前量）。
pub fn extract_wav_visemes(wav_path: &Path, fps: u32) -> Result<Vec<PhonemeViseme>, String> {
    let (pcm, sr) = read_wav_mono_f32(wav_path)?;
    Ok(classify_phoneme_visemes_from_pcm(&pcm, sr, fps, 1))
}

/// 将 `StudioSceneSpec` 一键编排为完整的 `AnimationProject`。
pub fn build_multi_actor_studio_project(
    spec: &StudioSceneSpec,
    work_dir: &Path,
) -> Result<AnimationProject, String> {
    if spec.actors.is_empty() {
        return Err("StudioSceneSpec 至少需要 1 个角色".into());
    }
    std::fs::create_dir_all(work_dir).map_err(|e| format!("创建导演工作目录失败: {e}"))?;

    let mut master_tracks = Vec::new();
    let mut max_total_frames = 24u32;
    let mut lead_x_samples: Vec<(f32, f32)> = Vec::new();

    for (idx, actor) in spec.actors.iter().enumerate() {
        let loaded = load_image_rgba(&actor.image_path)
            .map_err(|e| format!("读取角色 '{}' 原画失败: {e}", actor.id))?;
        let w = loaded.width as usize;
        let h = loaded.height as usize;

        let mut rgba = loaded.pixels.clone();
        if actor.flip_x {
            for y in 0..h {
                for x in 0..(w / 2) {
                    let li = (y * w + x) * 4;
                    let ri = (y * w + (w - 1 - x)) * 4;
                    for c in 0..4 {
                        rgba.swap(li + c, ri + c);
                    }
                }
            }
        }

        let split = auto_split_character_parts(
            &rgba,
            w,
            h,
            PartSplitConfig {
                profile: actor.profile,
                seam_bleed_px: 6,
                ..Default::default()
            },
        );
        let actor_dir = work_dir.join(format!("actor_{}_{}", idx, actor.id));
        let (metas, _) = save_split_parts_to_dir(&rgba, &split, &actor_dir)?;
        let facial_lib = if actor.facial_acting {
            generate_facial_swap_frames(&metas, &actor_dir)?
        } else {
            None
        };

        let wav_visemes = if let Some(ref wp) = actor.audio_wav_path {
            Some(extract_wav_visemes(Path::new(wp), spec.fps)?)
        } else {
            None
        };

        let segs: Vec<ActionSegment> = parse_action_sequence_spec(&actor.actions);
        let char_y = actor.ground_y - (h as f32 * actor.scale);
        let mut sub_proj = build_sequenced_skinned_rig_project_ex(
            &actor.id,
            spec.width,
            spec.height,
            spec.fps,
            if idx == 0 { spec.bg_image_path.as_deref() } else { None },
            &metas,
            actor.start_x,
            char_y,
            actor.scale,
            &segs,
            facial_lib.as_ref(),
        );
        max_total_frames = max_total_frames.max(sub_proj.total_frames);

        if let (Some(ref fac), Some(ref visemes)) = (&facial_lib, &wav_visemes) {
            for tr in &mut sub_proj.tracks {
                if let TrackKind::Rigged { ref mut rig, .. } = tr.content {
                    for att in &mut rig.attachments {
                        if att.bone_id == "head" {
                            if let crate::rig::BoneAttachmentShape::TexturedMesh {
                                ref mut frame_texture_paths,
                                ..
                            } = att.visual
                            {
                                let n = sub_proj.total_frames as usize + 1;
                                let mut paths = Vec::with_capacity(n);
                                for f in 0..n {
                                    let is_blink = (f % 56) >= 24 && (f % 56) <= 26;
                                    let p = if is_blink {
                                        &fac.blink_path
                                    } else {
                                        match visemes.get(f).copied().unwrap_or(PhonemeViseme::Mbp) {
                                            PhonemeViseme::Ah => &fac.talk_ah_path,
                                            PhonemeViseme::Oh => &fac.talk_oh_path,
                                            PhonemeViseme::Eh | PhonemeViseme::Fv => &fac.talk_eh_path,
                                            PhonemeViseme::Mbp => &fac.neutral_path,
                                        }
                                    };
                                    paths.push(p.clone());
                                }
                                *frame_texture_paths = paths;
                            }
                        }
                    }
                }
            }
        }

        let z_base = 10 + (idx as i32) * 15;
        for mut tr in sub_proj.tracks {
            if tr.id == "bg_scene" {
                master_tracks.push(tr);
                continue;
            }
            if tr.id == "hero_ground_shadow" {
                tr.id = format!("shadow_{}", actor.id);
                tr.name = format!("接地阴影:{}", actor.id);
                tr.z_index = z_base;
            } else {
                tr.id = format!("rig_{}", actor.id);
                tr.name = format!("角色:{}", actor.id);
                tr.z_index = z_base + 5;
                if idx == 0 {
                    for f in (0..=sub_proj.total_frames).step_by(6) {
                        let tf = tr.transform.sample(f as f32);
                        lead_x_samples.push((f as f32, tf.tx + (w as f32 * actor.scale * 0.5)));
                    }
                }
            }
            master_tracks.push(tr);
        }
    }

    // Multi-actor anti-overlap chase spacing pass: prevent trailing actors from overtaking & clipping through lead actor!
    if spec.actors.len() >= 2 && spec.min_actor_spacing_px > 10.0 {
        let lead_id = format!("rig_{}", spec.actors[0].id);
        let lead_track = master_tracks.iter().find(|t| t.id == lead_id).cloned();
        if let Some(lead_tr) = lead_track {
            let lead_start_x = spec.actors[0].start_x;
            for actor in spec.actors.iter().skip(1) {
                let starts_behind_left = actor.start_x < lead_start_x;
                let rig_id = format!("rig_{}", actor.id);
                let sh_id = format!("shadow_{}", actor.id);
                // Compute clamped tx adjustments per keyframe
                let mut deltas: Vec<(f32, f32)> = Vec::new();
                if let Some(tr) = master_tracks.iter_mut().find(|t| t.id == rig_id) {
                    for kf in &mut tr.transform.keyframes {
                        let lead_tx = lead_tr.transform.sample(kf.frame).tx;
                        let orig_tx = kf.value.tx;
                        let clamped_tx = if starts_behind_left {
                            orig_tx.min(lead_tx - spec.min_actor_spacing_px)
                        } else {
                            orig_tx.max(lead_tx + spec.min_actor_spacing_px)
                        };
                        deltas.push((kf.frame, clamped_tx - orig_tx));
                        kf.value.tx = clamped_tx;
                    }
                }
                // Keep trailing actor's ground shadow 100% locked to the clamped tx!
                if let Some(sh_tr) = master_tracks.iter_mut().find(|t| t.id == sh_id) {
                    for (idx, kf) in sh_tr.transform.keyframes.iter_mut().enumerate() {
                        if let Some(&(_, dx)) = deltas.get(idx) {
                            kf.value.tx += dx;
                        }
                    }
                }
            }
        }
    }

    let mut camera = Camera2D::centered(spec.width, spec.height);
    let cx0 = spec.width as f32 * 0.5;
    let cy0 = spec.height as f32 * 0.5;
    match spec.camera_mode {
        CameraDirectorMode::StaticWide => {}
        CameraDirectorMode::TwoShotZoom => {
            camera.zoom = AnimTrack::from_keyframes(
                1.02,
                vec![
                    Keyframe { frame: 0.0, value: 1.02, easing: Easing::EaseInOutQuad },
                    Keyframe { frame: max_total_frames as f32, value: 1.16, easing: Easing::EaseInOutQuad },
                ],
            );
        }
        CameraDirectorMode::FollowLead => {
            if !lead_x_samples.is_empty() {
                let mut x_kfs = Vec::with_capacity(lead_x_samples.len());
                let mut z_kfs = Vec::with_capacity(lead_x_samples.len());
                for (f, lx) in &lead_x_samples {
                    let cam_x = (cx0 * 0.65 + lx * 0.35).clamp(cx0 * 0.84, cx0 * 1.16);
                    let u = (*f / max_total_frames.max(1) as f32).clamp(0.0, 1.0);
                    x_kfs.push(Keyframe { frame: *f, value: cam_x, easing: Easing::Linear });
                    z_kfs.push(Keyframe { frame: *f, value: 1.06 + 0.08 * (u * std::f32::consts::PI).sin(), easing: Easing::Linear });
                }
                camera.x = AnimTrack::from_keyframes(cx0, x_kfs);
                camera.y = AnimTrack::constant(cy0 + 14.0);
                camera.zoom = AnimTrack::from_keyframes(1.06, z_kfs);
            }
        }
    }

    Ok(AnimationProject {
        title: spec.title.clone(),
        width: spec.width,
        height: spec.height,
        fps: spec.fps,
        total_frames: max_total_frames,
        background_rgba: [248, 244, 236, 255],
        paper_lock: crate::timeline::PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera,
        tracks: master_tracks,
        transitions: Vec::new(),
        markers: Vec::new(),
        post_process: Default::default(),
        post_process_keyframes: Vec::new(),
        variables: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_reader_and_viseme_extractor_parse_valid_pcm16_wav() {
        let tmp = std::env::temp_dir().join("yanshi_director_test_voice.wav");
        let sr = 24_000u32;
        let n = sr as usize;
        let mut pcm_bytes = Vec::with_capacity(n * 2);
        for i in 0..n {
            let t = i as f32 / sr as f32;
            let v = if t < 0.5 { 0.0 } else { (std::f32::consts::TAU * 440.0 * t).sin() * 0.45 };
            pcm_bytes.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
        }
        let mut wav = Vec::new();
        let dlen = pcm_bytes.len() as u32;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + dlen).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&sr.to_le_bytes());
        wav.extend_from_slice(&(sr * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&dlen.to_le_bytes());
        wav.extend_from_slice(&pcm_bytes);
        std::fs::write(&tmp, &wav).unwrap();

        let visemes = extract_wav_visemes(&tmp, 24).expect("extract visemes");
        assert_eq!(visemes.len(), 24);
        assert_eq!(visemes[2], PhonemeViseme::Mbp, "silence must map to Mbp");
        assert_ne!(visemes[16], PhonemeViseme::Mbp, "vowel tone must open mouth");
        let _ = std::fs::remove_file(&tmp);
    }
}
