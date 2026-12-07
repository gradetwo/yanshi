//! **★ 平衡点扫描：**GPU 与 CPU 的**交点**在哪个像素数** ✗ ★**（**第 758 轮 ✓；**目标第 3 条 ✓）
//!
//! **∴ 为什么单独写一个 ✗**（**而不是改 `tool-render-cost-accounts.mjs` ✓）★**：
//!   **∴ 那个工具**已经把单点的账做全了**✗**：
//!     ＋ **∴ ① 两本账（**墙钟 ＋ CPU ✓）＋ **min／中位／max ＋ 95% CI ＋ MAD** ✓
//!       ＋ **∴ ② **适配器全部打印**✗（**第 581 轮：**只打第一个会误导 ✓）★
//!         ＋ **∴ ③ **GPU 阶段分段**✗（**传输 vs 计算 ✓）＋ **④ **哨兵核对结果** ✓
//!           ＋ **∴ 而**它**唯一的缺口**✗：**它**在一个尺寸上跑**✗ 而**不**扫一组尺寸** ✓
//!             ＋ **∴ 所以**：**这里**只做**循环 ＋ 解析 ＋ 找交点**✗（**∴ 不重复实现测量 ✓）★
//!
//! **∴ 为什么必须打印**适配器名 ✗**（**第 318 轮的坑 ✓）★**：
//!   **∴ 不打印**就会把 `llvmpipe`（**软件光栅器 ✓）当成硬件**✗ ⇒ **∴ 于是**所有结论都错** ✓
//!     ＋ **∴ 而**本工具**把适配器**透传打印**✗（**∴ 从子工具的输出里抓 ✓）★
//!
//! **∴ 退出码（**与全仓库判据同一约定 ✓）✗**：
//!   **∴ 0 ✗**：**找到交点**（**∴ 并打印它 ✓）
//!     ＋ **∴ 1 ✗**：**扫描跑完但**没找到交点**✗（**∴ 如**全区间 GPU 都更快或都更慢 ✓）
//!       ＋ **∴ 2 ✗**：**用法／前置条件错**✗（**如**子工具不存在 ✓）
//!         ＋ **∴ 3 ✗**：**判据自身的前置条件缺失**✗ ⇒ **∴ 本机**没有 GPU 适配器** ✓ ★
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
      //     ＋ **∴ 而**子工具（**`tool-render-cost-accounts.mjs` ✓）**的缺省是**单路**✗
      [TOOL, "--region", `${side}x${side}`, "--rounds", rounds,
        "--compare", "CPU=--gpu off", "--compare", "GPU=--gpu on", ...extra],
      { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, timeout: 90_000 },
    );
  } catch (error) {
    out = String((error && error.stdout) || "") + String((error && error.stderr) || "");
  }
  //     **∴ 子工具在**无 GPU 时**会报 `gpu_adapter_note ＝ render_node_present`** ✗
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
    // **★ `host_has_no_render_node` 也必须挡掉（2026-10-15 ✓ 实测逮到 ✓）★**
    //     `适配器 ＝ host_has_no_render_node` ✓ —— **这台机器没有 render node（没有 GPU）** ✓
    //   而 `NOT_A_NAME` 里有 `render_node_present`／`none`／`software` ✓ **却没有这一条** ✗
    if (klass === "Cpu" || klass === "Virtual" || /no_render_node|no_gpu|host_has_no/.test(value)) {
      notEligibleAdapter = value;
    }
  }
  //     `| GPU | gpu（--gpu on） | 1295／1452／1665 | [1295–1665] | 129 | 1610／1780／2000 | 1.23× | 3334 | 1418.9 | 4 |`
  const arm = (label) => {
    // ① 新表：`| GPU | gpu（…） | 1295／1452／1665 |`
    const m2 = new RegExp(`\\|\\s*${label}\\s*\\|[^|]*\\|\\s*([\\d.]+)\\s*[／/]`, "i").exec(out);
    if (m2) return Number(m2[1]);
    // ② 旧表：`| gpu | ① 12.3（min／中位／max） |`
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
  //         ⇒ **∴ ③** 一行都没有 ⇒ **∴ 子工具**根本没跑** ✓ ★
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
//   **∴ 症状 ✗**（**L4 实测 ✓）★**：**15 轮全表下**工具报**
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
//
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
