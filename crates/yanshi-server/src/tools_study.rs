//! 参考图只读分析：单质量块中轴骨架提取（`reference_trace_region`）。

use super::*;

struct OrientationField {
    tangent_angle: Vec<f32>,
    coherence: Vec<f32>,
}

fn euclidean_distance_transform(mask: &[bool], width: usize, height: usize) -> Vec<f32> {
    const INF: f32 = 1e18;
    let n = width * height;
    if n == 0 {
        return Vec::new();
    }
    // Pass 1 (vertical, row-major): exact integer distance to nearest `false` in each column.
    let mut dist_y = vec![0u32; n];
    for (slot, &m) in dist_y.iter_mut().zip(mask.iter()) {
        *slot = if m { u32::MAX } else { 0 };
    }
    for y in 1..height {
        let (prev, curr) = dist_y.split_at_mut(y * width);
        let prev_row = &prev[(y - 1) * width..];
        let curr_row = &mut curr[..width];
        for (c, &p) in curr_row.iter_mut().zip(prev_row.iter()) {
            if *c != 0 {
                *c = p.saturating_add(1);
            }
        }
    }
    for y in (0..height.saturating_sub(1)).rev() {
        let (curr, next) = dist_y.split_at_mut((y + 1) * width);
        let curr_row = &mut curr[y * width..];
        let next_row = &next[..width];
        for (c, &nv) in curr_row.iter_mut().zip(next_row.iter()) {
            let cand = nv.saturating_add(1);
            if cand < *c {
                *c = cand;
            }
        }
    }

    // Pass 2 (horizontal, row-major): 1D parabolic envelope + sqrt.
    let mut grid = vec![0.0f32; n];
    let mut f = vec![0.0f32; width];
    let mut d = vec![0.0f32; width];
    let mut v = vec![0usize; width];
    let mut z = vec![0.0f32; width + 1];
    for y in 0..height {
        let row_offset = y * width;
        let dy_row = &dist_y[row_offset..row_offset + width];
        for (fv, &dy) in f.iter_mut().zip(dy_row.iter()) {
            *fv = if dy == u32::MAX {
                INF
            } else {
                let df = dy as f32;
                df * df
            };
        }
        edt_1d(&f, &mut d, &mut v, &mut z);
        let out_row = &mut grid[row_offset..row_offset + width];
        for (slot, &dv) in out_row.iter_mut().zip(d.iter()) {
            *slot = dv.sqrt();
        }
    }
    grid
}

fn edt_1d(f: &[f32], d: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..n {
        let fq = f[q] + (q * q) as f32;
        let mut s;
        loop {
            let vk = v[k];
            let fvk = f[vk] + (vk * vk) as f32;
            s = (fq - fvk) / (2.0 * (q as f32 - vk as f32));
            if s > z[k] {
                break;
            }
            if k == 0 {
                break;
            }
            k -= 1;
        }
        if s > z[k] {
            k += 1;
        }
        v[k] = q;
        z[k] = s;
        z[k + 1] = f32::INFINITY;
    }
    k = 0;
    for (q, slot) in d.iter_mut().enumerate().take(n) {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let dx = q as f32 - v[k] as f32;
        *slot = dx * dx + f[v[k]];
    }
}

const fn build_zs_lut(step: u8) -> [bool; 256] {
    let mut lut = [false; 256];
    let mut m = 0usize;
    while m < 256 {
        let b = (m as u8).count_ones();
        if b >= 2 && b <= 6 {
            let mut a = 0u8;
            let mut i = 0u8;
            while i < 8 {
                let cur = (m >> i) & 1;
                let nxt = (m >> ((i + 1) & 7)) & 1;
                if cur == 0 && nxt == 1 {
                    a += 1;
                }
                i += 1;
            }
            if a == 1 {
                let p2 = m & 1;
                let p4 = (m >> 2) & 1;
                let p6 = (m >> 4) & 1;
                let p8 = (m >> 6) & 1;
                let cond = if step == 0 {
                    (p2 & p4 & p6) == 0 && (p4 & p6 & p8) == 0
                } else {
                    (p2 & p4 & p8) == 0 && (p2 & p6 & p8) == 0
                };
                lut[m] = cond;
            }
        }
        m += 1;
    }
    lut
}

const ZS_LUT_STEP0: [bool; 256] = build_zs_lut(0);
const ZS_LUT_STEP1: [bool; 256] = build_zs_lut(1);

