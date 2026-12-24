// 动感模糊 Compute Shader（预乘线性 RGBA f32，与 yanshi-render/src/filter.rs::motion_blur 严格对齐）

struct MotionBlurParams {
    width: u32,
    height: u32,
    samples: u32,
    _pad: u32,
    distance: f32,
    dx: f32,
    dy: f32,
    scale: f32,
};

@group(0) @binding(0) var<uniform> params: MotionBlurParams;
@group(0) @binding(1) var<storage, read> src: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> dst: array<vec4<f32>>;

fn rust_round_clamp_u32(v: f32, max_v: f32) -> u32 {
    let r = select(ceil(v - 0.5), floor(v + 0.5), v >= 0.0);
    return u32(clamp(r, 0.0, max_v));
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = gid.x;
    let y = gid.y;
    if (x >= params.width || y >= params.height) {
        return;
    }

    let max_x = f32(params.width - 1u);
    let max_y = f32(params.height - 1u);
    let fx = f32(x);
    let fy = f32(y);
    let inv_denom = 1.0 / f32(params.samples - 1u);

    var acc = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    for (var i: u32 = 0u; i < params.samples; i = i + 1u) {
        let t = (f32(i) * inv_denom - 0.5) * params.distance;
        let ox = params.dx * t;
        let oy = params.dy * t;
        let sx = rust_round_clamp_u32(fx + ox, max_x);
        let sy = rust_round_clamp_u32(fy + oy, max_y);
        acc = acc + src[sy * params.width + sx];
    }

    dst[y * params.width + x] = acc * params.scale;
}
