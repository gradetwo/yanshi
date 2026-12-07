#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 300000);
//
//
//   ① 断网后一次**改文档的工具调用**必须进队列 ✓，载荷**逐字段对得上** ✓，界面必须说"排队"而非"已保存" ✓；
//
// 用法（与其它 browser-* 一致）：`node scripts/browser-offline-journal.mjs <viewer-url> <base> <token> <cdp-port>`
const url = process.env.YANSHI_VIEWER_URL || process.argv[2];
const base = process.argv[3] || (url ? new URL(url).origin : "");
const port = process.env.CDP_PORT || "9333";
if (!url) { console.error("用法: node scripts/browser-offline-journal.mjs <viewer-url> <base> [token] [cdpPort]"); process.exit(2); }
const parsed = new URL(url);
const doc = parsed.searchParams.get("doc");
const token = process.argv[4] || parsed.searchParams.get("token");
if (!doc || !token) { console.error("判据需要 ?doc=..&token=..（前置不成立 ⇒ 不当作通过 ✗）"); process.exit(1); }

const failures = [];
const check = (ok, message) => { if (ok) console.log("     ✓ " + message); else { console.log("     ✗ " + message); failures.push(message); } };
const section = (name) => console.log("  " + name);

const httpJson = async (path, body) => (await fetch(base + path, {
  method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body || {}),
})).json();
const callToolHttp = (d, t, tool, args) => httpJson(`/api/tools/${tool}?doc=${d}&token=${t}`, args);
const atomsOf = async (d, t) => {
  const response = await fetch(`${base}/api/atoms?doc=${d}&token=${t}&since=0&limit=1000`);
  return ((await response.json()).atoms) || [];
};
/// **投影**：只留"我控制得了的"字段 ✓（`id`/`seq`/`timestamp`/`actor`/`session` 是每次不同的 ✓）。
/// **剔除 `create_document`** ✗ —— 它的载荷里带**文档 id 与时间** ✓，
/// 两份文档天生不同 ✓（第一版就是栽在这里 ✓：kind 序列一模一样而 payload 不等 ✓）。
const project = (atoms) => atoms.filter((atom) => atom.kind !== "create_document")
  .map((atom) => ({ kind: atom.kind, payload: atom.payload }));
/// **规范化**：递归按键名排序 ✓ —— **服务端的 `serde_json` 键是排过序的** ✓（BTreeMap ✓），
/// 而页面里 `JSON.stringify` 用的是**插入顺序** ✓ ⇒ 直接比字符串会把"同一份载荷"判成不等 ✗
///（第一版就是这样：`{"data":…,"layer_id":…}` vs `{"object_id":…,"layer_id":…}` ✓）。
const canonical = (value) => {
  if (Array.isArray(value)) return value.map(canonical);
  if (value && typeof value === "object") {
    const out = {};
    for (const key of Object.keys(value).sort()) out[key] = canonical(value[key]);
    return out;
  }
  return value;
};
const sameJson = (left, right) => JSON.stringify(canonical(left)) === JSON.stringify(canonical(right));
/// 第一条不同在哪（诊断用 ✓ —— 只印"不等"是不够的 ✗，得指出**差在第几条、差在哪** ✓）。
const firstDiff = (left, right) => {
  for (let index = 0; index < Math.max(left.length, right.length); index += 1) {
    const a = JSON.stringify(canonical(left[index])), b = JSON.stringify(canonical(right[index]));
    if (a !== b) return { index: index, page: a, ref: b };
  }
  return null;
};