#[inline]
fn zs_neighbor_mask(skel: &[bool], idx: usize, width: usize) -> usize {
    let up = idx - width;
    let dn = idx + width;
    (skel[up] as usize)
        | ((skel[up + 1] as usize) << 1)
        | ((skel[idx + 1] as usize) << 2)
        | ((skel[dn + 1] as usize) << 3)
        | ((skel[dn] as usize) << 4)
        | ((skel[dn - 1] as usize) << 5)
        | ((skel[idx - 1] as usize) << 6)
        | ((skel[up - 1] as usize) << 7)
}

fn zhang_suen_thinning(mask: &[bool], width: usize, height: usize) -> Vec<bool> {
    let mut skel = mask.to_vec();
    if width == 0 || height == 0 {
        return skel;
    }
    for x in 0..width {
        skel[x] = false;
        skel[(height - 1) * width + x] = false;
    }
    for y in 0..height {
        skel[y * width] = false;
        skel[y * width + (width - 1)] = false;
    }
    if width < 3 || height < 3 {
        return skel;
    }

    let n = width * height;
    let mut cand0: Vec<usize> = Vec::new();
    for y in 1..(height - 1) {
        let row = y * width;
        for x in 1..(width - 1) {
            let idx = row + x;
            if skel[idx] && zs_neighbor_mask(&skel, idx, width) != 0xFF {
                cand0.push(idx);
            }
        }
    }

    let mut cand1: Vec<usize> = Vec::with_capacity(cand0.len());
    let mut next_cand0: Vec<usize> = Vec::with_capacity(cand0.len());
    let mut to_clear: Vec<usize> = Vec::with_capacity(cand0.len());
    let mut stamp = vec![0u32; n];
    let mut cur_stamp = 0u32;

    let push_neighbors = |cleared: &[usize],
                          skel: &[bool],
                          width: usize,
                          out: &mut Vec<usize>,
                          stamp: &mut [u32],
                          mark: u32| {
        for &idx in cleared {
            let up = idx - width;
            let dn = idx + width;
            for nidx in [up - 1, up, up + 1, idx - 1, idx + 1, dn - 1, dn, dn + 1] {
                if skel[nidx] && stamp[nidx] != mark {
                    stamp[nidx] = mark;
                    out.push(nidx);
                }
            }
        }
    };

    loop {
        let mut changed = false;

        // Step 0
        to_clear.clear();
        cand1.clear();
        cur_stamp = cur_stamp.wrapping_add(1);
        if cur_stamp == 0 {
            stamp.fill(0);
            cur_stamp = 1;
        }
        let stamp_cand1 = cur_stamp;
        for &idx in &cand0 {
            if !skel[idx] {
                continue;
            }
            let m = zs_neighbor_mask(&skel, idx, width);
            if ZS_LUT_STEP0[m] {
                to_clear.push(idx);
            } else if ZS_LUT_STEP1[m] && stamp[idx] != stamp_cand1 {
                stamp[idx] = stamp_cand1;
                cand1.push(idx);
            }
        }

        next_cand0.clear();
        cur_stamp = cur_stamp.wrapping_add(1);
        if cur_stamp == 0 {
            stamp.fill(0);
            cur_stamp = 1;
        }
        let stamp_next0 = cur_stamp;
        if !to_clear.is_empty() {
            changed = true;
            for &idx in &to_clear {
                skel[idx] = false;
            }
            push_neighbors(&to_clear, &skel, width, &mut cand1, &mut stamp, stamp_cand1);
            push_neighbors(
                &to_clear,
                &skel,
                width,
                &mut next_cand0,
                &mut stamp,
                stamp_next0,
            );
        }

        // Step 1
        to_clear.clear();
        for &idx in &cand1 {
            if !skel[idx] {
                continue;
            }
            let m = zs_neighbor_mask(&skel, idx, width);
            if ZS_LUT_STEP1[m] {
                to_clear.push(idx);
            }
        }
        if !to_clear.is_empty() {
            changed = true;
            for &idx in &to_clear {
                skel[idx] = false;
            }
            push_neighbors(
                &to_clear,
                &skel,
                width,
                &mut next_cand0,
                &mut stamp,
                stamp_next0,
            );
        }

        if !changed {
            break;
        }
        std::mem::swap(&mut cand0, &mut next_cand0);
    }
    skel
}

fn extract_main_trunk_path(skeleton: &[bool], width: usize, height: usize) -> Vec<(usize, usize)> {
    let first_node = match skeleton.iter().position(|&b| b) {
        Some(idx) => idx,
        None => return Vec::new(),
    };
    let (u, _) = bfs_farthest(first_node, skeleton, width, height);
    let (v, parent) = bfs_farthest(u, skeleton, width, height);
    let mut path = Vec::new();
    let mut curr = Some(v);
    while let Some(node) = curr {
        let x = node % width;
        let y = node / width;
        path.push((x, y));
        if node == u {
            break;
        }
        curr = parent[node];
    }
    path.reverse();
    path
}

