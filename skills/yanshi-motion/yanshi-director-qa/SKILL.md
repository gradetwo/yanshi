---
name: yanshi-director-qa
description: Automated Director QA gate for Yanshi MCP — diagnostics pre-check (zero layout warnings), 2fps / 8-frame Contact Sheet visual audit, and frame-accurate parity verification before final MP4 delivery.
---
# Yanshi Director QA Protocol

## Mandatory 3-Gate Pre-Export Checklist
1. **Static Layout & Performance Audit (`get_animation_state`)**:
   - Inspect `diagnostics.layout_warnings`: MUST be empty (`[]`) — fix any negative local coordinates, out-of-bounds text, or overlapping text bounding boxes immediately.
   - Review `diagnostics.heavy_tracks` and `diagnostics.performance_grade` to keep unnecessary shutter blur / dynamic rasterization bounded.
2. **Contact Sheet Director Pass (`render_animation_frame`)**:
   - Call `render_animation_frame(contact_sheet: true, samples: 8, cols: 4, thumb_max_w: 360)` and visually inspect the single PNG strip.
   - Verify: (a) Frame 0 is visually strong (never blank); (b) radial spotlights are centered in pixel coordinates; (c) text contrast & mobile legibility hold across every cut; (d) motion blur / trim paths / transitions land on intended beats.
3. **Multi-Target Delivery**:
   - Export final H.264 MP4 (`crf: 17`) and optionally companion `.otio` / JianYing draft JSON when human post-editing is desired.
   - Pass `qa_sheet_path` to `export_animation_video` to get a labelled QA sheet; with `shot_sequence` it covers every shot, including ones loaded from `project_path`.
