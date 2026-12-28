//! 纯 Rust 零依赖原生 SVG 解析与分层动画导入引擎（`svg_import`）：
//!
//! 直接将标准 SVG 文档解析为偃师原生动画轨道树（拒绝外部光栅图片）：
//! - `<g id="..." transform="..." opacity="...">` → 递归映射为真实 `TrackKind::Group`（完整 `parent_id` 父子层级，支持直接挂载关键帧、摇摆、路径动画与次级物理惯性）
//! - `<linearGradient>` / `<radialGradient>` → 映射为抗锯齿 `VectorShape::GradientPolygon`
//! - `<path d="M/L/H/V/C/S/Q/T/A/Z">`（支持绝对/相对指令与贝塞尔曲线/椭圆弧自适应细分）、`<circle>`、`<ellipse>`、`<rect>`、`<polygon>`、`<polyline>` → 映射为 `TrackKind::StaticShapes`
//! - 同步提供 `svg_path_shapes` / `svg_path_gradient_shapes` / `parse_svg_path_d`，便于直接手绘 SVG 逐帧关键帧（`CelSequence`）与矢量变形（`VectorMorph`）。

use std::collections::HashMap;

use crate::keyframe::{AnimTrack, Transform2D};
use crate::timeline::{Track, TrackKind, VectorShape};

#[derive(Debug, Clone)]
struct SvgGradientDef {
    radial: bool,
    /// ObjectBoundingBox (default) or UserSpaceOnUse
    user_space: bool,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    cx: f32,
    cy: f32,
    r: f32,
    stops: Vec<(f32, [u8; 4])>,
}

/// 解析 SVG `<path d="...">` 字符串为平滑细分后的子路径列表 `(points, closed)`。
/// 完整支持 `M/m`, `L/l`, `H/h`, `V/v`, `C/c`, `S/s`, `Q/q`, `T/t`, `A/a`, `Z/z`。
pub fn parse_svg_path_d(d: &str) -> Vec<(Vec<[f32; 2]>, bool)> {
    let tokens = tokenize_svg_path(d);
    let mut subpaths: Vec<(Vec<[f32; 2]>, bool)> = Vec::new();
    let mut cur_pts: Vec<[f32; 2]> = Vec::new();
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;
    let mut last_ctrl_c: Option<[f32; 2]> = None;
    let mut last_ctrl_q: Option<[f32; 2]> = None;
    let mut cmd = '\0';
    let mut i = 0usize;

    let read_f32 = |toks: &[PathTok], idx: &mut usize| -> Option<f32> {
        if let Some(PathTok::Num(v)) = toks.get(*idx) {
            *idx += 1;
            Some(*v)
        } else {
            None
        }
    };

    while i < tokens.len() {
        if let PathTok::Cmd(c) = tokens[i] {
            cmd = c;
            i += 1;
            if cmd == 'Z' || cmd == 'z' {
                if cur_pts.len() >= 2 {
                    subpaths.push((std::mem::take(&mut cur_pts), true));
                } else {
                    cur_pts.clear();
                }
                cx = sx;
                cy = sy;
                last_ctrl_c = None;
                last_ctrl_q = None;
                continue;
            }
        }
        if cmd == '\0' {
            i += 1;
            continue;
        }

        match cmd {
            'M' | 'm' => {
                let Some(x) = read_f32(&tokens, &mut i) else {
                    break;
                };
                let Some(y) = read_f32(&tokens, &mut i) else {
                    break;
                };
                if cur_pts.len() >= 2 {
                    subpaths.push((std::mem::take(&mut cur_pts), false));
                } else {
                    cur_pts.clear();
                }
                if cmd == 'm' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                sx = cx;
                sy = cy;
                cur_pts.push([cx, cy]);
                last_ctrl_c = None;
                last_ctrl_q = None;
                // 后续隐式坐标按 L/l 处理
                cmd = if cmd == 'm' { 'l' } else { 'L' };
            }
            'L' | 'l' => {
                let Some(x) = read_f32(&tokens, &mut i) else {
                    break;
                };
                let Some(y) = read_f32(&tokens, &mut i) else {
                    break;
                };
                if cmd == 'l' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                cur_pts.push([cx, cy]);
                last_ctrl_c = None;
                last_ctrl_q = None;
            }
            'H' | 'h' => {
                let Some(x) = read_f32(&tokens, &mut i) else {
                    break;
                };
                cx = if cmd == 'h' { cx + x } else { x };
                cur_pts.push([cx, cy]);
                last_ctrl_c = None;
                last_ctrl_q = None;
            }
            'V' | 'v' => {
                let Some(y) = read_f32(&tokens, &mut i) else {
                    break;
                };
                cy = if cmd == 'v' { cy + y } else { y };
                cur_pts.push([cx, cy]);
                last_ctrl_c = None;
                last_ctrl_q = None;
            }
            'C' | 'c' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                ) else {
                    break;
                };
                let (p1, p2, p3) = if cmd == 'c' {
                    ([cx + x1, cy + y1], [cx + x2, cy + y2], [cx + x, cy + y])
                } else {
                    ([x1, y1], [x2, y2], [x, y])
                };
                tessellate_cubic(&mut cur_pts, [cx, cy], p1, p2, p3);
                last_ctrl_c = Some(p2);
                last_ctrl_q = None;
                cx = p3[0];
                cy = p3[1];
            }
            'S' | 's' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) = (
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                ) else {
                    break;
                };
                let p1 = if let Some(prev) = last_ctrl_c {
                    [2.0 * cx - prev[0], 2.0 * cy - prev[1]]
                } else {
                    [cx, cy]
                };
                let (p2, p3) = if cmd == 's' {
                    ([cx + x2, cy + y2], [cx + x, cy + y])
                } else {
                    ([x2, y2], [x, y])
                };
                tessellate_cubic(&mut cur_pts, [cx, cy], p1, p2, p3);
                last_ctrl_c = Some(p2);
                last_ctrl_q = None;
                cx = p3[0];
                cy = p3[1];
            }
            'Q' | 'q' => {
                let (Some(x1), Some(y1), Some(x), Some(y)) = (
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                ) else {
                    break;
                };
                let (p1, p2) = if cmd == 'q' {
                    ([cx + x1, cy + y1], [cx + x, cy + y])
                } else {
                    ([x1, y1], [x, y])
                };
                tessellate_quad(&mut cur_pts, [cx, cy], p1, p2);
                last_ctrl_q = Some(p1);
                last_ctrl_c = None;
                cx = p2[0];
                cy = p2[1];
            }
            'T' | 't' => {
                let (Some(x), Some(y)) = (read_f32(&tokens, &mut i), read_f32(&tokens, &mut i))
                else {
                    break;
                };
                let p1 = if let Some(prev) = last_ctrl_q {
                    [2.0 * cx - prev[0], 2.0 * cy - prev[1]]
                } else {
                    [cx, cy]
                };
                let p2 = if cmd == 't' { [cx + x, cy + y] } else { [x, y] };
                tessellate_quad(&mut cur_pts, [cx, cy], p1, p2);
                last_ctrl_q = Some(p1);
                last_ctrl_c = None;
                cx = p2[0];
                cy = p2[1];
            }
            'A' | 'a' => {
                let (
                    Some(rx),
                    Some(ry),
                    Some(x_rot),
                    Some(large_arc),
                    Some(sweep),
                    Some(x),
                    Some(y),
                ) = (
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                    read_f32(&tokens, &mut i),
                )
                else {
                    break;
                };
                let end = if cmd == 'a' { [cx + x, cy + y] } else { [x, y] };
                tessellate_arc(
                    &mut cur_pts,
                    [cx, cy],
                    rx.abs(),
                    ry.abs(),
                    x_rot,
                    large_arc > 0.5,
                    sweep > 0.5,
                    end,
                );
                last_ctrl_c = None;
                last_ctrl_q = None;
                cx = end[0];
                cy = end[1];
            }
            _ => {
                i += 1;
            }
        }
    }
    if cur_pts.len() >= 2 {
        subpaths.push((cur_pts, false));
    }
    subpaths
}

