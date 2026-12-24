// 暗角（vignette）单 pass WebGPU Compute Shader
// 对应 CPU 实现 `yanshi-render/src/filter.rs::vignette` 与 `simd_color_adjust.rs::vignette_span_row_scalar`

struct VignetteUniforms {
    width: u32,
    height: u32,
    _pad0: u32,
    _pad1: u32,
    origin_minus_cx: f32,
    origin_minus_cy: f32,
    inv_max: f32,
    radius: f32,
    radius_sq: f32,
    inv_soft: f32,
    strength: f32,
    _pad2: f32,
};

@group(0) @binding(0) var<uniform> u: VignetteUniforms;
@group(0) @binding(1) var<storage, read> src: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> dst: array<vec4<f32>>;

fn srgb_encode_ch(x: f32) -> f32 {
    let c = clamp(x, 0.0, 1.0);
    if c <= 0.0031308 {
        return 12.92 * c;
    }
    return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

fn srgb_decode_ch(x: f32) -> f32 {
    let c = clamp(x, 0.0, 1.0);
    if c <= 0.04045 {
        return c * (1.0 / 12.92);
    }
    return pow((c + 0.055) * (1.0 / 1.055), 2.4);
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= u.width || gid.y >= u.height {
        return;
    }
    let idx = gid.y * u.width + gid.x;
    let p = src[idx];
    let alpha = p.w;
    if alpha <= 0.0 {
        dst[idx] = p;
        return;
    }
    let nx = (u.origin_minus_cx + f32(gid.x)) * u.inv_max;
    let ny = (u.origin_minus_cy + f32(gid.y)) * u.inv_max;
    let d2 = nx * nx + ny * ny;
    if d2 <= u.radius_sq {
        dst[idx] = p;
        return;
    }
    let t = clamp((sqrt(d2) - u.radius) * u.inv_soft, 0.0, 1.0);
    let falloff = 1.0 - u.strength * (t * t * (3.0 - 2.0 * t));
    if falloff == 1.0 {
        dst[idx] = p;
        return;
    }
    let inv_a = select(1.0 / alpha, 1.0, alpha == 1.0);
    let sr = srgb_encode_ch(p.x * inv_a) * falloff;
    let sg = srgb_encode_ch(p.y * inv_a) * falloff;
    let sb = srgb_encode_ch(p.z * inv_a) * falloff;
    let or = srgb_decode_ch(sr);
    let og = srgb_decode_ch(sg);
    let ob = srgb_decode_ch(sb);
    if alpha == 1.0 {
        dst[idx] = vec4<f32>(or, og, ob, alpha);
    } else {
        dst[idx] = vec4<f32>(or * alpha, og * alpha, ob * alpha, alpha);
    }
}
