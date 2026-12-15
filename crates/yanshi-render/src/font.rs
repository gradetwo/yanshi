//! 内置 ASCII 位图字体与文字栅格化（设计文档 4.2 `Text`、1175 / 1287）。

use std::sync::OnceLock;

use crate::buffer::Buffer;
use crate::color::{premultiply, LinearRgba};

/// 内置字形的宽度（像素）。
pub const GLYPH_WIDTH: u32 = 5;

/// 内置字形的高度（像素）。
pub const GLYPH_HEIGHT: u32 = 7;

const ROWS: usize = 7;

const GLYPH_COUNT: usize = 95;

const FIRST_CHAR: u32 = 0x20;

const FALLBACK_CHAR: char = '?';

/// 内置 5×7 ASCII 位图字体的字形表。
#[derive(Debug, Clone, Copy)]
pub struct BitmapFont {
    /// 每项 7 行位掩码（bit 0 = 最左列），按码位顺序排列 `0x20..=0x7E`。
    glyphs: &'static [[u8; ROWS]],
}

impl BitmapFont {
    /// 内置字体（首次调用时解析一次字形表，之后共享同一份静态数据）。
    pub fn builtin() -> &'static BitmapFont {
        static FONT: OnceLock<BitmapFont> = OnceLock::new();
        FONT.get_or_init(|| BitmapFont {
            glyphs: glyph_table(),
        })
    }

    /// 取字形：每行一个位掩码，**bit 0 = 最左列**，长度恒为 7。
    pub fn glyph(&self, ch: char) -> Option<&'static [u8]> {
        let code = ch as u32;
        if !(FIRST_CHAR..FIRST_CHAR + GLYPH_COUNT as u32).contains(&code) {
            return None;
        }
        let table: &'static [[u8; ROWS]] = self.glyphs;
        table
            .get((code - FIRST_CHAR) as usize)
            .map(|rows| &rows[..])
    }

    /// 文本的像素尺寸 `(宽, 高)`。
    pub fn measure(&self, text: &str, scale: u32, tracking: u32) -> (u32, u32) {
        let scale = scale.max(1);
        let scale64 = u64::from(scale);
        let advance = u64::from(GLYPH_WIDTH) * scale64;
        let gap = u64::from(tracking);
        let mut lines = 0u64;
        let mut widest = 0u64;
        for line in text.split('\n') {
            lines += 1;
            let count = line.chars().count() as u64;
            if count > 0 {
                let width = count * advance + (count - 1) * gap;
                widest = widest.max(width);
            }
        }
        let ink_height = u64::from(GLYPH_HEIGHT) * scale64;
        let line_height = ink_height + scale64;
        let height = (lines - 1) * line_height + ink_height;
        (clamp_u32(widest), clamp_u32(height))
    }
}

fn clamp_u32(value: u64) -> u32 {
    value.min(u64::from(u32::MAX)) as u32
}

/// 把文本栅格化进缓冲区。
#[allow(clippy::too_many_arguments)] // 签名由设计接口固定（buffer/文本/位置/倍率/颜色/对齐/盒宽）。
/// 图集路径的缩放 ✓：单元 16×16 ⇒ `round(size/16)` ✓（**最小 1** ✓）。
pub fn atlas_scale_for_size(size: f64) -> u32 {
    let scale = (size.max(1.0) / f64::from(crate::font_atlas::CELL)).round() as i64;
    scale.clamp(1, 64) as u32
}

/// 这份文本走**图集**路径吗 ✓（含 ASCII 之外的**可打印**字符 ⇒ 是 ✓；控制字符忽略 ✓）？
pub fn uses_atlas(text: &str) -> bool {
    let font = BitmapFont::builtin();
    text.chars()
        .any(|ch| !ch.is_control() && font.glyph(ch).is_none())
}

/// **按尺寸量测**文本 ✓：ASCII 走 5×7 度量 ✓，其余走 16×16 图集度量 ✓。
pub fn measure_sized(text: &str, size: f64, box_width: f64) -> (u32, u32) {
    if !uses_atlas(text) {
        let scale = text_scale_for_size_local(size);
        let (width, height) = BitmapFont::builtin().measure(text, scale, 0);
        return (width.max(box_width as u32), height);
    }
    let scale = atlas_scale_for_size(size);
    let cell = crate::font_atlas::CELL * scale;
    let lines = text.split('\n').count().max(1) as u32;
    let widest = text
        .split('\n')
        .map(|line| line.chars().count() as u32 * cell)
        .max()
        .unwrap_or(0);
    (
        widest.max(box_width as u32),
        cell * lines + scale * lines.saturating_sub(1),
    )
}

