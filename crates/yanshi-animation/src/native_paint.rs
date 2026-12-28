//! 纯原生 `yanshi-render` 毛笔 / 水彩 / 油画笔刷离屏画布桥接模块。
//!
//! 无需任何外部位图或第三方生图工具，直接调用偃师引擎自带的 `yanshi_render::Buffer`、
//! `BrushSpec`、`stamp_stroke_on` 与 `gaussian_blur` 生成带真实笔触纹理、宣纸晕染
//! 和厚涂肌理的分层图层，并直接转为 `TrackKind::BitmapRgba` 接入动画时间轴合成。

use std::path::Path;

use yanshi_render::brush::{BrushSpec, StrokeGeometry, StrokePoint, Symmetry};
use yanshi_render::color::{linear_premul_to_u8x4, srgb_to_linear, u8x4_to_linear_premul};
use yanshi_render::filter::gaussian_blur;
use yanshi_render::png::encode_png;
use yanshi_render::{stamp_stroke_on, Buffer};

use crate::keyframe::{AnimTrack, Transform2D};
use crate::timeline::{BlendMode, Track, TrackKind};

/// 离屏原生笔刷画布（直接基于 `yanshi-render` 线性预乘 HDR `Buffer`）。
pub struct NativePaintCanvas {
    pub width: u32,
    pub height: u32,
    buffer: Buffer,
}

