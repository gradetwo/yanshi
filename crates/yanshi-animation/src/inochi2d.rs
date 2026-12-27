//! 开源 Inochi2D (`.inp` / `.inx`) 2.5D 人偶格式解析器与导出器。
//!
//! 遵循 Inochi2D 公开二进制规范（BSD-2-Clause）：
//! - Header: 8 字节魔数 `b"TRNSRTS\0"` + 大端 `u32` JSON 字节数 + UTF-8 JSON（`meta`、`nodes` 树、`param` 参数空间）；
//! - Texture Section: 8 字节魔数 `b"TEX_SECT"` + 大端 `u32` 贴图数量 + 每张贴图 `[u32 len][u8 encoding (0=PNG, 1=TGA, 2=BC7)][payload]`。
//!
//! 解析后直接映射为 `Puppet25D`（包含层级树、三角网格、Alpha 遮罩裁切、1D/2D 参数网格插值、`deform` 逐顶点形变与 `SimplePhysics` 摆锤物理）。

use std::collections::HashMap;
use std::path::Path;

use serde_json::{json, Value};

use crate::puppet25d::{
    ParamBinding, ParamTarget, PartMesh, PartTexture, Puppet25D, PuppetParam, PuppetPart,
    PuppetPhysics,
};
use crate::timeline::{decode_base64, encode_base64, BlendMode};

const INP_MAGIC: &[u8; 8] = b"TRNSRTS\0";
const TEX_MAGIC: &[u8; 8] = b"TEX_SECT";

/// Inochi2D 导入结果与元信息摘要。
#[derive(Debug, Clone)]
pub struct Inochi2DImportResult {
    pub puppet: Puppet25D,
    pub author: String,
    pub version: String,
    pub texture_count: usize,
    pub warnings: Vec<String>,
}

/// 从磁盘 `.inp` 或 `.inx` 文件导入 Inochi2D 人偶。
pub fn import_inochi2d_file(
    path: impl AsRef<Path>,
    canvas_w: u32,
    canvas_h: u32,
) -> Result<Inochi2DImportResult, String> {
    let bytes = std::fs::read(path.as_ref())
        .map_err(|e| format!("读取 Inochi2D 文件失败 ({}): {e}", path.as_ref().display()))?;
    if bytes.starts_with(INP_MAGIC) {
        import_inochi2d_inp_bytes(&bytes, canvas_w, canvas_h)
    } else {
        let text = String::from_utf8(bytes)
            .map_err(|e| format!("Inochi2D JSON 文本编码无效: {e}"))?;
        import_inochi2d_json(&text, &[], canvas_w, canvas_h)
    }
}

/// 从 `.inp` 二进制字节流解析 Inochi2D 人偶（含内嵌 `TEX_SECT` PNG 贴图）。
pub fn import_inochi2d_inp_bytes(
    data: &[u8],
    canvas_w: u32,
    canvas_h: u32,
) -> Result<Inochi2DImportResult, String> {
    if data.len() < 12 || &data[0..8] != INP_MAGIC {
        return Err("无效的 Inochi2D .inp 文件头（缺少 TRNSRTS\\0 魔数）".to_string());
    }
    let json_len = u32::from_be_bytes([data[8], data[9], data[10], data[11]]) as usize;
    let json_end = 12usize.saturating_add(json_len);
    if json_end > data.len() {
        return Err(format!(
            "Inochi2D JSON 长度越界: declared={json_len}, available={}",
            data.len().saturating_sub(12)
        ));
    }
    let json_str = std::str::from_utf8(&data[12..json_end])
        .map_err(|e| format!("Inochi2D JSON UTF-8 解码失败: {e}"))?;

    let mut textures: Vec<Vec<u8>> = Vec::new();
    let mut cursor = json_end;
    if cursor + 12 <= data.len() && &data[cursor..cursor + 8] == TEX_MAGIC {
        cursor += 8;
        let tex_count = u32::from_be_bytes([
            data[cursor],
            data[cursor + 1],
            data[cursor + 2],
            data[cursor + 3],
        ]) as usize;
        cursor += 4;

        for _ in 0..tex_count {
            if cursor + 5 > data.len() {
                break;
            }
            let payload_len = u32::from_be_bytes([
                data[cursor],
                data[cursor + 1],
                data[cursor + 2],
                data[cursor + 3],
            ]) as usize;
            let _encoding = data[cursor + 4]; // 0 = PNG, 1 = TGA, 2 = BC7
            cursor += 5;
            if cursor + payload_len > data.len() {
                break;
            }
            textures.push(data[cursor..cursor + payload_len].to_vec());
            cursor += payload_len;
        }
    }

    import_inochi2d_json(json_str, &textures, canvas_w, canvas_h)
}

