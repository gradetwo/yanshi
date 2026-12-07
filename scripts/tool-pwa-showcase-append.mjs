#!/usr/bin/env node
//
//
//
//
// **∴ 用法 ✗**：`node scripts/tool-pwa-showcase-append.mjs`
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync, realpathSync, lstatSync, unlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { trackTemp } from "./lib/temp-dirs.mjs";

const SRC = "assets/showcase";
const DST = "web/showcase";
const SYNC = "scripts/pwa-sync-viewer.mjs";
const READERS = ["README.md", "README.zh-CN.md", "crates/yanshi-http/src/viewer.rs", "web/index.html"];

const failures = [];
let ranCount = 0;
let okCount = 0;
const check = (ok, label, detail) => {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  ranCount += 1;
  if (ok) okCount += 1; else failures.push(label + (detail ? "：" + detail : ""));
};

for (const need of [SRC, DST, SYNC, "web", "crates", "assets"]) {
  if (!existsSync(need)) {
    console.error(`✗ 缺少 ${need} ⇒ 前提不成立（不是产品失败）⇒ 退出码 3`);
    process.exit(3);
  }
}
const srcNames = readdirSync(SRC).filter((f) => f.endsWith(".png")).sort();
const dstNames = readdirSync(DST).sort();
check(srcNames.length > 0, "源里**有**展示图（**空集合 ⇒ 下面几条是安慰剂 ✓**）", `${srcNames.length} 张：${srcNames.join(",")}`);

// ─────────────────────────────────────────────────────────────────────────────
// ─────────────────────────────────────────────────────────────────────────────
console.log("① `web/showcase` 里每个文件都要有身份（**同步来的 ✗ 或故意入库的 ✓**）：");
const readerText = READERS.filter(existsSync).map((f) => readFileSync(f, "utf8"));
check(READERS.filter(existsSync).length === READERS.length,
  "四份引用方都在（**少一份 ⇒ 「谁引用了」这个问题就答不全 ✓**）",
  READERS.map((f) => `${f}${existsSync(f) ? "✓" : "✗"}`).join(" ｜ "));
const referenced = (name) => readerText.some((t) => t.includes(`showcase/${name}`));
const orphans = dstNames.filter((n) => !srcNames.includes(n) && !referenced(n));
check(orphans.length === 0,
  "**不许有**「既不在源里、又没人引用」的文件（**那才是真残留 ✗ 而它的解法是查引用、不是一律清空 ✓**）",
  orphans.length ? `无身份：${orphans.join(",")}` :
    `包里 ${dstNames.length} 个 = 源 ${srcNames.length} 张 ＋ 自带 ${dstNames.length - srcNames.length} 张（${dstNames.filter((n) => !srcNames.includes(n)).join(",") || "无"} ✓ 都被 README 引用 ✓）`);
const lost = srcNames.filter((n) => !dstNames.includes(n));
check(lost.length === 0, "源里的展示图**都**得在包里（**同步漏了 ⇒ 静态站裂图 ✓**）",
  lost.length ? `缺 ${lost.join(",")}` : `${srcNames.length} 张都在 ✓`);

// ─────────────────────────────────────────────────────────────────────────────
// ─────────────────────────────────────────────────────────────────────────────
console.log("");
console.log("②③ 行为（临时镜像里跑真同步，三个场景）：");
const T = trackTemp(mkdtempSync(join(tmpdir(), "pwa-showcase-")));
let verdict = 0;

