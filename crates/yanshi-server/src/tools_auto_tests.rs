use super::*;
use yanshi_render::stats::ImageStats;

/// 手工 ImageStats（只填估计器读的字段；其余为零）。
fn stats_with(mut fill: impl FnMut(&mut ImageStats)) -> ImageStats {
    let mut stats = ImageStats {
        width: 64,
        height: 48,
        count: 3072,
        luma_p01: 0,
        luma_p1: 0,
        luma_p5: 0,
        luma_p25: 0,
        luma_p50: 128,
        luma_p75: 0,
        luma_p95: 255,
        luma_p99: 0,
        luma_p999: 0,
        clip_low_ratio: 0.0,
        clip_high_ratio: 0.0,
        channel_clip_high: [0.0; 3],
        linear_p01: 0.0,
        linear_p02: 0.0,
        linear_p5: 0.0,
        linear_p25: 0.0,
        linear_p50: 0.0,
        linear_p95: 0.0,
        linear_p99: 0.0,
        linear_p995: 0.0,
        linear_p998: 0.0,
        mean_saturation: 0.3,
        saturation_p90: 0.0,
        hue_histogram: [0.0; 36],
        skin_proxy_ratio: 0.0,
        wb_anchor_count: 1000,
        wb_anchor_band_count: 1000,
        wb_anchor_inlier_ratio: 1.0,
        wb_anchor_chroma_median: [0.0, 0.0],
        wb_anchor_chroma_spread: 0.0,
        wb_anchor_luma_band: (0.02, 0.5),
        dark_mean: 0.0,
        dark_p10: 0.0,
        micro_contrast: 0.04,
        hf_ratio: 0.5,
    };
    fill(&mut stats);
    stats
}

/// 曝光闭式：中位分支与高光护栏分支各取小者（变异：护栏分支
#[test]
fn exposure_closed_form_branches() {
    let no_scene = SceneFlags::default();
    let stats = stats_with(|stats| {
        stats.linear_p50 = 0.03;
        stats.linear_p99 = 0.49;
        stats.linear_p995 = 0.5;
    });
    let (ev, _, rationale, _) = estimate_exposure(&stats, &no_scene);
    assert!(
        (ev - 1.9f32.log2()).abs() < 1e-4,
        "中位分支应取 1.9，实得 {ev}"
    );
    assert!(
        rationale.contains("护栏锚 P99.5=0.5000"),
        "宽亮区应沿用 P99.5 作锚，实得：{rationale}"
    );
    let stats = stats_with(|stats| {
        stats.linear_p50 = 0.06;
        stats.linear_p99 = 0.9;
        stats.linear_p995 = 0.99;
    });
    let (ev, _, rationale, _) = estimate_exposure(&stats, &no_scene);
    assert!(
        (ev - 1.0556f32.log2()).abs() < 1e-3,
        "触顶回退后护栏分支应取 1.0556，实得 {ev}"
    );
    assert!(
        rationale.contains("P99（P99.5 已触顶回退）"),
        "rationale 应点名回退锚，实得：{rationale}"
    );
    let stats = stats_with(|stats| {
        stats.linear_p50 = 0.0464;
        stats.linear_p99 = 0.586;
        stats.linear_p995 = 0.6874;
    });
    let (ev, _, rationale, _) = estimate_exposure(&stats, &no_scene);
    assert!(
        (ev - 1.621f32.log2()).abs() < 1e-3,
        "小亮斑回退后护栏分支应取 1.621，实得 {ev}"
    );
    assert!(
        rationale.contains("顶部亮斑孤立"),
        "rationale 应点名小亮斑回退，实得：{rationale}"
    );
    let stats = stats_with(|stats| {
        stats.linear_p50 = 0.0054;
        stats.linear_p99 = 0.2931;
        stats.linear_p995 = 0.5630;
    });
    let (ev, _, rationale, _) = estimate_exposure(&stats, &no_scene);
    assert!(
        (ev - 1.6874f32.log2()).abs() < 1e-3,
        "长尾应沿用 P99.5 作锚，护栏分支应取 1.6874，实得 {ev}"
    );
    assert!(
        rationale.contains("护栏锚 P99.5=0.5630"),
        "长尾应沿用 P99.5 作锚，实得：{rationale}"
    );
}

/// 色阶取曝光缩放后百分位：同一统计、两个 ev ⇒ 黑白点跟着动
#[test]
fn levels_follow_exposure_scaling() {
    let stats = stats_with(|stats| {
        stats.linear_p01 = 0.02;
        stats.linear_p998 = 0.9;
    });
    let (black0, white0, _, _) =
        estimate_levels(&stats, 0.0, Confidence::High).expect("非恒等应落成");
    let (black1, white1, _, _) =
        estimate_levels(&stats, 1.0, Confidence::High).expect("非恒等应落成");
    assert!(
        (black0 - 0.1517).abs() < 1e-4,
        "ev=0 时黑点应为显示 0.1517（线性 0.02），实得 {black0}"
    );
    assert!(
        (white0 - 0.9547).abs() < 1e-4,
        "ev=0 时白点应为显示 0.9547（线性 0.9），实得 {white0}"
    );
    assert!(
        (black1 - 0.2209).abs() < 1e-4,
        "ev=1 时黑点应为显示 0.2209（线性 0.04），实得 {black1}"
    );
    assert!(
        (white1 - 1.0).abs() < 1e-6,
        "ev=1 时白点应钳到 1.0，实得 {white1}"
    );
}

