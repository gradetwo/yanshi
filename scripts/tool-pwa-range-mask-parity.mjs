#!/usr/bin/env node
//
//
//
//
//
//
process.on("uncaughtException", (error) => {
  console.error(String(error && error.stack || error).slice(0, 1200));
  process.exit(3);
});
import { createHash } from "node:crypto";
import { pathToFileURL } from "node:url";

const BASE = process.argv[2];
if (!BASE || !/^https?:\/\//.test(BASE)) {
  console.log("⊘ 不可判：argv[2] 缺服务端地址 ⇒ 请用 bash scripts/run-criteria-local.sh scripts/tool-pwa-range-mask-parity.mjs 跑"
    + "（判据前提不成立，不是产品问题）");
  process.exit(3);
}
const kernelLib = await import(pathToFileURL(process.cwd() + "/scripts/lib/pwa-node-kernel.mjs").href);
const staleness = kernelLib.kernelStaleness();
if (!staleness.fresh) {
  console.log(`⊘ 不可判：${staleness.reason}`);
  for (const line of staleness.stale) console.log("   · " + line);
  process.exit(3);
}

const bad = [];
const check = (cond, msg) => { if (!cond) bad.push(msg); };
const show = (v) => String(JSON.stringify(v)).slice(0, 240);
/** **规范形 ✓**（**递归按键排序后 stringify ✗**）：**两边对象的键序天然不同**✓
 *   （**服务端 `serde_json` 不带 `preserve_order` ⇒ 落 BTreeMap ⇒ 字母序 ✓；本地是插入序 ✓**）⇒
 *   **比字符串会把「顺序不同」误报成「内容不同」**✗ 而**内容才是契约**✓。 */
const canon = (v) => JSON.stringify(sortDeep(v));
/** **把片段哈希换成占位符 ✓**（**§B③ 只比形状 ✗ 理由见文件头：压缩级别不同 ⇒ 哈希必然不同 ✓**）。
 *   **⇒ 为什么连 `refs.blobs` 也要占位**：它是**同一批哈希**的另一处写法 ✓
 *   **只换 `patches[].blob` 会让「引用集＝片段集」这条恒等式在比对里永远成立 ✗ 而在真实载荷里可能不成立 ✓**
 *   ——**所以占位只用于「形状比对」✗「引用集＝片段集」单独在换占位**之前**断 ✓**。 */
function payloadNoBlob(p) {
  const out = JSON.parse(JSON.stringify(p === undefined ? null : p));
  if (out && Array.isArray(out.patches)) out.patches = out.patches.map((pa) => ({ ...pa, blob: "<blob>" }));
  if (out && out.refs && Array.isArray(out.refs.blobs)) out.refs.blobs = out.refs.blobs.map(() => "<blob>");
  return out;
}
/** **报错时要展示的形状 ✓**（排序后 ✗ 一眼看出差在哪个键 ✓ 而不是差在键序 ✓）。 */
const canonPayloadShape = (p) => sortDeep(payloadNoBlob(p));
function sortDeep(v) {
  if (Array.isArray(v)) return v.map(sortDeep);
  if (v && typeof v === "object") {
    const out = {};
    for (const k of Object.keys(v).sort()) out[k] = sortDeep(v[k]);
    return out;
  }
  return v;
}

const UNIQ = "rm" + Date.now().toString(36);
const SD = `rm-srv-${UNIQ}`, LD = `rm-loc-${UNIQ}`;
const DOC_W = 128, DOC_H = 128;

const boot = await kernelLib.bootLocalWithRealKernel({ origin: BASE });
const localApi = boot.local;
const { decodePng } = await import(pathToFileURL(process.cwd() + "/scripts/lib/png.mjs").href);
const storeLib = await import(pathToFileURL(process.cwd() + "/crates/yanshi-http/assets/store.js").href);
const nativeFetch = globalThis.fetch;

const createdBody = await nativeFetch(`${BASE}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: SD, width: DOC_W, height: DOC_H }),
}).then((r) => r.json());
if (createdBody.ok !== true || !createdBody.token) {
  console.log(`⊘ 不可判：服务端建文档失败（${show(createdBody)}）⇒ 前提不成立，不是产品问题`);
  process.exit(3);
}
const TOKEN = createdBody.token;
const callServer = async (tool, args) => {
  const res = await nativeFetch(`${BASE}/api/tools/${tool}?token=${TOKEN}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: SD, actor: "human:judge", session: "session:judge", ...args }),
  });
  return { status: res.status, body: await res.json().catch(() => null) };
};
/** **本地抛异常记成产品失败 ✗ 不是判据坏了 ✓**（与其它 PWA 判据同一纪律 ✓）。 */
const callLocal = async (tool, args) => {
  try {
    const res = await localApi(new Request(`https://x/api/tools/${tool}?doc=${LD}`, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}),
    }));
    return { status: res.status, body: await res.json().catch(() => null) };
  } catch (error) {
    return { status: 0, body: { ok: false, error: "local_threw", error_code: "local_threw",
                               reason: String((error && error.message) || error) } };
  }
};
/** **取两边的原子日志 ✓**（`{atoms:[…]}`；本地与服务端同一形状 ✓）。 */
const atomsSrv = () => nativeFetch(`${BASE}/api/atoms?doc=${SD}&since=0&token=${TOKEN}`).then((r) => r.json());
const atomsLoc = () => localApi(new Request(`https://x/api/atoms?doc=${LD}`)).then((r) => r.json());

