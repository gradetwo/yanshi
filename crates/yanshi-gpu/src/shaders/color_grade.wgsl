// 多向量色彩分级就地 Compute Shader（通道混合/三原色校准 / 色彩平衡 / 分离色调 / 黑白 / 阴影高光 / HSL，支持半透明 opacity）
// 供 `SpatialBlurGpu::apply_filter_chain` 在显存内零回读直连执行。
// op_kind:
//   0 = ChannelMixer / CalibratePrimaries: v0=(m00,m01,m02,c0), v1=(m10,m11,m12,c1), v2=(m20,m21,m22,c2)
//   1 = ColorBalance:      v0=(sr,sg,sb,0), v1=(mr,mg,mb,0), v2=(hr,hg,hb,0)
//   2 = SplitToning:       v0=(sr,sg,sb,lo), v1=(hr,hg,hb,0)
//   3 = BlackAndWhite:     v0=(w0,w1,w2,amount), v1=(tr,tg,tb,has_tint)
//   4 = ShadowsHighlights: v0=(shadows,highlights,0,0)
//   5 = Hsl:               v0=(hue_shift,saturation,lightness,0)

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

fn sh_toward(amount: f32, weight: f32, value: f32) -> f32 {
    let room = select(value, 1.0 - value, amount >= 0.0);
    return amount * weight * room * 0.5;
}

fn hsl_decompose(c: vec3<f32>) -> vec3<f32> {
    let mx = max(c.x, max(c.y, c.z));
    let mn = min(c.x, min(c.y, c.z));
    let chroma = mx - mn;
    let l = (mx + mn) * 0.5;
    var h = 0.0;
    if chroma > 0.0 {
        let inv_c = 1.0 / chroma;
        var seg = 0.0;
        if mx == c.x {
            let s = (c.y - c.z) * inv_c;
            seg = select(s, s + 6.0, s < 0.0);
        } else if mx == c.y {
            seg = (c.z - c.x) * inv_c + 2.0;
        } else {
            seg = (c.x - c.y) * inv_c + 4.0;
        }
        h = seg * (1.0 / 6.0);
    }
    var s = 0.0;
    if l > 0.0 && l < 1.0 {
        s = chroma / (1.0 - abs(2.0 * l - 1.0));
    }
    return vec3<f32>(h, s, l);
}

