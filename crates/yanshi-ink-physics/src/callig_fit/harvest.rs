//! 偏旁原型收割、多版字体画像聚合与四列视觉对比图渲染。

use super::*;

/// 从高置信度拟合单字（`topology_source == "skeleton_prior"` 且 `soft_iou >= 0.72`）中
/// 按 `component_slot < 3` 分组收割子字偏旁/部件原型，按 `(slot, structure_kind, stroke_kinds)` 去重择优。
pub fn harvest_radical_prototypes(
    fitted_chars: &[FittedCharResult],
) -> Vec<HarvestedRadicalPrototype> {
    let mut best_by_key: Vec<HarvestedRadicalPrototype> = Vec::new();

    for fc in fitted_chars {
        if fc.topology_source != "skeleton_prior" || fc.final_metrics.soft_iou < 0.72 {
            continue;
        }
        let mut cx0 = f32::INFINITY;
        let mut cy0 = f32::INFINITY;
        let mut cx1 = f32::NEG_INFINITY;
        let mut cy1 = f32::NEG_INFINITY;
        for st in &fc.strokes {
            for pt in &st.points {
                cx0 = cx0.min(pt.x);
                cy0 = cy0.min(pt.y);
                cx1 = cx1.max(pt.x);
                cy1 = cy1.max(pt.y);
            }
        }
        let char_w = (cx1 - cx0).max(1.0);
        let char_h = (cy1 - cy0).max(1.0);
        // 计算该字有效笔宽中位数，用于归一化偏旁内各笔的相对轻重比例
        let eff_stroke_width = |st: &PlannedStroke| -> f32 {
            let mut sum = 0.0f32;
            let mut cnt = 0usize;
            for pt in &st.points {
                if let (Some(wl), Some(wr)) = (pt.width_left, pt.width_right) {
                    sum += wl + wr;
                    cnt += 1;
                }
            }
            if cnt > 0 {
                (sum / cnt as f32).max(1.0)
            } else {
                st.brush_size_px.max(1.0)
            }
        };
        let mut char_widths: Vec<f32> = fc.strokes.iter().map(eff_stroke_width).collect();
        char_widths.sort_by(|a, b| a.total_cmp(b));
        let char_med_w = if char_widths.is_empty() {
            8.0
        } else {
            char_widths[char_widths.len() / 2].max(1.0)
        };
        let Some(ch) = fc.ch.chars().next() else {
            continue;
        };
        let structure_kind = lookup_hanzi_record(ch)
            .map(|r| r.structure_kind)
            .unwrap_or(StructureKind::Atomic);

        for slot in 0u8..3u8 {
            let group: Vec<&PlannedStroke> = fc
                .strokes
                .iter()
                .filter(|st| st.component_slot == slot && st.points.len() >= 2)
                .collect();
            if group.len() < 2 {
                continue;
            }
            let mut rx0 = f32::INFINITY;
            let mut ry0 = f32::INFINITY;
            let mut rx1 = f32::NEG_INFINITY;
            let mut ry1 = f32::NEG_INFINITY;
            for st in &group {
                for pt in &st.points {
                    rx0 = rx0.min(pt.x);
                    ry0 = ry0.min(pt.y);
                    rx1 = rx1.max(pt.x);
                    ry1 = ry1.max(pt.y);
                }
            }
            let rw = rx1 - rx0;
            let rh = ry1 - ry0;
            if rw < 4.0 || rh < 4.0 {
                continue;
            }
            // 顶层主部件面积门禁（借鉴宣和瘦金 V28.1 depth==1 原则）：过滤嵌套过小/挤压子部件，防止污染偏旁库
            if (rw * rh) < (char_w * char_h) * 0.035 && rw < char_w * 0.18 && rh < char_h * 0.28 {
                continue;
            }
            let is_dense_roof = structure_kind == StructureKind::TopBottom
                && slot == 0
                && group.len() >= 4
                && (rh / rw.max(1.0)) < 0.38;

            let mut stroke_kinds = Vec::with_capacity(group.len());
            let mut strokes_norm = Vec::with_capacity(group.len());
            let mut entry_styles = Vec::with_capacity(group.len());
            let mut exit_styles = Vec::with_capacity(group.len());
            let mut stroke_width_ratios = Vec::with_capacity(group.len());
            let mut tilt_sum = 0.0f32;
            let mut tilt_cnt = 0usize;

            for st in &group {
                stroke_kinds.push(st.kind);
                entry_styles.push(st.entry_style.clone());
                exit_styles.push(st.exit_style.clone());
                let max_wr = if is_dense_roof { 1.02 } else { 1.55 };
                let w_ratio = (eff_stroke_width(st) / char_med_w).clamp(0.65, max_wr);
                stroke_width_ratios.push((w_ratio * 1000.0).round() / 1000.0);

                if st.kind == StrokeKind::Heng {
                    let p0 = &st.points[0];
                    let p1 = &st.points[st.points.len() - 1];
                    let dx = p1.x - p0.x;
                    let dy = p1.y - p0.y;
                    if dx.abs() > 2.0 {
                        let deg = (-dy).atan2(dx.abs()).to_degrees().clamp(-25.0, 25.0);
                        tilt_sum += deg;
                        tilt_cnt += 1;
                    }
                }

                // 均匀下采样至最多 9 点并归一化到部件局部包围盒 [0, 1] x [0, 1]
                let n_src = st.points.len();
                let n_out = n_src.min(9);
                let mut norm_pts = Vec::with_capacity(n_out);
                for k in 0..n_out {
                    let idx = if n_out <= 1 {
                        0
                    } else {
                        ((k * (n_src - 1)) + (n_out - 1) / 2) / (n_out - 1)
                    };
                    let pt = &st.points[idx.min(n_src - 1)];
                    norm_pts.push([
                        ((pt.x - rx0) / rw).clamp(0.0, 1.0),
                        ((pt.y - ry0) / rh).clamp(0.0, 1.0),
                    ]);
                }
                strokes_norm.push(norm_pts);
            }

            let proto = HarvestedRadicalPrototype {
                source_char: ch,
                component_slot: slot,
                structure_kind,
                stroke_kinds,
                strokes_norm,
                entry_styles,
                exit_styles,
                stroke_width_ratios,
                aspect_ratio: ((rh / rw.max(1.0)).clamp(0.20, 5.0) * 1000.0).round() / 1000.0,
                mean_heng_tilt_deg: if tilt_cnt > 0 {
                    ((tilt_sum / tilt_cnt as f32) * 100.0).round() / 100.0
                } else {
                    0.0
                },
                width_ratio: ((rw / char_w).clamp(0.10, 1.0) * 1000.0).round() / 1000.0,
                source_iou: (fc.final_metrics.soft_iou * 10000.0).round() / 10000.0,
            };

            if let Some(existing) = best_by_key.iter_mut().find(|e| {
                e.component_slot == proto.component_slot
                    && e.structure_kind == proto.structure_kind
                    && e.stroke_kinds == proto.stroke_kinds
            }) {
                if proto.source_iou > existing.source_iou {
                    *existing = proto;
                }
            } else {
                best_by_key.push(proto);
            }
        }
    }

    best_by_key.sort_by(|a, b| {
        a.component_slot
            .cmp(&b.component_slot)
            .then_with(|| a.source_char.cmp(&b.source_char))
    });
    best_by_key
}

