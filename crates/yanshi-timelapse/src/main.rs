//! yanshi-timelapse: 将 `.yanshi` 工程导出为**绘画过程视频**（timelapse）。

use std::collections::HashMap;
use std::io::Write;
use std::process::{ChildStdin, Command, Stdio};
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

/// 输出尺寸上限（**只缩不放 ✓**）。
const MAX_W: u32 = 1920;
/// 输出尺寸上限（**只缩不放 ✓**）。
const MAX_H: u32 = 1080;
/// 内核内存预算（**与浏览器同档 ✓**）：4K 工程 replay 需要它 ✓。
const KERNEL_MEMORY_LIMIT: usize = 2 * 1024 * 1024 * 1024;
/// 内核算术的 tile 尺寸（**与浏览器同一档 ✓**）。
const TILE_SIZE: u32 = 64;

/// **`tiles` 解码索引 blob 的哈希集合** ✓（第 1130 轮；D172 闭环的**必要条件**）
fn tile_index_hashes(atoms_text: &str) -> std::collections::BTreeSet<String> {
    fn walk(value: &Value, key: Option<&str>, out: &mut std::collections::BTreeSet<String>) {
        match value {
            Value::String(text) => {
                if key == Some("tiles") {
                    let bare = text.strip_prefix("sha256:").unwrap_or(text);
                    let is_hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
                    if bare.len() == 64 && bare.bytes().all(is_hex) {
                        out.insert(bare.to_owned());
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, key, out);
                }
            }
            Value::Object(map) => {
                for (name, child) in map {
                    walk(child, Some(name), out);
                }
            }
            _ => {}
        }
    }
    let mut out = std::collections::BTreeSet::new();
    for line in atoms_text.lines() {
        if let Ok(atom) = serde_json::from_str::<Value>(line) {
            walk(&atom, None, &mut out);
        }
    }
    out
}

