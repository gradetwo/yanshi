//! **智能笔触工具**（9 个 `smart_*`）——**本仓最大的一族**（约 5000 行）。

use super::*;

fn require_smart_layer_alive(ctx: &mut ToolContext<'_>, layer_id: &str) -> Result<()> {
    let (alive, existing) = {
        let document = crate::tools::open_doc(ctx)?;
        let state = document.state();
        (
            state.layer_alive(layer_id),
            state
                .alive_layers()
                .iter()
                .map(|layer| layer.id.clone())
                .collect::<Vec<_>>(),
        )
    };
    if alive {
        return Ok(());
    }
    Err(crate::tools::err_detail!(
        ReferenceNotFound,
        format!(
            "图层 {layer_id} 不存在（smart_* 落笔前校验）⇒ 现有图层：{}",
            if existing.is_empty() {
                "（一个都没有）".to_string()
            } else {
                existing.join(", ")
            }
        )
    ))
}

fn set_inner_wait_for_render(ctx: &mut ToolContext<'_>, args: &Value) {
    ctx.set_wait_for_render(
        args.get("wait_for_render")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    );
}

fn prepare_smart_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<(String, String)> {
    let layer_id = require_str(args, "layer_id")?;
    require_smart_layer_alive(ctx, &layer_id)?;
    set_inner_wait_for_render(ctx, args);
    let clip_sel = optional_str(args, "clip_to_selection").unwrap_or_default();
    if !clip_sel.is_empty() {
        let _ = precompute_clip_mask(ctx, &clip_sel);
    }
    Ok((layer_id, clip_sel))
}

#[path = "tools_smart_paint.rs"]
mod tools_smart_paint;
pub(super) use tools_smart_paint::*;

#[path = "tools_smart_texture.rs"]
mod tools_smart_texture;
pub(super) use tools_smart_texture::*;

#[inline]
fn srgb_u8_to_linear_lut() -> &'static [f32; 256] {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

#[inline]
fn srgb_u8_to_oklab_with_lut(lut: &[f32; 256], r: u8, g: u8, b: u8) -> [f32; 3] {
    let r = lut[r as usize];
    let g = lut[g as usize];
    let b = lut[b as usize];
    let l = (0.41222147 * r + 0.53633255 * g + 0.05144599 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171885 * g + 0.6299787 * b).cbrt();
    [
        0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
        1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
        0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
    ]
}

#[cfg(test)]
#[inline]
pub(super) fn srgb_u8_to_oklab(r: u8, g: u8, b: u8) -> [f32; 3] {
    srgb_u8_to_oklab_with_lut(srgb_u8_to_linear_lut(), r, g, b)
}

pub(super) fn oklab_to_srgb_f32(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;
    let r = 4.0767417 * l3 - 3.3077116 * m3 + 0.23096993 * s3;
    let g = -1.268438 * l3 + 2.6097574 * m3 - 0.3413194 * s3;
    let bl = -0.00419609 * l3 - 0.7034186 * m3 + 1.7076147 * s3;
    #[inline]
    pub(super) fn to_srgb(c: f32) -> f32 {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    }
    [to_srgb(r), to_srgb(g), to_srgb(bl)]
}

pub(super) struct BilinearOklabField {
    /// 网格阶数。
    pub(super) s: usize,
    /// S×S 格点 OKLab（行主序）。
    pub(super) cells: Vec<[f32; 3]>,
    /// S×S 等明度切向角（度）。
    pub(super) grad_angle: Vec<f32>,
    /// S×S 明度梯度模。
    pub(super) grad_mag: Vec<f32>,
    /// 采样区域 `(x0, y0, x1, y1)`。
    pub(super) bbox: (f64, f64, f64, f64),
}

fn catmull_rom_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

impl BilinearOklabField {
    /// 从 RGBA8 像素构建。透明像素（a<16）不参与平均。
    pub(super) fn build(
        pixels: &[u8],
        w: usize,
        h: usize,
        s: usize,
        bbox: (f64, f64, f64, f64),
    ) -> Self {
        let s = s.clamp(4, 24);
        let mut cells = vec![[0.0f32; 3]; s * s];
        let mut counts = vec![0u32; s * s];
        let w_safe = w.max(1);
        let h_safe = h.max(1);
        let lut = srgb_u8_to_linear_lut();
        let mut x_bounds = [0usize; 25];
        {
            let mut gx = 0usize;
            for ci in 0..s {
                while gx < w_safe && (gx * s / w_safe).min(s - 1) == ci {
                    gx += 1;
                }
                x_bounds[ci + 1] = gx;
            }
        }
        let total_px = pixels.len() / 4;
        let full_rows = total_px / w_safe;
        for gy in 0..full_rows {
            let cj = (gy * s / h_safe).min(s - 1);
            let row_base = gy * w_safe * 4;
            let cell_row = cj * s;
            for ci in 0..s {
                let x0 = x_bounds[ci];
                let x1 = x_bounds[ci + 1];
                if x0 == x1 {
                    continue;
                }
                let c = &mut cells[cell_row + ci];
                let mut sum0 = c[0];
                let mut sum1 = c[1];
                let mut sum2 = c[2];
                let mut cnt = counts[cell_row + ci];
                for px in pixels[row_base + x0 * 4..row_base + x1 * 4].chunks_exact(4) {
                    if px[3] < 16 {
                        continue;
                    }
                    let lab = srgb_u8_to_oklab_with_lut(lut, px[0], px[1], px[2]);
                    sum0 += lab[0];
                    sum1 += lab[1];
                    sum2 += lab[2];
                    cnt += 1;
                }
                c[0] = sum0;
                c[1] = sum1;
                c[2] = sum2;
                counts[cell_row + ci] = cnt;
            }
        }
        for idx in (full_rows * w_safe)..total_px {
            let off = idx * 4;
            let px = &pixels[off..off + 4];
            if px[3] < 16 {
                continue;
            }
            let gx = idx - full_rows * w_safe;
            let ci = (gx * s / w_safe).min(s - 1);
            let cj = (full_rows * s / h_safe).min(s - 1);
            let lab = srgb_u8_to_oklab_with_lut(lut, px[0], px[1], px[2]);
            let c = &mut cells[cj * s + ci];
            c[0] += lab[0];
            c[1] += lab[1];
            c[2] += lab[2];
            counts[cj * s + ci] += 1;
        }
        let mut total = [0f32; 3];
        let mut tn = 0u32;
        for i in 0..s * s {
            if counts[i] > 0 {
                total[0] += cells[i][0];
                total[1] += cells[i][1];
                total[2] += cells[i][2];
                tn += counts[i];
            }
        }
        let gavg = if tn > 0 {
            [
                total[0] / tn as f32,
                total[1] / tn as f32,
                total[2] / tn as f32,
            ]
        } else {
            [0.5, 0.0, 0.0]
        };
        for i in 0..s * s {
            if counts[i] > 0 {
                let n = counts[i] as f32;
                cells[i][0] /= n;
                cells[i][1] /= n;
                cells[i][2] /= n;
            } else {
                cells[i] = gavg;
            }
        }
        let mut grad_angle = vec![0f32; s * s];
        let mut grad_mag = vec![0f32; s * s];
        for j in 0..s {
            for i in 0..s {
                let xm = cells[j * s + i.saturating_sub(1)][0];
                let xp = cells[j * s + (i + 1).min(s - 1)][0];
                let ym = cells[j.saturating_sub(1) * s + i][0];
                let yp = cells[(j + 1).min(s - 1) * s + i][0];
                let dx = (xp - xm) / 2.0;
                let dy = (yp - ym) / 2.0;
                grad_angle[j * s + i] = dx.atan2(-dy).to_degrees();
                grad_mag[j * s + i] = (dx * dx + dy * dy).sqrt();
            }
        }
        Self {
            s,
            cells,
            grad_angle,
            grad_mag,
            bbox,
        }
    }

