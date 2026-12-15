use super::*;

/// 固定种子伪随机（xorshift64），只出现在测试里。
struct Rng(u64);

impl Rng {
    fn next_unit(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x % 1_000_000) as f64 / 1_000_000.0
    }

    fn coord(&mut self) -> f64 {
        self.next_unit() * 8000.0 - 4000.0
    }
}

fn point_to_polyline_distance(pts: &[(f64, f64)], p: (f64, f64)) -> f64 {
    let (_, _, proj) = nearest_on_polyline(pts, p);
    let dx = p.0 - proj.0;
    let dy = p.1 - proj.1;
    (dx * dx + dy * dy).sqrt()
}

#[test]
fn flatten_straight_and_degenerate() {
    let line = Subpath {
        start: (0.0, 0.0),
        segments: vec![
            PathSeg::Line { to: (10.0, 0.0) },
            PathSeg::Line { to: (10.0, 10.0) },
        ],
        closed: false,
    };
    assert_eq!(
        flatten_subpath(&line, FLATTEN_TOL),
        vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]
    );
    let dot = Subpath {
        start: (5.0, 5.0),
        segments: vec![PathSeg::Cubic {
            c1: (5.0, 5.0),
            c2: (5.0, 5.0),
            to: (5.0, 5.0),
        }],
        closed: false,
    };
    let flat = flatten_subpath(&dot, FLATTEN_TOL);
    assert!(flat.iter().all(|&pt| pt == (5.0, 5.0)));
    let empty = Subpath {
        start: (1.0, 2.0),
        segments: vec![],
        closed: false,
    };
    assert_eq!(flatten_subpath(&empty, FLATTEN_TOL), vec![(1.0, 2.0)]);
    let curve = Subpath {
        start: (0.0, 0.0),
        segments: vec![PathSeg::Cubic {
            c1: (0.0, 100.0),
            c2: (100.0, 100.0),
            to: (100.0, 0.0),
        }],
        closed: false,
    };
    assert_eq!(
        flatten_subpath(&curve, 0.0),
        flatten_subpath(&curve, FLATTEN_TOL)
    );
    assert_eq!(
        flatten_subpath(&curve, f64::NAN),
        flatten_subpath(&curve, FLATTEN_TOL)
    );
}

#[test]
fn flatten_accuracy_property() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut max_deviation: f64 = 0.0;
    for case in 0..1000 {
        let p0 = (rng.coord(), rng.coord());
        let sub = Subpath {
            start: p0,
            segments: vec![PathSeg::Cubic {
                c1: (rng.coord(), rng.coord()),
                c2: (rng.coord(), rng.coord()),
                to: (rng.coord(), rng.coord()),
            }],
            closed: false,
        };
        let PathSeg::Cubic { c1, c2, to } = sub.segments[0] else {
            unreachable!()
        };
        let flat = flatten_subpath(&sub, 0.10);
        assert!(flat.len() >= 2, "case {case}：展平点列过短");
        assert_eq!(flat[0], p0);
        assert_eq!(*flat.last().unwrap(), to);
        for s in 0..=200 {
            let t = s as f64 / 200.0;
            let point = cubic_at(p0, c1, c2, to, t);
            let d = point_to_polyline_distance(&flat, point);
            if d > max_deviation {
                max_deviation = d;
            }
        }
    }
    println!("flatten_accuracy_property: max_deviation = {max_deviation}");
    assert!(
        max_deviation <= 0.11,
        "展平弦差 max = {max_deviation} 超过 0.11（先调 Wang 常数再谈其他）"
    );
}

#[test]
fn flatten_deterministic_bitwise() {
    let sub = Subpath {
        start: (12.5, -40.25),
        segments: vec![
            PathSeg::Cubic {
                c1: (300.0, 400.0),
                c2: (-500.0, 100.0),
                to: (700.0, -800.0),
            },
            PathSeg::Line { to: (0.0, 0.0) },
            PathSeg::Cubic {
                c1: (1.0, 2.0),
                c2: (3.0, 4.0),
                to: (12.5, -40.25),
            },
        ],
        closed: true,
    };
    let a = flatten_subpath(&sub, FLATTEN_TOL);
    let b = flatten_subpath(&sub, FLATTEN_TOL);
    assert_eq!(a.len(), b.len());
    for (pa, pb) in a.iter().zip(b.iter()) {
        assert_eq!(pa.0.to_bits(), pb.0.to_bits());
        assert_eq!(pa.1.to_bits(), pb.1.to_bits());
    }
}