fn bfs_farthest(
    start: usize,
    skeleton: &[bool],
    width: usize,
    height: usize,
) -> (usize, Vec<Option<usize>>) {
    let n = width * height;
    let mut visited = vec![false; n];
    let mut parent = vec![None; n];
    let mut queue = std::collections::VecDeque::new();
    visited[start] = true;
    queue.push_back(start);
    let mut last_popped = start;
    let dirs: [(isize, isize); 8] = [
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ];
    while let Some(curr) = queue.pop_front() {
        last_popped = curr;
        let cx = (curr % width) as isize;
        let cy = (curr / width) as isize;
        for &(dx, dy) in &dirs {
            let nx = cx + dx;
            let ny = cy + dy;
            if nx >= 0 && nx < width as isize && ny >= 0 && ny < height as isize {
                let n_idx = (ny as usize) * width + (nx as usize);
                if skeleton[n_idx] && !visited[n_idx] {
                    visited[n_idx] = true;
                    parent[n_idx] = Some(curr);
                    queue.push_back(n_idx);
                }
            }
        }
    }
    (last_popped, parent)
}

fn rdp_simplify_indices(pts: &[(usize, usize)], epsilon: f32) -> Vec<usize> {
    if pts.len() <= 2 {
        return (0..pts.len()).collect();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    rdp_recursive(pts, 0, pts.len() - 1, epsilon, &mut keep);
    keep.iter()
        .enumerate()
        .filter_map(|(i, &k)| if k { Some(i) } else { None })
        .collect()
}

fn rdp_recursive(
    pts: &[(usize, usize)],
    start: usize,
    end: usize,
    epsilon: f32,
    keep: &mut [bool],
) {
    if end <= start + 1 {
        return;
    }
    let (x1, y1) = (pts[start].0 as f32, pts[start].1 as f32);
    let (x2, y2) = (pts[end].0 as f32, pts[end].1 as f32);
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len_sq = dx * dx + dy * dy;
    let mut max_dist = 0.0f32;
    let mut max_idx = start;
    for (i, &(px_u, py_u)) in pts.iter().enumerate().skip(start + 1).take(end - start - 1) {
        let (px, py) = (px_u as f32, py_u as f32);
        let dist = if len_sq < 1e-6 {
            ((px - x1) * (px - x1) + (py - y1) * (py - y1)).sqrt()
        } else {
            ((dy * px - dx * py + x2 * y1 - y2 * x1).abs()) / len_sq.sqrt()
        };
        if dist > max_dist {
            max_dist = dist;
            max_idx = i;
        }
    }
    if max_dist > epsilon {
        keep[max_idx] = true;
        rdp_recursive(pts, start, max_idx, epsilon, keep);
        rdp_recursive(pts, max_idx, end, epsilon, keep);
    }
}

fn compute_structure_tensor(
    rgba: &[u8],
    width: usize,
    height: usize,
    window_radius: usize,
) -> OrientationField {
    let n = width * height;
    let mut lum = vec![0.0f32; n];
    for (slot, px) in lum.iter_mut().zip(rgba.chunks_exact(4)) {
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        *slot = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    }
    let mut j_xx = vec![0.0f32; n];
    let mut j_xy = vec![0.0f32; n];
    let mut j_yy = vec![0.0f32; n];
    if width >= 3 && height >= 3 {
        for y in 1..(height - 1) {
            let prev = &lum[(y - 1) * width..y * width];
            let curr = &lum[y * width..(y + 1) * width];
            let next = &lum[(y + 1) * width..(y + 2) * width];
            let off = y * width;
            let oxx = &mut j_xx[off..off + width];
            let oxy = &mut j_xy[off..off + width];
            let oyy = &mut j_yy[off..off + width];
            for x in 1..(width - 1) {
                let p00 = prev[x - 1];
                let p01 = prev[x];
                let p02 = prev[x + 1];
                let p10 = curr[x - 1];
                let p12 = curr[x + 1];
                let p20 = next[x - 1];
                let p21 = next[x];
                let p22 = next[x + 1];
                let gx = -3.0 * p00 + 3.0 * p02 - 10.0 * p10 + 10.0 * p12 - 3.0 * p20 + 3.0 * p22;
                let gy = -3.0 * p00 - 10.0 * p01 - 3.0 * p02 + 3.0 * p20 + 10.0 * p21 + 3.0 * p22;
                oxx[x] = gx * gx;
                oxy[x] = gx * gy;
                oyy[x] = gy * gy;
            }
        }
    }
    let s_xx = box_blur_2d(&j_xx, width, height, window_radius);
    let s_xy = box_blur_2d(&j_xy, width, height, window_radius);
    let s_yy = box_blur_2d(&j_yy, width, height, window_radius);
    let mut tangent_angle = vec![0.0f32; n];
    let mut coherence = vec![0.0f32; n];
    for i in 0..n {
        let xx = s_xx[i];
        let xy = s_xy[i];
        let yy = s_yy[i];
        let angle = 0.5 * (-2.0 * xy).atan2(yy - xx);
        tangent_angle[i] = angle;
        let trace = xx + yy;
        if trace > 1e-6 {
            let diff = ((xx - yy) * (xx - yy) + 4.0 * xy * xy).sqrt();
            let c = diff / trace;
            coherence[i] = (c * c).clamp(0.0, 1.0);
        }
    }
    OrientationField {
        tangent_angle,
        coherence,
    }
}

fn box_blur_2d(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let mut tmp = vec![0.0f32; w * h];
    let mut dst = vec![0.0f32; w * h];
    let init_x_end = r.min(w - 1);
    for y in 0..h {
        let srow = &src[y * w..(y + 1) * w];
        let trow = &mut tmp[y * w..(y + 1) * w];
        let mut sum = 0.0f32;
        let mut count = 0usize;
        for &v in &srow[..=init_x_end] {
            sum += v;
            count += 1;
        }
        for (x, slot) in trow.iter_mut().enumerate() {
            *slot = sum / (count as f32);
            if x + r + 1 < w {
                sum += srow[x + r + 1];
                count += 1;
            }
            if x >= r {
                sum -= srow[x - r];
                count -= 1;
            }
        }
    }
    // Vertical sliding window in row-major order (identical per-column sum/sub order).
    let mut sum_row = vec![0.0f32; w];
    let init_y_end = r.min(h - 1);
    let mut count = 0usize;
    for y in 0..=init_y_end {
        let trow = &tmp[y * w..(y + 1) * w];
        for (s, &v) in sum_row.iter_mut().zip(trow.iter()) {
            *s += v;
        }
        count += 1;
    }
    for y in 0..h {
        let count_f = count as f32;
        let drow = &mut dst[y * w..(y + 1) * w];
        for (d, &s) in drow.iter_mut().zip(sum_row.iter()) {
            *d = s / count_f;
        }
        if y + r + 1 < h {
            let add_row = &tmp[(y + r + 1) * w..(y + r + 2) * w];
            for (s, &v) in sum_row.iter_mut().zip(add_row.iter()) {
                *s += v;
            }
            count += 1;
        }
        if y >= r {
            let sub_row = &tmp[(y - r) * w..(y - r + 1) * w];
            for (s, &v) in sum_row.iter_mut().zip(sub_row.iter()) {
                *s -= v;
            }
            count -= 1;
        }
    }
    dst
}

fn weighted_mean_angle_deg(angles: &[f32], weights: &[f32]) -> f32 {
    let mut sin_2a = 0.0f32;
    let mut cos_2a = 0.0f32;
    for (a, w) in angles.iter().zip(weights.iter()) {
        sin_2a += w * (2.0 * a).sin();
        cos_2a += w * (2.0 * a).cos();
    }
    if sin_2a == 0.0 && cos_2a == 0.0 {
        return 0.0;
    }
    let mut deg = (0.5 * sin_2a.atan2(cos_2a)).to_degrees();
    if deg < 0.0 {
        deg += 180.0;
    }
    deg
}

fn skel_degree(skel: &[bool], w: usize, h: usize, x: usize, y: usize) -> usize {
    let mut n = 0;
    for dy in -1..=1 {
        for dx in -1..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let nx = x as i32 + dx;
            let ny = y as i32 + dy;
            if nx >= 0
                && nx < w as i32
                && ny >= 0
                && ny < h as i32
                && skel[ny as usize * w + nx as usize]
            {
                n += 1;
            }
        }
    }
    n
}

