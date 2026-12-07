#!/usr/bin/env node
// criterion-target: server  ## 运行器据此决定是否注入 render=client（测服务端工程包下载（url／blob_hash 只有服务端有））

const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
//
//
//
//   * `write_export_project` 把 `store.put(&tar)` 换成 `store.put(b"not a tar")`
//
// 用法：node scripts/browser-project-download.mjs <viewer-url> [base] [token] [cdpPort] [downloadDir]
import { sleep } from "./lib/criteria-harness.mjs";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, rmSync, statSync } from "node:fs";

const url = process.argv[2];
const baseArg = process.argv[3] || "";
const tokenArg = process.argv[4] || "";
const port = process.argv[5] || process.env.CDP_PORT || "9333";
const dir = process.argv[6] || process.env.YANSHI_DL_DIR || "/var/tmp/yanshi-project-dl";
if (!url) {
  console.error(
    "用法: node scripts/browser-project-download.mjs <viewer-url> [base] [token] [cdpPort] [downloadDir]",
  );
  process.exit(2);
}
const failures = [];
const check = (label, ok, detail) => {
  console.log((ok ? "  ✓ " : "  ✗ ") + label + (detail ? "｜" + detail : ""));
  if (!ok) failures.push(label);
};

const parsed = new URL(url);
const base = baseArg || parsed.origin;
const doc = parsed.searchParams.get("doc") || "";
const token = tokenArg || parsed.searchParams.get("token") || "";
if (!doc || !token) {
  console.error("判据无法运行：viewer URL 里没有 doc / token（不是通过）");
  process.exit(1);
}
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

rmSync(dir, { recursive: true, force: true });
mkdirSync(dir, { recursive: true });

