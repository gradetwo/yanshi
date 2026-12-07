#!/usr/bin/env node
//
//
//   ① `docs/performance-notes.md` 存在，且至少有 5 个 `## ` 小节
//   ② 每个含「性能数字特征」的 `docs/*.md` 都要提到 `performance-notes.md`
//
import { readFileSync, readdirSync } from "node:fs";

const DOCS = "docs";
const AUTH = "performance-notes.md";
const MARKERS = [/ms\/笔/, /[0-9]+\s*ms（/, /[0-9.]+\s*s\/笔/, /[0-9]+\s*ms 的/];

let files;
try {
  files = readdirSync(DOCS).filter((n) => n.endsWith(".md"));
} catch {
  console.error("  ⊘ 不可判：读不到 docs/");
  process.exit(3);
}

const fails = [];
const ok = (m) => console.log(`  ✓ ${m}`);
const bad = (m) => { fails.push(m); console.log(`  ✗ ${m}`); };

// ① 权威文档在，且有足够的小节
let authText = null;
try {
  authText = readFileSync(`${DOCS}/${AUTH}`, "utf8");
} catch {
  bad(`① 权威文档 ${DOCS}/${AUTH} 不存在`);
}
if (authText) {
  const sections = (authText.match(/^## /gm) || []).length;
  if (sections >= 5) ok(`① ${AUTH} 有 ${sections} 个 ## 小节`);
  else bad(`① ${AUTH} 至少应有 5 个 ## 小节 ⇒ 实测 ${sections}`);
}

// ② 带性能数字的文档必须指向权威
const carriers = [];
const missing = [];
for (const name of files) {
  if (name === AUTH) continue;
  const text = readFileSync(`${DOCS}/${name}`, "utf8");
  const hasNumber = MARKERS.some((re) => re.test(text));
  if (!hasNumber) continue;
  carriers.push(name);
  if (!text.includes(AUTH) && !text.includes("performance-notes")) missing.push(name);
}
if (missing.length === 0) ok(`② 带性能数字的 ${carriers.length} 份文档全部指向 ${AUTH}`);
else bad(`② 这些文档有性能数字却没指向 ${AUTH}：${missing.join("、")}`);

console.log(`  ③ 打印：带性能数字的文档 ${carriers.length} 份（${carriers.join("、")}）`);

if (fails.length > 0) {
  console.log(`\n  ✗ ${fails.length} 处不符（性能数字必须指向唯一权威）`);
  process.exit(1);
}
console.log("\n  ✓ 性能数字的指针齐全");
