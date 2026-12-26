//! 2D 层级骨骼绑定（FK）与解析双骨逆运动学（2-Bone Analytical IK）。
//!
//! 支撑卡通角色骨骼动画、水墨皮影/剪纸动画与参数化骨架驱动运笔。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::keyframe::{Affine2D, AnimTrack};

/// 骨骼弹簧链次级物理配置（Follow-Through / Overlap，适合广袖、披风、头发、猫尾与飘带）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpringBoneConfig {
    /// 弹簧刚度（推荐 18.0..85.0，默认 42.0）。
    #[serde(default = "default_spring_stiffness")]
    pub stiffness: f32,
    /// 阻尼系数（推荐 3.0..12.0，默认 6.5）。
    #[serde(default = "default_spring_damping")]
    pub damping: f32,
    /// 重力下垂扭矩系数（度，默认 8.0）。
    #[serde(default = "default_spring_gravity")]
    pub gravity_y: f32,
    /// 水平微风摆动幅度（度，默认 6.0）。
    #[serde(default = "default_spring_wind_x")]
    pub wind_x: f32,
    /// 微风频率（Hz，默认 1.4）。
    #[serde(default = "default_spring_wind_hz")]
    pub wind_hz: f32,
    /// 最大偏转角限幅（度，默认 65.0）。
    #[serde(default = "default_spring_max_angle")]
    pub max_angle_deg: f32,
    /// 确定性相位种子。
    #[serde(default)]
    pub seed: u64,
}

fn default_spring_stiffness() -> f32 { 42.0 }
fn default_spring_damping() -> f32 { 6.5 }
fn default_spring_gravity() -> f32 { 8.0 }
fn default_spring_wind_x() -> f32 { 6.0 }
fn default_spring_wind_hz() -> f32 { 1.4 }
fn default_spring_max_angle() -> f32 { 65.0 }

impl Default for SpringBoneConfig {
    fn default() -> Self {
        Self {
            stiffness: default_spring_stiffness(),
            damping: default_spring_damping(),
            gravity_y: default_spring_gravity(),
            wind_x: default_spring_wind_x(),
            wind_hz: default_spring_wind_hz(),
            max_angle_deg: default_spring_max_angle(),
            seed: 2026,
        }
    }
}

/// 单根骨骼定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoneDef {
    pub id: String,
    /// 父骨骼 ID；`None` 表示根骨骼。
    #[serde(default)]
    pub parent: Option<String>,
    /// 相对父骨骼起点（或世界原点）的局部 X 偏移。
    pub local_x: f32,
    /// 相对父骨骼起点（或世界原点）的局部 Y 偏移。
    pub local_y: f32,
    /// 骨骼长度（像素）。
    pub length: f32,
    /// 骨骼局部旋转角关键帧轨道（度）。
    pub angle_deg: AnimTrack<f32>,
    /// 可选弹簧链次级物理（启用后自动随父骨骼运动与微风产生滞后与回弹）。
    #[serde(default)]
    pub spring: Option<SpringBoneConfig>,
}

/// 2-Bone IK 约束（例如大腿→小腿→脚踝，或上臂→前臂→手腕）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TwoBoneIkConstraint {
    /// 上段骨骼 ID（如 `upper_leg`）。
    pub upper_bone_id: String,
    /// 下段骨骼 ID（如 `lower_leg`，其 `parent` 应为 `upper_bone_id`）。
    pub lower_bone_id: String,
    /// 目标点世界 X 轨道。
    pub target_x: AnimTrack<f32>,
    /// 目标点世界 Y 轨道。
    pub target_y: AnimTrack<f32>,
    /// 关节弯曲方向：`1.0` 或 `-1.0`。
    #[serde(default = "default_bend_dir")]
    pub bend_dir: f32,
}

fn default_bend_dir() -> f32 {
    1.0
}