/// 白平衡反推：目标增益 ⇒ (T, Ti) ⇒ 内核增益与目标差 < 0.01。
#[test]
fn wb_inversion_reproduces_kernel_gains() {
    let target = [1.1073f32, 0.9966, 0.9060];
    let (temperature, tint) = invert_wb_gains(target);
    assert!(
        (temperature - 0.286).abs() < 0.002 && (tint - 0.017).abs() < 0.002,
        "分轴反解应 ≈ (0.286, 0.017)，实得 ({temperature:.4}, {tint:.4})"
    );
    let gains = [
        1.0 + 0.35 * temperature + 0.15 * tint,
        1.0 - 0.15 * tint,
        1.0 - 0.35 * temperature + 0.15 * tint,
    ];
    for channel in 0..3 {
        assert!(
            (gains[channel] - target[channel]).abs() < 0.01,
            "通道 {channel} 修正后增益 {} 与目标 {} 差超 0.01",
            gains[channel],
            target[channel]
        );
    }
    assert!(
        (gains[0] - gains[2] - (target[0] - target[2])).abs() < 0.01,
        "R−B 差应保持"
    );
}

/// 白平衡锚点质量触发 ⇒ 置信低 + 收缩权重进 rationale（C1 阶段 1：
#[test]
fn wb_anchor_quality_trigger_shrinks() {
    let base = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -0.2231];
    });
    let scene = SceneFlags::default();
    let (t0, ti0, confidence0, _) = match estimate_wb(&base, &scene) {
        WbOutcome::Applied(temperature, tint, confidence, rationale) => {
            (temperature, tint, confidence, rationale)
        }
        WbOutcome::Skipped(reason) => panic!("门上统计应落成，实得跳过：{reason}"),
    };
    assert_eq!(confidence0, Confidence::High, "散布 0 时应 high");
    assert!(
        (t0 - (-0.317)).abs() < 0.01 && (ti0 - 0.371).abs() < 0.01,
        "门上统计输出应 ≈ (−0.317, 0.371)，实得 ({t0:.3}, {ti0:.3})"
    );
    let wide = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -0.2231];
        stats.wb_anchor_chroma_spread = 0.3;
    });
    let (confidence, rationale) = match estimate_wb(&wide, &scene) {
        WbOutcome::Applied(_, _, confidence, rationale) => (confidence, rationale),
        WbOutcome::Skipped(reason) => panic!("散布大应 low 落成、不是跳过，实得跳过：{reason}"),
    };
    assert_eq!(confidence, Confidence::Low, "散布 0.3 应触发低置信");
    assert!(
        rationale.contains("权重 0.5") && rationale.contains("锚点质量低"),
        "rationale 应点名锚点质量低与收缩权重，实得：{rationale}"
    );
}

/// 场景收缩无隐藏台阶：同置信域内统计微扰 ⇒ 曝光输出微扰
#[test]
fn scene_shrinkage_no_hidden_steps() {
    let scene = SceneFlags::default();
    let base = stats_with(|stats| {
        stats.linear_p50 = 0.06;
        stats.linear_p99 = 0.49;
        stats.linear_p995 = 0.5;
    });
    let perturbed = stats_with(|stats| {
        stats.linear_p50 = 0.061;
        stats.linear_p99 = 0.49;
        stats.linear_p995 = 0.5;
    });
    let (ev0, _, _, _) = estimate_exposure(&base, &scene);
    let (ev1, _, _, _) = estimate_exposure(&perturbed, &scene);
    assert!(
        (ev1 - ev0).abs() < 0.05,
        "P50 微扰 0.001 时 ev 应微扰，实得 {ev0} → {ev1}"
    );
    let mono = stats_with(|stats| {
        stats.mean_saturation = 0.01;
    });
    let mono_scene = classify_scene(&mono);
    assert!(mono_scene.monochrome, "S̄=0.01 应判单色");
    let wb = estimate_wb(&mono, &mono_scene);
    assert!(matches!(wb, WbOutcome::Skipped(_)), "单色时白平衡应跳过");
    let inputs = EstimateInputs {
        stats: &mono,
        noise_sigma: None,
        iso: None,
    };
    let plan = plan_auto(
        &inputs,
        &GROUPS
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>(),
    );
    let skipped = plan
        .skipped
        .iter()
        .find(|entry| entry.object_id == "auto_white_balance")
        .expect("单色时白平衡应有 skipped 项");
    assert!(!skipped.reason.is_empty(), "跳过原因不许为空");
}

/// 饱和度底稿修正：S̄=0.55 时 saturation 应为 1.0 + 负向修正
#[test]
fn saturation_is_multiplier_not_delta() {
    let stats = stats_with(|stats| {
        stats.mean_saturation = 0.55;
    });
    let (_, saturation, _) = estimate_color(&stats, &SceneFlags::default());
    assert!(
        (saturation - 0.928).abs() < 1e-4,
        "S̄=0.55 时 saturation 应为 0.928（乘子口径），实得 {saturation}"
    );
    assert!((0.7..=1.0).contains(&saturation), "乘子应在 [0.7, 1.0] 内");
}

/// 细节公式形：E 低于目标 ⇒ clarity 为正且在域内；E 高于目标
#[test]
fn detail_formula_shape() {
    let low_e = stats_with(|stats| {
        stats.micro_contrast = 0.02;
        stats.hf_ratio = 0.25;
    });
    let (clarity, texture, _, _) = estimate_detail(&low_e, &SceneFlags::default());
    let clarity = clarity.expect("E=0.02 非平坦应估出");
    assert!(
        (clarity - 0.125).abs() < 1e-6,
        "clarity 应为 0.125，实得 {clarity}"
    );
    let texture = texture.expect("非平坦应估出");
    assert!(
        (texture - 0.125).abs() < 1e-6,
        "texture 应为 0.125，实得 {texture}"
    );
    let flat = stats_with(|stats| {
        stats.micro_contrast = 0.0;
    });
    let (clarity, texture, _, _) = estimate_detail(&flat, &SceneFlags::default());
    assert!(
        clarity.is_none() && texture.is_none(),
        "平坦时细节两项应跳过"
    );
}