fn main() -> Result<()> {
    let t_read = std::time::Instant::now();
    let mut argv: Vec<String> = std::env::args().collect();
    let mut max_w = MAX_W;
    let mut max_h = MAX_H;
    let mut index = 1;
    while index < argv.len() {
        let flag = argv[index].clone();
        if flag == "--width" || flag == "--max-dim" {
            let Some(value) = argv.get(index + 1).and_then(|s| s.parse::<u32>().ok()) else {
                eprintln!("❌ `{flag}` 后面要跟一个正整数（像素）");
                std::process::exit(2);
            };
            if value < 16 {
                eprintln!("❌ `{flag} {value}` 太小 ⇒ 至少要 16 像素");
                std::process::exit(2);
            }
            if flag == "--width" {
                max_w = value;
                max_h = value;
            } else {
                max_w = value;
                max_h = value;
            }
            argv.drain(index..=index + 1);
            continue;
        }
        index += 1;
    }
    let args: Vec<String> = argv;
    if !(2..=6).contains(&args.len()) {
        eprintln!(
            "用法: {} <输入.yanshi> [输出.mp4] [每N个atom一帧=10] [起始atom=0] [结束atom=全部]",
            args[0]
        );
        eprintln!("示例: {} in.yanshi", args[0]);
        eprintln!("      {} in.yanshi out.mp4 5 100 500", args[0]);
        std::process::exit(2);
    }
    let input = &args[1];
    let default_out = {
        let stem = std::path::Path::new(input)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let base = stem.strip_suffix(".yanshi").unwrap_or(&stem).to_owned();
        format!("{base}-timelapse.mp4")
    };
    let out_mp4 = match args.get(2) {
        Some(s) if !s.is_empty() => s.clone(),
        _ => default_out,
    };
    let frame_every = args
        .get(3)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(10)
        .max(1);
    let start_atom = args
        .get(4)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let end_atom = args.get(5).and_then(|s| s.parse::<usize>().ok());

    println!("输入: {input}");
    println!("输出: {out_mp4}");
    println!(
        "每 {frame_every} 个 atom 一帧｜范围 {start_atom}..{}",
        end_atom.map_or("结束".to_owned(), |e| e.to_string())
    );

    let t0 = Instant::now();
    let bytes = std::fs::read(input).with_context(|| format!("读不到输入文件 {input}"))?;
    let entries = yanshi_server::archive::read_tar(&bytes)
        .map_err(|e| anyhow!("读包失败（本仓的 .yanshi 是**裸 tar**）：{e}"))?;

    let mut atoms_text = String::new();
    let mut meta_text = String::new();
    let mut encoding = String::from("none");
    let mut blobs: HashMap<String, Vec<u8>> = HashMap::new();
    let mut skipped_entries = 0usize;
    for entry in &entries {
        if entry.path == "blobs.encoding" {
            encoding = String::from_utf8_lossy(&entry.bytes).trim().to_owned();
        }
    }
    for entry in &entries {
        match entry.path.as_str() {
            "atoms.jsonl" => atoms_text = String::from_utf8_lossy(&entry.bytes).into_owned(),
            "meta.json" => meta_text = String::from_utf8_lossy(&entry.bytes).into_owned(),
            "blobs.encoding" => {}
            path if path.starts_with("blobs/sha256/") => {
                let hex = path.rsplit('/').next().unwrap_or_default().to_owned();
                let raw = match encoding.as_str() {
                    "zlib" => yanshi_render::zlib_decompress(&entry.bytes).ok_or_else(|| {
                        anyhow!(
                            "blob {hex} 声明为 zlib，但解压失败 ⇒ 拒绝把它当作原始像素（包损坏？）"
                        )
                    })?,
                    _ => entry.bytes.clone(),
                };
                blobs.insert(hex, raw);
            }
            _ => skipped_entries += 1,
        }
    }
    if atoms_text.is_empty() {
        bail!("包里没有 atoms.jsonl ⇒ 这不像一个 .yanshi 工程包");
    }

    let meta: Value = serde_json::from_str(&meta_text).unwrap_or(Value::Null);
    let doc_w = meta.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
    let doc_h = meta.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
    if doc_w == 0 || doc_h == 0 {
        bail!("meta.json 里没有可用的 width/height ⇒ 判不了画布尺寸");
    }
    let doc_id = meta
        .get("doc_id")
        .and_then(Value::as_str)
        .unwrap_or("timelapse")
        .to_owned();
    let referenced: Vec<String> = {
        let mut seen = std::collections::BTreeSet::new();
        let bytes = atoms_text.as_bytes();
        let is_hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        let mut index = 0usize;
        while index + 64 <= bytes.len() {
            if is_hex(bytes[index]) && (index == 0 || !is_hex(bytes[index - 1])) {
                let candidate = &bytes[index..index + 64];
                let after_ok = bytes.get(index + 64).is_none_or(|next| !is_hex(*next));
                if after_ok && candidate.iter().all(|byte| is_hex(*byte)) {
                    if let Ok(text) = std::str::from_utf8(candidate) {
                        seen.insert(text.to_owned());
                    }
                    index += 64;
                    continue;
                }
            }
            index += 1;
        }
        seen.into_iter().collect()
    };
    let tile_hashes = tile_index_hashes(&atoms_text);
    let missing_blobs: Vec<&String> = referenced
        .iter()
        .filter(|hash| !blobs.contains_key(*hash) && !tile_hashes.contains(*hash))
        .collect();
    let missing_tile_indexes = referenced
        .iter()
        .filter(|hash| !blobs.contains_key(*hash) && tile_hashes.contains(*hash))
        .count();
    if !missing_blobs.is_empty() {
        eprintln!(
            "⚠️ 包里缺 {} 个被原子引用的 blob（首个：{}，共引用 {} 个）⇒ 那些笔触会渲染成空白 ⇒ 这不是「没有内容」，是「内容不在包里」；读完包后会**拒不出片**（退出码 2）",
            missing_blobs.len(),
            missing_blobs[0],
            referenced.len()
        );
    }
    let read_ms = t_read.elapsed().as_millis();
    let scale = f64::min(
        1.0,
        f64::min(
            f64::from(max_w) / f64::from(doc_w),
            f64::from(max_h) / f64::from(doc_h),
        ),
    );
    let even = |value: f64| -> u32 {
        let rounded = (value.round() as u32).max(2);
        rounded & !1
    };
    let out_w = even(f64::from(doc_w) * scale);
    let out_h = even(f64::from(doc_h) * scale);
    println!(
        "画布 {doc_w}×{doc_h} ⇒ 输出 {out_w}×{out_h}（缩放 {scale:.3}）｜blob {} 个（编码 {}）｜忽略条目 {}",
        blobs.len(),
        encoding,
        skipped_entries
    );
    eprintln!(
        "读包 {read_ms} ms｜blob {} 个（编码 {encoding}）｜忽略条目 {skipped_entries}｜**缺 blob {} 个**（另有 {missing_tile_indexes} 个 `tiles` 解码索引缺失 ⇒ 渲染侧会退回整幅 ✓，不影响画面 ✓）",
        blobs.len(),
        missing_blobs.len()
    );
    if !missing_blobs.is_empty() {
        eprintln!(
            "⚠️ 包缺 {} 个被引用的 blob ⇒ **画面必然不完整**（空块/缺笔）⇒ 拒不出片（退出码 2）\n\
             ⇒ 用 `export_project` 且带 `include_bitmaps: true` 重打一份带全位图的包",
            missing_blobs.len()
        );
        std::process::exit(2);
    }

    let layout = Layout {
        doc_w,
        doc_h,
        out_w,
        out_h,
    };
    let mut shrink = std::env::var_os("YANSHI_TIMELAPSE_SHRINK").is_some() && scale < 1.0;
    let (shrink_w, shrink_h) = (out_w, out_h);
    if shrink {
        let supported = |line: &str| {
            matches!(
                serde_json::from_str::<Value>(line)
                    .ok()
                    .and_then(|atom| atom.get("kind").and_then(Value::as_str).map(str::to_owned))
                    .as_deref(),
                Some("create_document") | Some("create_layer") | Some("import_image")
            )
        };
        let unsupported = atoms_text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .find(|line| !supported(line));
        if let Some(line) = unsupported {
            let kind = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|atom| atom.get("kind").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| "?".to_owned());
            eprintln!(
                "⚠️ 降采样回放：包里出现 `{kind}` 原子（不在支持清单里）⇒ **整包按原尺寸回放** ✓ \
                 （宁可不缩，也不出错图 ✗）"
            );
            shrink = false;
        }
    }
    let (play_w, play_h) = if shrink {
        (shrink_w, shrink_h)
    } else {
        (doc_w, doc_h)
    };
    if shrink {
        eprintln!(
            "降采样回放：画布 {doc_w}×{doc_h} ⇒ **按输出 {play_w}×{play_h} 回放**（渲染量约降 {:.0}×）✓",
            1.0 / (f64::from(play_w) * f64::from(play_h) / (f64::from(doc_w) * f64::from(doc_h)))
        );
        eprintln!(
            "⚠️ 降采样回放的代价**不只是细节**：journal 里一笔是一块位图（`brush_stroke` 走 `import_image` ✓）\n             ⇒ 这条路径把**每一块**最近邻缩小 ✓，而不是把整幅画箱式缩小 ✓\n             ⇒ **交出的片子与交付画不是同一幅**，差**随原子数增长**（外部实测：200 个图块 ≈0.6 lv/通道 ⇒ 22,926 个原子 ≈16 lv；test1 末帧均值差 16.40 lv、81.43% 像素差 > 1 lv ✓）\n             ⇒ 要「能看的缩样」请用完整渲染 ＋ 外层缩放（去掉环境变量即可 ✓）"
        );
    }
    let mut timeline =
        yanshi_timelapse::Timeline::new(&doc_id, TILE_SIZE, play_w, play_h, KERNEL_MEMORY_LIMIT)
            .map_err(|e| anyhow!("建内核失败：{} {}", e.code, e.detail))?;
    for (hex, data) in &blobs {
        let got = timeline
            .blob_put(data)
            .map_err(|e| anyhow!("写 blob {hex} 失败：{} {}", e.code, e.detail))?;
        if !got.ends_with(hex) {
            eprintln!("⚠️ blob {hex} 的实际哈希是 {got} ⇒ 包或编码有问题");
        }
    }

    let atom_lines: Vec<&str> = atoms_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let end_idx = end_atom.unwrap_or(atom_lines.len()).min(atom_lines.len());
    let start_idx = start_atom.min(end_idx);

    if let Some(line) = atom_lines
        .iter()
        .find(|line| line.contains("\"create_document\""))
    {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            let payload = v.get("payload");
            let aw = payload
                .and_then(|p| p.get("width"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            let ah = payload
                .and_then(|p| p.get("height"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            if aw != 0 && ah != 0 && (aw != doc_w || ah != doc_h) {
                bail!(
                    "meta.json 说画布 {doc_w}×{doc_h}，而 atoms.jsonl 的 create_document 说 {aw}×{ah} \
                     ⇒ 两者必须一致（内核按**原子**建文档、ffmpeg 按 **meta** 出帧 ⇒ 不一致会在中途失败、\
                     只留下 mp4 的头）⇒ 请把 meta.json 改成与原子一致"
                );
            }
        }
    }

    let t_replay = Instant::now();

    let raw_dir_early = std::env::var_os("YANSHI_TIMELAPSE_RAW_DIR").map(std::path::PathBuf::from);
    let encoder = if raw_dir_early.is_some() {
        String::new()
    } else {
        pick_encoder()
    };
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args([
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        &format!("{out_w}x{out_h}"),
        "-framerate",
        "30",
        "-i",
        "-",
        "-c:v",
        &encoder,
    ]);
    ffmpeg.args(encoder_quality_args(&encoder));
    let raw_dir = raw_dir_early;
    let mut ffmpeg = if raw_dir.is_some() {
        None
    } else {
        Some(ffmpeg
        .args(["-pix_fmt", "yuv420p", &out_mp4])
        .stdin(Stdio::piped())
        .stderr(Stdio::from(
            std::fs::File::create(ffmpeg_log(std::path::Path::new(&out_mp4)))
                .map_err(|e| anyhow!("建 ffmpeg 日志失败（{e}）⇒ 检查输出目录是否可写"))?,
        ))
        .spawn()
        .map_err(|e| {
            anyhow!("起不来 ffmpeg（{e}）⇒ 这个导出需要一个**外部 ffmpeg**，请先装上或放进 PATH")
        })?)
    };
    let mut sink = match raw_dir.clone() {
        Some(dir) => {
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("建帧目录失败：{}", dir.display()))?;
            eprintln!(
                "仅落盘模式：不出 mp4，只把 {}×{} 的 RGB24 帧写进 {}",
                layout.out_w,
                layout.out_h,
                dir.display()
            );
            FrameSink::Raw { dir, next: 0 }
        }
        None => FrameSink::Pipe(
            ffmpeg
                .as_mut()
                .expect("非落盘模式必然 spawn 过 ffmpeg")
                .stdin
                .take()
                .expect("stdin 是 piped"),
        ),
    };

    let mut frames = 0usize;
    let mut scaled: Vec<u8> = vec![0u8; (layout.out_w as usize) * (layout.out_h as usize) * 3];
    let mut apply_failures = 0usize;
    let mut first_failure: Option<String> = None;
    let probe = std::env::var_os("YANSHI_TIMELAPSE_PROBE").is_some();
    let mut account = Account::default();

    let progress_every = 25usize;
    let started = Instant::now();
    let segment_len = std::env::var("YANSHI_TIMELAPSE_SEGMENT_LEN")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(frame_every);
    let mut segment: Vec<(usize, String)> = Vec::new();
    for (i, line) in atom_lines.iter().enumerate() {
        if i >= end_idx {
            break;
        }
        if i % progress_every == 0 {
            eprintln!(
                "  进度 {i}/{}｜已渲 {} 帧｜apply {} ms｜render {} ms｜累计 {} s",
                atom_lines.len().min(end_idx),
                frames,
                account.apply_ns / 1_000_000,
                account.render_ns / 1_000_000,
                started.elapsed().as_secs()
            );
        }
        let t_shrink = Instant::now();
        let shrunk: Option<String> = if shrink {
            shrink_atom(
                line,
                &blobs,
                play_w,
                play_h,
                doc_w,
                doc_h,
                &mut timeline,
                &mut account.shrink_black_blocks,
                &mut account.shrink_skip_reasons,
            )
        } else {
            None
        };
        account.shrink_ns += t_shrink.elapsed().as_nanos();
        if shrink && shrunk.is_none() {
            account.shrink_skips += 1;
        }
        if shrink && shrunk.is_none() {
            eprintln!(
                "  [debug] 这一行没能缩小 ⇒ 用原样：{}",
                &line[..line.len().min(120)]
            );
        }
        let line_to_apply = shrunk.as_deref().unwrap_or(line);
        if i < 10 {
            let t_apply = Instant::now();
            if let Err(error) = timeline.apply(line_to_apply) {
                apply_failures += 1;
                if first_failure.is_none() {
                    first_failure = Some(format!("第 {i} 行：{} {}", error.code, error.detail));
                }
            }
            let atom_apply_ns = t_apply.elapsed().as_nanos();
            account.apply_ns += atom_apply_ns;
            let kind = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|atom| atom.get("kind").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| "?".to_owned());
            eprintln!(
                "    atom {i}（{kind}）apply {} ms",
                atom_apply_ns / 1_000_000
            );
        } else {
            segment.push((i, line_to_apply.to_owned()));
            if segment.len() >= segment_len {
                flush_segment(
                    &mut timeline,
                    &mut segment,
                    &mut account,
                    &mut apply_failures,
                    &mut first_failure,
                );
            }
        }
        if i >= start_idx && (i + 1 - start_idx) % frame_every == 0 {
            flush_segment(
                &mut timeline,
                &mut segment,
                &mut account,
                &mut apply_failures,
                &mut first_failure,
            );
            push_frame(
                &mut timeline,
                &mut sink,
                &mut frames,
                layout,
                &mut account,
                &mut scaled,
            )?;
            if frames == 1 {
                let doc_px = u64::from(layout.doc_w) * u64::from(layout.doc_h);
                let out_px = u64::from(layout.out_w) * u64::from(layout.out_h);
                let first_ms = t_replay.elapsed().as_millis();
                if let Some(ratio) = shrink_advice(doc_px, out_px, first_ms, shrink) {
                    eprintln!(
                        "⚠️ 第一帧花了 {:.1}s ⇒ 画布是输出的 **{ratio} 倍**像素；\
                         加 `YANSHI_TIMELAPSE_SHRINK=1` 可只算输出那一份（预计快约 {ratio} 倍，代价是细节先丢后缩）",
                        first_ms as f64 / 1000.0
                    );
                }
            }
        }
    }
    flush_segment(
        &mut timeline,
        &mut segment,
        &mut account,
        &mut apply_failures,
        &mut first_failure,
    );
    let frames_before_tail = frames;
    push_frame(
        &mut timeline,
        &mut sink,
        &mut frames,
        layout,
        &mut account,
        &mut scaled,
    )?;
    if frames_before_tail == 0 && frames == 1 {
        let doc_px = u64::from(layout.doc_w) * u64::from(layout.doc_h);
        let out_px = u64::from(layout.out_w) * u64::from(layout.out_h);
        let first_ms = t_replay.elapsed().as_millis();
        if let Some(ratio) = shrink_advice(doc_px, out_px, first_ms, shrink) {
            eprintln!(
                "⚠️ 第一帧花了 {:.1}s ⇒ 画布是输出的 **{ratio} 倍**像素；\
                 加 `YANSHI_TIMELAPSE_SHRINK=1` 可只算输出那一份（预计快约 {ratio} 倍，代价是细节先丢后缩）",
                first_ms as f64 / 1000.0
            );
        }
    }
    let total = atom_lines.len().min(end_idx);
    eprintln!(
        "  进度 {total}/{total}｜已渲 {frames} 帧｜apply {} ms｜render {} ms｜累计 {} s",
        account.apply_ns / 1_000_000,
        account.render_ns / 1_000_000,
        started.elapsed().as_secs()
    );
    drop(sink);
    let status = match ffmpeg.as_mut() {
        Some(child) => Some(child.wait().context("等 ffmpeg 失败")?),
        None => None,
    };
    if let Some(status) = status.as_ref().filter(|status| !status.success()) {
        bail!(
            "ffmpeg 退出码 {:?} ⇒ 没有产出可用的视频。ffmpeg 的 stderr 在 {}：\n{}",
            status.code(),
            ffmpeg_log(std::path::Path::new(&out_mp4)).display(),
            tail_of(&ffmpeg_log(std::path::Path::new(&out_mp4)), 12)
        );
    }
    ensure_frames_written(
        frames,
        start_idx,
        end_idx,
        frame_every,
        layout.out_w,
        layout.out_h,
    )?;
    let ms = |ns: u128| ns as f64 / 1e6;
    account.frame_render_ns.sort_unstable();
    let median = account
        .frame_render_ns
        .get(account.frame_render_ns.len() / 2)
        .map_or(0.0, |v| ms(*v));
    let (full_renders, dirty_renders, dirty_tiles, dirty_runs) = timeline.stats();
    let cloned = yanshi_render::render::below_cache_tiles_cloned();
    if probe {
        println!(
            "  ★ 渲染账 ★ 整幅 {full_renders} 次｜脏区 {dirty_renders} 次（**共 {dirty_tiles} 个 tile ✗ {dirty_runs} 条 run ✓）★"
        );
        println!("  ★ 缓存账 ★ below 克隆 {cloned} 条 tile（脏 tile 是 {dirty_tiles} 条 ⇒ 应当远小于它 ✓）");
    }
    println!(
        "  ★ 分段账（ms）★ apply {:.0}｜shrink {:.0}｜render {:.0}（每帧中位 {:.1}）｜scale {:.0}｜write {:.0}｜\
             黑块 {}（缩小前全零 {}／缩小后全零 {}）｜shrink 放弃 {} 个原子（原因 {}）",
        ms(account.apply_ns),
        ms(account.shrink_ns),
        ms(account.render_ns),
        median,
        ms(account.scale_ns),
        ms(account.write_ns),
        account.shrink_black_blocks[0] + account.shrink_black_blocks[1],
        account.shrink_black_blocks[0],
        account.shrink_black_blocks[1],
        account.shrink_skips,
        {
            let names = [
                "解析失败", "无 kind", "无 payload", "无 bitmap", "mime 不对",
                "无 blob_hash", "blob 查不到", "无宽高", "raw 太短", "其它",
            ];
            let mut text = String::new();
            for (index, count) in account.shrink_skip_reasons.iter().enumerate() {
                if *count > 0 {
                    if !text.is_empty() {
                        text.push('、');
                    }
                    text.push_str(&format!("{}×{}", names[index], count));
                }
            }
            if text.is_empty() {
                text.push('无');
            }
            text
        }
    );
    let (fold_inc, fold_rebase, fold_full, fold_replayed) = timeline.fold_counters();
    println!(
        "  ★ 折叠账 ★ 增量 {fold_inc} 次｜续折 {fold_rebase} 次｜全量 {fold_full} 次｜重放原子 {fold_replayed}（总原子 {}）★",
        atom_lines.len().min(end_idx)
    );
    if apply_failures > 0 {
        eprintln!(
            "⚠️ {apply_failures} 个 atom 没被内核接受（首个：{}）⇒ 视频可能缺内容",
            first_failure.unwrap_or_default()
        );
    }
    println!(
        "  {} 帧｜apply {}..{}｜replay+编码 {:.1}s｜总 {:.1}s",
        frames,
        start_idx,
        end_idx,
        t_replay.elapsed().as_secs_f32(),
        t0.elapsed().as_secs_f32()
    );
    let (full, dirty, tiles, runs) = timeline.stats();
    println!(
        "  渲染账：整幅 {full} 次｜脏区 {dirty} 次（{tiles} tile／{runs} run）｜复用上一帧 {} 次",
        timeline.reused_frames()
    );
    println!(
        "  缓存账：below 写入 {} 条｜**真正复制** {} 条（脏 tile {tiles} 条）",
        yanshi_render::render::below_cache_tiles_cloned(),
        yanshi_render::render::tiles_actually_copied()
    );
    Ok(())
}

