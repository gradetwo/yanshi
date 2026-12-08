//! Photo/Svg workflow 预设：白名单常量与三层组成口径的防漂移测试（F 项）。

use std::collections::BTreeSet;

use yanshi_server::{profile_summary, Profile, ToolRegistry, PHOTO_TOOLS, SVG_TOOLS};

fn names(registry: &ToolRegistry) -> BTreeSet<&'static str> {
    registry.tools().iter().map(|tool| tool.name).collect()
}

fn name_set(list: &[&'static str]) -> BTreeSet<&'static str> {
    list.iter().copied().collect()
}

/// 不变量 4（防漂移）：两份白名单逐名对账 —— 已注册、无重复、长度合设计 §7，
#[test]
fn photo_allowlist_names_all_registered() {
    let full = ToolRegistry::full();
    assert!(
        PHOTO_TOOLS.len() >= 93,
        "PHOTO_TOOLS 只许比设计 §7 的 93 多（合并只增不减），实测 {}",
        PHOTO_TOOLS.len()
    );
    assert_eq!(
        SVG_TOOLS.len(),
        93,
        "SVG_TOOLS 长度与设计 §7 不符（期 2 块 3 加 verify_package 后 89→90；Y-08 期 4 加 reorder_objects 后 90→91；反馈 5+6 §4 release/reopen 加 release_document、reopen_document 后 91→93）"
    );
    let cases: [(&[&'static str], &[Profile]); 2] = [
        (
            PHOTO_TOOLS,
            &[
                Profile::Core,
                Profile::History,
                Profile::Changeset,
                Profile::Retouch,
                Profile::Structure,
            ],
        ),
        (
            SVG_TOOLS,
            &[
                Profile::Core,
                Profile::History,
                Profile::Changeset,
                Profile::Structure,
            ],
        ),
    ];
    for (list, base_layers) in cases {
        assert_eq!(
            name_set(list).len(),
            list.len(),
            "白名单内有重复名：{list:?}"
        );
        for name in list {
            let spec = full
                .get(name)
                .unwrap_or_else(|| panic!("白名单名字 {name} 未在注册表中（常量漂移或名字写错）"));
            assert!(
                base_layers.contains(&spec.profile),
                "白名单名字 {name} 的注册层位 {} 不在其预设基底层内，求交会丢名",
                spec.profile.as_str()
            );
        }
    }
    for name in SVG_TOOLS {
        assert_ne!(
            full.get(name).map(|spec| spec.profile),
            Some(Profile::Retouch),
            "SVG_TOOLS 不应包含 Retouch 层工具 {name}"
        );
    }
}

/// 不变量 1：ALL 组成与 full() 恒为全量；`all` 简写（IMPLEMENTED）同为全量。
#[test]
fn all_and_full_never_narrow() {
    let full = ToolRegistry::full();
    let via_all = ToolRegistry::with_profiles(&Profile::ALL);
    let via_implemented = ToolRegistry::with_profiles(&Profile::IMPLEMENTED);
    assert_eq!(
        names(&full),
        names(&via_all),
        "with_profiles(&ALL) 必须等于全量"
    );
    assert_eq!(
        names(&full),
        names(&via_implemented),
        "with_profiles(&IMPLEMENTED)（`--profile all` 的展开）必须等于全量"
    );
    for sentinel in [
        "comment",
        "create_annotation",
        "resolve_conflict",
        "smart_fill",
    ] {
        assert!(
            full.get(sentinel).is_some(),
            "全量注册表缺少哨兵工具 {sentinel}"
        );
    }
    let union_len = name_set(PHOTO_TOOLS).union(&name_set(SVG_TOOLS)).count();
    assert!(
        full.tools().len() > union_len,
        "全量必须严格大于 PHOTO∪SVG 白名单并集"
    );
}

/// 不变量 2（新口径）：缺省组成 DEFAULT 不触发收窄 —— 工具集为成员分层并集，
#[test]
fn default_composition_is_unnarrowed_and_panel_complete() {
    let default = ToolRegistry::with_profiles(&Profile::DEFAULT);
    let full = ToolRegistry::full();
    let default_names = names(&default);
    for name in PHOTO_TOOLS {
        assert!(
            default_names.contains(name),
            "缺省常用集必须包含 PHOTO_TOOLS 全部工具，缺 {name}"
        );
    }
    let full_names = names(&full);
    let opt_in_names: BTreeSet<&'static str> = full
        .tools()
        .iter()
        .filter(|t| t.profile == Profile::Study)
        .map(|t| t.name)
        .collect();
    assert!(
        !opt_in_names.is_empty(),
        "差集口径的前提：全量里须有 Study 工具，否则下面 assert_eq 退化回旧语义"
    );
    assert_eq!(
        default_names,
        full_names
            .difference(&opt_in_names)
            .copied()
            .collect::<BTreeSet<&'static str>>(),
        "缺省工具集应 = 注册表全量 − 显式点名 profile（Study）的工具"
    );
    assert!(
        default.tools().len() > PHOTO_TOOLS.len(),
        "缺省常用集应大于 PHOTO_TOOLS（分层并集 ≠ 白名单本身）"
    );
    for union_only in ["smart_fill", "calibrate"] {
        assert!(
            default.get(union_only).is_some(),
            "缺省常用集应含分层并集工具 {union_only}（不在 PHOTO_TOOLS 内）"
        );
    }
    assert!(
        default.get("begin_changeset").is_some(),
        "缺省常用集必须含 Changeset 层（begin_changeset）"
    );
    for panel_tool in ["comment", "create_annotation", "resolve_conflict"] {
        assert!(
            default.get(panel_tool).is_some(),
            "面板工具 {panel_tool} 必须出现在缺省常用集（查看器面板为必备面）"
        );
    }
}

/// 成员表钉死：DEFAULT / IMPLEMENTED / ALL 的成员逐项断言，
#[test]
fn composition_membership_is_pinned() {
    let expected_default = [
        Profile::Core,
        Profile::History,
        Profile::Changeset,
        Profile::Retouch,
        Profile::Annotation,
        Profile::Collab,
        Profile::Conflict,
        Profile::Structure,
        Profile::Photo,
    ];
    assert_eq!(Profile::DEFAULT.len(), expected_default.len());
    for profile in Profile::ALL {
        assert_eq!(
            Profile::DEFAULT.contains(&profile),
            expected_default.contains(&profile),
            "DEFAULT 成员表漂移：{}",
            profile.as_str()
        );
    }
    assert_eq!(Profile::ALL.len(), Profile::IMPLEMENTED.len() + 1);
    let diff: Vec<Profile> = Profile::ALL
        .iter()
        .copied()
        .filter(|profile| !Profile::IMPLEMENTED.contains(profile))
        .collect();
    assert_eq!(diff, vec![Profile::Semantic]);
    for profile in [Profile::Photo, Profile::Svg] {
        assert!(Profile::ALL.contains(&profile), "ALL 必须包含 {profile:?}");
        assert!(
            Profile::IMPLEMENTED.contains(&profile),
            "IMPLEMENTED 必须包含 {profile:?}"
        );
    }
    for profile in Profile::ALL {
        assert_eq!(
            Profile::parse(profile.as_str()).ok(),
            Some(profile),
            "profile 字符串往返失败：{}",
            profile.as_str()
        );
    }
    assert_eq!(
        Profile::parse_list("all").expect("all 简写应可解析"),
        Profile::IMPLEMENTED.to_vec()
    );
    assert_eq!(
        Profile::parse_list("photo").expect("photo 应可解析"),
        vec![Profile::Photo]
    );
}

/// 不变量 3（Photo）：显式 `[Photo]` 恰为 PHOTO_TOOLS 集合，一名不多一名不少。
#[test]
fn profile_photo_exposes_exactly_allowlist() {
    let registry = ToolRegistry::with_profiles(&[Profile::Photo]);
    assert_eq!(
        names(&registry),
        name_set(PHOTO_TOOLS),
        "with_profiles(&[Photo]) 必须恰为 PHOTO_TOOLS"
    );
}

/// 不变量 3（Svg）：显式 `[Svg]` 恰为 SVG_TOOLS 集合。
#[test]
fn profile_svg_exposes_exactly_allowlist() {
    let registry = ToolRegistry::with_profiles(&[Profile::Svg]);
    assert_eq!(
        names(&registry),
        name_set(SVG_TOOLS),
        "with_profiles(&[Svg]) 必须恰为 SVG_TOOLS"
    );
}

/// 不变量 3（混合）：显式混合按设计 §7 公式 —— 分层展开集 ∩ 白名单并集；
#[test]
fn explicit_mixes_follow_allowlist_intersection() {
    let photo = name_set(PHOTO_TOOLS);
    let svg = name_set(SVG_TOOLS);
    let union: BTreeSet<&'static str> = photo.union(&svg).copied().collect();

    let listed = Profile::parse_list("photo,svg").expect("photo,svg 应可解析");
    assert_eq!(
        names(&ToolRegistry::with_profiles(&listed)),
        union,
        "[Photo, Svg] 必须是两份白名单的并集"
    );
    assert_eq!(
        names(&ToolRegistry::with_profiles(&[
            Profile::Photo,
            Profile::Retouch
        ])),
        photo,
        "[Photo, Retouch] 应仍恰为 PHOTO_TOOLS"
    );
    assert_eq!(
        names(&ToolRegistry::with_profiles(&[
            Profile::Svg,
            Profile::Retouch
        ])),
        svg,
        "[Svg, Retouch] 应仍恰为 SVG_TOOLS（Retouch 不在 Svg 基底内）"
    );
    assert_eq!(
        names(&ToolRegistry::with_profiles(&[
            Profile::Photo,
            Profile::Oil
        ])),
        photo,
        "[Photo, Oil] 应仍恰为 PHOTO_TOOLS"
    );
    let plain = ToolRegistry::with_profiles(&[Profile::Core, Profile::Collab]);
    assert!(
        plain.get("smart_fill").is_some() && plain.get("list_comments").is_some(),
        "无 Photo/Svg 的请求不得被白名单收窄"
    );
    assert!(
        plain.get("add_adjustment").is_none(),
        "分层未启用的工具不得出现"
    );
}

/// 设计 §7 的 summary 对账：显式预设的 profile_summary 计数 == 白名单长度。
#[test]
fn profile_summary_counts_match_allowlist_lengths() {
    let photo_summary = profile_summary(&ToolRegistry::with_profiles(&[Profile::Photo]));
    assert_eq!(
        photo_summary["count"].as_u64(),
        Some(PHOTO_TOOLS.len() as u64),
        "photo 的 profile_summary 计数必须等于 PHOTO_TOOLS 长度"
    );
    let svg_summary = profile_summary(&ToolRegistry::with_profiles(&[Profile::Svg]));
    assert_eq!(
        svg_summary["count"].as_u64(),
        Some(SVG_TOOLS.len() as u64),
        "svg 的 profile_summary 计数必须等于 SVG_TOOLS 长度"
    );
}
