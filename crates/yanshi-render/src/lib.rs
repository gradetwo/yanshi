//! # 偃师 Yanshi 渲染计算内核层

#![deny(unsafe_code)]
#![warn(missing_docs)]

/// **★ 「最近一次量化用了哪个后端」的记录点 ✗ ★**（第 323 轮 ✓；**目标第 7 条 ✓）。
pub mod backend_note;
pub use backend_note::{
    begin_render, blob_verified, gpu_disabled, last_backend, mark_blob_verified, render_delta,
    set_gpu_disabled, set_last_backend, set_render_delta, set_verify_micros, verify_micros,
    Backend,
};

pub mod alloc_probe;
/// **位图分块（(b1) 数据层 ✓）** —— 目标第 1 条"懒解码"的地基 ✓。
pub mod bitmap_tiles;
pub mod blend;
pub mod brush;
pub mod buffer;
pub mod buffer_pool;
pub mod color;
pub mod curve;
pub mod dirty;
pub mod dynamics;
pub mod filter;
pub mod font;
pub mod font_atlas;
pub mod geometry;
pub mod half;
pub mod histogram;
pub mod jpeg;
pub mod object;
pub mod paint;
pub mod path;
pub mod png;
pub mod polygon;
pub mod prep_cache;
pub mod prng;
pub mod psd;
pub mod region_block;
pub mod render;
/// **∴ 第 308 轮**放宽为 `pub`**✗ ⇒ **∴ 于是**：**判据**可以直接调**它**当作**CPU 真值**** ✓
pub mod rows;
pub mod selection;
pub mod simd;
pub mod stats;
pub mod svg;
pub mod thumb;
pub mod tile;
pub mod vecbool;
pub mod vector;

pub use blend::{blend_pixel, over, scale_alpha, BlendMode};
pub use brush::{
    draw_stamp, stamp_stroke, stamp_stroke_on, BrushSpec, StrokeGeometry, StrokePoint, Symmetry,
};
pub use buffer::Buffer;
pub use buffer_pool::{BufferLease, BufferPool, BufferPoolStats};
pub use color::{
    background_linear_premul, byte_to_linear, composite_over_background, composite_over_linear,
    composite_over_linear_with, linear_premul_to_u8x4, linear_premul_to_u8x4_with, linear_to_byte,
    linear_to_byte_exact, linear_to_srgb, linear_to_srgb_fast, premultiply, srgb_encode_table,
    srgb_to_linear, u8x4_to_linear_premul, unpremultiply, LinearRgba,
};
pub use dirty::{invalidated_tiles, plan_dirty, plan_dirty_with_log, DirtyKind, DirtySet};
pub use filter::{
    apply_adjustment, apply_filter, black_and_white, box_blur, brightness_contrast, channel_mixer,
    clarity_adjustment, color_balance, color_lut, dehaze, dehaze_adjustment,
    estimate_atmospheric_light, gaussian_blur, gradient_map, invert, levels, saturation,
    selective_color, shadows_highlights, split_toning, texture_adjustment, AdjustmentKind,
    FilterKind, HeightSource, ADJUSTMENT_NAMES, FILTER_NAMES, SELECTIVE_COLOR_RANGES,
};
pub use geometry::{
    dashed_line, ellipse_coverage, point_in_polygon, polygon_coverage, rect_coverage, Coverage,
    DEFAULT_SUPERSAMPLE,
};
pub use half::{f16_bits_to_f32, f32_to_f16_bits, quantize_f16};
pub use histogram::{histogram_rgba8, percentile, summarize, ChannelSummary, Histogram};
pub use jpeg::{apply_orientation, decode_jpeg, exif_orientation, is_jpeg};
pub use object::{layer_bbox, object_bbox, parse_color, parse_object, Primitive, ShapeKind};
pub use png::{
    adler32, encode_png, write_png_file, zlib_compress, zlib_compress_best, zlib_decompress,
};
pub use prng::Prng;
pub use render::{
    coverage_from_shape, is_raw_source_mime, mask_path_coverage, mask_shape_is_path_reference,
    parse_background, raster_mime_supported, render_region_unquantized, shape_coverage,
    shape_outline, tile_from_buffer, RegionRender, RenderOptions, RenderStats, Renderer, JPEG_MIME,
    MAX_EFFECT_PADDING, PNG_MIME, RAW_RGBA_MIME, RAW_SOURCE_MIME,
};

/// RAW 展开挂接点（设计 v3 §9.3）：仅 feature `raw` 开时存在。
#[cfg(feature = "raw")]
pub use render::{
    develop_raw_source, develop_raw_source_preview, develop_raw_source_recorded, probe_raw_source,
};
pub use thumb::{render_thumbnail, Thumb, ThumbKind, ThumbStats, THUMB_BLOCK};
pub use tile::{
    Tile, TileCache, TileCacheStats, TileGrid, TileKey, ALLOWED_TILE_SIZES, DEFAULT_TILE_SIZE,
};

/// **★ 主机侧分段计时（**四段 ✓）✗ ★**（**第 498 轮 ✓）
#[must_use]
pub fn gpu_stage_timing() -> (u64, u64, u64, u64, u64, u32) {
    #[cfg(feature = "gpu")]
    {
        let (up, sub, rb, gpu, calls) = yanshi_gpu::last_stage_timing();
        (up, sub, rb, verify_micros(), gpu, calls)
    }
    #[cfg(not(feature = "gpu"))]
    {
        (0, 0, 0, 0, 0, 0)
    }
}

/// **★ GPU 侧拷贝的时间（**微秒 ✓）✗ ★**（**第 246 轮 ✓；待办 2b ✓）
#[must_use]
pub fn gpu_copy_timing() -> u64 {
    #[cfg(feature = "gpu")]
    {
        yanshi_gpu::last_copy_timing_us()
    }
    #[cfg(not(feature = "gpu"))]
    {
        0
    }
}
pub use crate::backend_note::verified_blobs_len;
pub use yanshi_core::probe;
