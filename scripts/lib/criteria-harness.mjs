import { existsSync, rmSync, statSync } from "node:fs";
import { join } from "node:path";

export function installUncaughtGuard() {
  const onError = (error) => {
    console.error(`  ⊘ 判据自身出错（不是产品问题）：${String(error).slice(0, 200)}`);
    process.exit(3);
  };
  process.on("uncaughtException", onError);
  process.on("unhandledRejection", onError);
}

export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export function findServeBinary() {
  const candidates = [];
  for (const root of [process.env.CARGO_TARGET_DIR, "target"].filter(Boolean)) {
    for (const profile of ["release", "debug"]) {
      const p = join(root, profile, "yanshi-serve");
      if (existsSync(p)) candidates.push(p);
    }
  }
  candidates.sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
  return candidates[0];
}

export function failPre(what, resp) {
  console.error(`  ⊘ 判据前提不成立：${what} ⇒ ${JSON.stringify(resp).slice(0, 300)}`);
  process.exit(3);
}

export async function createDocClient(base, doc, { width = 288, height = 512, ...extra } = {}) {
  const made = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width, height, ...extra }),
    })
  ).json();
  const token = made.token;
  if (!token) {
    console.error("  ⊘ 不可判：建不出文档");
    process.exit(3);
  }
  const post = async (tool, args) => {
    const r = await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args ?? {}),
    });
    return r.json();
  };
  return { token, made, post, doc };
}

const __tempPaths = [];
let __cleanupRegistered = false;
function __cleanupTemp() {
  for (let attempt = 0; attempt < 3; attempt += 1) {
    let left = 0;
    for (const p of __tempPaths) {
      try { rmSync(p, { recursive: true, force: true }); } catch { left += 1; }
    }
    if (left === 0) return;
    try { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200); } catch {}
  }
}
export function trackTemp(path) {
  if (!__cleanupRegistered) {
    __cleanupRegistered = true;
    process.on("exit", __cleanupTemp);
    for (const sig of ["SIGINT", "SIGTERM"]) {
      process.on(sig, () => { __cleanupTemp(); process.exit(130); });
    }
  }
  __tempPaths.push(path);
  return path;
}

export function installJudgeTimeout(ms = Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000), msg = "判据超时（浏览器/CDP 可能没起来）") {
  const t = setTimeout(() => {
    console.error(`❌ 判据自身的求值失败（不是产品问题）⇒ ${msg} ⇒ 退出码 3`);
    process.exit(3);
  }, ms);
  t.unref();
  return t;
}

export function createReporter() {
  const fails = [];
  const ok = (m) => console.log(`  ✓ ${m}`);
  const bad = (m) => { fails.push(m); console.log(`  ✗ ${m}`); };
  return { fails, ok, bad };
}

export function createDetailReporter() {
  const problems = [];
  const ok = (label, detail) => console.log("✓ " + label + (detail === undefined ? "" : "  [" + JSON.stringify(detail) + "]"));
  const bad = (label, detail) => {
    problems.push(label);
    console.log("✗ " + label + (detail === undefined ? "" : "  [" + JSON.stringify(detail) + "]"));
  };
  return { problems, ok, bad };
}

export function makeCaller(base) {
  return async (doc, token, tool, args) => (
    await fetch(`${base}/api/tools/${tool}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args ?? {}),
    })
  ).json();
}
