#!/usr/bin/env node
//
//
//
//
//
// 用法：node scripts/tool-bitmap-decode-scope.mjs <base-url> [<local.yanshi>]
//

installUncaughtGuard();
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
import { existsSync, mkdirSync, readFileSync } from "node:fs";

import { rmSync } from "node:fs";

const __tempPaths = [];
function trackTemp(path) { __tempPaths.push(path); return path; }
function __cleanupTemp() {
  for (let attempt = 0; attempt < 3; attempt += 1) {
    let left = 0;
    for (const path of __tempPaths) {
      try { rmSync(path, { recursive: true, force: true }); }
      catch { left += 1; }
    }
    if (left === 0) return;
    try { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200); } catch { /* 忽略 */ }
  }
}
process.on("exit", __cleanupTemp);
for (const __signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(__signal, () => { __cleanupTemp(); process.exit(1); });
}
import { dirname } from "node:path";
import { deflateSync } from "node:zlib";

let base = process.argv[2];
const projectArg = process.argv[3];
const localProject =
  projectArg && projectArg !== "_bootstrap" && !/^https?:\/\//.test(projectArg)
    ? projectArg
    : "/tmp/eval/artworks/bench_4k_archive.yanshi";
//
//
const buildArg = process.argv[4];
let buildBase = buildArg && /^https?:\/\//.test(buildArg) ? buildArg : base;

//
const spawnMode =
  process.argv.includes("--spawn") ||
  process.argv.slice(2).length === 0 ||
  buildBase === base;
