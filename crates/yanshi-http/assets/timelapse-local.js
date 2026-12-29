
(function () {
  "use strict";

  const DEFAULT_FRAME_EVERY = 10;
  const DEFAULT_FPS = 30;
  const KERNEL_MEMORY = 2 * 1024 * 1024 * 1024;
  const WHITE = 255;

  class Cancelled extends Error {
    constructor() {
      super("已取消");
      this.name = "Cancelled";
    }
  }

  const throwIfAborted = (signal) => {
    if (signal && signal.aborted) throw new Cancelled();
  };

  async function exportTimelapse(opts) {
    const {
      WasmKernel,
      docId,
      width,
      height,
      atoms,
      fetchBlob,
      frameEvery = DEFAULT_FRAME_EVERY,
      fps = DEFAULT_FPS,
      onProgress = () => {},
      signal = null,
    } = opts || {};

    if (typeof WasmKernel !== "function") {
      throw new Error("页面的 WASM 内核还没就绪（等它加载完再点，或刷新一次）");
    }
    if (!width || !height) throw new Error("缺少文档真实尺寸（width/height）");
    if (!Array.isArray(atoms) || atoms.length === 0) throw new Error("这个工程里没有 atom");
    const VideoEncoderCtor = globalThis.VideoEncoder;
    if (typeof VideoEncoderCtor !== "function") {
      const error = new Error("这个浏览器不支持 WebCodecs（VideoEncoder）⇒ 换 Chrome/Edge/Safari 16.4+");
      error.code = "webcodecs_unsupported";
      throw error;
    }

    const wantCodec = String(
      (opts && opts.codec) || globalThis.__YANSHI_TIMELAPSE_CODEC || "auto",
    ).toLowerCase();
    const CODECS = [
      {
        key: "avc",
        codec: "avc1.640028",
        container: "mp4",
        mime: "video/mp4",
        ext: "mp4",
        extra: { avc: { format: "avc" } },
        muxer: "YanshiMp4",
      },
      {
        key: "vp9",
        codec: "vp09.00.10.08",
        container: "webm",
        mime: "video/webm",
        ext: "webm",
        extra: {},
        muxer: "YanshiWebm",
        webmCodec: "V_VP9",
      },
      {
        key: "vp8",
        codec: "vp8",
        container: "webm",
        mime: "video/webm",
        ext: "webm",
        extra: {},
        muxer: "YanshiWebm",
        webmCodec: "V_VP8",
      },
    ];
    const candidates =
      wantCodec === "auto" ? CODECS : CODECS.filter((c) => c.key === wantCodec);
    if (!candidates.length) throw new Error(`不认识的 codec：${wantCodec}`);
    const probeSupported = async (entry) => {
      if (typeof VideoEncoderCtor.isConfigSupported !== "function") return true;
      try {
        const probe = await VideoEncoderCtor.isConfigSupported({
          codec: entry.codec,
          width,
          height,
          bitrate: 8_000_000,
          framerate: fps,
          ...entry.extra,
        });
        return Boolean(probe && probe.supported);
      } catch (error) {
        console.warn(`[timelapse] 探测 ${entry.codec} 时出错`, error);
        return false;
      }
    };
    let chosen = null;
    const tried = [];
    for (const entry of candidates) {
      if (typeof globalThis[entry.muxer] !== "function") {
        tried.push(`${entry.key}（缺封装器 ${entry.muxer}）`);
        continue;
      }
      if (await probeSupported(entry)) {
        chosen = entry;
        break;
      }
      tried.push(entry.key);
    }
    if (!chosen) {
      const error = new Error(
        `这台机器没有一个可用的视频编码器（试过：${tried.join("／")}）⇒ 换一台或换浏览器再试`,
      );
      error.code = "no_encoder";
      throw error;
    }
    console.log(
      `[timelapse] 编码器：${chosen.codec}（${chosen.container}）` +
        (tried.length ? `｜跳过了 ${tried.join("／")}` : ""),
    );

    const startedAt = Date.now();
    const every = Math.max(1, Math.floor(frameEvery));
    const total = atoms.length;

    onProgress(0, total, "准备");
    const kernel = new WasmKernel(
      `timelapse-${docId || "doc"}-${Date.now()}`,
      256,
      width,
      height,
      KERNEL_MEMORY,
    );

    const hashes = new Set();
    for (const atom of atoms) {
      const hash = atom && atom.payload && atom.payload.bitmap && atom.payload.bitmap.blob_hash;
      if (typeof hash === "string" && hash) {
        hashes.add(hash.startsWith("sha256:") ? hash : "sha256:" + hash);
      }
      const refBlobs = atom && atom.refs && Array.isArray(atom.refs.blobs) ? atom.refs.blobs : [];
      for (const rb of refBlobs) {
        if (typeof rb === "string" && rb) {
          hashes.add(rb.startsWith("sha256:") ? rb : "sha256:" + rb);
        }
      }
    }
    let loaded = 0;
    const missingBlobs = [];
    for (const hash of hashes) {
      throwIfAborted(signal);
      try {
        const bytes = await fetchBlob(hash);
        if (bytes && bytes.length) {
          kernel.blob_put(bytes);
        } else {
          missingBlobs.push(hash);
          console.warn(`[timelapse] blob ${hash.slice(0, 15)} 为空或缺失`);
        }
      } catch (error) {
        missingBlobs.push(hash);
        console.warn(`[timelapse] blob ${hash.slice(0, 15)} 取不到 ⇒ 这一笔会缺内容`, error);
      }
      loaded += 1;
      onProgress(loaded, hashes.size, "取位图");
    }

    const chunks = [];
    let muxer = null;
    let dropped = 0;
    let lastDuration = Math.round(1_000_000 / fps);
    let description = null;

    const frames = [];
    const encoder = new VideoEncoderCtor({
      output: (chunk, metadata) => {
        const bytes = new Uint8Array(chunk.byteLength);
        chunk.copyTo(bytes);
        frames.push({ bytes, timestamp: chunk.timestamp, type: chunk.type });
        if (!description && metadata && metadata.decoderConfig && metadata.decoderConfig.description) {
          const d = metadata.decoderConfig.description;
          description = d instanceof Uint8Array ? d : new Uint8Array(d);
        }
      },
      error: (error) => {
        dropped += 1;
        console.error("[timelapse] 编码器报错:", error);
      },
    });
    encoder.configure({
      codec: chosen.codec,
      width,
      height,
      bitrate: 8_000_000,
      framerate: fps,
      ...chosen.extra,
    });

    let encoded = 0;
    const canvas = new Uint8Array(width * height * 4);
    for (let i = 0; i < total; i++) {
      throwIfAborted(signal);
      const atom = atoms[i];
      try {
        kernel.apply_atom_json(typeof atom === "string" ? atom : JSON.stringify(atom));
      } catch (error) {
        console.warn(`[timelapse] 第 ${i} 个 atom 没被内核接受`, error);
      }
      const isLast = i === total - 1;
      if ((i + 1) % every === 0 || isLast) {
        const rgba = kernel.render_region_rgba(0, 0, width, height);
        for (let p = 0; p < canvas.length; p += 4) {
          const a = rgba[p + 3];
          if (a === WHITE) {
            canvas[p] = rgba[p];
            canvas[p + 1] = rgba[p + 1];
            canvas[p + 2] = rgba[p + 2];
            canvas[p + 3] = 255;
          } else {
            const f = a / 255;
            canvas[p] = Math.round(rgba[p] * f + WHITE * (1 - f));
            canvas[p + 1] = Math.round(rgba[p + 1] * f + WHITE * (1 - f));
            canvas[p + 2] = Math.round(rgba[p + 2] * f + WHITE * (1 - f));
            canvas[p + 3] = 255;
          }
        }
        const timestamp = Math.round((encoded * 1_000_000) / fps);
        const frame = new VideoFrame(canvas, {
          format: "RGBA",
          codedWidth: width,
          codedHeight: height,
          timestamp,
        });
        encoder.encode(frame, { keyFrame: encoded % (fps * 2) === 0 });
        frame.close();
        encoded += 1;
        onProgress(i + 1, total, "渲染");
      }
      if (i % 8 === 7) await new Promise((resolve) => setTimeout(resolve, 0));
    }

    onProgress(total, total, "收尾");
    await encoder.flush();
    encoder.close();

    if (dropped > 0) {
      console.warn(`[timelapse] 有 ${dropped} 次编码报错 ⇒ 视频可能不完整`);
    }
    if (!frames.length) throw new Error("一帧都没编出来 ⇒ 拿不到视频");

    let finished;
    if (chosen.container === "mp4") {
      muxer = new globalThis.YanshiMp4({
        width,
        height,
        timescale: 1_000_000,
        description,
      });
      for (let i = 0; i < frames.length; i++) {
        const current = frames[i];
        let duration = lastDuration;
        if (i + 1 < frames.length) {
          duration = Math.max(1, frames[i + 1].timestamp - current.timestamp);
          lastDuration = duration;
        }
        muxer.addSample(current.bytes, duration, current.type === "key");
      }
      finished = muxer.finish();
    } else {
      muxer = new globalThis.YanshiWebm({
        width,
        height,
        codec: chosen.webmCodec,
        fps,
      });
      for (const current of frames) {
        muxer.addSample(current.bytes, Math.round(current.timestamp / 1000), current.type === "key");
      }
      finished = muxer.finish();
    }
    void chunks;
    return {
      blob: new Blob([finished], { type: chosen.mime }),
      frames: frames.length,
      ms: Date.now() - startedAt,
      container: chosen.container,
      codec: chosen.codec,
      missingBlobs,
    };
  }

  async function exportAndDownload(opts) {
    const result = await exportTimelapse(opts);
    const ext = result.container === "webm" ? "webm" : "mp4";
    const name =
      (opts && opts.filename) ||
      `timelapse-${(opts && opts.docId) || "doc"}-${Date.now()}.${ext}`;
    const url = URL.createObjectURL(result.blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = name;
    document.body.appendChild(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
    return { ...result, filename: name };
  }

  globalThis.YanshiTimelapse = { exportTimelapse, exportAndDownload, Cancelled };
})();
