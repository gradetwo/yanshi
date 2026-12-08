#!/usr/bin/env node
import { pathToFileURL } from "node:url";
import { readFileSync } from "node:fs";

const BASE = process.argv[2];
if (!BASE || !/^https?:\/\//.test(BASE)) {
  console.log("⊘ 不可判：argv[2] 缺服务端地址 ⇒ 请用 bash scripts/run-criteria-local.sh scripts/tool-pwa-eraser-boundary.mjs 跑"
    + "（判据前提不成立，不是产品问题）");
  process.exit(3);
}

const kernelLib = await import(pathToFileURL(process.cwd() + "/scripts/lib/pwa-node-kernel.mjs").href);
const staleness = kernelLib.kernelStaleness();
if (!staleness.fresh) {
  console.log(`⊘ 不可判：${staleness.reason}`);
  for (const line of staleness.stale) console.log("   · " + line);
  console.log("   ⇒ 判据测到的会是上一版内核 ⇒ 前提不成立，不是产品问题");
  process.exit(3);
}

const bad = [];
const check = (cond, msg) => { if (!cond) bad.push(msg); };
const UNIQ = "e" + Date.now().toString(36);
const SERVER_DOC = `esrv-${UNIQ}`;
const nativeFetch = globalThis.fetch;

const created = await nativeFetch(`${BASE}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: SERVER_DOC, width: 400, height: 300 }),
}).then((r) => r.json());
if (created.ok !== true || !created.token) {
  console.log(`⊘ 不可判：服务端建文档失败（${JSON.stringify(created).slice(0, 160)}）⇒ 前提不成立，不是产品问题`);
  process.exit(3);
}
const TOKEN = created.token;
const callServer = async (tool, args) => {
  const res = await nativeFetch(`${BASE}/api/tools/${tool}?token=${TOKEN}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: SERVER_DOC, actor: "human:judge", session: "session:judge", ...args }),
  });
  return { status: res.status, body: await res.json().catch(() => null) };
};
const mybFile = (name) => readFileSync(`${process.cwd()}/assets/brushes/${name}`, "utf8");

{
  await callServer("create_layer", { layer_id: "L1", name: "橡皮层" });
  const ink = await callServer("brush_stroke", {
    layer_id: "L1", brush: "100%_Opaque.myb", points: [[30, 30, 1], [120, 90, 1]], size: 40, color: "#ff0000",
  });
  check(ink.status === 200 && ink.body && ink.body.ok === true,
    `§1 前提：服务端铺墨失败 ✗ ${ink.status} / ${JSON.stringify(ink.body).slice(0, 120)}`);
  const erase = await callServer("brush_stroke", {
    layer_id: "L1", brush: "Hard_Eraser.myb", points: [[40, 40, 1], [110, 80, 1]], size: 30,
  });
  check(erase.status === 200 && erase.body && erase.body.ok === true,
    `§1 服务端对纯橡皮应 200/ok（走 destination-out 擦除）✗ 实测 ${erase.status} / `
    + `${erase.body && (erase.body.error_code || erase.body.ok)} ⇒ 若上游改了橡皮语义，该跟着改判据（不是改本地）`);
  let blend = null;
  const oid = erase.body && erase.body.object_id;
  if (oid) {
    const got = await callServer("get_object", { object_id: oid });
    blend = got.body && got.body.data && got.body.data.blend;
  }
  if (blend !== "erase") {
    const ls = await callServer("list_objects", {});
    for (const o of ((ls.body && ls.body.objects) || [])) {
      const g = await callServer("get_object", { object_id: o.object_id });
      if (g.body && g.body.data && g.body.data.blend === "erase") { blend = "erase"; break; }
    }
  }
  check(blend === "erase",
    `§1 服务端的纯橡皮对象应带 data.blend:"erase"（擦除标记）✗ 实测 ${JSON.stringify(blend)}｜object_id=${oid}`);
}

{
  const kernel = await kernelLib.realKernelModule();
  const k = new kernel.WasmKernel("erase-facade", 256, 400, 300, 8 * 1024 * 1024);
  const envE = JSON.parse(k.brush_is_pure_eraser(mybFile("Hard_Eraser.myb")));
  check(envE && envE.ok === true && envE.pure_eraser === true,
    `§2 wasm 门面应判 Hard_Eraser 为纯橡皮 ✗ 实测 ${JSON.stringify(envE)}`);
  const envN = JSON.parse(k.brush_is_pure_eraser(mybFile("100%_Opaque.myb")));
  check(envN && envN.ok === true && envN.pure_eraser === false,
    `§2 wasm 门面不该把普通不透明白笔误判成橡皮 ✗ 实测 ${JSON.stringify(envN)}`);
  const envBad = JSON.parse(k.brush_is_pure_eraser("这不是一支 .myb"));
  check(envBad && envBad.ok === false,
    `§2 门面遇到非 .myb 必须 ok:false（不能静默当普通笔放行）✗ 实测 ${JSON.stringify(envBad)}`);
  if (typeof k.free === "function") k.free();
}

{
  const apiSrc = readFileSync(`${process.cwd()}/web/api-local.js`, "utf8");
  const branch = apiSrc.indexOf('path === "/api/tools/brush_stroke"');
  check(branch > 0, "§3 找不到 brush_stroke/draw_stroke 落笔分支 ✗ ⇒ 上游改了路径分支，这条判据要跟着改");
  const paint = apiSrc.indexOf("paintWithKernel(entryK.k", branch);
  check(paint > branch, "§3 找不到该分支里的真正落笔（paintWithKernel(entryK.k…）✗ ⇒ 落笔写法变了，位置断言口径要跟着改");
  const window = apiSrc.slice(branch, paint > 0 ? paint : branch + 4000);
  check(window.includes("是纯橡皮"),
    "§3 落笔分支里必须在 paintWithKernel **之前**先判「纯橡皮」✗（删掉它 = 擦除被静默画成覆盖 ✓）");
  check(window.includes("not_implemented_locally"),
    "§3 纯橡皮在本地必须明确 501 not_implemented_locally ✗（不许回 200 假装擦过）");
  check(window.includes("brush_is_pure_eraser"),
    "§3 守卫必须读同源判定 brush_is_pure_eraser（wasm 门面）✗ 不能另起一把尺子");
  check(window.includes("没有写入任何原子"),
    "§3 守卫必须说清「没有写入任何原子」（画布保持原样）✗（否则调用方不知道状态到底动没动）");
}

if (bad.length) {
  console.log(`✗ PWA 橡皮擦能力边界（服务端擦除 / 本地如实 501 不写原子）：${bad.length} 条不符`);
  for (const m of bad) console.log("   · " + m);
  process.exit(1);
}
console.log("✓ PWA 橡皮擦能力边界：服务端纯橡皮带 blend:erase／wasm 门面同源判纯橡皮／本地守卫如实 501 且一个原子都不写");
