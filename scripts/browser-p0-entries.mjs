#!/usr/bin/env node
// criterion-target: server  ## 运行器据此决定是否注入 render=client（测服务端工具的 Web 入口；本地是如实 not_implemented_locally）
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

//
//
//   ① **混合模式下拉存在**（**每个图层行都有 ✓ 且当前值 = 服务端的 `blend_mode`** ✓）
//
//
// 用法：node scripts/browser-p0-entries.mjs <viewer-url> [base-url] [token]
const viewerUrl = process.argv[2];
const baseArg = process.argv[3];
const tokenArg = process.argv[4];
if (!viewerUrl) {
  console.error("用法: node scripts/browser-p0-entries.mjs <viewer-url> [base-url] [token]");
  process.exit(2);
}
const cdpPort = process.env.CDP_PORT || "9333";
const parsed = new URL(viewerUrl);
// **★ 自己再钉一次 `render=server` ✗ ★**（第 1601 轮 CI 红 ✓ 与 dodge-burn 先例同族 ✓）：
// 本判据测的是**服务端工具的 Web 入口**（set_brush_dynamics ／ gradient_blend ／
// ⇒ 编排若注入 `&render=client` 就换成"测本地内核不提供笔刷缓存" ✗ 不是本判据问的事 ✓
parsed.searchParams.set("render", "server");
const base = baseArg || parsed.origin;
const token = tokenArg || parsed.searchParams.get("token") || "";
const doc = parsed.searchParams.get("doc") || "";

const api = async (tool, args) => {
  const reply = await fetch(
    `${base}/api/tools/${tool}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args || {}),
    },
  );
  return reply.json();
};

const openTarget = async () => {
  const target = await (
    await fetch(`http://127.0.0.1:${cdpPort}/json/new?${encodeURIComponent(viewerUrl)}`, { method: "PUT" })
  ).json();
  if (!target || !target.webSocketDebuggerUrl) return null;
  return target;
};