#[test]
fn flatten_closed_returns_to_start() {
    let mut sub = Subpath {
        start: (0.0, 0.0),
        segments: vec![
            PathSeg::Line { to: (50.0, 0.0) },
            PathSeg::Cubic {
                c1: (50.0, 50.0),
                c2: (0.0, 50.0),
                to: (10.0, 10.0),
            },
        ],
        closed: true,
    };
    let flat = flatten_subpath(&sub, FLATTEN_TOL);
    assert_eq!(*flat.last().unwrap(), sub.start, "闭合路径必须回首点");
    sub.closed = false;
    let flat = flatten_subpath(&sub, FLATTEN_TOL);
    assert_eq!(*flat.last().unwrap(), (10.0, 10.0), "开放路径不得回首点");
}

#[test]
fn resample_uniform_on_circle() {
    let k = 0.552284749830951f64 * 100.0;
    let arc = |c1: (f64, f64), c2: (f64, f64), to: (f64, f64)| PathSeg::Cubic { c1, c2, to };
    let sub = Subpath {
        start: (200.0, 100.0),
        segments: vec![
            arc((200.0, 100.0 + k), (100.0 + k, 200.0), (100.0, 200.0)),
            arc((100.0 - k, 200.0), (0.0, 100.0 + k), (0.0, 100.0)),
            arc((0.0, 100.0 - k), (100.0 - k, 0.0), (100.0, 0.0)),
            arc((100.0 + k, 0.0), (200.0, 100.0 - k), (200.0, 100.0)),
        ],
        closed: true,
    };
    let flat = flatten_subpath(&sub, FLATTEN_TOL);
    let total = polyline_length(&flat);
    assert!((total - 628.318).abs() < 6.3, "圆近似总长异常：{total}");
    let step = 25.0;
    let samples = resample_by_arclength(&flat, step);
    assert!(samples.len() > 20);
    for pair in samples.windows(2) {
        let ds = pair[1].2 - pair[0].2;
        if pair[1].2 < total - 1e-9 {
            assert!(
                (ds - step).abs() <= step * 0.01,
                "重采样弧长不均匀：ds = {ds}（step = {step}）"
            );
        }
    }
    for (x, y, _) in &samples {
        let r = ((x - 100.0) * (x - 100.0) + (y - 100.0) * (y - 100.0)).sqrt();
        assert!((r - 100.0).abs() < 0.5, "采样点偏离圆周：r = {r}");
    }
}

#[test]
fn fill_contains_respects_both_rules() {
    fn square(x: f64, y: f64, size: f64, reversed: bool) -> Subpath {
        let corners = [(x, y), (x + size, y), (x + size, y + size), (x, y + size)];
        let order: Vec<(f64, f64)> = if reversed {
            vec![corners[0], corners[3], corners[2], corners[1]]
        } else {
            corners.to_vec()
        };
        Subpath {
            start: order[0],
            segments: order[1..].iter().map(|&to| PathSeg::Line { to }).collect(),
            closed: true,
        }
    }
    let outer = square(0.0, 0.0, 100.0, false);
    let inner_same = square(25.0, 25.0, 50.0, false);
    let inner_reversed = square(25.0, 25.0, 50.0, true);
    let center = (50.0, 50.0);
    let ring_only = (10.0, 10.0);
    let outside = (200.0, 200.0);
    let subs = vec![outer.clone(), inner_same];
    assert!(!path_fill_contains(&subs, FillRule::EvenOdd, center));
    assert!(path_fill_contains(&subs, FillRule::NonZero, center));
    let subs = vec![outer.clone(), inner_reversed];
    assert!(!path_fill_contains(&subs, FillRule::EvenOdd, center));
    assert!(!path_fill_contains(&subs, FillRule::NonZero, center));
    let subs = vec![outer];
    assert!(path_fill_contains(&subs, FillRule::EvenOdd, ring_only));
    assert!(path_fill_contains(&subs, FillRule::NonZero, ring_only));
    assert!(!path_fill_contains(&subs, FillRule::EvenOdd, outside));
    assert!(!path_fill_contains(&subs, FillRule::NonZero, outside));
}

