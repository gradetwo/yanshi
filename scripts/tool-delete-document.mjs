#!/usr/bin/env node
// **真正删除一份文档**判据（产品负责人报的缺口 ③）。
//
//
//   ⑤ **两个面**（产品负责人的硬要求 ✓）：同一件事在 **HTTP 路由**与 **工具层**都能做 ✓ ——
//      工具的调用走 `POST /api/tools/delete_document`（与 MCP **同一个注册表** ✓），
//
// 用法：node scripts/tool-delete-document.mjs <base-url> [docId] [token]
installUncaughtGuard();
import { installUncaughtGuard, sleep } from "./lib/criteria-harness.mjs";
import { existsSync, utimesSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { createConnection } from "node:net";
import { randomBytes } from "node:crypto";
import { join } from "node:path";

const base = process.argv[2];
if (!base) {
  console.error("用法: node scripts/tool-delete-document.mjs <base-url>");
  process.exit(2);
}
let bad = 0;
const check = (label, ok, detail) => {
  console.log((ok ? "  ✓ " : "  ✗ ") + label + (detail ? "｜" + detail : ""));
  if (!ok) bad += 1;
};
const json = async (path, init) => {
  const response = await fetch(base + path, init);
  const text = await response.text();
  let value = null;
  try {
    value = JSON.parse(text);
  } catch (_) {
    value = { _raw: text.slice(0, 200) };
  }
  return { status: response.status, value };
};
const postJson = (path, body) =>
  json(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
const listIds = async () => {
  const value = (await json("/api/documents")).value;
  return new Set(((value && value.documents) || []).map((doc) => doc.doc_id));
};
const makeDoc = async (docId, role) => {
  const created = await postJson(
    `/api/documents${role ? `?role=${role}` : ""}`,
    { doc_id: docId, width: 64, height: 48 },
  );
  return created.value && created.value.token;
};

const A = "crit_delete_a";
const B = "crit_delete_b";
const C = "crit_delete_c";
const D = "crit_delete_inuse";
const MISSING = "crit_delete_never_existed";
const tokenA = await makeDoc(A);
const tokenB = await makeDoc(B);
await makeDoc(C);
const tokenD = await makeDoc(D);
// **工具面的会话改用 owner 令牌**（第三方审计 P2-N1）：`document_id` 是**被删文档** ✓，
const TOOLDOC = "crit_delete_tool_session";
const tokenTool = await makeDoc(TOOLDOC, "owner");
if (!tokenTool) {
  console.error("判据无法运行：建不出 owner 会话文档（不是通过）");
  process.exit(1);
}
if (!tokenA || !tokenB || !tokenD) {
  console.error("判据无法运行：建不出夹具文档（不是通过）");
  process.exit(1);
}

/// **保持连接**的 WebSocket 客户端 ✓（订阅要**一直挂着** ✓ —— 握手完就断的探针测不出"正在使用中" ✗）。
const openSocket = (docId, token) =>
  new Promise((resolve, reject) => {
    const host = new URL(base);
    const socket = createConnection({ host: host.hostname, port: Number(host.port) }, () => {
      socket.write(
        [
          `GET /ws?doc=${encodeURIComponent(docId)}&token=${encodeURIComponent(token)} HTTP/1.1`,
          `Host: ${host.host}`,
          "Upgrade: websocket",
          "Connection: Upgrade",
          `Sec-WebSocket-Key: ${randomBytes(16).toString("base64")}`,
          "Sec-WebSocket-Version: 13",
        ].join("\r\n") + "\r\n\r\n",
      );
    });
    let seen = "";
    socket.on("data", (chunk) => {
      seen += chunk.toString("latin1");
      if (seen.includes("\r\n\r\n")) {
        if (seen.includes("101")) resolve(socket);
        else {
          socket.destroy();
          reject(new Error(seen.split("\r\n")[0]));
        }
      }
    });
    socket.on("error", reject);
    setTimeout(() => reject(new Error("WS 握手超时")), 5000);
  });

const deleteVia = (docId) =>
  json(`/api/tools/delete_document?doc=${encodeURIComponent(TOOLDOC)}&token=${encodeURIComponent(tokenTool)}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ document_id: docId }),
  });

const before = await listIds();
const missing = await json(
  `/api/documents/${MISSING}?confirm=${MISSING}`,
  { method: "DELETE" },
);
check(
  "删一份不存在的文档 ⇒ `reference_not_found`（不是静默成功）",
  missing.status === 404 && missing.value && missing.value.error_code === "reference_not_found",
  "status=" + missing.status + " " + JSON.stringify(missing.value).slice(0, 160),
);
const afterMissing = await listIds();
check(
  "这次失败没有改变文档列表",
  before.size === afterMissing.size,
  before.size + " ⇒ " + afterMissing.size,
);

const noConfirm = await json(`/api/documents/${A}`, { method: "DELETE" });
const wrongConfirm = await json(`/api/documents/${A}?confirm=${B}`, { method: "DELETE" });
check(
  "不带 confirm ⇒ 400（删除不可逆，要再写一遍 id）",
  noConfirm.status === 400,
  "status=" + noConfirm.status + " " + JSON.stringify(noConfirm.value).slice(0, 140),
);
check(
  "confirm 对不上 ⇒ 400",
  wrongConfirm.status === 400,
  "status=" + wrongConfirm.status + " " + JSON.stringify(wrongConfirm.value).slice(0, 140),
);
check("两次被拒的删除都没有动文档 A", (await listIds()).has(A), "A 仍在列表里");

const socket = await openSocket(A, tokenA);
await sleep(300);
const inUse = await json(`/api/documents/${A}?confirm=${A}`, { method: "DELETE" });
check(
  "文档有实时连接时删除 ⇒ `conflict`（不是成功、也不是半删）",
  inUse.status === 409 && inUse.value && inUse.value.error_code === "conflict",
  "status=" + inUse.status + " " + JSON.stringify(inUse.value).slice(0, 180),
);
check("被拒绝的删除之后，文档 A **还在列表里**", (await listIds()).has(A), "A 仍在");
const stillReadable = await json(`/api/documents/${A}?token=${encodeURIComponent(tokenA)}`);
check(
  "被拒绝的删除之后，文档 A 的内容**仍然读得到**",
  stillReadable.status === 200 && stillReadable.value && stillReadable.value.ok === true,
  "status=" + stillReadable.status,
);

socket.destroy();
let removed = { status: 0, value: null };
for (let attempt = 0; attempt < 20; attempt += 1) {
  removed = await json(`/api/documents/${A}?confirm=${A}`, { method: "DELETE" });
  if (removed.status === 200) break;
  await sleep(250);
}
check(
  "连接关掉之后删除成功（`ok` 与 `deleted` 都为真 —— 回执要能被两处都读懂）",
  removed.status === 200 && removed.value && removed.value.ok === true &&
    removed.value.deleted === true,
  "status=" + removed.status + " " + JSON.stringify(removed.value).slice(0, 180),
);
const afterDelete = await listIds();
check("删掉的文档从 `GET /api/documents` 里消失", !afterDelete.has(A), "A 在列表里=" + afterDelete.has(A));
check("同一次删除**没有误伤**别的文档", afterDelete.has(B) && afterDelete.has(C), "B/C 仍在");
const workspace = process.env.YANSHI_WORKSPACE;
if (workspace) {
  const dir = join(workspace, "docs", A);
  check("磁盘上的文档目录真的没了", !existsSync(dir), dir);
} else {
  console.log("  ⊘ 没有 YANSHI_WORKSPACE ⇒ 跳过「磁盘目录已消失」这一条（不是通过）");
}

// ⑤ **关闭 ≠ 删除**：关闭那条路仍然只关内存。
const closed = await postJson(
  `/api/documents/${B}/close?token=${encodeURIComponent(tokenB)}`,
  {},
);
check(
  "`POST /api/documents/<id>/close` 仍然只关内存（`deleted: false`）",
  closed.status === 200 && closed.value && closed.value.deleted === false,
  "status=" + closed.status + " " + JSON.stringify(closed.value).slice(0, 180),
);
check("关闭之后文档 B **仍在列表里**（关闭不是删除）", (await listIds()).has(B), "B 仍在");

// ⑥ **工具层（MCP 同一个注册表）**：同一个能力、同一种失败。
const catalog = (await json("/api/tools")).value;
const spec = ((catalog && catalog.tools) || []).find((tool) => tool.name === "delete_document");
check(
  "工具清单里有 `delete_document`（Web 与 MCP 共用同一份清单）",
  Boolean(spec) && Boolean(spec.inputSchema),
  JSON.stringify(spec || {}).slice(0, 160),
);
check(
  "它的必填参数是 `document_id`（与会话 `doc_id` 分开 —— 否则「删不存在」会先被创建出来）",
  Boolean(spec) &&
    Array.isArray(spec.inputSchema.required) &&
    spec.inputSchema.required.includes("document_id"),
  JSON.stringify((spec && spec.inputSchema && spec.inputSchema.required) || []),
);
const editorCross = await json(
  `/api/tools/delete_document?doc=${encodeURIComponent(B)}&token=${encodeURIComponent(tokenB)}`,
  {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ document_id: C }),
  },
);
check(
  "editor 令牌跨文档删 ⇒ `permission_denied` 且目标仍在（作用域闸）",
  editorCross.value && editorCross.value.ok === false &&
    editorCross.value.error_code === "permission_denied" &&
    (await listIds()).has(C),
  "status=" + editorCross.status + " " + JSON.stringify(editorCross.value).slice(0, 160),
);
const toolMissing = await deleteVia(MISSING);
check(
  "工具面删不存在的文档 ⇒ **与路由同一个** `reference_not_found`",
  toolMissing.value && toolMissing.value.ok === false &&
    toolMissing.value.error_code === missing.value.error_code,
  "工具=" + JSON.stringify(toolMissing.value).slice(0, 120),
);
const socketD = await openSocket(D, tokenD);
await sleep(300);
const toolInUse = await deleteVia(D);
check(
  "工具面删正在使用中的文档 ⇒ **与路由同一个** `conflict`",
  toolInUse.value && toolInUse.value.ok === false && toolInUse.value.error_code === inUse.value.error_code,
  "工具=" + JSON.stringify(toolInUse.value).slice(0, 160),
);
socketD.destroy();
await sleep(400);
let toolDeleted = { status: 0, value: null };
for (let attempt = 0; attempt < 20; attempt += 1) {
  toolDeleted = await deleteVia(D);
  if (toolDeleted.status === 200) break;
  await sleep(250);
}
check(
  "工具面**真的删掉**了文档 D（不是只关内存）",
  toolDeleted.status === 200 && toolDeleted.value && toolDeleted.value.ok === true &&
    toolDeleted.value.deleted === true &&
    !(await listIds()).has(D),
  "status=" + toolDeleted.status + " " + JSON.stringify(toolDeleted.value).slice(0, 180),
);
check(
  "工具面返回的回执与路由**同一形状**（`deleted` / `freed_bytes` / `blobs_deleted` 等）",
  toolDeleted.value &&
    typeof toolDeleted.value.freed_bytes === "number" &&
    typeof toolDeleted.value.blobs_deleted === "number" &&
    typeof toolDeleted.value.blob_bytes_freed === "number" &&
    typeof toolDeleted.value.blobs_shared_kept === "number",
  JSON.stringify(toolDeleted.value).slice(0, 200),
);
check(
  "回执**明说别的来源的孤儿不在范围内**（不冒领「磁盘全清干净了」）",
  toolDeleted.value && /孤儿/.test(String(toolDeleted.value.note || "")),
  String((toolDeleted.value && toolDeleted.value.note) || "").slice(0, 180),
);

const S1 = "crit_delete_share_1";
const S2 = "crit_delete_share_2";
const OWNER = "crit_delete_only_1";
const tokenS1 = await makeDoc(S1);
const tokenS2 = await makeDoc(S2);
const tokenOwner = await makeDoc(OWNER);
const createLayerIn = (doc, token, layer) =>
  json(`/api/tools/create_layer?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ layer_id: layer, name: layer }),
  });
