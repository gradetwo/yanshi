
const brushTextCache = new Map();

export async function fetchBrushText(brush) {
  const name = String(brush || "100%_Opaque.myb");
  if (brushTextCache.has(name)) return brushTextCache.get(name);
  const encoded = encodeURIComponent(name);
  let res = await fetch("/brushes/" + encoded);
  if (!res.ok) {
    const status = res.status;
    const failedUrl = res.url;
    const safeName = name.replace(/%/g, "_pct_").replace(/#/g, "_n_");
    const safeEncoded = encodeURIComponent(safeName);
    if (safeEncoded !== encoded) {
      const alt = await fetch("/brushes/" + safeEncoded);
      if (alt.ok) {
        res = alt;
      } else {
        throw new Error("笔刷取不到：" + name + " ⇒ HTTP " + status +
                        "｜请求 URL ＝ " + String(failedUrl || "(未知)") +
                        "｜也试过 ＝ " + String(alt.url || safeEncoded) +
                        "｜base ＝ " + String(location.href));
      }
    } else {
      throw new Error("笔刷取不到：" + name + " ⇒ HTTP " + status +
                      "｜请求 URL ＝ " + String(failedUrl || "(未知)") +
                      "｜base ＝ " + String(location.href));
    }
  }
  const text = await res.text();
  const trimmed = text.trimStart();
  if (!trimmed.startsWith("{")) {
    throw new Error("笔刷取到错误内容：" + name + " ⇒ 首字符為 " +
                    JSON.stringify(trimmed.slice(0, 60)) +
                    "（期望 JSON 笔刷定义，可能是 SPA fallback 的 HTML）" +
                    "｜请求 URL ＝ " + String(res.url || "(未知)"));
  }
  brushTextCache.set(name, text);
  return text;
}

export function paintWithKernel(kernel, req) {
  if (!kernel) throw new Error("内核未就绪 ⇒ 无法落笔");
  const request = {
    myb: req.myb,
    points: req.points || [],
    size: req.size ?? null,
    color: req.color ?? null,
    opacity: req.opacity ?? null,
    hardness: req.hardness ?? null,
    region: { x: req.region.x, y: req.region.y, w: req.region.w, h: req.region.h },
    base: req.base ?? null,
  };
  const rgba = kernel.paint_brush(JSON.stringify(request));
  if (!rgba || rgba.length === 0) {
    let why = "";
    try { why = kernel.paint_brush_error(); } catch (e) { why = "取错误也失败：" + e; }
    throw new Error("内核未产出像素：" + (why || "（没有给出原因）"));
  }
  const want = req.region.w * req.region.h * 4;
  if (rgba.length !== want) {
    throw new Error("内核产出字节数不符：期望 " + want + "，实得 " + rgba.length);
  }
  return rgba;
}

export function baseFromKernel(kernel, region) {
  const rgba = kernel.render_region_rgba(region.x, region.y, region.w, region.h);
  if (!rgba || rgba.length === 0) return null;
  return { width: region.w, height: region.h, rgba: Array.from(rgba) };
}