#[test]
fn stroke_contains_uses_distance_to_polyline() {
    let line = Subpath {
        start: (0.0, 0.0),
        segments: vec![PathSeg::Line { to: (100.0, 0.0) }],
        closed: false,
    };
    assert!(path_stroke_contains(
        std::slice::from_ref(&line),
        10.0,
        (50.0, 6.0)
    ));
    assert!(!path_stroke_contains(
        std::slice::from_ref(&line),
        10.0,
        (50.0, 8.0)
    ));
    assert!(path_stroke_contains(&[line], 10.0, (106.0, 0.0)));
}

#[test]
fn snap_pulls_points_by_quadratic_weight() {
    let guide = vec![vec![(0.0, 0.0), (100.0, 0.0)]];
    let out = snap_points_to_polylines(&[(50.0, 5.0)], &guide, 10.0);
    assert_eq!(out, vec![(50.0, 3.75)]);
    let out = snap_points_to_polylines(&[(50.0, 0.0)], &guide, 10.0);
    assert_eq!(out, vec![(50.0, 0.0)]);
    let out = snap_points_to_polylines(&[(50.0, 10.0), (50.0, 25.0)], &guide, 10.0);
    assert_eq!(out, vec![(50.0, 10.0), (50.0, 25.0)]);
    let guides = vec![
        vec![(0.0, 0.0), (100.0, 0.0)],
        vec![(0.0, 20.0), (100.0, 20.0)],
    ];
    let out = snap_points_to_polylines(&[(50.0, 16.0)], &guides, 10.0);
    assert!((out[0].1 - 17.44).abs() < 1e-9, "实测 {}", out[0].1);
    let out = snap_points_to_polylines(&[(50.0, 5.0)], &guide, 0.0);
    assert_eq!(out, vec![(50.0, 5.0)]);
}

fn sample_curve() -> Subpath {
    Subpath {
        start: (0.0, 0.0),
        segments: vec![
            PathSeg::Cubic {
                c1: (10.0, 40.0),
                c2: (50.0, 40.0),
                to: (60.0, 0.0),
            },
            PathSeg::Line { to: (60.0, 60.0) },
        ],
        closed: false,
    }
}

#[test]
fn svg_d_serialization_is_exact_text() {
    let subs = vec![
        Subpath {
            start: (0.1, -20.5),
            segments: vec![
                PathSeg::Line { to: (30.0, 40.25) },
                PathSeg::Cubic {
                    c1: (1.0, 2.0),
                    c2: (3.0, 4.0),
                    to: (5.0, 6.0),
                },
            ],
            closed: true,
        },
        Subpath {
            start: (7.0, 8.0),
            segments: vec![PathSeg::Line { to: (9.0, 10.0) }],
            closed: false,
        },
    ];
    assert_eq!(
        subpaths_to_svg_d(&subs),
        "M 0.1 -20.5 L 30 40.25 C 1 2 3 4 5 6 Z M 7 8 L 9 10"
    );
    assert_eq!(subpaths_to_svg_d(&[]), "");
}

#[test]
fn total_length_matches_pythagoras() {
    let open = Subpath {
        start: (0.0, 0.0),
        segments: vec![
            PathSeg::Line { to: (30.0, 0.0) },
            PathSeg::Line { to: (30.0, 40.0) },
        ],
        closed: false,
    };
    assert_eq!(subpaths_total_length(std::slice::from_ref(&open)), 70.0);
    let mut closed = open;
    closed.closed = true;
    assert_eq!(subpaths_total_length(&[closed]), 120.0);
    let curve = sample_curve();
    let len = subpaths_total_length(std::slice::from_ref(&curve));
    let chord = 60.0 + 60.0;
    assert!(
        len > 60.0 && len < chord + 80.0,
        "曲线长 {len} 应在合理区间"
    );
}

