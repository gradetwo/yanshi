//! 2D 位图三角网格蒙皮变形引擎（借鉴 OpenToonz Plastic Tool 与 SkelForm）。
//!
//! 核心能力：
//! - 对任意手绘/AI 分层位图自动构建透明区域剔除的三角网格（Plastic Mesh）；
//! - 基于绑定姿态（Bind Pose）骨骼线段距离自动计算平滑多骨权重（无需手动刷权重）；
//! - 线性混合蒙皮（Linear Blend Skinning, LBS）驱动顶点柔性变形；
//! - 遵循 Top-Left 填充规则与双线性纹理采样的无接缝三角形光栅化。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::keyframe::Affine2D;
use crate::rig::SolvedBone;

/// 可选显式 2D 蒙皮网格（兼容 SkelForm `.skf` 等外部网格与权重导入）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkinnedMeshData {
    /// 绑定姿态下每个顶点的世界/骨架坐标 `[x, y]`。
    pub vertices: Vec<[f32; 2]>,
    /// 归一化纹理坐标 `[u, v]`（范围 `0.0..=1.0`）。
    pub uvs: Vec<[f32; 2]>,
    /// 三角形顶点索引三元组 `[i0, i1, i2]`。
    pub indices: Vec<[u32; 3]>,
    /// 可选显式每顶点骨骼权重（与 `vertices` 等长）；为空时自动按绑定姿态骨骼距离生成。
    #[serde(default)]
    pub weights: Vec<Vec<(String, f32)>>,
}

/// 为位图自动生成 Plastic-Tool 风格的规则三角网格，并自动剔除完全透明的格子。
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_auto_grid_mesh(
    img_w: u32,
    img_h: u32,
    pixels: &[u8],
    origin_x: f32,
    origin_y: f32,
    scale_x: f32,
    scale_y: f32,
    grid_cols: u32,
    grid_rows: u32,
) -> SkinnedMeshData {
    let cols = grid_cols.clamp(2, 64);
    let rows = grid_rows.clamp(2, 64);
    let draw_w = img_w as f32 * scale_x;
    let draw_h = img_h as f32 * scale_y;

    let vx_count = (cols + 1) as usize;
    let vy_count = (rows + 1) as usize;
    let mut vertices = Vec::with_capacity(vx_count * vy_count);
    let mut uvs = Vec::with_capacity(vx_count * vy_count);

    for r in 0..=rows {
        let v = r as f32 / rows as f32;
        let py = origin_y + v * draw_h;
        for c in 0..=cols {
            let u = c as f32 / cols as f32;
            let px = origin_x + u * draw_w;
            vertices.push([px, py]);
            uvs.push([u, v]);
        }
    }

    let mut indices = Vec::with_capacity((cols * rows * 2) as usize);
    let has_valid_pixels = pixels.len() >= (img_w as usize) * (img_h as usize) * 4 && img_w > 0 && img_h > 0;

    for r in 0..rows {
        for c in 0..cols {
            if has_valid_pixels && !cell_has_opaque_pixel(pixels, img_w, img_h, c, r, cols, rows) {
                continue;
            }
            let i00 = r * (cols + 1) + c;
            let i10 = i00 + 1;
            let i01 = i00 + (cols + 1);
            let i11 = i01 + 1;

            // 交替对角线切分，消除单向弯曲时的各向异性剪切伪影
            if (r + c) % 2 == 0 {
                indices.push([i00, i10, i11]);
                indices.push([i00, i11, i01]);
            } else {
                indices.push([i00, i10, i01]);
                indices.push([i10, i11, i01]);
            }
        }
    }

    SkinnedMeshData {
        vertices,
        uvs,
        indices,
        weights: Vec::new(),
    }
}

