//
//
//
// 退出码：0 = 出片且帧数 > 0｜1 = 出片失败／帧数为 0（**产品问题**）｜3 = 前提不成立（没二进制／没 ffmpeg／没 tar）
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const BINARY = "target/release/yanshi-timelapse";
const unjudgeable = (why) => {
  console.error(`⊘ 不可判：${why}（不是产品问题）`);
  process.exit(3);
};
const which = (name) => {
  try {
    return execFileSync("sh", ["-c", `command -v ${name}`], { encoding: "utf8" }).trim();
  } catch {
    return "";
  }
};

if (!existsSync(BINARY)) unjudgeable(`没有 ${BINARY}（先 cargo build --release -p yanshi-timelapse）`);
const RAW_MODE = !which("ffprobe") || !which("ffmpeg");
if (!which("tar")) unjudgeable("没有 tar");

const root = trackTemp(mkdtempSync(join(tmpdir(), "yanshi-timelapse-check-")));
const meta = { width: 128, height: 96, doc_id: "tl_check", fps: 24 };
const atoms = [
  {
    id: "a0",
    seq: 1,
    kind: "create_document",
    actor: "human:check",
    session: "session:check",
    timestamp: 0,
    schema_version: 1,
    payload: {
      doc_id: "tl_check",
      width: 128,
      height: 96,
      background: { r: 255, g: 255, b: 255, a: 255 },
      color_space: "srgb",
    },
  },
  {
    id: "a1",
    seq: 2,
    kind: "create_layer",
    actor: "human:check",
    session: "session:check",
    timestamp: 0,
    schema_version: 1,
    payload: { layer_id: "L1", name: "L1" },
  },
  ...Array.from({ length: 6 }, (_, index) => ({
    id: `b${index}`,
    seq: 3 + index,
    kind: "create_object",
    actor: "human:check",
    session: "session:check",
    timestamp: 0,
    schema_version: 1,
    payload: {
      object_id: `s${index}`,
      layer_id: "L1",
      type: "shape",
      data: {
        geometry: { kind: "rect", bbox: { x: 8 + index * 16, y: 16, w: 12, h: 12 } },
        color: { r: 10, g: 200, b: 30, a: 255 },
      },
    },
  })),
];

writeFileSync(join(root, "meta.json"), JSON.stringify(meta));
writeFileSync(join(root, "atoms.jsonl"), `${atoms.map((atom) => JSON.stringify(atom)).join("\n")}\n`);
execFileSync("tar", ["-cf", join(root, "probe.yanshi"), "-C", root, "meta.json", "atoms.jsonl"], {
  stdio: "pipe",
});

let run;
const rawDir = join(root, "frames");
const runEnv = { ...process.env };
if (RAW_MODE) runEnv.YANSHI_TIMELAPSE_RAW_DIR = rawDir;
try {
  run = execFileSync("sh", ["-c", `${BINARY} ${join(root, "probe.yanshi")} ${join(root, "out.mp4")} 1 2>&1`], {
    encoding: "utf8",
    timeout: 240_000,
    env: runEnv,
  });
} catch (error) {
  console.error(`✗ 二进制运行失败（退出码非零）⇒ 产品问题：\n${(error.stdout || "").slice(-800)}`);
  process.exit(1);
}

if (RAW_MODE) {
  const { readdirSync, readFileSync } = await import("node:fs");
  const files = existsSync(rawDir)
    ? readdirSync(rawDir).filter((name) => /^frame-\d+\.rgb$/.test(name)).sort()
    : [];
  if (files.length === 0) {
    console.error(`  ✗ 落盘模式下一帧都没写出来 ⇒ 产品问题（or 空包）\n${(run || "").slice(-600)}`);
    process.exit(1);
  }
  const last = readFileSync(join(rawDir, files[files.length - 1]));
  const colours = new Set();
  for (let at = 0; at + 2 < last.length; at += 3) {
    colours.add(`${last[at]},${last[at + 1]},${last[at + 2]}`);
    if (colours.size > 8) break;
  }
  if (colours.size <= 1) {
    console.error(`  ✗ 末帧只有 ${colours.size} 种颜色 ⇒ 画面是空的（帧数 ${files.length} 骗人）`);
    process.exit(1);
  }
  console.log(`  ✓ 落盘模式：${files.length} 帧、末帧 ${colours.size}+ 种颜色（不需要 ffmpeg／ffprobe）`);
  console.log("  ✓ yanshi-timelapse 真的产出了有内容的帧");
  process.exit(0);
}

