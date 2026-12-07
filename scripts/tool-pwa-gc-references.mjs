#!/usr/bin/env node
//
//
//
//   把 `for (const a of atoms || []) walk(a && a.payload, null);`
//   换成   `for (const a of (atoms || []).filter(x => x && x.payload && x.payload.bitmap)) walk({ blob_hash: a.payload.bitmap.blob_hash }, null);`
installUncaughtGuard();
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
import { pathToFileURL } from "node:url";

class MemStore {
  constructor() { this.map = new Map(); }
  put(v) { this.map.set(v.id ?? v.hash ?? v.doc, v); return ok(); }
  get(k) { return ok(this.map.get(k)); }
  getAll() { return ok([...this.map.values()]); }
  delete(k) { this.map.delete(k); return ok(); }
  createIndex() {}
}
const ok = (result) => { const r = { result, onsuccess: null, onerror: null }; queueMicrotask(() => r.onsuccess && r.onsuccess()); return r; };
function makeIndexedDB() {
  const stores = new Map();
  return {
    open() {
      const req = { result: null, onupgradeneeded: null, onsuccess: null, onerror: null };
      const db = {
        objectStoreNames: { contains: (n) => stores.has(n) },
        createObjectStore: (n) => { stores.set(n, new MemStore()); return { createIndex() {} }; },
        transaction: (n) => {
          const names = Array.isArray(n) ? n : [n];
          const t = { objectStore: (name) => {
            if (!names.includes(name)) throw new Error(`事务没有包含 store「${name}」`);
            if (!stores.has(name)) stores.set(name, new MemStore());
            return stores.get(name);
          } };
          setTimeout(() => { if (typeof t.oncomplete === "function") t.oncomplete(); }, 0);
          return t;
        },
      };
      req.result = db;
      queueMicrotask(() => { req.onupgradeneeded && req.onupgradeneeded(); req.onsuccess && req.onsuccess(); });
      return req;
    },
  };
}
const stub = (name, value) =>
  Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
stub("indexedDB", makeIndexedDB());
stub("location", { origin: "https://x.test", href: "https://x.test/" });
stub("navigator", { gpu: undefined });
stub("window", { fetch: () => Promise.resolve(new Response("{}", { status: 200 })) });

const base = pathToFileURL(`${process.cwd()}/web/`).href;
const { makeLocalApi } = await import(base + "api-local.js");
const { open, putBlob, getBlob, tx, wrap } = await import(base + "store.js");

const db = await open();
const local = await makeLocalApi(db);
const bad = [];
const check = (c, m) => { if (!c) bad.push(m); console.log(`  ${c ? "✓" : "✗"} ${m}`); };
const call = (path, init = {}) =>
  local(new Request(`https://x${path}?doc=g1`, { method: init.method ?? "GET", ...init }));

await call("/api/documents", { method: "POST", body: JSON.stringify({ doc_id: "g1", width: 64, height: 64 }) });
await call("/api/atoms", { method: "POST", body: JSON.stringify({ kind: "create_layer", layer_id: "LA", name: "层" }) });

const hashA = "sha256:" + "a".repeat(64);
const hashB = "sha256:" + "b".repeat(64);
const hashC = "sha256:" + "c".repeat(64);
await putBlob(db, hashA, [1, 2, 3, 4]);
await putBlob(db, hashB, [5, 6, 7, 8]);
await putBlob(db, hashC, [9, 9]);

const imp = await (await call("/api/tools/import_image", {
  method: "POST", body: JSON.stringify({ blob_hash: hashA, layer_id: "LA", object_id: "oImg", width: 1, height: 1 }),
})).json();
check(imp.ok === true, `import_image 应成功（制造**顶层** blob_hash 引用 ✗）：${JSON.stringify(imp).slice(0, 120)}`);
await call("/api/atoms", { method: "POST", body: JSON.stringify({
  kind: "create_object", payload: { object_id: "oRas", layer_id: "LA", bitmap: { blob_hash: hashB } } }) });

const dry = await (await call("/api/tools/collect_garbage", { method: "POST", body: JSON.stringify({}) })).json();
check(dry.dry_run === true && dry.reclaimed_blobs === 0,
  `不带 confirm 必须只试运行 ✗（实测 ${JSON.stringify(dry).slice(0, 120)}）`);

check(dry.referenced === 2,
  `referenced 应为 2（顶层 A ＋ 嵌套 B ✓）✗（实测 ${dry.referenced} —— 顶层引用隐形 ⇒ 正是要删在用图的口径 ✗）`);

check(JSON.stringify(dry.orphans) === JSON.stringify([hashC]),
  `orphans 必须恰为 [C] ✗（实测 ${JSON.stringify(dry.orphans)}）`);

