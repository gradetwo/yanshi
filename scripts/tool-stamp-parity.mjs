#!/usr/bin/env node
//
// **它判什么** ✓：**`render::tests::incremental_stamp_matches_full_tile_re_render` **连跑 N 次**✓**
//
//
//
//   **∴ 旧口径的缺陷 ✗**：`yanshi-render` 有 **7 条永久诊断基准**被 `#[ignore]`（永不解禁 ✓）⇒
//
// 用法：node scripts/tool-stamp-parity.mjs [次数，默认 10]
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
const __rawRuns = Number(process.argv[2]);
const runs = Number.isFinite(__rawRuns) && __rawRuns > 0 ? Math.floor(__rawRuns) : 10;

const TARGET_TEST = "incremental_stamp_matches_full_tile_re_render";
const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));

/// 取出**被 ignore 的测试全名**（`test a::b::c ... ignored`，**可能带 `, 理由`** ✓）。
/// **∴ 拿不到就返回空数组 ✓** —— **∴ 空数组是否算「不可判」由调用方**按 `ignored` 总数判断 ✓。
function parseIgnoredTestNames(out) {
  const re = /^\s*test\s+(\S+)\s+\.\.\.\s+ignored\b/gm;
  const names = [];
  let m;
  while ((m = re.exec(out)) !== null) names.push(m[1]);
  return names;
}

/// 单次 `cargo test` 输出的**分类**（**纯函数 ⇒ `--self-test` 可离线跑 ✓**）。
/// 返回 `kind` ∈ `no-test-result`／`failed`／`ignored-target`／`unparsed-ignored`／`ok`。
function classifyOutput(out) {
  const line = (out.split("\n").find((l) => l.startsWith("test result")) ?? "").trim();
  if (!line) return { kind: "no-test-result", line, ignored: 0, names: [], failedCount: 0 };
  const ignored = Number((line.match(/(\d+) ignored/) ?? [0, "0"])[1]);
  const failedCount = Number((line.match(/(\d+) failed/) ?? [0, "0"])[1]);
  const names = parseIgnoredTestNames(out);
  // **∴ 名字可能带模块前缀（`render::tests::…` ✓），也可能不带 ✓** ⇒ **∴ 两种都认 ✓**
  const targetIgnored = names.some((n) => n === TARGET_TEST || n.endsWith("::" + TARGET_TEST));
  if (failedCount > 0 || /test result: FAILED/.test(line)) {
    return { kind: "failed", line, ignored, names, failedCount };
  }
  if (targetIgnored) return { kind: "ignored-target", line, ignored, names, failedCount };
  if (ignored > 0 && names.length < ignored) {
    return { kind: "unparsed-ignored", line, ignored, names, failedCount };
  }
  return { kind: "ok", line, ignored, names, failedCount };
}

/// 去 `criteria-known-red.txt` 里找**本条测试的记录**（**∴ 查到就打印 ✓；查不到不报错 ✓**）。
function knownRedRecords(name) {
  try {
    const text = readFileSync(join(SCRIPT_DIR, "criteria-known-red.txt"), "utf8");
    return text
      .split("\n")
      .map((l, i) => [i + 1, l.trim()])
      .filter(([, l]) => l.includes(name))
      .slice(0, 3)
      .map(([n, l]) => `criteria-known-red.txt:${n}  ${l.length > 160 ? l.slice(0, 160) + "…" : l}`);
  } catch {
    return [];
  }
}

if (process.argv.includes("--self-test")) {
  const head = "     Running unittests src/lib.rs (target/debug/deps/yanshi_render-x)\n\nrunning 298 tests\n";
  const baselines = [
    "render::tests::layer_clone_cost_probe",
    "render::tests::buffer_accessor_cost_probe",
    "render::tests::liquify_inner_math_probe",
    "render::tests::liquify_cost_probe",
    "render::tests::partial_region_render_preserves_untouched_tile_pixels",
    "brush::tests::dab_cache_ab",
    "png::tests::level_time_and_size",
  ];
  const baselineLines = baselines.map((n) => `test ${n} ... ignored`).join("\n") + "\n";
  const okTail = "test result: ok. 291 passed; 0 failed; 7 ignored; 0 measured; 0 filtered out; finished in 3.2s\n";
  const cases = [
    [
      "只有永久基准被 ignore ⇒ 红线有效",
      head + baselineLines + "test render::tests::incremental_stamp_matches_full_tile_re_render ... ok\n\n" + okTail,
      "ok",
    ],
    [
      "目标测试在 ignored 名单里 ⇒ 红线失效",
      head + baselineLines + `test render::tests::${TARGET_TEST} ... ignored, 已知红\n\n` + okTail,
      "ignored-target",
    ],
    [
      "没有逐条 ... ignored 行 ⇒ 不可判",
      head + "test render::tests::incremental_stamp_matches_full_tile_re_render ... ok\n\n" + okTail,
      "unparsed-ignored",
    ],
    [
      "test result: FAILED ⇒ 仍按失败（exit 1），不被吞",
      head + "test render::tests::incremental_stamp_matches_full_tile_re_render ... FAILED\n\n" +
        "test result: FAILED. 290 passed; 1 failed; 7 ignored; 0 measured; 0 filtered out; finished in 3.2s\n",
      "failed",
    ],
  ];
  let bad = 0;
  for (const [name, out, want] of cases) {
    const got = classifyOutput(out);
    const pass = got.kind === want;
    if (!pass) {
      bad += 1;
      console.log(`  ✗ 自测：${name}｜期望 ${want}｜实测 ${got.kind}（ignored=${got.ignored} names=${got.names.length}）`);
    } else {
      console.log(`  ✓ 自测：${name}（${got.kind}｜ignored=${got.ignored}｜名单 ${got.names.length} 条）`);
    }
  }
  const named = classifyOutput(cases[1][1]).names.some(
    (n) => n === TARGET_TEST || n.endsWith("::" + TARGET_TEST)
  );
  console.log(`  ${named ? "✓" : "✗"} 自测：红线失效时必须**点名** ${TARGET_TEST}`);
  if (!named) bad += 1;
  console.log(`自测：${cases.length + 1 - bad}/${cases.length + 1} 通过`);
  process.exit(bad === 0 ? 0 : 1);
}