/// 解析 Inochi2D `puppet.json` 内容与外部贴图数组，生成 `Puppet25D`。
pub fn import_inochi2d_json(
    json_str: &str,
    textures: &[Vec<u8>],
    canvas_w: u32,
    canvas_h: u32,
) -> Result<Inochi2DImportResult, String> {
    let root: Value =
        serde_json::from_str(json_str).map_err(|e| format!("Inochi2D JSON 解析失败: {e}"))?;

    let meta = root.get("meta").unwrap_or(&Value::Null);
    let name = meta
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Inochi2D Puppet")
        .to_string();
    let author = meta
        .get("artist")
        .or_else(|| meta.get("rigger"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let version = meta
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("1.0")
        .to_string();

    let mut puppet = Puppet25D::new(name, canvas_w, canvas_h);
    let mut warnings = Vec::new();
    let mut uuid_to_part_id: HashMap<u64, String> = HashMap::new();
    let mut raw_physics: Vec<(String, u64, u64, f32, f32, f32)> = Vec::new();

    // 1. 递归遍历 `nodes` 树，提取 Part / Node / SimplePhysics。
    if let Some(root_node) = root.get("nodes") {
        walk_inochi_node(
            root_node,
            None,
            textures,
            &mut puppet,
            &mut uuid_to_part_id,
            &mut raw_physics,
            &mut warnings,
        );
    }

    // 解析 mask UUID 引用 → 部件 ID
    for part in &mut puppet.parts {
        if let Some(mask_raw) = &part.clip_by_part_id {
            if let Ok(uuid) = mask_raw.parse::<u64>() {
                if let Some(resolved) = uuid_to_part_id.get(&uuid) {
                    part.clip_by_part_id = Some(resolved.clone());
                } else {
                    part.clip_by_part_id = None;
                }
            }
        }
    }

    // 2. 解析 `param` 参数空间与绑定。
    let mut param_uuid_to_name: HashMap<u64, String> = HashMap::new();
    if let Some(params_arr) = root.get("param").and_then(|v| v.as_array()) {
        for p_val in params_arr {
            let Some(p_name) = p_val.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            if let Some(uuid) = p_val.get("uuid").and_then(|v| v.as_u64()) {
                param_uuid_to_name.insert(uuid, p_name.to_string());
            }
            let is_2d = p_val.get("is_vec2").and_then(|v| v.as_bool()).unwrap_or(false);
            let min = parse_vec2(p_val.get("min"), [-1.0, -1.0]);
            let max = parse_vec2(p_val.get("max"), [1.0, 1.0]);
            let defaults = parse_vec2(p_val.get("defaults"), [0.0, 0.0]);

            // Inochi2D `axis_points` 存储归一化 0..1 区间，需映射到 `[min, max]`。
            let (axis_x, axis_y) = parse_axis_points(p_val.get("axis_points"), min, max, is_2d);
            let nx = axis_x.len().max(1);
            let ny = axis_y.len().max(1);

            let mut param = PuppetParam {
                id: p_name.to_string(),
                is_2d,
                min,
                max,
                default_val: defaults,
                axis_x,
                axis_y,
                bindings: Vec::new(),
            };

            if let Some(bindings_arr) = p_val.get("bindings").and_then(|v| v.as_array()) {
                for b_val in bindings_arr {
                    let Some(node_uuid) = b_val.get("node").and_then(|v| v.as_u64()) else {
                        continue;
                    };
                    let Some(part_id) = uuid_to_part_id.get(&node_uuid) else {
                        continue;
                    };
                    let param_name = b_val
                        .get("param_name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let Some(target) = map_inochi_param_target(param_name) else {
                        continue;
                    };

                    if target == ParamTarget::DeformMesh {
                        let mut deform_values = vec![Vec::new(); nx * ny];
                        if let Some(outer) = b_val.get("values").and_then(|v| v.as_array()) {
                            for (ix, row) in outer.iter().enumerate().take(nx) {
                                if let Some(inner) = row.as_array() {
                                    for (iy, cell) in inner.iter().enumerate().take(ny) {
                                        if let Some(pts) = cell.as_array() {
                                            let parsed: Vec<[f32; 2]> = pts
                                                .iter()
                                                .map(|pt| parse_vec2(Some(pt), [0.0, 0.0]))
                                                .collect();
                                            deform_values[ix * ny + iy] = parsed;
                                        }
                                    }
                                }
                            }
                        }
                        param.bindings.push(ParamBinding {
                            part_id: part_id.clone(),
                            target,
                            scalar_values: Vec::new(),
                            deform_values,
                        });
                    } else {
                        let mut scalar_values = vec![0.0f32; nx * ny];
                        let is_rad = param_name == "transform.r.z";
                        if let Some(outer) = b_val.get("values").and_then(|v| v.as_array()) {
                            for (ix, row) in outer.iter().enumerate().take(nx) {
                                if let Some(inner) = row.as_array() {
                                    for (iy, cell) in inner.iter().enumerate().take(ny) {
                                        let mut v = cell.as_f64().unwrap_or(0.0) as f32;
                                        if is_rad {
                                            v = v.to_degrees();
                                        }
                                        scalar_values[ix * ny + iy] = v;
                                    }
                                }
                            }
                        }
                        param.bindings.push(ParamBinding {
                            part_id: part_id.clone(),
                            target,
                            scalar_values,
                            deform_values: Vec::new(),
                        });
                    }
                }
            }
            puppet.add_param(param);
        }
    }

    // 3. 还原 `SimplePhysics` 摆锤物理绑定。
    for (phys_id, parent_uuid, out_param_uuid, freq, damp, scale) in raw_physics {
        if let (Some(drv_id), Some(out_param)) = (
            uuid_to_part_id.get(&parent_uuid),
            param_uuid_to_name.get(&out_param_uuid),
        ) {
            puppet.add_physics(PuppetPhysics {
                id: phys_id,
                driver_part_id: drv_id.clone(),
                output_param_id: out_param.clone(),
                stiffness: (freq * 8.0).clamp(4.0, 30.0),
                damping: (damp * 4.0).clamp(0.8, 10.0),
                inertia_gain: scale.clamp(0.2, 3.0),
                wind_strength: 0.0,
                wind_freq_hz: 1.2,
                wind_phase_rad: 0.0,
            });
        }
    }

    Ok(Inochi2DImportResult {
        puppet,
        author,
        version,
        texture_count: textures.len(),
        warnings,
    })
}

/// 将 `Puppet25D` 序列化为标准 Inochi2D `.inp` 二进制字节流（支持互操作与闭环往返测试）。
pub fn export_inochi2d_inp_bytes(puppet: &Puppet25D) -> Result<Vec<u8>, String> {
    let mut part_uuids: HashMap<&str, u64> = HashMap::new();
    for (i, p) in puppet.parts.iter().enumerate() {
        part_uuids.insert(p.id.as_str(), 1000 + i as u64);
    }

    let mut tex_blobs: Vec<Vec<u8>> = Vec::new();
    let mut children_json: Vec<Value> = Vec::new();
    for p in &puppet.parts {
        let uuid = part_uuids[p.id.as_str()];
        let tex_idx = if !p.texture.rgba_b64.is_empty() {
            let raw = decode_base64(&p.texture.rgba_b64)?;
            let idx = tex_blobs.len();
            tex_blobs.push(raw);
            idx as i64
        } else {
            -1
        };

        let mut flat_verts = Vec::with_capacity(p.mesh.vertices.len() * 2);
        for v in &p.mesh.vertices {
            flat_verts.push(v[0]);
            flat_verts.push(v[1]);
        }
        let mut flat_uvs = Vec::with_capacity(p.mesh.uvs.len() * 2);
        for uv in &p.mesh.uvs {
            flat_uvs.push(uv[0]);
            flat_uvs.push(uv[1]);
        }
        let mut flat_indices = Vec::with_capacity(p.mesh.indices.len() * 3);
        for tri in &p.mesh.indices {
            flat_indices.extend_from_slice(tri);
        }

        let masks = match &p.clip_by_part_id {
            Some(mid) => match part_uuids.get(mid.as_str()) {
                Some(&muuid) => json!([{"source": muuid, "mode": "Mask"}]),
                None => json!([]),
            },
            None => json!([]),
        };

        children_json.push(json!({
            "uuid": uuid,
            "name": if p.name.is_empty() { &p.id } else { &p.name },
            "type": if p.mesh.indices.is_empty() { "Node" } else { "Part" },
            "enabled": p.visible,
            "zsort": -p.z_sort, // Inochi2D zsort 越小越靠前，导出时取反
            "transform": {
                "trans": [p.base_offset[0], p.base_offset[1], 0.0],
                "rot": [0.0, 0.0, p.base_rotation_deg.to_radians()],
                "scale": [p.base_scale[0], p.base_scale[1]]
            },
            "textures": [tex_idx, -1, -1],
            "opacity": p.opacity,
            "masks": masks,
            "mesh": {
                "verts": flat_verts,
                "uvs": flat_uvs,
                "indices": flat_indices,
                "origin": [0.0, 0.0]
            },
            "children": []
        }));
    }

    let mut params_json = Vec::new();
    for (pi, param) in puppet.parameters.iter().enumerate() {
        let nx = param.axis_x.len().max(1);
        let ny = param.axis_y.len().max(1);
        let span_x = (param.max[0] - param.min[0]).max(1e-5);
        let span_y = (param.max[1] - param.min[1]).max(1e-5);
        let norm_x: Vec<f32> = param
            .axis_x
            .iter()
            .map(|&v| ((v - param.min[0]) / span_x).clamp(0.0, 1.0))
            .collect();
        let norm_y: Vec<f32> = param
            .axis_y
            .iter()
            .map(|&v| ((v - param.min[1]) / span_y).clamp(0.0, 1.0))
            .collect();

        let mut bindings_json = Vec::new();
        for b in &param.bindings {
            let Some(&node_uuid) = part_uuids.get(b.part_id.as_str()) else {
                continue;
            };
            let param_name = match b.target {
                ParamTarget::TranslateX => "transform.t.x",
                ParamTarget::TranslateY => "transform.t.y",
                ParamTarget::RotateDeg => "transform.r.z",
                ParamTarget::ScaleX | ParamTarget::ScaleXMul => "transform.s.x",
                ParamTarget::ScaleY | ParamTarget::ScaleYMul => "transform.s.y",
                ParamTarget::Opacity => "opacity",
                ParamTarget::ZSort => "zSort",
                ParamTarget::DeformMesh => "deform",
            };
            let values = if b.target == ParamTarget::DeformMesh {
                let mut outer = Vec::with_capacity(nx);
                for ix in 0..nx {
                    let mut inner = Vec::with_capacity(ny);
                    for iy in 0..ny {
                        let pts = b.deform_values.get(ix * ny + iy).cloned().unwrap_or_default();
                        inner.push(json!(pts));
                    }
                    outer.push(json!(inner));
                }
                json!(outer)
            } else {
                let mut outer = Vec::with_capacity(nx);
                for ix in 0..nx {
                    let mut inner = Vec::with_capacity(ny);
                    for iy in 0..ny {
                        let mut v = b.scalar_values.get(ix * ny + iy).copied().unwrap_or(0.0);
                        if b.target == ParamTarget::RotateDeg {
                            v = v.to_radians();
                        }
                        inner.push(json!(v));
                    }
                    outer.push(json!(inner));
                }
                json!(outer)
            };
            bindings_json.push(json!({
                "node": node_uuid,
                "param_name": param_name,
                "values": values
            }));
        }

        params_json.push(json!({
            "uuid": 5000 + pi as u64,
            "name": param.id,
            "is_vec2": param.is_2d,
            "min": param.min,
            "max": param.max,
            "defaults": param.default_val,
            "axis_points": [norm_x, norm_y],
            "bindings": bindings_json
        }));
    }

    let doc = json!({
        "meta": {
            "name": puppet.name,
            "version": "1.0",
            "artist": "Yanshi"
        },
        "nodes": {
            "uuid": 1,
            "name": "Root",
            "type": "Node",
            "enabled": true,
            "zsort": 0.0,
            "transform": { "trans": [0.0, 0.0, 0.0], "rot": [0.0, 0.0, 0.0], "scale": [1.0, 1.0] },
            "children": children_json
        },
        "param": params_json
    });

    let json_bytes = serde_json::to_vec(&doc).map_err(|e| format!("序列化 Inochi2D JSON 失败: {e}"))?;
    let mut out = Vec::with_capacity(12 + json_bytes.len() + 12);
    out.extend_from_slice(INP_MAGIC);
    out.extend_from_slice(&(json_bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(TEX_MAGIC);
    out.extend_from_slice(&(tex_blobs.len() as u32).to_be_bytes());
    for blob in tex_blobs {
        out.extend_from_slice(&(blob.len() as u32).to_be_bytes());
        out.push(0u8); // PNG encoding flag
        out.extend_from_slice(&blob);
    }
    Ok(out)
}

fn walk_inochi_node(
    node: &Value,
    parent_id: Option<&str>,
    textures: &[Vec<u8>],
    puppet: &mut Puppet25D,
    uuid_to_part_id: &mut HashMap<u64, String>,
    raw_physics: &mut Vec<(String, u64, u64, f32, f32, f32)>,
    warnings: &mut Vec<String>,
) {
    let uuid = node.get("uuid").and_then(|v| v.as_u64()).unwrap_or(0);
    let node_type = node.get("type").and_then(|v| v.as_str()).unwrap_or("Node");
    let raw_name = node.get("name").and_then(|v| v.as_str()).unwrap_or("node");
    let part_id = format!("{}_{}", sanitize_id(raw_name), uuid);

    if node_type == "SimplePhysics" {
        if let Some(param_uuid) = node.get("param").and_then(|v| v.as_u64()) {
            let parent_uuid = parent_id
                .and_then(|pid| pid.rsplit('_').next())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let freq = node.get("frequency").and_then(|v| v.as_f64()).unwrap_or(1.5) as f32;
            let damp = node.get("angle_damping").and_then(|v| v.as_f64()).unwrap_or(0.5) as f32;
            let scale = node
                .get("output_scale")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0) as f32;
            raw_physics.push((part_id, parent_uuid, param_uuid, freq, damp, scale));
        }
        return;
    }

    uuid_to_part_id.insert(uuid, part_id.clone());

    let enabled = node.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    // Inochi2D 中 zsort 越小越靠前，取反后与 Puppet25D（越大越靠前）对齐。
    let z_sort = -(node.get("zsort").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32);
    let tf = node.get("transform").unwrap_or(&Value::Null);
    let trans = parse_vec2(tf.get("trans"), [0.0, 0.0]);
    let rot_deg = tf
        .get("rot")
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(2))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
        .to_degrees() as f32;
    let scale = parse_vec2(tf.get("scale"), [1.0, 1.0]);
    let opacity = node.get("opacity").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;

    let blend_mode = match node.get("blend_mode").and_then(|v| v.as_str()).unwrap_or("Normal") {
        "Multiply" => BlendMode::Multiply,
        "Screen" => BlendMode::Screen,
        "LinearDodge" | "Add" => BlendMode::Add,
        _ => BlendMode::SrcOver,
    };

    let clip_by_part_id = node
        .get("masks")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|m| m.get("source"))
        .and_then(|v| v.as_u64())
        .map(|u| u.to_string());

    let mut mesh = PartMesh::default();
    if let Some(m) = node.get("mesh") {
        let origin = parse_vec2(m.get("origin"), [0.0, 0.0]);
        if let Some(verts) = m.get("verts").and_then(|v| v.as_array()) {
            for pair in verts.chunks_exact(2) {
                let x = pair[0].as_f64().unwrap_or(0.0) as f32 - origin[0];
                let y = pair[1].as_f64().unwrap_or(0.0) as f32 - origin[1];
                mesh.vertices.push([x, y]);
            }
        }
        if let Some(uvs) = m.get("uvs").and_then(|v| v.as_array()) {
            for pair in uvs.chunks_exact(2) {
                let u = pair[0].as_f64().unwrap_or(0.0) as f32;
                let v = pair[1].as_f64().unwrap_or(0.0) as f32;
                mesh.uvs.push([u, v]);
            }
        }
        if let Some(indices) = m.get("indices").and_then(|v| v.as_array()) {
            for tri in indices.chunks_exact(3) {
                mesh.indices.push([
                    tri[0].as_u64().unwrap_or(0) as u32,
                    tri[1].as_u64().unwrap_or(0) as u32,
                    tri[2].as_u64().unwrap_or(0) as u32,
                ]);
            }
        }
    }

    let mut texture = PartTexture::default();
    if node_type == "Part" {
        if let Some(tex_idx) = node
            .get("textures")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_i64())
        {
            if tex_idx >= 0 {
                if let Some(blob) = textures.get(tex_idx as usize) {
                    texture.rgba_b64 = encode_base64(blob);
                } else {
                    warnings.push(format!("部件 '{raw_name}' 引用的贴图索引 {tex_idx} 超出范围"));
                }
            }
        }
    }

    puppet.add_part(PuppetPart {
        id: part_id.clone(),
        name: raw_name.to_string(),
        parent_id: parent_id.map(|s| s.to_string()),
        z_sort,
        texture,
        mesh,
        base_offset: trans,
        base_rotation_deg: rot_deg,
        base_scale: scale,
        opacity,
        blend_mode,
        clip_by_part_id,
        visible: enabled,
    });

    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        for ch in children {
            walk_inochi_node(
                ch,
                Some(&part_id),
                textures,
                puppet,
                uuid_to_part_id,
                raw_physics,
                warnings,
            );
        }
    }
}

