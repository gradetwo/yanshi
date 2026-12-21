#!/usr/bin/env node
import { readdirSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { execFileSync } from "node:child_process";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

const ALLOWED = new Set([
  ".github", ".gitignore",
  "AGENTS.md", "CONTRIBUTING.md", "LICENSE", "Makefile", "README.md", "README.zh-CN.md",
  "HANDOFF.md",
  "SECURITY.md", "Cargo.toml", "Cargo.lock", "rustfmt.toml", "rust-toolchain.toml", "deny.toml",
  "assets", "crates", "deploy", "docs", "scripts", "target",
  "skills", "schemas",
  "vendor",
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
