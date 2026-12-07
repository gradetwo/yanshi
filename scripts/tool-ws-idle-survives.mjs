//
//
const base = process.argv[2] ?? "http://127.0.0.1:0";
const IDLE_MS = Number(process.argv[3] ?? 35000);
const stamp = Date.now();
const doc = `wsidle_${stamp}`;

const created = await fetch(`${base}/api/documents`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 400, height: 400 }),
}).then((r) => r.json()).catch(() => null);
if (!created?.token) {
  console.log("  ✗ 建文档失败（判据前提不成立）");
  process.exit(3);
}
const wsUrl = `${base.replace(/^http/, "ws")}/ws?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(created.token)}`;
console.log(`  ${doc} ⇒ 连上后空闲 ${(IDLE_MS / 1000).toFixed(0)} 秒（HTTP 的空闲读超时是 30 秒）`);

const started = Date.now();
const outcome = await new Promise((resolve) => {
  let done = false;
  const ws = new WebSocket(wsUrl);
  const finish = (value) => {
    if (done) return;
    done = true;
    try { ws.close(); } catch {}
    resolve(value);
  };
  ws.onopen = () => {};
  ws.onclose = () => finish({ closed: true, at: (Date.now() - started) / 1000 });
  ws.onerror = () => {};
  setTimeout(() => finish({ closed: false, at: (Date.now() - started) / 1000 }), IDLE_MS);
});

if (outcome.closed) {
  console.log(`  ✗ 第 ${outcome.at.toFixed(1)} 秒断开 ⇒ WS 继承了 HTTP 的空闲读超时`);
  console.log("  ✗ WS 空闲保活不合格");
  process.exit(1);
}
console.log(`  ✓ 空闲 ${outcome.at.toFixed(1)} 秒未断 ⇒ WS 不再继承 HTTP 的空闲读超时`);