/// 缺省曝光豁免判定：名 + 类型 + ev 三者全匹配才豁免。
#[test]
fn raw_default_exposure_predicate() {
    let name = RAW_DEFAULT_EXPOSURE_NAME;
    let untouched = json!({
        "adjustment_type": "exposure",
        "name": name,
        "params": {"ev": 0.5},
    });
    assert!(
        is_raw_default_exposure(ObjectType::Adjustment, &untouched),
        "未动过的缺省对象应豁免"
    );
    let already_zeroed = json!({
        "adjustment_type": "exposure",
        "name": name,
        "params": {"ev": 0.0},
    });
    assert!(
        is_raw_default_exposure(ObjectType::Adjustment, &already_zeroed),
        "已被 auto 置零过的同一对象重跑时仍应豁免"
    );
    let edited = json!({
        "adjustment_type": "exposure",
        "name": name,
        "params": {"ev": 0.8},
    });
    assert!(
        !is_raw_default_exposure(ObjectType::Adjustment, &edited),
        "改过 ev 的缺省对象应视为人工（变异：豁免条件丢掉 ev 检查即红）"
    );
    let renamed = json!({
        "adjustment_type": "exposure",
        "name": "我自己调的曝光",
        "params": {"ev": 0.5},
    });
    assert!(
        !is_raw_default_exposure(ObjectType::Adjustment, &renamed),
        "换过名的同值对象应视为人工"
    );
    let wrong_type = json!({
        "adjustment_type": "exposure",
        "name": name,
        "params": {"ev": 0.5},
    });
    assert!(
        !is_raw_default_exposure(ObjectType::Filter, &wrong_type),
        "滤镜类型即使名与值全中也不豁免"
    );
}

/// Y-05：缺省白平衡豁免判定：名 + 类型 + params==存值/(0, 0)
#[test]
fn raw_default_white_balance_predicate() {
    let name = RAW_DEFAULT_WB_NAME;
    let untouched = json!({
        "adjustment_type": "white_balance",
        "name": name,
        "params": {"temperature": -0.276, "tint": 0.067},
        "raw_default_wb": {"temperature": -0.276, "tint": 0.067},
    });
    assert!(
        is_raw_default_white_balance(ObjectType::Adjustment, &untouched),
        "未动过的缺省对象（params == 存值）应豁免"
    );
    let already_zeroed = json!({
        "adjustment_type": "white_balance",
        "name": name,
        "params": {"temperature": 0.0, "tint": 0.0},
        "raw_default_wb": {"temperature": -0.276, "tint": 0.067},
    });
    assert!(
        is_raw_default_white_balance(ObjectType::Adjustment, &already_zeroed),
        "已被 auto 置零过的同一对象重跑时仍应豁免（存值还在）"
    );
    let edited = json!({
        "adjustment_type": "white_balance",
        "name": name,
        "params": {"temperature": -0.1, "tint": 0.067},
        "raw_default_wb": {"temperature": -0.276, "tint": 0.067},
    });
    assert!(
        !is_raw_default_white_balance(ObjectType::Adjustment, &edited),
        "改过 params 的缺省对象应视为人工（变异：豁免条件丢掉存值比对即红）"
    );
    let no_marker = json!({
        "adjustment_type": "white_balance",
        "name": name,
        "params": {"temperature": -0.276, "tint": 0.067},
    });
    assert!(
        !is_raw_default_white_balance(ObjectType::Adjustment, &no_marker),
        "没有存值的同名对象不豁免（名 + 类型 alone 不够）"
    );
    let renamed = json!({
        "adjustment_type": "white_balance",
        "name": "我自己调的白平衡",
        "params": {"temperature": -0.276, "tint": 0.067},
        "raw_default_wb": {"temperature": -0.276, "tint": 0.067},
    });
    assert!(
        !is_raw_default_white_balance(ObjectType::Adjustment, &renamed),
        "换过名的同值对象应视为人工"
    );
    let wrong_type = json!({
        "adjustment_type": "white_balance",
        "name": name,
        "params": {"temperature": -0.276, "tint": 0.067},
        "raw_default_wb": {"temperature": -0.276, "tint": 0.067},
    });
    assert!(
        !is_raw_default_white_balance(ObjectType::Filter, &wrong_type),
        "滤镜类型即使名与值全中也不豁免"
    );
}

/// T_mid 标定（C5-6）：01244 实测数（P50=0.0438、P99.5=0.2612、
#[test]
fn t_mid_recalibrated_mid_branch() {
    let stats = stats_with(|stats| {
        stats.linear_p50 = 0.0438;
        stats.linear_p99 = 0.25;
        stats.linear_p995 = 0.2612;
    });
    let (ev, _, _, _) = estimate_exposure(&stats, &SceneFlags::default());
    assert!(
        (ev - 2.0548f32.log2()).abs() < 1e-3,
        "T_mid=0.09 时中位分支应取 2.055，实得 {ev}"
    );
}

/// 去雾上限止血（C3/A-04）：01242 实测 dark_mean=0.224 ⇒ 均值公式
#[test]
fn dehaze_cap_bounds_systematic_overuse() {
    let indoor = stats_with(|stats| {
        stats.dark_mean = 0.224;
        stats.dark_p10 = 0.027;
    });
    let (_, _, dehaze, rationale) = estimate_detail(&indoor, &SceneFlags::default());
    assert!(
        (dehaze - 0.15).abs() < 1e-6,
        "室内 dark_mean=0.224 时 dehaze 应钳到上限 0.15，实得 {dehaze}"
    );
    assert!(
        rationale.contains("暗通道均值 0.224"),
        "rationale 应点名暗通道均值，实得：{rationale}"
    );
    let street = stats_with(|stats| {
        stats.dark_mean = 0.072;
        stats.dark_p10 = 0.004;
    });
    let (_, _, kept, _) = estimate_detail(&street, &SceneFlags::default());
    assert!(
        (kept - 0.0384).abs() < 1e-4,
        "colorcast dark_mean=0.072 时 dehaze 应保持 0.0384（road 门所依），实得 {kept}"
    );
    let clear = stats_with(|stats| {
        stats.dark_mean = 0.04;
        stats.dark_p10 = 0.01;
    });
    let (_, _, zero, _) = estimate_detail(&clear, &SceneFlags::default());
    assert!(
        zero == 0.0,
        "dark_mean 在触发点 0.04 时 dehaze 应为 0，实得 {zero}"
    );
}

