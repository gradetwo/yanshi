//! **位图分块（(b1) 的数据层）** ✓（第 162 轮 ✓）—— 目标第 1 条"懒解码"的**最小地基** ✓。

use serde::{Deserialize, Serialize};

/// **位图 tile 边长** ✓ —— **与 `crate::tile::DEFAULT_TILE_SIZE` 对齐** ✓（256 ✓）。
pub const BITMAP_TILE: u32 = 256;

const _: () = {
    assert!(
        BITMAP_TILE == 256,
        "BITMAP_TILE 必须是 256：assemble_region 用 >> 8 与 & 255 代替除法／取模"
    );
    assert!(
        BITMAP_TILE.is_power_of_two(),
        "BITMAP_TILE 必须是 2 的幂，否则移位等价性不成立"
    );
    assert!(BITMAP_TILE.trailing_zeros() == 8, "移位常量必须是 8");
    assert!(BITMAP_TILE - 1 == 255, "掩码常量必须是 255");
};

/// **索引格式版本** ✓ —— 旧读方见**不认识的版本** ⇒ **回退原路（整幅 ✓）** ✓。
pub const BITMAP_INDEX_VERSION: u32 = 1;

/// **位图分块索引** ✓：宽／高／tile 边长 ＋ **行优先**的块哈希表 ✓。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BitmapIndex {
    /// **格式版本** ✓（未来演进用 ✓）。
    pub v: u32,
    /// tile 边长（像素 ✓）。
    pub tile: u32,
    /// 位图宽（像素 ✓）。
    pub width: u32,
    /// 位图高（像素 ✓）。
    pub height: u32,
    /// **行优先**的块哈希（长度 ＝ `tiles_x * tiles_y` ✓）。
    pub tiles: Vec<String>,
}

impl BitmapIndex {
    /// **块网格**（`tiles_x`, `tiles_y` ✓）—— 向上取整 ✓（**边缘块可以不满** ✓）。
    pub fn grid(width: u32, height: u32) -> (u32, u32) {
        (width.div_ceil(BITMAP_TILE), height.div_ceil(BITMAP_TILE))
    }

    /// 该尺寸下的**块数** ✓。
    pub fn count(width: u32, height: u32) -> usize {
        let (tx, ty) = Self::grid(width, height);
        (tx as usize).saturating_mul(ty as usize)
    }

    /// **该索引的块数必须与声明尺寸吻合** ✓（**判据用 ✓**：撒谎会被抓住 ✗）。
    pub fn is_consistent(&self) -> bool {
        self.v == BITMAP_INDEX_VERSION
            && self.tile == BITMAP_TILE
            && self.width > 0
            && self.height > 0
            && self.tiles.len() == Self::count(self.width, self.height)
    }

    /// **某个像素区域覆盖的块索引** ✓（**行优先 ✓，升序 ✓，去重 ✓**）—— **本模块的收益核心** ✓。
    pub fn tiles_for_rect(&self, x: i64, y: i64, w: u32, h: u32) -> Vec<usize> {
        if w == 0 || h == 0 {
            return Vec::new();
        }
        let (tx, ty) = Self::grid(self.width, self.height);
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + i64::from(w)).min(i64::from(self.width));
        let y1 = (y + i64::from(h)).min(i64::from(self.height));
        if x0 >= x1 || y0 >= y1 {
            return Vec::new();
        }
        let t = i64::from(BITMAP_TILE);
        let cx0 = (x0 / t) as u32;
        let cy0 = (y0 / t) as u32;
        let cx1 = (((x1 - 1) / t) as u32).min(tx.saturating_sub(1));
        let cy1 = (((y1 - 1) / t) as u32).min(ty.saturating_sub(1));
        let mut out = Vec::new();
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                out.push((cy as usize) * (tx as usize) + (cx as usize));
            }
        }
        out
    }
}

