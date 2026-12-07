// criterion-target: static  ## 运行器据此决定是否注入 render=client（测静态文案（本地模式会把 endpoint_not_local 噪声算进中文））
// **界面语言判据**：默认中文；经顶栏**语言选择器**切成英文后，**顶栏里不应再有中文**，切回来应恢复中文。

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
// 用法：CDP_PORT=9xxx node scripts/browser-i18n.mjs "<viewer-url>"
const url = process.argv[2];
if (!url) { console.error("用法: node scripts/browser-i18n.mjs <viewer-url>"); process.exit(2); }
const port = process.env.CDP_PORT || "9222";
let targets;
try {
  targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
} catch (error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");
  process.exit(3);
}
const socket = new WebSocket(targets.find((x) => x.type === "page").webSocketDebuggerUrl);
let id = 1; const pending = new Map();
socket.onmessage = (e) => { const m = JSON.parse(e.data); if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); } };
await new Promise((o) => { socket.onopen = o; });
const send = (method, params) => new Promise((res) => { const i = id++; pending.set(i, res); socket.send(JSON.stringify({ id: i, method, params: params || {} })); });
const evaluate = async (expression) => (await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result?.result?.value;
await send("Runtime.enable"); await send("Page.enable");

const snapshot = `JSON.stringify((() => {
  const header = document.querySelector("header");
  const collect = (node, out) => {
    if (!node) return out;
    if (node.nodeType === 3) return out + node.nodeValue;
    if (node.nodeType !== 1) return out;
    if (node.id === "langToggle") return out;
    for (const child of node.childNodes) out = collect(child, out);
    return out;
  };
  const chinese = collect(header, "").match(/[\\u4e00-\\u9fff]/g) || [];
  const button = document.getElementById("langToggle");
  return {
    htmlLang: document.documentElement.lang,
    newDoc: (document.getElementById("newDoc") || {}).textContent,
    toolbar: (document.getElementById("toggleRail") || {}).textContent,
    toggle: button ? button.textContent : null,
    headerChinese: chinese.length,
    headerChineseText: chinese.slice(0, 8).join(""),
  };
})())`;

const bodyProbe = `JSON.stringify((() => {
  const zh = /[\\u4e00-\\u9fff]/;
  const skip = (el) => el.closest("#log, #last, pre, code, script, style, textarea, #langToggle, [data-i18n='off']");
  const dataStrings = (() => {
    const out = [];
    for (const el of document.querySelectorAll("[data-i18n='off']")) {
      if (el.closest("#log, pre, code, script, style, textarea")) continue;
      const t = String(el.textContent || "").trim();
      if (t && zh.test(t)) out.push(t);
    }
    out.sort((a, b) => b.length - a.length);
    return out;
  })();
  const found = new Map();
  const dataExempt = [];
  const where = [];
  const walk = (node) => {
    if (node.nodeType === 3) {
      const text = node.nodeValue.trim();
      if (text && zh.test(text) && !skip(node.parentElement)) {
        let residue = text;
        let hitData = null;
        for (const d of dataStrings) {
          if (residue.indexOf(d) >= 0) { hitData = d; residue = residue.split(d).join(""); }
        }
        if (!zh.test(residue)) {
          if (hitData) dataExempt.push(text.slice(0, 60));
        } else {
          const key = text.slice(0, 60);
          found.set(key, (found.get(key) || 0) + 1);
        const el = node.parentElement;
        if (el) where.push("<" + el.tagName.toLowerCase() + (el.id ? "#" + el.id : "") + (el.className ? "." + String(el.className).split(" ")[0] : "") + ">");
        }
      }
      return;
    }
    if (node.nodeType !== 1) return;
    for (const child of node.childNodes) walk(child);
  };
  walk(document.body);
  const body = document.body.innerText;
  // 所以这里直接打印那个面板此刻是否可见，一次就能判断 palette:false 的含义。
  const cardPalette = document.getElementById("cardPalette");
  return { distinct: found.size, where: where.slice(0, 6), sample: [...found.keys()].slice(0, 6),
    dataMarks: dataStrings.length, dataExempt: dataExempt.slice(0, 3),

    paletteVisible: !!(cardPalette && cardPalette.offsetParent),
    paletteChain: (() => {
      const out = [];
      let el = cardPalette;
      for (let i = 0; el && i < 12; i += 1, el = el.parentElement) {
        const cs = getComputedStyle(el);
        out.push((el.tagName.toLowerCase() + (el.id ? "#" + el.id : "") +
          (el.className ? "." + String(el.className).split(" ")[0] : "")) +
          "[" + cs.display + "/" + cs.visibility + (cs.overflow !== "visible" ? "/" + cs.overflow : "") + "]");
      }
      return out;
    })(),
    labels: { refresh: body.includes("Refresh"), palette: body.includes("Palette"),
      file: body.includes("File") } };
})())`;

const failures = [];
// **钉法**：`Page.addScriptToEvaluateOnNewDocument` 在每个新文档的脚本之前把
let langPinScript = null;
const pinNavigatorLanguage = async (locale) => {
  if (langPinScript) {
    await send("Page.removeScriptToEvaluateOnNewDocument", { identifier: langPinScript });
    langPinScript = null;
  }
  const resp = await send("Page.addScriptToEvaluateOnNewDocument", {
    source: `Object.defineProperty(Navigator.prototype, "language", { configurable: true, get: () => ${JSON.stringify(locale)} });`,
  });
  langPinScript = resp && resp.result ? resp.result.identifier : null;
  if (!langPinScript) {
    console.error("❌ 判据自身的求值失败（不是产品问题）⇒ Page.addScriptToEvaluateOnNewDocument 没返回脚本标识（实为 " + JSON.stringify(resp) + "）⇒ 退出码 3");
    process.exit(3);
  }
};
await pinNavigatorLanguage("zh-CN");
const shellUrl = url.split("?")[0].replace(/\/+$/, "") + "/?v=" + Date.now();
await send("Page.navigate", { url: shellUrl });
await sleep(700);
const wiped = await evaluate(`(() => { try { localStorage.removeItem("yanshi.lang"); return localStorage.getItem("yanshi.lang") === null ? "clean" : "STILL-SET"; } catch (_) { return "NO-STORAGE"; } })()`);
if (wiped !== "clean") {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 擦不掉 `yanshi.lang`（实为 " + JSON.stringify(wiped) + "）⇒ 「默认中文」这条断言的前提不成立 ⇒ 退出码 3");
  process.exit(3);
}
const navLangZh = await evaluate(`navigator.language`);
if (!String(navLangZh).toLowerCase().startsWith("zh")) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 浏览器语言没被钉到 zh（实为 " + JSON.stringify(navLangZh) + "）⇒ 「默认中文」这条断言的前提不成立 ⇒ 退出码 3");
  process.exit(3);
}
await send("Page.navigate", { url });
let ready = false;
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try {
    if (await evaluate(`document.readyState === "complete" && !!document.getElementById("langToggle")`)) { ready = true; break; }
  } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
}
const zh = JSON.parse(await evaluate(snapshot));
if (!ready) failures.push("等待页面就绪超时（readyState 未到 complete 或缺 langToggle）⇒ 下面的断言可能不可信");
console.log("  【默认】" + JSON.stringify(zh));
if (zh.htmlLang !== "zh-CN") failures.push(`默认 html lang 应为 zh-CN，实为 ${zh.htmlLang}`);
if (!String(zh.newDoc).includes("新建")) failures.push(`默认「新建」按钮应为中文，实为 ${zh.newDoc}`);
if (zh.headerChinese === 0) failures.push("默认顶栏里没有中文 ⇒ 前置条件不成立");