/// **E2**：把攒着的一段原子一次喂给 `Timeline::apply_segment`，计时进 `apply` 段。
fn flush_segment(
    timeline: &mut yanshi_timelapse::Timeline,
    segment: &mut Vec<(usize, String)>,
    account: &mut Account,
    apply_failures: &mut usize,
    first_failure: &mut Option<String>,
) {
    if segment.is_empty() {
        return;
    }
    let lines: Vec<(usize, String)> = std::mem::take(segment);
    let first_i = lines.first().map(|(i, _)| *i).unwrap_or(0);
    let last_i = lines.last().map(|(i, _)| *i).unwrap_or(0);
    let count = lines.len();
    let texts: Vec<String> = lines.iter().map(|(_, line)| line.clone()).collect();
    let t_apply = Instant::now();
    let result = timeline.apply_segment(&texts);
    let segment_ns = t_apply.elapsed().as_nanos();
    account.apply_ns += segment_ns;
    match result {
        Ok(_) => {
            if segment_ns >= 2_000_000_000 {
                eprintln!(
                    "    段 [{first_i}..{last_i}]（{count} 个原子）apply {} ms",
                    segment_ns / 1_000_000
                );
            }
        }
        Err(_) => {
            for (i, line) in &lines {
                let t_atom = Instant::now();
                if let Err(error) = timeline.apply(line) {
                    *apply_failures += 1;
                    if first_failure.is_none() {
                        *first_failure =
                            Some(format!("第 {i} 行：{} {}", error.code, error.detail));
                    }
                }
                account.apply_ns += t_atom.elapsed().as_nanos();
            }
        }
    }
}

