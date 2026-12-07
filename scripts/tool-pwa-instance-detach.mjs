#!/usr/bin/env node
//
//
//
//
process.on("uncaughtException", (error) => {
  console.error(String(error && error.stack || error).slice(0, 1200));
  process.exit(3);
});
import { pathToFileURL } from "node:url";

const BASE = process.argv[2];
if (!BASE || !/^https?:\/\//.test(BASE)) {
  console.log("⊘ 不可判：argv[2] 缺服务端地址 ⇒ 请用 bash scripts/run-criteria-local.sh scripts/tool-pwa-instance-detach.mjs 跑"
    + "（判据前提不成立，不是产品问题）");
  process.exit(3);
}

const bad = [];
const check = (cond, msg) => { if (!cond) bad.push(msg); };
const UNIQ = "d" + Date.now().toString(36);
const SERVER_DOC = `dsrv-${UNIQ}`;
const LOCAL_DOC = `dloc-${UNIQ}`;

const localApi = await import(pathToFileURL(process.cwd() + "/scripts/lib/pwa-node-stub.mjs").href)
  .then((m) => m.bootPwaLocalApi({ origin: BASE, localOnly: true }));
const nativeFetch = globalThis.fetch;

const createdBody = await nativeFetch(`${BASE}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: SERVER_DOC, width: 400, height: 300 }),
}).then((r) => r.json());
if (createdBody.ok !== true || !createdBody.token) {
  console.log(`⊘ 不可判：服务端建文档失败（${JSON.stringify(createdBody).slice(0, 160)}）⇒ 前提不成立，不是产品问题`);
  process.exit(3);
}
const TOKEN = createdBody.token;

const callServer = async (tool, args) => {
  const res = await nativeFetch(`${BASE}/api/tools/${tool}?token=${TOKEN}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: SERVER_DOC, actor: "human:judge", session: "session:judge", ...args }),
  });
  return { status: res.status, body: await res.json().catch(() => null) };
};
/** **本地抛异常记成产品失败 ✗ 不是判据坏了 ✓**（**与 `tool-pwa-local-write-guards` 同一条纪律 ✓**）。 */
const localCall = async (tool, args) => {
  try {
    const res = await localApi(new Request(`https://x/api/tools/${tool}?doc=${LOCAL_DOC}`, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}),
    }));
    return { status: res.status, body: await res.json().catch(() => null) };
  } catch (e) {
    return { status: 0, body: { ok: false, error_code: "local_threw",
      context: { detail: String((e && e.message) || e).slice(0, 300) } } };
  }
};
const both = async (tool, args) => [await callServer(tool, args), await localCall(tool, args)];
const localCreated = await localApi(new Request(`https://x/api/documents?doc=${LOCAL_DOC}`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: LOCAL_DOC, width: 400, height: 300 }),
})).then((r) => r.json().catch(() => null));
if (!localCreated || localCreated.ok !== true) {
  console.log(`⊘ 不可判：本地建文档失败（${JSON.stringify(localCreated)?.slice(0, 160)}）⇒ 前提不成立，不是产品问题`);
  process.exit(3);
}

