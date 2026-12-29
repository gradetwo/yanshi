//! 参数化 2.5D 分层人偶引擎（Live2D / Inochi2D 架构）。
//!
//! 解决单张合图 `MeshWarp` 的“纸片人果冻晃动”问题：
//! - 支持 12–30+ 解剖拆分部件的层级树（`parent_id`）与动态深度排序（`z_sort`）；
//! - 支持 1D / 2D 参数空间（`HeadYaw`, `HeadPitch`, `HeadRoll`, `EyeBallX/Y`, `EyeOpenL/R`, `MouthSmile`）与精确双线性关键点插值；
//! - 支持参数驱动的**逐顶点网格形变**（`DeformMesh`，用于眨眼、微笑、抬头下颌透视、刘海分缕吹动）与**部件内 Alpha 裁切遮罩**（`clip_by_part_id`，如瞳孔裁切在眼白内）；
//! - 内置确定性多段阻尼摆锤/弹簧物理（`PuppetPhysics`，兼容 Inochi2D `SimplePhysics` 语义），由父部件加速度与风场自动驱动发丝、麻花辫、耳饰的滞后甩动。

use std::collections::HashMap;
use std::sync::Arc;

use crate::Easing;

use serde::{Deserialize, Serialize};

use crate::keyframe::AnimTrack;
use crate::media::{load_bitmap_source, LoadedRgba};
use crate::mesh_skinning::rasterize_textured_mesh;
use crate::timeline::BlendMode;

/// 部件贴图来源（支持磁盘路径或内嵌 Base64 RGBA/PNG）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PartTexture {
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub rgba_b64: String,
    #[serde(default)]
    pub file_path: Option<String>,
}

/// 部件三角网格（局部坐标系，原点位于部件中心 `(0, 0)`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PartMesh {
    /// 局部顶点坐标 `[x, y]`（像素单位）。
    pub vertices: Vec<[f32; 2]>,
    /// 归一化贴图坐标 `[u, v]`（`0.0..=1.0`）。
    pub uvs: Vec<[f32; 2]>,
    /// 三角形索引三元组。
    pub indices: Vec<[u32; 3]>,
}

impl PartMesh {
    /// 生成居中对齐的规则网格（`cols × rows` 个网格单元），适合直接挂载 `DeformMesh` 形变。
    pub fn grid(width: f32, height: f32, cols: u32, rows: u32) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let vx = cols + 1;
        let vy = rows + 1;
        let mut vertices = Vec::with_capacity((vx * vy) as usize);
        let mut uvs = Vec::with_capacity((vx * vy) as usize);
        let mut indices = Vec::with_capacity((cols * rows * 2) as usize);

        for r in 0..vy {
            let v = r as f32 / rows as f32;
            let y = (v - 0.5) * height;
            for c in 0..vx {
                let u = c as f32 / cols as f32;
                let x = (u - 0.5) * width;
                vertices.push([x, y]);
                uvs.push([u, v]);
            }
        }
        for r in 0..rows {
            for c in 0..cols {
                let i0 = r * vx + c;
                let i1 = i0 + 1;
                let i2 = i0 + vx;
                let i3 = i2 + 1;
                indices.push([i0, i1, i2]);
                indices.push([i1, i3, i2]);
            }
        }
        Self {
            vertices,
            uvs,
            indices,
        }
    }
}

/// 2.5D 人偶中的单个分层部件（也可作纯分组空节点使用，此时 `mesh.indices` 为空）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PuppetPart {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, alias = "parent")]
    pub parent_id: Option<String>,
    /// 渲染深度（值越大越靠前，受参数 `ZSort` 叠加影响）。
    #[serde(default)]
    pub z_sort: f32,
    #[serde(default)]
    pub texture: PartTexture,
    #[serde(default)]
    pub mesh: PartMesh,
    /// 相对父节点的静止局部偏移（像素）。
    #[serde(default)]
    pub base_offset: [f32; 2],
    /// 相对父节点的静止旋转角（度）。
    #[serde(default)]
    pub base_rotation_deg: f32,
    /// 相对父节点的静止缩放。
    #[serde(default = "default_scale_one")]
    pub base_scale: [f32; 2],
    #[serde(default = "default_one")]
    pub opacity: f32,
    #[serde(default)]
    pub blend_mode: BlendMode,
    /// 可选部件级 Alpha 裁切遮罩（例如瞳孔被对应眼白部件裁切）。
    #[serde(default)]
    pub clip_by_part_id: Option<String>,
    #[serde(default = "default_true")]
    pub visible: bool,
}

fn default_scale_one() -> [f32; 2] {
    [1.0, 1.0]
}
fn default_one() -> f32 {
    1.0
}
fn default_true() -> bool {
    true
}

/// 参数绑定目标属性。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ParamTarget {
    TranslateX,
    TranslateY,
    RotateDeg,
    /// 增量语义缩放 X（`sx *= 1.0 + sample`，`0.0` 为不变；新代码推荐 `ScaleXMul`）。
    ScaleX,
    /// 增量语义缩放 Y（`sy *= 1.0 + sample`，`0.0` 为不变；新代码推荐 `ScaleYMul`）。
    ScaleY,
    /// 倍率语义缩放 X（`sx *= sample`，`1.0` 为不变，符合直觉不易出错）。
    ScaleXMul,
    /// 倍率语义缩放 Y（`sy *= sample`，`1.0` 为不变，符合直觉不易出错）。
    ScaleYMul,
    Opacity,
    ZSort,
    /// 逐顶点局部坐标偏移网格形变（实现眨眼、微笑、抬头下巴轮廓变形、风吹发丝弯折）。
    DeformMesh,
}

/// 参数绑定值网格：按 `axis_x.len() × axis_y.len()` 展平存储（索引 `ix * ny + iy`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamBinding {
    pub part_id: String,
    pub target: ParamTarget,
    /// 标量属性在每个关键点格点上的增量（非 `DeformMesh` 时使用）。
    #[serde(default)]
    pub scalar_values: Vec<f32>,
    /// 网格顶点偏移在每个关键点格点上的列表：`deform_values[ix * ny + iy][vertex_idx] = [dx, dy]`。
    #[serde(default)]
    pub deform_values: Vec<Vec<[f32; 2]>>,
}

/// 1D 或 2D 驱动参数（对应 Live2D `Parameter` / Inochi2D `Param`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PuppetParam {
    pub id: String,
    #[serde(default)]
    pub is_2d: bool,
    #[serde(default = "default_min")]
    pub min: [f32; 2],
    #[serde(default = "default_max")]
    pub max: [f32; 2],
    #[serde(default)]
    pub default_val: [f32; 2],
    /// 升序排列的 X 轴关键点坐标（例如 `[-1.0, 0.0, 1.0]`）。
    pub axis_x: Vec<f32>,
    /// 升序排列的 Y 轴关键点坐标（1D 参数为 `[0.0]`）。
    #[serde(default = "default_axis_y_1d")]
    pub axis_y: Vec<f32>,
    #[serde(default)]
    pub bindings: Vec<ParamBinding>,
}

fn default_min() -> [f32; 2] {
    [-1.0, -1.0]
}
fn default_max() -> [f32; 2] {
    [1.0, 1.0]
}
fn default_axis_y_1d() -> Vec<f32> {
    vec![0.0]
}

impl PuppetParam {
    /// 快速创建一个 1D 参数（默认关键点 `[-1.0, 0.0, 1.0]`）。
    pub fn new_1d(id: impl Into<String>, min: f32, max: f32, default_val: f32, axis_x: Vec<f32>) -> Self {
        Self {
            id: id.into(),
            is_2d: false,
            min: [min, 0.0],
            max: [max, 0.0],
            default_val: [default_val, 0.0],
            axis_x,
            axis_y: vec![0.0],
            bindings: Vec::new(),
        }
    }

    /// 快速创建一个 2D 参数。
    pub fn new_2d(
        id: impl Into<String>,
        min: [f32; 2],
        max: [f32; 2],
        default_val: [f32; 2],
        axis_x: Vec<f32>,
        axis_y: Vec<f32>,
    ) -> Self {
        Self {
            id: id.into(),
            is_2d: true,
            min,
            max,
            default_val,
            axis_x,
            axis_y,
            bindings: Vec::new(),
        }
    }
}

/// 确定性阻尼摆锤/弹簧物理节点（兼容 Inochi2D `SimplePhysics`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PuppetPhysics {
    pub id: String,
    /// 驱动源部件 ID（追踪该部件在画布空间的位置与旋转加速度）。
    pub driver_part_id: String,
    /// 输出写入的目标参数 ID（写入该参数的 X 通道，归一化至 `[-1, 1]`）。
    pub output_param_id: String,
    /// 刚度/恢复频率（越大回弹越快，典型 `6.0..18.0`）。
    #[serde(default = "default_stiffness")]
    pub stiffness: f32,
    /// 阻尼系数（典型 `1.5..5.0`）。
    #[serde(default = "default_damping")]
    pub damping: f32,
    /// 惯性放大倍率（将驱动位移/旋转加速度映射为摆动幅度）。
    #[serde(default = "default_gain")]
    pub inertia_gain: f32,
    /// 持续风场幅度（0 表示无风）。
    #[serde(default)]
    pub wind_strength: f32,
    /// 风场主频（Hz）。
    #[serde(default = "default_wind_freq")]
    pub wind_freq_hz: f32,
    /// 风场相位偏移（弧度，用于让多缕刘海和双辫错峰飘动）。
    #[serde(default)]
    pub wind_phase_rad: f32,
}

