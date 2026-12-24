// 可分离模糊 Compute Shader（支持 BoxBlur 与 GaussianBlur，水平/垂直两趟 ping-pong）
//
// 提供三个入口：
// - `main` (`16×16`)：通用路径，支持任意半径（`radius > 32` 时使用）
// - `main_h_tiled` (`256×1`)：水平趟 Workgroup Shared Memory 分块缓存（`radius <= 32`，5 KB 共享内存）
// - `main_v_tiled` (`8×32`)：垂直趟 Workgroup Shared Memory 分块缓存（`radius <= 32`，12 KB 共享内存，8 路合并访存）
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

// 水平趟共享内存分块：256 像素主体 + 左右各 32 像素 halo = 320 vec4<f32> (5,120 B)
var<workgroup> tile_h: array<vec4<f32>, 320>;

@compute @workgroup_size(256, 1, 1)
fn main_h_tiled(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let y = wgid.y;
    let max_x = i32(params.width) - 1;
    let safe_y = min(y, params.height - 1u);
    let row_base = safe_y * params.width;
    let base_x = i32(wgid.x * 256u);
    let lx = lid.x;

    // 协作加载主体 [0..256)
    let cx = u32(clamp(base_x + i32(lx), 0, max_x));
    tile_h[lx + 32u] = src[row_base + cx];

    // 协作加载左 halo [-32..0)
    if lx < 32u {
        let hx = u32(clamp(base_x + i32(lx) - 32, 0, max_x));
        tile_h[lx] = src[row_base + hx];
    }
    // 协作加载右 halo [256..288)
    if lx >= 224u {
        let rx_local = lx - 224u;
        let hx = u32(clamp(base_x + 256 + i32(rx_local), 0, max_x));
        tile_h[288u + rx_local] = src[row_base + hx];
    }

    workgroupBarrier();

    let gx = wgid.x * 256u + lx;
    if gx >= params.width || y >= params.height {
        return;
    }

    let r = i32(params.radius);
    let is_gaussian = (params.mode & 2u) != 0u;
    let center = i32(lx) + 32;
    var acc = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    for (var k = -r; k <= r; k = k + 1) {
        let sample = tile_h[u32(center + k)];
        if is_gaussian {
            acc = acc + sample * kernel[u32(k + r)];
        } else {
            acc = acc + sample;
        }
    }
    if !is_gaussian {
        acc = acc * params.inv_window;
    }
    dst[y * params.width + gx] = acc;
}

// 垂直趟共享内存分块：8 列 × (32 像素主体 + 上下各 32 像素 halo = 96 行) = 768 vec4<f32> (12,288 B)
var<workgroup> tile_v: array<vec4<f32>, 768>;

@compute @workgroup_size(8, 32, 1)
fn main_v_tiled(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let gx = wgid.x * 8u + lid.x;
    let safe_x = min(gx, params.width - 1u);
    let max_y = i32(params.height) - 1;
    let base_y = i32(wgid.y * 32u);
    let lx = lid.x;
    let ly = lid.y;

    // 每个线程加载 3 个垂直位置：上 halo、主体、下 halo（零分支发散、8 路连续合并读）
    let y0 = u32(clamp(base_y + i32(ly) - 32, 0, max_y));
    let y1 = u32(clamp(base_y + i32(ly), 0, max_y));
    let y2 = u32(clamp(base_y + i32(ly) + 32, 0, max_y));
    tile_v[ly * 8u + lx] = src[y0 * params.width + safe_x];
    tile_v[(ly + 32u) * 8u + lx] = src[y1 * params.width + safe_x];
    tile_v[(ly + 64u) * 8u + lx] = src[y2 * params.width + safe_x];

    workgroupBarrier();

    let gy = wgid.y * 32u + ly;
    if gx >= params.width || gy >= params.height {
        return;
    }

    let r = i32(params.radius);
    let is_gaussian = (params.mode & 2u) != 0u;
    let center_row = i32(ly) + 32;
    var acc = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    for (var k = -r; k <= r; k = k + 1) {
        let sample = tile_v[u32(center_row + k) * 8u + lx];
        if is_gaussian {
            acc = acc + sample * kernel[u32(k + r)];
        } else {
            acc = acc + sample;
        }
    }
    if !is_gaussian {
        acc = acc * params.inv_window;
    }
    dst[gy * params.width + gx] = acc;
}
