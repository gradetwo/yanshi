---
name: yanshi-painterly-animation
description: Zero-bitmap-asset procedural painterly animation for Yanshi MCP — native Ink, Watercolor, Oil, Marker, and Pencil brush strokes animated live via Trim Paths, line boil, and Xuan paper substrate.
---
# Yanshi Painterly Procedural Animation Skill

## Core Technique
- **Quick-start**: `create_animation(preset: "painterly_story", width: 1280, height: 720, fps: 24)`
- **Procedural Brush Primitives**: Use `shape: "brush_stroke"` inside `StaticShapes` with `medium`:
  - `"ink"`: Calligraphy pressure taper + dry-brush 飞白 streaks.
  - `"watercolor"`: Soft translucent wash with wet-edge backrun darkening.
  - `"oil"`: Thick impasto bristle ridges with specular relief.
  - `"marker"`: 35° chisel-tip translucent overlapping strokes.
  - `"pencil"`: Textured graphite grain stipple.
- **Live Brushwork Animation**: Combine `brush_stroke` with `effects.trim_start_frame` / `effects.trim_end_frame` to paint every stroke progressively along exact arc length, plus `boil_px: 1.0–1.5, boil_fps: 6–8` for authentic hand-drawn boiling lines.
- **Substrate**: Enable `paper_lock: "screen_space"` with `paper_grain_strength: 0.18–0.25`.