/// 合并多幅同书家碑帖拟合收割的子字偏旁原型库，按 `(slot, structure_kind, stroke_kinds)` 保留最高 IoU 原型。
pub fn merge_harvested_radicals(
    libraries: &[&[HarvestedRadicalPrototype]],
) -> Vec<HarvestedRadicalPrototype> {
    let mut merged: Vec<HarvestedRadicalPrototype> = Vec::new();
    for lib in libraries {
        for proto in *lib {
            if let Some(existing) = merged.iter_mut().find(|e| {
                e.component_slot == proto.component_slot
                    && e.structure_kind == proto.structure_kind
                    && e.stroke_kinds == proto.stroke_kinds
            }) {
                if proto.source_iou > existing.source_iou {
                    *existing = proto.clone();
                }
            } else {
                merged.push(proto.clone());
            }
        }
    }
    merged.sort_by(|a, b| {
        a.component_slot
            .cmp(&b.component_slot)
            .then_with(|| a.source_char.cmp(&b.source_char))
    });
    merged
}

/// 多页/多幅同书家碑帖逆向分析聚合出的完整字体风格包（可直接驱动整篇未见新字生成）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergedFontProfile {
    pub script: String,
    pub plate_count: usize,
    pub total_chars: usize,
    pub mean_soft_iou: f32,
    pub dna: MasterStyleDNA,
    pub material_rig: MaterialRig,
    pub harvested_radicals: Vec<HarvestedRadicalPrototype>,
}