impl NativePaintCanvas {
    /// 创建透明离屏画布。
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            buffer: Buffer::new(0, 0, width, height),
        }
    }

    /// 用垂直渐变填充画布底色（常用于宣纸/天空/水雾底图）。
    pub fn fill_vertical_gradient(&mut self, top_rgba: [u8; 4], bottom_rgba: [u8; 4]) -> &mut Self {
        let h_denom = (self.height.saturating_sub(1)).max(1) as f32;
        for y in 0..self.height {
            let t = y as f32 / h_denom;
            let px = [
                (top_rgba[0] as f32 + (bottom_rgba[0] as f32 - top_rgba[0] as f32) * t).round().clamp(0.0, 255.0) as u8,
                (top_rgba[1] as f32 + (bottom_rgba[1] as f32 - top_rgba[1] as f32) * t).round().clamp(0.0, 255.0) as u8,
                (top_rgba[2] as f32 + (bottom_rgba[2] as f32 - top_rgba[2] as f32) * t).round().clamp(0.0, 255.0) as u8,
                (top_rgba[3] as f32 + (bottom_rgba[3] as f32 - top_rgba[3] as f32) * t).round().clamp(0.0, 255.0) as u8,
            ];
            let lin = u8x4_to_linear_premul(px);
            for x in 0..self.width {
                self.buffer.set_pixel(x, y, lin);
            }
        }
        self
    }

    /// 在画布上叠加柔和的径向光晕/月晕/水雾（源覆盖混合）。
    pub fn paint_radial_glow(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        color: [u8; 4],
    ) -> &mut Self {
        if radius <= 0.5 || color[3] == 0 {
            return self;
        }
        let x0 = ((cx - radius).floor().max(0.0)) as u32;
        let x1 = ((cx + radius).ceil().min(self.width as f32)) as u32;
        let y0 = ((cy - radius).floor().max(0.0)) as u32;
        let y1 = ((cy + radius).ceil().min(self.height as f32)) as u32;
        let lr = srgb_to_linear(color[0] as f32 / 255.0);
        let lg = srgb_to_linear(color[1] as f32 / 255.0);
        let lb = srgb_to_linear(color[2] as f32 / 255.0);
        let max_a = color[3] as f32 / 255.0;
        let inv_r = 1.0 / radius;

        for y in y0..y1 {
            let dy = (y as f32 + 0.5 - cy) * inv_r;
            for x in x0..x1 {
                let dx = (x as f32 + 0.5 - cx) * inv_r;
                let d2 = dx * dx + dy * dy;
                if d2 >= 1.0 {
                    continue;
                }
                let falloff = (1.0 - d2).powf(2.2);
                let a = max_a * falloff;
                let src = [lr * a, lg * a, lb * a, a];
                self.buffer.blend(x, y, src);
            }
        }
        self
    }

    /// 用原生毛笔（焦墨/浓墨/枯笔）沿 `[x, y, pressure]` 路径绘制笔触。
    pub fn paint_ink_stroke(
        &mut self,
        points: &[[f32; 3]],
        color: [u8; 3],
        size: f32,
        opacity: f32,
        hardness: f32,
        seed: u64,
    ) -> &mut Self {
        self.stamp_native_brush(
            points,
            color,
            size,
            opacity,
            0.92,
            hardness.clamp(0.15, 0.95),
            0.08,
            0.4,
            seed,
        )
    }

    /// 用原生水彩/宣纸泼墨笔刷绘制柔和晕染笔触（低硬度 + 低流量 + 适度抖动）。
    pub fn paint_watercolor_wash(
        &mut self,
        points: &[[f32; 3]],
        color: [u8; 3],
        size: f32,
        opacity: f32,
        seed: u64,
    ) -> &mut Self {
        self.stamp_native_brush(points, color, size, opacity, 0.35, 0.10, 0.14, 4.5, seed)
    }

    /// 用原生油画厚涂笔刷绘制带肌理的笔触。
    pub fn paint_oil_stroke(
        &mut self,
        points: &[[f32; 3]],
        color: [u8; 3],
        size: f32,
        opacity: f32,
        seed: u64,
    ) -> &mut Self {
        self.stamp_native_brush(points, color, size, opacity, 0.85, 0.72, 0.07, 1.8, seed)
    }

    #[allow(clippy::too_many_arguments)]
    fn stamp_native_brush(
        &mut self,
        points: &[[f32; 3]],
        color: [u8; 3],
        size: f32,
        opacity: f32,
        flow: f32,
        hardness: f32,
        spacing: f32,
        jitter_px: f32,
        seed: u64,
    ) -> &mut Self {
        if points.len() < 2 {
            return self;
        }
        let geom = StrokeGeometry {
            points: points
                .iter()
                .map(|p| StrokePoint {
                    x: p[0] as f64,
                    y: p[1] as f64,
                    pressure: p[2].clamp(0.05, 1.0) as f64,
                })
                .collect(),
            smooth: true,
        };
        let lr = srgb_to_linear(color[0] as f32 / 255.0);
        let lg = srgb_to_linear(color[1] as f32 / 255.0);
        let lb = srgb_to_linear(color[2] as f32 / 255.0);
        let mut spec = BrushSpec::default();
        spec.color = [lr, lg, lb, 1.0];
        spec.size = size.max(1.0) as f64;
        spec.opacity = opacity.clamp(0.01, 1.0) as f64;
        spec.flow = flow.clamp(0.05, 1.0) as f64;
        spec.hardness = hardness.clamp(0.05, 1.0) as f64;
        spec.spacing = spacing.clamp(0.03, 1.0) as f64;
        spec.jitter = jitter_px.max(0.0) as f64;
        spec.pressure_size = true;
        spec.min_size_ratio = 0.18;
        spec.seed = seed;
        spec.symmetry = Symmetry::None;
        stamp_stroke_on(&mut self.buffer, &spec, &geom, (self.width, self.height));
        self
    }

    /// 对当前原生画布执行原生高斯模糊（适合远景空气透视或水彩湿边晕散）。
    pub fn blur(&mut self, sigma: f32) -> &mut Self {
        if sigma > 0.25 {
            gaussian_blur(&mut self.buffer, sigma);
        }
        self
    }

    /// 导出为 sRGB RGBA8 字节数组。
    #[must_use]
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut out = vec![0u8; (self.width as usize) * (self.height as usize) * 4];
        for y in 0..self.height {
            for x in 0..self.width {
                let px = linear_premul_to_u8x4(self.buffer.pixel(x, y));
                let idx = ((y * self.width + x) * 4) as usize;
                out[idx..idx + 4].copy_from_slice(&px);
            }
        }
        out
    }

    /// 将当前原生画布保存为 PNG 文件（供时间轴 `TrackKind::BitmapRgba` 或外部检视复用）。
    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let p = path.as_ref();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create_dir_all: {e}"))?;
        }
        let rgba = self.to_rgba8();
        let png_bytes = encode_png(self.width, self.height, &rgba)
            .ok_or_else(|| "encode_png failed for NativePaintCanvas".to_string())?;
        std::fs::write(p, png_bytes).map_err(|e| format!("write png {}: {e}", p.display()))
    }

    /// 一键将原生笔刷画布物化为磁盘 PNG 并构造对应 `TrackKind::BitmapRgba` 轨道。
    pub fn to_bitmap_track(
        &self,
        id: impl Into<String>,
        z_index: i32,
        png_path: impl AsRef<Path>,
        blend_mode: BlendMode,
        opacity: f32,
    ) -> Result<Track, String> {
        let p = png_path.as_ref();
        self.save_png(p)?;
        let id_s = id.into();
        Ok(Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            blend_mode,
            transform: AnimTrack::constant(Transform2D {
                opacity: opacity.clamp(0.0, 1.0),
                ..Default::default()
            }),
            content: TrackKind::BitmapRgba {
                width: self.width,
                height: self.height,
                rgba_b64: String::new(),
                file_path: Some(p.to_string_lossy().into_owned()),
                source_layer_id: None,
            },
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_paint_canvas_stamps_ink_and_watercolor_strokes() {
        let mut canvas = NativePaintCanvas::new(160, 120);
        canvas
            .fill_vertical_gradient([245, 240, 228, 255], [228, 220, 204, 255])
            .paint_watercolor_wash(
                &[[20.0, 90.0, 0.7], [80.0, 50.0, 1.0], [140.0, 82.0, 0.6]],
                [68, 92, 108],
                28.0,
                0.45,
                11,
            )
            .paint_ink_stroke(
                &[[30.0, 95.0, 0.4], [80.0, 42.0, 0.95], [130.0, 76.0, 0.3]],
                [24, 28, 34],
                10.0,
                0.92,
                0.7,
                22,
            )
            .blur(0.8);
        let rgba = canvas.to_rgba8();
        assert_eq!(rgba.len(), 160 * 120 * 4);
        let corner_luma = rgba[0] as u32 + rgba[1] as u32 + rgba[2] as u32;
        let center_idx = ((60 * 160 + 80) * 4) as usize;
        let center_luma =
            rgba[center_idx] as u32 + rgba[center_idx + 1] as u32 + rgba[center_idx + 2] as u32;
        assert!(
            center_luma < corner_luma,
            "expected native brush strokes to darken canvas center ({center_luma} vs {corner_luma})"
        );
    }
}
