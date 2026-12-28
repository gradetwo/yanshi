//! SkelForm（纯 Rust + wgpu 开源 2D 骨骼动画编辑器）`armature.json` 导入桥接模块。
//!
//! 支持将 SkelForm 导出的 `armature.json`（骨骼层级、关键帧轨道、网格顶点与权重绑定）
//! 直接转换为偃师原生 `Rig2D` + `BoneAttachmentShape::TexturedMesh`，实现与开源专业骨骼工具链互通。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::keyframe::{AnimTrack, Easing, Keyframe};
use crate::mesh_skinning::SkinnedMeshData;
use crate::rig::{BoneAttachment, BoneAttachmentShape, BoneDef, Rig2D};

/// SkelForm 2D 向量。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SkfVec2 {
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
}

/// SkelForm 网格顶点（含位置与 UV）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SkfVertex {
    #[serde(default)]
    pub pos: SkfVec2,
    #[serde(default)]
    pub uv: SkfVec2,
}

/// SkelForm 单顶点权重绑定项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SkfBindVert {
    #[serde(default)]
    pub id: usize,
    #[serde(default)]
    pub weight: f32,
}

/// SkelForm 骨骼网格绑定组。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkfBind {
    #[serde(default)]
    pub bone_id: i32,
    #[serde(default)]
    pub verts: Vec<SkfBindVert>,
}

/// SkelForm 骨骼节点定义。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkfBone {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_neg_one")]
    pub parent_id: i32,
    #[serde(default)]
    pub pos: SkfVec2,
    /// SkelForm 内部旋转（弧度）。
    #[serde(default)]
    pub rot: f32,
    #[serde(default = "default_scale_vec")]
    pub scale: SkfVec2,
    #[serde(default)]
    pub zindex: i32,
    /// 关联的贴图名称（对应图集或外部 PNG 文件名）。
    #[serde(default)]
    pub tex: String,
    #[serde(default)]
    pub vertices: Vec<SkfVertex>,
    #[serde(default)]
    pub indices: Vec<u32>,
    #[serde(default)]
    pub binds: Vec<SkfBind>,
}

fn default_neg_one() -> i32 {
    -1
}

fn default_scale_vec() -> SkfVec2 {
    SkfVec2 { x: 1.0, y: 1.0 }
}

/// SkelForm 关键帧条目。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkfKeyframe {
    #[serde(default)]
    pub frame: i32,
    #[serde(default)]
    pub bone_id: i32,
    /// 如 `"Rotation"`, `"PositionX"`, `"PositionY"`, `"ScaleX"`, `"ScaleY"`。
    #[serde(default)]
    pub element: String,
    #[serde(default)]
    pub value: f32,
    #[serde(default)]
    pub start_handle: Option<SkfVec2>,
    #[serde(default)]
    pub end_handle: Option<SkfVec2>,
}

/// SkelForm 动画剪辑定义。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkfAnimation {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_skf_fps")]
    pub fps: i32,
    #[serde(default)]
    pub keyframes: Vec<SkfKeyframe>,
}

fn default_skf_fps() -> i32 {
    24
}

/// SkelForm `armature.json` 根结构。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkelFormArmature {
    #[serde(default)]
    pub bones: Vec<SkfBone>,
    #[serde(default)]
    pub animations: Vec<SkfAnimation>,
}

/// 将 SkelForm `armature.json` 文本解析并转换为偃师原生 `Rig2D`。
///
/// - `animation_name`：指定要导入的动画名；为 `None` 时默认取第一条动画（无动画则仅导入静态骨架）。
/// - `texture_resolver`：将 SkelForm 中的 `tex` 名称映射为本地 PNG 文件路径。
pub fn import_skelform_armature_json<F>(
    json_str: &str,
    animation_name: Option<&str>,
    mut texture_resolver: F,
) -> Result<Rig2D, serde_json::Error>
where
    F: FnMut(&str) -> Option<String>,
{
    let arm: SkelFormArmature = serde_json::from_str(json_str)?;
    Ok(convert_skelform_armature(&arm, animation_name, &mut texture_resolver))
}

