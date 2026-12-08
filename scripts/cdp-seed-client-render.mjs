#!/usr/bin/env node

const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
const port = process.env.CDP_PORT || "9490";
const KEY = "yanshi.serverRender";
const source = `try { if (localStorage.getItem(${JSON.stringify(KEY)}) === null) localStorage.setItem(${JSON.stringify(KEY)}, "0"); } catch (e) {}`;

let list;
try {
  list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
} catch (error) {
  console.error(`✗ 连不上 CDP（127.0.0.1:${port}）⇒ 不注入（${String(error)}）`);
  process.exit(0); // **∴ 不让判据因此失败 ✗**：没 CDP 时**静默跳过** ✓
}
const targets = list.filter((t) => t.type === "page");
if (targets.length === 0) {
  console.log("  · 没有 page 目标 ⇒ 跳过注入（浏览器判据自己会新建页面 ✓）");
  process.exit(0);
}
let seeded = 0;
for (const t of targets) {
  try {
    const ws = new WebSocket(t.webSocketDebuggerUrl);
    const pending = new Map();
    let seq = 0;
    ws.addEventListener("message", (e) => {
      const m = JSON.parse(e.data);
      if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); }
    });
    await new Promise((r) => ws.addEventListener("open", r));
    const send = (method, params = {}) => new Promise((res) => {
      const id = ++seq;
      pending.set(id, res);
      ws.send(JSON.stringify({ id, method, params }));
    });
    await send("Page.enable");
    const r = await send("Page.addScriptToEvaluateOnNewDocument", { source });
    if (!r || !r.error) seeded += 1;
    try {
      await send("Runtime.evaluate", {
        expression: source, returnByValue: true, awaitPromise: true,
      });
    } catch (error) {
    }
    ws.close();
  } catch (error) {
    console.error(`  · 某个目标注入失败（不影响其它）：${String(error).slice(0, 80)}`);
  }
}
console.log(`  ✓ 已为 ${seeded} 个页面目标预置「客户端渲染」偏好（只在键不存在时设 "0" ✓）`);
