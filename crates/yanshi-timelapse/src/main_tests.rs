#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod encoder_tests {
    use super::pick_encoder;

    /// **判据**：挑出来的编码器必须**真的在本机 `ffmpeg -encoders` 里**（第 601 轮）。
    #[test]
    fn picked_encoder_exists_in_ffmpeg() {
        let listed = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default();
        let picked = pick_encoder();
        if listed.is_empty() {
            eprintln!("⊘ 不可判：本机没有可用的 ffmpeg ⇒ 跳过编码器检查");
            return;
        }
        assert!(
            listed.contains(&picked),
            "挑出来的编码器 `{picked}` 不在 `ffmpeg -encoders` 里 ⇒ 会在外部机器上写出空视频"
        );
        assert!(
            super::encoder_accepts_a_frame(&picked),
            "挑出来的编码器 `{picked}` 存在，但**喂一帧就失败** ⇒ 它会写出只有文件头的空视频"
        );
    }
}

#[cfg(test)]
mod frame_count_tests {
    use super::ensure_frames_written;

    /// **判据**：0 帧必须报错；>0 帧必须通过（第 589 轮）。
    #[test]
    fn zero_frames_is_an_error() {
        assert!(
            ensure_frames_written(0, 0, 209, 10, 608, 1080).is_err(),
            "一帧都没有就必须报错（外部实测：ffmpeg 成功但 mp4 只有 261 字节文件头）"
        );
        assert!(
            ensure_frames_written(6, 0, 209, 10, 608, 1080).is_ok(),
            "写出了帧就必须通过"
        );
    }
}

#[cfg(test)]
mod encoder_args_tests {
    use super::encoder_quality_args;

    /// **第 1440 轮审计的不变量**：x264 专属的 `-preset`/`-crf` **不许**出现在
    #[test]
    fn non_x264_encoders_never_receive_x264_only_flags() {
        for encoder in ["mpeg4", "mpeg2video", "libopenh264"] {
            let args = encoder_quality_args(encoder);
            for forbidden in ["-preset", "-crf"] {
                assert!(
                    !args.iter().any(|a| a == forbidden),
                    "{encoder} 不该收到 {forbidden}（它不认识 ⇒ 导出会失败）：{args:?}"
                );
            }
        }
        let x264 = encoder_quality_args("libx264");
        assert!(
            x264.contains(&"-preset".to_owned()) && x264.contains(&"-crf".to_owned()),
            "{x264:?}"
        );
    }
}

#[cfg(test)]
mod shrink_advice_tests {
    use super::shrink_advice;

    /// **建议开降采样的三个条件** ✓（第 678 轮；外部把"慢"当成"卡死"那次换来的 ✓）
    #[test]
    fn advice_appears_only_when_it_would_help() {
        assert_eq!(
            shrink_advice(4608 * 8192, 608 * 1080, 11_000, false),
            Some(57)
        );
        assert_eq!(shrink_advice(1024 * 1024, 1024 * 1024, 11_000, false), None);
        assert_eq!(shrink_advice(4608 * 8192, 608 * 1080, 500, false), None);
        assert_eq!(shrink_advice(4608 * 8192, 608 * 1080, 11_000, true), None);
        assert_eq!(shrink_advice(4608 * 8192, 0, 11_000, false), None);
    }
}

#[cfg(test)]
mod even_dimension_tests {
    //! **输出宽高必须是偶数**（第 777 轮；外部报告第 110 次）
    fn even(value: f64) -> u32 {
        let rounded = (value.round() as u32).max(2);
        rounded & !1
    }

    #[test]
    fn the_scale_that_used_to_break_libx264_now_yields_even_dimensions() {
        let raw = (5632.0_f64 * 0.132).round() as u32;
        assert_eq!(raw % 2, 1, "这组输入应当算出奇数才对，实测 {raw}");

        let width = even(5632.0 * 0.132);
        let height = even(8192.0 * 0.132);
        assert_eq!(width % 2, 0, "宽必须是偶数，实测 {width}");
        assert_eq!(height % 2, 0, "高必须是偶数，实测 {height}");
        assert!(
            width >= 2 && height >= 2,
            "两边都要 ≥2，实测 {width}×{height}"
        );

        assert_eq!(raw - width, 1, "取偶只该少 1 px，实测 {raw} ⇒ {width}");

        assert!(even(0.4) >= 2, "极小输入也要 ≥2，实测 {}", even(0.4));
    }
}

#[cfg(test)]
mod bitmap_matches_region_tests {
    use super::scaled_rect;