/// 暖调豁免（A-05）：S̄=0.55 且暖色相占多数 ⇒ saturation 留 1.0；
#[test]
fn warm_exemption_skips_saturation_cut() {
    let warm = stats_with(|stats| {
        stats.mean_saturation = 0.55;
        stats.hue_histogram[3] = 0.9;
    });
    let (_, saturation, rationale) = estimate_color(&warm, &SceneFlags::default());
    assert!(
        (saturation - 1.0).abs() < 1e-6,
        "暖调 S̄=0.55 时 saturation 应豁免留 1.0，实得 {saturation}"
    );
    assert!(
        rationale.contains("暖调豁免"),
        "rationale 应点名暖调豁免，实得：{rationale}"
    );
    let cool = stats_with(|stats| {
        stats.mean_saturation = 0.55;
        stats.hue_histogram[20] = 0.9;
    });
    let (_, saturation, _) = estimate_color(&cool, &SceneFlags::default());
    assert!(
        (saturation - 0.928).abs() < 1e-4,
        "冷调 S̄=0.55 时 saturation 应回落到 0.928，实得 {saturation}"
    );
}

/// 护栏 §6.4-1（C1 阶段 1 改写）：01242 实测锚点色度（旧 p2.5
#[test]
fn wb_guardrail_both_gates_skip() {
    let stats = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.1823, -0.5108];
        stats.wb_anchor_count = 50;
        stats.wb_anchor_band_count = 60;
        stats.wb_anchor_inlier_ratio = 50.0 / 60.0;
    });
    let reason = match estimate_wb(&stats, &SceneFlags::default()) {
        WbOutcome::Skipped(reason) => reason,
        WbOutcome::Applied(temperature, tint, _, _) => {
            panic!("01242 锚点 + 饱和反解应跳过，实得落成 ({temperature:.3}, {tint:.3})")
        }
    };
    assert!(
        reason.contains("G2") && reason.contains("顶到钳制边"),
        "跳过原因须点名 G2 与钳制饱和，实得：{reason}"
    );
    assert!(
        reason.contains("锚点数 50"),
        "跳过原因须写明锚点过小事实，实得：{reason}"
    );
    let inputs = EstimateInputs {
        stats: &stats,
        noise_sigma: None,
        iso: None,
    };
    let plan = plan_auto(
        &inputs,
        &GROUPS
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>(),
    );
    assert!(
        !plan
            .objects
            .iter()
            .any(|object| object.object_id == "auto_white_balance"),
        "双触跳过时不许落成白平衡对象"
    );
    let skipped = plan
        .skipped
        .iter()
        .find(|entry| entry.object_id == "auto_white_balance")
        .expect("双触跳过时白平衡应有 skipped 项");
    assert!(
        skipped.reason.contains("G2") && skipped.reason.contains("顶到钳制边"),
        "响应里的跳过原因须点名 G2 与钳制饱和，实得：{}",
        skipped.reason
    );
}

/// 护栏 §6.4-2：锚点质量好 + 反解双顶钳制边 ⇒ G2 单触 ⇒ 强制
#[test]
fn wb_guardrail_clamp_only_forces_low_quarter_weight() {
    let stats = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -1.2040];
    });
    let (temperature, tint, confidence, rationale) =
        match estimate_wb(&stats, &SceneFlags::default()) {
            WbOutcome::Applied(temperature, tint, confidence, rationale) => {
                (temperature, tint, confidence, rationale)
            }
            WbOutcome::Skipped(reason) => panic!("G2 单触应落成，实得跳过：{reason}"),
        };
    assert_eq!(confidence, Confidence::Low, "G2 单触应强制 low");
    assert!(
        (temperature - (-0.2125)).abs() < 1e-6,
        "G2 单触温度应为 −0.85 × 0.25 = −0.2125，实得 {temperature}"
    );
    assert!(
        (tint - 0.2125).abs() < 1e-6,
        "G2 单触 tint 应为 0.85 × 0.25 = 0.2125，实得 {tint}"
    );
    assert!(
        rationale.contains("G2") && rationale.contains("权重 0.25"),
        "rationale 应点名 G2 与权重 0.25，实得：{rationale}"
    );
}

/// 护栏 G1 的阶段 1 形态：锚点集过小（< 100）、反解未饱和 ⇒
#[test]
fn wb_guardrail_anchor_only_forces_low_half_weight() {
    let stats = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [-0.1178, -0.1178];
        stats.wb_anchor_count = 50;
        stats.wb_anchor_band_count = 50;
        stats.wb_anchor_inlier_ratio = 1.0;
    });
    let (temperature, tint, confidence, rationale) =
        match estimate_wb(&stats, &SceneFlags::default()) {
            WbOutcome::Applied(temperature, tint, confidence, rationale) => {
                (temperature, tint, confidence, rationale)
            }
            WbOutcome::Skipped(reason) => panic!("G1 单触应落成，实得跳过：{reason}"),
        };
    assert_eq!(confidence, Confidence::Low, "小锚点单触应强制 low");
    assert!(
        temperature.abs() < 1e-6,
        "小锚点单触温度应 ≈ 0，实得 {temperature}"
    );
    assert!(
        (tint - 0.196).abs() < 0.002,
        "小锚点单触 tint 应 ≈ 0.392 × 0.5 = 0.196，实得 {tint}"
    );
    assert!(
        rationale.contains("锚点质量低") && rationale.contains("权重 0.5"),
        "rationale 应点名锚点质量低与权重 0.5，实得：{rationale}"
    );
}