fn cell_has_opaque_pixel(
    pixels: &[u8],
    img_w: u32,
    img_h: u32,
    c: u32,
    r: u32,
    cols: u32,
    rows: u32,
) -> bool {
    let x0 = ((c as f32 / cols as f32) * img_w as f32).floor() as i32 - 1;
    let x1 = (((c + 1) as f32 / cols as f32) * img_w as f32).ceil() as i32 + 1;
    let y0 = ((r as f32 / rows as f32) * img_h as f32).floor() as i32 - 1;
    let y1 = (((r + 1) as f32 / rows as f32) * img_h as f32).ceil() as i32 + 1;

    let min_x = x0.clamp(0, img_w as i32 - 1) as u32;
    let max_x = x1.clamp(0, img_w as i32 - 1) as u32;
    let min_y = y0.clamp(0, img_h as i32 - 1) as u32;
    let max_y = y1.clamp(0, img_h as i32 - 1) as u32;

    for py in min_y..=max_y {
        let row_off = (py * img_w) as usize;
        for px in min_x..=max_x {
            let a = pixels[(row_off + px as usize) * 4 + 3];
            if a > 0 {
                return true;
            }
        }
    }
    false
}

/// 点到 2D 线段的欧氏距离。
#[inline]
#[must_use]
pub fn point_to_segment_distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len_sq = abx * abx + aby * aby;
    if len_sq < 1e-6 {
        return ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt();
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len_sq).clamp(0.0, 1.0);
    let cx = a[0] + abx * t;
    let cy = a[1] + aby * t;
    ((p[0] - cx).powi(2) + (p[1] - cy).powi(2)).sqrt()
}

/// 基于绑定姿态骨骼线段距离自动计算每个顶点的平滑多骨权重（归一化至总和为 1.0）。
#[must_use]
pub fn compute_auto_bone_weights(
    vertices: &[[f32; 2]],
    bind_pose: &BTreeMap<String, SolvedBone>,
    candidate_bone_ids: &[String],
    falloff: f32,
    max_influences: u8,
) -> Vec<Vec<(String, f32)>> {
    let bones: Vec<(&String, &SolvedBone)> = if candidate_bone_ids.is_empty() {
        bind_pose.iter().collect()
    } else {
        candidate_bone_ids
            .iter()
            .filter_map(|id| bind_pose.get_key_value(id))
            .collect()
    };

    if bones.is_empty() {
        return vec![Vec::new(); vertices.len()];
    }

    let power = falloff.clamp(0.5, 8.0);
    let max_inf = (max_influences as usize).clamp(1, 8);
    let mut out = Vec::with_capacity(vertices.len());
    let mut scratch: Vec<(String, f32)> = Vec::with_capacity(bones.len());

    for &v in vertices {
        scratch.clear();
        for &(id, bone) in &bones {
            let d = point_to_segment_distance(v, [bone.start_x, bone.start_y], [bone.end_x, bone.end_y]);
            let w = 1.0 / (d + 1.5).powf(power);
            scratch.push((id.clone(), w));
        }
        scratch.sort_by(|a, b| b.1.total_cmp(&a.1));
        scratch.truncate(max_inf);
        let sum: f32 = scratch.iter().map(|(_, w)| *w).sum();
        if sum > 1e-8 {
            for (_, w) in &mut scratch {
                *w /= sum;
            }
        }
        out.push(scratch.clone());
    }

    out
}

/// 执行线性混合蒙皮（LBS）：根据 `bind_pose` 与 `current_pose` 计算变形后的顶点位置。
#[must_use]
pub fn deform_vertices_lbs(
    vertices: &[[f32; 2]],
    weights: &[Vec<(String, f32)>],
    bind_pose: &BTreeMap<String, SolvedBone>,
    current_pose: &BTreeMap<String, SolvedBone>,
) -> Vec<[f32; 2]> {
    let mut skin_mats: BTreeMap<&str, Affine2D> = BTreeMap::new();
    for (id, bind_bone) in bind_pose {
        let Some(cur_bone) = current_pose.get(id) else {
            continue;
        };
        let Some(inv_bind) = bind_bone.world_affine.invert() else {
            continue;
        };
        skin_mats.insert(id.as_str(), cur_bone.world_affine.then_after(inv_bind));
    }

    let mut deformed = Vec::with_capacity(vertices.len());
    for (i, &v) in vertices.iter().enumerate() {
        let Some(infs) = weights.get(i) else {
            deformed.push(v);
            continue;
        };
        if infs.is_empty() {
            deformed.push(v);
            continue;
        }
        let mut sx = 0.0f32;
        let mut sy = 0.0f32;
        let mut total_w = 0.0f32;
        for (bid, w) in infs {
            if *w <= 0.0 {
                continue;
            }
            if let Some(m) = skin_mats.get(bid.as_str()) {
                let (tx, ty) = m.transform_point(v[0], v[1]);
                sx += tx * *w;
                sy += ty * *w;
                total_w += *w;
            }
        }
        if total_w > 1e-6 {
            deformed.push([sx / total_w, sy / total_w]);
        } else {
            deformed.push(v);
        }
    }
    deformed
}

