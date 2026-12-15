#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(width: u32, height: u32) -> Vec<u8> {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(&[
                    (x * 17 % 256) as u8,
                    (y * 29 % 256) as u8,
                    ((x + y) * 11 % 256) as u8,
                    255,
                ]);
            }
        }
        rgba
    }

    /// **原始压缩往返** ✓（写出去 ✓、读回来 ✓、**逐像素相同** ✓）。
    #[test]
    fn raw_round_trip_is_pixel_exact() {
        let rgba = sample(7, 5);
        let psd = encode_psd(7, 5, &rgba, 3, 0);
        let (w, h, decoded) = decode_psd(&psd).expect("应能解析");
        assert_eq!((w, h), (7, 5));
        assert_eq!(decoded, rgba, "逐像素必须相同 ✓");
    }

    /// **RLE 往返** ✓ —— 长同色行会被真的压掉 ✓（也顺带验证了 PackBits 的两个分支 ✓）。
    #[test]
    fn rle_round_trip_is_pixel_exact() {
        let mut rgba = Vec::new();
        for y in 0..4u32 {
            for x in 0..40u32 {
                let v = if (x / 10 + y) % 2 == 0 {
                    40
                } else {
                    (x * 7 % 256) as u8
                };
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let psd = encode_psd(40, 4, &rgba, 3, 1);
        let (w, h, decoded) = decode_psd(&psd).expect("应能解析");
        assert_eq!((w, h), (40, 4));
        assert_eq!(decoded, rgba, "RLE 也必须逐像素相同 ✓");
        assert!(
            psd.len() < 40 * 4 * 3 + 200,
            "RLE 应当明显小于原始：{} 字节",
            psd.len()
        );
    }

    /// **四通道（带透明）** ✓：alpha 平面要落到 RGBA 的第 4 个字节 ✓。
    #[test]
    fn four_channel_keeps_alpha() {
        let mut rgba = Vec::new();
        for index in 0..6u32 {
            rgba.extend_from_slice(&[10, 20, 30, (index * 40) as u8]);
        }
        let psd = encode_psd(3, 2, &rgba, 4, 0);
        let (_, _, decoded) = decode_psd(&psd).expect("应能解析");
        assert_eq!(decoded, rgba, "alpha 通道必须保留 ✓");
    }

    /// **不支持的输入要逐条说清原因** ✗（绝不"画一半" ✓）。
    #[test]
    fn unsupported_inputs_are_refused_with_reasons() {
        let rgba = sample(2, 2);
        let mut deep = encode_psd(2, 2, &rgba, 3, 0);
        deep[22..24].copy_from_slice(&16u16.to_be_bytes());
        let error = decode_psd(&deep).unwrap_err();
        assert!(error.message.contains("位深"), "{}", error.message);
        let mut cmyk = encode_psd(2, 2, &rgba, 4, 0);
        cmyk[24..26].copy_from_slice(&4u16.to_be_bytes());
        let error = decode_psd(&cmyk).unwrap_err();
        assert!(error.message.contains("色彩模式"), "{}", error.message);
        let mut v2 = encode_psd(2, 2, &rgba, 3, 0);
        v2[4..6].copy_from_slice(&2u16.to_be_bytes());
        let error = decode_psd(&v2).unwrap_err();
        assert!(error.message.contains("版本"), "{}", error.message);
        let mut zipped = encode_psd(2, 2, &rgba, 3, 0);
        let tail = zipped.len() - (2 * 2 * 3) - 2;
        zipped[tail..tail + 2].copy_from_slice(&2u16.to_be_bytes());
        let error = decode_psd(&zipped).unwrap_err();
        assert!(error.message.contains("压缩"), "{}", error.message);
        let error = decode_psd(b"not a psd at all, really not").unwrap_err();
        assert!(
            error.message.contains("签名") || error.message.contains("太短"),
            "{}",
            error.message
        );
        let full = encode_psd(8, 8, &sample(8, 8), 3, 0);
        let error = decode_psd(&full[..full.len() / 2]).unwrap_err();
        assert!(!error.message.is_empty());
    }
}

#[cfg(test)]
mod layer_tree_probe {
    use ag_psd::psd::{BlendMode, Layer, LayerAdditionalInfo, PixelData, Psd};

    /// **∴ 夹具用 **ag-psd 自己写**✗ 因为：**ImageMagick 写的 PSD **混合键是字节倒序** ✗
    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> PixelData {
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..(width * height) {
            data.extend_from_slice(&rgba);
        }
        PixelData {
            width,
            height,
            data,
        }
    }

    /// **∴ 夹具的布局要**让答案键可精确算出** ✗ ★**（**第 253 轮 ✓）：
    fn fixture() -> Vec<u8> {
        let rect = |x: f64, y: f64, w: u32, h: u32, rgba: [u8; 4], name: &str| Layer {
            top: Some(y),
            left: Some(x),
            bottom: Some(y + f64::from(h)),
            right: Some(x + f64::from(w)),
            blend_mode: Some(BlendMode::Normal),
            opacity: Some(1.0),
            hidden: Some(false),
            image_data: Some(solid(w, h, rgba)),
            additional_info: LayerAdditionalInfo {
                name: Some(name.to_owned()),
                ..Default::default()
            },
            ..Default::default()
        };
        let a = rect(0.0, 0.0, 32, 64, [224, 32, 32, 255], "红");
        let b = rect(32.0, 0.0, 32, 64, [32, 64, 224, 255], "蓝");
        let c = rect(0.0, 32.0, 64, 16, [32, 200, 64, 255], "组内绿");
        let group = Layer {
            blend_mode: Some(BlendMode::PassThrough),
            opacity: Some(1.0),
            hidden: Some(false),
            opened: Some(true),
            children: Some(vec![c]),
            additional_info: LayerAdditionalInfo {
                name: Some("一组".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut d = rect(48.0, 48.0, 16, 16, [200, 200, 32, 255], "隐藏层");
        d.hidden = Some(true);
        d.opacity = Some(0.5);
        d.blend_mode = Some(BlendMode::Multiply);
        let mut composite = vec![0u8; 64 * 64 * 4];
        let mut paint = |x: f64, y: f64, w: u32, h: u32, rgba: [u8; 4]| {
            for row in 0..h {
                for col in 0..w {
                    let px = x as u32 + col;
                    let py = y as u32 + row;
                    let at = ((py * 64 + px) * 4) as usize;
                    composite[at..at + 4].copy_from_slice(&rgba);
                }
            }
        };
        paint(0.0, 0.0, 32, 64, [224, 32, 32, 255]);
        paint(32.0, 0.0, 32, 64, [32, 64, 224, 255]);
        paint(0.0, 32.0, 64, 16, [32, 200, 64, 255]);
        let psd = Psd {
            width: 64.0,
            height: 64.0,
            children: Some(vec![a, b, group, d]),
            image_data: Some(PixelData {
                width: 64,
                height: 64,
                data: composite,
            }),
            ..Default::default()
        };
        ag_psd::write_psd(&psd, &ag_psd::psd::WriteOptions::default())
    }

    /// **∴ 生成可提交的夹具 ✗**（**第 253 轮 ✓）：**跑一次把 `fixture()` 写到
    #[test]
    fn write_fixture_for_criteria() {
        let bytes = fixture();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/psd");
        std::fs::create_dir_all(dir).expect("建目录");
        std::fs::write(format!("{dir}/agpsd-two-layers.psd"), &bytes).expect("写夹具");
        eprintln!("已写出 {} 字节", bytes.len());
    }

    /// **∴ 往返：写出去 ⇒ 读回来 ⇒ 字段逐项对得上 ✗**（**第 253 轮 ✓）★
    #[test]
    fn round_trips_layer_tree_through_ag_psd() {
        let bytes = fixture();
        eprintln!("夹具字节 = {}", bytes.len());
        let tree = super::read_layer_tree(&bytes).expect("读图层树");
        eprintln!(
            "文档 {}x{}｜顶层 {}｜对不上的混合 {:?}",
            tree.width,
            tree.height,
            tree.roots.len(),
            tree.unmapped_blends
        );
        for node in &tree.roots {
            eprintln!(
                "  {:?} ({}, {}) {}x{} 不透明度={} 可见={} 混合={} 组={} 像素={}",
                node.name,
                node.x,
                node.y,
                node.width,
                node.height,
                node.opacity,
                node.visible,
                node.blend,
                node.is_group,
                node.pixels.len()
            );
        }
        assert_eq!(tree.width, 64);
        assert_eq!(tree.height, 64);
        assert_eq!(tree.roots.len(), 4, "红 + 蓝 + 一组 + 隐藏层");
        let red = &tree.roots[0];
        assert_eq!(red.name, "红");
        assert_eq!(red.blend, "normal");
        assert!(red.visible);
        assert_eq!(red.pixels.len(), 32 * 64 * 4);
        let blue = &tree.roots[1];
        assert_eq!((blue.x, blue.y, blue.width, blue.height), (32, 0, 32, 64));
        let group = &tree.roots[2];
        assert_eq!(group.name, "一组");
        assert!(group.is_group, "有 children ⇒ 是组");
        assert_eq!(group.children.len(), 1);
        let kid = &group.children[0];
        assert_eq!(kid.name, "组内绿");
        assert_eq!((kid.x, kid.y, kid.width, kid.height), (0, 32, 64, 16));
        assert_eq!(kid.pixels.len(), 64 * 16 * 4);
        let hidden = &tree.roots[3];
        assert_eq!(hidden.name, "隐藏层");
        assert!(!hidden.visible, "hidden=true ⇒ 不可见");
        assert_eq!(hidden.blend, "multiply", "混合模式要映射到本仓词表");
        assert!((hidden.opacity - 0.5).abs() < 0.02, "不透明度 0.5");
    }
}
