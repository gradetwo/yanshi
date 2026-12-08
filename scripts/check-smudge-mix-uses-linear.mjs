#!/usr/bin/env node
import { readFileSync, existsSync } from "node:fs";

const COLOR = "vendor/hokusai-core/src/color.rs";
const STROKE = "vendor/hokusai-core/src/stroke.rs";
for (const f of [COLOR, STROKE]) {
  if (!existsSync(f)) {
    console.error(`  ⊘ 不可判：找不到 ${f}`);
    process.exit(3);
  }
}

const fail = [];
const ok = (m) => console.log(`  ✓ ${m}`);
const bad = (m) => { fail.push(m); console.log(`  ✗ ${m}`); };

const codeLines = (file) => {
  const out = [];
  let inTest = false;
  for (const [i, l] of readFileSync(file, "utf8").split("\n").entries()) {
    if (/^\s*#\[cfg\(test\)\]/.test(l)) inTest = true;
    if (inTest) {
      if (/^}\s*$/.test(l)) inTest = false;
      continue;
    }
    const t = l.trim();
    if (t.startsWith("//") || t.startsWith("///") || t.startsWith("//!")) continue;
    out.push([i + 1, l]);
  }
  return out;
};

const colorCode = codeLines(COLOR);
const defIdx = colorCode.findIndex(([, l]) => /pub\s+fn\s+mix_smudge_linear\s*\(/.test(l));
if (defIdx < 0) {
  console.error("  ⊘ 不可判：color.rs 里没有 `pub fn mix_smudge_linear` ⇒ 判据的锚点失效");
  process.exit(3);
}
ok(`① color.rs 定义了 mix_smudge_linear（:${colorCode[defIdx][0]}）`);

let depth = 0;
let started = false;
const body = [];
for (let k = defIdx; k < colorCode.length; k += 1) {
  const [, l] = colorCode[k];
  depth += (l.match(/{/g) ?? []).length - (l.match(/}/g) ?? []).length;
  if (!started && depth > 0) started = true;
  body.push(l);
  if (started && depth === 0) break;
}
const bodyHasTo = body.some((l) => /srgb_to_linear\s*\(/.test(l));
const bodyHasBack = body.some((l) => /linear_to_srgb\s*\(/.test(l));
if (bodyHasTo && bodyHasBack) {
  ok("② 它的函数体里同时有 srgb_to_linear 与 linear_to_srgb（局部往返）");
} else {
  bad(`② 函数体必须同时有 srgb_to_linear 与 linear_to_srgb ⇒ 实测 去=${bodyHasTo} 回=${bodyHasBack}`);
}

const strokeCode = codeLines(STROKE);
const calls = strokeCode.filter(([, l]) => /mix_smudge_linear\s*\(/.test(l));
if (calls.length > 0) {
  ok(`③ stroke.rs 调用了 mix_smudge_linear（${calls.length} 处，首处 :${calls[0][0]}）`);
} else {
  bad("③ stroke.rs 必须调用 mix_smudge_linear（否则混合还是内联的 sRGB 公式）");
}

const inline = strokeCode.filter(
  ([, l]) => /smudge_amt\s*\*\s*state\.smudge_r/.test(l) && /col_factor\s*\*\s*base\.r/.test(l),
);
if (inline.length === 0) {
  ok("④ stroke.rs 里的旧内联公式已消失（smudge_amt*smudge_r + col_factor*base.r）");
} else {
  bad(`④ stroke.rs 里仍有旧内联公式 ${inline.length} 处（首处 :${inline[0][0]}）⇒ 混合没走线性函数`);
}

const DAB = "crates/yanshi-render/src/brush.rs";
if (!existsSync(DAB)) {
  console.error(`  ⊘ 不可判：找不到 ${DAB}`);
  process.exit(3);
}
const dabCode = codeLines(DAB);
const dabIdx = dabCode.findIndex(([, l]) => /pub\s+fn\s+smudge_dab\s*\(/.test(l));
if (dabIdx < 0) {
  console.error("  ⊘ 不可判：brush.rs 里没有 `pub fn smudge_dab`");
  process.exit(3);
}
let d2 = 0;
let started2 = false;
const dabBody = [];
for (let k = dabIdx; k < dabCode.length; k += 1) {
  const [, l] = dabCode[k];
  d2 += (l.match(/{/g) ?? []).length - (l.match(/}/g) ?? []).length;
  if (!started2 && d2 > 0) started2 = true;
  dabBody.push(l);
  if (started2 && d2 === 0) break;
}
const convex = dabBody.filter((l) =>
  /f32::from\(\s*d\s*\)\s*\*\s*\(\s*1\.0\s*-\s*amount\s*\)\s*\+\s*f32::from\(\s*s\s*\)\s*\*\s*amount/.test(l),
).length;
if (convex === 0) {
  console.error("  ⊘ 不可判：smudge_dab 里找不到预乘凸组合的锚 ⇒ 实现又变了，判据口径要跟着权威改");
  process.exit(3);
}
ok(`⑤a 服务端 smudge_dab 在预乘空间做凸组合（锚 ${convex} 处，函数起始 :${dabCode[dabIdx][0]}）`);
const gamma = dabBody.filter((l) =>
  /srgb_to_linear\s*\(/.test(l) ||
  /linear_to_srgb\s*\(/.test(l) ||
  /decode_fix15_with_table\s*\(/.test(l) ||
  /srgb_decode_fix15_table\s*\(/.test(l),
);
if (gamma.length === 0) {
  ok("⑤b smudge_dab 函数体内没有 gamma 往返（srgb_to_linear／linear_to_srgb／fix15 查表全部缺席）");
} else {
  bad(`⑤b smudge_dab 里又出现 gamma 往返 ${gamma.length} 处 ⇒ D 期前提：tile 是预乘值，解码混合会放大直通色（墨 60→84 复利到白）`);
}

if (fail.length > 0) {
  console.log(`\n  ✗ ${fail.length} 处不符（wasm 侧必须走共享线性函数；服务端必须走预乘凸组合）`);
  process.exit(1);
}
console.log("\n  ✓ 涂抹混合接线与当前口径一致（wasm=线性共享函数 ①–④｜服务端=预乘凸组合 ⑤）");
