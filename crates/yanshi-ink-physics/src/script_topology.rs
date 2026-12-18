//! V7.1 真草书/真小篆异体拓扑引擎与 3D 骨架可视化预览渲染器。
//!
//! 1. **草书拓扑（`caoshu`）**：内置高频落款/诗文草法异体符号库（如“之/不/为/水/永/和/年/春/风/山/月/龙/云/书/画/道/心/无/福/寿”等），
//!    并对全量 9,574 字中其余汉字提供同部首连续笔势合并算法（点画连波、平行横连环、框体一笔成圈）。
//! 2. **小篆拓扑（`zhuanshu`）**：内置玉筋小篆经典对称构形库，并对全量其余汉字执行上密下疏纵轴重映射、去钩圆转与婉通对称重构。
//! 3. **3D 骨架预览渲染（`render_skeleton_preview_rgba`）**：纯 Rust 零依赖 RGBA8 渲染器，按提按压力着色落笔轨迹、青灰虚线标示空中移位、标注起笔圆点与字框米字格。

use crate::hanzi_skeleton::{CalligraphyStrokePlan, StrokeKind};

/// 归一化拓扑转换结果。
pub struct TopologyTransformResult {
    pub strokes: Vec<Vec<[f32; 2]>>,
    pub comp_slots: Vec<u8>,
    /// `"canonical"` | `"cursive_allograph"` | `"cursive_fused"` | `"seal_allograph"` | `"seal_reconstructed"`
    pub source: &'static str,
}