await evaluate(`(() => { document.getElementById("langToggle").click(); return "opened"; })()`);
const pickedEn = await evaluate(`(() => { const item = document.querySelector('#langMenu button[data-lang="en"]'); if (!item) return "NO-MENU-ITEM"; item.click(); return "clicked"; })()`);
if (pickedEn !== "clicked") failures.push("点开关后选择器里找不到 English 那一项（实为 " + JSON.stringify(pickedEn) + "）⇒ 选择器没弹出或列表缺项");
let en = null;
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try { en = JSON.parse(await evaluate(snapshot)); } catch (_) { continue; }
  if (en && en.htmlLang === "en") break;
}
console.log("  【英文】" + JSON.stringify(en));
if (!en || en.htmlLang !== "en") failures.push("切到英文后 html lang 不是 en");
else {
  if (String(en.newDoc).trim() !== "New") failures.push(`英文下「新建」应为 New，实为 ${en.newDoc}`);
  if (!String(en.toolbar).includes("Toolbar")) failures.push(`英文下工具栏开关应含 Toolbar，实为 ${en.toolbar}`);
  if (String(en.toggle).trim() !== "English") failures.push(`英文下开关应显示当前语言的自称名「English」，实为 ${en.toggle}`);
  // **最强的一条**：顶栏里**一个中文都不该剩**（漏翻立刻红）
  if (en.headerChinese > 0) failures.push(`英文顶栏里仍有中文 ${en.headerChinese} 个：${en.headerChineseText}`);
  // **更强的一条**：英文模式下**整页**（除日志、代码示例、语言开关）**不应再有中文**。
  const probe = JSON.parse(await evaluate(bodyProbe));
  console.log("  【整页】" + JSON.stringify(probe));
  if (probe.dataExempt && probe.dataExempt.length > 0) {
    console.log("  【数据豁免】产品标了 " + probe.dataMarks + " 条 `data-i18n=off` 的数据串 ✓ " +
      "因此不算漏翻的文本 " + JSON.stringify(probe.dataExempt));
  }
if (!probe.paletteVisible) console.log("  【调色板祖先链】" + JSON.stringify(probe.paletteChain));
  if (probe.distinct > 0) failures.push(`英文模式下整页仍有 ${probe.distinct} 条中文：${JSON.stringify(probe.sample)}`);
  // 只断言"默认布局下一定可见"的标签（工具栏刷新 ✓、调色板面板 ✓、顶栏文件菜单 ✓）；
  const labelVisible = { refresh: true, file: true, palette: probe.paletteVisible };
  for (const [name, ok] of Object.entries(probe.labels)) {
    if (labelVisible[name] === false) continue;      // 面板此刻不可见 ⇒ 不断言它的标签 ✓
    if (!ok) failures.push(`英文模式下看不到英文标签 ${name}`);
  }
}

