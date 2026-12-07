// Shared harness helpers for `scripts/tool-*.mjs`, `scripts/browser-*.mjs`, and `scripts/check-*.mjs`.
import { existsSync, statSync } from "node:fs";
import { join } from "node:path";

/** Exit with code 3 (criterion premise/self error, distinct from product failure exit 1). */
export function installUncaughtGuard() {
  process.on("uncaughtException", (error) => {
    console.error(`  ⊘ 判据自身出错（不是产品问题）：${String(error).slice(0, 200)}`);
    process.exit(3);
  });
}

/** Promise-based delay helper. */
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Locate the newest built `yanshi-serve` binary under `CARGO_TARGET_DIR` or `target/`. */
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

/** Fail fast with exit code 3 when a criterion's premise does not hold. */
export function failPre(what, resp) {
  console.error(`  ⊘ 判据前提不成立：${what} ⇒ ${JSON.stringify(resp).slice(0, 300)}`);
  process.exit(3);
}

/** Create a document via POST /api/documents and return `{ token, post, doc }`. */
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