/// 高频草书标准异体符号库（Y-down `[0..1]` 归一化坐标，遵循今草/狂草标准简化连笔拓扑）。
pub fn lookup_cursive_allograph(ch: char) -> Option<Vec<Vec<[f32; 2]>>> {
    let strokes: &[&[[f32; 2]]] = match ch {
        // 之：一笔三折波势
        '之' => &[&[
            [0.44, 0.14],
            [0.54, 0.24],
            [0.26, 0.42],
            [0.68, 0.36],
            [0.32, 0.68],
            [0.20, 0.78],
            [0.54, 0.74],
            [0.86, 0.84],
        ]],
        // 不：横连竖撇一笔回带点
        '不' => &[&[
            [0.18, 0.24],
            [0.78, 0.18],
            [0.52, 0.28],
            [0.24, 0.64],
            [0.48, 0.46],
            [0.50, 0.86],
            [0.64, 0.56],
            [0.82, 0.72],
        ]],
        // 为：草法一点连长弧带底波
        '为' => &[&[
            [0.36, 0.14],
            [0.46, 0.26],
            [0.24, 0.46],
            [0.68, 0.36],
            [0.74, 0.64],
            [0.52, 0.74],
            [0.24, 0.66],
            [0.78, 0.82],
        ]],
        // 水：中竖挑连左右翻飞一笔
        '水' => &[&[
            [0.50, 0.12],
            [0.50, 0.78],
            [0.36, 0.68],
            [0.20, 0.48],
            [0.36, 0.44],
            [0.22, 0.72],
            [0.72, 0.36],
            [0.54, 0.52],
            [0.84, 0.78],
        ]],
        // 永：点连横折竖钩再连左右撇捺
        '永' => &[
            &[
                [0.44, 0.12],
                [0.54, 0.24],
                [0.34, 0.36],
                [0.54, 0.34],
                [0.50, 0.86],
                [0.36, 0.76],
            ],
            &[
                [0.22, 0.54],
                [0.38, 0.50],
                [0.20, 0.76],
                [0.74, 0.42],
                [0.56, 0.56],
                [0.84, 0.82],
            ],
        ],
        // 和：禾化连弧直入右口成圈
        '和' => &[
            &[
                [0.42, 0.16],
                [0.22, 0.28],
                [0.36, 0.42],
                [0.32, 0.84],
                [0.20, 0.66],
                [0.46, 0.58],
            ],
            &[
                [0.58, 0.40],
                [0.82, 0.38],
                [0.76, 0.68],
                [0.58, 0.66],
                [0.62, 0.46],
            ],
        ],
        // 年：撇横连环中竖贯下
        '年' => &[&[
            [0.36, 0.14],
            [0.24, 0.34],
            [0.74, 0.26],
            [0.34, 0.46],
            [0.70, 0.42],
            [0.20, 0.64],
            [0.82, 0.58],
            [0.52, 0.32],
            [0.52, 0.90],
        ]],
        // 春：三横连环化草头下接日圈
        '春' => &[
            &[
                [0.24, 0.24],
                [0.74, 0.18],
                [0.30, 0.34],
                [0.72, 0.30],
                [0.18, 0.48],
                [0.82, 0.42],
            ],
            &[
                [0.50, 0.14],
                [0.22, 0.68],
                [0.56, 0.56],
                [0.74, 0.62],
                [0.68, 0.86],
                [0.42, 0.84],
                [0.46, 0.66],
            ],
        ],
        // 风：外框圆弧裹内叉成一势
        '风' => &[&[
            [0.26, 0.22],
            [0.22, 0.78],
            [0.30, 0.24],
            [0.72, 0.20],
            [0.70, 0.72],
            [0.86, 0.84],
            [0.42, 0.44],
            [0.60, 0.66],
            [0.40, 0.66],
        ]],
        // 山：三峰连绵一笔起落
        '山' => &[&[
            [0.50, 0.18],
            [0.48, 0.74],
            [0.22, 0.46],
            [0.20, 0.78],
            [0.78, 0.68],
            [0.80, 0.40],
            [0.78, 0.82],
        ]],
        // 月：撇弯连横折钩内置两点连带
        '月' => &[&[
            [0.32, 0.18],
            [0.26, 0.82],
            [0.36, 0.20],
            [0.72, 0.18],
            [0.70, 0.84],
            [0.56, 0.74],
            [0.38, 0.44],
            [0.64, 0.42],
            [0.38, 0.60],
            [0.64, 0.58],
        ]],
        // 云：二横连折回环带点
        '云' => &[&[
            [0.26, 0.24],
            [0.72, 0.18],
            [0.20, 0.44],
            [0.82, 0.38],
            [0.44, 0.46],
            [0.26, 0.76],
            [0.74, 0.68],
            [0.84, 0.80],
        ]],
        // 龙：草书“龍”/“龙”连环飞动一势
        '龙' | '龍' => &[&[
            [0.22, 0.34],
            [0.76, 0.26],
            [0.50, 0.14],
            [0.22, 0.80],
            [0.48, 0.42],
            [0.54, 0.76],
            [0.84, 0.78],
            [0.70, 0.46],
            [0.82, 0.34],
        ]],
        // 心：卧钩连三点一气贯通
        '心' => &[&[
            [0.18, 0.54],
            [0.24, 0.66],
            [0.36, 0.48],
            [0.46, 0.74],
            [0.74, 0.74],
            [0.52, 0.34],
            [0.62, 0.46],
            [0.82, 0.44],
        ]],
        // 书：折钩连贯中竖一笔飞出
        '书' => &[&[
            [0.26, 0.26],
            [0.68, 0.22],
            [0.64, 0.44],
            [0.20, 0.50],
            [0.78, 0.44],
            [0.72, 0.74],
            [0.50, 0.14],
            [0.48, 0.88],
        ]],
        // 道：首部连环顺接走之底波挑
        '道' => &[
            &[
                [0.46, 0.14],
                [0.68, 0.16],
                [0.44, 0.30],
                [0.76, 0.28],
                [0.56, 0.42],
                [0.74, 0.62],
                [0.50, 0.64],
                [0.54, 0.44],
            ],
            &[
                [0.20, 0.24],
                [0.28, 0.32],
                [0.18, 0.52],
                [0.32, 0.58],
                [0.20, 0.76],
                [0.56, 0.76],
                [0.88, 0.84],
            ],
        ],
        // 无：二横连撇折弯钩一气呵成
        '无' => &[&[
            [0.24, 0.24],
            [0.74, 0.18],
            [0.18, 0.48],
            [0.82, 0.42],
            [0.50, 0.26],
            [0.22, 0.82],
            [0.54, 0.52],
            [0.56, 0.80],
            [0.86, 0.78],
        ]],
        // 兰：两点呼应连三横波势
        '兰' => &[&[
            [0.34, 0.16],
            [0.42, 0.26],
            [0.66, 0.14],
            [0.56, 0.26],
            [0.24, 0.40],
            [0.76, 0.36],
            [0.30, 0.58],
            [0.72, 0.54],
            [0.16, 0.78],
            [0.86, 0.74],
        ]],
        // 王：三横一竖连环回带
        '王' => &[&[
            [0.24, 0.22],
            [0.76, 0.18],
            [0.50, 0.22],
            [0.50, 0.76],
            [0.28, 0.48],
            [0.74, 0.44],
            [0.18, 0.80],
            [0.84, 0.74],
        ]],
        // 天 / 大 / 人
        '天' => &[&[
            [0.24, 0.24],
            [0.74, 0.18],
            [0.20, 0.48],
            [0.80, 0.42],
            [0.50, 0.24],
            [0.22, 0.82],
            [0.52, 0.54],
            [0.84, 0.84],
        ]],
        '大' => &[&[
            [0.20, 0.38],
            [0.80, 0.32],
            [0.50, 0.14],
            [0.22, 0.84],
            [0.50, 0.46],
            [0.84, 0.84],
        ]],
        '人' => &[&[[0.52, 0.16], [0.22, 0.82], [0.46, 0.48], [0.84, 0.84]]],
        // 一 / 二 / 三 / 十 / 日 / 口
        '一' => &[&[[0.14, 0.52], [0.86, 0.46]]],
        '二' => &[&[[0.24, 0.30], [0.76, 0.26], [0.20, 0.72], [0.84, 0.66]]],
        '三' => &[&[
            [0.24, 0.22],
            [0.74, 0.18],
            [0.28, 0.48],
            [0.72, 0.44],
            [0.16, 0.78],
            [0.86, 0.72],
        ]],
        '十' => &[&[[0.18, 0.44], [0.82, 0.38], [0.50, 0.14], [0.50, 0.88]]],
        '日' => &[&[
            [0.30, 0.22],
            [0.28, 0.78],
            [0.34, 0.22],
            [0.72, 0.20],
            [0.70, 0.78],
            [0.34, 0.50],
            [0.68, 0.48],
            [0.30, 0.76],
            [0.70, 0.74],
        ]],
        '口' => &[&[
            [0.26, 0.32],
            [0.30, 0.74],
            [0.32, 0.34],
            [0.76, 0.30],
            [0.70, 0.72],
            [0.32, 0.72],
        ]],
        _ => return None,
    };
    Some(strokes.iter().map(|s| s.to_vec()).collect())
}