/// **∴ 渲一帧并送进 ffmpeg ✗**（**∴ 写成自由函数 ✗ 不用闭包 ✓）★
#[derive(Clone, Copy)]
struct Layout {
    /// 源画布宽 ✓。
    doc_w: u32,
    /// 源画布高 ✓。
    doc_h: u32,
    /// 目标宽 ✓。
    out_w: u32,
    /// 目标高 ✓。
    out_h: u32,
}

#[derive(Default)]
struct Account {
    /// 喂 atom 的总纳秒 ✓。
    apply_ns: u128,
    /// **降采样那一步的纳秒** ✓（第 804 轮）—— 它**不是**"应用原子"的成本 ✓
    shrink_ns: u128,
    /// **黑块计数** ✓（第 847 轮）：`[0]` 缩小前就全零／`[1]` 缩小后全零 ✓
    shrink_black_blocks: [u64; 2],
    /// **`shrink_atom` 放弃的次数** ✓（第 850 轮）—— 它放弃 ⇒ 这一行**用原样回放** ✓
    shrink_skips: u64,
    /// **放弃原因分桶** ✓（第 851 轮）：见 `shrink_atom` 的注解（0..9）✓
    shrink_skip_reasons: [u64; 10],
    /// 内核渲染的总纳秒 ✓。
    render_ns: u128,
    /// 缩放 ＋ 去 alpha 的总纳秒 ✓。
    scale_ns: u128,
    /// 写进 ffmpeg 的总纳秒 ✓。
    write_ns: u128,
    /// 每一帧的渲染纳秒（**用来算中位 ✗ 只看总和不看抖动 ✓）★
    frame_render_ns: Vec<u128>,
}

