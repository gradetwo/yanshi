#!/usr/bin/env node
//
//
//
//
//
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { setStamp, STAMP_TOKEN, STAMP_PREFIXES } from "./pwa-stamp.mjs";
import { trackTemp } from "./lib/temp-dirs.mjs";

const SYNC = "scripts/pwa-sync-viewer.mjs";
const PRODUCTS = ["index.html", "service-worker.js", "viewer-app.js"];
const failures = [];
let okCount = 0;
let ranCount = 0;
const check = (ok, label, detail) => {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  ranCount += 1;
  if (ok) okCount += 1; else failures.push(label + (detail ? "：" + detail : ""));
};
const READ = /yanshi-(?:shell|online)-([A-Za-z0-9._-]+)/g;
const stampsIn = (text) => [...text.matchAll(READ)].map((m) => m[1]);
const SHELL_ONLY = /yanshi-shell-([A-Za-z0-9._-]+)/g;
const shellStampsIn = (text) => [...text.matchAll(SHELL_ONLY)].map((m) => m[1]);
const NUMERIC = /^\d{13}$/;

// ─────────────────────────────────────────────────────────────────────────────
// ─────────────────────────────────────────────────────────────────────────────
console.log("① 单元（setStamp 对真实构建号形状）：");

const DIRTY = "yanshi-shell-29a7b41e-dirty-dad838e8";
const line = `caches.open("${DIRTY}")`;
const stamped = setStamp(line, "yanshi-shell", "3311211289735");
check(stamped === `caches.open("yanshi-shell-3311211289735")`,
  "git 式脏号必须被**整串**换掉（**不许留 `irty-…` 尾巴 ✓**）", stamped);

check(stampsIn(stamped).length === 1 && NUMERIC.test(stampsIn(stamped)[0]),
  "换完只剩一个戳，且是 13 位数字", stampsIn(stamped).join("|"));

check(setStamp(stamped, "yanshi-shell", "3311211289735") === stamped,
  "对已打戳的文本再打一次 ⇒ 结果不变（幂等 ✓）");

const corrupted = `caches.open("yanshi-shell-4036615775438irty-f3ba45b2")`;
const healed = setStamp(corrupted, "yanshi-shell", "3311211289735");
check(healed === `caches.open("yanshi-shell-3311211289735")`,
  "被旧版截脏过的名字 ⇒ 再同步一次必须**自愈**（**否则主干上的脏值永远留在产物里 ✓**）", healed);

const two = `const A="yanshi-online-1111111111111",B="yanshi-online-abc9999d-dirty-00000000";`;
const both = setStamp(two, "yanshi-online", "3311211289735");
check(stampsIn(both).length === 2 && stampsIn(both).every((v) => NUMERIC.test(v)),
  "同一行两处 ⇒ 必须都换掉（**非全局只换第一处 ✗**）", stampsIn(both).join("|"));

const ph = setStamp(`const C="yanshi-shell-__BUILD_ID__";`, "yanshi-shell", "3311211289735");
check(stampsIn(ph).every((v) => NUMERIC.test(v)) && !ph.includes("__BUILD_ID__"),
  "占位符 `__BUILD_ID__` 也必须被换掉（**源头那一份靠它 ✓**）", ph);

const letters = setStamp(`const CACHE = "yanshi-online-abc1234d-dirty-ef56789a";`, "yanshi-online", "3311211289735");
check(letters.includes("yanshi-online-3311211289735") && !letters.includes("abc1234d"),
  "字母式旧戳也必须被换掉（**旧版 `\\d+` 在这儿**静默不更新** ✓）**", letters);

check(STAMP_TOKEN === "[A-Za-z0-9_-]+" && STAMP_PREFIXES.length === 2,
  "`pwa-stamp.mjs` 仍导出同一个形状（**改了形状 ⇒ 本判据要重新核对 ✓**）", STAMP_TOKEN);

