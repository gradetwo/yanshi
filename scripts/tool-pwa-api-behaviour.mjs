#!/usr/bin/env node
//
//
//   ⑥ `get_document` 报 `preview_state=pending` ＋ 后端 ＋ 原因 ✓；
//
installUncaughtGuard();
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
import { pathToFileURL } from "node:url";

const { makeIndexedDB } = await import(pathToFileURL(process.cwd() + "/scripts/lib/pwa-node-stub.mjs").href);

const calls = [];
const stub = (name, value) =>
  Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
stub("indexedDB", makeIndexedDB());
// The fetch override resolves relative paths against location.href, so the stub needs
// it as well as origin (its absence surfaced as ERR_INVALID_URL on "[object Object]").
stub("location", {
  origin: "https://yanshi-online.wangda.today",
  href: "https://yanshi-online.wangda.today/",
});
stub("navigator", { gpu: undefined });   // **∴ 模拟「无 WebGPU」⇒ 后端应为 cpu ✓**
stub("window", {
  fetch: (input) => { calls.push(String(input.url ?? input)); return Promise.resolve(new Response("{}", { status: 200 })); },
});

const base = pathToFileURL(`${process.cwd()}/web/`).href;
const { installLocalApi, makeLocalApi, LOCAL_IMPLEMENTED } = await import(base + "api-local.js");
const { open, putBlob } = await import(base + "store.js");

const db = await open();
const local = await makeLocalApi(db);
const bad = [];
const check = (c, m) => { if (!c) bad.push(m); };
const call = (path, init = {}) => local(new Request(`https://x${path}?doc=d1`, { method: init.method ?? "GET", ...init }));
const callDoc = (d, path, init = {}) => local(new Request(`https://x${path}?doc=${d}`, { method: init.method ?? "GET", ...init }));

await window.fetch({ url: "/wasm/yanshi_wasm.js" });
check(calls.some((u) => u.includes("/wasm/")), "静态资源未走原 fetch ✗");

const created = await (await call("/api/documents", { method: "POST", body: JSON.stringify({ doc_id: "d1", width: 800, height: 600 }) })).json();
check(created.ok === true && created.server === false, `创建文档失败 ✗：${JSON.stringify(created)}`);
await call("/api/atoms", { method: "POST", body: JSON.stringify({ kind: "create_layer", layer_id: "L0", name: "图" }) });
const atoms = await (await call("/api/atoms")).json();
check(atoms.count >= 2, `原子写入后读回数量应 ≥ 2 ✗（实测 ${atoms.count}）`);
const layers = await (await call("/api/tools/list_layers")).json();
check(layers.layers.some((l) => l.layer_id === "L0"),
  `list_layers 未从前端读的字段（layer_id）给出 L0 ✗：${JSON.stringify(layers)}`);
check(layers.derived_from === "atoms", "list_layers 未标明由原子推导 ✗");
const gd = await (await call("/api/tools/get_document")).json();
check(gd.width === 800 && gd.height === 600, `get_document 尺寸应取自创建原子 ✗（实测 ${gd.width}×${gd.height}）`);
check(gd.preview_state === "pending", `get_document 的 preview_state 应为 pending ✗（实测 ${gd.preview_state}）`);
check(gd.render_backend === "cpu", `无 WebGPU 时后端应为 cpu ✗（实测 ${gd.render_backend}）`);
check(gd.gpu_adapter_note === "host_has_no_webgpu", `应报 GPU 不可用原因 ✗（实测 ${gd.gpu_adapter_note}）`);

const rrRaw = await call("/api/tools/render_region", { method: "POST" });
const rrType = rrRaw.headers.get("content-type") || "";
if (rrType.startsWith("image/png")) {
  const bytes = (await rrRaw.arrayBuffer()).byteLength;
  check(bytes > 0, `快照路径应给出非空 PNG ✗（实测 ${bytes} 字节）`);
  console.log(`  快照路径给出真 PNG ✓（${bytes} 字节 ✓）`);
} else {
  const rr = await rrRaw.json();
  check(rr && rr.error === "needs_render", `内核不可用时应如实报 needs_render ✗（实测 ${JSON.stringify(rr).slice(0, 80)}）`);
  check(!!rr.reason && rr.reason.length > 4, `needs_render 应给出可读原因 ✗（实测 ${rr.reason}）`);
  console.log("  内核不可用 ⇒ 如实 needs_render ＋ 原因 ✓");
}

const wrapped = (() => { installLocalApi({ local }); return window.fetch; })();
// **∴ 用一个**确实仍未实现**的端点 ✗**（**`render_region` 已有快照分支 ✓ ⇒ 不再是 501 ✓**）。
//     ```js
//     const health = await (await fetch("/health")).json();
//     if (!health.wasm) throw new Error("服务端未启用（--no-wasm 或产物缺失）");
//     ```
// /health is answered by the fetch override, not by the dispatcher, so call it the way
// the page does (through the installed override) rather than through `local` directly.
// An absolute url is required here: the override builds a Request from it, and node
// (unlike a browser) rejects a relative one with ERR_INVALID_URL.
const healthRes = await window.fetch("https://yanshi-online.wangda.today/health");
const healthBody = await healthRes.json();
check(healthBody.wasm === true,
  "本地层 /health 必须声明 wasm:true（否则 viewer 的 initWasm 拒绝预热内核）（实测 " +
  JSON.stringify(healthBody).slice(0, 140) + "）");
check(healthBody.server === false,
  "本地层 /health 必须声明 server:false（如实：本部署没有服务端）（实测 " +
  String(healthBody.server) + "）");
console.log("    `/health` ⇒ wasm=" + healthBody.wasm + "｜server=" + healthBody.server +
  "｜backend=" + healthBody.render_backend);

const pngBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4]);
const blobRes = await local(
  new Request("https://x/api/blob?doc=d1&token=local", {
    method: "POST",
    headers: { "content-type": "image/x-yanshi-raw" },
    body: pngBytes,
  }),
);
const blobBody = await blobRes.json();
//     （**∴ 而是** `endpoint_not_local` ✓）⇒ **∴ 于是** a／b **都不成立** ⇒ **∴ 必红 ✓**** ✓✓
const blobOk = blobRes.status === 200 && blobBody.ok === true &&
  String(blobBody.blob_hash || "").indexOf("sha256:") === 0 && blobBody.size === pngBytes.length;
const blobHonest = blobRes.status === 501 && blobBody.error === "kernel_unavailable" &&
  String(blobBody.reason || "").length > 0 && blobBody.endpoint === "/api/blob";
check(blobOk || blobHonest,
  "`/api/blob` 应「成功」或「如实 501（kernel_unavailable ＋ 原因）」（实测 " + blobRes.status + " " +
  JSON.stringify(blobBody).slice(0, 140) + "）");
check(!(blobRes.status === 501 && blobBody.error === "endpoint_not_local"),
  "`/api/blob` 不能落到「未实现端点」分支 ⇒ 说明分支不存在（实测 " + JSON.stringify(blobBody).slice(0, 120) + "）");
console.log("    `/api/blob` ⇒ " + (blobOk ? "内核可用 ⇒ 200 ＋ sha256 hash ✓" : "内核不可用 ⇒ 如实 501 ＋ 原因 ✓"));
//       ⇒ **★ 但**绝不可以**是 `endpoint_not_local` ✗**（**∴ 那**说明**归一化失效 ✓）** ✓✓
const slashRes = await local(
  new Request("https://x/api/blob/?doc=d1&token=local", {
    method: "POST",
    headers: { "content-type": "image/x-yanshi-raw" },
    body: pngBytes,
  }),
);
const slashBody = await slashRes.json();
check(slashBody.error !== "endpoint_not_local",
  "带尾斜杠的 /api/blob/ 必须被同一分支处理，而不是落到未实现（实测 " +
  JSON.stringify(slashBody).slice(0, 120) + "）");
check(slashRes.status === 200 || slashBody.error === "kernel_unavailable",
  "带尾斜杠的 /api/blob/ 应成功或如实报内核不可用（实测 " + slashRes.status + "）");
console.log("    `/api/blob/`（尾斜杠）⇒ " +
  (slashRes.status === 200 ? "200 ＋ 已处理 ✓" : "501 ＋ " + slashBody.error + "（被同一分支处理 ✓）"));

console.log("    `/api/blob` 二进制上传 ✓：" + JSON.stringify(blobBody).slice(0, 110));