/// 挂载在骨骼上的可视化部件（卡通胶囊、圆形头部、多边形服装/武器等）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum BoneAttachmentShape {
    /// 沿骨骼起点到终点的圆头胶囊（非常适合肢体与水墨简笔骨架）。
    Capsule {
        radius_start: f32,
        radius_end: f32,
        color: [u8; 4],
    },
    /// 相对骨骼起点的圆形/椭圆（如头部、关节、眼睛）。
    Circle {
        offset_x: f32,
        offset_y: f32,
        radius: f32,
        color: [u8; 4],
    },
    /// 骨骼局部坐标系下的多边形（如衣袖、斗笠、飘带、道具）。
    Polygon {
        points: Vec<[f32; 2]>,
        fill: [u8; 4],
        #[serde(default)]
        stroke: Option<[u8; 4]>,
        #[serde(default)]
        stroke_width: f32,
    },
    /// 挂载到骨骼上的位图切图部件（支持 PNG 文件路径或 Base64，带锚点、缩放与旋转偏移）。
    Sprite {
        #[serde(default)]
        file_path: Option<String>,
        #[serde(default)]
        rgba_b64: Option<String>,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
        #[serde(default)]
        offset_x: f32,
        #[serde(default)]
        offset_y: f32,
        #[serde(default = "default_one_f32")]
        scale_x: f32,
        #[serde(default = "default_one_f32")]
        scale_y: f32,
        /// 归一化锚点 X（0..1，默认 0.5）
        #[serde(default = "default_half_f32")]
        anchor_x: f32,
        /// 归一化锚点 Y（0..1，默认 0.5）
        #[serde(default = "default_half_f32")]
        anchor_y: f32,
        #[serde(default)]
        rot_offset_deg: f32,
    },
    /// 跨多根连续骨骼的 2D 线性混合蒙皮柔性飘带/衣袖/猫尾（自动平滑过渡关节，无硬折缝）。
    SkinnedRibbon {
        /// 按父→子顺序排列的骨骼 ID 链（至少 1 根）。
        bone_ids: Vec<String>,
        /// 起点半宽/全宽（像素）。
        width_start: f32,
        /// 末端宽度（像素）。
        width_end: f32,
        color: [u8; 4],
        #[serde(default)]
        stroke: Option<[u8; 4]>,
        #[serde(default)]
        stroke_width: f32,
    },
}

fn default_one_f32() -> f32 {
    1.0
}
fn default_half_f32() -> f32 {
    0.5
}

/// 骨骼挂载件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoneAttachment {
    pub bone_id: String,
    pub z_order: i32,
    pub visual: BoneAttachmentShape,
}

/// 完整 2D 角色骨架定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rig2D {
    pub bones: Vec<BoneDef>,
    #[serde(default)]
    pub ik_constraints: Vec<TwoBoneIkConstraint>,
    #[serde(default)]
    pub attachments: Vec<BoneAttachment>,
}

/// 解算后的单根骨骼世界位姿。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolvedBone {
    pub start_x: f32,
    pub start_y: f32,
    pub end_x: f32,
    pub end_y: f32,
    pub world_angle_deg: f32,
    pub world_affine: Affine2D,
}

impl Rig2D {
    /// 在指定帧 `frame` 执行 FK + 2-Bone IK + 弹簧链次级物理解算（默认 24fps）。
    #[must_use]
    pub fn evaluate(&self, frame: f32) -> BTreeMap<String, SolvedBone> {
        self.evaluate_at_fps(frame, 24)
    }

    /// 在指定帧 `frame` 与帧率 `fps` 下执行 FK + 2-Bone IK + 确定性弹簧链次级物理解算。
    ///
    /// 采用固定 24 帧历史窗口前向积分，保证只读多线程渲染完全确定且无状态竞争。
    #[must_use]
    pub fn evaluate_at_fps(&self, frame: f32, fps: u32) -> BTreeMap<String, SolvedBone> {
        let has_springs = self.bones.iter().any(|b| b.spring.is_some());
        if !has_springs {
            return self.evaluate_fk_ik(frame, None);
        }

        let dt = 1.0 / fps.max(1) as f32;
        let window: i32 = 24;
        let start_f = (frame - window as f32).max(0.0);
        let steps = ((frame - start_f).ceil() as i32).clamp(1, window + 1);
        let mut spring_offsets: BTreeMap<String, f32> = BTreeMap::new();
        let mut spring_vels: BTreeMap<String, f32> = BTreeMap::new();
        let mut prev_parent_angles: BTreeMap<String, f32> = BTreeMap::new();

        for step in 0..=steps {
            let f = (start_f + step as f32).min(frame);
            let t_sec = f / fps.max(1) as f32;
            let solved_now = self.evaluate_fk_ik(f, Some(&spring_offsets));

            for b in &self.bones {
                let Some(cfg) = b.spring else { continue };
                let parent_ang = b
                    .parent
                    .as_ref()
                    .and_then(|pid| solved_now.get(pid))
                    .map(|p| p.world_angle_deg)
                    .unwrap_or(0.0);
                let prev_ang = prev_parent_angles.insert(b.id.clone(), parent_ang).unwrap_or(parent_ang);
                let parent_delta = if step == 0 { 0.0 } else { parent_ang - prev_ang };

                let phase = (cfg.seed as f32 * 0.61) % std::f32::consts::TAU;
                let wind = cfg.wind_x * (t_sec * cfg.wind_hz * std::f32::consts::TAU + phase).sin();
                // 向下重力（90° 为正下方）引导骨骼自然下垂
                let rest_world = parent_ang + b.angle_deg.sample(f);
                let grav_pull = (90.0 - rest_world).to_radians().sin() * cfg.gravity_y;
                let target_off = wind + grav_pull;

                let mut off = *spring_offsets.get(&b.id).unwrap_or(&0.0);
                let mut vel = *spring_vels.get(&b.id).unwrap_or(&0.0);
                // 父骨骼突然转动时产生惯性反向滞后（Follow-Through）
                vel -= parent_delta * 18.0;
                // 半隐式欧拉 2 次子步保证高刚度稳定
                let sub_dt = dt * 0.5;
                let k = cfg.stiffness.clamp(4.0, 240.0);
                let c = cfg.damping.clamp(0.5, 40.0);
                for _ in 0..2 {
                    let acc = -k * (off - target_off) - c * vel;
                    vel += acc * sub_dt;
                    off += vel * sub_dt;
                }
                let lim = cfg.max_angle_deg.clamp(5.0, 140.0);
                off = off.clamp(-lim, lim);
                spring_offsets.insert(b.id.clone(), off);
                spring_vels.insert(b.id.clone(), vel);
            }
        }

        self.evaluate_fk_ik(frame, Some(&spring_offsets))
    }

