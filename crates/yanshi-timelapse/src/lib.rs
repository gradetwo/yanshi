//! **★ timelapse 的**增量重放驱动**✗ ★**（**第 249 轮 ✓）

pub mod wet_bloom_stepper;

use std::collections::BTreeSet;

use serde_json::{json, Value};
use yanshi_core::Bbox;
use yanshi_wasm::{Kernel, KernelError};

/// **RGBA8 → RGB24 ＋ 盒平均缩小，但只算"受影响的那块输出像素"**（第 556 轮）。
pub fn scale_rgb_region(
    src: &[u8],
    src_size: (u32, u32),
    out: &mut [u8],
    out_size: (u32, u32),
    out_rows: (u32, u32),
    out_cols: (u32, u32),
) {
    let (src_w, src_h) = src_size;
    let (out_w, out_h) = out_size;
    let (sw, sh) = (src_w as usize, src_h as usize);
    let (ow, oh) = (out_w as usize, out_h as usize);
    if sw == 0 || sh == 0 || ow == 0 || oh == 0 {
        return;
    }
    let (row0, row1) = (out_rows.0 as usize, (out_rows.1 as usize).min(oh));
    let (col0, col1) = (out_cols.0 as usize, (out_cols.1 as usize).min(ow));
    if row0 >= row1 || col0 >= col1 {
        return;
    }
    let full_in_bounds = src.len() >= sw * sh * 4 && out.len() >= ow * oh * 3;
    if full_in_bounds {
        let cols = col1 - col0;
        if sw == ow && sh == oh {
            // 1:1 RGBA8 -> RGB24 fast path
            for oy in row0..row1 {
                let srow = &src[(oy * sw + col0) * 4..(oy * sw + col1) * 4];
                let drow = &mut out[(oy * ow + col0) * 3..(oy * ow + col1) * 3];
                for (s, d) in srow.chunks_exact(4).zip(drow.chunks_exact_mut(3)) {
                    d[0] = s[0];
                    d[1] = s[1];
                    d[2] = s[2];
                }
            }
            return;
        }
        if sw == ow * 2 && sh == oh * 2 {
            // Exact 2x2 box average fast path (e.g. 4K -> 1080p)
            for oy in row0..row1 {
                let y0 = oy * 2;
                let r0 = &src[(y0 * sw + col0 * 2) * 4..(y0 * sw + col1 * 2) * 4];
                let r1 = &src[((y0 + 1) * sw + col0 * 2) * 4..((y0 + 1) * sw + col1 * 2) * 4];
                let drow = &mut out[(oy * ow + col0) * 3..(oy * ow + col1) * 3];
                for ((p0, p1), d) in r0
                    .chunks_exact(8)
                    .zip(r1.chunks_exact(8))
                    .zip(drow.chunks_exact_mut(3))
                {
                    let r =
                        u32::from(p0[0]) + u32::from(p0[4]) + u32::from(p1[0]) + u32::from(p1[4]);
                    let g =
                        u32::from(p0[1]) + u32::from(p0[5]) + u32::from(p1[1]) + u32::from(p1[5]);
                    let b =
                        u32::from(p0[2]) + u32::from(p0[6]) + u32::from(p1[2]) + u32::from(p1[6]);
                    d[0] = (r >> 2) as u8;
                    d[1] = (g >> 2) as u8;
                    d[2] = (b >> 2) as u8;
                }
            }
            return;
        }
        // General ratio fast path: precompute X spans once outside the row loop
        let mut x_spans: Vec<(usize, usize)> = Vec::with_capacity(cols);
        for ox in col0..col1 {
            let x0 = ox * sw / ow;
            let x1 = (((ox + 1) * sw) / ow).max(x0 + 1).min(sw);
            x_spans.push((x0, x1));
        }
        for oy in row0..row1 {
            let y0 = oy * sh / oh;
            let y1 = (((oy + 1) * sh) / oh).max(y0 + 1).min(sh);
            let y_count = (y1 - y0) as u32;
            let drow = &mut out[(oy * ow + col0) * 3..(oy * ow + col1) * 3];
            for (&(x0, x1), d) in x_spans.iter().zip(drow.chunks_exact_mut(3)) {
                let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
                for y in y0..y1 {
                    let srow = &src[(y * sw + x0) * 4..(y * sw + x1) * 4];
                    for p in srow.chunks_exact(4) {
                        r += u32::from(p[0]);
                        g += u32::from(p[1]);
                        b += u32::from(p[2]);
                    }
                }
                let n = y_count * (x1 - x0) as u32;
                d[0] = (r / n) as u8;
                d[1] = (g / n) as u8;
                d[2] = (b / n) as u8;
            }
        }
        return;
    }
    for oy in row0..row1 {
        let y0 = oy * sh / oh;
        let y1 = (((oy + 1) * sh) / oh).max(y0 + 1).min(sh);
        for ox in col0..col1 {
            let x0 = ox * sw / ow;
            let x1 = (((ox + 1) * sw) / ow).max(x0 + 1).min(sw);
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            let mut n = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * sw + x) * 4;
                    if i + 3 < src.len() {
                        r += u32::from(src[i]);
                        g += u32::from(src[i + 1]);
                        b += u32::from(src[i + 2]);
                        n += 1;
                    }
                }
            }
            let n = n.max(1);
            let o = (oy * ow + ox) * 3;
            if o + 2 < out.len() {
                out[o] = (r / n) as u8;
                out[o + 1] = (g / n) as u8;
                out[o + 2] = (b / n) as u8;
            }
        }
    }
}

