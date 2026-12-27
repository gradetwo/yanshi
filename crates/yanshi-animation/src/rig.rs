//! 2D 层级骨骼绑定（FK）、解析双骨逆运动学（2-Bone IK）、多骨链 FABRIK IK 与位图网格蒙皮附件。
//!
//! 支撑卡通角色骨骼动画、水墨皮影/剪纸动画、手绘位图网格蒙皮变形（借鉴 OpenToonz Plastic Tool 与 SkelForm）与参数化骨架驱动运笔。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::keyframe::{Affine2D, AnimTrack};
use crate::mesh_skinning::SkinnedMeshData;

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
    /// 可选绑定姿态静息角（度）；`None` 时默认使用 `angle_deg.default_value`（用于网格蒙皮参考帧）。
    #[serde(default)]
    pub rest_angle_deg: Option<f32>,
    /// 可选局部 X 动态位移轨道（适合重心起伏、蓄力后退、受击弹回）。
    #[serde(default)]
    pub offset_x: Option<AnimTrack<f32>>,
    /// 可选局部 Y 动态位移轨道。
    #[serde(default)]
    pub offset_y: Option<AnimTrack<f32>>,
    /// 可选骨骼 X 方向挤压拉伸缩放轨道（Squash & Stretch，默认 1.0）。
    #[serde(default)]
    pub scale_x: Option<AnimTrack<f32>>,
    /// 可选骨骼 Y 方向挤压拉伸缩放轨道（默认 1.0）。
    #[serde(default)]
    pub scale_y: Option<AnimTrack<f32>>,
    /// 可选弹簧链次级物理（启用后自动随父骨骼运动与微风产生滞后与回弹）。
    #[serde(default)]
    pub spring: Option<SpringBoneConfig>,
}

impl Default for BoneDef {
    fn default() -> Self {
        Self {
            id: String::new(),
            parent: None,
            local_x: 0.0,
            local_y: 0.0,
            length: 20.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: None,
            offset_x: None,
            offset_y: None,
            scale_x: None,
            scale_y: None,
            spring: None,
        }
    }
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

/// 多骨链 FABRIK IK 约束（借鉴 SkelForm，适合脊柱、猫尾、触手、多节手臂伸展）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FabrikIkConstraint {
    /// 从链根到链末端的连续父子骨骼 ID 列表（至少 2 根）。
    pub bone_ids: Vec<String>,
    /// 目标点世界 X 轨道。
    pub target_x: AnimTrack<f32>,
    /// 目标点世界 Y 轨道。
    pub target_y: AnimTrack<f32>,
    /// FABRIK 迭代次数（默认 10，范围 1..=32）。
    #[serde(default = "default_fabrik_iterations")]
    pub iterations: u32,
    /// 约束混合权重（`0.0..=1.0`，默认 1.0）。
    #[serde(default = "default_one_f32")]
    pub weight: f32,
}

fn default_fabrik_iterations() -> u32 {
    10
}

/// 单次脚掌落地钉住区间（消除 2D 骨骼动画滑步 Foot Skating）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FootPlantSpan {
    /// 落地钉脚起始帧（含）。
    pub start_frame: f32,
    /// 离地抬脚结束帧（含）。
    pub end_frame: f32,
    /// 脚掌钉在地面上的骨架空间 X 坐标。
    pub lock_x: f32,
    /// 地面 Y 坐标。
    pub ground_y: f32,
    /// 进出锁定区间的平滑混合帧数（默认 2.0 帧）。
    #[serde(default = "default_foot_blend")]
    pub blend_frames: f32,
}

fn default_foot_blend() -> f32 {
    2.0
}

/// 地面接触钉脚 2-Bone IK 约束：在每个落地区间自动将足尖锁死在指定地面坐标。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FootLockConstraint {
    pub upper_bone_id: String,
    pub lower_bone_id: String,
    #[serde(default = "default_bend_dir")]
    pub bend_dir: f32,
    #[serde(default)]
    pub plants: Vec<FootPlantSpan>,
}

