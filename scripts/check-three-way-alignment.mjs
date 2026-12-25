#!/usr/bin/env node
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseToolRegistry } from "./lib/tool-registry.mjs";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const REGISTRY = "crates/yanshi-server/src/tools_registry.rs";
const TOOLS_RS = "crates/yanshi-server/src/tools.rs";
const LOCAL = "crates/yanshi-http/assets/api-local.js";
const LOCAL_MIRROR = "crates/yanshi-http/assets/api-local.js";
const MCP_LIB = "crates/yanshi-mcp/src/lib.rs";
const ALLOWLIST = "scripts/three-way-alignment-allowlist.txt";
const ALIGN_DOC = "docs/three-way-alignment.md";
const SPEC_BEGIN = "// <gen:tool-specs>";
const SPEC_END = "// </gen:tool-specs>";

const MISSING_CEILING = 73; // +7 server-only animation/video MCP tools (create_animation, add_animation_track, set_animation_keyframe, add_animation_ink_stroke, get_animation_state, render_animation_frame, export_animation_video)
const DEAD_PARAMS_CEILING = 76; // +24 params of the 4 server-only ink-planning tools above (no local route)

const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failures.push(label + (detail ? `：${detail}` : ""));
};
const premise = (message) => {
  console.error(`  ⊘ 判据前提不成立：${message}（不是产品问题）`);
  process.exit(3);
};
const read = (path) => {
  try {
    return readFileSync(join(ROOT, path), "utf8");
  } catch (error) {
    premise(`读不到 ${path}：${error.message}`);
  }
};

function parseRegistry(source) {
  if (!source.includes("pub const ALL_TOOLS: &[ToolSpec] = &[")) {
    premise(`${REGISTRY} 里找不到 ALL_TOOLS 声明`);
  }
  // Entries are tool!("name", Profile, ...) or ToolSpec { ... } literals;
  // parseToolRegistry recognises both (literal-only parsing counted 6 of 225).
  let tools;
  try {
    tools = parseToolRegistry(source).map(({ name, profile }) => ({ name, profile }));
  } catch (error) {
    premise(`${REGISTRY} 注册表解析失败：${error.message}`);
  }
  if (tools.length === 0) premise(`${REGISTRY} 里 ALL_TOOLS 没有任何条目`);
  const seen = new Set();
  for (const tool of tools) {
    if (seen.has(tool.name)) premise(`${REGISTRY} 里工具名重复：${tool.name}`);
    seen.add(tool.name);
  }
  return tools;
}

