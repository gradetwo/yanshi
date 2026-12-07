#!/usr/bin/env node
//
//
//
// 用法：node scripts/tool-psd-export.mjs <base-url>
const base = process.argv[2];
if (!base) {
  console.error("用法: node scripts/tool-psd-export.mjs <base-url>");
  process.exit(2);
}
const fs = await import("node:fs");
const os = await import("node:os");
const path = await import("node:path");
const { execFileSync } = await import("node:child_process");
const { trackTemp } = await import("./lib/temp-dirs.mjs");

const call = async (doc, token, tool, args) =>
  (
    await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args || {}),
    })
  ).json();
const newDoc = async (suffix) => {
  const doc = `psdx_${suffix}_${Date.now().toString(36)}`;
  const created = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 96, height: 64 }),
    })
  ).json();
  return created && created.token ? { doc, token: created.token } : null;
};
const upload = async (doc, token, bytes) => {
  const response = await fetch(
    `${base}/api/blob?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`,
    { method: "POST", headers: { "content-type": "application/octet-stream" }, body: bytes },
  );
  const reply = await response.json().catch(() => null);
  return reply && (reply.blob_hash || reply.hash || reply.blob);
};
const fetchRaw = async (value) => {
  const u = value && (value.raw_url || value.rawUrl);
  if (!u) return null;
  const absolute = String(u).startsWith("http") ? String(u) : `${base}${u}`;
  const response = await fetch(absolute);
  return response.ok ? new Uint8Array(await response.arrayBuffer()) : null;
};
const render = async ({ doc, token }) =>
  fetchRaw(
    await call(doc, token, "render_region", {
      region: { x: 0, y: 0, w: 96, h: 64 },
      raw: true,
    }),
  );

