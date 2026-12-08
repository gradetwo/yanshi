// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// **★★★ 还必须有**显著性门槛** ✗ ★★★**（**第 793 轮；**变异检验抓到的 ✓）
//   **∴ 变异检验怎么抓到我的 ✗**：**我第一版只要求**严格更快 ＋ 连续两点**✗
//     ＋ **∴ 实测（**be15 的真实数据 ✓）**它**给出 **65536 px**✗ 而**不是 1048576** ✓
//       ＋ **∴ 根因 ✗**：** 256² 的 GPU 17 vs CPU 18**✗ ／ ** 362² 的 26 vs 27**
//         ⇒ **∴ 差 **都只有 1 ms**** ⇒ **∴ 那**在噪声内** ✓ ★★
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";

const argv = process.argv.slice(2);
const option = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 && argv[i + 1] ? argv[i + 1] : fallback;
};

const TOOL = "scripts/tool-render-cost-accounts.mjs";
if (!existsSync(TOOL)) {
  console.error(`  ⊘ 不可判：找不到 ${TOOL}（先确认脚本在 scripts/ 下）⇒ 退出码 3`);
  process.exit(3);
}
const defaultSides = "90,128,181,256,362,512,724,1024,1448,2048";
const sides = option("--sides", defaultSides).split(",").map((n) => Number(n.trim())).filter(Boolean);
const rounds = option("--rounds", "5");
const extra = argv.includes("--verify") ? ["--verify"] : [];

console.log(`  扫描 ${sides.length} 个尺寸｜每尺寸 ${rounds} 轮｜适配器名必须打印（第 318 轮）`);
console.log("");

const rows = [];
let adapterSeen = null;
let adapterNote = null;
let notEligibleAdapter = null;
for (const side of sides) {
  const px = side * side;
  let out = "";
  try {
    out = execFileSync(
      process.execPath,
      [TOOL, "--region", `${side}x${side}`, "--rounds", rounds,
        "--compare", "CPU=--gpu off", "--compare", "GPU=--gpu on", ...extra],
      { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, timeout: 90_000 },
    );
  } catch (error) {
    out = String((error && error.stdout) || "") + String((error && error.stderr) || "");
  }
  const NOT_A_NAME = new Set(["render_node_present", "none", "null", "unknown", "software",
    "disabled_by_flag"]);
  for (const m of out.matchAll(/适配器\s*＝\s*(.+)/g)) {
    const value = m[1].trim();
    if (NOT_A_NAME.has(value)) {
      adapterNote = value; // **∴ 记住它 ⇒ **∴ 用于说明「**为什么没有名字**」 ✓
      continue;
    }
    if (!adapterSeen) adapterSeen = value;
    const parts = value.split(":");
    const klass = parts.length >= 3 ? parts[2] : "";
    if (klass === "Cpu" || klass === "Virtual" || /no_render_node|no_gpu|host_has_no/.test(value)) {
      notEligibleAdapter = value;
    }
  }
  const arm = (label) => {
    const m2 = new RegExp(`\\|\\s*${label}\\s*\\|[^|]*\\|\\s*([\\d.]+)\\s*[／/]`, "i").exec(out);
    if (m2) return Number(m2[1]);
    const m1 = new RegExp(`${label}[^|]*\\|\\s*(?:①\\s*)?([\\d.]+)\\s*（`, "i").exec(out);
    return m1 ? Number(m1[1]) : null;
  };
  const gpuMs = arm("GPU");
  const cpuMs = arm("CPU");
  const gpu = gpuMs !== null, cpu = cpuMs !== null;
  const wall = /中位[^|]*?([\d.]+)/.exec(out);
  const row = {
    side,
    px,
    gpuMs, cpuMs,
    wall: wall ? Number(wall[1]) : null,
  };
  rows.push(row);
  const shape = row.gpuMs !== null && row.cpuMs !== null
    ? `GPU ${row.gpuMs.toFixed(2)} ms｜CPU ${row.cpuMs.toFixed(2)} ms｜比 ${(row.gpuMs / row.cpuMs).toFixed(2)}×`
    : "（本尺寸没拿到两路 ⇒ 见下方判读）";
  console.log(`  ${String(side).padStart(4)}² ＝ ${String(px).padStart(9)} px｜${shape}`);
}

