
export const DB_VERSION = 2;
export const FORMAT_VERSION = 1;
const DB_NAME = "yanshi-online";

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

export async function putAtom(db, doc, atom) {
  let timedOut = false;
  const t = db.transaction(["docs", "atoms"], "readwrite");
  const settled = new Promise((res, rej) => {
    t.oncomplete = () => res();
    t.onerror = () => rej(t.error);
    t.onabort = () => rej(t.error || new Error("事务被中止"));
  });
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

export async function atomsOf(db, doc) {
  const all = await wrap(tx(db, "atoms", "readonly").getAll());
  return all.filter((r) => r.doc === doc).sort((a, b) => a.seq - b.seq);
}

export async function readSnapshot(db, doc, expectedSeq) {
  const meta = await wrap(tx(db, "docs", "readonly").get(doc));
  if (!meta) return null;
  if (meta.format !== FORMAT_VERSION) return null;
  if (meta.seq !== expectedSeq) return null;
  if (!meta.snapshot) return null;
  return meta.snapshot;
}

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

export async function putBlob(db, hash, bytes) {
  await wrap(tx(db, "blobs", "readwrite").put({ hash, bytes, at: Date.now() }));
  return hash;
}

export function getBlob(db, hash) {
  return wrap(tx(db, "blobs", "readonly").get(hash)).then((r) => (r ? r.bytes : null));
}
