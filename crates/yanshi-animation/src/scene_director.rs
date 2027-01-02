//! 偃师多角色互动导演编排器（`scene_director`）：
//!
//! 将单角色自动分件 + DQS 软蒙皮 + 表情口型替换 + 多动作状态机升级为**多角色互动场景导演系统**：
//! - 支持在一个场景中同时编排任意数量的 Yanshi 画作角色（自动分件、自动左右镜像朝向、各自独立多动作状态机、
//!   各自独立接地阴影轨与真实 WAV 音频驱动的 5 音素对口型）；
//! - 内置 3 种电影级虚拟摄影机导演模式（`StaticWide` / `FollowLead` 平滑跟随主角 / `TwoShotZoom` 推镜特写）；
//! - 纯 Rust 读取 16-bit PCM WAV 并接入 `broadcast_cinema::classify_phoneme_visemes_from_pcm`（-1 帧视觉提前量）。

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::broadcast_cinema::{classify_phoneme_visemes_from_pcm, PhonemeViseme};
use crate::camera::Camera2D;
use crate::export::AudioClip;
use crate::sequencer::{CrossTransition, CrossTransitionKind, GlobalSubtitleConfig, ShotClip, ShotSequence};
use crate::cel_pipeline::{synthesize_cel_inbetween, AlignedCel};
use crate::traditional_studio::extract_cel_grid_preserve_parts;
use crate::keyframe::{AnimTrack, Easing, Keyframe, Transform2D};
use crate::text_and_fx::{CastShadow, LayerEffects, RimLight};
use crate::media::load_image_rgba;
use crate::part_splitter::{
    auto_split_character_parts, build_sequenced_skinned_rig_project_ex, generate_facial_swap_frames,
    parse_action_sequence_spec, save_split_parts_to_dir, ActionSegment, CharacterProfile,
    PartSplitConfig, RigActionPreset,
};
use crate::timeline::{
    AnimationProject, BlendMode, ExposureMode, LoopMode, PostProcess, PostProcessKeyframe, Track, TrackKind, VectorShape,
};

/// 场景虚拟摄影机导演模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraDirectorMode {
    StaticWide,
    FollowLead,
    TwoShotZoom,
    /// 多角色动态自动构图：实时计算全部角色的包围中心与跨度，平滑摇移并自动微调景别让双人/多人始终处于三分法黄金安全框内。
    TwoShotAutoFrame,
    /// 电视动画特写反应镜头（1.48x 景别锁定 `focus_actor_id` 或主角色上半身/面部表情表演）。
    CloseUpActor,
    /// 急摇甩镜（从第 1 个角色快速甩镜切至第 2 个角色，适合喜剧反应或武侠对峙揭示）。
    WhipPan,
    /// 戏剧性推镜（1.02x → 1.36x 平滑推进聚焦 `focus_actor_id`，适合高潮出招或秘密道具登场）。
    DollyInDramatic,
}

/// 电视动画角色拍数（`on_twos`=电视标准一拍二 12fps，`on_ones`=高速追逐/作画回一拍一 24fps，`auto`=含冲刺动作自动切一拍一、其余一拍二；摄影机与特效恒为一拍一）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CelCadence {
    OnTwos,
    OnOnes,
    Auto,
}

impl Default for CelCadence {
    fn default() -> Self {
        Self::Auto
    }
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
    /// 可选多姿态透明原画表路径（如 4x4=16 姿态赛璐璐精灵图；提供时直接采用传统逐帧原画替换模式，彻底零肢体破碎！）。
    #[serde(default)]
    pub cel_sheet_path: Option<String>,
    /// 原画表行数（默认 4：第 0 行对白/展示、第 1 行行走、第 2 行冲刺、第 3 行跳跃）。
    #[serde(default = "default_four")]
    pub cel_rows: u32,
    /// 原画表列数（默认 4）。
    #[serde(default = "default_four")]
    pub cel_cols: u32,
    /// 单张原画停留帧数（0=自动：对白 6f、行走 4f、高速奔跑 2f）。
    #[serde(default)]
    pub cel_hold: u32,
    /// 按动作名绑定的专属高帧数原画表（如 `"run"` → 8 帧 2×4 全周期奔跑表，支持保留原画腾空起伏与一拍一光流中割补帧！）。
    #[serde(default)]
    pub action_cel_sheets: HashMap<String, ActionCelBankSpec>,
    /// 是否生成地面接触阴影（默认 `true`；飞鸟/仙鹤/空中浮物设为 `false` 避免空中出现黑影！）。
    #[serde(default = "default_true")]
    pub cast_shadow: bool,
    /// 可选自定义景深图层顺序（如远景飞鹤设为 `5` 置于近景人物 `20` 之后；留空时按 `ground_y` 景深自动排序）。
    #[serde(default)]
    pub z_layer: Option<i32>,
    /// 可选 3D 透视运动终点 X（像素）。设定后角色沿精确 3D 轨迹从 `start_x` 运动至 `end_x`（设为等于 `start_x` 可实现原地拼杀/跪地零滑步）。
    #[serde(default)]
    pub end_x: Option<f32>,
    /// 可选 3D 景深终点地面 Y（像素，越大越靠近镜头，越小越远向消失点，彻底打破 2D 横版皮影戏感）。
    #[serde(default)]
    pub end_ground_y: Option<f32>,
    /// 可选 3D 透视终点缩放倍率（配合 `end_ground_y` 实现近大远小的真实三维纵深奔跑/扑杀/远遁）。
    #[serde(default)]
    pub end_scale: Option<f32>,
    /// 可选高空入场垂直偏移（像素，如 `-260.0` 表示蒙面女侠从夜空屋檐斜向俯冲落地）。
    #[serde(default)]
    pub start_air_y: Option<f32>,
    /// 可选真实人物身高像素锁定（按实测头顶到脚底像素高度自动换算缩放，彻底根治长枪/披风原画表比例失调！）。
    #[serde(default)]
    pub target_height_px: Option<f32>,
    /// 可选 3D 纵深终点人物身高像素（配合 `target_height_px` 实现精确近大远小透视比例）。
    #[serde(default)]
    pub end_target_height_px: Option<f32>,
    /// 可选位移结束进度（0.1..=1.0，默认 1.0；如设为 0.45 则前半段带缓出冲刺/飞降到位，后半段双脚稳稳钉地打斗/收招零滑步！）。
    #[serde(default)]
    pub move_end_frac: Option<f32>,
}

/// 2D 地形起伏与透视景深缩放路径点（让角色沿拱桥、山路、楼梯真实起伏并随景深自动近大远小！）。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct GroundWaypoint {
    pub x: f32,
    pub y: f32,
    /// 透视景深缩放倍率（默认 `1.0`；前景 `>1.0` 更大，远景 `<1.0` 更小）。
    #[serde(default = "default_scale")]
    pub scale_mul: f32,
}

/// 按水平坐标 `x` 平滑插值地形高度 `ground_y` 与透视景深缩放 `scale_mul`。
pub fn sample_ground_profile(profile: &[GroundWaypoint], x: f32, fallback_y: f32) -> (f32, f32) {
    if profile.is_empty() {
        return (fallback_y, 1.0);
    }
    if x <= profile[0].x {
        return (profile[0].y, profile[0].scale_mul);
    }
    let last = profile[profile.len() - 1];
    if x >= last.x {
        return (last.y, last.scale_mul);
    }
    for w in profile.windows(2) {
        if x >= w[0].x && x <= w[1].x {
            let u = ((x - w[0].x) / (w[1].x - w[0].x).max(1e-4)).clamp(0.0, 1.0);
            let s = u * u * (3.0 - 2.0 * u);
            return (
                w[0].y + (w[1].y - w[0].y) * s,
                w[0].scale_mul + (w[1].scale_mul - w[0].scale_mul) * s,
            );
        }
    }
    (last.y, last.scale_mul)
}

/// 单个动作专属的高帧数原画表规格（如 8 帧 2×4 完整左右腿交替奔跑周期）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionCelBankSpec {
    pub path: String,
    /// 可选附加原画表路径列表（将多张 1×4 / 2×4 高清原画条无缝拼接为 8 帧 / 12 帧 / 16 帧超长动作库！）。
    #[serde(default)]
    pub extra_paths: Vec<String>,
    #[serde(default = "default_two")]
    pub rows: u32,
    #[serde(default = "default_four")]
    pub cols: u32,
    /// 原画表停留帧数（`1`=每帧切张一拍一，`2`=一拍二；若开启 `inbetween_on_ones` 则在两张原画间自动插入光流中割帧实现 24fps 丝滑一拍一！）。
    #[serde(default = "default_two")]
    pub hold: u32,
    /// 是否保留原画表中手绘的下蹲与腾空高度差（奔跑/跳跃原画表强烈建议 `true`）。
    #[serde(default = "default_true")]
    pub preserve_airborne_y: bool,
    /// 是否在原画关键帧之间用光流/形态学中割自动补出中间帧（8 张原画 → 16 帧 24fps 一拍一丝滑作画！）。
    #[serde(default)]
    pub inbetween_on_ones: bool,
    /// 可选原画帧索引子集（0-based，如 `[0, 1]` 仅取起手与冲刺，`[3]` 仅定格收剑终势；空则使用整张原画表）。
    #[serde(default)]
    pub cel_indices: Vec<usize>,
    /// 原画表身体透视朝向标签（`"side"` / `"front_3q"` / `"back_3q"`），用于前置质检防“螃蟹横移”物理违和！
    #[serde(default)]
    pub pose_view_angle: Option<String>,
    /// 传统动画律表（X-Sheet）逐姿态可变停留帧数（如 `[14, 3, 2, 2, 7, 2, 16]` 实现 蓄势静停→一拍二爆发→拼刀顿帧Hitstop→收招定格！）。
    #[serde(default)]
    pub cel_holds: Vec<u32>,
}

fn default_two() -> u32 {
    2
}

fn default_four() -> u32 {
    4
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

/// 电影级成片胶片/赛璐璐调色预设。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilmFinishPreset {
    None,
    Technicolor1940s,
    InkWashScroll,
    AnimeCel,
    /// 高反差纯黑白水墨武侠质感（极低饱和 + 锐利墨韵对比 + 暗角与宣纸颗粒）。
    SumiInkMonochrome,
    /// 1960s-70s 经典连环画/小人书老版印刷质感（暖米黄旧纸、锐利白描线稿对比、旧纸颗粒 + 自动双线黑框画幅）。
    LianhuanhuaPrint,
}

impl Default for FilmFinishPreset {
    fn default() -> Self {
        Self::Technicolor1940s
    }
}

impl FilmFinishPreset {
    pub fn to_post_process(self) -> PostProcess {
        match self {
            Self::None => PostProcess::default(),
            Self::Technicolor1940s => PostProcess {
                vignette_strength: 0.14,
                vignette_softness: 0.65,
                contrast: 1.04,
                saturation: 1.05,
                warmth: 0.05,
                grain_strength: 0.022,
                filmic_tone_map: true,
                ..PostProcess::default()
            },
            Self::InkWashScroll => PostProcess {
                vignette_strength: 0.18,
                vignette_softness: 0.68,
                contrast: 1.02,
                saturation: 0.88,
                warmth: 0.09,
                grain_strength: 0.020,
                ..PostProcess::default()
            },
            Self::AnimeCel => PostProcess {
                vignette_strength: 0.08,
                vignette_softness: 0.60,
                contrast: 1.05,
                saturation: 1.08,
                bloom_strength: 0.12,
                bloom_threshold: 0.78,
                bloom_radius: 6,
                ..PostProcess::default()
            },
            Self::SumiInkMonochrome => PostProcess {
                vignette_strength: 0.22,
                vignette_softness: 0.62,
                contrast: 1.15,
                saturation: 0.04,
                warmth: 0.02,
                grain_strength: 0.028,
                filmic_tone_map: true,
                ..PostProcess::default()
            },
            Self::LianhuanhuaPrint => PostProcess {
                vignette_strength: 0.14,
                vignette_softness: 0.68,
                contrast: 1.12,
                saturation: 0.20,
                warmth: 0.08,
                grain_strength: 0.032,
                filmic_tone_map: true,
                ..PostProcess::default()
            },
        }
    }
}

/// 中景可穿插遮挡道具规格（如北宋石灯笼、庭院石柱、木桩；按 `ground_y` 与人物自动前后遮挡）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MidgroundPropSpec {
    pub id: String,
    pub path: String,
    pub x: f32,
    pub ground_y: f32,
    #[serde(default = "default_one")]
    pub scale: f32,
    #[serde(default = "default_one")]
    pub parallax_factor: f32,
}

fn default_one() -> f32 { 1.0 }
fn default_rim_angle() -> f32 { -55.0 }