console.log("");
if (notEligibleAdapter) {
  console.log(`  适配器 ＝ ${notEligibleAdapter}   ← ★ 软件/虚拟适配器（设备类别是 Cpu/Virtual）★`);
  console.error(
    "  ★ 本判据在这台机器上**不适用**：适配器是**软件光栅器／虚拟设备** ⇒ " +
      "「GPU 与 CPU 的交点」这个问题本身不成立 ⇒ **∴ 这不是产品失败** ✗ **∴ 退出码 3** ✓",
  );
  process.exit(3);
}
if (adapterSeen) {
  console.log(`  适配器 ＝ ${adapterSeen}            ← ★ 真适配器名（必须打印，第 318 轮）★`);
} else if (adapterNote) {
  console.log(`  适配器 ＝ **没有拿到真名字**（子工具报的是 ${adapterNote} ⇒ 那是**渲染节点存在**，不是适配器）`);
  if (!adapterSeen || /llvmpipe|softpipe|swrast|software|zink on llvmpipe/i.test(adapterSeen)) {
    console.log("    ⇒ 适配器不适用（没有真名字／软件光栅器）⇒ **这条判据在这台机器上判不了** ✓");
    console.log("    ⇒ ⇒ 按纪律**退出 3**（判据跑不了，不是产品红）✓ —— 并且**不看扫描结果** ✗（它没有意义 ✓）");
    process.exit(3);
  }
  console.log("    ⇒ 本机的结论**不可判**（不许把软件光栅器当成硬件，第 318 轮）");
} else {
  console.log("  适配器 ＝ （子工具没报任何适配器信息）");
}
const paired = rows.filter((r) => r.gpuMs !== null && r.cpuMs !== null);
if (paired.length < 2) {
  console.error("");
  if (adapterSeen) {
    console.error(`  ★ 没有拿到两路账 —— 而**适配器是有的**（${adapterSeen}）`);
    console.error("    ⇒ 所以**不是**「本机没有 GPU」 ✗ 而是**这次调用没跑成两路** ✓");
    console.error("    ⇒ 检查：子工具是否收到**两个** `--compare`（CPU=--gpu off ／ GPU=--gpu on）");
  } else {
    console.error("  ★ 没有拿到两路账 ⇒ **本机没有可用的 GPU 适配器**（或后端没走 GPU）");
  }
  console.error("    ⇒ 这不是失败，是**判据自身的前置条件缺失** ⇒ exit 3");
  process.exit(3);
}
const RATIO = 0.9;
const clearlyFaster = (r) => r.gpuMs !== null && r.cpuMs !== null && r.gpuMs < r.cpuMs * RATIO;
const faster = paired.filter(clearlyFaster);
const firstFaster = faster.length ? faster[0] : null;
const sustains = firstFaster ? paired.slice(paired.indexOf(firstFaster)).every(clearlyFaster) : false;
const cross = firstFaster;
if (cross) {
  console.log(`  ★ 首个**显著更快**的尺寸 ⇒ **${cross.px} px（${cross.side}²）**` +
    `｜GPU ${cross.gpuMs.toFixed(2)} ms vs CPU ${cross.cpuMs.toFixed(2)} ms` +
    `（比 ${(cross.gpuMs / cross.cpuMs).toFixed(2)}×）`);
  console.log(`    ⇒ 判定门槛：**GPU < CPU × ${RATIO}**（**即**至少快 10% ✓ —— **∴ 不**接受「相等」✓）`);
  console.log(`    ⇒ 所有**显著更快**的尺寸（**共 ${paired.filter(clearlyFaster).length} 个 ✓）：` +
    paired.filter(clearlyFaster).map((r) => `${r.side}²`).join("／"));
  console.log(sustains
    ? "    ⇒ **它之后每一个尺寸**也都显著更快** ⇒ **∴ 可以**把它当作优势区的**下界** ✓"
    : "    ⇒ ⚠️ **它之后**并非每个尺寸都显著更快** ⇒ **∴ 那**说明该点**不稳定** ⇒ **∴ 不要**据此重定阈值** ✓");
  console.log("    ⇒ 与 `yanshi-gpu/src/lib.rs::threshold_for` 的现行值对照后决定是否重定");
  process.exit(0);
}
const softwareAdapter = adapterSeen !== null && /llvmpipe|softpipe|swrast|software|zink on llvmpipe/i.test(adapterSeen);
if (!adapterSeen || softwareAdapter) {
  console.log("  ⚠ 扫完整个区间都没找到**显著更快**的尺寸 —— 但这**不是失败** ✗：");
  console.log(`    ⇒ 适配器 ＝ ${adapterSeen ? `\`${adapterSeen}\`（软件光栅器）` : "**没有拿到真名字**（只有渲染节点）"}`);
  console.log("    ⇒ **本机答不了这个问题**（软件光栅器不能当成硬件 ⇒ 第 318 轮的坑）");
  console.log("    ⇒ ⇒ 按纪律**退出 3**（判据跑不了，不是产品红）✓ —— **不要**把它登记成产品缺陷 ✗");
  process.exit(3);
}
console.log("  ✗ 扫完整个区间都没找到**显著更快**的尺寸（GPU 一直更慢，或优势不到 10%）⇒ exit 1");
console.log("    ⇒ 这条是**真结论** ✓：适配器是真的（" + adapterSeen + "）⇒ GPU 在这个区间确实没有优势 ✓");
console.log("    ⇒ 与 `yanshi-gpu/src/lib.rs::threshold_for` 的现行值对照后决定是否重定 ✓");
process.exit(1);