const un = await wrapped("https://x/api/effects?doc=d1", { method: "POST", body: "{}" });
check(un.status === 501, `未实现端点应返回 501 ✗（实测 ${un.status}）`);
const unBody = await un.json();
check(unBody.error === "not_implemented_locally", `未实现端点的 error 字段不对 ✗：${JSON.stringify(unBody)}`);
check(!!unBody.endpoint && unBody.endpoint.includes("effects"), "未实现端点应报出端点名 ✗");
check(!!unBody.reason, "未实现端点应报出原因 ✗");
const { writeSnapshot, readSnapshot, FORMAT_VERSION, tx: stx, wrap: swrap } = await import(base + "store.js");
const snapBytes = new Uint8Array([1, 2, 3, 4]);
const headD1 = (await swrap(stx(db, "docs", "readonly").get("d1")))?.seq ?? 0;
const wOk = await writeSnapshot(db, "d1", headD1, { bytes: snapBytes });
check(wOk === true, `writeSnapshot 序号匹配 head(${headD1}) 应返回 true ✗（实测 ${wOk}）`);
check(!!(await readSnapshot(db, "d1", headD1)), "序号匹配时应能读到快照 ✗");
check((await readSnapshot(db, "d1", headD1 + 1)) === null,
  "序号**不**匹配时**必须**返回 null ✗（**∴ 否则就是拿旧图冒充 ✗**）");
const staleSeq = headD1;
const c2 = await call("/api/atoms", { method: "POST",
  body: JSON.stringify({ kind: "create_layer", layer_id: "L9", name: "顶高序号" }) });
check(c2.ok === true, "追加原子应成功（制造 head 前进 ✗）");
const headAdvanced = (await swrap(stx(db, "docs", "readonly").get("d1")))?.seq ?? 0;
check(headAdvanced === staleSeq + 1, `head 应前进到 ${staleSeq + 1} ✗（实测 ${headAdvanced}）`);
const wStale = await writeSnapshot(db, "d1", staleSeq, { bytes: new Uint8Array([9, 9, 9, 9]) });
check(wStale === false, `陈旧序号(${staleSeq}) 覆写必须被拒、返回 false ✗（实测 ${wStale}）`);
const metaAfter = await swrap(stx(db, "docs", "readonly").get("d1"));
check((metaAfter?.seq ?? 0) === headAdvanced,
  `陈旧 writeSnapshot 不得把 meta.seq 拖回 ${staleSeq} ✗（实测 ${metaAfter?.seq}）`);
console.log(`  快照：序号匹配 ⇒ 写✓读✓｜序号不匹配 ⇒ null ✓｜陈旧写 ⇒ 被拒且不动 head ✓（format=${FORMAT_VERSION}）`);

check(LOCAL_IMPLEMENTED >= 5, `声明实现数应 ≥ 5 ✗（实测 ${LOCAL_IMPLEMENTED}）`);

console.log(`  实际调用通过 ✓：创建 ✓｜原子 ${atoms.count} 条 ✓｜层 ${layers.count} 个 ✓｜`
  + `get_document ${gd.width}×${gd.height} pending ✓｜后端 ${gd.render_backend} ✓｜未实现端点 501 ✓`);
console.log(`  LOCAL_IMPLEMENTED = ${LOCAL_IMPLEMENTED} ✓`);
//     `endpoint_not_local` ✓（**∴ 且**要么 200 ✗，要么**如实** `kernel_unavailable` ✓）** ✓✓
//     （**∴ 它**会退回 `endpoint_not_local` ✓）** ✓✓
const strokeRes = await call("/api/tools/draw_stroke", {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({
    layer_id: "L0",
    data: { points: [[2, 2], [12, 12]], size: 8, color: [0, 0, 0, 1] },
  }),
});
const strokeBody = await strokeRes.json().catch(() => ({}));
const strokeErr = String((strokeBody && strokeBody.error) || "");
check(strokeErr !== "endpoint_not_local" && strokeErr !== "not_implemented_locally",
  "draw_stroke 必须在本地层有映射（否则前端每一笔都失败：用户报告的 P0；实测 error=" + strokeErr + "）");
check(strokeRes.status === 200 || String((strokeBody && strokeBody.reason) || "").length > 0,
  "draw_stroke 失败时必须说出原因（不许静默；实测 " + strokeRes.status + "／" +
    JSON.stringify(strokeBody).slice(0, 120) + "）");
console.log("  本地层 draw_stroke ⇒ " + strokeRes.status + "｜error=" + (strokeErr || "(无)"));

const uploadB64 = (typeof Buffer !== "undefined")
  ? Buffer.from([0x89, 0x50, 0x4e, 0x47, 1, 2, 3, 4]).toString("base64")
  : "qgBOQQECA4"; // 一段合法 PNG 头的 base64
const iaRes = await call("/api/tools/import_asset", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "texture", name: "__no_such_texture_local__", data_base64: uploadB64 }),
});
const iaBody = await iaRes.json().catch(() => ({}));
const iaErr = String((iaBody && iaBody.error) || "");
check(iaErr !== "asset_not_found",
  "import_asset{texture} 带着 data_base64 时不许报 asset_not_found ⇒ 那说明它忽略了上传字节、去随包里找同名文件（用户上传被丢弃；实测 " +
  iaRes.status + "／" + JSON.stringify(iaBody).slice(0, 140) + "）");
// **∴ 且**它**必须是被映射的端点**✓**（**不许** endpoint_not_local／not_implemented_locally 对 texture ✓）**
check(iaErr !== "endpoint_not_local" && iaErr !== "not_implemented_locally",
  "import_asset{texture} 必须在本地层有实现分支（实测 error=" + iaErr + "）");
const iaBrush = await (await call("/api/tools/import_asset", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "brush", name: "x.myb", data_base64: uploadB64 }),
})).json();
check(iaBrush.error === "not_implemented_locally",
  "import_asset{brush} 必须如实 501（本地该类是随包静态资源；实测 " + JSON.stringify(iaBrush).slice(0, 120) + "）");
console.log("  本地层 import_asset{texture,data_base64} ⇒ " + iaRes.status + "｜error=" + (iaErr || "(无)") +
  "｜{brush} error=" + String(iaBrush.error || ""));

const IMG_HASH = "sha256:" + "ab".repeat(32);
await putBlob(db, IMG_HASH, Array.from([1, 2, 3, 4]));   // 4 字节占位（getBlob 只按字符串键取 ✓）
const iiRes = await call("/api/tools/import_image", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ layer_id: "L0", bitmap: { blob_hash: IMG_HASH, mime_type: "image/x-yanshi-raw", size: 4 },
                         region: { x: 5, y: 7, w: 4, h: 4 } }),
});
const iiBody = await iiRes.json().catch(() => ({}));
check(iiBody.ok === true,
  "import_image 用规范形状（bitmap.blob_hash＋region）必须成功，不能再报 missing_blob_hash（那说明读错了键、离线导入图片整条路坏；实测 " +
  iiRes.status + "／" + JSON.stringify(iiBody).slice(0, 140) + "）");
check(iiBody.width === 4 && iiBody.height === 4 && iiBody.x === 5 && iiBody.y === 7,
  "import_image 的落点/尺寸必须取自 region（不许退回 0/缺省；实测 " +
  JSON.stringify({ x: iiBody.x, y: iiBody.y, w: iiBody.width, h: iiBody.height }) + "）");
const iiNoSize = await (await call("/api/tools/import_image", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ layer_id: "L0", bitmap: { blob_hash: IMG_HASH }, region: { x: 0, y: 0, w: 0, h: 0 } }),
})).json();
check(iiNoSize.error === "missing_bitmap_size",
  "import_image 缺位图尺寸必须报 missing_bitmap_size（否则净荷无 region/宽高 ⇒ 渲染器 parse_raster_patch 跳过 ⇒ 画面什么都不出；实测 " +
  JSON.stringify(iiNoSize).slice(0, 120) + "）");
