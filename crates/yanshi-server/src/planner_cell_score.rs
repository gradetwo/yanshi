//! Residual cell scoring for the painting planner (peak-aware, round 4 phase 4).

/// Number of cells along each axis for a `size` grid over a
pub fn grid_shape(width: usize, height: usize, size: usize) -> (usize, usize) {
    if size == 0 || width == 0 || height == 0 {
        return (0, 0);
    }
    (width / size, height / size)
}

/// Row-major index of cell `(ix, iy)` in a grid with `nx` columns.
pub fn cell_index(ix: usize, iy: usize, nx: usize) -> usize {
    iy * nx + ix
}

/// Collect the per-pixel residuals of one cell, row by row, from a
fn cell_pixels(diff: &[f32], width: usize, ix: usize, iy: usize, size: usize) -> Vec<f32> {
    let mut pixels = Vec::with_capacity(size * size);
    for dy in 0..size {
        let row = (iy * size + dy) * width + ix * size;
        pixels.extend_from_slice(&diff[row..row + size]);
    }
    pixels
}

/// Mean cell score: the round-3 planner's score, kept for comparison.
pub fn cell_scores_mean(diff: &[f32], width: usize, height: usize, size: usize) -> Vec<f32> {
    let (nx, ny) = grid_shape(width, height, size);
    if nx == 0 || ny == 0 || diff.len() < width * height {
        return Vec::new();
    }
    let mut scores = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        for ix in 0..nx {
            let pixels = cell_pixels(diff, width, ix, iy, size);
            let sum: f32 = pixels.iter().sum();
            scores.push(sum / pixels.len() as f32);
        }
    }
    scores
}

/// Peak-aware cell score: the 95th percentile (nearest-rank) of the
pub fn cell_scores_p95(diff: &[f32], width: usize, height: usize, size: usize) -> Vec<f32> {
    let (nx, ny) = grid_shape(width, height, size);
    if nx == 0 || ny == 0 || diff.len() < width * height {
        return Vec::new();
    }
    let n = size * size;
    let rank = (95 * n).div_ceil(100) - 1;
    let mut scores = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        for ix in 0..nx {
            let mut pixels = cell_pixels(diff, width, ix, iy, size);
            pixels.sort_by(|a, b| a.total_cmp(b));
            scores.push(pixels[rank]);
        }
    }
    scores
}

/// Cell indices ranked by score descending; ties break by ascending cell
pub fn ranked_cells(scores: &[f32]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..scores.len()).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
    order
}