const bitmap = (seed) => {
  const bytes = Buffer.alloc(8 * 8 * 4);
  for (let i = 0; i < 64; i += 1) {
    bytes[i * 4] = seed;
    bytes[i * 4 + 1] = (i * 3) % 256;
    bytes[i * 4 + 2] = 200;
    bytes[i * 4 + 3] = 255;
  }
  return bytes;
};
const putBlob = async (doc, token, bytes) =>
  (await json(`/api/blob?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`, {
    method: "POST",
    headers: { "content-type": "image/x-yanshi-raw" },
    body: bytes,
  })).value;
const useBlob = async (doc, token, hash, size) => {
  await createLayerIn(doc, token, "L");
  return json(
    `/api/tools/import_image?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        layer_id: "L",
        bitmap: { blob_hash: hash, size, mime_type: "image/x-yanshi-raw" },
        region: { x: 0, y: 0, w: 8, h: 8 },
      }),
    },
  );
};
const renderHashOf = async (doc, token) => {
  const value = (await json(
    `/api/tools/render_region?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ region: { x: 0, y: 0, w: 8, h: 8 }, raw: true }),
    },
  )).value;
  const match = /\/(?:api\/)?blob\/([^?]+)/.exec((value && value.raw_url) || "");
  return match ? match[1] : "";
};
const sharedBlob = await putBlob(S1, tokenS1, bitmap(10));
const uniqueBlob = await putBlob(OWNER, tokenOwner, bitmap(99));
check("夹具：两个 blob 都已入库", Boolean(sharedBlob && sharedBlob.blob_hash && uniqueBlob && uniqueBlob.blob_hash));
await useBlob(S1, tokenS1, sharedBlob.blob_hash, sharedBlob.size);
await useBlob(S2, tokenS2, sharedBlob.blob_hash, sharedBlob.size);
await useBlob(OWNER, tokenOwner, uniqueBlob.blob_hash, uniqueBlob.size);
const beforeS2 = await renderHashOf(S2, tokenS2);
check("夹具：第二份文档能渲染出像素", beforeS2.length > 0, beforeS2);