const iiNoBlob = await (await call("/api/tools/import_image", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ layer_id: "L0", bitmap: { blob_hash: "sha256:" + "cd".repeat(32) }, region: { x: 0, y: 0, w: 2, h: 2 } }),
})).json();
check(iiNoBlob.error === "reference_not_found" &&
  /^原子 \S+ 引用的 blob 尚未上传（违反提交顺序协议）$/.test(String(iiNoBlob.reason || "")),
  "import_image 规范形状＋库中无此 blob ⇒ 应报服务端那句「原子 ⟨id⟩ 引用的 blob 尚未上传（违反提交顺序协议）」" +
  "（报 missing_blob_hash 说明没读到 bitmap.blob_hash；报 blob_not_found 说明本地旧文案没跟齐 validate_blobs 顺序；实测 " +
  JSON.stringify(iiNoBlob).slice(0, 160) + "）");
console.log("  本地层 import_image{规范形状} ⇒ " + iiRes.status + "｜ok=" + iiBody.ok +
  "｜落点/尺寸=(" + iiBody.x + "," + iiBody.y + "," + iiBody.width + "," + iiBody.height + ")");

const rsNoArgs = await (await call("/api/tools/resample", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ object_id: iiBody.object_id }),
})).json();
check(rsNoArgs.ok !== true && /width 与 height，或 scale/.test(String(rsNoArgs.reason || "")),
  "resample 二者都不给必须报参数错（旧代码会静默按原尺寸重采样、冒充成功，或落到浏览器环境的 501；实测 " +
  JSON.stringify(rsNoArgs).slice(0, 150) + "）");
const rsBadScale = await (await call("/api/tools/resample", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ object_id: iiBody.object_id, scale: 0 }),
})).json();
check(rsBadScale.ok !== true && /scale 必须是正数/.test(String(rsBadScale.reason || "")),
  "resample scale<=0 必须报「scale 必须是正数」（旧代码整个丢掉 scale ⇒ 无此校验；实测 " +
  JSON.stringify(rsBadScale).slice(0, 120) + "）");
console.log("  本地层 resample{无尺寸} ⇒ " + (rsNoArgs.error || "(ok)") + "｜resample{scale:0} ⇒ " + (rsBadScale.error || "(ok)"));

