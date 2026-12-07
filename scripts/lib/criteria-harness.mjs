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