    fn evaluate_fk_ik(
        &self,
        frame: f32,
        spring_offsets: Option<&BTreeMap<String, f32>>,
    ) -> BTreeMap<String, SolvedBone> {
        let mut local_angles: BTreeMap<String, f32> = self
            .bones
            .iter()
            .map(|b| {
                let base = b.angle_deg.sample(frame);
                let extra = spring_offsets
                    .and_then(|m| m.get(&b.id).copied())
                    .unwrap_or(0.0);
                (b.id.clone(), base + extra)
            })
            .collect();

        // 第一遍：FK 计算初始世界位姿
        let mut solved = self.solve_fk(&local_angles);

        // 第二遍：应用 2-Bone Analytical IK 约束并重算 FK
        if !self.ik_constraints.is_empty() {
            for ik in &self.ik_constraints {
                let Some(upper_def) = self.bones.iter().find(|b| b.id == ik.upper_bone_id) else {
                    continue;
                };
                let Some(lower_def) = self.bones.iter().find(|b| b.id == ik.lower_bone_id) else {
                    continue;
                };
                let Some(upper_pose) = solved.get(&ik.upper_bone_id).copied() else {
                    continue;
                };

                let parent_world_angle = upper_def
                    .parent
                    .as_ref()
                    .and_then(|pid| solved.get(pid))
                    .map(|p| p.world_angle_deg)
                    .unwrap_or(0.0);

                let tx = ik.target_x.sample(frame);
                let ty = ik.target_y.sample(frame);
                let (upper_world_deg, lower_rel_deg) = solve_two_bone_ik(
                    upper_pose.start_x,
                    upper_pose.start_y,
                    upper_def.length.max(1e-3),
                    lower_def.length.max(1e-3),
                    tx,
                    ty,
                    ik.bend_dir,
                );
                local_angles.insert(
                    ik.upper_bone_id.clone(),
                    upper_world_deg - parent_world_angle,
                );
                local_angles.insert(ik.lower_bone_id.clone(), lower_rel_deg);
                solved = self.solve_fk(&local_angles);
            }
        }

        solved
    }

    fn solve_fk(&self, local_angles: &BTreeMap<String, f32>) -> BTreeMap<String, SolvedBone> {
        let mut solved: BTreeMap<String, SolvedBone> = BTreeMap::new();
        // 最多迭代 bones.len() 轮以支持任意声明顺序的父子层级
        for _ in 0..self.bones.len().max(1) {
            let mut progress = false;
            for b in &self.bones {
                if solved.contains_key(&b.id) {
                    continue;
                }
                let (parent_affine, parent_angle) = match &b.parent {
                    None => (Affine2D::identity(), 0.0f32),
                    Some(pid) => match solved.get(pid) {
                        Some(p) => (p.world_affine, p.world_angle_deg),
                        None => continue,
                    },
                };
                let local_ang = local_angles.get(&b.id).copied().unwrap_or(0.0);
                let local_tf = Affine2D::translation(b.local_x, b.local_y)
                    .then_after(Affine2D::rotation_deg(local_ang));
                let world_affine = parent_affine.then_after(local_tf);
                let (sx, sy) = world_affine.transform_point(0.0, 0.0);
                let (ex, ey) = world_affine.transform_point(b.length, 0.0);
                solved.insert(
                    b.id.clone(),
                    SolvedBone {
                        start_x: sx,
                        start_y: sy,
                        end_x: ex,
                        end_y: ey,
                        world_angle_deg: parent_angle + local_ang,
                        world_affine,
                    },
                );
                progress = true;
            }
            if !progress {
                break;
            }
        }
        solved
    }
}

