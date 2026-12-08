#!/usr/bin/env node

import { readFileSync, existsSync } from "node:fs";
import { basename } from "node:path";

const argv = process.argv.slice(2);
const files = [];
const labels = [];
for (let i = 0; i < argv.length; i += 1) {
  const a = argv[i];
  if (a === "--label") {
    const spec = argv[i + 1] || "";
    const eq = spec.indexOf("=");
    if (eq < 0) {
      console.error(`  ✗ --label 的格式应当是 名字=路径（**收到 ${spec} ✓）`);
      process.exit(2);
    }
    labels.push(spec.slice(0, eq));
    files.push(spec.slice(eq + 1));
    i += 1;
    continue;
  }
  if (a.startsWith("--")) {
    console.error(`  ✗ 未知参数：${a}`);
    process.exit(2);
  }
  labels.push(basename(a));
  files.push(a);
}
if (files.length === 0) {
  console.error("  用法：node scripts/report-accounts.mjs [--label 名=路径] <日志…>");
  process.exit(2);
}

function parseOne(text) {
  const out = { adapter: null, wall: null, cpu: null, mad: null, ci: null, stages: null, delta: null, blobs: null, rounds: null };
  const ad = /适配器\s*＝\s*(adapter:[^\s]+)/.exec(text);
  if (ad) out.adapter = ad[1];
  const disabled = /适配器\s*＝\s*disabled_by_flag/.test(text);
  const row = /\|\s*GPU\s*\|\s*gpu[^|]*\|\s*([\d.]+)[／/]([\d.]+)[／/]([\d.]+)\s*\|\s*\[?([^|\]]*)\]?\s*\|\s*([\d.]+)\s*\|/.exec(text);
  if (row) {
    out.wall = { min: Number(row[1]), median: Number(row[2]), max: Number(row[3]), ci: row[4].trim(), mad: Number(row[5]) };
  }
  const cpuRow = /\|\s*GPU\s*\|[^|]*\|\s*[\d.]+[／/][\d.]+[／/][\d.]+\s*\|[^|]*\|\s*[\d.]+\s*\|\s*([\d.]+)[／/]([\d.]+)[／/]([\d.]+)/.exec(text);
  if (cpuRow) out.cpu = { min: Number(cpuRow[1]), median: Number(cpuRow[2]), max: Number(cpuRow[3]) };
  const st = /GPU：calls\s*＝\s*(\d+)｜upload\s*＝\s*(\d+)｜submit\s*＝\s*(\d+)｜readback\s*＝\s*(\d+)｜(?:★)?gpu(?:★)?\s*＝\s*(\d+)/.exec(text);
  if (st) {
    out.stages = { calls: Number(st[1]), upload: Number(st[2]), submit: Number(st[3]), readback: Number(st[4]), gpu: Number(st[5]) };
  }
  const d = /max_channel_delta\s*＝\s*\[([^\]]*)\]/.exec(text);
  if (d) out.delta = d[1].trim();
  const b = /verified_blobs\s*＝\s*\[([^\]]*)\]/.exec(text);
  if (b) out.blobs = b[1].trim();
  const rr = /有效轮数[^|]*\|\s*(\d+)\s*\|/.exec(text);
  if (rr) out.rounds = Number(rr[1]);
  out.disabled = disabled && !out.adapter;
  const cpuOnlyRow = /\|\s*CPU\s*\|\s*cpu[^|]*\|\s*[\d.]+[／/]([\d.]+)[／/][\d.]+\s*\|[^|]*\|\s*[\d.]+\s*\|\s*([\d.]+)[／/]([\d.]+)[／/]([\d.]+)/.exec(text);
  if (cpuOnlyRow) out.cpuOnly = { median: Number(cpuOnlyRow[2]) };
  return out;
}

const reports = [];
for (let i = 0; i < files.length; i += 1) {
  const f = files[i];
  if (!existsSync(f)) {
    console.error(`  ✗ 读不到日志（**前置不满足，不是判据失败 ✓）：${f}`);
    continue;
  }
  reports.push({ label: labels[i], path: f, ...parseOne(readFileSync(f, "utf8")) });
}
if (reports.length === 0) {
  console.error("  ✗ 没有任何可读的日志 ⇒ **∴ 前置不满足** ✓");
  process.exit(1);
}

const stagesTotal = (r) => (r.stages ? r.stages.upload + r.stages.submit + r.stages.readback : null);
const fmt = (v, d = 0) => (v === null || v === undefined || Number.isNaN(v) ? "—" : Number(v).toFixed(d));

