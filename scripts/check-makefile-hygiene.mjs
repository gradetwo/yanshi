#!/usr/bin/env node
// **Makefile 的两条 hygiene 不许悄悄退化**（05 复审 L-2／L-3）
//
//
//
import { readFileSync } from "node:fs";

const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failures.push(label + (detail ? `：${detail}` : ""));
};

let text;
try {
  text = readFileSync("Makefile", "utf8");
} catch {
  console.error("  ⊘ 判据前提不成立：读不到 Makefile（不是产品问题）");
  process.exit(3);
}

const lines = text.split("\n");

// 取 .PHONY 行（可能跨行反斜杠续行，逐行拼）。
let phony = "";
for (let i = 0; i < lines.length; i++) {
  if (lines[i].startsWith(".PHONY:")) {
    let j = i;
    while (j < lines.length) {
      phony += " " + lines[j].replace(/^\.PHONY:/, "").replace(/\\\s*$/, "");
      if (!lines[j].endsWith("\\")) break;
      j++;
    }
    break;
  }
}
if (!phony.trim()) {
  console.error("  ⊘ 判据前提不成立：Makefile 里没有 .PHONY 声明（不是产品问题）");
  process.exit(3);
}
const phonySet = new Set(phony.trim().split(/\s+/));

// 收集所有形如 `name:`（或 `name: 依赖`）的目标行；跳过变量赋值、注释、以 . 开头的特殊行。
const targets = [];
const reTarget = /^([A-Za-z0-9_-]+):(?:\s|$)/;
for (const line of lines) {
  if (line.startsWith("#") || /^[.]|^[A-Za-z0-9_-]+\s*[?+]?=/.test(line)) continue;
  const m = line.match(reTarget);
  if (m && m[1] !== "Makefile") targets.push(m[1]);
}
check(targets.length > 0, "能收集到目标清单", `实测 ${targets.length} 个`);

const missing = targets.filter((t) => !phonySet.has(t));
check(missing.length === 0, "每个目标都声明了 .PHONY", missing.length ? `缺 ${missing.join("、")}` : "");

// clean 配方必须认 $(OUT)。
const cleanIdx = lines.findIndex((l) => /^clean:(?:\s|$)/.test(l));
const recipe = cleanIdx < 0 ? [] : lines.slice(cleanIdx + 1).filter((l) => /^\t/.test(l));
check(cleanIdx >= 0 && recipe.length > 0, "clean 目标存在且有配方", `配方 ${recipe.length} 行`);
check(
  recipe.some((l) => l.includes("$(OUT)")),
  "clean 用 $(OUT) 而非写死目录",
  recipe.join(" ; ")
);
check(
  !recipe.some((l) => /rm\s+-rf\s+dist\b/.test(l)),
  "clean 配方里没有写死的 rm -rf dist",
  ""
);

if (failures.length) {
  console.log(`✗ makefile-hygiene：${failures.length} 条不过`);
  process.exit(1);
}
console.log(`✓ makefile-hygiene：${targets.length} 个目标全部 .PHONY，clean 认 OUT=`);
