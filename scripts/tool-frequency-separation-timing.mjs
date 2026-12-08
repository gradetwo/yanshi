#!/usr/bin/env node
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-frequency-separation-timing.mjs <base-url>"); process.exit(2); }
const doc = "fst_" + Date.now().toString(36);
const created = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 2000, height: 1600 }),
})).json();
const token = created.token;
if (!token) { console.error("  ⊘ 不可判：拿不到 token（不是产品问题）"); process.exit(3); }
const call = async (tool, args) => {
  const r = await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}) });
  return await r.json();
};

const failures = [];
const layer = await call("create_layer", { layer_id: "L1", name: "L" });
if (layer.ok !== true) {
  console.error(`  ⊘ 不可判：建层失败 ⇒ ${JSON.stringify(layer).slice(0, 140)}`);
  process.exit(3);
}
const bands = [[210, 70, 60], [235, 185, 70], [95, 145, 85], [70, 95, 165]];
const calls = [];
for (let i = 0; i < 4; i++) {
  const y = Math.floor((i + 0.5) * 1600 / 4);
  for (let k = 0; k < 3; k++) {
    calls.push({ tool: "brush_stroke", arguments: {
      doc_id: doc, layer_id: "L1", brush: "oil-06-paint", color: bands[i],
      size: 448, opacity: 1.0, preview: false,
      points: [[0, y, 0.95], [1000, y, 0.95], [2000, y, 0.95]],
    } });
  }
}
const painted = await call("batch", { calls, silent: true });
if (painted.ok !== true || painted.ok_count !== 12) {
  failures.push(`底色 12 笔没落全（ok=${painted.ok}，ok_count=${painted.ok_count}）：${JSON.stringify(painted).slice(0, 160)}`);
}
const t0 = Date.now();
const fs = await call("frequency_separation", { layer_id: "L1", radius: 8.0, name: "fs-timing" });
const wallMs = Date.now() - t0;
const timings = fs.timings ?? {};
console.log(`  FS ⇒ ok=${fs.ok}｜wall=${wallMs}ms｜total_ms=${timings.total_ms}｜other_ms=${timings.other_ms}｜fs_timings=${JSON.stringify(fs.fs_timings ?? null)}`);
if (fs.ok !== true) {
  failures.push(`FS 应当成功（ok=${fs.ok}）：${JSON.stringify(fs).slice(0, 200)}`);
} else {
  const maxErr = Number(fs.reconstruction_max_error);
  const meanErr = Number(fs.reconstruction_mean_error);
  const brightErr = Number(fs.reconstruction_max_error_bright);
  if (!(maxErr <= 20 / 255 + 1e-9)) failures.push(`重建最大误差应 ≤ 20/255，得到 ${maxErr}`);
  if (!(meanErr <= 3 / 255 + 1e-9)) failures.push(`重建均值误差应 ≤ 3/255，得到 ${meanErr}`);
  if (!(brightErr <= 2 / 255 + 1e-9)) failures.push(`中高调最大误差应 ≤ 2/255，得到 ${brightErr}`);
  const ft = fs.fs_timings;
  if (!ft || typeof ft !== "object") {
    failures.push("响应应当带 fs_timings（P2-14 四段计时）");
  } else {
    for (const key of ["render_ms", "blur_ms", "hf_ms", "check_ms"]) {
      if (typeof ft[key] !== "number" || !(ft[key] >= 0)) failures.push(`fs_timings.${key} 应当是非负数，得到 ${ft[key]}`);
    }
    if (typeof ft.blur_ms === "number" && !(ft.blur_ms > 0)) failures.push("fs_timings.blur_ms 应当 > 0（模糊确实跑了）");
    const sum = ["render_ms", "blur_ms", "hf_ms", "check_ms"].reduce((a, k) => a + (Number(ft[k]) || 0), 0);
    if (typeof timings.total_ms === "number" && !(sum <= timings.total_ms)) {
      failures.push(`四段之和（${sum.toFixed(1)}ms）应当 ≤ total_ms（${timings.total_ms}ms）`);
    }
  }
  if (typeof timings.other_ms === "number" && !(timings.other_ms < 30000)) {
    failures.push(`other_ms 应 < 30000ms（宽松上界），得到 ${timings.other_ms}ms`);
  }
}
if (failures.length) {
  console.log("  ✗ 频率分离计时不合格：");
  for (const f of failures) console.log(`     - ${f}`);
  process.exit(1);
}
console.log("  ✓ 频率分离四段计时齐全、误差在界内、other_ms 在宽松上界内（P2-14）");
process.exit(0);