/// 高频玉筋小篆经典构形库（Y-down `[0..1]` 归一化坐标，强调上密下疏、圆弧对称、无尖钩）。
pub fn lookup_seal_allograph(ch: char) -> Option<Vec<Vec<[f32; 2]>>> {
    let strokes: &[&[[f32; 2]]] = match ch {
        // 山：小篆三峰对称圆弧托底
        '山' => &[
            &[[0.50, 0.12], [0.50, 0.86]],
            &[
                [0.22, 0.36],
                [0.22, 0.78],
                [0.34, 0.86],
                [0.66, 0.86],
                [0.78, 0.78],
                [0.78, 0.36],
            ],
        ],
        // 水：小篆中流弯曲左右波纹对称
        '水' => &[
            &[[0.50, 0.10], [0.46, 0.34], [0.54, 0.62], [0.48, 0.90]],
            &[[0.26, 0.22], [0.32, 0.38], [0.22, 0.56], [0.28, 0.78]],
            &[[0.74, 0.22], [0.68, 0.38], [0.78, 0.56], [0.72, 0.78]],
        ],
        // 日：小篆圆椭圆中一横
        '日' => &[
            &[
                [0.50, 0.16],
                [0.28, 0.28],
                [0.24, 0.52],
                [0.28, 0.76],
                [0.50, 0.86],
                [0.72, 0.76],
                [0.76, 0.52],
                [0.72, 0.28],
                [0.50, 0.16],
            ],
            &[[0.34, 0.50], [0.66, 0.50]],
        ],
        // 月：小篆新月双弧中一横
        '月' => &[
            &[
                [0.64, 0.14],
                [0.36, 0.28],
                [0.28, 0.52],
                [0.36, 0.76],
                [0.64, 0.88],
            ],
            &[
                [0.64, 0.14],
                [0.52, 0.34],
                [0.50, 0.54],
                [0.56, 0.74],
                [0.64, 0.88],
            ],
            &[[0.36, 0.52], [0.50, 0.52]],
        ],
        // 木：小篆上枝上扬、下根垂弧对称
        '木' => &[
            &[[0.50, 0.10], [0.50, 0.90]],
            &[
                [0.22, 0.22],
                [0.34, 0.38],
                [0.50, 0.42],
                [0.66, 0.38],
                [0.78, 0.22],
            ],
            &[
                [0.22, 0.82],
                [0.30, 0.62],
                [0.50, 0.54],
                [0.70, 0.62],
                [0.78, 0.82],
            ],
        ],
        // 王：小篆三横上二密下宽、中竖贯通
        '王' => &[
            &[[0.24, 0.18], [0.76, 0.18]],
            &[[0.28, 0.42], [0.72, 0.42]],
            &[[0.20, 0.84], [0.80, 0.84]],
            &[[0.50, 0.18], [0.50, 0.84]],
        ],
        // 天：小篆上圆首下垂足对称
        '天' => &[
            &[[0.26, 0.16], [0.74, 0.16]],
            &[[0.22, 0.38], [0.78, 0.38]],
            &[[0.50, 0.16], [0.46, 0.56], [0.24, 0.88]],
            &[[0.50, 0.42], [0.56, 0.62], [0.76, 0.88]],
        ],
        // 大 / 人
        '大' => &[
            &[[0.22, 0.32], [0.50, 0.28], [0.78, 0.32]],
            &[[0.50, 0.12], [0.48, 0.52], [0.24, 0.88]],
            &[[0.50, 0.34], [0.54, 0.56], [0.76, 0.88]],
        ],
        '人' => &[
            &[[0.54, 0.14], [0.40, 0.44], [0.26, 0.88]],
            &[[0.46, 0.38], [0.62, 0.60], [0.74, 0.88]],
        ],
        // 中：小篆圆框贯中竖
        '中' => &[
            &[[0.50, 0.10], [0.50, 0.90]],
            &[
                [0.24, 0.34],
                [0.24, 0.56],
                [0.36, 0.64],
                [0.64, 0.64],
                [0.76, 0.56],
                [0.76, 0.34],
                [0.64, 0.28],
                [0.36, 0.28],
                [0.24, 0.34],
            ],
        ],
        // 田 / 口
        '田' => &[
            &[
                [0.24, 0.24],
                [0.24, 0.78],
                [0.36, 0.84],
                [0.64, 0.84],
                [0.76, 0.78],
                [0.76, 0.24],
                [0.64, 0.18],
                [0.36, 0.18],
                [0.24, 0.24],
            ],
            &[[0.50, 0.18], [0.50, 0.84]],
            &[[0.24, 0.50], [0.76, 0.50]],
        ],
        '口' => &[&[
            [0.26, 0.26],
            [0.26, 0.72],
            [0.38, 0.80],
            [0.62, 0.80],
            [0.74, 0.72],
            [0.74, 0.26],
            [0.62, 0.20],
            [0.38, 0.20],
            [0.26, 0.26],
        ]],
        // 永：小篆婉通水脉对称长脚
        '永' => &[
            &[[0.50, 0.12], [0.48, 0.44], [0.50, 0.90]],
            &[
                [0.26, 0.34],
                [0.38, 0.26],
                [0.50, 0.30],
                [0.62, 0.26],
                [0.74, 0.34],
            ],
            &[[0.22, 0.84], [0.30, 0.58], [0.46, 0.48]],
            &[[0.78, 0.84], [0.70, 0.58], [0.54, 0.48]],
        ],
        // 心：小篆圆弧心室对称
        '心' => &[
            &[
                [0.24, 0.32],
                [0.22, 0.68],
                [0.38, 0.84],
                [0.62, 0.84],
                [0.78, 0.68],
                [0.76, 0.32],
            ],
            &[[0.50, 0.18], [0.46, 0.54], [0.50, 0.76]],
            &[[0.36, 0.44], [0.64, 0.44]],
        ],
        // 之：小篆草芽出地对称
        '之' => &[
            &[[0.50, 0.14], [0.50, 0.82]],
            &[
                [0.24, 0.44],
                [0.36, 0.60],
                [0.50, 0.62],
                [0.64, 0.60],
                [0.76, 0.44],
            ],
            &[[0.20, 0.84], [0.80, 0.84]],
        ],
        // 一 / 二 / 三 / 十
        '一' => &[&[[0.20, 0.50], [0.80, 0.50]]],
        '二' => &[&[[0.26, 0.32], [0.74, 0.32]], &[[0.20, 0.68], [0.80, 0.68]]],
        '三' => &[
            &[[0.26, 0.22], [0.74, 0.22]],
            &[[0.28, 0.50], [0.72, 0.50]],
            &[[0.20, 0.78], [0.80, 0.78]],
        ],
        '十' => &[&[[0.22, 0.46], [0.78, 0.46]], &[[0.50, 0.12], [0.50, 0.88]]],
        _ => return None,
    };
    Some(strokes.iter().map(|s| s.to_vec()).collect())
}

