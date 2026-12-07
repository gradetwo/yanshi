#!/usr/bin/env node
//
//
//
import { readFileSync } from "node:fs";

const server = readFileSync("crates/yanshi-server/src/tools.rs", "utf8");
const local = readFileSync("crates/yanshi-http/assets/api-local.js", "utf8");

const serverBody = (() => {
  const at = server.indexOf("fn read_get_diff");
  const end = server.indexOf("\n}", at);
  return server.slice(at, end);
})();
const localBody = (() => {
  const at = local.indexOf('if (path === "/api/tools/get_diff")');
  const end = local.indexOf('if (path === "/api/tools/get_dependency_graph")', at);
  return local.slice(at, end);
})();

const keys = (text) => {
  const found = new Set();
  for (const match of text.matchAll(/"([a-z_]+)"\s*:/g)) found.add(match[1]);
  for (const match of text.matchAll(/\b([a-z_]+):\s/g)) found.add(match[1]);
  return found;
};

/** 返回值字段（服务端是 `json!({...})`，浏览器是 `json({...})`） */
const returnKeys = (text) => {
  const at = Math.max(text.lastIndexOf("json!({"), text.lastIndexOf("json({"));
  if (at < 0) return new Set();
  const body = text.slice(at);
  const found = new Set();
  for (const match of body.matchAll(/(?<![\w.])"?([a-z_]+)"?\s*:/g)) found.add(match[1]);
  return found;
};

const serverKeys = returnKeys(serverBody);
const localKeys = returnKeys(localBody);
const missing = [...serverKeys].filter((key) => !localKeys.has(key));

for (const key of [...serverKeys].sort()) {
  const mark = localKeys.has(key) ? "✓" : "✗";
  console.log(`  ${mark} ${key}`);
}
if (missing.length > 0) {
  console.error(
    `  ✗ 本地层少给了服务端的 ${missing.length} 个字段：${missing.join("、")} ⇒ 两台宿主漂移（外部审计 S-07 第 ④ 项）`,
  );
  process.exit(1);
}
console.log(
  `✓ \`get_diff\` 的字段名一致（服务端 ${serverKeys.size} 个都在本地层；本地层另多 ${localKeys.size - serverKeys.size} 个宿主字段）`,
);
