// 多色档色彩分级就地 Compute Shader（8 色档 HSL / 8 色档黑白 / 9 色类可选颜色，支持半透明 opacity）
// 供 `SpatialBlurGpu::apply_filter_chain` 在显存内零回读直连执行。
// op_kind:
//   0 = HslRanges:           p0=(hue_shift, saturation, lightness, global_identity), ranges[0..8]=(hue_turn, sat_delta, light, 0)
//   1 = BlackAndWhiteRanges: p0=(w0, w1, w2, amount), p1=(tr, tg, tb, has_tint), ranges[0]=(r0..r3), ranges[1]=(r4..r7)
//   2 = SelectiveColor:      active_mask=(bits 0..8), ranges[0..9]=(c, m, y, k)

struct ColorRangesUniforms {
    pixel_count: u32,
    op_kind: u32,
    active_mask: u32,
    opacity: f32,
    p0: vec4<f32>,
    p1: vec4<f32>,
    ranges: array<vec4<f32>, 9>,
};

@group(0) @binding(0) var<uniform> u: ColorRangesUniforms;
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

fn srgb_encode_rgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(srgb_encode_ch(c.x), srgb_encode_ch(c.y), srgb_encode_ch(c.z));
}

fn srgb_decode_rgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(srgb_decode_ch(c.x), srgb_decode_ch(c.y), srgb_decode_ch(c.z));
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

// 返回 (lo, hi, w1) 打包为 vec3<f32>
fn hsl_range_pair_bounded(h: f32) -> vec3<f32> {
    if h < 180.0 {
        if h < 60.0 {
            if h < 30.0 {
                return vec3<f32>(0.0, 1.0, h * (1.0 / 30.0));
            }
            return vec3<f32>(1.0, 2.0, (h - 30.0) * (1.0 / 30.0));
        } else if h < 120.0 {
            return vec3<f32>(2.0, 3.0, (h - 60.0) * (1.0 / 60.0));
        }
        return vec3<f32>(3.0, 4.0, (h - 120.0) * (1.0 / 60.0));
    } else if h < 280.0 {
        if h < 240.0 {
            return vec3<f32>(4.0, 5.0, (h - 180.0) * (1.0 / 60.0));
        }
        return vec3<f32>(5.0, 6.0, (h - 240.0) * (1.0 / 40.0));
    } else if h < 315.0 {
        return vec3<f32>(6.0, 7.0, (h - 280.0) * (1.0 / 35.0));
    }
    return vec3<f32>(7.0, 0.0, (h - 315.0) * (1.0 / 45.0));
}

