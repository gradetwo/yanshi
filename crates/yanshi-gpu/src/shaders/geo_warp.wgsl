// 几何逆映射 + 镜头畸变/色差/暗角 + 16-tap Catmull-Rom 重采样 Compute Shader
// 覆盖 yanshi-render/src/filter_geometry.rs::merged_geo_warp（lens_correction + perspective_warp）

struct GeoWarpParams {
    width: u32,
    height: u32,
    has_hom: u32,
    _pad: u32,
    hom_0: vec4<f32>,  // a, b, c, d
    hom_1: vec4<f32>,  // e, f, g, h
    lens_0: vec4<f32>, // k1, k2, tca_r, tca_b
    lens_1: vec4<f32>, // v1, v2, scale, inv_scale
    frame: vec4<f32>,  // wf, hf, fox, foy
};

@group(0) @binding(0) var<uniform> params: GeoWarpParams;
@group(0) @binding(1) var<storage, read> src: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> dst: array<vec4<f32>>;

fn catmull_weights(t: f32) -> vec4<f32> {
    let t2 = t * t;
    let t3 = t2 * t;
    return vec4<f32>(
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    );
}

fn fetch_clamped(ix: i32, iy: i32) -> vec4<f32> {
    let cx = u32(clamp(ix, 0, i32(params.width) - 1));
    let cy = u32(clamp(iy, 0, i32(params.height) - 1));
    return src[cy * params.width + cx];
}

fn sample_catmull_rom_rgba(x: f32, y: f32) -> vec4<f32> {
    let xi = i32(floor(x));
    let yi = i32(floor(y));
    let wx = catmull_weights(x - f32(xi));
    let wy = catmull_weights(y - f32(yi));

    var row_vals: array<vec4<f32>, 4>;
    for (var j: i32 = 0; j < 4; j = j + 1) {
        let sy = yi + j - 1;
        let p0 = fetch_clamped(xi - 1, sy);
        let p1 = fetch_clamped(xi, sy);
        let p2 = fetch_clamped(xi + 1, sy);
        let p3 = fetch_clamped(xi + 2, sy);
        row_vals[j] = p0 * wx.x + p1 * wx.y + p2 * wx.z + p3 * wx.w;
    }

    let v = row_vals[0] * wy.x + row_vals[1] * wy.y + row_vals[2] * wy.z + row_vals[3] * wy.w;

    // 2×2 内圈钳制，防止 Catmull-Rom 过冲振铃
    let p11 = fetch_clamped(xi, yi);
    let p12 = fetch_clamped(xi + 1, yi);
    let p21 = fetch_clamped(xi, yi + 1);
    let p22 = fetch_clamped(xi + 1, yi + 1);
    let lo = min(min(p11, p12), min(p21, p22));
    let hi = max(max(p11, p12), max(p21, p22));
    let clamped = clamp(v, lo, hi);

    return vec4<f32>(
        max(clamped.x, 0.0),
        max(clamped.y, 0.0),
        max(clamped.z, 0.0),
        clamp(clamped.w, 0.0, 1.0),
    );
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = gid.x;
    let y = gid.y;
    if (x >= params.width || y >= params.height) {
        return;
    }

    let wf = params.frame.x;
    let hf = params.frame.y;
    let fox = params.frame.z;
    let foy = params.frame.w;
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let rmax = max(sqrt(cx * cx + cy * cy), 1e-9);
    let inv_rmax = 1.0 / rmax;

    let scale = params.lens_1.z;
    let inv_scale = params.lens_1.w;
    let unit_scale = (scale == 1.0);

    let dx = fox + f32(x);
    let dy = foy + f32(y);

    var px_s: f32;
    var py_s: f32;
    if (params.has_hom != 0u) {
        let u = select(0.5 + (dx / wf - 0.5) * inv_scale, dx / wf, unit_scale);
        let v_coord = select(0.5 + (dy / hf - 0.5) * inv_scale, dy / hf, unit_scale);
        let den = params.hom_1.z * u + params.hom_1.w * v_coord + 1.0;
        if (abs(den) < 1e-9) {
            px_s = u;
            py_s = v_coord;
        } else {
            px_s = (params.hom_0.x * u + params.hom_0.y * v_coord + params.hom_0.z) / den;
            py_s = (params.hom_0.w * u + params.hom_1.x * v_coord + params.hom_1.y) / den;
        }
    } else {
        if (unit_scale) {
            px_s = dx;
            py_s = dy;
        } else {
            px_s = cx + (dx - cx) * inv_scale;
            py_s = cy + (dy - cy) * inv_scale;
        }
    }

    let nx = (px_s - cx) * inv_rmax;
    let ny = (py_s - cy) * inv_rmax;
    let r2 = nx * nx + ny * ny;

    let k1 = params.lens_0.x;
    let k2 = params.lens_0.y;
    var gx = px_s;
    var gy = py_s;
    if (k1 != 0.0 || k2 != 0.0) {
        let fac = 1.0 + (k1 + k2 * r2) * r2;
        gx = cx + (nx * fac) * rmax;
        gy = cy + (ny * fac) * rmax;
    }

    let max_x = f32(params.width - 1u);
    let max_y = f32(params.height - 1u);
    let lx = gx - fox;
    let ly = gy - foy;
    let out_idx = y * params.width + x;

    if (lx < 0.0 || ly < 0.0 || lx > max_x || ly > max_y) {
        dst[out_idx] = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        return;
    }

    let base = sample_catmull_rom_rgba(lx, ly);

    let tca_r = params.lens_0.z;
    var r_val = base.x;
    if (tca_r != 1.0) {
        let sx = cx + (gx - cx) * tca_r - fox;
        let sy = cy + (gy - cy) * tca_r - foy;
        if (sx >= 0.0 && sy >= 0.0 && sx <= max_x && sy <= max_y) {
            r_val = sample_catmull_rom_rgba(sx, sy).x;
        } else {
            r_val = 0.0;
        }
    }

    let tca_b = params.lens_0.w;
    var b_val = base.z;
    if (tca_b != 1.0) {
        let sx = cx + (gx - cx) * tca_b - fox;
        let sy = cy + (gy - cy) * tca_b - foy;
        if (sx >= 0.0 && sy >= 0.0 && sx <= max_x && sy <= max_y) {
            b_val = sample_catmull_rom_rgba(sx, sy).z;
        } else {
            b_val = 0.0;
        }
    }

    let v1 = params.lens_1.x;
    let v2 = params.lens_1.y;
    if (v1 != 0.0 || v2 != 0.0) {
        let gain = 1.0 / (1.0 + (v1 + v2 * r2) * r2);
        dst[out_idx] = vec4<f32>(
            max(r_val * gain, 0.0),
            max(base.y * gain, 0.0),
            max(b_val * gain, 0.0),
            base.w,
        );
    } else {
        dst[out_idx] = vec4<f32>(
            max(r_val, 0.0),
            max(base.y, 0.0),
            max(b_val, 0.0),
            base.w,
        );
    }
}
