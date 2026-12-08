#!/usr/bin/env node
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-brush-params-copy.mjs <base> <doc> <token>");
  process.exit(2);
}
const call = async (name, args) =>
  (
    await fetch(`${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args ?? {}),
    })
  ).json();

const fails = [];
const check = (ok, msg) => {
  if (!ok) fails.push(msg);
  console.log(`  ${ok ? "✓" : "✗"} ${msg}`);
};
const detailOf = (reply) =>
  String(reply?.context?.detail ?? reply?.error ?? reply?.message ?? "");
const candidatesOf = (detail) => {
  const marker = "相近的有：";
  const at = detail.indexOf(marker);
  if (at < 0) return null;
  const tail = detail.slice(at + marker.length).split("；")[0].trim();
  if (!tail) return [];
  return tail.split("、").map((s) => s.trim()).filter(Boolean);
};

const main = async () => {
  await call("create_layer", { layer_id: "L1", name: "L1" });
  const stroke = async (brushParams) => {
    stroke.n = (stroke.n ?? 0) + 1;
    return call("brush_stroke", {
      layer_id: "L1",
      object_id: `s${stroke.n}`,
      brush: "2B_pencil.myb",
      size: 40,
      color: { r: 0, g: 0, b: 0 },
      points: [
        [60, 120, 0.8],
        [160, 120, 0.8],
        [260, 120, 0.8],
      ],
      brush_params: brushParams,
    });
  };

  const r1 = await stroke({ dabs_per_radius: 3 });
  const d1 = detailOf(r1);
  check(
    r1?.ok !== true && d1.includes("没有") && d1.includes("规范名"),
    `① 传 dabs_per_radius ⇒ 仍报"没有这个规范名"（实测 ${d1.slice(0, 120) || JSON.stringify(r1).slice(0, 120)}）`,
  );
  const c1 = candidatesOf(d1);
  check(
    c1 !== null && c1.length > 0,
    `① 报错里有"相近的有"候选清单（实测 ${c1 === null ? "无候选段" : `${c1.length} 条`}）`,
  );
  check(
    c1 !== null && !c1.includes("dabs_per_radius"),
    `① 候选清单不再含 dabs_per_radius（实测 ${JSON.stringify(c1)}）`,
  );

  const isNameRejection = (detail) => detail.includes("没有") && detail.includes("规范名");
  const r2 = await stroke({ nosuch_setting_xyz: 1 });
  const d2 = detailOf(r2);
  const c2 = candidatesOf(d2);
  check(
    r2?.ok !== true && c2 !== null && c2.length > 0,
    `② 传 nosuch_setting_xyz ⇒ 报错且有候选清单（实测 ${c2 === null ? "无候选段" : JSON.stringify(c2)}）`,
  );
  if (c2 && c2.length > 0) {
    for (const name of c2) {
      const tried = await stroke({ [name]: 1.0 });
      const dt = detailOf(tried);
      const accepted = tried?.ok === true;
      const nonNameRejection = tried?.ok !== true && dt.length > 0 && !isNameRejection(dt);
      check(
        accepted || nonNameRejection,
        `② 候选 ${name} 试传 brush_params ⇒ 被接受或以非名字原因被拒（实测 ${accepted ? "ok" : nonNameRejection ? `非名字拒：${dt.slice(0, 100)}` : dt.slice(0, 100) || JSON.stringify(tried).slice(0, 100)}）`,
      );
    }
  }

  const r3 = await call("try_stroke", {
    brush: "2B_pencil.myb",
    points: [
      [60, 120, 0.8],
      [160, 120, 0.8],
    ],
    size: 40,
  });
  const d3 = detailOf(r3);
  check(
    r3?.ok !== true && d3.includes("layer_id") && d3.includes("based_on"),
    `③ try_stroke 缺 layer_id ⇒ 报错同时提到 layer_id 与 based_on（实测 ${d3.slice(0, 120)}）`,
  );
  const fetchToolDetail = async (name) =>
    await fetch(`${base}/api/tools/${name}`)
      .then((r) => r.json())
      .catch(() => null);
  const tryStroke = await fetchToolDetail("try_stroke");
  const layerDesc = String(
    tryStroke?.inputSchema?.properties?.layer_id?.description ?? "",
  );
  check(
    layerDesc.includes("based_on"),
    `③ schema 里 try_stroke.layer_id 说明提到 based_on（实测 ${layerDesc.slice(0, 120) || "（空）"}）`,
  );

  const brushStroke = await fetchToolDetail("brush_stroke");
  const bpDesc = String(
    brushStroke?.inputSchema?.properties?.brush_params?.description ?? "",
  );
  if (!bpDesc) {
    console.error("❌ 判不了：详情里没找到 brush_stroke.brush_params 描述 => 退出码 3");
    process.exit(3);
  }
  check(
    !bpDesc.includes("dabs_per_radius"),
    `④ brush_params 描述不再出现 dabs_per_radius`,
  );
  check(
    bpDesc.includes("dabs_per_actual_radius"),
    `④ brush_params 描述提到真实名 dabs_per_actual_radius（防整段误删）`,
  );

  if (fails.length) {
    console.error(`❌ ${fails.length} 项没成立：${fails.join("｜")}`);
    process.exit(1);
  }
  console.log("✓ B5 撒谎三件套成立：候选全真实、文案无假名、try_stroke 报错与 schema 一致");
};

await main();