/// 余弦定理 2-Bone 解析 IK 解算器。
/// 返回 `(upper_world_angle_deg, lower_local_angle_deg)`。
#[must_use]
pub fn solve_two_bone_ik(
    root_x: f32,
    root_y: f32,
    l1: f32,
    l2: f32,
    target_x: f32,
    target_y: f32,
    bend_dir: f32,
) -> (f32, f32) {
    let dx = target_x - root_x;
    let dy = target_y - root_y;
    let base_angle = libm::atan2f(dy, dx);
    let min_reach = (l1 - l2).abs() + 1e-4;
    let max_reach = (l1 + l2) - 1e-4;
    let dist = (dx * dx + dy * dy).sqrt().clamp(min_reach, max_reach);

    let cos_a = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist)).clamp(-1.0, 1.0);
    let cos_b = ((l1 * l1 + l2 * l2 - dist * dist) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
    let sign = if bend_dir >= 0.0 { 1.0 } else { -1.0 };

    let upper_rad = base_angle - sign * libm::acosf(cos_a);
    let lower_local_rad = sign * (std::f32::consts::PI - libm::acosf(cos_b));
    (upper_rad.to_degrees(), lower_local_rad.to_degrees())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_bone_ik_hits_reachable_target_precisely() {
        let rig = Rig2D {
            bones: vec![
                BoneDef {
                    id: "upper".into(),
                    parent: None,
                    local_x: 100.0,
                    local_y: 100.0,
                    length: 60.0,
                    angle_deg: AnimTrack::constant(0.0),
                    spring: None,
                },
                BoneDef {
                    id: "lower".into(),
                    parent: Some("upper".into()),
                    local_x: 60.0,
                    local_y: 0.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(0.0),
                    spring: None,
                },
            ],
            ik_constraints: vec![TwoBoneIkConstraint {
                upper_bone_id: "upper".into(),
                lower_bone_id: "lower".into(),
                target_x: AnimTrack::constant(175.0),
                target_y: AnimTrack::constant(140.0),
                bend_dir: 1.0,
            }],
            attachments: Vec::new(),
        };

        let pose = rig.evaluate(0.0);
        let tip = pose.get("lower").expect("lower bone solved");
        assert!((tip.end_x - 175.0).abs() < 0.2, "end_x={}", tip.end_x);
        assert!((tip.end_y - 140.0).abs() < 0.2, "end_y={}", tip.end_y);
    }

    #[test]
    fn spring_bone_chain_follows_parent_with_lag_and_sway() {
        use crate::keyframe::{Easing, Keyframe};
        let rig = Rig2D {
            bones: vec![
                BoneDef {
                    id: "arm".to_owned(),
                    parent: None,
                    local_x: 100.0,
                    local_y: 100.0,
                    length: 60.0,
                    angle_deg: AnimTrack {
                        default_value: 0.0,
                        keyframes: vec![
                            Keyframe { frame: 0.0, value: 0.0, easing: Easing::EaseInOutCubic },
                            Keyframe { frame: 10.0, value: 45.0, easing: Easing::EaseInOutCubic },
                        ],
                    },
                    spring: None,
                },
                BoneDef {
                    id: "sleeve".to_owned(),
                    parent: Some("arm".to_owned()),
                    local_x: 60.0,
                    local_y: 0.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(0.0),
                    spring: Some(SpringBoneConfig {
                        stiffness: 35.0,
                        damping: 5.0,
                        gravity_y: 10.0,
                        wind_x: 8.0,
                        wind_hz: 1.5,
                        max_angle_deg: 60.0,
                        seed: 7,
                    }),
                },
            ],
            ik_constraints: vec![],
            attachments: vec![],
        };
        let p0 = rig.evaluate_at_fps(0.0, 24);
        let p10 = rig.evaluate_at_fps(10.0, 24);
        let s0 = p0.get("sleeve").unwrap();
        let s10 = p10.get("sleeve").unwrap();
        assert!((s10.world_angle_deg - s0.world_angle_deg).abs() > 5.0);
        // Should not equal rigid parent angle exactly due to spring lag + wind/gravity
        let a10 = p10.get("arm").unwrap();
        assert!((s10.world_angle_deg - a10.world_angle_deg).abs() > 0.5);
    }
}