await evaluate(`(() => { document.getElementById("langToggle").click(); return "opened"; })()`);
const pickedZh = await evaluate(`(() => { const item = document.querySelector('#langMenu button[data-lang="zh"]'); if (!item) return "NO-MENU-ITEM"; item.click(); return "clicked"; })()`);
if (pickedZh !== "clicked") failures.push("切回时选择器里找不到「中文」那一项（实为 " + JSON.stringify(pickedZh) + "）");
let back = null;
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try {
    // break ⇒ 快照读到的是静态 fallback（开关 "EN"、工具栏 "◧ 工具栏"）⇒ 看着像切回失败 ✗。
    // 本机探针实测：重载后约 429ms 处条件已成立而脚本未完（toggle 仍为 "EN"），约 875ms
    // 脚本才跑完（toggle "中文"、工具栏 "工具栏"）⇒ 300ms 一轮的旧循环正好能踩进这个窗口 ✓。
    const scriptDone = await evaluate(`document.readyState === "complete" && !!document.querySelector("#toggleRail svg")`);
    if (!scriptDone) continue;
    back = JSON.parse(await evaluate(snapshot));
  } catch (_) { continue; }
  if (back && back.htmlLang === "zh-CN" && String(back.newDoc).includes("新建")) break;
}
console.log("  【切回】" + JSON.stringify(back));
if (!back || back.htmlLang !== "zh-CN") failures.push("切回中文后 html lang 不是 zh-CN");
else if (!String(back.newDoc).includes("新建")) failures.push(`切回后「新建」应为中文，实为 ${back.newDoc}`);
else if (String(back.toggle).trim() !== "中文") failures.push(`切回后开关应显示当前语言的自称名「中文」，实为 ${back.toggle}`);

// 这里守**接线**：把浏览器语言换成 fr-FR、擦掉已存选择、不用 `?lang=` 进页面
await pinNavigatorLanguage("fr-FR");
await send("Page.navigate", { url: shellUrl });
await sleep(700);
const wipedFr = await evaluate(`(() => { try { localStorage.removeItem("yanshi.lang"); return localStorage.getItem("yanshi.lang") === null ? "clean" : "STILL-SET"; } catch (_) { return "NO-STORAGE"; } })()`);
if (wipedFr !== "clean") {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 检测阶段擦不掉 `yanshi.lang`（实为 " + JSON.stringify(wipedFr) + "）⇒ 退出码 3");
  process.exit(3);
}
const navLangFr = await evaluate(`navigator.language`);
if (!String(navLangFr).toLowerCase().startsWith("fr")) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 浏览器语言没被钉到 fr（实为 " + JSON.stringify(navLangFr) + "）⇒ 退出码 3");
  process.exit(3);
}
await send("Page.navigate", { url });
let det = null;
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try { det = JSON.parse(await evaluate(snapshot)); } catch (_) { continue; }
  if (det && det.htmlLang === "fr") break;
}
console.log("  【检测】" + JSON.stringify(det));
if (!det || det.htmlLang !== "fr") failures.push(`法语浏览器首访（无已存选择、无 ?lang=）应自动以法语打开，html lang 实为 ${det && det.htmlLang}`);
else {
  if (String(det.toggle).trim() !== "Français") failures.push(`检测为法语后开关应显示「Français」，实为 ${det.toggle}`);
  if (String(det.newDoc).trim() !== "Nouveau") failures.push(`检测为法语后「新建」应为 Nouveau，实为 ${det.newDoc}`);
}

socket.close();
if (failures.length) { console.log("  ✗ 语言选择器切换不合格："); for (const f of failures) console.log("     - " + f); process.exit(1); }
console.log("  ✓ 语言选择器：中文浏览器下默认中文、经选择器切英文后顶栏无中文、切回中文、法语浏览器首访自动以法语打开");
process.exit(0);
