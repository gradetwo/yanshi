#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// **∴ 用法 ✗**：`node scripts/tool-struct-mutation-census.mjs <文件> [结构名]` ★
// **∴ 退出码 ✗**：**0 ⇒ 无可疑**｜**1 ⇒ 有可疑（**需要人看 ✓）｜**2 ⇒ 用法错** ✓ ★
import { readFileSync } from "node:fs";

const looksLikeFile = (arg) => !!arg && !/^[a-z]+:\/\//i.test(arg) && !arg.startsWith("-");
if (!looksLikeFile(process.argv[2])) {
  console.error("  ⓘ 第一个参数不像文件（运行器的约定是 <base-url> <doc> <token>）⇒ 用默认目标：crates/yanshi-render/src/tile.rs Tile");
  process.argv[2] = "crates/yanshi-render/src/tile.rs";
  process.argv[3] = "Tile";
}
const [, , file, onlyStruct] = process.argv;

const lines = readFileSync(file, "utf8").split("\n");

const structs = [];
for (let i = 0; i < lines.length; i += 1) {
  const m = lines[i].match(/^\s*(?:pub(?:\([^)]*\))?\s+)?struct\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{/);
  if (!m) continue;
  if (onlyStruct && m[1] !== onlyStruct) continue;
  let depth = 0;
  const fields = [];
  for (let j = i; j < lines.length; j += 1) {
    depth += (lines[j].match(/\{/g) || []).length;
    depth -= (lines[j].match(/\}/g) || []).length;
    if (j > i) {
      const f = lines[j].match(/^\s{4,}(?:pub(?:\([^)]*\))?\s+)?([a-z_][a-z0-9_]*)\s*:/);
      if (f) fields.push(f[1]);
    }
    if (depth <= 0 && j > i) {
      structs.push({ name: m[1], start: i, end: j, fields });
      break;
    }
  }
}

if (structs.length === 0) {
  console.error(`找不到结构体${onlyStruct ? " " + onlyStruct : ""}（文件：${file}）`);
  process.exit(2);
}

const fns = [];
for (let i = 0; i < lines.length; i += 1) {
  const m = lines[i].match(/^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?fn\s+([a-z_][a-z0-9_]*)\s*\(/);
  if (!m) continue;
  const indent = lines[i].match(/^\s*/)[0].length;
  let j = i + 1;
  for (; j < lines.length; j += 1) {
    if (/^\s*\}/.test(lines[j]) && lines[j].match(/^\s*/)[0].length === indent) break;
  }
  fns.push({ name: m[1], start: i, end: j });
}

let suspicious = 0;
for (const st of structs) {
  console.log(`\n== ${st.name}（${file}）｜字段 ${st.fields.length} 个 ==`);
  const writes = new Map(st.fields.map((f) => [f, []]));
  for (const fn of fns) {
    for (let i = fn.start; i <= fn.end && i < lines.length; i += 1) {
      for (const f of st.fields) {
        const re = new RegExp(
          `self\\.${f}\\b(?:\\s*\\[[^\\]]*\\])?\\s*(?:=[^=]|\\+=|-=|\\*=|/=|\\.push|\\.insert|\\.remove|\\.clear|\\.extend|\\.copy_from_slice|\\.chunks_exact_mut|\\.iter_mut)`
        );
        if (re.test(lines[i])) writes.get(f).push(fn.name);
      }
    }
  }
  const mutating = fns.filter((fn) =>
    st.fields.some((f) => writes.get(f).includes(fn.name))
  );
  console.log(`   变更该结构的函数：${mutating.length} 个 ⇒ ${mutating.map((f) => f.name).join(", ") || "（无）"}`);
  for (const f of st.fields) {
    const w = [...new Set(writes.get(f))];
    console.log(`   · ${f.padEnd(20)} 写入于 ${w.length} 个函数${w.length ? "：" + w.join(", ") : "（★ 从不写入 ⇒ 只读或漏更新）"}`);
    if (w.length === 0) {
      console.log("     ↑ 构造期固定（普查不数构造函数）⇒ 只作为信息，**不计可疑**");
    }
  }
  const counts = st.fields.map((f) => new Set(writes.get(f)).size).filter((n) => n > 0);
  if (counts.length > 1) {
    const max = Math.max(...counts);
    const min = Math.min(...counts);
    if (max - min >= 2) {
      console.log(`   ★ 可疑：字段的**写入函数数**差异 ${min}…${max} ⇒ 看**少数派**是否漏了同步`);
      suspicious += 1;
    }
  }
}
console.log(`\n⇒ 可疑项：${suspicious}`);
if (suspicious > 0) {
  console.log("  ⊘ 有可疑项 ⇒ 需要**人**看一眼（不是产品失败）⇒ exit 3");
  process.exit(3);
}
process.exit(0);