fn bw_range_weight(idx: u32) -> f32 {
    if idx < 4u {
        let v = u.ranges[0];
        if idx == 0u { return v.x; }
        if idx == 1u { return v.y; }
        if idx == 2u { return v.z; }
        return v.w;
    }
    let v = u.ranges[1];
    let k = idx - 4u;
    if k == 0u { return v.x; }
    if k == 1u { return v.y; }
    if k == 2u { return v.z; }
    return v.w;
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

    let inv_a = select(1.0 / alpha, 1.0, alpha == 1.0);
    let c = vec3<f32>(p.x * inv_a, p.y * inv_a, p.z * inv_a);
    var out_c = c;
    var changed = false;

    if u.op_kind == 0u {
        // 8 色档 HSL
        let enc = srgb_encode_rgb(c);
        let hsl = hsl_decompose(enc);
        let pair = hsl_range_pair_bounded(clamp(hsl.x * 360.0, 0.0, 359.99997));
        let lo = u32(pair.x);
        let hi = u32(pair.y);
        let w1 = pair.z;
        let w0 = 1.0 - w1;
        let c0 = u.ranges[lo];
        let c1 = u.ranges[hi];
        let r_hue = w0 * c0.x + w1 * c1.x;
        let r_sat = w0 * c0.y + w1 * c1.y;
        let r_lig = w0 * c0.z + w1 * c1.z;
        let global_id = u.p0.w > 0.5;
        if !(global_id && r_hue == 0.0 && r_sat == 0.0 && r_lig == 0.0) {
            let h_raw = hsl.x + u.p0.x + r_hue;
            let h_new = h_raw - floor(h_raw);
            let s_new = clamp(hsl.y * u.p0.y * (1.0 + r_sat), 0.0, 1.0);
            let l_new = clamp(hsl.z + u.p0.z + r_lig, 0.0, 1.0);
            let composed = hsl_compose(h_new, s_new, l_new);
            out_c = srgb_decode_rgb(composed);
            changed = true;
        }
    } else if u.op_kind == 1u {
        // 8 色档黑白
        var gray = u.p0.x * c.x + u.p0.y * c.y + u.p0.z * c.z;
        if c.x != c.y || c.y != c.z {
            let enc = srgb_encode_rgb(c);
            let hsl = hsl_decompose(enc);
            if hsl.y > 0.0 {
                let pair = hsl_range_pair_bounded(clamp(hsl.x * 360.0, 0.0, 359.99997));
                let lo = u32(pair.x);
                let hi = u32(pair.y);
                let w1 = pair.z;
                let band_mix = (1.0 - w1) * bw_range_weight(lo) + w1 * bw_range_weight(hi);
                gray = gray * (1.0 + hsl.y * (band_mix - 1.0));
            }
        }
        let amt = u.p0.w;
        let one_m_amt = 1.0 - amt;
        var bw = vec3<f32>(clamp(gray, 0.0, 1.0));
        if u.p1.w > 0.5 {
            bw = clamp(vec3<f32>(gray * u.p1.x, gray * u.p1.y, gray * u.p1.z), vec3<f32>(0.0), vec3<f32>(1.0));
        }
        out_c = c * one_m_amt + bw * amt;
        changed = true;
    } else if u.op_kind == 2u {
        // 9 色类可选颜色（ProPhoto 显示空间相对模式）
        let pp = vec3<f32>(
            0.529201 * c.x + 0.330110 * c.y + 0.140653 * c.z,
            0.098394 * c.x + 0.873509 * c.y + 0.028148 * c.z,
            0.016861 * c.x + 0.117561 * c.y + 0.864617 * c.z,
        );
        let d = srgb_encode_rgb(pp);
        let mx = max(d.x, max(d.y, d.z));
        let mn = min(d.x, min(d.y, d.z));
        let span = mx - mn;
        let lightness = (mx + mn) * 0.5;
        let blacks = clamp((0.375 - lightness) * 8.0, 0.0, 1.0);
        let whites = clamp((lightness - 0.625) * 8.0, 0.0, 1.0);
        let neutrals = 1.0 - blacks - whites;
        let q = clamp(span * 12.5, 0.0, 1.0);
        let w6 = whites * max(1.0 - q, 0.20);
        let w7 = neutrals * (1.0 - q);
        let w8 = blacks * (1.0 - q);
        let hue_share = max(1.0 - w6 - w7 - w8, 0.0);

        var off = vec4<f32>(0.0);
        if (u.active_mask & 0x3fu) != 0u && span > 1e-6 && hue_share > 0.0 {
            let med = d.x + d.y + d.z - mx - mn;
            var primary = 4u;
            if d.x == mx {
                primary = 0u;
            } else if d.y == mx {
                primary = 2u;
            }
            var dual = 5u;
            if d.z == mn {
                dual = 1u;
            } else if d.x == mn {
                dual = 3u;
            }
            let inv_span = hue_share / span;
            if (u.active_mask & (1u << primary)) != 0u {
                off = off + u.ranges[primary] * ((mx - med) * inv_span);
            }
            if (u.active_mask & (1u << dual)) != 0u {
                off = off + u.ranges[dual] * ((med - mn) * inv_span);
            }
        }
        if (u.active_mask & (1u << 6u)) != 0u && w6 != 0.0 {
            off = off + u.ranges[6] * w6;
        }
        if (u.active_mask & (1u << 7u)) != 0u && w7 != 0.0 {
            off = off + u.ranges[7] * w7;
        }
        if (u.active_mask & (1u << 8u)) != 0u && w8 != 0.0 {
            off = off + u.ranges[8] * w8;
        }
        if any(off != vec4<f32>(0.0)) {
            let k = 1.0 - mx;
            var cmyk = vec4<f32>(0.0, 0.0, 0.0, 1.0);
            if k < 1.0 {
                let inv_denom = 1.0 / (1.0 - k);
                cmyk = vec4<f32>(
                    (mx - d.x) * inv_denom,
                    (mx - d.y) * inv_denom,
                    (mx - d.z) * inv_denom,
                    k,
                );
            }
            let room = select(cmyk, vec4<f32>(1.0) - cmyk, off >= vec4<f32>(0.0));
            cmyk = clamp(cmyk + off * room, vec4<f32>(0.0), vec4<f32>(1.0));
            let keep = 1.0 - cmyk.w;
            let out_d = vec3<f32>(
                (1.0 - cmyk.x) * keep,
                (1.0 - cmyk.y) * keep,
                (1.0 - cmyk.z) * keep,
            );
            if any(out_d != d) {
                let pp_out = srgb_decode_rgb(out_d);
                out_c = vec3<f32>(
                    2.03471166 * pp_out.x - 0.72758336 * pp_out.y - 0.30731328 * pp_out.z,
                    -0.22891883 * pp_out.x + 1.23170396 * pp_out.y - 0.00285893 * pp_out.z,
                    -0.00855332 * pp_out.x - 0.15328471 * pp_out.y + 1.16296315 * pp_out.z,
                );
                changed = true;
            }
        }
    }

    if !changed {
        return;
    }

    var out_px = vec4<f32>(out_c, alpha);
    if alpha != 1.0 {
        out_px = vec4<f32>(out_c * alpha, alpha);
    }
    if u.opacity < 1.0 {
        pixels[idx] = p + (out_px - p) * u.opacity;
    } else {
        pixels[idx] = out_px;
    }
}
