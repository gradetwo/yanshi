// 8 波段 Kubelka-Munk + Saunderson 折射观察 + 透明增量 RGBA8 导出 GPU Compute Shader
// 支持直接 sRGB 渲染（mode=0）与精确透明增量导出（mode=1：透明 ink_multiply 逆解 / 不透明矿物 SourceOver）

struct RenderParams {
    width: u32,
    height: u32,
    mode: u32,                // 0 = opaque sRGB on paper, 1 = transparent delta RGBA8
    opaque_mineral_mode: u32, // 0 = ink_multiply, 1 = SourceOver
    paper_lin_r: f32,
    paper_lin_g: f32,
    paper_lin_b: f32,
    _pad: f32,
};

struct KmSlotOptics {
    k_lo: vec4<f32>,
    k_hi: vec4<f32>,
    s_lo: vec4<f32>,
    s_hi: vec4<f32>,
};

struct PixelOpticalInput {
    r_bg_lo: vec4<f32>,   // 干底/纸基 0..3 波段反射率
    r_bg_hi: vec4<f32>,   // 干底/纸基 4..7 波段反射率
    masses: vec4<f32>,    // 4 槽总湿颜料质量 (c_mobile + c_pinned)
    wet_aux: vec4<f32>,   // (h_surf, theta_cap, glue_seal, slot_base_idx_f32)
    old_lin: vec4<f32>,   // 笔触前线性 sRGB (mode=1 时有效)
};

@group(0) @binding(0) var<uniform> params: RenderParams;
@group(0) @binding(1) var<storage, read> slot_optics: array<KmSlotOptics>;
@group(0) @binding(2) var<storage, read> pixels_in: array<PixelOpticalInput>;
@group(0) @binding(3) var<storage, read_write> rgba_out: array<u32>;

fn km_smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / max(e1 - e0, 1e-6), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn km_r_inf(k: f32, s: f32) -> f32 {
    let s_pos = max(s, 0.0);
    if (s_pos <= 1e-6) {
        return 0.0;
    }
    let k_pos = max(k, 1e-4 * s_pos);
    let u = sqrt(k_pos * (k_pos + 2.0 * s_pos));
    return min(s_pos / (s_pos + k_pos + u + 1e-12), 0.985);
}

fn km_band_over(r_bg: f32, k: f32, s: f32) -> f32 {
    if (k <= 1e-7 && s <= 1e-7) {
        return r_bg;
    }
    if (s <= 1e-6) {
        return clamp(r_bg * exp(-min(2.0 * k, 40.0)), 0.0, 1.0);
    }
    let a = 1.0 + k / s;
    let b = sqrt(max(a * a - 1.0, 1e-12));
    let bs = min(b * s, 20.0);
    let e_pos = exp(bs);
    let e_neg = exp(-bs);
    let sh = 0.5 * (e_pos - e_neg);
    let ch = 0.5 * (e_pos + e_neg);
    let r_out = (r_bg * (b * ch - a * sh) + sh) / max(b * ch + (a - r_bg) * sh, 1e-7);
    return clamp(r_out, 0.0, 1.0);
}