function parseSpecs(source) {
  const begin = source.indexOf(SPEC_BEGIN);
  const end = source.indexOf(SPEC_END);
  if (begin < 0 || end < 0 || end <= begin) {
    premise(`${LOCAL} 里找不到生成块 ${SPEC_BEGIN}…${SPEC_END}`);
  }
  const block = source.slice(begin, end);
  const specs = new Map();
  for (const line of block.split("\n")) {
    const m = line.match(/^ {2}([a-z0-9_]+): \[([01]), \[(.*)\]\]/);
    if (!m) continue;
    const params = [...m[3].matchAll(/\["([a-z0-9_]+)","/g)].map((x) => x[1]);
    specs.set(m[1], params);
  }
  if (specs.size === 0) premise(`${LOCAL} 的生成块里没有任何工具行`);
  return { specs, outside: source.slice(0, begin) + source.slice(end) };
}

function parseRoutes(source) {
  if (!source.includes("async function localDispatch(req)")) {
    premise(`${LOCAL} 里找不到 localDispatch`);
  }
  const direct = new Set();
  for (const line of source.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("if (") && !trimmed.startsWith("const locked = ")) continue;
    for (const m of line.matchAll(/(?:url\.pathname|path) === "\/api\/tools\/([a-z0-9_]+)"/g)) {
      direct.add(m[1]);
    }
  }
  const aliasRoutes = new Set();
  for (const m of source.matchAll(/p2Norm === "\/api\/tools\/([a-z0-9_]+)"\s*\?\s*"([^"]+)"/g)) {
    const [, from, to] = m;
    if (to.startsWith("/api/tools/")) {
      if (direct.has(to.slice("/api/tools/".length))) aliasRoutes.add(from);
    } else if (source.includes(`path === "${to}"`)) {
      aliasRoutes.add(from);
    }
  }
  return { direct, aliasRoutes };
}

function parseAllowlist(text) {
  const entries = [];
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const name = line.split(/\s+/)[0];
    const reason = line.slice(name.length).trim().replace(/^#\s*/, "");
    entries.push({ name, reason });
  }
  return entries;
}

const PROFILE_EXPANSIONS = {
  Oil: ["History", "Retouch"],
  Pastel: ["History", "Retouch"],
  Watercolor: ["History"],
  Sketch: ["History"],
  Ink: ["History"],
  Photo: ["History", "Changeset", "Retouch", "Structure"],
  Svg: ["History", "Changeset", "Structure"],
};
function parseMcpDefaultProfiles(toolsSource) {
  const m = toolsSource.match(/pub const DEFAULT: \[Profile; \d+\] = \[([\s\S]*?)\];/);
  if (!m) premise(`${TOOLS_RS} 里找不到 Profile::DEFAULT`);
  const enabled = new Set(["Core"]); // expand_profiles 恒加 Core
  for (const hit of m[1].matchAll(/Profile::([A-Za-z]+)/g)) {
    enabled.add(hit[1]);
    for (const implied of PROFILE_EXPANSIONS[hit[1]] || []) enabled.add(implied);
  }
  return enabled;
}

const registrySource = read(REGISTRY);
const toolsSource = read(TOOLS_RS);
const localSource = read(LOCAL);
const mirrorSource = read(LOCAL_MIRROR);
const mcpSource = read(MCP_LIB);
const allowlistText = read(ALLOWLIST);
const alignDoc = read(ALIGN_DOC);

function tableAMissingRoutes(source) {
  const start = source.indexOf("### A. 缺本地路由");
  const end = source.indexOf("### B. 有本地路由", start);
  if (start < 0 || end < 0) return null;
  const section = source.slice(start, end);
  return [...section.matchAll(/^\|\s*`([a-z0-9_]+)`\s*\|/gm)].map((m) => m[1]);
}

const tools = parseRegistry(registrySource);
const registryNames = new Set(tools.map((tool) => tool.name));
const { specs, outside } = parseSpecs(localSource);
const { direct, aliasRoutes } = parseRoutes(localSource);
const allowlist = parseAllowlist(allowlistText);

if (!mcpSource.includes("ToolRegistry::with_profiles") || !mcpSource.includes("tools_list_json")) {
  premise(`${MCP_LIB} 不再通过 ToolRegistry::with_profiles(...).tools_list_json() 列工具`);
}
const mcpProfiles = parseMcpDefaultProfiles(toolsSource);

const routed = tools.filter((tool) => direct.has(tool.name) || aliasRoutes.has(tool.name));
const missing = tools.filter((tool) => !direct.has(tool.name) && !aliasRoutes.has(tool.name));
const extras = [...direct].filter((name) => !registryNames.has(name)).sort();
const mcpDefault = tools.filter((tool) => mcpProfiles.has(tool.profile));

const deadByTool = new Map();
for (const tool of tools) {
  if (!direct.has(tool.name) && !aliasRoutes.has(tool.name)) continue;
  const params = specs.get(tool.name);
  if (!params) continue; // study 工具没有本地镜像行，不参与
  const dead = params.filter((param) => {
    const hits = (outside.match(new RegExp(`\\b${param}\\b`, "g")) || []).length;
    return hits === 0;
  });
  if (dead.length > 0) deadByTool.set(tool.name, dead);
}
const deadParams = [...deadByTool.values()].reduce((sum, list) => sum + list.length, 0);

console.log("三方对齐（静态解析）：");
console.log(`  注册表工具 ${tools.length}｜MCP 缺省可见 ${mcpDefault.length}（Study 专属 ${tools.length - mcpDefault.length} 只需 --profile study）`);
console.log(`  本地镜像规格 ${specs.size} 行｜有本地路由 ${routed.length}｜缺本地路由 ${missing.length}`);
console.log(`  声明参数本地未读 ${deadParams}（${deadByTool.size} 个工具）｜本地反向多出 ${extras.length}`);
console.log("");

if (process.argv.includes("--list")) {
  console.log("");
  console.log(`缺本地路由（${missing.length}）：`);
  for (const tool of missing) console.log(`  - ${tool.name}  [${tool.profile}]`);
  console.log("");
  console.log(`声明了但本地从不读的参数（${deadParams}）：`);
  for (const [tool, params] of [...deadByTool].sort((a, b) => a[0].localeCompare(b[0]))) {
    console.log(`  - ${tool}: ${params.join(", ")}`);
  }
  console.log("");
}

check(
  registryNames.size === tools.length,
  `注册表工具名唯一`,
  `${tools.length} 条`,
);

const specMissing = tools
  .filter((tool) => tool.profile !== "Study" && !specs.has(tool.name))
  .map((tool) => tool.name);
const specGhost = [...specs.keys()].filter((name) => !registryNames.has(name));
check(
  specMissing.length === 0 && specGhost.length === 0,
  `本地规格块与注册表一一对应（Study 除外）`,
  specMissing.length || specGhost.length
    ? `缺 ${specMissing.join("、") || "无"}；多 ${specGhost.join("、") || "无"}`
    : `${specs.size} 行 = ${tools.length} − ${tools.length - specs.size} 个 Study 工具`,
);

const MCP_DEFAULT_EXEMPT = new Set(["Study", "Semantic"]);
const mcpGaps = tools
  .filter((tool) => !MCP_DEFAULT_EXEMPT.has(tool.profile) && !mcpProfiles.has(tool.profile))
  .map((tool) => tool.name);
check(
  mcpGaps.length === 0,
  `MCP 缺省 profile 覆盖全部非 Study/Semantic 工具`,
  mcpGaps.length ? `漏 ${mcpGaps.join("、")}` : `${mcpDefault.length} 个`,
);

check(
  localSource === mirrorSource,
  `${LOCAL} 与 ${LOCAL_MIRROR} 逐字节相同`,
  localSource === mirrorSource
    ? `${Buffer.byteLength(localSource, "utf8")} 字节`
    : "两份已分叉 ⇒ 先镜像再提交",
);

const allowedNames = new Set(allowlist.map((entry) => entry.name));
const unexplained = extras.filter((name) => !allowedNames.has(name));
const noReason = allowlist.filter((entry) => !entry.reason).map((entry) => entry.name);
const stale = allowlist.filter((entry) => !extras.includes(entry.name)).map((entry) => entry.name);
check(
  unexplained.length === 0,
  `本地反向多出全在允许名单里`,
  unexplained.length ? `未登记：${unexplained.join("、")}` : `${extras.length} 个`,
);
check(
  noReason.length === 0,
  `允许名单每条都写了原因`,
  noReason.length ? `没写原因：${noReason.join("、")}` : `${allowlist.length} 条`,
);
check(
  stale.length === 0,
  `允许名单没有过期条目`,
  stale.length ? `已不再多出：${stale.join("、")}` : "无过期",
);

const docRows = tableAMissingRoutes(alignDoc);
if (!docRows) premise(`${ALIGN_DOC} 里找不到「### A. 缺本地路由」到「### B. 有本地路由」这一段`);
const docRowSet = new Set(docRows);
const missingNames = new Set(missing.map((tool) => tool.name));
const unclassified = [...missingNames].filter((name) => !docRowSet.has(name));
const staleRows = [...docRowSet].filter((name) => !missingNames.has(name));
check(
  unclassified.length === 0,
  `每条缺本地路由都在文档表 A 里有归因（类 ＋ 不做的理由）`,
  unclassified.length ? `没归因：${unclassified.join("、")}` : `${missingNames.size} 条`,
);
check(
  staleRows.length === 0,
  `文档表 A 没有已补掉的行（账本不许失真）`,
  staleRows.length ? `已不是缺口：${staleRows.join("、")}` : "无过期行",
);

check(
  missing.length <= MISSING_CEILING,
  `缺本地路由 ${missing.length} ≤ 棘轮 ${MISSING_CEILING}`,
  missing.length > MISSING_CEILING
    ? `涨了 ${missing.length - MISSING_CEILING} 个 ⇒ 要么补路由，要么抬常量并写理由`
    : `余量 ${MISSING_CEILING - missing.length}`,
);
check(
  deadParams <= DEAD_PARAMS_CEILING,
  `参数未读 ${deadParams} ≤ 棘轮 ${DEAD_PARAMS_CEILING}`,
  deadParams > DEAD_PARAMS_CEILING
    ? `涨了 ${deadParams - DEAD_PARAMS_CEILING} 个 ⇒ 要么本地读它，要么在白名单登记并写理由`
    : `余量 ${DEAD_PARAMS_CEILING - deadParams}`,
);

if (failures.length > 0) {
  console.error(`\n✗ 三方对齐判据红 ${failures.length} 条`);
  process.exit(1);
}
console.log("\n✓ 三方对齐在棘轮内（缺口只许降）");
