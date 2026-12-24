// 可分离模糊 Compute Shader（支持 BoxBlur 与 GaussianBlur，水平/垂直两趟 ping-pong）
//
// `mode` 位定义：
// - bit 0 (`mode & 1u`): 0 = 水平趟 (H)，1 = 垂直趟 (V)
// - bit 1 (`mode & 2u`): 0 = BoxBlur (均匀权重 inv_window)，2 = GaussianBlur (读取 kernel[])
// 边缘策略：clamp-to-edge，与 CPU `box_blur` / `gaussian_blur` 精确一致。

struct SeparableBlurParams {
    width: u32,
    height: u32,
    radius: u32,
    mode: u32,
    inv_window: f32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<uniform> params: SeparableBlurParams;
@group(0) @binding(1) var<storage, read> src: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> dst: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> kernel: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= params.width || gid.y >= params.height {
        return;
    }

    let r = i32(params.radius);
    let is_vert = (params.mode & 1u) != 0u;
    let is_gaussian = (params.mode & 2u) != 0u;
    var acc = vec4<f32>(0.0, 0.0, 0.0, 0.0);

    if is_vert {
        let max_y = i32(params.height) - 1;
        let x = gid.x;
        let y = i32(gid.y);
        for (var k = -r; k <= r; k = k + 1) {
            let sy = u32(clamp(y + k, 0, max_y));
            let sample = src[sy * params.width + x];
            if is_gaussian {
                acc = acc + sample * kernel[u32(k + r)];
            } else {
                acc = acc + sample;
            }
        }
    } else {
        let max_x = i32(params.width) - 1;
        let x = i32(gid.x);
        let row_base = gid.y * params.width;
        for (var k = -r; k <= r; k = k + 1) {
            let sx = u32(clamp(x + k, 0, max_x));
            let sample = src[row_base + sx];
            if is_gaussian {
                acc = acc + sample * kernel[u32(k + r)];
            } else {
                acc = acc + sample;
            }
        }
    }

    if !is_gaussian {
        acc = acc * params.inv_window;
    }

    dst[gid.y * params.width + gid.x] = acc;
}
