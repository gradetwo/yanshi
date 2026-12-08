#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
//         （**∴ 不是"一个数量级"** ✗ —— **∴ 如实说 5:1** ✓；**它的牙由"变异能红"来证 ✓**，
//          不靠"余量很大"这句话 ✓）。
//   **∴ 这条判据**对画布尺寸敏感 ✗ ★**（**本机实测 ✓**）：**折线的折点是**固定像素**的** ✓
//     （折角 39° 摊在 5px 步长上 ⇒ 与画布大小**无关** ✓），而**弧的曲率像素值随画布变小而变大** ✓
//     （曲率 ∝ 1/边长² ✓）⇒ 实测 **768 时弧 1px** ✓、**512 时弧 2px** ✗（门 3px ✓ 仍过 ✓）
const argv = process.argv.slice(2);
const base = (argv[0] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-vermeer-study.mjs <base-url> [--side 768] [--out /tmp/study.png]");
  process.exit(2);
}
const flag = (name, fallback) => {
  const at = argv.indexOf(name);
  return at >= 0 && argv[at + 1] !== undefined ? argv[at + 1] : fallback;
};
const SIDE = Number(flag("--side", 768));
const OUT = flag("--out", "/tmp/vermeer-study.png");

const gaps = [];
const seenGaps = new Set();
const note = (text) => {
  if (seenGaps.has(text)) return; // 两遍研究只记一次
  seenGaps.add(text);
  gaps.push(text);
  console.log(`  ⚠️  缺口：${text}`);
};

