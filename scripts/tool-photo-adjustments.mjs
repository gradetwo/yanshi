#!/usr/bin/env node
//
//
//
import { join } from "node:path";
import zlib from "node:zlib";
import { readFileSync } from "node:fs";

const [base, , tokenArg] = process.argv.slice(2);
if (!base) {
  console.error("用法: node scripts/tool-photo-adjustments.mjs <base> <doc> <token>");
  process.exit(3);
}
const stamp = Date.now();
const fail = [];
const ok = (m) => console.log(`  ✓ ${m}`);
const bad = (m) => { fail.push(m); console.log(`  ✗ ${m}`); };

const post = async (path, body, doc, token) => {
  const url = `${base}${path}${doc ? `?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}` : ""}`;
  const r = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body ?? {}),
    signal: AbortSignal.timeout(120_000),
  });
  return await r.json();
};

// ---- PNG 读取（8-bit RGB/RGBA，非隔行）----
const readPng = (file) => {
  const buf = readFileSync(file);
  let pos = 8; let w = 0; let h = 0; let ct = 0; const idat = [];
  while (pos < buf.length) {
    const len = buf.readUInt32BE(pos);
    const t = buf.toString("ascii", pos + 4, pos + 8);
    const d = buf.subarray(pos + 8, pos + 8 + len);
    if (t === "IHDR") { w = d.readUInt32BE(0); h = d.readUInt32BE(4); ct = d[9]; }
    if (t === "IDAT") idat.push(d);
    pos += 12 + len;
  }
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const bpp = ct === 6 ? 4 : 3; const stride = w * bpp; const out = Buffer.alloc(h * stride);
  for (let y = 0; y < h; y += 1) {
    const f = raw[y * (stride + 1)];
    const src = raw.subarray(y * (stride + 1) + 1, y * (stride + 1) + 1 + stride);
    for (let x = 0; x < stride; x += 1) {
      const a = x >= bpp ? out[y * stride + x - bpp] : 0;
      const b = y > 0 ? out[(y - 1) * stride + x] : 0;
      const c = x >= bpp && y > 0 ? out[(y - 1) * stride + x - bpp] : 0;
      let v = src[x];
      if (f === 1) v += a;
      else if (f === 2) v += b;
      else if (f === 3) v += (a + b) >> 1;
      else if (f === 4) {
        const p = a + b - c; const pa = Math.abs(p - a); const pb = Math.abs(p - b); const pc = Math.abs(p - c);
        v += pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
      out[y * stride + x] = v & 255;
    }
  }
  return { w, h, bpp, px: out };
};

const mkDoc = async (tag, w, h) => {
  const doc = `pa_${tag}_${stamp}`;
  const r = await post("/api/documents", { doc_id: doc, width: w, height: h });
  if (!r?.token) return null;
  await post("/api/tools/create_layer", { layer_id: "L", name: "L" }, doc, r.token);
  return { doc, token: r.token };
};

const exportPng = async (doc, token, name) => {
  const ws = process.env.YANSHI_WORKSPACE;
  const dir = process.env.YANSHI_EXPORT_DIR || (ws ? `${ws}/exports` : null);
  if (!dir) {
    console.error("  ⊘ 不可判：找不到导出目录（试过 YANSHI_EXPORT_DIR / YANSHI_WORKSPACE/exports / YANSHI_WORKSPACE）");
    process.exit(3);
  }
  const rel = `${name}_${stamp}.png`;
  const r = await post("/api/tools/export_png", { path: rel, deterministic: true }, doc, token);
  if (r?.ok !== true) return null;
  return join(dir, rel);
};

// ---- ① red_eye：**剂量-响应**（strength 越大压得越狠，且 0 是 no-op）----
{
  const redAt = async (strength) => {
    const D = await mkDoc(`re${Math.round(strength * 100)}`, 60, 60);
    if (!D) { console.error("  ⊘ 不可判：建文档失败"); process.exit(3); }
    await post("/api/tools/fill_region", {
      layer_id: "L", shape: { type: "rect", x: 20, y: 20, w: 20, h: 20 },
      color: [220, 20, 20], opacity: 1.0,
    }, D.doc, D.token);
    await post("/api/tools/add_adjustment", {
      layer_id: "L", adjustment_type: "red_eye", params: { strength, threshold: 2.0 },
    }, D.doc, D.token);
    const f = await exportPng(D.doc, D.token, `re${Math.round(strength * 100)}`);
    if (!f) { console.error("  ⊘ 不可判：导出失败"); process.exit(3); }
    const { bpp, w, px } = readPng(f);
    return px[(30 * w + 30) * bpp];
  };
  const r0 = await redAt(0.0);
  const r25 = await redAt(0.25);
  const r50 = await redAt(0.5);
  const r100 = await redAt(1.0);
  if (r0 !== 220) {
    bad(`① red_eye 的 strength=0 必须是 **no-op**（应保持 220）⇒ 实测 ${r0}`);
  } else if (r25 < r0 && r50 < r25 && r100 < r50) {
    ok(`① red_eye 剂量-响应严格单调：0.00=${r0}｜0.25=${r25}｜0.50=${r50}｜1.00=${r100}`);
  } else {
    bad(`① red_eye 剂量-响应必须严格单调下降 ⇒ 实测 0=${r0}、0.25=${r25}、0.5=${r50}、1=${r100}`);
  }
}

// ---- ② denoise：**剂量-响应**（更强的参数必须得到更强的降噪）----
{
  const mkNoise = async (tag) => {
    const D = await mkDoc(tag, 60, 60);
    if (!D) return null;
    for (let i = 0; i < 12; i += 1) {
      const c = i % 2 === 0 ? [40, 40, 40] : [210, 210, 210];
      await post("/api/tools/fill_region", {
        layer_id: "L", shape: { type: "rect", x: 10 + i * 3, y: 10, w: 3, h: 40 }, color: c, opacity: 1.0,
      }, D.doc, D.token);
    }
    return D;
  };
  const stdOf = (file) => {
    const { bpp, w, px } = readPng(file);
    let s = 0; let s2 = 0; let n = 0;
    for (let y = 12; y < 48; y += 1) for (let x = 12; x < 46; x += 1) {
      const v = px[(y * w + x) * bpp]; s += v; s2 += v * v; n += 1;
    }
    const mean = s / n;
    return Math.sqrt(Math.max(0, s2 / n - mean * mean));
  };
  const at = async (lum) => {
    const D = await mkNoise(`dn${Math.round(lum * 100)}`);
    if (!D) { console.error("  ⊘ 不可判：建文档失败"); process.exit(3); }
    await post("/api/tools/add_adjustment", {
      layer_id: "L", adjustment_type: "denoise", params: { luminance: lum, detail: 0.0, color: 0.0 },
    }, D.doc, D.token);
    const f = await exportPng(D.doc, D.token, `dn${Math.round(lum * 100)}`);
    if (!f) { console.error("  ⊘ 不可判：导出失败"); process.exit(3); }
    return stdOf(f);
  };
  const s0 = await at(0.0);
  const s5 = await at(0.5);
  const s10 = await at(1.0);
  if (s0 <= s5 && s5 <= s10) {
    bad(`② denoise 剂量-响应必须**单调下降** ⇒ 实测 0.0=${s0.toFixed(1)}、0.5=${s5.toFixed(1)}、1.0=${s10.toFixed(1)}（在上升）`);
  } else if (!(s10 < s0 - 1.0)) {
    bad(`② denoise 最强档必须比关档降 1 以上 ⇒ 实测 ${s0.toFixed(1)} → ${s10.toFixed(1)}`);
  } else {
    ok(`② denoise 剂量-响应单调：0.0=${s0.toFixed(1)}｜0.5=${s5.toFixed(1)}｜1.0=${s10.toFixed(1)}`);
  }
}

// ---- ③ lens / ④ perspective：几何必须动 ----
const changedPixels = (f1, f2) => {
  const A = readPng(f1); const B = readPng(f2);
  if (A.w !== B.w || A.h !== B.h) return 0;
  let n = 0;
  for (let i = 0; i < A.px.length; i += A.bpp) {
    if (Math.abs(A.px[i] - B.px[i]) > 6 || Math.abs(A.px[i + 1] - B.px[i + 1]) > 6) n += 1;
  }
  return n;
};
const geoCase = async (tag, kind, params, label) => {
  const D = await mkDoc(tag, 60, 60);
  if (!D) return;
  await post("/api/tools/fill_region", {
    layer_id: "L", shape: { type: "rect", x: 5, y: 5, w: 50, h: 50 }, color: [90, 140, 200], opacity: 1.0,
  }, D.doc, D.token);
  await post("/api/tools/fill_region", {
    layer_id: "L", shape: { type: "rect", x: 25, y: 25, w: 10, h: 10 }, color: [240, 230, 60], opacity: 1.0,
  }, D.doc, D.token);
  const before = await exportPng(D.doc, D.token, `${tag}_before`);
  const r = await post("/api/tools/add_adjustment", {
    layer_id: "L", adjustment_type: kind, params,
  }, D.doc, D.token);
  const after = await exportPng(D.doc, D.token, `${tag}_after`);
  if (!before || !after) { console.error("  ⊘ 不可判：导出失败"); process.exit(3); }
  const n = changedPixels(before, after);
  if (r?.ok === true && n > 200) ok(`${label}：${n} 个像素变化（几何确实动了）`);
  else bad(`${label}：ok=${r?.ok}、变化 ${n} 个像素（应 > 200）`);
};
await geoCase("ln", "lens", { k1: 0.35, auto_crop: false }, "③ lens(k1=0.35)");
await geoCase(
  "pp", "perspective",
  { quad: [[8, 8], [52, 4], [56, 56], [4, 52]], auto_crop: false },
  "④ perspective(quad)",
);

// ---- ⑤ 幂等：`lens` 全缺省参数必须**什么都不改** ----
{
  const D = await mkDoc("idem", 60, 60);
  if (!D) { console.error("  ⊘ 不可判：建文档失败"); process.exit(3); }
  await post("/api/tools/fill_region", {
    layer_id: "L", shape: { type: "rect", x: 5, y: 5, w: 50, h: 50 }, color: [90, 140, 200], opacity: 1.0,
  }, D.doc, D.token);
  const before = await exportPng(D.doc, D.token, "idem_before");
  const r = await post("/api/tools/add_adjustment", {
    layer_id: "L", adjustment_type: "lens", params: {},
  }, D.doc, D.token);
  const after = await exportPng(D.doc, D.token, "idem_after");
  if (!before || !after) { console.error("  ⊘ 不可判：导出失败"); process.exit(3); }
  const n = changedPixels(before, after);
  if (r?.ok === true && n === 0) ok("⑤ 缺省 lens 幂等：0 个像素变化（几何底座不会无条件重采样）");
  else bad(`⑤ 缺省 lens 必须幂等 ⇒ ok=${r?.ok}、变化 ${n} 个像素（应 0）`);
}

// ---- ⑥ 退化/越界输入必须**明确拒绝**（防「静默降级」——本仓的核心对手）----
{
  const D = await mkDoc("reject", 60, 60);
  if (!D) { console.error("  ⊘ 不可判：建文档失败"); process.exit(3); }
  const cases = [
    ["非凸 quad（自交）", "perspective", { quad: [[0, 0], [50, 50], [50, 0], [0, 50]] }],
    ["共线顶点", "perspective", { quad: [[0, 0], [25, 0], [50, 0], [25, 50]] }],
    ["quad 只有 3 点", "perspective", { quad: [[0, 0], [50, 0], [25, 50]] }],
    ["k1 越界（999）", "lens", { k1: 999 }],
  ];
  const wrong = [];
  for (const [label, kind, params] of cases) {
    const r = await post("/api/tools/add_adjustment", { layer_id: "L", adjustment_type: kind, params }, D.doc, D.token);
    if (r?.ok !== false) wrong.push(`${label}（被判为接受：ok=${r?.ok}）`);
  }
  if (wrong.length === 0) {
    ok(`⑥ 退化/越界输入**全部被明确拒绝**（${cases.length} 种：非凸/共线/少点/越界）`);
  } else {
    bad(`⑥ 这些退化输入必须被拒绝 ⇒ 实测被接受：${wrong.join("、")}`);
  }
}

// ---- ⑦ 几何剂量-响应：`k1` 越大，内容面积越小（在 **200×200** 上才可测）----
{
  const W = 200;
  const inkAt = async (k1) => {
    const D = await mkDoc(`g${Math.round(k1 * 100)}`, W, W);
    if (!D) { console.error("  ⊘ 不可判：建文档失败"); process.exit(3); }
    await post("/api/tools/fill_region", {
      layer_id: "L", shape: { type: "rect", x: 40, y: 40, w: 120, h: 120 },
      color: [90, 140, 200], opacity: 1.0,
    }, D.doc, D.token);
    await post("/api/tools/add_adjustment", {
      layer_id: "L", adjustment_type: "lens", params: { k1, auto_crop: false },
    }, D.doc, D.token);
    const f = await exportPng(D.doc, D.token, `g${Math.round(k1 * 100)}`);
    if (!f) { console.error("  ⊘ 不可判：导出失败"); process.exit(3); }
    const { bpp, px } = readPng(f);
    let n = 0;
    for (let i = 0; i < px.length; i += bpp) {
      if (px[i] < 240 || px[i + 1] < 240 || px[i + 2] < 240) n += 1;
    }
    return n;
  };
  const a0 = await inkAt(0.0);
  const a10 = await inkAt(0.1);
  const a20 = await inkAt(0.2);
  const a40 = await inkAt(0.4);
  if (a0 !== 14400) {
    bad(`⑦ k1=0 时内容面积应是 120×120=14400（不该被重采样）⇒ 实测 ${a0}`);
  } else if (a10 < a0 && a20 < a10 && a40 < a20) {
    ok(`⑦ lens 几何剂量-响应严格单调：0.00=${a0}｜0.10=${a10}｜0.20=${a20}｜0.40=${a40}`);
  } else {
    bad(`⑦ lens 几何剂量-响应必须严格单调下降 ⇒ 实测 0=${a0}、0.10=${a10}、0.2=${a20}、0.4=${a40}`);
  }
}

if (fail.length > 0) {
  console.log(`\n  ✗ ${fail.length} 处不符（四个照片调整必须各有可量效果）`);
  process.exit(1);
}
console.log("\n  ✓ 四个照片调整都有可量效果（红眼压低 / 噪声下降 / 两种几何都在动）");