fn poly_len(pts: &[[f32; 2]]) -> f32 {
    let mut s = 0.0f32;
    for i in 1..pts.len() {
        let dx = pts[i][0] - pts[i - 1][0];
        let dy = pts[i][1] - pts[i - 1][1];
        s += (dx * dx + dy * dy).sqrt();
    }
    s
}

fn chaikin_smooth(pts: &[[f32; 2]], iterations: usize) -> Vec<[f32; 2]> {
    let mut cur = pts.to_vec();
    for _ in 0..iterations {
        if cur.len() < 3 {
            break;
        }
        let mut next = Vec::with_capacity(cur.len() * 2);
        next.push(cur[0]);
        for i in 0..cur.len() - 1 {
            let a = cur[i];
            let b = cur[i + 1];
            next.push([a[0] * 0.75 + b[0] * 0.25, a[1] * 0.75 + b[1] * 0.25]);
            next.push([a[0] * 0.25 + b[0] * 0.75, a[1] * 0.25 + b[1] * 0.75]);
        }
        next.push(cur[cur.len() - 1]);
        cur = next;
    }
    cur
}

/// 对任意汉字执行五体拓扑前置重构（草书异体/笔势合并、小篆异体/上密下疏婉通重构）。
pub fn apply_script_topology(
    ch: char,
    script: &str,
    raw_strokes: &[Vec<[f32; 2]>],
    comp_slots: &[u8],
    kinds: &[StrokeKind],
) -> TopologyTransformResult {
    if script == "caoshu" {
        if let Some(allo) = lookup_cursive_allograph(ch) {
            let slots = vec![0u8; allo.len()];
            return TopologyTransformResult {
                strokes: allo,
                comp_slots: slots,
                source: "cursive_allograph",
            };
        }
        // 通用草法笔势合并：将同一部首内距离接近的连续短笔（点画/短横/折框）合并成连绵一势
        let mut fused: Vec<Vec<[f32; 2]>> = Vec::with_capacity(raw_strokes.len());
        let mut fused_slots: Vec<u8> = Vec::with_capacity(raw_strokes.len());
        let mut i = 0usize;
        while i < raw_strokes.len() {
            let slot_i = comp_slots.get(i).copied().unwrap_or(0);
            let mut chain = raw_strokes[i].clone();
            let mut merged_count = 1usize;

            while i + 1 < raw_strokes.len() && merged_count < 4 {
                let next_slot = comp_slots.get(i + 1).copied().unwrap_or(0);
                if next_slot != slot_i {
                    break;
                }
                let next = &raw_strokes[i + 1];
                let prev_end = chain[chain.len() - 1];
                let next_start = next[0];
                let gap = ((next_start[0] - prev_end[0]).powi(2)
                    + (next_start[1] - prev_end[1]).powi(2))
                .sqrt();
                let next_len = poly_len(next);
                let is_short_or_parallel = matches!(
                    kinds.get(i + 1).copied().unwrap_or(StrokeKind::Heng),
                    StrokeKind::Dian | StrokeKind::Heng | StrokeKind::Ti | StrokeKind::Zhe
                );
                if gap < 0.34 && (next_len < 0.42 || is_short_or_parallel) {
                    // 插入平滑牵丝过渡控制点，形成真实连笔回环
                    let mid = [
                        (prev_end[0] + next_start[0]) * 0.5 + (next_start[1] - prev_end[1]) * 0.08,
                        (prev_end[1] + next_start[1]) * 0.5 - (next_start[0] - prev_end[0]) * 0.08,
                    ];
                    chain.push([mid[0].clamp(0.03, 0.97), mid[1].clamp(0.03, 0.97)]);
                    chain.extend_from_slice(next);
                    i += 1;
                    merged_count += 1;
                } else {
                    break;
                }
            }
            fused.push(chaikin_smooth(&chain, 1));
            fused_slots.push(slot_i);
            i += 1;
        }
        return TopologyTransformResult {
            strokes: fused,
            comp_slots: fused_slots,
            source: "cursive_fused",
        };
    }

    if script == "zhuanshu" {
        if let Some(allo) = lookup_seal_allograph(ch) {
            let slots = vec![0u8; allo.len()];
            return TopologyTransformResult {
                strokes: allo,
                comp_slots: slots,
                source: "seal_allograph",
            };
        }
        // 通用小篆重构：上密下疏纵轴重映射、去钩圆转、玉筋均匀收尾
        let mut out = Vec::with_capacity(raw_strokes.len());
        for (si, st) in raw_strokes.iter().enumerate() {
            let kind = kinds.get(si).copied().unwrap_or(StrokeKind::Heng);
            let mut pts = st.clone();
            // 去除竖钩/弯钩末尾尖钩
            if kind == StrokeKind::Gou && pts.len() >= 3 {
                pts.pop();
            }
            // 上密下疏纵轴重映射：上半压缩收紧，下半垂脚舒展
            for p in &mut pts {
                let ny = p[1].clamp(0.0, 1.0);
                p[1] = (0.08 + 0.84 * ny.powf(0.86)).clamp(0.04, 0.96);
                // 略微向中轴收敛以增强小篆修长匀整感
                p[0] = (0.5 + (p[0] - 0.5) * 0.88).clamp(0.06, 0.94);
            }
            out.push(chaikin_smooth(&pts, 2));
        }
        return TopologyTransformResult {
            strokes: out,
            comp_slots: comp_slots.to_vec(),
            source: "seal_reconstructed",
        };
    }

    TopologyTransformResult {
        strokes: raw_strokes.to_vec(),
        comp_slots: comp_slots.to_vec(),
        source: "canonical",
    }
}

