//! **★ 部分复用的过渡期收益（**4K，release ✓）★**（第 15 轮 ✓；**阶段一第 1 项的实测 ✓**）。
//
//
//
//

import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const __urlArg = process.argv.slice(2).find((a) => /^https?:\/\//.test(a));
const base = __urlArg ?? "http://127.0.0.1:8471";
const CANVAS = 4096;
const SMALL = { x: 0, y: 0, w: 256, h: 256 };
const BIG = { x: 0, y: 0, w: 2048, h: 512 };
const ROUNDS = 3;

async function api(path, body) {
  const res = await fetch(`${base}${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  return res.json();
}

async function oneRound(i) {
  const docId = `partial_${i}_${Date.now()}`;
  const doc = await api("/api/documents", {
    doc_id: docId,
    width: CANVAS,
    height: CANVAS,
  });
  const token = doc.token ?? doc.capability ?? doc.capability_token;
  const q = `doc=${docId}&token=${token}`;
  for (const id of ["L0", "L1", "L2"]) {
    await api(`/api/tools/create_layer?${q}`, { layer_id: id });
  }
  await api(`/api/tools/fill?${q}`, {
    layer_id: "L1",
    object_id: "o1",
    data: {
      color: { r: 40, g: 90, b: 160, a: 210 },
      region: { x: 8, y: 8, w: 1200, h: 600 },
    },
  });
  await api(`/api/tools/render_region?${q}`, {
    region: SMALL,
    active_layer: "L2",
  });
  const t0 = process.hrtime.bigint();
  const big = await api(`/api/tools/render_region?${q}`, {
    region: BIG,
    active_layer: "L2",
  });
  const t1 = process.hrtime.bigint();
  return {
    ms: Number(t1 - t0) / 1e6,
    reused: big.below_tiles_reused ?? 0,
    available: big.below_tiles_available ?? 0,
    wanted: big.below_tiles_wanted ?? 0,
    missing: big.below_tiles_missing ?? 0,
  };
}

const rows = [];
for (let i = 0; i < ROUNDS; i += 1) {
  rows.push(await oneRound(i));
}

const sum = (k) => rows.reduce((a, r) => a + r[k], 0);
const msSum = sum("ms");
console.log("  轮次明细：");
for (const [i, r] of rows.entries()) {
  console.log(
    `    ${i + 1}: ${r.ms.toFixed(1)} ms｜wanted=${r.wanted} available=${r.available} missing=${r.missing} reused=${r.reused}`,
  );
}
console.log(
  `  合计：${msSum.toFixed(1)} ms｜reused 合计 ${sum("reused")}｜available 合计 ${sum("available")}`,
);

for (const [i, r] of rows.entries()) {
  if (r.available + r.missing !== r.wanted) {
    console.error(
      `  ❌ 第 ${i + 1} 轮四数不自洽：available(${r.available}) + missing(${r.missing}) != wanted(${r.wanted})`,
    );
    console.error("     ⇒ **∴ 要么**字段缺失 ✓，**要么**它们**来自不同的渲染 ✓");
    process.exit(1);
  }
}
if (sum("missing") === 0) {
  console.error(
    "  ❌ 这次一条缺格都没有 ⇒ **∴ 场景**没生效 ✓（**∴ 不是**「部分复用没用 ✓」）",
  );
  process.exit(1);
}
if (sum("reused") === 0) {
  console.error(
    "  ❌ 有缺格而**一格都没复用** ⇒ **∴ 部分复用**没生效 ✓（**∴ 对照：**用 YANSHI_NO_PARTIAL_BELOW=1 时应当正是这个结果 ✓）",
  );
  process.exit(1);
}
console.log("  ✓ 部分复用已生效：有缺格，且**已有格**被用上了 ✓");