/// 护栏 × 舞台（§6.3）：stage 收缩与护栏收缩取更小者，不许叠加。
#[test]
fn wb_guardrail_stage_takes_min_weight() {
    let stats = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -1.2040];
    });
    let stage = SceneFlags {
        stage: true,
        ..SceneFlags::default()
    };
    let (temperature, tint, rationale) = match estimate_wb(&stats, &stage) {
        WbOutcome::Applied(temperature, tint, _, rationale) => (temperature, tint, rationale),
        WbOutcome::Skipped(reason) => panic!("G2 单触 + 舞台应落成，实得跳过：{reason}"),
    };
    assert!(
        (temperature - (-0.2125)).abs() < 1e-6 && (tint - 0.2125).abs() < 1e-6,
        "min(0.25, 0.5) 应为 0.25 ⇒ (−0.2125, 0.2125)，实得 ({temperature}, {tint})"
    );
    assert!(
        rationale.contains("与护栏取更小者"),
        "rationale 应点名取更小者，实得：{rationale}"
    );
    let low_stats = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -0.2231];
        stats.wb_anchor_chroma_spread = 0.3;
    });
    let (temperature, tint) = match estimate_wb(&low_stats, &stage) {
        WbOutcome::Applied(temperature, tint, _, _) => (temperature, tint),
        WbOutcome::Skipped(reason) => {
            panic!("质量低 + 舞台低（未饱和）应落成，实得跳过：{reason}")
        }
    };
    assert!(
        (temperature - (-0.0635)).abs() < 0.002 && (tint - 0.0743).abs() < 0.002,
        "min(0.5, 0.2) 应为 0.2 ⇒ (−0.317, 0.371) × 0.2，实得 ({temperature}, {tint})"
    );
    let saturated_low = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -1.2040];
        stats.wb_anchor_chroma_spread = 0.3;
    });
    match estimate_wb(&saturated_low, &stage) {
        WbOutcome::Skipped(reason) => assert!(
            reason.contains("G2") && reason.contains("顶到钳制边"),
            "跳过原因须点名 G2 与钳制饱和，实得：{reason}"
        ),
        WbOutcome::Applied(temperature, tint, _, _) => {
            panic!("G2 + 锚点质量低应跳过，实得落成 ({temperature:.3}, {tint:.3})")
        }
    };
}

/// R5 `wb_sodium_no_clamp_high_confidence`：钠灯合成统计（B 锚点
#[test]
fn wb_sodium_no_clamp_high_confidence() {
    let empty = stats_with(|stats| {
        stats.wb_anchor_count = 0;
        stats.wb_anchor_band_count = 5000;
        stats.wb_anchor_inlier_ratio = 0.0;
    });
    let reason = match estimate_wb(&empty, &SceneFlags::default()) {
        WbOutcome::Skipped(reason) => reason,
        WbOutcome::Applied(temperature, tint, confidence, _) => panic!(
            "钠灯空锚点应跳过，实得落成 ({temperature:.3}, {tint:.3}) 置信 {}",
            confidence.as_str()
        ),
    };
    assert!(
        reason.contains("wb_no_neutral_anchor"),
        "钠灯空锚点跳过原因须点名 wb_no_neutral_anchor，实得：{reason}"
    );
    let saturated = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -2.9957];
    });
    let (temperature, tint, confidence, rationale) =
        match estimate_wb(&saturated, &SceneFlags::default()) {
            WbOutcome::Applied(temperature, tint, confidence, rationale) => {
                (temperature, tint, confidence, rationale)
            }
            WbOutcome::Skipped(reason) => {
                panic!("锚点质量好时饱和应 low 落成，实得跳过：{reason}")
            }
        };
    assert_eq!(confidence, Confidence::Low, "饱和反解不许报 high");
    assert!(
        (temperature - (-0.2125)).abs() < 1e-6 && (tint - 0.2125).abs() < 1e-6,
        "饱和应为 (−0.85, 0.85) × 0.25，实得 ({temperature:.3}, {tint:.3})"
    );
    assert!(
        rationale.contains("G2") && rationale.contains("权重 0.25"),
        "rationale 应点名 G2 与权重 0.25，实得：{rationale}"
    );
}

/// R7 `wb_confidence_uses_anchor_set`：同一统计、锚点质量连续变化
#[test]
fn wb_confidence_uses_anchor_set() {
    let base = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -0.2231];
    });
    let perturbed = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0488, -0.2231];
    });
    let (t0, ti0, confidence0, _) = match estimate_wb(&base, &SceneFlags::default()) {
        WbOutcome::Applied(temperature, tint, confidence, rationale) => {
            (temperature, tint, confidence, rationale)
        }
        WbOutcome::Skipped(reason) => panic!("门上统计应落成，实得跳过：{reason}"),
    };
    assert_eq!(confidence0, Confidence::High, "门上统计应 high");
    assert!(
        (t0 - (-0.317)).abs() < 0.01 && (ti0 - 0.371).abs() < 0.01,
        "门上统计输出应 ≈ (−0.317, 0.371)，实得 ({t0:.3}, {ti0:.3})"
    );
    let (t1, ti1, _, _) = match estimate_wb(&perturbed, &SceneFlags::default()) {
        WbOutcome::Applied(temperature, tint, confidence, rationale) => {
            (temperature, tint, confidence, rationale)
        }
        WbOutcome::Skipped(reason) => panic!("微扰统计应落成，实得跳过：{reason}"),
    };
    assert!(
        (t1 - t0).abs() < 0.15 && (ti1 - ti0).abs() < 0.15,
        "锚点微扰时输出应微扰，实得 ({t0:.3}, {ti0:.3}) → ({t1:.3}, {ti1:.3})"
    );
    assert!(
        (t1 - t0).abs() > 1e-6 || (ti1 - ti0).abs() > 1e-6,
        "输出须随锚点变化（常量估计即红）"
    );
    let above = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -0.2231];
        stats.wb_anchor_count = 1000;
    });
    let below = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.0, -0.2231];
        stats.wb_anchor_count = 50;
        stats.wb_anchor_band_count = 50;
        stats.wb_anchor_inlier_ratio = 1.0;
    });
    let (_, _, confidence_above, _) = match estimate_wb(&above, &SceneFlags::default()) {
        WbOutcome::Applied(temperature, tint, confidence, rationale) => {
            (temperature, tint, confidence, rationale)
        }
        WbOutcome::Skipped(reason) => panic!("门上统计应落成，实得跳过：{reason}"),
    };
    assert_eq!(confidence_above, Confidence::High, "门上应 high");
    let (temperature_below, tint_below, confidence_below, rationale_below) =
        match estimate_wb(&below, &SceneFlags::default()) {
            WbOutcome::Applied(temperature, tint, confidence, rationale) => {
                (temperature, tint, confidence, rationale)
            }
            WbOutcome::Skipped(reason) => {
                panic!("小锚点应 low 落成、不是跳过，实得跳过：{reason}")
            }
        };
    assert_eq!(
        confidence_below,
        Confidence::Low,
        "越过锚点数下限应强制 low"
    );
    assert!(
        rationale_below.contains("锚点质量低"),
        "越过锚点数下限时 rationale 应点名锚点质量低，实得：{rationale_below}"
    );
    assert!(
        (temperature_below - (-0.159)).abs() < 0.002 && (tint_below - 0.186).abs() < 0.002,
        "小锚点应为 (−0.317, 0.371) × 0.5，实得 ({temperature_below:.3}, {tint_below:.3})"
    );
}