    /// 网格双线性插值（标量场用）。
    pub(super) fn bilerp_field(&self, field: &[f32], u: f64, v: f64) -> f32 {
        let s = self.s;
        let fx = (u.clamp(0.0, 1.0) * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let fy = (v.clamp(0.0, 1.0) * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(s - 1);
        let y1 = (y0 + 1).min(s - 1);
        let tx = (fx - x0 as f64) as f32;
        let ty = (fy - y0 as f64) as f32;
        let a = field[y0 * s + x0];
        let b = field[y0 * s + x1];
        let c = field[y1 * s + x0];
        let d = field[y1 * s + x1];
        a * (1.0 - tx) * (1.0 - ty) + b * tx * (1.0 - ty) + c * (1.0 - tx) * ty + d * tx * ty
    }

    /// 归一化坐标 (u,v)∈[0,1]² 处的 OKLab 双线性采样。
    pub(super) fn sample_lab(&self, u: f64, v: f64) -> [f32; 3] {
        let s = self.s;
        let fx = (u.clamp(0.0, 1.0) * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let fy = (v.clamp(0.0, 1.0) * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let tx = (fx - x0 as f64) as f32;
        let ty = (fy - y0 as f64) as f32;
        let mut out = [0f32; 3];
        let wx = catmull_rom_weights(tx);
        let wy = catmull_rom_weights(ty);
        for (k, slot) in out.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            for (j, wyj) in wy.iter().enumerate() {
                let yy = (y0 as isize + j as isize - 1).clamp(0, s as isize - 1) as usize;
                let mut row = 0.0f32;
                for (i, wxi) in wx.iter().enumerate() {
                    let xx = (x0 as isize + i as isize - 1).clamp(0, s as isize - 1) as usize;
                    row += self.cells[yy * s + xx][k] * wxi;
                }
                acc += row * wyj;
            }
            *slot = acc;
        }
        out
    }

    /// 文档坐标 → 归一化场坐标。
    pub(super) fn to_uv(&self, x: f64, y: f64) -> (f64, f64) {
        let (bx0, by0, bx1, by1) = self.bbox;
        let u = (x - bx0) / (bx1 - bx0).max(1e-9);
        let v = (y - by0) / (by1 - by0).max(1e-9);
        (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
    }

    /// 文档坐标处的采样色（sRGB 0..1）与等明度角（度）、梯度模。
    pub(super) fn sample_at(&self, x: f64, y: f64) -> ([f32; 3], f64, f32) {
        let (u, v) = self.to_uv(x, y);
        let lab = self.sample_lab(u, v);
        let rgb = oklab_to_srgb_f32(lab[0], lab[1], lab[2]);
        let s = self.s;
        let fx = (u * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let fy = (v * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(s - 1);
        let y1 = (y0 + 1).min(s - 1);
        let tx = (fx - x0 as f64) as f32;
        let ty = (fy - y0 as f64) as f32;
        let mut vx = 0f32;
        let mut vy = 0f32;
        for (gx, gy, w) in [
            (x0, y0, (1.0 - tx) * (1.0 - ty)),
            (x1, y0, tx * (1.0 - ty)),
            (x0, y1, (1.0 - tx) * ty),
            (x1, y1, tx * ty),
        ] {
            let rad = self.grad_angle[gy * s + gx].to_radians();
            vx += w * rad.cos();
            vy += w * rad.sin();
        }
        let ang = if vx.abs() < 1e-9 && vy.abs() < 1e-9 {
            0.0
        } else {
            vy.atan2(vx).to_degrees() as f64
        };
        let mag = self.bilerp_field(&self.grad_mag, u, v);
        (rgb, ang, mag)
    }
}

fn crop_rgba_to_region(
    w: u32,
    h: u32,
    px: Vec<u8>,
    region: yanshi_core::Bbox,
) -> (u32, u32, Vec<u8>) {
    let x0 = region.x.floor().max(0.0) as u32;
    let y0 = region.y.floor().max(0.0) as u32;
    let x1 = (region.x + region.w).ceil().max(0.0) as u32;
    let y1 = (region.y + region.h).ceil().max(0.0) as u32;
    let x1 = x1.min(w);
    let y1 = y1.min(h);
    if x1 <= x0 || y1 <= y0 {
        return (0, 0, Vec::new());
    }
    if x0 == 0 && y0 == 0 && x1 == w && y1 == h {
        return (w, h, px);
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    let mut out = Vec::with_capacity((cw * ch * 4) as usize);
    for y in y0..y1 {
        let start = ((y * w + x0) * 4) as usize;
        let end = start + (cw * 4) as usize;
        if end <= px.len() {
            out.extend_from_slice(&px[start..end]);
        }
    }
    (cw, ch, out)
}

pub(super) fn read_reference_rgba(
    ctx: &mut ToolContext<'_>,
    ref_src: &str,
    region: yanshi_core::Bbox,
) -> Result<(u32, u32, Vec<u8>)> {
    {
        let state = document_state(ctx)?;
        if state.layers.contains_key(ref_src) {
            return ctx
                .workspace
                .render_region_raw_layer(&ctx.doc_id, region, ref_src);
        }
    }
    if ref_src.starts_with("sha256:") {
        if let Ok(hash) = ref_src.parse::<yanshi_core::BlobHash>() {
            if let Ok(bytes) = ctx.workspace.store().get(&hash) {
                if let Some((w, h, px)) = yanshi_render::png::decode_png(&bytes) {
                    return Ok(crop_rgba_to_region(w, h, px, region));
                }
            }
        }
    }
    let (bytes, _) = crate::file_source::resolve_local_path(
        ref_src,
        ctx.workspace.root_path(),
        crate::file_source::max_upload_bytes(),
    )?;
    yanshi_render::png::decode_png(&bytes)
        .map(|(w, h, px)| crop_rgba_to_region(w, h, px, region))
        .ok_or_else(|| {
            crate::tools::err_detail!(InvalidArgument, "「ref」文件不是有效 PNG".to_owned())
        })
}

fn pass2_target(area: f64, density: f64, len_mult: f64, size: f64) -> usize {
    let denom = (len_mult * size * size).max(1e-9);
    let cover = area * density.clamp(0.0, 1.0) / denom;
    (cover as usize).clamp(40, 3000)
}

fn trace_iso_walk(
    tangent: impl Fn(f64, f64) -> Option<(f64, f64)>,
    fallback: (f64, f64),
    center: (f64, f64),
    init_dir: (f64, f64),
    half_len: f64,
    steps_per_half: usize,
    bbox: (f64, f64, f64, f64),
) -> Vec<(f64, f64)> {
    let (bx0, by0, bx1, by1) = bbox;
    let walk_half = |start: (f64, f64), dir: (f64, f64)| -> Vec<(f64, f64)> {
        let mut pts = vec![start];
        if steps_per_half == 0 || half_len <= 0.0 {
            return pts;
        }
        let step = half_len / steps_per_half as f64;
        let mut cur = start;
        let mut d = dir;
        for _ in 0..steps_per_half {
            let t = tangent(cur.0, cur.1).unwrap_or(fallback);
            let t = if t.0 * d.0 + t.1 * d.1 < 0.0 {
                (-t.0, -t.1)
            } else {
                t
            };
            d = t;
            let mut nx = cur.0 + d.0 * step;
            let mut ny = cur.1 + d.1 * step;
            let hit = nx < bx0 || nx > bx1 || ny < by0 || ny > by1;
            nx = nx.clamp(bx0, bx1);
            ny = ny.clamp(by0, by1);
            pts.push((nx, ny));
            if hit {
                break;
            }
            cur = (nx, ny);
        }
        pts
    };
    let mut back = walk_half(center, (-init_dir.0, -init_dir.1));
    let fwd = walk_half(center, init_dir);
    back.reverse();
    back.extend_from_slice(&fwd[1..]);
    back
}

fn rotate_dir(dir: (f64, f64), angle: f64) -> (f64, f64) {
    let (s, c) = angle.sin_cos();
    (dir.0 * c - dir.1 * s, dir.0 * s + dir.1 * c)
}

fn polyline_point_at(walk: &[(f64, f64)], u: f64) -> (f64, f64) {
    if walk.len() < 2 {
        return walk.first().copied().unwrap_or((0.0, 0.0));
    }
    let mut total = 0.0;
    let mut cum = vec![0.0];
    for w in walk.windows(2) {
        total += ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
        cum.push(total);
    }
    if total <= 0.0 {
        return walk[0];
    }
    let target = u.clamp(0.0, 1.0) * total;
    for (i, w) in walk.windows(2).enumerate() {
        let (a, b) = (cum[i], cum[i + 1]);
        if target <= b || i + 2 == walk.len() {
            let f = if b > a { (target - a) / (b - a) } else { 0.0 };
            return (
                w[0].0 + (w[1].0 - w[0].0) * f,
                w[0].1 + (w[1].1 - w[0].1) * f,
            );
        }
    }
    walk.last().copied().unwrap_or((0.0, 0.0))
}

pub(super) fn write_smart_sample(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    require_smart_layer_alive(ctx, &layer_id)?;
    set_inner_wait_for_render(ctx, args);
    let ref_src = require_str(args, "ref")?;
    let brush_name = optional_str(args, "brush").unwrap_or_else(|| "calligraphy".to_owned());
    let samples = args
        .get("samples")
        .and_then(Value::as_u64)
        .unwrap_or(8)
        .clamp(4, 24) as usize;
    let density = args
        .get("density")
        .and_then(Value::as_f64)
        .unwrap_or(0.6)
        .clamp(0.0, 1.0);
    let texture_type = optional_str(args, "texture_type").unwrap_or_else(|| "fabric".to_owned());
    let texture_for_profile = match texture_type.as_str() {
        "canvas" | "fabric" | "skin" | "stone" | "wood" | "fold" => texture_type.clone(),
        "smooth" => "smooth".to_owned(),
        _ => {
            return Err(crate::tools::err_detail!(InvalidArgument, format!("texture_type 必须是 smooth/fabric/fold/canvas/skin/stone/wood，得到 {texture_type}" )))
        }
    };

    let shape = args.get("shape").ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "smart_sample 缺少必填参数 shape".to_owned()
        )
    })?;
    let parsed = parse_smart_shape(shape, "smart_sample")?;
    let (bx0, by0, bx1, by1) = parsed.bbox;
    let sw = (bx1 - bx0).max(1.0);
    let sh = (by1 - by0).max(1.0);

    let (rx0, ry0, rx1, ry1) = match args.get("ref_bbox").and_then(Value::as_array) {
        Some(arr) if arr.len() >= 4 => {
            let x = arr[0].as_f64().unwrap_or(bx0);
            let y = arr[1].as_f64().unwrap_or(by0);
            let w = arr[2].as_f64().unwrap_or(sw).max(1.0);
            let h = arr[3].as_f64().unwrap_or(sh).max(1.0);
            (x, y, x + w, y + h)
        }
        _ => (bx0, by0, bx1, by1),
    };
    let (doc_w, doc_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width as f64, d.state().height as f64))
        .unwrap_or((4096.0, 4096.0));
    let crx0 = rx0.clamp(0.0, doc_w);
    let cry0 = ry0.clamp(0.0, doc_h);
    let crx1 = rx1.clamp(0.0, doc_w).max(crx0 + 1.0);
    let cry1 = ry1.clamp(0.0, doc_h).max(cry0 + 1.0);

    let region = yanshi_core::Bbox::new(crx0, cry0, crx1, cry1);
    let (rw, rh, rpixels) = read_reference_rgba(ctx, &ref_src, region)?;
    if rw == 0 || rh == 0 || rpixels.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "参考源无像素".to_owned()
        ));
    }
    let field = BilinearOklabField::build(
        &rpixels,
        rw as usize,
        rh as usize,
        samples,
        (crx0, cry0, crx1, cry1),
    );
    let srgb_f32_l = |r: f32, g: f32, b: f32| -> f32 {
        let to_linear = |c: f32| -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let r = to_linear(r);
        let g = to_linear(g);
        let b = to_linear(b);
        let l = (0.41222147 * r + 0.53633255 * g + 0.05144599 * b).cbrt();
        let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
        let s = (0.08830246 * r + 0.28171884 * g + 0.6299787 * b).cbrt();
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s
    };
    let sample_ref = |x: f64, y: f64| -> ([f32; 3], f64, f32) {
        let u = ((x - bx0) / sw).clamp(0.0, 1.0);
        let v = ((y - by0) / sh).clamp(0.0, 1.0);
        let fx = crx0 + u * (crx1 - crx0);
        let fy = cry0 + v * (cry1 - cry0);
        field.sample_at(fx, fy)
    };

    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or((sw.min(sh) / 20.0).clamp(4.0, 30.0))
        .clamp(1.0, 60.0);
    let profile = if texture_for_profile == "smooth" {
        TextureProfile {
            len_mult: 6.0,
            jitter: 0.15,
            cluster: 0.0,
            scatter: 0.25,
            tremor: 0.01,
            base_alpha: 0.30,
            pair_offset_mult: 0.0,
            dark_l_shift: 0.0,
            light_l_shift: 0.0,
        }
    } else {
        get_texture_profile(&texture_for_profile)
    };
    let seed = ((bx0 * 73856093.0 + by0 * 19349663.0 + bx1 * 83492791.0) as u64)
        .wrapping_add(0x9E3779B97F4A7C15);
    let mut rng = TextureXorShift(seed.max(1));
    let clip_sel = optional_str(args, "clip_to_selection").unwrap_or_default();

    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut first_error: Option<String> = None;
    let emit = |ctx: &mut ToolContext<'_>,
                pts: &[(f64, f64, f64)],
                size: f64,
                color: [f32; 4],
                hardness: f64,
                ok_count: &mut usize,
                fail_count: &mut usize,
                first_error: &mut Option<String>| {
        let mut acc = 0.0;
        let mut prev: Option<(f64, f64)> = None;
        let points: Vec<Value> = pts
            .iter()
            .map(|(x, y, p)| {
                if let Some((px, py)) = prev {
                    acc += ((x - px).powi(2) + (y - py).powi(2)).sqrt();
                }
                prev = Some((*x, *y));
                json!([
                    x.round(),
                    y.round(),
                    p.clamp(0.0, 1.0),
                    acc / 400.0 * 1000.0
                ])
            })
            .collect();
        if points.len() < 2 {
            return;
        }
        let stroke_args = json!({
            "layer_id": layer_id,
            "brush": brush_name,
            "points": points,
            "size": size,
            "color": [color[0], color[1], color[2], color[3]],
            "color_space": "srgb",
            "hardness": hardness,
            "clip_to_selection": if clip_sel.is_empty() { Value::Null } else { json!(clip_sel) },
            "preview": false,
        });
        match write_brush_stroke(ctx, &stroke_args) {
            Ok(_) => *ok_count += 1,
            Err(e) => {
                *fail_count += 1;
                if first_error.is_none() {
                    *first_error = Some(format!("{e:?}"));
                }
            }
        }
    };

