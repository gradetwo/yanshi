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

/// VRM / GLB2 解析结果。
#[derive(Debug, Clone)]
pub struct VrmGlbImportResult {
    pub title: String,
    pub author: String,
    pub vrm_version: String,
    pub humanoid_bones: Vec<String>,
    pub meshes: Vec<NprMesh3D>,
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
                humanoid_bones.extend(bones.keys().cloned());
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

    let mut meshes = Vec::new();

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
            }
        }
    }

    Ok(VrmGlbImportResult {
        title,
        author,
        vrm_version,
        humanoid_bones,
        meshes,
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
                // 动作预设：优雅 360° 转身（前 15% 正面微笑停顿 -> 平滑转身 -> 尾段定格）或半身特写慢转
                let (yaw, cam_y, target_y, cam_dist, bob_y) = if spec.action_preset == "portrait_turn" {
                    let swing = (u * std::f32::consts::TAU).sin() * 0.42;
                    (
                        base_yaw + swing,
                        min_y + height * 0.78,
                        min_y + height * 0.77,
                        height * 0.78,
                        (t_sec * 2.2).sin() * 0.008,
                    )
                } else {
                    let smooth_u = u * u * (3.0 - 2.0 * u);
                    (
                        base_yaw + smooth_u * std::f32::consts::TAU,
                        center_y + height * 0.05,
                        center_y + height * 0.02,
                        height * 1.92,
                        (t_sec * 4.5).sin().abs() * 0.015,
                    )
                };

                let rotated: Vec<NprMesh3D> = loaded
                    .meshes
                    .iter()
                    .map(|m| {
                        let mut c = m.clone();
                        transform_mesh(&mut c, [0.0, bob_y, 0.0], [0.0, yaw, 0.0], [1.0, 1.0, 1.0]);
                        c
                    })
                    .collect();
                return rasterize_npr3d_meshes(
                    cw,
                    ch,
                    &rotated,
                    [0.0, cam_y, cam_dist],
                    [0.0, target_y, 0.0],
                    spec.fov_deg,
                    normalize3(spec.light_dir),
                    spec.rim_color,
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
    if canvas_w == 0 || canvas_h == 0 {
        return Vec::new();
    }
    // 2×2 超采样抗锯齿（画幅 <= 1280 时自动开启，彻底消除轮廓锯齿与像素块感）
    let ss: u32 = if canvas_w <= 1280 && canvas_h <= 720 { 2 } else { 1 };
    let rw = canvas_w * ss;
    let rh = canvas_h * ss;
    let hi_rgba = rasterize_npr3d_internal(rw, rh, meshes, cam_pos, cam_target, fov_deg, light_dir, rim_color);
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
) -> Vec<u8> {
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

            let inv_z0 = 1.0 / v0[2];
            let inv_z1 = 1.0 / v1[2];
            let inv_z2 = 1.0 / v2[2];

            for y in min_y..=max_y {
                let py = y as f32 + 0.5;
                for x in min_x..=max_x {
                    let px = x as f32 + 0.5;
                    let w0 = ((v1[0] - px) * (v2[1] - py) - (v1[1] - py) * (v2[0] - px)) * inv_area;
                    let w1 = ((v2[0] - px) * (v0[1] - py) - (v2[1] - py) * (v0[0] - px)) * inv_area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let inv_z = w0 * inv_z0 + w1 * inv_z1 + w2 * inv_z2;
                    let z = 1.0 / inv_z;
                    let idx = (y as usize) * (canvas_w as usize) + (x as usize);
                    if z >= zbuf[idx] {
                        continue;
                    }

                    // 透视校正重心权重
                    let pw0 = w0 * inv_z0 * z;
                    let pw1 = w1 * inv_z1 * z;
                    let pw2 = w2 * inv_z2 * z;

                    // 采样贴图（含 Alpha 裁切：睫毛/眉毛/眼高光清晰不留黑框）
                    let (base_r, base_g, base_b, tex_a) = if let Some(t) = tex {
                        let u = uv0[0] * pw0 + uv1[0] * pw1 + uv2[0] * pw2;
                        let v = uv0[1] * pw0 + uv1[1] * pw1 + uv2[1] * pw2;
                        let s = t.sample_bilinear(u, v);
                        if s[3] < cutoff {
                            continue;
                        }
                        (
                            s[0] * (mat.lit_color[0] as f32 / 255.0),
                            s[1] * (mat.lit_color[1] as f32 / 255.0),
                            s[2] * (mat.lit_color[2] as f32 / 255.0),
                            s[3],
                        )
                    } else {
                        (
                            mat.lit_color[0] as f32,
                            mat.lit_color[1] as f32,
                            mat.lit_color[2] as f32,
                            mat.lit_color[3] as f32,
                        )
                    };

                    // 逐像素平滑法线插值（彻底消除低面数块状感）
                    let n = normalize3([
                        n0[0] * pw0 + n1[0] * pw1 + n2[0] * pw2,
                        n0[1] * pw0 + n1[1] * pw1 + n2[1] * pw2,
                        n0[2] * pw0 + n1[2] * pw1 + n2[2] * pw2,
                    ]);
                    let ndl = dot3(n, light_dir);
                    let toon = ((ndl - mat.shade_shift) / 0.12 + 0.5).clamp(0.0, 1.0);

                    let (mut r, mut g, mut b) = if tex.is_some() {
                        // 贴图模式：暗面乘以 MToon shade_color 系数（冷紫/暖粉阴影而非死灰）
                        let sr = base_r * (mat.shade_color[0] as f32 / 255.0);
                        let sg = base_g * (mat.shade_color[1] as f32 / 255.0);
                        let sb = base_b * (mat.shade_color[2] as f32 / 255.0);
                        (
                            sr * (1.0 - toon) + base_r * toon,
                            sg * (1.0 - toon) + base_g * toon,
                            sb * (1.0 - toon) + base_b * toon,
                        )
                    } else {
                        (
                            mat.shade_color[0] as f32 * (1.0 - toon) + base_r * toon,
                            mat.shade_color[1] as f32 * (1.0 - toon) + base_g * toon,
                            mat.shade_color[2] as f32 * (1.0 - toon) + base_b * toon,
                        )
                    };

                    if mat.rim_strength > 1e-3 {
                        let wp = [
                            wp0[0] * pw0 + wp1[0] * pw1 + wp2[0] * pw2,
                            wp0[1] * pw0 + wp1[1] * pw1 + wp2[1] * pw2,
                            wp0[2] * pw0 + wp1[2] * pw1 + wp2[2] * pw2,
                        ];
                        let view_dir = normalize3(sub3(cam_pos, wp));
                        let fresnel = (1.0 - dot3(n, view_dir).max(0.0)).powf(2.8);
                        let rim_mask = ((ndl + 0.35).clamp(0.0, 1.0) * fresnel * mat.rim_strength).clamp(0.0, 0.72);
                        r = r * (1.0 - rim_mask) + rim_color[0] as f32 * rim_mask;
                        g = g * (1.0 - rim_mask) + rim_color[1] as f32 * rim_mask;
                        b = b * (1.0 - rim_mask) + rim_color[2] as f32 * rim_mask;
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

    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let w0 = ((v1[0] - px) * (v2[1] - py) - (v1[1] - py) * (v2[0] - px)) * inv_area;
            let w1 = ((v2[0] - px) * (v0[1] - py) - (v2[1] - py) * (v0[0] - px)) * inv_area;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                continue;
            }
            let z = 1.0 / (w0 * inv_z0 + w1 * inv_z1 + w2 * inv_z2);
            let idx = (y as usize) * (w as usize) + (x as usize);
            if z < zbuf[idx] {
                zbuf[idx] = z;
                let p = idx * 4;
                rgba[p] = color[0];
                rgba[p + 1] = color[1];
                rgba[p + 2] = color[2];
                rgba[p + 3] = color[3];
            }
        }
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
