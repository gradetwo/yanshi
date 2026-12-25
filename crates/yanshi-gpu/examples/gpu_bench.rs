//! 一键实测当前机器硬件 GPU（或 `YANSHI_GPU_ALLOW_SOFTWARE=1` 软件 Vulkan）上
//! 光谱引擎 + 渲染滤镜全部 10 条 WebGPU Compute 管线的吞吐与单次耗时。
//!
//! 用法：
//! ```bash
//! cargo run -p yanshi-gpu --release --example gpu_bench
//! YANSHI_GPU_ALLOW_SOFTWARE=1 cargo run -p yanshi-gpu --release --example gpu_bench
//! ```

use std::time::Instant;
use yanshi_gpu::color_lut::ColorLutGpu;
use yanshi_gpu::spatial_blur::{SpatialBlurGpu, SpatialFilterOp};
use yanshi_gpu::spectral::{
    allow_software_from_env, FixtureBakeParamsGpu, FluidPingGpu, FluidStepUniformsGpu,
    KmRenderParamsGpu, KmSlotOpticsGpu, PixelOpticalInputGpu, PixelStateIoGpu, SlotSpecGpu,
    SpectralGpuEngine, SubstrateBakeParamsGpu, TileMetaGpu, TileOriginGpu, NONE_TILE,
};

