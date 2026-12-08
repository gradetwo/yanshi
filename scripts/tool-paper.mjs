#!/usr/bin/env node
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-paper.mjs <base-url>");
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

const newDoc = async (doc, background) => {
  const response = await fetch(`${base}/api/documents`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(
      background ? { doc_id: doc, width: 320, height: 240, background } : { doc_id: doc, width: 320, height: 240 },
    ),
  });
  const text = await response.text();
  let parsed = null;
  try {
    parsed = JSON.parse(text);
  } catch {
    console.error(`❌ 判不了：/api/documents 回的不是 JSON（HTTP ${response.status}）：${text.slice(0, 120)}`);
    process.exit(3);
  }
  if (!parsed || !parsed.token) return null;
  return parsed.token;
};

const sample = async (doc, token) => {
  const raw = await call(doc, token, "render_region", {
    region: { x: 40, y: 40, w: 240, h: 160 },
    raw: true,
  });
  const url = raw && (raw.raw_url || raw.rawUrl);
  if (!url) return null;
  const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
  const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
  let sr = 0;
  let sg = 0;
  let sb = 0;
  let n = 0;
  const lums = [];
  for (let i = 0; i < bytes.length; i += 4) {
    sr += bytes[i];
    sg += bytes[i + 1];
    sb += bytes[i + 2];
    lums.push((bytes[i] + bytes[i + 1] + bytes[i + 2]) / 3);
    n += 1;
  }
  const mean = [sr / n, sg / n, sb / n];
  const lm = lums.reduce((a, b) => a + b, 0) / lums.length;
  const sd = Math.sqrt(lums.reduce((a, b) => a + (b - lm) ** 2, 0) / lums.length);
  let sum = 0;
  for (let i = 0; i < bytes.length; i += 4) {
    sum = (sum * 31 + bytes[i] + bytes[i + 1] * 3 + bytes[i + 2] * 7) >>> 0;
  }
  return { mean, sd, fingerprint: sum };
};

const main = async () => {
  const bad = [];
  const WARM = { r: 250, g: 247, b: 240, a: 255 };
  const near = (a, b, tol = 6) => Math.abs(a - b) <= tol;

  const warmDoc = `pp_warm_${Date.now().toString(36)}`;
  const warmToken = await newDoc(warmDoc, WARM);
  if (!warmToken) {
    console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
    process.exit(3);
  }
  const warm = await sample(warmDoc, warmToken);
  if (!warm) {
    console.error("❌ 判不了：量不到渲染结果 ⇒ 退出码 3");
    process.exit(3);
  }
  console.log(
    `  ① background=#faf7f0 ⇒ 实测均值 rgb(${warm.mean.map((v) => v.toFixed(0)).join(",")})｜标准差 ${warm.sd.toFixed(2)}`,
  );
  if (!near(warm.mean[0], 250) || !near(warm.mean[1], 247) || !near(warm.mean[2], 240)) {
    bad.push(`① 底色不是 #faf7f0（实测 rgb(${warm.mean.map((v) => v.toFixed(0)).join(",")})）`);
  }

  const whiteDoc = `pp_white_${Date.now().toString(36)}`;
  const whiteToken = await newDoc(whiteDoc, null);
  const white = whiteToken ? await sample(whiteDoc, whiteToken) : null;
  if (!white) {
    bad.push("② 阴性对照量不到（白底文档渲染失败）");
  } else {
    console.log(`  ② 阴性对照（缺省白底）⇒ 均值 rgb(${white.mean.map((v) => v.toFixed(0)).join(",")})`);
    if (near(white.mean[0], 250, 3) && near(white.mean[2], 240, 3)) {
      bad.push("② 阴性对照与暖米色几乎一样 ⇒ 判据没有区分力");
    }
  }

  const texture = await call(warmDoc, warmToken, "texture_background", {
    texture: "Paper001.png",
    mode: "tile",
  });
  if (!texture || texture.ok !== true) {
    bad.push(`③ texture_background 失败：${JSON.stringify(texture).slice(0, 140)}`);
  } else {
    const grained = await sample(warmDoc, warmToken);
    if (!grained) {
      bad.push("③ 铺完纸纹后量不到渲染结果");
    } else {
      console.log(
        `  ③ 铺 Paper001.png ⇒ 均值 rgb(${grained.mean.map((v) => v.toFixed(0)).join(",")})｜标准差 ${grained.sd.toFixed(2)}`,
      );
      if (!(grained.sd > 1.0)) {
        bad.push(`③ 铺了纸纹却没有起伏（标准差 ${grained.sd.toFixed(2)}，要求 >1）`);
      }
      if (grained.mean[0] < 180 || grained.mean[1] < 180 || grained.mean[2] < 180) {
        bad.push(
          `③ 铺完纸纹之后画面明显变暗（rgb(${grained.mean.map((v) => v.toFixed(0)).join(",")})）⇒ 不像纸`,
        );
      }
      if (grained.fingerprint === warm.fingerprint) {
        bad.push("③ 铺纸纹前后画面逐字节相同 ⇒ `texture_background` 没生效");
      }
    }
  }

  const againDoc = `pp_again_${Date.now().toString(36)}`;
  const againToken = await newDoc(againDoc, WARM);
  await call(againDoc, againToken, "texture_background", { texture: "Paper001.png", mode: "tile" });
  const again = await sample(againDoc, againToken);
  const first = warm ? await sample(warmDoc, warmToken) : null;
  if (!again || !first) {
    bad.push("④ 确定性那两次量不到");
  } else if (again.fingerprint !== first.fingerprint) {
    bad.push(`④ 同配方两次渲染不同（${first.fingerprint} vs ${again.fingerprint}）`);
  } else {
    console.log(`  ④ 确定性：同配方两次一致（${again.fingerprint}）`);
  }

  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ 纸张配方可用（无需新工具）：new_document 的 background 给暖米色 ＋ texture_background 铺 Paper001.png 加微颗粒，且可复现");
};

await main();
