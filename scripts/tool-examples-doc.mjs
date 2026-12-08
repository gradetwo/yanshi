#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// 我把第一处改坏时检查照样通过 ⇒ **变异无效、我当时写下的"能红"是假的** ✗。
// 现在要求 Markdown 链接的目标形式 `](docs/design/tool-examples.md)`。
installUncaughtGuard();
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
import { readFileSync, writeFileSync } from "node:fs";
import { parseExampleEntries } from "./lib/example-entries.mjs";
import { parseToolRegistry } from "./lib/tool-registry.mjs";

const base = process.argv[2];
const check = process.argv.includes("--check");
if (!base) { console.error("用法: node scripts/tool-examples-doc.mjs <server-base> [--check]"); process.exit(2); }
const path = "docs/design/tool-examples.md";
const source = readFileSync("crates/yanshi-server/src/tools_examples.rs", "utf8");
const withExample = parseExampleEntries(source).map(({ name, payload }) => ({ name, example: payload }));
const dupNames = [...withExample.reduce((m, t) => m.set(t.name, (m.get(t.name) || 0) + 1), new Map())]
  .filter(([, count]) => count > 1)
  .map(([name, count]) => `${name}×${count}`);
if (dupNames.length > 0) {
  console.error(`  ✗ 示例表里有 ${dupNames.length} 个工具**重复**：${dupNames.slice(0, 6).join("、")} ⇒ 删掉多余块（每工具一条）`);
  process.exit(1);  // **⇒ 两种模式都红** ✓（生成模式也不许从脏表写出文档 ✓）
}
const seenNames = new Set();
withExample.splice(0, withExample.length, ...withExample.filter((tool) => {
  if (seenNames.has(tool.name)) return false;
  seenNames.add(tool.name);
  return true;
}));
withExample.sort((a, b) => a.name.localeCompare(b.name));
if (withExample.length === 0) { console.error("  ⊘ 从源码里没解析出任何示例 ⇒ 判据无法运行（不是通过）"); process.exit(3); }
const registrySource = readFileSync("crates/yanshi-server/src/tools_registry.rs", "utf8");
const registered = new Set(parseToolRegistry(registrySource).map((t) => t.name));
const orphans = withExample.filter((tool) => !registered.has(tool.name)).map((tool) => tool.name);
if (orphans.length > 0) {
  console.error(`  ✗ 示例表里有 ${orphans.length} 个工具**不在注册表**：${orphans.slice(0, 6).join("、")} ⇒ 文档会教一个不存在的工具`);
  process.exit(1);
}
const lines = [
  "# 每个工具的可复制调用示例",
  "",
  "**这份文件是生成出来的**（`scripts/tool-examples-doc.mjs`）—— 内容取自运行中服务端的 `GET /api/tools`，",
  "所以它不会与实现漂移；`--check` 模式会在文档过期时失败。",
  "",
  `当前共 ${withExample.length} 个工具带示例；**这些示例是否真能跑通，由 \`scripts/tool-example-acceptance.mjs\` 判定**（本文件只保证与工具目录一致）。`,
  "",
];
for (const tool of withExample) {
  lines.push(`## \`${tool.name}\``);
  lines.push("");
  lines.push("```json");
  lines.push(JSON.stringify(JSON.parse(tool.example), null, 2));
  lines.push("```");
  lines.push("");
}
const text = lines.join("\n");
if (check) {
  const current = (() => { try { return readFileSync(path, "utf8"); } catch { return ""; } })();
  if (current !== text) {
    console.error("❌ docs/design/tool-examples.md 与运行中的目录不一致（文档过期）⇒ 重新生成它");
    const a = current.split("\n"), b = text.split("\n");
    const n = Math.max(a.length, b.length);
    let shown = 0;
    for (let i = 0; i < n && shown < 3; i += 1) {
      if (a[i] !== b[i]) {
        console.error(`   第 ${i + 1} 行：文档 ${JSON.stringify((a[i] ?? "<缺>").slice(0, 90))}`);
        console.error(`   第 ${i + 1} 行：应为 ${JSON.stringify((b[i] ?? "<缺>").slice(0, 90))}`);
        shown += 1;
      }
    }
    console.error(`   文档 ${a.length} 行｜应为 ${b.length} 行`);
    process.exit(1);
  }
  const readme = (() => { try { return readFileSync("README.md", "utf8"); } catch { return ""; } })();
  if (!readme.includes("](docs/design/tool-examples.md)")) {
    console.error("❌ README.md 没有链到 docs/design/tool-examples.md ⇒ 文档没人找得到");
    process.exit(1);
  }
  console.log(`  ✓ 文档与目录一致（${withExample.length} 个工具带示例）✓ 且 README 已链到它`);
  process.exit(0);
}
writeFileSync(path, text);
console.log(`  ✓ 已写出 ${path}：${withExample.length} 个工具、${text.length} 字节`);
