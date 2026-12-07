#!/usr/bin/env node
// 把每个工具的可复制示例**落成文档**，并提供防陈旧检查。
//
//   node scripts/tool-examples-doc.mjs <server-base>            # 生成/刷新 docs/design/tool-examples.md
//   node scripts/tool-examples-doc.mjs <server-base> --check    # 文档过期就 exit 1（判据）
//
// 内容全部来自**运行中的服务端目录**（`GET /api/tools`），所以它不可能与实现漂移 ——
// 这也是本仓库反复吃过的亏（源码文本 vs 产物）。
installUncaughtGuard();
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
import { readFileSync, writeFileSync } from "node:fs";
import { parseExampleEntries } from "./lib/example-entries.mjs";

const base = process.argv[2];
const check = process.argv.includes("--check");
if (!base) { console.error("用法: node scripts/tool-examples-doc.mjs <server-base> [--check]"); process.exit(2); }
const path = "docs/design/tool-examples.md";
//     ⇒ 于是"带示例的工具集合"**随环境变** ✗ ⇒ 文档变 ✗ ⇒ `--check` 天生会抖 ✗
const source = readFileSync("crates/yanshi-server/src/tools_examples.rs", "utf8");
//   ```rust
//   (
//       "set_brush_curve",
//       // 原始偏移口径：…
//       r#"{"brush":…}"#,
//   ),
//   ```
const withExample = parseExampleEntries(source).map(({ name, payload }) => ({ name, example: payload }));
// **⇒ 去重** ✅（第 951 轮）：示例表里**同一个工具出现多次**（生成器历史上重复追加过 ✓ 实测 **235 条 / 197 唯一** ✓）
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
// **⇒ 还要与**注册表**对齐** ✅（第 950 轮）：示例表里可能有**注册表没有的工具**（改名/删除的残留 ✓）
const registrySource = readFileSync("crates/yanshi-server/src/tools_registry.rs", "utf8");
const registered = new Set([...registrySource.matchAll(/name:\s*"([a-z][a-z0-9_]+)"/g)].map((m) => m[1]));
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
  // **不要在这里断言"全部验证过"** ✗（第 387-388 轮 ✓）：本生成器只数"有多少工具带示例" ✓，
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
  // **README 必须链到它** —— 否则文档生成了却没人找得到（那是另一种"静默"）。
  const readme = (() => { try { return readFileSync("README.md", "utf8"); } catch { return ""; } })();
  // 现在要求 Markdown 链接的目标形式 `](docs/design/tool-examples.md)`。
  if (!readme.includes("](docs/design/tool-examples.md)")) {
    console.error("❌ README.md 没有链到 docs/design/tool-examples.md ⇒ 文档没人找得到");
    process.exit(1);
  }
  console.log(`  ✓ 文档与目录一致（${withExample.length} 个工具带示例）✓ 且 README 已链到它`);
  process.exit(0);
}
writeFileSync(path, text);
console.log(`  ✓ 已写出 ${path}：${withExample.length} 个工具、${text.length} 字节`);