const localDoc = await localApi(new Request(`https://x/api/documents?doc=${LD}`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: LD, width: DOC_W, height: DOC_H }),
})).then((r) => r.json());
if (!localDoc || localDoc.ok !== true) {
  console.log(`⊘ 不可判：本地建文档失败（${show(localDoc)}）⇒ 前提不成立`);
  process.exit(3);
}

const rect = (x, y, w, h, color) => ({
  geometry: { kind: "rect", bbox: { x, y, w, h } }, color, stroke_width: 0,
});
const SEED = [
  ["create_layer", { layer_id: "LS", name: "源层" }],
  ["draw_shape", { layer_id: "LS", object_id: "O_white", data: rect(0, 0, 64, 128, [1, 1, 1, 1]) }],
  ["draw_shape", { layer_id: "LS", object_id: "O_dark", data: rect(64, 0, 64, 128, [0.1, 0.1, 0.1, 1]) }],
  ["create_layer", { layer_id: "LE" }],
  ["create_layer", { layer_id: "LA" }],
  ["add_adjustment", { layer_id: "LA", adjustment_type: "brightness_contrast", object_id: "O_adj" }],
  ["create_layer", { layer_id: "LD", name: "删层" }],
  ["draw_shape", { layer_id: "LD", object_id: "O_del", data: rect(0, 0, 128, 128, [0.9, 0.1, 0.1, 1]) }],
  ["delete_layer", { layer_id: "LD" }],
  ["create_layer", { layer_id: "LT" }],
  ["draw_shape", { layer_id: "LT", object_id: "O_trans", data: rect(0, 0, 128, 128, [0, 0, 0, 0]) }],
  ["create_mask", { mask_id: "MDUP", shape: { kind: "rect", bbox: { x: 0, y: 0, w: 64, h: 64 } } }],
  //   重算这个数：`node -e 'const g=(v)=>v<=0.0031308?12.92*v:1.055*Math.pow(v,1/2.4)-0.055,q=(v)=>Math.round(g(v)*255),l=(r,gg,b)=>(0.2126*q(r)+0.7152*q(gg)+0.0722*q(b))/255;console.log(l(0.9,0.1125,0.2).toFixed(4),l(0.2,0.1125,0.9).toFixed(4))'`
  ["create_layer", { layer_id: "LLUMA", name: "彩色层" }],
  ["draw_shape", { layer_id: "LLUMA", object_id: "O_luma", data: rect(0, 0, 128, 128, [0.9, 0.1125, 0.2, 1]) }],
];
const setupFail = [];
for (const [tool, args] of SEED) {
  const s = await callServer(tool, args);
  const l = await callLocal(tool, args);
  if (!s.body || s.body.ok !== true) setupFail.push(`服务端 ${tool} ${show(s.body && (s.body.context || s.body))}`);
  if (!l.body || l.body.ok !== true) setupFail.push(`本地 ${tool} ${show(l.body && (l.body.reason || l.body.context))}`);
}
if (setupFail.length) {
  console.log(`⊘ 不可判：输入造不出来（前提不成立，不是产品问题）`);
  for (const line of setupFail) console.log("   · " + line);
  process.exit(3);
}