await call("/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "LZ", name: "过滤层" }) });
const jpost = (p, o) => call(p, { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify(o) }).then((r) => r.json());
const objA = await jpost("/api/tools/import_image", { layer_id: "LZ", bitmap: { blob_hash: IMG_HASH, mime_type: "image/x-yanshi-raw", size: 4 }, region: { x: 0, y: 0, w: 2, h: 2 } });
const objB = await jpost("/api/tools/import_image", { layer_id: "LZ", bitmap: { blob_hash: IMG_HASH, mime_type: "image/x-yanshi-raw", size: 4 }, region: { x: 4, y: 4, w: 2, h: 2 } });
const shapeC = await jpost("/api/tools/draw_shape", { layer_id: "LZ", data: { geometry: "rect" } });  // 证泛化：非 create_object／非 import_image 建的对象
await jpost("/api/tools/update_object", { object_id: objA.object_id, patch: { visible: false } });     // A：隐藏
await jpost("/api/tools/delete_object", { object_id: objB.object_id });                                // B：删除
const lzAll = await jpost("/api/tools/list_objects", { layer_id: "LZ", include_hidden: true });
const lzVis = await jpost("/api/tools/list_objects", { layer_id: "LZ" });                              // 缺省＝不含隐藏
const has = (lst, id) => (lst.objects || []).some((o) => o.object_id === id);
const countOf = (lst, id) => (lst.objects || []).filter((o) => o.object_id === id).length;
// ① 折叠器认全「建对象原子」：draw_shape 对象 get_object 找得到
const gotShape = await jpost("/api/tools/get_object", { object_id: shapeC.object_id });
check(gotShape.ok === true && gotShape.object_id === shapeC.object_id,
  "draw_shape 建的对象必须能被 get_object 找到（旧折叠器只认 create_object/import_image ⇒ 手画图形 get_object 报不存在；实测 " +
  JSON.stringify(gotShape).slice(0, 150) + "）");
// ② 滤层：LZ 的列表不许混进别的层（L0 上的 ⑦c 导入图 iiBody.object_id）
check(Array.isArray(lzAll.objects) && !has(lzAll, iiBody.object_id),
  "list_objects{layer_id:LZ} 不许含其它层对象（旧不滤 layer_id ⇒ 跨层 ⇒ moveCheckedObjectZ 拼的 order 与该层集合不符⇒ reorder 被打回；实测 " +
  JSON.stringify(lzAll).slice(0, 160) + "）");
check(countOf(lzAll, objA.object_id) === 1,
  "list_objects 每对象只数一次（旧逐原子 push ⇒ A 有 create+update 两条 ⇒ 出现两遍；实测 A 出现 " +
  countOf(lzAll, objA.object_id) + " 次）");
// ④ 剔删除：B 被 delete_object 后不许出现（照服务端 alive_objects）
check(!has(lzAll, objB.object_id),
  "list_objects 必须剔除已删除(tombstone)的对象（旧不过滤；实测 " + JSON.stringify(lzAll).slice(0, 160) + "）");
// ⑤ 滤可见：缺省排除隐藏 A、保留可见 C（不许把过滤做成恒空）
check(!has(lzVis, objA.object_id),
  "list_objects 缺省必须排除不可见对象（A 设了 visible:false；服务端缺省 include_hidden=false；旧不滤 ⇒ pickObjectAt 拾到看不见的；实测 " +
  JSON.stringify(lzVis).slice(0, 160) + "）");
check(has(lzVis, shapeC.object_id),
  "list_objects 缺省必须含可见对象 C（证明过滤不是恒空；实测 " + JSON.stringify(lzVis).slice(0, 160) + "）");
console.log("  本地层 list_objects：draw_shape 可 get_object ✓｜滤层/去重/剔删除/滤可见 ✓（LZ 含隐藏=" +
  lzAll.count + "｜仅可见=" + lzVis.count + "）");

await call("/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "LD", name: "复制层" }) });
const onlyShape = await jpost("/api/tools/draw_shape", { layer_id: "LD", data: { geometry: "rect" } });  // 该层唯一的非 create_object／非 import_image 对象
const dup = await jpost("/api/tools/duplicate_layer", { layer_id: "LD" });
check(dup.ok === true && dup.objects === 1,
  "duplicate_layer 必须复制该层的 draw_shape 对象（旧 inline 只列 create_object/import_image ⇒ 复制图层时图形被整个丢掉、还冒充成功；实测 " +
  JSON.stringify(dup).slice(0, 160) + "）");
const nlList = await jpost("/api/tools/list_objects", { layer_id: dup.layer_id, include_hidden: true });
const nlObj = (nlList.objects || [])[0] || {};
check(nlList.ok === true && (nlList.objects || []).length === 1 &&
      typeof nlObj.object_id === "string" && nlObj.object_id !== onlyShape.object_id,
  "duplicate_layer 后副本层必须能列出 1 个、且 object_id 是新的（共享 blob、独立对象 id；旧复制漏掉图形 ⇒ 这里会是 0 个；实测 " +
  JSON.stringify(nlList).slice(0, 200) + "）");
console.log("  本地层 duplicate_layer：draw_shape 复制=" + dup.objects + "｜副本层对象数=" + (nlList.count ?? 0) +
  "｜副本 id 全新=" + (nlObj.object_id !== onlyShape.object_id) + " ✓");

await call("/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "LS", name: "状态层" }) });
const gImp = await jpost("/api/tools/import_image", { layer_id: "LS", bitmap: { blob_hash: IMG_HASH, mime_type: "image/x-yanshi-raw", size: 4 }, region: { x: 0, y: 0, w: 2, h: 2 } });
const gShape = await jpost("/api/tools/draw_shape", { layer_id: "LS", data: { geometry: "rect" } });
await jpost("/api/tools/draw_shape", { layer_id: "LS", object_id: gShape.object_id, data: { geometry: "ellipse" } });
const gstate = await jpost("/api/tools/get_state", { include_objects: true, include_hidden: true });
const gids = (gstate.objects || []).map((o) => o.object_id);
check(gstate.ok === true && gids.includes(gShape.object_id) && gids.includes(gImp.object_id),
  "get_state{include_objects} 必须列出非 create_object 建的对象（旧 p2cState 种子只 create_object ⇒ 手画图/导入图从 get_state/list_documents/collect_diagnostics 漏掉；实测 " +
  JSON.stringify(gstate).slice(0, 180) + "）");
check(gids.length === new Set(gids).size,
  "get_state 对象表必须按 object_id 去重（对同一对象发两条建对象原子 ⇒ 不去重则出现两遍 ⇒ list_documents/collect_diagnostics 计数虚高；实测重复=" + (gids.length - new Set(gids).size) + "）");
console.log("  本地层 get_state：draw_shape/import_image 均列出 ✓｜去重 ✓（全档对象数=" + gids.length + "）");

//     `create_layer → draw_shape → update_object{visible:false} → delete_object → restore_object` 之后：
const hDoc = "dh_" + Date.now().toString(36);
const hjpost = (p, o) => callDoc(hDoc, p, { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify(o) }).then((r) => r.json());
await callDoc(hDoc, "/api/documents", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: hDoc, width: 320, height: 240 }) });
await callDoc(hDoc, "/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "LT", name: "历史层" }) });
const hShape = await hjpost("/api/tools/draw_shape", { layer_id: "LT", data: { geometry: { kind: "rect", bbox: { x: 1, y: 1, width: 8, height: 8 } } } });
await hjpost("/api/tools/update_object", { object_id: hShape.object_id, patch: { visible: false } });
await hjpost("/api/tools/delete_object", { object_id: hShape.object_id });
const hRestore = await hjpost("/api/tools/restore_object", { object_id: hShape.object_id });
check(hRestore.ok === true && hRestore.restored === true, `restore 应先复活对象（实测 ${JSON.stringify(hRestore).slice(0, 140)}）`);
const hStatus0 = await hjpost("/api/tools/get_undo_status", {});
check(hStatus0.undoable_gestures === 1 && hStatus0.redoable_gestures === 0,
  `独立文档里 restore 之后应「可撤 1／可重做 0」（实测 ${hStatus0.undoable_gestures}/${hStatus0.redoable_gestures}）`);
const hUndo1 = await hjpost("/api/tools/undo_last", {});
const hSeq1 = (hUndo1.undone || []).map((x) => x.kind);
check(hUndo1.ok === true && JSON.stringify(hSeq1) === JSON.stringify(["tombstone", "set_property", "draw_shape"])
    && hUndo1.gestures_undone === 1,
  `undo_last 必须把**活着对象**的全部原子（含 tombstone 本身、从新到旧）整笔撤掉 —— 旧本地按「每原子最新动作」跳过 restore 过的 tombstone ⇒ 只撤半笔（实测 kinds=${JSON.stringify(hSeq1)}）`);
const hStatus1 = await hjpost("/api/tools/get_undo_status", {});
check(hStatus1.remaining_gestures === hStatus1.undoable_gestures
    && hStatus1.undoable_gestures === 0 && hStatus1.redoable_gestures === 1,
  `撤完整笔后：remaining 与 undoable 同源 ✓、可撤归零 ✓、可重做=1 ✓（实测 ${hStatus1.remaining_gestures}/${hStatus1.undoable_gestures}/${hStatus1.redoable_gestures}）`);
const hObjAfterUndo = await hjpost("/api/tools/get_object", { object_id: hShape.object_id });
const hListAfterUndo = await hjpost("/api/tools/list_objects", {});
check(hObjAfterUndo.deleted === false && hObjAfterUndo.deleted_by === null && hListAfterUndo.count === 0,
  `撤掉创建原子的对象：本地 get_object 的 deleted/deleted_by 只看**生效的** tombstone（undo 撤了它 ⇒ 都为空 ✓），但 list_objects 必须按状态事实把它剔掉（实测 deleted=${hObjAfterUndo.deleted}／deleted_by=${hObjAfterUndo.deleted_by}／count=${hListAfterUndo.count}）`);
const hRedo1 = await hjpost("/api/tools/redo_last", {});
const hRedoIds = (hRedo1.redone || []).map((x) => x.atom_id);
const hUndoIds = (hUndo1.undone || []).map((x) => x.atom_id);
check(hRedo1.ok === true && JSON.stringify(hRedoIds) === JSON.stringify(hUndoIds),
  `redo 必须**按同一顺序整笔重做** undo 撤掉的那组原子（实测 redone=${JSON.stringify(hRedoIds)} vs undone=${JSON.stringify(hUndoIds)}）`);
const hObjAfterRedo = await hjpost("/api/tools/get_object", { object_id: hShape.object_id });
const hListAfterRedo = await hjpost("/api/tools/list_objects", {});
check(hObjAfterRedo.found !== false && hObjAfterRedo.deleted === true
    && hObjAfterRedo.deleted_by === (hUndo1.undone[0] || {}).atom_id && hListAfterRedo.count === 0,
  `redo 之后对象必须「创建仍在、死因是 tombstone」（deleted=true 且 deleted_by=undo 撤的第一条 tombstone ✓ 与服务端 get_object after redo 的 created_by+deleted_by 同形 ✓；若 reapply 被误登记成 revert ⇒ tombstone 反被判抑制 ⇒ deleted=false ✗；实测 deleted=${hObjAfterRedo.deleted}／deleted_by=${hObjAfterRedo.deleted_by}／count=${hListAfterRedo.count}）`);
const hStatus2 = await hjpost("/api/tools/get_undo_status", {});
check(hStatus2.remaining_gestures === hStatus2.undoable_gestures
    && hStatus2.undoable_gestures === 0 && hStatus2.redoable_gestures === 1,
  `redo 重做的是**整组**（含 tombstone）⇒ 对象又死了 ⇒ undoable=0／redoable=1 ✓（与服务端实测同数 ✓：status#2 remaining=0／ignored=11；实测 ${hStatus2.remaining_gestures}/${hStatus2.undoable_gestures}/${hStatus2.redoable_gestures}）`);
const hUndo2 = await hjpost("/api/tools/undo_last", {});
check(hUndo2.ok === true && (hUndo2.undone || []).length === 0 && typeof hUndo2.message === "string",
  `redo 后对象是死的 ⇒ 不是 undo 候选 ⇒ undo_last#2 必须**空手且如实报**（ok:true + message ✓ 不许静默 ✓——与服务端实测一致 ✓；实测 undone=${JSON.stringify((hUndo2.undone || []).map((x) => x.kind))} message=${JSON.stringify(hUndo2.message)}`);
console.log("  本地层 undo/redo（独立文档 " + hDoc + "）：候选=对象存活 ✓｜tombstone 整笔撤 ✓｜reapply 覆盖 revert ✓（撤 " +
  hUndo1.undone_count + " 条 ⇒ 重做 " + hRedo1.redone_count + " 条 ⇒ 再撤 " + hUndo2.undone_count + " 条 ✓）");
//   真机报告 P0 #2 ——「想撤销时调 `undo` 拿到未知工具」是**按钮按下去画什么都不动**的静默家族 ✓。
const haDoc = "ha_" + Date.now().toString(36);
const hapost = (p, o) => callDoc(haDoc, p, { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify(o) }).then((r) => r.json());
await callDoc(haDoc, "/api/documents", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: haDoc, width: 320, height: 240 }) });
await callDoc(haDoc, "/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "LA", name: "别名层" }) });
const haShape = await hapost("/api/tools/draw_shape", { layer_id: "LA", data: { geometry: { kind: "rect", bbox: { x: 2, y: 2, width: 6, height: 6 } } } });
const haUndo = await hapost("/api/tools/undo", { scope: "paint" }).catch((e) => ({ ok: false, crashed: String(e && e.message || e) }));
check(haUndo.ok === true && haUndo.undone_count === 1,
  `短名 /api/tools/undo 必须映射到 undo_last（服务端 tools.rs:917 唯一收口 ✓ 旧本地没有这层 ⇒ 撤销按钮 501 ✓ 画布不动 ✓）（实测 ${JSON.stringify(haUndo).slice(0, 160)}）`);
const haRedo = await hapost("/api/tools/redo", { scope: "paint" }).catch((e) => ({ ok: false, crashed: String(e && e.message || e) }));
check(haRedo.ok === true && haRedo.redone_count === 1,
  `短名 /api/tools/redo 必须映射到 redo_last（实测 ${JSON.stringify(haRedo).slice(0, 160)}）`);
// **∴ 拼错的探测要用 try/catch ✗**：本地层对**未知端点**是**抛** `endpoint_not_local`（判据脚手架会当
let haTypoErr = "";
try { await hapost("/api/tools/undoo", {}); } catch (e) { haTypoErr = String(e && e.message || e); }
check(haTypoErr.includes("endpoint_not_local"),
  `拼错的名字 /api/tools/undoo 不许被模糊匹配悄悄接受（服务端原话 ✓）——必须仍然抛 endpoint_not_local（实测 ${JSON.stringify(haTypoErr).slice(0, 120)}）`);
console.log("  本地层 undo/redo 短名别名：undo→undo_last ✓｜redo→redo_last ✓｜拼错仍响亮 501 ✓（撤 " +
  haUndo.undone_count + " ⇒ 重做 " + haRedo.redone_count + " ✓）");

// **★ ⑦i `get_ancestors`／`get_descendants` 必须照服务端的三条判据 ✗ ★**
//   ② **`descendants` 是 id 字符串数组 ✗**（`Vec<String>` ✓）——旧本地给 `{object_id,layer_id}` 对象 ✓
const iCreate = (objectId, type, master) => jpost("/api/atoms", {
  kind: "create_object", id: "AT_" + objectId, actor: "human:test", session: "session:test",
  schema_version: 1, timestamp: 1,
  payload: { object_id: objectId, type, layer_id: "LN",
             data: master ? { master_ref: { object_id: master } } : { geometry: { kind: "rect" } } } });
await call("/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "LN", name: "实例层" }) });
await iCreate("AN_M", "shape", null);
await iCreate("AN_C", "instance", "AN_M");
await iCreate("AN_G", "instance", "AN_C");
await iCreate("AN_D", "instance", "AN_M");
await iCreate("AN_S", "shape", "AN_M");
await iCreate("AN_R", "instance", "AN_R");
await jpost("/api/tools/delete_object", { object_id: "AN_D" });
const iNopeA = await jpost("/api/tools/get_ancestors", { object_id: "AN_NOPE" });
const iNopeD = await jpost("/api/tools/get_descendants", { object_id: "AN_NOPE" });
check(iNopeA.ok === false && iNopeA.error === "reference_not_found"
    && iNopeD.ok === false && iNopeD.error === "reference_not_found",
  `不存在的对象必须报 reference_not_found ✗ 不许静默 ok:true count:0（旧实现把「不存在」与「没有祖先/后代」混成一个答案 ✓ 实测 ${JSON.stringify(iNopeA).slice(0, 100)}／${JSON.stringify(iNopeD).slice(0, 100)}）`);
const iDesc = await jpost("/api/tools/get_descendants", { object_id: "AN_M" });
check(iDesc.ok === true && Array.isArray(iDesc.descendants)
    && iDesc.descendants.every((x) => typeof x === "string")
    && JSON.stringify([...iDesc.descendants].sort()) === JSON.stringify(["AN_C", "AN_D", "AN_G"])
    && iDesc.count === 3,
  `descendants 必须是 **id 字符串数组**（服务端 Vec<String> ✓）且**传递闭包**（孙 AN_G 不许漏 ✓）、**只收 instance**（shape 引用 AN_S 不许进 ✓）、**tombstone 标记的不排除**（服务端 dependents_of 不看 deleted_by ✓ AN_D 必须在 ✓）（实测 ${JSON.stringify(iDesc.descendants)}）`);
const iAncG = await jpost("/api/tools/get_ancestors", { object_id: "AN_G" });
check(iAncG.ok === true && JSON.stringify((iAncG.ancestors || []).map((x) => x.object_id)) === JSON.stringify(["AN_C", "AN_M"])
    && iAncG.count === 2,
  `get_ancestors 必须沿 master_ref 走到顶（AN_G→AN_C→AN_M ✓ 实测 ${JSON.stringify(iAncG.ancestors)}）`);
const iAncR = await jpost("/api/tools/get_ancestors", { object_id: "AN_R" });
check(iAncR.ok === true && iAncR.count === 2 && iAncR.ancestors[1].cycle === true && iAncR.ancestors[0].cycle === undefined,
  `自引用 master 必须**先记一条正常链再记 cycle**（照服务端 visited 初始为空 ✓ 两条 ✗）——旧本地把起点算进 seen 只给一条 ✓ 数对不上 ✗（实测 ${JSON.stringify(iAncR.ancestors)}）`);
console.log("  本地层 get_ancestors/get_descendants：不存在⇒reference_not_found ✓｜id 数组 ✓｜传递闭包含孙 ✓｜只收 instance ✓｜tombstone 不排除 ✓｜自引用 cycle 两条 ✓");

// **★ ⑦j 命名锚点三件套必须照服务端落地 ✗ ★**（**出处 `tools.rs:2217`／`:2236`／`:2483` ＋
//   ① **状态从原子日志推导 ✗**（`set_anchor`／`delete_anchor` 是内核 `AtomKind` ✓ ⇒ 不另存锚点表 ⇒
//     `revert` 原子经 `p2Neutralized` 自动生效 ✓ ——「撤掉一次钉锚点」不需要新机制 ✓）；
//   ② **`anchors` 是名字⇒{x,y,note?} 的对象映射**（服务端 `BTreeMap` 序列化成对象 ✓ ⇒
//     前端 `Object.keys(anchorCache).sort()` 直接吃这个形状 ✓）；恒等式 `count === Object.keys(anchors).length` ✓；
//   ③ **删不存在的锚点必须 400 且点名现有锚点 ✗**（服务端注释写明：只靠折叠的 precondition ⇒
const jDoc = "dj_" + Date.now().toString(36);
const jxpost = (p, o) => callDoc(jDoc, p, { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify(o) }).then((r) => r.json());
await callDoc(jDoc, "/api/documents", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: jDoc, width: 320, height: 240 }) });
const jSet1 = await jxpost("/api/tools/set_anchor", { name: "left_eye", x: 120, y: 80 });
check(jSet1.ok === true && typeof jSet1.atom_id === "string" && Number.isFinite(jSet1.seq),
  `set_anchor 必须落一条原子并回执 atom_id＋seq（照 p2Envelope/putAtom 惯例 ✓）（实测 ${JSON.stringify(jSet1).slice(0, 120)}）`);
