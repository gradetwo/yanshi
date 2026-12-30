//! **PSD 只读导入** ✓（设计第 17 章把"PSD 只读导入"列为后续项 ✓ —— 本轮实现它 ✓）。

/// 解析错误 ✓（每条都带上**具体原因** ✓，便于工具层原样回报 ✓）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsdError {
    /// 面向用户的说明 ✓。
    pub message: String,
}

impl PsdError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl core::fmt::Display for PsdError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.message)
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *bytes.get(at)?,
        *bytes.get(at + 1)?,
        *bytes.get(at + 2)?,
        *bytes.get(at + 3)?,
    ]))
}

/// **解析 PSD，取出合成图** ✓ ⇒ `(宽, 高, RGBA8)` ✓。
pub fn decode_psd(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), PsdError> {
    if bytes.len() < 26 {
        return Err(PsdError::new("文件太短，不像 PSD"));
    }
    if &bytes[0..4] != b"8BPS" {
        return Err(PsdError::new("缺少 PSD 签名 8BPS"));
    }
    let version = u16_at(bytes, 4).unwrap_or(0);
    if version != 1 {
        return Err(PsdError::new(format!(
            "PSD 版本 {version} 不支持（只支持版本 1；版本 2 是 PSB 大文档格式）"
        )));
    }
    let channels = u16_at(bytes, 12).unwrap_or(0);
    let height = u32_at(bytes, 14).unwrap_or(0);
    let width = u32_at(bytes, 18).unwrap_or(0);
    let depth = u16_at(bytes, 22).unwrap_or(0);
    let mode = u16_at(bytes, 24).unwrap_or(0);
    if width == 0 || height == 0 {
        return Err(PsdError::new("PSD 的宽或高为 0"));
    }
    if depth != 8 {
        return Err(PsdError::new(format!(
            "位深 {depth} 不支持（只支持 8 位；16/32 位请先导出为 8 位）"
        )));
    }
    if mode != 3 {
        return Err(PsdError::new(format!(
            "色彩模式 {mode} 不支持（只支持 RGB=3；灰度/CMYK/索引色请先转换）"
        )));
    }
    let mut at = 26usize;
    let color_mode_len =
        u32_at(bytes, at).ok_or_else(|| PsdError::new("色彩模式数据段截断"))? as usize;
    at += 4 + color_mode_len;
    let resources_len = u32_at(bytes, at).ok_or_else(|| PsdError::new("图像资源段截断"))? as usize;
    at += 4 + resources_len;
    let layers_len = u32_at(bytes, at).ok_or_else(|| PsdError::new("图层与蒙版段截断"))? as usize;
    at += 4 + layers_len;
    if at + 2 > bytes.len() {
        return Err(PsdError::new("合成图段截断（缺少压缩方式）"));
    }
    let compression = u16_at(bytes, at).ok_or_else(|| PsdError::new("缺少压缩方式"))?;
    at += 2;
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return Err(PsdError::new(format!(
            "PSD 尺寸 {width}×{height} 超出安全上限（1..=16384）"
        )));
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .filter(|&p| p <= 64_000_000)
        .ok_or_else(|| PsdError::new("PSD 像素总量超出上限（64M）"))?;
    let total_channels = channels.max(1) as usize;
    let channels16 = channels.clamp(1, 4) as usize;
    let raw: std::borrow::Cow<'_, [u8]> = match compression {
        0 => {
            let need = pixels * channels16;
            let slice = bytes
                .get(at..at + need)
                .ok_or_else(|| PsdError::new("合成图数据不足（原始压缩）"))?;
            std::borrow::Cow::Borrowed(slice)
        }
        1 => {
            let total_rows = height as usize * total_channels;
            let decode_rows = height as usize * channels16;
            let lengths_end = at + total_rows * 2;
            let lengths_bytes = bytes
                .get(at..lengths_end)
                .ok_or_else(|| PsdError::new("RLE 行长度表截断"))?;
            let mut cursor = lengths_end;
            let mut out = Vec::with_capacity(pixels * channels16);
            for pair in lengths_bytes[..decode_rows * 2].chunks_exact(2) {
                let length = u16::from_be_bytes([pair[0], pair[1]]) as usize;
                let end = cursor + length;
                let row = bytes
                    .get(cursor..end)
                    .ok_or_else(|| PsdError::new("RLE 数据截断"))?;
                packbits_row(row, &mut out)?;
                cursor = end;
            }
            std::borrow::Cow::Owned(out)
        }
        other => {
            return Err(PsdError::new(format!(
                "压缩方式 {other} 不支持（只支持 0=原始 与 1=RLE；ZIP 压缩是 PSB 才有的）"
            )))
        }
    };
    if raw.len() < pixels * channels16 {
        return Err(PsdError::new("合成图数据不足（解压后）"));
    }
    let r_plane = &raw[..pixels];
    let g_plane = if channels16 > 1 {
        &raw[pixels..pixels * 2]
    } else {
        r_plane
    };
    let b_plane = if channels16 > 2 {
        &raw[pixels * 2..pixels * 3]
    } else {
        r_plane
    };
    let a_plane = if channels16 > 3 {
        Some(&raw[pixels * 3..pixels * 4])
    } else {
        None
    };
    let mut rgba = vec![0u8; pixels * 4];
    crate::simd::planar_rgba8_interleave(r_plane, g_plane, b_plane, a_plane, &mut rgba);
    Ok((width, height, rgba))
}

