//! PNG 输出（设计文档 7.5 / 18 章）与 **blob 存储共用**的 zlib 压缩原语。

use std::io::{Read, Write};
use std::path::Path;

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

pub(crate) const MAX_DECODE_EDGE: u32 = 65535;

pub(crate) const MAX_DECODE_PIXELS: u64 = 1 << 28;

const MAX_IDAT_BYTES: usize = 256 * 1024 * 1024;

const DEFLATE_LEVEL: u32 = 7;

const DEFLATE_RESERVE_MAX: usize = 1 << 20;

/// 交互预览/临时快照用的快速压缩档位。
pub const DEFLATE_LEVEL_FAST: u32 = 2;

/// 把 8 位 RGBA 像素编码为 PNG（默认归档压缩档位）。
pub fn encode_png(width: u32, height: u32, rgba8: &[u8]) -> Option<Vec<u8>> {
    encode_png_with_level(width, height, rgba8, DEFLATE_LEVEL)
}

/// 把 8 位 RGBA 像素以快速压缩档位编码为 PNG（适合交互预览与临时快照）。
pub fn encode_png_fast(width: u32, height: u32, rgba8: &[u8]) -> Option<Vec<u8>> {
    encode_png_with_level(width, height, rgba8, DEFLATE_LEVEL_FAST)
}

/// 把 8 位 RGBA 像素以指定 zlib 压缩级别（0..=9）编码为 PNG。
pub fn encode_png_with_level(width: u32, height: u32, rgba8: &[u8], level: u32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(4)?;
    if rgba8.len() != expected {
        return None;
    }

    let mut out = Vec::new();
    out.try_reserve_exact((expected / 4 + 128).min(DEFLATE_RESERVE_MAX + 128))
        .ok()?;
    out.extend_from_slice(&SIGNATURE);
    write_chunk(&mut out, b"IHDR", &ihdr(width, height, 6));
    // Stream IDAT directly into `out`, avoiding a second buffer allocation and full copy.
    let len_pos = out.len();
    out.extend_from_slice(&[0u8; 4]);
    let kind_pos = out.len();
    out.extend_from_slice(b"IDAT");
    let payload_pos = out.len();
    let mut out = {
        let mut encoder = ZlibEncoder::new(out, Compression::new(level.min(9)));
        let row_bytes = width as usize * 4;
        let stride = row_bytes + 1;
        // Batch rows into a 128 KiB-aligned staging chunk so ZlibEncoder avoids per-row 1-byte writes.
        let rows_per_batch = (131072 / stride).max(1).min(height as usize);
        let mut batch = vec![0u8; rows_per_batch * stride];
        let mut row = 0usize;
        let h = height as usize;
        while row < h {
            let take = (h - row).min(rows_per_batch);
            for r in 0..take {
                let dst = &mut batch[r * stride..(r + 1) * stride];
                dst[0] = 0;
                let src_off = (row + r) * row_bytes;
                dst[1..].copy_from_slice(&rgba8[src_off..src_off + row_bytes]);
            }
            encoder
                .write_all(&batch[..take * stride])
                .expect("内存编码不会失败");
            row += take;
        }
        encoder.finish().expect("结束 zlib 流不会失败")
    };
    let idat_len = out.len() - payload_pos;
    out[len_pos..len_pos + 4].copy_from_slice(&(idat_len as u32).to_be_bytes());
    let mut crc = flate2::Crc::new();
    crc.update(&out[kind_pos..]);
    out.extend_from_slice(&crc.sum().to_be_bytes());
    write_chunk(&mut out, b"IEND", &[]);
    Some(out)
}

/// 写 PNG 文件。
pub fn write_png_file(
    path: impl AsRef<Path>,
    width: u32,
    height: u32,
    rgba8: &[u8],
) -> std::io::Result<()> {
    let encoded = encode_png(width, height, rgba8).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "像素数据长度与尺寸不匹配")
    })?;
    let mut file = std::fs::File::create(path)?;
    file.write_all(&encoded)?;
    file.flush()
}

