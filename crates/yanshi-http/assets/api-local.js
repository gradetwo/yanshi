
export // **★ 声明必须与**实现分支数**一致 ✗ ★**（第 72 轮 ✓；**判据抓到的 ✓）：
const LOCAL_IMPLEMENTED = 193;

let lastFold = null;
let __activeReqToken = "";

const __loaders = {
  wasm: () => import("/wasm/yanshi_wasm.js"),
  brushLocal: () => import("/brush-local.js"),
};
export function __setLocalApiLoadersForTest(loaders) {
  Object.assign(__loaders, loaders || {});
}

let __wasmInitMod = null;
let __wasmInitPromise = null;
export async function ensureWasmInit(mod) {
  if (!mod || typeof mod.default !== "function") return mod;
  if (__wasmInitPromise && __wasmInitMod === mod) return __wasmInitPromise;
  __wasmInitMod = mod;
  __wasmInitPromise = mod.default();
  __wasmInitPromise.catch(() => {
    if (__wasmInitMod === mod) { __wasmInitMod = null; __wasmInitPromise = null; }
  });
  return __wasmInitPromise;
}

const p2StateWindowCache = new WeakMap();
function p2StateWindow(rows) {
  if (!Array.isArray(rows) || rows.length === 0) return rows || [];
  const memo = p2StateWindowCache.get(rows);
  if (memo) return memo;
  const seqOf = new Map();
  for (const r of rows) {
    const id = r && r.atom && r.atom.id;
    if (typeof id === "string" && typeof r.seq === "number") seqOf.set(id, r.seq);
  }
  const headUpto = (upto) => {
    for (let i = rows.length - 1; i >= 0; i--) {
      const r = rows[i];
      if (!r || typeof r.seq !== "number" || r.seq > upto) continue;
      if (r.atom && r.atom.kind === "declare_head") return r;
    }
    return null;
  };
  const baseSeqOf = (headRow) => {
    const base = (headRow.atom.payload && headRow.atom.payload.base) || {};
    if (base.type === "checkpoint") {
      if (typeof base.id !== "string" || !base.id) return null;
      const ckpt = p2FindCheckpointAtom(rows, base.id, headRow.seq);
      if (!ckpt) return null;
      const anchor = (ckpt.atom.payload || {}).anchor_seq;
      return (typeof anchor === "number" && Number.isInteger(anchor) && anchor >= 0) ? anchor : ckpt.seq;
    }
    const s = seqOf.get(base.id); // atom / declare_head ⇒ 该原子的 seq ✓（`HeadBase::Atom` ✓）
    return typeof s === "number" ? s : null;
  };
  let tailUpto = rows[rows.length - 1].seq;
  const ranges = []; // [from, to] ⇒ 可见区间 (from, to] ✓
  let head = headUpto(tailUpto);
  while (head) {
    const base = baseSeqOf(head);
    if (typeof base !== "number" || base >= head.seq) break;
    ranges.push([head.seq, tailUpto]);
    tailUpto = base;
    head = headUpto(tailUpto);
  }
  if (ranges.length === 0) {
    p2StateWindowCache.set(rows, rows);
    return rows;
  }
  const visible = rows.filter((r) => {
    if (typeof r.seq !== "number") return false;
    if (r.seq <= tailUpto) return true;
    for (const range of ranges) if (r.seq > range[0] && r.seq <= range[1]) return true;
    return false;
  });
  p2StateWindowCache.set(rows, visible);
  return visible;
}
function p2EvalOriginSeq(rows) {
  let origin = 0;
  for (const r of rows || []) {
    const a = (r && r.atom) || {};
    if (a.kind === "declare_head" && typeof r.seq === "number" && r.seq > origin) origin = r.seq;
  }
  return origin;
}
function p2FindCheckpointAtom(rows, checkpointId, upto) {
  const limit = typeof upto === "number" ? upto : Infinity;
  for (let i = (rows || []).length - 1; i >= 0; i--) {
    const r = rows[i];
    const a = (r && r.atom) || {};
    if (typeof r.seq !== "number" || r.seq > limit) continue;
    if (a.kind !== "checkpoint" && a.kind !== "create_checkpoint") continue;
    const pl = a.payload || {};
    const key = typeof pl.checkpoint_id === "string" ? pl.checkpoint_id : ("ckpt_" + a.id);
    if (key === checkpointId) return r;
  }
  return null;
}
export function p1LayerOrder(rows) {
  rows = p2StateWindow(rows); // **`declare_head` 跳变之后的图层状态 ✗**（见 `p2StateWindow` ✓）
  const layers = new Map();
  const order = [];
  const PROP_KEYS = ["name", "visible", "opacity", "blend_mode",
                     "locked", "alpha_lock", "clipping_mask", "mask_id",
                     "z_index", "parent_id", "type"];
  for (const r of rows || []) {
    const a = (r && r.atom) || {};
    const pl = (a && a.payload) || {};
    if (a.kind === "create_document") {
      if (!layers.has("layer_default")) {
        layers.set("layer_default", {
          layer_id: "layer_default", name: "图层 1", metadata: null,
          type: "raster", kind: "raster", parent_id: null, z_index: -1,
          visible: true, opacity: 1, blend_mode: "normal", locked: false,
          alpha_lock: false, clipping_mask: false, mask_id: null, objects: 0,
        });
        order.unshift("layer_default");
      }
      continue;
    }
    if (a.kind === "create_layer") {
      const id = (typeof pl.layer_id === "string" && pl.layer_id) ||
                 (typeof a.layer_id === "string" && a.layer_id);
      if (typeof id !== "string" || !id || layers.has(id)) continue;
      const zRaw = Number(pl.z_index);
      const zDefault = order.reduce((mx, lid) => {
        const l = layers.get(lid);
        return l && Number.isFinite(l.z_index) ? Math.max(mx, l.z_index + 1) : mx;
      }, 0);
      const type = typeof pl.type === "string" && pl.type ? pl.type : "raster";
      layers.set(id, {
        layer_id: id, name: pl.name ?? a.name ?? id,
        metadata: pl.metadata ?? null,
        type, kind: type,
        parent_id: typeof pl.parent_id === "string" ? pl.parent_id : null,
        z_index: Number.isFinite(zRaw) ? zRaw : zDefault,
        visible: true, opacity: 1, blend_mode: "normal", locked: false,
        alpha_lock: false, clipping_mask: false, mask_id: null, objects: 0,
      });
      order.push(id);
    } else if (a.kind === "tombstone" && typeof pl.layer_id === "string" && !pl.object_id) {
      layers.delete(pl.layer_id);
      const i = order.indexOf(pl.layer_id);
      if (i >= 0) order.splice(i, 1);
    } else if (a.kind === "reorder_layers") {
      const ord = Array.isArray(pl.order) ? pl.order : null;
      if (!ord) continue;
      const alive = new Set(layers.keys());
      const ok = ord.length === alive.size &&
                 ord.every((id) => typeof id === "string" && alive.has(id)) &&
                 new Set(ord).size === ord.length;
      if (ok) {
        ord.forEach((id, i) => {
          const layer = layers.get(id);
          if (layer) layer.z_index = i;
        });
      }
    } else if (a.kind === "set_property" && typeof pl.layer_id === "string" &&
               typeof pl.key === "string" && PROP_KEYS.indexOf(pl.key) >= 0) {
      const layer = layers.get(pl.layer_id);
      if (layer) {
        if (pl.key === "type") { layer.type = pl.value; layer.kind = pl.value; }
        else layer[pl.key] = pl.value;
      }
    }
  }
  order.sort((a, b) => {
    const la = layers.get(a), lb = layers.get(b);
    const za = la && Number.isFinite(la.z_index) ? la.z_index : 0;
    const zb = lb && Number.isFinite(lb.z_index) ? lb.z_index : 0;
    if (za !== zb) return za - zb;
    return a < b ? -1 : (a > b ? 1 : 0);
  });
  return { layers, order };
}

export function p1PreviewPoints(size) {
  const length = Math.min(160, Math.max(64, size * 5));
  const margin = size + 8;
  const amp = Math.min(24, Math.max(4, size * 0.6));
  const y = margin + amp;
  return [
    [margin, y, 0.35],
    [margin + length * 0.34, y - amp * 2, 0.9],
    [margin + length * 0.67, y + amp * 2, 0.5],
    [margin + length, y, 0.35],
  ];
}

const __crcTable = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    t[n] = c >>> 0;
  }
  return t;
})();
function __crc32(bytes) {
  let c = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) c = __crcTable[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
async function __deflate(bytes) {
  const cs = new CompressionStream("deflate");
  const chunks = [];
  const pump = (async () => {
    const r = cs.readable.getReader();
    for (;;) {
      const { done, value } = await r.read();
      if (done) break;
      chunks.push(value);
    }
  })();
  const w = cs.writable.getWriter();
  await w.write(bytes);
  await w.close();
  await pump;
  const out = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
  let o = 0;
  for (const c of chunks) { out.set(c, o); o += c.length; }
  return out;
}
export async function encodePngRgba(w, h, rgba) {
  const px = rgba instanceof Uint8Array ? rgba : Uint8Array.from(rgba);
  if (px.length !== w * h * 4) throw new Error("像素字节数与宽高不符");
  const stride = w * 4;
  const raw = new Uint8Array((stride + 1) * h);
  for (let y = 0; y < h; y++) {
    raw[y * (stride + 1)] = 0; // **逐行 filter=0（None）✓**
    raw.set(px.subarray(y * stride, (y + 1) * stride), y * (stride + 1) + 1);
  }
  const idat = await __deflate(raw);
  const concat2 = (a, b) => { const o = new Uint8Array(a.length + b.length); o.set(a, 0); o.set(b, a.length); return o; };
  const chunk = (type, data) => {
    const td = new TextEncoder().encode(type);
    const out = new Uint8Array(12 + data.length);
    const dv = new DataView(out.buffer);
    dv.setUint32(0, data.length);
    out.set(td, 4); out.set(data, 8);
    dv.setUint32(8 + data.length, __crc32(concat2(td, data)));
    return out;
  };
  const ihdr = new Uint8Array(13);
  const dv = new DataView(ihdr.buffer);
  dv.setUint32(0, w); dv.setUint32(4, h);
  ihdr[8] = 8; ihdr[9] = 6; // **8bit ＋ truecolor+alpha ✓**
  const sig = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]);
  const parts = [sig, chunk("IHDR", ihdr), chunk("IDAT", idat), chunk("IEND", new Uint8Array(0))];
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let o = 0;
  for (const p of parts) { out.set(p, o); o += p.length; }
  return out;
}
export async function encodePngL8(w, h, gray) {
  const px = gray instanceof Uint8Array ? gray : Uint8Array.from(gray);
  if (px.length !== w * h) throw new Error("像素字节数与宽高不符");
  const raw = new Uint8Array((w + 1) * h);
  for (let y = 0; y < h; y++) {
    raw[y * (w + 1)] = 0; // **逐行 filter=0（None）✓**
    raw.set(px.subarray(y * w, (y + 1) * w), y * (w + 1) + 1);
  }
  const idat = await __deflate(raw);
  const concat2 = (a, b) => { const o = new Uint8Array(a.length + b.length); o.set(a, 0); o.set(b, a.length); return o; };
  const chunk = (type, data) => {
    const td = new TextEncoder().encode(type);
    const out = new Uint8Array(12 + data.length);
    const dv = new DataView(out.buffer);
    dv.setUint32(0, data.length);
    out.set(td, 4); out.set(data, 8);
    dv.setUint32(8 + data.length, __crc32(concat2(td, data)));
    return out;
  };
  const ihdr = new Uint8Array(13);
  const dv = new DataView(ihdr.buffer);
  dv.setUint32(0, w); dv.setUint32(4, h);
  ihdr[8] = 8; ihdr[9] = 0; // **8bit ＋ grayscale（color_type=0）✓**（`png.rs:134 ihdr(.., 0)` ✓）
  const sig = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]);
  const parts = [sig, chunk("IHDR", ihdr), chunk("IDAT", idat), chunk("IEND", new Uint8Array(0))];
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let o = 0;
  for (const p of parts) { out.set(p, o); o += p.length; }
  return out;
}

const p2Fr = Math.fround;
function p2RemEuclid(x, y) {
  const r = p2Fr(x % y);
  return r < 0 ? p2Fr(r + p2Fr(Math.abs(y))) : r;
}
function p2Smoothstep01(t) {
  const x = Math.min(1, Math.max(0, t));
  return p2Fr(p2Fr(x * x) * p2Fr(3 - p2Fr(2 * x)));
}
function p2SrgbLuma(r, g, b) {
  const m1 = p2Fr(p2Fr(0.2126) * r);
  const m2 = p2Fr(p2Fr(0.7152) * g);
  const m3 = p2Fr(p2Fr(0.0722) * b);
  return p2Fr(p2Fr(p2Fr(m1 + m2) + m3) / 255);
}
function p2LuminanceWindow(luma, low, high, smoothness) {
  const s = Math.min(Math.max(smoothness, 0), p2Fr(p2Fr(high - low) / 2));
  if (s <= 0) return luma >= low && luma <= high ? 1 : 0;
  const up = p2Smoothstep01(p2Fr(p2Fr(luma - p2Fr(low - s)) / p2Fr(2 * s)));
  const down = p2Fr(1 - p2Smoothstep01(p2Fr(p2Fr(luma - p2Fr(high - s)) / p2Fr(2 * s))));
  return Math.min(1, Math.max(0, p2Fr(up * down)));
}
function p2RgbHueSat(r, g, b) {
  const rr = p2Fr(r / 255), gg = p2Fr(g / 255), bb = p2Fr(b / 255);
  const max = Math.max(rr, Math.max(gg, bb));
  const min = Math.min(rr, Math.min(gg, bb));
  const delta = p2Fr(max - min);
  const sat = max <= 0 ? 0 : p2Fr(delta / max);
  if (delta <= 0) return [0, 0];
  const EPS = 1.1920928955078125e-7; // f32::EPSILON ✓
  let hue;
  if (Math.abs(p2Fr(max - rr)) < EPS) {
    hue = p2Fr(60 * p2RemEuclid(p2Fr(p2Fr(gg - bb) / delta), 6));
  } else if (Math.abs(p2Fr(max - gg)) < EPS) {
    hue = p2Fr(60 * p2Fr(p2Fr(p2Fr(bb - rr) / delta) + 2));
  } else {
    hue = p2Fr(60 * p2Fr(p2Fr(p2Fr(rr - gg) / delta) + 4));
  }
  return [p2RemEuclid(hue, 360), sat];
}
function p2HueWindow(hue, sat, center, width, smoothness) {
  if (sat < p2Fr(0.1)) return 0;
  let d = Math.abs(p2Fr(hue - center));
  if (d > 180) d = p2Fr(360 - d);
  const half = p2Fr(width / 2);
  const inner = p2Fr(half * p2Fr(1 - Math.min(1, Math.max(0, smoothness))));
  if (d <= inner) return 1;
  if (d >= half) return 0;
  return p2Fr(1 - p2Smoothstep01(p2Fr(p2Fr(d - inner) / p2Fr(half - inner))));
}
function p2RoundHalfAway(x) {
  const t = Math.trunc(x);
  return Math.abs(x) - Math.abs(t) >= 0.5 ? t + (x < 0 ? -1 : 1) : t;
}
function p2BakeRangeGrid(rgba, width, height, range, invert) {
  const grid = new Uint8Array(width * height);
  for (let index = 0; index < width * height; index++) {
    const p = index * 4;
    const a = rgba[p + 3];
    if (a === 0) continue;
    let coverage;
    if (range.kind === "color") {
      const [h, s] = p2RgbHueSat(rgba[p], rgba[p + 1], rgba[p + 2]);
      coverage = p2HueWindow(h, s, range.hue, range.width, range.smoothness);
    } else {
      coverage = p2LuminanceWindow(p2SrgbLuma(rgba[p], rgba[p + 1], rgba[p + 2]),
                                   range.low, range.high, range.smoothness);
    }
    const value = invert ? p2Fr(1 - coverage) : coverage;
    grid[index] = Math.min(255, Math.max(0, p2RoundHalfAway(p2Fr(value * 255))));
  }
  return grid;
}
function p2F32Text(x) {
  const f = p2Fr(x);
  for (let p = 1; p <= 17; p++) {
    const s = f.toPrecision(p);
    if (p2Fr(Number(s)) === f) return p2RustNum(Number(s));
  }
  return p2RustNum(f);
}
const P2_TOOL_SPECS = {
// <gen:tool-specs>
  abort_changeset: [1, []],
  accept_suggestion: [1, [["suggestion_id","s",1]]],
  accept_suggestions: [1, [["suggestion_ids","a",1]]],
  add_adjustment: [1, [["layer_id","s",1],["adjustment_type","s",1],["params","o",0],["opacity","n",0],["z_index","i",0],["name","s",0],["object_id","s",0]]],
  add_filter: [1, [["layer_id","s",1],["filter_name","s",1],["params","o",0],["opacity","n",0],["z_index","i",0],["name","s",0],["object_id","s",0]]],
  add_to_group: [1, [["group_id","s",1],["object_id","s",1]]],
  advance_drying: [1, [["layer_id","s",0],["all_layers","b",0],["seconds","n",0],["blot_strength","n",0]]],
  analyze_ink_structure: [0, [["doc_id","s",0],["layer_id","s",0],["path","s",0],["region","x",0]]],
  analyze_region: [0, [["region","x",1],["compare_with_reference","b",0]]],
  apply_adjustments: [1, [["adjustments","a",1],["layer_id","s",0]]],
  apply_alum: [1, [["layer_id","s",1],["points","a",0],["region","o",0],["size","n",0],["radius","n",0],["strength","n",0],["paper_type","s",0]]],
  apply_curve_preset: [0, [["brush","s",1],["shape","s",1],["target","s",0]]],
  apply_preset: [1, [["preset_id","s",1],["layer_id","s",1],["strength","n",0],["knobs","o",0],["include_correction","b",0]]],
  apply_stash: [1, [["stash_id","s",1]]],
  auto_retouch: [1, [["layer_id","s",0],["strength","n",0],["groups","a",0],["dry_run","b",0],["force","b",0]]],
  bake_document: [1, [["allow_rasterize_editable","b",0],["allow_clip_off_canvas","b",0],["flatten_mask","b",0]]],
  bake_layer: [1, [["layer_id","s",1],["allow_rasterize_editable","b",0],["allow_clip_off_canvas","b",0],["flatten_mask","b",0]]],
  batch: [1, [["calls","a",1],["preview_every_n_strokes","n",0],["preview_interval_ms","n",0],["preview","b",0],["message","s",0],["silent","b",0],["slim_receipt","b",0],["wait_for_render","b",0],["validate_only","b",0],["atomic","b",0]]],
  begin_changeset: [0, []],
  begin_transaction: [0, []],
  blob_gc: [1, [["dry_run","b",0],["confirm","b",0],["ttl_days","n",0],["demote","b",0]]],
  brush_preview: [0, [["brush","s",1],["size","n",0],["color","x",0],["points","a",0],["color_to","x",0],["color_space","s",0],["smooth","b",0],["opacity","n",0],["hardness","n",0],["background","x",0],["read_canvas","b",0],["brush_params","o",0],["include_image","b",0],["output_path","s",0],["return_image","b",0],["max_px","n",0],["ink_tone","s",0],["ink_load","o",0],["wet_ink","x",0],["paper_type","s",0],["bristle_split","x",0],["calligraphy","s",0],["ink_type","s",0]]],
  brush_stroke: [1, [["brush_params","o",0],["hand_tremor","n",0],["speed_ink","n",0],["color_breath","n",0],["paint_push","n",0],["pressure_shape","n",0],["stroke_taper","n",0],["dry_brush","n",0],["edge_soft","n",0],["tilt_shade","n",0],["scatter_texture","n",0],["edge","s",0],["pressure_shape","n",0],["path_guide","o",0],["stroke_taper","n",0],["preview","b",0],["wait_for_render","b",0],["sensors","o",0],["layer_id","s",1],["symmetry","s",0],["anchor_mode","s",0],["grid_spacing","n",0],["humanize","b",0],["pressure_curve","s",0],["dwell","n",0],["tremor","n",0],["tremor_seed","i",0],["glaze","b",0],["glaze_passes","i",0],["brush","s",1],["points","a",1],["size","n",0],["color","x",0],["color_mixing","s",0],["color_to","x",0],["color_space","s",0],["opacity","n",0],["hardness","n",0],["smooth","b",0],["object_id","s",0],["style","s",0],["clip_to_selection","s",0],["label","s",0],["group_id","s",0],["override_mode","s",0],["protect_highlights","n",0],["protect_highlights_scope","s",0],["min_dab_guarantee","b",0],["depletion","n",0],["pickup_color","x",0],["canvas_tooth_map","x",0],["ink_load","o",0],["color_gradient","o",0],["ink_tone","s",0],["wet_ink","x",0],["paper_type","s",0],["po_mo","s",0],["dry_wetness","b",0],["bristle_split","x",0],["calligraphy","s",0],["ink_dip","x",0],["ink_type","s",0],["water_brush","b",0],["turn_accent","b",0],["dab_profile","s",0],["widths","a",0],["stroke_accum_mode","s",0],["blend_mode","s",0],["corner_pivot_flare","n",0],["bristle_physics","b",0],["use_reservoir","b",0],["brush_slot","s",0],["pigment_type","s",0],["medium_channel","s",0],["alum_strength","n",0],["entry_style","s",0],["exit_style","s",0],["tip_taper_ratio","n",0],["entry_taper_ratio","n",0],["lift_fade_length","n",0],["exit_feather_spread","n",0],["ink_curve","a",0],["luma_curve","a",0],["wet_repulsion","n",0],["splay_boost","n",0],["advection_mode","s",0],["crisp_tip_edge","n",0],["nib_aspect_ratio","n",0],["preserve_stroke_width","b",0],["nib_angle_deg","n",0],["wet_overlap_ceiling","n",0],["spline_tension","n",0],["corner_angle_deg","n",0],["entry_angle_deg","n",0],["corner_style","s",0],["paper_bite","n",0],["speed_dynamics","n",0],["zhuang_ku_phase","x",0],["column_rhythm","o",0],["depletion_scale","n",0],["reservoir_capacity","n",0],["couple_layers","a",0],["couple_alum_layers","a",0],["couple_wetness_layers","a",0],["centrifugal_splay","n",0],["gravity_tilt","o",0],["nib_orientation","s",0],["nib_offset_deg","n",0],["symmetric_wash","b",0],["cun_ca","x",0],["aged_warmth","n",0],["max_active_fluid_tiles","i",0],["edge_mode","s",0],["stroke_carryover","b",0],["micro_reverse_hook","b",0],["qiansi_connect","b",0],["speed_curve","x",0],["side_ink_gradient","n",0],["side_ink_min_ratio","n",0],["tip_side","s",0],["dry_edge_crispness","n",0],["ink_floor_luma","n",0],["longitudinal_ink_gradient","x",0],["water_backrun_strength","n",0],["pomo_diffusion_radius_px","n",0],["pomo_feather_softness","n",0],["split_onset_t","n",0],["split_cluster_variance","n",0],["bristle_split_channel_depth","n",0],["split_channel_depth","n",0],["split_transition_width","n",0],["split_fan_spread","n",0],["backrun_rim_strength","n",0],["backrun_rim_width_px","n",0],["side_edge_asymmetry","n",0],["water_dilutes","x",0],["spectral_engine","b",0],["leash_cfg","o",0],["canvas_width_mm","n",0],["sim_mode","s",0],["three_tone_dip","o",0]]],
  calibrate: [1, [["size","n",0],["points","x",0],["tolerance","n",0],["layer_id","s",0],["cleanup","b",0]]],
  cancel_job: [0, [["job_id","s",1]]],
  cancel_operation: [0, [["doc_id","s",0]]],
  checkpoint: [1, [["name","s",0],["message","s",0]]],
  chinese_mount: [1, [["mode","s",0],["format","s",0],["border_color","x",0],["border_width","n",0],["grid_style","s",0],["columns","i",0],["line_alpha","n",0],["layer_id","s",0],["preview","b",0],["wait_for_render","b",0]]],
  clear_reference: [0, []],
  clone_stamp: [1, [["layer_id","s",1],["points","a",1],["source_offset","a",1],["size","n",0],["hardness","n",0],["opacity","n",0],["object_id","s",0],["z_index","i",0]]],
  collect_diagnostics: [0, [["path","s",0],["include_thumbnail","b",0],["max_bytes","i",0]]],
  collect_garbage: [0, [["confirm","b",0],["ttl_seconds","i",0]]],
  combine_shapes: [1, [["object_ids","a",1],["mode","s",0],["result_id","s",0],["simplify","n",0],["layer_id","s",0],["color","x",0],["engine","s",0],["tolerance","n",0]]],
  comment: [1, [["text","s",1],["target_atom","s",0],["object_id","s",0]]],
  commit_batch: [1, [["attempt_ids","x",0],["attempt_id","s",0]]],
  commit_changeset: [0, []],
  commit_stroke: [1, [["attempt_id","s",1]]],
  commit_transaction: [0, []],
  convert_to_path: [1, [["object_id","s",1],["path_id","s",0]]],
  convert_to_shape: [1, [["object_id","s",1],["shape_id","s",0]]],
  create_annotation: [0, [["type","s",1],["intent","s",1],["target","o",1],["content","s",0],["suggestion_id","s",0]]],
  create_group: [1, [["group_id","s",1],["layer_id","s",1],["members","a",0]]],
  create_instance: [1, [["instance_id","s",1],["layer_id","s",1],["master_id","s",1],["local_transform","o",0]]],
  create_layer: [1, [["layer_id","s",0],["name","s",0],["type","s",0],["kind","s",0],["parent_id","s",0],["z_index","i",0],["if_exists","s",0],["metadata","o",0],["fill_with_background","b",0],["init_color","x",0],["paper_type","s",0],["paper_substrate","s",0],["seed","i",0],["patina_strength","n",0]]],
  create_mask: [1, [["mask_id","s",1],["shape","o",0],["feather","n",0],["invert","b",0],["mode","s",0],["linked_layer","s",0],["from_selection","s",0]]],
  create_range_mask: [1, [["mask_id","s",1],["layer_id","s",1],["range","s",0],["low","n",0],["high","n",0],["hue","n",0],["hue_width","n",0],["smoothness","n",0],["invert","b",0]]],
  create_selection: [1, [["selection_id","s",1],["shape","o",0],["feather","n",0],["invert","b",0],["mode","s",0],["linked_layer","s",0],["from_mask","s",0]]],
  crop_canvas: [1, [["region","x",1]]],
  declare_head: [1, [["base_type","s",1],["base_id","s",1],["reason","s",0]]],
  delete_anchor: [1, [["name","s",1]]],
  delete_annotation: [0, [["annotation_id","s",1]]],
  delete_document: [1, [["document_id","s",1]]],
  delete_layer: [1, [["layer_id","s",1]]],
  delete_mask: [1, [["mask_id","s",1]]],
  delete_object: [1, [["object_id","s",1]]],
  delete_selection: [1, [["selection_id","s",1]]],
  describe_canvas: [0, []],
  detach_instance: [1, [["instance_id","s",1],["object_id","s",0]]],
  dip_ink: [1, [["brush_slot","s",0],["water_load","n",0],["belly_ink","n",0],["tip_ink","n",0],["tip_color","x",0],["belly_color","x",0],["pigment_type","s",0],["wipe_excess","n",0],["reshape_tip","b",0]]],
  discard_stash: [1, [["stash_id","s",1]]],
  discard_stroke: [0, [["attempt_id","s",1]]],
  dodge_burn_setup: [1, [["layer_id","s",1],["mode","s",0],["dodge_mid","n",0],["burn_mid","n",0],["name","s",0]]],
  draw_shape: [1, [["label","s",0],["group_id","s",0],["layer_id","s",1],["data","o",1],["object_id","s",0]]],
  draw_stroke: [1, [["label","s",0],["group_id","s",0],["layer_id","s",1],["data","o",1],["object_id","s",0]]],
  draw_text: [1, [["label","s",0],["group_id","s",0],["layer_id","s",1],["data","o",1],["object_id","s",0],["direction","s",0]]],
  duplicate_layer: [1, [["layer_id","s",1],["new_layer_id","s",0],["name","s",0]]],
  edit_path: [1, [["object_id","s",1],["op","s",1],["subpath","i",1],["node","i",0],["segment","i",0],["t","n",0],["side","s",0],["to","x",0]]],
  erase: [1, [["label","s",0],["group_id","s",0],["layer_id","s",1],["data","o",1],["object_id","s",0]]],
  estimate_dehaze: [0, []],
  evaluate_stroke_candidates: [0, [["reference_image_path","s",1],["region","o",0],["layer_id","s",0],["candidates","a",1],["highlight_weight","n",0],["edge_weight","n",0],["stroke_count_penalty","n",0],["paper_type","s",0],["base_strokes","a",0],["reject_fragment_patches","b",0],["min_stroke_length_px","n",0],["allow_dots","b",0]]],
  explain_tool: [0, [["name","s",0],["tool","s",0]]],
  export_book_pngs: [0, [["doc_ids","x",1],["dir","s",1]]],
  export_png: [0, [["path","s",1],["region","x",0],["lod","i",0],["width","i",0],["height","i",0],["max_edge","i",0],["filter","s",0],["deterministic","b",0],["layer_id","s",0],["format","s",0],["quality","i",0],["return_image","b",0],["max_px","n",0]]],
  export_project: [0, [["path","s",0],["doc_id","s",0],["include_bitmaps","b",0],["blob_bundle_mode","s",0]]],
  export_psd_layers: [0, [["filename","s",0],["output_path","s",0]]],
  export_replay_package: [0, [["path","s",1],["from_atom","n",0],["to_atom","n",0],["keyframe_interval","n",0],["min_keyframe_steps","n",0],["area_threshold_ratio","n",0],["verify_pixel_exact","b",0]]],
  export_svg: [0, [["path","s",1],["validate","b",0],["flatten_opacity","b",0]]],
  export_timelapse: [0, [["path","s",1],["doc_id","s",0],["fps","i",0],["frame_every","i",0],["duration_sec","n",0],["width","i",0],["crf","i",0],["max_frames","i",0],["async","b",0],["timeline_segments","a",0],["easing","s",0],["hold_end_sec","n",0],["resume_from_frame","i",0],["show_cursor","b",0],["cursor_style","s",0],["resume","s",0],["streaming","b",0],["progress_file","s",0],["live_wet_bloom","b",0],["bloom_substeps_per_frame","i",0],["drying_tail_sec","n",0],["human_rhythm","b",0],["substroke_progression","b",0],["substroke_px_per_frame","n",0],["substroke_min_frames","i",0],["substroke_max_frames","i",0],["substroke_speed_curve","s",0],["cursor_travel_frames","i",0],["target_duration_sec","n",0]]],
  create_animation: [0, [["doc_id","s",0],["preset","s",0],["title","s",0],["width","i",0],["height","i",0],["fps","i",0],["total_frames","i",0],["background_rgba","x",0],["paper_lock","s",0],["paper_grain_strength","n",0],["project_json","x",0],["import_doc_layers","b",0],["auto_parallax","b",0],["skip_empty_layers","b",0],["skip_background_layer","b",0],["project_path","s",0],["post_process","x",0],["tracks","a",0],["camera_keyframes","a",0],["transitions","a",0]]],
  add_animation_track: [0, [["doc_id","s",0],["track_id","s",1],["name","s",0],["kind","s",0],["parent_id","s",0],["from_layer_id","s",0],["from_canvas","b",0],["z_index","i",0],["depth","n",0],["parallax_factor","n",0],["blend_mode","s",0],["exposure","x",0],["transform","x",0],["visible","b",0],["shapes","a",0],["cels","a",0],["loop_mode","s",0],["morph_keyframes","a",0],["closed","b",0],["rig","x",0],["seed","i",0],["paper_kind","s",0],["live_wet_bloom","b",0],["bloom_substeps_per_frame","i",0],["advection_px_per_frame","a",0],["strokes","a",0],["in_frame","i",0],["out_frame","i",0],["motion_path","x",0],["reveal_mask","x",0],["remove","b",0],["effects","x",0],["text","s",0],["x","n",0],["y","n",0],["font_size","n",0],["font_family","s",0],["font_path","s",0],["color","x",0],["stroke_color","x",0],["stroke_width","n",0],["align","s",0],["vertical","b",0],["letter_spacing","n",0],["line_height","n",0],["typewriter","b",0],["typewriter_start_frame","i",0],["typewriter_chars_per_sec","n",0],["particle_kind","s",0],["count","i",0],["secondary_color","x",0],["min_size","n",0],["max_size","n",0],["speed_px_per_sec","n",0],["drift_x","n",0],["drift_y","n",0],["region","a",0],["keyframes","a",0],["preserve_keyframes","b",0],["oscillate","x",0],["gradient_kind","s",0],["angle_deg","n",0],["center_x","n",0],["center_y","n",0],["radius","n",0],["stops","a",0],["image_path","s",0],["crop_rect","a",0],["dst_rect","a",0],["remove_bg","x",0],["matte_track_id","s",0],["matte_inverted","b",0],["max_width","n",0],["stagger_mode","s",0],["stagger_start_frame","i",0],["stagger_delay_frames","n",0]]],
  set_animation_keyframe: [0, [["doc_id","s",0],["target","s",0],["frame","n",0],["keyframes","a",0],["clear","b",0],["easing","x",0],["transform","x",0],["tx","n",0],["ty","n",0],["sx","n",0],["sy","n",0],["rot_deg","n",0],["skew_x_deg","n",0],["skew_y_deg","n",0],["reveal_progress","n",0],["pivot_x","n",0],["pivot_y","n",0],["opacity","n",0],["x","n",0],["y","n",0],["zoom","n",0],["rotation_deg","n",0],["focus_depth","n",0],["dof_strength","n",0]]],
  add_animation_ink_stroke: [0, [["doc_id","s",0],["track_id","s",1],["points","a",0],["strokes","a",0],["start_frame","i",0],["draw_frames","i",0],["size_px","n",0],["brush_name","s",0],["pigment_type","s",0],["tip_rgb","x",0],["belly_rgb","x",0],["tip_ink","n",0],["belly_ink","n",0],["water","n",0],["evolve_steps","i",0]]],
  get_animation_state: [0, [["doc_id","s",0],["include_json","b",0],["save_path","s",0]]],
  render_animation_frame: [0, [["doc_id","s",0],["frame","i",0],["onion_skin","b",0],["output_path","s",0],["path","s",0],["want_image","b",0],["contact_sheet","b",0],["samples","i",0],["cols","i",0],["thumb_max_w","i",0]]],
  export_animation_video: [0, [["path","s",0],["output_path","s",0],["doc_id","s",0],["format","s",0],["scale","n",0],["crf","i",0],["onion_skin","b",0],["motion_blur_samples","i",0],["shutter_angle_deg","n",0],["start_frame","i",0],["end_frame","i",0]]],
  extend_canvas: [1, [["margins","o",1]]],
  fill: [1, [["label","s",0],["group_id","s",0],["layer_id","s",1],["data","o",1],["object_id","s",0]]],
  fill_region: [1, [["layer_id","s",1],["shape","o",1],["feather","n",0],["color","x",0],["opacity","n",0],["texture","x",0]]],
  find_atom: [0, [["kind","s",0],["actor","s",0],["object_id","s",0],["layer_id","s",0],["since_seq","i",0],["limit","i",0]]],
  fit_background_field: [1, [["layer_id","s",1],["mask","o",1],["degree","n",0],["sample_stride","n",0],["margin","n",0],["object_id","s",0]]],
  fit_delta_strokes: [0, [["prev_image","s",1],["target_image","s",1],["roi_bbox","a",0],["layer_id","s",0],["stroke_budget","i",0],["max_shift_px","i",0],["max_angle_deg","n",0],["max_scale_delta","n",0],["prev_edge_tolerance_px","i",0],["delta_threshold","n",0],["min_stroke_length_px","n",0],["curve_samples","i",0],["output_in_prev_frame","b",0]]],
  fit_xieyi_region_strokes: [0, [["reference_image","s",1],["roi_bbox","a",0],["stroke_budget","i",0],["preserve_corners","b",0],["min_stroke_length_px","n",0],["ink_threshold","n",0],["layer_id","s",0],["tone_tiers","a",0],["protect_negative_space","b",0],["separate_thin_bones","b",0]]],
  flip_canvas: [1, [["direction","s",1],["anchor","o",0],["anchor_name","s",0]]],
  frequency_separation: [1, [["layer_id","s",1],["radius","n",0],["name","s",0]]],
  get_ancestors: [0, [["object_id","s",1]]],
  get_anchors: [0, []],
  get_annotation: [0, [["annotation_id","s",1]]],
  get_atom: [0, [["atom_id","s",1]]],
  get_bake_status: [0, [["layer_id","s",0]]],
  get_brush_dynamics: [0, [["brush","s",1],["format","s",0]]],
  get_brush_settings: [0, [["brush","s",1]]],
  get_changesets: [0, [["limit","i",0]]],
  get_checkpoints: [0, []],
  get_dependency_graph: [0, [["object_id","s",1]]],
  get_descendants: [0, [["object_id","s",1]]],
  get_diff: [0, [["from_seq","i",1],["to_seq","i",0],["limit","i",0]]],
  get_document: [0, [["preview_size","x",0]]],
  get_histogram: [0, [["layer_id","s",0],["region","x",0]]],
  get_inflight: [0, [["doc_id","s",0]]],
  get_job: [0, [["job_id","s",1]]],
  get_log: [0, [["since_seq","i",0],["limit","i",0],["kind","s",0],["actor","s",0],["order","s",0]]],
  get_object: [0, [["object_id","s",1],["include_history","b",0]]],
  get_object_history: [0, [["object_id","s",1]]],
  get_path: [0, [["object_id","s",1]]],
  get_preferences: [0, [["keys","a",0]]],
  get_preset: [0, [["preset_id","s",1]]],
  get_render_status: [0, [["atom_id","s",1]]],
  get_resolved_state: [0, [["object_id","s",1]]],
  get_state: [0, [["include_objects","b",0],["include_hidden","b",0],["preview_size","x",0]]],
  get_stroke_log: [0, [["limit","n",0],["offset","n",0],["since_seq","n",0],["group_id","s",0],["layer_id","s",0],["object_id","s",0],["order","s",0]]],
  get_undo_status: [0, []],
  gradient_blend: [1, [["layer_id","s",1],["from","x",1],["to","o",1],["brush","s",1],["size","n",1],["steps","n",0],["smooth","b",0]]],
  gradient_fill: [1, [["layer_id","s",1],["from","o",1],["to","o",1],["kind","s",0],["angle","n",0],["center","o",0],["radius","n",0],["region","x",0],["object_id","s",0]]],
  hatch_region: [1, [["layer_id","s",1],["brush","s",1],["polygon","a",0],["region","x",0],["angle_deg","n",0],["cross_angle_deg","n",0],["spacing","n",0],["size","n",0],["color","x",0],["opacity","n",0],["pressure","n",0],["jitter","n",0],["wrist_arc","n",0],["depletion","n",0],["canvas_tooth_map","x",0],["brush_params","o",0],["max_strokes","i",0],["seed","i",0],["group_id","s",0],["label","s",0],["wait_for_render","b",0],["cunfa","s",0],["ink_load","o",0],["ink_tone","s",0],["wet_ink","x",0],["paper_type","s",0],["po_mo","s",0],["bristle_split","x",0]]],
  heal_stamp: [1, [["layer_id","s",1],["points","a",1],["source_offset","a",1],["size","n",0],["hardness","n",0],["opacity","n",0],["object_id","s",0],["z_index","i",0]]],
  import_asset: [0, [["kind","s",1],["name","s",1],["path","s",0],["blob","o",0],["overwrite","b",0],["data_base64","s",0]]],
  import_image: [1, [["layer_id","s",1],["bitmap","o",0],["region","x",0],["path","s",0],["width","n",0],["height","n",0],["x","n",0],["y","n",0],["object_id","s",0],["medium","o",0],["text_provenance","o",0]]],
  import_project: [1, [["path","s",1],["doc_id","s",0],["missing_blob_policy","s",0]]],
  import_psd: [1, [["layer_id","s",1],["blob_hash","s",1],["object_id","s",0]]],
  import_psd_layers: [1, [["blob_hash","s",1],["name_prefix","s",0]]],
  ink_wash_patch: [1, [["layer_id","s",1],["polygon","a",1],["holes","a",0],["flow_axis_deg","n",0],["color","x",0],["ink_type","s",0],["pigment_type","s",0],["opacity","n",0],["ink_gradient","o",0],["wet_ink","o",0],["water","n",0],["paper_type","s",0],["blend_mode","s",0],["wet_overlap_ceiling","n",0],["gravity_tilt","o",0],["couple_layers","a",0],["couple_alum_layers","a",0],["couple_wetness_layers","a",0],["object_id","s",0],["preview","b",0],["aged_warmth","n",0],["max_active_fluid_tiles","i",0],["wait_for_render","b",0]]],
  inspect_region: [0, [["doc_id","s",0],["layer_id","s",0],["bbox","x",0],["region","x",0]]],
  inspect_replay_package: [0, [["path","s",1],["at_atom","n",0],["rect","x",0],["include_png","b",0],["max_dim_px","n",0]]],
  issue_token: [1, [["actor","s",1],["role","s",0]]],
  layout_calligraphy_sheet: [0, [["canvas_w","n",0],["canvas_h","n",0],["columns_text","a",1],["style","s",0],["margin","n",0],["seed","i",0],["format","s",0],["colophon_text","s",0],["enable_grouping","b",0],["include_timelapse","b",0],["timelapse_duration_ms","i",0]]],
  link_to_master: [1, [["instance_id","s",1],["master_id","s",1]]],
  liquify_pinch: [1, [["layer_id","s",1],["points","a",1],["size","n",0],["strength","n",0],["object_id","s",0],["z_index","i",0]]],
  liquify_push: [1, [["layer_id","s",1],["points","a",1],["direction","a",1],["size","n",0],["strength","n",0],["object_id","s",0],["z_index","i",0]]],
  liquify_twirl: [1, [["layer_id","s",1],["points","a",1],["size","n",0],["strength","n",0],["object_id","s",0],["z_index","i",0]]],
  list_annotations: [0, [["status","s",0],["actor","s",0],["intent","s",0],["object_id","s",0],["suggestion_id","s",0]]],
  list_assets: [0, [["kind","s",1],["tag","s",0]]],
  list_atoms: [0, [["limit","i",0],["offset","i",0],["label","s",0],["layer_id","s",0],["brush","s",0],["since_seq","i",0],["group_id","s",0],["bbox","x",0],["thumb_size","i",0],["want_thumb","b",0],["include_non_stroke","b",0]]],
  list_attempts: [0, [["limit","i",0],["label","s",0],["status","s",0]]],
  list_brushes: [0, [["filter","s",0],["medium","s",0],["limit","i",0],["offset","i",0]]],
  list_comments: [0, [["limit","i",0],["since_seq","i",0],["actor","s",0],["object_id","s",0]]],
  list_documents: [0, []],
  list_effects: [0, [["layer_id","s",0]]],
  list_engine_capabilities: [0, []],
  list_fonts: [0, []],
  list_layers: [0, []],
  list_objects: [0, [["layer_id","s",0],["type","s",0],["include_hidden","b",0]]],
  list_palette_colors: [0, [["palette","s",1],["limit","i",0]]],
  list_presets: [0, [["tag","s",0],["subject","s",0],["status","s",0]]],
  list_selections: [0, []],
  list_stashes: [0, []],
  list_suggestions: [0, [["status","s",0],["since_seq","i",0],["limit","i",0],["offset","i",0]]],
  list_textures: [0, []],
  list_tokens: [0, []],
  locate_dirty_atoms: [0, [["rect","x",1],["from_atom","n",0],["to_atom","n",0],["compare_atom","n",0],["tolerance","n",0]]],
  lock_layer: [1, [["layer_id","s",1]]],
  medium_stroke: [1, [["layer_id","s",1],["medium","s",1],["points","a",1],["size","n",0],["color","x",0],["color_to","x",0],["color_space","s",0],["color_mixing","s",0],["smooth","b",0],["symmetry","s",0],["load","n",0],["wetness","n",0],["texture","n",0],["clip_to_selection","s",0],["object_id","s",0]]],
  memory_status: [0, []],
  move_object: [1, [["object_id","s",1],["delta","o",0],["transform","o",0]]],
  new_document: [1, [["doc_id","s",0],["width","i",0],["height","i",0],["background","o",0],["mode","s",0]]],
  observe_dirty: [0, [["since_atom","n",0],["max_steps","n",0],["context_pad_px","n",0],["merge_recent","b",0],["max_dim_px","n",0],["max_payload_bytes","n",0]]],
  observe_region: [0, [["rect","x",1],["at_atom","n",0],["max_dim_px","n",0],["max_payload_bytes","n",0]]],
  paint_mask: [1, [["mask_id","s",1],["points","a",1],["mode","s",0],["mask_value","n",0],["size","n",0],["softness","n",0],["opacity","n",0],["flow","n",0],["humanize","b",0],["preset","s",0]]],
  patch: [1, [["layer_id","s",1],["source_region","o",1],["target","a",1],["opacity","n",0],["object_id","s",0],["z_index","i",0]]],
  path_edit: [1, [["op","s",1],["object_id","s",1],["other_id","s",0],["at","i",0],["right_id","s",0],["shape_id","s",0],["path_id","s",0],["mode","s",0],["result_id","s",0]]],
  plan_calligraphy_strokes: [0, [["text","s",0],["script","s",0],["master","s",0],["practice_mode","s",0],["material_override","o",0],["canvas_w","n",0],["canvas_h","n",0],["layout_mode","s",0],["format","s",0],["char_size_px","n",0],["origin_x","n",0],["origin_y","n",0],["include_airborne","b",0],["sample_step_px","n",0],["seed","i",0],["list_masters","b",0],["compare_strokes","a",0],["colophon_text","s",0],["colophon_script","s",0],["enable_inter_char_qiansi","b",0],["blend_masters","a",0],["dna_override","o",0],["style_reference_image_path","s",0],["style_reference_text","s",0],["style_reference_layout","s",0],["extract_from_samples","a",0],["column_spacing_px","n",0],["row_spacing_px","n",0],["target_box","a",0],["enable_intra_char_qiansi","b",0],["dip_every_n_chars","i",0],["reference_layer_id","s",0],["reference_bbox","a",0],["script_variant","s",0]]],
  plan_rock_cun: [0, [["layer_id","s",0],["bbox","a",0],["style","s",0],["density","n",0],["scale","n",0],["ink_color","s",0],["seed","i",0]]],
  plan_wash_strokes: [0, [["polygon","a",0],["bbox","a",0],["layer_id","s",0],["ink_color","s",0],["ink_profile","s",0],["axis_deg","n",0],["water_load","n",0],["brush_size_px","n",0],["seed","i",0]]],
  plan_xieyi_strokes: [0, [["subject","s",1],["layer_id","s",0],["bbox","a",0],["style","s",0],["density","n",0],["scale","n",0],["ink_color","s",0],["seed","i",0],["head_pos","a",0],["spine_curve","n",0],["ink_tone_tier","s",0]]],
  preview_canvas: [0, [["doc_id","s",0],["width","i",0],["include_image","b",0],["output_path","s",0]]],
  preview_preset: [0, [["preset_id","s",1],["strength","n",0],["knobs","o",0],["include_correction","b",0],["layer_id","s",0],["render","o",0]]],
  preview_suggestion: [0, [["suggestion_id","s",0],["patch","a",0]]],
  put_blob: [0, [["path","s",0],["data_base64","s",0],["mime_type","s",0]]],
  query_wetness_window: [0, [["layer_id","s",1],["region","o",0],["couple_layers","a",0]]],
  reapply: [1, [["atom_id","s",1]]],
  rebackground: [1, [["color","o",1]]],
  recover_baked_blobs: [1, [["layer_id","s",0],["up_to_seq","n",0],["target_seq","n",0],["on_hash_mismatch","s",0]]],
  redo_last: [1, [["count","i",0]]],
  reject_annotation: [0, [["annotation_id","s",1]]],
  reject_suggestion: [1, [["suggestion_id","s",1],["reason","s",0]]],
  reject_suggestions: [1, [["suggestion_ids","a",1],["reason","s",0]]],
  release_document: [1, [["document_id","s",1]]],
  remove_from_group: [1, [["group_id","s",1],["object_id","s",1]]],
  render_region: [0, [["region","x",1],["raw","b",0],["output_path","s",0],["show_coords","b",0],["include_image","b",0],["max_px","n",0],["layer_id","s",0],["active_layer","s",0],["return_image","b",0]]],
  reopen_document: [1, [["document_id","s",1]]],
  reorder_layers: [1, [["order","a",1]]],
  reorder_objects: [1, [["layer_id","s",1],["order","a",1]]],
  replace_object_data: [1, [["object_id","s",1],["data","o",1],["type","s",0]]],
  replay_jsonl: [1, [["path","s",1],["silent","b",0],["wait_for_render","b",0],["stop_on_error","b",0],["flush_every","i",0],["compact_intermediate","b",0],["progress_file","s",0],["max_lines","i",0],["max_seconds","i",0]]],
  resample: [1, [["object_id","s",1],["width","i",0],["height","i",0],["scale","n",0],["filter","s",0]]],
  resize_canvas_bounds: [1, [["width","i",1],["height","i",1]]],
  resolve_annotation: [0, [["annotation_id","s",1],["atom_id","s",0]]],
  resolve_conflict: [1, [["resolution","s",1],["conflict_layer_id","s",0],["formal_layer_id","s",0],["opponent_atom_id","s",0]]],
  restore_checkpoint: [1, [["checkpoint_id","s",1]]],
  restore_object: [1, [["object_id","s",1]]],
  revert: [1, [["atom_id","s",1]]],
  revert_atoms: [1, [["atom_ids","x",1]]],
  revert_changeset: [1, [["changeset_id","s",1]]],
  revert_group: [1, [["group_id","s",1]]],
  revert_to: [1, [["atom_id","s",1]]],
  revert_to_seq: [1, [["seq","i",1]]],
  revoke_token: [1, [["token","s",0],["token_id","s",0]]],
  rotate_canvas: [1, [["degrees","n",1],["anchor","o",0],["anchor_name","s",0]]],
  sample_color: [0, [["x","n",1],["y","n",1]]],
  sample_colors: [0, [["points","a",1]]],
  save_palette: [0, [["name","s",1],["colors","a",1]]],
  scale_canvas: [1, [["scale","n",0],["scale_x","n",0],["scale_y","n",0],["non_uniform","b",0],["anchor","o",0],["anchor_name","s",0]]],
  scatter_strokes: [1, [["layer_id","s",1],["seed","n",1],["area","o",1],["palette","a",1],["count","n",0],["brush","s",1],["size_range","a",0],["opacity_range","a",0],["direction","s",0],["clip_to_selection","s",0],["ink_mode","s",0],["ink_tone","s",0],["wet_ink","x",0]]],
  select_opaque_pixels: [1, [["layer_id","s",1],["selection_id","s",0],["min_alpha","n",0],["binarize","b",0],["close_pinholes","b",0],["mode","s",0],["feather","n",0]]],
  set_anchor: [1, [["name","s",1],["x","n",1],["y","n",1],["note","s",0]]],
  set_brush_curve: [0, [["brush","s",1],["setting","s",1],["input","s",1],["points","a",1]]],
  set_brush_dynamics: [0, [["brush","s",1],["curve","o",1]]],
  set_brush_setting: [0, [["brush","s",1],["setting","s",1],["value","n",1]]],
  set_group_transform: [1, [["group_id","s",1],["delta","o",1]]],
  set_layer_blend: [1, [["layer_id","s",1],["mode","s",1]]],
  set_preferences: [1, [["values","o",1]]],
  set_property: [1, [["key","s",1],["value","x",0],["object_id","s",0],["layer_id","s",0]]],
  set_reference: [0, [["blob_hash","s",1],["opacity","n",0],["position","o",0]]],
  smart_blend: [1, [["shape","o",1],["color_a","a",1],["color_b","a",1],["blend_direction","n",0],["direction_guides","a",0],["direction_from","s",0],["brush","s",0],["size","n",0],["layer_id","s",1],["wait_for_render","b",0],["clip_to_selection","s",0],["return_image","b",0],["max_px","n",0]]],
  smart_edge_soften: [1, [["edge_path","a",0],["path_guide","o",0],["shape","o",0],["soften_width","n",0],["soften_strength","n",0],["max_steps","i",0],["soften_direction","s",0],["color","a",0],["brush","s",0],["size","n",0],["layer_id","s",1],["wait_for_render","b",0],["clip_to_selection","s",0],["return_image","b",0],["max_px","n",0]]],
  smart_erase_shape: [1, [["layer_id","s",1],["shape","o",1],["invert","b",0],["feather","n",0],["opacity","n",0],["size","n",0],["return_image","b",0],["max_px","n",0]]],
  smart_fill: [1, [["shape","o",1],["fill_direction","n",0],["direction_guides","a",0],["direction_from","s",0],["clip_to_shape","b",0],["direction_jitter","n",0],["color","a",1],["brush","s",0],["size","n",0],["mode","s",0],["layer_id","s",1],["wait_for_render","b",0],["clip_to_selection","s",0],["return_image","b",0],["max_px","n",0]]],
  smart_glaze: [1, [["shape","o",1],["color","a",1],["layers","n",0],["target_opacity","n",0],["layer_opacity","n",0],["brush","s",0],["size","n",0],["fill_direction","n",0],["direction_jitter","n",0],["direction_rotate","n",0],["layer_id","s",1],["wait_for_render","b",0],["clip_to_selection","s",0],["return_image","b",0],["max_px","n",0]]],
  smart_hatch_follow: [1, [["guides","a",1],["width","n",0],["shape","o",0],["density","n",0],["size","n",0],["color","a",1],["brush","s",0],["layer_id","s",1],["wait_for_render","b",0],["clip_to_selection","s",0],["return_image","b",0],["max_px","n",0]]],
  smart_sample: [1, [["ref","s",1],["shape","o",1],["ref_bbox","a",0],["samples","n",0],["texture_type","s",0],["density","n",0],["size","n",0],["brush","s",0],["layer_id","s",1],["wait_for_render","b",0],["clip_to_selection","s",0],["return_image","b",0],["max_px","n",0]]],
  smart_select: [1, [["selection_id","s",0],["seed","a",0],["seeds","a",0],["tolerance","n",0],["contiguous","b",0],["refine_edges","b",0],["layer_id","s",0],["mode","s",0],["feather","n",0],["preview","b",0],["return_image","b",0],["max_px","n",0]]],
  smart_texture: [1, [["shape","o",1],["texture_type","s",1],["direction_guides","a",0],["direction_from","s",0],["density","n",0],["neutral","b",0],["size","n",0],["color","a",0],["brush","s",0],["layer_id","s",1],["wait_for_render","b",0],["clip_to_selection","s",0],["return_image","b",0],["max_px","n",0]]],
  smudge: [1, [["layer_id","s",1],["points","a",1],["size","n",0],["smudge_length","n",0],["deposit","n",0],["hardness","n",0],["opacity","n",0],["object_id","s",0],["z_index","i",0]]],
  stamp_seal: [1, [["layer_id","s",1],["text","s",1],["x","n",0],["y","n",0],["size","n",0],["style","s",0],["shape","s",0],["color","x",0],["carve_wear","n",0],["oil_bleed","n",0],["companion_text","s",0],["opaque_cinnabar","b",0],["seed","i",0],["preview","b",0],["wait_for_render","b",0]]],
  stroke_heatmap: [0, [["region","x",1],["cell_size","n",0]]],
  stroke_path: [1, [["label","s",0],["group_id","s",0],["layer_id","s",1],["path_object_id","s",0],["subpaths","a",0],["d","s",0],["brush","s",1],["size","n",0],["color","x",0],["brush_params","o",0],["pressure_profile","s",0],["pressure_max","n",0],["ramp_ratio","n",0],["virtual_speed","n",0],["preview","b",0],["wait_for_render","b",0],["opacity","n",0],["clip_to_selection","s",0]]],
  submit_offline: [1, [["atoms","a",1]]],
  suggest: [1, [["patch","a",1],["annotation_id","s",0],["summary","s",0],["priority","i",0]]],
  swatch_brush_strokes: [0, [["brushes","a",1],["brush_params","o",0],["preview_size","s",0],["colors","a",0],["paths","a",0],["size","n",0],["background","x",0],["read_canvas","b",0],["opacity","n",0],["hardness","n",0],["color_to","x",0],["smooth","b",0],["include_image","b",0],["output_path","s",0],["return_image","b",0],["max_px","n",0],["ink_tone","s",0],["ink_load","o",0],["wet_ink","x",0],["paper_type","s",0],["bristle_split","x",0],["calligraphy","s",0],["ink_type","s",0]]],
  texture_background: [1, [["texture","s",1],["mode","s",0],["region","x",0],["layer_id","s",0],["object_id","s",0]]],
  toned_ground: [1, [["color","o",1],["strength","n",0],["seed","n",0]]],
  transform_object: [1, [["object_id","s",1],["rotate","o",0],["scale","o",0],["translate","o",0],["anchor","o",0],["compose","b",0],["allow_non_uniform_scale","b",0]]],
  transform_selection: [1, [["selection_id","s",1],["translate","a",0],["scale","a",0],["rotate_deg","n",0],["pivot","a",0]]],
  try_batch: [0, [["layer_id","s",1],["strokes","x",1],["label","s",0]]],
  try_stroke: [0, [["layer_id","s",0],["brush","s",0],["points","x",0],["size","n",0],["color","x",0],["color_space","s",0],["opacity","n",0],["hardness","n",0],["sensors","x",0],["want_image","b",0],["output_path","s",0],["margin","i",0],["label","s",0],["based_on","s",0]]],
  undo_last: [1, [["count","i",0]]],
  unlock_layer: [1, [["layer_id","s",1]]],
  update_adjustment: [1, [["object_id","s",1],["params","o",1],["opacity","n",0]]],
  update_annotation: [0, [["annotation_id","s",1],["content","s",0],["intent","s",0],["status","s",0]]],
  update_filter: [1, [["object_id","s",1],["params","o",1],["opacity","n",0]]],
  update_layer: [1, [["layer_id","s",1],["patch","o",1]]],
  update_object: [1, [["object_id","s",1],["patch","o",1]]],
  update_override: [1, [["instance_id","s",1],["transform","o",0]]],
  update_stroke: [1, [["object_id","s",1],["core","o",0],["preset","s",0],["advanced","o",0]]],
  update_sync_policy: [1, [["instance_id","s",1],["policy","s",1]]],
  vector_erase: [1, [["layer_id","s",1],["points","a",1],["radius","n",1]]],
  vector_hit_test: [0, [["layer_id","s",1],["x","n",1],["y","n",1],["tolerance","n",0]]],
  verify_package: [0, [["path","s",1]]],
  wash_region: [1, [["layer_id","s",1],["region","o",1],["from_color","x",0],["color","x",0],["to_color","x",0],["ink_tone","s",0],["angle_deg","n",0],["opacity","n",0],["feather_px","n",0],["bleed_radius_px","n",0],["paper_type","s",0],["cloud_reserve","b",0],["pigment_mix","b",0],["seed","i",0],["preview","b",0],["wait_for_render","b",0]]],
  write_calligraphy: [1, [["layer_id","s",1],["text","s",1],["script","s",0],["master","s",0],["practice_mode","s",0],["material_override","o",0],["canvas_w","n",0],["canvas_h","n",0],["layout_mode","s",0],["format","s",0],["char_size_px","n",0],["origin_x","n",0],["origin_y","n",0],["sample_step_px","n",0],["seed","i",0],["auto_dip","b",0],["brush_slot","s",0],["color","a",0],["wait_for_render","b",0],["include_plan","b",0],["colophon_text","s",0],["colophon_script","s",0],["enable_inter_char_qiansi","b",0],["blend_masters","a",0],["dna_override","o",0],["grid_style","s",0],["seal_text","s",0],["yinshou_seal_text","s",0],["zizhang_seal_text","s",0],["yajiao_seal_text","s",0],["punctuation_style","s",0],["include_airborne","b",0],["column_spacing_px","n",0],["row_spacing_px","n",0],["target_box","a",0],["avoid_existing_ink","b",0],["reference_layer_id","s",0],["reference_image_path","s",0],["reference_text","s",0],["style_reference_image_path","s",0],["style_reference_text","s",0],["style_reference_layout","s",0],["reference_bbox","a",0],["enable_intra_char_qiansi","b",0],["dip_every_n_chars","i",0],["ink_floor","n",0],["reservoir_capacity","n",0],["depletion_scale","n",0],["ink_color","x",0],["opacity","n",0],["water_load","n",0],["dry_edge_crispness","n",0],["taming","n",0],["rhythm","n",0],["ink_floor_luma","n",0],["script_variant","s",0],["use_leash","b",0],["leash_cfg","o",0]]],
  yanshi_help: [0, [["names","a",0],["topic","s",0],["full","b",0]]],
// </gen:tool-specs>
};
export function __toolSpecsForTest() { return P2_TOOL_SPECS; }

const P2_KIND_NAMES = { s: "string", i: "integer", n: "number", b: "boolean", o: "object", a: "array", x: "any" };
function p2ToolSpec(name) {
  const row = Object.prototype.hasOwnProperty.call(P2_TOOL_SPECS, name) ? P2_TOOL_SPECS[name] : null;
  if (!row) return null;
  return {
    name,
    mutating: row[0] === 1,
    params: row[1].map(([param, code, required]) =>
      ({ name: param, kind: P2_KIND_NAMES[code], required: required === 1 })),
  };
}
function p2ValidateArgsFor(tool, args) {
  const spec = p2ToolSpec(tool);
  if (!spec) return { code: "invalid_argument", detail: `未知工具 ${tool}` };
  try {
    p2PresetSchemaCheck(tool, spec.params, args);
  } catch (e) {
    const info = e && e.__presetError;
    if (!info) throw e;
    return { code: info.code, detail: info.detail };
  }
  return null;
}
function p2DebugOptionString(detail) { return `Some(${JSON.stringify(detail)})`; }

const P2_ADJUSTMENT_NAMES = [
  "brightness_contrast", "saturation", "invert", "levels", "exposure", "white_balance",
  "curves", "hsl", "posterize", "color_balance", "split_toning", "vibrance",
  "black_and_white", "channel_mixer", "calibrate_primaries", "gradient_map",
  "shadows_highlights", "selective_color", "color_lut", "red_eye", "denoise",
  "lens", "perspective", "dehaze", "clarity", "texture",
];
const P2_FILTER_NAMES = [
  "box_blur", "blur", "gaussian_blur", "motion_blur", "sharpen", "noise", "vignette",
  "glow", "clarity", "dehaze", "film_grain", "brightness_contrast", "saturation",
  "invert", "relief", "pixelate", "threshold", "high_pass", "edge_detect", "radial_blur",
];
const P2_BLEND_NAMES = ["normal", "multiply", "screen", "overlay", "darken", "lighten",
                        "add", "linear_dodge", "subtract", "color_dodge", "color_burn",
                        "difference", "exclusion", "hard_light", "linear_light", "soft_light",
                        "pin_light", "hue", "saturation", "color", "luminosity"];
const P2_BRUSH_SETTING_NAMES = [
  "opaque", "opaque_multiply", "opaque_linearize", "radius_logarithmic", "hardness",
  "anti_aliasing", "dabs_per_basic_radius", "dabs_per_actual_radius", "dabs_per_second",
  "radius_by_random", "speed1_slowness", "speed2_slowness", "speed1_gamma", "speed2_gamma",
  "speed_ink", "pressure_shape", "stroke_taper", "offset_by_random", "offset_by_speed",
  "offset_by_speed_slowness", "slow_tracking", "slow_tracking_per_dab", "tracking_noise",
  "color_h", "color_s", "color_v", "restore_color", "change_color_h", "change_color_l",
  "change_color_hsl_s", "change_color_v", "change_color_hsv_s", "smudge", "smudge_length",
  "smudge_length_log", "smudge_radius_log", "eraser", "stroke_threshold",
  "stroke_duration_logarithmic", "stroke_holdtime", "custom_input", "custom_input_slowness",
  "elliptical_dab_ratio", "elliptical_dab_angle", "direction_filter", "lock_alpha",
  "colorize", "snap_to_pixel", "pressure_gain_log", "posterize", "posterize_num",
  "paint_mode", "smudge_transparency", "offset_y", "offset_x", "offset_angle",
  "offset_angle_asc", "offset_angle_view", "offset_angle_2", "offset_angle_2_asc",
  "offset_angle_2_view", "offset_angle_adj", "offset_multiplier", "gridmap_scale",
  "gridmap_scale_x", "gridmap_scale_y",
];
const P2_ENGINE_STATIC = {
  retouch_kinds: ["clone_stamp", "heal", "smudge", "erase"],
  liquify_kinds: ["push", "twirl", "pinch"],
  mediums: ["oil", "watercolor", "marker", "pencil", "pixel"],
  example_mediums: ["example"],
  dab_shape: {
    supported: ["circle", "ellipse"],
    verified_settings: ["elliptical_dab_ratio", "elliptical_dab_angle"],
    unverified_settings: [],
    note: "椭圆 dab 与角度都生效（外部复测实测：ratio=1 与 8 的像素不同、angle=0 与 90 得到\n                     明显不同的扁平笔触）。我此前把这两项列为 ignored 是错的——那只是'我没验证过'，\n                     不是'引擎不支持'。其余组合未逐一验证，标 unverified 而非 ignored。",
  },
  retouch_kind_tools: {
    clone_stamp: "clone_stamp",
    heal: "heal_stamp",
    smudge: "smudge",
    erase: "erase",
  },
  brush_aliases: ["hand_jitter", "speed_gain", "color_variance", "smudge_amount"],
  filters_needing_params: { dehaze: ["air"] },
  medium_params: {
    names: ["color", "color_mixing", "color_space", "color_to", "layer_id", "load", "medium",
            "object_id", "points", "size", "smooth", "symmetry", "texture", "wetness"],
    load: "0..1（缺省 1；越画越少）",
    wetness: "0..1（缺省 0.4）",
    color_mixing: ["rgb", "linear", "pigment"],
    color_space: ["srgb", "linear"],
  },
};
const P2_ENGINE_NOTE =
  "每个列表都引用引擎常量 ✓；加一种只改一处 ✓；example-dab 是示例介质，不是给成品用的 ✗";
const P2_FILTER_ALIASES = [{ name: "impasto", alias_of: "relief", note: "同 relief" }];
const P2_EFFECT_RANGES = {
  "adjustment/brightness_contrast": [["brightness", -1, 1], ["contrast", 0, 8]],
  "adjustment/saturation": [["amount", 0, 8]],
  "adjustment/invert": [],
  "adjustment/posterize": [["levels", 2, 64]],
  "adjustment/red_eye": [["strength", 0, 1], ["threshold", 0.5, 10]],
  "adjustment/vibrance": [["amount", 0, 2]],
  "adjustment/color_balance": [["amount", 0, 1]],
  "adjustment/split_toning": [["balance", -1, 1], ["amount", 0, 1]],
  "adjustment/denoise": [["luminance", 0, 1], ["detail", 0, 1], ["color", 0, 1]],
  "adjustment/lens": [["k1", -1, 1], ["k2", -1, 1], ["tca_r", 0.9, 1.1],
    ["tca_b", 0.9, 1.1], ["vignette_strength", 0, 1]],
  "adjustment/perspective": [["k1", -1, 1], ["k2", -1, 1]],
  "adjustment/levels": [["black", 0, 1], ["white", 0, 1], ["gamma", 0.01, 10]],
  "adjustment/exposure": [["ev", -10, 10]],
  "adjustment/white_balance": [["temperature", -1, 1], ["tint", -1, 1]],
  "adjustment/shadows_highlights": [["shadows", -1, 1], ["highlights", -1, 1]],
  "adjustment/dehaze": [["amount", -1, 1]],
  "adjustment/clarity": [["amount", -1, 1]],
  "adjustment/texture": [["amount", -1, 1]],
  "adjustment/curves": [],
  "adjustment/hsl": [["hue", -360, 360], ["saturation", 0, 8], ["lightness", -1, 1]],
  "filter/box_blur": [["radius", 1, 128], ["passes", 1, 8]],
  "filter/gaussian_blur": [["sigma", 0.05, 128]],
  "filter/motion_blur": [["angle", -360, 360], ["distance", 0, 512], ["samples", 2, 64]],
  "filter/sharpen": [["amount", 0, 5], ["radius", 1, 8]],
  "filter/noise": [["amount", 0, 1], ["seed", 0, 18446744073709551616]],
  "filter/clarity": [["amount", 0, 2], ["radius", 2, 64]],
  "filter/dehaze": [["omega", 0, 1], ["floor", 0.02, 0.8]],
  "filter/film_grain": [["amount", 0, 1], ["size", 1, 8]],
  "filter/glow": [["threshold", 0, 1], ["radius", 1, 64], ["intensity", 0, 4]],
  "filter/vignette": [["strength", 0, 1], ["radius", 0, 2], ["softness", 0.02, 2]],
  "filter/brightness_contrast": [["brightness", -1, 1], ["contrast", 0, 8]],
  "filter/saturation": [["amount", 0, 8]],
  "filter/invert": [],
};
const P2_EFFECT_NON_NUMERIC = [
  "adjust", "air", "angle", "auto_crop", "balance", "channel", "color", "constants",
  "detail", "highlights", "hue", "levels", "matrix", "midtones", "omega", "path",
  "points", "quad", "ranges", "samples", "seed", "shadows", "size", "stops", "table",
  "tca_b", "tca_r", "tint", "weights",
];
function p2ValidateEffect(kind, name, params) {
  const supported = kind === "adjustment" ? P2_ADJUSTMENT_NAMES : P2_FILTER_NAMES;
  const aliased = (kind === "filter" && (name === "emboss" || name === "impasto")) ||
                  (kind === "adjustment" && name === "vibrance_natural");
  if (!supported.includes(name) && !aliased) {
    return { code: "invalid_argument",
             detail: `内核未实现该${kind === "adjustment" ? "调整类型" : "滤镜"}：${name}；`
               + `支持 ${supported.join(" / ")}` };
  }
  if (params === null || params === undefined) return null;
  if (typeof params !== "object" || Array.isArray(params)) {
    return { code: "invalid_argument", detail: "params 必须是 JSON 对象" };
  }
  const canonical = name === "vibrance_natural" ? "vibrance" : name;
  const checks = P2_EFFECT_RANGES[`${kind}/${canonical}`] || [];
  for (const [key, low, high] of checks) {
    const value = typeof params[key] === "number" ? params[key] : null;
    if (value === null || !Number.isFinite(value)) continue;
    if (value < low || value > high) {
      return { code: "invalid_argument",
               detail: `${canonical} 的 ${key} 必须在 [${p2RustNum(low)}, ${p2RustNum(high)}] 内，`
                 + `得到 ${p2RustNum(value)}` };
    }
  }
  if (checks.length > 0) {
    const allowed = checks.map((c) => c[0]).sort();
    for (const key of Object.keys(params).sort()) {
      if (allowed.includes(key) || P2_EFFECT_NON_NUMERIC.includes(key)) continue;
      return { code: "invalid_argument",
               detail: `${canonical} 不认识参数 \`${key}\`（**不会静默忽略**）⇒ `
                 + `数值键：${allowed.join(" / ")}；另有若干数组类键`
                 + `（如 air／points／matrix／weights）按各自说明使用` };
    }
  }
  return null;
}
function p2PreviewEffectCheck(tool, args) {
  let kind, key;
  if (tool === "add_adjustment") { kind = "adjustment"; key = "adjustment_type"; }
  else if (tool === "add_filter") { kind = "filter"; key = "filter_name"; }
  else return null;
  const name = args && typeof args === "object" ? args[key] : undefined;
  if (typeof name !== "string") return null;
  const params = args.params === undefined ? {} : args.params;
  return p2ValidateEffect(kind, name, params);
}

function p2BboxFromValue(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const num = (v) => (typeof v === "number" ? v : null);
  const x = num(value.x), y = num(value.y);
  const w = value.w !== undefined ? num(value.w) : num(value.width);
  const h = value.h !== undefined ? num(value.h) : num(value.height);
  if (x === null || y === null || w === null || h === null) return null;
  return { x, y, w, h };
}
function p2BboxIsEmpty(b) { return b.w <= 0 || b.h <= 0; }
function p2BboxRight(b) { return b.x + b.w; }
function p2BboxBottom(b) { return b.y + b.h; }
function p2BboxIntersects(a, b) {
  if (p2BboxIsEmpty(a) || p2BboxIsEmpty(b)) return false;
  return a.x < p2BboxRight(b) && b.x < p2BboxRight(a)
    && a.y < p2BboxBottom(b) && b.y < p2BboxBottom(a);
}
function p2BboxUnion(a, b) {
  if (p2BboxIsEmpty(a)) return b;
  if (p2BboxIsEmpty(b)) return a;
  const x = Math.min(a.x, b.x), y = Math.min(a.y, b.y);
  return { x, y,
    w: Math.max(p2BboxRight(a), p2BboxRight(b)) - x,
    h: Math.max(p2BboxBottom(a), p2BboxBottom(b)) - y };
}

const P2_CREATES_OBJECT_TOOLS = new Set([
  "create_object", "import_image", "draw_stroke", "draw_shape", "draw_text", "fill",
  "erase", "retouch", "liquify", "clone_stamp", "heal_stamp", "smudge", "patch",
  "add_adjustment", "add_filter",
]);
function p2CheckStepOrder(tool, args, layers, objects) {
  const str = (v) => (typeof v === "string" ? v : null);
  const layerId = args && typeof args === "object" ? str(args.layer_id) : null;
  const objectId = args && typeof args === "object" ? str(args.object_id) : null;
  const createsLayer = tool === "create_layer";
  const createsObject = P2_CREATES_OBJECT_TOOLS.has(tool);
  const deletesLayer = tool === "delete_layer";
  const deletesObject = tool === "delete_object" || tool === "tombstone";
  if (!createsLayer && !deletesLayer && layerId !== null && !layers.has(layerId)) {
    return { code: "reference_not_found",
             detail: `该步骤引用的图层 ${layerId} 在此时尚未创建（补丁顺序问题）` };
  }
  if (!createsObject && !deletesObject && objectId !== null && !objects.has(objectId)) {
    return { code: "reference_not_found",
             detail: `该步骤引用的对象 ${objectId} 在此时不存在（补丁顺序问题）` };
  }
  if (createsLayer && layerId !== null) layers.add(layerId);
  if (createsObject && objectId !== null) objects.add(objectId);
  if (deletesLayer && layerId !== null) layers.delete(layerId);
  if (deletesObject && objectId !== null) objects.delete(objectId);
  return null;
}

function p2CheckSingleStep(tool, args, layers, objects) {
  const spec = p2ToolSpec(tool);
  if (!spec) return { code: "invalid_argument", detail: `未知工具 ${tool}` };
  if (!spec.mutating) {
    return { code: "invalid_argument", detail: `${tool} 是只读工具，不能作为补丁步骤` };
  }
  const bad = p2ValidateArgsFor(tool, args);
  if (bad) return bad;
  const effect = p2PreviewEffectCheck(tool, args);
  if (effect) return effect;
  return p2CheckStepOrder(tool, args, layers, objects);
}

function p2EstimateStepImpact(tool, args) {
  const A = args && typeof args === "object" && !Array.isArray(args) ? args : null;
  const num = (v) => (typeof v === "number" ? v : null);
  const number = (key) => (A ? num(A[key]) : null);
  const data = A && A.data && typeof A.data === "object" ? A.data : null;
  const lookup = (key) => (A && A[key] !== undefined ? A[key]
    : (data && data[key] !== undefined ? data[key] : null));
  const points_bbox = (margin) => {
    const points = lookup("points");
    if (!Array.isArray(points)) return null;
    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    for (const point of points) {
      if (!Array.isArray(point) || point.length < 2) return null;
      const x = num(point[0]), y = num(point[1]);
      if (x === null || y === null) return null;
      minX = Math.min(minX, x); minY = Math.min(minY, y);
      maxX = Math.max(maxX, x); maxY = Math.max(maxY, y);
    }
    if (!Number.isFinite(minX)) return null;
    const m = Math.max(margin, 0);
    return { x: minX - m, y: minY - m, w: (maxX - minX) + m * 2, h: (maxY - minY) + m * 2 };
  };
  const region_bbox = () => {
    const fromRegion = A ? p2BboxFromValue(A.region) : null;
    if (fromRegion) return fromRegion;
    const fromBbox = p2BboxFromValue(lookup("bbox"));
    if (fromBbox) return fromBbox;
    const fromGeometry = data && data.geometry ? p2BboxFromValue(data.geometry.bbox) : null;
    if (fromGeometry) return fromGeometry;
    const x = number("x"), y = number("y"), w = number("w"), h = number("h");
    if (x === null || y === null || w === null || h === null) return null;
    return { x, y, w, h };
  };
  const object_bbox_from_args = () => {
    if (!A) return null;
    return p2BboxFromValue(A.region) || p2BboxFromValue(A.bbox);
  };
  if (tool === "create_layer" || tool === "reorder_layers" || tool === "reorder_objects"
      || tool === "delete_layer") {
    return { affects: "document", region: null };
  }
  if (tool.startsWith("add_adjustment") || tool.startsWith("add_filter")
      || tool.startsWith("update_adjustment") || tool.startsWith("update_filter")) {
    return { affects: "layer", region: null };
  }
  if (tool === "set_property") {
    const key = A && typeof A.key === "string" ? A.key : "";
    if (["z_index", "visible", "layer_id", "mask_id", "style_id", "type"].includes(key)) {
      return { affects: "layer", region: null };
    }
    return { affects: "region", region: object_bbox_from_args() };
  }
  if (tool.startsWith("clone_stamp") || tool.startsWith("heal_stamp") || tool === "smudge") {
    const size = number("size") !== null ? number("size") : 24;
    const offset = number("source_offset");
    const smudge = number("smudge_length");
    const reach = Math.max(offset === null ? 0 : Math.abs(offset), smudge === null ? 0 : smudge);
    return { affects: "region", region: points_bbox(size / 2 + reach + 2) };
  }
  if (tool.startsWith("liquify")) {
    const size = number("size") !== null ? number("size") : 80;
    const raw = number("strength") !== null ? number("strength") : 0.5;
    const strength = Math.min(Math.abs(raw), 2);
    return { affects: "region", region: points_bbox(size / 2 + strength * size + 2) };
  }
  if (tool === "patch") {
    const source = A ? p2BboxFromValue(A.source_region) : null;
    const width = source ? source.w : 0, height = source ? source.h : 0;
    const target = A && Array.isArray(A.target) ? A.target : null;
    if (!target) return { affects: "region", region: null };
    const x = num(target[0]) === null ? 0 : num(target[0]);
    const y = num(target[1]) === null ? 0 : num(target[1]);
    return { affects: "region", region: { x, y, w: width, h: height } };
  }
  if (tool.startsWith("draw_") || tool === "fill" || tool === "erase" || tool === "import_image") {
    const size = number("size") !== null ? number("size") : 0;
    return { affects: "region", region: points_bbox(size / 2 + 2) || region_bbox() };
  }
  if (tool.startsWith("move_") || tool === "transform" || tool.startsWith("delete_")) {
    return { affects: "region", region: object_bbox_from_args() };
  }
  if (tool.startsWith("create_mask")) return { affects: "layer", region: null };
  return { affects: "unknown", region: null };
}

function p2ToolClass(tool) {
  if (tool.startsWith("add_adjustment") || tool.startsWith("add_filter")
      || tool.startsWith("update_adjustment") || tool.startsWith("update_filter")) {
    return "effect";
  }
  if (tool.startsWith("clone_stamp") || tool.startsWith("heal_stamp") || tool === "smudge"
      || tool === "patch" || tool.startsWith("liquify")) {
    return "retouch";
  }
  if (tool.startsWith("draw_") || tool === "fill" || tool === "erase"
      || tool.startsWith("move_") || tool === "transform") {
    return "geometry";
  }
  if (tool.startsWith("create_") || tool.startsWith("reorder_") || tool === "set_property"
      || tool.startsWith("delete_")) {
    return "structure";
  }
  return "other";
}

function p2SuggestionScope(patch) {
  const scope = { affects: "none", region: null, layers: new Set(), objects: new Set() };
  for (const step of patch) {
    if (!step || typeof step !== "object" || Array.isArray(step)) continue;
    const tool = typeof step.tool === "string" ? step.tool : "";
    const args = step.arguments !== undefined ? step.arguments : {};
    const { affects, region } = p2EstimateStepImpact(tool, args);
    if (affects === "document") scope.affects = "document";
    else if (affects === "layer" && scope.affects !== "document") scope.affects = "layer";
    else if (affects === "region" && scope.affects === "none") scope.affects = "region";
    if (region) scope.region = scope.region ? p2BboxUnion(scope.region, region) : region;
    const A = args && typeof args === "object" && !Array.isArray(args) ? args : null;
    if (A && typeof A.layer_id === "string") scope.layers.add(A.layer_id);
    if (A && typeof A.object_id === "string") scope.objects.add(A.object_id);
  }
  return scope;
}
function p2ScopesConflict(a, b) {
  if (a.affects === "document" || b.affects === "document") {
    return "两者之一会改变图层结构（整文档失效）";
  }
  const sameObject = [...a.objects].some((id) => b.objects.has(id));
  if (sameObject) return "两者修改同一个对象";
  const layerLevel = (scope) => scope.affects === "layer";
  if (layerLevel(a) || layerLevel(b)) {
    const sameLayer = [...a.layers].some((id) => b.layers.has(id));
    if (sameLayer) return "同图层上存在作用于整层的改动（调整/滤镜）";
  }
  if (a.region && b.region && p2BboxIntersects(a.region, b.region)) {
    return "两者的影响区域相交";
  }
  return null;
}

export async function makeLocalApi(db) {
  const { putAtom: __p2PutAtomRaw, atomsOf: atomsOfLocal, open, wrap, tx, writeSnapshot } = await import("./store.js");
  const kernels = new Map();

  const __csClientMode = () => {
    try {
      return typeof window !== "undefined" && window.__pwaLocalOnly !== true &&
        !!window.yanshiStats && typeof window.yanshiStats.token === "string" &&
        window.yanshiStats.token.length > 0;
    } catch (e) { return false; }
  };
  async function __proxyReadToServer(req, body) {
    try {
      const url = new URL(req.url);
      const init = { method: req.method };
      const ct = (req.headers && req.headers.get && req.headers.get("content-type")) || "";
      if (req.method !== "GET" && req.method !== "HEAD") {
        init.headers = { "content-type": ct || "application/json" };
        init.body = JSON.stringify(body || {});
      }
      if (typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function") {
        init.signal = AbortSignal.timeout(15000);
      }
      const res = await fetch(url.pathname + url.search, init);
      const buf = await res.arrayBuffer();
      return new Response(buf, {
        status: res.status,
        headers: {
          "content-type": res.headers.get("content-type") || "application/json",
          "cache-control": "no-store",
          "x-yanshi-source": "server-proxy",
        },
      });
    } catch (e) {
      return null;
    }
  }
  async function __serverAtoms(doc, reqToken) {
    try {
      const stats = (typeof window !== "undefined" && window.yanshiStats) || {};
      const token = reqToken || __activeReqToken || stats.token || "";
      if (!token || !doc) return null;
      const init = {};
      if (typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function") {
        init.signal = AbortSignal.timeout(8000);
      }
      const res = await fetch("/api/atoms?doc=" + encodeURIComponent(doc) +
                              "&token=" + encodeURIComponent(token), init);
      if (!res || !res.ok) return null;
      const body = await res.json();
      if (!body || body.ok !== true || !Array.isArray(body.atoms)) return null;
      const headSeq = Number(body.head_seq || 0);
      if (headSeq > 0) {
        const last = body.atoms.length
          ? Number(body.atoms[body.atoms.length - 1].seq || 0)
          : 0;
        if (last < headSeq) {
          console.warn("[yanshi] atom log truncated at limit (" + body.atoms.length +
                       " of head_seq " + headSeq + "), falling back to server render");
          return null;
        }
      }
      return body.atoms.map((atom) => ({ atom, seq: Number(atom.seq || 0) }));
    } catch (e) {
      return null; // 网络不可用 ⇒ 回落本地日志 ✓
    }
  }
  async function atomsOf(db, doc) {
    if (doc && __csClientMode()) {
      const rows = await __serverAtoms(doc);
      if (rows) return rows;
    }
    return await atomsOfLocal(db, doc);
  }
  let __p2UidSeq = 0;
  function p2UniqueId(prefix) {
    __p2UidSeq = (__p2UidSeq + 1) & 0xffff;
    const ts = Date.now().toString(36).padStart(9, "0").toUpperCase();
    const seqHex = __p2UidSeq.toString(36).padStart(4, "0").toUpperCase();
    const rnd = Math.floor(Math.random() * 0x100000).toString(36).padStart(4, "0").toUpperCase();
    return (prefix || "01LOC") + ts + seqHex + rnd;
  }
  async function putAtom(db, doc, atom) {
    if (atom && atom.payload && typeof atom.payload === "object"
        && !Array.isArray(atom.payload)
        && !Object.prototype.hasOwnProperty.call(atom.payload, "origin")) {
      atom.payload.origin = p2AtomOriginOf(atom.kind, atom.payload);
    }
    const guard = p2LockGuard(await atomsOf(db, doc), atom);
    if (guard) {
      const err = new Error(guard.detail);
      err.__p2Failure = p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      throw err;
    }
    return await __p2PutAtomRaw(db, doc, atom);
  }
  function __atomHeavy(atom) {
    const kind = atom && atom.kind;
    if (kind === "retouch" || kind === "liquify" || kind === "declare_head") return true;
    if (kind === "create_object" || kind === "supersede" || kind === "import_image") {
      const type = atom.payload && atom.payload.type;
      return type === "raster_patch" || type === "filter";
    }
    return false;
  }

const __kernelChain = new Map();
async function withKernel(doc, fn) {
  try {
    const st = (window.__kernelStats = window.__kernelStats || { live: 0, max: 0, calls: 0 });
    st.live += 1; st.calls += 1;
    if (st.live > st.max) st.max = st.live;
  } catch (e) { /* 非浏览器环境（node 判据）=> 忽略 */ }
  const prev = __kernelChain.get(doc) || Promise.resolve();
  const run = prev.then(fn, fn);
  __kernelChain.set(doc, run.then(() => {}, () => {}));
  try {
    const st = window.__kernelStats;
    run.then(() => { st.live -= 1; }, () => { st.live -= 1; });
  } catch (e) { /* 同上 */ }
  return run;
}

  const handle = db || (await open());

  let __p2ctr = 0;
  let __p2cCtr = 0;
  function p2AtomId() {
    __p2ctr += 1;
    return "01P2" + String(Date.now()).padStart(13, "0") + String(__p2ctr).padStart(4, "0");
  }
  function p2FoldDocSize(rows) {
    let folded = null;
    for (const row of rows) {
      const payload = ((row && row.atom) || {}).payload || {};
      if (Number(payload.new_width) > 0 && Number(payload.new_height) > 0) {
        folded = { w: Math.floor(Number(payload.new_width)), h: Math.floor(Number(payload.new_height)) };
      }
    }
    return folded;
  }

  function p2Envelope(kind, payload, groupId) {
    const atom = {
      actor: "human:web",
      id: p2AtomId(),
      kind,
      payload,
      schema_version: 1,
      seq: 0, // **∴ `putAtom` 会自增覆盖 ✗**（**∴ 调用方给的 `seq` 一律忽略 ✓**）
      session: "session:web",
      timestamp: Date.now(),
    };
    if (typeof groupId === "string") atom.group_id = groupId;
    return atom;
  }
  function p2AtomOriginOf(kind, payload) {
    const pl = payload || {};
    const src = pl.source;
    if (src && typeof src === "object" && typeof src.brush === "string") return "drawn";
    if (kind === "draw_stroke") return "drawn";
    if (kind === "import_image" && pl.bitmap === undefined) return "drawn";
    if (kind === "import_image") return "imported";
    if (kind === "create_document" || kind === "create_layer") return "system";
    return "generated";
  }
  function p2PayloadStr(atom, key) {
    const pl = (atom && atom.payload) || {};
    if (typeof pl[key] === "string") return pl[key];
    const src = pl.source;
    return src && typeof src === "object" && typeof src[key] === "string" ? src[key] : null;
  }
  function p2PayloadTopStr(atom, key) {
    const pl = (atom && atom.payload) || {};
    return typeof pl[key] === "string" ? pl[key] : null;
  }
  function p2NormalizeColor(value) {
    if (value === undefined) return null;
    if (Array.isArray(value) && value.length >= 3) {
      const channel = (index, fallback) => {
        const v = value[index];
        return typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : fallback;
      };
      return { r: channel(0, 0), g: channel(1, 0), b: channel(2, 0), a: channel(3, 255) };
    }
    return value;
  }
  const P2_REVERTIBLE_KINDS = new Set([
    "create_document", "create_layer", "create_object", "create_selection", "create_mask",
    "update_mask", "delete_mask", "create_style", "create_checkpoint", "import_image",
    "draw_stroke", "fill", "draw_shape", "draw_text", "erase", "retouch", "liquify",
    "supersede", "move", "transform", "set_property", "reorder_layers", "reorder_objects",
    "tombstone", "revert", "reapply",
  ]);
  function p2Neutralized(rows) {
    rows = p2StateWindow(rows);
    const atoms = rows.map((r) => (r && r.atom) || r || {});
    const actions = new Map(); // 目标 id -> 最新**生效**动作（"revert" | "reapply"）
    const suppressed = new Set(); // 当前不再生效的原子
    const isHistory = (k) => k === "revert" || k === "reapply";
    for (let i = atoms.length - 1; i >= 0; i--) {
      const a = atoms[i];
      const target = isHistory(a.kind) && a.payload ? a.payload.target : null;
      if (a.kind === "revert") {
        if (actions.get(a.id) === "revert") suppressed.add(a.id); // revert(revert(x)) ≡ reapply(x)
        else if (typeof target === "string" && target) {
          if (!actions.has(target)) actions.set(target, "revert");
        }
      } else if (a.kind === "reapply") {
        if (actions.get(a.id) === "revert") suppressed.add(a.id); // revert(reapply(x)) ⇒ 维持 x 被抑制
        else if (typeof target === "string" && target) {
          if (!actions.has(target)) actions.set(target, "reapply");
        }
      } else if (actions.get(a.id) === "revert") {
        suppressed.add(a.id);
      }
    }
    return suppressed;
  }
  const P2_OBJECT_CREATE_KINDS = new Set([
    "create_object", "import_image", "draw_stroke", "draw_shape", "draw_text",
    "fill", "erase", "retouch", "liquify", "supersede",
  ]);
  function p2ObjectData(createPayload) {
    return createPayload.data !== undefined ? createPayload.data : createPayload;
  }
  const P2_OBJECT_TYPE_OF_KIND = {
    draw_shape: "shape", draw_text: "text", retouch: "retouch",
    erase: "retouch", liquify: "liquify",
  };
  const P2_OBJECT_TYPE_DECLARED = {
    shape: "shape", text: "text", adjustment: "adjustment", filter: "filter",
    raster_patch: "raster_patch", retouch: "retouch", liquify: "liquify",
    instance: "instance", group: "group", path: "path",
  };
  function p2ParseObjectType(declared) {
    return typeof declared === "string" && P2_OBJECT_TYPE_DECLARED[declared]
      ? P2_OBJECT_TYPE_DECLARED[declared] : "stroke";
  }
  function p2ObjectTypeOf(rows, objectId) {
    rows = p2StateWindow(rows);
    const neutral = p2Neutralized(rows);
    let type = null;
    for (const r of rows) {
      const a = (r && r.atom) || {};
      const pl = a.payload || {};
      if (type === null) {
        if (P2_OBJECT_CREATE_KINDS.has(a.kind) && pl.object_id === objectId) {
          type = P2_OBJECT_TYPE_OF_KIND[a.kind]
            || p2ParseObjectType(typeof pl.type === "string" ? pl.type : null);
        }
        continue;
      }
      if (a.kind === "set_property" && pl.object_id === objectId && pl.key === "type"
          && !neutral.has(a.id)) {
        type = p2ParseObjectType(typeof pl.value === "string" ? pl.value : null);
      }
    }
    return type;
  }
  function p2LayerTypeFold(rows, layerId) {
    rows = p2StateWindow(rows);
    const neutral = p2Neutralized(rows);
    const parse = (value) => (value === "vector" ? "vector" : value === "layer_group" ? "layer_group"
      : value === "mask" ? "mask" : "raster");
    let found = false;
    let type = "raster";
    for (const r of rows) {
      const a = (r && r.atom) || {};
      const pl = a.payload || {};
      if (a.kind === "create_document") {
        if (layerId === "layer_default" && !found) { found = true; type = "raster"; }
        continue;
      }
      if (a.kind === "create_layer" && !neutral.has(a.id)) {
        const id = (typeof pl.layer_id === "string" && pl.layer_id)
          || (typeof a.layer_id === "string" && a.layer_id) || null;
        if (id === layerId && !found) {
          found = true;
          type = typeof pl.type === "string" && pl.type ? parse(pl.type) : "raster";
          continue;
        }
      }
      if (a.kind === "set_property" && pl.layer_id === layerId && pl.key === "type"
          && !neutral.has(a.id) && found) {
        type = typeof pl.value === "string" ? parse(pl.value) : "raster";
      }
    }
    return found ? type : null;
  }
  function p2VectorGeometry(data) {
    if (!data || typeof data !== "object" || Array.isArray(data)) return null;
    const list = data.points;
    if (!Array.isArray(list)) return null;
    const points = [];
    for (const item of list) {
      if (Array.isArray(item) && item.length >= 2) {
        if (typeof item[0] !== "number" || typeof item[1] !== "number") return null;
        points.push({ x: item[0], y: item[1],
                      pressure: typeof item[2] === "number" ? item[2] : 1 });
        continue;
      }
      if (!item || typeof item !== "object" || Array.isArray(item)) return null;
      if (typeof item.x !== "number" || typeof item.y !== "number") return null;
      points.push({ x: item.x, y: item.y,
                    pressure: typeof item.pressure === "number" ? item.pressure : 1 });
    }
    if (points.length === 0) return null;
    return { points, smooth: data.smooth === true };
  }
  function p2VectorSmooth(points, subdivisions) {
    if (points.length < 3 || subdivisions < 2) return points.slice();
    const first = points[0], second = points[1];
    const last = points[points.length - 1], prev = points[points.length - 2];
    const control = [
      { x: 2 * first.x - second.x, y: 2 * first.y - second.y, pressure: first.pressure },
      ...points,
      { x: 2 * last.x - prev.x, y: 2 * last.y - prev.y, pressure: last.pressure },
    ];
    const out = [first];
    const interp = (a, b, c, d, t, t2, t3) => 0.5 * ((2 * b) + (-a + c) * t
      + (2 * a - 5 * b + 4 * c - d) * t2 + (-a + 3 * b - 3 * c + d) * t3);
    for (let index = 0; index < control.length - 3; index++) {
      const p0 = control[index], p1 = control[index + 1];
      const p2 = control[index + 2], p3 = control[index + 3];
      for (let step = 1; step < subdivisions; step++) {
        const t = step / subdivisions;
        const t2 = t * t, t3 = t * t * t;
        out.push({
          x: interp(p0.x, p1.x, p2.x, p3.x, t, t2, t3),
          y: interp(p0.y, p1.y, p2.y, p3.y, t, t2, t3),
          pressure: interp(p0.pressure, p1.pressure, p2.pressure, p3.pressure, t, t2, t3),
        });
      }
      out.push(p2);
    }
    return out;
  }
  function p2VectorSpineRadius(brush, pressure) {
    const p = Math.min(1, Math.max(0, pressure));
    const scale = brush.minSizeRatio + (1 - brush.minSizeRatio) * p;
    return Math.max(0, brush.size / 2 * scale);
  }
  function p2VectorBrush(data) {
    const d = data && typeof data === "object" && !Array.isArray(data) ? data : {};
    const size = typeof d.size === "number" ? Math.max(d.size, 0.05) : 4;
    const ratio = typeof d.min_size_ratio === "number"
      ? Math.min(1, Math.max(0, d.min_size_ratio)) : 0.25;
    return { size, minSizeRatio: ratio };
  }
  function p2VectorSegmentClosest(a, b, qx, qy) {
    const abx = b.x - a.x, aby = b.y - a.y;
    const len2 = abx * abx + aby * aby;
    let t = 0;
    if (!(len2 <= 1e-24)) {
      t = ((qx - a.x) * abx + (qy - a.y) * aby) / len2;
      t = Math.min(1, Math.max(0, t));
    }
    const dx = qx - (a.x + abx * t), dy = qy - (a.y + aby * t);
    return { t, distance: Math.sqrt(dx * dx + dy * dy) };
  }
  function p2VectorSpineHit(brush, geometry, qx, qy) {
    const spine = geometry.smooth ? p2VectorSmooth(geometry.points, 8) : geometry.points;
    if (spine.length === 0) return null;
    let best = null;
    const consider = (distance, pressure) => {
      const radius = p2VectorSpineRadius(brush, pressure);
      const hit = { distance, radius, clearance: distance - radius };
      if (best === null || hit.clearance < best.clearance) best = hit;
    };
    if (spine.length === 1) {
      const p = spine[0];
      const dx = qx - p.x, dy = qy - p.y;
      consider(Math.sqrt(dx * dx + dy * dy), p.pressure);
      return best;
    }
    for (let i = 0; i + 1 < spine.length; i++) {
      const a = spine[i], b = spine[i + 1];
      const seg = p2VectorSegmentClosest(a, b, qx, qy);
      consider(seg.distance, a.pressure + (b.pressure - a.pressure) * seg.t);
    }
    return best;
  }
  function p2PathSubpaths(geometry) {
    if (!geometry || typeof geometry !== "object" || Array.isArray(geometry)) return null;
    let fillRule = "evenodd";
    if (Object.prototype.hasOwnProperty.call(geometry, "fill_rule")) {
      const value = geometry.fill_rule;
      if (value !== "evenodd" && value !== "nonzero") return null;
      fillRule = value;
    }
    const list = geometry.subpaths;
    if (!Array.isArray(list) || list.length === 0) return null;
    const point = (value) => {
      if (!Array.isArray(value) || value.length !== 2) return null;
      if (!p2Num(value[0]) || !p2Num(value[1])) return null;
      return [value[0], value[1]];
    };
    const subpaths = [];
    for (const sub of list) {
      if (!sub || typeof sub !== "object" || Array.isArray(sub)) return null;
      const start = point(sub.start);
      if (!start) return null;
      let closed = false;
      if (Object.prototype.hasOwnProperty.call(sub, "closed")) {
        if (typeof sub.closed !== "boolean") return null;
        closed = sub.closed;
      }
      if (!Array.isArray(sub.segments) || sub.segments.length === 0) return null;
      const segments = [];
      for (const seg of sub.segments) {
        if (!seg || typeof seg !== "object" || Array.isArray(seg)) return null;
        if (seg.op === "L") {
          const to = point(seg.to);
          if (!to) return null;
          segments.push({ op: "L", to });
        } else if (seg.op === "C") {
          const c1 = point(seg.c1), c2 = point(seg.c2), to = point(seg.to);
          if (!c1 || !c2 || !to) return null;
          segments.push({ op: "C", c1, c2, to });
        } else {
          return null;
        }
      }
      subpaths.push({ start, closed, segments });
    }
    return { fillRule, subpaths };
  }
  function p2CubicAt(p0, p1, p2, p3, t) {
    const evalAxis = (a, b, c, d) => {
      const a3 = -a + 3 * b - 3 * c + d;
      const a2 = 3 * a - 6 * b + 3 * c;
      const a1 = -3 * a + 3 * b;
      return ((a3 * t + a2) * t + a1) * t + a;
    };
    return [evalAxis(p0[0], p1[0], p2[0], p3[0]), evalAxis(p0[1], p1[1], p2[1], p3[1])];
  }
  function p2WangL(p0, p1, p2, p3) {
    const d1 = Math.abs(p0[0] - 2 * p1[0] + p2[0]) + Math.abs(p0[1] - 2 * p1[1] + p2[1]);
    const d2 = Math.abs(p1[0] - 2 * p2[0] + p3[0]) + Math.abs(p1[1] - 2 * p2[1] + p3[1]);
    return Math.max(d1, d2);
  }
  function p2WangStepsRaw(l, tol) {
    if (l <= 0) return 1;
    return Math.ceil(Math.sqrt(3 * l / (4 * tol)));
  }
  function p2SplitCubicHalf(p0, p1, p2, p3) {
    const mid = (a, b) => [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
    const q0 = mid(p0, p1), q1 = mid(p1, p2), q2 = mid(p2, p3);
    const r0 = mid(q0, q1), r1 = mid(q1, q2), m = mid(r0, r1);
    return [[p0, q0, r0, m], [m, r1, q2, p3]];
  }
  const P2_MAX_STEPS_PER_SEG = 256;
  function p2FlattenCubic(out, p0, p1, p2, p3, tol, depth) {
    const raw = p2WangStepsRaw(p2WangL(p0, p1, p2, p3), tol);
    if (raw > P2_MAX_STEPS_PER_SEG && depth > 0) {
      const [a, b] = p2SplitCubicHalf(p0, p1, p2, p3);
      p2FlattenCubic(out, a[0], a[1], a[2], a[3], tol, depth - 1);
      p2FlattenCubic(out, b[0], b[1], b[2], b[3], tol, depth - 1);
      return;
    }
    const n = raw <= 1 ? 1
      : raw >= P2_MAX_STEPS_PER_SEG ? P2_MAX_STEPS_PER_SEG : Math.trunc(raw);
    for (let i = 1; i < n; i++) out.push(p2CubicAt(p0, p1, p2, p3, i / n));
    out.push(p3);
  }
  function p2FlattenSubpath(sub, tol) {
    const t = Number.isFinite(tol) && tol > 0 ? tol : 0.1;
    const out = [sub.start];
    let cur = sub.start;
    for (const seg of sub.segments) {
      if (seg.op === "L") {
        out.push(seg.to);
      } else {
        p2FlattenCubic(out, cur, seg.c1, seg.c2, seg.to, t, 8);
      }
      cur = seg.to;
    }
    if (sub.closed) {
      const last = out[out.length - 1] || sub.start;
      const dx = last[0] - sub.start[0], dy = last[1] - sub.start[1];
      if (dx * dx + dy * dy > 1e-18) out.push(sub.start);
    }
    return out;
  }
  function p2PolylineLength(points) {
    let sum = 0;
    for (let i = 1; i < points.length; i++) {
      const dx = points[i][0] - points[i - 1][0];
      const dy = points[i][1] - points[i - 1][1];
      sum += Math.sqrt(dx * dx + dy * dy);
    }
    return sum;
  }
  function p2PathControlBbox(subpaths) {
    let any = false;
    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    const visit = (p) => {
      any = true;
      if (p[0] < minX) minX = p[0];
      if (p[1] < minY) minY = p[1];
      if (p[0] > maxX) maxX = p[0];
      if (p[1] > maxY) maxY = p[1];
    };
    for (const sub of subpaths) {
      visit(sub.start);
      for (const seg of sub.segments) {
        if (seg.op === "L") {
          visit(seg.to);
        } else {
          visit(seg.c1);
          visit(seg.c2);
          visit(seg.to);
        }
      }
    }
    return any ? [minX, minY, maxX - minX, maxY - minY] : null;
  }
  function p2RustF64(value) {
    if (value === 0 && 1 / value === -Infinity) return "-0";
    const text = String(value);
    if (!/e/i.test(text)) return text;
    const match = /^(-?)(\d+)(?:\.(\d+))?e([+-]?\d+)$/i.exec(text);
    if (!match) return text;
    const sign = match[1] || "";
    const digits = match[2] + (match[3] || "");
    const point = match[2].length + parseInt(match[4], 10);
    if (point <= 0) return sign + "0." + "0".repeat(-point) + digits;
    if (point >= digits.length) return sign + digits + "0".repeat(point - digits.length);
    return sign + digits.slice(0, point) + "." + digits.slice(point);
  }
  function p2PathSvgD(subpaths) {
    const parts = [];
    for (const sub of subpaths) {
      let text = `M ${p2RustF64(sub.start[0])} ${p2RustF64(sub.start[1])}`;
      for (const seg of sub.segments) {
        if (seg.op === "L") {
          text += ` L ${p2RustF64(seg.to[0])} ${p2RustF64(seg.to[1])}`;
        } else {
          text += ` C ${p2RustF64(seg.c1[0])} ${p2RustF64(seg.c1[1])}`
            + ` ${p2RustF64(seg.c2[0])} ${p2RustF64(seg.c2[1])}`
            + ` ${p2RustF64(seg.to[0])} ${p2RustF64(seg.to[1])}`;
        }
      }
      if (sub.closed) text += " Z";
      parts.push(text);
    }
    return parts.join(" ");
  }
  function p2PathNodeAnchors(sub) {
    const anchors = [sub.start];
    for (const seg of sub.segments) anchors.push(seg.to);
    return anchors;
  }
  function p2PathLerp(a, b, t) {
    return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
  }
  function p2PathNodeRangeError(node, count) {
    return `节点下标 ${node} 越界（本子路径共 ${count} 个节点，下标 0..=${Math.max(0, count - 1)}）`;
  }
  function p2PathMoveNode(sub, node, to) {
    if (!Number.isFinite(to[0]) || !Number.isFinite(to[1])) {
      return { error: `目标点必须是有限数，得到 (${p2RustF64(to[0])}, ${p2RustF64(to[1])})` };
    }
    const anchors = p2PathNodeAnchors(sub);
    if (node >= anchors.length) return { error: p2PathNodeRangeError(node, anchors.length) };
    const old = anchors[node];
    const delta = [to[0] - old[0], to[1] - old[1]];
    if (node === 0) {
      sub.start = to;
    } else {
      const seg = sub.segments[node - 1];
      if (seg.op === "C") {
        seg.c2 = [seg.c2[0] + delta[0], seg.c2[1] + delta[1]];
        seg.to = to;
      } else {
        seg.to = to;
      }
    }
    if (node < sub.segments.length) {
      const seg = sub.segments[node];
      if (seg.op === "C") seg.c1 = [seg.c1[0] + delta[0], seg.c1[1] + delta[1]];
    }
    return { ok: true };
  }
  function p2PathInsertNode(sub, segment, t) {
    if (!Number.isFinite(t) || t <= 0 || t >= 1) {
      return { error: `t 必须在 (0, 1) 开区间内（端点就是已有节点），得到 ${p2RustF64(t)}` };
    }
    const anchors = p2PathNodeAnchors(sub);
    if (segment === sub.segments.length && sub.closed && sub.segments.length > 0) {
      const mid = p2PathLerp(anchors[anchors.length - 1], sub.start, t);
      sub.segments.push({ op: "L", to: mid });
      return { ok: true, index: anchors.length };
    }
    if (segment >= sub.segments.length) {
      return { error: `段下标 ${segment} 越界（本子路径共 ${sub.segments.length} 段，下标 0..=${Math.max(0, sub.segments.length - 1)}）` };
    }
    const seg = sub.segments[segment];
    const p0 = anchors[segment];
    if (seg.op === "L") {
      const mid = p2PathLerp(p0, seg.to, t);
      sub.segments[segment] = { op: "L", to: mid };
      sub.segments.splice(segment + 1, 0, { op: "L", to: seg.to });
    } else {
      const q0 = p2PathLerp(p0, seg.c1, t);
      const q1 = p2PathLerp(seg.c1, seg.c2, t);
      const q2 = p2PathLerp(seg.c2, seg.to, t);
      const r0 = p2PathLerp(q0, q1, t);
      const r1 = p2PathLerp(q1, q2, t);
      const m = p2PathLerp(r0, r1, t);
      sub.segments[segment] = { op: "C", c1: q0, c2: r0, to: m };
      sub.segments.splice(segment + 1, 0, { op: "C", c1: r1, c2: q2, to: seg.to });
    }
    return { ok: true, index: segment + 1 };
  }
  function p2PathDeleteNode(sub, node) {
    const anchors = p2PathNodeAnchors(sub);
    if (node >= anchors.length) return { error: p2PathNodeRangeError(node, anchors.length) };
    if (sub.segments.length < 2) {
      return { error: "子路径只剩一段，删节点会让它没有段（先 insert_node 或整条重画）" };
    }
    if (node === 0) {
      const newStart = anchors[1];
      sub.segments.shift();
      sub.start = newStart;
      return { ok: true };
    }
    if (node === anchors.length - 1) {
      sub.segments.pop();
      return { ok: true };
    }
    const incoming = sub.segments[node - 1];
    const outgoing = sub.segments[node];
    const deleted = anchors[node];
    const target = outgoing.to;
    if (incoming.op === "L" && outgoing.op === "L") {
      sub.segments[node - 1] = { op: "L", to: target };
    } else {
      const c1 = incoming.op === "C" ? incoming.c1 : deleted;
      const c2 = outgoing.op === "C" ? outgoing.c2 : deleted;
      sub.segments[node - 1] = { op: "C", c1, c2, to: target };
    }
    sub.segments.splice(node, 1);
    return { ok: true };
  }
  function p2PathSetHandle(sub, node, side, to) {
    if (!Number.isFinite(to[0]) || !Number.isFinite(to[1])) {
      return { error: `控制点必须是有限数，得到 (${p2RustF64(to[0])}, ${p2RustF64(to[1])})` };
    }
    const anchors = p2PathNodeAnchors(sub);
    if (node >= anchors.length) return { error: p2PathNodeRangeError(node, anchors.length) };
    if (side === "out") {
      if (node < sub.segments.length) {
        const seg = sub.segments[node];
        if (seg.op === "C") {
          seg.c1 = to;
        } else {
          sub.segments[node] = { op: "C", c1: to,
                                 c2: p2PathLerp(anchors[node], seg.to, 2 / 3), to: seg.to };
        }
        return { ok: true };
      }
      if (sub.closed && sub.segments.length > 0) {
        const last = anchors[node];
        sub.segments.push({ op: "C", c1: to,
                            c2: p2PathLerp(last, sub.start, 2 / 3), to: sub.start });
        return { ok: true };
      }
      return { error: `节点 ${node} 是开放子路径的末节点，没有 out 控制柄（其后没有段）` };
    }
    if (node > 0) {
      const seg = sub.segments[node - 1];
      if (seg.op === "C") {
        seg.c2 = to;
      } else {
        sub.segments[node - 1] = { op: "C", c1: p2PathLerp(anchors[node - 1], seg.to, 1 / 3),
                                   c2: to, to: seg.to };
      }
      return { ok: true };
    }
    if (sub.closed && sub.segments.length > 0) {
      const last = anchors[anchors.length - 1];
      sub.segments.push({ op: "C", c1: p2PathLerp(last, sub.start, 1 / 3),
                          c2: to, to: sub.start });
      return { ok: true };
    }
    return { error: `节点 ${node} 是开放子路径的首节点，没有 in 控制柄（其前没有段）` };
  }
  function p2TransformFromPayload(payload) {
    const v = payload && payload.transform;
    if (v && Array.isArray(v.matrix) && v.matrix.length === 6) {
      const matrix = v.matrix.map((x) => (Number.isFinite(Number(x)) ? Number(x) : 0));
      let pivot = [0, 0];
      if (Array.isArray(v.pivot) && v.pivot.length === 2) {
        pivot = [Number.isFinite(Number(v.pivot[0])) ? Number(v.pivot[0]) : 0,
                 Number.isFinite(Number(v.pivot[1])) ? Number(v.pivot[1]) : 0];
      }
      return { matrix, pivot };
    }
    return { matrix: [1, 0, 0, 1, 0, 0], pivot: [0, 0] };
  }
  function p2TransformFromJson(value) {
    const t = { matrix: [1, 0, 0, 1, 0, 0], pivot: [0, 0] };
    const m = value && value.matrix;
    if (Array.isArray(m) && m.length === 6) {
      for (let i = 0; i < 6; i++) t.matrix[i] = Number.isFinite(Number(m[i])) ? Number(m[i]) : 0;
    }
    const p = value && value.pivot;
    if (Array.isArray(p) && p.length === 2) {
      for (let i = 0; i < 2; i++) t.pivot[i] = Number.isFinite(Number(p[i])) ? Number(p[i]) : 0;
    }
    return t;
  }
  function p2ComposeTransforms(outer, inner) {
    const flatten = (t) => {
      const m = t.matrix, px = t.pivot[0], py = t.pivot[1];
      return [m[0], m[1], m[2], m[3],
              m[4] + px - (m[0] * px + m[2] * py),
              m[5] + py - (m[1] * px + m[3] * py)];
    };
    const a = flatten(outer), b = flatten(inner);
    return {
      matrix: [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
      ],
      pivot: [0, 0],
    };
  }
  const p2Num = (value) => typeof value === "number" && Number.isFinite(value);
  const p2JsonTypeName = (value) => {
    if (value === null) return "null";
    if (Array.isArray(value)) return "array";
    return typeof value;
  };
  function p2BboxFrom(value) {
    if (!value || typeof value !== "object" || Array.isArray(value)) return null;
    const w = value.w !== undefined ? value.w : value.width;
    const h = value.h !== undefined ? value.h : value.height;
    if (!p2Num(value.x) || !p2Num(value.y) || !p2Num(w) || !p2Num(h)) return null;
    return { x: value.x, y: value.y, w, h };
  }
  const P2_OBJECT_FIELD_PROPS = new Set([
    "visible", "enabled", "locked", "z_index", "layer_id", "type", "metadata", "transform",
  ]);
  function p2EffectiveData(view) {
    const raw = view.data;
    const base = (raw && typeof raw === "object" && !Array.isArray(raw)) ? { ...raw } : {};
    const props = view.__props || {};
    for (const key of Object.keys(props)) {
      if (P2_OBJECT_FIELD_PROPS.has(key)) continue;
      base[key] = props[key];
    }
    if (props.master_ref !== undefined) base.master_ref = view.master_ref;
    return base;
  }
  function p2ApplyPoint(transform, x, y) {
    const m = transform.matrix, px = transform.pivot[0], py = transform.pivot[1];
    const dx = x - px, dy = y - py;
    return [px + m[0] * dx + m[2] * dy + m[4], py + m[1] * dx + m[3] * dy + m[5]];
  }
  function p2IsIdentityMatrix(transform) {
    const m = transform.matrix;
    return m[0] === 1 && m[1] === 0 && m[2] === 0 && m[3] === 1 && m[4] === 0 && m[5] === 0;
  }
  function p2BrushSize(data) {
    return p2Num(data && data.size) ? Math.max(data.size, 0.05) : 4.0;
  }
  function p2BrushJitter(data) {
    return p2Num(data && data.jitter) ? Math.max(data.jitter, 0) : 0;
  }
  function p2StrokePoints(data) {
    const array = data && data.points;
    if (!Array.isArray(array)) return null;
    const points = [];
    for (const item of array) {
      if (Array.isArray(item) && item.length >= 2) {
        if (!p2Num(item[0]) || !p2Num(item[1])) return null;
        points.push([item[0], item[1]]);
        continue;
      }
      if (!item || typeof item !== "object" || Array.isArray(item)) return null;
      if (!p2Num(item.x) || !p2Num(item.y)) return null;
      points.push([item.x, item.y]);
    }
    return points.length ? points : null;
  }
  function p2PairPoints(data) {
    const array = data && data.points;
    if (!Array.isArray(array)) return null;
    const points = [];
    for (const item of array) {
      if (!Array.isArray(item) || item.length < 2) continue;
      if (!p2Num(item[0]) || !p2Num(item[1])) continue;
      points.push([item[0], item[1]]);
    }
    return points.length ? points : null;
  }
  function p2FlattenPath(nodes, closed) {
    const parsed = [];
    for (const node of nodes) {
      if (!node || typeof node !== "object" || Array.isArray(node)) continue;
      if (!p2Num(node.x) || !p2Num(node.y)) continue;
      const handle = (key, index) => {
        const pair = node[key];
        return Array.isArray(pair) && p2Num(pair[index]) ? pair[index] : 0;
      };
      parsed.push([node.x, node.y, handle("in", 0), handle("in", 1), handle("out", 0), handle("out", 1)]);
    }
    if (parsed.length < 2) return parsed.map(([x, y]) => [x, y]);
    const segments = closed ? parsed.length : parsed.length - 1;
    const out = [];
    for (let index = 0; index < segments; index++) {
      const [ax, ay, , , aox, aoy] = parsed[index];
      const [bx, by, bix, biy] = parsed[(index + 1) % parsed.length];
      if (aox === 0 && aoy === 0 && bix === 0 && biy === 0) { out.push([ax, ay]); continue; }
      const c1x = ax + aox, c1y = ay + aoy, c2x = bx + bix, c2y = by + biy;
      for (let step = 0; step < 16; step++) {
        const t = step / 16, mt = 1 - t, t2 = t * t, t3 = t * t * t;
        const mt2 = mt * mt, mt3 = mt * mt * mt;
        out.push([
          mt3 * ax + 3 * mt2 * t * c1x + 3 * mt * t2 * c2x + t3 * bx,
          mt3 * ay + 3 * mt2 * t * c1y + 3 * mt * t2 * c2y + t3 * by,
        ]);
      }
    }
    if (closed) out.push([parsed[0][0], parsed[0][1]]);
    else out.push([parsed[parsed.length - 1][0], parsed[parsed.length - 1][1]]);
    return out;
  }
  function p2PathControlPoints(geometry) {
    const fillRule = geometry.fill_rule;
    if (fillRule !== undefined && fillRule !== null &&
        !(typeof fillRule === "string" && (fillRule === "evenodd" || fillRule === "nonzero"))) {
      return null;
    }
    const subpaths = geometry.subpaths;
    if (!Array.isArray(subpaths) || subpaths.length === 0) return null;
    const point = (value) => {
      if (!Array.isArray(value) || value.length !== 2) return null;
      if (!p2Num(value[0]) || !p2Num(value[1])) return null;
      return [value[0], value[1]];
    };
    const controls = [];
    for (const sub of subpaths) {
      if (!sub || typeof sub !== "object" || Array.isArray(sub)) return null;
      const start = point(sub.start);
      if (!start) return null;
      controls.push(start);
      if (sub.closed !== undefined && sub.closed !== null && typeof sub.closed !== "boolean") return null;
      if (!Array.isArray(sub.segments) || sub.segments.length === 0) return null;
      for (const seg of sub.segments) {
        if (!seg || typeof seg !== "object" || Array.isArray(seg)) return null;
        if (seg.op === "L") {
          const to = point(seg.to);
          if (!to) return null;
          controls.push(to);
        } else if (seg.op === "C") {
          const c1 = point(seg.c1), c2 = point(seg.c2), to = point(seg.to);
          if (!c1 || !c2 || !to) return null;
          controls.push(c1, c2, to);
        } else {
          return null;
        }
      }
    }
    return controls;
  }
  function p2BlobHashOk(value) {
    if (typeof value !== "string") return false;
    const index = value.lastIndexOf("sha256:");
    let candidate = index >= 0 ? "sha256:" + value.slice(index + 7) : value;
    candidate = candidate.split(/[?#&/]/)[0].slice(0, 71);
    if (candidate.length !== 71 || !candidate.startsWith("sha256:")) return false;
    return /^[0-9a-fA-F]{64}$/.test(candidate.slice(7));
  }
  function p2TextureUsable(texture) {
    if (!texture || typeof texture !== "object" || Array.isArray(texture)) return false;
    if (texture.type !== "bitmap") return false;
    if (!p2BlobHashOk(texture.blob_hash)) return false;
    const source = p2BboxFrom(texture.source);
    if (!source || source.w <= 0 || source.h <= 0) return false;
    const positiveInt = (value) => Number.isInteger(value) && value > 0;
    if (!positiveInt(texture.width) || !positiveInt(texture.height)) return false;
    if (texture.jitter !== undefined) {
      if (!p2Num(texture.jitter) || texture.jitter < 0 || texture.jitter > 1) return false;
    }
    if (texture.mode !== undefined && texture.mode !== null &&
        texture.mode !== "tile" && texture.mode !== "patch") return false;
    const u = (value, fallback) => (Number.isInteger(value) && value >= 0 ? value : fallback);
    const patch = u(texture.patch, 24);
    const overlap = u(texture.overlap, 6);
    const candidates = u(texture.candidates, 200);
    if (patch < 4 || patch > 256) return false;
    if (overlap >= patch) return false;
    if (candidates < 1 || candidates > 4096) return false;
    if (texture.seam !== undefined && texture.seam !== null &&
        texture.seam !== "linear" && texture.seam !== "min_error") return false;
    const ramp = texture.brightness_ramp;
    if (ramp !== undefined && ramp !== null) {
      if (typeof ramp !== "object" || Array.isArray(ramp)) return false;
      if (ramp.axis !== undefined && ramp.axis !== "x" && ramp.axis !== "y") return false;
      for (const key of ["at_start", "at_end"]) {
        if (ramp[key] === undefined) continue;
        if (!p2Num(ramp[key]) || ramp[key] < 0 || ramp[key] > 255) return false;
      }
    }
    return true;
  }
  function p2ParsePrimitive(type, data) {
    const d = (data && typeof data === "object" && !Array.isArray(data)) ? data : {};
    if (type === "stroke") {
      const points = p2StrokePoints(d);
      if (!points) return null;
      return { t: "stroke", points, size: p2BrushSize(d), jitter: p2BrushJitter(d) };
    }
    if (type === "path") {
      if (!Array.isArray(d.nodes)) return null;
      const points = p2FlattenPath(d.nodes, d.closed === true);
      if (points.length < 2) return null;
      return { t: "stroke", points, size: p2BrushSize(d), jitter: p2BrushJitter(d) };
    }
    if (type === "shape") {
      const geometry = (d.geometry && typeof d.geometry === "object" && !Array.isArray(d.geometry))
        ? d.geometry : null;
      const g = (key) => (geometry ? geometry[key] : undefined);
      let kind = "rect";
      let pathCtrl = null;
      if (g("kind") === "ellipse") kind = "ellipse";
      else if (g("kind") === "polygon") kind = "polygon";
      else if (g("kind") === "path") {
        pathCtrl = p2PathControlPoints(geometry);
        if (!pathCtrl) return null;
        kind = "path";
      }
      let bbox = p2BboxFrom(g("bbox"));
      if (!bbox) {
        const flat = [g("x"), g("y"), g("w"), g("h")];
        if (flat.every(p2Num)) bbox = { x: flat[0], y: flat[1], w: flat[2], h: flat[3] };
      }
      if (!bbox) bbox = p2BboxFrom(d.bbox);
      if (!bbox) bbox = { x: 0, y: 0, w: 0, h: 0 };
      if (kind === "path" && bbox.w <= 0 && bbox.h <= 0 && pathCtrl.length) {
        const mm = p2PointsMinMax(pathCtrl);
        if (mm) bbox = { x: mm[0], y: mm[1], w: mm[2] - mm[0], h: mm[3] - mm[1] };
      }
      const points = [];
      if (Array.isArray(g("points"))) {
        for (const item of g("points")) {
          if (Array.isArray(item) && item.length >= 2 && p2Num(item[0]) && p2Num(item[1])) {
            points.push([item[0], item[1]]);
          }
        }
      }
      if (d.texture !== undefined && d.texture !== null && !p2TextureUsable(d.texture)) return null;
      const strokeWidth = p2Num(d.stroke_width) ? Math.max(d.stroke_width, 0) : 0;
      return { t: "shape", kind, bbox, points, pathCtrl, strokeWidth };
    }
    if (type === "text") {
      const position = (() => {
        if (d.position !== undefined) {
          if (Array.isArray(d.position)) {
            return [p2Num(d.position[0]) ? d.position[0] : 0, p2Num(d.position[1]) ? d.position[1] : 0];
          }
          if (d.position !== null && typeof d.position === "object") {
            return [p2Num(d.position.x) ? d.position.x : 0, p2Num(d.position.y) ? d.position.y : 0];
          }
          return [0, 0];
        }
        const bbox = p2BboxFrom(d.bbox);
        if (bbox) return [bbox.x, bbox.y];
        return [0, 0];
      })();
      return {
        t: "text",
        text: typeof d.text === "string" ? d.text : "",
        size: p2Num(d.size) ? Math.max(d.size, 1) : 24,
        position,
      };
    }
    if (type === "retouch") {
      const points = p2PairPoints(d);
      if (!points) return null;
      return {
        t: "retouch", points,
        size: p2Num(d.size) ? d.size : 24,
        jitter: p2Num(d.jitter) ? d.jitter : 0,
      };
    }
    if (type === "liquify") {
      const points = p2PairPoints(d);
      if (!points) return null;
      const rawMode = d.liquify_type !== undefined ? d.liquify_type : d.mode;
      const mode = typeof rawMode === "string" ? rawMode : "push";
      if (mode !== "push" && mode !== "twirl" && mode !== "pinch") return null;
      const direction = Array.isArray(d.direction) ? d.direction : [];
      const dx = p2Num(direction[0]) ? direction[0] : 0;
      const dy = p2Num(direction[1]) ? direction[1] : 0;
      if (mode === "push" && dx === 0 && dy === 0) return null;
      return {
        t: "liquify", points,
        size: p2Num(d.size) ? d.size : 80,
        strength: p2Num(d.strength) ? d.strength : 0.5,
      };
    }
    if (type === "raster_patch") {
      const bitmap = (d.bitmap && typeof d.bitmap === "object" && !Array.isArray(d.bitmap)) ? d.bitmap : null;
      if (!bitmap || !p2BlobHashOk(bitmap.blob_hash)) return null;
      if (d.raw_develop !== undefined && d.raw_develop !== null &&
          (typeof d.raw_develop !== "object" || Array.isArray(d.raw_develop))) return null;
      const region = p2BboxFrom(d.region);
      const asU32 = (value) => (Number.isInteger(value) && value >= 0 ? value : null);
      const width = asU32(d.width) ?? (region ? Math.max(Math.trunc(region.w), 0) : 0);
      const height = asU32(d.height) ?? (region ? Math.max(Math.trunc(region.h), 0) : 0);
      if (!width || !height) return null;
      return { t: "raster", width, height, offset: region ? [region.x, region.y] : [0, 0] };
    }
    if (type === "adjustment" || type === "filter") {
      const key = type === "adjustment" ? "adjustment_type" : "filter_name";
      const name = typeof d[key] === "string" ? d[key] : "";
      return name ? { t: "adjust" } : null;
    }
    return null;
  }
  function p2PointsMinMax(points) {
    if (!points.length) return null;
    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    for (const [x, y] of points) {
      minX = Math.min(minX, x); minY = Math.min(minY, y);
      maxX = Math.max(maxX, x); maxY = Math.max(maxY, y);
    }
    if (!Number.isFinite(minX)) return null;
    return [minX, minY, maxX, maxY];
  }
  function p2TransformPrimitive(primitive, transform) {
    if (!primitive || p2IsIdentityMatrix(transform)) return primitive;
    const map = (x, y) => p2ApplyPoint(transform, x, y);
    if (primitive.t === "stroke" || primitive.t === "retouch") {
      primitive.points = primitive.points.map(([x, y]) => map(x, y));
    } else if (primitive.t === "shape") {
      const b = primitive.bbox;
      const [x0, y0] = map(b.x, b.y);
      const [x1, y1] = map(b.x + b.w, b.y + b.h);
      let w = Math.max(Math.abs(x1 - x0), Math.abs(Math.min(b.w, 0)));
      let h = Math.max(Math.abs(y1 - y0), Math.abs(Math.min(b.h, 0)));
      if (w === 0) w = Math.abs(x1 - x0);
      if (h === 0) h = Math.abs(y1 - y0);
      primitive.bbox = { x: Math.min(x0, x1), y: Math.min(y0, y1), w, h };
      primitive.points = primitive.points.map(([x, y]) => map(x, y));
      if (primitive.pathCtrl) primitive.pathCtrl = primitive.pathCtrl.map(([x, y]) => map(x, y));
    } else if (primitive.t === "text") {
      primitive.position = map(primitive.position[0], primitive.position[1]);
    } else if (primitive.t === "raster") {
      primitive.offset = map(primitive.offset[0], primitive.offset[1]);
    }
    return primitive;
  }
  function p2MeasureSized(text, size) {
    const chars = [...text];
    const isControl = (code) => code < 0x20 || (code >= 0x7f && code <= 0x9f);
    const usesAtlas = chars.some((ch) => {
      const code = ch.codePointAt(0);
      return !isControl(code) && !(code >= 0x20 && code <= 0x7e);
    });
    if (!usesAtlas) {
      const scale = Math.min(Math.max(Math.round(Math.max(size, 1) / 7), 1), 64);
      let lines = 0, widest = 0;
      for (const line of text.split("\n")) {
        lines += 1;
        const count = [...line].length;
        if (count > 0) widest = Math.max(widest, count * 5 * scale);
      }
      const ink = 7 * scale;
      return [widest, (lines - 1) * (ink + scale) + ink];
    }
    const scale = Math.min(Math.max(Math.round(Math.max(size, 1) / 16), 1), 64);
    const cell = 16 * scale;
    const split = text.split("\n");
    let widest = 0;
    for (const line of split) widest = Math.max(widest, [...line].length * cell);
    return [widest, cell * split.length + scale * (split.length - 1)];
  }
  function p2PrimitiveBBox(primitive) {
    if (!primitive) return null;
    if (primitive.t === "text") {
      const [width, height] = p2MeasureSized(primitive.text, primitive.size);
      return { x: primitive.position[0], y: primitive.position[1], w: width, h: height };
    }
    if (primitive.t === "liquify") {
      const mm = p2PointsMinMax(primitive.points);
      if (!mm) return null;
      const reach = primitive.size / 2 + Math.min(Math.max(Math.abs(primitive.strength), 0), 2) * primitive.size;
      return { x: mm[0] - reach, y: mm[1] - reach,
               w: (mm[2] - mm[0]) + reach * 2, h: (mm[3] - mm[1]) + reach * 2 };
    }
    if (primitive.t === "retouch" || primitive.t === "stroke") {
      const mm = p2PointsMinMax(primitive.points);
      if (!mm) return null;
      const margin = primitive.size / 2 + primitive.jitter;
      return { x: mm[0] - margin, y: mm[1] - margin,
               w: (mm[2] - mm[0]) + margin * 2, h: (mm[3] - mm[1]) + margin * 2 };
    }
    if (primitive.t === "shape") {
      let base = primitive.bbox;
      if (primitive.kind === "path" && primitive.pathCtrl && primitive.pathCtrl.length) {
        const mm = p2PointsMinMax(primitive.pathCtrl);
        if (mm) base = { x: mm[0], y: mm[1], w: mm[2] - mm[0], h: mm[3] - mm[1] };
      } else if (primitive.kind === "polygon" && primitive.points.length) {
        const mm = p2PointsMinMax(primitive.points);
        if (mm) base = { x: mm[0], y: mm[1], w: mm[2] - mm[0], h: mm[3] - mm[1] };
      }
      const margin = primitive.strokeWidth / 2;
      return { x: base.x - margin, y: base.y - margin,
               w: base.w + margin * 2, h: base.h + margin * 2 };
    }
    if (primitive.t === "raster") {
      return { x: primitive.offset[0], y: primitive.offset[1], w: primitive.width, h: primitive.height };
    }
    if (primitive.t === "adjust") return { x: 0, y: 0, w: 0, h: 0 };
    return null;
  }
  function p2ResolveInstance(rows, view, layers, neutral) {
    let composed = view.transform;
    const data = p2EffectiveData(view);
    const override = data.override;
    if (override && typeof override === "object" && override.transform !== undefined) {
      composed = p2ComposeTransforms(p2TransformFromJson(override.transform), composed);
    }
    if (data.sync_policy === "none") {
      if (data.snapshot === undefined || data.snapshot === null) return null;
      const snapshotTransform = data.snapshot_transform !== undefined
        ? p2TransformFromJson(data.snapshot_transform) : p2TransformFromJson(null);
      return { data: data.snapshot, transform: p2ComposeTransforms(composed, snapshotTransform) };
    }
    let cursor = view;
    for (let depth = 0; depth < 64; depth++) {
      const cursorData = p2EffectiveData(cursor);
      const masterRef = cursorData.master_ref;
      const masterId = masterRef && typeof masterRef === "object" &&
        typeof masterRef.object_id === "string" ? masterRef.object_id : null;
      if (!masterId) return null;
      if (masterRef.local_transform !== undefined) {
        composed = p2ComposeTransforms(p2TransformFromJson(masterRef.local_transform), composed);
      }
      const master = p2ObjectView(rows, masterId);
      if (!master.found || neutral.has(master.__create_id)) return null;
      if (p2ObjectDeath(layers, master).deleted) return null;
      if (master.type === "instance") {
        composed = p2ComposeTransforms(master.transform, composed);
        cursor = master;
        continue;
      }
      return { data: p2EffectiveData(master), transform: p2ComposeTransforms(master.transform, composed) };
    }
    return null;
  }
  function p2ResolvedMaster(rows, view, layers, neutral) {
    let cursor = view;
    for (let depth = 0; depth < 64; depth++) {
      const data = p2EffectiveData(cursor);
      const ref = data.master_ref;
      const masterId = ref && typeof ref === "object" &&
        typeof ref.object_id === "string" ? ref.object_id : null;
      if (!masterId) return null;
      const master = p2ObjectView(rows, masterId);
      if (!master.found || neutral.has(master.__create_id)) return null;
      if (p2ObjectDeath(layers, master).deleted) return null;
      if (master.type === "instance") { cursor = master; continue; }
      return master;
    }
    return null;
  }
  function p2ObjectBBox(rows, view, layers, neutral) {
    if (view.type !== "instance") {
      const primitive = p2ParsePrimitive(view.type, p2EffectiveData(view));
      return p2PrimitiveBBox(p2TransformPrimitive(primitive, view.transform));
    }
    const resolved = p2ResolveInstance(rows, view, layers, neutral);
    if (!resolved) return null;
    const master = p2ResolvedMaster(rows, view, layers, neutral);
    const primitive = p2ParsePrimitive("shape", master ? p2EffectiveData(master) : p2EffectiveData(view));
    return p2PrimitiveBBox(p2TransformPrimitive(primitive, resolved.transform));
  }
  const P2_TRANSFORM_PARAMS = [
    ["object_id", "string", true],
    ["rotate", "object", false],
    ["scale", "object", false],
    ["translate", "object", false],
    ["anchor", "object", false],
    ["compose", "boolean", false],
    ["allow_non_uniform_scale", "boolean", false],
  ];
  const P2_FRAMEWORK_PARAMS = ["doc_id", "actor", "session"];
  const P2_SERVER_TYPE_NAME = {
    stroke: "stroke", shape: "shape", text: "text", adjustment: "adjustment",
    filter: "filter", raster_patch: "rasterpatch", retouch: "retouch",
    liquify: "liquify", instance: "instance", group: "group", path: "path",
  };
  function p2TransformArgError(body) {
    const object = (body && typeof body === "object" && !Array.isArray(body)) ? body : {};
    for (const key of Object.keys(object)) {
      if (P2_FRAMEWORK_PARAMS.includes(key)) continue;
      if (!P2_TRANSFORM_PARAMS.some(([name]) => name === key)) {
        return "transform_object 不接受参数 " + key + "（拼写错误？）；可用参数：" +
          P2_TRANSFORM_PARAMS.map(([name]) => name).join(", ") +
          "；框架级参数：" + P2_FRAMEWORK_PARAMS.join(", ");
      }
    }
    for (const [name, kind, required] of P2_TRANSFORM_PARAMS) {
      const value = object[name];
      if (value === undefined) {
        if (required) return "缺少必填参数 " + name;
        continue;
      }
      if (value === null && !required) continue;
      const matches = kind === "string" ? typeof value === "string"
        : kind === "object" ? (value !== null && typeof value === "object" && !Array.isArray(value))
        : kind === "boolean" ? typeof value === "boolean"
        : true;
      if (!matches) return "参数 " + name + " 类型应为 " + kind + "，实际为 " + p2JsonTypeName(value);
    }
    return null;
  }
  function p2ObjectView(rows, objectId) {
    rows = p2StateWindow(rows); // 跳变窗口内折叠 ✓（`create`／属性／墓碑都只看状态里的原子 ✓）
    let create = null;
    let createSeq = null;
    const props = {};
    let supersededData = null;
    const tombstoneIds = [];
    let reorderZ = null;
    const moveOps = [];
    let createAt = -1;
    const neutralEarly = p2Neutralized(rows);
    for (let ri = 0; ri < rows.length; ri++) {
      const r = rows[ri];
      const a = (r && r.atom) || {};
      const pl = a.payload || {};
      if (P2_OBJECT_CREATE_KINDS.has(a.kind) && pl.object_id === objectId && !create) {
        create = a;
        createSeq = typeof r.seq === "number" ? r.seq : null;
        createAt = ri;
      }
      else if (a.kind === "set_property" && pl.object_id === objectId
               && !neutralEarly.has(a.id)) {
        props[pl.key] = pl.value;
        if (pl.key === "transform" && !neutralEarly.has(a.id)) {
          moveOps.push({ pl: { transform: pl.value }, at: ri });
        }
      }
      else if (a.kind === "supersede" && pl.object_id === objectId
               && !neutralEarly.has(a.id)) supersededData = pl.data;
      else if (a.kind === "tombstone" && pl.object_id === objectId) tombstoneIds.push(a.id);
      else if ((a.kind === "move" || a.kind === "transform") && pl.object_id === objectId) {
        if (!neutralEarly.has(a.id)) moveOps.push({ pl, at: ri });
      }
      else if (a.kind === "reorder_objects" && Array.isArray(pl.order) && pl.order.indexOf(objectId) >= 0) {
        if (!neutralEarly.has(a.id)) reorderZ = pl.order.indexOf(objectId);
      }
    }
    if (!create) return { found: false };
    const neutral = neutralEarly; // **同一份失效集只算一次 ✓**（一个事实一处来源 ✓）
    const cpl = create.payload || {};
    let transform = p2TransformFromPayload(cpl);
    for (const op of moveOps) {
      if (op.at < createAt) continue;
      const pl = op.pl;
      if (pl.delta && typeof pl.delta === "object") {
        const dx = Number(pl.delta.dx), dy = Number(pl.delta.dy);
        transform.matrix[4] += Number.isFinite(dx) ? dx : 0;
        transform.matrix[5] += Number.isFinite(dy) ? dy : 0;
      } else if (pl.transform !== undefined) {
        transform = p2TransformFromPayload(pl);
      }
    }
    const view = {
      found: true,
      object_id: objectId,
      __create_id: create.id,
      __create_seq: createSeq,
      layer_id: props.layer_id !== undefined ? props.layer_id : (cpl.layer_id ?? null),
      type: props.type !== undefined ? props.type : (cpl.type ?? null),
      data: supersededData !== null && supersededData !== undefined
              ? supersededData
              : p2ObjectData(cpl),
      transform,
      __props: props,
      visible: props.visible ?? null,
      enabled: props.enabled !== undefined ? props.enabled
        : (cpl.enabled !== undefined ? cpl.enabled : true),
      locked: props.locked ?? null,
      z_index: props.z_index !== undefined ? props.z_index
        : (reorderZ !== null ? reorderZ : (cpl.z_index ?? null)),
      metadata: props.metadata ?? null,
      tombstone_ids: tombstoneIds,
      deleted: tombstoneIds.some((id) => !neutral.has(id)),
      __deleted_by: (() => {
        const live = tombstoneIds.filter((id) => !neutral.has(id));
        return live.length ? live[live.length - 1] : null;
      })(),
    };
    view.members = view.data && view.data.members !== undefined ? view.data.members : null;
    if (props.members !== undefined) view.members = props.members;
    view.group_transform = view.data && view.data.group_transform ? view.data.group_transform : null;
    if (props.group_transform !== undefined) view.group_transform = props.group_transform;
    view.master_ref = props.master_ref !== undefined ? props.master_ref
      : (view.data && view.data.master_ref ? view.data.master_ref : null);
    view.local_transform = view.master_ref && view.master_ref.local_transform
      ? view.master_ref.local_transform : null;
    return view;
  }
  function __p2Alive(rows, view, layers, neutral) {
    if (view.found !== true || !view.__create_id) return false;
    const n = neutral || p2Neutralized(rows);
    if (n.has(view.__create_id)) return false;
    const ls = layers || p2PresetLayers(rows, n);
    return !p2ObjectDeath(ls, view).deleted;
  }
  function p2ObjectSummaries(rows, opts) {
    rows = p2StateWindow(rows);
    const o = opts || {};
    const layerFilter = typeof o.layerFilter === "string" && o.layerFilter ? o.layerFilter : null;
    const typeFilter = typeof o.typeFilter === "string" && o.typeFilter ? o.typeFilter : null;
    const includeHidden = o.includeHidden === true; // 缺省 false（照 `unwrap_or(false)` ✓）
    const cmpId = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
    const neutral = p2Neutralized(rows);
    const layers = p2PresetLayers(rows, neutral);
    const seen = new Set();
    const objects = [];
    for (const r of rows) {
      const a = (r && r.atom) || {};
      const id = a.payload && a.payload.object_id;
      if (typeof id !== "string" || !id || seen.has(id)) continue; // **按 object_id 去重 ✗**
      seen.add(id);
      const v = p2ObjectView(rows, id);
      if (!__p2Alive(rows, v, layers, neutral)) continue;            // 只列存活对象 ✗
      if (layerFilter !== null && v.layer_id !== layerFilter) continue;
      if (typeFilter !== null && v.type !== typeFilter) continue;
      const hidden = (v.visible === false);                          // `null`＝从未设＝可见 ✓
      if (!includeHidden && hidden) continue;
      const medium = (v.data && v.data.medium)
        || (v.data && v.data.source && v.data.source.medium) || null;
      const region = v.data && v.data.region;
      const geomBox = v.data && v.data.geometry ? v.data.geometry.bbox : null;
      const num = (value) => typeof value === "number" && Number.isFinite(value);
      let bbox = null;
      if (region && num(region.x) && num(region.y) && num(region.w) && num(region.h)) {
        bbox = [region.x, region.y, region.w, region.h];
      } else if (Array.isArray(geomBox) && geomBox.length >= 4 && geomBox.slice(0, 4).every(num)) {
        bbox = geomBox.slice(0, 4);
      } else if (geomBox && num(geomBox.x) && num(geomBox.y) && num(geomBox.w) && num(geomBox.h)) {
        bbox = [geomBox.x, geomBox.y, geomBox.w, geomBox.h];
      } else if (Array.isArray(v.data && v.data.bbox) && v.data.bbox.length >= 4
                 && v.data.bbox.slice(0, 4).every(num)) {
        bbox = v.data.bbox.slice(0, 4);
      }
      if (bbox && v.transform && Array.isArray(v.transform.matrix) && v.transform.matrix.length === 6) {
        const [a, b, c, d, e, f] = v.transform.matrix;
        const [px, py] = Array.isArray(v.transform.pivot) ? v.transform.pivot : [0, 0];
        const corners = [[bbox[0], bbox[1]], [bbox[0] + bbox[2], bbox[1]],
                         [bbox[0], bbox[1] + bbox[3]], [bbox[0] + bbox[2], bbox[1] + bbox[3]]]
          .map(([x, y]) => {
            const dx = x - px, dy = y - py;
            return [a * dx + c * dy + e + px, b * dx + d * dy + f + py];
          });
        const xs = corners.map((point) => point[0]);
        const ys = corners.map((point) => point[1]);
        const minX = Math.min(...xs), minY = Math.min(...ys);
        bbox = [minX, minY, Math.max(...xs) - minX, Math.max(...ys) - minY];
      }
      objects.push({
        object_id: id,
        layer_id: v.layer_id ?? null,
        type: v.type ?? null,
        visible: !hidden,
        enabled: v.enabled !== false,
        locked: v.locked === true,
        z_index: v.z_index ?? 0,
        medium,
        ...(bbox ? { bbox } : {}),
      });
    }
    objects.sort((a, b) => cmpId(String(a.layer_id), String(b.layer_id))
      || (a.z_index - b.z_index)
      || cmpId(String(a.object_id), String(b.object_id)));
    return objects;
  }
  function p2StateObjectIds(rows, neutral) {
    rows = p2StateWindow(rows); // 跳变窗口内 ✓（被跳过的「建对象」不在状态里 ✓）
    const created = new Map();
    for (const r of rows) {
      const a = (r && r.atom) || {};
      const pl = a.payload || {};
      if (!P2_OBJECT_CREATE_KINDS.has(a.kind)) continue;
      if (typeof pl.object_id !== "string" || !pl.object_id) continue;
      if (!created.has(pl.object_id)) created.set(pl.object_id, a.id);
    }
    return [...created.entries()]
      .filter(([, atomId]) => !neutral.has(atomId))
      .map(([objectId]) => objectId)
      .sort();
  }
  function p2PresetLayers(rows, neutral) {
    rows = p2StateWindow(rows); // 跳变窗口内折叠 ✓（层创建／墓碑／父链都只看状态里的原子 ✓）
    const seen = new Map();
    let order = 0;
    for (const r of rows || []) {
      order += 1;
      const a = (r && r.atom) || {};
      const pl = a.payload || {};
      if (a.kind === "create_document") {
        if (!seen.has("layer_default")) {
          seen.set("layer_default", { created_id: a.id, tombstones: [], parent: null,
                                      name: "图层 1" });
        }
      } else if (a.kind === "create_layer") {
        const id = (typeof pl.layer_id === "string" && pl.layer_id) ||
                   (typeof a.layer_id === "string" && a.layer_id) || null;
        if (id && !seen.has(id)) {
          seen.set(id, { created_id: a.id, tombstones: [],
                         parent: typeof pl.parent_id === "string" && pl.parent_id ? pl.parent_id : null,
                         name: typeof pl.name === "string" ? pl.name
                              : (typeof a.name === "string" ? a.name : id) });
        }
      } else if (a.kind === "tombstone" && !pl.object_id &&
                 typeof pl.layer_id === "string" && seen.has(pl.layer_id)) {
        seen.get(pl.layer_id).tombstones.push({ id: a.id, order });
      } else if (a.kind === "set_property" && pl.key === "parent_id" &&
                 typeof pl.layer_id === "string" && seen.has(pl.layer_id)) {
        seen.get(pl.layer_id).parent =
          typeof pl.value === "string" && pl.value ? pl.value : null;
      } else if (a.kind === "set_property" && pl.key === "name" &&
                 typeof pl.layer_id === "string" && seen.has(pl.layer_id)) {
        if (typeof pl.value === "string") seen.get(pl.layer_id).name = pl.value;
      }
    }
    const inState = new Map();
    for (const [id, rec] of seen) {
      if (neutral.has(rec.created_id)) continue; // 创建被撤 ⇒ 状态里没有这一层 ✓
      inState.set(id, rec);
    }
    const layers = new Map();
    for (const id of inState.keys()) {
      let best = null;
      const visited = new Set();
      let cursor = id;
      while (typeof cursor === "string" && cursor && !visited.has(cursor)) {
        visited.add(cursor);
        const up = inState.get(cursor);
        if (!up) break; // 祖先不在状态里 ⇒ 折叠不会经它级联 ✓
        for (const t of up.tombstones) {
          if (neutral.has(t.id)) continue; // 该删除已被撤销（redo 过 `reapply` ⇒ 生效集已含）✓
          if (!best || t.order < best.order) best = t;
        }
        cursor = up.parent;
      }
      layers.set(id, { alive: !best, deleted_by: best ? best.id : null,
                       name: inState.get(id).name });
    }
    return layers;
  }

  function p2LayerRenderProps(rows) {
    rows = p2StateWindow(rows);
    const neutral = p2Neutralized(rows);
    const live = p2PresetLayers(rows, neutral);
    const props = new Map();
    const base = () => ({ visible: true, opacity: 1, clipping_mask: false, parent_id: null });
    for (const r of rows) {
      const a = (r && r.atom) || {};
      const pl = a.payload || {};
      if (a.kind === "create_document") {
        if (!props.has("layer_default")) props.set("layer_default", base());
        continue;
      }
      if (a.kind === "create_layer") {
        const id = (typeof pl.layer_id === "string" && pl.layer_id) ||
                   (typeof a.layer_id === "string" && a.layer_id) || null;
        if (!id || props.has(id)) continue;
        props.set(id, {
          visible: typeof pl.visible === "boolean" ? pl.visible : true,
          opacity: typeof pl.opacity === "number" && Number.isFinite(pl.opacity) ? pl.opacity : 1,
          clipping_mask: pl.clipping_mask === true,
          parent_id: typeof pl.parent_id === "string" && pl.parent_id ? pl.parent_id : null,
        });
        continue;
      }
      if (a.kind === "set_property" && !pl.object_id &&
          typeof pl.layer_id === "string" && typeof pl.key === "string") {
        const p = props.get(pl.layer_id);
        if (!p) continue;
        if (pl.key === "visible" && typeof pl.value === "boolean") p.visible = pl.value;
        else if (pl.key === "opacity" && typeof pl.value === "number" && Number.isFinite(pl.value)) p.opacity = pl.value;
        else if (pl.key === "clipping_mask" && typeof pl.value === "boolean") p.clipping_mask = pl.value;
        else if (pl.key === "parent_id") {
          p.parent_id = typeof pl.value === "string" && pl.value ? pl.value : null;
        }
      }
    }
    for (const id of [...props.keys()]) {
      const l = live.get(id);
      if (!l) { props.delete(id); continue; } // 创建被 revert ⇒ 状态里没有这一层 ✓
      props.get(id).alive = l.alive;
      props.get(id).deleted_by = l.deleted_by;
    }
    return props;
  }

  function p2LayerTypeOf(rows, layerId) {
    let type = layerId === "layer_default" ? "raster" : null;
    for (const r of rows || []) {
      const a = (r && r.atom) || {};
      if (a.kind !== "create_layer") continue;
      const pl = a.payload || {};
      const id = (typeof pl.layer_id === "string" && pl.layer_id) ||
                 (typeof a.layer_id === "string" && a.layer_id) || null;
      if (id !== layerId) continue;
      type = typeof pl.type === "string" && pl.type ? pl.type : "raster";
    }
    return type || "raster";
  }

  function p2ObjectDeath(layers, view) {
    if (view.deleted === true) return { deleted: true, by: view.__deleted_by, cascade: false };
    const layerId = typeof view.layer_id === "string" && view.layer_id ? view.layer_id : null;
    const layer = layerId && layers.has(layerId) ? layers.get(layerId) : null;
    if (!layer || !layer.alive) {
      return { deleted: true, by: layer && layer.deleted_by ? layer.deleted_by : null, cascade: true };
    }
    return { deleted: false, by: null, cascade: false };
  }

  function p2PresetSlot(rows, layers, neutral, objectId) {
    const view = p2ObjectView(rows, objectId);
    if (!view.found || neutral.has(view.__create_id)) {
      return { slot: "free", view: null, dead_by: null, cascade: false };
    }
    const death = p2ObjectDeath(layers, view);
    if (!death.deleted) return { slot: "alive", view, dead_by: null, cascade: false };
    return { slot: "tombstoned", view, dead_by: death.by, cascade: death.cascade };
  }

  function p2PropertyValueError(payload) {
    const key = payload && payload.key;
    const value = payload && Object.prototype.hasOwnProperty.call(payload, "value")
      ? payload.value : null;
    const reject = (expect) => `set_property(key=${key}) 的值不合法：需要${expect}，收到 `
      + `${JSON.stringify(value)} —— 拒绝静默保持旧值或取默认（第 1440 轮）`;
    if (key === "visible" || key === "locked" || key === "alpha_lock"
        || key === "clipping_mask" || key === "enabled") {
      if (typeof value !== "boolean") return reject("布尔");
    } else if (key === "z_index") {
      if (!(typeof value === "number" && Number.isInteger(value)
            && Math.abs(value) <= 9223372036854775807)) return reject("整数");
    } else if (key === "opacity") {
      if (typeof value !== "number") return reject("数值");
    } else if (key === "type") {
      const objectSide = Object.prototype.hasOwnProperty.call(payload || {}, "object_id");
      const known = objectSide
        ? ["stroke", "shape", "text", "adjustment", "filter", "raster_patch", "retouch",
           "liquify", "instance", "group", "path"]
        : ["raster", "vector", "layer_group", "mask"];
      if (typeof value !== "string" || !known.includes(value)) {
        return reject(objectSide ? "已知对象类型字符串" : "已知图层类型字符串");
      }
    }
    return null;
  }

  function p2RefGuard(rows, layers, neutral, kind, payload, regions, atomId) {
    const MUST_EXIST_OBJECT = new Set(["supersede", "move", "transform", "set_property", "tombstone"]);
    const objectId = typeof payload.object_id === "string" ? payload.object_id : null;
    if (objectId !== null && (kind === "create_object" || kind === "import_image")) {
      if (p2ObjectView(rows, objectId).found === true) {
        return { status: 409, code: "precondition_failed",
                 detail: `对象 ${objectId} 已存在`, extra: { object_id: objectId } };
      }
    }
    if (objectId !== null && MUST_EXIST_OBJECT.has(kind)) {
      const ids = p2StateObjectIds(rows, neutral);
      const view = p2ObjectView(rows, objectId);
      if (!view.found || neutral.has(view.__create_id)) {
        return { status: 404, code: "reference_not_found",
                 detail: p2ObjectMissingMessage(ids, objectId), extra: { object_id: objectId } };
      }
      const death = p2ObjectDeath(layers, view);
      if (death.deleted) {
        return { status: 409, code: "precondition_failed",
                 detail: `对象 ${objectId} 已被 tombstone，${kind} 被拒绝`, extra: { object_id: objectId } };
      }
    }
    if (kind === "set_property" && typeof payload.value === "string"
        && (payload.key === "layer_id" || payload.key === "parent_id")) {
      const ref = payload.value;
      const layer = layers.has(ref) ? layers.get(ref) : null;
      if (!layer || !layer.alive) {
        return { status: 404, code: "reference_not_found",
                 detail: `set_property ${payload.key} 引用的实体 ${ref} 不存在或已删除`,
                 extra: atomId ? { atom_id: atomId } : null };
      }
    }
    if (kind === "set_property" && regions && typeof payload.value === "string"
        && (payload.key === "mask_id" || payload.key === "style_id")) {
      const ref = payload.value;
      const table = payload.key === "mask_id" ? regions.masks : regions.styles;
      const rec = table.get(ref);
      if (!rec || rec.deleted) {
        return { status: 404, code: "reference_not_found",
                 detail: `set_property ${payload.key} 引用的实体 ${ref} 不存在或已删除`,
                 extra: atomId ? { atom_id: atomId } : null };
      }
    }
    const layerId = typeof payload.layer_id === "string" ? payload.layer_id : null;
    if (layerId !== null && kind !== "create_layer" && kind !== "create_document") {
      if (!layers.has(layerId)) {
        return { status: 404, code: "reference_not_found",
                 detail: p2LayerMissingMessage(layers, layerId), extra: { layer_id: layerId } };
      }
      if (!layers.get(layerId).alive) {
        return { status: 409, code: "precondition_failed",
                 detail: `图层 ${layerId} 已删除，${kind} 被拒绝`, extra: { layer_id: layerId } };
      }
    }
    return null;
  }
  function p2LayerLockInLog(rows, neutral, layerId) {
    if (typeof layerId !== "string" || !layerId) return false;
    let locked = false;
    for (const r of rows || []) {
      const a = (r && r.atom) || {};
      const pl = a.payload || {};
      if (a.kind === "set_property" && pl.layer_id === layerId && pl.key === "locked" &&
          typeof pl.value === "boolean" && !neutral.has(a.id)) locked = pl.value;
    }
    return locked;
  }
  function p2LockGuard(rows, atom) {
    const pl = (atom && atom.payload) || {};
    const objectId = typeof pl.object_id === "string" && pl.object_id ? pl.object_id : null;
    if (objectId === null) return null;
    if (atom.kind === "set_property" && (pl.key === "locked" || pl.key === "visible")) return null;
    const neutral = p2Neutralized(rows);
    const { layers } = p1LayerOrder(rows);
    const layerLocked = (layerId) => {
      if (typeof layerId !== "string" || !layerId) return false;
      const l = layers.get(layerId);
      return l ? l.locked === true : p2LayerLockInLog(rows, neutral, layerId);
    };
    const view = p2ObjectView(rows, objectId);
    if (view.found === true && !neutral.has(view.__create_id)) {
      const blocked = view.locked === true ? "对象自身已锁定"
        : (layerLocked(view.layer_id) ? "所在图层已锁定" : null);
      if (!blocked) return null;
      return { status: 403, code: "permission_denied",
               detail: `不能修改 ${objectId}：${blocked}（先解锁再操作；改 locked/visible 不受限制）`,
               extra: { object_id: objectId } };
    }
    if (!layerLocked(pl.layer_id)) return null;
    return { status: 403, code: "permission_denied",
             detail: `不能在锁定的图层 ${pl.layer_id} 上新建对象（先解锁）`,
             extra: { layer_id: pl.layer_id } };
  }
  function __p2CollectGestures(rows, wantAlive) {
    const neutral = p2Neutralized(rows);
    const layersCG = p2PresetLayers(rows, neutral);
    const aliveCache = new Map();
    const aliveOf = (oid) => {
      if (!aliveCache.has(oid)) {
        aliveCache.set(oid, __p2Alive(rows, p2ObjectView(rows, oid), layersCG, neutral));
      }
      return aliveCache.get(oid);
    };
    const gestures = [];
    let ignored = 0;
    for (let i = rows.length - 1; i >= 0; i--) {
      const a = (rows[i] && rows[i].atom) || {};
      if (a.kind === "create_document") continue;
      const pl = a.payload || {};
      let object = typeof pl.object_id === "string" && pl.object_id ? pl.object_id : null;
      if (object === null && a.kind === "update_mask") {
        if (typeof pl.mask_id === "string" && pl.mask_id) object = "mask:" + pl.mask_id;
      }
      if (object === null) { ignored++; continue; }
      const current = object.startsWith("mask:") ? !neutral.has(a.id) : aliveOf(object);
      if (current !== wantAlive) { ignored++; continue; }
      const entry = { seq: rows[i].seq, atom_id: a.id, kind: a.kind };
      const last = gestures[gestures.length - 1];
      if (last && last[0] === object) last[1].push(entry);
      else gestures.push([object, [entry]]);
    }
    return { gestures, ignored };
  }
  function p2History(rows, objectId) {
    const kinds = { create_object: 1, set_property: 1, supersede: 1,
                    move: 1, transform: 1, tombstone: 1 };
    const neutral = p2Neutralized(rows);
    const versions = [];
    for (const r of rows) {
      const a = (r && r.atom) || {};
      if (!kinds[a.kind]) continue;
      const pl = a.payload || {};
      if (pl.object_id !== objectId) continue;
      versions.push({ atom_id: a.id, kind: a.kind, seq: r.seq,
                      actor: a.actor, timestamp: a.timestamp,
                      reverted: neutral.has(a.id), payload: pl });
    }
    return versions;
  }
  function p2ToolFailure(status, code, detail, extra) {
    const context = { detail };
    if (extra) Object.assign(context, extra);
    return json({ ok: false, error: code, error_code: code, reason: detail,
                  context, retryable: false, server: false }, status);
  }
  function p2Bad(reason) {
    return p2ToolFailure(400, "invalid_argument", reason);
  }
  function p2ToolStatusOf(body) {
    if (!body || body.ok !== false) return 200;
    switch (body.error_code) {
      case "invalid_argument": return 400;
      case "permission_denied": return 403;
      case "reference_not_found": case "job_not_found": return 404;
      case "precondition_failed": case "conflict": case "busy": case "cancelled": return 409;
      case "resource_exhausted": case "degraded": return 503;
      case "job_pending": return 202;
      default: return 400;
    }
  }
  function p2Count(raw, key) {
    if (raw == null || raw === "") return { value: undefined };
    const n = Number(raw);
    if (!Number.isFinite(n) || !Number.isInteger(n) || n < 0) {
      return { error: p2Bad(`参数 ${key} 必须是不小于 0 的整数（它是计数／序号，不能是负数或小数），`
        + `得到 ${JSON.stringify(raw)}；要「从头开始」就**别传这个参数**（缺省即 0），传 0 也可以`) };
    }
    return { value: n };
  }
  function p2Missing(reason) {
    return p2ToolFailure(404, "reference_not_found", reason);
  }
  function p2Precon(reason) {
    return p2ToolFailure(409, "precondition_failed", reason);
  }
  async function p1ReadPreferences(dbHandle, reqBody) {
    const merged = { theme: "dark", locale: "zh-CN" };
    try {
      const all = await wrap(tx(dbHandle, "prefs", "readonly").getAll());
      for (const r of all || []) merged[r.key] = r.value;
    } catch (e) { /* **旧库没有 `prefs` 表 ⇒ 只给缺省 ✓**（**如实，不编造 ✓**） */ }
    const keys = reqBody && reqBody.keys;
    if (Array.isArray(keys)) {
      const picked = {};
      for (const k of keys) if (typeof k === "string" && k in merged) picked[k] = merged[k];
      return picked;
    }
    return merged;
  }
  function p2CheckRegionArgs(body, idKey, clone = null) {
    const id = body[idKey];
    if (typeof id !== "string" || !id) return { err: p2Bad(idKey + " 必填（字符串）") };
    const shape = (body.shape && typeof body.shape === "object") ? body.shape
      : (clone && clone.shape && typeof clone.shape === "object") ? clone.shape : body.shape;
    if (!shape || typeof shape !== "object" || typeof shape.kind !== "string") {
      return { err: p2Bad("shape 必须带 kind（rect/ellipse/polygon）"
                          + (clone ? "（或传 from_mask／from_selection 从已有实体克隆）" : "")) };
    }
    const featherRaw = body.feather !== undefined ? body.feather
      : (clone && typeof clone.feather === "number" ? clone.feather : 0);
    const feather = Number(featherRaw);
    if (!Number.isFinite(feather) || feather < 0 || feather > 512) {
      return { err: p2Bad("feather 必须在 [0, 512] 内，得到 " + featherRaw) };
    }
    const mode = body.mode !== undefined ? String(body.mode) : "new";
    if (["new", "add", "subtract", "intersect"].indexOf(mode) < 0) {
      return { err: p2Bad("mode 必须是 new/add/subtract/intersect，得到 " + mode) };
    }
    const payload = {};
    payload[idKey] = id;
    payload.shape = shape;
    payload.feather = feather;
    payload.mode = mode;
    payload.invert = typeof body.invert === "boolean" ? body.invert
      : (clone ? clone.invert === true : false);
    if (typeof body.linked_layer === "string") payload.linked_layer = body.linked_layer;
    return { payload };
  }
  const p2bOpen = new Map(); // key: doc::session → { changeset_id, transaction }
  let p2bIdSeq = 0;
  const p2bAnnMem = new Map(); // key: doc → { order, versions }
  const p2bAnnSaveState = new Map(); // key: doc → { persisted, reason }
  const __CROCKFORD32 = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  function p2Ulid() {
    let t = Date.now(), time = "";
    for (let i = 0; i < 10; i++) { time = __CROCKFORD32[t % 32] + time; t = Math.floor(t / 32); }
    let rand = "";
    for (let i = 0; i < 16; i++) rand += __CROCKFORD32[Math.floor(Math.random() * 32)];
    return time + rand;
  }
  function p2bScopesConflict(patchA, patchB) {
    return p2ScopesConflict(p2SuggestionScope(patchA), p2SuggestionScope(patchB));
  }

  async function localDispatch(req) {
    const url = new URL(req.url, location.origin);
    const rawPath = url.pathname;
    const p2Norm = rawPath.length > 1 && rawPath.endsWith("/") ? rawPath.slice(0, -1) : rawPath;
    const path = p2Norm === "/api/tools/undo" ? "/api/tools/undo_last"
      : p2Norm === "/api/tools/redo" ? "/api/tools/redo_last"
      : p2Norm === "/api/tools/list_brushes" ? "/list_brushes" : p2Norm;
    const q = url.searchParams;
    const doc = q.get("doc") || "";
    const __ct = String((req.headers && req.headers.get && req.headers.get("content-type")) || "");
      const __binary =
        __ct.indexOf("image/") >= 0 ||
        __ct.indexOf("octet-stream") >= 0 ||
        __ct.indexOf("application/pdf") >= 0 ||
        (path === "/api/documents/import" && q.get("upload") != null &&
         q.get("finish") == null);
      let body =
        req.method === "POST" && !__binary
          ? await req.json().catch(() => ({}))
          : {};
      if (body && typeof body === "object") {
        if (body.layerId != null && body.layer_id == null) body.layer_id = body.layerId;
        if (body.payload && typeof body.payload === "object" &&
            body.payload.layerId != null && body.payload.layer_id == null) {
          body.payload.layer_id = body.payload.layerId;
        }
      }

    const p2bSession = (body && body.session) || q.get("session") || "session:web";
    const p2bOpenKey = doc + "::" + p2bSession;
    function p2bTag(atom) {
      const open = p2bOpen.get(p2bOpenKey);
      if (open && !atom.changeset_id) return { ...atom, changeset_id: open.changeset_id };
      return atom;
    }
    function p2bAtom(kind, payload, extra) {
      p2bIdSeq = (p2bIdSeq + 1) % 10000;
      return p2bTag({
        actor: "human:web",
        id: "01P2B" + String(Date.now()).padStart(13, "0") + String(p2bIdSeq).padStart(4, "0"),
        kind, payload, schema_version: 1, seq: 0,
        session: p2bSession, timestamp: Date.now(),
        ...(extra || {}),
      });
    }
    async function p2bHeadSeq() {
      const meta = await wrap(tx(handle, "docs", "readonly").get(doc));
      return (meta && meta.seq) || 0;
    }
    async function p2bChangesetAtomCount(changesetId) {
      const rows = await atomsOf(handle, doc);
      let n = 0;
      for (const r of rows) if ((r.atom || {}).changeset_id === changesetId) n++;
      return n;
    }
    async function p2bRevertChangeset(changesetId) {
      const rows = await atomsOf(handle, doc);
      const targets = [];
      for (const r of rows) {
        const a = r.atom || {};
        if (a.changeset_id === changesetId && a.id) targets.push(a.id);
      }
      const revertCid = p2Ulid();
      let reverted = 0;
      for (const target of targets) {
        await putAtom(handle, doc, p2bAtom("revert", { target }, { changeset_id: revertCid }));
        reverted++;
      }
      return { reverted, revert_changeset_id: revertCid, targets };
    }
    async function p2bRejectOne(suggestionId, reason) {
      const fail = (status, error, why) => ({ ok: false, status,
        body: { ok: false, error, endpoint: "/api/tools/reject_suggestion", server: false, reason: why } });
      if (!suggestionId) return fail(400, "missing_suggestion_id", "需要 suggestion_id");
      const rows = await atomsOf(handle, doc);
      const target = rows.map((r) => r.atom).find((a) => a && a.id === suggestionId);
      if (!target) return fail(404, "suggestion_not_found", "建议 " + suggestionId + " 不在日志中");
      if (target.kind !== "suggest")
        return fail(400, "not_a_suggestion", suggestionId + " 是 " + target.kind + " 原子，不是建议（suggest）");
      let acceptedBy = null, rejectedBy = null;
      for (const r of rows) {
        const a = r.atom || {};
        if ((a.payload || {}).target_atom_id !== suggestionId) continue;
        if (a.kind === "accept_suggestion") acceptedBy = a.id;
        else if (a.kind === "reject_suggestion") rejectedBy = a.id;
      }
      if (acceptedBy)
        return fail(409, "already_accepted",
                    "建议 " + suggestionId + " 已被接受（原子 " + acceptedBy + "），不能再拒绝");
      if (rejectedBy)
        return { ok: true, status: 200,
                 body: { ok: true, suggestion_id: suggestionId, already_rejected: true,
                         reject_atom_id: rejectedBy, rejected_annotations: [], server: false,
                         note: "幂等：此前已拒绝，不重复写原子" } };
      const atom = p2bAtom("reject_suggestion", { target_atom_id: suggestionId, reason: reason || "" });
      const seq = await putAtom(handle, doc, atom);
      const st = p2bAnnLoad();
      const rejectedAnns = [];
      for (const id of st.order) {
        const vs = st.versions[id];
        if (!vs || !vs.length) continue;
        const a = vs[vs.length - 1];
        if (a.suggestion_id === suggestionId && a.status === "pending")
          rejectedAnns.push(p2bAnnTransition(st, id, "rejected", null).id);
      }
      p2bAnnSave();
      return { ok: true, status: 200,
               body: { ok: true, suggestion_id: suggestionId, seq, already_rejected: false,
                       reject_atom_id: atom.id, rejected_annotations: rejectedAnns, server: false } };
    }
    async function p2bReplay(tool, args) {
      const target = new URL("/api/tools/" + tool, url.origin);
      target.searchParams.set("doc", doc);
      const request = new Request(target.href, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify(args === undefined ? {} : args),
      });
      let res;
      try {
        res = await localDispatch(request);
      } catch (e) {
        if (e && e.__p2Failure) res = e.__p2Failure;
        else throw e;
      }
      const out = await res.json().catch(() => null);
      return { res, body: out };
    }
    async function p2bRollbackTo(startSeq) {
      const rows = await atomsOf(handle, doc);
      const targets = [], skipped = [];
      for (const r of rows) {
        const a = (r && r.atom) || {};
        if (!(Number(r.seq) > startSeq) || !a.id) continue;
        if (P2_REVERTIBLE_KINDS.has(a.kind)) targets.push(a.id);
        else skipped.push({ atom_id: a.id, kind: a.kind || null, seq: r.seq });
      }
      const reverted = [];
      try {
        for (const target of targets) {
          await putAtom(handle, doc, p2bAtom("revert", { target }));
          reverted.push(target);
        }
      } catch (e) {
        return { ok: false, ids: reverted, pending: targets.slice(reverted.length),
                 skipped, detail: String((e && e.message) || e) };
      }
      return { ok: skipped.length === 0, ids: reverted, pending: [], skipped, detail: null };
    }
    async function p2bAcceptOne(suggestionId) {
      const fail = (status, code, detail, extra) => ({ ok: false, status,
        body: { ok: false, error: code, error_code: code, reason: detail,
                context: { detail, ...(extra || {}) }, retryable: false, server: false } });
      const rows = await atomsOf(handle, doc);
      const atoms = rows.map((r) => r.atom).filter(Boolean);
      const target = atoms.find((a) => a.id === suggestionId);
      if (!target) return fail(404, "reference_not_found", "建议 " + suggestionId + " 不在日志中");
      if (target.kind !== "suggest") {
        return fail(400, "invalid_argument",
          suggestionId + " 是 " + target.kind + " 原子，不是建议（suggest）");
      }
      const pl = target.payload || {};
      const patch = Array.isArray(pl.patch) ? pl.patch : [];
      const annotationId = typeof pl.annotation_id === "string" ? pl.annotation_id : null;
      if (patch.length === 0) return fail(400, "invalid_argument", "建议没有可重放的步骤");
      let acceptedBy = null, rejectedBy = null;
      for (const a of atoms) {
        if ((a.payload || {}).target_atom_id !== suggestionId) continue;
        if (a.kind === "accept_suggestion") acceptedBy = a.id;
        else if (a.kind === "reject_suggestion") rejectedBy = a.id;
      }
      if (acceptedBy) {
        return { ok: true, status: 200,
                 body: { ok: true, suggestion_id: suggestionId, applied_atom_ids: [],
                         accept_atom_id: acceptedBy, resolved_annotations: [],
                         already_accepted: true,
                         note: "该建议此前已被接受，本次不重复施加效果", server: false } };
      }
      if (rejectedBy) {
        return fail(409, "precondition_failed",
          "建议 " + suggestionId + " 已被拒绝（原子 " + rejectedBy + "），不能接受已拒绝的建议");
      }
      const knownLayers = new Set(p2cState(rows).layers.map((layer) => layer.layer_id));
      const knownObjects = new Set(
        p2ObjectSummaries(rows, { includeHidden: true }).map((object) => object.object_id));
      for (const step of patch) {
        const isObject = step && typeof step === "object" && !Array.isArray(step);
        const tool = isObject && typeof step.tool === "string" ? step.tool : null;
        if (tool === null) return fail(400, "invalid_argument", "补丁步骤缺少 tool");
        const stepArgs = isObject && step.arguments !== undefined ? step.arguments : {};
        const error = p2CheckSingleStep(tool, stepArgs, knownLayers, knownObjects);
        if (error) {
          return fail(error.code === "reference_not_found" ? 404 : 400, error.code, error.detail);
        }
      }
      const startSeq = await p2bHeadSeq();
      let failure = null;
      for (let index = 0; index < patch.length; index++) {
        const step = patch[index];
        const tool = step.tool;
        const stepArgs = step.arguments !== undefined ? step.arguments : {};
        if (!p2ToolSpec(tool)) {
          failure = { status: 400, code: "invalid_argument",
                      detail: `patch[${index}] 引用了未知工具 ${tool}` };
          break;
        }
        const bad = p2ValidateArgsFor(tool, stepArgs);
        if (bad) { failure = { status: 400, code: bad.code, detail: bad.detail }; break; }
        let outcome;
        try {
          outcome = await p2bReplay(tool, stepArgs);
        } catch (e) {
          failure = { status: 501, code: "not_implemented_locally",
                      detail: "patch[" + index + "] 的 " + tool + " 在本地层没有实现"
                        + "（服务端能执行，PWA 不能）⇒ " + String((e && e.message) || e),
                      extra: { step_index: index, tool } };
          break;
        }
        const out = outcome.body;
        if (!outcome.res.ok || !out || out.ok === false) {
          const status = outcome.res.status >= 400 ? outcome.res.status : 500;
          failure = { status,
                      code: (out && (out.error_code || out.error)) || "apply_failed",
                      detail: (out && out.context && out.context.detail)
                        || (out && out.reason)
                        || `patch[${index}] 的 ${tool} 失败（状态 ${outcome.res.status}）`,
                      extra: { step_index: index, tool } };
          break;
        }
      }
      if (failure) {
        const rollback = await p2bRollbackTo(startSeq);
        const body = {
          ok: false, error: failure.code, error_code: failure.code, reason: failure.detail,
          context: { detail: failure.detail, ...(failure.extra || {}) },
          retryable: false, server: false,
          rolled_back: rollback.ok && rollback.pending.length === 0,
          rolled_back_atom_ids: rollback.ids,
          rollback_skipped: rollback.skipped,
          local_rollback_note: "本地重放在中途失败 ⇒ 用 revert 原子撤销本次已写入的状态原子"
            + "（服务端此时会留下部分应用状态）；不可 revert 的原子会在 rollback_skipped 里列出",
        };
        if (!rollback.ok) {
          body.rollback_failed = rollback.detail
            || "有原子不可 revert（如 declare_head），部分应用残留";
          body.rollback_pending_atom_ids = rollback.pending;
        }
        return { ok: false, status: failure.status, body };
      }
      const rowsAfter = await atomsOf(handle, doc);
      const applied = [];
      for (const r of rowsAfter) {
        const a = (r && r.atom) || {};
        if (Number(r.seq) > startSeq && a.id && P2_REVERTIBLE_KINDS.has(a.kind)) applied.push(a.id);
      }
      const atom = p2bAtom("accept_suggestion", {
        target_atom_id: suggestionId, applied_atom_ids: applied, annotation_id: annotationId,
      });
      const seq = await putAtom(handle, doc, atom);
      const st = p2bAnnLoad();
      const resolved = [];
      for (const id of st.order) {
        const versions = st.versions[id];
        if (!versions || versions.length === 0) continue;
        const current = versions[versions.length - 1];
        if (current.suggestion_id === suggestionId && current.status === "pending") {
          resolved.push(p2bAnnTransition(st, id, "resolved", atom.id));
        }
      }
      p2bAnnSave();
      return { ok: true, status: 200,
               body: { ok: true, suggestion_id: suggestionId, applied_atom_ids: applied,
                       accept_atom_id: atom.id, resolved_annotations: resolved,
                       pending_annotations: p2bAnnPending(st), seq, server: false } };
    }
    function p2bBad(reason, error) {
      return json({ ok: false, error: error || "invalid_argument", endpoint: path,
                    reason, server: false }, 400);
    }
    function p2bAnnChannel() {
      const last = p2bAnnSaveState.get(doc);
      try {
        if (typeof localStorage !== "undefined" && !(last && last.persisted === false)) {
          return "localStorage";
        }
      } catch (e) {}
      return "memory";
    }
    function p2bAnnLoad() {
      let st = p2bAnnMem.get(doc);
      if (!st) {
        st = { order: [], versions: {} };
        try {
          if (typeof localStorage !== "undefined") {
            const raw = localStorage.getItem("yanshi:annotations:" + doc);
            if (raw) {
              const parsed = JSON.parse(raw);
              if (parsed && Array.isArray(parsed.order) && parsed.versions &&
                  typeof parsed.versions === "object") st = parsed;
            }
          }
        } catch (e) { /* **∴ 损坏 ⇒ 从空开始 ✗**（**∴ 不抛 ✓**） */ }
        p2bAnnMem.set(doc, st);
      }
      return st;
    }
    function p2bAnnSave() {
      const st = p2bAnnMem.get(doc);
      if (!st) return;
      if (typeof localStorage === "undefined") {
        p2bAnnSaveState.set(doc, { persisted: false, reason: "localStorage 不可用 ⇒ 标注只活在内存（刷新即失）" });
        return;
      }
      try {
        localStorage.setItem("yanshi:annotations:" + doc, JSON.stringify(st));
        p2bAnnSaveState.set(doc, { persisted: true, reason: null });
      } catch (e) {
        const reason = "localStorage 写入失败（配额？）：" + String((e && e.message) || e);
        p2bAnnSaveState.set(doc, { persisted: false, reason });
        console.warn("标注未能持久化：" + reason + "（文档 " + doc + "）");
      }
    }
    function p2bFail(status, error, reason) {
      const e = new Error(reason); e.p2bStatus = status; e.p2bError = error; throw e;
    }
    function p2bCatch(e, endpoint) {
      if (e && e.__p2Failure) throw e;
      return json({ ok: false, error: (e && e.p2bError) || "annotation_failed",
                    endpoint: endpoint || path,
                    reason: String((e && e.message) || e),
                    server: false }, (e && e.p2bStatus) || 500);
    }
    function p2bAnnLatest(st, id) {
      const vs = st.versions[id];
      if (!vs || vs.length === 0)
        p2bFail(404, "annotation_not_found", "标注 " + id + " 不存在");
      return vs[vs.length - 1];
    }
    function p2bAnnPending(st) {
      let n = 0;
      for (const id of st.order) {
        const vs = st.versions[id];
        if (vs && vs.length && vs[vs.length - 1].status === "pending") n++;
      }
      return n;
    }
    const P2B_ANN_TYPES = ["region", "object", "arrow", "text", "doodle", "highlight"];
    const P2B_ANN_INTENTS = ["modify", "add", "remove", "replace", "style", "move", "resize", "color"];
    const P2B_ANN_STATUSES = ["pending", "resolved", "rejected"];
    function p2bAnnTarget(t) {
      const kind = (t && t.target) || "region";
      if (kind === "object") {
        if (!t || t.object_id == null || String(t.object_id) === "")
          p2bFail(400, "missing_target_object_id", "target=object 时需要 object_id");
        return { target: "object", object_id: String(t.object_id) };
      }
      if (kind !== "region")
        p2bFail(400, "invalid_target", "target 只能是 region（缺省）或 object，得到 " + kind);
      const b = (t && t.bbox) || t || {};
      const bbox = { x: Number(b.x), y: Number(b.y), w: Number(b.w), h: Number(b.h) };
      if (![bbox.x, bbox.y, bbox.w, bbox.h].every(Number.isFinite))
        p2bFail(400, "missing_target_bbox", "target=region 时需要 bbox（{x,y,w,h}，可直接平铺在 target 上）");
      return { target: "region", bbox };
    }
    function p2bAnnTransition(st, id, status, atomId) {
      const cur = p2bAnnLatest(st, id);
      if (cur.status === status) return cur;
      if ((cur.status === "resolved" && status === "rejected") ||
          (cur.status === "rejected" && status === "resolved"))
        p2bFail(409, "annotation_status_flip",
          "标注 " + id + " 当前为 " + cur.status + "，不能直接翻转为 " + status +
          "：请先重开（update_annotation 传 status=pending）");
      const next = { ...cur, status, updated_at: Date.now(), revision: cur.revision + 1 };
      if (atomId != null) { next.resolved_by = atomId; next.resolved_at = Date.now(); }
      st.versions[id].push(next);
      return next;
    }

    if (path === "/get_preferences") {
      return json({ ok: true, preferences: await p1ReadPreferences(handle, body), server: false });
    }
    if (path === "/list_effects" || (path === "/api/effects" && req.method === "GET")) {
      const adjustments = typeof P2_ADJUSTMENT_NAMES !== "undefined" ? P2_ADJUSTMENT_NAMES.slice() : [];
      const filters = typeof P2_FILTER_NAMES !== "undefined" ? P2_FILTER_NAMES.slice() : [];
      const localEffects = [
        { name: "brightness_contrast", kind: "adjustment", label: "亮度 / 对比度" },
        { name: "exposure", kind: "adjustment", label: "曝光" },
        { name: "hue_saturation", kind: "adjustment", label: "色相 / 饱和度" },
        { name: "levels", kind: "adjustment", label: "色阶" },
        { name: "curves", kind: "adjustment", label: "曲线" },
        { name: "color_balance", kind: "adjustment", label: "色彩平衡" },
        { name: "vibrance", kind: "adjustment", label: "自然饱和度" },
        { name: "black_and_white", kind: "adjustment", label: "黑白" },
        { name: "shadows_highlights", kind: "adjustment", label: "阴影 / 高光" },
        { name: "invert", kind: "adjustment", label: "反相" },
        { name: "gaussian_blur", kind: "filter", label: "高斯模糊" },
        { name: "sharpen", kind: "filter", label: "锐化" },
        { name: "unsharp_mask", kind: "filter", label: "USM 锐化" },
        { name: "vignette", kind: "filter", label: "暗角" },
      ];
      return json({ ok: true, effects: localEffects, adjustments, filters, server: false });
    }
    if (req.method === "GET" && path.startsWith("/api/blob/")) {
      const rawHash = decodeURIComponent(path.slice("/api/blob/".length));
      const storeMod = await import("./store.js");
      let bytes = await storeMod.getBlob(handle, rawHash);
      if (!bytes && !rawHash.startsWith("sha256:")) {
        bytes = await storeMod.getBlob(handle, "sha256:" + rawHash);
      }
      if (!bytes && rawHash.startsWith("sha256:")) {
        bytes = await storeMod.getBlob(handle, rawHash.slice(7));
      }
      if (!bytes) {
        return json({ ok: false, error: "blob_not_found", hash: rawHash, server: false }, 404);
      }
      return new Response(bytes, {
        status: 200,
        headers: {
          "content-type": "application/octet-stream",
          "cache-control": "private, max-age=31536000, immutable",
          "x-yanshi-source": "local-idb-blob",
        },
      });
    }
    if (path === "/list_brushes") {
      return json({ ok: true, brushes: [] });
    }
    if (path === "/api/blob") {
      let mod = null;
      try {
        mod = await __loaders.wasm();
        if (typeof window !== "undefined") window.__yanshiWasmModule = mod;
      } catch (err) {
        return json({ ok: false, error: "kernel_unavailable", endpoint: path,
                      reason: "kernel module /wasm/yanshi_wasm.js did not load",
                      detail: String((err && err.message) || err) }, 501);
      }
      let entryK = kernels.get(doc);
      if (!entryK) {
        const c2 = (await atomsOf(handle, doc)).find((r) => r.atom && r.atom.kind === "create_document");
        const w2 = (c2 && c2.atom.payload && c2.atom.payload.width) || (c2 && c2.atom.width) || 1024;
        const h2 = (c2 && c2.atom.payload && c2.atom.payload.height) || (c2 && c2.atom.height) || 1024;
        entryK = { k: new mod.WasmKernel(doc, 256, w2, h2, 256 * 1024 * 1024), w: w2, h: h2 };
        kernels.set(doc, entryK);
      }
      const bytes = new Uint8Array(await req.arrayBuffer());
      if (bytes.length === 0) throw new Error("blob body empty");
      const kernelHash = await withKernel(doc, () => entryK.k.blob_put(bytes));
      const blobHash = (() => {
        const raw = String(kernelHash || "");
        try { const o = JSON.parse(raw); if (o && o.blob_hash) return String(o.blob_hash); } catch (e) {}
        return raw;
      })();
      if (!blobHash) throw new Error("kernel returned no blob hash");
      const storeMod = await import("./store.js");
      await storeMod.putBlob(handle, blobHash, bytes);
      return json({ ok: true, blob_hash: blobHash, size: bytes.length,
                    mime_type: "image/x-yanshi-raw", server: false });
    }
    if (path === "/api/tools/put_blob") {
      const specBad = p2ValidateArgsFor("put_blob", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const hasPath = typeof body["path"] === "string" && body.path.length > 0;
      const hasB64 = typeof body.data_base64 === "string";
      if (hasPath && hasB64) {
        return p2ToolFailure(400, "invalid_argument",
          "path 与 data_base64 只能给一个（与服务端同一互斥校验）");
      }
      let bytes = null;
      if (hasB64) {
        try {
          const binary = atob(body.data_base64);
          bytes = new Uint8Array(binary.length);
          for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
        } catch (err) {
          return p2ToolFailure(400, "invalid_argument", "data_base64 不是合法 base64");
        }
      } else if (hasPath) {
        if (!/^https?:\/\//i.test(body.path)) {
          return p2ToolFailure(400, "invalid_argument",
            "PWA 读不到本地文件路径；put_blob 只接受 data_base64 或 http(s) URL");
        }
        let fetched = null;
        try { fetched = await fetch(body.path); }
        catch (err) {
          return p2ToolFailure(400, "network_error",
            "取不到 " + body.path + "：" + String((err && err.message) || err));
        }
        if (!fetched.ok) {
          return p2ToolFailure(400, "network_error",
            "取 " + body.path + " 失败：HTTP " + fetched.status);
        }
        bytes = new Uint8Array(await fetched.arrayBuffer());
      } else {
        return p2ToolFailure(400, "invalid_argument",
          "缺少来源：给 data_base64（或 http(s) 的 path）");
      }
      if (bytes.length === 0) return p2ToolFailure(400, "invalid_argument", "blob 为空");
      let blobHash = null;
      try { blobHash = await p2cPutCompositeBlob(bytes); }
      catch (err) { return p2cKernel501(err); }
      const storeMod = await import("./store.js");
      await storeMod.putBlob(handle, blobHash, bytes);
      return json({ ok: true, blob_hash: blobHash, size: bytes.length,
                    mime_type: typeof body.mime_type === "string" ? body.mime_type : "image/png",
                    source: hasB64 ? "base64" : "url", server: false });
    }
    if (req.method === "DELETE" && path.startsWith("/api/documents/")) {
      const targetId = decodeURIComponent(path.slice("/api/documents/".length));
      if (!targetId) return p2Bad("document_id 必填");
      const { tx: txFn, wrap: wrapFn } = await import("./store.js");
      const existingAtoms = await atomsOf(handle, targetId);
      const existingMeta = await wrapFn(txFn(handle, "docs", "readonly").get(targetId));
      if (!existingAtoms.length && !existingMeta) {
        return p2Missing("文档 " + targetId + " 不存在");
      }
      for (const r of existingAtoms) {
        await wrapFn(txFn(handle, "atoms", "readwrite").delete(r.id));
      }
      await wrapFn(txFn(handle, "docs", "readwrite").delete(targetId));
      const oldK = kernels.get(targetId);
      if (oldK && oldK.k && typeof oldK.k.free === "function") { try { oldK.k.free(); } catch (e) {} }
      kernels.delete(targetId);
      return json({ ok: true, server: false, document_id: targetId, atoms_deleted: existingAtoms.length });
    }
    if (path === "/api/documents") {
      if (req.method === "GET") {
        const { tx: txFn, wrap: wrapFn } = await import("./store.js");
        const metas = await wrapFn(txFn(handle, "docs", "readonly").getAll());
        const documents = [];
        for (const m of metas || []) {
          const id = m.doc;
          const rows = await atomsOf(handle, id);
          const { w, h } = p2cDocSize(rows);
          const st = p2cState(rows);
          documents.push({ doc_id: id, width: w, height: h,
                           layers: st.layers.length, objects: st.objects.length,
                           head_seq: m.seq ?? 0 });
        }
        return json({ ok: true, server: false, documents, count: documents.length });
      }
      const docId = body.doc_id || `local-${Date.now().toString(36)}`;
      const copyFrom = typeof body.copy_from === "string" && body.copy_from.trim() ? body.copy_from.trim() : null;
      if (copyFrom) {
        const srcRows = await atomsOf(handle, copyFrom);
        if (!srcRows.length) return p2Missing("源文档 " + copyFrom + " 不存在或为空");
        let w = 1024, h = 1024;
        for (const r of srcRows) {
          const cloned = JSON.parse(JSON.stringify(r.atom));
          cloned.id = p2UniqueId("01CPY");
          if (cloned.kind === "create_document" && cloned.payload) {
            cloned.payload.doc_id = docId;
            if (cloned.payload.width) w = cloned.payload.width;
            if (cloned.payload.height) h = cloned.payload.height;
          }
          await putAtom(handle, docId, cloned);
        }
        return json({ ok: true, doc_id: docId, token: "local", copied_from: copyFrom,
                      atoms: srcRows.length, width: w, height: h, server: false });
      }
      const existing = await atomsOf(handle, docId);
      if (existing.length > 0) {
        const { w, h } = p2cDocSize(existing);
        return json({ ok: true, doc_id: docId, token: "local", server: false,
                      width: w, height: h, existing: true });
      }
      await putAtom(handle, docId, {
        actor: "human:web",
        id: p2UniqueId("01LOC"),
        kind: "create_document",
        payload: {
          background: { a: 255, b: 255, g: 255, r: 255 },
          color_space: "srgb",
          doc_id: docId,
          height: body.height ?? 1024,
          width: body.width ?? 1024,
        },
        schema_version: 1,
        session: "session:web",
        timestamp: Date.now(),
      });
      return json({ ok: true, doc_id: docId, token: "local", server: false,
                    width: body.width ?? 1024, height: body.height ?? 1024 });
    }

    if (path === "/api/documents/import") {
      const q = new URL(req.url).searchParams;
      if (!globalThis.__yanshiUploads) globalThis.__yanshiUploads = new Map();
      const uploads = globalThis.__yanshiUploads;
      if (q.get("begin") != null) {
        const uploadId = "up_" + Date.now().toString(36) + "_" +
                         Math.random().toString(36).slice(2, 8);
        uploads.set(uploadId, { chunks: [], received: 0, started: Date.now() });
        return json({ ok: true, upload_id: uploadId, max_chunk_bytes: 8 * 1024 * 1024,
                      server: false });
      }
      const uploadId = q.get("upload");
      const sess = uploadId && uploads.get(uploadId);
      if (!sess) {
        return json({ ok: false, error: "invalid_upload",
                      reason: "上传会话不存在或已过期（先调 ?begin=1）",
                      server: false }, 400);
      }
      if (q.get("finish") != null) {
        const total = sess.chunks.reduce((n, c) => n + c.length, 0);
        const bytes = new Uint8Array(total);
        let off = 0;
        for (const c of sess.chunks) { bytes.set(c, off); off += c.length; }
        uploads.delete(uploadId);
        let project;
        try {
          project = JSON.parse(new TextDecoder().decode(bytes));
        } catch (e) {
          return json({ ok: false, error: "bad_project",
                        reason: "工程包不是有效 JSON：" + String(e.message || e).slice(0, 100),
                        server: false }, 400);
        }
        const atoms = project.atoms;
        if (!Array.isArray(atoms)) {
          return json({ ok: false, error: "bad_project",
                        reason: "工程包需要 atoms 数组", server: false }, 400);
        }
        const newDocId = q.get("doc_id") ||
                         (project.meta && project.meta.doc_id) ||
                         ("imported-" + Date.now().toString(36));
        const width = (project.meta && project.meta.width) || 1024;
        const height = (project.meta && project.meta.height) || 1024;
        await putAtom(handle, newDocId, {
          actor: "human:web", id: "01LOCAL" + String(Date.now()).padStart(13, "0"),
          kind: "create_document",
          payload: { background: { a: 255, b: 255, g: 255, r: 255 },
                     color_space: "srgb", doc_id: newDocId, height, width },
          schema_version: 1, session: "session:web", timestamp: Date.now(),
        });
        const { putBlob } = await import("./store.js");
        let blobsRestored = 0;
        if (project.blobs && typeof project.blobs === "object") {
          for (const hash of Object.keys(project.blobs)) {
            const b64 = project.blobs[hash];
            if (typeof b64 !== "string") continue;
            const bin = atob(b64);
            const buf = new Array(bin.length);
            for (let i = 0; i < bin.length; i++) buf[i] = bin.charCodeAt(i);
            await putBlob(handle, hash, buf);
            blobsRestored += 1;
          }
        }
        const seen = new Set();
        let imported = 0, skipped = 0;
        for (const a of atoms) {
          if (!a || typeof a !== "object" || typeof a.kind !== "string" || !a.kind ||
              !a.payload || typeof a.payload !== "object") { skipped += 1; continue; }
          let id = typeof a.id === "string" && a.id ? a.id : null;
          if (!id || seen.has(id)) {
            id = "01IMP" + String(Date.now()).padStart(13, "0") +
                 String(imported).padStart(4, "0");
          }
          seen.add(id);
          await putAtom(handle, newDocId, {
            actor: typeof a.actor === "string" ? a.actor : "human:web",
            id, kind: a.kind, payload: a.payload, schema_version: 1, seq: 0,
            session: typeof a.session === "string" ? a.session : "session:web",
            timestamp: Number(a.timestamp) || Date.now(),
          });
          imported += 1;
        }
        return json({ ok: true, server: false, doc_id: newDocId, token: "local",
                      atoms: imported, skipped, blobs: blobsRestored,
                      note: "工程包已导入为新文档 " + newDocId });
      }
      const offset = Number(q.get("offset") || 0);
      if (offset !== sess.received) {
        return json({ ok: false, error: "offset_mismatch",
                      reason: "offset 对不上（服务端已收 " + sess.received +
                              "，客户端从 " + offset + " 传）",
                      received: sess.received, server: false }, 409);
      }
      const buf = new Uint8Array(await req.arrayBuffer());
      sess.chunks.push(buf);
      sess.received += buf.length;
      return json({ ok: true, received: sess.received, server: false });
    }

    if (path === "/api/atoms") {
      if (req.method === "POST") {
        const list = Array.isArray(body && body.atoms) ? body.atoms : [body];
        let last = 0;
        for (const atom of list) {
          last = await putAtom(handle, doc, p2bTag({ ...atom, seq: undefined }));
        }
        return json({ ok: true, seq: last, head_seq: last, count: list.length, server: false });
      }
      const list = await atomsOf(handle, doc);
      const headSeq = list.length ? Number(list[list.length - 1].seq || 0) : 0;
      const sinceRaw = q.get("since") ?? q.get("since_seq");
      const since = sinceRaw != null && sinceRaw !== "" ? Math.max(0, Math.floor(Number(sinceRaw) || 0)) : 0;
      const filtered = since > 0 ? list.filter((r) => Number(r.seq || 0) > since) : list;
      return json({ ok: true, atoms: filtered.map((r) => r.atom), count: filtered.length, head_seq: headSeq, server: false });
    }

    if (path === "/api/tools/get_preferences") {
      const prefs = await p1ReadPreferences(handle, body);
      return json({ ok: true, preferences: prefs, count: Object.keys(prefs).length,
                    persisted: true, where: "IndexedDB（本机浏览器）", server: false });
    }

    if (path === "/api/tools/get_log") {
      const rows = await atomsOf(handle, doc);
      const pick = (name) => {
        if (body && body[name] != null && body[name] !== "") return body[name];
        if (q && q.get(name) != null && q.get(name) !== "") return q.get(name);
        return undefined;
      };
      const countArg = (name, fallback, max) => {
        const raw = pick(name);
        if (raw == null) return { value: fallback };
        const n = Number(raw);
        if (!Number.isFinite(n) || n < 0) return { error: name + " 必须是非负数" };
        const v = Math.floor(n);
        return { value: max == null ? v : Math.min(v, max) };
      };
      const sinceArg = countArg("since_seq", 0);
      const limitArg = countArg("limit", 200, 2000);
      const badArg = sinceArg.error || limitArg.error;
      if (badArg) {
        return json({ ok: false, error: "invalid_argument", detail: badArg, server: false }, 400);
      }
      const since = sinceArg.value;
      const limit = limitArg.value;
      const order = pick("order") || "";
      const newestFirst = order === "desc" || order === "newest_first";
      const kind = pick("kind");
      const actor = pick("actor");
      const seqOf = (a) => Number(a && a.seq);
      const headSeq = rows.reduce((m, r) => {
        const s = seqOf(r && r.atom);
        return Number.isFinite(s) && s > m ? s : m;
      }, 0);
      let atoms = rows.map((r) => (r && r.atom) || null).filter(Boolean);
      atoms = atoms.filter((a) => !(Number.isFinite(seqOf(a)) && seqOf(a) <= since));
      if (kind != null) atoms = atoms.filter((a) => a.kind === kind);
      if (actor != null) atoms = atoms.filter((a) => a.actor === actor);
      if (newestFirst) atoms = atoms.slice().reverse();
      atoms = atoms.slice(0, limit);
      const nextSince = atoms.reduce((m, a) => {
        const s = seqOf(a);
        return Number.isFinite(s) && s > m ? s : m;
      }, since);
      return json({ ok: true, atoms, count: atoms.length, head_seq: headSeq,
                    next_since: nextSince, server: false });
    }

    if (path === "/api/tools/list_objects") {
      const rows = await atomsOf(handle, doc);
      const objects = p2ObjectSummaries(rows, {
        layerFilter: body.layer_id,
        typeFilter: body.type,
        includeHidden: body.include_hidden === true, // 缺省 false（照 `unwrap_or(false)` ✓）
      });
      return json({ ok: true, objects, count: objects.length, server: false,
                    derived_from: "atoms" });
    }

    if (path === "/api/tools/get_path") {
      const specBad = p2ValidateArgsFor("get_path", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const objectId = body.object_id;
      const rows = p2StateWindow(await atomsOf(handle, doc));
      const neutral = p2Neutralized(rows);
      const view = p2ObjectView(rows, objectId);
      if (!view.found || neutral.has(view.__create_id)) {
        return p2Missing(`对象 ${objectId} 不存在`);
      }
      const death = p2ObjectDeath(p2PresetLayers(rows, neutral), view);
      if (death.deleted) return p2Missing(`对象 ${objectId} 已被删除`);
      const notPath = () => p2Bad(
        `对象 ${objectId} 不是 path 形状（只认 draw_shape 建的 kind=path 对象）`);
      if (p2ObjectTypeOf(rows, objectId) !== "shape") return notPath();
      const data = view.data;
      const geometry = data && typeof data === "object" && !Array.isArray(data)
        ? data.geometry : null;
      if (!geometry || typeof geometry !== "object" || Array.isArray(geometry)) return notPath();
      if (geometry.kind !== "path") return notPath();
      const parsed = p2PathSubpaths(geometry);
      if (parsed === null) return notPath();
      const bbox = p2PathControlBbox(parsed.subpaths) || [0, 0, 0, 0];
      let length = 0;
      for (const sub of parsed.subpaths) length += p2PolylineLength(p2FlattenSubpath(sub, 0.1));
      return json({
        ok: true, object_id: objectId, layer_id: view.layer_id ?? null, kind: "path",
        fill_rule: parsed.fillRule,
        geometry: { kind: "path", fill_rule: parsed.fillRule, subpaths: parsed.subpaths },
        subpaths: parsed.subpaths,
        d: p2PathSvgD(parsed.subpaths),
        bbox: { x: bbox[0], y: bbox[1], w: bbox[2], h: bbox[3] },
        length,
        node_counts: parsed.subpaths.map((sub) => sub.segments.length + 1),
        server: false,
      });
    }

    if (path === "/api/tools/edit_path") {
      const specBad = p2ValidateArgsFor("edit_path", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const objectId = body.object_id;
      const op = body.op;
      if (!["move_node", "insert_node", "delete_node", "set_handle"].includes(op)) {
        return p2Bad(`未知的 edit_path 算子 ${op}（已实现：move_node / insert_node / delete_node / set_handle）`);
      }
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const view = p2ObjectView(rows, objectId);
      if (!view.found || neutral.has(view.__create_id)) {
        return p2Missing(`对象 ${objectId} 不存在`);
      }
      const death = p2ObjectDeath(p2PresetLayers(rows, neutral), view);
      if (death.deleted) return p2Missing(`对象 ${objectId} 已被删除`);
      const notPath = () => p2Bad(
        `对象 ${objectId} 不是 path 形状（只认 draw_shape 建的 kind=path 对象）`);
      if (p2ObjectTypeOf(rows, objectId) !== "shape") return notPath();
      const data = view.data;
      const geometry = data && typeof data === "object" && !Array.isArray(data)
        ? data.geometry : null;
      if (!geometry || typeof geometry !== "object" || Array.isArray(geometry)) return notPath();
      if (geometry.kind !== "path") return notPath();
      const parsed = p2PathSubpaths(geometry);
      if (parsed === null) return notPath();
      const indexOf = (key) => {
        const value = body[key];
        return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : null;
      };
      const pointOf = (key) => {
        const value = body[key];
        if (!Array.isArray(value) || value.length !== 2) return null;
        if (!p2Num(value[0]) || !p2Num(value[1])) return null;
        return [value[0], value[1]];
      };
      const subpathIndex = indexOf("subpath");
      if (subpathIndex === null) return p2Bad("参数 subpath 必须是非负整数下标");
      if (subpathIndex >= parsed.subpaths.length) {
        return p2Bad(`subpath 下标 ${subpathIndex} 越界（对象 ${objectId} 共 ${parsed.subpaths.length} 条子路径）`);
      }
      const subpaths = parsed.subpaths;
      const sub = subpaths[subpathIndex];
      let newNode = null;
      let outcome = null;
      if (op === "move_node") {
        const node = indexOf("node");
        if (node === null) return p2Bad("参数 node 必须是非负整数下标");
        const to = pointOf("to");
        if (!to) return p2Bad("参数 to 必须是 [x, y] 两个有限数");
        outcome = p2PathMoveNode(sub, node, to);
      } else if (op === "insert_node") {
        const segment = indexOf("segment");
        if (segment === null) return p2Bad("参数 segment 必须是非负整数下标");
        const t = typeof body.t === "number" ? body.t : 0.5;
        outcome = p2PathInsertNode(sub, segment, t);
        if (outcome.ok) newNode = outcome.index;
      } else if (op === "delete_node") {
        const node = indexOf("node");
        if (node === null) return p2Bad("参数 node 必须是非负整数下标");
        outcome = p2PathDeleteNode(sub, node);
      } else {
        const node = indexOf("node");
        if (node === null) return p2Bad("参数 node 必须是非负整数下标");
        const sideName = typeof body.side === "string" ? body.side : null;
        if (sideName === null) return p2Bad("缺少必填参数 side");
        if (sideName !== "in" && sideName !== "out") {
          return p2Bad(`side 只认 in / out，得到 ${sideName}`);
        }
        const to = pointOf("to");
        if (!to) return p2Bad("参数 to 必须是 [x, y] 两个有限数");
        outcome = p2PathSetHandle(sub, node, sideName, to);
      }
      if (!outcome || !outcome.ok) {
        return p2Bad(`edit_path ${op} 失败：${(outcome && outcome.error) || "未知错误"}`);
      }
      if (p2PathSubpaths({ fill_rule: parsed.fillRule, subpaths }) === null) {
        return p2Bad("编辑后几何非法（已拒绝落库）");
      }
      const bbox = p2PathControlBbox(subpaths) || [0, 0, 0, 0];
      const box = { x: bbox[0], y: bbox[1], w: bbox[2], h: bbox[3] };
      const newData = { ...data, geometry: { ...geometry, subpaths, bbox: box } };
      const seq = await putAtom(handle, doc,
        p2Envelope("supersede", { object_id: objectId, data: newData }));
      let length = 0;
      for (const each of subpaths) length += p2PolylineLength(p2FlattenSubpath(each, 0.1));
      return json({ ok: true, op, object_id: objectId, subpath: subpathIndex, new_node: newNode,
                    subpaths, d: p2PathSvgD(subpaths), bbox: box, length,
                    node_counts: subpaths.map((each) => each.segments.length + 1),
                    head: seq, server: false });
    }

    if (path === "/api/tools/vector_hit_test") {
      const specBad = p2ValidateArgsFor("vector_hit_test", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const layerId = body.layer_id;
      const rows = await atomsOf(handle, doc);
      const layerType = p2LayerTypeFold(rows, layerId);
      if (layerType === null) return p2Missing(`图层 ${layerId} 不存在`);
      if (layerType !== "vector") {
        const debugName = { raster: "Raster", layer_group: "LayerGroup", mask: "Mask" }[layerType]
          || "Raster";
        return p2Bad(`图层 ${layerId} 是 ${debugName} 图层、不是矢量图层 => 矢量工具不作用于它`
          + `（建矢量层请用 create_layer 的 kind 参数传 vector）`);
      }
      const x = body.x, y = body.y;
      const tolerance = typeof body.tolerance === "number" ? body.tolerance : 0;
      if (tolerance < 0) return p2Bad("tolerance 不能为负");
      let strokesExamined = 0;
      const hits = [];
      for (const summary of p2ObjectSummaries(rows, { layerFilter: layerId, includeHidden: true })) {
        if (p2ObjectTypeOf(rows, summary.object_id) !== "stroke") continue;
        strokesExamined += 1;
        const view = p2ObjectView(rows, summary.object_id);
        const geometry = p2VectorGeometry(view.data);
        if (geometry === null) continue;
        const hit = p2VectorSpineHit(p2VectorBrush(view.data), geometry, x, y);
        if (hit === null || !(hit.clearance <= tolerance)) continue;
        hits.push({ object_id: summary.object_id, distance: hit.distance,
                    radius: hit.radius, clearance: hit.clearance });
      }
      hits.sort((a, b) => (a.clearance - b.clearance) || (a.object_id < b.object_id ? -1
        : a.object_id > b.object_id ? 1 : 0));
      return json({ ok: true, layer_id: layerId, x, y, tolerance,
                    strokes_examined: strokesExamined, hits, count: hits.length, server: false });
    }

    if (path === "/api/tools/list_selections") {
      const rows = await atomsOf(handle, doc);
      const selections = p2SelectionList(rows);
      return json({ ok: true, selections, count: selections.length, server: false,
                    derived_from: "atoms" });
    }

    if (path === "/api/tools/list_assets") {
      const kind = String(body.kind || "brush");
      let idx = null;
      try {
        const idxRes = await fetch("/assets-index.json", { cache: "no-store" });
        if (idxRes.ok) idx = await idxRes.json();
      } catch (e) { idx = null; }
      if (!idx) {
        return json({ ok: false, error: "index_missing", server: false,
                      reason: "本部署没有可读的 /assets-index.json ⇒ 跑一次 scripts/pwa-sync-viewer.mjs" }, 501);
      }
      const list = Array.isArray(idx[kind]) ? idx[kind] : [];
      const USABLE = {
        palette: [".gpl", ".kpl", ".json"],
        texture: [".png", ".jpg", ".jpeg", ".webp"],
      };
      const assets = list.map((it) => {
        const dot = String(it.name).lastIndexOf(".");
        const format = dot >= 0 ? String(it.name).slice(dot + 1).toLowerCase() : "";
        const allow = USABLE[kind];
        const usable = allow ? allow.indexOf("." + format) >= 0 : true;
        const item = { name: it.name, bytes: it.bytes, source: "bundled", format,
                       category: null, usable };
        if (!usable) item.reason = "本部署还不支持这个格式（." + format + "）";
        return item;
      });
      return json({ ok: true, kind, count: assets.length, assets, can_import: false,
                    hint: "本部署只列出随包发布的资产（source=bundled）", server: false });
    }

    if (path === "/api/tools/list_palette_colors") {
      const name = String(body.palette || "");
      if (!name) return json({ ok: false, error: "missing_palette", server: false }, 400);
      let text = null;
      try {
        const res = await fetch("/palettes/" + encodeURIComponent(name), { cache: "no-store" });
        text = res.ok ? await res.text() : null;
        if (text === null) {
          return json({ ok: false, error: "palette_not_found", server: false,
                        reason: name + " ⇒ HTTP " + res.status }, 404);
        }
      } catch (e) {
        return json({ ok: false, error: "palette_not_found", server: false,
                      reason: name + " ⇒ " + String((e && e.message) || e) }, 404);
      }
      const colors = parsePaletteText(text, name);
      const limit = Number(body.limit) > 0 ? Number(body.limit) : 256;
      return json({ ok: true, palette: name, colors: colors.slice(0, limit),
                    count: Math.min(colors.length, limit), total: colors.length,
                    truncated: colors.length > limit, server: false });
    }

    if (path === "/api/tools/list_layers") {
      const rows = p2StateWindow(await atomsOf(handle, doc)); // 跳变窗口内 ✓（恢复后旧段不在状态里 ✗）
      const { layers, order } = p1LayerOrder(rows);
      const neutralLL = p2Neutralized(rows);
      const layersLL = p2PresetLayers(rows, neutralLL);
      const counts = new Map();
      const seenLL = new Set();
      for (const r of rows) {
        const a = (r && r.atom) || {};
        const id = a.payload && a.payload.object_id;
        if (typeof id !== "string" || !id || seenLL.has(id)) continue;
        seenLL.add(id);
        const v = p2ObjectView(rows, id);
        if (!__p2Alive(rows, v, layersLL, neutralLL)) continue;
        const lid = v.layer_id ?? null;
        if (lid !== null) counts.set(lid, (counts.get(lid) || 0) + 1);
      }
      const out = order.filter((id) => layers.has(id) &&
                                       layersLL.has(id) && layersLL.get(id).alive)
                       .map((id) => ({ ...layers.get(id), objects: counts.get(id) || 0 }));
      return json({ ok: true, layers: out, count: out.length, server: false,
                    derived_from: "atoms" });
    }

    if (path === "/api/tools/create_layer") {
      const _paperSubstrate = body && [body.paper_substrate, body.seed, body.patina_strength];
      void _paperSubstrate;
      const pl = (body && body.payload) || {};
      const arg = (key) => (body && body[key] !== undefined ? body[key] : pl[key]);
      const layerId = arg("layer_id") || "layer_" + String(Date.now());
      const shortName = (id) => {
        const tail = String(id).slice(Math.max(0, String(id).length - 4));
        return tail ? `图层 ${tail}` : "图层";
      };
      const name = arg("name") || shortName(layerId);
      const atom = {
        actor: "human:web",
        id: "01LAYER" + String(Date.now()).padStart(13, "0"),
        kind: "create_layer",
        payload: { layer_id: layerId, name },
        schema_version: 1,
        seq: 0,
        session: "session:web",
        timestamp: Date.now(),
      };
      const TYPES = ["raster", "vector", "layer_group", "mask"];
      const kindRaw = arg("kind"), typeRaw = arg("type");
      if (kindRaw !== undefined && kindRaw !== null) {
        if (kindRaw !== "raster" && kindRaw !== "vector") {
          return p2Bad(`kind=「${kindRaw}」不认识：只收 raster / vector（图层组与蒙版请用 type ✓）`);
        }
        if (typeRaw !== undefined && typeRaw !== null && typeRaw !== kindRaw) {
          return p2Bad(`kind=「${kindRaw}」与 type=「${typeRaw}」不一致 ⇒ 说清你要哪种图层`);
        }
        atom.payload.type = kindRaw;
      } else if (typeRaw !== undefined && typeRaw !== null) {
        if (!TYPES.includes(typeRaw)) {
          return p2Bad(`type=「${typeRaw}」不认识：只收 ${TYPES.join(" / ")}`);
        }
        atom.payload.type = typeRaw;
      }
      const parent = arg("parent_id");
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      if (typeof parent === "string" && parent) {
        atom.payload.parent_id = parent;
        if (parent === layerId) {
          return p2Bad(`图层父链成环：${layerId} 以 ${parent} 为父层时会回到自己`);
        }
        const parentLayer = layers.get(parent);
        if (!parentLayer || !parentLayer.alive) {
          const aliveKeys = [...layers.keys()].filter((id) => layers.get(id).alive);
          return p2ToolFailure(404, "reference_not_found",
            p2MissingReferenceMessage("父图层", parent, aliveKeys), { layer_id: parent });
        }
      }
      if (Number.isFinite(Number(arg("z_index")))) atom.payload.z_index = Number(arg("z_index"));
      const fillWithBg = arg("fill_with_background");
      const initColor = arg("init_color");
      const paperType = arg("paper_type");
      if (paperType || fillWithBg || initColor !== undefined) {
        atom.payload.metadata = Object.assign({}, atom.payload.metadata || {}, {
          ...(paperType ? { paper_type: paperType } : {}),
          ...(fillWithBg || initColor !== undefined ? { initialized_fill: true } : {}),
        });
      }
      const existing = layers.get(layerId);
      if (existing && existing.alive) {
        if (arg("if_exists") === "reuse") {
          const viewName = (p1LayerOrder(rows).layers.get(layerId) || {}).name || name;
          return json({ ok: true, server: false, reused: true, layer_id: layerId, name: viewName,
                        detail: `图层 ${layerId} 已存在 ⇒ 按 if_exists=reuse **复用**它 ✓（没有新建、也没有报错 ✓）` });
        }
        return p2ToolFailure(409, "precondition_failed", `图层 ${layerId} 已存在`, { layer_id: layerId });
      }
      const aliveCount = [...layers.values()].filter((l) => l.alive).length;
      if (aliveCount >= 256) {
        return p2ToolFailure(409, "precondition_failed",
          `文档 ${doc} 已有 ${aliveCount} 个存活图层（上限 256）⇒ 先删掉不用的图层再建 ✓`, null);
      }
      const seq = await putAtom(handle, doc, atom);
      const out = { ok: true, seq, server: false, layer_id: layerId, name,
                    layer_type: atom.payload.type || "raster",
                    note: "已在本地原子日志写入 create_layer（内核重放时建层）" };
      return json(out);
    }

    if (path === "/api/tools/resize_canvas_bounds") {
      if (body.anchor !== undefined && body.anchor !== null) {
        return p2Bad("resize_canvas_bounds 不接受 anchor（锚点只用于 scale / rotate / flip）");
      }
      if (body.anchor_name !== undefined && body.anchor_name !== null) {
        return p2Bad("resize_canvas_bounds 不接受 anchor（锚点只用于 scale / rotate / flip）");
      }
      const width = Math.floor(Number(body.width));
      const height = Math.floor(Number(body.height));
      if (!Number.isFinite(width) || !Number.isFinite(height)) return p2Bad("width/height 必须是数值");
      if (width < 1 || height < 1) return p2Bad("画布尺寸必须 ≥ 1（得到 " + width + "×" + height + "）");
      const MAX_EDGE = 16384;
      if (width > MAX_EDGE || height > MAX_EDGE) {
        return p2Bad("画布单边上限 " + MAX_EDGE + "（请求 " + width + "×" + height + "）");
      }
      const rows = await atomsOf(handle, doc);
      const before = p2cDocSize(rows);
      const atom = p2Envelope("resize_canvas_bounds", {
        affine: { matrix: [1, 0, 0, 1, 0, 0], pivot: [0, 0] },
        new_width: width, new_height: height,
      });
      const seq = await putAtom(handle, doc, atom);
      return json({
        ok: true, server: false, atom_id: atom.id, seq,
        operation: "resize_canvas_bounds",
        previous_width: before.w, previous_height: before.h,
        width, height,
        effective_scale_x: 1, effective_scale_y: 1,
        note: "已在本地原子日志写入 resize_canvas_bounds（内容不缩放；超出新边界的部分渲染时裁掉）",
      });
    }

    if (path === "/api/tools/flip_canvas") {
      const direction = body && body.direction;
      if (direction !== "horizontal" && direction !== "vertical") {
        return p2Bad("direction 只能是 horizontal（左右翻）或 vertical（上下翻），得到 "
                     + JSON.stringify(direction));
      }
      const rows = await atomsOf(handle, doc);
      const create = rows.map((r) => (r && r.atom) || {}).find((a) => a.kind === "create_document");
      const payload0 = (create && create.payload) || {};
      const width = Number(payload0.width) > 0 ? Math.floor(Number(payload0.width)) : 1024;
      const height = Number(payload0.height) > 0 ? Math.floor(Number(payload0.height)) : 1024;
      const hasAnchor = body.anchor !== undefined && body.anchor !== null;
      const hasName = body.anchor_name !== undefined && body.anchor_name !== null;
      if (hasAnchor && hasName) return p2Bad("anchor 与 anchor_name 只能给一个");
      let anchor = [width / 2, height / 2];
      if (hasAnchor) {
        const ax = body.anchor && Number(body.anchor.x);
        const ay = body.anchor && Number(body.anchor.y);
        if (!Number.isFinite(ax) || !Number.isFinite(ay)) return p2Bad("anchor 需要 {x, y}（两个有限数）");
        anchor = [ax, ay];
      } else if (hasName) {
        const presets = {
          center: [width / 2, height / 2], top_left: [0, 0], top_right: [width, 0],
          bottom_left: [0, height], bottom_right: [width, height],
          top_center: [width / 2, 0], bottom_center: [width / 2, height],
          left_center: [0, height / 2], right_center: [width, height / 2],
        };
        const preset = presets[String(body.anchor_name)];
        if (!preset) {
          return p2ToolFailure(404, "reference_not_found",
            "找不到命名锚点 " + JSON.stringify(body.anchor_name)
            + "（可用预设：" + Object.keys(presets).join(" / ") + "）", null);
        }
        anchor = preset;
      }
      const matrix = direction === "horizontal" ? [-1, 0, 0, 1, 0, 0] : [1, 0, 0, -1, 0, 0];
      const atom = p2Envelope("flip_canvas", {
        affine: { matrix, pivot: anchor },
        new_width: width, new_height: height, anchor, direction,
      });
      const applyMatrix = ([a, b, c, d, e, f], [px, py], x, y) => {
        const dx = x - px;
        const dy = y - py;
        return [a * dx + c * dy + e + px, b * dx + d * dy + f + py];
      };
      const corners = [[0, 0], [width, 0], [0, height], [width, height]]
        .map(([x, y]) => applyMatrix(matrix, anchor, x, y));
      const outside = corners.some(([x, y]) => x < 0 || y < 0 || x > width || y > height);
      const seq = await putAtom(handle, doc, atom);
      const out = {
        ok: true, server: false, atom_id: atom.id, seq,
        operation: "flip_canvas", direction,
        previous_width: width, previous_height: height, width, height, anchor,
        effective_scale_x: 1, effective_scale_y: 1,
        note: "已在本地原子日志写入 flip_canvas（内核重放时翻转；画布尺寸不变）",
      };
      if (outside) {
        out.clip_note = "flip_canvas 后部分内容超出新画布范围，渲染时裁剪"
          + "（锚点不在中心时的已知行为：绕枢轴翻转 ⇒ 旧画布角点会翻到画布外）";
      }
      return json(out);
    }

    if (path === "/api/tools/update_layer") {
      const UPDATE_LAYER_KEYS = ["name", "visible", "opacity", "blend_mode",
                                 "locked", "alpha_lock", "clipping_mask", "mask_id",
                                 "z_index", "parent_id"];
      const specBad = p2ValidateArgsFor("update_layer", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const layerId = body.layer_id;
      const patch = body.patch;
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      if (patch.blend_mode !== undefined) {
        if (typeof patch.blend_mode !== "string") {
          return p2Bad(`blend_mode 必须是字符串 ⇒ 可用：${P2_BLEND_NAMES.join(" / ")}`);
        }
        if (P2_BLEND_NAMES.indexOf(patch.blend_mode) < 0) {
          return p2Bad(`不支持的混合模式 ${patch.blend_mode} ⇒ 可用：${P2_BLEND_NAMES.join(" / ")}`);
        }
      }
      if (patch.parent_id !== undefined && patch.parent_id !== null) {
        if (typeof patch.parent_id !== "string") {
          return p2Bad("parent_id 必须是字符串（图层组 id）或 null（移出组）");
        }
        const parent = layers.get(patch.parent_id);
        if (!parent || !parent.alive) {
          return p2ToolFailure(404, "reference_not_found",
            `父图层组 ${patch.parent_id} 不存在`, { layer_id: patch.parent_id });
        }
        const parentType = p2LayerTypeOf(rows, patch.parent_id);
        if (parentType !== "layer_group") {
          return p2Bad(`${patch.parent_id} 的类型是 ${p2PresetTypeNameDebug(parentType)}`
            + " ⇒ parent_id 只能指向 layer_group");
        }
        if (patch.parent_id === layerId) return p2Bad("图层不能以自己为父");
        let cursor = parent.parent, hops = 0;
        while (typeof cursor === "string" && cursor) {
          if (cursor === layerId) return p2Bad(`${patch.parent_id} 已经在 ${layerId} 里面 ⇒ 会成环`);
          hops += 1;
          if (hops > 64) break;
          const up = layers.get(cursor);
          cursor = up ? up.parent : null;
        }
      }
      const keys = UPDATE_LAYER_KEYS.filter((k) => patch[k] !== undefined);
      if (!keys.length) return p2Bad("patch 中没有可修改的图层属性");
      const guard = p2RefGuard(rows, layers, neutral, "set_property", { layer_id: layerId });
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const layerRegions = p2DescribeRegions(rows);
      for (const key of keys) {
        const valueGuard = p2RefGuard(rows, layers, neutral, "set_property",
                                      { layer_id: layerId, key, value: patch[key] }, layerRegions);
        if (valueGuard) {
          return p2ToolFailure(valueGuard.status, valueGuard.code,
                               valueGuard.detail, valueGuard.extra);
        }
      }
      for (const key of keys) {
        const bad = p2PropertyValueError({ layer_id: layerId, key, value: patch[key] });
        if (bad) return p2ToolFailure(400, "invalid_argument", bad);
      }
      const seqs = [];
      for (const key of keys) {
        seqs.push(await putAtom(handle, doc, p2Envelope("set_property",
          { layer_id: layerId, key, value: patch[key] })));
      }
      return json({ ok: true, server: false, layer_id: layerId, updated: keys,
                    count: seqs.length, head: seqs[seqs.length - 1] ?? null,
                    changeset_id: "local-" + seqs[0] + "-" + seqs[seqs.length - 1],
                    atoms: seqs.map((seq) => ({ ok: true, seq })),
                    note: "已写入 set_property 原子（内核重放时更新图层属性）" });
    }

    if (path === "/api/tools/delete_layer") {
      const pl = (body && body.payload) || {};
      const layerId = body.layer_id || pl.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("delete_layer 需要 layer_id（字符串）");
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      const guard = p2RefGuard(rows, layers, neutral, "tombstone", { layer_id: layerId });
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const atom = p2Envelope("tombstone", { layer_id: layerId });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, head: seq, layer_id: layerId, server: false,
                    note: "已在本地原子日志写入 tombstone（删层语义；list_layers 推导会剔除它）" });
    }

    if (path === "/api/tools/duplicate_layer") {
      const pl = (body && body.payload) || {};
      const layerId = body.layer_id || pl.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("duplicate_layer 需要 layer_id（字符串）");
      const rows = await atomsOf(handle, doc);
      const { layers, order } = p1LayerOrder(rows);
      {
        const stateDup = p2PresetLayers(rows, p2Neutralized(rows));
        const rec = stateDup.get(layerId);
        if (rec && !rec.alive) return p2Missing("图层 " + layerId + " 已被删除");
      }
      const src = layers.get(layerId);
      if (!src) return p2Missing("图层 " + layerId + " 不存在");
      const newLayerId = body.new_layer_id || pl.new_layer_id || ("layer_" + Date.now().toString(36));
      if (layers.has(newLayerId)) return p2Bad("new_layer_id " + newLayerId + " 已存在");
      const name = body.name || pl.name || (src.name + " 副本");
      const srcPayload = (() => {
        for (const r of rows) {
          const a = (r && r.atom) || {};
          const apl = (a && a.payload) || {};
          const id = (typeof apl.layer_id === "string" && apl.layer_id) ||
                     (typeof a.layer_id === "string" && a.layer_id);
          if (a.kind === "create_layer" && id === layerId) return apl;
        }
        return {};
      })();
      const layerPayload = { layer_id: newLayerId, name };
      for (const key of ["type", "parent_id", "blend_mode", "opacity", "visible",
                         "alpha_lock", "clipping_mask", "mask_id", "z_index"]) {
        if (src[key] !== undefined && src[key] !== null) layerPayload[key] = src[key];
      }
      let metadata = srcPayload.metadata === undefined ? null : srcPayload.metadata;
      const FOLDED_PROP_KEYS = new Set(["visible", "locked", "alpha_lock", "clipping_mask",
                                        "opacity", "blend_mode", "z_index", "name",
                                        "parent_id", "mask_id", "type"]);
      for (const r of rows) {
        const a = (r && r.atom) || {};
        const ap = (a && a.payload) || {};
        if (a.kind !== "set_property" || ap.object_id || ap.layer_id !== layerId ||
            typeof ap.key !== "string" || FOLDED_PROP_KEYS.has(ap.key)) continue;
        if (ap.key === "metadata") metadata = ap.value;
        else if (metadata && typeof metadata === "object" && !Array.isArray(metadata)) {
          metadata = Object.assign({}, metadata, { [ap.key]: ap.value });
        }
      }
      if (metadata !== null && metadata !== undefined) layerPayload.metadata = metadata;
      for (const key of ["transform", "medium", "style_id"]) {
        if (srcPayload[key] !== undefined && srcPayload[key] !== null) {
          layerPayload[key] = srcPayload[key];
        }
      }
      const sourceLocked = src.locked === true;
      let seq = await putAtom(handle, doc, p2Envelope("create_layer", layerPayload));
      let objects = 0;
      for (const r of rows) {
        const a = (r && r.atom) || {};
        const apl = (a && a.payload) || {};
        if (P2_OBJECT_CREATE_KINDS.has(a.kind) && a.kind !== "supersede" &&
            apl.layer_id === layerId && typeof apl.object_id === "string") {
          const cp = Object.assign({}, apl, {
            layer_id: newLayerId,
            object_id: "obj_" + Date.now().toString(36) + "_" + objects,
          });
          seq = await putAtom(handle, doc, p2Envelope(a.kind, cp));
          objects++;
        }
      }
      if (sourceLocked) {
        seq = await putAtom(handle, doc, p2Envelope("set_property",
          { layer_id: newLayerId, key: "locked", value: true }));
      }
      const target = order.slice();
      target.splice(target.indexOf(layerId) + 1, 0, newLayerId);
      seq = await putAtom(handle, doc, p2Envelope("reorder_layers", { order: target }));
      return json({ ok: true, seq, head: seq, layer_id: newLayerId, from: layerId,
                    name, objects, z_index: target.indexOf(newLayerId), server: false,
                    note: "忠实复制：create_layer 带上源的 type／parent_id／blend_mode／opacity／"
                      + "visible／alpha_lock／clipping_mask／mask_id／transform／medium／style_id／"
                      + "metadata（源层锁着就在对象放完后补 set_property{locked}）；"
                      + "逐对象复制（共享 blob）＋完整重排；全部原子内核可识别" });
    }

    if (path === "/api/tools/reorder_layers") {
      const ids = Array.isArray(body.order) ? body.order
                : (Array.isArray(body.layer_ids) ? body.layer_ids : null);
      if (!ids || ids.length === 0) return p2Bad("reorder_layers 需要 order（完整图层 id 顺序，自底向上）");
      if (!ids.every((x) => typeof x === "string")) return p2Bad("order 必须全部是图层 id 字符串");
      const { layers } = p1LayerOrder(await atomsOf(handle, doc));
      const alive = new Set(layers.keys());
      const complete = ids.length === alive.size && new Set(ids).size === ids.length &&
                       ids.every((id) => alive.has(id));
      if (!complete) return p2Bad("order 必须是全部存活图层的完整顺序（期望 " + alive.size +
                                  " 个，实际 " + ids.length + " 个）");
      const atom = p2Envelope("reorder_layers", { order: ids });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, head: seq, order: ids, server: false,
                    note: "已在本地原子日志写入 reorder_layers（list_layers 推导会换序）" });
    }

    if (path === "/api/tools/brush_preview") {
      const _inkPrev = body ? [body.ink_tone, body.ink_load, body.wet_ink, body.paper_type, body.bristle_split, body.calligraphy, body.ink_type] : [];
      void _inkPrev;
      const boolArg = (key) => {
        const value = body[key];
        if (value === undefined || value === null) return { value: false };
        if (typeof value !== "boolean") {
          return { err: p2Bad(key + " 必须是布尔值，得到 " + JSON.stringify(value)) };
        }
        return { value };
      };
      const wantIncludeImage = boolArg("include_image");
      if (wantIncludeImage.err) return wantIncludeImage.err;
      const wantReturnImage = boolArg("return_image");
      if (wantReturnImage.err) return wantReturnImage.err;
      const wantReadCanvas = boolArg("read_canvas");
      if (wantReadCanvas.err) return wantReadCanvas.err;
      let maxPx = null;
      if (body.max_px !== undefined && body.max_px !== null) {
        const raw = body.max_px;
        if (typeof raw !== "number" || !Number.isInteger(raw) || raw < 0) {
          return p2Bad("参数 max_px 必须是不小于 0 的整数（长边上限，钳到 1..=8192），得到 "
                       + JSON.stringify(raw));
        }
        maxPx = Math.min(8192, Math.max(1, raw));
      } else if (wantReturnImage.value) {
        maxPx = 512;
      }
      const wantsImage = wantIncludeImage.value || wantReturnImage.value;
      const brushName = body.brush;
      if (typeof brushName !== "string" || !brushName) {
        return json({ ok: false, error: "missing_brush", error_code: "missing_brush",
                      reason: "brush_preview 需要 brush（笔刷名）", server: false }, 400);
      }
      const size = body.size == null ? 24 : Number(body.size);
      if (!(size > 0)) {
        return json({ ok: false, error: "invalid_size", error_code: "invalid_size",
                      reason: "size 必须大于 0", server: false }, 400);
      }
      if (size > 512) {
        return json({ ok: false, error: "invalid_size", error_code: "invalid_size",
                      reason: "预览的 size 上限是 512（要给的是 " + size + "）", server: false }, 400);
      }
      try {
        const mod = await __loaders.wasm();
        await ensureWasmInit(mod);
        const { fetchBrushText, paintWithKernel } = await __loaders.brushLocal();
        let pts;
        if (Array.isArray(body.points) && body.points.length > 0) {
          pts = body.points.map((p) => [Number(p[0]), Number(p[1]),
                                        p[2] == null ? 0.5 : Number(p[2])]);
        } else {
          pts = p1PreviewPoints(size);
        }
        const radius = size / 2 + 4;
        const xs = pts.map((p) => p[0]), ys = pts.map((p) => p[1]);
        const x0 = Math.floor(Math.min(...xs) - radius);
        const y0 = Math.floor(Math.min(...ys) - radius);
        const w = Math.max(1, Math.ceil(Math.max(...xs) + radius) - x0);
        const h = Math.max(1, Math.ceil(Math.max(...ys) + radius) - y0);
        const region = { x: 0, y: 0, w, h };
        const localPts = pts.map((p) => [p[0] - x0, p[1] - y0, p[2]]);
        let entryK = kernels.get(doc);
        if (!entryK) {
          const c2 = (await atomsOf(handle, doc)).find((r) => r.atom && r.atom.kind === "create_document");
          const w2 = (c2 && c2.atom.payload && c2.atom.payload.width) || 1024;
          const h2 = (c2 && c2.atom.payload && c2.atom.payload.height) || 1024;
          entryK = { k: new mod.WasmKernel(doc, 256, w2, h2, 256 * 1024 * 1024), w: w2, h: h2 };
          kernels.set(doc, entryK);
        }
        const myb = await fetchBrushText(brushName.endsWith(".myb") ? brushName : brushName + ".myb");
        const rgba = await withKernel(doc, () => paintWithKernel(entryK.k, {
          myb, points: localPts, size, color: body.color ?? null, region,
        }));
        let painted = 0;
        for (let i = 3; i < rgba.length; i += 4) if (rgba[i] > 0) painted++;
        const png = await encodePngRgba(w, h, rgba);
        let imageBlock = null;
        let imageW = w, imageH = h;
        if (wantsImage) {
          let imageBytes = png;
          if (maxPx !== null && (w > maxPx || h > maxPx)) {
            const ratio = maxPx / Math.max(w, h);
            imageW = Math.max(1, Math.round(w * ratio));
            imageH = Math.max(1, Math.round(h * ratio));
            const small = p2cResampleBilinear(rgba, w, h, imageW, imageH);
            if (small) {
              imageBytes = await encodePngRgba(imageW, imageH, small);
            } else {
              imageW = w; imageH = h;
            }
          }
          imageBlock = { mime_type: "image/png", data: p2cB64(imageBytes),
                         width: imageW, height: imageH };
        }
        const digest = await crypto.subtle.digest("SHA-256", png);
        const hex = Array.from(new Uint8Array(digest)).map((b) => b.toString(16).padStart(2, "0")).join("");
        const blobHash = "sha256:" + hex;
        const { putBlob } = await import("./store.js");
        await putBlob(handle, blobHash, png);
        const thumbUrl = URL.createObjectURL(new Blob([png], { type: "image/png" }));
        const preview = { ok: true, brush: brushName, width: w, height: h,
                          painted_pixels: painted, steps: localPts.length,
                          blob_hash: blobHash, thumb_url: thumbUrl, mime_type: "image/png",
                          size: png.length, server: false };
        if (wantReadCanvas.value) {
          preview.read_canvas = true;
          preview.read_canvas_effective = false;
          preview.read_canvas_note = "本地 brush_preview 不读文档画布底图：预览底仍为空白（与服务端 read_canvas_effective=false 同口径显式回执，不静默忽略）";
        }
        if (imageBlock) {
          preview.image = imageBlock;
          if (imageW !== w || imageH !== h) {
            preview.scaled_from = [w, h];
            preview.max_px = maxPx;
            preview.scaled_note = "原图 " + w + "×" + h + " 超过 max_px=" + maxPx
              + " ⇒ 已**自动缩小**到 " + imageW + "×" + imageH + " 内嵌；要看原尺寸请传 max_px="
              + Math.max(w, h);
          }
        }
        return json(preview);
      } catch (err) {
        const reason = String((err && err.message) || err);
        return json({ ok: false, error: "preview_failed", error_code: "preview_failed",
                      reason, server: false }, 500);
      }
    }

    if (path === "/api/tools/import_image") {
      const pl = (body && body.payload) || {};
      const bitmap = body.bitmap || pl.bitmap || {};
      const blobHash = bitmap.blob_hash || body.blob_hash || pl.blob_hash;
      const layerId = typeof body.layer_id === "string" ? body.layer_id
        : (typeof pl.layer_id === "string" ? pl.layer_id : null);
      if (layerId === null) {
        return p2ToolFailure(400, "invalid_argument", "缺少必填参数 layer_id", null);
      }
      const rawLocalPath = body.path ?? pl.path;
      const localPath = typeof rawLocalPath === "string" ? rawLocalPath : null;
      if (typeof blobHash !== "string" || !blobHash) {
        const msg = localPath
          ? "浏览器离线模式无法直接读取本地路径 path，请先 POST /api/blob 存图或改用服务端 MCP"
          : "import_image 需要 bitmap.blob_hash（先 POST /api/blob 存图再导入）";
        return json({ ok: false, error: "missing_blob_hash", error_code: "missing_blob_hash",
                      reason: msg, server: false }, 400);
      }
      const { getBlob } = await import("./store.js");
      const bytes = await getBlob(handle, blobHash);
      const region = body.region || pl.region || {};
      const x = Number(region.x ?? body.x ?? pl.x ?? 0);
      const y = Number(region.y ?? body.y ?? pl.y ?? 0);
      const w = Number(region.w ?? body.width ?? pl.width ?? 0);
      const h = Number(region.h ?? body.height ?? pl.height ?? 0);
      if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) {
        return json({ ok: false, error: "missing_bitmap_size", error_code: "missing_bitmap_size",
                      reason: "import_image 需要位图尺寸（region.w/h 或 width/height）⇒ 否则渲染器把它当「不支持的原语」跳过 ⇒ 画面什么都不出",
                      server: false }, 400);
      }
      const objectId = body.object_id || pl.object_id || p2cNewObjectId();
      const mime = String(bitmap.mime_type || (pl.bitmap && pl.bitmap.mime_type) || "image/x-yanshi-raw");
      const atom = p2Envelope("import_image", {
        type: "raster_patch",
        bitmap: { blob_hash: blobHash, mime_type: mime,
                  size: bytes ? bytes.length : (Number(bitmap.size) || 0) },
        width: w, height: h,
        region: { x, y, w, h },
        layer_id: layerId,
        object_id: objectId,
      });
      if (!bytes) {
        return p2ToolFailure(404, "reference_not_found",
                             "原子 " + atom.id + " 引用的 blob 尚未上传（违反提交顺序协议）",
                             { blob: blobHash });
      }
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const guard = p2RefGuard(rows, p2PresetLayers(rows, neutral), neutral, "import_image",
                               { object_id: objectId, layer_id: layerId });
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, head: seq, object_id: objectId,
                    blob_hash: blobHash, layer_id: layerId,
                    x, y, width: w, height: h, server: false,
                    note: "已在本地原子日志写入 import_image（净荷含 bitmap＋region＋宽高 ⇒ 渲染器 parse_raster_patch 能取出并落位 ✓）" });
    }

    if (path === "/api/tools/get_undo_status") {
      const rows = await atomsOf(handle, doc);
      const undoCollect = __p2CollectGestures(rows, true);
      const redoCollect = __p2CollectGestures(rows, false);
      return json({ ok: true,
                    undoable_gestures: undoCollect.gestures.length,
                    redoable_gestures: redoCollect.gestures.length,
                    remaining_gestures: undoCollect.gestures.length,
                    ignored_atoms: undoCollect.ignored, server: false,
                    note: "只读查询：没有改动任何内容（与本地 undo_last／redo_last 同一套归并）" });
    }

    if (path === "/api/tools/set_preferences") {
      const values = (body && body.preferences) || (body && body.values);
      if (!values || typeof values !== "object" || Array.isArray(values)) {
        return json({ ok: false, error: "invalid_preferences", error_code: "invalid_preferences",
                      reason: "set_preferences 需要 preferences（对象 {键: 值}）", server: false }, 400);
      }
      const merged = await p1ReadPreferences(handle, null);
      for (const k of Object.keys(values)) {
        if (values[k] == null) {
          delete merged[k];
          await wrap(tx(handle, "prefs", "readwrite").delete(k));
        } else {
          merged[k] = values[k];
          await wrap(tx(handle, "prefs", "readwrite").put({ key: k, value: values[k] }));
        }
      }
      return json({ ok: true, preferences: merged, server: false,
                    hint: "值为 null 表示删除该键；这里是合并，没提到的键不动" });
    }

    if (path === "/api/tools/create_selection") {
      const rows0 = await atomsOf(handle, doc);
      const fromMask = p2ResolveFromRegion(body, "from_mask", "蒙版", "mask_id", false, rows0);
      if (fromMask.err) return fromMask.err;
      const chk = p2CheckRegionArgs(body, "selection_id", fromMask.clone);
      if (chk.err) return chk.err;
      const id = chk.payload.selection_id;
      const mode = chk.payload.mode;
      const existing = p2DescribeRegions(rows0).selections.get(id);
      if (mode === "new") {
        if (existing && !existing.deleted) {
          return p2Precon("选区 " + id + " 已存在（要改它请传 mode=add/subtract/intersect）");
        }
      } else if (existing && existing.deleted) {
        return p2Precon("选区 " + id + " 已删除，无法 mode=" + mode);
      } else if (existing) {
        return p2ToolFailure(501, "not_implemented_locally",
          "选区 " + id + " 的 mode=" + mode + " 需要位图布尔合并（服务端 `merge_selection_shapes`），"
          + "本地没有光栅化/PNG 编码 ⇒ **没有写入任何原子**（旧选区保持原样）。"
          + "否则「合并」会被静默降级成「覆盖」。请在联网（服务端）模式下用它，"
          + "或先 delete_selection 再用 mode=new 重建。");
      }
      const seq = await putAtom(handle, doc, p2Envelope("create_selection", chk.payload));
      return json({ ok: true, seq, server: false, selection_id: id,
                    note: "已在本地原子日志写入 create_selection" });
    }

    if (path === "/api/tools/delete_selection") {
      const selectionId = body.selection_id;
      if (typeof selectionId !== "string" || !selectionId) return p2Bad("selection_id 必填（字符串）");
      const seq = await putAtom(handle, doc, p2Envelope("tombstone", { selection_id: selectionId }));
      return json({ ok: true, seq, server: false, selection_id: selectionId,
                    note: "已在本地原子日志写入 tombstone（选区删除语义）" });
    }

    if (path === "/api/tools/create_mask") {
      const rows = await atomsOf(handle, doc);
      const fromSelection = p2ResolveFromRegion(body, "from_selection", "选区", "selection_id",
                                                true, rows);
      if (fromSelection.err) return fromSelection.err;
      const chk = p2CheckRegionArgs(body, "mask_id", fromSelection.clone);
      if (chk.err) return chk.err;
      const existing = p2DescribeRegions(rows).masks.get(chk.payload.mask_id);
      if (existing && !existing.deleted) {
        return p2ToolFailure(409, "precondition_failed",
          "蒙版 " + chk.payload.mask_id + " 已存在");
      }
      const seq = await putAtom(handle, doc, p2Envelope("create_mask", chk.payload));
      return json({ ok: true, seq, server: false, mask_id: chk.payload.mask_id,
                    note: "已在本地原子日志写入 create_mask" });
    }

    if (path === "/api/tools/delete_mask") {
      const specBad = p2ValidateArgsFor("delete_mask", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const maskId = body.mask_id;
      const rows = await atomsOf(handle, doc);
      const masks = p2DescribeRegions(rows).masks;
      const existing = masks.get(maskId);
      if (!existing || existing.deleted) {
        return p2ToolFailure(404, "reference_not_found", "引用的蒙版 " + maskId + " 不存在");
      }
      const atom = p2Envelope("delete_mask", { mask_id: maskId });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, seq, server: false, mask_id: maskId,
                    note: "已在本地原子日志写入 delete_mask（蒙版墓碑语义，撤销可复原）" });
    }

    if (path === "/api/tools/create_range_mask") {
      const specBad = p2ValidateArgsFor("create_range_mask", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const maskId = typeof body.mask_id === "string" ? body.mask_id : "";
      const layerId = typeof body.layer_id === "string" ? body.layer_id : "";
      const rangeName = typeof body.range === "string" ? body.range : "luminance";
      const numberIn = (key, lo, hi, def) => {
        const raw = body[key];
        if (typeof raw === "number") {
          if (Number.isFinite(raw) && raw >= lo && raw <= hi) return { value: raw };
          return { error: p2Bad(`${key} 必须在 [${p2RustNum(lo)}，${p2RustNum(hi)}] 内，`
                                + `得到 ${p2RustNum(raw)}`) };
        }
        if (def !== null && def !== undefined) return { value: def };
        return { error: p2Bad(`${key} 是必填参数`) };
      };
      let range;
      if (rangeName === "luminance") {
        const low = numberIn("low", 0.0, 1.0, 0.0);
        if (low.error) return low.error;
        const high = numberIn("high", 0.0, 1.0, 1.0);
        if (high.error) return high.error;
        if (p2Fr(low.value) > p2Fr(high.value)) {
          return p2Bad(`low 必须 ≤ high，得到 low=${p2F32Text(low.value)}、high=${p2F32Text(high.value)}`);
        }
        const smoothness = numberIn("smoothness", 0.0, 0.5, 0.05);
        if (smoothness.error) return smoothness.error;
        range = { kind: "luminance", low: p2Fr(low.value), high: p2Fr(high.value),
                  smoothness: p2Fr(smoothness.value) };
      } else if (rangeName === "color") {
        const hue = numberIn("hue", 0.0, 360.0, null);
        if (hue.error) return hue.error;
        const width = numberIn("hue_width", 0.0, 360.0, 60.0);
        if (width.error) return width.error;
        if (p2Fr(width.value) <= 0.0) {
          return p2Bad(`hue_width 必须大于 0（窗全宽），得到 ${p2F32Text(width.value)}`);
        }
        const smoothness = numberIn("smoothness", 0.0, 1.0, 0.25);
        if (smoothness.error) return smoothness.error;
        range = { kind: "color", hue: p2Fr(hue.value), width: p2Fr(width.value),
                  smoothness: p2Fr(smoothness.value) };
      } else {
        return p2Bad(`range 只收 luminance / color，得到 ${rangeName}`);
      }
      const invert = body.invert === true; // **`as_bool` 认不出 ⇒ `unwrap_or(false)` ✓**
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      const layer = layers.has(layerId) ? layers.get(layerId) : null;
      if (!layer) {
        return p2ToolFailure(404, "reference_not_found", `图层 ${layerId} 不存在`, null);
      }
      if (!layer.alive) {
        return p2ToolFailure(404, "reference_not_found",
                             `图层 ${layerId}（「${layer.name}」）已删除`, null);
      }
      const size = p2cDocSize(rows);
      const canvasW = size.w, canvasH = size.h;
      const layerObjects = p2ObjectSummaries(rows, { layerFilter: layerId, includeHidden: true });
      if (layerObjects.length === 0) {
        return p2Precon(`图层 ${layerId} 没有任何对象 ⇒ 没有可采样的像素`);
      }
      if (layerObjects.every((o) => o.type === "adjustment" || o.type === "filter")) {
        return p2Precon(`图层 ${layerId} 只有调整/滤镜对象，没有可采样的像素`);
      }
      const pixels = canvasW * canvasH;
      const estimated = pixels * 5;
      const budget = 2048 * 1024 * 1024;
      if (estimated > budget) {
        return p2ToolFailure(503, "resource_exhausted",
          `范围遮罩估算内存 ${Math.floor(estimated / 1048576)} MB 超过文档内存预算 `
          + `${Math.floor(budget / 1048576)} MB（${canvasW}×${canvasH} 像素 × 5 B/px）`
          + `⇒ 拒绝烘焙（调大 YANSHI_DOC_MEMORY_BUDGET_MB 或先缩小画布）`, null);
      }
      const props = p2LayerRenderProps(rows);
      let rendered;
      try {
        rendered = await p2cRenderRgba(0, 0, canvasW, canvasH,
                                       p2LayerScopeAtoms(rows, props, layerId));
      } catch (err) { return p2cKernel501(err); }
      if (rendered.error || !rendered.rgba || rendered.rgba.length === 0) {
        return p2Precon(`图层 ${layerId} 渲染为空 ⇒ 它是空层或纯调整层，没有可采样的像素：`
          + String(rendered.error || "渲染器一个字节都没吐"));
      }
      const renderW = rendered.w, renderH = rendered.h;
      const rgba = rendered.rgba;
      let anyOpaque = false;
      for (let i = 3; i < rgba.length; i += 4) if (rgba[i] !== 0) { anyOpaque = true; break; }
      if (!anyOpaque) {
        return p2Precon(`图层 ${layerId} 全幅透明 ⇒ 没有可采样的像素`);
      }
      const grid = p2BakeRangeGrid(rgba, renderW, renderH, range, invert);
      let matched = 0;
      let sum = 0;
      for (let i = 0; i < grid.length; i++) {
        if (grid[i] > 0) matched += 1;
        sum += grid[i];
      }
      const mean = sum / (grid.length * 255.0);
      let png;
      try {
        png = await encodePngL8(renderW, renderH, grid);
      } catch (err) {
        return p2ToolFailure(500, "internal_error",
          `本地 L8 PNG 编码失败（${renderW}×${renderH}）：` + String((err && err.message) || err), null);
      }
      let blobHash;
      try {
        blobHash = await p2cPutCompositeBlob(png);
      } catch (err) { return p2cKernel501(err); }
      if (!blobHash) {
        return p2ToolFailure(501, "kernel_unavailable",
          "内核 blob_put 未返回哈希 ⇒ 本地不猜", null);
      }
      const { putBlob } = await import("./store.js");
      await putBlob(handle, blobHash, png);
      const maskAtom = p2Envelope("create_mask", {
        mask_id: maskId,
        shape: { kind: "rect", bbox: { x: 0, y: 0, w: canvasW, h: canvasH } },
        feather: 0.0,
        mode: "new",
        invert: false,
        patches: [{ bbox: [0, 0, renderW, renderH], target_u8: 255, op: "replace_all", blob: blobHash }],
        refs: { blobs: [blobHash] },
      });
      const liveMask = p2DescribeRegions(rows).masks.get(maskId);
      if (liveMask && !liveMask.deleted) {
        return p2ToolFailure(409, "precondition_failed", `蒙版 ${maskId} 已存在`,
                             { atom_id: maskAtom.id });
      }
      const seq = await putAtom(handle, doc, maskAtom);
      const response = { ok: true, seq, head: seq, server: false,
                         coverage_matched_pixels: matched,
                         coverage_matched_ratio: matched / grid.length,
                         coverage_mean: mean };
      response.range = rangeName;
      response.source_layer_id = layerId;
      response.baked = range.kind === "color"
        ? { range: "color", hue: range.hue, hue_width: range.width,
            smoothness: range.smoothness, invert }
        : { range: "luminance", low: range.low, high: range.high,
            smoothness: range.smoothness, invert };
      response.note = "烘焙快照：遮罩取自源图层当前渲染的像素，源图层此后的修改不传播；"
        + "明度为 sRGB 编码值的 Rec709 加权（显示空间）；invert 已烤进网格。"
        + "挂到调整层：set_property{layer_id, key: \"mask_id\", value: <mask_id>}。";
      return json(response);
    }

    if (path === "/api/tools/lock_layer" || path === "/api/tools/unlock_layer") {
      const toolName = path.endsWith("/lock_layer") ? "lock_layer" : "unlock_layer";
      const specBad = p2ValidateArgsFor(toolName, body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const layerId = body.layer_id;
      const locked = path === "/api/tools/lock_layer";
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      const guard = p2RefGuard(rows, layers, neutral, "set_property", { layer_id: layerId });
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const seq = await putAtom(handle, doc, p2Envelope("set_property",
        { layer_id: layerId, key: "locked", value: locked }));
      return json({ ok: true, seq, server: false, layer_id: layerId, locked,
                    note: "服务端 lock/unlock 本体就是 set_property{key:locked}，本地照写同一原子" });
    }

    if (path === "/api/tools/set_layer_blend") {
      const specBad = p2ValidateArgsFor("set_layer_blend", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const layerId = body.layer_id;
      const mode = body.mode.toLowerCase();
      if (P2_BLEND_NAMES.indexOf(mode) < 0) {
        return p2Bad("未知混合模式 " + body.mode + " ⇒ 可用：" + P2_BLEND_NAMES.join(" / "));
      }
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      const guard = p2RefGuard(rows, layers, neutral, "set_property", { layer_id: layerId });
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const seq = await putAtom(handle, doc, p2Envelope("set_property",
        { layer_id: layerId, key: "blend_mode", value: mode }));
      return json({ ok: true, seq, server: false, layer_id: layerId, mode,
                    note: "服务端 set_layer_blend 本体就是 set_property{key:blend_mode}，本地照写同一原子" });
    }

    if (path === "/api/tools/delete_object") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const guard = p2RefGuard(rows, p2PresetLayers(rows, neutral), neutral, "tombstone",
                               { object_id: objectId });
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const seq = await putAtom(handle, doc, p2Envelope("tombstone", { object_id: objectId }));
      return json({ ok: true, seq, server: false, object_id: objectId,
                    note: "已在本地原子日志写入 tombstone（对象删除语义）" });
    }

    if (path === "/api/tools/update_object") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const patch = body.patch;
      if (!patch || typeof patch !== "object") return p2Bad("patch 必填（对象）");
      const KEYS = ["visible", "enabled", "locked", "z_index", "layer_id", "metadata", "type"];
      const hits = KEYS.filter((k) => patch[k] !== undefined);
      if (!hits.length) return p2Bad("patch 中没有可修改的对象属性；改笔用 update_stroke");
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      for (const k of hits) {
        const guard = p2RefGuard(rows, layers, neutral, "set_property",
                                 { object_id: objectId, key: k, value: patch[k] });
        if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
        const lock = p2LockGuard(rows, { kind: "set_property",
          payload: { object_id: objectId, key: k, value: patch[k] } });
        if (lock) return p2ToolFailure(lock.status, lock.code, lock.detail, lock.extra);
      }
      const seqs = [];
      for (const k of hits) {
        seqs.push(await putAtom(handle, doc, p2Envelope("set_property",
          { object_id: objectId, key: k, value: patch[k] })));
      }
      return json({ ok: true, seqs, count: seqs.length, head: seqs[seqs.length - 1],
                    server: false, object_id: objectId, keys: hits,
                    note: "服务端按 patch 键逐条写 set_property 原子，本地照做；本地层无 changeset 机制，逐条提交" });
    }

    if (path === "/api/tools/get_object") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const v = p2ObjectView(rows, objectId);
      if (!v.found) return p2Missing("对象 " + objectId + " 不存在");
      const out = { ok: true, server: false, derived_from: "atoms",
                    object_id: v.object_id, layer_id: v.layer_id, type: v.type,
                    visible: v.visible, locked: v.locked, z_index: v.z_index,
                    metadata: v.metadata, data: v.data, transform: v.transform,
                    deleted: v.deleted,
                    created_by: v.__create_id, deleted_by: v.__deleted_by,
                    note: "从原子日志推导；bbox 等需内核折叠的字段未推导" };
      if (body.include_history === true) out.version_chain = p2History(rows, objectId);
      return json(out);
    }

    if (path === "/api/tools/get_object_history") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const v = p2ObjectView(rows, objectId);
      if (!v.found) return p2Missing("对象 " + objectId + " 不存在");
      const versions = p2History(rows, objectId);
      const head = rows.length ? rows[rows.length - 1].seq : 0;
      return json({ ok: true, server: false, derived_from: "atoms",
                    object_id: objectId, type: v.type, deleted: v.deleted,
                    versions, count: versions.length, head_seq: head });
    }

    if (path === "/api/tools/move_object") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const payload = { object_id: objectId };
      if (body.delta && typeof body.delta === "object") {
        const dx = Number(body.delta.dx), dy = Number(body.delta.dy);
        payload.delta = { dx: Number.isFinite(dx) ? dx : 0, dy: Number.isFinite(dy) ? dy : 0 };
        payload.transform = { matrix: [1, 0, 0, 1, payload.delta.dx, payload.delta.dy],
                              pivot: [0, 0] };
      }
      if (body.transform && typeof body.transform === "object") payload.transform = body.transform;
      if (!payload.transform) return p2Bad("move_object 需要 delta 或 transform");
      const seq = await putAtom(handle, doc, p2Envelope("move", payload));
      return json({ ok: true, seq, server: false, object_id: objectId,
                    note: "已写入 move 原子；位移由内核折叠层按增量复合" });
    }

    if (path === "/api/tools/replace_object_data") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const data = body.data;
      if (!data || typeof data !== "object" || Array.isArray(data)) return p2Bad("data 必须是对象（必填）");
      const payload = { object_id: objectId, data };
      if (typeof body.type === "string") payload.type = body.type;
      const seq = await putAtom(handle, doc, p2Envelope("supersede", payload));
      return json({ ok: true, seq, server: false, object_id: objectId,
                    note: "已写入 supersede 原子（只替换 data，不碰其它属性）" });
    }

    if (path === "/api/tools/restore_object") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const v = p2ObjectView(rows, objectId);
      if (!v.found) return p2Missing("对象 " + objectId + " 从未存在过（日志里没有它的创建记录）");
      if (!v.tombstone_ids.length) return p2Bad("对象 " + objectId + " 没有被删除过，无需恢复");
      if (!v.deleted) {
        return json({ ok: true, server: false, object_id: objectId, restored: false,
                      note: "对象当前是活的（删除已被撤销过），无需恢复" });
      }
      const reverted = [];
      for (const tid of v.tombstone_ids) {
        await putAtom(handle, doc, p2Envelope("revert", { target: tid }));
        reverted.push(tid);
      }
      return json({ ok: true, server: false, object_id: objectId, restored: true, reverted,
                    note: "已按 tombstone 逐条写入 revert 原子；是否真正复活以内核折叠为准" });
    }

    if (path === "/api/tools/create_group") {
      const groupId = body.group_id, layerId = body.layer_id;
      if (typeof groupId !== "string" || !groupId) return p2Bad("group_id 必填（字符串）");
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      const members = Array.isArray(body.members)
        ? body.members.filter((m) => typeof m === "string") : [];
      const rows = await atomsOf(handle, doc);
      for (const m of members) {
        const mv = p2ObjectView(rows, m);
        if (!mv.found) return p2Missing("组成员 " + m + " 不存在");
        if (mv.type === "group") return p2Bad("本片不支持组嵌套（" + m + " 也是组）");
      }
      const seq = await putAtom(handle, doc, p2Envelope("create_object", {
        object_id: groupId, layer_id: layerId, type: "group",
        data: { members, group_transform: { matrix: [1, 0, 0, 1, 0, 0], pivot: [0, 0] } },
      }));
      return json({ ok: true, seq, server: false, group_id: groupId, members,
                    note: "已写入 create_object{type:group} 原子" });
    }

    if (path === "/api/tools/add_to_group") {
      const groupId = body.group_id, objectId = body.object_id;
      if (typeof groupId !== "string" || !groupId) return p2Bad("group_id 必填（字符串）");
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const gv = p2ObjectView(rows, groupId);
      if (!gv.found || gv.type !== "group") return p2Missing("组 " + groupId + " 不存在（或不是对象组）");
      const ov = p2ObjectView(rows, objectId);
      if (!ov.found) return p2Missing("对象 " + objectId + " 不存在");
      if (ov.type === "group") return p2Bad("本片不支持组嵌套（" + objectId + " 是组）");
      const members = Array.isArray(gv.members) ? gv.members.slice() : [];
      if (members.indexOf(objectId) < 0) members.push(objectId);
      const seq = await putAtom(handle, doc, p2Envelope("set_property",
        { object_id: groupId, key: "members", value: members }));
      return json({ ok: true, seq, server: false, group_id: groupId, members });
    }

    if (path === "/api/tools/remove_from_group") {
      const groupId = body.group_id, objectId = body.object_id;
      if (typeof groupId !== "string" || !groupId) return p2Bad("group_id 必填（字符串）");
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const gv = p2ObjectView(rows, groupId);
      if (!gv.found || gv.type !== "group") return p2Missing("组 " + groupId + " 不存在（或不是对象组）");
      const members = (Array.isArray(gv.members) ? gv.members : []).filter((m) => m !== objectId);
      const seq = await putAtom(handle, doc, p2Envelope("set_property",
        { object_id: groupId, key: "members", value: members }));
      return json({ ok: true, seq, server: false, group_id: groupId, members });
    }

    if (path === "/api/tools/set_group_transform") {
      const groupId = body.group_id;
      if (typeof groupId !== "string" || !groupId) return p2Bad("group_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const gv = p2ObjectView(rows, groupId);
      if (!gv.found || gv.type !== "group") return p2Missing("组 " + groupId + " 不存在（或不是对象组）");
      const delta = (body.delta && typeof body.delta === "object") ? body.delta : {};
      const dx = Number(delta.dx), dy = Number(delta.dy);
      if (!Number.isFinite(dx) || !Number.isFinite(dy)) {
        return p2Bad("set_group_transform 需要 {delta: {dx, dy}}（本片只支持平移）");
      }
      const seq = await putAtom(handle, doc, p2Envelope("set_property",
        { object_id: groupId, key: "group_transform", value: { dx, dy } }));
      return json({ ok: true, seq, server: false, group_id: groupId, delta: { dx, dy } });
    }

    if (path === "/api/tools/create_instance") {
      const instanceId = body.instance_id, layerId = body.layer_id, masterId = body.master_id;
      if (typeof instanceId !== "string" || !instanceId) return p2Bad("缺少必填参数 instance_id");
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      if (typeof masterId !== "string" || !masterId) return p2Bad("master_id 必填（字符串）");
      if (body.override !== undefined && body.override !== null) {
        return p2Bad("本片不支持 instance.override（需要设计 9.3 的缓存与依赖图传播）");
      }
      if (typeof body.sync_policy === "string" && body.sync_policy !== "all") {
        return p2Bad("本片只支持 sync_policy: all（收到 " + body.sync_policy + "）");
      }
      const rows = await atomsOf(handle, doc);
      const mv = p2ObjectView(rows, masterId);
      if (!mv.found) return p2Missing("master " + masterId + " 不存在");
      const localTransform = (body.local_transform && typeof body.local_transform === "object")
        ? body.local_transform
        : { matrix: [1, 0, 0, 1, 0, 0], pivot: [0, 0] };
      const seq = await putAtom(handle, doc, p2Envelope("create_object", {
        object_id: instanceId, layer_id: layerId, type: "instance",
        data: { master_ref: { object_id: masterId, local_transform: localTransform },
                sync_policy: "all" },
      }));
      return json({ ok: true, seq, server: false, instance_id: instanceId, master_id: masterId,
                    note: "成环由内核折叠层拒绝（服务端同）；本地只做存在性校验" });
    }

    if (path === "/api/tools/detach_instance") {
      const instanceId = body.instance_id;
      if (typeof instanceId !== "string" || !instanceId) return p2Bad("缺少必填参数 instance_id");
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const iv = p2ObjectView(rows, instanceId);
      if (!iv.found || neutral.has(iv.__create_id)) {
        return p2Missing("实例 " + instanceId + " 不存在");
      }
      if (iv.type !== "instance") return p2Bad(instanceId + " 不是实例");
      const ref = iv.master_ref;
      const masterId = ref && typeof ref.object_id === "string" ? ref.object_id : null;
      if (!masterId) return p2Bad("实例缺少 master_ref.object_id");
      const mv = p2ObjectView(rows, masterId);
      if (!mv.found || neutral.has(mv.__create_id)) {
        return p2Missing("master " + masterId + " 不存在，无法脱离");
      }
      if (p2ObjectDeath(p2PresetLayers(rows, neutral), mv).deleted) {
        return p2Precon("master " + masterId + " 已被删除，无法脱离");
      }
      const meff = p2EffectiveData(mv);
      const local = ref.local_transform ? p2TransformFromJson(ref.local_transform)
                                        : { matrix: [1, 0, 0, 1, 0, 0], pivot: [0, 0] };
      const composed = p2ComposeTransforms(iv.transform, p2ComposeTransforms(local, mv.transform));
      const newId = (typeof body.object_id === "string" && body.object_id)
        ? body.object_id : "detached_" + p2Ulid();
      const newType = (meff.type !== undefined) ? meff.type : "shape";
      const changesetId = p2Ulid();
      const createGuard = p2RefGuard(rows, p2PresetLayers(rows, neutral), neutral,
                                     "create_object",
                                     { object_id: newId, layer_id: iv.layer_id });
      if (createGuard) {
        return p2ToolFailure(createGuard.status, createGuard.code, createGuard.detail, createGuard.extra);
      }
      const createAtom = p2Envelope("create_object", {
        object_id: newId, layer_id: iv.layer_id, type: newType,
        data: meff, transform: { matrix: composed.matrix, pivot: composed.pivot },
      });
      createAtom.changeset_id = changesetId;
      const created = await putAtom(handle, doc, createAtom);
      const tombPayload = { object_id: instanceId };
      const tombGuard = p2RefGuard(rows, p2PresetLayers(rows, neutral), neutral,
                                   "tombstone", tombPayload);
      if (tombGuard) {
        return p2ToolFailure(tombGuard.status, tombGuard.code, tombGuard.detail, tombGuard.extra);
      }
      const tombAtom = p2Envelope("tombstone", tombPayload);
      tombAtom.changeset_id = changesetId;
      const removed = await putAtom(handle, doc, tombAtom);
      return json({ ok: true, detached_id: newId, removed_instance: instanceId,
                    changeset_id: changesetId, head: removed, created_head: created,
                    server: false,
                    note: "副本数据取自 master 的折叠 data，变换 = 实例自身 ∘ local ∘ master；" +
                          "两步同属一个变更集（revert_changeset 可整体撤销，但不会自动回滚）" });
    }

    if (path === "/api/tools/link_to_master") {
      const instanceId = body.instance_id, masterId = body.master_id;
      if (typeof instanceId !== "string" || !instanceId) return p2Bad("缺少必填参数 instance_id");
      if (typeof masterId !== "string" || !masterId) return p2Bad("master_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const iv = p2ObjectView(rows, instanceId);
      if (!iv.found) return p2Missing("实例 " + instanceId + " 不存在");
      if (iv.type !== "instance") return p2Bad(instanceId + " 不是实例");
      const mv = p2ObjectView(rows, masterId);
      if (!mv.found) return p2Missing("master " + masterId + " 不存在");
      const localTransform = iv.local_transform || { matrix: [1, 0, 0, 1, 0, 0], pivot: [0, 0] };
      const seq = await putAtom(handle, doc, p2Envelope("set_property", {
        object_id: instanceId, key: "master_ref",
        value: { object_id: masterId, local_transform: localTransform },
      }));
      return json({ ok: true, seq, server: false, instance_id: instanceId, master_id: masterId,
                    note: "保留原 local_transform，只换指向（服务端 write_link_to_master 语义）" });
    }

    const p2cKnownKinds = ["create_document","create_layer","create_object","create_selection",
      "create_mask","create_style","create_checkpoint","import_image","draw_stroke","fill",
      "draw_shape","draw_text","erase","retouch","liquify","supersede","move","transform",
      "set_property","reorder_layers","tombstone","revert","reapply","checkpoint","tag",
      "declare_head","comment","suggest","accept_suggestion","reject_suggestion"];
    function p2cNewObjectId() {
      __p2cCtr += 1;
      return "obj_" + Date.now().toString(36) + "_" + __p2cCtr.toString(36);
    }
    function p2cDocSize(rows) {
      const c = rows.map((r) => (r && r.atom) || {}).find((a) => a.kind === "create_document");
      const pl = (c && c.payload) || {};
      const folded = p2FoldDocSize(rows);
      if (folded) {
        return { w: folded.w, h: folded.h,
                 color_space: pl.color_space || "srgb",
                 background: (pl.background && typeof pl.background === "object")
                   ? pl.background : { r: 255, g: 255, b: 255, a: 255 },
                 raw_width: Number(pl.width) || 0,
                 raw_height: Number(pl.height) || 0 };
      }
      return { w: Number(pl.width) > 0 ? Number(pl.width) : 1024,
               h: Number(pl.height) > 0 ? Number(pl.height) : 1024,
               color_space: pl.color_space || "srgb",
               background: (pl.background && typeof pl.background === "object")
                 ? pl.background : { r: 255, g: 255, b: 255, a: 255 },
               raw_width: Number(pl.width) || 0,
               raw_height: Number(pl.height) || 0 };
    }
    async function p2cKernelFor() {
      let mod = null;
      try {
        mod = await __loaders.wasm();
        await ensureWasmInit(mod);
      } catch (err) {
        throw new Error("kernel_unavailable: /wasm/yanshi_wasm.js 未加载（" +
                        String((err && err.message) || err) + "）");
      }
      let entry = kernels.get(doc);
      if (!entry) {
        const rows = await atomsOf(handle, doc);
        const { w, h } = p2cDocSize(rows);
        entry = { k: new mod.WasmKernel(doc, 256, w, h, 256 * 1024 * 1024), w, h };
        kernels.set(doc, entry);
      }
      return { mod, entry };
    }
    async function p2cPutCompositeBlob(bytes) {
      const { entry } = await p2cKernelFor();
      const raw = String(await withKernel(doc, () => entry.k.blob_put(bytes)) || "");
      let hash = raw;
      try { const o = JSON.parse(raw); if (o && o.blob_hash) hash = String(o.blob_hash); } catch (e) {}
      if (!hash) throw new Error("内核未返回 blob hash");
      return hash;
    }
    function p2cKernel501(err) {
      return json({ ok: false, error: "kernel_unavailable", endpoint: path,
                    reason: "本地内核不可用 ⇒ " + String((err && err.message) || err).slice(0, 300),
                    server: false }, 501);
    }
    function p2PackbitsRow(row, out) {
      let at = 0;
      while (at < row.length) {
        const control = (row[at] << 24) >> 24; // 按 i8 解释 ✓（无符号字节 128..255 ⇒ 负 ✓）
        at += 1;
        if (control >= 0) {
          const count = control + 1;
          const end = at + count;
          if (end > row.length) return { error: "PackBits 原样段截断" };
          for (let i = at; i < end; i += 1) out.push(row[i]);
          at = end;
        } else if (control !== -128) {
          const count = 1 - control;
          if (at >= row.length) return { error: "PackBits 重复段截断" };
          const value = row[at];
          at += 1;
          for (let i = 0; i < count; i += 1) out.push(value);
        }
      }
      return null;
    }
    function p2DecodePsd(bytes) {
      const u16 = (at) => (at + 2 <= bytes.length ? (bytes[at] << 8) | bytes[at + 1] : null);
      const u32 = (at) => (at + 4 <= bytes.length
        ? ((bytes[at] << 24) | (bytes[at + 1] << 16) | (bytes[at + 2] << 8) | bytes[at + 3]) >>> 0
        : null);
      const fail = (detail) => ({ detail });
      if (bytes.length < 26) return fail("文件太短，不像 PSD");
      if (bytes[0] !== 0x38 || bytes[1] !== 0x42 || bytes[2] !== 0x50 || bytes[3] !== 0x53) {
        return fail("缺少 PSD 签名 8BPS");
      }
      const versionField = u16(4);
      const version = versionField == null ? 0 : versionField;
      if (version !== 1) {
        return fail(`PSD 版本 ${version} 不支持（只支持版本 1；版本 2 是 PSB 大文档格式）`);
      }
      const channelsField = u16(12);
      const channels = channelsField == null ? 0 : channelsField;
      const heightField = u32(14);
      const height = heightField == null ? 0 : heightField;
      const widthField = u32(18);
      const width = widthField == null ? 0 : widthField;
      const depthField = u16(22);
      const depth = depthField == null ? 0 : depthField;
      const modeField = u16(24);
      const mode = modeField == null ? 0 : modeField;
      if (width === 0 || height === 0) return fail("PSD 的宽或高为 0");
      if (depth !== 8) return fail(`位深 ${depth} 不支持（只支持 8 位；16/32 位请先导出为 8 位）`);
      if (mode !== 3) return fail(`色彩模式 ${mode} 不支持（只支持 RGB=3；灰度/CMYK/索引色请先转换）`);
      let at = 26;
      const colorModeLen = u32(at);
      if (colorModeLen == null) return fail("色彩模式数据段截断");
      at += 4 + colorModeLen;
      const resourcesLen = u32(at);
      if (resourcesLen == null) return fail("图像资源段截断");
      at += 4 + resourcesLen;
      const layersLen = u32(at);
      if (layersLen == null) return fail("图层与蒙版段截断");
      at += 4 + layersLen;
      if (at + 2 > bytes.length) return fail("合成图段截断（缺少压缩方式）");
      const compression = u16(at);
      if (compression == null) return fail("缺少压缩方式");
      at += 2;
      const pixels = width * height;
      if (!Number.isSafeInteger(pixels)) return fail("尺寸过大");
      const channels16 = Math.min(Math.max(channels, 1), 4);
      let raw;
      if (compression === 0) {
        const need = pixels * channels16;
        if (at + need > bytes.length) return fail("合成图数据不足（原始压缩）");
        raw = bytes.slice(at, at + need);
      } else if (compression === 1) {
        const rows = height * channels16;
        const lengths = [];
        let cursor = at;
        for (let i = 0; i < rows; i += 1) {
          const value = u16(cursor);
          if (value == null) return fail("RLE 行长度表截断");
          lengths.push(value);
          cursor += 2;
        }
        raw = [];
        for (const length of lengths) {
          const end = cursor + length;
          if (end > bytes.length) return fail("RLE 数据截断");
          const err = p2PackbitsRow(bytes.subarray(cursor, end), raw);
          if (err) return fail(err.error);
          cursor = end;
        }
      } else {
        return fail(`压缩方式 ${compression} 不支持（只支持 0=原始 与 1=RLE；ZIP 压缩是 PSB 才有的）`);
      }
      if (raw.length < pixels * channels16) return fail("合成图数据不足（解压后）");
      const rgba = new Uint8Array(pixels * 4);
      for (let i = 0; i < pixels; i += 1) {
        const r = raw[i];
        const g = channels16 > 1 ? raw[pixels + i] : r;
        const b = channels16 > 2 ? raw[pixels * 2 + i] : r;
        const a = channels16 > 3 ? raw[pixels * 3 + i] : 255;
        rgba[i * 4] = r; rgba[i * 4 + 1] = g; rgba[i * 4 + 2] = b; rgba[i * 4 + 3] = a;
      }
      return { width, height, rgba };
    }
    async function p2cRenderPng(x, y, w, h) {
      const { entry } = await p2cKernelFor();
      return await withKernel(doc, async () => {
        const k = entry.k;
        const atoms = await atomsOf(handle, doc);
        const fold = String(k.load_atoms_json(JSON.stringify(atoms.map((r) => r.atom))) || "");
        const bx = Math.max(0, Math.min(Math.floor(x), entry.w));
        const by = Math.max(0, Math.min(Math.floor(y), entry.h));
        const bw = Math.max(1, Math.min(Math.ceil(w), entry.w - bx));
        const bh = Math.max(1, Math.min(Math.ceil(h), entry.h - by));
        const png = k.render_region_png(bx, by, bw, bh);
        if (!png || png.length === 0) throw new Error("内核未产出字节（fold=" + fold.slice(0, 200) + "）");
        return { png: png instanceof Uint8Array ? png : new Uint8Array(png), w: bw, h: bh, fold };
      });
    }
    async function p2cRenderRgba(x, y, w, h) {
      const { entry } = await p2cKernelFor();
      return await withKernel(doc, async () => {
        const k = entry.k;
        const atoms = await atomsOf(handle, doc);
        const fold = String(k.load_atoms_json(JSON.stringify(atoms.map((r) => r.atom))) || "");
        const bx = Math.max(0, Math.min(Math.floor(x), entry.w));
        const by = Math.max(0, Math.min(Math.floor(y), entry.h));
        const bw = Math.max(1, Math.min(Math.ceil(w), entry.w - bx));
        const bh = Math.max(1, Math.min(Math.ceil(h), entry.h - by));
        const rgba = k.render_region_rgba(bx, by, bw, bh);
        if (!rgba || rgba.length < bw * bh * 4) {
          throw new Error("内核未产出 RGBA 字节（fold=" + fold.slice(0, 200) + "）");
        }
        return { rgba: rgba instanceof Uint8Array ? rgba : new Uint8Array(rgba),
                 w: bw, h: bh, fold };
      });
    }
    async function p2cPutImportImage({ layerId, rgba, w, h, region, source, objectId }) {
      const { entry } = await p2cKernelFor();
      const raw = String(await withKernel(doc, () => entry.k.blob_put(rgba)) || "");
      let blobHash = raw;
      try { const o = JSON.parse(raw); if (o && o.blob_hash) blobHash = String(o.blob_hash); } catch (e) {}
      if (!blobHash) throw new Error("内核未返回 blob hash");
      const { putBlob } = await import("./store.js");
      await putBlob(handle, blobHash, rgba);
      const seq = await putAtom(handle, doc, p2Envelope("import_image", {
        type: "raster_patch",
        bitmap: { blob_hash: blobHash, mime_type: "image/x-yanshi-raw", size: rgba.length },
        width: w, height: h, layer_id: layerId,
        object_id: objectId || p2cNewObjectId(),
        region, source: source || { kind: "generated" },
      }));
      return { seq, blob_hash: blobHash };
    }
    function p2cB64(u8) {
      const bytes = u8 instanceof Uint8Array ? u8 : new Uint8Array(u8 || []);
      if (typeof Buffer !== "undefined" && Buffer.from) return Buffer.from(bytes).toString("base64");
      let s = "";
      for (let i = 0; i < bytes.length; i += 8192) {
        s += String.fromCharCode.apply(null, bytes.subarray(i, i + 8192));
      }
      return btoa(s);
    }
    function p2cResampleBilinear(src, srcW, srcH, dstW, dstH) {
      if (!srcW || !srcH || !dstW || !dstH) return null;
      if (!src || src.length !== srcW * srcH * 4) return null;
      const out = new Uint8Array(dstW * dstH * 4);
      for (let y = 0; y < dstH; y++) {
        const fy = (y + 0.5) * srcH / dstH - 0.5;
        const y0 = Math.max(0, Math.floor(fy));
        const y1 = Math.min(y0 + 1, srcH - 1);
        const wy = Math.min(1, Math.max(0, fy - Math.floor(fy)));
        for (let x = 0; x < dstW; x++) {
          const fx = (x + 0.5) * srcW / dstW - 0.5;
          const x0 = Math.max(0, Math.floor(fx));
          const x1 = Math.min(x0 + 1, srcW - 1);
          const wx = Math.min(1, Math.max(0, fx - Math.floor(fx)));
          const to = (y * dstW + x) * 4;
          for (let c = 0; c < 4; c++) {
            const at = (px, py) => src[(py * srcW + px) * 4 + c];
            const top = at(x0, y0) * (1 - wx) + at(x1, y0) * wx;
            const bottom = at(x0, y1) * (1 - wx) + at(x1, y1) * wx;
            out[to + c] = Math.max(0, Math.min(255, Math.round(top * (1 - wy) + bottom * wy)));
          }
        }
      }
      return out;
    }
    async function p2cDecodePng(u8) {
      const g = typeof globalThis !== "undefined" ? globalThis : {};
      if (typeof g.createImageBitmap !== "function" || !g.document) {
        throw new Error("PNG 解码需要浏览器环境的 createImageBitmap（当前环境没有）");
      }
      const bmp = await g.createImageBitmap(new Blob([u8], { type: "image/png" }));
      const canvas = g.document.createElement("canvas");
      canvas.width = bmp.width; canvas.height = bmp.height;
      const c2d = canvas.getContext("2d", { willReadFrequently: true });
      c2d.drawImage(bmp, 0, 0);
      const img = c2d.getImageData(0, 0, bmp.width, bmp.height);
      if (bmp.close) bmp.close();
      return { w: bmp.width, h: bmp.height, data: img.data };
    }
    async function p2cRenderRgba(x, y, w, h, extraAtoms = null) {
      const rows = await atomsOf(handle, doc);
      const { w: cw, h: ch } = p2cDocSize(rows);
      const x0 = Math.max(0, Math.floor(x));
      const y0 = Math.max(0, Math.floor(y));
      const x1 = Math.min(Math.ceil(x + w), cw);
      const y1 = Math.min(Math.ceil(y + h), ch);
      if (x1 <= x0 || y1 <= y0) {
        const dv = (v) => (Number.isInteger(v) ? v.toFixed(1) : String(v));
        return { error: "渲染区域 Bbox { x: " + dv(x) + ", y: " + dv(y) +
                        ", w: " + dv(w) + ", h: " + dv(h) + " } 与文档 " + cw + "×" + ch + " 不相交" };
      }
      const bw = x1 - x0, bh = y1 - y0;
      const { entry } = await p2cKernelFor();
      return await withKernel(doc, async () => {
        const k = entry.k;
        const atoms = await atomsOf(handle, doc);
        const loaded = atoms.map((r) => r.atom);
        if (Array.isArray(extraAtoms)) loaded.push(...extraAtoms);
        const fold = String(k.load_atoms_json(JSON.stringify(loaded)) || "");
        let rgba;
        try {
          rgba = k.render_region_rgba(x0, y0, bw, bh);
        } finally {
          if (Array.isArray(extraAtoms)) {
            const back = String(k.load_atoms_json(JSON.stringify(atoms.map((r) => r.atom))) || "");
            let ok = false;
            try { ok = JSON.parse(back).ok === true; } catch (e) { ok = false; }
            if (!ok) throw new Error("合成原子渲染后无法折回权威日志（内核状态已污染）：" + back.slice(0, 200));
          }
        }
        const need = bw * bh * 4;
        if (!rgba || rgba.length < need) {
          throw new Error("内核未产出裸像素（got=" + (rgba ? rgba.length : 0) +
                          "，need=" + need + "；fold=" + fold.slice(0, 200) + "）");
        }
        return { rgba: rgba instanceof Uint8Array ? rgba : new Uint8Array(rgba),
                 w: bw, h: bh, fold };
      });
    }

    function p2LayerScopeAtoms(rows, props, targetId) {
      const extra = [];
      let maxSeq = 0;
      for (const r of rows) if (typeof r.seq === "number" && r.seq > maxSeq) maxSeq = r.seq;
      const push = (payload) => {
        const atom = p2Envelope("set_property", payload);
        atom.seq = ++maxSeq; // 合成原子必须带权威序号 ✓（`AtomLog::with_atoms` 拒收 seq=0 ✓）
        extra.push(atom);
      };
      const target = props.get(targetId);
      if (!target || !target.alive) {
        for (const [id, p] of props) if (p.alive) push({ layer_id: id, key: "visible", value: false });
        return extra;
      }
      for (const [id, p] of props) {
        if (p.alive && id !== targetId) push({ layer_id: id, key: "visible", value: false });
      }
      push({ layer_id: targetId, key: "visible", value: true });
      if (target.parent_id) push({ layer_id: targetId, key: "parent_id", value: null });
      let any = false;
      let only = true;
      for (const o of p2ObjectSummaries(rows, { layerFilter: targetId, includeHidden: true })) {
        if (!o.visible || !o.enabled) continue;
        if (o.type === "adjustment" || o.type === "filter") any = true;
        else { only = false; break; }
      }
      if (any && only && !target.clipping_mask) {
        push({ layer_id: targetId, key: "clipping_mask", value: true });
      }
      return extra;
    }
    function p2cHistogramRgba8(rgba) {
      const r = new Array(256).fill(0), g = new Array(256).fill(0);
      const b = new Array(256).fill(0), a = new Array(256).fill(0);
      const luma = new Array(256).fill(0);
      let count = 0;
      for (let i = 0; i + 4 <= rgba.length; i += 4) {
        const pr = rgba[i], pg = rgba[i + 1], pb = rgba[i + 2], pa = rgba[i + 3];
        r[pr] += 1; g[pg] += 1; b[pb] += 1; a[pa] += 1;
        luma[Math.floor((299 * pr + 587 * pg + 114 * pb + 500) / 1000)] += 1;
        count += 1;
      }
      return { r, g, b, a, luma, count };
    }
    function p2cHistPercentile(buckets, count, percent) {
      if (count === 0 || percent === 0 || percent > 100) return 0;
      const rank = Math.ceil((percent * count) / 100);
      let cumulative = 0;
      for (let value = 0; value < 256; value++) {
        cumulative += buckets[value];
        if (cumulative >= rank) return value;
      }
      return 255;
    }
    function p2cHistSummary(buckets, count) {
      if (count === 0) return { mean: 0, min: 0, max: 0, p5: 0, median: 0, p95: 0 };
      let weighted = 0;
      let min = 0;
      let max = 0;
      let seen = false;
      for (let value = 0; value < 256; value++) {
        const n = buckets[value];
        if (n === 0) continue;
        if (!seen) { min = value; seen = true; }
        max = value;
        weighted += value * n;
      }
      return {
        mean: weighted / count, min, max,
        p5: p2cHistPercentile(buckets, count, 5),
        median: p2cHistPercentile(buckets, count, 50),
        p95: p2cHistPercentile(buckets, count, 95),
      };
    }

    function p2cParseRegion(value) {
      const num = (v) => (typeof v === "number" && Number.isFinite(v) ? v : null);
      if (value && typeof value === "object" && !Array.isArray(value)) {
        const x = num(value.x), y = num(value.y);
        const w = num(value.w !== undefined ? value.w : value.width);
        const h = num(value.h !== undefined ? value.h : value.height);
        return (x === null || y === null || w === null || h === null) ? null : { x, y, w, h };
      }
      if (Array.isArray(value) && value.length === 4) {
        const nums = value.filter((v) => typeof v === "number" && Number.isFinite(v));
        if (nums.length === 4) return { x: nums[0], y: nums[1], w: nums[2], h: nums[3] };
      }
      return null;
    }

    let p2cCrcTable = null;
    function p2cCrc32(crc, bytes) {
      if (!p2cCrcTable) {
        p2cCrcTable = new Uint32Array(256);
        for (let n = 0; n < 256; n++) {
          let c = n;
          for (let k = 0; k < 8; k++) c = (c & 1) ? (0xEDB88320 ^ (c >>> 1)) : (c >>> 1);
          p2cCrcTable[n] = c >>> 0;
        }
      }
      let c = crc >>> 0;
      for (let i = 0; i < bytes.length; i++) {
        c = (p2cCrcTable[(c ^ bytes[i]) & 0xFF] ^ (c >>> 8)) >>> 0;
      }
      return c >>> 0;
    }

    async function p2cInflateCapped(bytes, cap) {
      if (typeof DecompressionStream !== "function" || typeof Blob !== "function") {
        throw new Error("PNG 解码需要 DecompressionStream（当前环境没有）");
      }
      const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("deflate"));
      const reader = stream.getReader();
      const chunks = [];
      let total = 0;
      try {
        for (;;) {
          const { value, done } = await reader.read();
          if (done) break;
          total += value.length;
          if (total > cap) {
            try { await reader.cancel(); } catch (e) {}
            throw new Error("解压输出超出声明长度");
          }
          chunks.push(value);
        }
      } finally {
        try { reader.releaseLock(); } catch (e) {}
      }
      const out = new Uint8Array(total);
      let at = 0;
      for (const chunk of chunks) { out.set(chunk, at); at += chunk.length; }
      return out;
    }

    async function p2cDecodePngStrict(bytes) {
      const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || []);
      const SIG = [137, 80, 78, 71, 13, 10, 26, 10];
      if (u8.length < 8) return null;
      for (let i = 0; i < 8; i++) if (u8[i] !== SIG[i]) return null;
      const be32 = (a, o) => ((a[o] << 24) | (a[o + 1] << 16) | (a[o + 2] << 8) | a[o + 3]) >>> 0;
      const MAX_EDGE = 65535, MAX_PIXELS = 268435456, MAX_IDAT = 256 * 1024 * 1024;
      let pos = 8, width = 0, height = 0, bitDepth = 0, colorType = 0, interlace = 0;
      let seenHeader = false, idatLen = 0;
      const idatParts = [];
      for (;;) {
        if (pos + 8 > u8.length) return null;
        const length = be32(u8, pos);
        const kind = String.fromCharCode(u8[pos + 4], u8[pos + 5], u8[pos + 6], u8[pos + 7]);
        const start = pos + 8, end = start + length;
        if (end + 4 > u8.length) return null;
        const payload = u8.subarray(start, end);
        const expected = be32(u8, end);
        let crc = p2cCrc32(0xFFFFFFFF, [u8[pos + 4], u8[pos + 5], u8[pos + 6], u8[pos + 7]]);
        crc = p2cCrc32(crc, payload);
        if ((crc ^ 0xFFFFFFFF) >>> 0 !== expected) return null;
        if (kind === "IHDR") {
          if (length < 13) return null;
          width = be32(payload, 0); height = be32(payload, 4);
          bitDepth = payload[8]; colorType = payload[9]; interlace = payload[12];
          if (width === 0 || height === 0) return null;
          if (width > MAX_EDGE || height > MAX_EDGE) return null;
          if (width * height > MAX_PIXELS) return null;
          seenHeader = true;
        } else if (kind === "IDAT") {
          idatLen += length;
          if (idatLen > MAX_IDAT) return null;
          if (length) idatParts.push(payload.slice());
        } else if (kind === "IEND") {
          break;
        }
        pos = end + 4;
      }
      if (!seenHeader || idatLen === 0) return null;
      if (bitDepth !== 8 || interlace !== 0) return null;
      const channels = colorType === 6 ? 4 : colorType === 2 ? 3 : 0;
      if (!channels) return null;
      const idat = new Uint8Array(idatLen);
      let at = 0;
      for (const part of idatParts) { idat.set(part, at); at += part.length; }
      if (idat.length < 6 || (idat[0] & 0x0F) !== 8) return null;
      if ((idat[1] & 0x20) !== 0) return null;
      const stride = width * channels;
      const expectedLen = (stride + 1) * height;
      let raw;
      try { raw = await p2cInflateCapped(idat, expectedLen + 1); } catch (e) { return null; }
      if (!raw || raw.length !== expectedLen) return null;
      const out = new Uint8Array(width * height * channels);
      let prev = new Uint8Array(stride);
      let line = new Uint8Array(stride);
      for (let row = 0; row < height; row++) {
        const base = row * (stride + 1);
        const filter = raw[base];
        const src = raw.subarray(base + 1, base + 1 + stride);
        if (filter === 0) {
          line.set(src);
        } else if (filter === 1) {
          for (let i = 0; i < channels; i++) line[i] = src[i];
          for (let i = channels; i < stride; i++) line[i] = (src[i] + line[i - channels]) & 255;
        } else if (filter === 2) {
          for (let i = 0; i < stride; i++) line[i] = (src[i] + prev[i]) & 255;
        } else if (filter === 3) {
          for (let i = 0; i < channels; i++) line[i] = (src[i] + (prev[i] >> 1)) & 255;
          for (let i = channels; i < stride; i++) {
            line[i] = (src[i] + ((line[i - channels] + prev[i]) >> 1)) & 255;
          }
        } else if (filter === 4) {
          for (let i = 0; i < channels; i++) line[i] = (src[i] + prev[i]) & 255;
          for (let i = channels; i < stride; i++) {
            const a = line[i - channels], b = prev[i], c = prev[i - channels];
            const p = a + b - c;
            const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
            const pred = (pa <= pb && pa <= pc) ? a : (pb <= pc ? b : c);
            line[i] = (src[i] + pred) & 255;
          }
        } else {
          return null;
        }
        out.set(line, row * stride);
        const swap = prev; prev = line; line = swap;
      }
      if (channels === 4) return { w: width, h: height, data: out };
      const rgba = new Uint8Array(width * height * 4);
      for (let i = 0, j = 0; i < out.length; i += 3, j += 4) {
        rgba[j] = out[i]; rgba[j + 1] = out[i + 1]; rgba[j + 2] = out[i + 2]; rgba[j + 3] = 255;
      }
      return { w: width, h: height, data: rgba };
    }

    let p2cSrgbLut = null;
    function p2cByteToLinear(byte) {
      if (!p2cSrgbLut) {
        p2cSrgbLut = new Float32Array(256);
        const fr = Math.fround;
        for (let i = 0; i < 256; i++) {
          const v = fr(fr(i) / 255);
          p2cSrgbLut[i] = (v <= fr(0.04045))
            ? fr(v / fr(12.92))
            : fr(Math.pow(fr(fr(v + fr(0.055)) / fr(1.055)), fr(2.4)));
        }
      }
      return p2cSrgbLut[byte];
    }

    function p2cLinearToLab(r, g, b) {
      const fr = Math.fround;
      const x = fr(fr(fr(fr(0.4124) * r) + fr(fr(0.3576) * g)) + fr(fr(0.1805) * b));
      const y = fr(fr(fr(fr(0.2126) * r) + fr(fr(0.7152) * g)) + fr(fr(0.0722) * b));
      const z = fr(fr(fr(fr(0.0193) * r) + fr(fr(0.1192) * g)) + fr(fr(0.9505) * b));
      const xn = fr(0.95047), yn = fr(1.0), zn = fr(1.08883);
      const kappa = fr(0.008856), slope = fr(7.787), offset = fr(16 / 116);
      const f = (t) => (t > kappa ? fr(Math.cbrt(t)) : fr(fr(slope * t) + offset));
      const fx = f(fr(x / xn)), fy = f(fr(y / yn)), fz = f(fr(z / zn));
      return [fr(fr(fr(116.0) * fy) - fr(16.0)),
              fr(fr(500.0) * fr(fx - fy)),
              fr(fr(200.0) * fr(fy - fz))];
    }

    function p2cDeltaELinearRgb(a, b) {
      const fr = Math.fround;
      const la = p2cLinearToLab(a[0], a[1], a[2]);
      const lb = p2cLinearToLab(b[0], b[1], b[2]);
      const dl = fr(la[0] - lb[0]), da = fr(la[1] - lb[1]), db = fr(la[2] - lb[2]);
      return fr(Math.sqrt(fr(fr(fr(dl * dl) + fr(da * da)) + fr(db * db))));
    }

    async function p2cCompareWithReference(width, height, pixels) {
      const { tx: txFn, wrap: wrapFn, getBlob } = await import("./store.js");
      const row = await wrapFn(txFn(handle, "prefs", "readonly").get("reference.blob_hash"));
      const hash = row && row.value;
      if (typeof hash !== "string" || !hash) {
        return { value: { ok: false, reason: "没有参考图 ⇒ 先用 set_reference 设一张" } };
      }
      const tail = hash.includes("sha256:")
        ? "sha256:" + hash.slice(hash.lastIndexOf("sha256:") + 7) : hash;
      const candidate = tail.split(/[?#&/]/)[0].slice(0, 71);
      if (!(candidate.length === 71 && candidate.startsWith("sha256:") &&
            /^[0-9a-f]{64}$/.test(candidate.slice(7)))) {
        return { error: "reference.blob_hash 不是合法哈希" };
      }
      const bytes = await getBlob(handle, candidate);
      const ref = bytes ? await p2cDecodePngStrict(bytes) : null;
      if (!ref) return { value: { ok: false, reason: "参考图不是能解码的 PNG" } };
      if (ref.w !== width || ref.h !== height) {
        return { value: { ok: false, reason: "参考图 " + ref.w + "x" + ref.h +
                          " 与区域 " + width + "x" + height + " 尺寸不一致 ⇒ 无法逐像素比" } };
      }
      let sum = 0.0, worst = 0.0, worstAt = [0, 0];
      const count = width * height;
      for (let index = 0; index < count; index++) {
        const at = index * 4;
        const renderedLinear = [p2cByteToLinear(pixels[at]),
                                p2cByteToLinear(pixels[at + 1]),
                                p2cByteToLinear(pixels[at + 2])];
        const referenceLinear = [p2cByteToLinear(ref.data[at]),
                                 p2cByteToLinear(ref.data[at + 1]),
                                 p2cByteToLinear(ref.data[at + 2])];
        const delta = p2cDeltaELinearRgb(renderedLinear, referenceLinear);
        sum += delta;
        if (delta > worst) { worst = delta; worstAt = [index % width, Math.floor(index / width)]; }
      }
      return { value: { ok: true, delta_e_mean: sum / Math.max(1, count), delta_e_max: worst,
                        delta_e_max_at: worstAt, reference: { width: ref.w, height: ref.h } } };
    }

    function p2cEstimateAtmosphericLight(width, height, pixels) {
      const fr = Math.fround;
      const n = width * height;
      if (!(n > 0) || !pixels || pixels.length < n * 4) return null;
      const byteAt = (index, channel) => pixels[index * 4 + channel];
      const hist = new Float64Array(256);
      let sum = 0.0;
      for (let index = 0; index < n; index++) {
        const m = Math.min(byteAt(index, 0), byteAt(index, 1), byteAt(index, 2));
        hist[m] += 1;
        sum = fr(sum + fr(fr(m) / 255));
      }
      const count = n;
      const take = Math.max(1, Math.ceil(fr(fr(count) * fr(0.001))));
      let cutoff = 255, above = 0;
      while (cutoff >= 0 && above + hist[cutoff] < take) { above += hist[cutoff]; cutoff -= 1; }
      const tieNeed = take - above;
      const groups = new Map();
      const ties = [];
      for (let index = 0; index < n; index++) {
        const m = Math.min(byteAt(index, 0), byteAt(index, 1), byteAt(index, 2));
        if (m > cutoff) {
          if (!groups.has(m)) groups.set(m, []);
          groups.get(m).push(index);
        } else if (m === cutoff && ties.length < tieNeed) {
          ties.push(index);
        }
      }
      const air = [0.0, 0.0, 0.0];
      const values = [...groups.keys()].sort((a, b) => b - a);
      if (ties.length) values.push(cutoff);
      for (const m of values) {
        const picked = (m === cutoff) ? ties : groups.get(m);
        for (const index of picked) {
          for (let c = 0; c < 3; c++) air[c] = fr(air[c] + fr(byteAt(index, c) / 255));
        }
      }
      const scale = fr(1 / fr(take));
      for (let c = 0; c < 3; c++) air[c] = Math.min(1, Math.max(fr(0.05), fr(air[c] * scale)));
      const luma = Math.max(fr(1e-3),
        fr(fr(fr(fr(0.2126) * air[0]) + fr(fr(0.7152) * air[1])) + fr(fr(0.0722) * air[2])));
      const damped = air.map((v) => fr(luma * Math.min(fr(1.05), Math.max(fr(0.95), fr(v / luma)))));
      const darkMean = fr(sum / fr(count));
      return { air: damped, dark_mean: darkMean };
    }

    function p2cParseColor(v) {
      if (typeof v === "string") {
        const m = v.trim().match(/^#?([0-9a-fA-F]{6})([0-9a-fA-F]{2})?$/);
        if (!m) return null;
        const n = parseInt(m[1], 16);
        return [(n >> 16) & 255, (n >> 8) & 255, n & 255, m[2] ? parseInt(m[2], 16) : 255];
      }
      if (Array.isArray(v) && v.length >= 3) {
        const c = v.slice(0, 4).map(Number);
        if (c.some((x) => !Number.isFinite(x))) return null;
        return [c[0], c[1], c[2], c.length >= 4 ? c[3] : 255];
      }
      if (v && typeof v === "object") {
        const c = [Number(v.r), Number(v.g), Number(v.b)];
        if (c.some((x) => !Number.isFinite(x))) return null;
        return [c[0], c[1], c[2], v.a !== undefined ? Number(v.a) : 255];
      }
      return null;
    }
    function p2cSplitmix64(seed) {
      let state = BigInt(seed) & 0xFFFFFFFFFFFFFFFFn;
      const M1 = 0xBF58476D1CE4E5B9n, M2 = 0x94D049BB133111EBn, INC = 0x9E3779B97F4A7C15n;
      return function next() {
        state = (state + INC) & 0xFFFFFFFFFFFFFFFFn;
        let z = state;
        z = ((z ^ (z >> 30n)) * M1) & 0xFFFFFFFFFFFFFFFFn;
        z = ((z ^ (z >> 27n)) * M2) & 0xFFFFFFFFFFFFFFFFn;
        z = z ^ (z >> 31n);
        return Number(z >> 11n) / 9007199254740992;
      };
    }
    function p2cState(rows) {
      rows = p2StateWindow(rows); // `state@seq` 窗口 ✓（跳变后旧段不在状态里 ✓）
      const { w, h, color_space } = p2cDocSize(rows);
      const layers = [], layerIdx = {};
      const objects = [];
      const objSeen = new Set();  // 种子按 object_id 去重（与服务端 alive_objects 一对象一条 ✓）
      const checkpointIds = new Set(); // 服务端 `state.checkpoints` 是**按 id 的 Map** ✓ ⇒ 同 id 只算一个 ✓
      const neutral = p2Neutralized(rows);
      const cmpId = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
      for (const r of rows) {
        const a = (r && r.atom) || {};
        const pl = a.payload || {};
        if (a.kind === "create_document") {
          if (!layerIdx["layer_default"]) {
            layerIdx["layer_default"] = {
              layer_id: "layer_default", name: "图层 1", type: "raster", z_index: -1,
              visible: true, opacity: 1, blend_mode: "normal", locked: false, mask_id: null,
            };
            layers.push(layerIdx["layer_default"]);
          }
        } else if (a.kind === "create_layer") {
          const id = (typeof pl.layer_id === "string" && pl.layer_id) ||
                     (typeof a.layer_id === "string" && a.layer_id) || null;
          if (!id || layerIdx[id]) continue;
          if (neutral.has(a.id)) continue; // 建层被撤销 ⇒ 状态里没有这一层 ✓
          const zRaw = Number(pl.z_index);
          const zDefault = layers.reduce((mx, l) => (l.deleted ? mx : Math.max(mx, l.z_index + 1)), 0);
          const type = typeof pl.type === "string" && pl.type ? pl.type : "raster";
          layerIdx[id] = { layer_id: id, name: pl.name ?? id, type,
                           z_index: Number.isFinite(zRaw) ? zRaw : zDefault,
                           visible: true, opacity: 1, blend_mode: "normal", locked: false, mask_id: null };
          layers.push(layerIdx[id]);
        } else if (a.kind === "set_property" && pl.layer_id && layerIdx[pl.layer_id] &&
                   !neutral.has(a.id)) {
          if (pl.key === "type") { layerIdx[pl.layer_id].type = pl.value; }
          else layerIdx[pl.layer_id][pl.key] = pl.value;
        } else if (a.kind === "tombstone" && pl.layer_id && layerIdx[pl.layer_id] && !neutral.has(a.id)) {
          layerIdx[pl.layer_id].deleted = true;
        } else if (P2_OBJECT_CREATE_KINDS.has(a.kind) && typeof pl.object_id === "string" &&
                   !neutral.has(a.id) && !objSeen.has(pl.object_id)) {
          objSeen.add(pl.object_id);
          objects.push({ object_id: pl.object_id, layer_id: pl.layer_id ?? null, type: pl.type ?? null });
        } else if ((a.kind === "checkpoint" || a.kind === "create_checkpoint") &&
                   !neutral.has(a.id)) {
          checkpointIds.add(typeof pl.checkpoint_id === "string" && pl.checkpoint_id
            ? pl.checkpoint_id : ("ckpt_" + a.id));
        }
      }
      const layersAlive = p2PresetLayers(rows, neutral);
      const aliveLayers = layers.filter((l) => !l.deleted &&
        layersAlive.has(l.layer_id) && layersAlive.get(l.layer_id).alive);
      aliveLayers.sort((x, y) => (x.z_index - y.z_index) || cmpId(x.layer_id, y.layer_id));
      return { width: w, height: h, color_space,
               layers: aliveLayers,
               objects, checkpoints: checkpointIds.size };
    }
  function p2ResolveFromRegion(body, key, kindName, idKey, allowLatest, rows) {
    const raw = body[key];
    if (raw === undefined || raw === null) return { clone: null };
    if (typeof raw !== "string") return { err: p2Bad(key + " 必须是字符串（" + kindName + " id）") };
    if (!raw) return { err: p2Bad(key + " 不能是空串") };
    const described = p2DescribeRegions(rows);
    const table = idKey === "mask_id" ? described.masks : described.selections;
    let id = raw;
    if (allowLatest && raw === "latest") {
      let latest = null;
      for (const [candidate, region] of table) {
        if (!region.deleted) latest = candidate;
      }
      if (latest === null) return { err: p2Missing("没有可转换的选区") };
      id = latest;
    }
    const region = table.get(id);
    if (!region) return { err: p2Missing(kindName + " " + id + " 不存在") };
    return { clone: { shape: region.shape, feather: region.feather, invert: region.invert } };
  }
    function p2DescribeRegions(rows) {
      const win = p2StateWindow(rows);
      const neutral = p2Neutralized(rows);
      const selections = new Map(), masks = new Map(), objects = new Map();
      const styles = new Map(); // **只用于 `set_property{key:"style_id"}` 的存活判定 ✓**
      const layerParent = new Map([["layer_default", null]]);
      const region = (pl) => ({
        mode: typeof pl.mode === "string" ? pl.mode : "new",
        feather: typeof pl.feather === "number" ? pl.feather : 0,
        invert: pl.invert === true,
        shape: pl.shape === undefined ? null : pl.shape,
        linked_layer: typeof pl.linked_layer === "string" ? pl.linked_layer : null,
        refined_edges: pl.refined_edges === true,
      });
      const setFields = (cur, pl) => {
        if (pl.shape !== undefined) cur.shape = pl.shape;
        if (typeof pl.feather === "number") cur.feather = pl.feather;
        if (typeof pl.invert === "boolean") cur.invert = pl.invert;
      };
      const killLayer = (layerId) => {
        const targets = new Set([layerId]);
        let grew = true;
        while (grew) {
          grew = false;
          for (const [id, parent] of layerParent) {
            if (parent && targets.has(parent) && !targets.has(id)) {
              targets.add(id);
              grew = true;
            }
          }
        }
        for (const o of objects.values()) if (targets.has(o.layer_id)) o.dead = true;
      };
      const FRESH_OBJECT_KINDS = new Set(["create_object", "import_image"]);
      for (const r of win) {
        const a = (r && r.atom) || {};
        const pl = a.payload || {};
        if (!a.kind || neutral.has(a.id)) continue;
        if (a.kind === "create_document") {
          if (!layerParent.has("layer_default")) layerParent.set("layer_default", null);
        } else if (a.kind === "create_layer") {
          const id = (typeof pl.layer_id === "string" && pl.layer_id) ||
                     (typeof a.layer_id === "string" && a.layer_id) || null;
          if (id) {
            layerParent.set(id, typeof pl.parent_id === "string" && pl.parent_id ? pl.parent_id : null);
          }
        } else if (a.kind === "set_property" && !pl.object_id &&
                   typeof pl.layer_id === "string" && pl.key === "parent_id") {
          layerParent.set(pl.layer_id, typeof pl.value === "string" && pl.value ? pl.value : null);
        } else if (a.kind === "tombstone") {
          if (!pl.object_id && typeof pl.layer_id === "string") killLayer(pl.layer_id);
          if (typeof pl.selection_id === "string") {
            const cur = selections.get(pl.selection_id);
            if (cur) cur.deleted = true;
          }
          if (typeof pl.mask_id === "string") {
            const cur = masks.get(pl.mask_id);
            if (cur) cur.deleted = true;
          } else if (typeof pl.style_id === "string") {
            const cur = styles.get(pl.style_id);
            if (cur) cur.deleted = true;
          }
          if (typeof pl.object_id === "string") {
            const cur = objects.get(pl.object_id);
            if (cur) cur.dead = true;
          }
        } else if (a.kind === "create_selection" && typeof pl.selection_id === "string") {
          selections.set(pl.selection_id, Object.assign(region(pl), { deleted: false }));
        } else if (a.kind === "create_mask" && typeof pl.mask_id === "string") {
          masks.set(pl.mask_id, Object.assign(region(pl), { deleted: false }));
        } else if (a.kind === "create_style" && typeof pl.style_id === "string") {
          if (!styles.has(pl.style_id)) styles.set(pl.style_id, { deleted: false });
        } else if (a.kind === "update_selection" && typeof pl.selection_id === "string") {
          const cur = selections.get(pl.selection_id);
          if (cur) setFields(cur, pl);
        } else if (a.kind === "delete_mask" && typeof pl.mask_id === "string") {
          const cur = masks.get(pl.mask_id);
          if (cur) cur.deleted = true;
        } else if (P2_OBJECT_CREATE_KINDS.has(a.kind) && typeof pl.object_id === "string") {
          const cur = objects.get(pl.object_id);
          if (!cur || FRESH_OBJECT_KINDS.has(a.kind)) {
            objects.set(pl.object_id, {
              layer_id: typeof pl.layer_id === "string" ? pl.layer_id : null, dead: false });
          } else if (typeof pl.layer_id === "string") {
            cur.layer_id = pl.layer_id;
          }
        } else if (a.kind === "set_property" && typeof pl.object_id === "string" &&
                   pl.key === "layer_id" && typeof pl.value === "string") {
          const cur = objects.get(pl.object_id);
          if (cur) cur.layer_id = pl.value;
        }
      }
      return { selections, masks, objects, styles };
    }
    function p2ShapeArea(shape) {
      if (!shape || typeof shape !== "object") return [0, false];
      const kind = typeof shape.kind === "string" ? shape.kind : "";
      const src = (shape.bbox && typeof shape.bbox === "object" && !Array.isArray(shape.bbox))
        ? shape.bbox : shape;
      const num = (k) => (typeof src[k] === "number" && Number.isFinite(src[k]) ? src[k] : 0);
      if (kind === "rect") return [num("w") * num("h"), true];
      if (kind === "ellipse") return [Math.PI * (num("w") / 2) * (num("h") / 2), true];
      if (kind === "polygon" || kind === "lasso") {
        const points = Array.isArray(shape.points) ? shape.points : null;
        if (!points) return [0, false];
        let area = 0, n = 0, prev = null, first = null;
        for (const p of points) {
          if (!Array.isArray(p) || typeof p[0] !== "number" || typeof p[1] !== "number"
              || !Number.isFinite(p[0]) || !Number.isFinite(p[1])) return [0, false];
          if (prev) area += prev[0] * p[1] - p[0] * prev[1]; else first = p;
          prev = p;
          n += 1;
        }
        if (n < 3) return [0, false];
        area += prev[0] * first[1] - first[0] * prev[1];
        return [Math.abs(area) / 2, true];
      }
      return [0, false];
    }
    function p2SelectionList(rows) {
      const fold = p2DescribeRegions(rows);
      return [...fold.selections.keys()]
        .filter((id) => !fold.selections.get(id).deleted)
        .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))
        .map((id) => {
          const s = fold.selections.get(id);
          const [area, areaExact] = p2ShapeArea(s.shape);
          return { selection_id: id, shape: s.shape, area, area_exact: areaExact,
                   feather: s.feather, mode: s.mode, invert: s.invert,
                   linked_layer: s.linked_layer, refined_edges: s.refined_edges };
        });
    }
    async function p2cDraw(kind, declaredType, normalizer) {
      const layerId = body.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      const data = body.data;
      if (!data || typeof data !== "object" || Array.isArray(data)) return p2Bad("data 必须是对象（必填）");
      if (normalizer) {
        const bad = normalizer(data);
        if (bad) return bad;
      }
      const objectId = (typeof body.object_id === "string" && body.object_id) ? body.object_id : p2cNewObjectId();
      const payload = { object_id: objectId, layer_id: layerId, data };
      if (declaredType) payload.type = declaredType;
      const groupId = typeof body.group_id === "string" ? body.group_id : undefined;
      const seq = await putAtom(handle, doc, p2Envelope(kind, payload, groupId));
      return json({ ok: true, seq, server: false, object_id: objectId,
                    note: "已写入 " + kind + " 原子；渲染由内核重放时处理" });
    }
    function p2cShapeBboxNorm(data) {
      const g = data.geometry;
      const apply = (holder, key) => {
        const b = holder[key];
        if (Array.isArray(b) && b.length === 4 && b.every((x) => Number.isFinite(Number(x)))) {
          holder[key] = { x: Number(b[0]), y: Number(b[1]), w: Number(b[2]), h: Number(b[3]) };
        }
      };
      if (g && typeof g === "object") apply(g, "bbox");
      apply(data, "bbox");
      return null;
    }
    function p2cFillNorm(data) {
      const region = data.region !== undefined ? data.region : data.bbox;
      let b = null;
      if (Array.isArray(region) && region.length === 4 && region.every((x) => Number.isFinite(Number(x)))) {
        b = { x: Number(region[0]), y: Number(region[1]), w: Number(region[2]), h: Number(region[3]) };
      } else if (region && typeof region === "object" &&
                 [region.x, region.y, region.w, region.h].every((x) => Number.isFinite(Number(x)))) {
        b = { x: Number(region.x), y: Number(region.y), w: Number(region.w), h: Number(region.h) };
      }
      if (!b) return p2Bad("fill 的 region 必须是 {x,y,w,h} 或 [x,y,w,h]");
      data.bbox = b;
      delete data.region;
      return null;
    }
    async function p2cRetouch(retouchType) {
      const layerId = body.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      const points = body.points;
      if (!Array.isArray(points) || points.length === 0) return p2Bad("修图至少需要一个点（points: [[x,y], ...]）");
      for (const p of points) {
        if (!Array.isArray(p) || !Number.isFinite(Number(p[0])) || !Number.isFinite(Number(p[1]))) {
          return p2Bad("修图的 points 必须是 [[x,y], ...]（数字）");
        }
      }
      const size = body.size !== undefined ? Number(body.size) : 24;
      if (!Number.isFinite(size) || size < 1 || size > 1024) return p2Bad("size 必须在 [1, 1024] 内，得到 " + body.size);
      const hardness = body.hardness !== undefined ? Number(body.hardness) : 0.6;
      const opacity = body.opacity !== undefined ? Number(body.opacity) : 1;
      for (const kv of [["hardness", hardness], ["opacity", opacity]]) {
        if (!Number.isFinite(kv[1]) || kv[1] < 0 || kv[1] > 1) return p2Bad(kv[0] + " 必须在 [0, 1] 内，得到 " + kv[1]);
      }
      const data = { retouch_type: retouchType, points, size, hardness, opacity };
      if (retouchType === "smudge") {
        const len = body.smudge_length !== undefined ? Number(body.smudge_length) : 12;
        if (!Number.isFinite(len) || len < 0.5 || len > 512) {
          return p2Bad("smudge_length 必须在 [0.5, 512] 内，得到 " + body.smudge_length);
        }
        data.smudge_length = len;
        data.direction = [0, 0];
        const depRaw = body.deposit;
        let deposit = 0;
        if (depRaw !== undefined && depRaw !== null) {
          deposit = Number(depRaw);
          if (!Number.isFinite(deposit)) {
            return p2Bad("deposit 必须是数字（0 = 不沉积，1 = 最重），得到 " + JSON.stringify(depRaw));
          }
        }
        data.deposit = deposit;
      } else {
        const off = body.source_offset;
        if (!Array.isArray(off)) return p2Bad("source_offset 必填（[dx, dy]）");
        const dx = Number(off[0]) || 0, dy = Number(off[1]) || 0;
        if (dx === 0 && dy === 0) return p2Bad("source_offset 不能是 [0,0]（那样只会自我复制）");
        data.source_offset = [dx, dy];
      }
      const objectId = (typeof body.object_id === "string" && body.object_id) ? body.object_id : p2cNewObjectId();
      const seq = await putAtom(handle, doc, p2Envelope("retouch", {
        object_id: objectId, layer_id: layerId, data,
      }));
      return json({ ok: true, seq, server: false, object_id: objectId, retouch_type: retouchType,
                    note: "已写入 retouch 原子；修图由内核重放时按采样替换语义处理" });
    }
    async function p2cLiquify(mode) {
      const layerId = body.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      const points = body.points;
      if (!Array.isArray(points) || points.length === 0) return p2Bad("points 必填（[[x,y], ...]，至少一个点）");
      const size = body.size !== undefined ? Number(body.size) : 100;
      const strength = body.strength !== undefined ? Number(body.strength) : 0.5;
      if (!Number.isFinite(size) || size <= 0) return p2Bad("size 必须是正数");
      const data = { liquify_type: mode, points, size, strength };
      if (mode === "push") {
        const dir = Array.isArray(body.direction) ? body.direction : [];
        const dx = body.dx !== undefined ? Number(body.dx) : (Number(dir[0]) || 0);
        const dy = body.dy !== undefined ? Number(body.dy) : (Number(dir[1]) || 0);
        data.direction = [dx, dy];
      }
      const objectId = (typeof body.object_id === "string" && body.object_id) ? body.object_id : p2cNewObjectId();
      const seq = await putAtom(handle, doc, p2Envelope("liquify", {
        object_id: objectId, layer_id: layerId, data,
      }));
      return json({ ok: true, seq, server: false, object_id: objectId, mode,
                    note: "已写入 liquify 原子；液化由内核重放时处理" });
    }
    function p2DefaultZInLayer(rows, layers, neutral, layerId) {
      const seeds = new Set();
      for (const r of rows || []) {
        const a = (r && r.atom) || {};
        const pl = a.payload || {};
        if (P2_OBJECT_CREATE_KINDS.has(a.kind) && pl.layer_id === layerId &&
            typeof pl.object_id === "string") seeds.add(pl.object_id);
      }
      let zTop = 0, hasAlive = false;
      for (const oid of seeds) {
        const slot = p2PresetSlot(rows, layers, neutral, oid);
        if (slot.slot !== "alive") continue;
        const z = Number.isFinite(Number(slot.view.z_index)) ? Number(slot.view.z_index) : 0;
        if (!hasAlive || z > zTop) { zTop = z; hasAlive = true; }
      }
      return hasAlive ? zTop + 1 : 0;
    }
    async function p2cAddEffect(kind, request = body) {
      const layerId = request.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      const nameKey = kind === "filter" ? "filter_name" : "adjustment_type";
      const name = request[nameKey];
      if (typeof name !== "string" || !name) return p2Bad(nameKey + " 必填（字符串）");
      const params = (request.params && typeof request.params === "object" && !Array.isArray(request.params)) ? request.params : {};
      const opacity = request.opacity !== undefined ? Number(request.opacity) : 1;
      if (!Number.isFinite(opacity) || opacity < 0 || opacity > 1) return p2Bad("opacity 必须在 [0,1] 内");
      const data = { [nameKey]: name, params, opacity };
      if (typeof request.name === "string") data.name = request.name;
      const objectId = (typeof request.object_id === "string" && request.object_id) ? request.object_id : p2cNewObjectId();
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      const slot = p2PresetSlot(rows, layers, neutral, objectId);
      if (slot.slot === "tombstoned") {
        return p2cReviveEffect(kind, { layer_id: layerId, object_id: objectId, name, params, opacity,
                                       label: typeof request.name === "string" ? request.name : null,
                                       rows, layers, neutral, slot });
      }
      if (slot.slot === "alive") {
        return p2ToolFailure(409, "precondition_failed", `对象 ${objectId} 已存在`, { object_id: objectId });
      }
      const layer = layers.get(layerId);
      if (!layer) {
        return p2ToolFailure(404, "reference_not_found", p2LayerMissingMessage(layers, layerId),
                           { layer_id: layerId });
      }
      if (!layer.alive) {
        return p2ToolFailure(409, "precondition_failed", `图层 ${layerId} 已删除，create_object 被拒绝`,
                           { layer_id: layerId });
      }
      const payload = { object_id: objectId, layer_id: layerId, type: kind, data,
                        z_index: Number.isFinite(Number(request.z_index))
                          ? Number(request.z_index) : p2DefaultZInLayer(rows, layers, neutral, layerId) };
      const seq = await putAtom(handle, doc, p2Envelope("create_object", payload));
      const out = { ok: true, seq, server: false, object_id: objectId,
                    note: "已写入 create_object{type:" + kind + "} 原子" };
      out[nameKey] = name;
      return json(out);
    }
    async function p2cReviveEffect(kind, intent) {
      const { layer_id: layerId, object_id: objectId, name, params, opacity, label,
              rows, layers, neutral, slot } = intent;
      const existing = slot.view;
      if (existing.type !== kind) {
        return p2ToolFailure(400, "invalid_argument",
          `对象 ${objectId} 已被删除且不是${kind}对象（实际 ${p2PresetTypeNameDebug(existing.type)}），`
          + "拒绝以复活名义改型；请先 restore_object 恢复或换 object_id", { object_id: objectId });
      }
      const effectKey = kind === "filter" ? "filter_name" : "adjustment_type";
      const raw = existing.data && typeof existing.data === "object" ? existing.data[effectKey] : undefined;
      const existingName = typeof raw === "string" ? raw : "";
      if (existingName !== name) {
        return p2ToolFailure(400, "invalid_argument",
          `对象 ${objectId} 已被删除且效果是「${existingName}」，与本次要落的「${name}」不一致，`
          + "拒绝复活改名；请先 restore_object 恢复或换 object_id", { object_id: objectId });
      }
      const ownerLayer = typeof existing.layer_id === "string" ? existing.layer_id : "";
      const orphan = ownerLayer !== layerId && !(layers.has(ownerLayer) && layers.get(ownerLayer).alive);
      if (ownerLayer !== layerId && !orphan) {
        return p2ToolFailure(400, "invalid_argument",
          `对象 ${objectId} 已被删除且属于图层 ${ownerLayer}（它还在），与本次目标图层 ${layerId} 不一致，`
          + "复活不跨层；请先 restore_object 恢复后移层，或换 object_id", { object_id: objectId });
      }
      if (orphan && slot.dead_by) {
        await putAtom(handle, doc, p2Envelope("revert", { target: slot.dead_by }));
      }
      for (const tid of existing.tombstone_ids) {
        if (neutral.has(tid)) continue;
        await putAtom(handle, doc, p2Envelope("revert", { target: tid }));
      }
      const data = { ...(existing.data && typeof existing.data === "object" &&
                       !Array.isArray(existing.data) ? existing.data : {}) };
      data.params = params;
      data.opacity = opacity;
      if (label !== null && label !== undefined) data.name = label;
      const targetLayer = orphan ? layerId : ownerLayer;
      const rowsAfter = await atomsOf(handle, doc);
      const neutralAfter = p2Neutralized(rowsAfter);
      const layersAfter = p2PresetLayers(rowsAfter, neutralAfter);
      const guard = p2RefGuard(rowsAfter, layersAfter, neutralAfter, "supersede",
                               { object_id: objectId, layer_id: targetLayer });
      if (guard) {
        return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      }
      const seq = await putAtom(handle, doc, p2Envelope("supersede", {
        object_id: objectId, layer_id: targetLayer, data,
      }));
      if (orphan) {
        await putAtom(handle, doc, p2Envelope("tombstone", { layer_id: ownerLayer }));
      }
      const out = { ok: true, seq, server: false, object_id: objectId, revived: true,
                    note: "确定性 object_id 撞上墓碑 ⇒ 复活并整组换新参数（supersede，非键级合并）" };
      out[effectKey] = name;
      return json(out);
    }
    async function p2cUpdateEffect(kind, request = body) {
      const objectId = request.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const patch = request.params;
      if (!patch || typeof patch !== "object" || Array.isArray(patch)) return p2Bad("params 必须是对象（必填）");
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const v = p2ObjectView(rows, objectId);
      if (!v.found || neutral.has(v.__create_id)) return p2Missing(`对象 ${objectId} 不存在`);
      if (v.type !== kind) {
        const pointer = v.type === "filter" ? "请用 update_filter"
          : v.type === "adjustment" ? "请用 update_adjustment"
            : "请用 update_filter / update_adjustment";
        return p2Bad(`${objectId} 不是${kind}对象（它是${v.type}对象）；${pointer}`);
      }
      const data = (v.data && typeof v.data === "object" && !Array.isArray(v.data)) ? { ...v.data } : {};
      const oldParams = (data.params && typeof data.params === "object") ? data.params : {};
      data.params = { ...oldParams, ...patch };
      if (request.opacity !== undefined) {
        const op = Number(request.opacity);
        if (!Number.isFinite(op) || op < 0 || op > 1) return p2Bad("opacity 必须在 [0,1] 内");
        data.opacity = op;
      }
      const layers = p2PresetLayers(rows, neutral);
      const guard = p2RefGuard(rows, layers, neutral, "supersede",
        { object_id: objectId, layer_id: v.layer_id });
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const seq = await putAtom(handle, doc, p2Envelope("supersede", {
        object_id: objectId, layer_id: v.layer_id, data,
      }));
      return json({ ok: true, seq, server: false, object_id: objectId,
                    note: "已写入 supersede 原子（params 已合并）" });
    }
    if (path === "/api/tools/draw_text") {
      const _textDir = body && body.direction;
      void _textDir;
      const d = body.data;
      if (!d || typeof d !== "object" || typeof d.text !== "string" || !d.text) {
        return p2Bad("data.text 必填（字符串，要绘制的文本）");
      }
      return p2cDraw("draw_text", "text", null);
    }

    if (path === "/api/tools/draw_shape") {
      return p2cDraw("draw_shape", "shape", p2cShapeBboxNorm);
    }

    if (path === "/api/tools/fill") {
      if (!body.data || typeof body.data !== "object") return p2Bad("data 必须是对象（必填）");
      if (body.data.region === undefined && body.data.bbox === undefined) {
        const rows = await atomsOf(handle, doc);
        const { w, h } = p2cDocSize(rows);
        body.data.region = { x: 0, y: 0, w, h };
      }
      return p2cDraw("fill", "shape", p2cFillNorm);
    }

    if (path === "/api/tools/fill_region") {
      const layerId = body.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      const shape = body.shape;
      if (!shape || typeof shape !== "object") return p2Bad("shape 必须是对象（必填）");
      if (body.color === undefined) return p2Bad("缺少 color（{r,g,b,a} 或 #rrggbb）");
      const texture = body.texture !== undefined ? body.texture : "smooth";
      if (texture !== "smooth") {
        return p2Bad(typeof texture === "object" && texture !== null
          ? "本地内核不支持纹理填充（`texture` 是**取色来源**：位图 blob 或画面那块矩形 ✓ 服务端才实现 ✓）"
            + " ⇒ 勾回「服务器渲染」再填这一笔；笔触质感（厚涂/干刷）是另一件事，另行排期"
          : "texture=" + String(texture) + " 暂不支持 ⇒ 目前只有缺省（= smooth）；厚涂/干刷肌理是独立的活，另行排期");
      }
      const opacity = body.opacity !== undefined ? Number(body.opacity) : 1;
      if (!Number.isFinite(opacity) || opacity < 0 || opacity > 1) return p2Bad("opacity 必须在 [0,1] 内");
      const parsed = p2cParseColor(body.color);
      if (!parsed) return p2Bad("color 解析不了 ⇒ 给 {r,g,b,a} / [r,g,b(,a)] / #rrggbb[aa]");
      const color = {
        r: parsed[0], g: parsed[1], b: parsed[2],
        a: Math.max(0, Math.min(255, Math.round(parsed[3] * opacity))),
      };
      const num = (key, def) => {
        const v = shape[key] !== undefined ? Number(shape[key]) : def;
        return Number.isFinite(v) ? v : def;
      };
      const skind = shape.type !== undefined ? String(shape.type) : "rect";
      const feather = Math.max(0, shape.feather !== undefined ? Number(shape.feather)
        : (body.feather !== undefined ? Number(body.feather) : 0));
      let geometry = null;
      if (skind === "rect") {
        geometry = { kind: "rect",
                     bbox: { x: num("x", 0), y: num("y", 0), w: num("w", 0), h: num("h", 0) },
                     feather };
      } else if (skind === "ellipse") {
        const cx = num("cx", 0), cy = num("cy", 0), rx = num("rx", 0), ry = num("ry", 0);
        geometry = { kind: "ellipse",
                     bbox: { x: cx - rx, y: cy - ry, w: rx * 2, h: ry * 2 }, feather };
      } else if (skind === "polygon") {
        const pts = shape.points;
        if (!Array.isArray(pts) || pts.length === 0) return p2Bad("polygon 需要 shape.points（[[x,y], ...]）");
        geometry = { kind: "polygon", points: pts, feather };
      } else if (skind === "path") {
        return p2Bad("本地内核不解析 SVG 路径（`shape.d` ⇒ 需要路径解析器 ✓ 服务端有 ✓）"
          + " ⇒ 勾回「服务器渲染」再填这一笔，或改写成 polygon 顶点");
      } else {
        return p2Bad("shape.type 必须是 rect/ellipse/polygon（path 只有服务端认），得到 " + skind);
      }
      const objectId = (typeof body.object_id === "string" && body.object_id) ? body.object_id : p2cNewObjectId();
      const seq = await putAtom(handle, doc, p2Envelope("draw_shape", {
        object_id: objectId, layer_id: layerId, type: "shape",
        data: { geometry, color },
      }));
      return json({ ok: true, seq, server: false, object_id: objectId, shape: skind,
                    opacity, texture: null,
                    note: "已写入 draw_shape 原子（fill_region 与手画图形同一条路）" });
    }

    if (path === "/api/tools/smudge") {
      return p2cRetouch("smudge");
    }

    if (path === "/api/tools/clone_stamp") {
      return p2cRetouch("clone_stamp");
    }

    if (path === "/api/tools/heal_stamp") {
      return p2cRetouch("heal");
    }

    if (path === "/api/tools/patch") {
      return p2cRetouch("patch");
    }

    if (path === "/api/tools/gradient_fill") {
      const layerId = body.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      const from = p2cParseColor(body.from), to = p2cParseColor(body.to);
      if (!from || !to) return p2Bad("from/to 颜色解析失败（支持 #RRGGBB、[r,g,b,a]、{r,g,b,a}）");
      const gkind = body.kind !== undefined ? String(body.kind) : "linear";
      if (gkind !== "linear" && gkind !== "radial") return p2Bad("kind 必须是 linear/radial，得到 " + gkind);
      const rows = await atomsOf(handle, doc);
      const { w: cw, h: ch } = p2cDocSize(rows);
      let tx0 = 0, ty0 = 0, tw = cw, th = ch;
      if (body.region && typeof body.region === "object" && !Array.isArray(body.region)) {
        const rg = body.region;
        tx0 = Math.max(0, Math.floor(Number(rg.x) || 0));
        ty0 = Math.max(0, Math.floor(Number(rg.y) || 0));
        tw = Math.max(1, Math.min(cw - tx0, Math.floor(Number(rg.w) || cw)));
        th = Math.max(1, Math.min(ch - ty0, Math.floor(Number(rg.h) || ch)));
      }
      const angleDeg = body.angle !== undefined ? Number(body.angle) : 0;
      const ang = (Number.isFinite(angleDeg) ? angleDeg : 0) * Math.PI / 180;
      const dx = Math.cos(ang), dy = Math.sin(ang);
      const projs = [0, tw, 0, tw].map((x, i) => x * dx + (i < 2 ? 0 : th) * dy);
      const minP = Math.min(...projs), span = Math.max(1e-6, Math.max(...projs) - minP);
      let ccx = tw / 2, ccy = th / 2;
      if (body.center) {
        const c = body.center;
        const px = c.x !== undefined ? Number(c.x) : (Array.isArray(c) ? Number(c[0]) : NaN);
        const py = c.y !== undefined ? Number(c.y) : (Array.isArray(c) ? Number(c[1]) : NaN);
        if (!Number.isFinite(px) || !Number.isFinite(py)) return p2Bad("center 必须是 {x,y} 或 [x,y]");
        ccx = px - tx0; ccy = py - ty0;
      }
      const radius = Math.max(1e-6, body.radius !== undefined ? Number(body.radius)
        : Math.sqrt(tw * tw + th * th) / 2);
      const rgba = new Uint8Array(tw * th * 4);
      for (let row = 0; row < th; row++) {
        for (let col = 0; col < tw; col++) {
          let t;
          if (gkind === "radial") {
            const ddx = col - ccx, ddy = row - ccy;
            t = Math.min(1, Math.max(0, Math.sqrt(ddx * ddx + ddy * ddy) / radius));
          } else {
            t = Math.min(1, Math.max(0, ((col * dx + row * dy) - minP) / span));
          }
          const at = (row * tw + col) * 4;
          for (let cch = 0; cch < 4; cch++) {
            rgba[at + cch] = Math.round(Math.min(255, Math.max(0, from[cch] + (to[cch] - from[cch]) * t)));
          }
        }
      }
      try {
        const objectId = (typeof body.object_id === "string" && body.object_id) ? body.object_id : p2cNewObjectId();
        const { seq, blob_hash } = await p2cPutImportImage({
          layerId, rgba, w: tw, h: th,
          region: { x: tx0, y: ty0, w: tw, h: th },
          source: { kind: "gradient_fill", gradient: gkind, angle: angleDeg },
          objectId,
        });
        return json({ ok: true, seq, server: false, object_id: objectId, blob_hash,
                      kind: gkind, angle: angleDeg, region: { x: tx0, y: ty0, w: tw, h: th },
                      note: "渐变已在本地按服务端算法逐像素算出并写入 import_image 原子" });
      } catch (err) { return p2cKernel501(err); }
    }

    if (path === "/api/tools/texture_background") {
      const layerId = body.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      const texture = body.texture;
      if (typeof texture !== "string" || !texture) return p2Bad("texture 必填（纹理名）");
      const mode = body.mode !== undefined ? String(body.mode) : "tile";
      if (["tile", "stretch", "cover"].indexOf(mode) < 0) {
        return p2Bad("未知铺法 " + mode + " ⇒ 可用：tile / stretch / cover");
      }
      const rows = await atomsOf(handle, doc);
      const { w: cw, h: ch } = p2cDocSize(rows);
      let tx0 = 0, ty0 = 0, tw = cw, th = ch;
      if (body.region && typeof body.region === "object" && !Array.isArray(body.region)) {
        const rg = body.region;
        tx0 = Math.max(0, Math.floor(Number(rg.x) || 0));
        ty0 = Math.max(0, Math.floor(Number(rg.y) || 0));
        tw = Math.max(1, Math.min(cw - tx0, Math.floor(Number(rg.w) || cw)));
        th = Math.max(1, Math.min(ch - ty0, Math.floor(Number(rg.h) || ch)));
      }
      let tileBytes;
      try {
        const res = await fetch("/textures/" + encodeURIComponent(texture), { cache: "no-store" });
        if (!res.ok) {
          return json({ ok: false, error: "texture_not_found", server: false,
                        reason: texture + " ⇒ HTTP " + res.status }, 404);
        }
        tileBytes = new Uint8Array(await res.arrayBuffer());
      } catch (err) {
        return json({ ok: false, error: "texture_not_found", server: false,
                      reason: texture + " ⇒ " + String((err && err.message) || err) }, 404);
      }
      let tile;
      try { tile = await p2cDecodePng(tileBytes); }
      catch (err) {
        return json({ ok: false, error: "texture_decode_failed", server: false,
                      reason: "纹理解码失败（" + String((err && err.message) || err).slice(0, 200) +
                              "）：内核只解 PNG" }, 400);
      }
      const rgba = new Uint8Array(tw * th * 4);
      const src = tile.data, sw = tile.w, sh = tile.h;
      if (mode === "tile") {
        for (let y = 0; y < th; y++) for (let x = 0; x < tw; x++) {
          const s = ((y % sh) * sw + (x % sw)) * 4, d = (y * tw + x) * 4;
          rgba[d] = src[s]; rgba[d + 1] = src[s + 1]; rgba[d + 2] = src[s + 2]; rgba[d + 3] = src[s + 3];
        }
      } else {
        const scale = mode === "cover" ? Math.max(tw / sw, th / sh) : 1;
        const dw = mode === "cover" ? sw * scale : tw, dh = mode === "cover" ? sh * scale : th;
        const ox = mode === "cover" ? (dw - tw) / 2 : 0, oy = mode === "cover" ? (dh - th) / 2 : 0;
        for (let y = 0; y < th; y++) for (let x = 0; x < tw; x++) {
          const sx = Math.min(sw - 1, Math.max(0, Math.floor((x + ox) / dw * sw)));
          const sy = Math.min(sh - 1, Math.max(0, Math.floor((y + oy) / dh * sh)));
          const s = (sy * sw + sx) * 4, d = (y * tw + x) * 4;
          rgba[d] = src[s]; rgba[d + 1] = src[s + 1]; rgba[d + 2] = src[s + 2]; rgba[d + 3] = src[s + 3];
        }
      }
      try {
        const objectId = (typeof body.object_id === "string" && body.object_id) ? body.object_id : p2cNewObjectId();
        const { seq, blob_hash } = await p2cPutImportImage({
          layerId, rgba, w: tw, h: th,
          region: { x: tx0, y: ty0, w: tw, h: th },
          source: { kind: "texture_background", texture, mode },
          objectId,
        });
        return json({ ok: true, seq, server: false, object_id: objectId, blob_hash,
                      texture, mode, region: { x: tx0, y: ty0, w: tw, h: th },
                      note: "纹理已在本地铺好并写入 import_image 原子（stretch 用 nearest 采样）" });
      } catch (err) { return p2cKernel501(err); }
    }

    if (path === "/api/tools/medium_stroke") {
      const _p = [body.layer_id, body.medium, body.points, body.size, body.color, body.color_to,
                  body.color_space, body.color_mixing, body.smooth, body.symmetry, body.load,
                  body.wetness, body.texture, body.clip_to_selection, body.object_id];
      void _p;
      return json({ ok: false, error: "not_implemented_locally", endpoint: "/api/tools/medium_stroke",
                    reason: "medium_stroke：服务端用介质插件宿主（yanshi_medium_host）逐笔渲染成位图再提交 import_image；" +
                            "本地 wasm 内核没有介质引擎，无法如实复现",
                    server: false }, 501);
    }
    if (path === "/api/tools/wash_region") {
      const _p = [body.layer_id, body.region, body.from_color, body.color, body.to_color, body.ink_tone, body.angle_deg, body.opacity, body.feather_px, body.bleed_radius_px, body.paper_type, body.cloud_reserve, body.pigment_mix, body.seed, body.preview, body.wait_for_render];
      void _p;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "wash_region 需连接服务端水墨引擎执行");
    }
    if (path === "/api/tools/stamp_seal") {
      const _p = [body.layer_id, body.text, body.x, body.y, body.size, body.style, body.shape, body.color, body.carve_wear, body.oil_bleed, body.companion_text, body.opaque_cinnabar, body.seed, body.preview, body.wait_for_render];
      void _p;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "stamp_seal 需连接服务端篆刻引擎执行");
    }
    if (path === "/api/tools/chinese_mount") {
      const _p = [body.mode, body.format, body.border_color, body.border_width, body.grid_style, body.columns, body.line_alpha, body.layer_id, body.preview, body.wait_for_render];
      void _p;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "chinese_mount 需连接服务端装裱与留白分析引擎执行");
    }
    if (path === "/api/tools/dip_ink") {
      const _p = [body.brush_slot, body.water_load, body.belly_ink, body.tip_ink, body.tip_color, body.belly_color, body.pigment_type, body.wipe_excess, body.reshape_tip];
      void _p;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "dip_ink 需连接服务端 V4 水墨物理引擎执行");
    }
    if (path === "/api/tools/apply_alum") {
      const _p = [body.layer_id, body.points, body.region, body.size, body.radius, body.strength, body.paper_type];
      void _p;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "apply_alum 需连接服务端 V4 胶矾阻流引擎执行");
    }
    if (path === "/api/tools/analyze_ink_structure") {
      const _p = [body.doc_id, body.layer_id, body.path, body.region];
      void _p;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "analyze_ink_structure 需连接服务端水墨结构分析引擎执行");
    }
    if (path === "/api/tools/query_wetness_window") {
      const _p = [body.layer_id, body.region, body.couple_layers];
      void _p;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "query_wetness_window 需连接服务端 V4 物理水墨引擎执行");
    }
    if (path === "/api/tools/advance_drying") {
      const _p = [body.layer_id, body.all_layers, body.seconds, body.blot_strength];
      void _p;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "advance_drying 需连接服务端 V4 物理水墨引擎执行");
    }
    if (path === "/api/tools/ink_wash_patch") {
      const _iwp = [body.layer_id, body.polygon, body.holes, body.flow_axis_deg, body.color, body.ink_type, body.pigment_type, body.opacity, body.ink_gradient, body.wet_ink, body.water, body.paper_type, body.blend_mode, body.wet_overlap_ceiling, body.gravity_tilt, body.couple_layers, body.couple_alum_layers, body.couple_wetness_layers, body.object_id, body.preview, body.aged_warmth, body.max_active_fluid_tiles, body.wait_for_render];
      void _iwp;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "ink_wash_patch 需连接服务端 V4 物理水墨引擎执行");
    }
    if (path === "/api/tools/layout_calligraphy_sheet") {
      const _lcs = [body.canvas_w, body.canvas_h, body.columns_text, body.style, body.margin, body.seed, body.format, body.colophon_text, body.enable_grouping, body.include_timelapse, body.timelapse_duration_ms];
      void _lcs;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "layout_calligraphy_sheet 需连接服务端或 WASM V5 书法章法引擎执行");
    }
    if (path === "/api/tools/plan_calligraphy_strokes") {
      const req = {
        text: body.text ?? "",
        script: body.script ?? "kaishu",
        master: body.master ?? null,
        practice_mode: body.practice_mode ?? null,
        material_override: body.material_override ?? null,
        canvas_w: body.canvas_w ?? 1024,
        canvas_h: body.canvas_h ?? 1024,
        layout_mode: body.layout_mode ?? null,
        format: body.format ?? null,
        char_size_px: body.char_size_px ?? null,
        origin_x: body.origin_x ?? null,
        origin_y: body.origin_y ?? null,
        include_airborne: Boolean(body.include_airborne),
        sample_step_px: body.sample_step_px ?? null,
        seed: body.seed ?? 7000,
        list_masters: Boolean(body.list_masters),
        compare_strokes: body.compare_strokes ?? null,
        colophon_text: body.colophon_text ?? null,
        colophon_script: body.colophon_script ?? null,
        enable_inter_char_qiansi: body.enable_inter_char_qiansi ?? null,
        blend_masters: body.blend_masters ?? null,
        dna_override: body.dna_override ?? null,
        extract_from_samples: body.extract_from_samples ?? null,
        column_spacing_px: body.column_spacing_px ?? null,
        row_spacing_px: body.row_spacing_px ?? null,
        target_box: body.target_box ?? null,
        enable_intra_char_qiansi: body.enable_intra_char_qiansi ?? null,
        dip_every_n_chars: body.dip_every_n_chars ?? null,
        reference_layer_id: body.reference_layer_id ?? null,
        reference_bbox: body.reference_bbox ?? null,
        script_variant: body.script_variant ?? null,
      };
      const wasmMod = typeof window !== "undefined" ? window.__yanshiWasm : null;
      if (wasmMod && typeof wasmMod.plan_calligraphy_strokes_json === "function") {
        return json(JSON.parse(wasmMod.plan_calligraphy_strokes_json(JSON.stringify(req))));
      }
      return p2ToolFailure(501, "unsupported_in_local_pwa", "plan_calligraphy_strokes 需连接服务端或加载 WASM V7 书法骨架引擎执行");
    }
    if (path === "/api/tools/plan_xieyi_strokes") {
      const subject = String(body.subject || "tree_branches").trim().toLowerCase();
      const layerId = String(body.layer_id || "ink_main");
      const bbox = Array.isArray(body.bbox) && body.bbox.length >= 4
        ? body.bbox.slice(0, 4).map(Number)
        : [160, 140, 680, 720];
      const style = String(body.style || (subject === "bamboo" ? "upright" : "lujiao"));
      const density = Math.max(0.3, Math.min(2.0, Number(body.density ?? 1.0) || 1.0));
      const scale = Math.max(0.4, Math.min(2.5, Number(body.scale ?? 1.0) || 1.0));
      const inkColor = String(body.ink_color || "#1A1816");
      const seed = Number(body.seed ?? 1300) || 1300;
      const [bx, by, bw, bh] = bbox;
      const strokes = [{
        index: 0,
        stage: "gou",
        role: subject === "bamboo" ? "culm" : "trunk",
        brush_stroke_args: {
          layer_id: layerId,
          brush: subject === "bamboo" ? "jianhao" : "langhao",
          size: Math.round(Math.max(6, Math.min(36, Math.min(bw, bh) * 0.04 * scale)) * 10) / 10,
          color: inkColor,
          tip_side: "both_edges",
          side_ink_gradient: 0.65,
          bristle_physics: true,
          paper_type: "xuan_raw",
          points: [
            { x: Math.round((bx + bw * 0.45) * 10) / 10, y: Math.round((by + bh * 0.92) * 10) / 10, pressure: 0.88 },
            { x: Math.round((bx + bw * 0.50) * 10) / 10, y: Math.round((by + bh * 0.20) * 10) / 10, pressure: 0.62 }
          ]
        }
      }];
      return json({
        ok: true,
        server: false,
        subject,
        style,
        bbox,
        density,
        seed,
        total_strokes: strokes.length,
        stage_counts: { gou: 1, cun: 0, ran: 0, dian: 0 },
        strokes,
      });
    }
    if (path === "/api/tools/write_calligraphy") {
      const _wc = [
        body.layer_id, body.text, body.script, body.master, body.practice_mode,
        body.material_override, body.canvas_w, body.canvas_h, body.layout_mode,
        body.format, body.char_size_px, body.origin_x, body.origin_y,
        body.sample_step_px, body.seed, body.auto_dip, body.brush_slot,
        body.color, body.wait_for_render, body.include_plan,
        body.colophon_text, body.colophon_script, body.enable_inter_char_qiansi, body.blend_masters,
        body.dna_override, body.grid_style, body.seal_text, body.yinshou_seal_text,
        body.zizhang_seal_text, body.yajiao_seal_text, body.punctuation_style, body.include_airborne,
        body.column_spacing_px, body.row_spacing_px, body.target_box, body.avoid_existing_ink,
        body.reference_layer_id, body.reference_image_path, body.reference_bbox, body.enable_intra_char_qiansi,
        body.dip_every_n_chars, body.ink_floor, body.reservoir_capacity, body.depletion_scale,
        body.ink_color, body.opacity, body.water_load, body.dry_edge_crispness,
        body.ink_floor_luma, body.script_variant, body.use_leash, body.leash_cfg,
      ];
      void _wc;
      return p2ToolFailure(501, "unsupported_in_local_pwa", "write_calligraphy 需连接服务端 V7.1 物理书法闭环引擎执行");
    }
    if (path === "/api/tools/scatter_strokes") {
      const _scatterInk = [body.ink_mode, body.ink_tone, body.wet_ink];
      void _scatterInk;
      const layerId = body.layer_id;
      if (typeof layerId !== "string" || !layerId) return p2Bad("layer_id 必填（字符串）");
      const brush = body.brush;
      if (typeof brush !== "string" || !brush) return p2Bad("brush 必填（字符串，.myb 笔刷名）");
      const seed = body.seed !== undefined ? Number(body.seed) : NaN;
      if (!Number.isFinite(seed) || seed < 0 || Math.floor(seed) !== seed) {
        return p2Bad("seed 必填（非负整数 ⇒ 同 seed 同结果）");
      }
      const count = body.count !== undefined ? Math.floor(Number(body.count)) : 24;
      if (!Number.isFinite(count) || count < 1 || count > 2000) return p2Bad("count 必须在 [1, 2000] 内");
      const area = body.area;
      if (!area || typeof area !== "object") return p2Bad("缺少 area（应为 {x, y, w, h}）");
      const rangeOf = (key, low, high) => {
        const v = body[key];
        if (Array.isArray(v) && v.length >= 2) {
          return [Number(v[0]) || low, Number(v[1]) || high];
        }
        return [low, high];
      };
      const [sizeLow, sizeHigh] = rangeOf("size_range", 6, 18);
      const [opLow, opHigh] = rangeOf("opacity_range", 0.4, 1);
      const direction = body.direction !== undefined ? String(body.direction) : "random";
      let fixedAngle = null;
      if (direction === "horizontal") fixedAngle = 0;
      else if (direction === "vertical") fixedAngle = Math.PI / 2;
      else if (direction !== "random") return p2Bad("direction 必须是 horizontal/vertical/random，得到 " + direction);
      let polygon = null;
      if (Array.isArray(body.polygon) && body.polygon.length >= 3) {
        polygon = body.polygon.map((p) => [Number(p[0]), Number(p[1])]);
      }
      const ax = Number(area.x) || 0, ay = Number(area.y) || 0;
      const aw = Number(area.w) || 0, ah = Number(area.h) || 0;
      if (aw <= 0 || ah <= 0) return p2Bad("area 的 w/h 必须是正数");
      const palette = Array.isArray(body.palette) && body.palette.length ? body.palette : ["#000000"];
      try {
        const { entry } = await p2cKernelFor();
        const { fetchBrushText, paintWithKernel } = await __loaders.brushLocal();
        const brushName = brush.endsWith(".myb") ? brush : brush + ".myb";
        const myb = await fetchBrushText(brushName);
        const next = p2cSplitmix64(seed);
        const inPoly = (x, y) => {
          let inside = false;
          for (let i = 0, j = polygon.length - 1; i < polygon.length; j = i++) {
            const xi = polygon[i][0], yi = polygon[i][1], xj = polygon[j][0], yj = polygon[j][1];
            if (((yi > y) !== (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi)) inside = !inside;
          }
          return inside;
        };
        let placed = 0;
        const seqs = [];
        for (let n = 0; n < count; n++) {
          let x = ax + next() * aw, y = ay + next() * ah;
          if (polygon) {
            let tries = 0;
            while (!inPoly(x, y) && tries < 16) {
              x = ax + next() * aw; y = ay + next() * ah; tries += 1;
            }
            if (!inPoly(x, y)) continue;
          }
          const size = sizeLow + next() * Math.max(0, sizeHigh - sizeLow);
          const alpha = opLow + next() * Math.max(0, opHigh - opLow);
          const angle = fixedAngle !== null ? fixedAngle : next() * Math.PI * 2;
          const pick = palette[Math.floor(next() * palette.length) % palette.length];
          const rgb = p2cParseColor(pick);
          if (!rgb) return p2Bad("palette 里有解析不了的颜色：" + JSON.stringify(pick));
          const color = { r: rgb[0], g: rgb[1], b: rgb[2], a: Math.min(255, Math.max(0, rgb[3] * alpha)) };
          const length = Math.max(4, size * 1.2);
          const pts = [[Math.round(x), Math.round(y)],
                       [Math.round(x + Math.cos(angle) * length), Math.round(y + Math.sin(angle) * length)]];
          const r = Math.ceil(size / 2) + 2;
          const x0 = Math.max(0, Math.floor(Math.min(pts[0][0], pts[1][0]) - r));
          const y0 = Math.max(0, Math.floor(Math.min(pts[0][1], pts[1][1]) - r));
          const x1 = Math.min(entry.w, Math.ceil(Math.max(pts[0][0], pts[1][0]) + r));
          const y1 = Math.min(entry.h, Math.ceil(Math.max(pts[0][1], pts[1][1]) + r));
          const region = { x: x0, y: y0, w: Math.max(1, x1 - x0), h: Math.max(1, y1 - y0) };
          const rgba = await withKernel(doc, () => paintWithKernel(entry.k, {
            myb, points: pts, size: Math.round(size), color, region,
          }));
          const { seq } = await p2cPutImportImage({
            layerId, rgba, w: region.w, h: region.h, region,
            source: { kind: "brush", brush: brushName, color, size: Math.round(size), seed },
          });
          seqs.push(seq);
          placed += 1;
        }
        return json({ ok: true, server: false, strokes: placed, seed, direction,
                      note: "撒点 PRNG 与服务端同算法（同 seed 同序列）；每笔走本地内核落笔并写入 import_image 原子" });
      } catch (err) { return p2cKernel501(err); }
    }

    if (path === "/api/tools/update_stroke") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const hasCore = body.core && typeof body.core === "object";
      const hasPreset = typeof body.preset === "string";
      const hasAdvanced = body.advanced !== undefined;
      if (!hasCore && !hasPreset && !hasAdvanced) {
        return p2Bad("update_stroke 需要 core / preset / advanced 至少一项");
      }
      const rows = await atomsOf(handle, doc);
      const v = p2ObjectView(rows, objectId);
      if (!v.found) return p2Missing("对象 " + objectId + " 不存在");
      if (v.deleted) return p2Bad("对象 " + objectId + " 已被删除");
      const data = (v.data && typeof v.data === "object" && !Array.isArray(v.data)) ? { ...v.data } : {};
      if (hasCore) for (const k of Object.keys(body.core)) data[k] = body.core[k];
      if (hasPreset) data.preset = body.preset;
      if (hasAdvanced) data.advanced = body.advanced;
      const seq = await putAtom(handle, doc, p2Envelope("supersede", {
        object_id: objectId, layer_id: v.layer_id, data,
      }));
      return json({ ok: true, seq, server: false, object_id: objectId,
                    note: "已写入 supersede 原子（core/preset/advanced 已合进当前 data）" });
    }

    if (path === "/api/tools/set_brush_dynamics") {
      return json({ ok: false, error: "not_implemented_locally", endpoint: "/api/tools/set_brush_dynamics",
                    reason: "set_brush_dynamics：服务端修改工作区笔刷缓存里的 .myb 文件（落笔时生效）；" +
                            "本地 PWA 的笔刷是随包静态资源，没有可写的笔刷缓存，无法如实复现",
                    server: false }, 501);
    }

    if (path === "/api/tools/add_filter") {
      return p2cAddEffect("filter");
    }

    if (path === "/api/tools/update_filter") {
      return p2cUpdateEffect("filter");
    }

    if (path === "/api/tools/add_adjustment") {
      return p2cAddEffect("adjustment");
    }

    if (path === "/api/tools/update_adjustment") {
      return p2cUpdateEffect("adjustment");
    }

    if (path === "/api/tools/estimate_dehaze") {
      const rows = await atomsOf(handle, doc);
      const { w: cw, h: ch } = p2cDocSize(rows);
      let rendered;
      try {
        rendered = await p2cRenderRgba(0, 0, cw, ch);
      } catch (err) { return p2cKernel501(err); }
      if (rendered && rendered.error) return p2Bad(rendered.error);
      const est = p2cEstimateAtmosphericLight(rendered.w, rendered.h, rendered.rgba);
      if (!est) return p2Bad("像素数与尺寸不匹配，无法估计");
      const fr = Math.fround;
      const omega = Math.min(fr(0.95), Math.max(fr(0.6), fr(fr(0.6) + fr(est.dark_mean * fr(0.6)))));
      return json({
        ok: true,
        server: false,
        air: est.air.map(fr),
        dark_channel_mean: fr(est.dark_mean),
        suggested: { omega: fr(omega), floor: 0.1 },
        note: "把 air/omega/floor 传给 add_filter {filter_name: \"dehaze\"}；渲染逐像素确定性",
      });
    }
    if (path === "/api/tools/list_engine_capabilities") {
      const specBad = p2ValidateArgsFor("list_engine_capabilities", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      return json({
        ok: true,
        blend_modes: P2_BLEND_NAMES.slice(),
        filters: P2_FILTER_NAMES.slice(),
        adjustments: P2_ADJUSTMENT_NAMES.slice(),
        retouch_kinds: P2_ENGINE_STATIC.retouch_kinds.slice(),
        liquify_kinds: P2_ENGINE_STATIC.liquify_kinds.slice(),
        mediums: P2_ENGINE_STATIC.mediums.slice(),
        example_mediums: P2_ENGINE_STATIC.example_mediums.slice(),
        dab_shape: P2_ENGINE_STATIC.dab_shape,
        retouch_kind_tools: P2_ENGINE_STATIC.retouch_kind_tools,
        brush_aliases: P2_ENGINE_STATIC.brush_aliases.slice(),
        filters_needing_params: P2_ENGINE_STATIC.filters_needing_params,
        medium_params: P2_ENGINE_STATIC.medium_params,
        brush_settings: P2_BRUSH_SETTING_NAMES.slice(),
        counts: {
          blend_modes: P2_BLEND_NAMES.length,
          filters: P2_FILTER_NAMES.length,
          adjustments: P2_ADJUSTMENT_NAMES.length,
          retouch_kinds: P2_ENGINE_STATIC.retouch_kinds.length,
          liquify_kinds: P2_ENGINE_STATIC.liquify_kinds.length,
          brush_settings: P2_BRUSH_SETTING_NAMES.length,
        },
        note: P2_ENGINE_NOTE,
        server: false,
      });
    }
    if (path === "/api/tools/list_effects") {
      const specBad = p2ValidateArgsFor("list_effects", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const layerRaw = body.layer_id;
      const layerFilter = typeof layerRaw === "string" ? layerRaw : null; // 照 `optional_str` ✓
      const rows = p2StateWindow(await atomsOf(handle, doc));
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      const seen = new Set();
      const effects = [];
      for (const r of rows) {
        const a = (r && r.atom) || {};
        const id = a.payload && a.payload.object_id;
        if (typeof id !== "string" || !id || seen.has(id)) continue;
        seen.add(id);
        const v = p2ObjectView(rows, id);
        if (!__p2Alive(rows, v, layers, neutral)) continue;
        if (v.type !== "adjustment" && v.type !== "filter") continue;
        if (layerFilter !== null && v.layer_id !== layerFilter) continue;
        const data = p2EffectiveData(v);
        const pick = (key) => (Object.prototype.hasOwnProperty.call(data, key) ? data[key] : null);
        effects.push({
          object_id: id,
          layer_id: v.layer_id ?? null,
          type: v.type,
          name: pick("name"),
          adjustment_type: pick("adjustment_type"),
          filter_name: pick("filter_name"),
          params: pick("params"),
          opacity: pick("opacity"),
          enabled: v.enabled !== false,
          __z: v.z_index ?? 0,
        });
      }
      const cmpId = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
      effects.sort((a, b) => cmpId(String(a.layer_id), String(b.layer_id))
        || (a.__z - b.__z) || cmpId(String(a.object_id), String(b.object_id)));
      for (const e of effects) delete e.__z;
      return json({ ok: true, server: false, effects, count: effects.length,
                    filter_aliases: P2_FILTER_ALIASES.map((e) => ({ ...e })),
                    supported: { adjustments: P2_ADJUSTMENT_NAMES.slice(),
                                 filters: P2_FILTER_NAMES.slice() } });
    }
    if (path === "/api/tools/sample_colors") {
      const specBad = p2ValidateArgsFor("sample_colors", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const rawPoints = body.points;
      if (!Array.isArray(rawPoints)) {
        return p2Bad("缺少 points ⇒ 形如 [[120,64], [200,80]]（画布坐标，像素）");
      }
      const points = [];
      for (let i = 0; i < rawPoints.length; i++) {
        const pair = rawPoints[i];
        if (!Array.isArray(pair)) {
          return p2Bad("points[" + i + "] 应为 [x,y]，实际 " + JSON.stringify(pair));
        }
        const x = (typeof pair[0] === "number" && Number.isFinite(pair[0])) ? pair[0] : null;
        if (x === null) return p2Bad("points[" + i + "][0] 不是数字");
        const yv = pair.length > 1 ? pair[1] : undefined;
        const y = (typeof yv === "number" && Number.isFinite(yv)) ? yv : null;
        if (y === null) return p2Bad("points[" + i + "][1] 不是数字");
        points.push([x, y]);
      }
      if (points.length === 0) return p2Bad("points 不能为空");
      const rows = await atomsOf(handle, doc);
      const { w: cw, h: ch } = p2cDocSize(rows);
      let ax = Infinity, ay = Infinity, bx = -Infinity, by = -Infinity;
      for (const [x, y] of points) {
        ax = Math.min(ax, x); ay = Math.min(ay, y);
        bx = Math.max(bx, x); by = Math.max(by, y);
      }
      const x0 = Math.max(0, Math.floor(ax));
      const y0 = Math.max(0, Math.floor(ay));
      const w = Math.max(1, Math.min(Math.floor(bx) - x0 + 1, Math.max(1, cw - x0)));
      const h = Math.max(1, Math.min(Math.floor(by) - y0 + 1, Math.max(1, ch - y0)));
      let rendered;
      try {
        rendered = await p2cRenderRgba(x0, y0, w, h);
      } catch (err) { return p2cKernel501(err); }
      if (rendered && rendered.error) return p2Bad(rendered.error);
      const stride = w * 4;
      const samples = [];
      let outsideCount = 0;
      for (let i = 0; i < points.length; i++) {
        const [x, y] = points[i];
        const outside = x < 0 || y < 0 || x >= cw || y >= ch;
        let rgba = null;
        if (outside) {
          outsideCount += 1;
        } else {
          const px = Math.max(0, Math.floor(x) - x0);
          const py = Math.max(0, Math.floor(y) - y0);
          const offset = py * stride + px * 4;
          if (offset + 4 <= rendered.rgba.length) {
            rgba = [rendered.rgba[offset], rendered.rgba[offset + 1],
                    rendered.rgba[offset + 2], rendered.rgba[offset + 3]];
          }
        }
        samples.push({ index: i, x, y, rgba, outside });
      }
      const warnings = outsideCount > 0 ? [
        outsideCount + " 个点在画布**外面** ⇒ 它们的 rgba 是 null ✓（画布 " + cw + "×" + ch +
        "，原点在**左上角** ✓）。这不是「画布边缘的颜色」✗ —— 那会让人以为取色成功 ✓。"
      ] : [];
      return json({ ok: true, server: false, count: samples.length,
                    outside_count: outsideCount, warnings,
                    region: { x: x0, y: y0, w, h }, samples });
    }
    if (path === "/api/tools/get_histogram") {
      const specBad = p2ValidateArgsFor("get_histogram", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const layerRaw = body.layer_id;
      const layerId = typeof layerRaw === "string" ? layerRaw : null; // 照 `optional_str` ✓
      const rows = await atomsOf(handle, doc);
      const { w: cw, h: ch } = p2cDocSize(rows);
      let region = null;
      if (body.region !== undefined && body.region !== null) {
        region = p2cParseRegion(body.region);
        if (!region) return p2Bad("region 必须是 {x,y,w,h} 或 [x,y,w,h]");
      }
      let props = null;
      if (layerId !== null) {
        props = p2LayerRenderProps(rows);
        if (!props.has(layerId)) {
          return p2ToolFailure(404, "reference_not_found", "图层 " + layerId + " 不存在",
                               { layer_id: layerId });
        }
      }
      const bbox = region || { x: 0, y: 0, w: cw, h: ch };
      let rendered;
      try {
        const extra = layerId !== null ? p2LayerScopeAtoms(rows, props, layerId) : null;
        rendered = await p2cRenderRgba(bbox.x, bbox.y, bbox.w, bbox.h, extra);
      } catch (err) { return p2cKernel501(err); }
      if (rendered && rendered.error) return p2Bad(rendered.error);
      const hist = p2cHistogramRgba8(rendered.rgba);
      if (hist.count === 0) return p2Precon("这块作用域没有像素可统计");
      const summaryOf = (buckets) => p2cHistSummary(buckets, hist.count);
      const scope = layerId !== null
        ? (region ? "layer_region" : "layer")
        : (region ? "region" : "document");
      return json({
        ok: true, server: false,
        scope, layer_id: layerId,
        region: { x: bbox.x, y: bbox.y, w: bbox.w, h: bbox.h },
        width: rendered.w, height: rendered.h,
        pixels: hist.count,
        channels: { r: hist.r, g: hist.g, b: hist.b, a: hist.a },
        luma: hist.luma,
        summary: {
          r: summaryOf(hist.r), g: summaryOf(hist.g), b: summaryOf(hist.b),
          a: summaryOf(hist.a), luma: summaryOf(hist.luma),
        },
      });
    }
    if (path === "/api/tools/transform_object") {
      const argError = p2TransformArgError(body);
      if (argError) return p2Bad(argError);
      const objectId = body.object_id;
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      const view = p2ObjectView(rows, objectId);
      if (!view.found || neutral.has(view.__create_id)) {
        return p2Missing("对象 " + objectId + " 不存在");
      }
      const compose = typeof body.compose === "boolean" ? body.compose : true;
      const bbox = p2ObjectBBox(rows, view, layers, neutral);
      let anchor = null;
      const rawAnchor = body.anchor;
      if (rawAnchor !== undefined && rawAnchor !== null) {
        if (!p2Num(rawAnchor.x) || !p2Num(rawAnchor.y)) return p2Bad("anchor 需要 {x, y}");
        anchor = [rawAnchor.x, rawAnchor.y];
      } else if (bbox) {
        anchor = [bbox.x + bbox.w / 2, bbox.y + bbox.h / 2];
      } else {
        return p2Precon("对象当前没有可用的包围盒，无法推出缺省 anchor；请显式给出 anchor");
      }
      const present = (key) => body[key] !== undefined && body[key] !== null;
      const requested = ["rotate", "scale", "translate"].filter(present).length;
      let local = [1, 0, 0, 1, 0, 0];
      if (present("rotate")) {
        if (!p2Num(body.rotate.degrees)) return p2Bad("rotate 需要 {degrees}");
        const radians = body.rotate.degrees * Math.PI / 180;
        const sin = Math.sin(radians), cos = Math.cos(radians);
        local = [cos, sin, -sin, cos, 0, 0];
      } else if (present("scale")) {
        const sx = p2Num(body.scale.x) ? body.scale.x : 1.0;
        const sy = p2Num(body.scale.y) ? body.scale.y : sx;
        if (Math.abs(sx) < 1e-6 && Math.abs(sy) < 1e-6) {
          return p2Bad("scale 不能两个方向都为 0（会把对象压成空）");
        }
        local = [sx, 0, 0, sy, 0, 0];
      } else if (present("translate")) {
        local = [1, 0, 0, 1,
                 p2Num(body.translate.dx) ? body.translate.dx : 0.0,
                 p2Num(body.translate.dy) ? body.translate.dy : 0.0];
      }
      if (requested !== 1) {
        return p2Bad("请给出 rotate / scale / translate **其中之一**（同时给多个会让叠加顺序变成没说清的事）");
      }
      const aboutAnchor = {
        matrix: [local[0], local[1], local[2], local[3],
                 local[4] + anchor[0] - (local[0] * anchor[0] + local[2] * anchor[1]),
                 local[5] + anchor[1] - (local[1] * anchor[0] + local[3] * anchor[1])],
        pivot: [0, 0],
      };
      const finalTransform = compose
        ? p2ComposeTransforms(aboutAnchor, view.transform)
        : aboutAnchor;
      const payload = { object_id: objectId,
                        transform: { matrix: finalTransform.matrix, pivot: finalTransform.pivot } };
      const guard = p2RefGuard(rows, layers, neutral, "move", payload);
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const seq = await putAtom(handle, doc, p2Envelope("move", payload));
      return json({ ok: true, object_id: objectId, anchor, composed: compose,
                    matrix: finalTransform.matrix, head: seq, server: false,
                    note: "已写入 move 原子（绝对矩阵；缺省 anchor = 折叠后包围盒中心）" });
    }

    if (path === "/api/tools/convert_to_path") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const v = p2ObjectView(rows, objectId);
      if (!v.found) return p2Missing("对象 " + objectId + " 不存在");
      if (v.deleted) return p2Bad("对象 " + objectId + " 已被删除");
      const srcData = (v.data && typeof v.data === "object" && !Array.isArray(v.data)) ? v.data : {};
      const pts = srcData.points || (srcData.geometry && srcData.geometry.points);
      if (!Array.isArray(pts) || pts.length === 0) {
        return p2Bad("源对象没有可转换的 points（仅支持点列→路径）");
      }
      const nodes = [];
      for (const p of pts) {
        const x = Number(p.x !== undefined ? p.x : p[0]), y = Number(p.y !== undefined ? p.y : p[1]);
        if (!Number.isFinite(x) || !Number.isFinite(y)) return p2Bad("源 points 里有非数字坐标");
        nodes.push({ x, y, in: [0, 0], out: [0, 0] });
      }
      const pathData = { ...srcData };
      delete pathData.points;
      if (pathData.geometry) {
        const g = { ...pathData.geometry };
        delete g.points;
        pathData.geometry = g;
      }
      pathData.nodes = nodes;
      pathData.closed = body.closed === true;
      const pathId = (typeof body.path_id === "string" && body.path_id) ? body.path_id : p2cNewObjectId();
      const seq = await putAtom(handle, doc, p2Envelope("create_object", {
        object_id: pathId, layer_id: v.layer_id, type: "path", data: pathData,
      }));
      const tombSeq = await putAtom(handle, doc, p2Envelope("tombstone", { object_id: objectId }));
      return json({ ok: true, seq, server: false, path_id: pathId, from: objectId,
                    nodes: nodes.length, tombstone_seq: tombSeq,
                    note: "已写入 create_object{type:path}＋原对象 tombstone（与服务端同为两条原子）" });
    }

    if (path === "/api/tools/convert_to_shape") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const v = p2ObjectView(rows, objectId);
      if (!v.found) return p2Missing("对象 " + objectId + " 不存在");
      if (v.deleted) return p2Bad("对象 " + objectId + " 已被删除");
      const srcData = (v.data && typeof v.data === "object" && !Array.isArray(v.data)) ? v.data : {};
      const pts = srcData.points || (srcData.geometry && srcData.geometry.points) || srcData.nodes;
      if (!Array.isArray(pts) || pts.length < 3) {
        return p2Bad("多边形至少需要三个顶点（当前 " + (Array.isArray(pts) ? pts.length : 0) + " 个）");
      }
      const xy = [];
      for (const p of pts) {
        const x = Number(p.x !== undefined ? p.x : p[0]), y = Number(p.y !== undefined ? p.y : p[1]);
        if (!Number.isFinite(x) || !Number.isFinite(y)) return p2Bad("源点列里有非数字坐标");
        xy.push([x, y]);
      }
      const xs = xy.map((p) => p[0]), ys = xy.map((p) => p[1]);
      const bbox = { x: Math.min(...xs), y: Math.min(...ys),
                     w: Math.max(...xs) - Math.min(...xs), h: Math.max(...ys) - Math.min(...ys) };
      const shapeData = { ...srcData };
      delete shapeData.nodes; delete shapeData.points; delete shapeData.closed;
      if (shapeData.geometry) {
        const g = { ...shapeData.geometry };
        delete g.points; delete g.nodes;
        shapeData.geometry = g;
      }
      shapeData.geometry = { ...(shapeData.geometry || {}), kind: "polygon", points: xy, bbox };
      shapeData.bbox = bbox;
      const shapeId = (typeof body.shape_id === "string" && body.shape_id) ? body.shape_id : p2cNewObjectId();
      const seq = await putAtom(handle, doc, p2Envelope("create_object", {
        object_id: shapeId, layer_id: v.layer_id, type: "shape", data: shapeData,
      }));
      const tombSeq = await putAtom(handle, doc, p2Envelope("tombstone", { object_id: objectId }));
      return json({ ok: true, seq, server: false, shape_id: shapeId, from: objectId,
                    vertices: xy.length, bbox: [bbox.x, bbox.y, bbox.w, bbox.h], tombstone_seq: tombSeq,
                    note: "已写入 create_object{type:shape}＋原对象 tombstone（与服务端同为两条原子）" });
    }

    if (path === "/api/tools/liquify_push") {
      return p2cLiquify("push");
    }

    if (path === "/api/tools/liquify_pinch") {
      return p2cLiquify("pinch");
    }

    if (path === "/api/tools/liquify_twirl") {
      return p2cLiquify("twirl");
    }
    if (path === "/api/tools/sample_color") {
      const x = Number(body.x !== undefined ? body.x : q.get("x"));
      const y = Number(body.y !== undefined ? body.y : q.get("y"));
      if (!Number.isFinite(x) || !Number.isFinite(y)) {
        return p2Bad("缺少 x/y（画布坐标，像素 ⇒ 例如 {\"x\": 120, \"y\": 64}）");
      }
      try {
        const { png } = await p2cRenderPng(x, y, 1, 1);
        const img = await p2cDecodePng(png);
        const d = img.data;
        if (!d || d.length < 4) {
          return json({ ok: true, server: false, x, y, rgba: null,
                        note: "取不到像素（读不出与读到黑点是两件事）" });
        }
        const rgba = [d[0], d[1], d[2], d[3]];
        const hex = "#" + rgba.slice(0, 3).map((v) => v.toString(16).padStart(2, "0")).join("");
        return json({ ok: true, server: false, x, y, rgba, hex });
      } catch (err) { return p2cKernel501(err); }
    }

    if (path === "/api/tools/analyze_region") {
      if (body.region === undefined || body.region === null ||
          (typeof body.region !== "object")) {
        return p2Bad("缺少必填参数 region");
      }
      const region = p2cParseRegion(body.region);
      if (!region) return p2Bad("region 必须是 {x,y,w,h} 或 [x,y,w,h]");
      const flag = body.compare_with_reference;
      if (flag !== undefined && flag !== null && typeof flag !== "boolean") {
        const kind = Array.isArray(flag) ? "array" : typeof flag === "object" ? "object" : typeof flag;
        return p2Bad(`参数 compare_with_reference 类型应为 boolean，实际为 ${kind}`);
      }
      let rendered;
      try {
        rendered = await p2cRenderRgba(region.x, region.y, region.w, region.h);
      } catch (err) { return p2cKernel501(err); }
      if (rendered && rendered.error) return p2Bad(rendered.error);
      const pixels = rendered.rgba;
      const width = rendered.w, height = rendered.h;
      if (!pixels || pixels.length === 0) {
        return p2Precon("这块区域没有像素可分析");
      }
      const SIDE = 16;
      const counts = new Float64Array(SIDE * SIDE * SIDE);
      const sumsR = new Float64Array(SIDE * SIDE * SIDE);
      const sumsG = new Float64Array(SIDE * SIDE * SIDE);
      const sumsB = new Float64Array(SIDE * SIDE * SIDE);
      let brightness = 0.0;
      let warm = 0, cool = 0;
      const n4 = pixels.length - (pixels.length % 4);
      for (let index = 0; index < n4; index += 4) {
        const r = pixels[index], g = pixels[index + 1], b = pixels[index + 2];
        const bucket = ((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4);
        counts[bucket] += 1;
        sumsR[bucket] += r; sumsG[bucket] += g; sumsB[bucket] += b;
        brightness += 0.299 * r + 0.587 * g + 0.114 * b;
        if (r > b) warm += 1;
        else if (b > r) cool += 1;
      }
      const total = Math.max(1, Math.floor(pixels.length / 4));
      const order = [];
      for (let i = 0; i < counts.length; i++) if (counts[i] > 0) order.push(i);
      order.sort((a, b) => (counts[b] - counts[a]) || (a - b));
      const dominant = order.slice(0, 5).map((i) => {
        const count = Math.max(1, counts[i]);
        const r = Math.floor(sumsR[i] / count);
        const g = Math.floor(sumsG[i] / count);
        const b = Math.floor(sumsB[i] / count);
        const hex = "#" + [r, g, b].map((v) => v.toString(16).padStart(2, "0")).join("");
        return { r, g, b, hex, count, share: count / total };
      });
      let comparison = null;
      if (body.compare_with_reference === true) {
        const cmp = await p2cCompareWithReference(width, height, pixels);
        if (cmp && cmp.error) return p2Bad(/** @type {string} */ (cmp.error));
        comparison = cmp ? cmp.value : null;
      }
      return json({
        ok: true,
        server: false,
        width,
        height,
        pixels: total,
        comparison_with_reference: comparison,
        dominant_colors: dominant,
        avg_brightness: brightness / total / 255.0,
        warm_pixels: warm,
        cool_pixels: cool,
        warm_cool_ratio: (warm + cool === 0) ? 0.5 : warm / (warm + cool),
      });
    }

    if (path === "/api/tools/export_png") {
      const exBool = (key) => {
        const value = body[key];
        if (value === undefined || value === null) return { value: false };
        if (typeof value !== "boolean") {
          return { err: p2Bad(key + " 必须是布尔值，得到 " + JSON.stringify(value)) };
        }
        return { value };
      };
      const exReturn = exBool("return_image");
      if (exReturn.err) return exReturn.err;
      let exMaxPx = null;
      if (body.max_px !== undefined && body.max_px !== null) {
        const raw = body.max_px;
        if (typeof raw !== "number" || !Number.isInteger(raw) || raw < 0) {
          return p2Bad("参数 max_px 必须是不小于 0 的整数（长边上限，钳到 1..=8192），得到 "
                       + JSON.stringify(raw));
        }
        exMaxPx = Math.min(8192, Math.max(1, raw));
      }
      let exLod = 0;
      if (body.lod !== undefined && body.lod !== null) {
        const raw = body.lod;
        if (typeof raw !== "number" || !Number.isInteger(raw) || raw < 0 || raw > 3) {
          return p2Bad("lod 必须是 0..=3 的整数（0 = 全分辨率，1/2/3 逐档减半），得到 " + JSON.stringify(raw));
        }
        exLod = raw;
      }
      const exDeterministic = body.deterministic === true;
      const exWantsImage = exReturn.value;
      if (body.format !== undefined && body.format !== null && body.format !== "png") {
        return p2ToolFailure(501, "not_implemented_locally",
          "本地 export_png 只有 PNG 编码器 ⇒ format=" + JSON.stringify(body.format)
          + " 本地不支持（不会静默回 PNG）；请去掉 format，或在联网（服务端）模式下导出");
      }
      if (body.quality !== undefined && body.quality !== null) {
        const rawQuality = body.quality;
        if (typeof rawQuality !== "number" || !Number.isInteger(rawQuality)
            || rawQuality < 1 || rawQuality > 100) {
          return p2Bad("quality 必须是 1..=100 的整数（仅 format=jpeg 时生效），得到 "
                       + JSON.stringify(rawQuality));
        }
        return p2ToolFailure(501, "not_implemented_locally",
          "quality 只对 JPEG 生效，本地 export_png 只有 PNG 编码器 ⇒ 本地不支持"
          + "（不会静默忽略）；请去掉 quality，或在联网（服务端）模式下导出");
      }
      if (body.layer_id !== undefined && body.layer_id !== null) {
        return p2Bad("本地内核的 render_region_png 没有图层参数 ⇒ 按层导出本地暂不支持（请先用 get_state 确认要导出的层）");
      }
      const rows = await atomsOf(handle, doc);
      const { w: cw, h: ch } = p2cDocSize(rows);
      let rx = 0, ry = 0, rw = cw, rh = ch;
      if (body.region && typeof body.region === "object" && !Array.isArray(body.region)) {
        rx = Math.max(0, Math.floor(Number(body.region.x) || 0));
        ry = Math.max(0, Math.floor(Number(body.region.y) || 0));
        rw = Math.max(1, Math.min(cw - rx, Math.floor(Number(body.region.w) || cw)));
        rh = Math.max(1, Math.min(ch - ry, Math.floor(Number(body.region.h) || ch)));
      }
      if (exDeterministic) {
        const wantW = body.width === undefined || body.width === null ? null : Number(body.width);
        const wantH = body.height === undefined || body.height === null ? null : Number(body.height);
        const wantEdge = body.max_edge === undefined || body.max_edge === null ? null : Number(body.max_edge);
        const scalesW = wantW !== null && wantW !== rw;
        const scalesH = wantH !== null && wantH !== rh;
        const scalesEdge = wantEdge !== null && wantEdge < Math.max(rw, rh);
        if (scalesW || scalesH || scalesEdge) {
          return p2Bad("deterministic 模式不做缩放：源 " + rw + "×" + rh
            + "，请求会改变尺寸 ⇒ 请去掉 width/height/max_edge（缩放是逐行浮点重采样，是最可能的非确定源）");
        }
      }
      try {
        const step = 1 << exLod;
        let outW = rw, outH = rh;
        let png;
        let lodRgba = null;
        if (step === 1) {
          png = (await p2cRenderPng(rx, ry, rw, rh)).png;
        } else {
          const { rgba, w: sw, h: sh } = await p2cRenderRgba(rx, ry, rw, rh);
          outW = Math.ceil(sw / step);
          outH = Math.ceil(sh / step);
          const picked = new Uint8Array(outW * outH * 4);
          for (let y = 0; y < outH; y += 1) {
            const sy = Math.min(sh - 1, y * step);
            for (let x = 0; x < outW; x += 1) {
              const sx = Math.min(sw - 1, x * step);
              const from = (sy * sw + sx) * 4;
              const to = (y * outW + x) * 4;
              picked[to] = rgba[from];
              picked[to + 1] = rgba[from + 1];
              picked[to + 2] = rgba[from + 2];
              picked[to + 3] = rgba[from + 3];
            }
          }
          png = await encodePngRgba(outW, outH, picked);
          lodRgba = { data: picked, w: outW, h: outH };
        }
        let url = null;
        try {
          if (typeof URL !== "undefined" && typeof URL.createObjectURL === "function") {
            url = URL.createObjectURL(new Blob([png], { type: "image/png" }));
          }
        } catch (e) { url = null; }
        const receipt = { ok: true, server: false, width: outW, height: outH, bytes: png.length,
                          lod: exLod,
                          mime_type: "image/png", url, archive_base64: p2cB64(png),
                          note: "本地无文件系统 ⇒ 不落盘；url 可直接打开/下载，archive_base64 与服务端同名字段" };
        if (exWantsImage) {
          const cap = exMaxPx === null ? 512 : exMaxPx;
          if (outW <= cap && outH <= cap) {
            receipt.image = { mime_type: "image/png", data: p2cB64(png),
                              width: outW, height: outH };
          } else {
            try {
              const src = lodRgba || await (async () => {
                const { rgba, w, h } = await p2cRenderRgba(rx, ry, rw, rh);
                return { data: rgba, w, h };
              })();
              const ratio = cap / Math.max(src.w, src.h);
              const imageW = Math.max(1, Math.round(src.w * ratio));
              const imageH = Math.max(1, Math.round(src.h * ratio));
              let small;
              if (exDeterministic) {
                small = new Uint8Array(imageW * imageH * 4);
                for (let y = 0; y < imageH; y += 1) {
                  const sy = Math.min(src.h - 1, Math.floor(y * src.h / imageH));
                  for (let x = 0; x < imageW; x += 1) {
                    const sx = Math.min(src.w - 1, Math.floor(x * src.w / imageW));
                    const from = (sy * src.w + sx) * 4;
                    const to = (y * imageW + x) * 4;
                    small[to] = src.data[from];
                    small[to + 1] = src.data[from + 1];
                    small[to + 2] = src.data[from + 2];
                    small[to + 3] = src.data[from + 3];
                  }
                }
              } else {
                small = p2cResampleBilinear(src.data, src.w, src.h, imageW, imageH);
              }
              if (!small) throw new Error("缩放失败");
              const capped = await encodePngRgba(imageW, imageH, small);
              receipt.image = { mime_type: "image/png", data: p2cB64(capped),
                                width: imageW, height: imageH };
              receipt.scaled_from = [src.w, src.h];
              receipt.scaled_note = "导出图 " + src.w + "×" + src.h + " 超过 max_px=" + cap
                + "，内嵌图已自动缩小到 " + imageW + "×" + imageH
                + "（" + (exDeterministic ? "最近邻" : "双线性") + "）"
                + "；落盘文件仍是原尺寸（本地无文件系统 ⇒ archive_base64／url 不受影响 ✓）";
            } catch (e) {
              receipt.image_omitted = true;
              receipt.image_omitted_reason = "内嵌图的缩放或编码失败，未内嵌 base64；"
                + "导出内容不受影响（" + String((e && e.message) || e) + "）";
            }
          }
        }
        return json(receipt);
      } catch (err) { return p2cKernel501(err); }
    }

    if (path === "/api/tools/export_project") {
      const rows = await atomsOf(handle, doc);
      const atoms = rows.map((r) => r.atom);
      const { w, h, color_space } = p2cDocSize(rows);
      const refs = p2BlobRefsOfAtoms(atoms);
      const { getBlob } = await import("./store.js");
      const blobs = {};
      let embeddedBytes = 0;
      const skipped = [];
      const CAP = 64 * 1024 * 1024;
      for (const hash of refs) {
        const bytes = await getBlob(handle, hash);
        if (!bytes) { skipped.push({ hash, reason: "本地 blob 库里没有" }); continue; }
        const len = bytes.length || 0;
        if (embeddedBytes + len > CAP) { skipped.push({ hash, reason: "超过 64MB 嵌入上限" }); continue; }
        blobs[hash] = p2cB64(bytes);
        embeddedBytes += len;
      }
      const project = { format: "yanshi-project", version: 1, doc_id: doc,
                        exported_at: Date.now(), server: false,
                        meta: { width: w, height: h, color_space, head_seq: rows.length ? rows[rows.length - 1].seq : 0 },
                        atoms, blobs,
                        skipped_blobs: skipped };
      const text = JSON.stringify(project);
      let url = null;
      try {
        if (typeof URL !== "undefined" && typeof URL.createObjectURL === "function") {
          url = URL.createObjectURL(new Blob([text], { type: "application/json" }));
        }
      } catch (e) { url = null; }
      return json({ ok: true, server: false, doc_id: doc, url,
                    atoms: atoms.length, blobs_embedded: Object.keys(blobs).length,
                    blobs_skipped: skipped.length, bytes: new TextEncoder().encode(text).length,
                    filename: doc + ".yanshi",
                    note: "JSON 工程包（meta＋原子日志＋引用的 blob）；用 import_project 可导回" });
    }

    if (path === "/api/tools/import_project") {
      const project = body.project && typeof body.project === "object" ? body.project : body;
      const atoms = project.atoms;
      if (!Array.isArray(atoms)) return p2Bad("工程包需要 atoms 数组（{format, atoms, blobs?} 或直接 {atoms}）");
      const seen = new Set((await atomsOf(handle, doc)).map((r) => r.atom && r.atom.id));
      const { putBlob } = await import("./store.js");
      let restoredBlobs = 0;
      if (project.blobs && typeof project.blobs === "object") {
        for (const hash of Object.keys(project.blobs)) {
          const b64 = project.blobs[hash];
          if (typeof b64 !== "string") continue;
          let bytes;
          if (typeof Buffer !== "undefined" && Buffer.from) {
            bytes = Array.from(Buffer.from(b64, "base64"));
          } else {
            const bin = atob(b64);
            bytes = new Array(bin.length);
            for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
          }
          await putBlob(handle, hash, bytes);
          restoredBlobs += 1;
        }
      }
      const seqs = [];
      let skipped = 0;
      for (const a of atoms) {
        if (!a || typeof a !== "object" || typeof a.kind !== "string" || !a.payload || typeof a.payload !== "object") {
          skipped += 1;
          continue;
        }
        if (p2cKnownKinds.indexOf(a.kind) < 0) { skipped += 1; continue; }
        let id = typeof a.id === "string" && a.id ? a.id : null;
        if (!id || seen.has(id)) id = "01IMP" + String(Date.now()).padStart(13, "0") + String(seqs.length).padStart(4, "0");
        seen.add(id);
        const seq = await putAtom(handle, doc, {
          actor: typeof a.actor === "string" ? a.actor : "human:web",
          id, kind: a.kind, payload: a.payload,
          schema_version: 1, seq: 0,
          session: typeof a.session === "string" ? a.session : "session:web",
          timestamp: Number(a.timestamp) || Date.now(),
        });
        seqs.push(seq);
      }
      return json({ ok: true, server: false, doc_id: doc, imported: seqs.length,
                    skipped, blobs_restored: restoredBlobs,
                    note: "原子已按包内顺序写入（seq 重排）；未知 kind 的条目被跳过（如实报告）" });
    }

    if (path === "/api/tools/import_psd") {
      const specBad = p2ValidateArgsFor("import_psd", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const rawHash = body.blob_hash; // **∴ 类型与必填由入口校验保证 ✗**（**照服务端 `validate_args` 先跑 ✓**）
      if (typeof rawHash !== "string") {
        return p2ToolFailure(400, "invalid_argument", "缺少必填参数 blob_hash");
      }
      const idx = rawHash.lastIndexOf("sha256:");
      let candidate = idx >= 0 ? "sha256:" + rawHash.slice(idx + 7) : rawHash;
      candidate = candidate.split(/[?#&/]/)[0].slice(0, 71);
      if (!(candidate.length === 71 && candidate.startsWith("sha256:")
            && /^[0-9a-f]{64}$/.test(candidate.slice(7)))) {
        return p2ToolFailure(400, "invalid_argument", "blob_hash 不是合法哈希");
      }
      const { getBlob, putBlob } = await import("./store.js");
      const psdBytes = await getBlob(handle, candidate);
      if (!psdBytes) {
        return p2ToolFailure(404, "reference_not_found", "blob " + candidate + " 不存在",
                             { blob: candidate });
      }
      const view = psdBytes instanceof Uint8Array ? psdBytes
        : new Uint8Array(psdBytes && psdBytes.length ? psdBytes : []);
      const decoded = p2DecodePsd(view);
      if (decoded.detail !== undefined) {
        return p2ToolFailure(400, "invalid_argument", "PSD 解析失败：" + decoded.detail);
      }
      const { rgba, width, height } = decoded;
      let blobHash = null;
      try {
        blobHash = await p2cPutCompositeBlob(rgba);
      } catch (err) { return p2cKernel501(err); }
      if (!blobHash) {
        return json({ ok: false, error: "kernel_unavailable", endpoint: path,
                      reason: "内核 blob_put 未返回哈希 ⇒ 本地不猜 ✗", server: false }, 501);
      }
      await putBlob(handle, blobHash, rgba);
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layerId = typeof body.layer_id === "string" ? body.layer_id : null;
      if (layerId === null) {
        return p2ToolFailure(400, "invalid_argument", "缺少必填参数 layer_id", null);
      }
      const objectId = typeof body.object_id === "string" && body.object_id
        ? body.object_id : p2cNewObjectId();
      const guard = p2RefGuard(rows, p2PresetLayers(rows, neutral), neutral, "import_image",
                               { object_id: objectId, layer_id: layerId });
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const atom = p2Envelope("import_image", {
        object_id: objectId,
        layer_id: layerId,
        type: "raster_patch",
        bitmap: { blob_hash: blobHash, mime_type: "image/x-yanshi-raw", size: rgba.length },
        region: { x: 0, y: 0, w: width, h: height },
        width, height,
        refs: { blobs: [blobHash] },
      });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, seq, head: seq, atom_id: atom.id, object_id: objectId,
                    layer_id: layerId, blob_hash: blobHash, blob_decodable: true,
                    source: { format: "psd", width, height,
                              note: "只导入了合成图；图层结构与蒙版没有导入（只读）" },
                    server: false,
                    note: "已在本地原子日志写入 import_image（合成图先落 blob 再引原子 ⇒ 撤销可复原 ✓）" });
    }

    if (path === "/api/tools/import_asset") {
      const kind = body.kind;
      if (typeof kind !== "string" || !kind) return p2Bad("kind 必填（字符串）");
      const name = body.name;
      if (typeof name !== "string" || !name) return p2Bad("name 必填（字符串）");
      if (kind !== "texture") {
        return json({ ok: false, error: "not_implemented_locally", endpoint: "/api/tools/import_asset",
                      reason: "import_asset{kind:" + kind + "}：本地该类资产是随包静态资源，没有可写的资产缓存；" +
                              "目前仅支持 kind:texture（存进本地 blob 库）",
                      server: false }, 501);
      }
      let bytes, source;
      if (typeof body.data_base64 === "string" && body.data_base64.length) {
        try {
          if (typeof Buffer !== "undefined" && Buffer.from) {
            bytes = new Uint8Array(Buffer.from(body.data_base64, "base64"));
          } else {
            const bin = atob(body.data_base64);
            bytes = new Uint8Array(bin.length);
            for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
          }
        } catch (err) {
          return json({ ok: false, error: "invalid_base64", server: false,
                        reason: "data_base64 无法解码 ⇒ " + String((err && err.message) || err) }, 400);
        }
        if (!bytes.length) {
          return json({ ok: false, error: "empty_upload", server: false,
                        reason: "data_base64 解出 0 字节" }, 400);
        }
        source = "upload";
      } else {
        try {
          const res = await fetch("/textures/" + encodeURIComponent(name), { cache: "no-store" });
          if (!res.ok) {
            return json({ ok: false, error: "asset_not_found", server: false,
                          reason: name + " ⇒ HTTP " + res.status + "（且未提供 data_base64）" }, 404);
          }
          bytes = new Uint8Array(await res.arrayBuffer());
        } catch (err) {
          return json({ ok: false, error: "asset_not_found", server: false,
                        reason: name + " ⇒ " + String((err && err.message) || err) }, 404);
        }
        source = "bundled";
      }
      try {
        const { entry } = await p2cKernelFor();
        const raw = String(await withKernel(doc, () => entry.k.blob_put(bytes)) || "");
        let blobHash = raw;
        try { const o = JSON.parse(raw); if (o && o.blob_hash) blobHash = String(o.blob_hash); } catch (e) {}
        const { putBlob } = await import("./store.js");
        await putBlob(handle, blobHash, bytes);
        return json({ ok: true, server: false, kind, name, source, blob_hash: blobHash, size: bytes.length,
                      note: source === "upload"
                        ? "已存进本地 blob 库的是你上传的字节（与前端与服务端口径一致）；texture_background 可直接用该 blob"
                        : "未提供 data_base64 ⇒ 存的是随包同名纹理" });
      } catch (err) { return p2cKernel501(err); }
    }
    if (path === "/api/tools/new_document") {
      const docId = (typeof body.doc_id === "string" && body.doc_id) ? body.doc_id : doc;
      if (!docId) return p2Bad("doc_id 必填（字符串；或走 ?doc=）");
      const rows = await atomsOf(handle, docId);
      if (rows.some((r) => r.atom && r.atom.kind === "create_document")) {
        return p2Bad("文档 " + docId + " 已有 create_document 原子 ⇒ 不再重复创建");
      }
      const width = body.width !== undefined ? Math.floor(Number(body.width)) : 1024;
      const height = body.height !== undefined ? Math.floor(Number(body.height)) : 1024;
      if (!Number.isFinite(width) || width <= 0 || !Number.isFinite(height) || height <= 0) {
        return p2Bad("width/height 必须是正整数");
      }
      let background = { a: 255, b: 255, g: 255, r: 255 };
      if (body.background && typeof body.background === "object") background = body.background;
      const seq = await putAtom(handle, docId, p2Envelope("create_document", {
        background, color_space: "srgb", doc_id: docId, height, width,
      }));
      return json({ ok: true, server: false, doc_id: docId, seq, width, height,
                    note: "已写入 create_document 原子" });
    }

    if (path === "/api/tools/delete_document") {
      const documentId = body.document_id || body.doc_id || doc;
      if (typeof documentId !== "string" || !documentId) return p2Bad("document_id 必填（字符串）");
      const rows = await atomsOf(handle, documentId);
      if (!rows.length) {
        const meta = await wrap(tx(handle, "docs", "readonly").get(documentId));
        if (!meta) return p2Missing("文档 " + documentId + " 不存在");
      }
      const { tx: txFn, wrap: wrapFn } = await import("./store.js");
      const delStore = async (store, keyFn) => {
        const all = await wrapFn(txFn(handle, store, "readonly").getAll());
        let n = 0;
        for (const r of all || []) {
          if (keyFn(r)) { await wrapFn(txFn(handle, store, "readwrite").delete(r.id ?? r.doc)); n += 1; }
        }
        return n;
      };
      const atomsDeleted = await delStore("atoms", (r) => r.doc === documentId);
      const docsDeleted = await delStore("docs", (r) => r.doc === documentId);
      kernels.delete(documentId);
      return json({ ok: true, server: false, document_id: documentId,
                    atoms_deleted: atomsDeleted, docs_deleted: docsDeleted,
                    note: "原子与文档元数据已删；blob 留给 collect_garbage 回收" });
    }

    if (path === "/api/tools/list_documents") {
      const { tx: txFn, wrap: wrapFn } = await import("./store.js");
      const metas = await wrapFn(txFn(handle, "docs", "readonly").getAll());
      const documents = [];
      for (const m of metas || []) {
        const docId = m.doc;
        const rows = await atomsOf(handle, docId);
        const { w, h } = p2cDocSize(rows);
        const st = p2cState(rows);
        documents.push({ doc_id: docId, width: w, height: h,
                         layers: st.layers.length, objects: st.objects.length,
                         head_seq: m.seq ?? 0 });
      }
      return json({ ok: true, server: false, documents, count: documents.length });
    }

    if (path === "/api/tools/declare_head") {
      let args;
      try {
        args = p2PresetSchemaCheck("declare_head", [
          { name: "base_type", kind: "string", required: true },
          { name: "base_id", kind: "string", required: true },
          { name: "reason", kind: "string", required: false },
        ], body);
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
      const baseType = args.base_type;
      const baseId = args.base_id;
      if (["atom", "declare_head", "checkpoint"].indexOf(baseType) < 0) {
        return p2Bad("base_type 必须是 atom 或 checkpoint，得到 " + baseType);
      }
      const rows = await atomsOf(handle, doc);
      if (baseType === "checkpoint") {
        if (!p2FindCheckpointAtom(rows, baseId)) return p2Missing("检查点 " + baseId + " 不存在");
      } else if (!rows.some((r) => r.atom && r.atom.id === baseId)) {
        return p2Missing("declare_head 的 base 原子 " + baseId + " 不在日志中");
      }
      const payload = { base: { type: baseType, id: baseId } };
      if (typeof args.reason === "string") payload.reason = args.reason;
      const atom = p2Envelope("declare_head", payload);
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, head: seq, dirty_kind: "full", server: false,
                    note: "已写入 declare_head 原子；求值起点跳变由内核折叠层处理" });
    }

    if (path === "/api/tools/get_state") {
      const rows = await atomsOf(handle, doc);
      const st = p2cState(rows); // 内部按 `state@seq` 取窗口 ✓（跳变后旧段不在状态里 ✓）
      const includeObjects = body.include_objects === true;
      const includeHidden = body.include_hidden === true;
      const layers = st.layers.filter((l) => includeHidden || l.visible !== false);
      const out = { ok: true, server: false, doc_id: doc,
                    head_seq: rows.length ? rows[rows.length - 1].seq : 0,
                    width: st.width, height: st.height, color_space: st.color_space,
                    layers, checkpoints: st.checkpoints,
                    derived_from: "atoms" };
      if (includeObjects) {
        out.objects = p2ObjectSummaries(rows, { includeHidden });
      }
      return json(out);
    }

    if (path === "/api/tools/describe_canvas") {
      const specBad = p2ValidateArgsFor("describe_canvas", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const rows = await atomsOf(handle, doc);
      const st = p2cState(rows);
      const fold = p2DescribeRegions(rows);
      const cmpId = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
      const masks = [...fold.masks.keys()].sort(cmpId).map((id) => {
        const m = fold.masks.get(id);
        return { mask_id: id, mode: m.mode, feather: m.feather, shape: m.shape };
      });
      const selections = [...fold.selections.keys()].sort(cmpId)
        .filter((id) => !fold.selections.get(id).deleted)
        .map((id) => {
          const s = fold.selections.get(id);
          return { selection_id: id, mode: s.mode, feather: s.feather,
                   invert: s.invert, shape: s.shape };
        });
      const countInLayer = (layerId) => {
        let n = 0;
        for (const o of fold.objects.values()) if (!o.dead && o.layer_id === layerId) n++;
        return n;
      };
      let aliveObjects = 0;
      for (const o of fold.objects.values()) if (!o.dead) aliveObjects++;
      const layers = st.layers.map((l) => ({
        layer_id: l.layer_id, name: l.name, type: l.type, kind: l.type,
        visible: l.visible, opacity: l.opacity, blend_mode: l.blend_mode,
        locked: l.locked, mask_id: l.mask_id ?? null, objects: countInLayer(l.layer_id),
      }));
      return json({ ok: true, width: st.width, height: st.height, layers,
                    selections, masks,
                    estimated_memory_bytes: aliveObjects * 180,
                    server_rss_mb: null, bytes_per_atom_avg: 0,
                    counts: { layers: layers.length, selections: selections.length,
                              masks: masks.length, atoms: rows.length },
                    server: false });
    }

    if (path === "/api/tools/get_resolved_state") {
      for (const key of Object.keys(body)) {
        if (P2_FRAMEWORK_PARAMS.includes(key) || key === "object_id") continue;
        return p2Bad("get_resolved_state 不接受参数 " + key + "（拼写错误？）；可用参数：object_id" +
          "；框架级参数：" + P2_FRAMEWORK_PARAMS.join(", "));
      }
      const objectId = body.object_id;
      if (objectId === undefined) return p2Bad("缺少必填参数 object_id");
      if (typeof objectId !== "string") {
        return p2Bad("参数 object_id 类型应为 string，实际为 " + p2JsonTypeName(objectId));
      }
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      const view = p2ObjectView(rows, objectId);
      if (!view.found || neutral.has(view.__create_id)) {
        return p2Missing("对象 " + objectId + " 不存在");
      }
      const data = p2EffectiveData(view);
      const masterRef = (data.master_ref && typeof data.master_ref === "object" &&
        !Array.isArray(data.master_ref)) ? data.master_ref : null;
      const masterId = masterRef && typeof masterRef.object_id === "string"
        ? masterRef.object_id : null;
      const localTransform = masterRef && masterRef.local_transform !== undefined
        ? masterRef.local_transform : null;
      const bbox = p2ObjectBBox(rows, view, layers, neutral);
      return json({ ok: true, server: false, object_id: objectId,
                    type: P2_SERVER_TYPE_NAME[view.type] || String(view.type || "").toLowerCase(),
                    is_instance: view.type === "instance",
                    master_id: masterId,
                    local_transform: localTransform,
                    bbox: bbox ? [bbox.x, bbox.y, bbox.w, bbox.h] : null });
    }

    if (path === "/api/tools/get_render_status") {
      const atomId = body.atom_id;
      if (typeof atomId !== "string" || !atomId) return p2Bad("atom_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const target = rows.find((r) => r.atom && r.atom.id === atomId);
      if (!target) return p2Missing("原子 " + atomId + " 不在日志里");
      const { tx: txFn, wrap: wrapFn } = await import("./store.js");
      const meta = await wrapFn(txFn(handle, "docs", "readonly").get(doc));
      const headSeq = meta ? (meta.seq ?? 0) : 0;
      const snapSeq = meta && meta.snapshot ? (meta.seq ?? 0) : 0;
      const rendered = snapSeq >= target.seq;
      return json({ ok: true, server: false, atom_id: atomId,
                    rendered, head_seq: headSeq, rendered_seq: rendered ? snapSeq : 0,
                    atom_seq: target.seq, thumbnail_current: rendered,
                    note: "本地渲染是按需的；rendered 指已有覆盖该原子的快照" });
    }

    if (path === "/api/tools/set_reference") {
      const blobHash = body.blob_hash;
      if (typeof blobHash !== "string" || !blobHash) return p2Bad("blob_hash 必填（字符串）");
      const { getBlob, tx: txFn, wrap: wrapFn } = await import("./store.js");
      const blob = await getBlob(handle, blobHash);
      if (!blob) return p2Missing("blob " + blobHash + " 不在本地 blob 库里");
      const opacity = body.opacity !== undefined ? Number(body.opacity) : 0.5;
      const position = body.position !== undefined ? body.position : null;
      const put = async (key, value) => {
        await wrapFn(txFn(handle, "prefs", "readwrite").put({ key, value }));
      };
      await put("reference.blob_hash", blobHash);
      await put("reference.opacity", Math.min(1, Math.max(0, opacity)));
      await put("reference.position", position);
      return json({ ok: true, server: false,
                    reference: { blob_hash: blobHash, opacity: Math.min(1, Math.max(0, opacity)), position },
                    note: "参考图只记在偏好里 ⇒ 文档未被改动（查看器据此叠一层半透明图）" });
    }

    if (path === "/api/tools/clear_reference") {
      const { tx: txFn, wrap: wrapFn } = await import("./store.js");
      for (const key of ["reference.blob_hash", "reference.opacity", "reference.position"]) {
        try { await wrapFn(txFn(handle, "prefs", "readwrite").delete(key)); } catch (e) {}
      }
      return json({ ok: true, server: false, cleared: true });
    }
    if (path === "/api/tools/collect_diagnostics") {
      const rows = await atomsOf(handle, doc);
      const byKind = {};
      for (const r of rows) {
        const k = (r.atom && r.atom.kind) || "unknown";
        byKind[k] = (byKind[k] || 0) + 1;
      }
      const st = p2cState(rows);
      const backend = await detectBackend();
      return json({ ok: true, server: false, doc_id: doc,
                    head_seq: rows.length ? rows[rows.length - 1].seq : 0,
                    atom_count: rows.length, atoms_by_kind: byKind,
                    layers: st.layers.length, objects: st.objects.length,
                    width: st.width, height: st.height,
                    render_backend: backend,
                    timestamp: Date.now(),
                    derived_from: "atoms" });
    }

    if (path === "/api/tools/collect_garbage") {
      const confirm = body.confirm === true;
      let ttlSeconds = null;
      if (body.ttl_seconds !== undefined && body.ttl_seconds !== null) {
        const n = Number(body.ttl_seconds);
        if (!Number.isInteger(n) || n < 0) return p2Bad("ttl_seconds 必须是非负整数");
        ttlSeconds = n;
      }
      const scan = await p2ScanOrphanBlobs(handle);
      const now = Date.now();
      let expired = scan.orphans;
      let keptFresh = [];
      let ageUnknown = 0;
      if (ttlSeconds !== null) {
        expired = [];
        for (const orphan of scan.orphans) {
          if (typeof orphan.at !== "number") { ageUnknown += 1; expired.push(orphan); }
          else if (now - orphan.at >= ttlSeconds * 1000) expired.push(orphan);
          else keptFresh.push(orphan);
        }
      }
      let reclaimed = 0, reclaimedBytes = 0;
      if (confirm) {
        const done = await p2DeleteOrphanBlobs(handle, expired);
        reclaimed = done.removed; reclaimedBytes = done.freed;
      }
      return json({ ok: true, server: false, doc_id: doc,
                    scanned: scan.blobs.length, referenced: scan.refs.size,
                    orphans: scan.orphans.map((o) => o.hash), orphan_count: scan.orphans.length,
                    orphan_bytes: scan.orphanBytes, dry_run: !confirm,
                    ttl_seconds: ttlSeconds,
                    expired_count: expired.length,
                    kept_fresh_count: keptFresh.length,
                    age_unknown_count: ageUnknown,
                    reclaimed_blobs: reclaimed, reclaimed_bytes: reclaimedBytes,
                    note: confirm
                      ? (ttlSeconds === null
                        ? "已删除无引用 blob（未给 ttl_seconds ⇒ 不按年龄过滤）"
                        : "已删除无引用且年龄 ≥ " + ttlSeconds + " 秒的 blob")
                      : "试运行：加 confirm:true 才真删" });
    }

    if (path === "/api/tools/blob_gc") {
      const dryRun = body.dry_run === undefined ? true : body.dry_run;
      if (typeof dryRun !== "boolean") return p2Bad("dry_run 必须是布尔值");
      const confirm = body.confirm === true;
      const demote = body.demote === true;
      const rawTtl = body.ttl_days;
      let ttlDays = 7;
      if (rawTtl !== undefined && rawTtl !== null) {
        const n = Number(rawTtl);
        if (!Number.isInteger(n) || n < 0) return p2Bad("ttl_days 必须是非负整数");
        ttlDays = n;
      }
      const scan = await p2ScanOrphanBlobs(handle);
      const now = Date.now();
      const ttlMs = ttlDays * 86_400_000;
      const collectible = [];
      let collectibleBytes = 0;
      for (const orphan of scan.orphans) {
        const ageMs = typeof orphan.at === "number" ? (now - orphan.at) : Infinity;
        if (ttlDays === 0 || ageMs >= ttlMs) {
          collectible.push(orphan);
          collectibleBytes += orphan.size;
        }
      }
      if (!dryRun) {
        if (!confirm) {
          return p2Bad("回收是不可逆的：需要 dry_run: false 与 confirm: true 同时给");
        }
        if (demote) {
          return p2ToolFailure(501, "not_implemented_locally",
            "本地无冷存储分层 ⇒ 降冷不可用；这一步没有执行（回收也没有执行）");
        }
      }
      let removed = 0, freedBytes = 0;
      if (!dryRun) {
        const done = await p2DeleteOrphanBlobs(handle, collectible);
        removed = done.removed; freedBytes = done.freed;
      }
      return json({ ok: true, server: false, doc_id: doc,
                    dry_run: dryRun, ttl_days: ttlDays, ttl_applied: true,
                    documents_considered: scan.documentsConsidered,
                    active: { blobs: scan.activeCount, bytes: scan.activeBytes },
                    history: { blobs: 0, bytes: 0 },
                    orphan: { blobs: scan.orphans.length, bytes: scan.orphanBytes },
                    collectible: { blobs: collectible.length, bytes: collectibleBytes },
                    cold: { blobs: 0, bytes: 0 },
                    blobs: scan.blobs.length, bytes: scan.totalBytes,
                    referenced: scan.refs.size,
                    unreferenced: scan.orphans.length, unreferenced_bytes: scan.orphanBytes,
                    removed, freed_bytes: freedBytes,
                    derived_from: "all_docs_atoms",
                    note: dryRun
                      ? "试运行：已扫描全部文档并按 TTL 计算可回收条目（加 dry_run:false 与 confirm:true 才真删）"
                      : "已删除全部文档均无引用且超过 TTL 的 blob；本地无冷存储分层 ⇒ 降冷不可用" });
    }

    if (path === "/api/tools/get_inflight") {
      const wanted = typeof body.doc_id === "string" && body.doc_id ? body.doc_id : doc;
      return json({ ok: true, server: false, doc_id: wanted, inflight: [], count: 0,
                    note: "本地无后台任务注册表（渲染/导出都是同步完成的）" });
    }

    if (path === "/api/tools/get_job") {
      const jobId = body.job_id;
      if (typeof jobId !== "string" || !jobId) return p2Bad("job_id 必填（字符串）");
      return json({ ok: false, error: "job_not_found", server: false,
                    reason: "任务 " + jobId + " 不存在（本地无任务注册表）" }, 404);
    }

    if (path === "/api/tools/cancel_job") {
      const jobId = body.job_id;
      if (typeof jobId !== "string" || !jobId) return p2Bad("job_id 必填（字符串）");
      return json({ ok: false, error: "job_not_found", server: false,
                    reason: "任务 " + jobId + " 不存在（本地无任务注册表，无可取消）" }, 404);
    }

    if (path === "/api/tools/cancel_operation") {
      const opId = body.operation_id || body.op_id;
      if (typeof opId !== "string" || !opId) return p2Bad("operation_id 必填（字符串）");
      return json({ ok: true, server: false, operation_id: opId, cancelled: false,
                    note: "本地没有在飞的操作，无可取消" });
    }

    if (path === "/api/tools/find_atom") {
      const sinceArg = p2Count(body.since_seq, "since_seq");
      if (sinceArg.error) return sinceArg.error;
      const limitArg = p2Count(body.limit, "limit");
      if (limitArg.error) return limitArg.error;
      const since = sinceArg.value !== undefined ? sinceArg.value : 0;
      const requestedLimit = limitArg.value !== undefined ? limitArg.value : 200;
      const limit = Math.min(2000, requestedLimit);
      const kindF = typeof body.kind === "string" ? body.kind : null;
      const actorF = typeof body.actor === "string" ? body.actor : null;
      const objectF = typeof body.object_id === "string" ? body.object_id : null;
      const layerF = typeof body.layer_id === "string" ? body.layer_id : null;
      const rows = await atomsOf(handle, doc);
      const atomLayer = (a) => {
        const pl = a.payload || {};
        return pl.layer_id || (pl.data && pl.data.layer_id) || null;
      };
      const atomObject = (a) => {
        const pl = a.payload || {};
        return pl.object_id || (pl.data && pl.data.object_id) || null;
      };
      const matched = rows.filter((r) => {
        const a = r.atom || {};
        if (r.seq <= since) return false;
        if (kindF && a.kind !== kindF) return false;
        if (actorF && a.actor !== actorF) return false;
        if (objectF && atomObject(a) !== objectF) return false;
        if (layerF && atomLayer(a) !== layerF) return false;
        return true;
      });
      const atoms = matched.slice(0, limit).map((r) => ({
        atom_id: r.atom.id, seq: r.seq, kind: r.atom.kind,
        actor: r.atom.actor, timestamp: r.atom.timestamp,
        object_id: atomObject(r.atom), layer_id: atomLayer(r.atom),
      }));
      return json({ ok: true, server: false, atoms, returned: atoms.length,
                    total_matched: matched.length, truncated: matched.length > limit,
                    limit, limit_requested: requestedLimit,
                    limit_clamped: requestedLimit > limit,
                    next_since: atoms.length ? atoms[atoms.length - 1].seq : null });
    }

    if (path === "/api/tools/get_atom") {
      const specBad = p2ValidateArgsFor("get_atom", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const atomId = body.atom_id;
      if (typeof atomId !== "string" || !atomId) return p2Bad("atom_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const found = rows.find((r) => r.atom && r.atom.id === atomId);
      if (!found) return p2Missing("原子 " + atomId + " 不在日志里");
      const a = found.atom;
      return json({ ok: true, server: false, atom_id: a.id, seq: found.seq, kind: a.kind,
                    actor: a.actor === undefined ? null : a.actor,
                    session: a.session === undefined ? null : a.session,
                    timestamp: a.timestamp === undefined ? null : a.timestamp,
                    message: a.message === undefined ? null : a.message,
                    label: a.label === undefined ? null : a.label,
                    changeset_id: a.changeset_id === undefined ? null : a.changeset_id,
                    parents: Array.isArray(a.parents) ? a.parents : [],
                    payload: a.payload === undefined ? null : a.payload });
    }

    if (path === "/api/tools/get_stroke_log") {
      const specBad = p2ValidateArgsFor("get_stroke_log", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const countOf = (key, fallback, max) => {
        const arg = p2Count(body[key], key);
        if (arg.error) return arg;
        const v = arg.value === undefined ? fallback : arg.value;
        return { value: max == null ? v : Math.min(v, max) };
      };
      const limitArg = countOf("limit", 50, 500);
      if (limitArg.error) return limitArg.error;
      const offsetArg = countOf("offset", 0);
      if (offsetArg.error) return offsetArg.error;
      const sinceArg = countOf("since_seq", 0);
      if (sinceArg.error) return sinceArg.error;
      const limit = limitArg.value, offset = offsetArg.value, since = sinceArg.value;
      const strOf = (key) => (typeof body[key] === "string" ? body[key] : null);
      const layerFilter = strOf("layer_id");
      const objectFilter = strOf("object_id");
      const groupFilter = strOf("group_id");
      const newestFirst = strOf("order") === "newest";
      const rows = await atomsOf(handle, doc);
      const lastAction = new Map();
      for (const r of rows) {
        const a = (r && r.atom) || {};
        if (a.kind !== "revert" && a.kind !== "reapply") continue;
        const target = a.payload && a.payload.target;
        if (typeof target === "string") {
          lastAction.set(target, { seq: Number(r.seq) || 0, revert: a.kind === "revert" });
        }
      }
      const reverted = new Set();
      for (const [id, act] of lastAction) if (act.revert) reverted.add(id);
      let revertedExcluded = 0;
      const all = [];
      for (const r of rows) {
        const a = (r && r.atom) || {};
        const seq = Number(r.seq) || 0;
        if (seq <= since) continue;
        const pl = a.payload || {};
        let source = null;
        const ps = pl.source;
        if (ps && typeof ps === "object" && !Array.isArray(ps)) {
          source = ps;
        } else {
          if (a.kind !== "draw_stroke" && a.kind !== "erase") continue;
          const data = pl.data;
          if (!(data && typeof data === "object" && !Array.isArray(data))) continue;
          source = {
            kind: "draw",
            points: Object.prototype.hasOwnProperty.call(data, "points") ? data.points : null,
            color: p2NormalizeColor(data.color),
            size: Object.prototype.hasOwnProperty.call(data, "size") ? data.size : null,
          };
        }
        const sourceKind = typeof source.kind === "string" ? source.kind : "";
        if (sourceKind !== "brush" && sourceKind !== "medium" && sourceKind !== "draw") continue;
        const layerId = p2PayloadTopStr(a, "layer_id");
        if (layerFilter !== null && layerId !== layerFilter) continue;
        if (objectFilter !== null && p2PayloadTopStr(a, "object_id") !== objectFilter) continue;
        if (groupFilter !== null && (a.group_id === undefined ? null : a.group_id) !== groupFilter) continue;
        if (reverted.has(a.id)) { revertedExcluded += 1; continue; }
        const points = Object.prototype.hasOwnProperty.call(source, "points") ? source.points : [];
        const pointList = Array.isArray(points) ? points : [];
        const coordinate = (item) => {
          if (item === undefined || item === null) return null;
          if (!Array.isArray(item)) return null;
          const num = (v) => (typeof v === "number" && Number.isFinite(v) ? v : null);
          return { x: num(item[0]), y: num(item[1]) };
        };
        const pressures = [];
        for (const item of pointList) {
          if (Array.isArray(item) && typeof item[2] === "number" && Number.isFinite(item[2])) {
            pressures.push(item[2]);
          }
        }
        const pressure = pressures.length === 0 ? null : {
          min: Math.min(...pressures), max: Math.max(...pressures),
          first: pressures[0], last: pressures[pressures.length - 1],
        };
        const opt = (obj, key) => (obj && Object.prototype.hasOwnProperty.call(obj, key)
                                    && obj[key] !== undefined ? obj[key] : null);
        all.push({
          seq,
          atom_id: a.id,
          kind: sourceKind,
          layer_id: layerId,
          object_id: p2PayloadTopStr(a, "object_id"),
          message: a.message === undefined ? null : a.message,
          brush: opt(source, "brush"),
          medium: opt(source, "medium"),
          size: opt(source, "size"),
          color: p2NormalizeColor(source.color),
          color_to: opt(source, "color_to"),
          hardness: opt(source, "hardness"),
          opacity: opt(source, "opacity"),
          smooth: opt(source, "smooth"),
          seed: opt(source, "seed"),
          points,
          points_count: pointList.length,
          bbox: Object.prototype.hasOwnProperty.call(pl, "region") ? pl.region : null,
          first_point: coordinate(pointList[0]),
          last_point: coordinate(pointList[pointList.length - 1]),
          pressure,
          timestamp: a.timestamp === undefined ? null : a.timestamp,
        });
      }
      if (newestFirst) all.reverse();
      const total = all.length;
      const page = all.slice(offset, offset + limit);
      const returned = page.length;
      return json({
        ok: true, server: false,
        entries: page,
        returned,
        total,
        reverted_excluded: revertedExcluded,
        offset,
        limit,
        next_offset: offset + returned < total ? offset + returned : null,
        truncated: offset + returned < total,
        note: "这是**原子日志**的视图 ✓ ⇒ 跟文档走（清 /tmp、换 session、重启都在 ✓）。"
          + "                 `bbox` 是原子里的 `region` ✓；逐点 `time_ms` **没有**保存在原子里 ✗"
          + " ⇒ 只有原子时间戳 ✓。                 已撤销的原子不列，`total` 只数 live 笔；"
          + "`reverted_excluded` 是被排除的已撤销笔数（`total + reverted_excluded` = 全部匹配数）✓。",
      });
    }

    if (path === "/api/tools/list_atoms") {
      const specBad = p2ValidateArgsFor("list_atoms", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const countOf = (key, fallback, max) => {
        const arg = p2Count(body[key], key);
        if (arg.error) return arg;
        const v = arg.value === undefined ? fallback : arg.value;
        return { value: max == null ? v : Math.min(v, max) };
      };
      const limitArg = countOf("limit", 20, 5000);
      if (limitArg.error) return limitArg.error;
      const offsetArg = countOf("offset", 0);
      if (offsetArg.error) return offsetArg.error;
      const sinceArg = countOf("since_seq", 0);
      if (sinceArg.error) return sinceArg.error;
      const thumbArg = countOf("thumb_size", 0);
      if (thumbArg.error) return thumbArg.error;
      const limit = limitArg.value, offset = offsetArg.value, since = sinceArg.value;
      const askedThumb = thumbArg.value;
      if (askedThumb > 4294967295) {
        return p2Bad("thumb_size 太大（" + askedThumb + "）⇒ 缩略图边长上限 4294967295（不许回绕成 0）");
      }
      const thumbSize = askedThumb;
      const wantThumb = body.want_thumb === undefined || body.want_thumb === null
        ? true : body.want_thumb === true;
      const includeNonStroke = body.include_non_stroke === true;
      const strOf = (key) => (typeof body[key] === "string" ? body[key] : null);
      const wantLabel = strOf("label");
      const wantLayer = strOf("layer_id");
      const wantGroup = strOf("group_id");
      const wantBrush = strOf("brush") === null ? null : strOf("brush").toLowerCase();
      let wantBbox = null;
      if (Array.isArray(body.bbox) && body.bbox.length === 4) {
        const nums = body.bbox.filter((v) => typeof v === "number" && Number.isFinite(v));
        if (nums.length === 4) wantBbox = nums;
      }
      const rows = await atomsOf(handle, doc);
      const reverted = new Set();
      for (const r of rows) {
        const a = (r && r.atom) || {};
        if (a.kind !== "revert") continue;
        const target = a.payload && a.payload.target;
        if (typeof target === "string") reverted.add(target);
      }
      let matched = 0;
      let hiddenNonStroke = 0;
      const hits = [];
      for (let i = rows.length - 1; i >= 0; i -= 1) {
        const r = rows[i];
        const a = (r && r.atom) || {};
        const seq = Number(r.seq) || 0;
        const pl = a.payload || {};
        if (seq <= since) continue;
        const groupId = a.group_id === undefined ? null : a.group_id;
        if (wantGroup !== null && groupId !== wantGroup) continue;
        const label = a.label === undefined ? null : a.label;
        if (wantLabel !== null && label !== wantLabel) continue;
        if (wantLayer !== null && p2PayloadStr(a, "layer_id") !== wantLayer) continue;
        if (reverted.has(a.id)) continue;
        if (wantBbox !== null) {
          const region = pl.region;
          const num = (key) => {
            const v = region && typeof region === "object" ? region[key] : undefined;
            return typeof v === "number" ? v : NaN;
          };
          const [rx, ry, rw, rh] = [num("x"), num("y"), num("w"), num("h")];
          if (!Number.isFinite(rx) || !Number.isFinite(ry)
              || !Number.isFinite(rw) || !Number.isFinite(rh)) continue;
          const apart = rx + rw < wantBbox[0] || wantBbox[0] + wantBbox[2] < rx
            || ry + rh < wantBbox[1] || wantBbox[1] + wantBbox[3] < ry;
          if (apart) continue;
        }
        if (wantBrush !== null) {
          const brush = (p2PayloadStr(a, "brush") || "").toLowerCase();
          if (!brush.includes(wantBrush)) continue;
        }
        if (!includeNonStroke && pl.source === undefined) {
          hiddenNonStroke += 1;
          continue;
        }
        matched += 1;
        if (matched <= offset) continue;
        if (hits.length > limit) continue;
        const storedOrigin = p2PayloadStr(a, "origin");
        hits.push({
          atom_id: a.id,
          seq,
          kind: a.kind,
          origin: storedOrigin !== null ? storedOrigin : p2AtomOriginOf(a.kind, pl),
          stored_origin: storedOrigin,
          label,
          group_id: groupId,
          layer_id: p2PayloadStr(a, "layer_id"),
          brush: p2PayloadStr(a, "brush"),
          timestamp: a.timestamp === undefined ? null : a.timestamp,
          region: Object.prototype.hasOwnProperty.call(pl, "region") ? pl.region : null,
        });
      }
      let thumbs = 0;
      const skipped = [];
      if (wantThumb) {
        for (const hit of hits) {
          const region = hit.region;
          const num = (key) => {
            const v = region && typeof region === "object" ? region[key] : undefined;
            return typeof v === "number" ? v : 0;
          };
          const rx = num("x"), ry = num("y"), rw = num("w"), rh = num("h");
          if (thumbs >= 20 || rw <= 0 || rh <= 0 || rw > 256 || rh > 256) {
            skipped.push(hit.atom_id);
            continue;
          }
          try {
            const rendered = await p2cRenderRgba(rx, ry, rw, rh);
            if (rendered && !rendered.error && rendered.w > 0 && rendered.h > 0) {
              let ew = rendered.w, eh = rendered.h, bytes = rendered.rgba;
              if (thumbSize > 0 && (ew > thumbSize || eh > thumbSize)) {
                const long = Math.max(ew, eh);
                const nw = Math.max(1, Math.floor(ew * thumbSize / long));
                const nh = Math.max(1, Math.floor(eh * thumbSize / long));
                const small = new Uint8Array(nw * nh * 4);
                for (let yy = 0; yy < nh; yy += 1) {
                  const sy = Math.min(eh - 1, Math.floor(yy * eh / nh));
                  for (let xx = 0; xx < nw; xx += 1) {
                    const sx = Math.min(ew - 1, Math.floor(xx * ew / nw));
                    const si = (sy * ew + sx) * 4;
                    const di = (yy * nw + xx) * 4;
                    small.set(bytes.subarray(si, si + 4), di);
                  }
                }
                ew = nw; eh = nh; bytes = small;
              }
              const png = await encodePngRgba(ew, eh, bytes);
              if (png) { hit.thumbnail = p2cB64(png); thumbs += 1; }
            }
          } catch (e) { /* 与服务端同义：渲染失败即跳过（不冒充缩略图）✓ */ }
        }
      }
      const hasMore = limit > 0 && hits.length > limit;
      hits.length = Math.min(hits.length, limit);
      return json({
        ok: true, server: false,
        atoms: hits,
        count: hits.length,
        total: matched,
        hidden_non_stroke: hiddenNonStroke,
        offset,
        truncated: hasMore,
        has_more: hasMore,
        limit,
        thumbnail_count: thumbs,
        thumbnail_skipped: skipped,
        note: "按 seq 倒序（新的在前）；用 `offset` 翻页，`truncated`/`has_more` 为真表示满页；"
          + "**`kind` 是存储形态**（笔触在库里也是 `import_image`）⇒ 判来源请看 `origin`"
          + "（drawn/imported/generated/system）",
      });
    }

    if (path === "/api/tools/get_ancestors") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const selfView = p2ObjectView(rows, objectId);
      if (!selfView.found || neutral.has(selfView.__create_id)) return p2Missing("对象 " + objectId + " 不存在");
      const chain = [];
      const visited = new Set();
      let cur = objectId;
      for (let i = 0; i < 64; i++) {
        const v = p2ObjectView(rows, cur);
        const master = v.found && v.master_ref && typeof v.master_ref.object_id === "string"
          ? v.master_ref.object_id : null;
        if (!master) break;
        if (visited.has(master)) { chain.push({ object_id: master, cycle: true }); break; }
        visited.add(master);
        chain.push({ object_id: master });
        cur = master;
      }
      return json({ ok: true, server: false, object_id: objectId, ancestors: chain,
                    count: chain.length, derived_from: "atoms" });
    }

    if (path === "/api/tools/get_descendants") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const selfView = p2ObjectView(rows, objectId);
      if (!selfView.found || neutral.has(selfView.__create_id)) return p2Missing("对象 " + objectId + " 不存在");
      const st = p2cState(rows);
      const views = new Map();
      for (const o of st.objects) {
        if (!views.has(o.object_id)) views.set(o.object_id, p2ObjectView(rows, o.object_id));
      }
      const masterOf = (id) => {
        const v = views.get(id);
        return v && v.found && !neutral.has(v.__create_id)
          && v.type === "instance" && v.master_ref && typeof v.master_ref.object_id === "string"
          ? v.master_ref.object_id : null;
      };
      const out = [];
      let frontier = [objectId];
      const visited = new Set([objectId]);
      for (let hop = 0; hop < 64 && frontier.length; hop++) {
        const next = [];
        for (const id of views.keys()) {
          if (visited.has(id)) continue;
          const m = masterOf(id);
          if (m !== null && frontier.includes(m)) {
            visited.add(id);
            out.push(id);
            next.push(id);
          }
        }
        frontier = next;
      }
      return json({ ok: true, server: false, object_id: objectId, descendants: out,
                    count: out.length, derived_from: "atoms" });
    }

    if (path === "/api/tools/get_diff") {
      const rows = await atomsOf(handle, doc);
      const head = rows.length ? rows[rows.length - 1].seq : 0;
      const fromArg = p2Count(body.from_seq, "from_seq");
      if (fromArg.error) return fromArg.error;
      const toArg = p2Count(body.to_seq, "to_seq");
      if (toArg.error) return toArg.error;
      const fromSeq = fromArg.value !== undefined ? fromArg.value : 0;
      const toSeq = toArg.value !== undefined ? toArg.value : head;
      if (!Number.isFinite(fromSeq) || !Number.isFinite(toSeq) || fromSeq > toSeq) {
        return p2Bad("from_seq/to_seq 非法（需要 0 ≤ from_seq ≤ to_seq）");
      }
      const inRange = rows.filter((r) => r.seq > fromSeq && r.seq <= toSeq);
      const byKind = {};
      const objects = new Set(), layers = new Set();
      for (const r of inRange) {
        const a = r.atom || {};
        byKind[a.kind] = (byKind[a.kind] || 0) + 1;
        const pl = a.payload || {};
        if (pl.object_id) objects.add(pl.object_id);
        if (pl.layer_id) layers.add(pl.layer_id);
      }
      const limitArg = p2Count(body.limit, "limit");
      if (limitArg.error) return limitArg.error;
      const page = limitArg.value !== undefined ? inRange.slice(0, limitArg.value) : inRange;
      return json({ ok: true, server: false, doc_id: doc, from_seq: fromSeq, to_seq: toSeq,
                    atoms: page.map((r) => ({ atom_id: r.atom.id, seq: r.seq, kind: r.atom.kind })),
                    head_seq: head,
                    atom_count: inRange.length, by_kind: byKind,
                    objects: [...objects], layers: [...layers],
                    note: "日志层差分（不做像素/求值层差分，要像素对比请用 render_region 各渲染一次）" });
    }

    if (path === "/api/tools/get_dependency_graph") {
      const rows = await atomsOf(handle, doc);
      const st = p2cState(rows);
      const ids = new Set();
      for (const o of st.objects) ids.add(o.object_id);
      const nodes = [], edges = [];
      for (const id of ids) {
        const v = p2ObjectView(rows, id);
        if (!v.found) continue;
        nodes.push({ object_id: id, type: v.type, layer_id: v.layer_id, deleted: v.deleted });
        if (v.master_ref && typeof v.master_ref.object_id === "string") {
          edges.push({ from: id, to: v.master_ref.object_id, rel: "instance_of" });
        }
        if (Array.isArray(v.members)) {
          for (const m of v.members) edges.push({ from: id, to: m, rel: "group_member" });
        }
      }
      const lastByObject = {};
      for (const r of rows) {
        const a = r.atom || {};
        if (a.kind !== "supersede") continue;
        const oid = a.payload && a.payload.object_id;
        if (typeof oid === "string") {
          if (lastByObject[oid]) edges.push({ from: a.id, to: lastByObject[oid], rel: "supersedes" });
          lastByObject[oid] = a.id;
        }
      }
      return json({ ok: true, server: false, doc_id: doc,
                    nodes, edges, node_count: nodes.length, edge_count: edges.length,
                    derived_from: "atoms",
                    note: "本地从原子日志推导（实例/组/版本链）；服务端折叠层的完整依赖以其为准" });
    }
    if (path === "/api/tools/batch") {
      const calls = body.calls;
      if (!Array.isArray(calls) || calls.length === 0) return p2Bad("batch 至少需要一个调用（calls: [{tool, args}]）");
      const slimRaw = body.slim_receipt;
      if (slimRaw !== undefined && slimRaw !== null && typeof slimRaw !== "boolean") {
        return p2Bad("slim_receipt 必须是布尔值，得到 " + JSON.stringify(slimRaw));
      }
      const slimReceipt = slimRaw === true;
      if (body.atomic !== undefined && body.atomic !== null
          && typeof body.atomic !== "boolean") {
        return p2Bad("atomic 必须是布尔值，得到 " + JSON.stringify(body.atomic));
      }
      if (body.atomic === true) {
        return p2ToolFailure(501, "not_implemented_locally",
          "本地 batch 没有 changeset 回滚 ⇒ atomic:true 本地不支持"
          + "（一个子调用都未执行，不会静默降级成非原子）；"
          + "请去掉 atomic，或在联网（服务端）模式下运行");
      }
      const results = [];
      for (let i = 0; i < calls.length; i++) {
        const call = calls[i] || {};
        const tool = call.tool;
        if (typeof tool !== "string" || !tool) {
          results.push({ index: i, ok: false, error: "invalid_argument", reason: "calls[" + i + "].tool 必填" });
          break;
        }
        const args = (call.args && typeof call.args === "object") ? call.args : {};
        let sub;
        try {
          sub = new Request("https://local/api/tools/" + encodeURIComponent(tool) +
                            "?doc=" + encodeURIComponent(doc),
                            { method: "POST",
                              headers: { "content-type": "application/json" },
                              body: JSON.stringify(args) });
        } catch (err) {
          results.push({ index: i, tool, ok: false, error: "bad_subrequest",
                         reason: String((err && err.message) || err) });
          break;
        }
        try {
          const res = await localDispatch(sub);
          const ct = (res.headers && res.headers.get && res.headers.get("content-type")) || "";
          const parsed = ct.indexOf("application/json") >= 0
            ? await res.json().catch(() => null)
            : { binary: true, content_type: ct };
          results.push({ index: i, tool, ok: res.ok, status: res.status, result: parsed });
          if (!res.ok || (parsed && parsed.ok === false)) break;
        } catch (err) {
          results.push({ index: i, tool, ok: false, error: "subcall_threw",
                         reason: String((err && err.message) || err) });
          break;
        }
      }
      const failed = results.find((r) => !r.ok || (r.result && r.result.ok === false));
      const response = { ok: !failed, server: false, executed: results.length, total: calls.length,
                         results, failed_index: failed ? failed.index : null,
                         note: "子调用失败即停；本地无 changeset ⇒ 已执行的不会回滚（与服务端不同，如实说明）" };
      if (slimReceipt) {
        response.calls = [];
        response.results = [];
        response.slim_receipt = true;
        response.omitted_calls = results.length;
        response.failed_calls = failed ? [failed] : [];
      }
      return json(response);
    }

    if (path === "/api/tools/submit_offline") {
      const list = Array.isArray(body.atoms) ? body.atoms : null;
      if (!list) return p2Bad("atoms 必填（数组）");
      const problems = [];
      for (let i = 0; i < list.length; i++) {
        const a = list[i];
        if (!a || typeof a !== "object") { problems.push(i + ": 不是对象"); continue; }
        if (typeof a.kind !== "string" || !a.kind) { problems.push(i + ": 缺 kind"); continue; }
        if (p2cKnownKinds.indexOf(a.kind) < 0) { problems.push(i + ": 未知 kind " + a.kind); continue; }
        if (!a.payload || typeof a.payload !== "object") { problems.push(i + ": 缺 payload"); }
      }
      if (problems.length) {
        return json({ ok: false, error: "invalid_argument", server: false,
                      reason: "离线原子校验不过（本地无 stash 机制，不暂存）：" + problems.slice(0, 5).join("；"),
                      problems: problems.slice(0, 20) }, 400);
      }
      const seen = new Set((await atomsOf(handle, doc)).map((r) => r.atom && r.atom.id));
      const seqs = [];
      for (const a of list) {
        let id = typeof a.id === "string" && a.id ? a.id : null;
        if (!id || seen.has(id)) {
          id = "01OFF" + String(Date.now()).padStart(13, "0") + String(seqs.length).padStart(4, "0");
        }
        seen.add(id);
        const seq = await putAtom(handle, doc, {
          actor: typeof a.actor === "string" ? a.actor : "human:web",
          id, kind: a.kind, payload: a.payload,
          schema_version: 1, seq: 0,
          session: typeof a.session === "string" ? a.session : "session:web",
          timestamp: Number(a.timestamp) || Date.now(),
        });
        seqs.push(seq);
      }
      return json({ ok: true, server: false, stashed: false, applied: seqs.length, seqs,
                    note: "离线原子已整批写入（seq 重排）；本地无 stash 机制" });
    }

    if (path === "/api/tools/resample") {
      const objectId = body.object_id;
      if (typeof objectId !== "string" || !objectId) return p2Bad("object_id 必填（字符串）");
      const filterName = body.filter !== undefined ? String(body.filter) : "bilinear";
      if (filterName !== "nearest" && filterName !== "bilinear") {
        return p2Bad("未知滤镜 " + filterName + "（可用 nearest / bilinear）");
      }
      const rows = await atomsOf(handle, doc);
      const v = p2ObjectView(rows, objectId);
      if (!v.found) return p2Missing("对象 " + objectId + " 不存在");
      if (v.deleted) return p2Bad("对象 " + objectId + " 已删除");
      const data = (v.data && typeof v.data === "object" && !Array.isArray(v.data)) ? v.data : {};
      const bitmap = data.bitmap;
      const blobHash = bitmap && bitmap.blob_hash;
      if (typeof blobHash !== "string" || !blobHash) {
        return p2Bad("对象 " + objectId + " 没有位图（不是 raster_patch）⇒ 无可重采样的像素");
      }
      const targetW = body.width !== undefined ? Math.floor(Number(body.width)) : null;
      const targetH = body.height !== undefined ? Math.floor(Number(body.height)) : null;
      if ((targetW !== null && !(targetW > 0)) || (targetH !== null && !(targetH > 0))) {
        return p2Bad("width/height 必须是正整数");
      }
      const scaleNum = (body.scale !== undefined && body.scale !== null) ? Number(body.scale) : null;
      if (scaleNum !== null && !(scaleNum > 0)) {
        return p2Bad("scale 必须是正数（给了就是倍率，> 1 放大、< 1 缩小）");
      }
      if (!((targetW !== null && targetH !== null) || scaleNum !== null)) {
        return p2Bad("resample 需要 width 与 height，或 scale（二者之一，明确给）⇒ 二者都没给，不猜");
      }
      try {
        const g = typeof globalThis !== "undefined" ? globalThis : {};
        if (typeof g.createImageBitmap !== "function" || !g.document) {
          throw new Error("位图缩放需要浏览器环境的 createImageBitmap（当前环境没有）");
        }
        const { getBlob } = await import("./store.js");
        const blobBytes = await getBlob(handle, blobHash);
        if (!blobBytes) return p2Missing("blob " + blobHash + " 不在本地 blob 库里");
        const mime = String((bitmap && bitmap.mime_type) || "");
        let srcBmp = null;
        let srcImageData = null;
        let fromW = 0, fromH = 0;
        if (mime === "image/x-yanshi-raw") {
          fromW = Math.floor(Number(data.width) || 0);
          fromH = Math.floor(Number(data.height) || 0);
          if (!(fromW > 0 && fromH > 0)) {
            return p2Bad("原始位图缺少 width/height ⇒ 无法确定尺寸（对象 " + objectId + "）");
          }
          const expected = fromW * fromH * 4;
          if (blobBytes.length !== expected) {
            return p2Bad(
              "原始位图大小不对：期望 " + expected + " 字节（" + fromW + "×" + fromH + "×4），实测 "
                + blobBytes.length + " ⇒ 拒绝按 PNG 猜",
            );
          }
          srcImageData = new g.ImageData(new Uint8ClampedArray(blobBytes), fromW, fromH);
        } else {
          srcBmp = await g.createImageBitmap(new Blob([new Uint8Array(blobBytes)], { type: mime || "image/png" }));
          fromW = srcBmp.width; fromH = srcBmp.height;
        }
        let toW = targetW, toH = targetH;
        if ((toW === null || toH === null) && scaleNum !== null) {
          toW = Math.max(1, Math.round(fromW * scaleNum));
          toH = Math.max(1, Math.round(fromH * scaleNum));
        }
        if (toW === null || toH === null) {
          return p2Bad("resample 需要 width 与 height，或 scale（二者之一，明确给）⇒ 二者都没给，不猜（此前会静默按原尺寸重采样、冒充成功 ✓）");
        }
        const MAX_EDGE = 16384, MAX_PIXELS = 1 << 28;
        if (toW > MAX_EDGE || toH > MAX_EDGE || toW * toH > MAX_PIXELS) {
          return p2Bad("resample 目标 " + toW + "×" + toH + " 超过画布上限（单边 " + MAX_EDGE +
                       "／总像素 " + MAX_PIXELS + "）⇒ 这个尺寸必然把浏览器撑爆，所以不做");
        }

        const canvas = g.document.createElement("canvas");
        canvas.width = toW; canvas.height = toH;
        const c2d = canvas.getContext("2d", { willReadFrequently: true });
        c2d.imageSmoothingEnabled = filterName === "bilinear";
        if (srcImageData) {
          const srcCanvas = g.document.createElement("canvas");
          srcCanvas.width = fromW; srcCanvas.height = fromH;
          srcCanvas.getContext("2d").putImageData(srcImageData, 0, 0);
          c2d.drawImage(srcCanvas, 0, 0, toW, toH);
        } else {
          c2d.drawImage(srcBmp, 0, 0, toW, toH);
          if (srcBmp.close) srcBmp.close();
        }
        const outImg = c2d.getImageData(0, 0, toW, toH);
        const rgba = new Uint8Array(outImg.data.buffer.slice(0));
        const { entry } = await p2cKernelFor();
        const raw = String(await withKernel(doc, () => entry.k.blob_put(rgba)) || "");
        let newHash = raw;
        try { const o = JSON.parse(raw); if (o && o.blob_hash) newHash = String(o.blob_hash); } catch (e) {}
        const { putBlob } = await import("./store.js");
        await putBlob(handle, newHash, rgba);
        const newData = { ...data,
          bitmap: { blob_hash: newHash, mime_type: "image/x-yanshi-raw", size: rgba.length } };
        const seq = await putAtom(handle, doc, p2Envelope("supersede", {
          object_id: objectId, layer_id: v.layer_id, data: newData,
        }));
        return json({ ok: true, seq, server: false, object_id: objectId,
                      from: [fromW, fromH], to: [toW, toH], filter: filterName, blob_hash: newHash,
                      note: "位图已在本地重采样并写入 supersede 原子" });
      } catch (err) { return p2cKernel501(err); }
    }

    if (path === "/api/tools/revert") {
      let args;
      try {
        args = p2PresetSchemaCheck("revert",
          [{ name: "atom_id", kind: "string", required: true }], body);
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
      const atomId = args.atom_id;
      const rows = await atomsOf(handle, doc);
      const target = rows.find((r) => r.atom && r.atom.id === atomId);
      if (!target) return p2Missing("目标原子 " + atomId + " 不在日志中");
      const origin = p2EvalOriginSeq(rows);
      if (typeof target.seq === "number" && target.seq <= origin) {
        return p2Bad("目标原子 " + atomId + " (seq " + target.seq + ") 位于当前求值起点 seq "
          + origin + " 之前，需先回到该起点或重新提交等价操作");
      }
      const seq = await putAtom(handle, doc, p2Envelope("revert", { target: atomId }));
      return json({ ok: true, seq, server: false, reverted: atomId,
                    note: "已写入 revert 原子；是否撤销由内核折叠层判定" });
    }

    if (path === "/api/tools/revert_to") {
      let args;
      try {
        args = p2PresetSchemaCheck("revert_to",
          [{ name: "atom_id", kind: "string", required: true }], body);
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
      const atomId = args.atom_id;
      const rows = await atomsOf(handle, doc);
      if (!rows.some((r) => r.atom && r.atom.id === atomId)) {
        return p2Missing("declare_head 的 base 原子 " + atomId + " 不在日志中");
      }
      const atom = p2Envelope("declare_head", {
        base: { type: "atom", id: atomId }, reason: "revert_to",
      });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, head: seq, dirty_kind: "full", server: false,
                    note: "已写入 declare_head 原子（求值起点跳变由内核折叠层处理）" });
    }

    if (path === "/api/tools/reapply") {
      let args;
      try {
        args = p2PresetSchemaCheck("reapply",
          [{ name: "atom_id", kind: "string", required: true }], body);
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
      const atomId = args.atom_id;
      const rows = await atomsOf(handle, doc);
      const target = rows.find((r) => r.atom && r.atom.id === atomId);
      if (!target) return p2Missing("目标原子 " + atomId + " 不在日志中");
      const origin = p2EvalOriginSeq(rows);
      if (typeof target.seq === "number" && target.seq <= origin) {
        return p2Bad("目标原子 " + atomId + " (seq " + target.seq + ") 位于当前求值起点 seq "
          + origin + " 之前，需先回到该起点或重新提交等价操作");
      }
      const seq = await putAtom(handle, doc, p2Envelope("reapply", { target: atomId }));
      return json({ ok: true, seq, server: false, reapplied: atomId,
                    note: "已写入 reapply 原子；是否恢复由内核折叠层判定" });
    }

    if (path === "/api/tools/resolve_conflict") {
      return json({ ok: false, error: "not_implemented_locally", endpoint: "/api/tools/resolve_conflict",
                    reason: "resolve_conflict：服务端读折叠层的冲突表做裁决；本地只有裸原子日志，" +
                            "没有冲突检测与裁决状态，无法如实复现",
                    server: false }, 501);
    }

    if (path === "/api/tools/set_property") {
      const specBad = p2ValidateArgsFor("set_property", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const key = body.key;
      const value = body.value === undefined ? null : body.value;
      const payload = { key, value };
      const objectId = body.object_id, layerId = body.layer_id;
      const hasObject = typeof objectId === "string";
      const hasLayer = typeof layerId === "string";
      if (hasObject) payload.object_id = objectId;
      if (hasLayer) payload.layer_id = layerId;
      if (!hasObject && !hasLayer) {
        return p2Bad("set_property 需要 object_id 或 layer_id");
      }
      const rows = await atomsOf(handle, doc);
      const neutral = p2Neutralized(rows);
      const layers = p2PresetLayers(rows, neutral);
      const atom = p2Envelope("set_property", payload);
      const guard = p2RefGuard(rows, layers, neutral, "set_property", payload,
                               p2DescribeRegions(rows), atom.id);
      if (guard) return p2ToolFailure(guard.status, guard.code, guard.detail, guard.extra);
      const valueBad = p2PropertyValueError(payload);
      if (valueBad) return p2ToolFailure(400, "invalid_argument", valueBad);
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, seq, server: false, key, value,
                    note: "已写入 set_property 原子" });
    }

    if (path === "/api/tools/update_override") {
      const instanceId = body.instance_id;
      if (typeof instanceId !== "string" || !instanceId) return p2Bad("缺少必填参数 instance_id");
      const rows = await atomsOf(handle, doc);
      const v = p2ObjectView(rows, instanceId);
      if (!v.found) return p2Missing("实例 " + instanceId + " 不存在");
      if (v.type !== "instance") return p2Bad(instanceId + " 不是实例");
      const value = (body.transform !== undefined && body.transform !== null)
        ? { transform: body.transform } : null;
      const seq = await putAtom(handle, doc, p2Envelope("set_property", {
        object_id: instanceId, key: "override", value,
      }));
      return json({ ok: true, server: false, seq, instance_id: instanceId, override: value,
                    note: "清除覆盖请传 transform: null（置空对象即清除）" });
    }

    if (path === "/api/tools/update_sync_policy") {
      const instanceId = body.instance_id;
      if (typeof instanceId !== "string" || !instanceId) return p2Bad("缺少必填参数 instance_id");
      const policy = body.policy;
      if (policy !== "all" && policy !== "none") {
        return p2Bad("本片只支持 policy: all 或 none（收到 " + policy + "）—— partial 需要设计 9.3 的依赖图传播");
      }
      const rows = await atomsOf(handle, doc);
      const v = p2ObjectView(rows, instanceId);
      if (!v.found) return p2Missing("实例 " + instanceId + " 不存在");
      if (v.type !== "instance") return p2Bad(instanceId + " 不是实例");
      const seq = await putAtom(handle, doc, p2Envelope("set_property", {
        object_id: instanceId, key: "sync_policy", value: policy,
      }));
      return json({ ok: true, server: false, seq, instance_id: instanceId, policy });
    }

    if (path === "/api/tools/get_document") {
      const { wrap, tx } = await import("./store.js");
      const meta = (await wrap(tx(handle, "docs", "readonly").get(doc))) || { doc, seq: 0 };
      const backend = await detectBackend();
      const rows0 = await atomsOf(handle, doc);
      const create = rows0.find((r) => r.atom && r.atom.kind === "create_document");
      const folded = p2FoldDocSize(rows0);
      return json({
        ok: true,
        doc_id: doc,
        width: folded ? folded.w : (create ? (create.atom.payload?.width ?? create.atom.width ?? 1024) : 1024),
        height: folded ? folded.h : (create ? (create.atom.payload?.height ?? create.atom.height ?? 1024) : 1024),
        has_create_document: !!create,
        head_seq: meta.seq ?? 0,
        rendered_seq: meta.seq ?? 0,
        preview_state: "pending",
        preview_note: "缩略图需由本地内核生成（本部署无服务器端）",
        server: false,
        render_backend: backend,
        gpu_adapter_note: backend === "webgpu" ? null : "host_has_no_webgpu",
        gpu_unavailable_reason: backend === "webgpu" ? null : "host_has_no_webgpu",
      });
    }

    if (path === "/api/tools/brush_stroke" || path === "/api/tools/draw_stroke") {
      const _inkExt = body ? [body.ink_dip, body.ink_type, body.water_brush, body.turn_accent, body.dab_profile, body.widths, body.stroke_accum_mode, body.blend_mode, body.corner_pivot_flare, body.bristle_physics, body.use_reservoir, body.brush_slot, body.pigment_type, body.medium_channel, body.alum_strength, body.entry_style, body.exit_style, body.splay_boost, body.advection_mode, body.crisp_tip_edge, body.nib_aspect_ratio, body.nib_angle_deg, body.wet_overlap_ceiling, body.spline_tension, body.corner_angle_deg, body.entry_angle_deg, body.corner_style, body.paper_bite, body.speed_dynamics, body.zhuang_ku_phase, body.column_rhythm, body.depletion_scale, body.reservoir_capacity, body.couple_layers, body.couple_alum_layers, body.couple_wetness_layers, body.centrifugal_splay, body.gravity_tilt, body.nib_orientation, body.nib_offset_deg, body.symmetric_wash, body.cun_ca, body.aged_warmth, body.max_active_fluid_tiles, body.edge_mode, body.stroke_carryover, body.micro_reverse_hook, body.qiansi_connect, body.speed_curve, body.side_ink_gradient, body.tip_side, body.dry_edge_crispness, body.ink_floor_luma, body.longitudinal_ink_gradient, body.water_backrun_strength] : [];
      void _inkExt;
      const unsupportedStroke = [];
      if (body.protect_highlights_scope !== undefined
          && body.protect_highlights_scope !== null
          && body.protect_highlights_scope !== "painted_only") {
        unsupportedStroke.push("protect_highlights_scope");
      }
      if (body.min_dab_guarantee === true) unsupportedStroke.push("min_dab_guarantee");
      if (body.depletion !== undefined && body.depletion !== null
          && Number(body.depletion) !== 0) {
        unsupportedStroke.push("depletion");
      }
      if (body.pickup_color !== undefined && body.pickup_color !== null
          && body.pickup_color !== false && Number(body.pickup_color) !== 0) {
        unsupportedStroke.push("pickup_color");
      }
      const tooth = body.canvas_tooth_map;
      if (tooth !== undefined && tooth !== null && tooth !== "none"
          && !(typeof tooth === "object" && !Array.isArray(tooth)
               && (tooth.preset === undefined || tooth.preset === "none"))) {
        unsupportedStroke.push("canvas_tooth_map");
      }
      for (const key of ["tip_taper_ratio", "entry_taper_ratio", "lift_fade_length",
          "exit_feather_spread", "ink_curve", "luma_curve", "wet_repulsion",
          "spectral_engine", "leash_cfg", "canvas_width_mm", "sim_mode", "three_tone_dip"]) {
        if (body[key] !== undefined && body[key] !== null && body[key] !== false) {
          unsupportedStroke.push(key);
        }
      }
      if (unsupportedStroke.length > 0) {
        return p2ToolFailure(501, "not_implemented_locally",
          "本地 brush_stroke 内核路径不转发 " + unsupportedStroke.join("、")
          + " ⇒ 没有写入任何原子（不会静默降级）；"
          + "请去掉这些参数，或在联网（服务端）模式下使用");
      }
      const d = (body && body.data) || {};
      body = Object.assign({}, body, {
        points: d.points != null ? d.points : body.points,
        size: d.size != null ? d.size : body.size,
        color: d.color != null ? d.color : body.color,
        override_mode: body.override_mode,
        protect_highlights: body.protect_highlights,
        ink_load: body.ink_load,
        color_gradient: body.color_gradient,
        ink_tone: body.ink_tone,
        wet_ink: body.wet_ink,
        paper_type: body.paper_type,
        po_mo: body.po_mo,
        dry_wetness: body.dry_wetness,
        bristle_split: body.bristle_split,
        calligraphy: body.calligraphy,
      });
      try {
        const layerId = body.layer_id || (body.payload && body.payload.layer_id) || "L0";
        const mod = await __loaders.wasm();
        await ensureWasmInit(mod);
        let entryK = kernels.get(doc);
        if (!entryK) {
          const c2 = (await atomsOf(handle, doc)).find((r) => r.atom && r.atom.kind === "create_document");
          const w2 = (c2 && c2.atom.payload && c2.atom.payload.width) || (c2 && c2.atom.width) || 1024;
          const h2 = (c2 && c2.atom.payload && c2.atom.payload.height) || (c2 && c2.atom.height) || 1024;
          entryK = { k: new mod.WasmKernel(doc, 256, w2, h2, 256 * 1024 * 1024), w: w2, h: h2 };
          kernels.set(doc, entryK);
        }
        const { fetchBrushText, paintWithKernel } = await __loaders.brushLocal();
        const brushName = body.brush || "100%_Opaque.myb";
        const myb = await fetchBrushText(brushName.endsWith(".myb") ? brushName : brushName + ".myb");
        let __pureEraser = false;
        try {
          const env = JSON.parse(entryK.k.brush_is_pure_eraser(myb));
          if (env && env.ok === true) __pureEraser = env.pure_eraser === true;
        } catch (e) { /* 判不了就按普通笔处理 ⇒ 不新增失败面 ✓（内核没有该方法时也不炸 ✓）。 */ }
        if (__pureEraser) {
          return p2ToolFailure(501, "not_implemented_locally",
            "笔刷 " + brushName + " 是纯橡皮（服务端 `brush_is_pure_eraser`）⇒ 服务端走 destination-out 擦除，"
            + "本地内核没有擦除系数缓冲／`blend:\"erase\"` 合成 ⇒ **没有写入任何原子**（画布保持原样）。"
            + "否则「擦除」会被静默降级成「覆盖」。请在联网（服务端）模式下用它。");
        }
        for (const extraKey of ["dry_brush", "color_to"]) {
          if (body[extraKey] !== undefined && body[extraKey] !== null && body[extraKey] !== false && body[extraKey] !== 0) {
            return p2ToolFailure(501, "not_implemented_locally",
              "本地笔刷内核不支持 " + extraKey + " ⇒ 请去掉该参数或在服务端模式下使用");
          }
        }
        const rawPts = Array.isArray(body.points) ? body.points : [];
        if (rawPts.length === 0) throw new Error("points 为空 ⇒ 没有可落的笔");
        const pts = rawPts.map((pt) => {
          if (Array.isArray(pt)) {
            return [Number(pt[0]) || 0, Number(pt[1]) || 0, pt.length >= 3 && Number.isFinite(Number(pt[2])) ? Number(pt[2]) : 1.0];
          }
          if (pt && typeof pt === "object") {
            return [Number(pt.x) || 0, Number(pt.y) || 0, Number.isFinite(Number(pt.pressure)) ? Number(pt.pressure) : 1.0];
          }
          return [0, 0, 1.0];
        });
        const r = Math.ceil((Number(body.size) || 20) / 2) + 2;
        const xs = pts.map((q) => Number(q[0])), ys = pts.map((q) => Number(q[1]));
        const x0 = Math.max(0, Math.floor(Math.min(...xs) - r));
        const y0 = Math.max(0, Math.floor(Math.min(...ys) - r));
        const x1 = Math.min(entryK.w, Math.ceil(Math.max(...xs) + r));
        const y1 = Math.min(entryK.h, Math.ceil(Math.max(...ys) + r));
        const region = { x: x0, y: y0, w: Math.max(1, x1 - x0), h: Math.max(1, y1 - y0) };
        const rgba = await withKernel(doc, () => paintWithKernel(entryK.k, {
          myb, points: pts, size: body.size, color: body.color,
          opacity: body.opacity ?? null, hardness: body.hardness ?? null, region,
        }));
        const kernelHash = await withKernel(doc, () => entryK.k.blob_put(rgba));
        const hash = (() => {
          const raw = String(kernelHash || "");
          try { const o = JSON.parse(raw); if (o && o.blob_hash) return String(o.blob_hash); } catch (e) { /* 不是 JSON => 按原样 ✓ */ }
          return raw;
        })();
        if (!hash) throw new Error("内核未返回 blob hash ⇒ 位图没能进内核");
        const { putBlob } = await import("./store.js");
        await putBlob(handle, hash, rgba);
        const seq = await putAtom(handle, doc, p2bTag({
          actor: "human:web",
          id: p2UniqueId("01STR"),
          kind: "import_image",
          payload: {
            type: "raster_patch",
            bitmap: { blob_hash: hash, mime_type: "image/x-yanshi-raw", size: rgba.length },
            width: region.w, height: region.h, layer_id: layerId,
            object_id: p2UniqueId("obj_"),
            region: { h: region.h, w: region.w, x: region.x, y: region.y },
            source: { brush: brushName, color: body.color ?? null, color_to: null,
                      hardness: body.hardness ?? null, kind: "brush", opacity: body.opacity ?? null, points: pts,
                      seed: 0, size: body.size ?? null, smooth: body.smooth ?? null },
          },
          schema_version: 1, seq: 0, session: "session:web", timestamp: Date.now(),
          ...(typeof body.group_id === "string" ? { group_id: body.group_id } : {}),
          ...(typeof body.label === "string" ? { label: body.label } : {}),
        }));
        return json({ ok: true, seq, server: false, bytes: rgba.length, blob_hash: hash,
                      note: "已由本地内核渲染并写入 import_image 原子" });
      } catch (err) {
        const reason = String((err && err.message) || err);
        return json({ ok: false, error: "stroke_failed", error_code: "stroke_failed",
                      reason, server: false,
                      context: { detail: reason.slice(0, 200) } }, 500);
      }
    }
    if (false) {
      const layerId = body.layer_id || (body.payload && body.payload.layer_id) || "L0";
      const atom = {
        actor: "human:web",
        id: "01STROKE" + String(Date.now()).padStart(13, "0"),
        kind: "brush_stroke",
        payload: {
          brush: body.brush, size: body.size, color: body.color,
          layer_id: layerId, points: body.points,
        },
        schema_version: 1,
        session: "session:web",
        timestamp: Date.now(),
      };
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, seq, server: false, note: "已写入本地原子日志；渲染时内核会重放它" });
    }

    async function __historyStep(isUndo, count) {
      const rows = await atomsOf(handle, doc);
      const { gestures, ignored } = __p2CollectGestures(rows, isUndo);
      const histKind = isUndo ? "revert" : "reapply";
      const prefix = isUndo ? "01UNDO" : "01REDO";
      const itemsName = isUndo ? "undone" : "redone";
      const gesturesName = isUndo ? "gestures_undone" : "gestures_redone";
      const countName = isUndo ? "undone_count" : "redone_count";
      if (gestures.length === 0) {
        return json({ ok: true, [itemsName]: [], skipped: [], [countName]: 0,
                      remaining_gestures: 0, server: false,
                      message: isUndo
                        ? "没有可撤销的笔迹 ✗ ⇒ 这个文档里除了创建本身，还没有内容原子 ✓"
                        : "没有可重做的笔迹 ✗ ⇒ 没有哪一笔处于「被撤销」状态 ✓",
                      note: isUndo
                        ? "结构改动不在这里撤 ✓（例如建层/删层/重排 ✓）⇒ 用 revert 或 revert_changeset ✓"
                        : undefined });
      }
      const take = Math.min(count, gestures.length);
      const done = [], skipped = [];
      const uniq = String(Date.now()).padStart(13, "0") + Math.random().toString(36).slice(2, 7);
      for (let g = 0; g < take; g++) {
        const items = gestures[g][1];
        for (let k = 0; k < items.length; k++) {
          const it = items[k];
          if (it.kind === "revert" || it.kind === "reapply") {
            skipped.push({ seq: it.seq, atom_id: it.atom_id, kind: it.kind,
                           reason: isUndo ? "历史原子本身不撤（折叠层与校验层对嵌套撤销有分歧 ⇒ 不擅自决定）"
                                          : "历史原子本身不重做" });
            continue;
          }
          await putAtom(handle, doc, {
            actor: "human:web",
            id: prefix + uniq + "_" + g + "_" + k,
            kind: histKind,
            payload: { target: it.atom_id },
            schema_version: 1,
            seq: 0,
            session: "session:web",
            timestamp: Date.now(),
          });
          done.push({ seq: it.seq, atom_id: it.atom_id, kind: it.kind, object_id: gestures[g][0] });
        }
      }
      return json({
        ok: true, [itemsName]: done, skipped, [countName]: done.length,
        [gesturesName]: take, gestures_total: gestures.length,
        remaining_gestures: Math.max(gestures.length - take, 0),
        ignored_non_content_atoms: ignored,
        hint: isUndo ? "要恢复就对这些 atom_id 用 reapply；count 可以一次撤多笔 ✓"
                     : "再撤掉它们用 undo_last ✓",
        server: false,
      });
    }
    if (path === "/api/tools/undo_last") {
      const count = Math.max(1, Math.floor(Number((body && body.count) ?? 1) || 1));
      return await __historyStep(true, count);
    }
    if (path === "/api/tools/redo_last") {
      const count = Math.max(1, Math.floor(Number((body && body.count) ?? 1) || 1));
      return await __historyStep(false, count);
    }

    async function __p2RevertBatch(ids) {
      const rows = await atomsOf(handle, doc);
      const byId = new Map();
      const seqById = new Map();
      for (const r of rows) {
        const a = (r && r.atom) || r || {};
        if (a && a.id != null) {
          byId.set(String(a.id), a);
          if (typeof r.seq === "number") seqById.set(String(a.id), r.seq);
          else if (typeof a.seq === "number") seqById.set(String(a.id), a.seq);
        }
      }
      const origin = p2EvalOriginSeq(rows);
      const reverted = [];
      const failed = [];
      const uniq = String(Date.now()).padStart(13, "0") + Math.random().toString(36).slice(2, 7);
      for (let i = 0; i < ids.length; i++) {
        const id = String(ids[i]);
        const target = byId.get(id);
        if (!target) {
          failed.push({ atom_id: id, error: "reference_not_found: 目标原子 " + id + " 不在日志中" });
          continue;
        }
        if (!P2_REVERTIBLE_KINDS.has(target.kind)) {
          failed.push({ atom_id: id,
            error: "invalid_argument: 不能 revert 协作原子 " + id + "（" + String(target.kind) + "）—— 只有产生状态效果的原子与 revert/reapply 本身可以撤销" });
          continue;
        }
        const seq = seqById.get(id);
        if (typeof seq === "number" && seq <= origin) {
          failed.push({ atom_id: id,
            error: "invalid_argument: 目标原子 " + id + " (seq " + seq + ") 位于当前求值起点 seq "
              + origin + " 之前，需先回到该起点或重新提交等价操作" });
          continue;
        }
        await putAtom(handle, doc, {
          actor: "human:web",
          id: "01RVATM" + uniq + "_" + i,
          kind: "revert",
          payload: { target: id },
          schema_version: 1, seq: 0, session: "session:web", timestamp: Date.now(),
        });
        reverted.push(id);
      }
      return { ok: failed.length === 0, reverted, reverted_count: reverted.length,
               failed, failed_count: failed.length,
               note: "逐个撤销；有一条失败也照实报 failed，不假称全部成功" };
    }
    if (path === "/api/tools/revert_atoms") {
      const pl = (body && body.payload) || {};
      const ids0 = body.atom_ids ?? pl.atom_ids;
      if (!Array.isArray(ids0)) return p2Bad("atom_ids 必须是数组（原子 id 列表）");
      for (const v of ids0) {
        if (typeof v !== "string") return p2Bad("atom_ids 里每一项都要是字符串（原子 id）");
      }
      if (ids0.length === 0) return p2Bad("atom_ids 不能为空");
      const out = await __p2RevertBatch(ids0);
      out.server = false;
      return json(out, p2ToolStatusOf(out));
    }
    if (path === "/api/tools/revert_group") {
      const pl = (body && body.payload) || {};
      const groupId = body.group_id ?? pl.group_id;
      if (typeof groupId !== "string") return p2Bad("缺少必填参数 group_id");
      const rows = await atomsOf(handle, doc);
      const everReverted = new Set();
      for (const r of rows) {
        const a = (r && r.atom) || r || {};
        if (a.kind === "revert" && a.payload && typeof a.payload.target === "string") {
          everReverted.add(a.payload.target);
        }
      }
      const ids = [];
      for (const r of rows) {
        const a = (r && r.atom) || r || {};
        if (a.group_id === groupId && !everReverted.has(String(a.id))) ids.push(String(a.id));
      }
      if (ids.length === 0) {
        return json({ ok: true, group_id: groupId, reverted_count: 0, failed_count: 0,
                      note: "该组没有可撤销的原子（可能已撤过，或这个 group_id 从未用过）", server: false });
      }
      const out = await __p2RevertBatch(ids);
      out.group_id = groupId;
      out.server = false;
      return json(out, p2ToolStatusOf(out));
    }
    if (path === "/api/tools/revert_to_seq") {
      const specBad = p2ValidateArgsFor("revert_to_seq", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const seqArg = p2Count(body.seq, "seq");
      if (seqArg.error) return seqArg.error;
      if (seqArg.value === undefined) return p2Bad("seq 必填（撤销 seq 大于它的笔迹）");
      const target = seqArg.value;
      const rows = await atomsOf(handle, doc);
      const alreadyReverted = new Set();
      for (const r of rows) {
        const a = (r && r.atom) || r || {};
        if (a.kind === "revert" && a.payload && typeof a.payload.target === "string") {
          alreadyReverted.add(a.payload.target);
        }
      }
      const ids = [];
      for (const r of rows) {
        const a = (r && r.atom) || r || {};
        const seq = typeof r.seq === "number" ? r.seq : (typeof a.seq === "number" ? a.seq : 0);
        if (!(seq > target)) continue;
        const pl = a.payload;
        if (!(pl && typeof pl === "object"
              && Object.prototype.hasOwnProperty.call(pl, "source"))) continue;
        const id = String(a.id);
        if (alreadyReverted.has(id)) continue;
        ids.push(id);
      }
      if (ids.length === 0) {
        return json({ ok: true, seq: target, reverted_count: 0, failed_count: 0,
                      note: "没有需要撤销的笔迹（seq 大于它的一笔都没有）", server: false });
      }
      const out = await __p2RevertBatch(ids);
      out.seq = target;
      out.server = false;
      return json(out, p2ToolStatusOf(out));
    }

    const P2_PRESET_PARAMS = {
      list_presets: [
        { name: "tag", kind: "string", required: false },
        { name: "subject", kind: "string", required: false },
        { name: "status", kind: "string", required: false },
      ],
      get_preset: [
        { name: "preset_id", kind: "string", required: true },
      ],
      preview_preset: [
        { name: "preset_id", kind: "string", required: true },
        { name: "strength", kind: "number", required: false },
        { name: "knobs", kind: "object", required: false },
        { name: "include_correction", kind: "boolean", required: false },
        { name: "layer_id", kind: "string", required: false },
        { name: "render", kind: "object", required: false },
      ],
      apply_preset: [
        { name: "preset_id", kind: "string", required: true },
        { name: "layer_id", kind: "string", required: true },
        { name: "strength", kind: "number", required: false },
        { name: "knobs", kind: "object", required: false },
        { name: "include_correction", kind: "boolean", required: false },
      ],
    };

    function p2PresetKind(op) {
      if (op.kind === "adjustment" || op.kind === "filter") return op.kind;
      p2PresetBad(`操作 ${op.object_id} 的 kind 非法：「${String(op.kind)}」`);
      return null;
    }

    function p2PresetTypeNameDebug(type) {
      if (typeof type !== "string" || !type) return "?";
      return type.split("_").map((part) =>
        part ? part.charAt(0).toUpperCase() + part.slice(1) : part).join("");
    }

    async function p2PresetLand(response) {
      const landedBody = await response.json().catch(() => null);
      if (landedBody && landedBody.ok === true) return { ok: true, body: landedBody, response: null };
      return { ok: false, body: landedBody,
               response: json(landedBody ?? { ok: false, error: "empty_response", server: false },
                              response.status) };
    }

    async function p2PresetRenderPreview(preset, ops, layerId, render, scaleNotes) {
      const rows = await atomsOf(handle, doc);
      const size = p2cDocSize(rows);
      if (size.raw_width === 0 || size.raw_height === 0) {
        p2PresetBad(`源文档画布尺寸为 ${size.raw_width}×${size.raw_height}，无法渲染预览`);
      }
      const props = p2LayerRenderProps(rows);
      let rendered;
      try {
        rendered = await p2cRenderRgba(0, 0, size.w, size.h, p2LayerScopeAtoms(rows, props, layerId));
      } catch (err) { return p2cKernel501(err); }
      if (rendered.error || !rendered.rgba || rendered.rgba.length === 0) {
        p2PresetBad(`源图层 ${layerId} 渲染为空 ⇒ 它是空层或纯调整层，没有可预览的像素：`
          + `图层 ${layerId} 渲染出来是空的 ⇒ 它可能不存在，或它里面什么都没有`);
      }
      const proxy = p2BoxDownsample(rendered.rgba, rendered.w, rendered.h, render.maxEdge);
      if (proxy.pixels.length === 0) {
        p2PresetBad(`代理图像素缓冲为空（${proxy.width}×${proxy.height}）⇒ 无法建立临时文档`);
      }
      const mod = await __loaders.wasm().catch(() => null);
      if (!mod || typeof mod.WasmKernel !== "function") {
        return p2ToolFailure(501, "not_implemented_locally",
          "preview_preset{render}：本地内核未加载 ⇒ 临时文档建不起来（不是产品问题，是本页面的内核还没就绪）",
          { kernel: "unavailable" });
      }
      const scratchId = "preview_" + doc + "_" + proxy.width + "x" + proxy.height;
      let k = null;
      try {
        k = new mod.WasmKernel(scratchId, 256, proxy.width, proxy.height, 256 * 1024 * 1024);
      } catch (err) {
        p2PresetBad(`临时文档内核建不起来（${proxy.width}×${proxy.height}）：`
          + String((err && err.message) || err));
      }
      try {
        return await p2PresetScratchRender(k, scratchId, preset, ops, layerId, render,
                                           proxy, size, rendered, scaleNotes);
      } finally {
        if (typeof k.free === "function") k.free();
      }
    }

    async function p2PresetScratchRender(k, scratchId, preset, ops, layerId, render,
                                         proxy, size, rendered, scaleNotes) {
      const put = JSON.parse(String(k.blob_put(proxy.pixels) || "{}"));
      if (!put.ok || !put.blob_hash) {
        p2PresetBad("代理图写入临时文档失败：" + String(put.raw || "(无响应)"));
      }
      const baseLayerId = "layer_preview_base";
      const proxyObjectId = "obj_preview_proxy";
      let nextSeq = 0;
      const stamp = (atom) => { atom.seq = ++nextSeq; return atom; };
      const atoms = [
        stamp(p2Envelope("create_document", {
          background: size.background,
          doc_id: scratchId, height: proxy.height, width: proxy.width,
        })),
        stamp(p2Envelope("create_layer", { layer_id: baseLayerId, name: "预览底图" })),
        stamp(p2Envelope("import_image", {
          type: "raster_patch",
          bitmap: { blob_hash: put.blob_hash, mime_type: "image/x-yanshi-raw",
                    size: proxy.pixels.length },
          width: proxy.width, height: proxy.height,
          region: { x: 0, y: 0, w: proxy.width, h: proxy.height },
          layer_id: baseLayerId, object_id: proxyObjectId,
        })),
      ];
      const synRows = atoms.map((atom) => ({ atom, seq: atom.seq }));
      let zCursor = p2DefaultZInLayer(synRows, p2PresetLayers(synRows, p2Neutralized(synRows)),
                                     p2Neutralized(synRows), baseLayerId);
      for (const op of ops) {
        const kind = p2PresetKind(op);
        const nameKey = kind === "filter" ? "filter_name" : "adjustment_type";
        atoms.push(stamp(p2Envelope("create_object", {
          object_id: op.object_id, layer_id: baseLayerId, type: kind,
          data: { [nameKey]: op.type, params: op.params, opacity: 1.0,
                  name: `preset:${preset.id}` },
          z_index: zCursor,
        })));
        synRows.push(atoms[atoms.length - 1]);
        zCursor += 1;
      }
      const foldRaw = String(k.load_atoms_json(JSON.stringify(atoms)) || "");
      let fold = null;
      try { fold = JSON.parse(foldRaw); } catch (e) { fold = null; }
      if (!fold || fold.ok !== true) {
        p2PresetBad("临时文档装载失败：" + foldRaw.slice(0, 200));
      }
      const invalidated = (Array.isArray(fold.warnings) ? fold.warnings : [])
        .filter((w) => w && w.kind === "cascade_invalidation");
      if (invalidated.length > 0) {
        p2PresetBad(`临时文档有 ${invalidated.length} 条原子被折叠层跳过（首条：`
          + String((invalidated[0] && invalidated[0].detail) || "") + `）⇒ 预设效果没有全部落进`
          + `这次渲染 ⇒ 拒绝返回一张「看着合法、其实少了效果」的图`);
      }
      const pngBytes = k.render_region_png(0, 0, proxy.width, proxy.height);
      const png = pngBytes instanceof Uint8Array ? pngBytes : new Uint8Array(pngBytes || []);
      if (png.length === 0) {
        p2PresetBad(`临时文档渲染产出空 PNG（${proxy.width}×${proxy.height}）⇒ 内核没有画出东西`);
      }
      const out = {
        ok: true, server: false,
        preset_id: preset.id, name_zh: preset.name_zh,
        image_base64: p2cB64(png),
        image_width: proxy.width, image_height: proxy.height,
        image_format: "png",
        ops_applied: ops.length,
        scale_notes: scaleNotes,
        warnings: [],
        source_layer: layerId,
        proxy: { max_edge: render.maxEdge, source_width: rendered.w, source_height: rendered.h,
                 blob_hash: put.blob_hash },
      };
      if (render.format === "jpeg") {
        out.format_fallback = "本部署没有 JPEG 编码器 ⇒ 按 png 回带（像素是同一份代理图，只有编码不同）";
      }
      return json(out);
    }

    if (path === "/api/tools/list_presets" && !__csClientMode()) {
      try {
        const args = p2PresetSchemaCheck("list_presets", P2_PRESET_PARAMS.list_presets, body);
        const library = p2PresetLibrary();
        const tag = typeof args.tag === "string" ? args.tag : null;
        const subject = typeof args.subject === "string" ? args.subject : null;
        const status = typeof args.status === "string" ? args.status : null;
        const presets = library.presets
          .filter((p) => tag === null || p.tags.some((x) => x === tag))
          .filter((p) => subject === null || p.suitable.some((x) => x.indexOf(subject) >= 0))
          .filter((p) => status === null || p.status === status)
          .map((p) => p2PresetSummary(p));
        return json({ ok: true, presets, count: presets.length,
                      library_version: library.version,
                      library_source: library.source, server: false });
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
    }

    if (path === "/api/tools/get_preset" && !__csClientMode()) {
      try {
        const args = p2PresetSchemaCheck("get_preset", P2_PRESET_PARAMS.get_preset, body);
        const preset = p2FindPreset(String(args.preset_id));
        const expanded = p2ExpandPreset(preset, 1.0, {}, true);
        return json({ ok: true, preset, expanded_default: expanded, server: false });
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
    }

    if (path === "/api/tools/preview_preset" && !__csClientMode()) {
      try {
        const args = p2PresetSchemaCheck("preview_preset", P2_PRESET_PARAMS.preview_preset, body);
        const preset = p2FindPreset(String(args.preset_id));
        const parsed = p2ParsePresetExpandArgs(preset, args);
        const ops = p2ExpandPreset(preset, parsed.strength, parsed.knobs, parsed.includeCorrection);
        for (const op of ops) p2PresetKind(op);
        if (Object.prototype.hasOwnProperty.call(args, "render")) {
          const render = p2PresetParseRender(args);
          const layerId = args.layer_id;
          if (typeof layerId !== "string" || !layerId.trim()) {
            p2PresetBad("preview_preset 的 render 需要 layer_id（源图层）");
          }
          const scaleNotes = p2PresetScaleNotes(ops);
          return await p2PresetRenderPreview(preset, ops, layerId, render, scaleNotes);
        }
        return json({
          ok: true,
          preset_id: preset.id, name_zh: preset.name_zh, status: preset.status,
          strength: parsed.strength, include_correction: parsed.includeCorrection,
          ops, op_count: ops.length,
          notes: "只展开不落成、不渲染；落成请用 apply_preset（同一展开口径）",
          preset_notes: preset.notes, server: false,
        });
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
    }

    if (path === "/api/tools/apply_preset" && !__csClientMode()) {
      try {
        const args = p2PresetSchemaCheck("apply_preset", P2_PRESET_PARAMS.apply_preset, body);
        const preset = p2FindPreset(String(args.preset_id));
        const layerId = String(args.layer_id);
        const parsed = p2ParsePresetExpandArgs(preset, args);
        const ops = p2ExpandPreset(preset, parsed.strength, parsed.knobs, parsed.includeCorrection);
        if (!ops.length) {
          p2PresetBad(`预设「${preset.id}」展开为空（include_correction=${parsed.includeCorrection} 而风格段没有操作）⇒ 库数据非法`);
        }
        const rows0 = await atomsOf(handle, doc);
        const neutral0 = p2Neutralized(rows0);
        const layers = p2PresetLayers(rows0, neutral0);
        if (!layers.has(layerId)) p2PresetGone(`图层 ${layerId} 不存在`, layerId);
        const slots = new Map();
        for (const op of ops) {
          const effectKey = p2PresetKind(op) === "filter" ? "filter_name" : "adjustment_type";
          const slot = p2PresetSlot(rows0, layers, neutral0, op.object_id);
          slots.set(op.object_id, slot);
          if (slot.slot === "tombstoned") {
            const ownerLayer = typeof slot.view.layer_id === "string" ? slot.view.layer_id : "";
            if (ownerLayer !== layerId && layers.has(ownerLayer) && layers.get(ownerLayer).alive) {
              p2PresetBad(`对象 ${op.object_id} 已被删除且属于图层 ${ownerLayer}（它还在），`
                + `与预设要落的图层 ${layerId} 不一致，拒绝复活；请先 restore_object 恢复后移层，或换图层/文档`);
            }
          }
          if (slot.slot === "tombstoned" || slot.slot === "alive") {
            const existing = slot.view;
            if (existing.type !== op.kind) {
              p2PresetBad(`对象 ${op.object_id} 已存在但不是${op.kind}对象`
                + `（实际 ${p2PresetTypeNameDebug(existing.type)}），拒绝覆盖；请换图层/文档或先删除该对象`);
            }
            const raw = existing.data && typeof existing.data === "object"
              ? existing.data[effectKey] : undefined;
            const existingName = typeof raw === "string" ? raw : "";
            if (existingName !== op.type) {
              p2PresetBad(`对象 ${op.object_id} 已存在但效果是「${existingName}」，`
                + `与预设「${preset.id}」要落的「${op.type}」不一致，拒绝覆盖`);
            }
          }
        }
        let zCursor = p2DefaultZInLayer(rows0, layers, neutral0, layerId);
        const created = [], updated = [], revived = [];
        let lastSeq = null;
        for (const op of ops) {
          const slot = slots.get(op.object_id);
          const nameKey = op.kind === "filter" ? "filter_name" : "adjustment_type";
          if (slot.slot === "alive") {
            const landed = await p2PresetLand(await p2cUpdateEffect(op.kind, {
              object_id: op.object_id, params: op.params, opacity: 1.0,
            }));
            if (!landed.ok) return landed.response;
            updated.push(op.object_id);
            lastSeq = landed.body.seq;
            continue;
          }
          if (slot.slot === "tombstoned") {
            if (slot.cascade && slot.dead_by) {
              await putAtom(handle, doc, p2Envelope("revert", { target: slot.dead_by }));
            }
            for (const tid of slot.view.tombstone_ids) {
              if (neutral0.has(tid)) continue;
              await putAtom(handle, doc, p2Envelope("revert", { target: tid }));
            }
            const data = { ...(slot.view.data && typeof slot.view.data === "object" &&
                             !Array.isArray(slot.view.data) ? slot.view.data : {}) };
            data[nameKey] = op.type;
            data.params = op.params;
            data.opacity = 1.0;
            data.name = `preset:${preset.id}`;
            const ownerLayer = slot.cascade ? layerId : slot.view.layer_id;
            const seq = await putAtom(handle, doc, p2Envelope("supersede", {
              object_id: op.object_id, layer_id: ownerLayer, data,
            }));
            if (slot.cascade) {
              await putAtom(handle, doc, p2Envelope("tombstone", { layer_id: slot.view.layer_id }));
            }
            revived.push(op.object_id);
            lastSeq = seq;
            continue;
          }
          const landed = await p2PresetLand(await p2cAddEffect(op.kind, {
            layer_id: layerId, [nameKey]: op.type, params: op.params,
            object_id: op.object_id, name: `preset:${preset.id}`, opacity: 1.0,
            z_index: zCursor,
          }));
          if (!landed.ok) return landed.response;
          zCursor += 1;
          created.push(op.object_id);
          lastSeq = landed.body.seq;
        }
        return json({ ok: true, seq: lastSeq, server: false,
                      preset_id: preset.id, strength: parsed.strength,
                      include_correction: parsed.includeCorrection,
                      created_object_ids: created, updated_object_ids: updated,
                      revived_object_ids: revived,
                      revived: revived.length, created: created.length,
                      updated: updated.length, op_count: ops.length,
                      layer_id: layerId,
                      note: `已按同一展开口径落 ${ops.length} 笔到图层 ${layerId}：`
                        + `新建 ${created.length}／更新 ${updated.length}／复活 ${revived.length}` });
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
    }

    if (path === "/api/tools/erase") {
      const pl = (body && body.payload) || {};
      const d = (body && body.data) || {};
      const layerId = body.layer_id || pl.layer_id;
      const pts = Array.isArray(d.points) ? d.points : (Array.isArray(body.points) ? body.points : null);
      if (typeof layerId !== "string" || !layerId) {
        return json({ ok: false, error: "invalid_argument", error_code: "invalid_argument",
                      reason: "erase 需要 layer_id（服务端 require_str 同义）", server: false }, 400);
      }
      if (!pts || pts.length === 0) {
        return json({ ok: false, error: "invalid_argument", error_code: "invalid_argument",
                      reason: "erase 的 points 不能为空（服务端 require_non_empty_points 同义）", server: false }, 400);
      }
      const objectId = body.object_id || pl.object_id || ("obj_" + String(Date.now()));
      const data = Object.assign({}, d, {
        points: pts,
        size: d.size != null ? d.size : body.size,
        color: d.color != null ? d.color : (body.color ?? null),
      });
      const seq = await putAtom(handle, doc, {
        actor: "human:web",
        id: "01ERASE" + String(Date.now()).padStart(13, "0") + Math.random().toString(36).slice(2, 7),
        kind: "erase",
        payload: { object_id: objectId, layer_id: layerId, data },
        schema_version: 1,
        seq: 0,
        session: "session:web",
        timestamp: Date.now(),
        ...(typeof body.group_id === "string" ? { group_id: body.group_id } : {}),
      });
      return json({ ok: true, seq, server: false, object_id: objectId, layer_id: layerId,
                    note: "已在本地原子日志写入 erase 原子（折叠层按服务端语义把它归成 Retouch/erase 对象；get_log 可读）" });
    }

    if (path === "/api/tools/render_region") {
      const rrBool = (key) => {
        const value = body[key];
        if (value === undefined || value === null) return { value: false };
        if (typeof value !== "boolean") {
          return { err: p2Bad(key + " 必须是布尔值，得到 " + JSON.stringify(value)) };
        }
        return { value };
      };
      const rrInclude = rrBool("include_image");
      if (rrInclude.err) return rrInclude.err;
      const rrReturn = rrBool("return_image");
      if (rrReturn.err) return rrReturn.err;
      let rrMaxPx = null;
      if (body.max_px !== undefined && body.max_px !== null) {
        const raw = body.max_px;
        if (typeof raw !== "number" || !Number.isInteger(raw) || raw < 0) {
          return p2Bad("参数 max_px 必须是不小于 0 的整数（长边上限，钳到 1..=8192），得到 "
                       + JSON.stringify(raw));
        }
        rrMaxPx = Math.min(8192, Math.max(1, raw));
      }
      const rrWantsImage = rrInclude.value || rrReturn.value;
      if (__csClientMode()) {
        const layerWanted = (body && body.layer_id) || q.get("layer_id") || null;
        let heavy = !!layerWanted;
        if (!heavy) {
          try {
            const rows0 = await atomsOf(handle, doc);
            heavy = rows0.some((r) => __atomHeavy(r.atom));
          } catch (e) { heavy = false; }
        }
        if (heavy) {
          try {
            const init = {
              method: "POST",
              headers: { "content-type": "application/json" },
              body: JSON.stringify(body || {}),
            };
            if (typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function") {
              init.signal = AbortSignal.timeout(20000);
            }
            const res = await fetch(url.pathname + url.search, init);
            const text = await res.text();
            const src = res.headers.get("content-type") || "application/json";
            return new Response(text, {
              status: res.status,
              headers: { "content-type": src, "cache-control": "no-store",
                         "x-yanshi-source": "server-proxy-heavy" },
            });
          } catch (e) {
            return json({ ok: false, error: "needs_render", server: false,
                          reason: "heavy 像素需服务端出图，但代理失败：" +
                                  String((e && e.message) || e) });
          }
        }
      }
      const rawWantedTop = (body && body.raw === true) ||
                           q.get("raw") === "1" || q.get("raw") === "true";
      const hasRegionParam = q.get("x") != null || q.get("y") != null || q.get("w") != null || q.get("h") != null
                             || (body && body.region != null);
      const hasLayerParam = (q.get("layer_id") != null && q.get("layer_id") !== "")
                            || (body && typeof body.layer_id === "string" && body.layer_id.length > 0);
      const { readSnapshot } = await import("./store.js");
      const docMeta = await wrap(tx(handle, "docs", "readonly").get(doc));
      const head = docMeta?.seq ?? 0;
      let docW = Number(docMeta?.width || 0);
      let docH = Number(docMeta?.height || 0);
      if (hasRegionParam && (docW <= 0 || docH <= 0)) {
        const sizeRows = await atomsOf(handle, doc);
        const sz = p2cDocSize(sizeRows);
        docW = sz.w;
        docH = sz.h;
      }
      const reqRx = Number(q.get("x") ?? (body && body.region && body.region.x) ?? 0);
      const reqRy = Number(q.get("y") ?? (body && body.region && body.region.y) ?? 0);
      const reqRw = Number(q.get("w") ?? (body && body.region && body.region.w) ?? docW);
      const reqRh = Number(q.get("h") ?? (body && body.region && body.region.h) ?? docH);
      const regionCoversFull = docW > 0 && docH > 0
        && Math.floor(reqRx) === 0 && Math.floor(reqRy) === 0
        && Math.ceil(reqRw) >= docW && Math.ceil(reqRh) >= docH;
      const canUseFullPngSnapshot = !rrWantsImage && !rawWantedTop && !hasLayerParam && !q.get("probe")
        && (!hasRegionParam || regionCoversFull);
      const expected = Number(q.get("seq") ?? head);
      try { window.__expectedSeq = expected; window.__headSeq = head; } catch (e) {}
      if (canUseFullPngSnapshot) {
        const snap = await readSnapshot(handle, doc, expected);
        if (snap && snap.bytes) {
          return new Response(snap.bytes, {
            status: 200,
            headers: { "content-type": "image/png", "cache-control": "no-store", "x-yanshi-source": "local-snapshot" },
          });
        }
      }
      try {
        return await withKernel(doc, async () => {
          const { entry } = await p2cKernelFor();
          const k = entry.k;
          const atoms = await atomsOf(handle, doc);
          var foldResult = k.load_atoms_json(JSON.stringify(atoms.map((r) => r.atom)));
          lastFold = String(foldResult || "");
          try { window.__lastFold = lastFold; } catch (e) { /* 非浏览器环境（node 判据）=> 忽略 ✓ */ }
          const want = {
            x: Number(q.get("x") ?? (body.region && body.region.x) ?? 0),
            y: Number(q.get("y") ?? (body.region && body.region.y) ?? 0),
            w: Number(q.get("w") ?? (body.region && body.region.w) ?? entry.w),
            h: Number(q.get("h") ?? (body.region && body.region.h) ?? entry.h),
          };
          const box = {
            x: Math.max(0, Math.min(want.x, entry.w)),
            y: Math.max(0, Math.min(want.y, entry.h)),
            w: Math.max(1, Math.min(want.w, entry.w - Math.max(0, want.x))),
            h: Math.max(1, Math.min(want.h, entry.h - Math.max(0, want.y))),
          };
          const rawWanted = (body && body.raw === true) ||
                            q.get("raw") === "1" || q.get("raw") === "true";
          if (rawWanted && !rrWantsImage) {
            const bw = Math.ceil(box.w);
            const bh = Math.ceil(box.h);
            const rgba = k.render_region_rgba(Math.floor(box.x), Math.floor(box.y), bw, bh);
            const need = bw * bh * 4;
            if (!rgba || rgba.length < need) {
              return json({ ok: false, error: "needs_render", server: false,
                            reason: "内核未产出 RGBA 字节",
                            atom_count: atoms.length,
                            got: rgba ? rgba.length : 0, need });
            }
            return new Response(rgba, {
              status: 200,
              headers: { "content-type": "application/octet-stream",
                         "cache-control": "no-store",
                         "x-yanshi-source": "local-kernel-rgba" },
            });
          }
          const outX = Math.floor(box.x), outY = Math.floor(box.y);
          const outW = Math.ceil(box.w), outH = Math.ceil(box.h);
          if (rrWantsImage) {
            const rgba = k.render_region_rgba(outX, outY, outW, outH);
            const need = outW * outH * 4;
            if (!rgba || rgba.length < need) {
              return json({ ok: false, error: "needs_render", server: false,
                            reason: "内核未产出 RGBA 字节", atom_count: atoms.length,
                            got: rgba ? rgba.length : 0, need });
            }
            const full = rgba instanceof Uint8Array ? rgba : new Uint8Array(rgba);
            let imageBytes = await encodePngRgba(outW, outH, full);
            let imageW = outW, imageH = outH;
            const cap = rrMaxPx === null ? 512 : rrMaxPx;
            if (outW > cap || outH > cap) {
              const ratio = cap / Math.max(outW, outH);
              imageW = Math.max(1, Math.round(outW * ratio));
              imageH = Math.max(1, Math.round(outH * ratio));
              const small = p2cResampleBilinear(full, outW, outH, imageW, imageH);
              if (small) {
                imageBytes = await encodePngRgba(imageW, imageH, small);
              } else {
                imageW = outW; imageH = outH;
              }
            }
            const preview = { ok: true, server: false, region: box,
                              width: outW, height: outH, mime_type: "image/png",
                              bytes: imageBytes.length,
                              image: { mime_type: "image/png", data: p2cB64(imageBytes),
                                       width: imageW, height: imageH } };
            if (imageW !== outW || imageH !== outH) {
              preview.scaled_from = [outW, outH];
              preview.max_px = cap;
              preview.scaled_note = "原区域 " + outW + "×" + outH + " 超过 max_px=" + cap
                + " ⇒ 已**自动缩小**到 " + imageW + "×" + imageH + " 内嵌；要看原尺寸请传 max_px="
                + Math.max(outW, outH);
            }
            return json(preview);
          }
          const png = k.render_region_png(Math.floor(box.x), Math.floor(box.y), Math.ceil(box.w), Math.ceil(box.h));
          try { window.__renderAtoms = atoms.length; } catch (e) {}
          if (!png || png.length === 0) {
            let info = "";
            try { info = k.render_region_info(Math.floor(box.x), Math.floor(box.y),
                                             Math.ceil(box.w), Math.ceil(box.h)); } catch (e) { info = "info 亦失败：" + e; }
            return json({ ok: false, error: "needs_render", reason: "内核未产出字节",
                          fold_result: String(foldResult || "").slice(0, 500),
                          atom_count: atoms.length,
                          kernel_info: (() => { try { return JSON.parse(info); } catch { return String(info).slice(0, 600); } })(),
                          server: false });
          }
          if (q.get("probe")) {
            let meta = "";
            try { meta = k.render_region_info(box.x, box.y, box.w, box.h); } catch (e) { meta = "info 失败：" + e; }
            return json({ ok: true, probe: true, fold: String(foldResult || "").slice(0, 300),
                          info: String(meta).slice(0, 700),
                          atom_count: atoms.length, region: box });
          }
          const seqRendered = atoms.length ? atoms[atoms.length - 1].seq : 0;
          const isFullCanvas = Math.floor(box.x) === 0 && Math.floor(box.y) === 0
                               && Math.ceil(box.w) === entry.w && Math.ceil(box.h) === entry.h;
          const snapWritten = (canUseFullPngSnapshot && isFullCanvas)
            ? await writeSnapshot(handle, doc, seqRendered, { bytes: png })
            : false;
          try { window.__snapSeq = seqRendered; window.__snapAt = Date.now(); window.__snapWritten = snapWritten; } catch (e) {}
          return new Response(png, {
            status: 200,
            headers: { "content-type": "image/png", "cache-control": "no-store",
                       "x-yanshi-source": "local-kernel",
                       "x-yanshi-snapshot": snapWritten ? "written" : "skipped" },
          });
        });
      } catch (err) {
        return json({ ok: false, error: "needs_render",
                      reason: "本地内核不可用：" + String((err && err.message) || err),
                      server: false });
      }
      return json({
        ok: false,
        error: "needs_render",
        reason: "本地快照缺失或已过期（序号／格式不匹配）",
        snapshot_seq: expected,
        render_backend: await detectBackend(),
        server: false,
      });
    }

    if (path === "/api/tools/begin_changeset") {
      if (p2bOpen.has(p2bOpenKey)) {
        const cur = p2bOpen.get(p2bOpenKey);
        return json({ ok: false, error: "changeset_already_open", endpoint: path, server: false,
                      reason: "本会话已经有一个打开的" + (cur.transaction ? "事务" : "变更集") +
                              "（" + cur.changeset_id + "）：先 commit_changeset / abort_changeset 收尾" }, 409);
      }
      const changesetId = p2Ulid();
      p2bOpen.set(p2bOpenKey, { changeset_id: changesetId, transaction: false });
      return json({ ok: true, changeset_id: changesetId, open: true, server: false,
                    note: "此后本会话经本地层写入的原子都会带上该 changeset_id（落笔／atoms 直写／P2b 自身）" });
    }
    if (path === "/api/tools/commit_changeset") {
      const cur = p2bOpen.get(p2bOpenKey);
      if (!cur) {
        return json({ ok: false, error: "no_open_changeset", endpoint: path, server: false,
                      reason: "本会话没有打开的变更集（先 begin_changeset）" }, 409);
      }
      p2bOpen.delete(p2bOpenKey);
      const atoms = await p2bChangesetAtomCount(cur.changeset_id);
      return json({ ok: true, changeset_id: cur.changeset_id, atoms, open: false, server: false,
                    note: "原子保留，只是此后不再并入该变更集" });
    }
    if (path === "/api/tools/abort_changeset") {
      const cur = p2bOpen.get(p2bOpenKey);
      if (!cur) {
        return json({ ok: false, error: "no_open_changeset", endpoint: path, server: false,
                      reason: "本会话没有打开的变更集（先 begin_changeset）" }, 409);
      }
      p2bOpen.delete(p2bOpenKey);
      const r = await p2bRevertChangeset(cur.changeset_id);
      return json({ ok: true, changeset_id: cur.changeset_id, reverted: r.reverted,
                    revert_changeset_id: r.revert_changeset_id, open: false, server: false,
                    note: "放弃 = 整体撤销（append-only：原子保留历史，撤销的每条 revert 原子都进日志）" });
    }
    if (path === "/api/tools/revert_changeset") {
      const changesetId = (body && body.changeset_id) || q.get("changeset_id") || null;
      if (!changesetId) return p2bBad("需要 changeset_id（要撤销的变更集 id）", "missing_changeset_id");
      const found = await p2bChangesetAtomCount(changesetId);
      if (found === 0) {
        return json({ ok: false, error: "changeset_not_found", endpoint: path, server: false,
                      reason: "变更集 " + changesetId + " 不存在（日志里没有属于它的原子）" }, 404);
      }
      const r = await p2bRevertChangeset(changesetId);
      return json({ ok: true, changeset_id: changesetId, reverted: r.reverted,
                    targets: r.targets, revert_changeset_id: r.revert_changeset_id, server: false });
    }
    if (path === "/api/tools/get_changesets") {
      const limitArg = p2Count((body && body.limit) ?? q.get("limit"), "limit");
      if (limitArg.error) return limitArg.error;
      const limit = Math.min(1000, Math.max(1, Math.floor(limitArg.value !== undefined ? limitArg.value : 100)));
      const rows = await atomsOf(handle, doc);
      const order = [], grouped = new Map();
      for (const r of rows) {
        const a = r.atom || {};
        const cid = a.changeset_id;
        if (!cid) continue;
        if (!grouped.has(cid)) { grouped.set(cid, []); order.push(cid); }
        grouped.get(cid).push({ seq: r.seq, id: a.id || null, kind: a.kind || null });
      }
      const changesets = order.reverse().slice(0, limit).map((cid) => {
        const atoms = grouped.get(cid);
        return { changeset_id: cid, atoms: atoms.length,
                 first_seq: atoms[0].seq, last_seq: atoms[atoms.length - 1].seq,
                 kinds: atoms.map((x) => x.kind) };
      });
      return json({ ok: true, changesets, count: changesets.length, server: false,
                    derived_from: "atoms",
                    note: "按原子封套的 changeset_id 聚合；没有 changeset_id 的原子不计入" });
    }

    if (path === "/api/tools/checkpoint") {
      let args;
      try {
        args = p2PresetSchemaCheck("checkpoint", [
          { name: "name", kind: "string", required: false },
          { name: "message", kind: "string", required: false },
        ], body);
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
      const checkpointId = "ckpt_" + p2Ulid();
      const name = args.name != null ? args.name : checkpointId;
      const anchorSeq = await p2bHeadSeq();
      const payload = { checkpoint_id: checkpointId, name, anchor_seq: anchorSeq };
      if (args.message != null) payload.message = args.message;
      const atom = p2bAtom("checkpoint", payload);
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, checkpoint_id: checkpointId,
                    name, anchor_seq: anchorSeq, snapshot_id: null, server: false,
                    note: "检查点即原子日志里的 checkpoint 原子；本地不生成检查点快照 ⇒ snapshot_id 恒为 null" });
    }
    if (path === "/api/tools/get_checkpoints") {
      const rows = p2StateWindow(await atomsOf(handle, doc));
      const suppressed = p2Neutralized(rows);
      const byId = new Map();
      for (const r of rows) {
        const a = (r && r.atom) || {};
        if (a.kind !== "checkpoint" && a.kind !== "create_checkpoint") continue;
        if (suppressed.has(a.id)) continue;
        const pl = a.payload || {};
        const id = typeof pl.checkpoint_id === "string" ? pl.checkpoint_id : ("ckpt_" + a.id);
        const cp = { checkpoint_id: id,
                     name: typeof pl.name === "string" ? pl.name : id,
                     created_by: a.actor != null ? a.actor : null,
                     message: typeof a.message === "string" ? a.message : null,
                     anchor_seq: typeof pl.anchor_seq === "number" ? pl.anchor_seq : r.seq,
                     snapshot_id: typeof pl.snapshot_id === "string" ? pl.snapshot_id : null };
        byId.set(id, cp);
      }
      const checkpoints = [...byId.values()].sort((a, b) =>
        a.checkpoint_id < b.checkpoint_id ? -1 : a.checkpoint_id > b.checkpoint_id ? 1 : 0);
      return json({ ok: true, checkpoints, count: checkpoints.length, server: false,
                    derived_from: "atoms",
                    note: "从原子日志推导；六个键与服务端一致，缺值给 null（本地不生成检查点快照）" });
    }
    if (path === "/api/tools/restore_checkpoint") {
      let args;
      try {
        args = p2PresetSchemaCheck("restore_checkpoint",
          [{ name: "checkpoint_id", kind: "string", required: true }], body);
      } catch (error) { const r = p2PresetResponse(error); if (r) return r; throw error; }
      const checkpointId = args.checkpoint_id;
      const rows = await atomsOf(handle, doc);
      if (!p2FindCheckpointAtom(rows, checkpointId)) {
        return p2Missing("检查点 " + checkpointId + " 不存在");
      }
      const atom = p2Envelope("declare_head", {
        base: { type: "checkpoint", id: checkpointId }, reason: "restore_checkpoint",
      });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, head: seq, dirty_kind: "full", server: false,
                    note: "已写入 declare_head 原子（求值起点跳到检查点）；之后的派生视图只含该检查点之后的状态" });
    }

    if (path === "/api/tools/suggest") {
      try {
        const patch = body && body.patch;
        if (!Array.isArray(patch) || patch.length === 0)
          return p2bBad("patch 必须是非空数组", "invalid_patch");
        if (patch.length > 64)
          return p2bBad("patch 步骤过多（" + patch.length + " > 64）", "invalid_patch");
        for (let i = 0; i < patch.length; i++) {
          const step = patch[i];
          if (!step || typeof step !== "object" || Array.isArray(step))
            return p2bBad("patch[" + i + "] 必须是对象", "invalid_patch");
          if (typeof step.tool !== "string" || !step.tool.trim())
            return p2bBad("patch[" + i + "] 缺少 tool（非空字符串）", "invalid_patch");
          if (step.arguments !== undefined &&
              (typeof step.arguments !== "object" || step.arguments === null || Array.isArray(step.arguments)))
            return p2bBad("patch[" + i + "] 的 arguments 必须是对象", "invalid_patch");
        }
        let priority = 5;
        if (body.priority !== undefined && body.priority !== null) {
          priority = Number(body.priority);
          if (!Number.isInteger(priority) || priority < 0 || priority > 9)
            return p2bBad("priority 必须在 0..9 内，得到 " + body.priority, "invalid_priority");
        }
        const annotationId = body.annotation_id != null ? String(body.annotation_id) : null;
        const atom = p2bAtom("suggest", { patch, annotation_id: annotationId,
                                          summary: body.summary != null ? String(body.summary) : null,
                                          priority });
        const seq = await putAtom(handle, doc, atom);
        let linked = false;
        if (annotationId) {
          const st = p2bAnnLoad();
          const cur = p2bAnnLatest(st, annotationId);
          st.versions[annotationId].push({ ...cur, suggestion_id: atom.id,
                                           updated_at: Date.now(), revision: cur.revision + 1 });
          p2bAnnSave();
          linked = true;
        }
        return json({ ok: true, suggestion_id: atom.id, seq, steps: patch.length, priority,
                      annotation_id: annotationId, annotation_linked: linked, server: false,
                      note: "suggest 原子是协作原子：不产生状态效果，只进日志（list_suggestions 从日志推导状态）" });
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/accept_suggestion") {
      try {
        const bad = p2ValidateArgsFor("accept_suggestion", body);
        if (bad) return p2ToolFailure(400, bad.code, bad.detail);
        const r = await p2bAcceptOne(body.suggestion_id);
        return json(r.body, r.status);
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/accept_suggestions") {
      try {
        const bad = p2ValidateArgsFor("accept_suggestions", body);
        if (bad) return p2ToolFailure(400, bad.code, bad.detail);
        const ids = body.suggestion_ids;
        if (ids.length === 0)
          return p2ToolFailure(400, "invalid_argument", "suggestion_ids 不能为空");
        if (ids.length > 64)
          return p2ToolFailure(400, "invalid_argument",
            "一次最多接受 64 条建议（收到 " + ids.length + "）");
        const results = [];
        let accepted = 0;
        for (const value of ids) {
          if (typeof value !== "string") {
            results.push({ suggestion_id: value, ok: false, error: "id 必须是字符串" });
            continue;
          }
          const r = await p2bAcceptOne(value);
          if (r.ok) {
            accepted += 1;
            results.push({ suggestion_id: value, ok: true,
                           applied_atom_ids: r.body.applied_atom_ids,
                           resolved_annotations: r.body.resolved_annotations });
          } else {
            results.push({ suggestion_id: value, ok: false,
                           error_code: r.body.error_code,
                           detail: r.body.context ? r.body.context.detail : r.body.reason });
          }
        }
        return json({ ok: true, results, accepted, failed: results.length - accepted,
                      pending_annotations: 0, server: false });
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/reject_suggestion") {
      try {
        const r = await p2bRejectOne((body && body.suggestion_id) != null ? String(body.suggestion_id) : null,
                                     body && body.reason != null ? String(body.reason) : "");
        return json(r.body, r.status);
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/reject_suggestions") {
      try {
        const ids = body && body.suggestion_ids;
        if (!Array.isArray(ids) || ids.length === 0)
          return p2bBad("suggestion_ids 不能为空", "invalid_argument");
        if (ids.length > 64)
          return p2bBad("一次最多拒绝 64 条建议（收到 " + ids.length + "）", "invalid_argument");
        const reason = body.reason != null ? String(body.reason) : "";
        const results = [];
        let rejected = 0;
        for (const v of ids) {
          if (typeof v !== "string") {
            results.push({ suggestion_id: v, ok: false, error: "id 必须是字符串" });
            continue;
          }
          const r = await p2bRejectOne(v, reason);
          results.push({ suggestion_id: v, ok: r.ok,
                         already_rejected: r.body.already_rejected === true,
                         rejected_annotations: r.body.rejected_annotations || [],
                         ...(r.ok ? {} : { error_code: r.body.error, detail: r.body.reason }) });
          if (r.ok) rejected++;
        }
        return json({ ok: true, results, rejected, failed: results.length - rejected, server: false });
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/list_suggestions") {
      const argOf = (k) => (body && body[k] != null ? body[k] : q.get(k));
      const statusFilter = argOf("status") != null ? String(argOf("status")) : null;
      if (statusFilter && ["pending", "accepted", "rejected"].indexOf(statusFilter) < 0)
        return p2bBad("status 只能是 pending/accepted/rejected，得到 " + statusFilter, "invalid_status");
      const sinceArg = p2Count(argOf("since_seq"), "since_seq");
      if (sinceArg.error) return sinceArg.error;
      const sugLimitArg = p2Count(argOf("limit"), "limit");
      if (sugLimitArg.error) return sugLimitArg.error;
      const offsetArg = p2Count(argOf("offset"), "offset");
      if (offsetArg.error) return offsetArg.error;
      const since = sinceArg.value !== undefined ? sinceArg.value : 0;
      const limit = Math.min(500, Math.max(1, Math.floor(sugLimitArg.value !== undefined ? sugLimitArg.value : 50)));
      const offset = offsetArg.value !== undefined ? offsetArg.value : 0;
      const rows = await atomsOf(handle, doc);
      const accepted = new Set(), rejected = new Map();
      for (const r of rows) {
        const a = r.atom || {}, pl = a.payload || {};
        const t = pl.target_atom_id;
        if (typeof t !== "string") continue;
        if (a.kind === "accept_suggestion") accepted.add(t);
        else if (a.kind === "reject_suggestion")
          rejected.set(t, pl.reason != null ? String(pl.reason) : "");
      }
      const suggestions = [];
      for (const r of rows) {
        const a = r.atom || {};
        if (a.kind !== "suggest" || !(r.seq > since)) continue;
        const pl = a.payload || {};
        const status = accepted.has(a.id) ? "accepted" : (rejected.has(a.id) ? "rejected" : "pending");
        if (statusFilter && status !== statusFilter) continue;
        suggestions.push({ suggestion_id: a.id, seq: r.seq, actor: a.actor != null ? a.actor : null,
                           annotation_id: pl.annotation_id != null ? pl.annotation_id : null,
                           summary: pl.summary != null ? pl.summary : null,
                           priority: pl.priority != null ? pl.priority : 5,
                           patch: pl.patch != null ? pl.patch : null,
                           status, reason: rejected.get(a.id) || "" });
      }
      suggestions.sort((x, y) => (y.priority - x.priority) || (x.seq - y.seq));
      const total = suggestions.length;
      const pending = suggestions.filter((s) => s.status === "pending").length;
      const conflicts = [];
      const pend = suggestions.filter((s) => s.status === "pending" && Array.isArray(s.patch));
      for (let i = 0; i < pend.length; i++)
        for (let j = i + 1; j < pend.length; j++) {
          const why = p2bScopesConflict(pend[i].patch, pend[j].patch);
          if (why) conflicts.push({ suggestion_id: pend[i].suggestion_id,
                                    conflicts_with: pend[j].suggestion_id, reason: why });
        }
      return json({ ok: true, suggestions: suggestions.slice(offset, offset + limit),
                    conflicts, pending, total, offset, limit, since_seq: since,
                    server: false, derived_from: "atoms",
                    conflicts_note: "冲突检测与服务端同口径（suggestion_scope ＋ scopes_conflict）："
                      + "整文档／整层级／同对象／区域相交" });
    }
    if (path === "/api/tools/preview_suggestion") {
      try {
        const bad = p2ValidateArgsFor("preview_suggestion", body);
        if (bad) return p2ToolFailure(400, bad.code, bad.detail);
        const suggestionId = typeof body.suggestion_id === "string" ? body.suggestion_id : null;
        let patch;
        if (Object.prototype.hasOwnProperty.call(body, "patch")) {
          if (!Array.isArray(body.patch))
            return p2ToolFailure(400, "invalid_argument", "patch 必须是数组");
          patch = body.patch;
        } else {
          if (suggestionId === null)
            return p2ToolFailure(400, "invalid_argument", "需要 suggestion_id 或 patch");
          const all = await atomsOf(handle, doc);
          const atom = all.map((r) => r.atom).find((a) => a && a.id === suggestionId);
          if (!atom) return p2ToolFailure(404, "reference_not_found", "建议 " + suggestionId + " 不在日志中");
          if (atom.kind !== "suggest")
            return p2ToolFailure(400, "invalid_argument", suggestionId + " 不是建议（suggest）原子");
          const stored = (atom.payload || {}).patch;
          patch = Array.isArray(stored) ? stored : [];
        }
        const rows = await atomsOf(handle, doc);
        const knownLayers = new Set(p2cState(rows).layers.map((layer) => layer.layer_id));
        const knownObjects = new Set(
          p2ObjectSummaries(rows, { includeHidden: true }).map((object) => object.object_id));
        const steps = [];
        let invalid = 0, aggregateAffects = "none", aggregateRegion = null;
        for (let index = 0; index < patch.length; index++) {
          const step = patch[index];
          const isObject = step && typeof step === "object" && !Array.isArray(step);
          const tool = isObject && typeof step.tool === "string" ? step.tool : "";
          const stepArgs = isObject && step.arguments !== undefined ? step.arguments : {};
          const { affects, region } = p2EstimateStepImpact(tool, stepArgs);
          const entry = {
            index, tool, class: p2ToolClass(tool), affects,
            estimated_region: region ? [region.x, region.y, region.w, region.h] : null,
            layer_id: isObject && stepArgs && typeof stepArgs === "object"
              && stepArgs.layer_id !== undefined ? stepArgs.layer_id : null,
            object_id: isObject && stepArgs && typeof stepArgs === "object"
              && stepArgs.object_id !== undefined ? stepArgs.object_id : null,
          };
          if (affects === "document") aggregateAffects = "document";
          else if (affects === "layer" && aggregateAffects !== "document") aggregateAffects = "layer";
          else if (affects === "region" && aggregateAffects === "none") aggregateAffects = "region";
          if (region) {
            aggregateRegion = aggregateRegion ? p2BboxUnion(aggregateRegion, region) : region;
          }
          const error = p2CheckSingleStep(tool, stepArgs, knownLayers, knownObjects);
          if (error) {
            invalid += 1;
            entry.valid = false;
            entry.error = p2DebugOptionString(error.detail);
          } else {
            entry.valid = true;
          }
          steps.push(entry);
        }
        return json({
          ok: true, // **∴ 服务端信封也有 `ok:true` ✓**（**其他本地端点同 ✓**）
          suggestion_id: suggestionId, steps, total_steps: patch.length, invalid_steps: invalid,
          applicable: invalid === 0 && patch.length > 0,
          estimated_dirty: aggregateAffects,
          estimated_region: aggregateRegion
            ? [aggregateRegion.x, aggregateRegion.y, aggregateRegion.w, aggregateRegion.h] : null,
          notes: "静态检查：工具存在性、mutating、参数形状与效果类取值范围；"
            + "个别工具的运行期限制（如外扩上限）在应用时最终判定",
          server: false,
          local_replay_note: "本地接受时会按序重放这些步骤；本地尚未实现的工具会在接受时如实报错并回滚"
            + "（预检本身与服务端同口径，不按本地实现裁剪）",
        });
      } catch (e) { return p2bCatch(e, path); }
    }

    if (path === "/api/tools/create_annotation") {
      try {
        const type = body && body.type != null ? String(body.type) : null;
        if (P2B_ANN_TYPES.indexOf(type) < 0)
          p2bFail(400, "invalid_annotation_type",
                  "type 必须是 " + P2B_ANN_TYPES.join("|") + "，得到 " + (body && body.type));
        const intent = body && body.intent != null ? String(body.intent) : null;
        if (P2B_ANN_INTENTS.indexOf(intent) < 0)
          p2bFail(400, "invalid_annotation_intent",
                  "intent 必须是 " + P2B_ANN_INTENTS.join("|") + "，得到 " + (body && body.intent));
        const target = p2bAnnTarget(body && body.target);
        const now = Date.now();
        const id = "ann_local_" + now.toString(36) + Math.floor(Math.random() * 2176782336).toString(36);
        const ann = { id, doc_id: doc, actor: body.actor != null ? String(body.actor) : "human:web",
                      head_seq: await p2bHeadSeq(), type, target,
                      content: body.content != null ? String(body.content) : "",
                      intent, status: "pending",
                      created_at: now, updated_at: now, revision: 0 };
        if (body.suggestion_id != null) ann.suggestion_id = String(body.suggestion_id);
        const st = p2bAnnLoad();
        st.order.push(id); st.versions[id] = [ann]; p2bAnnSave();
        return json({ ok: true, annotation_id: id, pending: p2bAnnPending(st),
                      head_seq: ann.head_seq, channel: p2bAnnChannel(), server: false,
                      annotation: ann,
                      note: "标注走独立通道（localStorage／内存），不进原子日志 —— 与服务端设计同形" });
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/update_annotation") {
      try {
        const id = body && body.annotation_id != null ? String(body.annotation_id) : null;
        if (!id) p2bFail(400, "missing_annotation_id", "需要 annotation_id");
        let intent = null;
        if (body.intent !== undefined && body.intent !== null) {
          intent = String(body.intent);
          if (P2B_ANN_INTENTS.indexOf(intent) < 0)
            p2bFail(400, "invalid_annotation_intent",
                    "intent 必须是 " + P2B_ANN_INTENTS.join("|") + "，得到 " + body.intent);
        }
        let reopen = false;
        if (body.status !== undefined && body.status !== null) {
          if (String(body.status) !== "pending")
            p2bFail(400, "invalid_status",
                    "update_annotation 的 status 只支持 pending（重开），得到 " + body.status +
                    "；解决／拒绝请用 resolve_annotation / reject_annotation");
          reopen = true;
        }
        const st = p2bAnnLoad();
        const cur = p2bAnnLatest(st, id);
        const next = { ...cur,
                       content: body.content !== undefined && body.content !== null
                                ? String(body.content) : cur.content,
                       intent: intent != null ? intent : cur.intent,
                       status: reopen ? "pending" : cur.status,
                       updated_at: Date.now(), revision: cur.revision + 1 };
        if (reopen) { next.resolved_by = null; next.resolved_at = null; }
        st.versions[id].push(next); p2bAnnSave();
        return json({ ok: true, annotation: next, pending: p2bAnnPending(st),
                      channel: p2bAnnChannel(), server: false });
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/delete_annotation") {
      try {
        const id = body && body.annotation_id != null ? String(body.annotation_id) : null;
        if (!id) p2bFail(400, "missing_annotation_id", "需要 annotation_id");
        const st = p2bAnnLoad();
        const cur = p2bAnnLatest(st, id);
        const next = { ...cur, status: "rejected", content: "",
                       updated_at: Date.now(), revision: cur.revision + 1 };
        st.versions[id].push(next); p2bAnnSave();
        return json({ ok: true, annotation: next, channel: p2bAnnChannel(), server: false,
                      note: "删除即标记 rejected 并清空内容，历史保留（append-only）" });
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/get_annotation") {
      try {
        const id = (body && body.annotation_id) || q.get("annotation_id") || null;
        if (!id) p2bFail(400, "missing_annotation_id", "需要 annotation_id");
        const st = p2bAnnLoad();
        const ann = p2bAnnLatest(st, String(id));
        return json({ ok: true, annotation: ann, history: st.versions[String(id)],
                      channel: p2bAnnChannel(), server: false });
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/list_annotations") {
      try {
        const argOf = (k) => (body && body[k] != null ? body[k] : q.get(k));
        const fStatus = argOf("status") != null ? String(argOf("status")) : null;
        if (fStatus && P2B_ANN_STATUSES.indexOf(fStatus) < 0)
          p2bFail(400, "invalid_status",
                  "status 只能是 " + P2B_ANN_STATUSES.join("|") + "，得到 " + fStatus);
        const fActor = argOf("actor") != null ? String(argOf("actor")) : null;
        const fIntent = argOf("intent") != null ? String(argOf("intent")) : null;
        const fObjectId = argOf("object_id") != null ? String(argOf("object_id")) : null;
        const fSuggestionId = argOf("suggestion_id") != null ? String(argOf("suggestion_id")) : null;
        const st = p2bAnnLoad();
        const annotations = [];
        for (const id of st.order) {
          const vs = st.versions[id];
          if (!vs || !vs.length) continue;
          const a = vs[vs.length - 1];
          if (fStatus && a.status !== fStatus) continue;
          if (fActor && a.actor !== fActor) continue;
          if (fIntent && a.intent !== fIntent) continue;
          if (fObjectId && !(a.target && a.target.target === "object" && a.target.object_id === fObjectId)) continue;
          if (fSuggestionId && a.suggestion_id !== fSuggestionId) continue;
          annotations.push(a);
        }
        return json({ ok: true, annotations, count: annotations.length,
                      pending: p2bAnnPending(st), channel: p2bAnnChannel(), server: false });
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/resolve_annotation") {
      try {
        const id = body && body.annotation_id != null ? String(body.annotation_id) : null;
        if (!id) p2bFail(400, "missing_annotation_id", "需要 annotation_id");
        const atomId = body.atom_id != null ? String(body.atom_id) : null;
        const st = p2bAnnLoad();
        const ann = p2bAnnTransition(st, id, "resolved", atomId);
        p2bAnnSave();
        return json({ ok: true, annotation: ann, pending: p2bAnnPending(st),
                      channel: p2bAnnChannel(), server: false });
      } catch (e) { return p2bCatch(e, path); }
    }
    if (path === "/api/tools/reject_annotation") {
      try {
        const id = body && body.annotation_id != null ? String(body.annotation_id) : null;
        if (!id) p2bFail(400, "missing_annotation_id", "需要 annotation_id");
        const st = p2bAnnLoad();
        const ann = p2bAnnTransition(st, id, "rejected", null);
        p2bAnnSave();
        return json({ ok: true, annotation: ann, pending: p2bAnnPending(st),
                      channel: p2bAnnChannel(), server: false });
      } catch (e) { return p2bCatch(e, path); }
    }

    if (path === "/api/tools/list_stashes") {
      return json({ ok: false, error: "stash_unsupported", endpoint: path, server: false,
                    reason: "stash 是服务端的「悬空变更集」机制（同步冲突时产生，设计 12.4，FileStore 持久化）；" +
                            "PWA 本地没有 stash 的生产者与存储 ⇒ 如实 501，不报空表冒充「没有悬空变更集」。",
                    detail: "apply_stash / discard_stash 同样未实现" }, 501);
    }
    if (path === "/api/tools/apply_stash") {
      return json({ ok: false, error: "stash_unsupported", endpoint: path, server: false,
                    reason: "apply_stash 需先 validate_batch 校验、再把悬空原子强制提交到当前 HEAD（可能产生视觉错误，设计 12.4）；" +
                            "本地没有批量校验与提交 machinery，也没有 stash 可取 ⇒ 如实 501。",
                    detail: "stash 机制整体未在 PWA 本地实现" }, 501);
    }
    if (path === "/api/tools/discard_stash") {
      return json({ ok: false, error: "stash_unsupported", endpoint: path, server: false,
                    reason: "discard_stash 丢弃的是服务端的悬空变更集（FileStore 里的待重放原子）；" +
                            "本地没有 stash 存储 ⇒ 没有可丢弃的东西，如实 501。",
                    detail: "stash 机制整体未在 PWA 本地实现" }, 501);
    }

    if (path === "/api/tools/comment") {
      const text = body && body.text != null ? String(body.text) : "";
      if (!text) return p2bBad("需要 text（评论内容）", "missing_text");
      const payload = { text };
      if (body.target_atom != null) payload.target_atom = String(body.target_atom);
      if (body.object_id != null) payload.object_id = String(body.object_id);
      const atom = p2bAtom("comment", payload);
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, server: false,
                    note: "协作原子：不产生状态效果，只进日志" });
    }
    if (path === "/api/tools/list_comments") {
      const argOf = (k) => (body && body[k] != null ? body[k] : q.get(k));
      const sinceArg = p2Count(argOf("since_seq"), "since_seq");
      if (sinceArg.error) return sinceArg.error;
      const limitArg = p2Count(argOf("limit"), "limit");
      if (limitArg.error) return limitArg.error;
      const since = sinceArg.value !== undefined ? sinceArg.value : 0;
      const limit = Math.min(500, Math.max(1, limitArg.value !== undefined ? limitArg.value : 50));
      const fActor = argOf("actor") != null ? String(argOf("actor")) : null;
      const fObjectId = argOf("object_id") != null ? String(argOf("object_id")) : null;
      const rows = await atomsOf(handle, doc);
      const comments = [];
      for (const r of rows) {
        const a = r.atom || {};
        if (a.kind !== "comment" || !(r.seq > since)) continue;
        if (fActor && String(a.actor) !== fActor) continue;
        const pl = a.payload || {};
        if (fObjectId && (pl.object_id == null || String(pl.object_id) !== fObjectId)) continue;
        comments.push({ atom_id: a.id, seq: r.seq, actor: a.actor != null ? a.actor : null,
                        session: a.session != null ? a.session : null,
                        text: pl.text != null ? String(pl.text) : "",
                        target_atom: pl.target_atom != null ? pl.target_atom : null,
                        object_id: pl.object_id != null ? pl.object_id : null,
                        timestamp: a.timestamp != null ? a.timestamp : null });
      }
      const count = comments.length;
      const truncated = count > limit;
      const page = comments.slice(0, limit);
      const nextSince = page.length ? page[page.length - 1].seq : since;
      page.reverse();   // **页内仍按新的在前** ✓（既有显示语义不动 ⇒ 老前端不受影响 ✓）
      return json({ ok: true, comments: page, count, returned: page.length,
                    truncated, limit,
                    next_since: nextSince, server: false, derived_from: "atoms" });
    }

    if (path === "/api/tools/begin_transaction") {
      if (p2bOpen.has(p2bOpenKey)) {
        return json({ ok: false, error: "transaction_already_open", endpoint: path, server: false,
                      reason: "本会话已经有一个打开的变更集或事务：先 commit/abort 收尾" }, 409);
      }
      const changesetId = p2Ulid();
      p2bOpen.set(p2bOpenKey, { changeset_id: changesetId, transaction: true });
      return json({ ok: true, changeset_id: changesetId, transaction: true, server: false,
                    note: "本地事务 = 变更集分组：组内原子可作为一组撤销（revert_changeset）；" +
                          "写失败自动回滚（设计 777）本地未接 —— 本地写操作是单原子落盘，失败时在写日志前抛错" });
    }
    if (path === "/api/tools/commit_transaction") {
      const cur = p2bOpen.get(p2bOpenKey);
      if (!cur || !cur.transaction) {
        return json({ ok: false, error: "no_open_transaction", endpoint: path, server: false,
                      reason: "本会话没有打开的事务（先 begin_transaction）" }, 409);
      }
      p2bOpen.delete(p2bOpenKey);
      const atoms = await p2bChangesetAtomCount(cur.changeset_id);
      return json({ ok: true, changeset_id: cur.changeset_id, atoms, transaction: false, server: false,
                    note: "原子保留且同属一个变更集，可用 revert_changeset 整体撤销" });
    }

    if (path === "/api/tools/gradient_blend") {
      const pl = (body && body.payload) || {};
      const layerId = (body && body.layer_id) || pl.layer_id;
      const brush = (body && body.brush) || pl.brush;
      const size = (body && body.size) ?? pl.size;
      const from = (body && body.from) || pl.from;
      const to = (body && body.to) || pl.to;
      if (!layerId) return p2Bad("gradient_blend 缺少 layer_id");
      if (!brush) return p2Bad("gradient_blend 缺少 brush");
      if (typeof size !== "number" || !(size > 0)) return p2Bad("gradient_blend 的 size 必须是正数");
      if (!from || typeof from.x !== "number" || typeof from.y !== "number") {
        return p2Bad("gradient_blend 缺少 from（应为 {x, y, color}）");
      }
      if (!to || typeof to.x !== "number" || typeof to.y !== "number") {
        return p2Bad("gradient_blend 缺少 to（应为 {x, y, color}）");
      }
      const steps = Math.min(200, Math.max(2, Math.round(((body && body.steps) ?? pl.steps ?? 10))));
      const atom = p2Envelope("gradient_blend", {
        layer_id: layerId, brush, size, from, to, steps,
        smooth: !!((body && body.smooth) ?? pl.smooth),
      });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, seq, server: false, layer_id: layerId,
                    note: "已写入 gradient_blend 原子（内核重放时插值落笔）" });
    }

    if (path === "/api/tools/list_textures") {
      let idx = null;
      try {
        const idxRes = await fetch("/assets-index.json", { cache: "no-store" });
        if (idxRes.ok) idx = await idxRes.json();
      } catch (e) { idx = null; }
      if (!idx) {
        return json({ ok: false, error: "index_missing", server: false,
                      reason: "本部署没有可读的 /assets-index.json ⇒ 跑一次 scripts/pwa-sync-viewer.mjs" }, 501);
      }
      const list = Array.isArray(idx.texture) ? idx.texture : [];
      const textures = list.map((it) => {
        const dot = String(it.name).lastIndexOf(".");
        const format = dot >= 0 ? String(it.name).slice(dot + 1).toLowerCase() : "";
        return { name: it.name, bytes: it.bytes, source: "bundled", format,
                 usable: format === "png",
                 reason: format === "png" ? null : "内核只解 PNG（." + format + " 需转换）" };
      });
      return json({ ok: true, dir: "textures", count: textures.length, textures,
                    hint: "usable=true 的才能直接用；source=bundled 随包发布",
                    server: false });
    }

    if (path === "/api/tools/path_edit") {
      const pl = (body && body.payload) || {};
      const op = (body && body.op) || pl.op;
      const objectId = (body && body.object_id) || pl.object_id;
      const OPS = ["reverse", "close", "join", "merge", "split",
                   "convert_to_shape", "convert_to_path", "boolean"];
      if (!op || OPS.indexOf(op) < 0) {
        return p2Bad("path_edit 的 op 非法（可用：" + OPS.join("／") + "）");
      }
      if (!objectId) return p2Bad("path_edit 缺少 object_id");
      const atom = p2Envelope("path_edit", {
        op, object_id: objectId,
        ...(pl.at !== undefined ? { at: pl.at } : {}),
        ...(((body && body.params) || pl.params) ? { params: (body && body.params) || pl.params } : {}),
      });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, seq, server: false, op, object_id: objectId,
                    note: "已写入 path_edit 原子（内核重放时做几何运算）" });
    }

    if (path === "/api/tools/save_palette") {
      const pl = (body && body.payload) || {};
      const name = (body && body.name) || pl.name;
      const colors = (body && body.colors) || pl.colors;
      if (!name || typeof name !== "string") return p2Bad("save_palette 缺少 name");
      if (!Array.isArray(colors) || !colors.length) return p2Bad("save_palette 的 colors 不能为空");
      try {
        const key = "yanshi-palettes";
        const raw = localStorage.getItem(key);
        const all = raw ? JSON.parse(raw) : {};
        all[name] = { name, colors, saved_at: Date.now() };
        localStorage.setItem(key, JSON.stringify(all));
      } catch (e) {
        return json({ ok: false, error: "storage_unavailable", server: false,
                      reason: "localStorage 不可用：" + String((e && e.message) || e) }, 501);
      }
      return json({ ok: true, server: false, name, count: colors.length,
                    channel: "localStorage",
                    note: "已存入浏览器本地（localStorage）；服务端版会写成 .gpl 文件" });
    }

    function p2AnchorsFold(rows) {
      const neutral = p2Neutralized(rows);
      const anchors = new Map();
      for (const r of rows) {
        const a = (r && r.atom) || {};
        if (neutral.has(a.id)) continue;
        const pl = a.payload || {};
        if (a.kind === "set_anchor") {
          const name = typeof pl.name === "string" ? pl.name : "";
          if (!name) continue; // 服务端 precondition 拒空名 ⇒ 折叠对历史里的脏原子保持容错 ✓
          const x = Number(pl.x), y = Number(pl.y);
          if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
          const anchor = { x, y };
          if (typeof pl.note === "string") anchor.note = pl.note;
          anchors.set(name, anchor); // 同名覆盖 ✓（服务端 BTreeMap::insert ✓）
        } else if (a.kind === "delete_anchor") {
          anchors.delete(typeof pl.name === "string" ? pl.name : "");
        }
      }
      return anchors;
    }
    if (path === "/api/tools/set_anchor") {
      const pl = (body && body.payload) || {};
      const name = body.name ?? pl.name;
      const x = body.x ?? pl.x, y = body.y ?? pl.y;
      if (typeof name !== "string" || !name) return p2Bad("set_anchor 需要非空的 name");
      if (typeof x !== "number" || !Number.isFinite(x)) return p2Bad("set_anchor 需要数值 x");
      if (typeof y !== "number" || !Number.isFinite(y)) return p2Bad("set_anchor 需要数值 y");
      const payload = { name, x, y };
      const note = body.note ?? pl.note;
      if (typeof note === "string") payload.note = note; // **∴ 与服务端同 ✓**：note 可选，不给就不写键 ✓
      const atom = p2Envelope("set_anchor", payload);
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, head: seq, name, server: false,
                    note: "已写入 set_anchor 原子（同名覆盖；随日志持久，跨会话不漂移）" });
    }
    if (path === "/api/tools/get_anchors") {
      const anchors = p2AnchorsFold(await atomsOf(handle, doc));
      return json({ ok: true, anchors: Object.fromEntries(anchors), count: anchors.size, server: false });
    }
    if (path === "/api/tools/delete_anchor") {
      const pl = (body && body.payload) || {};
      const name = body.name ?? pl.name;
      if (typeof name !== "string" || !name) return p2Bad("delete_anchor 需要 name（字符串）");
      const anchors = p2AnchorsFold(await atomsOf(handle, doc));
      if (!anchors.has(name)) {
        return p2Bad("找不到锚点 " + name + " ⇒ 现有锚点：" + [...anchors.keys()].sort().join(", "));
      }
      const atom = p2Envelope("delete_anchor", { name });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, head: seq, name, server: false,
                    note: "已写入 delete_anchor 原子（get_anchors 会少这一条；撤销该删除经 revert 原子生效 ✓）" });
    }

    if (path === "/api/tools/reorder_objects") {
      const pl = (body && body.payload) || {};
      const layerId = body.layer_id ?? pl.layer_id;
      const order = body.order ?? pl.order;
      if (typeof layerId !== "string" || !layerId) return p2Bad("reorder_objects 需要 layer_id（字符串）");
      if (!Array.isArray(order)) return p2Bad("reorder_objects 需要 order（对象 id 字符串数组）");
      const ids = order.filter((x) => typeof x === "string" && x);
      if (ids.length !== order.length) return p2Bad("order 必须全部是对象 id 字符串");
      const rows = await atomsOf(handle, doc);
      const { layers } = p1LayerOrder(rows);
      const layer = layers.get(layerId);
      if (!layer || layer.deleted) return p2Missing("图层 " + layerId + " 不存在");
      const neutralRO = p2Neutralized(rows);
      const layersRO = p2PresetLayers(rows, neutralRO);
      const seenIds = new Set();
      const alive = [];
      for (const r of rows) {
        const a2 = (r && r.atom) || {};
        const id = a2.payload && a2.payload.object_id;
        if (typeof id !== "string" || !id || seenIds.has(id)) continue;
        seenIds.add(id);
        const v = p2ObjectView(rows, id);
        if (__p2Alive(rows, v, layersRO, neutralRO) && v.layer_id === layerId) alive.push(id);
      }
      if (alive.length === 0) return p2Bad("图层 " + layerId + " 没有对象，无可重排");
      const aliveSet = new Set(alive);
      const dup = new Set(), dups = [];
      for (const id of ids) { if (dup.has(id)) dups.push(id); else dup.add(id); }
      if (dups.length) {
        return p2Precon("reorder_objects 的 order 含重复对象 id：" + [...new Set(dups)].join("、"));
      }
      for (const id of ids) {
        const v = p2ObjectView(rows, id);
        if (!v.found || !__p2Alive(rows, v, layersRO, neutralRO)) {
          if (v.found) return p2Precon("对象 " + id + " 已被删除");
          return p2Missing("对象 " + id + " 不存在 ⇒ 现有对象：" + alive.slice().sort().join("、"));
        }
        if (v.layer_id !== layerId) {
          return p2Precon("对象 " + id + " 属于图层 " + v.layer_id + "，不在目标图层 " + layerId + " 内");
        }
      }
      if (aliveSet.size !== ids.length) {
        const missing = [...aliveSet].filter((id) => ids.indexOf(id) < 0);
        return p2Precon("reorder_objects 必须携带完整目标 z 序（图层 " + layerId +
                        "：期望 " + aliveSet.size + " 个对象，实际 " + ids.length + " 个；缺失：" + missing.join("、") + "）");
      }
      const atom = p2Envelope("reorder_objects", { layer_id: layerId, order: ids });
      const seq = await putAtom(handle, doc, atom);
      return json({ ok: true, atom_id: atom.id, seq, head: seq, layer_id: layerId,
                    count: ids.length, server: false,
                    note: "已写入 reorder_objects 原子：order[i] ⇒ z_index=i（照 fold.rs:1311）；撤销经 revert 机器生效 ✓" });
    }

    if (path === "/api/tools/stroke_heatmap") {
      const specBad = p2ValidateArgsFor("stroke_heatmap", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      let region = p2BboxFromValue(body.region);
      if (!region && Array.isArray(body.region) && body.region.length === 4
          && body.region.every((v) => typeof v === "number")) {
        region = { x: body.region[0], y: body.region[1], w: body.region[2], h: body.region[3] };
      }
      if (!region) return p2Bad("region 必须是 {x,y,w,h} 或 [x,y,w,h]");
      if (!Number.isFinite(region.x) || !Number.isFinite(region.y)
          || !Number.isFinite(region.w) || !Number.isFinite(region.h)
          || region.w <= 0 || region.h <= 0) {
        return p2Bad("region 的宽高必须大于 0（且坐标有限）；区域可部分在画布外，但不能是空盒");
      }
      let cellSize = 64;
      if (body.cell_size !== undefined && body.cell_size !== null) {
        if (typeof body.cell_size !== "number") {
          return p2Bad("cell_size 必须是数字（画布像素，缺省 64）");
        }
        cellSize = body.cell_size;
      }
      if (!Number.isFinite(cellSize) || cellSize <= 0) {
        return p2Bad("cell_size 必须是有限正数（缺省 64）");
      }
      const colsF = Math.ceil(region.w / cellSize);
      const rowsF = Math.ceil(region.h / cellSize);
      if (colsF * rowsF > 10000) {
        return p2Bad("网格 " + colsF + "×" + rowsF
          + " 超过 10000 格上限 ⇒ 请调大 cell_size（当前 " + cellSize + "）");
      }
      const cols = colsF, rows = rowsF;
      const heatRows = await atomsOf(handle, doc);
      const lastAction = new Map();
      for (const r of heatRows) {
        const a = (r && r.atom) || {};
        if (a.kind !== "revert" && a.kind !== "reapply") continue;
        const target = a.payload && a.payload.target;
        if (typeof target === "string") {
          lastAction.set(target, { seq: Number(r.seq) || 0, revert: a.kind === "revert" });
        }
      }
      const reverted = new Set();
      for (const [id, act] of lastAction) if (act.revert) reverted.add(id);
      const cellStrokes = new Array(cols * rows).fill(0);
      const cellPoints = new Array(cols * rows).fill(0);
      const cellInk = new Array(cols * rows).fill(0);
      let totalStrokes = 0, totalPoints = 0, strokesWithoutInk = 0;
      const colOf = (x) => {
        if (x < region.x || x >= region.x + region.w) return null;
        const col = Math.floor((x - region.x) / cellSize);
        return col >= 0 && col < cols ? col : null;
      };
      const rowOf = (y) => {
        if (y < region.y || y >= region.y + region.h) return null;
        const row = Math.floor((y - region.y) / cellSize);
        return row >= 0 && row < rows ? row : null;
      };
      const storeMod = await import("./store.js");
      for (const r of heatRows) {
        const a = (r && r.atom) || {};
        const pl = a.payload || {};
        let source = null;
        if (pl.source && typeof pl.source === "object" && !Array.isArray(pl.source)) {
          source = pl.source;
        } else {
          if (a.kind !== "draw_stroke" && a.kind !== "erase") continue;
          const data = pl.data;
          if (!(data && typeof data === "object" && !Array.isArray(data))) continue;
          source = { kind: "draw", points: data.points === undefined ? null : data.points };
        }
        const sourceKind = typeof source.kind === "string" ? source.kind : "";
        if (sourceKind !== "brush" && sourceKind !== "medium" && sourceKind !== "draw") continue;
        if (reverted.has(a.id)) continue;
        const pointList = Array.isArray(source.points) ? source.points : [];
        const points = [];
        for (const item of pointList) {
          if (!Array.isArray(item)) continue;
          const px = item[0], py = item[1];
          if (typeof px !== "number" || !Number.isFinite(px)) continue;
          if (typeof py !== "number" || !Number.isFinite(py)) continue;
          points.push([px, py]);
        }
        let tile = null;
        try {
          const tileBox = p2BboxFromValue(pl.region);
          const hash = pl.bitmap && pl.bitmap.blob_hash;
          if (tileBox && typeof hash === "string" && hash
              && Number.isInteger(tileBox.w) && Number.isInteger(tileBox.h)
              && tileBox.w > 0 && tileBox.h > 0) {
            const bytes = await storeMod.getBlob(handle, hash);
            if (bytes && bytes.length === tileBox.w * tileBox.h * 4) {
              tile = { x: tileBox.x, y: tileBox.y, w: tileBox.w, bytes };
            }
          }
        } catch (e) { /* 取不到 ⇒ 按无 tile 处理（计入 strokes_without_ink） */ }
        const touched = new Set();
        for (const [px, py] of points) {
          const col = colOf(px), row = rowOf(py);
          if (col === null || row === null) continue;
          const index = row * cols + col;
          touched.add(index);
          cellPoints[index] += 1;
          totalPoints += 1;
        }
        if (tile) {
          for (let i = 0; i < tile.bytes.length; i += 4) {
            const alpha = Number(tile.bytes[i + 3]) || 0;
            if (alpha === 0) continue;
            const pixel = i / 4;
            const gx = tile.x + (pixel % tile.w);
            const gy = tile.y + Math.floor(pixel / tile.w);
            const col = colOf(gx), row = rowOf(gy);
            if (col === null || row === null) continue;
            const cell = row * cols + col;
            touched.add(cell);
            cellInk[cell] += alpha;
          }
        } else {
          const box = p2BboxFromValue(pl.region);
          if (box) {
            for (let row = 0; row < rows; row++) {
              for (let col = 0; col < cols; col++) {
                const cx = region.x + col * cellSize;
                const cy = region.y + row * cellSize;
                const cell = {
                  x: cx, y: cy,
                  w: Math.max(0, Math.min(region.x + region.w - cx, cellSize)),
                  h: Math.max(0, Math.min(region.y + region.h - cy, cellSize)),
                };
                if (p2BboxIntersects(box, cell)) touched.add(row * cols + col);
              }
            }
          }
        }
        if (touched.size > 0) {
          totalStrokes += 1;
          for (const index of touched) cellStrokes[index] += 1;
          if (!tile) strokesWithoutInk += 1;
        }
      }
      const cells = [];
      let totalInkMass = 0;
      for (let row = 0; row < rows; row++) {
        for (let col = 0; col < cols; col++) {
          const index = row * cols + col;
          const x = region.x + col * cellSize;
          const y = region.y + row * cellSize;
          totalInkMass += cellInk[index];
          cells.push({
            col, row, x, y,
            w: Math.max(0, Math.min(region.x + region.w - x, cellSize)),
            h: Math.max(0, Math.min(region.y + region.h - y, cellSize)),
            strokes: cellStrokes[index],
            points: cellPoints[index],
            ink_mass: cellInk[index],
          });
        }
      }
      return json({
        ok: true, server: false,
        region: { x: region.x, y: region.y, w: region.w, h: region.h },
        cell_size: cellSize, cols, rows, cells,
        total_strokes: totalStrokes, total_points: totalPoints,
        total_ink_mass: totalInkMass, strokes_without_ink: strokesWithoutInk,
        note: "笔数／点数走与 get_stroke_log 同一日志扫描（已撤销排除）；墨量是烘焙位图 tile 的逐像素 alpha 求和，"
          + "只覆盖带 tile 的笔（实为笔刷笔）。medium_stroke 的介质笔不在扫描内（无 source 的 ImportImage 原子），"
          + "draw_stroke 笔只计笔数与点数、墨量不含它们；strokes_without_ink 是对区域有贡献但无可读 tile 的去重笔数。"
          + "一笔进多格时每格计 1，total_strokes 去重只计 1；total_ink_mass = 各格 ink_mass 之和。",
      });
    }

    if (path === "/api/tools/list_fonts") {
      const specBad = p2ValidateArgsFor("list_fonts", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const families = new Set();
      const sources = [];
      let localFontsError = null;
      let enumerated = false;
      try {
        const set = typeof document !== "undefined" ? document.fonts : null;
        if (set) {
          const add = (face) => {
            const raw = face && (face.family !== undefined ? face.family : face);
            if (typeof raw !== "string") return;
            const name = raw.replace(/^["']|["']$/g, "").trim();
            if (name) families.add(name);
          };
          if (typeof set.forEach === "function") set.forEach(add);
          else if (typeof set[Symbol.iterator] === "function") for (const face of set) add(face);
          sources.push("document.fonts");
        }
      } catch (e) { localFontsError = String((e && e.message) || e); }
      try {
        const query = typeof navigator !== "undefined" ? navigator.queryLocalFonts : null;
        if (typeof query === "function") {
          const list = await query.call(navigator);
          for (const face of list || []) {
            const name = face && typeof face.family === "string" ? face.family.trim() : "";
            if (name) families.add(name);
          }
          sources.push("queryLocalFonts");
          enumerated = true;
        } else {
          localFontsError = "not_supported: 本环境没有 navigator.queryLocalFonts"
            + "（Local Font Access 未暴露，如 headless 浏览器）⇒ 枚举不到系统字体";
        }
      } catch (e) { localFontsError = String((e && e.message) || e); }
      if (!enumerated && __csClientMode()) {
        const proxied = await __proxyReadToServer(req, body);
        if (proxied) return proxied;
      }
      const fonts = [...families].sort().map((family) => ({ family }));
      return json({
        ok: true, fonts, count: fonts.length, server: false,
        sources, local_fonts_error: localFontsError,
        note: "浏览器可用的字体族（document.fonts 的 @font-face ＋ Local Font Access 的系统字体）；"
          + "与服务端一样按族名升序去重。queryLocalFonts 不可用或被拒时只列已注册字体，不编造系统字体；"
          + "C/S 模式（页面有服务端）此时改由服务端 fontdb 枚举（回执带 x-yanshi-source: server-proxy）。",
      });
    }

    if (path === "/api/tools/memory_status") {
      const specBad = p2ValidateArgsFor("memory_status", body);
      if (specBad) return p2ToolFailure(400, specBad.code, specBad.detail);
      const storeMod = await import("./store.js");
      const metas = await storeMod.wrap(storeMod.tx(handle, "docs", "readonly").getAll());
      const encoder = new TextEncoder();
      const warnBytes = 2048 * 1024 * 1024;
      const hardBytes = 4096 * 1024 * 1024;
      const documents = [];
      let totalBytes = 0;
      const docIds = (metas || [])
        .map((meta) => meta && meta.doc)
        .filter((id) => typeof id === "string" && id)
        .sort();
      for (const docId of docIds) {
        const docRows = await storeMod.atomsOf(handle, docId);
        let journalBytes = 0;
        for (const row of docRows || []) {
          if (!row || !row.atom) continue;
          try { journalBytes += encoder.encode(JSON.stringify(row.atom)).length + 1; } catch (e) {}
        }
        let retainedBytes = 0;
        const entryK = kernels.get(docId);
        try {
          if (entryK && entryK.k && typeof entryK.k.memory_usage === "function") {
            const measured = Number(entryK.k.memory_usage());
            if (Number.isFinite(measured) && measured > 0) retainedBytes = Math.floor(measured);
          }
        } catch (e) {}
        const docTotal = journalBytes + retainedBytes;
        totalBytes += docTotal;
        documents.push({
          doc_id: docId,
          journal_bytes: journalBytes,
          retained_bytes: retainedBytes,
          total_bytes: docTotal,
        });
      }
      const status = {
        total_bytes: totalBytes,
        warn_bytes: warnBytes,
        hard_bytes: hardBytes,
        headroom_bytes: Math.max(0, hardBytes - totalBytes),
        level: totalBytes > hardBytes ? "over" : totalBytes >= warnBytes ? "warn" : "ok",
        documents,
        process_rss_bytes: null,
      };
      return json({
        ok: true, memory_status: status, server: false,
        note: "浏览器没有进程 RSS 与磁盘日志 ⇒ process_rss_bytes 恒 null；journal_bytes 是 IndexedDB "
          + "原子 JSON 字节，retained_bytes 是已加载内核的 memory_usage()（未加载为 0）；"
          + "阈值与 level 判定照服务端的 2048／4096 MiB。",
      });
    }

    if (__csClientMode()) {
      const proxied = await __proxyReadToServer(req, body);
      if (proxied) return proxied;
    }
    return json({ ok: false, error: "not_implemented_locally",
                  endpoint: url.pathname,
                  reason: url.pathname + "：该端点在 PWA 里尚未映射到本地内核／IndexedDB",
                  detail: url.pathname + "：该端点在 PWA 里尚未映射到本地内核／IndexedDB" }, 501);
  }

  return async function local(req) {
    try {
      return await localDispatch(req);
    } catch (e) {
      if (e && e.__p2Failure) return e.__p2Failure;
      throw e;
    }
  };
}

function k_width() { return 1024; }

function p2BlobRefsOfAtoms(atoms) {
  const refs = new Set();
  const walk = (value, key) => {
    if (Array.isArray(value)) { for (const item of value) walk(item, key); return; }
    if (value && typeof value === "object") {
      for (const [k, v] of Object.entries(value)) walk(v, k);
      return;
    }
    if ((key === "blob_hash" || key === "blob" || key === "blobs" || key === "subset_blob") &&
        typeof value === "string" && value.startsWith("sha256:")) {
      refs.add(value);
    }
  };
  for (const a of atoms || []) {
    walk(a && a.payload, null);
    walk(a && a.refs, null);
  }
  return refs;
}

async function p2ScanOrphanBlobs(handle) {
  const { tx: txFn, wrap: wrapFn, allAtoms } = await import("./store.js");
  const allRows = await allAtoms(handle);
  const docSet = new Set();
  const atoms = [];
  for (const r of allRows || []) {
    if (r && r.doc) docSet.add(r.doc);
    if (r && r.atom) atoms.push(r.atom);
  }
  const refs = p2BlobRefsOfAtoms(atoms);
  const blobs = (await wrapFn(txFn(handle, "blobs", "readonly").getAll())) || [];
  const orphans = [];
  let orphanBytes = 0, activeCount = 0, activeBytes = 0;
  for (const b of blobs) {
    const size = (b.bytes && b.bytes.length) || 0;
    if (refs.has(b.hash)) { activeCount += 1; activeBytes += size; }
    else {
      orphans.push({ hash: b.hash, size, at: b.at });
      orphanBytes += size;
    }
  }
  return { refs, blobs, orphans, orphanBytes, activeCount, activeBytes,
           totalBytes: activeBytes + orphanBytes,
           documentsConsidered: docSet.size };
}

async function p2DeleteOrphanBlobs(handle, orphans) {
  const { tx: txFn, wrap: wrapFn } = await import("./store.js");
  let removed = 0, freed = 0;
  for (const o of orphans) {
    await wrapFn(txFn(handle, "blobs", "readwrite").delete(o.hash));
    removed += 1; freed += o.size;
  }
  return { removed, freed };
}

export function installLocalApi(deps) {
  const original = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const req = input instanceof Request ? input : new Request(input, init);
    const url = new URL(req.url, location.origin);
    if (url.pathname === "/health") {
return json({ ok: true, server: false, wasm: true,
                    render_backend: await detectBackend(),
                    note: "本部署没有服务器端；渲染全部在本地浏览器完成" });
    }
    const LOCAL_EXTRA = ["/get_preferences", "/list_effects", "/list_brushes"];
    const isLocalPath =
      url.pathname.startsWith("/api/") || LOCAL_EXTRA.indexOf(url.pathname) >= 0;
    if (!isLocalPath) return original(input, init);
    try {
      const tokParam = url.searchParams.get("token");
      if (tokParam) __activeReqToken = tokParam;
      const res = await deps.local(req);
      if (res && res.status === 501 && __csClientMode()) {
        try {
          const fallback = await original(input, init);
          if (fallback && fallback.status !== 404) return fallback;
        } catch (e) { /* 服务端不可达时保留本地 501 提示 */ }
      }
      return res;
    } catch (err) {
      const msg = String((err && err.message) || err || "unknown local error");
      console.error("[yanshi-local] " + url.pathname + " threw:", err);
      return json({ ok: false, error: "local_handler_error",
                    endpoint: url.pathname,
                    reason: url.pathname + " 本地执行异常：" + msg,
                    detail: msg }, 500);
    }
  };
}

export async function detectBackend() {
  try {
    if (navigator.gpu && (await navigator.gpu.requestAdapter())) return "webgpu";
  } catch { /* **∴ 探测失败按无 GPU 处理 ✓** */ }
  return "cpu";
}

function json(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });
}

function parsePaletteText(text, name) {
  const out = [];
  const push = (hex, label) => {
    const h = String(hex || "").trim();
    if (!/^#?[0-9a-fA-F]{6}$/.test(h)) return;
    out.push({ hex: h.startsWith("#") ? h.toLowerCase() : "#" + h.toLowerCase(),
               name: String(label || "") });
  };
  if (/\.json$/i.test(name)) {
    let data = null;
    try { data = JSON.parse(text); } catch (e) { return out; }
    const walk = (value, key) => {
      if (typeof value === "string") { push(value, key); return; }
      if (Array.isArray(value)) { for (const v of value) walk(v, key); return; }
      if (value && typeof value === "object") {
        for (const k of Object.keys(value)) walk(value[k], k);
      }
    };
    walk(data, "");
    return out;
  }
  for (const line of String(text).split(/\r?\n/)) {
    const t = line.trim();
    if (!t || t.startsWith("#")) continue;
    if (/^(GIMP Palette|Name:|Columns:|Krita|#)/i.test(t)) continue;
    const m = t.match(/^(\d{1,3})\s+(\d{1,3})\s+(\d{1,3})\s*(.*)$/);
    if (!m) continue;
    const [r, g, b] = [Number(m[1]), Number(m[2]), Number(m[3])];
    if ([r, g, b].some((v) => v > 255)) continue;
    const hex = "#" + [r, g, b].map((v) => v.toString(16).padStart(2, "0")).join("");
    out.push({ hex, name: String(m[4] || "").trim() });
  }
  return out;
}

export function p2RustNum(value) {
  const v = Number(value);
  if (Number.isNaN(v)) return "NaN";
  if (v === Infinity) return "inf";
  if (v === -Infinity) return "-inf";
  const s = Object.is(v, -0) ? "-0" : String(v);
  if (!/[eE]/.test(s)) return s;
  return p2ExpandExp(s);
}

function p2ExpandExp(str) {
  const neg = str.startsWith("-");
  const bare = neg ? str.slice(1) : str;
  const [mantissa, expText] = bare.split(/e/i);
  const exp = parseInt(expText, 10);
  const [ip, fp = ""] = mantissa.split(".");
  const digits = ip + fp;
  const point = ip.length + exp;
  let out;
  if (point <= 0) out = "0." + "0".repeat(-point) + digits;
  else if (point >= digits.length) out = digits + "0".repeat(point - digits.length);
  else out = digits.slice(0, point) + "." + digits.slice(point);
  return (neg ? "-" : "") + out;
}

export function p2JsonText(value) {
  if (value === null || value === undefined) return "null";
  if (typeof value === "boolean") return value ? "true" : "false";
  if (typeof value === "number") {
    if (!Number.isFinite(value)) return "null";
    return String(value).replace("e+", "e");
  }
  if (typeof value === "string") return JSON.stringify(value);
  if (Array.isArray(value)) return "[" + value.map(p2JsonText).join(",") + "]";
  if (typeof value === "object") {
    return "{" + Object.keys(value).sort()
      .map((k) => JSON.stringify(k) + ":" + p2JsonText(value[k])).join(",") + "}";
  }
  return String(value);
}

function p2JsonDeepEqual(a, b) { return p2JsonText(a) === p2JsonText(b); }

export function p2SortedCopy(value) {
  if (Array.isArray(value)) return value.map(p2SortedCopy);
  if (value && typeof value === "object") {
    const out = {};
    for (const key of Object.keys(value).sort()) out[key] = p2SortedCopy(value[key]);
    return out;
  }
  return value;
}

function p2PresetWire(preset) {
  const opWire = (o) => ({
    kind: o.kind,
    type: o.type,
    params: p2SortedCopy(o.params),
    neutral: o.neutral === undefined ? {} : p2SortedCopy(o.neutral),
  });
  const targets = (k) => (k.targets || []).map((t) => ({ op: t.op, param: t.param, range: t.range }));
  const knob = (k) => ({ id: k.id, label: k.label, description: k.description,
                         min: k.min, max: k.max, default: k.default, targets: targets(k) });
  const correction = preset.correction || {};
  return {
    id: preset.id,
    name_zh: preset.name_zh,
    name_en: preset.name_en,
    status: preset.status,
    tags: preset.tags || [],
    suitable: preset.suitable || [],
    caution: preset.caution || [],
    description: preset.description,
    notes: preset.notes,
    correction: { baseline: correction.baseline, ops: (correction.ops || []).map(opWire) },
    style_ops: (preset.style_ops || []).map(opWire),
    knobs: (preset.knobs || []).map(knob),
    source: "builtin",
  };
}

let P2_PRESET_CACHE = null;
export function p2PresetRawText() { return P2_PRESET_RAW; }
export function p2PresetLibrary() {
  if (!P2_PRESET_CACHE) {
    const raw = JSON.parse(P2_PRESET_RAW);
    P2_PRESET_CACHE = {
      version: raw.version,
      source: raw.source,
      presets: (raw.presets || []).map(p2PresetWire),
    };
  }
  return P2_PRESET_CACHE;
}

function p2PresetThrow(status, code, detail, layerId) {
  const error = new Error(detail);
  error.__presetError = { status, code, detail, layerId: layerId || null };
  throw error;
}
const p2PresetBad = (detail) => p2PresetThrow(400, "invalid_argument", detail);
const p2PresetGone = (detail, layerId) => p2PresetThrow(404, "reference_not_found", detail, layerId);

export function p2PresetResponse(error) {
  const info = error && error.__presetError;
  if (!info) return null;
  const body = { ok: false, error: info.code, error_code: info.code, reason: info.detail,
                 context: { detail: info.detail }, retryable: false, server: false };
  if (info.layerId) body.context.layer_id = info.layerId;
  return json(body, info.status);
}

export function p2FindPreset(presetId) {
  const library = p2PresetLibrary();
  const preset = library.presets.find((p) => p.id === presetId);
  if (!preset) {
    p2PresetBad(`未知预设 preset_id：「${presetId}」；可用预设共 ${library.presets.length} 套：`
      + library.presets.map((p) => p.id).join(" / "));
  }
  return preset;
}

export function p2PresetSummary(preset) {
  return {
    preset_id: preset.id,
    name_zh: preset.name_zh,
    name_en: preset.name_en,
    status: preset.status,
    tags: preset.tags,
    suitable: preset.suitable,
    caution: preset.caution,
    description: preset.description,
    correction_baseline: preset.correction.baseline,
    correction_op_count: preset.correction.ops.length,
    style_op_count: preset.style_ops.length,
    knobs: preset.knobs.map((k) => ({ id: k.id, label: k.label, min: k.min, max: k.max,
                                      default: k.default })),
    source: preset.source,
  };
}

export function p2MissingReferenceMessage(kindName, id, keys) {
  const LIMIT = 8;
  const ids = [...keys].sort().slice(0, LIMIT + 1);
  let hint;
  if (ids.length === 0) hint = `（当前没有任何${kindName}）`;
  else {
    const shown = ids.slice(0, LIMIT).join(", ");
    hint = ids.length > LIMIT ? `（现有${kindName}：${shown} …）` : `（现有${kindName}：${shown}）`;
  }
  return `${kindName} ${id} 不存在${hint}`;
}

export function p2LayerMissingMessage(layers, layerId) {
  const alive = [...layers.keys()].filter((id) => layers.get(id).alive);
  return p2MissingReferenceMessage("图层", layerId, alive);
}

export function p2ObjectMissingMessage(objectIds, objectId) {
  return p2MissingReferenceMessage("对象", objectId, objectIds);
}

export function p2Interpolate(recipe, neutral, t, what) {
  if (typeof recipe === "number" && typeof neutral === "number") {
    return neutral + (recipe - neutral) * t;
  }
  if (Array.isArray(recipe) && Array.isArray(neutral)) {
    if (recipe.length !== neutral.length) {
      p2PresetBad(`${what} 的配方值与中性值长度不一致（${recipe.length} vs ${neutral.length}），无法逐分量插值`);
    }
    return recipe.map((rv, i) => p2Interpolate(rv, neutral[i], t, `${what}[${i}]`));
  }
  if (recipe && neutral && typeof recipe === "object" && typeof neutral === "object") {
    const out = {};
    for (const key of Object.keys(recipe).sort()) {
      if (!Object.prototype.hasOwnProperty.call(neutral, key)) {
        p2PresetBad(`${what} 的中性值缺少键「${key}」，无法插值`);
      }
      out[key] = p2Interpolate(recipe[key], neutral[key], t, `${what}.${key}`);
    }
    return out;
  }
  if (p2JsonDeepEqual(recipe, neutral)) return p2SortedCopy(recipe);
  p2PresetBad(`${what} 是非数值参数（配方 ${p2JsonText(recipe)} vs 中性 ${p2JsonText(neutral)}），`
    + "不能用 strength 插值；请把它移出 neutral（作固定参数）或改配方让两端相等");
}

export function p2InterpolateRange(low, high, t, what) {
  return p2Interpolate(high, low, t, what);
}

const P2_PRESET_CLAMPS = {
  brightness_contrast: [["brightness", -1, 1], ["contrast", 0, 8]],
  saturation: [["amount", 0, 8]],
  vibrance: [["amount", 0, 2]],
  exposure: [["ev", -10, 10]],
  white_balance: [["temperature", -1, 1], ["tint", -1, 1]],
  shadows_highlights: [["shadows", -1, 1], ["highlights", -1, 1]],
  levels: [["black", 0, 0.99], ["white", 0.01, 1], ["gamma", 0.01, 10]],
  hsl: [["hue", -360, 360], ["saturation", 0, 8], ["lightness", -1, 1]],
  split_toning: [["balance", -1, 1], ["amount", 0, 1]],
  black_and_white: [["amount", 0, 1]],
  dehaze: [["amount", -1, 1]],
  clarity: [["amount", -1, 1]],
  texture: [["amount", -1, 1]],
  film_grain: [["amount", 0, 1], ["size", 1, 8]],
  noise: [["amount", 0, 1]],
  vignette: [["strength", 0, 1], ["radius", 0, 2], ["softness", 0.02, 2]],
  glow: [["threshold", 0, 1], ["radius", 1, 64], ["intensity", 0, 4]],
  sharpen: [["amount", 0, 5], ["radius", 1, 8]],
};

export function p2ClampPresetParams(typeName, params) {
  const checks = P2_PRESET_CLAMPS[typeName] || [];
  if (!params || typeof params !== "object" || Array.isArray(params)) return params;
  const clampOne = (value, low, high) => (value < low ? low : value > high ? high : value);
  for (const [key, low, high] of checks) {
    const value = params[key];
    if (typeof value !== "number") continue;
    const clamped = clampOne(value, low, high);
    if (clamped !== value) params[key] = clamped;
  }
  for (const band of ["shadows", "midtones", "highlights"]) {
    const array = params[band];
    if (!Array.isArray(array)) continue;
    for (let i = 0; i < array.length; i++) {
      if (typeof array[i] === "number") array[i] = clampOne(array[i], -1, 1);
    }
  }
  return params;
}

export function p2ExpandPreset(preset, strength, knobs, includeCorrection) {
  if (!Number.isFinite(strength) || !(strength >= 0 && strength <= 1)) {
    p2PresetBad(`预设「${preset.id}」的 strength 必须是 [0, 1] 内的有限数，得到 ${p2RustNum(strength)}`);
  }
  const knobNames = Object.keys(knobs || {}).sort();
  for (const key of knobNames) {
    const knob = preset.knobs.find((k) => k.id === key);
    if (!knob) {
      p2PresetBad(`预设「${preset.id}」没有旋钮「${key}」；可用旋钮：${preset.knobs.map((k) => k.id).join(" / ")}`);
    }
    const value = knobs[key];
    if (typeof value !== "number") {
      p2PresetBad(`预设「${preset.id}」的旋钮「${key}」必须是数字，得到 ${p2JsonText(value)}`);
    }
    if (!Number.isFinite(value) || !(value >= knob.min && value <= knob.max)) {
      p2PresetBad(`预设「${preset.id}」的旋钮「${key}」必须在 [${p2RustNum(knob.min)}, ${p2RustNum(knob.max)}] 内，`
        + `得到 ${p2RustNum(value)}`);
    }
  }
  const ops = [];
  if (includeCorrection) {
    preset.correction.ops.forEach((op, index) => {
      const params = p2ClampPresetParams(op.type, p2SortedCopy(op.params));
      ops.push({ segment: "correction", index, kind: op.kind, type: op.type, params,
                 object_id: `preset_${preset.id}_c_${String(index).padStart(2, "0")}_${op.type}` });
    });
  }
  preset.style_ops.forEach((op, index) => {
    const recipe = op.params;
    if (!recipe || typeof recipe !== "object" || Array.isArray(recipe)) {
      p2PresetBad(`预设「${preset.id}」的 ${op.type} 操作 params 必须是对象`);
    }
    const expanded = {};
    for (const key of Object.keys(recipe).sort()) {
      const recipeValue = recipe[key];
      let value;
      if (Object.prototype.hasOwnProperty.call(op.neutral, key)) {
        value = p2Interpolate(recipeValue, op.neutral[key], strength,
          `预设「${preset.id}」${op.type} 的参数 ${key}`);
      } else if (op.type === "black_and_white" && key === "amount") {
        value = p2Interpolate(recipeValue, 0, strength,
          `预设「${preset.id}」${op.type} 的参数 ${key}`);
      } else {
        value = p2SortedCopy(recipeValue); // 固定参数：strength 不动
      }
      expanded[key] = value;
    }
    ops.push({ segment: "style", index, kind: op.kind, type: op.type, params: expanded,
               object_id: `preset_${preset.id}_s_${String(index).padStart(2, "0")}_${op.type}` });
  });
  for (const key of knobNames) {
    const knob = preset.knobs.find((k) => k.id === key);
    const v = knobs[key];
    const t = (v - knob.min) / (knob.max - knob.min);
    for (const target of knob.targets) {
      const op = ops.find((o) => o.segment === "style" && o.index === target.op);
      if (!op) {
        p2PresetBad(`预设「${preset.id}」的旋钮「${key}」指向风格段第 ${target.op} 笔，但库里没有它（库数据非法）`);
      }
      const mapped = p2InterpolateRange(target.range[0], target.range[1], t,
        `预设「${preset.id}」旋钮「${key}」的目标参数 ${target.param}`);
      op.params[target.param] = mapped;
    }
  }
  for (const op of ops) if (op.segment === "style") p2ClampPresetParams(op.type, op.params);
  return ops;
}

export function p2ParsePresetExpandArgs(preset, args) {
  const body = args && typeof args === "object" && !Array.isArray(args) ? args : {};
  let strength = 1.0;
  if (body.strength !== undefined) {
    if (typeof body.strength !== "number") {
      p2PresetBad(`预设「${preset.id}」的 strength 必须是数字，得到 ${p2JsonText(body.strength)}`);
    }
    strength = body.strength;
  }
  let knobs = {};
  if (body.knobs !== undefined) {
    if (!body.knobs || typeof body.knobs !== "object" || Array.isArray(body.knobs)) {
      p2PresetBad(`预设「${preset.id}」的 knobs 必须是对象（旋钮 id → 数值），得到 ${p2JsonText(body.knobs)}`);
    }
    knobs = p2SortedCopy(body.knobs);
  }
  let includeCorrection = true;
  if (body.include_correction !== undefined) {
    if (typeof body.include_correction !== "boolean") {
      p2PresetBad(`预设「${preset.id}」的 include_correction 必须是布尔，得到 ${p2JsonText(body.include_correction)}`);
    }
    includeCorrection = body.include_correction;
  }
  return { strength, knobs, includeCorrection };
}

export const P2_PRESET_FRAMEWORK = ["doc_id", "actor", "session"];

function p2JsonTypeName(value) {
  if (value === null || value === undefined) return "null";
  if (typeof value === "boolean") return "boolean";
  if (typeof value === "number") return "number";
  if (typeof value === "string") return "string";
  if (Array.isArray(value)) return "array";
  if (typeof value === "object") return "object";
  return "null";
}

export function p2PresetSchemaCheck(toolName, declared, body) {
  const object = body && typeof body === "object" && !Array.isArray(body) ? body : {};
  for (const key of Object.keys(object).sort()) {
    if (P2_PRESET_FRAMEWORK.includes(key)) continue;
    if (!declared.some((p) => p.name === key)) {
      const accepted = declared.length ? declared.map((p) => p.name).join(", ") : "无";
      p2PresetBad(`${toolName} 不接受参数 ${key}（拼写错误？）；可用参数：${accepted}；`
        + `框架级参数：${P2_PRESET_FRAMEWORK.join(", ")}`);
    }
  }
  for (const param of declared) {
    if (!Object.prototype.hasOwnProperty.call(object, param.name)) {
      if (param.required) p2PresetBad(`缺少必填参数 ${param.name}`);
      continue;
    }
    const value = object[param.name];
    if (value === null && !param.required) continue;
    const matches = param.kind === "string" ? typeof value === "string"
      : param.kind === "number" ? typeof value === "number"
      : param.kind === "integer" ? typeof value === "number" && Number.isInteger(value)
      : param.kind === "any" ? true
      : param.kind === "boolean" ? typeof value === "boolean"
      : param.kind === "object" ? value !== null && typeof value === "object" && !Array.isArray(value)
      : param.kind === "array" ? Array.isArray(value)
      : p2PresetBad(`本地预设 schema 未实现参数类型 ${param.kind}（请补，不要静默放行）`);
    if (!matches) {
      p2PresetBad(`参数 ${param.name} 类型应为 ${param.kind}，实际为 ${p2JsonTypeName(value)}`);
    }
  }
  return object;
}

export function p2PresetParseRender(args) {
  const body = args && typeof args === "object" && !Array.isArray(args) ? args : {};
  if (!Object.prototype.hasOwnProperty.call(body, "render")) return null;
  const render = body.render;
  if (!render || typeof render !== "object" || Array.isArray(render)) {
    p2PresetBad(`preview_preset 的 render 必须是对象（{max_edge, format}），得到 ${p2JsonText(render)}`);
  }
  for (const key of Object.keys(render).sort()) {
    if (key !== "max_edge" && key !== "format") {
      p2PresetBad(`preview_preset 的 render 不认键「${key}」；只认 max_edge / format`);
    }
  }
  let maxEdge = 512;
  if (render.max_edge !== undefined) {
    const value = render.max_edge;
    const isInt = typeof value === "number" && Number.isFinite(value) &&
      Math.floor(value) === value && value >= 0;
    if (!isInt) p2PresetBad(`preview_preset 的 render.max_edge 必须是整数，得到 ${p2JsonText(value)}`);
    if (!(value >= 128 && value <= 2048)) {
      p2PresetBad(`preview_preset 的 render.max_edge 必须在 [128, 2048] 内，得到 ${String(value)}`);
    }
    maxEdge = value;
  }
  let format = "jpeg";
  if (render.format !== undefined) {
    if (render.format !== "png" && render.format !== "jpeg") {
      p2PresetBad(`preview_preset 的 render.format 只收 png / jpeg，得到 ${p2JsonText(render.format)}`);
    }
    format = render.format;
  }
  return { maxEdge, format };
}

export const P2_PRESET_SCALE_SENSITIVE = ["clarity", "texture", "glow"];
export function p2PresetScaleNotes(ops) {
  const found = [];
  for (const op of ops || []) {
    if (P2_PRESET_SCALE_SENSITIVE.includes(op.type) && !found.includes(op.type)) found.push(op.type);
  }
  if (!found.length) return "";
  return `代理图按长边 ≤ max_edge 降采样后渲染：${found.join("、")} 在代理分辨率下效果与成品不同`
    + "（像素半径/邻域阈值随分辨率变化），逐像素颜色操作与几何归一化的 vignette 不受影响。";
}

export function p2BoxDownsample(pixels, width, height, maxEdge) {
  if (!width || !height) return { pixels: new Uint8Array(0), width, height };
  const longest = Math.max(width, height);
  if (longest <= maxEdge) {
    return { pixels: pixels.slice ? pixels.slice(0, width * height * 4)
                                   : new Uint8Array(pixels.subarray(0, width * height * 4)),
             width, height };
  }
  const scale = maxEdge / longest;
  const newWidth = Math.max(Math.round(width * scale), 1);
  const newHeight = Math.max(Math.round(height * scale), 1);
  const out = new Uint8Array(newWidth * newHeight * 4);
  for (let y = 0; y < newHeight; y += 1) {
    const y0 = Math.floor((y * height) / newHeight);
    const y1 = Math.max(Math.floor(((y + 1) * height) / newHeight), y0 + 1);
    for (let x = 0; x < newWidth; x += 1) {
      const x0 = Math.floor((x * width) / newWidth);
      const x1 = Math.max(Math.floor(((x + 1) * width) / newWidth), x0 + 1);
      const sum = [0, 0, 0, 0];
      let count = 0;
      for (let sy = y0; sy < y1; sy += 1) {
        for (let sx = x0; sx < x1; sx += 1) {
          const base = (sy * width + sx) * 4;
          for (let c = 0; c < 4; c += 1) sum[c] += pixels[base + c];
          count += 1;
        }
      }
      const base = (y * newWidth + x) * 4;
      for (let c = 0; c < 4; c += 1) out[base + c] = Math.floor(sum[c] / count);
    }
  }
  return { pixels: out, width: newWidth, height: newHeight };
}

// <<P2_PRESET_RAW:begin>>
const P2_PRESET_RAW = String.raw`{
 "version": 1,
 "source": "《修片风格体系速查与配方》(upload.html) + 2026-10-23 实测批次结论 (chatlog)",
 "presets": [
  {
   "id": "japanese_airy",
   "name_zh": "小清新",
   "name_en": "Japanese Airy",
   "status": "established",
   "tags": [
    "人像",
    "日光",
    "高调"
   ],
   "suitable": [
    "晴日户外人像",
    "海边",
    "白建筑",
    "校园"
   ],
   "caution": [
    "夜景（会变灰）",
    "肤色易被青污染"
   ],
   "description": "高调、青绿环境、透肤、空气感；比韩系更通透、比糖水更克制。",
   "notes": "已验证（补充找回的截图证据，2026-10-23）：以「JP LIGHT FINAL」在三素材上深挖验证——圣托里尼·伊亚小镇、罗弗敦·红房子（雾天变体格标注 JP CLEAN fog adapt）、树荫下人像。此前『蒙灰纱』问题已换轻校正基线。unsupported：局部眼睛锐化需蒙版工具，不在预设内。逐通道 HSL（绿向青/提明）并非引擎缺失（2026-10-25 纠错）：引擎已有 8 段 HSL（hsl_with_ranges，filter.rs:1263），本预设未使用，仍用全局 hsl + selective_color 近似。【全库说明】22 套预设 ops 里 ranges 与 hsl 类型均为零使用；重写 ops 真正用 ranges/hsl 待 v5 批量收尾 + 期 2 落地后另行。截图为 1170px 参考图，非原始渲染。半量烘焙为 strength-1 默认（2026-10-26）：1.0 在新语义下仍过强（风格步 Lstd −32.0%、p2 0.317 超 0.30 警告、1:1 一眼发灰发雾），风格段 9 ops 取半（levels black 0.04→0.02，其余与 v5 半量 ops 相同），修正段不动。",
   "correction": {
    "baseline": "light",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.05
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.1,
       "highlights": -0.1
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": 0.225
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 0.94
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0.0,
        0.00245
       ],
       [
        0.0052,
        0.010249999999999999
       ],
       [
        0.0143,
        0.02315
       ],
       [
        0.0293,
        0.0421
       ],
       [
        0.0509,
        0.06720000000000001
       ],
       [
        0.0796,
        0.09784999999999999
       ],
       [
        0.116,
        0.13415
       ],
       [
        0.1607,
        0.17715
       ],
       [
        0.214,
        0.22845
       ],
       [
        0.2765,
        0.2898
       ],
       [
        0.3485,
        0.3611
       ],
       [
        0.4304,
        0.4417
       ],
       [
        0.5225,
        0.53035
       ],
       [
        0.6252,
        0.6267499999999999
       ],
       [
        0.7388,
        0.73165
       ],
       [
        0.8637,
        0.8449500000000001
       ],
       [
        1.0,
        0.96655
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0.0,
        0.0
       ],
       [
        0.0052,
        0.0052
       ],
       [
        0.0143,
        0.0143
       ],
       [
        0.0293,
        0.0293
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.0796,
        0.0796
       ],
       [
        0.116,
        0.116
       ],
       [
        0.1607,
        0.1607
       ],
       [
        0.214,
        0.214
       ],
       [
        0.2765,
        0.2765
       ],
       [
        0.3485,
        0.3485
       ],
       [
        0.4304,
        0.4304
       ],
       [
        0.5225,
        0.5225
       ],
       [
        0.6252,
        0.6252
       ],
       [
        0.7388,
        0.7388
       ],
       [
        0.8637,
        0.8637
       ],
       [
        1.0,
        1.0
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.96
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "vibrance",
     "params": {
      "amount": 0.175
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "white_balance",
     "params": {
      "temperature": 0.03,
      "tint": 0.02
     },
     "neutral": {
      "temperature": 0,
      "tint": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.175,
      "highlights": -0.15
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "levels",
     "params": {
      "black": 0.02,
      "white": 1.0,
      "gamma": 1.01
     },
     "neutral": {
      "black": 0,
      "white": 1,
      "gamma": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "texture",
     "params": {
      "amount": -0.03
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "fade",
     "label": "空气感",
     "description": "曲线首点抬黑点量（curves.points 首点输出），越大越柔越雾；注意 levels.black 是输入黑点、方向相反，不用它做抬升",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 2,
       "param": "points",
       "range": [
        [
         [
          0.0,
          0.0
         ],
         [
          0.0052,
          0.0064
         ],
         [
          0.0143,
          0.0185
         ],
         [
          0.0293,
          0.0376
         ],
         [
          0.0509,
          0.0637
         ],
         [
          0.0796,
          0.0961
         ],
         [
          0.116,
          0.1345
         ],
         [
          0.1607,
          0.1796
         ],
         [
          0.214,
          0.233
         ],
         [
          0.2765,
          0.2963
         ],
         [
          0.3485,
          0.3689
         ],
         [
          0.4304,
          0.4501
         ],
         [
          0.5225,
          0.5382
         ],
         [
          0.6252,
          0.6327
         ],
         [
          0.7388,
          0.734
         ],
         [
          0.8637,
          0.8416
         ],
         [
          1.0,
          0.9551
         ]
        ],
        [
         [
          0.0,
          0.0134
         ],
         [
          0.0052,
          0.0285
         ],
         [
          0.0143,
          0.0495
         ],
         [
          0.0293,
          0.0757
         ],
         [
          0.0509,
          0.1065
         ],
         [
          0.0796,
          0.1399
         ],
         [
          0.116,
          0.1756
         ],
         [
          0.1607,
          0.2155
         ],
         [
          0.214,
          0.2633
         ],
         [
          0.2765,
          0.3224
         ],
         [
          0.3485,
          0.3923
         ],
         [
          0.4304,
          0.4707
         ],
         [
          0.5225,
          0.5542
         ],
         [
          0.6252,
          0.6414
         ],
         [
          0.7388,
          0.734
         ],
         [
          0.8637,
          0.8313
         ],
         [
          1.0,
          0.9331
         ]
        ]
       ]
      }
     ]
    },
    {
     "id": "softness",
     "label": "柔和度",
     "description": "texture 负值量，越大越柔",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 8,
       "param": "amount",
       "range": [
        -0.25,
        0.0
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "ccd",
   "name_zh": "模拟 CCD",
   "name_en": "CCD Simulation",
   "status": "established",
   "tags": [
    "夜景",
    "抓拍",
    "直闪"
   ],
   "suitable": [
    "直闪夜拍",
    "日常抓拍",
    "朋友聚会"
   ],
   "caution": [
    "大光比风光（宽容度对不上）"
   ],
   "description": "低宽容、硬切高光、冷闪偏色、数字噪点；模拟 2000 年代 CCD 卡片机成像链而非只加颗粒。",
   "notes": "已验证（补充找回的截图证据，2026-10-23）：以「CCD FINAL」在三素材上深挖验证——圣托里尼·伊亚小镇、罗弗敦·红房子、树荫下人像，与小清新同为当时深挖的两套。unsupported：直闪光效（拍摄端决定项）与真实色差/紫边（属导入期 raw_options）、PS 高光 glow 复制层法；此处以 noise 数字噪点 + 硬 S 曲线 + 冷偏近似。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.22
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0301
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.6209
       ],
       [
        1,
        1
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "white_balance",
     "params": {
      "temperature": -0.12,
      "tint": -0.06
     },
     "neutral": {
      "temperature": 0,
      "tint": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.15
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": -0.15
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "noise",
     "params": {
      "amount": 0.16,
      "seed": 42
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "vignette",
     "params": {
      "strength": 0.16,
      "radius": 0.75,
      "softness": 0.8
     },
     "neutral": {
      "strength": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "noise",
     "label": "数字噪点",
     "description": "noise.amount，CCD 彩噪/亮度噪的量",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 5,
       "param": "amount",
       "range": [
        0.0,
        0.35
       ]
      }
     ]
    },
    {
     "id": "cold",
     "label": "冷闪偏色",
     "description": "white_balance.temperature，越小越冷青",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 2,
       "param": "temperature",
       "range": [
        -0.3,
        0.05
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "japanese_film",
   "name_zh": "日系胶片",
   "name_en": "Japanese Film",
   "status": "established",
   "tags": [
    "人像",
    "胶片",
    "阴天"
   ],
   "suitable": [
    "阴天",
    "窗光",
    "制服/校园题材"
   ],
   "caution": [
    "强顺光金色时刻（绿偏变脏）"
   ],
   "description": "清、淡、略青绿、皮肤偏白皙，Fuji 400H 系。",
   "notes": "未在实测批次中，未目检。unsupported：颗粒的粗糙度参数 Yanshi film_grain 只有 amount/size/seed。期 5 目检成立：真照片三格行（d5600_night 夜街）已验收。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": 0.35
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.02,
      "contrast": 0.88
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0.0039
       ],
       [
        0.0509,
        0.0732
       ],
       [
        0.214,
        0.233
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        0.9114
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.9
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "white_balance",
     "params": {
      "temperature": -0.05,
      "tint": -0.04
     },
     "neutral": {
      "temperature": 0,
      "tint": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.03,
       0.05,
       0.03
      ],
      "highlights": [
       0.0,
       0.0,
       0.0
      ],
      "balance": 0.0,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.22,
      "size": 3,
      "seed": 7
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "fade",
     "label": "褪色",
     "description": "曲线由 strength 主导；此旋钮改 split_toning 阴影青绿量",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 5,
       "param": "shadows",
       "range": [
        [
         -0.08,
         0.0,
         0.0
        ],
        [
         0.02,
         0.1,
         0.08
        ]
       ]
      }
     ]
    },
    {
     "id": "grain",
     "label": "颗粒",
     "description": "film_grain.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 6,
       "param": "amount",
       "range": [
        0.0,
        0.4
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "retro_film",
   "name_zh": "胶片复古",
   "name_en": "Retro Film",
   "status": "fixed_v2",
   "tags": [
    "人像",
    "胶片",
    "金色时刻"
   ],
   "suitable": [
    "婚礼",
    "金色时刻人像",
    "下坡路/街道日景"
   ],
   "caution": [
    "神社夜景（天空仍偏棕橙，v2 未完全修透）",
    "室内钨丝灯未校白平衡时暖上加暖"
   ],
   "description": "暖金、奶油肤、怀旧但不脏，Kodak Portra 系；v2 暖度减半。",
   "notes": "v2：白天定版；夜景对暖偏置格外敏感，天空仍棕橙，未完全修透，已如实标注。曝光键为 ev（曾写错键，已修正）。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": 0.1
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 0.88
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0.003
       ],
       [
        0.0509,
        0.0621
       ],
       [
        0.214,
        0.2235
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        0.9557
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.94
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "white_balance",
     "params": {
      "temperature": 0.1,
      "tint": 0.02
     },
     "neutral": {
      "temperature": 0,
      "tint": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       0.07,
       0.03,
       -0.03
      ],
      "highlights": [
       0.05,
       0.02,
       -0.02
      ],
      "balance": 0.05,
      "amount": 0.1
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.05,
      "highlights": -0.2
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.3,
      "size": 3,
      "seed": 11
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "vignette",
     "params": {
      "strength": 0.11,
      "radius": 0.8,
      "softness": 0.9
     },
     "neutral": {
      "strength": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "levels",
     "params": {
      "black": 0.02,
      "white": 1.0,
      "gamma": 1.0
     },
     "neutral": {
      "black": 0,
      "white": 1,
      "gamma": 1
     }
    }
   ],
   "knobs": [
    {
     "id": "warmth",
     "label": "暖度",
     "description": "white_balance.temperature，夜景慎用大值",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 4,
       "param": "temperature",
       "range": [
        -0.05,
        0.22
       ]
      }
     ]
    },
    {
     "id": "grain",
     "label": "颗粒",
     "description": "film_grain.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 7,
       "param": "amount",
       "range": [
        0.0,
        0.4
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "hong_kong",
   "name_zh": "港风",
   "name_en": "Hong Kong",
   "status": "fixed_v2",
   "tags": [
    "夜景",
    "街景",
    "霓虹"
   ],
   "suitable": [
    "夜街",
    "招牌",
    "茶餐厅",
    "地铁"
   ],
   "caution": [
    "白天须降强度",
    "肤色发绿是头号失败模式"
   ],
   "description": "浓、潮、红绿霓虹对撞、潮湿夜街，王家卫式；v2 全局色偏减半并保红。",
   "notes": "v1 与国风同病：全局色偏开满。v2 已减半：split_toning 阴影青绿与全局饱和都按 v1 的约一半落值，红靠 selective_color 的 reds 保护。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.24
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.22
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.1,
       0.08,
       0.1
      ],
      "highlights": [
       0.1,
       0.04,
       -0.05
      ],
      "balance": 0.0,
      "amount": 0.16
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "selective_color",
     "params": {
      "adjust": {
       "reds": [
        -0.222,
        0.0,
        0.111,
        0.0
       ],
       "greens": [
        0.148,
        0.0,
        -0.148,
        0.037
       ]
      }
     },
     "neutral": {
      "adjust": {
       "reds": [
        0,
        0,
        0,
        0
       ],
       "greens": [
        0,
        0,
        0,
        0
       ]
      }
     }
    },
    {
     "kind": "adjustment",
     "type": "white_balance",
     "params": {
      "temperature": -0.08,
      "tint": 0.0
     },
     "neutral": {
      "temperature": 0,
      "tint": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.2
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.05,
      "highlights": -0.35
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.2,
      "size": 2,
      "seed": 5
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "vignette",
     "params": {
      "strength": 0.22,
      "radius": 0.75,
      "softness": 0.8
     },
     "neutral": {
      "strength": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "neon",
     "label": "霓虹浓艳",
     "description": "saturation.amount，v2 基准 1.18",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 1,
       "param": "amount",
       "range": [
        1.0,
        1.45
       ]
      }
     ]
    },
    {
     "id": "teal",
     "label": "青绿阴影",
     "description": "split_toning.shadows 的青绿量",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 2,
       "param": "shadows",
       "range": [
        [
         -0.04,
         0.03,
         0.04
        ],
        [
         -0.18,
         0.14,
         0.18
        ]
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "korean",
   "name_zh": "韩系",
   "name_en": "Korean Creamy",
   "status": "established",
   "tags": [
    "人像",
    "高调",
    "奶油"
   ],
   "suitable": [
    "棚拍",
    "探店",
    "情侣/闺蜜人像"
   ],
   "caution": [
    "硬光正午（糊成一片）",
    "男性/街头题材显假"
   ],
   "description": "奶油、粉彩、干净、白皙；柔焦比小清新敢下手。",
   "notes": "实测批次蒙灰纱，换轻校正基线重渲 2 张，待最终目检。期 5 目检成立：真照片三格行（cl_chateau 城堡）已验收。",
   "correction": {
    "baseline": "light",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.05
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.1,
       "highlights": -0.1
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": 0.15
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.05,
      "contrast": 0.6
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "levels",
     "params": {
      "black": 0.1,
      "white": 1.0,
      "gamma": 1.05
     },
     "neutral": {
      "black": 0,
      "white": 1,
      "gamma": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.45,
      "highlights": -0.45
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "vibrance",
     "params": {
      "amount": 0.2
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.02
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "texture",
     "params": {
      "amount": -0.14
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": -0.12
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "cream",
     "label": "奶油柔焦",
     "description": "texture.amount 负值量",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 6,
       "param": "amount",
       "range": [
        -0.3,
        0.0
       ]
      }
     ]
    },
    {
     "id": "bright",
     "label": "明亮",
     "description": "exposure.ev",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 0,
       "param": "ev",
       "range": [
        -0.1,
        0.4
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "western_cool",
   "name_zh": "欧美清冷",
   "name_en": "Western Cool",
   "status": "established",
   "tags": [
    "风光",
    "建筑",
    "人像"
   ],
   "suitable": [
    "建筑",
    "汽车",
    "健身",
    "男性人像",
    "雪景",
    "港口"
   ],
   "caution": [
    "婴幼儿/婚礼柔情题材显冷酷",
    "肤色变青先查黄色压过头"
   ],
   "description": "冷峻、硬朗、蓝灰、杂志感；研究名「欧美冷调」，实测批次名「欧美清冷」，同一套。",
   "notes": "实测本批最好：日落暖天配冷蓝阴影对撞干净；汉堡港微微去饱和的蓝灰，高级感成立。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.2
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "white_balance",
     "params": {
      "temperature": -0.14,
      "tint": 0.0
     },
     "neutral": {
      "temperature": 0,
      "tint": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.08,
       0.02,
       0.14
      ],
      "highlights": [
       0.0,
       0.0,
       0.0
      ],
      "balance": -0.1,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.92
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "selective_color",
     "params": {
      "adjust": {
       "yellows": [
        0.0,
        0.0,
        -0.555,
        0.0
       ],
       "blues": [
        0.0,
        0.0,
        0.278,
        0.0
       ]
      }
     },
     "neutral": {
      "adjust": {
       "yellows": [
        0,
        0,
        0,
        0
       ],
       "blues": [
        0,
        0,
        0,
        0
       ]
      }
     }
    },
    {
     "kind": "adjustment",
     "type": "texture",
     "params": {
      "amount": 0.2
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.2
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "sharpen",
     "params": {
      "amount": 0.7,
      "radius": 2
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "cold",
     "label": "冷感",
     "description": "white_balance.temperature，越小越冷",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 1,
       "param": "temperature",
       "range": [
        -0.3,
        0.05
       ]
      }
     ]
    },
    {
     "id": "hard",
     "label": "硬朗",
     "description": "clarity.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 6,
       "param": "amount",
       "range": [
        0.0,
        0.4
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "cinema",
   "name_zh": "电影感",
   "name_en": "Cinematic Teal-Orange",
   "status": "fixed_v2",
   "tags": [
    "夜景",
    "街景",
    "叙事"
   ],
   "suitable": [
    "旅行",
    "街头",
    "叙事人像",
    "夜景灯火"
   ],
   "caution": [
    "原片无橙色主体也无青色环境时硬套会假",
    "分级饱和过头卡通化"
   ],
   "description": "青影、橙肤、哑光、叙事；v2 青只压阴影、橙留亮部，不再全局泼色。",
   "notes": "v1 两张全泡进青色（威尼斯暖灯火被灭、罗弗敦海面成青汤）。v2 只用 split_toning 分段染色，全局饱和不再推高。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.26
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0.0039
       ],
       [
        0.0509,
        0.047
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5542
       ],
       [
        1,
        0.9551
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.12,
       0.03,
       0.14
      ],
      "highlights": [
       0.16,
       0.06,
       -0.1
      ],
      "balance": 0.1,
      "amount": 0.13
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.08
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "vibrance",
     "params": {
      "amount": 0.25
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "levels",
     "params": {
      "black": 0.02,
      "white": 1.0,
      "gamma": 1.0
     },
     "neutral": {
      "black": 0,
      "white": 1,
      "gamma": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.12
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.12,
      "size": 2,
      "seed": 3
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "vignette",
     "params": {
      "strength": 0.22,
      "radius": 0.8,
      "softness": 0.8
     },
     "neutral": {
      "strength": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "teal_orange",
     "label": "青橙对峙",
     "description": "split_toning.shadows 青量（高光橙同向由配方固定比）",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 2,
       "param": "shadows",
       "range": [
        [
         -0.05,
         0.01,
         0.06
        ],
        [
         -0.2,
         0.05,
         0.22
        ]
       ]
      }
     ]
    },
    {
     "id": "matte",
     "label": "哑光",
     "description": "曲线首点抬黑点量（curves.points 首点输出），越大黑位越抬、越哑光；levels.black 是输入黑点、方向相反，不用它做抬升",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 1,
       "param": "points",
       "range": [
        [
         [
          0,
          0
         ],
         [
          0.0509,
          0.0451
         ],
         [
          0.214,
          0.214
         ],
         [
          0.5225,
          0.5462
         ],
         [
          1,
          0.9662
         ]
        ],
        [
         [
          0,
          0.01
         ],
         [
          0.0509,
          0.0593
         ],
         [
          0.214,
          0.2234
         ],
         [
          0.5225,
          0.5623
         ],
         [
          1,
          0.9441
         ]
        ]
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "french",
   "name_zh": "法式",
   "name_en": "French Warm",
   "status": "established",
   "tags": [
    "人像",
    "窗光",
    "田园"
   ],
   "suitable": [
    "田园",
    "家居",
    "窗光人像",
    "婚礼细节"
   ],
   "caution": [
    "霓虹/都市夜景（冷光被暖脏）",
    "色温与分级双暖会把白墙变黄墙"
   ],
   "description": "慵懒、琥珀、奶油、橄榄绿、午后窗光。",
   "notes": "实测批次换轻校正基线重渲 2 张，待最终目检。期 5 目检成立：真照片三格行（cl_chateau 城堡）已验收。",
   "correction": {
    "baseline": "light",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.05
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.1,
       "highlights": -0.1
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": 0.28
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.02,
      "contrast": 0.9
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0.0031
       ],
       [
        0.0509,
        0.0684
       ],
       [
        0.214,
        0.233
       ],
       [
        0.5225,
        0.5382
       ],
       [
        1,
        0.9114
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "white_balance",
     "params": {
      "temperature": 0.14,
      "tint": 0.02
     },
     "neutral": {
      "temperature": 0,
      "tint": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       0.05,
       0.03,
       -0.02
      ],
      "highlights": [
       0.07,
       0.04,
       -0.03
      ],
      "balance": 0.05,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.94
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": -0.06
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.14,
      "size": 2,
      "seed": 13
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "warmth",
     "label": "琥珀暖",
     "description": "white_balance.temperature",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 3,
       "param": "temperature",
       "range": [
        0.0,
        0.28
       ]
      }
     ]
    },
    {
     "id": "grain",
     "label": "颗粒",
     "description": "film_grain.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 7,
       "param": "amount",
       "range": [
        0.0,
        0.3
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "forest",
   "name_zh": "森系",
   "name_en": "Forest",
   "status": "established",
   "tags": [
    "风光",
    "森林",
    "雾气"
   ],
   "suitable": [
    "森林",
    "溪流",
    "雾日",
    "森系人像"
   ],
   "caution": [
    "城市/建筑显脏绿",
    "林下人像肤色易被绿污染"
   ],
   "description": "墨绿、幽深、雾气、低饱和的绿海；绿要深不要亮。",
   "notes": "实测：台湾苔藓森林合格（绿更润更深、苔藓与树根质感都在、无伪影）。雾林素材已剔除（九成白雾），仅作解码验证。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": -0.3
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.12
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.2,
      "highlights": -0.5
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.9
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "selective_color",
     "params": {
      "adjust": {
       "greens": [
        0.22,
        0.0,
        -0.38,
        0.12
       ],
       "yellows": [
        0.18,
        0.0,
        -0.45,
        0.08
       ]
      }
     },
     "neutral": {
      "adjust": {
       "greens": [
        0,
        0,
        0,
        0
       ],
       "yellows": [
        0,
        0,
        0,
        0
       ]
      }
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.06,
       0.06,
       0.05
      ],
      "highlights": [
       0.0,
       0.0,
       0.0
      ],
      "balance": 0.0,
      "amount": 0.12
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "dehaze",
     "params": {
      "amount": -0.03
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "depth",
     "label": "幽深",
     "description": "exposure.ev，越小越深",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 0,
       "param": "ev",
       "range": [
        -0.7,
        -0.1
       ]
      }
     ]
    },
    {
     "id": "mist",
     "label": "雾气",
     "description": "dehaze.amount 负值留雾",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 6,
       "param": "amount",
       "range": [
        -0.25,
        0.1
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "morandi",
   "name_zh": "莫兰迪",
   "name_en": "Morandi",
   "status": "established",
   "tags": [
    "静物",
    "室内",
    "产品"
   ],
   "suitable": [
    "静物",
    "极简室内",
    "服装平铺",
    "高级感产品",
    "港口建筑"
   ],
   "caution": [
    "运动/广告/夜景（没精神）",
    "降饱和过头肤色变灰"
   ],
   "description": "灰、粉、雾蓝、燕麦——所有颜色一起降饱和、明度向中高靠拢的粉彩。",
   "notes": "实测：汉堡港是教科书式莫兰迪（灰米色、低饱和、哑光）。雾林素材不参与评测。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": 0.2
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.03,
      "contrast": 0.75
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0.006
       ],
       [
        0.0509,
        0.0783
       ],
       [
        0.214,
        0.2429
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        0.8689
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.72
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "vibrance",
     "params": {
      "amount": 0.0
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": -0.1
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.02,
       0.0,
       0.03
      ],
      "highlights": [
       0.03,
       0.01,
       0.0
      ],
      "balance": 0.0,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "gray",
     "label": "灰度",
     "description": "saturation.amount，越小越灰",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 3,
       "param": "amount",
       "range": [
        0.5,
        0.9
       ]
      }
     ]
    },
    {
     "id": "matte",
     "label": "哑光",
     "description": "曲线由 strength 主导；此旋钮改 contrast",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 1,
       "param": "contrast",
       "range": [
        0.6,
        0.95
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "dark_moody",
   "name_zh": "暗黑情绪",
   "name_en": "Dark Moody",
   "status": "established",
   "tags": [
    "人像",
    "低调",
    "静物"
   ],
   "suitable": [
    "黄昏/阴天人像",
    "咖啡馆",
    "静物",
    "男性肖像"
   ],
   "caution": [
    "儿童/婚礼明快题材禁用",
    "只有黑没有层次 = 左端撞墙"
   ],
   "description": "低调、压抑、戏剧，一束光打在主体上。",
   "notes": "未在实测批次中，未目检。期 5 目检成立：真照片三格行（ojigi_temple 夜庙（竖幅修正版））已验收。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": -0.45
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.22
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.3,
      "highlights": -0.6
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.82
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.08,
       0.02,
       0.1
      ],
      "highlights": [
       0.07,
       0.03,
       -0.03
      ],
      "balance": 0.0,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.15
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "vignette",
     "params": {
      "strength": 0.24,
      "radius": 0.7,
      "softness": 0.8
     },
     "neutral": {
      "strength": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.2,
      "size": 2,
      "seed": 17
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "dark",
     "label": "压暗",
     "description": "exposure.ev",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 0,
       "param": "ev",
       "range": [
        -0.8,
        -0.1
       ]
      }
     ]
    },
    {
     "id": "vignette",
     "label": "暗角",
     "description": "vignette.strength",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 6,
       "param": "strength",
       "range": [
        0.0,
        0.5
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "black_white",
   "name_zh": "黑白",
   "name_en": "B&W",
   "status": "established",
   "tags": [
    "街头",
    "建筑",
    "风光"
   ],
   "suitable": [
    "建筑",
    "街头",
    "纹理人像",
    "形态强的风光"
   ],
   "caution": [
    "靠色彩叙事的题材（花海/美食/霓虹）"
   ],
   "description": "形态、纹理、灰阶分离；强 S 曲线 + 银盐颗粒。",
   "notes": "已目检（期 5）：d700 桌游货架真照片三格行，全幅真黑白且灰阶分离优秀（红/绿/蓝/黄盒映射灰阶分明）；saturation 插值到 0 与真 black_and_white op（amount 1.0、缺省 Rec709 权重）像素等价（期 5 双配方对照，mean_abs_diff 0.0001），故保留 saturation 实现——是等价结论而非不得已。black_and_white 自期 4 起有 amount中性值（0 = 恒等），旧「无中性态」障碍已不存在；逐色 B&W Mix 权重仍为未来选项。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.0
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.26
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0331
       ],
       [
        0.214,
        0.233
       ],
       [
        0.5225,
        0.6383
       ],
       [
        1,
        1
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.38
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "sharpen",
     "params": {
      "amount": 0.8,
      "radius": 2
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.2,
      "size": 3,
      "seed": 19
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "contrast",
     "label": "灰阶对比",
     "description": "brightness_contrast.contrast",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 1,
       "param": "contrast",
       "range": [
        1.0,
        1.6
       ]
      }
     ]
    },
    {
     "id": "grain",
     "label": "银盐颗粒",
     "description": "film_grain.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 5,
       "param": "amount",
       "range": [
        0.0,
        0.4
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "cyberpunk",
   "name_zh": "赛博朋克",
   "name_en": "Cyberpunk",
   "status": "established",
   "tags": [
    "夜景",
    "霓虹",
    "都市"
   ],
   "suitable": [
    "雨夜霓虹（原片须真有霓虹/LED 光源）"
   ],
   "caution": [
    "日光照片硬套只会得到紫天毒绿"
   ],
   "description": "青 + 品红、霓虹、高反差夜、湿地面反光；放大已有色光而非无中生有。",
   "notes": "chatlog 点名未目检，须补目检才能升内置库。unsupported：LR 校准面板的越界移色用 channel_mixer 近似；霓虹 glow 复制层法用 glow 滤镜近似。期 5 目检成立：真照片三格行（d5600_night 夜街）已验收。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": -0.2
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.28
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.35,
      "highlights": -0.4
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "channel_mixer",
     "params": {
      "matrix": [
       [
        1.1,
        0.15,
        0.0
       ],
       [
        0.0,
        0.9,
        0.25
       ],
       [
        0.2,
        0.0,
        1.1
       ]
      ],
      "constants": [
       0.0,
       0.0,
       0.0
      ]
     },
     "neutral": {
      "matrix": [
       [
        1,
        0,
        0
       ],
       [
        0,
        1,
        0
       ],
       [
        0,
        0,
        1
       ]
      ],
      "constants": [
       0,
       0,
       0
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.1,
       0.0,
       0.16
      ],
      "highlights": [
       0.1,
       -0.02,
       0.12
      ],
      "balance": 0.0,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.28
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.3
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "glow",
     "params": {
      "threshold": 0.6,
      "radius": 8,
      "intensity": 0.5
     },
     "neutral": {
      "intensity": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "neon_glow",
     "label": "霓虹晕",
     "description": "glow.intensity",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 7,
       "param": "intensity",
       "range": [
        0.0,
        1.2
       ]
      }
     ]
    },
    {
     "id": "magenta",
     "label": "品红",
     "description": "split_toning.highlights 品红量",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 4,
       "param": "highlights",
       "range": [
        [
         0.04,
         -0.01,
         0.05
        ],
        [
         0.18,
         -0.04,
         0.2
        ]
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "y2k",
   "name_zh": "Y2K",
   "name_en": "Y2K",
   "status": "established",
   "tags": [
    "夜景",
    "派对",
    "抓拍"
   ],
   "suitable": [
    "派对",
    "镜面自拍",
    "夜出朋友合影"
   ],
   "caution": [
    "严肃场合/商业交付禁用",
    "不要做成暖胶片：Y2K 的黑是硬的、色是数码饱和的"
   ],
   "description": "闪光怼脸、低像素、饱和冷色；借 CCD 成像链再推一档。",
   "notes": "待补图目检。unsupported：日期戳符号与 JPEG 压缩感（导出层的事）不在预设内。期 5 目检成立：真照片三格行（d700_tabletop 桌游货架）已验收。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.03,
      "contrast": 1.3
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.32
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "white_balance",
     "params": {
      "temperature": -0.08,
      "tint": 0.0
     },
     "neutral": {
      "temperature": 0,
      "tint": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": -0.15,
      "highlights": 0.1
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": -0.08
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "noise",
     "params": {
      "amount": 0.12,
      "seed": 23
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "vignette",
     "params": {
      "strength": 0.13,
      "radius": 0.8,
      "softness": 0.8
     },
     "neutral": {
      "strength": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "pop",
     "label": "数码浓艳",
     "description": "saturation.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 1,
       "param": "amount",
       "range": [
        1.0,
        1.6
       ]
      }
     ]
    },
    {
     "id": "noise",
     "label": "低像素噪",
     "description": "noise.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 5,
       "param": "amount",
       "range": [
        0.0,
        0.3
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "guofeng",
   "name_zh": "国风",
   "name_en": "Chinese Ancient / Guochao",
   "status": "fixed_v2",
   "tags": [
    "古建",
    "人像",
    "园林"
   ],
   "suitable": [
    "汉服",
    "古建",
    "园林",
    "茶空间",
    "神社/寺庙"
   ],
   "caution": [
    "现代极简/玻璃建筑只剩偏色",
    "大红大绿同时拉满变影楼风"
   ],
   "description": "朱红、黛青、月白、鎏金；v2 青绿减半，朱红必须保住。",
   "notes": "v1 青绿过头：神社朱红大门被压发闷。v2 硬约束：红还得是红（selective_color reds 减青保红），青只进阴影。研究名「古风/国潮」，实测名「国风」，同一套。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.02,
      "contrast": 1.05
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0.0031
       ],
       [
        0.0509,
        0.0637
       ],
       [
        0.214,
        0.2234
       ],
       [
        0.5225,
        0.5382
       ],
       [
        1,
        0.9331
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.06,
       0.02,
       0.07
      ],
      "highlights": [
       0.07,
       0.03,
       -0.03
      ],
      "balance": 0.0,
      "amount": 0.14
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "selective_color",
     "params": {
      "adjust": {
       "reds": [
        -0.27,
        0.0,
        0.09,
        0.0
       ],
       "greens": [
        0.18,
        0.0,
        -0.18,
        0.09
       ],
       "magentas": [
        0.0,
        0.0,
        -0.36,
        0.0
       ]
      }
     },
     "neutral": {
      "adjust": {
       "reds": [
        0,
        0,
        0,
        0
       ],
       "greens": [
        0,
        0,
        0,
        0
       ],
       "magentas": [
        0,
        0,
        0,
        0
       ]
      }
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.06
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": -0.02
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.08,
      "size": 2,
      "seed": 9
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "vignette",
     "params": {
      "strength": 0.09,
      "radius": 0.8,
      "softness": 0.9
     },
     "neutral": {
      "strength": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "daiqing",
     "label": "黛青",
     "description": "split_toning.shadows 青量（v2 已减半，慎加大）",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 2,
       "param": "shadows",
       "range": [
        [
         -0.03,
         0.01,
         0.03
        ],
        [
         -0.1,
         0.04,
         0.12
        ]
       ]
      }
     ]
    },
    {
     "id": "zhuhong",
     "label": "朱红",
     "description": "selective_color.adjust 中 reds 的减青保红量",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 3,
       "param": "adjust",
       "range": [
        {
         "reds": [
          -0.05,
          0.0,
          0.02,
          0.0
         ],
         "greens": [
          0.1,
          0.0,
          -0.1,
          0.05
         ],
         "magentas": [
          0.0,
          0.0,
          -0.2,
          0.0
         ]
        },
        {
         "reds": [
          -0.25,
          0.0,
          0.08,
          0.0
         ],
         "greens": [
          0.1,
          0.0,
          -0.1,
          0.05
         ],
         "magentas": [
          0.0,
          0.0,
          -0.2,
          0.0
         ]
        }
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "ins_minimal",
   "name_zh": "Ins 简约",
   "name_en": "INS Minimal",
   "status": "established",
   "tags": [
    "探店",
    "家居",
    "建筑"
   ],
   "suitable": [
    "探店",
    "好物分享",
    "家居",
    "留白构图",
    "港口"
   ],
   "caution": [
    "杂乱/多色场景极简不了（构图问题）",
    "白色过曝丢细节",
    "暗部勿压太狠"
   ],
   "description": "白、净、留白、低饱和；研究名「ins 极简」，实测名「Ins 简约」，同一套。",
   "notes": "实测一半成立：汉堡港干净简约味成立；圣托里尼暗部压太狠、悬崖成一团黑——本配方阴影只轻提不压，避开该失败模式。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": 0.4
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.0
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "levels",
     "params": {
      "black": 0.03,
      "white": 1.0,
      "gamma": 1.0
     },
     "neutral": {
      "black": 0,
      "white": 1,
      "gamma": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.25,
      "highlights": -0.2
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.86
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "vibrance",
     "params": {
      "amount": 0.15
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.08
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "texture",
     "params": {
      "amount": 0.1
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "white",
     "label": "通透白",
     "description": "exposure.ev",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 0,
       "param": "ev",
       "range": [
        0.1,
        0.6
       ]
      }
     ]
    },
    {
     "id": "clean",
     "label": "低饱和",
     "description": "saturation.amount，越小越净",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 4,
       "param": "amount",
       "range": [
        0.7,
        1.0
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "sweet",
   "name_zh": "糖水",
   "name_en": "Sweet Portrait",
   "status": "established",
   "tags": [
    "人像",
    "高调",
    "粉嫩"
   ],
   "suitable": [
    "少女写真",
    "闺蜜",
    "樱花/花海人像"
   ],
   "caution": [
    "男性、纪实、老人题材即灾难",
    "过度柔焦+过曝丢轮廓"
   ],
   "description": "甜、嫩、粉、亮——小清新的「肤色极大化」变体。",
   "notes": "实测遗留：去辉光对照实验未跑完（定斜切边缘是否辉光滤镜所致）；本配方默认不带 glow 滤镜，glow 只作 knob 可选项，默认 0。换轻校正基线重渲 1 张。期 5 目检成立：真照片三格行（verona_sunset 日落）已验收。",
   "correction": {
    "baseline": "light",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.05
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.1,
       "highlights": -0.1
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": 0.65
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.05,
      "contrast": 0.75
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0.0049
       ],
       [
        0.0509,
        0.089
       ],
       [
        0.214,
        0.2633
       ],
       [
        0.5225,
        0.5705
       ],
       [
        1,
        0.9331
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.5,
      "highlights": -0.5
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "levels",
     "params": {
      "black": 0.06,
      "white": 1.0,
      "gamma": 1.03
     },
     "neutral": {
      "black": 0,
      "white": 1,
      "gamma": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.9
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       0.0,
       0.0,
       0.0
      ],
      "highlights": [
       0.06,
       0.0,
       0.02
      ],
      "balance": 0.1,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "texture",
     "params": {
      "amount": -0.2
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": -0.18
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "glow",
     "params": {
      "threshold": 0.65,
      "radius": 8,
      "intensity": 0.0
     },
     "neutral": {
      "intensity": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "glow",
     "label": "辉光",
     "description": "glow.intensity（斜切边缘嫌疑项，默认关，开启须目检边缘）",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 9,
       "param": "intensity",
       "range": [
        0.0,
        0.8
       ]
      }
     ]
    },
    {
     "id": "sweet",
     "label": "甜亮",
     "description": "exposure.ev",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 0,
       "param": "ev",
       "range": [
        0.3,
        0.9
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "commercial",
   "name_zh": "商业",
   "name_en": "Commercial",
   "status": "established",
   "tags": [
    "产品",
    "广告",
    "形象照"
   ],
   "suitable": [
    "产品",
    "广告",
    "形象照"
   ],
   "caution": [
    "把情绪风格带进商业交付会被退片：黑点抬高=黑位不准、颗粒=噪点"
   ],
   "description": "准、净、贵——风格即「没有风格」；只纠偏不移色。",
   "notes": "chatlog 点名未目检。unsupported：美妆类频率分离/中性灰 D&B 是 PS 像素级技法，Yanshi 无对应专用工具，不在预设内。期 5 目检成立：真照片三格行（z6_stilllife 桌面静物）已验收。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.12
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.03
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "texture",
     "params": {
      "amount": 0.2
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.15
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "sharpen",
     "params": {
      "amount": 0.7,
      "radius": 1
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "material",
     "label": "材质感",
     "description": "texture.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 2,
       "param": "amount",
       "range": [
        0.0,
        0.4
       ]
      }
     ]
    },
    {
     "id": "sharp",
     "label": "锐利",
     "description": "sharpen.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 4,
       "param": "amount",
       "range": [
        0.0,
        1.4
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "hdr_landscape",
   "name_zh": "HDR 风光",
   "name_en": "HDR Landscape",
   "status": "fixed_v2",
   "tags": [
    "风光",
    "建筑",
    "大光比"
   ],
   "suitable": [
    "大光比风光",
    "建筑"
   ],
   "caution": [
    "雾景、人像禁用 HDR 式拉法",
    "清晰度/去朦胧过量出光晕"
   ],
   "description": "天地全有细节、通透、戏剧化；v2 降全局强度，必须留真黑否则必灰。",
   "notes": "v1 两张都糊：日落阴影硬抬成绿雾、天空橙溢出；罗弗敦压成灰泥，左边缘有可疑青斑（待单独验）。v2：阴影/高光拉量约减半、dehaze/clarity 小量、levels 保真黑。unsupported：真 HDR 需包围曝光合并 DNG，Yanshi 无合并工具，此为单张伪 HDR。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "shadows_highlights",
     "params": {
      "shadows": 0.22,
      "highlights": -0.3
     },
     "neutral": {
      "shadows": 0,
      "highlights": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "levels",
     "params": {
      "black": 0.03,
      "white": 0.99,
      "gamma": 1.0
     },
     "neutral": {
      "black": 0,
      "white": 1,
      "gamma": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "dehaze",
     "params": {
      "amount": 0.3
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.3
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.15
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "vibrance",
     "params": {
      "amount": 0.3
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.08
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.05,
       0.02,
       0.08
      ],
      "highlights": [
       0.06,
       0.02,
       -0.04
      ],
      "balance": 0.0,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "drama",
     "label": "戏剧化",
     "description": "clarity.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 3,
       "param": "amount",
       "range": [
        0.0,
        0.5
       ]
      }
     ]
    },
    {
     "id": "lift",
     "label": "暗部拉量",
     "description": "shadows_highlights.shadows（过量出绿雾/灰泥）",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 0,
       "param": "shadows",
       "range": [
        0.04,
        0.4
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "lomo",
   "name_zh": "LOMO",
   "name_en": "Lomo",
   "status": "established",
   "tags": [
    "抓拍",
    "旅行",
    "生活"
   ],
   "suitable": [
    "生活抓拍",
    "聚会",
    "旅行手帐"
   ],
   "caution": [
    "需要色彩准确的场合禁用",
    "暗角偏重会吃左下细节（在风格本性内）"
   ],
   "description": "浓艳、重暗角、不可预测偏色；宝丽来支线见 notes。",
   "notes": "实测成立：下坡路糖果色与饱和就是 LOMO 本人；圣托里尼暗角偏重但在本性范围内。unsupported：宝丽来 milky fade 支线（白平衡 6000–7500K + 黑点 +30..60）与 Lomo 是两支，本预设只落 Lomo 支；手动加桶形畸变需 lens 调整逐张给，不进预设。",
   "correction": {
    "baseline": "full",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.1
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.2,
       "highlights": -0.25
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "dehaze",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "clarity",
      "params": {
       "amount": 0.05
      },
      "neutral": {
       "amount": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 1.38
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.0,
      "contrast": 1.15
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       -0.06,
       0.04,
       0.08
      ],
      "highlights": [
       0.08,
       0.02,
       -0.04
      ],
      "balance": 0.0,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "filter",
     "type": "vignette",
     "params": {
      "strength": 0.3,
      "radius": 0.65,
      "softness": 0.7
     },
     "neutral": {
      "strength": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.18,
      "size": 3,
      "seed": 29
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": 0.12
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "vignette",
     "label": "暗角",
     "description": "vignette.strength（圣托里尼教训：过重吃细节）",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 3,
       "param": "strength",
       "range": [
        0.1,
        0.55
       ]
      }
     ]
    },
    {
     "id": "candy",
     "label": "糖果色",
     "description": "saturation.amount",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 0,
       "param": "amount",
       "range": [
        1.05,
        1.55
       ]
      }
     ]
    }
   ]
  },
  {
   "id": "pastoral_cream",
   "name_zh": "田园奶油",
   "name_en": "Pastoral Cream",
   "status": "established",
   "tags": [
    "田园",
    "人像",
    "亲子"
   ],
   "suitable": [
    "田野",
    "野餐",
    "亲子",
    "花市",
    "田园婚纱"
   ],
   "caution": [
    "都市/夜景无田园信息可提",
    "黄提过头白裙/白墙泛奶黄"
   ],
   "description": "奶油田野、麦色阳光、柔绿、野餐布；法式的更亮更甜近亲，韩系的更暖更自然近亲。",
   "notes": "待补图目检。修正段用 light 基线（与法式/韩系同族，避免灰纱）。期 5 目检成立：真照片三格行（gredos_valley 河谷）已验收。",
   "correction": {
    "baseline": "light",
    "ops": [
     {
      "kind": "adjustment",
      "type": "exposure",
      "params": {
       "ev": 0.05
      },
      "neutral": {
       "ev": 0
      }
     },
     {
      "kind": "adjustment",
      "type": "shadows_highlights",
      "params": {
       "shadows": 0.1,
       "highlights": -0.1
      },
      "neutral": {
       "shadows": 0,
       "highlights": 0
      }
     }
    ]
   },
   "style_ops": [
    {
     "kind": "adjustment",
     "type": "exposure",
     "params": {
      "ev": 0.42
     },
     "neutral": {
      "ev": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "brightness_contrast",
     "params": {
      "brightness": 0.03,
      "contrast": 0.85
     },
     "neutral": {
      "brightness": 0,
      "contrast": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "curves",
     "params": {
      "channel": "rgb",
      "points": [
       [
        0,
        0.0031
       ],
       [
        0.0509,
        0.0732
       ],
       [
        0.214,
        0.2429
       ],
       [
        0.5225,
        0.5542
       ],
       [
        1,
        0.9114
       ]
      ]
     },
     "neutral": {
      "points": [
       [
        0,
        0
       ],
       [
        0.0509,
        0.0509
       ],
       [
        0.214,
        0.214
       ],
       [
        0.5225,
        0.5225
       ],
       [
        1,
        1
       ]
      ]
     }
    },
    {
     "kind": "adjustment",
     "type": "white_balance",
     "params": {
      "temperature": 0.16,
      "tint": 0.02
     },
     "neutral": {
      "temperature": 0,
      "tint": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "split_toning",
     "params": {
      "shadows": [
       0.04,
       0.02,
       -0.02
      ],
      "highlights": [
       0.07,
       0.04,
       -0.03
      ],
      "balance": 0.05,
      "amount": 0.35
     },
     "neutral": {
      "shadows": [
       0,
       0,
       0
      ],
      "highlights": [
       0,
       0,
       0
      ],
      "balance": 0
     }
    },
    {
     "kind": "adjustment",
     "type": "saturation",
     "params": {
      "amount": 0.92
     },
     "neutral": {
      "amount": 1
     }
    },
    {
     "kind": "adjustment",
     "type": "clarity",
     "params": {
      "amount": -0.09
     },
     "neutral": {
      "amount": 0
     }
    },
    {
     "kind": "filter",
     "type": "film_grain",
     "params": {
      "amount": 0.1,
      "size": 2,
      "seed": 31
     },
     "neutral": {
      "amount": 0
     }
    }
   ],
   "knobs": [
    {
     "id": "cream",
     "label": "奶油暖",
     "description": "white_balance.temperature",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 3,
       "param": "temperature",
       "range": [
        0.02,
        0.3
       ]
      }
     ]
    },
    {
     "id": "glow_soft",
     "label": "柔光",
     "description": "clarity.amount 负值量",
     "min": 0.0,
     "max": 1.0,
     "default": 0.5,
     "targets": [
      {
       "op": 6,
       "param": "amount",
       "range": [
        -0.25,
        0.0
       ]
      }
     ]
    }
   ]
  }
 ]
}`;
// <<P2_PRESET_RAW:end>>
