#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// **∴ 变异（**必红 ✓）✗**：**去掉 `brushTextCache`**
//   （**∴ 即**删掉 `if (brushTextCache.has(name)) return …` 与 `brushTextCache.set(…)` 两句 ✓）
//     ⇒ **∴ 于是** `fetch` **发两次** ⇒ **∴ 本判据**退出码 1** ✓ ****✓✓

const BRUSH = "spray.myb";
const BODY = '{"comment": "MyPaint brush file", "preset": "spray"}';

let calls = 0;
const seen = [];
globalThis.fetch = async (url) => {
  calls += 1;
  seen.push(String(url));
  return {
    ok: true,
    status: 200,
    url: "http://local.test" + String(url),
    text: async () => BODY,
  };
};
globalThis.location = { href: "http://local.test/?doc=d&token=t" };

const { fetchBrushText } = await import("../web/brush-local.js");

const a = await fetchBrushText(BRUSH);
const b = await fetchBrushText(BRUSH);

console.log(`  第一次 ⇒ ${JSON.stringify(String(a).slice(0, 40))}…`);
console.log(`  第二次 ⇒ ${JSON.stringify(String(b).slice(0, 40))}…`);
console.log(`  fetch 调用次数 = ${calls}｜URL = ${JSON.stringify(seen)}`);

const failures = [];
if (a !== BODY || b !== BODY) {
  console.log("  ⊘ 返回值与桩不符 ⇒ **判据前提不成立**（**桩没装好，不是产品问题**）");
  process.exit(3);
}
if (calls !== 1) {
  failures.push(
    `同名笔刷调两次，fetch 却发了 ${calls} 次（期望 1）` +
      " ⇒ 笔刷文本缓存没生效（每画一笔都会 GET 一次笔刷文件）",
  );
}
if (seen.length && !seen.every((u) => u.startsWith("/brushes/"))) {
  failures.push(`请求 URL 不以 /brushes/ 开头：${JSON.stringify(seen)}`);
}

if (failures.length) {
  console.error("✗ 笔刷文本缓存判据未通过：");
  for (const f of failures) console.error("  - " + f);
  process.exit(1);
}
console.log("✓ 同名笔刷只取一次 ⇒ 笔刷文本内存缓存生效 ✓");
