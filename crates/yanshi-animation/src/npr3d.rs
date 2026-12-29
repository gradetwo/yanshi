//! Tier 2 混合管线：3D 二次元三渲二（MToon 卡通着色）引擎 + VRM/GLB2 解析器 + 外部透明序列桥接。
//!
//! 解决纯 2D 纸片物理上无法完成的大角度 3D 运动（如 `ref1` 镜头 9 的 360° 行走转身露双肩包、百褶裙离心飞扬）：
//! - 原生解析标准 **glTF 2.0 / VRM（`.glb` / `.vrm`）** 二进制容器（提取网格、法线、材质色与 VRM Humanoid 骨骼元信息）；
//! - 内置确定性 3D 软件三渲二光栅器（透视投影、Z-Buffer、MToon 双阶赛璐璐明暗、菲涅尔边缘光、反面膨胀墨线描边），输出带 Alpha 通道的 RGBA 画布直接融入 `yanshi-animation` 2D 合成管线；
//! - 同时提供 `import_npr3d_alpha_sequence` 桥接函数，可将 Blender / Three.js 离线渲染的 VRM 透明 PNG 序列一键接入 `BitmapSequence` 并自动配置地面接触阴影与边缘光。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::text_and_fx::{CastShadow, LayerEffects, RimLight};
use crate::timeline::{LoopMode, Track, TrackKind};

/// MToon 风格二次元三渲二材质。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MToonMaterial {
    /// 受光面基色（RGBA 0..255）。
    pub lit_color: [u8; 4],
    /// 暗面阴影色（二次元通常偏冷紫/暖褐，而非简单乘灰）。
    pub shade_color: [u8; 4],
    /// 明暗切分阈值（`N·L` 低于该值切入阴影色，典型 `0.05..0.25`）。
    pub shade_shift: f32,
    /// 描边颜色。
    pub outline_color: [u8; 3],
    /// 描边膨胀厚度（世界单位，0 表示无描边）。
    pub outline_width: f32,
    /// 边缘光强度（`0.0..1.5`）。
    pub rim_strength: f32,
}

impl Default for MToonMaterial {
    fn default() -> Self {
        Self {
            lit_color: [248, 232, 224, 255],
            shade_color: [198, 162, 168, 255],
            shade_shift: 0.12,
            outline_color: [52, 34, 42],
            outline_width: 0.014,
            rim_strength: 0.65,
        }
    }
}

/// 解码后的 2D RGBA8 贴图（供 VRM/GLB2 的 baseColorTexture 使用）。
#[derive(Debug, Clone)]
pub struct Texture2D {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Texture2D {
    #[inline]
    pub fn sample_bilinear(&self, u: f32, v: f32) -> [f32; 4] {
        if self.width == 0 || self.height == 0 || self.rgba.len() < (self.width * self.height * 4) as usize {
            return [255.0, 255.0, 255.0, 255.0];
        }
        let u = u.rem_euclid(1.0);
        let v = v.rem_euclid(1.0);
        let fx = u * (self.width.saturating_sub(1)) as f32;
        let fy = v * (self.height.saturating_sub(1)) as f32;
        let x0 = fx.floor() as u32;
        let y0 = fy.floor() as u32;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;

        let fetch = |x: u32, y: u32| -> [f32; 4] {
            let idx = ((y * self.width + x) * 4) as usize;
            [
                self.rgba[idx] as f32,
                self.rgba[idx + 1] as f32,
                self.rgba[idx + 2] as f32,
                self.rgba[idx + 3] as f32,
            ]
        };
        let c00 = fetch(x0, y0);
        let c10 = fetch(x1, y0);
        let c01 = fetch(x0, y1);
        let c11 = fetch(x1, y1);
        let mut out = [0.0f32; 4];
        for k in 0..4 {
            let top = c00[k] * (1.0 - tx) + c10[k] * tx;
            let bot = c01[k] * (1.0 - tx) + c11[k] * tx;
            out[k] = top * (1.0 - ty) + bot * ty;
        }
        out
    }
}

/// 单个 3D 三角网格子件（支持 UV 贴图、双面材质与平滑顶点法线）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NprMesh3D {
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    #[serde(default)]
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<[u32; 3]>,
    pub material: MToonMaterial,
    #[serde(skip)]
    pub texture: Option<Arc<Texture2D>>,
    #[serde(default)]
    pub double_sided: bool,
    #[serde(default = "default_alpha_cutoff")]
    pub alpha_cutoff: f32,
}

fn default_alpha_cutoff() -> f32 {
    0.35
}

/// glTF 节点局部 TRS 与子层级。
#[derive(Debug, Clone)]
pub struct GltfNode {
    pub name: String,
    pub translation: [f32; 3],
    pub rotation: [f32; 4], // xyzw
    pub scale: [f32; 3],
    pub children: Vec<usize>,
    pub parent: Option<usize>,
}

/// glTF 蒙皮定义（关节节点索引 + 逆绑定矩阵）。
#[derive(Debug, Clone)]
pub struct GltfSkin {
    pub joints: Vec<usize>,
    pub inverse_bind_matrices: Vec<[f32; 16]>,
}

/// 单个网格的蒙皮与表情变形附加数据。
#[derive(Debug, Clone, Default)]
pub struct MeshSkinData {
    pub skin_index: Option<usize>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub blink_deltas: Vec<[f32; 3]>,
    pub happy_deltas: Vec<[f32; 3]>,
}

/// glTF 2.0 动画通道目标属性。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GltfAnimPath {
    Translation,
    Rotation,
    Scale,
}

/// glTF 2.0 动画通道（支持 `.glb` 内嵌动画与外部 `.vrma` 动画文件）。
#[derive(Debug, Clone)]
pub struct GltfAnimChannel {
    pub target_node: usize,
    pub path: GltfAnimPath,
    pub times: Vec<f32>,
    pub values: Vec<[f32; 4]>,
}

/// 解析后的 glTF / VRMA 骨骼动画片段。
#[derive(Debug, Clone)]
pub struct GltfAnimationClip {
    pub name: String,
    pub duration_sec: f32,
    pub channels: Vec<GltfAnimChannel>,
}

/// VRM 1.0 `VRMC_springBone` / VRM 0.x `secondaryAnimation` 弹簧物理关节。
#[derive(Debug, Clone)]
pub struct VrmSpringJoint {
    pub node_index: usize,
    pub stiffness: f32,
    pub drag_force: f32,
    pub gravity_power: f32,
}

/// 头发、丝带、裙摆弹簧物理链。
#[derive(Debug, Clone)]
pub struct VrmSpringChain {
    pub name: String,
    pub joints: Vec<VrmSpringJoint>,
}

/// VRM / GLB2 解析结果（含完整骨骼层级、蒙皮权重、人形映射、表情变形目标、glTF 动画与 SpringBone 物理链）。
#[derive(Debug, Clone)]
pub struct VrmGlbImportResult {
    pub title: String,
    pub author: String,
    pub vrm_version: String,
    pub humanoid_bones: Vec<String>,
    pub humanoid_node_map: HashMap<String, usize>,
    pub nodes: Vec<GltfNode>,
    pub skins: Vec<GltfSkin>,
    pub meshes: Vec<NprMesh3D>,
    pub mesh_skin_data: Vec<MeshSkinData>,
    pub animations: Vec<GltfAnimationClip>,
    pub spring_chains: Vec<VrmSpringChain>,
}

/// 3D 三渲二镜头配置（嵌入 `TrackKind::Npr3DClip`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Npr3DClipSpec {
    pub canvas_w: u32,
    pub canvas_h: u32,
    /// 内置预设场景或外部 `.vrm`/`.glb` 文件路径。
    #[serde(default)]
    pub vrm_path: Option<String>,
    /// 预设表演动作：`"bridge_walk_twirl_360"`（复刻 ref1 镜头9）或 `"turntable_360"`。
    #[serde(default = "default_preset")]
    pub action_preset: String,
    /// 主光源方向（世界空间归一化向量）。
    #[serde(default = "default_light_dir")]
    pub light_dir: [f32; 3],
    /// 边缘光颜色（如日落金橙 `[255, 196, 118]`）。
    #[serde(default = "default_rim_color")]
    pub rim_color: [u8; 3],
    /// 相机垂直视场角（度）。
    #[serde(default = "default_fov")]
    pub fov_deg: f32,
    /// 动画总时长（秒）。
    #[serde(default = "default_duration")]
    pub duration_sec: f32,
    /// 可选场景环境光色温（RGB，可由 `sample_bg_env_tint` 自动采样），让 3D 白衣/皮肤融入夕阳或冷夜背景。
    #[serde(default)]
    pub env_tint: Option<[u8; 3]>,
    /// MToon 赛璐璐阴影对比增益（默认 1.0，推荐 1.15..1.35 强化番剧明暗层次）。
    #[serde(default = "default_shade_boost")]
    pub shade_boost: f32,
    /// 独立相机运镜预设（解耦模型原地自转）：`""`（默认跟随动作）、`"slow_push_in"`、`"over_shoulder_turn"`。
    #[serde(default)]
    pub camera_preset: String,
}

impl Default for Npr3DClipSpec {
    fn default() -> Self {
        Self {
            canvas_w: 960,
            canvas_h: 540,
            vrm_path: None,
            action_preset: default_preset(),
            light_dir: default_light_dir(),
            rim_color: default_rim_color(),
            fov_deg: default_fov(),
            duration_sec: default_duration(),
            env_tint: None,
            shade_boost: default_shade_boost(),
            camera_preset: String::new(),
        }
    }
}

fn default_shade_boost() -> f32 {
    1.0
}

fn default_preset() -> String {
    "bridge_walk_twirl_360".to_string()
}
fn default_light_dir() -> [f32; 3] {
    [-0.58, 0.52, -0.63]
}
fn default_rim_color() -> [u8; 3] {
    [255, 198, 122]
}
fn default_fov() -> f32 {
    34.0
}
fn default_duration() -> f32 {
    4.0
}

/// 外部 3D 工具（Blender / Three.js VRM）导出的透明 PNG 序列一键接入桥接器。
pub fn import_npr3d_alpha_sequence(
    track_id: impl Into<String>,
    frames_dir: impl Into<String>,
    canvas_w: u32,
    canvas_h: u32,
    ground_y_offset: f32,
    rim_color: [u8; 3],
) -> Track {
    let id_str = track_id.into();
    let mut track = Track {
        id: id_str.clone(),
        name: id_str,
        content: TrackKind::BitmapSequence {
            canvas_w,
            canvas_h,
            frames_dir: Some(frames_dir.into()),
            frame_paths: Vec::new(),
            hold: 1,
            loop_mode: LoopMode::HoldLast,
            start_frame_offset: 0,
            time_remap: None,
        },
        ..Track::default()
    };
    track.effects = LayerEffects {
        defringe_strength: 0.65,
        cast_shadow: Some(CastShadow {
            skew_x: 0.42,
            scale_y: 0.24,
            offset_y: ground_y_offset,
            opacity: 0.52,
            blur_px: 5.0,
            color: [28, 22, 34, 255],
        }),
        rim_light: Some(RimLight {
            angle_deg: -35.0,
            follow_point_light: false,
            color: [rim_color[0], rim_color[1], rim_color[2], 215],
            width_px: 3.5,
            intensity: 0.95,
        }),
        ..LayerEffects::default()
    };
    track
}

/// 从磁盘加载并解析标准 `.vrm` 或 `.glb` (glTF 2.0 binary) 文件。
pub fn import_glb_vrm_file(path: impl AsRef<Path>) -> Result<VrmGlbImportResult, String> {
    let bytes = std::fs::read(path.as_ref())
        .map_err(|e| format!("读取 VRM/GLB 文件失败 ({}): {e}", path.as_ref().display()))?;
    import_glb_vrm_bytes(&bytes)
}

fn load_vrm_cached(path: &str) -> Option<Arc<VrmGlbImportResult>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<VrmGlbImportResult>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(path) {
            return Some(Arc::clone(hit));
        }
    }
    let loaded = import_glb_vrm_file(path).ok()?;
    let arc = Arc::new(loaded);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(path.to_string(), Arc::clone(&arc));
    }
    Some(arc)
}

