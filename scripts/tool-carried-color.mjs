#!/usr/bin/env node
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-carried-color.mjs <base-url>");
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

let seq = 0;
const newDoc = async (tag) => {
  seq += 1;
  const doc = `cc_${tag}_${Date.now().toString(36)}_${seq}`;
  const response = await fetch(`${base}/api/documents`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 384, height: 384 }),
  });
  const text = await response.text();
  let created = null;
  try {
    created = JSON.parse(text);
  } catch {
    console.error(`❌ 判不了：/api/documents 回的不是 JSON（HTTP ${response.status}）：${text.slice(0, 120)}`);
    process.exit(3);
  }
  if (!created || !created.token) {
    console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
    process.exit(3);
  }
  await call(doc, created.token, "create_layer", { layer_id: "L1", name: "L1" });
  return { doc, token: created.token };
};

const BAND_Y = 208;
const BAND_TOP = 160;
const RED = { r: 220, g: 30, b: 30, a: 255 };

const readRegion = async (doc, token) => {
  const raw = await call(doc, token, "render_region", {
    region: { x: 0, y: 0, w: 384, h: 384 },
    raw: true,
  });
  const url = raw && (raw.raw_url || raw.rawUrl);
  if (!url) return null;
  const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
  const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
  const W = Number(raw.width || 384);
  const H = Number(raw.height || 384);
  if (W * H * 4 !== bytes.length) return null;
  const pixel = (x, y) => {
    const at = (y * W + x) * 4;
    return [bytes[at], bytes[at + 1], bytes[at + 2]];
  };
  const isRed = (x, y) => {
    const [r, g, b] = pixel(x, y);
    return r > 120 && r > g + 50 && r > b + 50;
  };
  let fingerprint = 0;
  for (let i = 0; i < bytes.length; i += 4) {
    fingerprint = (fingerprint * 31 + bytes[i] + bytes[i + 1] * 3 + bytes[i + 2] * 7) >>> 0;
  }
  return { W, H, pixel, isRed, fingerprint };
};

const redAbove = (view) => {
  let count = 0;
  for (let y = 0; y < BAND_TOP; y += 1) {
    for (let x = 0; x < view.W; x += 1) {
      if (view.isRed(x, y)) count += 1;
    }
  }
  return count;
};

const paintBand = (doc, token, objectId) =>
  call(doc, token, "brush_stroke", {
    layer_id: "L1",
    object_id: objectId,
    brush: "100%_Opaque",
    size: 96,
    color: RED,
    points: [[60, BAND_Y], [324, BAND_Y]],
  });