/** **比对器 ✓**（与 `tool-pwa-local-write-guards` 同一口径：断结构不断字节 ✓）。 */
function same(a, b) {
  if (a === b) return true;
  if (typeof a === "number" && typeof b === "number") {
    if (!Number.isFinite(a) || !Number.isFinite(b)) return false;
    if (Number.isInteger(a) && Number.isInteger(b)) return false;
    return Math.abs(a - b) <= 1e-12 * Math.max(1, Math.abs(a), Math.abs(b));
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    return a.every((v, i) => same(v, b[i]));
  }
  if (a && b && typeof a === "object" && typeof b === "object") {
    const ka = Object.keys(a).sort(), kb = Object.keys(b).sort();
    if (ka.length !== kb.length || ka.some((k, i) => k !== kb[i])) return false;
    return ka.every((k) => same(a[k], b[k]));
  }
  return false;
}
/** **错误逐字比 ✓**（**∴ 本地错误是扁平的 `error_code` ＋ `context.detail` ✓**）。 */
function compareError(label, srv, loc, status, code) {
  if (!srv.body || !loc.body) { check(false, `${label}：有一边读不出 JSON ✗`); return; }
  check(srv.status === status, `${label}：服务端状态码应为 ${status} ✗ 实测 ${srv.status}｜${String(JSON.stringify(srv.body)).slice(0, 200)}`);
  check(loc.status === status, `${label}：本地状态码应为 ${status} ✗ 实测 ${loc.status}｜${String(JSON.stringify(loc.body)).slice(0, 200)}`);
  check(srv.body.error_code === code, `${label}：服务端错误码应为 ${code} ✗ 实测 ${srv.body.error_code} ⇒ 判据口径要跟着权威改`);
  check(loc.body.error_code === code, `${label}：本地错误码应为 ${code} ✗ 实测 ${loc.body.error_code}`);
  const sd = srv.body.context && srv.body.context.detail;
  const ld = loc.body.context && loc.body.context.detail;
  check(typeof ld === "string" && ld.length > 0, `${label}：本地没给 context.detail ⇒ 调用方读不到原因 ✗`);
  check(sd === ld, `${label}：错误文案不同 ✗\n     服务端 ${sd}\n     本地     ${ld}`);
}
/** **取对象并比指定字段 ✓**（**∴ 两边各自的原子 id 不同 ⇒ `created_by`／`deleted_by` 不在此列 ✓**）。 */
async function compareObject(label, objectId, keys) {
  const [srv, loc] = await both("get_object", { object_id: objectId });
  check(srv.status === loc.status, `${label}：状态不同 ✗ 服务端 ${srv.status}｜本地 ${loc.status}`);
  if (!srv.body || !loc.body) { check(false, `${label}：有一边读不出 JSON ✗`); return [srv, loc]; }
  for (const k of keys) {
    check(k in srv.body, `${label}：服务端响应里没有「${k}」✗ ⇒ 权威口径变了，要改判据`);
    check(same(srv.body[k], loc.body[k]),
      `${label}：字段「${k}」不同 ✗\n     服务端 ${String(JSON.stringify(srv.body[k])).slice(0, 260)}\n     本地     ${String(JSON.stringify(loc.body[k])).slice(0, 260)}`);
  }
  return [srv, loc];
}
/** **两边活着对象的 id 集合必须一样 ✓**（**∴ 删除／复活只看「在不在列表里」✓**）。 */
async function liveIds(label) {
  const [srv, loc] = await both("list_objects", {});
  if (!srv.body || !loc.body) { check(false, `${label}：list_objects 有一边读不出 ✗`); return { s: [], l: [] }; }
  const s = (srv.body.objects || []).map((o) => o.object_id).sort();
  const l = (loc.body.objects || []).map((o) => o.object_id).sort();
  check(same(s, l), `${label}：活着对象集合不同 ✗ 服务端 ${JSON.stringify(s)}｜本地 ${JSON.stringify(l)}`);
  return { s, l };
}

// ── 公共前序：两层 ＋ master（adjustment）＋ 实例 ──
await both("create_layer", { layer_id: "L1" });
await both("create_layer", { layer_id: "L2" });
const mkMaster = (id) => both("add_adjustment", { layer_id: "L1", object_id: id, adjustment_type: "levels" });
const mkInstance = (id, master, extra = {}) => both("create_instance", {
  instance_id: id, layer_id: "L2", master_id: master,
  local_transform: { matrix: [1, 0, 0, 1, 5, 7], pivot: [3, 4] }, ...extra,
});