/// 解析标准 GLB2 / VRM 字节流（零额外依赖）。
pub fn import_glb_vrm_bytes(data: &[u8]) -> Result<VrmGlbImportResult, String> {
    if data.len() < 20 {
        return Err("GLB/VRM 文件过短".to_string());
    }
    let magic = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    let version = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    if magic != 0x46546C67 || version != 2 {
        return Err("无效的 GLB2/VRM 魔数或版本（需要 glTF v2）".to_string());
    }

    let mut cursor = 12usize;
    let mut json_chunk: Option<&[u8]> = None;
    let mut bin_chunk: Option<&[u8]> = None;

    while cursor + 8 <= data.len() {
        let chunk_len = u32::from_le_bytes([
            data[cursor],
            data[cursor + 1],
            data[cursor + 2],
            data[cursor + 3],
        ]) as usize;
        let chunk_type = u32::from_le_bytes([
            data[cursor + 4],
            data[cursor + 5],
            data[cursor + 6],
            data[cursor + 7],
        ]);
        cursor += 8;
        if cursor + chunk_len > data.len() {
            break;
        }
        let slice = &data[cursor..cursor + chunk_len];
        match chunk_type {
            0x4E4F534A => json_chunk = Some(slice), // JSON
            0x004E4942 => bin_chunk = Some(slice),  // BIN
            _ => {}
        }
        cursor += chunk_len;
    }

    let json_bytes = json_chunk.ok_or_else(|| "GLB/VRM 缺少 JSON 块".to_string())?;
    let root: Value = serde_json::from_slice(json_bytes)
        .map_err(|e| format!("GLB/VRM JSON 解析失败: {e}"))?;
    let bin = bin_chunk.unwrap_or(&[]);

    // 读取 VRM 0.x (`extensions.VRM`) 或 VRM 1.0 (`extensions.VRMC_vrm`) 元信息
    let mut title = "GLB Model".to_string();
    let mut author = String::new();
    let mut vrm_version = "glTF 2.0".to_string();
    let mut humanoid_bones = Vec::new();
    let mut humanoid_node_map: HashMap<String, usize> = HashMap::new();
    let mut blink_target_idx: Option<usize> = None;
    let mut happy_target_idx: Option<usize> = None;

    if let Some(ext) = root.get("extensions") {
        if let Some(vrm0) = ext.get("VRM") {
            vrm_version = "VRM 0.x".to_string();
            if let Some(meta) = vrm0.get("meta") {
                if let Some(t) = meta.get("title").and_then(|v| v.as_str()) {
                    title = t.to_string();
                }
                if let Some(a) = meta.get("author").and_then(|v| v.as_str()) {
                    author = a.to_string();
                }
            }
            if let Some(bones) = vrm0
                .get("humanoid")
                .and_then(|h| h.get("humanBones"))
                .and_then(|b| b.as_array())
            {
                for b in bones {
                    if let Some(bn) = b.get("bone").and_then(|v| v.as_str()) {
                        humanoid_bones.push(bn.to_string());
                        if let Some(ni) = b.get("node").and_then(|v| v.as_u64()) {
                            humanoid_node_map.insert(bn.to_string(), ni as usize);
                        }
                    }
                }
            }
        } else if let Some(vrm1) = ext.get("VRMC_vrm") {
            vrm_version = "VRM 1.0".to_string();
            if let Some(meta) = vrm1.get("meta") {
                if let Some(t) = meta.get("name").and_then(|v| v.as_str()) {
                    title = t.to_string();
                }
            }
            if let Some(bones) = vrm1
                .get("humanoid")
                .and_then(|h| h.get("humanBones"))
                .and_then(|b| b.as_object())
            {
                for (bk, bv) in bones {
                    humanoid_bones.push(bk.clone());
                    if let Some(ni) = bv.get("node").and_then(|v| v.as_u64()) {
                        humanoid_node_map.insert(bk.clone(), ni as usize);
                    }
                }
            }
            if let Some(preset) = vrm1.get("expressions").and_then(|e| e.get("preset")) {
                blink_target_idx = preset
                    .get("blink")
                    .and_then(|e| e.get("morphTargetBinds"))
                    .and_then(|b| b.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|m| m.get("index"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                happy_target_idx = preset
                    .get("happy")
                    .and_then(|e| e.get("morphTargetBinds"))
                    .and_then(|b| b.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|m| m.get("index"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
            }
        }
    }

    let accessors = root.get("accessors").and_then(|v| v.as_array());
    let buffer_views = root.get("bufferViews").and_then(|v| v.as_array());
    let materials = root.get("materials").and_then(|v| v.as_array());
    let textures_json = root.get("textures").and_then(|v| v.as_array());
    let images_json = root.get("images").and_then(|v| v.as_array());

    // 预解码 GLB/VRM 内嵌 PNG/JPEG 贴图（零额外依赖，直接复用 yanshi-render 解码器）
    let mut decoded_images: Vec<Option<Arc<Texture2D>>> = Vec::new();
    if let (Some(imgs), Some(bvs)) = (images_json, buffer_views) {
        decoded_images.reserve(imgs.len());
        for img_val in imgs {
            let decoded = img_val
                .get("bufferView")
                .and_then(|v| v.as_u64())
                .and_then(|bv_i| bvs.get(bv_i as usize))
                .and_then(|bv| {
                    let off = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    let len = bv.get("byteLength").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    if off + len > bin.len() {
                        return None;
                    }
                    let slice = &bin[off..off + len];
                    let mime = img_val.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
                    let res = if mime.contains("jpeg") || mime.contains("jpg") {
                        yanshi_render::jpeg::decode_jpeg(slice)
                    } else {
                        yanshi_render::png::decode_png(slice)
                            .or_else(|| yanshi_render::jpeg::decode_jpeg(slice))
                    };
                    res.map(|(w, h, rgba)| Arc::new(Texture2D { width: w, height: h, rgba }))
                });
            decoded_images.push(decoded);
        }
    }

    // 解析 glTF 节点树与 mesh->skin 归属
    let mut nodes: Vec<GltfNode> = Vec::new();
    let mut mesh_to_skin: HashMap<usize, usize> = HashMap::new();
    if let Some(narr) = root.get("nodes").and_then(|v| v.as_array()) {
        nodes.reserve(narr.len());
        for nd in narr {
            let name = nd.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let t = nd.get("translation").and_then(|v| v.as_array()).map(|a| [
                a.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                a.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
            ]).unwrap_or([0.0, 0.0, 0.0]);
            let r = nd.get("rotation").and_then(|v| v.as_array()).map(|a| [
                a.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                a.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                a.get(3).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
            ]).unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let s = nd.get("scale").and_then(|v| v.as_array()).map(|a| [
                a.first().and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                a.get(1).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                a.get(2).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
            ]).unwrap_or([1.0, 1.0, 1.0]);
            let children: Vec<usize> = nd.get("children").and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_u64().map(|x| x as usize)).collect())
                .unwrap_or_default();
            if let (Some(mi), Some(si)) = (
                nd.get("mesh").and_then(|v| v.as_u64()),
                nd.get("skin").and_then(|v| v.as_u64()),
            ) {
                mesh_to_skin.insert(mi as usize, si as usize);
            }
            nodes.push(GltfNode { name, translation: t, rotation: r, scale: s, children, parent: None });
        }
        for pi in 0..nodes.len() {
            let ch = nodes[pi].children.clone();
            for ci in ch {
                if ci < nodes.len() {
                    nodes[ci].parent = Some(pi);
                }
            }
        }
    }

    // 解析 glTF skins（joints + inverseBindMatrices）
    let mut skins: Vec<GltfSkin> = Vec::new();
    if let (Some(sarr), Some(accs), Some(bvs)) = (
        root.get("skins").and_then(|v| v.as_array()),
        accessors,
        buffer_views,
    ) {
        for sk in sarr {
            let joints: Vec<usize> = sk.get("joints").and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_u64().map(|x| x as usize)).collect())
                .unwrap_or_default();
            let ibm = sk.get("inverseBindMatrices").and_then(|v| v.as_u64())
                .map(|acc_i| read_accessor_mat4(accs, bvs, bin, acc_i as usize))
                .unwrap_or_default();
            skins.push(GltfSkin { joints, inverse_bind_matrices: ibm });
        }
    }

    let mut meshes = Vec::new();
    let mut mesh_skin_data: Vec<MeshSkinData> = Vec::new();

    if let (Some(mesh_arr), Some(accs), Some(bvs)) = (
        root.get("meshes").and_then(|v| v.as_array()),
        accessors,
        buffer_views,
    ) {
        for (mi, m_val) in mesh_arr.iter().enumerate() {
            let m_name = m_val
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("mesh_{mi}"));
            let Some(prims) = m_val.get("primitives").and_then(|v| v.as_array()) else {
                continue;
            };
            for prim in prims {
                let Some(pos_acc) = prim
                    .get("attributes")
                    .and_then(|a| a.get("POSITION"))
                    .and_then(|v| v.as_u64())
                else {
                    continue;
                };
                let positions = read_accessor_vec3(accs, bvs, bin, pos_acc as usize);
                if positions.is_empty() {
                    continue;
                }
                let mut normals = prim
                    .get("attributes")
                    .and_then(|a| a.get("NORMAL"))
                    .and_then(|v| v.as_u64())
                    .map(|idx| read_accessor_vec3(accs, bvs, bin, idx as usize))
                    .unwrap_or_default();

                let uvs = prim
                    .get("attributes")
                    .and_then(|a| a.get("TEXCOORD_0"))
                    .and_then(|v| v.as_u64())
                    .map(|idx| read_accessor_vec2(accs, bvs, bin, idx as usize))
                    .unwrap_or_default();

                let indices = if let Some(idx_acc) = prim.get("indices").and_then(|v| v.as_u64()) {
                    read_accessor_indices(accs, bvs, bin, idx_acc as usize)
                } else {
                    (0..(positions.len() / 3))
                        .map(|t| [(t * 3) as u32, (t * 3 + 1) as u32, (t * 3 + 2) as u32])
                        .collect()
                };

                if normals.len() != positions.len() {
                    normals = compute_smooth_normals(&positions, &indices);
                }

                let mut mat = MToonMaterial {
                    lit_color: [255, 255, 255, 255],
                    shade_color: [204, 188, 214, 255],
                    shade_shift: 0.08,
                    outline_color: [44, 28, 36],
                    outline_width: 0.0,
                    rim_strength: 0.42,
                };
                let mut texture: Option<Arc<Texture2D>> = None;
                let mut double_sided = false;
                let mut alpha_cutoff = 0.35f32;

                if let (Some(mat_idx), Some(mats)) = (
                    prim.get("material").and_then(|v| v.as_u64()),
                    materials,
                ) {
                    if let Some(m) = mats.get(mat_idx as usize) {
                        double_sided = m.get("doubleSided").and_then(|v| v.as_bool()).unwrap_or(false);
                        alpha_cutoff = m.get("alphaCutoff").and_then(|v| v.as_f64()).unwrap_or(0.35) as f32;

                        if let Some(pbr) = m.get("pbrMetallicRoughness") {
                            if let Some(c) = pbr.get("baseColorFactor").and_then(|v| v.as_array()) {
                                if c.len() >= 3 {
                                    let r = (c[0].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) * 255.0) as u8;
                                    let g = (c[1].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) * 255.0) as u8;
                                    let b = (c[2].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) * 255.0) as u8;
                                    mat.lit_color = [r, g, b, 255];
                                    mat.shade_color = [
                                        (r as f32 * 0.78) as u8,
                                        (g as f32 * 0.74) as u8,
                                        (b as f32 * 0.84) as u8,
                                        255,
                                    ];
                                }
                            }
                            if let Some(tex_idx) = pbr
                                .get("baseColorTexture")
                                .and_then(|t| t.get("index"))
                                .and_then(|v| v.as_u64())
                            {
                                if let Some(src_idx) = textures_json
                                    .and_then(|ts| ts.get(tex_idx as usize))
                                    .and_then(|t| t.get("source"))
                                    .and_then(|v| v.as_u64())
                                {
                                    if let Some(Some(img_arc)) = decoded_images.get(src_idx as usize) {
                                        texture = Some(Arc::clone(img_arc));
                                    }
                                }
                            }
                        }

                        // 解析 VRM 1.0 `VRMC_materials_mtoon` 阴影色与描边参数
                        if let Some(mtoon) = m
                            .get("extensions")
                            .and_then(|e| e.get("VRMC_materials_mtoon"))
                        {
                            if let Some(sc) = mtoon.get("shadeColorFactor").and_then(|v| v.as_array()) {
                                if sc.len() >= 3 {
                                    // 线性空间近似转 sRGB 系数，避免暗面发灰
                                    let to_u8 = |x: f64| -> u8 {
                                        (x.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8
                                    };
                                    mat.shade_color = [
                                        to_u8(sc[0].as_f64().unwrap_or(0.8)),
                                        to_u8(sc[1].as_f64().unwrap_or(0.75)),
                                        to_u8(sc[2].as_f64().unwrap_or(0.85)),
                                        255,
                                    ];
                                }
                            }
                            if let Some(ow) = mtoon.get("outlineWidthFactor").and_then(|v| v.as_f64()) {
                                // 柔和限制描边宽度，防止人脸/眼线被反面膨胀糊黑
                                mat.outline_width = (ow as f32 * 1.8).clamp(0.0, 0.0035);
                            }
                            if let Some(oc) = mtoon.get("outlineColorFactor").and_then(|v| v.as_array()) {
                                if oc.len() >= 3 {
                                    mat.outline_color = [
                                        (oc[0].as_f64().unwrap_or(0.15).clamp(0.0, 1.0) * 255.0) as u8,
                                        (oc[1].as_f64().unwrap_or(0.10).clamp(0.0, 1.0) * 255.0) as u8,
                                        (oc[2].as_f64().unwrap_or(0.14).clamp(0.0, 1.0) * 255.0) as u8,
                                    ];
                                }
                            }
                        }

                        // 眼线/眉毛/眼白/瞳孔/高光不加外扩描边且降低边缘光
                        let mat_name = m.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        if mat_name.contains("Eye") || mat_name.contains("Brow") || mat_name.contains("Mouth") {
                            mat.outline_width = 0.0;
                            mat.rim_strength = 0.08;
                            mat.shade_shift = -0.35;
                        }
                    }
                }

                let joints = prim
                    .get("attributes")
                    .and_then(|a| a.get("JOINTS_0"))
                    .and_then(|v| v.as_u64())
                    .map(|idx| read_accessor_u16_vec4(accs, bvs, bin, idx as usize))
                    .unwrap_or_default();
                let weights = prim
                    .get("attributes")
                    .and_then(|a| a.get("WEIGHTS_0"))
                    .and_then(|v| v.as_u64())
                    .map(|idx| read_accessor_vec4(accs, bvs, bin, idx as usize))
                    .unwrap_or_default();
                let targets = prim.get("targets").and_then(|v| v.as_array());
                let blink_deltas = blink_target_idx
                    .and_then(|ti| targets.and_then(|ts| ts.get(ti)))
                    .and_then(|t| t.get("POSITION"))
                    .and_then(|v| v.as_u64())
                    .map(|acc_i| read_accessor_vec3(accs, bvs, bin, acc_i as usize))
                    .unwrap_or_default();
                let happy_deltas = happy_target_idx
                    .and_then(|ti| targets.and_then(|ts| ts.get(ti)))
                    .and_then(|t| t.get("POSITION"))
                    .and_then(|v| v.as_u64())
                    .map(|acc_i| read_accessor_vec3(accs, bvs, bin, acc_i as usize))
                    .unwrap_or_default();

                // 外部 VRM 关闭粗糙的反面膨胀描边（避免腋下/发缝发黑），改用柔和屏幕空间边缘墨线！
                mat.outline_width = 0.0;

                meshes.push(NprMesh3D {
                    name: m_name.clone(),
                    positions,
                    normals,
                    uvs,
                    indices,
                    material: mat,
                    texture,
                    double_sided,
                    alpha_cutoff,
                });
                mesh_skin_data.push(MeshSkinData {
                    skin_index: mesh_to_skin.get(&mi).copied(),
                    joints,
                    weights,
                    blink_deltas,
                    happy_deltas,
                });
            }
        }
    }

    // 解析 glTF 2.0 骨骼动画片段（animations）
    let mut animations: Vec<GltfAnimationClip> = Vec::new();
    if let (Some(anims), Some(accs), Some(bvs)) = (
        root.get("animations").and_then(|v| v.as_array()),
        accessors,
        buffer_views,
    ) {
        for (ai, anim) in anims.iter().enumerate() {
            let name = anim
                .get("name")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("anim_{ai}"));
            let samplers = anim.get("samplers").and_then(|v| v.as_array());
            let channels_json = anim.get("channels").and_then(|v| v.as_array());
            let mut channels = Vec::new();
            let mut duration_sec = 0.0f32;
            if let (Some(samplers), Some(channels_json)) = (samplers, channels_json) {
                for ch in channels_json {
                    let Some(si) = ch.get("sampler").and_then(|v| v.as_u64()).map(|u| u as usize) else { continue };
                    let Some(target) = ch.get("target") else { continue };
                    let Some(target_node) = target.get("node").and_then(|v| v.as_u64()).map(|u| u as usize) else { continue };
                    let path = match target.get("path").and_then(|v| v.as_str()) {
                        Some("translation") => GltfAnimPath::Translation,
                        Some("rotation") => GltfAnimPath::Rotation,
                        Some("scale") => GltfAnimPath::Scale,
                        _ => continue,
                    };
                    let Some(smp) = samplers.get(si) else { continue };
                    let Some(in_acc) = smp.get("input").and_then(|v| v.as_u64()).map(|u| u as usize) else { continue };
                    let Some(out_acc) = smp.get("output").and_then(|v| v.as_u64()).map(|u| u as usize) else { continue };
                    let times = read_accessor_scalar_f32(accs, bvs, bin, in_acc);
                    if times.is_empty() {
                        continue;
                    }
                    if let Some(&t_max) = times.last() {
                        duration_sec = duration_sec.max(t_max);
                    }
                    let values: Vec<[f32; 4]> = match path {
                        GltfAnimPath::Rotation => read_accessor_vec4(accs, bvs, bin, out_acc),
                        GltfAnimPath::Translation | GltfAnimPath::Scale => read_accessor_vec3(accs, bvs, bin, out_acc)
                            .into_iter()
                            .map(|v| [v[0], v[1], v[2], 1.0])
                            .collect(),
                    };
                    if !values.is_empty() {
                        channels.push(GltfAnimChannel { target_node, path, times, values });
                    }
                }
            }
            if !channels.is_empty() {
                animations.push(GltfAnimationClip { name, duration_sec, channels });
            }
        }
    }

    // 解析 VRM 1.0 VRMC_springBone 与 VRM 0.x secondaryAnimation 弹簧物理链
    let mut spring_chains: Vec<VrmSpringChain> = Vec::new();
    if let Some(springs) = root
        .pointer("/extensions/VRMC_springBone/springs")
        .and_then(|v| v.as_array())
    {
        for (si, sp) in springs.iter().enumerate() {
            let name = sp
                .get("name")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("spring_{si}"));
            let mut joints = Vec::new();
            if let Some(jarr) = sp.get("joints").and_then(|v| v.as_array()) {
                for j in jarr {
                    if let Some(ni) = j.get("node").and_then(|v| v.as_u64()).map(|u| u as usize) {
                        joints.push(VrmSpringJoint {
                            node_index: ni,
                            stiffness: j.get("stiffness").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                            drag_force: j.get("dragForce").and_then(|v| v.as_f64()).unwrap_or(0.4) as f32,
                            gravity_power: j.get("gravityPower").and_then(|v| v.as_f64()).unwrap_or(0.1) as f32,
                        });
                    }
                }
            }
            if !joints.is_empty() {
                spring_chains.push(VrmSpringChain { name, joints });
            }
        }
    } else if let Some(groups) = root
        .pointer("/extensions/VRM/secondaryAnimation/boneGroups")
        .and_then(|v| v.as_array())
    {
        for (gi, bg) in groups.iter().enumerate() {
            let name = bg
                .get("comment")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("vrm0_spring_{gi}"));
            let stiffness = bg.get("stiffiness").or_else(|| bg.get("stiffness")).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
            let drag = bg.get("dragForce").and_then(|v| v.as_f64()).unwrap_or(0.4) as f32;
            let grav = bg.get("gravityPower").and_then(|v| v.as_f64()).unwrap_or(0.1) as f32;
            let mut joints = Vec::new();
            if let Some(bones) = bg.get("bones").and_then(|v| v.as_array()) {
                for b in bones {
                    if let Some(ni) = b.as_u64().map(|u| u as usize) {
                        joints.push(VrmSpringJoint { node_index: ni, stiffness, drag_force: drag, gravity_power: grav });
                    }
                }
            }
            if !joints.is_empty() {
                spring_chains.push(VrmSpringChain { name, joints });
            }
        }
    }

    Ok(VrmGlbImportResult {
        title,
        author,
        vrm_version,
        humanoid_bones,
        humanoid_node_map,
        nodes,
        skins,
        meshes,
        mesh_skin_data,
        animations,
        spring_chains,
    })
}

