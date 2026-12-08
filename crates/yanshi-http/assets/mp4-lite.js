
class Writer {
  constructor() {
    this.bytes = [];
  }

  u8(value) {
    this.bytes.push(value & 0xff);
  }

  u16(value) {
    this.u8(value >> 8);
    this.u8(value);
  }

  u24(value) {
    this.u8(value >> 16);
    this.u8(value >> 8);
    this.u8(value);
  }

  u32(value) {
    this.u8(Math.floor(value / 0x1000000));
    this.u8(value >> 16);
    this.u8(value >> 8);
    this.u8(value);
  }

  u64(value) {
    this.u32(Math.floor(value / 0x100000000));
    this.u32(value >>> 0);
  }

  raw(bytes) {
    for (const b of bytes) this.bytes.push(b & 0xff);
  }

  fourcc(text) {
    for (let i = 0; i < 4; i++) this.u8(text.charCodeAt(i));
  }

  zeros(count) {
    for (let i = 0; i < count; i++) this.u8(0);
  }

  get length() {
    return this.bytes.length;
  }

  slice(from, to) {
    return this.bytes.slice(from, to === undefined ? this.bytes.length : to);
  }

}

function box(writer, type, fill) {
  const inner = new Writer();
  fill(inner);
  writer.u32(inner.length + 8);
  writer.fourcc(type);
  writer.raw(inner.slice(0));
}

function fullBox(writer, type, version, flags, fill) {
  box(writer, type, (w) => {
    w.u8(version);
    w.u24(flags);
    fill(w);
  });
}

class YanshiMp4 {
  constructor(options) {
    const opts = options || {};
    this.width = opts.width || 0;
    this.height = opts.height || 0;
    this.timescale = opts.timescale || 90000;
    this.description = opts.description ? new Uint8Array(opts.description) : null;
    this.samples = [];
    this.totalTicks = 0;
  }

  addSample(bytes, durationTicks, isKey) {
    const data = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    const duration = Math.max(1, Math.round(durationTicks));
    this.samples.push({ data, duration, key: Boolean(isKey) });
    this.totalTicks += duration;
    return this;
  }

  finish() {
    const probe = this.#build(0);
    const ftypEnd = probe.ftypEnd;
    const moovEnd = probe.moovEnd;
    const mdatBase = moovEnd + 8;
    void ftypEnd;
    return this.#build(mdatBase).bytes;
  }

