#!/usr/bin/env node
import { pathToFileURL } from "node:url";

class MemStore {
  constructor() { this.map = new Map(); }
  put(v) { this.map.set(v.id ?? v.hash ?? v.doc ?? v.key, v); return ok(); }
  get(k) { return ok(this.map.get(k)); }
  delete(k) { this.map.delete(k); return ok(undefined); }
  getAll() { return ok([...this.map.values()]); }
  createIndex() {}
}
const ok = (result) => { const r = { result, onsuccess: null, onerror: null }; queueMicrotask(() => r.onsuccess && r.onsuccess()); return r; };
export function makeIndexedDB() {
  const stores = new Map();
  return {
    open() {
      const req = { result: null, onupgradeneeded: null, onsuccess: null, onerror: null };
      const db = {
        objectStoreNames: { contains: (n) => stores.has(n) },
        createObjectStore: (n) => { stores.set(n, new MemStore()); return { createIndex() {} }; },
        transaction: (n) => {
          const names = Array.isArray(n) ? n : [n];
          const storeFor = (name) => {
            if (!names.includes(name)) {
              throw new Error(`事务没有包含 store「${name}」（现有：${names.join(",")}）`);
            }
            if (!stores.has(name)) stores.set(name, new MemStore());
            return stores.get(name);
          };
          const t = { objectStore: (name) => storeFor(name) };
          setTimeout(() => {
            if (typeof t.oncomplete === "function") t.oncomplete();
          }, 0);
          return t;
        },
      };
      req.result = db;
      queueMicrotask(() => { req.onupgradeneeded && req.onupgradeneeded(); req.onsuccess && req.onsuccess(); });
      return req;
    },
  };
}

export async function bootPwaLocalApi({ origin = "https://yanshi-local.test", localOnly = true } = {}) {
  const def = (name, value) =>
    Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
  def("indexedDB", makeIndexedDB());
  def("location", { origin, href: origin + "/" });
  def("navigator", { gpu: undefined });   // **模拟「无 WebGPU」⇒ 后端应为 cpu ✓**
  def("window", { __pwaLocalOnly: localOnly,
                   fetch: () => Promise.resolve(new Response("{}", { status: 200 })) });
  const webDir = pathToFileURL(process.cwd() + "/crates/yanshi-http/assets/").href;
  const { makeLocalApi } = await import(webDir + "api-local.js");
  const { open } = await import(webDir + "store.js");
  return await makeLocalApi(await open());
}
