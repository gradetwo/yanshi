//! 2D 生物力学步态库与 BVH 动捕 2D 侧视投影导入器。
//!
//! 解决“手工猜骨骼角度导致走路/脚掌僵硬”的核心痛点，提供两类开箱即用的自然动作数据：
//! 1. **内置经典步态曲线（无需外部文件，1 行代码注入任意 `Rig2D`）**：
//!    - `GaitStyle::WinterHumanWalk`：源自 David A. Winter 经典人类步态生物力学标准表（含真实脚跟着地 Heel-Strike → 全掌平贴 Flat-Foot → 蹬地滚转 Toe-Off → 摆动期抬脚尖）；
//!    - `GaitStyle::WilliamsBriskWalk`：源自 Richard Williams《动画师生存手册》8 姿态经典 2D 走路（Contact → Down → Passing → Up）；
//!    - `GaitStyle::CartoonSneak`：经典 2D 踮脚潜行步态；
//!    - `GaitStyle::CartoonRun`：带腾空相的经典 2D 冲刺跑。
//! 2. **标准 `.bvh` 动捕文件 2D 矢状面投影导入器（`import_bvh_2d_sagittal`）**：
//!    可直接导入 CMU Mocap Database / Mixamo 等免费开源 `.bvh` 真人动捕文件并自动映射为 `Rig2D` 关键帧轨道。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::keyframe::{AnimTrack, Easing, Keyframe};
use crate::rig::{BonePose, PoseCue, PoseLayer, PoseSnapshot};

/// 内置 2D 双足自然步态风格预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GaitStyle {
    /// David A. Winter 标准人类生物力学自然步行（最写实、脚掌滚转最自然，推荐 24~28 帧/周期）。
    WinterHumanWalk,
    /// Richard Williams《动画师生存手册》8 姿态轻快 2D 动画步行（推荐 20~24 帧/周期）。
    WilliamsBriskWalk,
    /// 经典卡通踮脚潜行步态（深屈膝、高抬腿、身体前倾，推荐 32~40 帧/周期）。
    CartoonSneak,
    /// 经典卡通带腾空相奔跑（推荐 12~16 帧/周期）。
    CartoonRun,
}

/// 双足骨架的骨骼 ID 映射表（支持 2 骨腿或带脚踝/脚掌的 3 骨腿，以及可选双臂与躯干）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BipedBoneMap {
    pub hip: String,
    #[serde(default)]
    pub torso: Option<String>,
    pub r_thigh: String,
    pub r_shin: String,
    /// 可选右脚掌/脚踝骨骼 ID（启用后自动输出真实 Heel-Flat-Toe 脚掌滚转角！）。
    #[serde(default)]
    pub r_foot: Option<String>,
    pub l_thigh: String,
    pub l_shin: String,
    /// 可选左脚掌/脚踝骨骼 ID。
    #[serde(default)]
    pub l_foot: Option<String>,
    #[serde(default)]
    pub r_upper_arm: Option<String>,
    #[serde(default)]
    pub r_forearm: Option<String>,
    #[serde(default)]
    pub l_upper_arm: Option<String>,
    #[serde(default)]
    pub l_forearm: Option<String>,
}

/// 单个规范化相位（8 等分步态周期）的矢状面生物力学采样点（面朝右侧，向下为 `+90°`）。
#[derive(Debug, Clone, Copy)]
struct GaitSample {
    /// 骨盆垂直起伏（像素，负=抬高，正=下沉）。
    hip_dy: f32,
    /// 躯干相对竖直的前倾角（度，正=前倾）。
    torso_lean_deg: f32,
    /// 支撑/参考腿的大腿世界角（度，90=垂直向下，<90=前迈，>90=后蹬）。
    thigh_deg: f32,
    /// 膝盖相对大腿的弯曲角（度，>=0 向后正常屈膝）。
    knee_deg: f32,
    /// 脚掌相对水平面的目标世界角（度：负=脚尖翘起脚跟着地，0=全掌平贴地面，正=脚跟抬起脚尖蹬地）。
    foot_world_deg: f32,
    /// 同侧大臂相对竖直向下的摆角（度，正=向前摆，负=向后摆）。
    arm_swing_deg: f32,
    /// 同侧手肘相对大臂的前屈角（度，负=向前自然屈肘）。
    elbow_deg: f32,
}