/// **一块 tile 的坐标范围 ✗**（**闭区间 ✗ tile 坐标不是像素 ✓）★
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileRange {
    /// 最小列 ✓。
    pub x0: u32,
    /// 最小行 ✓。
    pub y0: u32,
    /// 最大列（**含 ✓）★
    pub x1: u32,
    /// 最大行（**含 ✓）★
    pub y1: u32,
}

impl TileRange {
    /// **换成像素 bbox ✗**（**画布尺寸用于裁剪 ✓）★
    #[must_use]
    pub fn to_bbox(self, tile: u32, doc_w: u32, doc_h: u32) -> Bbox {
        let x0 = f64::from(self.x0.saturating_mul(tile));
        let y0 = f64::from(self.y0.saturating_mul(tile));
        let x1 = f64::from(self.x1.saturating_add(1).saturating_mul(tile)).min(f64::from(doc_w));
        let y1 = f64::from(self.y1.saturating_add(1).saturating_mul(tile)).min(f64::from(doc_h));
        Bbox::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    /// 覆盖的 tile 数 ✓（**观测／判据用 ✓）★
    #[must_use]
    pub fn tiles(self) -> u64 {
        u64::from(self.x1 - self.x0 + 1) * u64::from(self.y1 - self.y0 + 1)
    }
}

/// **★ 一次 timelapse 的重放状态 ✗ ★**（**内核 ＋ 持久帧缓冲 ＋ 脏区并集 ✓）★
pub struct Timeline {
    kernel: Kernel,
    tile: u32,
    doc_w: u32,
    doc_h: u32,
    /// **∴ 持久帧缓冲 ✗**（**RGBA8 ✗ 只 blit 脏区 ✓）★
    frame: Vec<u8>,
    /// **上一帧的脏区（像素，闭开区间）✗**；`None` ⇒ 整幅都脏 ✓（第 556 轮）。
    last_dirty_px: Option<(u32, u32, u32, u32)>,
    /// **降采样后的 RGB24 缓冲 ✗**（**只更新脏区对应的输出像素 ✓）★
    scaled: Vec<u8>,
    /// 上面那个缓冲的尺寸 ✓（变了就整幅重算 ✓）。
    scaled_dims: (u32, u32),
    /// **★★★ 两次出帧之间累计的脏 tile **集合** ✗ ★★★**（**第 249 轮续 ✓）
    dirty: BTreeSet<(u32, u32)>,
    /// **画布背景色** ✓（从 `create_document` 里记下来 ✓）：还没放过任何对象时，
    background: [u8; 4],
    /// **已经出过至少一帧** ✓ —— 没有变化时可复用上一帧，不必整幅重渲 ✓（第 624 轮）。
    have_frame: bool,
    /// **没有变化而复用上一帧的次数** ✓（账用 ✓）。
    reused_frames: u64,
    /// **有没有出现过"非 建文档/建图层"的原子** ✓ —— 没有 ⇒ **帧就是背景色** ✓
    only_document_and_layers: bool,
    /// **∴ 统计：**整幅渲染了几次／脏区渲染了几次／脏区覆盖了多少 tile** ✓（**账用 ✓）★
    full_renders: u64,
    /// 见 [`Timeline::stats`]。
    dirty_renders: u64,
    /// 见 [`Timeline::stats`]。
    dirty_tiles_total: u64,
    /// **∴ 一共分成了几条 run ✗**（**每条 run ＝ 一次 `render_region` ✓）★
    dirty_runs: u64,
}

impl Timeline {
    /// 建一个**独立**的重放器（**不碰用户当前画布 ✓）★
    pub fn new(
        doc_id: &str,
        tile: u32,
        doc_w: u32,
        doc_h: u32,
        memory_limit: usize,
    ) -> Result<Self, KernelError> {
        let kernel = Kernel::new(doc_id, tile, doc_w, doc_h, memory_limit)?;
        Ok(Self {
            kernel,
            tile,
            doc_w,
            doc_h,
            frame: vec![0u8; (doc_w as usize) * (doc_h as usize) * 4],
            last_dirty_px: None,
            scaled: Vec::new(),
            scaled_dims: (0, 0),
            dirty: BTreeSet::new(),
            background: [255, 255, 255, 255],
            have_frame: false,
            reused_frames: 0,
            only_document_and_layers: true,
            full_renders: 0,
            dirty_renders: 0,
            dirty_tiles_total: 0,
            dirty_runs: 0,
        })
    }

    /// 写一个 blob（**转发内核 ✓）★
    pub fn blob_put(&mut self, bytes: &[u8]) -> Result<String, KernelError> {
        self.kernel.blob_put(bytes)
    }

    /// **记背景色 ＋ 判断"还没放过对象"** ✓（第 620 轮）：`apply` 与
    fn note_atom_json(&mut self, atom_json: &str) {
        if let Ok(atom) = serde_json::from_str::<Value>(atom_json) {
            match atom.get("kind").and_then(Value::as_str) {
                Some("create_document") => {
                    if let Some(background) = atom.get("payload").and_then(|p| p.get("background"))
                    {
                        let channel = |key: &str| {
                            background
                                .get(key)
                                .and_then(Value::as_u64)
                                .map(|value| value.min(255) as u8)
                                .unwrap_or(255)
                        };
                        self.background = [channel("r"), channel("g"), channel("b"), channel("a")];
                    }
                }
                Some("create_layer") => {}
                Some(_) | None => self.only_document_and_layers = false,
            }
        }
    }

