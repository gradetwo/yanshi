//
//
const base = process.argv[2] ?? "http://127.0.0.1:0";
const stamp = Date.now();

const post = async (path, body, doc, token) => {
  const q = doc ? `?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}` : "";
  const reply = await fetch(`${base}${path}${q}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body ?? {}),
  });
  return reply.json();
};

const doc = `bg_${stamp}`;
const created = await post("/api/documents", { doc_id: doc, width: 400, height: 400 });
if (!created?.token) {
  console.log("  ✗ 建文档失败（判据前提不成立）");
  process.exit(3);
}
const token = created.token;

let bad = 0;
const check = (ok, why) => {
  console.log(`  ${ok ? "✓" : "✗"} ${why}`);
  if (!ok) bad += 1;
};

const preview = async (background) => {
  const args = { brush: "pointy_ink", size: 24, include_image: true };
  if (background) args.background = background;
  const r = await post("/api/tools/brush_preview", args, doc, token);
  return { ok: r?.ok, hash: r?.blob_hash ?? null, bytes: r?.bytes ?? null };
};

const plain = await preview(null);
const white = await preview({ r: 255, g: 255, b: 255 });
const dark = await preview({ r: 111, g: 107, b: 98 });

const show = (label, r) => console.log(`  ${label} ⇒ ok=${r.ok}｜hash=${String(r.hash).slice(0, 20)}…｜bytes=${r.bytes}`);
show("不给 background", plain);
show("白 {255,255,255}", white);
show("深 {111,107,98}", dark);

check(plain.ok === true, `不给 background 时必须成功（ok=${plain.ok}）`);
check(
  typeof white.hash === "string" && white.hash !== plain.hash,
  `铺白也要改变预览（缺省 ${String(plain.hash).slice(0, 20)}… vs 白 ${String(white.hash).slice(0, 20)}…）`,
);
check(
  typeof white.hash === "string" && typeof dark.hash === "string" && white.hash !== dark.hash,
  `白底与深色底必须不同（白 ${String(white.hash).slice(0, 20)}… vs 深 ${String(dark.hash).slice(0, 20)}…）`,
);
check(
  typeof dark.hash === "string" && dark.hash !== plain.hash,
  `深色底必须改变预览（缺省 ${String(plain.hash).slice(0, 20)}… vs 深色 ${String(dark.hash).slice(0, 20)}…）`,
);

if (bad) {
  console.log(`  ✗ 预览的 background 有 ${bad} 处不满足`);
  process.exit(1);
}
console.log("  ✓ brush_preview 的 background 真的进了渲染：缺省/白/深三者的哈希两两不同");