// ══ §A 成功路径：变换折叠 ＋ 类型口径 ＋ 变更集 ══
{
  await mkMaster("M1");
  await mkInstance("I1", "M1", { local_transform: { matrix: [2, 0, 0, 2, 0, 0], pivot: [3, 4] } });
  await both("move_object", { object_id: "M1", delta: { dx: 10, dy: 20 } });
  await both("move_object", { object_id: "I1", delta: { dx: 7, dy: 9 } });
  const [mS, mL] = await compareObject("§A master 的 move 折叠", "M1", ["type", "layer_id", "transform", "data"]);
  check(mS.body && same(mS.body.transform && mS.body.transform.matrix, [1, 0, 0, 1, 10, 20]),
    `§A 服务端 master 的变换应为 [1,0,0,1,10,20] ✗ 实测 ${JSON.stringify(mS.body && mS.body.transform)}`);
  const [i0S, i0L] = await compareObject("§A 实例的 move 折叠", "I1", ["type", "layer_id", "transform", "data"]);
  check(i0S.body && same(i0S.body.transform && i0S.body.transform.matrix, [1, 0, 0, 1, 7, 9]),
    `§A 服务端实例的变换应为 [1,0,0,1,7,9] ✗ 实测 ${JSON.stringify(i0S.body && i0S.body.transform)}`);

  const [sD, lD] = await both("detach_instance", { instance_id: "I1", object_id: "D1" });
  check(sD.status === 200 && lD.status === 200,
    `§A 两边都应 200 ✗ 服务端 ${sD.status}｜本地 ${lD.status}｜${String(JSON.stringify(lD.body)).slice(0, 220)}`);
  if (sD.body && lD.body) {
    check(sD.body.detached_id === "D1" && lD.body.detached_id === "D1",
      `§A detached_id 应为显式给的 D1 ✗ 服务端 ${sD.body.detached_id}｜本地 ${lD.body.detached_id}`);
    check(sD.body.removed_instance === "I1" && lD.body.removed_instance === "I1",
      `§A removed_instance 应为 I1 ✗ 服务端 ${sD.body.removed_instance}｜本地 ${lD.body.removed_instance}`);
    for (const [who, r] of [["服务端", sD], ["本地", lD]]) {
      check(typeof r.body.changeset_id === "string" && r.body.changeset_id.length > 0,
        `§A（${who}）回执缺 changeset_id ✗ ⇒ 调用方没法整组撤销`);
      check(Number.isInteger(r.body.head) && Number.isInteger(r.body.created_head)
        && r.body.head > r.body.created_head,
        `§A（${who}）head/created_head 应为「删实例 > 建副本」的整数 ✗ 实测 ${r.body.head}/${r.body.created_head}`);
    }
  }

  const [dS, dL] = await compareObject("§A 副本 D1", "D1", ["object_id", "layer_id", "type", "data", "transform"]);
  const expected = [2, 0, 0, 2, 24, 45];
  for (const [who, r] of [["服务端", dS], ["本地", dL]]) {
    check(r.body && r.body.transform && same(r.body.transform.matrix, expected),
      `§A（${who}）副本变换应为 [2,0,0,2,24,45] ✗ 实测 ${JSON.stringify(r.body && r.body.transform)}`
      + " ⇒ 合成顺序/操作数不对（不是「两边一致」就够 ✓：两边同错也绿）");
  }
  const masterData = (mS.body && mS.body.data) || {};
  const expectedType = masterData.type !== undefined ? masterData.type : "shape";
  for (const [who, r] of [["服务端", dS], ["本地", dL]]) {
    check(r.body && r.body.type === expectedType,
      `§A（${who}）副本 type 应为 ${JSON.stringify(expectedType)}（= master.data.type ?? "shape"）✗ 实测 ${JSON.stringify(r.body && r.body.type)}`);
  }
  check(dS.body && dL.body && same(dS.body.data, dL.body.data),
    "§A 副本 data 应与 master 的折叠 data 相同 ✗");

  const ids1 = await liveIds("§A detach 之后");
  check(!ids1.s.includes("I1") && !ids1.l.includes("I1"), "§A 实例 I1 应已从状态里删掉 ✗");
  check(ids1.s.includes("D1") && ids1.l.includes("D1"), "§A 副本 D1 应活着 ✗");

  // ══ §B 变更集：一把撤掉两步 ══
  const sR = await callServer("revert_changeset", { changeset_id: sD.body && sD.body.changeset_id });
  const lR = await localCall("revert_changeset", { changeset_id: lD.body && lD.body.changeset_id });
  check(sR.status === 200 && lR.status === 200,
    `§B revert_changeset 两边都应 200 ✗ 服务端 ${sR.status}｜本地 ${lR.status}｜${String(JSON.stringify(lR.body)).slice(0, 200)}`);
  check(sR.body && sR.body.reverted === 2, `§B 服务端这次撤销的原子数应为 2 ✗ 实测 ${sR.body && sR.body.reverted}`);
  check(lR.body && lR.body.reverted === 2, `§B 本地这次撤销的原子数应为 2 ✗ 实测 ${lR.body && lR.body.reverted}`);
  const ids2 = await liveIds("§B 撤销变更集之后");
  check(ids2.s.includes("I1") && ids2.l.includes("I1"), "§B 撤销后实例 I1 应复活 ✗ ⇒ tombstone 没进变更集（只撤了一半）");
  check(!ids2.s.includes("D1") && !ids2.l.includes("D1"), "§B 撤销后副本 D1 应从状态消失 ✗ ⇒ create 没进变更集");
  const [iS, iL] = await compareObject("§B 复活的实例", "I1", ["object_id", "type", "layer_id", "transform", "data"]);
  check(iS.status === 200 && iL.status === 200, "§B 撤销后两边都应能读到 I1 ✗");
}

