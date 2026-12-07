#!/usr/bin/env node
//
//
//
//
//   `create_document` **先** `append_atom`（`service.rs:1118` ✓）**后** `save_meta`（`:1121` ✓）
//
//
//
// 用法：node scripts/mcp-unopened-doc-size.mjs
import { spawn } from "node:child_process";
import { mkdirSync, rmSync, unlinkSync, existsSync, readdirSync } from "node:fs";

const BIN = process.env.YANSHI_MCP_BIN || "target/debug/yanshi-mcp";
const root = "/tmp/mcp-unopened-doc-size";
const DOC = "scene";
const W = 200;
const H = 150;

const fail = (message) => {
  console.log("  ✗ " + message);
  process.exit(1);
};
const cannotJudge = (message) => {
  console.log("  ✗ 判不了：" + message + " ⇒ 退出码 3");
  process.exit(3);
};

rmSync(root, { recursive: true, force: true });
mkdirSync(root, { recursive: true });

const session = (args) => {
  const child = spawn(BIN, args, { stdio: ["pipe", "pipe", "pipe"] });

  process.on("exit", () => { try { child.kill("SIGKILL"); } catch { /* 已经没了 */ } });

  let buffer = "";
  const seen = new Map();
  const errors = [];
  child.stdout.on("data", (chunk) => {
    buffer += chunk;
    let index;
    while ((index = buffer.indexOf("\n")) >= 0) {
      const line = buffer.slice(0, index);
      buffer = buffer.slice(index + 1);
      try {
        const message = JSON.parse(line);
        if (message.id) seen.set(message.id, message);
      } catch {
        /* 非 JSON 行忽略 ✓ */
      }
    }
  });
  child.stderr.on("data", (chunk) => errors.push(String(chunk)));
  const send = (object) => child.stdin.write(JSON.stringify(object) + "\n");
  const waitFor = async (id, ms = 30000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if (seen.has(id)) return seen.get(id);
      await new Promise((resolve) => setTimeout(resolve, 40));
    }
    return null;
  };
  let id = 100;
  return {
    errors,
    init: async () => {
      send({
        jsonrpc: "2.0",
        id: 1,
        method: "initialize",
        params: { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "judge", version: "1" } },
      });
      await waitFor(1);
      send({ jsonrpc: "2.0", method: "notifications/initialized", params: {} });
      await new Promise((resolve) => setTimeout(resolve, 250));
    },
    call: async (tool, args) => {
      const current = ++id;
      send({ jsonrpc: "2.0", id: current, method: "tools/call", params: { name: tool, arguments: args } });
      return await waitFor(current);
    },
    kill: () => child.kill(),
  };
};

/// 取 `tools/call` 结果里的 JSON 正文（失败返回 null ✓）。
const payload = (message) => {
  const content = message && message.result && message.result.content;
  const text = Array.isArray(content) ? content.find((item) => item.type === "text") : null;
  if (!text) return null;
  try {
    return JSON.parse(text.text);
  } catch {
    return null;
  }
};

// ---------- ① 用 MCP 建一份**有数据**的文档 ----------
const first = session(["--root", root, "--doc", DOC, "--width", String(W), "--height", String(H)]);
await first.init();
const layer = payload(await first.call("create_layer", { layer_id: "L1", name: "L1" }));
if (!layer || layer.ok !== true) cannotJudge(`建图层失败（${JSON.stringify(layer).slice(0, 120)}）`);
const stroke = payload(
  await first.call("brush_stroke", {
    layer_id: "L1",
    object_id: "s1",
    brush: "100%_Opaque",
    size: 30,
    color: { r: 200, g: 100, b: 50, a: 255 },
    points: [[20, 20], [120, 90]],
  }),
);
if (!stroke || stroke.ok !== true) cannotJudge(`画笔失败（${JSON.stringify(stroke).slice(0, 120)}）`);
first.kill();
await new Promise((resolve) => setTimeout(resolve, 400));

const docDir = `${root}/docs/${DOC}`;
const atomsPath = `${docDir}/atoms.jsonl`;
if (!existsSync(atomsPath)) cannotJudge(`磁盘上没有 ${atomsPath}（MCP 没落盘？）`);
console.log(`  ① 建好：${DOC} = ${W}×${H}，磁盘 ${JSON.stringify(readdirSync(docDir))}`);

unlinkSync(`${docDir}/meta.json`);
console.log(`  ② 删掉 meta.json（模拟 append_atom 与 save_meta 之间死掉 ✓）：${JSON.stringify(readdirSync(docDir))}`);

const second = session(["--root", root, "--doc", "session_anchor"]);
await second.init();
const listedBeforeOpen = payload(await second.call("list_documents", {}));
if (!listedBeforeOpen || !Array.isArray(listedBeforeOpen.documents)) {
  cannotJudge(`list_documents 没返回文档清单（${JSON.stringify(listedBeforeOpen).slice(0, 140)}）`);
}
const before = listedBeforeOpen.documents.find((item) => item.doc_id === DOC);
if (!before) cannotJudge(`清单里没有 ${DOC}（拿到的：${JSON.stringify(listedBeforeOpen.documents.map((d) => d.doc_id))}）`);
const opened = payload(await second.call("get_document", { doc_id: DOC }));
if (!opened) cannotJudge("get_document 没返回 JSON 正文");
const listedAfterOpen = payload(await second.call("list_documents", {}));
const after = listedAfterOpen && listedAfterOpen.documents.find((item) => item.doc_id === DOC);
second.kill();
if (second.errors.length) console.log("  第二个进程 stderr ⇒ " + second.errors.join("").slice(0, 200).replace(/\n/g, " ⏎ "));

console.log(
  `  ③ ${DOC}：未打开时 ${before.width}×${before.height}` +
    `（layers=${before.layers} objects=${before.objects}）｜打开后 ${opened.width}×${opened.height}` +
    `｜再列一次 ${after ? `${after.width}×${after.height}` : "(没有)"}`,
);

const failures = [];
if (before.width !== W || before.height !== H) {
  failures.push(
    `未打开时报 ${before.width}×${before.height}，真实是 ${W}×${H}` +
      `（而**同一响应**已经正确折出 layers=${before.layers}/objects=${before.objects} ✓ ⇒ 尺寸不该另找一个来源 ✗）`,
  );
}
if (opened.width !== before.width || opened.height !== before.height) {
  failures.push(`同一个文档在同一个进程里报了两个尺寸：未打开 ${before.width}×${before.height} ✗ vs get_document ${opened.width}×${opened.height} ✓`);
}
if (after && (after.width !== opened.width || after.height !== opened.height)) {
  failures.push(`打开之后再列一次又变了：${after.width}×${after.height}（应为 ${opened.width}×${opened.height}）✗`);
}
if (failures.length) {
  console.log("  ✗ " + failures.join("；"));
  process.exit(1);
}
console.log(`  ✓ 未打开也报真实尺寸 ${W}×${H}，且未打开/打开后/再列三次读数一致 ✓`);
process.exit(0);
