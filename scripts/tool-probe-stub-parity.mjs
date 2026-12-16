#!/usr/bin/env node
import { readFileSync, readdirSync } from "node:fs";

const SRC = "crates/yanshi-render/src/render_parallel.rs";
const text = readFileSync(SRC, "utf8");
const allRenderText = readdirSync("crates/yanshi-render/src")
  .filter((f) => /^render.*\.rs$/.test(f))
  .map((f) => readFileSync(`crates/yanshi-render/src/${f}`, "utf8"))
  .join("\n");
const lines = text.split("\n");

const starts = lines.map((l, i) => (l.match(/^(?:pub(?:\([^)]*\))?\s+)?mod stage_probe \{/) ? i : -1)).filter((i) => i >= 0);
if (starts.length !== 2) {
  console.error("❌ 应有**两份** mod stage_probe，实际 " + starts.length + " 份 ⇒ 判据无法运行（不是通过 ✗）");
  process.exit(1);
}
const blocks = starts.map((s) => {
  const end = lines.findIndex((l, i) => i > s && l === "}");
  return lines.slice(s, end + 1);
});

const moduleLevel = (body) => {
  const out = new Map();
  let inImpl = false;
  for (let i = 0; i < body.length; i += 1) {
    const line = body[i];
    if (/^    impl\b.*\{\s*$/.test(line)) { inImpl = true; continue; }
    if (inImpl && line === "    }") { inImpl = false; continue; }
    if (inImpl) continue;
    const m = line.match(/^    pub (?:const )?fn ([a-z_0-9]+)\s*\(/);
    if (!m) continue;
    let buf = line.slice(line.indexOf("(") + 1);
    for (let j = i + 1; !buf.includes(")") && j < body.length; j += 1) buf += " " + body[j];
    buf = buf.slice(0, buf.indexOf(")"));
    const types = buf.split(",").map((p) => p.trim()).filter(Boolean)
      .map((p) => { const k = p.indexOf(":"); return (k >= 0 ? p.slice(k + 1) : p).trim(); })
      .join(" | ");
    out.set(m[1], types);
  }
  return out;
};
const [real, stub] = [moduleLevel(blocks[0]), moduleLevel(blocks[1])];

const used = new Set();
for (const m of allRenderText.matchAll(/stage_probe::([A-Za-z_0-9]+)/g)) used.add(m[1]);

let failed = false;
const say = (m) => { console.error("  ✗ " + m); failed = true; };
for (const [fn, types] of real) {
  if (stub.has(fn) && stub.get(fn) !== types) {
    say("`" + fn + "` 的参数**类型序列不同** ✗：\n      真实现：" + types + "\n      wasm 空实现：" + stub.get(fn));
  }
}
for (const name of used) {
  const isType = /^[A-Z]/.test(name);
  if (isType) continue;                      // `Stage` 这类类型另有其检查（impl 体会被跳过 ✓）
  if (!real.has(name) || !stub.has(name)) {
    say("文件里用了 `stage_probe::" + name + "` ✓，但它在**模块级**"
        + (real.has(name) ? "" : "【真实现】") + (stub.has(name) ? "" : "【wasm 空实现】") + " 不存在 ✗ ⇒ 该目标编不过 ✓");
  }
}
if (real.size === 0 || stub.size === 0) say("某一侧解析到 0 个模块级函数 ⇒ 判据成了空话（不是通过 ✗）");

console.log("  扫描：" + SRC + " ⇒ 真实现模块级 " + real.size + " 个 ✓｜wasm 空实现 " + stub.size + " 个 ✓"
  + "｜文件里用到 stage_probe:: 名字 " + used.size + " 个 ✓");
if (!failed) console.log("  ✓ 两份 stage_probe 的**模块级接口一致**、且**调用点用到的名字两侧都在** ⇒ 两个目标都能编");
process.exit(failed ? 1 : 0);