fn map_inochi_param_target(name: &str) -> Option<ParamTarget> {
    match name {
        "transform.t.x" => Some(ParamTarget::TranslateX),
        "transform.t.y" => Some(ParamTarget::TranslateY),
        "transform.r.z" => Some(ParamTarget::RotateDeg),
        "transform.s.x" => Some(ParamTarget::ScaleX),
        "transform.s.y" => Some(ParamTarget::ScaleY),
        "opacity" => Some(ParamTarget::Opacity),
        "zSort" => Some(ParamTarget::ZSort),
        "deform" => Some(ParamTarget::DeformMesh),
        _ => None,
    }
}

fn parse_vec2(val: Option<&Value>, fallback: [f32; 2]) -> [f32; 2] {
    let Some(arr) = val.and_then(|v| v.as_array()) else {
        return fallback;
    };
    let x = arr.first().and_then(|v| v.as_f64()).unwrap_or(fallback[0] as f64) as f32;
    let y = arr.get(1).and_then(|v| v.as_f64()).unwrap_or(fallback[1] as f64) as f32;
    [x, y]
}

fn parse_axis_points(
    val: Option<&Value>,
    min: [f32; 2],
    max: [f32; 2],
    is_2d: bool,
) -> (Vec<f32>, Vec<f32>) {
    let mut ax = vec![min[0], max[0]];
    let mut ay = if is_2d { vec![min[1], max[1]] } else { vec![0.0] };
    if let Some(arr) = val.and_then(|v| v.as_array()) {
        if let Some(xs) = arr.first().and_then(|v| v.as_array()) {
            if !xs.is_empty() {
                ax = xs
                    .iter()
                    .map(|v| {
                        let t = v.as_f64().unwrap_or(0.0) as f32;
                        min[0] + t * (max[0] - min[0])
                    })
                    .collect();
            }
        }
        if is_2d {
            if let Some(ys) = arr.get(1).and_then(|v| v.as_array()) {
                if !ys.is_empty() {
                    ay = ys
                        .iter()
                        .map(|v| {
                            let t = v.as_f64().unwrap_or(0.0) as f32;
                            min[1] + t * (max[1] - min[1])
                        })
                        .collect();
                }
            }
        }
    }
    (ax, ay)
}