/// 将多幅同书家碑帖的 `FitPlateResult` 按 IoU×字数加权聚合为统一字体风格包，
/// 连续结字/笔法/材料参数加权平均，离散笔法属性按权重投票，子字偏旁库自动去重择优合并。
pub fn merge_fit_plate_results(plates: &[&FitPlateResult]) -> Option<MergedFontProfile> {
    if plates.is_empty() {
        return None;
    }
    let best_plate = *plates
        .iter()
        .max_by(|a, b| a.mean_final_iou.total_cmp(&b.mean_final_iou))?;
    let mut dna = best_plate.extracted_dna.clone();
    let mut rig = best_plate.extracted_material_rig.clone();

    let mut w_total = 0.0f32;
    let mut total_chars = 0usize;
    let mut iou_sum = 0.0f32;
    let mut heng_w = 0.0f32;
    let mut shu_w = 0.0f32;
    let mut heng_tilt = 0.0f32;
    let mut aspect = 0.0f32;
    let mut lr_bal = 0.0f32;
    let mut palace = 0.0f32;
    let mut slant = 0.0f32;
    let mut cg_y = 0.0f32;
    let mut press_amp = 0.0f32;
    let mut water = 0.0f32;
    let mut tip_ink = 0.0f32;
    let mut belly_ink = 0.0f32;

    let mut brush_votes: Vec<(String, f32)> = Vec::new();
    let mut edge_votes: Vec<(String, f32)> = Vec::new();
    let mut corner_votes: Vec<(String, f32)> = Vec::new();
    let add_vote = |votes: &mut Vec<(String, f32)>, key: &str, w: f32| {
        if let Some((_, acc)) = votes.iter_mut().find(|(k, _)| k == key) {
            *acc += w;
        } else {
            votes.push((key.to_string(), w));
        }
    };

    let mut rad_slices: Vec<&[HarvestedRadicalPrototype]> = Vec::with_capacity(plates.len());
    for p in plates {
        let n_c = p.characters.len().max(1);
        let w = (n_c as f32) * p.mean_final_iou.clamp(0.20, 1.0);
        w_total += w;
        total_chars += p.characters.len();
        iou_sum += p.mean_final_iou * n_c as f32;

        heng_w += p.extracted_dna.stroke_metrics.heng_weight * w;
        shu_w += p.extracted_dna.stroke_metrics.shu_weight * w;
        heng_tilt += p.extracted_dna.stroke_metrics.heng_tilt_deg * w;
        aspect += p.extracted_dna.structure.aspect_ratio * w;
        lr_bal += p.extracted_dna.structure.lr_balance * w;
        palace += p.extracted_dna.temperament.palace_tension * w;
        slant += p.extracted_dna.temperament.axis_slant_deg * w;
        cg_y += p.extracted_dna.temperament.center_of_gravity_y * w;
        press_amp += p.extracted_dna.brushwork.press_lift_amp * w;

        water += p.extracted_material_rig.water_load * w;
        tip_ink += p.extracted_material_rig.tip_ink * w;
        belly_ink += p.extracted_material_rig.belly_ink * w;

        add_vote(&mut brush_votes, &p.extracted_material_rig.brush_name, w);
        add_vote(&mut edge_votes, &p.extracted_dna.brushwork.default_edge, w);
        add_vote(
            &mut corner_votes,
            &p.extracted_dna.brushwork.corner_style,
            w,
        );
        rad_slices.push(&p.harvested_radicals);
    }

    let inv_w = 1.0 / w_total.max(1e-4);
    dna.stroke_metrics.heng_weight = (heng_w * inv_w).clamp(0.55, 1.45);
    dna.stroke_metrics.shu_weight = (shu_w * inv_w).clamp(0.65, 1.55);
    dna.stroke_metrics.heng_tilt_deg = (heng_tilt * inv_w).clamp(-4.0, 16.0);
    dna.structure.aspect_ratio = (aspect * inv_w).clamp(0.66, 1.38);
    dna.structure.lr_balance = (lr_bal * inv_w).clamp(-0.35, 0.45);
    dna.temperament.palace_tension = (palace * inv_w).clamp(-0.95, 0.95);
    dna.temperament.axis_slant_deg = (slant * inv_w).clamp(-10.0, 10.0);
    dna.temperament.center_of_gravity_y = (cg_y * inv_w).clamp(0.38, 0.60);
    dna.brushwork.press_lift_amp = (press_amp * inv_w).clamp(0.22, 0.95);

    if let Some((best_edge, _)) = edge_votes.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
        dna.brushwork.default_edge = best_edge.clone();
    }
    if let Some((best_corner, _)) = corner_votes.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
        dna.brushwork.corner_style = best_corner.clone();
    }

    rig.water_load = (water * inv_w).clamp(0.08, 0.92);
    rig.tip_ink = (tip_ink * inv_w).clamp(0.18, 1.0);
    rig.belly_ink = (belly_ink * inv_w).clamp(0.14, 0.96);
    if let Some((best_brush, _)) = brush_votes.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
        rig.brush_name = best_brush.clone();
    }

    let harvested_radicals = merge_harvested_radicals(&rad_slices);
    let mean_soft_iou = iou_sum / total_chars.max(1) as f32;
    Some(MergedFontProfile {
        script: best_plate.script.clone(),
        plate_count: plates.len(),
        total_chars,
        mean_soft_iou,
        dna,
        material_rig: rig,
        harvested_radicals,
    })
}

