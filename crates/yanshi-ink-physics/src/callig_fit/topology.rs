//! 拓扑追踪与多假设择优：中轴骨架提取、毛刺净化与 H1/H2/H3 多假设联合打分。

use super::*;

/// 剥离连接到分叉口的短毛刺（最多 3 轮、每轮 <= 3px），并安全处理贴到网格边界的骨架。
fn prune_short_spurs(skel: &mut [u8], size: usize) {
    if size < 2 || skel.len() < size * size {
        return;
    }
    let nbrs: [(isize, isize); 8] = [
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (-1, 0),
        (-1, -1),
        (0, -1),
        (1, -1),
    ];
    let degree = |x: usize, y: usize, grid: &[u8]| -> usize {
        let mut d = 0usize;
        for &(dx, dy) in &nbrs {
            let nx = x as isize + dx;
            let ny = y as isize + dy;
            if nx >= 0
                && ny >= 0
                && (nx as usize) < size
                && (ny as usize) < size
                && grid[(ny as usize) * size + (nx as usize)] != 0
            {
                d += 1;
            }
        }
        d
    };

    for _ in 0..3 {
        let mut spurs = Vec::new();
        for y in 1..size - 1 {
            for x in 1..size - 1 {
                if skel[y * size + x] != 0 && degree(x, y, skel) == 1 {
                    let mut branch = vec![(x, y)];
                    let mut cx = x;
                    let mut cy = y;
                    let mut prev = (x, y);
                    let mut hit_junction = false;
                    for _step in 0..3 {
                        let mut next = None;
                        for &(dx, dy) in &nbrs {
                            let nx_i = cx as isize + dx;
                            let ny_i = cy as isize + dy;
                            if nx_i < 0
                                || ny_i < 0
                                || nx_i >= size as isize
                                || ny_i >= size as isize
                            {
                                continue;
                            }
                            let nx = nx_i as usize;
                            let ny = ny_i as usize;
                            if (nx, ny) != prev && skel[ny * size + nx] != 0 {
                                next = Some((nx, ny));
                                break;
                            }
                        }
                        if let Some((nx, ny)) = next {
                            if degree(nx, ny, skel) >= 3 {
                                hit_junction = true;
                                break;
                            }
                            branch.push((nx, ny));
                            prev = (cx, cy);
                            cx = nx;
                            cy = ny;
                        } else {
                            break;
                        }
                    }
                    if hit_junction {
                        spurs.extend(branch);
                    }
                }
            }
        }
        if spurs.is_empty() {
            break;
        }
        for (sx, sy) in spurs {
            skel[sy * size + sx] = 0;
        }
    }
}

