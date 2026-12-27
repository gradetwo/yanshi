//! Spine JSON（v3.8 & v4.x 通用）2D 骨骼、网格权重、IK 与动画轨道导入器。
//!
//! 直接复用工业界最通用的 Spine JSON（以及 DragonBones 导出的 Spine JSON）角色绑定与动作数据，
//! 自动完成坐标系转换（Spine Y-up / 逆时针正角 → 偃师 Y-down / 顺时针正角），并转换为原生
//! `Rig2D`（含 `BoneDef`、`TwoBoneIkConstraint`、`Sprite`、`SlotSprite` 与带 DQS 体积保持的 `TexturedMesh`）。

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::keyframe::{AnimTrack, Easing, Keyframe};
use crate::mesh_skinning::SkinnedMeshData;
use crate::rig::{
    BoneAttachment, BoneAttachmentShape, BoneDef, Rig2D, TwoBoneIkConstraint,
};

#[derive(Debug, Clone, Deserialize)]
struct SpineBoneJson {
    name: String,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    length: f32,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    #[serde(default)]
    rotation: f32,
    #[serde(default = "default_one")]
    #[serde(rename = "scaleX")]
    scale_x: f32,
    #[serde(default = "default_one")]
    #[serde(rename = "scaleY")]
    scale_y: f32,
}