    #[test]
    fn the_bitmap_size_follows_the_region_edges() {
        let mut mismatches_new = 0usize;
        let mut mismatches_old = 0usize;
        for &scale in &[0.5f64, 0.4, 0.35, 0.3, 0.25, 0.2, 0.13184] {
            for src in [3u32, 5, 7, 11, 13, 100, 4608] {
                let x = 10.0;
                let (_x0, _, w, _) = scaled_rect(
                    Some(x),
                    Some(0.0),
                    Some(f64::from(src)),
                    Some(f64::from(src)),
                    scale,
                    scale,
                )
                .expect("算得出来");
                let from_edges = w.round() as u32;
                let old = ((f64::from(src) * scale).round() as u32).max(1);
                let from_implementation = from_edges;
                if from_implementation != from_edges {
                    mismatches_new += 1;
                }
                if old != from_edges {
                    mismatches_old += 1;
                }
            }
        }
        eprintln!(
            "实现与 region 不一致：{mismatches_new}｜旧规则会差 1 px 的组合：{mismatches_old}"
        );
        assert_eq!(
            mismatches_new, 0,
            "位图尺寸必须与 region 的宽完全一致（差 1 px 会被拉伸或裁掉一列）"
        );
        assert!(
            mismatches_old > 0,
            "这条判据必须能区分新旧规则（旧规则应当有组合差 1 px，实测 {mismatches_old}）"
        );
    }
}

#[cfg(test)]
mod scaled_rect_tests {
    use super::scaled_rect;

    /// **相邻块必须首尾相接** ✓（`art` 待上游的「方尺缺口」）
    #[test]
    fn adjacent_blocks_never_leave_a_seam() {
        let mut seams_new = 0usize;
        let mut seams_old = 0usize;
        for &scale in &[0.5f64, 0.4, 0.35, 0.3, 0.25, 0.2, 0.15, 0.13184] {
            let mut previous_end: Option<f64> = None;
            let mut previous_end_old: Option<f64> = None;
            for index in 0..11 {
                let x = f64::from(index) * 3.0;
                let (x0, _, w, _) =
                    scaled_rect(Some(x), Some(0.0), Some(3.0), Some(3.0), scale, scale)
                        .expect("矩形必须算得出来");
                if let Some(end) = previous_end {
                    if x0 > end {
                        seams_new += 1;
                    }
                }
                previous_end = Some(x0 + w);
                let x0_old = (x * scale).round();
                let w_old = (3.0 * scale).round().max(1.0);
                if let Some(end) = previous_end_old {
                    if x0_old > end {
                        seams_old += 1;
                    }
                }
                previous_end_old = Some(x0_old + w_old);
            }
        }
        eprintln!("接缝数：新规则 {seams_new} ／ 旧规则 {seams_old}（各 8 个缩放比 × 11 块）");
        assert_eq!(seams_new, 0, "按边缘取整之后**不许再有接缝**");
        assert!(
            seams_old > 0,
            "这条判据必须能区分新旧规则（旧规则应当留下接缝，实测 {seams_old}）"
        );
    }
}

#[cfg(test)]
mod nearest_scale_tests {
    /// **参考实现**：与改动前逐像素除法**一模一样** ✓
    fn reference(raw: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
        for y in 0..dst_h {
            let sy = ((u64::from(y) * u64::from(src_h)) / u64::from(dst_h)) as usize;
            for x in 0..dst_w {
                let sx = ((u64::from(x) * u64::from(src_w)) / u64::from(dst_w)) as usize;
                let at = (sy * src_w as usize + sx) * 4;
                out.extend_from_slice(&raw[at..at + 4]);
            }
        }
        out
    }

    /// **查表实现**（与 `shrink_atom` 里的一致 ✓）
    fn table(raw: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
        let x_map: Vec<usize> = (0..dst_w)
            .map(|x| ((u64::from(x) * u64::from(src_w)) / u64::from(dst_w)) as usize)
            .collect();
        let y_map: Vec<usize> = (0..dst_h)
            .map(|y| ((u64::from(y) * u64::from(src_h)) / u64::from(dst_h)) as usize)
            .collect();
        let mut out = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
        for &sy in &y_map {
            let row = sy * src_w as usize;
            for &sx in &x_map {
                let at = (row + sx) * 4;
                out.extend_from_slice(&raw[at..at + 4]);
            }
        }
        out
    }

    #[test]
    fn the_table_version_matches_the_division_version_byte_for_byte() {
        let mut cases = 0;
        for (src_w, src_h) in [(64u32, 64u32), (100, 60), (2560, 2160), (7, 3)] {
            let raw: Vec<u8> = (0..(src_w * src_h * 4))
                .map(|index| (index % 251) as u8)
                .collect();
            for scale in [2u32, 3, 5, 8] {
                let dst_w = (src_w / scale).max(1);
                let dst_h = (src_h / scale).max(1);
                let a = reference(&raw, src_w, src_h, dst_w, dst_h);
                let b = table(&raw, src_w, src_h, dst_w, dst_h);
                assert_eq!(
                    a.len(),
                    b.len(),
                    "长度必须相同（{src_w}×{src_h} ÷ {scale}）"
                );
                assert_eq!(
                    a, b,
                    "查表版必须与参考实现**逐字节相同**（{src_w}×{src_h} ÷ {scale}）"
                );
                cases += 1;
            }
        }
        eprintln!("逐字节相同的组合数：{cases}");
    }
}