/// R6 `wb_decoupled_axes`（C1 阶段 2，S3 落地）：合成锚点（R/B 证据
#[test]
fn wb_decoupled_axes_r6() {
    let stats = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.2, -0.2];
    });
    let (temperature, tint, confidence, rationale) =
        match estimate_wb(&stats, &SceneFlags::default()) {
            WbOutcome::Applied(temperature, tint, confidence, rationale) => {
                (temperature, tint, confidence, rationale)
            }
            WbOutcome::Skipped(reason) => panic!("R6 锚点应落成，实得跳过：{reason}"),
        };
    assert_eq!(
        confidence,
        Confidence::High,
        "R6 锚点质量好且未饱和，应 high"
    );
    assert!(
        (temperature - (-0.564)).abs() < 0.002,
        "R6 的 T 应 ≈ −0.564（分轴比值反解），实得 {temperature:.4}"
    );
    assert!(
        tint.abs() < 1e-6,
        "R6 的 Ti 应精确为 0（锚点无 G 方向偏色），实得 {tint:.6}"
    );
    assert!(
        rationale.contains("分轴反解"),
        "rationale 应点名分轴反解，实得：{rationale}"
    );
}

/// S3 分轴权重：T 轴饱和、Ti 轴未饱和时，T 轴收缩 0.25、Ti 轴全额
#[test]
fn wb_decoupled_axes_single_axis_saturation() {
    let stats = stats_with(|stats| {
        stats.wb_anchor_chroma_median = [0.2468, -0.3668];
    });
    let (temperature, tint, confidence, rationale) =
        match estimate_wb(&stats, &SceneFlags::default()) {
            WbOutcome::Applied(temperature, tint, confidence, rationale) => {
                (temperature, tint, confidence, rationale)
            }
            WbOutcome::Skipped(reason) => panic!("单轴饱和应落成，实得跳过：{reason}"),
        };
    assert_eq!(confidence, Confidence::Low, "一轴饱和应强制 low");
    assert!(
        (temperature - (-0.2125)).abs() < 1e-6,
        "饱和的 T 轴应为 −0.85 × 0.25 = −0.2125，实得 {temperature:.4}"
    );
    assert!(
        (tint - 0.200).abs() < 0.002,
        "未饱和的 Ti 轴应全额 ≈ 0.200，实得 {tint:.4}"
    );
    assert!(
        rationale.contains("T 轴顶到钳制边") && rationale.contains("Ti 轴不受影响"),
        "rationale 应分轴点名 T 轴饱和、Ti 轴不受影响，实得：{rationale}"
    );
}

/// §4.4 合成图断言先行（阶段 2）：已知 (T0, Ti0) 的合成中性渐变
#[test]
fn wb_synthetic_bias_decoupled() {
    fn synthetic_stats(t0: f32, ti0: f32) -> ImageStats {
        let gains = [
            1.0 + 0.35 * t0 + 0.15 * ti0,
            1.0 - 0.15 * ti0,
            1.0 - 0.35 * t0 + 0.15 * ti0,
        ];
        let u = (gains[1] / gains[0]).ln();
        let v = (gains[1] / gains[2]).ln();
        stats_with(|stats| {
            stats.wb_anchor_chroma_median = [u, v];
        })
    }
    let scene = SceneFlags::default();
    let mut worst_moderate = 0.0f32;
    for t0 in [-0.25f32, -0.125, 0.0, 0.125, 0.25] {
        for ti0 in [-0.25f32, -0.125, 0.0, 0.125, 0.25] {
            let stats = synthetic_stats(t0, ti0);
            let (temperature, tint, _, _) = match estimate_wb(&stats, &scene) {
                WbOutcome::Applied(temperature, tint, confidence, rationale) => {
                    (temperature, tint, confidence, rationale)
                }
                WbOutcome::Skipped(reason) => {
                    panic!("合成 ({t0}, {ti0}) 应落成，实得跳过：{reason}")
                }
            };
            let bias_t = (temperature - t0).abs();
            let bias_ti = (tint - ti0).abs();
            worst_moderate = worst_moderate.max(bias_t).max(bias_ti);
            assert!(
                bias_t <= 0.02 && bias_ti <= 0.02,
                "温和档合成 ({t0}, {ti0}) 分轴偏差应 ≤ 0.02，实得 ({temperature:.4}, {tint:.4})"
            );
        }
    }
    assert!(
        worst_moderate > 0.005,
        "温和档最坏偏差应 > 0.005（断言须真的量到分轴偏差，不是恒 0 的安慰剂），实得 {worst_moderate:.4}"
    );
    let mut worst_wide = 0.0f32;
    for t0 in [-0.5f32, -0.3, 0.3, 0.5] {
        for ti0 in [-0.5f32, -0.3, 0.3, 0.5] {
            let stats = synthetic_stats(t0, ti0);
            let (temperature, tint, _, _) = match estimate_wb(&stats, &scene) {
                WbOutcome::Applied(temperature, tint, confidence, rationale) => {
                    (temperature, tint, confidence, rationale)
                }
                WbOutcome::Skipped(reason) => {
                    panic!("合成 ({t0}, {ti0}) 应落成，实得跳过：{reason}")
                }
            };
            let bias_t = (temperature - t0).abs();
            let bias_ti = (tint - ti0).abs();
            worst_wide = worst_wide.max(bias_t).max(bias_ti);
            assert!(
                bias_t <= 0.065 && bias_ti <= 0.065,
                "极值档合成 ({t0}, {ti0}) 分轴偏差应 ≤ 0.065，实得 ({temperature:.4}, {tint:.4})"
            );
        }
    }
    assert!(
        (0.04..0.065).contains(&worst_wide),
        "极值档最坏偏差应落在 [0.04, 0.065]（钉住实测值 0.060），实得 {worst_wide:.4}"
    );
}