const jEmptyName = await jxpost("/api/tools/set_anchor", { name: "", x: 1, y: 1 });
const jStrX = await jxpost("/api/tools/set_anchor", { name: "bad_x", x: "abc", y: 1 });
const jNoY = await jxpost("/api/tools/set_anchor", { name: "no_y", x: 1 });
check(jEmptyName.ok === false && jEmptyName.error === "invalid_argument"
    && jStrX.ok === false && jStrX.error === "invalid_argument"
    && jNoY.ok === false && jNoY.error === "invalid_argument",
  `空 name／非数值 x／缺 y 必须 invalid_argument ✗ 不许静默当 0（服务端 require_str+require_f64 ✓ 实测 ${jEmptyName.error}／${jStrX.error}／${jNoY.error}）`);
const jGot1 = await jxpost("/api/tools/get_anchors", {});
check(jGot1.ok === true && typeof jGot1.anchors === "object" && !Array.isArray(jGot1.anchors)
    && jGot1.count === Object.keys(jGot1.anchors).length
    && jGot1.anchors.left_eye && jGot1.anchors.left_eye.x === 120 && jGot1.anchors.left_eye.y === 80
    && !("note" in (jGot1.anchors.left_eye || {}))
    && jGot1.anchors.bad_x === undefined && jGot1.anchors.no_y === undefined,
  `anchors 必须是 **名字⇒{x,y} 的对象映射**（服务端 BTreeMap ✓）、count 与键数同源恒等 ✓、被拒的原子不许进状态 ✓、未给 note 就**没有该键**（optional_str ✓）（实测 ${JSON.stringify(jGot1.anchors)}）`);
const jSet2 = await jxpost("/api/tools/set_anchor", { name: "left_eye", x: 130, y: 88, note: "第二版" });
const jGot2 = await jxpost("/api/tools/get_anchors", {});
check(jSet2.ok === true && jGot2.anchors.left_eye.x === 130 && jGot2.anchors.left_eye.note === "第二版"
    && jGot2.count === 1,
  `同名再设 = 覆盖（服务端 BTreeMap::insert ✓）且 note 跟着新版本走（实测 ${JSON.stringify(jGot2.anchors.left_eye)}）`);
const jDelNope = await jxpost("/api/tools/delete_anchor", { name: "ghost" });
check(jDelNope.ok === false && jDelNope.error === "invalid_argument"
    && String(jDelNope.reason || "").includes("找不到锚点 ghost") && String(jDelNope.reason || "").includes("left_eye"),
  `删不存在的锚点必须 400 且**点名现有锚点** ✗ 不许 ok:true 静默成功（服务端 write_delete_anchor 注释里端到端抓过同一个毛病 ✓ 实测 ${JSON.stringify(jDelNope).slice(0, 140)}）`);
