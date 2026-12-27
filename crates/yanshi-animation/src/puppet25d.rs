//! 参数化 2.5D 分层人偶引擎（Live2D / Inochi2D 架构）。
//!
//! 解决单张合图 `MeshWarp` 的“纸片人果冻晃动”问题：
//! - 支持 12–30+ 解剖拆分部件的层级树（`parent_id`）与动态深度排序（`z_sort`）；
//! - 支持 1D / 2D 参数空间（`HeadYaw`, `HeadPitch`, `HeadRoll`, `EyeBallX/Y`, `EyeOpenL/R`, `MouthSmile`）与精确双线性关键点插值；
//! - 支持参数驱动的**逐顶点网格形变**（`DeformMesh`，用于眨眼、微笑、抬头下颌透视、刘海分缕吹动）与**部件内 Alpha 裁切遮罩**（`clip_by_part_id`，如瞳孔裁切在眼白内）；
//! - 内置确定性多段阻尼摆锤/弹簧物理（`PuppetPhysics`，兼容 Inochi2D `SimplePhysics` 语义），由父部件加速度与风场自动驱动发丝、麻花辫、耳饰的滞后甩动。

use std::collections::HashMap;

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
    #[serde(default)]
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
    ScaleX,
    ScaleY,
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
        tex_cache: &mut HashMap<String, LoadedRgba>,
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
            let verts: Vec<[f32; 2]> = part
                .mesh
                .vertices
                .iter()
                .enumerate()
                .map(|(i, &[vx, vy])| {
                    let (dx, dy) = deform.get(i).copied().map(|v| (v[0], v[1])).unwrap_or((0.0, 0.0));
                    xf.transform_point(vx + dx, vy + dy)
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

        // 缓存已渲染过的裁切遮罩 Alpha，避免重复光栅化同一眼白/脸底遮罩。
        let mut mask_alpha_cache: HashMap<String, Vec<u8>> = HashMap::new();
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
                            let mut m_buf = vec![0u8; (cw as usize) * (ch as usize) * 4];
                            rasterize_textured_mesh(
                                &mut m_buf,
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
                            let alpha: Vec<u8> = m_buf.chunks_exact(4).map(|px| px[3]).collect();
                            mask_alpha_cache.insert(mask_id.clone(), alpha);
                        }
                    }
                }
                if let Some(mask_a) = mask_alpha_cache.get(mask_id) {
                    let mut tmp = vec![0u8; (cw as usize) * (ch as usize) * 4];
                    rasterize_textured_mesh(
                        &mut tmp,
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
                    composite_masked_src_over(&mut out, &tmp, mask_a, part.blend_mode);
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
                let mut tmp = vec![0u8; (cw as usize) * (ch as usize) * 4];
                rasterize_textured_mesh(
                    &mut tmp,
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
                let full_mask = vec![255u8; (cw as usize) * (ch as usize)];
                composite_masked_src_over(&mut out, &tmp, &full_mask, part.blend_mode);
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
    fn transform_point(&self, x: f32, y: f32) -> [f32; 2] {
        let (s, c) = self.rot_rad.sin_cos();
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

fn resolve_part_texture(
    part: &PuppetPart,
    cache: &mut HashMap<String, LoadedRgba>,
) -> Option<LoadedRgba> {
    let key = if let Some(path) = &part.texture.file_path {
        format!("path:{}", path)
    } else if !part.texture.rgba_b64.is_empty() {
        format!("b64:{}", part.id)
    } else {
        return None;
    };
    if let Some(hit) = cache.get(&key) {
        return Some(hit.clone());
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
    let loaded = (*loaded_arc).clone();
    cache.insert(key, loaded.clone());
    Some(loaded)
}

fn composite_masked_src_over(dst: &mut [u8], src: &[u8], mask_a: &[u8], blend: BlendMode) {
    for ((d, s), &ma) in dst
        .chunks_exact_mut(4)
        .zip(src.chunks_exact(4))
        .zip(mask_a.iter())
    {
        if s[3] == 0 || ma == 0 {
            continue;
        }
        let sa = (s[3] as f32 / 255.0) * (ma as f32 / 255.0);
        if sa <= 1e-4 {
            continue;
        }
        let sr = s[0] as f32 / 255.0;
        let sg = s[1] as f32 / 255.0;
        let sb = s[2] as f32 / 255.0;

        let da = d[3] as f32 / 255.0;
        let dr = d[0] as f32 / 255.0;
        let dg = d[1] as f32 / 255.0;
        let db = d[2] as f32 / 255.0;

        let (br, bg, bb) = match blend {
            BlendMode::Multiply => (sr * dr, sg * dg, sb * db),
            BlendMode::Screen => (1.0 - (1.0 - sr) * (1.0 - dr), 1.0 - (1.0 - sg) * (1.0 - dg), 1.0 - (1.0 - sb) * (1.0 - db)),
            BlendMode::Add => ((sr + dr).min(1.0), (sg + dg).min(1.0), (sb + db).min(1.0)),
            _ => (sr, sg, sb),
        };

        let out_a = sa + da * (1.0 - sa);
        if out_a <= 1e-5 {
            continue;
        }
        let inv = 1.0 / out_a;
        let out_r = (br * sa + dr * da * (1.0 - sa)) * inv;
        let out_g = (bg * sa + dg * da * (1.0 - sa)) * inv;
        let out_b = (bb * sa + db * da * (1.0 - sa)) * inv;
        d[0] = (out_r.clamp(0.0, 1.0) * 255.0).round() as u8;
        d[1] = (out_g.clamp(0.0, 1.0) * 255.0).round() as u8;
        d[2] = (out_b.clamp(0.0, 1.0) * 255.0).round() as u8;
        d[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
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
}
