//! 2D 层级骨骼绑定（FK）、解析双骨逆运动学（2-Bone IK）、多骨链 FABRIK IK 与位图网格蒙皮附件。
//!
//! 支撑卡通角色骨骼动画、水墨皮影/剪纸动画、手绘位图网格蒙皮变形（借鉴 OpenToonz Plastic Tool 与 SkelForm）与参数化骨架驱动运笔。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::keyframe::{Affine2D, AnimTrack, Easing};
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
    #[serde(default, alias = "parent_id")]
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
    /// 可选关节局部最小旋转角限制（度，相对父骨骼；防止膝盖/手肘反弯或过伸）。
    #[serde(default)]
    pub min_angle_deg: Option<f32>,
    /// 可选关节局部最大旋转角限制（度，相对父骨骼）。
    #[serde(default)]
    pub max_angle_deg: Option<f32>,
    /// 可选弹簧链次级物理（启用后自动随父骨骼运动与微风产生滞后与回弹）。
    #[serde(default)]
    pub spring: Option<SpringBoneConfig>,
}


impl SpringBoneConfig {
    /// 快捷创建轻柔风摆次级物理参数（适合围巾、衣带、尾巴、发丝）。
    pub fn soft_sway(wind_x: f32, wind_hz: f32, seed: u64) -> Self {
        Self {
            stiffness: 18.0,
            damping: 4.2,
            gravity_y: 16.0,
            wind_x,
            wind_hz,
            max_angle_deg: 42.0,
            seed,
        }
    }
}

impl BoneDef {
    /// 将局部旋转角钳制在解剖学关节角度限位 `[min_angle_deg, max_angle_deg]` 内（自动处理 360° 环绕）。
    #[must_use]
    pub fn clamp_local_angle(&self, angle_deg: f32) -> f32 {
        match (self.min_angle_deg, self.max_angle_deg) {
            (Some(lo), Some(hi)) => {
                let (min_a, max_a) = if lo <= hi { (lo, hi) } else { (hi, lo) };
                let mid = 0.5 * (min_a + max_a);
                let norm = mid + shortest_angle_delta_deg(mid, angle_deg);
                norm.clamp(min_a, max_a)
            }
            (Some(lo), None) => angle_deg.max(lo),
            (None, Some(hi)) => angle_deg.min(hi),
            (None, None) => angle_deg,
        }
    }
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
            min_angle_deg: None,
            max_angle_deg: None,
            spring: None,
        }
    }
}

/// 2-Bone IK 约束（例如大腿→小腿→脚踝，或上臂→前臂→手腕）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TwoBoneIkConstraint {
    /// 上段骨骼 ID（如 `upper_leg`）。
    #[serde(alias = "upper")]
    pub upper_bone_id: String,
    /// 下段骨骼 ID（如 `lower_leg`，其 `parent` 应为 `upper_bone_id`）。
    #[serde(alias = "lower")]
    pub lower_bone_id: String,
    /// 目标点世界 X 轨道。
    pub target_x: AnimTrack<f32>,
    /// 目标点世界 Y 轨道。
    pub target_y: AnimTrack<f32>,
    /// 关节弯曲方向：`1.0` 或 `-1.0`。
    #[serde(default = "default_bend_dir")]
    pub bend_dir: f32,
    /// 可关键帧动画化的 FK↔IK 混合权重（`0.0` 纯 FK，`1.0` 纯 IK，默认常量 `1.0`）。
    #[serde(default = "default_ik_weight_track")]
    pub weight: AnimTrack<f32>,
}

fn default_bend_dir() -> f32 {
    1.0
}

fn default_ik_weight_track() -> AnimTrack<f32> {
    AnimTrack::constant(1.0)
}

fn blend_angle_shortest_deg(a: f32, b: f32, t: f32) -> f32 {
    let mut diff = (b - a) % 360.0;
    if diff > 180.0 {
        diff -= 360.0;
    } else if diff < -180.0 {
        diff += 360.0;
    }
    a + diff * t.clamp(0.0, 1.0)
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
    /// 可选脚踝/脚掌骨骼 ID（`parent == lower_bone_id`）：
    /// 启用后，落地区间自动将脚掌保持与地面平行（消除“木棍脚/跷脚”假动作），离地瞬间自动做脚尖蹬地滚转（Toe-Roll）。
    #[serde(default)]
    pub foot_bone_id: Option<String>,
    /// 脚掌平贴地面时的目标世界角度（度，默认 `0.0` = 水平朝右）。
    #[serde(default)]
    pub ground_world_angle_deg: f32,
    /// 离地蹬脚瞬间的脚尖滚转角度（度，默认 `22.0`）。
    #[serde(default = "default_toe_roll")]
    pub toe_roll_deg: f32,
    #[serde(default = "default_bend_dir")]
    pub bend_dir: f32,
    #[serde(default)]
    pub plants: Vec<FootPlantSpan>,
}

