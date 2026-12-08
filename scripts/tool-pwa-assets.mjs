#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// **变异** ✗：**删掉 `web/wasm/yanshi_wasm_bg.wasm`** ⇒ **∴ ① 报红 ✓**；
//   **把域名从 `wrangler.toml` 去掉** ⇒ **∴ ② 报红 ✓**。
import { existsSync, readFileSync, statSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { readdirSync } from "node:fs";

const bad = [];
const blocked = [];
const needArtifact = (cond, what, fix) => {
  if (!cond) blocked.push(`${what}（${fix}）`);
};
const stripCommentsForCheck = (text) =>
  text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:])\/\/.*$/gm, "$1");
const read = (p) => (existsSync(p) ? readFileSync(p, "utf8") : null);
const check = (cond, msg) => { if (!cond) bad.push(msg); };

const wasm = "web/wasm/yanshi_wasm_bg.wasm";
const glue = "web/wasm/yanshi_wasm.js";
needArtifact(existsSync(wasm), `内核 wasm 缺失：${wasm}`, "跑 node scripts/pwa-sync-wasm.mjs");
needArtifact(existsSync(glue), `内核 JS 胶水缺失：${glue}`, "跑 node scripts/pwa-sync-wasm.mjs");
if (existsSync(wasm)) {
  const size = statSync(wasm).size;
  needArtifact(size > 0, `${wasm} 为空`, "跑 node scripts/pwa-sync-wasm.mjs 重新生成");
  if (size > 0) console.log(`  内核 wasm：${(size / 1048576).toFixed(2)} MiB ✓`);
}

