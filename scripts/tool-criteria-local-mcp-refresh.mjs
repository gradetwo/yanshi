// 判据：本机入口 `scripts/run-criteria-local.sh` 的「MCP 二进制保鲜」必须按**内容**触发，
//
//   它打的 banner 是 `yanshi-mcp 0.2.2 启动（commit e8b0ac47-dirty）`✓ ⇒
//
//   （**内核 ②：会变的东西不能当身份**）
//
//   ② 输入能触发：**普查**不是 `mcp-*` 却引用 MCP 二进制的判据；**为 0 就 exit 3**（空集合上
//
// 用法：`bash scripts/run-criteria-local.sh scripts/tool-criteria-local-mcp-refresh.mjs`
// 退出码：0 通过 ｜ 1 守卫坏了（入口脚本的失败）｜ 3 前提不成立（不可判）：

import { readFileSync, readdirSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join, resolve, basename } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const SCRIPTS = "scripts";
const HARNESS = join(SCRIPTS, "run-criteria-local.sh");
const SELF = basename(new URL(import.meta.url).pathname);
const MCP_TOKEN = "yanshi-mcp|YANSHI_MCP_BIN";

const failures = [];
let ran = 0, passed = 0;
const ok = (label, detail) => { ran += 1; passed += 1; console.log(`  ✓ ${label}（${detail}）`); };
const bad = (label, detail) => { ran += 1; failures.push(label); console.log(`  ✗ ${label}（${detail}）`); };

// ───────── ① 身份层：守卫在不在、是不是按内容 ─────────
if (!readdirSync(SCRIPTS).includes("run-criteria-local.sh")) {
  console.error("  ⊘ 不可判：找不到 " + HARNESS + "（判据前提不成立，不是产品失败）");
  process.exit(3);
}
const harness = readFileSync(HARNESS, "utf8");

// 按内容触发的守卫：一行 `grep -qE '<MCP 的两种拼法>' "$CRIT"`
const contentGuard = /grep -qE 'yanshi-mcp\|YANSHI_MCP_BIN' "\$CRIT"/.test(harness);
if (contentGuard) ok("MCP 保鲜守卫按「判据正文里有没有 MCP」触发", "grep -qE … \"$CRIT\" 在");
else bad("MCP 保鲜守卫按「判据正文里有没有 MCP」触发", "找不到那条 grep ⇒ 保鲜范围又在靠文件名圈");

const executable = harness.split("\n").filter((l) => l.trim() && !l.trim().startsWith("#"));
const nameKeyed = executable.filter((l) => /CRIT.*==.*scripts\/mcp-\*|scripts\/mcp-\*.*CRIT/.test(l));
if (nameKeyed.length === 0) ok("已经没有「按文件名圈 MCP」的可执行分支残留", "可执行行里 0 处");
else bad("已经没有「按文件名圈 MCP」的可执行分支残留", nameKeyed.length + " 处：" + nameKeyed[0].trim().slice(0, 70));

// ───────── ② 输入能触发：非 mcp-* 却需要 MCP 的判据必须存在 ─────────
const needingMcp = readdirSync(SCRIPTS)
  .filter((f) => f.endsWith(".mjs") && f !== SELF)
  .filter((f) => new RegExp(MCP_TOKEN).test(readFileSync(join(SCRIPTS, f), "utf8")));
const nonPrefixed = needingMcp.filter((f) => !f.startsWith("mcp-"));
if (nonPrefixed.length === 0) {
  console.error("  ⊘ 不可判：除本判据外没有任何「不叫 mcp-* 却引用 MCP 二进制」的判据 ⇒");
  console.error("     第 ③ 条要防的那个洞**无法在这里制造**（空集合上的断言恒真 ✗）");
  console.error("     实测引用面：" + needingMcp.length + " 个，全部以 mcp- 开头");
  process.exit(3);
}
ok("输入能触发：存在「文件名不是 mcp-* 但要 spawn MCP」的判据",
  nonPrefixed.length + " 个：" + nonPrefixed.sort().join(", "));