const postTool = async (name, args) => {
  try {
    return (
      await fetch(`${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(args || {}),
      })
    ).json();
  } catch (error) {
    console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上服务端：" + error.message + " ⇒ 退出码 3");
    process.exit(3);
  }
};

await postTool("create_layer", { layer_id: "dl_layer", name: "dl" });
const filled = await postTool("fill", {
  layer_id: "dl_layer",
  data: { color: { r: 40, g: 180, b: 120, a: 255 }, region: { x: 0, y: 0, w: 96, h: 72 } },
});
if (!filled || filled.ok !== true) {
  console.error("判据无法运行：造内容失败（不是通过）⇒ " + JSON.stringify(filled).slice(0, 160));
  process.exit(1);
}
const pixels = Buffer.alloc(16 * 16 * 4);
for (let i = 0; i < 16 * 16; i += 1) {
  pixels[i * 4] = i % 256;
  pixels[i * 4 + 1] = 70;
  pixels[i * 4 + 2] = 190;
  pixels[i * 4 + 3] = 255;
}
const uploaded = await (
  await fetch(`${base}/api/blob?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`, {
    method: "POST",
    headers: { "content-type": "image/x-yanshi-raw" },
    body: pixels,
  })
).json();
const image = await postTool("import_image", {
  layer_id: "dl_layer",
  bitmap: { blob_hash: uploaded.blob_hash, size: uploaded.size, mime_type: uploaded.mime_type },
  region: { x: 0, y: 0, w: 16, h: 16 },
});
if (!uploaded || uploaded.ok !== true || !image || image.ok !== true) {
  console.error(
    "判据无法运行：造 blob 失败（不是通过）⇒ " +
      JSON.stringify({ uploaded, image }).slice(0, 200),
  );
  process.exit(1);
}

let targets;
try {
  targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
} catch (error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");
  process.exit(3);
}
const page = targets.find((target) => target.type === "page");
if (!page) {
  console.error("没有页面目标 ⇒ 判据无效");
  process.exit(1);
}
const socket = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1;
const pending = new Map();
socket.onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    pending.get(message.id)(message);
    pending.delete(message.id);
  }
};
await new Promise((open) => {
  socket.onopen = open;
});
const send = (method, params) =>
  new Promise((resolve) => {
    const id = nextId++;
    pending.set(id, resolve);
    socket.send(JSON.stringify({ id, method, params: params || {} }));
  });
const evaluate = async (expression) =>
  (await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result?.result?.value;

await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Page.setDownloadBehavior", { behavior: "allow", downloadPath: dir }).catch(() => undefined);
await send("Browser.setDownloadBehavior", {
  behavior: "allow",
  downloadPath: dir,
  eventsEnabled: true,
}).catch(() => undefined);

await send("Page.navigate", { url });
let ready = false;
for (let i = 0; i < 60; i += 1) {
  await sleep(300);
  try {
    if (
      await evaluate(
        'document.readyState === "complete" && !!document.getElementById("projectExport") && !!(window.yanshiStats && window.yanshiStats.projectExportReady)',
      )
    ) {
      ready = true;
      break;
    }
  } catch (_) {
    /* 还没就绪 ⇒ 继续等 ✓ */
  }
}
check("查看器就绪（#projectExport 的处理器已挂上）", ready);
if (!ready) {
  socket.close();
  process.exit(1);
}

// ③ **走真实用户路径**：点那个按钮 ✓（不是直接调工具 ✓）。
const clicked = await evaluate(
  '(() => { const b = document.getElementById("projectExport"); if (!b) return "no-button"; b.click(); return "clicked"; })()',
);
check("点到了「导出工程」按钮", clicked === "clicked", String(clicked));

let files = [];
let stable = false;
for (let i = 0; i < 100; i += 1) {
  await sleep(200);
  const seen = readdirSync(dir).filter((name) => !name.endsWith(".crdownload"));
  if (seen.length > 0) {
    const first = statSync(`${dir}/${seen[0]}`);
    await sleep(200);
    let again = null;
    try {
      again = statSync(`${dir}/${seen[0]}`);
    } catch (_) {
      /* 还在写 */
    }
    if (again && again.size === first.size && first.size > 0) {
      files = seen;
      stable = true;
      break;
    }
  }
}
check("点导出后下载目录里出现了一个文件", stable && files.length > 0, JSON.stringify(files));
if (!stable || files.length === 0) {
  console.log("  下载目录：" + JSON.stringify(readdirSync(dir)));
  const info = await evaluate('(document.getElementById("projectInfo")||{}).textContent');
  const report = await evaluate("window.yanshiStats && window.yanshiStats.lastProjectExport");
  const logTail = await evaluate("(document.getElementById('log')||{}).textContent");
  console.log("  页面 projectInfo：" + JSON.stringify(info));
  console.log("  页面 lastProjectExport：" + JSON.stringify(report));
  console.log("  页面日志尾部：" + String(logTail || "").slice(0, 300));
  socket.close();
  process.exit(1);
}

const filePath = `${dir}/${files[0]}`;
const downloaded = readFileSync(filePath);
console.log(`  下载文件：${files[0]}（${downloaded.length} 字节）`);
check("下载文件名以 .yanshi 结尾（查看器给的是包名）", files[0].endsWith(".yanshi"), files[0]);
check("下载下来的不是空文件", downloaded.length > 0, String(downloaded.length));

const report = await evaluate("window.yanshiStats && window.yanshiStats.lastProjectExport");
check(
  "查看器记下了这次导出的 url / filename / bytes",
  Boolean(report) && typeof report.url === "string" && report.url.length > 0,
  JSON.stringify(report).slice(0, 160),
);
const href = report && typeof report.url === "string" ? report.url : "";
check(
  "回执里的字节数等于下载下来的字节数",
  Boolean(report) && Number(report.bytes) === downloaded.length,
  `回执 ${report && report.bytes} vs 文件 ${downloaded.length}`,
);

if (href) {
  const response = await fetch(new URL(href, base));
  const served = Buffer.from(await response.arrayBuffer());
  check("回执里的 url 能取到字节（HTTP 200）", response.ok, `status=${response.status}`);
  check(
    "下载文件与服务端 URL 上的包**逐字节相同**（SHA-256）",
    served.length === downloaded.length && sha256(served) === sha256(downloaded),
    `url ${served.length}B ${sha256(served).slice(0, 16)}… vs 文件 ${downloaded.length}B ${sha256(downloaded).slice(0, 16)}…`,
  );
  check(
    "服务端那份包的哈希 = 回执里的 blob_hash（内容寻址自证）",
    Boolean(report.blob_hash) && String(report.blob_hash).endsWith(sha256(served)),
    `${report && report.blob_hash} vs sha256:${sha256(served)}`,
  );
} else {
  check("回执里有 url（否则无法核对下载的是什么）", false);
}

const destId = "dl_import_" + Date.now().toString(36);
const begun = await (
  await fetch(`${base}/api/documents/import?begin=1`, { method: "POST" })
).json();
let imported = null;
if (!begun || !begun.ok) {
  check("导入会话能开始（分片协议）", false, JSON.stringify(begun).slice(0, 160));
} else {
  const chunk = Math.max(1, Math.min(Number(begun.max_chunk_bytes) || 1 << 20, 1 << 20));
  let offset = Number(begun.received) || 0;
  let uploadError = "";
  while (offset < downloaded.length) {
    const slice = downloaded.subarray(offset, offset + chunk);
    const step = await (
      await fetch(
        `${base}/api/documents/import?upload=${encodeURIComponent(begun.upload_id)}&offset=${offset}`,
        { method: "POST", body: slice },
      )
    ).json();
    if (!step || step.ok !== true) {
      uploadError = JSON.stringify(step).slice(0, 160);
      break;
    }
    offset = Number(step.received);
  }
  check("下载下来的字节能整包上传", uploadError === "" && offset === downloaded.length, uploadError || `${offset} 字节`);
  if (!uploadError && offset === downloaded.length) {
    imported = await (
      await fetch(
        `${base}/api/documents/import?upload=${encodeURIComponent(begun.upload_id)}&finish=1&doc_id=${encodeURIComponent(destId)}`,
        { method: "POST" },
      )
    ).json();
    check("下载下来的包能被导入路径读懂并导入", imported && imported.ok === true, JSON.stringify(imported).slice(0, 200));
    check(
      "导入还原出了原子与 blob（不是空壳）",
      Boolean(imported) && Number(imported.atoms) >= 2 && Number(imported.blobs) >= 1,
      `atoms=${imported && imported.atoms} blobs=${imported && imported.blobs}`,
    );
  }
}

socket.close();
console.log(
  failures.length
    ? `  结论：${failures.length} 条不成立 ✗ ⇒ 浏览器下载工程包这条路没有闭环`
    : "  结论：查看器点导出 ⇒ 本机得到一个与服务端 URL 逐字节相同、且导入得回去的工程包 ✓",
);
process.exit(failures.length ? 1 : 0);
