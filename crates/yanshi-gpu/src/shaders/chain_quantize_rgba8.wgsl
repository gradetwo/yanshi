// 显存滤镜链尾融合 RGBA8 sRGB 量化着色器（将回读带宽从 16 B/px 压缩至 4 B/px，4× 缩减）
// 支持可选线性背景合成（has_bg = 1 时按 premultiplied over 合成 bg），输出打包 u32 (R|G<<8|B<<16|A<<24)。

struct QuantizeParams {
    pixel_count: u32,
    has_bg: u32,
    _pad0: u32,
    _pad1: u32,
    bg: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: QuantizeParams;
@group(0) @binding(1) var<storage, read> src: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;

fn srgb_encode_byte(v: f32) -> u32 {
    let c = clamp(v, 0.0, 1.0);
    var enc: f32;
    if c <= 0.0031308 {
        enc = 12.92 * c;
    } else {
        enc = 1.055 * pow(c, 1.0 / 2.4) - 0.055;
    }
    return u32(clamp(floor(enc * 255.0 + 0.5), 0.0, 255.0));
}

@compute @workgroup_size(256, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= params.pixel_count {
        return;
    }
    var c = src[i];
    if params.has_bg != 0u {
        let one_minus_a = 1.0 - c.w;
        c = vec4<f32>(
            c.x + params.bg.x * one_minus_a,
            c.y + params.bg.y * one_minus_a,
            c.z + params.bg.z * one_minus_a,
            c.w + params.bg.w * one_minus_a,
        );
    }
    let a = clamp(c.w, 0.0, 1.0);
    if a <= 0.0 {
        dst[i] = 0u;
        return;
    }
    let inv_a = select(1.0 / a, 1.0, a == 1.0);
    let r = srgb_encode_byte(c.x * inv_a);
    let g = srgb_encode_byte(c.y * inv_a);
    let b = srgb_encode_byte(c.z * inv_a);
    let al = u32(clamp(floor(a * 255.0 + 0.5), 0.0, 255.0));
    dst[i] = r | (g << 8u) | (b << 16u) | (al << 24u);
}
