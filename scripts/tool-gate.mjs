#!/usr/bin/env node
//
//       ⇒ **★ 本工具 ✗**：**把失败分成**已知红（**记录 ✓）与**新红（**致命 ✓）** ★
//
//   **∴ 3** ⇒ **工具自己坏了**（**∴ 与产品失败区分 ✓ —— 仓库纪律 ✓）
//
//   `node scripts/tool-gate.mjs --update-known` # 把当前全部失败写进白名单
import { execSync } from "node:child_process";
import { readFileSync, writeFileSync, existsSync, readdirSync } from "node:fs";

const KNOWN = "scripts/known-reds.txt";
const args = process.argv.slice(2);
const quick = args.includes("--quick");
//
//
const scoped = args.includes("--scoped");
const update = args.includes("--update-known");

function run(cmd) {
  try {
    const out = execSync(cmd, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
    return { ok: true, out };
  } catch (e) {
    return { ok: false, out: `${e.stdout ?? ""}${e.stderr ?? ""}` };
  }
}

function failedTests(text) {
  const names = new Set();
  for (const m of text.matchAll(/test ([A-Za-z0-9_:]+) \.\.\. FAILED/g)) {
    names.add(m[1]);
  }
  return names;
}

const known = new Set(
  existsSync(KNOWN)
    ? readFileSync(KNOWN, "utf8")
        .split("\n")
        .map((l) => l.trim())
        .filter((l) => l && !l.startsWith("#"))
    : [],
);

function affectedPackages() {
  if (!scoped) return "";
  try {
    const fromGit = (cmd) => {
      try {
        return execSync(cmd, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] })
          .split("\n")
          .filter((l) => l.startsWith("crates/"));
      } catch {
        return [];
      }
    };
    const changed = [
      ...fromGit("git diff --name-only"),
      ...fromGit("git diff --cached --name-only"),
      ...fromGit("git diff --name-only HEAD~1 HEAD"),
    ];
    const names = new Set();
    for (const f of changed) {
      const m = f.match(/^crates\/([^/]+)\//);
      if (m) names.add(m[1]);
    }
    if (names.size === 0) return "";
    return [...names].map((n) => `-p ${n}`).join(" ");
  } catch {
    return "";
  }
}
const scope = affectedPackages();
function cratesWithGpuFeature() {
  const names = new Set();
  try {
    const dir = "crates";
    for (const entry of readdirSync(dir)) {
      const manifest = `${dir}/${entry}/Cargo.toml`;
      if (!existsSync(manifest)) continue;
      const text = readFileSync(manifest, "utf8");
      if (/^gpu\s*=/m.test(text)) names.add(entry);
    }
  } catch {
    /* 读不到 ⇒ 视为都没有 ⇒ 不加 flag ✓ */
  }
  return names;
}
const gpuCrates = cratesWithGpuFeature();
function scopeHasGpu() {
  if (!scope) return true;
  const picked = scope.split(/\s+/).filter((t) => t && t !== "-p");
  return picked.every((name) => gpuCrates.has(name));
}
const scopeWithGpuFlag = scope || "";
const gpuFlag = !scope || scopeHasGpu() ? " --features gpu" : "";
if (scoped) {
  console.log(scope ? `== --scoped：只跑 ${scope} ==` : "== --scoped：没找到受影响的 crate ⇒ 跑全量 ==");
}

const steps = [
  [
    "scripts syntax",
    "for f in scripts/*.mjs; do node --check \"$f\" || exit 1; done",
  ],
  ["fmt", "cargo fmt --all -- --check"],
  [
    "clippy",
    scope
      ? `cargo clippy ${scopeWithGpuFlag} --all-targets${gpuFlag} -- -D warnings`
      : "cargo clippy --workspace --all-targets --features gpu -- -D warnings",
  ],
  ["test (plain)", scope ? `cargo test ${scope}` : "cargo test --workspace"],
];
if (!quick)
  steps.push([
    "test (gpu)",
    scope ? `cargo test ${scope} --features gpu` : "cargo test --workspace --features gpu",
  ]);
if (quick)
  console.warn(
    "  ⚠️ --quick：**跳过了 `test (gpu)`** ⇒ 只有 `--features gpu` 才编译的判据（量化／合成／哨兵）本次**没有验**",
  );

const allFailed = new Set();
let hardFail = [];

for (const [label, cmd] of steps) {
  const r = run(cmd);
  if (r.ok) {
    console.log(`  ✓ ${label}`);
    continue;
  }
  const fails = failedTests(r.out);
  if (fails.size === 0) {
    hardFail.push(label);
    console.log(`  ★ ${label} 失败（**且拿不到测试名 ⇒ 视为硬失败 ✓）`);
  } else {
    for (const f of fails) allFailed.add(f);
    console.log(`  ⚠ ${label}：${fails.size} 个失败`);
  }
}

if (update) {
  const header = readFileSync(KNOWN, "utf8")
    .split("\n")
    .filter((l) => l.startsWith("#"))
    .join("\n");
  const body = [...allFailed].sort().join("\n");
  writeFileSync(KNOWN, `${header}\n${body}\n`, "utf8");
  console.log(`  ✓ 已把 ${allFailed.size} 个失败写入 ${KNOWN}`);
  process.exit(0);
}

const knownHit = [...allFailed].filter((f) => known.has(f)).sort();
const newRed = [...allFailed].filter((f) => !known.has(f)).sort();

if (knownHit.length) {
  console.log(`  ── 已知红（**不致命，但**记录在案** ✓）${knownHit.length} 个：`);
  for (const f of knownHit) console.log(`      · ${f}`);
}
if (newRed.length) {
  console.log(`  ★★ 新红 ${newRed.length} 个（**致命 ✓）：`);
  for (const f of newRed) console.log(`      ✗ ${f}`);
}
if (hardFail.length) {
  console.log(`  ★★ 硬失败：${hardFail.join("｜")}`);
}

if (newRed.length || hardFail.length) {
  console.log("  ⇒ 判定：★ 失败（有新红或硬失败）");
  process.exit(1);
}
console.log(`  ⇒ 判定：✓ 通过（新红 0｜已知红 ${knownHit.length}）`);
process.exit(0);
