//
//
//
const bin = process.argv[2];
if (!bin) {
  console.log("  用法: node scripts/tool-help-syntax-matches-parser.mjs <path-to-yanshi-serve>");
  process.exit(3);
}
const { execFileSync, spawnSync } = await import("node:child_process");
let help = "";
try {
  help = execFileSync(bin, ["--help"], { encoding: "utf8" });
} catch (error) {
  console.log(`  ✗ 跑 ${bin} --help 失败（判据前提不成立）`);
  process.exit(3);
}

const lines = help.split("\n");
const start = lines.findIndex((l) => l.includes("--cache-bust"));
if (start < 0) {
  console.log("  ✗ 帮助里没有 --cache-bust（判据前提不成立）");
  process.exit(3);
}
const block = [lines[start]];
for (let i = start + 1; i < lines.length && /^\s{6,}\S/.test(lines[i]); i += 1) block.push(lines[i]);
const text = block.join(" ");

const declaresBare = /--cache-bust(\[|$|\s)/.test(text);
const declaresEquals = /--cache-bust\[=</.test(text) || /--cache-bust=</.test(text);
const disclaimsSpace = /--cache-bust abc.*(未知|不支持|拒)/.test(text);

let bad = 0;
const check = (ok, why) => {
  console.log(`  ${ok ? "✓" : "✗"} ${why}`);
  if (!ok) bad += 1;
};

const run = (args) => {
  const r = spawnSync(bin, [...args, "--bind", "127.0.0.1:0", "--root", "/tmp/help-syntax-probe"], { encoding: "utf8", timeout: 5000 });
  const out = `${r.stdout ?? ""}${r.stderr ?? ""}`;
  return { rejectedAsUnknown: /未知|unknown parameter|Unknown/i.test(out), out: out.slice(0, 80) };
};

console.log(`  帮助原文：${text.replace(/\s+/g, " ").slice(0, 150)}`);
console.log(`  声明：裸开关=${declaresBare}｜等号形式=${declaresEquals}｜明确不支持空格=${disclaimsSpace}`);

if (declaresBare) {
  const r = run(["--cache-bust"]);
  check(!r.rejectedAsUnknown, `帮助展示的裸开关必须被接受（${r.out}）`);
}
if (declaresEquals) {
  const r = run(["--cache-bust=probe-token"]);
  check(!r.rejectedAsUnknown, `帮助展示的等号形式必须被接受（${r.out}）`);
}
if (!disclaimsSpace) {
  const r = run(["--cache-bust", "probe-token"]);
  check(!r.rejectedAsUnknown, `帮助若没明说"空格形式不支持"，空格形式就该被接受（${r.out}）`);
} else {
  console.log("  ✓ 帮助已明说空格形式不支持 ⇒ 不要求解析器接受它");
}

if (bad) {
  console.log(`  ✗ 帮助语法与解析器有 ${bad} 处不一致`);
  process.exit(1);
}
console.log("  ✓ 帮助里展示的每种 --cache-bust 写法，解析器都真的接受");