fn hsl_compose(h: f32, s: f32, l: f32) -> vec3<f32> {
    let c = (1.0 - abs(2.0 * l - 1.0)) * s;
    let h6 = h * 6.0;
    let sector = u32(h6);
    let f = h6 - f32(sector);
    let x = select(c * (1.0 - f), c * f, (sector & 1u) == 0u);
    let m = l - c * 0.5;
    var rgb1 = vec3<f32>(c, 0.0, x);
    if sector == 0u {
        rgb1 = vec3<f32>(c, x, 0.0);
    } else if sector == 1u {
        rgb1 = vec3<f32>(x, c, 0.0);
    } else if sector == 2u {
        rgb1 = vec3<f32>(0.0, c, x);
    } else if sector == 3u {
        rgb1 = vec3<f32>(0.0, x, c);
    } else if sector == 4u {
        rgb1 = vec3<f32>(x, 0.0, c);
    }
    return clamp(rgb1 + vec3<f32>(m, m, m), vec3<f32>(0.0), vec3<f32>(1.0));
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
    } else if u.op_kind == 3u {
        // BlackAndWhite
        let inv_a = select(1.0 / alpha, 1.0, alpha == 1.0);
        let sr = p.x * inv_a;
        let sg = p.y * inv_a;
        let sb = p.z * inv_a;
        let gray = u.v0.x * sr + u.v0.y * sg + u.v0.z * sb;
        let amt = u.v0.w;
        let one_m_amt = 1.0 - amt;
        var bwr = clamp(gray, 0.0, 1.0);
        var bwg = bwr;
        var bwb = bwr;
        if u.v1.w > 0.5 {
            bwr = clamp(gray * u.v1.x, 0.0, 1.0);
            bwg = clamp(gray * u.v1.y, 0.0, 1.0);
            bwb = clamp(gray * u.v1.z, 0.0, 1.0);
        }
        let rr = sr * one_m_amt + bwr * amt;
        let rg = sg * one_m_amt + bwg * amt;
        let rb = sb * one_m_amt + bwb * amt;
        if alpha == 1.0 {
            out_px = vec4<f32>(rr, rg, rb, alpha);
        } else {
            out_px = vec4<f32>(rr * alpha, rg * alpha, rb * alpha, alpha);
        }
    } else if u.op_kind == 4u {
        // ShadowsHighlights
        let inv_a = select(1.0 / alpha, 1.0, alpha == 1.0);
        let shadows = u.v0.x;
        let highlights = u.v0.y;
        var d0 = srgb_encode_ch(p.x * inv_a);
        var d1 = srgb_encode_ch(p.y * inv_a);
        var d2 = srgb_encode_ch(p.z * inv_a);
        let luma = clamp(0.2126 * d0 + 0.7152 * d1 + 0.0722 * d2, 0.0, 1.0);
        let sw = (1.0 - luma) * (1.0 - luma);
        let hw = luma * luma;
        let target_luma = clamp(
            luma + sh_toward(shadows, sw, luma) + sh_toward(highlights, hw, luma),
            0.0,
            1.0,
        );
        if luma > 0.0 {
            let ratio = target_luma / luma;
            var knee_gap = ratio;
            if ratio > 1.5 {
                let excess = ratio - 1.5;
                knee_gap = 1.5 + (excess * 0.7) / (excess + 0.7);
            }
            let magenta = min(d0 - d1, d2 - d1);
            var gap = knee_gap;
            if knee_gap > 1.0 && magenta > 0.0 {
                let x = magenta * 200.0;
                gap = 1.0 + (knee_gap - 1.0) / (1.0 + x * x);
            }
            d0 = clamp(target_luma + (d0 - luma) * gap, 0.0, 1.0);
            d1 = clamp(target_luma + (d1 - luma) * gap, 0.0, 1.0);
            d2 = clamp(target_luma + (d2 - luma) * gap, 0.0, 1.0);
        } else {
            d0 = clamp(d0 + sh_toward(shadows, sw, d0) + sh_toward(highlights, hw, d0), 0.0, 1.0);
            d1 = clamp(d1 + sh_toward(shadows, sw, d1) + sh_toward(highlights, hw, d1), 0.0, 1.0);
            d2 = clamp(d2 + sh_toward(shadows, sw, d2) + sh_toward(highlights, hw, d2), 0.0, 1.0);
        }
        let r = srgb_decode_ch(d0);
        let g = srgb_decode_ch(d1);
        let b = srgb_decode_ch(d2);
        if alpha == 1.0 {
            out_px = vec4<f32>(r, g, b, alpha);
        } else {
            out_px = vec4<f32>(r * alpha, g * alpha, b * alpha, alpha);
        }
    } else if u.op_kind == 5u {
        // Hsl (global)
        let inv_a = select(1.0 / alpha, 1.0, alpha == 1.0);
        let c = vec3<f32>(p.x * inv_a, p.y * inv_a, p.z * inv_a);
        let hsl = hsl_decompose(c);
        let hue_shift = u.v0.x;
        let sat_mul = u.v0.y;
        let light_off = u.v0.z;
        let l_out = clamp(hsl.z + light_off, 0.0, 1.0);
        var out_c = vec3<f32>(l_out, l_out, l_out);
        if hsl.y != 0.0 && sat_mul != 0.0 {
            let h_raw = hsl.x + hue_shift;
            let h_new = h_raw - floor(h_raw);
            let s_out = clamp(hsl.y * sat_mul, 0.0, 1.0);
            out_c = hsl_compose(h_new, s_out, l_out);
        }
        if alpha == 1.0 {
            out_px = vec4<f32>(out_c, alpha);
        } else {
            out_px = vec4<f32>(out_c * alpha, alpha);
        }
    }

    if u.opacity < 1.0 {
        pixels[idx] = p + (out_px - p) * u.opacity;
    } else {
        pixels[idx] = out_px;
    }
}
