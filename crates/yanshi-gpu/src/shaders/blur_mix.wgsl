// 模糊复合滤镜混合 Compute Shader（锐化 Sharpen / 高通 HighPass / 辉光提取与叠加 Glow）
// 配合 `separable_blur.wgsl` 在单次显存提交内完成复合空间滤镜，零中间回读。
// op_kind:
//   0 = SharpenMix    (p0 = amount): dst = clamp(a + amount * (a - b), 0, max(a.w, 0)), alpha = a.w
//   1 = HighPassBlend:               dst = clamp(0.5 + (a_straight - b_straight), 0, 1) * a.w
//   2 = GlowExtract   (p0 = threshold): dst = (a.w > 0 && luma(a) > threshold * a.w) ? a : 0
//   3 = GlowAddBloom  (p0 = intensity): sum = a + b * intensity; alpha = clamp(sum.w, 0, 1); dst = clamp(sum, 0, alpha)

struct BlurMixUniforms {
    pixel_count: u32,
    op_kind: u32,
    _pad0: u32,
    _pad1: u32,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
};

@group(0) @binding(0) var<uniform> u: BlurMixUniforms;
@group(0) @binding(1) var<storage, read> src_a: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> src_b: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> dst: array<vec4<f32>>;

@compute @workgroup_size(256, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if idx >= u.pixel_count {
        return;
    }
    let a = src_a[idx];
    let b = src_b[idx];

    if u.op_kind == 0u {
        // SharpenMix
        let max_c = max(a.w, 0.0);
        let amt = u.p0;
        let r = clamp(a.x + amt * (a.x - b.x), 0.0, max_c);
        let g = clamp(a.y + amt * (a.y - b.y), 0.0, max_c);
        let bl = clamp(a.z + amt * (a.z - b.z), 0.0, max_c);
        dst[idx] = vec4<f32>(r, g, bl, a.w);
    } else if u.op_kind == 1u {
        // HighPassBlend
        let alpha = a.w;
        if alpha <= 0.0 {
            dst[idx] = a;
            return;
        }
        let low_a = b.w;
        if alpha == 1.0 && low_a == 1.0 {
            dst[idx] = vec4<f32>(
                clamp(0.5 + (a.x - b.x), 0.0, 1.0),
                clamp(0.5 + (a.y - b.y), 0.0, 1.0),
                clamp(0.5 + (a.z - b.z), 0.0, 1.0),
                1.0,
            );
        } else {
            let inv_a = 1.0 / alpha;
            let inv_la = 1.0 / max(low_a, 1e-6);
            dst[idx] = vec4<f32>(
                clamp(0.5 + (a.x * inv_a - b.x * inv_la), 0.0, 1.0) * alpha,
                clamp(0.5 + (a.y * inv_a - b.y * inv_la), 0.0, 1.0) * alpha,
                clamp(0.5 + (a.z * inv_a - b.z * inv_la), 0.0, 1.0) * alpha,
                alpha,
            );
        }
    } else if u.op_kind == 2u {
        // GlowExtract
        let luma = 0.2126 * a.x + 0.7152 * a.y + 0.0722 * a.z;
        if a.w > 0.0 && luma > u.p0 * a.w {
            dst[idx] = a;
        } else {
            dst[idx] = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        }
    } else if u.op_kind == 3u {
        // GlowAddBloom
        let sum = a + b * u.p0;
        let alpha = clamp(sum.w, 0.0, 1.0);
        dst[idx] = vec4<f32>(
            clamp(sum.x, 0.0, alpha),
            clamp(sum.y, 0.0, alpha),
            clamp(sum.z, 0.0, alpha),
            alpha,
        );
    }
}