  #build(mdatBase) {
    const w = new Writer();
    box(w, "ftyp", (b) => {
      b.fourcc("isom");
      b.u32(512);
      b.fourcc("isom");
      b.fourcc("iso2");
      b.fourcc("avc1");
      b.fourcc("mp41");
    });
    const ftypEnd = w.length;
    const offsets = [];
    let at = mdatBase;
    for (const sample of this.samples) {
      offsets.push(at);
      at += sample.data.length;
    }
    box(w, "moov", (moov) => {
      this.#mvhd(moov);
      box(moov, "trak", (trak) => {
        this.#tkhd(trak);
        box(trak, "mdia", (mdia) => {
          this.#mdhd(mdia);
          fullBox(mdia, "hdlr", 0, 0, (h) => {
            h.u32(0);
            h.fourcc("vide");
            h.zeros(12);
            h.raw([0]); // 名字以 NUL 结尾 ⇒ 空名字
          });
          box(mdia, "minf", (minf) => {
            fullBox(minf, "vmhd", 0, 1, (v) => {
              v.u16(0);
              v.u16(0);
              v.u16(0);
              v.u16(0);
            });
            box(minf, "dinf", (dinf) => {
              fullBox(dinf, "dref", 0, 0, (d) => {
                d.u32(1);
                fullBox(d, "url ", 0, 1, () => {});
              });
            });
            box(minf, "stbl", (stbl) => {
              this.#stsd(stbl);
              this.#stts(stbl);
              this.#stsc(stbl);
              this.#stsz(stbl);
              this.#stco(stbl, offsets);
              this.#stss(stbl);
            });
          });
        });
      });
    });
    const moovEnd = w.length;
    const sampleBytes = this.samples.reduce((sum, s) => sum + s.data.length, 0);
    w.u32(sampleBytes + 8);
    w.fourcc("mdat");
    for (const sample of this.samples) w.raw(sample.data);
    return { bytes: new Uint8Array(w.bytes), ftypEnd, moovEnd };
  }

  #mvhd(w) {
    fullBox(w, "mvhd", 0, 0, (b) => {
      b.u32(0); // creation
      b.u32(0); // modification
      b.u32(this.timescale);
      b.u32(this.totalTicks);
      b.u32(0x00010000); // rate 1.0
      b.u16(0x0100); // volume 1.0
      b.u16(0);
      b.zeros(8);
      b.u32(0x00010000);
      b.u32(0);
      b.u32(0);
      b.u32(0);
      b.u32(0x00010000);
      b.u32(0);
      b.u32(0);
      b.u32(0);
      b.u32(0x40000000);
      b.zeros(24);
      b.u32(2); // next track id
    });
  }

  #tkhd(w) {
    fullBox(w, "tkhd", 0, 3, (b) => {
      b.u32(0);
      b.u32(0);
      b.u32(1);
      b.u32(0);
      b.u32(this.totalTicks);
      b.zeros(8);
      b.u16(0); // layer
      b.u16(0); // alternate group
      b.u16(0); // volume（视频为 0）
      b.u16(0);
      b.u32(0x00010000);
      b.u32(0);
      b.u32(0);
      b.u32(0);
      b.u32(0x00010000);
      b.u32(0);
      b.u32(0);
      b.u32(0);
      b.u32(0x40000000);
      b.u32(this.width * 65536);
      b.u32(this.height * 65536);
    });
  }

  #mdhd(w) {
    fullBox(w, "mdhd", 0, 0, (b) => {
      b.u32(0);
      b.u32(0);
      b.u32(this.timescale);
      b.u32(this.totalTicks);
      b.u16(0x55c4); // 语言 und
      b.u16(0);
    });
  }

  #stsd(w) {
    fullBox(w, "stsd", 0, 0, (b) => {
      b.u32(1);
      box(b, "avc1", (v) => {
        v.zeros(6);
        v.u16(1); // data reference index
        v.zeros(16);
        v.u16(this.width);
        v.u16(this.height);
        v.u32(0x00480000); // 72 dpi
        v.u32(0x00480000);
        v.u32(0);
        v.u16(1); // frame count
        v.zeros(32);
        v.u16(0x0018); // depth
        v.u16(0xffff); // 预定义 = -1
        if (this.description && this.description.length) {
          box(v, "avcC", (c) => c.raw(this.description));
        }
      });
    });
  }

  #stts(w) {
    const runs = [];
    for (const s of this.samples) {
      const last = runs[runs.length - 1];
      if (last && last.duration === s.duration) last.count += 1;
      else runs.push({ duration: s.duration, count: 1 });
    }
    fullBox(w, "stts", 0, 0, (b) => {
      b.u32(runs.length);
      for (const run of runs) {
        b.u32(run.count);
        b.u32(run.duration);
      }
    });
  }

  #stsc(w) {
    fullBox(w, "stsc", 0, 0, (b) => {
      b.u32(1);
      b.u32(1);
      b.u32(1);
      b.u32(1);
    });
  }

  #stsz(w) {
    fullBox(w, "stsz", 0, 0, (b) => {
      b.u32(0); // 每样本大小不同 ⇒ 逐条列
      b.u32(this.samples.length);
      for (const s of this.samples) b.u32(s.data.length);
    });
  }

  #stco(w, offsets) {
    fullBox(w, "stco", 0, 0, (b) => {
      b.u32(offsets.length);
      for (const off of offsets) b.u32(off);
    });
  }

  #stss(w) {
    const keys = [];
    this.samples.forEach((s, i) => {
      if (s.key) keys.push(i + 1);
    });
    if (!keys.length) return;
    fullBox(w, "stss", 0, 0, (b) => {
      b.u32(keys.length);
      for (const k of keys) b.u32(k);
    });
  }
}

globalThis.YanshiMp4 = YanshiMp4;
