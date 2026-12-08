
function vint(value) {
  for (let len = 1; len <= 8; len++) {
    const max = Math.pow(2, 7 * len) - 2;
    if (value <= max) {
      const bytes = new Uint8Array(len);
      let rest = value;
      for (let i = len - 1; i >= 0; i--) {
        bytes[i] = rest & 0xff;
        rest = Math.floor(rest / 256);
      }
      bytes[0] |= 1 << (8 - len); // **∴ 长度标记位 ✓**
      return bytes;
    }
  }
  throw new Error("VINT 太长：" + value);
}

const concat = (parts) => {
  let total = 0;
  for (const p of parts) total += p.length;
  const out = new Uint8Array(total);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
};

const u8 = (v) => Uint8Array.from([v & 0xff]);

function element(idBytes, payload) {
  return concat([idBytes, vint(payload.length), payload]);
}

const ID = {
  EBML: Uint8Array.from([0x1a, 0x45, 0xdf, 0xa3]),
  EBMLVersion: Uint8Array.from([0x42, 0x86]),
  EBMLReadVersion: Uint8Array.from([0x42, 0xf7]),
  EBMLMaxIDLength: Uint8Array.from([0x42, 0xf2]),
  EBMLMaxSizeLength: Uint8Array.from([0x42, 0xf3]),
  DocType: Uint8Array.from([0x42, 0x82]),
  DocTypeVersion: Uint8Array.from([0x42, 0x87]),
  DocTypeReadVersion: Uint8Array.from([0x42, 0x85]),
  Segment: Uint8Array.from([0x18, 0x53, 0x80, 0x67]),
  Info: Uint8Array.from([0x15, 0x49, 0xa9, 0x66]),
  TimestampScale: Uint8Array.from([0x2a, 0xd7, 0xb1]),
  MuxingApp: Uint8Array.from([0x4d, 0x80]),
  WritingApp: Uint8Array.from([0x57, 0x41]),
  Duration: Uint8Array.from([0x44, 0x89]),
  Tracks: Uint8Array.from([0x16, 0x54, 0xae, 0x6b]),
  TrackEntry: Uint8Array.from([0xae]),
  TrackNumber: Uint8Array.from([0xd7]),
  TrackUID: Uint8Array.from([0x73, 0xc5]),
  TrackType: Uint8Array.from([0x83]),
  FlagLacing: Uint8Array.from([0x9c]),
  CodecID: Uint8Array.from([0x86]),
  DefaultDuration: Uint8Array.from([0x23, 0xe3, 0x83]),
  Video: Uint8Array.from([0xe0]),
  PixelWidth: Uint8Array.from([0xb0]),
  PixelHeight: Uint8Array.from([0xba]),
  Cluster: Uint8Array.from([0x1f, 0x43, 0xb6, 0x75]),
  Timestamp: Uint8Array.from([0xe7]),
  SimpleBlock: Uint8Array.from([0xa3]),
};

function uintBytes(value) {
  if (value === 0) return u8(0);
  const bytes = [];
  let rest = value;
  while (rest > 0) {
    bytes.unshift(rest & 0xff);
    rest = Math.floor(rest / 256);
  }
  return Uint8Array.from(bytes);
}

const text = (s) => {
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i) & 0xff;
  return out;
};

class YanshiWebm {
  constructor(options) {
    const opts = options || {};
    this.width = opts.width || 0;
    this.height = opts.height || 0;
    this.codec = opts.codec === "V_VP8" ? "V_VP8" : "V_VP9";
    this.fps = opts.fps || 30;
    this.samples = [];
  }

  addSample(bytes, timestampMs, isKey) {
    const data = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    this.samples.push({ data, ts: Math.max(0, Math.round(timestampMs)), key: Boolean(isKey) });
    return this;
  }

  #header() {
    const ebml = element(
      ID.EBML,
      concat([
        element(ID.EBMLVersion, u8(1)),
        element(ID.EBMLReadVersion, u8(1)),
        element(ID.EBMLMaxIDLength, u8(4)),
        element(ID.EBMLMaxSizeLength, u8(8)),
        element(ID.DocType, text("webm")),
        element(ID.DocTypeVersion, u8(2)),
        element(ID.DocTypeReadVersion, u8(2)),
      ]),
    );
    const info = element(
      ID.Info,
      concat([
        element(ID.TimestampScale, uintBytes(1_000_000)),
        element(ID.MuxingApp, text("yanshi-webm-lite")),
        element(ID.WritingApp, text("yanshi-webm-lite")),
        element(
          ID.Duration,
          (() => {
            const last = this.samples.length ? this.samples[this.samples.length - 1].ts : 0;
            const buffer = new ArrayBuffer(8);
            new DataView(buffer).setFloat64(0, last + 1000 / this.fps);
            return new Uint8Array(buffer);
          })(),
        ),
      ]),
    );
    const tracks = element(
      ID.Tracks,
      element(
        ID.TrackEntry,
        concat([
          element(ID.TrackNumber, u8(1)),
          element(ID.TrackUID, uintBytes(1)),
          element(ID.TrackType, u8(1)), // 1 ＝ 视频 ✓
          element(ID.FlagLacing, u8(0)),
          element(ID.CodecID, text(this.codec)),
          element(ID.DefaultDuration, uintBytes(Math.round(1e9 / this.fps))),
          element(
            ID.Video,
            concat([
              element(ID.PixelWidth, uintBytes(this.width)),
              element(ID.PixelHeight, uintBytes(this.height)),
            ]),
          ),
        ]),
      ),
    );
    return { ebml, info, tracks };
  }

  finish() {
    const { ebml, info, tracks } = this.#header();
    const clusters = [];
    let current = null;
    for (const sample of this.samples) {
      if (!current || (sample.key && current.blocks.length > 0)) {
        current = { ts: sample.ts, blocks: [] };
        clusters.push(current);
      }
      const relative = Math.max(-32768, Math.min(32767, sample.ts - current.ts));
      const head = new Uint8Array(4);
      head[0] = 0x81; // track 1 的 VINT ✓
      head[1] = (relative >> 8) & 0xff;
      head[2] = relative & 0xff;
      head[3] = sample.key ? 0x80 : 0x00;
      current.blocks.push(
        element(ID.SimpleBlock, concat([head, sample.data])),
      );
    }
    const clusterBytes = clusters.map((cluster) =>
      element(
        ID.Cluster,
        concat([element(ID.Timestamp, uintBytes(cluster.ts)), ...cluster.blocks]),
      ),
    );
    const segment = element(ID.Segment, concat([info, tracks, ...clusterBytes]));
    return concat([ebml, segment]);
  }
}

globalThis.YanshiWebm = YanshiWebm;