fn order_skeleton(skel: &[bool], w: usize, h: usize) -> Vec<Vec<(usize, usize)>> {
    let mut visited = vec![false; w * h];
    let mut paths = Vec::new();
    let neighbors = |x: usize, y: usize| -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for dy in -1..=1 {
            for dx in -1..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx >= 0
                    && nx < w as i32
                    && ny >= 0
                    && ny < h as i32
                    && skel[ny as usize * w + nx as usize]
                {
                    out.push((nx as usize, ny as usize));
                }
            }
        }
        out
    };
    let mut queue: std::collections::VecDeque<(usize, usize)> = std::collections::VecDeque::new();
    for y in 0..h {
        for x in 0..w {
            if skel[y * w + x] && skel_degree(skel, w, h, x, y) == 1 {
                queue.push_back((x, y));
            }
        }
    }
    while let Some(start) = queue.pop_front() {
        if visited[start.1 * w + start.0] {
            continue;
        }
        let mut path = vec![start];
        visited[start.1 * w + start.0] = true;
        let mut cur = start;
        loop {
            let deg = skel_degree(skel, w, h, cur.0, cur.1);
            if deg != 2 && path.len() > 1 {
                break;
            }
            let mut next = None;
            for nb in neighbors(cur.0, cur.1) {
                if !visited[nb.1 * w + nb.0] {
                    next = Some(nb);
                    break;
                }
            }
            match next {
                Some(nb) => {
                    path.push(nb);
                    visited[nb.1 * w + nb.0] = true;
                    cur = nb;
                }
                None => break,
            }
        }
        if path.len() >= 2 {
            paths.push(path);
        }
    }
    for y in 0..h {
        for x in 0..w {
            if skel[y * w + x] && !visited[y * w + x] {
                let mut path = vec![(x, y)];
                visited[y * w + x] = true;
                let mut cur = (x, y);
                loop {
                    let mut next = None;
                    for nb in neighbors(cur.0, cur.1) {
                        if !visited[nb.1 * w + nb.0] {
                            next = Some(nb);
                            break;
                        }
                    }
                    match next {
                        Some(nb) => {
                            path.push(nb);
                            visited[nb.1 * w + nb.0] = true;
                            cur = nb;
                        }
                        None => break,
                    }
                }
                if path.len() >= 2 {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

fn largest_connected_component(mask: &[bool], width: usize, height: usize) -> Vec<bool> {
    let n = width * height;
    let mut visited = vec![false; n];
    let mut stack: Vec<usize> = Vec::with_capacity(256);
    let mut comp_indices: Vec<usize> = Vec::new();
    let mut best_indices: Vec<usize> = Vec::new();
    for start in 0..n {
        if !mask[start] || visited[start] {
            continue;
        }
        comp_indices.clear();
        visited[start] = true;
        stack.push(start);
        while let Some(curr) = stack.pop() {
            comp_indices.push(curr);
            let cx = curr % width;
            let cy = curr / width;
            if cx > 0 {
                let n_idx = curr - 1;
                if mask[n_idx] && !visited[n_idx] {
                    visited[n_idx] = true;
                    stack.push(n_idx);
                }
            }
            if cx + 1 < width {
                let n_idx = curr + 1;
                if mask[n_idx] && !visited[n_idx] {
                    visited[n_idx] = true;
                    stack.push(n_idx);
                }
            }
            if cy > 0 {
                let n_idx = curr - width;
                if mask[n_idx] && !visited[n_idx] {
                    visited[n_idx] = true;
                    stack.push(n_idx);
                }
            }
            if cy + 1 < height {
                let n_idx = curr + width;
                if mask[n_idx] && !visited[n_idx] {
                    visited[n_idx] = true;
                    stack.push(n_idx);
                }
            }
        }
        if comp_indices.len() > best_indices.len() {
            std::mem::swap(&mut best_indices, &mut comp_indices);
        }
    }
    let mut best = vec![false; n];
    for &idx in &best_indices {
        best[idx] = true;
    }
    best
}

fn mask_bbox(mask: &[bool], width: usize, height: usize) -> Option<[usize; 4]> {
    let mut bbox: Option<[usize; 4]> = None;
    for y in 0..height {
        for x in 0..width {
            if mask[y * width + x] {
                bbox = Some(match bbox {
                    None => [x, y, x, y],
                    Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
                });
            }
        }
    }
    bbox
}

fn mean_srgb(rgba: &[u8], mask: &[bool], width: usize, height: usize) -> [u8; 3] {
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    for y in 0..height {
        for x in 0..width {
            if mask[y * width + x] {
                let i = (y * width + x) * 4;
                sum[0] += rgba[i] as u64;
                sum[1] += rgba[i + 1] as u64;
                sum[2] += rgba[i + 2] as u64;
                n += 1;
            }
        }
    }
    if n == 0 {
        return [0, 0, 0];
    }
    [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
}

fn mask_from_rgba(rgba: &[u8], width: usize, height: usize) -> Vec<bool> {
    let mut mask = vec![false; width * height];
    for i in 0..(width * height) {
        let r = rgba[i * 4];
        let g = rgba[i * 4 + 1];
        let b = rgba[i * 4 + 2];
        let a = rgba[i * 4 + 3];
        mask[i] = a >= 128 && (r > 0 || g > 0 || b > 0);
    }
    mask
}

fn fill_polygon(polygon: &[(f64, f64)], width: usize, height: usize) -> Vec<bool> {
    let mut mask = vec![false; width * height];
    if polygon.len() < 3 {
        return mask;
    }
    let mut min_y = height;
    let mut max_y = 0usize;
    for &(_, y) in polygon {
        let yi = y.floor().max(0.0) as usize;
        min_y = min_y.min(yi);
        max_y = max_y.max(yi.min(height.saturating_sub(1)));
    }
    for y in min_y..=max_y {
        let yc = y as f64 + 0.5;
        let mut crossings: Vec<f64> = Vec::new();
        for i in 0..polygon.len() {
            let (x0, y0) = polygon[i];
            let (x1, y1) = polygon[(i + 1) % polygon.len()];
            if (y0 <= yc && y1 > yc) || (y1 <= yc && y0 > yc) {
                let t = (yc - y0) / (y1 - y0);
                crossings.push(x0 + t * (x1 - x0));
            }
        }
        crossings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for pair in crossings.chunks_exact(2) {
            let x_start = (pair[0] - 0.5).ceil().max(0.0) as usize;
            let x_end = (pair[1] - 0.5).ceil() as usize;
            for x in x_start..x_end.min(width) {
                mask[y * width + x] = true;
            }
        }
    }
    mask
}

struct TraceOutput {
    /// 未简化的直径主干（图像坐标）与对齐的逐点半径。
    diameter_points: Vec<(usize, usize)>,
    diameter_radii: Vec<f32>,
    /// 细层中心线（RDP，`dp_eps_fine`）与对齐的逐点半径。
    fine_points: Vec<(usize, usize)>,
    fine_radii: Vec<f32>,
    /// 粗层中心线（RDP，`max_radius · 0.15`）：只作 block-in，不可当精细中轴用。
    coarse_points: Vec<(usize, usize)>,
    coarse_radii: Vec<f32>,
    /// 路径上最大半径（即验证口径里的 base_radius）。
    base_radius: f32,
    /// 掩膜内平均色。
    mean_color: [u8; 3],
    /// 掩膜像素上 coherence 加权二倍角圆均值的切线方向（度，0~180）。
    field_angle_deg: f32,
    /// 直径路径点上 coherence 加权二倍角圆均值的切线方向（度，0~180）。
    diameter_angle_deg: f32,
    /// 清理后骨架分段数（最长段＋长度 ≥ 阈值的段）：仅诊断，不参与主干。
    path_count: usize,
    /// 掩膜包围盒（图像坐标，含端点）。
    bbox: [usize; 4],
    /// 最大连通域像素数。
    mask_pixels: usize,
}

fn trace_region(
    rgba: &[u8],
    width: usize,
    height: usize,
    mask: &[bool],
    tensor_radius: usize,
    dp_eps_fine: f32,
    spur_prune_min_px: usize,
) -> Option<TraceOutput> {
    let component = largest_connected_component(mask, width, height);
    let bbox = mask_bbox(&component, width, height)?;
    let mask_pixels = component.iter().filter(|&&b| b).count();
    if mask_pixels == 0 {
        return None;
    }
    let pad = tensor_radius + 2;
    let cx0 = bbox[0].saturating_sub(pad);
    let cy0 = bbox[1].saturating_sub(pad);
    let cx1 = (bbox[2] + pad).min(width - 1);
    let cy1 = (bbox[3] + pad).min(height - 1);
    let cw = cx1 - cx0 + 1;
    let ch = cy1 - cy0 + 1;
    let mut crop_rgba = vec![0u8; cw * ch * 4];
    let mut crop_mask = vec![false; cw * ch];
    for y in 0..ch {
        for x in 0..cw {
            let gi = (cy0 + y) * width + (cx0 + x);
            let li = y * cw + x;
            crop_rgba[li * 4..li * 4 + 4].copy_from_slice(&rgba[gi * 4..gi * 4 + 4]);
            crop_mask[li] = component[gi];
        }
    }
    let dist = euclidean_distance_transform(&crop_mask, cw, ch);
    let skel = zhang_suen_thinning(&crop_mask, cw, ch);
    let trunk = extract_main_trunk_path(&skel, cw, ch);
    if trunk.len() < 2 {
        return None;
    }
    let field = compute_structure_tensor(&crop_rgba, cw, ch, tensor_radius);
    let trunk_radii: Vec<f32> = trunk.iter().map(|&(x, y)| dist[y * cw + x]).collect();
    let base_radius = trunk_radii.iter().fold(0.0f32, |a, &b| a.max(b));
    let dp_eps_coarse = (base_radius * 0.15).max(1.2);
    let pick = |idx: &[usize]| -> (Vec<(usize, usize)>, Vec<f32>) {
        (
            idx.iter().map(|&i| trunk[i]).collect(),
            idx.iter().map(|&i| trunk_radii[i]).collect(),
        )
    };
    let (fine_points, fine_radii) = pick(&rdp_simplify_indices(&trunk, dp_eps_fine));
    let (coarse_points, coarse_radii) = pick(&rdp_simplify_indices(&trunk, dp_eps_coarse));
    let mut f_angles = Vec::new();
    let mut f_weights = Vec::new();
    for y in 0..ch {
        for x in 0..cw {
            if crop_mask[y * cw + x] {
                let i = y * cw + x;
                f_angles.push(field.tangent_angle[i]);
                f_weights.push(field.coherence[i]);
            }
        }
    }
    let field_angle_deg = weighted_mean_angle_deg(&f_angles, &f_weights);
    let mut d_angles = Vec::new();
    let mut d_weights = Vec::new();
    for &(x, y) in &trunk {
        let i = y * cw + x;
        d_angles.push(field.tangent_angle[i]);
        d_weights.push(field.coherence[i]);
    }
    let diameter_angle_deg = weighted_mean_angle_deg(&d_angles, &d_weights);
    let segments = order_skeleton(&skel, cw, ch);
    let mut seg_lens: Vec<usize> = segments.iter().map(|p| p.len()).collect();
    seg_lens.sort_unstable_by(|a, b| b.cmp(a));
    let path_count = seg_lens
        .iter()
        .enumerate()
        .filter(|(i, len)| *i == 0 || **len >= spur_prune_min_px)
        .count();
    let shift = |(x, y): (usize, usize)| (x + cx0, y + cy0);
    let diameter_points: Vec<(usize, usize)> = trunk.iter().map(|&p| shift(p)).collect();
    let fine_points: Vec<(usize, usize)> = fine_points.iter().map(|&p| shift(p)).collect();
    let coarse_points: Vec<(usize, usize)> = coarse_points.iter().map(|&p| shift(p)).collect();
    let bbox_global = [bbox[0], bbox[1], bbox[2], bbox[3]];
    Some(TraceOutput {
        diameter_points,
        diameter_radii: trunk_radii,
        fine_points,
        fine_radii,
        coarse_points,
        coarse_radii,
        base_radius,
        mean_color: mean_srgb(&crop_rgba, &crop_mask, cw, ch),
        field_angle_deg,
        diameter_angle_deg,
        path_count,
        bbox: bbox_global,
        mask_pixels,
    })
}

fn req_string(args: &Value, key: &str) -> Result<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            crate::tools::err_detail!(InvalidArgument, format!("缺少必填字符串参数 {key}"))
        })
}

fn opt_usize(args: &Value, key: &str) -> Result<Option<usize>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_u64() {
            Some(n) => Ok(Some(n as usize)),
            None => Err(crate::tools::err_detail!(
                InvalidArgument,
                format!("参数 {key} 须为非负整数")
            )),
        },
    }
}