/// p3b-2 tone：shadows 触发用曝光前 p25（解耦）。合成：linear_p25
#[test]
fn tone_shadows_uses_pre_exposure_p25() {
    let stats = stats_with(|stats| {
        stats.linear_p25 = 0.015;
        stats.clip_high_ratio = 0.0;
    });
    let (shadows, _, _) = estimate_tone(&stats, 1.0, 0.0, &SceneFlags::default(), Confidence::High);
    assert!(
        shadows > 0.0,
        "曝光前 p25 在触发点下时 shadows 不许为 0，实得 {shadows}"
    );
    assert!(
        (shadows - 0.0593).abs() < 1e-3,
        "shadows 应≈0.0593（曝光前公式），实得 {shadows}"
    );
}

/// p3b-2 tone：highlights 审美压基底 −0.25 + clip 分档附加。
#[test]
fn tone_highlights_aesthetic_base_and_clip_tiers() {
    let no_scene = SceneFlags::default();
    let no_clip = stats_with(|stats| {
        stats.linear_p25 = 0.5;
        stats.clip_high_ratio = 0.0;
    });
    let (_, highlights, _) = estimate_tone(&no_clip, 0.0, 0.0, &no_scene, Confidence::High);
    assert!(
        (highlights + 0.25).abs() < 1e-4,
        "clip=0 时 highlights 应为审美基底 −0.25，实得 {highlights}"
    );
    let mid_clip = stats_with(|stats| {
        stats.linear_p25 = 0.5;
        stats.clip_high_ratio = 0.01;
    });
    let (_, highlights, _) = estimate_tone(&mid_clip, 0.0, 0.0, &no_scene, Confidence::High);
    assert!(
        (highlights + 0.30).abs() < 1e-4,
        "clip=0.01 时 highlights 应为 −0.30，实得 {highlights}"
    );
    let high_clip = stats_with(|stats| {
        stats.linear_p25 = 0.5;
        stats.clip_high_ratio = 0.0725;
    });
    let (_, highlights, _) = estimate_tone(&high_clip, 0.0, 0.0, &no_scene, Confidence::High);
    assert!(
        (highlights + 0.45).abs() < 1e-4,
        "clip=0.0725 时 highlights 应为 −0.45，实得 {highlights}"
    );
    let night = SceneFlags {
        night: true,
        ..SceneFlags::default()
    };
    let (_, highlights, _) = estimate_tone(&high_clip, 0.0, 0.0, &night, Confidence::High);
    assert!(
        highlights == 0.0,
        "夜景时 highlights 应归零，实得 {highlights}"
    );
}

/// p3b-2 C4：RGB S 曲线 L/C 公式（欠曝/过曝两组金统计量拟合）。
#[test]
fn curves_rgb_lift_and_top_formula() {
    let under = stats_with(|stats| {
        stats.linear_p25 = 0.00381;
        stats.clip_high_ratio = 0.0;
    });
    let estimate = estimate_curves(&under);
    let expected_under = [
        [0.0, 0.0],
        [0.25, 0.26943],
        [0.5, 0.50522],
        [0.75, 0.732],
        [1.0, 0.955],
    ];
    for (got, want) in estimate.rgb_points.iter().zip(expected_under.iter()) {
        assert!(
            (got[0] - want[0]).abs() < 1e-4 && (got[1] - want[1]).abs() < 1e-3,
            "欠曝 RGB 曲线控制点应≈{want:?}，实得 {got:?}"
        );
    }
    assert!(
        estimate.channel_curves.is_empty(),
        "欠曝各通道 clip 为 0 时不应发逐通道曲线"
    );
    let over = stats_with(|stats| {
        stats.linear_p25 = 0.009638;
        stats.clip_high_ratio = 0.0725;
    });
    let estimate = estimate_curves(&over);
    let expected_over = [
        [0.0, 0.0],
        [0.25, 0.28900],
        [0.5, 0.50423],
        [0.75, 0.68892],
        [1.0, 0.84730],
    ];
    for (got, want) in estimate.rgb_points.iter().zip(expected_over.iter()) {
        assert!(
            (got[0] - want[0]).abs() < 1e-4 && (got[1] - want[1]).abs() < 1e-3,
            "过曝 RGB 曲线控制点应≈{want:?}，实得 {got:?}"
        );
    }
    for window in estimate.rgb_points.windows(2) {
        assert!(
            window[1][1] > window[0][1],
            "RGB 曲线 y 必须单调增，实得 {window:?}"
        );
    }
    assert!(
        estimate.rgb_points[1][1] > 0.25 && estimate.rgb_points[4][1] < 1.0,
        "RGB 曲线应暗 lift（y(0.25)>0.25）且顶压（y(1)<1），实得 {:?}",
        estimate.rgb_points
    );
}