/// 将单条 SVG `d="..."` 路径快捷转为实心/描边 `VectorShape` 列表（可直接塞入 `CelSequence` / `StaticShapes`）。
pub fn svg_path_shapes(
    d: &str,
    fill: Option<[u8; 4]>,
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
) -> Vec<VectorShape> {
    let mut out = Vec::new();
    for (pts, closed) in parse_svg_path_d(d) {
        if pts.len() < 2 {
            continue;
        }
        if let Some(f) = fill {
            if f[3] > 0 && (closed || pts.len() >= 3) {
                out.push(VectorShape::Polygon {
                    points: pts,
                    fill: f,
                    stroke,
                    stroke_width,
                });
                continue;
            }
        }
        if let Some(sc) = stroke {
            if sc[3] > 0 && stroke_width > 0.0 {
                let mut line_pts = pts;
                if closed && line_pts.len() >= 2 {
                    line_pts.push(line_pts[0]);
                }
                out.push(VectorShape::Polyline {
                    points: line_pts,
                    width_start: stroke_width,
                    width_end: stroke_width,
                    color: sc,
                });
            }
        }
    }
    out
}

/// 将单条 SVG `d="..."` 路径快捷转为渐变填充 `VectorShape::GradientPolygon` 列表。
pub fn svg_path_gradient_shapes(
    d: &str,
    p0: [f32; 2],
    p1: [f32; 2],
    radial: bool,
    stops: Vec<(f32, [u8; 4])>,
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
) -> Vec<VectorShape> {
    let mut out = Vec::new();
    for (pts, _) in parse_svg_path_d(d) {
        if pts.len() >= 3 {
            out.push(VectorShape::GradientPolygon {
                points: pts,
                p0,
                p1,
                radial,
                stops: stops.clone(),
                stroke,
                stroke_width,
            });
        }
    }
    out
}

