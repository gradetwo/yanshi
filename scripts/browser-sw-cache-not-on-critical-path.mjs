#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
//
//   · `Cache.prototype.put` 永不 settle ⇒ 导航 **122 ms 照样 commit** ✓
//   · `CacheStorage.prototype.open` 永不 settle ⇒ 导航**停在半路 ✓ 21 s 都没有 commit** ✗
//   · `open` 直接抛 `QuotaExceededError` ⇒ 导航 commit ✓（外层 `catch` 走 `caches.match` 兜住了 ✓）
//
//   ① `open` 挂起时导航仍然 commit ✓ 且 commit 的是**真外壳**（不是错误页／空白页）✓；
//   ③ `put` 挂起时导航照样 commit ✓；
//
//   worker 若中途被回收 ✓ `open` 就**悄悄变回原生** ✓ 导航当然 commit ✓
//   不 commit 说明影响跨轮残留 ✗ 同样退 3（不冒充产品失败 ✓）。
//
//
// 用法：node scripts/browser-sw-cache-not-on-critical-path.mjs <viewer-url> [base] [token] [cdpPort]
import { sleep } from "./lib/criteria-harness.mjs";
const guard = setTimeout(() => {
  console.error("❌ 判据自身超时（连不上 CDP／浏览器没起来 ⇒ 不是产品问题）⇒ 退出码 3");
  process.exit(3);
}, 200000);

const viewer = process.argv[2];
const base = process.argv[3] || (viewer ? new URL(viewer).origin : "http://127.0.0.1:15900");
const port = process.argv[5] || process.env.CDP_PORT || "9333";
const NAV_COMMIT_MS = 10000; // 产品该在几百毫秒内 commit ✓ 给 10 s 是**判据的耐心** ✗ 不是标准
const BLOB_RETURN_MS = 8000; // blob 那一支的有界等待实测 1.5 s ⇒ 给 8 s ✓ 再慢就算"挂住"✗
const PROBE_ASSET = "/viewer.css"; // 外壳真的会拉它 ✓（不是我以为的 URL ✗ 下面还会核对状态码）

let failed = 0;
let voided = null;
const say = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failed += 1;
  return ok;
};
const premise = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} [前提] ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok && !voided) voided = label;
  return ok;
};