const main = async () => {
  const call = async (doc, token, tool, args) =>
    (
      await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(args || {}),
      })
    ).json();

  const newDoc = async (tag) => {
    const doc = `vm_${tag}_${Date.now().toString(36)}`;
    let created;
    try {
      created = await (
        await fetch(`${base}/api/documents`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ doc_id: doc, width: SIDE, height: SIDE }),
        })
      ).json();
    } catch (error) {
      console.error(`❌ 判不了：连不上服务（${error}）=> 退出码 3`);
      process.exit(3);
    }
    if (!created || !created.token) {
      console.error("❌ 判不了：建不了文档 => 退出码 3");
      process.exit(3);
    }
    return [doc, created.token];
  };

  const paint = async (tag) => {
    const [doc, token] = await newDoc(tag);
    const steps = [];

    const paper = await call(doc, token, "texture_background", {
      texture: "Paper001.png",
      mode: "tile",
    });
    steps.push(["纸张底纹", paper && paper.ok === true, paper]);
    if (!paper || paper.ok !== true) note("`texture_background` 没成功 ⇒ 纸张底纹这一层没铺上");

    await call(doc, token, "create_layer", { layer_id: "sketch", name: "sketch" });
    const sketch = await call(doc, token, "brush_stroke", {
      layer_id: "sketch",
      object_id: "eye_sketch",
      brush: "2B_pencil.myb",
      size: 6,
      color: { r: 120, g: 150, b: 200, a: 180 },
      points: [
        [SIDE * 0.30, SIDE * 0.46],
        [SIDE * 0.42, SIDE * 0.36],
        [SIDE * 0.56, SIDE * 0.36],
        [SIDE * 0.66, SIDE * 0.46],
        [SIDE * 0.56, SIDE * 0.56],
        [SIDE * 0.42, SIDE * 0.56],
        [SIDE * 0.30, SIDE * 0.46],
      ],
    });
    steps.push(["草稿轮廓", sketch && sketch.ok === true, sketch]);
    if (!sketch || sketch.ok !== true) note("草稿层的 `brush_stroke` 失败（可能是笔刷名不存在）");

    await call(doc, token, "create_layer", { layer_id: "ink", name: "ink" });
    const eyeLeft = 0.3;
    const eyeRight = 0.66;
    const eyeCornerY = 0.46;
    const upperLid = [];
    const lowerLid = [];
    for (let index = 0; index <= 8; index += 1) {
      const t = index / 8;
      const x = eyeLeft + t * (eyeRight - eyeLeft);
      upperLid.push([SIDE * x, SIDE * (eyeCornerY - Math.sin(Math.PI * t) * 0.125)]);
      lowerLid.push([SIDE * x, SIDE * (eyeCornerY + Math.sin(Math.PI * t) * 0.07)]);
    }
    const ink = await call(doc, token, "brush_stroke", {
      layer_id: "ink",
      object_id: "eye_ink",
      brush: "classic-pen.myb",
      size: 3,
      smooth: true,
      color: { r: 30, g: 22, b: 18, a: 255 },
      points: upperLid,
    });
    steps.push(["正稿勾线（上眼睑弧）", ink && ink.ok === true, ink]);
    if (!ink || ink.ok !== true) note("正稿勾线失败（笔刷名或参数）");
    const inkLower = await call(doc, token, "brush_stroke", {
      layer_id: "ink",
      object_id: "eye_ink_lower",
      brush: "classic-pen.myb",
      size: 2,
      smooth: true,
      color: { r: 46, g: 36, b: 30, a: 255 },
      points: lowerLid,
    });
    steps.push(["正稿勾线（下眼睑弧）", inkLower && inkLower.ok === true, inkLower]);
    if (!inkLower || inkLower.ok !== true) note("下眼睑那笔失败 ⇒ 杏仁形不闭");

    await call(doc, token, "create_layer", { layer_id: "paint", name: "paint" });
    const sclera = await call(doc, token, "medium_stroke", {
      layer_id: "paint",
      object_id: "sclera",
      medium: "oil",
      size: 46,
      load: 0.6,
      wetness: 0.35,
      texture: 0.4,
      color: { r: 216, g: 208, b: 196, a: 255 },
      points: [
        [SIDE * 0.33, SIDE * 0.45],
        [SIDE * 0.46, SIDE * 0.42],
        [SIDE * 0.62, SIDE * 0.45],
      ],
    });
    steps.push(["眼白（介质）", sclera && sclera.ok === true, sclera]);
    if (!sclera || sclera.ok !== true) note("`medium_stroke` 失败 ⇒ 介质路径（载墨/湿度/纹理）用不上");

    const irisCenter = [SIDE * 0.441, SIDE * 0.4575];
    const irisRadius = SIDE * 0.028;
    const irisPoints = [];
    for (let ring = 1; ring <= 4; ring += 1) {
      const radius = (irisRadius * ring) / 4;
      for (let index = 0; index < 24; index += 1) {
        const angle = (index / 24) * Math.PI * 2;
        irisPoints.push([
          irisCenter[0] + Math.cos(angle) * radius,
          irisCenter[1] + Math.sin(angle) * radius,
          1.0,
        ]);
      }
    }
    const iris = await call(doc, token, "medium_stroke", {
      layer_id: "paint",
      object_id: "iris",
      medium: "oil",
      size: 30,
      load: 0.8,
      wetness: 0.2,
      texture: 0.3,
      color: { r: 92, g: 62, b: 34, a: 255 },
      color_to: { r: 150, g: 118, b: 70, a: 255 },
      color_mixing: "pigment",
      points: irisPoints,
    });
    steps.push(["虹膜（渐变/颜料混色）", iris && iris.ok === true, iris]);
    if (!iris || iris.ok !== true) note("虹膜那笔失败（`color_to`/`color_mixing` 走不通）");

    const pupil = await call(doc, token, "brush_stroke", {
      layer_id: "paint",
      object_id: "pupil",
      brush: "100%_Opaque",
      size: 14,
      hardness: 0.75,
      color: { r: 16, g: 12, b: 10, a: 255 },
      points: [
        [SIDE * 0.437, SIDE * 0.457],
        [SIDE * 0.443, SIDE * 0.459],
      ],
    });
    steps.push(["瞳孔", pupil && pupil.ok === true, pupil]);

    const catchlight = await call(doc, token, "brush_stroke", {
      layer_id: "paint",
      object_id: "catchlight",
      brush: "100%_Opaque",
      size: 5,
      hardness: 0.9,
      opacity: 1.0,
      color: { r: 255, g: 252, b: 244, a: 255 },
      points: [
        [SIDE * 0.452, SIDE * 0.44],
        [SIDE * 0.456, SIDE * 0.443],
      ],
    });
    steps.push(["角膜高光（点睛）", catchlight && catchlight.ok === true, catchlight]);
    if (!catchlight || catchlight.ok !== true) note("高光那笔失败 ⇒ 眼睛会「没有神」");

    const pearl = await call(doc, token, "medium_stroke", {
      layer_id: "paint",
      object_id: "pearl",
      medium: "oil",
      size: 60,
      load: 0.5,
      wetness: 0.4,
      texture: 0.15,
      color: { r: 88, g: 84, b: 82, a: 255 },
      color_to: { r: 246, g: 242, b: 232, a: 255 },
      color_mixing: "pigment",
      points: [
        [SIDE * 0.70, SIDE * 0.70],
        [SIDE * 0.735, SIDE * 0.715],
      ],
    });
    steps.push(["珍珠本体（暗到亮的渐变）", pearl && pearl.ok === true, pearl]);
    if (!pearl || pearl.ok !== true) {
      note("`medium_stroke` 的 `color_to`/`color_mixing` 失败了 ⇒ 介质渐变（P2 ⑯）回归 ✗");
    }

    const reflected = await call(doc, token, "brush_stroke", {
      layer_id: "paint",
      object_id: "pearl_reflected",
      brush: "100%_Opaque",
      size: 9,
      hardness: 0.6,
      opacity: 0.85,
      color: { r: 214, g: 206, b: 188, a: 255 },
      points: [
        [SIDE * 0.688, SIDE * 0.688],
        [SIDE * 0.694, SIDE * 0.692],
      ],
    });
    steps.push(["珍珠二次反光", reflected && reflected.ok === true, reflected]);
    if (!reflected || reflected.ok !== true) note("珍珠的二次反光没落上 ⇒ 珍珠会像塑料球");

    const specular = await call(doc, token, "brush_stroke", {
      layer_id: "paint",
      object_id: "pearl_highlight",
      brush: "100%_Opaque",
      size: 13,
      hardness: 0.95,
      opacity: 1.0,
      color: { r: 253, g: 251, b: 246, a: 255 },
      points: [
        [SIDE * 0.723, SIDE * 0.693],
        [SIDE * 0.728, SIDE * 0.697],
      ],
    });
    steps.push(["珍珠主高光（珠光）", specular && specular.ok === true, specular]);
    if (!specular || specular.ok !== true) note("珍珠的主高光没落上 ⇒ 珍珠会像灰塑料球");

    const glaze = await call(doc, token, "brush_stroke", {
      layer_id: "paint",
      object_id: "glaze_shadow",
      brush: "100%_Opaque",
      size: 44,
      opacity: 0.05,
      glaze: true,
      color: { r: 74, g: 56, b: 38, a: 255 },
      points: [
        [SIDE * 0.4, SIDE * 0.487],
        [SIDE * 0.53, SIDE * 0.5],
      ],
    });
    steps.push(["罩染（glaze:true）", glaze && glaze.ok === true, glaze]);
    if (!glaze || glaze.ok !== true) note("罩染没生效（`glaze` 参数走不通）");

    const relief = await call(doc, token, "add_filter", {
      layer_id: "paint",
      filter_name: "relief",
      params: { azimuth: 135, elevation: 45, strength: 0.5, height_gain: 24 },
    });
    steps.push(["厚涂浮雕（relief 滤镜）", relief && relief.ok === true, relief]);
    if (!relief || relief.ok !== true) {
      note("浮雕滤镜没加上 ⇒ P2 ⑮ 在整条链路上没走通（这条是新增能力，重点看）");
    }

    const anchored = await call(doc, token, "brush_stroke", {
      layer_id: "paint",
      object_id: "pearl_specular",
      brush: "100%_Opaque",
      size: 7,
      hardness: 0.95,
      color: { r: 255, g: 253, b: 246, a: 255 },
      anchor_mode: "data",
      points: [
        [SIDE * 0.712, SIDE * 0.694],
        [SIDE * 0.716, SIDE * 0.697],
      ],
    });
    steps.push(["珍珠主高光（带锚点）", anchored && anchored.ok === true, anchored]);
    if (!anchored || !anchored.anchors) {
      note("`brush_stroke{anchor_mode: \"data\"}` 没有回结构化锚点 ⇒ AI 看不到「锚在哪」");
    }

    const rendered = await call(doc, token, "render_region", {
      region: { x: 0, y: 0, w: SIDE, h: SIDE },
      raw: true,
    });
    const url = rendered && (rendered.raw_url || rendered.rawUrl);
    if (!url) {
      console.error("❌ 判不了：render_region 没给出 raw_url => 退出码 3");
      process.exit(3);
    }
    const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
    const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
    for (const [name, ok, reply] of steps) {
      if (!ok) {
        const detail = reply && reply.context && reply.context.detail;
        console.log(`     ↳ ${name} 的错误原文：${detail ? String(detail).slice(0, 160) : JSON.stringify(reply).slice(0, 120)}`);
      }
    }
    const failed = steps.filter(([, ok]) => !ok);
    console.log(
      `  [${tag}] 步骤 ${steps.length - failed.length}/${steps.length} 成功${failed.length ? `｜失败：${failed.map(([n]) => n).join("、")}` : ""}`,
    );
    return { doc, token, bytes, rendered };
  };

  console.log(`▶ 端到端验收：《戴珍珠耳环的少女》眼睛 + 珍珠（${SIDE}×${SIDE}，全程只用 MCP，不取参考图像素）`);
  const first = await paint("a");
  const second = await paint("b");

  const same =
    first.bytes.length === second.bytes.length &&
    first.bytes.every((value, index) => value === second.bytes[index]);
  console.log(`\n▶ 确定性：两遍 ${SIDE}×${SIDE} 逐字节比对 ⇒ ${same ? "**一致** ✓" : "**不一致** ✗"}`);

  const { deflateSync } = await import("node:zlib");
  const { writeFileSync } = await import("node:fs");
  const width = Number(first.rendered.width || SIDE);
  const height = Number(first.rendered.height || SIDE);

  const lum = (x, y) => {
    const at = ((y | 0) * width + (x | 0)) * 4;
    return 0.299 * first.bytes[at] + 0.587 * first.bytes[at + 1] + 0.114 * first.bytes[at + 2];
  };
  const at = (fx, fy) => [Math.round(fx * width), Math.round(fy * height)];
  const [scleraX, scleraY] = at(0.37, 0.44);
  const [irisX, irisY] = at(0.418, 0.4575);
  const [pupilX, pupilY] = at(0.44, 0.458);
  const [lightX, lightY] = at(0.454, 0.4415);
  const scleraLum = lum(scleraX, scleraY);
  const irisLum = lum(irisX, irisY);
  const pupilLum = lum(pupilX, pupilY);
  const lightLum = lum(lightX, lightY);
  let irisArea = 0;
  for (let y = Math.round(0.4 * height); y < Math.round(0.52 * height); y += 1) {
    for (let x = Math.round(0.36 * width); x < Math.round(0.54 * width); x += 1) {
      if (lum(x, y) < scleraLum - 30) irisArea += 1;
    }
  }
  const pearlBox = [
    [Math.round(0.65 * width), Math.round(0.64 * height)],
    [Math.round(0.79 * width), Math.round(0.79 * height)],
  ];
  let pearlPeak = 0;
  let pearlPeakAt = [0, 0];
  for (let y = pearlBox[0][1]; y < pearlBox[1][1]; y += 1) {
    for (let x = pearlBox[0][0]; x < pearlBox[1][0]; x += 1) {
      const value = lum(x, y);
      if (value > pearlPeak) {
        pearlPeak = value;
        pearlPeakAt = [x, y];
      }
    }
  }
  const [pearlBodyX, pearlBodyY] = at(0.703, 0.702);
  const pearlLum = pearlPeak;
  const pearlBodyLum = lum(pearlBodyX, pearlBodyY);

  const LID_STEP = 15;
  const lidDark = scleraLum - 60;
  const lidFrom = Math.round(0.36 * width);
  const lidTo = Math.round(0.6 * width);
  const lidTop = (x) => {
    for (let y = Math.round(0.29 * height); y < Math.round(0.5 * height); y += 1) {
      if (lum(x, y) < lidDark) return y;
    }
    return null;
  };
  const lidSlopes = [];
  for (let x = lidFrom; x + LID_STEP <= lidTo; x += LID_STEP) {
    const y0 = lidTop(x);
    const y1 = lidTop(x + LID_STEP);
    lidSlopes.push(y0 === null || y1 === null ? null : (Math.atan2(y1 - y0, LID_STEP) * 180) / Math.PI);
  }
  const lidGaps = lidSlopes.filter((slope) => slope === null).length;
  let lidMaxTurn = 0;
  let lidMaxTurnAt = lidFrom;
  for (let index = 1; index < lidSlopes.length; index += 1) {
    if (lidSlopes[index] === null || lidSlopes[index - 1] === null) continue;
    const turn = Math.abs(lidSlopes[index] - lidSlopes[index - 1]);
    if (turn > lidMaxTurn) {
      lidMaxTurn = turn;
      lidMaxTurnAt = lidFrom + index * LID_STEP;
    }
  }
  if (lidGaps > 0) {
    console.error(
      `❌ 判不了：上眼睑轮廓断成 ${lidGaps} 段（取不到连续的「最上面那个暗像素」）⇒ 量不出转角 ⇒ 退出码 3`,
    );
    process.exit(3);
  }
  const lidSamples = [];
  for (let x = lidFrom; x <= lidTo; x += 5) lidSamples.push(lidTop(x));
  let lidKink = 0;
  let lidKinkAt = lidFrom;
  for (let index = 1; index + 1 < lidSamples.length; index += 1) {
    const a = lidSamples[index - 1];
    const b = lidSamples[index];
    const c = lidSamples[index + 1];
    if (a === null || b === null || c === null) continue;
    const second = Math.abs(c - 2 * b + a);
    if (second > lidKink) {
      lidKink = second;
      lidKinkAt = lidFrom + index * 5;
    }
  }

  const boxMin = (fx0, fy0, fx1, fy1) => {
    let min = 255;
    for (let y = Math.round(fy0 * height); y < Math.round(fy1 * height); y += 1) {
      for (let x = Math.round(fx0 * width); x < Math.round(fx1 * width); x += 1) {
        const value = lum(x, y);
        if (value < min) min = value;
      }
    }
    return min;
  };
  const paperMin = boxMin(0.02, 0.02, 0.14, 0.14); // 干净的角落（recipe 从不在这里落笔 ✓）
  const belowEyeMin = boxMin(0.34, 0.57, 0.54, 0.68); // 眼睛下方：本该是纸 ✓

  console.log(
    `\n▶ 像素级验收（只看相对关系与面积，不比对参考图 ✓）：\n` +
      `   眼白 ${scleraLum.toFixed(0)} ⇒ 虹膜 ${irisLum.toFixed(0)} ⇒ 瞳孔 ${pupilLum.toFixed(0)}` +
      `｜角膜高光 ${lightLum.toFixed(0)}｜虹膜面积 ${irisArea}px（眼框内比眼白暗 30+ ✓）\n` +
      `   上眼睑**最大二阶差分** ${lidKink}px（在 x=${lidKinkAt} ✓；实测：平滑弧 1px／折线 5px ⇒ 门 3px ✓）` +
      `｜参考：最大转角 ${lidMaxTurn.toFixed(1)}°/15px（在 x=${lidMaxTurnAt} ✓）\n` +
      `   珍珠珠体 ${pearlBodyLum.toFixed(0)}｜珍珠最亮 ${pearlLum.toFixed(0)}（在 ${pearlPeakAt.join(",")} ✓）\n` +
      `   眼睛下方"本该是纸"的最暗 ${belowEyeMin.toFixed(0)} vs 干净纸角 ${paperMin.toFixed(0)}（差 ${(paperMin - belowEyeMin).toFixed(0)}，门 ≤8 ✗）`,
  );
  const looksWrong = [];
  if (!(irisLum < scleraLum - 20)) {
    looksWrong.push(`虹膜中心 ${irisLum.toFixed(0)} 不比眼白 ${scleraLum.toFixed(0)} 暗 20 以上 ⇒ 虹膜**没显出来** ✗`);
  }
  if (!(pupilLum < irisLum - 20)) {
    looksWrong.push(`瞳孔 ${pupilLum.toFixed(0)} 不比虹膜 ${irisLum.toFixed(0)} 暗 20 以上 ⇒ 瞳孔糊在虹膜里 ✗`);
  }
  if (!(lightLum > pupilLum + 60)) {
    looksWrong.push(`角膜高光 ${lightLum.toFixed(0)} 不比瞳孔 ${pupilLum.toFixed(0)} 亮 60 以上 ⇒ 眼睛没神 ✗`);
  }
  const irisFloor = Math.round(0.003 * width * height);
  if (!(irisArea >= irisFloor)) {
    looksWrong.push(`虹膜只有 ${irisArea}px < ${irisFloor}px ⇒ 那一笔只是**一个小点** ✗（§七 诊断过同一形态 ✓）`);
  }
  if (!(pearlLum > pearlBodyLum + 25)) {
    looksWrong.push(`珍珠高光 ${pearlLum.toFixed(0)} 不比珠体 ${pearlBodyLum.toFixed(0)} 亮 25 以上 ⇒ 珍珠会像塑料球 ✗`);
  }
  if (!(belowEyeMin >= paperMin - 8)) {
    looksWrong.push(
      `眼睛下方的背景被划花了：最暗 ${belowEyeMin.toFixed(0)} vs 干净纸角 ${paperMin.toFixed(0)}（差 ${(paperMin - belowEyeMin).toFixed(0)} > 8）` +
        ` ⇒ 那一带留下**看得见的笔痕/软灰团** ✗（§七"花瓣痕"同族 ✓）⇒ 罩染要更淡、或别落在背景上 ✓`,
    );
  }
  if (!(lidKink < 3)) {
    looksWrong.push(
      `上眼睑在 x=${lidKinkAt} 处的**二阶差分到了 ${lidKink}px** ✗（门是 3px；平滑弧实测 1px ✓）` +
        ` ⇒ 眼形是**折线/多边形** ✗（台账 §七 那条 ✓）⇒ 用 smooth: true 把它画成弧 ✓`,
    );
  }

  const raw = Buffer.alloc((width * 4 + 1) * height);
  for (let y = 0; y < height; y += 1) {
    raw[y * (width * 4 + 1)] = 0;
    Buffer.from(first.bytes.buffer, first.bytes.byteOffset + y * width * 4, width * 4).copy(
      raw,
      y * (width * 4 + 1) + 1,
    );
  }
  const crcTable = [];
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    crcTable[n] = c >>> 0;
  }
  const crc32 = (buffer) => {
    let c = 0xffffffff;
    for (const byte of buffer) c = crcTable[(c ^ byte) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type, data) => {
    const head = Buffer.alloc(8);
    head.writeUInt32BE(data.length, 0);
    head.write(type, 4, "ascii");
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])), 0);
    return Buffer.concat([head, data, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  writeFileSync(
    OUT,
    Buffer.concat([
      Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
      chunk("IHDR", ihdr),
      chunk("IDAT", deflateSync(raw)),
      chunk("IEND", Buffer.alloc(0)),
    ]),
  );
  console.log(`▶ 出图：${OUT}（${width}×${height}）`);

  console.log(`\n▶ 缺口清单（${gaps.length} 条）：`);
  if (gaps.length === 0) console.log("  （无）—— 现有 MCP 的这条链路没有暴露缺口");
  for (const [index, text] of gaps.entries()) console.log(`  ${index + 1}. ${text}`);

  if (!same) {
    console.error("❌ 两遍结果不一致 ⇒ 违反「确定性」硬约束（产品问题）");
    process.exit(1);
  }
  if (looksWrong.length > 0) {
    console.error(`\n❌ 像素级验收不过（${looksWrong.length} 项）—— 画出来了，但**不像眼睛/珍珠** ✗：`);
    for (const text of looksWrong) console.error(`   · ${text}`);
    console.error("   ⇒ 这是**产品问题**（落笔链路）还是**编排问题**（这一支笔/这个坐标 ✗）？");
    console.error("   ⇒ 台账 §七／§八 的判法：**平涂/实心形状用 `draw_stroke`，肌理/渐变才用物理笔** ✓");
    process.exit(1);
  }
  console.log("✓ 验收：能画出来、逐字节可复现、且**像素级看像眼睛 ＋ 珍珠** ✓");
  process.exit(0);
};

await main();