const ERR_CASES = [
  ["缺 mask_id", {}, 400, "invalid_argument", "缺少必填参数 mask_id"],
  ["缺 layer_id", { mask_id: "M_e1" }, 400, "invalid_argument", "缺少必填参数 layer_id"],
  ["range 非法", { mask_id: "M_e2", layer_id: "LS", range: "bogus" }, 400, "invalid_argument",
   "range 只收 luminance / color，得到 bogus"],
  ["low>high", { mask_id: "M_e3", layer_id: "LS", low: 0.8, high: 0.2 }, 400, "invalid_argument",
   "low 必须 ≤ high，得到 low=0.8、high=0.2"],
  ["low 超范围", { mask_id: "M_e4", layer_id: "LS", low: 1.5 }, 400, "invalid_argument",
   "low 必须在 [0，1] 内，得到 1.5"],
  ["smoothness 超范围（明度带）", { mask_id: "M_e5", layer_id: "LS", smoothness: 0.9 }, 400, "invalid_argument",
   "smoothness 必须在 [0，0.5] 内，得到 0.9"],
  ["color 缺 hue", { mask_id: "M_e6", layer_id: "LS", range: "color" }, 400, "invalid_argument", "hue 是必填参数"],
  ["hue 越界", { mask_id: "M_e7", layer_id: "LS", range: "color", hue: 400 }, 400, "invalid_argument",
   "hue 必须在 [0，360] 内，得到 400"],
  ["hue_width=0", { mask_id: "M_e8", layer_id: "LS", range: "color", hue: 10, hue_width: 0 }, 400, "invalid_argument",
   "hue_width 必须大于 0（窗全宽），得到 0"],
  ["low 是字符串", { mask_id: "M_e9", layer_id: "LS", low: "0.5" }, 400, "invalid_argument",
   "参数 low 类型应为 number，实际为 string"],
  ["未知键", { mask_id: "M_e10", layer_id: "LS", quality: 9 }, 400, "invalid_argument", null],
  ["层从未存在", { mask_id: "M_e11", layer_id: "NOPE" }, 404, "reference_not_found", "图层 NOPE 不存在"],
  ["layer_id 空串", { mask_id: "M_e12", layer_id: "" }, 404, "reference_not_found", "图层  不存在"],
  ["层已删除", { mask_id: "M_e13", layer_id: "LD" }, 404, "reference_not_found", "图层 LD（「删层」）已删除"],
  ["空层（无对象）", { mask_id: "M_e14", layer_id: "LE" }, 409, "precondition_failed",
   "图层 LE 没有任何对象 ⇒ 没有可采样的像素"],
  ["纯调整层", { mask_id: "M_e15", layer_id: "LA" }, 409, "precondition_failed",
   "图层 LA 只有调整/滤镜对象，没有可采样的像素"],
  ["重复蒙版（提交期 409）", { mask_id: "MDUP", layer_id: "LS" }, 409, "precondition_failed",
   "蒙版 MDUP 已存在"],
];
for (const [label, args, status, code, detail] of ERR_CASES) {
  const beforeS = (await atomsSrv()).atoms.length, beforeL = (await atomsLoc()).atoms.length;
  const srv = await callServer("create_range_mask", args);
  const loc = await callLocal("create_range_mask", args);
  check(srv.status === status,
    `§A ${label}：服务端这次不是 ${status}（实测 ${srv.status}）✗ ⇒ 权威口径变了 ⇒ 要改的是这条判据＋台账`);
  check(srv.status === loc.status, `§A ${label}：状态不同 ✗ 服务端 ${srv.status}｜本地 ${loc.status}`);
  check(srv.body && srv.body.ok === false && loc.body && loc.body.ok === false,
    `§A ${label}：有一边 ok≠false ✗ ${show(srv.body)}｜${show(loc.body)}`);
  check(!!srv.body && srv.body.error_code === code,
    `§A ${label}：服务端错误码不是 ${code}（实测 ${show(srv.body && srv.body.error_code)}）✗ ⇒ 权威变了`);
  check(!!loc.body && loc.body.error_code === code,
    `§A ${label}：本地错误码应为 ${code} ✗ 实测 ${show(loc.body && loc.body.error_code)}｜${show(loc.body && loc.body.reason)}`);
  const sDetail = srv.body && srv.body.context && srv.body.context.detail;
  const lDetail = loc.body && loc.body.context && loc.body.context.detail;
  if (detail !== null) {
    check(sDetail === detail, `§A ${label}：服务端文案变了（实测 ${show(sDetail)}）✗ ⇒ 权威口径变了 ⇒ 改判据＋台账`);
  }
  check(typeof lDetail === "string" && lDetail === sDetail,
    `§A ${label}：错误文案不同 ✗ 服务端 ${show(sDetail)}｜本地 ${show(lDetail)}`);
  const sCtx = Object.keys((srv.body && srv.body.context) || {}).sort().join(",");
  const lCtx = Object.keys((loc.body && loc.body.context) || {}).sort().join(",");
  check(sCtx === lCtx,
    `§A ${label}：context 键集不同 ✗ 服务端 [${sCtx}]｜本地 [${lCtx}]（**少给＝虚报少给 ✓**）`);
  check(loc.body.reason === lDetail,
    `§A ${label}：本地的 reason 与 context.detail 不是同一句 ✗ ${show(loc.body.reason)}｜${show(lDetail)}`);
  const afterS = (await atomsSrv()).atoms.length, afterL = (await atomsLoc()).atoms.length;
  check(afterS === beforeS, `§A ${label}：服务端被拒却写了原子 ✗ ${beforeS}⇒${afterS}（判据输入踩到了权威缺陷 ⇒ 报出来）`);
  check(afterL === beforeL,
    `§A ${label}：本地被拒却写了原子 ✗ ${beforeL}⇒${afterL} ⇒「回执 4xx ＋ 状态已改」＝静默降级形态③ ✓`);
}

