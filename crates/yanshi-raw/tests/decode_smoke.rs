//! 解码冒烟（设计 6.1）：合成 DNG（手写 TIFF）经 rawler 真解码 → 帧映射 →

use yanshi_raw::dng_fixture::{write_synthetic_dng, SyntheticDng};
use yanshi_raw::frame::RecordContext;
use yanshi_raw::{decode_bytes, develop, record_context, CfaGrid, CfaPattern, DevelopOptions};

/// 中性场景的夹具：马赛克逐通道 DN 与 AsShotNeutral [0.58, 1, 0.72] 成比例
fn neutral_fixture() -> SyntheticDng {
    let dn = [541u16, 562, 548]; // R, G, B
    SyntheticDng {
        mosaic: (0..64)
            .map(|i| {
                let (x, y) = (i % 8, i / 8);
                let channel = yanshi_raw::CfaPattern::Rggb.channel_at(x, y);
                dn[channel.index()]
            })
            .collect(),
        ..Default::default()
    }
}

#[test]
fn synthetic_dng_decodes_and_develops_end_to_end() {
    let bytes = write_synthetic_dng(&neutral_fixture());
    let decoded = decode_bytes(&bytes).expect("合成 DNG 必须能被 rawler 解码");
    let frame = &decoded.frame;
    assert_eq!((frame.width, frame.height), (8, 8));
    assert_eq!(frame.cfa, CfaGrid::from_bayer(CfaPattern::Rggb));
    assert_eq!(frame.black_levels, vec![512.0; 4]);
    assert_eq!(frame.white_levels, vec![16383.0; 4]);
    let wb = frame.wb_multipliers.expect("应有 WB 乘子");
    assert!((wb[0] - 1.0 / 0.58).abs() < 1e-4, "wb={wb:?}");
    assert!((wb[1] - 1.0).abs() < 1e-6, "wb={wb:?}");
    assert!((wb[2] - 1.0 / 0.72).abs() < 1e-4, "wb={wb:?}");
    assert_eq!(frame.color_matrices.len(), 2);
    assert_eq!(frame.color_matrices[0].illuminant_kelvin, Some(2856.0));
    assert_eq!(frame.color_matrices[1].illuminant_kelvin, Some(6504.0));
    assert_eq!(decoded.file_meta.make.as_deref(), Some("YanshiFixture"));
    assert_eq!(decoded.file_meta.model.as_deref(), Some("Synthetic One"));
    assert_eq!(decoded.file_meta.source_format, "tiff");
    let out = develop(frame, &DevelopOptions::default(), &record_context(&decoded)).unwrap();
    let v = 50.0f32 / (16383.0 - 512.0);
    assert!((out.width, out.height) == (8, 8));
    for (i, &value) in out.rgb_linear.iter().enumerate() {
        assert!((value - v).abs() < 1e-5, "分量 {i} 应为 {v}，实得 {value}");
    }
    assert_eq!(out.record.decoder_name, "rawler");
    assert!(!out.record.decoder_version.is_empty());
    assert_eq!(
        out.record.wb_multipliers[1], 1.0,
        "重归一化后 G 必须是 min=1 的那个"
    );
}

#[test]
fn active_area_crop_remaps_cfa_and_black_phases() {
    let spec = SyntheticDng {
        width: 10,
        height: 10,
        mosaic: vec![1024; 100],
        active_area: Some([1, 1, 9, 9]),
        black_levels: [(100, 1), (200, 1), (300, 1), (400, 1)],
        ..Default::default()
    };
    let bytes = write_synthetic_dng(&spec);
    let decoded = decode_bytes(&bytes).expect("带 ActiveArea 的 DNG 必须可解");
    let frame = &decoded.frame;
    assert_eq!((frame.width, frame.height), (8, 8));
    assert_eq!(
        frame.cfa,
        CfaGrid::from_bayer(CfaPattern::Rggb),
        "裁后 CFA 必须回到 ActiveArea 口径的 RGGB"
    );
    assert_eq!(
        frame.black_levels,
        vec![400.0, 300.0, 200.0, 100.0],
        "裁剪原点 (1,1) 时四相位应整体换位"
    );
    let out = develop(frame, &DevelopOptions::default(), &RecordContext::default()).unwrap();
    assert!(out.rgb_linear.iter().all(|&v| v.is_finite() && v >= 0.0));
}

#[test]
fn baseline_exposure_written_but_not_surfaced_by_rawler_0_7_2() {
    let spec = SyntheticDng {
        baseline_exposure: Some((1, 2)),
        ..Default::default()
    };
    let bytes = write_synthetic_dng(&spec);
    let decoded = decode_bytes(&bytes).expect("带 BaselineExposure 的 DNG 必须可解");
    assert_eq!(
        decoded.frame.baseline_exposure_ev, None,
        "rawler 0.7.2 不应能给出 BaselineExposure；若此断言变红，说明新版已暴露——请接上 decode 并更新缺口清单"
    );
    let out = develop(
        &decoded.frame,
        &DevelopOptions::default(),
        &RecordContext::default(),
    )
    .unwrap();
    assert_eq!(out.record.baseline_exposure_ev, 0.0);
    assert!(
        out.notes.iter().any(|n| n.contains("BaselineExposure")),
        "注记必须交代 BaselineExposure 不可得，实得 {:?}",
        out.notes
    );
}

#[test]
fn garbage_bytes_fail_loudly_not_panic() {
    assert!(decode_bytes(b"definitely not a raw file").is_err());
    assert!(decode_bytes(&[]).is_err());
    let mut fake_tiff = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
    fake_tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    assert!(decode_bytes(&fake_tiff).is_err());
}