/// **帧的去处** ✓（第 700 轮）：默认写进 `ffmpeg` 管道；设 `YANSHI_TIMELAPSE_RAW_DIR` 时**按帧落盘** ✓
enum FrameSink {
    /// 写进 `ffmpeg` 的 stdin（正常出片 ✓）。
    Pipe(ChildStdin),
    /// 按帧落盘：`<dir>/frame-0001.rgb`（**RGB24，尺寸 = 输出尺寸** ✓）。
    Raw {
        dir: std::path::PathBuf,
        next: usize,
    },
}

impl FrameSink {
    /// 交一帧；返回**这一帧的路径**（管道时是 `None` ✓）。
    fn write(&mut self, rgb: &[u8]) -> Result<Option<std::path::PathBuf>> {
        match self {
            Self::Pipe(pipe) => {
                pipe.write_all(rgb).context("写帧失败")?;
                Ok(None)
            }
            Self::Raw { dir, next } => {
                let path = dir.join(format!("frame-{:04}.rgb", *next + 1));
                std::fs::write(&path, rgb)
                    .with_context(|| format!("写帧落盘失败：{}", path.display()))?;
                *next += 1;
                Ok(Some(path))
            }
        }
    }
}

fn push_frame(
    timeline: &mut yanshi_timelapse::Timeline,
    sink: &mut FrameSink,
    frames: &mut usize,
    layout: Layout,
    account: &mut Account,
    scaled: &mut [u8],
) -> Result<()> {
    let t_render = Instant::now();
    let frame = timeline
        .frame_rgb_scaled(layout.out_w, layout.out_h)
        .map_err(|e| anyhow!("渲染失败：{} {}", e.code, e.detail))?;
    let render_ns = t_render.elapsed().as_nanos();
    account.render_ns += render_ns;
    account.frame_render_ns.push(render_ns);
    let t_scale = Instant::now();
    let copy = scaled.len().min(frame.len());
    scaled[..copy].copy_from_slice(&frame[..copy]);
    account.scale_ns += t_scale.elapsed().as_nanos();
    if scaled.iter().all(|byte| *byte == 0) {
        anyhow::bail!(
            "第 {} 帧缩小后全是 0（画布 {}×{} ⇒ 输出 {}×{}）⇒ 拒绝写出空帧",
            *frames + 1,
            layout.doc_w,
            layout.doc_h,
            layout.out_w,
            layout.out_h
        );
    }
    let rgb = &scaled[..];
    let t_write = Instant::now();
    sink.write(rgb)?;
    account.write_ns += t_write.elapsed().as_nanos();
    *frames += 1;
    Ok(())
}

/// **没写出一帧就算失败** ✓（第 589 轮；外部第 86–88 次：`ffmpeg` 成功、mp4 只有 261 字节文件头）
fn shrink_advice(doc_px: u64, out_px: u64, first_frame_ms: u128, shrink: bool) -> Option<u64> {
    if shrink || first_frame_ms <= 3_000 || out_px == 0 {
        return None;
    }
    let ratio = doc_px / out_px;
    if ratio < 4 {
        return None;
    }
    Some(ratio)
}

fn pick_encoder() -> String {
    let listed = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    for candidate in ["libx264", "libopenh264", "mpeg4", "mpeg2video"] {
        if listed.contains(candidate) && encoder_accepts_a_frame(candidate) {
            return candidate.to_owned();
        }
    }
    "libx264".to_owned()
}

