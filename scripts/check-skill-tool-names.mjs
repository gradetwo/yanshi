#!/usr/bin/env node
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import { parseToolRegistry } from "./lib/tool-registry.mjs";

const REGISTRY = "crates/yanshi-server/src/tools_registry.rs";
const SKILLS = "skills";

const registry = readFileSync(REGISTRY, "utf8");
const tools = new Set(parseToolRegistry(registry).map((t) => t.name));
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
