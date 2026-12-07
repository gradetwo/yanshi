#!/usr/bin/env node
//
//
//
//
//
// 用法：node scripts/tool-brush-params.mjs <base-url>
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-brush-params.mjs <base-url>");
  process.exit(2);
}
const call = async (doc, token, tool, args) =>
  (
    await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args || {}),
    })
  ).json();

async function buildDoc(tag) {
  const doc = `bp_${tag}_${Date.now().toString(36)}`;
  const created = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 512, height: 512 }),
    })
  ).json();
  if (!created || !created.token) return null;
  const token = created.token;
  await call(doc, token, "create_layer", { layer_id: "L1", name: "L1" });
  // 铺一层红底，让 smudge 有东西可拾取
  await call(doc, token, "brush_stroke", {
    layer_id: "L1",
    object_id: "red_base",
    brush: "100%_Opaque",
    size: 48,
    color: { r: 220, g: 30, b: 30, a: 255 },
    points: [[80, 260, 1.0], [440, 260, 1.0]],
  });
  return { doc, token };
}

const main = async () => {
  const bad = [];
  const run = async (tag, brushParams) => {
    const built = await buildDoc(tag);
    if (!built) {
      console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
      process.exit(3);
    }
    const { doc, token } = built;
    const args = {
      layer_id: "L1",
      object_id: "stroke",
      //   ＋ **∴ 我前两版用 `blending`（**纯揉合 ✓）＋ `smudge`**✗ **而它本来就 smudge=1** ⇒
      brush: "100%_Opaque",
      size: 48,
      color: { r: 20, g: 40, b: 220, a: 255 },
      opacity: 1.0,
      points: [[80, 260, 1.0], [440, 260, 1.0]],
    };
    if (brushParams !== undefined) args.brush_params = brushParams;
    const replied = await call(doc, token, "brush_stroke", args);
    const raw = await call(doc, token, "render_region", {
      region: { x: 200, y: 230, w: 120, h: 60 },
      raw: true,
    });
    const url = raw && (raw.raw_url || raw.rawUrl);
    let fingerprint = null;
    if (url) {
      const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
      const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
      let sum = 0;
      for (let i = 0; i < bytes.length; i += 4) {
        sum = (sum * 31 + bytes[i] + bytes[i + 1] * 3 + bytes[i + 2] * 7) >>> 0;
      }
      fingerprint = sum;
    }
    return { replied, fingerprint };
  };

  // ④ 缺省（A）
  const a = await run("default", undefined);
  if (!a.fingerprint || !a.replied || a.replied.ok !== true) {
    console.error(`❌ 判不了：缺省那一笔失败（${JSON.stringify(a.replied).slice(0, 140)}）⇒ 退出码 3`);
    process.exit(3);
  }
  console.log(`  ④ 缺省（A）：指纹 ${a.fingerprint}`);

  // ① 只改 smudge（B）
  const b = await run("opaque", { opaque: 0.15 });
  console.log(`  ① brush_params{opaque:0.15}（B）：指纹 ${b.fingerprint}｜ok=${b.replied && b.replied.ok}`);
  if (!b.replied || b.replied.ok !== true) {
    bad.push(`① 传 brush_params:{opaque:0.15} 的调用失败了（${JSON.stringify(b.replied).slice(0, 140)}）`);
  } else if (b.fingerprint === a.fingerprint) {
    bad.push("① A/B 同一位置同一笔，传了 brush_params{opaque:0.15} 却**逐字节相同** ⇒ 参数被忽略了");
  }

  const c = await run("two", { opaque: 0.15, dabs_per_basic_radius: 6.0 });
  console.log(`  ② brush_params{opaque:0.15,dabs_per_basic_radius:6}：指纹 ${c.fingerprint}`);
  if (!c.replied || c.replied.ok !== true) {
    bad.push(`② 一次改两个字段的调用失败了（${JSON.stringify(c.replied).slice(0, 140)}）`);
  } else if (c.fingerprint === a.fingerprint) {
    bad.push("② 一次改两个字段但画面与缺省逐字节相同 ⇒ 多字段没生效");
  }

  const typo = await run("typo", { opaqe: 0.15 });
  const typoOk = typo.replied && typo.replied.ok === true;
  console.log(`  ③ 拼错的字段名 opaqe ⇒ ok=${typo.replied && typo.replied.ok}｜error_code=${typo.replied && typo.replied.error_code}`);
  if (typoOk) {
    bad.push("③ 拼错的字段名（opaqe）被静默接受了 ⇒ 用户会以为参数生效了（应当报错并给候选）");
  }

  //     而**顶层被拒只是因为**它不是工具参数** ⇒ 与「brush_params 的规范名校验」**是两条路** ✗
  const bpT = await run("bptypo", { opaqe: 0.15 });
  const bp = bpT.replied || {};
  const bpDetail = String((bp.context || {}).detail || bp.detail || "");
  if (bp.ok !== false) {
    console.log(`  ④ brush_params 拼错 ⇒ ok=${bp.ok}（**被接受了** ✗）`);
  } else if (/相近的有|你是不是要找/.test(bpDetail) && /opaque/.test(bpDetail)) {
    console.log(`  ④ brush_params 拼错 ⇒ 拒绝并给出候选 ✓（${bpDetail.slice(0, 60)}…）`);
  } else {
    bad.push(`④ brush_params 拼错时**必须给出相近候选** ⇒ 实测「${bpDetail.slice(0, 80)}」`);
  }

  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ brush_params 生效（A/B 指纹不同）、多字段生效、拼错会报错");
};

await main();
