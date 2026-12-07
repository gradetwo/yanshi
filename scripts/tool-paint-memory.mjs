#!/usr/bin/env node
//
//
//
// 用法：node scripts/tool-paint-memory.mjs [笔数]
//   PAINT_STROKES=200        画多少笔（缺省 200）
installUncaughtGuard();
import { installUncaughtGuard, sleep } from "./lib/criteria-harness.mjs";
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

import { existsSync } from "node:fs";
const DEBUG_BIN = "target/debug/yanshi-serve";
const RELEASE_BIN = "target/release/yanshi-serve";
const BIN =
  process.env.YANSHI_SERVE_BIN ||
  (existsSync(RELEASE_BIN) ? RELEASE_BIN : DEBUG_BIN);
const BIN_IS_DEBUG = !process.env.YANSHI_SERVE_BIN && BIN === DEBUG_BIN;
const __rawStrokes = Number(process.argv[2] || process.env.PAINT_STROKES);
const __doc = Number(process.env.PAINT_DOC || 512);
const DOC_SIZE = Number.isFinite(__doc) && __doc >= 64 ? Math.floor(__doc) : 512;
const __brush = Number(process.env.PAINT_BRUSH || 24);
const BRUSH_SIZE = Number.isFinite(__brush) && __brush >= 1 ? Math.floor(__brush) : 24;
const STROKES = Number.isFinite(__rawStrokes) && __rawStrokes > 0 ? Math.floor(__rawStrokes) : 30;
//
const pickPort = async (start) => {
  const net = await import("node:net");
  for (let port = start; port < start + 40; port += 1) {
    const free = await new Promise((resolve) => {
      const probe = net.createServer();
      probe.once("error", () => resolve(false));
      probe.once("listening", () => probe.close(() => resolve(true)));
      probe.listen(port, "127.0.0.1");
    });
    if (free) return port;
  }
  return start;
};
const PORT = Number(process.env.PAINT_PORT || (await pickPort(15600)));
const BASE = "http://127.0.0.1:" + PORT;
const RSS_GROWTH_BUDGET = process.env.PAINT_RSS_GROWTH_MB ? Number(process.env.PAINT_RSS_GROWTH_MB) : null;
const CPU_PER_STROKE_BUDGET = process.env.PAINT_CPU_MS_PER_STROKE ? Number(process.env.PAINT_CPU_MS_PER_STROKE) : null;
const ABSOLUTE_RSS_BUDGET_MB = 4 * 1024;

if (BIN_IS_DEBUG) {
  console.log("  ⊘ 不可判：本判据要求 **release** 二进制（debug 下「成本比」会被放大 ⇒ 测的不是同一个量）");
  console.log("     ⇒ 本机只有 target/debug/yanshi-serve ⇒ 本次没验（不能报绿）");
  console.log("     ⇒ 要真跑：cargo build --release -p yanshi-http --bin yanshi-serve（或设 YANSHI_SERVE_BIN）");
  process.exit(3);
}

const work = trackTemp(mkdtempSync(join(tmpdir(), "yanshi-paint-")));
// **子进程输出落盘** ✓（第 823 轮 ✓）：`YANSHI_RENDER_PROBE=1` 时服务端会打印**各阶段耗时** ✓
const CHILD_LOG = process.env.PAINT_CHILD_LOG || "/tmp/yanshi-paint-child.log";
const child = spawn(BIN, ["--bind", "127.0.0.1:" + PORT, "--root", work, "--doc", "boot",
  "--width", String(DOC_SIZE), "--height", String(DOC_SIZE), "--assets-dir", "assets"], { stdio: ["ignore", "pipe", "pipe"] });
process.on("exit", () => { try { child.kill(); } catch { /* 已退出 */ } });
const childLog = [];
const probeLines = [];
const keep = (chunk) => {
  for (const line of String(chunk).split("\n")) {
    const t = line.trim();
    if (!t) continue;
    childLog.push(t);
    if (t.includes("PROBE")) {
      probeLines.push(t);
      if (probeLines.length > 400) probeLines.shift();
    }
  }
  if (childLog.length > 40) childLog.splice(0, childLog.length - 40);
};
child.stdout.on("data", keep);
child.stderr.on("data", keep);