/// 8 等分步态周期标准生物力学曲线（右腿相位 `0..8`，左腿自动相位偏移 `+4`，天然对称零误差）。
fn gait_curve_8(style: GaitStyle) -> [GaitSample; 8] {
    match style {
        // David A. Winter 临床人类自然步态（0% Heel Strike -> 12.5% Flat -> 25% Mid-Stance -> 37.5% Heel-Off -> 50% Toe-Off -> 62.5% Init Swing -> 75% Mid Swing -> 87.5% Term Swing）
        GaitStyle::WinterHumanWalk => [
            // 0% Contact (右脚跟着地，脚尖微翘 -11°)
            GaitSample { hip_dy: 2.0, torso_lean_deg: 4.0, thigh_deg: 67.0, knee_deg: 5.0, foot_world_deg: -11.0, arm_swing_deg: -16.0, elbow_deg: -18.0 },
            // 12.5% Loading Response / Down (右脚全掌平贴 0°，屈膝吸震，重心最低)
            GaitSample { hip_dy: 5.5, torso_lean_deg: 5.5, thigh_deg: 76.0, knee_deg: 18.0, foot_world_deg: 0.0, arm_swing_deg: -12.0, elbow_deg: -16.0 },
            // 25% Mid-Stance / Passing (右脚稳踏平贴 0°，重心抬升)
            GaitSample { hip_dy: -3.5, torso_lean_deg: 4.5, thigh_deg: 90.0, knee_deg: 6.0, foot_world_deg: 0.0, arm_swing_deg: 0.0, elbow_deg: -14.0 },
            // 37.5% Terminal Stance / Up (右脚跟离地、脚尖滚转蹬地 +20°，重心最高)
            GaitSample { hip_dy: -5.5, torso_lean_deg: 3.5, thigh_deg: 105.0, knee_deg: 7.0, foot_world_deg: 20.0, arm_swing_deg: 14.0, elbow_deg: -22.0 },
            // 50% Pre-Swing / Toe-Off (右脚尖完全蹬离 +34°，膝盖开始折叠)
            GaitSample { hip_dy: 2.0, torso_lean_deg: 4.0, thigh_deg: 108.0, knee_deg: 36.0, foot_world_deg: 34.0, arm_swing_deg: 18.0, elbow_deg: -26.0 },
            // 62.5% Initial Swing (右腿折叠离地前摆，脚尖自然垂拖)
            GaitSample { hip_dy: 5.5, torso_lean_deg: 5.5, thigh_deg: 92.0, knee_deg: 62.0, foot_world_deg: 26.0, arm_swing_deg: 12.0, elbow_deg: -22.0 },
            // 75% Mid-Swing (右膝高抬向前越过支撑腿，脚踝回勾防蹭地)
            GaitSample { hip_dy: -3.5, torso_lean_deg: 4.5, thigh_deg: 70.0, knee_deg: 48.0, foot_world_deg: 6.0, arm_swing_deg: 0.0, elbow_deg: -16.0 },
            // 87.5% Terminal Swing (右小腿前伸准备脚跟着地)
            GaitSample { hip_dy: -5.5, torso_lean_deg: 3.5, thigh_deg: 64.0, knee_deg: 12.0, foot_world_deg: -7.0, arm_swing_deg: -12.0, elbow_deg: -14.0 },
        ],
        // Richard Williams《动画师生存手册》轻快 2D 动画步行（更具弹性与可读轮廓）
        GaitStyle::WilliamsBriskWalk => [
            GaitSample { hip_dy: 2.5, torso_lean_deg: 6.0, thigh_deg: 62.0, knee_deg: 4.0, foot_world_deg: -14.0, arm_swing_deg: -24.0, elbow_deg: -20.0 },
            GaitSample { hip_dy: 7.5, torso_lean_deg: 8.0, thigh_deg: 74.0, knee_deg: 24.0, foot_world_deg: 0.0, arm_swing_deg: -18.0, elbow_deg: -18.0 },
            GaitSample { hip_dy: -4.5, torso_lean_deg: 6.0, thigh_deg: 90.0, knee_deg: 6.0, foot_world_deg: 0.0, arm_swing_deg: 0.0, elbow_deg: -16.0 },
            GaitSample { hip_dy: -7.0, torso_lean_deg: 5.0, thigh_deg: 108.0, knee_deg: 8.0, foot_world_deg: 24.0, arm_swing_deg: 20.0, elbow_deg: -28.0 },
            GaitSample { hip_dy: 2.5, torso_lean_deg: 6.0, thigh_deg: 114.0, knee_deg: 42.0, foot_world_deg: 38.0, arm_swing_deg: 24.0, elbow_deg: -32.0 },
            GaitSample { hip_dy: 7.5, torso_lean_deg: 8.0, thigh_deg: 92.0, knee_deg: 68.0, foot_world_deg: 28.0, arm_swing_deg: 16.0, elbow_deg: -26.0 },
            GaitSample { hip_dy: -4.5, torso_lean_deg: 6.0, thigh_deg: 66.0, knee_deg: 52.0, foot_world_deg: 8.0, arm_swing_deg: 0.0, elbow_deg: -18.0 },
            GaitSample { hip_dy: -7.0, torso_lean_deg: 5.0, thigh_deg: 60.0, knee_deg: 14.0, foot_world_deg: -9.0, arm_swing_deg: -18.0, elbow_deg: -16.0 },
        ],
        // 经典卡通踮脚潜行（深蹲、高抬膝、慢放脚尖）
        GaitStyle::CartoonSneak => [
            GaitSample { hip_dy: 10.0, torso_lean_deg: 18.0, thigh_deg: 54.0, knee_deg: 38.0, foot_world_deg: 16.0, arm_swing_deg: -22.0, elbow_deg: -58.0 },
            GaitSample { hip_dy: 14.0, torso_lean_deg: 20.0, thigh_deg: 64.0, knee_deg: 48.0, foot_world_deg: 6.0, arm_swing_deg: -16.0, elbow_deg: -62.0 },
            GaitSample { hip_dy: 6.0, torso_lean_deg: 16.0, thigh_deg: 80.0, knee_deg: 34.0, foot_world_deg: 0.0, arm_swing_deg: 0.0, elbow_deg: -54.0 },
            GaitSample { hip_dy: 2.0, torso_lean_deg: 14.0, thigh_deg: 98.0, knee_deg: 26.0, foot_world_deg: 24.0, arm_swing_deg: 18.0, elbow_deg: -66.0 },
            GaitSample { hip_dy: 10.0, torso_lean_deg: 18.0, thigh_deg: 106.0, knee_deg: 54.0, foot_world_deg: 42.0, arm_swing_deg: 22.0, elbow_deg: -70.0 },
            GaitSample { hip_dy: 14.0, torso_lean_deg: 20.0, thigh_deg: 76.0, knee_deg: 92.0, foot_world_deg: 38.0, arm_swing_deg: 14.0, elbow_deg: -64.0 },
            GaitSample { hip_dy: 6.0, torso_lean_deg: 16.0, thigh_deg: 46.0, knee_deg: 86.0, foot_world_deg: 22.0, arm_swing_deg: 0.0, elbow_deg: -56.0 },
            GaitSample { hip_dy: 2.0, torso_lean_deg: 14.0, thigh_deg: 48.0, knee_deg: 50.0, foot_world_deg: 18.0, arm_swing_deg: -16.0, elbow_deg: -54.0 },
        ],
        // 经典卡通冲刺跑（带腾空相与大摆臂）
        GaitStyle::CartoonRun => [
            GaitSample { hip_dy: 4.0, torso_lean_deg: 16.0, thigh_deg: 52.0, knee_deg: 16.0, foot_world_deg: -8.0, arm_swing_deg: -44.0, elbow_deg: -72.0 },
            GaitSample { hip_dy: 10.0, torso_lean_deg: 18.0, thigh_deg: 76.0, knee_deg: 34.0, foot_world_deg: 0.0, arm_swing_deg: -24.0, elbow_deg: -78.0 },
            GaitSample { hip_dy: -6.0, torso_lean_deg: 14.0, thigh_deg: 118.0, knee_deg: 14.0, foot_world_deg: 34.0, arm_swing_deg: 24.0, elbow_deg: -84.0 },
            GaitSample { hip_dy: -12.0, torso_lean_deg: 12.0, thigh_deg: 132.0, knee_deg: 42.0, foot_world_deg: 48.0, arm_swing_deg: 46.0, elbow_deg: -88.0 },
            GaitSample { hip_dy: 4.0, torso_lean_deg: 16.0, thigh_deg: 116.0, knee_deg: 88.0, foot_world_deg: 42.0, arm_swing_deg: 44.0, elbow_deg: -82.0 },
            GaitSample { hip_dy: 10.0, torso_lean_deg: 18.0, thigh_deg: 80.0, knee_deg: 104.0, foot_world_deg: 30.0, arm_swing_deg: 24.0, elbow_deg: -78.0 },
            GaitSample { hip_dy: -6.0, torso_lean_deg: 14.0, thigh_deg: 46.0, knee_deg: 76.0, foot_world_deg: 10.0, arm_swing_deg: -22.0, elbow_deg: -74.0 },
            GaitSample { hip_dy: -12.0, torso_lean_deg: 12.0, thigh_deg: 44.0, knee_deg: 28.0, foot_world_deg: -6.0, arm_swing_deg: -42.0, elbow_deg: -72.0 },
        ],
    }
}