console.log("");
console.log("  ★ 两本账（**墙钟永远第一列组**✗ 分段**只用于定位** ✓）★");
console.log("     **∴ 口径 ✗**：**时间账**只在独显上报**✗（**核显那一行**只报 CPU 占用** ✓）★");
console.log("");
console.log("  | 配置 | 适配器 | ① 墙钟 min／中位／max (ms) | 中位 95% CI | **MAD** | ② CPU 中位 (ms) | 有效轮 | 逐位一致 |");
console.log("  |---|---|---|---|---|---|---|---|");
for (const r of reports) {
  const w = r.wall;
  const ad = r.adapter ? r.adapter.replace("adapter:Vulkan:", "").replace(":device=true", "") : (r.disabled ? "（**核显／无 GPU ⇒ 只报 CPU ✓）" : "—");
  console.log(`  | ${r.label} | ${ad} | ${w ? `${fmt(w.min)}／**${fmt(w.median)}**／${fmt(w.max)}` : "—"} | ${w && w.ci ? w.ci : "—"} | ${w ? fmt(w.mad) : "—"} | ${r.cpu ? fmt(r.cpu.median) : "—"} | ${r.rounds ?? "—"} | ${r.delta ?? "—"} ← blobs ${r.blobs ?? "—"} |`);
}
console.log("");
console.log("  ★ 分段（**微秒 ✗** —— **∴ 只用于**定位瓶颈**✗ 不用于**判收益** ✓）★");
console.log("");
console.log("  | 配置 | calls | upload | submit | readback | gpu | 分段合计 |");
console.log("  |---|---|---|---|---|---|---|");
for (const r of reports) {
  const s = r.stages;
  console.log(`  | ${r.label} | ${s ? s.calls : "—"} | ${s ? s.upload : "—"} | ${s ? s.submit : "—"} | ${s ? s.readback : "—"} | ${s ? (s.gpu || "0（**探针未开 ✓）") : "—"} | ${s ? stagesTotal(r) : "—"} |`);
}

console.log("");
console.log("  ★ 假收益检测（**分段变好 ≠ 墙钟变好** ✓）★");
console.log("");
let warned = 0;
const withBoth = reports.filter((r) => r.wall && stagesTotal(r) !== null);
for (let i = 1; i < withBoth.length; i += 1) {
  const a = withBoth[0];
  const b = withBoth[i];
  const dStage = (stagesTotal(b) - stagesTotal(a)) / stagesTotal(a);
  const dWall = (b.wall.median - a.wall.median) / a.wall.median;
  const flag = dStage <= -0.1 && dWall > -0.02;
  const verdict = flag ? "⚠ **疑似假收益**（**分段改善 ≥10% ✗ 而**墙钟几乎没动** ✓）" : "（**一致 ✓）";
  console.log(`  · ${a.label} ⇒ ${b.label}：分段合计 ${(dStage * 100).toFixed(1)}%｜**墙钟中位 ${(dWall * 100).toFixed(1)}%** ${verdict}`);
  if (flag) {
    warned += 1;
    console.log(`      ⇒ **∴ 所以**：**不要**声称 ${b.label} 更快**✗ —— **∴ 分段**是被别处的开销吃掉的** ✓`);
    console.log(`      ⇒ **∴ 而**墙钟的 MAD：${a.label} ${fmt(a.wall.mad)}｜${b.label} ${fmt(b.wall.mad)}（**∴ 若**差值小于 MAD ⇒ **∴ 那**就是噪声** ✓）`);
  }
}
if (withBoth.length < 2) {
  const missing = reports.filter((r) => r.wall === null).map((r) => r.label);
  const noStages = reports.filter((r) => stagesTotal(r) === null).map((r) => r.label);
  console.log(`  · **∴ 无法判定 ✗**：带墙钟 **＋** 分段的日志只有 ${withBoth.length} 份（**需要 ≥2 ✓）`);
  if (missing.length) console.log(`      ⇒ 缺**墙钟**：${missing.join("／")}`);
  if (noStages.length) console.log(`      ⇒ 缺**分段**：${noStages.join("／")}`);
  console.log("      ⇒ **∴ 所以**：**本报告**不给出「有没有假收益」的结论** ✓");
} else if (warned === 0) {
  console.log(`  · ✓ 在这 ${withBoth.length} 份日志之间没有发现假收益（**分段与墙钟**方向一致** ✓）`);
}

console.log("");
console.log("  ⇒ **∴ 判据的顺序 ✗**：**① 先看**墙钟**✗ ② 再看** MAD 是否容许差异**✗ ③ **最后**才用分段**定位** ✓");
process.exit(0);