    let long_axis_horizontal = sw >= sh;
    let iso_tangent = |cx: f64, cy: f64| -> Option<(f64, f64)> {
        let e = 1.0;
        let l = |c: [f32; 3]| srgb_f32_l(c[0], c[1], c[2]);
        let (ca, _, _) = sample_ref(cx - e, cy);
        let (cb, _, _) = sample_ref(cx + e, cy);
        let (cc, _, _) = sample_ref(cx, cy - e);
        let (cd, _, _) = sample_ref(cx, cy + e);
        let span = 2.0 * e; // f64
        let gx = f64::from(l(cb) - l(ca)) / span;
        let gy = f64::from(l(cd) - l(cc)) / span;
        let mag = (gx * gx + gy * gy).sqrt();
        if mag < 0.005 {
            return None;
        }
        Some((-gy / mag, gx / mag))
    };
    let size_base = sw.min(sh) / (samples as f64 * 0.65);
    let n1 = (2 * samples).clamp(8, 48);
    for i in 0..n1 {
        let t = (i as f64 + 0.5) / n1 as f64;
        let jitter = rng.gaussian() * 0.02;
        let tc = (t + jitter).clamp(0.0, 1.0);
        let (lx0, ly0, lx1, ly1) = if long_axis_horizontal {
            (bx0, by0 + tc * sh, bx1, by0 + tc * sh)
        } else {
            (bx0 + tc * sw, by0, bx0 + tc * sw, by1)
        };
        let (cx0, cy0) = ((lx0 + lx1) / 2.0, (ly0 + ly1) / 2.0);
        let long_dir = if long_axis_horizontal {
            (1.0, 0.0)
        } else {
            (0.0, 1.0)
        };
        let golden = 2.399_963_229_728_653_5; // 137.508°
        let flat_dir = rotate_dir(long_dir, i as f64 * golden);
        let init_dir = iso_tangent(cx0, cy0).unwrap_or(flat_dir);
        let walk = trace_iso_walk(
            iso_tangent,
            flat_dir,
            (cx0, cy0),
            init_dir,
            0.4 * sw.max(sh),
            8,
            (bx0, by0, bx1, by1),
        );
        let walk = if walk.len() < 2 {
            vec![(lx0, ly0), (lx1, ly1)]
        } else {
            walk
        };
        let (x0s, y0s) = walk[0];
        let (x1s, y1s) = walk.last().copied().unwrap_or((lx1, ly1));
        let (c0, _, _) = sample_ref(x0s, y0s);
        let (c1, _, _) = sample_ref(x1s, y1s);
        let dl = (srgb_f32_l(c1[0], c1[1], c1[2]) - srgb_f32_l(c0[0], c0[1], c0[2])).abs();
        let nseg = if dl > 0.12 {
            3
        } else if dl > 0.06 {
            2
        } else {
            1
        };
        for s in 0..nseg {
            let u0 = s as f64 / nseg as f64;
            let u1 = (s + 1) as f64 / nseg as f64;
            let um = (u0 + u1) / 2.0;
            let (mx, my) = polyline_point_at(&walk, um);
            if !parsed.contains(mx, my) {
                continue;
            }
            let (rgb, _, _) = sample_ref(mx, my);
            let npts = 8usize;
            let mut pts = Vec::with_capacity(npts);
            for k in 0..npts {
                let u = u0 + (u1 - u0) * k as f64 / (npts - 1) as f64;
                let (px, py) = polyline_point_at(&walk, u);
                let uu = k as f64 / (npts - 1) as f64;
                let p = 0.25 + 0.55 * (std::f64::consts::PI * uu).sin();
                pts.push((px, py, p));
            }
            emit(
                ctx,
                &pts,
                size_base,
                [rgb[0], rgb[1], rgb[2], 0.55],
                0.25, // softness 0.75 → hardness 0.25
                &mut ok_count,
                &mut fail_count,
                &mut first_error,
            );
        }
    }