/// 2D 体积保持双四元数蒙皮（2D Dual-Quaternion / Planar SE(2) Rigid Blending）：
/// 彻底消除传统 LBS 在膝盖、手肘 90°~140° 大角度弯曲时出现的“糖果纸/塌陷变细”伪影，
/// 同时完整保留骨骼挤压拉伸（Squash & Stretch）缩放能力。
#[must_use]
pub fn deform_vertices_dqs(
    vertices: &[[f32; 2]],
    weights: &[Vec<(String, f32)>],
    bind_pose: &BTreeMap<String, SolvedBone>,
    current_pose: &BTreeMap<String, SolvedBone>,
) -> Vec<[f32; 2]> {
    // 预计算每根骨骼的绑定/当前位姿与局部缩放（使用主导骨骼局部原点消除大位移平移过冲伪影）
    struct BoneXform {
        bind_start: [f32; 2],
        cur_start: [f32; 2],
        qr: [f32; 2], // (cos(dtheta/2), sin(dtheta/2))
        cos_t: f32,
        sin_t: f32,
        has_scale: bool,
        scale_in_bind: Affine2D,
    }

    let mut xforms: BTreeMap<&str, BoneXform> = BTreeMap::new();
    for (id, bind_bone) in bind_pose {
        let Some(cur_bone) = current_pose.get(id) else {
            continue;
        };
        let Some(inv_bind) = bind_bone.world_affine.invert() else {
            continue;
        };
        let ca = cur_bone.world_affine;
        let sx = (ca.a * ca.a + ca.b * ca.b).sqrt();
        let sy = (ca.c * ca.c + ca.d * ca.d).sqrt();
        let has_scale = (sx - 1.0).abs() > 1e-3 || (sy - 1.0).abs() > 1e-3;

        let dtheta = (cur_bone.world_angle_deg - bind_bone.world_angle_deg).to_radians();
        let half = dtheta * 0.5;
        let qr = [libm::cosf(half), libm::sinf(half)];
        let cos_t = libm::cosf(dtheta);
        let sin_t = libm::sinf(dtheta);

        let scale_in_bind = if has_scale {
            bind_bone
                .world_affine
                .then_after(Affine2D::scale(sx, sy))
                .then_after(inv_bind)
        } else {
            Affine2D::identity()
        };

        xforms.insert(
            id.as_str(),
            BoneXform {
                bind_start: [bind_bone.start_x, bind_bone.start_y],
                cur_start: [cur_bone.start_x, cur_bone.start_y],
                qr,
                cos_t,
                sin_t,
                has_scale,
                scale_in_bind,
            },
        );
    }

    let mut deformed = Vec::with_capacity(vertices.len());
    for (i, &v) in vertices.iter().enumerate() {
        let Some(infs) = weights.get(i) else {
            deformed.push(v);
            continue;
        };
        if infs.is_empty() {
            deformed.push(v);
            continue;
        }

        // 1) 若任一影响骨骼带挤压拉伸缩放，先在绑定空间按权重应用局部缩放
        let any_scale = infs
            .iter()
            .any(|(bid, w)| *w > 0.0 && xforms.get(bid.as_str()).is_some_and(|d| d.has_scale));
        let v_work = if any_scale {
            let mut sx = 0.0f32;
            let mut sy = 0.0f32;
            let mut tw = 0.0f32;
            for (bid, w) in infs {
                if *w <= 0.0 {
                    continue;
                }
                if let Some(d) = xforms.get(bid.as_str()) {
                    let (px, py) = if d.has_scale {
                        d.scale_in_bind.transform_point(v[0], v[1])
                    } else {
                        (v[0], v[1])
                    };
                    sx += px * *w;
                    sy += py * *w;
                    tw += *w;
                }
            }
            if tw > 1e-6 {
                [sx / tw, sy / tw]
            } else {
                v
            }
        } else {
            v
        };

        // 2) 选择最大权重骨骼作为局部平移参考系，保证大范围行走（如 +800px）时零平移过冲尖刺
        let Some((dom_bid, _)) = infs
            .iter()
            .filter(|(bid, w)| *w > 0.0 && xforms.contains_key(bid.as_str()))
            .max_by(|a, b| a.1.total_cmp(&b.1))
        else {
            deformed.push(v_work);
            continue;
        };
        let dom = &xforms[dom_bid.as_str()];
        let ref_bind = dom.bind_start;
        let ref_cur = dom.cur_start;
        let v_loc = [v_work[0] - ref_bind[0], v_work[1] - ref_bind[1]];

        // 3) 在局部参考系中执行 2D 对偶复数刚体混合（带半球对齐）
        let mut ref_qr: Option<[f32; 2]> = None;
        let mut qr_sum = [0.0f32; 2];
        let mut qd_sum = [0.0f32; 2];
        let mut total_w = 0.0f32;

        for (bid, w) in infs {
            if *w <= 0.0 {
                continue;
            }
            let Some(d) = xforms.get(bid.as_str()) else {
                continue;
            };
            let b_loc = [d.bind_start[0] - ref_bind[0], d.bind_start[1] - ref_bind[1]];
            let c_loc = [d.cur_start[0] - ref_cur[0], d.cur_start[1] - ref_cur[1]];
            let rbx = d.cos_t * b_loc[0] - d.sin_t * b_loc[1];
            let rby = d.sin_t * b_loc[0] + d.cos_t * b_loc[1];
            let tx = c_loc[0] - rbx;
            let ty = c_loc[1] - rby;
            let qd = [
                0.5 * (tx * d.qr[0] - ty * d.qr[1]),
                0.5 * (tx * d.qr[1] + ty * d.qr[0]),
            ];

            let sign = match ref_qr {
                None => {
                    ref_qr = Some(d.qr);
                    1.0f32
                }
                Some(r0) => {
                    if r0[0] * d.qr[0] + r0[1] * d.qr[1] < 0.0 {
                        -1.0f32
                    } else {
                        1.0f32
                    }
                }
            };
            let sw = *w * sign;
            qr_sum[0] += d.qr[0] * sw;
            qr_sum[1] += d.qr[1] * sw;
            qd_sum[0] += qd[0] * sw;
            qd_sum[1] += qd[1] * sw;
            total_w += *w;
        }

        let norm = (qr_sum[0] * qr_sum[0] + qr_sum[1] * qr_sum[1]).sqrt();
        if total_w <= 1e-6 || norm <= 1e-6 {
            deformed.push(v_work);
            continue;
        }
        let inv_n = 1.0 / norm;
        let c = qr_sum[0] * inv_n;
        let s = qr_sum[1] * inv_n;
        let dx = qd_sum[0] * inv_n;
        let dy = qd_sum[1] * inv_n;

        let cos_t = c * c - s * s;
        let sin_t = 2.0 * c * s;
        let tx = 2.0 * (dx * c + dy * s);
        let ty = 2.0 * (dy * c - dx * s);

        let rx = cos_t * v_loc[0] - sin_t * v_loc[1] + tx + ref_cur[0];
        let ry = sin_t * v_loc[0] + cos_t * v_loc[1] + ty + ref_cur[1];
        deformed.push([rx, ry]);
    }

    deformed
}