fn default_stiffness() -> f32 {
    12.0
}
fn default_damping() -> f32 {
    2.6
}
fn default_gain() -> f32 {
    1.0
}
fn default_wind_freq() -> f32 {
    1.35
}

/// 完整的 2.5D 分层参数化人偶（可直接嵌入 `TrackKind::Puppet25D`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Puppet25D {
    pub name: String,
    pub canvas_w: u32,
    pub canvas_h: u32,
    /// 人偶原点在局部画布中的位置（默认居中 `[canvas_w/2, canvas_h/2]`）。
    #[serde(default)]
    pub origin: [f32; 2],
    #[serde(default)]
    pub parts: Vec<PuppetPart>,
    #[serde(default)]
    pub parameters: Vec<PuppetParam>,
    #[serde(default)]
    pub physics: Vec<PuppetPhysics>,
    /// 参数 X 通道时间轴关键帧轨道（按 `param.id` 索引）。
    #[serde(default)]
    pub param_tracks_x: HashMap<String, AnimTrack<f32>>,
    /// 参数 Y 通道时间轴关键帧轨道（2D 参数使用）。
    #[serde(default)]
    pub param_tracks_y: HashMap<String, AnimTrack<f32>>,
}

impl Puppet25D {
    pub fn new(name: impl Into<String>, canvas_w: u32, canvas_h: u32) -> Self {
        Self {
            name: name.into(),
            canvas_w,
            canvas_h,
            origin: [canvas_w as f32 * 0.5, canvas_h as f32 * 0.5],
            parts: Vec::new(),
            parameters: Vec::new(),
            physics: Vec::new(),
            param_tracks_x: HashMap::new(),
            param_tracks_y: HashMap::new(),
        }
    }

    pub fn add_part(&mut self, part: PuppetPart) {
        self.parts.push(part);
    }

    /// 直接把偃师文档图层导出的 RGBA 像素注册为带防裂出血（`bleed_px`）与网格变形能力的 2.5D 部件。
    pub fn add_layer_part_rgba(
        &mut self,
        id: impl Into<String>,
        parent_id: Option<String>,
        z_sort: f32,
        mut rgba: Vec<u8>,
        w: u32,
        h: u32,
        cols: u32,
        rows: u32,
        bleed_px: u32,
    ) {
        if bleed_px > 0 {
            crate::asset_prep::bleed_seam_padding(&mut rgba, w, h, bleed_px);
        }
        let png_bytes = yanshi_render::png::encode_png_fast(w, h, &rgba).unwrap_or_default();
        let png_b64 = crate::timeline::encode_base64(&png_bytes);
        let id_str = id.into();
        self.parts.push(PuppetPart {
            id: id_str.clone(),
            name: id_str,
            parent_id,
            z_sort,
            texture: PartTexture {
                width: w,
                height: h,
                rgba_b64: png_b64,
                file_path: None,
            },
            mesh: PartMesh::grid(w as f32, h as f32, cols.max(2), rows.max(2)),
            base_offset: [0.0, 0.0],
            base_rotation_deg: 0.0,
            base_scale: [1.0, 1.0],
            opacity: 1.0,
            blend_mode: crate::timeline::BlendMode::SrcOver,
            clip_by_part_id: None,
            visible: true,
        });
    }

    /// 一键转换为时间轴 `Track`（可直接 `project.upsert_track(puppet.to_track(...))`）。
    #[must_use]
    pub fn to_track(
        self,
        id: impl Into<String>,
        name: impl Into<String>,
        z_index: i32,
    ) -> crate::timeline::Track {
        crate::timeline::Track {
            id: id.into(),
            name: name.into(),
            z_index,
            content: crate::timeline::TrackKind::Puppet25D {
                puppet: Box::new(self),
            },
            ..Default::default()
        }
    }

    pub fn add_param(&mut self, param: PuppetParam) {
        self.parameters.push(param);
    }

    pub fn add_physics(&mut self, phys: PuppetPhysics) {
        self.physics.push(phys);
    }

    pub fn set_param_keyframe(&mut self, param_id: &str, frame: u32, val: f32, easing: crate::keyframe::Easing) {
        let track = self
            .param_tracks_x
            .entry(param_id.to_string())
            .or_insert_with(|| AnimTrack::constant(0.0));
        track.set_keyframe(frame as f32, val, easing);
    }

    pub fn set_param_keyframe_2d(
        &mut self,
        param_id: &str,
        frame: u32,
        val: [f32; 2],
        easing: crate::keyframe::Easing,
    ) {
        self.set_param_keyframe(param_id, frame, val[0], easing);
        let track_y = self
            .param_tracks_y
            .entry(param_id.to_string())
            .or_insert_with(|| AnimTrack::constant(0.0));
        track_y.set_keyframe(frame as f32, val[1], easing);
    }

    /// 采样指定帧所有参数（不含物理覆盖）。
    pub fn sample_base_params(&self, frame: u32) -> HashMap<String, [f32; 2]> {
        let mut out = HashMap::with_capacity(self.parameters.len());
        for p in &self.parameters {
            let x = self
                .param_tracks_x
                .get(&p.id)
                .map(|t| t.sample(frame as f32))
                .unwrap_or(p.default_val[0])
                .clamp(p.min[0], p.max[0]);
            let y = if p.is_2d {
                self.param_tracks_y
                    .get(&p.id)
                    .map(|t| t.sample(frame as f32))
                    .unwrap_or(p.default_val[1])
                    .clamp(p.min[1], p.max[1])
            } else {
                p.default_val[1]
            };
            out.insert(p.id.clone(), [x, y]);
        }
        out
    }

    /// 确定性从第 0 帧推进至 `target_frame`，解算全部摆锤/弹簧物理并合并到最终参数表。
    pub fn evaluate_params_with_physics(&self, target_frame: u32, fps: f32) -> HashMap<String, [f32; 2]> {
        let mut final_params = self.sample_base_params(target_frame);
        if self.physics.is_empty() {
            return final_params;
        }
        let dt = (1.0 / fps.max(1.0)).clamp(1.0 / 120.0, 0.1);
        let substeps = 4u32;
        let sub_dt = dt / substeps as f32;

        struct PhysState {
            angle: f32,
            vel: f32,
            prev_driver_x: f32,
            prev_driver_rot: f32,
            prev_vel_x: f32,
            initialized: bool,
        }

        let mut states: Vec<PhysState> = self
            .physics
            .iter()
            .map(|_| PhysState {
                angle: 0.0,
                vel: 0.0,
                prev_driver_x: 0.0,
                prev_driver_rot: 0.0,
                prev_vel_x: 0.0,
                initialized: false,
            })
            .collect();

        for f in 0..=target_frame {
            let frame_params = self.sample_base_params(f);
            let evaluated_xforms = self.evaluate_part_world_transforms(&frame_params);
            let t_sec = f as f32 * dt;

            for (i, phys) in self.physics.iter().enumerate() {
                let st = &mut states[i];
                let (drv_x, drv_rot) = evaluated_xforms
                    .get(&phys.driver_part_id)
                    .map(|xf| (xf.tx, xf.rot_rad))
                    .unwrap_or((0.0, 0.0));

                if !st.initialized {
                    st.prev_driver_x = drv_x;
                    st.prev_driver_rot = drv_rot;
                    st.prev_vel_x = 0.0;
                    st.initialized = true;
                }

                let vx = (drv_x - st.prev_driver_x) / dt;
                let ax = (vx - st.prev_vel_x) / dt;
                let drot = (drv_rot - st.prev_driver_rot) / dt;
                st.prev_driver_x = drv_x;
                st.prev_driver_rot = drv_rot;
                st.prev_vel_x = vx;

                // 组合头部线性加速度、旋转角速度（重力倾角）与周期性微风脉冲。
                let wind = if phys.wind_strength.abs() > 1e-5 {
                    let w1 = (t_sec * std::f32::consts::TAU * phys.wind_freq_hz + phys.wind_phase_rad).sin();
                    let w2 = (t_sec * std::f32::consts::TAU * phys.wind_freq_hz * 1.73 + phys.wind_phase_rad * 1.9).sin();
                    phys.wind_strength * (0.65 * w1 + 0.35 * w2 + 0.25)
                } else {
                    0.0
                };
                // 头部歪头时重力产生自然下垂偏置，加速度产生反向惯性甩动。
                let target_force = (-ax * 0.0025 - drot * 0.45) * phys.inertia_gain
                    - drv_rot * 0.55 * phys.inertia_gain
                    + wind;

                for _ in 0..substeps {
                    let spring_acc = -phys.stiffness * (st.angle - target_force) - phys.damping * st.vel;
                    st.vel += spring_acc * sub_dt;
                    st.angle += st.vel * sub_dt;
                    st.angle = st.angle.clamp(-1.5, 1.5);
                }

                if f == target_frame {
                    let clamped = st.angle.clamp(-1.0, 1.0);
                    let entry = final_params
                        .entry(phys.output_param_id.clone())
                        .or_insert([0.0, 0.0]);
                    entry[0] = (entry[0] + clamped).clamp(-1.0, 1.0);
                }
            }
        }
        final_params
    }

