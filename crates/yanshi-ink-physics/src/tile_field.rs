//! 稀疏 64×64 瓦片场与确定性伪随机 / 宣纸纤维程序化采样基础原语。
//!
//! 所有超越函数均经 `libm` 调用，确保 x86_64 / arm64 / wasm32 逐位一致。

use std::collections::BTreeMap;

/// 瓦片边长（与 yanshi-render 保持 64×64 对齐）。
pub const TILE_SIZE: usize = 64;
/// 单瓦片像素数。
pub const TILE_PIXELS: usize = TILE_SIZE * TILE_SIZE;
/// 瓦片干燥休眠回收阈值（`max_water < DRY_WATER_THRESHOLD` 时释放活跃流体瓦片）。
pub const DRY_WATER_THRESHOLD: f32 = 0.005;

/// 稀疏瓦片网格坐标 `(tx, ty)`，按字典序排序以保证确定性遍历。
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileCoord {
    pub tx: i32,
    pub ty: i32,
}

impl TileCoord {
    #[inline]
    pub const fn new(tx: i32, ty: i32) -> Self {
        Self { tx, ty }
    }

    #[inline]
    pub const fn from_pixel(x: i32, y: i32) -> Self {
        Self {
            tx: x.div_euclid(TILE_SIZE as i32),
            ty: y.div_euclid(TILE_SIZE as i32),
        }
    }

    #[inline]
    pub const fn local_index(x: i32, y: i32) -> usize {
        let lx = x.rem_euclid(TILE_SIZE as i32) as usize;
        let ly = y.rem_euclid(TILE_SIZE as i32) as usize;
        ly * TILE_SIZE + lx
    }

    #[inline]
    pub const fn origin_px(self) -> (i32, i32) {
        (self.tx * TILE_SIZE as i32, self.ty * TILE_SIZE as i32)
    }
}

/// 像素级整数包围盒 `[x0, x1) × [y0, y1)`。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl PixelRect {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: 0,
            y1: 0,
        }
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    #[inline]
    pub const fn width(self) -> usize {
        if self.x1 > self.x0 {
            (self.x1 - self.x0) as usize
        } else {
            0
        }
    }

    #[inline]
    pub const fn height(self) -> usize {
        if self.y1 > self.y0 {
            (self.y1 - self.y0) as usize
        } else {
            0
        }
    }

    #[inline]
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    #[inline]
    pub fn clamp_to_canvas(self, canvas_w: u32, canvas_h: u32) -> Self {
        let cw = canvas_w as i32;
        let ch = canvas_h as i32;
        let x0 = self.x0.clamp(0, cw);
        let y0 = self.y0.clamp(0, ch);
        let x1 = self.x1.clamp(x0, cw);
        let y1 = self.y1.clamp(y0, ch);
        Self { x0, y0, x1, y1 }
    }

    #[inline]
    pub fn from_tile(coord: TileCoord) -> Self {
        let (ox, oy) = coord.origin_px();
        Self {
            x0: ox,
            y0: oy,
            x1: ox + TILE_SIZE as i32,
            y1: oy + TILE_SIZE as i32,
        }
    }
}

/// 稀疏 64×64 瓦片容器（使用 `BTreeMap` 保证确定性遍历顺序）。
#[derive(Clone, Debug)]
pub struct SparseTileGrid<T> {
    tiles: BTreeMap<TileCoord, Box<T>>,
}

impl<T> Default for SparseTileGrid<T> {
    fn default() -> Self {
        Self {
            tiles: BTreeMap::new(),
        }
    }
}

impl<T> SparseTileGrid<T> {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    #[inline]
    pub fn clear(&mut self) {
        self.tiles.clear();
    }

    #[inline]
    pub fn get(&self, coord: TileCoord) -> Option<&T> {
        self.tiles.get(&coord).map(Box::as_ref)
    }