fn ihdr(width: u32, height: u32, color_type: u8) -> [u8; 13] {
    let mut header = [0u8; 13];
    header[0..4].copy_from_slice(&width.to_be_bytes());
    header[4..8].copy_from_slice(&height.to_be_bytes());
    header[8] = 8; // bit depth
    header[9] = color_type;
    header[10] = 0; // compression
    header[11] = 0; // filter
    header[12] = 0; // interlace
    header
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    let mut crc = flate2::Crc::new();
    crc.update(kind);
    crc.update(payload);
    out.extend_from_slice(&crc.sum().to_be_bytes());
}

fn zlib_at_level(raw: &[u8], level: u32) -> Vec<u8> {
    let reserve = (raw.len() / 4 + 64).min(DEFLATE_RESERVE_MAX);
    let mut encoder = ZlibEncoder::new(Vec::with_capacity(reserve), Compression::new(level));
    encoder.write_all(raw).expect("压缩到内存缓冲不会失败");
    encoder.finish().expect("结束 zlib 流不会失败")
}

/// **压缩一段字节**（zlib 容器 ✓，级别 6 ✓）—— 给 blob 存储与 PNG 复用 ✓。
pub fn zlib_compress(raw: &[u8]) -> Vec<u8> {
    zlib_at_level(raw, DEFLATE_LEVEL)
}

/// **压一遍，不划算就用 stored 块** ✓（stored 本身也是合法 zlib ✓）⇒ 对**不可压数据不膨胀** ✓
pub fn zlib_compress_best(raw: &[u8]) -> Vec<u8> {
    let packed = zlib_compress(raw);
    if packed.len() < raw.len() {
        packed
    } else {
        zlib_at_level(raw, 0)
    }
}

/// **解压输出的硬上限** ✓（**防解压炸弹** ✓，2026-10-28）：**1 GiB ＋ 1 MiB** ✓。
pub const MAX_INFLATE_BYTES: u64 = (1 << 30) + (1 << 20);

const _: () = assert!(MAX_INFLATE_BYTES >= MAX_DECODE_PIXELS * 4 + MAX_DECODE_EDGE as u64);
const _: () = assert!(MAX_INFLATE_BYTES < (1 << 31));

/// **解压** [`zlib_compress`] 的输出 ✓；不是 zlib 流就回 `None` ✓（调用方据此按原样处理 ✓）。
pub fn zlib_decompress(stream: &[u8]) -> Option<Vec<u8>> {
    zlib_decompress_capped(stream, MAX_INFLATE_BYTES)
}

fn zlib_decompress_capped(stream: &[u8], max_out: u64) -> Option<Vec<u8>> {
    if stream.len() < 6 || stream[0] != 0x78 {
        return None;
    }
    let mut decoder = ZlibDecoder::new(stream);
    let mut out = Vec::new();
    let mut limited = (&mut decoder).take(max_out.saturating_add(1));
    if limited.read_to_end(&mut out).is_err() {
        return None;
    }
    if out.len() as u64 > max_out {
        return None;
    }
    if decoder.total_in() as usize != stream.len() {
        return None;
    }
    Some(out)
}

const ADLER_CHUNK_MAX: usize = 5552;