fn sanitize_id(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inochi2d_inp_export_and_import_roundtrip() {
        let mut puppet = Puppet25D::new("ElfMaid", 256, 256);
        puppet.add_part(PuppetPart {
            id: "face".into(),
            name: "Face".into(),
            parent_id: None,
            z_sort: 5.0,
            texture: PartTexture::default(),
            mesh: PartMesh::grid(80.0, 80.0, 2, 2),
            base_offset: [0.0, -10.0],
            base_rotation_deg: 0.0,
            base_scale: [1.0, 1.0],
            opacity: 1.0,
            blend_mode: BlendMode::SrcOver,
            clip_by_part_id: None,
            visible: true,
        });
        let mut head_yaw = PuppetParam::new_1d("HeadYaw", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        head_yaw.bindings.push(ParamBinding {
            part_id: "face".into(),
            target: ParamTarget::TranslateX,
            scalar_values: vec![-12.0, 0.0, 12.0],
            deform_values: vec![],
        });
        puppet.add_param(head_yaw);

        let inp_bytes = export_inochi2d_inp_bytes(&puppet).expect("export inp");
        assert!(inp_bytes.starts_with(INP_MAGIC));

        let imported = import_inochi2d_inp_bytes(&inp_bytes, 256, 256).expect("import inp");
        assert_eq!(imported.puppet.name, "ElfMaid");
        assert!(imported.puppet.parts.len() >= 2); // Root + Face
        assert_eq!(imported.puppet.parameters.len(), 1);
        assert_eq!(imported.puppet.parameters[0].id, "HeadYaw");
        assert_eq!(imported.puppet.parameters[0].bindings.len(), 1);
    }
}
