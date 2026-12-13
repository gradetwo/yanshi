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
mod tests {
    use crate::buffer::Buffer;

    /// 统计画布上"有墨"的像素数 ✓（与检查脚本同一口径 ✓）。
    fn ink_count(buffer: &Buffer) -> usize {
        let (w, h) = (buffer.width(), buffer.height());
        let mut n = 0;
        for y in 0..h {
            for x in 0..w {
                let pixel = buffer.pixel(x, y);
                if pixel[3] > 0.004 && (pixel[0] < 0.96 || pixel[1] < 0.96 || pixel[2] < 0.96) {
                    n += 1;
                }
            }
        }
        n
    }

    fn draw_sized(text: &str, size: f64) -> Buffer {
        let mut buffer = Buffer::new(0, 0, 256, 160);
        draw_text_sized(
            &mut buffer,
            text,
            4.0,
            4.0,
            size,
            [0.0, 0.0, 0.0, 1.0],
            "left",
            0.0,
            &|_, _| 1.0,
        );
        buffer
    }

    /// **含 CJK 的文本必须响应字号** ✓ —— 子 agent 报的 #1：字号 42 与 120 得到完全相同的墨迹 ✗。
    #[test]
    fn cjk_text_honours_the_size() {
        let small = ink_count(&draw_sized("中文永", 21.0));
        let large = ink_count(&draw_sized("中文永", 42.0));
        assert!(
            small > 0 && large > 0,
            "CJK 文本应画出像素（小 {small}、大 {large}）"
        );
        assert!(
            large > small * 2,
            "字号翻倍后墨迹应显著增多（小 {small} → 大 {large}）"
        );
        let ascii_small = ink_count(&draw_sized("AB", 14.0));
        let ascii_large = ink_count(&draw_sized("AB", 42.0));
        assert!(
            ascii_large > ascii_small * 2,
            "ASCII 也应响应字号（{ascii_small} → {ascii_large}）"
        );
    }

    /// **空白字符只推进、不画 `?`** ✓ —— 子 agent 报的 #2：空格与破折号都显示成 `?` ✗。
    #[test]
    fn whitespace_advances_without_a_question_mark() {
        let with_space = ink_count(&draw_sized("中 文", 32.0));
        let without = ink_count(&draw_sized("中文", 32.0));
        assert!(with_space > 0, "应画出像素");
        assert!(
            with_space <= without,
            "空格不应画出 `?`（含空格 {with_space} 应 ≤ 无空格 {without}）"
        );
    }

    /// **包围盒与墨迹同源** ✓ —— 子 agent 报的 #3：CJK 包围盒 510×119 而墨迹仅 92×14 ✗。
    #[test]
    fn the_text_bbox_matches_the_ink() {
        for (text, size) in [("中文永", 32.0), ("AB", 21.0)] {
            let (width, height) = measure_sized(text, size, 0.0);
            let buffer = draw_sized(text, size);
            let mut max_x = 0u32;
            let mut max_y = 0u32;
            for y in 0..buffer.height() {
                for x in 0..buffer.width() {
                    if buffer.pixel(x, y)[3] > 0.004 {
                        max_x = max_x.max(x + 1);
                        max_y = max_y.max(y + 1);
                    }
                }
            }
            let cell = if uses_atlas(text) {
                crate::font_atlas::CELL * atlas_scale_for_size(size)
            } else {
                GLYPH_HEIGHT * crate::object::text_scale_for_size(size)
            };
            assert!(
                max_x + 8 <= width + cell && max_y + 8 <= height + cell,
                "「{text}」@ {size}: 量测 {width}×{height} 与墨迹 {max_x}×{max_y} 相差超过一格"
            );
        }
    }
    use super::*;