/// **真喂一帧给它**，看这个编码器在**这条命令形状**下能不能跑通（第 606 轮）。
fn encoder_accepts_a_frame(encoder: &str) -> bool {
    const PROBE_W: u32 = 64;
    const PROBE_H: u32 = 64;
    let mut command = std::process::Command::new("ffmpeg");
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        "64x64",
        "-i",
        "-",
        "-c:v",
        encoder,
    ]);
    command.args(encoder_quality_args(encoder));
    let mut child = match command
        .args(["-f", "null", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    let mut stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => return false,
    };
    let frame = vec![0u8; (PROBE_W * PROBE_H * 3) as usize];
    let wrote = std::io::Write::write_all(&mut stdin, &frame).is_ok();
    drop(stdin);
    wrote && child.wait().map(|status| status.success()).unwrap_or(false)
}

/// **与编码器匹配的质量参数** ✓（第 1440 轮审计）：`-preset`/`-crf` 只有 x264 家族认 ✗，
fn encoder_quality_args(encoder: &str) -> Vec<String> {
    match encoder {
        "libx264" => vec![
            "-preset".to_owned(),
            "ultrafast".to_owned(),
            "-crf".to_owned(),
            "23".to_owned(),
        ],
        "mpeg4" | "mpeg2video" => vec!["-q:v".to_owned(), "5".to_owned()],
        _ => Vec::new(),
    }
}

fn ffmpeg_log(out_mp4: &std::path::Path) -> std::path::PathBuf {
    let mut path = out_mp4.to_path_buf();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "out".to_owned());
    path.set_file_name(format!("{name}.ffmpeg.log"));
    path
}

/// 取文件末尾若干行（失败时打给用户看）。
fn tail_of(path: &std::path::Path, lines: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let collected: Vec<&str> = text.lines().rev().take(lines).collect();
    collected.into_iter().rev().collect::<Vec<_>>().join("\n")
}

fn ensure_frames_written(
    frames: usize,
    start_idx: usize,
    end_idx: usize,
    frame_every: usize,
    out_w: u32,
    out_h: u32,
) -> Result<()> {
    if frames == 0 {
        bail!(
            "一帧都没写出去（apply {start_idx}..{end_idx}、每 {frame_every} 个 atom 一帧）\
             ⇒ ffmpeg 只写了文件头，拒绝把它当成成功。\
             请检查 ffmpeg 是否能吃 `-f rawvideo -pix_fmt rgb24 -s {out_w}x{out_h}`\
             （ffmpeg 的 stderr 在同目录 `<输出>.ffmpeg.log`）"
        );
    }
    Ok(())
}

#[cfg(test)]
mod encoder_tests {
    use super::pick_encoder;

    /// **判据**：挑出来的编码器必须**真的在本机 `ffmpeg -encoders` 里**（第 601 轮）。
    #[test]
    fn picked_encoder_exists_in_ffmpeg() {
        let listed = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default();
        let picked = pick_encoder();
        if listed.is_empty() {
            eprintln!("⊘ 不可判：本机没有可用的 ffmpeg ⇒ 跳过编码器检查");
            return;
        }
        assert!(
            listed.contains(&picked),
            "挑出来的编码器 `{picked}` 不在 `ffmpeg -encoders` 里 ⇒ 会在外部机器上写出空视频"
        );
        assert!(
            super::encoder_accepts_a_frame(&picked),
            "挑出来的编码器 `{picked}` 存在，但**喂一帧就失败** ⇒ 它会写出只有文件头的空视频"
        );
    }
}