    let max_mag = field.grad_mag.iter().fold(0f32, |a, &b| a.max(b)).max(1e-6);
    let target2 = pass2_target(sw * sh, density, profile.len_mult, size);
    let mut made2 = 0usize;
    let mut tries = 0usize;
    let grid_n = ((target2 as f64 * 2.5).sqrt().ceil() as usize).max(8);
    let mut candidates = Vec::new();
    for gy in 0..grid_n {
        for gx in 0..grid_n {
            let jx = rng.gaussian() * 0.3;
            let jy = rng.gaussian() * 0.3;
            let x = bx0 + ((gx as f64 + 0.5 + jx) / grid_n as f64) * sw;
            let y = by0 + ((gy as f64 + 0.5 + jy) / grid_n as f64) * sh;
            if parsed.contains(x, y) {
                candidates.push((x, y));
            }
        }
    }
    for i in (1..candidates.len()).rev() {
        let j = (rng.next_f64() * (i + 1) as f64) as usize;
        candidates.swap(i, j);
    }
    for (sx, sy) in candidates {
        if made2 >= target2 || tries > target2 * 4 {
            break;
        }
        tries += 1;
        let (rgb, ang_deg, mag) = sample_ref(sx, sy);
        let accept = 0.15 + 0.85 * (mag / max_mag).clamp(0.0, 1.0);
        if rng.next_f64() > accept as f64 {
            continue;
        }
        let ang = ang_deg.to_radians();
        let len = size * profile.len_mult * rng.range(0.75, 1.25);
        let npts = 6usize;
        let mut pts = Vec::with_capacity(npts);
        for k in 0..npts {
            let u = k as f64 / (npts - 1) as f64;
            let t = u - 0.5;
            let nx = -ang.sin();
            let ny = ang.cos();
            let wob = rng.gaussian() * len * 0.03;
            let px = sx + t * len * ang.cos() + wob * nx;
            let py = sy + t * len * ang.sin() + wob * ny;
            let p = 0.3 + 0.5 * (std::f64::consts::PI * u).sin();
            pts.push((px, py, p));
        }
        let alpha = rng.range(0.18, profile.base_alpha.max(0.18)).min(1.0) as f32;
        emit(
            ctx,
            &pts,
            size,
            [rgb[0], rgb[1], rgb[2], alpha],
            0.6,
            &mut ok_count,
            &mut fail_count,
            &mut first_error,
        );
        made2 += 1;
    }

    let total = ok_count + fail_count;
    let mut value = json!({
        "ok": fail_count == 0 && ok_count > 0,
        "strokes": ok_count,
        "failed": fail_count,
        "planned": total,
        "texture_type": texture_for_profile,
        "samples": samples,
        "bbox": [bx0, by0, bx1, by1],
        "ref": ref_src,
    });
    if let Some(err) = first_error.as_ref() {
        value["first_error"] = json!(err);
    }
    if ok_count == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "smart_sample 所有 {fail_count} 笔都失败：{}",
                first_error.unwrap_or_default()
            )
        ));
    }
    Ok(value)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn erase_shape_runs(
    parsed: &ParsedSmartShape,
    invert: bool,
    rx0: f64,
    ry0: f64,
    rx1: f64,
    ry1: f64,
    row_step: f64,
    col_step: f64,
) -> Vec<Vec<(f64, f64)>> {
    let want_erase = |x: f64, y: f64| -> bool {
        let inside = parsed.contains(x, y);
        if invert {
            !inside
        } else {
            inside
        }
    };
    let mut rows = Vec::new();
    let mut y = ry0;
    while y <= ry1 {
        let mut runs: Vec<(f64, f64)> = Vec::new();
        let mut x = rx0;
        let mut run_start: Option<f64> = None;
        while x <= rx1 {
            if want_erase(x, y) {
                if run_start.is_none() {
                    run_start = Some(x);
                }
            } else if let Some(s) = run_start.take() {
                runs.push((s, x - col_step));
            }
            x += col_step;
        }
        if let Some(s) = run_start.take() {
            runs.push((s, rx1));
        }
        rows.push(runs);
        y += row_step;
    }
    rows
}

pub(super) fn write_smart_erase_shape(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    require_smart_layer_alive(ctx, &layer_id)?;
    let invert = args.get("invert").and_then(Value::as_bool).unwrap_or(false);
    let feather = args
        .get("feather")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 256.0);
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(24.0)
        .clamp(4.0, 128.0);

    let shape = args.get("shape").ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "smart_erase_shape 缺少必填参数 shape".to_owned()
        )
    })?;
    let parsed = parse_smart_shape(shape, "smart_erase_shape")?;
    let (bx0, by0, bx1, by1) = parsed.bbox;

    let (dw, dh) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width as f64, d.state().height as f64))
        .unwrap_or((4096.0, 4096.0));
    let (rx0, ry0, rx1, ry1) = if invert {
        (0.0, 0.0, dw, dh)
    } else {
        (
            (bx0 - feather).max(0.0),
            (by0 - feather).max(0.0),
            (bx1 + feather).min(dw),
            (by1 + feather).min(dh),
        )
    };
    if rx1 <= rx0 || ry1 <= ry0 {
        return Ok(json!({
            "ok": true,
            "clipped_out": true,
            "note": "擦除区域与画布无交集 ⇒ 没有可擦除的像素（未提交原子）",
        }));
    }

    let row_step = (size * 0.5).max(2.0);
    let col_step = 2.0;
    let runs_per_row = erase_shape_runs(&parsed, invert, rx0, ry0, rx1, ry1, row_step, col_step);
    let mut path: Vec<(f64, f64)> = Vec::new();
    let mut left_to_right = true;
    let mut y = ry0;
    for runs in &runs_per_row {
        if !runs.is_empty() {
            if left_to_right {
                for (s, e) in runs {
                    path.push((*s, y));
                    path.push((*e, y));
                }
            } else {
                for (s, e) in runs.iter().rev() {
                    path.push((*e, y));
                    path.push((*s, y));
                }
            }
            left_to_right = !left_to_right;
        }
        y += row_step;
    }
    if path.len() < 2 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            "smart_erase_shape：形状内没有可擦除的游程".to_owned()
        ));
    }
    let hardness = (1.0 - (feather / size).clamp(0.0, 1.0) * 0.9).clamp(0.0, 1.0);
    let points: Vec<Value> = path.iter().map(|(x, y)| json!([x, y])).collect();
    let object_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
    let payload = json!({
        "object_id": object_id,
        "layer_id": layer_id,
        "data": {
            "points": points,
            "size": size,
            "hardness": hardness,
            "opacity": opacity,
        },
    });
    let result = ctx.commit(AtomKind::Erase, payload)?;
    let region = region_of(&result);
    let mut value = finish_mutation(ctx, &result, region)?;
    value["erased_runs"] = json!(path.len() / 2);
    value["invert"] = json!(invert);
    Ok(value)
}

