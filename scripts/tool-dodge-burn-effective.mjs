#!/usr/bin/env node
//
//   （`masks.dodge/burn` 对不对得上 `mask_ids` ✓）⇒ 它对本工具**最要紧的那件事**是盲的 ✗
//   本轮实测的两个缺陷它一条都抓不到：
//      （`crates/yanshi-render/src/render.rs` 的 `Primitive::Adjustment` ⇒ `layer_buffer` ✓）
//      `blend.rs` 的 `soft_light` 提亮支把 W3C 那条三次式 `((16Cb−12)Cb+4)Cb` 写成
//      中暗调上是反的 ✗ 现在随 `blend.rs` 一并修掉 ✓ 本条 B 臂就是它的守卫 ✓。
//
//
//   ③ `blend.rs` 的 `* cb` 改回 `* cb.sqrt()` ⇒ **B 红** ✓ 实测读数正是当年那个 **19**
//     ⇒ 同一次改动里 `blend.rs` 的单位测试也红（`柔光 (0.2,0.8) 应为 ≈0.3488，实测 0.0877` ✓）；
const [base] = process.argv.slice(2);
if (!base) {
  console.error("用法: node scripts/tool-dodge-burn-effective.mjs <server-base>");
  process.exit(3);
}
const call = async (token, doc, tool, args) => {
  const r = await fetch(`${base}/api/tools/${tool}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args ?? {}),
  });
  return r.json();
};
const mkDoc = async () => {
  const doc = `db_eff_${Date.now()}_${Math.floor(Math.random() * 1e4)}`;
  const made = await (await fetch(`${base}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 64, height: 48 }),
  })).json();
  if (!made.token) { console.error("  ⊘ 不可判：建不出文档 ⇒ 本条没验（不是产品失败）"); process.exit(3); }
  return { doc, token: made.token };
};
const fails = [];
const ok = (m) => console.log(`  ✓ ${m}`);
const bad = (m) => { fails.push(m); console.log(`  ✗ ${m}`); };

const W = 64, H = 48, BAND = 8;
const BAND_COLORS = [[0, 0, 0], [60, 60, 60], [128, 128, 128], [200, 200, 200], [255, 255, 255], [200, 30, 30]];
const bandPoint = (i) => [32, i * BAND + 4];

const layBands = async (token, doc) => {
  const layer = await call(token, doc, "create_layer", { layer_id: "L", name: "底图" });
  if (layer?.ok !== true) { console.error("  ⊘ 不可判：建不出图层"); process.exit(3); }
  for (let i = 0; i < BAND_COLORS.length; i += 1) {
    const [r, g, b] = BAND_COLORS[i];
    const filled = await call(token, doc, "fill_region", {
      layer_id: "L",
      shape: { type: "rect", x: 0, y: i * BAND, w: W, h: BAND },
      color: { r, g, b, a: 255 },
    });
    if (filled?.ok !== true) { console.error(`  ⊘ 不可判：第 ${i} 带铺色失败 ⇒ ${JSON.stringify(filled).slice(0, 160)}`); process.exit(3); }
  }
};
/// **只读服务端的合成像素** ✓：`sample_colors` 走的是渲染那条真路 ✓
/// ⇒ 判据里不出现任何"自己算 soft_light"的代码（那会变成第二个真值 ✗）。
const composite = async (token, doc, points) => {
  const res = await call(token, doc, "sample_colors", { points });
  const samples = res?.samples;
  if (!Array.isArray(samples) || samples.length !== points.length
    || samples.some((s) => !Array.isArray(s.rgba) || s.rgba.length !== 4)) {
    console.error(`  ⊘ 不可判：sample_colors 没给出 ${points.length} 个 rgba 读数 ⇒ ${JSON.stringify(res).slice(0, 160)}`);
    process.exit(3);
  }
  return samples.map((s) => s.rgba);
};
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

