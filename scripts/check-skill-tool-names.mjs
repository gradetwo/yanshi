#!/usr/bin/env node
//
// **⇒ 为什么** ✗：外部补丁往 `skills/` 里加文档 ✓ 而**文档里的工具名没人核对** ✗
//   ⇒ 一个不存在的工具会**教出一次失败的调用** ✓ 而 CI 全绿 ✓（因为文档不参与任何判据 ✓）
//
//   · 允许集 ＝ **工具名**（`tools_registry.rs` 的 `name: "…"` ✓）
//     ∪ **工具参数名**（`param!("…")` ✓）—— 文档会写 `` `color_to` `` 这类参数 ✓
//
//
//     ⇒ **∴ 三个全是真的**✓ ⇒ **∴ 错的是尺子**✗：**文档除了工具名还要写**「**回执里有什么字段**」✗
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { execFileSync } from "node:child_process";

const REGISTRY = "crates/yanshi-server/src/tools_registry.rs";
const SKILLS = "skills";

const registry = readFileSync(REGISTRY, "utf8");
const tools = new Set([...registry.matchAll(/name: "([a-z][a-z0-9_]+)"/g)].map((m) => m[1]));
const params = new Set([...registry.matchAll(/param!\("([a-z][a-z0-9_]+)"/g)].map((m) => m[1]));

const SNAKE = String.raw`([a-z][a-z0-9]*(?:_[a-z0-9]+)+)`;
const srcFiles = execFileSync("find", ["crates", "-name", "*.rs", "-path", "*/src/*"])
  .toString()
  .trim()
  .split("\n");
const fields = new Set();
const codes = new Set();
for (const file of srcFiles) {
  const text = readFileSync(file, "utf8");
  for (const [, k] of text.matchAll(new RegExp(`"${SNAKE}"\\s*:`, "g"))) fields.add(k);
  for (const [, c] of text.matchAll(new RegExp(`=>\\s*"${SNAKE}"`, "g"))) codes.add(c);
}

const walk = (dir) =>
  readdirSync(dir).flatMap((entry) => {
    const path = join(dir, entry);
    return statSync(path).isDirectory() ? walk(path) : path.endsWith(".md") ? [path] : [];
  });

const files = walk(SKILLS);
const unknown = new Map();
let checked = 0;
for (const file of files) {
  const text = readFileSync(file, "utf8");
  for (const [, token] of text.matchAll(/`([a-z][a-z0-9]*(?:_[a-z0-9]+)+)`/g)) {
    checked += 1;
    if (tools.has(token) || params.has(token) || fields.has(token) || codes.has(token)) continue;
    if (!unknown.has(token)) unknown.set(token, new Set());
    unknown.get(token).add(file);
  }
}

console.log(
  `  ${files.length} 个 skill 文档｜反引号标识符 ${checked} 处｜允许集：工具 ${tools.size}` +
    `｜参数 ${params.size}｜响应字段 ${fields.size}｜错误码 ${codes.size}（源码 ${srcFiles.length} 个 .rs 现算）`
);
if (unknown.size > 0) {
  console.error(`  ✗ ${unknown.size} 个标识符既不是工具名、参数名、响应字段名、也不是错误码：`);
  for (const [token, where] of [...unknown].sort()) {
    console.error(`      ${token}  ← ${[...where].join("｜")}`);
  }
  process.exit(1);
}
console.log("✓ skill 文档里引用的标识符都能在源码里找到（工具名／参数名／响应字段名／错误码）");