/// 将已解析的 `SkelFormArmature` 转换为偃师 `Rig2D`。
pub fn convert_skelform_armature<F>(
    arm: &SkelFormArmature,
    animation_name: Option<&str>,
    texture_resolver: &mut F,
) -> Rig2D
where
    F: FnMut(&str) -> Option<String>,
{
    let id_map: BTreeMap<i32, String> = arm
        .bones
        .iter()
        .map(|b| {
            let label = if b.name.trim().is_empty() {
                format!("skf_bone_{}", b.id)
            } else {
                format!("{}_{}", b.name.trim(), b.id)
            };
            (b.id, label)
        })
        .collect();

    // 预计算每个骨骼的长度（若存在子骨骼，取到首个子骨骼的距离，否则默认 24px）
    let mut bone_lengths: BTreeMap<i32, f32> = BTreeMap::new();
    for b in &arm.bones {
        if b.parent_id >= 0 {
            let dist = (b.pos.x * b.pos.x + b.pos.y * b.pos.y).sqrt();
            if dist > 1.0 {
                bone_lengths.entry(b.parent_id).or_insert(dist);
            }
        }
    }

    let selected_anim = animation_name
        .and_then(|name| arm.animations.iter().find(|a| a.name == name))
        .or_else(|| arm.animations.first());

    let mut rot_kfs: BTreeMap<i32, Vec<Keyframe<f32>>> = BTreeMap::new();
    let mut ox_kfs: BTreeMap<i32, Vec<Keyframe<f32>>> = BTreeMap::new();
    let mut oy_kfs: BTreeMap<i32, Vec<Keyframe<f32>>> = BTreeMap::new();
    let mut sx_kfs: BTreeMap<i32, Vec<Keyframe<f32>>> = BTreeMap::new();
    let mut sy_kfs: BTreeMap<i32, Vec<Keyframe<f32>>> = BTreeMap::new();

    if let Some(anim) = selected_anim {
        for kf in &anim.keyframes {
            let easing = match (kf.start_handle, kf.end_handle) {
                (Some(h1), Some(h2)) => Easing::CubicBezier {
                    x1: h1.x.clamp(0.0, 1.0),
                    y1: h1.y,
                    x2: h2.x.clamp(0.0, 1.0),
                    y2: h2.y,
                },
                _ => Easing::Linear,
            };
            let f = kf.frame as f32;
            match kf.element.as_str() {
                "Rotation" => {
                    rot_kfs.entry(kf.bone_id).or_default().push(Keyframe {
                        frame: f,
                        value: kf.value.to_degrees(),
                        easing,
                    });
                }
                "PositionX" => {
                    ox_kfs.entry(kf.bone_id).or_default().push(Keyframe {
                        frame: f,
                        value: kf.value,
                        easing,
                    });
                }
                "PositionY" => {
                    oy_kfs.entry(kf.bone_id).or_default().push(Keyframe {
                        frame: f,
                        value: kf.value,
                        easing,
                    });
                }
                "ScaleX" => {
                    sx_kfs.entry(kf.bone_id).or_default().push(Keyframe {
                        frame: f,
                        value: kf.value,
                        easing,
                    });
                }
                "ScaleY" => {
                    sy_kfs.entry(kf.bone_id).or_default().push(Keyframe {
                        frame: f,
                        value: kf.value,
                        easing,
                    });
                }
                _ => {}
            }
        }
    }

    let mut bones = Vec::with_capacity(arm.bones.len());
    let mut attachments = Vec::new();

    for b in &arm.bones {
        let bone_str_id = id_map
            .get(&b.id)
            .cloned()
            .unwrap_or_else(|| format!("skf_bone_{}", b.id));
        let parent = if b.parent_id >= 0 {
            id_map.get(&b.parent_id).cloned()
        } else {
            None
        };
        let rest_deg = b.rot.to_degrees();
        let angle_track = match rot_kfs.remove(&b.id) {
            Some(kfs) if !kfs.is_empty() => AnimTrack::from_keyframes(rest_deg, kfs),
            _ => AnimTrack::constant(rest_deg),
        };
        let offset_x = ox_kfs
            .remove(&b.id)
            .filter(|k| !k.is_empty())
            .map(|k| AnimTrack::from_keyframes(0.0, k));
        let offset_y = oy_kfs
            .remove(&b.id)
            .filter(|k| !k.is_empty())
            .map(|k| AnimTrack::from_keyframes(0.0, k));
        let scale_x = sx_kfs
            .remove(&b.id)
            .filter(|k| !k.is_empty())
            .map(|k| AnimTrack::from_keyframes(b.scale.x, k))
            .or_else(|| {
                if (b.scale.x - 1.0).abs() > 1e-4 {
                    Some(AnimTrack::constant(b.scale.x))
                } else {
                    None
                }
            });
        let scale_y = sy_kfs
            .remove(&b.id)
            .filter(|k| !k.is_empty())
            .map(|k| AnimTrack::from_keyframes(b.scale.y, k))
            .or_else(|| {
                if (b.scale.y - 1.0).abs() > 1e-4 {
                    Some(AnimTrack::constant(b.scale.y))
                } else {
                    None
                }
            });

        bones.push(BoneDef {
            id: bone_str_id.clone(),
            parent,
            local_x: b.pos.x,
            local_y: b.pos.y,
            length: bone_lengths.get(&b.id).copied().unwrap_or(24.0),
            angle_deg: angle_track,
            rest_angle_deg: Some(rest_deg),
            offset_x,
            offset_y,
            scale_x,
            scale_y,
            min_angle_deg: None,
            max_angle_deg: None,
            spring: None,
        });

        if !b.tex.trim().is_empty() {
            if let Some(file_path) = texture_resolver(&b.tex) {
                if !b.vertices.is_empty() && b.indices.len() >= 3 {
                    let vertices: Vec<[f32; 2]> =
                        b.vertices.iter().map(|v| [v.pos.x, v.pos.y]).collect();
                    let uvs: Vec<[f32; 2]> =
                        b.vertices.iter().map(|v| [v.uv.x, v.uv.y]).collect();
                    let indices: Vec<[u32; 3]> = b
                        .indices
                        .chunks_exact(3)
                        .map(|tri| [tri[0], tri[1], tri[2]])
                        .collect();

                    let mut weights: Vec<Vec<(String, f32)>> = vec![Vec::new(); vertices.len()];
                    let mut bound_bones: Vec<String> = Vec::new();
                    for bind in &b.binds {
                        if let Some(target_id) = id_map.get(&bind.bone_id) {
                            if !bound_bones.contains(target_id) {
                                bound_bones.push(target_id.clone());
                            }
                            for bv in &bind.verts {
                                if let Some(slot) = weights.get_mut(bv.id) {
                                    slot.push((target_id.clone(), bv.weight));
                                }
                            }
                        }
                    }

                    attachments.push(BoneAttachment {
                        bone_id: bone_str_id.clone(),
                        z_order: b.zindex,
            z_order_track: None,
                        visual: BoneAttachmentShape::TexturedMesh {
                            file_path: Some(file_path),
                            rgba_b64: None,
                            width: 0,
                            height: 0,
                            bone_ids: bound_bones,
                            x: 0.0,
                            y: 0.0,
                            scale_x: 1.0,
                            scale_y: 1.0,
                            grid_cols: 12,
                            grid_rows: 12,
                            weight_falloff: 2.5,
                            max_influences: 4,
                            custom_mesh: Some(SkinnedMeshData {
                                vertices,
                                uvs,
                                indices,
                                weights,
                            }),
                            preserve_volume: true,
                            frame_texture_paths: Vec::new(),
                        },
                    });
                } else {
                    attachments.push(BoneAttachment {
                        bone_id: bone_str_id.clone(),
                        z_order: b.zindex,
            z_order_track: None,
                        visual: BoneAttachmentShape::Sprite {
                            file_path: Some(file_path),
                            rgba_b64: None,
                            width: 0,
                            height: 0,
                            offset_x: 0.0,
                            offset_y: 0.0,
                            scale_x: 1.0,
                            scale_y: 1.0,
                            anchor_x: 0.5,
                            anchor_y: 0.5,
                            rot_offset_deg: 0.0,
                        },
                    });
                }
            }
        }
    }

    Rig2D {
        bones,
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        attachments,
        pose_library: BTreeMap::new(),
        pose_layers: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_skelform_armature_with_mesh_weights_and_keyframes() {
        let sample = r#"{
            "bones": [
                {
                    "id": 0,
                    "name": "root",
                    "parent_id": -1,
                    "pos": { "x": 100.0, "y": 120.0 },
                    "rot": 0.0,
                    "scale": { "x": 1.0, "y": 1.0 },
                    "zindex": 1,
                    "tex": "body.png",
                    "vertices": [
                        { "pos": { "x": 90.0, "y": 110.0 }, "uv": { "x": 0.0, "y": 0.0 } },
                        { "pos": { "x": 150.0, "y": 110.0 }, "uv": { "x": 1.0, "y": 0.0 } },
                        { "pos": { "x": 150.0, "y": 140.0 }, "uv": { "x": 1.0, "y": 1.0 } }
                    ],
                    "indices": [0, 1, 2],
                    "binds": [
                        { "bone_id": 0, "verts": [{ "id": 0, "weight": 1.0 }, { "id": 1, "weight": 0.5 }] },
                        { "bone_id": 1, "verts": [{ "id": 1, "weight": 0.5 }, { "id": 2, "weight": 1.0 }] }
                    ]
                },
                {
                    "id": 1,
                    "name": "tip",
                    "parent_id": 0,
                    "pos": { "x": 40.0, "y": 0.0 },
                    "rot": 0.0,
                    "scale": { "x": 1.0, "y": 1.0 }
                }
            ],
            "animations": [
                {
                    "name": "wave",
                    "fps": 24,
                    "keyframes": [
                        { "frame": 0, "bone_id": 1, "element": "Rotation", "value": 0.0 },
                        { "frame": 12, "bone_id": 1, "element": "Rotation", "value": 1.5707963 }
                    ]
                }
            ]
        }"#;

        let rig = import_skelform_armature_json(sample, Some("wave"), |tex| {
            Some(format!("/tmp/{tex}"))
        })
        .expect("parse skelform json");

        assert_eq!(rig.bones.len(), 2);
        assert_eq!(rig.attachments.len(), 1);
        let pose12 = rig.evaluate(12.0);
        let tip = pose12.get("tip_1").expect("tip bone solved");
        assert!((tip.world_angle_deg - 90.0).abs() < 0.2);
    }
}
