#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-surface-coverage.mjs <server-base>"); process.exit(2); }
const MCP_BIN = process.env.YANSHI_MCP_BIN || "target/debug/yanshi-mcp";
const TOOLS_RS = "crates/yanshi-server/src/tools.rs";

let bad = 0;
const fail = (message) => { bad += 1; console.log("  ✗ " + message); };

{
  const { statSync } = await import("node:fs");
  try {
    const binMs = statSync(MCP_BIN).mtimeMs;
    const srcMs = statSync(TOOLS_RS).mtimeMs;
    if (binMs < srcMs) {
      console.error(`  ✗ 判据自身的二进制过期（不是产品问题）：${MCP_BIN} 比 ${TOOLS_RS} 旧`);
      console.error(`  ⇒ 先 cargo build -p yanshi-mcp 再跑本判据`);
      process.exit(3);
    }
  } catch (error) {
    console.error(`  ✗ 判据自身的前提不成立（找不到二进制或源码）：${error.message}`);
    process.exit(3);
  }
}

const toolsFor = (profiles) => {
  const out = execFileSync(MCP_BIN, ["--list-tools", "--profiles", profiles.join(",")],
    { encoding: "utf8", timeout: 120000 });
  return { set: new Set(JSON.parse(out).tools.map((t) => t.name)), raw: JSON.parse(out) };
};

const catalog = await fetch(base.replace(/\/+$/, "") + "/api/tools").then((r) => r.json());
const http = new Set((catalog.tools || []).map((t) => t.name));
const declaredProfiles = (catalog.profiles || []).map(String);
if (http.size === 0) { console.error("  ✗ /api/tools 没返回任何工具 ⇒ 判据无法运行（不是通过）"); process.exit(1); }

const core = toolsFor(["core"]);
const full = toolsFor(["all"]);
const perProfile = new Map(declaredProfiles.map((p) => [p, toolsFor([p]).set]));

const CURATED_SUBSETS = new Set(["photo", "svg"]);
for (const profile of declaredProfiles) {
  if (CURATED_SUBSETS.has(profile)) continue;
  const set = perProfile.get(profile);
  const missing = [...core.set].filter((name) => !set.has(name));
  if (missing.length > 0) {
    fail(`profile「${profile}」单独启用时**没有包含 core** 的 ${missing.length} 个工具（如 ${missing.slice(0, 5).join("、")}）`);
  }
}

for (const profile of declaredProfiles) {
  const extra = [...perProfile.get(profile)].filter((name) => !http.has(name));
  if (extra.length > 0) {
    fail(`profile「${profile}」里有 ${extra.length} 个工具是 HTTP 面没有的：${extra.slice(0, 6).join("、")}`);
  }
}

const KNOWN_PROFILES = [
  "core", "history", "changeset", "retouch", "conflict", "annotation", "collab", "structure",
  "oil", "watercolor", "sketch", "ink", "pastel",
  "photo",
  "svg",
];
const unaccounted = declaredProfiles.filter((p) => !KNOWN_PROFILES.includes(p));
if (unaccounted.length > 0) {
  fail(`/api/tools 声明了本判据未覆盖的 profile：${unaccounted.join("、")} ⇒ 请把它加进 KNOWN_PROFILES 并给出判据` +
       `（否则它会静默不被对账 ✗）`);
}

const source = readFileSync(TOOLS_RS, "utf8");
const mentions = [...source.matchAll(/核心层[^\n]*?(\d+)\s*个/g)];
if (mentions.length === 0) {
  fail(`在 ${TOOLS_RS} 里找不到任何「核心层 … N 个」的说明 ⇒ 说明被删了或格式变了 ⇒ 不能静默通过 ✗`);
} else {
  for (const m of mentions) {
    const declared = Number(m[1]);
    if (declared !== core.set.size) {
      fail(`${TOOLS_RS} 里写「核心层 … ${declared} 个」，而实际 core = ${core.set.size} 个｜原文：${m[0].trim()}`);
    }
  }
}