// ─────────────────────────────────────────────────────────────────────────────
// ─────────────────────────────────────────────────────────────────────────────
console.log("");
console.log("② 结构（替换只经由 setStamp）：");
const stripComments = (t) => t.split("\n").filter((l) => !/^\s*(\/\/|\/\/!|\*|\/\*)/.test(l)).join("\n");
const scriptsDir = "scripts";
if (!existsSync(scriptsDir)) {
  console.error("✗ 找不到 scripts/ ⇒ 结构层无法判定（不是产品失败）⇒ 退出码 3");
  process.exit(3);
}
const DEPLOY_SCRIPTS = [
  "pwa-sync-viewer.mjs", "pwa-sync-wasm.mjs", "serve-web.mjs",
  "mediums-sync.mjs", "deploy-pwa.sh",
].filter((f) => existsSync(join(scriptsDir, f)));
check(DEPLOY_SCRIPTS.length > 0, "部署链路的脚本清单非空", DEPLOY_SCRIPTS.join(","));
const offenders = [];
for (const f of DEPLOY_SCRIPTS) {
  const body = stripComments(readFileSync(join(scriptsDir, f), "utf8"));
  const bad = body.split("\n").filter((l) =>
    /yanshi-(shell|online)/.test(l) &&
    (/\.(?:replace|replaceAll)\(/.test(l) || /new RegExp\(/.test(l)) &&
    !/setStamp\(/.test(l));
  if (bad.length) offenders.push(`${f}：${bad[0].trim().slice(0, 90)}`);
}
check(offenders.length === 0,
  "部署链路里不许再有第二份「戳的替换」写法（**四份不同字符类 ⇒ 就是这次的根因 ✓**）",
  offenders.join(" ｜ ") || `已查 ${DEPLOY_SCRIPTS.length} 个脚本`);

// ─────────────────────────────────────────────────────────────────────────────
// ─────────────────────────────────────────────────────────────────────────────
console.log("");
console.log("③ 端到端（临时镜像跑 pwa-sync-viewer）：");
const T = trackTemp(mkdtempSync(join(tmpdir(), "pwa-stamp-shape-")));
let verdict = 0;
try {
  for (const need of ["web", "crates", "assets"]) {
    if (!existsSync(need)) {
      console.error(`✗ 缺少 ${need}/ ⇒ 端到端前提不成立（不是产品失败）⇒ 退出码 3`);
      process.exit(3);
    }
  }
  symlinkSync(resolve("crates"), join(T, "crates"));
  symlinkSync(resolve("assets"), join(T, "assets"));
  cpSync(resolve("web"), join(T, "web"), { recursive: true });
  const indexPath = join(T, "web", "index.html");
  if (!existsSync(indexPath)) {
    console.error("✗ 临时镜像里没有 web/index.html ⇒ 前提不成立 ⇒ 退出码 3");
    process.exit(3);
  }
  const before = readFileSync(indexPath, "utf8");
  const SHELL_BEFORE = /yanshi-shell-[A-Za-z0-9._-]+/;
  if (!SHELL_BEFORE.test(before)) {
    console.error("✗ `web/index.html` 里一个 `yanshi-shell-` 戳都没有 ⇒ 无从注入 ⇒ 退出码 3");
    process.exit(3);
  }
  const sentinel = "abc1234d-dirty-ef56789a";
  writeFileSync(indexPath, before.replace(SHELL_BEFORE, `yanshi-shell-${sentinel}`)
    + `\n<!-- 第二处哨兵：yanshi-shell-${sentinel}-2 -->\n`);
  check(readFileSync(indexPath, "utf8").split(sentinel).length - 1 === 2,
    "端到端的输入里必须有**两处**字母式脏号（**少了 ⇒ 这一层什么都没验 ✓**）",
    `哨兵出现 ${(readFileSync(indexPath, "utf8").split(sentinel).length - 1)} 次`);
  const run = spawnSync("node", [resolve(SYNC), "--allow-missing-server"],
    { cwd: T, encoding: "utf8", timeout: 240_000 });
  if (run.error || run.status !== 0) {
    const why = run.error ? String(run.error)
      : `退出码 ${run.status}：${((run.stdout || "") + (run.stderr || "")).split("\n").filter((x) => x.trim()).slice(-3).join(" / ").slice(0, 260)}`;
    console.error(`✗ 同步脚本没跑成 ⇒ 前提不成立（不是产品失败）⇒ 退出码 3（${why}）`);
    process.exit(3);
  }
  const per = {};
  const missing = [];
  for (const p of PRODUCTS) {
    const f = join(T, "web", p);
    if (!existsSync(f)) { missing.push(p); continue; }
    per[p] = shellStampsIn(readFileSync(f, "utf8"));
  }
  check(missing.length === 0, "三份产物都在", missing.length ? `缺 ${missing.join(",")}` : PRODUCTS.join(","));
  const values = [...new Set(Object.values(per).flat())];
  check(values.length > 0, "产物里**读到了**戳（**空集合 ⇒ 下面的断言是安慰剂 ✓**）",
    Object.entries(per).map(([k, v]) => `${k}:${v.length}`).join(" ｜ "));
  const nonNumeric = values.filter((v) => !NUMERIC.test(v));
  check(nonNumeric.length === 0,
    "产物里每个戳都是 13 位数字（**脏尾巴 ⇒ 有字母 ⇒ 这条红 ✓**）",
    values.join("|").slice(0, 160));
  check(values.length === 1,
    "**三份产物的戳必须是同一个值**（**名字一分岔 ⇒ 离线外壳取不到 ✓）**",
    Object.entries(per).map(([k, v]) => `${k}=${[...new Set(v)].join(",") || "无"}`).join(" ｜ ").slice(0, 200));
  check(!readFileSync(indexPath, "utf8").includes(sentinel),
    "**我造的字母式脏号（两处）必须被同步全换掉**（**旧版窄类 ⇒ 留下 `irty-…` 尾巴 ✓**）",
    `哨兵 ${sentinel}`);
} finally {
  rmSync(T, { recursive: true, force: true });
}

console.log("");
if (okCount + failures.length !== ranCount) {
  console.error(`  ✗ 计数不自洽：通过 ${okCount} ＋ 失败 ${failures.length} ≠ 跑过 ${ranCount} 条 ⇒ 判据自己坏了 ✗`);
  process.exit(3);
}
console.log(`  计数自洽：通过 ${okCount} ＋ 失败 ${failures.length} = 跑过 ${ranCount} 条 ✓`);
if (failures.length) {
  console.log(`  结论：✗ ${failures.length} 条失败｜通过 ${okCount} 条`);
  for (const f of failures) console.error("   - " + f);
  verdict = 1;
} else {
  console.log(`  结论：✓ 构建戳形状只有一处定义，且产物多处同戳、纯数字（通过 ${okCount} 条）`);
}
process.exit(verdict);