async function main() {
  const version = await fetch(`http://127.0.0.1:${port}/json/version`).then((r) => r.json()).catch(() => null);
  if (!version || !version.webSocketDebuggerUrl) {
    console.error(`无法判断：CDP 没起来（${port}）⇒ 退出码 3`);
    process.exit(3);
  }
  const ws = new WebSocket(version.webSocketDebuggerUrl);
  let msgId = 0;
  const pending = new Map();
  const eventWaiters = [];
  ws.addEventListener("message", (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
    for (let i = eventWaiters.length - 1; i >= 0; i -= 1) {
      const w = eventWaiters[i];
      if (w.sessionId && msg.sessionId !== w.sessionId) continue;
      if (w.method === msg.method) { w.resolve(msg); eventWaiters.splice(i, 1); }
    }
  });
  await new Promise((res, rej) => { ws.addEventListener("open", res); ws.addEventListener("error", rej); });
  const send = (method, params = {}, sessionId) => new Promise((res) => {
    const id = ++msgId;
    pending.set(id, res);
    ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
  });
  const value = (r) => {
    const inner = (r && r.result) || {};
    if (inner.exceptionDetails) return { __throw: JSON.stringify(inner.exceptionDetails).slice(0, 200) };
    return (inner.result || {}).value;
  };
  const openTabs = [];
  let swEval = null;

  async function navigateFresh(label) {
    const t = await send("Target.createTarget", { url: "about:blank" });
    const targetId = t.result.targetId;
    openTabs.push(targetId);
    const s = (await send("Target.attachToTarget", { targetId, flatten: true })).result.sessionId;
    await send("Runtime.enable", {}, s);
    await send("Page.enable", {}, s);
    const t0 = Date.now();
    const done = new Promise((res) => {
      eventWaiters.push({ method: "Page.frameStoppedLoading", sessionId: s, resolve: () => res("event") });
      setTimeout(() => res(null), NAV_COMMIT_MS);
    });
    const nav = send("Page.navigate", { url: base + "/" }, s);
    const how = await Promise.race([done, sleep(NAV_COMMIT_MS + 3000).then(() => null)]);
    await Promise.race([nav, sleep(2000).then(() => undefined)]);
    const elapsed = Date.now() - t0;
    const ev = async (expression) => value(await send("Runtime.evaluate",
      { expression, returnByValue: true, awaitPromise: true }, s));
    const out = { how, elapsed, ready: null, shell: null, blob: null, assetStatus: null };
    if (how) {
      out.ready = await ev("document.readyState");
      out.shell = await ev("(!!document.getElementById('effectsList') && document.title.length > 0)");
      out.blob = await ev("(async()=>{const t0=Date.now();try{const r=await fetch('/api/blob/0000000000000000000000000000000000000000');" +
        "return {settled:true,status:r.status,ms:Date.now()-t0};}catch(e){return {settled:'threw',ms:Date.now()-t0,error:String(e&&e.message)};}})()");
      out.assetStatus = await ev("(async()=>{try{const r=await fetch(" + JSON.stringify(PROBE_ASSET) +
        ");return r.status;}catch(e){return 'threw';}})()");
    }
    await send("Target.closeTarget", { targetId }).catch(() => undefined);
    openTabs.splice(openTabs.indexOf(targetId), 1);
    console.log(`  ${label}：commit=${how ? "✓" : "✗（未 commit）"} ${elapsed}ms readyState=${out.ready} ` +
      `外壳在=${out.shell} blob=${JSON.stringify(out.blob)} 资产=${out.assetStatus}`);
    return out;
  }

  const SAB = {
    OPEN_HANG: "(()=>{if(!('__o' in CacheStorage.prototype)){CacheStorage.prototype.__o=CacheStorage.prototype.open;}" +
      "CacheStorage.prototype.open=function(){return new Promise(()=>{});};return 'patched';})()",
    PUT_HANG: "(()=>{if(!('__p' in Cache.prototype)){Cache.prototype.__p=Cache.prototype.put;}" +
      "Cache.prototype.put=function(){return new Promise(()=>{});};return 'patched';})()",
    RESTORE: "(()=>{if(Cache.prototype.__p){Cache.prototype.put=Cache.prototype.__p;delete Cache.prototype.__p;}" +
      "if(CacheStorage.prototype.__o){CacheStorage.prototype.open=CacheStorage.prototype.__o;delete CacheStorage.prototype.__o;}" +
      "return 'restored';})()",
  };
  const READBACK = {
    OPEN_HANG: "String(CacheStorage.prototype.open).slice(0,60)",
    PUT_HANG: "String(Cache.prototype.put).slice(0,60)",
  };
  const isSabotaged = (text) => typeof text === "string" && text.indexOf("[native code]") < 0;

  console.log("── 前提：这台浏览器上真的有已激活的 SW ──");
  const ctrl = await navigateFresh("对照导航（不 sabotage）");
  if (!premise(Boolean(ctrl.how && ctrl.ready === "complete"), "不 sabotage 时导航能 commit",
    ctrl.how ? `${ctrl.elapsed}ms` : "连对照都没 commit ⇒ 环境有问题，先修仪器")) { await finish(); return; }
  say(ctrl.shell === true, "⓪对照拿到的是真外壳（有 `#effectsList` ✓ 有 title ✓）", `shell=${ctrl.shell}`);
  await sleep(1200);
  const swTargets = (await send("Target.getTargets")).result.targetInfos.filter((x) => x.type === "service_worker");
  if (!premise(swTargets.length > 0, "拿得到 SW 调试目标", "导航已 commit ✓ 还拿不到 ⇒ 仪器问题")) { await finish(); return; }
  const swSid = (await send("Target.attachToTarget", { targetId: swTargets[0].targetId, flatten: true })).result.sessionId;
  swEval = (expression) => send("Runtime.evaluate",
    { expression, returnByValue: true, awaitPromise: true }, swSid).then(value);

  console.log("\n── `CacheStorage.open` 挂起（旧代码就是把导航扣在这里 ✗）──");
  console.log("  patch ⇒", JSON.stringify(await swEval(SAB.OPEN_HANG)));
  const appliedText = await swEval(READBACK.OPEN_HANG);
  if (!premise(isSabotaged(appliedText), "sabotage 确实打上了（读回不是原生实现）", JSON.stringify(appliedText))) {
    await swEval(SAB.RESTORE); await finish(); return;
  }
  const hung = await navigateFresh("open 挂起时");
  const stillText = await swEval(READBACK.OPEN_HANG);
  if (!premise(isSabotaged(stillText), "测量结束时 sabotage 仍在（worker 没被回收 ⇒ 那一格不是假绿）",
    JSON.stringify(stillText))) { await swEval(SAB.RESTORE); await finish(); return; }
  await swEval(SAB.RESTORE);
  const restoredText = String(await swEval(READBACK.OPEN_HANG));
  premise(restoredText.indexOf("[native code]") >= 0, "已还原成原生实现", JSON.stringify(restoredText.slice(0, 44)));
  const recheck = await navigateFresh("还原后复测");
  if (!premise(Boolean(recheck.how), "还原后导航恢复 commit（影响不残留 ⇒ 上面那格可信）",
    "仍不 commit ⇒ 环境已污染，结论作废")) { await finish(); return; }

  console.log("\n── 产品断言 ──");
  say(Boolean(hung.how), "①`open` 挂起时导航仍然 commit（缓存不许挡在响应前面）",
    hung.how ? `${hung.elapsed}ms ✓` : `✗ ${NAV_COMMIT_MS}ms 内没有 commit（修复前实测：21s 无 commit）`);
  say(Boolean(hung.how) && hung.ready === "complete" && hung.shell === true,
    "②挂起时 commit 的是真外壳（不是错误页／空白页）", `readyState=${hung.ready} 外壳在=${hung.shell}`);
  const blobMs = hung.blob && typeof hung.blob.ms === "number" ? hung.blob.ms : null;
  say(Boolean(hung.how) && hung.blob && hung.blob.settled === true && blobMs !== null && blobMs < BLOB_RETURN_MS,
    "③`open` 挂起时一次 blob 请求仍在有界时间内返回（有界等待生效）",
    hung.blob ? `settled=${hung.blob.settled} status=${hung.blob.status} ${blobMs}ms` : "✗ 压根没拿到");

  console.log("\n── `Cache.put` 挂起（对照：写缓存更不许扣住响应）──");
  console.log("  patch ⇒", JSON.stringify(await swEval(SAB.PUT_HANG)));
  const putApplied = isSabotaged(await swEval(READBACK.PUT_HANG));
  const putHung = await navigateFresh("put 挂起时");
  const putStill = isSabotaged(await swEval(READBACK.PUT_HANG));
  await swEval(SAB.RESTORE);
  if (premise(putApplied && putStill, "sabotage 全程都在（打前测后各读回一次）",
    `打前=${putApplied} 测后=${putStill}`)) {
    say(Boolean(putHung.how), "④`put` 挂起时导航照样 commit", putHung.how ? `${putHung.elapsed}ms ✓` : "✗ 没 commit");
  }

  console.log("\n── 反向断言：不 sabotage 时写入照旧落地（防止修法变成「干脆不缓存」）──");
  let cached = null;
  for (let i = 0; i < 6; i += 1) {
    cached = await swEval("(async()=>{const c=await caches.open(CACHE);" +
      `const r=await c.match(${JSON.stringify(base + PROBE_ASSET)},{ignoreSearch:true});` +
      "return r?{hit:true,status:r.status}:{hit:false};})()");
    if (cached && cached.hit) break;
    await sleep(600);
  }
  const writeFailures = await swEval("(self.__swWriteFailures||[]).slice(0,4)");
  say(Boolean(cached && cached.hit), "⑤用过的资产真的进了缓存（挪到 `waitUntil` 没把写入弄丢）", JSON.stringify(cached));
  say(Array.isArray(writeFailures) && writeFailures.length === 0,
    "⑥没有静默的写失败（`__swWriteFailures` 为空）", JSON.stringify(writeFailures).slice(0, 160));

  async function finish() {
    if (swEval) await swEval(SAB.RESTORE).catch(() => undefined);
    for (const id of openTabs.slice()) { await send("Target.closeTarget", { targetId: id }).catch(() => undefined); }
    clearTimeout(guard);
    try { ws.close(); } catch (e) {}
    if (voided) {
      console.log(`\n✗ 无法判断：判据自己的前提不成立（${voided}）⇒ 退出码 3（**不是产品失败**）`);
      process.exit(3);
    }
    if (failed) {
      console.log(`\n✗ ${failed} 条没成立 ⇒ 退出码 1（产品红）`);
      process.exit(1);
    }
    console.log("✓ 缓存记账不在响应路径上：`open`/`put` 挂起都不扣住导航与 blob ✓ 而写入照旧落地");
    process.exit(0);
  }
  await finish();
}

main().catch((error) => {
  console.error("无法判断：判据自身抛异常 ⇒ " + String((error && error.stack) || error).slice(0, 300) + " ⇒ 退出码 3");
  process.exit(3);
});