/// 将完整 SVG XML 文档导入为偃师原生动画轨道树（`<g>` 节点 → `TrackKind::Group`，形状与渐变 → `TrackKind::StaticShapes`）。
///
/// 返回的轨道列表中，所有 `<g id="foo">` 均保留其原始 `id` 作为 `track.id`，便于调用方在导入后直接按 ID
/// 挂载关键帧变换、`MotionPath`、`WindWarp`、`DropShadow`、`ExposureMode::OnTwos` 或手绘抖动 `boil_px`。
pub fn import_svg_as_tracks(
    svg_xml: &str,
    canvas_w: u32,
    canvas_h: u32,
    base_z: i32,
) -> Result<Vec<Track>, String> {
    let grads = parse_svg_gradients(svg_xml);
    let mut tracks: Vec<Track> = Vec::new();
    let mut z_cursor = base_z;
    let mut auto_id = 0usize;

    // Group stack: (group_track_id, inherited_opacity)
    let mut group_stack: Vec<(String, f32)> = Vec::new();
    // Pending shapes accumulator per active group so siblings share one clean StaticShapes track unless named
    let mut pending_shapes: Vec<(Option<String>, Vec<VectorShape>)> = Vec::new();

    let flush_pending = |tracks: &mut Vec<Track>,
                         pending: &mut Vec<(Option<String>, Vec<VectorShape>)>,
                         z_cursor: &mut i32,
                         auto_id: &mut usize| {
        if let Some((parent_id, shapes)) = pending.pop() {
            if !shapes.is_empty() {
                *auto_id += 1;
                let tid = match &parent_id {
                    Some(pid) => format!("{pid}_shapes_{}", *auto_id),
                    None => format!("svg_shapes_{}", *auto_id),
                };
                tracks.push(Track {
                    id: tid.clone(),
                    name: tid,
                    parent_id,
                    z_index: *z_cursor,
                    content: TrackKind::StaticShapes {
                        canvas_w,
                        canvas_h,
                        shapes,
                    },
                    ..Default::default()
                });
                *z_cursor += 1;
            }
        }
    };

    // Simple robust tag scanner (skips <defs>...</defs>, comments, xml decl)
    let bytes = svg_xml.as_bytes();
    let mut pos = 0usize;
    let mut in_defs = false;

    while pos < bytes.len() {
        let Some(lt) = svg_xml[pos..].find('<') else {
            break;
        };
        pos += lt;
        if svg_xml[pos..].starts_with("<!--") {
            if let Some(end) = svg_xml[pos + 4..].find("-->") {
                pos += 4 + end + 3;
                continue;
            } else {
                break;
            }
        }
        let Some(gt) = svg_xml[pos..].find('>') else {
            break;
        };
        let raw_tag = &svg_xml[pos + 1..pos + gt];
        pos += gt + 1;

        let trimmed = raw_tag.trim();
        if trimmed.is_empty() || trimmed.starts_with('?') || trimmed.starts_with('!') {
            continue;
        }

        let is_close = trimmed.starts_with('/');
        let is_self_close = trimmed.ends_with('/');
        let inner = trimmed
            .trim_start_matches('/')
            .trim_end_matches('/')
            .trim();
        let mut parts = inner.splitn(2, |c: char| c.is_whitespace());
        let tag = parts.next().unwrap_or("").to_ascii_lowercase();
        let attr_str = parts.next().unwrap_or("");

        if tag == "defs" {
            in_defs = !is_close && !is_self_close;
            continue;
        }
        if in_defs {
            continue;
        }

        if is_close {
            if tag == "g" {
                flush_pending(&mut tracks, &mut pending_shapes, &mut z_cursor, &mut auto_id);
                group_stack.pop();
            }
            continue;
        }

        let attrs = parse_xml_attrs(attr_str);

        if tag == "svg" {
            // Optional root viewBox scaling group if viewBox != canvas
            if let Some(vb) = attrs.get("viewbox") {
                let nums = parse_float_list(vb);
                if nums.len() == 4 && nums[2] > 1.0 && nums[3] > 1.0 {
                    let sx = canvas_w as f32 / nums[2];
                    let sy = canvas_h as f32 / nums[3];
                    if (sx - 1.0).abs() > 1e-3 || (sy - 1.0).abs() > 1e-3 || nums[0].abs() > 1e-3 || nums[1].abs() > 1e-3 {
                        let gid = attrs
                            .get("id")
                            .cloned()
                            .unwrap_or_else(|| "svg_root".to_string());
                        let tf = Transform2D {
                            tx: -nums[0] * sx,
                            ty: -nums[1] * sy,
                            sx,
                            sy,
                            ..Transform2D::default()
                        };
                        tracks.push(Track {
                            id: gid.clone(),
                            name: gid.clone(),
                            z_index: z_cursor,
                            transform: AnimTrack::constant(tf),
                            content: TrackKind::Group,
                            ..Default::default()
                        });
                        z_cursor += 1;
                        group_stack.push((gid, 1.0));
                    }
                }
            }
            continue;
        }

        if tag == "g" {
            flush_pending(&mut tracks, &mut pending_shapes, &mut z_cursor, &mut auto_id);
            auto_id += 1;
            let gid = attrs
                .get("id")
                .cloned()
                .unwrap_or_else(|| format!("svg_group_{auto_id}"));
            let parent_id = group_stack.last().map(|(id, _)| id.clone());
            let mut tf = attrs
                .get("transform")
                .map(|t| parse_svg_transform(t))
                .unwrap_or_default();
            let op = attrs
                .get("opacity")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);
            tf.opacity = op;
            tracks.push(Track {
                id: gid.clone(),
                name: gid.clone(),
                parent_id,
                z_index: z_cursor,
                transform: AnimTrack::constant(tf),
                content: TrackKind::Group,
                ..Default::default()
            });
            z_cursor += 1;
            if !is_self_close {
                group_stack.push((gid, 1.0));
            }
            continue;
        }

        // Graphic primitives
        let shapes = parse_svg_primitive(&tag, &attrs, &grads);
        if shapes.is_empty() {
            continue;
        }

        let parent_id = group_stack.last().map(|(id, _)| id.clone());
        let has_id = attrs.get("id").filter(|s| !s.is_empty()).cloned();
        let has_tf = attrs.get("transform").map(|s| !s.trim().is_empty()).unwrap_or(false);

        if has_id.is_some() || has_tf {
            flush_pending(&mut tracks, &mut pending_shapes, &mut z_cursor, &mut auto_id);
            auto_id += 1;
            let tid = has_id.unwrap_or_else(|| format!("svg_{tag}_{auto_id}"));
            let mut tf = attrs
                .get("transform")
                .map(|t| parse_svg_transform(t))
                .unwrap_or_default();
            if let Some(op) = attrs.get("opacity").and_then(|v| v.parse::<f32>().ok()) {
                tf.opacity = op.clamp(0.0, 1.0);
            }
            tracks.push(Track {
                id: tid.clone(),
                name: tid,
                parent_id,
                z_index: z_cursor,
                transform: AnimTrack::constant(tf),
                content: TrackKind::StaticShapes {
                    canvas_w,
                    canvas_h,
                    shapes,
                },
                ..Default::default()
            });
            z_cursor += 1;
        } else {
            // Merge into pending batch for the current parent group
            let needs_new = match pending_shapes.last() {
                Some((p, _)) => *p != parent_id,
                None => true,
            };
            if needs_new {
                flush_pending(&mut tracks, &mut pending_shapes, &mut z_cursor, &mut auto_id);
                pending_shapes.push((parent_id, shapes));
            } else if let Some((_, acc)) = pending_shapes.last_mut() {
                acc.extend(shapes);
            }
        }
    }

    flush_pending(&mut tracks, &mut pending_shapes, &mut z_cursor, &mut auto_id);
    Ok(tracks)
}

