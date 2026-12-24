// 3×3 Sobel 边缘检测 Compute Shader（预乘线性 RGBA f32，与 yanshi-render/src/filter.rs::edge_detect 严格对齐）

struct EdgeDetectParams {
    width: u32,
    height: u32,
    strength: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> params: EdgeDetectParams;
@group(0) @binding(1) var<storage, read> src: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> dst: array<vec4<f32>>;

fn sample_luma(ix: i32, iy: i32) -> f32 {
    let cx = u32(clamp(ix, 0, i32(params.width) - 1));
    let cy = u32(clamp(iy, 0, i32(params.height) - 1));
    let p = src[cy * params.width + cx];
    let a = p.w;
    if (a == 1.0) {
        return 0.2126 * p.x + 0.7152 * p.y + 0.0722 * p.z;
    } else if (a > 0.0) {
        return (0.2126 * p.x + 0.7152 * p.y + 0.0722 * p.z) / a;
    }
    return 0.0;
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = gid.x;
    let y = gid.y;
    if (x >= params.width || y >= params.height) {
        return;
    }

    let ix = i32(x);
    let iy = i32(y);

    let tl = sample_luma(ix - 1, iy - 1);
    let tc = sample_luma(ix, iy - 1);
    let tr = sample_luma(ix + 1, iy - 1);
    let ml = sample_luma(ix - 1, iy);
    let mr = sample_luma(ix + 1, iy);
    let bl = sample_luma(ix - 1, iy + 1);
    let bc = sample_luma(ix, iy + 1);
    let br = sample_luma(ix + 1, iy + 1);

    let gx = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
    let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;

    let idx = y * params.width + x;
    let a = src[idx].w;
    let v = clamp(sqrt(gx * gx + gy * gy) * params.strength, 0.0, 1.0) * a;
    dst[idx] = vec4<f32>(v, v, v, a);
}
