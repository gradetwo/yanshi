---
name: yanshi-traditional-cel
description: Produce authentic multi-cut traditional cel-animation films (Studio Ghibli / classic 2D cinema style) with Yanshi MCP `add_animation_track(kind="cel_sheet")` — covering asset design, peg-bar alignment, X-Sheet choreography, independent B-Cel props & secondary characters, foreground BOOK occlusion, studio lighting integration, 35mm film photography, and frame-by-frame visual QA.
---
# Yanshi Traditional Cel Animation Skill

Use this workflow whenever building a hand-drawn 2D cel-animation short film, narrative sequence, or character-acting reel using Yanshi MCP (`kind="cel_sheet"`).

## 1. Real Cinema Asset Standards (Avoid Shortcuts)
- **Dedicated Background (BG) per Cut**: Never fake a whole film by zooming into one static wide shot. Paint or prepare one clean empty BG per camera setup (wide establishing, medium tracking pan, close-medium acting, porch/interior).
- **Separate A-Cel, B-Cel, and BOOK Layers**:
  - **A-Cel (Hero Character)**: Pure `#FFFFFF` (or uniform light paper) background, clean `4x2` grid with generous margins, **no borders, no grid lines, no text, no ground shadows, no background architecture/doors/steps**.
  - **B-Cel (Independent Props & Secondary Characters)**: Never bake moving props (e.g., flying hats, balls, leaves) into character run-cycle cels. Draw a dedicated prop sheet (e.g., `4x4` 16-angle 3D tumble + squash-and-stretch landing) and dedicated sheets for animals/NPCs.
  - **BOOK Layer (Foreground Occlusion)**: Prepare transparent foreground grass/wildflower strips (`fg_book_key_white: true` for white-backed art) or exact architectural masks (doorframes, railings, foreground pillars with `fg_book_tile_x: false`, `fg_book_parallax: 1.0`).
- **Natural Anatomy & Non-Looping Acting**:
  - For athletic runs, explicitly require **both elbows bent ~85°–100° close to the waist** with alternating opposite arm-leg swing.
  - Prefer progressive non-looping sakuga acting sheets (16–24 unique poses per cut) over repeating a tiny loop.
  - For fine turns, steps, or picking up objects, split into small-increment 8-cel sheets (`Part 1` + `Part 2`) so the silhouette evolves cleanly every frame.

## 2. Yanshi MCP `cel_sheet` Production Pipeline
Call `new_document` → `create_animation` → `add_animation_track(kind="cel_sheet")` → `export_animation_video(format="mp4", crf=17)` per cut, then concatenate cuts with `ffmpeg` and optional gentle head/tail fades.

### Key Parameters by Layer
- **Slicing & Matte (`CelSheetSliceConfig`)**:
  - `cols`, `rows`: e.g., `4, 2` (or `4, 4` for 16-cel B-Cel prop master sheets).
  - `white_thresh`: `230`, `max_sat`: `26`, `defringe`: `true`.
  - Yanshi automatically samples the actual outer paper RGB (`bg_rgb`), flood-fills from all 4 borders (protecting shaded white aprons/socks), removes enclosed paper-color gaps (between legs/arms/grass blades) with a 1px anti-aliased expansion, cleans neighbor-cell slivers on **all 4 borders**, and applies mathematical halo decontamination (`C_true = (C_obs - (1-a)*C_bg) / a`).
  - Minimum enclosed hole size and default sliver cleanup scale automatically with cell pixel area `n` (safe from small test sprites up to 4K sheets).
- **Peg-Bar Alignment & Anti-Ice-Skating (`XSheetEntry`)**:
  - Yanshi anchors each cel by its **torso center-of-mass (`pivot_x`)** and **per-row ground baseline (`pivot_y`)**, preserving natural airborne bounce and eliminating arm-extension body jitter.
  - Mark planted acting beats (standing, kneeling, waving) with `"locked": true` and set `"max_glide_hold": 4` so characters never slide like cardboard on ice.
  - Mark push-off stride frames with `"airborne": true` to soften contact shadows automatically.
  - Prefer `"inbetween_frames": 0` with high-density hand-drawn cels when limbs swing fast; reserve `inbetween_frames: 1..3` for subtle small-displacement transitions.
