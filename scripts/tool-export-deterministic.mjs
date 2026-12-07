#!/usr/bin/env node
// （外部 §164 请求；第三轮复审的「确定性破口」同族）
//
//   而他们同时实测 `render_region(raw=true)` 两次的 CAS 哈希**完全相同**
//
//
import { readFileSync, existsSync } from "node:fs";
import { join } from "node:path";

const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-export-deterministic.mjs <base> <doc> <token>");
  process.exit(2);
}
const dir = process.env.YANSHI_EXPORT_DIR;
if (!dir) {
  console.error("  ⊘ 不可判：没设 YANSHI_EXPORT_DIR（判据要靠它找到导出文件）");
  process.exit(3);
}

const call = async (name, args) => {
  const url = `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  const reply = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(args),
  });
  return await reply.json();
};

const fails = [];
const check = (ok, msg) => { if (!ok) fails.push(msg); console.log(`  ${ok ? "✓" : "✗"} ${msg}`); };

const a = await call("export_png", { path: "det_a.png", deterministic: true });
const b = await call("export_png", { path: "det_b.png", deterministic: true });
check(a.ok === true, `①a 第一次导出 ⇒ ok=${a.ok}｜${JSON.stringify(a.context?.detail ?? "").slice(0, 70)}`);
check(b.ok === true, `①b 第二次导出 ⇒ ok=${b.ok}｜${JSON.stringify(b.context?.detail ?? "").slice(0, 70)}`);
const pa = join(dir, "det_a.png"), pb = join(dir, "det_b.png");
if (existsSync(pa) && existsSync(pb)) {
  const x = readFileSync(pa), y = readFileSync(pb);
  check(x.equals(y), `①c 两次导出**逐字节相同**（${x.length} B vs ${y.length} B）`);
} else {
  check(false, `①c 找不到导出文件（${pa} / ${pb}）`);
}

const scaled = await call("export_png", { path: "det_scaled.png", deterministic: true, width: 100, height: 100 });
const detail = String(scaled.context?.detail ?? "");
check(scaled.ok === false, `②a deterministic + 缩放必须**拒绝** ⇒ ok=${scaled.ok}`);
check(/deterministic 模式不做缩放/.test(detail), `②b 错误信息必须说「不做缩放」（可诊断）⇒ ${JSON.stringify(detail).slice(0, 90)}`);

if (fails.length) {
  console.log(`\n  ✗ ${fails.length} 处不符（export_png 的确定性模式）`);
  process.exit(1);
}
console.log("\n  ✓ deterministic 模式：两次导出逐字节相同，且明确拒绝缩放");
