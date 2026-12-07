#!/usr/bin/env node
//
//
//
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const BASE = process.env.YANSHI_PWA_BASE ?? "https://yanshi-online.wangda.today";
const bust = "?t=" + Date.now();
const fails = [];
let checked = 0;

const REQUIRE = process.env.YANSHI_LIVE_REQUIRE === "1";
const isNetworkError = (err) => {
  const m = String((err && err.message) || err) + " " + String((err && err.cause && err.cause.code) || "");
  return /ENOTFOUND|EAI_AGAIN|ECONNREFUSED|ECONNRESET|ETIMEDOUT|fetch failed|network/i.test(m);
};
try {
  await fetch(BASE + "/health", { cache: "no-store" });
} catch (err) {
  if (isNetworkError(err) && !REQUIRE) {
    console.log("  SKIP 无法访问 " + BASE + "（" + String((err && err.message) || err) + "）");
    console.log("\n⏭  线上 PWA 冒烟跳过 ✓（无网；设 YANSHI_LIVE_REQUIRE=1 可强制要求网络）");
    process.exit(0);
  }
  console.error("  FAIL 网络不可用且要求联网：" + String((err && err.message) || err));
  process.exit(1);
}

const getOnce = async (path) => {
  const res = await fetch(BASE + path, { cache: "no-store" });
  const buf = new Uint8Array(await res.arrayBuffer());
  return {
    status: res.status,
    bytes: buf.length,
    ctype: String(res.headers.get("content-type") || ""),
    text: new TextDecoder().decode(buf),
  };
};

const get = async (path) => {
  let last = null;
  for (let attempt = 1; attempt <= 3; attempt += 1) {
    last = await getOnce(path);
    if (last.status < 500) return last;
    if (attempt < 3) {
      console.log(`  RETRY ${path} 返回 ${last.status}（第 ${attempt} 次）⇒ 700ms 后重试`);
      await new Promise((r) => setTimeout(r, 700));
    }
  }
  console.log(`  RETRY ${path} 连续 3 次 5xx（最后 ${last.status}）⇒ 判定为持续故障`);
  return last;
};
const check = (ok, msg) => { checked += 1; if (!ok) fails.push(msg); console.log(`  ${ok ? "OK  " : "FAIL"} ${msg}`); };

try {
  const page = await get("/" + bust);
  const api = await get("/api-local.js" + bust);
  if (page.status !== 200) check(false, `首页应 200（实测 ${page.status}）`);
  else {
    const lines = page.text.split("\n");
    const sentinel = lines.findIndex((l) => l.includes("__pwaSentinel"));
    const diag = lines.findIndex((l) => l.includes("__pwaDiag"));
    check(sentinel >= 0 && sentinel <= 30, `哨兵应在页面最前（第 ${sentinel + 1} 行）`);
    check(diag >= 0, `诊断哨兵应存在（第 ${diag + 1} 行）`);
    check((page.text.match(/__pwaSentinel/g) || []).length === 4, "哨兵引用应为 4 次");
  }
  if (api.status !== 200) check(false, `本地层应 200（实测 ${api.status}）`);
  else {
    check(api.text.includes('"/api/blob"'), "本地层应有 /api/blob 分支");
    check(api.text.includes("__binary"), "二进制 body 不应被当 JSON 解析");
    check(api.text.includes("kernel_unavailable"), "内核不可用应如实 501");
  }
  // A 200 is not enough: a name the host cannot resolve falls back to the page, which
  // is also a 200 with an html content type. That is exactly how a broken brush path
  // looked healthy, so assert the payload is a real file.
  // /health cannot be checked over plain http here: the static host answers unknown
  // paths with the page, so only a browser with the fetch override sees the real
  // response. That contract is guarded by the behaviour criterion and by the browser
  // criterion, both of which install the override.
  const brush = await get("/brushes/100_pct__Opaque.myb");
  check(brush.status === 200 && brush.bytes > 1000 && brush.ctype.indexOf("html") < 0,
    `笔刷必须是真文件而不是页面回退（status ${brush.status}｜${brush.bytes} 字节｜${brush.ctype}）`);
  const brush2 = await get("/brushes/Round_n_1.myb");
  check(brush2.status === 200 && brush2.bytes > 1000 && brush2.ctype.indexOf("html") < 0,
    `第二个笔刷同样必须是真文件（${brush2.bytes} 字节｜${brush2.ctype}）`);
  for (const p of ["/brand/svg/icon-light.svg", "/icons/icon.svg", "/samples/sample-yanshi.png",
                   "/wasm/yanshi_wasm.js"]) {
    const r = await get(p);
    check(r.status === 200, `${p} 应 200（实测 ${r.status}）`);
  }
} catch (err) {
  check(false, `请求失败：${String((err && err.message) || err)}`);
}

if (checked < 6) {
  fails.push(`只检查了 ${checked} 项 ⇒ 少于 6 ⇒ 判据可能被削弱或网络异常`);
  console.log(`  FAIL 检查项数 ${checked} < 6`);
}
console.log(fails.length === 0
  ? `\n✅ 线上 PWA 冒烟通过 ✓（检查 ${checked} 项）`
  : `\n❌ 线上 PWA 冒烟失败 ✗（检查 ${checked} 项，${fails.length} 项不符）`);
process.exit(fails.length === 0 ? 0 : 1);