fn default_toe_roll() -> f32 {
    22.0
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
        /// 是否启用 2D 双四元数体积保持蒙皮（默认 `true`，彻底消除屈膝/屈肘时的关节塌陷变细）。
        #[serde(default = "default_true")]
        preserve_volume: bool,
        /// 可选按帧号切换的贴图路径表（如 Live2D 眨眼/口型表情帧）；非空时优先于 `file_path`。
        #[serde(default)]
        frame_texture_paths: Vec<String>,
    },
    /// 矢量路径骨骼蒙皮（借鉴 Moho / Toon Boom Harmony）：
    /// 将闭合或开放的矢量轮廓控制点绑定到骨骼链，经体积保持蒙皮与 Catmull-Rom 平滑细分后光栅化，
    /// 在 2x 挤压拉伸或 130° 屈膝时始终保持锐利矢量描边与无缝弯曲。
    SkinnedVector {
        /// 绑定姿态下的矢量轮廓控制点 `[x, y]`（骨架空间）。
        points: Vec<[f32; 2]>,
        /// 是否闭合路径（默认 `true`）。
        #[serde(default = "default_true")]
        closed: bool,
        /// 参与蒙皮的骨骼 ID 列表（为空时自动绑定全部骨骼）。
        #[serde(default)]
        bone_ids: Vec<String>,
        #[serde(default = "default_weight_falloff")]
        weight_falloff: f32,
        #[serde(default = "default_max_influences")]
        max_influences: u8,
        /// Catmull-Rom 曲线细分步数（0 = 折线，默认 4）。
        #[serde(default = "default_vector_subdivisions")]
        subdivisions: u8,
        #[serde(default = "default_true")]
        preserve_volume: bool,
        #[serde(default)]
        fill: Option<[u8; 4]>,
        #[serde(default)]
        stroke: Option<[u8; 4]>,
        #[serde(default = "default_stroke_width")]
        stroke_width: f32,
    },
    /// 关节自动补丁（借鉴 Toon Boom Harmony Auto-Patch）：
    /// 在骨骼关节起点叠加无缝填充圆/胶囊补丁，遮盖分层切图肢体旋转时暴露的接缝或黑边。
    JointPatch {
        /// 相对骨骼起点的局部偏移。
        #[serde(default)]
        offset_x: f32,
        #[serde(default)]
        offset_y: f32,
        /// 补丁半径（像素）。
        radius: f32,
        /// 补丁填充色（通常采样自衣袖/裤管/肤色主色）。
        color: [u8; 4],
        /// 可选外缘羽化宽度（像素，默认 1.5）。
        #[serde(default = "default_patch_feather")]
        feather: f32,
    },
    /// 速度门控 2D 赛璐璐运动残影弧（Smear Arc）：
    /// 当挂载骨骼末端在相邻帧的瞬时位移速度超过 `min_speed_px` 时，自动绘制锥形半透明动态残影扇带，
    /// 还原经典汤姆与杰瑞 / 手绘 2D 动画的高速出拳、甩尾与奔跑张力。
    SmearArc {
        /// 回溯残影帧数（默认 2.5 帧）。
        #[serde(default = "default_smear_trail_frames")]
        trail_frames: f32,
        /// 触发残影的最低每帧像素位移阈值（默认 12.0 px/frame）。
        #[serde(default = "default_smear_min_speed")]
        min_speed_px: f32,
        /// 残影采样点沿骨骼长度的比例（0.0 = 起点，1.0 = 末端，默认 1.0）。
        #[serde(default = "default_one_f32")]
        bone_t: f32,
        /// 残影最宽处半径（像素，默认 14.0）。
        #[serde(default = "default_smear_width")]
        width: f32,
        /// 残影颜色 RGBA。
        color: [u8; 4],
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
fn default_true() -> bool {
    true
}
fn default_vector_subdivisions() -> u8 {
    4
}
fn default_stroke_width() -> f32 {
    2.0
}
fn default_patch_feather() -> f32 {
    1.5
}
fn default_smear_trail_frames() -> f32 {
    2.5
}
fn default_smear_min_speed() -> f32 {
    12.0
}
fn default_smear_width() -> f32 {
    14.0
}

/// 骨骼挂载件（支持静态 `z_order` 与动态关键帧 `z_order_track` 遮挡顺序切换）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoneAttachment {
    #[serde(alias = "bone")]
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


/// 单根骨骼在命名姿态快照中的覆盖/叠加参数（仅填写该姿态关心的属性，其余保持解耦不变）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BonePose {
    #[serde(default)]
    pub angle_deg: Option<f32>,
    #[serde(default)]
    pub offset_x: Option<f32>,
    #[serde(default)]
    pub offset_y: Option<f32>,
    #[serde(default)]
    pub scale_x: Option<f32>,
    #[serde(default)]
    pub scale_y: Option<f32>,
}

/// 可复用命名姿态快照（借鉴 Moho Actions / Toon Boom Master Controllers）：
/// 支持局部骨骼子集（如仅下肢跑步姿态、仅上肢挥爪姿态、仅表情切槽），实现身体部位彻底解耦。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PoseSnapshot {
    #[serde(default)]
    pub bones: BTreeMap<String, BonePose>,
    /// 可选联动表情/手型槽位切换（`bone_id -> slot_name`）。
    #[serde(default)]
    pub slots: BTreeMap<String, String>,
}

fn mirror_bone_id_lr(id: &str) -> String {
    if let Some(rest) = id.strip_suffix("_l") {
        return format!("{rest}_r");
    }
    if let Some(rest) = id.strip_suffix("_r") {
        return format!("{rest}_l");
    }
    if let Some(rest) = id.strip_suffix("_L") {
        return format!("{rest}_R");
    }
    if let Some(rest) = id.strip_suffix("_R") {
        return format!("{rest}_L");
    }
    if let Some(rest) = id.strip_prefix("left_") {
        return format!("right_{rest}");
    }
    if let Some(rest) = id.strip_prefix("right_") {
        return format!("left_{rest}");
    }
    if let Some(rest) = id.strip_prefix("l_") {
        return format!("r_{rest}");
    }
    if let Some(rest) = id.strip_prefix("r_") {
        return format!("l_{rest}");
    }
    if id.contains("Left") {
        return id.replace("Left", "Right");
    }
    if id.contains("Right") {
        return id.replace("Right", "Left");
    }
    id.to_owned()
}

impl PoseSnapshot {
    /// 生成左右镜像姿态（自动互换 `left_`/`right_`、`_l`/`_r`、`Left`/`Right` 骨骼 ID，并翻转角度与水平位移）。
    #[must_use]
    pub fn mirror_lr(&self) -> Self {
        let mut bones = BTreeMap::new();
        for (bid, pose) in &self.bones {
            let mirrored_id = mirror_bone_id_lr(bid);
            bones.insert(
                mirrored_id,
                BonePose {
                    angle_deg: pose.angle_deg.map(|a| -a),
                    offset_x: pose.offset_x.map(|x| -x),
                    offset_y: pose.offset_y,
                    scale_x: pose.scale_x,
                    scale_y: pose.scale_y,
                },
            );
        }
        let mut slots = BTreeMap::new();
        for (bid, slot) in &self.slots {
            slots.insert(mirror_bone_id_lr(bid), slot.clone());
        }
        Self { bones, slots }
    }

    /// 在两个姿态快照之间按权重 `t`（`0.0..=1.0`）线性插值，生成中间过渡姿态。
    #[must_use]
    pub fn blend(&self, other: &Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let lerp_opt = |a: Option<f32>, b: Option<f32>, def: f32| -> Option<f32> {
            match (a, b) {
                (Some(va), Some(vb)) => Some(va + (vb - va) * t),
                (Some(va), None) => Some(va + (def - va) * t),
                (None, Some(vb)) => Some(def + (vb - def) * t),
                (None, None) => None,
            }
        };
        let mut bones = BTreeMap::new();
        for key in self.bones.keys().chain(other.bones.keys()) {
            if bones.contains_key(key) {
                continue;
            }
            let a = self.bones.get(key).cloned().unwrap_or_default();
            let b = other.bones.get(key).cloned().unwrap_or_default();
            bones.insert(
                key.clone(),
                BonePose {
                    angle_deg: lerp_opt(a.angle_deg, b.angle_deg, 0.0),
                    offset_x: lerp_opt(a.offset_x, b.offset_x, 0.0),
                    offset_y: lerp_opt(a.offset_y, b.offset_y, 0.0),
                    scale_x: lerp_opt(a.scale_x, b.scale_x, 1.0),
                    scale_y: lerp_opt(a.scale_y, b.scale_y, 1.0),
                },
            );
        }
        let slots = if t < 0.5 { self.slots.clone() } else { other.slots.clone() };
        Self { bones, slots }
    }
}