    #[inline]
    pub fn get_mut(&mut self, coord: TileCoord) -> Option<&mut T> {
        self.tiles.get_mut(&coord).map(Box::as_mut)
    }

    #[inline]
    pub fn get_or_insert_with<F: FnOnce() -> T>(&mut self, coord: TileCoord, f: F) -> &mut T {
        self.tiles
            .entry(coord)
            .or_insert_with(|| Box::new(f()))
            .as_mut()
    }

    #[inline]
    pub fn insert(&mut self, coord: TileCoord, tile: T) {
        self.tiles.insert(coord, Box::new(tile));
    }

    #[inline]
    pub fn insert_boxed(&mut self, coord: TileCoord, tile: Box<T>) {
        self.tiles.insert(coord, tile);
    }

    #[inline]
    pub fn replace_boxed(&mut self, coord: TileCoord, tile: Box<T>) -> Option<Box<T>> {
        self.tiles.insert(coord, tile)
    }

    #[inline]
    pub fn remove(&mut self, coord: TileCoord) -> Option<Box<T>> {
        self.tiles.remove(&coord)
    }

    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = (TileCoord, &T)> {
        self.tiles.iter().map(|(&c, t)| (c, t.as_ref()))
    }

    #[inline]
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (TileCoord, &mut T)> {
        self.tiles.iter_mut().map(|(&c, t)| (c, t.as_mut()))
    }

    #[inline]
    pub fn keys(&self) -> impl Iterator<Item = TileCoord> + '_ {
        self.tiles.keys().copied()
    }

    /// 按条件保留瓦片，返回被回收的瓦片数量。
    pub fn retain<F: FnMut(TileCoord, &mut T) -> bool>(&mut self, mut keep: F) -> usize {
        let before = self.tiles.len();
        self.tiles.retain(|&coord, tile| keep(coord, tile.as_mut()));
        before - self.tiles.len()
    }

    /// 估算当前瓦片容器占用的堆内存字节数。
    #[inline]
    pub fn estimated_bytes(&self) -> usize {
        self.tiles.len() * (std::mem::size_of::<T>() + 64)
    }
}

/// 确定性 SplitMix64 哈希（跨平台 100% 逐位一致）。
#[inline]
pub const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 将 `u64` 哈希映射到 `[0.0, 1.0)`。
#[inline]
pub fn hash_to_unit_f32(h: u64) -> f32 {
    // 取高 24 位，保证 f32 精度均匀无舍入偏差
    ((h >> 40) as u32) as f32 * (1.0 / 16_777_216.0)
}

/// 2D 整数格点确定性值噪声 `[0.0, 1.0)`。
#[inline]
pub fn grid_hash_2d(ix: i32, iy: i32, seed: u64) -> f32 {
    let k = (ix as i64 as u64).wrapping_mul(0x517C_C1B7_2722_0A95)
        ^ (iy as i64 as u64).wrapping_mul(0x94D0_49BB_1331_11EB)
        ^ seed;
    hash_to_unit_f32(splitmix64(k))
}

/// 2D 双线性平滑值噪声 `[0.0, 1.0]`。
#[inline]
pub fn value_noise_2d(x: f32, y: f32, seed: u64) -> f32 {
    let ix = libm::floorf(x) as i32;
    let iy = libm::floorf(y) as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);

    let v00 = grid_hash_2d(ix, iy, seed);
    let v10 = grid_hash_2d(ix + 1, iy, seed);
    let v01 = grid_hash_2d(ix, iy + 1, seed);
    let v11 = grid_hash_2d(ix + 1, iy + 1, seed);

    let a = v00 + (v10 - v00) * ux;
    let b = v01 + (v11 - v01) * ux;
    a + (b - a) * uy
}