/// 渲染 `Npr3DClipSpec` 的指定帧到带 Alpha 通道的 RGBA8 画布。
pub fn render_npr3d_clip_frame(spec: &Npr3DClipSpec, frame: u32, fps: f32) -> Vec<u8> {
    let cw = spec.canvas_w;
    let ch = spec.canvas_h;
    if cw == 0 || ch == 0 {
        return Vec::new();
    }
    let t_sec = frame as f32 / fps.max(1.0);
    let dur = spec.duration_sec.max(0.5);
    let u = (t_sec / dur).clamp(0.0, 1.0);

    // 若提供了外部 .vrm/.glb 文件且可读，则渲染外部 VRM 模型的 360° 旋转；
    // 否则渲染内置的完整 3D 二次元少女角色（含步态、360°转身露背包、离心飞扬百褶裙与双麻花辫）。
    if let Some(path) = &spec.vrm_path {
        if let Some(loaded) = load_vrm_cached(path) {
            if !loaded.meshes.is_empty() {
                // 计算 VRM 包围盒实现自适应取景（任何身高/原点的 VRM 都能居中满幅）
                let mut min_y = f32::INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                for m in &loaded.meshes {
                    for p in &m.positions {
                        min_y = min_y.min(p[1]);
                        max_y = max_y.max(p[1]);
                    }
                }
                let height = (max_y - min_y).max(0.5);
                let center_y = 0.5 * (min_y + max_y);

                // VRM 1.0 默认面朝 +Z，VRM 0.x 默认面朝 -Z
                let base_yaw = if loaded.vrm_version.contains("0.") {
                    std::f32::consts::PI
                } else {
                    0.0
                };
                let smooth_u = u * u * (3.0 - 2.0 * u);
                let is_portrait = spec.action_preset == "portrait_turn";
                let is_walk = spec.action_preset == "bridge_walk_twirl_360"
                    || spec.action_preset == "walk_cycle"
                    || spec.action_preset == "walk_toward_camera";
                let is_idle_lookback = spec.action_preset == "relaxed_idle_lookback";

                // 角色自身朝向与相机运镜解耦：自然回头/缓推镜头不再让角色原地像手办一样转圈
                let (yaw, mut cam_x, mut cam_y, target_y, mut cam_dist, bob_y) = if is_portrait {
                    let swing = (u * std::f32::consts::TAU).sin() * 0.42;
                    (
                        base_yaw + swing,
                        0.0,
                        min_y + height * 0.78,
                        min_y + height * 0.77,
                        height * 0.78,
                        (t_sec * 2.2).sin() * 0.008,
                    )
                } else if is_idle_lookback {
                    // 三分之四自然站姿 -> 轻柔微转身面向镜头，配合电影感缓推镜头
                    let body_yaw = base_yaw + 0.48 - smooth_u * 0.34;
                    (
                        body_yaw,
                        -0.10 + smooth_u * 0.14,
                        center_y + height * 0.04,
                        center_y + height * 0.01,
                        height * (1.96 - smooth_u * 0.12),
                        (t_sec * 2.0).sin() * 0.006,
                    )
                } else if spec.action_preset == "walk_toward_camera" {
                    (
                        base_yaw + 0.14,
                        -0.06 + smooth_u * 0.12,
                        center_y + height * 0.06,
                        center_y + height * 0.03,
                        height * (2.08 - smooth_u * 0.34),
                        (t_sec * 5.2).sin().abs() * 0.016,
                    )
                } else {
                    (
                        base_yaw + smooth_u * std::f32::consts::TAU,
                        0.0,
                        center_y + height * 0.05,
                        center_y + height * 0.02,
                        height * 1.92,
                        (t_sec * 4.5).sin().abs() * 0.015,
                    )
                };

                // 独立相机运镜覆盖
                if spec.camera_preset == "slow_push_in" {
                    cam_dist *= 1.0 - smooth_u * 0.10;
                    cam_y += smooth_u * height * 0.02;
                } else if spec.camera_preset == "over_shoulder_turn" {
                    cam_x = -0.22 + smooth_u * 0.36;
                    cam_dist *= 0.92 - smooth_u * 0.08;
                }

                // 真实骨骼蒙皮 + 人形骨骼动画（自然垂臂/微屈肘/重心偏移/回头微笑）+ 3D 眨眼/微笑表情变形
                let skinned = evaluate_vrm_skinned_pose(&loaded, t_sec, u, is_walk, is_portrait, is_idle_lookback);
                let rotated: Vec<NprMesh3D> = skinned
                    .into_iter()
                    .map(|mut c| {
                        transform_mesh(&mut c, [0.0, bob_y, 0.0], [0.0, yaw, 0.0], [1.0, 1.0, 1.0]);
                        c
                    })
                    .collect();
                return rasterize_npr3d_meshes_ex(
                    cw,
                    ch,
                    &rotated,
                    [cam_x, cam_y, cam_dist],
                    [0.0, target_y, 0.0],
                    spec.fov_deg,
                    normalize3(spec.light_dir),
                    spec.rim_color,
                    spec.env_tint,
                    spec.shade_boost,
                );
            }
        }
    }

    let meshes = build_anime_girl_walk_twirl_meshes(t_sec, u);
    // 随步伐轻微平移，让角色从画左迈步走到画面中右再完成 360° 转身面向镜头。
    let cam_x = -0.35 + u * 0.70;
    rasterize_npr3d_meshes(
        cw,
        ch,
        &meshes,
        [cam_x, 1.02, 3.35],
        [cam_x + 0.05, 0.96, 0.0],
        spec.fov_deg,
        normalize3(spec.light_dir),
        spec.rim_color,
    )
}