/// 对原画帧施加空气透视雾效（近深远浅、降低远景暗部对比度）与远景线稿抗闪烁预滤波。
pub fn apply_atmospheric_fog_and_prefilter(
    rgba: &[u8],
    w: usize,
    h: usize,
    fog_rgb: [f32; 3],
    fog_strength: f32,
    prefilter: bool,
) -> Vec<u8> {
    let f = fog_strength.clamp(0.0, 0.75);
    let mut out = rgba.to_vec();
    if prefilter && w >= 3 && h >= 3 {
        for y in 1..(h - 1) {
            for x in 1..(w - 1) {
                let i = (y * w + x) * 4;
                if rgba[i + 3] < 16 { continue; }
                let (mut sr, mut sg, mut sb, mut wt) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        let ni = ((y as isize + dy) as usize * w + (x as isize + dx) as usize) * 4;
                        let na = rgba[ni + 3] as f32 / 255.0;
                        if na < 0.06 { continue; }
                        let w_k = if dx == 0 && dy == 0 { 4.0 } else if dx == 0 || dy == 0 { 1.0 } else { 0.5 };
                        let ww = w_k * na;
                        sr += rgba[ni] as f32 * ww;
                        sg += rgba[ni + 1] as f32 * ww;
                        sb += rgba[ni + 2] as f32 * ww;
                        wt += ww;
                    }
                }
                if wt > 0.0 {
                    out[i] = (sr / wt).clamp(0.0, 255.0) as u8;
                    out[i + 1] = (sg / wt).clamp(0.0, 255.0) as u8;
                    out[i + 2] = (sb / wt).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    if f > 0.005 {
        for px in out.chunks_exact_mut(4) {
            if px[3] < 8 { continue; }
            for c in 0..3 {
                let v = px[c] as f32;
                px[c] = (v * (1.0 - f) + fog_rgb[c] * f).clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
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
    /// 可选多平面远景视差层路径（如远山/月夜云层，以 0.35x 远景视差与深景深置于最底层）。
    #[serde(default)]
    pub far_bg_image_path: Option<String>,
    /// 可选多平面前景视差层路径（如前景桌沿、门框、竹枝，自动以 1.32x 前景视差与前景景深虚化叠于最上层）。
    #[serde(default)]
    pub fg_image_path: Option<String>,
    /// 可选中景动态遮挡道具列表（如石灯笼/石柱/树干，按 `ground_y` 与角色实时前后交错遮挡！）。
    #[serde(default)]
    pub midground_props: Vec<MidgroundPropSpec>,
    /// 自动光学景深虚化强度（像素倍率，0.0=关闭，推荐 3.0..5.5：中景主角锐利，远景与极近前景松枝自然光学虚化）。
    #[serde(default)]
    pub auto_dof_strength: f32,
    /// 空气透视雾效与远景抗闪烁柔化强度（0.0=关闭，推荐 0.25..0.45：远处人物线稿自然变淡融入夜雾，走近逐渐清晰锐利）。
    #[serde(default)]
    pub atmospheric_fog_strength: f32,
    /// 是否启用人物真实轮廓斜向地面投影（基于 compositor CastShadow 投射真实奔跑/兵器剪影）。
    #[serde(default)]
    pub real_cast_shadow: bool,
    /// 轮廓方向边光强度（如月光/逆光细边光，0.0=关闭，推荐 0.35..0.70）。
    #[serde(default)]
    pub rim_light_strength: f32,
    /// 轮廓边光来向角度（度，默认 -55.0 右上方月光）。
    #[serde(default = "default_rim_angle")]
    pub rim_light_angle_deg: f32,
    #[serde(default)]
    pub camera_mode: CameraDirectorMode,
    /// 多角色最小防重叠间距（像素，默认 295.0，防止追逐时后方角色穿模叠到前方角色身上）。
    #[serde(default = "default_spacing")]
    pub min_actor_spacing_px: f32,
    /// 是否自动在奔跑脚步/跳跃起落帧生成手绘赛璐璐扬尘特效（默认开启）。
    #[serde(default = "default_true")]
    pub fx_dust_puffs: bool,
    /// 是否自动在高速冲刺段生成手绘速度线（默认开启）。
    #[serde(default = "default_true")]
    pub fx_speed_lines: bool,
    /// 是否自动在受惊起跳瞬间于头顶生成手绘漫画感惊叹星芒（默认开启）。
    #[serde(default = "default_true")]
    pub fx_action_sparks: bool,
    /// 是否在高速狂奔时自动生成经典日漫飞溅汗珠特效（默认开启）。
    #[serde(default = "default_true")]
    pub fx_sweat_drops: bool,
    /// 是否在武侠交锋/冲刺/腾空交击帧自动生成程序化水墨飞溅与飞白泼墨特效（默认关闭，水墨武侠强烈推荐开启）。
    #[serde(default)]
    pub fx_ink_splashes: bool,
    /// 电影级成片调色与胶片颗粒预设（默认 `technicolor1940s`）。
    #[serde(default)]
    pub film_finish: FilmFinishPreset,
    /// 特写模式（`close_up_actor`）锁定的目标角色 ID（留空则默认锁定第 1 个角色）。
    #[serde(default)]
    pub focus_actor_id: Option<String>,
    /// 电视摄影环境色融合强度（0.0=关闭，默认 0.10：自动采样背景环境光色温并柔和融入角色赛璐璐像素，保护深色墨线）。
    #[serde(default = "default_color_harmony")]
    pub color_harmony_strength: f32,
    /// 角色拍数节奏（默认 `auto`：高速冲刺/跳跃自动切一拍一，其余一拍二；摄影机与特效恒为一拍一）。
    #[serde(default)]
    pub cel_cadence: CelCadence,
    /// 可选舞台可行走水平安全区间 `[min_x, max_x]`（防止角色跑出画面或穿入背景道具如水泥管/书桌）。
    #[serde(default)]
    pub walkable_x_range: Option<[f32; 2]>,
    /// 可选地形起伏与透视景深曲线（按 `x` 升序排列的 `[{x, y, scale_mul}]`；启用后所有接地角色与阴影自动贴合拱桥/山坡起伏并近大远小！）。
    #[serde(default)]
    pub ground_profile: Vec<GroundWaypoint>,
    pub actors: Vec<ActorRigSpec>,
}

fn default_color_harmony() -> f32 {
    0.10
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
    295.0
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

/// 程序化生成手绘赛璐璐风格扬尘云团贴图（96x64 RGBA PNG，暖米白蓬松云团+暖赭底影）。
pub fn write_cel_dust_puff_png(path: &Path) -> Result<(u32, u32), String> {
    let (w, h) = (96usize, 64usize);
    let mut buf = vec![0u8; w * h * 4];
    // 4 overlapping soft puffs forming a classic MGM hand-drawn footstep dust cloud
    let lobes: [(f32, f32, f32, f32); 4] = [
        (30.0, 38.0, 18.0, 14.0),
        (50.0, 31.0, 22.0, 18.0),
        (69.0, 39.0, 17.0, 13.0),
        (46.0, 42.0, 24.0, 13.0),
    ];
    for y in 0..h {
        for x in 0..w {
            let mut field = 0.0f32;
            for &(cx, cy, rx, ry) in &lobes {
                let dx = (x as f32 - cx) / rx;
                let dy = (y as f32 - cy) / ry;
                let d2 = dx * dx + dy * dy;
                if d2 < 1.35 {
                    let v = (1.0 - d2 / 1.35).powf(1.55);
                    if v > field {
                        field = v;
                    }
                }
            }
            if field > 0.03 {
                // Soft cel-painted falloff with warm cream highlight top & warm taupe underside
                let alpha = ((field * 1.45).clamp(0.0, 1.0) * 235.0) as u8;
                let shade = ((y as f32 - 18.0) / 36.0).clamp(0.0, 1.0);
                let rim = if field < 0.16 { 0.86 } else { 1.0 };
                let r = ((250.0 - 32.0 * shade) * rim).clamp(0.0, 255.0) as u8;
                let g = ((243.0 - 40.0 * shade) * rim).clamp(0.0, 255.0) as u8;
                let b = ((226.0 - 46.0 * shade) * rim).clamp(0.0, 255.0) as u8;
                let i = (y * w + x) * 4;
                buf[i] = r;
                buf[i + 1] = g;
                buf[i + 2] = b;
                buf[i + 3] = alpha;
            }
        }
    }
    let png = yanshi_render::png::encode_png_fast(w as u32, h as u32, &buf)
        .ok_or_else(|| "编码 fx_dust_puff.png 失败".to_string())?;
    std::fs::write(path, png).map_err(|e| format!("写入 fx_dust_puff.png 失败: {e}"))?;
    Ok((w as u32, h as u32))
}

/// 程序化生成手绘赛璐璐风格冲刺速度线贴图（128x48 RGBA PNG，3 条锥形暖白运动拖尾线）。
pub fn write_cel_speed_lines_png(path: &Path) -> Result<(u32, u32), String> {
    let (w, h) = (128usize, 48usize);
    let mut buf = vec![0u8; w * h * 4];
    let streaks: [(f32, f32, f32, f32); 3] = [
        (12.0, 22.0, 118.0, 2.6),
        (24.0, 8.0, 124.0, 3.2),
        (36.0, 28.0, 114.0, 2.4),
    ];
    for y in 0..h {
        for x in 0..w {
            let xf = x as f32;
            let yf = y as f32;
            let mut max_a = 0.0f32;
            for &(cy, x0, x1, half_t) in &streaks {
                if xf < x0 || xf > x1 {
                    continue;
                }
                let u = (xf - x0) / (x1 - x0).max(1.0); // 0=tail, 1=head
                let taper = (u * (1.0 - (u - 0.85).max(0.0) * 6.0)).clamp(0.0, 1.0);
                let dist = (yf - cy).abs();
                let rad = half_t * (0.25 + 0.75 * taper);
                if dist < rad {
                    let v = (1.0 - dist / rad).powf(1.3) * taper;
                    if v > max_a {
                        max_a = v;
                    }
                }
            }
            if max_a > 0.04 {
                let i = (y * w + x) * 4;
                buf[i] = 252;
                buf[i + 1] = 248;
                buf[i + 2] = 234;
                buf[i + 3] = (max_a * 215.0).clamp(0.0, 255.0) as u8;
            }
        }
    }
    let png = yanshi_render::png::encode_png_fast(w as u32, h as u32, &buf)
        .ok_or_else(|| "编码 fx_speed_lines.png 失败".to_string())?;
    std::fs::write(path, png).map_err(|e| format!("写入 fx_speed_lines.png 失败: {e}"))?;
    Ok((w as u32, h as u32))
}

/// 程序化生成水墨武侠飞溅泼墨与飞白笔触特效贴图（128x128 RGBA PNG，浓淡墨滴与放射状飞白刃气）。
pub fn write_cel_ink_splash_png(path: &Path) -> Result<(u32, u32), String> {
    let (w, h) = (128usize, 128usize);
    let mut buf = vec![0u8; w * h * 4];
    let (cx, cy) = (64.0f32, 64.0f32);
    let rays: [(f32, f32, f32); 7] = [
        (-155.0, 52.0, 3.2),
        (-112.0, 44.0, 2.4),
        (-68.0, 56.0, 3.6),
        (-22.0, 48.0, 2.6),
        (28.0, 54.0, 3.0),
        (82.0, 42.0, 2.2),
        (145.0, 50.0, 2.8),
    ];
    let drops: [(f32, f32, f32); 14] = [
        (-38.0, -26.0, 4.2), (-22.0, -44.0, 2.8), (16.0, -46.0, 3.6),
        (42.0, -28.0, 4.6), (48.0, 8.0, 3.2), (34.0, 36.0, 4.0),
        (-12.0, 44.0, 3.0), (-44.0, 22.0, 3.8), (-52.0, -4.0, 2.6),
        (8.0, -18.0, 5.2), (-16.0, 14.0, 4.5), (24.0, -10.0, 3.4),
        (-28.0, -8.0, 3.0), (14.0, 24.0, 3.5),
    ];
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let mut alpha = 0.0f32;
            let mut ink_val = 18.0f32;
            for &(deg, len, half_w) in &rays {
                let rad = deg.to_radians();
                let (ux, uy) = (rad.cos(), rad.sin());
                let along = dx * ux + dy * uy;
                let perp = (-dx * uy + dy * ux).abs();
                if along > 8.0 && along < len {
                    let t = (along - 8.0) / (len - 8.0);
                    let w_here = half_w * (1.0 - t * 0.78).max(0.2);
                    if perp < w_here {
                        let bristle = ((perp * 3.1 + along * 0.45).sin() * 0.5 + 0.5) * 0.45 + 0.55;
                        let a = (1.0 - perp / w_here).powf(0.6) * (1.0 - t * 0.5) * bristle;
                        if a > alpha {
                            alpha = a;
                            ink_val = 14.0 + t * 38.0;
                        }
                    }
                }
            }
            for &(ox, oy, r) in &drops {
                let dist = ((dx - ox).powi(2) + (dy - oy).powi(2)).sqrt();
                if dist < r {
                    let a = (1.0 - (dist / r).powi(2)).clamp(0.0, 1.0) * 0.92;
                    if a > alpha {
                        alpha = a;
                        ink_val = 16.0 + (dist / r) * 24.0;
                    }
                }
            }
            if alpha > 0.04 {
                let i = (y * w + x) * 4;
                let v = ink_val.clamp(10.0, 68.0) as u8;
                buf[i] = v;
                buf[i + 1] = v;
                buf[i + 2] = v;
                buf[i + 3] = (alpha.clamp(0.0, 0.92) * 255.0) as u8;
            }
        }
    }
    let png = yanshi_render::png::encode_png_fast(w as u32, h as u32, &buf)
        .ok_or_else(|| "编码 fx_ink_splash.png 失败".to_string())?;
    std::fs::write(path, png).map_err(|e| format!("写入 fx_ink_splash.png 失败: {e}"))?;
    Ok((w as u32, h as u32))
}

/// 程序化生成经典老式连环画/小人书双线黑框透明画幅遮罩（screen_space 固定覆盖，含宣纸米黄外边距与内外双黑线框）。
pub fn write_lianhuanhua_frame_png(path: &Path, width: u32, height: u32) -> Result<(u32, u32), String> {
    let (w, h) = (width as usize, height as usize);
    let mut buf = vec![0u8; w * h * 4];
    let margin = 14usize;
    let outer_thick = 3usize;
    let inner_gap = 4usize;
    let inner_thick = 1usize;
    let inner_start = margin + outer_thick + inner_gap;
    let inner_end = inner_start + inner_thick;
    // Warm vintage newsprint cream outer border + crisp charcoal-black double line frame
    let (pr, pg, pb) = (242u8, 234u8, 214u8);
    let (ir, ig, ib) = (26u8, 24u8, 22u8);
    for y in 0..h {
        let dy = y.min(h.saturating_sub(1 + y));
        for x in 0..w {
            let dx = x.min(w.saturating_sub(1 + x));
            let d = dx.min(dy);
            let i = (y * w + x) * 4;
            if d < margin {
                buf[i] = pr; buf[i + 1] = pg; buf[i + 2] = pb; buf[i + 3] = 255;
            } else if d < margin + outer_thick {
                buf[i] = ir; buf[i + 1] = ig; buf[i + 2] = ib; buf[i + 3] = 255;
            } else if d < inner_start {
                buf[i] = pr; buf[i + 1] = pg; buf[i + 2] = pb; buf[i + 3] = 235;
            } else if d < inner_end {
                buf[i] = ir; buf[i + 1] = ig; buf[i + 2] = ib; buf[i + 3] = 245;
            }
        }
    }
    let png = yanshi_render::png::encode_png_fast(width, height, &buf)
        .ok_or_else(|| "编码 lianhuanhua_frame.png 失败".to_string())?;
    std::fs::write(path, png).map_err(|e| format!("写入 lianhuanhua_frame.png 失败: {e}"))?;
    Ok((width, height))
}

/// 程序化生成经典手绘漫画受惊/起跳星芒射线贴图（64x64 RGBA PNG，5 道暖金放射短线+细墨描边）。
pub fn write_cel_action_spark_png(path: &Path) -> Result<(u32, u32), String> {
    let (w, h) = (64usize, 64usize);
    let mut buf = vec![0u8; w * h * 4];
    let (cx, cy) = (32.0f32, 42.0f32);
    // 5 fan rays radiating upward (-145deg .. -35deg)
    let angles_deg: [f32; 5] = [-145.0, -118.0, -90.0, -62.0, -35.0];
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let r = (dx * dx + dy * dy).sqrt();
            if r < 9.0 || r > 30.0 {
                continue;
            }
            let ang = dy.atan2(dx).to_degrees();
            let mut best = 0.0f32;
            for &a0 in &angles_deg {
                let da = (ang - a0).abs();
                let u = ((r - 9.0) / 21.0).clamp(0.0, 1.0);
                let half_deg = 4.2 * (1.0 - (u - 0.55).abs() * 1.4).max(0.2);
                if da < half_deg {
                    let v = (1.0 - da / half_deg).powf(1.2);
                    if v > best {
                        best = v;
                    }
                }
            }
            if best > 0.06 {
                let i = (y * w + x) * 4;
                if best < 0.28 {
                    // Subtle warm ink outline
                    buf[i] = 74;
                    buf[i + 1] = 54;
                    buf[i + 2] = 38;
                    buf[i + 3] = ((best / 0.28) * 210.0) as u8;
                } else {
                    buf[i] = 255;
                    buf[i + 1] = 236;
                    buf[i + 2] = 152;
                    buf[i + 3] = 240;
                }
            }
        }
    }
    let png = yanshi_render::png::encode_png_fast(w as u32, h as u32, &buf)
        .ok_or_else(|| "编码 fx_action_spark.png 失败".to_string())?;
    std::fs::write(path, png).map_err(|e| format!("写入 fx_action_spark.png 失败: {e}"))?;
    Ok((w as u32, h as u32))
}

/// 程序化生成经典日漫狂奔飞溅汗珠贴图（48x48 RGBA PNG，2 颗高光浅蓝水滴+细墨描边）。
pub fn write_cel_sweat_drops_png(path: &Path) -> Result<(u32, u32), String> {
    let (w, h) = (48usize, 48usize);
    let mut buf = vec![0u8; w * h * 4];
    let drops: [(f32, f32, f32, f32); 2] = [
        (18.0, 26.0, 6.5, 9.5),
        (33.0, 16.0, 4.8, 7.0),
    ];
    for y in 0..h {
        for x in 0..w {
            for &(cx, cy, rx, ry) in &drops {
                let dx = (x as f32 - cx) / rx;
                let dy = (y as f32 - cy) / ry;
                // Teardrop pinch toward upper-right
                let pinch = if dy < 0.0 { 1.0 + (-dy) * 0.75 } else { 1.0 };
                let r2 = (dx * pinch) * (dx * pinch) + dy * dy;
                if r2 <= 1.15 {
                    let i = (y * w + x) * 4;
                    if r2 > 0.76 {
                        buf[i] = 42; buf[i + 1] = 74; buf[i + 2] = 112; buf[i + 3] = 220;
                    } else if dx < -0.15 && dy < 0.15 {
                        buf[i] = 250; buf[i + 1] = 254; buf[i + 2] = 255; buf[i + 3] = 245;
                    } else {
                        buf[i] = 162; buf[i + 1] = 224; buf[i + 2] = 255; buf[i + 3] = 235;
                    }
                }
            }
        }
    }
    let png = yanshi_render::png::encode_png_fast(w as u32, h as u32, &buf)
        .ok_or_else(|| "编码 fx_sweat_drops.png 失败".to_string())?;
    std::fs::write(path, png).map_err(|e| format!("写入 fx_sweat_drops.png 失败: {e}"))?;
    Ok((w as u32, h as u32))
}

/// 纯 Rust 根据多角色动作序列自动合成逐帧对齐的 24kHz 16-bit PCM 拟音音轨（潜行拨弦、奔跑脚步、跳跃升调呼啸+落地闷响），
/// 可选与已有对白 WAV 自动混音并对人声段执行智能避让压低（Ducking）。
pub fn synthesize_scene_foley_wav(
    spec: &StudioSceneSpec,
    total_frames: u32,
    dialogue_wav: Option<&Path>,
    out_wav: &Path,
) -> Result<usize, String> {
    let sr = 24_000u32;
    let fps = spec.fps.max(1) as f32;
    let dur_sec = total_frames.max(1) as f32 / fps;
    let n_samples = (dur_sec * sr as f32).ceil() as usize;
    let mut foley = vec![0.0f32; n_samples];
    let mut event_count = 0usize;

    let add_pluck = |buf: &mut [f32], start_s: f32, freq0: f32, freq1: f32, dur_s: f32, amp: f32| {
        let i0 = (start_s * sr as f32) as usize;
        let len = (dur_s * sr as f32) as usize;
        let mut phase = 0.0f32;
        for k in 0..len {
            let idx = i0 + k;
            if idx >= buf.len() {
                break;
            }
            let u = k as f32 / len.max(1) as f32;
            let f = freq0 + (freq1 - freq0) * u;
            phase += std::f32::consts::TAU * f / sr as f32;
            let env = (1.0 - u).powf(2.4) * (u * 25.0).min(1.0);
            buf[idx] += (phase.sin() + 0.35 * (phase * 2.0).sin()) * env * amp;
        }
    };

    for (a_idx, actor) in spec.actors.iter().enumerate() {
        let segs = parse_action_sequence_spec(&actor.actions);
        let pitch_mul = if actor.scale >= 1.15 { 0.84 } else { 1.18 };
        let mut cur_f = 0u32;
        for seg in &segs {
            match seg.action {
                RigActionPreset::SneakTiptoe => {
                    let mut f = cur_f + 3;
                    let mut step_i = 0usize;
                    while f < cur_f + seg.duration_frames && f < total_frames {
                        let base_f = if step_i % 2 == 0 { 290.0 } else { 370.0 } * pitch_mul;
                        add_pluck(&mut foley, f as f32 / fps, base_f, base_f * 1.18, 0.09, 0.24);
                        event_count += 1;
                        step_i += 1;
                        f += 12;
                    }
                }
                RigActionPreset::WalkCycle => {
                    let mut f = cur_f + 4;
                    while f < cur_f + seg.duration_frames && f < total_frames {
                        add_pluck(&mut foley, f as f32 / fps, 155.0 * pitch_mul, 85.0 * pitch_mul, 0.07, 0.22);
                        event_count += 1;
                        f += 12;
                    }
                }
                RigActionPreset::RunSprint => {
                    let mut f = cur_f + 2;
                    let mut step_i = 0usize;
                    while f < cur_f + seg.duration_frames && f < total_frames {
                        let base_f = (if step_i % 2 == 0 { 210.0 } else { 255.0 }) * pitch_mul;
                        add_pluck(&mut foley, f as f32 / fps, base_f, base_f * 0.58, 0.055, 0.26);
                        event_count += 1;
                        step_i += 1;
                        f += 8;
                    }
                }
                RigActionPreset::JumpAnticipate => {
                    let takeoff_f = cur_f + 3;
                    let land_f = cur_f + seg.duration_frames.saturating_sub(5);
                    if takeoff_f < total_frames {
                        add_pluck(&mut foley, takeoff_f as f32 / fps, 280.0 * pitch_mul, 760.0 * pitch_mul, 0.22, 0.28);
                        event_count += 1;
                    }
                    if land_f < total_frames {
                        add_pluck(&mut foley, land_f as f32 / fps, 125.0 * pitch_mul, 48.0, 0.14, 0.38);
                        event_count += 1;
                    }
                }
                _ => {}
            }
            cur_f += seg.duration_frames;
        }
        let _ = a_idx;
    }

    // Mix optional dialogue WAV with voice-priority ducking
    let mut mixed = vec![0.0f32; n_samples];
    if let Some(d_path) = dialogue_wav {
        let (dlg_pcm, dlg_sr) = read_wav_mono_f32(d_path)?;
        let ratio = dlg_sr as f32 / sr as f32;
        for i in 0..n_samples {
            let src_i = ((i as f32) * ratio) as usize;
            let v = dlg_pcm.get(src_i).copied().unwrap_or(0.0);
            let duck = if v.abs() > 0.025 { 0.42 } else { 0.85 };
            mixed[i] = (v * 0.92 + foley[i] * duck).clamp(-0.98, 0.98);
        }
    } else {
        for i in 0..n_samples {
            mixed[i] = foley[i].clamp(-0.98, 0.98);
        }
    }

    // Encode standard 16-bit mono PCM WAV
    let mut pcm_bytes = Vec::with_capacity(n_samples * 2);
    for s in mixed {
        pcm_bytes.extend_from_slice(&((s * 32767.0) as i16).to_le_bytes());
    }
    let dlen = pcm_bytes.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm_bytes.len());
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
    std::fs::write(out_wav, &wav).map_err(|e| format!("写入自动拟音 WAV 失败: {e}"))?;
    Ok(event_count)
}

/// 电视摄影环境色融合：采样背景平均环境色温，将 `strength` 比例的环境光柔和融入角色非墨线像素，消除“贴纸感”。
pub fn sample_scene_bg_ambient_rgb(bg_path: &Path) -> Option<[f32; 3]> {
    let img = load_image_rgba(bg_path.to_string_lossy().as_ref()).ok()?;
    let (mut sr, mut sg, mut sb, mut cnt) = (0.0f64, 0.0f64, 0.0f64, 0u64);
    for px in img.pixels.chunks_exact(4).step_by(16) {
        if px[3] < 200 {
            continue;
        }
        let luma = 0.299 * px[0] as f64 + 0.587 * px[1] as f64 + 0.114 * px[2] as f64;
        if luma > 25.0 && luma < 240.0 {
            sr += px[0] as f64;
            sg += px[1] as f64;
            sb += px[2] as f64;
            cnt += 1;
        }
    }
    if cnt == 0 {
        return None;
    }
    Some([(sr / cnt as f64) as f32, (sg / cnt as f64) as f32, (sb / cnt as f64) as f32])
}

pub fn apply_env_color_harmony(rgba: &mut [u8], bg_rgb: [f32; 3], strength: f32) {
    let k = strength.clamp(0.0, 0.35);
    if k <= 0.001 {
        return;
    }
    // Normalize ambient tint around neutral 1.0 so luminance doesn't collapse while warmth/coolness matches scene!
    let mean = ((bg_rgb[0] + bg_rgb[1] + bg_rgb[2]) / 3.0).max(1.0);
    let tint = [
        (bg_rgb[0] / mean).clamp(0.82, 1.18),
        (bg_rgb[1] / mean).clamp(0.82, 1.18),
        (bg_rgb[2] / mean).clamp(0.82, 1.18),
    ];
    for px in rgba.chunks_exact_mut(4) {
        if px[3] < 20 {
            continue;
        }
        let luma = 0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32;
        if luma < 48.0 {
            // Preserve crisp dark hand-drawn ink outlines!
            continue;
        }
        for c in 0..3 {
            let orig = px[c] as f32;
            let mult = (orig * tint[c]).min(255.0);
            let soft_amb = orig * 0.88 + bg_rgb[c] * 0.12;
            let target = mult * 0.65 + soft_amb * 0.35;
            px[c] = (orig * (1.0 - k) + target * k).clamp(0.0, 255.0) as u8;
        }
    }
}

/// 测量 RGBA 图层的真实不透明前景包围盒 `[min_x, min_y, max_x, max_y]`（用于精确脚底对齐与特效锚点定位）。
pub fn measure_opaque_bbox(rgba: &[u8], w: usize, h: usize) -> [usize; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    for y in 0..h {
        for x in 0..w {
            if rgba[(y * w + x) * 4 + 3] >= 24 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x0 > x1 || y0 > y1 {
        [0, 0, w.saturating_sub(1), h.saturating_sub(1)]
    } else {
        [x0, y0, x1, y1]
    }
}

/// Shift-Left 原画表质检：自动检测 8+ 帧循环原画表的前后半周期雷同（防止 AI 生成表导致“同脚单腿跳”）。
pub fn audit_cel_bank_duplicates(cels: &[(u32, u32, Vec<u8>)], label: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    let n = cels.len();
    if n >= 8 && n % 2 == 0 {
        let half = n / 2;
        let mut dup_pairs = 0usize;
        for i in 0..half {
            let (w1, h1, ref b1) = cels[i];
            let (w2, h2, ref b2) = cels[i + half];
            if w1 == w2 && h1 == h2 && b1.len() == b2.len() && !b1.is_empty() {
                let mut diff_sum = 0u64;
                let mut active = 0u64;
                for (p1, p2) in b1.chunks_exact(4).zip(b2.chunks_exact(4)) {
                    if p1[3] >= 24 || p2[3] >= 24 {
                        diff_sum += (p1[0] as i32 - p2[0] as i32).unsigned_abs() as u64
                            + (p1[1] as i32 - p2[1] as i32).unsigned_abs() as u64
                            + (p1[2] as i32 - p2[2] as i32).unsigned_abs() as u64;
                        active += 3;
                    }
                }
                let mad = if active > 0 { diff_sum as f32 / active as f32 } else { 0.0 };
                if mad < 14.0 {
                    dup_pairs += 1;
                }
            }
        }
        if dup_pairs >= half.saturating_sub(1).max(2) {
            warnings.push(format!(
                "[Shift-Left] 原画表 '{}' 前后半周期有 {dup_pairs}/{half} 对帧高度雷同（同脚单腿跳风险），已自动去重为前半周期纯关键帧序列",
                label
            ));
        }
    }
    warnings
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
    // Measured per-actor visual bounds (fg_w, fg_h, head_top_y_in_canvas, center_x_in_canvas) in unscaled px
    let mut actor_visual_dims: HashMap<String, (f32, f32, f32, f32)> = HashMap::new();
    let bg_ambient_rgb = if spec.color_harmony_strength > 0.001 {
        spec.bg_image_path.as_deref().and_then(|p| sample_scene_bg_ambient_rgb(Path::new(p)))
    } else {
        None
    };

    for (idx, actor) in spec.actors.iter().enumerate() {
        let z_base = actor.z_layer.unwrap_or(10 + (idx as i32) * 15);
        let segs: Vec<ActionSegment> = parse_action_sequence_spec(&actor.actions);
        let actor_dir = work_dir.join(format!("actor_{}_{}", idx, actor.id));
        std::fs::create_dir_all(&actor_dir).map_err(|e| format!("创建角色目录失败: {e}"))?;

        if actor.cel_sheet_path.is_some() || !actor.action_cel_sheets.is_empty() {
            // TRADITIONAL HAND-DRAWN CEL-SHEET MODE (N×M base sheet + dedicated per-action 8f/16f sheets + optical-flow On-Ones inbetweening!)
            let cell_px = 260usize;
            let extract_bank = |s_path: &str, r: usize, c: usize, preserve_air: bool, inbetween: bool, tag: &str| -> Result<(Vec<String>, f32, f32, f32, f32), String> {
                let loaded_sheet = load_image_rgba(s_path)
                    .map_err(|e| format!("读取角色 '{}' 原画表 '{}' 失败: {e}", actor.id, s_path))?;
                let sw = loaded_sheet.width as usize;
                let sh = loaded_sheet.height as usize;
                let mut sheet_rgba = loaded_sheet.pixels.clone();
                for y in (sh * 92 / 100)..sh {
                    for x in (sw * 92 / 100)..sw {
                        let i = (y * sw + x) * 4;
                        sheet_rgba[i] = 255; sheet_rgba[i + 1] = 255; sheet_rgba[i + 2] = 255; sheet_rgba[i + 3] = 255;
                    }
                }
                let mut cels = extract_cel_grid_preserve_parts(
                    &sheet_rgba, sw, sh, r, c, actor.flip_x, cell_px, preserve_air,
                );
                if cels.is_empty() {
                    return Err(format!("角色 '{}' 原画表提取失败: {}", actor.id, s_path));
                }
                for cel in &mut cels {
                    if let Some(bg_rgb) = bg_ambient_rgb {
                        apply_env_color_harmony(&mut cel.rgba, bg_rgb, spec.color_harmony_strength);
                    }
                }
                // Optional optical-flow midpoint in-betweener: turns 8 keyframes into 16 silky 24fps On-Ones cels!
                let final_rgba_list: Vec<(u32, u32, Vec<u8>)> = if inbetween && cels.len() >= 2 {
                    let aligned: Vec<AlignedCel> = cels.iter().map(|cl| AlignedCel {
                        width: cl.width as u32,
                        height: cl.height as u32,
                        rgba: cl.rgba.clone(),
                        pivot_x: cl.width as f32 * 0.5,
                        pivot_y: cl.height as f32 - 8.0,
                    }).collect();
                    let mut out = Vec::with_capacity(aligned.len() * 2);
                    for i in 0..aligned.len() {
                        let a = &aligned[i];
                        let b = &aligned[(i + 1) % aligned.len()];
                        out.push((a.width, a.height, a.rgba.clone()));
                        let mid = synthesize_cel_inbetween(a, b, 0.5);
                        // Re-center synthesized in-between onto exact cell_px canvas
                        let mut fixed = vec![0u8; cell_px * cell_px * 4];
                        let ox = ((cell_px as f32 * 0.5) - mid.pivot_x).round() as i32;
                        let oy = ((cell_px as f32 - 8.0) - mid.pivot_y).round() as i32;
                        for my in 0..mid.height as i32 {
                            let dy = my + oy;
                            if dy < 0 || dy >= cell_px as i32 { continue; }
                            for mx in 0..mid.width as i32 {
                                let dx = mx + ox;
                                if dx < 0 || dx >= cell_px as i32 { continue; }
                                let si = (my as usize * mid.width as usize + mx as usize) * 4;
                                let di = (dy as usize * cell_px + dx as usize) * 4;
                                fixed[di..di + 4].copy_from_slice(&mid.rgba[si..si + 4]);
                            }
                        }
                        out.push((cell_px as u32, cell_px as u32, fixed));
                    }
                    out
                } else {
                    cels.into_iter().map(|cl| (cl.width as u32, cl.height as u32, cl.rgba)).collect()
                };
                // Shift-Left auto-dedup: if an 8-frame sheet's second half is a near-duplicate of the first half,
                // trim to the crisp unique half-cycle so characters NEVER stutter/hop on the same leg!
                let mut deduped = final_rgba_list;
                if !inbetween {
                    let dup_warns = audit_cel_bank_duplicates(&deduped, &format!("{}:{}", actor.id, tag));
                    if !dup_warns.is_empty() && deduped.len() >= 8 {
                        for w in &dup_warns { eprintln!("{w}"); }
                        deduped.truncate(deduped.len() / 2);
                    }
                }
                let mut max_foot_y = 0usize;
                let mut min_head_y = cell_px;
                let mut min_fg_x = cell_px;
                let mut max_fg_x = 0usize;
                let mut paths = Vec::with_capacity(deduped.len());
                for (ci, (cw, ch, rgba)) in deduped.into_iter().enumerate() {
                    let bb = measure_opaque_bbox(&rgba, cw as usize, ch as usize);
                    min_fg_x = min_fg_x.min(bb[0]);
                    min_head_y = min_head_y.min(bb[1]);
                    max_fg_x = max_fg_x.max(bb[2]);
                    max_foot_y = max_foot_y.max(bb[3]);
                    let cp = actor_dir.join(format!("cel_{tag}_{ci:02}.png"));
                    let png = yanshi_render::png::encode_png_fast(cw, ch, &rgba)
                        .ok_or_else(|| format!("编码 cel_{tag}_{ci:02}.png 失败"))?;
                    std::fs::write(&cp, png).map_err(|e| format!("写入 cel_{tag}_{ci:02}.png 失败: {e}"))?;
                    paths.push(cp.to_string_lossy().to_string());
                }
                Ok((paths, max_foot_y.max(1) as f32, min_head_y.min(cell_px - 1) as f32, min_fg_x as f32, max_fg_x.max(1) as f32))
            };

            let rows = actor.cel_rows.max(1) as usize;
            let cols = actor.cel_cols.max(1) as usize;
            let mut calibrated_foot_y = (cell_px as f32) - 8.0;
            let mut calibrated_head_y = 24.0f32;
            let mut calibrated_fg_w = 180.0f32;
            let mut calibrated_cx = cell_px as f32 * 0.5;
            let cel_png_paths = if let Some(ref sp) = actor.cel_sheet_path {
                let (paths, fy, hy, x0, x1) = extract_bank(sp, rows, cols, false, false, "base")?;
                calibrated_foot_y = fy;
                calibrated_head_y = hy;
                calibrated_fg_w = (x1 - x0).max(60.0);
                calibrated_cx = (x0 + x1) * 0.5;
                paths
            } else {
                Vec::new()
            };
            let mut action_banks: HashMap<String, (Vec<String>, Vec<String>, Vec<String>, u32, Vec<u32>, bool, f32, f32)> = HashMap::new();
            for (act_key, bank) in &actor.action_cel_sheets {
                let (mut paths, mut fy, mut hy, mut x0, mut x1) = extract_bank(
                    &bank.path,
                    bank.rows.max(1) as usize,
                    bank.cols.max(1) as usize,
                    bank.preserve_airborne_y,
                    bank.inbetween_on_ones,
                    &format!("{act_key}_s0"),
                )?;
                for (ei, ep) in bank.extra_paths.iter().enumerate() {
                    let (epaths, efy, ehy, ex0, ex1) = extract_bank(
                        ep,
                        bank.rows.max(1) as usize,
                        bank.cols.max(1) as usize,
                        bank.preserve_airborne_y,
                        bank.inbetween_on_ones,
                        &format!("{act_key}_s{}", ei + 1),
                    )?;
                    paths.extend(epaths);
                    fy = fy.max(efy);
                    hy = hy.min(ehy);
                    x0 = x0.min(ex0);
                    x1 = x1.max(ex1);
                }
                if !bank.cel_indices.is_empty() {
                    let selected: Vec<String> = bank
                        .cel_indices
                        .iter()
                        .filter_map(|&idx| paths.get(idx).cloned())
                        .collect();
                    if !selected.is_empty() {
                        paths = selected;
                    }
                }
                if cel_png_paths.is_empty() || act_key.eq_ignore_ascii_case("run") {
                    calibrated_foot_y = fy;
                    calibrated_head_y = hy;
                    calibrated_fg_w = (x1 - x0).max(60.0);
                    calibrated_cx = (x0 + x1) * 0.5;
                }
                let eff_hold = if bank.inbetween_on_ones { 1 } else { bank.hold.max(1) };
                let (mid_fog_paths, far_fog_paths) = if spec.atmospheric_fog_strength > 0.01 {
                    let fog_rgb = bg_ambient_rgb.unwrap_or([218.0, 212.0, 198.0]);
                    let mut mp = Vec::with_capacity(paths.len());
                    let mut fp = Vec::with_capacity(paths.len());
                    for (pi, pp) in paths.iter().enumerate() {
                        if let Ok(img) = load_image_rgba(pp) {
                            let m_rgba = apply_atmospheric_fog_and_prefilter(
                                &img.pixels, img.width as usize, img.height as usize,
                                fog_rgb, spec.atmospheric_fog_strength * 0.45, false,
                            );
                            let f_rgba = apply_atmospheric_fog_and_prefilter(
                                &img.pixels, img.width as usize, img.height as usize,
                                fog_rgb, spec.atmospheric_fog_strength, true,
                            );
                            let m_path = work_dir.join(format!("fog_mid_{}_{}_{}.png", actor.id, act_key, pi));
                            let f_path = work_dir.join(format!("fog_far_{}_{}_{}.png", actor.id, act_key, pi));
                            if let Some(enc) = yanshi_render::png::encode_png_fast(img.width, img.height, &m_rgba) {
                                let _ = std::fs::write(&m_path, enc);
                            }
                            if let Some(enc) = yanshi_render::png::encode_png_fast(img.width, img.height, &f_rgba) {
                                let _ = std::fs::write(&f_path, enc);
                            }
                            mp.push(m_path.to_string_lossy().to_string());
                            fp.push(f_path.to_string_lossy().to_string());
                        } else {
                            mp.push(pp.clone());
                            fp.push(pp.clone());
                        }
                    }
                    (mp, fp)
                } else {
                    (Vec::new(), Vec::new())
                };
                action_banks.insert(act_key.to_ascii_lowercase(), (paths, mid_fog_paths, far_fog_paths, eff_hold, bank.cel_holds.clone(), bank.preserve_airborne_y, fy, (fy - hy).max(32.0)));
            }
            let calibrated_fg_h = (calibrated_foot_y - calibrated_head_y).max(80.0);
            actor_visual_dims.insert(actor.id.clone(), (calibrated_fg_w, calibrated_fg_h, calibrated_head_y, calibrated_cx));

            // Ensure BG track is added once (on idx == 0)
            if idx == 0 {
                if let Some(ref far_path) = spec.far_bg_image_path {
                    let far_img = load_image_rgba(far_path)
                        .map_err(|e| format!("读取远景多平面图层失败: {e}"))?;
                    let overscan = 1.12f32;
                    let sx = (spec.width as f32 * overscan) / far_img.width.max(1) as f32;
                    let sy = (spec.height as f32 * overscan) / far_img.height.max(1) as f32;
                    let tx = -(spec.width as f32 * (overscan - 1.0)) * 0.5;
                    let ty = -(spec.height as f32 * (overscan - 1.0)) * 0.5;
                    let far_tf = Transform2D { tx, ty, sx, sy, ..Transform2D::default() };
                    master_tracks.push(Track {
                        id: "far_bg_multiplane".into(),
                        name: "多平面远景视差层".into(),
                        parent_id: None,
                        z_index: -20,
                        depth: if spec.auto_dof_strength > 0.01 { -0.90 } else { 0.0 },
                        parallax_factor: 0.35,
                        screen_space: false,
                        blend_mode: BlendMode::SrcOver,
                        exposure: ExposureMode::OnOnes,
                        transform: AnimTrack::constant(far_tf),
                        visible: true,
                        in_frame: None,
                        out_frame: None,
                        motion_path: None,
                        reveal_mask: None,
                        effects: LayerEffects::default(),
                        oscillate: None,
                        matte_track_id: None,
                        matte_inverted: false,
                        matte_feather_px: 0.0,
                        matte_mode: Default::default(),
                        time_remap: None,
                        wind_warp: None,
                        content: TrackKind::BitmapRgba {
                            width: far_img.width,
                            height: far_img.height,
                            rgba_b64: String::new(),
                            file_path: Some(far_path.clone()),
                            source_layer_id: None,
                        },
                    });
                }
                if let Some(ref bg_p) = spec.bg_image_path {
                    let bg_im = load_image_rgba(bg_p)
                        .map_err(|e| format!("读取背景画作失败: {e}"))?;
                    let ov = if spec.camera_mode == CameraDirectorMode::StaticWide { 1.0f32 } else { 1.12f32 };
                    let bsx = (spec.width as f32 / bg_im.width.max(1) as f32) * ov;
                    let bsy = (spec.height as f32 / bg_im.height.max(1) as f32) * ov;
                    let btx = -(spec.width as f32) * (ov - 1.0) * 0.5;
                    let bty = -(spec.height as f32) * (ov - 1.0) * 0.5;
                    master_tracks.push(Track {
                        id: "bg_scene".into(), name: "背景画作".into(), parent_id: None,
                        z_index: 0, depth: if spec.auto_dof_strength > 0.01 { -0.22 } else { 0.0 }, parallax_factor: 0.85, screen_space: false,
                        blend_mode: BlendMode::SrcOver, exposure: ExposureMode::OnOnes,
                        transform: AnimTrack::constant(Transform2D { tx: btx, ty: bty, sx: bsx, sy: bsy, ..Transform2D::default() }),
                        visible: true, in_frame: None, out_frame: None, motion_path: None,
                        reveal_mask: None, effects: LayerEffects::default(), oscillate: None,
                        matte_track_id: None, matte_inverted: false, matte_feather_px: 0.0,
                        matte_mode: Default::default(), time_remap: None, wind_warp: None,
                        content: TrackKind::BitmapRgba {
                            width: bg_im.width, height: bg_im.height, rgba_b64: String::new(),
                            file_path: Some(bg_p.clone()), source_layer_id: None,
                        },
                    });
                }
            }

            let actor_total_f: u32 = segs.iter().map(|s| s.duration_frames.max(4)).sum();
            max_total_frames = max_total_frames.max(actor_total_f);

            let mut frame_paths = Vec::with_capacity(actor_total_f as usize + 1);
            let mut tf_kfs = Vec::with_capacity(actor_total_f as usize + 1);
            let mut sh_kfs = Vec::with_capacity(actor_total_f as usize + 1);
            let mut cur_x = actor.start_x;

            let mut seg_starts = Vec::with_capacity(segs.len());
            let mut acc = 0u32;
            for s in &segs { seg_starts.push(acc); acc += s.duration_frames.max(4); }

            let dir_sign = if actor.flip_x { -1.0f32 } else { 1.0f32 };
            for f in 0..=actor_total_f {
                let mut si = segs.len() - 1;
                for (k, &st) in seg_starts.iter().enumerate() {
                    if f >= st && f < st + segs[k].duration_frames.max(4) { si = k; break; }
                }
                let seg = segs[si];
                let lf = f.saturating_sub(seg_starts[si]);
                let dur = seg.duration_frames.max(4);
                let u = (lf as f32 / dur as f32).clamp(0.0, 1.0);

                // Check for a dedicated high-frame-count action cel bank first (e.g. 8-frame 2x4 RunSprint -> 16f On-Ones)!
                let bank_key = match seg.action {
                    RigActionPreset::RunSprint => "run",
                    RigActionPreset::WalkCycle => "walk",
                    RigActionPreset::SneakTiptoe => "sneak",
                    RigActionPreset::JumpAnticipate => "jump",
                    RigActionPreset::TalkExpressive => "talk",
                    RigActionPreset::IdleWave => "idle",
                };
                let mut used_airborne_bank = false;
                let mut bank_body_h = (calibrated_foot_y - calibrated_head_y).max(32.0);
                if let Some((b_paths, b_mid, b_far, b_hold, b_holds, b_air, _b_fy, b_bh)) = action_banks.get(bank_key) {
                    bank_body_h = *b_bh;
                    let bi = if !b_holds.is_empty() {
                        let cycle_len: u32 = b_paths.iter().enumerate()
                            .map(|(i, _)| b_holds.get(i).copied().unwrap_or(*b_hold).max(1))
                            .sum::<u32>()
                            .max(1);
                        let mut rem = lf % cycle_len;
                        let mut chosen = 0usize;
                        for i in 0..b_paths.len() {
                            let h_i = b_holds.get(i).copied().unwrap_or(*b_hold).max(1);
                            if rem < h_i {
                                chosen = i;
                                break;
                            }
                            rem -= h_i;
                        }
                        chosen
                    } else {
                        ((lf / (*b_hold).max(1)) as usize) % b_paths.len()
                    };
                    let t_preview = if max_total_frames > 1 { f as f32 / (max_total_frames - 1) as f32 } else { 0.0 };
                    let mf_prev = actor.move_end_frac.unwrap_or(1.0).clamp(0.08, 1.0);
                    let tm_prev = (t_preview / mf_prev).clamp(0.0, 1.0);
                    let cur_gy_prev = actor.ground_y + (actor.end_ground_y.unwrap_or(actor.ground_y) - actor.ground_y) * tm_prev;
                    let chosen_path = if !b_far.is_empty() && cur_gy_prev < 548.0 {
                        b_far[bi].clone()
                    } else if !b_mid.is_empty() && cur_gy_prev < 595.0 {
                        b_mid[bi].clone()
                    } else {
                        b_paths[bi].clone()
                    };
                    frame_paths.push(chosen_path);
                    used_airborne_bank = *b_air;
                } else if !cel_png_paths.is_empty() {
                    let row = match seg.action {
                        RigActionPreset::TalkExpressive | RigActionPreset::IdleWave => 0,
                        RigActionPreset::WalkCycle | RigActionPreset::SneakTiptoe => 1.min(rows - 1),
                        RigActionPreset::RunSprint => 2.min(rows - 1),
                        RigActionPreset::JumpAnticipate => 3.min(rows - 1),
                    };
                    let col = if seg.action == RigActionPreset::JumpAnticipate {
                        if u < 0.22 { 0 } else if u < 0.45 { 1.min(cols - 1) } else if u < 0.78 { 2.min(cols - 1) } else { 3.min(cols - 1) }
                    } else {
                        let hold = if actor.cel_hold > 0 {
                            actor.cel_hold
                        } else {
                            match seg.action {
                                RigActionPreset::RunSprint => 2,
                                RigActionPreset::WalkCycle | RigActionPreset::SneakTiptoe => 4,
                                _ => 8,
                            }
                        };
                        ((lf / hold.max(1)) as usize) % cols
                    };
                    let cell_idx = (row * cols + col).min(cel_png_paths.len() - 1);
                    frame_paths.push(cel_png_paths[cell_idx].clone());
                }

                let (vx, jump_y) = match seg.action {
                    RigActionPreset::WalkCycle => (3.8 * dir_sign, 0.0),
                    RigActionPreset::SneakTiptoe => (2.2 * dir_sign, 0.0),
                    RigActionPreset::RunSprint => (6.8 * dir_sign, if used_airborne_bank { 0.0 } else { -5.0 * ((lf as f32 * 0.45).sin().abs()) }),
                    RigActionPreset::JumpAnticipate => {
                        let jy = if u >= 0.22 && u <= 0.78 {
                            let arc = (((u - 0.22) / 0.56) * std::f32::consts::PI).sin();
                            -98.0 * arc
                        } else { 0.0 };
                        (1.8 * dir_sign, jy)
                    }
                    _ => (0.0, 0.0),
                };
                let t_cut = if max_total_frames > 1 { f as f32 / (max_total_frames - 1) as f32 } else { 0.0 };
                let move_frac = actor.move_end_frac.unwrap_or(1.0).clamp(0.08, 1.0);
                let t_move_raw = (t_cut / move_frac).clamp(0.0, 1.0);
                let t_move = if move_frac < 0.99 {
                    1.0 - (1.0 - t_move_raw) * (1.0 - t_move_raw)
                } else {
                    t_move_raw
                };
                if let Some(ex) = actor.end_x {
                    cur_x = actor.start_x + (ex - actor.start_x) * t_move;
                } else if f > 0 {
                    cur_x += vx * actor.scale;
                }

                // True 2.5D/3D Perspective Depth Trajectory + Exact Body-Height Proportion Calibration!
                let interp_gy = if let Some(egy) = actor.end_ground_y {
                    actor.ground_y + (egy - actor.ground_y) * t_move
                } else {
                    actor.ground_y
                };
                let interp_scale = if let Some(th0) = actor.target_height_px {
                    let th1 = actor.end_target_height_px.unwrap_or(th0);
                    let cur_th = th0 + (th1 - th0) * t_move;
                    (cur_th / bank_body_h).clamp(0.25, 3.5)
                } else if let Some(es) = actor.end_scale {
                    actor.scale + (es - actor.scale) * t_move
                } else {
                    actor.scale
                };
                let foot_center_x = cur_x + calibrated_cx * interp_scale;
                let (dyn_gy, depth_mul) = if actor.cast_shadow && !spec.ground_profile.is_empty() {
                    sample_ground_profile(&spec.ground_profile, foot_center_x, interp_gy)
                } else {
                    (interp_gy, 1.0)
                };
                let eff_scale = interp_scale * depth_mul;
                let dyn_base_y = dyn_gy - calibrated_foot_y * eff_scale;
                // Optional high-altitude diagonal swoop entry (e.g. start_air_y = -280px -> lands smoothly by 35% of cut!)
                let swoop_y = if let Some(say) = actor.start_air_y {
                    let t_air = (t_cut / 0.35).clamp(0.0, 1.0);
                    say * (1.0 - t_air) * (1.0 - t_air)
                } else {
                    0.0
                };
                let eff_jump_y = if actor.start_air_y.is_some() { swoop_y } else { jump_y * depth_mul };
                let (sx_b, sy_b) = if seg.action == RigActionPreset::JumpAnticipate && u < 0.22 && actor.start_air_y.is_none() {
                    (eff_scale * 1.04, eff_scale * 0.95)
                } else {
                    (eff_scale, eff_scale)
                };
                tf_kfs.push(Keyframe {
                    frame: f as f32,
                    value: Transform2D {
                        tx: cur_x, ty: dyn_base_y + eff_jump_y, sx: sx_b, sy: sy_b, ..Transform2D::default()
                    },
                    easing: Easing::Linear,
                });
                let air_t = (-eff_jump_y / 140.0).clamp(0.0, 1.0);
                let sh_sc = (1.0 - 0.42 * air_t) * eff_scale;
                sh_kfs.push(Keyframe {
                    frame: f as f32,
                    value: Transform2D {
                        tx: cur_x + calibrated_cx * eff_scale - 80.0,
                        ty: dyn_gy - 30.0,
                        sx: sh_sc, sy: sh_sc * 0.75,
                        opacity: 1.0 - 0.45 * air_t,
                        pivot_x: 80.0, pivot_y: 30.0,
                        ..Transform2D::default()
                    },
                    easing: Easing::Linear,
                });
                if idx == 0 && f % 6 == 0 {
                    lead_x_samples.push((f as f32, cur_x + (cell_px as f32 * actor.scale * 0.5)));
                }
            }

            let resolved_exposure = match spec.cel_cadence {
                CelCadence::OnTwos => ExposureMode::OnTwos,
                CelCadence::OnOnes => ExposureMode::OnOnes,
                CelCadence::Auto => {
                    if segs.iter().any(|s| matches!(s.action, RigActionPreset::RunSprint | RigActionPreset::JumpAnticipate)) {
                        ExposureMode::OnOnes
                    } else {
                        ExposureMode::OnTwos
                    }
                }
            };

            // Grounded 3-ring soft cast shadow (skipped automatically for flying actors with cast_shadow=false!)
            if actor.cast_shadow {
                master_tracks.push(Track {
                id: format!("shadow_{}", actor.id),
                name: format!("接地阴影:{}", actor.id),
                parent_id: None, z_index: z_base, depth: 0.0, parallax_factor: 1.0,
                screen_space: false, blend_mode: BlendMode::SrcOver, exposure: resolved_exposure,
                transform: AnimTrack::from_keyframes(sh_kfs[0].value, sh_kfs),
                visible: true, in_frame: None, out_frame: None, motion_path: None,
                reveal_mask: None, effects: LayerEffects::default(), oscillate: None,
                matte_track_id: None, matte_inverted: false, matte_feather_px: 0.0,
                matte_mode: Default::default(), time_remap: None, wind_warp: None,
                content: TrackKind::StaticShapes {
                    canvas_w: 160, canvas_h: 60,
                    shapes: vec![
                        VectorShape::Ellipse { cx: 80.0, cy: 30.0, rx: 58.0, ry: 15.0, fill: [24, 20, 18, 28], stroke: None, stroke_width: 0.0, rot_deg: 0.0 },
                        VectorShape::Ellipse { cx: 80.0, cy: 30.0, rx: 42.0, ry: 10.5, fill: [20, 16, 14, 48], stroke: None, stroke_width: 0.0, rot_deg: 0.0 },
                        VectorShape::Ellipse { cx: 80.0, cy: 30.0, rx: 25.0, ry: 6.2, fill: [16, 12, 10, 66], stroke: None, stroke_width: 0.0, rot_deg: 0.0 },
                    ],
                },
            });
            }

            // Hand-drawn transparent cel sequence track (ZERO body shattering!)
            master_tracks.push(Track {
                id: format!("rig_{}", actor.id),
                name: format!("原画序列角色:{}", actor.id),
                parent_id: None, z_index: z_base + 5,
                depth: if spec.auto_dof_strength > 0.01 {
                    let avg_gy = 0.5 * (actor.ground_y + actor.end_ground_y.unwrap_or(actor.ground_y));
                    ((avg_gy - 615.0) / 180.0).clamp(-0.65, 0.55)
                } else {
                    0.0
                },
                parallax_factor: 1.0,
                screen_space: false, blend_mode: BlendMode::SrcOver, exposure: resolved_exposure,
                transform: AnimTrack::from_keyframes(tf_kfs[0].value, tf_kfs),
                visible: true, in_frame: None, out_frame: None, motion_path: None,
                reveal_mask: None,
                effects: LayerEffects {
                    cast_shadow: if spec.real_cast_shadow && actor.cast_shadow {
                        Some(CastShadow {
                            skew_x: 0.52,
                            scale_y: 0.24,
                            offset_y: -6.0,
                            opacity: 0.30,
                            blur_px: 3.5,
                            color: [16, 18, 24, 255],
                        })
                    } else {
                        None
                    },
                    rim_light: if spec.rim_light_strength > 0.01 {
                        Some(RimLight {
                            angle_deg: spec.rim_light_angle_deg,
                            follow_point_light: false,
                            color: [248, 244, 226, 255],
                            width_px: 3.5,
                            intensity: spec.rim_light_strength,
                        })
                    } else {
                        None
                    },
                    ..LayerEffects::default()
                },
                oscillate: None,
                matte_track_id: None, matte_inverted: false, matte_feather_px: 0.0,
                matte_mode: Default::default(), time_remap: None, wind_warp: None,
                content: TrackKind::BitmapSequence {
                    canvas_w: cell_px as u32,
                    canvas_h: cell_px as u32,
                    frames_dir: None,
                    frame_paths,
                    hold: 1,
                    loop_mode: LoopMode::HoldLast,
                    start_frame_offset: 0,
                    time_remap: None,
                },
            });
            continue;
        }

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

        if let Some(bg_rgb) = bg_ambient_rgb {
            apply_env_color_harmony(&mut rgba, bg_rgb, spec.color_harmony_strength);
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

        for mut tr in sub_proj.tracks {
            if tr.id == "bg_scene" {
                master_tracks.push(tr);
                continue;
            }
            let resolved_exposure = match spec.cel_cadence {
                CelCadence::OnTwos => ExposureMode::OnTwos,
                CelCadence::OnOnes => ExposureMode::OnOnes,
                CelCadence::Auto => {
                    let has_fast_action = segs
                        .iter()
                        .any(|s| matches!(s.action, RigActionPreset::RunSprint | RigActionPreset::JumpAnticipate));
                    if has_fast_action {
                        ExposureMode::OnOnes
                    } else {
                        ExposureMode::OnTwos
                    }
                }
            };
            if tr.id == "hero_ground_shadow" {
                if !actor.cast_shadow { continue; }
                tr.id = format!("shadow_{}", actor.id);
                tr.name = format!("接地阴影:{}", actor.id);
                tr.z_index = z_base;
                tr.exposure = resolved_exposure;
            } else {
                tr.id = format!("rig_{}", actor.id);
                tr.name = format!("角色:{}", actor.id);
                tr.z_index = z_base + 5;
                tr.exposure = resolved_exposure;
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
    let has_explicit_3d_traj = spec.actors.iter().any(|a| a.end_x.is_some() || a.end_ground_y.is_some());
    if !has_explicit_3d_traj && spec.actors.len() >= 2 && spec.min_actor_spacing_px > 10.0 {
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

    // Shift-Left Walkable Stage Bounds Clamping: prevent ANY actor from walking off-screen or clipping into background props!
    if let Some([wx_min, wx_max]) = spec.walkable_x_range {
        for actor in &spec.actors {
            let rig_id = format!("rig_{}", actor.id);
            let sh_id = format!("shadow_{}", actor.id);
            let mut deltas: Vec<f32> = Vec::new();
            if let Some(tr) = master_tracks.iter_mut().find(|t| t.id == rig_id) {
                for kf in &mut tr.transform.keyframes {
                    let orig = kf.value.tx;
                    let clamped = orig.clamp(wx_min, wx_max);
                    deltas.push(clamped - orig);
                    kf.value.tx = clamped;
                }
            }
            if let Some(sh_tr) = master_tracks.iter_mut().find(|t| t.id == sh_id) {
                for (i, kf) in sh_tr.transform.keyframes.iter_mut().enumerate() {
                    if let Some(&dx) = deltas.get(i) {
                        kf.value.tx += dx;
                    }
                }
            }
        }
    }

    // Collect per-actor contact dust puffs (Run strides + Jump takeoff/landing) & landing camera impact frames!
    let mut landing_impact_frames: Vec<u32> = Vec::new();
    if spec.fx_dust_puffs {
        let dust_path = work_dir.join("fx_dust_puff.png");
        let (dw, dh) = write_cel_dust_puff_png(&dust_path)?;
        let dust_path_str = dust_path.to_string_lossy().to_string();
        let mut puff_idx = 0usize;

        for (idx, actor) in spec.actors.iter().enumerate() {
            let rig_id = format!("rig_{}", actor.id);
            let rig_track = match master_tracks.iter().find(|t| t.id == rig_id) {
                Some(t) => t.clone(),
                None => continue,
            };
            let segs = parse_action_sequence_spec(&actor.actions);
            let z_base = 10 + (idx as i32) * 15;
            let drift_dir = if actor.flip_x { 1.0f32 } else { -1.0f32 };
            let mut cur_f = 0u32;
            let mut spawn_events: Vec<(u32, f32)> = Vec::new();
            for seg in &segs {
                match seg.action {
                    RigActionPreset::JumpAnticipate => {
                        let takeoff_f = cur_f + 3;
                        let land_f = cur_f + seg.duration_frames.saturating_sub(5);
                        if takeoff_f < max_total_frames {
                            spawn_events.push((takeoff_f, 0.85 * actor.scale));
                        }
                        if land_f < max_total_frames {
                            spawn_events.push((land_f, 1.20 * actor.scale));
                            landing_impact_frames.push(land_f);
                        }
                    }
                    RigActionPreset::RunSprint => {
                        let mut f = cur_f + 4;
                        while f + 4 < cur_f + seg.duration_frames && f < max_total_frames {
                            spawn_events.push((f, 0.72 * actor.scale));
                            f += 10;
                        }
                    }
                    _ => {}
                }
                cur_f += seg.duration_frames;
            }

            let loaded_w = load_image_rgba(&actor.image_path)
                .map(|im| im.width as f32)
                .unwrap_or(240.0);
            for (spawn_f, smul) in spawn_events {
                let tf = rig_track.transform.sample(spawn_f as f32);
                let foot_x = tf.tx + loaded_w * actor.scale * 0.45;
                let end_f = (spawn_f + 11).min(max_total_frames);
                let k0 = Transform2D {
                    tx: foot_x - dw as f32 * 0.5,
                    ty: actor.ground_y - dh as f32 * 0.65,
                    sx: 0.35 * smul,
                    sy: 0.30 * smul,
                    rot_deg: 0.0,
                    opacity: 0.0,
                    pivot_x: dw as f32 * 0.5,
                    pivot_y: dh as f32 * 0.5,
                    ..Transform2D::default()
                };
                let k1 = Transform2D {
                    tx: k0.tx + drift_dir * 9.0,
                    ty: k0.ty - 7.0,
                    sx: 0.86 * smul,
                    sy: 0.78 * smul,
                    rot_deg: drift_dir * 6.0,
                    opacity: 0.72,
                    pivot_x: k0.pivot_x,
                    pivot_y: k0.pivot_y,
                    ..Transform2D::default()
                };
                let k2 = Transform2D {
                    tx: k0.tx + drift_dir * 30.0,
                    ty: k0.ty - 22.0,
                    sx: 1.28 * smul,
                    sy: 1.12 * smul,
                    rot_deg: drift_dir * 16.0,
                    opacity: 0.0,
                    pivot_x: k0.pivot_x,
                    pivot_y: k0.pivot_y,
                    ..Transform2D::default()
                };
                master_tracks.push(Track {
                    id: format!("fx_dust_{}_{}", actor.id, puff_idx),
                    name: format!("脚步扬尘:{}:{}", actor.id, puff_idx),
                    parent_id: None,
                    z_index: z_base + 2,
                    depth: 0.0,
                    parallax_factor: 1.0,
                    screen_space: false,
                    blend_mode: BlendMode::SrcOver,
                    exposure: ExposureMode::OnOnes,
                    transform: AnimTrack::from_keyframes(
                        k0,
                        vec![
                            Keyframe { frame: spawn_f as f32, value: k0, easing: Easing::EaseOutQuad },
                            Keyframe { frame: (spawn_f + 2) as f32, value: k1, easing: Easing::EaseOutQuad },
                            Keyframe { frame: end_f as f32, value: k2, easing: Easing::EaseOutQuad },
                        ],
                    ),
                    visible: true,
                    in_frame: Some(spawn_f),
                    out_frame: Some(end_f),
                    motion_path: None,
                    reveal_mask: None,
                    effects: LayerEffects::default(),
                    oscillate: None,
                    matte_track_id: None,
                    matte_inverted: false,
                    matte_feather_px: 0.0,
                    matte_mode: Default::default(),
                    time_remap: None,
                    wind_warp: None,
                    content: TrackKind::BitmapRgba {
                        width: dw,
                        height: dh,
                        rgba_b64: String::new(),
                        file_path: Some(dust_path_str.clone()),
                        source_layer_id: None,
                    },
                });
                puff_idx += 1;
            }
        }
    }

    // Hand-drawn speed lines during RunSprint & comic shock sparks on JumpAnticipate takeoff!
    if spec.fx_speed_lines || spec.fx_action_sparks || spec.fx_sweat_drops || spec.fx_ink_splashes {
        let speed_path = work_dir.join("fx_speed_lines.png");
        let spark_path = work_dir.join("fx_action_spark.png");
        let (sw, sh) = if spec.fx_speed_lines { write_cel_speed_lines_png(&speed_path)? } else { (128, 48) };
        let (kw, kh) = if spec.fx_action_sparks { write_cel_action_spark_png(&spark_path)? } else { (64, 64) };
        let speed_path_str = speed_path.to_string_lossy().to_string();
        let spark_path_str = spark_path.to_string_lossy().to_string();
        let sweat_path = work_dir.join("fx_sweat_drops.png");
        let (ww, wh) = if spec.fx_sweat_drops { write_cel_sweat_drops_png(&sweat_path)? } else { (48, 48) };
        let sweat_path_str = sweat_path.to_string_lossy().to_string();
        let ink_splash_path = work_dir.join("fx_ink_splash.png");
        let (iw, ih) = if spec.fx_ink_splashes { write_cel_ink_splash_png(&ink_splash_path)? } else { (128, 128) };
        let ink_splash_path_str = ink_splash_path.to_string_lossy().to_string();
        let mut fx_counter = 0usize;

        for (idx, actor) in spec.actors.iter().enumerate() {
            let rig_id = format!("rig_{}", actor.id);
            let rig_track = match master_tracks.iter().find(|t| t.id == rig_id) {
                Some(t) => t.clone(),
                None => continue,
            };
            let (aw, ah, head_top_off, cx_off) = if let Some(&(fw, fh, hy, cx)) = actor_visual_dims.get(&actor.id) {
                (fw * actor.scale, fh * actor.scale, hy * actor.scale, cx * actor.scale)
            } else {
                let loaded = load_image_rgba(&actor.image_path).ok();
                let w0 = loaded.as_ref().map(|im| im.width as f32).unwrap_or(240.0) * actor.scale;
                let h0 = loaded.as_ref().map(|im| im.height as f32).unwrap_or(240.0) * actor.scale;
                (w0, h0, h0 * 0.12, w0 * 0.5)
            };
            let segs = parse_action_sequence_spec(&actor.actions);
            let z_base = 10 + (idx as i32) * 15;
            let drift_dir = if actor.flip_x { 1.0f32 } else { -1.0f32 };
            let mut cur_f = 0u32;

            for seg in &segs {
                if spec.fx_speed_lines && seg.action == RigActionPreset::RunSprint {
                    let mut f = cur_f + 3;
                    while f + 5 < cur_f + seg.duration_frames && f < max_total_frames {
                        let tf = rig_track.transform.sample(f as f32);
                        let end_f = (f + 6).min(max_total_frames);
                        let sx_mul = (0.85 * actor.scale) * if actor.flip_x { -1.0 } else { 1.0 };
                        let base_x = tf.tx + if actor.flip_x { aw * 0.88 } else { aw * 0.02 } - sw as f32 * 0.5;
                        let base_y = actor.ground_y - ah * 0.56 - sh as f32 * 0.5;
                        let k0 = Transform2D {
                            tx: base_x,
                            ty: base_y,
                            sx: sx_mul * 0.7,
                            sy: 0.80 * actor.scale,
                            opacity: 0.0,
                            pivot_x: sw as f32 * 0.5,
                            pivot_y: sh as f32 * 0.5,
                            ..Transform2D::default()
                        };
                        let k1 = Transform2D {
                            tx: base_x + drift_dir * 12.0,
                            ty: base_y,
                            sx: sx_mul,
                            sy: 0.88 * actor.scale,
                            opacity: 0.62,
                            pivot_x: k0.pivot_x,
                            pivot_y: k0.pivot_y,
                            ..Transform2D::default()
                        };
                        let k2 = Transform2D {
                            tx: base_x + drift_dir * 34.0,
                            ty: base_y,
                            sx: sx_mul * 1.15,
                            sy: 0.72 * actor.scale,
                            opacity: 0.0,
                            pivot_x: k0.pivot_x,
                            pivot_y: k0.pivot_y,
                            ..Transform2D::default()
                        };
                        master_tracks.push(Track {
                            id: format!("fx_speed_{}_{}", actor.id, fx_counter),
                            name: format!("冲刺速度线:{}:{}", actor.id, fx_counter),
                            parent_id: None,
                            z_index: z_base + 1,
                            depth: 0.0,
                            parallax_factor: 1.0,
                            screen_space: false,
                            blend_mode: BlendMode::SrcOver,
                            exposure: ExposureMode::OnOnes,
                            transform: AnimTrack::from_keyframes(
                                k0,
                                vec![
                                    Keyframe { frame: f as f32, value: k0, easing: Easing::EaseOutQuad },
                                    Keyframe { frame: (f + 2) as f32, value: k1, easing: Easing::Linear },
                                    Keyframe { frame: end_f as f32, value: k2, easing: Easing::EaseOutQuad },
                                ],
                            ),
                            visible: true,
                            in_frame: Some(f),
                            out_frame: Some(end_f),
                            motion_path: None,
                            reveal_mask: None,
                            effects: LayerEffects::default(),
                            oscillate: None,
                            matte_track_id: None,
                            matte_inverted: false,
                            matte_feather_px: 0.0,
                            matte_mode: Default::default(),
                            time_remap: None,
                            wind_warp: None,
                            content: TrackKind::BitmapRgba {
                                width: sw,
                                height: sh,
                                rgba_b64: String::new(),
                                file_path: Some(speed_path_str.clone()),
                                source_layer_id: None,
                            },
                        });
                        fx_counter += 1;
                        f += 12;
                    }
                }
                if spec.fx_action_sparks && seg.action == RigActionPreset::JumpAnticipate {
                    let f = cur_f + 4;
                    if f + 6 < max_total_frames {
                        let tf = rig_track.transform.sample(f as f32);
                        let end_f = (f + 8).min(max_total_frames);
                        let sx_base = tf.tx + aw * 0.50 - kw as f32 * 0.5;
                        let sy_base = tf.ty - kh as f32 * 0.15;
                        let k0 = Transform2D {
                            tx: sx_base,
                            ty: sy_base + 8.0,
                            sx: 0.35 * actor.scale,
                            sy: 0.35 * actor.scale,
                            opacity: 0.0,
                            pivot_x: kw as f32 * 0.5,
                            pivot_y: kh as f32 * 0.65,
                            ..Transform2D::default()
                        };
                        let k1 = Transform2D {
                            tx: sx_base,
                            ty: sy_base - 6.0,
                            sx: 1.05 * actor.scale,
                            sy: 1.05 * actor.scale,
                            opacity: 0.92,
                            pivot_x: k0.pivot_x,
                            pivot_y: k0.pivot_y,
                            ..Transform2D::default()
                        };
                        let k2 = Transform2D {
                            tx: sx_base,
                            ty: sy_base - 14.0,
                            sx: 1.22 * actor.scale,
                            sy: 1.22 * actor.scale,
                            opacity: 0.0,
                            pivot_x: k0.pivot_x,
                            pivot_y: k0.pivot_y,
                            ..Transform2D::default()
                        };
                        master_tracks.push(Track {
                            id: format!("fx_spark_{}_{}", actor.id, fx_counter),
                            name: format!("起跳惊叹星芒:{}:{}", actor.id, fx_counter),
                            parent_id: None,
                            z_index: z_base + 8,
                            depth: 0.0,
                            parallax_factor: 1.0,
                            screen_space: false,
                            blend_mode: BlendMode::SrcOver,
                            exposure: ExposureMode::OnOnes,
                            transform: AnimTrack::from_keyframes(
                                k0,
                                vec![
                                    Keyframe { frame: f as f32, value: k0, easing: Easing::EaseOutQuad },
                                    Keyframe { frame: (f + 2) as f32, value: k1, easing: Easing::EaseOutQuad },
                                    Keyframe { frame: end_f as f32, value: k2, easing: Easing::EaseOutQuad },
                                ],
                            ),
                            visible: true,
                            in_frame: Some(f),
                            out_frame: Some(end_f),
                            motion_path: None,
                            reveal_mask: None,
                            effects: LayerEffects::default(),
                            oscillate: None,
                            matte_track_id: None,
                            matte_inverted: false,
                            matte_feather_px: 0.0,
                            matte_mode: Default::default(),
                            time_remap: None,
                            wind_warp: None,
                            content: TrackKind::BitmapRgba {
                                width: kw,
                                height: kh,
                                rgba_b64: String::new(),
                                file_path: Some(spark_path_str.clone()),
                                source_layer_id: None,
                            },
                        });
                        fx_counter += 1;
                    }
                }
                if spec.fx_sweat_drops && seg.action == RigActionPreset::RunSprint {
                    let mut f = cur_f + 6;
                    while f + 7 < cur_f + seg.duration_frames && f < max_total_frames {
                        let tf = rig_track.transform.sample(f as f32);
                        let end_f = (f + 8).min(max_total_frames);
                        let sx_base = tf.tx + cx_off + if actor.flip_x { aw * 0.36 } else { -aw * 0.38 } - ww as f32 * 0.5;
                        let sy_base = tf.ty + head_top_off + ah * 0.12 - wh as f32 * 0.5;
                        let k0 = Transform2D {
                            tx: sx_base, ty: sy_base + 4.0,
                            sx: 0.45 * actor.scale, sy: 0.45 * actor.scale, opacity: 0.0,
                            pivot_x: ww as f32 * 0.5, pivot_y: wh as f32 * 0.5, ..Transform2D::default()
                        };
                        let k1 = Transform2D {
                            tx: sx_base + drift_dir * 10.0, ty: sy_base - 8.0,
                            sx: 0.92 * actor.scale, sy: 0.92 * actor.scale, rot_deg: drift_dir * 14.0, opacity: 0.88,
                            pivot_x: k0.pivot_x, pivot_y: k0.pivot_y, ..Transform2D::default()
                        };
                        let k2 = Transform2D {
                            tx: sx_base + drift_dir * 24.0, ty: sy_base + 4.0,
                            sx: 0.65 * actor.scale, sy: 0.65 * actor.scale, rot_deg: drift_dir * 28.0, opacity: 0.0,
                            pivot_x: k0.pivot_x, pivot_y: k0.pivot_y, ..Transform2D::default()
                        };
                        master_tracks.push(Track {
                            id: format!("fx_sweat_{}_{}", actor.id, fx_counter),
                            name: format!("飞溅汗珠:{}:{}", actor.id, fx_counter),
                            parent_id: None, z_index: z_base + 8, depth: 0.0, parallax_factor: 1.0,
                            screen_space: false, blend_mode: BlendMode::SrcOver, exposure: ExposureMode::OnOnes,
                            transform: AnimTrack::from_keyframes(k0, vec![
                                Keyframe { frame: f as f32, value: k0, easing: Easing::EaseOutQuad },
                                Keyframe { frame: (f + 3) as f32, value: k1, easing: Easing::EaseOutQuad },
                                Keyframe { frame: end_f as f32, value: k2, easing: Easing::EaseInQuad },
                            ]),
                            visible: true, in_frame: Some(f), out_frame: Some(end_f),
                            motion_path: None, reveal_mask: None, effects: LayerEffects::default(),
                            oscillate: None, matte_track_id: None, matte_inverted: false,
                            matte_feather_px: 0.0, matte_mode: Default::default(), time_remap: None, wind_warp: None,
                            content: TrackKind::BitmapRgba {
                                width: ww, height: wh, rgba_b64: String::new(),
                                file_path: Some(sweat_path_str.clone()), source_layer_id: None,
                            },
                        });
                        fx_counter += 1;
                        f += 16;
                    }
                }
                if spec.fx_ink_splashes && (seg.action == RigActionPreset::JumpAnticipate || seg.action == RigActionPreset::RunSprint) {
                    let burst_frames: Vec<u32> = if seg.action == RigActionPreset::JumpAnticipate {
                        vec![cur_f + (seg.duration_frames / 3).max(4), cur_f + (seg.duration_frames * 2 / 3).max(12)]
                    } else {
                        vec![cur_f + (seg.duration_frames / 2).max(8)]
                    };
                    for bf in burst_frames {
                        if bf + 6 < max_total_frames {
                            let tf = rig_track.transform.sample(bf as f32);
                            let end_f = (bf + 10).min(max_total_frames);
                            let dir_x = if actor.flip_x { -1.0f32 } else { 1.0f32 };
                            let bx = tf.tx + aw * (0.50 + 0.22 * dir_x) - iw as f32 * 0.5;
                            let by = tf.ty + ah * 0.34 - ih as f32 * 0.5;
                            let k0 = Transform2D {
                                tx: bx, ty: by,
                                sx: 0.45 * actor.scale, sy: 0.45 * actor.scale,
                                rot_deg: if idx % 2 == 0 { -14.0 } else { 18.0 }, opacity: 0.0,
                                pivot_x: iw as f32 * 0.5, pivot_y: ih as f32 * 0.5, ..Transform2D::default()
                            };
                            let k1 = Transform2D {
                                tx: bx + dir_x * 16.0, ty: by - 8.0,
                                sx: 1.18 * actor.scale, sy: 1.18 * actor.scale,
                                rot_deg: if idx % 2 == 0 { 6.0 } else { -8.0 }, opacity: 0.90,
                                pivot_x: k0.pivot_x, pivot_y: k0.pivot_y, ..Transform2D::default()
                            };
                            let k2 = Transform2D {
                                tx: bx + dir_x * 32.0, ty: by - 16.0,
                                sx: 1.48 * actor.scale, sy: 1.48 * actor.scale,
                                rot_deg: if idx % 2 == 0 { 16.0 } else { -18.0 }, opacity: 0.0,
                                pivot_x: k0.pivot_x, pivot_y: k0.pivot_y, ..Transform2D::default()
                            };
                            master_tracks.push(Track {
                                id: format!("fx_ink_splash_{}_{}", actor.id, fx_counter),
                                name: format!("泼墨飞溅:{}:{}", actor.id, fx_counter),
                                parent_id: None, z_index: z_base + 12, depth: 0.0, parallax_factor: 1.0,
                                screen_space: false, blend_mode: BlendMode::SrcOver, exposure: ExposureMode::OnOnes,
                                transform: AnimTrack::from_keyframes(k0, vec![
                                    Keyframe { frame: bf as f32, value: k0, easing: Easing::EaseOutQuad },
                                    Keyframe { frame: (bf + 3).min(end_f) as f32, value: k1, easing: Easing::EaseOutQuad },
                                    Keyframe { frame: end_f as f32, value: k2, easing: Easing::EaseInQuad },
                                ]),
                                visible: true, in_frame: Some(bf), out_frame: Some(end_f),
                                motion_path: None, reveal_mask: None, effects: LayerEffects::default(),
                                oscillate: None, matte_track_id: None, matte_inverted: false,
                                matte_feather_px: 0.0, matte_mode: Default::default(), time_remap: None, wind_warp: None,
                                content: TrackKind::BitmapRgba {
                                    width: iw, height: ih, rgba_b64: String::new(),
                                    file_path: Some(ink_splash_path_str.clone()), source_layer_id: None,
                                },
                            });
                            fx_counter += 1;
                        }
                    }
                }
                cur_f += seg.duration_frames;
            }
        }
    }

    // Auto-attach fixed screen-space vintage double-line picture-book frame for LianhuanhuaPrint!
    if spec.film_finish == FilmFinishPreset::LianhuanhuaPrint {
        let frame_path = work_dir.join("fx_lianhuanhua_frame.png");
        let (fw, fh) = write_lianhuanhua_frame_png(&frame_path, spec.width, spec.height)?;
        master_tracks.push(Track {
            id: "fx_lianhuanhua_frame".into(),
            name: "连环画双线黑框画幅".into(),
            parent_id: None,
            z_index: 250,
            depth: 1.0,
            parallax_factor: 0.0,
            screen_space: true,
            blend_mode: BlendMode::SrcOver,
            exposure: ExposureMode::OnOnes,
            transform: AnimTrack::constant(Transform2D::default()),
            visible: true,
            in_frame: None,
            out_frame: None,
            motion_path: None,
            reveal_mask: None,
            effects: LayerEffects::default(),
            oscillate: None,
            matte_track_id: None,
            matte_inverted: false,
            matte_feather_px: 0.0,
            matte_mode: Default::default(),
            time_remap: None,
            wind_warp: None,
            content: TrackKind::BitmapRgba {
                width: fw,
                height: fh,
                rgba_b64: String::new(),
                file_path: Some(frame_path.to_string_lossy().to_string()),
                source_layer_id: None,
            },
        });
    }

    // Optional midground depth-occlusion props (sorted by ground_y so far actors pass BEHIND & near actors pass IN FRONT!)
    for prop in &spec.midground_props {
        let p_img = load_image_rgba(&prop.path)
            .map_err(|e| format!("读取中景遮挡道具 '{}' 失败: {e}", prop.id))?;
        let mut p_rgba = p_img.pixels.clone();
        let (pw, ph) = (p_img.width as usize, p_img.height as usize);
        let wm_pad = ((pw.max(ph) * 8) / 100).max(72);
        for y in ph.saturating_sub(wm_pad)..ph {
            for x in pw.saturating_sub(wm_pad)..pw {
                p_rgba[(y * pw + x) * 4 + 3] = 0;
            }
        }
        if let Some(bg_rgb) = bg_ambient_rgb {
            apply_env_color_harmony(&mut p_rgba, bg_rgb, spec.color_harmony_strength);
        }
        let mut max_y = ph.saturating_sub(1);
        'find_bot: for y in (0..ph).rev() {
            for x in 0..pw {
                if p_rgba[(y * pw + x) * 4 + 3] > 24 {
                    max_y = y;
                    break 'find_bot;
                }
            }
        }
        let cleaned_path = work_dir.join(format!("mid_prop_{}.png", prop.id));
        if let Some(enc) = yanshi_render::png::encode_png_fast(p_img.width, p_img.height, &p_rgba) {
            let _ = std::fs::write(&cleaned_path, enc);
        }
        let z_prop = ((prop.ground_y - 400.0).clamp(0.0, 400.0) * 0.2) as i32 + 10;
        let prop_depth = if spec.auto_dof_strength > 0.01 {
            ((prop.ground_y - 615.0) / 180.0).clamp(-0.55, 0.55)
        } else {
            0.0
        };
        let tx = prop.x - (pw as f32 * prop.scale) * 0.5;
        let ty = prop.ground_y - (max_y as f32 * prop.scale);
        master_tracks.push(Track {
            id: format!("mid_prop_{}", prop.id),
            name: format!("中景遮挡道具:{}", prop.id),
            parent_id: None,
            z_index: z_prop,
            depth: prop_depth,
            parallax_factor: prop.parallax_factor,
            screen_space: false,
            blend_mode: BlendMode::SrcOver,
            exposure: ExposureMode::OnOnes,
            transform: AnimTrack::constant(Transform2D { tx, ty, sx: prop.scale, sy: prop.scale, ..Transform2D::default() }),
            visible: true,
            in_frame: None,
            out_frame: None,
            motion_path: None,
            reveal_mask: None,
            effects: LayerEffects {
                cast_shadow: if spec.real_cast_shadow {
                    Some(CastShadow {
                        skew_x: 0.48,
                        scale_y: 0.22,
                        offset_y: -4.0,
                        opacity: 0.26,
                        blur_px: 3.0,
                        color: [16, 18, 24, 255],
                    })
                } else {
                    None
                },
                ..LayerEffects::default()
            },
            oscillate: None,
            matte_track_id: None,
            matte_inverted: false,
            matte_feather_px: 0.0,
            matte_mode: Default::default(),
            time_remap: None,
            wind_warp: None,
            content: TrackKind::BitmapRgba {
                width: p_img.width,
                height: p_img.height,
                rgba_b64: String::new(),
                file_path: Some(cleaned_path.to_string_lossy().to_string()),
                source_layer_id: None,
            },
        });
    }

    // Optional multiplane foreground parallax layer (1.32x parallax above all characters)
    if let Some(ref fg_path) = spec.fg_image_path {
        let fg_img = load_image_rgba(fg_path)
            .map_err(|e| format!("读取前景多平面图层失败: {e}"))?;
        let sx = spec.width as f32 / fg_img.width.max(1) as f32;
        let sy = spec.height as f32 / fg_img.height.max(1) as f32;
        let fg_tf = Transform2D { sx, sy, ..Transform2D::default() };
        master_tracks.push(Track {
            id: "fg_multiplane".into(),
            name: "多平面前景视差层".into(),
            parent_id: None,
            z_index: 200,
            depth: if spec.auto_dof_strength > 0.01 { 0.90 } else { 0.0 },
            parallax_factor: 1.32,
            screen_space: false,
            blend_mode: BlendMode::SrcOver,
            exposure: ExposureMode::OnOnes,
            transform: AnimTrack::constant(fg_tf),
            visible: true,
            in_frame: None,
            out_frame: None,
            motion_path: None,
            reveal_mask: None,
            effects: LayerEffects::default(),
            oscillate: None,
            matte_track_id: None,
            matte_inverted: false,
            matte_feather_px: 0.0,
            matte_mode: Default::default(),
            time_remap: None,
            wind_warp: None,
            content: TrackKind::BitmapRgba {
                width: fg_img.width,
                height: fg_img.height,
                rgba_b64: String::new(),
                file_path: Some(fg_path.clone()),
                source_layer_id: None,
            },
        });
    }

    let base_pp = spec.film_finish.to_post_process();
    let mut pp_keyframes: Vec<PostProcessKeyframe> = Vec::new();
    if spec.film_finish != FilmFinishPreset::None && !landing_impact_frames.is_empty() {
        landing_impact_frames.sort_unstable();
        landing_impact_frames.dedup();
        pp_keyframes.push(PostProcessKeyframe {
            frame: 0.0,
            value: base_pp,
            easing: Easing::Linear,
        });
        for lf in landing_impact_frames {
            let pre_f = lf.saturating_sub(1) as f32;
            let impact_pp = PostProcess {
                shake_amplitude: if matches!(spec.film_finish, FilmFinishPreset::SumiInkMonochrome | FilmFinishPreset::LianhuanhuaPrint) { 6.2 } else { 4.2 },
                shake_frequency: 18.0,
                exposure_flash: if spec.film_finish == FilmFinishPreset::SumiInkMonochrome { 0.28 } else if spec.film_finish == FilmFinishPreset::LianhuanhuaPrint { 0.18 } else { 0.0 },
                ..base_pp
            };
            pp_keyframes.push(PostProcessKeyframe {
                frame: pre_f,
                value: base_pp,
                easing: Easing::Linear,
            });
            pp_keyframes.push(PostProcessKeyframe {
                frame: lf as f32,
                value: impact_pp,
                easing: Easing::EaseOutQuad,
            });
            pp_keyframes.push(PostProcessKeyframe {
                frame: (lf + 5).min(max_total_frames) as f32,
                value: base_pp,
                easing: Easing::EaseOutQuad,
            });
        }
    }

    let mut camera = Camera2D::centered(spec.width, spec.height);
    if spec.auto_dof_strength > 0.01 {
        camera.focus_depth = AnimTrack::constant(0.0);
        camera.dof_strength = AnimTrack::constant(spec.auto_dof_strength.clamp(0.0, 12.0));
    }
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
        CameraDirectorMode::TwoShotAutoFrame => {
            let mut x_kfs = Vec::new();
            let mut z_kfs = Vec::new();
            for f in (0..=max_total_frames).step_by(6) {
                let mut min_ax = f32::MAX;
                let mut max_ax = f32::MIN;
                for actor in &spec.actors {
                    let rig_id = format!("rig_{}", actor.id);
                    if let Some(tr) = master_tracks.iter().find(|t| t.id == rig_id) {
                        let cx = tr.transform.sample(f as f32).tx + 120.0 * actor.scale;
                        min_ax = min_ax.min(cx);
                        max_ax = max_ax.max(cx);
                    }
                }
                if min_ax <= max_ax {
                    let mid_x = (min_ax + max_ax) * 0.5;
                    let span = (max_ax - min_ax).max(180.0);
                    let cam_x = (cx0 * 0.45 + mid_x * 0.55).clamp(cx0 * 0.80, cx0 * 1.20);
                    let ideal_zoom = ((spec.width as f32 * 0.62) / (span + 260.0)).clamp(1.04, 1.20);
                    x_kfs.push(Keyframe { frame: f as f32, value: cam_x, easing: Easing::Linear });
                    z_kfs.push(Keyframe { frame: f as f32, value: ideal_zoom, easing: Easing::Linear });
                }
            }
            if !x_kfs.is_empty() {
                camera.x = AnimTrack::from_keyframes(cx0, x_kfs);
                camera.y = AnimTrack::constant(cy0 + 18.0);
                camera.zoom = AnimTrack::from_keyframes(1.08, z_kfs);
            }
        }
        CameraDirectorMode::CloseUpActor => {
            let target_actor = spec
                .focus_actor_id
                .as_deref()
                .and_then(|fid| spec.actors.iter().find(|a| a.id == fid))
                .or_else(|| spec.actors.first());
            if let Some(actor) = target_actor {
                let rig_id = format!("rig_{}", actor.id);
                if let Some(tr) = master_tracks.iter().find(|t| t.id == rig_id) {
                    let loaded_dim = load_image_rgba(&actor.image_path)
                        .map(|im| (im.width as f32 * actor.scale, im.height as f32 * actor.scale))
                        .unwrap_or((220.0 * actor.scale, 240.0 * actor.scale));
                    let mut x_kfs = Vec::new();
                    let mut y_kfs = Vec::new();
                    let mut z_kfs = Vec::new();
                    for f in (0..=max_total_frames).step_by(4) {
                        let tf = tr.transform.sample(f as f32);
                        let ax = (tf.tx + loaded_dim.0 * 0.5).clamp(cx0 * 0.55, cx0 * 1.45);
                        let ay = (tf.ty + loaded_dim.1 * 0.42).clamp(cy0 * 0.58, cy0 * 1.38);
                        let u = (f as f32 / max_total_frames.max(1) as f32).clamp(0.0, 1.0);
                        x_kfs.push(Keyframe { frame: f as f32, value: ax, easing: Easing::Linear });
                        y_kfs.push(Keyframe { frame: f as f32, value: ay, easing: Easing::Linear });
                        z_kfs.push(Keyframe {
                            frame: f as f32,
                            value: 1.44 + 0.08 * (u * std::f32::consts::PI).sin(),
                            easing: Easing::Linear,
                        });
                    }
                    if !x_kfs.is_empty() {
                        camera.x = AnimTrack::from_keyframes(x_kfs[0].value, x_kfs);
                        camera.y = AnimTrack::from_keyframes(y_kfs[0].value, y_kfs);
                        camera.zoom = AnimTrack::from_keyframes(1.44, z_kfs);
                    }
                }
            }
        }
        CameraDirectorMode::WhipPan => {
            let x0 = spec.actors.first().map(|a| (a.start_x + 120.0 * a.scale).clamp(cx0 * 0.72, cx0 * 1.28)).unwrap_or(cx0 * 0.85);
            let x1 = spec.actors.get(1).map(|a| (a.start_x + 120.0 * a.scale).clamp(cx0 * 0.72, cx0 * 1.28)).unwrap_or(cx0 * 1.15);
            let mid = (max_total_frames as f32 * 0.38).max(4.0);
            let end_pan = (mid + 12.0).min(max_total_frames as f32);
            camera.x = AnimTrack::from_keyframes(
                x0,
                vec![
                    Keyframe { frame: 0.0, value: x0, easing: Easing::Linear },
                    Keyframe { frame: mid, value: x0, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: end_pan, value: x1, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: max_total_frames as f32, value: x1, easing: Easing::Linear },
                ],
            );
            camera.zoom = AnimTrack::constant(1.16);
        }
        CameraDirectorMode::DollyInDramatic => {
            let target_actor = spec
                .focus_actor_id
                .as_deref()
                .and_then(|fid| spec.actors.iter().find(|a| a.id == fid))
                .or_else(|| spec.actors.first());
            let (tx_end, ty_end) = if let Some(a) = target_actor {
                let rig_id = format!("rig_{}", a.id);
                let end_tx = master_tracks
                    .iter()
                    .find(|t| t.id == rig_id)
                    .map(|t| t.transform.sample(max_total_frames as f32).tx)
                    .unwrap_or(a.start_x);
                (
                    (end_tx + 120.0 * a.scale).clamp(cx0 * 0.68, cx0 * 1.32),
                    (a.ground_y - 120.0 * a.scale).clamp(cy0 * 0.72, cy0 * 1.25),
                )
            } else {
                (cx0, cy0)
            };
            camera.x = AnimTrack::from_keyframes(
                cx0,
                vec![
                    Keyframe { frame: 0.0, value: cx0, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: max_total_frames as f32, value: tx_end, easing: Easing::EaseInOutCubic },
                ],
            );
            camera.y = AnimTrack::from_keyframes(
                cy0,
                vec![
                    Keyframe { frame: 0.0, value: cy0, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: max_total_frames as f32, value: ty_end, easing: Easing::EaseInOutCubic },
                ],
            );
            camera.zoom = AnimTrack::from_keyframes(
                1.02,
                vec![
                    Keyframe { frame: 0.0, value: 1.02, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: max_total_frames as f32, value: 1.36, easing: Easing::EaseInOutCubic },
                ],
            );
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
        post_process: base_pp,
        post_process_keyframes: pp_keyframes,
        variables: Default::default(),
    })
}


/// 电视动画分镜单镜头规格（对应真实 TV 动画分镜表中的一个 Cut）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TvCutSpec {
    pub cut_id: String,
    #[serde(default)]
    pub name: String,
    /// 本镜头多角色场景导演配置（含独立景别、角色动作、表情、环境色融合与成片调色）。
    pub scene: StudioSceneSpec,
    /// 与下一镜头之间的叠化帧数（`0` = 电视标准硬切 Hard Cut，`>0` = 叠化 CrossDissolve）。
    #[serde(default)]
    pub cross_dissolve_frames: u32,
    /// 本镜头可选对白 WAV 路径。
    #[serde(default)]
    pub dialogue_wav: Option<String>,
    /// 本镜头是否自动合成帧对齐拟音（默认开启）。
    #[serde(default = "default_true")]
    pub auto_foley: bool,
    /// 可选镜头级主字幕（自动按本镜头真实起止帧精确生成 SRT 时间码，杜绝手工字幕不同步！）。
    #[serde(default)]
    pub cut_subtitle: Option<String>,
    /// 可选镜头级英文副字幕（双语第二行）。
    #[serde(default)]
    pub cut_subtitle_en: Option<String>,
}

/// 电视动画多镜头成片剧集规格（`TvEpisodeSpec`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TvEpisodeSpec {
    #[serde(default = "default_title")]
    pub title: String,
    #[serde(default = "default_w")]
    pub width: u32,
    #[serde(default = "default_h")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// 可选全局双语/中文字幕 SRT 内容（自动渲染于 SMPTE Title-Safe 底部安全框内）。
    #[serde(default)]
    pub subtitle_srt: Option<String>,
    /// 可选全局连续背景音乐/总音轨 WAV 路径。
    #[serde(default)]
    pub master_audio_wav: Option<String>,
    pub cuts: Vec<TvCutSpec>,
}

/// 电视动画播出级质检报告（`TvBroadcastQcReport`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TvBroadcastQcReport {
    pub title: String,
    pub passed: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub cut_count: usize,
    pub total_frames: u32,
    pub duration_sec: f32,
    pub min_cut_frames: u32,
    pub foley_event_count: usize,
    pub audio_peak: f32,
    pub audio_rms_dbfs: f32,
    pub subtitle_cue_count: usize,
    pub warnings: Vec<String>,
}

/// 对电视动画多镜头剧集与总混音 WAV 执行播出级质检（剪辑节奏、最小镜头时长、跳切检测、音量削波与字幕可读性）。
pub fn audit_tv_episode_qc(
    ep: &TvEpisodeSpec,
    cut_frames: &[u32],
    foley_event_count: usize,
    master_wav: Option<&Path>,
) -> TvBroadcastQcReport {
    let mut warnings = Vec::new();
    let total_frames: u32 = cut_frames.iter().sum();
    let fps = ep.fps.max(1);
    let duration_sec = total_frames as f32 / fps as f32;
    let min_cut_frames = cut_frames.iter().copied().min().unwrap_or(0);

    if ep.width < 1280 || ep.height < 720 {
        warnings.push(format!("分辨率 {}x{} 低于 HD 720p 电视播出标准", ep.width, ep.height));
    }
    if min_cut_frames < 18 {
        warnings.push(format!("存在过短镜头 ({min_cut_frames} 帧 < 0.75s)，易造成闪切疲劳"));
    }
    for w in ep.cuts.windows(2) {
        if w[0].scene.camera_mode == w[1].scene.camera_mode
            && w[0].scene.camera_mode == CameraDirectorMode::StaticWide
            && w[0].cross_dissolve_frames == 0
        {
            warnings.push(format!(
                "镜头 '{}' → '{}' 连续使用固定全景硬切，建议切换景别或使用叠化以避免跳切",
                w[0].cut_id, w[1].cut_id
            ));
        }
    }

    let (mut peak, mut rms_dbfs) = (0.0f32, -96.0f32);
    if let Some(wp) = master_wav {
        if let Ok((pcm, _)) = read_wav_mono_f32(wp) {
            if !pcm.is_empty() {
                let mut sum_sq = 0.0f64;
                for &s in &pcm {
                    let a = s.abs();
                    if a > peak {
                        peak = a;
                    }
                    sum_sq += (s as f64) * (s as f64);
                }
                let rms = (sum_sq / pcm.len() as f64).sqrt().max(1e-6);
                rms_dbfs = (20.0 * rms.log10()) as f32;
                if peak > 0.99 {
                    warnings.push(format!("总音轨峰值 {peak:.3} 接近削波 (0 dBFS)"));
                }
            }
        }
    }

    let explicit_sub_cues = ep
        .subtitle_srt
        .as_deref()
        .map(|s| s.matches("-->").count())
        .unwrap_or(0);
    let cut_sub_cues = ep
        .cuts
        .iter()
        .filter(|c| {
            c.cut_subtitle.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false)
                || c.cut_subtitle_en.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false)
        })
        .count();
    let subtitle_cue_count = if explicit_sub_cues > 0 { explicit_sub_cues } else { cut_sub_cues };
    if subtitle_cue_count > 0 {
        let sub_safe_floor = ep.height as f32 - 66.0;
        for cut in &ep.cuts {
            for actor in &cut.scene.actors {
                if actor.ground_y > sub_safe_floor {
                    warnings.push(format!(
                        "[Shift-Left] 镜头 '{}' 角色 '{}' 接地线 ground_y={:.0} 进入字幕安全区 (>{:.0})，会与底部字幕重叠",
                        cut.cut_id, actor.id, actor.ground_y, sub_safe_floor
                    ));
                }
            }
        }
    }

    // Shift-Left Action Cadence & Pose-Density Gate: catch slideshow-like fight/run cuts (hold>6 or <4 poses)!
    for cut in &ep.cuts {
        for actor in &cut.scene.actors {
            let is_action_cut = actor.actions.contains("run") || actor.actions.contains("jump");
            if !is_action_cut { continue; }
            for (act_name, bank) in &actor.action_cel_sheets {
                if !(act_name.eq_ignore_ascii_case("run") || act_name.eq_ignore_ascii_case("jump")) {
                    continue;
                }
                let min_burst_hold = if !bank.cel_holds.is_empty() {
                    bank.cel_holds.iter().copied().min().unwrap_or(bank.hold)
                } else {
                    bank.hold
                };
                if min_burst_hold > 6 {
                    warnings.push(format!(
                        "动作原画卡顿预警: 镜头 {} 角色 {} 动作 {} 最快帧停留 {}f（<4 张/秒），建议增补原画姿态并将爆发段 hold 降至 2~4f（一拍二/一拍三）",
                        cut.cut_id, actor.id, act_name, min_burst_hold
                    ));
                }
                let effective_poses = if !bank.cel_indices.is_empty() {
                    bank.cel_indices.len()
                } else {
                    (bank.rows.max(1) * bank.cols.max(1)) as usize * (1 + bank.extra_paths.len())
                };
                if effective_poses < 4 {
                    warnings.push(format!(
                        "动作姿态过少预警: 镜头 {} 角色 {} 动作 {} 仅配置 {} 张姿态（<4 张），易产生幻灯片跳变感",
                        cut.cut_id, actor.id, act_name, effective_poses
                    ));
                }
            }
        }
    }

    // Shift-Left Anti-Crab-Walk 3D Perspective Facing Gate:
    // Moving strongly TOWARD camera (end_scale > 1.25*scale & end_ground_y > ground_y+40) MUST use front_3q poses;
    // Moving strongly AWAY into vanishing point (end_scale < 0.80*scale & end_ground_y < ground_y-40) MUST use back_3q poses!
    for cut in &ep.cuts {
        for actor in &cut.scene.actors {
            let egy = actor.end_ground_y.unwrap_or(actor.ground_y);
            let (s0, s1) = if let Some(th0) = actor.target_height_px {
                (th0, actor.end_target_height_px.unwrap_or(th0))
            } else {
                (actor.scale, actor.end_scale.unwrap_or(actor.scale))
            };
            let strong_approach = s1 > s0 * 1.25 && egy > actor.ground_y + 40.0;
            let strong_retreat = s1 < s0 * 0.80 && egy < actor.ground_y - 40.0;
            if !strong_approach && !strong_retreat { continue; }
            if let Some(bank) = actor.action_cel_sheets.get("run") {
                let angle = bank.pose_view_angle.as_deref().unwrap_or("side");
                if strong_approach && angle != "front_3q" {
                    warnings.push(format!(
                        "三维透视朝向违和预警(防螃蟹横移): 镜头 {} 角色 {} 正在迎面纵深冲向镜头，但奔跑原画朝向为 '{}'（需使用 'front_3q' 正面/四分之三迎面原画表）",
                        cut.cut_id, actor.id, angle
                    ));
                }
                if strong_retreat && angle != "back_3q" {
                    warnings.push(format!(
                        "三维透视朝向违和预警(防螃蟹横移): 镜头 {} 角色 {} 正在背向消失点远遁，但奔跑原画朝向为 '{}'（需使用 'back_3q' 背面/四分之三背影原画表）",
                        cut.cut_id, actor.id, angle
                    ));
                }
            }
        }
    }
    // Shift-Left Anti-Moonwalk Horizontal Vector Gate:
    // Forward running (non-recoil) with horizontal displacement |end_x - start_x| > 55px MUST match flip_x!
    for cut in &ep.cuts {
        for actor in &cut.scene.actors {
            let Some(ex) = actor.end_x else { continue; };
            let dx = ex - actor.start_x;
            if dx.abs() <= 55.0 { continue; }
            if let Some(bank) = actor.action_cel_sheets.get("run") {
                // Skip knockback/recoil sequences (e.g. soldiers staggered backward while facing attacker)
                let is_recoil = !bank.cel_indices.is_empty() && bank.cel_indices.iter().all(|&i| i >= 12);
                if is_recoil { continue; }
                let moving_left = dx < -55.0;
                let moving_right = dx > 55.0;
                // Only enforce when horizontal drift is clearly diagonal/lateral (not pure dead-center approach)
                if moving_left && !actor.flip_x {
                    warnings.push(format!(
                        "运动方向与朝向矛盾预警(防太空步/反跑): 镜头 {} 角色 {} 向左位移 {:.0}px 但 flip_x=false（面朝右）",
                        cut.cut_id, actor.id, dx
                    ));
                } else if moving_right && actor.flip_x {
                    warnings.push(format!(
                        "运动方向与朝向矛盾预警(防太空步/反跑): 镜头 {} 角色 {} 向右位移 {:.0}px 但 flip_x=true（面朝左）",
                        cut.cut_id, actor.id, dx
                    ));
                }
            }
        }
    }

    TvBroadcastQcReport {
        title: ep.title.clone(),
        passed: warnings.is_empty(),
        width: ep.width,
        height: ep.height,
        fps,
        cut_count: ep.cuts.len(),
        total_frames,
        duration_sec,
        min_cut_frames,
        foley_event_count,
        audio_peak: peak,
        audio_rms_dbfs: rms_dbfs,
        subtitle_cue_count,
        warnings,
    }
}

/// 将 `TvEpisodeSpec` 一键编排为完整的电视动画多镜头 `ShotSequence` + 跨镜总混音 WAV + 播出级质检报告。
pub fn build_tv_episode_sequence(
    ep: &TvEpisodeSpec,
    work_dir: &Path,
) -> Result<(ShotSequence, TvBroadcastQcReport), String> {
    if ep.cuts.is_empty() {
        return Err("TvEpisodeSpec 至少需要 1 个镜头 (cut)".into());
    }
    std::fs::create_dir_all(work_dir).map_err(|e| format!("创建剧集工作目录失败: {e}"))?;

    let sr = 24_000u32;
    let mut seq = ShotSequence::new(&ep.title, ep.width, ep.height, ep.fps);
    let mut cut_frames = Vec::with_capacity(ep.cuts.len());
    let mut master_pcm: Vec<f32> = Vec::new();
    let mut total_foley_events = 0usize;

    for (idx, cut) in ep.cuts.iter().enumerate() {
        let mut sc = cut.scene.clone();
        sc.width = ep.width;
        sc.height = ep.height;
        sc.fps = ep.fps;
        let cut_dir = work_dir.join(format!("cut_{:02}_{}", idx + 1, cut.cut_id));
        let proj = build_multi_actor_studio_project(&sc, &cut_dir)?;
        let n_frames = proj.total_frames;
        cut_frames.push(n_frames);

        // Synthesize or load per-cut audio and append continuously into episode master PCM
        let cut_wav = cut_dir.join("cut_mix.wav");
        let dlg_p = cut.dialogue_wav.as_deref().map(Path::new);
        if cut.auto_foley {
            let evs = synthesize_scene_foley_wav(&sc, n_frames, dlg_p, &cut_wav)?;
            total_foley_events += evs;
            let (pcm, _) = read_wav_mono_f32(&cut_wav)?;
            master_pcm.extend_from_slice(&pcm);
        } else if let Some(dp) = dlg_p {
            let (pcm, dsr) = read_wav_mono_f32(dp)?;
            let target_len = ((n_frames as f32 / ep.fps.max(1) as f32) * sr as f32).ceil() as usize;
            let ratio = dsr as f32 / sr as f32;
            for i in 0..target_len {
                let si = (i as f32 * ratio) as usize;
                master_pcm.push(pcm.get(si).copied().unwrap_or(0.0));
            }
        } else {
            let target_len = ((n_frames as f32 / ep.fps.max(1) as f32) * sr as f32).ceil() as usize;
            master_pcm.resize(master_pcm.len() + target_len, 0.0);
        }

        let mut clip = ShotClip::new(&cut.cut_id, proj);
        if !cut.name.is_empty() {
            clip.name = cut.name.clone();
        }
        if cut.cross_dissolve_frames > 0 && idx + 1 < ep.cuts.len() {
            clip.cross_transition_out = Some(CrossTransition {
                frames: cut.cross_dissolve_frames,
                kind: CrossTransitionKind::CrossDissolve,
                softness_px: 0.0,
            });
        }
        seq = seq.with_shot(clip);
    }

    // Mix optional continuous master_audio_wav (e.g. background score) underneath episode master PCM
    if let Some(ref m_wav) = ep.master_audio_wav {
        if let Ok((bgm, bsr)) = read_wav_mono_f32(Path::new(m_wav)) {
            let ratio = bsr as f32 / sr as f32;
            for (i, s) in master_pcm.iter_mut().enumerate() {
                let bi = (i as f32 * ratio) as usize;
                let b = bgm.get(bi).copied().unwrap_or(0.0);
                *s = (*s + b * 0.35).clamp(-0.98, 0.98);
            }
        }
    }

    // Encode episode master 16-bit mono WAV
    let master_wav_path = work_dir.join("episode_master_mix.wav");
    if !master_pcm.is_empty() {
        let mut pcm_bytes = Vec::with_capacity(master_pcm.len() * 2);
        for s in &master_pcm {
            pcm_bytes.extend_from_slice(&((*s * 32767.0) as i16).to_le_bytes());
        }
        let dlen = pcm_bytes.len() as u32;
        let mut wav = Vec::with_capacity(44 + pcm_bytes.len());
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
        std::fs::write(&master_wav_path, &wav).map_err(|e| format!("写入剧集总音轨失败: {e}"))?;
        seq = seq.with_audio(AudioClip {
            path: master_wav_path.to_string_lossy().to_string(),
            start_sec: 0.0,
            volume: 1.0,
            loop_audio: false,
            ..Default::default()
        });
    }

    // Shift-Left Cut-Locked Declarative Subtitles: if `subtitle_srt` is omitted, auto-generate
    // exact frame-accurate SRT timestamps from each cut's `cut_subtitle` / `cut_subtitle_en`!
    let auto_srt: Option<String> = if ep.subtitle_srt.is_some() {
        ep.subtitle_srt.clone()
    } else {
        let mut srt_out = String::new();
        let mut cue_idx = 1usize;
        let mut cursor_f = 0u32;
        let fps_f = ep.fps.max(1) as f32;
        let fmt_tc = |sec: f32| -> String {
            let ms_tot = (sec.max(0.0) * 1000.0).round() as u64;
            let h = ms_tot / 3_600_000;
            let m = (ms_tot % 3_600_000) / 60_000;
            let s = (ms_tot % 60_000) / 1000;
            let ms = ms_tot % 1000;
            format!("{h:02}:{m:02}:{s:02},{ms:03}")
        };
        for (ci, cut) in ep.cuts.iter().enumerate() {
            let dur_f = cut_frames.get(ci).copied().unwrap_or(24);
            if let Some(ref main_txt) = cut.cut_subtitle {
                let t0 = (cursor_f + 3) as f32 / fps_f;
                let t1 = (cursor_f + dur_f.saturating_sub(3)).max(cursor_f + 6) as f32 / fps_f;
                srt_out.push_str(&format!("{cue_idx}\n{} --> {}\n{main_txt}\n", fmt_tc(t0), fmt_tc(t1)));
                if let Some(ref en_txt) = cut.cut_subtitle_en {
                    srt_out.push_str(&format!("{en_txt}\n"));
                }
                srt_out.push('\n');
                cue_idx += 1;
            }
            cursor_f += dur_f;
        }
        if srt_out.is_empty() { None } else { Some(srt_out) }
    };

    // Broadcast Title-Safe global bilingual subtitles (SMPTE RP 2046 bottom safe margin)
    if let Some(ref srt) = auto_srt {
        seq.global_subtitle = Some(GlobalSubtitleConfig {
            srt_path: None,
            srt_content: Some(srt.clone()),
            font_size: 22.0,
            secondary_font_size: 14.0,
            font_family: None,
            font_path: None,
            color: [255, 254, 246, 255],
            secondary_color: [240, 244, 252, 255],
            stroke_color: [12, 12, 16, 255],
            stroke_width: 4.0,
            bg_box_color: None,
            bottom_margin_px: 10.0,
        });
    }

    let qc = audit_tv_episode_qc(ep, &cut_frames, total_foley_events, Some(&master_wav_path));
    if let Ok(qc_json) = serde_json::to_string_pretty(&qc) {
        let _ = std::fs::write(work_dir.join("broadcast_qc_report.json"), qc_json);
    }
    Ok((seq, qc))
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

    #[test]
    fn cel_dust_puff_png_and_film_finish_presets_work() {
        let tmp = std::env::temp_dir().join("yanshi_test_dust_puff.png");
        let (w, h) = write_cel_dust_puff_png(&tmp).expect("write dust puff");
        assert_eq!((w, h), (96, 64));
        let bytes = std::fs::read(&tmp).expect("read png");
        assert!(bytes.len() > 200);
        let _ = std::fs::remove_file(&tmp);

        let pp = FilmFinishPreset::Technicolor1940s.to_post_process();
        assert!(pp.vignette_strength > 0.1 && pp.grain_strength > 0.01 && pp.filmic_tone_map);
        let pp_none = FilmFinishPreset::None.to_post_process();
        assert_eq!(pp_none.vignette_strength, 0.0);
    }

    #[test]
    fn speed_lines_action_sparks_and_auto_foley_synthesizer_work() {
        let sp = std::env::temp_dir().join("yanshi_test_speed.png");
        let sk = std::env::temp_dir().join("yanshi_test_spark.png");
        let fw = std::env::temp_dir().join("yanshi_test_foley.wav");
        assert_eq!(write_cel_speed_lines_png(&sp).expect("speed"), (128, 48));
        assert_eq!(write_cel_action_spark_png(&sk).expect("spark"), (64, 64));

        let spec = StudioSceneSpec {
            title: "foley_test".into(),
            width: 1280,
            height: 720,
            fps: 24,
            bg_image_path: None,
            far_bg_image_path: None,
            fg_image_path: None,
            midground_props: Vec::new(),
            auto_dof_strength: 0.0,
            atmospheric_fog_strength: 0.0,
            real_cast_shadow: false,
            rim_light_strength: 0.0,
            rim_light_angle_deg: -55.0,
            camera_mode: CameraDirectorMode::TwoShotAutoFrame,
            min_actor_spacing_px: 295.0,
            fx_dust_puffs: true,
            fx_speed_lines: true,
            fx_action_sparks: true,
            fx_sweat_drops: true,
            fx_ink_splashes: false,
            film_finish: FilmFinishPreset::Technicolor1940s,
            focus_actor_id: None,
            color_harmony_strength: 0.10,
            cel_cadence: CelCadence::OnTwos,
            walkable_x_range: None, ground_profile: Vec::new(),
            actors: vec![ActorRigSpec {
                id: "hero".into(),
                image_path: String::new(),
                profile: CharacterProfile::CartoonMascot,
                flip_x: false,
                start_x: 100.0,
                ground_y: 650.0,
                scale: 1.0,
                actions: "sneak:24,jump:24,run:24".into(),
                facial_acting: false,
                audio_wav_path: None,
                cel_sheet_path: None,
                cel_rows: 4,
                cel_cols: 4,
                cel_hold: 0,
                action_cel_sheets: HashMap::new(),
                cast_shadow: true, z_layer: None, end_x: None, end_ground_y: None, end_scale: None, start_air_y: None, target_height_px: None, end_target_height_px: None, move_end_frac: None,
            }],
        };
        let evs = synthesize_scene_foley_wav(&spec, 72, None, &fw).expect("foley wav");
        assert!(evs >= 6, "expected >=6 foley cues, got {evs}");
        let (pcm, sr) = read_wav_mono_f32(&fw).expect("read foley wav");
        assert_eq!(sr, 24_000);
        assert!(pcm.iter().any(|v| v.abs() > 0.05), "foley waveform must be non-silent");
        let _ = std::fs::remove_file(&sp);
        let _ = std::fs::remove_file(&sk);
        let _ = std::fs::remove_file(&fw);
    }

    #[test]
    fn env_color_harmony_and_tv_broadcast_qc_work() {
        // Warm sunlit background should gently warm white cel pixels while keeping dark ink untouched
        let mut cel = vec![
            240, 240, 240, 255, // white fur
            20, 20, 20, 255,    // black ink outline
        ];
        apply_env_color_harmony(&mut cel, [235.0, 195.0, 135.0], 0.15);
        assert!(cel[0] > cel[2], "white fur must warm toward sunlit background");
        assert_eq!(&cel[4..8], &[20, 20, 20, 255], "dark ink outline must stay crisp");

        let dummy_scene = StudioSceneSpec {
            title: "cut".into(),
            width: 1280,
            height: 720,
            fps: 24,
            bg_image_path: None,
            far_bg_image_path: None,
            fg_image_path: None,
            midground_props: Vec::new(),
            auto_dof_strength: 0.0,
            atmospheric_fog_strength: 0.0,
            real_cast_shadow: false,
            rim_light_strength: 0.0,
            rim_light_angle_deg: -55.0,
            camera_mode: CameraDirectorMode::TwoShotAutoFrame,
            min_actor_spacing_px: 295.0,
            fx_dust_puffs: true,
            fx_speed_lines: true,
            fx_action_sparks: true,
            fx_sweat_drops: true,
            fx_ink_splashes: false,
            film_finish: FilmFinishPreset::Technicolor1940s,
            focus_actor_id: None,
            color_harmony_strength: 0.10,
            cel_cadence: CelCadence::OnTwos,
            walkable_x_range: None, ground_profile: Vec::new(),
            actors: vec![],
        };
        let ep = TvEpisodeSpec {
            title: "TV_QC_Test".into(),
            width: 1280,
            height: 720,
            fps: 24,
            subtitle_srt: Some("1\n00:00:00,000 --> 00:00:01,500\n测试台词\n".into()),
            master_audio_wav: None,
            cuts: vec![
                TvCutSpec {
                    cut_id: "c1".into(),
                    name: "Wide".into(),
                    scene: dummy_scene.clone(),
                    cross_dissolve_frames: 0,
                    dialogue_wav: None,
                    auto_foley: true,
                    cut_subtitle: None,
                    cut_subtitle_en: None,
                },
                TvCutSpec {
                    cut_id: "c2".into(),
                    name: "CU".into(),
                    scene: StudioSceneSpec {
                        camera_mode: CameraDirectorMode::CloseUpActor,
                        ..dummy_scene
                    },
                    cross_dissolve_frames: 0,
                    dialogue_wav: None,
                    auto_foley: true,
                    cut_subtitle: None,
                    cut_subtitle_en: None,
                },
            ],
        };
        let qc = audit_tv_episode_qc(&ep, &[48, 48], 10, None);
        assert!(qc.passed, "valid 2-cut TV episode should pass broadcast QC: {:?}", qc.warnings);
        assert_eq!(qc.subtitle_cue_count, 1);
    }

    #[test]
    fn shift_left_gates_catch_duplicate_cel_half_cycle_and_subtitle_foot_collision() {
        // 1) Duplicate 8-frame sheet (Row 2 == Row 1) must be flagged automatically!
        let mut fake_cel = vec![0u8; 32 * 32 * 4];
        for y in 8..24 {
            for x in 8..24 {
                let i = (y * 32 + x) * 4;
                fake_cel[i..i + 4].copy_from_slice(&[60, 170, 235, 255]);
            }
        }
        let dup_bank: Vec<(u32, u32, Vec<u8>)> = (0..8).map(|_| (32, 32, fake_cel.clone())).collect();
        let dup_warns = audit_cel_bank_duplicates(&dup_bank, "test_run");
        assert!(!dup_warns.is_empty(), "Shift-Left gate must catch near-duplicate half-cycle cels");

        // 2) Actor ground_y=690 inside 720p subtitle zone must be flagged by broadcast QC!
        let mut bad_scene = StudioSceneSpec {
            title: "sub_test".into(), width: 1280, height: 720, fps: 24,
            bg_image_path: None, far_bg_image_path: None, fg_image_path: None, midground_props: Vec::new(), auto_dof_strength: 0.0, atmospheric_fog_strength: 0.0, real_cast_shadow: false, rim_light_strength: 0.0, rim_light_angle_deg: -55.0, camera_mode: CameraDirectorMode::TwoShotAutoFrame,
            min_actor_spacing_px: 295.0, fx_dust_puffs: true, fx_speed_lines: true,
            fx_action_sparks: true, fx_sweat_drops: true, fx_ink_splashes: false, film_finish: FilmFinishPreset::AnimeCel,
            focus_actor_id: None, color_harmony_strength: 0.04, cel_cadence: CelCadence::Auto,
            walkable_x_range: Some([20.0, 680.0]), ground_profile: Vec::new(),
            actors: vec![ActorRigSpec {
                id: "hero".into(), image_path: String::new(), profile: CharacterProfile::CartoonMascot,
                flip_x: false, start_x: 100.0, ground_y: 690.0, scale: 1.0, actions: "run:24".into(),
                facial_acting: false, audio_wav_path: None, cel_sheet_path: None,
                cel_rows: 4, cel_cols: 4, cel_hold: 0, action_cel_sheets: HashMap::new(), cast_shadow: true, z_layer: None, end_x: None, end_ground_y: None, end_scale: None, start_air_y: None, target_height_px: None, end_target_height_px: None, move_end_frac: None,
            }],
        };
        let bad_ep = TvEpisodeSpec {
            title: "BadSub".into(), width: 1280, height: 720, fps: 24,
            subtitle_srt: Some("1\n00:00:00,000 --> 00:00:01,000\n测试\n".into()),
            master_audio_wav: None,
            cuts: vec![TvCutSpec {
                cut_id: "c1".into(), name: "c1".into(), scene: bad_scene.clone(),
                cross_dissolve_frames: 0, dialogue_wav: None, auto_foley: false, cut_subtitle: None, cut_subtitle_en: None,
            }],
        };
        let qc_bad = audit_tv_episode_qc(&bad_ep, &[24], 0, None);
        assert!(!qc_bad.passed, "Shift-Left QC must fail when actor feet collide with subtitle zone");

        // 3) Moving ground_y to 638 clears the subtitle zone and passes QC!
        bad_scene.actors[0].ground_y = 638.0;
        let ok_ep = TvEpisodeSpec { cuts: vec![TvCutSpec {
            cut_id: "c1".into(), name: "c1".into(), scene: bad_scene,
            cross_dissolve_frames: 0, dialogue_wav: None, auto_foley: false, cut_subtitle: None, cut_subtitle_en: None,
        }], ..bad_ep };
        let qc_ok = audit_tv_episode_qc(&ok_ep, &[24], 0, None);
        assert!(qc_ok.passed, "Clean ground_y=638 should pass Shift-Left QC: {:?}", qc_ok.warnings);
    }

    #[test]
    fn ground_profile_interpolates_bridge_arch_elevation_and_perspective_depth_scale() {
        let bridge = vec![
            GroundWaypoint { x: 200.0, y: 610.0, scale_mul: 1.10 },
            GroundWaypoint { x: 750.0, y: 470.0, scale_mul: 0.76 },
            GroundWaypoint { x: 1000.0, y: 550.0, scale_mul: 0.84 },
        ];
        let (y_fg, s_fg) = sample_ground_profile(&bridge, 200.0, 600.0);
        let (y_top, s_top) = sample_ground_profile(&bridge, 750.0, 600.0);
        let (y_mid, s_mid) = sample_ground_profile(&bridge, 475.0, 600.0);
        assert!((y_fg - 610.0).abs() < 0.1 && (s_fg - 1.10).abs() < 0.01);
        assert!((y_top - 470.0).abs() < 0.1 && (s_top - 0.76).abs() < 0.01);
        assert!(y_mid < y_fg && y_mid > y_top, "midpoint must climb smoothly along bridge arch: {y_mid}");
        assert!(s_mid < s_fg && s_mid > s_top, "scale must shrink smoothly with perspective depth: {s_mid}");
    }
}