fn packbits_row(row: &[u8], out: &mut Vec<u8>) -> Result<(), PsdError> {
    let mut at = 0usize;
    while at < row.len() {
        let control = row[at] as i8;
        at += 1;
        if control >= 0 {
            let count = control as usize + 1;
            let end = at + count;
            let slice = row
                .get(at..end)
                .ok_or_else(|| PsdError::new("PackBits 原样段截断"))?;
            out.extend_from_slice(slice);
            at = end;
        } else if control != -128 {
            let count = 1 - control as isize;
            let value = *row
                .get(at)
                .ok_or_else(|| PsdError::new("PackBits 重复段截断"))?;
            at += 1;
            out.resize(out.len() + count as usize, value);
        }
    }
    Ok(())
}

/// **写一个最小可用的 PSD** ✓ —— **只给测试与往返自检用** ✗（本项目**不产出** PSD ✓，只读 ✓）。
pub fn encode_psd(
    width: u32,
    height: u32,
    rgba: &[u8],
    channels: u16,
    compression: u16,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&[0u8; 6]);
    out.extend_from_slice(&channels.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes()); // 位深 8 ✓
    out.extend_from_slice(&3u16.to_be_bytes()); // RGB ✓
    out.extend_from_slice(&0u32.to_be_bytes()); // 色彩模式数据 ✓
    out.extend_from_slice(&0u32.to_be_bytes()); // 图像资源 ✓
    out.extend_from_slice(&0u32.to_be_bytes()); // 图层与蒙版 ✓
    out.extend_from_slice(&compression.to_be_bytes());
    let count = (width as usize) * (height as usize);
    let ch = channels as usize;
    let deinterleave_into = |dst: &mut [u8]| {
        if ch == 4 {
            let (p01, p23) = dst.split_at_mut(count * 2);
            let (pr, pg) = p01.split_at_mut(count);
            let (pb, pa) = p23.split_at_mut(count);
            crate::simd::rgba8_deinterleave_planes(rgba, pr, pg, pb, Some(pa));
        } else if ch == 3 {
            let (pr, pgb) = dst.split_at_mut(count);
            let (pg, pb) = pgb.split_at_mut(count);
            crate::simd::rgba8_deinterleave_planes(rgba, pr, pg, pb, None);
        } else {
            for channel in 0..ch {
                let c_idx = channel.min(3);
                let plane = &mut dst[channel * count..(channel + 1) * count];
                for (slot, px) in plane.iter_mut().zip(rgba.chunks_exact(4)) {
                    *slot = px[c_idx];
                }
            }
        }
    };

    if compression == 0 {
        let header_len = out.len();
        out.resize(header_len + count * ch, 0);
        deinterleave_into(&mut out[header_len..]);
    } else {
        let mut planes = vec![0u8; count * ch];
        deinterleave_into(&mut planes);
        let w = width as usize;
        let h = height as usize;
        let encode_channel = |plane: &[u8]| -> (Vec<u16>, Vec<u8>) {
            let mut lens = Vec::with_capacity(h);
            let mut data = Vec::with_capacity(plane.len() / 2 + h * 4);
            for row in plane.chunks(w) {
                let start = data.len();
                packbits_encode_into(row, &mut data);
                lens.push((data.len() - start) as u16);
            }
            (lens, data)
        };
        #[allow(unused_mut, unused_assignments)]
        let mut encoded_channels: Option<Vec<(Vec<u16>, Vec<u8>)>> = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && ch > 1 && count >= crate::rows::PARALLEL_MIN_PIXELS {
                let ch_per_worker = ch.div_ceil(workers);
                let groups: Vec<Vec<(Vec<u16>, Vec<u8>)>> = std::thread::scope(|scope| {
                    let handles: Vec<_> = planes
                        .chunks(ch_per_worker * count)
                        .map(|group| {
                            scope.spawn(move || {
                                group.chunks(count).map(encode_channel).collect::<Vec<_>>()
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|h| h.join().expect("psd encode worker panicked"))
                        .collect()
                });
                encoded_channels = Some(groups.into_iter().flatten().collect());
            }
        }
        let encoded =
            encoded_channels.unwrap_or_else(|| planes.chunks(count).map(encode_channel).collect());
        let total_rows: usize = encoded.iter().map(|(l, _)| l.len()).sum();
        let total_data: usize = encoded.iter().map(|(_, d)| d.len()).sum();
        out.reserve(total_rows * 2 + total_data);
        for (lens, _) in &encoded {
            for &len in lens {
                out.extend_from_slice(&len.to_be_bytes());
            }
        }
        for (_, data) in &encoded {
            out.extend_from_slice(data);
        }
    }
    out
}

fn packbits_encode_into(row: &[u8], out: &mut Vec<u8>) {
    let n = row.len();
    let mut at = 0usize;
    while at < n {
        let b = row[at];
        if at + 2 < n && row[at + 1] == b && row[at + 2] == b {
            let mut run = 3usize;
            let max_run = (n - at).min(128);
            while run < max_run && row[at + run] == b {
                run += 1;
            }
            out.push((1i16 - run as i16) as i8 as u8);
            out.push(b);
            at += run;
            continue;
        }
        let start = at;
        let limit = (start + 128).min(n);
        at += 1;
        while at < limit {
            if at + 2 < n && row[at] == row[at + 1] && row[at] == row[at + 2] {
                break;
            }
            at += 1;
        }
        let count = at - start;
        out.push((count - 1) as u8);
        out.extend_from_slice(&row[start..at]);
    }
}

/// **★ PSD 里的一层（**或一组 ✓）✗ ★**（**第 253 轮 ✓；**只留要映射的字段 ✓）★
#[derive(Debug, Clone, PartialEq)]
pub struct PsdLayerNode {
    /// **图层名 ✗**（取自 `luni`／`luni` 缺失时的 Pascal 名 ✓；**组也有名 ✓）★
    pub name: String,
    /// 左上角（文档坐标 ✓）。
    pub x: i64,
    /// 左上角（文档坐标 ✓）。
    pub y: i64,
    /// 宽（**组为 0 ✓）★
    pub width: u32,
    /// 高（**组为 0 ✓）★
    pub height: u32,
    /// **不透明度 ✗**（**归一到 0..1 ✓ —— 库给的是 0..1 ✓ 实测过 ✓）★
    pub opacity: f64,
    /// 可见（**库给的是 `hidden` ⇒ **取反 ✓）★
    pub visible: bool,
    /// **混合模式 ✗**（**映射进本仓的 11 个词 ✗ 对不上的落 `normal` 并记进
    pub blend: String,
    /// 是不是图层组（**库用 `children` 表示 ✓）★
    pub is_group: bool,
    /// **组的展开态 ✗**（**`lsct` 的 open／closed ✓；非组恒 true ✓）★
    pub open: bool,
    /// **RGBA8 像素 ✗**（**组为空 ✓；**∴ 库给的就是 RGBA ✓ 实测过 ✓）★
    pub pixels: Vec<u8>,
    /// 子层（**组的成员 ✓；Phase 1 只用到一层 ✗ 但结构照收 ✓）★
    pub children: Vec<PsdLayerNode>,
}

/// **★ 一次读出来的图层树 ✗ ★**（**第 253 轮 ✓）★
#[derive(Debug, Clone, PartialEq)]
pub struct PsdLayerTree {
    /// 文档宽 ✓。
    pub width: u32,
    /// 文档高 ✓。
    pub height: u32,
    /// 顶层（**含组 ✓，顺序与 PSD 自下而上一致 ✓ —— **∴ 要翻一次才是 yanshi 的 z 序 ✓）★
    pub roots: Vec<PsdLayerNode>,
    /// **∴ 对不上本仓词表的混合模式 ✗**（**去重后的原名 ✓）⇒ **∴ 让调用方**如实报出来** ✓ ★
    pub unmapped_blends: Vec<String>,
}

fn map_blend(mode: ag_psd::psd::BlendMode) -> Option<&'static str> {
    use ag_psd::psd::BlendMode as M;
    Some(match mode {
        M::Normal => "normal",
        M::Multiply => "multiply",
        M::Screen => "screen",
        M::Overlay => "overlay",
        M::Darken => "darken",
        M::Lighten => "lighten",
        M::ColorDodge => "color_dodge",
        M::Difference => "difference",
        M::LinearDodge => "linear_dodge",
        M::LinearBurn => "subtract", // **∴ 本仓最近的等价物 ✓**（如实：不是逐位等价 ✓）
        M::ColorBurn => "color_burn",
        M::HardLight => "hard_light",
        M::SoftLight => "soft_light",
        M::LinearLight => "linear_light",
        M::Exclusion => "exclusion",
        M::Hue => "hue",
        M::Saturation => "saturation",
        M::Color => "color",
        M::Luminosity => "luminosity",
        M::PassThrough => "normal", // **∴ 组用 ✓**（本仓没有 pass-through ✓）
        _ => return None,
    })
}