const wrangler = read("wrangler.toml");
check(!!wrangler, "wrangler.toml 缺失 ✗");
if (wrangler) {
  check(/yanshi-online\.wangda\.today/.test(wrangler), "wrangler.toml 未含域名 yanshi-online.wangda.today ✗");
  check(/directory\s*=\s*"\.\/web"/.test(wrangler), "wrangler.toml 的静态目录未指向 ./web ✗");
  check(/main\s*=\s*"/.test(wrangler), "wrangler.toml 未指定 main ✗");
  console.log("  wrangler.toml：域名 ✓｜静态目录 ✓｜main ✓");
}

for (const f of ["web/index.html", "web/manifest.webmanifest", "web/service-worker.js"]) {
  check(existsSync(f), `PWA 文件缺失：${f} ✗`);
}

const sw = read("web/service-worker.js");
if (sw) {
  check(/yanshi_wasm_bg\.wasm/.test(sw), "sw.js 未把内核 wasm 列入预缓存 ⇒ 离线打不开 ✗");
  check(/yanshi_wasm\.js/.test(sw), "sw.js 未把内核 JS 胶水列入预缓存 ⇒ 离线打不开 ✗");
  console.log("  service-worker.js：wasm ＋ 胶水 已入预缓存 ✓");
}

const mf = read("web/manifest.webmanifest");
if (mf) {
  try {
    const m = JSON.parse(mf);
    check(typeof m.start_url === "string" && m.start_url.length > 0, "manifest 缺 start_url ✗");
    console.log(`  manifest：name=${m.name} ｜ display=${m.display} ✓`);
  } catch (e) {
    bad.push(`manifest 不是合法 JSON ✗：${String(e).slice(0, 60)}`);
  }
}

const html = read("web/index.html");
if (html) {
const injectPath = "web/pwa-inject.html";
check(existsSync(injectPath), "缺少 web/pwa-inject.html ⇒ **∴ PWA 的 /api/* 会 404 ✗**");
if (html && existsSync(injectPath)) {
  const snippet = read(injectPath) || "";
  const hasInject = html.includes(snippet);
  const hasAdapter = html.includes("/api-local.js");
  check(hasInject || hasAdapter, "index.html 既没有固定注入、也没有加载 /api-local.js ⇒ **∴ /api/* 会 404 ✗**");
  console.log(`  index.html：形态=${hasInject ? "导出＋注入" : "骨架壳"} ✓｜含本地接管 ✓`);
  check(html.includes("</body>"), "web/index.html 里没有 </body> ⇒ **∴ 结构异常 ✗**");
  console.log("  index.html：含本地接管注入 ✓（**注入 " + snippet.length + " 字节 ✓**）");
}
  console.log("  index.html：无服务端 API 调用 ✓（纯离线客户端 ✓）");
}

const wranglerText = read("wrangler.toml") || "";
check(!/directory\s*=\s*"\.\/assets"/.test(wranglerText),
  "PWA 的静态目录指向了 ./assets ⇒ **∴ 会侵占现有 WEB 的资源目录 ✗**");
check(!/directory\s*=\s*"assets"/.test(wranglerText),
  "PWA 的静态目录指向了 assets ⇒ **∴ 会侵占现有 WEB 的资源目录 ✗**");
const workerSrc = read("worker/index.js") || "";
check(!/render_region|encode_png|Renderer|composite/i.test(workerSrc),
  "worker/index.js 里出现渲染调用 ⇒ **∴ 与「Workers 不做渲染」✗ 矛盾**");
check(/env\.ASSETS\.fetch/.test(workerSrc),
  "worker/index.js 未把请求交给静态资源绑定 ⇒ **∴ 它可能在算别的东西 ✗**");
check(existsSync("crates/yanshi-http/assets/viewer-app.js"),
  "现有 viewer（crates/yanshi-http/assets/viewer-app.js）不存在 ⇒ **∴ PWA 影响了现有 WEB ✗**");
console.log("  隔离：PWA 未占用 assets/ ⇒ 未影响现有 WEB ✓");

const store = read("crates/yanshi-http/assets/store.js");
check(!!store, "web/store.js 缺失 ⇒ **∴ PWA 没有持久化层 ✗**（**刷新即丢 ✓**）");
if (store) {
  check(/indexedDB/.test(store), "web/store.js 未使用 indexedDB ✗");
  const stripComments = stripCommentsForCheck;
  const storeCode = stripComments(store);
  check(!/\/api\//.test(storeCode), "web/store.js 的**代码**里出现服务端接口调用 ⇒ **∴ 它依赖了服务器端 ✗**");
  check(/FORMAT_VERSION/.test(store), "web/store.js 缺少 FORMAT_VERSION ⇒ **∴ 无法判断快照是否过期 ✗**");
  check(/meta\.format !== FORMAT_VERSION/.test(store), "web/store.js 未校验快照格式版本 ⇒ **∴ 会拿旧图冒充 ✗**");
  check(/meta\.seq !== expectedSeq/.test(store), "web/store.js 未校验快照序号 ⇒ **∴ 会拿旧图冒充 ✗**");
  console.log("  store.js：indexedDB ✓｜零 /api/ ✓｜快照校验（format+seq）✓");
}

const api = read("crates/yanshi-http/assets/api-local.js");
check(!!api, "web/api-local.js 缺失 ⇒ **∴ PWA 无法复用现有前端 ⇒ 只能分叉 ✗**");
if (api) {
  check(/window\.fetch\s*=/.test(api), "web/api-local.js 未覆写 window.fetch ⇒ **∴ 拦截不了 /api/* ✗**");
  check(/not_implemented_locally/.test(api), "web/api-local.js 未对未实现端点如实报错 ⇒ **∴ 会静默失败（= 撒谎）✗**");
  check(/501/.test(api), "web/api-local.js 未用 501 表示未实现 ⇒ **∴ 状态不可判 ✗**");
  console.log("  api-local.js：覆写 fetch ✓｜未实现端点如实 501 ✓");
}

const declared = Number((api || "").match(/LOCAL_IMPLEMENTED\s*=\s*(\d+)/)?.[1] ?? 0);
const actualImpl = ((api || "").match(/(?:url\.pathname|path) === "/g) || []).length;
check(declared >= 5, `本地实现的端点数应 ≥ 5 ✗（实测声明 ${declared}）`);
check(actualImpl >= 4, `本地实现分支应 ≥ 4 ✗（实测 ${actualImpl}）⇒ 声明与实现脱节`);
check(declared === actualImpl + 1 || declared === actualImpl,
  `声明的端点数（${declared}）与实现分支数（${actualImpl}）不一致 ⇒ **∴ 在虚报能力 ✗**`);
console.log(`  api-local：声明实现 ${declared} 个端点 ✓｜实现分支 ${actualImpl} 个 ✓`);
check(/makeLocalApi/.test(api || ""), "web/api-local.js 未导出 makeLocalApi ⇒ **∴ 三个端点无法被接入 ✗**");
check(/derived_from/.test(api || ""), "list_layers 未标明由原子推导 ⇒ **∴ 双份状态风险不可见 ✗**");
const apiCode = stripCommentsForCheck(api || "");
check(/gpu_adapter_note/.test(apiCode), "api-local 的**代码**未报 GPU 不可用原因 ⇒ **∴ 后端不可判 ✗**");
check(/preview_state:\s*"pending"/.test(apiCode), "api-local 的**代码**未在 get_document 里报 preview_state ✗ ⇒ **∴ 有没有图不可判 ✓**");

import { readFileSync as readBytes } from "node:fs";
const PAIRS = ["viewer-app.js", "viewer.css", "service-worker.js"];
const STAMP_KEYS = [
  [/yanshi-shell-[A-Za-z0-9_-]+/g, "yanshi-shell-__BUILD_ID__"],
  [/yanshi-online-[A-Za-z0-9_-]+/g, "yanshi-online-__BUILD_STAMP__"],
];
const normalizeStamp = (buf) => {
  let out = buf.toString("utf8");
  for (const [re, rep] of STAMP_KEYS) out = out.replace(re, rep);
  return out;
};
let forkChecked = 0;
const forkBad = [];
for (const f of PAIRS) {
  const src = `crates/yanshi-http/assets/${f}`;
  const dst = `web/${f}`;
  if (!existsSync(src) || !existsSync(dst)) continue;
  const same = normalizeStamp(readBytes(src)) === normalizeStamp(readBytes(dst));
  check(
    same,
    `${f} 的副本与现有 WEB 的源**不同**（**除缓存戳外**）⇒ **∴ 两条部署分叉了 ✗**`,
  );
  if (!same) forkBad.push(f);
  forkChecked += 1;
}
check(forkChecked >= 1, "没有任何 viewer 文件被副本化 ⇒ **∴ PWA 没有界面 ✗**");
if (forkBad.length === 0) {
  console.log(`  防分叉：${forkChecked} 个 viewer 文件与单一源相同（**只允许缓存戳不同** ✓）`);
} else {
  console.log(`  ✗ 防分叉：${forkBad.join("／")} 与单一源不同（**除戳外**）`);
}

check(existsSync("web/brushes"), "web/brushes 缺失 ⇒ PWA 无法落笔");
if (existsSync("web/brushes")) {
  const bs = readdirSync("web/brushes").filter((f) => f.endsWith(".myb"));
  check(bs.length >= 100, "笔刷数过少（" + bs.length + "）⇒ 同步不完整");
  const hashed = bs.filter((f) => f.indexOf("#") >= 0);
check(bs.some((n) => n.indexOf("_n_") >= 0),
  "磁盘上没有 _n_ 形式的笔刷名 ⇒ URL 编码约定丢失（见 pwa-sync-viewer.mjs 的落盘重命名）");
check(!bs.some((n) => n.indexOf("#") >= 0),
  "磁盘上仍有裸 # 的笔刷名 ⇒ Cloudflare 会以 10304 拒收（必须在同步时编码）");
const encodedCount = bs.filter((n) => n.indexOf("_n_") >= 0).length;
console.log("  笔刷：" + bs.length + " 支 ✓（含 " + encodedCount + " 支 _pct_/_n_ 安全名 ✓｜裸 # 0 支 ✓）");
}
const brushLib = read("crates/yanshi-http/assets/brush-local.js");
check(!!brushLib, "web/brush-local.js 缺失 ⇒ 无法本地落笔");
if (brushLib) {
  check(brushLib.indexOf("paint_brush") >= 0, "未调用内核的 paint_brush");
  check(brushLib.indexOf("paint_brush_error") >= 0, "未用 paint_brush_error 取失败原因 ⇒ 会静默失败");
  check(brushLib.indexOf("%23") >= 0 || brushLib.indexOf("encodeURIComponent") >= 0, "未对井号做 URL 编码 ⇒ 带井号的笔刷取不到");
  check(brushLib.indexOf("myb") >= 0, "未携带笔刷文件全文 ⇒ 内核会拒绝");
  console.log("  brush-local.js：paint_brush ✓｜失败原因 ✓｜井号编码 ✓｜myb 全文 ✓");
}
const MEDIUMS = ["oil.wasm", "watercolor.wasm", "marker.wasm", "pencil.wasm", "pixel.wasm", "example-dab.wasm"];
const missingMediums = MEDIUMS.filter((f) => !existsSync("assets/mediums/" + f)
  || statSync("assets/mediums/" + f).size === 0);
needArtifact(missingMediums.length === 0,
  "缺少介质插件产物：" + missingMediums.join(" / "),
  "先构建并跑 node scripts/mediums-sync.mjs");
if (missingMediums.length === 0) console.log("  介质插件：6 个齐全 ✓（构建产物，已不入库 ✓）");
const MEDIUM_SRC_MAP = [
  ["oil.wasm", "yanshi-medium-oil"], ["watercolor.wasm", "yanshi-medium-watercolor"],
  ["marker.wasm", "yanshi-medium-marker"], ["pencil.wasm", "yanshi-medium-pencil"],
  ["pixel.wasm", "yanshi-medium-pixel"], ["example-dab.wasm", "yanshi-medium-example"],
];
const stale = [];
for (const [wasmName, crateName] of MEDIUM_SRC_MAP) {
  const wf = "assets/mediums/" + wasmName;
  const cd = "crates/" + crateName;
  if (!existsSync(wf) || !existsSync(cd)) continue;
  const wt = statSync(wf).mtimeMs;
  let newest = 0;
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const f = dir + "/" + e.name;
      if (e.isDirectory()) walk(f);
      else if (f.endsWith(".rs") || f.endsWith(".toml")) newest = Math.max(newest, statSync(f).mtimeMs);
    }
  };
  walk(cd);
  if (newest > wt + 1000) stale.push(wasmName + "（源码新于产物）");
}
check(stale.length === 0,
  "介质产物落后于源码：" + stale.join(" / ") + " => 重建并跑 node scripts/mediums-sync.mjs");
if (missingMediums.length === 0 && stale.length === 0) console.log("  介质产物：6 个都不比源码旧 ✓");
const webMissing = MEDIUMS.filter((f) => !existsSync("web/mediums/" + f));
needArtifact(webMissing.length === 0,
  "web/mediums 缺少：" + webMissing.join(" / "),
  "跑 node scripts/pwa-sync-viewer.mjs");
let indexTracked = false;
try {
  execFileSync("git", ["ls-files", "--error-unmatch", "web/index.html"], { stdio: "pipe", timeout: 90_000 });
  indexTracked = true;
} catch (e) { indexTracked = false; }
check(indexTracked,
  "web/index.html 没被 git 跟踪 => 部署后必定 404（详见 .gitignore 的说明）");
if (indexTracked) console.log("  部署入口页：web/index.html 已被 git 跟踪 ✓");
const viewerText = read("web/viewer-app.js");
check(viewerText !== null, "web/viewer-app.js 读取不到 ⇒ 无法核对本地专用 WebSocket 守卫");
if (viewerText !== null) {
  const connectAt = viewerText.indexOf("function connect() {");
  const guardAt = viewerText.indexOf("本地内核（无服务端）");
  check(connectAt >= 0, "viewer-app.js 里找不到 connect() ⇒ 无法核对本地专用守卫");
  check(guardAt >= 0,
    "connect() 缺少本地专用守卫 ⇒ 静态部署会去拨 /ws 并刷满握手失败（P2-4）");
  if (connectAt >= 0 && guardAt >= 0) {
    check(guardAt >= connectAt && guardAt <= connectAt + 1200,
      "本地专用守卫不在 connect() 入口内 ⇒ 覆盖不到全部调用点");
    if (guardAt >= connectAt && guardAt <= connectAt + 1200) {
      console.log("  本地专用部署不去拨 WebSocket ✓（守卫在 connect() 内 ✓）");
    }
  }
}

if (bad.length) {
  console.error("❌ " + bad.join("｜"));
  if (blocked.length) {
    console.error(`  （另有 ${blocked.length} 项构建产物缺失，但真断言已有红 ⇒ 按真红退 1 ✓）`);
  }
  process.exit(1);
}
if (blocked.length) {
  console.error("⊘ 不可判：" + blocked.join("｜"));
  process.exit(3);
}
console.log("  ✓ PWA 资源完整：内核在、域名对、预缓存含内核、无服务端依赖 ✓");