    /// 取缓冲内 alpha > 0.5 的像素数（用于对齐断言）。
    fn inked_columns(buffer: &Buffer) -> Vec<u32> {
        let mut columns = Vec::new();
        for x in 0..buffer.width() {
            for y in 0..buffer.height() {
                if buffer.pixel(x, y)[3] > 0.5 {
                    columns.push(x);
                    break;
                }
            }
        }
        columns
    }

    #[test]
    fn glyph_lookup_returns_ascii_and_rejects_unknown() {
        let font = BitmapFont::builtin();
        let a = font.glyph('A').expect("'A' 应有字形");
        assert_eq!(a.len(), ROWS);
        assert!(a.iter().any(|row| *row != 0), "'A' 不能是空字形");
        assert_eq!(a[0], 0b0_1110);
        assert_eq!(a[3], 0b1_1111);
        assert_eq!(a[6], 0b1_0001);

        let space = font.glyph(' ').expect("空格应有字形");
        assert_eq!(space, &[0u8; ROWS]);
        assert!(font.glyph('~').is_some());
        assert!(font.glyph('0').is_some());
        let bang = font.glyph('!').expect("'!' 应有字形");
        assert_eq!(bang[0], 0b0_0100);
        assert_eq!(bang[5], 0b0_0000);
        assert_eq!(bang[6], 0b0_0100);

        assert!(font.glyph('☃').is_none());
        assert!(font.glyph('中').is_none());
        assert!(font.glyph('\t').is_none());
        assert!(font.glyph('\u{0}').is_none());
        assert_eq!(BitmapFont::builtin().glyph('A'), font.glyph('A'));
    }

    #[test]
    fn glyph_art_is_well_formed() {
        let font = BitmapFont::builtin();
        for code in FIRST_CHAR..FIRST_CHAR + GLYPH_COUNT as u32 {
            let ch = char::from_u32(code).expect("ASCII 码位应可转换为 char");
            let rows = font.glyph(ch).expect("表内字符必须有字形");
            assert_eq!(rows.len(), ROWS, "{ch:?} 行数不对");
        }
        for (index, art) in GLYPH_ART.iter().enumerate() {
            let ch = char::from_u32(FIRST_CHAR + index as u32).unwrap();
            let lines: Vec<&str> = art.split('\n').collect();
            assert_eq!(lines.len(), ROWS, "{ch:?} 位串应有 7 行");
            for line in lines {
                let trimmed = line.trim_start();
                assert_eq!(
                    trimmed.chars().count(),
                    GLYPH_WIDTH as usize,
                    "{ch:?} 每行应 5 列"
                );
                assert!(
                    trimmed.bytes().all(|byte| byte == b'0' || byte == b'1'),
                    "{ch:?} 只允许 0/1"
                );
            }
            for mask in decode_glyph(art) {
                assert_eq!(mask & !0b1_1111, 0, "{ch:?} 掩码越界");
            }
        }
    }

    #[test]
    fn measure_reports_fixed_sizes() {
        let font = BitmapFont::builtin();
        assert_eq!(font.measure("AB", 1, 0), (10, 7));
        assert_eq!(font.measure("A\nB", 1, 0), (5, 15));
        assert_eq!(font.measure("", 1, 0), (0, 7));
        assert_eq!(font.measure("ABC", 1, 1), (3 * 5 + 2, 7));
        assert_eq!(font.measure("AB", 2, 0), (20, 14));
        assert_eq!(font.measure("A\nB", 2, 0), (10, 30));
        assert_eq!(font.measure("☃", 1, 0), (5, 7));
        assert_eq!(font.measure("A\n", 1, 0), (5, 15));
        assert_eq!(font.measure("AB", 0, 0), (10, 7));
    }

