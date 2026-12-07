#!/usr/bin/env node
//
//
//
//
//
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { execFileSync } from "node:child_process";

const INDEX = "web/assets-index.json";
const TRACKED_KINDS = [["palette", "assets/palettes"], ["texture", "assets/textures"]];
const UNTRACKED_KINDS = ["brush", "medium"];

const failures = [];
let ranCount = 0;
let okCount = 0;
const check = (ok, label, detail) => {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  ranCount += 1;
  if (ok) okCount += 1; else failures.push(label + (detail ? "：" + detail : ""));
};

let trackedNames;
try {
  trackedNames = (dir) => execFileSync("git", ["ls-files", dir], { encoding: "utf8" })
    .split("\n").filter(Boolean).map((p) => p.slice(dir.length + 1));
  trackedNames("assets/palettes");
} catch (e) {
  console.error(`✗ 取不到 git 跟踪清单 ⇒ 前提不成立（不是产品失败）⇒ 退出码 3（${String(e).slice(0, 120)}）`);
  process.exit(3);
}
if (!existsSync(INDEX)) {
  console.error(`✗ 缺少 ${INDEX} ⇒ 前提不成立（不是产品失败）⇒ 退出码 3`);
  process.exit(3);
}
let index;
try {
  index = JSON.parse(readFileSync(INDEX, "utf8"));
} catch (e) {
  check(false, "资产索引必须是合法 JSON", String(e).slice(0, 120));
  console.error(`  结论：✗ ${failures.length} 条失败`);
  process.exit(1);
}

console.log("① 索引覆盖四类（**不许整类消失 ✓**）：");
for (const kind of [...TRACKED_KINDS.map(([k]) => k), ...UNTRACKED_KINDS]) {
  check(Array.isArray(index[kind]), `索引里有 ${kind} 这一类`, Array.isArray(index[kind]) ? `${index[kind].length} 项` : String(index[kind]));
}

console.log("");
console.log("② 索引列的文件必须真的在包里（**两边都比 ✗ 单向等于没比 ✓**）：");
for (const [kind, dir] of TRACKED_KINDS) {
  const inIndex = new Set((index[kind] || []).map((x) => x.name));
  const tracked = new Set(trackedNames(dir));
  const phantom = [...inIndex].filter((n) => !tracked.has(n));
  const forgotten = [...tracked].filter((n) => !inIndex.has(n));
  check(phantom.length === 0 && forgotten.length === 0,
    `${kind}：索引与 ${dir}/ 的文件**一一对应**`,
    phantom.length || forgotten.length
      ? `索引有而包里没有 ${phantom.length}（${phantom.slice(0, 7).join(",")}）｜包里有而索引漏 ${forgotten.length}（${forgotten.slice(0, 7).join(",")}）`
      : `${tracked.size} 项 ✓`);
}

console.log("");
console.log("③ 索引里写的 `bytes` 必须是真大小（**否则前端按大小做的决定全是错的 ✓**）：");
for (const [kind, dir] of TRACKED_KINDS) {
  const wrong = [];
  for (const it of index[kind] || []) {
    const f = `${dir}/${it.name}`;
    if (!existsSync(f)) { wrong.push(`${it.name}（文件不在）`); continue; }
    const real = statSync(f).size;
    if (real !== it.bytes) wrong.push(`${it.name}：索引写 ${it.bytes}｜实际 ${real}`);
  }
  check(wrong.length === 0, `${kind}：每项的 bytes 与磁盘一致`,
    wrong.length ? `${wrong.length} 项不对 ⇒ ${wrong.slice(0, 3).join(" ｜ ")}` : `${(index[kind] || []).length} 项 ✓`);
}

console.log("");
console.log("④ 不许悄悄漏掉一整类（**跟踪状态变了 ⇒ 这里必须红 ✓**）：");
const UNTRACKED_DIRS = { brush: "web/brushes", medium: "web/mediums",
                         palette: "web/palettes", texture: "web/textures" };
let skipped = 0;
for (const [kind, dir] of Object.entries(UNTRACKED_DIRS)) {
  const nowTracked = trackedNames(dir);
  if (!existsSync(dir)) {
    console.log(`  ⊘ 跳过 ${kind}：${dir}/ 不存在（干净签出的常态）⇒ 本条不判定`);
    skipped += 1;
    continue;
  }
  check(nowTracked.length === 0,
    `${kind}：${dir}/ 仍然不在 git 跟踪里（**∴ 所以不比它 ✗ 一旦开始跟踪 ⇒ 要加进 TRACKED_KINDS ✓**）`,
    nowTracked.length ? `${dir}/ 已被跟踪 ${nowTracked.length} 个 ⇒ 本判据的比对清单过期了 ✗`
      : `目录在（${readdirSync(dir).length} 个文件）⇒ 确实靠发布流水线建 ✓`);
}

console.log("");
if (okCount + failures.length !== ranCount) {
  console.error(`  ✗ 计数不自洽：通过 ${okCount} ＋ 失败 ${failures.length} ≠ 跑过 ${ranCount} ⇒ 判据自己坏了 ✗`);
  process.exit(3);
}
console.log(`  计数自洽：通过 ${okCount} ＋ 失败 ${failures.length} = 跑过 ${ranCount} 条 ✓`);
if (failures.length) {
  console.log(`  结论：✗ 资产索引与包内文件不一致（${failures.length} 条）｜⇒ 面板会列出点了 404 的项 ✓`);
  for (const line of failures) console.error("   - " + line);
  process.exit(1);
}
console.log(`  结论：✓ 资产索引与包内文件一一对应（通过 ${okCount} 条${skipped ? `｜⊘ 明确跳过 ${skipped} 条：那两类靠发布流水线建 ✓` : ""}）`);
process.exit(0);