fn parse_svg_primitive(
    tag: &str,
    attrs: &HashMap<String, String>,
    grads: &HashMap<String, SvgGradientDef>,
) -> Vec<VectorShape> {
    let elem_op = attrs
        .get("opacity")
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let fill_op = attrs
        .get("fill-opacity")
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0)
        * elem_op;
    let stroke_op = attrs
        .get("stroke-opacity")
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0)
        * elem_op;

    let fill_raw = attrs.get("fill").map(|s| s.as_str()).unwrap_or("#000000");
    let grad_ref = extract_url_id(fill_raw).and_then(|id| grads.get(id));
    let fill_color = if grad_ref.is_some() {
        None
    } else {
        parse_svg_color(fill_raw, fill_op)
    };

    let stroke_color = attrs
        .get("stroke")
        .and_then(|s| parse_svg_color(s, stroke_op));
    let stroke_width = attrs
        .get("stroke-width")
        .and_then(|v| v.trim_end_matches("px").parse::<f32>().ok())
        .unwrap_or(if stroke_color.is_some() { 1.5 } else { 0.0 });

    let make_poly = |pts: Vec<[f32; 2]>| -> Option<VectorShape> {
        if pts.len() < 3 {
            return None;
        }
        if let Some(g) = grad_ref {
            let (p0, p1) = resolve_gradient_coords(g, &pts);
            let stops: Vec<(f32, [u8; 4])> = g
                .stops
                .iter()
                .map(|(off, c)| {
                    let a = ((c[3] as f32) * fill_op).round().clamp(0.0, 255.0) as u8;
                    (*off, [c[0], c[1], c[2], a])
                })
                .collect();
            return Some(VectorShape::GradientPolygon {
                points: pts,
                p0,
                p1,
                radial: g.radial,
                stops,
                stroke: stroke_color,
                stroke_width,
            });
        }
        if let Some(f) = fill_color {
            return Some(VectorShape::Polygon {
                points: pts,
                fill: f,
                stroke: stroke_color,
                stroke_width,
            });
        }
        if let Some(sc) = stroke_color {
            return Some(VectorShape::Polygon {
                points: pts,
                fill: [0, 0, 0, 0],
                stroke: Some(sc),
                stroke_width,
            });
        }
        None
    };

    match tag {
        "path" => {
            let Some(d) = attrs.get("d") else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for (pts, closed) in parse_svg_path_d(d) {
                if pts.len() < 2 {
                    continue;
                }
                if (grad_ref.is_some() || fill_color.is_some()) && (closed || pts.len() >= 3) {
                    if let Some(s) = make_poly(pts) {
                        out.push(s);
                    }
                } else if let Some(sc) = stroke_color {
                    let mut lp = pts;
                    if closed && lp.len() >= 2 {
                        lp.push(lp[0]);
                    }
                    out.push(VectorShape::Polyline {
                        points: lp,
                        width_start: stroke_width,
                        width_end: stroke_width,
                        color: sc,
                    });
                }
            }
            out
        }
        "circle" => {
            let cx = attr_f32(attrs, "cx", 0.0);
            let cy = attr_f32(attrs, "cy", 0.0);
            let r = attr_f32(attrs, "r", 0.0);
            if r <= 0.0 {
                return Vec::new();
            }
            if grad_ref.is_some() {
                let pts = sample_ellipse_pts(cx, cy, r, r, 48);
                return make_poly(pts).into_iter().collect();
            }
            vec![VectorShape::Circle {
                cx,
                cy,
                radius: r,
                fill: fill_color.unwrap_or([0, 0, 0, 0]),
                stroke: stroke_color,
                stroke_width,
            }]
        }
        "ellipse" => {
            let cx = attr_f32(attrs, "cx", 0.0);
            let cy = attr_f32(attrs, "cy", 0.0);
            let rx = attr_f32(attrs, "rx", 0.0);
            let ry = attr_f32(attrs, "ry", 0.0);
            if rx <= 0.0 || ry <= 0.0 {
                return Vec::new();
            }
            if grad_ref.is_some() {
                let pts = sample_ellipse_pts(cx, cy, rx, ry, 48);
                return make_poly(pts).into_iter().collect();
            }
            vec![VectorShape::Ellipse {
                cx,
                cy,
                rx,
                ry,
                rot_deg: 0.0,
                fill: fill_color.unwrap_or([0, 0, 0, 0]),
                stroke: stroke_color,
                stroke_width,
            }]
        }
        "rect" => {
            let x = attr_f32(attrs, "x", 0.0);
            let y = attr_f32(attrs, "y", 0.0);
            let w = attr_f32(attrs, "width", 0.0);
            let h = attr_f32(attrs, "height", 0.0);
            let rx = attr_f32(attrs, "rx", 0.0);
            if w <= 0.0 || h <= 0.0 {
                return Vec::new();
            }
            if grad_ref.is_some() {
                let pts = vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
                return make_poly(pts).into_iter().collect();
            }
            vec![VectorShape::RoundedRect {
                x,
                y,
                w,
                h,
                rx,
                fill: fill_color.unwrap_or([0, 0, 0, 0]),
                stroke: stroke_color,
                stroke_width,
            }]
        }
        "polygon" => {
            let pts = parse_points_attr(attrs.get("points").map(|s| s.as_str()).unwrap_or(""));
            make_poly(pts).into_iter().collect()
        }
        "polyline" => {
            let pts = parse_points_attr(attrs.get("points").map(|s| s.as_str()).unwrap_or(""));
            if pts.len() < 2 {
                return Vec::new();
            }
            if let Some(sc) = stroke_color {
                vec![VectorShape::Polyline {
                    points: pts,
                    width_start: stroke_width,
                    width_end: stroke_width,
                    color: sc,
                }]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn resolve_gradient_coords(g: &SvgGradientDef, pts: &[[f32; 2]]) -> ([f32; 2], [f32; 2]) {
    if g.user_space {
        if g.radial {
            ([g.cx, g.cy], [g.cx + g.r, g.cy])
        } else {
            ([g.x1, g.y1], [g.x2, g.y2])
        }
    } else {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in pts {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
        }
        let bw = (max_x - min_x).max(1.0);
        let bh = (max_y - min_y).max(1.0);
        if g.radial {
            let cx = min_x + g.cx * bw;
            let cy = min_y + g.cy * bh;
            let rad = g.r * bw.max(bh);
            ([cx, cy], [cx + rad, cy])
        } else {
            (
                [min_x + g.x1 * bw, min_y + g.y1 * bh],
                [min_x + g.x2 * bw, min_y + g.y2 * bh],
            )
        }
    }
}

fn sample_ellipse_pts(cx: f32, cy: f32, rx: f32, ry: f32, n: usize) -> Vec<[f32; 2]> {
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let a = (i as f32 / n as f32) * std::f32::consts::TAU;
        pts.push([cx + rx * a.cos(), cy + ry * a.sin()]);
    }
    pts
}

fn parse_svg_gradients(svg_xml: &str) -> HashMap<String, SvgGradientDef> {
    let mut out = HashMap::new();
    let mut pos = 0usize;
    let mut cur_id: Option<String> = None;
    let mut cur_grad: Option<SvgGradientDef> = None;

    while pos < svg_xml.len() {
        let Some(lt) = svg_xml[pos..].find('<') else {
            break;
        };
        pos += lt;
        let Some(gt) = svg_xml[pos..].find('>') else {
            break;
        };
        let raw = svg_xml[pos + 1..pos + gt].trim();
        pos += gt + 1;

        let is_close = raw.starts_with('/');
        let inner = raw.trim_start_matches('/').trim_end_matches('/').trim();
        let mut parts = inner.splitn(2, |c: char| c.is_whitespace());
        let tag = parts.next().unwrap_or("").to_ascii_lowercase();
        let attrs = parse_xml_attrs(parts.next().unwrap_or(""));

        if is_close {
            if tag == "lineargradient" || tag == "radialgradient" {
                if let (Some(id), Some(g)) = (cur_id.take(), cur_grad.take()) {
                    out.insert(id, g);
                }
            }
            continue;
        }

        if tag == "lineargradient" || tag == "radialgradient" {
            let id = attrs.get("id").cloned().unwrap_or_default();
            let user_space = attrs
                .get("gradientunits")
                .map(|s| s.eq_ignore_ascii_case("userSpaceOnUse"))
                .unwrap_or(false);
            let radial = tag == "radialgradient";
            let g = SvgGradientDef {
                radial,
                user_space,
                x1: parse_pct_or_num(attrs.get("x1"), 0.0),
                y1: parse_pct_or_num(attrs.get("y1"), 0.0),
                x2: parse_pct_or_num(attrs.get("x2"), 1.0),
                y2: parse_pct_or_num(attrs.get("y2"), 0.0),
                cx: parse_pct_or_num(attrs.get("cx"), 0.5),
                cy: parse_pct_or_num(attrs.get("cy"), 0.5),
                r: parse_pct_or_num(attrs.get("r"), 0.5),
                stops: Vec::new(),
            };
            cur_id = Some(id);
            cur_grad = Some(g);
        } else if tag == "stop" {
            if let Some(ref mut g) = cur_grad {
                let off = parse_pct_or_num(attrs.get("offset"), 0.0).clamp(0.0, 1.0);
                let op = attrs
                    .get("stop-opacity")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                let col_str = attrs
                    .get("stop-color")
                    .map(|s| s.as_str())
                    .unwrap_or("#000000");
                if let Some(c) = parse_svg_color(col_str, op) {
                    g.stops.push((off, c));
                }
            }
        }
    }
    out
}

fn parse_pct_or_num(v: Option<&String>, default: f32) -> f32 {
    let Some(s) = v else {
        return default;
    };
    let t = s.trim();
    if let Some(pct) = t.strip_suffix('%') {
        pct.trim().parse::<f32>().map(|n| n * 0.01).unwrap_or(default)
    } else {
        t.trim_end_matches("px").parse::<f32>().unwrap_or(default)
    }
}

fn extract_url_id(s: &str) -> Option<&str> {
    let t = s.trim();
    if let Some(rest) = t.strip_prefix("url(") {
        let inner = rest.trim_end_matches(')').trim().trim_matches('\'').trim_matches('"');
        return inner.strip_prefix('#');
    }
    None
}

fn parse_svg_color(s: &str, opacity: f32) -> Option<[u8; 4]> {
    let t = s.trim().to_ascii_lowercase();
    if t.is_empty() || t == "none" || t == "transparent" {
        return None;
    }
    let scale_a = |a: u8| -> u8 { ((a as f32) * opacity).round().clamp(0.0, 255.0) as u8 };
    if let Some(hex) = t.strip_prefix('#') {
        if hex.len() == 3 {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            return Some([r, g, b, scale_a(255)]);
        } else if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some([r, g, b, scale_a(255)]);
        } else if hex.len() == 8 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            return Some([r, g, b, scale_a(a)]);
        }
    }
    if t.starts_with("rgb(") || t.starts_with("rgba(") {
        let nums = parse_float_list(&t);
        if nums.len() >= 3 {
            let r = nums[0].round().clamp(0.0, 255.0) as u8;
            let g = nums[1].round().clamp(0.0, 255.0) as u8;
            let b = nums[2].round().clamp(0.0, 255.0) as u8;
            let a = if nums.len() >= 4 {
                (nums[3].clamp(0.0, 1.0) * 255.0).round() as u8
            } else {
                255
            };
            return Some([r, g, b, scale_a(a)]);
        }
    }
    let named = match t.as_str() {
        "black" => Some([0, 0, 0]),
        "white" => Some([255, 255, 255]),
        "red" => Some([220, 48, 36]),
        "gold" => Some([245, 200, 72]),
        "ivory" => Some([248, 244, 232]),
        "navy" => Some([20, 32, 64]),
        "teal" => Some([28, 118, 122]),
        _ => None,
    };
    named.map(|[r, g, b]| [r, g, b, scale_a(255)])
}

