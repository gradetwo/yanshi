//! **向后兼容判据**：`flate2`/`zlib-rs` 必须能读**旧手写编码器**已经写下的每一个字节 ✓。

use yanshi_render::png::{decode_png, zlib_decompress};

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("读取夹具 {path:?} 失败：{error}"))
}

/// ① **旧编码器的固定 Huffman 流** ✓（8 KiB 绘画型数据 ⇒ 195 字节 ✓，几乎必然是固定 Huffman 块 ✓）。
#[test]
fn legacy_fixed_huffman_blobs_still_decode() {
    let packed = fixture("legacy_fixed_painting.zlib");
    let restored = zlib_decompress(&packed).expect("旧手写编码器的 zlib 流必须仍能解开");
    assert!(
        restored == fixture("legacy_fixed_painting.raw"),
        "解出来必须与旧编码器的输入逐字节一致"
    );
}

/// ② **旧编码器的 stored 兜底、跨块边界** ✓（70 016 字节 ⇒ 两个 stored 块 ✓）。
#[test]
fn legacy_stored_fallback_blobs_still_decode() {
    let packed = fixture("legacy_stored_multi_block.zlib");
    let restored = zlib_decompress(&packed).expect("旧的 stored 流必须仍能解开");
    assert!(
        restored == fixture("legacy_stored_multi_block.raw"),
        "跨 65535 块边界的旧 blob 必须逐字节解回"
    );
}

/// ③ **旧编码器产出的 PNG** ✓（IDAT 是旧的固定 Huffman 流 ✓）。
#[test]
fn legacy_encoded_pngs_still_decode() {
    let bytes = fixture("legacy_encoded_64x40.png");
    let (width, height, rgba) = decode_png(&bytes).expect("旧编码器产出的 PNG 必须仍能解开");
    assert_eq!((width, height), (64, 40));
    assert!(
        rgba == fixture("legacy_encoded_64x40.raw"),
        "旧 PNG 的像素必须逐字节一致"
    );
}