// ── A／B／C：gray 变体 ─────────────────────────────────────────────────────────
{
  const { doc, token } = await mkDoc();
  await layBands(token, doc);
  const before = await composite(token, doc, BAND_COLORS.map((_, i) => bandPoint(i)));
  const built = await call(token, doc, "dodge_burn_setup", { layer_id: "L", mode: "gray" });
  if (built?.ok !== true) { console.error(`  ⊘ 不可判：dodge_burn_setup(gray) 失败 ⇒ ${JSON.stringify(built).slice(0, 200)}`); process.exit(3); }
  if (built.effective !== true) bad(`A gray 必须回 effective=true，实测 ${JSON.stringify(built.effective)}`);
  if (built.neutral_gray !== 188) bad(`A 中性字节必须是本引擎柔光实测值 188，实测 ${JSON.stringify(built.neutral_gray)}`);
  if (built.mode !== "gray") bad(`A 回执要念回 mode=gray，实测 ${JSON.stringify(built.mode)}`);
  const after = await composite(token, doc, BAND_COLORS.map((_, i) => bandPoint(i)));
  if (same(before, after)) ok(`A gray 建组后六个底色带逐点不变（中性 = ${built.neutral_gray}）`);
  else bad(`A 建组这一步就改了画面 ⇒ 中性字节不对：建组前 ${JSON.stringify(before)}／建组后 ${JSON.stringify(after)}`);

  const grayLayer = built.layer_ids?.[0];
  if (!grayLayer) { console.error("  ⊘ 不可判：回执没给灰层 id ⇒ 后面两笔没法落"); process.exit(3); }
  const white = await call(token, doc, "fill_region", {
    layer_id: grayLayer,
    shape: { type: "rect", x: 0, y: 2 * BAND, w: W / 2, h: BAND },
    color: { r: 255, g: 255, b: 255, a: 255 },
  });
  const black = await call(token, doc, "fill_region", {
    layer_id: grayLayer,
    shape: { type: "rect", x: W / 2, y: 2 * BAND, w: W / 2, h: BAND },
    color: { r: 0, g: 0, b: 0, a: 255 },
  });
  if (white?.ok !== true || black?.ok !== true) { console.error(`  ⊘ 不可判：往灰层落笔失败 ⇒ ${JSON.stringify(white).slice(0, 120)}｜${JSON.stringify(black).slice(0, 120)}`); process.exit(3); }
  const lit = (await composite(token, doc, [[8, 2 * BAND + 4]]))[0];
  const dark = (await composite(token, doc, [[W - 8, 2 * BAND + 4]]))[0];
  const untouched = await composite(token, doc, [bandPoint(0), bandPoint(5)]);
  const baseGrey = BAND_COLORS[2][0];
  if (lit[0] > baseGrey) ok(`B 灰层涂白 ⇒ 128 的底色升到 ${lit[0]}（减淡方向对 ✓）`);
  else bad(`B 灰层涂白没让画面变亮：${JSON.stringify(lit)}（原底色 ${baseGrey}）⇒ 灰层没参与合成？混合模式不是 soft_light？还是 soft_light 的提亮支又写错了？`);
  if (dark[0] < baseGrey) ok(`B 灰层涂黑 ⇒ 128 的底色降到 ${dark[0]}（加深方向对 ✓）`);
  else bad(`B 灰层涂黑没让画面变暗：${JSON.stringify(dark)}（原底色 ${baseGrey}）`);
  if (same(untouched, [before[0], before[5]])) ok("B 没碰到的两个带仍然逐点不变（局部性 ✓ 不是整幅重铺）");
  else bad(`B 没碰的带也变了 ⇒ 首末两带 ${JSON.stringify(untouched)} vs ${JSON.stringify([before[0], before[5]])}`);

  const again = await call(token, doc, "dodge_burn_setup", { layer_id: "L", mode: "gray" });
  if (again?.already_exists !== true) bad(`C 同名二次调用应 already_exists=true，实测 ${JSON.stringify(again).slice(0, 160)}`);
  else if (!same(again.layer_ids, built.layer_ids) || again.group_id !== built.group_id
    || again.neutral_gray !== built.neutral_gray || again.effective !== built.effective) {
    bad(`C 复用路径必须念回同一套字段 ⇒ ${JSON.stringify({ g: again.group_id, l: again.layer_ids, n: again.neutral_gray, e: again.effective }).slice(0, 200)}`);
  } else ok(`C 复用路径 group/layer/neutral/effective 与新建一致（${again.group_id}）`);
  if (again.mode !== built.mode) bad(`C 复用回执的 mode 要与新建一致，实测 ${JSON.stringify({ 新建: built.mode, 复用: again.mode })}`);
  else ok(`C 复用回执带 mode（${again.mode}）⇒ 界面那句「方法」有数可念`);
  const crossed = await call(token, doc, "dodge_burn_setup", { layer_id: "L", mode: "curves" });
  if (crossed?.already_exists !== true) bad(`C-3 同名跨模式调用应 already_exists=true，实测 ${JSON.stringify(crossed).slice(0, 160)}`);
  else if (crossed.mode !== "gray" || crossed.effective !== true || crossed.neutral_gray !== 188) {
    bad(`C-3 既有的是灰层组 ⇒ 拿 curves 请求它时，回执必须照磁盘说 gray / effective=true / 中性 188，实测 ${JSON.stringify({ mode: crossed.mode, effective: crossed.effective, neutral_gray: crossed.neutral_gray })}`);
  } else if (!/本次请求的是 mode=curves/.test(crossed.note || "")) {
    bad(`C-3 请求与既有组不一致时 note 要明说，实测「${(crossed.note || "").slice(0, 90)}」`);
  } else ok("C-3 同名跨模式调用照磁盘回答（gray／effective=true／188）并在 note 里点出这次请求不一致");
  if (crossed?.already_exists === true && crossed.layer_ids?.length) {
    const spot = await call(token, doc, "fill_region", {
      layer_id: crossed.layer_ids[0],
      shape: { type: "rect", x: 32, y: 2 * BAND, w: 4, h: BAND },
      color: { r: 255, g: 255, b: 255, a: 255 },
    });
    const lit2 = spot?.ok === true ? (await composite(token, doc, [[34, 2 * BAND + 4]]))[0] : null;
    if (lit2 && lit2[0] > BAND_COLORS[2][0]) ok(`C-4 复用的灰组上涂白仍变亮（${BAND_COLORS[2][0]}→${lit2[0]}）⇒ effective=true 那句话是真的`);
    else bad(`C-4 复用灰组后涂白没让画面变亮 ⇒ ${JSON.stringify({ spot: spot?.ok, code: spot?.error_code, 读数: lit2 })}`);
  }
}