// **④ 真删之后：A／B 仍在、C 消失**
const gc = await (await call("/api/tools/collect_garbage", { method: "POST", body: JSON.stringify({ confirm: true }) })).json();
check(gc.reclaimed_blobs === 1 && gc.dry_run === false, `confirm:true 应恰回收 1 个 ✗（实测 ${gc.reclaimed_blobs}）`);
check(!!(await getBlob(db, hashA)), "被 import_image（顶层 blob_hash）引用的 A 必须存活 ✗（被删＝数据丢失 ✓）");
check(!!(await getBlob(db, hashB)), "被 payload.bitmap.blob_hash 引用的 B 必须存活 ✗");
check((await getBlob(db, hashC)) === null, "无引用的 C 必须被回收 ✗");

const hashTtl = "sha256:" + "e".repeat(64);
await putBlob(db, hashTtl, [1, 2, 3]);
const freshDry = await (await call("/api/tools/collect_garbage", { method: "POST",
  body: JSON.stringify({ ttl_seconds: 3600 }) })).json();
check(freshDry.ttl_seconds === 3600,
  `回执必须原样报回 ttl_seconds ✗（实测 ${JSON.stringify(freshDry.ttl_seconds)}）`);
check(freshDry.kept_fresh_count >= 1,
  `新鲜的孤儿必须被 ttl 挡下（kept_fresh_count ≥ 1）✗（实测 ${freshDry.kept_fresh_count}）`);
const freshGc = await (await call("/api/tools/collect_garbage", { method: "POST",
  body: JSON.stringify({ confirm: true, ttl_seconds: 3600 }) })).json();
check(freshGc.reclaimed_blobs === 0 && !!(await getBlob(db, hashTtl)),
  `ttl_seconds:3600 不得删掉刚写入的孤儿 ✗（reclaimed=${freshGc.reclaimed_blobs}）`);
const zeroGc = await (await call("/api/tools/collect_garbage", { method: "POST",
  body: JSON.stringify({ confirm: true, ttl_seconds: 0 }) })).json();
check(zeroGc.reclaimed_blobs === 1 && (await getBlob(db, hashTtl)) === null,
  `ttl_seconds:0 必须回收那个孤儿 ✗（reclaimed=${zeroGc.reclaimed_blobs}）`);

// **⑤ blob_gc 盘点同口径**：无引用数恰为 0（删完 C 之后）
const bg = await (await call("/api/tools/blob_gc", { method: "POST", body: JSON.stringify({}) })).json();
check(bg.blobs === 2 && bg.referenced === 2 && bg.unreferenced === 0,
  `blob_gc 应报 blobs=2｜referenced=2｜unreferenced=0 ✗（实测 ${bg.blobs}/${bg.referenced}/${bg.unreferenced}）`);

const exRes = await call("/api/tools/export_project", { method: "POST", body: JSON.stringify({}) });
const exText = await exRes.text();
const ex = JSON.parse(exText);
check(ex.blobs_embedded === 2 && ex.blobs_skipped === 0,
  `export_project 应嵌 2 个、漏 0 个 ✗（实测 embedded=${ex.blobs_embedded} skipped=${ex.blobs_skipped}）`);
let projText = null;
if (typeof ex.url === "string" && ex.url.startsWith("blob:")) {
  try { projText = await (await fetch(ex.url)).text(); }
  catch (e) {
    console.log(`  ⊘ 不可判：本环境取不了 blob: URL（${String(e).slice(0, 80)}）——`);
    console.log("     引用数断言已跑过 ✓，但「包内含 A」需能读包文本的环境 ⇒ 按前提不成立 exit(3)");
    if (bad.length) { console.log(`  ❌ ${bad.length} 处不符`); process.exit(1); }
    process.exit(3);
  }
}
const b64A = projText && (projText.match(new RegExp('"' + hashA.replace(/[:]/g, "\\$&") + '":"([^"]+)"')) || [])[1];
check(!!b64A && Buffer.from(b64A, "base64").join(",") === (await getBlob(db, hashA)).join(","),
  "工程包必须含**顶层引用**的 A 且字节一致 ✗（旧版静默丢图 ⇒ 工程包缺内容 ✓）");

const hashD = "sha256:" + "d".repeat(64);
await putBlob(db, hashD, [7]);
await call("/api/atoms", { method: "POST", body: JSON.stringify({
  kind: "create_object",
  payload: { object_id: "oNes", layer_id: "LA", data: { texture: [{ blob_hash: hashD }] } } }) });
const gc2 = await (await call("/api/tools/collect_garbage", { method: "POST", body: JSON.stringify({}) })).json();
check(gc2.referenced === 3 && JSON.stringify(gc2.orphans) === "[]",
  `嵌套于数组的 blob_hash 也必须算引用 ✗（实测 referenced=${gc2.referenced} orphans=${JSON.stringify(gc2.orphans)}）`);

if (bad.length) {
  console.log(`\n  ❌ ${bad.length} 处不符（本地 blob 引用闭包）`);
  process.exit(1);
}
console.log("\n  ✓ 本地 GC／盘点／导出三处的 blob 引用闭包与服务端同口径（递归收 blob_hash/blob）");