/// 平滑阶跃函数 `smoothstep(edge0, edge1, x)`。
#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-7 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Felzenszwalb-Huttenlocher 精确 O(W×H) 欧氏距离变换（Exact Euclidean Distance Transform）。
///
/// 对 `is_seed(idx) == true` 的像素输出 `0.0`，对其余像素输出到最近种子像素的精确欧氏距离
/// （与真值误差 < 1e-6 px，彻底消除 3×3 Chamfer 的 ~8% 八边形各向异性误差）。
/// 当全图无任何种子时返回全 `0.0`；若 `max_dist` 为 `Some(cap)` 则将距离截断至 `cap`。
pub fn exact_edt_2d<F>(w: usize, h: usize, max_dist: Option<f32>, mut is_seed: F) -> Vec<f32>
where
    F: FnMut(usize) -> bool,
{
    let n = w.saturating_mul(h);
    if n == 0 {
        return Vec::new();
    }
    const INF: f32 = 1e20;
    let mut f = vec![INF; n];
    let mut any_seed = false;
    for (i, slot) in f.iter_mut().enumerate() {
        if is_seed(i) {
            *slot = 0.0;
            any_seed = true;
        }
    }
    if !any_seed {
        return vec![0.0; n];
    }

    let max_dim = w.max(h);
    let mut v = vec![0usize; max_dim];
    let mut z = vec![0.0f32; max_dim + 1];
    let mut col_in = vec![0.0f32; h];
    let mut col_out = vec![0.0f32; h];

    #[inline]
    fn edt_1d(src: &[f32], dst: &mut [f32], v: &mut [usize], z: &mut [f32]) {
        let len = src.len();
        if len == 0 {
            return;
        }
        let mut k = 0usize;
        v[0] = 0;
        z[0] = f32::NEG_INFINITY;
        z[1] = f32::INFINITY;
        for q in 1..len {
            let fq = src[q];
            if fq >= 1e19 {
                continue;
            }
            let qf = q as f32;
            let q2 = fq + qf * qf;
            let mut s;
            loop {
                let r = v[k];
                let fr = src[r];
                if fr >= 1e19 {
                    s = f32::NEG_INFINITY;
                } else {
                    let rf = r as f32;
                    s = (q2 - (fr + rf * rf)) / (2.0 * (qf - rf));
                }
                if s <= z[k] {
                    if k == 0 {
                        break;
                    }
                    k -= 1;
                } else {
                    break;
                }
            }
            if src[v[k]] >= 1e19 {
                v[k] = q;
                z[k] = f32::NEG_INFINITY;
                z[k + 1] = f32::INFINITY;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
            }
        }
        let mut cur = 0usize;
        for (q, out) in dst.iter_mut().enumerate() {
            let qf = q as f32;
            while z[cur + 1] < qf {
                cur += 1;
            }
            let r = v[cur];
            let fr = src[r];
            if fr >= 1e19 {
                *out = 1e20;
            } else {
                let d = qf - r as f32;
                *out = d * d + fr;
            }
        }
    }

    // Pass 1: 1D squared EDT along each column
    for x in 0..w {
        for y in 0..h {
            col_in[y] = f[y * w + x];
        }
        edt_1d(&col_in, &mut col_out, &mut v, &mut z);
        for y in 0..h {
            f[y * w + x] = col_out[y];
        }
    }

    // Pass 2: 1D squared EDT along each row + sqrt
    let mut row_out = vec![0.0f32; w];
    for y in 0..h {
        let row = &mut f[y * w..(y + 1) * w];
        edt_1d(row, &mut row_out, &mut v, &mut z);
        if let Some(cap) = max_dist {
            let cap_sq = cap * cap;
            for (dst, &d2) in row.iter_mut().zip(row_out.iter()) {
                *dst = if d2 >= cap_sq { cap } else { d2.sqrt() };
            }
        } else {
            for (dst, &d2) in row.iter_mut().zip(row_out.iter()) {
                *dst = if d2 >= 1e19 { 0.0 } else { d2.sqrt() };
            }
        }
    }
    f
}