const ROOT = dirname(SCRIPT_DIR);
const env = {
  ...process.env,
  CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR ?? join(ROOT, "target", "criteria-stamp"),
};
let failed = 0;
const results = [];
for (let i = 1; i <= runs; i++) {
  let out = "";
  let ok = true;
  try {
    out = execFileSync("cargo", ["test", "-p", "yanshi-render", "--lib"], {
      env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 90_000,
    });
  } catch (e) {
    ok = false;
    out = String((e && e.stdout) || "") + String((e && e.stderr) || "");
  }
  const cls = classifyOutput(out);
  const line = cls.line;
  if (!line) {
    console.error(`⊘ 不可判：第 ${i} 次没有「test result」行 ⇒ cargo test 没走到测试（多半是构建失败）`);
    console.error(`  最后几行输出：\n${out.trim().split("\n").slice(-8).join("\n")}`);
    process.exit(3);
  }
  if (cls.kind === "failed") ok = false;
  const detail = ok
    ? ""
    : (out.split(/^failures:\s*$/m)[1] ?? "").split("\n").slice(0, 14).join("\n").trim();
  results.push({ i, ok, line, cls, detail });
  if (!ok) failed++;
}
for (const r of results) console.log(`  第 ${r.i} 次: ${r.line}${r.ok ? " ✓" : " ✗"}`);
if (failed > 0) {
  console.error(`❌ ${runs} 次里有 ${failed} 次失败 ⇒ **增量与整段不一致 ⇒ 缓存**撒谎了** ✗**` +
    `（常见根因：参照组只清了 tile 缓存 ⇒ 请改用 \`clear_all_caches()\` ✓）`);
  //   而**事实是：该缺陷**第 600 轮已修**✓（`render.rs:5623` 记了根因 ＝ \`blit_rgba8\` 用 \`buffer.width()\`
  console.error(
    `  ∴ 附注（第 1000+ 轮更正 ✓）：\`incremental_stamp_matches_full_tile_re_render\` 的缺陷` +
      `（增量盖章丢 tile 内容 ✓）**第 600 轮已修**✓，\`#[ignore]\` 已移除 ✓ ⇒ **它是真红线 ✓**；` +
      `上述"修好后删 ignore"的旧提示**不再适用**✗。`
  );
  for (const r of results) {
    if (r.ok || !r.detail) continue;
    console.error(`  第 ${r.i} 次的失败明细：\n${r.detail}`);
  }
  process.exit(1);
}
const unparsed = results.find((r) => r.cls.kind === "unparsed-ignored");
if (unparsed) {
  console.error(
    `⊘ 不可判：第 ${unparsed.i} 次的「test result」说 ${unparsed.cls.ignored} 处 ignored，` +
      `但只解析到 ${unparsed.cls.names.length} 条「test … ... ignored」行 ⇒ 名单不完整`
  );
  console.error(
    "  ⇒ **∴ 不知道本条红线有没有被关掉 ✗ ⇒ **∴ 所以**不报绿、也不报「永久基准」✓（**∴ 宁可 3 ✓**）"
  );
  process.exit(3);
}
const redRuns = results.filter((r) => r.cls.kind === "ignored-target");
const baselines = [...new Set(results.flatMap((r) => r.cls.names))];
if (redRuns.length > 0) {
  console.log(`  ⚠️ **红线失效**：本条红线要守的测试被 \`#[ignore]\` 关掉了 ✗（${runs} 次里 ${redRuns.length} 次）`);
  console.log(`     被 ignore 的测试名：${TARGET_TEST}（输出里可能带模块前缀，如 render::tests::…）`);
  const found = knownRedRecords(TARGET_TEST);
  if (found.length > 0) {
    for (const rec of found) console.log(`     known-red 记录：${rec}`);
  } else {
    console.log("     known-red 记录：⊘ 未在 scripts/criteria-known-red.txt 里查到（**∴ 未登记的关闭 ✗**）");
  }
  console.log("  ⚠️ **∴ 本条判据现在只能证明「没崩」，不能证明「增量与整段相同」✗**");
  console.log("  ⚠️ **∴ 恢复**：说明为何 ignore 并修好它 ⇒ **∴ 本条会自动变回真红线 ✓**");
} else {
  const list = baselines.length > 0 ? `：${baselines.join("、")}` : "";
  console.log(
    `  ✓ 红线有效（另有 ${baselines.length} 条永久诊断基准被 ignore，不影响本条${list}）`
  );
  console.log(`  ✓ ${runs} 次全绿 ⇒ **增量与整段逐字节相同 ✓**（红线守住 ✓；${TARGET_TEST} 未在 ignored 名单里）`);
}