const main = async () => {
  const bad = [];

  const drag = await newDoc("drag");
  await paintBand(drag.doc, drag.token, "band");
  const before = await readRegion(drag.doc, drag.token);
  if (!before) {
    console.error("❌ 判不了：量不到底稿渲染 ⇒ 退出码 3");
    process.exit(3);
  }
  const beforeAbove = redAbove(before);
  console.log(`  ① 底稿（96px 红带，上边缘约 y=${BAND_TOP}）：带外红像素 = ${beforeAbove}`);

  const smear = await call(drag.doc, drag.token, "brush_stroke", {
    layer_id: "L1",
    object_id: "smear",
    brush: "Blender",
    size: 48,
    points: [[192, BAND_Y, 1.0], [192, 100, 1.0]],
    brush_params: { smudge_length: 3.0 },
  });
  if (!smear || smear.ok !== true) {
    console.error(
      `❌ 判不了：Blender 那一笔没成功（${JSON.stringify(smear).slice(0, 160)}）⇒ 退出码 3`,
    );
    process.exit(3);
  }
  const after = await readRegion(drag.doc, drag.token);
  if (!after) {
    console.error("❌ 判不了：量不到揉合之后的渲染 ⇒ 退出码 3");
    process.exit(3);
  }
  const afterAbove = redAbove(after);
  console.log(
    `  ② Blender 拖出带外之后：带外红像素 = ${afterAbove}（底稿 ${beforeAbove}）｜取样 y=120 rgb(${after.pixel(192, 120).join(",")})`,
  );

  const mix = await newDoc("mix");
  await paintBand(mix.doc, mix.token, "band");
  await call(mix.doc, mix.token, "brush_stroke", {
    layer_id: "L1",
    object_id: "paint",
    brush: "blend+paint",
    size: 48,
    color: { r: 20, g: 40, b: 220, a: 255 },
    points: [[60, BAND_Y], [324, BAND_Y]],
  });
  const mixed = await readRegion(mix.doc, mix.token);
  if (!mixed) {
    console.error("❌ 判不了：量不到带色揉合的渲染 ⇒ 退出码 3");
    process.exit(3);
  }
  let meanR = 0;
  let meanB = 0;
  let n = 0;
  for (let y = BAND_Y - 8; y < BAND_Y + 16; y += 1) {
    for (let x = 60; x < 320; x += 1) {
      const [r, , b] = mixed.pixel(x, y);
      meanR += r;
      meanB += b;
      n += 1;
    }
  }
  meanR /= Math.max(1, n);
  meanB /= Math.max(1, n);
  console.log(
    `  ③ 带色揉合（蓝画在红上）：区域均值 r=${meanR.toFixed(0)} b=${meanB.toFixed(0)}（纯蓝 r≈20）`,
  );

  const plain = await newDoc("plain");
  await paintBand(plain.doc, plain.token, "band");
  const plainBefore = await readRegion(plain.doc, plain.token);
  await call(plain.doc, plain.token, "brush_stroke", {
    layer_id: "L1",
    object_id: "plain",
    brush: "100%_Opaque",
    size: 48,
    color: { r: 20, g: 40, b: 220, a: 255 },
    points: [[192, BAND_Y, 1.0], [192, 100, 1.0]],
  });
  const plainAfter = await readRegion(plain.doc, plain.token);
  const plainAbove = redAbove(plainAfter);
  console.log(
    `  ④ 阴性对照（非揉合笔刷同几何）：带外红像素 = ${plainAbove}（底稿 ${redAbove(plainBefore)}）`,
  );

  const again = await newDoc("again");
  await paintBand(again.doc, again.token, "band");
  await call(again.doc, again.token, "brush_stroke", {
    layer_id: "L1",
    object_id: "smear",
    brush: "Blender",
    size: 48,
    points: [[192, BAND_Y, 1.0], [192, 100, 1.0]],
    brush_params: { smudge_length: 3.0 },
  });
  const againView = await readRegion(again.doc, again.token);

  if (beforeAbove !== 0) {
    bad.push(`① 底稿在带外就有红（${beforeAbove}）⇒ 前提不成立`);
  }
  if (afterAbove <= 0) {
    bad.push(
      "② `Blender` 从带中心往带外拖之后，带外**没有**红 ⇒ 脏笔拾取没把颜料带出来" +
        "（把 `smudge_dab` 的调用删掉、或 amount 为 0 时就会这样）",
    );
  }
  if (meanR < 60) {
    bad.push(`③ 带色揉合没有把红带出来（区域均值 r=${meanR.toFixed(0)}，要求 ≥60）`);
  }
  if (plainAbove > 0) {
    bad.push(`④ 阴性对照失败：非揉合笔刷也把红带到带外（${plainAbove}）⇒ 判据没有区分力`);
  }
  if (!againView || againView.fingerprint !== after.fingerprint) {
    bad.push(
      `⑤ 同配方两次渲染不一致（${after ? after.fingerprint : "?"} vs ${againView ? againView.fingerprint : "?"}）`,
    );
  }

  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log(
    `✓ 脏笔拾取生效：纯揉合把红拖到带外（${beforeAbove} ⇒ ${afterAbove} 个红像素，y=120 处 rgb(${after.pixel(192, 120).join(",")})），` +
      `带色揉合混出红蓝同在（r=${meanR.toFixed(0)}），阴性对照 0，且可复现`,
  );
};

await main();
