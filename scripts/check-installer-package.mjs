#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SCRIPT = join(REPO_ROOT, "scripts/package-installer.sh");
const failures = [];

if (!existsSync(SCRIPT)) {
  failures.push("scripts/package-installer.sh 不存在 ⇒ 安装包没有构建入口");
} else {
  const CASES = [
    ["x86_64-unknown-linux-gnu", "yanshi-9.9.9-x86_64-unknown-linux-gnu.deb"],
    ["aarch64-unknown-linux-gnu", "yanshi-9.9.9-aarch64-unknown-linux-gnu.deb"],
    ["x86_64-apple-darwin", "yanshi-9.9.9-x86_64-apple-darwin.dmg"],
    ["aarch64-apple-darwin", "yanshi-9.9.9-aarch64-apple-darwin.dmg"],
    ["x86_64-pc-windows-msvc", "yanshi-9.9.9-x86_64-pc-windows-msvc.msi"],
  ];
  for (const [target, want] of CASES) {
    let got = "";
    try {
      got = execFileSync("bash", [SCRIPT, "--print-name", "--target", target, "--version", "9.9.9"], {
        encoding: "utf8",
      }).trim();
    } catch (error) {
      failures.push(`--print-name --target ${target} 跑不起来：${error.message}`);
      continue;
    }
    if (got !== want) failures.push(`--print-name ${target} 应为 ${want}，实得 ${got} ⇒ 命名契约漂移`);
  }

  const scriptText = readFileSync(SCRIPT, "utf8");
  if (!/app_id="today\.wangda\.yanshi"/.test(scriptText)) {
    failures.push("package-installer.sh 里没有 app_id=\"today.wangda.yanshi\" ⇒ .desktop 身份标识漂移");
  }
  if (!/StartupWMClass=\$\{app_id\}/.test(scriptText)) {
    failures.push("package-installer.sh 的 .desktop 没有 StartupWMClass=${app_id} ⇒ 与文件名/Icon 名对不齐");
  }
  if (!/scalable\/apps/.test(scriptText)) {
    failures.push("package-installer.sh 没有往 hicolor/scalable/apps 装 SVG 图标");
  }
  if (!/for size in 48 64 128 256/.test(scriptText)) {
    failures.push("package-installer.sh 的 PNG 图标尺寸档不是 48 64 128 256 ⇒ hicolor 图标集不全");
  }

  const badSed = scriptText
    .split("\n")
    .map((line, i) => [i + 1, line])
    .filter(([_, line]) => !line.trimStart().startsWith("#") && line.includes("sed -i "));
  for (const [lineno] of badSed) {
    failures.push(`package-installer.sh:${lineno} 有非注释行的 \`sed -i \` ⇒ macOS BSD sed 不接受无后缀 -i`);
  }
}

for (const wf of [".github/workflows/release.yml", ".github/workflows/nightly.yml"]) {
  const path = join(REPO_ROOT, wf);
  if (!existsSync(path)) {
    failures.push(`${wf} 不存在`);
    continue;
  }
  const text = readFileSync(path, "utf8");
  if (!/package-installer\.sh\s+--archive/.test(text)) {
    failures.push(`${wf} 没有实际调用 scripts/package-installer.sh --archive ⇒ 这条线不会产出安装包`);
  }
  for (const ext of ["msi", "dmg", "deb"]) {
    if (!new RegExp(`\\*\\.${ext}\\b`).test(text)) {
      failures.push(`${wf} 的产物集合里没有 *.${ext} ⇒ 安装包打出来也传不上去`);
    }
  }
  if (!/n_installers/.test(text)) {
    failures.push(`${wf} 的校验和计数断言没有 n_installers ⇒ 条目数与「归档+安装包」对不上，发布会被自己的断言拦死`);
  }

  const pipedGrep = text
    .split("\n")
    .some((line) => !line.trimStart().startsWith("#") && /dpkg-deb --contents[^|]*\|\s*grep/.test(line));
  if (pipedGrep) {
    failures.push(`${wf} 的 DEB 校验还在用 \`dpkg-deb --contents … | grep -q\` ⇒ pipefail 下 grep 关管致 tar SIGPIPE 假红，清单须先落盘再 grep 文件`);
  }
  if (!/pkill -f "yanshi-serve/.test(text)) {
    failures.push(`${wf} 的 DMG 校验没有按端口杀 yanshi-serve 进程树 ⇒ 孤儿服务器占卷，hdiutil detach 报 Resource busy`);
  }
  if (!/detached=yes/.test(text)) {
    failures.push(`${wf} 的 DMG 校验没有卸载重试（detached=yes）⇒ 服务器退出滞后时裸 detach 一次失败就红`);
  }
}

if (failures.length > 0) {
  console.error(`❌ 安装包接线判据红：${failures.length} 条`);
  for (const f of failures) console.error(`   ${f}`);
  process.exit(1);
}
console.log("✓ 安装包：五目标命名契约一致，release 与 nightly 两条线都接了构建步、上传集合与计数断言");