#[derive(Debug, Clone, Deserialize)]
struct SpineSlotJson {
    name: String,
    bone: String,
    #[serde(default)]
    attachment: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct SpineIkJson {
    #[serde(default)]
    bones: Vec<String>,
    #[serde(default)]
    target: String,
    #[serde(default = "default_true")]
    #[serde(rename = "bendPositive")]
    bend_positive: bool,
    #[serde(default = "default_one")]
    mix: f32,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct SpineSkeletonJson {
    #[serde(default)]
    spine: String,
}

#[derive(Debug, Clone, Deserialize)]
struct SpineRootJson {
    #[serde(default)]
    skeleton: SpineSkeletonJson,
    #[serde(default)]
    bones: Vec<SpineBoneJson>,
    #[serde(default)]
    slots: Vec<SpineSlotJson>,
    #[serde(default)]
    ik: Vec<SpineIkJson>,
    #[serde(default)]
    skins: Value,
    #[serde(default)]
    animations: BTreeMap<String, Value>,
}

fn default_one() -> f32 {
    1.0
}
fn default_true() -> bool {
    true
}

/// 列出 Spine JSON 中包含的所有动画名称。
pub fn list_spine_animations(json_str: &str) -> Result<Vec<String>, String> {
    let root: SpineRootJson =
        serde_json::from_str(json_str).map_err(|e| format!("parse Spine JSON failed: {e}"))?;
    Ok(root.animations.keys().cloned().collect())
}

/// 将标准 Spine JSON（兼容 v3.8 与 v4.x）直接导入为偃师原生 `Rig2D`。
///
/// - `json_str`：Spine `.json` 全文；
/// - `images_dir`：切图所在目录（用于将附件名解析为 `images_dir/<name>.png`）；
/// - `animation_name`：要提取的动画名（`None` 时自动取第一个动画，无动画时导入静息姿态）；
/// - `fps`：目标动画帧率（默认 `24.0`，自动将 Spine 秒级关键帧映射到帧号）；
/// - `origin_x` / `origin_y`：骨架在画布中的放置原点坐标。
pub fn import_spine_json(
    json_str: &str,
    images_dir: &str,
    animation_name: Option<&str>,
    fps: f32,
    origin_x: f32,
    origin_y: f32,
) -> Result<Rig2D, String> {
    import_spine_json_scaled(json_str, images_dir, animation_name, fps, origin_x, origin_y, 1.0)
}

/// 同 `import_spine_json`，支持在烘焙 IK 目标与绑定网格之前应用全局缩放 `scale`。
pub fn import_spine_json_scaled(
    json_str: &str,
    images_dir: &str,
    animation_name: Option<&str>,
    fps: f32,
    origin_x: f32,
    origin_y: f32,
    scale: f32,
) -> Result<Rig2D, String> {
    let root: SpineRootJson =
        serde_json::from_str(json_str).map_err(|e| format!("parse Spine JSON failed: {e}"))?;
    let is_spine4 = root.skeleton.spine.starts_with('4');

    if root.bones.is_empty() {
        return Err("Spine JSON contains no bones".into());
    }

    let fps = fps.max(1.0);
    let anim_val: Option<&Value> = match animation_name {
        Some(name) => root.animations.get(name),
        None => root.animations.values().next(),
    };

    // 1) 解析骨骼与动画轨道（rotate / translate / scale）
    let mut bones = Vec::with_capacity(root.bones.len());
    let mut bone_idx_to_name: Vec<String> = Vec::with_capacity(root.bones.len());

    for (idx, sb) in root.bones.iter().enumerate() {
        bone_idx_to_name.push(sb.name.clone());
        let is_root = sb.parent.is_none();
        let local_x = if is_root { origin_x + sb.x } else { sb.x };
        let local_y = if is_root { origin_y - sb.y } else { -sb.y };
        let rest_angle = -sb.rotation;

        let mut angle_track = AnimTrack::constant(rest_angle);
        let mut ox_track: Option<AnimTrack<f32>> = None;
        let mut oy_track: Option<AnimTrack<f32>> = None;
        let base_sx = if is_root { sb.scale_x * scale } else { sb.scale_x };
        let base_sy = if is_root { sb.scale_y * scale } else { sb.scale_y };
        let mut sx_track: Option<AnimTrack<f32>> = if (base_sx - 1.0).abs() > 1e-4 {
            Some(AnimTrack::constant(base_sx))
        } else {
            None
        };
        let mut sy_track: Option<AnimTrack<f32>> = if (base_sy - 1.0).abs() > 1e-4 {
            Some(AnimTrack::constant(base_sy))
        } else {
            None
        };

        if let Some(bone_anim) = anim_val
            .and_then(|a| a.get("bones"))
            .and_then(|b| b.get(&sb.name))
        {
            // Rotate timeline (with Spine 4.x unnormalized Bezier -> normalized CubicBezier conversion)
            if let Some(rot_arr) = bone_anim.get("rotate").and_then(|v| v.as_array()) {
                let mut kfs = Vec::with_capacity(rot_arr.len());
                for (ki, kf) in rot_arr.iter().enumerate() {
                    let t0 = kf.get("time").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let v0 = kf
                        .get("value")
                        .or_else(|| kf.get("angle"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as f32;
                    let easing = if let Some(next) = rot_arr.get(ki + 1) {
                        let t1 = next.get("time").and_then(|v| v.as_f64()).unwrap_or(t0 as f64) as f32;
                        let v1 = next
                            .get("value")
                            .or_else(|| next.get("angle"))
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0) as f32;
                        parse_spine_curve_component(kf, is_spine4, 0, t0, v0, t1, v1)
                    } else {
                        Easing::Linear
                    };
                    kfs.push(Keyframe {
                        frame: t0 * fps,
                        value: rest_angle - v0,
                        easing,
                    });
                }
                if !kfs.is_empty() {
                    angle_track = AnimTrack::from_keyframes(rest_angle, kfs);
                }
            }

            // Translate timeline
            if let Some(tr_arr) = bone_anim.get("translate").and_then(|v| v.as_array()) {
                let mut kfs_x = Vec::with_capacity(tr_arr.len());
                let mut kfs_y = Vec::with_capacity(tr_arr.len());
                for (ki, kf) in tr_arr.iter().enumerate() {
                    let t0 = kf.get("time").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let dx0 = kf.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let dy0 = kf.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let (ex, ey) = if let Some(next) = tr_arr.get(ki + 1) {
                        let t1 = next.get("time").and_then(|v| v.as_f64()).unwrap_or(t0 as f64) as f32;
                        let dx1 = next.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                        let dy1 = next.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                        (
                            parse_spine_curve_component(kf, is_spine4, 0, t0, dx0, t1, dx1),
                            parse_spine_curve_component(kf, is_spine4, 1, t0, dy0, t1, dy1),
                        )
                    } else {
                        (Easing::Linear, Easing::Linear)
                    };
                    kfs_x.push(Keyframe { frame: t0 * fps, value: dx0, easing: ex });
                    kfs_y.push(Keyframe { frame: t0 * fps, value: -dy0, easing: ey });
                }
                if !kfs_x.is_empty() {
                    ox_track = Some(AnimTrack::from_keyframes(0.0, kfs_x));
                    oy_track = Some(AnimTrack::from_keyframes(0.0, kfs_y));
                }
            }

            // Scale timeline
            if let Some(sc_arr) = bone_anim.get("scale").and_then(|v| v.as_array()) {
                let mut kfs_sx = Vec::with_capacity(sc_arr.len());
                let mut kfs_sy = Vec::with_capacity(sc_arr.len());
                for (ki, kf) in sc_arr.iter().enumerate() {
                    let t0 = kf.get("time").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let sx0 = kf.get("x").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                    let sy0 = kf.get("y").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                    let (ex, ey) = if let Some(next) = sc_arr.get(ki + 1) {
                        let t1 = next.get("time").and_then(|v| v.as_f64()).unwrap_or(t0 as f64) as f32;
                        let sx1 = next.get("x").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                        let sy1 = next.get("y").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                        (
                            parse_spine_curve_component(kf, is_spine4, 0, t0, sx0, t1, sx1),
                            parse_spine_curve_component(kf, is_spine4, 1, t0, sy0, t1, sy1),
                        )
                    } else {
                        (Easing::Linear, Easing::Linear)
                    };
                    kfs_sx.push(Keyframe { frame: t0 * fps, value: base_sx * sx0, easing: ex });
                    kfs_sy.push(Keyframe { frame: t0 * fps, value: base_sy * sy0, easing: ey });
                }
                if !kfs_sx.is_empty() {
                    sx_track = Some(AnimTrack::from_keyframes(base_sx, kfs_sx));
                    sy_track = Some(AnimTrack::from_keyframes(base_sy, kfs_sy));
                }
            }
        }

        let _ = idx;
        bones.push(BoneDef {
            id: sb.name.clone(),
            parent: sb.parent.clone(),
            local_x,
            local_y,
            length: sb.length.max(1.0),
            angle_deg: angle_track,
            rest_angle_deg: Some(rest_angle),
            offset_x: ox_track,
            offset_y: oy_track,
            scale_x: sx_track,
            scale_y: sy_track,
            ..Default::default()
        });
    }

    // 2) 临时构建静息骨架，供 Mesh 顶点从骨骼局部坐标变换到世界绑定姿态坐标
    let bind_rig = Rig2D {
        bones: bones.clone(),
        ..Default::default()
    };
    let bind_pose = bind_rig.evaluate_bind_pose();

    // 3) 解析 2-Bone IK 约束：逐帧采样目标骨骼的完整 FK 世界坐标（正确继承父级目标链如 front-foot-target -> front-leg-target）
    let mut anim_end_frame = 0.0f32;
    for b in &bones {
        for kf in &b.angle_deg.keyframes {
            anim_end_frame = anim_end_frame.max(kf.frame);
        }
        for opt in [&b.offset_x, &b.offset_y, &b.scale_x, &b.scale_y] {
            if let Some(t) = opt {
                for kf in &t.keyframes {
                    anim_end_frame = anim_end_frame.max(kf.frame);
                }
            }
        }
    }
    let sample_steps = anim_end_frame.ceil().max(0.0) as usize;
    let mut ik_constraints = Vec::new();
    for ik in &root.ik {
        if ik.bones.len() == 2 && ik.mix > 0.01 {
            if bind_pose.contains_key(&ik.target) {
                let mut kfs_x = Vec::with_capacity(sample_steps + 1);
                let mut kfs_y = Vec::with_capacity(sample_steps + 1);
                for step in 0..=sample_steps {
                    let f = step as f32;
                    let solved = bind_rig.evaluate(f);
                    if let Some(tb) = solved.get(&ik.target) {
                        kfs_x.push(Keyframe {
                            frame: f,
                            value: tb.start_x,
                            easing: Easing::Linear,
                        });
                        kfs_y.push(Keyframe {
                            frame: f,
                            value: tb.start_y,
                            easing: Easing::Linear,
                        });
                    }
                }
                let def_x = kfs_x.first().map(|k| k.value).unwrap_or(origin_x);
                let def_y = kfs_y.first().map(|k| k.value).unwrap_or(origin_y);
                ik_constraints.push(TwoBoneIkConstraint {
                    upper_bone_id: ik.bones[0].clone(),
                    lower_bone_id: ik.bones[1].clone(),
                    target_x: AnimTrack::from_keyframes(def_x, kfs_x),
                    target_y: AnimTrack::from_keyframes(def_y, kfs_y),
                    // Spine Y-up bendPositive=true corresponds to negative clockwise angle in Y-down
                    bend_dir: if ik.bend_positive { -1.0 } else { 1.0 },
                });
            }
        }
    }

    // 4) 解析皮肤附件（兼容 Spine 3.8 Map 格式与 Spine 4.x Array 格式）
    let skin_slots = extract_default_skin_slots(&root.skins);
    let mut attachments = Vec::new();

    for (z_idx, slot) in root.slots.iter().enumerate() {
        let z_order = z_idx as i32;
        let slot_att_map = skin_slots.get(&slot.name);

        // 检查该槽位在动画中是否有切图关键帧（SlotSprite）
        let slot_cues: Vec<(f32, String)> = anim_val
            .and_then(|a| a.get("slots"))
            .and_then(|s| s.get(&slot.name))
            .and_then(|s| s.get("attachment"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|kf| {
                        let t = kf.get("time").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                        let name = kf.get("name").and_then(|v| v.as_str())?;
                        Some((t * fps, name.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();

        // If the slot timeline switches to a single constant mesh attachment (e.g. Spineboy run's mouth-grind),
        // render it directly as that mesh so its weighted vertices and face alignment are preserved!
        let override_single_att: Option<&str> = if slot_cues.len() == 1 && slot_cues[0].0 <= 1e-3 {
            let cname = slot_cues[0].1.as_str();
            let is_mesh = slot_att_map
                .and_then(|m| m.get(cname))
                .and_then(|v| v.get("type"))
                .and_then(|v| v.as_str())
                .map(|t| t == "mesh" || t == "weightedmesh")
                .unwrap_or(false);
            if is_mesh { Some(cname) } else { None }
        } else {
            None
        };

        if !slot_cues.is_empty() && override_single_att.is_none() {
            let mut slot_paths = BTreeMap::new();
            if let Some(map) = slot_att_map {
                for (att_name, att_val) in map {
                    let img_name = att_val
                        .get("path")
                        .and_then(|v| v.as_str())
                        .unwrap_or(att_name.as_str());
                    slot_paths.insert(att_name.clone(), resolve_image_path(images_dir, img_name));
                }
            }
            for (_, cname) in &slot_cues {
                slot_paths
                    .entry(cname.clone())
                    .or_insert_with(|| resolve_image_path(images_dir, cname));
            }
            attachments.push(BoneAttachment {
                bone_id: slot.bone.clone(),
                z_order,
                z_order_track: None,
                visual: BoneAttachmentShape::SlotSprite {
                    slots: slot_paths,
                    cues: slot_cues,
                    default_slot: slot.attachment.clone(),
                    offset_x: slot
                        .attachment
                        .as_deref()
                        .and_then(|n| slot_att_map.and_then(|m| m.get(n)))
                        .and_then(|v| v.get("x"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as f32,
                    offset_y: -(slot
                        .attachment
                        .as_deref()
                        .and_then(|n| slot_att_map.and_then(|m| m.get(n)))
                        .and_then(|v| v.get("y"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as f32),
                    scale_x: slot
                        .attachment
                        .as_deref()
                        .and_then(|n| slot_att_map.and_then(|m| m.get(n)))
                        .and_then(|v| v.get("scaleX"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(1.0) as f32,
                    scale_y: slot
                        .attachment
                        .as_deref()
                        .and_then(|n| slot_att_map.and_then(|m| m.get(n)))
                        .and_then(|v| v.get("scaleY"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(1.0) as f32,
                    anchor_x: 0.5,
                    anchor_y: 0.5,
                    rot_offset_deg: -(slot
                        .attachment
                        .as_deref()
                        .and_then(|n| slot_att_map.and_then(|m| m.get(n)))
                        .and_then(|v| v.get("rotation"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as f32),
                },
            });
            continue;
        }

        let Some(att_name) = override_single_att.or(slot.attachment.as_deref()) else {
            continue;
        };
        let att_val = slot_att_map.and_then(|m| m.get(att_name));
        let att_type = att_val
            .and_then(|v| v.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("region");
        let img_name = att_val
            .and_then(|v| v.get("path"))
            .and_then(|v| v.as_str())
            .unwrap_or(att_name);
        let file_path = resolve_image_path(images_dir, img_name);

        if (att_type == "mesh" || att_type == "weightedmesh") && att_val.is_some() {
            if let Some(mesh_att) = build_spine_mesh_attachment(
                att_val.unwrap(),
                &slot.bone,
                &bone_idx_to_name,
                &bind_pose,
                file_path.clone(),
                z_order,
            ) {
                attachments.push(mesh_att);
                continue;
            }
        }

        // 标准 Region 贴图附件
        let ox = att_val.and_then(|v| v.get("x")).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        let oy = -(att_val.and_then(|v| v.get("y")).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32);
        let sx = att_val.and_then(|v| v.get("scaleX")).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
        let sy = att_val.and_then(|v| v.get("scaleY")).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
        let rot = -(att_val.and_then(|v| v.get("rotation")).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32);

        attachments.push(BoneAttachment {
            bone_id: slot.bone.clone(),
            z_order,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(file_path),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: ox,
                offset_y: oy,
                scale_x: sx,
                scale_y: sy,
                anchor_x: 0.5,
                anchor_y: 0.5,
                rot_offset_deg: rot,
            },
        });
    }

    Ok(Rig2D {
        bones,
        ik_constraints,
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        attachments,
        pose_library: BTreeMap::new(),
        pose_layers: Vec::new(),
    })
}

fn parse_spine_curve_component(
    kf: &Value,
    is_spine4: bool,
    comp_idx: usize,
    t0: f32,
    v0: f32,
    t1: f32,
    v1: f32,
) -> Easing {
    match kf.get("curve") {
        Some(Value::String(s)) if s == "stepped" => Easing::Step,
        Some(Value::Array(arr)) => {
            let base = if is_spine4 && arr.len() >= (comp_idx + 1) * 4 {
                comp_idx * 4
            } else {
                0
            };
            if arr.len() < base + 4 {
                return Easing::Linear;
            }
            let c0 = arr[base].as_f64().unwrap_or(0.25) as f32;
            let c1 = arr[base + 1].as_f64().unwrap_or(0.1) as f32;
            let c2 = arr[base + 2].as_f64().unwrap_or(0.75) as f32;
            let c3 = arr[base + 3].as_f64().unwrap_or(0.9) as f32;
            if is_spine4 {
                let dt = t1 - t0;
                let dv = v1 - v0;
                if dt.abs() < 1e-5 || dv.abs() < 1e-4 {
                    return Easing::Linear;
                }
                let x1 = ((c0 - t0) / dt).clamp(0.0, 1.0);
                let y1 = ((c1 - v0) / dv).clamp(-1.5, 2.5);
                let x2 = ((c2 - t0) / dt).clamp(0.0, 1.0);
                let y2 = ((c3 - v0) / dv).clamp(-1.5, 2.5);
                Easing::CubicBezier { x1, y1, x2, y2 }
            } else {
                Easing::CubicBezier {
                    x1: c0.clamp(0.0, 1.0),
                    y1: c1,
                    x2: c2.clamp(0.0, 1.0),
                    y2: c3,
                }
            }
        }
        _ => Easing::Linear,
    }
}

fn resolve_image_path(images_dir: &str, name: &str) -> String {
    let fname = if name.ends_with(".png") || name.ends_with(".jpg") || name.ends_with(".webp") {
        name.to_owned()
    } else {
        format!("{name}.png")
    };
    if images_dir.is_empty() {
        fname
    } else {
        Path::new(images_dir).join(fname).to_string_lossy().into_owned()
    }
}

fn extract_default_skin_slots(skins: &Value) -> BTreeMap<String, BTreeMap<String, Value>> {
    let mut out: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    match skins {
        // Spine 3.8 format: { "default": { "slot_name": { "att_name": { ... } } } }
        Value::Object(map) => {
            let chosen = map.get("default").or_else(|| map.values().next());
            if let Some(Value::Object(slots_obj)) = chosen {
                for (slot_name, atts) in slots_obj {
                    if let Value::Object(att_map) = atts {
                        let inner = att_map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                        out.insert(slot_name.clone(), inner);
                    }
                }
            }
        }
        // Spine 4.x format: [ { "name": "default", "attachments": { "slot_name": { "att_name": { ... } } } } ]
        Value::Array(arr) => {
            let chosen = arr
                .iter()
                .find(|s| s.get("name").and_then(|n| n.as_str()) == Some("default"))
                .or_else(|| arr.first());
            if let Some(Value::Object(slots_obj)) = chosen.and_then(|s| s.get("attachments")) {
                for (slot_name, atts) in slots_obj {
                    if let Value::Object(att_map) = atts {
                        let inner = att_map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                        out.insert(slot_name.clone(), inner);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn build_spine_mesh_attachment(
    att_val: &Value,
    slot_bone: &str,
    bone_names: &[String],
    bind_pose: &BTreeMap<String, crate::rig::SolvedBone>,
    file_path: String,
    z_order: i32,
) -> Option<BoneAttachment> {
    let uvs_flat: Vec<f32> = att_val
        .get("uvs")?
        .as_array()?
        .iter()
        .filter_map(|v| v.as_f64().map(|x| x as f32))
        .collect();
    let tris_flat: Vec<u32> = att_val
        .get("triangles")?
        .as_array()?
        .iter()
        .filter_map(|v| v.as_u64().map(|x| x as u32))
        .collect();
    let verts_flat: Vec<f32> = att_val
        .get("vertices")?
        .as_array()?
        .iter()
        .filter_map(|v| v.as_f64().map(|x| x as f32))
        .collect();

    let v_count = uvs_flat.len() / 2;
    if v_count < 3 || tris_flat.len() < 3 {
        return None;
    }

    let uvs: Vec<[f32; 2]> = (0..v_count)
        .map(|i| [uvs_flat[i * 2], uvs_flat[i * 2 + 1]])
        .collect();
    let indices: Vec<[u32; 3]> = tris_flat
        .chunks_exact(3)
        .map(|c| [c[0], c[1], c[2]])
        .collect();

    let mut vertices = Vec::with_capacity(v_count);
    let mut weights: Vec<Vec<(String, f32)>> = Vec::with_capacity(v_count);
    let mut bound_bones: Vec<String> = Vec::new();

    if verts_flat.len() == v_count * 2 {
        // 非加权网格：顶点在 slot_bone 局部坐标下
        let bone_aff = bind_pose
            .get(slot_bone)
            .map(|b| b.world_affine)
            .unwrap_or_default();
        for i in 0..v_count {
            let (wx, wy) = bone_aff.transform_point(verts_flat[i * 2], -verts_flat[i * 2 + 1]);
            vertices.push([wx, wy]);
            weights.push(vec![(slot_bone.to_owned(), 1.0)]);
        }
        bound_bones.push(slot_bone.to_owned());
    } else {
        // Spine 标准加权网格格式：[bone_count, bone_idx, bx, by, weight, ...]
        let mut cursor = 0usize;
        for _ in 0..v_count {
            if cursor >= verts_flat.len() {
                break;
            }
            let bcount = verts_flat[cursor].round().max(0.0) as usize;
            cursor += 1;
            let mut wx = 0.0f32;
            let mut wy = 0.0f32;
            let mut vw = Vec::with_capacity(bcount);
            for _ in 0..bcount {
                if cursor + 3 >= verts_flat.len() {
                    break;
                }
                let b_idx = verts_flat[cursor].round().max(0.0) as usize;
                let lx = verts_flat[cursor + 1];
                let ly = -verts_flat[cursor + 2];
                let w = verts_flat[cursor + 3];
                cursor += 4;
                if let Some(bname) = bone_names.get(b_idx) {
                    if let Some(bp) = bind_pose.get(bname) {
                        let (px, py) = bp.world_affine.transform_point(lx, ly);
                        wx += px * w;
                        wy += py * w;
                    }
                    if !bound_bones.contains(bname) {
                        bound_bones.push(bname.clone());
                    }
                    vw.push((bname.clone(), w));
                }
            }
            vertices.push([wx, wy]);
            weights.push(vw);
        }
    }

    if vertices.len() != v_count {
        return None;
    }

    Some(BoneAttachment {
        bone_id: slot_bone.to_owned(),
        z_order,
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
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_spine4_weighted_mesh_ik_and_animation_timelines() {
        let spine_json = r#"{
            "skeleton": { "spine": "4.1.0" },
            "bones": [
                { "name": "root", "x": 0, "y": 0 },
                { "name": "thigh", "parent": "root", "length": 50, "x": 0, "y": 0, "rotation": -90 },
                { "name": "shin", "parent": "thigh", "length": 50, "x": 50, "y": 0, "rotation": 0 },
                { "name": "foot_ik", "parent": "root", "x": 30, "y": -80 }
            ],
            "slots": [
                { "name": "leg_slot", "bone": "thigh", "attachment": "leg_mesh" },
                { "name": "face_slot", "bone": "root", "attachment": "happy" }
            ],
            "ik": [
                { "name": "leg_ik", "bones": ["thigh", "shin"], "target": "foot_ik", "bendPositive": false }
            ],
            "skins": [
                {
                    "name": "default",
                    "attachments": {
                        "leg_slot": {
                            "leg_mesh": {
                                "type": "mesh",
                                "uvs": [0, 0, 1, 0, 0.5, 1],
                                "triangles": [0, 1, 2],
                                "vertices": [
                                    1, 1, 0, 0, 1.0,
                                    1, 1, 50, 0, 1.0,
                                    2, 1, 50, 0, 0.5, 2, 0, 0, 0.5
                                ]
                            }
                        },
                        "face_slot": {
                            "happy": { "x": 0, "y": 10 },
                            "blink": { "x": 0, "y": 10 }
                        }
                    }
                }
            ],
            "animations": {
                "walk": {
                    "bones": {
                        "thigh": {
                            "rotate": [
                                { "time": 0.0, "value": 0.0 },
                                { "time": 0.5, "value": -25.0 }
                            ]
                        }
                    },
                    "slots": {
                        "face_slot": {
                            "attachment": [
                                { "time": 0.0, "name": "happy" },
                                { "time": 0.25, "name": "blink" }
                            ]
                        }
                    }
                }
            }
        }"#;

        let anims = list_spine_animations(spine_json).expect("list anims");
        assert_eq!(anims, vec!["walk".to_owned()]);

        let rig = import_spine_json(spine_json, "/assets", Some("walk"), 24.0, 200.0, 300.0)
            .expect("import spine");
        assert_eq!(rig.bones.len(), 4);
        assert_eq!(rig.ik_constraints.len(), 1);
        assert_eq!(rig.attachments.len(), 2);

        // Verify weighted mesh attachment & DQS preserve_volume
        assert!(matches!(
            &rig.attachments[0].visual,
            BoneAttachmentShape::TexturedMesh { custom_mesh: Some(cm), preserve_volume: true, .. }
            if cm.vertices.len() == 3 && cm.weights[2].len() == 2
        ));
        // Verify slot animation converted to SlotSprite cues (0.25s * 24fps = frame 6.0)
        assert!(matches!(
            &rig.attachments[1].visual,
            BoneAttachmentShape::SlotSprite { cues, .. } if cues.len() == 2 && (cues[1].0 - 6.0).abs() < 0.01
        ));
    }
}