/// 一键生成可直接注入 `Rig2D` 的自然生物力学双足步态姿态库与循环姿态层（支持 3 骨脚掌滚转 + 可选摆臂）。
///
/// - `cycle_frames`：完整左右各迈一步的周期帧数（步行建议 `24.0`，跑步建议 `14.0`）；
/// - `bounce_scale`：重心上下起伏缩放系数（默认 `1.0`）；
/// - `include_arms`：`false` 时仅生成下肢姿态（方便与上肢独立挥手/拿道具层完全解耦！）。
#[must_use]
pub fn build_biped_gait_poses(
    style: GaitStyle,
    bones: &BipedBoneMap,
    cycle_frames: f32,
    bounce_scale: f32,
    include_arms: bool,
) -> (BTreeMap<String, PoseSnapshot>, PoseLayer) {
    let samples = gait_curve_8(style);
    let period = cycle_frames.max(4.0);
    let step = period / 8.0;
    let prefix = match style {
        GaitStyle::WinterHumanWalk => "winter_walk",
        GaitStyle::WilliamsBriskWalk => "williams_walk",
        GaitStyle::CartoonSneak => "sneak",
        GaitStyle::CartoonRun => "run",
    };

    let mut lib = BTreeMap::new();
    let mut cues = Vec::with_capacity(8);

    for i in 0..8 {
        let r = samples[i];
        let l = samples[(i + 4) % 8];
        let mut bmap = BTreeMap::new();

        bmap.insert(
            bones.hip.clone(),
            BonePose {
                offset_y: Some(r.hip_dy * bounce_scale),
                ..Default::default()
            },
        );
        if let Some(torso_id) = &bones.torso {
            bmap.insert(
                torso_id.clone(),
                BonePose {
                    angle_deg: Some(-90.0 + r.torso_lean_deg),
                    ..Default::default()
                },
            );
        }

        // 右腿（大腿→小腿→脚掌）
        bmap.insert(
            bones.r_thigh.clone(),
            BonePose {
                angle_deg: Some(r.thigh_deg),
                ..Default::default()
            },
        );
        bmap.insert(
            bones.r_shin.clone(),
            BonePose {
                angle_deg: Some(r.knee_deg),
                ..Default::default()
            },
        );
        if let Some(rf) = &bones.r_foot {
            let r_shin_world = r.thigh_deg + r.knee_deg;
            bmap.insert(
                rf.clone(),
                BonePose {
                    angle_deg: Some(r.foot_world_deg - r_shin_world),
                    ..Default::default()
                },
            );
        }

        // 左腿（相位偏移 50%，天然左右对称）
        bmap.insert(
            bones.l_thigh.clone(),
            BonePose {
                angle_deg: Some(l.thigh_deg),
                ..Default::default()
            },
        );
        bmap.insert(
            bones.l_shin.clone(),
            BonePose {
                angle_deg: Some(l.knee_deg),
                ..Default::default()
            },
        );
        if let Some(lf) = &bones.l_foot {
            let l_shin_world = l.thigh_deg + l.knee_deg;
            bmap.insert(
                lf.clone(),
                BonePose {
                    angle_deg: Some(l.foot_world_deg - l_shin_world),
                    ..Default::default()
                },
            );
        }

        // 可选双臂（与同侧腿反向摆动）
        if include_arms {
            if let Some(ru) = &bones.r_upper_arm {
                bmap.insert(
                    ru.clone(),
                    BonePose {
                        angle_deg: Some(180.0 - r.arm_swing_deg),
                        ..Default::default()
                    },
                );
            }
            if let Some(rf) = &bones.r_forearm {
                bmap.insert(
                    rf.clone(),
                    BonePose {
                        angle_deg: Some(r.elbow_deg),
                        ..Default::default()
                    },
                );
            }
            if let Some(lu) = &bones.l_upper_arm {
                bmap.insert(
                    lu.clone(),
                    BonePose {
                        angle_deg: Some(180.0 - l.arm_swing_deg),
                        ..Default::default()
                    },
                );
            }
            if let Some(lf) = &bones.l_forearm {
                bmap.insert(
                    lf.clone(),
                    BonePose {
                        angle_deg: Some(l.elbow_deg),
                        ..Default::default()
                    },
                );
            }
        }

        let pose_name = format!("{prefix}_p{i}");
        lib.insert(
            pose_name.clone(),
            PoseSnapshot {
                bones: bmap,
                slots: BTreeMap::new(),
            },
        );
        cues.push(PoseCue {
            frame: i as f32 * step,
            pose_name,
            easing: Easing::EaseInOutQuad,
        });
    }

    let layer = PoseLayer {
        name: format!("{prefix}_cycle"),
        loop_period: Some(period),
        weight: 1.0,
        additive: false,
        cues,
    };

    (lib, layer)
}