fn layer_to_node(layer: &ag_psd::psd::Layer, unmapped: &mut Vec<String>) -> PsdLayerNode {
    let name = layer
        .additional_info
        .name
        .clone()
        .unwrap_or_else(|| "图层".to_owned());
    let (left, top) = (layer.left.unwrap_or(0.0), layer.top.unwrap_or(0.0));
    let (right, bottom) = (layer.right.unwrap_or(left), layer.bottom.unwrap_or(top));
    let mut width = (right - left).max(0.0) as u32;
    let mut height = (bottom - top).max(0.0) as u32;
    let mut pixels = Vec::new();
    if let Some(image) = layer.image_data.as_ref() {
        width = image.width;
        height = image.height;
        pixels = image.data.clone();
    }
    let children: Vec<PsdLayerNode> = layer
        .children
        .as_ref()
        .map(|kids| kids.iter().map(|k| layer_to_node(k, unmapped)).collect())
        .unwrap_or_default();
    let is_group = layer.children.is_some();
    let blend = match layer.blend_mode {
        Some(mode) => match map_blend(mode) {
            Some(name) => name.to_owned(),
            None => {
                let raw = format!("{mode:?}");
                if !unmapped.contains(&raw) {
                    unmapped.push(raw);
                }
                "normal".to_owned()
            }
        },
        None => "normal".to_owned(),
    };
    PsdLayerNode {
        name,
        x: left.round() as i64,
        y: top.round() as i64,
        width,
        height,
        opacity: layer.opacity.unwrap_or(1.0).clamp(0.0, 1.0),
        visible: !layer.hidden.unwrap_or(false),
        blend,
        is_group,
        open: layer.opened.unwrap_or(true),
        pixels,
        children,
    }
}