/// 挂载在骨骼上的可视化部件（卡通胶囊、圆形头部、多边形服装、刚体贴图、丝带或 2D 位图三角网格蒙皮）。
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
    /// 挂载到骨骼上的刚体位图切图部件（支持 PNG 文件路径或 Base64，带锚点、缩放与旋转偏移）。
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
    /// 2D 位图三角网格蒙皮变形（借鉴 OpenToonz Plastic Tool 与 SkelForm）：
    /// 可自动对任意手绘/AI PNG 位图建立三角网格并按骨骼距离分配权重，也可载入外部显式网格与权重。
    TexturedMesh {
        #[serde(default)]
        file_path: Option<String>,
        #[serde(default)]
        rgba_b64: Option<String>,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
        /// 参与蒙皮变形的骨骼 ID 列表；为空时自动绑定整个骨架的所有骨骼。
        #[serde(default)]
        bone_ids: Vec<String>,
        /// 绑定姿态下位图左上角的世界/骨架 X 坐标。
        #[serde(default)]
        x: f32,
        /// 绑定姿态下位图左上角的世界/骨架 Y 坐标。
        #[serde(default)]
        y: f32,
        #[serde(default = "default_one_f32")]
        scale_x: f32,
        #[serde(default = "default_one_f32")]
        scale_y: f32,
        /// 自动 Plastic 网格列数（默认 16，仅在 `custom_mesh` 为空时生效）。
        #[serde(default = "default_mesh_grid")]
        grid_cols: u32,
        /// 自动 Plastic 网格行数（默认 16，仅在 `custom_mesh` 为空时生效）。
        #[serde(default = "default_mesh_grid")]
        grid_rows: u32,
        /// 骨骼距离权重衰减指数（默认 2.5；越大关节越硬朗，越小越柔和）。
        #[serde(default = "default_weight_falloff")]
        weight_falloff: f32,
        /// 每顶点最大骨骼影响数（默认 4）。
        #[serde(default = "default_max_influences")]
        max_influences: u8,
        /// 可选显式三角网格与权重（用于 SkelForm `.skf` 等专业工具导入）。
        #[serde(default)]
        custom_mesh: Option<SkinnedMeshData>,
    },
    /// 骨骼级表情/手势/部件槽位切换（按帧瞬切 PNG，如眨眼、张嘴、换手型）。
    SlotSprite {
        /// 槽位名 → 图片路径映射。
        slots: BTreeMap<String, String>,
        /// 按帧号触发的切槽事件 `(frame, slot_name)`。
        #[serde(default)]
        cues: Vec<(f32, String)>,
        #[serde(default)]
        default_slot: Option<String>,
        #[serde(default)]
        offset_x: f32,
        #[serde(default)]
        offset_y: f32,
        #[serde(default = "default_one_f32")]
        scale_x: f32,
        #[serde(default = "default_one_f32")]
        scale_y: f32,
        #[serde(default = "default_half_f32")]
        anchor_x: f32,
        #[serde(default = "default_half_f32")]
        anchor_y: f32,
        #[serde(default)]
        rot_offset_deg: f32,
    },
}

fn default_one_f32() -> f32 {
    1.0
}
fn default_half_f32() -> f32 {
    0.5
}
fn default_mesh_grid() -> u32 {
    16
}
fn default_weight_falloff() -> f32 {
    2.5
}
fn default_max_influences() -> u8 {
    4
}

/// 骨骼挂载件（支持静态 `z_order` 与动态关键帧 `z_order_track` 遮挡顺序切换）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoneAttachment {
    pub bone_id: String,
    pub z_order: i32,
    /// 可选动态绘制顺序轨道（非空时在指定帧覆盖静态 `z_order`，支持肢体前后穿插）。
    #[serde(default)]
    pub z_order_track: Option<AnimTrack<f32>>,
    pub visual: BoneAttachmentShape,
}

impl BoneAttachment {
    #[must_use]
    pub fn z_order_at(&self, frame: f32) -> i32 {
        self.z_order_track
            .as_ref()
            .map(|t| t.sample(frame).round() as i32)
            .unwrap_or(self.z_order)
    }
}