fn assemble_region_with<T: AsRef<[u8]>>(
    width: u32,
    height: u32,
    tiles: &[T],
    x: i64,
    y: i64,
    w: u32,
    h: u32,
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || tiles.len() != BitmapIndex::count(width, height) {
        return None;
    }
    if w == 0 || h == 0 {
        return Some(Vec::new());
    }
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + i64::from(w)).min(i64::from(width));
    let y1 = (y + i64::from(h)).min(i64::from(height));
    if x0 >= x1 || y0 >= y1 {
        return Some(Vec::new());
    }
    let out_w = (x1 - x0) as u32;
    let out_h = (y1 - y0) as u32;
    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    let (tx, _ty) = BitmapIndex::grid(width, height);
    let tile_shift = 8u32;
    let tile_mask = 255u32;
    let tx_usize = tx as usize;
    let out_w_usize = out_w as usize;
    for row in 0..out_h {
        let sy = (y0 as u32) + row;
        let tile_cy = sy >> tile_shift;
        let in_tile_y = sy & tile_mask;
        let tile_row = (tile_cy as usize) * tx_usize;
        let dst_row = (row as usize) * out_w_usize;
        let mut col = 0u32;
        while col < out_w {
            let sx = (x0 as u32) + col;
            let tile_cx = sx >> tile_shift;
            let in_tile_x = sx & tile_mask;
            let ti = tile_row + (tile_cx as usize);
            let tile = tiles.get(ti)?.as_ref();
            let tile_w = (width - (tile_cx << tile_shift)).min(BITMAP_TILE);
            let run = (BITMAP_TILE - in_tile_x).min(out_w - col);
            let src = ((in_tile_y * tile_w + in_tile_x) as usize) * 4;
            let dst = (dst_row + (col as usize)) * 4;
            let len = (run as usize) * 4;
            if src + len > tile.len() || dst + len > out.len() {
                return None;
            }
            out[dst..dst + len].copy_from_slice(&tile[src..src + len]);
            col += run;
        }
    }
    Some(out)
}

/// **按区域从块拼出 RGBA8** ✓（第 164 轮 ✓）—— **(b2) 的数据侧另一半 ✓**（**纯函数 ✓，可判据 ✓**）。
pub fn assemble_region(
    width: u32,
    height: u32,
    tiles: &[Vec<u8>],
    x: i64,
    y: i64,
    w: u32,
    h: u32,
) -> Option<Vec<u8>> {
    assemble_region_with(width, height, tiles, x, y, w, h)
}

/// **把整幅 RGBA8 切成块** ✓（第 165 轮 ✓）—— **(b1) 导入侧的数据核心 ✓**（**纯函数 ✓**）。
pub fn split_into_tiles(width: u32, height: u32, rgba8: &[u8]) -> Option<Vec<Vec<u8>>> {
    if width == 0 || height == 0 {
        return None;
    }
    if rgba8.len() != (width as usize) * (height as usize) * 4 {
        return None;
    }
    let (tx, ty) = BitmapIndex::grid(width, height);
    let row_bytes = (width as usize) * 4;
    let mut out = Vec::with_capacity((tx as usize) * (ty as usize));
    for cy in 0..ty {
        for cx in 0..tx {
            let tile_w = (width - cx * BITMAP_TILE).min(BITMAP_TILE);
            let tile_h = (height - cy * BITMAP_TILE).min(BITMAP_TILE);
            let mut tile = Vec::with_capacity((tile_w * tile_h * 4) as usize);
            for r in 0..tile_h {
                let sy = (cy * BITMAP_TILE + r) as usize;
                let start = sy * row_bytes + (cx * BITMAP_TILE) as usize * 4;
                tile.extend_from_slice(&rgba8[start..start + (tile_w as usize) * 4]);
            }
            out.push(tile);
        }
    }
    Some(out)
}

/// **稀疏装配** ✓（第 184 轮 ✓）：只给"**实际取到的块**" ⇒ **这是省解码的关键** ✓。
pub fn assemble_region_sparse(
    width: u32,
    height: u32,
    tile_indices: &[usize],
    tiles: &[Vec<u8>],
    rect: (i64, i64, u32, u32),
) -> Option<Vec<u8>> {
    let (x, y, w, h) = rect;
    if tile_indices.len() != tiles.len() {
        return None;
    }
    let mut dense: Vec<&[u8]> = vec![&[]; BitmapIndex::count(width, height)];
    for (slot, source) in tile_indices.iter().zip(tiles.iter()) {
        let entry = dense.get_mut(*slot)?;
        *entry = source.as_slice();
    }
    assemble_region_with(width, height, &dense, x, y, w, h)
}

#[cfg(test)]
#[path = "bitmap_tiles_tests.rs"]
mod bitmap_tiles_tests;
