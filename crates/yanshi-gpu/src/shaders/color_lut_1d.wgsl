// 1D LUT 色彩映射就地 Compute Shader（Curves 全 7 通道 + GradientMap，支持半透明 opacity）
// 供 `SpatialBlurGpu::apply_filter_chain` 在显存内零回读直连执行。
// mode:
//   0 = Curves R   (lut: 4097 f32)
//   1 = Curves G   (lut: 4097 f32)
//   2 = Curves B   (lut: 4097 f32)
//   3 = Curves RGB (lut: 4097 f32)
//   4 = Curves L*  (CIE Lab L*, lut: 4097 f32)
//   5 = Curves H   (HSL Hue, lut: 4097 f32)
//   6 = Curves S   (HSL Saturation, lut: 4097 f32)
//   7 = GradientMap (lut: 3 * 1025 f32, 依次为 R[0..1025], G[1025..2050], B[2050..3075])

struct Lut1dUniforms {
    pixel_count: u32,
    mode: u32,
    lut_len: u32,
    opacity: f32,
};

@group(0) @binding(0) var<uniform> u: Lut1dUniforms;
@group(0) @binding(1) var<storage, read> lut: array<f32>;
@group(0) @binding(2) var<storage, read_write> pixels: array<vec4<f32>>;

fn eval_lut_4097(x: f32) -> f32 {
    let clamped = clamp(x, 0.0, 1.0);
    let scaled = clamped * 4096.0;
    let idx = min(u32(scaled), 4095u);
    let frac = scaled - f32(idx);
    let v0 = lut[idx];
    let v1 = lut[idx + 1u];
    return v0 + (v1 - v0) * frac;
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

fn lab_f(t: f32) -> f32 {
    if t > 0.008856 {
        return pow(t, 1.0 / 3.0);
    }
    return 7.787 * t + (16.0 / 116.0);
}

fn lab_finv(t: f32) -> f32 {
    let t3 = t * t * t;
    if t3 > 0.008856 {
        return t3;
    }
    return (t - (16.0 / 116.0)) * (1.0 / 7.787);
}

fn linear_to_lab(c: vec3<f32>) -> vec3<f32> {
    let x = 0.4124 * c.x + 0.3576 * c.y + 0.1805 * c.z;
    let y = 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
    let z = 0.0193 * c.x + 0.1192 * c.y + 0.9505 * c.z;
    let fx = lab_f(x / 0.95047);
    let fy = lab_f(y);
    let fz = lab_f(z / 1.08883);
    return vec3<f32>(116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz));
}

fn lab_to_linear(lab: vec3<f32>) -> vec3<f32> {
    let fy = (lab.x + 16.0) * (1.0 / 116.0);
    let fx = lab.y * (1.0 / 500.0) + fy;
    let fz = fy - lab.z * (1.0 / 200.0);
    let x = 0.95047 * lab_finv(fx);
    let y = lab_finv(fy);
    let z = 1.08883 * lab_finv(fz);
    return vec3<f32>(
        3.2406 * x - 1.5372 * y - 0.4986 * z,
        -0.9689 * x + 1.8758 * y + 0.0415 * z,
        0.0557 * x - 0.2040 * y + 1.0570 * z,
    );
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

    if u.mode == 0u {
        out_c = vec3<f32>(eval_lut_4097(c.x), c.y, c.z);
    } else if u.mode == 1u {
        out_c = vec3<f32>(c.x, eval_lut_4097(c.y), c.z);
    } else if u.mode == 2u {
        out_c = vec3<f32>(c.x, c.y, eval_lut_4097(c.z));
    } else if u.mode == 3u {
        out_c = vec3<f32>(eval_lut_4097(c.x), eval_lut_4097(c.y), eval_lut_4097(c.z));
    } else if u.mode == 4u {
        let lab = linear_to_lab(c);
        let new_l = eval_lut_4097(clamp(lab.x * 0.01, 0.0, 1.0)) * 100.0;
        out_c = clamp(lab_to_linear(vec3<f32>(new_l, lab.y, lab.z)), vec3<f32>(0.0), vec3<f32>(1.0));
    } else if u.mode == 5u {
        let hsl = hsl_decompose(c);
        let h_raw = eval_lut_4097(hsl.x);
        let h_new = h_raw - floor(h_raw);
        out_c = hsl_compose(h_new, hsl.y, hsl.z);
    } else if u.mode == 6u {
        let hsl = hsl_decompose(c);
        out_c = hsl_compose(hsl.x, eval_lut_4097(hsl.y), hsl.z);
    } else if u.mode == 7u {
        let luma = clamp(0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z, 0.0, 1.0);
        let scaled = luma * 1024.0;
        let i = min(u32(scaled), 1023u);
        let frac = scaled - f32(i);
        let nr = lut[i] + (lut[i + 1u] - lut[i]) * frac;
        let ng = lut[1025u + i] + (lut[1025u + i + 1u] - lut[1025u + i]) * frac;
        let nb = lut[2050u + i] + (lut[2050u + i + 1u] - lut[2050u + i]) * frac;
        out_c = vec3<f32>(nr, ng, nb);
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
