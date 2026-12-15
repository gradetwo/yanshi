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

/// 把 8 位 RGBA 像素编码为 PNG。
pub fn encode_png(width: u32, height: u32, rgba8: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected = (width as usize) * (height as usize) * 4;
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
        let mut encoder = ZlibEncoder::new(out, Compression::new(DEFLATE_LEVEL));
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

/// 解码 PNG（8 位 RGB/RGBA），返回 (宽, 高, RGBA 字节)。
pub fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let parsed = parse_png_chunks(bytes)?;
    if parsed.bit_depth != 8 || parsed.interlace != 0 {
        return None;
    }
    let channels = match parsed.color_type {
        6 => 4usize,
        2 => 3usize,
        _ => return None,
    };
    let raw = unfilter_png(&parsed.idat, parsed.width, parsed.height, channels)?;
    if channels == 4 {
        Some((parsed.width, parsed.height, raw))
    } else {
        let mut pixels = Vec::with_capacity(parsed.width as usize * parsed.height as usize * 4);
        for chunk in raw.chunks_exact(3) {
            pixels.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
        }
        Some((parsed.width, parsed.height, pixels))
    }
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
mod tests {
    use super::*;

    fn tiny_pixels() -> Vec<u8> {
        vec![
            255, 0, 0, 255, // 红
            0, 255, 0, 255, // 绿
            0, 0, 255, 255, // 蓝
            0, 0, 0, 0, // 透明
        ]
    }

    /// 近似绘画作品 ✓：大块平色 + 渐变 + 少量噪声 ✓。
    fn sample_image() -> Vec<u8> {
        let (width, height) = (160u32, 120u32);
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let sky = y < 60;
                let (r, g, b) = if sky {
                    ((140 + (x % 40)) as u8, (180 + (y % 30)) as u8, 230u8)
                } else {
                    let green = 90 + ((x * y) % 25) as u8;
                    (60, green, 70)
                };
                let alpha = if (x + y) % 97 == 0 { 200 } else { 255 };
                rgba.extend_from_slice(&[r, g, b, alpha]);
            }
        }
        rgba
    }

    #[test]
    fn adler32_matches_known_vector() {
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(adler32(b""), 1);
        assert_eq!(adler32(&[0u8; 1_000_000]), 0x4321_0001);
    }

    /// **分块上界判据**：`ADLER_CHUNK_MAX` 必须是**最大的**安全块长 ✓ ——
    #[test]
    fn adler_chunk_bound_is_the_largest_safe_one() {
        const BASE_MINUS_ONE: u64 = 65_520;
        let worst = |n: u64| 255 * n * (n + 1) / 2 + (n + 1) * BASE_MINUS_ONE;
        let limit = u64::from(u32::MAX);
        let n = ADLER_CHUNK_MAX as u64;
        assert!(
            worst(n) <= limit,
            "{n} 字节的块内 b 上界 {} 已超出 u32（{limit}）",
            worst(n)
        );
        assert!(
            worst(n + 1) > limit,
            "ADLER_CHUNK_MAX 不是最大安全值：{} 字节仍然不溢出",
            n + 1
        );
    }

    /// **分块累加判据**：新的"块内不取模"必须与旧的"逐字节取模"**完全相等** ✓。
    #[test]
    fn adler32_chunked_matches_the_reference() {
        /// 旧实现（逐字节取模）✓，作为参照 ✓。
        fn reference(bytes: &[u8]) -> u32 {
            const MOD: u32 = 65_521;
            let mut a: u32 = 1;
            let mut b: u32 = 0;
            for byte in bytes {
                a = (a + u32::from(*byte)) % MOD;
                b = (b + a) % MOD;
            }
            (b << 16) | a
        }
        let lengths = [0usize, 1, 5551, 5552, 5553, 11_104, 11_105, 100_000];
        for length in lengths {
            let pattern: Vec<u8> = (0..length)
                .map(|index| (index as u64).wrapping_mul(2_654_435_761) as u8)
                .collect();
            assert_eq!(
                adler32(&pattern),
                reference(&pattern),
                "长度 {length} 的模式数据"
            );
            let saturated = vec![255u8; length];
            assert_eq!(
                adler32(&saturated),
                reference(&saturated),
                "长度 {length} 的全 255 数据（块内 b 的最大值）"
            );
        }
    }

    #[test]
    fn png_structure_is_valid() {
        let pixels = tiny_pixels();
        let png = encode_png(2, 2, &pixels).unwrap();
        assert_eq!(&png[0..8], &SIGNATURE);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes([png[8], png[9], png[10], png[11]]), 13);
        assert_eq!(&png[16..20], &2u32.to_be_bytes());
        assert_eq!(&png[20..24], &2u32.to_be_bytes());
        assert_eq!(png[24], 8);
        assert_eq!(png[25], 6);
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
        let ihdr_crc = u32::from_be_bytes([png[29], png[30], png[31], png[32]]);
        assert_eq!(ihdr_crc, yanshi_core::crc32(&png[12..29]));
    }

    #[test]
    fn idat_payload_carries_filtered_scanlines() {
        let pixels = tiny_pixels();
        let png = encode_png(2, 2, &pixels).unwrap();
        let idat_start = png.windows(4).position(|w| w == b"IDAT").unwrap();
        let length = u32::from_be_bytes([
            png[idat_start - 4],
            png[idat_start - 3],
            png[idat_start - 2],
            png[idat_start - 1],
        ]) as usize;
        let payload = &png[idat_start + 4..idat_start + 4 + length];
        assert_eq!(payload[0], 0x78, "zlib CMF：deflate、32K 窗口");
        assert_eq!(
            ((u16::from(payload[0]) << 8) | u16::from(payload[1])) % 31,
            0,
            "zlib 头必须能被 31 整除（CMF/FLG 校验位）"
        );
        let inflated = zlib_decompress(payload).expect("IDAT 必须是合法 zlib 流");
        let pixels = tiny_pixels();
        let mut expected: Vec<u8> = Vec::with_capacity(2 * (1 + 8));
        for row in 0..2 {
            expected.push(0);
            expected.extend_from_slice(&pixels[row * 8..(row + 1) * 8]);
        }
        assert_eq!(inflated, expected, "解压后应是两条带 filter 的扫描线");
    }

    /// **大图也必须能被正确解回** ✓（尺寸、filter、像素一个不差 ✓）。
    #[test]
    fn large_images_round_trip_through_the_compressed_idat() {
        let width = 64u32;
        let height = 300u32;
        let pixels: Vec<u8> = (0..width * height * 4)
            .map(|index| (index % 253) as u8)
            .collect();
        let png = encode_png(width, height, &pixels).unwrap();
        let idat_start = png.windows(4).position(|w| w == b"IDAT").unwrap();
        let length = u32::from_be_bytes([
            png[idat_start - 4],
            png[idat_start - 3],
            png[idat_start - 2],
            png[idat_start - 1],
        ]) as usize;
        let payload = &png[idat_start + 4..idat_start + 4 + length];
        let inflated = zlib_decompress(payload).expect("IDAT 必须是合法 zlib 流");
        let stride = width as usize * 4;
        assert_eq!(
            inflated.len(),
            (stride + 1) * height as usize,
            "解压后的行数/行长"
        );
        for row in 0..height as usize {
            assert_eq!(
                inflated[row * (stride + 1)],
                0,
                "第 {row} 行的 filter 应为 0"
            );
            assert_eq!(
                &inflated[row * (stride + 1) + 1..row * (stride + 1) + 1 + stride],
                &pixels[row * stride..(row + 1) * stride],
                "第 {row} 行的像素"
            );
        }
    }

    #[test]
    fn invalid_inputs_are_rejected() {
        assert!(encode_png(0, 4, &[]).is_none());
        assert!(encode_png(2, 2, &[0u8; 8]).is_none());
    }

    #[test]
    fn writing_a_file_produces_the_same_bytes() {
        let pixels = tiny_pixels();
        let expected = encode_png(2, 2, &pixels).unwrap();
        let mut path = std::env::temp_dir();
        path.push(format!("yanshi-png-test-{}.png", std::process::id()));
        write_png_file(&path, 2, 2, &pixels).unwrap();
        let written = std::fs::read(&path).unwrap();
        assert_eq!(written, expected);
        let _ = std::fs::remove_file(&path);
    }

    /// **往返必须逐字节一致** ✓（压缩正确性的第一道关 ✓）。
    #[test]
    fn the_compressed_stream_round_trips() {
        for raw in [
            Vec::new(),
            b"a".to_vec(),
            b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec(),
            b"abcdefghijklmnopqrstuvwxyz0123456789".to_vec(),
            (0..=255u8).collect::<Vec<u8>>(),
            sample_image(),
        ] {
            let compressed = zlib_compress(&raw);
            let restored = zlib_decompress(&compressed)
                .unwrap_or_else(|| panic!("自己压的必须能解回来（原始 {} 字节）", raw.len()));
            assert_eq!(restored, raw, "往返不一致（原始 {} 字节）", raw.len());
        }
    }

    #[test]
    fn zlib_decompress_refuses_output_over_the_cap() {
        let payload = vec![0u8; 4096];
        let stream = zlib_compress(&payload);
        assert_eq!(
            zlib_decompress_capped(&stream, 4096).map(|out| out.len()),
            Some(4096),
            "恰好等于上限必须能解"
        );
        assert!(
            zlib_decompress_capped(&stream, 4095).is_none(),
            "超过上限必须被拒绝（不许返回前 4095 字节冒充成功）"
        );
    }

    #[test]
    fn l8_png_round_trips() {
        let gray: Vec<u8> = (0..64)
            .flat_map(|y| (0..48).map(move |x| ((x + y * 3) % 256) as u8))
            .collect();
        let png = encode_png_l8(48, 64, &gray).expect("L8 编码不会失败");
        let (w, h, back) = decode_png_l8(&png).expect("自己编的 L8 必须能解回来");
        assert_eq!((w, h), (48, 64));
        assert_eq!(back, gray);
        let rgba_png = encode_png(
            2,
            2,
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        )
        .expect("RGBA 编码不会失败");
        assert!(
            decode_png_l8(&rgba_png).is_none(),
            "color type 6 必须被拒绝"
        );
        assert!(encode_png_l8(4, 4, &[0u8; 15]).is_none());
        assert!(encode_png_l8(0, 4, &[]).is_none());
    }

    /// **必须真的压缩** ✓ —— 子 agent 报的 G4：导出 2,458,493 字节 ≈ 原始 RGBA ✗（约 20× 膨胀 ✓）。
    #[test]
    fn compression_beats_the_stored_baseline() {
        let raw = sample_image();
        let compressed = zlib_compress(&raw);
        let baseline = zlib_at_level(&raw, 0);
        assert!(
            compressed.len() * 2 < raw.len(),
            "压缩后应显著小于原始：{} vs {}",
            compressed.len(),
            raw.len()
        );
        assert!(
            compressed.len() < baseline.len(),
            "应优于未压缩基线：{} vs {}",
            compressed.len(),
            baseline.len()
        );
    }

    /// **输出的 PNG 必须仍然合法** ✓：结构完整 ✓、IDAT 解压后正是"每行 filter 0 + 该行 RGBA" ✓，
    #[test]
    fn the_encoded_png_still_carries_the_expected_scanlines() {
        let (width, height) = (40u32, 30u32);
        let raw: Vec<u8> = (0..width * height * 4)
            .map(|index| (index % 251) as u8)
            .collect();
        let png = encode_png(width, height, &raw).expect("应能编码");
        assert_eq!(&png[..8], &SIGNATURE, "PNG 魔数");
        let idat_len = u32::from_be_bytes([png[33], png[34], png[35], png[36]]) as usize;
        assert_eq!(&png[37..41], b"IDAT", "第二个块应为 IDAT");
        let payload = &png[41..41 + idat_len];
        let inflated = zlib_decompress(payload).expect("IDAT 必须是合法 zlib 流");
        let stride = width as usize * 4;
        assert_eq!(
            inflated.len(),
            (stride + 1) * height as usize,
            "解压后的扫描线长度"
        );
        for row in 0..height as usize {
            assert_eq!(
                inflated[row * (stride + 1)],
                0,
                "第 {row} 行的 filter 应为 0"
            );
            assert_eq!(
                &inflated[row * (stride + 1) + 1..row * (stride + 1) + 1 + stride],
                &raw[row * stride..(row + 1) * stride],
                "第 {row} 行的像素"
            );
        }
        assert_eq!(
            encode_png(width, height, &raw).unwrap(),
            png,
            "编码必须完全确定 ✓"
        );
    }

    /// **多出来的尾巴必须被拒绝** ✓（旧实现把最后 4 字节当 adler32 ✓ ⇒ 同样拒绝 ✓）——
    #[test]
    fn trailing_bytes_after_the_zlib_stream_are_rejected() {
        let mut stream = zlib_compress(b"hello zlib, hello zlib, hello zlib");
        assert!(zlib_decompress(&stream).is_some(), "干净流必须能解");
        stream.extend_from_slice(b"trailing junk");
        assert!(
            zlib_decompress(&stream).is_none(),
            "有效 zlib 后面挂垃圾 ⇒ 必须拒绝（不能解出前缀就算成功）"
        );
    }
}

