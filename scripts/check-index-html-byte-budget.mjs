#!/usr/bin/env node
// **`web/index.html` 的字节预算：只许降、不许悄悄涨**（05 复审 NEW-H1 的防回归半边）
//
//
//
//   （棘轮的含义是**拦住增长**，不是拦住逼近）。
// **⇒ 变异**：把 index.html 追加 12 KB 提交成临时 commit ⇒ ② 红 ✓（reset --soft 还原再验绿 ✓）。
//   在提交信息里写清「谁涨了多少、为什么」——让膨胀**必须被看见**，这就是本判据的全部目的。
import { execFileSync } from "node:child_process";

// 实测 1,038,359 → 968,345 字节（−69,984，截至 2026-10-29）；
// 第三步（2026-10-31）：入库的 index.html 落后于规范前端（`web/viewer-app.js` 不入库、
// 参考图上传改成带 try/catch 的压缩上传、面板接线只做一次、`LOCAL_READ_TOOLS`
// 数它用 `git show HEAD:web/index.html | wc -c`；改这个数必须附理由。
// 2026-11-04：锁定层的「没有发送」长句补 I18N 模式词条 m42（`refuseLockedLayer` 的 `log(…,"#c33")`
// 2026-11-04：锁定层 toast 的英文去掉 `permission_denied` 术语（创作者不该读 HTTP 词）；状态栏缩放
//   读数去重（`#zoom` 收进 hidden，仍写 textContent 供判据读）使 934,026→934,423（+397 B：
// 2026-11-04：`submitAtom` 把「取响应」与「解析 JSON」拆成两步（非 JSON 不再被当成离线 ⇒ 不入队）
//   ＋ catch 只在 `error.yanshiOffline === true` 时入队，使 934,423→936,218（+1,795 B：
// 2026-11-04：手机布局修复（390×844 画布 104→244px；面板开合后重新适配；状态栏不裁切；
//   复选框 40px 命中区；顶栏图标换内联 SVG）使 936,218→940,732（+4,514 B：
//   CSS 改动只在 viewer.css，不计入本文件；index.html 的增量全部来自 viewer-app.js 的
//   （+4,514，留 359 B 不变）。
// 2026-11-04：320×568 短屏修复（画布 43×32→232×174；工具条两行＋露头；状态栏换行；右栏抽屉）
//   使 940,732→942,077（+1,345 B）。CSS 改动只在 viewer.css（不计入本文件）；index.html 侧的
//   增量全部来自 viewer-app.js 的 `loadPanels()` 短屏默认（+776 字符：条件常量、
//   （+986，**不留余量**：这次只抬到实测值，下一次改动必须自己写出余量来）。
// 2026-11-05：**入库的 index.html 落后于源码若干提交**（CSS 手机布局／常驻提示等都没进过文件），
// 2026-11-05：平移期间锁死视口尺寸（`pointermove` 里不再调 `clampViewport`）使
//   （+700，留约 530 B 余量）。
// 2026-11-05：PWA 本地文档补写 `create_document`（`get_document.has_create_document`
//   ＋ `warmKernel` 里补写 ＋ `docAtomRepair` 信号）使 944,670→947,033（+2,363 B：路由字段
//   （+2,800，留 967 B 余量）。**这不是"顺手塞进去"**：修的是「静态 PWA 打开新文档后
// 2026-11-05（同一轮的第二个缺陷）：撤销状态栏在 PWA 里**永远是「可撤销 0 笔」**、撤销按钮
//   永远灰的 —— `draw_stroke` 的本地响应是 `{atoms:[{id}]}` 而代码只读 `value.atom_id`
//   `redoable_gestures` 也读进来（原来只有点过重做才写，重做那一格永远是「—」）。
//   947,033→947,882（+849 B：助手 420 B、注释 250 B、重做两行 180 B；已压过两稿）
// 2026-11-05（诊断）：`afterMutation` 记录 `yanshiStats.lastPaintAfterCommit`（门控／补画盒子／
// 2026-11-05（诊断之二）：`resync()` 记录 `yanshiStats.lastResync`（分支／from／applied／localSeq）
//   **同样是临时诊断**：那条"提交后画布不动"的缺陷修好后一起删、一起降回去。
// 2026-11-05（修缺陷）：`commit_preview` 回了 ok 却没给 `dirty_bbox` 时补一次权威像素
// 2026-11-05（诊断之三）：`sizeBoards` 记 `sizeBoardClears`／`lastSizeBoardClear`
// 2026-11-16：PWA 接入 Wang 自有 GTM 统计容器（GTM-5WC4DS5B，与 groove／synth／夜半
// 2026-11-17：界面 i18n 扩到 9 种语言（Wang 令：新增 fr/es/pt/ja/ko/ru/de、顶栏改
//   语言选择器、首访按浏览器语言自动检测）使 957,432→964,655（+7,223 B：增量全部
//   来自内联的 viewer-app.js——选择器菜单、UI_LANGS／LANG_BUTTON_TITLES、检测映射表
//   与 detectUILanguage、预设字段名 9 语言，及各自的说明注释；7 种语言的词表本体在
// 2026-11-17：窗口布局持久化补齐（Wang 令：布局须能恢复、菜单带「恢复默认布局」）
//   使 964,655→969,376（+4,721 B：viewer-app.js 新增布局状态一节 +4,739 B——
//   `yanshi.layout` 键的存/恢复/降级、标签页与画笔区落盘钩子、恢复默认与接线；
//   上界 965,500→970,000（留 624 B）。
// 2026-11-17：补丁包 v2 增量 0012–0017 合入准备（选区句与检查点名本地化、陈旧图层
//   填充人话提示、手机触控目标 32px、图层双击改名、历史时间列、自检不适用直写状态栏）
//   使 969,939→978,255 B（+8,316 B，增量全部是真实功能代码）；补丁带入的全行长注释
//   只有 9,865 B，已在 web/index.html 与 crates/yanshi-http/assets 两份副本同步瘦身
//   上界 970,000→979,000（留 745 B）。
// 2026-11-17：补丁包 v3 增量 0018–0019（减淡加深整句本地化、图层不透明度入口）
//   使 978,255→980,840 B（+2,585 B：0019 图层不透明度入口真实功能代码约 1.9 KB
//   ＋ m44 词条 394 B）；补丁带入的长注释已在两份副本全部瘦身（共省 7,667 B），
//   （留 660 B）。
// 2026-11-18：补丁包 v8 增量 0020–0023（create_layer 的 metadata 名配方接线、
//   长说明收行与展开、图标标签进八语属性词表的根修）使 981,472→988,306 B
//   （留 1,694 B）。
const CEILING = 990_000;

const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failures.push(label + (detail ? `：${detail}` : ""));
};

let size;
try {
  size = execFileSync("git", ["show", "HEAD:web/index.html"], { maxBuffer: 32 * 1024 * 1024 }).length;
} catch {
  console.error("  ⊘ 判据前提不成立：git show HEAD:web/index.html 取不到（不在 git 仓库？不是产品问题）");
  process.exit(3);
}

const ratio = size / CEILING;
check(ratio <= 1, `index.html ${size.toLocaleString("en")} 字节 ≤ 预算 ${CEILING.toLocaleString("en")}`,
  ratio > 1 ? `超出 ${(size - CEILING).toLocaleString("en")} 字节 ⇒ 要么瘦身，要么带着理由抬棘轮` : `用了 ${(ratio * 100).toFixed(1)}%`);
if (ratio <= 1 && ratio >= 0.95) {
  console.log(`  ⚠ 已用 ${(ratio * 100).toFixed(1)}% 预算 ⇒ 下次合并前先考虑瘦身（NEW-H1）`);
}

if (failures.length > 0) {
  console.error(`✗ 字节预算判据红 ${failures.length} 条`);
  process.exit(1);
}
console.log("✓ web/index.html 在字节预算内");
