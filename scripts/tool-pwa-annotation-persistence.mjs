#!/usr/bin/env node
//
//
//
//   `if (typeof localStorage !== "undefined" && !(last && last.persisted === false)) {`
//   换回旧版   `if (typeof localStorage !== "undefined") {`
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

let quotaOn = true;
const lsBacking = new Map();
stub("localStorage", {
  getItem: (k) => (lsBacking.has(k) ? lsBacking.get(k) : null),
  setItem: (k, v) => {
    if (quotaOn) { const e = new Error("exceeded the quota"); e.name = "QuotaExceededError"; throw e; }
    lsBacking.set(k, v);
  },
});
const warns = [];
const realWarn = console.warn;
console.warn = (...a) => { warns.push(a.join(" ")); realWarn(...a); };

const base = pathToFileURL(`${process.cwd()}/web/`).href;
const { makeLocalApi } = await import(base + "api-local.js");
const { open } = await import(base + "store.js");

const db = await open();
const local = await makeLocalApi(db);
const bad = [];
const check = (c, m) => { if (!c) bad.push(m); console.log(`  ${c ? "✓" : "✗"} ${m}`); };
const call = (path, init = {}) =>
  local(new Request(`https://x${path}?doc=a1`, { method: init.method ?? "GET", ...init }));

await call("/api/documents", { method: "POST", body: JSON.stringify({ doc_id: "a1", width: 64, height: 64 }) });

const ann = await (await call("/api/tools/create_annotation", {
  method: "POST",
  body: JSON.stringify({ type: "region", intent: "modify", target: { bbox: { x: 0, y: 0, w: 10, h: 10 } }, content: "这里暗一点" }),
})).json();
check(ann.ok === true, `create_annotation 本身应成功（内存里要有 ✓）：${JSON.stringify(ann).slice(0, 140)}`);
check(ann.channel === "memory",
  `setItem 被配额打回 ⇒ channel 必须如实报 memory ✗（实测 ${JSON.stringify(ann.channel)} —— 报 localStorage 就是撒谎 ✓）`);

check(warns.some((w) => w.includes("未能持久化") && w.includes("quota")),
  `持久化失败必须 console.warn 说出原因（含底层错误摘要 ✗）（实测 warn 条数 ${warns.length}）`);

const got = await (await call("/api/tools/get_annotation", {
  method: "POST", body: JSON.stringify({ annotation_id: ann.annotation_id }) })).json();
check(got.ok === true && got.channel === "memory",
  `失败状态下的读响应也必须报 memory ✗（实测 ${JSON.stringify(got.channel)}）`);

quotaOn = false;
const upd = await (await call("/api/tools/update_annotation", {
  method: "POST",
  body: JSON.stringify({ annotation_id: ann.annotation_id, content: "改完了", status: "pending" }),
})).json();
check(upd.ok === true && upd.channel === "localStorage",
  `下一次成功写之后 channel 必须自愈回 localStorage ✗（实测 ok=${upd.ok} channel=${JSON.stringify(upd.channel)}）`);
check(lsBacking.has("yanshi:annotations:a1"), "成功写必须真的落到 localStorage ✓");

delete globalThis.localStorage;
const ann5 = await (await call("/api/tools/create_annotation", {
  method: "POST",
  body: JSON.stringify({ type: "text", intent: "add", target: { bbox: { x: 1, y: 1, w: 2, h: 2 } }, content: "纯内存" }),
})).json();
check(ann5.ok === true && ann5.channel === "memory",
  `localStorage 不存在时 channel 必须报 memory（且标注仍可用）✗（实测 ${JSON.stringify(ann5.channel)}）`);

if (bad.length) {
  console.log(`\n  ❌ ${bad.length} 处不符（标注通道的诚实性）`);
  process.exit(1);
}
console.log("\n  ✓ 标注 channel 报「实际生效」的通道：配额失败即降级、说得出原因、成功写自愈");