const sample = () => {
  const status = readFileSync("/proc/" + child.pid + "/status", "utf8");
  const rssKb = Number((status.match(/^VmRSS:\s+(\d+) kB/m) || [])[1] || 0);
  const stat = readFileSync("/proc/" + child.pid + "/stat", "utf8");
  const parts = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
  const ticks = Number(parts[11]) + Number(parts[12]);
  return { rssMb: rssKb / 1024, cpuSeconds: ticks / 100 };
};

let failed = false;
const fail = (message) => { failed = true; console.log("  ✗ " + message); };

try {
  for (let i = 0; i < 60; i += 1) {
    try { const r = await fetch(BASE + "/api/documents"); if (r.ok) break; } catch { /* 还没起来 */ }
    await sleep(250);
  }
  const token = await fetch(BASE + "/api/documents", { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: "boot", width: DOC_SIZE, height: DOC_SIZE }) }).then((r) => r.json()).then((v) => v.token);
  if (!token) throw new Error("拿不到 token ⇒ 判据无法运行（不是通过 ✗）");

  await fetch(BASE + "/api/tools?doc=boot&token=" + token, { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool: "create_layer", arguments: { layer_id: "L" } }) });

  const before = sample();
  const started = Date.now();
  let ok = 0;
  const perStroke = [];
  const failedReasons = [];
  const bboxArea = [];
  for (let i = 0; i < STROKES; i += 1) {
    const strokeStarted = process.hrtime.bigint();
    const step = Math.max(26, Math.floor(DOC_SIZE / 16));
    const x = 40 + (i % 16) * step;
    const y = 40 + Math.floor(i / 16) * step;
    const reply = await fetch(BASE + "/api/tools?doc=boot&token=" + token, { method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ tool: "brush_stroke", arguments: {
        layer_id: "L", object_id: "o_" + i, brush: "2B_pencil", size: BRUSH_SIZE,
        color: { r: 40, g: 90, b: 200, a: 255 },
        points: [[x, y, 0.4], [x + 40, y + 10, 0.8], [x + 80, y, 0.5]],
      } }) }).then((r) => r.json());
    if (reply && reply.ok) ok += 1;
    if (!(reply && reply.ok)) {
      const why = (reply && (reply.detail || reply.message)) || JSON.stringify(reply);
      failedReasons.push(`o_${i}: ${String(why).slice(0, 220)}`);
    }
    const bbox = (reply && reply.dirty_bbox) || null;
    bboxArea.push(bbox ? Math.round(bbox[2] * bbox[3]) : -1);
    perStroke.push(Number(process.hrtime.bigint() - strokeStarted) / 1e6);
  }
  console.log("  每笔墙钟耗时（ms ✓）：" + perStroke.map((v) => v.toFixed(0)).join(" "));
  if (perStroke.length >= 4) {
    const head = perStroke.slice(0, Math.ceil(perStroke.length / 3)).reduce((a, b) => a + b, 0) / Math.ceil(perStroke.length / 3);
    const tail = perStroke.slice(-Math.ceil(perStroke.length / 3)).reduce((a, b) => a + b, 0) / Math.ceil(perStroke.length / 3);
    console.log("  每笔 dirty_bbox 面积（px2 ✓）：" + bboxArea.join(" "));
  console.log("  前 1/3 平均 " + head.toFixed(0) + " ms ⇒ 后 1/3 平均 " + tail.toFixed(0) + " ms" +
      "｜比值 " + (tail / Math.max(1, head)).toFixed(2) + "×（**>1.5 ⇒ 随对象数累积** ✗）");
  }
  const wallSeconds = (Date.now() - started) / 1000;
  await sleep(500); // 让异步的缩略图/缓存落定 ✓
  const after = sample();

  const rssGrowth = after.rssMb - before.rssMb;
  const cpuSeconds = after.cpuSeconds - before.cpuSeconds;
  const cpuPerStroke = (cpuSeconds * 1000) / Math.max(1, ok);

  // render_region 只渲染 ✓；brush_stroke 是全链 ✓。
  const timeIt = async (label, fn, rounds) => {
    const t0 = process.hrtime.bigint();
    for (let i = 0; i < rounds; i += 1) await fn(i);
    const ms = Number(process.hrtime.bigint() - t0) / 1e6 / rounds;
    console.log("    " + label.padEnd(32) + ms.toFixed(2) + " ms/次（" + rounds + " 次 ✓）");
    return ms;
  };
  console.log("  各调用的**单次耗时**（同机、同文档 ✓）：");
  await timeIt("get_document（无关渲染 ⇒ 基线）", () => fetch(BASE + "/api/tools?doc=boot&token=" + token, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool: "get_document", arguments: {} }) }).then((r) => r.json()), 10);
  await timeIt("render_region（只渲染 ✓）", () => fetch(BASE + "/api/tools?doc=boot&token=" + token, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool: "render_region", arguments: { x: 0, y: 0, w: 512, h: 512 } }) }).then((r) => r.json()), 3);
  await timeIt("brush_stroke（全链 ✓）", (i) => fetch(BASE + "/api/tools?doc=boot&token=" + token, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool: "brush_stroke", arguments: {
      layer_id: "L", object_id: "t_" + i, brush: "2B_pencil", size: BRUSH_SIZE,
      color: { r: 40, g: 90, b: 200, a: 255 },
      points: [[300 + i, 300, 0.4], [340 + i, 310, 0.8], [380 + i, 300, 0.5]] } }) }).then((r) => r.json()), 5);
  console.log("  画笔数：" + STROKES + "（成功 " + ok + "）｜文档 " + DOC_SIZE + "×" + DOC_SIZE + "｜笔刷 size " + BRUSH_SIZE + "｜每笔 3 个点");
  if (failedReasons.length) {
    console.log(`  ⚠️ 有 ${STROKES - ok} 笔**没成功**（**∴ 它们的墙钟不是"笔触成本"✓）★`);
    for (const r of failedReasons.slice(0, 3)) console.log("     ✗ " + r);
  }
  console.log("  服务端 RSS：" + before.rssMb.toFixed(1) + " MB ⇒ " + after.rssMb.toFixed(1) + " MB" +
    "（增量 " + rssGrowth.toFixed(1) + " MB）");
  console.log("  服务端 CPU：" + cpuSeconds.toFixed(2) + " s（每笔 " + cpuPerStroke.toFixed(1) + " ms）" +
    "｜墙钟 " + wallSeconds.toFixed(2) + " s");
  console.log("  ⇒ 覆盖率：服务端 RSS ✓、服务端 CPU 时间 ✓；**浏览器侧内存/CPU 不在本判据内** ✗（见说明 ✓）");

  //         ⇒ **∴ 若**里面有 `stamp:*`／`primitive:Stroke`**✗ ⇒ **∴ 那**就是笔触的分子** ✓ ★★
  if (probeLines.length) {
    const region = probeLines.filter((l) => l.includes("区域="));
    const show = process.env.PAINT_SHOW_PROBE === "1" ? probeLines.slice(-40) : region.slice(-3);
    console.log(
      `  ★ 服务端探针：共 ${probeLines.length} 行（**区域级 ${region.length} 行 ✓）` +
        `｜下面 ${show.length} 行${process.env.PAINT_SHOW_PROBE === "1" ? "" : "（**要全看 ⇒ PAINT_SHOW_PROBE=1 ✓）"}★`,
    );
    for (const l of show) console.log("     ｜" + l.slice(0, 240));
  } else {
    console.log("  ⓘ 没有探针行 ⇒ **∴ 要设** `YANSHI_RENDER_PROBE=1`**✗ 否则服务端不打印** ✓");
  }

  if (after.rssMb > ABSOLUTE_RSS_BUDGET_MB) {
    fail("绝对 RSS " + after.rssMb.toFixed(0) + " MB 超过设计 14.10 的 " + ABSOLUTE_RSS_BUDGET_MB + " MB（4K/10 图层）");
  }
  if (RSS_GROWTH_BUDGET !== null && rssGrowth > RSS_GROWTH_BUDGET) {
    fail("绘画过程中 RSS 增量 " + rssGrowth.toFixed(1) + " MB 超过预算 " + RSS_GROWTH_BUDGET + " MB");
  }
  if (CPU_PER_STROKE_BUDGET !== null && cpuPerStroke > CPU_PER_STROKE_BUDGET) {
    fail("每笔 CPU " + cpuPerStroke.toFixed(1) + " ms 超过预算 " + CPU_PER_STROKE_BUDGET + " ms");
  }
  //
  if (perStroke.length >= 6) {
    const third = Math.ceil(perStroke.length / 3);
    const mean = (xs) => xs.reduce((a, b) => a + b, 0) / Math.max(1, xs.length);
    const median = (xs) => {
      const s = [...xs].sort((a, b) => a - b);
      const m = Math.floor(s.length / 2);
      return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
    };
    const headSeries = perStroke.slice(0, third);
    const tailSeries = perStroke.slice(-third);
    const meanRatio = mean(tailSeries) / Math.max(0.001, mean(headSeries));
    const ratio = median(tailSeries) / Math.max(0.001, median(headSeries));
    const overall = median(perStroke);
    const spikes = perStroke.filter((v) => v > overall * 5).length;
    console.log(
      "  均值比（**只作参考 ✗**）" + meanRatio.toFixed(2) + "×｜★中位比（**判据看这个 ✓**）" +
        ratio.toFixed(2) + "×★｜尖峰（**>5× 全体中位 " + overall.toFixed(1) + " ms**）" + spikes + " 个",
    );
    const budget = Number(process.env.PAINT_SLOPE_RATIO || 1.2);
    if (ratio > budget) {
      fail("成本比（**中位**）" + ratio.toFixed(2) + "× 超过 " + budget + "×（后 1/3 比前 1/3 慢 ⇒ 成本随对象数累积 ✗）");
    } else {
      console.log("  ✓ 成本比（**中位**）" + ratio.toFixed(2) + "× ≤ " + budget + "×（未随对象数累积 ✓）");
    }
  } else {
    console.log("  ⓘ 笔数 < 6 ⇒ 成本比不判 ✓（样本太少会失真 ✓）");
  }
  if (RSS_GROWTH_BUDGET === null || CPU_PER_STROKE_BUDGET === null) {
    console.log("  ⓘ 增量预算**尚未设定** ✓（`PAINT_RSS_GROWTH_MB` / `PAINT_CPU_MS_PER_STROKE`）——" +
      "**先测出来再定** ✓，而不是凭空写一个数 ✓（本轮就是这次测量 ✓）。");
  } else {
    console.log("  ✓ RSS 增量与每笔 CPU 都在预算内");
  }
} catch (error) {
  console.error("❌ 判据无法运行（不是通过 ✗）：" + String((error && error.message) || error));
  if (childLog.length) {
    console.error("   服务端最后 " + childLog.length + " 行输出：");
    for (const line of childLog) console.error("     ｜" + line.slice(0, 150));
  }
  failed = true;
} finally {
  try { writeFileSync(CHILD_LOG, childLog.join("\n") + "\n"); } catch { /* 忽略 */ }
  console.log("  服务端输出：" + CHILD_LOG + "（" + childLog.length + " 行 ✓）");
  try { child.kill("SIGTERM"); } catch { /* 已退出 */ }
  try { rmSync(work, { recursive: true, force: true }); } catch { /* 忽略 */ }
}
process.exit(failed ? 1 : 0);
