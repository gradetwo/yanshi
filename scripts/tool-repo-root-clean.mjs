#!/usr/bin/env node
// **仓库顶层洁净度判据**（防止"判据自己跑出来的产物"被提交进仓库）。
//
// 背景（真实事故）：本地批量跑判据时，有的脚本把截图/下载目录拼成
// `<64 位十六进制>/crit_<判据名>.png`，而那个哈希目录被写在**仓库根**下，
// 于是 `git add -A` 把两个**空白的 300×150 截图**提交进了仓库
// （提交 4c5abd4 / 4fbd436）。没有任何代码引用它们，纯垃圾，却永久留在历史里。
//
// 判据：仓库顶层的每个条目，必须**要么**在白名单里，**要么**被 .gitignore 覆盖。
// 被忽略的条目算允许，是因为"忽略"正是仓库表达"这是产物、不该进版本库"的方式。
import { readdirSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { execFileSync } from "node:child_process";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

// 白名单：仓库允许存在于顶层的条目（新增顶层文件/目录时必须同时更新这里）。
const ALLOWED = new Set([
  ".github", ".gitignore",
  "AGENTS.md", "CONTRIBUTING.md", "LICENSE", "Makefile", "README.md", "README.zh-CN.md",
  //   **∴ 代价 ✗**：白名单多一项 ✓ —— **与 `skills`／`vendor` 同一处理 ✓**（有明确理由 ✓）。
  "HANDOFF.md",
  "SECURITY.md", "Cargo.toml", "Cargo.lock", "rustfmt.toml", "rust-toolchain.toml",
  "assets", "crates", "deploy", "docs", "scripts", "target",
  "skills",
  // **★ `vendor` 加进白名单 ★**（第 584 轮 CI 报出来的）：
  //   它装的是 **vendored 的 hokusai-core 0.3.0**（`vendor/hokusai-core/`）⇒ `[patch.crates-io]`
  //   明度漂移（"变色"而不是"呼吸"），必须改引擎源码才能修 ⇒ 于是 vendor 进来。
  //   代价：顶层多一个目录，且 `cargo` 要重新编译它。
  "vendor",
    //
    //   **∴ 为什么它**该被允许**✗**：**`package.json` 声明了 `devDependencies: { wrangler }`** ✓
    //   **∴ 证据 ✗**：**它的提交是** `0cb47092 chore: keep build scratch and dependencies out of the tree`** ✓
    "package.json", "package-lock.json", "wrangler.toml", "worker", "web",
]);

const entries = readdirSync(root).filter((name) => name !== ".git");

const run = (args) => {
  try {
    return execFileSync("git", args, { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024, timeout: 90_000 });
  } catch {
    return "";
  }
};

const tracked = new Set(
  run(["ls-files"]).split("\n").map((p) => p.split("/")[0]).filter(Boolean),
);

// 被 .gitignore 覆盖的顶层条目（check-ignore 在没有匹配时退出码非零，因此用 run 吞掉）。
const ignored = new Set(
  run(["check-ignore", "--no-index", ...entries])
    .split("\n")
    .map((line) => line.split("/")[0].trim())
    .filter(Boolean),
);

const unexpected = entries.filter((name) => !ALLOWED.has(name) && !ignored.has(name));

if (unexpected.length > 0) {
  console.error(`✗ 仓库顶层出现 ${unexpected.length} 个未预期条目：`);
  for (const name of unexpected) {
    const kind = tracked.has(name) ? "**已被 git 跟踪（更严重）**" : "未跟踪（但 git add -A 会吃掉它）";
    let info = "";
    try {
      const st = statSync(`${root}/${name}`);
      info = st.isDirectory() ? "目录" : `文件 ${st.size}B`;
    } catch {
      info = "（读不到）";
    }
    console.error(`   - ${name}｜${info}｜${kind}`);
  }
  console.error("⇒ 判据产物的正确去处：/var/tmp/… 或 target/…（都被 .gitignore 覆盖）。");
  console.error("⇒ 如果这是**有意的**新顶层条目，请把名字加进本脚本的 ALLOWED 白名单。");
  process.exit(1);
}

//   为什么加这条：`patch` 失败时在**源码目录**留下 `tools.rs.rej`（7553 字节）与 `.orig`，它们
//   更糟的是那次的 `.rej` 里正好躺着 `stroke_total_length` 的赋值代码，我把它当"残留"删了，
//   结果 `pressure_shape`／`stroke_taper` 白查了好几轮。
//   要不要删由人判断（本判据只报数量，不删）。
const stray = [];
const walk = (dir) => {
  for (const name of readdirSync(dir)) {
    if (name === ".git" || name === "target" || name === "node_modules") continue;
    const full = join(dir, name);
    let st;
    try {
      st = statSync(full);
    } catch {
      continue;
    }
    if (st.isDirectory()) walk(full);
    else if (name.endsWith(".rej") || name.endsWith(".orig")) stray.push(full.slice(root.length + 1));
  }
};
walk(root);
if (stray.length > 0) {
  console.error(`✗ 全仓库有 ${stray.length} 个 patch 中间产物（.rej / .orig）：`);
  for (const p of stray) console.error(`  · ${p}`);
  console.error("⇒ 先读一遍再删——.rej 里可能是**没应用成功的补丁片段**，不是垃圾。");
  process.exit(1);
}

console.log(`结论：仓库顶层 ${entries.length} 个条目都在白名单内或被忽略 ✓（无判据产物残留 ✓，无 .rej/.orig ✓）`);
