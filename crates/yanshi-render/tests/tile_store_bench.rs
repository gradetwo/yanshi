//
//
//
//   `cargo test -p yanshi-render --release --test tile_store_bench -- --nocapture`
use std::time::Instant;
use yanshi_render::buffer::Buffer;
use yanshi_render::render::tile_from_buffer_preserving;
use yanshi_render::tile::TileGrid;

#[test]
fn bench_tile_store_throughput() {
    let (w, h, ts) = (3840u32, 2160u32, 256u32);
    let grid = TileGrid::new(ts, w, h).expect("grid");
    let mut buffer = Buffer::new(0, 0, w, h);
    for (i, px) in buffer.pixels_mut().chunks_exact_mut(4).enumerate() {
        let v = ((i % 251) as f32) / 251.0;
        px.copy_from_slice(&[v, 1.0 - v, v * 0.5, 0.75]);
    }
    let keys = grid.keys_for_bbox(&buffer.bbox());
    let reps = 5usize;
    let mut times = Vec::with_capacity(reps);
    for _ in 0..reps {
        let t = Instant::now();
        let mut sink = 0usize;
        for key in &keys {
            let previous = None; // **∴ 首次路径 ✓**（**∴ 与热路径的差别只在 previous ✓）
            let tile = tile_from_buffer_preserving(&buffer, &grid, *key, previous);
            sink += tile.size() as usize;
        }
        std::hint::black_box(sink);
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = times[times.len() / 2];
    println!(
        "  ★ tile 组装：{} 块／轮｜中位 {:.1} ms｜min {:.1}｜max {:.1}｜每块 {:.3} ms",
        keys.len(),
        med,
        times[0],
        times[times.len() - 1],
        med / keys.len() as f64
    );
}
