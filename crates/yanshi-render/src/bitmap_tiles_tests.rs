#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn index(width: u32, height: u32) -> BitmapIndex {
        BitmapIndex {
            v: BITMAP_INDEX_VERSION,
            tile: BITMAP_TILE,
            width,
            height,
            tiles: (0..BitmapIndex::count(width, height))
                .map(|i| format!("sha256:{i:064x}"))
                .collect(),
        }
    }

    /// **判据（CPU 线 ✓）：`raster_patch` 的每对象固定开销**分在哪四段** ✓**
    #[test]
    fn raster_patch_fixed_cost_splits_into_four_segments() {
        use crate::buffer::Buffer;
        use std::time::{Duration, Instant};
        use yanshi_core::blob::{BlobStore, MemoryBlobStore};

        let (doc_w, doc_h) = (2048u32, 2048u32);
        let (patch_w, patch_h) = (512u32, 512u32);
        let store = MemoryBlobStore::default();

        let tile_len = (BITMAP_TILE * BITMAP_TILE * 4) as usize;
        let tile_bytes = vec![0x7fu8; tile_len];
        let count = BitmapIndex::count(doc_w, doc_h);
        let mut hashes = Vec::with_capacity(count);
        for _ in 0..count {
            hashes.push(
                store
                    .put(&tile_bytes)
                    .expect("内存 store 不会写失败")
                    .to_string(),
            );
        }
        let index = BitmapIndex {
            v: BITMAP_INDEX_VERSION,
            tile: BITMAP_TILE,
            width: doc_w,
            height: doc_h,
            tiles: hashes,
        };
        let index_json = serde_json::to_vec(&index).expect("索引可序列化");
        let index_hash = store.put(&index_json).expect("内存 store 不会写失败");
        let rect = (0i64, 0i64, patch_w, patch_h);

        let whole_run = || -> Duration {
            let t = Instant::now();
            let raw = store.get(&index_hash).expect("索引可取");
            let parsed: BitmapIndex = serde_json::from_slice(&raw).expect("索引可解析");
            let slots = parsed.tiles_for_rect(rect.0, rect.1, rect.2, rect.3);
            let mut parts = Vec::with_capacity(slots.len());
            for slot in &slots {
                let text = parsed.tiles.get(*slot).expect("块号在表内");
                let th = text
                    .parse::<yanshi_core::atom::BlobHash>()
                    .expect("块哈希可解析");
                parts.push(store.get(&th).expect("块可取"));
            }
            let stitched =
                assemble_region_sparse(doc_w, doc_h, &slots, &parts, rect).expect("拼接应当成功");
            let mut buffer = Buffer::new(0, 0, doc_w, doc_h);
            buffer.blit_rgba8(0, 0, patch_w, patch_h, &stitched, 1.0);
            t.elapsed()
        };

        let segmented_run = || -> [Duration; 5] {
            let mut d = [Duration::ZERO; 5];
            let t0 = Instant::now();
            let raw = store.get(&index_hash).expect("索引可取");
            let parsed: BitmapIndex = serde_json::from_slice(&raw).expect("索引可解析");
            d[0] = t0.elapsed();

            let t1 = Instant::now();
            let slots = parsed.tiles_for_rect(rect.0, rect.1, rect.2, rect.3);
            let mut parts = Vec::with_capacity(slots.len());
            for slot in &slots {
                let text = parsed.tiles.get(*slot).expect("块号在表内");
                let th = text
                    .parse::<yanshi_core::atom::BlobHash>()
                    .expect("块哈希可解析");
                parts.push(store.get(&th).expect("块可取"));
            }
            d[1] = t1.elapsed();

            let t2 = Instant::now();
            let stitched =
                assemble_region_sparse(doc_w, doc_h, &slots, &parts, rect).expect("拼接应当成功");
            d[2] = t2.elapsed();

            let t3 = Instant::now();
            let mut buffer = Buffer::new(0, 0, doc_w, doc_h);
            d[3] = t3.elapsed();

            let t4 = Instant::now();
            buffer.blit_rgba8(0, 0, patch_w, patch_h, &stitched, 1.0);
            d[4] = t4.elapsed();
            d
        };

        let mut whole = Duration::MAX;
        let mut seg = [Duration::MAX; 5];
        let mut best_share = f64::MAX;
        for round in 0..3 {
            let w = whole_run();
            let s = segmented_run();
            if round == 0 {
                continue;
            }
            whole = whole.min(w);
            for i in 0..5 {
                seg[i] = seg[i].min(s[i]);
            }
            let round_sum: Duration = s.iter().sum();
            if w > Duration::ZERO {
                best_share = best_share.min(round_sum.as_secs_f64() / w.as_secs_f64());
            }
        }
        let sum: Duration = seg.iter().sum();
        println!(
            "RASTER_PATCH 块数={} 整段={:.3}ms ①索引={:.3}ms ②取块={:.3}ms ③拼接={:.3}ms \
             ④a分配={:.3}ms ④b纯blit={:.3}ms ⇒ 五段合={:.3}ms（占整段 {:.1}%）",
            count,
            whole.as_secs_f64() * 1000.0,
            seg[0].as_secs_f64() * 1000.0,
            seg[1].as_secs_f64() * 1000.0,
            seg[2].as_secs_f64() * 1000.0,
            seg[3].as_secs_f64() * 1000.0,
            seg[4].as_secs_f64() * 1000.0,
            sum.as_secs_f64() * 1000.0,
            sum.as_secs_f64() / whole.as_secs_f64() * 100.0
        );

        for (i, name) in ["①索引 JSON", "②逐块取", "③拼接", "④a缓冲分配", "④b纯 blit"]
            .iter()
            .enumerate()
        {
            assert!(
                seg[i] > Duration::ZERO,
                "第 {name} 段量为 0 ⇒ **∴ 要么**这段真的没干活 ✓、**要么**循环被优化掉了 ✗ ⇒ \
                 **∴ 两者都**必须先查清 ✓**（**∴ 不许**当「它很快」放过 ✗）"
            );
        }
        let share = if best_share.is_finite() {
            best_share
        } else {
            sum.as_secs_f64() / whole.as_secs_f64()
        };
        assert!(
            share <= 1.5,
            "分段和占整段 {:.1}% ⇒ **∴ 远大于整段 ⇒ **∴ 说明**有一段的计时被算到了别处 ✗，\
             或**分母漏了东西**✗ ⇒ **∴ 先找它 ✗，不要先优化 ✓",
            share * 100.0
        );
        assert!(
            share >= 0.25,
            "分段和只占整段 {:.1}% ⇒ **∴ 连四分之一都没覆盖 ⇒ **∴ 有整块活没被计到 ✗**（**变异：\
             把大段清零 ⇒ 就是这里红 ✓**）",
            share * 100.0
        );
    }

    /// **判据 1** ✓：**8K 的块数 ＝ 510** ✓（与既有渲染缓存的 510 tile 口径一致 ✓）。
    #[test]
    fn eight_k_yields_five_hundred_ten_tiles() {
        assert_eq!(BitmapIndex::grid(7680, 4320), (30, 17));
        assert_eq!(BitmapIndex::count(7680, 4320), 510);
    }

    /// **判据 2（收益核心 ✓）**：**64² 的区域只应得到 1 个块** ✓。
    #[test]
    fn a_small_rect_touches_one_tile() {
        let idx = index(7680, 4320);
        assert_eq!(idx.tiles_for_rect(600, 600, 64, 64).len(), 1);
        assert!(idx.tiles_for_rect(250, 250, 64, 64).len() >= 2);
    }

    /// **判据 3** ✓：**整幅 ⇒ 全部块** ✓（**上界自检** ✓）。
    #[test]
    fn the_whole_frame_touches_every_tile() {
        let idx = index(7680, 4320);
        assert_eq!(idx.tiles_for_rect(0, 0, 7680, 4320).len(), 510);
    }

    /// **判据 4** ✓：**越界／空区域 ⇒ 空表** ✓（**没覆盖就说没有 ✓，不给全部 ✗**）。
    #[test]
    fn out_of_bounds_and_empty_rects_touch_nothing() {
        let idx = index(7680, 4320);
        assert!(idx.tiles_for_rect(7680, 0, 64, 64).is_empty());
        assert!(idx.tiles_for_rect(0, 0, 0, 64).is_empty());
        assert!(idx.tiles_for_rect(-100, -100, 64, 64).is_empty());
    }

    /// **判据 5** ✓：**索引自洽性检查** ✓ ⇒ **块表长度与尺寸不吻合 ⇒ 判为不一致** ✓（**防撒谎 ✓**）。
    #[test]
    fn an_index_whose_tile_list_does_not_match_its_size_is_inconsistent() {
        let mut idx = index(7680, 4320);
        assert!(idx.is_consistent());
        idx.tiles.pop();
        assert!(!idx.is_consistent());
    }
    /// **判据 6（等价核心 ✓）**：**由块拼出的区域必须与整幅图上的同一区域逐字节一致** ✓✓
    #[test]
    fn assembling_a_region_matches_the_whole_image() {
        let (w, h) = (600u32, 520u32);
        let whole: Vec<u8> = (0..(w as usize) * (h as usize))
            .flat_map(|i| {
                let px = (i / w as usize) as u32;
                let py = (i % w as usize) as u32;
                [
                    ((px * 7) % 251) as u8,
                    ((py * 13) % 253) as u8,
                    ((px + py) % 255) as u8,
                    255,
                ]
            })
            .collect();
        let (tx, ty) = BitmapIndex::grid(w, h);
        let mut tiles: Vec<Vec<u8>> = Vec::new();
        for cy in 0..ty {
            for cx in 0..tx {
                let tw = (w - cx * BITMAP_TILE).min(BITMAP_TILE);
                let th = (h - cy * BITMAP_TILE).min(BITMAP_TILE);
                let mut t = Vec::with_capacity((tw * th * 4) as usize);
                for r in 0..th {
                    let sy = cy * BITMAP_TILE + r;
                    let start = ((sy as usize) * (w as usize) + (cx * BITMAP_TILE) as usize) * 4;
                    t.extend_from_slice(&whole[start..start + (tw as usize) * 4]);
                }
                tiles.push(t);
            }
        }
        let (x, y, rw, rh) = (250i64, 200i64, 300u32, 260u32);
        let got = assemble_region(w, h, &tiles, x, y, rw, rh).expect("应能拼出");
        let mut want = Vec::new();
        for r in 0..rh {
            let start = (((y as u32 + r) as usize) * (w as usize) + x as usize) * 4;
            want.extend_from_slice(&whole[start..start + (rw as usize) * 4]);
        }
        assert_eq!(got, want, "**由块拼出的区域必须与整幅逐字节一致**");
        let mut short = tiles.clone();
        short.pop();
        assert!(assemble_region(w, h, &short, x, y, rw, rh).is_none());
    }
    /// **判据 7（往返恒等 ✓，最强的一条 ✓）**：**切块后按整幅拼回 ⇒ 必须与原图逐字节一致** ✓✓
    #[test]
    fn splitting_then_assembling_round_trips_exactly() {
        let (w, h) = (600u32, 520u32); // **含边缘块** ✓
        let whole: Vec<u8> = (0..(w as usize) * (h as usize))
            .flat_map(|i| {
                let px = (i / w as usize) as u32;
                let py = (i % w as usize) as u32;
                [
                    ((px * 3) % 250) as u8,
                    ((py * 5) % 252) as u8,
                    ((px ^ py) % 255) as u8,
                    255,
                ]
            })
            .collect();
        let tiles = split_into_tiles(w, h, &whole).expect("应能切块");
        assert_eq!(tiles.len(), BitmapIndex::count(w, h));
        let back = assemble_region(w, h, &tiles, 0, 0, w, h).expect("应能拼回");
        assert_eq!(back, whole, "**切块后拼回必须与原图逐字节一致**");
        assert!(split_into_tiles(w, h, &whole[..whole.len() - 4]).is_none());
    }
    /// **判据 8**：稀疏装配（只给它用到的块）必须与稠密装配逐字节相同。
    #[test]
    fn sparse_assembly_matches_dense_for_the_tiles_it_was_given() {
        let (w, h) = (600u32, 520u32);
        let whole: Vec<u8> = (0..(w as usize) * (h as usize))
            .flat_map(|i| {
                let px = (i / w as usize) as u32;
                let py = (i % w as usize) as u32;
                [
                    ((px * 11) % 249) as u8,
                    ((py * 17) % 247) as u8,
                    ((px * py) % 255) as u8,
                    255,
                ]
            })
            .collect();
        let dense = split_into_tiles(w, h, &whole).expect("应能切块");
        let (x, y, rw, rh) = (250i64, 200i64, 300u32, 260u32);
        let want = assemble_region(w, h, &dense, x, y, rw, rh).expect("稠密应能拼出");
        let idx = BitmapIndex {
            v: BITMAP_INDEX_VERSION,
            tile: BITMAP_TILE,
            width: w,
            height: h,
            tiles: vec![String::new(); dense.len()],
        };
        let needed = idx.tiles_for_rect(x, y, rw, rh);
        assert!(needed.len() < dense.len());
        let sparse: Vec<Vec<u8>> = needed.iter().map(|t| dense[*t].clone()).collect();
        let got =
            assemble_region_sparse(w, h, &needed, &sparse, (x, y, rw, rh)).expect("稀疏应能拼出");
        assert_eq!(got, want, "稀疏装配必须与稠密装配逐字节相同");
        let mut short = sparse.clone();
        short.pop();
        assert!(
            assemble_region_sparse(w, h, &needed[..needed.len() - 1], &short, (x, y, rw, rh))
                .is_none()
        );
        assert!(assemble_region_sparse(w, h, &needed, &short, (x, y, rw, rh)).is_none());
    }
}