const OK_CASES = [
  ["明度带 0.5–1.0", { mask_id: "Mok1", layer_id: "LS", low: 0.5, high: 1.0 }],
  ["色相带（选不到东西）", { mask_id: "Mok2", layer_id: "LS", range: "color", hue: 0, hue_width: 60 }],
  ["明度带 invert", { mask_id: "Mok3", layer_id: "LS", low: 0.5, high: 1.0, invert: true }],
  ["全带", { mask_id: "Mok4", layer_id: "LS", low: 0, high: 1 }],
  ["窄带 smoothness 0", { mask_id: "Mok5", layer_id: "LS", low: 0.9, high: 0.95, smoothness: 0 }],
  ["全幅透明层", { mask_id: "Mok6", layer_id: "LT", low: 0.5, high: 1.0 }],
  ["mask_id 空串（服务端照收）", { mask_id: "", layer_id: "LS", low: 0.5, high: 1.0 }],
  ["明度权重（R≠G≠B 的边界色）", { mask_id: "Mok7", layer_id: "LLUMA", low: 0.5, high: 1.0 }],
  ["f32 等值（f64 不等）", { mask_id: "Mok8", layer_id: "LS",
    low: 0.30000000000000004, high: 0.3 }],
];
/** **两边的 `create_mask` 原子（按 mask_id 找 ✗ 日志里最后一条 ✓）**。 */
const maskAtom = async (which, maskId) => {
  const rows = which === "srv" ? (await atomsSrv()).atoms : (await atomsLoc()).atoms;
  for (let i = rows.length - 1; i >= 0; i--) {
    const a = rows[i].atom || rows[i];
    if (a.kind === "create_mask" && a.payload && a.payload.mask_id === maskId) return a;
  }
  return null;
};
/** **取一张遮罩片段并解成 L8 网格 ✓**（服务端走 HTTP GET ⇒ **本地走 `store.getBlob` ✗ 因为本地层只实现 `POST /api/blob` ✓**）。 */
const gridOf = async (which, atom) => {
  const hash = atom && atom.payload && atom.payload.patches && atom.payload.patches[0] && atom.payload.patches[0].blob;
  if (typeof hash !== "string" || !hash) return { error: "没有 patch.blob ⇒ 原子形状不对：" + show(atom && atom.payload) };
  let bytes;
  if (which === "srv") {
    const res = await nativeFetch(`${BASE}/api/blob/${hash}?doc=${encodeURIComponent(SD)}&token=${TOKEN}`);
    if (!res.ok) return { error: "服务端取 blob 失败 " + res.status };
    bytes = Buffer.from(await res.arrayBuffer());
  } else {
    const raw = await storeLib.getBlob(await storeLib.open(), hash);
    if (!raw) return { error: "本地 blob 库里没有这条哈希 ⇒ putBlob 没落地：" + hash };
    bytes = Buffer.from(raw);
  }
  try { return { hash, bytes, img: decodePng(bytes) }; }
  catch (e) { return { hash, bytes, error: "解码失败：" + e.message }; }
};
const LOCAL_EXTRA_KEYS = ["server"];   // **本地独有的回执键 ✗（`server:false` 是 PWA 的诚实标记 ✓）**
/** **本端点自己的契约键 ✓**（**两边都必须给 ✓ 值必须相等 ✓**）。 */
const SHARED_KEYS = ["ok", "seq", "head", "range", "source_layer_id", "coverage_matched_pixels",
                     "coverage_matched_ratio", "coverage_mean", "baked", "note"];
/** **服务端每个写工具都会多给的外层字段 ✓**（**HTTP／日志／渲染层加的 ⇒ 不是本端点的契约 ✓**）
 *   —— **本地给不出`preview`（要缩略图渲染）／`timings`（要服务端计时）✓**，
 *   **口径与 `scripts/tool-pwa-local-write-guards.mjs` 的 `NOISE` 一致 ✓**。
 *   **∴ 仍然逐条断「服务端确实还在给」✗**：哪天外层删了某个字段 ⇒ 下面那条红并指着外层 ✓
 *   （**不是本地偷偷少给 ✓**）。 */
const SERVER_ONLY = ["atom_id", "changeset_id", "created", "dirty_bbox", "dirty_kind", "dirty_tiles",
                     "duplicate", "job_id", "job_status", "opened", "preview", "snapshotted",
                     "suggestions", "timings", "warnings"];
/** **服务端按采样点附加的字段**（**∴ 允许出现、但不要求每案都出现** ✗）（2026-11-05 ✓）
 *   `memory_status` 由 `service.rs` 的 `attach_session_memory_sample` 附加 ✓：
 *     **每 100 次成功提交、或级别相比上次变化时**才带 ✓（注释写在那条函数上 ✓）。
 *   **∴ 它是**采样**✗ ⇒ 放进 `SERVER_ONLY` 会让下面「§B⑥ 服务端确实还在给」偶发红 ✓
 *     （实测：CI run 42018819693 的 shard 3/6 就是这条红的 ✓ —— 同一份代码本机会绿 ✓）。
 *   **∴ 单独一张表** ✓：只声明「它不属于本地契约」✓，不要求出现 ✓
 *     （**哪天真删了**，本判据也不会假装它还在 ✓ —— 那是 `service.rs` 自己的事 ✓）。
 *   **本地给不出**：PWA 没有"会话内存账本"（那量的是**服务端**磁盘原子日志＋渲染保留 ✓）。 */