fn text_scale_for_size_local(size: f64) -> u32 {
    let scale = (size.max(1.0) / f64::from(GLYPH_HEIGHT)).round() as i64;
    scale.clamp(1, 64) as u32
}

/// **按尺寸绘制** ✓（`size` 是磅值 ✓，不是缩放 ✓）—— 分流与缩放都在这里决定 ✓，
#[allow(clippy::too_many_arguments)]
pub fn draw_text_sized(
    buffer: &mut Buffer,
    text: &str,
    x: f64,
    y: f64,
    size: f64,
    color: [f32; 4],
    align: &str,
    box_width: f64,
    coverage: &dyn Fn(f64, f64) -> f32,
) -> u32 {
    if uses_atlas(text) {
        draw_atlas_text_with_scale(
            buffer,
            text,
            x,
            y,
            atlas_scale_for_size(size),
            color,
            align,
            box_width,
            coverage,
        )
    } else {
        draw_text_clipped(
            buffer,
            text,
            x,
            y,
            text_scale_for_size_local(size),
            color,
            align,
            box_width,
            coverage,
        )
    }
}

/// 用内置 5×7 ASCII 字体绘制 ✓（`scale` 是**缩放倍数** ✓；含 CJK 时请用 [`draw_text_sized`] ✓，
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    buffer: &mut Buffer,
    text: &str,
    x: f64,
    y: f64,
    scale: u32,
    color: [f32; 4],
    align: &str,
    box_width: f64,
) -> u32 {
    draw_text_clipped(
        buffer,
        text,
        x,
        y,
        scale,
        color,
        align,
        box_width,
        &|_, _| 1.0,
    )
}

