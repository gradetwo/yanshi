#!/usr/bin/env node
//
//
//
//
//
// 用法：node scripts/tool-list-brushes.mjs <base-url>
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-list-brushes.mjs <base-url>");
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
  const doc = `lb_${Date.now().toString(36)}`;
  const created = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 256, height: 256 }),
    })
  ).json();
  if (!created || !created.token) {
    console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
    process.exit(3);
  }
  const token = created.token;
  const all = await call(doc, token, "list_brushes", {});
  if (!all || all.ok !== true) {
    console.error(`❌ 判不了：list_brushes 调用失败（${JSON.stringify(all).slice(0, 160)}）⇒ 退出码 3`);
    process.exit(3);
  }
  const list = all.brushes || [];
  console.log(`  ① 笔刷数：${list.length}（其中 ${list.filter((b) => b.params).length} 条带 params）`);
  console.log(`  ③ canonical_param_names：${(all.canonical_param_names || []).length} 个`);
  const filtered = await call(doc, token, "list_brushes", { filter: "oil" });
  const flist = (filtered && filtered.brushes) || [];
  console.log(`  ④ filter:"oil" ⇒ ${flist.length} 支`);

  const bad = [];
  if (list.length < 100) {
    bad.push(`① 只列出 ${list.length} 支笔刷 ⇒ 没把 assets/brushes 里的 .myb 列出来（要求 ≥100）`);
  }
  const missingParams = list.filter((b) => !b.params && !b.note && !b.error);
  if (missingParams.length) {
    bad.push(`② 有 ${missingParams.length} 条既没有 params 也没有说明（不许假裝有参数）`);
  }
  const names = all.canonical_param_names || [];
  for (const needed of ["smudge", "opaque", "radius_logarithmic"]) {
    if (!names.includes(needed)) {
      bad.push(`③ canonical_param_names 里没有「${needed}」⇒ brush_params 的字段名无从发现`);
    }
  }
  const withField = list.filter((b) => typeof b.pressure_sensitive === "boolean");
  console.log(`  ⑤ pressure_sensitive 字段：${withField.length}/${list.length} 条有`);
  if (withField.length < list.length - 5) {
    bad.push(`⑤ 只有 ${withField.length}/${list.length} 条带 pressure_sensitive 布尔字段`);
  }
  const pencil = list.find((b) => String(b.name).startsWith("2B_pencil"));
  if (!pencil) {
    console.error("❌ 判不了：列表里没有 2B_pencil（判据自身前置不成立）⇒ 退出码 3");
    process.exit(3);
  }
  console.log(
    `  ⑤ 2B_pencil：sensitive=${pencil.pressure_sensitive}｜settings=${JSON.stringify(pencil.pressure_settings)}`,
  );
  if (pencil.pressure_sensitive !== true) {
    bad.push("⑤ 2B_pencil 应当被标成压感敏感（实测墨量 1023→3470 ✓）");
  }
  if (!Array.isArray(pencil.pressure_settings) || !pencil.pressure_settings.includes("opaque")) {
    bad.push("⑤ pressure_settings 应当列出吃压感的设置（2B_pencil 里含 opaque）");
  }
  if (!filtered || filtered.ok !== true) {
    bad.push(`④ 带 filter 的调用失败（${JSON.stringify(filtered).slice(0, 140)}）`);
  } else if (flist.length >= list.length) {
    bad.push(`④ filter:"oil" 没有过滤（${flist.length} vs 全量 ${list.length}）`);
  } else if (flist.some((b) => !String(b.name || "").toLowerCase().includes("oil"))) {
    bad.push("④ filter:\"oil\" 的结果里有名字不含 oil 的条目");
  }

  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log(
    `✓ list_brushes 真能列笔刷：${list.length} 支（≥100）、带 ${names.length} 个规范字段名、filter 生效`,
  );
};

await main();
