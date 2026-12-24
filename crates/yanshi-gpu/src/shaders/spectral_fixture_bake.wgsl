// 批量干透瓦片 8 波段 Kubelka-Munk 固化烘焙 GPU Compute Shader（dry_all_to_fixture，64x64 瓦片）
// 与 CPU SpectralFluidTile::bake_to_fixture 逐像素公式完全一致。

struct FixtureBakeParams {
    tile_count: u32,
    micro_cov_scale: f32,
    _pad0: u32,
    _pad1: u32,
};

struct KmSlotOptics {
    k_lo: vec4<f32>,
    k_hi: vec4<f32>,
    s_lo: vec4<f32>,
    s_hi: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: FixtureBakeParams;
@group(0) @binding(1) var<storage, read> slot_optics: array<KmSlotOptics>;
@group(0) @binding(2) var<storage, read> masses_in: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> theta_hist_in: array<f32>;
@group(0) @binding(4) var<storage, read_write> spec_lo_io: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> spec_hi_io: array<vec4<f32>>;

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

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let lx = gid.x;
    let ly = gid.y;
    let tile_idx = gid.z;
    if (lx >= 64u || ly >= 64u || tile_idx >= params.tile_count) {
        return;
    }
    let idx = tile_idx * 4096u + ly * 64u + lx;
    let masses = masses_in[idx];
    let total_m = masses.x + masses.y + masses.z + masses.w;
    if (total_m <= 1e-7) {
        return;
    }

    var k_lo = vec4<f32>(0.0);
    var k_hi = vec4<f32>(0.0);
    var s_lo = vec4<f32>(0.0);
    var s_hi = vec4<f32>(0.0);
    let slot_base = tile_idx * 4u;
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

    let cov_base = clamp(params.micro_cov_scale, 0.15, 1.0);
    let wet_factor = clamp(theta_hist_in[idx] * 1.4, 0.0, 1.0);
    let cov = clamp(cov_base + (1.0 - cov_base) * wet_factor, 0.25, 1.0);

    let r_bg_lo = spec_lo_io[idx];
    let r_bg_hi = spec_hi_io[idx];

    if (cov >= 0.9999) {
        spec_lo_io[idx] = vec4<f32>(
            km_band_over(r_bg_lo.x, k_lo.x, s_lo.x),
            km_band_over(r_bg_lo.y, k_lo.y, s_lo.y),
            km_band_over(r_bg_lo.z, k_lo.z, s_lo.z),
            km_band_over(r_bg_lo.w, k_lo.w, s_lo.w),
        );
        spec_hi_io[idx] = vec4<f32>(
            km_band_over(r_bg_hi.x, k_hi.x, s_hi.x),
            km_band_over(r_bg_hi.y, k_hi.y, s_hi.y),
            km_band_over(r_bg_hi.z, k_hi.z, s_hi.z),
            km_band_over(r_bg_hi.w, k_hi.w, s_hi.w),
        );
        return;
    }

    let inv_cov = 1.0 / cov;
    let r_cov_lo = vec4<f32>(
        km_band_over(r_bg_lo.x, k_lo.x * inv_cov, s_lo.x * inv_cov),
        km_band_over(r_bg_lo.y, k_lo.y * inv_cov, s_lo.y * inv_cov),
        km_band_over(r_bg_lo.z, k_lo.z * inv_cov, s_lo.z * inv_cov),
        km_band_over(r_bg_lo.w, k_lo.w * inv_cov, s_lo.w * inv_cov),
    );
    let r_cov_hi = vec4<f32>(
        km_band_over(r_bg_hi.x, k_hi.x * inv_cov, s_hi.x * inv_cov),
        km_band_over(r_bg_hi.y, k_hi.y * inv_cov, s_hi.y * inv_cov),
        km_band_over(r_bg_hi.z, k_hi.z * inv_cov, s_hi.z * inv_cov),
        km_band_over(r_bg_hi.w, k_hi.w * inv_cov, s_hi.w * inv_cov),
    );
    spec_lo_io[idx] = mix(r_bg_lo, r_cov_lo, cov);
    spec_hi_io[idx] = mix(r_bg_hi, r_cov_hi, cov);
}