/// 与 [`draw_text`] 相同，但**逐像素**乘以选区覆盖度 ✓（选区外一个像素都不写 ✓）。
#[allow(clippy::too_many_arguments)]
pub fn draw_text_clipped(
    buffer: &mut Buffer,
    text: &str,
    x: f64,
    y: f64,
    scale: u32,
    color: [f32; 4],
    align: &str,
    box_width: f64,
    coverage: &dyn Fn(f64, f64) -> f32,
) -> u32 {
    let font = BitmapFont::builtin();
    if text
        .chars()
        .any(|ch| !ch.is_control() && font.glyph(ch).is_none())
    {
        return draw_atlas_text(buffer, text, x, y, scale, color, align, box_width, coverage);
    }
    let scale = scale.max(1);
    let source: LinearRgba = premultiply(color);
    let (text_width, _) = font.measure(text, scale, 0);
    let box_width = if box_width > 0.0 {
        box_width
    } else {
        f64::from(text_width)
    };
    let offset = match align {
        "center" => (box_width - f64::from(text_width)) / 2.0,
        "right" => box_width - f64::from(text_width),
        _ => 0.0,
    };
    let origin_x = (x + offset).round() as i64;
    let origin_y = y.round() as i64;
    let scale_i = i64::from(scale);
    let glyph_advance = i64::from(GLYPH_WIDTH) * scale_i;
    let line_height = i64::from(GLYPH_HEIGHT) * scale_i + scale_i;
    let (buffer_x, buffer_y) = buffer.origin();
    let (buffer_width, buffer_height) = (buffer.width(), buffer.height());

    let step = buffer.step() as i64;
    let buf_x_end = buffer_x + i64::from(buffer_width) * step;
    let buf_y_end = buffer_y + i64::from(buffer_height) * step;
    let glyph_h_px = i64::from(GLYPH_HEIGHT) * scale_i;
    let mut drawn = 0u32;
    for (line_index, line) in text.split('\n').enumerate() {
        let line_y = origin_y + line_index as i64 * line_height;
        if line_y + glyph_h_px <= buffer_y || line_y >= buf_y_end {
            continue;
        }
        let mut pen_x = origin_x;
        for ch in line.chars() {
            let Some(rows) = font.glyph(ch).or_else(|| font.glyph(FALLBACK_CHAR)) else {
                continue;
            };
            if pen_x + glyph_advance <= buffer_x || pen_x >= buf_x_end {
                pen_x += glyph_advance;
                continue;
            }
            for (row, &mask) in rows.iter().enumerate() {
                if mask == 0 {
                    continue;
                }
                let cell_y0 = line_y + i64::from(row as u32) * scale_i;
                let dy_start = (buffer_y - cell_y0).clamp(0, scale_i);
                let dy_end = (buf_y_end - cell_y0).clamp(0, scale_i);
                if dy_start >= dy_end {
                    continue;
                }
                for col in 0..GLYPH_WIDTH {
                    if mask & (1u8 << col) == 0 {
                        continue;
                    }
                    let cell_x0 = pen_x + i64::from(col) * scale_i;
                    let dx_start = (buffer_x - cell_x0).clamp(0, scale_i);
                    let dx_end = (buf_x_end - cell_x0).clamp(0, scale_i);
                    if dx_start >= dx_end {
                        continue;
                    }
                    if step == 1 {
                        for dy in dy_start..dy_end {
                            let document_y = cell_y0 + dy;
                            let local_y = (document_y - buffer_y) as u32;
                            let py = document_y as f64 + 0.5;
                            for dx in dx_start..dx_end {
                                let document_x = cell_x0 + dx;
                                let local_x = (document_x - buffer_x) as u32;
                                let selection =
                                    coverage(document_x as f64 + 0.5, py).clamp(0.0, 1.0);
                                if selection <= 0.0 {
                                    continue;
                                }
                                let src = if selection >= 1.0 {
                                    source
                                } else {
                                    premultiply([
                                        color[0],
                                        color[1],
                                        color[2],
                                        color[3] * selection,
                                    ])
                                };
                                buffer.blend_at(local_x, local_y, src);
                                drawn += 1;
                            }
                        }
                    } else {
                        for dy in dy_start..dy_end {
                            let document_y = cell_y0 + dy;
                            let rel_y = document_y - buffer_y;
                            if rel_y % step != 0 {
                                continue;
                            }
                            let local_y = (rel_y / step) as u32;
                            if local_y >= buffer_height {
                                continue;
                            }
                            let py = document_y as f64 + 0.5;
                            for dx in dx_start..dx_end {
                                let document_x = cell_x0 + dx;
                                let rel_x = document_x - buffer_x;
                                if rel_x % step != 0 {
                                    continue;
                                }
                                let local_x = (rel_x / step) as u32;
                                if local_x >= buffer_width {
                                    continue;
                                }
                                let selection =
                                    coverage(document_x as f64 + 0.5, py).clamp(0.0, 1.0);
                                if selection <= 0.0 {
                                    continue;
                                }
                                let src = if selection >= 1.0 {
                                    source
                                } else {
                                    premultiply([
                                        color[0],
                                        color[1],
                                        color[2],
                                        color[3] * selection,
                                    ])
                                };
                                buffer.blend_at(local_x, local_y, src);
                                drawn += 1;
                            }
                        }
                    }
                }
            }
            pen_x += glyph_advance;
        }
    }
    drawn
}

fn glyph_table() -> &'static [[u8; ROWS]] {
    static TABLE: OnceLock<[[u8; ROWS]; GLYPH_COUNT]> = OnceLock::new();
    &TABLE.get_or_init(parse_glyphs)[..]
}

fn parse_glyphs() -> [[u8; ROWS]; GLYPH_COUNT] {
    let mut table = [[0u8; ROWS]; GLYPH_COUNT];
    for (index, art) in GLYPH_ART.iter().enumerate() {
        table[index] = decode_glyph(art);
    }
    table
}

fn decode_glyph(art: &str) -> [u8; ROWS] {
    let mut rows = [0u8; ROWS];
    for (row, line) in art.split('\n').take(ROWS).enumerate() {
        let mut mask = 0u8;
        for (col, byte) in line
            .trim_start()
            .bytes()
            .enumerate()
            .take(GLYPH_WIDTH as usize)
        {
            if byte == b'1' {
                mask |= 1u8 << col;
            }
        }
        rows[row] = mask;
    }
    rows
}