const SERVER_SAMPLED = ["memory_status"];
/** **`head` 是原子 id ⇒ 两边的 id 空间不同 ✗ 只断「都在」✓**（同 `write-guards` 的 `divergent` 口径 ✓）。 */
const DIVERGENT_KEYS = ["head"];
const seenSrvKeys = new Set();
const grids = {};                      // **`标签 → {srv,loc}` 的网格缓存 ✓ 后面几条要复用 ✓**
for (const [label, args] of OK_CASES) {
  const srv = await callServer("create_range_mask", args);
  const loc = await callLocal("create_range_mask", args);
  check(srv.status === 200 && srv.body && srv.body.ok === true,
    `§B ${label}：服务端没成功（实测 ${show(srv.body && (srv.body.context || srv.body))}）✗ ⇒ 输入没造出来`);
  check(loc.status === 200 && loc.body && loc.body.ok === true,
    `§B ${label}：本地没成功 ✗ ${show(loc.body && (loc.body.reason || loc.body.context))}`);
  if (!srv.body || !loc.body || srv.body.ok !== true || loc.body.ok !== true) continue;
  const sKeys = Object.keys(srv.body), lKeys = Object.keys(loc.body);
  for (const k of sKeys) seenSrvKeys.add(k);
  for (const k of sKeys) {
    check(SHARED_KEYS.includes(k) || SERVER_ONLY.includes(k) || SERVER_SAMPLED.includes(k),
      `§B ${label}：服务端多出一个未登记的键「${k}」✗（值 ${show(srv.body[k])}）⇒ 要么补进本地契约，要么写进 SERVER_ONLY／SERVER_SAMPLED 并说明为什么本地给不出`);
    if (SHARED_KEYS.includes(k)) {
      check(lKeys.includes(k),
        `§B ${label}：本地回执少给契约键「${k}」✗（服务端 ${show(srv.body[k])}）⇒ 虚报少给 ✓`);
    }
  }
  for (const k of lKeys) {
    check(SHARED_KEYS.includes(k) || LOCAL_EXTRA_KEYS.includes(k),
      `§B ${label}：本地多给了未登记的键「${k}」✗ ⇒ 双份口径：要么删，要么在这里承认并说明`);
  }
  check(srv.body.seq === loc.body.seq,
    `§B ${label}：两边写入日志的序号不同 ✗ 服务端 seq ${show(srv.body.seq)}｜本地 seq ${show(loc.body.seq)}`);
  for (const k of SHARED_KEYS) {
    if (k === "ok" || k === "seq" || DIVERGENT_KEYS.includes(k)) continue;
    check(canon(srv.body[k]) === canon(loc.body[k]),
      `§B ${label}：字段「${k}」两边不一致 ✗ 服务端 ${show(srv.body[k])}｜本地 ${show(loc.body[k])}`);
  }
  const aS = await maskAtom("srv", args.mask_id), aL = await maskAtom("loc", args.mask_id);
  check(!!aS && !!aL, `§B ${label}：有一边没写出 create_mask 原子 ✗ 服务端 ${!!aS}｜本地 ${!!aL}`);
  if (aS && aL) {
    check(canon(payloadNoBlob(aS.payload)) === canon(payloadNoBlob(aL.payload)),
      `§B ${label}：create_mask 原子载荷不同 ✗\n     服务端 ${show(canonPayloadShape(aS.payload))}\n     本地     ${show(canonPayloadShape(aL.payload))}`);
    const gS = await gridOf("srv", aS), gL = await gridOf("loc", aL);
    check(!gS.error && !gL.error, `§B ${label}：网格取不出来 ✗ 服务端 ${show(gS.error)}｜本地 ${show(gL.error)}`);
    if (gS.img && gL.img) {
      for (const [which, g] of [["服务端", gS], ["本地", gL]]) {
        const selfHash = "sha256:" + createHash("sha256").update(g.bytes).digest("hex");
        check(g.hash === selfHash,
          `§B ${label}：${which}的 patch.blob 与实际取回的字节对不上 ✗ 原子写 ${g.hash}｜字节算出 ${selfHash}`
          + " ⇒「内容寻址」被骗过 ⇒ 重放时会静默拿到另一张图（形态③）✓");
        const atom = which === "服务端" ? aS : aL;
        const patchBlobs = (atom.payload.patches || []).map((p) => p.blob);
        check(canon((atom.payload.refs && atom.payload.refs.blobs) || []) === canon(patchBlobs),
          `§B ${label}：${which}的 refs.blobs 与 patches[].blob 不是同一批 ✗ ${show(atom.payload.refs)}｜${show(patchBlobs)}`
          + " ⇒ 片段指向的 blob 没进引用集 ⇒ 会被回收（回执说挂上了、画面没遮罩 ✓ 形态③）");
      }
      check(gS.img.channels === 1 && gL.img.channels === 1,
        `§B ${label}：遮罩片段不是**灰度 L8** ✗ 服务端 ${gS.img.channels} 通道｜本地 ${gL.img.channels} 通道`
        + " ⇒ `decode_png_l8` 会**静默跳过**这张 patch（回执说挂上了、画面没遮罩 ✓ 形态③）");
      check(gS.img.width === DOC_W && gS.img.height === DOC_H && gL.img.width === DOC_W && gL.img.height === DOC_H,
        `§B ${label}：网格尺寸不等于文档尺寸 ✗ 服务端 ${gS.img.width}×${gS.img.height}｜本地 ${gL.img.width}×${gL.img.height}（文档 ${DOC_W}×${DOC_H}）`);
      check(gS.img.width === gL.img.width && gS.img.height === gL.img.height,
        `§B ${label}：两边网格几何不同 ✗ ${gS.img.width}×${gS.img.height}｜${gL.img.width}×${gL.img.height}`);
      let diff = 0;
      const n = Math.min(gS.img.data.length, gL.img.data.length);
      for (let i = 0; i < n; i++) if (gS.img.data[i] !== gL.img.data[i]) diff++;
      check(gS.img.data.length === gL.img.data.length && diff === 0,
        `§B ${label}：**烘焙出的遮罩像素不同** ✗ ${diff}/${n} 格不一致 ⇒ 取整／窗口／invert 有一条走岔了 ✓`);
      let off = -1;
      for (let i = 0; i < Math.min(gS.bytes.length, gL.bytes.length); i++) { if (gS.bytes[i] !== gL.bytes[i]) { off = i; break; } }
      console.log(`   · ${label}：网格 ${gS.img.width}×${gS.img.height} 逐字节同=${diff === 0}`
        + `｜PNG 容器 ${gS.bytes.length}/${gL.bytes.length} 字节｜首个不同偏移 ${off}`
        + (off === -1 ? "（容器也相同 ✓）" : "（**zlib FLG／级别差 ⇒ 只算打印，不断言 ✓**）"));
      grids[label] = { srv: gS.img, loc: gL.img, body: { srv: srv.body, loc: loc.body }, args };
      const cells = gS.img.width * gS.img.height;
      for (const [which, img, body] of [["服务端", gS.img, srv.body], ["本地", gL.img, loc.body]]) {
        let matched = 0, sum = 0;
        for (let i = 0; i < img.data.length; i++) { if (img.data[i] > 0) matched++; sum += img.data[i]; }
        check(body.coverage_matched_pixels === matched,
          `§B ${label}：${which}回执的 coverage_matched_pixels 与**它自己**的网格数出来的不等 ✗ `
          + `回执 ${show(body.coverage_matched_pixels)}｜网格实际 ${matched}`
          + (which === "服务端"
            ? "（判据的算法与权威不同 ⇒ 报出来，别把它当成 bug 迁就 ✓）"
            : " ⇒「做了 0 次」冒充「不需要做」的形态⑤ ✓（画面与回执对不上）"));
        check(Math.abs(body.coverage_matched_ratio - matched / cells) < 1e-12,
          `§B ${label}：${which} coverage_matched_ratio ≠ 选中格数 ÷ 总格数 ✗ ${show(body.coverage_matched_ratio)}｜${matched}/${cells}`);
        check(Math.abs(body.coverage_mean - sum / (cells * 255)) < 1e-12,
          `§B ${label}：${which} coverage_mean ≠ 网格均值 ✗ ${show(body.coverage_mean)}｜${sum}/${cells * 255}`);
      }
    }
  }
}
for (const k of SERVER_ONLY) {
  check(seenSrvKeys.has(k),
    `§B：服务端这几案**一次都没给**外层字段「${k}」✗ ⇒ 外层口径变了（或它本来不归这个端点）⇒ 要改的是这条判据＋台账`);
}