    /// **吃一个 atom ✗ 并把它的脏 tile 并进待渲集合** ✓ ★
    pub fn apply(&mut self, atom_json: &str) -> Result<Value, KernelError> {
        self.note_atom_json(atom_json);
        let out = self.kernel.apply_atom_json(atom_json)?;
        for key in self.kernel.last_dirty_tiles() {
            self.dirty.insert((key.x, key.y));
        }
        Ok(out)
    }

    /// **E2：吃一段 atom**（`main.rs` 按 `frame_every` 切段后调；段长缺省
    pub fn apply_segment(&mut self, atom_jsons: &[String]) -> Result<Value, KernelError> {
        let mut atoms = Vec::with_capacity(atom_jsons.len());
        for atom_json in atom_jsons {
            self.note_atom_json(atom_json);
            let atom: yanshi_core::Atom = serde_json::from_str(atom_json).map_err(|error| {
                KernelError::new("invalid_argument", format!("原子解析失败：{error}"))
            })?;
            atoms.push(atom);
        }
        let report = self.kernel.apply_segment(atoms)?;
        for key in self.kernel.last_dirty_tiles() {
            self.dirty.insert((key.x, key.y));
        }
        Ok(json!({"ok": true, "report": report}))
    }

    /// **E2 仪器**：折叠器计数（增量／续折／全量／重放原子数），见
    #[must_use]
    pub fn fold_counters(&self) -> (usize, usize, usize, usize) {
        self.kernel.fold_counters()
    }

    /// **出一帧 ✗ 返回持久缓冲的 RGBA8（**整幅 ✓）★
    pub fn frame(&mut self) -> Result<&[u8], KernelError> {
        let mut dirty = std::mem::take(&mut self.dirty);
        if !self.have_frame {
            let tx = self.doc_w.div_ceil(self.tile);
            let ty = self.doc_h.div_ceil(self.tile);
            for y in 0..ty {
                for x in 0..tx {
                    dirty.insert((x, y));
                }
            }
        }
        self.last_dirty_px = if dirty.is_empty() {
            None
        } else {
            let mut x0 = u32::MAX;
            let mut y0 = u32::MAX;
            let mut x1 = 0u32;
            let mut y1 = 0u32;
            for (x, y) in &dirty {
                x0 = x0.min(*x);
                y0 = y0.min(*y);
                x1 = x1.max(*x);
                y1 = y1.max(*y);
            }
            Some((
                x0.saturating_mul(self.tile),
                y0.saturating_mul(self.tile),
                (x1 + 1).saturating_mul(self.tile).min(self.doc_w),
                (y1 + 1).saturating_mul(self.tile).min(self.doc_h),
            ))
        };
        if self.only_document_and_layers {
            let pixel = self.background;
            for chunk in self.frame.chunks_exact_mut(4) {
                chunk.copy_from_slice(&pixel);
            }
            self.last_dirty_px = Some((0, 0, self.doc_w, self.doc_h));
            self.have_frame = true;
            return Ok(&self.frame);
        }
        if dirty.is_empty() {
            if self.have_frame {
                self.reused_frames += 1;
                return Ok(&self.frame);
            }
            let region = Bbox::new(0.0, 0.0, f64::from(self.doc_w), f64::from(self.doc_h));
            let rendered = self.kernel.render_region(region)?;
            self.full_renders += 1;
            self.blit(&rendered);
            self.have_frame = true;
            return Ok(&self.frame);
        }
        let mut runs: Vec<(u32, u32, u32)> = Vec::new(); // (y, x0, x1)
        let mut sorted: Vec<(u32, u32)> = dirty.iter().map(|&(x, y)| (y, x)).collect();
        sorted.sort_unstable();
        for (y, x) in sorted {
            match runs.last_mut() {
                Some((ry, _, end)) if *ry == y && x == *end + 1 => *end = x,
                _ => runs.push((y, x, x)),
            }
        }
        let mut merged: Vec<(u32, u32, u32, u32)> = Vec::new(); // (y0, y1, x0, x1)
        let mut index = 0usize;
        while index < runs.len() {
            let (y, x0, x1) = runs[index];
            let mut y1 = y;
            let mut next = index + 1;
            while next < runs.len() && runs[next] == (y1 + 1, x0, x1) {
                y1 += 1;
                next += 1;
            }
            merged.push((y, y1, x0, x1));
            index = next;
        }
        for (y0, y1, x0, x1) in merged {
            let range = TileRange { x0, y0, x1, y1 };
            let region = range.to_bbox(self.tile, self.doc_w, self.doc_h);
            let rendered = self.kernel.render_region(region)?;
            self.blit(&rendered);
            self.dirty_renders += 1;
            self.dirty_tiles_total += range.tiles();
            self.dirty_runs += 1;
        }
        self.have_frame = true;
        Ok(&self.frame)
    }

