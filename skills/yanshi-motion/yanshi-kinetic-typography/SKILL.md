---
name: yanshi-kinetic-typography
description: Kinetic typography craft for Yanshi MCP — baseline-clipped reveals (clip_slide_up, word_clip_slide_up, line_clip_slide_up), text on a path, OKLCH luminous fills, and Apple Keynote typographic rhythm.
---
# Yanshi Kinetic Typography Skill

## Core Rules
1. **Prefer Baseline-Clipped Reveals over Raw Opacity Fades**:
   - Use `stagger_mode: "clip_slide_up"` for hero headlines, `"word_clip_slide_up"` for punchy multi-word mottos, and `"line_clip_slide_up"` for stacked lyric/spec cards.
   - Keep `stagger_delay_frames` between `0.7` and `1.4` for character reveals, and `2.5–4.0` for word reveals at 24fps.
2. **Text on a Path**:
   - Supply `path_points: [[x0, y0], ...]` to `add_animation_track(kind: "text")` for arched badges, circular orbital labels, or organic wave titles.
3. **Typography as Alpha Matte (`text_as_mask`)**:
   - Set the headline text track `visible: false`, then bind `matte_track_id` on an underlying `linear_oklch` / `radial_oklch` gradient or animated video track.
4. **Hierarchy & Safe Areas**:
   - Maintain a 3:1 size ratio between hero display type (`64–120px` at 720p) and micro-captions (`20–26px` with `letter_spacing: 3.0–5.0`).
   - Run `get_animation_state` and verify `diagnostics.layout_warnings` is empty before export.