#[test]
fn move_node_translates_handles_rigidly() {
    let mut sub = sample_curve();
    move_path_node(&mut sub, 1, (70.0, 10.0)).unwrap();
    assert_eq!(
        sub.segments[0],
        PathSeg::Cubic {
            c1: (10.0, 40.0),
            c2: (60.0, 50.0),
            to: (70.0, 10.0),
        }
    );
    assert_eq!(sub.segments[1], PathSeg::Line { to: (60.0, 60.0) });
    assert_eq!(sub.start, (0.0, 0.0));
    move_path_node(&mut sub, 0, (-5.0, -5.0)).unwrap();
    assert_eq!(sub.start, (-5.0, -5.0));
    assert_eq!(
        sub.segments[0],
        PathSeg::Cubic {
            c1: (5.0, 35.0),
            c2: (60.0, 50.0),
            to: (70.0, 10.0),
        }
    );
    let before = sub.clone();
    assert!(move_path_node(&mut sub, 3, (0.0, 0.0)).is_err());
    assert!(move_path_node(&mut sub, 0, (f64::NAN, 0.0)).is_err());
    assert_eq!(sub, before);
}

#[test]
fn insert_node_on_line_is_bitwise_geometry_preserving() {
    let mut sub = Subpath {
        start: (0.0, 0.0),
        segments: vec![PathSeg::Line { to: (30.0, 40.0) }],
        closed: false,
    };
    let len_before = subpaths_total_length(std::slice::from_ref(&sub));
    let index = insert_path_node(&mut sub, 0, 0.5).unwrap();
    assert_eq!(index, 1);
    assert_eq!(
        node_anchors(&sub),
        vec![(0.0, 0.0), (15.0, 20.0), (30.0, 40.0)]
    );
    assert_eq!(
        subpaths_total_length(std::slice::from_ref(&sub)),
        len_before
    );
    assert_eq!(len_before, 50.0);
    assert!(insert_path_node(&mut sub, 0, 0.0).is_err());
    assert!(insert_path_node(&mut sub, 0, 1.0).is_err());
    assert!(insert_path_node(&mut sub, 5, 0.5).is_err());
}

#[test]
fn insert_node_on_cubic_keeps_curve_and_lands_on_it() {
    let mut sub = sample_curve();
    let p0 = sub.start;
    let PathSeg::Cubic { c1, c2, to } = sub.segments[0] else {
        unreachable!()
    };
    let len_before = subpaths_total_length(std::slice::from_ref(&sub));
    let index = insert_path_node(&mut sub, 0, 0.5).unwrap();
    assert_eq!(index, 1);
    let anchor = node_anchors(&sub)[1];
    let truth = cubic_at(p0, c1, c2, to, 0.5);
    assert!(
        (anchor.0 - truth.0).abs() < 1e-9 && (anchor.1 - truth.1).abs() < 1e-9,
        "新锚点 {anchor:?} 应落在原曲线上（真值 {truth:?}）"
    );
    let len_after = subpaths_total_length(std::slice::from_ref(&sub));
    assert!(
        (len_after - len_before).abs() < 0.05,
        "切分前后总长应近恒等：{len_before} → {len_after}"
    );
    assert_eq!(node_anchors(&sub)[2], (60.0, 0.0));
    assert_eq!(sub.segments.len(), 3);
}

#[test]
fn insert_node_on_closing_segment_materializes_anchor() {
    let mut sub = Subpath {
        start: (0.0, 0.0),
        segments: vec![
            PathSeg::Line { to: (40.0, 0.0) },
            PathSeg::Line { to: (40.0, 40.0) },
        ],
        closed: true,
    };
    let index = insert_path_node(&mut sub, 2, 0.5).unwrap();
    assert_eq!(index, 3);
    assert_eq!(node_anchors(&sub)[3], (20.0, 20.0));
    assert!(sub.closed);
    let len = subpaths_total_length(std::slice::from_ref(&sub));
    assert!(
        (len - (80.0 + 40.0 * 2.0f64.sqrt())).abs() < 1e-9,
        "总长 {len}"
    );
}

