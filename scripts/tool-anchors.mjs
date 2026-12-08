#!/usr/bin/env node
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-anchors.mjs <base-url>");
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
  const W = 640;
  const H = 480;
  const doc = `an_${Date.now().toString(36)}`;
  const response = await fetch(`${base}/api/documents`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: W, height: H }),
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
  const token = created.token;
  await call(doc, token, "create_layer", { layer_id: "L1", name: "L1" });

  const POINTS = [[120, 140, 0.4], [260, 180, 0.9], [400, 150, 0.6]];
  let seq = 0;
  const stroke = (extra) => {
    seq += 1;
    return call(doc, token, "brush_stroke", {
      layer_id: "L1",
      object_id: `anchor_probe_${seq}`,
      brush: "100%_Opaque",
      size: 32,
      color: { r: 10, g: 10, b: 10, a: 255 },
      points: POINTS,
      ...(extra || {}),
    });
  };

  const first = await stroke({});
  if (!first || first.ok !== true) {
    console.error(`❌ 判不了：brush_stroke 失败（${JSON.stringify(first).slice(0, 160)}）⇒ 退出码 3`);
    process.exit(3);
  }
  const anchors = first.anchors;
  if (!anchors) {
    console.error(
      "❌ ① 回执里没有 `anchors` ⇒ 视觉锚点（data 模式）还没接上" +
        `｜现有字段：${Object.keys(first).join(",")}`,
    );
    process.exit(1);
  }
  console.log(`  ① anchors.last_stroke = ${JSON.stringify(anchors.last_stroke)}`);
  console.log(`  ② anchors.grid = ${JSON.stringify(anchors.grid)}｜canvas = ${JSON.stringify(anchors.canvas)}`);

  const bad = [];
  const near = (a, b, tol = 1.5) => Array.isArray(a) && Array.isArray(b) && Math.abs(a[0] - b[0]) <= tol && Math.abs(a[1] - b[1]) <= tol;
  const ls = anchors.last_stroke || {};
  if (!near(ls.start, [POINTS[0][0], POINTS[0][1]])) {
    bad.push(`① last_stroke.start 应为 [${POINTS[0][0]},${POINTS[0][1]}]，实测 ${JSON.stringify(ls.start)}`);
  }
  if (!near(ls.end, [POINTS[2][0], POINTS[2][1]])) {
    bad.push(`① last_stroke.end 应为 [${POINTS[2][0]},${POINTS[2][1]}]，实测 ${JSON.stringify(ls.end)}`);
  }
  const bb = ls.bbox;
  if (!Array.isArray(bb) || bb.length !== 4) {
    bad.push(`① last_stroke.bbox 应是 [x,y,w,h]，实测 ${JSON.stringify(bb)}`);
  } else {
    for (const [x, y] of [[POINTS[0][0], POINTS[0][1]], [POINTS[2][0], POINTS[2][1]]]) {
      if (x < bb[0] || x > bb[0] + bb[2] || y < bb[1] || y > bb[1] + bb[3]) {
        bad.push(`① bbox ${JSON.stringify(bb)} 没有包住端点 [${x},${y}]`);
        break;
      }
    }
  }
  if (Number(anchors.grid && anchors.grid.spacing) !== 200) {
    bad.push(`② grid.spacing 缺省应为 200，实测 ${JSON.stringify(anchors.grid)}`);
  }
  if (Number(anchors.canvas && anchors.canvas.width) !== W || Number(anchors.canvas && anchors.canvas.height) !== H) {
    bad.push(`② canvas 应为 ${W}×${H}，实测 ${JSON.stringify(anchors.canvas)}`);
  }

  const spaced = await stroke({ grid_spacing: 64 });
  const spacing = spaced && spaced.anchors && spaced.anchors.grid && spaced.anchors.grid.spacing;
  console.log(`  ② grid_spacing:64 ⇒ anchors.grid.spacing = ${spacing}`);
  if (Number(spacing) !== 64) {
    bad.push(`② 传了 grid_spacing:64 但 anchors.grid.spacing = ${JSON.stringify(spacing)}`);
  }

  const again = await stroke({});
  const pick = (v) =>
    JSON.stringify(v && v.anchors ? v.anchors : null);
  if (pick(again) !== pick(first)) {
    bad.push(`③ 同参数两次调用的 anchors 不一致：${pick(first)} vs ${pick(again)}`);
  } else {
    console.log("  ③ 确定性：两次调用的 anchors 一致");
  }

  const dual = await stroke({ anchor_mode: "dual" });
  console.log(`  ④ anchor_mode:"dual" ⇒ ok=${dual && dual.ok}｜error_code=${dual && dual.error_code}`);
  if (dual && dual.ok === true) {
    bad.push("④ `anchor_mode:\"dual\"`（两张图）本版未实现，却被**静默接受** ⇒ 应当明确报错");
  }

  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ 视觉锚点（data 模式）可用：首末点/bbox/grid/canvas 都对，可调间距，可复现，dual 明确报错");
};

await main();