{
  // ① 不是实例
  const [s1, l1] = await both("detach_instance", { instance_id: "M1" });
  compareError("§C① 不是实例", s1, l1, 400, "invalid_argument");
  // ② 实例不存在
  const [s2, l2] = await both("detach_instance", { instance_id: "NOPE" });
  compareError("§C② 实例不存在", s2, l2, 404, "reference_not_found");
  await mkMaster("M3");
  await mkInstance("I3", "M3");
  await both("delete_object", { object_id: "M3" });
  const [s3, l3] = await both("detach_instance", { instance_id: "I3" });
  compareError("§C③ master 已删", s3, l3, 409, "precondition_failed");
  await mkMaster("M2");
  await mkInstance("I2", "M2");
  const sM2 = await callServer("get_object", { object_id: "M2" });
  const lM2 = await localCall("get_object", { object_id: "M2" });
  const sCreate = sM2.body && sM2.body.created_by;
  const lCreate = lM2.body && lM2.body.created_by;
  check(typeof sCreate === "string" && typeof lCreate === "string",
    "§C④ 两边都应能用 created_by 找到 master 的创建原子 ✗");
  if (typeof sCreate === "string") await callServer("revert", { atom_id: sCreate });
  if (typeof lCreate === "string") await localCall("revert", { atom_id: lCreate });
  const [s4, l4] = await both("detach_instance", { instance_id: "I2" });
  compareError("§C④ master 创建被撤", s4, l4, 404, "reference_not_found");
  await mkMaster("M5");
  await mkInstance("I5", "M5");
  await both("set_property", { object_id: "I5", key: "master_ref", value: { local_transform: { matrix: [1, 0, 0, 1, 0, 0], pivot: [0, 0] } } });
  const [s5, l5] = await both("detach_instance", { instance_id: "I5" });
  compareError("§C⑤ 缺 master_ref.object_id", s5, l5, 400, "invalid_argument");
}

{
  await mkMaster("M4");
  await mkInstance("I4", "M4");
  await both("delete_object", { object_id: "I4" });
  const [sD, lD] = await both("detach_instance", { instance_id: "I4", object_id: "D4" });
  compareError("§D 已删实例的脱离", sD, lD, 409, "precondition_failed");
  const [dS, dL] = await compareObject("§D 半成品副本 D4", "D4", ["object_id", "layer_id", "type", "data", "transform"]);
  check(dS.status === 200 && dL.status === 200,
    `§D 两边都应留下半成品副本 D4（服务端行为如此）✗ 服务端 ${dS.status}｜本地 ${dL.status}`);
  await liveIds("§D 之后");
}

{
  await mkMaster("M6");
  await mkInstance("I6", "M6");
  const MARK = { tint: "override-from-set-property" };
  await both("set_property", { object_id: "M6", key: "override", value: MARK });
  const sM6 = await callServer("get_object", { object_id: "M6" });
  const sMark = sM6.body && sM6.body.data && sM6.body.data.override;
  check(same(sMark, MARK),
    `§E1 权威前提：服务端 master 的 data 应含 override ✗ 实测 ${String(JSON.stringify(sMark)).slice(0, 160)} ⇒ 服务端口径变了要回来改这条`);
  const eS = await callServer("detach_instance", { instance_id: "I6", object_id: "E1S" });
  const eL = await localCall("detach_instance", { instance_id: "I6", object_id: "E1L" });
  check(eS.status === 200 && eL.status === 200,
    `§E1 脱离应成功 ✗ 服务端 ${eS.status}｜本地 ${eL.status}｜${String(JSON.stringify(eL.body)).slice(0, 200)}`);
  const eLS = await callServer("get_object", { object_id: "E1S" });
  const eLL = await localCall("get_object", { object_id: "E1L" });
  const copyMarkS = eLS.body && eLS.body.data && eLS.body.data.override;
  const copyMarkL = eLL.body && eLL.body.data && eLL.body.data.override;
  check(same(copyMarkS, MARK), `§E1 服务端副本 data 应带 override ✗ 实测 ${String(JSON.stringify(copyMarkS)).slice(0, 160)}`);
  check(same(copyMarkL, MARK),
    `§E1 本地副本 data 缺 override ⇒ 用了裸净荷而非折叠 data ✗ 实测 ${String(JSON.stringify(copyMarkL)).slice(0, 160)}`);

  await mkMaster("M7");
  await mkInstance("I7", "M7");
  const [sC, lC] = await both("detach_instance", { instance_id: "I7", object_id: "M7" });
  compareError("§E2 副本撞 id", sC, lC, 409, "precondition_failed");
  const sIds = (await (await nativeFetch(`${BASE}/api/tools/list_objects?token=${TOKEN}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: SERVER_DOC, actor: "human:judge", session: "session:judge" }),
  })).json()).objects.map((o) => o.object_id);
  const lIds = (await localCall("list_objects", {})).body.objects.map((o) => o.object_id);
  check(sIds.includes("I7") && lIds.includes("I7"),
    `§E2 撞 id 被拒后实例 I7 两边都应还在（第一步都没成 ⇒ 不许 tombstone）✗ 服务端 ${sIds}｜本地 ${lIds}`);
}

if (bad.length) {
  console.log(`✗ PWA 本地 detach_instance 与服务端同口径：${bad.length} 条不符`);
  for (const m of bad) console.log("   · " + m);
  process.exit(1);
}
console.log("✓ PWA 本地 detach_instance 与服务端同口径（变换合成逐位相同／副本数据与类型／"
  + "一个变更集可整体撤销／五条报错逐字／已删实例的 409 与半成品副本同形）");