    /// 计算各部件在当前参数下的标量增量与网格形变偏移。
    fn evaluate_part_deltas(
        &self,
        params: &HashMap<String, [f32; 2]>,
    ) -> HashMap<String, PartDelta> {
        let mut deltas: HashMap<String, PartDelta> = HashMap::with_capacity(self.parts.len());

        for param in &self.parameters {
            let val = params.get(&param.id).copied().unwrap_or(param.default_val);
            let (ix0, ix1, tx) = find_axis_bracket(&param.axis_x, val[0]);
            let (iy0, iy1, ty) = if param.is_2d && param.axis_y.len() > 1 {
                find_axis_bracket(&param.axis_y, val[1])
            } else {
                (0, 0, 0.0)
            };
            let ny = param.axis_y.len().max(1);

            for binding in &param.bindings {
                let d = deltas.entry(binding.part_id.clone()).or_default();
                match binding.target {
                    ParamTarget::DeformMesh => {
                        let c00 = binding.deform_values.get(ix0 * ny + iy0);
                        let c10 = binding.deform_values.get(ix1 * ny + iy0);
                        let c01 = binding.deform_values.get(ix0 * ny + iy1);
                        let c11 = binding.deform_values.get(ix1 * ny + iy1);
                        if let Some(v00) = c00 {
                            let vcount = v00.len();
                            if d.deform.len() < vcount {
                                d.deform.resize(vcount, [0.0, 0.0]);
                            }
                            let w00 = (1.0 - tx) * (1.0 - ty);
                            let w10 = tx * (1.0 - ty);
                            let w01 = (1.0 - tx) * ty;
                            let w11 = tx * ty;
                            for vi in 0..vcount {
                                let p00 = v00[vi];
                                let p10 = c10.and_then(|v| v.get(vi)).copied().unwrap_or(p00);
                                let p01 = c01.and_then(|v| v.get(vi)).copied().unwrap_or(p00);
                                let p11 = c11.and_then(|v| v.get(vi)).copied().unwrap_or(p00);
                                d.deform[vi][0] += p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11;
                                d.deform[vi][1] += p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11;
                            }
                        }
                    }
                    _ => {
                        let v00 = binding.scalar_values.get(ix0 * ny + iy0).copied().unwrap_or(0.0);
                        let v10 = binding.scalar_values.get(ix1 * ny + iy0).copied().unwrap_or(v00);
                        let v01 = binding.scalar_values.get(ix0 * ny + iy1).copied().unwrap_or(v00);
                        let v11 = binding.scalar_values.get(ix1 * ny + iy1).copied().unwrap_or(v00);
                        let sample = (v00 * (1.0 - tx) + v10 * tx) * (1.0 - ty)
                            + (v01 * (1.0 - tx) + v11 * tx) * ty;
                        match binding.target {
                            ParamTarget::TranslateX => d.tx += sample,
                            ParamTarget::TranslateY => d.ty += sample,
                            ParamTarget::RotateDeg => d.rot_deg += sample,
                            ParamTarget::ScaleX => d.sx *= 1.0 + sample,
                            ParamTarget::ScaleY => d.sy *= 1.0 + sample,
                            ParamTarget::ScaleXMul => d.sx *= sample,
                            ParamTarget::ScaleYMul => d.sy *= sample,
                            ParamTarget::Opacity => d.opacity_delta += sample,
                            ParamTarget::ZSort => d.z_sort += sample,
                            ParamTarget::DeformMesh => {}
                        }
                    }
                }
            }
        }
        deltas
    }

    /// 递归求值所有部件的世界 2D 变换（支持任意层级 `parent_id`）。
    fn evaluate_part_world_transforms(
        &self,
        params: &HashMap<String, [f32; 2]>,
    ) -> HashMap<String, WorldXform2D> {
        let deltas = self.evaluate_part_deltas(params);
        let part_map: HashMap<&str, &PuppetPart> =
            self.parts.iter().map(|p| (p.id.as_str(), p)).collect();
        let mut cache: HashMap<String, WorldXform2D> = HashMap::with_capacity(self.parts.len());

        fn resolve(
            id: &str,
            origin: [f32; 2],
            part_map: &HashMap<&str, &PuppetPart>,
            deltas: &HashMap<String, PartDelta>,
            cache: &mut HashMap<String, WorldXform2D>,
            depth: u32,
        ) -> WorldXform2D {
            if let Some(existing) = cache.get(id) {
                return *existing;
            }
            if depth > 32 {
                return WorldXform2D::identity(origin);
            }
            let Some(&part) = part_map.get(id) else {
                return WorldXform2D::identity(origin);
            };
            let parent_xf = match &part.parent_id {
                Some(pid) => resolve(pid, origin, part_map, deltas, cache, depth + 1),
                None => WorldXform2D::identity(origin),
            };
            let d = deltas.get(id).cloned().unwrap_or_default();
            let local_tx = part.base_offset[0] + d.tx;
            let local_ty = part.base_offset[1] + d.ty;
            let local_rot = (part.base_rotation_deg + d.rot_deg).to_radians();
            let local_sx = (part.base_scale[0] * d.sx).clamp(-8.0, 8.0);
            let local_sy = (part.base_scale[1] * d.sy).clamp(-8.0, 8.0);
            let local_op = (part.opacity + d.opacity_delta).clamp(0.0, 1.0);

            let world = parent_xf.compose(local_tx, local_ty, local_rot, local_sx, local_sy, local_op);
            cache.insert(id.to_string(), world);
            world
        }

        for p in &self.parts {
            resolve(&p.id, self.origin, &part_map, &deltas, &mut cache, 0);
        }
        cache
    }

    /// 渲染指定帧到紧凑 RGBA8 缓冲区（尺寸 `canvas_w × canvas_h × 4`）。
    pub fn render_frame(
        &self,
        frame: u32,
        fps: f32,
        tex_cache: &mut HashMap<String, Arc<LoadedRgba>>,
    ) -> Vec<u8> {
        let cw = self.canvas_w;
        let ch = self.canvas_h;
        let mut out = vec![0u8; (cw as usize) * (ch as usize) * 4];
        if cw == 0 || ch == 0 || self.parts.is_empty() {
            return out;
        }

        let params = self.evaluate_params_with_physics(frame, fps);
        let deltas = self.evaluate_part_deltas(&params);
        let xforms = self.evaluate_part_world_transforms(&params);

        // 预先构建每个部件的变换后屏幕顶点，便于绘制与遮罩复用。
        let mut world_verts: HashMap<&str, Vec<[f32; 2]>> = HashMap::with_capacity(self.parts.len());
        for part in &self.parts {
            if part.mesh.vertices.is_empty() || part.mesh.indices.is_empty() {
                continue;
            }
            let xf = xforms
                .get(&part.id)
                .copied()
                .unwrap_or_else(|| WorldXform2D::identity(self.origin));
            let deform = deltas.get(&part.id).map(|d| d.deform.as_slice()).unwrap_or(&[]);
            let (s_rot, c_rot) = xf.rot_rad.sin_cos();
            let verts: Vec<[f32; 2]> = part
                .mesh
                .vertices
                .iter()
                .enumerate()
                .map(|(i, &[vx, vy])| {
                    let (dx, dy) = deform.get(i).copied().map(|v| (v[0], v[1])).unwrap_or((0.0, 0.0));
                    xf.transform_point_sc(vx + dx, vy + dy, s_rot, c_rot)
                })
                .collect();
            world_verts.insert(part.id.as_str(), verts);
        }

        // 按最终 z_sort 从小到大（后景到前景）稳定排序。
        let mut order: Vec<(usize, f32)> = self
            .parts
            .iter()
            .enumerate()
            .map(|(idx, p)| {
                let dz = deltas.get(&p.id).map(|d| d.z_sort).unwrap_or(0.0);
                (idx, p.z_sort + dz)
            })
            .collect();
        order.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

        // 缓存已渲染过的裁切遮罩 Alpha，并复用帧级暂存画布与脏矩形 ROI，消除每部件整画布堆分配。
        let mut mask_alpha_cache: HashMap<String, Vec<u8>> = HashMap::new();
        let mut scratch_rgba: Vec<u8> = Vec::new();
        let part_index_by_id: HashMap<&str, usize> = self
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.as_str(), i))
            .collect();

        for (idx, _) in order {
            let part = &self.parts[idx];
            if !part.visible || part.mesh.indices.is_empty() {
                continue;
            }
            let xf = xforms
                .get(&part.id)
                .copied()
                .unwrap_or_else(|| WorldXform2D::identity(self.origin));
            if xf.opacity <= 1e-4 {
                continue;
            }
            let Some(verts) = world_verts.get(part.id.as_str()) else {
                continue;
            };
            let Some(roi) = verts_screen_roi(verts, cw, ch) else {
                continue;
            };
            let Some(tex) = resolve_part_texture(part, tex_cache) else {
                continue;
            };

            if let Some(mask_id) = &part.clip_by_part_id {
                // 获取或光栅化遮罩部件的 Alpha 通道。
                if !mask_alpha_cache.contains_key(mask_id) {
                    if let Some(&m_idx) = part_index_by_id.get(mask_id.as_str()) {
                        let m_part = &self.parts[m_idx];
                        if let (Some(m_verts), Some(m_tex)) = (
                            world_verts.get(m_part.id.as_str()),
                            resolve_part_texture(m_part, tex_cache),
                        ) {
                            if let Some(m_roi) = verts_screen_roi(m_verts, cw, ch) {
                                if scratch_rgba.is_empty() {
                                    scratch_rgba.resize((cw as usize) * (ch as usize) * 4, 0);
                                }
                                rasterize_textured_mesh(
                                    &mut scratch_rgba,
                                    cw,
                                    ch,
                                    m_verts,
                                    &m_part.mesh.uvs,
                                    &m_part.mesh.indices,
                                    &m_tex.pixels,
                                    m_tex.width,
                                    m_tex.height,
                                    1.0,
                                );
                                let mut alpha = vec![0u8; (cw as usize) * (ch as usize)];
                                let (mx0, my0, mx1, my1) = m_roi;
                                let cwi = cw as usize;
                                for y in my0..my1 {
                                    let row_px = y * cwi;
                                    for x in mx0..mx1 {
                                        alpha[row_px + x] = scratch_rgba[(row_px + x) * 4 + 3];
                                    }
                                }
                                clear_rgba_roi(&mut scratch_rgba, cw, m_roi);
                                mask_alpha_cache.insert(mask_id.clone(), alpha);
                            } else {
                                mask_alpha_cache.insert(mask_id.clone(), vec![0u8; (cw as usize) * (ch as usize)]);
                            }
                        }
                    }
                }
                if let Some(mask_a) = mask_alpha_cache.get(mask_id) {
                    if scratch_rgba.is_empty() {
                        scratch_rgba.resize((cw as usize) * (ch as usize) * 4, 0);
                    }
                    rasterize_textured_mesh(
                        &mut scratch_rgba,
                        cw,
                        ch,
                        verts,
                        &part.mesh.uvs,
                        &part.mesh.indices,
                        &tex.pixels,
                        tex.width,
                        tex.height,
                        xf.opacity,
                    );
                    composite_masked_roi(&mut out, &scratch_rgba, Some(mask_a), cw, roi, part.blend_mode);
                    clear_rgba_roi(&mut scratch_rgba, cw, roi);
                    continue;
                }
            }

            if part.blend_mode == BlendMode::SrcOver {
                rasterize_textured_mesh(
                    &mut out,
                    cw,
                    ch,
                    verts,
                    &part.mesh.uvs,
                    &part.mesh.indices,
                    &tex.pixels,
                    tex.width,
                    tex.height,
                    xf.opacity,
                );
            } else {
                if scratch_rgba.is_empty() {
                    scratch_rgba.resize((cw as usize) * (ch as usize) * 4, 0);
                }
                rasterize_textured_mesh(
                    &mut scratch_rgba,
                    cw,
                    ch,
                    verts,
                    &part.mesh.uvs,
                    &part.mesh.indices,
                    &tex.pixels,
                    tex.width,
                    tex.height,
                    xf.opacity,
                );
                composite_masked_roi(&mut out, &scratch_rgba, None, cw, roi, part.blend_mode);
                clear_rgba_roi(&mut scratch_rgba, cw, roi);
            }
        }

        out
    }
}

