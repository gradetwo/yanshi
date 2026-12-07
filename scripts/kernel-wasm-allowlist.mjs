#!/usr/bin/env node
//
// 背景（实测 ✓）：`yanshi-core` / `yanshi-render` 是**服务端与浏览器共用**的内核 ✓
// （`crates/yanshi-wasm` 就是依赖它们 + `Renderer` + `encode_png` ✓）。
//
//
// ⚠️ **白名单按"锚点"匹配，不按行号**（第 789 轮改 ✓）：
//
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const ALLOWED = [
  { file: "crates/yanshi-render/src/render.rs", anchor: "mod stage_probe",
    why: "计时探针模块 stage_probe：wasm 上为空实现（只影响性能观测，不参与像素）" },
  { file: "crates/yanshi-render/src/render.rs", anchor: "fn object_probe_label",
    why: "调试标签 object_probe_label：wasm 上返回空串（只是日志/诊断字符串，不参与像素）" },
  { file: "crates/yanshi-render/src/buffer.rs", anchor: "let _ = workers;",
    why: "量化行编码（encode_quantized_rows）的 wasm32 分支：wasm32 没有共享内存线程 ⇒ 该目标下整条并行路径被 cfg 掉、改为**纯串行** ✓。它**不改变像素** ✓：并行只是把同一份编码工作分块，每个输出字节只由该字节自己的输入决定 ⇒ 串行与并行**逐字节相同** ✓，而这一点已经有既有判据钉住（`crates/yanshi-render/tests/quantize_no_copy.rs` 与分块一致性判据 ✓）。⇒ 属于「按目标分叉但不影响像素」的登记范围 ✓。" },
  // **∴ 锚点必须是 `cfg` 之后的**第一行** ✗**（**第 772 轮实测 ✓）：
  //     ＋ **∴ 即**：**它**用「**cfg 之后那一行**」当锚点**✗
  { file: "crates/yanshi-core/src/probe.rs", anchor: "#[derive(Clone, Copy)]",
    why: "wasm32 的哑计时器（struct 之前的 derive）：该目标不支持 std::time::Instant ⇒ 用空结构体替代；它只服务于性能观测 ⇒ **没有任何数值进入像素路径** ✓" },
  { file: "crates/yanshi-core/src/probe.rs", anchor: "impl ProbeClock {",
    why: "wasm32 的哑计时器（impl）：now() 返回 Self、elapsed() 与 duration_since() 恒为 Duration::ZERO ⇒ 与上一条是同一件事的实现体；取值恒零 ⇒ **不改变任何像素** ✓" },
  { file: "crates/yanshi-render/src/filter.rs", anchor: "convolve_horizontal_serial(buffer, kernel, radius);",
    why: "高斯模糊的横向 wasm32 回退：wasm32 无共享内存线程 ⇒ 串行。逐输出像素的累加顺序与原实现相同 ⇒ 与并行**逐位一致**，有 gaussian_blur_parallel_matches_serial_bitwise 判据钉住 ✓" },
  { file: "crates/yanshi-render/src/filter.rs", anchor: "convolve_vertical_serial(buffer, kernel, radius);",
    why: "高斯模糊的纵向 wasm32 回退：同横向，wasm32 串行；输入整幅快照一次、按行带写，累加顺序不变 ⇒ 逐位一致 ✓" },
  { file: "crates/yanshi-render/src/render.rs", anchor: "mod parallel_impl",
    why: "并行分块渲染的执行器：wasm32 没有共享内存线程 ⇒ 该目标下 workers() 恒为 1、整条 std::thread 路径被 cfg 掉（不参与编译），回退是**纯串行**；并行只是把同一段 render_accumulation 分块，块的像素由该像素自己的输入决定 ⇒ 与串行逐字节一致（仅滑动窗口方框模糊有项目已批准的 ±1 LSB D1 例外）" },
  { file: "crates/yanshi-render/src/render.rs", anchor: "inner.in_flight.remove(key);",
    why: "位图缓存单飞（BitmapCache::get_or_decode）的 wasm32 等待分支：wasm32 单线程 ⇒ 不可能有他人在途解码，走到这里只可能是解码 panic 残留的认领 ⇒ 直接接管不等（native 那侧是 Condvar wait）。这是**调度/等待簿记**，不改变解码字节本身 ⇒ 两端像素逐位一致 ✓" },
];

const roots = ["crates/yanshi-core/src", "crates/yanshi-render/src"];
const hits = [];
for (const root of roots) {
  for (const entry of readdirSync(root, { withFileTypes: true })) {
    if (!entry.isFile() || !entry.name.endsWith(".rs")) continue;
    const path = join(root, entry.name);
    const lines = readFileSync(path, "utf8").split("\n");
    lines.forEach((text, index) => {
      if (!text.includes('cfg(target_arch = "wasm32")')) return;
      // **锚点 = 这个 cfg 之后的第一个"非空且非注释"行** ✓ ⇒ 与行号无关 ✓。
      let anchorLine = "";
      for (let k = index + 1; k < lines.length; k += 1) {
        const trimmed = lines[k].trim();
        if (!trimmed || trimmed.startsWith("//")) continue;
        // 而 `{` **没有任何信息** ✗：不同的 cfg 会产生**同一个锚点** ⇒ 判据**无法区分**它们 ✗
        //（2026-10-06 CI 实测：`crates/yanshi-render/src/buffer.rs:368` 报"未登记 ⇒ 其后是 "{"" ✓）。
        // ⇒ 继续往后找**有内容的**那一行 ✓（这样锚点仍然与行号无关 ✓，只是更具体 ✓）。
        if (trimmed === "{") continue;
        anchorLine = trimmed;
        break;
      }
      hits.push({ path, line: index + 1, text: text.trim(), anchorLine });
    });
  }
}

const matches = (entry, hit) => entry.file === hit.path && hit.anchorLine.includes(entry.anchor);
const unlisted = hits.filter((hit) => !ALLOWED.some((entry) => matches(entry, hit)));
const stale = ALLOWED.filter((entry) => !hits.some((hit) => matches(entry, hit)));

console.log(`  内核里 cfg(target_arch = "wasm32")：${hits.length} 处｜白名单登记：${ALLOWED.length} 处`);
for (const entry of ALLOWED) console.log(`     · ${entry.file} ⇒ ${entry.anchor}｜${entry.why}`);
for (const hit of unlisted) console.log(`     ✗ 未登记：${hit.path}:${hit.line} ⇒ ${hit.text}（其后是 ${JSON.stringify(hit.anchorLine)}）`);
for (const entry of stale) console.log(`     ✗ 白名单过期（已找不到锚点）：${entry.file} ⇒ ${entry.anchor}`);

if (unlisted.length || stale.length) {
  console.log("  结论：内核里的按目标分叉与白名单不一致 ✗ ——");
  console.log("        新出现的 ⇒ 要么消除它，要么登记并写明为什么不影响像素 ✓；");
  console.log("        白名单过期的 ⇒ 删掉那一条（否则白名单会变成谎话 ✗）。");
  process.exit(1);
}
console.log("  ✓ 内核里的按目标分叉全部已登记，且都写明不影响像素");