fn parse_svg_transform(s: &str) -> Transform2D {
    let mut tf = Transform2D::default();
    let lower = s.to_ascii_lowercase();
    let mut i = 0usize;
    while i < lower.len() {
        let rest = &lower[i..];
        if let Some(lp) = rest.find('(') {
            let name = rest[..lp].trim();
            if let Some(rp) = rest[lp + 1..].find(')') {
                let args = parse_float_list(&rest[lp + 1..lp + 1 + rp]);
                if name.ends_with("translate") {
                    if let Some(&x) = args.first() {
                        tf.tx += x;
                    }
                    if let Some(&y) = args.get(1) {
                        tf.ty += y;
                    }
                } else if name.ends_with("scale") {
                    if let Some(&sx) = args.first() {
                        tf.sx *= sx;
                        tf.sy *= *args.get(1).unwrap_or(&sx);
                    }
                } else if name.ends_with("rotate") {
                    if let Some(&deg) = args.first() {
                        tf.rot_deg += deg;
                    }
                    if args.len() >= 3 {
                        tf.pivot_x = args[1];
                        tf.pivot_y = args[2];
                    }
                }
                i += lp + 1 + rp + 1;
                continue;
            }
        }
        break;
    }
    tf
}

fn parse_xml_attrs(s: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let k0 = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = s[k0..i].trim().to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            break;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote == b'"' || quote == b'\'' {
            i += 1;
            let v0 = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let val = s[v0..i].to_string();
            if i < bytes.len() {
                i += 1;
            }
            if !key.is_empty() {
                map.insert(key, val);
            }
        } else {
            let v0 = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if !key.is_empty() {
                map.insert(key, s[v0..i].to_string());
            }
        }
    }
    map
}

