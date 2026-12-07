#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

//
//   ＋ **∴ 根因 ✗**：**回填那两行在 `renderViewport()` 里 ✗ 而那条函数在
//
//   ＋ **∴ 两种模式都测 ✗**：**服务端渲染 ✓ 与**内核（`render=client` ✓）**各开一个标签页** ✓
//
//   `clampViewport()`／`renderViewport()` 里删掉** ⇒ **∴ 读数停在 100% ⇒ **本判据红** ✓
//
const viewerUrl = process.argv[2];
if (!viewerUrl) {
  console.error("用法: node scripts/browser-zoom-readout.mjs <viewer-url>");
  process.exit(2);
}
const cdpPort = process.env.CDP_PORT || "9333";

const evaluateAll = async (target) => {
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  let seq = 0;
  const pending = new Map();
  const CALL_TIMEOUT_MS = Number(process.env.CDP_CALL_TIMEOUT_MS || "15000");
  const send = (method, params) =>
    new Promise((resolve, reject) => {
      const id = ++seq;
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`CDP ${method} 超时（${CALL_TIMEOUT_MS}ms 未返回）`));
      }, CALL_TIMEOUT_MS);
      pending.set(id, {
        resolve: (value) => {
          clearTimeout(timer);
          resolve(value);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      });
      ws.send(JSON.stringify({ id, method, params }));
    });
  ws.addEventListener("message", (event) => {
    const message = JSON.parse(event.data);
    if (message.id && pending.has(message.id)) {
      const entry = pending.get(message.id);
      pending.delete(message.id);
      message.error ? entry.reject(new Error(JSON.stringify(message.error))) : entry.resolve(message.result);
    }
  });
  await new Promise((resolve) => ws.addEventListener("open", resolve));
  await send("Runtime.enable", {});
  const evaluate = async (expression) => {
    const reply = await send("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: true,
    });
    if (reply.exceptionDetails) {
      return { error: JSON.stringify(reply.exceptionDetails).slice(0, 200) };
    }
    return reply.result && reply.result.value;
  };
  return { ws, evaluate };
};

const openTab = async (url) => {
  const target = await (
    await fetch(`http://127.0.0.1:${cdpPort}/json/new?${encodeURIComponent(url)}`, { method: "PUT" })
  ).json();
  return target;
};

const snap = `JSON.stringify({
  input: (document.getElementById("zoomInput")||{}).value,
  label: (document.getElementById("zoom")||{}).textContent,
  displayScale: window.yanshi.state().displayScale
})`;

const main = async () => {
  const bad = [];
  for (const [name, mode] of [
    ["服务端渲染", ""],
    ["内核", "&render=client"],
  ]) {
    const target = await openTab(`${viewerUrl}${mode}`);
    if (!target || !target.webSocketDebuggerUrl) {
      console.error("❌ 判不了：开不了标签页（CDP 不可达）⇒ 退出码 3");
      process.exit(3);
    }
    const { ws, evaluate } = await evaluateAll(target);
    const READY_WAIT_MS = Number(process.env.YANSHI_WAIT_MS || 120000);
    let ready = false;
    for (let i = 0; i < Math.ceil(READY_WAIT_MS / 250); i++) {
      const marks = await evaluate(`JSON.stringify(window.__appMarks||[])`);
      if (typeof marks === "string" && /fetch-ok|refreshLayers-ok/.test(marks)) {
        ready = true;
        break;
      }
      await new Promise((r) => setTimeout(r, 250));
    }
    if (!ready) {
      console.error(`❌ 判不了：${name} 模式页面没就绪（启动留痕未见）⇒ 退出码 3`);
      ws.close();
      process.exit(3);
    }
    const check = async (when) => {
      const raw = await evaluate(snap);
      if (typeof raw !== "string") {
        bad.push(`${name}/${when}：求值失败（${JSON.stringify(raw).slice(0, 120)}）`);
        return null;
      }
      const state = JSON.parse(raw);
      const expect = Math.round((state.displayScale || 1) * 100);
      const got = Number(state.input);
      console.log(
        `  ${name}／${when}：displayScale=${(state.displayScale || 0).toFixed(4)} ⇒ 应显示 ${expect}%｜输入框 ${state.input}｜标签 ${state.label}`,
      );
      if (got !== expect) bad.push(`${name}/${when}：输入框显示 ${state.input}，真实显示比例是 ${expect}%`);
      if (String(state.label) !== `${expect}%`) {
        bad.push(`${name}/${when}：标签显示 ${state.label}，真实显示比例是 ${expect}%`);
      }
      return state;
    };
    await check("初始");
    await evaluate(`document.getElementById("zoomFit").click()`);
    await new Promise((r) => setTimeout(r, 600));
    await check("点适配后");
    await evaluate(
      `window.dispatchEvent(new KeyboardEvent("keydown", { key: "+", bubbles: true }))`,
    );
    await new Promise((r) => setTimeout(r, 600));
    const plus = await check("按 + 后");
    //
    if (plus && plus.displayScale) {
      const before = plus.displayScale;
      await evaluate(
        `(() => { const b = document.getElementById("zoomInput");
           b.focus(); b.value = "150";
           b.dispatchEvent(new Event("change", { bubbles: true })); b.blur(); return "ok"; })()`,
      );
      await new Promise((r) => setTimeout(r, 700));
      const after = await evaluate(`JSON.stringify(window.yanshi.state().displayScale)`);
      const moved = typeof after === "string" ? Number(after) : NaN;
      console.log(`  数值框（150%）：displayScale ${before.toFixed(4)} → ${Number.isFinite(moved) ? moved.toFixed(4) : after}`);
      if (!Number.isFinite(moved) || Math.abs(moved - before) < 1e-6) {
        bad.push(`${name}/数值框：改成 150% 后 displayScale 没动（${before} → ${after}）`);
      }
      await check("数值框改后");
    }
    ws.close();
  }
  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ 两种渲染模式下，缩放读数与真实显示比例始终一致（不变量成立）");
};

try {
  await main();
} catch (error) {
  console.error(`❌ 判不了：判据自身出错（${error && error.message ? error.message : String(error)}）⇒ 退出码 3`);
  process.exit(3);
}
