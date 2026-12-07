#!/usr/bin/env node
//
//
//   node scripts/mcp-watch-external.mjs [根目录]
//
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { join } from "node:path";

const BIN = process.env.YANSHI_MCP_BIN || "./target/release/yanshi-mcp";
if (!existsSync(BIN)) {
  console.log("❌ 判不了：找不到 " + BIN + "（先 cargo build --release -p yanshi-mcp）⇒ 判据自身跑不了");
  process.exit(3);
}
const looksLikeUrl = (v) => typeof v === "string" && /^[a-z][a-z0-9+.-]*:\/\//i.test(v);
if (looksLikeUrl(process.argv[2])) {
  console.log(
    `  ⚠️ argv[2] 看起来是 URL（${String(process.argv[2]).slice(0, 48)}）⇒ **∴ 不当路径用**✗ ⇒ 回落临时目录 ✓`
  );
}
const root =
  (looksLikeUrl(process.argv[2]) ? undefined : process.argv[2]) ||
  process.env.YANSHI_WATCH_DIR ||
  path.join(os.tmpdir(), "yanshi-watch-ext");
rmSync(root, { recursive: true, force: true });
mkdirSync(root, { recursive: true });

const docDirOf = (doc) => join(root, "docs", doc);
const logOf = (doc) => join(docDirOf(doc), "atoms.jsonl");

//
function startServer(doc, watch) {
  const argv = ["--root", root, "--doc", doc, "--width", "160", "--height", "120"];
  if (watch) argv.push("--watch");
  const child = spawn(BIN, argv, { stdio: ["pipe", "pipe", "pipe"] });

  process.on("exit", () => { try { child.kill("SIGKILL"); } catch { /* 已经没了 */ } });

  const state = { child, seen: new Map(), stderr: "", dead: false, exitCode: null, nextId: 10 };
  child.stderr.on("data", (b) => { state.stderr += String(b); });
  child.on("exit", (code) => { state.dead = true; state.exitCode = code; });
  child.stdin.on("error", () => { /* 忽略 ✓ */ });
  let buffer = "";
  child.stdout.on("data", (chunk) => {
    buffer += String(chunk);
    let index;
    while ((index = buffer.indexOf("\n")) >= 0) {
      const line = buffer.slice(0, index); buffer = buffer.slice(index + 1);
      try {
        const message = JSON.parse(line);
        if (message.id) state.seen.set(message.id, message);
      } catch { /* 忽略非 JSON ✓ */ }
    }
  });
  const send = (object) => child.stdin.write(JSON.stringify(object) + "\n");
  const waitFor = async (id, ms = 8000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if (state.seen.has(id)) return state.seen.get(id);
      await new Promise((r) => setTimeout(r, 60));
    }
    return null;
  };
  const call = async (tool, args) => {
    const id = ++state.nextId;
    send({ jsonrpc: "2.0", id, method: "tools/call", params: { name: tool, arguments: args || {} } });
    return await waitFor(id);
  };
  return { state, send, waitFor, call };
}
async function killAndWait(s) {
  if (s.state.dead) return;
  const exited = new Promise((r) => s.state.child.once("exit", r));
  s.state.child.kill();
  await Promise.race([exited, new Promise((r) => setTimeout(r, 8000))]);
}
async function open(doc, watch) {
  const s = startServer(doc, watch);
  await new Promise((r) => setTimeout(r, 400));
  const early = (s.state.stderr || "").trim();
  if (/(启动失败：conflict|已被进程 .* 占用|yanshi-write\.lock)/.test(early)) {
    console.log("❌ 判不了：根被别的写进程占用（P-13 排他锁在正常工作 ✓）⇒ 先把上一台收干净再跑");
    console.log("    实测 stderr：" + early.replace(/\s+/g, " ").slice(0, 300));
    process.exit(3);
  }
  if (s.state.dead && /usage|用法|unknown|unexpected|invalid|--watch/i.test(early)) {
    console.log("  ✗ 服务器不接受 `--watch` ⇒ 该特性尚未实现 ⇒ **产品红** ✓（不是判据问题 ✓）");
    console.log("    实测 stderr：" + early.replace(/\s+/g, " ").slice(0, 300));
    process.exit(1);
  }
  s.send({ jsonrpc: "2.0", id: 1, method: "initialize",
    params: { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "watch-ext", version: "1" } } });
  const hello = await s.waitFor(1);
  if (!hello) {
    const why = (s.state.stderr || "").trim();
    if (/(启动失败：conflict|已被进程 .* 占用|yanshi-write\.lock)/.test(why)) {
      console.log("❌ 判不了：根被别的写进程占用（P-13 排他锁在正常工作 ✓）⇒ 先把上一台收干净再跑");
      console.log("    实测 stderr：" + why.replace(/\s+/g, " ").slice(0, 260));
      process.exit(3);
    }
    if (/usage|用法|unknown|unexpected|invalid|--watch/i.test(why) || s.state.dead) {
      console.log("  ✗ 服务器不接受 `--watch`（或直接退出）⇒ 该特性尚未实现 ⇒ **产品红** ✓");
      console.log("    实测 stderr：" + why.replace(/\s+/g, " ").slice(0, 260));
      process.exit(1);
    }
    console.log("❌ 判不了：`initialize` 没有回复（客户端自身的问题 ✓）");
    process.exit(3);
  }
  s.send({ jsonrpc: "2.0", method: "notifications/initialized", params: {} });
  await new Promise((r) => setTimeout(r, 300));
  return s;
}
const asText = (r) => {
  const c = (r && r.result && r.result.content) || [];
  return c.map((x) => x.text || "").join("\n");
};