fn attr_f32(attrs: &HashMap<String, String>, key: &str, default: f32) -> f32 {
    attrs
        .get(key)
        .and_then(|v| v.trim_end_matches("px").parse::<f32>().ok())
        .unwrap_or(default)
}

fn parse_points_attr(s: &str) -> Vec<[f32; 2]> {
    let nums = parse_float_list(s);
    nums.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
}

fn parse_float_list(s: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() || b == b'-' || b == b'+' || b == b'.' {
            let start = i;
            if b == b'-' || b == b'+' {
                i += 1;
            }
            let mut dot = b == b'.';
            while i < bytes.len() {
                let c = bytes[i];
                if c.is_ascii_digit() {
                    i += 1;
                } else if c == b'.' && !dot {
                    dot = true;
                    i += 1;
                } else if (c == b'e' || c == b'E') && i > start {
                    i += 1;
                    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            if let Ok(v) = s[start..i].parse::<f32>() {
                out.push(v);
            }
        } else {
            i += 1;
        }
    }
    out
}

#[derive(Debug, Clone, Copy)]
enum PathTok {
    Cmd(char),
    Num(f32),
}

fn tokenize_svg_path(d: &str) -> Vec<PathTok> {
    let mut out = Vec::new();
    let bytes = d.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() {
            out.push(PathTok::Cmd(b as char));
            i += 1;
        } else if b.is_ascii_digit() || b == b'-' || b == b'+' || b == b'.' {
            let start = i;
            if b == b'-' || b == b'+' {
                i += 1;
            }
            let mut dot = b == b'.';
            while i < bytes.len() {
                let c = bytes[i];
                if c.is_ascii_digit() {
                    i += 1;
                } else if c == b'.' && !dot {
                    dot = true;
                    i += 1;
                } else if (c == b'e' || c == b'E') && i > start {
                    i += 1;
                    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            if let Ok(v) = d[start..i].parse::<f32>() {
                out.push(PathTok::Num(v));
            }
        } else {
            i += 1;
        }
    }
    out
}

fn tessellate_cubic(out: &mut Vec<[f32; 2]>, p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]) {
    let chord = (p3[0] - p0[0]).hypot(p3[1] - p0[1]);
    let poly = (p1[0] - p0[0]).hypot(p1[1] - p0[1])
        + (p2[0] - p1[0]).hypot(p2[1] - p1[1])
        + (p3[0] - p2[0]).hypot(p3[1] - p2[1]);
    let steps = ((poly.max(chord) / 6.0).ceil() as usize).clamp(6, 40);
    for s in 1..=steps {
        let t = s as f32 / steps as f32;
        let u = 1.0 - t;
        let x = u * u * u * p0[0]
            + 3.0 * u * u * t * p1[0]
            + 3.0 * u * t * t * p2[0]
            + t * t * t * p3[0];
        let y = u * u * u * p0[1]
            + 3.0 * u * u * t * p1[1]
            + 3.0 * u * t * t * p2[1]
            + t * t * t * p3[1];
        out.push([x, y]);
    }
}

fn tessellate_quad(out: &mut Vec<[f32; 2]>, p0: [f32; 2], p1: [f32; 2], p2: [f32; 2]) {
    let poly = (p1[0] - p0[0]).hypot(p1[1] - p0[1]) + (p2[0] - p1[0]).hypot(p2[1] - p1[1]);
    let steps = ((poly / 6.0).ceil() as usize).clamp(6, 32);
    for s in 1..=steps {
        let t = s as f32 / steps as f32;
        let u = 1.0 - t;
        let x = u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0];
        let y = u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1];
        out.push([x, y]);
    }
}