/// 完整 2D 角色骨架定义。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rig2D {
    pub bones: Vec<BoneDef>,
    #[serde(default)]
    pub ik_constraints: Vec<TwoBoneIkConstraint>,
    #[serde(default)]
    pub fabrik_constraints: Vec<FabrikIkConstraint>,
    #[serde(default)]
    pub foot_locks: Vec<FootLockConstraint>,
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
    /// 计算骨架的绑定静息姿态（Bind Pose）：用于 `TexturedMesh` 蒙皮的逆绑定矩阵基准。
    #[must_use]
    pub fn evaluate_bind_pose(&self) -> BTreeMap<String, SolvedBone> {
        let rest_angles: BTreeMap<String, f32> = self
            .bones
            .iter()
            .map(|b| (b.id.clone(), b.rest_angle_deg.unwrap_or(b.angle_deg.default_value)))
            .collect();
        self.solve_fk(&rest_angles, None)
    }

    /// 在指定帧 `frame` 执行 FK + 2-Bone IK + FABRIK IK + 弹簧链次级物理解算（默认 24fps）。
    #[must_use]
    pub fn evaluate(&self, frame: f32) -> BTreeMap<String, SolvedBone> {
        self.evaluate_at_fps(frame, 24)
    }

    /// 在指定帧 `frame` 与帧率 `fps` 下执行 FK + IK + 确定性弹簧链次级物理解算。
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
                let prev_ang = prev_parent_angles
                    .insert(b.id.clone(), parent_ang)
                    .unwrap_or(parent_ang);
                let parent_delta = if step == 0 { 0.0 } else { parent_ang - prev_ang };

                let phase = (cfg.seed as f32 * 0.61) % std::f32::consts::TAU;
                let wind = cfg.wind_x * (t_sec * cfg.wind_hz * std::f32::consts::TAU + phase).sin();
                let rest_world = parent_ang + b.angle_deg.sample(f);
                let grav_pull = (90.0 - rest_world).to_radians().sin() * cfg.gravity_y;
                let target_off = wind + grav_pull;

                let mut off = *spring_offsets.get(&b.id).unwrap_or(&0.0);
                let mut vel = *spring_vels.get(&b.id).unwrap_or(&0.0);
                vel -= parent_delta * 18.0;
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
        let mut solved = self.solve_fk(&local_angles, Some(frame));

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
                solved = self.solve_fk(&local_angles, Some(frame));
            }
        }

        // 第三遍：应用多骨链 FABRIK IK 约束并重算 FK
        if !self.fabrik_constraints.is_empty() {
            for fk in &self.fabrik_constraints {
                if fk.bone_ids.len() < 2 || fk.weight <= 1e-4 {
                    continue;
                }
                let mut joints: Vec<[f32; 2]> = Vec::with_capacity(fk.bone_ids.len() + 1);
                let mut lengths: Vec<f32> = Vec::with_capacity(fk.bone_ids.len());
                let mut valid = true;
                for bid in &fk.bone_ids {
                    let Some(pose) = solved.get(bid) else {
                        valid = false;
                        break;
                    };
                    let Some(def) = self.bones.iter().find(|b| b.id == *bid) else {
                        valid = false;
                        break;
                    };
                    joints.push([pose.start_x, pose.start_y]);
                    lengths.push(def.length.max(1e-3));
                }
                if !valid {
                    continue;
                }
                if let Some(last_pose) = fk.bone_ids.last().and_then(|id| solved.get(id)) {
                    joints.push([last_pose.end_x, last_pose.end_y]);
                } else {
                    continue;
                }

                let target = [fk.target_x.sample(frame), fk.target_y.sample(frame)];
                solve_fabrik_chain(&mut joints, &lengths, target, fk.iterations);

                let w = fk.weight.clamp(0.0, 1.0);
                let mut prev_world_deg = self
                    .bones
                    .iter()
                    .find(|b| b.id == fk.bone_ids[0])
                    .and_then(|b| b.parent.as_ref())
                    .and_then(|pid| solved.get(pid))
                    .map(|p| p.world_angle_deg)
                    .unwrap_or(0.0);

                for (i, bid) in fk.bone_ids.iter().enumerate() {
                    let dx = joints[i + 1][0] - joints[i][0];
                    let dy = joints[i + 1][1] - joints[i][1];
                    let solved_world = libm::atan2f(dy, dx).to_degrees();
                    let orig_world = solved.get(bid).map(|p| p.world_angle_deg).unwrap_or(solved_world);
                    let blended_world = orig_world + shortest_angle_delta_deg(orig_world, solved_world) * w;
                    local_angles.insert(bid.clone(), blended_world - prev_world_deg);
                    prev_world_deg = blended_world;
                }
                solved = self.solve_fk(&local_angles, Some(frame));
            }
        }

        // 第四遍：应用地面接触钉脚约束（FootLock），消除落地滑步
        if !self.foot_locks.is_empty() {
            for fl in &self.foot_locks {
                let Some(upper_def) = self.bones.iter().find(|b| b.id == fl.upper_bone_id) else {
                    continue;
                };
                let Some(lower_def) = self.bones.iter().find(|b| b.id == fl.lower_bone_id) else {
                    continue;
                };
                let Some(upper_pose) = solved.get(&fl.upper_bone_id).copied() else {
                    continue;
                };
                let mut active: Option<(FootPlantSpan, f32)> = None;
                for span in &fl.plants {
                    let b = span.blend_frames.max(0.0);
                    let w = if frame >= span.start_frame && frame <= span.end_frame {
                        1.0
                    } else if b > 1e-4 && frame >= span.start_frame - b && frame < span.start_frame {
                        (frame - (span.start_frame - b)) / b
                    } else if b > 1e-4 && frame > span.end_frame && frame <= span.end_frame + b {
                        1.0 - (frame - span.end_frame) / b
                    } else {
                        0.0
                    };
                    if w > active.map(|(_, aw)| aw).unwrap_or(0.0) {
                        active = Some((*span, w.clamp(0.0, 1.0)));
                    }
                }
                let Some((span, w)) = active else {
                    continue;
                };
                if w <= 1e-4 {
                    continue;
                }
                let parent_world_angle = upper_def
                    .parent
                    .as_ref()
                    .and_then(|pid| solved.get(pid))
                    .map(|p| p.world_angle_deg)
                    .unwrap_or(0.0);
                let (ik_upper_world, ik_lower_rel) = solve_two_bone_ik(
                    upper_pose.start_x,
                    upper_pose.start_y,
                    upper_def.length.max(1e-3),
                    lower_def.length.max(1e-3),
                    span.lock_x,
                    span.ground_y,
                    fl.bend_dir,
                );
                let orig_upper_local = local_angles.get(&fl.upper_bone_id).copied().unwrap_or(0.0);
                let orig_lower_local = local_angles.get(&fl.lower_bone_id).copied().unwrap_or(0.0);
                let target_upper_local = ik_upper_world - parent_world_angle;
                let blended_upper =
                    orig_upper_local + shortest_angle_delta_deg(orig_upper_local, target_upper_local) * w;
                let blended_lower =
                    orig_lower_local + shortest_angle_delta_deg(orig_lower_local, ik_lower_rel) * w;
                local_angles.insert(fl.upper_bone_id.clone(), blended_upper);
                local_angles.insert(fl.lower_bone_id.clone(), blended_lower);
                solved = self.solve_fk(&local_angles, Some(frame));
            }
        }

        solved
    }

    fn solve_fk(
        &self,
        local_angles: &BTreeMap<String, f32>,
        frame: Option<f32>,
    ) -> BTreeMap<String, SolvedBone> {
        let mut solved: BTreeMap<String, SolvedBone> = BTreeMap::new();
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
                let (ox, oy, sx, sy) = match frame {
                    Some(f) => (
                        b.offset_x.as_ref().map(|t| t.sample(f)).unwrap_or(0.0),
                        b.offset_y.as_ref().map(|t| t.sample(f)).unwrap_or(0.0),
                        b.scale_x.as_ref().map(|t| t.sample(f)).unwrap_or(1.0),
                        b.scale_y.as_ref().map(|t| t.sample(f)).unwrap_or(1.0),
                    ),
                    None => (0.0, 0.0, 1.0, 1.0),
                };
                let local_tf = Affine2D::translation(b.local_x + ox, b.local_y + oy)
                    .then_after(Affine2D::rotation_deg(local_ang))
                    .then_after(Affine2D::scale(sx, sy));
                let world_affine = parent_affine.then_after(local_tf);
                let (sx_pt, sy_pt) = world_affine.transform_point(0.0, 0.0);
                let (ex_pt, ey_pt) = world_affine.transform_point(b.length, 0.0);
                solved.insert(
                    b.id.clone(),
                    SolvedBone {
                        start_x: sx_pt,
                        start_y: sy_pt,
                        end_x: ex_pt,
                        end_y: ey_pt,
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

fn shortest_angle_delta_deg(from_deg: f32, to_deg: f32) -> f32 {
    let mut d = (to_deg - from_deg) % 360.0;
    if d > 180.0 {
        d -= 360.0;
    } else if d < -180.0 {
        d += 360.0;
    }
    d
}

/// 标准 FABRIK（Forward And Backward Reaching Inverse Kinematics）多骨链解算器。
pub fn solve_fabrik_chain(
    joints: &mut [[f32; 2]],
    lengths: &[f32],
    target: [f32; 2],
    iterations: u32,
) {
    let n = lengths.len();
    if n == 0 || joints.len() != n + 1 {
        return;
    }
    let origin = joints[0];
    let total_len: f32 = lengths.iter().sum();
    let dx0 = target[0] - origin[0];
    let dy0 = target[1] - origin[1];
    let dist_to_target = (dx0 * dx0 + dy0 * dy0).sqrt();

    if dist_to_target >= total_len - 1e-3 {
        let inv = if dist_to_target > 1e-6 { 1.0 / dist_to_target } else { 0.0 };
        let ux = dx0 * inv;
        let uy = dy0 * inv;
        for i in 0..n {
            joints[i + 1] = [
                joints[i][0] + ux * lengths[i],
                joints[i][1] + uy * lengths[i],
            ];
        }
        return;
    }

    let iters = iterations.clamp(1, 32);
    for _ in 0..iters {
        // Backward reaching: 从末端向根部拉齐
        joints[n] = target;
        for i in (0..n).rev() {
            let dx = joints[i][0] - joints[i + 1][0];
            let dy = joints[i][1] - joints[i + 1][1];
            let d = (dx * dx + dy * dy).sqrt().max(1e-6);
            let ratio = lengths[i] / d;
            joints[i] = [
                joints[i + 1][0] + dx * ratio,
                joints[i + 1][1] + dy * ratio,
            ];
        }

        // Forward reaching: 固定根部向末端恢复长度
        joints[0] = origin;
        for i in 0..n {
            let dx = joints[i + 1][0] - joints[i][0];
            let dy = joints[i + 1][1] - joints[i][1];
            let d = (dx * dx + dy * dy).sqrt().max(1e-6);
            let ratio = lengths[i] / d;
            joints[i + 1] = [
                joints[i][0] + dx * ratio,
                joints[i][1] + dy * ratio,
            ];
        }

        let err_x = joints[n][0] - target[0];
        let err_y = joints[n][1] - target[1];
        if err_x * err_x + err_y * err_y < 0.01 {
            break;
        }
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
                    ..Default::default()
                },
                BoneDef {
                    id: "lower".into(),
                    parent: Some("upper".into()),
                    local_x: 60.0,
                    local_y: 0.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(0.0),
                    ..Default::default()
                },
            ],
            ik_constraints: vec![TwoBoneIkConstraint {
                upper_bone_id: "upper".into(),
                lower_bone_id: "lower".into(),
                target_x: AnimTrack::constant(175.0),
                target_y: AnimTrack::constant(140.0),
                bend_dir: 1.0,
            }],
            ..Default::default()
        };

        let pose = rig.evaluate(0.0);
        let tip = pose.get("lower").expect("lower bone solved");
        assert!((tip.end_x - 175.0).abs() < 0.2, "end_x={}", tip.end_x);
        assert!((tip.end_y - 140.0).abs() < 0.2, "end_y={}", tip.end_y);
    }

    #[test]
    fn fabrik_three_bone_chain_reaches_target_accurately() {
        let rig = Rig2D {
            bones: vec![
                BoneDef {
                    id: "s0".into(),
                    local_x: 50.0,
                    local_y: 50.0,
                    length: 40.0,
                    angle_deg: AnimTrack::constant(0.0),
                    ..Default::default()
                },
                BoneDef {
                    id: "s1".into(),
                    parent: Some("s0".into()),
                    local_x: 40.0,
                    local_y: 0.0,
                    length: 40.0,
                    angle_deg: AnimTrack::constant(15.0),
                    ..Default::default()
                },
                BoneDef {
                    id: "s2".into(),
                    parent: Some("s1".into()),
                    local_x: 40.0,
                    local_y: 0.0,
                    length: 40.0,
                    angle_deg: AnimTrack::constant(15.0),
                    ..Default::default()
                },
            ],
            fabrik_constraints: vec![FabrikIkConstraint {
                bone_ids: vec!["s0".into(), "s1".into(), "s2".into()],
                target_x: AnimTrack::constant(110.0),
                target_y: AnimTrack::constant(120.0),
                iterations: 16,
                weight: 1.0,
            }],
            ..Default::default()
        };
        let pose = rig.evaluate(0.0);
        let tip = pose.get("s2").expect("s2 solved");
        let dist = ((tip.end_x - 110.0).powi(2) + (tip.end_y - 120.0).powi(2)).sqrt();
        assert!(dist < 1.0, "FABRIK tip missed target: dist={dist}");
    }

    #[test]
    fn bone_animated_offset_and_squash_stretch_work() {
        let rig = Rig2D {
            bones: vec![BoneDef {
                id: "hip".into(),
                local_x: 100.0,
                local_y: 100.0,
                length: 50.0,
                angle_deg: AnimTrack::constant(0.0),
                offset_x: Some(AnimTrack::constant(20.0)),
                offset_y: Some(AnimTrack::constant(-15.0)),
                scale_x: Some(AnimTrack::constant(1.4)),
                scale_y: Some(AnimTrack::constant(0.7)),
                ..Default::default()
            }],
            ..Default::default()
        };
        let bind = rig.evaluate_bind_pose();
        let posed = rig.evaluate(5.0);
        let b_bind = bind.get("hip").unwrap();
        let b_pose = posed.get("hip").unwrap();
        assert!((b_bind.start_x - 100.0).abs() < 1e-3);
        assert!((b_pose.start_x - 120.0).abs() < 1e-3);
        assert!((b_pose.start_y - 85.0).abs() < 1e-3);
        assert!((b_pose.end_x - 190.0).abs() < 1e-3, "end_x={}", b_pose.end_x);
    }

    #[test]
    fn foot_lock_pins_foot_tip_to_ground_during_stance_phase() {
        use crate::keyframe::{Easing, Keyframe};
        let rig = Rig2D {
            bones: vec![
                BoneDef {
                    id: "thigh".into(),
                    local_x: 100.0,
                    local_y: 100.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(45.0),
                    offset_x: Some(AnimTrack::from_keyframes(
                        0.0,
                        vec![
                            Keyframe { frame: 0.0, value: 0.0, easing: Easing::Linear },
                            Keyframe { frame: 10.0, value: 30.0, easing: Easing::Linear },
                        ],
                    )),
                    ..Default::default()
                },
                BoneDef {
                    id: "shin".into(),
                    parent: Some("thigh".into()),
                    local_x: 50.0,
                    local_y: 0.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(0.0),
                    ..Default::default()
                },
            ],
            foot_locks: vec![FootLockConstraint {
                upper_bone_id: "thigh".into(),
                lower_bone_id: "shin".into(),
                bend_dir: 1.0,
                plants: vec![FootPlantSpan {
                    start_frame: 0.0,
                    end_frame: 10.0,
                    lock_x: 140.0,
                    ground_y: 180.0,
                    blend_frames: 2.0,
                }],
            }],
            ..Default::default()
        };
        let p0 = rig.evaluate(0.0);
        let p10 = rig.evaluate(10.0);
        let f0 = p0.get("shin").unwrap();
        let f10 = p10.get("shin").unwrap();
        // Even though the hip moved +30px horizontally, the foot tip stays nailed to (140, 180)!
        assert!((f0.end_x - 140.0).abs() < 0.5 && (f0.end_y - 180.0).abs() < 0.5);
        assert!((f10.end_x - 140.0).abs() < 0.5 && (f10.end_y - 180.0).abs() < 0.5);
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
                    ..Default::default()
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
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let p0 = rig.evaluate_at_fps(0.0, 24);
        let p10 = rig.evaluate_at_fps(10.0, 24);
        let s0 = p0.get("sleeve").unwrap();
        let s10 = p10.get("sleeve").unwrap();
        assert!((s10.world_angle_deg - s0.world_angle_deg).abs() > 5.0);
        let a10 = p10.get("arm").unwrap();
        assert!((s10.world_angle_deg - a10.world_angle_deg).abs() > 0.5);
    }
}
