// 3D Color LUT 三线性插值 Compute Shader（预乘线性 RGBA f32，与 yanshi-render/src/simd_color_adjust.rs 严格对齐）

struct LutParams {
    pixel_count: u32,
    lut_size: u32,
    y_stride: u32,
    z_stride: u32,
};

@group(0) @binding(0) var<uniform> params: LutParams;
@group(0) @binding(1) var<storage, read> lut_table: array<f32>;
@group(0) @binding(2) var<storage, read_write> pixels: array<vec4<f32>>;

fn trilerp_channel(
    i000: u32,
    i100: u32,
    i010: u32,
    i110: u32,
    i001: u32,
    i101: u32,
    i011: u32,
    i111: u32,
    c: u32,
    fr: f32,
    fg: f32,
    fb: f32,
) -> f32 {
    let v000 = lut_table[i000 + c];
    let v100 = lut_table[i100 + c];
    let v010 = lut_table[i010 + c];
    let v110 = lut_table[i110 + c];
    let v001 = lut_table[i001 + c];
    let v101 = lut_table[i101 + c];
    let v011 = lut_table[i011 + c];
    let v111 = lut_table[i111 + c];
    let c00 = v000 + (v100 - v000) * fr;
    let c10 = v010 + (v110 - v010) * fr;
    let c01 = v001 + (v101 - v001) * fr;
    let c11 = v011 + (v111 - v011) * fr;
    let c0 = c00 + (c10 - c00) * fg;
    let c1 = c01 + (c11 - c01) * fg;
    return clamp(c0 + (c1 - c0) * fb, 0.0, 1.0);
}

@compute @workgroup_size(256, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if (idx >= params.pixel_count) {
        return;
    }
    let p = pixels[idx];
    let alpha = p.w;
    if (alpha <= 0.0) {
        return;
    }

    var col = p.xyz;
    if (alpha != 1.0) {
        let inv_a = 1.0 / alpha;
        col = col * inv_a;
    }

    let scale = f32(params.lut_size - 1u);
    let max_lo = params.lut_size - 2u;
    let pr = clamp(col.x, 0.0, 1.0) * scale;
    let pg = clamp(col.y, 0.0, 1.0) * scale;
    let pb = clamp(col.z, 0.0, 1.0) * scale;

    let r0 = min(u32(pr), max_lo);
    let g0 = min(u32(pg), max_lo);
    let b0 = min(u32(pb), max_lo);

    let fr = pr - f32(r0);
    let fg = pg - f32(g0);
    let fb = pb - f32(b0);

    let i000 = b0 * params.z_stride + g0 * params.y_stride + r0 * 3u;
    let i100 = i000 + 3u;
    let i010 = i000 + params.y_stride;
    let i110 = i010 + 3u;
    let i001 = i000 + params.z_stride;
    let i101 = i001 + 3u;
    let i011 = i001 + params.y_stride;
    let i111 = i011 + 3u;

    let out_r = trilerp_channel(i000, i100, i010, i110, i001, i101, i011, i111, 0u, fr, fg, fb);
    let out_g = trilerp_channel(i000, i100, i010, i110, i001, i101, i011, i111, 1u, fr, fg, fb);
    let out_b = trilerp_channel(i000, i100, i010, i110, i001, i101, i011, i111, 2u, fr, fg, fb);

    if (alpha == 1.0) {
        pixels[idx] = vec4<f32>(out_r, out_g, out_b, alpha);
    } else {
        pixels[idx] = vec4<f32>(out_r * alpha, out_g * alpha, out_b * alpha, alpha);
    }
}
