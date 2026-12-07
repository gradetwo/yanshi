//
//
//
//

/**
 * **★ 取笔刷文件全文 ✓ ★**（**∴ 笔刷名要 URL 编码 ✗** —— **`#` ⇒ `%23` ✓**，
 * 见 `crates/yanshi-http/src/server.rs:486-500` 的说明 ✓）。
 * @param {string} brush **如 `100%_Opaque.myb` 或 `8B_Pencil#1.myb` ✓**
 */
const brushTextCache = new Map();

export async function fetchBrushText(brush) {
  const name = String(brush || "100%_Opaque.myb");
  if (brushTextCache.has(name)) return brushTextCache.get(name);
  //     ```
  //     ```
  const encoded = encodeURIComponent(name);
  let res = await fetch("/brushes/" + encoded);
  //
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
        // Include the exact URLs that failed: the reported name is the caller's input,
        // while the request uses the encoded form, and without the urls we cannot tell
        // which deployment layout was in front of us.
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
  //   `/brushes/*.myb` 缺失时，静态托管的 SPA fallback 返回 `index.html`
  //   笔刷文件是 JSON（`{"comment": "MyPaint brush file", ...}`），首字符不是 `{` 就一定是拿错了。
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

/**
 * **★ 用内核渲染一笔 ⇒ 返回 RGBA8 ✗ ★**（**∴ 失败时**抛出可读原因 ✗，**绝不静默 ✓**）。
 * @param {object} kernel **已初始化的 `WasmKernel` ✓**（**∴ 调用方负责 `await mod.default()` ✓**）
 * @param {{myb:string, points:Array, size?:number, color?:object, region:{x:number,y:number,w:number,h:number}, base?:object}} req
 * @returns {Uint8Array} **`region.w * region.h * 4` 字节 ✓**
 */
export function paintWithKernel(kernel, req) {
  if (!kernel) throw new Error("内核未就绪 ⇒ 无法落笔");
  const request = {
    myb: req.myb,
    points: req.points || [],
    size: req.size ?? null,
    color: req.color ?? null,
    opacity: null,
    hardness: null,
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

/** **★ 取区域底图（**涂抹类必需 ✓）✗ ★** ⇒ 从内核渲染该区域的 RGBA ✓。 */
export function baseFromKernel(kernel, region) {
  const rgba = kernel.render_region_rgba(region.x, region.y, region.w, region.h);
  if (!rgba || rgba.length === 0) return null;
  return { width: region.w, height: region.h, rgba: Array.from(rgba) };
}