{
  const key = "色相带（选不到东西）";
  const g = grids[key];
  if (!g) {
    console.log(`⊘ 不可判：§C 需要的「${key}」那一张没拿到（前提不成立，不是产品问题）`);
  } else {
    check(g.body.srv.coverage_matched_pixels === 0 && g.body.loc.coverage_matched_pixels === 0,
      `§C：两边回执说选到了像素 ✗ 服务端 ${show(g.body.srv.coverage_matched_pixels)}｜本地 ${show(g.body.loc.coverage_matched_pixels)}`
      + " ⇒ 这份输入本不该选到任何东西 ⇒ 判据的输入或权威口径变了 ✓");
    const allZero = (d) => d.every((v) => v === 0);
    check(allZero(g.srv.data) && allZero(g.loc.data),
      `§C：网格不是全 0 ✗ 服务端全 0=${allZero(g.srv.data)}｜本地全 0=${allZero(g.loc.data)}`
      + " ⇒「选不到却画出遮罩」＝静默把整幅文档当成被选中 ✓ 形态③");
  }
}

{
  const key = "明度权重（R≠G≠B 的边界色）";
  const g = grids[key];
  if (!g) {
    console.log(`⊘ 不可判：§C2 需要的「${key}」那一张没拿到（前提不成立，不是产品问题）`);
  } else {
    for (const which of ["srv", "loc"]) {
      const d = g[which].data;
      const mid = d.filter((v) => v > 0 && v < 255).length;
      check(mid === d.length,
        `§C2 ${which === "srv" ? "服务端" : "本地"}：那张「边界色」的网格有 ${d.length - mid}/${d.length} 格落在 0 或 255 ✗`
        + " ⇒ 这条案**没处在软边过渡带里** ⇒「明度权重装反」在它身上量不出来 ⇒ 要改的是判据的输入（不是放宽断言 ✓）");
    }
  }
}

