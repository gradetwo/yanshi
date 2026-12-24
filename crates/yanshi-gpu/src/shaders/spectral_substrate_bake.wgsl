// 宣纸纤维张量与微高度场批量烘焙 Compute Shader（64x64 瓦片，@workgroup_size(8, 8, 1)）
// 输出每像素 1 个打包 u32：d_xx_u8 | (d_yy_u8 << 8) | (d_xy_i8_as_u8 << 16) | (height_u8 << 24)

struct BakeParams {
    dx_mm: f32,
    screen_pitch_mm: f32,
    anisotropy_ratio: f32,
    is_silk_weave: u32,
    tile_count: u32,
    fiber_count: u32,
    _pad0: u32,
    _pad1: u32,
};

struct TileOrigin {
    tx: i32,
    ty: i32,
    fiber_start: u32,
    fiber_len: u32,
};

struct FiberGpu {
    fx: f32,
    fy: f32,
    tx_f: f32,
    ty_f: f32,
    inv_half_len: f32,
    bend: f32,
    cutoff: f32,
    inv_var: f32,
    w_xx: f32,
    w_yy: f32,
    w_xy: f32,
    norm_str: f32,
};

@group(0) @binding(0) var<uniform> params: BakeParams;
@group(0) @binding(1) var<storage, read> tile_origins: array<TileOrigin>;
@group(0) @binding(2) var<storage, read> fibers: array<FiberGpu>;
@group(0) @binding(3) var<storage, read_write> out_packed: array<u32>;

const PI: f32 = 3.141592653589793;
const D_DIAG_MIN: f32 = 0.2;
const D_DIAG_MAX: f32 = 4.0;
const D_XY_MAX: f32 = 1.5;

fn smoothstep_desc(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn pack_substrate(d_xx: f32, d_yy: f32, d_xy: f32, h: f32) -> u32 {
    let inv_diag_span = 255.0 / (D_DIAG_MAX - D_DIAG_MIN);
    let inv_xy_max = 127.0 / D_XY_MAX;
    let xx_u = u32(clamp((d_xx - D_DIAG_MIN) * inv_diag_span + 0.5, 0.0, 255.0));
    let yy_u = u32(clamp((d_yy - D_DIAG_MIN) * inv_diag_span + 0.5, 0.0, 255.0));
    let xy_i = i32(clamp(round(d_xy * inv_xy_max), -127.0, 127.0));
    let xy_u = u32(xy_i & 255);
    let h_u = u32(clamp(h * 255.0 + 0.5, 0.0, 255.0));
    return xx_u | (yy_u << 8u) | (xy_u << 16u) | (h_u << 24u);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let lx = gid.x;
    let ly = gid.y;
    let tile_idx = gid.z;
    if (lx >= 64u || ly >= 64u || tile_idx >= params.tile_count) {
        return;
    }

    let orig = tile_origins[tile_idx];
    let px = orig.tx * 64 + i32(lx);
    let py = orig.ty * 64 + i32(ly);
    let x_mm = (f32(px) + 0.5) * params.dx_mm;
    let y_mm = (f32(py) + 0.5) * params.dx_mm;
    let out_idx = tile_idx * 4096u + ly * 64u + lx;

    if (params.is_silk_weave != 0u) {
        let pitch = max(params.screen_pitch_mm, 0.08);
        let inv_pitch_pi = PI / pitch;
        let chi = 0.45 * params.anisotropy_ratio;
        let cx = cos(x_mm * inv_pitch_pi);
        let cy = cos(y_mm * inv_pitch_pi);
        let weft = cx * cx;
        let warp = cy * cy;
        let d_xx = clamp(0.55 + chi * warp, D_DIAG_MIN, D_DIAG_MAX);
        let d_yy = clamp(0.55 + chi * weft, D_DIAG_MIN, D_DIAG_MAX);
        let h = clamp(0.28 + 0.36 * warp + 0.36 * weft, 0.0, 1.0);
        out_packed[out_idx] = pack_substrate(d_xx, d_yy, 0.0, h);
        return;
    }

    var d_xx_acc: f32 = 0.0;
    var d_yy_acc: f32 = 0.0;
    var d_xy_acc: f32 = 0.0;
    var fiber_sum_acc: f32 = 0.0;

    let f_end = orig.fiber_start + orig.fiber_len;
    for (var fi: u32 = orig.fiber_start; fi < f_end; fi = fi + 1u) {
        let f = fibers[fi];
        let rx = x_mm - f.fx;
        let ry = y_mm - f.fy;
        let along = rx * f.tx_f + ry * f.ty_f;
        let xi = along * f.inv_half_len;
        let xi_abs = abs(xi);
        if (xi_abs < 1.0) {
            let base_perp = -rx * f.ty_f + ry * f.tx_f;
            let perp = base_perp - f.bend * (1.0 - xi * xi);
            if (abs(perp) <= f.cutoff) {
                let arg = perp * perp * f.inv_var;
                let g = select(0.0, exp(-arg), arg < 10.0);
                let end_fade = select(smoothstep_desc(1.0, 0.75, xi_abs), 1.0, xi_abs <= 0.75);
                let a = g * end_fade;
                d_xx_acc += f.w_xx * a;
                d_yy_acc += f.w_yy * a;
                d_xy_acc += f.w_xy * a;
                fiber_sum_acc += f.norm_str * a;
            }
        }
    }

    let inv_lian_pi = PI / max(params.screen_pitch_mm, 0.2);
    let chi_lian = 0.14 * min(params.anisotropy_ratio, 2.5);
    let lian_c = cos(y_mm * inv_lian_pi);
    let lian_wave = lian_c * lian_c;
    let base_dxx = 0.78 + chi_lian * lian_wave;
    let base_h = 0.34 + 0.14 * lian_wave;

    let d_xx = clamp(base_dxx + d_xx_acc, D_DIAG_MIN, D_DIAG_MAX);
    let d_yy = clamp(0.78 + d_yy_acc, D_DIAG_MIN, D_DIAG_MAX);
    let xy_lim = min(0.85 * sqrt(d_xx * d_yy), D_XY_MAX);
    let d_xy = clamp(d_xy_acc, -xy_lim, xy_lim);
    let h = clamp(base_h + 0.52 * (1.0 - exp(-min(0.9 * fiber_sum_acc, 10.0))), 0.0, 1.0);

    out_packed[out_idx] = pack_substrate(d_xx, d_yy, d_xy, h);
}