/// 生成完整 3D 二次元校服少女（复刻 ref1 镜头 9：侧身迈步 → 180° 露出背面双肩包 → 360° 转身面向镜头 + 百褶裙离心飞扬 + 双辫甩动）。
pub fn build_anime_girl_walk_twirl_meshes(t_sec: f32, u: f32) -> Vec<NprMesh3D> {
    let mut meshes = Vec::new();

    // 动作编排：
    // 0.00..0.42: 侧身向右行走（yaw = +90°），标准双足步态摆臂
    // 0.42..0.85: 流畅 270° 旋转（+90° → +180° 背面露双肩包 → +360° 正面朝向镜头），角速度触发裙摆离心飞扬与双臂张开
    // 0.85..1.00: 面向镜头微倾定格，裙摆与双辫带阻尼回落
    let walk_x = -0.55 + u * 1.15;
    let (yaw_rad, spin_speed, arms_open, walk_amp) = if u < 0.42 {
        let yaw = std::f32::consts::FRAC_PI_2;
        (yaw, 0.0, 0.0, 1.0)
    } else if u < 0.85 {
        let p = (u - 0.42) / 0.43;
        // 平滑 S 曲线加速旋转 +90° -> +360°（经过 180° 背面露背包！）
        let smooth = p * p * (3.0 - 2.0 * p);
        let yaw = std::f32::consts::FRAC_PI_2 + smooth * (1.5 * std::f32::consts::PI);
        let speed = (p * std::f32::consts::PI).sin(); // 中段角速度最大
        let open = (p * std::f32::consts::PI).sin().powf(0.75);
        (yaw, speed, open, 1.0 - smooth * 0.75)
    } else {
        let p = (u - 0.85) / 0.15;
        let settle = (-p * 4.0).exp();
        let yaw = std::f32::consts::TAU + 0.08 * (p * std::f32::consts::PI).sin();
        (yaw, 0.25 * settle, 0.45 * (1.0 - p * 0.4), 0.15 * settle)
    };

    let stride_phase = t_sec * 5.6;
    let bob_y = (stride_phase * 2.0).sin().abs() * 0.035 * walk_amp + spin_speed * 0.04;
    let hip_y = 0.86 + bob_y;
    let root_pos = [walk_x, hip_y, 0.0];

    // 配色方案（日落校服少女，贴近 ref1 镜头 9）
    let mat_skin = MToonMaterial {
        lit_color: [255, 224, 206, 255],
        shade_color: [224, 172, 160, 255],
        shade_shift: 0.14,
        outline_color: [72, 42, 46],
        outline_width: 0.010,
        rim_strength: 0.75,
    };
    let mat_hair = MToonMaterial {
        lit_color: [86, 56, 52, 255],
        shade_color: [44, 28, 36, 255],
        shade_shift: 0.10,
        outline_color: [26, 16, 22],
        outline_width: 0.012,
        rim_strength: 0.95,
    };
    let mat_shirt = MToonMaterial {
        lit_color: [252, 246, 238, 255],
        shade_color: [198, 186, 206, 255],
        shade_shift: 0.12,
        outline_color: [56, 44, 62],
        outline_width: 0.011,
        rim_strength: 0.80,
    };
    let mat_navy = MToonMaterial {
        lit_color: [52, 62, 98, 255],
        shade_color: [28, 32, 58, 255],
        shade_shift: 0.12,
        outline_color: [20, 22, 38],
        outline_width: 0.012,
        rim_strength: 0.85,
    };
    let mat_ribbon = MToonMaterial {
        lit_color: [216, 62, 68, 255],
        shade_color: [142, 32, 46, 255],
        shade_shift: 0.10,
        outline_color: [54, 18, 24],
        outline_width: 0.008,
        rim_strength: 0.70,
    };
    let mat_backpack = MToonMaterial {
        lit_color: [176, 118, 72, 255],
        shade_color: [112, 68, 46, 255],
        shade_shift: 0.12,
        outline_color: [44, 26, 18],
        outline_width: 0.012,
        rim_strength: 0.75,
    };
    let mat_eye = MToonMaterial {
        lit_color: [44, 34, 52, 255],
        shade_color: [26, 20, 34, 255],
        shade_shift: 0.0,
        outline_color: [26, 20, 34],
        outline_width: 0.0,
        rim_strength: 0.0,
    };

    // 1. 躯干（水手服上衣 + 领子 + 红色领结）
    let mut torso = make_tapered_cylinder("torso", 0.135, 0.16, 0.44, 14, mat_shirt);
    transform_mesh(&mut torso, [0.0, 0.22, 0.0], [0.0, 0.0, 0.0], [1.0, 1.0, 0.72]);
    meshes.push(torso);

    let mut collar = make_tapered_cylinder("collar", 0.185, 0.155, 0.14, 14, mat_navy);
    transform_mesh(&mut collar, [0.0, 0.39, -0.02], [0.12, 0.0, 0.0], [1.0, 1.0, 0.82]);
    meshes.push(collar);

    let mut ribbon = make_box("ribbon", 0.10, 0.14, 0.04, mat_ribbon);
    transform_mesh(&mut ribbon, [0.0, 0.32, 0.115], [0.08, 0.0, 0.0], [1.0, 1.0, 1.0]);
    meshes.push(ribbon);

    // 2. 双肩包（挂在背后 z = -0.15，转身 180° 时极其醒目！）
    let mut pack_body = make_box("backpack_body", 0.25, 0.30, 0.12, mat_backpack);
    transform_mesh(&mut pack_body, [0.0, 0.23, -0.16], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    meshes.push(pack_body);
    let mut pack_pocket = make_box("backpack_pocket", 0.18, 0.11, 0.05, mat_ribbon);
    transform_mesh(&mut pack_pocket, [0.0, 0.15, -0.23], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    meshes.push(pack_pocket);

    // 3. 3D 百褶裙（24 褶放射状锥裙，旋转时随离心力 `spin_speed` 明显张开飞扬！）
    let skirt_flare = 0.29 + spin_speed * 0.24;
    let skirt_lift = spin_speed * 0.07;
    let skirt = make_pleated_skirt(
        "pleated_skirt",
        0.145,
        skirt_flare,
        0.34 - skirt_lift,
        24,
        0.028 + spin_speed * 0.015,
        spin_speed * 0.35,
        mat_navy,
    );
    let mut skirt_m = skirt;
    transform_mesh(&mut skirt_m, [0.0, -0.15 + skirt_lift * 0.5, 0.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    meshes.push(skirt_m);

    // 4. 脖子 + 头部 + 正面五官（清晰区分正反面）+ 头发顶冠 + 两条 3D 麻花辫（带旋转离心甩动）
    let mut neck = make_tapered_cylinder("neck", 0.052, 0.048, 0.11, 10, mat_skin);
    transform_mesh(&mut neck, [0.0, 0.48, 0.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    meshes.push(neck);

    let head_tilt_z = spin_speed * 0.12;
    let head_center = [0.0, 0.65, 0.01];
    let mut head = make_uv_sphere("head", 0.175, 14, 10, mat_skin);
    transform_mesh(&mut head, head_center, [0.0, 0.0, head_tilt_z], [0.95, 1.06, 0.94]);
    meshes.push(head);

    // 正面双眼与笑嘴（位于 +Z 脸部前方，正面朝向镜头时清晰可见）
    for side in [-1.0f32, 1.0f32] {
        let mut eye = make_uv_sphere("eye", 0.028, 8, 6, mat_eye);
        transform_mesh(
            &mut eye,
            [side * 0.062, head_center[1] - 0.01, 0.155],
            [0.0, 0.0, 0.0],
            [0.88, 1.15, 0.35],
        );
        meshes.push(eye);
    }
    let mut mouth = make_box("mouth", 0.045, 0.016, 0.012, mat_ribbon);
    transform_mesh(&mut mouth, [0.0, head_center[1] - 0.085, 0.158], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    meshes.push(mouth);

    // 头发主冠 + 额前刘海
    let mut hair_cap = make_uv_sphere("hair_cap", 0.192, 14, 10, mat_hair);
    transform_mesh(
        &mut hair_cap,
        [0.0, head_center[1] + 0.032, -0.025],
        [0.0, 0.0, head_tilt_z],
        [1.02, 1.04, 1.04],
    );
    meshes.push(hair_cap);

    // 双麻花辫（各由 3 节串珠圆锥构成，旋转时向外甩飞 + 向后滞后）
    for side in [-1.0f32, 1.0f32] {
        let outward = 0.22 + spin_speed * 0.72;
        let lag_z = -0.18 - spin_speed * 0.45;
        let base = [side * 0.165, head_center[1] - 0.04, -0.06];
        for seg in 0..3 {
            let s_f = seg as f32;
            let mut braid = make_tapered_cylinder("braid", 0.040 - s_f * 0.006, 0.048 - s_f * 0.006, 0.19, 8, mat_hair);
            let px = base[0] + side * (s_f + 0.5) * 0.14 * outward.sin();
            let py = base[1] - (s_f + 0.5) * 0.125 * outward.cos();
            let pz = base[2] + (s_f + 0.5) * 0.12 * lag_z;
            transform_mesh(
                &mut braid,
                [px, py, pz],
                [lag_z * 0.7, 0.0, side * outward],
                [1.0, 1.0, 1.0],
            );
            meshes.push(braid);
        }
    }

    // 5. 双臂（行走前后摆臂 + 360° 旋转时舒展张开）
    for side in [-1.0f32, 1.0f32] {
        let swing_x = side * stride_phase.sin() * 0.55 * walk_amp;
        let abduc_z = side * (0.14 + arms_open * 0.92);
        let sh = [side * 0.185, 0.39, 0.0];

        let mut upper = make_tapered_cylinder("upper_arm", 0.042, 0.048, 0.26, 8, mat_shirt);
        let dx = abduc_z.sin() * 0.13;
        let dy = -abduc_z.cos() * 0.13;
        let dz = swing_x.sin() * 0.13;
        transform_mesh(&mut upper, [sh[0] + dx, sh[1] + dy, sh[2] + dz], [swing_x, 0.0, abduc_z], [1.0, 1.0, 1.0]);
        meshes.push(upper);

        let elbow = [sh[0] + dx * 2.0, sh[1] + dy * 2.0, sh[2] + dz * 2.0];
        let fore_x = swing_x + 0.28;
        let mut fore = make_tapered_cylinder("fore_arm", 0.032, 0.040, 0.24, 8, mat_skin);
        transform_mesh(
            &mut fore,
            [elbow[0] + abduc_z.sin() * 0.12, elbow[1] - abduc_z.cos() * 0.12, elbow[2] + fore_x.sin() * 0.12],
            [fore_x, 0.0, abduc_z],
            [1.0, 1.0, 1.0],
        );
        meshes.push(fore);
    }

    // 6. 双腿 + 袜子 + 校鞋（真实 3D 跨步步态）
    for side in [-1.0f32, 1.0f32] {
        let leg_phase = if side < 0.0 { stride_phase } else { stride_phase + std::f32::consts::PI };
        let thigh_x = leg_phase.sin() * 0.45 * walk_amp;
        let knee_bend = (-leg_phase.cos()).max(0.0) * 0.48 * walk_amp;
        let hip = [side * 0.088, -0.06, 0.0];

        let mut thigh = make_tapered_cylinder("thigh", 0.056, 0.068, 0.36, 10, mat_skin);
        let k_y = hip[1] - thigh_x.cos() * 0.34;
        let k_z = hip[2] - thigh_x.sin() * 0.34;
        transform_mesh(&mut thigh, [hip[0], (hip[1] + k_y) * 0.5, (hip[2] + k_z) * 0.5], [thigh_x, 0.0, 0.0], [1.0, 1.0, 1.0]);
        meshes.push(thigh);

        let shin_x = thigh_x - knee_bend;
        // Ensure knee bends backward (natural gait)
        let a_y = k_y - shin_x.cos() * 0.34;
        let a_z = k_z - shin_x.sin() * 0.34;
        let mut shin = make_tapered_cylinder("shin", 0.040, 0.052, 0.34, 10, mat_shirt);
        transform_mesh(&mut shin, [hip[0], (k_y + a_y) * 0.5, (k_z + a_z) * 0.5], [shin_x, 0.0, 0.0], [1.0, 1.0, 1.0]);
        meshes.push(shin);

        let mut shoe = make_box("shoe", 0.085, 0.065, 0.17, mat_hair);
        transform_mesh(&mut shoe, [hip[0], a_y - 0.03, a_z + 0.04], [shin_x * 0.3, 0.0, 0.0], [1.0, 1.0, 1.0]);
        meshes.push(shoe);
    }

    // 统一施加角色整体 360° 旋转与世界平移
    for m in &mut meshes {
        transform_mesh(m, root_pos, [0.0, yaw_rad, 0.0], [1.0, 1.0, 1.0]);
    }
    meshes
}

/// 软件 3D MToon 三渲二光栅化器（支持双阶卡通明暗、菲涅尔边缘光、反面膨胀描边与 2× 边缘平滑）。
#[allow(clippy::too_many_arguments)]
pub fn rasterize_npr3d_meshes(
    canvas_w: u32,
    canvas_h: u32,
    meshes: &[NprMesh3D],
    cam_pos: [f32; 3],
    cam_target: [f32; 3],
    fov_deg: f32,
    light_dir: [f32; 3],
    rim_color: [u8; 3],
) -> Vec<u8> {
    rasterize_npr3d_meshes_ex(canvas_w, canvas_h, meshes, cam_pos, cam_target, fov_deg, light_dir, rim_color, None, 1.0)
}

/// 扩展版 3D MToon 三渲二光栅化器（支持场景环境光色温 `env_tint` 与赛璐璐阴影对比增益 `shade_boost`）。
#[allow(clippy::too_many_arguments)]
pub fn rasterize_npr3d_meshes_ex(
    canvas_w: u32,
    canvas_h: u32,
    meshes: &[NprMesh3D],
    cam_pos: [f32; 3],
    cam_target: [f32; 3],
    fov_deg: f32,
    light_dir: [f32; 3],
    rim_color: [u8; 3],
    env_tint: Option<[u8; 3]>,
    shade_boost: f32,
) -> Vec<u8> {
    if canvas_w == 0 || canvas_h == 0 {
        return Vec::new();
    }
    // 2×2 超采样抗锯齿（画幅 <= 1280 时自动开启，彻底消除轮廓锯齿与像素块感）
    let ss: u32 = if canvas_w <= 1280 && canvas_h <= 720 { 2 } else { 1 };
    let rw = canvas_w * ss;
    let rh = canvas_h * ss;
    let hi_rgba = rasterize_npr3d_internal(rw, rh, meshes, cam_pos, cam_target, fov_deg, light_dir, rim_color, env_tint, shade_boost);
    if ss == 1 {
        return hi_rgba;
    }

    // 预乘 Alpha 2×2 盒式降采样
    let mut out = vec![0u8; (canvas_w * canvas_h * 4) as usize];
    for y in 0..canvas_h {
        for x in 0..canvas_w {
            let mut pr = 0.0f32;
            let mut pg = 0.0f32;
            let mut pb = 0.0f32;
            let mut pa = 0.0f32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let idx = (((y * 2 + dy) * rw + (x * 2 + dx)) * 4) as usize;
                    let a = hi_rgba[idx + 3] as f32 / 255.0;
                    pr += hi_rgba[idx] as f32 * a;
                    pg += hi_rgba[idx + 1] as f32 * a;
                    pb += hi_rgba[idx + 2] as f32 * a;
                    pa += a;
                }
            }
            let out_idx = ((y * canvas_w + x) * 4) as usize;
            let avg_a = pa * 0.25;
            if avg_a > 1e-4 {
                out[out_idx] = (pr / pa).clamp(0.0, 255.0) as u8;
                out[out_idx + 1] = (pg / pa).clamp(0.0, 255.0) as u8;
                out[out_idx + 2] = (pb / pa).clamp(0.0, 255.0) as u8;
                out[out_idx + 3] = (avg_a * 255.0).clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn rasterize_npr3d_internal(
    canvas_w: u32,
    canvas_h: u32,
    meshes: &[NprMesh3D],
    cam_pos: [f32; 3],
    cam_target: [f32; 3],
    fov_deg: f32,
    light_dir: [f32; 3],
    rim_color: [u8; 3],
    env_tint: Option<[u8; 3]>,
    shade_boost: f32,
) -> Vec<u8> {
    let env_mul = env_tint.map_or([1.0f32, 1.0, 1.0], |t| [
        0.35 + 0.65 * (t[0] as f32 / 255.0),
        0.35 + 0.65 * (t[1] as f32 / 255.0),
        0.35 + 0.65 * (t[2] as f32 / 255.0),
    ]);
    let sboost = shade_boost.clamp(0.5, 2.0);
    let n_px = (canvas_w * canvas_h) as usize;
    let mut rgba = vec![0u8; n_px * 4];
    let mut zbuf = vec![f32::INFINITY; n_px];

    let forward = normalize3(sub3(cam_target, cam_pos));
    let right = normalize3(cross3(forward, [0.0, 1.0, 0.0]));
    let up = cross3(right, forward);
    let f = 1.0 / (fov_deg.to_radians() * 0.5).tan();
    let aspect = canvas_w as f32 / canvas_h.max(1) as f32;
    let half_w = canvas_w as f32 * 0.5;
    let half_h = canvas_h as f32 * 0.5;

    let project = |p: [f32; 3]| -> Option<[f32; 3]> {
        let rel = sub3(p, cam_pos);
        let cz = dot3(rel, forward);
        if cz <= 0.08 {
            return None;
        }
        let cx = dot3(rel, right);
        let cy = dot3(rel, up);
        let ndc_x = (cx / cz) * (f / aspect);
        let ndc_y = (cy / cz) * f;
        let sx = (ndc_x + 1.0) * half_w;
        let sy = (1.0 - ndc_y) * half_h;
        Some([sx, sy, cz])
    };

    // Pass 1: 反面法线膨胀墨线描边（仅对 outline_width > 0 的材质）
    for mesh in meshes {
        let ow = mesh.material.outline_width;
        if ow <= 1e-5 {
            continue;
        }
        let oc = [
            mesh.material.outline_color[0],
            mesh.material.outline_color[1],
            mesh.material.outline_color[2],
            255,
        ];
        for &[i0, i1, i2] in &mesh.indices {
            let (Some(&p0), Some(&p1), Some(&p2)) = (
                mesh.positions.get(i0 as usize),
                mesh.positions.get(i1 as usize),
                mesh.positions.get(i2 as usize),
            ) else {
                continue;
            };
            let n0 = mesh.normals.get(i0 as usize).copied().unwrap_or([0.0, 1.0, 0.0]);
            let n1 = mesh.normals.get(i1 as usize).copied().unwrap_or([0.0, 1.0, 0.0]);
            let n2 = mesh.normals.get(i2 as usize).copied().unwrap_or([0.0, 1.0, 0.0]);
            let e0 = add3(p0, mul3(n0, ow));
            let e1 = add3(p1, mul3(n1, ow));
            let e2 = add3(p2, mul3(n2, ow));
            let (Some(s0), Some(s1), Some(s2)) = (project(e0), project(e1), project(e2)) else {
                continue;
            };
            let area = (s1[0] - s0[0]) * (s2[1] - s0[1]) - (s1[1] - s0[1]) * (s2[0] - s0[0]);
            if area >= 0.0 {
                continue;
            }
            rasterize_flat_tri(
                &mut rgba,
                &mut zbuf,
                canvas_w,
                canvas_h,
                [s0[0], s0[1], s0[2] + 0.004],
                [s2[0], s2[1], s2[2] + 0.004],
                [s1[0], s1[1], s1[2] + 0.004],
                oc,
            );
        }
    }

    // Pass 2: 逐像素平滑顶点法线 + 透视校正 UV 贴图 + MToon 双阶赛璐璐着色 + 菲涅尔边缘光
    for mesh in meshes {
        let mat = mesh.material;
        let tex = mesh.texture.as_deref();
        let has_uv = mesh.uvs.len() == mesh.positions.len();
        let cutoff = (mesh.alpha_cutoff.clamp(0.05, 0.95) * 255.0) as f32;

        for &[i0, i1, i2] in &mesh.indices {
            let (Some(&p0), Some(&p1), Some(&p2)) = (
                mesh.positions.get(i0 as usize),
                mesh.positions.get(i1 as usize),
                mesh.positions.get(i2 as usize),
            ) else {
                continue;
            };
            let (Some(s0), Some(s1), Some(s2)) = (project(p0), project(p1), project(p2)) else {
                continue;
            };
            let area = (s1[0] - s0[0]) * (s2[1] - s0[1]) - (s1[1] - s0[1]) * (s2[0] - s0[0]);
            let flip = if area < 0.0 {
                if !mesh.double_sided {
                    continue;
                }
                true
            } else if area.abs() < 1e-4 {
                continue;
            } else {
                false
            };

            let (v0, v1, v2, wp0, wp1, wp2, n0, n1, n2, uv0, uv1, uv2) = if !flip {
                (
                    s0, s1, s2, p0, p1, p2,
                    mesh.normals.get(i0 as usize).copied().unwrap_or([0.0, 1.0, 0.0]),
                    mesh.normals.get(i1 as usize).copied().unwrap_or([0.0, 1.0, 0.0]),
                    mesh.normals.get(i2 as usize).copied().unwrap_or([0.0, 1.0, 0.0]),
                    if has_uv { mesh.uvs[i0 as usize] } else { [0.0, 0.0] },
                    if has_uv { mesh.uvs[i1 as usize] } else { [0.0, 0.0] },
                    if has_uv { mesh.uvs[i2 as usize] } else { [0.0, 0.0] },
                )
            } else {
                (
                    s0, s2, s1, p0, p2, p1,
                    mul3(mesh.normals.get(i0 as usize).copied().unwrap_or([0.0, 1.0, 0.0]), -1.0),
                    mul3(mesh.normals.get(i2 as usize).copied().unwrap_or([0.0, 1.0, 0.0]), -1.0),
                    mul3(mesh.normals.get(i1 as usize).copied().unwrap_or([0.0, 1.0, 0.0]), -1.0),
                    if has_uv { mesh.uvs[i0 as usize] } else { [0.0, 0.0] },
                    if has_uv { mesh.uvs[i2 as usize] } else { [0.0, 0.0] },
                    if has_uv { mesh.uvs[i1 as usize] } else { [0.0, 0.0] },
                )
            };

            let tri_area = (v1[0] - v0[0]) * (v2[1] - v0[1]) - (v1[1] - v0[1]) * (v2[0] - v0[0]);
            if tri_area.abs() < 1e-4 {
                continue;
            }
            let inv_area = 1.0 / tri_area;
            let min_x = v0[0].min(v1[0]).min(v2[0]).floor().max(0.0) as i32;
            let max_x = v0[0].max(v1[0]).max(v2[0]).ceil().min((canvas_w.saturating_sub(1)) as f32) as i32;
            let min_y = v0[1].min(v1[1]).min(v2[1]).floor().max(0.0) as i32;
            let max_y = v0[1].max(v1[1]).max(v2[1]).ceil().min((canvas_h.saturating_sub(1)) as f32) as i32;
            if min_x > max_x || min_y > max_y {
                continue;
            }

            const INV_255: f32 = 1.0 / 255.0;
            let inv_z0 = 1.0 / v0[2];
            let inv_z1 = 1.0 / v1[2];
            let inv_z2 = 1.0 / v2[2];
            let lit_norm = [
                mat.lit_color[0] as f32 * INV_255,
                mat.lit_color[1] as f32 * INV_255,
                mat.lit_color[2] as f32 * INV_255,
            ];
            let sh_scale = (1.0 - 0.16 * (sboost - 1.0)).clamp(0.72, 1.08);
            let sh_mul = [
                mat.shade_color[0] as f32 * INV_255 * sh_scale,
                mat.shade_color[1] as f32 * INV_255 * sh_scale,
                mat.shade_color[2] as f32 * INV_255 * sh_scale,
            ];
            let flat_shade = [
                mat.shade_color[0] as f32 * env_mul[0],
                mat.shade_color[1] as f32 * env_mul[1],
                mat.shade_color[2] as f32 * env_mul[2],
            ];
            let inv_toon_span = sboost / 0.14;
            let do_rim = mat.rim_strength > 1e-3;
            let cwi = canvas_w as usize;

            let dw0_dx = (v1[1] - v2[1]) * inv_area;
            let dw1_dx = (v2[1] - v0[1]) * inv_area;
            let dw0_dy = (v2[0] - v1[0]) * inv_area;
            let dw1_dy = (v0[0] - v2[0]) * inv_area;
            let px_start = min_x as f32 + 0.5;
            let py_start = min_y as f32 + 0.5;
            let mut w0_row = ((v1[0] - px_start) * (v2[1] - py_start) - (v1[1] - py_start) * (v2[0] - px_start)) * inv_area;
            let mut w1_row = ((v2[0] - px_start) * (v0[1] - py_start) - (v2[1] - py_start) * (v0[0] - px_start)) * inv_area;

            for y in min_y..=max_y {
                let mut w0 = w0_row;
                let mut w1 = w1_row;
                let row_idx = (y as usize) * cwi;
                for x in min_x..=max_x {
                    let w2 = 1.0 - w0 - w1;
                    if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
                        let inv_z = w0 * inv_z0 + w1 * inv_z1 + w2 * inv_z2;
                        let z = 1.0 / inv_z;
                        let idx = row_idx + (x as usize);
                        if z < zbuf[idx] {
                            // 透视校正重心权重
                            let pw0 = w0 * inv_z0 * z;
                            let pw1 = w1 * inv_z1 * z;
                            let pw2 = w2 * inv_z2 * z;

                            // 采样贴图（含 Alpha 裁切：睫毛/眉毛/眼高光清晰不留黑框）
                            let sampled = if let Some(t) = tex {
                                let u = uv0[0] * pw0 + uv1[0] * pw1 + uv2[0] * pw2;
                                let v = uv0[1] * pw0 + uv1[1] * pw1 + uv2[1] * pw2;
                                let s = t.sample_bilinear(u, v);
                                if s[3] < cutoff {
                                    None
                                } else {
                                    Some((s[0] * lit_norm[0], s[1] * lit_norm[1], s[2] * lit_norm[2], s[3]))
                                }
                            } else {
                                Some((
                                    mat.lit_color[0] as f32,
                                    mat.lit_color[1] as f32,
                                    mat.lit_color[2] as f32,
                                    mat.lit_color[3] as f32,
                                ))
                            };

                            if let Some((base_r, base_g, base_b, tex_a)) = sampled {
                                // 逐像素平滑法线插值（彻底消除低面数块状感）
                                let n = normalize3([
                                    n0[0] * pw0 + n1[0] * pw1 + n2[0] * pw2,
                                    n0[1] * pw0 + n1[1] * pw1 + n2[1] * pw2,
                                    n0[2] * pw0 + n1[2] * pw1 + n2[2] * pw2,
                                ]);
                                let ndl = dot3(n, light_dir);
                                let t_raw = ((ndl - mat.shade_shift) * inv_toon_span + 0.5).clamp(0.0, 1.0);
                                let toon = t_raw * t_raw * (3.0 - 2.0 * t_raw);
                                let inv_toon = 1.0 - toon;
                                // 将场景环境光色温注入受光面，避免冷白衣服在夕阳等暖场景里出戏
                                let lit_r = base_r * env_mul[0];
                                let lit_g = base_g * env_mul[1];
                                let lit_b = base_b * env_mul[2];

                                let (mut r, mut g, mut b) = if tex.is_some() {
                                    // 贴图模式：暗面由 MToon shade_color 与 shade_boost 控制，不附加硬编码色偏
                                    let sr = lit_r * sh_mul[0];
                                    let sg = lit_g * sh_mul[1];
                                    let sb = lit_b * sh_mul[2];
                                    (
                                        sr * inv_toon + lit_r * toon,
                                        sg * inv_toon + lit_g * toon,
                                        sb * inv_toon + lit_b * toon,
                                    )
                                } else {
                                    (
                                        flat_shade[0] * inv_toon + lit_r * toon,
                                        flat_shade[1] * inv_toon + lit_g * toon,
                                        flat_shade[2] * inv_toon + lit_b * toon,
                                    )
                                };

                                if do_rim {
                                    let wp = [
                                        wp0[0] * pw0 + wp1[0] * pw1 + wp2[0] * pw2,
                                        wp0[1] * pw0 + wp1[1] * pw1 + wp2[1] * pw2,
                                        wp0[2] * pw0 + wp1[2] * pw1 + wp2[2] * pw2,
                                    ];
                                    let view_dir = normalize3(sub3(cam_pos, wp));
                                    let fresnel = (1.0 - dot3(n, view_dir).max(0.0)).powf(2.8);
                                    let rim_mask = ((ndl + 0.35).clamp(0.0, 1.0) * fresnel * mat.rim_strength).clamp(0.0, 0.72);
                                    let inv_rim = 1.0 - rim_mask;
                                    r = r * inv_rim + rim_color[0] as f32 * rim_mask;
                                    g = g * inv_rim + rim_color[1] as f32 * rim_mask;
                                    b = b * inv_rim + rim_color[2] as f32 * rim_mask;
                                }

                                zbuf[idx] = z;
                                let p = idx * 4;
                                rgba[p] = r.clamp(0.0, 255.0) as u8;
                                rgba[p + 1] = g.clamp(0.0, 255.0) as u8;
                                rgba[p + 2] = b.clamp(0.0, 255.0) as u8;
                                rgba[p + 3] = tex_a.clamp(0.0, 255.0) as u8;
                            }
                        }
                    }
                    w0 += dw0_dx;
                    w1 += dw1_dx;
                }
                w0_row += dw0_dy;
                w1_row += dw1_dy;
            }
        }
    }

    // Pass 3: 原地屏幕空间深度轮廓线（仅读取 zbuf 邻域，无需整帧克隆 rgba）
    let out_col = [56.0f32, 36.0f32, 42.0f32];
    let cwi = canvas_w as usize;
    for y in 1..(canvas_h.saturating_sub(1)) {
        let row_idx = (y as usize) * cwi;
        for x in 1..(canvas_w.saturating_sub(1)) {
            let idx = row_idx + (x as usize);
            let zc = zbuf[idx];
            if !zc.is_finite() {
                continue;
            }
            let z_l = zbuf[idx - 1];
            let z_r = zbuf[idx + 1];
            let z_u = zbuf[idx - cwi];
            let z_d = zbuf[idx + cwi];
            let is_silhouette = !z_l.is_finite() || !z_r.is_finite() || !z_u.is_finite() || !z_d.is_finite();
            let dz = (z_l - zc).abs().min(1.0)
                .max((z_r - zc).abs().min(1.0))
                .max((z_u - zc).abs().min(1.0))
                .max((z_d - zc).abs().min(1.0));
            let edge_w = if is_silhouette {
                0.78
            } else if dz > 0.055 {
                ((dz - 0.055) / 0.08).clamp(0.0, 0.58)
            } else {
                0.0
            };
            if edge_w > 0.01 {
                let p = idx * 4;
                let inv_e = 1.0 - edge_w;
                rgba[p] = (rgba[p] as f32 * inv_e + out_col[0] * edge_w) as u8;
                rgba[p + 1] = (rgba[p + 1] as f32 * inv_e + out_col[1] * edge_w) as u8;
                rgba[p + 2] = (rgba[p + 2] as f32 * inv_e + out_col[2] * edge_w) as u8;
            }
        }
    }
    rgba
}

#[allow(clippy::too_many_arguments)]
fn rasterize_flat_tri(
    rgba: &mut [u8],
    zbuf: &mut [f32],
    w: u32,
    h: u32,
    v0: [f32; 3],
    v1: [f32; 3],
    v2: [f32; 3],
    color: [u8; 4],
) {
    let area = (v1[0] - v0[0]) * (v2[1] - v0[1]) - (v1[1] - v0[1]) * (v2[0] - v0[0]);
    if area.abs() < 1e-4 {
        return;
    }
    let inv_area = 1.0 / area;
    let min_x = v0[0].min(v1[0]).min(v2[0]).floor().max(0.0) as i32;
    let max_x = v0[0].max(v1[0]).max(v2[0]).ceil().min((w.saturating_sub(1)) as f32) as i32;
    let min_y = v0[1].min(v1[1]).min(v2[1]).floor().max(0.0) as i32;
    let max_y = v0[1].max(v1[1]).max(v2[1]).ceil().min((h.saturating_sub(1)) as f32) as i32;
    if min_x > max_x || min_y > max_y {
        return;
    }

    let inv_z0 = 1.0 / v0[2];
    let inv_z1 = 1.0 / v1[2];
    let inv_z2 = 1.0 / v2[2];
    let dw0_dx = (v1[1] - v2[1]) * inv_area;
    let dw1_dx = (v2[1] - v0[1]) * inv_area;
    let dw0_dy = (v2[0] - v1[0]) * inv_area;
    let dw1_dy = (v0[0] - v2[0]) * inv_area;
    let px_start = min_x as f32 + 0.5;
    let py_start = min_y as f32 + 0.5;
    let mut w0_row = ((v1[0] - px_start) * (v2[1] - py_start) - (v1[1] - py_start) * (v2[0] - px_start)) * inv_area;
    let mut w1_row = ((v2[0] - px_start) * (v0[1] - py_start) - (v2[1] - py_start) * (v0[0] - px_start)) * inv_area;
    let wi = w as usize;

    for y in min_y..=max_y {
        let mut w0 = w0_row;
        let mut w1 = w1_row;
        let row_idx = (y as usize) * wi;
        for x in min_x..=max_x {
            let w2 = 1.0 - w0 - w1;
            if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
                let z = 1.0 / (w0 * inv_z0 + w1 * inv_z1 + w2 * inv_z2);
                let idx = row_idx + (x as usize);
                if z < zbuf[idx] {
                    zbuf[idx] = z;
                    let p = idx * 4;
                    rgba[p..p + 4].copy_from_slice(&color);
                }
            }
            w0 += dw0_dx;
            w1 += dw1_dx;
        }
        w0_row += dw0_dy;
        w1_row += dw1_dy;
    }
}

// --- 基础 3D 几何体构建器（带平滑法线，供三渲二角色与测试使用）---

fn make_uv_sphere(name: &str, r: f32, segs: usize, rings: usize, mat: MToonMaterial) -> NprMesh3D {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    for j in 0..=rings {
        let v = j as f32 / rings as f32;
        let phi = v * std::f32::consts::PI;
        for i in 0..=segs {
            let u = i as f32 / segs as f32;
            let theta = u * std::f32::consts::TAU;
            let nx = phi.sin() * theta.cos();
            let ny = phi.cos();
            let nz = phi.sin() * theta.sin();
            positions.push([nx * r, ny * r, nz * r]);
            normals.push([nx, ny, nz]);
        }
    }
    let stride = segs + 1;
    for j in 0..rings {
        for i in 0..segs {
            let a = (j * stride + i) as u32;
            let b = a + 1;
            let c = ((j + 1) * stride + i) as u32;
            let d = c + 1;
            indices.push([a, c, b]);
            indices.push([b, c, d]);
        }
    }
    NprMesh3D {
        name: name.into(),
        positions,
        normals,
        uvs: Vec::new(),
        indices,
        material: mat,
        texture: None,
        double_sided: false,
        alpha_cutoff: 0.35,
    }
}

fn make_tapered_cylinder(
    name: &str,
    r_bot: f32,
    r_top: f32,
    h: f32,
    segs: usize,
    mat: MToonMaterial,
) -> NprMesh3D {
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    let half = h * 0.5;
    for i in 0..segs {
        let a = i as f32 / segs as f32 * std::f32::consts::TAU;
        let (sa, ca) = a.sin_cos();
        positions.push([ca * r_top, half, sa * r_top]);
        positions.push([ca * r_bot, -half, sa * r_bot]);
    }
    let top_c = positions.len() as u32;
    positions.push([0.0, half, 0.0]);
    let bot_c = positions.len() as u32;
    positions.push([0.0, -half, 0.0]);

    for i in 0..segs {
        let ni = (i + 1) % segs;
        let t0 = (i * 2) as u32;
        let b0 = t0 + 1;
        let t1 = (ni * 2) as u32;
        let b1 = t1 + 1;
        indices.push([t0, b0, t1]);
        indices.push([t1, b0, b1]);
        indices.push([top_c, t0, t1]);
        indices.push([bot_c, b1, b0]);
    }
    let normals = compute_smooth_normals(&positions, &indices);
    NprMesh3D {
        name: name.into(),
        positions,
        normals,
        uvs: Vec::new(),
        indices,
        material: mat,
        texture: None,
        double_sided: false,
        alpha_cutoff: 0.35,
    }
}

fn make_pleated_skirt(
    name: &str,
    r_top: f32,
    r_bot: f32,
    h: f32,
    pleats: usize,
    pleat_depth: f32,
    twist_rad: f32,
    mat: MToonMaterial,
) -> NprMesh3D {
    let segs = pleats * 2;
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    let half = h * 0.5;
    for i in 0..segs {
        let a_top = i as f32 / segs as f32 * std::f32::consts::TAU;
        let a_bot = a_top + twist_rad;
        let zig = if i % 2 == 0 { pleat_depth } else { -pleat_depth };
        positions.push([a_top.cos() * r_top, half, a_top.sin() * r_top]);
        positions.push([a_bot.cos() * (r_bot + zig), -half, a_bot.sin() * (r_bot + zig)]);
    }
    for i in 0..segs {
        let ni = (i + 1) % segs;
        let t0 = (i * 2) as u32;
        let b0 = t0 + 1;
        let t1 = (ni * 2) as u32;
        let b1 = t1 + 1;
        indices.push([t0, b0, t1]);
        indices.push([t1, b0, b1]);
        // 内衬双面，防止裙摆离心飞起时露出透明破洞
        indices.push([t0, t1, b0]);
        indices.push([t1, b1, b0]);
    }
    let normals = compute_smooth_normals(&positions, &indices);
    NprMesh3D {
        name: name.into(),
        positions,
        normals,
        uvs: Vec::new(),
        indices,
        material: mat,
        texture: None,
        double_sided: false,
        alpha_cutoff: 0.35,
    }
}

fn make_box(name: &str, w: f32, h: f32, d: f32, mat: MToonMaterial) -> NprMesh3D {
    let (hx, hy, hz) = (w * 0.5, h * 0.5, d * 0.5);
    let positions = vec![
        [-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz],
        [-hx, -hy, -hz], [hx, -hy, -hz], [hx, hy, -hz], [-hx, hy, -hz],
    ];
    let indices = vec![
        [0, 1, 2], [0, 2, 3], // front
        [5, 4, 7], [5, 7, 6], // back
        [4, 0, 3], [4, 3, 7], // left
        [1, 5, 6], [1, 6, 2], // right
        [3, 2, 6], [3, 6, 7], // top
        [4, 5, 1], [4, 1, 0], // bottom
    ];
    let normals = compute_smooth_normals(&positions, &indices);
    NprMesh3D {
        name: name.into(),
        positions,
        normals,
        uvs: Vec::new(),
        indices,
        material: mat,
        texture: None,
        double_sided: false,
        alpha_cutoff: 0.35,
    }
}

fn transform_mesh(mesh: &mut NprMesh3D, translate: [f32; 3], rot_xyz: [f32; 3], scale: [f32; 3]) {
    let (sx, cx) = rot_xyz[0].sin_cos();
    let (sy, cy) = rot_xyz[1].sin_cos();
    let (sz, cz) = rot_xyz[2].sin_cos();

    let rot = |v: [f32; 3]| -> [f32; 3] {
        // Z -> X -> Y
        let x1 = v[0] * cz - v[1] * sz;
        let y1 = v[0] * sz + v[1] * cz;
        let z1 = v[2];
        let x2 = x1;
        let y2 = y1 * cx - z1 * sx;
        let z2 = y1 * sx + z1 * cx;
        let x3 = x2 * cy + z2 * sy;
        let y3 = y2;
        let z3 = -x2 * sy + z2 * cy;
        [x3, y3, z3]
    };

    for p in &mut mesh.positions {
        let sp = [p[0] * scale[0], p[1] * scale[1], p[2] * scale[2]];
        let rp = rot(sp);
        *p = [rp[0] + translate[0], rp[1] + translate[1], rp[2] + translate[2]];
    }
    for n in &mut mesh.normals {
        *n = normalize3(rot(*n));
    }
}

fn compute_smooth_normals(positions: &[[f32; 3]], indices: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut acc = vec![[0.0f32; 3]; positions.len()];
    for &[i0, i1, i2] in indices {
        let (Some(&p0), Some(&p1), Some(&p2)) = (
            positions.get(i0 as usize),
            positions.get(i1 as usize),
            positions.get(i2 as usize),
        ) else {
            continue;
        };
        let n = cross3(sub3(p1, p0), sub3(p2, p0));
        for &idx in &[i0 as usize, i1 as usize, i2 as usize] {
            acc[idx] = add3(acc[idx], n);
        }
    }
    acc.into_iter().map(normalize3).collect()
}

fn read_accessor_scalar_f32(accs: &[Value], bvs: &[Value], bin: &[u8], acc_idx: usize) -> Vec<f32> {
    let Some(acc) = accs.get(acc_idx) else { return Vec::new() };
    let Some(bv_idx) = acc.get("bufferView").and_then(|v| v.as_u64()).map(|u| u as usize) else { return Vec::new() };
    let Some(bv) = bvs.get(bv_idx) else { return Vec::new() };
    let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let bv_off = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let acc_off = acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let stride = bv.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(4) as usize;
    let start = bv_off + acc_off;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let p = start + i * stride;
        if p + 4 <= bin.len() {
            out.push(f32::from_le_bytes([bin[p], bin[p + 1], bin[p + 2], bin[p + 3]]));
        }
    }
    out
}

fn read_accessor_vec2(accs: &[Value], bvs: &[Value], bin: &[u8], acc_idx: usize) -> Vec<[f32; 2]> {
    let Some(acc) = accs.get(acc_idx) else {
        return Vec::new();
    };
    let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let Some(bv_idx) = acc.get("bufferView").and_then(|v| v.as_u64()) else {
        return Vec::new();
    };
    let Some(bv) = bvs.get(bv_idx as usize) else {
        return Vec::new();
    };
    let base = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
        + acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let stride = bv
        .get("byteStride")
        .and_then(|v| v.as_u64())
        .unwrap_or(8) as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        if off + 8 > bin.len() {
            break;
        }
        let u = f32::from_le_bytes([bin[off], bin[off + 1], bin[off + 2], bin[off + 3]]);
        let v = f32::from_le_bytes([bin[off + 4], bin[off + 5], bin[off + 6], bin[off + 7]]);
        out.push([u, v]);
    }
    out
}

fn read_accessor_vec3(accs: &[Value], bvs: &[Value], bin: &[u8], acc_idx: usize) -> Vec<[f32; 3]> {
    let Some(acc) = accs.get(acc_idx) else {
        return Vec::new();
    };
    let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let Some(bv_idx) = acc.get("bufferView").and_then(|v| v.as_u64()) else {
        return Vec::new();
    };
    let Some(bv) = bvs.get(bv_idx as usize) else {
        return Vec::new();
    };
    let base = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
        + acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let stride = bv
        .get("byteStride")
        .and_then(|v| v.as_u64())
        .unwrap_or(12) as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        if off + 12 > bin.len() {
            break;
        }
        let x = f32::from_le_bytes([bin[off], bin[off + 1], bin[off + 2], bin[off + 3]]);
        let y = f32::from_le_bytes([bin[off + 4], bin[off + 5], bin[off + 6], bin[off + 7]]);
        let z = f32::from_le_bytes([bin[off + 8], bin[off + 9], bin[off + 10], bin[off + 11]]);
        out.push([x, y, z]);
    }
    out
}

fn read_accessor_indices(accs: &[Value], bvs: &[Value], bin: &[u8], acc_idx: usize) -> Vec<[u32; 3]> {
    let Some(acc) = accs.get(acc_idx) else {
        return Vec::new();
    };
    let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let comp_type = acc.get("componentType").and_then(|v| v.as_u64()).unwrap_or(5123);
    let Some(bv_idx) = acc.get("bufferView").and_then(|v| v.as_u64()) else {
        return Vec::new();
    };
    let Some(bv) = bvs.get(bv_idx as usize) else {
        return Vec::new();
    };
    let base = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
        + acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let mut flat = Vec::with_capacity(count);
    for i in 0..count {
        match comp_type {
            5123 => {
                let off = base + i * 2;
                if off + 2 > bin.len() {
                    break;
                }
                flat.push(u16::from_le_bytes([bin[off], bin[off + 1]]) as u32);
            }
            5125 => {
                let off = base + i * 4;
                if off + 4 > bin.len() {
                    break;
                }
                flat.push(u32::from_le_bytes([bin[off], bin[off + 1], bin[off + 2], bin[off + 3]]));
            }
            _ => {
                let off = base + i;
                if off >= bin.len() {
                    break;
                }
                flat.push(bin[off] as u32);
            }
        }
    }
    flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
}


// --- glTF 2.0 骨骼蒙皮（LBS）+ VRM Humanoid 自然站姿/行走进化 + Morph Target 表情 ---

/// 采样 glTF 2.0 骨骼动画通道的旋转四元数并写入节点局部旋转表（支持循环播放与规范化插值）。
pub fn sample_gltf_animation_rotations(
    clip: &GltfAnimationClip,
    t_sec: f32,
    local_rots: &mut [[f32; 4]],
) {
    let t = if clip.duration_sec > 1e-4 {
        t_sec.rem_euclid(clip.duration_sec)
    } else {
        0.0
    };
    for ch in &clip.channels {
        if ch.path != GltfAnimPath::Rotation || ch.target_node >= local_rots.len() || ch.times.is_empty() {
            continue;
        }
        let n = ch.times.len().min(ch.values.len());
        if n == 0 {
            continue;
        }
        let q = if t <= ch.times[0] || n == 1 {
            ch.values[0]
        } else if t >= ch.times[n - 1] {
            ch.values[n - 1]
        } else {
            let mut idx = 0usize;
            for k in 0..(n - 1) {
                if t >= ch.times[k] && t <= ch.times[k + 1] {
                    idx = k;
                    break;
                }
            }
            let dt = (ch.times[idx + 1] - ch.times[idx]).max(1e-5);
            let alpha = ((t - ch.times[idx]) / dt).clamp(0.0, 1.0);
            let qa = ch.values[idx];
            let mut qb = ch.values[idx + 1];
            let dot = qa[0] * qb[0] + qa[1] * qb[1] + qa[2] * qb[2] + qa[3] * qb[3];
            if dot < 0.0 {
                qb = [-qb[0], -qb[1], -qb[2], -qb[3]];
            }
            quat_normalize([
                qa[0] * (1.0 - alpha) + qb[0] * alpha,
                qa[1] * (1.0 - alpha) + qb[1] * alpha,
                qa[2] * (1.0 - alpha) + qb[2] * alpha,
                qa[3] * (1.0 - alpha) + qb[3] * alpha,
            ])
        };
        local_rots[ch.target_node] = quat_normalize(q);
    }
}

fn evaluate_vrm_skinned_pose(
    vrm: &VrmGlbImportResult,
    t_sec: f32,
    u: f32,
    is_walk: bool,
    is_portrait: bool,
    is_idle_lookback: bool,
) -> Vec<NprMesh3D> {
    if vrm.nodes.is_empty() || vrm.skins.is_empty() {
        return vrm.meshes.clone();
    }

    // 1. 构造本帧每个节点的局部旋转覆盖（自然垂臂 + 呼吸 + 步态摆臂迈腿，彻底告别 T-Pose！）
    let mut local_rots: Vec<[f32; 4]> = vrm.nodes.iter().map(|n| n.rotation).collect();
    let mut apply_delta = |bone_name: &str, rx_deg: f32, ry_deg: f32, rz_deg: f32| {
        let dq = quat_from_euler_xyz(rx_deg.to_radians(), ry_deg.to_radians(), rz_deg.to_radians());
        if let Some(&ni) = vrm.humanoid_node_map.get(bone_name) {
            if ni < local_rots.len() {
                local_rots[ni] = quat_normalize(quat_mul(local_rots[ni], dq));
            }
        }
        // 同步驱动 VRM 1.0 的 Aim/Sleeve 辅助衣袖与裤腿约束骨（如 J_Aim_L_TopsUpperArm / J_Aim_L_Shoulder / J_Aim_L_UpperLeg），彻底消除袖口悬空！
        let extra_patterns: &[&str] = match bone_name {
            "leftUpperArm" => &["Aim_L_TopsUpperArm", "Aim_L_Shoulder", "Sec_L_TopsSleeve"],
            "rightUpperArm" => &["Aim_R_TopsUpperArm", "Aim_R_Shoulder", "Sec_R_TopsSleeve"],
            "leftUpperLeg" => &["Aim_L_UpperLeg"],
            "rightUpperLeg" => &["Aim_R_UpperLeg"],
            _ => &[],
        };
        if !extra_patterns.is_empty() {
            for (ni, nd) in vrm.nodes.iter().enumerate() {
                if extra_patterns.iter().any(|pat| nd.name.contains(pat)) {
                    local_rots[ni] = quat_normalize(quat_mul(local_rots[ni], dq));
                }
            }
        }
    };

    let breath = (t_sec * 2.1).sin();
    let phase = t_sec * 5.2;
    let s = phase.sin();
    let c = phase.cos();

    // 所有模式都先把双臂从 T-Pose 自然垂落到身侧（手臂下垂 ~66°，手肘微弯 ~12°）！
    if is_walk {
        let arm_sw = s * 22.0;
        let leg_sw = s * 26.0;
        apply_delta("leftUpperArm", arm_sw, 0.0, -64.0);
        apply_delta("rightUpperArm", -arm_sw, 0.0, 64.0);
        apply_delta("leftLowerArm", 0.0, -14.0 - arm_sw.max(0.0) * 0.4, 0.0);
        apply_delta("rightLowerArm", 0.0, 14.0 + (-arm_sw).max(0.0) * 0.4, 0.0);
        apply_delta("leftUpperLeg", -leg_sw, 0.0, 0.0);
        apply_delta("rightUpperLeg", leg_sw, 0.0, 0.0);
        // 膝盖仅在向后摆腿时弯曲
        apply_delta("leftLowerLeg", (-c).max(0.0) * 34.0, 0.0, 0.0);
        apply_delta("rightLowerLeg", c.max(0.0) * 34.0, 0.0, 0.0);
        apply_delta("spine", 2.0 + breath * 1.5, -s * 5.0, 0.0);
        apply_delta("head", -2.0 + breath * 1.5, s * 4.0, (t_sec * 1.4).sin() * 3.5);
    } else if is_portrait {
        // 特写柔和呼吸与微歪头
        apply_delta("leftUpperArm", 6.0, 0.0, -68.0);
        apply_delta("rightUpperArm", 6.0, 0.0, 68.0);
        apply_delta("leftLowerArm", 0.0, -16.0, 0.0);
        apply_delta("rightLowerArm", 0.0, 16.0, 0.0);
        apply_delta("spine", breath * 1.8, 0.0, 0.0);
        apply_delta("neck", breath * 1.2, (t_sec * 1.1).sin() * 5.0, 0.0);
        apply_delta("head", (t_sec * 0.9).sin() * 4.5, (t_sec * 1.3).sin() * 8.0, (t_sec * 0.8).sin() * 5.5);
    } else if is_idle_lookback {
        // 自然放松站姿 + 柔和回头看镜头（打破僵硬 A-Pose：重心微倾、双臂贴身垂落、手肘与手腕自然微曲）
        let smooth_u = u * u * (3.0 - 2.0 * u);
        let sway = (t_sec * 1.35).sin();
        apply_delta("hips", 0.0, 4.0 - smooth_u * 6.0, 2.2 + sway * 0.8);
        apply_delta("spine", 1.5 + breath * 1.6, -6.0 + smooth_u * 12.0, -1.8);
        apply_delta("chest", breath * 1.2, -4.0 + smooth_u * 8.0, 0.0);
        apply_delta("neck", breath * 0.9, -6.0 + smooth_u * 11.0, 1.5);
        apply_delta("head", 2.0 + breath * 1.2, -16.0 + smooth_u * 20.0, 4.5 * smooth_u + sway * 1.8);
        // 双臂自然贴身下垂（~74°）+ 手肘前曲（18°）+ 手腕内扣放松
        apply_delta("leftUpperArm", 6.0 + sway * 2.5, 4.0, -74.0);
        apply_delta("rightUpperArm", -3.0 - sway * 2.5, -4.0, 74.0);
        apply_delta("leftLowerArm", 6.0, -20.0, 0.0);
        apply_delta("rightLowerArm", 4.0, 18.0, 0.0);
        apply_delta("leftHand", 0.0, 0.0, -8.0);
        apply_delta("rightHand", 0.0, 0.0, 8.0);
        // 重心略偏左腿，右腿微松微屈，彻底告别双腿并拢僵尸站
        apply_delta("leftUpperLeg", -2.5, 2.0, -2.5);
        apply_delta("rightUpperLeg", 4.5, -5.0, 3.5);
        apply_delta("rightLowerLeg", 6.5, 0.0, 0.0);
    } else {
        // 优雅自然站姿转身（微倾胯、双臂贴身垂放微曲、呼吸起伏）
        let sway = (t_sec * 1.6).sin();
        apply_delta("leftUpperArm", 5.0 + sway * 4.0, 0.0, -72.0);
        apply_delta("rightUpperArm", 5.0 - sway * 4.0, 0.0, 72.0);
        apply_delta("leftLowerArm", 4.0, -18.0, 0.0);
        apply_delta("rightLowerArm", 4.0, 18.0, 0.0);
        apply_delta("spine", breath * 1.6, sway * 3.5, 0.0);
        apply_delta("head", breath * 1.5, -sway * 5.0, sway * 4.0);
    }

    // 1.5 若模型内嵌 glTF 动画，按时间循环采样骨骼旋转；并叠加 VRMC_springBone 头发/裙摆弹簧随动！
    if let Some(clip) = vrm.animations.first() {
        sample_gltf_animation_rotations(clip, t_sec, &mut local_rots);
    }
    for (ci, chain) in vrm.spring_chains.iter().enumerate() {
        let phase_off = (ci as f32) * 0.65;
        for (ji, joint) in chain.joints.iter().enumerate() {
            if joint.node_index < local_rots.len() {
                let depth_gain = (ji as f32 + 1.0) / (chain.joints.len() as f32 + 1.0);
                let damp = (1.0 - joint.drag_force.clamp(0.0, 0.9)).max(0.15);
                let stiff_scale = (1.2 / (joint.stiffness.max(0.25) + 0.35)).clamp(0.25, 1.8);
                let lag = (ji as f32) * 0.24;
                let amp = (if is_walk { 10.5 } else { 5.2 }) * depth_gain * damp * stiff_scale;
                let sway_z = ((t_sec * 3.2 - lag + phase_off).sin()) * amp;
                let sway_x = ((t_sec * 2.1 - lag * 1.2 + phase_off).cos()) * (amp * 0.45) + joint.gravity_power * 4.0 * depth_gain;
                let dq = quat_from_euler_xyz(sway_x.to_radians(), 0.0, sway_z.to_radians());
                local_rots[joint.node_index] = quat_normalize(quat_mul(local_rots[joint.node_index], dq));
            }
        }
    }

    // 2. 自顶向下计算所有节点世界变换矩阵
    let n_nodes = vrm.nodes.len();
    let mut world_mats = vec![mat4_identity(); n_nodes];
    let mut computed = vec![false; n_nodes];
    fn compute_world(
        idx: usize,
        nodes: &[GltfNode],
        local_rots: &[[f32; 4]],
        world_mats: &mut [[f32; 16]],
        computed: &mut [bool],
    ) {
        if computed[idx] {
            return;
        }
        let local = mat4_from_trs(nodes[idx].translation, local_rots[idx], nodes[idx].scale);
        world_mats[idx] = if let Some(p) = nodes[idx].parent {
            compute_world(p, nodes, local_rots, world_mats, computed);
            mat4_mul(&world_mats[p], &local)
        } else {
            local
        };
        computed[idx] = true;
    }
    for i in 0..n_nodes {
        compute_world(i, &vrm.nodes, &local_rots, &mut world_mats, &mut computed);
    }

    // 3. 预计算每个 skin 的关节蒙皮矩阵 (world[joint] * IBM[j])
    let skin_mats: Vec<Vec<[f32; 16]>> = vrm
        .skins
        .iter()
        .map(|sk| {
            sk.joints
                .iter()
                .enumerate()
                .map(|(j, &node_idx)| {
                    let wm = world_mats.get(node_idx).copied().unwrap_or_else(mat4_identity);
                    let ibm = sk.inverse_bind_matrices.get(j).copied().unwrap_or_else(mat4_identity);
                    mat4_mul(&wm, &ibm)
                })
                .collect()
        })
        .collect();

    // 4. 眨眼 & 微笑表情权重（自然眨眼周期）
    let blink_cycle = (t_sec % 2.8) / 2.8;
    let blink_w = if blink_cycle > 0.42 && blink_cycle < 0.50 {
        let b = (blink_cycle - 0.42) / 0.08;
        (b * std::f32::consts::PI).sin()
    } else {
        0.0
    };
    let happy_w = if is_portrait { (u * 1.4).clamp(0.0, 0.55) } else { 0.25 };

    // 5. 逐网格应用表情 Morph Target + LBS 蒙皮
    let mut out = Vec::with_capacity(vrm.meshes.len());
    for (mi, mesh) in vrm.meshes.iter().enumerate() {
        let mut m = mesh.clone();
        let sd = vrm.mesh_skin_data.get(mi);
        if let Some(sd) = sd {
            // 先叠加表情变形
            if sd.blink_deltas.len() == m.positions.len() && blink_w > 1e-3 {
                for (p, d) in m.positions.iter_mut().zip(&sd.blink_deltas) {
                    p[0] += d[0] * blink_w;
                    p[1] += d[1] * blink_w;
                    p[2] += d[2] * blink_w;
                }
            }
            if sd.happy_deltas.len() == m.positions.len() && happy_w > 1e-3 {
                for (p, d) in m.positions.iter_mut().zip(&sd.happy_deltas) {
                    p[0] += d[0] * happy_w;
                    p[1] += d[1] * happy_w;
                    p[2] += d[2] * happy_w;
                }
            }
            // 再应用 4-bone Linear Blend Skinning
            if let Some(si) = sd.skin_index {
                if let Some(jmats) = skin_mats.get(si) {
                    if sd.joints.len() == m.positions.len() && sd.weights.len() == m.positions.len() {
                        for vi in 0..m.positions.len() {
                            let j = sd.joints[vi];
                            let w = sd.weights[vi];
                            let wsum = w[0] + w[1] + w[2] + w[3];
                            if wsum <= 1e-5 {
                                continue;
                            }
                            let p = m.positions[vi];
                            let n = m.normals[vi];
                            let mut sp = [0.0f32; 3];
                            let mut sn = [0.0f32; 3];
                            for k in 0..4 {
                                let wk = w[k] / wsum;
                                if wk <= 1e-5 {
                                    continue;
                                }
                                if let Some(mat) = jmats.get(j[k] as usize) {
                                    let tp = mat4_mul_point(mat, p);
                                    let tn = mat4_mul_dir(mat, n);
                                    sp[0] += tp[0] * wk;
                                    sp[1] += tp[1] * wk;
                                    sp[2] += tp[2] * wk;
                                    sn[0] += tn[0] * wk;
                                    sn[1] += tn[1] * wk;
                                    sn[2] += tn[2] * wk;
                                }
                            }
                            m.positions[vi] = sp;
                            m.normals[vi] = normalize3(sn);
                        }
                    }
                }
            }
        }
        out.push(m);
    }
    out
}

fn mat4_identity() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat4_from_trs(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> [f32; 16] {
    let [x, y, z, w] = quat_normalize(q);
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    [
        (1.0 - (yy + zz)) * s[0], (xy + wz) * s[0], (xz - wy) * s[0], 0.0,
        (xy - wz) * s[1], (1.0 - (xx + zz)) * s[1], (yz + wx) * s[1], 0.0,
        (xz + wy) * s[2], (yz - wx) * s[2], (1.0 - (xx + yy)) * s[2], 0.0,
        t[0], t[1], t[2], 1.0,
    ]
}

fn mat4_mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for c in 0..4 {
        for r in 0..4 {
            out[c * 4 + r] = a[r] * b[c * 4]
                + a[4 + r] * b[c * 4 + 1]
                + a[8 + r] * b[c * 4 + 2]
                + a[12 + r] * b[c * 4 + 3];
        }
    }
    out
}

#[inline]
fn mat4_mul_point(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

#[inline]
fn mat4_mul_dir(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    [
        m[0] * v[0] + m[4] * v[1] + m[8] * v[2],
        m[1] * v[0] + m[5] * v[1] + m[9] * v[2],
        m[2] * v[0] + m[6] * v[1] + m[10] * v[2],
    ]
}

fn quat_from_euler_xyz(rx: f32, ry: f32, rz: f32) -> [f32; 4] {
    let (sx, cx) = (rx * 0.5).sin_cos();
    let (sy, cy) = (ry * 0.5).sin_cos();
    let (sz, cz) = (rz * 0.5).sin_cos();
    [
        sx * cy * cz + cx * sy * sz,
        cx * sy * cz - sx * cy * sz,
        cx * cy * sz + sx * sy * cz,
        cx * cy * cz - sx * sy * sz,
    ]
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if len <= 1e-6 {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
    }
}

fn read_accessor_u16_vec4(accs: &[Value], bvs: &[Value], bin: &[u8], acc_idx: usize) -> Vec<[u16; 4]> {
    let Some(acc) = accs.get(acc_idx) else { return Vec::new(); };
    let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let comp = acc.get("componentType").and_then(|v| v.as_u64()).unwrap_or(5123);
    let Some(bv_idx) = acc.get("bufferView").and_then(|v| v.as_u64()) else { return Vec::new(); };
    let Some(bv) = bvs.get(bv_idx as usize) else { return Vec::new(); };
    let base = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
        + acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let elem = if comp == 5121 { 4 } else { 8 };
    let stride = bv.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(elem as u64) as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        if comp == 5121 {
            if off + 4 > bin.len() { break; }
            out.push([bin[off] as u16, bin[off+1] as u16, bin[off+2] as u16, bin[off+3] as u16]);
        } else {
            if off + 8 > bin.len() { break; }
            out.push([
                u16::from_le_bytes([bin[off], bin[off+1]]),
                u16::from_le_bytes([bin[off+2], bin[off+3]]),
                u16::from_le_bytes([bin[off+4], bin[off+5]]),
                u16::from_le_bytes([bin[off+6], bin[off+7]]),
            ]);
        }
    }
    out
}

fn read_accessor_vec4(accs: &[Value], bvs: &[Value], bin: &[u8], acc_idx: usize) -> Vec<[f32; 4]> {
    let Some(acc) = accs.get(acc_idx) else { return Vec::new(); };
    let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let Some(bv_idx) = acc.get("bufferView").and_then(|v| v.as_u64()) else { return Vec::new(); };
    let Some(bv) = bvs.get(bv_idx as usize) else { return Vec::new(); };
    let base = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
        + acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let stride = bv.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(16) as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        if off + 16 > bin.len() { break; }
        let f = |k: usize| f32::from_le_bytes([bin[off+k], bin[off+k+1], bin[off+k+2], bin[off+k+3]]);
        out.push([f(0), f(4), f(8), f(12)]);
    }
    out
}

fn read_accessor_mat4(accs: &[Value], bvs: &[Value], bin: &[u8], acc_idx: usize) -> Vec<[f32; 16]> {
    let Some(acc) = accs.get(acc_idx) else { return Vec::new(); };
    let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let Some(bv_idx) = acc.get("bufferView").and_then(|v| v.as_u64()) else { return Vec::new(); };
    let Some(bv) = bvs.get(bv_idx as usize) else { return Vec::new(); };
    let base = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
        + acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let stride = bv.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(64) as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        if off + 64 > bin.len() { break; }
        let mut m = [0.0f32; 16];
        for k in 0..16 {
            let b = off + k * 4;
            m[k] = f32::from_le_bytes([bin[b], bin[b+1], bin[b+2], bin[b+3]]);
        }
        out.push(m);
    }
    out
}

#[inline]
fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
fn mul3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
#[inline]
fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = dot3(v, v).sqrt();
    if len <= 1e-6 {
        [0.0, 1.0, 0.0]
    } else {
        [v[0] / len, v[1] / len, v[2] / len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn npr3d_bridge_twirl_renders_nonempty_moving_alpha_frames() {
        let spec = Npr3DClipSpec {
            canvas_w: 240,
            canvas_h: 180,
            vrm_path: None,
            action_preset: "bridge_walk_twirl_360".into(),
            light_dir: [-0.55, 0.55, -0.62],
            rim_color: [255, 198, 122],
            fov_deg: 34.0,
            duration_sec: 4.0,
            ..Npr3DClipSpec::default()
        };
        let f0 = render_npr3d_clip_frame(&spec, 0, 24.0);
        let f60 = render_npr3d_clip_frame(&spec, 60, 24.0);
        assert_eq!(f0.len(), 240 * 180 * 4);
        assert_ne!(f0, f60, "Walk vs 360 twirl frames must differ");
        let opaque_f0 = f0.chunks_exact(4).filter(|p| p[3] > 200).count();
        assert!(opaque_f0 > 1500, "3D cel-shaded character must render visibly, got {opaque_f0} px");
    }

    #[test]
    fn glb2_vrm_parser_reads_synthetic_vrm_binary() {
        // 构建一个最小合法 GLB2 + VRM 1.0 二进制块验证解析
        let mut bin = Vec::new();
        for f in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        let mut json_bytes = serde_json::to_vec(&serde_json::json!({
            "asset": { "version": "2.0" },
            "extensions": {
                "VRMC_vrm": {
                    "meta": { "name": "TestVrmGirl" },
                    "humanoid": { "humanBones": { "hips": {"node": 0}, "head": {"node": 1} } }
                }
            },
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" }],
            "meshes": [{ "name": "body", "primitives": [{ "attributes": { "POSITION": 0 } }] }]
        }))
        .unwrap();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total_len);
        glb.extend_from_slice(&0x46546C67u32.to_le_bytes());
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total_len as u32).to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x004E4942u32.to_le_bytes());
        glb.extend_from_slice(&bin);

        let parsed = import_glb_vrm_bytes(&glb).expect("parse synthetic VRM GLB");
        assert_eq!(parsed.title, "TestVrmGirl");
        assert_eq!(parsed.vrm_version, "VRM 1.0");
        assert_eq!(parsed.meshes.len(), 1);
        assert_eq!(parsed.meshes[0].positions.len(), 3);
        assert_eq!(parsed.humanoid_bones.len(), 2);
    }
}