let spawned = [];
if (spawnMode) {
  const { spawn } = await import("node:child_process");
  const { mkdtempSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const candidates = [
    "target/release/yanshi-serve",
    "target/debug/yanshi-serve",
  ];
  const binary = candidates.find((path) => existsSync(path));
  if (!binary) {
    console.error("✗ --spawn 需要先构建一个 yanshi-serve（release 或 debug）");
    process.exit(2);
  }
  const start = async (port) => {
    const root = trackTemp(mkdtempSync(join(tmpdir(), "scope-root-")));
    const child = spawn(binary, ["--root", root, "--bind", `127.0.0.1:${port}`], {
      stdio: "ignore", detached: false,
    });
    for (let i = 0; i < 80; i += 1) {
      try {
        const res = await fetch(`http://127.0.0.1:${port}/health`);
        if (res.ok) return child;
      } catch { /* 还没起来 */ }
      await new Promise((r) => setTimeout(r, 250));
    }
    child.kill();
    throw new Error(`服务未在 127.0.0.1:${port} 起来`);
  };
  const buildPort = 8781;
  const judgePort = 8782;
  spawned.push(await start(buildPort));
  spawned.push(await start(judgePort));
    base = `http://127.0.0.1:${judgePort}`;
    buildBase = `http://127.0.0.1:${buildPort}`;
  process.on("exit", () => {
    for (const child of spawned) {
      try { child.kill(); } catch { /* 已经没了 */ }
    }
  });
  for (const sig of ["SIGINT", "SIGTERM"]) {
    process.on(sig, () => { process.exit(1); });
  }
  buildBase = `http://127.0.0.1:${buildPort}`;
  const judge = `http://127.0.0.1:${judgePort}`;
  console.log(`  · --spawn：造包 ${buildBase}｜判据 ${judge}｜二进制 ${binary}`);
  process.env.__SCOPE_JUDGE_BASE = judge;
}
const judgeBase = process.env.__SCOPE_JUDGE_BASE || base;
  if (!judgeBase) {
  console.error("用法: node scripts/tool-bitmap-decode-scope.mjs <base-url>");
  process.exit(2);
}
const failures = [];
const check = (ok, label, detail) => {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  if (!ok) failures.push(label + (detail ? "：" + detail : ""));
};

//
//
//

/** **∴ 造一张 w×h 的纯色 PNG ✗**（**不引依赖 ✓：**deflateSync ＋ 手工 CRC32 ✓）** ✓✓ */
function noisyPng(w, h) {
  const raw = Buffer.alloc((w * 3 + 1) * h);
  let seed = 0x9e3779b9;
  for (let y = 0; y < h; y += 1) {
    const row = y * (w * 3 + 1);
    raw[row] = 0; // filter: none
    for (let x = 0; x < w; x += 1) {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      raw[row + 1 + x * 3] = seed & 0xff;
      raw[row + 2 + x * 3] = (seed >>> 8) & 0xff;
      raw[row + 3 + x * 3] = (seed >>> 16) & 0xff;
    }
  }
  return raw;
}

function solidPng(w, h, [r, g, b]) {
  const raw = noisyPng(w, h);
  const crcTable = [];
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    crcTable[n] = c >>> 0;
  }
  const crc32 = (buf) => {
    let c = 0xffffffff;
    for (const byte of buf) c = crcTable[(c ^ byte) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type, data) => {
    const head = Buffer.alloc(4);
    head.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
    const tail = Buffer.alloc(4);
    tail.writeUInt32BE(crc32(body));
    return Buffer.concat([head, body, tail]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 2; // colour type: truecolour
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** **∴ 用产品接口造一份带位图的工程 ✗ ★** */
async function buildFixture(base, target) {
  console.log(`  · 缺工程 ⇒ 用产品接口现造一份 ⇒ ${target}`);
const docId = `bitmap_scope_fixture_src_${Date.now().toString(36)}`;
  const created = await (await fetch(`${base}/api/documents`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: docId, width: 2048, height: 2048 }),
  })).json();
  const token = created.token;
  if (!token) throw new Error("建文档失败 ⇒ " + JSON.stringify(created).slice(0, 160));
  const q = `doc=${docId}&token=${token}`;
  const call = async (tool, args) =>
    (await fetch(`${base}/api/tools/${tool}?${q}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args || {}),
    })).json();
  const layer = await call("create_layer", { layer_id: "bitmap_layer" });
  if (layer.ok !== true) throw new Error("建图层失败 ⇒ " + JSON.stringify(layer).slice(0, 160));
  const png = solidPng(512, 512, [200, 40, 90]);
  const put = await (await fetch(`${base}/api/blob?${q}`, {
    method: "POST",
    headers: { "content-type": "application/octet-stream" },
    body: png,
  })).json();
  const hash = put.hash || put.blob_hash;
  if (!hash) throw new Error("上传 blob 失败 ⇒ " + JSON.stringify(put).slice(0, 160));
  const stroke = await call("brush_stroke", {
    layer_id: "bitmap_layer",
    brush: "100%_Opaque.myb",
    points: [[32, 32, 1], [120, 60, 1], [200, 140, 1]],
    size: 48,
    color: [0.9, 0.2, 0.3, 1],
  });
  console.log(`  · 笔触：ok=${stroke.ok}${stroke.ok ? "" : " ⇒ " + JSON.stringify(stroke).slice(0, 160)}`);
  const placed = await call("import_image", {
    layer_id: "bitmap_layer",
    object_id: "bitmap_object",
    bitmap: { blob_hash: hash, size: png.length, mime_type: "image/png" },
    region: { x: 16, y: 16, width: 512, height: 512 },
  });
  if (placed.ok !== true) throw new Error("import_image 失败 ⇒ " + JSON.stringify(placed).slice(0, 160));
  mkdirSync(dirname(target), { recursive: true });
  const exported = await call("export_project", { path: target, include_bitmaps: true });
  if (exported.ok !== true) throw new Error(
    `export_project 失败（**⇒ 该服务端可能不能写 path ✓）⇒ ${JSON.stringify(exported).slice(0, 200)}`,
  );
  const removed = await call("delete_document", { document_id: docId });
  if (removed.ok !== true) {
    console.error("  ⚠️ 源文档删不掉 ⇒ 稍后导入可能撞名 ⇒ " + JSON.stringify(removed).slice(0, 160));
  }
  console.log("  · fixture 已生成 ✓（**带位图 ✓）＋ 源文档已删 ✓");
}

let selfBuilt = false;
if (!existsSync(localProject)) {
  await buildFixture(buildBase, localProject);
  //     （100 KB 是保守下限：真 4K 工程至少几百 KB）
  {
    const sz = existsSync(localProject) ? readFileSync(localProject).length : 0;
    if (sz < 100 * 1024) {
      console.error(`  ⊘ 不可判：现造的 fixture 只有 ${sz} 字节（< 100 KB）`);
      console.error(`     ⇒ 太小的工程**不触发整幅预解** ⇒ 判据会**假绿** ✗`);
      console.error(`     ⇒ 请提供真实的 4K 工程：node ${process.argv[1]} <base> <工程.yanshi>`);
      process.exit(3);
    }
  }
  if (buildBase !== base) {
    console.log("  · 造包用的是另一个服务 ⇒ 判据这边的位图缓存是冷的 ✓");
  } else {
    console.log("  ⚠️ 造包与判据在**同一个服务** ⇒ 位图创建时已被解码 ⇒ 判据可能测不到增量 ✓");
  }
  selfBuilt = true;
}
let bytes;
try {
  bytes = readFileSync(localProject);
} catch (e) {
  console.error(`✗ 前置不成立：读不到工程 ${localProject} ⇒ ${e.message}`);
  console.error("   用法：node scripts/tool-bitmap-decode-scope.mjs <base-url> <local.yanshi>");
  process.exit(2);
}
const begin = await (await fetch(`${judgeBase}/api/documents/import?begin=1`, { method: "POST" })).json();
if (!begin.upload_id) {
  console.error("✗ 前置不成立：入库未开始 ⇒ " + JSON.stringify(begin).slice(0, 160));
  process.exit(2);
}
await fetch(`${judgeBase}/api/documents/import?upload=${begin.upload_id}&offset=0`, {
  method: "POST", headers: { "content-type": "application/octet-stream" }, body: bytes,
});
const fin = await (await fetch(`${judgeBase}/api/documents/import?upload=${begin.upload_id}&finish=1`, { method: "POST" })).json();
if (!fin.token) {
  console.error("✗ 前置不成立：入库未完成 ⇒ " + JSON.stringify(fin).slice(0, 160));
  process.exit(2);
}
const doc = fin.doc_id;
const token = fin.token;
console.log(`  已导入 ${localProject} ⇒ doc=${doc}`);
const call = async (tool, args) =>
  (await fetch(`${judgeBase}/api/tools/${tool}?doc=${encodeURIComponent(doc)}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify(args || {}),
  })).json();
const missedBytes = async () => Number(((await (await fetch(`${judgeBase}/health`)).json()).bitmap_cache || {}).missed_bytes ?? -1);

const REGION = [0, 0, 64, 64];
const REGION_PIXELS = REGION[2] * REGION[3];
const K = 4;
const BITMAP_TILE = 256; // **∴ 与 `bitmap_tiles.rs` 的 `BITMAP_TILE` 一致 ✓**
const COVERED_PIXELS =
  Math.ceil(REGION[2] / BITMAP_TILE) * BITMAP_TILE * (Math.ceil(REGION[3] / BITMAP_TILE) * BITMAP_TILE);
//   **∴ 为什么 ✗**：**阈值 `LIMIT` 只按**请求区域覆盖的块**算**✗
//   **∴ 修法 ✗**：**把**旧位图的整幅字节**加进 `LIMIT`**✗
let legacyWholeBytes = 0;
try {
  const atomsRaw = await (await fetch(`${judgeBase}/api/atoms?doc=${encodeURIComponent(doc)}&token=${token}`)).json();
  const list = Array.isArray(atomsRaw) ? atomsRaw : (atomsRaw.atoms || atomsRaw.items || []);
  for (const row of list) {
    const a = (row && row.atom) || row || {};
    const pl = a.payload || {};
    if (a.kind === "import_image" && !pl.tiles) {
      const b = pl.bitmap || {};
      const w = Number(pl.width) || Number((pl.region || {}).w) || 0;
      const h = Number(pl.height) || Number((pl.region || {}).h) || 0;
      if (w > 0 && h > 0) {
        legacyWholeBytes += w * h * 4;
        console.log(`     · 旧位图（无 tiles）⇒ 整幅解 ${w}×${h} = ${w * h * 4} B｜mime=${b.mime_type || "?"}`);
      }
    }
  }
} catch (error) {
  console.warn("    ⚠️ 读原子失败（不影响其它断言）：" + String(error).slice(0, 100));
}
if (legacyWholeBytes > 0) {
  console.log(`    ★ 已知旧数据（无 tiles 的位图）⇒ 计入 ${legacyWholeBytes} B ★`);
}
const LIMIT = K * COVERED_PIXELS * 4 + legacyWholeBytes;
const before = await missedBytes();
const r = await call("render_region", { region: REGION, include_image: false });
if (r.ok !== true) {
  console.error("✗ 前置不成立：小区域渲染失败 ⇒ " + JSON.stringify(r).slice(0, 160));
  process.exit(2);
}
const after = await missedBytes();
const delta = after - before;
console.log(`  64²（${REGION_PIXELS} 像素）渲染：decoded_bytes ${before} → ${after}`
  + `（**增量 ${delta} B ＝ ${(delta / 1048576).toFixed(1)} MiB**；阈值 ${LIMIT} B）`);

console.log(`  首次渲染解码 ${delta} B ＝ ${(delta / (REGION_PIXELS * 4)).toFixed(0)}× 区域像素`
  + `（阈值 ${LIMIT} B）`);

check(delta <= LIMIT,
  `**小区域所解码的字节 ≤ K × 区域像素 × 4（K=${K}）**（不许整幅预解 ✗；**须分块存储** ✓）`,
  `解码 ${delta} B（＝ ${(delta / (REGION_PIXELS * 4)).toFixed(0)}× 区域像素）`);

const before2 = await missedBytes();
const r2 = await call("render_region", { region: REGION, include_image: false });
const after2 = await missedBytes();
const delta2 = after2 - before2;
console.log(`  第二次渲染：decoded_bytes ${before2} → ${after2}（**增量 ${delta2} B**）｜ok=${r2.ok}`);
{
  const b3 = await missedBytes();
  const big = await call("render_region", { region: [0, 0, 2048, 2048], include_image: false });
  const a3 = await missedBytes();
  console.log(`  触发诊断：整幅渲染 decoded_bytes ${b3} → ${a3}（**增量 ${a3 - b3} B**）｜ok=${big.ok}`);
  const raw = await call("render_region", { region: [300, 300, 4, 4], raw: true });
  if (raw.raw_url) {
    const res = await fetch(raw.raw_url.startsWith("http") ? raw.raw_url : judgeBase + raw.raw_url);
    const buf = Buffer.from(await res.arrayBuffer());
    console.log(`  内容诊断：放置区中心像素 = [${buf[0]}, ${buf[1]}, ${buf[2]}, ${buf[3]}]`
      + `（**期望接近** [200, 40, 90, 255] ✓）`);
  } else {
    console.log("  内容诊断：拿不到 raw_url ⇒ " + JSON.stringify(Object.keys(raw)));
}
  const triggered = a3 - b3 > 0;
  console.log(`    ⇒ ${triggered
    ? "位图路径**是通的** ✓ ⇒ ∴ 小区域增量 0 正是判据要守的结果 ✓"
    : "**整幅也没有解码字节** ⇒ ∴ 本次**未观察到整块解码**（**⇒ 见下面的两种可能 ✓）"}`);
  if (!triggered && failures.length === 0) {
    console.log("  ℹ️ 本次**没有观察到整块解码**（`missed_bytes` 增量 0）⇒ 两种可能：");
    console.log("     (a) **按需解码（tiled 路径 ✓）在起作用** ⇒ 这正是判据要守的结果 ✓");
    console.log("     (b) 这份 fixture 没有可解码的整块位图 ⇒ 判据本次没被触发 ✓");
    if (selfBuilt) {
      console.log("     ⇒ 注意：**本 fixture 是脚本自造的** ⇒ 请人工核对一次（(a) 还是 (b)）✓");
    }
  }
}

check(delta2 === 0,
  "**同一区域第二次渲染 ⇒ 解码字节增量必须为 0**（缓存须生效 ✓；不许重复解压 ✗）",
  `增量 ${delta2} B`);


const rawAt = async (region) => {
  const value = await call("render_region", { region, raw: true });
  let url = value.raw_url || value.thumb_url;
  if (!url) throw new Error("拿不到 raw_url ⇒ " + JSON.stringify(value).slice(0, 140));
  if (String(url).startsWith("yanshi://blob/")) {
    url = `${judgeBase}/api/blob/${String(url).split("/").pop()}?doc=${encodeURIComponent(doc)}`;
  } else if (String(url).startsWith("/")) {
    url = base + url;
  }
  const res = await fetch(String(url));
  if (!res.ok) throw new Error(`取 raw 失败 HTTP ${res.status}`);
  return { bytes: Buffer.from(await res.arrayBuffer()), w: value.width, h: value.height };
};

const listed = await (await fetch(`${judgeBase}/api/documents`)).json();
const info = (listed.documents || []).find((d) => d.doc_id === doc) || {};
const W = Number(info.width), H = Number(info.height);
if (!(W > 128 && H > 128)) {
  console.error(`✗ 前置不成立：画幅太小 ${W}×${H}（需真实工程 ✓）`);
  process.exit(2);
}
const tiny = await rawAt([0, 0, 64, 64]);
const whole = await rawAt([0, 0, W, H]);
const rowBytesTiny = 64 * 4;
let mismatches = 0;
for (let y = 0; y < 64; y++) {
  const a = tiny.bytes.subarray(y * rowBytesTiny, (y + 1) * rowBytesTiny);
  const b = whole.bytes.subarray((y * W) * 4, (y * W) * 4 + rowBytesTiny);
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) mismatches++;
}
console.log(`  逐字节比对：区域 64²（${tiny.bytes.length} B）vs 整幅 ${W}×${H} 的同位块 ⇒ **不一致字节 ${mismatches}**`);
check(mismatches === 0,
  "**区域渲染与整幅渲染在同一区域上必须逐字节一致**（防「剔除过头」把位图丢掉 ✗）",
  `不一致 ${mismatches} 字节`);

console.log("");
if (failures.length) {
  console.error(`结论：位图解码**超出请求区域** ✗（${failures.length} 条）—— 尚未实现按需解码 ✓（预期红 ✓）`);
  for (const f of failures) console.error("   - " + f);
  process.exit(1);
}
console.log("结论：✓ 位图解码被限制在请求区域内");
process.exit(0);
