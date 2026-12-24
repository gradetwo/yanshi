// 径向缩放模糊 Compute Shader（预乘线性 RGBA f32，与 yanshi-render/src/simd_filters.rs::radial_blur_row 严格对齐）

struct RadialBlurParams {
    width: u32,
    height: u32,
    samples: u32,
    _pad: u32,
    cx: f32,
    cy: f32,
    step_t: f32,
    inv_n: f32,
};

@group(0) @binding(0) var<uniform> params: RadialBlurParams;
@group(0) @binding(1) var<storage, read> src: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> dst: array<vec4<f32>>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = gid.x;
    let y = gid.y;
    if (x >= params.width || y >= params.height) {
        return;
    }

    let max_x_hi = f32(params.width - 1u) + 0.5;
    let max_y_hi = f32(params.height - 1u) + 0.5;
    let fx = f32(x);
    let fy = f32(y);

    var sx_f = fx + 0.5;
    var sy_f = fy + 0.5;
    let dx_step = (fx - params.cx) * params.step_t;
    let dy_step = (fy - params.cy) * params.step_t;

    var acc = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    for (var i: u32 = 0u; i < params.samples; i = i + 1u) {
        let sx = u32(clamp(sx_f, 0.0, max_x_hi));
        let sy = u32(clamp(sy_f, 0.0, max_y_hi));
        acc = acc + src[sy * params.width + sx];
        sx_f = sx_f - dx_step;
        sy_f = sy_f - dy_step;
    }

    dst[y * params.width + x] = acc * params.inv_n;
}