const deleteS1 = await json(`/api/documents/${S1}?confirm=${S1}`, { method: "DELETE" });
check(
  "删掉共享那份 ⇒ 回执说**没有**删掉被别处引用的 blob",
  deleteS1.value && deleteS1.value.blobs_deleted === 0 && deleteS1.value.blobs_shared_kept >= 1,
  JSON.stringify(deleteS1.value).slice(0, 200),
);
const sharedStillThere = await json(
  `/api/blob/${sharedBlob.blob_hash}?doc=${S2}&token=${tokenS2}`,
);
check(
  "共享 blob **仍然在存储里**（直接取得到）",
  sharedStillThere.status === 200,
  "status=" + sharedStillThere.status,
);
const afterS2 = await renderHashOf(S2, tokenS2);
check(
  "第二份文档**照常渲染，且像素与删除前逐像素相同**",
  afterS2.length > 0 && afterS2 === beforeS2,
  "删前 " + beforeS2 + " ｜ 删后 " + afterS2,
);
await postJson(`/api/documents/${S2}/close?token=${encodeURIComponent(tokenS2)}`, {});
const reopened = await postJson("/api/documents", { doc_id: S2, width: 8, height: 8 });
const reopenedToken = reopened.value && reopened.value.token;
const afterReload = await renderHashOf(S2, reopenedToken || "");
check(
  "关掉再从磁盘打开第二份 ⇒ 仍然**渲染成功且像素不变**（共享 blob 真的还在）",
  afterReload.length > 0 && afterReload === beforeS2,
  "删前 " + beforeS2 + " ｜ 重新装载后 " + (afterReload || "(渲染失败)"),
);

