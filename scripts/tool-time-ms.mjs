#!/usr/bin/env node
//
//
//
//
//
// 用法：node scripts/tool-time-ms.mjs <base-url>
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-time-ms.mjs <base-url>");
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

//     ＋ **原因**：MyPaint 的 `dabs_per_second` 是**停笔时**按时间补 dab，而移动中的 dab 由
//       **距离**决定（`dabs_per_basic_radius`）=> **一直在动的笔画看不出时间差别**。
//   ＋ **第三版（本版，在 Rust 测试里先验证过）**：用 **`Clouds.myb` +
//     `speed1_slowness`/`speed1_gamma`/`dabs_per_second`**、笔画**保持移动**，只把
//     `time_ms` 的间隔从 10ms 改成 500ms。
//     ＋ `crates/yanshi-server` 的单元测试 `dtimes_reach_the_engine` 已经证明：
//       同一串点只改 dtimes => 引擎产出的**像素不同**（那条测试可红可绿）。
//     ＋ 本判据守的是**端到端**：走 `brush_stroke` + `time_ms` 这条路时，画面必须随之不同。
const main = async () => {
  const hold = async (tag, stepMs) => {
    const doc = `tm_${tag}_${Date.now().toString(36)}`;
    const createdResponse = await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 384, height: 256 }),
    });
    const createdText = await createdResponse.text();
    let created = null;
    try {
      created = JSON.parse(createdText);
    } catch {
      console.error(
        `❌ 判不了：/api/documents 回的不是 JSON（HTTP ${createdResponse.status}）：${createdText.slice(0, 120)}`,
      );
      process.exit(3);
    }
    if (!created || !created.token) {
      console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
      process.exit(3);
    }
    const token = created.token;
    await call(doc, token, "create_layer", { layer_id: "L1", name: "L1" });
    const points = [];
    for (let i = 0; i < 12; i += 1) {
      points.push([40 + i * 18, 60 + (i % 3) * 6, 1.0, i * stepMs]);
    }
    const replied = await call(doc, token, "brush_stroke", {
      layer_id: "L1",
      object_id: "s",
      brush: "Clouds",
      size: 40,
      opacity: 1.0,
      color: { r: 10, g: 10, b: 10, a: 255 },
      points,
      brush_params: { speed1_slowness: 1.0, speed1_gamma: 1.0, dabs_per_second: 200.0 },
    });
    const raw = await call(doc, token, "render_region", {
      region: { x: 20, y: 20, w: 300, h: 180 },
      raw: true,
    });
    const url = raw && (raw.raw_url || raw.rawUrl);
    if (!url) return { replied, stats: null };
    const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
    const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
    let ink = 0;
    let sum = 0;
    for (let i = 0; i < bytes.length; i += 4) {
      if (bytes[i] + bytes[i + 1] + bytes[i + 2] < 600) ink += 1;
      sum = (sum * 31 + bytes[i] + bytes[i + 1] * 3 + bytes[i + 2] * 7) >>> 0;
    }
    return { replied, stats: { ink, fingerprint: sum } };
  };

  const shortHold = await hold("short", 10);
  const longHold = await hold("long", 500);
  if (!shortHold || !shortHold.stats || !longHold || !longHold.stats) {
    console.error(
      `❌ 判不了：量不到（short=${JSON.stringify(shortHold && shortHold.replied).slice(0, 110)}｜long=${JSON.stringify(longHold && longHold.replied).slice(0, 110)}）⇒ 退出码 3`,
    );
    process.exit(3);
  }
  console.log(`  ① time_ms 间隔 10ms：墨 ${shortHold.stats.ink}｜指纹 ${shortHold.stats.fingerprint}`);
  console.log(`  ① time_ms 间隔 500ms：墨 ${longHold.stats.ink}｜指纹 ${longHold.stats.fingerprint}`);

  if (shortHold.stats.fingerprint === longHold.stats.fingerprint) {
    console.error(
      "❌ ① 只改 time_ms 间隔（10ms vs 500ms）、几何完全相同，画面却**逐字节相同**" +
        " ⇒ 时间没有被透传给引擎（还在用 STEP_SECONDS），或这套笔刷设置不吃速度",
    );
    process.exit(1);
  }
  //
  //（只有配了 `dabs_per_second` / `speed1_*` 的笔刷才吃时间戳）。
  // **④** 用一支**不吃时间**的笔刷（`100%_Opaque`，不给 `brush_params`）传 `time_ms`
  const probeStroke = async (tag, brush, brushParams, times) => {
    const doc = `tm_${tag}_${Date.now().toString(36)}`;
    const created = await (
      await fetch(`${base}/api/documents`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ doc_id: doc, width: 340, height: 220 }),
      })
    ).json();
    if (!created || !created.token) return null;
    const token = created.token;
    await call(doc, token, "create_layer", { layer_id: "L1", name: "L1" });
    const points = [
      [30, 60, 0.9],
      [90, 70, 0.9],
      [150, 60, 0.9],
    ];
    if (times) points.forEach((point, index) => point.push(index * 200));
    const replied = await call(doc, token, "brush_stroke", {
      layer_id: "L1",
      object_id: "s",
      brush,
      size: 26,
      color: { r: 20, g: 20, b: 20, a: 255 },
      points,
      ...(brushParams ? { brush_params: brushParams } : {}),
    });
    const raw = await call(doc, token, "render_region", {
      region: { x: 0, y: 0, w: 340, h: 220 },
      raw: true,
    });
    const url = raw && (raw.raw_url || raw.rawUrl);
    if (!url) return { replied, fingerprint: null };
    const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
    const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
    let fingerprint = 0;
    for (let i = 0; i < bytes.length; i += 4) {
      fingerprint = (fingerprint * 31 + bytes[i] + bytes[i + 1] * 3 + bytes[i + 2] * 7) >>> 0;
    }
    return { replied, fingerprint };
  };

  const plainWith = await probeStroke("plain_t", "100%_Opaque", null, true);
  const plainWithout = await probeStroke("plain_f", "100%_Opaque", null, false);
  const sensitive = await probeStroke(
    "sens",
    "Clouds",
    { speed1_slowness: 1.0, speed1_gamma: 1.0, dabs_per_second: 200.0 },
    true,
  );
  const overridden = await probeStroke(
    "ovr",
    "100%_Opaque",
    { dabs_per_second: 200.0 },
    true,
  );
  if (!plainWith || !plainWithout || !sensitive) {
    console.error("❌ 判不了：④⑤ 的探针没跑起来 ⇒ 退出码 3");
    process.exit(3);
  }
  const warned = plainWith.replied && typeof plainWith.replied.warning === "string";
  const warnedSensitive = sensitive.replied && typeof sensitive.replied.warning === "string";
  const warnedOverridden =
    overridden.replied && typeof overridden.replied.warning === "string";
  console.log(`  ④ 不吃时间的笔刷传 time_ms ⇒ warning=${warned ? "有 ✓" : "无 ✗"}`);
  console.log(`  ⑤ 配了 dabs_per_second 的笔刷 ⇒ warning=${warnedSensitive ? "有（误报 ✗）" : "无 ✓"}`);
  const bad = [];
  if (!warned) {
    bad.push("④ `time_ms` 对不吃时间的笔刷**静默无效果**（既不改画面、也不报警）⇒ 正是要修的那条 ✗");
  }
  if (warnedSensitive) {
    bad.push("⑤ 对**吃时间**的笔刷也报了「不吃 time_ms」的警告 ⇒ 误报 ✗");
  }
  console.log(
    `  ⑥ 用 brush_params 设 dabs_per_second=200 ⇒ warning=${warnedOverridden ? "有（误报 ✗）" : "无 ✓"}`,
  );
  if (warnedOverridden) {
    bad.push(
      "⑥ **误报**：调用方已用 `brush_params` 把 `dabs_per_second` 设成 200，" +
        "警告却仍说「这支笔刷不按时间出 dab」⇒ 判断没合并 `brush_params` 覆盖 ✗（真机报告 P0 #1）",
    );
  }
  console.log(
    `  ④ 参考：不传/传 time_ms 的指纹 ${plainWithout.fingerprint} / ${plainWith.fingerprint}` +
      `${plainWith.fingerprint === plainWithout.fingerprint ? "（相同）" : "（不同 —— 由 speed1_* 造成，正常 ✓）"}`,
  );
  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ ④⑤⑥ 成立：**不按时间出 dab** 的笔刷会**明确报警**（不再静默无效果）；**吃时间**的笔刷不误报");
};

await main();
