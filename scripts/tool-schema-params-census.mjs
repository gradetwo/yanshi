#!/usr/bin/env node
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-schema-params-census.mjs <base> <doc> <token>");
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

const ALLOWLIST = {
  response: new Set([
    "all_ok", "failed_calls", "error", "ok", "landed", "landed_reason",
    "painted_pixels", "painted_pixels_clipped", "painted_pixels_raw",
    "base_value", "bytes_per_atom_avg", "server_rss_mb",
    "estimated_memory_bytes", "has_more",
    "next_offset", "next_since", "truncated", "thumb_url", "clamped_pixels",
    "effective_margin", "effective_sample_stride", "field_range",
    "field_uniform", "filled_pixels", "mask_bbox", "placed", "residual_ratio",
    "residual_rms", "sample_std", "origin", "timestamp", "first_point",
    "last_point", "expected", "dx", "dy", "actual", "ink_pixels",
    "image_skipped", "anchors", "clipped", "rendered_region",
    "requested_region", "tag_source", "tags", "warnings", "pressure_sensitive",
    "pressure_settings", "image_file",
    "mask_ids",
    "stroke_evidence", "ink_mass", "max_channel_delta", "paint_delta",
    "failure_summary",
    "total", "entries",
    "session_doc_id", "documents", "documents_count",
  ]),
  value: new Set([
    "auto", "flat", "hex", "linear", "srgb", "srgb_bytes", "dual",
    "mix_colors", "pigment", "rgb", "cross_hatch", "relief", "azimuth",
    "elevation", "dehaze", "brightness", "contrast", "brightness_contrast",
    "height_gain", "newest", "oldest", "desc", "false", "true", "image",
    "null",
    "alpha", "luminance",
  ]),
  field: new Set(["a", "time_ms", "overlap", "candidates", "seam", "brightness_match", "jitter", "min_distance",
    "name_recipe"]),
  effectParam: new Set(["amount", "height_source"]),
  errorCode: new Set(["precondition_failed"]),
  internal: new Set([
    "feed_base", "cp", "YANSHI_EXPORT_DIR", "canvas", "open", "close",
    "supersede",
    "validate_args",
    "YANSHI_VECTOR_RASTER_CACHE_MB",
  ]),
};
const allowClassOf = (name) => {
  for (const [cls, set] of Object.entries(ALLOWLIST)) if (set.has(name)) return cls;
  return null;
};

const BRUSH_ALIASES = ["hand_jitter", "speed_gain", "color_variance", "smudge_amount"];
const FRAMEWORK_PARAMS = ["doc_id", "actor", "session"];
const PHASE1_TOOLS = [
  "brush_stroke", "medium_stroke", "batch", "swatch_brush_strokes",
  "set_reference", "try_stroke", "brush_preview", "list_brushes",
  "export_project", "export_timelapse", "new_document", "import_project",
];

const TOKEN_RE = /`([A-Za-z][A-Za-z0-9_]*)`/g;
const scanTokens = (text) => {
  const out = [];
  let m;
  while ((m = TOKEN_RE.exec(text))) out.push(m[1]);
  return out;
};
const collectDescriptions = (node, where, out) => {
  if (!node || typeof node !== "object") return;
  if (typeof node.description === "string") out.push({ where, text: node.description });
  for (const [key, value] of Object.entries(node)) {
    if (key === "description" || key === "example") continue;
    collectDescriptions(value, where, out);
  }
};

