// 多向量色彩分级就地 Compute Shader（通道混合/三原色校准 / 色彩平衡 / 分离色调，支持半透明 opacity）
// 供 `SpatialBlurGpu::apply_filter_chain` 在显存内零回读直连执行。
// op_kind:
//   0 = ChannelMixer / CalibratePrimaries: v0=(m00,m01,m02,c0), v1=(m10,m11,m12,c1), v2=(m20,m21,m22,c2)
//   1 = ColorBalance: v0=(sr,sg,sb,0), v1=(mr,mg,mb,0), v2=(hr,hg,hb,0)
//   2 = SplitToning:  v0=(sr,sg,sb,lo), v1=(hr,hg,hb,0)

struct ColorGradeUniforms {
    pixel_count: u32,
    op_kind: u32,
    flags: u32,
    opacity: f32,
    v0: vec4<f32>,
    v1: vec4<f32>,
    v2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: ColorGradeUniforms;
@group(0) @binding(1) var<storage, read_write> pixels: array<vec4<f32>>;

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

@compute @workgroup_size(256, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if idx >= u.pixel_count {
        return;
    }
    let p = pixels[idx];
    let alpha = p.w;
    if alpha <= 0.0 {
        return;
    }

    var out_px = p;

    if u.op_kind == 0u {
        // ChannelMixer / CalibratePrimaries
        let r = clamp(u.v0.x * p.x + u.v0.y * p.y + u.v0.z * p.z + u.v0.w * alpha, 0.0, alpha);
        let g = clamp(u.v1.x * p.x + u.v1.y * p.y + u.v1.z * p.z + u.v1.w * alpha, 0.0, alpha);
        let b = clamp(u.v2.x * p.x + u.v2.y * p.y + u.v2.z * p.z + u.v2.w * alpha, 0.0, alpha);
        out_px = vec4<f32>(r, g, b, alpha);
    } else if u.op_kind == 1u {
        // ColorBalance
        let inv_a = select(1.0 / alpha, 1.0, alpha == 1.0);
        let c = vec3<f32>(p.x * inv_a, p.y * inv_a, p.z * inv_a);
        let d0 = srgb_encode_ch(c.x);
        let d1 = srgb_encode_ch(c.y);
        let d2 = srgb_encode_ch(c.z);
        let luma = clamp(0.2126 * d0 + 0.7152 * d1 + 0.0722 * d2, 0.0, 1.0);
        let inv_l = 1.0 - luma;
        let sw = inv_l * inv_l;
        let hw = luma * luma;
        let mw = max(1.0 - sw - hw, 0.0);
        let r = srgb_decode_ch(d0 + u.v0.x * sw + u.v1.x * mw + u.v2.x * hw);
        let g = srgb_decode_ch(d1 + u.v0.y * sw + u.v1.y * mw + u.v2.y * hw);
        let b = srgb_decode_ch(d2 + u.v0.z * sw + u.v1.z * mw + u.v2.z * hw);
        if alpha == 1.0 {
            out_px = vec4<f32>(r, g, b, alpha);
        } else {
            out_px = vec4<f32>(r * alpha, g * alpha, b * alpha, alpha);
        }
    } else if u.op_kind == 2u {
        // SplitToning
        let inv_a = select(1.0 / alpha, 1.0, alpha == 1.0);
        let orig = vec3<f32>(p.x * inv_a, p.y * inv_a, p.z * inv_a);
        let orig_luma = 0.2126 * orig.x + 0.7152 * orig.y + 0.0722 * orig.z;
        let d0 = srgb_encode_ch(orig.x);
        let d1 = srgb_encode_ch(orig.y);
        let d2 = srgb_encode_ch(orig.z);
        let y = 0.2126 * d0 + 0.7152 * d1 + 0.0722 * d2;
        let t = clamp((y - u.v0.w) * 2.0, 0.0, 1.0);
        let hw = t * t * (3.0 - 2.0 * t);
        let sw = 1.0 - hw;
        let lin_r = srgb_decode_ch(d0 + u.v0.x * sw + u.v1.x * hw);
        let lin_g = srgb_decode_ch(d1 + u.v0.y * sw + u.v1.y * hw);
        let lin_b = srgb_decode_ch(d2 + u.v0.z * sw + u.v1.z * hw);
        let new_luma = 0.2126 * lin_r + 0.7152 * lin_g + 0.0722 * lin_b;
        let scale = select(1.0, orig_luma / new_luma, new_luma > 1e-6);
        let r = clamp(lin_r * scale, 0.0, 1.0);
        let g = clamp(lin_g * scale, 0.0, 1.0);
        let b = clamp(lin_b * scale, 0.0, 1.0);
        if alpha == 1.0 {
            out_px = vec4<f32>(r, g, b, alpha);
        } else {
            out_px = vec4<f32>(r * alpha, g * alpha, b * alpha, alpha);
        }
    }

    if u.opacity < 1.0 {
        pixels[idx] = p + (out_px - p) * u.opacity;
    } else {
        pixels[idx] = out_px;
    }
}
