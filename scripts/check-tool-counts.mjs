#!/usr/bin/env node
import { readFileSync } from "node:fs";

const REGISTRY = "crates/yanshi-server/src/tools_registry.rs";

function measure() {
  const src = readFileSync(REGISTRY, "utf8");
  const start = src.indexOf("pub const ALL_TOOLS: &[ToolSpec] = &[");
  if (start < 0) throw new Error(`${REGISTRY} 里找不到 ALL_TOOLS 声明 ⇒ 判据无法运行`);
  const rest = src.slice(start);
  const end = rest.indexOf("\n];");
  if (end < 0) throw new Error(`${REGISTRY} 里 ALL_TOOLS 数组没有收尾 ]; ⇒ 判据无法运行`);
  const body = rest.slice(0, end);
  const blocks = body.split("    ToolSpec {").slice(1);
  if (blocks.length === 0) throw new Error(`${REGISTRY} 里 ALL_TOOLS 没有任何条目 ⇒ 判据无法运行`);
  const byProfile = new Map();
  for (const block of blocks) {
    const m = block.match(/profile:\s*Profile::([A-Za-z]+)/);
    if (!m) throw new Error(`${REGISTRY} 里有 ToolSpec 条目缺 profile ⇒ 判据无法运行`);
    byProfile.set(m[1], (byProfile.get(m[1]) || 0) + 1);
  }
  const total = blocks.length;
  const core = byProfile.get("Core") || 0;
  const sum = [...byProfile.values()].reduce((a, b) => a + b, 0);
  if (sum !== total) throw new Error(`profile 分组求和 ${sum} ≠ 条目数 ${total} ⇒ 判据无法运行`);
  return { total, core, byProfile };
}

function numberBefore(text, needle) {
  const index = text.indexOf(needle);
  if (index < 0) return null;
  const digits = text
    .slice(0, index)
    .split("")
    .reverse()
    .join("")
    .match(/^\D*(\d+)/);
  return digits ? parseInt(digits[1].split("").reverse().join(""), 10) : null;
}

function firstMatch(text, re) {
  const m = text.match(re);
  return m ? m.slice(1).map((x) => parseInt(x, 10)) : null;
}

const CHECKS = [
  {
    file: "docs/tools.md",
    label: "core tools / tools in total 主行",
    parse: (text) => {
      const core = numberBefore(text, "core tools");
      const total = numberBefore(text, "tools in total");
      return core === null || total === null ? null : { core, total };
    },
  },
  {
    file: "docs/tools.md",
    label: "上面那两个数字（core / total）注",
    parse: (text) => {
      const m = firstMatch(text, /上面那两个数字（(\d+) \/ (\d+)）/);
      return m ? { core: m[0], total: m[1] } : null;
    },
  },
  {
    file: "docs/design/tool-examples.md",
    label: "当前共 N 个工具带示例",
    parse: (text) => {
      const m = firstMatch(text, /当前共 (\d+) 个工具带示例/);
      return m ? { core: null, total: m[0] } : null;
    },
  },
  {
    file: "crates/yanshi-server/src/tools.rs",
    label: "核心层 … N 个注释（全部）",
    parse: (text) => {
      const found = [...text.matchAll(/核心层[^\n]*?(\d+)\s*个/g)].map((m) => parseInt(m[1], 10));
      if (found.length === 0) return null;
      return { core: found, total: null };
    },
  },
  {
    file: "crates/yanshi-server/src/tools_registry.rs",
    label: "核心层 N 个（数组头注释）",
    parse: (text) => {
      const m = firstMatch(text, /核心层 (\d+) 个/);
      return m ? { core: m[0], total: null } : null;
    },
  },
  {
    file: "docs/guide.md",
    label: "N tools against the M that core alone gives",
    parse: (text) => {
      const m = firstMatch(text, /(\d+) tools against the (\d+) that core alone gives/);
      return m ? { total: m[0], core: m[1] } : null;
    },
  },
  {
    file: "docs/guide.zh-CN.md",
    label: "N 个工具（只开 core 是 M 个）",
    parse: (text) => {
      const m = firstMatch(text, /(\d+)\s*个工具[^（]*（只开 core 是\s*(\d+)\s*个/);
      return m ? { total: m[0], core: m[1] } : null;
    },
  },
];

let measured;
try {
  measured = measure();
} catch (e) {
  console.log(`  ⊘ 不可判：${e.message} ⇒ 不是通过`);
  process.exit(1);
}
console.log(`  实测注册表：core ${measured.core} 个 / 全部 ${measured.total} 个`);

const failures = [];
for (const check of CHECKS) {
  let text;
  try {
    text = readFileSync(check.file, "utf8");
  } catch (e) {
    console.log(`  ✗ ${check.file}（${check.label}）：读不到文件 ⇒ 不能静默通过`);
    failures.push(check.file);
    continue;
  }
  const declared = check.parse(text);
  if (declared === null) {
    console.log(`  ✗ ${check.file}（${check.label}）：锚点找不到（格式变了？）⇒ 不能静默通过`);
    failures.push(check.file);
    continue;
  }
  const problems = [];
  if (declared.core !== null && declared.core !== undefined) {
    const list = Array.isArray(declared.core) ? declared.core : [declared.core];
    for (const value of list) {
      if (value !== measured.core) problems.push(`core 现值 ${value}，实测 ${measured.core}`);
    }
  }
  if (declared.total !== null && declared.total !== undefined && declared.total !== measured.total) {
    problems.push(`总数现值 ${declared.total}，实测 ${measured.total}`);
  }
  if (problems.length === 0) {
    console.log(`  ✓ ${check.file}（${check.label}）`);
  } else {
    console.log(`  ✗ ${check.file}（${check.label}）：${problems.join("；")}`);
    failures.push(check.file);
  }
}

if (failures.length > 0) {
  console.log(`  ✗ 工具计数文字与注册表不符（${failures.length} 处）：按实测 core ${measured.core} / 总数 ${measured.total} 改数，不要只改一处`);
  process.exit(1);
}
console.log(`  ✓ 工具计数文字与注册表一致（core ${measured.core} / 总数 ${measured.total}）`);