#[test]
fn delete_node_merges_neighbours_by_the_documented_rule() {
    let mut sub = Subpath {
        start: (0.0, 0.0),
        segments: vec![
            PathSeg::Line { to: (30.0, 0.0) },
            PathSeg::Line { to: (30.0, 40.0) },
        ],
        closed: false,
    };
    delete_path_node(&mut sub, 1).unwrap();
    assert_eq!(sub.segments, vec![PathSeg::Line { to: (30.0, 40.0) }]);
    assert_eq!(subpaths_total_length(std::slice::from_ref(&sub)), 50.0);
    let mut sub2 = Subpath {
        start: (0.0, 0.0),
        segments: vec![
            PathSeg::Line { to: (10.0, 0.0) },
            PathSeg::Line { to: (10.0, 10.0) },
        ],
        closed: false,
    };
    delete_path_node(&mut sub2, 0).unwrap();
    assert_eq!(sub2.start, (10.0, 0.0));
    assert_eq!(sub2.segments.len(), 1);
    let mut sub3 = Subpath {
        start: (0.0, 0.0),
        segments: vec![
            PathSeg::Line { to: (20.0, 0.0) },
            PathSeg::Cubic {
                c1: (30.0, 10.0),
                c2: (40.0, 10.0),
                to: (50.0, 0.0),
            },
        ],
        closed: false,
    };
    delete_path_node(&mut sub3, 1).unwrap();
    assert_eq!(
        sub3.segments,
        vec![PathSeg::Cubic {
            c1: (20.0, 0.0),
            c2: (40.0, 10.0),
            to: (50.0, 0.0),
        }]
    );
    assert!(delete_path_node(&mut sub3, 0).is_err());
    let mut sub4 = sample_curve();
    assert!(delete_path_node(&mut sub4, 9).is_err());
}

#[test]
fn set_handle_promotes_lines_and_materializes_closing_segment() {
    let mut sub = Subpath {
        start: (0.0, 0.0),
        segments: vec![PathSeg::Line { to: (30.0, 60.0) }],
        closed: false,
    };
    set_path_handle(&mut sub, 0, HandleSide::Out, (5.0, 30.0)).unwrap();
    assert_eq!(
        sub.segments[0],
        PathSeg::Cubic {
            c1: (5.0, 30.0),
            c2: (20.0, 40.0),
            to: (30.0, 60.0),
        }
    );
    set_path_handle(&mut sub, 1, HandleSide::In, (25.0, 55.0)).unwrap();
    assert_eq!(
        sub.segments[0],
        PathSeg::Cubic {
            c1: (5.0, 30.0),
            c2: (25.0, 55.0),
            to: (30.0, 60.0),
        }
    );
    assert!(set_path_handle(&mut sub, 0, HandleSide::In, (0.0, 0.0)).is_err());
    assert!(set_path_handle(&mut sub, 1, HandleSide::Out, (0.0, 0.0)).is_err());
    let mut tri = Subpath {
        start: (0.0, 0.0),
        segments: vec![
            PathSeg::Line { to: (40.0, 0.0) },
            PathSeg::Line { to: (40.0, 40.0) },
        ],
        closed: true,
    };
    set_path_handle(&mut tri, 0, HandleSide::In, (10.0, 30.0)).unwrap();
    assert_eq!(tri.segments.len(), 3);
    let PathSeg::Cubic { c1, c2, to } = tri.segments[2] else {
        panic!("回首段应落成三次段，实测 {:?}", tri.segments[2]);
    };
    assert_eq!(to, (0.0, 0.0));
    assert_eq!(c2, (10.0, 30.0));
    assert!((c1.0 - 80.0 / 3.0).abs() < 1e-9 && (c1.1 - 80.0 / 3.0).abs() < 1e-9);
    assert_eq!(HandleSide::parse("in"), Some(HandleSide::In));
    assert_eq!(HandleSide::parse("out"), Some(HandleSide::Out));
    assert_eq!(HandleSide::parse("sideways"), None);
}