/// 生成四列视觉对比图 RGBA（每行一个字：`[真迹原图 | 骨架热启动 | 迭代拟合结果 | 像素误差热力图]`）。
pub fn render_fit_comparison_sheet(res: &FitPlateResult) -> (u32, u32, Vec<u8>) {
    let cell = res.work_size_px.max(64) as usize;
    let gap = 8usize;
    let cols = 4usize;
    let rows = res.characters.len().max(1);
    let out_w = cols * cell + (cols + 1) * gap;
    let out_h = rows * cell + (rows + 1) * gap;
    let mut rgba = vec![235u8; out_w * out_h * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 236;
        px[1] = 231;
        px[2] = 219;
        px[3] = 255;
    }

    let blit_ink = |dst: &mut [u8], src: &[f32], ox: usize, oy: usize| {
        if src.len() < cell * cell {
            return;
        }
        for y in 0..cell {
            for x in 0..cell {
                let v = src[y * cell + x].clamp(0.0, 1.0);
                let r = (246.0 * (1.0 - v) + 14.0 * v).clamp(0.0, 255.0) as u8;
                let g = (241.0 * (1.0 - v) + 12.0 * v).clamp(0.0, 255.0) as u8;
                let b = (229.0 * (1.0 - v) + 10.0 * v).clamp(0.0, 255.0) as u8;
                let o = ((oy + y) * out_w + (ox + x)) * 4;
                dst[o] = r;
                dst[o + 1] = g;
                dst[o + 2] = b;
                dst[o + 3] = 255;
            }
        }
    };

    for (ri, ch) in res.characters.iter().enumerate() {
        let oy = gap + ri * (cell + gap);
        blit_ink(&mut rgba, &ch.target_work_ink, gap, oy);
        blit_ink(&mut rgba, &ch.warm_work_ink, gap + (cell + gap), oy);
        blit_ink(&mut rgba, &ch.final_work_ink, gap + 2 * (cell + gap), oy);

        let ox = gap + 3 * (cell + gap);
        if ch.target_work_ink.len() >= cell * cell && ch.final_work_ink.len() >= cell * cell {
            for y in 0..cell {
                for x in 0..cell {
                    let t = ch.target_work_ink[y * cell + x];
                    let p = ch.final_work_ink[y * cell + x];
                    let diff = p - t;
                    let (r, g, b) = if diff.abs() < 0.06 {
                        let base = (246.0 - t * 170.0).clamp(40.0, 246.0) as u8;
                        (base, base, base)
                    } else if diff > 0.0 {
                        let s = (diff * 2.2).clamp(0.0, 1.0);
                        (235, (210.0 * (1.0 - s)) as u8, (200.0 * (1.0 - s)) as u8)
                    } else {
                        let s = ((-diff) * 2.2).clamp(0.0, 1.0);
                        ((200.0 * (1.0 - s)) as u8, (210.0 * (1.0 - s)) as u8, 235)
                    };
                    let o = ((oy + y) * out_w + (ox + x)) * 4;
                    rgba[o] = r;
                    rgba[o + 1] = g;
                    rgba[o + 2] = b;
                    rgba[o + 3] = 255;
                }
            }
        }
    }

    (out_w as u32, out_h as u32, rgba)
}