const failures = [];
const note = (ok, msg) => { console.log((ok ? "  ✓ " : "  ✗ ") + msg); if (!ok) failures.push(msg); };

console.log("① 带 `--watch`：外部追加必须看得见 ✓");
let fwd;
try {
  fwd = await open("watched", true);
} catch (error) {
  const text = String(error && error.message || error);
  if (/unknown|unexpected|invalid|--watch|usage/i.test(text)) {
    console.log("  ✗ 服务器不接受 `--watch` ⇒ 该特性尚未实现（这是产品红 ✓，不是判据问题 ✓）");
    console.log("    实测：" + text.slice(0, 200));
    process.exit(1);
  }
  console.log("❌ 判不了：起不了服务器 ⇒ " + text.slice(0, 300));
  process.exit(3);
}
await fwd.call("brush_stroke", { points: [[10, 10], [40, 40]], brush: "round", color: "#204060" });
const first = await fwd.call("get_document", {});
const firstText = asText(first);
console.log("  get_document ⇒ " + firstText.replace(/\s+/g, " ").slice(0, 160));
const log = logOf("watched");
if (!existsSync(log)) { console.log("❌ 判不了：没有 atoms.jsonl ⇒ " + log); process.exit(3); }
const lines = readFileSync(log, "utf8").split("\n").filter((l) => l.trim());
const template = JSON.parse(lines[lines.length - 1]);
const foreign = JSON.parse(JSON.stringify(template));
foreign.id = "foreign-1";
if (typeof foreign.seq === "number") foreign.seq = foreign.seq + 1000;
appendFileSync(log, JSON.stringify(foreign) + "\n");
console.log("  已外部追加一个原子（id=foreign-1 ✓，seq+" + (typeof template.seq === "number" ? "1000" : "?") + "）");
const deadline = Date.now() + 1500;
let seen = false;
while (Date.now() < deadline) {
  const now = await fwd.call("get_document", {});
  const t = asText(now);
  if (t.includes("foreign-1")) { seen = true; break; }
  await new Promise((r) => setTimeout(r, 120));
}
note(seen, "带 `--watch` 时，外部追加的原子在 1.5 s 内出现在 `get_document` 里 ✓");
await killAndWait(fwd);

console.log("② 负对照（默认关 ✗）：外部追加**必须看不见** ✓");
const neg = await open("plain", false);
await neg.call("brush_stroke", { points: [[10, 10], [40, 40]], brush: "round", color: "#204060" });
const nlog = logOf("plain");
if (!existsSync(nlog)) { console.log("❌ 判不了：负对照的 atoms.jsonl 不在 ⇒ " + nlog); process.exit(3); }
const nlines = readFileSync(nlog, "utf8").split("\n").filter((l) => l.trim());
const nforeign = JSON.parse(nlines[nlines.length - 1]);
nforeign.id = "foreign-2";
if (typeof nforeign.seq === "number") nforeign.seq = nforeign.seq + 1000;
appendFileSync(nlog, JSON.stringify(nforeign) + "\n");
let negSeen = false;
for (let i = 0; i < 6; i++) {
  const now = await neg.call("get_document", {});
  if (asText(now).includes("foreign-2")) { negSeen = true; break; }
  await new Promise((r) => setTimeout(r, 150));
}
note(!negSeen, "默认（不加 `--watch`）时，外部追加**看不见** ✓（挡住「全量重读」的假绿 ✓）");
await killAndWait(neg);

try { console.log("  文档目录：" + JSON.stringify(readdirSync(join(root, "docs")))); } catch { /* 无妨 ✓ */ }
if (failures.length) { console.log("  ✗ " + failures.join("；")); process.exit(1); }
console.log("  ✓ `--watch` 在 MCP 侧成立：带 ⇒ 立刻看得见 ✓；不带 ⇒ 看不见 ✓");
process.exit(0);