/// 单个姿态关键帧事件：在 `frame` 帧引用 `Rig2D::pose_library` 中的命名姿态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoseCue {
    pub frame: f32,
    pub pose_name: String,
    #[serde(default)]
    pub easing: Easing,
}

/// 解耦姿态动画层（如 Layer 0 = 循环下肢步态、Layer 1 = 上肢挥手演技、Layer 2 = 挤压拉伸与表情）：
/// 每层拥有独立循环周期、混合权重与叠加模式，修改某一部位动作完全不干扰其他部位。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoseLayer {
    pub name: String,
    /// 非空时自动按 `frame.rem_euclid(period)` 无缝循环该部位动作。
    #[serde(default)]
    pub loop_period: Option<f32>,
    /// 层混合权重（`0.0..=1.0`，默认 1.0）。
    #[serde(default = "default_one_f32")]
    pub weight: f32,
    /// `false` = 覆盖混合（默认）；`true` = 叠加模式（Additive，将角度/偏移累加到低层结果上）。
    #[serde(default)]
    pub additive: bool,
    #[serde(default)]
    pub cues: Vec<PoseCue>,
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
    /// 可复用命名姿态库（供多个 `PoseLayer` 在不同帧反复引用与插值混合）。
    #[serde(default)]
    pub pose_library: BTreeMap<String, PoseSnapshot>,
    /// 解耦分层姿态轨道（如独立循环的下肢层 + 独立演技的上肢层 + 表情层）。
    #[serde(default)]
    pub pose_layers: Vec<PoseLayer>,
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


impl BoneDef {
    /// 快捷构造一根 2D 骨骼（其余可选物理/缩放字段自动置默认，大幅降低 Agent 样板代码）。
    pub fn new(
        id: impl Into<String>,
        parent: Option<&str>,
        local_x: f32,
        local_y: f32,
        length: f32,
        angle_deg: AnimTrack<f32>,
    ) -> Self {
        Self {
            id: id.into(),
            parent: parent.map(|s| s.to_string()),
            local_x,
            local_y,
            length,
            angle_deg,
            rest_angle_deg: None,
            offset_x: None,
            offset_y: None,
            scale_x: None,
            scale_y: None,
            min_angle_deg: None,
            max_angle_deg: None,
            spring: None,
        }
    }

    pub fn with_spring(mut self, spring: SpringBoneConfig) -> Self {
        self.spring = Some(spring);
        self
    }

    pub fn with_offset_y(mut self, track: AnimTrack<f32>) -> Self {
        self.offset_y = Some(track);
        self
    }

    pub fn with_offset_x(mut self, track: AnimTrack<f32>) -> Self {
        self.offset_x = Some(track);
        self
    }

    pub fn with_angle_limits(mut self, min_deg: f32, max_deg: f32) -> Self {
        self.min_angle_deg = Some(min_deg);
        self.max_angle_deg = Some(max_deg);
        self
    }
}

impl Rig2D {
    /// 创建一个空的 2D 层级骨骼系统，支持链式 `.with_bone()` / `.with_attachment()` 组装。
    pub fn new() -> Self {
        Self {
            bones: Vec::new(),
            ik_constraints: Vec::new(),
            fabrik_constraints: Vec::new(),
            foot_locks: Vec::new(),
            attachments: Vec::new(),
            pose_library: BTreeMap::new(),
            pose_layers: Vec::new(),
        }
    }

    pub fn with_bone(mut self, bone: BoneDef) -> Self {
        self.bones.push(bone);
        self
    }

    pub fn with_attachment(mut self, bone_id: impl Into<String>, z_order: i32, visual: BoneAttachmentShape) -> Self {
        self.attachments.push(BoneAttachment {
            bone_id: bone_id.into(),
            z_order,
            z_order_track: None,
            visual,
        });
        self
    }

    pub fn with_ik(mut self, ik: TwoBoneIkConstraint) -> Self {
        self.ik_constraints.push(ik);
        self
    }

