const SHELL = [
  "/health",
  "/",
  "/favicon.svg",
  "/brand/svg/icon-light.svg",
  "/brush-previews/index.json",
  "/wasm/yanshi_wasm.js",
  "/brush-local.js",
  "/wasm/yanshi_wasm_bg.wasm",
  "/viewer.css",
  "/viewer-app.js",
  "/i18n.js",
  "/mp4-lite.js",
  "/webm-lite.js",
  "/timelapse-local.js",
  // **名字里的特殊字符必须逐段编码**（与 `viewer-app.js` 的 `brushAssetUrl` 同一把尺子）：
  "/brushes/100_pct__Opaque.myb",
  "/brushes/1pixel.myb",
  "/brushes/2B_pencil.myb",
  "/brushes/4H_pencil.myb",
  "/brushes/8B_Pencil_n_1.myb",
  "/brushes/Airbrush_a.myb",
  "/brushes/B-pencil.myb",
  "/brushes/Beamlight.myb",
  "/brushes/BigAirbrush.myb",
  "/brushes/Blender.myb",
  "/brushes/Blur_Fast.myb",
  "/brushes/Classic_Paint.myb",
  "/brushes/Clouds.myb",
  "/brushes/DNA_brush.myb",
  "/brushes/Delayed_.myb",
  "/brushes/Dirty_Noise.myb",
  "/brushes/Dirty_Transparent_sk.myb",
  "/brushes/Dissolver.myb",
  "/brushes/Eraser.myb",
  "/brushes/Fan_n_1.myb",
  "/brushes/Flat2_n_1.myb",
  "/brushes/Flight_Feathers.myb",
  "/brushes/Fount-offset_n_1.myb",
  "/brushes/Fountain_SF_n_1.myb",
  "/brushes/Glow_Airbrush.myb",
  "/brushes/Grain.myb",
  "/brushes/HalfTone_n_1.myb",
  "/brushes/HalfToneCMY_n_1.myb",
  "/brushes/Hard_Eraser.myb",
  "/brushes/Marker.myb",
  "/brushes/P-Shade.myb",
  "/brushes/Pastel_1.myb",
  "/brushes/PenBrush.myb",
  "/brushes/Pencil-_Left_Handed.myb",
  "/brushes/Posterizer.myb",
  "/brushes/RS_blendOP.myb",
  "/brushes/Round_n_1.myb",
  "/brushes/Round.myb",
  "/brushes/Round_Bl.myb",
  "/brushes/Sketch_1.myb",
  "/brushes/Sketcher2_sk.myb",
  "/brushes/Smear.myb",
  "/brushes/Smear_sm.myb",
  "/brushes/Soft_Eraser.myb",
  "/brushes/Splash.myb",
  "/brushes/Tail_Feathers.myb",
  "/brushes/Tail_Feathers2.myb",
  "/brushes/Thin_Pen.myb",
  "/brushes/WateryFlatbrush.myb",
  "/brushes/Wet_Direction.myb",
  "/brushes/acrylic-03-only-water.myb",
  "/brushes/acrylic-03-paint.myb",
  "/brushes/acrylic-03-with-water.myb",
  "/brushes/acrylic-04-only-water.myb",
  "/brushes/acrylic-04-paint.myb",
  "/brushes/acrylic-04-with-water.myb",
  "/brushes/acrylic-05-only-water.myb",
  "/brushes/acrylic-05-paint.myb",
  "/brushes/acrylic-05-with-water.myb",
  "/brushes/airbruch_press_a.myb",
  "/brushes/airbrush.myb",
  "/brushes/airsmudge_a.myb",
  "/brushes/airsmudgeultimate_sk.myb",
  "/brushes/arrow_n_1.myb",
  "/brushes/ballpen.myb",
  "/brushes/basic.myb",
  "/brushes/basic_digital_brush.myb",
  "/brushes/basic_digital_brush_smudging.myb",
  "/brushes/basic_digital_knife.myb",
  "/brushes/basic_digital_knife_smudging.myb",
  "/brushes/blend+paint.myb",
  "/brushes/blending.myb",
  "/brushes/blending_knife.myb",
  "/brushes/blur.myb",
  "/brushes/brush.myb",
  "/brushes/brushkit-pen.myb",
  "/brushes/bubble.myb",
  "/brushes/bulk.myb",
  "/brushes/calligraphy.myb",
  "/brushes/chalk.myb",
  "/brushes/charcoal-01.myb",
  "/brushes/charcoal-03.myb",
  "/brushes/charcoal-04.myb",
  "/brushes/charcoal-blur1.myb",
  "/brushes/charcoal.myb",
  "/brushes/classic-brush.myb",
  "/brushes/classic-knife.myb",
  "/brushes/classic-pen.myb",
  "/brushes/classic_sk.myb",
  "/brushes/classicroundblock_static_c.myb",
  "/brushes/coarse_bulk_1.myb",
  "/brushes/coarse_bulk_2.myb",
  "/brushes/coarse_bulk_3.myb",
  "/brushes/deevad-2B_pencil.myb",
  "/brushes/deevad-brush.myb",
  "/brushes/deevad-pen.myb",
  "/brushes/detail_brush_large.myb",
  "/brushes/detail_brush_large_glazing.myb",
  "/brushes/detail_brush_thin.myb",
  "/brushes/detail_brush_thin_glazing.myb",
  "/brushes/dry_brush.myb",
  "/brushes/extreme_round_l.myb",
  "/brushes/fill.myb",
  "/brushes/fill_c.myb",
  "/brushes/flat_bar_l.myb",
  "/brushes/fur.myb",
  "/brushes/glow.myb",
  "/brushes/grainy_blending.myb",
  "/brushes/hard_blot.myb",
  "/brushes/hard_sting.myb",
  "/brushes/imp_blending.myb",
  "/brushes/imp_details.myb",
  "/brushes/impressionism.myb",
  "/brushes/ink-slowline_s.myb",
  "/brushes/ink_blot.myb",
  "/brushes/ink_eraser.myb",
  "/brushes/ink_slow_s.myb",
  "/brushes/inkster_l.myb",
  "/brushes/irregular_ink.myb",
  "/brushes/kabura.myb",
  "/brushes/kneaded_eraser.myb",
  "/brushes/kneaded_eraser_large.myb",
  "/brushes/large_hard_eraser.myb",
  "/brushes/large_watercolor_fringe.myb",
  "/brushes/leaves.myb",
  "/brushes/liner.myb",
  "/brushes/long_grass.myb",
  "/brushes/marker-01.myb",
  "/brushes/marker-05.myb",
  "/brushes/marker_fat.myb",
  "/brushes/marker_small.myb",
  "/brushes/modelling.myb",
  "/brushes/modelling2.myb",
  "/brushes/oil-01-clean.myb",
  "/brushes/oil-01-paint.myb",
  "/brushes/oil-03-clean.myb",
  "/brushes/oil-03-paint.myb",
  "/brushes/oil-06-clean.myb",
  "/brushes/oil-06-paint.myb",
  "/brushes/oil-mop.myb",
  "/brushes/only_water_fringe.myb",
  "/brushes/paint_barrr_sm.myb",
  "/brushes/paint_radius_2_sm.myb",
  "/brushes/paint_sm.myb",
  "/brushes/particules_3.myb",
  "/brushes/particules_eraser.myb",
  "/brushes/pen-note.myb",
  "/brushes/pencil-2b.myb",
  "/brushes/pencil-8b.myb",
  "/brushes/pencil.myb",
  "/brushes/pick_and_drag.myb",
  "/brushes/pixel_hardink.myb",
  "/brushes/pixelblocking.myb",
  "/brushes/pointy_ink.myb",
  "/brushes/puantilism.myb",
  "/brushes/puantilism2.myb",
  "/brushes/ramon-2B_pencil.myb",
  "/brushes/ramon-Knife.myb",
  "/brushes/ramon-Pen.myb",
  "/brushes/rigger_brush.myb",
  "/brushes/rigger_brush_thin.myb",
  "/brushes/rough.myb",
  "/brushes/rounded.myb",
  "/brushes/sewing.myb",
  "/brushes/short_grass.myb",
  "/brushes/slow_ink.myb",
  "/brushes/small_blot.myb",
  "/brushes/smudge+paint.myb",
  "/brushes/smudge.myb",
  "/brushes/smudge_ink(0.7)_sm.myb",
  "/brushes/soft-dip-pen.myb",
  "/brushes/soft.myb",
  "/brushes/soft_irregular.myb",
  "/brushes/spaced-blot.myb",
  "/brushes/speed_blot.myb",
  "/brushes/splatter-02.myb",
  "/brushes/splatter-04.myb",
  "/brushes/sponge_smudging.myb",
  "/brushes/spray.myb",
  "/brushes/spray2.myb",
  "/brushes/subtle_pencil.myb",
  "/brushes/texture-03.myb",
  "/brushes/texture-06.myb",
  "/brushes/texture-12.myb",
  "/brushes/textured_ink.myb",
  "/brushes/thin_hard_eraser.myb",
  "/brushes/thin_watercolor.myb",
  "/brushes/track.myb",
  "/brushes/water-01.myb",
  "/brushes/water-02.myb",
  "/brushes/water-05.myb",
  "/brushes/water-06.myb",
  "/brushes/watercolor-02-paint.myb",
  "/brushes/watercolor-02-water.myb",
  "/brushes/watercolor_expressive.myb",
  "/brushes/watercolor_glazing.myb",
  "/brushes/wet_knife.myb",
  "/brushes/wet_paint_sm.myb",
  "/brushes/wet_round.myb",
];
const CACHE = "yanshi-shell-__BUILD_ID__";
// **取证报告单独一个缓存**（固定名，不随 BUILD_ID 变）—— 它要跨版本可读，
// 否则 `activate` 删旧缓存时会把报告一起删掉（2026-10-06 实测：判据读到 null）。
const REPORT_CACHE = "yanshi-sw-report";
self.addEventListener("install", (event) => {
  event.waitUntil((async () => {
    const cache = await caches.open(CACHE);
    self.__swPrecacheFailures = [];
    await Promise.all(
      SHELL.map((url) =>
        cache.add(url).catch((error) => {
          self.__swPrecacheFailures.push({ url, error: String((error && error.message) || error) });
        })
      )
    );
    //       `error: 资源加载失败 .../brush-previews/Blender.myb.png`** ✓
    let previewCount = 0;
    try {
      const indexRes = await fetch("/brush-previews/index.json", { cache: "no-store" });
      if (indexRes.ok) {
        const index = await indexRes.json();
        const names = Object.values((index && index.files) || {}).filter(
          (v) => typeof v === "string" && v.length > 0
        );
        previewCount = names.length;
        await Promise.all(
          names.map((name) => {
            const url = "/brush-previews/" + encodeURIComponent(name);
            return cache.add(url).catch((error) => {
              self.__swPrecacheFailures.push({
                url,
                error: String((error && error.message) || error),
              });
            });
          })
        );
      } else {
        self.__swPrecacheFailures.push({
          url: "/brush-previews/index.json",
          error: "索引不可读：HTTP " + indexRes.status,
        });
      }
    } catch (error) {
      self.__swPrecacheFailures.push({
        url: "/brush-previews/index.json",
        error: "读索引失败：" + String((error && error.message) || error),
      });
    }
    try {
      const reportCache = await caches.open(REPORT_CACHE);
      await reportCache.put(
        new Request("/__sw_precache_report"),
        new Response(
          JSON.stringify({
            total: SHELL.length + previewCount,
            shell: SHELL.length,
            previews: previewCount,
            failed: self.__swPrecacheFailures,
            finished_at: Date.now(),
          }),
          { headers: { "content-type": "application/json" } }
        )
      );
    } catch (error) {
      const reason = String((error && error.message) || error);
      console.warn("SW 预缓存报告没写进 " + REPORT_CACHE + "：" + reason);
      try {
        await cache.put(
          new Request("/__sw_precache_report"),
          new Response(
            JSON.stringify({
              total: SHELL.length + previewCount,
              shell: SHELL.length,
              previews: previewCount,
              failed: self.__swPrecacheFailures,
              finished_at: Date.now(),
              report_write_error: reason,
            }),
            { headers: { "content-type": "application/json" } }
          )
        );
      } catch (second) {
        console.warn("SW 预缓存报告回退写入也失败：" + String((second && second.message) || second));
      }
    }
    if (self.__swPrecacheFailures.length > 0) {
      console.warn(
        "SW 预缓存失败 " + self.__swPrecacheFailures.length + "/" + SHELL.length + " 条：" +
          JSON.stringify(self.__swPrecacheFailures.slice(0, 8))
      );
    }
    await self.skipWaiting();
  })());
});
self.addEventListener("activate", (event) => {
  event.waitUntil((async () => {
    const names = await caches.keys();
    await Promise.all(
      names.filter((name) => name !== CACHE && name !== REPORT_CACHE).map((name) => caches.delete(name))
    );
    await self.clients.claim();
  })());
});
// **实测依据**（同一份构建 ✓ 每格 sabotage 都读回确认生效 ✓ 每格还原后复测都 commit ✓）：
//   · `Cache.prototype.put` 换成永不 settle ⇒ 导航 **122 ms 照样 commit** ✓
//   · `CacheStorage.prototype.open` 换成永不 settle ⇒ 导航 **停在半路 ✓ 21 s 都没有 commit** ✗
//   · `open` 换成直接抛 `QuotaExceededError` ⇒ 导航 commit ✓（外层 `catch` 走 `caches.match` 兜住了 ✓）
self.__swWriteFailures = self.__swWriteFailures || [];
function swNoteWriteFailure(key, error) {
  const item = {
    key: String((key && key.url) || key),
    error: String((error && error.message) || error),
  };
  self.__swWriteFailures.push(item);
  console.warn("SW 写缓存失败（本次响应不受影响 ✓）：" + JSON.stringify(item));
}
async function swTeeIntoCache(key, copy) {
  try {
    const cache = await caches.open(CACHE);
    await cache.put(key, copy);
  } catch (error) {
    swNoteWriteFailure(key, error);
  }
}
const CACHE_READ_DEADLINE_MS = 1500;
function swWithDeadline(promise, ms) {
  return Promise.race([promise, new Promise((resolve) => setTimeout(() => resolve(undefined), ms))]);
}
self.addEventListener("fetch", (event) => {
  const request = event.request;
  if (request.method !== "GET") return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;
  if (url.pathname.startsWith("/api/blob/")) {
    event.respondWith((async () => {
      const opened = await swWithDeadline((async () => {
        const cache = await caches.open(CACHE);
        return { cache: cache, hit: await cache.match(request, { ignoreSearch: true }) };
      })(), CACHE_READ_DEADLINE_MS);
      const cache = opened && opened.cache;
      const hit = opened && opened.hit;
      if (hit) return hit;
      try {
        const response = await fetch(request);
        if (response && response.ok) event.waitUntil(swTeeIntoCache(request, response.clone()));
        return response;
      } catch (error) {
        const fallback = cache ? await cache.match(request, { ignoreSearch: true }) : undefined;
        if (fallback) return fallback;
        throw error;
      }
    })());
    return;
  }
  if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/ws")) return;
  const neverCache = url.pathname === "/service-worker.js";
  event.respondWith((async () => {
    let response = null;
    try {
      response = await fetch(request);
      //
      if (response && response.ok && !neverCache && response.status !== 206) {
        const key = request.mode === "navigate" ? "/" : request;
        event.waitUntil(swTeeIntoCache(key, response.clone()));
      }
      return response;
    } catch (error) {
      const cached = await caches.match(request, { ignoreSearch: true });
      if (cached) return cached;
      const shell = await caches.match("/");
      if (shell) return shell;
      throw error;
    }
  })());
});