{
  const plain = grids["明度带 0.5–1.0"], inv = grids["明度带 invert"];
  if (!plain || !inv) {
    console.log("⊘ 不可判：§D 需要的两张图没都拿到（前提不成立，不是产品问题）");
  } else {
    for (const which of ["srv", "loc"]) {
      const a = plain[which], b = inv[which];
      let worst = 0;
      for (let i = 0; i < Math.min(a.data.length, b.data.length); i++) {
        const d = Math.abs(a.data[i] + b.data[i] - 255);
        if (d > worst) worst = d;
      }
      check(a.data.length === b.data.length && worst === 0,
        `§D ${which === "srv" ? "服务端" : "本地"}：invert 与原图**不互补** ✗ 最大偏离 ${worst}`
        + " ⇒ invert 没有烤进网格（或烤了两次 ✓ 抵消掉）——形态③：参数被静默忽略 ✓");
    }
  }
}

//   **② 再在上面盖一层不透明矩形 ⇒ 源层的烘焙**不该**变 ✗**（**服务端 `render_region_raw_layer` 只渲那一层 ✓**）
{
  const inked = grids["明度带 0.5–1.0"], blank = grids["全幅透明层"];
  if (inked && blank) {
    for (const which of ["srv", "loc"]) {
      let diff = 0;
      const a = inked[which], b = blank[which];
      for (let i = 0; i < Math.min(a.data.length, b.data.length); i++) if (a.data[i] !== b.data[i]) diff++;
      check(diff > 0,
        `§E ${which === "srv" ? "服务端" : "本地"}：有墨层与透明层烘出**同一张**遮罩 ✗`
        + " ⇒ 图层没筛住（把整幅文档当成这一层 ✓ 形态③）");
    }
  }
  const cover = { layer_id: "LCOVER", name: "顶盖" };
  const s2 = await callServer("create_layer", cover);
  const l2 = await callLocal("create_layer", cover);
  const rectData = rect(0, 0, DOC_W, DOC_H, [0.95, 0.05, 0.05, 1]);
  const s3 = await callServer("draw_shape", { layer_id: "LCOVER", object_id: "O_cover", data: rectData });
  const l3 = await callLocal("draw_shape", { layer_id: "LCOVER", object_id: "O_cover", data: rectData });
  check(s2.body && s2.body.ok === true && l2.body && l2.body.ok === true,
    `⊘ 输入造不出来：§E 的顶盖图层建不出来 ✗ ${show(s2.body && s2.body.context)}｜${show(l2.body && l2.body.reason)}`);
  check(s3.body && s3.body.ok === true && l3.body && l3.body.ok === true,
    `⊘ 输入造不出来：§E 顶盖上的矩形画不上去 ✗ ${show(s3.body && s3.body.context)}｜${show(l3.body && l3.body.reason)}`);
  if (s3.body && s3.body.ok === true && l3.body && l3.body.ok === true) {
    const againS = await callServer("create_range_mask", { mask_id: "Mscope1", layer_id: "LS", low: 0.5, high: 1.0 });
    const againL = await callLocal("create_range_mask", { mask_id: "Mscope1", layer_id: "LS", low: 0.5, high: 1.0 });
    const aS = await maskAtom("srv", "Mscope1"), aL = await maskAtom("loc", "Mscope1");
    const gS = await gridOf("srv", aS), gL = await gridOf("loc", aL);
    if (gS.img && gL.img && inked) {
      const same = (x, y) => x.data.length === y.data.length && x.data.every((v, i) => v === y.data[i]);
      check(same(gS.img, inked.srv),
        "§E：服务端多盖一层后**源层的遮罩变了** ✗ ⇒ 是权威口径变了（单层渲染不再只渲那一层）⇒ 改判据＋台账");
      check(same(gL.img, inked.loc),
        "§E：**本地多盖一层后源层的遮罩变了** ✗ 上面那层被一起渲进来了 ⇒ 走了合成分支 ✓（形态③：静默把别的层算进这一层）");
      check(same(gS.img, gL.img), "§E：加了顶盖之后两边烘出的遮罩不再相同 ✗（上面两条的交叉印证 ✓）");
      check(againS.body.coverage_matched_pixels === againL.body.coverage_matched_pixels,
        `§E：加了顶盖后回执的选中数不等 ✗ 服务端 ${show(againS.body.coverage_matched_pixels)}｜本地 ${show(againL.body.coverage_matched_pixels)}`);
    } else {
      console.log(`⊘ 不可判：§E 的对照网格没拿到（${show(gS.error || gL.error)}）`);
    }
  }
}