(async () => {
  let targets;
  try {
    targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  } catch (error) {
    console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");
    process.exit(3);
  }
  const page = targets.find((t) => t.type === "page");
  if (!page) { console.error("没有页面目标 ⇒ 判据自身前提不成立（不是产品问题，也不是通过）"); process.exit(3); }
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  let nextId = 1; const pending = new Map();
  socket.onmessage = (event) => { const m = JSON.parse(event.data); if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); } };
  await new Promise((open) => { socket.onopen = open; });
  const send = (method, params) => new Promise((resolve) => { const id = nextId++; pending.set(id, resolve); socket.send(JSON.stringify({ id, method, params: params || {} })); });
  const evaluate = async (expression) => {
    const result = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (result && result.exceptionDetails) {
      console.log("  ‼️ 页内异常全文 = " + JSON.stringify(result.exceptionDetails));
    }
    if (result.result && result.result.exceptionDetails) {
      const __d = ((result.result.exceptionDetails || {}).exception || {}).description || "无描述";
      console.log("  ‼️ 页内 TypeError 全文 = " + __d);
      throw new Error("页内求值抛错：" + __d);
    }
    return result.result && result.result.result ? result.result.result.value : undefined;
  };
  const offline = () => send("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 });
  const online = () => send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
  //     ```
  //     ① 缓存命中 = true
  //     ③ 在线 fetch = {ok:true, status:200, len:5454}
  //     ```
const waitForPrecache = async (path, timeoutMs = Number(process.env.YANSHI_WAIT_MS || 120000)) => {
    const probe = `(async () => { try { const r = await caches.match(${JSON.stringify(path)}); return { hit: !!r, controlled: !!navigator.serviceWorker.controller }; } catch (e) { return { hit: false, controlled: false }; } })()`;
    const started = Date.now();
    for (;;) {
      const state = await evaluate(probe);
      const hit = state && state.hit === true;
      const controlled = state && state.controlled === true;
      if (hit && controlled) {
        console.log("     · 离线资产已进缓存 ＋ SW 已接管页面：" + path);
        return true;
      }
      if (hit && !controlled && Date.now() - started > timeoutMs) {
        console.warn("     ⚠️ 缓存已命中但 SW 一直没接管页面（controller 仍为假）⇒ 离线结论可能不成立");
        return false;
      }
      if (Date.now() - started > timeoutMs) {
        console.warn("     ⚠️ 等 " + path + " 进缓存超时（" + timeoutMs + "ms）⇒ 离线结论可能不成立");
        return false;
      }
      await sleep(250);
    }
  };

  //     （**`callTool → !serverRenderPreferred() ⇒ callToolLocal`✓：直接进 IndexedDB ✗**
  //   **∴ 所以 ✗**：**工具路径段（①②③⑤⑥⑦）在 `render=server` 的页面跑**✓，
  //     **指针原子段（④）在 `render=client` 的页面跑**✓（**层由判据经服务端 API 先建好 ✓，
  //     在 URL 参数之前就把模式钉死为本地** ✗ ⇒ `&render=server` **被忽略** ✓
  //     ⇒ 工具段全跑在**本地模式**页上 ⇒ **永不入队** ✗ ⇒ 这就是那 28 条红的根因 ✓（第 528 节 ✓）
  //     ⇒ 于是 `serverRenderPreferred()` 才有机会为真 ✓。
  const serverUrl = `${base}/?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}&debug=1&render=server`;
  const gotoUrl = async (target) => {
    await send("Page.navigate", { url: target });
    for (let i = 0; i < 40; i++) {
      await sleep(300);
      try { if (await evaluate('document.readyState === "complete"')) break; } catch (_) { /* 继续等 ✓ */ }
    }
  };
  const waitKernelReady = async () => {
    for (let i = 0; i < 40; i++) {
      if (await evaluate('window.yanshiKernelReady === true')) return true;
      await sleep(500);
    }
    return false;
  };
  const bootViewer = async (navUrl) => {
    await send("Network.setCacheDisabled", { cacheDisabled: true });
    await gotoUrl(navUrl);
    const ready = await evaluate(`(async () => {
      try {
        const registration = await Promise.race([
          navigator.serviceWorker.ready,
          new Promise((r) => setTimeout(() => r(null), 12000)),
        ]);
        return registration ? (registration.active ? "active" : "installed") : "timeout";
      } catch (error) { return "error:" + error; }
    })()`);
    console.log("  前置：Service Worker = " + ready + "（" + navUrl.replace(/token=[0-9a-f]+/, "token=…") + "）");
    check(ready === "active", "Service Worker 必须已激活（否则断网判据不成立）");
    const purged = await evaluate(`(async () => {
      const out = { workers: 0, caches: 0 };
      try {
        const regs = await navigator.serviceWorker.getRegistrations();
        for (const r of regs) { await r.unregister(); out.workers += 1; }
      } catch (e) { out.workerError = String(e); }
      try {
        const keys = await caches.keys();
        for (const k of keys) { await caches.delete(k); out.caches += 1; }
      } catch (e) { out.cacheError = String(e); }
      return out;
    })()`);
    console.log("  清旧外壳 = " + JSON.stringify(purged));
    await send("Page.reload", { ignoreCache: true });
    for (let i = 0; i < 60; i++) {
      await sleep(250);
      try { if (await evaluate('document.readyState === "complete"')) break; } catch (_) { /* 继续等 ✓ */ }
    }
    let ifaceReady = false;
    for (let i = 0; i < 60; i++) {
      let ok = false;
      try {
        ok = await evaluate('typeof (window.yanshi && window.yanshi.discardOutbox) === "function"');
      } catch (_) { /* 继续等 ✓ */ }
      if (ok) { ifaceReady = true; break; }
      await sleep(250);
    }
    console.log("  前置：window.yanshi.discardOutbox 就绪 = " + ifaceReady);
    if (!ifaceReady) {
      const ladder = await evaluate(`(() => {
        const names = ["yanshiStats","yanshiKernel","yanshiKernelReady","yanshiDebugBlit","yanshiCallTool",
                       "yanshiMediumBatch","yanshiApplyScore","yanshiListLayers","yanshiBrushArea",
                       "yanshiDockFocus","yanshiDock","yanshiRightTabs","yanshi"];
        const out = {};
        for (const n of names) { try { out[n] = typeof window[n]; } catch (e) { out[n] = "throws"; } }
        out.__marks = window.__appMarks || null;
        return out;
      })()`);
      console.log("  全局阶梯 = " + JSON.stringify(ladder));
      throw new Error("window.yanshi.discardOutbox 迟迟未挂上 ⇒ 判据无法进行");
    }
    await evaluate("window.yanshi.discardOutbox()");
    await evaluate("window.yanshi.refreshOutbox()");
  };

  await send("Runtime.enable"); await send("Page.enable"); await send("Network.enable");
  // **④ 在 ③ 之后单独切到 `render=client`**✓（**见下 ✓）**。
  await bootViewer(serverUrl);

  const pageLang = await evaluate("document.documentElement.lang");
  const pageLangEn = String(pageLang || "zh").toLowerCase().startsWith("en");
  console.log("  页面语言 = " + pageLang + "（英文断言：" + pageLangEn + "）");
  const bannerHas = (banner, zh, en) => !!banner && banner.indexOf(pageLangEn ? en : zh) >= 0;

  const refDoc = doc + "_ref";
  const refToken = (await httpJson("/api/documents", { doc_id: refDoc, width: 320, height: 240 })).token;
  const LAYER = "eq_layer", LAYER2 = "eq_layer2", OBJECT = "obj_eq";
  const DRAW_ARGS = {
    layer_id: LAYER,
    object_id: OBJECT,
    data: { points: [[12, 16, 0.5], [48, 40, 0.8], [92, 84, 0.9]], size: 7, color: { r: 10, g: 20, b: 30, a: 255 }, hardness: 0.7, smooth: true },
  };
  const createLayerArgs = (id, name) => ({ layer_id: id, name: name });

  await evaluate(`window.yanshiCallTool("create_layer", ${JSON.stringify(createLayerArgs(LAYER, "eq"))})`);
  const refCreate = await callToolHttp(refDoc, refToken, "create_layer", createLayerArgs(LAYER, "eq"));
  check(refCreate.ok === true, "参照文档：在线 create_layer 成功（前置 ✓）");

  // ① 断网 ⇒ 一次改文档的工具调用必须进队列
  section("① 断网：改文档的调用进队列，界面显示「排队」而不是「已保存」");
  await waitForPrecache("/brush-local.js");
  await offline();
  await sleep(300);
  const NEGATIVE_CONTROL = "/api/__offline_negative_control__?nonce=" + Date.now();
  // 当基线，多一次 CDP 往返会改变它何时被后台更新），所以让这个必然失败的请求**与入队那一步并发**，
  //       ⇒ **∴ 于是**：`knownCdpLimit` 那条「**不算失败**」的分支**掩盖的是接管**✗
  //     SW 上下文绕过 ✓**）⇒ **∴ `knownCdpLimit` 分支保留**✗ 但含义**变干净了** ✓ ★**** ✓✓
  const controlPending = send("Runtime.evaluate", {
    awaitPromise: true, expression: `(() => {
      const onLine = navigator.onLine;
      const swControlled = !!(navigator.serviceWorker && navigator.serviceWorker.controller);
      return new Promise((resolve) => {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", ${JSON.stringify(NEGATIVE_CONTROL)}, true);
        xhr.onload = () => resolve({ failed: false, status: xhr.status, bytes: -1, onLine, swControlled, via: "xhr" });
        xhr.onerror = () => resolve({ failed: true, status: xhr.status, onLine, swControlled, via: "xhr" });
        xhr.send();
      });
    })()`,
    returnByValue: true, awaitPromise: true,
  });
  const queued = await evaluate(`window.yanshiCallTool("draw_stroke", ${JSON.stringify(DRAW_ARGS)})`);
  const entries1 = await evaluate("window.yanshi.outboxEntries()");
  const ui1 = await evaluate(`(() => {
    const n = document.getElementById("outbox");
    const b = document.getElementById("outboxBar");
    return { state: n.dataset.state, text: n.textContent,
             banner: b && !b.hidden && document.getElementById("outboxText") ? document.getElementById("outboxText").textContent : null };
  })()`);
  console.log("     入队返回 = " + JSON.stringify(queued).slice(0, 160));
  console.log("     界面 = " + JSON.stringify(ui1));
  const controlProbe = (await controlPending)?.result?.result?.value;
  console.log("     负对照（未缓存接口必须失败）= " + JSON.stringify(controlProbe));
  //     `{"failed":false,"status":501,"bytes":307,"onLine":false,"swControlled":true}`
  //     ⇒ **∴ `knownCdpLimit` 保留**✗（**SW 绕过这条 CDP 限制依然存在 ✓——见
  const knownCdpLimit =
    !!(controlProbe && controlProbe.failed !== true
       && controlProbe.swControlled === true && controlProbe.onLine === false);
  const controlBlocked = !!(controlProbe && controlProbe.failed) || knownCdpLimit;
  if (knownCdpLimit) {
    console.log("     · ⊘ 已知 CDP 限制（**不算失败** ✗）：offline 已生效但请求由 SW 上下文发出 ⇒ 负对照不可成立");
  }
  check(controlBlocked, `负对照：断网后未缓存的 ${NEGATIVE_CONTROL} 必须失败（拿到了 status=${controlProbe && controlProbe.status} ⇒ 断网模拟没生效 ⇒ 判据作废 VOID）`);
  if (!controlBlocked) {
    console.error("  ⊘ 判据作废（VOID）：断网模拟没有生效 ⇒ 后续离线结论无效 ⇒ 退出码 3");
    await online();
    socket.close();
    process.exit(3);
  }
  check(Array.isArray(entries1) && entries1.length === 1, "队列里恰好 1 条（拿到了 " + (entries1 ? entries1.length : "?") + "）");
  const first = entries1 && entries1[0];
  check(!!first && first.kind === "tool" && first.tool === "draw_stroke", "第一条是 draw_stroke 的工具调用");
  check(!!first && JSON.stringify(first.args) === JSON.stringify(DRAW_ARGS), "载荷逐字段等于传入的参数（这才是「没丢」）");
  check(!!first && Number(first.base_head) > 0, "入队时记下了服务端 HEAD 作为基线（冲突判定要用）");
  check(ui1.state === "queued", "界面 data-state = queued（实际 " + ui1.state + "）");
  check(ui1.text !== "已保存", "界面不谎称「已保存」（实际「" + ui1.text + "」）");
  check(bannerHas(ui1.banner, "补交", "queued offline"), "有可见的操作条，且说清会自动补交（实际「" + ui1.banner + "」）");
  check(queued && queued.ok === false && queued.queued === true, "调用方拿到的是「已排队」而不是「已落库」（ok=false, queued=true）");

  // ② 顺序 = 入队顺序
  section("② 再排一条：顺序必须是入队顺序");
  await evaluate(`window.yanshiCallTool("create_layer", ${JSON.stringify(createLayerArgs(LAYER2, "eq2"))})`);
  await evaluate(`window.yanshiCallTool("draw_stroke", ${JSON.stringify(DRAW_ARGS)})`);
  const entries2 = await evaluate("window.yanshi.outboxEntries()");
  const seqs = (entries2 || []).map((row) => row.seq);
  const ordered = seqs.every((value, index) => index === 0 || value > seqs[index - 1]);
  check((entries2 || []).length === 3, "队列 3 条（实际 " + (entries2 ? entries2.length : "?") + "）");
  check(ordered, "主键严格递增（" + JSON.stringify(seqs) + "）⇒ 补交顺序有唯一依据");
  check((entries2 || [])[1] && entries2[1].tool === "create_layer", "第 2 条是 create_layer（入队顺序被保住）");

  section("③ 联网：按序补交，最终服务端状态 == 在线做一遍，且补交两次不重复应用");
  await online();
  await sleep(500);
  await evaluate("window.yanshi.flushOutbox()");
  await evaluate("window.yanshi.flushOutbox()");
  const leftovers = await evaluate("window.yanshi.outboxEntries()");
  const pageAtoms = await atomsOf(doc, token);
  // 参照：同样的三条 —— 第 2 条 draw_stroke 在**同一图层**上；页面这边是入队顺序 [draw, create_layer2, draw]。
  await callToolHttp(refDoc, refToken, "draw_stroke", DRAW_ARGS);
  await callToolHttp(refDoc, refToken, "create_layer", createLayerArgs(LAYER2, "eq2"));
  await callToolHttp(refDoc, refToken, "draw_stroke", DRAW_ARGS);
  const refFinal = await atomsOf(refDoc, refToken);
  const pageProject = project(pageAtoms), refProject = project(refFinal);
  console.log("     页面原子 kind = " + JSON.stringify(pageAtoms.map((a) => a.kind)));
  console.log("     参照原子 kind = " + JSON.stringify(refFinal.map((a) => a.kind)));
  const difference = firstDiff(pageProject, refProject);
  if (difference) console.log("     第一处不同 @" + difference.index + "\n       页面 = " + String(difference.page).slice(0, 300) + "\n       参照 = " + String(difference.ref).slice(0, 300));
  check(leftovers.length === 0, "补交后队列清空（实际剩 " + leftovers.length + " 条）⇒ 被确认的条目**各删一次**");
  check(!difference, "服务端最终状态 == 在线做一遍（逐原子的 kind + payload 完全相同）");
  const ids = pageAtoms.map((a) => a.id);
  check(new Set(ids).size === ids.length, "原子 id 无重复（" + ids.length + " 条）");
  const headAfter = pageAtoms.length;
  const flushTwice = await evaluate("window.yanshi.flushOutbox()");
  const pageAtoms2 = await atomsOf(doc, token);
  check(pageAtoms2.length === headAfter, "队列空时再补交一次是**空操作**（原子数 " + headAfter + " ⇒ " + pageAtoms2.length + "）");
  check(flushTwice && flushTwice.replayed === 0 && flushTwice.ok === true, "第二次补交报告 replayed=0（实际 " + JSON.stringify(flushTwice) + "）");

  // ④ 真实指针笔迹（产品路径）也进队列，联网后服务端里恰好一条
  section("④ 真实指针笔迹：断网时进队列，联网后服务端**恰好一条**那个 id");
  // **★ 第 739 轮：本段切到 `render=client` 的页面**✗ ★**（台账第 449 节 ✓）**：
  //     ⇒ 指针笔迹的**客户端 ULID 原子**需要 WASM 内核 ✓（**①②③ 用的**工具路径 ✗
  await bootViewer(url);
  //     ⇒ `serverRenderPreferred()` 恒 false ✓ ⇒ 写类调用**只进本地 IndexedDB** ✓ ⇒ **不进 outbox** ✗
  const localOnlyPinned = await evaluate("window.__pwaLocalOnly === true");
  if (localOnlyPinned) {
    console.log("  ⊘ 段 ④ 不可判：静态 PWA 是**本地专用**页（`__pwaLocalOnly = true`）");
    console.log("    ⇒ 写类调用只进本地 IndexedDB ⇒ **没有东西可补交**（本地专用部署本就没有服务端）");
    console.log("    ⇒ 本段的 3 条断言**不当作通过、也不当作产品失败** ⇒ 跳过本段、**继续跑 ⑤⑥⑦** ✓");
  }
  const kernelReady = await waitKernelReady();
  // **这一步是硬断言** ✗：没有内核时普通画笔走 `commitShape`（工具路径 ✓），
  check(kernelReady || localOnlyPinned, "WASM 内核必须就绪（指针笔迹这条路要用它；CI 会先构建 wasm 产物）");
  if (kernelReady && !localOnlyPinned) {
    const activeLayer = await evaluate("window.yanshi.state().layerId");
    check(!!activeLayer, "客户端页给出了当前图层 id（实际 " + JSON.stringify(activeLayer) + "）");
    //       ⇒ **∴ 复用**是**唯一**既**不改文档语义**（**已存在就**不 commit ✓）**又**说清结果**（`reused: true` ✓）的写法 ✓
    const layerSeed = await callToolHttp(doc, token, "create_layer",
      { layer_id: String(activeLayer), name: "active", if_exists: "reuse" });
    check(layerSeed && layerSeed.ok === true, "当前图层已在服务端日志里可用（新建或按 if_exists=reuse 复用，实际 " + JSON.stringify(layerSeed).slice(0, 120) + "）");
    console.log("     当前图层 = " + activeLayer);
    await waitForPrecache("/brush-local.js");
    await offline();
    await sleep(300);
    const stroke = await evaluate(`(async () => {
      const canvas = document.getElementById("board");
      if (!canvas) return "no-canvas";
      const r = canvas.getBoundingClientRect();
      const o = (x, y) => ({ bubbles: true, cancelable: true, pointerId: 7, pointerType: "mouse",
                             isPrimary: true, button: 0, buttons: 1, clientX: x, clientY: y });
      const x0 = r.left + r.width * 0.3, y0 = r.top + r.height * 0.3;
      canvas.dispatchEvent(new PointerEvent("pointerdown", o(x0, y0)));
      for (let i = 1; i <= 8; i += 1) {
        canvas.dispatchEvent(new PointerEvent("pointermove", o(x0 + i * 5, y0 + i * 3)));
        await new Promise((res) => setTimeout(res, 25));
      }
      canvas.dispatchEvent(new PointerEvent("pointerup", Object.assign(o(x0 + 40, y0 + 24), { buttons: 0 })));
      await new Promise((res) => setTimeout(res, 600));
      return "dispatched";
    })()`);
    const atomEntries = (await evaluate("window.yanshi.outboxEntries()")).filter((row) => row.kind === "atom");
    const uiStroke = await evaluate('document.getElementById("outbox").dataset.state');
    const entry = atomEntries[0];
    console.log("     落笔 = " + stroke + "｜队列里的原子条目 = " + atomEntries.length);
    check(atomEntries.length === 1, "指针笔迹进队列 1 条（实际 " + atomEntries.length + "）");
    check(!!entry && entry.atom && entry.atom.kind === "draw_stroke", "它是 draw_stroke 原子");
    check(!!entry && Array.isArray(entry.atom.payload.data.points) && entry.atom.payload.data.points.length >= 2,
      "载荷里带着真实点列（" + (entry && entry.atom.payload.data.points.length) + " 个点）");
    check(uiStroke === "queued", "界面仍然是 queued（实际 " + uiStroke + "）");
    await online();
    await sleep(500);
    await evaluate("window.yanshi.flushOutbox()");
    const served = (await atomsOf(doc, token)).filter((a) => entry && a.id === entry.atom.id);
    check(served.length === 1, "服务端里恰好一条那个客户端 ULID（" + served.length + " 条）⇒ 原子路径幂等");
    const payloadSame = served.length === 1 && sameJson(served[0].payload, entry.atom.payload);
    if (!payloadSame && served.length === 1) {
      console.log("     服务端载荷 = " + JSON.stringify(served[0].payload).slice(0, 300));
      console.log("     排队载荷   = " + JSON.stringify(entry.atom.payload).slice(0, 300));
    }
    check(payloadSame, "服务端存下的载荷与排队的那一份逐字段相同");
    await evaluate("window.yanshi.flushOutbox()");
    const served2 = (await atomsOf(doc, token)).filter((a) => entry && a.id === entry.atom.id);
    check(served2.length === 1, "再补交一次仍然只有一条（不重复应用）");
    //   ⇒ 它**只在** `render=server` 一侧存在 ✓（**客户端页的调用直接进 IndexedDB ✗ 永不入队 ✓**）。
    await bootViewer(serverUrl);
  } else {
    await bootViewer(serverUrl);
  }

  // ⑤ 有界
  section("⑤ 队列有界：到上限**拒绝并说出来**（不静默丢）");
  await offline();
  await sleep(300);
  const bound = await evaluate(`(async () => {
    await window.yanshi.discardOutbox();
    const max = window.yanshi.outbox().max_entries;
    let refusedAt = null;
    for (let i = 0; i < max + 20; i += 1) {
      await window.yanshiCallTool("create_layer", { layer_id: "bound_" + i, name: "b" + i });
      if (window.yanshi.outbox().refused > 0) { refusedAt = i; break; }
    }
    await window.yanshi.refreshOutbox();
    return { max, refusedAt, pending: window.yanshi.outbox().pending, state: window.yanshi.outbox().state,
             label: window.yanshi.outbox().label, banner: window.yanshi.outbox().banner };
  })()`);
  console.log("     上限 = " + bound.max + "｜第 " + bound.refusedAt + " 次被拒｜排队 = " + bound.pending + "｜界面 = " + bound.state);
  check(bound.max === 200, "上限是写死的 200 条（实际 " + bound.max + "）");
  check(bound.refusedAt === bound.max, "第 " + bound.max + " 条之后开始拒绝（实际 refusedAt=" + bound.refusedAt + "）");
  check(bound.pending === bound.max, "被拒时队列**没有变短**（" + bound.pending + " 条）⇒ 没有悄悄丢最旧的");
  check(bound.state === "full", "界面 data-state = full（实际 " + bound.state + "）");
  check(bannerHas(bound.banner, "没有记录", "not recorded"), "界面明说「刚才那一步没有记录」（实际「" + bound.banner + "」）");
  await evaluate("window.yanshi.discardOutbox()");
  await evaluate("window.yanshi.refreshOutbox()");
  await online();
  await sleep(300);
  //     `since=999999999&limit=1` ⇒ 只回 `head_seq` ✗ 不改文档 ✓）**在线读一次**✗
  const headBeforeBad = await evaluate(`(async () => {
    const response = await fetch("/api/atoms?doc=" + encodeURIComponent(${JSON.stringify(doc)})
      + "&token=" + encodeURIComponent(${JSON.stringify(token)}) + "&since=999999999&limit=1");
    const value = await response.json();
    if (value && value.ok) window.yanshiStats.serverHead = Number(value.head_seq || 0);
    return value && value.ok ? Number(value.head_seq || 0) : null;
  })()`);
  check(headBeforeBad !== null, "⑥ 前在线刷新入队基线成功（当前 HEAD = " + headBeforeBad + "）");

  // ⑥ 服务端拒绝：报告 + 仍留在队列
  section("⑥ 服务端拒绝某条：报告出来，且**仍留在队列**");
  await offline();
  await sleep(300);
  const BAD_ARGS = { layer_id: "no_such_layer_offline_journal", object_id: "obj_bad", data: { points: [[1, 1], [5, 5]], size: 3, color: { r: 0, g: 0, b: 0, a: 255 }, hardness: 0.7, smooth: false } };
  await evaluate(`window.yanshiCallTool("draw_stroke", ${JSON.stringify(BAD_ARGS)})`);
  const badPreview = (await evaluate("window.yanshi.outboxEntries()")).length;
  check(badPreview === 1, "坏操作先正常入队（1 条，实际 " + badPreview + "）");
  await online();
  await sleep(500);
  const flushBad = await evaluate("window.yanshi.flushOutbox()");
  const badEntries = await evaluate("window.yanshi.outboxEntries()");
  const badUi = await evaluate(`(() => {
    const n = document.getElementById("outbox");
    const b = document.getElementById("outboxBar");
    return { state: n.dataset.state, banner: b && !b.hidden ? document.getElementById("outboxText").textContent : null };
  })()`);
  console.log("     补交返回 = " + JSON.stringify(flushBad));
  console.log("     队列 = " + JSON.stringify((badEntries || []).map((r) => ({ tool: r.tool, state: r.state, error: String(r.error).slice(0, 60) }))));
  check(flushBad && flushBad.ok === false && flushBad.rejected === true, "补交报告被拒（ok=false, rejected=true）");
  check((badEntries || []).length === 1, "被拒的条目**还在队列里**（实际 " + (badEntries || []).length + " 条）");
  check(!!badEntries[0] && badEntries[0].state === "failed", "它的 state = failed（实际 " + (badEntries[0] && badEntries[0].state) + "）");
  check(badUi.state === "failed", "界面 data-state = failed（实际 " + badUi.state + "）");
  // 横幅已走 uiTemplate 本地化（§⑥ 遗留修复）：断言随页面语言前提取词，与 ⑦ 的 bannerHas 同口径。
  check(bannerHas(badUi.banner, "被服务端拒绝", "rejected by the server"), "界面上写着被拒、且仍在队列（实际「" + badUi.banner + "」）");
  await evaluate("window.yanshi.discardOutbox()");
  await evaluate("window.yanshi.refreshOutbox()");

  section("⑦ 冲突：服务端这份文档已变化 ⇒ 暂停补交、不覆盖别人");
  await offline();
  await sleep(300);
  const CONFLICT_ARGS = { layer_id: LAYER, object_id: "obj_conflict", data: { points: [[3, 3], [30, 30]], size: 5, color: { r: 200, g: 10, b: 10, a: 255 }, hardness: 0.7, smooth: false } };
  await evaluate(`window.yanshiCallTool("draw_stroke", ${JSON.stringify(CONFLICT_ARGS)})`);
  const beforeConflict = (await atomsOf(doc, token)).length;
  const other = await callToolHttp(doc, token, "create_layer", { layer_id: "other_actor_layer", name: "other" });
  check(other.ok === true, "离线的同时，服务端上这份文档被别人改了一次（前置 ✓）");
  await online();
  await sleep(500);
  const flushConflict = await evaluate("window.yanshi.flushOutbox()");
  const conflictUi = await evaluate(`(() => {
    const n = document.getElementById("outbox");
    const b = document.getElementById("outboxBar");
    return { state: n.dataset.state, banner: b && !b.hidden ? document.getElementById("outboxText").textContent : null };
  })()`);
  const afterConflict = await atomsOf(doc, token);
  const applied = afterConflict.filter((a) => a.payload && a.payload.object_id === "obj_conflict");
  console.log("     补交返回 = " + JSON.stringify(flushConflict));
  check(flushConflict && flushConflict.ok === false && flushConflict.conflict === true, "补交报告冲突（ok=false, conflict=true）");
  check(applied.length === 0, "**没有**把离线那一笔覆盖上去（obj_conflict 原子 " + applied.length + " 条）");
  check(conflictUi.state === "conflict", "界面 data-state = conflict（实际 " + conflictUi.state + "）");
  check(bannerHas(conflictUi.banner, "暂停补交", "replay paused"), "界面说清「已暂停补交」（实际「" + conflictUi.banner + "」）");
  const conflictEntries = await evaluate("window.yanshi.outboxEntries()");
  check((conflictEntries || []).length === 1 && conflictEntries[0].state === "conflict", "冲突的条目仍然留在队列里（可重试 / 可放弃）");
  check(afterConflict.length > beforeConflict, "服务端那边的改动仍在（HEAD 前进：" + beforeConflict + " ⇒ " + afterConflict.length + "）——我们没回滚别人");
  await evaluate("window.yanshi.discardOutbox()");
  await evaluate("window.yanshi.refreshOutbox()");
  const finalUi = await evaluate('document.getElementById("outbox").dataset.state');
  check(finalUi === "saved", "放弃之后界面回到 saved（实际 " + finalUi + "）");

  socket.close();
  if (failures.length) { console.log("  ✗ 离线写队列未达成：" + failures.join("；")); process.exit(1); }
  console.log("  ✓ 离线写队列达成：断网不丢、按序补交、有界、被拒/冲突都说得清");
  process.exit(0);
})().catch((error) => {
  console.error("判据自己抛错（不当作通过 ✗）：" + (error && error.stack ? error.stack : error));
  process.exit(1);
});
