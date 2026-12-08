#!/usr/bin/env node
// 变异记录（恢复自 e7e20c389^，日记注释剥离时被删）：
// 我第一次漏了「类型应为」，于是变异明明红了行为、判据却没认出来（退 0）。
import { readFileSync, readdirSync } from "node:fs";

const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-region-shape-parity.mjs <base> <doc> <token>");
  process.exit(3);
}
const src = (function () {
  const dir = new URL("../crates/yanshi-server/src/", import.meta.url);
  const text = readdirSync(dir)
    .filter((n) => /^tools.*\.rs$/.test(n))
    .sort()
    .map((n) => readFileSync(new URL(n, dir), "utf8"))
    .join("\n");
  if (text.length < 10000) {
    console.error("  ⊘ 不可判：tools*.rs 拼起来不到 10000 字节（枚举或读取坏了）");
    process.exit(3);
  }
  return text;
})();
const call = async (name, args) => {
  const url = `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  const reply = await fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args) });
  return await reply.json();
};
const regionConsts = new Set(
  [...src.matchAll(/const\s+(\w+)(?::[^=]+)?=\s*&\[([\s\S]*?)\];/g)]
    .filter((m) => m[2].includes('param!("region"'))
    .map((m) => m[1]),
);
const defRe = /(?:tool!\("|ToolSpec\s*\{\s*name:\s*")([a-z0-9_]+)"/g;
const defs = [...src.matchAll(defRe)];
const tools = defs
  .map((m, i) => {
    const chunk = src.slice(m.index, i + 1 < defs.length ? defs[i + 1].index : undefined);
    const hasRegion = chunk.includes('param!("region"')
      || [...regionConsts].some((c) => new RegExp(`\\b${c}\\b`).test(chunk));
    return { name: m[1], hasRegion };
  })
  .filter((t) => t.hasRegion);
if (tools.length < 3) { console.log(`  ✗ 只从源码里找到 ${tools.length} 个带 region 的工具 ⇒ 判据跑不了`); process.exit(3); }

let bad = 0;
console.log(`  源码里带 region 的工具：${tools.length} 个 ✓`);
for (const { name } of tools) {
  const reply = await call(name, { region: [0, 0, 8, 8] });
  const detail = JSON.stringify(reply.context ?? reply).slice(0, 160);
const rejectsRegion = /region/.test(detail) && /不接受|必须是|类型应为|invalid type|expected/i.test(detail);
  console.log(`  ${rejectsRegion ? "✗" : "✓"} ${name}：${rejectsRegion ? "**拒绝数组形状** ✗" : "接受数组形状 ✓"}（${detail.slice(0, 80)}）`);
  if (rejectsRegion) bad += 1;
}
if (bad) { console.log(`  ✗ ${bad} 个工具不接受 [x,y,w,h] 形状的 region`); process.exit(1); }
console.log(`  ✓ ${tools.length} 个工具的 region 都接受数组形状（与解析层 parse_bbox 一致）`);