pub(super) struct GuideTable {
    /// 弧长表：(s, x, y, tangent_rad, curvature)。
    pub(super) rows: Vec<(f64, f64, f64, f64, f64)>,
    /// 总弧长。
    pub(super) total: f64,
}

impl GuideTable {
    /// 从折线点列构建。点数 ≥3 时用向心 Catmull-Rom 加密，再按 2px 步长
    pub(super) fn build(pts: &[(f64, f64)]) -> Option<Self> {
        if pts.len() < 2 {
            return None;
        }
        let mut dense: Vec<(f64, f64)> = Vec::new();
        if pts.len() == 2 {
            dense.push(pts[0]);
            dense.push(pts[1]);
        } else {
            for i in 0..pts.len() - 1 {
                let p0 = pts[i.saturating_sub(1)];
                let p1 = pts[i];
                let p2 = pts[i + 1];
                let p3 = pts[(i + 2).min(pts.len() - 1)];
                fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
                    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
                }
                let t0 = 0.0;
                let t1 = t0 + dist(p0, p1).sqrt();
                let t2 = t1 + dist(p1, p2).sqrt();
                let t3 = t2 + dist(p2, p3).sqrt();
                let n = 16usize;
                for k in 0..=n {
                    if i > 0 && k == 0 {
                        continue; // 避免段间重复点
                    }
                    let t = t1 + (t2 - t1) * k as f64 / n as f64;
                    let a1x = (t1 - t) / (t1 - t0).max(1e-9) * p0.0
                        + (t - t0) / (t1 - t0).max(1e-9) * p1.0;
                    let a1y = (t1 - t) / (t1 - t0).max(1e-9) * p0.1
                        + (t - t0) / (t1 - t0).max(1e-9) * p1.1;
                    let a2x = (t2 - t) / (t2 - t1).max(1e-9) * p1.0
                        + (t - t1) / (t2 - t1).max(1e-9) * p2.0;
                    let a2y = (t2 - t) / (t2 - t1).max(1e-9) * p1.1
                        + (t - t1) / (t2 - t1).max(1e-9) * p2.1;
                    let a3x = (t3 - t) / (t3 - t2).max(1e-9) * p2.0
                        + (t - t2) / (t3 - t2).max(1e-9) * p3.0;
                    let a3y = (t3 - t) / (t3 - t2).max(1e-9) * p2.1
                        + (t - t2) / (t3 - t2).max(1e-9) * p3.1;
                    let b1x =
                        (t2 - t) / (t2 - t0).max(1e-9) * a1x + (t - t0) / (t2 - t0).max(1e-9) * a2x;
                    let b1y =
                        (t2 - t) / (t2 - t0).max(1e-9) * a1y + (t - t0) / (t2 - t0).max(1e-9) * a2y;
                    let b2x =
                        (t3 - t) / (t3 - t1).max(1e-9) * a2x + (t - t1) / (t3 - t1).max(1e-9) * a3x;
                    let b2y =
                        (t3 - t) / (t3 - t1).max(1e-9) * a2y + (t - t1) / (t3 - t1).max(1e-9) * a3y;
                    let cx =
                        (t2 - t) / (t2 - t1).max(1e-9) * b1x + (t - t1) / (t2 - t1).max(1e-9) * b2x;
                    let cy =
                        (t2 - t) / (t2 - t1).max(1e-9) * b1y + (t - t1) / (t2 - t1).max(1e-9) * b2y;
                    dense.push((cx, cy));
                }
            }
        }
        if dense.len() < 2 {
            return None;
        }
        let mut cum = vec![0.0];
        for i in 1..dense.len() {
            let d = ((dense[i].0 - dense[i - 1].0).powi(2) + (dense[i].1 - dense[i - 1].1).powi(2))
                .sqrt();
            cum.push(cum[i - 1] + d);
        }
        let total = *cum.last().unwrap_or(&0.0);
        if total < 1.0 {
            return None;
        }
        const MAX_GUIDE_POINTS: usize = 10_000;
        const MAX_GUIDE_ARC: f64 = 400_000.0; // 400k px 弧长
        const MAX_GUIDE_ROWS: usize = 200_001; // 400k / 2px + 1
        if pts.len() > MAX_GUIDE_POINTS {
            return None;
        }
        if total > MAX_GUIDE_ARC {
            return None;
        }
        let step = 2.0;
        let n = (total / step).ceil() as usize + 1;
        if n > MAX_GUIDE_ROWS {
            return None;
        }
        let mut rows = Vec::with_capacity(n);
        let mut di = 0usize;
        for k in 0..n {
            let s = (k as f64 * step).min(total);
            while di + 1 < dense.len() && cum[di + 1] < s {
                di += 1;
            }
            let i2 = (di + 1).min(dense.len() - 1);
            let seg = (cum[i2] - cum[di]).max(1e-9);
            let t = ((s - cum[di]) / seg).clamp(0.0, 1.0);
            let x = dense[di].0 + (dense[i2].0 - dense[di].0) * t;
            let y = dense[di].1 + (dense[i2].1 - dense[di].1) * t;
            let ip = di.saturating_sub(1);
            let in_ = (di + 2).min(dense.len() - 1);
            let tx = dense[in_].0 - dense[ip].0;
            let ty = dense[in_].1 - dense[ip].1;
            let tangent = ty.atan2(tx);
            rows.push((s, x, y, tangent, 0.0));
        }
        let m = rows.len();
        let mut with_k = Vec::with_capacity(m);
        for i in 0..m {
            let ip = rows[i.saturating_sub(1)];
            let in_ = rows[(i + 1).min(m - 1)];
            let ds = (in_.0 - ip.0).max(1e-9);
            let t0x = ip.3.cos();
            let t0y = ip.3.sin();
            let t1x = in_.3.cos();
            let t1y = in_.3.sin();
            let ax = (t1x - t0x) / ds;
            let ay = (t1y - t0y) / ds;
            let kappa = (t0x * ay - t0y * ax).abs();
            let (s, x, y, tangent, _) = rows[i];
            with_k.push((s, x, y, tangent, kappa));
        }
        Some(Self {
            rows: with_k,
            total,
        })
    }

    /// 弧长 s 处的 (x, y, tangent, curvature)（线性插值）。
    pub(super) fn at(&self, s: f64) -> (f64, f64, f64, f64) {
        let s = s.clamp(0.0, self.total);
        let n = self.rows.len();
        if n == 0 {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let mut lo = 0usize;
        let mut hi = n - 1;
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.rows[mid].0 < s {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let i1 = lo.min(n - 1);
        let i0 = i1.saturating_sub(1);
        let (s0, x0, y0, t0, k0) = self.rows[i0];
        let (s1, x1, y1, t1, k1) = self.rows[i1];
        let tt = if (s1 - s0).abs() < 1e-9 {
            0.0
        } else {
            (s - s0) / (s1 - s0)
        };
        (
            x0 + (x1 - x0) * tt,
            y0 + (y1 - y0) * tt,
            t0 + (t1 - t0) * tt,
            k0 + (k1 - k0) * tt,
        )
    }
}

pub(super) fn write_smart_hatch_follow(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    require_smart_layer_alive(ctx, &layer_id)?;
    set_inner_wait_for_render(ctx, args);
    let brush_name = optional_str(args, "brush").unwrap_or_else(|| "calligraphy".to_owned());
    let color = args.get("color").ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "smart_hatch_follow 缺少必填参数 color".to_owned()
        )
    })?;
    let color_arr: [f32; 4] = match color {
        Value::Array(arr) => [
            arr.first().and_then(Value::as_f64).unwrap_or(0.0) as f32,
            arr.get(1).and_then(Value::as_f64).unwrap_or(0.0) as f32,
            arr.get(2).and_then(Value::as_f64).unwrap_or(0.0) as f32,
            arr.get(3).and_then(Value::as_f64).unwrap_or(1.0) as f32,
        ],
        _ => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "color 应为 [r,g,b,a] 数组".to_owned()
            ))
        }
    };
    let width = args
        .get("width")
        .and_then(Value::as_f64)
        .unwrap_or(40.0)
        .clamp(4.0, 500.0);
    let density = args
        .get("density")
        .and_then(Value::as_f64)
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(5.0)
        .clamp(1.0, 40.0);

    let guides_v = args
        .get("guides")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                "smart_hatch_follow 缺少必填参数 guides".to_owned()
            )
        })?;
    let mut tables = Vec::new();
    for g in guides_v {
        let pts: Vec<(f64, f64)> = g
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| {
                        p.as_array().and_then(|pair| {
                            if pair.len() >= 2 {
                                Some((
                                    pair[0].as_f64().unwrap_or(0.0),
                                    pair[1].as_f64().unwrap_or(0.0),
                                ))
                            } else {
                                None
                            }
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some(t) = GuideTable::build(&pts) {
            tables.push(t);
        }
    }
    if tables.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "guides 中没有可用的引导线（每条至少 2 个点）".to_owned()
        ));
    }

    let clip_shape: Option<ParsedSmartShape> = args
        .get("shape")
        .map(|s| parse_smart_shape(s, "smart_hatch_follow"))
        .transpose()?;
    let inside_clip =
        |x: f64, y: f64| -> bool { clip_shape.as_ref().is_none_or(|p| p.contains(x, y)) };

    let seed = {
        let mut h = 0u64;
        for t in &tables {
            h = h.wrapping_add((t.total * 1000.0) as u64);
        }
        h.wrapping_add(0x9E3779B97F4A7C15).max(1)
    };
    let mut rng = TextureXorShift(seed);
    let clip_sel = optional_str(args, "clip_to_selection").unwrap_or_default();

    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut first_error: Option<String> = None;
    let l_base = size * 6.0;

    for table in &tables {
        let rows_n = ((width / (size * 0.7)).round() as usize).clamp(1, 40);
        for r in 0..rows_n {
            let n_off = if rows_n == 1 {
                0.0
            } else {
                -width / 2.0 + r as f64 * width / (rows_n - 1) as f64
            };
            let delta_s = l_base * 0.7;
            let s_offset = ((r as f64 * 0.6180339887) % 1.0) * delta_s;
            let mut s = s_offset;
            let mut delta_theta = 0.0;
            while s < table.total {
                if rng.next_f64() > density {
                    s += delta_s;
                    continue;
                }
                let (gx, gy, tangent, kappa) = table.at(s);
                let nx = -tangent.sin();
                let ny = tangent.cos();
                let sx = gx + n_off * nx;
                let sy = gy + n_off * ny;
                if !inside_clip(sx, sy) {
                    s += delta_s;
                    continue;
                }
                let len = l_base / (1.0 + 12.0 * kappa) * rng.range(0.70, 1.35);
                let step = (size * 0.4).max(2.0);
                let npts = ((len / step).ceil() as usize).clamp(3, 60);
                let mut pts = Vec::with_capacity(npts);
                let (mut px, mut py) = (sx, sy);
                let mut cs = s; // 当前弧长（用于查曲率/切向）
                let mut ok = true;
                for k in 0..npts {
                    if !inside_clip(px, py) {
                        if pts.len() >= 2 {
                            break;
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    let u = k as f64 / (npts - 1).max(1) as f64;
                    let p = 0.15 + 0.70 * (std::f64::consts::PI * u).sin().powf(0.8);
                    pts.push((px, py, p));
                    let (_, _, tan2, _) = table.at(cs);
                    delta_theta = 0.75 * delta_theta + 0.025 * rng.gaussian();
                    let dir = tan2 + delta_theta;
                    px += dir.cos() * step;
                    py += dir.sin() * step;
                    cs += step;
                }
                if ok && pts.len() >= 2 {
                    let mut acc = 0.0;
                    let mut prev: Option<(f64, f64)> = None;
                    let points: Vec<Value> = pts
                        .iter()
                        .map(|(x, y, p)| {
                            if let Some((ox, oy)) = prev {
                                acc += ((x - ox).powi(2) + (y - oy).powi(2)).sqrt();
                            }
                            prev = Some((*x, *y));
                            json!([
                                x.round(),
                                y.round(),
                                p.clamp(0.0, 1.0),
                                acc / 400.0 * 1000.0
                            ])
                        })
                        .collect();
                    let stroke_args = json!({
                        "layer_id": layer_id,
                        "brush": brush_name,
                        "points": points,
                        "size": size,
                        "color": [color_arr[0], color_arr[1], color_arr[2], color_arr[3]],
                        "clip_to_selection": if clip_sel.is_empty() { Value::Null } else { json!(clip_sel) },
                        "preview": false,
                    });
                    match write_brush_stroke(ctx, &stroke_args) {
                        Ok(_) => ok_count += 1,
                        Err(e) => {
                            fail_count += 1;
                            if first_error.is_none() {
                                first_error = Some(format!("{e:?}"));
                            }
                        }
                    }
                }
                s += delta_s;
            }
        }
    }

    let mut value = json!({
        "ok": fail_count == 0 && ok_count > 0,
        "strokes": ok_count,
        "failed": fail_count,
        "guides": tables.len(),
    });
    if let Some(err) = first_error.as_ref() {
        value["first_error"] = json!(err);
    }
    if ok_count == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "smart_hatch_follow 所有 {fail_count} 笔都失败：{}",
                first_error.unwrap_or_default()
            )
        ));
    }
    Ok(value)
}

