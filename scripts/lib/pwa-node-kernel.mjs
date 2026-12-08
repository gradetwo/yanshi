#!/usr/bin/env node
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const KERNEL_SOURCE_DIRS = [
  "crates/yanshi-wasm/src",
  "crates/yanshi-render/src",
  "crates/yanshi-core/src",
];
const PKG_WASM = "crates/yanshi-wasm/pkg/yanshi_wasm_bg.wasm";
const WEB_GLUE = "web/wasm/yanshi_wasm.js";
const WEB_WASM = "web/wasm/yanshi_wasm_bg.wasm";

function newestRsMtime(dir, newest = 0) {
  let entries = [];
  try { entries = readdirSync(dir, { withFileTypes: true }); } catch (e) { return newest; }
  for (const entry of entries) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) newest = newestRsMtime(full, newest);
    else if (entry.name.endsWith(".rs")) newest = Math.max(newest, statSync(full).mtimeMs);
  }
  return newest;
}

export function kernelStaleness() {
  let built;
  try {
    built = statSync(PKG_WASM).mtimeMs;
  } catch (e) {
    return { fresh: false, stale: [], reason: `找不到内核产物 ${PKG_WASM} ⇒ 先跑 cargo build -p yanshi-wasm --target wasm32-unknown-unknown ＋ wasm-bindgen` };
  }
  const stale = [];
  for (const dir of KERNEL_SOURCE_DIRS) {
    const newest = newestRsMtime(dir, 0);
    if (newest > built) {
      stale.push(`${dir}（源 ${new Date(newest).toISOString()} > 产物 ${new Date(built).toISOString()}）`);
    }
  }
  for (const file of [WEB_GLUE, WEB_WASM]) {
    try {
      if (statSync(file).size === 0) stale.push(`${file}（空文件）`);
    } catch (e) {
      stale.push(`${file}（缺失）`);
    }
  }
  return stale.length
    ? { fresh: false, stale, reason: "内核产物比源码旧（或 web/wasm 缺东西）⇒ 判据会测到上一版内核" }
    : { fresh: true, stale, reason: "" };
}

let cachedModule = null;

export async function realKernelModule() {
  if (cachedModule) return cachedModule;
  const glue = await import(pathToFileURL(process.cwd() + "/" + WEB_GLUE).href);
  if (typeof glue.initSync !== "function") {
    throw new Error("web/wasm/yanshi_wasm.js 没有 initSync ⇒ 这份 glue 不是 --target web 的产物？");
  }
  const bytes = readFileSync(process.cwd() + "/" + WEB_WASM);
  if (bytes.length === 0) throw new Error(`${WEB_WASM} 是空文件`);
  glue.initSync({ module: bytes });
  cachedModule = glue;
  return glue;
}

export async function bootLocalWithRealKernel({ origin = "https://yanshi-local.test" } = {}) {
  const kernel = await realKernelModule();
  const apiUrl = pathToFileURL(process.cwd() + "/crates/yanshi-http/assets/api-local.js").href;
  const api = await import(apiUrl);
  if (typeof api.__setLocalApiLoadersForTest !== "function") {
    throw new Error("web/api-local.js 没有 __setLocalApiLoadersForTest ⇒ 注入点没了");
  }
  api.__setLocalApiLoadersForTest({ wasm: async () => kernel });
  const stubUrl = pathToFileURL(process.cwd() + "/scripts/lib/pwa-node-stub.mjs").href;
  const { bootPwaLocalApi } = await import(stubUrl);
  const local = await bootPwaLocalApi({ origin, localOnly: true });
  return { local, kernel };
}
