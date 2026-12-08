//! 解码边界（设计 5.2）：**全仓唯一允许 `use rawler` 的文件**（治理规矩同

use rawler::decoders::RawDecodeParams;
use rawler::imgop::Rect;
use rawler::rawsource::RawSource;
use rawler::{Orientation, RawImage, RawImageData};

use crate::error::{RawError, Result};
use crate::frame::{
    CalibrationMatrix, Channel, DecodedRaw, LensExif, RawFileMeta, RawFrame, RecordContext,
};

/// 解码器身份（留痕记录用）。版本字面与 Cargo.toml 的 rawler 依赖锁定一致，
pub const DECODER_NAME: &str = "rawler";
pub const DECODER_VERSION: &str = "0.7.2";

/// 字节 → 解码产物（帧 + 文件元数据）。任一环节失败走 `RawError`，不 panic。
pub fn decode_bytes(bytes: &[u8]) -> Result<DecodedRaw> {
    let source_format = sniff_format(bytes);
    let source = RawSource::new_from_slice(bytes);
    let decoder = rawler::get_decoder(&source)
        .map_err(|e| RawError::Decode(format!("无法识别 RAW 格式：{e}")))?;
    let params = RawDecodeParams::default();
    let raw = decoder
        .raw_image(&source, &params, false)
        .map_err(|e| RawError::Decode(e.to_string()))?;
    let mut metadata = decoder.raw_metadata(&source, &params).ok();
    if let Some(metadata) = &mut metadata {
        if metadata.exif.lens_make.is_none() || metadata.exif.lens_model.is_none() {
            use rawler::decoders::WellKnownIFD;
            use rawler::tags::ExifTag;
            if let Ok(Some(exif_ifd)) = decoder.ifd(WellKnownIFD::Exif) {
                if metadata.exif.lens_make.is_none() {
                    metadata.exif.lens_make = exif_ifd
                        .get_entry(ExifTag::LensMake)
                        .and_then(|entry| entry.value.as_string().cloned());
                }
                if metadata.exif.lens_model.is_none() {
                    metadata.exif.lens_model = exif_ifd
                        .get_entry(ExifTag::LensModel)
                        .and_then(|entry| entry.value.as_string().cloned());
                }
            }
        }
    }
    let model = metadata.as_ref().map(|m| m.model.as_str()).unwrap_or("");
    let makernote_orientation = read_makernote_orientation(decoder.as_ref(), bytes, model);
    let mut decoded = map_decoded(
        raw,
        metadata.as_ref(),
        &source_format,
        makernote_orientation,
    )?;
    attach_file_lens_and_crop(&mut decoded, decoder.as_ref(), metadata.as_ref());
    Ok(decoded)
}

/// 第四包补挂：文件自带镜头校正（DNG OpcodeList2）与本图画幅系数。
fn attach_file_lens_and_crop(
    decoded: &mut DecodedRaw,
    decoder: &dyn rawler::decoders::Decoder,
    metadata: Option<&rawler::decoders::RawMetadata>,
) {
    use rawler::decoders::WellKnownIFD;
    use rawler::formats::tiff::Value;
    use rawler::tags::DngTag;
    for wk in [WellKnownIFD::Raw, WellKnownIFD::Root] {
        if let Ok(Some(ifd)) = decoder.ifd(wk) {
            if let Some(entry) = ifd.get_entry(DngTag::OpcodeList2) {
                let bytes = match &entry.value {
                    Value::Undefined(bytes) | Value::Byte(bytes) => Some(bytes.clone()),
                    _ => None,
                };
                if let Some(bytes) = bytes {
                    let (parsed, mut notes) = crate::dng_opcode::parse_opcode_list2(&bytes);
                    decoded.file_lens = parsed;
                    if let Some(file_lens) = &decoded.file_lens {
                        if !file_lens.skipped_opcodes.is_empty() {
                            notes.push(format!(
                                "文件 OpcodeList2 中未执行的 opcode：{:?}（本引擎只执行 WarpRectilinear 与 FixVignetteRadial）",
                                file_lens.skipped_opcodes
                            ));
                        }
                    }
                    decoded.notes.append(&mut notes);
                    break;
                }
            }
        }
    }
    let focal = metadata
        .and_then(|m| m.exif.focal_length)
        .map(|r| r.as_f32());
    if let (Some(focal), Ok(Some(exif_ifd))) = (focal, decoder.ifd(WellKnownIFD::Exif)) {
        use rawler::tags::ExifTag;
        if let Some(entry) = exif_ifd.get_entry(ExifTag::FocalLengthIn35mmFormat) {
            let equiv = match &entry.value {
                Value::Short(values) => values.first().map(|&v| v as f32),
                Value::Long(values) => values.first().map(|&v| v as f32),
                _ => None,
            };
            if let Some(equiv) = equiv {
                if focal > 0.0 && equiv > 0.0 {
                    decoded.crop_factor = Some(equiv / focal);
                }
            }
        }
    }
}