const jDelOk = await jxpost("/api/tools/delete_anchor", { name: "left_eye" });
const jGot3 = await jxpost("/api/tools/get_anchors", {});
check(jDelOk.ok === true && jGot3.count === 0 && Object.keys(jGot3.anchors).length === 0,
  `delete_anchor 成功后 get_anchors 必须少这一条（fold.rs:1004 remove ✓ 实测 count=${jGot3.count} anchors=${JSON.stringify(jGot3.anchors)}）`);
const jUndoDel = await jxpost("/api/atoms", { kind: "revert", payload: { target: jDelOk.atom_id } });
const jGot4 = await jxpost("/api/tools/get_anchors", {});
check(jUndoDel.ok === true && jGot4.count === 1 && jGot4.anchors.left_eye && jGot4.anchors.left_eye.x === 130,
  `revert 掉 delete_anchor 原子 ⇒ 锚点必须回来（p2Neutralized 抑制 ✓ 与服务端 EffectiveActions 同口径 ✓ 实测 ${JSON.stringify(jGot4.anchors)}）`);
const jUndoSet = await jxpost("/api/atoms", { kind: "revert", payload: { target: jSet2.atom_id } });
const jGot5 = await jxpost("/api/tools/get_anchors", {});
check(jUndoSet.ok === true && jGot5.count === 1 && jGot5.anchors.left_eye.x === 120 && !("note" in jGot5.anchors.left_eye),
  `revert 掉**最新那次** set_anchor ⇒ 更早那次仍然生效 ⇒ **回滚到旧坐标 x=120、note 消失**（折叠顺序应用、revert 只抑制被点名那条 ✓——我第一版把它误想成「整个消失」，实测否掉了这个读法 ✓ 实测 ${JSON.stringify(jGot5.anchors.left_eye)}）`);
const jUndoSet1 = await jxpost("/api/atoms", { kind: "revert", payload: { target: jSet1.atom_id } });
const jGot5b = await jxpost("/api/tools/get_anchors", {});
check(jUndoSet1.ok === true && jGot5b.count === 0 && Object.keys(jGot5b.anchors).length === 0,
  `两次 set_anchor 都被 revert ⇒ 锚点整个消失（每一条建原子的撤销各抑制各的 ✓ 实测 ${JSON.stringify(jGot5b.anchors)}）`);
const jRedoSet = await jxpost("/api/atoms", { kind: "reapply", payload: { target: jSet2.atom_id } });
const jGot6 = await jxpost("/api/tools/get_anchors", {});
check(jRedoSet.ok === true && jGot6.count === 1 && jGot6.anchors.left_eye.x === 130 && jGot6.anchors.left_eye.note === "第二版",
  `reapply 之后 set_anchor 又生效 ⇒ x=130／note=第二版（撤销撤销 ≡ 重做 ✓ 与 ⑦h 同一台机器 ✓ 实测 ${JSON.stringify(jGot6.anchors.left_eye)}）`);
console.log("  本地层命名锚点：原子日志推导 ✓｜对象映射＋count 恒等 ✓｜400 校验齐 ✓｜删不存在⇒点名拒绝 ✓｜revert/reapply 级联 ✓（文档 " + jDoc + "）");

const kDoc = "dk_" + Date.now().toString(36);
const kxpost = (p, o) => callDoc(kDoc, p, { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify(o) }).then((r) => r.json());
await callDoc(kDoc, "/api/documents", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: kDoc, width: 320, height: 240 }) });
await callDoc(kDoc, "/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "RK", name: "重排层" }) });
await callDoc(kDoc, "/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "RL", name: "邻层" }) });
for (const nm of ["RO_B", "RO_A", "RO_C"]) {
  await callDoc(kDoc, "/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ kind: "create_object", id: "AT_" + nm, actor: "human:test", session: "session:test",
                           schema_version: 1, timestamp: 1,
                           payload: { object_id: nm, layer_id: "RK", type: "shape", data: { geometry: { kind: "rect" } } } }) });
}
const kOther = await kxpost("/api/tools/draw_shape", { layer_id: "RL", data: { geometry: { kind: "rect", bbox: { x: 1, y: 1, width: 4, height: 4 } } } });
const kList0 = await kxpost("/api/tools/list_objects", { layer_id: "RK" });
check(kList0.ok === true && JSON.stringify(kList0.objects.map((o) => o.object_id)) === JSON.stringify(["RO_A", "RO_B", "RO_C"]),
  `同 z（全 0）时 list_objects 必须按 **id 字典序**（服务端 alive_objects 的 (layer_id, z, id) ✓）——旧本地按日志出现序返回（RO_B 先）✓ 跨端不一致 ✓（实测 ${JSON.stringify(kList0.objects.map((o) => o.object_id))}）`);
const kBadMember = await kxpost("/api/tools/reorder_objects", { layer_id: "RK", order: ["RO_A", 7, "RO_C"] });
const kDup = await kxpost("/api/tools/reorder_objects", { layer_id: "RK", order: ["RO_A", "RO_A", "RO_C"] });
const kUnknown = await kxpost("/api/tools/reorder_objects", { layer_id: "RK", order: ["RO_NOPE", "RO_A", "RO_C"] });
const kCross = await kxpost("/api/tools/reorder_objects", { layer_id: "RK", order: [kOther.object_id, "RO_A", "RO_C"] });
const kShort = await kxpost("/api/tools/reorder_objects", { layer_id: "RK", order: ["RO_A", "RO_B"] });
check(kBadMember.ok === false && kBadMember.error === "invalid_argument",
  `order 含非字符串 ⇒ invalid_argument（tools.rs:4038 ✓ 实测 ${JSON.stringify(kBadMember).slice(0, 90)}）`);
check(kDup.ok === false && kDup.error === "precondition_failed" && String(kDup.reason).includes("重复对象 id"),
  `重复 id ⇒ precondition_failed 且**先于**未知/完整性报（fold.rs:772「比集合差更具体」✓ 实测 ${JSON.stringify(kDup).slice(0, 110)}）`);
check(kUnknown.ok === false && kUnknown.error === "reference_not_found" && String(kUnknown.reason).includes("RO_NOPE"),
  `未知对象 ⇒ reference_not_found 且点名现有对象（fold.rs:804 missing_error ✓ 实测 ${JSON.stringify(kUnknown).slice(0, 130)}）`);
check(kCross.ok === false && kCross.error === "precondition_failed" && String(kCross.reason).includes("不在目标图层"),
  `跨层对象 ⇒ precondition_failed「属于图层 RL，不在目标图层 RK 内」（fold.rs:810 ✓ 实测 ${JSON.stringify(kCross).slice(0, 120)}）`);
check(kShort.ok === false && kShort.error === "precondition_failed"
    && String(kShort.reason).includes("期望 3 个对象，实际 2 个") && String(kShort.reason).includes("RO_C"),
  `不完整 ⇒ precondition_failed 且给「期望/实际/缺失清单」（fold.rs:824 ✓ 实测 ${JSON.stringify(kShort).slice(0, 160)}）`);
const kReorder = await kxpost("/api/tools/reorder_objects", { layer_id: "RK", order: ["RO_C", "RO_A", "RO_B"] });
const kList1 = await kxpost("/api/tools/list_objects", { layer_id: "RK" });
const kz = Object.fromEntries(kList1.objects.map((o) => [o.object_id, o.z_index]));
check(kReorder.ok === true && typeof kReorder.atom_id === "string"
    && JSON.stringify(kList1.objects.map((o) => o.object_id)) === JSON.stringify(["RO_C", "RO_A", "RO_B"])
    && kz.RO_C === 0 && kz.RO_A === 1 && kz.RO_B === 2,
  `重排后 order[i]⇒z=i 必须进状态且**返回序跟着变**（fold.rs:1311 ✓ 实测 z=${JSON.stringify(kz)} list=${JSON.stringify(kList1.objects.map((o) => o.object_id))}）`);