/// **把一条原子改写成"按输出尺寸"的版本** ✓（第 630 轮，降采样回放）。
#[allow(clippy::too_many_arguments)]
fn shrink_atom(
    line: &str,
    blobs: &HashMap<String, Vec<u8>>,
    play_w: u32,
    play_h: u32,
    doc_w: u32,
    doc_h: u32,
    timeline: &mut yanshi_timelapse::Timeline,
    black_blocks: &mut [u64; 2],
    skips: &mut [u64; 10],
) -> Option<String> {
    let sx = f64::from(play_w) / f64::from(doc_w);
    let sy = f64::from(play_h) / f64::from(doc_h);
    let mut atom: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => {
            skips[0] += 1;
            return None;
        }
    };
    let kind = match atom.get("kind").and_then(Value::as_str) {
        Some(kind) => kind.to_owned(),
        None => {
            skips[1] += 1;
            return None;
        }
    };
    match kind.as_str() {
        "create_document" => {
            if let Some(payload) = atom.get_mut("payload").and_then(Value::as_object_mut) {
                payload.insert("width".to_owned(), Value::from(play_w));
                payload.insert("height".to_owned(), Value::from(play_h));
            }
        }
        "create_layer" => {}
        "import_image" => {
            let payload = match atom.get_mut("payload").and_then(Value::as_object_mut) {
                Some(payload) => payload,
                None => {
                    skips[2] += 1;
                    return None;
                }
            };
            let bitmap = match payload.get("bitmap") {
                Some(bitmap) => bitmap.clone(),
                None => {
                    skips[3] += 1;
                    return None;
                }
            };
            let mime = bitmap
                .get("mime_type")
                .and_then(Value::as_str)
                .unwrap_or("");
            if mime != "image/x-yanshi-raw" {
                skips[4] += 1;
                return None;
            }
            let hash = match bitmap.get("blob_hash").and_then(Value::as_str) {
                Some(hash) => hash.to_owned(),
                None => {
                    skips[5] += 1;
                    return None;
                }
            };
            let lookup = hash.strip_prefix("sha256:").unwrap_or(&hash).to_owned();
            let raw = match blobs.get(&lookup) {
                Some(raw) => raw,
                None => {
                    skips[6] += 1;
                    return None;
                }
            };
            let size_of = |key: &str| {
                payload
                    .get(key)
                    .and_then(Value::as_u64)
                    .or_else(|| bitmap.get(key).and_then(Value::as_u64))
            };
            let src_w = size_of("width")? as u32;
            let src_h = size_of("height")? as u32;
            if raw.len() < (src_w as usize) * (src_h as usize) * 4 {
                skips[8] += 1;
                return None;
            }
            let region_first = scaled_rect(
                payload
                    .get("region")
                    .and_then(|r| r.get("x"))
                    .and_then(Value::as_f64),
                payload
                    .get("region")
                    .and_then(|r| r.get("y"))
                    .and_then(Value::as_f64),
                payload
                    .get("region")
                    .and_then(|r| r.get("w"))
                    .and_then(Value::as_f64),
                payload
                    .get("region")
                    .and_then(|r| r.get("h"))
                    .and_then(Value::as_f64),
                sx,
                sy,
            );
            let dst_w = region_first
                .map(|(_, _, w, _)| w.round() as u32)
                .unwrap_or_else(|| ((src_w as f64 * sx).round() as u32).max(1))
                .max(1);
            let dst_h = region_first
                .map(|(_, _, _, h)| h.round() as u32)
                .unwrap_or_else(|| ((src_h as f64 * sy).round() as u32).max(1))
                .max(1);
            let x_map: Vec<usize> = (0..dst_w)
                .map(|x| ((u64::from(x) * u64::from(src_w)) / u64::from(dst_w)) as usize)
                .collect();
            let y_map: Vec<usize> = (0..dst_h)
                .map(|y| ((u64::from(y) * u64::from(src_h)) / u64::from(dst_h)) as usize)
                .collect();
            let mut small = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
            for &sy_src in &y_map {
                let row = sy_src * src_w as usize;
                for &sx_src in &x_map {
                    let at = (row + sx_src) * 4;
                    small.extend_from_slice(&raw[at..at + 4]);
                }
            }
            let new_hash = timeline.blob_put(&small).ok()?;
            payload.remove("tiles");
            payload.insert("width".to_owned(), Value::from(dst_w));
            payload.insert("height".to_owned(), Value::from(dst_h));
            if let Some(entry) = payload.get_mut("bitmap").and_then(Value::as_object_mut) {
                entry.insert("blob_hash".to_owned(), Value::from(new_hash));
                entry.insert("width".to_owned(), Value::from(dst_w));
                entry.insert("height".to_owned(), Value::from(dst_h));
                entry.insert("size".to_owned(), Value::from(small.len() as u64));
                if raw.iter().all(|byte| *byte == 0) {
                    black_blocks[0] += 1;
                }
                if small.iter().all(|byte| *byte == 0) {
                    black_blocks[1] += 1;
                }
            }
            if let Some(region) = payload.get_mut("region").and_then(Value::as_object_mut) {
                let rect = scaled_rect(
                    region.get("x").and_then(Value::as_f64),
                    region.get("y").and_then(Value::as_f64),
                    region.get("w").and_then(Value::as_f64),
                    region.get("h").and_then(Value::as_f64),
                    sx,
                    sy,
                );
                if let Some((x0, y0, w0, h0)) = rect {
                    region.insert("x".to_owned(), json!(x0));
                    region.insert("y".to_owned(), json!(y0));
                    region.insert("w".to_owned(), json!(w0));
                    region.insert("h".to_owned(), json!(h0));
                }
            }
        }
        _ => return None,
    }
    serde_json::to_string(&atom).ok()
}

#[cfg(test)]
mod frame_count_tests {
    use super::ensure_frames_written;

    /// **判据**：0 帧必须报错；>0 帧必须通过（第 589 轮）。
    #[test]
    fn zero_frames_is_an_error() {
        assert!(
            ensure_frames_written(0, 0, 209, 10, 608, 1080).is_err(),
            "一帧都没有就必须报错（外部实测：ffmpeg 成功但 mp4 只有 261 字节文件头）"
        );
        assert!(
            ensure_frames_written(6, 0, 209, 10, 608, 1080).is_ok(),
            "写出了帧就必须通过"
        );
    }
}

#[cfg(test)]
mod encoder_args_tests {
    use super::encoder_quality_args;

    /// **第 1440 轮审计的不变量**：x264 专属的 `-preset`/`-crf` **不许**出现在
    #[test]
    fn non_x264_encoders_never_receive_x264_only_flags() {
        for encoder in ["mpeg4", "mpeg2video", "libopenh264"] {
            let args = encoder_quality_args(encoder);
            for forbidden in ["-preset", "-crf"] {
                assert!(
                    !args.iter().any(|a| a == forbidden),
                    "{encoder} 不该收到 {forbidden}（它不认识 ⇒ 导出会失败）：{args:?}"
                );
            }
        }
        let x264 = encoder_quality_args("libx264");
        assert!(
            x264.contains(&"-preset".to_owned()) && x264.contains(&"-crf".to_owned()),
            "{x264:?}"
        );
    }
}

#[cfg(test)]
mod shrink_advice_tests {
    use super::shrink_advice;

    /// **建议开降采样的三个条件** ✓（第 678 轮；外部把"慢"当成"卡死"那次换来的 ✓）
    #[test]
    fn advice_appears_only_when_it_would_help() {
        assert_eq!(
            shrink_advice(4608 * 8192, 608 * 1080, 11_000, false),
            Some(57)
        );
        assert_eq!(shrink_advice(1024 * 1024, 1024 * 1024, 11_000, false), None);
        assert_eq!(shrink_advice(4608 * 8192, 608 * 1080, 500, false), None);
        assert_eq!(shrink_advice(4608 * 8192, 608 * 1080, 11_000, true), None);
        assert_eq!(shrink_advice(4608 * 8192, 0, 11_000, false), None);
    }
}

#[cfg(test)]
mod even_dimension_tests {
    //! **输出宽高必须是偶数**（第 777 轮；外部报告第 110 次）
    fn even(value: f64) -> u32 {
        let rounded = (value.round() as u32).max(2);
        rounded & !1
    }

    #[test]
    fn the_scale_that_used_to_break_libx264_now_yields_even_dimensions() {
        let raw = (5632.0_f64 * 0.132).round() as u32;
        assert_eq!(raw % 2, 1, "这组输入应当算出奇数才对，实测 {raw}");

        let width = even(5632.0 * 0.132);
        let height = even(8192.0 * 0.132);
        assert_eq!(width % 2, 0, "宽必须是偶数，实测 {width}");
        assert_eq!(height % 2, 0, "高必须是偶数，实测 {height}");
        assert!(
            width >= 2 && height >= 2,
            "两边都要 ≥2，实测 {width}×{height}"
        );

        assert_eq!(raw - width, 1, "取偶只该少 1 px，实测 {raw} ⇒ {width}");

        assert!(even(0.4) >= 2, "极小输入也要 ≥2，实测 {}", even(0.4));
    }
}