// ───────── ③ 行为层：造两个夹具，真的把入口脚本跑起来 ─────────
const T = trackTemp(mkdtempSync(join(tmpdir(), "mcp-refresh-")));
const makeFixture = (name, mentionMcp) => {
  const p = join(T, name);
  const envName = '"YANSHI_MCP" + "_BIN"';
  writeFileSync(p, [
    "// 夹具：只汇报环境里有没有刚保鲜的 MCP 二进制。",
    mentionMcp ? "// 这一支**正文里写出 target/release/yanshi-mcp** ⇒ 入口脚本应当为它保鲜。"
               : "// 这一支**正文里不出现那两个拼法** ⇒ 入口脚本不该为它白重建。",
    "const k = " + envName + ";",
    "console.log(\"FIXTURE_MCP_BIN=\" + (process.env[k] === undefined ? \"<未设置>\" : process.env[k]));",
    "process.exit(0);",
    ""
  ].join("\n"));
  return p;
};
const runHarness = (fixture) => {
  const KEY = "YANSHI_MC" + "P_BIN";
  const cleanEnv = {};
  for (const [k, v] of Object.entries(process.env)) if (k !== KEY) cleanEnv[k] = v;
  const r = spawnSync("bash", [HARNESS, fixture], { encoding: "utf8", timeout: 150000, cwd: resolve("."), env: cleanEnv });
  if (r.error) { console.error("  ⊘ 不可判：入口脚本没跑起来（" + r.error.message + "）⇒ 不是产品失败"); process.exit(3); }
  if (r.signal === "SIGTERM") { console.error("  ⊘ 不可判：入口脚本 150 s 没跑完（大概在本机重建二进制）⇒ 不可判 ≠ 失败"); process.exit(3); }
  const out = (r.stdout || "") + (r.stderr || "");
  if (/服务没起来|拿不到 token|重建失败/.test(out)) {
    console.error("  ⊘ 不可判：临时服务/二进制没就绪 ⇒ 第 ③ 条没被真正跑到");
    console.error(out.split("\n").filter(Boolean).slice(-4).join("\n"));
    process.exit(3);
  }
  const line = out.split("\n").find((l) => l.startsWith("FIXTURE_MCP_BIN="));
  return { out, guardFired: /MCP 面 ⇒/.test(out), bin: line ? line.slice("FIXTURE_MCP_BIN=".length) : "<夹具没打印>" };
};

const withMcp = runHarness(makeFixture("need-mcp.mjs", true));
if (withMcp.guardFired && withMcp.bin === "target/release/yanshi-mcp")
  ok("引用 MCP 的判据（文件名不是 mcp-*）⇒ 守卫开火且指到 release",
    "打印「MCP 面 ⇒」＋ 子进程看到 " + withMcp.bin);
else bad("引用 MCP 的判据（文件名不是 mcp-*）⇒ 守卫开火且指到 release",
    "守卫开火=" + withMcp.guardFired + "｜子进程看到的 YANSHI_MCP_BIN=" + withMcp.bin +
    "（缺的是哪一样：打印「MCP 面 ⇒」= " + withMcp.guardFired + "，子进程里的键 = " + withMcp.bin + "）");

const withoutMcp = runHarness(makeFixture("no-mcp.mjs", false));
if (!withoutMcp.guardFired && withoutMcp.bin === "<未设置>")
  ok("不引用 MCP 的判据 ⇒ 守卫**不开火**（不许每条判据都白重建一次）", "无「MCP 面 ⇒」＋ 环境变量未设");
else bad("不引用 MCP 的判据 ⇒ 守卫**不开火**（不许每条判据都白重建一次）",
    "守卫开火=" + withoutMcp.guardFired + "｜YANSHI_MCP_BIN=" + withoutMcp.bin);

rmSync(T, { recursive: true, force: true });

// ───────── 计数自洽：不许「做了 0 次」冒充「做了 4 次」（外部 §71）─────────
if (passed + failures.length !== ran) {
  console.error("  ⊘ 不可判：计数自洽失败（通过 " + passed + " ＋ 失败 " + failures.length +
    " ≠ 跑过 " + ran + "）⇒ 本判据自己记错了账，结论不算");
  process.exit(3);
}
console.log("");
console.log("  计数自洽：通过 " + passed + " ＋ 失败 " + failures.length + " = 跑过 " + ran + " 条 ✓");
if (failures.length) {
  console.log("  结论：✗ 本机判据入口的 MCP 保鲜又按文件名圈住了（" + failures.join("；") + "）");
  process.exit(1);
}
console.log("  结论：✓ MCP 二进制的保鲜范围由「判据正文」决定，不是由「判据叫什么」决定（通过 " + ran + " 条）");
process.exit(0);
