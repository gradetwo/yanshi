// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
//   ⇒ **∴ 收紧后**：**∴ 正常 5896 字符 ✓ ⇒ 绿 ✓**；**∴ 变异（每张 +70000）⇒ 145896 > 131072 ⇒ 红 ✓**
const base = process.argv[2] ?? "http://127.0.0.1:0";
const stamp = Date.now();

const post = async (path, body, doc, token) => {
  const q = doc ? `?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}` : "";
  const reply = await fetch(`${base}${path}${q}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body ?? {}),
  });
  return reply.json();
};

const doc = `g01_${stamp}`;
const created = await post("/api/documents", { doc_id: doc, width: 400, height: 400 });
if (!created?.token) { console.log("  ✗ 建文档失败（判据前提不成立）"); process.exit(3); }
const token = created.token;

let bad = 0;
const check = (ok, why) => { console.log(`  ${ok ? "✓" : "✗"} ${why}`); if (!ok) bad += 1; };
const brushes = ["pointy_ink", "calligraphy"];

const run = async (includeImage) => {
  const args = { brushes, size: 24, preview_size: "single" };
  if (includeImage !== null) args.include_image = includeImage;
  return post("/api/tools/swatch_brush_strokes", args, doc, token);
};

const plain = await run(null);
const withImage = await run(true);
const plainSwatches = plain?.swatches ?? [];
const imgSwatches = withImage?.swatches ?? [];
const okSwatches = imgSwatches.filter((x) => x?.ok === true);
const withImg = okSwatches.filter((x) => x?.image && typeof x.image.data === "string");
const sizes = withImg.map((x) => x.image.data.length);
const total = sizes.reduce((a, b) => a + b, 0);

console.log(`  include_image=false ⇒ swatches=${plainSwatches.length}｜有 image 的=${plainSwatches.filter((x) => x?.image).length}`);
console.log(`  include_image=true  ⇒ swatches=${imgSwatches.length}｜成功=${okSwatches.length}｜有 image 的=${withImg.length}｜base64 长度=${JSON.stringify(sizes)}`);

check(
  plainSwatches.length > 0 && plainSwatches.every((x) => !x?.image),
  `缺省不许带 image 块（实测 ${plainSwatches.filter((x) => x?.image).length} 个）`,
);
check(
  okSwatches.length > 0 && withImg.length === okSwatches.length,
  `include_image=true 时每个成功的 swatch 都必须有 image 块（${withImg.length}/${okSwatches.length}）`,
);
check(sizes.every((n) => n <= 64 * 1024), `每张 base64 ≤ 64 KB（最大 ${Math.max(0, ...sizes)} 字符）`);
check(total <= 128 * 1024, `总 base64 ≤ 128 KB＝2 张 × 64 KB 的上界（实测 ${total} 字符）`);

const many = await post(
  "/api/tools/swatch_brush_strokes",
  {
    brushes: ["pointy_ink", "calligraphy", "thin_watercolor", "pointy_ink", "calligraphy", "thin_watercolor", "pointy_ink", "calligraphy", "thin_watercolor"],
    size: 24,
    preview_size: "single",
    include_image: true,
  },
  doc,
  token,
);
const manySwatches = many?.swatches ?? [];
const withImage9 = manySwatches.filter((x) => x?.image && typeof x.image.data === "string").length;
console.log(`  9 支笔 ⇒ swatches=${manySwatches.length}｜有 image 的=${withImage9}（上限 8）`);
check(
  manySwatches.length === 9 && withImage9 === 8,
  `上限必须真的生效：9 支笔里只有前 8 支带 image 块（实测 ${withImage9}/${manySwatches.length}）`,
);
const skipped9 = manySwatches.filter((x) => typeof x?.image_skipped === "string");
console.log(`  9 支笔里带 image_skipped 的=${skipped9.length}（应 = 超限的那 1 支）`);
check(
  skipped9.length === 1 && /8|上限/.test(skipped9[0].image_skipped),
  `超限的那一支必须给出 image_skipped 与原因（实测 ${skipped9.length} 支，文案 ${JSON.stringify(skipped9[0]?.image_skipped ?? null)}）`,
);

const plainSkipped = plain?.image_skipped_count;
const manySkipped = many?.image_skipped_count;
console.log(`  顶层 image_skipped_count：2 支 ⇒ ${plainSkipped}｜9 支 ⇒ ${manySkipped}`);
check(
  plainSkipped === 0 && (plain?.image_skipped === null || plain?.image_skipped === undefined),
  `2 支笔时顶层必须说"没跳过"（count=${plainSkipped}、image_skipped=${JSON.stringify(plain?.image_skipped ?? null)}）`,
);
check(
  manySkipped === 1 && Array.isArray(many?.image_skipped),
  `9 支笔时顶层必须说"跳过 1 张"且给出原因数组（count=${manySkipped}、image_skipped=${JSON.stringify(many?.image_skipped ?? null)}）`,
);

console.log(`  9 支笔 ⇒ count=${many?.count}｜ok_count=${many?.ok_count}｜fail_count=${many?.fail_count}`);
check(
  many?.ok_count + many?.fail_count === many?.count,
  `ok_count + fail_count 必须等于 count（实测 ${many?.ok_count}+${many?.fail_count} vs ${many?.count}）—— 否则有笔没被计数`,
);
check(
  many?.fail_count === many?.count - many?.ok_count,
  `fail_count 必须等于 count - ok_count（实测 ${many?.fail_count} vs ${many?.count - many?.ok_count}）`,
);
check(
  typeof many?.fail_count === "number" && typeof many?.ok_count === "number",
  `fail_count 与 ok_count 必须都是数字（实测 ${typeof many?.fail_count}/${typeof many?.ok_count}）`,
);

const withBogus = await post(
  "/api/tools/swatch_brush_strokes",
  { brushes: ["thin_watercolor", "round_soft"], include_image: false, size: 30 },
  doc,
  token,
);
const bogusSwatches = withBogus?.swatches || [];
const failed = bogusSwatches.filter((s) => s?.ok === false);
console.log(`  失败项 ${failed.length} 个｜带 error 的 ${failed.filter((s) => typeof s?.error === "string" && s.error).length} 个`);
check(
  failed.length === 0 ||
    failed.every((s) => typeof s?.error === "string" && s.error.length > 0),
  `每个 ok=false 的项必须带 error（实测 ${failed.filter((s) => !s?.error).length} 个没有）—— 否则调用方只能猜原因`,
);
check(
  failed.length === 0 || failed.some((s) => /reference_not_found|invalid_argument/.test(String(s?.error))),
  `失败项必须带可识别的错误码（实测 ${JSON.stringify(failed.map((s) => String(s?.error).slice(0, 30)))}）`,
);

console.log(`  image 模式的 ok_count=${many?.ok_count}｜image 张数=${(manySwatches || []).filter((s) => s?.image).length}`);
check(
  many?.ok_count > 0,
  `include_image=true 时必须至少一支成功（实测 ok_count=${JSON.stringify(many?.ok_count)}）—— 否则"0 张图"会被当成"不需要图"`,
);
check(
  (manySwatches || []).some((s) => s?.image),
  `include_image=true 时必须至少有一张 image（实测 ${(manySwatches || []).filter((s) => s?.image).length} 张）`,
);

const imgCount = (manySwatches || []).filter((s) => s?.image).length;
console.log(`  恒等式：image 张数=${imgCount} ≤ ok_count=${many?.ok_count}`);
check(
  imgCount <= many?.ok_count,
  `image 张数必须 ≤ ok_count（实测 ${imgCount} vs ${many?.ok_count}）—— 有图的必须有 ok=true`,
);

if (bad) { console.log(`  ✗ 批量试笔的 image 交付有 ${bad} 处不满足`); process.exit(1); }
console.log("  ✓ 批量试笔能直接交付图片（有上限且上限真的生效），缺省行为不变");
