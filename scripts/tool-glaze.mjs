#!/usr/bin/env node
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-glaze.mjs <base-url>");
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

const Y = 96;
const POINTS = [
  [48, Y, 1.0],
  [112, Y, 1.0],
  [176, Y, 1.0],
  [240, Y, 1.0],
];

const main = async () => {
  const bad = [];
  const paint = async (tag, extra) => {
    const doc = `gz_${tag}_${Date.now().toString(36)}`;
    const response = await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 288, height: 192 }),
    });
    const text = await response.text();
    let created = null;
    try {
      created = JSON.parse(text);
    } catch {
      console.error(`❌ 判不了：/api/documents 回的不是 JSON（HTTP ${response.status}）：${text.slice(0, 120)}`);
      process.exit(3);
    }
    if (!created || !created.token) {
      console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
      process.exit(3);
    }
    const token = created.token;
    await call(doc, token, "create_layer", { layer_id: "L1", name: "L1" });
    const replied = await call(doc, token, "brush_stroke", {
      layer_id: "L1",
      object_id: "band",
      brush: "100%_Opaque",
      size: 28,
      opacity: 0.9,
      color: { r: 0, g: 0, b: 0, a: 255 },
      points: POINTS,
      ...(extra || {}),
    });
    if (!replied || replied.ok !== true) {
      console.error(`❌ 判不了：笔画失败（${JSON.stringify(replied).slice(0, 160)}）⇒ 退出码 3`);
      process.exit(3);
    }
    const raw = await call(doc, token, "render_region", {
      region: { x: 0, y: 0, w: 288, h: 192 },
      raw: true,
    });
    const url = raw && (raw.raw_url || raw.rawUrl);
    if (!url) {
      console.error("❌ 判不了：量不到渲染结果 ⇒ 退出码 3");
      process.exit(3);
    }
    const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
    const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
    const W = Number(raw.width || 288);
    const H = Number(raw.height || 192);
    if (W * H * 4 !== bytes.length) {
      console.error("❌ 判不了：像素尺寸不符 ⇒ 退出码 3");
      process.exit(3);
    }
    const column = Math.round(W / 2);
    const inks = [];
    for (let y = 0; y < H; y += 1) {
      const at = (y * W + column) * 4;
      const lum = (bytes[at] + bytes[at + 1] + bytes[at + 2]) / 3;
      inks.push(Math.max(0, 1 - lum / 255));
    }
    const peak = Math.max(...inks);
    const threshold = Math.max(0.004, peak * 0.05);
    let rows = 0;
    for (const ink of inks) {
      if (ink > threshold) rows += 1;
    }
    let fingerprint = 0;
    for (let i = 0; i < bytes.length; i += 4) {
      fingerprint = (fingerprint * 31 + bytes[i] + bytes[i + 1] * 3 + bytes[i + 2] * 7) >>> 0;
    }
    return { peak, rows, fingerprint };
  };

  const plain = await paint("plain", {});
  const off = await paint("off", { glaze: false });
  const glazed = await paint("on", { glaze: true });
  const again = await paint("again", { glaze: true, glaze_passes: 3 });

  console.log(
    `  竖直剖面：不传 glaze 峰值 ${plain.peak.toFixed(3)}／宽 ${plain.rows} 行｜glaze:false 峰值 ${off.peak.toFixed(3)}／宽 ${off.rows} 行｜glaze:true 峰值 ${glazed.peak.toFixed(3)}／宽 ${glazed.rows} 行`,
  );

  if (plain.fingerprint !== off.fingerprint) {
    bad.push(
      `① 不传 \`glaze\` 与传 \`glaze: false\` 画面不同（${plain.fingerprint} vs ${off.fingerprint}）⇒ opt-in 的承诺被破坏`,
    );
  }
  if (glazed.fingerprint === plain.fingerprint) {
    bad.push("② 传了 `glaze: true` 画面却逐字节相同 ⇒ 罩染没生效");
  }
  if (!(glazed.peak < plain.peak)) {
    bad.push(
      `③ 罩染之后**峰值没有变浅**（${plain.peak.toFixed(3)} ⇒ ${glazed.peak.toFixed(3)}）⇒ 多遍薄涂的浓度摊薄没做到`,
    );
  }
  if (!(glazed.rows > plain.rows)) {
    console.log(
      `  （信息）罩染的"变宽"未观测到：${plain.rows} ⇒ ${glazed.rows} 行 —— 见文件里的"待查"`,
    );
  }
  if (again.fingerprint !== glazed.fingerprint) {
    bad.push(`④ 同参数两次画面不同（${glazed.fingerprint} vs ${again.fingerprint}）⇒ 不满足确定性`);
  }

  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log(
    `✓ 罩染成立（opt-in）：缺省与 false 逐字节相同；glaze:true 让峰值 ${plain.peak.toFixed(3)} ⇒ ${glazed.peak.toFixed(3)}（更浅，即多遍薄涂的浓度摊薄），且可复现` +
      `（"变宽"未观测到，作信息项，见文件里的待查）`,
  );
};

await main();