const GLYPH_ART: [&str; GLYPH_COUNT] = [
    "00000
     00000
     00000
     00000
     00000
     00000
     00000",
    "00100
     00100
     00100
     00100
     00100
     00000
     00100",
    "01010
     01010
     00000
     00000
     00000
     00000
     00000",
    "01010
     01010
     11111
     01010
     11111
     01010
     01010",
    "00100
     01111
     10100
     01110
     00101
     11110
     00100",
    "11000
     11001
     00010
     00100
     01000
     10011
     00011",
    "01000
     10100
     10100
     01000
     10101
     10010
     01101",
    "00100
     00100
     00000
     00000
     00000
     00000
     00000",
    "00010
     00100
     01000
     01000
     01000
     00100
     00010",
    "01000
     00100
     00010
     00010
     00010
     00100
     01000",
    "00000
     00100
     10101
     01110
     10101
     00100
     00000",
    "00000
     00100
     00100
     11111
     00100
     00100
     00000",
    "00000
     00000
     00000
     00000
     00110
     00100
     01000",
    "00000
     00000
     00000
     11111
     00000
     00000
     00000",
    "00000
     00000
     00000
     00000
     00000
     01100
     01100",
    "00001
     00010
     00010
     00100
     01000
     01000
     10000",
    "01110
     10001
     10011
     10101
     11001
     10001
     01110",
    "00100
     01100
     00100
     00100
     00100
     00100
     01110",
    "01110
     10001
     00001
     00010
     00100
     01000
     11111",
    "11111
     00010
     00100
     00010
     00001
     10001
     01110",
    "00010
     00110
     01010
     10010
     11111
     00010
     00010",
    "11111
     10000
     11110
     00001
     00001
     10001
     01110",
    "00110
     01000
     10000
     11110
     10001
     10001
     01110",
    "11111
     00001
     00010
     00100
     01000
     01000
     01000",
    "01110
     10001
     10001
     01110
     10001
     10001
     01110",
    "01110
     10001
     10001
     01111
     00001
     00010
     01100",
    "00000
     01100
     01100
     00000
     01100
     01100
     00000",
    "00000
     01100
     01100
     00000
     01100
     00100
     01000",
    "00010
     00100
     01000
     10000
     01000
     00100
     00010",
    "00000
     00000
     11111
     00000
     11111
     00000
     00000",
    "01000
     00100
     00010
     00001
     00010
     00100
     01000",
    "01110
     10001
     00001
     00010
     00100
     00000
     00100",
    "01110
     10001
     10111
     10101
     10111
     10000
     01110",
    "01110
     10001
     10001
     11111
     10001
     10001
     10001",
    "11110
     10001
     10001
     11110
     10001
     10001
     11110",
    "01110
     10001
     10000
     10000
     10000
     10001
     01110",
    "11100
     10010
     10001
     10001
     10001
     10010
     11100",
    "11111
     10000
     10000
     11110
     10000
     10000
     11111",
    "11111
     10000
     10000
     11110
     10000
     10000
     10000",
    "01110
     10001
     10000
     10111
     10001
     10001
     01111",
    "10001
     10001
     10001
     11111
     10001
     10001
     10001",
    "01110
     00100
     00100
     00100
     00100
     00100
     01110",
    "00111
     00010
     00010
     00010
     00010
     10010
     01100",
    "10001
     10010
     10100
     11000
     10100
     10010
     10001",
    "10000
     10000
     10000
     10000
     10000
     10000
     11111",
    "10001
     11011
     10101
     10101
     10001
     10001
     10001",
    "10001
     10001
     11001
     10101
     10011
     10001
     10001",
    "01110
     10001
     10001
     10001
     10001
     10001
     01110",
    "11110
     10001
     10001
     11110
     10000
     10000
     10000",
    "01110
     10001
     10001
     10001
     10101
     10010
     01101",
    "11110
     10001
     10001
     11110
     10100
     10010
     10001",
    "01111
     10000
     10000
     01110
     00001
     00001
     11110",
    "11111
     00100
     00100
     00100
     00100
     00100
     00100",
    "10001
     10001
     10001
     10001
     10001
     10001
     01110",
    "10001
     10001
     10001
     10001
     10001
     01010
     00100",
    "10001
     10001
     10001
     10101
     10101
     11011
     10001",
    "10001
     10001
     01010
     00100
     01010
     10001
     10001",
    "10001
     10001
     01010
     00100
     00100
     00100
     00100",
    "11111
     00001
     00010
     00100
     01000
     10000
     11111",
    "01110
     01000
     01000
     01000
     01000
     01000
     01110",
    "10000
     01000
     01000
     00100
     00010
     00010
     00001",
    "01110
     00010
     00010
     00010
     00010
     00010
     01110",
    "00100
     01010
     10001
     00000
     00000
     00000
     00000",
    "00000
     00000
     00000
     00000
     00000
     00000
     11111",
    "01000
     00100
     00000
     00000
     00000
     00000
     00000",
    "00000
     00000
     01110
     00001
     01111
     10001
     01111",
    "10000
     10000
     11110
     10001
     10001
     10001
     11110",
    "00000
     00000
     01110
     10000
     10000
     10001
     01110",
    "00001
     00001
     01111
     10001
     10001
     10001
     01111",
    "00000
     00000
     01110
     10001
     11111
     10000
     01110",
    "00110
     01001
     01000
     11100
     01000
     01000
     01000",
    "00000
     01111
     10001
     10001
     01111
     00001
     01110",
    "10000
     10000
     11110
     10001
     10001
     10001
     10001",
    "00100
     00000
     01100
     00100
     00100
     00100
     01110",
    "00010
     00000
     00110
     00010
     00010
     10010
     01100",
    "10000
     10000
     10010
     10100
     11000
     10100
     10010",
    "01100
     00100
     00100
     00100
     00100
     00100
     01110",
    "00000
     00000
     11010
     10101
     10101
     10101
     10101",
    "00000
     00000
     11110
     10001
     10001
     10001
     10001",
    "00000
     00000
     01110
     10001
     10001
     10001
     01110",
    "00000
     11110
     10001
     10001
     11110
     10000
     10000",
    "00000
     01111
     10001
     10001
     01111
     00001
     00001",
    "00000
     00000
     10110
     11001
     10000
     10000
     10000",
    "00000
     00000
     01111
     10000
     01110
     00001
     11110",
    "01000
     01000
     11100
     01000
     01000
     01001
     00110",
    "00000
     00000
     10001
     10001
     10001
     10011
     01101",
    "00000
     00000
     10001
     10001
     10001
     01010
     00100",
    "00000
     00000
     10001
     10101
     10101
     10101
     01010",
    "00000
     00000
     10001
     01010
     00100
     01010
     10001",
    "00000
     10001
     10001
     10001
     01111
     00001
     01110",
    "00000
     00000
     11111
     00010
     00100
     01000
     11111",
    "00110
     01000
     01000
     11000
     01000
     01000
     00110",
    "00100
     00100
     00100
     00100
     00100
     00100
     00100",
    "01100
     00010
     00010
     00011
     00010
     00010
     01100",
    "00000
     00000
     01000
     10101
     00010
     00000
     00000",
];

