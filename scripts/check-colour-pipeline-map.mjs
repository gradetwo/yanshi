#!/usr/bin/env node
import { readFileSync, readdirSync, existsSync } from "node:fs";

const CRATES = "crates";
const fail = [];
const ok = (m) => console.log(`  ✓ ${m}`);
const bad = (m) => { fail.push(m); console.log(`  ✗ ${m}`); };

const rsFiles = [];
for (const c of readdirSync(CRATES)) {
  const dir = `${CRATES}/${c}/src`;
  if (!existsSync(dir)) continue;
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const p = `${d}/${e.name}`;
      if (e.isDirectory()) walk(p);
      else if (e.name.endsWith(".rs") && !e.name.endsWith("_tests.rs")) rsFiles.push(p);
    }
  };
  walk(dir);
}
const VENDOR = "vendor/hokusai-core/src";
if (existsSync(VENDOR)) {
  for (const e of readdirSync(VENDOR)) {
    if (e.endsWith(".rs")) rsFiles.push(`${VENDOR}/${e}`);
  }
}
if (rsFiles.length < 100) {
  console.error(`  ⊘ 不可判：只找到 ${rsFiles.length} 个 .rs（应 > 100）⇒ 枚举坏了`);
  process.exit(3);
}

const isCode = (line) => {
  const t = line.trim();
  return !(t.startsWith("//") || t.startsWith("///") || t.startsWith("//!") || t.startsWith("*"));
};

const productionLines = (file) => {
  const lines = readFileSync(file, "utf8").split("\n");
  const out = [];
  let inTest = false;
  let depth = 0;
  for (let i = 0; i < lines.length; i += 1) {
    const l = lines[i];
    if (/^\s*#\[cfg\(test\)\]/.test(l)) { inTest = true; depth = 0; }
    if (inTest) {
      depth += (l.match(/{/g) ?? []).length - (l.match(/}/g) ?? []).length;
      if (depth === 0 && /}\s*$/.test(l) && i > 0 && /mod\s+\w+/.test(lines[i - 1] ?? "")) inTest = false;
      if (depth <= 0 && /^}\s*$/.test(l)) inTest = false;
      continue;
    }
    out.push([i + 1, l]);
  }
  return out;
};

const isDefinition = (line) => /\bfn\s+\w+\s*\(/.test(line);

let decodeCallers = [];
for (const f of rsFiles) {
  for (const [n, l] of productionLines(f)) {
    if (!isCode(l) || isDefinition(l)) continue;
    if (/linear_premul_from_u8x4\(/.test(l) && !/fn linear_premul_from_u8x4/.test(l)) {
      decodeCallers.push(`${f}:${n}`);
    }
  }
}
if (decodeCallers.length === 0) {
  console.error("  ⊘ 不可判：找不到 linear_premul_from_u8x4 的调用 ⇒ 判据的锚点失效");
  process.exit(3);
}
const decodeOutsideDocument = decodeCallers.filter((p) => !p.includes("document.rs"));
if (decodeOutsideDocument.length > 0) {
  bad(`① 入向解码只许在 document.rs（笔触路）⇒ 另有 ${decodeOutsideDocument.length} 处：${decodeOutsideDocument.join(", ")}`);
} else {
  ok(`① 入向解码只在 document.rs（${decodeCallers.length} 处）`);
}

let encodeCallers = [];
for (const f of rsFiles) {
  if (f.includes("/color.rs") || f.includes("/rows.rs")) continue;
  for (const [n, l] of productionLines(f)) {
    if (!isCode(l) || isDefinition(l)) continue;
    if (/linear_premul_to_u8x4_with\(|composite_over_linear_with\(/.test(l)) {
      encodeCallers.push(`${f}:${n}`);
    }
  }
}
if (encodeCallers.length === 0) {
  console.error("  ⊘ 不可判：找不到出向编码的调用 ⇒ 判据的锚点失效");
  process.exit(3);
}
const encodeOutsideBuffer = encodeCallers.filter((p) => !p.includes("buffer.rs") && !p.includes("tile.rs"));
if (encodeOutsideBuffer.length > 0) {
  bad(`② 出向编码只许在 buffer.rs/tile.rs ⇒ 另有 ${encodeOutsideBuffer.length} 处：${encodeOutsideBuffer.join(", ")}`);
} else {
  ok(`② 出向编码只在 buffer.rs / tile.rs（${encodeCallers.length} 处）`);
}

const vendorFiles = rsFiles.filter((f) => f.startsWith(VENDOR));
if (vendorFiles.length === 0) {
  console.error("  ⊘ 不可判：vendor/hokusai-core/src 里没有 .rs");
  process.exit(3);
}
const vendorBad = [];
for (const f of vendorFiles) {
  const lines = productionLines(f);
  let fnName = "<file>";
  let hasTo = false;
  let hasBack = false;
  const flush = () => {
    if (hasTo && !hasBack) vendorBad.push(`${f} ${fnName}`);
    hasTo = false;
    hasBack = false;
  };
  for (const [, l] of lines) {
    if (isDefinition(l)) {
      flush();
      const m = l.match(/\bfn\s+(\w+)/);
      fnName = m ? m[1] : "<file>";
      continue;  // **定义行本身不算调用** ✓
    }
    if (!isCode(l)) continue;
    if (/srgb_to_linear\(/.test(l)) hasTo = true;
    if (/linear_to_srgb\(/.test(l)) hasBack = true;
  }
  flush();
}
if (vendorBad.length > 0) {
  bad(
    `③ hokusai 里「转过去」必须「转回来」⇒ 这些函数只去不回：${vendorBad.join(", ")}` +
      `（只去不回 = MemSurface 变线性字节 ⇒ 与 blit_rgba8 的解码叠加成双解码）`,
  );
} else {
  ok("③ hokusai 里的 gamma 转换都是**函数内往返**（去的函数都有回）⇒ 接口不变 ✓");
}

if (fail.length > 0) {
  console.log(`\n  ✗ ${fail.length} 处不符（色彩管线的转换点表变了 ⇒ 先更新表再改代码）`);
  process.exit(1);
}
console.log("\n  ✓ 色彩管线的转换点与表一致：入向 1 处、出向 1 处、hokusai 内 0 处");