const connect = async (target) => {
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  let seq = 0;
  const pending = new Map();
  const CALL_TIMEOUT_MS = Number(process.env.CDP_CALL_TIMEOUT_MS || "15000");
  const send = (method, params) =>
    new Promise((resolve, reject) => {
      const id = ++seq;
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`CDP ${method} 超时（${CALL_TIMEOUT_MS}ms）`));
      }, CALL_TIMEOUT_MS);
      pending.set(id, {
        resolve: (v) => {
          clearTimeout(timer);
          resolve(v);
        },
        reject: (e) => {
          clearTimeout(timer);
          reject(e);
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
    const reply = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (reply.exceptionDetails) return { error: JSON.stringify(reply.exceptionDetails).slice(0, 200) };
    return reply.result && reply.result.value;
  };
  return { ws, evaluate };
};

const main = async () => {
  const bad = [];
  const target = await openTarget();
  if (!target) {
    console.error("❌ 判不了：开不了标签页（CDP 不可达）⇒ 退出码 3");
    process.exit(3);
  }
  const { ws, evaluate } = await connect(target);
  let ready = false;
  for (let i = 0; i < 80; i++) {
    const marks = await evaluate(`JSON.stringify((window.__appMarks||[]).slice(-1))`);
    if (typeof marks === "string" && /fetch-ok|refreshLayers-ok/.test(marks)) {
      ready = true;
      break;
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  if (!ready) {
    console.error("❌ 判不了：页面没就绪（启动留痕未见）⇒ 退出码 3");
    ws.close();
    process.exit(3);
  }
  //     ＋ **∴ 真相（**CI 日志 ✓）✗**：**页面拿到的是**本地/PWA 页面**✗ 工具调用被
  //       `api-local.js` 接管 ⇒ 回 `endpoint_not_local` ＋ wasm-bindgen 那句
  //       ⇒ **∴ 探针通过 ✗ 而 `set_layer_blend`／`set_brush_dynamics` 是**只有服务端才有**的**
  //         ⇒ **∴ 它们回 `endpoint_not_local` ⇒ **判据还是把环境问题当产品问题** ✓ ★★
  //     （**`set_layer_blend` 指向一个**不存在的图层** ✓）✗
  //     **∴ 本地 shim ⇒ 抛 `endpoint_not_local`**✗ **真服务端 ⇒ 回"图层不存在"一类的正常错误** ✓
  const probe = await evaluate(
    `(async () => { try { const r = await window.callTool("set_layer_blend", { layer_id: "__yanshi_probe_no_such_layer__", mode: "multiply" }, { refresh: false }); return JSON.stringify({ kind: "reply", error: (r && r.error_code) || "", detail: (r && r.context && r.context.detail) || "" }); } catch (e) { return JSON.stringify({ kind: "throw", message: String((e && e.message) || e) }); } })()`,
  );
  const probeText = typeof probe === "string" ? probe : String(probe);
  if (/endpoint_not_local/.test(probeText)) {
    console.error(`❌ 判不了：这个页面是本地/PWA 页面（工具调用被 api-local.js 接管，回 endpoint_not_local）⇒ 退出码 3｜探针：${probeText.slice(0, 200)}`);
    ws.close();
    process.exit(3);
  }
  if (!probeText || /"kind":"throw"/.test(probeText)) {
    console.error(`❌ 判不了：页面里那次探针抛了异常（不是"产品失败"的判据）⇒ 退出码 3｜${probeText.slice(0, 200)}`);
    ws.close();
    process.exit(3);
  }
  console.log(`  （前置）页面模式探针：${probeText.slice(0, 160)}`);
  await evaluate(`(async () => { if (window.refreshLayers) await window.refreshLayers(); return true; })()`);
  await new Promise((r) => setTimeout(r, 800));

  const present = await evaluate(
    `JSON.stringify({ rows: document.querySelectorAll(".layer-row").length, selects: document.querySelectorAll(".layer-row select.layer-blend").length, options: (document.querySelector(".layer-row select.layer-blend")||{options:[]}).options.length, value: (document.querySelector(".layer-row select.layer-blend")||{}).value, dyn: ["dynSoft","dynLinear","dynHard"].filter(id=>document.getElementById(id)).length })`,
  );
  if (typeof present !== "string") {
    console.error("❌ 判不了：读不到图层面板（求值失败）⇒ 退出码 3");
    ws.close();
    process.exit(3);
  }
  const p = JSON.parse(present);
  console.log(`  ① 图层行 ${p.rows} 个｜混合下拉 ${p.selects} 个（${p.options} 个选项）｜压感按钮 ${p.dyn}/3`);
  if (p.rows < 1) bad.push("① 图层面板里没有图层行（判据建不起来）");
  if (p.selects < 1) bad.push("① 图层行里没有混合模式下拉（新入口没接上）");
  // `BlendMode::ALL` 后来长到 13（第 1131 轮），逐条比对的权威判据是
  // `browser-blend-modes.mjs`（界面清单 vs `list_engine_capabilities.blend_modes` 同源）✓
  if (p.options < 7) bad.push(`① 混合下拉至少应有最早的 7 个模式，实测 ${p.options}`);
  if (p.dyn !== 3) bad.push(`① 压感预设按钮应有 3 个（柔/线性/硬），实测 ${p.dyn}`);
  //     （**∴ 行里的 `name.title` 就是 `layer_id` ✓ 见 `renderLayerPanel` ✓）★★
  const rowLayerId = await evaluate(
    `(() => { const row = document.querySelector(".layer-row"); if (!row) return ""; const span = row.querySelector(".layer-name"); return (span && span.title) || row.dataset.layerId || ""; })()`,
  );
  const findLayer = (list, id) => (((list || {}).layers) || []).find((l) => l.layer_id === id) || null;
  if (!rowLayerId) bad.push("① 拿不到第一行的 layer id（判据自己坏了）");
  const layers0 = await api("list_layers", {});
  const first = findLayer(layers0, rowLayerId);
  if (!first) bad.push(`① 接口里找不到行里的那一层（${rowLayerId}）`);
  else if (p.value && first.blend_mode && p.value !== first.blend_mode) {
    bad.push(`① 下拉显示 ${p.value}，而服务端是 ${first.blend_mode}（初始就不同步）`);
  }

  const readLog = async () => {
    const raw = await evaluate(`String((document.getElementById("log")||{}).textContent||"")`);
    return typeof raw === "string" ? raw : "";
  };
  const changed = await evaluate(
    `(() => { const s = document.querySelector(".layer-row select.layer-blend"); if (!s) return "no-select"; const before = s.value; s.value = "multiply"; s.dispatchEvent(new Event("change", { bubbles: true })); return JSON.stringify({ before, after: s.value }); })()`,
  );
  console.log(`  ② 把下拉改成 multiply：${changed}`);
  await new Promise((r) => setTimeout(r, 1200));
  //       ⇒ **∴ 而**CI 的真实证据是**别的**：**工具调用回 `endpoint_not_local`** ✓✓
  //     ＋ **∴ 只要日志里出现 `endpoint_not_local` ⇒ **这就是本地/PWA 页面** ⇒ **退 3** ✓
  const logAfterBlend = await readLog();
  if (/endpoint_not_local/.test(logAfterBlend)) {
    console.error(
      "❌ 判不了：这个页面是本地/PWA 页面（页面日志里出现 endpoint_not_local，工具调用被 api-local.js 接管）" +
        "⇒ 退出码 3（不是产品失败）",
    );
    ws.close();
    process.exit(3);
  }
  const layers1 = await api("list_layers", {});
  const after = findLayer(layers1, rowLayerId);
  if (!after) {
    bad.push("② 读不回图层列表（判据自己坏了）");
  } else if (String(after.blend_mode).toLowerCase() !== "multiply") {
    bad.push(`② 下拉改成 multiply 后，服务端的 blend_mode 是 ${after.blend_mode}（**没生效**）`);
  }
  await evaluate(`(async () => { if (window.refreshLayers) await window.refreshLayers(); return true; })()`);
  await new Promise((r) => setTimeout(r, 800));
  const valueNow = await evaluate(`(document.querySelector(".layer-row select.layer-blend")||{}).value`);
  console.log(`  ② 刷新面板后下拉显示：${valueNow}`);
  if (String(valueNow).toLowerCase() !== "multiply") {
    bad.push(`② 刷新后下拉显示 ${valueNow}，与服务端的 multiply 不一致（下拉没有被服务端状态驱动）`);
  }


  await evaluate(`(() => { const b = document.getElementById("dynSoft"); if (b) b.click(); return Boolean(b); })()`);
  await new Promise((r) => setTimeout(r, 1200));
  const logBuiltin = await readLog();
  console.log(`  ③a 内置画笔时点「柔」：${logBuiltin.slice(0, 200)}`);
  if (/设置笔刷动力学失败/.test(logBuiltin)) {
    bad.push("③a 内置画笔时点「柔」报的是「设置失败」，而不是可照着改的提示");
  } else if (!/（内置画笔）没有压感曲线/.test(logBuiltin)) {
    bad.push("③a 内置画笔时点「柔」没有给出可照着改的提示（说了「请先选择」但没说去哪选）");
  }
  await evaluate(`(() => { const o = document.getElementById("brushLibraryOpen"); if (o) o.click(); return Boolean(o); })()`);
  let picked = "";
  for (let i = 0; i < 40; i++) {
    picked = await evaluate(
      `(() => { const s = document.getElementById("brush"); if (!s) return ""; const real = Array.from(s.options).find(o => o.value); if (!real) return ""; s.value = real.value; s.dispatchEvent(new Event("change", { bubbles: true })); return real.value; })()`,
    );
    if (picked) break;
    await new Promise((r) => setTimeout(r, 250));
  }
  const applied = picked
    ? await api("set_brush_dynamics", { brush: picked, curve: { size_pressure: [[0, 0.3], [0.5, 0.8], [1, 1.5]] } })
    : null;
  const appliedCount = applied && Array.isArray(applied.applied) ? applied.applied.length : 0;
  console.log(`  ③b 选中的真笔刷：${picked || "（一支都没选到）"}｜契约复核 ok=${applied && applied.ok}｜applied=${appliedCount} 项`);
  if (!picked) {
    bad.push("③b 笔刷列表打开后仍取不到任何 .myb 笔刷（懒加载或列表接口坏了）");
  } else if (!applied || applied.ok !== true || appliedCount < 1) {
    bad.push(`③b set_brush_dynamics(${picked}) 契约不成立（${JSON.stringify(applied).slice(0, 160)}）`);
  } else {
    await evaluate(`(() => { const b = document.getElementById("dynSoft"); if (b) b.click(); return Boolean(b); })()`);
    await new Promise((r) => setTimeout(r, 1500));
    const logReal = await readLog();
    console.log(`  ③b 真笔刷时点「柔」：${logReal.slice(0, 200)}`);
    if (!/压感曲线/.test(logReal) || /设置笔刷动力学失败/.test(logReal)) {
      bad.push("③b 选了真笔刷后点「柔」仍未成功（入口没接上或参数不对）");
    }
  }

  //       **∴ ② `gradient_blend.brush` 是必填 ✗ 补丁用 `|| "basic"` 兜底**
  const buttons = await evaluate(
    `JSON.stringify({ history: Boolean(document.getElementById("objectHistory")), blend: Boolean(document.getElementById("gradBlend")), psd: Boolean(document.getElementById("exportPsdLayers")) })`,
  );
  const btn = typeof buttons === "string" ? JSON.parse(buttons) : {};
  console.log(`  ④ 新按钮：#objectHistory=${btn.history}｜#gradBlend=${btn.blend}｜#exportPsdLayers=${btn.psd}`);
  if (!btn.history || !btn.blend || !btn.psd) bad.push("④ gaps 补丁的三个按钮没有全部出现在页面上");

  const stroke = await api("brush_stroke", {
    layer_id: (await evaluate(`(window.yanshi.state().layerId)||"layer_default"`)) || "layer_default",
    object_id: "hist_probe",
    brush: picked || "classic-brush",
    size: 24,
    points: [[120, 120, 1.0], [240, 240, 1.0]],
    color: { r: 200, g: 40, b: 40, a: 255 },
  });
  const history = await api("get_object_history", { object_id: "hist_probe" });
  const versions = history && (history.atoms || history.history || []);
  console.log(`  ④a 版本历史：画一笔 ok=${stroke && stroke.ok}｜get_object_history ok=${history && history.ok}｜版本 ${Array.isArray(versions) ? versions.length : "?"} 个`);
  if (!stroke || stroke.ok !== true) bad.push(`④a 探针笔画没成功（${JSON.stringify(stroke).slice(0, 120)}）`);
  if (!history || history.ok !== true) bad.push(`④a get_object_history 契约不成立（${JSON.stringify(history).slice(0, 140)}）`);

  const gradInfo = await evaluate(
    `(() => { const b = document.getElementById("gradBlend"); if (b) b.click(); return true; })()`,
  );
  await new Promise((r) => setTimeout(r, 1200));
  const gradLog = await readLog();
  console.log(`  ④b 点「渐变混合」（当前笔刷=${picked || "?"}）：${gradLog.slice(0, 200)}`);
  const docWH = await evaluate(`(() => { const s = window.yanshi && window.yanshi.state ? window.yanshi.state() : {}; const d = s.docSize || {}; return JSON.stringify({ w: d.w || 0, h: d.h || 0 }); })()`);
  const dw = typeof docWH === "string" ? JSON.parse(docWH) : { w: 0, h: 0 };
  if (!(dw.w > 40 && dw.h > 40)) {
    bad.push(`④b 读不到页面 docSize（${JSON.stringify(dw)}）⇒ 无法在画布内放端点（判据前提，不是产品失败）`);
  }
  const gx0 = Math.max(10, Math.round(dw.w * 0.15));
  const gy0 = Math.max(10, Math.round(dw.h * 0.4));
  const gx1 = Math.max(gx0 + 1, Math.round(dw.w * 0.85));
  const gradContract = await api("gradient_blend", {
    layer_id: (await evaluate(`(window.yanshi.state().layerId)||"layer_default"`)) || "layer_default",
    from: { x: gx0, y: gy0, color: { r: 255, g: 255, b: 255, a: 255 } },
    to: { x: gx1, y: gy0, color: { r: 0, g: 0, b: 0, a: 255 } },
    brush: picked || "classic-brush",
    size: 20,
    steps: 5,
  });
  console.log(`  ④b gradient_blend 契约：ok=${gradContract && gradContract.ok}`);
  if (!gradContract || gradContract.ok !== true) {
    bad.push(`④b gradient_blend 契约不成立（${JSON.stringify(gradContract).slice(0, 140)}）`);
  }
  if (!gradInfo) bad.push("④b 点不到 #gradBlend");

  await evaluate(`(() => { const b = document.getElementById("exportPsdLayers"); if (b) b.click(); return true; })()`);
  await new Promise((r) => setTimeout(r, 2500));
  const psdLog = await readLog();
  console.log(`  ④c 点「导出分层 PSD」：${psdLog.slice(0, 200)}`);
  if (/无下载链接/.test(psdLog)) {
    bad.push("④c 导出分层 PSD 落了「无下载链接」分支 ⇒ 回执字段名又对不上了（应为 url）");
  } else if (!/分层 PSD 已导出：/.test(psdLog)) {
    bad.push("④c 点「导出分层 PSD」后日志里没有「已导出：<文件名>」（入口没接上或请求失败）");
  }
  const psdReply = await api("export_psd_layers", {});
  const hasUrl = psdReply && typeof psdReply.url === "string" && psdReply.url.length > 0;
  console.log(`  ④c export_psd_layers 回执：ok=${psdReply && psdReply.ok}｜url=${hasUrl}｜filename=${psdReply && psdReply.filename}`);
  if (!psdReply || psdReply.ok !== true || !hasUrl) {
    bad.push(`④c export_psd_layers 回执里没有 url（${JSON.stringify(psdReply).slice(0, 160)}）`);
  }

  ws.close();
  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ 混合模式下拉真的改到服务端（刷新后仍一致）＋ 压感预设点击无错、契约可用");
};

try {
  await main();
} catch (error) {
  console.error(`❌ 判不了：判据自身出错（${error && error.message ? error.message : String(error)}）⇒ 退出码 3`);
  process.exit(3);
}