#[allow(clippy::too_many_arguments)]
fn draw_atlas_text_with_scale(
    buffer: &mut Buffer,
    text: &str,
    x: f64,
    y: f64,
    scale: u32,
    color: [f32; 4],
    align: &str,
    box_width: f64,
    coverage: &dyn Fn(f64, f64) -> f32,
) -> u32 {
    draw_atlas_text(
        buffer,
        text,
        x,
        y,
        scale.saturating_mul(crate::font_atlas::CELL),
        color,
        align,
        box_width,
        coverage,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_atlas_text(
    buffer: &mut Buffer,
    text: &str,
    x: f64,
    y: f64,
    size: u32,
    color: [f32; 4],
    align: &str,
    box_width: f64,
    coverage: &dyn Fn(f64, f64) -> f32,
) -> u32 {
    let atlas = crate::font_atlas::Atlas::builtin();
    let fallback = BitmapFont::builtin();
    let cell = crate::font_atlas::CELL;
    let scale = ((size as f64) / f64::from(cell)).round().max(1.0) as u32;
    let advance = i64::from(cell * scale);
    let line_height = i64::from(cell * scale + scale);

    let mut text_width = 0u32;
    for line in text.split('\n') {
        text_width = text_width.max(line.chars().count() as u32 * cell * scale);
    }
    let box_width = if box_width > 0.0 {
        box_width
    } else {
        f64::from(text_width)
    };
    let offset = match align {
        "center" => (box_width - f64::from(text_width)) / 2.0,
        "right" => box_width - f64::from(text_width),
        _ => 0.0,
    };
    let origin_x = (x + offset).round() as i64;
    let origin_y = y.round() as i64;
    let (buffer_x, buffer_y) = buffer.origin();
    let (buffer_width, buffer_height) = (buffer.width(), buffer.height());

    let full_source = premultiply(color);
    let step = buffer.step() as i64;
    let scale_i = i64::from(scale);
    let buf_x_end = buffer_x + i64::from(buffer_width) * step;
    let buf_y_end = buffer_y + i64::from(buffer_height) * step;
    let fallback_rows = fallback.glyph(FALLBACK_CHAR);
    let mut drawn = 0u32;
    for (line_index, line) in text.split('\n').enumerate() {
        let line_y = origin_y + line_index as i64 * line_height;
        if line_y + advance <= buffer_y || line_y >= buf_y_end {
            continue;
        }
        let mut pen_x = origin_x;
        for ch in line.chars() {
            if ch.is_whitespace() {
                pen_x += advance;
                continue;
            }
            if pen_x + advance <= buffer_x || pen_x >= buf_x_end {
                pen_x += advance;
                continue;
            }
            let bitmap = atlas.glyph(ch as u32);
            for row in 0..cell {
                let cell_y0 = line_y + i64::from(row) * scale_i;
                let dy_start = (buffer_y - cell_y0).clamp(0, scale_i);
                let dy_end = (buf_y_end - cell_y0).clamp(0, scale_i);
                if dy_start >= dy_end {
                    continue;
                }
                for col in 0..cell {
                    let lit = match bitmap {
                        Some(bitmap) => crate::font_atlas::Atlas::pixel(bitmap, col, row),
                        None => {
                            let Some(rows) = fallback_rows else {
                                continue;
                            };
                            let source_row = (row * GLYPH_HEIGHT / cell) as usize;
                            let source_col = (col * GLYPH_WIDTH / cell) as usize;
                            rows.get(source_row)
                                .map(|mask| mask & (1u8 << source_col) != 0)
                                .unwrap_or(false)
                        }
                    };
                    if !lit {
                        continue;
                    }
                    let cell_x0 = pen_x + i64::from(col) * scale_i;
                    let dx_start = (buffer_x - cell_x0).clamp(0, scale_i);
                    let dx_end = (buf_x_end - cell_x0).clamp(0, scale_i);
                    if dx_start >= dx_end {
                        continue;
                    }
                    if step == 1 {
                        for dy in dy_start..dy_end {
                            let document_y = cell_y0 + dy;
                            let local_y = (document_y - buffer_y) as u32;
                            let py = document_y as f64 + 0.5;
                            for dx in dx_start..dx_end {
                                let document_x = cell_x0 + dx;
                                let local_x = (document_x - buffer_x) as u32;
                                let selection =
                                    coverage(document_x as f64 + 0.5, py).clamp(0.0, 1.0);
                                if selection <= 0.0 {
                                    continue;
                                }
                                let src = if selection >= 1.0 {
                                    full_source
                                } else {
                                    premultiply([
                                        color[0],
                                        color[1],
                                        color[2],
                                        color[3] * selection,
                                    ])
                                };
                                buffer.blend_at(local_x, local_y, src);
                                drawn += 1;
                            }
                        }
                    } else {
                        for dy in dy_start..dy_end {
                            let document_y = cell_y0 + dy;
                            let rel_y = document_y - buffer_y;
                            if rel_y % step != 0 {
                                continue;
                            }
                            let local_y = (rel_y / step) as u32;
                            if local_y >= buffer_height {
                                continue;
                            }
                            let py = document_y as f64 + 0.5;
                            for dx in dx_start..dx_end {
                                let document_x = cell_x0 + dx;
                                let rel_x = document_x - buffer_x;
                                if rel_x % step != 0 {
                                    continue;
                                }
                                let local_x = (rel_x / step) as u32;
                                if local_x >= buffer_width {
                                    continue;
                                }
                                let selection =
                                    coverage(document_x as f64 + 0.5, py).clamp(0.0, 1.0);
                                if selection <= 0.0 {
                                    continue;
                                }
                                let src = if selection >= 1.0 {
                                    full_source
                                } else {
                                    premultiply([
                                        color[0],
                                        color[1],
                                        color[2],
                                        color[3] * selection,
                                    ])
                                };
                                buffer.blend_at(local_x, local_y, src);
                                drawn += 1;
                            }
                        }
                    }
                }
            }
            pen_x += advance;
        }
    }
    drawn
}

#[cfg(test)]
#[path = "font_tests.rs"]
mod tests;
