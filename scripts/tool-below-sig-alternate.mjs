#!/usr/bin/env node
//
//     ＋ **∴ 但**（第 250 轮读代码发现 ✓）：**命中判定（`render.rs:1868`）**只看旧的
//
//
//
//
// 用法：node scripts/tool-below-sig-alternate.mjs <base-url>
const base = process.argv[2];
if (!base) {
  console.error("用法: node scripts/tool-below-sig-alternate.mjs <base-url>");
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
  const doc = "sigalt_" + Date.now().toString(36);
  const created = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 768, height: 768 }),
    })
  ).json();
  if (!created || !created.token) {
    console.error(`❌ 判不了：建不了文档（${JSON.stringify(created).slice(0, 160)}）⇒ 退出码 3`);
    process.exit(3);
  }
  const token = created.token;
  const ids = ["S0", "S1", "S2", "S3", "S4"];
  for (const id of ids) await call(doc, token, "create_layer", { layer_id: id, name: id });
  const stroke = (layer, dx) =>
    call(doc, token, "brush_stroke", {
      layer_id: layer,
      brush: "100%_Opaque",
      size: 30,
      points: [
        [150 + dx, 150, 1.0],
        [350 + dx, 350, 1.0],
      ],
      color: { r: 180, g: 60, b: 200, a: 255 },
      preview: false,
    });
  for (const id of ids) await stroke(id, 0);
  const region = { x: 0, y: 0, w: 256, h: 256 };
  const render = (extra) =>
    call(doc, token, "render_region", Object.assign({ region, raw: true }, extra || {}));
  const bump = (dx) => stroke("S4", dx);

  await bump(21);
  await render({ active_layer: "S2" });
  const first = await render({ active_layer: "S2" });

  await bump(22);
  const other = await render({ active_layer: "S4" });

  await bump(23);
  const back = await render({ active_layer: "S2" });

  await stroke("S0", 12);
  await bump(24);
  const control = await render({ active_layer: "S2" });

  console.log(
    `  ① 切点 S2（预热后）    ⇒ below_reused = ${first.below_reused}｜frame_reused = ${first.frame_reused}`,
  );
  console.log(
    `  ② 切点 S4（覆盖旧字段）⇒ below_reused = ${other.below_reused}｜frame_reused = ${other.frame_reused}`,
  );
  console.log(
    `  ③ 回到切点 S2          ⇒ below_reused = ${back.below_reused}｜frame_reused = ${back.frame_reused}`,
  );
  console.log(
    `  ④ 对照：改 S0（切点之下）⇒ below_reused = ${control.below_reused}｜frame_reused = ${control.frame_reused}`,
  );

  const bad = [];
  if (first.frame_reused === true) {
    console.error("❌ 判不了：① 那次被**外层**整幅命中 ⇒ 渲染器没跑 ⇒ 这条判据量不到 below");
    process.exit(3);
  }
  if (back.below_reused !== true) {
    bad.push("③ 回到原切点必须复用（`by_sig` 里那一组还在）");
  }
  if (control.below_reused === true) {
    bad.push("④ 对照：改了切点之下的层之后**不该**复用");
  }
  if (bad.length) {
    console.error(`❌ ${bad.length} 项没通过：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ 交替切点靠 `by_sig` 命中；改了下方内容则不复用（对照也成立）");
};

await main();