- **Multi-Character & Prop Stack (`prop_*` & `extra_prop_tracks`)**:
  - Use `prop_sheet_path`, `prop_cols`, `prop_rows`, `prop_keyframes`, and `prop_ground_shadow_y` for the primary B-Cel prop.
  - Use `extra_prop_tracks: [{sheet_path, cols, rows, keyframes, ground_shadow_y}, ...]` to layer unlimited secondary characters (dogs, cats, birds, props).
  - All B-Cel tracks automatically lock to `camera.bg_zoom` when `lock_cel_to_zoom: true`.
  - Set `ground_shadow_y: -1.0` for characters walking up/down steps or terrain so colored shadows follow their feet dynamically; set a positive `y` for objects flying above a fixed ground plane or perched on a wall/railing.
- **Multiplane Camera & Foreground BOOK**:
  - `bg_zoom: [start, end]`, `bg_pan_x: [start_px, end_px]`, `zoom_anchor: [x_norm, y_norm]`, `camera_ease: true` (Hermite smoothstep).
  - Static-shot grass BOOK: `fg_book_tile_x: true`, `fg_book_parallax: 1.0`, `fg_book_drift_x: 0.0`, `fg_book_wind_sway_amp: 10..16` (root-anchored sinusoidal sway, no conveyor-belt sliding).
  - Tracking-pan grass BOOK: `fg_book_parallax: 1.8..2.2`.
  - Architectural doorframe BOOK: `fg_book_tile_x: false`, `fg_book_parallax: 1.0` (exact 0px alignment with `bg_zoom`).
- **Studio Background Integration & 35mm Film Look**:
  - `auto_env_tint: true`, `env_tint_strength: 0.10..0.15`.
  - `ink_soften_strength: 0.22..0.28` (warm colored line-art, softens digital black outlines).
  - `bounce_light_rgb` & `bounce_light_strength: 0.14..0.18` (e.g., meadow `[168, 210, 96]`, warm wood porch `[232, 186, 128]`).
  - `shadow_tint_rgb` (neutral default `[38, 42, 52]`; override per scene, e.g., meadow `[28, 58, 36]`, wood porch `[48, 30, 18]`).
  - `ground_grass_feather_px: 8..12` on grassy ground; `0.0` on hard stone/wood steps.
  - `spatial_brightness_x: [x0, b0, x1, b1]` when moving from bright sunlight into eaves/shade (e.g., `[240, 1.02, 740, 0.82]`).
  - `rim_light_strength`, `rim_light_dir_x`, `rim_light_rgb` for doorway/backlight edge glow.
  - `halation_strength: 0.08..0.14`, `film_grain_strength: 0.015..0.018` for unified 35mm Oxberry photography.

## 3. Mandatory Visual QA Checklist Before Delivery
1. **Coordinate Grid Placement**: Overlay a labeled pixel grid (`1280x720`) on every BG before placing perched animals (walls, railings), stairs, or doorways.
2. **Per-Cut 6-Frame Audit Sheets**: Extract 6 key moments per cut (24+ frames total) and inspect visually for:
   - Double-prop overlap during A-Cel → B-Cel handoffs (e.g., hat takeoff).
   - Characters clipping through foreground pots, benches, stools, or railings.
   - Shadow floating or drifting on zoom/steps.
3. **Zoomed Anatomy & Matte Inspection**:
   - Inspect zoomed crops of **start-of-run hands/elbows** (natural bend, zero neighbor-cell slivers).
   - Inspect zoomed crops of **enclosed gaps between legs and arms** (zero unkeyed paper triangles while white clothing remains solid).
4. **Disk & Repo Hygiene**:
   - Delete temporary `/tmp/yanshi_cel_*` frame caches after each cut exports.
   - Keep engine changes generic (no scene-specific hardcoding), run `cargo test -p yanshi-animation --lib cel_pipeline`, and push commits to the working branch.