const seedMediums = (dir) => {
  const target = join(dir, "assets", "mediums");
  const trunk = realpathSync(resolve("assets", "mediums"));
  const st = lstatSync(target, { throwIfNoEntry: false });
  if (st && st.isSymbolicLink()) {
    unlinkSync(target);
  } else {
    const real = existsSync(target) ? realpathSync(target)
                                    : realpathSync(resolve(target, "..")) + "/mediums";
    if (real === trunk) {
      console.error("  ⊘ 不可判：镜像里的 `assets/mediums` 解析到了**仓库真目录**（" + target + " ⇒ " + real + "）✗");
      console.error("     那是**判据自己把镜像搭错了**（链接不许出现在这一条路径上）**不是产品失败** ✓");
      process.exit(3);
    }
    rmSync(target, { recursive: true, force: true });
  }
  mkdirSync(target, { recursive: true });
  writeFileSync(join(target, "criterion-fake.wasm"),
    Buffer.from([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]));
};
const buildMirror = (mode) => {
  mkdirSync(join(T, "assets"), { recursive: true });
  for (const entry of readdirSync(resolve("assets"))) {
    if (entry === "showcase") continue;
    symlinkSync(resolve("assets", entry), join(T, "assets", entry));
  }
  if (mode !== "no-dir") {
    mkdirSync(join(T, "assets", "showcase"), { recursive: true });
    if (mode === "normal") {
      for (const n of srcNames) cpSync(join(resolve(SRC), n), join(T, "assets", "showcase", n));
    }
  }
  symlinkSync(resolve("crates"), join(T, "crates"));
  cpSync(resolve("web"), join(T, "web"), { recursive: true });
  seedMediums(T);
};
const runMirror = () => {
  const run = spawnSync("node", [resolve(SYNC), "--allow-missing-server"],
    { cwd: T, encoding: "utf8", timeout: 240_000 });
  return { code: run.status, err: run.error, out: (run.stdout || "") + (run.stderr || "") };
};
try {
  buildMirror("normal");
  let a = runMirror();
  check(!a.err && a.code === 0, "A：正常源 ⇒ 同步必须跑完",
    a.err ? String(a.err) : `退出码 ${a.code}`);
  const aNum = (a.out.match(/本次同步作品展示图 (\d+) 张/) || [])[1];
  check(aNum !== undefined && Number(aNum) === srcNames.length,
    "A：报的数必须**等于源里的张数**（**不是目的地数 ✓**）",
    `实测 ${aNum ?? "没有那一句"}｜源 ${srcNames.length}`);
  const selfOwned = dstNames.filter((n) => !srcNames.includes(n));
  check(selfOwned.every((n) => existsSync(join(T, "web", "showcase", n))),
    "A：**仓库自带那张必须还在**（**⇒ 谁把这段改成「先清空」就会红 ✓**）",
    selfOwned.join(",") || "无自带文件");

  rmSync(T, { recursive: true, force: true }); mkdirSync(T, { recursive: true });
  buildMirror("empty-src");
  let b = runMirror();
  const bTail = b.out.split("\n").filter((x) => x.trim()).slice(-2).join(" / ").slice(0, 200);
  check(!b.err && b.code === 0, "B：空源 ⇒ 同步**仍要跑完**（**打戳那步不许被跳过 ✓**）",
    b.err ? String(b.err) : `退出码 ${b.code}｜${bTail}`);
  const bNum = (b.out.match(/本次同步作品展示图 (\d+) 张/) || [])[1];
  check(bNum === "0",
    "B：空源时必须**如实报 0**（**原来报目的地数 ⇒ 空源也说「3 张 ✓」✗ 外部 §71 ✓**）",
    `实测「${bNum ?? "没有那一句"}」`);
  check(b.out.includes("WARN"), "B：必须**留下信号**（**不许静默 ✓ 内核 5 ✓**）",
    (b.out.match(/WARN[^\n]*/) || ["无"])[0].slice(0, 60));
  check(existsSync(join(T, "web", "showcase")) &&
    selfOwned.every((n) => existsSync(join(T, "web", "showcase", n))),
    "B：空源**不许**把包里的图一起清掉（**那张 README 在用 ✓**）",
    existsSync(join(T, "web", "showcase")) ? readdirSync(join(T, "web", "showcase")).join(",") : "目录没了 ✗");

  rmSync(T, { recursive: true, force: true }); mkdirSync(T, { recursive: true });
  buildMirror("no-dir");
  let c = runMirror();
  const cTail = c.out.split("\n").filter((x) => x.trim()).slice(-2).join(" / ").slice(0, 200);
  check(!c.err && c.code === 0, "C：源目录缺失 ⇒ 必须 `WARN` 后**跑完**（**原来靠 existsSync 守卫 ✓**）",
    c.err ? String(c.err) : `退出码 ${c.code}｜${cTail}`);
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
  console.log(`  结论：✓ 展示图目录是「追加 ＋ 身份核对」，计数取自源，空源与缺目录都跑得完（通过 ${okCount} 条）`);
}
process.exit(verdict);