const kUndo = await kxpost("/api/atoms", { kind: "revert", payload: { target: kReorder.atom_id } });
const kList2 = await kxpost("/api/tools/list_objects", { layer_id: "RK" });
check(kUndo.ok === true && JSON.stringify(kList2.objects.map((o) => o.object_id)) === JSON.stringify(["RO_A", "RO_B", "RO_C"])
    && kList2.objects.every((o) => o.z_index === 0),
  `revert 掉 reorder 原子 ⇒ 旧 z 序回来（折叠跳过被抑制的那条 ✓ 实测 ${JSON.stringify(kList2.objects.map((o) => [o.object_id, o.z_index]))}）`);
await kxpost("/api/tools/delete_object", { object_id: "RO_B" });
const kDeletedInOrder = await kxpost("/api/tools/reorder_objects", { layer_id: "RK", order: ["RO_A", "RO_B", "RO_C"] });
check(kDeletedInOrder.ok === false && kDeletedInOrder.error === "precondition_failed"
    && String(kDeletedInOrder.reason).includes("已被删除"),
  `含已删对象 ⇒ 逐个分类先命中「已被删除」（fold.rs:806 tombstone_error ✓ 不许落到「未知对象」✓ 实测 ${JSON.stringify(kDeletedInOrder).slice(0, 120)}）`);
await callDoc(kDoc, "/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "RE", name: "空层" }) });
const kEmpty = await kxpost("/api/tools/reorder_objects", { layer_id: "RE", order: [] });
const kNoLayer = await kxpost("/api/tools/reorder_objects", { layer_id: "RK_NOPE", order: ["RO_A"] });
check(kEmpty.ok === false && kEmpty.error === "invalid_argument" && String(kEmpty.reason).includes("没有对象"),
  `空层 ⇒ 「没有对象，无可重排」invalid_argument（tools.rs:4058 ✓ 实测 ${JSON.stringify(kEmpty).slice(0, 110)}）`);
check(kNoLayer.ok === false && kNoLayer.error === "reference_not_found",
  `图层不存在 ⇒ reference_not_found（tools.rs:4047 ✓ 实测 ${JSON.stringify(kNoLayer).slice(0, 110)}）`);
console.log("  本地层 reorder_objects：z=位置 ✓｜list 按 (layer,z,id) ✓｜五类错误码逐个对齐 ✓｜重复先报 ✓｜revert⇒旧序回来 ✓（文档 " + kDoc + "）");

//     不可撤 kind（实测 `set_anchor` ✓）⇒ `invalid_argument: 不能 revert 协作原子 X（set_anchor）—— …` ✓；
const lDoc = "dl_" + Date.now().toString(36);
const lxpost = (p, o) => callDoc(lDoc, p, { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify(o) }).then((r) => r.json());
await callDoc(lDoc, "/api/documents", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: lDoc, width: 320, height: 240 }) });
await callDoc(lDoc, "/api/atoms", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ kind: "create_layer", layer_id: "LG", name: "组层" }) });
const lShape = (gid, x) => gid === undefined
  ? lxpost("/api/tools/draw_shape", { layer_id: "LG", data: { geometry: { kind: "rect", bbox: { x, y: 1, width: 3, height: 3 } } } })
  : lxpost("/api/tools/draw_shape", { layer_id: "LG", group_id: gid, data: { geometry: { kind: "rect", bbox: { x, y: 1, width: 3, height: 3 } } } });
const lS1 = await lShape("LG1", 1);
const lS2 = await lShape("LG1", 6);
const lS3 = await lShape(undefined, 11);
const lS5 = await lShape(5, 16); // **∴ 非字符串 ⇒ 静默不盖章 ✓**（照服务端 `optional_str` ⇒ `None` ✓）
const lS4 = await lShape("LG4", 21);
const lS6 = await lShape("", 26); // **∴ 空串**会**被盖章 ✓**（require/optional_str 都不查非空 ✓）
const lE1 = await lxpost("/api/tools/erase", { layer_id: "LG", group_id: "LG2", data: { points: [[2, 2], [4, 4]], size: 3 } });
const lAtoms = async () => Object.fromEntries(((await callDoc(lDoc, "/api/atoms").then((r) => r.json())).atoms || [])
  .map((a) => [a.payload && a.payload.object_id, a]));
const la1 = await lAtoms();
check(la1[lS1.object_id] && la1[lS1.object_id].group_id === "LG1"
    && la1[lS2.object_id] && la1[lS2.object_id].group_id === "LG1"
    && la1[lE1.object_id] && la1[lE1.object_id].group_id === "LG2",
  `draw 族必须把 group_id 盖进原子封套（tools.rs:5254 唯一读点 ✓ 实测 ${JSON.stringify([la1[lS1.object_id] && la1[lS1.object_id].group_id, la1[lE1.object_id] && la1[lE1.object_id].group_id])}）`);
check(!("group_id" in (la1[lS3.object_id] || {})) && !("group_id" in (la1[lS5.object_id] || {})),
  `没给／非字符串的 group_id ⇒ 封套里**不许出现这个键**（服务端 skip_serializing_if ✓ 实测 ${JSON.stringify([la1[lS3.object_id] && la1[lS3.object_id].group_id, la1[lS5.object_id] && la1[lS5.object_id].group_id])}）`);
check(la1[lS6.object_id] && la1[lS6.object_id].group_id === "",
  `空串 group_id 会被盖章（optional_str 收 "" ⇒ commit 落 Some("") ✓ 实测 ${JSON.stringify(la1[lS6.object_id] && la1[lS6.object_id].group_id)}）`);
const lG1 = await lxpost("/api/tools/revert_group", { group_id: "LG1" });
check(lG1.ok === true && lG1.reverted_count === 2 && lG1.failed_count === 0
    && JSON.stringify([...lG1.reverted].sort()) === JSON.stringify([la1[lS1.object_id].id, la1[lS2.object_id].id].sort())
    && lG1.group_id === "LG1" && lG1.note === "逐个撤销；有一条失败也照实报 failed，不假称全部成功" && lG1.server === false,
  `revert_group 成功 ⇒ reverted 两项＋委托 note 逐字 ✓（实测 ${JSON.stringify(lG1).slice(0, 200)}）`);
const lList1 = await lxpost("/api/tools/list_objects", { layer_id: "LG" });
const lSeen = new Set((lList1.objects || []).map((o) => o.object_id));
check(!lSeen.has(lS1.object_id) && !lSeen.has(lS2.object_id) && lSeen.has(lS3.object_id) && lSeen.has(lS5.object_id),
  `撤掉的两个形状必须从 list_objects 消失、没在组里的还在（端到端生效 ✓ 实测 ${JSON.stringify([...lSeen])}）`);
const lG1again = await lxpost("/api/tools/revert_group", { group_id: "LG1" });
check(lG1again.ok === true && lG1again.reverted_count === 0 && lG1again.failed_count === 0
    && lG1again.reverted === undefined && lG1again.failed === undefined
    && lG1again.note === "该组没有可撤销的原子（可能已撤过，或这个 group_id 从未用过）",
  `再撤同一组 ⇒ 幂等 ok:true/0＋原因 ✓ **且响应里没有 reverted/failed 两个数组**（实测形状 ✓ 不许「好心」补上 ✗；实测 ${JSON.stringify(lG1again).slice(0, 160)}）`);
const lGnever = await lxpost("/api/tools/revert_group", { group_id: "从未用过" });
check(lGnever.ok === true && lGnever.reverted_count === 0 && lGnever.group_id === "从未用过",
  `没用过的 group_id ⇒ 同一幂等形状＋原样回显（实测 ${JSON.stringify(lGnever).slice(0, 140)}）`);
const lGbad = await lxpost("/api/tools/revert_group", { group_id: 5 });
check(lGbad.ok === false && lGbad.error === "invalid_argument" && String(lGbad.reason) === "缺少必填参数 group_id",
  `group_id 非字符串 ⇒ 400「缺少必填参数 group_id」（require_str ✓ 实测 ${JSON.stringify(lGbad).slice(0, 110)}）`);
const lGempty = await lxpost("/api/tools/revert_group", { group_id: "" });
check(lGempty.ok === true && lGempty.reverted_count === 1 && lGempty.reverted[0] === la1[lS6.object_id].id,
  `空串不是 400 ⇒ 它去匹配被盖章成 "" 的那笔并撤掉（实测 ${JSON.stringify(lGempty).slice(0, 160)}）`);