const probeOutput = (() => {
  try {
    return execFileSync("ffprobe", ["-v", "error", "-show_entries", "stream=nb_frames", "-of", "csv", join(root, "out.mp4")], {
      encoding: "utf8",
      timeout: 60_000,
    });
  } catch (error) {
    console.error(`✗ ffprobe 读不出流 ⇒ 产出了坏文件：${(error.stderr || "").slice(-400)}\n${(run || "").slice(-400)}`);
    process.exit(1);
  }
})();

const frames = probeOutput
  .split("\n")
  .map((line) => line.trim().split(","))
  .filter((parts) => parts.length >= 2 && parts[0] === "stream")
  .map((parts) => Number(parts[1]))
  .filter((value) => Number.isFinite(value));

if (frames.length === 0) {
  console.error(`✗ ffprobe 没给出 nb_frames ⇒ 判不了帧数：\n${probeOutput.trim()}`);
  process.exit(1);
}
const total = Math.max(...frames);
if (total <= 0) {
  console.error(`✗ mp4 里 nb_frames=${total} ⇒ 出的是空片（外部第 86 次就是 261 字节全是头）\n${(run || "").slice(-400)}`);
  process.exit(1);
}
let raw;
try {
  raw = execFileSync(
    "ffmpeg",
    ["-v", "error", "-i", join(root, "out.mp4"), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
    { timeout: 120_000, maxBuffer: 256 * 1024 * 1024 },
  );
} catch (error) {
  console.error(`✗ 解不出帧：${(error.stderr || "").toString().slice(-400)}`);
  process.exit(1);
}
const frameSize = meta.width * meta.height * 3;
const decoded = Math.floor(raw.length / frameSize);
let painted = 0;
for (let index = 0; index < decoded; index += 1) {
  const slice = raw.subarray(index * frameSize, (index + 1) * frameSize);
  if ([...slice].some((byte) => byte !== 255)) painted += 1;
}
if (painted === 0) {
  console.error(`✗ 解出 ${decoded} 帧，但没有一帧有内容（全背景色）⇒ 视频是空的：帧数对而画面空白`);
  process.exit(1);
}
let green = 0;
let reddish = 0;
let blues = 0;
for (let index = 0; index < decoded; index += 1) {
  const slice = raw.subarray(index * frameSize, (index + 1) * frameSize);
  for (let at = 0; at + 2 < slice.length; at += 3) {
    const [r, g, b] = [slice[at], slice[at + 1], slice[at + 2]];
    if (r === 255 && g === 255 && b === 255) continue;
    if (g > r && g > b) green += 1;
    else if (r > g && r > b) reddish += 1;
    else if (b > g && b > r) blues += 1;
  }
}
if (!(green > reddish && green > blues)) {
  console.error(
    `✗ 画的是绿色 {10,200,30}，但像素里不是绿占优（绿 ${green}｜红占优 ${reddish}｜蓝占优 ${blues}）⇒ 颜色不对`,
  );
  process.exit(1);
}
if (!String(run).includes("进度 ")) {
  console.error(`✗ stderr 里没有进度行 ⇒ 被 timeout 杀掉时无法判断卡在哪一段\n${String(run).slice(-400)}`);
  process.exit(1);
}


if (!String(run).includes("读包 ")) {
  console.error(`✗ stderr 里没有读包耗时 ⇒ 无法区分"读包慢"与"渲染慢"\n${String(run).slice(-400)}`);
  process.exit(1);
}
if (!/atom 0（/.test(String(run))) {
  console.error(`✗ stderr 里没有逐 atom 的 apply 耗时 ⇒ 卡住时无法把范围缩到某个 atom\n${String(run).slice(-400)}`);
  process.exit(1);
}


if (!String(run).includes("渲染账")) {
  console.error(`✗ 没有渲染账 ⇒ 无法判断省了多少整幅渲染\n${String(run).slice(-400)}`);
  process.exit(1);
}
console.log(
  `✓ timelapse 出片：${total} 帧，其中 ${painted}/${decoded} 帧有内容，且颜色对（绿占优像素 ${green} 个，` +
    `红占优 ${reddish}／蓝占优 ${blues}）（最小工程包 128×96、7 条原子）`,
);