// **GC 隔离包（`39511fc6`）之后 `delete_document` 只删年龄 ≥60 秒的 blob**（新鲜的进
const blobHex = String(uniqueBlob.blob_hash || "").replace(/^sha256:/, "");
const blobFile = workspace && blobHex.length === 64
  ? join(workspace, "blobs", "sha256", blobHex.slice(0, 2), blobHex.slice(2, 4), blobHex)
  : null;
let backdated = false;
if (blobFile && existsSync(blobFile)) {
  const old = new Date(Date.now() - 120000);
  utimesSync(blobFile, old, old);
  backdated = true;
} else {
  console.log("  ⊘ 没能回拨独占 blob 的 mtime（没有 YANSHI_WORKSPACE 或不在预期路径）⇒ 下面改测「新鲜推迟」契约（不是通过）");
}
const deleteOwner = await json(`/api/documents/${OWNER}?confirm=${OWNER}`, { method: "DELETE" });
check(
  backdated
    ? "只有它引用的 blob 被**真的删掉**（回执计数 ≥1）"
    : "没能回拨 mtime ⇒ 断新契约：新鲜的独占 blob 被 `blobs_deferred_fresh` 拦下（≥1）且没被删",
  backdated
    ? deleteOwner.value && deleteOwner.value.blobs_deleted >= 1 && deleteOwner.value.blob_bytes_freed > 0
    : deleteOwner.value && deleteOwner.value.blobs_deleted === 0 && deleteOwner.value.blobs_deferred_fresh >= 1,
  JSON.stringify(deleteOwner.value).slice(0, 200),
);
const uniqueGone = await json(
  `/api/blob/${uniqueBlob.blob_hash}?doc=${S2}&token=${tokenS2}`,
);
check(
  backdated ? "那个独占 blob 在存储里**真的没了**（404）" : "没能回拨 mtime ⇒ 那个新鲜 blob 应当**还在**（200）",
  backdated ? uniqueGone.status === 404 : uniqueGone.status === 200,
  "status=" + uniqueGone.status,
);

