#!/usr/bin/env node
//
//
//
//
//
//
// 用法：node scripts/tool-draw-text-font.mjs <base-url>
const base = process.argv[2];
if (!base) {
  console.error("用法: node scripts/tool-draw-text-font.mjs <base-url>");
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
  const doc = `dtf_${Date.now().toString(36)}`;
  const created = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 512, height: 320 }),
    })
  ).json();
  if (!created || !created.token) {
    console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
    process.exit(3);
  }
  const token = created.token;
  const layer = await call(doc, token, "create_layer", { layer_id: "L1", name: "L1" });
  if (!layer || layer.ok !== true) {
    console.error(`❌ 判不了：建不了图层 ⇒ 退出码 3`);
    process.exit(3);
  }

  const fonts = await call(doc, token, "list_fonts", {});
  if (!fonts || fonts.ok !== true) {
    console.error(`❌ ① 服务端没有字体枚举入口（list_fonts 不成立：${JSON.stringify(fonts).slice(0, 180)}）`);
    process.exit(1);
  }
  const list = (fonts.fonts || []).map((f) => (typeof f === "string" ? f : f.family)).filter(Boolean);
  const unique = [...new Set(list)];
  console.log(`  ① list_fonts：${unique.length} 支（示例：${unique.slice(0, 4).join("｜")}）`);
  if (unique.length < 2) {
    console.error(`❌ 判不了：这台机器只枚举到 ${unique.length} 支字体 ⇒ 凑不出两支来比 ⇒ 退出码 3`);
    process.exit(3);
  }

  const fingerprintOf = async (objectId) => {
    const objects = await call(doc, token, "list_objects", {});
    const target = ((objects && (objects.objects || objects.items)) || []).find(
      (o) => String(o.object_id || o.id) === objectId,
    );
    const bb = target && (target.bbox || target.bounds);
    const region = Array.isArray(bb) && bb.length === 4
      ? { x: Math.max(0, Math.floor(bb[0]) - 4), y: Math.max(0, Math.floor(bb[1]) - 4), w: Math.max(1, Math.ceil(bb[2]) + 8), h: Math.max(1, Math.ceil(bb[3]) + 8) }
      : { x: 0, y: 0, w: 512, h: 320 };
    const raw = await call(doc, token, "render_region", { region, raw: true });
    const url = raw && (raw.raw_url || raw.rawUrl);
    if (!url) return null;
    const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
    const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
    let ink = 0;
    let sum = 0;
    for (let i = 0; i < bytes.length; i += 4) {
      const white = bytes[i] >= 250 && bytes[i + 1] >= 250 && bytes[i + 2] >= 250;
      if (!white) ink += 1;
      sum = (sum * 31 + bytes[i] + bytes[i + 1] * 3 + bytes[i + 2] * 7) >>> 0;
    }
    return { ink, fingerprint: sum, region };
  };

  const draw = async (objectId, font) => {
    const replied = await call(doc, token, "draw_text", {
      layer_id: "L1",
      object_id: objectId,
      data: {
        text: "FontAB",
        font,
        size: 48,
        color: "#101010",
        position: [40, 40 + (objectId === "t1" ? 0 : 90)],
        align: "left",
      },
    });
    const measured = replied && replied.ok === true ? await fingerprintOf(objectId) : null;
    console.log(
      `  ${font === "builtin" ? "内置位图" : "字体 " + font}：ok=${replied && replied.ok}｜墨 ${measured ? measured.ink : "?"}｜指纹 ${measured ? measured.fingerprint : "?"}｜区域 ${measured ? JSON.stringify(measured.region) : "?"}`,
    );
    return { replied, measured };
  };

  const samples = unique.slice(0, 6);
  const drawn = [];
  for (let i = 0; i < samples.length; i += 1) {
    drawn.push(await draw("t" + i, samples[i]));
  }
  // ④ builtin（老路径零回归）
  const c = await draw("tbuiltin", "builtin");
  const distinct = new Set(drawn.filter((d) => d.measured).map((d) => d.measured.fingerprint));
  console.log(`  ② 试了 ${samples.length} 支字体 ⇒ 出现 ${distinct.size} 种指纹`);

  const bad = [];
  const failures = drawn.filter((d) => !d.replied || d.replied.ok !== true || !d.measured);
  if (failures.length) bad.push(`② 有 ${failures.length} 支字体画不出来`);
  if (!c.replied || c.replied.ok !== true || !c.measured) bad.push("④ font=builtin 画不出来（老路径回归）");
  const inked = drawn.filter((d) => d.measured && d.measured.ink >= 30);
  if (!inked.length) {
    bad.push("③ 所有真字体画面上都没有墨 ⇒ 这条比较没有说服力");
  } else if (distinct.size < 2) {
    bad.push(`② 试了 ${samples.length} 支不同字体，指纹只有 ${distinct.size} 种 ⇒ font 参数没有真的生效`);
  }
  if (c.measured && inked.length && c.measured.fingerprint === inked[0].measured.fingerprint) {
    bad.push("④ builtin 与真字体画出来相同 ⇒ 真字体那条路其实没走");
  }
  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log(
    `✓ 服务端真字体生效：试了 ${samples.length} 支出现 ${distinct.size} 种不同墨迹，builtin 仍可用且与它们不同`,
  );
};

await main();