// **§F 挂接（`set_property{mask_id}`）✗**：**面板 `commitRangeMask` 走的就是这条路 ✓**。
const attachCases = [
  ["挂接活蒙版", "Mok1", 200, null],
  ["挂接不存在的蒙版", "M_never", 404, "set_property mask_id 引用的实体 M_never 不存在或已删除"],
];
{
  const delS = await callServer("delete_mask", { mask_id: "Mok4" });
  const delL = await callLocal("delete_mask", { mask_id: "Mok4" });
  check(delS.body && delS.body.ok === true && delL.body && delL.body.ok === true,
    `⊘ 输入造不出来：§F 需要的「已删蒙版」没删掉 ✗ ${show(delS.body && delS.body.context)}｜${show(delL.body && delL.body.reason)}`);
  attachCases.push(["挂接已删除的蒙版", "Mok4", 404, "set_property mask_id 引用的实体 Mok4 不存在或已删除"]);
}
for (const [label, value, status, detail] of attachCases) {
  const beforeL = (await atomsLoc()).atoms.length;
  const srv = await callServer("set_property", { layer_id: "LS", key: "mask_id", value });
  const loc = await callLocal("set_property", { layer_id: "LS", key: "mask_id", value });
  check(srv.status === status, `§F ${label}：服务端不是 ${status}（实测 ${srv.status}）✗ ⇒ 权威口径变了 ⇒ 改判据＋台账`);
  check(srv.status === loc.status, `§F ${label}：状态不同 ✗ 服务端 ${srv.status}｜本地 ${loc.status}`);
  const sDetail = srv.body && srv.body.context && srv.body.context.detail;
  const lDetail = loc.body && loc.body.context && loc.body.context.detail;
  if (detail !== null) check(sDetail === detail, `§F ${label}：服务端文案变了 ✗ 实测 ${show(sDetail)}`);
  check(lDetail === sDetail, `§F ${label}：错误文案不同 ✗ 服务端 ${show(sDetail)}｜本地 ${show(lDetail)}`);
  const sCtx = Object.keys((srv.body && srv.body.context) || {}).sort().join(",");
  const lCtx = Object.keys((loc.body && loc.body.context) || {}).sort().join(",");
  check(sCtx === lCtx,
    `§F ${label}：context 键集不同 ✗ 服务端 [${sCtx}]｜本地 [${lCtx}]`
    + "（**服务端 `log.rs:378` 的 `with_atom` 会带 `atom_id` ✓ 本地少了就是虚报少给 ✓**）");
  if (status === 404) {
    const afterL = (await atomsLoc()).atoms.length;
    check(afterL === beforeL, `§F ${label}：本地挂接被拒却写了原子 ✗ ${beforeL}⇒${afterL}`);
  }
}
{
  const lastSet = async (which) => {
    const rows = which === "srv" ? (await atomsSrv()).atoms : (await atomsLoc()).atoms;
    for (let i = rows.length - 1; i >= 0; i--) {
      const a = rows[i].atom || rows[i];
      if (a.kind === "set_property" && a.payload && a.payload.key === "mask_id") return a.payload;
    }
    return null;
  };
  const pS = await lastSet("srv"), pL = await lastSet("loc");
  check(!!pS && !!pL && canon(pS) === canon(pL),
    `§F：两边最后一条 mask_id 挂接原子不同 ✗ 服务端 ${show(pS)}｜本地 ${show(pL)}`
    + " ⇒ 回执都 ok 而挂的东西不一样＝形态③ ✓");
}

console.log("\n### 已知分叉（不断言，只登记）");
console.log("   · **PNG 容器字节**：服务端 `miniz_oxide` level 7 vs 浏览器 `CompressionStream("
  + "deflate)` 缺省级别 ⇒ **同一张网格两条流**✓ 实测首个不同偏移 = 42（zlib 的 FLG）⇒"
  + " **本判据比的是解出的像素 ✓ 容器只打印**（**blob 哈希因此两边不同 ⇒ 也不断言 ✓**）");
console.log("   · **内存预算闸（`resource_exhausted` ⇒ 503）本地不可达**✓：本地画布上限 16384 像素 ⇒"
  + " 估算最大 1280 MB < 缺省预算 2048 MB ✓ 而浏览器里没有 `YANSHI_DOC_MEMORY_BUDGET_MB` ⇒"
  + " **那条分支在本地是死路 ⇒ 判据不编造输入去触发它 ✓**（服务端侧同一句话由 `tool-*` 判据与服务端单测守着 ✓）");
console.log("   · **`update_layer{patch:{mask_id:…}}` 那条拒绝仍少 `context.atom_id`**✗（**它逐键组原子 ⇒"
  + " 守卫跑在封套之前 ✓**）：`log.rs:378` 带 `with_atom` ⇒ 已记进台账；"
  + "**`set_property` 端点（面板挂接的主路径）已补齐 ✓ 上面 §F 在断它 ✓**");

if (bad.length) {
  console.log(`\n✗ ${bad.length} 条断言不满足（本案数：错误 ${ERR_CASES.length}＋成功 ${OK_CASES.length}＋挂接 ${attachCases.length}）：`);
  for (const line of bad) console.log("  ✗ " + line);
  process.exit(1);
}
console.log(`\n✓ create_range_mask 本地／服务端逐像素与逐键同（错误 ${ERR_CASES.length} 案＋成功 ${OK_CASES.length} 案＋挂接 ${attachCases.length} 案）`);