/// 纯 Rust 零依赖 3D 骨架可视化预览渲染器（RGBA8，供 PWA/WASM 实时叠加在宣纸画布上）。
///
/// - 浅灰虚线框 + 米字格辅助线；
/// - 落笔轨迹按压力/Z 高度着色：深朱砂（重按）→ 琥珀金（中行）→ 淡橙（轻提）；
/// - 提笔空中移位（`airborne_to_next`）用青灰虚线标示；
/// - 每笔起笔绘制深色圆点，主笔轨迹略加粗。
pub fn render_skeleton_preview_rgba(
    plan: &CalligraphyStrokePlan,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let w = width.max(1) as usize;
    let h = height.max(1) as usize;
    let mut buf = vec![0u8; w * h * 4];

    let blend_px = |buf: &mut [u8], x: i32, y: i32, r: u8, g: u8, b: u8, a: u8| {
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a == 0 {
            return;
        }
        let idx = (y as usize * w + x as usize) * 4;
        let sa = f32::from(a) / 255.0;
        let da = f32::from(buf[idx + 3]) / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 1e-5 {
            return;
        }
        let inv = 1.0 / out_a;
        buf[idx] = ((f32::from(r) * sa + f32::from(buf[idx]) * da * (1.0 - sa)) * inv)
            .clamp(0.0, 255.0) as u8;
        buf[idx + 1] = ((f32::from(g) * sa + f32::from(buf[idx + 1]) * da * (1.0 - sa)) * inv)
            .clamp(0.0, 255.0) as u8;
        buf[idx + 2] = ((f32::from(b) * sa + f32::from(buf[idx + 2]) * da * (1.0 - sa)) * inv)
            .clamp(0.0, 255.0) as u8;
        buf[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
    };

    let draw_disc = |buf: &mut [u8], cx: f32, cy: f32, rad: f32, rgba: [u8; 4]| {
        let r_ceil = rad.ceil() as i32;
        let x0 = cx.floor() as i32 - r_ceil;
        let x1 = cx.ceil() as i32 + r_ceil;
        let y0 = cy.floor() as i32 - r_ceil;
        let y1 = cy.ceil() as i32 + r_ceil;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = ((px as f32 + 0.5 - cx).powi(2) + (py as f32 + 0.5 - cy).powi(2)).sqrt();
                if d <= rad + 0.75 {
                    let cov = ((rad + 0.75 - d) / 1.25).clamp(0.0, 1.0);
                    let a = (f32::from(rgba[3]) * cov) as u8;
                    blend_px(buf, px, py, rgba[0], rgba[1], rgba[2], a);
                }
            }
        }
    };

    let draw_seg = |buf: &mut [u8],
                    x0: f32,
                    y0: f32,
                    x1: f32,
                    y1: f32,
                    rad: f32,
                    rgba: [u8; 4],
                    dashed: bool| {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let dist = (dx * dx + dy * dy).sqrt();
        let steps = (dist / 1.5).ceil().max(1.0) as usize;
        for k in 0..=steps {
            if dashed && ((k / 4) % 2 == 1) {
                continue;
            }
            let u = k as f32 / steps as f32;
            draw_disc(buf, x0 + dx * u, y0 + dy * u, rad, rgba);
        }
    };

    let grid_col = [165u8, 128, 108, 72];
    let air_col = [64u8, 148, 186, 130];

    for ch in &plan.characters {
        let [bx, by, bw, bh] = ch.box_rect;
        // 外框与米字格中线
        draw_seg(&mut buf, bx, by, bx + bw, by, 0.8, grid_col, false);
        draw_seg(
            &mut buf,
            bx + bw,
            by,
            bx + bw,
            by + bh,
            0.8,
            grid_col,
            false,
        );
        draw_seg(
            &mut buf,
            bx + bw,
            by + bh,
            bx,
            by + bh,
            0.8,
            grid_col,
            false,
        );
        draw_seg(&mut buf, bx, by + bh, bx, by, 0.8, grid_col, false);
        draw_seg(
            &mut buf,
            bx + bw * 0.5,
            by,
            bx + bw * 0.5,
            by + bh,
            0.6,
            grid_col,
            true,
        );
        draw_seg(
            &mut buf,
            bx,
            by + bh * 0.5,
            bx + bw,
            by + bh * 0.5,
            0.6,
            grid_col,
            true,
        );

        for st in &ch.strokes {
            let base_r = if st.is_primary { 2.2 } else { 1.5 };
            for i in 1..st.points.len() {
                let a = &st.points[i - 1];
                let b = &st.points[i];
                let p = ((a.pressure + b.pressure) * 0.5).clamp(0.0, 1.0);
                // 压力越大越偏朱红，轻提越偏琥珀金
                let r = (195.0 + 45.0 * p) as u8;
                let g = (170.0 - 125.0 * p).clamp(30.0, 200.0) as u8;
                let bl = (58.0 - 30.0 * p).clamp(20.0, 90.0) as u8;
                let rad = base_r * (0.55 + 0.85 * p);
                draw_seg(&mut buf, a.x, a.y, b.x, b.y, rad, [r, g, bl, 220], false);
            }
            // 起笔圆点标注
            if let Some(first) = st.points.first() {
                draw_disc(&mut buf, first.x, first.y, base_r + 1.4, [155, 24, 24, 240]);
            }
            // 空中提笔移位虚线
            if st.airborne_to_next.len() >= 2 {
                if let Some(last) = st.points.last() {
                    let first_air = &st.airborne_to_next[0];
                    draw_seg(
                        &mut buf,
                        last.x,
                        last.y,
                        first_air.x,
                        first_air.y,
                        1.0,
                        air_col,
                        true,
                    );
                }
                for i in 1..st.airborne_to_next.len() {
                    let a = &st.airborne_to_next[i - 1];
                    let b = &st.airborne_to_next[i];
                    draw_seg(&mut buf, a.x, a.y, b.x, b.y, 1.0, air_col, true);
                }
            }
        }
    }

    buf
}
