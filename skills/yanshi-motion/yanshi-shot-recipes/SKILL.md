---
name: yanshi-shot-recipes
description: Composable pro shot recipe library for Yanshi MCP (inspired by video-shotcraft & Remotion) — text_as_mask, kinetic_word_tunnel, axis_rescale_chart, bento_grid_zoom, cinema transitions, and data-driven variable batching.
---
# Yanshi Shot Recipes Skill

## Built-In Recipes & Presets
- **Quick-start full reel**: `create_animation(preset: "shot_recipes", width: 1280, height: 720, fps: 24)`
- **Composable Shot Primitives**:
  1. `text_as_mask`: Giant display text matte + `linear_oklch` gradient + `perceptual_scale: true` pull-back.
  2. `kinetic_word_tunnel`: `word_clip_slide_up` hero + curved `path_points` orbital label + `light_sweep`.
  3. `axis_rescale_chart`: Spring-rising data bars + `trim_start_frame`/`trim_end_frame` glowing trend line + `pop_scale` metric callout.
  4. `bento_grid_zoom`: Staggered rounded-rect cards with `perceptual_scale: true` + `spring_snappy` + soft drop shadow.
- **Cinema Cut Transitions & Non-Shortening Overlays**:
  - `blur_slide` (directional whip), `zoom_blur` (radial pulse), `film_burn` (warm light leak), `glow_dissolve`, `flash_cut` (paparazzi cut-point overlay).
- **Data-Driven Batching**:
  - Put `{{brand}}`, `{{metric}}`, `{{headline}}` tokens in text tracks and supply `variables: { ... }` in project JSON to batch-render A/B variants deterministically.
- **NLE Handoff**:
  - Export editable timelines via `export_animation_video(format: "otio")` (OpenTimelineIO) or `format: "jianying"` (JianYing Pro draft). OTIO clips link to their source video, image, image-sequence and audio files; procedurally drawn tracks are marked as generator clips.