pub(super) fn sample_layer_average(
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    bx0: f64,
    by0: f64,
    bx1: f64,
    by1: f64,
) -> Result<[f64; 3]> {
    use yanshi_core::Bbox;
    let region = Bbox::new(bx0, by0, bx1, by1);
    let (w, h, pixels) = ctx
        .workspace
        .render_region_raw_layer(&ctx.doc_id, region, layer_id)?;
    if w == 0 || h == 0 || pixels.is_empty() {
        return Ok([0.5, 0.5, 0.5]);
    }
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut count = 0u64;
    for px in pixels.chunks_exact(4) {
        if px[3] > 16 {
            r_sum += u64::from(px[0]);
            g_sum += u64::from(px[1]);
            b_sum += u64::from(px[2]);
            count += 1;
        }
    }
    if count == 0 {
        return Ok([0.5, 0.5, 0.5]);
    }
    Ok([
        r_sum as f64 / count as f64 / 255.0,
        g_sum as f64 / count as f64 / 255.0,
        b_sum as f64 / count as f64 / 255.0,
    ])
}

pub(super) fn rgb_to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f64::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, s, l)
}

pub(super) fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    if s.abs() < f64::EPSILON {
        return (l, l, l);
    }
    let hue_to_rgb = |p: f64, q: f64, mut t: f64| -> f64 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            return p + (q - p) * 6.0 * t;
        }
        if t < 1.0 / 2.0 {
            return q;
        }
        if t < 2.0 / 3.0 {
            return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
        }
        p
    };
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    (
        hue_to_rgb(p, q, h + 1.0 / 3.0),
        hue_to_rgb(p, q, h),
        hue_to_rgb(p, q, h - 1.0 / 3.0),
    )
}