/// Catmull-Rom 样条平滑细分（用于 `SkinnedVector` 矢量蒙皮轮廓，使关节弯曲呈顺滑手绘弧线）。
#[must_use]
pub fn subdivide_catmull_rom(points: &[[f32; 2]], closed: bool, subdivisions: u8) -> Vec<[f32; 2]> {
    let n = points.len();
    if n < 3 || subdivisions == 0 {
        return points.to_vec();
    }
    let steps = (subdivisions as usize).clamp(1, 16);
    let seg_count = if closed { n } else { n - 1 };
    let mut out = Vec::with_capacity(seg_count * steps + 1);

    let get_pt = |idx: isize| -> [f32; 2] {
        if closed {
            let m = ((idx % n as isize) + n as isize) as usize % n;
            points[m]
        } else {
            let m = idx.clamp(0, (n - 1) as isize) as usize;
            points[m]
        }
    };

    for i in 0..seg_count {
        let p0 = get_pt(i as isize - 1);
        let p1 = get_pt(i as isize);
        let p2 = get_pt(i as isize + 1);
        let p3 = get_pt(i as isize + 2);

        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1[0])
                    + (-p0[0] + p2[0]) * t
                    + (2.0 * p0[0] - 5.0 * p1[0] + 4.0 * p2[0] - p3[0]) * t2
                    + (-p0[0] + 3.0 * p1[0] - 3.0 * p2[0] + p3[0]) * t3);
            let y = 0.5
                * ((2.0 * p1[1])
                    + (-p0[1] + p2[1]) * t
                    + (2.0 * p0[1] - 5.0 * p1[1] + 4.0 * p2[1] - p3[1]) * t2
                    + (-p0[1] + 3.0 * p1[1] - 3.0 * p2[1] + p3[1]) * t3);
            out.push([x, y]);
        }
    }
    if !closed {
        out.push(points[n - 1]);
    }
    out
}