// ⑦ MCP 二进制自己的清单里也必须真有这个名字（工具清单一致 ≠ MCP 面真能调 ✓）。
const mcpBin =
  process.env.YANSHI_MCP_BIN ||
  [
    join("target", "debug", "yanshi-mcp"),
    process.env.CARGO_TARGET_DIR ? join(process.env.CARGO_TARGET_DIR, "debug", "yanshi-mcp") : null,
  ]
    .filter(Boolean)
    .find((candidate) => existsSync(candidate)) ||
  join("target", "debug", "yanshi-mcp");
if (existsSync(mcpBin)) {
  try {
    const raw = execFileSync(mcpBin, ["--list-tools", "--profiles", "core"], {
      encoding: "utf8",
      timeout: 60000,
    });
    const names = (JSON.parse(raw).tools || []).map((tool) => tool.name);
    check(
      "MCP 的 core 清单里也有 `delete_document`",
      names.includes("delete_document"),
      "core 工具数 " + names.length,
    );
  } catch (error) {
    check("MCP 的 core 清单可读", false, String(error).slice(0, 160));
  }
} else {
  check("找得到 MCP 可执行文件（否则「两个面」缺一半）", false, mcpBin);
}

console.log(
  bad
    ? `  结论：${bad} 条不成立 ✗（删除还不诚实，或只有一个面）`
    : "  结论：真删、反例清楚、路由与工具两个面一致 ✓",
);
process.exit(bad ? 1 : 0);