/// 标准 `.bvh` 动捕文件 2D 矢状面旋转通道解析结果（可直接喂给 `Rig2D` 各骨骼 `angle_deg` 轨道）。
#[derive(Debug, Clone, PartialEq)]
pub struct Bvh2DImportResult {
    pub frame_count: usize,
    pub frame_time_sec: f32,
    /// `bvh_joint_name -> AnimTrack<f32>`（提取矢状面主旋转轴角度，默认优先 `Zrotation` 或 `Xrotation`）。
    pub joint_angle_tracks: BTreeMap<String, AnimTrack<f32>>,
}

/// 解析标准 `.bvh`（BioVision Hierarchy，如 CMU Mocap / Mixamo 免费动捕库）并提取 2D 侧视旋转轨道。
///
/// - `bvh_text`：`.bvh` 文件全文；
/// - `sagittal_axis`：投影到 2D 侧视平面的旋转通道名（通常为 `"Zrotation"` 或 `"Xrotation"`）；
/// - `target_fps`：目标动画帧率（如 `24.0`，自动按 `Frame Time` 对齐帧号）。
pub fn import_bvh_2d_sagittal(
    bvh_text: &str,
    sagittal_axis: &str,
    target_fps: f32,
) -> Result<Bvh2DImportResult, String> {
    let mut channels: Vec<(String, String)> = Vec::new();
    let mut current_joint = String::new();
    let mut in_motion = false;
    let mut frame_time_sec = 1.0 / 30.0f32;
    let mut frame_rows: Vec<Vec<f32>> = Vec::new();

    for raw_line in bvh_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if !in_motion {
            if line.eq_ignore_ascii_case("MOTION") {
                in_motion = true;
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 && (parts[0] == "ROOT" || parts[0] == "JOINT") {
                current_joint = parts[1].to_owned();
            } else if parts.len() >= 3 && parts[0] == "CHANNELS" {
                let count: usize = parts[1].parse().unwrap_or(0);
                for ch in parts.iter().skip(2).take(count) {
                    channels.push((current_joint.clone(), (*ch).to_owned()));
                }
            }
        } else if line.starts_with("Frames:") {
            continue;
        } else if line.starts_with("Frame Time:") {
            if let Some(v) = line.strip_prefix("Frame Time:").and_then(|s| s.trim().parse::<f32>().ok()) {
                if v > 1e-5 {
                    frame_time_sec = v;
                }
            }
        } else {
            let vals: Vec<f32> = line
                .split_whitespace()
                .filter_map(|t| t.parse::<f32>().ok())
                .collect();
            if vals.len() >= channels.len() && !channels.is_empty() {
                frame_rows.push(vals);
            }
        }
    }

    if channels.is_empty() || frame_rows.is_empty() {
        return Err("BVH missing valid CHANNELS or MOTION frame rows".into());
    }

    let fps = target_fps.max(1.0);
    let mut joint_kfs: BTreeMap<String, Vec<Keyframe<f32>>> = BTreeMap::new();

    for (ch_idx, (joint, ch_name)) in channels.iter().enumerate() {
        if !ch_name.eq_ignore_ascii_case(sagittal_axis) {
            continue;
        }
        let mut kfs = Vec::with_capacity(frame_rows.len());
        for (fi, row) in frame_rows.iter().enumerate() {
            let target_frame = fi as f32 * frame_time_sec * fps;
            kfs.push(Keyframe {
                frame: target_frame,
                value: row[ch_idx],
                easing: Easing::Linear,
            });
        }
        joint_kfs.insert(joint.clone(), kfs);
    }

    let joint_angle_tracks = joint_kfs
        .into_iter()
        .map(|(j, kfs)| {
            let def = kfs.first().map(|k| k.value).unwrap_or(0.0);
            (j, AnimTrack::from_keyframes(def, kfs))
        })
        .collect();

    Ok(Bvh2DImportResult {
        frame_count: frame_rows.len(),
        frame_time_sec,
        joint_angle_tracks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winter_human_walk_generates_heel_flat_toe_roll_and_decoupled_layer() {
        let map = BipedBoneMap {
            hip: "hip".into(),
            torso: Some("torso".into()),
            r_thigh: "r_thigh".into(),
            r_shin: "r_shin".into(),
            r_foot: Some("r_foot".into()),
            l_thigh: "l_thigh".into(),
            l_shin: "l_shin".into(),
            l_foot: Some("l_foot".into()),
            r_upper_arm: None,
            r_forearm: None,
            l_upper_arm: None,
            l_forearm: None,
        };
        let (lib, layer) = build_biped_gait_poses(GaitStyle::WinterHumanWalk, &map, 24.0, 1.0, false);
        assert_eq!(lib.len(), 8);
        assert_eq!(layer.loop_period, Some(24.0));
        // Phase 0 (Contact): heel strike -> foot world angle < 0 (toe slightly up)
        // Phase 1 (Flat-Foot): foot world angle == 0 (flat on ground)
        // Phase 4 (Toe-Off): foot world angle > 25 (pushing off toe)
        let p0 = &lib["winter_walk_p0"];
        let p1 = &lib["winter_walk_p1"];
        let p4 = &lib["winter_walk_p4"];
        let foot_world = |p: &PoseSnapshot| {
            p.bones["r_thigh"].angle_deg.unwrap()
                + p.bones["r_shin"].angle_deg.unwrap()
                + p.bones["r_foot"].angle_deg.unwrap()
        };
        assert!(foot_world(p0) < -5.0, "heel strike should tilt toe up: {}", foot_world(p0));
        assert!(foot_world(p1).abs() < 0.1, "flat foot should be level: {}", foot_world(p1));
        assert!(foot_world(p4) > 25.0, "toe-off should roll onto toe: {}", foot_world(p4));
    }

    #[test]
    fn bvh_2d_sagittal_importer_extracts_joint_angle_tracks() {
        let sample_bvh = r#"
HIERARCHY
ROOT Hips
{
    OFFSET 0.0 0.0 0.0
    CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation
    JOINT RightUpLeg
    {
        OFFSET 0.0 -5.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
        End Site
        {
            OFFSET 0.0 -20.0 0.0
        }
    }
}
MOTION
Frames: 3
Frame Time: 0.0416667
0 0 0 0 0 0 15.0 0 0
0 0 0 0 0 0 30.0 0 0
0 0 0 0 0 0 -10.0 0 0
"#;
        let res = import_bvh_2d_sagittal(sample_bvh, "Zrotation", 24.0).expect("parse bvh");
        assert_eq!(res.frame_count, 3);
        let leg = res.joint_angle_tracks.get("RightUpLeg").expect("RightUpLeg track");
        assert!((leg.sample(0.0) - 15.0).abs() < 0.2);
        assert!((leg.sample(1.0) - 30.0).abs() < 0.2);
        assert!((leg.sample(2.0) - (-10.0)).abs() < 0.2);
    }
}


/// 风格化双足角色配色方案（供 `build_stylized_biped_rig` 一键构建 2D 生物力学步态角色）。
#[derive(Debug, Clone, Copy)]
pub struct BipedPalette {
    pub skin: [u8; 4],
    pub coat: [u8; 4],
    pub pants: [u8; 4],
    pub shoe: [u8; 4],
    pub scarf: [u8; 4],
    pub hair: [u8; 4],
}

impl Default for BipedPalette {
    fn default() -> Self {
        Self {
            skin: [248, 214, 182, 255],
            coat: [54, 118, 206, 255],
            pants: [42, 48, 66, 255],
            shoe: [216, 72, 62, 255],
            scarf: [244, 184, 52, 255],
            hair: [44, 34, 30, 255],
        }
    }
}

/// 一键构建接入生物力学步态库（`build_biped_gait_poses`）与弹簧围巾的完整 2D 双足角色骨骼。
///
/// - `origin_x`: 角色髋部世界 X 坐标（像素）
/// - `ground_y`: 地面脚底基线 Y 坐标（像素）
/// - `scale`: 角色整体缩放（`1.0` 约 240px 高）
/// - `style`: 步态风格（`WinterHumanWalk` / `WilliamsBriskWalk` / `CartoonSneak` / `CartoonRun`）
/// - `cycle_frames`: 一个完整步态周期的帧数（奔跑推荐 14~16，步行推荐 22~26）
pub fn build_stylized_biped_rig(
    origin_x: f32,
    ground_y: f32,
    scale: f32,
    style: GaitStyle,
    cycle_frames: f32,
    palette: BipedPalette,
) -> crate::rig::Rig2D {
    use crate::rig::{BoneAttachmentShape, BoneDef, Rig2D, SpringBoneConfig};

    let s = scale.max(0.3);
    let thigh_l = 48.0 * s;
    let shin_l = 46.0 * s;
    let foot_l = 24.0 * s;
    let torso_l = 66.0 * s;
    let head_r = 28.0 * s;
    let arm_u = 36.0 * s;
    let arm_f = 32.0 * s;
    let hip_y = ground_y - (thigh_l + shin_l + 10.0 * s);

    let bones_map = BipedBoneMap {
        hip: "hip".into(),
        torso: Some("torso".into()),
        r_thigh: "r_thigh".into(),
        r_shin: "r_shin".into(),
        r_foot: Some("r_foot".into()),
        l_thigh: "l_thigh".into(),
        l_shin: "l_shin".into(),
        l_foot: Some("l_foot".into()),
        r_upper_arm: Some("r_arm".into()),
        r_forearm: Some("r_forearm".into()),
        l_upper_arm: Some("l_arm".into()),
        l_forearm: Some("l_forearm".into()),
    };

    let (pose_library, pose_layer) = build_biped_gait_poses(style, &bones_map, cycle_frames, 1.0 * s, true);

    let mut rig = Rig2D::new()
        .with_bone(BoneDef::new("hip", None, origin_x, hip_y, 12.0 * s, AnimTrack::constant(0.0)))
        .with_bone(BoneDef::new("torso", Some("hip"), 0.0, 0.0, torso_l, AnimTrack::constant(-90.0)))
        .with_bone(BoneDef::new("head", Some("torso"), torso_l, 0.0, 26.0 * s, AnimTrack::constant(0.0)))
        .with_bone(
            BoneDef::new("scarf", Some("torso"), torso_l * 0.88, -6.0 * s, 54.0 * s, AnimTrack::constant(-160.0))
                .with_spring(SpringBoneConfig::soft_sway(-18.0, 2.4, 77)),
        )
        // 右腿（前景）
        .with_bone(BoneDef::new("r_thigh", Some("hip"), 0.0, 0.0, thigh_l, AnimTrack::constant(90.0)))
        .with_bone(BoneDef::new("r_shin", Some("r_thigh"), thigh_l, 0.0, shin_l, AnimTrack::constant(0.0)))
        .with_bone(BoneDef::new("r_foot", Some("r_shin"), shin_l, 0.0, foot_l, AnimTrack::constant(-90.0)))
        // 左腿（背景）
        .with_bone(BoneDef::new("l_thigh", Some("hip"), 0.0, 0.0, thigh_l, AnimTrack::constant(90.0)))
        .with_bone(BoneDef::new("l_shin", Some("l_thigh"), thigh_l, 0.0, shin_l, AnimTrack::constant(0.0)))
        .with_bone(BoneDef::new("l_foot", Some("l_shin"), shin_l, 0.0, foot_l, AnimTrack::constant(-90.0)))
        // 右臂（前景）与左臂（背景）
        .with_bone(BoneDef::new("r_arm", Some("torso"), torso_l * 0.82, 0.0, arm_u, AnimTrack::constant(180.0)))
        .with_bone(BoneDef::new("r_forearm", Some("r_arm"), arm_u, 0.0, arm_f, AnimTrack::constant(0.0)))
        .with_bone(BoneDef::new("l_arm", Some("torso"), torso_l * 0.82, 0.0, arm_u, AnimTrack::constant(180.0)))
        .with_bone(BoneDef::new("l_forearm", Some("l_arm"), arm_u, 0.0, arm_f, AnimTrack::constant(0.0)))
        // 背景肢体（左臂、左腿）
        .with_attachment("l_arm", 1, BoneAttachmentShape::Capsule { radius_start: 10.0 * s, radius_end: 8.5 * s, color: palette.coat })
        .with_attachment("l_forearm", 1, BoneAttachmentShape::Capsule { radius_start: 8.5 * s, radius_end: 7.5 * s, color: palette.skin })
        .with_attachment("l_thigh", 2, BoneAttachmentShape::Capsule { radius_start: 13.0 * s, radius_end: 10.0 * s, color: palette.pants })
        .with_attachment("l_shin", 2, BoneAttachmentShape::Capsule { radius_start: 10.0 * s, radius_end: 8.5 * s, color: palette.pants })
        .with_attachment("l_foot", 3, BoneAttachmentShape::Capsule { radius_start: 9.0 * s, radius_end: 7.5 * s, color: palette.shoe })
        // 围巾与躯干
        .with_attachment("scarf", 4, BoneAttachmentShape::Capsule { radius_start: 10.0 * s, radius_end: 6.0 * s, color: palette.scarf })
        .with_attachment("torso", 5, BoneAttachmentShape::Capsule { radius_start: 22.0 * s, radius_end: 19.0 * s, color: palette.coat })
        // 头部 + 发型 + 眼睛
        .with_attachment("head", 7, BoneAttachmentShape::Circle { offset_x: 18.0 * s, offset_y: 0.0, radius: head_r, color: palette.skin })
        .with_attachment("head", 8, BoneAttachmentShape::Circle { offset_x: 32.0 * s, offset_y: -8.0 * s, radius: head_r * 0.72, color: palette.hair })
        .with_attachment("head", 9, BoneAttachmentShape::Circle { offset_x: 20.0 * s, offset_y: 12.0 * s, radius: 4.2 * s, color: [24, 24, 30, 255] })
        // 前景肢体（右腿、右臂）
        .with_attachment("r_thigh", 6, BoneAttachmentShape::Capsule { radius_start: 13.5 * s, radius_end: 10.5 * s, color: palette.pants })
        .with_attachment("r_shin", 6, BoneAttachmentShape::Capsule { radius_start: 10.5 * s, radius_end: 8.5 * s, color: palette.pants })
        .with_attachment("r_foot", 7, BoneAttachmentShape::Capsule { radius_start: 9.5 * s, radius_end: 8.0 * s, color: palette.shoe })
        .with_attachment("r_arm", 10, BoneAttachmentShape::Capsule { radius_start: 10.5 * s, radius_end: 8.5 * s, color: palette.coat })
        .with_attachment("r_forearm", 10, BoneAttachmentShape::Capsule { radius_start: 8.5 * s, radius_end: 7.5 * s, color: palette.skin });

    rig.pose_library = pose_library;
    rig.pose_layers = vec![pose_layer];
    rig
}