fn opt_f64(args: &Value, key: &str) -> Result<Option<f64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_f64() {
            Some(n) => Ok(Some(n)),
            None => Err(crate::tools::err_detail!(
                InvalidArgument,
                format!("参数 {key} 须为数字")
            )),
        },
    }
}

pub(super) fn read_reference_trace_region(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let image_path = req_string(args, "image_path")?;
    let mask_path = args
        .get("mask_path")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let polygon_raw = args.get("polygon");
    let polygon_given = polygon_raw.is_some_and(|p| !p.is_null());
    match (&mask_path, polygon_given) {
        (Some(_), true) => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "mask_path 与 polygon 二选一：同时给两者时不知道用哪块掩膜"
            ));
        }
        (None, false) => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "mask_path 与 polygon 必须给一个：工具不做颜色分割，掩膜须由调用方显式给出"
            ));
        }
        _ => {}
    }
    let tensor_radius = opt_usize(args, "tensor_radius")?.unwrap_or(2);
    let dp_eps_fine = opt_f64(args, "dp_eps_fine")?.unwrap_or(2.0);
    if dp_eps_fine.is_nan() || dp_eps_fine <= 0.0 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "dp_eps_fine 须大于 0"
        ));
    }
    let spur_prune_min_px = opt_usize(args, "spur_prune_min_px")?.unwrap_or(25);
    let cap = crate::file_source::max_upload_bytes();
    let root = ctx.workspace.root_path();
    let (image_bytes, _) = crate::file_source::resolve_local_path(&image_path, root, cap)?;
    let (iw, ih, image_rgba) = yanshi_render::png::decode_png(&image_bytes).ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "image_path 不是可解码的 8 位非交错 RGB/RGBA PNG"
        )
    })?;
    let (iw, ih) = (iw as usize, ih as usize);
    let mask = if let Some(mp) = &mask_path {
        let (mask_bytes, _) = crate::file_source::resolve_local_path(mp, root, cap)?;
        let (mw, mh, mask_rgba) = yanshi_render::png::decode_png(&mask_bytes).ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                "mask_path 不是可解码的 8 位非交错 RGB/RGBA PNG"
            )
        })?;
        if mw as usize != iw || mh as usize != ih {
            crate::tools::bail_invalid!(
                "mask_path 尺寸 {}×{} 与 image_path 尺寸 {}×{} 不一致",
                mw,
                mh,
                iw,
                ih
            );
        }
        mask_from_rgba(&mask_rgba, iw, ih)
    } else {
        let arr = polygon_raw.and_then(Value::as_array).ok_or_else(|| {
            crate::tools::err_detail!(InvalidArgument, "polygon 须为 [[x, y], …] 数组")
        })?;
        let mut polygon: Vec<(f64, f64)> = Vec::new();
        for pt in arr {
            let pair = pt.as_array().ok_or_else(|| {
                crate::tools::err_detail!(InvalidArgument, "polygon 的每一点须为 [x, y]")
            })?;
            if pair.len() != 2 {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "polygon 的每一点须恰为 [x, y] 两数"
                ));
            }
            let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "polygon 的坐标须为数字"
                ));
            };
            polygon.push((x, y));
        }
        if polygon.len() < 3 {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "polygon 至少需要 3 个点"
            ));
        }
        fill_polygon(&polygon, iw, ih)
    };
    let out = trace_region(
        &image_rgba,
        iw,
        ih,
        &mask,
        tensor_radius,
        dp_eps_fine as f32,
        spur_prune_min_px,
    )
    .ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "掩膜内没有可提取的骨架：掩膜为空、最大连通域为空或骨架退化（直径路径不足 2 点）"
        )
    })?;
    let pts = |ps: &[(usize, usize)]| -> Vec<Value> {
        ps.iter()
            .map(|&(x, y)| json!([x, y]))
            .collect::<Vec<Value>>()
    };
    let radii = |rs: &[f32]| -> Vec<Value> {
        rs.iter()
            .map(|&r| json!(((r * 100.0).round() / 100.0)))
            .collect::<Vec<Value>>()
    };
    let round1 = |v: f32| -> f64 { ((v * 10.0).round() / 10.0) as f64 };
    let round2 = |v: f32| -> f64 { ((v * 100.0).round() / 100.0) as f64 };
    Ok(json!({
        "ok": true,
        "image": {"path": image_path, "width": iw, "height": ih},
        "mask": {
            "source": if mask_path.is_some() { "mask_path" } else { "polygon" },
            "pixels": out.mask_pixels,
            "bbox": out.bbox,
        },
        "diameter_path": {"points": pts(&out.diameter_points), "radii_px": radii(&out.diameter_radii)},
        "centerline_fine": {
            "points": pts(&out.fine_points),
            "radii_px": radii(&out.fine_radii),
            "dp_eps": dp_eps_fine,
        },
        "centerline_coarse": {
            "points": pts(&out.coarse_points),
            "radii_px": radii(&out.coarse_radii),
            "dp_eps": round2(out.base_radius * 0.15),
            "note": "block-in only：粗简化抹掉小幅摆动，不可当精细中轴用",
        },
        "base_radius_px": round2(out.base_radius),
        "mean_srgb": out.mean_color,
        "field_angle_deg": round1(out.field_angle_deg),
        "diameter_angle_deg": round1(out.diameter_angle_deg),
        "path_count": out.path_count,
        "pipeline": {
            "tensor_radius": tensor_radius,
            "dp_eps_fine": dp_eps_fine,
            "dp_eps_coarse": round2(out.base_radius * 0.15),
            "spur_prune_min_px": spur_prune_min_px,
            "crop_pad": tensor_radius + 2,
        },
        "limits": [
            "逐点半径仅量级参考：分叉迂回处噪声大，不可当精确宽度执行",
            "中轴端点按半径内收（细化固有行为）",
            "宽平区域（如柏树顶带）骨架端点不稳定：掩膜形状的共有局限，不是回归",
            "掩膜触及图像边界时，边界处骨架可能被截断",
            "本工具不输出分割、接缝、压感映射：上述量未经验证或已证伪",
            "field_angle_deg 与 diameter_angle_deg 为测量统计，不作方向判定阈值",
        ],
    }))
}

#[cfg(test)]
#[path = "tools_study_tests.rs"]
mod tools_study_tests;