/// **★ 要写出去的一层 ✗ ★**（**第 253 轮 ✓）：**与 `PsdLayerNode` 对称 ✓
#[derive(Debug, Clone, PartialEq)]
pub struct PsdOutLayer {
    /// 图层名 ✓。
    pub name: String,
    /// 可见（**写出时取反成 `hidden` ✓）★
    pub visible: bool,
    /// 不透明度（**0..1 ✓）★
    pub opacity: f64,
    /// **本仓词表的混合模式 ✗**（**未知的按 `normal` 处理 ✓）★
    pub blend: String,
    /// 是不是组（**组没有像素 ✗ 只有 children ✓）★
    pub is_group: bool,
    /// **RGBA8 ✗ 尺寸与 `width/height` 对应**（**组为空 ✓）★
    pub pixels: Vec<u8>,
    /// 像素宽 ✓。
    pub width: u32,
    /// 像素高 ✓。
    pub height: u32,
    /// 子层（**Phase 1：一层 ✓）★
    pub children: Vec<PsdOutLayer>,
}

fn to_ag_blend(name: &str) -> ag_psd::psd::BlendMode {
    use ag_psd::psd::BlendMode as M;
    match name {
        "multiply" => M::Multiply,
        "screen" => M::Screen,
        "overlay" => M::Overlay,
        "darken" => M::Darken,
        "lighten" => M::Lighten,
        "color_dodge" => M::ColorDodge,
        "difference" => M::Difference,
        "soft_light" => M::SoftLight,
        "linear_light" => M::LinearLight,
        "add" | "linear_dodge" => M::LinearDodge,
        "color_burn" => M::ColorBurn,
        "hard_light" => M::HardLight,
        "exclusion" => M::Exclusion,
        "hue" => M::Hue,
        "saturation" => M::Saturation,
        "color" => M::Color,
        "luminosity" => M::Luminosity,
        "subtract" => M::LinearBurn,
        _ => M::Normal,
    }
}