const main = async () => {
  let listed;
  try {
    listed = await (await fetch(`${base}/api/tools`)).json();
  } catch (error) {
    console.error(`❌ 判不了：GET /api/tools 失败（${error}）=> 退出码 3`);
    process.exit(3);
  }
  const tools = listed?.tools ?? [];
  if (!Array.isArray(tools) || tools.length === 0) {
    console.error("❌ 判不了：GET /api/tools 没给工具清单 => 退出码 3");
    process.exit(3);
  }
  const details = [];
  for (const t of tools) {
    const d = await fetch(`${base}/api/tools/${encodeURIComponent(t.name)}`)
      .then((r) => r.json())
      .catch(() => null);
    if (!d || d.name !== t.name) {
      console.error(`❌ 判不了：GET /api/tools/${t.name} 没给完整契约 => 退出码 3`);
      process.exit(3);
    }
    details.push(d);
  }
  const toolNames = new Set(tools.map((t) => t?.name));
  const allParams = new Map();
  for (const t of tools) {
    for (const p of Object.keys(t?.inputSchema?.properties ?? {})) {
      if (!allParams.has(p)) allParams.set(p, []);
      allParams.get(p).push(t.name);
    }
  }
  const brushes = await call("list_brushes", {});
  const canonical = brushes?.canonical_param_names;
  if (!Array.isArray(canonical) || canonical.length === 0) {
    console.error(`❌ 判不了：list_brushes 没给 canonical_param_names（实测 ${JSON.stringify(brushes).slice(0, 120)}）=> 退出码 3`);
    process.exit(3);
  }
  const brushNames = new Set(canonical);
  const caps = await call("list_engine_capabilities", {});
  const effectNames = new Set([...(caps?.filters ?? []), ...(caps?.adjustments ?? [])]);

  const perTool = new Map(); // tool -> {checked, unclassified: []}
  const classCount = {};
  let total = 0;
  let dabsHits = [];
  const classify = (tool, ownParams, token) => {
    if (ownParams.has(token)) return "own-param";
    if (FRAMEWORK_PARAMS.includes(token)) return "framework";
    if (toolNames.has(token)) return "tool-name";
    if (brushNames.has(token)) return "brush-canonical";
    if (effectNames.has(token)) return "effect-name";
    if (BRUSH_ALIASES.includes(token)) return "brush-alias";
    if (allParams.has(token)) return "other-tool-param";
    const allow = allowClassOf(token);
    if (allow) return `allowlist:${allow}`;
    return null;
  };
  for (const t of details) {
    const ownParams = new Set(Object.keys(t?.inputSchema?.properties ?? {}));
    const descs = [{ where: "summary", text: String(t?.description ?? "") }];
    collectDescriptions(t?.inputSchema, "inputSchema", descs);
    const stat = { checked: 0, unclassified: [] };
    perTool.set(t.name, stat);
    for (const { where, text } of descs) {
      for (const token of scanTokens(text)) {
        total += 1;
        stat.checked += 1;
        if (token === "dabs_per_radius") dabsHits.push(`${t.name}@${where}`);
        const cls = classify(t.name, ownParams, token);
        if (cls === null) {
          stat.unclassified.push(`${token}@${where}`);
        } else {
          classCount[cls] = (classCount[cls] ?? 0) + 1;
        }
      }
    }
  }
  const unclassifiedTotal = [...perTool.values()].reduce(
    (n, s) => n + s.unclassified.length,
    0,
  );
  const classifiedTotal = total - unclassifiedTotal;
  for (const [tool, stat] of [...perTool.entries()].sort()) {
    if (stat.unclassified.length > 0) {
      check(
        false,
        `① ${tool} 文案有 ${stat.unclassified.length} 个名字无处可落：${stat.unclassified.join("、")}`,
      );
    }
  }
  check(
    unclassifiedTotal === 0,
    `① 全表 ${tools.length} 个工具、${total} 个反引号名：已分类 ${classifiedTotal}，未分类 ${unclassifiedTotal}（${Object.entries(classCount).map(([k, v]) => `${k}:${v}`).join("、")}）`,
  );

  for (const name of PHASE1_TOOLS) {
    const stat = perTool.get(name);
    check(
      stat !== undefined,
      `③ 期 1 工具 ${name} 在工具清单里`,
    );
    if (stat) {
      const tool = details.find((t) => t?.name === name);
      const descLen = String(tool?.description ?? "").length;
      check(
        stat.unclassified.length === 0 && descLen > 0,
        `③ ${name} 被普查到 ${stat.checked} 个名、未分类 ${stat.unclassified.length} 个、描述 ${descLen} 字（已读到文案）`,
      );
    }
  }
  const brushStroke = details.find((t) => t?.name === "brush_stroke");
  const bpDesc = String(
    brushStroke?.inputSchema?.properties?.brush_params?.description ?? "",
  );
  const bpTokens = scanTokens(bpDesc);
  check(
    bpTokens.length >= 10,
    `③ brush_stroke.brush_params 描述里反引号名 ${bpTokens.length} 个（≥10，防空集恒真；实测 ${bpTokens.join("、")}）`,
  );

  check(
    dabsHits.length === 0,
    `④ dabs_per_radius 在全表文案里出现 ${dabsHits.length} 次${dabsHits.length ? `（${dabsHits.join("、")}）` : ""}`,
  );

  check(
    classifiedTotal + unclassifiedTotal === total && total > 0 && unclassifiedTotal === 0,
    `⑤ 恒等式：已分类 ${classifiedTotal} + 未分类 ${unclassifiedTotal} == 总数 ${total}，且总数 > 0、未分类 == 0`,
  );

  await call("create_layer", { layer_id: "L1", name: "L1" });
  let n = 0;
  const runTag = Date.now().toString(36);
  const stroke = async (brushParams) => {
    n += 1;
    return call("brush_stroke", {
      layer_id: "L1",
      object_id: `census-${runTag}-${n}`,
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
  const trialNames = [...canonical, ...BRUSH_ALIASES];
  let okTrue = 0;
  let acceptedOther = [];
  let rejected = [];
  for (const name of trialNames) {
    const tried = await stroke({ [name]: 1.0 });
    const detail = detailOf(tried);
    if (tried?.ok === true) {
      okTrue += 1;
    } else if (detail.includes("没有") && detail.includes("规范名")) {
      rejected.push(name);
    } else {
      acceptedOther.push(`${name}（${detail.slice(0, 60) || JSON.stringify(tried).slice(0, 60)}）`);
    }
  }
  check(
    rejected.length === 0,
    `② 试传 ${trialNames.length} 个名（规范名 ${canonical.length} + 别名 ${BRUSH_ALIASES.length}）：ok:true ${okTrue} 个、其它接受 ${acceptedOther.length} 个、被拒 ${rejected.length} 个${rejected.length ? `（${rejected.join("、")}）` : ""}`,
  );
  if (acceptedOther.length > 0) {
    console.log(`    （其它接受明细：${acceptedOther.join("｜")}）`);
  }

  if (fails.length) {
    console.error(`❌ ${fails.length} 项没成立：${fails.join("｜")}`);
    process.exit(1);
  }
  console.log(
    `✓ B5-④ 普查成立：${tools.length} 个工具、${total} 个文案名全有落处；` +
      `${trialNames.length} 个笔刷名逐个试传全被接受；dabs_per_radius 全表 0 次`,
  );
};

await main();