fn main() {
    let allow_sw = allow_software_from_env();
    println!("=== Yanshi WebGPU Compute Benchmark (allow_software={allow_sw}) ===");

    match SpectralGpuEngine::new_with_options(allow_sw) {
        Ok(eng) => {
            println!(
                "[Spectral] adapter={} (hw={})",
                eng.adapter_note(),
                eng.is_hardware_accelerated()
            );
            let tile_count = 16usize;
            let origins: Vec<TileOriginGpu> = (0..tile_count)
                .map(|i| TileOriginGpu {
                    tx: i as i32,
                    ty: 0,
                    fiber_start: 0,
                    fiber_len: 0,
                })
                .collect();
            let t0 = Instant::now();
            let subs = eng
                .bake_substrate_tiles(
                    SubstrateBakeParamsGpu {
                        dx_mm: 0.25,
                        screen_pitch_mm: 0.35,
                        anisotropy_ratio: 1.4,
                        is_silk_weave: 1,
                        tile_count: tile_count as u32,
                        fiber_count: 0,
                    },
                    &origins,
                    &[],
                )
                .expect("bake_substrate_tiles");
            println!(
                "  1. bake_substrate_tiles ({tile_count} tiles / {} px): {:.2} ms",
                subs.len(),
                t0.elapsed().as_secs_f64() * 1e3
            );

            let total_px = tile_count * 4096;
            let metas: Vec<TileMetaGpu> = (0..tile_count)
                .map(|i| TileMetaGpu {
                    color: (i & 3) as u32,
                    n_w: if i > 0 { (i - 1) as u32 } else { NONE_TILE },
                    n_e: if i + 1 < tile_count {
                        (i + 1) as u32
                    } else {
                        NONE_TILE
                    },
                    n_n: NONE_TILE,
                    n_s: NONE_TILE,
                    sub_idx: i as u32,
                    sleeping: 0,
                })
                .collect();
            let specs = vec![
                SlotSpecGpu {
                    active: 1,
                    mobility_surf: 0.9,
                    mobility_pore: 0.4,
                    settling_rate_s: 0.8,
                    valley_affinity: 0.3,
                    staining_affinity: 0.5,
                    tau_crit_pa: 0.4,
                };
                tile_count * 4
            ];
            let mut fluid_in = vec![FluidPingGpu::default(); total_px];
            for p in &mut fluid_in {
                p.water = [0.25, 0.0, 0.0, 0.6];
                p.cmob = [0.8, 0.0, 0.0, 0.0];
            }
            let state_io = vec![PixelStateIoGpu::default(); total_px];
            let u = FluidStepUniformsGpu {
                dt_s: 0.02,
                dx_mm: 0.25,
                inv_dx: 4.0,
                inv_dx2: 16.0,
                g_eff: 120.0,
                nu_drag_0: 0.08,
                h_cap_max_mm: 0.16,
                d0_cap_mm2_s: 2.2,
                pme_exponent_m: 2.4,
                evap_base_mm_s: 0.002,
                evap_rim_boost: 0.006,
                hyst_kappa: 1.2,
                active_tile_count: tile_count as u32,
                color_pass_id: 0,
                sim_mode_flags: 0,
                k_vert_mm_s: 1.8,
            };
            let steps = 12usize;
            let t1 = Instant::now();
            let _ = eng
                .step_pme_fluid(u, steps, &metas, &specs, &subs, &fluid_in, &state_io)
                .expect("step_pme_fluid");
            println!(
                "  2. step_pme_fluid ({tile_count} tiles × {steps} steps): {:.2} ms",
                t1.elapsed().as_secs_f64() * 1e3
            );

            let t1b = Instant::now();
            let mut sess = eng
                .begin_pme_session(u, &metas, &specs, &subs, &fluid_in, &state_io)
                .expect("begin_pme_session");
            sess.step(6, None).expect("session step 1");
            sess.step(6, None).expect("session step 2");
            let _ = sess.finish().expect("session finish");
            println!(
                "  2b. pme_resident_session ({tile_count} tiles × 2×6 steps, 1 upload + 1 readback): {:.2} ms",
                t1b.elapsed().as_secs_f64() * 1e3
            );

            let (rw, rh) = (512u32, 512u32);
            let r_px = (rw * rh) as usize;
            let opt = KmSlotOpticsGpu {
                k_lo: [10.0; 4],
                k_hi: [10.0; 4],
                s_lo: [0.05; 4],
                s_hi: [0.05; 4],
            };
            let px_in = vec![
                PixelOpticalInputGpu {
                    r_bg_lo: [0.88; 4],
                    r_bg_hi: [0.92; 4],
                    masses: [0.5, 0.0, 0.0, 0.0],
                    wet_aux: [0.02, 0.4, 0.1, 0.0],
                    old_lin: [0.85, 0.85, 0.85, 0.0],
                };
                r_px
            ];
            let km_params = KmRenderParamsGpu {
                width: rw,
                height: rh,
                mode: 1,
                opaque_mineral_mode: 0,
                paper_lin_r: 0.94,
                paper_lin_g: 0.92,
                paper_lin_b: 0.88,
            };
            let t2 = Instant::now();
            let _ = eng
                .render_km8(km_params, &[opt; 4], &px_in)
                .expect("render_km8");
            println!(
                "  3. render_km8 ({rw}×{rh}): {:.2} ms",
                t2.elapsed().as_secs_f64() * 1e3
            );

            let t3 = Instant::now();
            let _ = eng
                .snapshot_km8_linear_rgb(km_params, &[opt; 4], &px_in)
                .expect("snapshot_km8_linear_rgb");
            println!(
                "  4. snapshot_km8_linear_rgb ({rw}×{rh}): {:.2} ms",
                t3.elapsed().as_secs_f64() * 1e3
            );

            let t4 = Instant::now();
            let _ = eng
                .bake_fixtures(
                    FixtureBakeParamsGpu {
                        tile_count: tile_count as u32,
                        micro_cov_scale: 0.85,
                    },
                    &vec![opt; tile_count * 4],
                    &vec![[0.6, 0.0, 0.0, 0.0]; total_px],
                    &vec![0.8; total_px],
                    &vec![[0.88; 4]; total_px],
                    &vec![[0.92; 4]; total_px],
                )
                .expect("bake_fixtures");
            println!(
                "  5. bake_fixtures ({tile_count} tiles): {:.2} ms",
                t4.elapsed().as_secs_f64() * 1e3
            );
        }
        Err(e) => println!("[Spectral] skipped (CPU fallback): {e}"),
    }

    let (fw, fh) = (1024u32, 1024u32);
    let base_pixels = vec![0.45f32; (fw * fh * 4) as usize];

    match ColorLutGpu::new_with_options(allow_sw) {
        Ok(lut_gpu) => {
            let size = 17usize;
            let table = vec![0.5f32; size * size * size * 3];
            let mut px = base_pixels.clone();
            let t = Instant::now();
            lut_gpu
                .apply_color_lut(&mut px, size as u32, &table)
                .expect("apply_color_lut");
            println!(
                "[Filter] 6. color_lut_3d ({fw}×{fh}, {size}³): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );
        }
        Err(e) => println!("[Filter/LUT] skipped (CPU fallback): {e}"),
    }

    match SpatialBlurGpu::new_with_options(allow_sw) {
        Ok(sb_gpu) => {
            let mut px = base_pixels.clone();
            let t = Instant::now();
            sb_gpu
                .apply_motion_blur(&mut px, fw, fh, 24.0, 0.8, 0.6, 32)
                .expect("apply_motion_blur");
            println!(
                "[Filter] 7. motion_blur ({fw}×{fh}, 32 taps): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );

            let mut px = base_pixels.clone();
            let t = Instant::now();
            sb_gpu
                .apply_radial_blur(&mut px, fw, fh, 512.0, 512.0, 24, 0.02, 1.0 / 24.0)
                .expect("apply_radial_blur");
            println!(
                "[Filter] 8. radial_blur ({fw}×{fh}, 24 taps): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );

            let mut px = base_pixels.clone();
            let t = Instant::now();
            sb_gpu
                .apply_edge_detect(&mut px, fw, fh, 1.8)
                .expect("apply_edge_detect");
            println!(
                "[Filter] 9. edge_detect ({fw}×{fh}, Sobel 3×3): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );

            let mut px = base_pixels.clone();
            let t = Instant::now();
            sb_gpu
                .apply_geo_warp(
                    &mut px, fw, fh, None, -0.15, 0.04, 1.01, 0.99, 0.3, 0.1, 1.0, fw as f32,
                    fh as f32, 0.0, 0.0,
                )
                .expect("apply_geo_warp");
            println!(
                "[Filter] 10. geo_warp ({fw}×{fh}, 16-tap Catmull-Rom + TCA): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );

            let mut px = base_pixels.clone();
            let t = Instant::now();
            sb_gpu
                .apply_relief(&mut px, fw, fh, false, 1.5, 0.7, 0.7, 1.2)
                .expect("apply_relief");
            println!(
                "[Filter] 11. relief ({fw}×{fh}, 1-pass Sobel+Phong): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );

            let mut px = base_pixels.clone();
            let t = Instant::now();
            sb_gpu
                .apply_vignette(
                    &mut px,
                    fw,
                    fh,
                    -512.0,
                    -512.0,
                    1.0 / 724.08,
                    0.4,
                    2.0,
                    0.75,
                )
                .expect("apply_vignette");
            println!(
                "[Filter] 12. vignette ({fw}×{fh}, sRGB falloff): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );

            let mut px = base_pixels.clone();
            let t = Instant::now();
            sb_gpu
                .apply_box_blur(&mut px, fw, fh, 6, 2)
                .expect("apply_box_blur");
            println!(
                "[Filter] 13. box_blur ({fw}×{fh}, r=6, 2 passes): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );

            let mut px = base_pixels.clone();
            let t = Instant::now();
            sb_gpu
                .apply_gaussian_blur(&mut px, fw, fh, 4.0)
                .expect("apply_gaussian_blur");
            println!(
                "[Filter] 14. gaussian_blur ({fw}×{fh}, sigma=4.0): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );

            let mut px = base_pixels;
            let t = Instant::now();
            sb_gpu
                .apply_filter_chain(
                    &mut px,
                    fw,
                    fh,
                    &[
                        SpatialFilterOp::BoxBlur {
                            radius: 4,
                            passes: 2,
                        },
                        SpatialFilterOp::GaussianBlur { sigma: 3.0 },
                        SpatialFilterOp::MotionBlur {
                            distance: 12.0,
                            dx: 0.8,
                            dy: 0.6,
                            samples: 16,
                        },
                        SpatialFilterOp::EdgeDetect { strength: 1.5 },
                        SpatialFilterOp::ColorLut {
                            size: 17,
                            table: vec![0.5f32; 17 * 17 * 17 * 3],
                        },
                        SpatialFilterOp::Exposure {
                            ev: 0.25,
                            opacity: 0.8,
                        },
                        SpatialFilterOp::BrightnessContrast {
                            brightness: 0.1,
                            contrast: 1.15,
                            opacity: 1.0,
                        },
                        SpatialFilterOp::Saturation {
                            amount: 1.25,
                            opacity: 1.0,
                        },
                        SpatialFilterOp::Vibrance {
                            amount: 0.6,
                            opacity: 1.0,
                        },
                        SpatialFilterOp::WhiteBalance {
                            temperature: 0.25,
                            tint: -0.1,
                            opacity: 1.0,
                        },
                        SpatialFilterOp::Levels {
                            black: 0.04,
                            white: 0.94,
                            gamma: 1.1,
                            channel: 3,
                            opacity: 1.0,
                        },
                        SpatialFilterOp::ColorBalance {
                            shadows: [0.04, 0.0, -0.03],
                            midtones: [0.02, 0.01, -0.01],
                            highlights: [-0.02, 0.0, 0.04],
                            opacity: 0.85,
                        },
                        SpatialFilterOp::SplitToning {
                            shadows: [0.0, 0.03, 0.08],
                            highlights: [0.08, 0.03, 0.0],
                            lo: 0.25,
                            opacity: 0.9,
                        },
                        SpatialFilterOp::Relief {
                            is_alpha_height: false,
                            half_gain: 1.5,
                            lx: 0.7,
                            ly: 0.7,
                            strength: 1.0,
                        },
                        SpatialFilterOp::Sharpen {
                            amount: 0.8,
                            radius: 2,
                        },
                        SpatialFilterOp::Glow {
                            threshold: 0.5,
                            radius: 4,
                            intensity: 0.7,
                        },
                        SpatialFilterOp::HighPass { radius: 3 },
                        SpatialFilterOp::Invert { opacity: 1.0 },
                        SpatialFilterOp::Vignette {
                            origin_minus_cx: -512.0,
                            origin_minus_cy: -512.0,
                            inv_max: 1.0 / 724.08,
                            radius: 0.4,
                            inv_soft: 2.0,
                            strength: 0.75,
                        },
                    ],
                )
                .expect("apply_filter_chain");
            println!(
                "[Chain]  15. 19-stage fused VRAM chain (box->gauss->motion->edge->lut3d->exp->bc->sat->vib->wb->lvl->relief->sharp->glow->hp->inv->vignette, {fw}×{fh}): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );

            let mut rgba8_out = vec![0u8; (fw * fh * 4) as usize];
            let t = Instant::now();
            sb_gpu
                .apply_filter_chain_to_rgba8(
                    &px,
                    fw,
                    fh,
                    &[
                        SpatialFilterOp::GaussianBlur { sigma: 3.0 },
                        SpatialFilterOp::Exposure {
                            ev: 0.25,
                            opacity: 0.8,
                        },
                        SpatialFilterOp::Vignette {
                            origin_minus_cx: -512.0,
                            origin_minus_cy: -512.0,
                            inv_max: 1.0 / 724.08,
                            radius: 0.4,
                            inv_soft: 2.0,
                            strength: 0.75,
                        },
                    ],
                    Some([1.0, 1.0, 1.0, 1.0]),
                    &mut rgba8_out,
                )
                .expect("apply_filter_chain_to_rgba8");
            println!(
                "[Chain]  16. 3-stage fused VRAM chain + RGBA8 quantize (4× smaller readback, {fw}×{fh}): {:.2} ms",
                t.elapsed().as_secs_f64() * 1e3
            );
        }
        Err(e) => println!("[Filter/Spatial] skipped (CPU fallback): {e}"),
    }
}