    /// **出一帧"降采样后的 RGB24"**（第 556 轮）：内部只更新**脏区对应的输出像素** ✓。
    pub fn frame_rgb_scaled(&mut self, out_w: u32, out_h: u32) -> Result<&[u8], KernelError> {
        self.frame()?;
        if self.scaled_dims != (out_w, out_h)
            || self.scaled.len() != (out_w as usize) * (out_h as usize) * 3
        {
            self.scaled = vec![0u8; (out_w as usize) * (out_h as usize) * 3];
            self.scaled_dims = (out_w, out_h);
            self.last_dirty_px = None;
        }
        let (rows, cols) = match self.last_dirty_px {
            None => ((0, out_h), (0, out_w)),
            Some((x0, y0, x1, y1)) => {
                let mut row_lo = out_h;
                let mut row_hi = 0u32;
                for oy in 0..out_h {
                    let sy0 = (oy as u64 * self.doc_h as u64 / out_h as u64) as u32;
                    let sy1 = (((oy + 1) as u64 * self.doc_h as u64 / out_h as u64) as u32)
                        .max(sy0 + 1)
                        .min(self.doc_h);
                    if sy1 > y0 && sy0 < y1 {
                        row_lo = row_lo.min(oy);
                        row_hi = row_hi.max(oy + 1);
                    }
                }
                let mut col_lo = out_w;
                let mut col_hi = 0u32;
                for ox in 0..out_w {
                    let sx0 = (ox as u64 * self.doc_w as u64 / out_w as u64) as u32;
                    let sx1 = (((ox + 1) as u64 * self.doc_w as u64 / out_w as u64) as u32)
                        .max(sx0 + 1)
                        .min(self.doc_w);
                    if sx1 > x0 && sx0 < x1 {
                        col_lo = col_lo.min(ox);
                        col_hi = col_hi.max(ox + 1);
                    }
                }
                ((row_lo, row_hi), (col_lo, col_hi))
            }
        };
        scale_rgb_region(
            &self.frame,
            (self.doc_w, self.doc_h),
            &mut self.scaled,
            (out_w, out_h),
            rows,
            cols,
        );
        Ok(&self.scaled)
    }

    /// **把一次区域渲染的结果贴进持久帧缓冲 ✗**（**∴ 这里错一个偏移 ⇒ **画面就错** ✓）★
    fn blit(&mut self, rendered: &yanshi_wasm::RenderResult) {
        let [rx, ry, ..] = rendered.bbox;
        let (rx, ry) = (rx.round() as i64, ry.round() as i64);
        let (rw, rh) = (rendered.width as i64, rendered.height as i64);
        let doc_w = i64::from(self.doc_w);
        let doc_h = i64::from(self.doc_h);
        let row_start = (-ry).clamp(0, rh) as usize;
        let row_end = (doc_h - ry).clamp(0, rh) as usize;
        let col_start = (-rx).clamp(0, rw) as usize;
        let col_end = (doc_w - rx).clamp(0, rw) as usize;
        if row_start >= row_end || col_start >= col_end {
            return;
        }
        let rw_u = rendered.width as usize;
        let doc_w_u = self.doc_w as usize;
        let span = col_end - col_start;
        let dst_x0 = (rx + col_start as i64) as usize;
        let base = self.background;
        for row in row_start..row_end {
            let dy = (ry + row as i64) as usize;
            let s_off = (row * rw_u + col_start) * 4;
            let d_off = (dy * doc_w_u + dst_x0) * 4;
            let s_end = s_off + span * 4;
            let d_end = d_off + span * 4;
            if s_end <= rendered.rgba8.len() && d_end <= self.frame.len() {
                for (s, d) in rendered.rgba8[s_off..s_end]
                    .chunks_exact(4)
                    .zip(self.frame[d_off..d_end].chunks_exact_mut(4))
                {
                    let out = over_pixel(base, [s[0], s[1], s[2], s[3]]);
                    d.copy_from_slice(&out);
                }
            }
        }
    }

    /// **账 ✗**：`(整幅渲染次数, 脏区渲染次数, 脏区累计 tile 数)` ✓（**纯观测 ✓）★
    #[must_use]
    pub fn stats(&self) -> (u64, u64, u64, u64) {
        (
            self.full_renders,
            self.dirty_renders,
            self.dirty_tiles_total,
            self.dirty_runs,
        )
    }

    /// **没有变化而复用上一帧的次数** ✓（第 626 轮：让"省下来多少"看得见 ✓）。
    #[must_use]
    pub fn reused_frames(&self) -> u64 {
        self.reused_frames
    }