pub(super) fn derive_stroke_color(
    rng: &mut TextureXorShift,
    base_rgb: [f64; 3],
    texture: &str,
    is_highlight: bool,
    is_macro: bool,
    base_alpha: f64,
) -> [f64; 4] {
    let (h, s, l) = rgb_to_hsl(base_rgb[0], base_rgb[1], base_rgb[2]);
    let (r, g, b) = if is_highlight {
        let l2 = (l * rng.range(1.08, 1.12)).clamp(0.0, 1.0);
        hsl_to_rgb(h, s, l2)
    } else {
        let l2 = (l * rng.range(0.82, 0.88)).clamp(0.0, 1.0);
        let s2 = if texture == "stone" { s * 0.85 } else { s };
        let (mut r, g, mut b) = hsl_to_rgb(h, s2, l2);
        if texture == "skin" {
            r = (r + 0.03).clamp(0.0, 1.0);
            b = (b - 0.02).clamp(0.0, 1.0);
        }
        (r, g, b)
    };
    let alpha = if is_macro {
        base_alpha * 0.45
    } else {
        let mut a = rng.range(0.18, base_alpha.max(0.18)).min(1.0);
        if is_highlight {
            a *= 0.5;
        }
        a
    };
    [
        r.clamp(0.0, 1.0),
        g.clamp(0.0, 1.0),
        b.clamp(0.0, 1.0),
        alpha,
    ]
}

#[path = "tools_smart_select.rs"]
mod tools_smart_select;
pub(super) use tools_smart_select::*;

pub(super) type Affine2x3 = [f64; 6];

#[cfg(test)]
mod tests {
    use super::*;

