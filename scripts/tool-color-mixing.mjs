#!/usr/bin/env node
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-color-mixing.mjs <base-url>");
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

const YELLOW = { r: 255, g: 255, b: 0, a: 255 };
const BLUE = { r: 0, g: 0, b: 255, a: 255 };
const POINTS = [
  [40, 100, 1.0],
  [120, 100, 1.0],
  [200, 100, 1.0],
  [280, 100, 1.0],
];

const main = async () => {
  const bad = [];
  const paint = async (tag, extra) => {
    const doc = `cm_${tag}_${Date.now().toString(36)}`;
    const response = await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 320, height: 200 }),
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
      object_id: "grad",
      brush: "100%_Opaque",
      size: 48,
      opacity: 1.0,
      color: YELLOW,
      color_to: BLUE,
      points: POINTS,
      ...(extra || {}),
    });
    if (!replied || replied.ok !== true) return { replied, mid: null, fingerprint: null };
    const raw = await call(doc, token, "render_region", {
      region: { x: 0, y: 0, w: 320, h: 200 },
      raw: true,
    });
    const url = raw && (raw.raw_url || raw.rawUrl);
    if (!url) return { replied, mid: null, fingerprint: null };
    const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
    const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
    const W = Number(raw.width || 320);
    const H = Number(raw.height || 200);
    if (W * H * 4 !== bytes.length) return { replied, mid: null, fingerprint: null };
    let sr = 0;
    let sg = 0;
    let sb = 0;
    let n = 0;
    for (let y = 84; y < 116; y += 1) {
      for (let x = 150; x < 175; x += 1) {
        const at = (y * W + x) * 4;
        const lum = (bytes[at] + bytes[at + 1] + bytes[at + 2]) / 3;
        if (lum < 250) {
          sr += bytes[at];
          sg += bytes[at + 1];
          sb += bytes[at + 2];
          n += 1;
        }
      }
    }
    if (n === 0) return { replied, mid: null, fingerprint: null };
    let fingerprint = 0;
    for (let i = 0; i < bytes.length; i += 4) {
      fingerprint = (fingerprint * 31 + bytes[i] + bytes[i + 1] * 3 + bytes[i + 2] * 7) >>> 0;
    }
    return {
      replied,
      mid: [sr / n, sg / n, sb / n],
      fingerprint,
    };
  };

  const plain = await paint("plain", {});
  const rgbMode = await paint("rgb", { color_mixing: "rgb" });
  const pigment = await paint("pigment", { color_mixing: "pigment" });
  const linearMode = await paint("linear", { color_mixing: "linear" });
  const again = await paint("again", { color_mixing: "pigment" });
  const bogus = await paint("bogus", { color_mixing: "mixbox" });

  const spread = (mid) => Math.max(...mid) - Math.min(...mid);
  const fmt = (mid) => (mid ? `rgb(${mid.map((v) => v.toFixed(0)).join(",")}) 极差 ${spread(mid).toFixed(0)}` : "量不到");
  console.log(`  中段色：不传 ${fmt(plain.mid)}｜rgb ${fmt(rgbMode.mid)}｜pigment ${fmt(pigment.mid)}`);

  if (!plain.mid || !rgbMode.mid || !pigment.mid) {
    console.error(
      `❌ 判不了：量不到（plain=${JSON.stringify(plain.replied).slice(0, 90)}｜rgb=${JSON.stringify(rgbMode.replied).slice(0, 90)}｜pigment=${JSON.stringify(pigment.replied).slice(0, 90)}）⇒ 退出码 3`,
    );
    process.exit(3);
  }
  if (linearMode.mid) {
    const diff = (x, y) =>
      Math.abs(x[0] - y[0]) + Math.abs(x[1] - y[1]) + Math.abs(x[2] - y[2]);
    if (linearMode.fingerprint === rgbMode.fingerprint) {
      bad.push('③ `"linear"` 与 `"rgb"` 画面逐字节相同 ⇒ 参数没生效（或 linear 被当成 rgb）');
    }
    if (diff(linearMode.mid, rgbMode.mid) < 10) {
      bad.push(
        `③ linear 与 rgb 的中段色差只有 ${diff(linearMode.mid, rgbMode.mid).toFixed(0)}（应 ≥ 10）⇒ 线性混合没起作用`,
      );
    }
    if (pigment.mid && diff(linearMode.mid, pigment.mid) < 10) {
      bad.push('③ linear 与 pigment 的中段几乎相同 ⇒ linear 可能被接成了 pigment');
    }
    console.log(`  中段色：linear ${fmt(linearMode.mid)}`);
  } else {
    bad.push('③ `"linear"` 量不到画面（调用被拒或渲染失败）');
  }
  if (plain.fingerprint !== rgbMode.fingerprint) {
    bad.push(
      `① 不传 \`color_mixing\` 与传 \`"rgb"\` 画面不同（${plain.fingerprint} vs ${rgbMode.fingerprint}）⇒ 默认口径被动过`,
    );
  }
  if (!(spread(pigment.mid) > 80)) {
    bad.push(
      `② pigment 模式的色彩分离度不够（极差 ${spread(pigment.mid).toFixed(0)}，rgb 是 ${spread(rgbMode.mid).toFixed(0)}，要求 >80）⇒ 颜料模型没起作用`,
    );
  }
  if (!(spread(pigment.mid) > spread(rgbMode.mid))) {
    bad.push(
      `② pigment（极差 ${spread(pigment.mid).toFixed(0)}）没有比 rgb（极差 ${spread(rgbMode.mid).toFixed(0)}）更有色 ⇒ 模式没生效`,
    );
  }
  if (pigment.fingerprint === rgbMode.fingerprint) {
    bad.push("② pigment 与 rgb 画面逐字节相同 ⇒ 模式没生效");
  }
  const detail = String((bogus.replied && bogus.replied.context && bogus.replied.context.detail) || "");
  console.log(`  未知模式 "mixbox" ⇒ ok=${bogus.replied && bogus.replied.ok}｜${detail.slice(0, 80)}`);
  if (bogus.replied && bogus.replied.ok === true) {
    bad.push("③ 未知 `color_mixing` 被静默接受 ⇒ 用户会以为用的是颜料模型");
  }
  if (again.fingerprint !== pigment.fingerprint) {
    bad.push(`④ 同参数两次画面不同（${pigment.fingerprint} vs ${again.fingerprint}）⇒ 不满足确定性`);
  }

  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log(
    `✓ 颜料混色成立且 opt-in：rgb（与不传**逐字节相同**）vs pigment（中段色彩分离度 ${spread(rgbMode.mid).toFixed(0)} ⇒ ${spread(pigment.mid).toFixed(0)}）；未知模式明确报错；可复现`,
  );
};

await main();