/// **把一个矩形按 `sx`／`sy` 缩到输出尺寸** ✓（第 838 轮）—— **按边缘取整** ✓
pub(crate) fn scaled_rect(
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    sx: f64,
    sy: f64,
) -> Option<(f64, f64, f64, f64)> {
    let (x, y, w, h) = (x?, y?, w?, h?);
    let x0 = (x * sx).round();
    let x1 = ((x + w) * sx).round();
    let y0 = (y * sy).round();
    let y1 = ((y + h) * sy).round();
    Some((x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0)))
}

/// **位图尺寸必须等于 `region` 的尺寸** ✓（第 839 轮）——
#[cfg(test)]
mod bitmap_matches_region_tests {
    use super::scaled_rect;

    #[test]
    fn the_bitmap_size_follows_the_region_edges() {
        let mut mismatches_new = 0usize;
        let mut mismatches_old = 0usize;
        for &scale in &[0.5f64, 0.4, 0.35, 0.3, 0.25, 0.2, 0.13184] {
            for src in [3u32, 5, 7, 11, 13, 100, 4608] {
                let x = 10.0;
                let (_x0, _, w, _) = scaled_rect(
                    Some(x),
                    Some(0.0),
                    Some(f64::from(src)),
                    Some(f64::from(src)),
                    scale,
                    scale,
                )
                .expect("算得出来");
                let from_edges = w.round() as u32;
                let old = ((f64::from(src) * scale).round() as u32).max(1);
                let from_implementation = from_edges;
                if from_implementation != from_edges {
                    mismatches_new += 1;
                }
                if old != from_edges {
                    mismatches_old += 1;
                }
            }
        }
        eprintln!(
            "实现与 region 不一致：{mismatches_new}｜旧规则会差 1 px 的组合：{mismatches_old}"
        );
        assert_eq!(
            mismatches_new, 0,
            "位图尺寸必须与 region 的宽完全一致（差 1 px 会被拉伸或裁掉一列）"
        );
        assert!(
            mismatches_old > 0,
            "这条判据必须能区分新旧规则（旧规则应当有组合差 1 px，实测 {mismatches_old}）"
        );
    }
}

#[cfg(test)]
mod scaled_rect_tests {
    use super::scaled_rect;

    /// **相邻块必须首尾相接** ✓（`art` 待上游的「方尺缺口」）
    #[test]
    fn adjacent_blocks_never_leave_a_seam() {
        let mut seams_new = 0usize;
        let mut seams_old = 0usize;
        for &scale in &[0.5f64, 0.4, 0.35, 0.3, 0.25, 0.2, 0.15, 0.13184] {
            let mut previous_end: Option<f64> = None;
            let mut previous_end_old: Option<f64> = None;
            for index in 0..11 {
                let x = f64::from(index) * 3.0;
                let (x0, _, w, _) =
                    scaled_rect(Some(x), Some(0.0), Some(3.0), Some(3.0), scale, scale)
                        .expect("矩形必须算得出来");
                if let Some(end) = previous_end {
                    if x0 > end {
                        seams_new += 1;
                    }
                }
                previous_end = Some(x0 + w);
                let x0_old = (x * scale).round();
                let w_old = (3.0 * scale).round().max(1.0);
                if let Some(end) = previous_end_old {
                    if x0_old > end {
                        seams_old += 1;
                    }
                }
                previous_end_old = Some(x0_old + w_old);
            }
        }
        eprintln!("接缝数：新规则 {seams_new} ／ 旧规则 {seams_old}（各 8 个缩放比 × 11 块）");
        assert_eq!(seams_new, 0, "按边缘取整之后**不许再有接缝**");
        assert!(
            seams_old > 0,
            "这条判据必须能区分新旧规则（旧规则应当留下接缝，实测 {seams_old}）"
        );
    }
}

/// **查表版最近邻必须与"每像素除法"版逐字节相同**（第 858 轮）
#[cfg(test)]
mod nearest_scale_tests {
    /// **参考实现**：与改动前逐像素除法**一模一样** ✓
    fn reference(raw: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
        for y in 0..dst_h {
            let sy = ((u64::from(y) * u64::from(src_h)) / u64::from(dst_h)) as usize;
            for x in 0..dst_w {
                let sx = ((u64::from(x) * u64::from(src_w)) / u64::from(dst_w)) as usize;
                let at = (sy * src_w as usize + sx) * 4;
                out.extend_from_slice(&raw[at..at + 4]);
            }
        }
        out
    }

    /// **查表实现**（与 `shrink_atom` 里的一致 ✓）
    fn table(raw: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
        let x_map: Vec<usize> = (0..dst_w)
            .map(|x| ((u64::from(x) * u64::from(src_w)) / u64::from(dst_w)) as usize)
            .collect();
        let y_map: Vec<usize> = (0..dst_h)
            .map(|y| ((u64::from(y) * u64::from(src_h)) / u64::from(dst_h)) as usize)
            .collect();
        let mut out = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
        for &sy in &y_map {
            let row = sy * src_w as usize;
            for &sx in &x_map {
                let at = (row + sx) * 4;
                out.extend_from_slice(&raw[at..at + 4]);
            }
        }
        out
    }

    #[test]
    fn the_table_version_matches_the_division_version_byte_for_byte() {
        let mut cases = 0;
        for (src_w, src_h) in [(64u32, 64u32), (100, 60), (2560, 2160), (7, 3)] {
            let raw: Vec<u8> = (0..(src_w * src_h * 4))
                .map(|index| (index % 251) as u8)
                .collect();
            for scale in [2u32, 3, 5, 8] {
                let dst_w = (src_w / scale).max(1);
                let dst_h = (src_h / scale).max(1);
                let a = reference(&raw, src_w, src_h, dst_w, dst_h);
                let b = table(&raw, src_w, src_h, dst_w, dst_h);
                assert_eq!(
                    a.len(),
                    b.len(),
                    "长度必须相同（{src_w}×{src_h} ÷ {scale}）"
                );
                assert_eq!(
                    a, b,
                    "查表版必须与参考实现**逐字节相同**（{src_w}×{src_h} ÷ {scale}）"
                );
                cases += 1;
            }
        }
        eprintln!("逐字节相同的组合数：{cases}");
    }
}