    /// 一键为商业级手绘/插画人物透明 PNG 绑定 3 节脊椎骨骼 + 双四元数体积保持网格蒙皮（`TexturedMesh`），
    /// 自动实现自然海风摇曳与轻呼吸起伏，彻底告别火柴人几何拼接。
    #[allow(clippy::too_many_arguments)]
    pub fn textured_mesh_sway(
        file_path: impl Into<String>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        total_frames: u32,
        sway_deg: f32,
        breath_px: f32,
    ) -> Self {
        let cx = x + width * 0.5;
        let base_y = y + height * 0.94;
        let seg = (height * 0.30).max(20.0);
        let f_mid = (total_frames as f32) * 0.5;
        let f_end = total_frames.saturating_sub(1) as f32;

        let root = BoneDef::new(
            "mesh_root",
            None,
            cx,
            base_y,
            seg,
            AnimTrack {
                default_value: -90.0,
                keyframes: vec![
                    crate::keyframe::Keyframe::new(0.0, -90.0 - sway_deg * 0.22, Easing::EaseInOutCubic),
                    crate::keyframe::Keyframe::new(f_mid, -90.0 + sway_deg * 0.28, Easing::EaseInOutCubic),
                    crate::keyframe::Keyframe::new(f_end, -90.0 - sway_deg * 0.22, Easing::EaseInOutCubic),
                ], extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        )
        .with_offset_y(AnimTrack {
            default_value: 0.0,
            keyframes: vec![
                crate::keyframe::Keyframe::new(0.0, 0.0, Easing::EaseInOutCubic),
                crate::keyframe::Keyframe::new(f_mid * 0.5, -breath_px, Easing::EaseInOutCubic),
                crate::keyframe::Keyframe::new(f_mid, 0.0, Easing::EaseInOutCubic),
                crate::keyframe::Keyframe::new(f_mid * 1.5, -breath_px, Easing::EaseInOutCubic),
                crate::keyframe::Keyframe::new(f_end, 0.0, Easing::EaseInOutCubic),
            ], extrapolation: crate::keyframe::ExtrapolationMode::Clamp });

        let mid = BoneDef::new(
            "mesh_mid",
            Some("mesh_root"),
            seg,
            0.0,
            seg,
            AnimTrack {
                default_value: 0.0,
                keyframes: vec![
                    crate::keyframe::Keyframe::new(0.0, -sway_deg * 0.45, Easing::EaseInOutCubic),
                    crate::keyframe::Keyframe::new(f_mid, sway_deg * 0.55, Easing::EaseInOutCubic),
                    crate::keyframe::Keyframe::new(f_end, -sway_deg * 0.45, Easing::EaseInOutCubic),
                ], extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        );

        let top = BoneDef::new(
            "mesh_top",
            Some("mesh_mid"),
            seg,
            0.0,
            seg,
            AnimTrack {
                default_value: 0.0,
                keyframes: vec![
                    crate::keyframe::Keyframe::new(0.0, -sway_deg * 0.65, Easing::EaseInOutCubic),
                    crate::keyframe::Keyframe::new(f_mid, sway_deg * 0.85, Easing::EaseInOutCubic),
                    crate::keyframe::Keyframe::new(f_end, -sway_deg * 0.65, Easing::EaseInOutCubic),
                ], extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        );

        Rig2D::new()
            .with_bone(root)
            .with_bone(mid)
            .with_bone(top)
            .with_attachment(
                "mesh_root",
                0,
                BoneAttachmentShape::TexturedMesh {
                    file_path: Some(file_path.into()),
                    rgba_b64: None,
                    width: 0,
                    height: 0,
                    bone_ids: vec!["mesh_root".into(), "mesh_mid".into(), "mesh_top".into()],
                    x,
                    y,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    grid_cols: 16,
                    grid_rows: 22,
                    weight_falloff: 2.2,
                    max_influences: 3,
                    custom_mesh: None,
                    preserve_volume: true,
                    frame_texture_paths: Vec::new(),
                },
            )
    }

    /// 商业级 2.5D Live2D 表情口型网格绑定：在 DQS 体积保持呼吸与发丝摇曳的同时，
    /// 按帧精准切换像素锁定的眨眼帧与说话口型帧，彻底消除低质几何贴片感。
    #[allow(clippy::too_many_arguments)]
    pub fn live2d_expression_mesh(
        base_path: impl Into<String>,
        blink_path: impl Into<String>,
        speak_path: impl Into<String>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        total_frames: u32,
        blink_frames: &[u32],
        speak_ranges: &[(u32, u32)],
        sway_deg: f32,
        breath_px: f32,
    ) -> Self {
        let base_str = base_path.into();
        let blink_str = blink_path.into();
        let speak_str = speak_path.into();
        let mut frame_paths = Vec::with_capacity(total_frames.max(1) as usize);
        for f in 0..total_frames.max(1) {
            let is_blink = blink_frames.iter().any(|&bf| f >= bf && f < bf.saturating_add(3));
            if is_blink {
                frame_paths.push(blink_str.clone());
            } else {
                let is_speak = speak_ranges
                    .iter()
                    .any(|&(s, e)| f >= s && f <= e && ((f - s) % 5 < 3));
                if is_speak {
                    frame_paths.push(speak_str.clone());
                } else {
                    frame_paths.push(base_str.clone());
                }
            }
        }
        let mut rig = Self::textured_mesh_sway(
            base_str,
            x,
            y,
            width,
            height,
            total_frames,
            sway_deg,
            breath_px,
        );
        if let Some(att) = rig.attachments.first_mut() {
            if let BoneAttachmentShape::TexturedMesh {
                frame_texture_paths,
                ..
            } = &mut att.visual
            {
                *frame_texture_paths = frame_paths;
            }
        }
        rig
    }

    /// 水墨游动生物 3 节水平脊椎 S 形摆尾网格绑定（适合小蝌蚪、水墨河虾、纱尾金鱼）：
    /// 头部在前、中段与尾梢按相位滞后正弦波驱动 DQS 体积保持 `TexturedMesh`，
    /// 实现真实自然的 S 形游动摆尾与柔和浮力起伏。
    #[allow(clippy::too_many_arguments)]
    pub fn swimming_tail_rig(
        file_path: impl Into<String>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        total_frames: u32,
        head_on_right: bool,
        wave_deg: f32,
        cycles: f32,
        phase_offset: f32,
    ) -> Self {
        let cy = y + height * 0.5;
        let seg = (width * 0.27).max(12.0);
        let head_x = if head_on_right {
            x + width * 0.78
        } else {
            x + width * 0.22
        };
        let base_dir = if head_on_right { 180.0 } else { 0.0 };
        let f_end = total_frames.saturating_sub(1).max(1) as f32;
        let samples = 20u32;
        let tau = std::f32::consts::TAU;

        let mut head_keys = Vec::with_capacity((samples + 1) as usize);
        let mut head_oy_keys = Vec::with_capacity((samples + 1) as usize);
        let mut mid_keys = Vec::with_capacity((samples + 1) as usize);
        let mut tail_keys = Vec::with_capacity((samples + 1) as usize);

        for i in 0..=samples {
            let u = i as f32 / samples as f32;
            let frame = u * f_end;
            let theta = u * cycles * tau + phase_offset;
            head_keys.push(crate::keyframe::Keyframe::new(
                frame,
                base_dir + wave_deg * 0.16 * theta.sin(),
                Easing::Linear,
            ));
            head_oy_keys.push(crate::keyframe::Keyframe::new(
                frame,
                (height * 0.032) * (theta + 0.6).sin(),
                Easing::Linear,
            ));
            mid_keys.push(crate::keyframe::Keyframe::new(
                frame,
                wave_deg * 0.55 * (theta - 1.15).sin(),
                Easing::Linear,
            ));
            tail_keys.push(crate::keyframe::Keyframe::new(
                frame,
                wave_deg * 1.05 * (theta - 2.30).sin(),
                Easing::Linear,
            ));
        }

        let head = BoneDef::new(
            "swim_head",
            None,
            head_x,
            cy,
            seg,
            AnimTrack {
                default_value: base_dir,
                keyframes: head_keys, extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        )
        .with_offset_y(AnimTrack {
            default_value: 0.0,
            keyframes: head_oy_keys, extrapolation: crate::keyframe::ExtrapolationMode::Clamp });

        let mid = BoneDef::new(
            "swim_mid",
            Some("swim_head"),
            seg,
            0.0,
            seg,
            AnimTrack {
                default_value: 0.0,
                keyframes: mid_keys, extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        );

        let tail = BoneDef::new(
            "swim_tail",
            Some("swim_mid"),
            seg,
            0.0,
            seg,
            AnimTrack {
                default_value: 0.0,
                keyframes: tail_keys, extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        );

        Rig2D::new()
            .with_bone(head)
            .with_bone(mid)
            .with_bone(tail)
            .with_attachment(
                "swim_head",
                0,
                BoneAttachmentShape::TexturedMesh {
                    file_path: Some(file_path.into()),
                    rgba_b64: None,
                    width: 0,
                    height: 0,
                    bone_ids: vec!["swim_head".into(), "swim_mid".into(), "swim_tail".into()],
                    x,
                    y,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    grid_cols: 20,
                    grid_rows: 12,
                    weight_falloff: 2.3,
                    max_influences: 3,
                    custom_mesh: None,
                    preserve_volume: true,
                    frame_texture_paths: Vec::new(),
                },
            )
    }

    /// 敦煌飞天飘带与御风凌空 4 节流动网格绑定（适合飞天飘带、仙袂霓裳、卷轴丝带）：
    /// 锚点（人物主体/琵琶侧）作轻盈 8 字悬浮起伏，后段 3 节飘带骨骼以相位滞后行波驱动
    /// `24×16` DQS 体积保持 `TexturedMesh`，呈现盛唐壁画“吴带当风”的舒展律动。
    #[allow(clippy::too_many_arguments)]
    pub fn flowing_ribbon_rig(
        file_path: impl Into<String>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        total_frames: u32,
        anchor_on_right: bool,
        wave_deg: f32,
        hover_px: f32,
        cycles: f32,
        phase_offset: f32,
    ) -> Self {
        let cy = y + height * 0.5;
        let seg = (width * 0.22).max(16.0);
        let anchor_x = if anchor_on_right {
            x + width * 0.78
        } else {
            x + width * 0.22
        };
        let base_dir = if anchor_on_right { 180.0 } else { 0.0 };
        let f_end = total_frames.saturating_sub(1).max(1) as f32;
        let samples = 24u32;
        let tau = std::f32::consts::TAU;

        let mut k_anc = Vec::with_capacity((samples + 1) as usize);
        let mut k_ox = Vec::with_capacity((samples + 1) as usize);
        let mut k_oy = Vec::with_capacity((samples + 1) as usize);
        let mut k_s1 = Vec::with_capacity((samples + 1) as usize);
        let mut k_s2 = Vec::with_capacity((samples + 1) as usize);
        let mut k_tip = Vec::with_capacity((samples + 1) as usize);

        for i in 0..=samples {
            let u = i as f32 / samples as f32;
            let frame = u * f_end;
            let theta = u * cycles * tau + phase_offset;
            k_anc.push(crate::keyframe::Keyframe::new(
                frame,
                base_dir + wave_deg * 0.10 * theta.sin(),
                Easing::Linear,
            ));
            k_ox.push(crate::keyframe::Keyframe::new(
                frame,
                hover_px * 0.35 * (theta * 0.5).cos(),
                Easing::Linear,
            ));
            k_oy.push(crate::keyframe::Keyframe::new(
                frame,
                hover_px * theta.sin(),
                Easing::Linear,
            ));
            k_s1.push(crate::keyframe::Keyframe::new(
                frame,
                wave_deg * 0.40 * (theta - 0.95).sin(),
                Easing::Linear,
            ));
            k_s2.push(crate::keyframe::Keyframe::new(
                frame,
                wave_deg * 0.78 * (theta - 1.95).sin(),
                Easing::Linear,
            ));
            k_tip.push(crate::keyframe::Keyframe::new(
                frame,
                wave_deg * 1.15 * (theta - 2.95).sin(),
                Easing::Linear,
            ));
        }

        let anc = BoneDef::new(
            "ribbon_anchor",
            None,
            anchor_x,
            cy,
            seg,
            AnimTrack {
                default_value: base_dir,
                keyframes: k_anc, extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        )
        .with_offset_x(AnimTrack {
            default_value: 0.0,
            keyframes: k_ox, extrapolation: crate::keyframe::ExtrapolationMode::Clamp })
        .with_offset_y(AnimTrack {
            default_value: 0.0,
            keyframes: k_oy, extrapolation: crate::keyframe::ExtrapolationMode::Clamp });

        let seg1 = BoneDef::new(
            "ribbon_seg1",
            Some("ribbon_anchor"),
            seg,
            0.0,
            seg,
            AnimTrack {
                default_value: 0.0,
                keyframes: k_s1, extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        );
        let seg2 = BoneDef::new(
            "ribbon_seg2",
            Some("ribbon_seg1"),
            seg,
            0.0,
            seg,
            AnimTrack {
                default_value: 0.0,
                keyframes: k_s2, extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        );
        let tip = BoneDef::new(
            "ribbon_tip",
            Some("ribbon_seg2"),
            seg,
            0.0,
            seg,
            AnimTrack {
                default_value: 0.0,
                keyframes: k_tip, extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
        );

        Rig2D::new()
            .with_bone(anc)
            .with_bone(seg1)
            .with_bone(seg2)
            .with_bone(tip)
            .with_attachment(
                "ribbon_anchor",
                0,
                BoneAttachmentShape::TexturedMesh {
                    file_path: Some(file_path.into()),
                    rgba_b64: None,
                    width: 0,
                    height: 0,
                    bone_ids: vec![
                        "ribbon_anchor".into(),
                        "ribbon_seg1".into(),
                        "ribbon_seg2".into(),
                        "ribbon_tip".into(),
                    ],
                    x,
                    y,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    grid_cols: 24,
                    grid_rows: 16,
                    weight_falloff: 2.2,
                    max_influences: 3,
                    custom_mesh: None,
                    preserve_volume: true,
                    frame_texture_paths: Vec::new(),
                },
            )
    }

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
        self.solve_fk(&rest_angles, None, None)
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

    /// 查询当前帧由 `pose_layers` 驱动的骨骼槽位覆盖名（供 `SlotSprite` 联动表情/手型）。
    #[must_use]
    pub fn active_pose_slot(&self, bone_id: &str, frame: f32) -> Option<&str> {
        let mut out: Option<&str> = None;
        for layer in &self.pose_layers {
            if layer.weight <= 1e-4 || layer.cues.is_empty() {
                continue;
            }
            let lf = match layer.loop_period {
                Some(p) if p > 1e-4 => frame.rem_euclid(p),
                _ => frame,
            };
            let active_cue = layer
                .cues
                .iter()
                .filter(|c| c.frame <= lf + 1e-4)
                .max_by(|a, b| a.frame.total_cmp(&b.frame))
                .or_else(|| layer.cues.first());
            if let Some(cue) = active_cue {
                if let Some(snap) = self.pose_library.get(&cue.pose_name) {
                    if let Some(slot_name) = snap.slots.get(bone_id) {
                        out = Some(slot_name.as_str());
                    }
                }
            }
        }
        out
    }

    fn sample_pose_layer_overrides(
        &self,
        frame: f32,
    ) -> (
        BTreeMap<String, f32>,
        BTreeMap<String, (f32, f32, f32, f32)>,
    ) {
        let mut angles: BTreeMap<String, f32> = BTreeMap::new();
        let mut xforms: BTreeMap<String, (f32, f32, f32, f32)> = BTreeMap::new();
        for b in &self.bones {
            angles.insert(b.id.clone(), b.angle_deg.sample(frame));
            xforms.insert(
                b.id.clone(),
                (
                    b.offset_x.as_ref().map(|t| t.sample(frame)).unwrap_or(0.0),
                    b.offset_y.as_ref().map(|t| t.sample(frame)).unwrap_or(0.0),
                    b.scale_x.as_ref().map(|t| t.sample(frame)).unwrap_or(1.0),
                    b.scale_y.as_ref().map(|t| t.sample(frame)).unwrap_or(1.0),
                ),
            );
        }

        for layer in &self.pose_layers {
            let w = layer.weight.clamp(0.0, 1.0);
            if w <= 1e-4 || layer.cues.is_empty() {
                continue;
            }
            let mut cues: Vec<&PoseCue> = layer.cues.iter().collect();
            cues.sort_by(|a, b| a.frame.total_cmp(&b.frame));
            let lf = match layer.loop_period {
                Some(p) if p > 1e-4 => frame.rem_euclid(p),
                _ => frame,
            };

            let (snap_a, snap_b, eased_t) = if cues.len() == 1 || lf <= cues[0].frame {
                (self.pose_library.get(&cues[0].pose_name), None, 0.0f32)
            } else if lf >= cues[cues.len() - 1].frame {
                if let Some(period) = layer.loop_period.filter(|p| *p > 1e-4) {
                    // 循环首尾平滑衔接：从最后一个 cue 过渡回首个 cue
                    let last = cues[cues.len() - 1];
                    let first = cues[0];
                    let span = (period - last.frame + first.frame).max(1e-4);
                    let raw_t = ((lf - last.frame) / span).clamp(0.0, 1.0);
                    (
                        self.pose_library.get(&last.pose_name),
                        self.pose_library.get(&first.pose_name),
                        last.easing.eval(raw_t),
                    )
                } else {
                    (
                        self.pose_library.get(&cues[cues.len() - 1].pose_name),
                        None,
                        0.0f32,
                    )
                }
            } else {
                let mut found = (
                    self.pose_library.get(&cues[0].pose_name),
                    None,
                    0.0f32,
                );
                for pair in cues.windows(2) {
                    let a = pair[0];
                    let b = pair[1];
                    if lf >= a.frame && lf <= b.frame {
                        let span = (b.frame - a.frame).max(1e-5);
                        let raw_t = ((lf - a.frame) / span).clamp(0.0, 1.0);
                        found = (
                            self.pose_library.get(&a.pose_name),
                            self.pose_library.get(&b.pose_name),
                            a.easing.eval(raw_t),
                        );
                        break;
                    }
                }
                found
            };

            // 收集涉及到的骨骼 ID 集合（解耦：仅更新姿态中声明的骨骼）
            let mut bone_keys: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
            if let Some(sa) = snap_a {
                for k in sa.bones.keys() {
                    bone_keys.insert(k.as_str());
                }
            }
            if let Some(sb) = snap_b {
                for k in sb.bones.keys() {
                    bone_keys.insert(k.as_str());
                }
            }

            for bid in bone_keys {
                let pa = snap_a.and_then(|s| s.bones.get(bid));
                let pb = snap_b.and_then(|s| s.bones.get(bid));
                let base_ang = angles.get(bid).copied().unwrap_or(0.0);
                let (bx, by, bsx, bsy) = xforms.get(bid).copied().unwrap_or((0.0, 0.0, 1.0, 1.0));

                let lerp_opt = |va: Option<f32>, vb: Option<f32>, fallback: f32, is_angle: bool| -> Option<f32> {
                    match (va, vb) {
                        (Some(a), Some(b)) => {
                            if is_angle {
                                Some(a + shortest_angle_delta_deg(a, b) * eased_t)
                            } else {
                                Some(a + (b - a) * eased_t)
                            }
                        }
                        (Some(a), None) => {
                            if snap_b.is_some() {
                                if is_angle {
                                    Some(a + shortest_angle_delta_deg(a, fallback) * eased_t)
                                } else {
                                    Some(a + (fallback - a) * eased_t)
                                }
                            } else {
                                Some(a)
                            }
                        }
                        (None, Some(b)) => {
                            if is_angle {
                                Some(fallback + shortest_angle_delta_deg(fallback, b) * eased_t)
                            } else {
                                Some(fallback + (b - fallback) * eased_t)
                            }
                        }
                        (None, None) => None,
                    }
                };

                if let Some(val) = lerp_opt(pa.and_then(|p| p.angle_deg), pb.and_then(|p| p.angle_deg), base_ang, true) {
                    let next = if layer.additive {
                        base_ang + val * w
                    } else {
                        base_ang + shortest_angle_delta_deg(base_ang, val) * w
                    };
                    angles.insert(bid.to_owned(), next);
                }

                let mut nx = bx;
                let mut ny = by;
                let mut nsx = bsx;
                let mut nsy = bsy;
                if let Some(val) = lerp_opt(pa.and_then(|p| p.offset_x), pb.and_then(|p| p.offset_x), bx, false) {
                    nx = if layer.additive { bx + val * w } else { bx + (val - bx) * w };
                }
                if let Some(val) = lerp_opt(pa.and_then(|p| p.offset_y), pb.and_then(|p| p.offset_y), by, false) {
                    ny = if layer.additive { by + val * w } else { by + (val - by) * w };
                }
                if let Some(val) = lerp_opt(pa.and_then(|p| p.scale_x), pb.and_then(|p| p.scale_x), bsx, false) {
                    nsx = if layer.additive { bsx * (1.0 + (val - 1.0) * w) } else { bsx + (val - bsx) * w };
                }
                if let Some(val) = lerp_opt(pa.and_then(|p| p.scale_y), pb.and_then(|p| p.scale_y), bsy, false) {
                    nsy = if layer.additive { bsy * (1.0 + (val - 1.0) * w) } else { bsy + (val - bsy) * w };
                }
                xforms.insert(bid.to_owned(), (nx, ny, nsx, nsy));
            }
        }

        (angles, xforms)
    }

    fn evaluate_fk_ik(
        &self,
        frame: f32,
        spring_offsets: Option<&BTreeMap<String, f32>>,
    ) -> BTreeMap<String, SolvedBone> {
        let (pose_angles, pose_xforms) = if self.pose_layers.is_empty() {
            (BTreeMap::new(), BTreeMap::new())
        } else {
            self.sample_pose_layer_overrides(frame)
        };
        let xform_ref = if pose_xforms.is_empty() {
            None
        } else {
            Some(&pose_xforms)
        };

        let mut local_angles: BTreeMap<String, f32> = self
            .bones
            .iter()
            .map(|b| {
                let base = pose_angles
                    .get(&b.id)
                    .copied()
                    .unwrap_or_else(|| b.angle_deg.sample(frame));
                let extra = spring_offsets
                    .and_then(|m| m.get(&b.id).copied())
                    .unwrap_or(0.0);
                (b.id.clone(), b.clamp_local_angle(base + extra))
            })
            .collect();

        // 第一遍：FK 计算初始世界位姿
        let mut solved = self.solve_fk(&local_angles, Some(frame), xform_ref);

        // 第二遍：应用 2-Bone Analytical IK 约束并重算 FK
        if !self.ik_constraints.is_empty() {
            for ik in &self.ik_constraints {
                let ik_w = ik.weight.sample(frame).clamp(0.0, 1.0);
                if ik_w <= 1e-4 {
                    continue;
                }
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
                let clamped_upper = upper_def.clamp_local_angle(upper_world_deg - parent_world_angle);
                let clamped_lower = lower_def.clamp_local_angle(lower_rel_deg);
                let fk_upper = local_angles.get(&ik.upper_bone_id).copied().unwrap_or(0.0);
                let fk_lower = local_angles.get(&ik.lower_bone_id).copied().unwrap_or(0.0);
                let blended_upper = if ik_w >= 0.999 {
                    clamped_upper
                } else {
                    upper_def.clamp_local_angle(blend_angle_shortest_deg(fk_upper, clamped_upper, ik_w))
                };
                let blended_lower = if ik_w >= 0.999 {
                    clamped_lower
                } else {
                    lower_def.clamp_local_angle(blend_angle_shortest_deg(fk_lower, clamped_lower, ik_w))
                };
                local_angles.insert(ik.upper_bone_id.clone(), blended_upper);
                local_angles.insert(ik.lower_bone_id.clone(), blended_lower);
                solved = self.solve_fk(&local_angles, Some(frame), xform_ref);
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
                    let raw_local = blended_world - prev_world_deg;
                    let clamped_local = self
                        .bones
                        .iter()
                        .find(|b| b.id == *bid)
                        .map(|b| b.clamp_local_angle(raw_local))
                        .unwrap_or(raw_local);
                    local_angles.insert(bid.clone(), clamped_local);
                    prev_world_deg += clamped_local;
                }
                solved = self.solve_fk(&local_angles, Some(frame), xform_ref);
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
                let final_upper = upper_def.clamp_local_angle(blended_upper);
                let final_lower = lower_def.clamp_local_angle(blended_lower);
                local_angles.insert(fl.upper_bone_id.clone(), final_upper);
                local_angles.insert(fl.lower_bone_id.clone(), final_lower);
                // 若绑定了脚掌骨骼，自动解算“着地平贴 + 离地蹬脚尖滚转（Heel-Flat-Toe Roll）”
                if let Some(foot_id) = fl.foot_bone_id.as_deref() {
                    if let Some(foot_def) = self.bones.iter().find(|b| b.id == foot_id) {
                        let shin_world = parent_world_angle + final_upper + final_lower;
                        let span_len = (span.end_frame - span.start_frame).max(1.0);
                        let prog = ((frame - span.start_frame) / span_len).clamp(0.0, 1.2);
                        // 前 15% 脚跟轻触微抬 -> 中段 15%..78% 脚掌完全平贴地面 -> 末段 78%..100%+ 脚尖蹬地滚转
                        let roll_offset = if prog < 0.15 {
                            -10.0 * (1.0 - prog / 0.15)
                        } else if prog <= 0.78 {
                            0.0
                        } else {
                            let t = ((prog - 0.78) / 0.28).clamp(0.0, 1.0);
                            fl.toe_roll_deg * t
                        };
                        let target_foot_world = fl.ground_world_angle_deg + roll_offset;
                        let target_foot_local = target_foot_world - shin_world;
                        let orig_foot_local = local_angles.get(foot_id).copied().unwrap_or(0.0);
                        let blended_foot = orig_foot_local
                            + shortest_angle_delta_deg(orig_foot_local, target_foot_local) * w;
                        local_angles.insert(foot_id.to_owned(), foot_def.clamp_local_angle(blended_foot));
                    }
                }
                solved = self.solve_fk(&local_angles, Some(frame), xform_ref);
            }
        }

        solved
    }

    fn solve_fk(
        &self,
        local_angles: &BTreeMap<String, f32>,
        frame: Option<f32>,
        xform_overrides: Option<&BTreeMap<String, (f32, f32, f32, f32)>>,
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
                    Some(f) => {
                        if let Some(ov) = xform_overrides.and_then(|m| m.get(&b.id)).copied() {
                            ov
                        } else {
                            (
                                b.offset_x.as_ref().map(|t| t.sample(f)).unwrap_or(0.0),
                                b.offset_y.as_ref().map(|t| t.sample(f)).unwrap_or(0.0),
                                b.scale_x.as_ref().map(|t| t.sample(f)).unwrap_or(1.0),
                                b.scale_y.as_ref().map(|t| t.sample(f)).unwrap_or(1.0),
                            )
                        }
                    }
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
            if !progress || solved.len() == self.bones.len() {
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
                weight: AnimTrack::constant(1.0),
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
                foot_bone_id: None,
                ground_world_angle_deg: 0.0,
                toe_roll_deg: 22.0,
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
                        ], extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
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

    #[test]
    fn anatomical_joint_limits_prevent_backward_knee_in_ik_and_foot_lock() {
        // Right-facing character: thigh points down (+90deg), shin bends backward (+0..+135deg)
        // Even if bend_dir = -1.0 is mistakenly set, min_angle_deg = Some(0.0) blocks flamingo knee!
        let rig = Rig2D {
            bones: vec![
                BoneDef {
                    id: "thigh".into(),
                    local_x: 100.0,
                    local_y: 100.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(90.0),
                    min_angle_deg: Some(30.0),
                    max_angle_deg: Some(150.0),
                    ..Default::default()
                },
                BoneDef {
                    id: "shin".into(),
                    parent: Some("thigh".into()),
                    local_x: 50.0,
                    local_y: 0.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(15.0),
                    min_angle_deg: Some(0.0),
                    max_angle_deg: Some(135.0),
                    ..Default::default()
                },
            ],
            ik_constraints: vec![TwoBoneIkConstraint {
                upper_bone_id: "thigh".into(),
                lower_bone_id: "shin".into(),
                target_x: AnimTrack::constant(100.0),
                target_y: AnimTrack::constant(165.0),
                bend_dir: -1.0, // Deliberately wrong backward bend!
                weight: AnimTrack::constant(1.0),
            }],
            ..Default::default()
        };
        let pose = rig.evaluate(0.0);
        let thigh = pose.get("thigh").unwrap();
        let shin = pose.get("shin").unwrap();
        let rel_knee = shortest_angle_delta_deg(thigh.world_angle_deg, shin.world_angle_deg);
        assert!(
            rel_knee >= -1e-3 && rel_knee <= 135.0 + 1e-3,
            "knee must NEVER bend backward (<0deg): rel_knee={rel_knee}"
        );
    }

    #[test]
    fn decoupled_pose_layers_drive_legs_and_arms_independently() {
        let mut pose_library = BTreeMap::new();
        pose_library.insert(
            "leg_a".into(),
            PoseSnapshot {
                bones: BTreeMap::from([("leg".into(), BonePose { angle_deg: Some(60.0), ..Default::default() })]),
                slots: BTreeMap::new(),
            },
        );
        pose_library.insert(
            "leg_b".into(),
            PoseSnapshot {
                bones: BTreeMap::from([("leg".into(), BonePose { angle_deg: Some(120.0), ..Default::default() })]),
                slots: BTreeMap::new(),
            },
        );
        pose_library.insert(
            "arm_wave".into(),
            PoseSnapshot {
                bones: BTreeMap::from([("arm".into(), BonePose { angle_deg: Some(-45.0), ..Default::default() })]),
                slots: BTreeMap::from([("head".into(), "smile".into())]),
            },
        );

        let rig = Rig2D {
            bones: vec![
                BoneDef { id: "leg".into(), length: 40.0, angle_deg: AnimTrack::constant(90.0), ..Default::default() },
                BoneDef { id: "arm".into(), length: 30.0, angle_deg: AnimTrack::constant(0.0), ..Default::default() },
                BoneDef { id: "head".into(), length: 20.0, angle_deg: AnimTrack::constant(0.0), ..Default::default() },
            ],
            pose_library,
            pose_layers: vec![
                PoseLayer {
                    name: "legs_cycle".into(),
                    loop_period: Some(10.0),
                    weight: 1.0,
                    additive: false,
                    cues: vec![
                        PoseCue { frame: 0.0, pose_name: "leg_a".into(), easing: Easing::Linear },
                        PoseCue { frame: 5.0, pose_name: "leg_b".into(), easing: Easing::Linear },
                    ],
                },
                PoseLayer {
                    name: "upper_acting".into(),
                    loop_period: None,
                    weight: 1.0,
                    additive: false,
                    cues: vec![
                        PoseCue { frame: 0.0, pose_name: "arm_wave".into(), easing: Easing::Linear },
                    ],
                },
            ],
            ..Default::default()
        };

        let p0 = rig.evaluate(0.0);
        let p5 = rig.evaluate(5.0);
        let p15 = rig.evaluate(15.0); // loop wraps: 15 % 10 == 5
        assert!((p0["leg"].world_angle_deg - 60.0).abs() < 0.2);
        assert!((p5["leg"].world_angle_deg - 120.0).abs() < 0.2);
        assert!((p15["leg"].world_angle_deg - 120.0).abs() < 0.2);
        assert!((p5["arm"].world_angle_deg - (-45.0)).abs() < 0.2);
        assert_eq!(rig.active_pose_slot("head", 5.0), Some("smile"));
    }

    #[test]
    fn two_bone_ik_weight_blends_smoothly_and_pose_mirrors() {
        let mut rig = Rig2D {
            bones: vec![
                BoneDef::new("upper", None, 0.0, 0.0, 100.0, AnimTrack::constant(0.0)),
                BoneDef::new("lower", Some("upper"), 100.0, 0.0, 100.0, AnimTrack::constant(0.0)),
            ],
            ik_constraints: vec![TwoBoneIkConstraint {
                upper_bone_id: "upper".into(),
                lower_bone_id: "lower".into(),
                target_x: AnimTrack::constant(0.0),
                target_y: AnimTrack::constant(140.0),
                bend_dir: 1.0,
                weight: AnimTrack::from_keyframes(
                    0.0,
                    vec![
                        crate::keyframe::Keyframe::new(0.0, 0.0, Easing::Linear),
                        crate::keyframe::Keyframe::new(10.0, 1.0, Easing::Linear),
                    ],
                ),
            }],
            ..Default::default()
        };
        let p_fk = rig.evaluate(0.0);
        let p_mid = rig.evaluate(5.0);
        let p_ik = rig.evaluate(10.0);
        // At frame 0 (weight=0), pure FK points along +X (end_x ~ 200, end_y ~ 0)
        assert!((p_fk["lower"].end_x - 200.0).abs() < 1e-2);
        // At frame 10 (weight=1), pure IK reaches (0, 140)
        assert!((p_ik["lower"].end_x - 0.0).abs() < 1.0);
        assert!((p_ik["lower"].end_y - 140.0).abs() < 1.0);
        // At frame 5 (weight=0.5), upper angle is strictly halfway between FK and IK
        let a_fk = p_fk["upper"].world_angle_deg;
        let a_mid = p_mid["upper"].world_angle_deg;
        let a_ik = p_ik["upper"].world_angle_deg;
        assert!(a_mid > a_fk + 5.0 && a_mid < a_ik - 5.0, "expected blended angle: fk={a_fk}, mid={a_mid}, ik={a_ik}");

        // PoseSnapshot mirror_lr & blend
        let mut pose_a = PoseSnapshot::default();
        pose_a.bones.insert("arm_l".into(), BonePose { angle_deg: Some(30.0), offset_x: Some(10.0), ..Default::default() });
        let mirrored = pose_a.mirror_lr();
        assert_eq!(mirrored.bones["arm_r"].angle_deg, Some(-30.0));
        assert_eq!(mirrored.bones["arm_r"].offset_x, Some(-10.0));
        let blended = pose_a.blend(&mirrored, 0.5);
        assert_eq!(blended.bones["arm_l"].angle_deg, Some(15.0));
        assert_eq!(blended.bones["arm_r"].angle_deg, Some(-15.0));
        let _ = &mut rig;
    }
}