    #[test]
    fn draw_single_glyph_sets_expected_pixels() {
        let mut buffer = Buffer::new(0, 0, 8, 8);
        let drawn = draw_text(
            &mut buffer,
            "A",
            0.0,
            0.0,
            1,
            [1.0, 0.0, 0.0, 1.0],
            "left",
            0.0,
        );
        assert_eq!(drawn, 18);

        assert_eq!(buffer.pixel(0, 0), [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(buffer.pixel(1, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(buffer.pixel(2, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(buffer.pixel(3, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(buffer.pixel(4, 0), [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(buffer.pixel(0, 1), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(buffer.pixel(1, 1), [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(buffer.pixel(4, 1), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(buffer.pixel(2, 3), [1.0, 0.0, 0.0, 1.0]);

        let any = (0..8).any(|x| (0..8).any(|y| buffer.pixel(x, y)[3] > 0.5));
        assert!(any, "应至少画出一个像素");
    }

    #[test]
    fn newline_moves_to_next_line_and_unknown_falls_back_to_question_mark() {
        let mut buffer = Buffer::new(0, 0, 8, 16);
        let drawn = draw_text(
            &mut buffer,
            "A\nB",
            0.0,
            0.0,
            1,
            [1.0, 1.0, 1.0, 1.0],
            "left",
            0.0,
        );
        assert_eq!(drawn, 18 + 20);
        assert_eq!(buffer.pixel(1, 0)[3], 1.0);
        assert_eq!(buffer.pixel(1, 7)[3], 0.0);
        assert_eq!(buffer.pixel(1, 8)[3], 1.0); // 'B' 第 0 行 "11110" 的第 1 列有墨

        let mut fallback = Buffer::new(0, 0, 8, 8);
        let fallback_drawn = draw_text(
            &mut fallback,
            "☃",
            0.0,
            0.0,
            1,
            [1.0, 1.0, 1.0, 1.0],
            "left",
            0.0,
        );
        assert_eq!(
            fallback_drawn, 20,
            "含非 ASCII 的字符串走图集路径（实测 20 个亮点）"
        );
        let mut ascii_reference = Buffer::new(0, 0, 8, 8);
        let ascii_drawn = draw_text(
            &mut ascii_reference,
            "?",
            0.0,
            0.0,
            1,
            [1.0, 1.0, 1.0, 1.0],
            "left",
            0.0,
        );
        assert_eq!(ascii_drawn, 9, "ASCII 问号仍应走内置 5x7 路径");
    }

    #[test]
    fn scale_multiplies_size_and_pixel_count_by_four() {
        let font = BitmapFont::builtin();
        assert_eq!(font.measure("A", 1, 0), (5, 7));
        assert_eq!(font.measure("A", 2, 0), (10, 14));

        let mut single = Buffer::new(0, 0, 12, 16);
        let single_drawn = draw_text(
            &mut single,
            "A",
            0.0,
            0.0,
            1,
            [1.0, 1.0, 1.0, 1.0],
            "left",
            0.0,
        );
        let mut double = Buffer::new(0, 0, 12, 16);
        let double_drawn = draw_text(
            &mut double,
            "A",
            0.0,
            0.0,
            2,
            [1.0, 1.0, 1.0, 1.0],
            "left",
            0.0,
        );
        assert_eq!(single_drawn, 18);
        assert_eq!(double_drawn, 72);
        assert_eq!(double_drawn, single_drawn * 4);
        assert_eq!(double.pixel(2, 0)[3], 1.0);
        assert_eq!(double.pixel(0, 0)[3], 0.0);
    }

    #[test]
    fn align_offsets_start_at_expected_columns() {
        let cases = [("left", 0u32), ("center", 8), ("right", 16)];
        for (align, expected) in cases {
            let mut buffer = Buffer::new(0, 0, 24, 8);
            let drawn = draw_text(
                &mut buffer,
                "A",
                0.0,
                0.0,
                1,
                [1.0, 1.0, 1.0, 1.0],
                align,
                21.0,
            );
            assert_eq!(drawn, 18, "{align} 应完整画在缓冲内");
            assert_eq!(
                inked_columns(&buffer),
                (expected..expected + 5).collect::<Vec<_>>()
            );
            if expected > 0 {
                assert_eq!(buffer.pixel(expected - 1, 3)[3], 0.0, "{align}");
            }
            assert_eq!(buffer.pixel(expected, 3)[3], 1.0, "{align} 起始列");
            assert_eq!(buffer.pixel(expected + 4, 3)[3], 1.0, "{align} 结束列");
        }

        let mut buffer = Buffer::new(0, 0, 24, 8);
        draw_text(
            &mut buffer,
            "A",
            0.0,
            0.0,
            1,
            [1.0, 1.0, 1.0, 1.0],
            "right",
            0.0,
        );
        assert_eq!(inked_columns(&buffer), (0..5).collect::<Vec<_>>());

        let mut buffer = Buffer::new(0, 0, 24, 8);
        draw_text(
            &mut buffer,
            "A",
            0.0,
            0.0,
            1,
            [1.0, 1.0, 1.0, 1.0],
            "justify",
            21.0,
        );
        assert_eq!(inked_columns(&buffer), (0..5).collect::<Vec<_>>());

        let mut buffer = Buffer::new(0, 0, 24, 8);
        let x = 2.0;
        draw_text(
            &mut buffer,
            "A",
            x,
            0.0,
            1,
            [1.0, 1.0, 1.0, 1.0],
            "right",
            21.0,
        );
        assert_eq!(inked_columns(&buffer), (18..23).collect::<Vec<_>>());
    }

    #[test]
    fn out_of_bounds_drawing_is_clipped_without_panic() {
        let mut buffer = Buffer::new(0, 0, 8, 8);
        let drawn = draw_text(
            &mut buffer,
            "A",
            -3.0,
            0.0,
            1,
            [1.0, 1.0, 1.0, 1.0],
            "left",
            0.0,
        );
        assert_eq!(drawn, 8, "只剩第 3、4 列的有墨像素：2 + 6");
        assert_eq!(buffer.pixel(0, 0)[3], 1.0);
        assert_eq!(buffer.pixel(1, 0)[3], 0.0);

        let mut tall = Buffer::new(0, 0, 8, 3);
        let partial = draw_text(
            &mut tall,
            "A",
            0.0,
            0.0,
            1,
            [1.0, 1.0, 1.0, 1.0],
            "left",
            0.0,
        );
        assert_eq!(partial, 3 + 2 + 2, "只有前 3 行在缓冲内");
        assert!(partial > 0 && partial < 18);

        let mut outside = Buffer::new(0, 0, 8, 8);
        assert_eq!(
            draw_text(
                &mut outside,
                "A\nB",
                100.0,
                100.0,
                3,
                [1.0, 1.0, 1.0, 1.0],
                "right",
                10.0
            ),
            0
        );
        assert_eq!(
            draw_text(
                &mut outside,
                "",
                -1000.0,
                -1000.0,
                1,
                [1.0, 1.0, 1.0, 1.0],
                "center",
                4.0
            ),
            0
        );
        for x in 0..8 {
            for y in 0..8 {
                assert_eq!(outside.pixel(x, y), [0.0; 4]);
            }
        }
    }

    #[test]
    fn buffer_origin_offsets_document_coordinates() {
        let mut buffer = Buffer::new(10, 20, 8, 8);
        let drawn = draw_text(
            &mut buffer,
            "A",
            10.0,
            20.0,
            1,
            [0.5, 0.25, 0.0, 1.0],
            "left",
            0.0,
        );
        assert_eq!(drawn, 18);
        assert_eq!(buffer.pixel(0, 0), [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(buffer.pixel(1, 0), [0.5, 0.25, 0.0, 1.0]);

        let mut half = Buffer::new(0, 0, 8, 8);
        draw_text(
            &mut half,
            "A",
            0.0,
            0.0,
            1,
            [0.5, 0.5, 0.5, 0.5],
            "left",
            0.0,
        );
        assert_eq!(half.pixel(1, 0), [0.25, 0.25, 0.25, 0.5]);
    }
}
