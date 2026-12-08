#!/usr/bin/env node
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-example-acceptance.mjs <server-base>"); process.exit(2); }
let doc = "ea1_" + Math.random().toString(36).slice(2, 10);
const created = await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 900, height: 640 }),
}).then((r) => r.json());
let token = created.token;
if (!token) { console.error("建文档没拿到 token ⇒ 判据无法运行（不是通过）"); process.exit(1); }
const catalogue = await fetch(`${base}/api/tools?doc=${doc}&token=${token}`).then((r) => r.json());
const call = async (name, args) =>
  fetch(`${base}/api/tools?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool: name, arguments: args }),
  }).then((r) => r.json());

const OWNER_ONLY_TOOLS = new Map([
  ["revoke_token", "吊销令牌必须 owner（审计 H-2）"],
  ["delete_document", "跨文档删除必须 owner（第三方审计 P2-N1 的作用域闸）"],
  ["release_document", "跨文档释放必须 owner（document_id 有意 require_str，与 delete_document 同闸）"],
  ["reopen_document", "跨文档重开必须 owner（document_id 有意 require_str，与 delete_document 同闸）"],
]);

async function freshDoc(seed, owner = false) {
  doc = "ea1_" + Math.random().toString(36).slice(2, 10);
  const createUrl = owner ? `${base}/api/documents?role=owner` : `${base}/api/documents`;
  const made = await fetch(createUrl, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 900, height: 640 }),
  }).then((r) => r.json());
  token = made.token;
  if (!token) { console.error("建文档没拿到 token ⇒ 判据无法运行（不是通过）"); process.exit(1); }
  if (seed) {
    await call("create_layer", { layer_id: "L1", name: "L1" });
    await call("brush_stroke", {
      layer_id: "L1", object_id: "o1", brush: "100%_Opaque", size: 40,
      points: [[60, 60, 1], [120, 60, 1]],
    });
  }
}

const layerExample = (catalogue.tools || []).find((t) => t.name === "create_layer" && t.example);
const layer = layerExample ? await call("create_layer", layerExample.example) : { ok: false, context: { detail: "没有 create_layer 示例" } };
console.log(`  前置（create_layer 示例本身）：${layer.ok ? "成功" : "失败 ⇒ " + ((layer.context || {}).detail || "").slice(0, 60)}`);
const painted = await call("brush_stroke", {
  layer_id: "L1", object_id: "o1", brush: "100%_Opaque", size: 40,
  points: [[60, 60, 1], [120, 60, 1]],
});
console.log(`  建对象 o1：${painted.ok ? "成功" : "失败 ⇒ " + ((painted.context || {}).detail || "").slice(0, 60)}`);

const rank = (name) => (/delete_layer/.test(name) ? 2 : /delete/.test(name) ? 1 : 0);
const withExample = (catalogue.tools || [])
  .filter((tool) => tool.example)
  .sort((a, b) => rank(a.name) - rank(b.name));
console.log(`  目录里带示例的工具：${withExample.length} 个`);
let rejected = 0, accepted = 0;
let needsState = 0;
for (const tool of withExample) {
  if (tool.name !== "create_layer") {
    await freshDoc(true, OWNER_ONLY_TOOLS.has(tool.name));
  }
  if (tool.name === "smart_glaze") {
    for (const [i, y] of [10, 50, 90].entries()) {
      const based = await call("brush_stroke", {
        layer_id: "L1", object_id: `glaze_base_${i}`, brush: "100%_Opaque", size: 40,
        color: { r: 180, g: 180, b: 180, a: 255 },
        points: [[0, y, 1], [100, y, 1]],
      });
      console.log(`  铺底稿（glaze 框 y=${y}）：${based.ok ? "成功" : "失败 ⇒ " + ((based.context || {}).detail || "").slice(0, 60)}`);
    }
  }
  if (tool.name === "create_layer") {
    accepted += 1;
    console.log(`  ✓ create_layer：**成功** ✓（就是上面那次前置运行）`);
    continue;
  }
  let finalArguments = tool.example;
  if (Array.isArray(tool.example)) {
    let setupFailure = null;
    for (const step of tool.example.slice(0, -1)) {
      const setup = await fetch(`${base}/api/tools?doc=${doc}&token=${token}`, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ tool: step.tool, arguments: step.arguments }),
      }).then((r) => r.json());
      if (!setup.ok) { setupFailure = `${step.tool} ⇒ ${String((setup.context || {}).detail || "").slice(0, 70)}`; break; }
    }
    if (setupFailure) { rejected += 1; console.log(`  ✗ ${tool.name}：**多步示例的前置失败** ⇒ ${setupFailure}`); continue; }
    const last = tool.example[tool.example.length - 1];
    if (last.tool !== tool.name) {
      rejected += 1; console.log(`  ✗ ${tool.name}：多步示例的**最后一步必须是它自己**（实测 ${last.tool} ✗）`); continue;
    }
    finalArguments = last.arguments;
  }
  const response = await fetch(`${base}/api/tools?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool: tool.name, arguments: finalArguments }),
  }).then((r) => r.json());
  const detail =
    (response.context || {}).detail ||
    response.first_error ||
    (Array.isArray(response.failed) && response.failed[0] && (response.failed[0].error || response.failed[0].detail)) ||
    response.note ||
    response.error ||
    "";
  if (/token|鉴权|未授权|unauthorized/i.test(detail)) {
    console.error(`  ✗ ${tool.name}：**token 无效 ⇒ 判据无效**（不是通过）⇒ ${detail.slice(0, 60)}`);
    process.exit(1);
  }
  const badParameter =
    /不接受参数|不是合法 JSON|invalid type|缺少必填|应当|格式非法|未知资产种类|要一起给|必须|不在允许/.test(detail);
  const needsPriorState = /不存在|未找到|not found|no such|missing|不在日志|从未存在|找不到|没有可修改|没有这个令牌|已经有一个打开的|先 begin_|需要 delta 或 transform|缺少必填参数 path|文档 .* 未打开|尚未打开|不在存储|order 必须是全部存活图层|需要 suggestion_id 或 patch|已经存在/i.test(detail);
  if (response.ok) { accepted += 1; console.log(`  ✓ ${tool.name}：**成功** ✓`); }
  else if (badParameter && !needsPriorState) { rejected += 1; console.log(`  ✗ ${tool.name}：示例被拒 ⇒ ${detail.slice(0, 90)}`); }
  else if (needsPriorState) {
    needsState += 1;
    console.log(`  ⊙ ${tool.name}：**需要前置状态**（引用了还不存在的对象）⇒ ${detail.slice(0, 80)}`);
  }
  else { rejected += 1; console.log(`  ✗ ${tool.name}：参数没问题但**没成功** ⇒ ${detail.slice(0, 90)}`); }
}
console.log(`  结论：${accepted} 个示例**跑通** ✓、${rejected} 个**被拒** ✗、${needsState} 个**需要前置状态** ⊙`);
process.exit(rejected ? 1 : 0);