#[allow(clippy::too_many_arguments)]
fn tessellate_arc(
    out: &mut Vec<[f32; 2]>,
    p0: [f32; 2],
    mut rx: f32,
    mut ry: f32,
    x_rot_deg: f32,
    large_arc: bool,
    sweep: bool,
    p1: [f32; 2],
) {
    if (p1[0] - p0[0]).hypot(p1[1] - p0[1]) < 1e-4 || rx < 1e-4 || ry < 1e-4 {
        out.push(p1);
        return;
    }
    let phi = x_rot_deg.to_radians();
    let cos_p = phi.cos();
    let sin_p = phi.sin();
    let dx2 = (p0[0] - p1[0]) * 0.5;
    let dy2 = (p0[1] - p1[1]) * 0.5;
    let x1p = cos_p * dx2 + sin_p * dy2;
    let y1p = -sin_p * dx2 + cos_p * dy2;

    let lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lam > 1.0 {
        let s = lam.sqrt();
        rx *= s;
        ry *= s;
    }

    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let num = (rx2 * ry2 - rx2 * y1p * y1p - ry2 * x1p * x1p).max(0.0);
    let den = (rx2 * y1p * y1p + ry2 * x1p * x1p).max(1e-6);
    let coef = (num / den).sqrt() * if large_arc == sweep { -1.0 } else { 1.0 };
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * (-ry * x1p / rx);

    let cx = cos_p * cxp - sin_p * cyp + (p0[0] + p1[0]) * 0.5;
    let cy = sin_p * cxp + cos_p * cyp + (p0[1] + p1[1]) * 0.5;

    let vec_angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let dot = ux * vx + uy * vy;
        let det = ux * vy - uy * vx;
        det.atan2(dot)
    };
    let theta1 = vec_angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut dtheta = vec_angle(
        (x1p - cxp) / rx,
        (y1p - cyp) / ry,
        (-x1p - cxp) / rx,
        (-y1p - cyp) / ry,
    );
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f32::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f32::consts::TAU;
    }

    let steps = ((dtheta.abs() * rx.max(ry) / 6.0).ceil() as usize).clamp(6, 48);
    for s in 1..=steps {
        let ang = theta1 + dtheta * (s as f32 / steps as f32);
        let ex = rx * ang.cos();
        let ey = ry * ang.sin();
        let x = cos_p * ex - sin_p * ey + cx;
        let y = sin_p * ex + cos_p * ey + cy;
        out.push([x, y]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_import_parses_groups_gradients_and_bezier_paths() {
        let svg = r##"
        <svg viewBox="0 0 640 360">
          <defs>
            <linearGradient id="sky" x1="0%" y1="0%" x2="0%" y2="100%">
              <stop offset="0%" stop-color="#142040"/>
              <stop offset="100%" stop-color="#d88a56"/>
            </linearGradient>
          </defs>
          <g id="bg_group" transform="translate(10, 5)">
            <rect x="0" y="0" width="640" height="360" fill="url(#sky)"/>
            <g id="bird_group" transform="translate(120, 80) rotate(-12)">
              <path id="wing" d="M 0 0 C 20 -30, 50 -20, 70 0 Q 35 15, 0 0 Z" fill="#f8f4e8" stroke="#222" stroke-width="2"/>
            </g>
          </g>
        </svg>
        "##;
        let tracks = import_svg_as_tracks(svg, 640, 360, 0).expect("import svg");
        assert!(tracks.iter().any(|t| t.id == "bg_group" && matches!(t.content, TrackKind::Group)));
        let bird = tracks.iter().find(|t| t.id == "bird_group").expect("bird_group");
        assert_eq!(bird.parent_id.as_deref(), Some("bg_group"));
        assert!((bird.transform.default_value.rot_deg + 12.0).abs() < 1e-3);
        let wing = tracks.iter().find(|t| t.id == "wing").expect("wing");
        assert_eq!(wing.parent_id.as_deref(), Some("bird_group"));
        if let TrackKind::StaticShapes { shapes, .. } = &wing.content {
            assert_eq!(shapes.len(), 1);
            if let VectorShape::Polygon { points, .. } = &shapes[0] {
                assert!(points.len() >= 12, "Bezier path should tessellate smoothly");
            } else {
                panic!("expected Polygon");
            }
        } else {
            panic!("expected StaticShapes");
        }
    }
}