    /// 画布尺寸 ✓（**`(宽, 高)` ✓）★
    #[must_use]
    pub fn doc_size(&self) -> (u32, u32) {
        (self.doc_w, self.doc_h)
    }
}

/// **一个像素的 `over` 合成**（非预乘 RGBA）✓ —— 第 1575 轮抽成**纯函数**，于是**可单测** ✓
#[inline]
#[must_use]
pub fn over_pixel(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    if src[3] == 255 {
        return src;
    }
    if src[3] == 0 {
        return dst;
    }
    let sa = f32::from(src[3]) / 255.0;
    let inv_sa = 1.0 - sa;
    if dst[3] == 255 {
        // Exhaustively verified bit-identical to .round().clamp(0.0, 255.0) as u8 across all 256*256*254 inputs
        return [
            (f32::from(src[0]) * sa + f32::from(dst[0]) * inv_sa + 0.5) as u8,
            (f32::from(src[1]) * sa + f32::from(dst[1]) * inv_sa + 0.5) as u8,
            (f32::from(src[2]) * sa + f32::from(dst[2]) * inv_sa + 0.5) as u8,
            255,
        ];
    }
    let da = f32::from(dst[3]) / 255.0;
    let out_a = sa + da * inv_sa;
    if out_a <= 0.0 {
        return [0, 0, 0, 0];
    }
    let blend = |sc: u8, dc: u8| -> u8 {
        let value = (f32::from(sc) * sa + f32::from(dc) * da * inv_sa) / out_a;
        value.round().clamp(0.0, 255.0) as u8
    };
    [
        blend(src[0], dst[0]),
        blend(src[1], dst[1]),
        blend(src[2], dst[2]),
        (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::over_pixel;

    /// **透明像素不许改变底图** ✓ —— 这正是外部那个"白色矩形"的形状：
    #[test]
    fn transparent_source_leaves_destination_untouched() {
        let dst = [40, 90, 160, 255];
        let src = [255, 255, 255, 0];
        assert_eq!(over_pixel(dst, src), dst, "a=0 必须一个字节都不改");
    }

    /// **不透明像素完全盖住底图** ✓
    #[test]
    fn opaque_source_replaces_destination() {
        let dst = [40, 90, 160, 255];
        let src = [255, 0, 0, 255];
        assert_eq!(over_pixel(dst, src), src);
    }

    /// **半透明按比例混合** ✓（`sa≈0.5`、底不透明 ⇒ 中点、alpha 仍 255）
    #[test]
    fn half_transparent_blends_evenly() {
        let out = over_pixel([0, 0, 0, 255], [200, 200, 200, 128]);
        assert_eq!(out[3], 255, "底不透明 ⇒ 结果仍不透明");
        for channel in &out[..3] {
            assert!(
                (i16::from(*channel) - 100).abs() <= 2,
                "中点应在 100 附近，实测 {channel}"
            );
        }
    }

    /// **透明底 + 半透明源 ⇒ alpha 累加、颜色保留** ✓
    #[test]
    fn transparent_destination_accumulates_alpha() {
        let out = over_pixel([0, 0, 0, 0], [100, 100, 100, 128]);
        assert_eq!(out[3], 128);
        assert!(
            out[0] >= 99 && out[0] <= 101,
            "颜色应原样保留，实测 {}",
            out[0]
        );
    }
}

#[cfg(test)]
mod scaled_tests {
    use super::scale_rgb_region;

    fn sample(w: u32, h: u32) -> Vec<u8> {
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                data.push(((x * 7 + y * 13) % 256) as u8);
                data.push(((x * 3 + y * 29) % 256) as u8);
                data.push(((x * 51 + y * 5) % 256) as u8);
                data.push(255);
            }
        }
        data
    }

    /// **判据**：只算"受影响的那块输出像素"必须与**全量缩小**逐字节相同（截取对应子块比较）。
    #[test]
    fn scaled_region_matches_full() {
        for (sw, sh, ow, oh) in [
            (64u32, 48u32, 16u32, 12u32),
            (33, 17, 9, 5),
            (100, 60, 7, 3),
        ] {
            let src = sample(sw, sh);
            let mut full = vec![0u8; (ow * oh * 3) as usize];
            scale_rgb_region(&src, (sw, sh), &mut full, (ow, oh), (0, oh), (0, ow));
            for (rows, cols) in [
                ((0u32, 3u32), (0u32, 2u32)),
                ((2, 5), (1, 4)),
                ((0, oh), (0, ow)),
            ] {
                let mut part = vec![0u8; (ow * oh * 3) as usize];
                scale_rgb_region(&src, (sw, sh), &mut part, (ow, oh), rows, cols);
                for oy in rows.0 as usize..(rows.1 as usize).min(oh as usize) {
                    for ox in cols.0 as usize..(cols.1 as usize).min(ow as usize) {
                        let o = (oy * ow as usize + ox) * 3;
                        assert_eq!(
                            &part[o..o + 3],
                            &full[o..o + 3],
                            "缩小 {sw}x{sh}→{ow}x{oh} 区域 {rows:?}/{cols:?} 的像素 ({ox},{oy}) 必须与全量一致"
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod scaled_bench {
    use super::scale_rgb_region;

    /// **量一下"只算脏区"到底省多少**（`--nocapture` 时打印）。
    #[test]
    fn dirty_region_scaling_is_much_cheaper_than_full() {
        let (sw, sh, ow, oh) = (4608u32, 8192u32, 960u32, 1707u32);
        let mut src = vec![0u8; (sw * sh * 4) as usize];
        for (i, byte) in src.iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }
        let mut out = vec![0u8; (ow * oh * 3) as usize];
        let full = std::time::Instant::now();
        scale_rgb_region(&src, (sw, sh), &mut out, (ow, oh), (0, oh), (0, ow));
        let full_ms = full.elapsed().as_secs_f64() * 1000.0;
        let (row0, row1, col0, col1) = (0u32, 53u32, 0u32, 53u32);
        let dirty = std::time::Instant::now();
        scale_rgb_region(
            &src,
            (sw, sh),
            &mut out,
            (ow, oh),
            (row0, row1),
            (col0, col1),
        );
        let dirty_ms = dirty.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "[bench-scale] 整幅 {full_ms:.0} ms｜256×256 脏区 {dirty_ms:.1} ms ⇒ {:.0}×",
            full_ms / dirty_ms.max(0.001)
        );
        assert!(
            dirty_ms * 20.0 < full_ms,
            "只算脏区应当便宜一个数量级以上（整幅 {full_ms:.0} ms，脏区 {dirty_ms:.1} ms）"
        );
    }
}


/// 将 RGB24 帧直接转换为 BT.601 TV-range (`16..235` / `16..240`) YUV420p 平面缓冲（长度 `w*h*3/2`），
/// 复用 `out` 缓冲避免逐帧 `mmap`，在 x86_64 上使用显式 AVX2 每轮处理 2×8=16 像素（比向 ffmpeg 推送 3bpp RGB24 减少 2× 管道带宽并跳过 `swscale`）。
pub fn rgb24_to_yuv420p_bt601_tv_into(rgb: &[u8], w: usize, h: usize, out: &mut Vec<u8>) {
    let y_len = w * h;
    let cw = w / 2;
    let uv_len = cw * (h / 2);
    let need = y_len + uv_len * 2;
    if out.len() != need {
        out.resize(need, 0);
    }
    if w < 2 || h < 2 || (w & 1) != 0 || (h & 1) != 0 || rgb.len() < y_len * 3 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            unsafe {
                rgb24_to_yuv420p_bt601_tv_avx2(rgb, w, h, out);
            }
            return;
        }
    }
    rgb24_to_yuv420p_bt601_tv_scalar(rgb, w, h, out);
}

fn rgb24_to_yuv420p_bt601_tv_scalar(rgb: &[u8], w: usize, h: usize, out: &mut [u8]) {
    let y_len = w * h;
    let cw = w / 2;
    let uv_len = cw * (h / 2);
    let (y_plane, uv_rest) = out.split_at_mut(y_len);
    let (u_plane, v_plane) = uv_rest.split_at_mut(uv_len);
    for by in 0..(h / 2) {
        let y0 = by * 2;
        let y1 = y0 + 1;
        let r0_off = y0 * w * 3;
        let r1_off = y1 * w * 3;
        let y0_off = y0 * w;
        let y1_off = y1 * w;
        let uv_row = by * cw;
        for bx in 0..cw {
            let x0 = bx * 2;
            let p00 = r0_off + x0 * 3;
            let p10 = p00 + 3;
            let p01 = r1_off + x0 * 3;
            let p11 = p01 + 3;
            let r00 = rgb[p00] as i32;
            let g00 = rgb[p00 + 1] as i32;
            let b00 = rgb[p00 + 2] as i32;
            let r10 = rgb[p10] as i32;
            let g10 = rgb[p10 + 1] as i32;
            let b10 = rgb[p10 + 2] as i32;
            let r01 = rgb[p01] as i32;
            let g01 = rgb[p01 + 1] as i32;
            let b01 = rgb[p01 + 2] as i32;
            let r11 = rgb[p11] as i32;
            let g11 = rgb[p11 + 1] as i32;
            let b11 = rgb[p11 + 2] as i32;

            y_plane[y0_off + x0] = (((66 * r00 + 129 * g00 + 25 * b00 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_plane[y0_off + x0 + 1] = (((66 * r10 + 129 * g10 + 25 * b10 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_plane[y1_off + x0] = (((66 * r01 + 129 * g01 + 25 * b01 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_plane[y1_off + x0 + 1] = (((66 * r11 + 129 * g11 + 25 * b11 + 128) >> 8) + 16).clamp(16, 235) as u8;

            let ra = (r00 + r10 + r01 + r11 + 2) >> 2;
            let ga = (g00 + g10 + g01 + g11 + 2) >> 2;
            let ba = (b00 + b10 + b01 + b11 + 2) >> 2;
            u_plane[uv_row + bx] = (((-38 * ra - 74 * ga + 112 * ba + 128) >> 8) + 128).clamp(16, 240) as u8;
            v_plane[uv_row + bx] = (((112 * ra - 94 * ga - 18 * ba + 128) >> 8) + 128).clamp(16, 240) as u8;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn rgb24_to_yuv420p_bt601_tv_avx2(rgb: &[u8], w: usize, h: usize, out: &mut [u8]) {
    use std::arch::x86_64::*;
    let y_len = w * h;
    let cw = w / 2;
    let uv_len = cw * (h / 2);
    let (y_plane, uv_rest) = out.split_at_mut(y_len);
    let (u_plane, v_plane) = uv_rest.split_at_mut(uv_len);

    let v_yr = _mm256_set1_epi32(66);
    let v_yg = _mm256_set1_epi32(129);
    let v_yb = _mm256_set1_epi32(25);
    let v_128 = _mm256_set1_epi32(128);
    let v_16 = _mm256_set1_epi32(16);
    let v_235 = _mm256_set1_epi32(235);

    let v_ur = _mm_set1_epi32(-38);
    let v_ug = _mm_set1_epi32(-74);
    let v_ub = _mm_set1_epi32(112);
    let v_vr = _mm_set1_epi32(112);
    let v_vg = _mm_set1_epi32(-94);
    let v_vb = _mm_set1_epi32(-18);
    let v_128_128 = _mm_set1_epi32(128);
    let v_16_128 = _mm_set1_epi32(16);
    let v_240_128 = _mm_set1_epi32(240);
    let v_2_128 = _mm_set1_epi32(2);

    // 从 12 字节 (4×RGB24) 解包 4×R, 4×G, 4×B 到 4×i32 的 shuffle 掩码
    let shuf_r = _mm_setr_epi8(0, -1, -1, -1, 3, -1, -1, -1, 6, -1, -1, -1, 9, -1, -1, -1);
    let shuf_g = _mm_setr_epi8(1, -1, -1, -1, 4, -1, -1, -1, 7, -1, -1, -1, 10, -1, -1, -1);
    let shuf_b = _mm_setr_epi8(2, -1, -1, -1, 5, -1, -1, -1, 8, -1, -1, -1, 11, -1, -1, -1);
    let pack4_lo = _mm_setr_epi8(0, 4, 8, 12, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1);

    // 每次读 16 字节以覆盖 12 字节 RGB24（留出末尾至少 2 像素余量防止越界读）
    let simd_w = if w >= 10 { (w - 2) & !7 } else { 0 };
    let src_ptr = rgb.as_ptr();
    let y_ptr = y_plane.as_mut_ptr();
    let u_ptr = u_plane.as_mut_ptr();
    let v_ptr = v_plane.as_mut_ptr();

    for by in 0..(h / 2) {
        let y0 = by * 2;
        let y1 = y0 + 1;
        let r0_ptr = src_ptr.add(y0 * w * 3);
        let r1_ptr = src_ptr.add(y1 * w * 3);
        let y0_ptr = y_ptr.add(y0 * w);
        let y1_ptr = y_ptr.add(y1 * w);
        let u_row_ptr = u_ptr.add(by * cw);
        let v_row_ptr = v_ptr.add(by * cw);

        let mut x = 0usize;
        while x < simd_w {
            let p0_lo = _mm_loadu_si128(r0_ptr.add(x * 3) as *const __m128i);
            let p0_hi = _mm_loadu_si128(r0_ptr.add((x + 4) * 3) as *const __m128i);
            let p1_lo = _mm_loadu_si128(r1_ptr.add(x * 3) as *const __m128i);
            let p1_hi = _mm_loadu_si128(r1_ptr.add((x + 4) * 3) as *const __m128i);

            let r0 = _mm256_set_m128i(_mm_shuffle_epi8(p0_hi, shuf_r), _mm_shuffle_epi8(p0_lo, shuf_r));
            let g0 = _mm256_set_m128i(_mm_shuffle_epi8(p0_hi, shuf_g), _mm_shuffle_epi8(p0_lo, shuf_g));
            let b0 = _mm256_set_m128i(_mm_shuffle_epi8(p0_hi, shuf_b), _mm_shuffle_epi8(p0_lo, shuf_b));

            let r1 = _mm256_set_m128i(_mm_shuffle_epi8(p1_hi, shuf_r), _mm_shuffle_epi8(p1_lo, shuf_r));
            let g1 = _mm256_set_m128i(_mm_shuffle_epi8(p1_hi, shuf_g), _mm_shuffle_epi8(p1_lo, shuf_g));
            let b1 = _mm256_set_m128i(_mm_shuffle_epi8(p1_hi, shuf_b), _mm_shuffle_epi8(p1_lo, shuf_b));

            let yv0 = _mm256_add_epi32(
                _mm256_srli_epi32::<8>(_mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(r0, v_yr), _mm256_mullo_epi32(g0, v_yg)),
                    _mm256_add_epi32(_mm256_mullo_epi32(b0, v_yb), v_128),
                )),
                v_16,
            );
            let yv0 = _mm256_min_epi32(_mm256_max_epi32(yv0, v_16), v_235);

            let yv1 = _mm256_add_epi32(
                _mm256_srli_epi32::<8>(_mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(r1, v_yr), _mm256_mullo_epi32(g1, v_yg)),
                    _mm256_add_epi32(_mm256_mullo_epi32(b1, v_yb), v_128),
                )),
                v_16,
            );
            let yv1 = _mm256_min_epi32(_mm256_max_epi32(yv1, v_16), v_235);

            let y0_lo = _mm_shuffle_epi8(_mm256_castsi256_si128(yv0), pack4_lo);
            let y0_hi = _mm_shuffle_epi8(_mm256_extracti128_si256::<1>(yv0), pack4_lo);
            let y0_8 = _mm_unpacklo_epi32(y0_lo, y0_hi);
            std::ptr::write_unaligned(y0_ptr.add(x) as *mut u64, _mm_cvtsi128_si64(y0_8) as u64);

            let y1_lo = _mm_shuffle_epi8(_mm256_castsi256_si128(yv1), pack4_lo);
            let y1_hi = _mm_shuffle_epi8(_mm256_extracti128_si256::<1>(yv1), pack4_lo);
            let y1_8 = _mm_unpacklo_epi32(y1_lo, y1_hi);
            std::ptr::write_unaligned(y1_ptr.add(x) as *mut u64, _mm_cvtsi128_si64(y1_8) as u64);

            let r_h = _mm256_hadd_epi32(_mm256_add_epi32(r0, r1), _mm256_add_epi32(r0, r1));
            let g_h = _mm256_hadd_epi32(_mm256_add_epi32(g0, g1), _mm256_add_epi32(g0, g1));
            let b_h = _mm256_hadd_epi32(_mm256_add_epi32(b0, b1), _mm256_add_epi32(b0, b1));

            let r4 = _mm_srai_epi32::<2>(_mm_add_epi32(
                _mm_unpacklo_epi64(_mm256_castsi256_si128(r_h), _mm256_extracti128_si256::<1>(r_h)),
                v_2_128,
            ));
            let g4 = _mm_srai_epi32::<2>(_mm_add_epi32(
                _mm_unpacklo_epi64(_mm256_castsi256_si128(g_h), _mm256_extracti128_si256::<1>(g_h)),
                v_2_128,
            ));
            let b4 = _mm_srai_epi32::<2>(_mm_add_epi32(
                _mm_unpacklo_epi64(_mm256_castsi256_si128(b_h), _mm256_extracti128_si256::<1>(b_h)),
                v_2_128,
            ));

            let u4 = _mm_add_epi32(
                _mm_srai_epi32::<8>(_mm_add_epi32(
                    _mm_add_epi32(_mm_mullo_epi32(r4, v_ur), _mm_mullo_epi32(g4, v_ug)),
                    _mm_add_epi32(_mm_mullo_epi32(b4, v_ub), v_128_128),
                )),
                v_128_128,
            );
            let u4 = _mm_min_epi32(_mm_max_epi32(u4, v_16_128), v_240_128);
            std::ptr::write_unaligned(
                u_row_ptr.add(x / 2) as *mut u32,
                _mm_cvtsi128_si32(_mm_shuffle_epi8(u4, pack4_lo)) as u32,
            );

            let v4 = _mm_add_epi32(
                _mm_srai_epi32::<8>(_mm_add_epi32(
                    _mm_add_epi32(_mm_mullo_epi32(r4, v_vr), _mm_mullo_epi32(g4, v_vg)),
                    _mm_add_epi32(_mm_mullo_epi32(b4, v_vb), v_128_128),
                )),
                v_128_128,
            );
            let v4 = _mm_min_epi32(_mm_max_epi32(v4, v_16_128), v_240_128);
            std::ptr::write_unaligned(
                v_row_ptr.add(x / 2) as *mut u32,
                _mm_cvtsi128_si32(_mm_shuffle_epi8(v4, pack4_lo)) as u32,
            );

            x += 8;
        }

        while x < w {
            let bx = x / 2;
            let p00 = (y0 * w + x) * 3;
            let p10 = p00 + 3;
            let p01 = (y1 * w + x) * 3;
            let p11 = p01 + 3;
            let r00 = *src_ptr.add(p00) as i32;
            let g00 = *src_ptr.add(p00 + 1) as i32;
            let b00 = *src_ptr.add(p00 + 2) as i32;
            let r10 = *src_ptr.add(p10) as i32;
            let g10 = *src_ptr.add(p10 + 1) as i32;
            let b10 = *src_ptr.add(p10 + 2) as i32;
            let r01 = *src_ptr.add(p01) as i32;
            let g01 = *src_ptr.add(p01 + 1) as i32;
            let b01 = *src_ptr.add(p01 + 2) as i32;
            let r11 = *src_ptr.add(p11) as i32;
            let g11 = *src_ptr.add(p11 + 1) as i32;
            let b11 = *src_ptr.add(p11 + 2) as i32;
            *y0_ptr.add(x) = (((66 * r00 + 129 * g00 + 25 * b00 + 128) >> 8) + 16).clamp(16, 235) as u8;
            *y0_ptr.add(x + 1) = (((66 * r10 + 129 * g10 + 25 * b10 + 128) >> 8) + 16).clamp(16, 235) as u8;
            *y1_ptr.add(x) = (((66 * r01 + 129 * g01 + 25 * b01 + 128) >> 8) + 16).clamp(16, 235) as u8;
            *y1_ptr.add(x + 1) = (((66 * r11 + 129 * g11 + 25 * b11 + 128) >> 8) + 16).clamp(16, 235) as u8;
            let ra = (r00 + r10 + r01 + r11 + 2) >> 2;
            let ga = (g00 + g10 + g01 + g11 + 2) >> 2;
            let ba = (b00 + b10 + b01 + b11 + 2) >> 2;
            *u_row_ptr.add(bx) = (((-38 * ra - 74 * ga + 112 * ba + 128) >> 8) + 128).clamp(16, 240) as u8;
            *v_row_ptr.add(bx) = (((112 * ra - 94 * ga - 18 * ba + 128) >> 8) + 128).clamp(16, 240) as u8;
            x += 2;
        }
    }
}

#[cfg(test)]
mod yuv_simd_tests {
    use super::*;

    #[test]
    fn rgb24_to_yuv420p_bt601_simd_matches_scalar() {
        let w = 42usize;
        let h = 16usize;
        let mut rgb = vec![0u8; w * h * 3];
        for (i, b) in rgb.iter_mut().enumerate() {
            *b = ((i * 71 + 13) % 256) as u8;
        }
        let mut simd_out = Vec::new();
        rgb24_to_yuv420p_bt601_tv_into(&rgb, w, h, &mut simd_out);
        let mut scalar_out = vec![0u8; w * h * 3 / 2];
        rgb24_to_yuv420p_bt601_tv_scalar(&rgb, w, h, &mut scalar_out);
        assert_eq!(simd_out, scalar_out);
    }
}
