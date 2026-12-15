//! JPEG 解码（`jpeg-decoder` 纯 Rust 依赖 ✓）+ EXIF 方向最小解析 ✓。
use std::io::Cursor;

use jpeg_decoder::{Decoder, PixelFormat};

/// JPEG magic bytes：SOI（FF D8）+ 后面还有 FF（段标记开头）。
pub fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF
}

fn declared_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize; // 跳过 SOI
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        if marker == 0xD9 {
            return None; // EOI 之前没有 SOF
        }
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            if i + 9 > bytes.len() {
                return None;
            }
            let height = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]);
            let width = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]);
            return Some((u32::from(width), u32::from(height)));
        }
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if len < 2 {
            return None;
        }
        i += 2 + len;
    }
    None
}

fn declared_size_within_limit(bytes: &[u8]) -> Option<(u32, u32)> {
    let (dw, dh) = declared_size(bytes)?;
    if dw == 0
        || dh == 0
        || dw > crate::png::MAX_DECODE_EDGE
        || dh > crate::png::MAX_DECODE_EDGE
        || u64::from(dw) * u64::from(dh) > crate::png::MAX_DECODE_PIXELS
    {
        return None;
    }
    Some((dw, dh))
}

/// JPEG → RGBA8（与 `crate::png::decode_png` 返回口径一致 ✓）。
pub fn decode_jpeg(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if !is_jpeg(bytes) {
        return None;
    }
    declared_size_within_limit(bytes)?;
    let mut decoder = Decoder::new(Cursor::new(bytes));
    let pixels = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    if width == 0 || height == 0 {
        return None;
    }
    let pixel_count = (width as usize) * (height as usize);
    let rgba: Vec<u8> = match info.pixel_format {
        PixelFormat::L8 => {
            if pixels.len() != pixel_count {
                return None;
            }
            let mut out = vec![0u8; pixel_count * 4];
            crate::simd::l8_to_rgba8(&pixels, &mut out);
            out
        }
        PixelFormat::RGB24 => {
            if pixels.len() != pixel_count * 3 {
                return None;
            }
            let mut out = vec![0u8; pixel_count * 4];
            crate::simd::rgb24_to_rgba8(&pixels, &mut out);
            out
        }
        _ => return None,
    };
    let orientation = exif_orientation(bytes);
    if orientation == 1 || !(1..=8).contains(&orientation) {
        return Some((width, height, rgba));
    }
    let (out_w, out_h, out) = apply_orientation(&rgba, width, height, orientation);
    Some((out_w, out_h, out))
}

/// APP1 `Exif\0\0` 段里 IFD0 的 Orientation 标签（0x0112），最小解析。
pub fn exif_orientation(bytes: &[u8]) -> u8 {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return 1;
    }
    let mut pos = 2;
    while pos + 4 <= bytes.len() {
        if bytes[pos] != 0xFF {
            return 1;
        }
        let marker = bytes[pos + 1];
        pos += 2;
        if marker == 0xD8 {
            continue;
        }
        if marker == 0xD9 {
            return 1;
        }
        if marker == 0x00 {
            continue;
        }
        if marker == 0xDA {
            return 1;
        }
        if pos + 2 > bytes.len() {
            return 1;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return 1;
        }
        if marker == 0xE1 {
            match parse_exif_orientation(&bytes[pos + 2..pos + seg_len]) {
                Some(o) if o != 1 => return o,
                _ => {}
            }
        }
        pos += seg_len;
    }
    1
}

fn parse_exif_orientation(payload: &[u8]) -> Option<u8> {
    if payload.len() < 6 || &payload[..6] != b"Exif\0\0" {
        return None;
    }
    let tiff = &payload[6..];
    if tiff.len() < 8 {
        return None;
    }
    let little_endian = match &tiff[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let read16 = |bytes: &[u8]| {
        if little_endian {
            u16::from_le_bytes([bytes[0], bytes[1]])
        } else {
            u16::from_be_bytes([bytes[0], bytes[1]])
        }
    };
    let read32 = |bytes: &[u8]| {
        if little_endian {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        }
    };
    if read16(&tiff[2..4]) != 42 {
        return None;
    }
    let ifd0 = read32(&tiff[4..8]) as usize;
    if ifd0 + 2 > tiff.len() {
        return None;
    }
    let count = read16(&tiff[ifd0..ifd0 + 2]) as usize;
    for index in 0..count {
        let entry = ifd0 + 2 + index * 12;
        if entry + 12 > tiff.len() {
            return None;
        }
        if read16(&tiff[entry..entry + 2]) != 0x0112 {
            continue;
        }
        let (ty, cnt) = (
            read16(&tiff[entry + 2..entry + 4]),
            read32(&tiff[entry + 4..entry + 8]),
        );
        if ty == 3 && cnt == 1 {
            let value = read16(&tiff[entry + 8..entry + 10]);
            if (1..=8).contains(&value) {
                return Some(value as u8);
            }
        }
        return None;
    }
    None
}

/// EXIF Orientation 变换（输出像素 (x,y) 取自源 (sx,sy)，按 EXIF 规范）。
/// 按 EXIF Orientation（1..=8）重排像素。1 或非法值原样拷贝。
pub fn apply_orientation(
    rgba: &[u8],
    width: u32,
    height: u32,
    orientation: u8,
) -> (u32, u32, Vec<u8>) {
    let (w, h) = (width as usize, height as usize);
    if orientation == 1 || rgba.len() != w * h * 4 || !(1..=8).contains(&orientation) {
        return (width, height, rgba.to_vec());
    }
    let (out_w, out_h) = yanshi_core::orientation::output_size(w, h, u32::from(orientation));
    let mut out = vec![0u8; out_w * out_h * 4];
    let mut par_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && out_w * out_h >= crate::rows::PARALLEL_MIN_PIXELS {
            crate::rows::for_each_band_mut(
                out_h,
                out_w * 4,
                workers,
                &mut out,
                |y0, rows, band| {
                    crate::simd::orient_rgba8_band(rgba, w, h, out_w, orientation, y0, rows, band);
                },
            );
            par_done = true;
        }
    }
    if !par_done {
        crate::simd::orient_rgba8_band(rgba, w, h, out_w, orientation, 0, out_h, &mut out);
    }
    (out_w as u32, out_h as u32, out)
}

#[cfg(test)]
#[path = "jpeg_tests.rs"]
mod jpeg_tests;
