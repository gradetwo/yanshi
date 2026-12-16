#!/usr/bin/env node

import { readFileSync, writeFileSync } from "node:fs";
import { parseToolRegistry } from "./lib/tool-registry.mjs";

const BASE = process.argv[2];
if (!BASE || !/^https?:\/\//.test(BASE)) {
  console.log("⊘ 不可判：argv[2] 缺服务端地址 ⇒ 先生成一个临时服务（可参考 scripts/run-criteria-local.sh 的编排）");
  process.exit(3);
}
const MODE = process.argv.includes("--write") ? "write"
  : process.argv.includes("--print-block") ? "print"
  : "check";

const REGISTRY = "crates/yanshi-server/src/tools_registry.rs";
const TARGET = "crates/yanshi-http/assets/api-local.js";
const BEGIN = "// <gen:tool-specs>";
const END = "// </gen:tool-specs>";

const KIND_CODE = { string: "s", integer: "i", number: "n", boolean: "b", object: "o", array: "a" };

const json = await fetch(`${BASE}/api/tools`).then((r) => r.json()).catch((e) => {
  console.log(`⊘ 不可判：GET /api/tools 失败（${String((e && e.message) || e)}）`);
  process.exit(3);
});
const tools = (json && json.tools) || [];
if (tools.length === 0) {
  console.log("⊘ 不可判：GET /api/tools 返回空清单");
  process.exit(3);
}

function stripComments(src) {
  let out = "";
  let i = 0;
  while (i < src.length) {
    const c = src[i];
    if (c === '"') {
      let j = i + 1;
      while (j < src.length) {
        if (src[j] === "\\") { j += 2; continue; }
        if (src[j] === '"') { j += 1; break; }
        j += 1;
      }
      out += src.slice(i, j);
      i = j;
      continue;
    }
    if (c === "/" && src[i + 1] === "/") {
      const nl = src.indexOf("\n", i);
      i = nl < 0 ? src.length : nl;
      continue;
    }
    if (c === "/" && src[i + 1] === "*") {
      const close = src.indexOf("*/", i + 2);
      i = close < 0 ? src.length : close + 2;
      continue;
    }
    out += c;
    i += 1;
  }
  return out;
}

function findCloseBracket(src, open) {
  let depth = 0;
  let i = open;
  while (i < src.length) {
    const c = src[i];
    if (c === '"') {
      let j = i + 1;
      while (j < src.length) {
        if (src[j] === "\\") { j += 2; continue; }
        if (src[j] === '"') { j += 1; break; }
        j += 1;
      }
      i = j;
      continue;
    }
    if (c === "[") depth += 1;
    else if (c === "]") {
      depth -= 1;
      if (depth === 0) return i;
    }
    i += 1;
  }
  return -1;
}

function splitTopLevel(body) {
  const items = [];
  let depth = 0;
  let cur = "";
  let i = 0;
  while (i < body.length) {
    const c = body[i];
    if (c === '"') {
      let j = i + 1;
      while (j < body.length) {
        if (body[j] === "\\") { j += 2; continue; }
        if (body[j] === '"') { j += 1; break; }
        j += 1;
      }
      cur += body.slice(i, j);
      i = j;
      continue;
    }
    if (c === "(" || c === "[" || c === "{") depth += 1;
    else if (c === ")" || c === "]" || c === "}") depth -= 1;
    if (c === "," && depth === 0) {
      if (cur.trim()) items.push(cur.trim());
      cur = "";
      i += 1;
      continue;
    }
    cur += c;
    i += 1;
  }
  if (cur.trim()) items.push(cur.trim());
  return items;
}

