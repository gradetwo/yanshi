#!/usr/bin/env node
//
//
//
// **∴ 判什么（三条 ✓，只走真实工具 ✓）**：
//
// 用法：node scripts/mcp-import-project-rename.mjs <base-url>
import { spawn } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/mcp-import-project-rename.mjs <base-url>");
  process.exit(2);
}
const BIN = process.env.YANSHI_MCP_BIN || "target/debug/yanshi-mcp";
const root = trackTemp(mkdtempSync(join(tmpdir(), "yanshi-import-rename-")));
const SRC = "import_src";
const PACK_NAME = "import-rename-src.yanshi";
const DST = "renamed";
const W = 200;
const H = 150;

const http = async (doc, token, tool, args) =>
  (await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify(args || {}),
  })).json();

// ---------- ① 源文档 + 导出真包 ----------
const created = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: SRC, width: W, height: H }),
})).json();
if (!created || !created.token) {
  console.error("❌ 判不了：建不了源文档 ⇒ 退出码 3");
  process.exit(3);
}
const token = created.token;
await http(SRC, token, "create_layer", { layer_id: "L1", name: "L1" });
const stroked = await http(SRC, token, "brush_stroke", {
  layer_id: "L1", object_id: "s1", brush: "100%_Opaque", size: 12,
  color: { r: 90, g: 40, b: 20, a: 255 }, points: [[30, 40], [150, 110]],
});
if (!stroked || stroked.ok !== true) {
  console.error(`❌ 判不了：源文档画不上（${JSON.stringify(stroked).slice(0, 120)}）⇒ 退出码 3`);
  process.exit(3);
}
// **∴ 必须**显式给 `path` ✗**：不给 ⇒ 工具只回一个**可下载 url** ✓ 而 **MCP 的 `import_project` 要的是**本地路径**✗__
const exported = await http(SRC, token, "export_project", { path: PACK_NAME });
const packPath = exported && (exported.path || exported.file || exported.saved_path);
console.log(`  ① 源文档 ${W}×${H} ⇒ export_project(path=${PACK_NAME}) ⇒ ${packPath ? String(packPath).slice(0, 120) : JSON.stringify(exported).slice(0, 220)}`);
if (!packPath || !existsSync(packPath)) {
  console.error("❌ 判不了：拿不到导出包的真实路径 ⇒ 退出码 3（CI 里服务端会设 YANSHI_EXPORT_DIR ✓）");
  process.exit(3);
}

// ---------- ② 全新 root 的 MCP 进程：改名导入 ----------
const child = spawn(BIN, ["--root", root, "--doc", "session_anchor", "--width", "64", "--height", "64"],
  { stdio: ["pipe", "pipe", "pipe"] });

process.on("exit", () => { try { child.kill("SIGKILL"); } catch { /* 已经没了 */ } });

let buffer = "";
const seen = new Map();
const stderr = [];
child.stdout.on("data", (chunk) => {
  buffer += chunk;
  let index;
  while ((index = buffer.indexOf("\n")) >= 0) {
    const line = buffer.slice(0, index);
    buffer = buffer.slice(index + 1);
    try { const message = JSON.parse(line); if (message.id) seen.set(message.id, message); } catch {}
  }
});
child.stderr.on("data", (chunk) => stderr.push(String(chunk)));
const send = (object) => child.stdin.write(JSON.stringify(object) + "\n");
const waitFor = async (id, ms = 30000) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (seen.has(id)) return seen.get(id);
    await new Promise((r) => setTimeout(r, 40));
  }
  return null;
};
send({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "judge", version: "1" } } });
await waitFor(1);
send({ jsonrpc: "2.0", method: "notifications/initialized", params: {} });
await new Promise((r) => setTimeout(r, 250));
let id = 100;
const call = async (tool, args) => {
  const current = ++id;
  send({ jsonrpc: "2.0", id: current, method: "tools/call", params: { name: tool, arguments: args } });
  return await waitFor(current);
};
const body = (message) => {
  const text = message && message.result && message.result.content && message.result.content.find((c) => c.type === "text");
  if (!text) return null;
  try { return JSON.parse(text.text); } catch { return null; }
};

const imported = await call("import_project", { path: packPath, doc_id: DST });
const importedBody = body(imported);
console.log(`  ② MCP import_project(doc_id=${DST}) ⇒ ${JSON.stringify(importedBody).slice(0, 200)}`);
child.kill();
await new Promise((r) => setTimeout(r, 400));
if (stderr.length) console.log(`     MCP stderr：${stderr.join("").slice(-160).replace(/\n/g, " ⏎ ")}`);

// ---------- ③ 落盘对账：新 id 的尺寸 ＋ 有没有别的文档冒出来 ----------
const docsDir = join(root, "docs");
const dirs = existsSync(docsDir) ? readdirSync(docsDir) : [];
console.log(`  ③ 导入 root 里的文档：${JSON.stringify(dirs)}`);
const meta = {};
for (const name of dirs) {
  const path = join(docsDir, name, "meta.json");
  if (!existsSync(path)) { meta[name] = "(没有 meta.json)"; continue; }
  const parsed = JSON.parse(readFileSync(path, "utf8"));
  meta[name] = `${parsed.width}×${parsed.height}`;
}
console.log(`     各文档 meta：${JSON.stringify(meta)}`);

const failures = [];
if (!importedBody || importedBody.ok !== true) {
  failures.push(`import_project 没成功 ✗（回执：${JSON.stringify(imported).slice(0, 200)}）`);
}
if (meta[DST] !== `${W}×${H}`) {
  failures.push(
    `改名后的目录（${DST}）没落成 ${W}×${H} ✗（实测 ${meta[DST] ?? "(缺)"}）⇒ 元数据没按新 id 落盘（外部审计 S-04）`,
  );
}
for (const [name, size] of Object.entries(meta)) {
  if (size === "64×64") {
    failures.push(`目录 ${name} 是 **CLI 缺省的 64×64** ✗ ⇒ MCP 又**预建**了一份假文档 ✓（修前那个 renamed 目录就是这样 ✓）`);
  }
}
if (dirs.includes(DST) && meta[DST] === "(没有 meta.json)") {
  console.log(`  附注：${DST}/ 存在但没有 meta.json ✓（**不断言** ✗ —— 那是"改名导入"那一族 ✓，对方自己标为未修 ✓）`);
}

if (failures.length) {
  console.error(`❌ ${failures.length} 项没成立：`);
  for (const item of failures) console.error(`   · ${item}`);
  process.exit(1);
}
console.log(`✓ 改名导入落点正确（${DST}=${meta[DST]} ✓）、没有 CLI 缺省的预建假文档 ✓`);