#[inline]
fn edge_fn(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (c[0] - a[0]) * (b[1] - a[1]) - (c[1] - a[1]) * (b[0] - a[0])
}

#[inline]
fn is_top_left(a: [f32; 2], b: [f32; 2]) -> bool {
    let dy = b[1] - a[1];
    let dx = b[0] - a[0];
    dy > 0.0 || (dy == 0.0 && dx < 0.0)
}

#[inline]
fn sample_bilinear_rgba(pixels: &[u8], w: u32, h: u32, u: f32, v: f32) -> [f32; 4] {
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) || w == 0 || h == 0 {
        return [0.0; 4];
    }
    let fx = (u * (w as f32 - 1.0)).clamp(0.0, (w - 1) as f32);
    let fy = (v * (h as f32 - 1.0)).clamp(0.0, (h - 1) as f32);
    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let fetch = |x: u32, y: u32| -> [f32; 4] {
        let idx = ((y * w + x) * 4) as usize;
        [
            pixels[idx] as f32,
            pixels[idx + 1] as f32,
            pixels[idx + 2] as f32,
            pixels[idx + 3] as f32,
        ]
    };

    let c00 = fetch(x0, y0);
    let c10 = fetch(x1, y0);
    let c01 = fetch(x0, y1);
    let c11 = fetch(x1, y1);

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    // 预乘 alpha 双线性插值，消除透明边缘黑边伪影
    let p00_a = c00[3] / 255.0;
    let p10_a = c10[3] / 255.0;
    let p01_a = c01[3] / 255.0;
    let p11_a = c11[3] / 255.0;

    let a = (p00_a * w00 + p10_a * w10 + p01_a * w01 + p11_a * w11).clamp(0.0, 1.0);
    if a <= 1e-4 {
        return [0.0; 4];
    }
    let r = (c00[0] * p00_a * w00 + c10[0] * p10_a * w10 + c01[0] * p01_a * w01 + c11[0] * p11_a * w11) / a;
    let g = (c00[1] * p00_a * w00 + c10[1] * p10_a * w10 + c01[1] * p01_a * w01 + c11[1] * p11_a * w11) / a;
    let b = (c00[2] * p00_a * w00 + c10[2] * p10_a * w10 + c01[2] * p01_a * w01 + c11[2] * p11_a * w11) / a;
    [r.clamp(0.0, 255.0), g.clamp(0.0, 255.0), b.clamp(0.0, 255.0), a]
}