function scrapeParamConsts(src) {
  const map = new Map();
  const re = /const\s+([A-Z_][A-Z0-9_]*)\s*:\s*ParamSpec\s*=\s*ParamSpec\s*\{/g;
  let m;
  while ((m = re.exec(src))) {
    const end = src.indexOf("\n};", re.lastIndex);
    const body = src.slice(re.lastIndex, end < 0 ? src.length : end);
    const name = body.match(/name:\s*"([a-z0-9_]+)"/);
    if (name) map.set(m[1], name[1]);
  }
  return map;
}

function paramNamesFromBody(body, paramConsts) {
  // Elements may carry #[cfg(...)] (e.g. raw_options under feature "raw"):
  // they exist only in some builds, so enumerate variants with and without
  // each cfg element; the caller picks the variant matching the server.
  let variants = [[]];
  for (const rawItem of splitTopLevel(stripComments(body))) {
    const cfg = /^#\[cfg\(/.test(rawItem);
    const item = rawItem.replace(/^(?:#\[[^\]]*\]\s*)+/, "");
    const m = item.match(/^param!\s*\(\s*"([A-Za-z0-9_]+)"/);
    const id = item.match(/^([A-Z_][A-Z0-9_]*)$/);
    let name = null;
    if (m) name = m[1];
    else if (id && paramConsts.has(id[1])) name = paramConsts.get(id[1]);
    else return { error: `无法解析参数表里的元素：${rawItem.slice(0, 80)}` };
    variants = cfg
      ? [...variants, ...variants.map((v) => [...v, name])]
      : variants.map((v) => [...v, name]);
  }
  return { params: variants[0], variants };
}

function scrapeConsts(src, paramConsts) {
  const map = new Map();
  const re = /const\s+([A-Z_][A-Z0-9_]*)\s*:\s*&\[ParamSpec\]\s*=\s*&\[/g;
  let m;
  while ((m = re.exec(src))) {
    const start = re.lastIndex;
    const end = findCloseBracket(src, start - 1);
    if (end < 0) continue;
    const parsed = paramNamesFromBody(src.slice(start, end), paramConsts);
    if (parsed.error) {
      console.log(`✗ 常量 ${m[1]}：${parsed.error}`);
      process.exit(1);
    }
    if (!map.has(m[1])) map.set(m[1], []);
    for (const variant of parsed.variants) map.get(m[1]).push(variant);
  }
  return map;
}

function scrapeSpecs(path) {
  const src = stripComments(readFileSync(path, "utf8"));
  const toolsRs = "crates/yanshi-server/src/tools.rs";
  const tsrc = stripComments(readFileSync(toolsRs, "utf8"));
  const paramConsts = new Map();
  for (const [k, v] of scrapeParamConsts(tsrc)) paramConsts.set(k, v);
  for (const [k, v] of scrapeParamConsts(src)) paramConsts.set(k, v);
  const consts = new Map();
  for (const [k, v] of scrapeConsts(tsrc, paramConsts)) consts.set(k, v);
  for (const [k, v] of scrapeConsts(src, paramConsts)) consts.set(k, v);
  const map = new Map();
  for (const entry of parseToolRegistry(src)) {
    if (entry.mutating === null || !entry.paramsExpr) {
      console.log(`✗ 工具 ${entry.name}：注册表条目缺 mutating/params`);
      process.exit(1);
    }
    if (map.has(entry.name)) {
      console.log(`✗ ${path} 里 ${entry.name} 出现两次（表的来源必须唯一）`);
      process.exit(1);
    }
    let params = [];
    let ref = null;
    if (entry.paramsExpr.startsWith("[")) {
      const parsed = paramNamesFromBody(entry.paramsExpr.slice(1, -1), paramConsts);
      if (parsed.error) {
        console.log(`✗ 工具 ${entry.name}：${parsed.error}`);
        process.exit(1);
      }
      if (parsed.variants.length !== 1) {
        // cfg-conditional inline params: expose as ref-like variants.
        const key = `__inline_${entry.name}`;
        consts.set(key, parsed.variants);
        ref = key;
      } else params = parsed.params;
    } else ref = entry.paramsExpr;
    map.set(entry.name, { mutating: entry.mutating, params, ref, consts });
  }
  return map;
}

export function buildRows(tools, specOf) {
  const rows = [];
  for (const tool of tools) {
    const spec = specOf.get(tool.name);
    if (!spec) {
      return { error: `工具 ${tool.name} 在注册表里找不到 mutating 位` };
    }
    const schema = tool.inputSchema || {};
    const required = new Set(schema.required || []);
    const props = schema.properties || {};
    const FRAMEWORK_PARAMS = new Set(["doc_id", "actor", "session"]);
    const fromSchema = Object.keys(props);
    const setEq = (list) => {
      const dedup = [...new Set(list)];
      const declaredSet = new Set(dedup);
      const effectiveSchema = fromSchema.filter(
        (n) => !FRAMEWORK_PARAMS.has(n) || declaredSet.has(n),
      );
      return dedup.length === effectiveSchema.length &&
        dedup.every((n) => Object.prototype.hasOwnProperty.call(props, n));
    };
    let declared = spec.params;
    if (spec.ref) {
      const variants = spec.consts.get(spec.ref) || [];
      const matching = variants.filter((v) => setEq(v));
      if (matching.length !== 1) {
        return { error: `工具 ${tool.name} 的 params 常量 ${spec.ref} 候选 ${variants.length} 份，`
          + `与清单匹配 ${matching.length} 份（必须唯一）` };
      }
      declared = matching[0];
    }
    if (!setEq(declared)) {
      return { error: `工具 ${tool.name} 的参数集合不一致：注册表 [${[...new Set(declared)].join(",")}]`
        + ` vs 清单 [${fromSchema.join(",")}]` };
    }
    const params = [];
    for (const name of declared) {
      const p = props[name];
      const type = p && p.type;
      const code = type ? KIND_CODE[type] : "x";
      if (!code) return { error: `参数 ${tool.name}.${name} 的 type=${type} 不认识` };
      params.push(`["${name}","${code}",${required.has(name) ? 1 : 0}]`);
    }
    rows.push(`  ${tool.name}: [${spec.mutating ? 1 : 0}, [`
      + params.join(",") + "]],");
  }
  rows.sort((a, b) => (a.trim() < b.trim() ? -1 : a.trim() > b.trim() ? 1 : 0));
  return { block: rows.join("\n") };
}

const specOf = scrapeSpecs(REGISTRY);
const built = buildRows(tools, specOf);
if (built.error) {
  console.log(`✗ ${built.error}`);
  process.exit(1);
}

if (MODE === "print") {
  console.log(built.block);
  process.exit(0);
}

const src = readFileSync(TARGET, "utf8");
const begin = src.indexOf(BEGIN);
const end = src.indexOf(END);
if (begin < 0 || end < 0 || end < begin) {
  console.log(`✗ ${TARGET} 里找不到生成标记 ${BEGIN} / ${END}`);
  process.exit(1);
}
const current = src.slice(begin + BEGIN.length, end).replace(/^\n/, "").replace(/\n$/, "");

if (MODE === "check") {
  if (current === built.block) {
    console.log(`✓ 表与线上工具清单一致（${tools.length} 条工具）`);
    process.exit(0);
  }
  const cur = current.split("\n"), want = built.block.split("\n");
  const n = Math.max(cur.length, want.length);
  let shown = 0;
  for (let i = 0; i < n && shown < 6; i++) {
    if (cur[i] !== want[i]) {
      console.log(`✗ 第 ${i + 1} 行不一致：`);
      console.log(`   表里： ${cur[i] === undefined ? "(缺行)" : cur[i]}`);
      console.log(`   应为： ${want[i] === undefined ? "(多余行)" : want[i]}`);
      shown += 1;
    }
  }
  console.log("⇒ 用 --write 重新生成（前提：线上工具清单是权威的）");
  process.exit(1);
}

writeFileSync(TARGET, src.slice(0, begin + BEGIN.length) + "\n" + built.block + "\n" + src.slice(end));
console.log(`✓ 已写回 ${TARGET}（${tools.length} 条工具）`);