// ── D：curves 变体 ────────────────────────────────────────────────────────────
{
  const { doc, token } = await mkDoc();
  await layBands(token, doc);
  const before = await composite(token, doc, BAND_COLORS.map((_, i) => bandPoint(i)));
  const built = await call(token, doc, "dodge_burn_setup", { layer_id: "L", mode: "curves" });
  if (built?.ok !== true) { console.error(`  ⊘ 不可判：dodge_burn_setup(curves) 失败 ⇒ ${JSON.stringify(built).slice(0, 200)}`); process.exit(3); }
  if (built.effective !== true) bad(`D curves 必须自报 effective=true（上游 302d414d 起纯调整层先用下方内容播种 ⇒ 这条路改得到画面），实测 ${JSON.stringify(built.effective)}`);
  else ok("D curves 自报 effective=true");
  if (built.ineffective_reason !== null && built.ineffective_reason !== undefined) bad(`D curves 既然改得到画面 ⇒ 不该再有 ineffective_reason，实测「${String(built.ineffective_reason).slice(0, 60)}」`);
  if (built.neutral_gray !== null && built.neutral_gray !== undefined) bad(`D curves 组没有灰层 ⇒ 不该回 neutral_gray，实测 ${JSON.stringify(built.neutral_gray)}`);
  const dodgeMask = built.masks?.dodge;
  const burnMask = built.masks?.burn;
  if (!dodgeMask || !burnMask) { console.error(`  ⊘ 不可判：curves 回执没给两张蒙版 id ⇒ ${JSON.stringify(built.masks).slice(0, 160)}`); process.exit(3); }

  const bandLum = (rgba) => Math.round((rgba[0] + rgba[1] + rgba[2]) / 3);
  const paintAll = async (mask_id) => call(token, doc, "paint_mask", {
    mask_id, points: [[32, 24, 1.0]], size: 200, opacity: 1.0, softness: 0.0,
  });

  const gated = await composite(token, doc, BAND_COLORS.map((_, i) => bandPoint(i)));
  if (!same(before, gated)) bad(`D 建组时两张蒙版全黑 ⇒ 六个带必须逐字节不变，实测建组前 ${JSON.stringify(before)}／建组后 ${JSON.stringify(gated)}`);
  else ok("D 蒙版全黑时六个带逐字节不变（蒙版确实是闸门）");

  const paintedDodge = await paintAll(dodgeMask);
  if (paintedDodge?.ok !== true) { console.error(`  ⊘ 不可判：paint_mask(dodge) 失败 ⇒ ${JSON.stringify(paintedDodge).slice(0, 160)}`); process.exit(3); }
  const lit = await composite(token, doc, BAND_COLORS.map((_, i) => bandPoint(i)));
  const MIDS = [1, 2, 3, 5];
  const dodgingWrong = MIDS.filter((i) => !(bandLum(lit[i]) > bandLum(before[i])));
  if (dodgingWrong.length) bad(`D dodge 蒙版涂白后这些带没有严格变亮 ⇒ ${dodgingWrong.map((i) => `${BAND_COLORS[i]}→${lit[i]}（亮度 ${bandLum(before[i])}→${bandLum(lit[i])}）`).join("｜")}`);
  else ok(`D dodge 蒙版涂白 ⇒ 中间调严格变亮（60→${bandLum(lit[1])}｜128→${bandLum(lit[2])}｜200→${bandLum(lit[3])}）`);
  if (!same(lit[0], before[0]) || !same(lit[4], before[4])) bad(`D dodge 把纯黑或纯白也推走了 ⇒ 那不是曲线减淡，实测 ${JSON.stringify({ 黑: [before[0], lit[0]], 白: [before[4], lit[4]] })}`);
  else ok("D 0 与 255 两个端点不动（曲线锚在端点 ✓）");

  const paintedBurn = await paintAll(burnMask);
  if (paintedBurn?.ok !== true) { console.error(`  ⊘ 不可判：paint_mask(burn) 失败 ⇒ ${JSON.stringify(paintedBurn).slice(0, 160)}`); process.exit(3); }
  const both = await composite(token, doc, BAND_COLORS.map((_, i) => bandPoint(i)));
  const notDarker = MIDS.filter((i) => !(bandLum(both[i]) < bandLum(lit[i])));
  if (notDarker.length) bad(`D 再开 burn 后这些带没有变暗 ⇒ ${notDarker.map((i) => `只开dodge ${lit[i]}→两条都开 ${both[i]}`).join("｜")}（两条曲线写成同一条了？）`);
  else ok(`D burn 蒙版也涂白 ⇒ 128 的底色从 ${bandLum(lit[2])} 降到 ${bandLum(both[2])}（两条臂方向相反 ✓）`);
  if (!same(both[0], before[0]) || !same(both[4], before[4])) bad(`D burn 把纯黑或纯白也推走了 ⇒ 实测 ${JSON.stringify({ 黑: [before[0], both[0]], 白: [before[4], both[4]] })}`);
  else ok("D 端点在两条臂都开时仍不动");
}

if (fails.length) {
  console.log(`\n  ✗ ${fails.length} 处不符（dodge_burn 是否真的作用于画面）`);
  process.exit(1);
}
console.log("\n  ✓ dodge_burn_setup：gray 中性 188 且建组不变画面、涂白变亮涂黑变暗、复用字段一致；curves 自报 effective=true 且蒙版涂开后**确实**变亮/变暗、端点不动");
process.exit(0);