fn out_to_ag(layer: &PsdOutLayer) -> ag_psd::psd::Layer {
    use ag_psd::psd::{Layer, LayerAdditionalInfo, PixelData};
    let hidden = !layer.visible;
    Layer {
        top: Some(0.0),
        left: Some(0.0),
        bottom: Some(f64::from(layer.height)),
        right: Some(f64::from(layer.width)),
        blend_mode: Some(if layer.is_group && layer.blend == "normal" {
            ag_psd::psd::BlendMode::PassThrough
        } else {
            to_ag_blend(&layer.blend)
        }),
        opacity: Some(layer.opacity.clamp(0.0, 1.0)),
        hidden: Some(hidden),
        children: if layer.children.is_empty() {
            None
        } else {
            Some(layer.children.iter().map(out_to_ag).collect())
        },
        image_data: if layer.is_group || layer.pixels.is_empty() {
            None
        } else {
            Some(PixelData {
                width: layer.width,
                height: layer.height,
                data: layer.pixels.clone(),
            })
        },
        additional_info: LayerAdditionalInfo {
            name: Some(layer.name.clone()),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// **★ 把一棵（自有类型的）图层树**写成 PSD 字节** ✗ ★**（**第 253 轮 ✓）★
#[must_use]
pub fn write_layer_tree(
    width: u32,
    height: u32,
    composite: &[u8],
    roots: &[PsdOutLayer],
) -> Vec<u8> {
    use ag_psd::psd::{PixelData, Psd};
    let psd = Psd {
        width: f64::from(width),
        height: f64::from(height),
        children: if roots.is_empty() {
            None
        } else {
            Some(roots.iter().map(out_to_ag).collect())
        },
        image_data: Some(PixelData {
            width,
            height,
            data: composite.to_vec(),
        }),
        ..Default::default()
    };
    ag_psd::write_psd(&psd, &ag_psd::psd::WriteOptions::default())
}

/// **读一个 PSD 的**图层树** ✗ ★**（**第 253 轮 ✓；**压平那条路仍走 [`decode_psd`] ✓）★
pub fn read_layer_tree(bytes: &[u8]) -> Result<PsdLayerTree, PsdError> {
    let options = ag_psd::psd::ReadOptions {
        use_image_data: Some(true),
        skip_layer_image_data: Some(false),
        skip_composite_image_data: Some(false),
        ..Default::default()
    };
    let psd = ag_psd::read_psd(bytes, &options)
        .map_err(|error| PsdError::new(format!("ag-psd 读失败：{error}")))?;
    let mut unmapped = Vec::new();
    let roots = psd
        .children
        .as_ref()
        .map(|kids| {
            kids.iter()
                .map(|k| layer_to_node(k, &mut unmapped))
                .collect()
        })
        .unwrap_or_default();
    Ok(PsdLayerTree {
        width: psd.width.round().max(0.0) as u32,
        height: psd.height.round().max(0.0) as u32,
        roots,
        unmapped_blends: unmapped,
    })
}

#[cfg(test)]
#[path = "psd_tests.rs"]
mod psd_tests;