    /// 由 `(r, g, b)` 列表拼 RGBA（alpha 恒 255）原始像素。
    fn raw_from_colors(colors: &[[u8; 3]]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(colors.len() * 4);
        for c in colors {
            raw.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
        raw
    }

    /// `mask` 里等于 `value` 的像素数。
    fn count_mask(mask: &[u8], value: u8) -> usize {
        mask.iter().filter(|&&v| v == value).count()
    }

    /// P-8：`wand_thresholds` 的 ΔE_max 标定值（分诊验收：t=0.25 → 0.1456，
    #[test]
    fn wand_thresholds_de_max_values() {
        let (de_max, de_in, de_out, de_max_sq) = wand_thresholds(0.25);
        assert!(
            (de_max - 0.1456).abs() < 1e-4,
            "t=0.25 时 ΔE_max 应为 0.1456，实测 {de_max}"
        );
        assert!(
            de_in < de_max && de_max < de_out,
            "应有 de_in < de_max < de_out：{de_in} < {de_max} < {de_out}"
        );
        assert!(
            (de_max_sq - de_max * de_max).abs() < 1e-6,
            "de_max² 应等于 de_max 的平方"
        );
        let (de_max, _, _, _) = wand_thresholds(0.45);
        assert!(
            (de_max - 0.3346).abs() < 1e-4,
            "t=0.45 时 ΔE_max 应为 0.3346，实测 {de_max}"
        );
    }

    /// P-8 链式生长：球内但隔着色阶跳变的区域不被选中。
    #[test]
    fn chain_stops_at_step_edge() {
        let a = [200u8, 180, 160];
        let b = [150u8, 130, 110];
        let (de_max, de_in, _, _) = wand_thresholds(0.35);
        let d_seed_b = oklaba_dist_sq(
            rgba_to_oklaba(b[0], b[1], b[2], 255),
            rgba_to_oklaba(a[0], a[1], a[2], 255),
        )
        .sqrt();
        assert!(
            d_seed_b <= de_in,
            "前置：B 应在 de_in 内（作核会是 255），d={d_seed_b}，de_in={de_in}"
        );
        assert!(
            d_seed_b > WAND_CHAIN_STEP_RATIO * de_max,
            "前置：步 A→B 应大于 de_step，d={d_seed_b}，de_step={}",
            WAND_CHAIN_STEP_RATIO * de_max
        );
        let w = 10usize;
        let h = 10usize;
        let mut colors = vec![a; w * h];
        for y in 0..h {
            for x in 5..w {
                colors[y * w + x] = b;
            }
        }
        let raw = raw_from_colors(&colors);
        let (mask, bbox) = magic_wand_scanline(&raw, w, h, 2, 5, 0.35, true);
        for y in 0..h {
            for x in 6..w {
                assert_eq!(
                    mask[y * w + x],
                    0,
                    "右半 ({x},{y}) 应为 0（链式步限应拦住，不让洪水越过 1px 环）"
                );
            }
        }
        assert_eq!(bbox, [0, 0, 6, 10], "bbox 应只含左半 + 1px 环：{bbox:?}");
    }

    /// P-8 链式生长：步步可跨的平滑渐变应被填满（步限不能过紧）。
    #[test]
    fn chain_fills_smooth_gradient() {
        let a = [200u8, 180, 160];
        let c = [160u8, 140, 120];
        let w = 20usize;
        let mut colors = Vec::with_capacity(w);
        for i in 0..w {
            let t = i as f32 / (w - 1) as f32;
            colors.push([
                (a[0] as f32 + (c[0] as f32 - a[0] as f32) * t).round() as u8,
                (a[1] as f32 + (c[1] as f32 - a[1] as f32) * t).round() as u8,
                (a[2] as f32 + (c[2] as f32 - a[2] as f32) * t).round() as u8,
            ]);
        }
        let (de_max, de_in, _, _) = wand_thresholds(0.35);
        let de_step = WAND_CHAIN_STEP_RATIO * de_max;
        let seed_lab = rgba_to_oklaba(a[0], a[1], a[2], 255);
        let mut prev = seed_lab;
        for col in &colors {
            let lab = rgba_to_oklaba(col[0], col[1], col[2], 255);
            assert!(
                oklaba_dist_sq(lab, prev).sqrt() <= de_step,
                "前置：渐变每步应 ≤ de_step"
            );
            assert!(
                oklaba_dist_sq(lab, seed_lab).sqrt() <= de_in,
                "前置：渐变全部应在 de_in 内"
            );
            prev = lab;
        }
        let raw = raw_from_colors(&colors);
        let (mask, _) = magic_wand_scanline(&raw, w, 1, 0, 0, 0.35, true);
        assert!(
            mask.iter().all(|&v| v == 255),
            "平滑渐变应全被选中（255），实测 {mask:?}"
        );
    }

    /// P-8：链式生长不能漂出种子球——步步可跨、但远端超出 ΔE_max 的不选中。
    #[test]
    fn ball_caps_drift() {
        let a = [200u8, 180, 160];
        let c = [100u8, 80, 60];
        let w = 20usize;
        let mut colors = Vec::with_capacity(w);
        for i in 0..w {
            let t = i as f32 / (w - 1) as f32;
            colors.push([
                (a[0] as f32 + (c[0] as f32 - a[0] as f32) * t).round() as u8,
                (a[1] as f32 + (c[1] as f32 - a[1] as f32) * t).round() as u8,
                (a[2] as f32 + (c[2] as f32 - a[2] as f32) * t).round() as u8,
            ]);
        }
        let (de_max, _, de_out, _) = wand_thresholds(0.35);
        let de_step = WAND_CHAIN_STEP_RATIO * de_max;
        let seed_lab = rgba_to_oklaba(a[0], a[1], a[2], 255);
        let mut prev = seed_lab;
        for col in &colors {
            let lab = rgba_to_oklaba(col[0], col[1], col[2], 255);
            assert!(
                oklaba_dist_sq(lab, prev).sqrt() <= de_step,
                "前置：渐变每步应 ≤ de_step"
            );
            prev = lab;
        }
        let last_lab = rgba_to_oklaba(c[0], c[1], c[2], 255);
        assert!(
            oklaba_dist_sq(last_lab, seed_lab).sqrt() > de_out,
            "前置：末端应在 de_out 外"
        );
        let raw = raw_from_colors(&colors);
        let (mask, _) = magic_wand_scanline(&raw, w, 1, 0, 0, 0.35, true);
        let (_, de_in, _, _) = wand_thresholds(0.35);
        let mut expect_full = 0usize;
        for col in &colors {
            let d = oklaba_dist_sq(rgba_to_oklaba(col[0], col[1], col[2], 255), seed_lab).sqrt();
            if d <= de_in {
                expect_full += 1;
            }
        }
        assert_eq!(
            count_mask(&mask, 255),
            expect_full,
            "mask==255 的个数应等于 d_seed ≤ de_in 的个数：{mask:?}"
        );
        let first_non_core = colors
            .iter()
            .position(|col| {
                oklaba_dist_sq(rgba_to_oklaba(col[0], col[1], col[2], 255), seed_lab).sqrt()
                    > de_max
            })
            .expect("前置：渐变末端应超出 ΔE_max");
        for (i, &v) in mask.iter().enumerate() {
            if i > first_non_core {
                assert_eq!(v, 0, "环外像素 ({i}) 不应被选中（洪水已在环处停下）");
            }
        }
        assert_eq!(mask[w - 1], 0, "最远端（d_seed 超出 ΔE_max）不应被选中");
    }

    /// P-8 链式生长：上下行扫描的游程首像素，父色必须是核像素。
    #[test]
    fn chain_run_start_parent_must_be_core() {
        let a = [200u8, 180, 160];
        let b = [150u8, 130, 110];
        let w = 12usize;
        let h = 12usize;
        let mut colors = vec![b; w * h];
        for y in 0..h {
            for x in 4..8 {
                colors[y * w + x] = a;
            }
        }
        let raw = raw_from_colors(&colors);
        let (mask, bbox) = magic_wand_scanline(&raw, w, h, 5, 6, 0.35, true);
        for y in 0..h {
            for x in 0..3 {
                assert_eq!(
                    mask[y * w + x],
                    0,
                    "左侧 B 区 ({x},{y}) 应为 0（环列父色若取环像素会漏出）"
                );
            }
            for x in 9..w {
                assert_eq!(
                    mask[y * w + x],
                    0,
                    "右侧 B 区 ({x},{y}) 应为 0（环列父色若取环像素会漏出）"
                );
            }
        }
        assert_eq!(
            bbox,
            [3, 0, 6, 12],
            "bbox 应只含竖带 + 两侧 1px 环：{bbox:?}"
        );
    }

    /// P-8：contiguous=false（全图色彩范围选取）不受链式步限影响。
    #[test]
    fn noncontiguous_ignores_chain() {
        let a = [200u8, 180, 160];
        let b = [150u8, 130, 110];
        let w = 10usize;
        let h = 10usize;
        let mut colors = vec![a; w * h];
        for y in 0..h {
            for x in 5..w {
                colors[y * w + x] = b;
            }
        }
        let raw = raw_from_colors(&colors);
        let (mask, _) = magic_wand_scanline(&raw, w, h, 2, 5, 0.35, false);
        assert!(
            mask.iter().all(|&v| v == 255),
            "非连通模式下球内像素应全被选中（255），实测 {mask:?}"
        );
    }

    /// 报告问题 #6：Pass 2 目标笔数随面积缩放（`pass2_target`）。
    #[test]
    fn pass2_target_scales_with_area() {
        let report = pass2_target(1620.0 * 1920.0, 0.55, 3.5, 26.0);
        assert!(
            report > 400,
            "报告参数下 Pass 2 目标应远大于旧 84，实测 {report}"
        );
        let small = pass2_target(400.0 * 300.0, 0.55, 3.5, 15.0);
        assert!(
            (40..=200).contains(&small),
            "小画布下目标应与旧量级相近，实测 {small}"
        );
        assert!(
            report > 4 * small,
            "目标应随面积显著增长：报告 {report} vs 小画布 {small}"
        );
        assert_eq!(pass2_target(100.0, 0.0, 3.5, 26.0), 40);
        assert_eq!(pass2_target(1.0e8, 1.0, 3.5, 4.0), 3000);
    }

    /// 报告问题 #6：等明度行走在环形切向场上应弯曲（锚点偏离首尾弦），而非直线。
    #[test]
    fn iso_walk_curves_on_circular_field() {
        let tangent = |x: f64, y: f64| -> Option<(f64, f64)> {
            let r = (x * x + y * y).sqrt();
            if r < 1e-9 {
                return None;
            }
            Some((-y / r, x / r))
        };
        let walk = trace_iso_walk(
            tangent,
            (1.0, 0.0),
            (50.0, 0.0),
            (0.0, 1.0),
            60.0,
            8,
            (-200.0, -200.0, 200.0, 200.0),
        );
        assert!(walk.len() >= 10, "行走应有足够点数，实测 {}", walk.len());
        let (ax, ay) = walk[0];
        let (bx, by) = *walk.last().unwrap();
        let (px, py) = walk[walk.len() / 2];
        let chord = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        let dev = ((bx - ax) * (py - ay) - (by - ay) * (px - ax)).abs() / chord.max(1e-9);
        assert!(dev > 5.0, "环向场上行走锚点应偏离首尾弦，实测偏离 {dev}");
        assert!(
            walk.iter()
                .all(|&(x, y)| (-200.0..=200.0).contains(&x) && (-200.0..=200.0).contains(&y)),
            "行走不应出 bbox"
        );
    }

    /// 平坦场（切向恒 None）下行走应退化为沿回退方向的直线、长度精确。
    #[test]
    fn iso_walk_flat_field_is_straight() {
        let walk = trace_iso_walk(
            |_, _| None,
            (0.0, 1.0),
            (0.0, 0.0),
            (0.0, 1.0),
            80.0,
            8,
            (-200.0, -200.0, 200.0, 200.0),
        );
        assert_eq!(walk.len(), 17);
        assert!((walk[0].0).abs() < 1e-9 && (walk[0].1 + 80.0).abs() < 1e-9);
        assert!((walk[16].0).abs() < 1e-9 && (walk[16].1 - 80.0).abs() < 1e-9);
        assert!(walk.iter().all(|&(x, _)| x.abs() < 1e-9));
    }

    /// 报告问题 #6：平坦回退方向的旋转正确（黄金角散布的前提）。
    #[test]
    fn rotate_dir_quarter_turns() {
        let (x, y) = rotate_dir((1.0, 0.0), std::f64::consts::FRAC_PI_2);
        assert!((x - 0.0).abs() < 1e-9 && (y - 1.0).abs() < 1e-9);
        let (x, y) = rotate_dir((0.0, 1.0), std::f64::consts::PI);
        assert!((x - 0.0).abs() < 1e-9 && (y + 1.0).abs() < 1e-9);
        let mut angs: Vec<f64> = (0..32)
            .map(|i| (i as f64 * 2.399_963_229_728_653_5) % (2.0 * std::f64::consts::PI))
            .collect();
        angs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut max_gap = 0.0f64;
        for w in angs.windows(2) {
            max_gap = max_gap.max(w[1] - w[0]);
        }
        max_gap = max_gap.max(angs[0] + 2.0 * std::f64::consts::PI - angs[31]);
        assert!(
            max_gap < std::f64::consts::PI,
            "黄金角 32 笔方向应散开，最大角隙 {max_gap}"
        );
    }

    /// `polyline_point_at` 按弧长插值：L 形折线 (0,0)-(10,0)-(10,10) 上，
    #[test]
    fn polyline_point_at_arc_length() {
        let walk = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        let (x, y) = polyline_point_at(&walk, 0.5);
        assert!(
            (x - 10.0).abs() < 1e-9 && y.abs() < 1e-9,
            "u=0.5 应为拐点，实测 ({x},{y})"
        );
        let (x, y) = polyline_point_at(&walk, 0.75);
        assert!(
            (x - 10.0).abs() < 1e-9 && (y - 5.0).abs() < 1e-9,
            "u=0.75 应为 (10,5)，实测 ({x},{y})"
        );
        let (x, y) = polyline_point_at(&walk, 0.0);
        assert!(x.abs() < 1e-9 && y.abs() < 1e-9);
        let (x, y) = polyline_point_at(&walk, 1.0);
        assert!((x - 10.0).abs() < 1e-9 && (y - 10.0).abs() < 1e-9);
    }
}