/// `RawImage` → 自有帧 + 元数据（映射规则全在这一处，设计 5.2）。
fn map_decoded(
    raw: RawImage,
    metadata: Option<&rawler::decoders::RawMetadata>,
    source_format: &str,
    makernote_orientation: Option<u16>,
) -> Result<DecodedRaw> {
    if raw.cpp != 1 {
        return Err(RawError::UnsupportedData(format!(
            "每像素采样数 cpp={}（已是多通道数据），一期只支持单通道马赛克",
            raw.cpp
        )));
    }
    let (full_w, full_h) = (raw.width, raw.height);
    let (ax, ay, crop_w, crop_h, mut notes) = active_crop(&raw, full_w, full_h);
    let mosaic: Vec<f32> = match &raw.data {
        RawImageData::Integer(values) => {
            if values.len() != full_w * full_h {
                return Err(RawError::InvalidFrame(format!(
                    "解码像素数 {} 与全幅尺寸 {full_w}×{full_h} 对不上",
                    values.len()
                )));
            }
            let mut mosaic = Vec::with_capacity(crop_w * crop_h);
            for y in 0..crop_h {
                let start = (ay + y) * full_w + ax;
                mosaic.extend(values[start..start + crop_w].iter().map(|&v| v as f32));
            }
            mosaic
        }
        RawImageData::Float(_) => {
            return Err(RawError::UnsupportedData(
                "浮点马赛克数据（float DNG 等）一期不支持".to_string(),
            ));
        }
    };
    let cfa = derive_cfa(&raw, ax, ay, crop_w, crop_h)?;
    if raw.blacklevel.levels.is_empty() || raw.whitelevel.0.is_empty() {
        return Err(RawError::InvalidFrame("解码器未给出黑／白电平".to_string()));
    }
    let period = cfa.period();
    let black_full: Vec<f32> = raw.blacklevel.levels.iter().map(|v| v.as_f32()).collect();
    let black_levels = remap_levels(
        &black_full,
        raw.blacklevel.width,
        raw.blacklevel.height,
        period,
        ax,
        ay,
    )?;
    let white_full: Vec<f32> = raw.whitelevel.0.iter().map(|&v| v as f32).collect();
    let (white_w, white_h) = match white_full.len() {
        1 => (1, 1),
        n if n == period * period => (period, period),
        n => {
            return Err(RawError::InvalidFrame(format!(
                "白电平长度 {n} 与 CFA 周期 {period} 对不齐"
            )));
        }
    };
    let white_levels = remap_levels(&white_full, white_w, white_h, period, ax, ay)?;
    let wb = [raw.wb_coeffs[0], raw.wb_coeffs[1], raw.wb_coeffs[2]];
    let wb_multipliers = if wb.iter().all(|&v| v > 0.0 && v.is_finite()) {
        Some(wb)
    } else {
        None
    };
    let as_shot_neutral = wb_multipliers.map(|w| [1.0 / w[0], 1.0 / w[1], 1.0 / w[2]]);
    let mut calibrations: Vec<CalibrationMatrix> = Vec::new();
    for (illuminant, flat) in &raw.color_matrix {
        let matrix = match flat.len() {
            9 | 12 => {
                let mut m = [[0.0f32; 3]; 3];
                for i in 0..3 {
                    for j in 0..3 {
                        m[i][j] = flat[i * 3 + j];
                    }
                }
                m
            }
            other => {
                notes.push(format!(
                    "色彩标定矩阵长度为 {other}（预期 9/12），已跳过该组标定"
                ));
                continue;
            }
        };
        calibrations.push(CalibrationMatrix {
            illuminant_kelvin: illuminant_kelvin(*illuminant),
            xyz_to_cam: matrix,
        });
    }
    calibrations.sort_by(|a, b| {
        a.illuminant_kelvin
            .unwrap_or(f32::INFINITY)
            .partial_cmp(&b.illuminant_kelvin.unwrap_or(f32::INFINITY))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if calibrations.len() > 2 {
        let last = calibrations[calibrations.len() - 1];
        let first = calibrations[0];
        calibrations = vec![first, last];
        notes.push("色彩标定矩阵超过两组，仅保留色温两端".to_string());
    }
    let exif_orientation = metadata.and_then(|m| m.exif.orientation);
    let orientation = resolve_orientation(raw.orientation, exif_orientation);
    if !matches!(exif_orientation, Some(v) if (1..=8).contains(&v)) {
        notes.push(match exif_orientation {
            Some(v) => format!(
                "EXIF Orientation 值 {v} 超出 1–8，已忽略；方向按解码器字段取 {orientation}"
            ),
            None => format!(
                "文件无可用 EXIF Orientation，方向按解码器字段取 {orientation}（rawler 0.7.2 对非 DNG／QTK 格式该字段恒为 Normal，未必是真值）"
            ),
        });
    }
    if let Some(note) =
        orientation_conflict_note(exif_orientation, makernote_orientation, orientation)
    {
        notes.push(note);
    }
    let frame = RawFrame {
        width: crop_w,
        height: crop_h,
        mosaic,
        cfa,
        black_levels,
        white_levels,
        wb_multipliers,
        as_shot_neutral,
        color_matrices: calibrations,
        baseline_exposure_ev: None,
        orientation,
    };
    let file_meta = map_file_meta(&raw, metadata, source_format, orientation);
    Ok(DecodedRaw {
        frame,
        file_meta,
        notes,
        crop_factor: None,
        file_lens: None,
    })
}

/// active area → (左, 上, 宽, 高)。缺失 = 全幅；形状非法 = 回退全幅
fn active_crop(
    raw: &RawImage,
    full_w: usize,
    full_h: usize,
) -> (usize, usize, usize, usize, Vec<String>) {
    let mut notes = Vec::new();
    let Some(rect) = &raw.active_area else {
        return (0, 0, full_w, full_h, notes);
    };
    let [l, t, r, b] = rect_ltrb(rect);
    if r <= l || b <= t || r > full_w || b > full_h {
        notes.push(format!(
            "ActiveArea [{l}, {t}, {r}, {b}] 形状非法，已回退为全幅 {full_w}×{full_h}"
        ));
        return (0, 0, full_w, full_h, notes);
    }
    (l, t, r - l, b - t, notes)
}

fn rect_ltrb(rect: &Rect) -> [usize; 4] {
    rect.as_ltrb()
}

/// 由全幅 CFA 在裁后帧上推导 CFA 网格，并用探针点校验周期性
fn derive_cfa(
    raw: &RawImage,
    ax: usize,
    ay: usize,
    crop_w: usize,
    crop_h: usize,
) -> Result<crate::frame::CfaGrid> {
    let cfa = &raw.camera.cfa;
    if !cfa.is_valid() {
        return Err(RawError::UnsupportedData(
            "解码器未给出有效 CFA（单色／线性数据一期不支持）".to_string(),
        ));
    }
    let channel = |fx: usize, fy: usize| -> Option<Channel> {
        match cfa.color_at(fy, fx) {
            0 => Some(Channel::R),
            1 => Some(Channel::G),
            2 => Some(Channel::B),
            _ => None,
        }
    };
    if cfa.width != cfa.height || cfa.width < 2 {
        return Err(RawError::NonBayerCfa {
            pattern: cfa.name.clone(),
        });
    }
    let period = cfa.width;
    let mut cells = Vec::with_capacity(period * period);
    for y in 0..period {
        for x in 0..period {
            let Some(c) = channel(ax + x, ay + y) else {
                return Err(RawError::NonBayerCfa {
                    pattern: cfa.name.clone(),
                });
            };
            cells.push(c);
        }
    }
    if period == 2 {
        let cell = [cells[0], cells[1], cells[2], cells[3]];
        let Some(pattern) = crate::frame::CfaPattern::from_cell(cell) else {
            return Err(RawError::NonBayerCfa {
                pattern: cfa.name.clone(),
            });
        };
        let probes_x = [
            0usize,
            1,
            crop_w / 2,
            crop_w.saturating_sub(2),
            crop_w.saturating_sub(1),
        ];
        let probes_y = [
            0usize,
            1,
            crop_h / 2,
            crop_h.saturating_sub(2),
            crop_h.saturating_sub(1),
        ];
        for &y in &probes_y {
            for &x in &probes_x {
                if x >= crop_w || y >= crop_h {
                    continue;
                }
                if channel(ax + x, ay + y) != Some(pattern.channel_at(x, y)) {
                    return Err(RawError::NonBayerCfa {
                        pattern: cfa.name.clone(),
                    });
                }
            }
        }
        return Ok(crate::frame::CfaGrid::from_bayer(pattern));
    }
    let grid = crate::frame::CfaGrid::new(period, cells, cfa.name.clone())?;
    let anchors_x = [0usize, crop_w / 2, crop_w.saturating_sub(period)];
    let anchors_y = [0usize, crop_h / 2, crop_h.saturating_sub(period)];
    for &oy in &anchors_y {
        for &ox in &anchors_x {
            if ox + period > crop_w || oy + period > crop_h {
                continue;
            }
            for dy in 0..period {
                for dx in 0..period {
                    if channel(ax + ox + dx, ay + oy + dy)
                        != Some(grid.channel_at(ox + dx, oy + dy))
                    {
                        return Err(RawError::NonBayerCfa {
                            pattern: cfa.name.clone(),
                        });
                    }
                }
            }
        }
    }
    Ok(grid)
}

/// 全幅相位电平 → 裁后帧相位电平（周期 N 口径）：裁后相位 (x, y) 处的
fn remap_levels(
    full: &[f32],
    src_w: usize,
    src_h: usize,
    period: usize,
    ax: usize,
    ay: usize,
) -> Result<Vec<f32>> {
    if full.len() == 1 && src_w == 1 && src_h == 1 {
        return Ok(vec![full[0]; period * period]);
    }
    if src_w != period || src_h != period || full.len() != period * period {
        return Err(RawError::InvalidFrame(format!(
            "电平数组形状 {src_w}×{src_h}（{} 元）与 CFA 周期 {period} 对不齐",
            full.len()
        )));
    }
    let mut out = vec![0.0f32; period * period];
    for (p, slot) in out.iter_mut().enumerate() {
        let (x, y) = (p % period, p / period);
        *slot = full[((ay + y) % period) * period + ((ax + x) % period)];
    }
    Ok(out)
}

/// 文件级元数据映射（设计 5.7 的 `raw_meta` 原料）。整表缺失 ⇒ 全 None，
fn map_file_meta(
    raw: &RawImage,
    metadata: Option<&rawler::decoders::RawMetadata>,
    source_format: &str,
    orientation: u32,
) -> RawFileMeta {
    let exif = metadata.map(|m| &m.exif);
    let lens_from_desc = metadata.and_then(|m| m.lens.as_ref()).map(|lens| {
        if lens.lens_make.is_empty() {
            lens.lens_model.clone()
        } else {
            format!("{} {}", lens.lens_make, lens.lens_model)
        }
    });
    let lens_from_exif =
        exif.and_then(
            |e| match (e.lens_make.as_deref(), e.lens_model.as_deref()) {
                (Some(make), Some(model)) => Some(format!("{make} {model}")),
                (None, Some(model)) => Some(model.to_string()),
                (Some(make), None) => Some(make.to_string()),
                (None, None) => None,
            },
        );
    let focal_mm = exif.and_then(|e| e.focal_length).map(|r| r.as_f32());
    let fnumber = exif.and_then(|e| e.fnumber).map(|r| r.as_f32());
    let lens_exif = if exif.is_some() || lens_from_desc.is_some() {
        Some(LensExif {
            make: exif.and_then(|e| e.lens_make.clone()),
            model: exif.and_then(|e| e.lens_model.clone()).or_else(|| {
                metadata
                    .and_then(|m| m.lens.as_ref())
                    .map(|l| l.lens_model.clone())
            }),
            focal_mm,
            fnumber,
            focus_distance_m: exif.and_then(|e| e.subject_distance).map(|r| r.as_f32()),
        })
    } else {
        None
    };
    RawFileMeta {
        make: Some(raw.make.clone()),
        model: Some(raw.model.clone()),
        lens: lens_from_desc.or(lens_from_exif),
        lens_exif,
        iso: exif.and_then(|e| e.iso_speed.or_else(|| e.iso_speed_ratings.map(u32::from))),
        exposure_time: exif.and_then(|e| e.exposure_time).map(|r| r.as_f32()),
        fnumber,
        focal_mm,
        date_time_original: exif.and_then(|e| e.date_time_original.clone()),
        orientation,
        bit_depth: Some(raw.bps as u32),
        source_format: source_format.to_string(),
    }
}

/// MakerNote 厂商方向读取（期 2 Y-02）：经解码器公开的 `ifd()` 接口取
fn read_makernote_orientation(
    decoder: &dyn rawler::decoders::Decoder,
    bytes: &[u8],
    model: &str,
) -> Option<u16> {
    use rawler::decoders::WellKnownIFD;
    use rawler::formats::tiff::ifd::OffsetMode;
    use rawler::formats::tiff::Value;
    use rawler::tags::ExifTag;
    let exif_ifd = decoder.ifd(WellKnownIFD::Exif).ok()??;
    let entry = exif_ifd.get_entry(ExifTag::MakerNotes)?;
    let mn_len = match &entry.value {
        Value::Undefined(data) | Value::Byte(data) => data.len(),
        _ => return None,
    };
    if mn_len < 16 {
        return None;
    }
    let mn_ifd = exif_ifd
        .parse_makernote(&mut std::io::Cursor::new(bytes), OffsetMode::Absolute, &[])
        .ok()??;
    makernote_orientation_from_ifd(&mn_ifd, model)
}

/// 已解析的 MakerNote IFD → 厂商方向（EXIF 式 1/3/6/8），纯函数。
fn makernote_orientation_from_ifd(mn_ifd: &rawler::formats::tiff::IFD, model: &str) -> Option<u16> {
    if let Some(blob) = undefined_bytes(mn_ifd, 0x9400) {
        if let Some(v) = sony_camera_orientation(blob, model) {
            return Some(v);
        }
    }
    if is_pentax_shotinfo_model(model) {
        if let Some(block) = undefined_bytes(mn_ifd, 0x0226) {
            if let Some(v) = pentax_shotinfo_orientation(block) {
                return Some(v);
            }
        }
    }
    if model.contains("K-3 Mark III") {
        if let Some(block) = undefined_bytes(mn_ifd, 0x022b) {
            if let Some(v) = pentax_levelinfo_orientation(block) {
                return Some(v);
            }
        }
    }
    None
}

/// MakerNote IFD 里取某标签的原始字节（UNDEFINED／BYTE 型）；类型不符 ⇒ `None`。
fn undefined_bytes(mn_ifd: &rawler::formats::tiff::IFD, tag: u16) -> Option<&[u8]> {
    match mn_ifd.entries.get(&tag)?.value {
        rawler::formats::tiff::Value::Undefined(ref bytes)
        | rawler::formats::tiff::Value::Byte(ref bytes) => Some(bytes),
        _ => None,
    }
}

/// Sony `CameraOrientation`（ExifTool Sony.pm Tag9400a/b/c）：MakerNote
fn sony_camera_orientation(blob: &[u8], model: &str) -> Option<u16> {
    let (offset, double) = match blob.first() {
        Some(0x07) | Some(0x09) | Some(0x0a) => (0x0028, false),
        Some(0x0c) => (0x0024, false),
        Some(0x23) | Some(0x24) | Some(0x26) | Some(0x28) | Some(0x31) | Some(0x32)
        | Some(0x33) | Some(0x41) | Some(0x43) => (0x0029, false),
        Some(0x5e) | Some(0xe7) | Some(0x04) => (0x0028, true),
        _ => return None,
    };
    let dec = sony_decipher(blob);
    let dec = if double { sony_decipher(&dec) } else { dec };
    let mut offset = offset;
    if offset == 0x0029 && (model.starts_with("ILCE-7M5") || model.starts_with("ILCE-7RM6")) {
        offset = 0x0028;
    }
    let v = *dec.get(offset)?;
    if matches!(v, 1 | 3 | 6 | 8) {
        Some(u16::from(v))
    } else {
        None
    }
}

/// Sony 0x9400 块解密（ExifTool Sony.pm `Decipher`：置换密码 c = b³ % 249）。
fn sony_decipher(data: &[u8]) -> Vec<u8> {
    let mut inv = [0u8; 256];
    for b in 0..=248u32 {
        inv[((b * b * b) % 249) as usize] = b as u8;
    }
    data.iter()
        .map(|&c| {
            if (2..=247).contains(&c) {
                inv[c as usize]
            } else {
                c
            }
        })
        .collect()
}

/// Pentax 机型门：ShotInfo 表只对 K-5／K-7／K-r／K-x 有效（ExifTool
fn is_pentax_shotinfo_model(model: &str) -> bool {
    model
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .any(|t| matches!(t, "K-5" | "K-7" | "K-r" | "K-x"))
}

/// Pentax ShotInfo（MakerNote 标签 0x0226，ExifTool Pentax.pm）：字节 1
fn pentax_shotinfo_orientation(block: &[u8]) -> Option<u16> {
    match block.get(1) {
        Some(0x10) => Some(1),
        Some(0x20) => Some(3),
        Some(0x30) => Some(6),
        Some(0x40) => Some(8),
        _ => None,
    }
}

/// Pentax LevelInfoK3III（MakerNote 标签 0x022b，仅 K-3 Mark III）：
fn pentax_levelinfo_orientation(block: &[u8]) -> Option<u16> {
    match block.get(1) {
        Some(0) => Some(1),
        Some(1) => Some(8),
        Some(2) => Some(3),
        Some(3) => Some(6),
        _ => None,
    }
}

/// 方向冲突警告（期 2 Y-02，纯函数）。**只警告、不改取值**：IFD0 是标准
fn orientation_conflict_note(
    exif: Option<u16>,
    maker: Option<u16>,
    orientation: u32,
) -> Option<String> {
    let maker = maker?;
    match exif.filter(|v| (1..=8).contains(v)) {
        Some(exif) if u32::from(exif) != u32::from(maker) => Some(format!(
            "方向元数据冲突：EXIF Orientation 为 {exif}，MakerNote CameraOrientation 为 {maker}；已按 EXIF 取 {orientation}，请人工确认"
        )),
        None if u32::from(maker) != orientation => Some(format!(
            "EXIF Orientation 缺失或非法，方向按解码器字段取 {orientation}；MakerNote CameraOrientation 为 {maker}，与回退值不一致，请人工确认"
        )),
        _ => None,
    }
}

/// 方向解析（期 1 B 项）：EXIF Orientation 优先，解码器字段回退。
fn resolve_orientation(raw_orientation: Orientation, exif_tag: Option<u16>) -> u32 {
    match exif_tag {
        Some(v) if (1..=8).contains(&v) => u32::from(v),
        _ => orientation_u8(raw_orientation),
    }
}

/// `rawler::Orientation` → EXIF Orientation 数值（1–8，标准 TIFF 口径）。
fn orientation_u8(orientation: Orientation) -> u32 {
    match orientation {
        Orientation::Normal => 1,
        Orientation::HorizontalFlip => 2,
        Orientation::Rotate180 => 3,
        Orientation::VerticalFlip => 4,
        Orientation::Transpose => 5,
        Orientation::Rotate90 => 6,
        Orientation::Transverse => 7,
        Orientation::Rotate270 => 8,
        Orientation::Unknown => 1,
    }
}

/// 标定光源 → 相关色温（标准 CCT，DNG/CIE 口径）。
fn illuminant_kelvin(illuminant: rawler::imgop::xyz::Illuminant) -> Option<f32> {
    use rawler::imgop::xyz::Illuminant::*;
    match illuminant {
        A | Tungsten => Some(2856.0),
        B => Some(4889.0),
        C => Some(6774.0),
        D50 => Some(5000.0),
        D55 | Daylight | Flash | FineWeather => Some(5500.0),
        D65 | CloudyWeather => Some(6504.0),
        D75 | Shade => Some(7500.0),
        IsoStudioTungsten => Some(3200.0),
        _ => None,
    }
}

/// 源格式 sniff（留痕记录用）：只认文件头魔数，不猜机型。
fn sniff_format(bytes: &[u8]) -> String {
    if bytes.len() >= 16 && &bytes[0..16] == b"FUJIFILMCCD-RAW " {
        return "raf".to_string();
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        if bytes[8..12] == *b"crx " {
            return "cr3".to_string();
        }
        return "bmff".to_string();
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"II\x55\x00" {
        return "rw2".to_string();
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"IIRO" {
        return "orf".to_string();
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"IIRS" {
        return "orf".to_string();
    }
    if bytes.len() >= 4 && (&bytes[0..4] == b"II\x2a\x00" || &bytes[0..4] == b"MM\x00\x2a") {
        return "tiff".to_string();
    }
    "raw".to_string()
}

/// RAW 容器 magic 签名白名单（探针第一道门；过门还要 rawler 认得出）。
fn has_raw_magic(bytes: &[u8]) -> bool {
    (bytes.len() >= 4
        && (&bytes[0..4] == b"II\x2a\x00"
            || &bytes[0..4] == b"MM\x00\x2a"
            || &bytes[0..4] == b"II\x55\x00"
            || &bytes[0..4] == b"IIRO"
            || &bytes[0..4] == b"IIRS"))
        || (bytes.len() >= 16 && &bytes[0..16] == b"FUJIFILMCCD-RAW ")
        || (bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && &bytes[8..12] == b"crx ")
}

/// 入库识别探针（设计 5.3，第二包）：判断一份字节是不是相机 RAW。
pub fn probe_raw(bytes: &[u8]) -> Option<crate::frame::RawProbe> {
    if !has_raw_magic(bytes) {
        return None;
    }
    let source = RawSource::new_from_slice(bytes);
    let decoder = rawler::get_decoder(&source).ok()?;
    let (make, model) = match decoder.raw_metadata(&source, &RawDecodeParams::default()) {
        Ok(metadata) => {
            let make = if metadata.make.is_empty() {
                None
            } else {
                Some(metadata.make.clone())
            };
            let model = if metadata.model.is_empty() {
                None
            } else {
                Some(metadata.model.clone())
            };
            (make, model)
        }
        Err(_) => (None, None),
    };
    Some(crate::frame::RawProbe {
        source_format: sniff_format(bytes),
        make,
        model,
    })
}

/// 组装 `raw_meta` 回显（设计 5.7）：原料是同一次 `decode_bytes` 的产物，
pub fn raw_meta(decoded: &DecodedRaw) -> crate::frame::RawMeta {
    let meta = &decoded.file_meta;
    let frame = &decoded.frame;
    crate::frame::RawMeta {
        make: meta.make.clone(),
        model: meta.model.clone(),
        lens_make: meta.lens_exif.as_ref().and_then(|lens| lens.make.clone()),
        lens_model: meta.lens_exif.as_ref().and_then(|lens| lens.model.clone()),
        lens: meta.lens.clone(),
        iso: meta.iso,
        exposure_time_s: meta.exposure_time,
        fnumber: meta.fnumber,
        focal_mm: meta.focal_mm,
        focus_distance_m: meta
            .lens_exif
            .as_ref()
            .and_then(|lens| lens.focus_distance_m),
        date_time_original: meta.date_time_original.clone(),
        orientation: meta.orientation,
        cfa: frame.cfa.name().to_string(),
        bit_depth: meta.bit_depth,
        black_levels: frame.black_levels.clone(),
        white_levels: frame.white_levels.clone(),
        wb_multipliers: frame.wb_multipliers,
        width: frame.width as u32,
        height: frame.height as u32,
        source_format: meta.source_format.clone(),
    }
}

/// 由解码产物组装留痕上下文（render 挂接点与集成测试共用）。
pub fn record_context(decoded: &DecodedRaw) -> RecordContext {
    RecordContext {
        source_format: decoded.file_meta.source_format.clone(),
        camera_make: decoded.file_meta.make.clone(),
        camera_model: decoded.file_meta.model.clone(),
        lens: decoded.file_meta.lens.clone(),
        lens_exif: decoded.file_meta.lens_exif.clone(),
        decoder_name: DECODER_NAME.to_string(),
        decoder_version: DECODER_VERSION.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_version_matches_lockfile() {
        let manifest = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock"),
        )
        .expect("workspace Cargo.lock 可读");
        let needle = "name = \"rawler\"";
        let pos = manifest.find(needle).expect("Cargo.lock 里有 rawler");
        let tail = &manifest[pos..];
        let version_line = tail
            .lines()
            .find(|l| l.starts_with("version = "))
            .expect("rawler 条目有 version 行");
        assert!(
            version_line.contains(DECODER_VERSION),
            "DECODER_VERSION={DECODER_VERSION} 与 Cargo.lock 的 {version_line} 不一致"
        );
    }

    #[test]
    fn resolve_orientation_prefers_valid_exif_over_decoder_field() {
        assert_eq!(resolve_orientation(Orientation::Normal, Some(8)), 8);
        assert_eq!(resolve_orientation(Orientation::Rotate90, Some(8)), 8);
        assert_eq!(resolve_orientation(Orientation::Rotate270, Some(3)), 3);
        assert_eq!(resolve_orientation(Orientation::Normal, Some(1)), 1);
        assert_eq!(resolve_orientation(Orientation::Rotate90, None), 6);
        assert_eq!(resolve_orientation(Orientation::Rotate270, None), 8);
        assert_eq!(resolve_orientation(Orientation::Normal, Some(0)), 1);
        assert_eq!(resolve_orientation(Orientation::Rotate90, Some(9)), 6);
        assert_eq!(resolve_orientation(Orientation::Unknown, None), 1);
        assert_eq!(resolve_orientation(Orientation::Unknown, Some(5)), 5);
    }

    #[test]
    fn raw_magic_covers_rw2_and_orf_headers() {
        assert!(has_raw_magic(b"II\x55\x00\x08\x00\x00\x00rest"));
        assert!(has_raw_magic(b"IIRO\x08\x00\x00\x00rest"));
        assert!(has_raw_magic(b"IIRS\x08\x00\x00\x00rest"));
        assert!(has_raw_magic(b"II\x2a\x00rest"));
        assert!(has_raw_magic(b"MM\x00\x2arest"));
        assert!(has_raw_magic(b"FUJIFILMCCD-RAW rest"));
        let mut cr3 = b"\x00\x00\x00\x18".to_vec();
        cr3.extend_from_slice(b"ftypcrx ");
        assert!(has_raw_magic(&cr3));
        assert!(!has_raw_magic(b"\x89PNG\r\n\x1a\nrest"));
        assert!(!has_raw_magic(b"\xff\xd8\xff\xe0jpeg"));
        assert!(!has_raw_magic(b""));
        assert!(!has_raw_magic(b"II"));
        assert_eq!(sniff_format(b"II\x55\x00rest"), "rw2");
        assert_eq!(sniff_format(b"IIROrest"), "orf");
        assert_eq!(sniff_format(b"IIRSrest"), "orf");
    }

    #[test]
    fn phase_remap_follows_crop_origin_parity() {
        assert_eq!(
            remap_levels(&[10.0, 20.0, 30.0, 40.0], 2, 2, 2, 1, 0).unwrap(),
            vec![20.0, 10.0, 40.0, 30.0]
        );
        assert_eq!(
            remap_levels(&[10.0, 20.0, 30.0, 40.0], 2, 2, 2, 0, 1).unwrap(),
            vec![30.0, 40.0, 10.0, 20.0]
        );
        assert_eq!(
            remap_levels(&[10.0, 20.0, 30.0, 40.0], 2, 2, 2, 1, 1).unwrap(),
            vec![40.0, 30.0, 20.0, 10.0]
        );
        assert_eq!(
            remap_levels(&[10.0, 20.0, 30.0, 40.0], 2, 2, 2, 0, 0).unwrap(),
            vec![10.0, 20.0, 30.0, 40.0]
        );
    }

    #[test]
    fn level_remap_generalizes_to_xtrans_period() {
        let full: Vec<f32> = (0..36).map(|p| p as f32).collect();
        let out = remap_levels(&full, 6, 6, 6, 1, 2).unwrap();
        for y in 0..6 {
            for x in 0..6 {
                assert_eq!(out[y * 6 + x], full[((2 + y) % 6) * 6 + ((1 + x) % 6)]);
            }
        }
        assert_eq!(remap_levels(&[7.0], 1, 1, 6, 3, 4).unwrap(), vec![7.0; 36]);
        assert!(remap_levels(&[1.0, 2.0, 3.0, 4.0], 2, 2, 6, 0, 0).is_err());
        assert!(remap_levels(&full, 6, 6, 2, 0, 0).is_err());
    }

    /// 测试用加密：Sony 置换密码的加密方向（c = b³ % 249），与
    fn enc(b: u8) -> u8 {
        (u32::from(b).pow(3) % 249) as u8
    }

    /// 造一段加密的 0x9400 块：首字节（加密后）定表，`at` 处放加密后的方向值。
    fn sony_blob(first_byte: u8, at: usize, orientation: u8) -> Vec<u8> {
        let mut blob = vec![0u8; 64];
        blob[0] = first_byte;
        blob[at] = enc(orientation);
        blob
    }

    /// 造一个只含 `tag` → UNDEFINED 块的 MakerNote IFD（测 IFD 层分发）。
    fn mn_ifd_with(tag: u16, blob: Vec<u8>) -> rawler::formats::tiff::IFD {
        use rawler::formats::tiff::{Entry, Value};
        let mut entries = std::collections::BTreeMap::new();
        entries.insert(
            tag,
            Entry {
                tag,
                value: Value::Undefined(blob),
                embedded: Some(0),
            },
        );
        rawler::formats::tiff::IFD {
            offset: 0,
            base: 0,
            corr: 0,
            next_ifd: 0,
            entries,
            endian: Default::default(),
            sub: std::collections::HashMap::new(),
            chain: vec![],
        }
    }

    #[test]
    fn sony_9400c_reads_orientation_at_0x0029() {
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x24, 0x0029, 8), ""),
            Some(8)
        );
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x23, 0x0029, 1), ""),
            Some(1)
        );
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x24, 0x0028, 8), ""),
            None
        );
    }

    #[test]
    fn sony_9400a_and_9400b_offsets() {
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x0a, 0x0028, 6), ""),
            Some(6)
        );
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x0c, 0x0024, 3), ""),
            Some(3)
        );
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x0a, 0x0029, 8), ""),
            None
        );
    }

    #[test]
    fn sony_9400_rejects_unknown_first_byte_and_invalid_value() {
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x99, 0x0029, 8), ""),
            None
        );
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x24, 0x0029, 2), ""),
            None
        );
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x24, 0x0029, 8)[..0x20], ""),
            None
        );
    }

    #[test]
    fn sony_double_cipher_deciphers_twice() {
        let mut blob = vec![0u8; 64];
        blob[0] = 0x5e;
        blob[0x0028] = enc(enc(6));
        assert_eq!(sony_camera_orientation(&blob, ""), Some(6));
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x07, 0x0028, 6), ""),
            Some(6)
        );
    }

    #[test]
    fn sony_7m5_shifts_offset_by_minus_one() {
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x24, 0x0028, 6), "ILCE-7M5"),
            Some(6)
        );
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x24, 0x0029, 8), "ILCE-7M5"),
            None
        );
        assert_eq!(
            sony_camera_orientation(&sony_blob(0x24, 0x0029, 8), "ILCE-7RM3"),
            Some(8)
        );
    }

    #[test]
    fn pentax_shotinfo_and_levelinfo_maps() {
        assert_eq!(pentax_shotinfo_orientation(&[0xf0, 0x10]), Some(1));
        assert_eq!(pentax_shotinfo_orientation(&[0xf0, 0x30]), Some(6));
        assert_eq!(pentax_shotinfo_orientation(&[0xf0, 0x50]), None);
        assert_eq!(pentax_shotinfo_orientation(&[0xf0]), None);
        assert_eq!(pentax_levelinfo_orientation(&[0, 0]), Some(1));
        assert_eq!(pentax_levelinfo_orientation(&[0, 1]), Some(8));
        assert_eq!(pentax_levelinfo_orientation(&[0, 3]), Some(6));
        assert_eq!(pentax_levelinfo_orientation(&[0, 4]), None);
    }

    #[test]
    fn pentax_model_gate_is_exact() {
        assert!(is_pentax_shotinfo_model("PENTAX K-5"));
        assert!(is_pentax_shotinfo_model("PENTAX K-7"));
        assert!(is_pentax_shotinfo_model("PENTAX K-r"));
        assert!(!is_pentax_shotinfo_model("PENTAX K-50"));
        assert!(!is_pentax_shotinfo_model("PENTAX K-3 Mark III"));
        assert!(!is_pentax_shotinfo_model(""));
    }

    #[test]
    fn makernote_orientation_from_ifd_dispatches_by_tag() {
        let sony = mn_ifd_with(0x9400, sony_blob(0x24, 0x0029, 8));
        assert_eq!(makernote_orientation_from_ifd(&sony, ""), Some(8));
        let pentax = mn_ifd_with(0x0226, vec![0xf0, 0x30]);
        assert_eq!(
            makernote_orientation_from_ifd(&pentax, "PENTAX K-5"),
            Some(6)
        );
        assert_eq!(makernote_orientation_from_ifd(&pentax, ""), None);
        let k3 = mn_ifd_with(0x022b, vec![0, 1]);
        assert_eq!(
            makernote_orientation_from_ifd(&k3, "PENTAX K-3 Mark III"),
            Some(8)
        );
        assert_eq!(makernote_orientation_from_ifd(&k3, "PENTAX K-5"), None);
        let empty = mn_ifd_with(0x9405, vec![0; 64]);
        assert_eq!(makernote_orientation_from_ifd(&empty, ""), None);
    }

    #[test]
    fn orientation_conflict_note_warns_without_changing_value() {
        let note = orientation_conflict_note(Some(3), Some(8), 3).expect("冲突须警告");
        assert!(
            note.contains('3') && note.contains('8'),
            "警告须带双方值：{note}"
        );
        assert!(note.contains("EXIF"), "警告须点名 EXIF：{note}");
        assert_eq!(orientation_conflict_note(Some(8), Some(8), 8), None);
        assert_eq!(orientation_conflict_note(Some(1), None, 1), None);
        let note = orientation_conflict_note(None, Some(8), 1).expect("回退不一致须提示");
        assert!(note.contains('8'), "提示须带 MakerNote 值：{note}");
        assert_eq!(orientation_conflict_note(None, Some(1), 1), None);
        assert!(orientation_conflict_note(Some(0), Some(8), 1).is_some());
    }
}
