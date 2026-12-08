
use std::path::PathBuf;

use serde_json::Value;
use yanshi_core::{Bbox, BlobHash};
use yanshi_wasm::Kernel;

const RGBA_MARKER: &str = "YANSHI_PARITY_NATIVE_RGBA=";
const PNG_MARKER: &str = "YANSHI_PARITY_NATIVE_PNG=";

fn scene_path() -> PathBuf {
    std::env::var("YANSHI_WASM_PARITY_SCENE").map_or_else(
        |_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/wasm_smoke_scene.json"),
        PathBuf::from,
    )
}

#[test]
fn native_digests_for_the_shared_smoke_scene() {
    let path = scene_path();
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取共用场景 {} 失败：{error}", path.display()));
    let scene: Value = serde_json::from_str(&text).expect("共用场景必须是 JSON 对象");

    let doc_id = scene["doc_id"].as_str().expect("场景缺少 doc_id");
    let tile_size = scene["tile_size"].as_u64().expect("场景缺少 tile_size") as u32;
    let width = scene["width"].as_u64().expect("场景缺少 width") as u32;
    let height = scene["height"].as_u64().expect("场景缺少 height") as u32;
    let memory_limit = scene["memory_limit"]
        .as_u64()
        .expect("场景缺少 memory_limit") as usize;
    let render = &scene["render"];
    let x = render["x"].as_f64().expect("场景缺少 render.x");
    let y = render["y"].as_f64().expect("场景缺少 render.y");
    let w = render["w"].as_f64().expect("场景缺少 render.w");
    let h = render["h"].as_f64().expect("场景缺少 render.h");

    let mut kernel = Kernel::new(doc_id, tile_size, width, height, memory_limit)
        .expect("构造内核失败（场景参数非法）");
    kernel
        .load_atoms_json(&scene["atoms"].to_string())
        .expect("装载共用场景的原子失败");

    let bbox = Bbox::new(x, y, w, h);
    let first = kernel.render_region(bbox).expect("区域渲染失败");
    assert_eq!(
        first.rgba8.len(),
        (w as usize) * (h as usize) * 4,
        "RGBA 长度与请求区域不符"
    );

    let second = kernel.render_region(bbox).expect("第二次区域渲染失败");
    assert_eq!(
        first.rgba8, second.rgba8,
        "同一输入两次渲染的 RGBA 必须逐字节相同"
    );
    assert_eq!(
        first.png, second.png,
        "同一输入两次渲染的 PNG 必须逐字节相同"
    );
    assert_eq!(&first.png[0..8], b"\x89PNG\r\n\x1a\n", "PNG 魔数不符");

    println!("{RGBA_MARKER}{}", BlobHash::from_bytes(&first.rgba8).hex());
    println!("{PNG_MARKER}{}", BlobHash::from_bytes(&first.png).hex());
}
