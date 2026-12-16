#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
import { installJudgeTimeout } from "./lib/criteria-harness.mjs";
installJudgeTimeout(Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
const viewerUrl = process.argv[2];
const baseArg = process.argv[3];
const tokenArg = process.argv[4];
if (!viewerUrl) {
  console.error("用法: node scripts/browser-text-font.mjs <viewer-url> [base-url] [token]");
  process.exit(2);
}
const cdpPort = process.env.CDP_PORT || "9333";
const parsed = new URL(viewerUrl);
const base = baseArg || parsed.origin;
const token = tokenArg || parsed.searchParams.get("token") || "";
const doc = parsed.searchParams.get("doc") || "";

const api = async (tool, args) => {
  const reply = await fetch(
    `${base}/api/tools/${tool}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args || {}),
    },
  );
  return reply.json();
};

const main = async () => {
  const target = await (
    await fetch(`http://127.0.0.1:${cdpPort}/json/new?${encodeURIComponent(viewerUrl)}`, { method: "PUT" })
  ).json();
  if (!target || !target.webSocketDebuggerUrl) {
    console.error("❌ 判不了：开不了标签页（CDP 不可达）⇒ 退出码 3");
    process.exit(3);
  }
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  let seq = 0;
  const pending = new Map();
  const CALL_TIMEOUT_MS = Number(process.env.CDP_CALL_TIMEOUT_MS || "15000");
  const send = (method, params) =>
    new Promise((resolve, reject) => {
      const id = ++seq;
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`CDP ${method} 超时（${CALL_TIMEOUT_MS}ms）`));
      }, CALL_TIMEOUT_MS);
      pending.set(id, {
        resolve: (v) => {
          clearTimeout(timer);
          resolve(v);
        },
        reject: (e) => {
          clearTimeout(timer);
          reject(e);
        },
      });
      ws.send(JSON.stringify({ id, method, params }));
    });
  ws.addEventListener("message", (event) => {
    const message = JSON.parse(event.data);
    if (message.id && pending.has(message.id)) {
      const entry = pending.get(message.id);
      pending.delete(message.id);
      message.error ? entry.reject(new Error(JSON.stringify(message.error))) : entry.resolve(message.result);
    }
  });
  await new Promise((resolve) => ws.addEventListener("open", resolve));
  await send("Runtime.enable", {});
  const evaluate = async (expression) => {
    const reply = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (reply.exceptionDetails) return { error: JSON.stringify(reply.exceptionDetails).slice(0, 200) };
    return reply.result && reply.result.value;
  };
  const readLog = async () => {
    const raw = await evaluate(`String((document.getElementById("log")||{}).textContent||"")`);
    return typeof raw === "string" ? raw : "";
  };

  const READY_WAIT_MS = Number(process.env.YANSHI_WAIT_MS || 120000);
  let ready = false;
  for (let i = 0; i < Math.ceil(READY_WAIT_MS / 250); i++) {
    const marks = await evaluate(`JSON.stringify(window.__appMarks||[])`);
    if (typeof marks === "string" && /fetch-ok|refreshLayers-ok/.test(marks)) {
      ready = true;
      break;
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  if (!ready) {
    console.error("❌ 判不了：页面没就绪 ⇒ 退出码 3");
    ws.close();
    process.exit(3);
  }

  const bad = [];
  const fontUi = await evaluate(
    `JSON.stringify({ has: Boolean(document.getElementById("textFont")), options: (document.getElementById("textFont")||{options:[]}).options.length })`,
  );
  const ui = typeof fontUi === "string" ? JSON.parse(fontUi) : {};
  console.log(`  ① 字体选择：#textFont=${ui.has}｜可选 ${ui.options} 项`);
  if (!ui.has) {
    bad.push("① 没有字体选择入口（#textFont）⇒ 字体功能还没接上");
  } else if (ui.options < 2) {
    bad.push(`① #textFont 只有 ${ui.options} 个选项 ⇒ 选不出两种字体`);
  }

  const draft = "FontAB";
  const draw = async (family) => {
    const before = await api("get_render_status", {});
    await evaluate(
      `(() => {
         window.prompt = () => ${JSON.stringify(draft)};
         const sel = document.getElementById("textFont");
         if (sel) { sel.value = ${JSON.stringify(family)}; sel.dispatchEvent(new Event("change", { bubbles: true })); }
         return true;
       })()`,
    );
    await evaluate(
      `(() => {
         window.dispatchEvent(new KeyboardEvent("keydown", { key: "t", bubbles: true }));
         return true;
       })()`,
    );
    await new Promise((r) => setTimeout(r, 400));
    const tool = await evaluate(`window.yanshi.state().tool`);
    const box = await evaluate(
      `JSON.stringify((() => { const b = document.getElementById("board"); const r = b.getBoundingClientRect(); return { x: r.left + 120, y: r.top + 120 }; })())`,
    );
    const point = JSON.parse(box);
    await evaluate(
      `(() => {
         const b = document.getElementById("board");
         const opts = { bubbles: true, clientX: ${point.x}, clientY: ${point.y}, button: 0, pointerId: 1, pointerType: "mouse", isPrimary: true };
         b.dispatchEvent(new PointerEvent("pointerdown", opts));
         b.dispatchEvent(new PointerEvent("pointerup", opts));
         return true;
       })()`,
    );
    await new Promise((r) => setTimeout(r, 200));
    await evaluate(
      `(() => {
         const input = document.querySelector(".yanshi-modal input");
         const okBtn = document.querySelector(".yanshi-modal-actions button:last-child");
         if (input && okBtn) {
           input.value = ${JSON.stringify(draft)};
           okBtn.click();
           return true;
         }
         return false;
       })()`,
    );
    await new Promise((r) => setTimeout(r, 2500));
    const after = await api("get_render_status", {});
    const objects = await api("list_objects", {});
    const list = (objects && (objects.objects || objects.items)) || [];
    const mine = list.filter((o) => String(o.object_id || o.id || "").startsWith("text_"));
    const last = mine[mine.length - 1] || list[list.length - 1];
    let region = { x: 0, y: 0, w: 400, h: 300 };
    const bb = last && (last.bbox || last.bounds);
    if (Array.isArray(bb) && bb.length === 4) {
      region = {
        x: Math.max(0, Math.floor(bb[0]) - 8),
        y: Math.max(0, Math.floor(bb[1]) - 8),
        w: Math.max(1, Math.ceil(bb[2]) + 16),
        h: Math.max(1, Math.ceil(bb[3]) + 16),
      };
    }
    const raw = await api("render_region", { region, raw: true });
    if (!raw || !(raw.raw_url || raw.rawUrl)) return { ok: false, why: "取不回像素", tool, head: after && after.head_seq };
    const absolute = String(raw.raw_url || raw.rawUrl).startsWith("http")
      ? String(raw.raw_url || raw.rawUrl)
      : `${base}${raw.raw_url || raw.rawUrl}`;
    const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
    let ink = 0;
    let sum = 0;
    for (let i = 0; i < bytes.length; i += 4) {
      const isWhite = bytes[i] >= 250 && bytes[i + 1] >= 250 && bytes[i + 2] >= 250;
      if (!isWhite) ink += 1;
      sum = (sum * 31 + bytes[i] + bytes[i + 1] * 3 + bytes[i + 2] * 7) >>> 0;
    }
    return { ok: true, tool, ink, fingerprint: sum, head: after && after.head_seq, before: before && before.head_seq };
  };

  const first = await draw("serif");
  const second = await draw("monospace");
  console.log(`  ③ 第一次（serif）：tool=${first.tool}｜ok=${first.ok}｜墨 ${first.ink}｜指纹 ${first.fingerprint}`);
  console.log(`  ③ 第二次（monospace）：tool=${second.tool}｜ok=${second.ok}｜墨 ${second.ink}｜指纹 ${second.fingerprint}`);
  if (!first.ok || !second.ok) {
    bad.push(`③ 有画不上的（${JSON.stringify(first.why || second.why || "")}）`);
  } else {
    if (first.tool !== "text") bad.push(`③ 没能切到文本工具（tool=${first.tool}）⇒ 判据自己坏了`);
    if (first.ink < 50 || second.ink < 50) {
      bad.push(`③ 有画面上没有墨（${first.ink} / ${second.ink}）⇒ 这条比较没有说服力`);
    } else if (first.fingerprint === second.fingerprint) {
      bad.push("② 两种字体画出来的墨迹**逐字节相同** ⇒ 字体参数没有真的生效（还是内置位图？）");
    }
  }
  const bundled = [
    { family: "Inter", file: "Inter.ttf" },
    { family: "JetBrains Mono", file: "JetBrainsMono.ttf" },
  ];
  const declared = await evaluate(
    `JSON.stringify(Array.from(document.fonts || []).map((f) => String(f.family).replace(/["']/g, "")))`,
  );
  const families = typeof declared === "string" ? JSON.parse(declared) : [];
  const options = await evaluate(
    `JSON.stringify(Array.from((document.getElementById("textFont")||{options:[]}).options).map((o) => o.value))`,
  );
  const opts = typeof options === "string" ? JSON.parse(options) : [];
  console.log(`  ④ @font-face 声明：${JSON.stringify(families)}`);
  console.log(`  ④ #textFont 选项：${JSON.stringify(opts)}`);
  for (const { family, file } of bundled) {
    if (!families.includes(family)) {
      bad.push(`④ 没有「${family}」的 @font-face 声明（document.fonts 里看不到）`);
    }
    if (!opts.includes(family)) bad.push(`④ #textFont 里没有「${family}」这个选项`);
    const probe = await fetch(`${base}/fonts/${encodeURIComponent(file)}`, { method: "GET" });
    const bytes = probe.ok ? (await probe.arrayBuffer()).byteLength : 0;
    console.log(`  ④ GET /fonts/${file} ⇒ HTTP ${probe.status}｜${(bytes / 1048576).toFixed(2)} MB`);
    if (!probe.ok) bad.push(`④ 字体文件 /fonts/${file} 取不到（HTTP ${probe.status}）⇒ 路由或文件缺`);
    else if (bytes < 20000) bad.push(`④ /fonts/${file} 只有 ${bytes} 字节 ⇒ 像是错误页而不是字体`);
  }

  const notJudged = [];
  const before = await evaluate(
    `String(Array.from((document.getElementById("textFont")||{options:[]}).options).length)`,
  );
  await evaluate(
    `(() => { const s = document.getElementById("textFont"); if (!s) return false; s.dispatchEvent(new FocusEvent("focus", { bubbles: true })); s.dispatchEvent(new Event("pointerdown", { bubbles: true })); return true; })()`,
  );
  const presetCount = Number(before);
  let after = Number(before);
  for (let i = 0; i < 80; i += 1) {
    await new Promise((r) => setTimeout(r, 250));
    const now = await evaluate(
      `String(Array.from((document.getElementById("textFont")||{options:[]}).options).length)`,
    );
    after = Number(now);
    if (after > presetCount) break;
  }
  const systemOptions = await evaluate(
    `JSON.stringify(Array.from((document.getElementById("textFont")||{options:[]}).options).map((o) => o.value))`,
  );
  const sysOpts = typeof systemOptions === "string" ? JSON.parse(systemOptions) : [];
  const serverFonts = await api("list_fonts", {});
  const serverNames = new Set(((serverFonts && serverFonts.fonts) || []).map((f) => f.family));
  const fromServer = sysOpts.filter((name) => serverNames.has(name));
  console.log(`  ⑤ 下拉选项：懒加载前 ${before} 个 ⇒ 之后 ${after} 个｜其中来自服务端 list_fonts 的 ${fromServer.length} 个`);
  if (after <= presetCount) {
    const extraOnServer = [...serverNames].filter((name) => !sysOpts.includes(name));
    if (serverNames.size > 0 && extraOnServer.length === 0) {
      notJudged.push(`⑤ 本环境没有额外系统字体（list_fonts 只回 ${serverNames.size} 个族名，且全已在预置 ${presetCount} 项里）⇒ 这一条没验`);
    } else {
      bad.push(`⑤ 字体下拉里只有 ${after} 个选项 ⇒ 系统字体没被加载进来（用户选不到机器上的字体）`);
    }
  } else if (fromServer.length === 0) {
    bad.push("⑤ 下拉里的选项没有一个来自 list_fonts ⇒ 它们不是服务端枚举出来的系统字体");
  }

  const logText = await readLog();
  if (/endpoint_not_local/.test(logText)) {
    console.error("❌ 判不了：这个页面是本地/PWA 页面（日志里出现 endpoint_not_local）⇒ 退出码 3");
    ws.close();
    process.exit(3);
  }
  ws.close();
  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  if (notJudged.length) {
    for (const line of notJudged) console.error(`⊘ ${line}`);
    console.error("⊘ 不可判：环境不满足（不是产品失败，也不是通过）⇒ 退出码 3");
    process.exit(3);
  }
  console.log("✓ 字体选择真的影响画面（两种字体墨迹不同），且两次都真的画上了");
};

try {
  await main();
} catch (error) {
  console.error(`❌ 判不了：判据自身出错（${error && error.message ? error.message : String(error)}）⇒ 退出码 3`);
  process.exit(3);
}