/// Planner selection: the ranked cells, at most `n`, stopping at the
pub fn select_cells(scores: &[f32], n: usize, cutoff: f32) -> Vec<usize> {
    ranked_cells(scores)
        .into_iter()
        .take(n)
        .take_while(|&idx| scores[idx] >= cutoff)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a row-major diff image from per-cell uniform values.
    fn diff_from_cells(cells: &[f32], nx: usize, size: usize) -> (Vec<f32>, usize, usize) {
        let ny = cells.len() / nx;
        let width = nx * size;
        let height = ny * size;
        let mut diff = vec![0.0; width * height];
        for (idx, &value) in cells.iter().enumerate() {
            let (ix, iy) = (idx % nx, idx / nx);
            for dy in 0..size {
                for dx in 0..size {
                    diff[(iy * size + dy) * width + ix * size + dx] = value;
                }
            }
        }
        (diff, width, height)
    }

    /// The b12 apex pattern, in miniature: a thin-structure cell whose
    #[test]
    fn thin_structure_cell_selected_by_p95_not_by_mean() {
        let size = 4;
        let nx = 4;
        let mut diff = vec![20.0; nx * size * 2 * size];
        diff[0] = 95.0;
        diff[1] = 95.0;
        for dy in 0..size {
            for dx in 0..size {
                if !(dy == 0 && dx < 2) {
                    diff[dy * nx * size + dx] = 5.0;
                }
            }
        }
        for dy in 0..size {
            for dx in 0..size {
                diff[(size + dy) * nx * size + 3 * size + dx] = 60.0;
            }
        }
        let width = nx * size;
        let height = 2 * size;
        let mean = cell_scores_mean(&diff, width, height, size);
        let p95 = cell_scores_p95(&diff, width, height, size);
        assert_eq!(mean.len(), 8);
        assert_eq!(p95.len(), 8);
        assert!((mean[0] - 16.25).abs() < 1e-4, "thin cell mean");
        assert!((p95[0] - 95.0).abs() < f32::EPSILON, "thin cell p95");
        assert!((mean[7] - 60.0).abs() < 1e-4, "broad cell mean");
        assert!((p95[7] - 60.0).abs() < f32::EPSILON, "broad cell p95");
        assert_eq!(select_cells(&mean, 2, 2.0), vec![7, 1]);
        assert_eq!(select_cells(&p95, 2, 2.0), vec![0, 7]);
        assert_eq!(ranked_cells(&mean)[7], 0);
        assert_eq!(ranked_cells(&p95)[0], 0);
    }

    /// The planner grids only the leading prefix: a huge-valued right
    #[test]
    fn grid_drops_partial_edge_strip() {
        let (mut diff, width, height) = diff_from_cells(&[10.0, 30.0], 2, 4);
        assert_eq!((width, height), (8, 4));
        let mut wide = vec![999.0; 10 * 6];
        for y in 0..4 {
            for x in 0..8 {
                wide[y * 10 + x] = diff[y * 8 + x];
            }
        }
        std::mem::swap(&mut diff, &mut wide);
        let mean = cell_scores_mean(&diff, 10, 6, 4);
        let p95 = cell_scores_p95(&diff, 10, 6, 4);
        assert_eq!(mean, vec![10.0, 30.0]);
        assert_eq!(p95, vec![10.0, 30.0]);
    }

    /// Selection obeys both the N-cap and the cutoff, in ranked order.
    #[test]
    fn selection_stops_at_cutoff_and_cap() {
        let scores = vec![50.0, 30.0, 1.5, 40.0];
        assert_eq!(ranked_cells(&scores), vec![0, 3, 1, 2]);
        assert_eq!(select_cells(&scores, 10, 2.0), vec![0, 3, 1]);
        assert_eq!(select_cells(&scores, 2, 2.0), vec![0, 3]);
        assert!(select_cells(&scores, 10, 100.0).is_empty());
    }

    /// Equal scores rank by ascending cell index, deterministically.
    #[test]
    fn ranked_cells_tie_break_is_deterministic() {
        assert_eq!(ranked_cells(&[10.0, 10.0, 5.0]), vec![0, 1, 2]);
        assert_eq!(ranked_cells(&[5.0, 10.0, 10.0]), vec![1, 2, 0]);
    }

    /// A uniform cell scores identically under both rules, so the new
    #[test]
    fn mean_and_p95_agree_on_uniform_cells() {
        let (diff, width, height) = diff_from_cells(&[7.0, 42.0, 0.0], 3, 5);
        assert_eq!(
            cell_scores_mean(&diff, width, height, 5),
            vec![7.0, 42.0, 0.0]
        );
        assert_eq!(
            cell_scores_p95(&diff, width, height, 5),
            vec![7.0, 42.0, 0.0]
        );
    }

    /// Degenerate inputs yield no cells instead of panicking.
    #[test]
    fn degenerate_inputs_yield_no_cells() {
        assert!(cell_scores_mean(&[], 0, 0, 0).is_empty());
        assert!(cell_scores_p95(&[1.0, 2.0], 4, 4, 2).is_empty());
        assert_eq!(grid_shape(3840, 3041, 0), (0, 0));
        assert_eq!(cell_index(43, 39, 80), 39 * 80 + 43);
    }
}
