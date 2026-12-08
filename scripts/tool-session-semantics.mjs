#!/usr/bin/env node
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-session-semantics.mjs <server-base>"); process.exit(2); }
const post = async (path, payload) => {
  const response = await fetch(base + path, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify(payload || {}),
  });
  return response.json();
};
const created = await post("/api/documents", { doc_id: "sem0", width: 800, height: 600 });
const token = created.token;
if (!token) { console.error("没拿到 token ⇒ 判据无法运行（不是通过）"); process.exit(1); }
const tool = (name, args) => post("/api/tools?doc=sem0&token=" + token, { tool: name, arguments: args });
let bad = 0;
const check = (label, ok, detail) => {
  console.log((ok ? "  ✓ " : "  ✗ ") + label + (detail ? "｜" + detail : ""));
  if (!ok) bad += 1;
};

check("HTTP 建文档回显 width/height",
  created.width === 800 && created.height === 600,
  "回的是 width=" + JSON.stringify(created.width) + " height=" + JSON.stringify(created.height));

const made = await tool("new_document", { doc_id: "sem1", width: 640, height: 480 });
check("new_document 回显 width/height",
  made.width === 640 && made.height === 480,
  "回的是 width=" + JSON.stringify(made.width) + " height=" + JSON.stringify(made.height));
check("new_document 回执指明会话仍在哪个文档",
  made.session_document === "sem0",
  "session_document=" + JSON.stringify(made.session_document) + "（应当如实报客户端当前所在文档）");
check("new_document 回执给出切换办法（可操作）",
  typeof made.next === "string" && made.next.includes("sem1"),
  "next=" + JSON.stringify(made.next));

check("new_document 回执给出默认图层", typeof made.default_layer === "string" && made.default_layer.length > 0,
  "default_layer=" + JSON.stringify(made.default_layer));

const layers = await tool("list_layers", {});
const count = layers.count !== undefined ? layers.count : (layers.layers || []).length;
const firstId = ((layers.layers || [])[0] || {}).layer_id;
check("HTTP 新建文档自带默认图层", count >= 1, "count=" + count + " first=" + JSON.stringify(firstId));
if (firstId) {
  const stroke = await tool("brush_stroke", { layer_id: firstId, brush: "100%_Opaque", size: 40,
    points: [[20, 20, 1], [60, 20, 1]] });
  check("默认图层上直接能落墨（旧脚本的核心假设）", stroke.ok === true,
    "detail=" + String((stroke.context || {}).detail || "").slice(0, 60));
} else {
  check("默认图层上直接能落墨（旧脚本的核心假设）", false, "没有图层可落笔");
}
console.log(bad ? "  结论：" + bad + " 条不成立 ✗" : "  结论：会话语义全部成立 ✓");
process.exit(bad ? 1 : 0);
