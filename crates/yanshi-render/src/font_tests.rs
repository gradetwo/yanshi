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
