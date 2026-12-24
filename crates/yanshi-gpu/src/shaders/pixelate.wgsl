// 像素化 / 马赛克就地 Compute Shader（每块 1 个 8×8 工作组，共享内存归约求块均值，支持半透明 opacity）
// 供 `SpatialBlurGpu::apply_filter_chain` 在显存内零回读直连执行。

struct PixelateUniforms {
    width: u32,
    height: u32,
    block_size: u32,
    opacity: f32,
};

@group(0) @binding(0) var<uniform> u: PixelateUniforms;
@group(0) @binding(1) var<storage, read_write> pixels: array<vec4<f32>>;

var<workgroup> smem: array<vec4<f32>, 64>;

@compute @workgroup_size(8, 8, 1)
fn main(
    @builtin(workgroup_id) wid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(local_invocation_index) lidx: u32,
) {
    let bx = wid.x * u.block_size;
    let by = wid.y * u.block_size;
    if bx >= u.width || by >= u.height {
        return;
    }
    let x_end = min(bx + u.block_size, u.width);
    let y_end = min(by + u.block_size, u.height);
    let cols = x_end - bx;
    let rows = y_end - by;

    var acc = vec4<f32>(0.0);
    var ly = lid.y;
    while ly < rows {
        let row_base = (by + ly) * u.width + bx;
        var lx = lid.x;
        while lx < cols {
            acc = acc + pixels[row_base + lx];
            lx = lx + 8u;
        }
        ly = ly + 8u;
    }
    smem[lidx] = acc;
    workgroupBarrier();

    // 64 线程共享内存树形归约
    if lidx < 32u { smem[lidx] = smem[lidx] + smem[lidx + 32u]; }
    workgroupBarrier();
    if lidx < 16u { smem[lidx] = smem[lidx] + smem[lidx + 16u]; }
    workgroupBarrier();
    if lidx < 8u { smem[lidx] = smem[lidx] + smem[lidx + 8u]; }
    workgroupBarrier();
    if lidx < 4u { smem[lidx] = smem[lidx] + smem[lidx + 4u]; }
    workgroupBarrier();
    if lidx < 2u { smem[lidx] = smem[lidx] + smem[lidx + 2u]; }
    workgroupBarrier();
    if lidx == 0u {
        let inv = 1.0 / f32(cols * rows);
        smem[0] = (smem[0] + smem[1]) * inv;
    }
    workgroupBarrier();

    let avg = smem[0];
    ly = lid.y;
    while ly < rows {
        let row_base = (by + ly) * u.width + bx;
        var lx = lid.x;
        while lx < cols {
            let p_idx = row_base + lx;
            if u.opacity < 1.0 {
                let p = pixels[p_idx];
                pixels[p_idx] = p + (avg - p) * u.opacity;
            } else {
                pixels[p_idx] = avg;
            }
            lx = lx + 8u;
        }
        ly = ly + 8u;
    }
}
