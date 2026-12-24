// 浮雕定向光照（relief / relief_with_height_source）单 pass WebGPU Compute Shader
// 对应 CPU 实现 `yanshi-render/src/filter_dispatch.rs::relief_with_height_source`
// 高度图按需就地提取（Luma 或 Alpha），零中间高度缓冲分配。

struct ReliefUniforms {
    width: u32,
    height: u32,
    is_alpha_height: u32,
    _pad0: u32,
    half_gain: f32,
    lx: f32,
    ly: f32,
    strength: f32,
};

@group(0) @binding(0) var<uniform> u: ReliefUniforms;
@group(0) @binding(1) var<storage, read> src: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> dst: array<vec4<f32>>;

fn pixel_height(p: vec4<f32>) -> f32 {
    if p.w <= 0.0 {
        return -1.0;
    }
    if u.is_alpha_height != 0u {
        return clamp(p.w, 0.0, 1.0);
    }
    return clamp((p.x + p.y + p.z) * (1.0 / 3.0), 0.0, 1.0);
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= u.width || gid.y >= u.height {
        return;
    }
    let idx = gid.y * u.width + gid.x;
    let p = src[idx];
    if gid.x == 0u || gid.x + 1u >= u.width || gid.y == 0u || gid.y + 1u >= u.height {
        dst[idx] = p;
        return;
    }
    let h_here = pixel_height(p);
    if h_here < 0.0 {
        dst[idx] = p;
        return;
    }
    let hl_raw = pixel_height(src[idx - 1u]);
    let hr_raw = pixel_height(src[idx + 1u]);
    let hu_raw = pixel_height(src[idx - u.width]);
    let hd_raw = pixel_height(src[idx + u.width]);

    let hl = select(h_here, hl_raw, hl_raw >= 0.0);
    let hr = select(h_here, hr_raw, hr_raw >= 0.0);
    let hu = select(h_here, hu_raw, hu_raw >= 0.0);
    let hd = select(h_here, hd_raw, hd_raw >= 0.0);

    let nx = -(hr - hl) * u.half_gain;
    let ny = -(hd - hu) * u.half_gain;
    let inv_norm = 1.0 / sqrt(nx * nx + ny * ny + 1.0);
    let tilt = (nx * u.lx + ny * u.ly) * inv_norm;
    let factor = clamp(1.0 + u.strength * tilt, 0.0, 4.0);
    dst[idx] = vec4<f32>(
        clamp(p.x * factor, 0.0, 1.0),
        clamp(p.y * factor, 0.0, 1.0),
        clamp(p.z * factor, 0.0, 1.0),
        p.w,
    );
}