const lRArr = await lxpost("/api/tools/revert_atoms", { atom_ids: "x" });
const lRItem = await lxpost("/api/tools/revert_atoms", { atom_ids: ["ok-id", 5] });
const lREmpty = await lxpost("/api/tools/revert_atoms", { atom_ids: [] });
check(lRArr.ok === false && String(lRArr.reason) === "atom_ids 必须是数组（原子 id 列表）",
  `非数组 ⇒「必须是数组」（tools.rs:19363 match ✓ 实测 ${JSON.stringify(lRArr).slice(0, 110)}）`);
check(lRItem.ok === false && String(lRItem.reason) === "atom_ids 里每一项都要是字符串（原子 id）",
  `非字符串成员 ⇒ 逐项报错（collect::<Result> ✓ 实测 ${JSON.stringify(lRItem).slice(0, 120)}）`);
check(lREmpty.ok === false && String(lREmpty.reason) === "atom_ids 不能为空",
  `空数组报的是「不能为空」**而不是**「每一项…」⇒ 校验顺序：数组⇒逐项⇒空 ✓（实测 ${JSON.stringify(lREmpty).slice(0, 110)}）`);
const lRunknown = await lxpost("/api/tools/revert_atoms", { atom_ids: ["no-such-atom"] });
check(lRunknown.ok === false && lRunknown.reverted_count === 0 && JSON.stringify(lRunknown.reverted) === "[]"
    && lRunknown.failed[0] && lRunknown.failed[0].error === "reference_not_found: 目标原子 no-such-atom 不在日志中",
  `未知 id ⇒ failed 里逐字 reference_not_found（log.rs:865 ✓ 不许编措辞 ✗ 实测 ${JSON.stringify(lRunknown).slice(0, 180)}）`);
const lAnchor = await lxpost("/api/tools/set_anchor", { name: "锚l", x: 10, y: 10 });
const lRAnchor = await lxpost("/api/tools/revert_atoms", { atom_ids: [lAnchor.atom_id] });
check(lRAnchor.ok === false && lRAnchor.failed[0]
    && lRAnchor.failed[0].error === `invalid_argument: 不能 revert 协作原子 ${lAnchor.atom_id}（set_anchor）—— 只有产生状态效果的原子与 revert/reapply 本身可以撤销`,
  `set_anchor 不在 is_state_effect 的 24 种里 ⇒ revert 必须被拒且逐字报错（log.rs:883 ＋实测 ✓ 实测 ${JSON.stringify(lRAnchor).slice(0, 200)}）`);
const a3id = la1[lS3.object_id].id;
const lRMixed = await lxpost("/api/tools/revert_atoms", { atom_ids: [a3id, "nope-abc"] });
check(lRMixed.ok === false && lRMixed.reverted_count === 1 && lRMixed.reverted[0] === a3id
    && lRMixed.failed_count === 1 && lRMixed.failed[0].atom_id === "nope-abc",
  `混合批 ⇒ 一条坏**不拖累**其余（服务端循环体 ✓ 实测 ${JSON.stringify(lRMixed).slice(0, 170)}）`);
const lRDouble = await lxpost("/api/tools/revert_atoms", { atom_ids: [a3id] });
check(lRDouble.ok === true && lRDouble.reverted_count === 1,
  `撤「已经撤过的笔」⇒ 服务端**不去重**、照样成功（实测 ✓ ⇒ 本地擅自拒绝就是分歧 ✗ 实测 ${JSON.stringify(lRDouble).slice(0, 120)}）`);
const lG2 = await lxpost("/api/tools/revert_group", { group_id: "LG2" });
check(lG2.ok === true && lG2.reverted_count === 1 && lG2.reverted[0] === la1[lE1.object_id].id,
  `erase 的原子也被 draw 族盖章 ⇒ 组撤销收它（实测 ${JSON.stringify(lG2).slice(0, 150)}）`);
const a4id = la1[lS4.object_id].id;
await lxpost("/api/tools/revert_atoms", { atom_ids: [a4id] });
const lRows4 = ((await callDoc(lDoc, "/api/atoms").then((r) => r.json())).atoms || []);
const lRv4 = lRows4.find((a) => a.kind === "revert" && a.payload && a.payload.target === a4id);
const lReapply = await lxpost("/api/tools/revert_atoms", { atom_ids: [lRv4.id] });
const lList4 = await lxpost("/api/tools/list_objects", { layer_id: "LG" });
const lSeen4 = new Set((lList4.objects || []).map((o) => o.object_id));
const lG4 = await lxpost("/api/tools/revert_group", { group_id: "LG4" });
check(lRv4 && lReapply.ok === true && lReapply.reverted_count === 1,
  `revert 一条 revert ⇒ 允许（log.rs 裁决「放开到历史原子」✓ 实测 ${JSON.stringify(lReapply).slice(0, 130)}）`);
check(lSeen4.has(lS4.object_id),
  `撤了又 redo ⇒ 「最新动作胜出」⇒ 对象必须复活回来（折叠口径 ✓ 实测 ${JSON.stringify([...lSeen4])}）`);
check(lG4.ok === true && lG4.reverted_count === 0 && String(lG4.note || "").includes("可能已撤过"),
  `但组撤销按**朴素「曾撤过」**筛 ⇒ 复活的这笔**仍被跳过**（服务端实测 ✓ ⇒ 本地擅自改成「最新动作」就是分歧 ✗ 实测 ${JSON.stringify(lG4).slice(0, 150)}）`);
console.log("  本地层 revert_group/revert_atoms：盖章范围 ✓｜幂等空集形状逐字 ✓｜五类错误串逐字 ✓｜混合批不拖累 ✓｜朴素「曾撤过」筛法与折叠口径的分歧照抄 ✓（文档 " + lDoc + "）");



//   **∴ 判据 ✗**：5 条评论、`limit:2` ⇒ 照游标轮询**必须收齐 5 条** ✓。
const postComment = (text) => call("/api/tools/comment", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ text }),
});
for (let index = 0; index < 5; index++) await postComment(`巡检 ⑧ ${index}`);
let cursor = 0;
const received = [];
for (let round = 0; round < 10; round++) {
  const page = await (await call("/api/tools/list_comments", {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ since_seq: cursor, limit: 2 }),
  })).json();
  const items = page.comments || [];
  if (!items.length) break;
  for (const item of items) received.push(item.text);
  cursor = page.next_since;
}
check(new Set(received).size >= 5,
  `照 next_since 轮询必须收齐 5 条评论（实测只收到 ${new Set(received).size} 条 ⇒ 游标越过了未交付的评论 ✗）`);
const page8 = await (await call("/api/tools/list_comments", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ limit: 2 }),
})).json();
check(page8.truncated === (page8.count > (page8.comments || []).length),
  `truncated 必须等于 count > 本页条数 ✗（实测 ${page8.truncated}／count=${page8.count}）`);
check(page8.returned === (page8.comments || []).length,
  `returned 必须等于本页条数 ✗（实测 ${page8.returned}）`);

// **★ ⑨ `find_atom` 必须回显**它真正用的 limit**✗ ★**（服务端 `read_find_atom` 同形 ✓）
//     而回执里**既没有 `limit`、也没有游标** ⇒ 第 2001 条之后**永远取不到** ✗。
const faBig = await (await call("/api/tools/find_atom", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ limit: 5000 }),
})).json();
check(faBig.limit === 2000 && faBig.limit_requested === 5000 && faBig.limit_clamped === true,
  `被夹过要留痕 ✗（实测 limit=${faBig.limit}／limit_requested=${faBig.limit_requested}／limit_clamped=${faBig.limit_clamped}）`);
const faSmall = await (await call("/api/tools/find_atom", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ limit: 2 }),
})).json();
check(faSmall.truncated === true && typeof faSmall.next_since === "number",
  `截断时必须给游标，否则剩下的一条取不到 ✗（实测 ${JSON.stringify(faSmall).slice(0, 120)}）`);

const negRes = await call("/api/tools/find_atom", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ since_seq: -1 }),
});
const negBody = await negRes.json().catch(() => ({}));
check(negBody.ok === false && String(negBody.reason || "").includes("since_seq"),
  `since_seq:-1 必须被拒绝并点名参数（不许静默当 0 ⇒ 返回全量 ✗；实测 ${negRes.status}／${JSON.stringify(negBody).slice(0, 120)}）`);

if (bad.length) { console.error("❌ " + bad.join("｜")); process.exit(1); }
console.log("  ✓ PWA 本地 API 在行为上成立（不是只看字符串 ✓）");