/// zlib 使用的 Adler-32 校验。
pub fn adler32(bytes: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for chunk in bytes.chunks(ADLER_CHUNK_MAX) {
        for byte in chunk {
            a += u32::from(*byte);
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}

struct ParsedPng<'a> {
    width: u32,
    height: u32,
    bit_depth: u8,
    color_type: u8,
    interlace: u8,
    idat: std::borrow::Cow<'a, [u8]>,
}

fn parse_png_chunks(bytes: &[u8]) -> Option<ParsedPng<'_>> {
    if bytes.len() < 8 || bytes[..8] != SIGNATURE {
        return None;
    }
    let mut position = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut bit_depth = 0u8;
    let mut idat: Option<std::borrow::Cow<'_, [u8]>> = None;
    let mut seen_header = false;
    loop {
        if position + 8 > bytes.len() {
            return None;
        }
        let length = u32::from_be_bytes([
            bytes[position],
            bytes[position + 1],
            bytes[position + 2],
            bytes[position + 3],
        ]) as usize;
        let kind = &bytes[position + 4..position + 8];
        let payload_start = position + 8;
        let payload_end = payload_start.checked_add(length)?;
        if payload_end + 4 > bytes.len() {
            return None;
        }
        let payload = &bytes[payload_start..payload_end];
        let expected = u32::from_be_bytes([
            bytes[payload_end],
            bytes[payload_end + 1],
            bytes[payload_end + 2],
            bytes[payload_end + 3],
        ]);
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(payload);
        if crc.sum() != expected {
            return None;
        }
        match kind {
            b"IHDR" => {
                if payload.len() < 13 {
                    return None;
                }
                width = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
                height = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
                bit_depth = payload[8];
                color_type = payload[9];
                interlace = payload[12];
                if width == 0 || height == 0 {
                    return None;
                }
                if width > MAX_DECODE_EDGE || height > MAX_DECODE_EDGE {
                    return None;
                }
                if u64::from(width) * u64::from(height) > MAX_DECODE_PIXELS {
                    return None;
                }
                seen_header = true;
            }
            b"IDAT" => match &mut idat {
                None => {
                    if payload.len() > MAX_IDAT_BYTES {
                        return None;
                    }
                    idat = Some(std::borrow::Cow::Borrowed(payload));
                }
                Some(existing) => {
                    if existing.len().saturating_add(payload.len()) > MAX_IDAT_BYTES {
                        return None;
                    }
                    existing.to_mut().extend_from_slice(payload);
                }
            },
            b"IEND" => break,
            _ => {}
        }
        position = payload_end + 4;
    }
    let idat = idat?;
    if !seen_header || idat.is_empty() {
        return None;
    }
    Some(ParsedPng {
        width,
        height,
        bit_depth,
        color_type,
        interlace,
        idat,
    })
}

fn unfilter_png(idat: &[u8], width: u32, height: u32, channels: usize) -> Option<Vec<u8>> {
    if idat.len() < 6 || idat[0] & 0x0F != 8 {
        return None;
    }
    if idat[1] & 0x20 != 0 {
        return None;
    }
    let stride = width as usize * channels;
    let expected_len = (stride + 1) * height as usize;
    let mut raw = Vec::new();
    // Reserve +1 byte so decompress_vec can detect an over-long (bomb) stream without reallocating `raw`.
    raw.try_reserve_exact(expected_len + 1).ok()?;
    let mut decomp = flate2::Decompress::new(true);
    let status = decomp
        .decompress_vec(idat, &mut raw, flate2::FlushDecompress::Finish)
        .ok()?;
    if status != flate2::Status::StreamEnd || raw.len() != expected_len {
        return None;
    }
    let total_pixels = stride * height as usize;
    // Fast path: if every scanline uses filter 0 (None), compact in-place inside `raw` with ZERO second allocation!
    let all_none = (0..height as usize).all(|row| raw[row * (stride + 1)] == 0);
    if all_none {
        for row in 0..height as usize {
            let src_start = row * (stride + 1) + 1;
            let dst_start = row * stride;
            raw.copy_within(src_start..src_start + stride, dst_start);
        }
        raw.truncate(total_pixels);
        return Some(raw);
    }
    for row in 0..height as usize {
        let filter = raw[row * (stride + 1)];
        let start = row * (stride + 1) + 1;
        let cur_start = row * stride;
        raw.copy_within(start..start + stride, cur_start);
        if row == 0 {
            let line = &mut raw[..stride];
            match filter {
                0 | 2 => {}
                1 | 4 => {
                    for i in channels..stride {
                        line[i] = line[i].wrapping_add(line[i - channels]);
                    }
                }
                3 => {
                    for i in channels..stride {
                        line[i] = line[i].wrapping_add(line[i - channels] >> 1);
                    }
                }
                _ => return None,
            }
        } else {
            let (prev_slice, tail) = raw.split_at_mut(cur_start);
            let previous = &prev_slice[cur_start - stride..];
            let line = &mut tail[..stride];
            match filter {
                0 => {}
                1 => {
                    if channels == 4 {
                        crate::simd::unfilter_png_sub4_row(line);
                    } else {
                        for i in channels..stride {
                            line[i] = line[i].wrapping_add(line[i - channels]);
                        }
                    }
                }
                2 => {
                    crate::simd::unfilter_png_up_row(line, previous);
                }
                3 => {
                    if channels == 4 {
                        crate::simd::unfilter_png_avg4_row(line, previous);
                    } else {
                        for i in 0..channels {
                            line[i] = line[i].wrapping_add(previous[i] >> 1);
                        }
                        for i in channels..stride {
                            let pred = ((u16::from(line[i - channels]) + u16::from(previous[i]))
                                >> 1) as u8;
                            line[i] = line[i].wrapping_add(pred);
                        }
                    }
                }
                4 => {
                    if channels == 4 {
                        crate::simd::unfilter_png_paeth4_row(line, previous);
                    } else {
                        for i in 0..channels {
                            line[i] = line[i].wrapping_add(previous[i]);
                        }
                        for i in channels..stride {
                            let a = line[i - channels];
                            let b = previous[i];
                            let c = previous[i - channels];
                            let p = i32::from(a) + i32::from(b) - i32::from(c);
                            let pa = (p - i32::from(a)).abs();
                            let pb = (p - i32::from(b)).abs();
                            let pc = (p - i32::from(c)).abs();
                            let predictor = if pa <= pb && pa <= pc {
                                a
                            } else if pb <= pc {
                                b
                            } else {
                                c
                            };
                            line[i] = line[i].wrapping_add(predictor);
                        }
                    }
                }
                _ => return None,
            }
        }
    }
    raw.truncate(total_pixels);
    Some(raw)
}