const main = async () => {
  const source = await newDoc("src");
  if (!source) {
    console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
    process.exit(3);
  }
  await call(source.doc, source.token, "create_layer", { layer_id: "L1", name: "红层", z_index: 1 });
  await call(source.doc, source.token, "brush_stroke", {
    layer_id: "L1", object_id: "o1", brush: "100%_Opaque", size: 24,
    points: [[8, 32, 1.0], [40, 32, 1.0]], color: { r: 220, g: 30, b: 30, a: 255 }, preview: false,
  });
  await call(source.doc, source.token, "create_layer", {
    layer_id: "G1", name: "一组", type: "layer_group", z_index: 2,
  });
  await call(source.doc, source.token, "create_layer", {
    layer_id: "L2", name: "绿层", parent_id: "G1", z_index: 3,
  });
  await call(source.doc, source.token, "brush_stroke", {
    layer_id: "L2", object_id: "o2", brush: "100%_Opaque", size: 24,
    points: [[56, 32, 1.0], [88, 32, 1.0]], color: { r: 30, g: 200, b: 60, a: 255 }, preview: false,
  });
  await call(source.doc, source.token, "update_layer", {
    layer_id: "G1", patch: { opacity: 0.5 },
  });

  const exported = await call(source.doc, source.token, "export_psd_layers", {});
  if (!exported || exported.ok !== true) {
    console.error(`❌ 判不了：导出没成功（${JSON.stringify(exported).slice(0, 220)}）⇒ 退出码 3`);
    process.exit(3);
  }
  const url = String(exported.url || "");
  const absolute = url.startsWith("yanshi://blob/")
    ? `${base}/api/blob/${url.slice("yanshi://blob/".length)}`
    : url.startsWith("http")
      ? url
      : `${base}${url}`;
  const response = await fetch(absolute);
  if (!response.ok) {
    console.error(`❌ 判不了：下载导出的 PSD 失败（HTTP ${response.status}）⇒ 退出码 3`);
    process.exit(3);
  }
  const bytes = new Uint8Array(await response.arrayBuffer());
  const bad = [];
  if (!(bytes.length > 26 && bytes[0] === 0x38 && bytes[1] === 0x42 && bytes[2] === 0x50 && bytes[3] === 0x53)) {
    bad.push(`① 导出的字节不是 PSD（前 4 字节 ${Array.from(bytes.slice(0, 4))}）`);
  }

  const back = await newDoc("back");
  const hash = back ? await upload(back.doc, back.token, bytes) : null;
  if (!back || !hash) {
    console.error("❌ 判不了：往返那一路没建起来 ⇒ 退出码 3");
    process.exit(3);
  }
  const reimported = await call(back.doc, back.token, "import_psd_layers", { blob_hash: hash });
  if (!reimported || reimported.ok !== true) {
    bad.push(`② 导出的 PSD 再也导不回来（${JSON.stringify(reimported).slice(0, 200)}）`);
  }
  const ours = await render(source);
  const theirs = await render(back);
  let inked = 0;
  let worst = 0;
  let sum = 0;
  let within8 = 0;
  if (!ours || !theirs) {
    bad.push("② 取不回两边的渲染（判据自己坏了）");
  } else if (ours.length !== theirs.length) {
    bad.push(`② 两边尺寸不同（${ours.length} vs ${theirs.length}）`);
  } else {
    for (let i = 0; i < ours.length; i += 4) {
      const isWhite = ours[i] >= 250 && ours[i + 1] >= 250 && ours[i + 2] >= 250;
      if (isWhite) continue;
      inked += 1;
      let here = 0;
      for (let c = 0; c < 3; c++) {
        const d = Math.abs(ours[i + c] - theirs[i + c]);
        worst = Math.max(worst, d);
        here = Math.max(here, d);
        sum += d;
      }
      if (here <= 8) within8 += 1;
    }
    if (inked < 800) bad.push(`② 有墨像素太少（${inked}）⇒ 这条比较没有说服力`);
    const mean = inked ? sum / (inked * 3) : 0;
    const covered = inked ? within8 / inked : 0;
    if (mean > 2) bad.push(`② 往返后平均通道差 ${mean.toFixed(2)} > 2`);
    if (covered < 0.98) bad.push(`② 只有 ${(covered * 100).toFixed(1)}% 的有墨像素差 ≤ 8（要求 ≥ 98%）`);
  }
  const listed = await call(back.doc, back.token, "list_layers", {});
  const names = ((listed && (listed.layers || listed.items)) || []).map((l) => l.name);
  const keptNames = ["红层", "一组", "绿层"].filter((n) => names.includes(n));

  let imLayers = null;
  let imNote = "未做（这台机器上没有 magick）";
  const file = trackTemp(path.join(fs.mkdtempSync(path.join(os.tmpdir(), "yanshi-psd-")), "out.psd"));
  try {
    fs.writeFileSync(file, bytes);
    const out = execFileSync("magick", ["identify", file], { encoding: "utf8", timeout: 60000 });
    imLayers = out.trim().split("\n").filter(Boolean).length;
    imNote = `magick 认出 ${imLayers} 层`;
    if (imLayers < 3) bad.push(`③ ImageMagick 只认出 ${imLayers} 层（应 ≥ 3：红层＋组＋绿层）`);
  } catch (error) {
    if (error && /ENOENT/.test(String(error.code || error.message))) {
      imNote = "未做（这台机器上没有 magick）";
    } else {
      bad.push(`③ ImageMagick 读不了导出的文件：${String(error.message).slice(0, 160)}`);
    }
  }

  console.log(`  ① 导出 ${bytes.length} 字节，签名 8BPS=${bytes[0] === 0x38}`);
  console.log(
    `  ② 往返：有墨像素 ${inked}，最大差 ${worst}（仅记录）、平均差 ${inked ? (sum / (inked * 3)).toFixed(2) : "?"}（要求 ≤ 2）、差≤8 的比例 ${inked ? ((within8 / inked) * 100).toFixed(1) : "?"}%（要求 ≥ 98%）；名字 ${keptNames.length}/3（${keptNames.join("、")}）`,
  );
  console.log(`  ③ 独立读者：${imNote}`);
  if (keptNames.length !== 3) bad.push(`② 图层名没全活下来（${names.join("、")}）`);
  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ 导出是合法 PSD、往返像素一致、图层名与组都活了下来");
};

await main();
