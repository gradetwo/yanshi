// 统一就地色彩调整 Compute Shader
// 供 `SpatialBlurGpu::apply_filter_chain` 在显存内零回读直连执行，避免高频调色打断滤镜链。
// op_kind:
//   0 = Exposure (p0 = 2^ev)
//   1 = BrightnessContrast (p0 = b_shift, p1 = contrast)
//   2 = Saturation (p0 = amount, p1 = 1.0 - amount)
//   3 = Invert
//   4 = Levels (flags = channel 0:R/1:G/2:B/3:RGB, p0 = black, p1 = inv_span, p2 = inverse_gamma)
//   5 = Vibrance (p0 = amount)
//   6 = WhiteBalance (p0 = r_mul, p1 = g_mul, p2 = b_mul)
//   7 = Posterize (p0 = steps, p1 = inv_steps)
//   8 = Threshold (p0 = level)

struct ColorAdjustUniforms {
    pixel_count: u32,
    op_kind: u32,
    flags: u32,
    _pad1: u32,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
};

@group(0) @binding(0) var<uniform> u: ColorAdjustUniforms;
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

fn map_levels_ch(val: f32, black: f32, inv_span: f32, inv_gamma: f32) -> f32 {
    let display = srgb_encode_ch(val);
    let norm = clamp((display - black) * inv_span, 0.0, 1.0);
    if norm <= 0.0 {
        return 0.0;
    }
    return srgb_decode_ch(pow(norm, inv_gamma));
}

fn posterize_ch(sc: f32) -> f32 {
    if sc >= 0.0 {
        return trunc(sc + 0.5);
    }
    return trunc(sc - 0.5);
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

    if u.op_kind == 0u {
        // Exposure: scale premultiplied RGB by 2^ev, clamped to [0, alpha]
        let f = u.p0;
        pixels[idx] = vec4<f32>(
            clamp(p.x * f, 0.0, alpha),
            clamp(p.y * f, 0.0, alpha),
            clamp(p.z * f, 0.0, alpha),
            alpha,
        );
    } else if u.op_kind == 1u {
        // BrightnessContrast: display-space pivot with luminance-ratio hue preservation
        let inv_a = select(1.0 / alpha, 1.0, alpha == 1.0);
        let c = vec3<f32>(p.x * inv_a, p.y * inv_a, p.z * inv_a);
        let lum_in = 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
        let b_shift = u.p0;
        let contrast = u.p1;
        let r_out = srgb_decode_ch((srgb_encode_ch(c.x) + b_shift) * contrast + 0.5);
        let g_out = srgb_decode_ch((srgb_encode_ch(c.y) + b_shift) * contrast + 0.5);
        let b_out = srgb_decode_ch((srgb_encode_ch(c.z) + b_shift) * contrast + 0.5);
        var out_rgb: vec3<f32>;
        if lum_in > 0.0 {
            let lum_out = 0.2126 * r_out + 0.7152 * g_out + 0.0722 * b_out;
            let ratio = max(lum_out / lum_in, 0.0);
            out_rgb = c * ratio;
        } else {
            out_rgb = vec3<f32>(r_out, g_out, b_out);
        }
        if alpha == 1.0 {
            pixels[idx] = vec4<f32>(out_rgb, alpha);
        } else {
            pixels[idx] = vec4<f32>(out_rgb * alpha, alpha);
        }
    } else if u.op_kind == 2u {
        // Saturation: premultiplied linear luma lerp, clamped to [0, alpha]
        let amount = u.p0;
        let inv_amount = u.p1;
        let luma = 0.2126 * p.x + 0.7152 * p.y + 0.0722 * p.z;
        let base = luma * inv_amount;
        pixels[idx] = vec4<f32>(
            clamp(base + p.x * amount, 0.0, alpha),
            clamp(base + p.y * amount, 0.0, alpha),
            clamp(base + p.z * amount, 0.0, alpha),
            alpha,
        );
    } else if u.op_kind == 3u {
        // Invert: premultiplied linear complement (alpha - rgb)
        pixels[idx] = vec4<f32>(alpha - p.x, alpha - p.y, alpha - p.z, alpha);
    } else if u.op_kind == 4u {
        // Levels: display-space black/white/gamma per channel or RGB
        let inv_a = select(1.0 / alpha, 1.0, alpha == 1.0);
        let black = u.p0;
        let inv_span = u.p1;
        let inv_gamma = u.p2;
        let ch = u.flags;
        var out_r = p.x;
        var out_g = p.y;
        var out_b = p.z;
        if ch == 0u || ch == 3u {
            let m = map_levels_ch(p.x * inv_a, black, inv_span, inv_gamma);
            out_r = select(m * alpha, m, alpha == 1.0);
        }
        if ch == 1u || ch == 3u {
            let m = map_levels_ch(p.y * inv_a, black, inv_span, inv_gamma);
            out_g = select(m * alpha, m, alpha == 1.0);
        }
        if ch == 2u || ch == 3u {
            let m = map_levels_ch(p.z * inv_a, black, inv_span, inv_gamma);
            out_b = select(m * alpha, m, alpha == 1.0);
        }
        pixels[idx] = vec4<f32>(out_r, out_g, out_b, alpha);
    } else if u.op_kind == 5u {
        // Vibrance: premultiplied adaptive saturation boost
        let mx = max(max(p.x, p.y), p.z);
        let mn = min(min(p.x, p.y), p.z);
        let sat = select(clamp((mx - mn) / mx, 0.0, 1.0), 0.0, mx <= 0.0);
        let k = u.p0 * (1.0 - sat);
        let luma = 0.2126 * p.x + 0.7152 * p.y + 0.0722 * p.z;
        let kp1 = 1.0 + k;
        let off = -luma * k;
        pixels[idx] = vec4<f32>(
            clamp(p.x * kp1 + off, 0.0, alpha),
            clamp(p.y * kp1 + off, 0.0, alpha),
            clamp(p.z * kp1 + off, 0.0, alpha),
            alpha,
        );
    } else if u.op_kind == 6u {
        // WhiteBalance: per-channel linear gain clamped to [0, alpha]
        pixels[idx] = vec4<f32>(
            clamp(p.x * u.p0, 0.0, alpha),
            clamp(p.y * u.p1, 0.0, alpha),
            clamp(p.z * u.p2, 0.0, alpha),
            alpha,
        );
    } else if u.op_kind == 7u {
        // Posterize: quantize straight channels into discrete steps
        let steps = u.p0;
        let inv_steps = u.p1;
        let scale = select(steps / alpha, steps, alpha == 1.0);
        let unscale = select(inv_steps * alpha, inv_steps, alpha == 1.0);
        let qr = posterize_ch(p.x * scale) * unscale;
        let qg = posterize_ch(p.y * scale) * unscale;
        let qb = posterize_ch(p.z * scale) * unscale;
        pixels[idx] = vec4<f32>(qr, qg, qb, alpha);
    } else if u.op_kind == 8u {
        // Threshold: Rec.709 premultiplied luma binarization preserving alpha
        let luma = 0.2126 * p.x + 0.7152 * p.y + 0.0722 * p.z;
        let v = select(0.0, alpha, luma >= u.p0 * alpha);
        pixels[idx] = vec4<f32>(v, v, v, alpha);
    }
}