#[derive(Debug, Clone)]
struct PartDelta {
    tx: f32,
    ty: f32,
    rot_deg: f32,
    sx: f32,
    sy: f32,
    opacity_delta: f32,
    z_sort: f32,
    deform: Vec<[f32; 2]>,
}

impl Default for PartDelta {
    fn default() -> Self {
        Self {
            tx: 0.0,
            ty: 0.0,
            rot_deg: 0.0,
            sx: 1.0,
            sy: 1.0,
            opacity_delta: 0.0,
            z_sort: 0.0,
            deform: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct WorldXform2D {
    tx: f32,
    ty: f32,
    rot_rad: f32,
    sx: f32,
    sy: f32,
    opacity: f32,
}

impl WorldXform2D {
    fn identity(origin: [f32; 2]) -> Self {
        Self {
            tx: origin[0],
            ty: origin[1],
            rot_rad: 0.0,
            sx: 1.0,
            sy: 1.0,
            opacity: 1.0,
        }
    }

    fn compose(&self, ltx: f32, lty: f32, lrot: f32, lsx: f32, lsy: f32, lop: f32) -> Self {
        let (s, c) = self.rot_rad.sin_cos();
        let sx_ltx = ltx * self.sx;
        let sy_lty = lty * self.sy;
        Self {
            tx: self.tx + c * sx_ltx - s * sy_lty,
            ty: self.ty + s * sx_ltx + c * sy_lty,
            rot_rad: self.rot_rad + lrot,
            sx: self.sx * lsx,
            sy: self.sy * lsy,
            opacity: (self.opacity * lop).clamp(0.0, 1.0),
        }
    }

    #[inline]
    fn transform_point_sc(&self, x: f32, y: f32, s: f32, c: f32) -> [f32; 2] {
        let sx = x * self.sx;
        let sy = y * self.sy;
        [self.tx + c * sx - s * sy, self.ty + s * sx + c * sy]
    }
}

/// 在升序关键点轴上查找 `(i0, i1, t)` 插值区间。
fn find_axis_bracket(axis: &[f32], value: f32) -> (usize, usize, f32) {
    if axis.len() <= 1 {
        return (0, 0, 0.0);
    }
    if value <= axis[0] {
        return (0, 0, 0.0);
    }
    let last = axis.len() - 1;
    if value >= axis[last] {
        return (last, last, 0.0);
    }
    for i in 0..last {
        let a = axis[i];
        let b = axis[i + 1];
        if value >= a && value <= b {
            let span = (b - a).max(1e-6);
            return (i, i + 1, ((value - a) / span).clamp(0.0, 1.0));
        }
    }
    (last, last, 0.0)
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn resolve_part_texture(
    part: &PuppetPart,
    cache: &mut HashMap<String, Arc<LoadedRgba>>,
) -> Option<Arc<LoadedRgba>> {
    let key = if let Some(path) = &part.texture.file_path {
        format!("path:{}", path)
    } else if !part.texture.rgba_b64.is_empty() {
        let sig = fnv1a_64(part.texture.rgba_b64.as_bytes());
        format!(
            "b64:{}:{}x{}:{}:{:016x}",
            part.id,
            part.texture.width,
            part.texture.height,
            part.texture.rgba_b64.len(),
            sig
        )
    } else {
        return None;
    };
    if let Some(hit) = cache.get(&key) {
        return Some(Arc::clone(hit));
    }
    let b64_opt = if part.texture.rgba_b64.is_empty() {
        None
    } else {
        Some(part.texture.rgba_b64.as_str())
    };
    let loaded_arc = load_bitmap_source(
        part.texture.file_path.as_deref(),
        b64_opt,
        part.texture.width,
        part.texture.height,
    )?;
    cache.insert(key, Arc::clone(&loaded_arc));
    Some(loaded_arc)
}

fn verts_screen_roi(verts: &[[f32; 2]], cw: u32, ch: u32) -> Option<(usize, usize, usize, usize)> {
    if verts.is_empty() || cw == 0 || ch == 0 {
        return None;
    }
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &[vx, vy] in verts {
        if vx < min_x { min_x = vx; }
        if vx > max_x { max_x = vx; }
        if vy < min_y { min_y = vy; }
        if vy > max_y { max_y = vy; }
    }
    let x0 = (min_x.floor() as i32 - 1).clamp(0, cw as i32) as usize;
    let x1 = (max_x.ceil() as i32 + 1).clamp(0, cw as i32) as usize;
    let y0 = (min_y.floor() as i32 - 1).clamp(0, ch as i32) as usize;
    let y1 = (max_y.ceil() as i32 + 1).clamp(0, ch as i32) as usize;
    if x0 < x1 && y0 < y1 {
        Some((x0, y0, x1, y1))
    } else {
        None
    }
}

fn clear_rgba_roi(buf: &mut [u8], cw: u32, roi: (usize, usize, usize, usize)) {
    let (x0, y0, x1, y1) = roi;
    let cwi = cw as usize;
    for y in y0..y1 {
        let start = (y * cwi + x0) * 4;
        let end = (y * cwi + x1) * 4;
        buf[start..end].fill(0);
    }
}

fn composite_masked_roi(
    dst: &mut [u8],
    src: &[u8],
    mask_a: Option<&[u8]>,
    cw: u32,
    roi: (usize, usize, usize, usize),
    blend: BlendMode,
) {
    const INV_255: f32 = 1.0 / 255.0;
    let (x0, y0, x1, y1) = roi;
    let cwi = cw as usize;
    let is_src_over = blend == BlendMode::SrcOver;

    for y in y0..y1 {
        let row_px = y * cwi;
        for x in x0..x1 {
            let px_idx = row_px + x;
            let off = px_idx * 4;
            let s_a = src[off + 3];
            if s_a == 0 {
                continue;
            }
            let ma = match mask_a {
                Some(m) => m[px_idx],
                None => 255,
            };
            if ma == 0 {
                continue;
            }
            let sa = (s_a as f32 * INV_255) * (ma as f32 * INV_255);
            if sa <= 1e-4 {
                continue;
            }

            if is_src_over {
                if sa >= 0.998 {
                    dst[off..off + 4].copy_from_slice(&[src[off], src[off + 1], src[off + 2], 255]);
                    continue;
                }
                if dst[off + 3] == 255 {
                    let inv_sa = 1.0 - sa;
                    dst[off] = (src[off] as f32 * sa + dst[off] as f32 * inv_sa).round().clamp(0.0, 255.0) as u8;
                    dst[off + 1] = (src[off + 1] as f32 * sa + dst[off + 1] as f32 * inv_sa).round().clamp(0.0, 255.0) as u8;
                    dst[off + 2] = (src[off + 2] as f32 * sa + dst[off + 2] as f32 * inv_sa).round().clamp(0.0, 255.0) as u8;
                    continue;
                }
            }

            let sr = src[off] as f32 * INV_255;
            let sg = src[off + 1] as f32 * INV_255;
            let sb = src[off + 2] as f32 * INV_255;

            let da = dst[off + 3] as f32 * INV_255;
            let dr = dst[off] as f32 * INV_255;
            let dg = dst[off + 1] as f32 * INV_255;
            let db = dst[off + 2] as f32 * INV_255;

            let (br, bg, bb) = match blend {
                BlendMode::Multiply => (sr * dr, sg * dg, sb * db),
                BlendMode::Screen => (
                    1.0 - (1.0 - sr) * (1.0 - dr),
                    1.0 - (1.0 - sg) * (1.0 - dg),
                    1.0 - (1.0 - sb) * (1.0 - db),
                ),
                BlendMode::Add => ((sr + dr).min(1.0), (sg + dg).min(1.0), (sb + db).min(1.0)),
                BlendMode::Overlay => (
                    if dr < 0.5 { 2.0 * sr * dr } else { 1.0 - 2.0 * (1.0 - sr) * (1.0 - dr) },
                    if dg < 0.5 { 2.0 * sg * dg } else { 1.0 - 2.0 * (1.0 - sg) * (1.0 - dg) },
                    if db < 0.5 { 2.0 * sb * db } else { 1.0 - 2.0 * (1.0 - sb) * (1.0 - db) },
                ),
                _ => (sr, sg, sb),
            };
            // 标准 Porter-Duff 混合：底图透明处退回源色，防止 Multiply 在透明底图上变黑
            let (mr, mg, mb) = if da > 0.001 && !is_src_over {
                let inv_da = 1.0 - da;
                (br * da + sr * inv_da, bg * da + sg * inv_da, bb * da + sb * inv_da)
            } else {
                (sr, sg, sb)
            };

            let da_rem = da * (1.0 - sa);
            let out_a = sa + da_rem;
            if out_a <= 1e-5 {
                continue;
            }
            let inv = 1.0 / out_a;
            let out_r = (mr * sa + dr * da_rem) * inv;
            let out_g = (mg * sa + dg * da_rem) * inv;
            let out_b = (mb * sa + db * da_rem) * inv;
            dst[off] = (out_r.clamp(0.0, 1.0) * 255.0).round() as u8;
            dst[off + 1] = (out_g.clamp(0.0, 1.0) * 255.0).round() as u8;
            dst[off + 2] = (out_b.clamp(0.0, 1.0) * 255.0).round() as u8;
            dst[off + 3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
}


impl ParamBinding {
    /// 平移 X 绑定（单位：像素）。
    pub fn translate_x(part_id: impl Into<String>, values: Vec<f32>) -> Self {
        Self { part_id: part_id.into(), target: ParamTarget::TranslateX, scalar_values: values, deform_values: Vec::new() }
    }
    /// 平移 Y 绑定（单位：像素）。
    pub fn translate_y(part_id: impl Into<String>, values: Vec<f32>) -> Self {
        Self { part_id: part_id.into(), target: ParamTarget::TranslateY, scalar_values: values, deform_values: Vec::new() }
    }
    /// 旋转绑定（单位：度）。
    pub fn rotate_deg(part_id: impl Into<String>, values: Vec<f32>) -> Self {
        Self { part_id: part_id.into(), target: ParamTarget::RotateDeg, scalar_values: values, deform_values: Vec::new() }
    }
    /// 倍率语义 X 缩放绑定（`1.0` 为不变，防呆推荐）。
    pub fn scale_x_mul(part_id: impl Into<String>, values: Vec<f32>) -> Self {
        Self { part_id: part_id.into(), target: ParamTarget::ScaleXMul, scalar_values: values, deform_values: Vec::new() }
    }
    /// 倍率语义 Y 缩放绑定（`1.0` 为不变，防呆推荐）。
    pub fn scale_y_mul(part_id: impl Into<String>, values: Vec<f32>) -> Self {
        Self { part_id: part_id.into(), target: ParamTarget::ScaleYMul, scalar_values: values, deform_values: Vec::new() }
    }
    /// 增量语义 X 缩放绑定（`0.0` 为不变，实际乘以 `1.0 + val`）。
    pub fn scale_x_delta(part_id: impl Into<String>, values: Vec<f32>) -> Self {
        Self { part_id: part_id.into(), target: ParamTarget::ScaleX, scalar_values: values, deform_values: Vec::new() }
    }
    /// 增量语义 Y 缩放绑定（`0.0` 为不变，实际乘以 `1.0 + val`）。
    pub fn scale_y_delta(part_id: impl Into<String>, values: Vec<f32>) -> Self {
        Self { part_id: part_id.into(), target: ParamTarget::ScaleY, scalar_values: values, deform_values: Vec::new() }
    }
    /// 透明度增量绑定。
    pub fn opacity(part_id: impl Into<String>, values: Vec<f32>) -> Self {
        Self { part_id: part_id.into(), target: ParamTarget::Opacity, scalar_values: values, deform_values: Vec::new() }
    }
    /// 网格逐顶点形变绑定。
    pub fn deform_mesh(part_id: impl Into<String>, deform_values: Vec<Vec<[f32; 2]>>) -> Self {
        Self { part_id: part_id.into(), target: ParamTarget::DeformMesh, scalar_values: Vec::new(), deform_values }
    }
}

impl Puppet25D {
    /// 声明式表演原语：在指定秒数插入一次自然眨眼（先快闭 0.12s，再柔睁 0.18s）。
    pub fn blink_at(&mut self, sec: f32, fps: f32) {
        let f_start = ((sec - 0.12).max(0.0) * fps).round() as u32;
        let f_closed = (sec * fps).round() as u32;
        let f_open = ((sec + 0.18) * fps).round() as u32;
        self.set_param_keyframe("EyeOpen", f_start, 1.0, Easing::EaseInQuad);
        self.set_param_keyframe("EyeOpen", f_closed, 0.0, Easing::EaseOutQuad);
        self.set_param_keyframe("EyeOpen", f_open, 1.0, Easing::Linear);
    }

    /// 声明式表演原语：在指定秒数将视线看向 `(x, y)`（范围 `-1.0..=1.0`）。
    pub fn look_at(&mut self, sec: f32, fps: f32, x: f32, y: f32, easing: Easing) {
        let f = (sec.max(0.0) * fps).round() as u32;
        self.set_param_keyframe("EyeBallX", f, x.clamp(-1.0, 1.0), easing);
        self.set_param_keyframe("EyeBallY", f, y.clamp(-1.0, 1.0), easing);
    }

    /// 声明式表演原语：在指定秒数设置头部姿态（`yaw`, `pitch`, `roll` 均在 `-1.0..=1.0`）。
    pub fn turn_head(&mut self, sec: f32, fps: f32, yaw: f32, pitch: f32, roll: f32, easing: Easing) {
        let f = (sec.max(0.0) * fps).round() as u32;
        self.set_param_keyframe("HeadYaw", f, yaw.clamp(-1.0, 1.0), easing);
        self.set_param_keyframe("HeadPitch", f, pitch.clamp(-1.0, 1.0), easing);
        self.set_param_keyframe("HeadRoll", f, roll.clamp(-1.0, 1.0), easing);
    }

    /// 声明式表演原语：在指定秒数设置微笑强度（`0.0..=1.0`）。
    pub fn smile_at(&mut self, sec: f32, fps: f32, intensity: f32, easing: Easing) {
        let f = (sec.max(0.0) * fps).round() as u32;
        self.set_param_keyframe("MouthSmile", f, intensity.clamp(0.0, 1.0), easing);
    }

    /// 声明式表演原语：为整段镜头自动铺设柔和自然呼吸周期。
    pub fn add_breath_cycle(&mut self, duration_sec: f32, fps: f32, cycle_sec: f32) {
        let period = cycle_sec.max(1.0);
        let half = period * 0.5;
        let mut t = 0.0f32;
        let mut high = false;
        while t <= duration_sec + 0.01 {
            let f = (t * fps).round() as u32;
            self.set_param_keyframe("Breath", f, if high { 1.0 } else { 0.0 }, Easing::EaseInOutQuad);
            high = !high;
            t += half;
        }
    }
}

/// 标准日漫 14 层 Live2D 人像分层素材清单（只需提供目录或各层文件路径，自动完成防呆装配）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimePortraitAssets {
    /// 参考立绘原始宽高（用于自动换算各部件相对颈根坐标，默认 `[367.0, 685.0]`）。
    pub ref_size: [f32; 2],
    /// 颈部旋转枢轴在参考立绘中的坐标（默认 `[184.0, 290.0]`）。
    pub neck_pivot: [f32; 2],
    /// 左/右眼中心在参考立绘中的坐标（默认 `[135.0, 187.0]` 与 `[233.0, 187.0]`）。
    pub eye_l_center: [f32; 2],
    pub eye_r_center: [f32; 2],
    /// 眼白宽高（像素，默认 `[56.0, 38.0]`）。
    pub sclera_size: [f32; 2],
    /// 嘴部中心坐标（默认 `[184.0, 254.0]`）。
    pub mouth_center: [f32; 2],
    pub back_hair: Option<String>,
    pub torso_neck: String,
    pub head_base: String,
    pub sclera_l: String,
    pub sclera_r: String,
    pub iris_l: String,
    pub iris_r: String,
    pub eyelid_l: String,
    pub eyelid_r: String,
    pub brow_l: Option<String>,
    pub brow_r: Option<String>,
    pub mouth: String,
    pub bangs_front: Option<String>,
    pub braid_l: Option<String>,
    pub braid_r: Option<String>,
}

impl AnimePortraitAssets {
    /// 按标准文件命名从目录一键加载全部 14 层素材（缺失可选层自动跳过）。
    pub fn from_dir(dir: impl AsRef<std::path::Path>) -> Self {
        let d = dir.as_ref();
        let req = |name: &str| d.join(name).to_string_lossy().into_owned();
        let opt = |name: &str| {
            let p = d.join(name);
            if p.exists() {
                Some(p.to_string_lossy().into_owned())
            } else {
                None
            }
        };
        Self {
            ref_size: [367.0, 685.0],
            neck_pivot: [184.0, 290.0],
            eye_l_center: [135.0, 187.0],
            eye_r_center: [233.0, 187.0],
            sclera_size: [56.0, 38.0],
            mouth_center: [184.0, 254.0],
            back_hair: opt("back_hair.png"),
            torso_neck: req("torso_neck.png"),
            head_base: req("head_base.png"),
            sclera_l: req("sclera_L.png"),
            sclera_r: req("sclera_R.png"),
            iris_l: req("iris_L.png"),
            iris_r: req("iris_R.png"),
            eyelid_l: req("eyelid_L.png"),
            eyelid_r: req("eyelid_R.png"),
            brow_l: opt("brow_L.png"),
            brow_r: opt("brow_R.png"),
            mouth: req("mouth.png"),
            bangs_front: opt("bangs_front.png"),
            braid_l: opt("braid_L.png"),
            braid_r: opt("braid_R.png"),
        }
    }
}

/// 一键装配标准日漫 14 层 Live2D 人像的高层构造器：
/// 自动配置正确的 `z_sort`、`clip_by_part_id`、倍率缩放、4×4 脸颊 2.5D 透视形变、后发反视差、
/// 100% 彻底闭合眨眼与微风头发物理，彻底消除 AI Agent 手算坐标与网格的翻车风险。
pub struct AnimePortraitRigBuilder {
    name: String,
    canvas_w: u32,
    canvas_h: u32,
    scale: f32,
    top_margin_px: f32,
    breeze_strength: f32,
    assets: AnimePortraitAssets,
}

impl AnimePortraitRigBuilder {
    pub fn new(
        name: impl Into<String>,
        canvas_w: u32,
        canvas_h: u32,
        assets: AnimePortraitAssets,
    ) -> Self {
        Self {
            name: name.into(),
            canvas_w,
            canvas_h,
            scale: 0.88,
            top_margin_px: 16.0,
            breeze_strength: 0.48,
            assets,
        }
    }

    pub fn scale(mut self, sc: f32) -> Self {
        self.scale = sc.clamp(0.1, 4.0);
        self
    }

    pub fn top_margin_px(mut self, margin: f32) -> Self {
        self.top_margin_px = margin;
        self
    }

    pub fn breeze_strength(mut self, strength: f32) -> Self {
        self.breeze_strength = strength.clamp(0.0, 2.0);
        self
    }

    pub fn build(self) -> Puppet25D {
        let mut p = Puppet25D::new(self.name, self.canvas_w, self.canvas_h);
        let sc = self.scale;
        let [rw, rh] = self.assets.ref_size;
        let img_cx = rw * 0.5;
        let img_cy = rh * 0.5;
        p.origin = [self.canvas_w as f32 * 0.5, self.top_margin_px + img_cy * sc];

        let to_local = |px: f32, py: f32| -> [f32; 2] { [(px - img_cx) * sc, (py - img_cy) * sc] };
        let neck_pivot = to_local(self.assets.neck_pivot[0], self.assets.neck_pivot[1]);
        let rel_head = |px: f32, py: f32| -> [f32; 2] {
            let lp = to_local(px, py);
            [lp[0] - neck_pivot[0], lp[1] - neck_pivot[1]]
        };

        let make_part = |id: &str,
                         parent: Option<&str>,
                         z_sort: f32,
                         path: &str,
                         w: f32,
                         h: f32,
                         offset: [f32; 2],
                         cols: u32,
                         rows: u32,
                         clip: Option<&str>| PuppetPart {
            id: id.into(),
            name: id.into(),
            parent_id: parent.map(Into::into),
            z_sort,
            texture: PartTexture { file_path: Some(path.into()), ..PartTexture::default() },
            mesh: PartMesh::grid(w, h, cols, rows),
            base_offset: offset,
            base_rotation_deg: 0.0,
            base_scale: [1.0, 1.0],
            opacity: 1.0,
            blend_mode: BlendMode::SrcOver,
            clip_by_part_id: clip.map(Into::into),
            visible: true,
        };

        // 0. 头部主枢轴
        p.add_part(PuppetPart {
            id: "head_root".into(),
            name: "HeadRoot".into(),
            parent_id: None,
            z_sort: 2.0,
            texture: PartTexture::default(),
            mesh: PartMesh::default(),
            base_offset: neck_pivot,
            base_rotation_deg: 0.0,
            base_scale: [1.0, 1.0],
            opacity: 1.0,
            blend_mode: BlendMode::SrcOver,
            clip_by_part_id: None,
            visible: true,
        });

        // 1. 可选后发反视差层
        if let Some(ref bh) = self.assets.back_hair {
            p.add_part(make_part(
                "back_hair",
                Some("head_root"),
                0.5,
                bh,
                280.0 * sc,
                260.0 * sc,
                rel_head(img_cx, 172.0),
                2,
                2,
                None,
            ));
        }

        // 2. 躯干 + 颈部
        p.add_part(make_part(
            "torso_neck",
            None,
            1.0,
            &self.assets.torso_neck,
            rw * sc,
            rh * sc,
            [0.0, 0.0],
            2,
            2,
            None,
        ));

        // 3. 头部底图（4×4 网格用于 2.5D 脸颊透视挤压）
        p.add_part(make_part(
            "head_base",
            Some("head_root"),
            3.0,
            &self.assets.head_base,
            rw * sc,
            306.0 * sc,
            rel_head(img_cx, 153.0),
            4,
            4,
            None,
        ));

        let [sw, sh] = self.assets.sclera_size;
        let [elx, ely] = self.assets.eye_l_center;
        let [erx, ery] = self.assets.eye_r_center;

        // 4. 左右眼白（裁切容器）
        p.add_part(make_part("sclera_L", Some("head_root"), 4.0, &self.assets.sclera_l, sw * sc, sh * sc, rel_head(elx, ely), 2, 2, None));
        p.add_part(make_part("sclera_R", Some("head_root"), 4.0, &self.assets.sclera_r, sw * sc, sh * sc, rel_head(erx, ery), 2, 2, None));

        // 5. 左右瞳孔（严格裁切于眼白内）
        let iris_sz = (sh * 0.95) * sc;
        p.add_part(make_part("iris_L", Some("sclera_L"), 5.0, &self.assets.iris_l, iris_sz, iris_sz, [0.0, 0.0], 2, 2, Some("sclera_L")));
        p.add_part(make_part("iris_R", Some("sclera_R"), 5.0, &self.assets.iris_r, iris_sz, iris_sz, [0.0, 0.0], 2, 2, Some("sclera_R")));

        // 6. 100% 彻底闭合上眼睑（严格裁切于眼白内）
        let lid_w = (sw + 14.0) * sc;
        let lid_h = (sh + 20.0) * sc;
        let lid_rest_y = -(sh + 7.0) * sc;
        let lid_drop_y = (sh + 6.5) * sc;
        p.add_part(make_part("eyelid_L", Some("sclera_L"), 6.0, &self.assets.eyelid_l, lid_w, lid_h, [0.0, lid_rest_y], 4, 2, Some("sclera_L")));
        p.add_part(make_part("eyelid_R", Some("sclera_R"), 6.0, &self.assets.eyelid_r, lid_w, lid_h, [0.0, lid_rest_y], 4, 2, Some("sclera_R")));

        // 7. 可选独立双眉
        if let Some(ref bl) = self.assets.brow_l {
            p.add_part(make_part("brow_L", Some("head_root"), 6.4, bl, 48.0 * sc, 18.0 * sc, rel_head(elx, ely - 32.0), 2, 1, None));
        }
        if let Some(ref br) = self.assets.brow_r {
            p.add_part(make_part("brow_R", Some("head_root"), 6.4, br, 48.0 * sc, 18.0 * sc, rel_head(erx, ery - 32.0), 2, 1, None));
        }

        // 8. 嘴部
        let [mx, my] = self.assets.mouth_center;
        p.add_part(make_part("mouth", Some("head_root"), 6.6, &self.assets.mouth, 56.0 * sc, 28.0 * sc, rel_head(mx, my), 3, 2, None));

        // 9. 可选独立前刘海
        if let Some(ref bf) = self.assets.bangs_front {
            p.add_part(make_part("bangs_front", Some("head_root"), 6.9, bf, 176.0 * sc, 120.0 * sc, rel_head(img_cx, 128.0), 3, 3, None));
        }

        // 10. 可选双麻花辫/侧发
        if let Some(ref bl) = self.assets.braid_l {
            p.add_part(make_part("braid_L", Some("head_root"), 7.5, bl, 76.0 * sc, 276.0 * sc, rel_head(88.0, 388.0), 2, 4, None));
        }
        if let Some(ref br) = self.assets.braid_r {
            p.add_part(make_part("braid_R", Some("head_root"), 7.5, br, 76.0 * sc, 276.0 * sc, rel_head(280.0, 388.0), 2, 4, None));
        }

        // ================= 自动标准 2.5D 参数绑定（使用安全倍率语义 ScaleXMul / ScaleYMul） =================
        let mut p_breath = PuppetParam::new_1d("Breath", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
        p_breath.bindings.push(ParamBinding::translate_y("torso_neck", vec![0.0, -4.5 * sc]));
        p_breath.bindings.push(ParamBinding::scale_y_mul("torso_neck", vec![1.0, 1.016]));
        // 2×2 柔体呼吸网格形变：肩部与胸口丝带随吸气自然微抬舒展，消除平面卡片僵硬感
        let torso_neutral = vec![[0.0f32, 0.0]; 9];
        let torso_inhale = vec![
            [-2.4 * sc, -3.6 * sc], [0.0, -4.2 * sc], [2.4 * sc, -3.6 * sc],
            [-3.2 * sc, -1.8 * sc], [0.0, -2.2 * sc], [3.2 * sc, -1.8 * sc],
            [0.0, 0.0],             [0.0, 0.0],        [0.0, 0.0],
        ];
        p_breath.bindings.push(ParamBinding::deform_mesh("torso_neck", vec![torso_neutral, torso_inhale]));
        p_breath.bindings.push(ParamBinding::translate_y("head_root", vec![0.0, -4.0 * sc]));
        p.add_param(p_breath);

        let mut p_yaw = PuppetParam::new_1d("HeadYaw", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        let mut head_left = vec![[0.0f32, 0.0]; 25];
        let mut head_right = vec![[0.0f32, 0.0]; 25];
        for r in 0..5 {
            let vr = r as f32 / 4.0;
            let cheek_w = (vr * std::f32::consts::PI).sin();
            for c in 0..5 {
                let vc = (c as f32 / 4.0) * 2.0 - 1.0;
                let dx_r = (7.5 * (1.0 - vc.abs() * 0.65) - vc * 4.5 * cheek_w) * sc;
                let dy_r = (vc * 2.5 * cheek_w) * sc;
                head_right[r * 5 + c] = [dx_r, dy_r];
                head_left[r * 5 + c] = [-dx_r, -dy_r];
            }
        }
        p_yaw.bindings.push(ParamBinding::deform_mesh("head_base", vec![head_left, vec![[0.0, 0.0]; 25], head_right]));
        if self.assets.back_hair.is_some() {
            p_yaw.bindings.push(ParamBinding::translate_x("back_hair", vec![8.5 * sc, 0.0, -8.5 * sc]));
        }
        p_yaw.bindings.push(ParamBinding::translate_x("sclera_L", vec![-9.5 * sc, 0.0, 9.0 * sc]));
        p_yaw.bindings.push(ParamBinding::translate_x("sclera_R", vec![-9.0 * sc, 0.0, 9.5 * sc]));
        p_yaw.bindings.push(ParamBinding::scale_x_mul("sclera_L", vec![0.92, 1.0, 1.04]));
        p_yaw.bindings.push(ParamBinding::scale_x_mul("sclera_R", vec![1.04, 1.0, 0.92]));
        if self.assets.brow_l.is_some() {
            p_yaw.bindings.push(ParamBinding::translate_x("brow_L", vec![-9.5 * sc, 0.0, 9.0 * sc]));
        }
        if self.assets.brow_r.is_some() {
            p_yaw.bindings.push(ParamBinding::translate_x("brow_R", vec![-9.0 * sc, 0.0, 9.5 * sc]));
        }
        p_yaw.bindings.push(ParamBinding::translate_x("mouth", vec![-10.5 * sc, 0.0, 10.5 * sc]));
        if self.assets.bangs_front.is_some() {
            p_yaw.bindings.push(ParamBinding::translate_x("bangs_front", vec![-12.5 * sc, 0.0, 12.5 * sc]));
        }
        if self.assets.braid_l.is_some() {
            p_yaw.bindings.push(ParamBinding::translate_x("braid_L", vec![-2.5 * sc, 0.0, 7.0 * sc]));
        }
        if self.assets.braid_r.is_some() {
            p_yaw.bindings.push(ParamBinding::translate_x("braid_R", vec![-7.0 * sc, 0.0, 2.5 * sc]));
        }
        p.add_param(p_yaw);

        let mut p_pitch = PuppetParam::new_1d("HeadPitch", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        p_pitch.bindings.push(ParamBinding::translate_y("head_root", vec![5.5 * sc, 0.0, -9.5 * sc]));
        p_pitch.bindings.push(ParamBinding::translate_y("sclera_L", vec![3.5 * sc, 0.0, -5.0 * sc]));
        p_pitch.bindings.push(ParamBinding::translate_y("sclera_R", vec![3.5 * sc, 0.0, -5.0 * sc]));
        if self.assets.brow_l.is_some() {
            p_pitch.bindings.push(ParamBinding::translate_y("brow_L", vec![3.0 * sc, 0.0, -6.5 * sc]));
        }
        if self.assets.brow_r.is_some() {
            p_pitch.bindings.push(ParamBinding::translate_y("brow_R", vec![3.0 * sc, 0.0, -6.5 * sc]));
        }
        p_pitch.bindings.push(ParamBinding::translate_y("mouth", vec![3.0 * sc, 0.0, -4.5 * sc]));
        if self.assets.bangs_front.is_some() {
            p_pitch.bindings.push(ParamBinding::translate_y("bangs_front", vec![4.0 * sc, 0.0, -6.0 * sc]));
        }
        p.add_param(p_pitch);

        let mut p_roll = PuppetParam::new_1d("HeadRoll", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        p_roll.bindings.push(ParamBinding::rotate_deg("head_root", vec![-9.0, 0.0, 9.0]));
        p_roll.bindings.push(ParamBinding::rotate_deg("torso_neck", vec![-2.6, 0.0, 2.6]));
        p.add_param(p_roll);

        let mut p_ex = PuppetParam::new_1d("EyeBallX", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        p_ex.bindings.push(ParamBinding::translate_x("iris_L", vec![-7.0 * sc, 0.0, 7.0 * sc]));
        p_ex.bindings.push(ParamBinding::translate_x("iris_R", vec![-7.0 * sc, 0.0, 7.0 * sc]));
        p.add_param(p_ex);

        let mut p_ey = PuppetParam::new_1d("EyeBallY", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        p_ey.bindings.push(ParamBinding::translate_y("iris_L", vec![3.2 * sc, 0.0, -3.2 * sc]));
        p_ey.bindings.push(ParamBinding::translate_y("iris_R", vec![3.2 * sc, 0.0, -3.2 * sc]));
        p.add_param(p_ey);

        let mut p_eo = PuppetParam::new_1d("EyeOpen", 0.0, 1.0, 1.0, vec![0.0, 1.0]);
        p_eo.bindings.push(ParamBinding::translate_y("eyelid_L", vec![lid_drop_y, 0.0]));
        p_eo.bindings.push(ParamBinding::translate_y("eyelid_R", vec![lid_drop_y, 0.0]));
        if self.assets.brow_l.is_some() {
            p_eo.bindings.push(ParamBinding::translate_y("brow_L", vec![4.2 * sc, 0.0]));
        }
        if self.assets.brow_r.is_some() {
            p_eo.bindings.push(ParamBinding::translate_y("brow_R", vec![4.2 * sc, 0.0]));
        }
        p.add_param(p_eo);

        let mut p_sm = PuppetParam::new_1d("MouthSmile", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
        let neutral = vec![[0.0f32, 0.0]; 12];
        let mut smile = vec![[0.0f32, 0.0]; 12];
        for r in 0..3 {
            smile[r * 4] = [-2.8 * sc, -3.8 * sc];
            smile[r * 4 + 3] = [2.8 * sc, -3.8 * sc];
        }
        smile[1] = [0.0, 0.9 * sc];
        smile[2] = [0.0, 0.9 * sc];
        smile[9] = [0.0, 2.4 * sc];
        smile[10] = [0.0, 2.4 * sc];
        p_sm.bindings.push(ParamBinding::deform_mesh("mouth", vec![neutral, smile]));
        if self.assets.brow_l.is_some() {
            p_sm.bindings.push(ParamBinding::translate_y("brow_L", vec![0.0, -2.5 * sc]));
        }
        if self.assets.brow_r.is_some() {
            p_sm.bindings.push(ParamBinding::translate_y("brow_R", vec![0.0, -2.5 * sc]));
        }
        p.add_param(p_sm);

        if self.assets.bangs_front.is_some() {
            let mut p_bangs = PuppetParam::new_1d("PhysBangs", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
            let mut b_neg = vec![[0.0f32, 0.0]; 16];
            let mut b_pos = vec![[0.0f32, 0.0]; 16];
            for r in 0..4 {
                let wgt = (r as f32 / 3.0).powf(1.8);
                for c in 0..4 {
                    b_neg[r * 4 + c] = [-6.5 * sc * wgt, -1.2 * sc * wgt];
                    b_pos[r * 4 + c] = [6.5 * sc * wgt, -1.2 * sc * wgt];
                }
            }
            p_bangs.bindings.push(ParamBinding::deform_mesh("bangs_front", vec![b_neg, vec![[0.0, 0.0]; 16], b_pos]));
            p.add_param(p_bangs);
            p.add_physics(PuppetPhysics {
                id: "phys_bangs".into(),
                driver_part_id: "head_root".into(),
                output_param_id: "PhysBangs".into(),
                stiffness: 13.5,
                damping: 2.4,
                inertia_gain: 1.2,
                wind_strength: self.breeze_strength,
                wind_freq_hz: 0.92,
                wind_phase_rad: 0.2,
            });
        }

        for (present, param_id, part_id, phase) in [
            (self.assets.braid_l.is_some(), "PhysBraidL", "braid_L", 0.0f32),
            (self.assets.braid_r.is_some(), "PhysBraidR", "braid_R", 0.7f32),
        ] {
            if !present {
                continue;
            }
            let amp_x = 24.0 * sc;
            let mut ph = PuppetParam::new_1d(param_id, -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
            ph.bindings.push(ParamBinding::rotate_deg(part_id, vec![-10.5, 0.0, 10.5]));
            let mut def_neg = vec![[0.0f32, 0.0]; 15];
            let mut def_pos = vec![[0.0f32, 0.0]; 15];
            for r in 0..5 {
                let wgt = (r as f32 / 4.0).powf(1.55);
                for c in 0..3 {
                    def_neg[r * 3 + c] = [-amp_x * wgt, -wgt * 5.5 * sc];
                    def_pos[r * 3 + c] = [amp_x * wgt, -wgt * 5.5 * sc];
                }
            }
            ph.bindings.push(ParamBinding::deform_mesh(part_id, vec![def_neg, vec![[0.0, 0.0]; 15], def_pos]));
            p.add_param(ph);
            p.add_physics(PuppetPhysics {
                id: format!("phys_{part_id}"),
                driver_part_id: "head_root".into(),
                output_param_id: param_id.into(),
                stiffness: 9.5,
                damping: 1.9,
                inertia_gain: 1.35,
                wind_strength: self.breeze_strength * 0.9,
                wind_freq_hz: 0.75,
                wind_phase_rad: phase,
            });
        }

        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyframe::Easing;
    use crate::timeline::encode_base64;

    fn solid_rgba_tex(w: u32, h: u32, rgba: [u8; 4]) -> PartTexture {
        let mut buf = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            buf.extend_from_slice(&rgba);
        }
        PartTexture {
            width: w,
            height: h,
            rgba_b64: encode_base64(&buf),
            file_path: None,
        }
    }

    #[test]
    fn param_2d_bilinear_and_clip_mask_work() {
        let mut puppet = Puppet25D::new("eye_test", 120, 120);
        // Sclera mask centered at (60, 60), 40x24
        puppet.add_part(PuppetPart {
            id: "sclera".into(),
            name: "Sclera".into(),
            parent_id: None,
            z_sort: 1.0,
            texture: solid_rgba_tex(40, 24, [255, 255, 255, 255]),
            mesh: PartMesh::grid(40.0, 24.0, 2, 2),
            base_offset: [0.0, 0.0],
            base_rotation_deg: 0.0,
            base_scale: [1.0, 1.0],
            opacity: 1.0,
            blend_mode: BlendMode::SrcOver,
            clip_by_part_id: None,
            visible: true,
        });
        // Iris clipped by sclera
        puppet.add_part(PuppetPart {
            id: "iris".into(),
            name: "Iris".into(),
            parent_id: None,
            z_sort: 2.0,
            texture: solid_rgba_tex(16, 16, [20, 60, 220, 255]),
            mesh: PartMesh::grid(16.0, 16.0, 2, 2),
            base_offset: [0.0, 0.0],
            base_rotation_deg: 0.0,
            base_scale: [1.0, 1.0],
            opacity: 1.0,
            blend_mode: BlendMode::SrcOver,
            clip_by_part_id: Some("sclera".into()),
            visible: true,
        });

        let mut eye_x = PuppetParam::new_1d("EyeBallX", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        eye_x.bindings.push(ParamBinding {
            part_id: "iris".into(),
            target: ParamTarget::TranslateX,
            scalar_values: vec![-25.0, 0.0, 25.0],
            deform_values: vec![],
        });
        puppet.add_param(eye_x);
        puppet.set_param_keyframe("EyeBallX", 0, 0.0, Easing::Linear);
        puppet.set_param_keyframe("EyeBallX", 10, 1.0, Easing::Linear);

        let mut cache = HashMap::new();
        let f0 = puppet.render_frame(0, 24.0, &mut cache);
        let f10 = puppet.render_frame(10, 24.0, &mut cache);
        assert_ne!(f0, f10);

        // At frame 10, iris is shifted +25px right (center at x=85), outside sclera [40..80].
        // Pixel at (85, 60) must remain transparent (clipped by sclera!).
        let idx_outside = (60 * 120 + 85) * 4;
        assert_eq!(f10[idx_outside + 3], 0, "Iris outside sclera must be clipped");
    }

    #[test]
    fn pendulum_physics_generates_lagged_swing() {
        let mut puppet = Puppet25D::new("hair_phys", 100, 100);
        puppet.add_part(PuppetPart {
            id: "head".into(),
            name: "Head".into(),
            parent_id: None,
            z_sort: 0.0,
            texture: PartTexture::default(),
            mesh: PartMesh::default(),
            base_offset: [0.0, 0.0],
            base_rotation_deg: 0.0,
            base_scale: [1.0, 1.0],
            opacity: 1.0,
            blend_mode: BlendMode::SrcOver,
            clip_by_part_id: None,
            visible: true,
        });
        let mut roll = PuppetParam::new_1d("HeadRoll", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        roll.bindings.push(ParamBinding {
            part_id: "head".into(),
            target: ParamTarget::RotateDeg,
            scalar_values: vec![-20.0, 0.0, 20.0],
            deform_values: vec![],
        });
        puppet.add_param(roll);
        puppet.add_param(PuppetParam::new_1d("HairSwing", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]));
        puppet.add_physics(PuppetPhysics {
            id: "hair_chain".into(),
            driver_part_id: "head".into(),
            output_param_id: "HairSwing".into(),
            stiffness: 12.0,
            damping: 2.2,
            inertia_gain: 1.2,
            wind_strength: 0.0,
            wind_freq_hz: 1.0,
            wind_phase_rad: 0.0,
        });
        puppet.set_param_keyframe("HeadRoll", 0, 0.0, Easing::Linear);
        puppet.set_param_keyframe("HeadRoll", 12, 1.0, Easing::EaseOutCubic);

        let p0 = puppet.evaluate_params_with_physics(0, 24.0);
        let p15 = puppet.evaluate_params_with_physics(15, 24.0);
        assert!(p0["HairSwing"][0].abs() < 1e-4);
        assert!(p15["HairSwing"][0].abs() > 0.05, "Head tilt must induce hair swing: {:?}", p15["HairSwing"]);
    }

    #[test]
    fn scale_mul_keeps_identity_at_one_unlike_delta() {
        let mut p = Puppet25D::new("scale_test", 64, 64);
        p.add_part(PuppetPart {
            id: "box".into(),
            name: "Box".into(),
            parent_id: None,
            z_sort: 0.0,
            texture: PartTexture::default(),
            mesh: PartMesh::default(),
            base_offset: [0.0, 0.0],
            base_rotation_deg: 0.0,
            base_scale: [1.0, 1.0],
            opacity: 1.0,
            blend_mode: BlendMode::SrcOver,
            clip_by_part_id: None,
            visible: true,
        });
        let mut prm = PuppetParam::new_1d("Zoom", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        prm.bindings.push(ParamBinding::scale_x_mul("box", vec![0.5, 1.0, 1.5]));
        prm.bindings.push(ParamBinding::scale_y_mul("box", vec![0.8, 1.0, 1.2]));
        p.add_param(prm);

        let vals = p.evaluate_params_with_physics(0, 24.0);
        let deltas = p.evaluate_part_deltas(&vals);
        assert!((deltas["box"].sx - 1.0).abs() < 1e-5, "ScaleXMul(1.0) must be identity, got {}", deltas["box"].sx);
        assert!((deltas["box"].sy - 1.0).abs() < 1e-5, "ScaleYMul(1.0) must be identity, got {}", deltas["box"].sy);
    }

    #[test]
    fn anime_portrait_rig_builder_constructs_valid_topology_and_acting() {
        let assets = AnimePortraitAssets::from_dir("/nonexistent_dir_ok_for_topology_test");
        let mut rig = AnimePortraitRigBuilder::new("Hero", 960, 540, assets).build();
        rig.blink_at(1.0, 24.0);
        rig.turn_head(2.0, 24.0, 0.6, 0.2, -0.3, Easing::EaseInOutCubic);
        rig.look_at(2.0, 24.0, 0.5, 0.1, Easing::EaseOutQuad);
        rig.smile_at(2.5, 24.0, 0.9, Easing::EaseOutQuad);
        rig.add_breath_cycle(4.0, 24.0, 2.0);

        // Verify blink closed frame at 1.0s (frame 24)
        let p24 = rig.evaluate_params_with_physics(24, 24.0);
        assert!((p24["EyeOpen"][0] - 0.0).abs() < 1e-4);
        // Verify sclera_L and iris_L clip ordering
        let sclera_z = rig.parts.iter().find(|x| x.id == "sclera_L").unwrap().z_sort;
        let iris_z = rig.parts.iter().find(|x| x.id == "iris_L").unwrap().z_sort;
        let lid_z = rig.parts.iter().find(|x| x.id == "eyelid_L").unwrap().z_sort;
        assert!(iris_z > sclera_z && lid_z > iris_z);
    }

    #[test]
    fn multiply_part_over_transparent_bg_preserves_source_color() {
        let mut dst = vec![0u8; 4 * 4 * 4];
        let mut src = vec![0u8; 4 * 4 * 4];
        for px in src.chunks_exact_mut(4) {
            px.copy_from_slice(&[200, 120, 60, 255]);
        }
        composite_masked_roi(&mut dst, &src, None, 4, (0, 0, 4, 4), BlendMode::Multiply);
        assert_eq!(&dst[0..4], &[200, 120, 60, 255]);
    }
}