/// p3b-2 C4：逐通道顶端门限与下拉。过曝 channel_clip_high
#[test]
fn curves_channel_top_gate_and_pull_down() {
    let over = stats_with(|stats| {
        stats.linear_p25 = 0.009638;
        stats.clip_high_ratio = 0.0725;
        stats.channel_clip_high = [0.0832, 0.0733, 0.0987];
    });
    let estimate = estimate_curves(&over);
    assert_eq!(
        estimate.channel_curves.len(),
        2,
        "过曝应发 r、b 两条逐通道曲线，实得 {:?}",
        estimate.channel_curves
    );
    assert_eq!(estimate.channel_curves[0].0, "r");
    assert!(
        (estimate.channel_curves[0].1 - 0.0915).abs() < 1e-3,
        "r 顶端下拉应≈0.0915，实得 {}",
        estimate.channel_curves[0].1
    );
    assert_eq!(estimate.channel_curves[1].0, "b");
    assert!(
        (estimate.channel_curves[1].1 - 0.1086).abs() < 1e-3,
        "b 顶端下拉应≈0.1086，实得 {}",
        estimate.channel_curves[1].1
    );
    let quiet = stats_with(|stats| {
        stats.linear_p25 = 0.00381;
        stats.clip_high_ratio = 0.0;
        stats.channel_clip_high = [0.000126, 0.0, 0.0];
    });
    let estimate = estimate_curves(&quiet);
    assert!(
        estimate.channel_curves.is_empty(),
        "各通道 clip ≤ 0.02 时不应发逐通道曲线，实得 {:?}",
        estimate.channel_curves
    );
}

/// p3b-2 A-03：黑点用线性 p0.1 + 中性门限 0.001。p0.1=0.0015、
#[test]
fn levels_black_uses_p01() {
    let dark = stats_with(|stats| {
        stats.linear_p01 = 0.0015;
        stats.linear_p02 = 0.0;
        stats.linear_p998 = 0.5;
    });
    let (black, _, _, _) = estimate_levels(&dark, 0.0, Confidence::High).expect("黑点应落成");
    assert!(
        (black - 0.01938).abs() < 1e-3,
        "p0.1=0.0015 时显示黑应≈0.0194，实得 {black}"
    );
    assert!(black > 0.0, "真黑点不许被钉成 0");
    let neutral = stats_with(|stats| {
        stats.linear_p01 = 0.0005;
        stats.linear_p02 = 0.02;
        stats.linear_p998 = 1.0;
    });
    assert!(
        estimate_levels(&neutral, 0.0, Confidence::High).is_none(),
        "p0.1=0.0005 且白点顶时色阶应整体跳过"
    );
    let mid = stats_with(|stats| {
        stats.linear_p01 = 0.005;
        stats.linear_p02 = 0.0;
        stats.linear_p998 = 1.0;
    });
    let (black, _, _, _) =
        estimate_levels(&mid, 0.0, Confidence::High).expect("p0.1=0.005 时黑点应落成");
    assert!(
        (black - 0.0610).abs() < 1e-3,
        "p0.1=0.005 时显示黑应≈0.0610，实得 {black}"
    );
}

/// p3b-2 scale_params：curves 按点向恒等线插值缩放。strength=0.5
#[test]
fn scale_params_curves_interpolates_toward_identity() {
    let mut params = json!({"channel": "rgb", "points": [[0, 0], [0.25, 0.3], [0.5, 0.5], [0.75, 0.7], [1, 0.9]]});
    scale_params("curves", &mut params, 0.5);
    let points = params["points"].as_array().expect("points 应为数组");
    let ys: Vec<f64> = points
        .iter()
        .map(|point| point[1].as_f64().expect("y 应为数"))
        .collect();
    let expected = [0.0, 0.275, 0.5, 0.725, 0.95];
    for (got, want) in ys.iter().zip(expected.iter()) {
        assert!(
            (got - want).abs() < 1e-6,
            "strength=0.5 时 y 应≈{want}，实得 {got}"
        );
    }
    let mut params = json!({"channel": "rgb", "points": [[0, 0], [0.25, 0.3], [0.5, 0.5], [0.75, 0.7], [1, 0.9]]});
    scale_params("curves", &mut params, 0.0);
    let points = params["points"].as_array().expect("points 应为数组");
    for point in points {
        let (x, y) = (
            point[0].as_f64().expect("x 应为数"),
            point[1].as_f64().expect("y 应为数"),
        );
        assert!(
            (y - x).abs() < 1e-9,
            "strength=0 时曲线应回恒等，实得 ({x}, {y})"
        );
    }
}

/// p3b-2 plan_auto：curves 组在 WB 之后、色彩之前落成；GROUPS
#[test]
fn plan_auto_curves_after_wb_before_color() {
    assert_eq!(GROUPS.len(), 8, "GROUPS 应为 8 组");
    assert!(GROUPS.contains(&"curves"), "GROUPS 应含 curves");
    let stats = stats_with(|stats| {
        stats.linear_p25 = 0.00381;
        stats.linear_p50 = 0.01208;
        stats.linear_p95 = 0.14856;
        stats.linear_p998 = 0.40539;
        stats.clip_high_ratio = 0.0;
        stats.channel_clip_high = [0.000126, 0.0, 0.0];
        stats.mean_saturation = 0.3;
    });
    let inputs = EstimateInputs {
        stats: &stats,
        noise_sigma: None,
        iso: None,
    };
    let plan = plan_auto(
        &inputs,
        &GROUPS
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>(),
    );
    let index = |object_id: &str| {
        plan.objects
            .iter()
            .position(|object| object.object_id == object_id)
    };
    let tone = index("auto_tone").expect("影调应落成");
    let curves = index("auto_curves").expect("曲线应落成");
    let vibrance = index("auto_vibrance").expect("vibrance 应落成");
    assert!(
        tone < curves && curves < vibrance,
        "curves 应在 tone 之后、vibrance 之前，实得 tone={tone} curves={curves} vibrance={vibrance}"
    );
    let object = &plan.objects[curves];
    assert_eq!(object.group, "curves");
    assert_eq!(object.type_name, "curves");
    assert_eq!(object.params["channel"], json!("rgb"));
    assert_eq!(
        object.params["points"].as_array().map(Vec::len),
        Some(5),
        "RGB S 曲线应有 5 个控制点"
    );
}