#[cfg(test)]
mod png_bench {
    use super::*;

    fn pattern(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let stripe = if (x / 17 + y / 13) % 2 == 0 { 40 } else { 0 };
                out[i] = ((x * 255 / w as usize) as u8).wrapping_add(stripe);
                out[i + 1] = ((y * 255 / h as usize) as u8).wrapping_add(stripe);
                out[i + 2] =
                    (((x + y) * 255 / (w as usize + h as usize)) as u8).wrapping_add(stripe);
                out[i + 3] = 255;
            }
        }
        out
    }

    #[test]
    #[ignore = "微基准：用 --ignored --nocapture 手动跑"]
    fn level_time_and_size() {
        let (w, h) = (3840u32, 2160u32);
        let rgba = pattern(w, h);
        println!();
        println!("  ★ {w}x{h} 的 PNG 编码（**级别—时间—体积 ✓）★");
        for (label, f) in [
            (
                "生产：zlib_compress（DEFLATE_LEVEL）",
                zlib_compress as fn(&[u8]) -> Vec<u8>,
            ),
            (
                "更高级：zlib_compress_best",
                zlib_compress_best as fn(&[u8]) -> Vec<u8>,
            ),
        ] {
            let t = crate::probe::ProbeClock::now();
            let out = f(&rgba);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            println!(
                "  · {label:<34} {ms:8.1} ms｜体积 {:>9} B（{:.2} MB）",
                out.len(),
                out.len() as f64 / 1048576.0
            );
        }
        let t = crate::probe::ProbeClock::now();
        let full = encode_png(w, h, &rgba).expect("应当成功");
        println!(
            "  · 完整 encode_png（**含组装 ＋ chunk ✓）      {:8.1} ms｜体积 {} B",
            t.elapsed().as_secs_f64() * 1000.0,
            full.len()
        );
    }

    /// **★ 四种 filter 的端到端判据 ✗ ★**（第 1000+ 轮 ✓）：
    #[test]
    fn every_png_filter_type_round_trips_to_the_original_pixels() {
        const W: usize = 4;
        const H: usize = 5;
        const CH: usize = 4;
        let stride = W * CH;
        let mut pixels: Vec<u8> = Vec::with_capacity(stride * H);
        for row in 0..H {
            for col in 0..W {
                for c in 0..CH {
                    pixels.push((row * 37 + col * 11 + c * 5 + 17) as u8);
                }
            }
        }
        let mut raw: Vec<u8> = Vec::with_capacity((stride + 1) * H);
        for row in 0..H {
            let filter = row as u8; // 0=None 1=Sub 2=Up 3=Average 4=Paeth ✓
            raw.push(filter);
            let cur = &pixels[row * stride..(row + 1) * stride];
            let prev = if row == 0 {
                None
            } else {
                Some(&pixels[(row - 1) * stride..row * stride])
            };
            for i in 0..stride {
                let x = cur[i];
                let a = if i >= CH { cur[i - CH] } else { 0 };
                let b = prev.map(|p| p[i]).unwrap_or(0);
                let c = if i >= CH {
                    prev.map(|p| p[i - CH]).unwrap_or(0)
                } else {
                    0
                };
                let pred = match filter {
                    0 => 0u8,
                    1 => a,
                    2 => b,
                    3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                    _ => {
                        let p = i32::from(a) + i32::from(b) - i32::from(c);
                        let pa = (p - i32::from(a)).abs();
                        let pb = (p - i32::from(b)).abs();
                        let pc = (p - i32::from(c)).abs();
                        if pa <= pb && pa <= pc {
                            a
                        } else if pb <= pc {
                            b
                        } else {
                            c
                        }
                    }
                };
                raw.push(x.wrapping_sub(pred));
            }
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut z, &raw).expect("压缩扫描线");
        let idat = z.finish().expect("结束 zlib 流");
        let mut png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut chunk = |kind: &[u8; 4], payload: &[u8]| {
            png.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            png.extend_from_slice(kind);
            png.extend_from_slice(payload);
            let mut crc = yanshi_core::crc32_update(0xFFFF_FFFF, kind);
            crc = yanshi_core::crc32_update(crc, payload);
            png.extend_from_slice(&(crc ^ 0xFFFF_FFFF).to_be_bytes());
        };
        let mut ihdr: Vec<u8> = Vec::new();
        ihdr.extend_from_slice(&(W as u32).to_be_bytes());
        ihdr.extend_from_slice(&(H as u32).to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8 位、RGBA、无隔行 ✓
        chunk(b"IHDR", &ihdr);
        chunk(b"IDAT", &idat);
        chunk(b"IEND", &[]);
        let (w, h, got) = decode_png(&png).expect("四种 filter 的 PNG 应当能解开");
        assert_eq!((w as usize, h as usize), (W, H));
        assert_eq!(
            got, pixels,
            "反滤波结果必须逐字节等于原始像素（含 Average/Paeth ✓）"
        );
    }

    /// 拼一个 **CRC 全部正确**的 PNG：签名 + IHDR(声明 `w×h`) + IDAT + IEND ✓。
    fn crafted_png(width: u32, height: u32, color_type: u8, idat: &[u8]) -> Vec<u8> {
        let mut png: Vec<u8> = SIGNATURE.to_vec();
        let mut chunk = |kind: &[u8; 4], payload: &[u8]| {
            png.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            png.extend_from_slice(kind);
            png.extend_from_slice(payload);
            let mut crc = yanshi_core::crc32_update(0xFFFF_FFFF, kind);
            crc = yanshi_core::crc32_update(crc, payload);
            png.extend_from_slice(&(crc ^ 0xFFFF_FFFF).to_be_bytes());
        };
        let mut ihdr: Vec<u8> = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, color_type, 0, 0, 0]);
        chunk(b"IHDR", &ihdr);
        chunk(b"IDAT", idat);
        chunk(b"IEND", &[]);
        png
    }

    /// 一段能正常 inflate 的 zlib 流（内容与尺寸声明**无关** ⇒ 炸弹形态 ✓）。
    fn zlib_of(data: &[u8]) -> Vec<u8> {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut z, data).expect("压缩");
        z.finish().expect("结束 zlib 流")
    }

    /// **防解压炸弹 ①**：IHDR 声明的边长/总像素超上限 ⇒ 在分配前就 `None` ✓。
    #[test]
    fn huge_declared_png_is_refused_at_the_header_gate() {
        let idat = zlib_of(&[0u8; 16]);
        assert!(decode_png(&crafted_png(70000, 4, 6, &idat)).is_none());
        assert!(decode_png(&crafted_png(65535, 65535, 6, &idat)).is_none());
        let good = encode_png(
            2,
            2,
            &[
                255, 0, 0, 255, //
                0, 255, 0, 128, //
                0, 0, 255, 255, //
                1, 2, 3, 4,
            ],
        )
        .expect("编码 2×2");
        let (w, h, _) = decode_png(&good).expect("2×2 必须仍能解开（闸门没误伤 ✓）");
        assert_eq!((w, h), (2, 2));
    }

    /// **防解压炸弹 ②**：inflate 输出超过 IHDR 声明所需 ⇒ `None` ✓。
    #[test]
    fn inflated_output_beyond_declared_size_is_refused() {
        let bomb = zlib_of(&[0u8; 1024 * 1024]);
        assert!(decode_png(&crafted_png(2, 2, 6, &bomb)).is_none());
        let short = zlib_of(&[0u8; 8]);
        assert!(decode_png(&crafted_png(64, 64, 6, &short)).is_none());
    }

    #[test]
    fn fuzz_decode_png_never_panics_on_arbitrary_or_mutated_bytes() {
        let valid = encode_png(4, 4, &[128u8; 4 * 4 * 4]).expect("encode valid png");
        let mut seed: u64 = 0x517cc1b727220a95;
        let next_u64 = |s: &mut u64| -> u64 {
            *s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = *s;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        // Truncations of valid PNG
        for cut in 0..=valid.len() {
            let _ = decode_png(&valid[..cut]);
        }
        // Bit-flipped mutations of valid PNG + arbitrary byte streams
        for i in 0..256 {
            let mut buf = if i % 2 == 0 {
                let mut m = valid.clone();
                let flips = (next_u64(&mut seed) % 6) as usize + 1;
                for _ in 0..flips {
                    let pos = (next_u64(&mut seed) as usize) % m.len();
                    m[pos] ^= (next_u64(&mut seed) & 0xFF) as u8;
                }
                m
            } else {
                let len = (next_u64(&mut seed) % 256) as usize;
                (0..len)
                    .map(|_| (next_u64(&mut seed) & 0xFF) as u8)
                    .collect()
            };
            if i % 8 == 0 && buf.len() >= 8 {
                buf[..8].copy_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
            }
            let _ = decode_png(&buf);
        }
    }
}
