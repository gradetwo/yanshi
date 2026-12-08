#!/usr/bin/env node
import { readFileSync, readdirSync, existsSync } from "node:fs";

const IN_PLACE = ["textures", "samples", "fonts", "brush-previews", "showcase", "palettes"];

const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failures.push(label + (detail ? `：${detail}` : ""));
};

let text;
try {
  text = readFileSync("web/_headers", "utf8");
} catch {
  console.error("  ⊘ 判据前提不成立：读不到 web/_headers（不是产品问题）");
  process.exit(3);
}
if (!existsSync("web")) {
  console.error("  ⊘ 判据前提不成立：没有 web/ 目录");
  process.exit(3);
}

const rules = {};
let current = null;
for (const line of text.split("\n")) {
  if (line.trim() === "" || line.trim().startsWith("#")) continue;
  if (/^\s/.test(line)) {
    if (current) {
      const m = line.trim().match(/^Cache-Control:\s*(.+)$/i);
      if (m) rules[current] = m[1].trim();
    }
    continue;
  }
  current = line.trim();
}

const dirs = readdirSync("web", { withFileTypes: true })
  .filter((e) => e.isDirectory())
  .map((e) => e.name)
  .sort();

const unruled = dirs.filter((d) => !(("/" + d + "/*") in rules));
check(
  unruled.length === 0,
  "web/ 每个子目录都有 /X/* 缓存规则",
  unruled.length ? `缺：${unruled.join("、")}` : `${dirs.length} 个目录全覆盖`,
);

for (const d of IN_PLACE) {
  const cc = rules["/" + d + "/*"];
  check(
    cc !== undefined && /max-age=\d+/.test(cc) && !/immutable/i.test(cc),
    `${d}/（原地重写、稳定文件名）⇒ 有 max-age 且**不** immutable`,
    cc ?? "（没有规则）",
  );
}

const others = dirs.filter((d) => !IN_PLACE.includes(d));
const noCC = others.filter((d) => rules["/" + d + "/*"] === undefined);
check(noCC.length === 0, "其余目录的规则都带 Cache-Control", noCC.length ? `缺：${noCC.join("、")}` : others.join("、"));

if (failures.length > 0) {
  console.error(`✗ 缓存头判据红 ${failures.length} 条`);
  process.exit(1);
}
console.log(`✓ web/_headers 缓存规则齐（immutable=${others.length}｜小时级 TTL=${IN_PLACE.length}）`);