const docClaims = [
  { file: "docs/guide.md", re: /(\d+) tools against the (\d+) that core alone gives/ },
  { file: "docs/guide.zh-CN.md", re: /(\d+) 个工具\**（只开 core 是 (\d+) 个/ },
];
let docChecked = 0;
for (const { file, re } of docClaims) {
  const text = readFileSync(file, "utf8");
  const m = text.match(re);
  if (!m) {
    fail(`${file} 里找不到「工具数」那句话 ⇒ 要么改写了措辞、要么删了 ⇒ 检查随之消失 ✗（请更新本判据的正则）`);
    continue;
  }
  docChecked += 1;
  const [, claimedTotal, claimedCore, sentence] = [m[0], Number(m[1]), Number(m[2]), m[0]];
  if (claimedTotal !== full.set.size || claimedCore !== core.set.size) {
    fail(`${file} 写「${sentence.trim()}」，而实测是全量 ${full.set.size} / core ${core.set.size}（HTTP 面缺省服务是 ${http.size}，那是缺省面、不是这句话的面）`);
  }
}

  const WEB_JS = "crates/yanshi-http/assets/viewer-app.js";
  const web = new Set(
    (readFileSync(WEB_JS, "utf8").match(/callTool\("([a-z_0-9]+)"/g) || [])
      .map((t) => t.replace(/^callTool\("/, "").replace(/"$/, ""))
  );
  const webNotHttp = [...web].filter((name) => !http.has(name));
  if (webNotHttp.length > 0) {
    fail(`viewer 调用了 HTTP 面没有的工具（点下去必失败）：${webNotHttp.join("、")}`);
  }
  const anyProfile = new Set([...core.set, ...[...perProfile.values()].flatMap((v) => [...v])]);
  const webNoProfile = [...web].filter((name) => !anyProfile.has(name));
  const schemaProps = new Map((catalog.tools || []).map((t) =>
    [t.name, new Set(Object.keys((t.inputSchema || {}).properties || {}))]));
  const topLevelKeys = (text, at) => {
    const keys = [];
    let depth = 0, j = at;
    const n = text.length;
    while (j < n) {
      const ch = text[j];
      if (ch === '"' || ch === "'" || ch === '`') {
        const q = ch; j += 1;
        while (j < n && text[j] !== q) j += text[j] === '\\' ? 2 : 1;
        j += 1; continue;
      }
      if (ch === '/' && text[j + 1] === '/') { const nl = text.indexOf('\n', j); j = nl < 0 ? n : nl; continue; }
      if (ch === '/' && text[j + 1] === '*') { const e = text.indexOf('*/', j); j = e < 0 ? n : e + 2; continue; }
      if ('{([ '.includes(ch) && ch !== ' ') depth += 1;
      else if ('})]'.includes(ch)) { depth -= 1; j += 1; }
      if (depth === 0) break;
      if (depth === 1) {
        const m = /^\s*([A-Za-z_$][\w$]*)\s*:/.exec(text.slice(j));
        if (m) { keys.push(m[1]); j += m[0].length; continue; }
      }
      j += 1;
    }
    return keys;
  };
  let argChecked = 0, argSkipped = 0;
  const badArgs = [];
  for (const m of readFileSync(WEB_JS, "utf8").matchAll(/callTool\(\s*"([a-z_0-9]+)"\s*,\s*/g)) {
    const name = m[1];
    let at = m.index + m[0].length;
    const src = readFileSync(WEB_JS, "utf8");
    while (at < src.length && ' \t\r\n'.includes(src[at])) at += 1;
    if (src[at] !== '{') { argSkipped += 1; continue; }
    const props = schemaProps.get(name);
    if (!props) continue;
    for (const key of topLevelKeys(src, at)) {
      if (!props.has(key)) badArgs.push(`${name}.${key}`);
    }
    argChecked += 1;
  }
  if (badArgs.length > 0) {
    fail(`viewer 传了 schema 里没有的参数名（写错 ⇒ 服务端会忽略或报错）：${badArgs.join("、")}`);
  }
  console.log(`  参数名对账：检查了 ${argChecked} 处字面量参数对象（另有 ${argSkipped} 处无法静态看，跳过）⇒ 越界 ${badArgs.length} 处`);
  console.log(`  Web 面：${web.size} 个工具（viewer 实际调用）｜任何 profile 都拿不到的 ${webNoProfile.length} 个（记录，不判）` +
    (webNoProfile.length > 0 ? `：${webNoProfile.join("、")}` : ""));

console.log(`  HTTP 面：${http.size} 个工具｜声明 profile：${declaredProfiles.join("、")}`);
console.log(`  全量面（--profile all）：${full.set.size} 个工具（指南「全部组」那句话跟这个面对）`);
console.log(`  MCP 默认（core）：${core.set.size} 个 ⇒ 覆盖 HTTP 的 ${(100 * core.set.size / http.size).toFixed(1)}%`);
for (const profile of declaredProfiles) {
  if (profile === "core") continue;
  const set = perProfile.get(profile);
  const added = [...set].filter((name) => !core.set.has(name));
  console.log(`    + ${profile.padEnd(10)} 启用后共 ${String(set.size).padStart(3)} 个（比 core 多 ${added.length}：` +
    `${added.slice(0, 5).join("、")}${added.length > 5 ? " …" : ""}）`);
}
console.log(`  源码里「核心层 N 个」的说明：${mentions.length} 处，均已与实际一致 ✓`);
console.log(`  文档里写死的工具数：${docChecked}/${docClaims.length} 处已核对 ✓`);

if (bad > 0) {
  console.log(`  结论：三个面之间存在 ${bad} 处不一致 ✗（覆盖面对账不通过）`);
  process.exit(1);
}
console.log("  ✓ 三个面的覆盖面对账通过（MCP ⊆ HTTP、profile 必含 core、说明与实现一致）");
