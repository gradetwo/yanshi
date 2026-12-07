//
//
//

/** **★ 库表结构版本 ✓ ★**：**改动结构必须**同时**改它 ✗**（**否则会静默读到旧结构 ✓**）。
 *  **v2 新增 `prefs` 表**（**P1 `set_preferences`／`get_preferences` 用 ✓**）。 */
export const DB_VERSION = 2;
/** **★ 快照格式版本 ✓ ★**：**渲染快照与它不匹配 ⇒ 必须重算 ✗**（**目标第 6 条 ✓**）。 */
export const FORMAT_VERSION = 1;
const DB_NAME = "yanshi-online";

/** 打开数据库（首次会建表）。 */
export function open() {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB_NAME, DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains("atoms")) {
        const s = db.createObjectStore("atoms", { keyPath: "id" });
        s.createIndex("by_doc_seq", "id", { unique: false });
      }
      if (!db.objectStoreNames.contains("blobs")) {
        db.createObjectStore("blobs", { keyPath: "hash" });
      }
      if (!db.objectStoreNames.contains("docs")) {
        db.createObjectStore("docs", { keyPath: "doc" });
      }
      if (!db.objectStoreNames.contains("prefs")) {
        db.createObjectStore("prefs", { keyPath: "key" });
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
    req.onblocked = () => reject(new Error("indexedDB 被阻塞（可能有旧标签页占用）"));
    setTimeout(() => reject(new Error("indexedDB open 超时（3s）")), 3000);
  });
}

export const tx = (db, store, mode) => db.transaction(store, mode).objectStore(store);
export const wrap = (req) => new Promise((res, rej) => { req.onsuccess = () => res(req.result); req.onerror = () => rej(req.error); });

/** 写一条原子（**自动编号 ✓**）。 */
export async function putAtom(db, doc, atom) {
  //   **问题**：原来是**三段独立事务**（① docs 只读取 seq ② atoms 写 ③ docs 写）
  //
  // **⚠ 改这个文件，不要改 web/store.js** —— 后者是 `pwa:sync` 的**产物**：
  //   `scripts/pwa-sync-viewer.mjs` 的 FILES 列表里有 `store.js`
  let timedOut = false;
  const t = db.transaction(["docs", "atoms"], "readwrite");
  const settled = new Promise((res, rej) => {
    t.oncomplete = () => res();
    t.onerror = () => rej(t.error);
    t.onabort = () => rej(t.error || new Error("事务被中止"));
  });
  //   （`scripts/tool-pwa-api-behaviour.mjs` 在 Node 里模拟 IndexedDB）**可能不触发**
  const done = Promise.race([
    settled,
    new Promise((res) => setTimeout(() => { timedOut = true; res(); }, 5000)),
  ]);
  const meta = (await wrap(t.objectStore("docs").get(doc))) || { doc, seq: 0 };
  const seq = meta.seq + 1;
  const stored = { ...atom, seq };
  const rec = { id: `${doc}:${seq}`, doc, seq, atom: stored };
  await wrap(t.objectStore("atoms").put(rec));
  const { snapshot: _stale, ...metaNoSnap } = meta;
  await wrap(t.objectStore("docs").put({
    ...metaNoSnap, doc, seq, format: FORMAT_VERSION, snapshot: null,
  }));
  await done;
  if (timedOut) {
    console.warn(`putAtom：事务 5 秒未确认完成 ⇒ 文档 ${doc} 的原子 seq ${seq} 是否落盘**未知**（txTimeout）`);
  }
  return seq;
}

/** 取某文档的全部原子（**按序号 ✓**）。 */
export async function atomsOf(db, doc) {
  const all = await wrap(tx(db, "atoms", "readonly").getAll());
  return all.filter((r) => r.doc === doc).sort((a, b) => a.seq - b.seq);
}

/**
 * **★ 取快照 ＋ 校验 ✓ ★**（**目标第 6 条的重点 ✗**）：
 * **∴ `seq` 落后 或 `format` 不匹配 ⇒ 返回 `null` ✗** ⇒ **∴ 调用方必须重算 ✓**。
 * **∴ 绝不许返回一张"看起来能用"的旧图 ✗**。
 */
export async function readSnapshot(db, doc, expectedSeq) {
  const meta = await wrap(tx(db, "docs", "readonly").get(doc));
  if (!meta) return null;
  if (meta.format !== FORMAT_VERSION) return null;
  if (meta.seq !== expectedSeq) return null;
  if (!meta.snapshot) return null;
  return meta.snapshot;
}

/**
 * 写快照（**同时写 `seq` ＋ `format` ✓**）。
 *
 * **★ 单事务读改写 ＋ 序号校验 ✓ ★**（第 1440 轮审计 ✓）：
 * 旧版 get 与 put 是**两个事务** ✗ ⇒ 中间若有 `putAtom` 提交 ⇒ 这次写会
 * 把 `meta.seq` **拖回**快照的陈旧序号 ✗ ⇒ 下一次 `putAtom` 读到同一个 seq
 * ⇒ 主键 `${doc}:${seq}` 相撞 ⇒ **已提交原子被静默覆盖** ✗
 * （与 D-01 同根因、同病灶 ⇒ 同药 ✓：一个事务包住读改写 ✓）。
 * **拒绝过期写** ✓：传入 `seq ≠ 当前 head` ⇒ 不写并**返回 `false`** ✓
 * （旧图不许冒充新状态 —— 目标第 6 条 ✓；调用方拿到 `false` 就知道要重算 ✓）。
 */
export async function writeSnapshot(db, doc, seq, snapshot) {
  const t = db.transaction(["docs"], "readwrite");
  const store = t.objectStore("docs");
  const done = new Promise((res, rej) => {
    t.oncomplete = () => res();
    t.onerror = () => rej(t.error);
    t.onabort = () => rej(t.error || new Error("事务被中止"));
  });
  const meta = (await wrap(store.get(doc))) || { doc, seq: 0 };
  let written = false;
  if ((meta.seq ?? 0) === seq) {
    await wrap(store.put({ ...meta, doc, seq, format: FORMAT_VERSION, snapshot }));
    written = true;
  }
  await done;
  return written;
}

/** 存 blob（**按内容哈希 ✓**）。
 *
 *  **`at` 是写入时刻** ✓（2026-11-05 ✓）：`collect_garbage{ttl_seconds}` 要按年龄挑孤儿 ✓
 *  ⇒ 没有它就只能"全删或全不删" ✓（而服务端是按 TTL 挑的 ✓ ⇒ 两边口径不一致 ✗）。
 *  **∴ 老记录没有 `at`** ✗：读侧按"年龄未知"处理 ✓（**不替它猜一个时间** ✓）。
 *  从老库里读出来再写回时**不会**补 `at`（`putBlob` 只在**新写**时打戳 ✓）——
 *  这正是要的：不确定就是不确定 ✓。
 */
export async function putBlob(db, hash, bytes) {
  await wrap(tx(db, "blobs", "readwrite").put({ hash, bytes, at: Date.now() }));
  return hash;
}

/** 取 blob。 */
export function getBlob(db, hash) {
  return wrap(tx(db, "blobs", "readonly").get(hash)).then((r) => (r ? r.bytes : null));
}