/// 解码 PNG（8 位灰度/灰度+Alpha/RGB/RGBA），返回 (宽, 高, RGBA 字节)。
pub fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let parsed = parse_png_chunks(bytes)?;
    if parsed.bit_depth != 8 || parsed.interlace != 0 {
        return None;
    }
    let channels = match parsed.color_type {
        0 => 1usize, // luminance (L PNG, e.g. scanned calligraphy plates)
        4 => 2usize, // luminance + alpha
        2 => 3usize,
        6 => 4usize,
        _ => return None,
    };
    let raw = unfilter_png(&parsed.idat, parsed.width, parsed.height, channels)?;
    if channels == 4 {
        return Some((parsed.width, parsed.height, raw));
    }
    let px_count = parsed.width as usize * parsed.height as usize;
    let mut pixels = Vec::with_capacity(px_count * 4);
    match channels {
        1 => {
            for &g in &raw {
                pixels.extend_from_slice(&[g, g, g, 255]);
            }
        }
        2 => {
            for chunk in raw.chunks_exact(2) {
                pixels.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
        }
        3 => {
            for chunk in raw.chunks_exact(3) {
                pixels.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
        }
        _ => unreachable!(),
    }
    Some((parsed.width, parsed.height, pixels))
}

/// 解码 8 位灰度 PNG（color type 0），返回 (宽, 高, 灰度字节)。
pub fn decode_png_l8(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let parsed = parse_png_chunks(bytes)?;
    if parsed.bit_depth != 8 || parsed.interlace != 0 || parsed.color_type != 0 {
        return None;
    }
    let raw = unfilter_png(&parsed.idat, parsed.width, parsed.height, 1)?;
    Some((parsed.width, parsed.height, raw))
}

/// 编码 8 位灰度 PNG（color type 0、无隔行、filter 0）。
pub fn encode_png_l8(width: u32, height: u32, gray8: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected = (width as usize) * (height as usize);
    if gray8.len() != expected {
        return None;
    }

    let mut out = Vec::with_capacity(expected + 128);
    out.extend_from_slice(&SIGNATURE);
    write_chunk(&mut out, b"IHDR", &ihdr(width, height, 0));
    let idat = {
        let reserve = (expected + 64).min(DEFLATE_RESERVE_MAX);
        let mut encoder =
            ZlibEncoder::new(Vec::with_capacity(reserve), Compression::new(DEFLATE_LEVEL));
        let row_bytes = width as usize;
        let filter_zero: [u8; 1] = [0];
        for row in 0..height as usize {
            encoder.write_all(&filter_zero).expect("内存编码不会失败");
            encoder
                .write_all(&gray8[row * row_bytes..(row + 1) * row_bytes])
                .expect("内存编码不会失败");
        }
        encoder.finish().expect("结束 zlib 流不会失败")
    };
    write_chunk(&mut out, b"IDAT", &idat);
    write_chunk(&mut out, b"IEND", &[]);
    Some(out)
}

#[cfg(test)]
#[path = "png_tests.rs"]
mod png_tests;
