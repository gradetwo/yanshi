//! **原生一侧的笔刷字节**（第 245 轮）：判定"wasm 与 x86_64 是否逐字节一致"。
use std::path::PathBuf;

#[test]
fn native_brush_region_bytes() {
    let brush = PathBuf::from("../../assets/brushes/8B_Pencil#1.myb");
    let myb = std::fs::read_to_string(&brush)
        .unwrap_or_else(|error| panic!("读不到 {}：{error}", brush.display()));
    let request = serde_json::json!({
        "myb": myb,
        "points": [[40.0, 40.0, 1.0], [80.0, 40.0, 1.0]],
        "size": 40.0,
        "color": { "r": 255, "g": 0, "b": 0, "a": 255 },
        "opacity": null,
        "hardness": null,
        "region": { "x": 16, "y": 16, "w": 88, "h": 48 },
    });
    let bytes = yanshi_wasm::paint_brush_bytes_for_test(&request.to_string())
        .expect("paint_brush 返回空 ⇒ 画不出来");
    assert_eq!(bytes.len(), 88 * 48 * 4, "字节数不符");
    let again =
        yanshi_wasm::paint_brush_bytes_for_test(&request.to_string()).expect("第二次 paint 返回空");
    let same = again.len() == bytes.len() && again.iter().zip(bytes.iter()).all(|(a, b)| a == b);
    let diff = bytes
        .iter()
        .zip(again.iter())
        .filter(|(a, b)| a != b)
        .count();
    println!("NATIVE_BRUSH twice_same={same} diff={diff}");
    let out = std::env::var("YANSHI_NATIVE_BRUSH_OUT")
        .map_or_else(|_| PathBuf::from("/tmp/native_brush.bin"), PathBuf::from);
    std::fs::write(&out, &bytes).expect("写不出文件");
    println!("NATIVE_BRUSH bytes={} out={}", bytes.len(), out.display());
}