/// 将变形后的带纹理三角网格光栅化到 RGBA 画布（支持 Top-Left 无缝填充与预乘 SrcOver 混合）。
#[allow(clippy::too_many_arguments)]
pub fn rasterize_textured_mesh(
    buf: &mut [u8],
    canvas_w: u32,
    canvas_h: u32,
    vertices: &[[f32; 2]],
    uvs: &[[f32; 2]],
    indices: &[[u32; 3]],
    tex_pixels: &[u8],
    tex_w: u32,
    tex_h: u32,
    opacity: f32,
) {
    if canvas_w == 0 || canvas_h == 0 || tex_w == 0 || tex_h == 0 || opacity <= 1e-4 {
        return;
    }
    if buf.len() < (canvas_w as usize) * (canvas_h as usize) * 4
        || tex_pixels.len() < (tex_w as usize) * (tex_h as usize) * 4
    {
        return;
    }

    let cw_i = canvas_w as i32;
    let ch_i = canvas_h as i32;
    let op = opacity.clamp(0.0, 1.0);

    for &[i0, i1, i2] in indices {
        let (Some(&v0), Some(&v1), Some(&v2)) = (
            vertices.get(i0 as usize),
            vertices.get(i1 as usize),
            vertices.get(i2 as usize),
        ) else {
            continue;
        };
        let (Some(&t0), Some(&t1), Some(&t2)) = (
            uvs.get(i0 as usize),
            uvs.get(i1 as usize),
            uvs.get(i2 as usize),
        ) else {
            continue;
        };

        let p0 = v0;
        let mut p1 = v1;
        let mut p2 = v2;
        let uv0 = t0;
        let mut uv1 = t1;
        let mut uv2 = t2;

        let mut area = edge_fn(p0, p1, p2);
        if area.abs() < 1e-4 {
            continue;
        }
        if area < 0.0 {
            std::mem::swap(&mut p1, &mut p2);
            std::mem::swap(&mut uv1, &mut uv2);
            area = -area;
        }
        let inv_area = 1.0 / area;

        let min_x = p0[0].min(p1[0]).min(p2[0]).floor() as i32;
        let max_x = p0[0].max(p1[0]).max(p2[0]).ceil() as i32;
        let min_y = p0[1].min(p1[1]).min(p2[1]).floor() as i32;
        let max_y = p0[1].max(p1[1]).max(p2[1]).ceil() as i32;

        if max_x < 0 || max_y < 0 || min_x >= cw_i || min_y >= ch_i {
            continue;
        }
        let x0 = min_x.clamp(0, cw_i - 1);
        let x1 = max_x.clamp(0, cw_i - 1);
        let y0 = min_y.clamp(0, ch_i - 1);
        let y1 = max_y.clamp(0, ch_i - 1);

        let tl0 = is_top_left(p1, p2);
        let tl1 = is_top_left(p2, p0);
        let tl2 = is_top_left(p0, p1);

        const INV_255: f32 = 1.0 / 255.0;
        let de0_dx = p2[1] - p1[1];
        let de1_dx = p0[1] - p2[1];
        let de2_dx = p1[1] - p0[1];
        let de0_dy = p1[0] - p2[0];
        let de1_dy = p2[0] - p0[0];
        let de2_dy = p0[0] - p1[0];

        let p_start = [x0 as f32 + 0.5, y0 as f32 + 0.5];
        let mut e0_row = edge_fn(p1, p2, p_start);
        let mut e1_row = edge_fn(p2, p0, p_start);
        let mut e2_row = edge_fn(p0, p1, p_start);

        for py in y0..=y1 {
            let mut e0 = e0_row;
            let mut e1 = e1_row;
            let mut e2 = e2_row;
            let row_off = (py as u32 * canvas_w) as usize;
            for px in x0..=x1 {
                let inside = (e0 > 0.0 || (e0 == 0.0 && tl0))
                    && (e1 > 0.0 || (e1 == 0.0 && tl1))
                    && (e2 > 0.0 || (e2 == 0.0 && tl2));
                if inside {
                    let b0 = e0 * inv_area;
                    let b1 = e1 * inv_area;
                    let b2 = e2 * inv_area;

                    let u = b0 * uv0[0] + b1 * uv1[0] + b2 * uv2[0];
                    let v = b0 * uv0[1] + b1 * uv1[1] + b2 * uv2[1];
                    let src = sample_bilinear_rgba(tex_pixels, tex_w, tex_h, u, v);
                    let sa = src[3] * op;
                    if sa > 1e-4 {
                        let dst_idx = (row_off + px as usize) * 4;
                        if sa >= 0.998 {
                            buf[dst_idx] = src[0].clamp(0.0, 255.0) as u8;
                            buf[dst_idx + 1] = src[1].clamp(0.0, 255.0) as u8;
                            buf[dst_idx + 2] = src[2].clamp(0.0, 255.0) as u8;
                            buf[dst_idx + 3] = 255;
                        } else if buf[dst_idx + 3] == 255 {
                            let inv_sa = 1.0 - sa;
                            buf[dst_idx] = (src[0] * sa + buf[dst_idx] as f32 * inv_sa).clamp(0.0, 255.0) as u8;
                            buf[dst_idx + 1] = (src[1] * sa + buf[dst_idx + 1] as f32 * inv_sa).clamp(0.0, 255.0) as u8;
                            buf[dst_idx + 2] = (src[2] * sa + buf[dst_idx + 2] as f32 * inv_sa).clamp(0.0, 255.0) as u8;
                        } else {
                            let da = buf[dst_idx + 3] as f32 * INV_255;
                            let da_rem = da * (1.0 - sa);
                            let out_a = sa + da_rem;
                            if out_a > 1e-5 {
                                let inv_out_a = 1.0 / out_a;
                                let dr = buf[dst_idx] as f32;
                                let dg = buf[dst_idx + 1] as f32;
                                let db = buf[dst_idx + 2] as f32;
                                buf[dst_idx] = ((src[0] * sa + dr * da_rem) * inv_out_a).clamp(0.0, 255.0) as u8;
                                buf[dst_idx + 1] = ((src[1] * sa + dg * da_rem) * inv_out_a).clamp(0.0, 255.0) as u8;
                                buf[dst_idx + 2] = ((src[2] * sa + db * da_rem) * inv_out_a).clamp(0.0, 255.0) as u8;
                                buf[dst_idx + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
                            }
                        }
                    }
                }
                e0 += de0_dx;
                e1 += de1_dx;
                e2 += de2_dx;
            }
            e0_row += de0_dy;
            e1_row += de1_dy;
            e2_row += de2_dy;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyframe::{AnimTrack, Easing, Keyframe};
    use crate::rig::{BoneDef, Rig2D};

    #[test]
    fn auto_grid_mesh_skips_transparent_cells_and_preserves_opaque_center() {
        let mut pixels = vec![0u8; 32 * 32 * 4];
        for y in 8..24 {
            for x in 8..24 {
                let idx = (y * 32 + x) * 4;
                pixels[idx] = 220;
                pixels[idx + 1] = 80;
                pixels[idx + 2] = 60;
                pixels[idx + 3] = 255;
            }
        }
        let mesh = build_auto_grid_mesh(32, 32, &pixels, 10.0, 20.0, 1.0, 1.0, 8, 8);
        assert!(mesh.indices.len() < 8 * 8 * 2, "transparent border cells should be culled");
        assert!(!mesh.indices.is_empty(), "opaque center must produce triangles");
    }

    #[test]
    fn lbs_deforms_textured_mesh_along_bent_bone_without_seams() {
        let mut tex = vec![0u8; 64 * 16 * 4];
        for p in tex.chunks_exact_mut(4) {
            p[0] = 240;
            p[1] = 120;
            p[2] = 40;
            p[3] = 255;
        }
        let rig = Rig2D {
            bones: vec![
                BoneDef {
                    id: "b0".into(),
                    parent: None,
                    local_x: 32.0,
                    local_y: 64.0,
                    length: 32.0,
                    angle_deg: AnimTrack::constant(0.0),
                    ..Default::default()
                },
                BoneDef {
                    id: "b1".into(),
                    parent: Some("b0".into()),
                    local_x: 32.0,
                    local_y: 0.0,
                    length: 32.0,
                    angle_deg: AnimTrack::from_keyframes(
                        0.0,
                        vec![
                            Keyframe { frame: 0.0, value: 0.0, easing: Easing::Linear },
                            Keyframe { frame: 10.0, value: 90.0, easing: Easing::Linear },
                        ],
                    ),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let bind_pose = rig.evaluate_bind_pose();
        let bent_pose = rig.evaluate(10.0);
        let mesh = build_auto_grid_mesh(64, 16, &tex, 32.0, 56.0, 1.0, 1.0, 12, 4);
        let weights = compute_auto_bone_weights(&mesh.vertices, &bind_pose, &[], 3.0, 4);

        // Bind pose vs bent pose rendering
        let mut buf_bind = vec![0u8; 128 * 128 * 4];
        let v_bind = deform_vertices_lbs(&mesh.vertices, &weights, &bind_pose, &bind_pose);
        rasterize_textured_mesh(&mut buf_bind, 128, 128, &v_bind, &mesh.uvs, &mesh.indices, &tex, 64, 16, 1.0);

        let mut buf_bent = vec![0u8; 128 * 128 * 4];
        let v_bent = deform_vertices_lbs(&mesh.vertices, &weights, &bind_pose, &bent_pose);
        rasterize_textured_mesh(&mut buf_bent, 128, 128, &v_bent, &mesh.uvs, &mesh.indices, &tex, 64, 16, 1.0);

        // Tip of b1 bends downward to roughly (64, 96)
        let tip_idx = (90 * 128 + 64) * 4;
        assert_eq!(buf_bind[tip_idx + 3], 0, "bind pose should not cover (64, 90)");
        assert!(buf_bent[tip_idx + 3] > 200, "bent pose should deform mesh onto (64, 90)");
    }

    #[test]
    fn dqs_preserves_joint_volume_better_than_lbs_at_sharp_bend() {
        let rig = Rig2D {
            bones: vec![
                BoneDef {
                    id: "upper".into(),
                    local_x: 0.0,
                    local_y: 0.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(0.0),
                    ..Default::default()
                },
                BoneDef {
                    id: "lower".into(),
                    parent: Some("upper".into()),
                    local_x: 50.0,
                    local_y: 0.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(120.0),
                    rest_angle_deg: Some(0.0),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let bind = rig.evaluate_bind_pose();
        let bent = rig.evaluate(0.0);
        // Two opposite knee-thickness vertices at x=50, y=-10 and y=+10 (initial thickness = 20px)
        let verts = vec![[50.0, -10.0], [50.0, 10.0]];
        let weights = vec![
            vec![("upper".into(), 0.5), ("lower".into(), 0.5)],
            vec![("upper".into(), 0.5), ("lower".into(), 0.5)],
        ];
        let v_lbs = deform_vertices_lbs(&verts, &weights, &bind, &bent);
        let v_dqs = deform_vertices_dqs(&verts, &weights, &bind, &bent);
        let dist = |a: [f32; 2], b: [f32; 2]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        let thick_lbs = dist(v_lbs[0], v_lbs[1]);
        let thick_dqs = dist(v_dqs[0], v_dqs[1]);
        assert!(thick_lbs < 11.0, "LBS pinches at 120deg: {thick_lbs}");
        assert!((thick_dqs - 20.0).abs() < 0.2, "DQS preserves full 20px thickness: {thick_dqs}");
    }

    #[test]
    fn catmull_rom_subdivision_smooths_closed_contour() {
        let sq = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let smooth = subdivide_catmull_rom(&sq, true, 4);
        assert_eq!(smooth.len(), 16);
        assert!((smooth[0][0] - 0.0).abs() < 1e-4);
    }

    #[test]
    fn dqs_has_zero_spike_after_large_world_translation() {
        let rig = Rig2D {
            bones: vec![
                BoneDef {
                    id: "upper".into(),
                    local_x: 100.0,
                    local_y: 200.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(90.0),
                    offset_x: Some(AnimTrack::constant(700.0)), // walked +700px right!
                    ..Default::default()
                },
                BoneDef {
                    id: "lower".into(),
                    parent: Some("upper".into()),
                    local_x: 50.0,
                    local_y: 0.0,
                    length: 50.0,
                    angle_deg: AnimTrack::constant(110.0),
                    rest_angle_deg: Some(0.0),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let bind = rig.evaluate_bind_pose();
        let posed = rig.evaluate(0.0);
        // Knee center at bind pose is (100, 250); after +700px walk it MUST stay at (800, 250)!
        let verts = vec![[100.0, 250.0]];
        let weights = vec![vec![("upper".into(), 0.5), ("lower".into(), 0.5)]];
        let v_dqs = deform_vertices_dqs(&verts, &weights, &bind, &posed);
        assert!(
            (v_dqs[0][0] - 800.0).abs() < 0.5 && (v_dqs[0][1] - 250.0).abs() < 0.5,
            "knee center spiked after +700px walk: {:?}",
            v_dqs[0]
        );
    }
}