fn spec8_to_linear_srgb(lo: vec4<f32>, hi: vec4<f32>) -> vec3<f32> {
    let r = 0.012 * lo.x - 0.028 * lo.y - 0.064 * lo.z - 0.025 * lo.w
          + 0.365 * hi.x + 0.465 * hi.y + 0.220 * hi.z + 0.055 * hi.w;
    let g = -0.006 * lo.x + 0.024 * lo.y + 0.165 * lo.z + 0.485 * lo.w
          + 0.335 * hi.x + 0.025 * hi.y - 0.022 * hi.z - 0.006 * hi.w;
    let b = 0.145 * lo.x + 0.625 * lo.y + 0.275 * lo.z - 0.028 * lo.w
          - 0.014 * hi.x - 0.003 * hi.y;
    var rgb = vec3<f32>(r, g, b);
    let luma = clamp(0.2126 * rgb.x + 0.7152 * rgb.y + 0.0722 * rgb.z, 0.0, 1.0);
    let min_c = min(rgb.x, min(rgb.y, rgb.z));
    if (min_c < 0.0 && luma > 1e-6) {
        let t = luma / (luma - min_c);
        rgb = vec3<f32>(luma) + t * (rgb - vec3<f32>(luma));
    }
    return clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn lin_to_srgb_u8(lin: f32) -> u32 {
    let c = clamp(lin, 0.0, 1.0);
    var s: f32;
    if (c <= 0.0031308) {
        s = 12.92 * c;
    } else {
        s = 1.055 * pow(c, 1.0 / 2.4) - 0.055;
    }
    return u32(clamp(s * 255.0 + 0.5, 0.0, 255.0));
}

fn pack_rgba(r: u32, g: u32, b: u32, a: u32) -> u32 {
    return (r & 255u) | ((g & 255u) << 8u) | ((b & 255u) << 16u) | ((a & 255u) << 24u);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let idx = gid.y * params.width + gid.x;
    let pin = pixels_in[idx];

    let masses = pin.masses;
    let wet_mass = masses.x + masses.y + masses.z + masses.w;
    let h_s = pin.wet_aux.x;
    let th = pin.wet_aux.y;
    let glue_seal = pin.wet_aux.z;
    let slot_base = u32(pin.wet_aux.w);

    var r_lo = pin.r_bg_lo;
    var r_hi = pin.r_bg_hi;

    if (wet_mass > 1e-7) {
        var k_lo = vec4<f32>(0.0);
        var k_hi = vec4<f32>(0.0);
        var s_lo = vec4<f32>(0.0);
        var s_hi = vec4<f32>(0.0);

        for (var s: u32 = 0u; s < 4u; s = s + 1u) {
            let m = masses[s];
            if (m > 1e-7) {
                let opt = slot_optics[slot_base + s];
                k_lo += opt.k_lo * m;
                k_hi += opt.k_hi * m;
                s_lo += opt.s_lo * m;
                s_hi += opt.s_hi * m;
            }
        }
        let r_bg_lo = clamp(r_lo, vec4<f32>(0.0), vec4<f32>(1.0));
        let r_bg_hi = clamp(r_hi, vec4<f32>(0.0), vec4<f32>(1.0));
        r_lo = vec4<f32>(
            km_band_over(r_bg_lo.x, k_lo.x, s_lo.x),
            km_band_over(r_bg_lo.y, k_lo.y, s_lo.y),
            km_band_over(r_bg_lo.z, k_lo.z, s_lo.z),
            km_band_over(r_bg_lo.w, k_lo.w, s_lo.w),
        );
        r_hi = vec4<f32>(
            km_band_over(r_bg_hi.x, k_hi.x, s_hi.x),
            km_band_over(r_bg_hi.y, k_hi.y, s_hi.y),
            km_band_over(r_bg_hi.z, k_hi.z, s_hi.z),
            km_band_over(r_bg_hi.w, k_hi.w, s_hi.w),
        );
        if ((params.opaque_mineral_mode & 2u) != 0u) {
            let k_pos_lo = max(k_lo, vec4<f32>(0.0));
            let k_pos_hi = max(k_hi, vec4<f32>(0.0));
            let s_pos_lo = max(s_lo, vec4<f32>(0.0));
            let s_pos_hi = max(s_hi, vec4<f32>(0.0));
            let k_mean = (k_pos_lo.x + k_pos_lo.y + k_pos_lo.z + k_pos_lo.w
                        + k_pos_hi.x + k_pos_hi.y + k_pos_hi.z + k_pos_hi.w) * 0.125;
            let s_mean = (s_pos_lo.x + s_pos_lo.y + s_pos_lo.z + s_pos_lo.w
                        + s_pos_hi.x + s_pos_hi.y + s_pos_hi.z + s_pos_hi.w) * 0.125;
            let rb_mean = (r_bg_lo.x + r_bg_lo.y + r_bg_lo.z + r_bg_lo.w
                         + r_bg_hi.x + r_bg_hi.y + r_bg_hi.z + r_bg_hi.w) * 0.125;
            let ks_mean = k_mean + s_mean;
            if (ks_mean > 1e-6) {
                let scatter_ratio = s_mean / ks_mean;
                if (scatter_ratio < 0.085) {
                    let dark_ink_w = 1.0 - km_smoothstep(0.015, 0.085, scatter_ratio);
                    let heavy_w = km_smoothstep(1.1, 3.0, k_mean);
                    let dark_stack_w = (1.0 - km_smoothstep(0.06, 0.28, rb_mean)) * km_smoothstep(0.35, 1.1, k_mean);
                    let bypass_w = clamp(dark_ink_w * max(heavy_w, dark_stack_w), 0.0, 0.92);
                    if (bypass_w > 1e-4) {
                        let beer_lo = clamp(r_bg_lo * exp(-min(2.0 * k_pos_lo, vec4<f32>(40.0))), vec4<f32>(0.0), vec4<f32>(1.0));
                        let beer_hi = clamp(r_bg_hi * exp(-min(2.0 * k_pos_hi, vec4<f32>(40.0))), vec4<f32>(0.0), vec4<f32>(1.0));
                        r_lo = clamp(mix(r_lo, beer_lo, bypass_w), vec4<f32>(0.0), vec4<f32>(1.0));
                        r_hi = clamp(mix(r_hi, beer_hi, bypass_w), vec4<f32>(0.0), vec4<f32>(1.0));
                    }
                } else if (scatter_ratio > 0.72) {
                    let ri_lo_inf = vec4<f32>(
                        km_r_inf(k_pos_lo.x, s_pos_lo.x), km_r_inf(k_pos_lo.y, s_pos_lo.y),
                        km_r_inf(k_pos_lo.z, s_pos_lo.z), km_r_inf(k_pos_lo.w, s_pos_lo.w),
                    );
                    let ri_hi_inf = vec4<f32>(
                        km_r_inf(k_pos_hi.x, s_pos_hi.x), km_r_inf(k_pos_hi.y, s_pos_hi.y),
                        km_r_inf(k_pos_hi.z, s_pos_hi.z), km_r_inf(k_pos_hi.w, s_pos_hi.w),
                    );
                    let r_inf_mean = (ri_lo_inf.x + ri_lo_inf.y + ri_lo_inf.z + ri_lo_inf.w
                                    + ri_hi_inf.x + ri_hi_inf.y + ri_hi_inf.z + ri_hi_inf.w) * 0.125;
                    let opaque_w = km_smoothstep(0.72, 0.92, scatter_ratio)
                        * km_smoothstep(0.55, 0.80, r_inf_mean)
                        * km_smoothstep(0.08, 0.35, r_inf_mean - rb_mean);
                    if (opaque_w > 1e-4) {
                        let cov_op = clamp(1.0 - exp(-min(s_mean * 1.45, 40.0)), 0.0, 1.0);
                        let so_lo = mix(r_bg_lo, ri_lo_inf, cov_op);
                        let so_hi = mix(r_bg_hi, ri_hi_inf, cov_op);
                        r_lo = clamp(mix(r_lo, so_lo, opaque_w), vec4<f32>(0.0), vec4<f32>(1.0));
                        r_hi = clamp(mix(r_hi, so_hi, opaque_w), vec4<f32>(0.0), vec4<f32>(1.0));
                    }
                }
            }
        }
    }

    // Saunderson 观察修正
    let wet_surf = clamp(h_s / (h_s + 0.015), 0.0, 1.0);
    let wet_pore = clamp(th, 0.0, 1.0);
    var glare_scale: f32 = 1.0;
    if ((params.opaque_mineral_mode & 2u) != 0u) {
        let rc_lo = clamp(r_lo, vec4<f32>(0.0), vec4<f32>(1.0));
        let rc_hi = clamp(r_hi, vec4<f32>(0.0), vec4<f32>(1.0));
        let r_mean = (rc_lo.x + rc_lo.y + rc_lo.z + rc_lo.w + rc_hi.x + rc_hi.y + rc_hi.z + rc_hi.w) * 0.125;
        if (r_mean < 0.12) {
            glare_scale = 0.16 + 0.84 * km_smoothstep(0.004, 0.12, r_mean);
        }
    }
    let k1_diff = (0.0035 + 0.0045 * clamp(glue_seal, 0.0, 1.0) + 0.0040 * wet_surf) * glare_scale;
    let k1 = 0.032 + 0.012 * wet_surf;
    let k2 = 0.42 + 0.16 * wet_surf;
    let wet_darken = 1.0 - 0.12 * wet_pore;
    let scale = (1.0 - k1) * (1.0 - k2);

    let ri_lo = clamp(r_lo * wet_darken, vec4<f32>(0.0), vec4<f32>(0.995));
    let ri_hi = clamp(r_hi * wet_darken, vec4<f32>(0.0), vec4<f32>(0.995));
    let obs_lo = clamp(vec4<f32>(k1_diff) + (scale * ri_lo) / (vec4<f32>(1.0) - k2 * ri_lo), vec4<f32>(0.0), vec4<f32>(1.0));
    let obs_hi = clamp(vec4<f32>(k1_diff) + (scale * ri_hi) / (vec4<f32>(1.0) - k2 * ri_hi), vec4<f32>(0.0), vec4<f32>(1.0));

    let new_lin = spec8_to_linear_srgb(obs_lo, obs_hi);

    if (params.mode == 0u) {
        rgba_out[idx] = pack_rgba(
            lin_to_srgb_u8(new_lin.x),
            lin_to_srgb_u8(new_lin.y),
            lin_to_srgb_u8(new_lin.z),
            255u,
        );
        return;
    }

    // 透明增量导出模式（与 CPU render_rect_transparent_delta_rgba8 对齐）
    let old_lin = pin.old_lin.xyz;
    let diff = new_lin - old_lin;
    let max_abs_diff = max(abs(diff.x), max(abs(diff.y), abs(diff.z)));
    if (max_abs_diff < 1.5e-3 && wet_mass < 1e-6) {
        rgba_out[idx] = 0u;
        return;
    }

    let brightening = diff.x > 0.025 || diff.y > 0.025 || diff.z > 0.025;
    if ((params.opaque_mineral_mode & 1u) != 0u || brightening) {
        var alpha: f32;
        if ((params.opaque_mineral_mode & 1u) != 0u) {
            let mass_alpha = select(0.0, 1.0 - exp(-min(wet_mass * 2.2, 10.0)), wet_mass > 1e-6);
            alpha = clamp(max(mass_alpha, max_abs_diff * 1.45), 0.0, 1.0);
        } else {
            let old_min = min(old_lin.x, min(old_lin.y, old_lin.z));
            alpha = clamp(max_abs_diff / max(1.0 - old_min, 0.05), 0.0, 1.0);
        }
        if (alpha < 0.004) {
            rgba_out[idx] = 0u;
            return;
        }
        let inv_a = 1.0 / alpha;
        let c = clamp((new_lin - (1.0 - alpha) * old_lin) * inv_a, vec3<f32>(0.0), vec3<f32>(1.0));
        let a_u8 = u32(clamp(alpha * 255.0 + 0.5, 1.0, 255.0));
        rgba_out[idx] = pack_rgba(lin_to_srgb_u8(c.x), lin_to_srgb_u8(c.y), lin_to_srgb_u8(c.z), a_u8);
    } else {
        let mr = clamp(new_lin.x / max(old_lin.x, 1e-4), 0.0, 1.0);
        let mg = clamp(new_lin.y / max(old_lin.y, 1e-4), 0.0, 1.0);
        let mb = clamp(new_lin.z / max(old_lin.z, 1e-4), 0.0, 1.0);
        let alpha = clamp(max(1.0 - mr, max(1.0 - mg, 1.0 - mb)), 0.0, 1.0);
        if (alpha < 0.004) {
            rgba_out[idx] = 0u;
            return;
        }
        let inv_a = 1.0 / alpha;
        let cr = clamp(1.0 - (1.0 - mr) * inv_a, 0.0, 1.0);
        let cg = clamp(1.0 - (1.0 - mg) * inv_a, 0.0, 1.0);
        let cb = clamp(1.0 - (1.0 - mb) * inv_a, 0.0, 1.0);
        let a_u8 = u32(clamp(alpha * 255.0 + 0.5, 1.0, 255.0));
        rgba_out[idx] = pack_rgba(lin_to_srgb_u8(cr), lin_to_srgb_u8(cg), lin_to_srgb_u8(cb), a_u8);
    }
}
