#!/usr/bin/env node
//
//
//     ＋ **∴ 而** `yanshi-render::brush` 是**渲染那条路**用的** ✓
//
//
// 用法：node scripts/tool-symmetry-mirror.mjs <base-url>
const base = process.argv[2];
if (!base) {
  console.error("用法: node scripts/tool-symmetry-mirror.mjs <base-url>");
  process.exit(2);
}
const call = async (doc, token, tool, args) =>
  (
    await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args || {}),
    })
  ).json();

const main = async () => {
  const doc = "sym_" + Date.now().toString(36);
  const created = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 256, height: 256 }),
    })
  ).json();
  if (!created || !created.token) {
    console.error(`❌ 判不了：建不了文档（${JSON.stringify(created).slice(0, 160)}）⇒ 退出码 3`);
    process.exit(3);
  }
  const token = created.token;
  await call(doc, token, "create_layer", { layer_id: "L1", name: "L1" });

  // **∴ 取原始像素 ✗**：**`render_region` 给的是 **`raw_url`**（**实测回执键 ✓）
  const fetchRaw = async (value) => {
    const url = value && (value.raw_url || value.rawUrl);
    if (!url) return null;
    const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
    const response = await fetch(absolute);
    if (!response.ok) return null;
    return new Uint8Array(await response.arrayBuffer());
  };
  const renderRaw = async () => {
    const value = await call(doc, token, "render_region", {
      region: { x: 0, y: 0, w: 256, h: 256 },
      raw: true,
    });
    return fetchRaw(value);
  };
  const painted = (rgba) => {
    let count = 0;
    for (let i = 3; i < rgba.length; i += 4) if (rgba[i] !== 0) count += 1;
    return count;
  };
  /** **左右两半的最大通道差 ✗**（**∴ 全 0 ⇒ 严格镜像 ✓）★ */
  const mirrorDiff = (rgba, width, height) => {
    let worst = 0;
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width / 2; x++) {
        const mx = width - 1 - x;
        const a = (y * width + x) * 4;
        const b = (y * width + mx) * 4;
        for (let c = 0; c < 4; c++) {
          const d = Math.abs(rgba[a + c] - rgba[b + c]);
          if (d > worst) worst = d;
        }
      }
    }
    return worst;
  };

  const args = {
    layer_id: "L1",
    object_id: "sym_obj",
    brush: "100%_Opaque",
    size: 24,
    points: [
      [80, 128, 1.0],
      [80, 160, 1.0],
    ],
    color: { r: 20, g: 20, b: 200, a: 255 },
    preview: false,
  };
  const drawn = await call(doc, token, "brush_stroke", Object.assign({ symmetry: "vertical" }, args));
  if (!drawn || drawn.ok !== true) {
    console.error(`❌ 判不了：对称那一笔没落下（${JSON.stringify(drawn).slice(0, 200)}）⇒ 退出码 3`);
    process.exit(3);
  }
  const symmetric = await renderRaw();
  if (!symmetric) {
    console.error("❌ 判不了：取不回渲染的原始像素 ⇒ 退出码 3");
    process.exit(3);
  }
  const inked = painted(symmetric);
  const bad = [];
  if (inked < 200) bad.push(`① 有效样本不成立：只画上 ${inked} 个像素（太少 ⇒ 后面的比较没意义）`);
  const worst = mirrorDiff(symmetric, 256, 256);
  if (worst !== 0) bad.push(`② 垂直对称下左右必须逐位相等 ✗（实测最大通道差 ${worst}）`);

  const doc2 = doc + "_ctl";
  const created2 = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc2, width: 256, height: 256 }),
    })
  ).json();
  if (!created2 || !created2.token) {
    console.error("❌ 判不了：建不了对照文档 ⇒ 退出码 3");
    process.exit(3);
  }
  await call(doc2, created2.token, "create_layer", { layer_id: "L1", name: "L1" });
  await call(doc2, created2.token, "brush_stroke", Object.assign({}, args, { object_id: "plain_obj" }));
  const value2 = await call(doc2, created2.token, "render_region", {
    region: { x: 0, y: 0, w: 256, h: 256 },
    raw: true,
  });
  const controlPixels = await fetchRaw(value2);
  const controlWorst = controlPixels ? mirrorDiff(controlPixels, 256, 256) : null;
  if (controlWorst === null) {
    console.error("❌ 判不了：取不回对照的像素 ⇒ 退出码 3");
    process.exit(3);
  }
  if (controlWorst === 0) bad.push("③ 对照不成立：不开对称时左右**也**相等 ⇒ 这条判据没有区分力");

  console.log(`  ① 对称那一笔落在 ${inked} 个像素上`);
  console.log(`  ② 左右最大通道差 = ${worst}（要求 0）`);
  console.log(`  ③ 对照（不开对称）最大通道差 = ${controlWorst}（要求 > 0）`);
  const lower = (rgba, width, height) => {
    let worst = 0;
    for (let y = 0; y < height / 2; y++) {
      for (let x = 0; x < width; x++) {
        const my = height - 1 - y;
        const a = (y * width + x) * 4;
        const b = (my * width + x) * 4;
        for (let c = 0; c < 4; c++) {
          const d = Math.abs(rgba[a + c] - rgba[b + c]);
          if (d > worst) worst = d;
        }
      }
    }
    return worst;
  };
  const docH = `symh_${Date.now().toString(36)}`;
  const createdH = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: docH, width: 256, height: 256 }),
    })
  ).json();
  if (!createdH || !createdH.token) {
    console.error("❌ 判不了：第二个文档建不起来 ⇒ 退出码 3");
    process.exit(3);
  }
  const renderH = async () => {
    const value = await call(docH, createdH.token, "render_region", {
      region: { x: 0, y: 0, w: 256, h: 256 },
      raw: true,
    });
    return fetchRaw(value);
  };
  const baseArgsH = {
    layer_id: "L1",
    object_id: "sym_h",
    brush: "100%_Opaque",
    size: 24,
    points: [
      [128, 60, 1.0],
      [160, 60, 1.0],
    ],
    color: { r: 200, g: 20, b: 120, a: 255 },
    preview: false,
  };
  await call(docH, createdH.token, "create_layer", { layer_id: "L1", name: "L1" });
  const hOn = await call(docH, createdH.token, "brush_stroke", { ...baseArgsH, symmetry: "horizontal" });
  if (!hOn || hOn.ok !== true) {
    console.error(`❌ 判不了：带 horizontal 的那一笔没成功（${JSON.stringify(hOn).slice(0, 160)}）⇒ 退出码 3`);
    process.exit(3);
  }
  const hPixels = await renderH();
  if (!hPixels) {
    console.error("❌ 判不了：取不回 horizontal 的像素 ⇒ 退出码 3");
    process.exit(3);
  }
  const hWorst = lower(hPixels, 256, 256);
  await call(docH, createdH.token, "create_layer", { layer_id: "L2", name: "L2", z_index: 9 });
  await call(docH, createdH.token, "update_layer", { layer_id: "L1", patch: { visible: false } });
  const hOff = await call(docH, createdH.token, "brush_stroke", {
    ...baseArgsH,
    object_id: "sym_h_off",
    layer_id: "L2",
    symmetry: "none",
  });
  if (!hOff || hOff.ok !== true) {
    console.error(`❌ 判不了：对照那一笔没成功（${JSON.stringify(hOff).slice(0, 160)}）⇒ 退出码 3`);
    process.exit(3);
  }
  const hControl = await renderH();
  const hControlWorst = hControl ? lower(hControl, 256, 256) : null;
  if (hControlWorst === null) {
    console.error("❌ 判不了：取不回水平对照的像素 ⇒ 退出码 3");
    process.exit(3);
  }
  if (hWorst !== 0) bad.push(`④ 水平对称后上下最大通道差 ${hWorst}（要求 0）`);
  if (hControlWorst === 0) bad.push("④ 水平对照不成立：不开对称时上下**也**相等 ⇒ 没有区分力");
  console.log(`  ④ 水平：上下最大通道差 = ${hWorst}（要求 0）；对照 = ${hControlWorst}（要求 > 0）`);

  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ 垂直与水平对称：镜像方向逐位相等；两个方向的对照都不等（判据有区分力）");
};

await main();