/// Zhang-Suen 细化 + 连通域去噪 + 毛刺剪枝 + 共线断笔缝合 + 端头延伸到墨迹边界 + EDT 半径反演。
pub(super) fn extract_strokes_from_ink_skeleton(
    target_ink: &[f32],
    size: usize,
    max_strokes: usize,
    is_cursive: bool,
) -> Vec<PlannedStroke> {
    let n = size * size;
    if size < 16 || target_ink.len() < n {
        return Vec::new();
    }

    let mut active_vals: Vec<f32> = target_ink.iter().copied().filter(|&v| v > 0.08).collect();
    if active_vals.len() < 12 {
        return Vec::new();
    }
    active_vals.sort_by(|a, b| a.total_cmp(b));
    let p90 = active_vals[((active_vals.len() * 90) / 100).min(active_vals.len() - 1)];
    let thresh = if p90 < 0.56 || is_cursive {
        (p90 * 0.22).clamp(0.08, 0.34)
    } else {
        (p90 * 0.28).clamp(0.14, 0.40)
    };

    // Canny 式滞后双阈值：高阈值锚定主干，低阈值沿 8-邻域连通生长吸纳枯笔飞白与细弱牵丝
    let t_low = if is_cursive || p90 < 0.56 {
        (thresh * 0.45).clamp(0.055, 0.16)
    } else {
        (thresh * 0.58).clamp(0.08, 0.22)
    };
    let mut mask = vec![0u8; n];
    let mut hq = Vec::with_capacity(1024);
    for (i, &val) in target_ink.iter().take(n).enumerate() {
        if val >= thresh {
            mask[i] = 1;
            hq.push(i);
        }
    }
    let mut hhead = 0usize;
    while hhead < hq.len() {
        let idx = hq[hhead];
        hhead += 1;
        let cx = idx % size;
        let cy = idx / size;
        for dy in -1isize..=1 {
            for dx in -1isize..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = cx as isize + dx;
                let ny = cy as isize + dy;
                if nx >= 0 && ny >= 0 && (nx as usize) < size && (ny as usize) < size {
                    let nidx = (ny as usize) * size + (nx as usize);
                    if mask[nidx] == 0 && target_ink[nidx] >= t_low {
                        mask[nidx] = 1;
                        hq.push(nidx);
                    }
                }
            }
        }
    }

    // 连通域过滤：移除微小噪点块
    let min_cc_area = ((n as f32) * 0.0007).round().clamp(8.0, 20.0) as usize;
    let mut visited_cc = vec![false; n];
    let mut queue = Vec::with_capacity(256);
    let mut comp = Vec::with_capacity(256);
    for sy in 0..size {
        for sx in 0..size {
            let sidx = sy * size + sx;
            if visited_cc[sidx] || mask[sidx] == 0 {
                continue;
            }
            visited_cc[sidx] = true;
            queue.clear();
            comp.clear();
            queue.push((sx, sy));
            let mut head = 0usize;
            while head < queue.len() {
                let (cx, cy) = queue[head];
                head += 1;
                comp.push(cy * size + cx);
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < size && (ny as usize) < size {
                            let ux = nx as usize;
                            let uy = ny as usize;
                            let nidx = uy * size + ux;
                            if !visited_cc[nidx] && mask[nidx] != 0 {
                                visited_cc[nidx] = true;
                                queue.push((ux, uy));
                            }
                        }
                    }
                }
            }
            if comp.len() < min_cc_area {
                for &idx in &comp {
                    mask[idx] = 0;
                }
            }
        }
    }

    // 3x3 闭运算填补细微飞白针孔
    let mut closed = mask.clone();
    for y in 1..size - 1 {
        for x in 1..size - 1 {
            if mask[y * size + x] == 0 {
                let mut hit = 0u8;
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if mask[((y as isize + dy) as usize) * size + (x as isize + dx) as usize]
                            != 0
                        {
                            hit += 1;
                        }
                    }
                }
                if hit >= 5 {
                    closed[y * size + x] = 1;
                }
            }
        }
    }

    // 精确 O(N) 内部欧氏距离变换（EDT）估计每处局部笔画半径
    let dist = crate::tile_field::exact_edt_2d(size, size, Some(20.0), |i| closed[i] == 0);

    // Zhang-Suen 细化
    let mut skel = closed;
    let mut to_del = Vec::new();
    for _iter in 0..36 {
        let mut changed = false;
        for step in 0..2 {
            to_del.clear();
            for y in 1..size - 1 {
                for x in 1..size - 1 {
                    let idx = y * size + x;
                    if skel[idx] == 0 {
                        continue;
                    }
                    let p2 = skel[(y - 1) * size + x];
                    let p3 = skel[(y - 1) * size + x + 1];
                    let p4 = skel[y * size + x + 1];
                    let p5 = skel[(y + 1) * size + x + 1];
                    let p6 = skel[(y + 1) * size + x];
                    let p7 = skel[(y + 1) * size + x - 1];
                    let p8 = skel[y * size + x - 1];
                    let p9 = skel[(y - 1) * size + x - 1];
                    let b = p2 + p3 + p4 + p5 + p6 + p7 + p8 + p9;
                    if !(2..=6).contains(&b) {
                        continue;
                    }
                    let ring = [p2, p3, p4, p5, p6, p7, p8, p9, p2];
                    let mut a = 0u8;
                    for k in 0..8 {
                        if ring[k] == 0 && ring[k + 1] == 1 {
                            a += 1;
                        }
                    }
                    if a != 1 {
                        continue;
                    }
                    let cond = if step == 0 {
                        p2 * p4 * p6 == 0 && p4 * p6 * p8 == 0
                    } else {
                        p2 * p4 * p8 == 0 && p2 * p6 * p8 == 0
                    };
                    if cond {
                        to_del.push(idx);
                    }
                }
            }
            if !to_del.is_empty() {
                changed = true;
                for &idx in &to_del {
                    skel[idx] = 0;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // 短毛刺剪枝（最多 3 轮剥离连接到分叉口的 <= 3px 细毛刺）
    prune_short_spurs(&mut skel, size);

    let nbrs: [(isize, isize); 8] = [
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (-1, 0),
        (-1, -1),
        (0, -1),
        (1, -1),
    ];
    let degree = |x: usize, y: usize, grid: &[u8]| -> usize {
        let mut d = 0usize;
        for &(dx, dy) in &nbrs {
            let nx = x as isize + dx;
            let ny = y as isize + dy;
            if nx >= 0
                && ny >= 0
                && (nx as usize) < size
                && (ny as usize) < size
                && grid[(ny as usize) * size + (nx as usize)] != 0
            {
                d += 1;
            }
        }
        d
    };

    let mut endpoints = Vec::new();
    let mut others = Vec::new();
    for y in 1..size - 1 {
        for x in 1..size - 1 {
            if skel[y * size + x] != 0 {
                if degree(x, y, &skel) == 1 {
                    endpoints.push((x, y));
                } else {
                    others.push((x, y));
                }
            }
        }
    }
    endpoints.sort_by_key(|&(x, y)| (y, x));
    others.sort_by_key(|&(x, y)| (y, x));

    let mut visited = vec![false; n];
    let mut raw_paths: Vec<Vec<(f32, f32, f32)>> = Vec::new();

    for &(sx, sy) in endpoints.iter().chain(others.iter()) {
        if visited[sy * size + sx] {
            continue;
        }
        let mut path: Vec<(f32, f32, f32)> = Vec::new();
        let mut cx = sx;
        let mut cy = sy;
        let mut prev_dir: Option<(f32, f32)> = None;
        loop {
            let idx = cy * size + cx;
            visited[idx] = true;
            path.push((cx as f32 + 0.5, cy as f32 + 0.5, dist[idx].max(1.0)));

            let mut best: Option<(usize, usize, f32)> = None;
            for &(dx, dy) in &nbrs {
                let nx = cx as isize + dx;
                let ny = cy as isize + dy;
                if nx < 0 || ny < 0 || (nx as usize) >= size || (ny as usize) >= size {
                    continue;
                }
                let ux = nx as usize;
                let uy = ny as usize;
                let nidx = uy * size + ux;
                if skel[nidx] == 0 || visited[nidx] {
                    continue;
                }
                let len = ((dx * dx + dy * dy) as f32).sqrt();
                let ux_d = dx as f32 / len;
                let uy_d = dy as f32 / len;
                let score = if let Some((px, py)) = prev_dir {
                    px * ux_d + py * uy_d + dist[nidx] * 0.02
                } else {
                    dist[nidx] * 0.05
                };
                if best.is_none_or(|b| score > b.2) {
                    best = Some((ux, uy, score));
                }
            }
            if let Some((nx, ny, _)) = best {
                let dx = nx as f32 - cx as f32;
                let dy = ny as f32 - cy as f32;
                let len = (dx * dx + dy * dy).sqrt().max(1e-4);
                prev_dir = Some((dx / len, dy / len));
                cx = nx;
                cy = ny;
            } else {
                break;
            }
        }
        let max_r = path.iter().map(|q| q.2).fold(0.0f32, f32::max);
        if path.len() >= 4 || (path.len() >= 2 && max_r >= 1.8) {
            raw_paths.push(path);
        }
    }

    if raw_paths.is_empty() {
        return Vec::new();
    }

    // 共线断笔缝合：将交叉口处被打断的共线片段重新连成连续长笔画
    let end_tangent = |p: &[(f32, f32, f32)], at_end: bool| -> (f32, f32) {
        let len = p.len();
        if len < 2 {
            return (1.0, 0.0);
        }
        let k = 4.min(len - 1);
        let (dx, dy) = if at_end {
            (
                p[len - 1].0 - p[len - 1 - k].0,
                p[len - 1].1 - p[len - 1 - k].1,
            )
        } else {
            (p[0].0 - p[k].0, p[0].1 - p[k].1)
        };
        let d = (dx * dx + dy * dy).sqrt().max(1e-4);
        (dx / d, dy / d)
    };
    loop {
        let mut best_merge: Option<(usize, usize, bool, bool, f32)> = None;
        for i in 0..raw_paths.len() {
            for j in (i + 1)..raw_paths.len() {
                for &i_end in &[true, false] {
                    let pi = if i_end {
                        *raw_paths[i].last().unwrap()
                    } else {
                        raw_paths[i][0]
                    };
                    let ti = end_tangent(&raw_paths[i], i_end);
                    for &j_end in &[false, true] {
                        let pj = if j_end {
                            *raw_paths[j].last().unwrap()
                        } else {
                            raw_paths[j][0]
                        };
                        let dx = pj.0 - pi.0;
                        let dy = pj.1 - pi.1;
                        let gap = (dx * dx + dy * dy).sqrt();
                        let max_stitch_gap = if is_cursive { 10.5 } else { 6.5 };
                        if gap > max_stitch_gap {
                            continue;
                        }
                        let tj = end_tangent(&raw_paths[j], j_end);
                        // 两条向外切线应近似反向（dot < -0.62）
                        let dir_align = -(ti.0 * tj.0 + ti.1 * tj.1);
                        if dir_align < 0.62 {
                            continue;
                        }
                        let bridge_ok = if gap > 1.2 {
                            let bx = dx / gap;
                            let by = dy / gap;
                            ti.0 * bx + ti.1 * by > 0.55
                        } else {
                            true
                        };
                        if !bridge_ok {
                            continue;
                        }
                        let score = dir_align * 2.0 - gap * 0.2;
                        if best_merge.is_none_or(|b| score > b.4) {
                            best_merge = Some((i, j, i_end, j_end, score));
                        }
                    }
                }
            }
        }
        if let Some((i, j, i_end, j_end, _)) = best_merge {
            let mut pj = raw_paths.remove(j);
            let mut pi = raw_paths.remove(i);
            if !i_end {
                pi.reverse();
            }
            if j_end {
                pj.reverse();
            }
            pi.extend(pj);
            raw_paths.push(pi);
        } else {
            break;
        }
    }

    raw_paths.retain(|p| {
        p.len() >= 4 || (p.len() >= 2 && p.iter().map(|q| q.2).fold(0.0f32, f32::max) >= 1.8)
    });
    if raw_paths.is_empty() {
        return Vec::new();
    }

    // 端头精确延伸到真迹墨迹边界（补偿 Zhang-Suen 细化导致的首尾半径缩水）
    let sample_ink = |x: f32, y: f32| -> f32 {
        let ix = x.round() as isize;
        let iy = y.round() as isize;
        if ix < 0 || iy < 0 || ix >= size as isize || iy >= size as isize {
            0.0
        } else {
            target_ink[iy as usize * size + ix as usize]
        }
    };
    for p in &mut raw_paths {
        if p.len() >= 4 {
            // 起点反向延伸
            let t0 = end_tangent(p, false);
            let r0 = p[0].2;
            let max_ext = (r0 * 0.90).clamp(1.0, 7.0);
            let mut ext_start = Vec::new();
            let mut step = 0.8f32;
            while step <= max_ext {
                let nx = (p[0].0 + t0.0 * step).clamp(1.0, size as f32 - 2.0);
                let ny = (p[0].1 + t0.1 * step).clamp(1.0, size as f32 - 2.0);
                if sample_ink(nx, ny) >= thresh * 0.85 {
                    let nr = (r0 * (1.0 - 0.35 * (step / max_ext))).max(1.0);
                    ext_start.push((nx, ny, nr));
                    step += 0.8;
                } else {
                    break;
                }
            }
            if !ext_start.is_empty() {
                ext_start.reverse();
                ext_start.extend(p.iter().copied());
                *p = ext_start;
            }
            // 终点正向延伸
            let t1 = end_tangent(p, true);
            let last = *p.last().unwrap();
            let r1 = last.2;
            let max_ext1 = (r1 * 0.90).clamp(1.0, 7.0);
            let mut step1 = 0.8f32;
            while step1 <= max_ext1 {
                let nx = (last.0 + t1.0 * step1).clamp(1.0, size as f32 - 2.0);
                let ny = (last.1 + t1.1 * step1).clamp(1.0, size as f32 - 2.0);
                if sample_ink(nx, ny) >= thresh * 0.85 {
                    let nr = (r1 * (1.0 - 0.35 * (step1 / max_ext1))).max(1.0);
                    p.push((nx, ny, nr));
                    step1 += 0.8;
                } else {
                    break;
                }
            }
        }
    }

    #[allow(clippy::type_complexity)]
    let mut scored: Vec<(f32, Vec<(f32, f32, f32)>)> = raw_paths
        .into_iter()
        .map(|p| (p.iter().map(|q| q.2).sum::<f32>(), p))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.truncate(max_strokes);
    let row_band = (size as f32 * 0.125).max(8.0);
    let mut raw_paths: Vec<Vec<(f32, f32, f32)>> = scored.into_iter().map(|(_, p)| p).collect();
    raw_paths.sort_by(|a, b| {
        let ay = a[0].1;
        let by = b[0].1;
        ((ay / row_band).floor() as i32, a[0].0 as i32)
            .cmp(&((by / row_band).floor() as i32, b[0].0 as i32))
    });

    let mut strokes = Vec::with_capacity(raw_paths.len());
    let mut time_ms = 0.0f32;
    for (si, raw) in raw_paths.iter().enumerate() {
        // 无收缩 Taubin 平滑（lambda=+0.45 去像素台阶，mu=-0.46 反收缩补偿，防止草书大弧线切弦内缩）
        let mut sm = raw.clone();
        if sm.len() >= 3 {
            let prev = sm.clone();
            for i in 1..prev.len() - 1 {
                let lx = 0.5 * (prev[i - 1].0 + prev[i + 1].0) - prev[i].0;
                let ly = 0.5 * (prev[i - 1].1 + prev[i + 1].1) - prev[i].1;
                sm[i].0 = prev[i].0 + 0.45 * lx;
                sm[i].1 = prev[i].1 + 0.45 * ly;
                sm[i].2 = 0.25 * prev[i - 1].2 + 0.5 * prev[i].2 + 0.25 * prev[i + 1].2;
            }
            let mid = sm.clone();
            for i in 1..mid.len() - 1 {
                let lx = 0.5 * (mid[i - 1].0 + mid[i + 1].0) - mid[i].0;
                let ly = 0.5 * (mid[i - 1].1 + mid[i + 1].1) - mid[i].1;
                sm[i].0 = (mid[i].0 - 0.46 * lx).clamp(1.0, size as f32 - 2.0);
                sm[i].1 = (mid[i].1 - 0.46 * ly).clamp(1.0, size as f32 - 2.0);
            }
        }
        let target_pts = if sm.len() <= 4 {
            4
        } else {
            (sm.len() / 3).clamp(7, 24)
        };
        let mut widths: Vec<f32> = sm.iter().map(|p| p.2 * 1.92).collect();
        widths.sort_by(|a, b| a.total_cmp(b));
        let base_brush = widths[((widths.len() * 75) / 100).min(widths.len() - 1)].clamp(2.8, 19.0);

        let mut pts = Vec::with_capacity(target_pts);
        let start_t = time_ms;
        for k in 0..target_pts {
            let u = k as f32 / (target_pts - 1).max(1) as f32;
            let fidx = u * (sm.len() - 1) as f32;
            let i0 = (fidx.floor() as usize).min(sm.len() - 1);
            let i1 = (i0 + 1).min(sm.len() - 1);
            let frac = fidx - i0 as f32;
            let x = sm[i0].0 * (1.0 - frac) + sm[i1].0 * frac;
            let y = sm[i0].1 * (1.0 - frac) + sm[i1].1 * frac;
            let r = sm[i0].2 * (1.0 - frac) + sm[i1].2 * frac;
            let local_w = (r * 1.92).clamp(1.5, 32.0);
            let pressure = (local_w / base_brush).clamp(0.20, 1.0);
            let speed = (165.0 * (1.10 - pressure * 0.45)).clamp(65.0, 220.0);
            let dwell = if k == 0 || k + 1 == target_pts {
                32.0 * pressure
            } else {
                8.0 * pressure
            };
            if k > 0 {
                let prev: &PlannedStrokePoint = &pts[k - 1];
                let seg = ((x - prev.x).powi(2) + (y - prev.y).powi(2)).sqrt();
                time_ms += (seg / speed) * 1000.0 + dwell;
            }
            let roll = if k > 0 {
                let prev: &PlannedStrokePoint = &pts[k - 1];
                ((y - prev.y).atan2(x - prev.x).to_degrees() * 0.25).clamp(-45.0, 45.0)
            } else {
                0.0
            };
            pts.push(PlannedStrokePoint {
                x,
                y,
                z: (1.0 - pressure).clamp(0.05, 0.85),
                pressure,
                tilt_x: 0.0,
                tilt_y: 0.0,
                roll_deg: roll,
                speed_px_s: speed,
                dwell_ms: dwell,
                time_ms,
                width_scale: Some((local_w / base_brush).clamp(0.28, 1.55)),
                width_left: None,
                width_right: None,
                nib_angle_deg: None,
                nib_ar: None,
                tilt_angle_deg: None,
            });
        }
        let dur = (time_ms - start_t).max(20.0);
        time_ms += 22.0;
        strokes.push(PlannedStroke {
            stroke_index: si,
            kind: StrokeKind::Heng,
            is_primary: si == 0,
            component_slot: 255,
            entry_style: "lufeng".into(),
            exit_style: "chufeng".into(),
            edge_mode: "mixed".into(),
            corner_style: "round".into(),
            brush_size_px: base_brush,
            qiansi_from_prev: si > 0,
            duration_ms: dur,
            recommended_pressure_curve: "medial_axis_edt".into(),
            recommended_speed_curve: "fluid_cursive".into(),
            points: pts,
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Flowing,
            key_actions: Vec::new(),
        });
    }
    purify_extracted_strokes(&mut strokes, target_ink, size);
    // 中轴回退此前把所有笔画硬编码为 Heng，未收录字/行草回退会产出“全 heng + slot255”的退化 IR，
    // 进而污染 L1/L2 笔画统计，并让 style-fit 把所有竖/撇/捺都按横画的几何令牌旋转。
    // 净化完成后中心线已去噪、方向已规范化，按真实几何重新分类笔画语义。
    let inv_size = 1.0 / (size.max(2) as f32);
    for st in &mut strokes {
        st.kind = classify_centerline_kind(&st.points, inv_size);
    }
    strokes
}

/// 基于净化后中心线几何的确定性笔画类型分类（与内置骨架的 `classify_stroke` 共用规则）。
fn classify_centerline_kind(points: &[PlannedStrokePoint], inv_size: f32) -> StrokeKind {
    if points.len() < 2 {
        return StrokeKind::Dian;
    }
    let norm: Vec<[f32; 2]> = points
        .iter()
        .map(|p| [p.x * inv_size, p.y * inv_size])
        .collect();
    crate::hanzi_skeleton::classify_stroke(&norm)
}

/// CaliSkel v6.6–v9.0 骨架净化管线：
/// 1) 裁除起收笔 135°+ 骨架尾刺倒刺（micro_hooks）；
/// 2) 交叉口切向连续断笔缝合（split_gap / y_junction_chains）；
/// 3) 清除 ≥82% 落入更长主笔画丝带内的冗余子笔画（contained_dup）；
/// 4) 锁角 Taubin 中轴去锯齿（保持转角 >42° 锐度）；
/// 5) 自然运笔方向约束（横左→右、竖上→下、撇捺下行，翻转时同步对调左右半宽与时间戳）。
pub(super) fn purify_extracted_strokes(
    strokes: &mut Vec<PlannedStroke>,
    target_ink: &[f32],
    ws: usize,
) {
    if strokes.is_empty() {
        return;
    }

    // 1) 起收笔 135°+ 尾刺倒刺裁除
    for st in strokes.iter_mut() {
        let mut trimmed = true;
        while trimmed && st.points.len() >= 4 {
            trimmed = false;
            // 首端尾刺检测
            let p0 = &st.points[0];
            let p1 = &st.points[1];
            let p2 = &st.points[2];
            let d01x = p1.x - p0.x;
            let d01y = p1.y - p0.y;
            let l01 = d01x.hypot(d01y);
            let d12x = p2.x - p1.x;
            let d12y = p2.y - p1.y;
            let l12 = d12x.hypot(d12y);
            if l01 < 7.5 && l01 > 1e-3 && l12 > 1e-3 {
                let cos_a = (d01x * d12x + d01y * d12y) / (l01 * l12);
                if cos_a < -0.707 {
                    st.points.remove(0);
                    trimmed = true;
                    continue;
                }
            }
            // 尾端尾刺检测
            let n = st.points.len();
            let q0 = &st.points[n - 3];
            let q1 = &st.points[n - 2];
            let q2 = &st.points[n - 1];
            let e01x = q1.x - q0.x;
            let e01y = q1.y - q0.y;
            let le01 = e01x.hypot(e01y);
            let e12x = q2.x - q1.x;
            let e12y = q2.y - q1.y;
            let le12 = e12x.hypot(e12y);
            if le12 < 7.5 && le01 > 1e-3 && le12 > 1e-3 {
                let cos_b = (e01x * e12x + e01y * e12y) / (le01 * le12);
                if cos_b < -0.707 {
                    st.points.pop();
                    trimmed = true;
                }
            }
        }
    }

    // 2) 交叉口切向连续断笔缝合（仅当两段端点距离 ≤ 6.5px、切向夹角 cos > 0.68 且中点有墨）
    let mut merged = true;
    while merged && strokes.len() >= 2 {
        merged = false;
        'outer: for i in 0..strokes.len() {
            if strokes[i].points.len() < 2 {
                continue;
            }
            let ni = strokes[i].points.len();
            let a_end = &strokes[i].points[ni - 1];
            let a_prev = &strokes[i].points[ni - 2];
            let tax = a_end.x - a_prev.x;
            let tay = a_end.y - a_prev.y;
            let la = tax.hypot(tay);
            if la < 1e-3 {
                continue;
            }
            let (ux, uy) = (tax / la, tay / la);
            for j in 0..strokes.len() {
                if i == j || strokes[j].points.len() < 2 {
                    continue;
                }
                let nj = strokes[j].points.len();
                // 尝试 j 正向（首接尾）或反向（尾接尾）
                for rev_j in [false, true] {
                    let (b_start, b_next) = if !rev_j {
                        (&strokes[j].points[0], &strokes[j].points[1])
                    } else {
                        (&strokes[j].points[nj - 1], &strokes[j].points[nj - 2])
                    };
                    let gap = (b_start.x - a_end.x).hypot(b_start.y - a_end.y);
                    if gap > 6.5 {
                        continue;
                    }
                    let tbx = b_next.x - b_start.x;
                    let tby = b_next.y - b_start.y;
                    let lb = tbx.hypot(tby);
                    if lb < 1e-3 {
                        continue;
                    }
                    let cos_t = ux * (tbx / lb) + uy * (tby / lb);
                    if cos_t < 0.68 {
                        continue;
                    }
                    let mx = ((a_end.x + b_start.x) * 0.5)
                        .round()
                        .clamp(0.0, (ws - 1) as f32) as usize;
                    let my = ((a_end.y + b_start.y) * 0.5)
                        .round()
                        .clamp(0.0, (ws - 1) as f32) as usize;
                    if target_ink.get(my * ws + mx).copied().unwrap_or(0.0) < 0.18 {
                        continue;
                    }
                    let mut st_j = strokes.remove(j);
                    let dst_idx = if j < i { i - 1 } else { i };
                    if rev_j {
                        st_j.points.reverse();
                        for pt in &mut st_j.points {
                            std::mem::swap(&mut pt.width_left, &mut pt.width_right);
                        }
                    }
                    // 若端点几乎重合则去重一个点
                    if gap < 1.2 && st_j.points.len() > 1 {
                        strokes[dst_idx]
                            .points
                            .extend(st_j.points.into_iter().skip(1));
                    } else {
                        strokes[dst_idx].points.extend(st_j.points);
                    }
                    merged = true;
                    break 'outer;
                }
            }
        }
    }

    // 3) 清除被更长主笔画丝带完全包裹（≥82% 点落入主笔内部）的冗余子笔画
    let arc_lens: Vec<f32> = strokes
        .iter()
        .map(|st| {
            st.points
                .windows(2)
                .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
                .sum()
        })
        .collect();
    let mut keep = vec![true; strokes.len()];
    for i in 0..strokes.len() {
        if strokes[i].points.len() < 2 {
            keep[i] = false;
            continue;
        }
        let mut inside_other = false;
        for j in 0..strokes.len() {
            if i == j || !keep[j] || arc_lens[j] < arc_lens[i] * 1.18 {
                continue;
            }
            let r_j = (strokes[j].brush_size_px * 0.58).max(2.2);
            let r_j2 = r_j * r_j;
            let mut covered = 0usize;
            for pt in &strokes[i].points {
                if strokes[j].points.iter().any(|q| {
                    let dx = pt.x - q.x;
                    let dy = pt.y - q.y;
                    dx * dx + dy * dy <= r_j2
                }) {
                    covered += 1;
                }
            }
            if covered as f32 / strokes[i].points.len() as f32 >= 0.82 {
                inside_other = true;
                break;
            }
        }
        if inside_other {
            keep[i] = false;
        }
    }
    let mut idx_k = 0usize;
    strokes.retain(|_| {
        let k = keep[idx_k];
        idx_k += 1;
        k
    });

    // 4) 锁角 Taubin 中轴去锯齿（保持 >42° 锐利转折不圆钝）
    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n < 4 {
            continue;
        }
        let mut locked = vec![false; n];
        locked[0] = true;
        locked[n - 1] = true;
        for i in 1..(n - 1) {
            let v1x = st.points[i].x - st.points[i - 1].x;
            let v1y = st.points[i].y - st.points[i - 1].y;
            let v2x = st.points[i + 1].x - st.points[i].x;
            let v2y = st.points[i + 1].y - st.points[i].y;
            let l1 = v1x.hypot(v1y);
            let l2 = v2x.hypot(v2y);
            if l1 > 1e-3 && l2 > 1e-3 {
                let cos_a = (v1x * v2x + v1y * v2y) / (l1 * l2);
                if cos_a < 0.743 {
                    // > 42° 折角锁死
                    locked[i] = true;
                }
            }
        }
        let max_c = (ws as f32 - 2.0).max(2.0);
        for _ in 0..2 {
            for &factor in &[0.42f32, -0.44f32] {
                let snap: Vec<(f32, f32)> = st.points.iter().map(|p| (p.x, p.y)).collect();
                for i in 1..(n - 1) {
                    if locked[i] {
                        continue;
                    }
                    let mx = 0.5 * (snap[i - 1].0 + snap[i + 1].0);
                    let my = 0.5 * (snap[i - 1].1 + snap[i + 1].1);
                    st.points[i].x = (snap[i].0 + factor * (mx - snap[i].0)).clamp(1.0, max_c);
                    st.points[i].y = (snap[i].1 + factor * (my - snap[i].1)).clamp(1.0, max_c);
                }
            }
        }
    }

    // 5) 自然书写运笔方向约束（横左→右、竖上→下、撇捺下行）
    let mut cur_t = 0.0f32;
    for (si, st) in strokes.iter_mut().enumerate() {
        st.stroke_index = si;
        if st.points.len() >= 2 {
            let p0 = &st.points[0];
            let p1 = st.points.last().unwrap();
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let reverse = if dx.abs() > dy.abs() * 1.4 {
                dx < -1.5
            } else if dy.abs() > dx.abs() * 1.4 {
                dy < -1.5
            } else {
                // 斜笔（撇/捺）优先自上而下，保留明显左下→右上的提笔（dx > 0 && dy < 0 && |dx| > |dy|）
                dy < -2.0 && dx <= 0.0
            };
            if reverse {
                st.points.reverse();
                for pt in &mut st.points {
                    std::mem::swap(&mut pt.width_left, &mut pt.width_right);
                }
            }
            // 重算单调递增时间戳
            let start_t = cur_t;
            for k in 0..st.points.len() {
                if k > 0 {
                    let prev = &st.points[k - 1];
                    let seg = (st.points[k].x - prev.x).hypot(st.points[k].y - prev.y);
                    let spd = st.points[k].speed_px_s.max(80.0);
                    cur_t += (seg / spd) * 1000.0 + st.points[k].dwell_ms;
                }
                st.points[k].time_ms = cur_t;
            }
            st.duration_ms = (cur_t - start_t).max(20.0);
            cur_t += 20.0;
        }
    }
}

/// H1 / H2 / H3 多假设拓扑择优结果（候选总数严格 ≤ 12）。
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct TopologySelectionResult {
    pub strokes: Vec<PlannedStroke>,
    /// 向后兼容的拓扑来源标签：`"skeleton_prior"` / `"ink_medial_axis"` / `"hybrid_prior_medial"`
    pub topology_source: String,
    /// 胜出假设名称（例如 `"H1_nonrigid_prior"`, `"H2_medial_bridged"`, `"H3_hybrid_residual"`）
    pub winning_hypothesis: String,
    pub candidate_count: usize,
    pub winning_score: f32,
}

#[inline]
fn sample_ink_bilinear(ink: &[f32], ws: usize, x: f32, y: f32) -> f32 {
    if ws == 0 || ink.len() < ws * ws {
        return 0.0;
    }
    let fx = x.clamp(0.0, (ws - 1) as f32);
    let fy = y.clamp(0.0, (ws - 1) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(ws - 1);
    let y1 = (y0 + 1).min(ws - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let v00 = ink[y0 * ws + x0];
    let v10 = ink[y0 * ws + x1];
    let v01 = ink[y1 * ws + x0];
    let v11 = ink[y1 * ws + x1];
    (v00 * (1.0 - tx) + v10 * tx) * (1.0 - ty) + (v01 * (1.0 - tx) + v11 * tx) * ty
}

fn mean_stroke_ink_support(st: &PlannedStroke, ink: &[f32], ws: usize) -> f32 {
    if st.points.is_empty() {
        return 0.0;
    }
    let sum: f32 = st
        .points
        .iter()
        .map(|p| sample_ink_bilinear(ink, ws, p.x, p.y))
        .sum();
    sum / st.points.len() as f32
}

fn stroke_arc_length(st: &PlannedStroke) -> f32 {
    let mut len = 0.0f32;
    for w in st.points.windows(2) {
        len += (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
    }
    len
}

fn reindex_strokes(strokes: &mut [PlannedStroke]) {
    for (i, s) in strokes.iter_mut().enumerate() {
        s.stroke_index = i;
        s.is_primary = i == 0;
    }
}

/// 剪除无墨支撑的幻影先验笔画（保留至少 1 笔）。
fn prune_phantom_strokes(
    strokes: &[PlannedStroke],
    target_ink: &[f32],
    ws: usize,
    min_support: f32,
) -> Vec<PlannedStroke> {
    if strokes.len() <= 1 {
        return strokes.to_vec();
    }
    let mut kept: Vec<PlannedStroke> = strokes
        .iter()
        .filter(|s| mean_stroke_ink_support(s, target_ink, ws) >= min_support)
        .cloned()
        .collect();
    if kept.is_empty() {
        if let Some(best) = strokes.iter().max_by(|a, b| {
            mean_stroke_ink_support(a, target_ink, ws)
                .total_cmp(&mean_stroke_ink_support(b, target_ink, ws))
        }) {
            kept.push(best.clone());
        }
    }
    reindex_strokes(&mut kept);
    kept
}

/// 行草牵丝连笔假设：若相邻两笔首尾距离近且连线中点落在墨迹上，合并为单笔连写轨迹。
fn build_ligature_merged_variant(
    strokes: &[PlannedStroke],
    target_ink: &[f32],
    ws: usize,
) -> Vec<PlannedStroke> {
    if strokes.len() < 2 {
        return strokes.to_vec();
    }
    let max_gap = (ws as f32 * 0.095).max(6.0);
    let mut out: Vec<PlannedStroke> = Vec::with_capacity(strokes.len());
    let mut cur = strokes[0].clone();
    for nxt in &strokes[1..] {
        let can_merge = if let (Some(a), Some(b)) = (cur.points.last(), nxt.points.first()) {
            let d = (b.x - a.x).hypot(b.y - a.y);
            let mx = 0.5 * (a.x + b.x);
            let my = 0.5 * (a.y + b.y);
            d <= max_gap && sample_ink_bilinear(target_ink, ws, mx, my) >= 0.20
        } else {
            false
        };
        if can_merge {
            if let (Some(a), Some(b)) = (cur.points.last().cloned(), nxt.points.first().cloned()) {
                let mut mid = a.clone();
                mid.x = 0.5 * (a.x + b.x);
                mid.y = 0.5 * (a.y + b.y);
                mid.pressure = (0.35 * (a.pressure + b.pressure)).clamp(0.14, 0.55);
                mid.z = (1.0 - mid.pressure).clamp(0.15, 0.85);
                cur.points.push(mid);
            }
            cur.points.extend(nxt.points.iter().cloned());
            cur.duration_ms += nxt.duration_ms;
        } else {
            out.push(cur);
            cur = nxt.clone();
        }
    }
    out.push(cur);
    reindex_strokes(&mut out);
    out
}

/// 混合残差补全假设（H3）：计算基准笔画未覆盖的残差墨迹，用中轴细化补充最多 2 条显著残差笔。
fn build_hybrid_residual_variant(
    base_strokes: &[PlannedStroke],
    base_pred_ink: &[f32],
    target_ink: &[f32],
    ws: usize,
    max_total_strokes: usize,
    suppress_parallel_overlap: bool,
) -> Option<Vec<PlannedStroke>> {
    let n = ws * ws;
    if base_strokes.is_empty()
        || base_pred_ink.len() < n
        || target_ink.len() < n
        || base_strokes.len() >= max_total_strokes
    {
        return None;
    }
    let mut residual = vec![0.0f32; n];
    let mut res_mass = 0.0f32;
    for i in 0..n {
        let r = (target_ink[i] - base_pred_ink[i] * 0.90).max(0.0);
        if r > 0.16 {
            residual[i] = r;
            res_mass += r;
        }
    }
    if res_mass < (n as f32 * 0.008).max(8.0) {
        return None;
    }
    let add_budget = (max_total_strokes - base_strokes.len()).min(2);
    let extracted = extract_strokes_from_ink_skeleton(&residual, ws, add_budget + 2, false);
    if extracted.is_empty() {
        return None;
    }
    let min_len = (ws as f32 * 0.07).max(5.0);
    let mut out = base_strokes.to_vec();
    let mut added = 0usize;
    for st in extracted {
        if added >= add_budget {
            break;
        }
        if stroke_arc_length(&st) < min_len {
            continue;
        }
        if suppress_parallel_overlap && !st.points.is_empty() {
            let min_band = (ws as f32 * 0.06).max(6.0);
            let max_band = (ws as f32 * 0.14).max(16.0);
            let mut near_cnt = 0usize;
            for pt in &st.points {
                let near_base = base_strokes.iter().any(|other| {
                    if other.points.is_empty() {
                        return false;
                    }
                    let (d, _) =
                        super::optimizer::project_point_to_polyline(pt.x, pt.y, &other.points);
                    let band = (other.brush_size_px * 1.15).clamp(min_band, max_band);
                    d <= band
                });
                if near_base {
                    near_cnt += 1;
                }
            }
            if near_cnt * 100 >= st.points.len() * 60 {
                continue;
            }
        }
        if mean_stroke_ink_support(&st, &residual, ws) >= 0.22 {
            let mut st_typed = st;
            st_typed.kind = classify_centerline_kind(&st_typed.points, 1.0 / ws.max(2) as f32);
            out.push(st_typed);
            added += 1;
        }
    }
    if added == 0 {
        return None;
    }
    reindex_strokes(&mut out);
    Some(out)
}

/// 统计目标墨迹中的有效 8-连通块数量（用于检测行草高度省笔/绞转墨团）。
fn count_significant_ink_components(ink: &[f32], ws: usize, thresh: f32) -> usize {
    let n = ws * ws;
    if ws < 8 || ink.len() < n {
        return 0;
    }
    let min_area = (n / 400).max(8);
    let mut visited = vec![false; n];
    let mut queue = Vec::with_capacity(256);
    let mut count = 0usize;
    for sy in 0..ws {
        for sx in 0..ws {
            let sidx = sy * ws + sx;
            if visited[sidx] || ink[sidx] < thresh {
                continue;
            }
            visited[sidx] = true;
            queue.clear();
            queue.push((sx, sy));
            let mut head = 0usize;
            while head < queue.len() {
                let (cx, cy) = queue[head];
                head += 1;
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < ws && (ny as usize) < ws {
                            let ux = nx as usize;
                            let uy = ny as usize;
                            let nidx = uy * ws + ux;
                            if !visited[nidx] && ink[nidx] >= thresh {
                                visited[nidx] = true;
                                queue.push((ux, uy));
                            }
                        }
                    }
                }
            }
            if queue.len() >= min_area {
                count += 1;
            }
        }
    }
    count
}

/// H1 / H2 / H3 多假设拓扑选择器（候选数严格 ≤ 12）：
/// - H1：标准先验（原始对齐、非刚性对齐、幻影剪枝、行草牵丝合并）
/// - H2：纯中轴细化（原始、先验桥接、短毛刺精剪、高上限补全）
/// - H3：混合先验 + 残差墨迹中轴补笔（基准残差补全、剪枝后残差补全、桥接混合）
pub(crate) fn select_best_topology_hypothesis(
    prior_raw: &[PlannedStroke],
    prior_nonrigid: &[PlannedStroke],
    target_ink: &[f32],
    field: &TargetField,
    stats: InkImageStats,
    ws: usize,
    script: &str,
) -> TopologySelectionResult {
    const MAX_CANDIDATES: usize = 12;
    let is_cursive = script == "caoshu";
    let is_running = script == "xingshu";
    let is_formal = !is_cursive && !is_running;
    let prior_ref_len = prior_nonrigid.len().max(prior_raw.len());
    let medial_cap = max_strokes_for_script(script, prior_ref_len);
    // 检测目标字内部封闭留白孔隙（如「畫」「幅」「翁」「富」「百」「白」的字肚白格），
    // 防止多格密字因笔画相连（ink_cc_count <= 2）被误判为高度省笔草书墨团而把笔数砍半、糊死留白。
    let (counter_mask, internal_holes) = compute_internal_white_counter_mask(target_ink, ws);
    let ink_cc_count = if is_running || is_cursive {
        count_significant_ink_components(target_ink, ws, 0.16)
    } else {
        0
    };
    let weak_prior_ratio = if !prior_nonrigid.is_empty() {
        let weak = prior_nonrigid
            .iter()
            .filter(|s| mean_stroke_ink_support(s, target_ink, ws) < 0.16)
            .count();
        weak as f32 / prior_nonrigid.len() as f32
    } else {
        1.0
    };
    let is_abbreviated_cursive = (is_running || is_cursive)
        && internal_holes <= 1
        && ((prior_ref_len >= 5 && ink_cc_count <= 2 && weak_prior_ratio >= 0.25)
            || (prior_ref_len >= 8 && ink_cc_count <= 2 && weak_prior_ratio >= 0.20)
            || weak_prior_ratio >= 0.42);

    struct Candidate {
        family: &'static str, // "H1" | "H2" | "H3"
        name: &'static str,
        topology_source: &'static str,
        strokes: Vec<PlannedStroke>,
    }

    let score_candidate =
        |family: &str, strokes: &[PlannedStroke]| -> (f32, FitLossMetrics, Vec<f32>) {
            if strokes.is_empty() {
                return (f32::NEG_INFINITY, FitLossMetrics::default(), Vec::new());
            }
            let surr = IncrementalSurrogate::new(field, strokes, 1.0, 0.88);
            let ink = surr.compose_all();
            let m = evaluate_fit_loss(&ink, target_ink, stats, ws, 0.0);
            let family_bonus = match (family, is_formal, is_running, is_cursive) {
                ("H1", true, _, _) => 0.20,
                ("H3", true, _, _) => 0.08,
                ("H1", _, true, _) if is_abbreviated_cursive => 0.0,
                ("H2", _, true, _) if is_abbreviated_cursive => 0.025,
                ("H1", _, true, _) => 0.025,
                ("H3", _, true, _) => 0.03,
                ("H2", _, _, true) => 0.035,
                ("H3", _, _, true) => 0.02,
                _ => 0.0,
            };
            let excess_strokes = strokes.len().saturating_sub(prior_ref_len.max(4) + 2) as f32;
            let phantom_cnt = strokes
                .iter()
                .filter(|s| mean_stroke_ink_support(s, target_ink, ws) < 0.07)
                .count() as f32;
            // 内部留白孔隙糊死惩罚 + 多孔密字笔数腰斩惩罚
            let counter_clog = if internal_holes > 0 {
                compute_counter_clog_ratio(&ink, &counter_mask)
            } else {
                0.0
            };
            let collapse_pen =
                if internal_holes >= 2 && prior_ref_len >= 5 && strokes.len() * 2 < prior_ref_len {
                    0.075
                } else {
                    0.0
                };
            let score = m.soft_iou - 0.50 * m.l1_fine - 0.22 * m.l1_coarse + family_bonus
                - 0.008 * excess_strokes
                - 0.015 * phantom_cnt
                - 0.24 * counter_clog
                - collapse_pen;
            (score, m, ink)
        };

    let mut candidates: Vec<Candidate> = Vec::with_capacity(MAX_CANDIDATES);

    // --- H1 族：标准先验及其变体 ---
    if !prior_raw.is_empty() {
        candidates.push(Candidate {
            family: "H1",
            name: "H1_canonical_prior",
            topology_source: "skeleton_prior",
            strokes: prior_raw.to_vec(),
        });
    }
    if !prior_nonrigid.is_empty() {
        candidates.push(Candidate {
            family: "H1",
            name: "H1_nonrigid_prior",
            topology_source: "skeleton_prior",
            strokes: prior_nonrigid.to_vec(),
        });
        // 正书（楷/隶/篆/魏碑）严格保护标准笔数 expected_strokes，避免误删有效笔画导致缺笔；仅行草允许删减省笔
        if is_running || is_cursive {
            let pruned = prune_phantom_strokes(prior_nonrigid, target_ink, ws, 0.08);
            if pruned.len() < prior_nonrigid.len() {
                candidates.push(Candidate {
                    family: "H1",
                    name: "H1_pruned_prior",
                    topology_source: "skeleton_prior",
                    strokes: pruned,
                });
            }
        }
        if is_running || is_cursive {
            let lig = build_ligature_merged_variant(prior_nonrigid, target_ink, ws);
            if lig.len() < prior_nonrigid.len() {
                candidates.push(Candidate {
                    family: "H1",
                    name: "H1_ligature_prior",
                    topology_source: "skeleton_prior",
                    strokes: lig,
                });
            }
        }
    }

    // 先评估 H1 族，决定是否需要展开 H2（高置信正书快捷跳过冗余中轴追踪，同时仍保留 H3 残差检验）
    let mut best_score = f32::NEG_INFINITY;
    let mut best_strokes = prior_nonrigid.to_vec();
    let mut best_source = "skeleton_prior".to_string();
    let mut best_hyp = "H1_nonrigid_prior".to_string();
    let mut best_h1_iou = 0.0f32;
    let mut best_h1_ink: Vec<f32> = Vec::new();
    let mut best_h1_strokes: Vec<PlannedStroke> = Vec::new();
    let mut evaluated = 0usize;

    for cand in candidates.drain(..) {
        if evaluated >= MAX_CANDIDATES {
            break;
        }
        let (sc, m, ink) = score_candidate(cand.family, &cand.strokes);
        evaluated += 1;
        if m.soft_iou > best_h1_iou {
            best_h1_iou = m.soft_iou;
            best_h1_ink = ink;
            best_h1_strokes = cand.strokes.clone();
        }
        if sc > best_score {
            best_score = sc;
            best_strokes = cand.strokes;
            best_source = cand.topology_source.to_string();
            best_hyp = cand.name.to_string();
        }
    }

    // --- H2 族：中轴细化骨架及其桥接/剪枝变体 ---
    let need_h2 = is_cursive || is_running || best_h1_iou < 0.24 || prior_nonrigid.is_empty();
    if need_h2 && evaluated < MAX_CANDIDATES {
        let trace_cap = (medial_cap + 8).min(24);
        let medial_raw_full = extract_strokes_from_ink_skeleton(
            target_ink,
            ws,
            trace_cap,
            is_cursive || is_abbreviated_cursive,
        );
        if !medial_raw_full.is_empty() {
            // H2a: 原始中轴截断
            let mut m_raw = medial_raw_full.clone();
            if m_raw.len() > medial_cap {
                m_raw.truncate(medial_cap);
            }
            candidates.push(Candidate {
                family: "H2",
                name: "H2_medial_raw",
                topology_source: "ink_medial_axis",
                strokes: m_raw,
            });

            // H2b: 先验引导断笔桥接中轴
            let mut m_bridged = medial_raw_full.clone();
            let bridged_cnt =
                bridge_broken_strokes_by_prior(&mut m_bridged, prior_nonrigid, script, ws as f32);
            if m_bridged.len() > medial_cap {
                m_bridged.truncate(medial_cap);
            }
            if bridged_cnt > 0 || m_bridged.len() != medial_raw_full.len().min(medial_cap) {
                candidates.push(Candidate {
                    family: "H2",
                    name: "H2_medial_bridged",
                    topology_source: "ink_medial_axis",
                    strokes: m_bridged.clone(),
                });
            }

            // H2c: 严苛毛刺剪枝中轴
            let min_spur_len = (ws as f32 * 0.06).max(4.5);
            let mut m_pruned: Vec<PlannedStroke> = m_bridged
                .iter()
                .filter(|s| {
                    stroke_arc_length(s) >= min_spur_len
                        && mean_stroke_ink_support(s, target_ink, ws) >= 0.14
                })
                .cloned()
                .collect();
            if !m_pruned.is_empty() && m_pruned.len() < m_bridged.len() {
                reindex_strokes(&mut m_pruned);
                candidates.push(Candidate {
                    family: "H2",
                    name: "H2_medial_pruned",
                    topology_source: "ink_medial_axis",
                    strokes: m_pruned,
                });
            }

            // H2d: 高上限保留（复杂繁字防漏笔）
            let hi_cap = (medial_cap + 3).min(24);
            if medial_raw_full.len() > medial_cap && hi_cap > medial_cap {
                let mut m_hi = medial_raw_full;
                m_hi.truncate(hi_cap);
                candidates.push(Candidate {
                    family: "H2",
                    name: "H2_medial_high_cap",
                    topology_source: "ink_medial_axis",
                    strokes: m_hi,
                });
            }
        }
    }

    // --- H3 族：混合先验 + 残差墨迹中轴补笔 ---
    // 正书单笔字（如「一」「乙」）不存在缺笔，跳过 H3 避免在单笔边缘并排叠出双轨重笔。
    let skip_h3_single_formal = is_formal && prior_ref_len <= 1 && best_h1_iou >= 0.20;
    if !skip_h3_single_formal
        && !best_h1_strokes.is_empty()
        && !best_h1_ink.is_empty()
        && evaluated < MAX_CANDIDATES
    {
        let hybrid_cap = medial_cap.min(24);
        let suppress_h3_parallel =
            is_formal && prior_ref_len > 0 && best_h1_strokes.len() >= prior_ref_len;
        if let Some(h3_res) = build_hybrid_residual_variant(
            &best_h1_strokes,
            &best_h1_ink,
            target_ink,
            ws,
            hybrid_cap,
            suppress_h3_parallel,
        ) {
            candidates.push(Candidate {
                family: "H3",
                name: "H3_hybrid_residual",
                topology_source: "hybrid_prior_medial",
                strokes: h3_res.clone(),
            });

            let mut h3_bridged = h3_res;
            if bridge_broken_strokes_by_prior(&mut h3_bridged, prior_nonrigid, script, ws as f32)
                > 0
            {
                candidates.push(Candidate {
                    family: "H3",
                    name: "H3_hybrid_bridged",
                    topology_source: "hybrid_prior_medial",
                    strokes: h3_bridged,
                });
            }
        }

        let allow_formal_prune = is_running || is_cursive || best_h1_iou < 0.18;
        let pruned_base = if allow_formal_prune {
            prune_phantom_strokes(&best_h1_strokes, target_ink, ws, 0.09)
        } else {
            best_h1_strokes.clone()
        };
        if pruned_base.len() < best_h1_strokes.len() {
            let p_surr = IncrementalSurrogate::new(field, &pruned_base, 1.0, 0.88);
            let p_ink = p_surr.compose_all();
            if let Some(h3_pruned) = build_hybrid_residual_variant(
                &pruned_base,
                &p_ink,
                target_ink,
                ws,
                hybrid_cap,
                false,
            ) {
                candidates.push(Candidate {
                    family: "H3",
                    name: "H3_hybrid_pruned_residual",
                    topology_source: "hybrid_prior_medial",
                    strokes: h3_pruned,
                });
            }
        }
    }

    for cand in candidates {
        if evaluated >= MAX_CANDIDATES {
            break;
        }
        let (sc, _m, _ink) = score_candidate(cand.family, &cand.strokes);
        evaluated += 1;
        if sc > best_score {
            best_score = sc;
            best_strokes = cand.strokes;
            best_source = cand.topology_source.to_string();
            best_hyp = cand.name.to_string();
        }
    }

    TopologySelectionResult {
        strokes: best_strokes,
        topology_source: best_source,
        winning_hypothesis: best_hyp,
        candidate_count: evaluated,
        winning_score: best_score,
    }
}

/// MDL 门控闭环拓扑纠偏统计报告。
#[derive(Clone, Copy, Debug, Default)]
pub struct TopologyRectifyStats {
    pub xjunctions_rewired: usize,
    pub bridges_split: usize,
    pub collinear_merged: usize,
    pub missing_spawned: usize,
}

/// 辅助：在给定坐标处安全采样墨度。
#[inline]
fn topo_sample_ink(buf: &[f32], ws: usize, x: f32, y: f32) -> f32 {
    if ws == 0 || buf.len() < ws * ws {
        return 0.0;
    }
    let ix = (x.round() as isize).clamp(0, ws as isize - 1) as usize;
    let iy = (y.round() as isize).clamp(0, ws as isize - 1) as usize;
    buf[iy * ws + ix]
}

/// 辅助：计算笔画平均半宽。
fn topo_mean_width(st: &PlannedStroke) -> f32 {
    let mut sum = 0.0_f32;
    let mut cnt = 0usize;
    for p in &st.points {
        if let (Some(wl), Some(wr)) = (p.width_left, p.width_right) {
            sum += wl + wr;
            cnt += 1;
        }
    }
    if cnt > 0 {
        (sum / cnt as f32).max(2.0)
    } else {
        st.brush_size_px.max(2.0)
    }
}

/// 辅助：快速评估一组笔画在简易覆盖代理上的 L1 误差（用于 MDL 门控判据，亚毫秒耗时）。
fn topo_quick_l1(strokes: &[PlannedStroke], target_ink: &[f32], ws: usize) -> f32 {
    if ws == 0 || target_ink.len() < ws * ws {
        return 1.0;
    }
    let mut pred = vec![0.0_f32; ws * ws];
    for st in strokes {
        for w in st.points.windows(2) {
            let p0 = &w[0];
            let p1 = &w[1];
            let dist = (p1.x - p0.x).hypot(p1.y - p0.y);
            let steps = (dist.ceil() as usize).max(1);
            let r0 = match (p0.width_left, p0.width_right) {
                (Some(wl), Some(wr)) => 0.5 * (wl + wr),
                _ => st.brush_size_px * 0.45 * p0.pressure.clamp(0.2, 1.0),
            }
            .clamp(0.8, ws as f32 * 0.16);
            let r1 = match (p1.width_left, p1.width_right) {
                (Some(wl), Some(wr)) => 0.5 * (wl + wr),
                _ => st.brush_size_px * 0.45 * p1.pressure.clamp(0.2, 1.0),
            }
            .clamp(0.8, ws as f32 * 0.16);
            for s in 0..=steps {
                let t = s as f32 / steps as f32;
                let cx = p0.x + (p1.x - p0.x) * t;
                let cy = p0.y + (p1.y - p0.y) * t;
                let r = r0 + (r1 - r0) * t;
                let ri = r.ceil() as isize;
                let x0 = (cx.floor() as isize - ri).max(0) as usize;
                let x1 = (cx.ceil() as isize + ri).min(ws as isize - 1) as usize;
                let y0 = (cy.floor() as isize - ri).max(0) as usize;
                let y1 = (cy.ceil() as isize + ri).min(ws as isize - 1) as usize;
                for yy in y0..=y1 {
                    let dy = yy as f32 - cy;
                    for xx in x0..=x1 {
                        let d = (xx as f32 - cx).hypot(dy);
                        if d <= r + 0.5 {
                            let v = (1.0 - (d / (r + 0.5)).powi(2)).clamp(0.0, 1.0);
                            let idx = yy * ws + xx;
                            if v > pred[idx] {
                                pred[idx] = v;
                            }
                        }
                    }
                }
            }
        }
    }
    let mut sum = 0.0_f32;
    for i in 0..(ws * ws) {
        sum += (pred[i] - target_ink[i]).abs();
    }
    sum / (ws * ws) as f32
}

/// 8.1~8.4 闭环自动拓扑纠偏算子（严格受 MDL 能量判据 $\Delta\mathcal{E}_{    ext{MDL}} = \Delta\mathcal{L} + 0.012\,\Delta K < -0.008$ 保护）：
/// 1. `auto_rewire_xjunction`（交叉口误配对重连）
/// 2. `auto_split_bridge`（幻影跨桥误并笔切分）
/// 3. `auto_merge_collinear`（共线碎断笔画缝合）
/// 4. `auto_spawn_missing_stroke`（孤立漏墨团块自动补笔）
pub(super) fn auto_rectify_topology_from_residuals(
    strokes: &mut Vec<PlannedStroke>,
    pred_ink: &[f32],
    target_ink: &[f32],
    ws: usize,
) -> TopologyRectifyStats {
    let mut stats = TopologyRectifyStats::default();
    if ws < 16 || target_ink.len() < ws * ws || pred_ink.len() < ws * ws || strokes.is_empty() {
        return stats;
    }
    const MDL_STROKE_COST: f32 = 0.012;
    const MDL_ACCEPT_DELTA: f32 = -0.008;
    let mut cur_l1 = topo_quick_l1(strokes, target_ink, ws);

    // --- 8.1 auto_rewire_xjunction: 检测交叉处伴随 >42° 急弯的两笔并尝试切向穿透重连 ---
    let mut rewired = false;
    let n_st = strokes.len();
    'xloop: for a in 0..n_st {
        if strokes[a].points.len() < 4 {
            continue;
        }
        for b in (a + 1)..n_st {
            if strokes[b].points.len() < 4 {
                continue;
            }
            let wa = topo_mean_width(&strokes[a]);
            let wb = topo_mean_width(&strokes[b]);
            let thr = 0.8 * (wa + wb);
            let mut best_pair = None;
            let mut best_d = thr;
            for ia in 1..(strokes[a].points.len() - 1) {
                for ib in 1..(strokes[b].points.len() - 1) {
                    let d = (strokes[a].points[ia].x - strokes[b].points[ib].x)
                        .hypot(strokes[a].points[ia].y - strokes[b].points[ib].y);
                    if d < best_d {
                        best_d = d;
                        best_pair = Some((ia, ib));
                    }
                }
            }
            let Some((ia, ib)) = best_pair else { continue };
            let turn_deg = |pts: &[PlannedStrokePoint], idx: usize| -> f32 {
                let v1x = pts[idx].x - pts[idx - 1].x;
                let v1y = pts[idx].y - pts[idx - 1].y;
                let v2x = pts[idx + 1].x - pts[idx].x;
                let v2y = pts[idx + 1].y - pts[idx].y;
                let l1 = v1x.hypot(v1y).max(1e-4);
                let l2 = v2x.hypot(v2y).max(1e-4);
                let cos = ((v1x * v2x + v1y * v2y) / (l1 * l2)).clamp(-1.0, 1.0);
                cos.acos().to_degrees()
            };
            if turn_deg(&strokes[a].points, ia) <= 42.0 && turn_deg(&strokes[b].points, ib) <= 42.0
            {
                continue;
            }
            // 构造两种切向连续重连配对并挑选切向余弦和最大者：
            // 1. 穿透直行配对: (A_in + B_out, B_in + A_out)
            // 2. 反向拼合配对: (A_in + rev(B_in), rev(A_out) + B_out)
            let a_in = strokes[a].points[..=ia].to_vec();
            let a_out = strokes[a].points[ia..].to_vec();
            let b_in = strokes[b].points[..=ib].to_vec();
            let b_out = strokes[b].points[ib..].to_vec();
            let dir_of = |p0: &PlannedStrokePoint, p1: &PlannedStrokePoint| -> (f32, f32) {
                let dx = p1.x - p0.x;
                let dy = p1.y - p0.y;
                let l = dx.hypot(dy).max(1e-4);
                (dx / l, dy / l)
            };
            let da_in = dir_of(&strokes[a].points[ia - 1], &strokes[a].points[ia]);
            let da_out = dir_of(&strokes[a].points[ia], &strokes[a].points[ia + 1]);
            let db_in = dir_of(&strokes[b].points[ib - 1], &strokes[b].points[ib]);
            let db_out = dir_of(&strokes[b].points[ib], &strokes[b].points[ib + 1]);
            let cos_straight = (da_in.0 * db_out.0 + da_in.1 * db_out.1)
                + (db_in.0 * da_out.0 + db_in.1 * da_out.1);
            let cos_reverse = (da_in.0 * (-db_in.0) + da_in.1 * (-db_in.1))
                + ((-da_out.0) * db_out.0 + (-da_out.1) * db_out.1);
            let mut cand = strokes.clone();
            if cos_straight >= cos_reverse {
                let mut new_a = a_in;
                new_a.extend_from_slice(&b_out[1..]);
                let mut new_b = b_in;
                new_b.extend_from_slice(&a_out[1..]);
                cand[a].points = new_a;
                cand[b].points = new_b;
            } else {
                let mut rev_b_in = b_in;
                rev_b_in.reverse();
                let mut new_a = a_in;
                new_a.extend_from_slice(&rev_b_in[1..]);
                let mut rev_a_out = a_out;
                rev_a_out.reverse();
                let mut new_b = rev_a_out;
                new_b.extend_from_slice(&b_out[1..]);
                cand[a].points = new_a;
                cand[b].points = new_b;
            }

            let cand_l1 = topo_quick_l1(&cand, target_ink, ws);
            if cand_l1 - cur_l1 < MDL_ACCEPT_DELTA {
                *strokes = cand;
                cur_l1 = cand_l1;
                stats.xjunctions_rewired += 1;
                rewired = true;
                break 'xloop;
            }
        }
    }
    let _ = rewired;

    // --- 8.2 auto_split_bridge: 切分跨过原图背景空隙（T < 0.20 且 R- > 0.55）的幻影连笔 ---
    for si in 0..strokes.len() {
        let m = strokes[si].points.len();
        if m < 6 {
            continue;
        }
        let i_lo = (m as f32 * 0.15).ceil() as usize;
        let i_hi = (m as f32 * 0.85).floor() as usize;
        let mut split_at = None;
        for i in i_lo..i_hi.saturating_sub(1) {
            let p0 = &strokes[si].points[i];
            let p1 = &strokes[si].points[i + 1];
            let t0 = topo_sample_ink(target_ink, ws, p0.x, p0.y);
            let t1 = topo_sample_ink(target_ink, ws, p1.x, p1.y);
            let r0 = (topo_sample_ink(pred_ink, ws, p0.x, p0.y) - t0).max(0.0);
            let r1 = (topo_sample_ink(pred_ink, ws, p1.x, p1.y) - t1).max(0.0);
            // 条件 1：跨过背景空隙的幻影跨桥
            if t0 < 0.20 && t1 < 0.20 && r0 > 0.55 && r1 > 0.55 {
                split_at = Some(i);
                break;
            }
            // 条件 2：非规范锐角误折（> 78°）且外角存在漏墨尖刺 R+ > 0.35（实为两笔搭接出头）
            if i >= 1 && i + 1 < m {
                let pm = &strokes[si].points[i - 1];
                let v1x = p0.x - pm.x;
                let v1y = p0.y - pm.y;
                let v2x = p1.x - p0.x;
                let v2y = p1.y - p0.y;
                let l1 = v1x.hypot(v1y);
                let l2 = v2x.hypot(v2y);
                if l1 > 1.5 && l2 > 1.5 {
                    let u1x = v1x / l1;
                    let u1y = v1y / l1;
                    let u2x = v2x / l2;
                    let u2y = v2y / l2;
                    let turn_deg = (u1x * u2x + u1y * u2y).clamp(-1.0, 1.0).acos().to_degrees();
                    if turn_deg > 78.0 {
                        let hw = topo_mean_width(&strokes[si]) * 0.65;
                        let ox = p0.x + u1x * hw;
                        let oy = p0.y + u1y * hw;
                        let r_plus = (topo_sample_ink(target_ink, ws, ox, oy)
                            - topo_sample_ink(pred_ink, ws, ox, oy))
                        .max(0.0);
                        if r_plus > 0.35 {
                            split_at = Some(i);
                            break;
                        }
                    }
                }
            }
        }
        if let Some(sp) = split_at {
            if sp >= 2 && m - sp >= 3 {
                let mut cand = strokes.clone();
                let mut second = cand[si].clone();
                second.points = cand[si].points[(sp + 1)..].to_vec();
                cand[si].points.truncate(sp);
                second.stroke_index = cand.len();
                cand.push(second);
                let cand_l1 = topo_quick_l1(&cand, target_ink, ws);
                if (cand_l1 - cur_l1) + MDL_STROKE_COST < MDL_ACCEPT_DELTA {
                    *strokes = cand;
                    cur_l1 = cand_l1;
                    stats.bridges_split += 1;
                    break;
                }
            }
        }
    }

    // --- 8.3 auto_merge_collinear: 共线碎断笔画缝合（ΔK = -1，享有 MDL 简洁度奖励） ---
    'mloop: for a in 0..strokes.len() {
        if strokes[a].points.len() < 2 {
            continue;
        }
        for b in 0..strokes.len() {
            if a == b || strokes[b].points.len() < 2 {
                continue;
            }
            let pa_end = strokes[a].points.last().unwrap();
            let pa_prev = &strokes[a].points[strokes[a].points.len() - 2];
            let pb_start = &strokes[b].points[0];
            let pb_next = &strokes[b].points[1];
            let gap = (pb_start.x - pa_end.x).hypot(pb_start.y - pa_end.y);
            let max_gap = 1.4 * (topo_mean_width(&strokes[a]) + topo_mean_width(&strokes[b]));
            if gap > max_gap {
                continue;
            }
            let ta_x = pa_end.x - pa_prev.x;
            let ta_y = pa_end.y - pa_prev.y;
            let tb_x = pb_next.x - pb_start.x;
            let tb_y = pb_next.y - pb_start.y;
            let la = ta_x.hypot(ta_y).max(1e-4);
            let lb = tb_x.hypot(tb_y).max(1e-4);
            let cos = ((ta_x * tb_x + ta_y * tb_y) / (la * lb)).clamp(-1.0, 1.0);
            if cos.acos().to_degrees() >= 20.0 {
                continue;
            }
            let mid_x = 0.5 * (pa_end.x + pb_start.x);
            let mid_y = 0.5 * (pa_end.y + pb_start.y);
            if topo_sample_ink(target_ink, ws, mid_x, mid_y) <= 0.55 {
                continue;
            }
            let mut cand = strokes.clone();
            let b_pts = cand[b].points.clone();
            cand[a].points.extend(b_pts);
            cand.remove(b);
            let cand_l1 = topo_quick_l1(&cand, target_ink, ws);
            if (cand_l1 - cur_l1) - MDL_STROKE_COST < MDL_ACCEPT_DELTA {
                *strokes = cand;
                cur_l1 = cand_l1;
                stats.collinear_merged += 1;
                break 'mloop;
            }
        }
    }

    // --- 8.4 auto_spawn_missing_stroke: 孤立漏墨团块自动补笔（PCA 主轴生成短笔/点画） ---
    let min_area = ((ws * ws) as f32 * 0.0014).max(8.0) as usize;
    let mut visited = vec![false; ws * ws];
    let mut queue = std::collections::VecDeque::new();
    let mut best_blob: Vec<(usize, usize)> = Vec::new();
    for y in 1..ws.saturating_sub(1) {
        for x in 1..ws.saturating_sub(1) {
            let idx = y * ws + x;
            if visited[idx] || (target_ink[idx] - pred_ink[idx]) <= 0.45 {
                continue;
            }
            visited[idx] = true;
            queue.push_back((x, y));
            let mut blob = Vec::new();
            while let Some((cx, cy)) = queue.pop_front() {
                blob.push((cx, cy));
                for (nx, ny) in [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ] {
                    if nx < ws && ny < ws {
                        let ni = ny * ws + nx;
                        if !visited[ni] && (target_ink[ni] - pred_ink[ni]) > 0.45 {
                            visited[ni] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }
            if blob.len() >= min_area && blob.len() > best_blob.len() {
                best_blob = blob;
            }
        }
    }
    if best_blob.len() >= min_area {
        let n_b = best_blob.len() as f32;
        let mx = best_blob.iter().map(|&(x, _)| x as f32).sum::<f32>() / n_b;
        let my = best_blob.iter().map(|&(_, y)| y as f32).sum::<f32>() / n_b;
        // 检查质心距现有所有笔画骨架是否足够远（> 1.25 平均笔宽）
        let mean_w = strokes.iter().map(topo_mean_width).sum::<f32>() / strokes.len().max(1) as f32;
        let min_skel_d = strokes
            .iter()
            .flat_map(|s| s.points.iter())
            .map(|p| (p.x - mx).hypot(p.y - my))
            .fold(f32::INFINITY, f32::min);
        if min_skel_d > 1.25 * mean_w {
            // PCA 第一主轴生成新笔画
            let mut cxx = 0.0_f32;
            let mut cxy = 0.0_f32;
            let mut cyy = 0.0_f32;
            for &(x, y) in &best_blob {
                let dx = x as f32 - mx;
                let dy = y as f32 - my;
                cxx += dx * dx;
                cxy += dx * dy;
                cyy += dy * dy;
            }
            let theta = 0.5 * (2.0 * cxy).atan2(cxx - cyy);
            let ux = theta.cos();
            let uy = theta.sin();
            let half_len = (0.65 * n_b.sqrt()).clamp(2.0, ws as f32 * 0.25);
            let est_w = (n_b / (2.0 * half_len).max(1.0)).clamp(2.5, mean_w * 1.4);
            let mut new_pts = Vec::with_capacity(5);
            for k in 0..5 {
                let frac = -1.0 + 0.5 * k as f32;
                let px = (mx + ux * half_len * frac).clamp(1.0, (ws - 2) as f32);
                let py = (my + uy * half_len * frac).clamp(1.0, (ws - 2) as f32);
                let p_val = if k == 2 { 0.72 } else { 0.48 };
                new_pts.push(PlannedStrokePoint {
                    x: px,
                    y: py,
                    z: 1.0 - p_val,
                    pressure: p_val,
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    roll_deg: 0.0,
                    speed_px_s: 160.0,
                    dwell_ms: if k == 0 || k == 4 { 18.0 } else { 4.0 },
                    time_ms: k as f32 * 18.0,
                    width_scale: Some(1.0),
                    width_left: Some(est_w * 0.5),
                    width_right: Some(est_w * 0.5),
                    nib_angle_deg: None,
                    nib_ar: None,
                    tilt_angle_deg: None,
                });
            }
            let mut spawned = strokes[0].clone();
            spawned.stroke_index = strokes.len();
            spawned.kind = classify_centerline_kind(&new_pts, ws as f32);
            spawned.is_primary = false;
            spawned.brush_size_px = est_w;
            spawned.points = new_pts;
            spawned.qiansi_bridge_from_prev.clear();
            spawned.airborne_to_next.clear();

            let mut cand = strokes.clone();
            cand.push(spawned);
            let cand_l1 = topo_quick_l1(&cand, target_ink, ws);
            if (cand_l1 - cur_l1) + MDL_STROKE_COST < MDL_ACCEPT_DELTA {
                *strokes = cand;
                stats.missing_spawned += 1;
            }
        }
    }

    // 重编 stroke_index
    for (i, st) in strokes.iter_mut().enumerate() {
        st.stroke_index = i;
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_pt(x: f32, y: f32) -> PlannedStrokePoint {
        PlannedStrokePoint {
            x,
            y,
            z: 0.4,
            pressure: 0.7,
            tilt_x: 0.0,
            tilt_y: 0.0,
            roll_deg: 0.0,
            speed_px_s: 120.0,
            dwell_ms: 0.0,
            time_ms: 0.0,
            width_scale: Some(1.0),
            width_left: None,
            width_right: None,
            nib_angle_deg: None,
            nib_ar: None,
            tilt_angle_deg: None,
        }
    }

    #[test]
    fn spur_pruning_handles_skeleton_touching_grid_border() {
        let size = 16usize;
        let mut skel = vec![0u8; size * size];
        // Endpoint at x=1 connected to border pixel x=0; a 3-step spur walk previously
        // underflowed x-1 into usize::MAX and panicked on indexing.
        skel[8 * size] = 1;
        skel[8 * size + 1] = 1;
        prune_short_spurs(&mut skel, size);
        assert_eq!(skel[8 * size], 1);
        assert_eq!(skel[8 * size + 1], 1);
    }

    #[test]
    fn medial_axis_kind_classification_not_degenerate() {
        let horiz = vec![mk_pt(0.1, 0.2), mk_pt(0.5, 0.19), mk_pt(0.9, 0.18)];
        let vert = vec![mk_pt(0.3, 0.1), mk_pt(0.3, 0.5), mk_pt(0.31, 0.9)];
        let pie = vec![mk_pt(0.8, 0.1), mk_pt(0.5, 0.5), mk_pt(0.2, 0.9)];
        let na = vec![mk_pt(0.2, 0.1), mk_pt(0.5, 0.5), mk_pt(0.8, 0.9)];
        assert_eq!(classify_centerline_kind(&horiz, 1.0), StrokeKind::Heng);
        assert_eq!(classify_centerline_kind(&vert, 1.0), StrokeKind::Shu);
        assert_eq!(classify_centerline_kind(&pie, 1.0), StrokeKind::Pie);
        assert_eq!(classify_centerline_kind(&na, 1.0), StrokeKind::Na);
        let kinds = [horiz, vert, pie, na]
            .iter()
            .map(|pts| classify_centerline_kind(pts, 1.0))
            .collect::<Vec<_>>();
        assert!(
            kinds.iter().any(|k| *k != StrokeKind::Heng),
            "must not collapse all kinds to Heng"
        );
    }
}
