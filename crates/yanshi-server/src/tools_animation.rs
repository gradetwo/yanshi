//! **通用 2D 动画与水墨视频 MCP 工具链**（接入 `yanshi-animation`）。
//!
//! 暴露 7 个服务端 MCP 工具：
//! - `create_animation`：创建/初始化动画工程（支持空白、内置预设 `tadpoles`/`product_ad`/`cartoon` 或导入完整 JSON）
//! - `add_animation_track`：添加/更新动画轨道（支持元素组 `group`、静态矢量、赛璐璐逐帧、矢量形变、2D 骨骼、真物理水墨，以及直接抓取当前文档画布/图层 `from_layer_id` / `from_canvas`）
//! - `set_animation_keyframe`：设置任意元素、元素组或 2D 虚拟摄影机的关键帧与缓动曲线
//! - `add_animation_ink_stroke`：向水墨物理轨道追加渐进落笔与湿墨晕染笔触
//! - `get_animation_state`：查看当前文档动画工程结构、轨道树、标记与完整 JSON
//! - `render_animation_frame`：渲染单帧预览（支持洋葱皮、缩放代理、路径沙箱落盘或 base64 内嵌）
//! - `export_animation_video`：导出完整动画视频（MP4 / WebM Alpha / ProRes 4444 / GIF / APNG / PNG 序列，走 `guarded_output_path` 沙箱）

use super::*;

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

use yanshi_animation::{
    audit_project_visual_collisions, build_pv_camera, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav, FoleyCue, FoleyKind, GaugeKind, MeshWarp, PartMesh, PerspectiveQuad, PvCameraPreset, ShotClip, ShotSequence, SlotAsset,
    SlotCue,
    audit_project_diagnostics, encode_base64, export_animation, export_animation_with_audio, AudioClip, GoboPattern, presets, shot_recipes, AnimTrack,
    AnimationEngine, AnimationProject,
    BlendMode, Camera2D, CastShadow, DropShadow, Easing, ExtrapolationMode, ExportFormat, ExportOptions, ExposureMode,
    GradientKind, GradientStop, InkStrokeClip, LayerEffects, LightSweep, LoopMode, MotionPath,
    OnionSkinConfig, Oscillate2D, WindWarp, OuterGlow, PaperLockMode, ParticleKind, PostProcess, PostProcessKeyframe, Reflection,
    RevealKind, RevealMask, RimLight, TextAlign, TextStaggerMode, Track, TrackColorAdjust, TrackKind, Transform2D,
    TransitionClip, TransitionKind,
};

const MAX_ANIMATION_PROJECTS: usize = 16;

struct CachedEngineEntry {
    revision: u64,
    engine: AnimationEngine,
}

struct AnimationProjectStore {
    projects: HashMap<String, AnimationProject>,
    revisions: HashMap<String, u64>,
    engines: HashMap<String, CachedEngineEntry>,
    order: VecDeque<String>,
}

static ANIMATION_STORE: OnceLock<Mutex<AnimationProjectStore>> = OnceLock::new();

/// 缓存每个动画工程最近一次同步的文档 `(target_doc_id, auto_bleed_px, doc_seq, anim_revision, synced_count)`，
/// 画布无新落笔时 `sync_doc_layers=true` 走 O(1) 命中跳过重复栅格化与 PNG 编码。
static SYNC_SEQ_CACHE: OnceLock<Mutex<HashMap<String, (String, u32, u64, u64, usize)>>> = OnceLock::new();

fn sync_seq_cache() -> &'static Mutex<HashMap<String, (String, u32, u64, u64, usize)>> {
    SYNC_SEQ_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn animation_store() -> &'static Mutex<AnimationProjectStore> {
    ANIMATION_STORE.get_or_init(|| {
        Mutex::new(AnimationProjectStore {
            projects: HashMap::new(),
            revisions: HashMap::new(),
            engines: HashMap::new(),
            order: VecDeque::new(),
        })
    })
}

thread_local! {
    /// 当前工具调用所在工作区的动画落盘位置：`(目录, 是否可写)`。
    /// 由各动画工具入口在 `animation_doc_key` 中刷新，同一调用内按 doc_id 引用的其他镜头共用该位置。
    static ANIMATION_STORE_DIR: std::cell::RefCell<Option<(std::path::PathBuf, bool)>> =
        const { std::cell::RefCell::new(None) };
}

fn animation_doc_key(ctx: &ToolContext<'_>, args: &Map<String, Value>) -> String {
    let location = ctx
        .workspace
        .root_path()
        .map(|root| (root.join("animations"), !ctx.workspace.is_read_only()));
    ANIMATION_STORE_DIR.with(|slot| *slot.borrow_mut() = location);
    args.get("doc_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if ctx.doc_id.is_empty() {
                "default".to_owned()
            } else {
                ctx.doc_id.clone()
            }
        })
}

/// 动画工程落盘路径：`YANSHI_ANIM_DIR` 优先，其次 `<root>/animations`，内存工作区退回系统临时目录。
fn animation_persist_path(key: &str) -> std::path::PathBuf {
    let base = std::env::var("YANSHI_ANIM_DIR")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| ANIMATION_STORE_DIR.with(|slot| slot.borrow().as_ref().map(|(dir, _)| dir.clone())))
        .unwrap_or_else(|| std::env::temp_dir().join("yanshi_animations"));
    let safe: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    base.join(format!("{safe}.anim.json"))
}

fn persist_project_to_disk(key: &str, project: &AnimationProject) {
    if ANIMATION_STORE_DIR.with(|slot| slot.borrow().as_ref().is_some_and(|(_, writable)| !writable)) {
        return;
    }
    let path = animation_persist_path(key);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = project.to_json_pretty() {
        let _ = std::fs::write(path, json);
    }
}

fn store_put_project(key: String, project: AnimationProject) {
    persist_project_to_disk(&key, &project);
    let mut guard = animation_store().lock().unwrap_or_else(|e| e.into_inner());
    guard.order.retain(|k| k != &key);
    while guard.projects.len() >= MAX_ANIMATION_PROJECTS {
        if let Some(oldest) = guard.order.pop_front() {
            guard.projects.remove(&oldest);
            guard.revisions.remove(&oldest);
            guard.engines.remove(&oldest);
        } else {
            guard.projects.clear();
            guard.revisions.clear();
            guard.engines.clear();
            break;
        }
    }
    guard.order.push_back(key.clone());
    let next_rev = guard.revisions.get(&key).copied().unwrap_or(0).wrapping_add(1);
    guard.revisions.insert(key.clone(), next_rev);
    guard.engines.remove(&key);
    guard.projects.insert(key, project);
}

fn store_get_project(key: &str) -> Option<AnimationProject> {
    let mut guard = animation_store().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(proj) = guard.projects.get(key).cloned() {
        guard.order.retain(|k| k != key);
        guard.order.push_back(key.to_owned());
        return Some(proj);
    }
    let path = animation_persist_path(key);
    let txt = std::fs::read_to_string(path).ok()?;
    let proj = AnimationProject::from_json_str(&txt).ok()?;
    guard.order.retain(|k| k != key);
    guard.order.push_back(key.to_owned());
    guard.revisions.entry(key.to_owned()).or_insert(1);
    guard.projects.insert(key.to_owned(), proj.clone());
    Some(proj)
}

fn store_with_project_mut<R>(
    key: &str,
    f: impl FnOnce(&mut AnimationProject) -> Result<R>,
) -> Result<R> {
    let mut guard = animation_store().lock().unwrap_or_else(|e| e.into_inner());
    if !guard.projects.contains_key(key) {
        let path = animation_persist_path(key);
        if let Ok(txt) = std::fs::read_to_string(path) {
            if let Ok(proj) = AnimationProject::from_json_str(&txt) {
                guard.revisions.entry(key.to_owned()).or_insert(1);
                guard.projects.insert(key.to_owned(), proj);
            }
        }
    }
    let Some(proj) = guard.projects.get_mut(key) else {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("当前文档（{key}）尚未初始化动画工程 ⇒ 请先调用 create_animation")
        ));
    };
    let out = f(proj)?;
    persist_project_to_disk(key, proj);
    let next_rev = guard.revisions.get(key).copied().unwrap_or(0).wrapping_add(1);
    guard.revisions.insert(key.to_owned(), next_rev);
    guard.engines.remove(key);
    guard.order.retain(|k| k != key);
    guard.order.push_back(key.to_owned());
    Ok(out)
}

/// 复用按 `revision` 校验的已烘焙 `AnimationEngine`（避免连续预览/导出重复烘焙宣纸纹理、静态矢量与 `flattened_base`）。
/// 渲染期间释放全局锁，并在完成后仅当工程 revision 未变更时归还缓存。
fn store_with_engine_mut<R>(
    key: &str,
    f: impl FnOnce(&mut AnimationEngine) -> Result<R>,
) -> Result<(R, bool)> {
    let (rev, mut engine, cache_hit) = {
        let mut guard = animation_store().lock().unwrap_or_else(|e| e.into_inner());
        if !guard.projects.contains_key(key) {
            let path = animation_persist_path(key);
            if let Ok(txt) = std::fs::read_to_string(path) {
                if let Ok(proj) = AnimationProject::from_json_str(&txt) {
                    guard.revisions.entry(key.to_owned()).or_insert(1);
                    guard.projects.insert(key.to_owned(), proj);
                }
            }
        }
        let Some(proj) = guard.projects.get(key).cloned() else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("当前文档（{key}）尚未初始化动画工程 ⇒ 请先调用 create_animation")
            ));
        };
        let cur_rev = *guard.revisions.entry(key.to_owned()).or_insert(1);
        guard.order.retain(|k| k != key);
        guard.order.push_back(key.to_owned());
        if let Some(entry) = guard.engines.remove(key) {
            if entry.revision == cur_rev {
                (cur_rev, entry.engine, true)
            } else {
                (cur_rev, AnimationEngine::new(proj), false)
            }
        } else {
            (cur_rev, AnimationEngine::new(proj), false)
        }
    };

    let res = f(&mut engine);

    {
        let mut guard = animation_store().lock().unwrap_or_else(|e| e.into_inner());
        if guard.revisions.get(key).copied() == Some(rev) {
            guard.engines.insert(
                key.to_owned(),
                CachedEngineEntry {
                    revision: rev,
                    engine,
                },
            );
        }
    }

    res.map(|v| (v, cache_hit))
}

/// 灵活帧号解析器：兼容数字帧号（如 `24` / `12.5`）、秒数字符串（如 `"1.5s"`）、百分比字符串（如 `"50%"`）或对象 `{sec}` / `{pct}`。
fn parse_frame_flexible(val: Option<&Value>, fps: u32, total_frames: u32) -> Result<Option<f32>> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    if let Some(n) = v.as_f64() {
        return Ok(Some(n as f32));
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim().to_ascii_lowercase();
        if let Some(pct_s) = trimmed.strip_suffix('%') {
            let pct = pct_s.trim().parse::<f32>().map_err(|_| {
                err_detail!(InvalidArgument, format!("无效百分比时间 `{s}`（示例: \"50%\"）"))
            })?;
            let max_f = total_frames.saturating_sub(1) as f32;
            return Ok(Some((pct / 100.0).clamp(0.0, 1.0) * max_f));
        }
        if let Some(sec_s) = trimmed.strip_suffix("sec").or_else(|| trimmed.strip_suffix('s')) {
            let sec = sec_s.trim().parse::<f32>().map_err(|_| {
                err_detail!(InvalidArgument, format!("无效秒数时间 `{s}`（示例: \"1.5s\"）"))
            })?;
            return Ok(Some((sec * fps.max(1) as f32).max(0.0)));
        }
        if let Ok(n) = trimmed.parse::<f32>() {
            return Ok(Some(n));
        }
        return Err(err_detail!(
            InvalidArgument,
            format!("无法解析时间 `{s}`（支持帧数、\"1.5s\" 或 \"50%\"）")
        ));
    }
    if let Some(obj) = v.as_object() {
        if let Some(sec) = obj.get("sec").or_else(|| obj.get("time_sec")).and_then(Value::as_f64) {
            return Ok(Some((sec as f32 * fps.max(1) as f32).max(0.0)));
        }
        if let Some(pct) = obj.get("pct").and_then(Value::as_f64) {
            let max_f = total_frames.saturating_sub(1) as f32;
            return Ok(Some((pct as f32).clamp(0.0, 1.0) * max_f));
        }
    }
    Err(err_detail!(
        InvalidArgument,
        "时间/帧号参数格式无效（支持数字帧号、\"1.5s\"、\"50%\" 或 {sec}/{pct}）"
    ))
}

/// 灵活坐标解析器：支持绝对像素数字（如 `640`）、数字字符串（`"640"`）或相对画布百分比（如 `"50%"`）。
fn parse_coord_flexible(val: Option<&Value>, axis_len: f32, default: f32) -> f32 {
    let Some(v) = val else {
        return default;
    };
    if let Some(n) = v.as_f64() {
        return n as f32;
    }
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if let Some(pct_s) = t.strip_suffix('%') {
            if let Ok(pct) = pct_s.trim().parse::<f32>() {
                return (pct / 100.0) * axis_len;
            }
        }
        if let Ok(n) = t.parse::<f32>() {
            return n;
        }
    }
    default
}

fn parse_coord_flexible_opt(val: Option<&Value>, axis_len: f32) -> Option<f32> {
    let v = val?;
    if let Some(n) = v.as_f64() {
        return Some(n as f32);
    }
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if let Some(pct_s) = t.strip_suffix('%') {
            if let Ok(pct) = pct_s.trim().parse::<f32>() {
                return Some((pct / 100.0) * axis_len);
            }
        }
        if let Ok(n) = t.parse::<f32>() {
            return Some(n);
        }
    }
    None
}


fn parse_extrapolation(val: Option<&Value>) -> Result<Option<ExtrapolationMode>> {
    let Some(v) = val else {
        return Ok(None);
    };
    let Some(s) = v.as_str() else {
        return Err(err_detail!(InvalidArgument, "extrapolation 必须为字符串（clamp | loop | ping_pong）"));
    };
    match s.trim().to_ascii_lowercase().as_str() {
        "clamp" | "hold" | "none" => Ok(Some(ExtrapolationMode::Clamp)),
        "loop" | "cycle" | "repeat" => Ok(Some(ExtrapolationMode::Loop)),
        "ping_pong" | "pingpong" | "bounce_loop" | "mirror" => Ok(Some(ExtrapolationMode::PingPong)),
        other => Err(err_detail!(
            InvalidArgument,
            format!("未知关键帧外推模式: {other}（支持: clamp | loop | ping_pong）")
        )),
    }
}

fn parse_easing(val: Option<&Value>) -> Result<Easing> {
    let Some(v) = val else {
        return Ok(Easing::Linear);
    };
    if let Some(s) = v.as_str() {
        return match s.trim().to_ascii_lowercase().as_str() {
            "step" => Ok(Easing::Step),
            "linear" => Ok(Easing::Linear),
            "ease_in_quad" | "ease_in" => Ok(Easing::EaseInQuad),
            "ease_out_quad" | "ease_out" => Ok(Easing::EaseOutQuad),
            "ease_in_out_quad" | "ease_in_out" => Ok(Easing::EaseInOutQuad),
            "ease_in_cubic" => Ok(Easing::EaseInCubic),
            "ease_out_cubic" => Ok(Easing::EaseOutCubic),
            "ease_in_out_cubic" => Ok(Easing::EaseInOutCubic),
            "ease_in_sine" | "sine_in" => Ok(Easing::EaseInSine),
            "ease_out_sine" | "sine_out" => Ok(Easing::EaseOutSine),
            "ease_in_out_sine" | "sine_in_out" => Ok(Easing::EaseInOutSine),
            "ease_in_quart" | "quart_in" => Ok(Easing::EaseInQuart),
            "ease_out_quart" | "quart_out" => Ok(Easing::EaseOutQuart),
            "ease_in_out_quart" | "quart_in_out" => Ok(Easing::EaseInOutQuart),
            "ease_in_quint" | "quint_in" => Ok(Easing::EaseInQuint),
            "ease_out_quint" | "quint_out" => Ok(Easing::EaseOutQuint),
            "ease_in_out_quint" | "quint_in_out" => Ok(Easing::EaseInOutQuint),
            "ease_in_circ" | "circ_in" => Ok(Easing::EaseInCirc),
            "ease_out_circ" | "circ_out" => Ok(Easing::EaseOutCirc),
            "ease_in_out_circ" | "circ_in_out" => Ok(Easing::EaseInOutCirc),
            "ease_in_expo" | "expo_in" => Ok(Easing::EaseInExpo),
            "ease_out_expo" | "expo_out" => Ok(Easing::EaseOutExpo),
            "ease_in_out_expo" | "expo_in_out" => Ok(Easing::EaseInOutExpo),
            "apple_ease" => Ok(Easing::CubicBezier {
                x1: 0.16,
                y1: 1.0,
                x2: 0.30,
                y2: 1.0,
            }),
            "ease_in_back" | "back_in" | "anticipation" => Ok(Easing::EaseInBack),
            "ease_out_back" | "back_out" | "overshoot" => Ok(Easing::EaseOutBack),
            "ease_in_out_back" | "back_in_out" => Ok(Easing::EaseInOutBack),
            "ease_out_elastic" | "elastic_out" | "elastic" => Ok(Easing::EaseOutElastic),
            "ease_in_out_bounce" | "bounce_in_out" => Ok(Easing::EaseInOutBounce),
            s if s.starts_with("steps:") => {
                let rest = &s["steps:".len()..];
                let mut parts = rest.split(':');
                let cnt = parts.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(4).max(1);
                let jump_start = parts.next().is_some_and(|v| v == "start" || v == "jump_start");
                Ok(Easing::Steps { count: cnt, jump_start })
            }
            "spring" => Ok(Easing::PerceptualSpring { bounce: 0.25 }),
            "spring_snappy" => Ok(Easing::PerceptualSpring { bounce: 0.15 }),
            "spring_bouncy" => Ok(Easing::PerceptualSpring { bounce: 0.45 }),
            "spring_gentle" | "spring_apple" => Ok(Easing::PerceptualSpring { bounce: 0.0 }),
            "bounce" => Ok(Easing::Bounce),
            other => {
                return Err(err_detail!(
                    InvalidArgument,
                    format!("未知缓动曲线: {other}")
                ))
            }
        };
    }
    if let Some(obj) = v.as_object() {
        let kind_str = obj
            .get("type")
            .or_else(|| obj.get("kind"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase());
        if matches!(kind_str.as_deref(), Some("spring" | "perceptual_spring"))
            && obj.get("stiffness").is_none()
            && obj.get("damping").is_none()
        {
            let bounce = obj
                .get("bounce")
                .and_then(Value::as_f64)
                .unwrap_or(0.25)
                .clamp(0.0, 0.85) as f32;
            return Ok(Easing::PerceptualSpring { bounce });
        }
    }
    serde_json::from_value::<Easing>(v.clone())
        .map_err(|e| err_detail!(InvalidArgument, format!("解析 easing 失败: {e}")))
}

fn parse_paper_lock(s: Option<&str>) -> PaperLockMode {
    match s {
        Some("world_space" | "world") => PaperLockMode::WorldSpace,
        Some("none" | "transparent") => PaperLockMode::None,
        _ => PaperLockMode::ScreenSpace,
    }
}

fn parse_blend_mode(s: Option<&str>) -> BlendMode {
    match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("multiply") => BlendMode::Multiply,
        Some("screen") => BlendMode::Screen,
        Some("add" | "linear_dodge" | "plus") => BlendMode::Add,
        Some("overlay") => BlendMode::Overlay,
        Some("soft_light" | "softlight") => BlendMode::SoftLight,
        Some("darken") => BlendMode::Darken,
        Some("lighten") => BlendMode::Lighten,
        Some("color_dodge" | "colordodge" | "dodge") => BlendMode::ColorDodge,
        Some("color_burn" | "colorburn" | "burn") => BlendMode::ColorBurn,
        Some("hard_light" | "hardlight") => BlendMode::HardLight,
        Some("difference" | "diff") => BlendMode::Difference,
        _ => BlendMode::SrcOver,
    }
}

fn parse_exposure(val: Option<&Value>) -> ExposureMode {
    let Some(v) = val else {
        return ExposureMode::OnOnes;
    };
    if let Some(s) = v.as_str() {
        return match s {
            "on_twos" | "twos" | "2" => ExposureMode::OnTwos,
            "on_threes" | "threes" | "3" => ExposureMode::OnThrees,
            _ => ExposureMode::OnOnes,
        };
    }
    if let Some(n) = v.as_u64() {
        return match n {
            0 | 1 => ExposureMode::OnOnes,
            2 => ExposureMode::OnTwos,
            3 => ExposureMode::OnThrees,
            hold => ExposureMode::Custom {
                hold: hold.min(60) as u32,
            },
        };
    }
    serde_json::from_value::<ExposureMode>(v.clone()).unwrap_or(ExposureMode::OnOnes)
}

fn parse_hex_rgba(s: &str, default_alpha: u8) -> Option<[u8; 4]> {
    let hex = s.trim().strip_prefix('#')?;
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some([r, g, b, default_alpha])
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some([r, g, b, default_alpha])
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some([r, g, b, a])
        }
        _ => None,
    }
}

fn parse_rgba4(val: Option<&Value>, default: [u8; 4]) -> [u8; 4] {
    let Some(v) = val else {
        return default;
    };
    if let Some(s) = v.as_str() {
        return parse_hex_rgba(s, default[3]).unwrap_or(default);
    }
    let Some(arr) = v.as_array() else {
        return default;
    };
    if arr.len() < 3 {
        return default;
    }
    let ch = |idx: usize, fb: u8| -> u8 {
        arr.get(idx)
            .and_then(Value::as_f64)
            .map(|n| n.clamp(0.0, 255.0).round() as u8)
            .unwrap_or(fb)
    };
    [
        ch(0, default[0]),
        ch(1, default[1]),
        ch(2, default[2]),
        ch(3, default[3]),
    ]
}

fn normalize_shape_tag(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "circle" => "circle".to_owned(),
        "ellipse" => "ellipse".to_owned(),
        "rect" | "rectangle" | "roundedrect" | "rounded_rect" | "round_rect" => {
            "rounded_rect".to_owned()
        }
        "brushstroke" | "brush_stroke" | "brush" => "brush_stroke".to_owned(),
        "taperedstroke" | "tapered_stroke" => "tapered_stroke".to_owned(),
        "polygon" => "polygon".to_owned(),
        "polyline" | "line" => "polyline".to_owned(),
        "dashed_polyline" | "dashedpolyline" | "dashed_line" | "dashed" => "dashed_polyline".to_owned(),
        "ring" | "arc" => "ring".to_owned(),
        other => other.to_owned(),
    }
}

fn normalize_shape_value(val: &Value) -> Value {
    let Some(obj) = val.as_object() else {
        return val.clone();
    };
    let mut normalized = if obj.contains_key("shape") {
        let mut m = obj.clone();
        if let Some(tag) = m.get("shape").and_then(Value::as_str) {
            m.insert("shape".to_owned(), Value::String(normalize_shape_tag(tag)));
        }
        m
    } else if let Some(tag) = obj.get("type").and_then(Value::as_str) {
        let mut m = obj.clone();
        m.remove("type");
        m.insert("shape".to_owned(), Value::String(normalize_shape_tag(tag)));
        m
    } else if obj.len() == 1 {
        let (k, inner) = obj.iter().next().unwrap();
        if let Some(inner_obj) = inner.as_object() {
            let mut m = inner_obj.clone();
            m.insert("shape".to_owned(), Value::String(normalize_shape_tag(k)));
            m
        } else {
            obj.clone()
        }
    } else {
        obj.clone()
    };
    for color_key in ["fill", "stroke", "color"] {
        if let Some(cv) = normalized.get(color_key).and_then(Value::as_str) {
            if let Some(rgba) = parse_hex_rgba(cv, 255) {
                normalized.insert(color_key.to_owned(), json!(rgba));
            }
        }
    }
    let shape_tag = normalized
        .get("shape")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if shape_tag == "rounded_rect" {
        if !normalized.contains_key("rx") {
            if let Some(r) = normalized
                .get("radius")
                .or_else(|| normalized.get("corner_radius"))
                .cloned()
            {
                normalized.insert("rx".to_owned(), r);
            }
        }
        if !normalized.contains_key("w") {
            if let Some(w) = normalized.get("width").cloned() {
                normalized.insert("w".to_owned(), w);
            }
        }
        if !normalized.contains_key("h") {
            if let Some(h) = normalized.get("height").cloned() {
                normalized.insert("h".to_owned(), h);
            }
        }
    }
    if matches!(
        shape_tag.as_str(),
        "circle" | "ellipse" | "polygon" | "rounded_rect" | "ring"
    ) && !normalized.contains_key("fill")
    {
        if let Some(c) = normalized.get("color").cloned() {
            normalized.insert("fill".to_owned(), c);
        } else if normalized.contains_key("stroke") {
            normalized.insert("fill".to_owned(), json!([0, 0, 0, 0]));
        }
    }
    if matches!(
        shape_tag.as_str(),
        "capsule" | "polyline" | "dashed_polyline" | "brush_stroke" | "tapered_stroke"
    ) && !normalized.contains_key("color")
    {
        if let Some(s) = normalized.get("stroke").cloned() {
            normalized.insert("color".to_owned(), s);
        } else if let Some(f) = normalized.get("fill").cloned() {
            normalized.insert("color".to_owned(), f);
        }
    }
    if shape_tag == "tapered_stroke" {
        if let Some(pts) = normalized.get("points").and_then(Value::as_array) {
            let has_3d = pts.iter().any(|p| p.as_array().map_or(false, |a| a.len() >= 3));
            if has_3d {
                let mut pts2 = Vec::with_capacity(pts.len());
                let mut widths = Vec::with_capacity(pts.len());
                for p in pts {
                    if let Some(a) = p.as_array() {
                        let x = a.first().and_then(Value::as_f64).unwrap_or(0.0);
                        let y = a.get(1).and_then(Value::as_f64).unwrap_or(0.0);
                        let w = a.get(2).and_then(Value::as_f64).unwrap_or(6.0);
                        pts2.push(json!([x, y]));
                        widths.push(json!(w));
                    }
                }
                normalized.insert("points".to_owned(), Value::Array(pts2));
                if !normalized.contains_key("widths") {
                    normalized.insert("widths".to_owned(), Value::Array(widths));
                }
            }
        }
    }
    if shape_tag == "polyline" || shape_tag == "dashed_polyline" {
        let default_w = normalized
            .get("width_start")
            .or_else(|| normalized.get("start_width"))
            .or_else(|| normalized.get("stroke_width"))
            .or_else(|| normalized.get("width"))
            .and_then(Value::as_f64)
            .unwrap_or(2.0);
        if !normalized.contains_key("width_start") {
            normalized.insert("width_start".to_owned(), json!(default_w));
        }
        if !normalized.contains_key("width_end") {
            let w_end = normalized
                .get("end_width")
                .or_else(|| normalized.get("stroke_width"))
                .or_else(|| normalized.get("width"))
                .and_then(Value::as_f64)
                .unwrap_or(default_w);
            normalized.insert("width_end".to_owned(), json!(w_end));
        }
    }
    Value::Object(normalized)
}

fn parse_shapes_flexible(val: Option<&Value>) -> Result<Vec<yanshi_animation::VectorShape>> {
    let Some(v) = val else {
        return Ok(Vec::new());
    };
    let Some(arr) = v.as_array() else {
        return Err(err_detail!(
            InvalidArgument,
            r##"shapes 必须是图形数组，例如 [{"shape":"rounded_rect","x":100,"y":80,"w":120,"h":80,"radius":16,"fill":"#7EB2A2"}]"##
        ));
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let norm = normalize_shape_value(item);
        let shape: yanshi_animation::VectorShape = serde_json::from_value(norm).map_err(|e| {
            err_detail!(
                InvalidArgument,
                format!(
                    "解析 shapes[{idx}] 失败: {e}（支持 shape: circle|ellipse|rect|rounded_rect|polygon|polyline|ring|arc，或外部标签如 Ellipse/RoundedRect，颜色支持 [r,g,b,a] 或 #RRGGBB）"
                )
            )
        })?;
        out.push(shape);
    }
    Ok(out)
}

fn parse_rgb3(val: Option<&Value>, default: [u8; 3]) -> [u8; 3] {
    let rgba = parse_rgba4(val, [default[0], default[1], default[2], 255]);
    [rgba[0], rgba[1], rgba[2]]
}

fn parse_transform2d(val: Option<&Value>, base: Transform2D, canvas_w: f32, canvas_h: f32) -> Transform2D {
    let Some(obj) = val.and_then(Value::as_object) else {
        return base;
    };
    let f_any = |keys: &[&str], fb: f32| -> f32 {
        for k in keys {
            if let Some(n) = obj.get(*k).and_then(Value::as_f64) {
                return n as f32;
            }
        }
        fb
    };
    let c_any = |keys: &[&str], axis: f32, fb: f32| -> f32 {
        for k in keys {
            if let Some(v) = parse_coord_flexible_opt(obj.get(*k), axis) {
                return v;
            }
        }
        fb
    };
    Transform2D {
        tx: c_any(&["tx", "x"], canvas_w, base.tx),
        ty: c_any(&["ty", "y"], canvas_h, base.ty),
        sx: f_any(&["sx", "scale_x"], base.sx),
        sy: f_any(&["sy", "scale_y"], base.sy),
        rot_deg: f_any(&["rot_deg", "rotation_deg", "rotation"], base.rot_deg),
        skew_x_deg: f_any(&["skew_x_deg", "skew_x"], base.skew_x_deg),
        skew_y_deg: f_any(&["skew_y_deg", "skew_y"], base.skew_y_deg),
        pivot_x: c_any(&["pivot_x"], canvas_w, base.pivot_x),
        pivot_y: c_any(&["pivot_y"], canvas_h, base.pivot_y),
        opacity: f_any(&["opacity"], base.opacity).clamp(0.0, 1.0),
    }
}

fn parse_motion_path(val: Option<&Value>, fps: u32, total_frames: u32) -> Result<Option<MotionPath>> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let Some(obj) = v.as_object() else {
        return Err(err_detail!(InvalidArgument, "motion_path 必须是 JSON 对象"));
    };
    let start_frame_pre = parse_frame_flexible(obj.get("start_frame"), fps, total_frames)?.unwrap_or(0.0);
    let end_frame_pre = parse_frame_flexible(obj.get("end_frame"), fps, total_frames)?
        .unwrap_or(total_frames.saturating_sub(1).max(1) as f32);
    let auto_orient_pre = obj.get("auto_orient").and_then(Value::as_bool).unwrap_or(false);
    if let Some(preset) = obj.get("preset").and_then(Value::as_str) {
        let samples = obj.get("samples").and_then(Value::as_u64).unwrap_or(24) as usize;
        let cx = obj.get("cx").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let cy = obj.get("cy").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let rx = obj.get("rx").and_then(Value::as_f64).unwrap_or(120.0) as f32;
        let ry = obj.get("ry").and_then(Value::as_f64).unwrap_or(rx as f64) as f32;
        let mut mp = match preset.trim().to_ascii_lowercase().as_str() {
            "orbit" | "ellipse" => MotionPath::orbit_ellipse(cx, cy, rx, ry, samples, start_frame_pre, end_frame_pre, auto_orient_pre),
            "figure_eight" | "infinity" | "lissajous" => MotionPath::figure_eight(cx, cy, rx, ry, samples, start_frame_pre, end_frame_pre, auto_orient_pre),
            "arc" => {
                let start_deg = obj.get("start_deg").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let sweep_deg = obj.get("sweep_deg").and_then(Value::as_f64).unwrap_or(180.0) as f32;
                MotionPath::arc(cx, cy, rx, ry, start_deg, sweep_deg, samples, start_frame_pre, end_frame_pre, auto_orient_pre)
            }
            "cubic_bezier" | "bezier" => {
                let pt = |k: &str, def: [f32; 2]| -> [f32; 2] {
                    obj.get(k)
                        .and_then(Value::as_array)
                        .filter(|a| a.len() >= 2)
                        .map(|a| [a[0].as_f64().unwrap_or(def[0] as f64) as f32, a[1].as_f64().unwrap_or(def[1] as f64) as f32])
                        .unwrap_or(def)
                };
                MotionPath::cubic_bezier(
                    pt("p0", [0.0, 0.0]),
                    pt("p1", [60.0, -80.0]),
                    pt("p2", [140.0, -80.0]),
                    pt("p3", [200.0, 0.0]),
                    samples,
                    start_frame_pre,
                    end_frame_pre,
                    auto_orient_pre,
                )
            }
            other => {
                return Err(err_detail!(
                    InvalidArgument,
                    format!("未知 motion_path.preset `{other}`（支持 orbit / figure_eight / arc / cubic_bezier）")
                ));
            }
        };
        if obj.contains_key("easing") {
            mp.easing = parse_easing(obj.get("easing"))?;
        }
        if let Some(off) = obj.get("orient_offset_deg").and_then(Value::as_f64) {
            mp.orient_offset_deg = off as f32;
        }
        if let Some(lp) = obj.get("loop_path").and_then(Value::as_bool) {
            mp.loop_path = lp;
        }
        return Ok(Some(mp));
    }
    let pts_arr = obj.get("points").and_then(Value::as_array).ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "motion_path 需提供 points 二维点数组 [[x,y], ...] 或 preset（orbit/figure_eight/arc/cubic_bezier）"
        )
    })?;
    let mut points = Vec::with_capacity(pts_arr.len());
    for item in pts_arr {
        if let Some(a) = item.as_array() {
            if a.len() >= 2 {
                if let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64()) {
                    points.push([x as f32, y as f32]);
                }
            }
        }
    }
    if points.len() < 2 {
        return Err(err_detail!(
            InvalidArgument,
            "motion_path.points 至少需要 2 个有效点"
        ));
    }
    let start_frame = parse_frame_flexible(obj.get("start_frame"), fps, total_frames)?.unwrap_or(0.0);
    let end_frame = parse_frame_flexible(obj.get("end_frame"), fps, total_frames)?
        .unwrap_or(total_frames.saturating_sub(1).max(1) as f32);
    let easing = parse_easing(obj.get("easing"))?;
    let auto_orient = obj
        .get("auto_orient")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let orient_offset_deg = obj
        .get("orient_offset_deg")
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;
    let loop_path = obj
        .get("loop_path")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(Some(MotionPath {
        points,
        start_frame,
        end_frame,
        easing,
        auto_orient,
        orient_offset_deg,
        loop_path,
    }))
}

fn parse_reveal_mask(val: Option<&Value>, fps: u32, total_frames: u32) -> Result<Option<RevealMask>> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let Some(obj) = v.as_object() else {
        return Err(err_detail!(InvalidArgument, "reveal_mask 必须是 JSON 对象"));
    };
    let kind = match obj
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("wipe_right")
        .to_ascii_lowercase()
        .as_str()
    {
        "wipe_right" => RevealKind::WipeRight,
        "wipe_left" => RevealKind::WipeLeft,
        "wipe_down" => RevealKind::WipeDown,
        "wipe_up" => RevealKind::WipeUp,
        "iris_circle" | "iris" => RevealKind::IrisCircle,
        "scroll_unroll" | "scroll" => RevealKind::ScrollUnroll,
        "clock_wipe" | "clock" | "radial_wipe" => RevealKind::ClockWipe,
        "diagonal_wipe" | "diagonal" => RevealKind::DiagonalWipe,
        "blinds_horizontal" | "blinds" | "venetian" => RevealKind::BlindsHorizontal,
        other => {
            return Err(err_detail!(
                InvalidArgument,
                format!("未知 reveal_mask.kind={other}（支持: wipe_right | wipe_left | wipe_down | wipe_up | iris_circle | scroll_unroll）")
            ));
        }
    };
    let feather_px = obj
        .get("feather_px")
        .and_then(Value::as_f64)
        .unwrap_or(16.0)
        .clamp(1.0, 256.0) as f32;
    let invert = obj.get("invert").and_then(Value::as_bool).unwrap_or(false);
    let initial_progress = obj
        .get("progress")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0) as f32;
    let mut track = AnimTrack::constant(initial_progress);
    if let Some(kfs) = obj.get("keyframes").and_then(Value::as_array) {
        for kf in kfs {
            if let Some(ko) = kf.as_object() {
                if let (Some(fr), Some(val)) = (
                    parse_frame_flexible(ko.get("frame"), fps, total_frames)?,
                    ko.get("value").and_then(Value::as_f64),
                ) {
                    let e = parse_easing(ko.get("easing"))?;
                    track.set_keyframe(fr, val.clamp(0.0, 1.0) as f32, e);
                }
            }
        }
    }
    Ok(Some(RevealMask {
        kind,
        progress: track,
        feather_px,
        invert,
    }))
}

fn parse_layer_effects(val: Option<&Value>, fps: u32, total_frames: u32) -> Result<LayerEffects> {
    let Some(v) = val else {
        return Ok(LayerEffects::default());
    };
    if v.is_null() {
        return Ok(LayerEffects::default());
    }
    let Some(obj) = v.as_object() else {
        return Err(err_detail!(InvalidArgument, "effects 必须是 JSON 对象"));
    };
    let blur_px = obj
        .get("blur_px")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 24.0) as f32;
    let drop_shadow = obj
        .get("drop_shadow")
        .and_then(Value::as_object)
        .map(|so| DropShadow {
            dx: so.get("dx").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            dy: so.get("dy").and_then(Value::as_f64).unwrap_or(4.0) as f32,
            blur_px: so
                .get("blur_px")
                .and_then(Value::as_f64)
                .unwrap_or(6.0)
                .clamp(0.0, 24.0) as f32,
            color: parse_rgba4(so.get("color"), [0, 0, 0, 150]),
        });
    let glow = obj
        .get("glow")
        .and_then(Value::as_object)
        .map(|go| OuterGlow {
            radius_px: go
                .get("radius_px")
                .and_then(Value::as_f64)
                .unwrap_or(6.0)
                .clamp(0.0, 24.0) as f32,
            color: parse_rgba4(go.get("color"), [255, 225, 140, 140]),
            intensity: go
                .get("intensity")
                .and_then(Value::as_f64)
                .unwrap_or(1.0)
                .clamp(0.0, 3.0) as f32,
        });
    let light_sweep = obj
        .get("light_sweep")
        .and_then(Value::as_object)
        .map(|lo| LightSweep {
            angle_deg: lo.get("angle_deg").and_then(Value::as_f64).unwrap_or(28.0) as f32,
            width_px: lo
                .get("width_px")
                .and_then(Value::as_f64)
                .unwrap_or(56.0)
                .clamp(6.0, 400.0) as f32,
            color: parse_rgba4(lo.get("color"), [255, 248, 232, 255]),
            intensity: lo
                .get("intensity")
                .and_then(Value::as_f64)
                .unwrap_or(0.55)
                .clamp(0.0, 2.5) as f32,
            start_frame: parse_frame_flexible(lo.get("start_frame"), fps, total_frames)
                .ok()
                .flatten()
                .unwrap_or(0.0),
            end_frame: parse_frame_flexible(lo.get("end_frame"), fps, total_frames)
                .ok()
                .flatten()
                .unwrap_or(48.0),
            repeat: lo.get("repeat").and_then(Value::as_bool).unwrap_or(true),
            luma_threshold: lo
                .get("luma_threshold")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 1.0) as f32,
        });
    let reflection = obj
        .get("reflection")
        .and_then(|rv| {
            if rv.as_bool() == Some(true) {
                Some(Reflection {
                    gap_px: 4.0,
                    height_ratio: 0.42,
                    opacity: 0.34,
                    blur_px: 3.0,
                })
            } else {
                rv.as_object().map(|ro| Reflection {
                    gap_px: ro.get("gap_px").and_then(Value::as_f64).unwrap_or(4.0).clamp(-40.0, 120.0) as f32,
                    height_ratio: ro.get("height_ratio").and_then(Value::as_f64).unwrap_or(0.42).clamp(0.05, 1.0) as f32,
                    opacity: ro.get("opacity").and_then(Value::as_f64).unwrap_or(0.34).clamp(0.0, 1.0) as f32,
                    blur_px: ro.get("blur_px").and_then(Value::as_f64).unwrap_or(3.0).clamp(0.0, 20.0) as f32,
                })
            }
        });
    let boil_px = obj
        .get("boil_px")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 8.0) as f32;
    let boil_fps = obj
        .get("boil_fps")
        .and_then(Value::as_f64)
        .unwrap_or(8.0)
        .clamp(1.0, 30.0) as f32;
    let trim_start_frame = parse_frame_flexible(obj.get("trim_start_frame"), fps, total_frames)?;
    let trim_end_frame = parse_frame_flexible(obj.get("trim_end_frame"), fps, total_frames)?;
    let motion_blur_shutter = obj
        .get("motion_blur_shutter")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    let perceptual_scale = obj
        .get("perceptual_scale")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let perspective: Option<PerspectiveQuad> = match obj.get("perspective").filter(|v| !v.is_null()) {
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| {
            err_detail!(InvalidArgument, format!("effects.perspective 解析失败: {e}"))
        })?),
        None => None,
    };
    let mesh_warp: Option<MeshWarp> = match obj.get("mesh_warp").filter(|v| !v.is_null()) {
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| {
            err_detail!(InvalidArgument, format!("effects.mesh_warp 解析失败: {e}"))
        })?),
        None => None,
    };
    let afterimage_count = obj
        .get("afterimage_count")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(8) as u32;
    let afterimage_step_frames = obj
        .get("afterimage_step_frames")
        .and_then(Value::as_f64)
        .unwrap_or(0.65)
        .clamp(0.15, 6.0) as f32;
    let afterimage_tint = obj
        .get("afterimage_tint")
        .filter(|v| !v.is_null())
        .map(|v| parse_rgba4(Some(v), [0, 220, 255, 160]));
    let afterimage_decay = obj
        .get("afterimage_decay")
        .and_then(Value::as_f64)
        .unwrap_or(0.55)
        .clamp(0.2, 0.88) as f32;
    Ok(LayerEffects {
        drop_shadow,
        glow,
        blur_px,
        light_sweep,
        reflection,
        boil_px,
        boil_fps,
        trim_start_frame,
        trim_end_frame,
        motion_blur_shutter,
        perceptual_scale,
        perspective,
        mesh_warp,
        afterimage_count,
        afterimage_step_frames,
        afterimage_tint,
        afterimage_decay,
        turbulence_amp: obj.get("turbulence_amp").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 64.0) as f32,
        turbulence_scale: obj.get("turbulence_scale").and_then(Value::as_f64).unwrap_or(48.0).clamp(4.0, 512.0) as f32,
        turbulence_hz: obj.get("turbulence_hz").and_then(Value::as_f64).unwrap_or(1.5).clamp(0.0, 24.0) as f32,
        tint_color: obj.get("tint_color").map(|v| parse_rgba4(Some(v), [255, 255, 255, 0])),
        rim_light: match obj.get("rim_light").filter(|v| !v.is_null()) {
            Some(v) => Some(serde_json::from_value::<RimLight>(v.clone()).map_err(|e| {
                err_detail!(InvalidArgument, format!("effects.rim_light 解析失败: {e}（字段: angle_deg, follow_point_light, color, width_px, intensity）"))
            })?),
            None => None,
        },
        cast_shadow: match obj.get("cast_shadow").filter(|v| !v.is_null()) {
            Some(v) => Some(serde_json::from_value::<CastShadow>(v.clone()).map_err(|e| {
                err_detail!(InvalidArgument, format!("effects.cast_shadow 解析失败: {e}（字段: skew_x, scale_y, offset_y, opacity, blur_px, color）"))
            })?),
            None => None,
        },
        color_adjust: match obj.get("color_adjust").filter(|v| !v.is_null()) {
            Some(v) => Some(serde_json::from_value::<TrackColorAdjust>(v.clone()).map_err(|e| {
                err_detail!(InvalidArgument, format!("effects.color_adjust 解析失败: {e}（字段: brightness, contrast, saturation, hue_shift_deg）"))
            })?),
            None => None,
        },
        chroma_key: match obj.get("chroma_key").filter(|v| !v.is_null()) {
            Some(v) => Some(serde_json::from_value::<yanshi_animation::ChromaKey>(v.clone()).map_err(|e| {
                err_detail!(InvalidArgument, format!("effects.chroma_key 解析失败: {e}（字段: key_color, tolerance, softness, despill, border_flood_only）"))
            })?),
            None => None,
        },
        defringe_strength: obj.get("defringe_strength").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 1.0) as f32,
        smear: obj.get("smear").and_then(|v| serde_json::from_value::<yanshi_animation::SmearConfig>(v.clone()).ok()),
        light_wrap: obj
            .get("light_wrap")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 1.0) as f32,
        light_wrap_radius_px: obj
            .get("light_wrap_radius_px")
            .and_then(Value::as_f64)
            .unwrap_or(8.0)
            .clamp(1.0, 64.0) as f32,
        rgb_split_px: obj
            .get("rgb_split_px")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 64.0) as f32,
        rgb_split_angle_deg: obj
            .get("rgb_split_angle_deg")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32,
        pixelate_px: obj
            .get("pixelate_px")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 128.0) as f32,
    })
}

fn parse_transitions(val: Option<&Value>, fps: u32, total_frames: u32) -> Result<Vec<TransitionClip>> {
    let Some(v) = val else {
        return Ok(Vec::new());
    };
    if v.is_null() {
        return Ok(Vec::new());
    }
    let Some(arr) = v.as_array() else {
        return Err(err_detail!(InvalidArgument, "transitions 必须是 JSON 数组"));
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(obj) = item.as_object() else {
            return Err(err_detail!(InvalidArgument, "transitions 每项必须是 JSON 对象"));
        };
        let start_frame = parse_frame_flexible(obj.get("start_frame"), fps, total_frames)?
            .ok_or_else(|| err_detail!(InvalidArgument, "transition 缺少 start_frame"))?;
        let end_frame = parse_frame_flexible(obj.get("end_frame"), fps, total_frames)?
            .ok_or_else(|| err_detail!(InvalidArgument, "transition 缺少 end_frame"))?;
        let kind_str = obj
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("fade_color")
            .to_ascii_lowercase();
        let (kind, default_col) = match kind_str.as_str() {
            "fade_color" | "fade_black" | "dip_black" => (TransitionKind::FadeColor, [8, 10, 14, 255]),
            "fade_white" | "dip_white" => (TransitionKind::FadeColor, [246, 244, 238, 255]),
            "ink_wash_wipe" | "ink_wash" | "ink" => (TransitionKind::InkWashWipe, [14, 15, 18, 255]),
            "iris_circle" | "iris" => (TransitionKind::IrisCircle, [8, 10, 14, 255]),
            "wipe_left" => (TransitionKind::WipeLeft, [8, 10, 14, 255]),
            "wipe_right" => (TransitionKind::WipeRight, [8, 10, 14, 255]),
            "blur_slide" | "blurslide" => (TransitionKind::BlurSlide, [255, 255, 255, 255]),
            "zoom_blur" | "zoomblur" => (TransitionKind::ZoomBlur, [255, 255, 255, 255]),
            "film_burn" | "filmburn" => (TransitionKind::FilmBurn, [255, 165, 60, 230]),
            "glow_dissolve" | "dissolve" => (TransitionKind::GlowDissolve, [10, 12, 18, 255]),
            "flash_cut" | "flash" => (TransitionKind::FlashCut, [255, 255, 255, 240]),
            "light_leak" | "leak" => (TransitionKind::LightLeak, [255, 196, 118, 225]),
            other => {
                return Err(err_detail!(
                    InvalidArgument,
                    format!("未知转场类型 kind={other}（支持: fade_color | fade_black | fade_white | ink_wash_wipe | iris_circle | wipe_left | wipe_right）")
                ));
            }
        };
        let color = parse_rgba4(obj.get("color"), default_col);
        out.push(TransitionClip {
            start_frame,
            end_frame,
            kind,
            color,
        });
    }
    Ok(out)
}

fn encode_bitmap_png_b64(w: u32, h: u32, rgba: &[u8]) -> String {
    if let Some(png_bytes) = yanshi_render::png::encode_png_fast(w, h, rgba) {
        encode_base64(&png_bytes)
    } else {
        encode_base64(rgba)
    }
}


fn parse_wind_warp(val: Option<&Value>) -> Result<Option<WindWarp>> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let Some(obj) = v.as_object() else {
        return Err(err_detail!(InvalidArgument, "wind_warp 必须是 JSON 对象"));
    };
    let f = |k: &str, fb: f32| -> f32 {
        obj.get(k).and_then(Value::as_f64).map(|n| n as f32).unwrap_or(fb)
    };
    let u = |k: &str, fb: u8| -> u8 {
        obj.get(k).and_then(Value::as_u64).map(|n| n as u8).unwrap_or(fb)
    };
    Ok(Some(WindWarp {
        amp_x: f("amp_x", 0.0),
        amp_y: f("amp_y", 6.0),
        spatial_freq: f("spatial_freq", 0.018),
        speed_hz: f("speed_hz", 0.9),
        angle_deg: f("angle_deg", 180.0),
        region_x_min: f("region_x_min", 0.0),
        region_x_max: f("region_x_max", 1.0),
        region_y_min: f("region_y_min", 0.0),
        region_y_max: f("region_y_max", 1.0),
        feather: f("feather", 0.10),
        anchor_mode: u("anchor_mode", 0),
    }))
}

fn parse_oscillate(val: Option<&Value>) -> Result<Option<Oscillate2D>> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let Some(obj) = v.as_object() else {
        return Err(err_detail!(InvalidArgument, "oscillate 必须是 JSON 对象"));
    };
    let f = |k: &str, fb: f32| -> f32 {
        obj.get(k)
            .and_then(Value::as_f64)
            .map(|n| n as f32)
            .unwrap_or(fb)
    };
    Ok(Some(Oscillate2D {
        tx_amp: f("tx_amp", 0.0),
        tx_hz: f("tx_hz", 0.5),
        ty_amp: f("ty_amp", 0.0),
        ty_hz: f("ty_hz", 0.5),
        rot_amp_deg: f("rot_amp_deg", 0.0),
        rot_hz: f("rot_hz", 0.5),
        scale_amp: f("scale_amp", 0.0),
        scale_hz: f("scale_hz", 0.5),
        opacity_amp: f("opacity_amp", 0.0),
        opacity_hz: f("opacity_hz", 0.5),
        spin_deg_per_sec: f("spin_deg_per_sec", 0.0),
        phase_deg: f("phase_deg", 0.0),
        wiggle_amp_px: f("wiggle_amp_px", 0.0),
        wiggle_rot_deg: f("wiggle_rot_deg", 0.0),
        wiggle_scale_amp: f("wiggle_scale_amp", 0.0),
        wiggle_hz: f("wiggle_hz", 1.2),
        wiggle_octaves: obj.get("wiggle_octaves").and_then(Value::as_u64).unwrap_or(2).clamp(1, 4) as u8,
        wiggle_seed: obj.get("wiggle_seed").and_then(Value::as_u64).unwrap_or(2026),
    }))
}

fn parse_post_process(val: Option<&Value>) -> Result<PostProcess> {
    let Some(v) = val else {
        return Ok(PostProcess::default());
    };
    if v.is_null() {
        return Ok(PostProcess::default());
    }
    let Some(obj) = v.as_object() else {
        return Err(err_detail!(InvalidArgument, "post_process 必须是 JSON 对象"));
    };
    let f = |k: &str, fb: f32| -> f32 {
        obj.get(k)
            .and_then(Value::as_f64)
            .map(|n| n as f32)
            .unwrap_or(fb)
    };
    let lut_preset = obj
        .get("lut_preset")
        .and_then(Value::as_str)
        .map(yanshi_animation::ColorLutPreset::from_name)
        .unwrap_or_default();
    let default_lut_strength = if lut_preset == yanshi_animation::ColorLutPreset::None { 0.0 } else { 1.0 };
    Ok(PostProcess {
        vignette_strength: f("vignette_strength", 0.0).clamp(0.0, 1.0),
        vignette_softness: f("vignette_softness", 0.55).clamp(0.1, 1.0),
        contrast: f("contrast", 1.0).clamp(0.2, 2.5),
        saturation: f("saturation", 1.0).clamp(0.0, 2.5),
        warmth: f("warmth", 0.0).clamp(-1.0, 1.0),
        shake_amplitude: f("shake_amplitude", 0.0).clamp(0.0, 64.0),
        shake_frequency: f("shake_frequency", 6.0).clamp(0.5, 40.0),
        shake_seed: obj.get("shake_seed").and_then(Value::as_u64).unwrap_or(2026),
        bloom_strength: f("bloom_strength", 0.0).clamp(0.0, 1.5),
        bloom_threshold: f("bloom_threshold", 0.72).clamp(0.25, 0.99),
        bloom_radius: obj
            .get("bloom_radius")
            .and_then(Value::as_u64)
            .unwrap_or(8)
            .clamp(2, 24) as u32,
        grain_strength: f("grain_strength", 0.0).clamp(0.0, 0.25),
        chromatic_aberration: f("chromatic_aberration", 0.0).clamp(0.0, 4.0),
        filmic_tone_map: obj
            .get("filmic_tone_map")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        halftone_strength: f("halftone_strength", 0.0).clamp(0.0, 1.0),
        halftone_scale: f("halftone_scale", 7.0).clamp(3.0, 24.0),
        posterize_levels: obj
            .get("posterize_levels")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(16) as u32,
        exposure_flash: f("exposure_flash", 0.0).clamp(0.0, 1.0),
        tint_rgba: obj
            .get("tint_rgba")
            .map(|v| parse_rgba4(Some(v), [0, 0, 0, 0]))
            .unwrap_or([0, 0, 0, 0]),
        selective_hue_deg: obj.get("selective_hue_deg").and_then(Value::as_f64).map(|v| (v as f32).rem_euclid(360.0)),
        selective_hue_tolerance: f("selective_hue_tolerance", 28.0).clamp(5.0, 120.0),
        selective_bg_saturation: f("selective_bg_saturation", 0.12).clamp(0.0, 1.0),
        radial_blur_strength: f("radial_blur_strength", 0.0).clamp(0.0, 1.0),
        radial_blur_center: obj
            .get("radial_blur_center")
            .and_then(Value::as_array)
            .filter(|a| a.len() >= 2)
            .map(|a| [
                a[0].as_f64().unwrap_or(0.5).clamp(0.0, 1.0) as f32,
                a[1].as_f64().unwrap_or(0.5).clamp(0.0, 1.0) as f32,
            ])
            .unwrap_or([0.5, 0.5]),
        dust_specks_strength: f("dust_specks_strength", 0.0).clamp(0.0, 1.0),
        letterbox_ratio: f("letterbox_ratio", 0.0).clamp(0.0, 4.0),
        scanline_strength: f("scanline_strength", 0.0).clamp(0.0, 1.0),
        riso_misalign_px: f("riso_misalign_px", 0.0).clamp(0.0, 8.0),
        step_print_smear: f("step_print_smear", 0.0).clamp(0.0, 1.2),
        step_print_angle_deg: f("step_print_angle_deg", -7.0),
        dof_focus_depth: f("dof_focus_depth", 0.0),
        dof_strength: f("dof_strength", 0.0).clamp(0.0, 24.0),
        shadows_tint: obj.get("shadows_tint").filter(|v| !v.is_null()).map(|v| {
            let c = parse_rgba4(Some(v), [24, 58, 92, 255]);
            [c[0], c[1], c[2]]
        }),
        highlights_tint: obj.get("highlights_tint").filter(|v| !v.is_null()).map(|v| {
            let c = parse_rgba4(Some(v), [255, 218, 168, 255]);
            [c[0], c[1], c[2]]
        }),
        split_tone_strength: f("split_tone_strength", 0.0).clamp(0.0, 1.0),
        lut_preset,
        lut_strength: f("lut_strength", default_lut_strength).clamp(0.0, 1.0),
    })
}

/// 解析 `post_process_keyframes`：每帧只写要改的字段，其余字段继承工程的基础 `post_process`。
fn parse_post_process_keyframes(project: &AnimationProject, items: &[Value]) -> Result<Vec<PostProcessKeyframe>> {
    let base = serde_json::to_value(project.post_process)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let ko = item.as_object().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("post_process_keyframes[{idx}] 必须为 JSON 对象"))
        })?;
        let frame = parse_frame_flexible(ko.get("frame"), project.fps, project.total_frames)?
            .ok_or_else(|| err_detail!(InvalidArgument, format!("post_process_keyframes[{idx}] 缺少 frame")))?;
        let patch = ko
            .get("post_process")
            .or_else(|| ko.get("value"))
            .and_then(Value::as_object)
            .ok_or_else(|| {
                err_detail!(InvalidArgument, format!("post_process_keyframes[{idx}] 缺少 post_process 对象"))
            })?;
        let to_err = |e: serde_json::Error| err_detail!(InvalidArgument, format!("post_process_keyframes[{idx}] 解析失败: {e}"));
        let mut input = base.clone();
        let mut touched: Vec<&str> = patch.keys().map(String::as_str).collect();
        if patch.contains_key("lut_preset") && project.post_process.lut_strength <= 0.0 {
            input.remove("lut_strength");
            touched.push("lut_strength");
        }
        input.extend(patch.iter().map(|(k, v)| (k.clone(), v.clone())));
        let parsed = serde_json::to_value(parse_post_process(Some(&Value::Object(input)))?).map_err(to_err)?;
        let mut merged = base.clone();
        for key in touched {
            if let Some(v) = parsed.get(key) {
                merged.insert(key.to_owned(), v.clone());
            }
        }
        out.push(PostProcessKeyframe {
            frame,
            value: serde_json::from_value(Value::Object(merged)).map_err(to_err)?,
            easing: parse_easing(ko.get("easing"))?,
        });
    }
    out.sort_by(|a, b| a.frame.total_cmp(&b.frame));
    Ok(out)
}

/// 边界漫水影棚去底 v2（仅清除与四边连通的背景色与浅灰地面投影，完整保留产品内部高光与白色标志），
/// 并在半透明边缘做羽化、去白边色溢净化与可选 Alpha 轻度收缩（`erode_px`）。
fn remove_studio_background_in_place(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    threshold: f32,
    feather: f32,
    erode_px: u32,
) {
    let wi = w as usize;
    let hi = h as usize;
    if wi < 2 || hi < 2 || rgba.len() < wi * hi * 4 {
        return;
    }
    let sample = |x: usize, y: usize| -> [f32; 3] {
        let o = (y * wi + x) * 4;
        [rgba[o] as f32, rgba[o + 1] as f32, rgba[o + 2] as f32]
    };
    let corners = [
        sample(0, 0),
        sample(wi - 1, 0),
        sample(0, hi - 1),
        sample(wi - 1, hi - 1),
    ];
    let bg = [
        (corners[0][0] + corners[1][0] + corners[2][0] + corners[3][0]) * 0.25,
        (corners[0][1] + corners[1][1] + corners[2][1] + corners[3][1]) * 0.25,
        (corners[0][2] + corners[1][2] + corners[2][2] + corners[3][2]) * 0.25,
    ];
    let bg_luma = 0.299 * bg[0] + 0.587 * bg[1] + 0.114 * bg[2];
    let bg_chroma = bg[0].max(bg[1]).max(bg[2]) - bg[0].min(bg[1]).min(bg[2]);
    let is_light_neutral_studio = bg_luma > 215.0 && bg_chroma < 22.0;

    let color_dist = |buf: &[u8], o: usize| -> f32 {
        let r = buf[o] as f32;
        let g = buf[o + 1] as f32;
        let b = buf[o + 2] as f32;
        let dr = r - bg[0];
        let dg = g - bg[1];
        let db = b - bg[2];
        let base_d = (0.299 * dr * dr + 0.587 * dg * dg + 0.114 * db * db).sqrt();
        // 对白底影棚中与边缘连通的低饱和度浅灰投影给予更柔和的距离缩放
        if is_light_neutral_studio {
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            let chroma = r.max(g).max(b) - r.min(g).min(b);
            if luma > 188.0 && chroma < 14.0 {
                return base_d * 0.68;
            }
        }
        base_d
    };

    let thresh = threshold.clamp(2.0, 140.0);
    let feath = feather.clamp(1.0, 120.0);
    let outer = thresh + feath;

    let mut visited = vec![0u8; wi * hi];
    let mut queue = VecDeque::with_capacity((wi + hi) * 2);
    let try_push = |buf: &[u8], x: usize, y: usize, vis: &mut [u8], q: &mut VecDeque<(usize, usize)>| {
        let idx = y * wi + x;
        if vis[idx] != 0 {
            return;
        }
        let d = color_dist(buf, idx * 4);
        if d <= outer {
            vis[idx] = 1;
            q.push_back((x, y));
        }
    };
    for x in 0..wi {
        try_push(rgba, x, 0, &mut visited, &mut queue);
        try_push(rgba, x, hi - 1, &mut visited, &mut queue);
    }
    for y in 0..hi {
        try_push(rgba, 0, y, &mut visited, &mut queue);
        try_push(rgba, wi - 1, y, &mut visited, &mut queue);
    }

    while let Some((x, y)) = queue.pop_front() {
        let idx = y * wi + x;
        let o = idx * 4;
        let d = color_dist(rgba, o);
        if d <= thresh {
            rgba[o] = 0;
            rgba[o + 1] = 0;
            rgba[o + 2] = 0;
            rgba[o + 3] = 0;
        } else {
            let a = ((d - thresh) / feath).clamp(0.0, 1.0);
            let orig_a = rgba[o + 3] as f32 / 255.0;
            let new_a = orig_a * a;
            let denom = a.max(0.32);
            for c in 0..3 {
                let raw = rgba[o + c] as f32;
                let clean = (raw - bg[c] * (1.0 - a)) / denom;
                rgba[o + c] = clean.clamp(0.0, 255.0).round() as u8;
            }
            rgba[o + 3] = (new_a * 255.0).clamp(0.0, 255.0).round() as u8;
        }
        if d <= thresh + feath * 0.48 {
            if x > 0 {
                try_push(rgba, x - 1, y, &mut visited, &mut queue);
            }
            if x + 1 < wi {
                try_push(rgba, x + 1, y, &mut visited, &mut queue);
            }
            if y > 0 {
                try_push(rgba, x, y - 1, &mut visited, &mut queue);
            }
            if y + 1 < hi {
                try_push(rgba, x, y + 1, &mut visited, &mut queue);
            }
        }
    }

    // 可选 1..4px 形态学 Alpha 轻度收缩，消除深色背景上的极细白边残影
    let erode = erode_px.min(4);
    if erode > 0 {
        let mut cur_a: Vec<u8> = rgba.chunks_exact(4).map(|p| p[3]).collect();
        let mut next_a = cur_a.clone();
        for _ in 0..erode {
            for y in 0..hi {
                let ym = y.saturating_sub(1);
                let yp = (y + 1).min(hi - 1);
                for x in 0..wi {
                    let xm = x.saturating_sub(1);
                    let xp = (x + 1).min(wi - 1);
                    let a0 = cur_a[y * wi + x];
                    let amin = a0
                        .min(cur_a[y * wi + xm])
                        .min(cur_a[y * wi + xp])
                        .min(cur_a[ym * wi + x])
                        .min(cur_a[yp * wi + x]);
                    next_a[y * wi + x] = amin;
                }
            }
            std::mem::swap(&mut cur_a, &mut next_a);
        }
        for (px, &na) in rgba.chunks_exact_mut(4).zip(cur_a.iter()) {
            px[3] = na;
            if na == 0 {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
            }
        }
    }
}

fn decode_image_via_ffmpeg(path: &std::path::Path) -> Result<(u32, u32, Vec<u8>)> {
    let out = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-i",
            &path.to_string_lossy(),
            "-frames:v",
            "1",
            "-pix_fmt",
            "rgba",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .output()
        .map_err(|e| {
            err_detail!(
                InvalidArgument,
                format!("调用 ffmpeg 解码扩展图片格式失败: {e}")
            )
        })?;
    if !out.status.success() || out.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(err_detail!(
            InvalidArgument,
            format!("ffmpeg 无法解码图片（支持 PNG/JPEG/WebP/AVIF/BMP/TIFF）: {stderr}")
        ));
    }
    yanshi_render::png::decode_png(&out.stdout).ok_or_else(|| {
        err_detail!(InvalidArgument, "ffmpeg 转码后的 PNG 数据解码失败")
    })
}

fn load_image_track_rgba(
    ctx: &ToolContext<'_>,
    raw_path: &str,
    canvas_w: u32,
    canvas_h: u32,
    crop_rect: Option<[f32; 4]>,
    dst_rect: Option<[f32; 4]>,
    remove_bg: Option<(f32, f32, u32)>,
) -> Result<(u32, u32, Vec<u8>)> {
    let safe_path = guarded_output_path(ctx, raw_path)?;
    let bytes = std::fs::read(&safe_path).map_err(|e| {
        err_detail!(
            InvalidArgument,
            format!("读取 image_path 失败 ({}): {e}", safe_path.display())
        )
    })?;

    // 优先尝试原生 PNG / JPEG（零进程开销），其余格式（WebP/AVIF/BMP/TIFF 等）自动走 ffmpeg 解码
    let (mut src_w, mut src_h, mut src_rgba) = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        if let Some(decoded) = yanshi_render::png::decode_png(&bytes) {
            decoded
        } else {
            decode_image_via_ffmpeg(&safe_path)?
        }
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let dyn_img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .map_err(|e| err_detail!(InvalidArgument, format!("JPEG 图像解码失败: {e}")))?;
        let rgba_img = dyn_img.to_rgba8();
        let (iw, ih) = rgba_img.dimensions();
        (iw, ih, rgba_img.into_raw())
    } else {
        decode_image_via_ffmpeg(&safe_path)?
    };

    if src_w == 0 || src_h == 0 {
        return Err(err_detail!(InvalidArgument, "导入图片尺寸无效"));
    }

    if let Some((thresh, feather, erode_px)) = remove_bg {
        remove_studio_background_in_place(&mut src_rgba, src_w, src_h, thresh, feather, erode_px);
    }

    // 可选源图裁切（支持 0..1 归一化或源像素坐标 [x, y, w, h]，适合微距特写）
    if let Some([cx, cy, cw, ch]) = crop_rect {
        let norm = cx >= 0.0 && cy >= 0.0 && cw > 0.0 && ch > 0.0 && cx <= 1.0 && cy <= 1.0 && cw <= 1.0 && ch <= 1.0;
        let sx0 = if norm { (cx * src_w as f32).round() as u32 } else { cx.max(0.0).round() as u32 }.min(src_w.saturating_sub(1));
        let sy0 = if norm { (cy * src_h as f32).round() as u32 } else { cy.max(0.0).round() as u32 }.min(src_h.saturating_sub(1));
        let sw = if norm { (cw * src_w as f32).round() as u32 } else { cw.max(1.0).round() as u32 }.max(1).min(src_w - sx0);
        let sh = if norm { (ch * src_h as f32).round() as u32 } else { ch.max(1.0).round() as u32 }.max(1).min(src_h - sy0);
        let mut cropped = vec![0u8; (sw as usize) * (sh as usize) * 4];
        for row in 0..sh as usize {
            let src_off = ((sy0 as usize + row) * (src_w as usize) + sx0 as usize) * 4;
            let dst_off = row * (sw as usize) * 4;
            cropped[dst_off..dst_off + (sw as usize) * 4]
                .copy_from_slice(&src_rgba[src_off..src_off + (sw as usize) * 4]);
        }
        src_w = sw;
        src_h = sh;
        src_rgba = cropped;
    }

    let [rx, ry, rw, rh] = dst_rect.unwrap_or_else(|| {
        let m_w = canvas_w as f32 * 0.76;
        let m_h = canvas_h as f32 * 0.76;
        [(canvas_w as f32 - m_w) * 0.5, (canvas_h as f32 - m_h) * 0.5, m_w, m_h]
    });
    let scale = (rw.max(1.0) / src_w as f32).min(rh.max(1.0) / src_h as f32);
    let fit_w = ((src_w as f32 * scale).round() as u32).max(1);
    let fit_h = ((src_h as f32 * scale).round() as u32).max(1);
    let ox = (rx + (rw - fit_w as f32) * 0.5).round() as i32;
    let oy = (ry + (rh - fit_h as f32) * 0.5).round() as i32;

    // 预乘 Alpha 后做高质量 Lanczos3 缩放，再反预乘，彻底避免透明边缘黑边
    let mut pm_src = vec![0u8; src_rgba.len()];
    for (d, s) in pm_src.chunks_exact_mut(4).zip(src_rgba.chunks_exact(4)) {
        let a = s[3] as u32;
        d[0] = ((s[0] as u32 * a + 127) / 255) as u8;
        d[1] = ((s[1] as u32 * a + 127) / 255) as u8;
        d[2] = ((s[2] as u32 * a + 127) / 255) as u8;
        d[3] = s[3];
    }
    let img_buf = image::RgbaImage::from_raw(src_w, src_h, pm_src)
        .ok_or_else(|| err_detail!(InvalidArgument, "构建源像素缓冲失败"))?;
    let resized = image::imageops::resize(
        &img_buf,
        fit_w,
        fit_h,
        image::imageops::FilterType::Lanczos3,
    );

    let mut out = vec![0u8; (canvas_w as usize) * (canvas_h as usize) * 4];
    for y in 0..fit_h {
        let dy = oy + y as i32;
        if dy < 0 || dy >= canvas_h as i32 {
            continue;
        }
        for x in 0..fit_w {
            let dx = ox + x as i32;
            if dx < 0 || dx >= canvas_w as i32 {
                continue;
            }
            let p = resized.get_pixel(x, y).0;
            let a = p[3];
            if a == 0 {
                continue;
            }
            let off = ((dy as u32 * canvas_w + dx as u32) as usize) * 4;
            let inv_a = 255.0 / a as f32;
            out[off] = (p[0] as f32 * inv_a).clamp(0.0, 255.0).round() as u8;
            out[off + 1] = (p[1] as f32 * inv_a).clamp(0.0, 255.0).round() as u8;
            out[off + 2] = (p[2] as f32 * inv_a).clamp(0.0, 255.0).round() as u8;
            out[off + 3] = a;
        }
    }
    Ok((canvas_w, canvas_h, out))
}

fn project_summary_json(doc_key: &str, proj: &AnimationProject, include_json: bool) -> Value {
    let tracks_brief: Vec<Value> = proj
        .tracks
        .iter()
        .map(|t| {
            let kind = match &t.content {
                TrackKind::Group => "group",
                TrackKind::BitmapRgba { .. } => "bitmap_rgba",
                TrackKind::StaticShapes { .. } => "static_shapes",
                TrackKind::CelSequence { .. } => "cel_sequence",
                TrackKind::VectorMorph { .. } => "vector_morph",
                TrackKind::Rigged { .. } => "rigged",
                TrackKind::InkPhysics { .. } => "ink_physics",
                TrackKind::Text { .. } => "text",
                TrackKind::Particles { .. } => "particles",
                TrackKind::Gradient { .. } => "gradient",
                TrackKind::BitmapSequence { .. } => "bitmap_sequence",
                TrackKind::VideoClip { .. } => "video_clip",
                TrackKind::SlotSwitch { .. } => "slot_switch",
                TrackKind::Precomp { .. } => "precomp",
                TrackKind::PointLight { .. } => "point_light",
                TrackKind::SmokeFlow { .. } => "smoke_flow",
                TrackKind::ProceduralGauge { .. } => "procedural_gauge",
                TrackKind::Cable { .. } => "cable",
                TrackKind::GoboShadow { .. } => "gobo_shadow",
                TrackKind::Puppet25D { .. } => "puppet_25d",
                TrackKind::Npr3DClip { .. } => "npr3d_clip",
                TrackKind::ImpactFrame { .. } => "impact_frame",
                TrackKind::CelFx { .. } => "cel_fx",
                TrackKind::VolumetricRays { .. } => "volumetric_rays",
                TrackKind::RainGlass { .. } => "rain_glass",
                TrackKind::WaterReflection { .. } => "water_reflection",
                TrackKind::Subtitle { .. } => "subtitle",
                TrackKind::SymbolDef { .. } => "symbol_def",
                TrackKind::SymbolInstance { .. } => "symbol_instance",
            };
            json!({
                "id": t.id,
                "name": t.name,
                "kind": kind,
                "parent_id": t.parent_id,
                "z_index": t.z_index,
                "depth": t.depth,
                "parallax_factor": t.parallax_factor,
                "visible": t.visible,
                "keyframes": t.transform.keyframes.len(),
            })
        })
        .collect();

    let diagnostics = audit_project_diagnostics(proj);
    let mut out = json!({
        "doc_id": doc_key,
        "title": proj.title,
        "width": proj.width,
        "height": proj.height,
        "fps": proj.fps,
        "total_frames": proj.total_frames,
        "duration_sec": proj.total_frames as f64 / proj.fps.max(1) as f64,
        "paper_lock": proj.paper_lock,
        "track_count": proj.tracks.len(),
        "tracks": tracks_brief,
        "markers": proj.markers,
        "diagnostics": diagnostics,
    });
    if include_json {
        if let Ok(v) = serde_json::to_value(proj) {
            out["project"] = v;
        }
    }
    out
}

/// 1. `create_animation`：创建/重置动画工程（空白、预设或导入完整 JSON）。

fn map_doc_blend_mode(raw: &str) -> BlendMode {
    match raw.trim().to_ascii_lowercase().as_str() {
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "add" | "linear_dodge" | "plus" => BlendMode::Add,
        "overlay" => BlendMode::Overlay,
        "soft_light" | "softlight" => BlendMode::SoftLight,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "color_dodge" | "colordodge" | "dodge" => BlendMode::ColorDodge,
        "color_burn" | "colorburn" | "burn" => BlendMode::ColorBurn,
        "hard_light" | "hardlight" => BlendMode::HardLight,
        "difference" | "diff" => BlendMode::Difference,
        _ => BlendMode::SrcOver,
    }
}

/// 计算 RGBA 图层的紧致非透明像素包围盒并裁切（附带安全外扩边距），返回 `(x0, y0, cw, ch, cropped_rgba)`。
fn crop_rgba_tight_bbox(
    rgba: &[u8],
    rw: u32,
    rh: u32,
    pad: u32,
) -> Option<(u32, u32, u32, u32, Vec<u8>)> {
    let mut min_x = rw;
    let mut min_y = rh;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut has_px = false;
    for y in 0..rh {
        let row_off = (y * rw * 4) as usize;
        for x in 0..rw {
            if rgba[row_off + (x * 4 + 3) as usize] > 4 {
                has_px = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !has_px {
        return None;
    }
    let x0 = min_x.saturating_sub(pad);
    let y0 = min_y.saturating_sub(pad);
    let x1 = (max_x + 1 + pad).min(rw);
    let y1 = (max_y + 1 + pad).min(rh);
    let cw = (x1 - x0).max(2);
    let ch = (y1 - y0).max(2);
    let mut cropped = vec![0u8; (cw * ch * 4) as usize];
    for cy in 0..ch {
        let src_row = (((y0 + cy) * rw + x0) * 4) as usize;
        let dst_row = (cy * cw * 4) as usize;
        let len = (cw * 4) as usize;
        cropped[dst_row..dst_row + len].copy_from_slice(&rgba[src_row..src_row + len]);
    }
    Some((x0, y0, cw, ch, cropped))
}

/// 将 MCP 字符串解析为内置 `FoleyKind`（支持 snake_case 与 PascalCase）。
fn parse_foley_kind(raw: &str) -> Option<FoleyKind> {
    let norm = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    match norm.as_str() {
        "bamboo_wind" | "bamboowind" | "wind" => Some(FoleyKind::BambooWind),
        "sword_unsheathe" | "swordunsheathe" => Some(FoleyKind::SwordUnsheathe),
        "sword_slash" | "swordslash" | "slash" => Some(FoleyKind::SwordSlash),
        "impact_boom" | "impactboom" | "impact" | "boom" => Some(FoleyKind::ImpactBoom),
        "ink_splash" | "inksplash" | "splash" => Some(FoleyKind::InkSplash),
        "bamboo_clack" | "bambooclack" | "clack" => Some(FoleyKind::BambooClack),
        "rain_ambience" | "rainambience" | "rain" => Some(FoleyKind::RainAmbience),
        "synth_pad" | "synthpad" => Some(FoleyKind::SynthPad),
        "synth_bass_pulse" | "synthbasspulse" => Some(FoleyKind::SynthBassPulse),
        "ui_beep" | "uibeep" | "beep" => Some(FoleyKind::UiBeep),
        "whoosh_transition" | "whooshtransition" | "whoosh" => Some(FoleyKind::WhooshTransition),
        "speech_blip" | "speechblip" => Some(FoleyKind::SpeechBlip),
        "comic_pop" | "comicpop" | "pop" => Some(FoleyKind::ComicPop),
        "harbor_bell" | "harborbell" | "bell" => Some(FoleyKind::HarborBell),
        "comic_boing" | "comicboing" | "boing" => Some(FoleyKind::ComicBoing),
        "footstep_patter" | "footsteppatter" | "footstep" => Some(FoleyKind::FootstepPatter),
        "scifi_chime" | "sci_fi_chime" | "scifichime" => Some(FoleyKind::SciFiChime),
        "guqin_pluck" | "guqinpluck" | "guqin" => Some(FoleyKind::GuqinPluck),
        "water_ripple" | "waterripple" | "water" => Some(FoleyKind::WaterRipple),
        "pipa_pluck" | "pipapluck" | "pipa" => Some(FoleyKind::PipaPluck),
        "jade_chime" | "jadechime" | "chime" => Some(FoleyKind::JadeChime),
        "peking_gong" | "pekinggong" | "gong" => Some(FoleyKind::PekingGong),
        "clapper_wood" | "clapperwood" | "clapper" => Some(FoleyKind::ClapperWood),
        "camera_shutter" | "shutter" | "camera_click" => Some(FoleyKind::CameraShutter),
        "heartbeat" | "heart_beat" | "pulse" => Some(FoleyKind::Heartbeat),
        "footstep_single" | "step" | "walk_step" => Some(FoleyKind::Footstep),
        "bell_chime" | "wind_chime" => Some(FoleyKind::BellChime),
        _ => None,
    }
}

/// 从 MCP 参数解析自定义 `foley_cues` 数组。
fn parse_foley_cues_arg(args: &Map<String, Value>) -> Result<Vec<FoleyCue>> {
    let mut out = Vec::new();
    let Some(arr) = args.get("foley_cues").and_then(Value::as_array) else {
        return Ok(out);
    };
    for (idx, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(err_detail!(
                InvalidArgument,
                format!("foley_cues[{idx}] 必须为 JSON 对象")
            ));
        };
        let kind_str = obj
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| err_detail!(InvalidArgument, format!("foley_cues[{idx}] 缺少 kind")))?;
        let kind = parse_foley_kind(kind_str).ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("foley_cues[{idx}] 未知音效类型 `{kind_str}`")
            )
        })?;
        let time_sec = obj
            .get("time_sec")
            .or_else(|| obj.get("t"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32;
        let duration_sec = obj
            .get("duration_sec")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32;
        let gain = obj.get("gain").and_then(Value::as_f64).unwrap_or(0.8) as f32;
        let pitch = obj.get("pitch").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let pan = obj.get("pan").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        out.push(FoleyCue {
            kind,
            time_sec,
            duration_sec,
            gain,
            pitch,
            pan,
        });
    }
    Ok(out)
}

/// 从 MCP 参数解析电影级摄影机预设（支持字符串简写或对象配置）。
fn parse_camera_preset_arg(val: &Value) -> Result<PvCameraPreset> {
    let (kind_raw, obj_opt) = if let Some(s) = val.as_str() {
        (s.to_owned(), None)
    } else if let Some(o) = val.as_object() {
        let k = o
            .get("kind")
            .or_else(|| o.get("preset"))
            .and_then(Value::as_str)
            .ok_or_else(|| err_detail!(InvalidArgument, "camera_preset 对象缺少 kind 字段"))?;
        (k.to_owned(), Some(o))
    } else {
        return Err(err_detail!(
            InvalidArgument,
            "camera_preset 必须为预设名字符串或 JSON 对象"
        ));
    };
    let f = |key: &str, default: f32| -> f32 {
        obj_opt
            .and_then(|o| o.get(key))
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or(default)
    };
    let norm = kind_raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    match norm.as_str() {
        "slow_push_in" | "push_in" => Ok(PvCameraPreset::SlowPushIn {
            start_zoom: f("start_zoom", 1.0),
            end_zoom: f("end_zoom", 1.18),
        }),
        "dutch_tilt_drift" | "dutch_tilt" => Ok(PvCameraPreset::DutchTiltDrift {
            start_deg: f("start_deg", -4.0),
            end_deg: f("end_deg", 4.0),
            pan_x: f("pan_x", 32.0),
            zoom: f("zoom", 1.08),
        }),
        "whip_zoom_beat" | "whip_zoom" => Ok(PvCameraPreset::WhipZoomBeat {
            start_zoom: f("start_zoom", 1.0),
            peak_zoom: f("peak_zoom", 1.28),
            settle_zoom: f("settle_zoom", 1.12),
        }),
        "rack_focus_pull" | "rack_focus" => Ok(PvCameraPreset::RackFocusPull {
            start_focus: f("start_focus", -1.0),
            end_focus: f("end_focus", 0.0),
            dof_strength: f("dof_strength", 0.65),
            start_zoom: f("start_zoom", 1.0),
            end_zoom: f("end_zoom", 1.12),
        }),
        "handheld_breath" | "handheld" => Ok(PvCameraPreset::HandheldBreath {
            zoom: f("zoom", 1.06),
            amp_px: f("amp_px", 4.0),
            rot_amp_deg: f("rot_amp_deg", 0.6),
        }),
        other => Err(err_detail!(
            InvalidArgument,
            format!("未知 camera_preset `{other}`（支持 slow_push_in / dutch_tilt_drift / whip_zoom_beat / rack_focus_pull / handheld_breath）")
        )),
    }
}

fn parse_hw_encoder_arg(args: &Map<String, Value>) -> yanshi_animation::HardwareEncoderMode {
    match args
        .get("hw_encoder")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("auto") => yanshi_animation::HardwareEncoderMode::Auto,
        Some("nvenc" | "nvidia") => yanshi_animation::HardwareEncoderMode::Nvenc,
        Some("videotoolbox" | "vt" | "apple") => yanshi_animation::HardwareEncoderMode::VideoToolbox,
        Some("vaapi") => yanshi_animation::HardwareEncoderMode::Vaapi,
        Some("qsv" | "quicksync") => yanshi_animation::HardwareEncoderMode::Qsv,
        _ => yanshi_animation::HardwareEncoderMode::SoftwareOnly,
    }
}

/// 从 MCP 参数解析外部 BGM / 配音音轨（支持 `audio_path` 简写与 `audio_tracks` 数组）。
fn parse_audio_tracks_arg(ctx: &ToolContext<'_>, args: &Map<String, Value>) -> Result<Vec<AudioClip>> {
    let mut clips = Vec::new();
    if let Some(raw_p) = args
        .get("audio_path")
        .or_else(|| args.get("bgm_path"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let guarded = guarded_output_path(ctx, raw_p)?;
        clips.push(AudioClip {
            path: guarded.to_string_lossy().into_owned(),
            volume: args
                .get("audio_volume")
                .and_then(Value::as_f64)
                .unwrap_or(0.85) as f32,
            loop_audio: args
                .get("audio_loop")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            fade_in_sec: args
                .get("audio_fade_in_sec")
                .and_then(Value::as_f64)
                .unwrap_or(0.3) as f32,
            fade_out_sec: args
                .get("audio_fade_out_sec")
                .and_then(Value::as_f64)
                .unwrap_or(0.5) as f32,
            ..Default::default()
        });
    }
    if let Some(arr) = args.get("audio_tracks").and_then(Value::as_array) {
        for (idx, item) in arr.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                return Err(err_detail!(
                    InvalidArgument,
                    format!("audio_tracks[{idx}] 必须为 JSON 对象")
                ));
            };
            let raw_p = obj
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    err_detail!(InvalidArgument, format!("audio_tracks[{idx}] 缺少 path"))
                })?;
            let guarded = guarded_output_path(ctx, raw_p)?;
            clips.push(AudioClip {
                path: guarded.to_string_lossy().into_owned(),
                start_sec: obj.get("start_sec").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                trim_in_sec: obj.get("trim_in_sec").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                duration_sec: obj.get("duration_sec").and_then(Value::as_f64).map(|v| v as f32),
                volume: obj.get("volume").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                fade_in_sec: obj.get("fade_in_sec").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                fade_out_sec: obj.get("fade_out_sec").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                loop_audio: obj.get("loop_audio").and_then(Value::as_bool).unwrap_or(false),
                pan: obj.get("pan").and_then(Value::as_f64).unwrap_or(0.0).clamp(-1.0, 1.0) as f32,
                speed: obj.get("speed").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.5, 2.0) as f32,
                duck_on_dialogue: obj.get("duck_on_dialogue").and_then(Value::as_bool).unwrap_or(false),
                is_dialogue: obj.get("is_dialogue").and_then(Value::as_bool).unwrap_or(false),
                highpass_hz: obj.get("highpass_hz").and_then(Value::as_f64).map(|v| v as f32),
                lowpass_hz: obj.get("lowpass_hz").and_then(Value::as_f64).map(|v| v as f32),
                reverb_mix: obj.get("reverb_mix").and_then(Value::as_f64).map(|v| v as f32),
                pitch_semitones: obj.get("pitch_semitones").and_then(Value::as_f64).map(|v| v as f32),
            });
        }
    }
    Ok(clips)
}

/// 将动画工程中关联到当前偃师文档的 `BitmapRgba` 与 `Puppet25D` 部件全部实时同步（重绘像素 + 防裂出血 + 同步可见性/混合模式）。
fn sync_animation_tracks_from_doc(
    ctx: &mut ToolContext<'_>,
    doc_key: &str,
    target_doc_id: &str,
    auto_bleed_px: u32,
) -> Result<usize> {
    let current_doc_seq = ctx.workspace.document_mut(target_doc_id)?.head_seq();
    let current_anim_rev = animation_store()
        .lock()
        .ok()
        .and_then(|s| s.revisions.get(doc_key).copied())
        .unwrap_or(0);
    if let Ok(guard) = sync_seq_cache().lock() {
        if let Some((cached_doc, cached_bleed, cached_seq, cached_rev, cached_cnt)) = guard.get(doc_key) {
            if cached_doc == target_doc_id
                && *cached_bleed == auto_bleed_px
                && *cached_seq == current_doc_seq
                && *cached_rev == current_anim_rev
            {
                return Ok(*cached_cnt);
            }
        }
    }
    let (linked_bitmaps, linked_puppets): (Vec<(String, String, u32, u32)>, Vec<(String, Vec<(String, Option<String>)>)>) =
        match store_get_project(doc_key) {
            Some(proj) => {
                let mut bm = Vec::new();
                let mut pp = Vec::new();
                for t in &proj.tracks {
                    match &t.content {
                        TrackKind::BitmapRgba {
                            width,
                            height,
                            source_layer_id: Some(lid),
                            ..
                        } => bm.push((t.id.clone(), lid.clone(), *width, *height)),
                        TrackKind::Puppet25D { puppet } => {
                            let parts: Vec<(String, Option<String>)> = puppet
                                .parts
                                .iter()
                                .map(|p| (p.id.clone(), p.parent_id.clone()))
                                .collect();
                            if !parts.is_empty() {
                                pp.push((t.id.clone(), parts));
                            }
                        }
                        _ => {}
                    }
                }
                (bm, pp)
            }
            None => return Ok(0),
        };
    if linked_bitmaps.is_empty() && linked_puppets.is_empty() {
        return Ok(0);
    }
    let (doc_w, doc_h, layer_meta): (u32, u32, HashMap<String, (bool, f32, BlendMode)>) = {
        let doc = ctx.workspace.document_mut(target_doc_id)?;
        let st = doc.state();
        let meta = st
            .layers
            .values()
            .map(|l| {
                let bm = map_doc_blend_mode(l.blend_mode.as_str());
                (l.id.clone(), (l.visible, l.opacity as f32, bm))
            })
            .collect();
        (st.width, st.height, meta)
    };
    let region = Bbox::new(0.0, 0.0, doc_w as f64, doc_h as f64);
    let mut refreshed_bm: Vec<(String, u32, u32, String, Option<(bool, BlendMode)>)> = Vec::new();
    for (track_id, lid, prev_w, prev_h) in linked_bitmaps {
        if let Ok((mut rw, mut rh, mut rgba)) = ctx
            .workspace
            .document_mut(target_doc_id)
            .and_then(|d| d.render_region_layer_rgba(region, lid.as_str()))
        {
            // 若原轨道曾做过紧致裁切（如骨骼锁定道具），同步时保持紧致裁切而非膨胀回全画布
            let was_cropped = prev_w > 0 && prev_h > 0 && (prev_w < doc_w || prev_h < doc_h);
            if was_cropped {
                let pad = auto_bleed_px.saturating_add(4);
                if let Some((_x0, _y0, cw, ch, cropped)) = crop_rgba_tight_bbox(&rgba, rw, rh, pad) {
                    rw = cw;
                    rh = ch;
                    rgba = cropped;
                }
            }
            if auto_bleed_px > 0 {
                yanshi_animation::bleed_seam_padding(&mut rgba, rw, rh, auto_bleed_px);
            }
            let meta = layer_meta.get(&lid).map(|&(v, _, bm)| (v, bm));
            refreshed_bm.push((track_id, rw, rh, encode_bitmap_png_b64(rw, rh, &rgba), meta));
        }
    }

    let doc_cx = doc_w as f32 * 0.5;
    let doc_cy = doc_h as f32 * 0.5;
    // (track_id, part_id, cw, ch, b64, new_base_offset, visible, opacity)
    let mut refreshed_pp: Vec<(String, String, u32, u32, String, [f32; 2], bool, f32)> = Vec::new();
    for (track_id, parts) in linked_puppets {
        let mut world_centers: HashMap<String, [f32; 2]> = HashMap::new();
        let mut raw_updates: Vec<(String, Option<String>, u32, u32, String, [f32; 2], bool, f32)> = Vec::new();
        for (pid, parent_id) in parts {
            let Some(&(vis, op, _)) = layer_meta.get(&pid) else {
                continue;
            };
            if let Ok((rw, rh, rgba)) = ctx
                .workspace
                .document_mut(target_doc_id)
                .and_then(|d| d.render_region_layer_rgba(region, pid.as_str()))
            {
                let pad = auto_bleed_px.saturating_add(4);
                if let Some((x0, y0, cw, ch, mut cropped)) = crop_rgba_tight_bbox(&rgba, rw, rh, pad) {
                    if auto_bleed_px > 0 {
                        yanshi_animation::bleed_seam_padding(&mut cropped, cw, ch, auto_bleed_px);
                    }
                    let pcx = x0 as f32 + cw as f32 * 0.5;
                    let pcy = y0 as f32 + ch as f32 * 0.5;
                    world_centers.insert(pid.clone(), [pcx, pcy]);
                    raw_updates.push((
                        pid,
                        parent_id,
                        cw,
                        ch,
                        encode_bitmap_png_b64(cw, ch, &cropped),
                        [pcx, pcy],
                        vis,
                        op,
                    ));
                }
            }
        }
        for (pid, parent_id, cw, ch, b64, [pcx, pcy], vis, op) in raw_updates {
            let base_off = if let Some(p_center) = parent_id.as_deref().and_then(|p| world_centers.get(p)) {
                [pcx - p_center[0], pcy - p_center[1]]
            } else {
                [pcx - doc_cx, pcy - doc_cy]
            };
            refreshed_pp.push((track_id.clone(), pid, cw, ch, b64, base_off, vis, op));
        }
    }

    let count = refreshed_bm.len() + refreshed_pp.len();
    if count > 0 {
        let _ = store_with_project_mut(doc_key, |proj| {
            for (tid, rw, rh, b64, meta) in refreshed_bm {
                if let Some(tr) = proj.tracks.iter_mut().find(|t| t.id == tid) {
                    if let TrackKind::BitmapRgba {
                        width,
                        height,
                        rgba_b64,
                        ..
                    } = &mut tr.content
                    {
                        *width = rw;
                        *height = rh;
                        *rgba_b64 = b64;
                    }
                    if let Some((vis, bm)) = meta {
                        tr.visible = vis;
                        tr.blend_mode = bm;
                    }
                }
            }
            for (tid, pid, cw, ch, b64, base_off, vis, op) in refreshed_pp {
                if let Some(tr) = proj.tracks.iter_mut().find(|t| t.id == tid) {
                    if let TrackKind::Puppet25D { puppet } = &mut tr.content {
                        if let Some(part) = puppet.parts.iter_mut().find(|p| p.id == pid) {
                            let size_changed = part.texture.width != cw || part.texture.height != ch;
                            part.texture.width = cw;
                            part.texture.height = ch;
                            part.texture.rgba_b64 = b64;
                            if size_changed {
                                part.mesh = PartMesh::grid(cw as f32, ch as f32, 6, 6);
                            }
                            part.base_offset = base_off;
                            part.visible = vis;
                            part.opacity = op;
                        }
                    }
                }
            }
            Ok(json!({}))
        });
    }
    let updated_anim_rev = animation_store()
        .lock()
        .ok()
        .and_then(|s| s.revisions.get(doc_key).copied())
        .unwrap_or(0);
    if let Ok(mut guard) = sync_seq_cache().lock() {
        guard.insert(
            doc_key.to_owned(),
            (target_doc_id.to_owned(), auto_bleed_px, current_doc_seq, updated_anim_rev, count),
        );
    }
    Ok(count)
}

pub(super) fn write_create_animation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, args);
    let width = args
        .get("width")
        .and_then(Value::as_u64)
        .unwrap_or(640)
        .clamp(64, 4096) as u32;
    let height = args
        .get("height")
        .and_then(Value::as_u64)
        .unwrap_or(360)
        .clamp(64, 4096) as u32;
    let fps = args
        .get("fps")
        .and_then(Value::as_u64)
        .unwrap_or(24)
        .clamp(1, 120) as u32;
    let total_frames = args
        .get("total_frames")
        .and_then(Value::as_u64)
        .unwrap_or(72)
        .clamp(1, 3600) as u32;

    let project = if let Some(raw_path) = args
        .get("project_path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let guarded = guarded_output_path(ctx, raw_path)?;
        let text = std::fs::read_to_string(&guarded)
            .map_err(|e| err_detail!(InvalidArgument, format!("读取 project_path 失败: {e}")))?;
        AnimationProject::from_json_str(&text)
            .map_err(|e| err_detail!(InvalidArgument, format!("解析 project_path JSON 失败: {e}")))?
    } else if let Some(raw_json) = args.get("project_json") {
        if let Some(s) = raw_json.as_str() {
            AnimationProject::from_json_str(s)
                .map_err(|e| err_detail!(InvalidArgument, format!("解析 project_json 失败: {e}")))?
        } else {
            serde_json::from_value::<AnimationProject>(raw_json.clone())
                .map_err(|e| err_detail!(InvalidArgument, format!("解析 project_json 失败: {e}")))?
        }
    } else if let Some(preset) = args.get("preset").and_then(Value::as_str) {
        match preset {
            "shot_recipes" | "shotcraft" => {
                shot_recipes::build_shot_recipes_showcase_project(width, height, fps)
            }
            "painterly_story" | "painterly" => {
                shot_recipes::build_painterly_procedural_project(width, height, fps)
            }
            "tadpoles" | "ink" | "tadpoles_looking_for_mama" => {
                presets::tadpoles_looking_for_mama(width, height, fps, total_frames)
            }
            "product_ad" | "product-ad" | "ad" => {
                presets::product_ad_showcase(width, height, fps, total_frames)
            }
            "cartoon" | "rig" | "cartoon_rig_bounce" => {
                presets::cartoon_rig_bounce(width, height, fps, total_frames)
            }
            "guofeng_darkroom" | "darkroom" => {
                shot_recipes::recipe_guofeng_darkroom(width, height, fps, total_frames)
            }
            "indie_selective_rain" | "selective_rain" => {
                shot_recipes::recipe_indie_selective_rain(width, height, fps, total_frames)
            }
            "riso_synth_panel" | "riso_synth" => {
                shot_recipes::recipe_riso_synth_panel(width, height, fps, total_frames)
            }
            other => {
                return Err(err_detail!(
                    InvalidArgument,
                    format!("未知动画预设: {other}（支持: tadpoles | product_ad | cartoon | shot_recipes | painterly_story | guofeng_darkroom | indie_selective_rain | riso_synth_panel）")
                ))
            }
        }
    } else {
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("未命名动画工程")
            .to_owned();
        let background_rgba = parse_rgba4(args.get("background_rgba"), [244, 239, 226, 255]);
        let paper_lock = parse_paper_lock(args.get("paper_lock").and_then(Value::as_str));
        let paper_grain_strength = args
            .get("paper_grain_strength")
            .and_then(Value::as_f64)
            .unwrap_or(0.20)
            .clamp(0.0, 1.0) as f32;
        AnimationProject {
            title,
            width,
            height,
            fps,
            total_frames,
            background_rgba,
            paper_lock,
            paper_grain_strength,
            camera: Camera2D::centered(width, height),
            tracks: Vec::new(),
            markers: Vec::new(),
            post_process: PostProcess::default(),
            post_process_keyframes: Vec::new(),
            transitions: Vec::new(),
            variables: Default::default(),
        }
    };

    let mut project = project;
    if args.get("post_process").is_some() {
        project.post_process = parse_post_process(args.get("post_process"))?;
    }
    if let Some(items) = args.get("post_process_keyframes").and_then(Value::as_array) {
        project.post_process_keyframes = parse_post_process_keyframes(&project, items)?;
    }
    if args.get("transitions").is_some() {
        project.transitions = parse_transitions(args.get("transitions"), project.fps, project.total_frames)?;
    }
    if args
        .get("import_doc_layers")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let target_doc_id = args
            .get("doc_id")
            .and_then(Value::as_str)
            .unwrap_or(&ctx.doc_id);
        let auto_parallax = args
            .get("auto_parallax")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let skip_empty = args
            .get("skip_empty_layers")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let skip_bg = args
            .get("skip_background_layer")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let include_ids: Vec<String> = args
            .get("import_layer_ids")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let exclude_ids: Vec<String> = args
            .get("exclude_layer_ids")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        type LayerMeta = (String, String, i64, f64, String, Option<String>);
        let (doc_w, doc_h, mut layers_meta): (u32, u32, Vec<LayerMeta>) = {
            let doc = ctx.workspace.document_mut(target_doc_id)?;
            let st = doc.state();
            let list = st
                .layers
                .values()
                .filter(|l| {
                    l.visible
                        && (include_ids.is_empty() || include_ids.contains(&l.id))
                        && !exclude_ids.contains(&l.id)
                })
                .map(|l| {
                    (
                        l.id.clone(),
                        l.name.clone(),
                        l.z_index,
                        l.opacity,
                        l.blend_mode.clone(),
                        l.parent_id.clone(),
                    )
                })
                .collect();
            (st.width, st.height, list)
        };
        layers_meta.sort_by_key(|l| l.2);
        if skip_bg && !layers_meta.is_empty() {
            layers_meta.remove(0);
        }
        let imported_ids: std::collections::HashSet<String> =
            layers_meta.iter().map(|l| l.0.clone()).collect();
        let total_l = layers_meta.len().max(1);
        let region = Bbox::new(0.0, 0.0, doc_w as f64, doc_h as f64);
        let auto_bleed_px = args
            .get("auto_bleed_px")
            .and_then(Value::as_u64)
            .unwrap_or(2)
            .min(16) as u32;
        for (idx, (lid, lname, lz, lopacity, lblend, lparent)) in layers_meta.into_iter().enumerate() {
            if let Ok((rw, rh, mut rgba)) = ctx
                .workspace
                .document_mut(target_doc_id)
                .and_then(|d| d.render_region_layer_rgba(region, lid.as_str()))
            {
                if skip_empty && rgba.chunks_exact(4).all(|px| px[3] == 0) {
                    continue;
                }
                if auto_bleed_px > 0 {
                    yanshi_animation::bleed_seam_padding(&mut rgba, rw, rh, auto_bleed_px);
                }
                let t = if total_l <= 1 {
                    0.5
                } else {
                    idx as f32 / (total_l - 1) as f32
                };
                let (depth, parallax) = if auto_parallax {
                    (-0.45 + t * 0.85, 0.45 + t * 0.85)
                } else {
                    (0.0, 1.0)
                };
                project.upsert_track(Track {
                    id: format!("layer_{lid}"),
                    name: lname,
                    parent_id: lparent
                        .filter(|pid| imported_ids.contains(pid))
                        .map(|pid| format!("layer_{pid}")),
                    z_index: (lz as i32) * 10 + idx as i32,
                    depth,
                    parallax_factor: parallax,
                    blend_mode: map_doc_blend_mode(&lblend),
                    exposure: ExposureMode::OnOnes,
                    transform: AnimTrack::constant(Transform2D {
                        opacity: (lopacity as f32).clamp(0.0, 1.0),
                        ..Transform2D::default()
                    }),
                    visible: true,
                    in_frame: None,
                    out_frame: None,
                    motion_path: None,
                    reveal_mask: None,
                    effects: LayerEffects::default(),
                    oscillate: None,
                    matte_track_id: None,
                    matte_inverted: false,
                    screen_space: false,
                    matte_feather_px: 0.0,
                    matte_mode: yanshi_animation::MatteMode::Alpha,
                    time_remap: None,
                    wind_warp: None,
                    content: TrackKind::BitmapRgba {
                        width: rw,
                        height: rh,
                        rgba_b64: encode_bitmap_png_b64(rw, rh, &rgba),
                        file_path: None,
                        source_layer_id: Some(lid.clone()),
                    },
                });
            }
        }
    }

    if let Some(cp_val) = args.get("camera_preset").filter(|v| !v.is_null()) {
        let preset = parse_camera_preset_arg(cp_val)?;
        project.camera = build_pv_camera(project.width, project.height, project.total_frames, preset);
    }

    if let Some(cam_kfs) = args.get("camera_keyframes").and_then(Value::as_array) {
        let p_fps = project.fps;
        let p_total = project.total_frames;
        let p_w = project.width as f32;
        let p_h = project.height as f32;
        for item in cam_kfs {
            if let Some(ko) = item.as_object() {
                let frame = parse_frame_flexible(ko.get("frame"), p_fps, p_total)?
                    .ok_or_else(|| err_detail!(InvalidArgument, "camera_keyframes 每项缺少 frame"))?;
                let easing = parse_easing(ko.get("easing"))?;
                apply_camera_keyframe_obj(&mut project.camera, ko, frame, easing, p_w, p_h);
            }
        }
    }

    store_put_project(doc_key.clone(), project);

    // 一步建场：支持在 create_animation 里直接传入 tracks 数组，一次 MCP 调用建完整部动画！
    if let Some(tracks_arr) = args.get("tracks").and_then(Value::as_array) {
        for item in tracks_arr {
            let Some(mut to) = item.as_object().cloned() else {
                return Err(err_detail!(InvalidArgument, "tracks 每项必须为 JSON 对象"));
            };
            if !to.contains_key("doc_id") {
                to.insert("doc_id".to_owned(), Value::String(doc_key.clone()));
            }
            write_add_animation_track(ctx, &Value::Object(to))?;
        }
    }

    // 支持在预设/工程之上直接应用 overrides（variables / post_process / track_patches）
    if let Some(ov) = args.get("overrides").and_then(Value::as_object) {
        if let Some(vars) = ov.get("variables").and_then(Value::as_object) {
            store_with_project_mut(&doc_key, |p| {
                for (k, v) in vars {
                    let s = match v {
                        Value::String(st) => st.clone(),
                        other => other.to_string(),
                    };
                    p.variables.insert(k.clone(), s);
                }
                p.apply_variables();
                Ok(())
            })?;
        }
        if let Some(pp_val) = ov.get("post_process").filter(|v| !v.is_null()) {
            let pp = parse_post_process(Some(pp_val))?;
            store_with_project_mut(&doc_key, |p| {
                p.post_process = pp;
                Ok(())
            })?;
        }
        if let Some(patches) = ov
            .get("track_patches")
            .or_else(|| ov.get("tracks"))
            .and_then(Value::as_array)
        {
            for item in patches {
                let mut to = item.as_object().cloned().ok_or_else(|| {
                    err_detail!(InvalidArgument, "overrides.track_patches 每项必须为 JSON 对象")
                })?;
                if !to.contains_key("doc_id") {
                    to.insert("doc_id".to_owned(), Value::String(doc_key.clone()));
                }
                write_add_animation_track(ctx, &Value::Object(to))?;
            }
        }
    }

    let final_proj = store_get_project(&doc_key).ok_or_else(|| {
        err_detail!(Degraded, format!("动画工程 {doc_key} 初始化状态异常"))
    })?;
    let mut out = project_summary_json(&doc_key, &final_proj, false);

    // 一步建场 + 审图：支持 preview_contact_sheet / smart_contact_sheet 直接返回内联联系表 PNG
    let want_smart = args
        .get("smart_contact_sheet")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let want_sheet = want_smart
        || args
            .get("preview_contact_sheet")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if want_sheet {
        let samples = args.get("samples").and_then(Value::as_u64).unwrap_or(6).clamp(2, 24) as u32;
        let cols = args.get("cols").and_then(Value::as_u64).unwrap_or(3).clamp(1, 8) as u32;
        let thumb_max_w = args
            .get("thumb_max_w")
            .and_then(Value::as_u64)
            .unwrap_or(240)
            .clamp(48, 640) as u32;
        let ((sw, sh, rgba), cache_hit) = store_with_engine_mut(&doc_key, |engine| {
            Ok(if want_smart {
                engine.render_smart_contact_sheet(samples, cols, thumb_max_w)
            } else {
                engine.render_contact_sheet(samples, cols, thumb_max_w)
            })
        })?;
        if let Some(png) = yanshi_render::png::encode_png_fast(sw, sh, &rgba) {
            out["preview_contact_sheet"] = json!({
                "smart": want_smart,
                "width": sw,
                "height": sh,
                "bytes": png.len(),
                "engine_cache_hit": cache_hit,
                "image_base64_png": encode_base64(&png),
            });
        }
    }

    // 一步建场 + 导出：支持在 create_animation 中直接传入 export_path 复用引擎缓存导出视频
    if let Some(raw_export_path) = args
        .get("export_path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let guarded = guarded_output_path(ctx, raw_export_path)?;
        let format = match args.get("export_format").and_then(Value::as_str) {
            Some("mp4" | "h264") => ExportFormat::Mp4H264,
            Some("hevc" | "h265" | "mp4_hevc_10bit" | "hevc_10bit") => ExportFormat::Mp4Hevc10Bit,
            Some("webp" | "animated_webp") => ExportFormat::AnimatedWebp,
            Some("webm" | "vp9_alpha") => ExportFormat::WebmVp9Alpha,
            Some("prores" | "mov") => ExportFormat::ProRes4444Alpha,
            Some("gif") => ExportFormat::Gif,
            Some("apng") => ExportFormat::Apng,
            Some("png_sequence" | "png") => ExportFormat::PngSequence,
            Some("otio" | "opentimelineio") => ExportFormat::OpenTimelineIo,
            Some("jianying" | "capcut" | "jy") => ExportFormat::JianYingDraft,
            _ => ExportFormat::from_path(&guarded),
        };
        let scale = args.get("scale").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.1, 2.0) as f32;
        let crf = args.get("crf").and_then(Value::as_u64).unwrap_or(18).clamp(0, 63) as u32;
        let mut cleanup_guard = DeleteTargetOnFailure::new(if format == ExportFormat::PngSequence {
            None
        } else {
            Some(guarded.clone())
        });
        let audio_tracks = parse_audio_tracks_arg(ctx, args)?;
        let (report, cache_hit) = store_with_engine_mut(&doc_key, |engine| {
            export_animation_with_audio(
                engine,
                &guarded,
                ExportOptions {
                    format,
                    scale,
                    crf,
                    fast_png: true,
                    ..Default::default()
                },
                &audio_tracks,
            )
            .map_err(|e| err_detail!(PreconditionFailed, format!("导出动画视频失败: {e}")))
        })?;
        cleanup_guard.disarm();
        let file_bytes = std::fs::metadata(&guarded).map(|m| m.len()).unwrap_or(0);
        out["export"] = json!({
            "path": guarded.to_string_lossy(),
            "format": format!("{:?}", report.format),
            "width": report.output_width,
            "height": report.output_height,
            "fps": report.fps,
            "frames_rendered": report.frames_rendered,
            "bytes": file_bytes,
            "engine_cache_hit": cache_hit,
        });
    }
    Ok(out)
}

/// 2. `add_animation_track`：向动画工程添加或替换轨道（支持元素组、水墨、骨骼、矢量变形、逐帧与直接捕获当前画布/图层）。
pub(super) fn write_add_animation_track(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let raw_args = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, raw_args);

    // 批量增改模式：单次调用同时批量更新多条轨道 + 可选 post_process / camera_keyframes
    if let Some(batch) = raw_args.get("tracks").and_then(Value::as_array) {
        for item in batch {
            let mut to = item.as_object().cloned().ok_or_else(|| {
                err_detail!(InvalidArgument, "tracks 批量数组每项必须为 JSON 对象")
            })?;
            if !to.contains_key("doc_id") {
                to.insert("doc_id".to_owned(), Value::String(doc_key.clone()));
            }
            write_add_animation_track(ctx, &Value::Object(to))?;
        }
        if let Some(pp_val) = raw_args.get("post_process").filter(|v| !v.is_null()) {
            let pp = parse_post_process(Some(pp_val))?;
            store_with_project_mut(&doc_key, |p| {
                p.post_process = pp;
                Ok(())
            })?;
        }
        if let Some(cam_kfs) = raw_args.get("camera_keyframes").and_then(Value::as_array) {
            store_with_project_mut(&doc_key, |p| {
                let fps = p.fps;
                let total = p.total_frames;
                for item in cam_kfs {
                    if let Some(ko) = item.as_object() {
                        if let Some(fr) = parse_frame_flexible(ko.get("frame"), fps, total)? {
                            let e = parse_easing(ko.get("easing"))?;
                            let pw = p.width as f32;
                            let ph = p.height as f32;
                            apply_camera_keyframe_obj(&mut p.camera, ko, fr, e, pw, ph);
                        }
                    }
                }
                Ok(())
            })?;
        }
        let final_proj = store_get_project(&doc_key)
            .ok_or_else(|| err_detail!(Degraded, format!("动画工程 {doc_key} 不存在")))?;
        return Ok(project_summary_json(&doc_key, &final_proj, false));
    }

    // 支持 `params: { ... }` 按 kind 隔离的子参数对象（与扁平参数无缝向后兼容，顶层键优先）
    let merged_map: Map<String, Value>;
    let args: &Map<String, Value> = if let Some(params_obj) = raw_args.get("params").and_then(Value::as_object) {
        let mut m = params_obj.clone();
        for (k, v) in raw_args {
            if k != "params" {
                m.insert(k.clone(), v.clone());
            }
        }
        merged_map = m;
        &merged_map
    } else {
        raw_args
    };

    let track_id = args
        .get("track_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| err_detail!(InvalidArgument, "缺少必填参数 track_id"))?
        .to_owned();

    // 快捷轨道克隆：传入 clone_from_track_id 一键复制已有轨道并支持时间偏移/变速/倒放/外推模式
    if let Some(src_id) = args
        .get("clone_from_track_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let new_name = args.get("name").and_then(Value::as_str);
        let time_offset = args.get("time_offset").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let time_scale = args.get("time_scale").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let reverse = args.get("reverse_keyframes").and_then(Value::as_bool).unwrap_or(false);
        let extrap = parse_extrapolation(args.get("extrapolation"))?;
        return store_with_project_mut(&doc_key, |proj| {
            let count = proj
                .clone_track(src_id, &track_id, new_name, time_offset, time_scale, reverse)
                .map_err(|e| err_detail!(InvalidArgument, e))?;
            if let Some(mode) = extrap {
                if let Some(t) = proj.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.transform.extrapolation = mode;
                }
            }
            if let Some(z) = args.get("z_index").and_then(Value::as_i64) {
                if let Some(t) = proj.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.z_index = z as i32;
                }
            }
            Ok(json!({
                "ok": true,
                "track_id": track_id,
                "cloned_from": src_id,
                "track_count": count,
            }))
        });
    }
    if args.get("remove").and_then(Value::as_bool).unwrap_or(false) {
        return store_with_project_mut(&doc_key, |proj| {
            let removed = proj.remove_track(&track_id);
            let mut sum = project_summary_json(&doc_key, proj, false);
            sum["removed"] = json!(removed);
            sum["removed_track_id"] = json!(track_id);
            Ok(sum)
        });
    }
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&track_id)
        .to_owned();
    let parent_bone_id = args
        .get("parent_bone_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let parent_id = args
        .get("parent_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|p| match parent_bone_id {
            Some(b) if !p.contains("::") => format!("{p}::{b}"),
            _ => p.to_owned(),
        });
    let z_index = args.get("z_index").and_then(Value::as_i64).unwrap_or(10) as i32;
    let depth = args.get("depth").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let parallax_factor = args
        .get("parallax_factor")
        .and_then(Value::as_f64)
        .unwrap_or(1.0) as f32;
    let blend_mode = parse_blend_mode(args.get("blend_mode").and_then(Value::as_str));
    let exposure = parse_exposure(args.get("exposure"));
    let visible = args.get("visible").and_then(Value::as_bool).unwrap_or(true);
    let (proj_w_for_tf, proj_h_for_tf, proj_fps_early, proj_total_early) = store_get_project(&doc_key)
        .map(|p| (p.width as f32, p.height as f32, p.fps, p.total_frames))
        .unwrap_or((640.0, 360.0, 24, 72));
    let mut initial_tf = parse_transform2d(
        args.get("transform"),
        Transform2D::default(),
        proj_w_for_tf,
        proj_h_for_tf,
    );

    let (proj_w, proj_h) = store_with_project_mut(&doc_key, |p| Ok((p.width, p.height)))?;

    // 支持直接捕获当前偃师文档的画布或单图层作为动画位图元素！
    let from_layer_id = args
        .get("from_layer_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let from_canvas = args
        .get("from_canvas")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let image_path = args
        .get("image_path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());

    let content = if let Some(img_path) = image_path {
        let parse_rect4 = |key: &str| -> Option<[f32; 4]> {
            args.get(key).and_then(Value::as_array).and_then(|arr| {
                if arr.len() >= 4 {
                    Some([
                        arr[0].as_f64()? as f32,
                        arr[1].as_f64()? as f32,
                        arr[2].as_f64()? as f32,
                        arr[3].as_f64()? as f32,
                    ])
                } else {
                    None
                }
            })
        };
        let crop_rect = parse_rect4("crop_rect");
        let dst_rect = parse_rect4("dst_rect");
        let remove_bg = args.get("remove_bg").and_then(|v| {
            if v.as_bool() == Some(true) {
                Some((30.0f32, 26.0f32, 1u32))
            } else if let Some(obj) = v.as_object() {
                if obj.get("enabled").and_then(Value::as_bool) == Some(false) {
                    None
                } else {
                    Some((
                        obj.get("threshold").and_then(Value::as_f64).unwrap_or(30.0) as f32,
                        obj.get("feather").and_then(Value::as_f64).unwrap_or(26.0) as f32,
                        obj.get("erode_px").and_then(Value::as_u64).unwrap_or(1).min(4) as u32,
                    ))
                }
            } else {
                None
            }
        });
        let (cw, ch) = store_get_project(&doc_key)
            .map(|p| (p.width, p.height))
            .unwrap_or((640, 360));
        let auto_bleed_px = args
            .get("auto_bleed_px")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(16) as u32;
        let (rw, rh, mut rgba) =
            load_image_track_rgba(ctx, img_path, cw, ch, crop_rect, dst_rect, remove_bg)?;
        if auto_bleed_px > 0 {
            yanshi_animation::bleed_seam_padding(&mut rgba, rw, rh, auto_bleed_px);
        }
        TrackKind::BitmapRgba {
            width: rw,
            height: rh,
            rgba_b64: encode_bitmap_png_b64(rw, rh, &rgba),
            file_path: Some(img_path.to_owned()),
            source_layer_id: None,
        }
    } else if from_layer_id.is_some() || from_canvas {
        let target_doc_id = if ctx.doc_id.is_empty() {
            doc_key.as_str()
        } else {
            ctx.doc_id.as_str()
        };
        let (doc_w, doc_h) = {
            let doc = ctx.workspace.document_mut(target_doc_id)?;
            (doc.state().width, doc.state().height)
        };
        let region = Bbox::new(0.0, 0.0, doc_w as f64, doc_h as f64);
        let auto_bleed_px = args
            .get("auto_bleed_px")
            .and_then(Value::as_u64)
            .unwrap_or(2)
            .min(16) as u32;
        let (mut rw, mut rh, mut rgba) = if let Some(lid) = from_layer_id {
            ctx.workspace
                .document_mut(target_doc_id)?
                .render_region_layer_rgba(region, lid)?
        } else {
            ctx.workspace
                .render_region_raw_active(target_doc_id, region, None)?
        };
        let has_explicit_tf = args.get("transform").map_or(false, |v| !v.is_null());
        let is_bone_locked = parent_bone_id.is_some()
            || parent_id.as_deref().map_or(false, |p| p.contains("::"));
        let auto_crop = args
            .get("auto_crop")
            .and_then(Value::as_bool)
            .unwrap_or(from_layer_id.is_some() && is_bone_locked && !has_explicit_tf);
        if auto_crop {
            let pad = auto_bleed_px.saturating_add(4);
            if let Some((x0, y0, cw, ch, cropped)) = crop_rgba_tight_bbox(&rgba, rw, rh, pad) {
                rw = cw;
                rh = ch;
                rgba = cropped;
                if !has_explicit_tf {
                    if is_bone_locked {
                        initial_tf.tx = -(cw as f32) * 0.5;
                        initial_tf.ty = -(ch as f32) * 0.5;
                    } else {
                        initial_tf.tx = x0 as f32;
                        initial_tf.ty = y0 as f32;
                    }
                    initial_tf.pivot_x = cw as f32 * 0.5;
                    initial_tf.pivot_y = ch as f32 * 0.5;
                }
            }
        }
        if auto_bleed_px > 0 {
            yanshi_animation::bleed_seam_padding(&mut rgba, rw, rh, auto_bleed_px);
        }
        TrackKind::BitmapRgba {
            width: rw,
            height: rh,
            rgba_b64: encode_bitmap_png_b64(rw, rh, &rgba),
            file_path: None,
            source_layer_id: from_layer_id.map(str::to_owned),
        }
    } else {
        let kind = args.get("kind").and_then(Value::as_str).unwrap_or("group");
        match kind {
            "cel_sheet" | "traditional_cel" => {
                let mut sheet_paths: Vec<String> = args
                    .get("sheet_paths")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                    .unwrap_or_default();
                if sheet_paths.is_empty() {
                    if let Some(sp) = args.get("sheet_path").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                        sheet_paths.push(sp.to_owned());
                    }
                }
                if sheet_paths.is_empty() {
                    return Err(err_detail!(InvalidArgument, "kind=cel_sheet 至少需要 sheet_path 或 sheet_paths"));
                }
                let cols = args.get("cols").and_then(Value::as_u64).unwrap_or(4).max(1) as u32;
                let rows = args.get("rows").and_then(Value::as_u64).unwrap_or(2).max(1) as u32;
                let slice_cfg = yanshi_animation::CelSheetSliceConfig {
                    cols,
                    rows,
                    white_thresh: args.get("white_thresh").and_then(Value::as_u64).unwrap_or(232).min(255) as u8,
                    max_sat: args.get("max_sat").and_then(Value::as_u64).unwrap_or(24).min(128) as u8,
                    sliver_area_max: args.get("sliver_area_max").and_then(Value::as_u64).unwrap_or(320) as usize,
                    defringe: args.get("defringe").and_then(Value::as_bool).unwrap_or(true),
                };

                let mut all_cels: Vec<yanshi_animation::AlignedCel> = Vec::new();
                for sp in &sheet_paths {
                    let safe = guarded_output_path(ctx, sp)?;
                    let bytes = std::fs::read(&safe).map_err(|e| {
                        err_detail!(InvalidArgument, format!("读取 sheet_path 失败 ({}): {e}", safe.display()))
                    })?;
                    let (sw, sh, srgba) = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                        yanshi_render::png::decode_png(&bytes).ok_or_else(|| {
                            err_detail!(InvalidArgument, format!("PNG 解码失败: {}", safe.display()))
                        })?
                    } else {
                        let loaded = yanshi_animation::load_image_rgba(&safe.to_string_lossy())
                            .map_err(|e| err_detail!(InvalidArgument, format!("加载原画表失败: {e}")))?;
                        (loaded.width, loaded.height, loaded.pixels.clone())
                    };
                    all_cels.extend(yanshi_animation::slice_cel_sheet_rgba(&srgba, sw, sh, &slice_cfg));
                }
                if all_cels.is_empty() {
                    return Err(err_detail!(InvalidArgument, "从原画表未提取到有效赛璐珞"));
                }

                let (bg_w, bg_h, bg_rgba) = if let Some(bp) = args
                    .get("background_path")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    let safe = guarded_output_path(ctx, bp)?;
                    let bytes = std::fs::read(&safe).map_err(|e| {
                        err_detail!(InvalidArgument, format!("读取 background_path 失败 ({}): {e}", safe.display()))
                    })?;
                    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                        yanshi_render::png::decode_png(&bytes).ok_or_else(|| {
                            err_detail!(InvalidArgument, format!("background_path PNG 解码失败: {}", safe.display()))
                        })?
                    } else {
                        let loaded = yanshi_animation::load_image_rgba(&safe.to_string_lossy())
                            .map_err(|e| err_detail!(InvalidArgument, format!("加载背景板失败: {e}")))?;
                        (loaded.width, loaded.height, loaded.pixels.clone())
                    }
                } else {
                    (proj_w, proj_h, vec![255u8; (proj_w * proj_h * 4) as usize])
                };

                let entries: Vec<yanshi_animation::XSheetEntry> = match args.get("xsheet") {
                    Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                        err_detail!(InvalidArgument, format!("解析 xsheet 失败: {e}"))
                    })?,
                    None => {
                        let cycle: Vec<usize> = args
                            .get("cel_cycle")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_u64).map(|u| u as usize).collect())
                            .filter(|v: &Vec<usize>| !v.is_empty())
                            .unwrap_or_else(|| (0..all_cels.len()).collect());
                        let hold = args.get("hold").and_then(Value::as_u64).unwrap_or(2).max(1) as u32;
                        let auto_flip_x = args.get("auto_flip_x").and_then(Value::as_bool).unwrap_or(false);
                        let waypoints: Vec<(f32, f32, f32)> = args
                            .get("waypoints")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|pt| {
                                        let a = pt.as_array()?;
                                        if a.len() >= 3 {
                                            Some((a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32))
                                        } else {
                                            None
                                        }
                                    })
                                    .collect()
                            })
                            .filter(|v: &Vec<(f32, f32, f32)>| !v.is_empty())
                            .unwrap_or_else(|| vec![
                                (bg_w as f32 * 0.25, bg_h as f32 * 0.85, 0.9),
                                (bg_w as f32 * 0.75, bg_h as f32 * 0.85, 0.9),
                            ]);
                        yanshi_animation::build_xsheet_waypoints(&cycle, hold, &waypoints, auto_flip_x)
                    }
                };
                if let Some(cp) = args
                    .get("contact_sheet_path")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    let safe_cp = guarded_output_path(ctx, cp)?;
                    let (cw, ch, crgba) = yanshi_animation::render_cel_contact_sheet(&all_cels, cols, 180);
                    if let Some(png) = yanshi_render::png::encode_png_fast(cw, ch, &crgba) {
                        let _ = std::fs::write(&safe_cp, png);
                    }
                }
                let mut copts = yanshi_animation::CelCompositeOptions::default();
                if let Some(v) = args.get("shadow_opacity").and_then(Value::as_f64) {
                    copts.shadow_opacity = (v as f32).clamp(0.0, 0.85);
                }
                if let Some(v) = args.get("shadow_dx_ratio").and_then(Value::as_f64) {
                    copts.shadow_dx_ratio = (v as f32).clamp(-0.5, 0.5);
                }
                if let Some(v) = args.get("env_tint_strength").and_then(Value::as_f64) {
                    copts.env_tint_strength = (v as f32).clamp(0.0, 0.45);
                }
                if let Some(v) = args.get("auto_env_tint").and_then(Value::as_bool) {
                    copts.auto_env_tint = v;
                }
                if let Some(v) = args.get("depth_haze_strength").and_then(Value::as_f64) {
                    copts.depth_haze_strength = (v as f32).clamp(0.0, 0.45);
                }
                if let Some(v) = args.get("glide_between_entries").and_then(Value::as_bool) {
                    copts.glide_between_entries = v;
                }
                if let Some(v) = args.get("max_glide_hold").and_then(Value::as_u64) {
                    copts.max_glide_hold = (v as u32).max(1);
                }
                if let Some(v) = args.get("cel_brightness").and_then(Value::as_f64) {
                    copts.cel_brightness = (v as f32).clamp(0.4, 1.4);
                }
                if let Some(v) = args.get("rim_light_strength").and_then(Value::as_f64) {
                    copts.rim_light_strength = (v as f32).clamp(0.0, 0.65);
                }
                if let Some(v) = args.get("rim_light_dir_x").and_then(Value::as_f64) {
                    copts.rim_light_dir_x = v as f32;
                }
                if let Some(arr) = args.get("rim_light_rgb").and_then(Value::as_array) {
                    if arr.len() >= 3 {
                        copts.rim_light_rgb = [
                            arr[0].as_u64().unwrap_or(255).min(255) as u8,
                            arr[1].as_u64().unwrap_or(224).min(255) as u8,
                            arr[2].as_u64().unwrap_or(152).min(255) as u8,
                        ];
                    }
                }
                if let Some(v) = args.get("film_grain_strength").and_then(Value::as_f64) {
                    copts.film_grain_strength = (v as f32).clamp(0.0, 0.08);
                }
                if let Some(v) = args.get("halation_strength").and_then(Value::as_f64) {
                    copts.halation_strength = (v as f32).clamp(0.0, 0.35);
                }
                if let Some(v) = args.get("living_hold_breathe").and_then(Value::as_f64) {
                    copts.living_hold_breathe = (v as f32).clamp(0.0, 0.025);
                }
                if let Some(v) = args.get("inbetween_frames").and_then(Value::as_u64) {
                    copts.inbetween_frames = (v as u32).min(4);
                }
                if let Some(v) = args.get("bounce_light_strength").and_then(Value::as_f64) {
                    copts.bounce_light_strength = (v as f32).clamp(0.0, 0.35);
                }
                if let Some(arr) = args.get("bounce_light_rgb").and_then(Value::as_array) {
                    if arr.len() >= 3 {
                        copts.bounce_light_rgb = [
                            arr[0].as_u64().unwrap_or(168).min(255) as u8,
                            arr[1].as_u64().unwrap_or(208).min(255) as u8,
                            arr[2].as_u64().unwrap_or(96).min(255) as u8,
                        ];
                    }
                }
                if let Some(v) = args.get("ink_soften_strength").and_then(Value::as_f64) {
                    copts.ink_soften_strength = (v as f32).clamp(0.0, 0.45);
                }
                if let Some(v) = args.get("ground_grass_feather_px").and_then(Value::as_f64) {
                    copts.ground_grass_feather_px = (v as f32).clamp(0.0, 24.0);
                }
                if let Some(arr) = args.get("shadow_tint_rgb").and_then(Value::as_array) {
                    if arr.len() >= 3 {
                        copts.shadow_tint_rgb = [
                            arr[0].as_u64().unwrap_or(32).min(255) as u8,
                            arr[1].as_u64().unwrap_or(56).min(255) as u8,
                            arr[2].as_u64().unwrap_or(38).min(255) as u8,
                        ];
                    }
                }
                if let Some(arr) = args.get("spatial_brightness_x").and_then(Value::as_array) {
                    if arr.len() >= 4 {
                        copts.spatial_brightness_x = Some([
                            arr[0].as_f64().unwrap_or(0.0) as f32,
                            arr[1].as_f64().unwrap_or(1.0) as f32,
                            arr[2].as_f64().unwrap_or(1280.0) as f32,
                            arr[3].as_f64().unwrap_or(1.0) as f32,
                        ]);
                    }
                }

                // 解析多平面摄影台与前景 BOOK 遮挡层参数
                let fg_book_owned: Option<(u32, u32, Vec<u8>)> = if let Some(fp) = args
                    .get("fg_book_path")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    let safe_fg = guarded_output_path(ctx, fp)?;
                    let bytes = std::fs::read(&safe_fg).map_err(|e| {
                        err_detail!(InvalidArgument, format!("读取 fg_book_path 失败 ({}): {e}", safe_fg.display()))
                    })?;
                    let (fw, fh, mut frgba) = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                        yanshi_render::png::decode_png(&bytes).ok_or_else(|| {
                            err_detail!(InvalidArgument, format!("fg_book_path PNG 解码失败: {}", safe_fg.display()))
                        })?
                    } else {
                        let loaded = yanshi_animation::load_image_rgba(&safe_fg.to_string_lossy())
                            .map_err(|e| err_detail!(InvalidArgument, format!("加载前景 BOOK 失败: {e}")))?;
                        (loaded.width, loaded.height, loaded.pixels.clone())
                    };
                    if args.get("fg_book_key_white").and_then(Value::as_bool).unwrap_or(false) {
                        frgba = yanshi_animation::key_white_bg_rgba(
                            &frgba,
                            fw,
                            fh,
                            slice_cfg.white_thresh,
                            slice_cfg.max_sat,
                            slice_cfg.defringe,
                        );
                    }
                    Some((fw, fh, frgba))
                } else {
                    None
                };

                let mut cam = yanshi_animation::CelMultiplaneCamera::default();
                if let Some(arr) = args.get("bg_pan_x").and_then(Value::as_array) {
                    if arr.len() >= 2 {
                        cam.bg_pan_start_x = arr[0].as_f64().unwrap_or(0.0) as f32;
                        cam.bg_pan_end_x = arr[1].as_f64().unwrap_or(0.0) as f32;
                    }
                }
                if let Some(arr) = args.get("bg_pan_y").and_then(Value::as_array) {
                    if arr.len() >= 2 {
                        cam.bg_pan_start_y = arr[0].as_f64().unwrap_or(0.0) as f32;
                        cam.bg_pan_end_y = arr[1].as_f64().unwrap_or(0.0) as f32;
                    }
                }
                if let Some(arr) = args.get("bg_zoom").and_then(Value::as_array) {
                    if arr.len() >= 2 {
                        cam.bg_zoom_start = (arr[0].as_f64().unwrap_or(1.0) as f32).clamp(0.5, 3.0);
                        cam.bg_zoom_end = (arr[1].as_f64().unwrap_or(1.0) as f32).clamp(0.5, 3.0);
                    }
                }
                if let Some(arr) = args.get("zoom_anchor").and_then(Value::as_array) {
                    if arr.len() >= 2 {
                        cam.zoom_anchor_x = (arr[0].as_f64().unwrap_or(0.5) as f32).clamp(0.0, 1.0);
                        cam.zoom_anchor_y = (arr[1].as_f64().unwrap_or(0.5) as f32).clamp(0.0, 1.0);
                    }
                }
                if let Some(v) = args.get("lock_cel_to_zoom").and_then(Value::as_bool) {
                    cam.lock_cel_to_zoom = v;
                }
                if let Some(v) = args.get("fg_book_parallax").and_then(Value::as_f64) {
                    cam.fg_book_parallax = (v as f32).clamp(0.0, 4.0);
                }
                if let Some(v) = args.get("fg_book_tile_x").and_then(Value::as_bool) {
                    cam.fg_book_tile_x = v;
                }
                if let Some(v) = args.get("fg_book_y_offset").and_then(Value::as_f64) {
                    cam.fg_book_y_offset = v as f32;
                }
                if let Some(v) = args.get("fg_book_drift_x").and_then(Value::as_f64) {
                    cam.fg_book_drift_x = v as f32;
                }
                if let Some(v) = args.get("fg_book_wind_sway_amp").and_then(Value::as_f64) {
                    cam.fg_book_wind_sway_amp = (v as f32).clamp(0.0, 40.0);
                }
                if let Some(v) = args.get("fg_book_wind_sway_freq").and_then(Value::as_f64) {
                    cam.fg_book_wind_sway_freq = (v as f32).clamp(0.1, 12.0);
                }
                if let Some(v) = args.get("camera_ease").and_then(Value::as_bool) {
                    cam.camera_ease = v;
                }
                if let Some(v) = args
                    .get("particle_count")
                    .or_else(|| args.get("dandelion_count"))
                    .and_then(Value::as_u64)
                {
                    cam.dandelion_count = (v as usize).min(120);
                }
                if let Some(arr) = args.get("particle_rgb").and_then(Value::as_array) {
                    if arr.len() >= 3 {
                        cam.particle_rgb = [
                            arr[0].as_u64().unwrap_or(255).min(255) as u8,
                            arr[1].as_u64().unwrap_or(250).min(255) as u8,
                            arr[2].as_u64().unwrap_or(232).min(255) as u8,
                        ];
                    }
                }
                if let Some(v) = args.get("particle_vx").and_then(Value::as_f64) {
                    cam.particle_vx = (v as f32).clamp(-600.0, 600.0);
                }
                if let Some(v) = args.get("particle_vy").and_then(Value::as_f64) {
                    cam.particle_vy = (v as f32).clamp(-600.0, 600.0);
                }

                // 可选 B 层独立赛璐珞道具轨道（如独立飞舞的草帽）
                let mut prop_tracks: Vec<yanshi_animation::CelPropTrack> = Vec::new();
                if let Some(pp) = args
                    .get("prop_sheet_path")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    let safe_pp = guarded_output_path(ctx, pp)?;
                    let bytes = std::fs::read(&safe_pp).map_err(|e| {
                        err_detail!(InvalidArgument, format!("读取 prop_sheet_path 失败 ({}): {e}", safe_pp.display()))
                    })?;
                    let (pw, ph, prgba) = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                        yanshi_render::png::decode_png(&bytes).ok_or_else(|| {
                            err_detail!(InvalidArgument, format!("prop_sheet_path PNG 解码失败: {}", safe_pp.display()))
                        })?
                    } else {
                        let loaded = yanshi_animation::load_image_rgba(&safe_pp.to_string_lossy())
                            .map_err(|e| err_detail!(InvalidArgument, format!("加载道具原画表失败: {e}")))?;
                        (loaded.width, loaded.height, loaded.pixels.clone())
                    };
                    let prop_slice_cfg = yanshi_animation::CelSheetSliceConfig {
                        cols: args.get("prop_cols").and_then(Value::as_u64).unwrap_or(4).max(1) as u32,
                        rows: args.get("prop_rows").and_then(Value::as_u64).unwrap_or(1).max(1) as u32,
                        white_thresh: slice_cfg.white_thresh,
                        max_sat: slice_cfg.max_sat,
                        sliver_area_max: slice_cfg.sliver_area_max,
                        defringe: slice_cfg.defringe,
                    };
                    let prop_cels = yanshi_animation::slice_cel_sheet_rgba(&prgba, pw, ph, &prop_slice_cfg);
                    let prop_kfs: Vec<yanshi_animation::CelPropKeyframe> = match args.get("prop_keyframes") {
                        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                            err_detail!(InvalidArgument, format!("解析 prop_keyframes 失败: {e}"))
                        })?,
                        None => Vec::new(),
                    };
                    if !prop_cels.is_empty() && !prop_kfs.is_empty() {
                        prop_tracks.push(yanshi_animation::CelPropTrack {
                            cels: prop_cels,
                            keyframes: prop_kfs,
                            ground_shadow_y: args.get("prop_ground_shadow_y").and_then(Value::as_f64).map(|v| v as f32),
                        });
                    }
                }

                if let Some(arr) = args.get("extra_prop_tracks").and_then(Value::as_array) {
                    for item in arr {
                        let Some(pp) = item.get("sheet_path").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
                            continue;
                        };
                        let safe_pp = guarded_output_path(ctx, pp)?;
                        let bytes = std::fs::read(&safe_pp).map_err(|e| {
                            err_detail!(InvalidArgument, format!("读取 extra_prop_tracks.sheet_path 失败 ({}): {e}", safe_pp.display()))
                        })?;
                        let (pw, ph, prgba) = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                            yanshi_render::png::decode_png(&bytes).ok_or_else(|| {
                                err_detail!(InvalidArgument, format!("extra_prop_tracks PNG 解码失败: {}", safe_pp.display()))
                            })?
                        } else {
                            let loaded = yanshi_animation::load_image_rgba(&safe_pp.to_string_lossy())
                                .map_err(|e| err_detail!(InvalidArgument, format!("加载附加赛璐珞表失败: {e}")))?;
                            (loaded.width, loaded.height, loaded.pixels.clone())
                        };
                        let pcfg = yanshi_animation::CelSheetSliceConfig {
                            cols: item.get("cols").and_then(Value::as_u64).unwrap_or(4).max(1) as u32,
                            rows: item.get("rows").and_then(Value::as_u64).unwrap_or(2).max(1) as u32,
                            white_thresh: slice_cfg.white_thresh,
                            max_sat: slice_cfg.max_sat,
                            sliver_area_max: slice_cfg.sliver_area_max,
                            defringe: slice_cfg.defringe,
                        };
                        let pcels = yanshi_animation::slice_cel_sheet_rgba(&prgba, pw, ph, &pcfg);
                        let pkfs: Vec<yanshi_animation::CelPropKeyframe> = match item.get("keyframes") {
                            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                                err_detail!(InvalidArgument, format!("解析 extra_prop_tracks.keyframes 失败: {e}"))
                            })?,
                            None => Vec::new(),
                        };
                        if !pcels.is_empty() && !pkfs.is_empty() {
                            prop_tracks.push(yanshi_animation::CelPropTrack {
                                cels: pcels,
                                keyframes: pkfs,
                                ground_shadow_y: item.get("ground_shadow_y").and_then(Value::as_f64).map(|v| v as f32),
                            });
                        }
                    }
                }

                // 完整多平面赛璐珞摄影台并行渲染（BG + A-Cel + B-Cel + BOOK + 35mm 胶片实拍质感）
                let fg_ref = fg_book_owned.as_ref().map(|(fw, fh, data)| (data.as_slice(), *fw, *fh));
                let dedup = yanshi_animation::render_multiplane_scene(
                    &bg_rgba,
                    bg_w,
                    bg_h,
                    proj_w,
                    proj_h,
                    &all_cels,
                    &entries,
                    &copts,
                    &prop_tracks,
                    fg_ref,
                    &cam,
                );
                let seq_dir = std::env::temp_dir().join(format!(
                    "yanshi_cel_{}_{}",
                    doc_key.replace(['/', '\\', ' '], "_"),
                    track_id.replace(['/', '\\', ' '], "_")
                ));
                let _ = std::fs::remove_dir_all(&seq_dir);
                std::fs::create_dir_all(&seq_dir).map_err(|e| {
                    err_detail!(Degraded, format!("创建 cel_sheet 缓存目录失败: {e}"))
                })?;

                let n_unique = dedup.unique_frames.len();
                let mut unique_paths: Vec<Option<String>> = vec![None; n_unique];
                let threads = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
                    .min(n_unique.max(1));
                let chunk = (n_unique + threads - 1) / threads.max(1);
                let mut encode_err: Option<String> = None;
                std::thread::scope(|s| {
                    let mut handles = Vec::new();
                    for (ci, slot_slice) in unique_paths.chunks_mut(chunk.max(1)).enumerate() {
                        let start = ci * chunk.max(1);
                        let frames_ref = &dedup.unique_frames;
                        let dir_ref = &seq_dir;
                        handles.push(s.spawn(move || -> std::result::Result<(), String> {
                            for (off, slot) in slot_slice.iter_mut().enumerate() {
                                let ui = start + off;
                                let fp = dir_ref.join(format!("u_{ui:04}.png"));
                                let png = yanshi_render::png::encode_png_fast(proj_w, proj_h, &frames_ref[ui])
                                    .ok_or_else(|| "cel_sheet PNG 编码失败".to_string())?;
                                std::fs::write(&fp, png).map_err(|e| format!("写入 cel_sheet 帧失败: {e}"))?;
                                *slot = Some(fp.to_string_lossy().into_owned());
                            }
                            Ok(())
                        }));
                    }
                    for h in handles {
                        if let Ok(Err(e)) = h.join() {
                            encode_err = Some(e);
                        }
                    }
                });
                if let Some(e) = encode_err {
                    return Err(err_detail!(Degraded, e));
                }
                let unique_paths: Vec<String> = unique_paths.into_iter().map(Option::unwrap).collect();
                let out_paths: Vec<String> = dedup
                    .timeline_indices
                    .iter()
                    .map(|&ui| unique_paths[ui].clone())
                    .collect();

                let loop_mode = match args.get("loop_mode").and_then(Value::as_str).unwrap_or("hold_last") {
                    "loop" => LoopMode::Loop,
                    "ping_pong" | "pingpong" => LoopMode::PingPong,
                    _ => LoopMode::HoldLast,
                };
                TrackKind::BitmapSequence {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    frames_dir: None,
                    frame_paths: out_paths,
                    hold: 1,
                    loop_mode,
                    start_frame_offset: 0,
                    time_remap: None,
                }
            }
            "motion_bridge" | "sprite_bridge" => {
                let raw_paths: Vec<String> = args
                    .get("frame_paths")
                    .or_else(|| args.get("paths"))
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                    .unwrap_or_default();
                if raw_paths.len() < 2 {
                    return Err(err_detail!(
                        InvalidArgument,
                        "kind=motion_bridge 至少需要 2 张关键帧路径（frame_paths 或 paths）"
                    ));
                }
                let mut loaded_kfs: Vec<(u32, u32, Vec<u8>)> = Vec::with_capacity(raw_paths.len());
                for rp in &raw_paths {
                    let safe = guarded_output_path(ctx, rp)?;
                    let bytes = std::fs::read(&safe).map_err(|e| {
                        err_detail!(InvalidArgument, format!("读取关键帧失败 ({}): {e}", safe.display()))
                    })?;
                    let (fw, fh, frgba) = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                        yanshi_render::png::decode_png(&bytes).ok_or_else(|| {
                            err_detail!(InvalidArgument, format!("PNG 解码失败: {}", safe.display()))
                        })?
                    } else {
                        let loaded = yanshi_animation::load_image_rgba(&safe.to_string_lossy())
                            .map_err(|e| err_detail!(InvalidArgument, format!("加载关键帧失败: {e}")))?;
                        (loaded.width, loaded.height, loaded.pixels.clone())
                    };
                    loaded_kfs.push((fw, fh, frgba));
                }
                let (w, h) = (loaded_kfs[0].0, loaded_kfs[0].1);
                if loaded_kfs.iter().any(|(fw, fh, _)| *fw != w || *fh != h) {
                    return Err(err_detail!(
                        InvalidArgument,
                        "motion_bridge 要求所有关键帧尺寸一致"
                    ));
                }

                let bg_rgba: Vec<u8> = if let Some(bp) = args
                    .get("background_path")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    let safe = guarded_output_path(ctx, bp)?;
                    let bytes = std::fs::read(&safe).map_err(|e| {
                        err_detail!(InvalidArgument, format!("读取 background_path 失败 ({}): {e}", safe.display()))
                    })?;
                    let (bw, bh, brgba) = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                        yanshi_render::png::decode_png(&bytes).ok_or_else(|| {
                            err_detail!(InvalidArgument, format!("background_path PNG 解码失败: {}", safe.display()))
                        })?
                    } else {
                        let loaded = yanshi_animation::load_image_rgba(&safe.to_string_lossy())
                            .map_err(|e| err_detail!(InvalidArgument, format!("加载 background_path 失败: {e}")))?;
                        (loaded.width, loaded.height, loaded.pixels.clone())
                    };
                    if bw != w || bh != h {
                        return Err(err_detail!(
                            InvalidArgument,
                            format!("background_path 尺寸 ({bw}x{bh}) 与关键帧 ({w}x{h}) 不一致")
                        ));
                    }
                    brgba
                } else {
                    let slices: Vec<&[u8]> = loaded_kfs.iter().map(|(_, _, px)| px.as_slice()).collect();
                    yanshi_animation::estimate_clean_background(&slices, w, h).ok_or_else(|| {
                        err_detail!(InvalidArgument, "自动估算干净空背景失败")
                    })?
                };

                let mut cfg = yanshi_animation::MotionBridgeConfig::default();
                if let Some(v) = args.get("diff_thresh").and_then(Value::as_f64) {
                    cfg.diff_thresh = (v as f32).clamp(2.0, 120.0);
                }
                if let Some(v) = args.get("feather_px").and_then(Value::as_u64) {
                    cfg.feather_px = (v as u32).min(6);
                }
                if let Some(v) = args.get("min_component_area").and_then(Value::as_u64) {
                    cfg.min_component_area = (v as usize).max(16);
                }
                if let Some(v) = args.get("max_components").and_then(Value::as_u64) {
                    cfg.max_components = (v as usize).clamp(1, 8);
                }
                if let Some(v) = args.get("n_between").and_then(Value::as_u64) {
                    cfg.n_between = (v as usize).min(120);
                }
                if let Some(v) = args.get("stride_bob_px").and_then(Value::as_f64) {
                    cfg.stride_bob_px = (v as f32).clamp(0.0, 48.0);
                }
                if let Some(v) = args.get("lean_deg").and_then(Value::as_f64) {
                    cfg.lean_deg = (v as f32).clamp(-25.0, 25.0);
                }
                if let Some(s) = args.get("transition_mode").and_then(Value::as_str) {
                    cfg.blend_mode = match s {
                        "smear_handoff" | "smear" => yanshi_animation::TransitionBlendMode::SmearHandoff,
                        "stepped_cel" | "stepped" => yanshi_animation::TransitionBlendMode::SteppedCel,
                        "linear" => yanshi_animation::TransitionBlendMode::Linear,
                        _ => yanshi_animation::TransitionBlendMode::OpaqueSigmoid,
                    };
                }
                if let Some(s) = args.get("anchor_mode").and_then(Value::as_str) {
                    cfg.anchor_mode = match s {
                        "centroid" => yanshi_animation::AnchorMode::Centroid,
                        _ => yanshi_animation::AnchorMode::BottomCenter,
                    };
                }

                let slices: Vec<&[u8]> = loaded_kfs.iter().map(|(_, _, px)| px.as_slice()).collect();
                let bridged = yanshi_animation::build_sprite_bridge_sequence(&bg_rgba, w, h, &slices, &cfg);
                let hold_start = args.get("hold_start_frames").and_then(Value::as_u64).unwrap_or(0).min(120) as usize;
                let hold_end = args.get("hold_end_frames").and_then(Value::as_u64).unwrap_or(0).min(120) as usize;

                let seq_dir = std::env::temp_dir().join(format!(
                    "yanshi_mb_{}_{}",
                    doc_key.replace(['/', '\\', ' '], "_"),
                    track_id.replace(['/', '\\', ' '], "_")
                ));
                let _ = std::fs::remove_dir_all(&seq_dir);
                std::fs::create_dir_all(&seq_dir).map_err(|e| {
                    err_detail!(Degraded, format!("创建 motion_bridge 缓存目录失败: {e}"))
                })?;

                let mut out_paths: Vec<String> = Vec::with_capacity(hold_start + bridged.len() + hold_end);
                let mut written_files: Vec<String> = Vec::with_capacity(bridged.len());
                for (fi, frame_rgba) in bridged.iter().enumerate() {
                    let fp = seq_dir.join(format!("f_{fi:04}.png"));
                    let png = yanshi_render::png::encode_png_fast(w, h, frame_rgba).ok_or_else(|| {
                        err_detail!(Degraded, "motion_bridge PNG 编码失败")
                    })?;
                    std::fs::write(&fp, png).map_err(|e| {
                        err_detail!(Degraded, format!("写入 motion_bridge 帧失败: {e}"))
                    })?;
                    written_files.push(fp.to_string_lossy().into_owned());
                }
                if let Some(first) = written_files.first() {
                    for _ in 0..hold_start {
                        out_paths.push(first.clone());
                    }
                }
                out_paths.extend(written_files.iter().cloned());
                if let Some(last) = written_files.last() {
                    for _ in 0..hold_end {
                        out_paths.push(last.clone());
                    }
                }

                let loop_mode = match args.get("loop_mode").and_then(Value::as_str).unwrap_or("hold_last") {
                    "loop" => LoopMode::Loop,
                    "ping_pong" | "pingpong" => LoopMode::PingPong,
                    _ => LoopMode::HoldLast,
                };
                TrackKind::BitmapSequence {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    frames_dir: None,
                    frame_paths: out_paths,
                    hold: 1,
                    loop_mode,
                    start_frame_offset: 0,
                    time_remap: None,
                }
            }
            "bitmap_sequence" | "image_sequence" => {
                let frames_dir = args
                    .get("frames_dir")
                    .or_else(|| args.get("dir_path"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let frame_paths: Vec<String> = args
                    .get("frame_paths")
                    .or_else(|| args.get("paths"))
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                    .unwrap_or_default();
                let hold = args.get("hold").and_then(Value::as_u64).unwrap_or(1).max(1) as u32;
                let start_frame_offset = args.get("start_frame_offset").and_then(Value::as_u64).unwrap_or(0) as u32;
                let loop_mode = match args.get("loop_mode").and_then(Value::as_str).unwrap_or("loop") {
                    "hold" | "hold_last" => LoopMode::HoldLast,
                    "ping_pong" | "pingpong" => LoopMode::PingPong,
                    _ => LoopMode::Loop,
                };
                TrackKind::BitmapSequence {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    frames_dir,
                    frame_paths,
                    hold,
                    loop_mode,
                    start_frame_offset,
                    time_remap: args
                        .get("time_remap")
                        .filter(|v| v.is_object())
                        .map(|v| serde_json::from_value::<AnimTrack<f32>>(v.clone()))
                        .transpose()
                        .map_err(|e| err_detail!(InvalidArgument, format!("解析 time_remap 失败: {e}")))?,
                }
            }
            "video_clip" | "video" => {
                let path = args
                    .get("video_path")
                    .or_else(|| args.get("path"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let trim_in_sec = args
                    .get("trim_in_sec")
                    .or_else(|| args.get("trim_start_sec"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32;
                let speed = args.get("speed").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.05, 8.0) as f32;
                let source_fps = args.get("source_fps").and_then(Value::as_u64).map(|v| v as u32);
                let loop_mode = match args.get("loop_mode").and_then(Value::as_str).unwrap_or("loop") {
                    "hold" | "hold_last" => LoopMode::HoldLast,
                    "ping_pong" | "pingpong" => LoopMode::PingPong,
                    _ => LoopMode::Loop,
                };
                TrackKind::VideoClip {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    path,
                    trim_in_sec,
                    speed,
                    loop_mode,
                    source_fps,
                    time_remap: args
                        .get("time_remap")
                        .filter(|v| v.is_object())
                        .map(|v| serde_json::from_value::<AnimTrack<f32>>(v.clone()))
                        .transpose()
                        .map_err(|e| err_detail!(InvalidArgument, format!("解析 time_remap 失败: {e}")))?,
                }
            }
            "slot_switch" | "switch" => {
                let slots: std::collections::BTreeMap<String, SlotAsset> = match args.get("slots").filter(|v| !v.is_null()) {
                    Some(Value::Array(arr)) => {
                        let mut map = std::collections::BTreeMap::new();
                        for (i, item) in arr.iter().enumerate() {
                            let obj = item.as_object().ok_or_else(|| {
                                err_detail!(InvalidArgument, format!("slots[{i}] 必须为对象"))
                            })?;
                            let name = obj
                                .get("name")
                                .or_else(|| obj.get("id"))
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .ok_or_else(|| {
                                    err_detail!(InvalidArgument, format!("slots[{i}] 缺少 name 字段"))
                                })?
                                .to_owned();
                            let mut norm = obj.clone();
                            if !norm.contains_key("asset_kind") {
                                if norm.contains_key("shapes") {
                                    norm.insert("asset_kind".to_owned(), Value::String("shapes".to_owned()));
                                } else {
                                    norm.insert("asset_kind".to_owned(), Value::String("bitmap".to_owned()));
                                }
                            }
                            let asset: SlotAsset = serde_json::from_value(Value::Object(norm)).map_err(|e| {
                                err_detail!(InvalidArgument, format!("slots[{i}] (`{name}`) 解析失败: {e}"))
                            })?;
                            map.insert(name, asset);
                        }
                        map
                    }
                    Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                        err_detail!(InvalidArgument, format!("slots 解析失败: {e}（支持对象映射或 [{{name, ...}}] 数组）"))
                    })?,
                    None => std::collections::BTreeMap::new(),
                };
                let cues: Vec<SlotCue> = match args.get("cues").filter(|v| !v.is_null()) {
                    Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                        err_detail!(InvalidArgument, format!("cues 解析失败: {e}"))
                    })?,
                    None => Vec::new(),
                };
                let default_slot = args.get("default_slot").and_then(Value::as_str).map(str::to_owned);
                TrackKind::SlotSwitch {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    slots,
                    cues,
                    default_slot,
                }
            }
            "precomp" => {
                let sub_val = args
                    .get("project")
                    .ok_or_else(|| err_detail!(InvalidArgument, "precomp 轨道缺少 project 对象"))?;
                let sub_proj: AnimationProject = serde_json::from_value(sub_val.clone())
                    .map_err(|e| err_detail!(InvalidArgument, format!("解析 precomp.project 失败: {e}")))?;
                let time_offset = args
                    .get("time_offset_frames")
                    .or_else(|| args.get("time_offset"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32;
                let time_scale = args.get("time_scale").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                let clip_rect = args.get("clip_rect").and_then(Value::as_array).and_then(|a| {
                    if a.len() == 4 {
                        Some([
                            a[0].as_f64()? as f32,
                            a[1].as_f64()? as f32,
                            a[2].as_f64()? as f32,
                            a[3].as_f64()? as f32,
                        ])
                    } else {
                        None
                    }
                });
                TrackKind::Precomp {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    project: Box::new(sub_proj),
                    time_offset,
                    time_scale,
                    clip_rect,
                }
            }
            "point_light" | "candle_light" => TrackKind::PointLight {
                canvas_w: proj_w,
                canvas_h: proj_h,
                x: parse_coord_flexible(args.get("x"), proj_w as f32, proj_w as f32 * 0.5),
                y: parse_coord_flexible(args.get("y"), proj_h as f32, proj_h as f32 * 0.5),
                radius: args.get("radius").and_then(Value::as_f64).unwrap_or(220.0).clamp(8.0, 2400.0) as f32,
                color: parse_rgba4(args.get("color"), [255, 190, 96, 230]),
                intensity: args.get("intensity").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 3.0) as f32,
                intensity_keyframes: args.get("intensity_keyframes").and_then(Value::as_array).filter(|a| !a.is_empty()).map(|arr| {
                    let default_v = args.get("intensity").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 3.0) as f32;
                    let mut kfs = Vec::new();
                    for item in arr {
                        let f = parse_frame_flexible(item.get("frame"), proj_fps_early, proj_total_early)
                            .ok()
                            .flatten()
                            .unwrap_or(0.0);
                        let v = item.get("value").and_then(Value::as_f64).unwrap_or(default_v as f64).clamp(0.0, 3.0) as f32;
                        let easing = parse_easing(item.get("easing")).unwrap_or(Easing::Linear);
                        kfs.push(yanshi_animation::Keyframe { frame: f, value: v, easing });
                    }
                    AnimTrack { default_value: default_v, keyframes: kfs, extrapolation: yanshi_animation::ExtrapolationMode::Clamp }
                }),
                flicker_hz: args.get("flicker_hz").and_then(Value::as_f64).unwrap_or(6.5).clamp(0.0, 30.0) as f32,
                flicker_amp: args.get("flicker_amp").and_then(Value::as_f64).unwrap_or(0.14).clamp(0.0, 0.8) as f32,
                falloff_power: args.get("falloff_power").and_then(Value::as_f64).unwrap_or(2.0).clamp(0.5, 5.0) as f32,
                seed: args.get("seed").and_then(Value::as_u64).unwrap_or(2026),
            },
            "smoke_flow" | "mist_flow" => TrackKind::SmokeFlow {
                canvas_w: proj_w,
                canvas_h: proj_h,
                primary_color: parse_rgba4(args.get("primary_color").or_else(|| args.get("color")), [48, 168, 180, 185]),
                secondary_color: parse_rgba4(args.get("secondary_color"), [195, 232, 235, 215]),
                flow_x: args.get("flow_x").and_then(Value::as_f64).unwrap_or(38.0) as f32,
                flow_y: args.get("flow_y").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                scale: args.get("scale").and_then(Value::as_f64).unwrap_or(86.0).clamp(12.0, 600.0) as f32,
                turbulence: args.get("turbulence").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 3.0) as f32,
                density: args.get("density").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 2.0) as f32,
                region: args.get("region").and_then(Value::as_array).filter(|a| a.len() >= 4).map(|a| [
                    a[0].as_f64().unwrap_or(0.0) as f32,
                    a[1].as_f64().unwrap_or(0.0) as f32,
                    a[2].as_f64().unwrap_or(proj_w as f64) as f32,
                    a[3].as_f64().unwrap_or(proj_h as f64) as f32,
                ]),
                seed: args.get("seed").and_then(Value::as_u64).unwrap_or(2026),
            },
            "procedural_gauge" | "gauge" => {
                let gauge_kind = match args.get("gauge_kind").and_then(Value::as_str).unwrap_or("vu_meter") {
                    "rotary_knob" | "knob" => GaugeKind::RotaryKnob,
                    "oscilloscope" | "scope" => GaugeKind::Oscilloscope,
                    "progress_bar" | "progress" => GaugeKind::ProgressBar,
                    _ => GaugeKind::VuMeter,
                };
                let init_val = args.get("value").and_then(Value::as_f64).unwrap_or(0.5) as f32;
                let mut val_track = AnimTrack::constant(init_val);
                if let Some(arr) = args.get("value_keyframes").and_then(Value::as_array) {
                    val_track.keyframes = arr.iter().filter_map(|item| {
                        let o = item.as_object()?;
                        let frame = parse_frame_flexible(o.get("frame"), proj_fps_early, proj_total_early).ok().flatten()?;
                        let value = o.get("value").and_then(Value::as_f64)? as f32;
                        let easing = parse_easing(o.get("easing")).unwrap_or_default();
                        Some(yanshi_animation::Keyframe { frame, value, easing })
                    }).collect();
                }
                TrackKind::ProceduralGauge {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    gauge_kind,
                    x: parse_coord_flexible(args.get("x"), proj_w as f32, 40.0),
                    y: parse_coord_flexible(args.get("y"), proj_h as f32, 40.0),
                    width: parse_coord_flexible(args.get("width"), proj_w as f32, 280.0).max(16.0),
                    height: parse_coord_flexible(args.get("height"), proj_h as f32, 160.0).max(16.0),
                    value: val_track,
                    primary_color: parse_rgba4(args.get("primary_color").or_else(|| args.get("color")), [26, 24, 22, 255]),
                    accent_color: parse_rgba4(args.get("accent_color").or_else(|| args.get("secondary_color")), [224, 78, 72, 255]),
                    bg_color: parse_rgba4(args.get("bg_color"), [238, 226, 200, 255]),
                    outline_color: parse_rgba4(args.get("outline_color"), [20, 18, 16, 255]),
                    seed: args.get("seed").and_then(Value::as_u64).unwrap_or(2026),
                }
            }
            "cable" | "patch_cable" => TrackKind::Cable {
                canvas_w: proj_w,
                canvas_h: proj_h,
                x0: parse_coord_flexible(args.get("x0"), proj_w as f32, 80.0),
                y0: parse_coord_flexible(args.get("y0"), proj_h as f32, 120.0),
                x1: parse_coord_flexible(args.get("x1"), proj_w as f32, 320.0),
                y1: parse_coord_flexible(args.get("y1"), proj_h as f32, 140.0),
                sag_px: args.get("sag_px").and_then(Value::as_f64).unwrap_or(64.0) as f32,
                sway_amp: args.get("sway_amp").and_then(Value::as_f64).unwrap_or(8.0) as f32,
                sway_hz: args.get("sway_hz").and_then(Value::as_f64).unwrap_or(0.9) as f32,
                thickness: args.get("thickness").and_then(Value::as_f64).unwrap_or(4.5).clamp(1.0, 24.0) as f32,
                color: parse_rgba4(args.get("color"), [224, 78, 72, 255]),
                outline_color: args.get("outline_color").map(|v| parse_rgba4(Some(v), [20, 18, 16, 255])),
                seed: args.get("seed").and_then(Value::as_u64).unwrap_or(2026),
            },
            "puppet_25d" | "inochi2d" => {
                let pw = args.get("canvas_w").and_then(Value::as_u64).unwrap_or(proj_w as u64) as u32;
                let ph = args.get("canvas_h").and_then(Value::as_u64).unwrap_or(proj_h as u64) as u32;
                let mut puppet = if let Some(inp_path) = args.get("inochi2d_path").or_else(|| args.get("file_path")).and_then(Value::as_str) {
                    yanshi_animation::import_inochi2d_file(inp_path, pw, ph)
                        .map_err(|e| err_detail!(InvalidArgument, format!("导入 Inochi2D 失败: {e}")))?.puppet
                } else if let Some(pv) = args.get("puppet") {
                    serde_json::from_value::<yanshi_animation::Puppet25D>(pv.clone())
                        .map_err(|e| err_detail!(InvalidArgument, format!("解析 Puppet25D JSON 失败: {e}")))?
                } else {
                    yanshi_animation::Puppet25D::new(
                        args.get("name").and_then(Value::as_str).unwrap_or("puppet_25d"),
                        pw,
                        ph,
                    )
                };

                // 支持直接把偃师文档的多图层导入为可变形 Puppet25D 部件（带自动防裂出血与父子层级）
                let from_doc_layers = args.get("from_doc_layers").and_then(Value::as_bool).unwrap_or(false);
                let explicit_layer_ids: Vec<String> = args
                    .get("layer_ids")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                    .unwrap_or_default();
                if from_doc_layers || !explicit_layer_ids.is_empty() {
                    let target_doc_id = if ctx.doc_id.is_empty() { doc_key.as_str() } else { ctx.doc_id.as_str() };
                    let auto_bleed_px = args.get("auto_bleed_px").and_then(Value::as_u64).unwrap_or(2).min(16) as u32;
                    let cols = args.get("mesh_cols").and_then(Value::as_u64).unwrap_or(6).clamp(2, 24) as u32;
                    let rows = args.get("mesh_rows").and_then(Value::as_u64).unwrap_or(6).clamp(2, 24) as u32;
                    let (doc_w, doc_h, mut doc_layers): (u32, u32, Vec<(String, String, i64, Option<String>)>) = {
                        let doc = ctx.workspace.document_mut(target_doc_id)?;
                        let st = doc.state();
                        let list = st
                            .layers
                            .values()
                            .filter(|l| l.visible && (explicit_layer_ids.is_empty() || explicit_layer_ids.contains(&l.id)))
                            .map(|l| (l.id.clone(), l.name.clone(), l.z_index, l.parent_id.clone()))
                            .collect();
                        (st.width, st.height, list)
                    };
                    doc_layers.sort_by_key(|l| l.2);
                    let included: std::collections::HashSet<String> = doc_layers.iter().map(|l| l.0.clone()).collect();
                    let region = Bbox::new(0.0, 0.0, doc_w as f64, doc_h as f64);
                    let mut world_centers: std::collections::HashMap<String, [f32; 2]> = std::collections::HashMap::new();
                    let mut imported_meta: Vec<(String, String, Option<String>)> = Vec::new();
                    let doc_cx = doc_w as f32 * 0.5;
                    let doc_cy = doc_h as f32 * 0.5;

                    for (idx, (lid, lname, lz, lparent)) in doc_layers.into_iter().enumerate() {
                        if let Ok((rw, rh, rgba)) = ctx
                            .workspace
                            .document_mut(target_doc_id)
                            .and_then(|d| d.render_region_layer_rgba(region, lid.as_str()))
                        {
                            // 自动计算非透明像素紧致包围盒，使部件网格围绕自身解剖中心旋转/眨眼缩放
                            let mut min_x = rw;
                            let mut min_y = rh;
                            let mut max_x = 0u32;
                            let mut max_y = 0u32;
                            let mut has_px = false;
                            for y in 0..rh {
                                let row_off = (y * rw * 4) as usize;
                                for x in 0..rw {
                                    if rgba[row_off + (x * 4 + 3) as usize] > 4 {
                                        has_px = true;
                                        min_x = min_x.min(x);
                                        min_y = min_y.min(y);
                                        max_x = max_x.max(x);
                                        max_y = max_y.max(y);
                                    }
                                }
                            }
                            if !has_px {
                                continue;
                            }
                            let pad = auto_bleed_px.saturating_add(4);
                            let x0 = min_x.saturating_sub(pad);
                            let y0 = min_y.saturating_sub(pad);
                            let x1 = (max_x + 1 + pad).min(rw);
                            let y1 = (max_y + 1 + pad).min(rh);
                            let cw = (x1 - x0).max(2);
                            let ch = (y1 - y0).max(2);
                            let mut cropped = vec![0u8; (cw * ch * 4) as usize];
                            for cy in 0..ch {
                                let src_row = (((y0 + cy) * rw + x0) * 4) as usize;
                                let dst_row = (cy * cw * 4) as usize;
                                let len = (cw * 4) as usize;
                                cropped[dst_row..dst_row + len].copy_from_slice(&rgba[src_row..src_row + len]);
                            }
                            let part_cx = x0 as f32 + cw as f32 * 0.5;
                            let part_cy = y0 as f32 + ch as f32 * 0.5;
                            world_centers.insert(lid.clone(), [part_cx, part_cy]);

                            let parent = lparent.filter(|p| included.contains(p));
                            puppet.add_layer_part_rgba(
                                lid.clone(),
                                parent.clone(),
                                (lz as f32) * 10.0 + idx as f32,
                                cropped,
                                cw,
                                ch,
                                cols,
                                rows,
                                auto_bleed_px,
                            );
                            if let Some(last) = puppet.parts.last_mut() {
                                last.base_offset = [part_cx - doc_cx, part_cy - doc_cy];
                            }
                            imported_meta.push((lid, lname, parent));
                        }
                    }
                    // 把有父部件的 base_offset 转换为相对父部件中心的局部偏移
                    for part in &mut puppet.parts {
                        if let Some(pid) = &part.parent_id {
                            if let (Some(&cc), Some(&pc)) = (world_centers.get(&part.id), world_centers.get(pid)) {
                                part.base_offset = [cc[0] - pc[0], cc[1] - pc[1]];
                            }
                        }
                    }
                    // 若未显式传入 parameters，按语义名称自动绑定 Breath / EyeOpen / HeadYaw，避免空轨道断线
                    if puppet.parameters.is_empty() && !imported_meta.is_empty() {
                        let mut breath = yanshi_animation::PuppetParam::new_1d("Breath", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
                        let mut eye_open = yanshi_animation::PuppetParam::new_1d("EyeOpen", 0.0, 1.0, 1.0, vec![0.0, 1.0]);
                        let mut head_yaw = yanshi_animation::PuppetParam::new_1d("HeadYaw", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
                        for (lid, lname, parent) in &imported_meta {
                            let tag = format!("{} {}", lid.to_lowercase(), lname.to_lowercase());
                            if parent.is_none() {
                                breath.bindings.push(yanshi_animation::ParamBinding::translate_y(lid, vec![0.0, -6.0]));
                                breath.bindings.push(yanshi_animation::ParamBinding::scale_y_mul(lid, vec![1.0, 1.015]));
                            }
                            if tag.contains("eye") || tag.contains("眼") || tag.contains("瞳") {
                                eye_open.bindings.push(yanshi_animation::ParamBinding::scale_y_mul(lid, vec![0.08, 1.0]));
                            }
                            if tag.contains("head") || tag.contains("face") || tag.contains("头") || tag.contains("脸") {
                                head_yaw.bindings.push(yanshi_animation::ParamBinding::translate_x(lid, vec![-10.0, 0.0, 10.0]));
                                head_yaw.bindings.push(yanshi_animation::ParamBinding::rotate_deg(lid, vec![-5.0, 0.0, 5.0]));
                            }
                        }
                        if !breath.bindings.is_empty() {
                            puppet.add_param(breath);
                        }
                        if !eye_open.bindings.is_empty() {
                            puppet.add_param(eye_open);
                        }
                        if !head_yaw.bindings.is_empty() {
                            puppet.add_param(head_yaw);
                        }
                    }
                }

                // 高层表演快捷参数（呼吸循环 / 眨眼时机）
                let (p_fps_u32, p_total_u32) = store_get_project(&doc_key)
                    .map(|pr| (pr.fps, pr.total_frames))
                    .unwrap_or((24, 72));
                let p_fps = p_fps_u32.max(1) as f32;
                let dur_sec = p_total_u32.max(1) as f32 / p_fps;
                if let Some(cycle) = args.get("breath_cycle_sec").and_then(Value::as_f64) {
                    if cycle > 0.2 {
                        puppet.add_breath_cycle(dur_sec, p_fps, cycle as f32);
                    }
                }
                if let Some(blinks) = args.get("blink_at_secs").and_then(Value::as_array) {
                    for b in blinks {
                        if let Some(sec) = b.as_f64() {
                            puppet.blink_at(sec as f32, p_fps);
                        }
                    }
                }
                TrackKind::Puppet25D { puppet: Box::new(puppet) }
            }
            "npr3d_clip" | "vrm_3d" => {
                let pw = args.get("canvas_w").and_then(Value::as_u64).unwrap_or(proj_w as u64) as u32;
                let ph = args.get("canvas_h").and_then(Value::as_u64).unwrap_or(proj_h as u64) as u32;
                let vrm_path = args.get("vrm_path").and_then(Value::as_str).map(|s| s.to_string());
                let action_preset = args.get("action_preset").and_then(Value::as_str).unwrap_or("bridge_walk_twirl_360").to_string();
                let fov_deg = args.get("fov_deg").and_then(Value::as_f64).unwrap_or(34.0) as f32;
                let duration_sec = args.get("duration_sec").and_then(Value::as_f64).unwrap_or(4.0) as f32;
                TrackKind::Npr3DClip {
                    spec: yanshi_animation::Npr3DClipSpec {
                        canvas_w: pw,
                        canvas_h: ph,
                        vrm_path,
                        action_preset,
                        light_dir: [-0.58, 0.52, -0.63],
                        rim_color: [255, 198, 122],
                        fov_deg,
                        duration_sec,
                        ..Default::default()
                    }
                }
            }
            "impact_frame" => {
                let pw = args.get("canvas_w").and_then(Value::as_u64).unwrap_or(proj_w as u64) as u32;
                let ph = args.get("canvas_h").and_then(Value::as_u64).unwrap_or(proj_h as u64) as u32;
                let trigger_frames: Vec<u32> = args.get("trigger_frames").and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_u64).map(|v| v as u32).collect())
                    .unwrap_or_else(|| vec![12]);
                let duration_frames = args.get("duration_frames").and_then(Value::as_u64).unwrap_or(2) as u32;
                let style = match args.get("style").and_then(Value::as_str).unwrap_or("black_white_radial") {
                    "inverted_flash" => yanshi_animation::ImpactFrameStyle::InvertedFlash,
                    "crimson_burst" => yanshi_animation::ImpactFrameStyle::CrimsonBurst,
                    _ => yanshi_animation::ImpactFrameStyle::BlackWhiteRadial,
                };
                TrackKind::ImpactFrame {
                    params: yanshi_animation::ImpactFrameParams {
                        canvas_w: pw,
                        canvas_h: ph,
                        trigger_frames,
                        duration_frames,
                        center_uv: [0.5, 0.5],
                        style,
                        ray_count: args.get("ray_count").and_then(Value::as_u64).unwrap_or(48) as u32,
                        opacity: args.get("opacity").and_then(Value::as_f64).unwrap_or(0.95) as f32,
                        seed: args.get("seed").and_then(Value::as_u64).unwrap_or(2026),
                    }
                }
            }
            "cel_fx" => {
                let pw = args.get("canvas_w").and_then(Value::as_u64).unwrap_or(proj_w as u64) as u32;
                let ph = args.get("canvas_h").and_then(Value::as_u64).unwrap_or(proj_h as u64) as u32;
                let kind = match args.get("fx_kind").or_else(|| args.get("kind_fx")).and_then(Value::as_str).unwrap_or("cel_smoke") {
                    "cel_lightning" | "lightning" => yanshi_animation::CelFxKind::CelLightning,
                    "cel_sparks" | "sparks" => yanshi_animation::CelFxKind::CelSparks,
                    "yutapon_cubes" | "debris" => yanshi_animation::CelFxKind::YutaponCubes,
                    "slash_arc" | "slash" => yanshi_animation::CelFxKind::SlashArc,
                    _ => yanshi_animation::CelFxKind::CelSmoke,
                };
                TrackKind::CelFx {
                    params: yanshi_animation::CelFxParams {
                        canvas_w: pw,
                        canvas_h: ph,
                        kind,
                        start_frame: args.get("start_frame").and_then(Value::as_u64).unwrap_or(0) as u32,
                        duration_frames: args.get("duration_frames").and_then(Value::as_u64).unwrap_or(36) as u32,
                        origin_uv: [0.5, 0.5],
                        lit_color: parse_rgba4(args.get("lit_color"), [252, 248, 240, 255]),
                        shade_color: parse_rgba4(args.get("shade_color"), [164, 152, 178, 255]),
                        outline_color: parse_rgba4(args.get("outline_color"), [34, 24, 38, 255]),
                        count: args.get("count").and_then(Value::as_u64).unwrap_or(18) as u32,
                        scale: args.get("scale").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                        seed: args.get("seed").and_then(Value::as_u64).unwrap_or(2026),
                    }
                }
            }
            "gobo_shadow" | "gobo" => {
                let pat = match args.get("pattern").and_then(Value::as_str).unwrap_or("chain_link_fence") {
                    "window_blinds" | "blinds" => GoboPattern::WindowBlinds,
                    "tree_canopy" | "canopy" | "leaves" => GoboPattern::TreeCanopy,
                    "diagonal_bars" | "bars" => GoboPattern::DiagonalBars,
                    _ => GoboPattern::ChainLinkFence,
                };
                TrackKind::GoboShadow {
                    canvas_w: args.get("canvas_w").and_then(Value::as_u64).unwrap_or(u64::from(proj_w)) as u32,
                    canvas_h: args.get("canvas_h").and_then(Value::as_u64).unwrap_or(u64::from(proj_h)) as u32,
                    pattern: pat,
                    angle_deg: args.get("angle_deg").and_then(Value::as_f64).unwrap_or(35.0) as f32,
                    spacing_px: args.get("spacing_px").and_then(Value::as_f64).unwrap_or(44.0) as f32,
                    bar_width_px: args.get("bar_width_px").and_then(Value::as_f64).unwrap_or(6.0) as f32,
                    softness_px: args.get("softness_px").and_then(Value::as_f64).unwrap_or(3.5) as f32,
                    shadow_color: parse_rgba4(args.get("shadow_color"), [62, 52, 74, 185]),
                    drift_speed: args.get("drift_speed").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                }
            }
            "volumetric_rays" | "god_rays" => {
                let r = args.get("rays").and_then(Value::as_object).unwrap_or(args);
                let rf = |k: &str| r.get(k).or_else(|| args.get(k));
                TrackKind::VolumetricRays {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    origin_x: rf("origin_x").and_then(Value::as_f64).unwrap_or(proj_w as f64 * 0.5) as f32,
                    origin_y: rf("origin_y").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    angle_deg: rf("angle_deg").and_then(Value::as_f64).unwrap_or(80.0) as f32,
                    spread_deg: rf("spread_deg").and_then(Value::as_f64).unwrap_or(52.0) as f32,
                    ray_count: rf("ray_count").and_then(Value::as_u64).unwrap_or(9).clamp(2, 48) as u32,
                    length: rf("length").or_else(|| rf("length_px")).and_then(Value::as_f64).unwrap_or(proj_h as f64 * 1.15) as f32,
                    color: parse_rgba4(rf("color"), [255, 242, 205, 220]),
                    intensity: rf("intensity").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                    shimmer_hz: rf("shimmer_hz").and_then(Value::as_f64).unwrap_or(0.45) as f32,
                    dust_strength: rf("dust_strength").and_then(Value::as_f64).unwrap_or(0.6) as f32,
                    seed: rf("seed").and_then(Value::as_u64).unwrap_or(2026),
                }
            }
            "rain_glass" | "window_rain" => TrackKind::RainGlass {
                canvas_w: proj_w,
                canvas_h: proj_h,
                drop_count: args.get("drop_count").and_then(Value::as_u64).unwrap_or(85).clamp(1, 320) as u32,
                speed: args.get("speed").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.05, 8.0) as f32,
                streak_length: args.get("streak_length").and_then(Value::as_f64).unwrap_or(48.0).clamp(0.0, 260.0) as f32,
                refraction_tint: parse_rgba4(args.get("refraction_tint").or_else(|| args.get("color")), [188, 224, 246, 255]),
                bokeh_tint: parse_rgba4(args.get("bokeh_tint"), [252, 206, 138, 255]),
                intensity: args.get("intensity").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 2.0) as f32,
                seed: args.get("seed").and_then(Value::as_u64).unwrap_or(2026),
            },
            "water_reflection" | "puddle_reflection" => TrackKind::WaterReflection {
                canvas_w: proj_w,
                canvas_h: proj_h,
                horizon_y: parse_coord_flexible(args.get("horizon_y"), proj_h as f32, proj_h as f32 * 0.65),
                ripple_amp: args.get("ripple_amp").and_then(Value::as_f64).unwrap_or(5.0).clamp(0.0, 40.0) as f32,
                ripple_freq: args.get("ripple_freq").and_then(Value::as_f64).unwrap_or(0.42).clamp(0.05, 4.0) as f32,
                ripple_speed: args.get("ripple_speed").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 8.0) as f32,
                tint: parse_rgba4(args.get("tint").or_else(|| args.get("color")), [16, 28, 42, 255]),
                reflection_strength: args.get("reflection_strength").and_then(Value::as_f64).unwrap_or(0.82).clamp(0.0, 1.0) as f32,
                sheen_strength: args.get("sheen_strength").and_then(Value::as_f64).unwrap_or(0.55).clamp(0.0, 1.5) as f32,
            },
            "subtitle" | "srt" => TrackKind::Subtitle {
                canvas_w: proj_w,
                canvas_h: proj_h,
                srt_path: args.get("srt_path").and_then(Value::as_str).map(str::to_owned),
                srt_content: args.get("srt_content").and_then(Value::as_str).map(str::to_owned),
                font_size: args.get("font_size").and_then(Value::as_f64).unwrap_or(34.0) as f32,
                secondary_font_size: args.get("secondary_font_size").and_then(Value::as_f64).unwrap_or(24.0) as f32,
                font_family: args.get("font_family").and_then(Value::as_str).map(str::to_owned),
                font_path: args.get("font_path").and_then(Value::as_str).map(str::to_owned),
                color: parse_rgba4(args.get("color"), [255, 255, 255, 255]),
                secondary_color: parse_rgba4(args.get("secondary_color"), [235, 238, 245, 255]),
                stroke_color: Some(parse_rgba4(args.get("stroke_color"), [10, 12, 16, 255])),
                stroke_width: args.get("stroke_width").and_then(Value::as_f64).unwrap_or(3.5) as f32,
                bg_box_color: args.get("bg_box_color").filter(|v| !v.is_null()).map(|v| parse_rgba4(Some(v), [0, 0, 0, 140])),
                bottom_margin_px: args.get("bottom_margin_px").and_then(Value::as_f64).unwrap_or(26.0) as f32,
                line_spacing: args.get("line_spacing").and_then(Value::as_f64).unwrap_or(6.0) as f32,
            },
            "group" => TrackKind::Group,
            "ink_physics" => {
                let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(2026);
                let paper_kind = args
                    .get("paper_kind")
                    .and_then(Value::as_str)
                    .unwrap_or("xuan_raw")
                    .to_owned();
                let live_wet_bloom = args
                    .get("live_wet_bloom")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let bloom_substeps_per_frame = args
                    .get("bloom_substeps_per_frame")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, 16) as usize;
                let advection = args
                    .get("advection_px_per_frame")
                    .and_then(Value::as_array)
                    .and_then(|a| {
                        Some([a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32])
                    })
                    .unwrap_or([0.0, 0.0]);
                let strokes: Vec<InkStrokeClip> = match args.get("strokes") {
                    Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                        err_detail!(InvalidArgument, format!("解析 strokes 失败: {e}"))
                    })?,
                    None => Vec::new(),
                };
                TrackKind::InkPhysics {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    seed,
                    paper_kind,
                    live_wet_bloom,
                    bloom_substeps_per_frame,
                    advection_px_per_frame: advection,
                    strokes,
                }
            }
            "static_shapes" => {
                let shapes = parse_shapes_flexible(args.get("shapes"))?;
                TrackKind::StaticShapes {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    shapes,
                }
            }
            "cel_sequence" => {
                let cels = match args.get("cels") {
                    Some(v) => serde_json::from_value(v.clone())
                        .map_err(|e| err_detail!(InvalidArgument, format!("解析 cels 失败: {e}")))?,
                    None => Vec::new(),
                };
                let loop_mode = match args.get("loop_mode").and_then(Value::as_str) {
                    Some("loop") => LoopMode::Loop,
                    Some("ping_pong") => LoopMode::PingPong,
                    _ => LoopMode::HoldLast,
                };
                TrackKind::CelSequence {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    loop_mode,
                    cels,
                }
            }
            "vector_morph" => {
                let closed = args.get("closed").and_then(Value::as_bool).unwrap_or(true);
                let keyframes = match args.get("morph_keyframes") {
                    Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                        err_detail!(InvalidArgument, format!("解析 morph_keyframes 失败: {e}"))
                    })?,
                    None => Vec::new(),
                };
                TrackKind::VectorMorph {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    closed,
                    keyframes,
                }
            }
            "rigged" => {
                if let Some(skf_path) = args.get("skelform_json_path").and_then(Value::as_str) {
                    let skf_json = std::fs::read_to_string(skf_path).map_err(|e| {
                        err_detail!(InvalidArgument, format!("读取 SkelForm armature.json 失败: {e}"))
                    })?;
                    let anim_name = args.get("skelform_animation").and_then(Value::as_str);
                    let tex_dir = args
                        .get("skelform_texture_dir")
                        .and_then(Value::as_str)
                        .map(std::path::PathBuf::from)
                        .or_else(|| std::path::Path::new(skf_path).parent().map(|d| d.to_path_buf()));
                    let rig = yanshi_animation::import_skelform_armature_json(
                        &skf_json,
                        anim_name,
                        |tex| {
                            let candidate = match &tex_dir {
                                Some(dir) => dir.join(tex),
                                None => std::path::PathBuf::from(tex),
                            };
                            Some(candidate.to_string_lossy().into_owned())
                        },
                    )
                    .map_err(|e| err_detail!(InvalidArgument, format!("解析 SkelForm JSON 失败: {e}")))?;
                    TrackKind::Rigged {
                        canvas_w: proj_w,
                        canvas_h: proj_h,
                        rig,
                    }
                } else if let Some(spine_path) = args.get("spine_json_path").and_then(Value::as_str) {
                    let spine_json = std::fs::read_to_string(spine_path).map_err(|e| {
                        err_detail!(InvalidArgument, format!("读取 Spine JSON 失败: {e}"))
                    })?;
                    let anim_name = args.get("spine_animation").and_then(Value::as_str);
                    let images_dir = args
                        .get("spine_images_dir")
                        .and_then(Value::as_str)
                        .map(std::path::PathBuf::from)
                        .or_else(|| {
                            std::path::Path::new(spine_path)
                                .parent()
                                .map(|d| d.join("images"))
                        });
                    let fps = args.get("spine_fps").and_then(Value::as_f64).unwrap_or(24.0) as f32;
                    let origin_x = args.get("spine_origin_x").and_then(Value::as_f64).unwrap_or(proj_w as f64 * 0.5) as f32;
                    let origin_y = args.get("spine_origin_y").and_then(Value::as_f64).unwrap_or(proj_h as f64 * 0.85) as f32;
                    let scale = args.get("spine_scale").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                    let images_dir_str = if let Some(atlas_path) =
                        args.get("spine_atlas_path").and_then(Value::as_str)
                    {
                        let cache_dir = std::env::temp_dir().join(format!(
                            "yanshi_spine_atlas_{}",
                            std::path::Path::new(atlas_path)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("unpacked")
                        ));
                        yanshi_animation::unpack_spine_atlas(
                            std::path::Path::new(atlas_path),
                            &cache_dir,
                        )
                        .map_err(|e| err_detail!(InvalidArgument, format!("解包 Spine .atlas 失败: {e}")))?;
                        cache_dir.to_string_lossy().into_owned()
                    } else {
                        images_dir
                            .as_ref()
                            .map(|d| d.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    };
                    let rig = yanshi_animation::import_spine_json_scaled(
                        &spine_json,
                        &images_dir_str,
                        anim_name,
                        fps,
                        origin_x,
                        origin_y,
                        scale,
                    )
                    .map_err(|e| err_detail!(InvalidArgument, format!("解析 Spine JSON 失败: {e}")))?;
                    TrackKind::Rigged {
                        canvas_w: proj_w,
                        canvas_h: proj_h,
                        rig,
                    }
                } else {
                let rig_val = args
                    .get("rig")
                    .ok_or_else(|| err_detail!(InvalidArgument, "kind=rigged 需要提供 rig 定义、skelform_json_path 或 spine_json_path"))?;
                fn normalize_rig_json(v: &mut Value) {
                    match v {
                        Value::Object(map) => {
                            if map.contains_key("local_x") && !map.contains_key("id") {
                                if let Some(name) = map.get("name").cloned() {
                                    map.insert("id".to_owned(), name);
                                }
                            }
                            if let Some(ev) = map.get("easing") {
                                if ev.is_string() {
                                    if let Ok(parsed) = parse_easing(Some(ev)) {
                                        if let Ok(ej) = serde_json::to_value(parsed) {
                                        map.insert("easing".to_owned(), ej);
                                        }
                                    }
                                }
                            }
                            for ck in ["color", "fill", "stroke"] {
                                if let Some(cs) = map.get(ck).and_then(Value::as_str) {
                                    if let Some(rgba) = parse_hex_rgba(cs, 255) {
                                        map.insert(ck.to_owned(), json!(rgba));
                                    }
                                }
                            }
                            for val in map.values_mut() {
                                normalize_rig_json(val);
                            }
                        }
                        Value::Array(arr) => {
                            for item in arr.iter_mut() {
                                normalize_rig_json(item);
                            }
                        }
                        _ => {}
                    }
                }
                let mut rig_norm = rig_val.clone();
                normalize_rig_json(&mut rig_norm);
                let mut rig: yanshi_animation::Rig2D = serde_json::from_value(rig_norm)
                    .map_err(|e| err_detail!(InvalidArgument, format!("解析 rig 失败: {e}")))?;
                if let Some(gait_str) = args.get("gait_style").and_then(Value::as_str) {
                    let style = match gait_str {
                        "winter_human_walk" | "winter" => yanshi_animation::GaitStyle::WinterHumanWalk,
                        "williams_brisk_walk" | "williams" => yanshi_animation::GaitStyle::WilliamsBriskWalk,
                        "cartoon_sneak" | "sneak" => yanshi_animation::GaitStyle::CartoonSneak,
                        "cartoon_run" | "run" => yanshi_animation::GaitStyle::CartoonRun,
                        other => return Err(err_detail!(InvalidArgument, format!("未知 gait_style: {other}"))),
                    };
                    let bmap: yanshi_animation::BipedBoneMap = if let Some(bm) = args.get("gait_bone_map") {
                        serde_json::from_value(bm.clone())
                            .map_err(|e| err_detail!(InvalidArgument, format!("gait_bone_map 解析失败: {e}")))?
                    } else {
                        yanshi_animation::BipedBoneMap {
                            hip: "hip".into(),
                            torso: Some("torso".into()),
                            r_thigh: "r_thigh".into(),
                            r_shin: "r_shin".into(),
                            r_foot: rig.bones.iter().any(|b| b.id == "r_foot").then(|| "r_foot".into()),
                            l_thigh: "l_thigh".into(),
                            l_shin: "l_shin".into(),
                            l_foot: rig.bones.iter().any(|b| b.id == "l_foot").then(|| "l_foot".into()),
                            r_upper_arm: rig.bones.iter().any(|b| b.id == "r_uarm").then(|| "r_uarm".into()),
                            r_forearm: rig.bones.iter().any(|b| b.id == "r_farm").then(|| "r_farm".into()),
                            l_upper_arm: rig.bones.iter().any(|b| b.id == "l_uarm").then(|| "l_uarm".into()),
                            l_forearm: rig.bones.iter().any(|b| b.id == "l_farm").then(|| "l_farm".into()),
                        }
                    };
                    let cycle = args.get("gait_cycle_frames").and_then(Value::as_f64).unwrap_or(24.0) as f32;
                    let bounce = args.get("gait_bounce_scale").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                    let include_arms = args.get("gait_include_arms").and_then(Value::as_bool).unwrap_or(true);
                    let (poses, layer) = yanshi_animation::build_biped_gait_poses(style, &bmap, cycle, bounce, include_arms);
                    rig.pose_library.extend(poses);
                    rig.pose_layers.push(layer);
                }
                if let Some(bvh_path) = args.get("bvh_path").and_then(Value::as_str) {
                    let bvh_text = std::fs::read_to_string(bvh_path)
                        .map_err(|e| err_detail!(InvalidArgument, format!("读取 BVH 文件失败: {e}")))?;
                    let axis = args.get("bvh_axis").and_then(Value::as_str).unwrap_or("Zrotation");
                    let bvh_fps = args.get("bvh_fps").and_then(Value::as_f64).unwrap_or(24.0) as f32;
                    let bvh_res = yanshi_animation::import_bvh_2d_sagittal(&bvh_text, axis, bvh_fps)
                        .map_err(|e| err_detail!(InvalidArgument, format!("解析 BVH 失败: {e}")))?;
                    let explicit_map = args.get("bvh_bone_map").and_then(Value::as_object);
                    for bone in &mut rig.bones {
                        let bvh_joint = explicit_map
                            .and_then(|m| {
                                m.iter()
                                    .find(|(_, v)| v.as_str() == Some(bone.id.as_str()))
                                    .map(|(k, _)| k.as_str())
                            })
                            .unwrap_or(bone.id.as_str());
                        if let Some(track) = bvh_res.joint_angle_tracks.get(bvh_joint) {
                            bone.angle_deg = track.clone();
                        }
                    }
                }
                TrackKind::Rigged {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    rig,
                }
                }
            }
            "text" => {
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if text.is_empty() {
                    return Err(err_detail!(InvalidArgument, "kind=text 必须提供非空 text 字符串"));
                }
                let x = parse_coord_flexible(args.get("x"), proj_w as f32, 32.0);
                let y = parse_coord_flexible(args.get("y"), proj_h as f32, 32.0);
                let font_size = args.get("font_size").and_then(Value::as_f64).unwrap_or(32.0) as f32;
                let font_family = args.get("font_family").and_then(Value::as_str).map(ToOwned::to_owned);
                let font_path = args.get("font_path").and_then(Value::as_str).map(ToOwned::to_owned);
                let color = parse_rgba4(args.get("color"), [25, 25, 28, 255]);
                let stroke_color = args.get("stroke_color").map(|v| parse_rgba4(Some(v), [255, 255, 255, 255]));
                let stroke_width = args.get("stroke_width").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let align = match args
                    .get("align")
                    .and_then(Value::as_str)
                    .unwrap_or("left")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "center" => TextAlign::Center,
                    "right" => TextAlign::Right,
                    _ => TextAlign::Left,
                };
                let vertical = args.get("vertical").and_then(Value::as_bool).unwrap_or(false);
                let letter_spacing = args.get("letter_spacing").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let line_height = args.get("line_height").and_then(Value::as_f64).unwrap_or(1.28) as f32;
                let typewriter = args.get("typewriter").and_then(Value::as_bool).unwrap_or(false);
                let typewriter_start_frame = args.get("typewriter_start_frame").and_then(Value::as_u64).unwrap_or(0) as u32;
                let typewriter_chars_per_sec = args.get("typewriter_chars_per_sec").and_then(Value::as_f64).unwrap_or(12.0) as f32;
                let max_width = args.get("max_width").and_then(Value::as_f64).map(|v| v.max(24.0) as f32);
                let stagger_mode = match args
                    .get("stagger_mode")
                    .and_then(Value::as_str)
                    .unwrap_or("none")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "fade_up" | "fadeup" => TextStaggerMode::FadeUp,
                    "pop_scale" | "pop" => TextStaggerMode::PopScale,
                    "slide_left" | "slide" => TextStaggerMode::SlideLeft,
                    "clip_slide_up" | "clip_up" => TextStaggerMode::ClipSlideUp,
                    "word_fade_up" => TextStaggerMode::WordFadeUp,
                    "word_clip_slide_up" | "word_clip_up" => TextStaggerMode::WordClipSlideUp,
                    "line_clip_slide_up" | "line_clip_up" => TextStaggerMode::LineClipSlideUp,
                    "ink_brush_reveal" | "ink_reveal" | "brush_reveal" => TextStaggerMode::InkBrushReveal,
                    "wave_bounce" | "wave" | "bounce" => TextStaggerMode::WaveBounce,
                    _ => TextStaggerMode::None,
                };
                let stagger_start_frame = args
                    .get("stagger_start_frame")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32;
                let stagger_delay_frames = args
                    .get("stagger_delay_frames")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.5)
                    .clamp(0.1, 30.0) as f32;
                TrackKind::Text {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    text,
                    x,
                    y,
                    font_size,
                    font_family,
                    font_path,
                    color,
                    stroke_color,
                    stroke_width,
                    align,
                    vertical,
                    letter_spacing,
                    line_height,
                    typewriter,
                    typewriter_start_frame,
                    typewriter_chars_per_sec,
                    max_width,
                    stagger_mode,
                    stagger_start_frame,
                    stagger_delay_frames,
                    path_points: match args.get("path_points").filter(|v| !v.is_null()) {
                        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| {
                            err_detail!(InvalidArgument, format!("path_points 解析失败: {e}"))
                        })?),
                        None => None,
                    },
                    fill_gradient: match args.get("fill_gradient").filter(|v| !v.is_null()) {
                        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| {
                            err_detail!(InvalidArgument, format!("fill_gradient 解析失败: {e}"))
                        })?),
                        None => None,
                    },
                    gradient_angle_deg: args
                        .get("gradient_angle_deg")
                        .and_then(Value::as_f64)
                        .unwrap_or(90.0) as f32,
                    outer_stroke_color: args
                        .get("outer_stroke_color")
                        .filter(|v| !v.is_null())
                        .map(|v| parse_rgba4(Some(v), [0, 0, 0, 255])),
                    outer_stroke_width: args
                        .get("outer_stroke_width")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0) as f32,
                    skew_x_deg: args
                        .get("skew_x_deg")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0) as f32,
                }
            }
            "bitmap_rgba" | "image" => {
            let fp = args
                .get("file_path")
                .or_else(|| args.get("image_path"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let w = args.get("width").and_then(Value::as_u64).unwrap_or(1280) as u32;
            let h = args.get("height").and_then(Value::as_u64).unwrap_or(720) as u32;
            TrackKind::BitmapRgba {
                width: w,
                height: h,
                rgba_b64: String::new(),
                file_path: fp,
                source_layer_id: None,
            }
        }
        "particles" => {
                let particle_kind = match args
                    .get("particle_kind")
                    .and_then(Value::as_str)
                    .unwrap_or("water_ripple")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "water_ripple" | "ripple" => ParticleKind::WaterRipple,
                    "ink_mist" | "mist" => ParticleKind::InkMist,
                    "petal" => ParticleKind::Petal,
                    "sparkle" => ParticleKind::Sparkle,
                    "bokeh" => ParticleKind::Bokeh,
                    "bubble" => ParticleKind::Bubble,
                    "speed_lines" | "speedlines" | "comic_lines" => ParticleKind::SpeedLines,
                    "custom_sprite" | "sprite" => ParticleKind::CustomSprite,
                    "rain" | "rain_streaks" => ParticleKind::Rain,
                    "snow" | "ash" => ParticleKind::Snow,
                    "comic_impact" | "impact_lines" => ParticleKind::ComicImpact,
                    "ember" | "embers" | "sparks" | "fire_sparks" => ParticleKind::Ember,
                    "confetti" | "party" => ParticleKind::Confetti,
                    other => {
                        return Err(err_detail!(
                            InvalidArgument,
                            format!("未知 particle_kind={other}（支持: water_ripple | ink_mist | petal | sparkle | bokeh | bubble）")
                        ));
                    }
                };
                let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(2026);
                let count = args.get("count").and_then(Value::as_u64).unwrap_or(20).clamp(1, 512) as u32;
                let color = parse_rgba4(args.get("color"), [255, 240, 200, 180]);
                let secondary_color = args.get("secondary_color").map(|v| parse_rgba4(Some(v), color));
                let min_size = args.get("min_size").and_then(Value::as_f64).unwrap_or(6.0) as f32;
                let max_size = args.get("max_size").and_then(Value::as_f64).unwrap_or(20.0) as f32;
                let speed_px_per_sec = args.get("speed_px_per_sec").and_then(Value::as_f64).unwrap_or(18.0) as f32;
                let drift_x = args.get("drift_x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let drift_y = args.get("drift_y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let region = args.get("region").and_then(Value::as_array).and_then(|a| {
                    if a.len() == 4 {
                        Some([
                            a[0].as_f64()? as f32,
                            a[1].as_f64()? as f32,
                            a[2].as_f64()? as f32,
                            a[3].as_f64()? as f32,
                        ])
                    } else {
                        None
                    }
                });
                TrackKind::Particles {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    particle_kind,
                    seed,
                    count,
                    color,
                    secondary_color,
                    min_size,
                    max_size,
                    speed_px_per_sec,
                    drift_x,
                    drift_y,
                    region,
                    sprite_path: args
                        .get("sprite_path")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    sprite_b64: args
                        .get("sprite_b64")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    spin_deg_per_sec: args
                        .get("spin_deg_per_sec")
                        .and_then(Value::as_f64)
                        .unwrap_or(140.0) as f32,
                    gravity_y: args
                        .get("gravity_y")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0) as f32,
                    turbulence_amp: args
                        .get("turbulence_amp")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0) as f32,
                    turbulence_freq: args
                        .get("turbulence_freq")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0) as f32,
                }
            }
            "gradient" => {
                let kind = match args
                    .get("gradient_kind")
                    .and_then(Value::as_str)
                    .unwrap_or("linear")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "radial" => GradientKind::Radial,
                    "linear_oklch" | "oklch" => GradientKind::LinearOklch,
                    "radial_oklch" => GradientKind::RadialOklch,
                    _ => GradientKind::Linear,
                };
                let angle_deg = args.get("angle_deg").and_then(Value::as_f64).unwrap_or(90.0) as f32;
                let center_x = args.get("center_x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let center_y = args.get("center_y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let radius = args.get("radius").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let mut stops = Vec::new();
                if let Some(arr) = args.get("stops").and_then(Value::as_array) {
                    let n = arr.len().max(1);
                    for (i, st) in arr.iter().enumerate() {
                        if let Some(so) = st.as_object() {
                            let pos = so
                                .get("pos")
                                .and_then(Value::as_f64)
                                .unwrap_or(if n <= 1 { 0.0 } else { i as f64 / (n - 1) as f64 })
                                as f32;
                            let color = parse_rgba4(so.get("color"), [20, 24, 30, 255]);
                            stops.push(GradientStop { pos, color });
                        }
                    }
                }
                if stops.is_empty() {
                    stops.push(GradientStop {
                        pos: 0.0,
                        color: [18, 26, 32, 255],
                    });
                    stops.push(GradientStop {
                        pos: 1.0,
                        color: [10, 12, 16, 255],
                    });
                }
                TrackKind::Gradient {
                    canvas_w: proj_w,
                    canvas_h: proj_h,
                    gradient_kind: kind,
                    angle_deg,
                    center_x,
                    center_y,
                    radius,
                    stops,
                }
            }
            other => return Err(err_detail!(InvalidArgument, format!("未知轨道类型 kind={other}（支持: group | bitmap_rgba | bitmap_sequence | cel_sheet | motion_bridge | video_clip | slot_switch | precomp | static_shapes | cel_sequence | vector_morph | rigged | puppet_25d | npr3d_clip | ink_physics | text | subtitle | particles | gradient | point_light | smoke_flow | procedural_gauge | cable | impact_frame | cel_fx | gobo_shadow | volumetric_rays | rain_glass | water_reflection，或传 from_layer_id/from_canvas/image_path）"))),
        }
    };

    let total_frames = store_get_project(&doc_key)
        .map(|p| p.total_frames)
        .unwrap_or(72);
    let (proj_fps_for_time, proj_total_for_time) = store_get_project(&doc_key)
        .map(|p| (p.fps, p.total_frames))
        .unwrap_or((24, 72));
    let in_frame = parse_frame_flexible(args.get("in_frame"), proj_fps_for_time, proj_total_for_time)?
        .map(|f| f.max(0.0).round() as u32);
    let out_frame = parse_frame_flexible(args.get("out_frame"), proj_fps_for_time, proj_total_for_time)?
        .map(|f| f.max(0.0).round() as u32);
    let motion_path = parse_motion_path(args.get("motion_path"), proj_fps_for_time, total_frames)?;
    let reveal_mask = parse_reveal_mask(args.get("reveal_mask"), proj_fps_for_time, proj_total_for_time)?;
    let effects = parse_layer_effects(args.get("effects"), proj_fps_for_time, proj_total_for_time)?;
    let oscillate = parse_oscillate(args.get("oscillate"))?;
    let wind_warp = parse_wind_warp(args.get("wind_warp"))?;
    let matte_track_id = args
        .get("matte_track_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let matte_inverted = args
        .get("matte_inverted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let matte_feather_px = args
        .get("matte_feather_px")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 48.0) as f32;
    let matte_mode = match args
        .get("matte_mode")
        .and_then(Value::as_str)
        .unwrap_or("alpha")
        .to_ascii_lowercase()
        .as_str()
    {
        "luma" | "luminance" => yanshi_animation::MatteMode::Luma,
        _ => yanshi_animation::MatteMode::Alpha,
    };
    let time_remap: Option<AnimTrack<f32>> = args.get("time_remap").and_then(|v| {
        let arr = v.as_array()?;
        let mut tr = AnimTrack::constant(0.0f32);
        tr.keyframes.clear();
        for item in arr {
            if let Some(pair) = item.as_array() {
                if pair.len() >= 2 {
                    let out_f = pair[0].as_f64()? as f32;
                    let src_f = pair[1].as_f64()? as f32;
                    tr.set_keyframe(out_f, src_f, Easing::Linear);
                }
            } else if let Some(obj) = item.as_object() {
                let out_f = obj.get("frame").and_then(Value::as_f64)? as f32;
                let src_f = obj
                    .get("source_frame")
                    .or_else(|| obj.get("value"))
                    .and_then(Value::as_f64)? as f32;
                let easing = parse_easing(obj.get("easing")).unwrap_or(Easing::Linear);
                tr.set_keyframe(out_f, src_f, easing);
            }
        }
        if tr.keyframes.is_empty() {
            None
        } else {
            Some(tr)
        }
    });

    let preserve_keyframes = args
        .get("preserve_keyframes")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_partial_update =
        args.get("kind").is_none() && from_layer_id.is_none() && !from_canvas && image_path.is_none();
    let inline_keyframes = args.get("keyframes").and_then(Value::as_array).cloned();

    store_with_project_mut(&doc_key, |proj| {
        if is_partial_update {
            if let Some(existing) = proj.tracks.iter_mut().find(|t| t.id == track_id) {
                if let Some(n) = args.get("name").and_then(Value::as_str) {
                    existing.name = n.to_owned();
                }
                if args.contains_key("parent_id") {
                    existing.parent_id = parent_id;
                }
                if args.contains_key("z_index") {
                    existing.z_index = z_index;
                }
                if args.contains_key("depth") {
                    existing.depth = depth;
                }
                if args.contains_key("parallax_factor") {
                    existing.parallax_factor = parallax_factor;
                }
                if args.contains_key("blend_mode") {
                    existing.blend_mode = blend_mode;
                }
                if args.contains_key("exposure") {
                    existing.exposure = exposure;
                }
                if args.contains_key("visible") {
                    existing.visible = visible;
                }
                if args.contains_key("in_frame") {
                    existing.in_frame = in_frame;
                }
                if args.contains_key("out_frame") {
                    existing.out_frame = out_frame;
                }
                if args.contains_key("motion_path") {
                    existing.motion_path = motion_path;
                }
                if args.contains_key("reveal_mask") {
                    existing.reveal_mask = reveal_mask;
                }
                if args.contains_key("effects") {
                    existing.effects = effects;
                }
                if args.contains_key("oscillate") {
                    existing.oscillate = oscillate;
                }
                if args.contains_key("matte_track_id") {
                    existing.matte_track_id = matte_track_id;
                }
                if args.contains_key("matte_inverted") {
                    existing.matte_inverted = matte_inverted;
                }
                if args.contains_key("matte_feather_px") {
                    existing.matte_feather_px = matte_feather_px;
                }
                if args.contains_key("matte_mode") {
                    existing.matte_mode = matte_mode;
                }
                if args.contains_key("time_remap") {
                    existing.time_remap = time_remap;
                }
                if args.contains_key("wind_warp") {
                    existing.wind_warp = wind_warp;
                }
                if let Some(tf_val) = args.get("transform") {
                    let base_tf = existing.transform.sample(0.0);
                    let pw = proj.width as f32;
                    let ph = proj.height as f32;
                    existing.transform.set_keyframe(
                        0.0,
                        parse_transform2d(Some(tf_val), base_tf, pw, ph),
                        Easing::Linear,
                    );
                }
                if let Some(kfs) = inline_keyframes {
                    for kf in &kfs {
                        if let Some(ko) = kf.as_object() {
                            let (pw, ph) = (proj.width as f32, proj.height as f32);
                            apply_track_keyframe_obj(existing, ko, proj_fps_for_time, proj_total_for_time, pw, ph)?;
                        }
                    }
                }
                return Ok(project_summary_json(&doc_key, proj, false));
            }
        }

        let existing_tf = if preserve_keyframes {
            proj.tracks
                .iter()
                .find(|t| t.id == track_id)
                .map(|t| t.transform.clone())
        } else {
            None
        };
        let mut track = Track {
            id: track_id.clone(),
            name,
            parent_id,
            z_index,
            depth,
            parallax_factor,
            blend_mode,
            exposure,
            transform: existing_tf.unwrap_or_else(|| AnimTrack::constant(initial_tf)),
            visible,
            in_frame,
            out_frame,
            motion_path,
            reveal_mask,
            effects,
            oscillate,
            matte_track_id,
            matte_inverted,
            matte_feather_px,
            matte_mode,
            time_remap,
            screen_space: args
                .get("screen_space")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            wind_warp,
            content,
        };
        if let Some(kfs) = inline_keyframes {
            for kf in &kfs {
                if let Some(ko) = kf.as_object() {
                    let (pw, ph) = (proj.width as f32, proj.height as f32);
                    apply_track_keyframe_obj(&mut track, ko, proj_fps_for_time, proj_total_for_time, pw, ph)?;
                }
            }
        }
        proj.upsert_track(track);
        Ok(project_summary_json(&doc_key, proj, false))
    })
}

fn apply_camera_keyframe_obj(
    cam: &mut Camera2D,
    obj: &Map<String, Value>,
    frame: f32,
    easing: Easing,
    canvas_w: f32,
    canvas_h: f32,
) {
    if let Some(x) = parse_coord_flexible_opt(obj.get("x"), canvas_w) {
        cam.x.set_keyframe(frame, x, easing);
    }
    if let Some(y) = parse_coord_flexible_opt(obj.get("y"), canvas_h) {
        cam.y.set_keyframe(frame, y, easing);
    }
    if let Some(z) = obj.get("zoom").and_then(Value::as_f64) {
        cam.zoom.set_keyframe(frame, z as f32, easing);
    }
    if let Some(r) = obj.get("rotation_deg").and_then(Value::as_f64) {
        cam.rotation_deg.set_keyframe(frame, r as f32, easing);
    }
    if let Some(fd) = obj.get("focus_depth").and_then(Value::as_f64) {
        cam.focus_depth.set_keyframe(frame, fd as f32, easing);
    }
    if let Some(ds) = obj.get("dof_strength").and_then(Value::as_f64) {
        cam.dof_strength.set_keyframe(frame, ds as f32, easing);
    }
}

fn apply_track_keyframe_obj(
    track: &mut Track,
    obj: &Map<String, Value>,
    fps: u32,
    total_frames: u32,
    canvas_w: f32,
    canvas_h: f32,
) -> Result<(f32, Transform2D, Value)> {
    let frame = parse_frame_flexible(obj.get("frame"), fps, total_frames)?
        .ok_or_else(|| err_detail!(InvalidArgument, "关键帧缺少必填字段 frame"))?;
    let easing = parse_easing(obj.get("easing"))?;
    let base_tf = track.transform.sample(frame);
    let merged = if let Some(tf_obj) = obj.get("transform") {
        parse_transform2d(Some(tf_obj), base_tf, canvas_w, canvas_h)
    } else {
        parse_transform2d(Some(&Value::Object(obj.clone())), base_tf, canvas_w, canvas_h)
    };
    track.transform.set_keyframe(frame, merged, easing);
    let mut reveal_prog_out = Value::Null;
    if let Some(rp) = obj.get("reveal_progress").and_then(Value::as_f64) {
        let clamped = rp.clamp(0.0, 1.0) as f32;
        let mask = track.reveal_mask.get_or_insert_with(|| RevealMask {
            kind: RevealKind::WipeRight,
            progress: AnimTrack::constant(clamped),
            feather_px: 16.0,
            invert: false,
        });
        mask.progress.set_keyframe(frame, clamped, easing);
        reveal_prog_out = json!(clamped);
    }
    if let TrackKind::Puppet25D { puppet } = &mut track.content {
        let f_u32 = frame.max(0.0).round() as u32;
        if let Some(pmap) = obj.get("puppet_params").and_then(Value::as_object) {
            for (pid, pval) in pmap {
                if let Some(v) = pval.as_f64() {
                    puppet.set_param_keyframe(pid, f_u32, v as f32, easing);
                } else if let Some(arr) = pval.as_array() {
                    if arr.len() >= 2 {
                        if let (Some(vx), Some(vy)) = (arr[0].as_f64(), arr[1].as_f64()) {
                            puppet.set_param_keyframe_2d(pid, f_u32, [vx as f32, vy as f32], easing);
                        }
                    }
                }
            }
        }
        if let (Some(pid), Some(vx)) = (
            obj.get("param_id").and_then(Value::as_str),
            obj.get("value").and_then(Value::as_f64),
        ) {
            if let Some(vy) = obj.get("value_y").and_then(Value::as_f64) {
                puppet.set_param_keyframe_2d(pid, f_u32, [vx as f32, vy as f32], easing);
            } else {
                puppet.set_param_keyframe(pid, f_u32, vx as f32, easing);
            }
        }
    }
    if let TrackKind::Rigged { rig, .. } = &mut track.content {
        if let Some(bmap) = obj.get("bone_angles").and_then(Value::as_object) {
            for (bid, aval) in bmap {
                if let Some(deg) = aval.as_f64() {
                    if let Some(bone) = rig.bones.iter_mut().find(|b| b.id == *bid) {
                        bone.angle_deg.set_keyframe(frame, deg as f32, easing);
                    }
                }
            }
        }
        if let Some(omap) = obj.get("bone_offsets").and_then(Value::as_object) {
            for (bid, oval) in omap {
                if let Some(arr) = oval.as_array() {
                    if arr.len() >= 2 {
                        if let (Some(dx), Some(dy)) = (arr[0].as_f64(), arr[1].as_f64()) {
                            if let Some(bone) = rig.bones.iter_mut().find(|b| b.id == *bid) {
                                bone.offset_x
                                    .get_or_insert_with(|| AnimTrack::constant(0.0))
                                    .set_keyframe(frame, dx as f32, easing);
                                bone.offset_y
                                    .get_or_insert_with(|| AnimTrack::constant(0.0))
                                    .set_keyframe(frame, dy as f32, easing);
                            }
                        }
                    }
                }
            }
        }
        if let Some(ikmap) = obj.get("ik_targets").and_then(Value::as_object) {
            for (lid, tval) in ikmap {
                if let Some(arr) = tval.as_array() {
                    if arr.len() >= 2 {
                        if let (Some(tx), Some(ty)) = (arr[0].as_f64(), arr[1].as_f64()) {
                            for ik in &mut rig.ik_constraints {
                                if ik.lower_bone_id == *lid || ik.upper_bone_id == *lid {
                                    ik.target_x.set_keyframe(frame, tx as f32, easing);
                                    ik.target_y.set_keyframe(frame, ty as f32, easing);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Ok((frame, merged, reveal_prog_out))
}

/// 3. `set_animation_keyframe`：为指定元素/元素组或虚拟摄影机设置单个或批量关键帧。
pub(super) fn write_set_animation_keyframe(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, args);
    let default_target = args
        .get("target")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let clear_existing = args.get("clear").and_then(Value::as_bool).unwrap_or(false);

    // 快捷模式：全工程关键帧一键吸附到 BPM 节拍网格（可选自动生成节拍标记）
    if let Some(bpm) = args.get("snap_to_bpm").and_then(Value::as_f64).filter(|&v| v > 1.0) {
        let offset_sec = args.get("bpm_offset_sec").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let beats_per_bar = args.get("beats_per_bar").and_then(Value::as_u64).unwrap_or(4).clamp(1, 16) as u32;
        let subdivision = args.get("bpm_subdivision").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let add_markers = args.get("add_beat_markers").and_then(Value::as_bool).unwrap_or(true);
        return store_with_project_mut(&doc_key, |proj| {
            let snapped = proj.snap_keyframes_to_beat_grid(
                bpm as f32,
                offset_sec,
                beats_per_bar,
                subdivision,
                add_markers,
            );
            Ok(json!({
                "ok": true,
                "doc_id": doc_key,
                "bpm": bpm,
                "snapped_keyframes": snapped,
                "markers_count": proj.markers.len(),
            }))
        });
    }

    // 快捷模式：对指定轨道直接设置外推模式（loop/ping_pong/clamp）或时间重映射（time_scale/time_offset/reverse_keyframes）
    let extrap_opt = parse_extrapolation(args.get("extrapolation"))?;
    let has_remap = args.get("time_scale").is_some()
        || args.get("time_offset").is_some()
        || args.get("reverse_keyframes").and_then(Value::as_bool).unwrap_or(false);
    if (extrap_opt.is_some() || has_remap)
        && args.get("keyframes").is_none()
        && args.get("frame").is_none()
    {
        let target = default_target.ok_or_else(|| {
            err_detail!(InvalidArgument, "设置 extrapolation 或时间重映射时必须提供 target（track_id）")
        })?;
        let scale = args.get("time_scale").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let offset = args.get("time_offset").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let reverse = args.get("reverse_keyframes").and_then(Value::as_bool).unwrap_or(false);
        return store_with_project_mut(&doc_key, |proj| {
            let Some(track) = proj.tracks.iter_mut().find(|t| t.id == target) else {
                return Err(err_detail!(ReferenceNotFound, format!("找不到动画轨道 {target}")));
            };
            if let Some(mode) = extrap_opt {
                track.transform.extrapolation = mode;
            }
            if has_remap {
                track.transform.time_remap(scale, offset, reverse);
            }
            Ok(json!({
                "ok": true,
                "target": target,
                "extrapolation": track.transform.extrapolation,
                "keyframe_count": track.transform.keyframes.len(),
            }))
        });
    }

    // 快捷模式：target="camera" + camera_preset / add_shake / clear_shakes / handheld_amp_px
    if default_target == Some("camera") {
        let has_shake_or_handheld = args.get("add_shake").is_some()
            || args.get("clear_shakes").and_then(Value::as_bool).unwrap_or(false)
            || args.get("handheld_amp_px").is_some()
            || args.get("handheld_freq_hz").is_some()
            || args.get("follow_track_id").is_some()
            || args.get("clear_follow").and_then(Value::as_bool).unwrap_or(false);
        if let Some(cp_val) = args.get("camera_preset").filter(|v| !v.is_null()) {
            let preset = parse_camera_preset_arg(cp_val)?;
            return store_with_project_mut(&doc_key, |proj| {
                proj.camera = build_pv_camera(proj.width, proj.height, proj.total_frames, preset);
                Ok(json!({
                    "ok": true,
                    "doc_id": doc_key,
                    "target": "camera",
                    "camera_preset_applied": true,
                    "zoom_keyframes": proj.camera.zoom.keyframes.len(),
                }))
            });
        }
        if has_shake_or_handheld && args.get("keyframes").is_none() && args.get("frame").is_none() {
            return store_with_project_mut(&doc_key, |proj| {
                if args.get("clear_shakes").and_then(Value::as_bool).unwrap_or(false) {
                    proj.camera.shakes.clear();
                }
                if let Some(sh) = args.get("add_shake").and_then(Value::as_object) {
                    let start_frame = parse_frame_flexible(sh.get("start_frame"), proj.fps, proj.total_frames)?
                        .unwrap_or(0.0);
                    let duration_frames = sh.get("duration_frames").and_then(Value::as_f64).unwrap_or(10.0).max(1.0) as f32;
                    let amplitude_px = sh.get("amplitude_px").and_then(Value::as_f64).unwrap_or(12.0).max(0.0) as f32;
                    let rotation_deg = sh.get("rotation_deg").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let frequency_hz = sh.get("frequency_hz").and_then(Value::as_f64).unwrap_or(14.0).clamp(0.5, 60.0) as f32;
                    let decay = sh.get("decay").and_then(Value::as_f64).unwrap_or(2.0).clamp(0.2, 6.0) as f32;
                    let seed = sh.get("seed").and_then(Value::as_u64).unwrap_or(2026);
                    proj.camera.add_shake(yanshi_animation::CameraShake {
                        start_frame,
                        duration_frames,
                        amplitude_px,
                        rotation_deg,
                        frequency_hz,
                        decay,
                        seed,
                    });
                }
                if let Some(amp) = args.get("handheld_amp_px").and_then(Value::as_f64) {
                    proj.camera.handheld_amp_px = amp.max(0.0) as f32;
                }
                if let Some(freq) = args.get("handheld_freq_hz").and_then(Value::as_f64) {
                    proj.camera.handheld_freq_hz = freq.max(0.0) as f32;
                }
                if args.get("clear_follow").and_then(Value::as_bool).unwrap_or(false) {
                    proj.camera.follow = None;
                }
                if let Some(tid) = args
                    .get("follow_track_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    let offset_x = args.get("follow_offset_x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let offset_y = args.get("follow_offset_y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let damping = args.get("follow_damping").and_then(Value::as_f64).unwrap_or(0.65).clamp(0.0, 0.95) as f32;
                    let deadzone_px = args.get("follow_deadzone_px").and_then(Value::as_f64).unwrap_or(0.0).max(0.0) as f32;
                    let weight = args.get("follow_weight").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 1.0) as f32;
                    proj.camera.follow = Some(yanshi_animation::CameraFollowConfig {
                        target_track_id: tid.to_owned(),
                        offset_x,
                        offset_y,
                        damping,
                        deadzone_px,
                        weight,
                    });
                }
                Ok(json!({
                    "ok": true,
                    "doc_id": doc_key,
                    "target": "camera",
                    "shakes_count": proj.camera.shakes.len(),
                    "handheld_amp_px": proj.camera.handheld_amp_px,
                    "handheld_freq_hz": proj.camera.handheld_freq_hz,
                    "follow_track_id": proj.camera.follow.as_ref().map(|f| f.target_track_id.as_str()),
                }))
            });
        }
    }

    // 批量模式：传入 `keyframes: [{target?, frame, ...}, ...]` 一次写入多条关键帧
    if let Some(batch) = args.get("keyframes").and_then(Value::as_array) {
        if batch.is_empty() {
            return Err(err_detail!(InvalidArgument, "keyframes 批量数组不能为空"));
        }
        return store_with_project_mut(&doc_key, |proj| {
            let p_fps = proj.fps;
            let p_total = proj.total_frames;
            if clear_existing {
                if let Some(dt) = default_target {
                    if dt == "camera" {
                        proj.camera = Camera2D::centered(proj.width, proj.height);
                    } else if let Some(track) = proj.tracks.iter_mut().find(|t| t.id == dt) {
                        track.transform.keyframes.clear();
                    }
                }
            }
            let mut applied = 0usize;
            for item in batch {
                let Some(ko) = item.as_object() else {
                    return Err(err_detail!(InvalidArgument, "keyframes 每项必须为 JSON 对象"));
                };
                let target = ko
                    .get("target")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .or(default_target)
                    .ok_or_else(|| {
                        err_detail!(
                            InvalidArgument,
                            "keyframes 每项或顶层必须提供 target（camera 或 track_id）"
                        )
                    })?;
                let pw = proj.width as f32;
                let ph = proj.height as f32;
                if target == "camera" {
                    let frame = parse_frame_flexible(ko.get("frame"), p_fps, p_total)?
                        .ok_or_else(|| err_detail!(InvalidArgument, "关键帧缺少必填字段 frame"))?;
                    let easing = parse_easing(ko.get("easing"))?;
                    apply_camera_keyframe_obj(&mut proj.camera, ko, frame, easing, pw, ph);
                } else {
                    let Some(track) = proj.tracks.iter_mut().find(|t| t.id == target) else {
                        return Err(err_detail!(
                            ReferenceNotFound,
                            format!("找不到动画轨道 {target}")
                        ));
                    };
                    apply_track_keyframe_obj(track, ko, p_fps, p_total, pw, ph)?;
                }
                applied += 1;
            }
            Ok(json!({
                "ok": true,
                "applied": applied,
                "target": default_target,
            }))
        });
    }

    let target = default_target.ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "缺少必填参数 target（传 camera 或具体 track_id）"
        )
    })?;
    let easing = parse_easing(args.get("easing"))?;

    store_with_project_mut(&doc_key, |proj| {
        let p_fps = proj.fps;
        let p_total = proj.total_frames;
        let pw = proj.width as f32;
        let ph = proj.height as f32;
        let frame = parse_frame_flexible(args.get("frame"), p_fps, p_total)?
            .ok_or_else(|| err_detail!(InvalidArgument, "缺少必填参数 frame"))?;
        if target == "camera" {
            if clear_existing {
                proj.camera = Camera2D::centered(proj.width, proj.height);
            }
            apply_camera_keyframe_obj(&mut proj.camera, args, frame, easing, pw, ph);
            return Ok(json!({
                "ok": true,
                "target": "camera",
                "frame": frame,
            }));
        }

        let Some(track) = proj.tracks.iter_mut().find(|t| t.id == target) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("找不到动画轨道 {target}")
            ));
        };
        if clear_existing {
            track.transform.keyframes.clear();
        }
        let (_, merged, reveal_prog_out) = apply_track_keyframe_obj(track, args, p_fps, p_total, pw, ph)?;
        Ok(json!({
            "ok": true,
            "target": target,
            "frame": frame,
            "transform": merged,
            "reveal_progress": reveal_prog_out,
            "keyframe_count": track.transform.keyframes.len(),
        }))
    })
}

fn parse_ink_stroke_obj(obj: &Map<String, Value>, fps: u32, total_frames: u32) -> Result<InkStrokeClip> {
    let pts_arr = obj
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                "缺少必填参数 points（[[x, y, pressure?], ...]）"
            )
        })?;
    let mut points = Vec::with_capacity(pts_arr.len());
    for pt in pts_arr {
        let Some(a) = pt.as_array() else {
            bail_invalid!("points 每项必须为 [x, y] 或 [x, y, pressure]");
        };
        if a.len() < 2 {
            bail_invalid!("points 每项至少包含 x, y 两个坐标");
        }
        let x = a[0].as_f64().unwrap_or(0.0) as f32;
        let y = a[1].as_f64().unwrap_or(0.0) as f32;
        let p = a.get(2).and_then(Value::as_f64).unwrap_or(0.8) as f32;
        points.push([x, y, p.clamp(0.05, 1.0)]);
    }
    if points.len() < 2 {
        bail_invalid!("points 至少需要 2 个采样点");
    }
    Ok(InkStrokeClip {
        start_frame: parse_frame_flexible(obj.get("start_frame"), fps, total_frames)?
            .unwrap_or(0.0)
            .max(0.0)
            .round() as u32,
        draw_frames: obj
            .get("draw_frames")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, 3600) as u32,
        points,
        size_px: obj.get("size_px").and_then(Value::as_f64).unwrap_or(28.0) as f32,
        brush_name: obj
            .get("brush_name")
            .and_then(Value::as_str)
            .unwrap_or("maobi-yanghao-wash")
            .to_owned(),
        tip_rgb: parse_rgb3(obj.get("tip_rgb"), [20, 22, 20]),
        belly_rgb: parse_rgb3(obj.get("belly_rgb"), [48, 54, 50]),
        tip_ink: obj.get("tip_ink").and_then(Value::as_f64).unwrap_or(0.80) as f32,
        belly_ink: obj
            .get("belly_ink")
            .and_then(Value::as_f64)
            .unwrap_or(0.45) as f32,
        water: obj.get("water").and_then(Value::as_f64).unwrap_or(0.86) as f32,
        pigment_type: obj
            .get("pigment_type")
            .and_then(Value::as_str)
            .unwrap_or("pine_soot")
            .to_owned(),
        evolve_steps: obj
            .get("evolve_steps")
            .and_then(Value::as_u64)
            .unwrap_or(2)
            .clamp(1, 32) as usize,
        tilt_x: obj
            .get("tilt_x")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0) as f32,
        tilt_y: obj
            .get("tilt_y")
            .and_then(Value::as_f64)
            .unwrap_or(0.12)
            .clamp(-1.0, 1.0) as f32,
        asymmetric_feather: obj
            .get("asymmetric_feather")
            .and_then(Value::as_f64)
            .unwrap_or(0.45)
            .clamp(0.0, 1.0) as f32,
        po_mo_wet_gate: obj
            .get("po_mo_wet_gate")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        use_reservoir: obj
            .get("use_reservoir")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// 4. `add_animation_ink_stroke`：向指定 `ink_physics` 轨道追加单条或批量渐进书写与湿墨晕染笔触。
pub(super) fn write_add_animation_ink_stroke(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, args);
    let track_id = args
        .get("track_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| err_detail!(InvalidArgument, "缺少必填参数 track_id"))?;

    let (p_fps, p_total) = store_get_project(&doc_key)
        .map(|p| (p.fps, p.total_frames))
        .unwrap_or((24, 72));
    let strokes_to_add: Vec<InkStrokeClip> = if let Some(batch) =
        args.get("strokes").and_then(Value::as_array)
    {
        if batch.is_empty() {
            return Err(err_detail!(InvalidArgument, "strokes 批量数组不能为空"));
        }
        let mut parsed = Vec::with_capacity(batch.len());
        for item in batch {
            let Some(so) = item.as_object() else {
                return Err(err_detail!(InvalidArgument, "strokes 每项必须为 JSON 对象"));
            };
            parsed.push(parse_ink_stroke_obj(so, p_fps, p_total)?);
        }
        parsed
    } else {
        vec![parse_ink_stroke_obj(args, p_fps, p_total)?]
    };

    let added = strokes_to_add.len();
    store_with_project_mut(&doc_key, |proj| {
        let mut count = 0usize;
        for stroke in strokes_to_add {
            count = proj
                .append_ink_stroke(track_id, stroke)
                .map_err(|e| err_detail!(InvalidArgument, e))?;
        }
        Ok(json!({
            "ok": true,
            "track_id": track_id,
            "added": added,
            "stroke_count": count,
        }))
    })
}

/// 5. `get_animation_state`：查看当前文档动画工程结构与可选完整 JSON。
pub(super) fn read_get_animation_state(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, args);
    let include_json = args
        .get("include_json")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut synced_layers = 0usize;
    if args.get("sync_doc_layers").and_then(Value::as_bool).unwrap_or(false) {
        let target_doc_id = args
            .get("doc_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| ctx.doc_id.clone());
        let bleed = args.get("auto_bleed_px").and_then(Value::as_u64).unwrap_or(2).min(16) as u32;
        synced_layers = sync_animation_tracks_from_doc(ctx, &doc_key, &target_doc_id, bleed)?;
    }
    let Some(proj) = store_get_project(&doc_key) else {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("当前文档（{doc_key}）尚未初始化动画工程 ⇒ 请先调用 create_animation")
        ));
    };
    let mut out = project_summary_json(&doc_key, &proj, include_json);
    let diag = yanshi_animation::audit_project_diagnostics(&proj);
    let mut diag_json = json!({
        "performance_grade": diag.performance_grade,
        "cached_tracks": diag.cached_tracks,
        "dynamic_tracks": diag.dynamic_tracks,
        "heavy_tracks": diag.heavy_tracks,
        "layout_warnings": diag.layout_warnings,
    });
    if args.get("audit_collisions").and_then(Value::as_bool).unwrap_or(false) {
        let collisions = audit_project_visual_collisions(&proj);
        diag_json["visual_collisions"] = json!(collisions);
    }
    out["diagnostics"] = diag_json;
    if synced_layers > 0 {
        out["synced_doc_layers"] = json!(synced_layers);
    }
    if let Some(raw_path) = args
        .get("save_path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let guarded = guarded_output_path(ctx, raw_path)?;
        let pretty = proj
            .to_json_pretty()
            .map_err(|e| err_detail!(Degraded, format!("序列化动画工程失败: {e}")))?;
        if let Some(parent) = guarded.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| err_detail!(Degraded, format!("创建保存目录失败: {e}")))?;
        }
        std::fs::write(&guarded, pretty.as_bytes())
            .map_err(|e| err_detail!(Degraded, format!("写入动画工程 JSON 失败: {e}")))?;
        out["saved_path"] = json!(guarded.to_string_lossy());
    }
    Ok(out)
}

/// 6. `render_animation_frame`：渲染指定单帧预览（支持洋葱皮、代理缩放、沙箱落盘与 base64 返回）。
pub(super) fn read_render_animation_frame(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, args);
    let mut synced_layers = 0usize;
    if args.get("sync_doc_layers").and_then(Value::as_bool).unwrap_or(false) {
        let target_doc_id = args
            .get("doc_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| ctx.doc_id.clone());
        let bleed = args.get("auto_bleed_px").and_then(Value::as_u64).unwrap_or(2).min(16) as u32;
        synced_layers = sync_animation_tracks_from_doc(ctx, &doc_key, &target_doc_id, bleed)?;
    }
    let Some(proj) = store_get_project(&doc_key) else {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("当前文档（{doc_key}）尚未初始化动画工程 ⇒ 请先调用 create_animation")
        ));
    };
    let frame = parse_frame_flexible(args.get("frame"), proj.fps, proj.total_frames)?
        .unwrap_or(0.0)
        .max(0.0)
        .round()
        .min(proj.total_frames.saturating_sub(1) as f32) as u32;
    let onion_enabled = args
        .get("onion_skin")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let want_image = args
        .get("want_image")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let output_path_raw = args
        .get("output_path")
        .or_else(|| args.get("path"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    // 提前做路径沙箱校验，避免渲染完几百毫秒后再报路径拒绝
    let guarded_out = match output_path_raw {
        Some(raw_path) => Some(guarded_output_path(ctx, raw_path)?),
        None => None,
    };

    let contact_sheet = args
        .get("contact_sheet")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let smart_contact_sheet = args
        .get("smart_contact_sheet")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let samples = args
        .get("samples")
        .and_then(Value::as_u64)
        .unwrap_or(8)
        .clamp(2, 24) as u32;
    let cols = args
        .get("cols")
        .and_then(Value::as_u64)
        .unwrap_or(4)
        .clamp(1, 8) as u32;
    let thumb_max_w = args
        .get("thumb_max_w")
        .and_then(Value::as_u64)
        .unwrap_or(240)
        .clamp(48, 640) as u32;
    let ((w, h, rgba), cache_hit) = store_with_engine_mut(&doc_key, |engine| {
        if contact_sheet || smart_contact_sheet {
            Ok(if smart_contact_sheet {
                engine.render_smart_contact_sheet(samples, cols, thumb_max_w)
            } else {
                engine.render_contact_sheet(samples, cols, thumb_max_w)
            })
        } else {
            let w = engine.project().width;
            let h = engine.project().height;
            let rgba = if onion_enabled {
                engine.render_frame_with_onion_skin(
                    frame,
                    OnionSkinConfig {
                        enabled: true,
                        ..Default::default()
                    },
                )
            } else {
                engine.render_frame(frame)
            };
            Ok((w, h, rgba))
        }
    })?;

    let png = yanshi_render::png::encode_png_fast(w, h, &rgba)
        .ok_or_else(|| err_detail!(Degraded, "动画单帧 PNG 编码失败"))?;

    let mut out = json!({
        "doc_id": doc_key,
        "frame": frame,
        "contact_sheet": contact_sheet,
        "width": w,
        "height": h,
        "onion_skin": onion_enabled,
        "engine_cache_hit": cache_hit,
        "synced_doc_layers": synced_layers,
        "bytes": png.len(),
    });

    if let Some(guarded) = guarded_out {
        if let Some(parent) = guarded.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| err_detail!(Degraded, format!("创建输出目录失败: {e}")))?;
        }
        std::fs::write(&guarded, &png)
            .map_err(|e| err_detail!(Degraded, format!("写入单帧 PNG 失败: {e}")))?;
        out["output_path"] = json!(guarded.to_string_lossy());
        out["path"] = json!(guarded.to_string_lossy());
    }

    if want_image {
        out["image"] = json!({
            "mime_type": "image/png",
            "data": base64::encode(&png),
            "width": w,
            "height": h,
        });
    }
    Ok(out)
}

/// 7. `export_animation_video`：导出完整动画视频（MP4 / WebM Alpha / ProRes 4444 / GIF / APNG / PNG 序列）。
pub(super) fn write_export_animation_video(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, args);
    let raw_path = args
        .get("path")
        .or_else(|| args.get("output_path"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| err_detail!(InvalidArgument, "缺少必填参数 path（或 output_path）"))?;
    let guarded = guarded_output_path(ctx, raw_path)?;

    if let Some(seq_val) = args.get("shot_sequence").filter(|v| !v.is_null()) {
        let mut seq_obj = seq_val.clone();
        if let Some(root) = seq_obj.as_object_mut() {
            if !root.contains_key("title") {
                root.insert("title".to_owned(), Value::String("Untitled Sequence".to_owned()));
            }
            let mut first_dims: Option<(u64, u64, u64)> = None;
            if let Some(shots) = root.get_mut("shots").and_then(Value::as_array_mut) {
                for (shot_idx, shot) in shots.iter_mut().enumerate() {
                    if let Some(so) = shot.as_object_mut() {
                        // 支持 shot_id 别名或自动回退到 doc_id / shot_{idx}
                        if !so.contains_key("id") {
                            let inferred_id = so
                                .get("shot_id")
                                .or_else(|| so.get("doc_id"))
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .map(ToOwned::to_owned)
                                .unwrap_or_else(|| format!("shot_{shot_idx}"));
                            so.insert("id".to_owned(), Value::String(inferred_id));
                        }
                        // 支持直接引用 ANIMATION_STORE 中已建好的 doc_id（若 sync_doc_layers=true 先实时同步该镜头文档）
                        let mut resolved_total_frames: Option<u32> = None;
                        if so.get("project").map_or(true, Value::is_null) {
                            if let Some(sdoc) = so.get("doc_id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                                if args.get("sync_doc_layers").and_then(Value::as_bool).unwrap_or(false) {
                                    let bleed = args.get("auto_bleed_px").and_then(Value::as_u64).unwrap_or(2).min(16) as u32;
                                    let _ = sync_animation_tracks_from_doc(ctx, sdoc, sdoc, bleed);
                                }
                                let proj = store_get_project(sdoc).ok_or_else(|| {
                                    err_detail!(
                                        ReferenceNotFound,
                                        format!("shot_sequence 引用的镜头 doc_id `{sdoc}` 尚未初始化")
                                    )
                                })?;
                                resolved_total_frames = Some(proj.total_frames);
                                let pj = serde_json::to_value(&proj).map_err(|e| {
                                    err_detail!(Degraded, format!("序列化镜头 `{sdoc}` 失败: {e}"))
                                })?;
                                if first_dims.is_none() {
                                    first_dims = Some((proj.width as u64, proj.height as u64, proj.fps as u64));
                                }
                                so.insert("project".to_owned(), pj);
                            }
                            if let Some(path) = so.get("project_path").and_then(Value::as_str).filter(|_| resolved_total_frames.is_none()) {
                                if let Some(proj) = std::fs::read_to_string(path).ok().and_then(|t| AnimationProject::from_json_str(&t).ok()) {
                                    resolved_total_frames = Some(proj.total_frames);
                                    if first_dims.is_none() {
                                        first_dims = Some((proj.width as u64, proj.height as u64, proj.fps as u64));
                                    }
                                }
                            }
                        } else if let Some(p_obj) = so.get("project") {
                            if let Some(tf) = p_obj.get("total_frames").and_then(Value::as_u64) {
                                resolved_total_frames = Some(tf as u32);
                            }
                            if first_dims.is_none() {
                                if let (Some(w), Some(h), Some(f)) = (
                                    p_obj.get("width").and_then(Value::as_u64),
                                    p_obj.get("height").and_then(Value::as_u64),
                                    p_obj.get("fps").and_then(Value::as_u64),
                                ) {
                                    first_dims = Some((w, h, f));
                                }
                            }
                        }
                        // 支持 cross_transition_out 简写（cross_transition + cross_transition_frames + cross_transition_softness_px）
                        if !so.contains_key("cross_transition_out") {
                            if let Some(ct_str) = so.get("cross_transition").and_then(Value::as_str) {
                                let frames = so.get("cross_transition_frames").and_then(Value::as_u64).unwrap_or(12);
                                let soft = so.get("cross_transition_softness_px").and_then(Value::as_f64).unwrap_or(48.0);
                                so.insert(
                                    "cross_transition_out".to_owned(),
                                    json!({
                                        "kind": ct_str.trim().to_ascii_lowercase(),
                                        "frames": frames,
                                        "softness_px": soft
                                    }),
                                );
                            }
                        }
                        // 支持 transition_out 简写 { kind, duration_frames, color? } 与别名归一化
                        if let Some(to) = so.get_mut("transition_out").and_then(Value::as_object_mut) {
                            if let Some(k) = to.get("kind").and_then(Value::as_str).map(|s| s.to_ascii_lowercase()) {
                                let (norm_k, default_col): (&str, Option<[u8; 4]>) = match k.as_str() {
                                    "fade_black" => ("fade_color", Some([0, 0, 0, 255])),
                                    "fade_white" => ("fade_color", Some([255, 255, 255, 255])),
                                    "fade_paper" => ("fade_color", Some([244, 239, 226, 255])),
                                    "ink_wash" | "ink_wipe" => ("ink_wash_wipe", None),
                                    "iris" => ("iris_circle", None),
                                    "flash" => ("flash_cut", None),
                                    "dissolve" => ("glow_dissolve", None),
                                    _ => (k.as_str(), None),
                                };
                                to.insert("kind".to_owned(), Value::String(norm_k.to_owned()));
                                if let Some(col) = default_col {
                                    if !to.contains_key("color") {
                                        to.insert("color".to_owned(), json!(col));
                                    }
                                }
                            }
                            if let Some(cs) = to.get("color").and_then(Value::as_str) {
                                if let Some(rgba) = parse_hex_rgba(cs, 255) {
                                    to.insert("color".to_owned(), json!(rgba));
                                }
                            }
                            if !to.contains_key("start_frame") || !to.contains_key("end_frame") {
                                if let (Some(dur), Some(tf)) = (
                                    to.get("duration_frames").and_then(Value::as_f64),
                                    resolved_total_frames,
                                ) {
                                    let end_f = tf as f64;
                                    let start_f = (end_f - dur.max(1.0)).max(0.0);
                                    to.insert("start_frame".to_owned(), json!(start_f));
                                    to.insert("end_frame".to_owned(), json!(end_f));
                                }
                            }
                        }
                    }
                }
            }
            if let Some((w, h, f)) = first_dims {
                root.entry("width".to_owned()).or_insert_with(|| json!(w));
                root.entry("height".to_owned()).or_insert_with(|| json!(h));
                root.entry("fps".to_owned()).or_insert_with(|| json!(f));
            }
        }
        let mut seq: ShotSequence = serde_json::from_value(seq_obj)
            .map_err(|e| err_detail!(InvalidArgument, format!("解析 shot_sequence 失败: {e}")))?;
        let auto_foley = args.get("auto_foley").and_then(Value::as_bool).unwrap_or(false);
        let foley_ambience = args
            .get("foley_ambience")
            .and_then(Value::as_str)
            .and_then(parse_foley_kind);
        let mut foley_cues = parse_foley_cues_arg(args)?;
        if auto_foley {
            foley_cues.extend(seq.auto_generate_foley_cues(foley_ambience));
        }
        let extra_audio = parse_audio_tracks_arg(ctx, args)?;
        seq.audio_tracks.extend(extra_audio);
        let foley_cues_count = foley_cues.len();
        let mut _foley_wav_guard: Option<std::path::PathBuf> = None;
        if !foley_cues.is_empty() {
            let total_frames: u32 = seq
                .shots
                .iter()
                .map(|s| s.project.as_ref().map(|p| p.total_frames).unwrap_or(seq.fps * 3))
                .sum();
            let total_dur_sec = (total_frames as f32 / seq.fps.max(1) as f32).max(0.5);
            let wav_path = std::env::temp_dir().join(format!(
                "yanshi_mcp_seq_foley_{}.wav",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let clip = render_foley_wav(&foley_cues, total_dur_sec, &wav_path)
                .map_err(|e| err_detail!(Degraded, format!("合成自动 Foley 音轨失败: {e}")))?;
            seq.audio_tracks.push(clip);
            _foley_wav_guard = Some(wav_path);
        }
        let format = match args.get("format").and_then(Value::as_str) {
            Some("mp4" | "h264") => ExportFormat::Mp4H264,
            Some("hevc" | "h265" | "mp4_hevc_10bit" | "hevc_10bit") => ExportFormat::Mp4Hevc10Bit,
            Some("webp" | "animated_webp") => ExportFormat::AnimatedWebp,
            Some("webm" | "vp9_alpha") => ExportFormat::WebmVp9Alpha,
            Some("prores" | "mov") => ExportFormat::ProRes4444Alpha,
            Some("gif") => ExportFormat::Gif,
            Some("apng") => ExportFormat::Apng,
            Some("png_sequence" | "png") => ExportFormat::PngSequence,
            Some("otio" | "opentimelineio") => ExportFormat::OpenTimelineIo,
            Some("jianying" | "capcut" | "jy") => ExportFormat::JianYingDraft,
            _ => ExportFormat::from_path(&guarded),
        };
        let scale = args.get("scale").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.1, 2.0) as f32;
        let crf = args.get("crf").and_then(Value::as_u64).unwrap_or(18).clamp(0, 63) as u32;
        let cache_dir = args
            .get("cache_dir")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("yanshi_shot_cache"));
        let rep = export_shot_sequence(
            &seq,
            &guarded,
            ExportOptions {
                format,
                scale,
                crf,
                target_lufs: args.get("audio_target_lufs").and_then(Value::as_f64).map(|v| v as f32),
                hw_encoder: parse_hw_encoder_arg(args),
                video_bitrate_kbps: args.get("video_bitrate_kbps").and_then(Value::as_u64).map(|v| v as u32),
                ..Default::default()
            },
            Some(&cache_dir),
        )
        .map_err(|e| err_detail!(PreconditionFailed, format!("多镜头串片导出失败: {e}")))?;
        if let Some(wp) = _foley_wav_guard {
            let _ = std::fs::remove_file(wp);
        }
        let (qa_sheet_out, qa_labels) = if let Some(raw_qa) = args
            .get("qa_sheet_path")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            let qa_guarded = guarded_output_path(ctx, raw_qa)?;
            let tile_w = args.get("qa_tile_w").and_then(Value::as_u64).unwrap_or(420).clamp(160, 1280) as u32;
            let labels = export_qa_sequence_sheet(&seq, &qa_guarded, tile_w)
                .map_err(|e| err_detail!(Degraded, format!("导出多镜头 QA 接触表失败: {e}")))?;
            (Some(qa_guarded.to_string_lossy().into_owned()), Some(labels))
        } else {
            (None, None)
        };
        let mut seq_resp = json!({
            "ok": true,
            "mode": "shot_sequence",
            "path": guarded.to_string_lossy(),
            "output_path": guarded.to_string_lossy(),
            "foley_cues_count": foley_cues_count,
            "audio_tracks_count": seq.audio_tracks.len(),
            "report": rep,
        });
        if let Some(qp) = qa_sheet_out {
            seq_resp["qa_sheet_path"] = json!(qp);
        }
        if let Some(ql) = qa_labels {
            seq_resp["qa_labels"] = json!(ql);
        }
        return Ok(seq_resp);
    }

    let mut synced_doc_layers = 0usize;
    if args.get("sync_doc_layers").and_then(Value::as_bool).unwrap_or(false) {
        let target_doc_id = args
            .get("doc_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| ctx.doc_id.clone());
        let bleed = args.get("auto_bleed_px").and_then(Value::as_u64).unwrap_or(2).min(16) as u32;
        synced_doc_layers = sync_animation_tracks_from_doc(ctx, &doc_key, &target_doc_id, bleed)?;
    }
    let Some(proj) = store_get_project(&doc_key) else {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("当前文档（{doc_key}）尚未初始化动画工程 ⇒ 请先调用 create_animation")
        ));
    };

    let format = match args.get("format").and_then(Value::as_str) {
        Some("mp4" | "h264") => ExportFormat::Mp4H264,
            Some("hevc" | "h265" | "mp4_hevc_10bit" | "hevc_10bit") => ExportFormat::Mp4Hevc10Bit,
            Some("webp" | "animated_webp") => ExportFormat::AnimatedWebp,
        Some("webm" | "vp9_alpha") => ExportFormat::WebmVp9Alpha,
        Some("prores" | "mov") => ExportFormat::ProRes4444Alpha,
        Some("gif") => ExportFormat::Gif,
        Some("apng") => ExportFormat::Apng,
        Some("png_sequence" | "png") => ExportFormat::PngSequence,
        Some("otio" | "opentimelineio") => ExportFormat::OpenTimelineIo,
        Some("jianying" | "capcut" | "jy") => ExportFormat::JianYingDraft,
        _ => ExportFormat::from_path(&guarded),
    };
    let draft = args.get("draft").and_then(Value::as_bool).unwrap_or(false);
    let scale = args
        .get("scale")
        .and_then(Value::as_f64)
        .unwrap_or(if draft { 0.5 } else { 1.0 })
        .clamp(0.1, 2.0) as f32;
    let crf = args
        .get("crf")
        .and_then(Value::as_u64)
        .unwrap_or(18)
        .clamp(0, 63) as u32;
    let onion_enabled = args
        .get("onion_skin")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut cleanup_guard = DeleteTargetOnFailure::new(if format == ExportFormat::PngSequence {
        None
    } else {
        Some(guarded.clone())
    });

    let motion_blur_samples = args
        .get("motion_blur_samples")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 8) as u32;
    let shutter_angle_deg = args
        .get("shutter_angle_deg")
        .and_then(Value::as_f64)
        .unwrap_or(180.0)
        .clamp(0.0, 360.0) as f32;
    let start_frame = parse_frame_flexible(args.get("start_frame"), proj.fps, proj.total_frames)?
        .map(|v| v.max(0.0).round() as u32);
    let end_frame = parse_frame_flexible(args.get("end_frame"), proj.fps, proj.total_frames)?
        .map(|v| v.max(0.0).round() as u32);
    let auto_foley = args.get("auto_foley").and_then(Value::as_bool).unwrap_or(false);
    let foley_ambience = args
        .get("foley_ambience")
        .and_then(Value::as_str)
        .and_then(parse_foley_kind);
    let mut foley_cues = parse_foley_cues_arg(args)?;
    if auto_foley {
        let mut wrap_seq = ShotSequence::new(proj.title.clone(), proj.width, proj.height, proj.fps);
        wrap_seq.shots.push(ShotClip {
            id: "main".to_owned(),
            name: "main".to_owned(),
            project_path: None,
            project: Some(proj.clone()),
            transition_out: None,
            cross_transition_out: None,
            trim_start_frame: None,
            trim_end_frame: None,
            speed_scale: 1.0,
            reverse: false,
        });
        foley_cues.extend(wrap_seq.auto_generate_foley_cues(foley_ambience));
        // 若单镜头无转场且未指定环境音，则默认补一段柔和宣纸微风底噪，保证 auto_foley=true 必有成音
        if foley_cues.is_empty() {
            let dur = (proj.total_frames as f32 / proj.fps.max(1) as f32).max(0.5);
            foley_cues.push(FoleyCue {
                kind: foley_ambience.unwrap_or(FoleyKind::BambooWind),
                time_sec: 0.0,
                duration_sec: dur,
                gain: 0.32,
                pitch: 1.0,
                pan: 0.0,
            });
        }
    }
    let foley_cues_count = foley_cues.len();
    let mut audio_tracks: Vec<AudioClip> = parse_audio_tracks_arg(ctx, args)?;
    let mut temp_foley_wav: Option<std::path::PathBuf> = None;
    if !foley_cues.is_empty() {
        let dur_sec = (proj.total_frames as f32 / proj.fps.max(1) as f32).max(0.5);
        let wav_path = std::env::temp_dir().join(format!(
            "yanshi_mcp_foley_{}.wav",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        // OTIO 只记录素材引用，合成音轨需要和 .otio 一起保留。
        let keep_wav = format == ExportFormat::OpenTimelineIo;
        let wav_path = if keep_wav {
            let kept = guarded.with_extension("foley.wav");
            if let Some(parent) = kept.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| err_detail!(PreconditionFailed, format!("创建导出目录失败: {e}")))?;
            }
            kept
        } else {
            wav_path
        };
        let clip = render_foley_wav(&foley_cues, dur_sec, &wav_path)
            .map_err(|e| err_detail!(Degraded, format!("合成自动 Foley 音轨失败: {e}")))?;
        audio_tracks.push(clip);
        if !keep_wav {
            temp_foley_wav = Some(wav_path);
        }
    }

    let export_res = store_with_engine_mut(&doc_key, |engine| {
        let opts = ExportOptions {
            format,
            scale,
            crf,
            onion_skin: OnionSkinConfig {
                enabled: onion_enabled,
                ..Default::default()
            },
            fast_png: true,
            motion_blur_samples,
            shutter_angle_deg,
            start_frame,
            end_frame,
            target_lufs: args.get("audio_target_lufs").and_then(Value::as_f64).map(|v| v as f32),
            hw_encoder: parse_hw_encoder_arg(args),
            video_bitrate_kbps: args.get("video_bitrate_kbps").and_then(Value::as_u64).map(|v| v as u32),
        };
        if audio_tracks.is_empty() {
            export_animation(engine, &guarded, opts)
        } else {
            export_animation_with_audio(engine, &guarded, opts, &audio_tracks)
        }
        .map_err(|e| err_detail!(PreconditionFailed, format!("导出动画视频失败: {e}")))
    });
    if let Some(wp) = temp_foley_wav {
        let _ = std::fs::remove_file(wp);
    }
    let (report, cache_hit) = export_res?;

    cleanup_guard.disarm();

    let qa_sheet_out = if let Some(raw_qa) = args
        .get("qa_sheet_path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let qa_guarded = guarded_output_path(ctx, raw_qa)?;
        let tile_w = args.get("qa_tile_w").and_then(Value::as_u64).unwrap_or(420).clamp(160, 1280) as u32;
        yanshi_animation::export_qa_sheet(&proj, &qa_guarded, tile_w)
            .map_err(|e| err_detail!(Degraded, format!("导出 QA 接触表失败: {e}")))?;
        Some(qa_guarded.to_string_lossy().into_owned())
    } else {
        None
    };

    let file_bytes = std::fs::metadata(&guarded).map(|m| m.len()).unwrap_or(0);
    let mut resp = json!({
        "ok": true,
        "doc_id": doc_key,
        "path": guarded.to_string_lossy(),
        "output_path": guarded.to_string_lossy(),
        "format": format!("{:?}", report.format),
        "width": report.output_width,
        "height": report.output_height,
        "fps": report.fps,
        "frames_rendered": report.frames_rendered,
        "engine_cache_hit": cache_hit,
        "synced_doc_layers": synced_doc_layers,
        "foley_cues_count": foley_cues_count,
        "audio_tracks_count": audio_tracks.len(),
        "draft": draft,
        "bytes": file_bytes,
    });
    if let Some(qp) = qa_sheet_out {
        resp["qa_sheet_path"] = json!(qp);
    }
    Ok(resp)
}


/// 8. `extract_painting_animation_assets`：一键将当前 Yanshi 画布/图层或外部角色原画自动分件为
/// `head / eyes / mouth / torso / arm_l / arm_r / leg_l / leg_r / tail` 独立可复用动画图层（含关节轴心、
/// 关节防裂出血补边、质检图与 `rig_blueprint.json`），并可选自动装配进当前文档的动画工程。
pub(super) fn write_extract_painting_animation_assets(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, args);

    let profile = match args.get("profile").and_then(Value::as_str).unwrap_or("cartoon") {
        "biped" => yanshi_animation::CharacterProfile::Biped,
        "quadruped" => yanshi_animation::CharacterProfile::Quadruped,
        _ => yanshi_animation::CharacterProfile::CartoonMascot,
    };
    let seam_bleed_px = args
        .get("seam_bleed_px")
        .and_then(Value::as_u64)
        .unwrap_or(6)
        .min(24) as usize;
    let auto_import = args
        .get("auto_import")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let bg_image_path = args
        .get("bg_image_path")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty());

    let (w, h, rgba) = if let Some(img_path) = args
        .get("image_path")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
    {
        let loaded = yanshi_animation::load_image_rgba(img_path)
            .map_err(|e| err_detail!(InvalidArgument, format!("读取原画失败: {e}")))?;
        (loaded.width as usize, loaded.height as usize, loaded.pixels.clone())
    } else {
        let target_doc_id = if ctx.doc_id.is_empty() {
            doc_key.as_str()
        } else {
            ctx.doc_id.as_str()
        };
        let (doc_w, doc_h) = {
            let doc = ctx.workspace.document_mut(target_doc_id)?;
            (doc.state().width, doc.state().height)
        };
        let region = Bbox::new(0.0, 0.0, doc_w as f64, doc_h as f64);
        let from_layer_id = args
            .get("from_layer_id")
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty());
        let (rw, rh, px) = if let Some(lid) = from_layer_id {
            ctx.workspace
                .document_mut(target_doc_id)?
                .render_region_layer_rgba(region, lid)?
        } else {
            ctx.workspace
                .render_region_raw_active(target_doc_id, region, None)?
        };
        (rw as usize, rh as usize, px)
    };

    let out_dir = if let Some(raw_dir) = args
        .get("out_dir")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
    {
        guarded_output_path(ctx, raw_dir)?
    } else {
        std::env::temp_dir().join(format!("yanshi_parts_{doc_key}"))
    };

    if args.get("mode").and_then(Value::as_str) == Some("scene") {
        let bg_tol = args.get("bg_color_tol").and_then(Value::as_f64).unwrap_or(32.0) as f32;
        let min_px = args.get("min_obj_pixels").and_then(Value::as_u64).unwrap_or(250) as usize;
        let manifest = yanshi_animation::extract_scene_layers(&rgba, w, h, &out_dir, bg_tol, min_px)
            .map_err(|e| err_detail!(InvalidArgument, e))?;
        return Ok(json!({
            "doc_id": doc_key,
            "mode": "scene",
            "out_dir": out_dir.to_string_lossy(),
            "manifest": manifest,
        }));
    }

    let split = yanshi_animation::auto_split_character_parts(
        &rgba,
        w,
        h,
        yanshi_animation::PartSplitConfig {
            profile,
            seam_bleed_px,
            ..Default::default()
        },
    );
    let (metas, sheet_path) =
        yanshi_animation::save_split_parts_to_dir(&rgba, &split, &out_dir)
            .map_err(|e| err_detail!(InvalidArgument, e))?;

    if auto_import && !metas.is_empty() {
        let skinned_rig = args.get("skinned_rig").and_then(Value::as_bool).unwrap_or(true);
        let action_preset = yanshi_animation::RigActionPreset::from_name(
            args.get("action").and_then(Value::as_str).unwrap_or("idle_wave"),
        );
        let seq_segs: Option<Vec<yanshi_animation::ActionSegment>> = args
            .get("actions")
            .and_then(|v| {
                if let Some(s) = v.as_str() {
                    let segs = yanshi_animation::parse_action_sequence_spec(s);
                    if segs.is_empty() { None } else { Some(segs) }
                } else {
                    serde_json::from_value::<Vec<yanshi_animation::ActionSegment>>(v.clone()).ok().filter(|v| !v.is_empty())
                }
            });
        let facial_acting = args.get("facial_acting").and_then(Value::as_bool).unwrap_or(true);
        let facial_lib = if facial_acting {
            yanshi_animation::generate_facial_swap_frames(&metas, &out_dir).ok().flatten()
        } else {
            None
        };
        let proj = if let Some(segs) = seq_segs {
            yanshi_animation::build_sequenced_skinned_rig_project_ex(
                &format!("Action Blend Rig ({doc_key})"),
                1280,
                720,
                24,
                bg_image_path,
                &metas,
                240.0,
                660.0 - (h as f32),
                1.0,
                &segs,
                facial_lib.as_ref(),
            )
        } else if skinned_rig {
            yanshi_animation::build_skinned_rig_project_with_action(
                &format!("Auto-Split Skinned Rig ({doc_key})"),
                1280,
                720,
                24,
                72,
                bg_image_path,
                &metas,
                640.0 - (w as f32 * 0.5),
                660.0 - (h as f32),
                1.0,
                action_preset,
            )
        } else {
            yanshi_animation::build_articulated_rig_project(
            &format!("Auto-Split Rig ({doc_key})"),
            1280,
            720,
            24,
            72,
            bg_image_path,
            &metas,
            640.0 - (w as f32 * 0.5),
            660.0 - (h as f32),
            1.0,
        )
        };
        store_put_project(doc_key.clone(), proj);
    }

    Ok(json!({
        "doc_id": doc_key,
        "out_dir": out_dir.to_string_lossy(),
        "neck_y": split.neck_y,
        "hip_y": split.hip_y,
        "spine_x": split.spine_x,
        "part_count": metas.len(),
        "parts": metas,
        "inspection_sheet": sheet_path,
        "imported_to_animation": auto_import && !metas.is_empty(),
    }))
}

/// 9. `run_traditional_studio_qc`：运行传统动画律表校验（`validate_exposure_sheet`）与原画表保肢体切图质检（`audit_animation_qc`）。
pub(super) fn read_run_traditional_studio_qc(
    _ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;

    let mut out = serde_json::Map::new();
    let mut all_passed = true;

    if let Some(sheet_path) = args
        .get("sheet_path")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
    {
        let rows = args.get("rows").and_then(Value::as_u64).unwrap_or(2).max(1) as usize;
        let cols = args.get("cols").and_then(Value::as_u64).unwrap_or(4).max(1) as usize;
        let max_frozen = args.get("max_frozen").and_then(Value::as_u64).unwrap_or(4).max(1) as usize;
        let loaded = yanshi_animation::load_image_rgba(sheet_path)
            .map_err(|e| err_detail!(InvalidArgument, format!("读取原画表失败: {e}")))?;
        let cels = yanshi_animation::extract_cel_grid_preserve_parts(
            &loaded.pixels,
            loaded.width as usize,
            loaded.height as usize,
            rows,
            cols,
            false,
            360,
            false,
        );
        let idxs: Vec<usize> = (0..cels.len()).collect();
        let qc = yanshi_animation::audit_animation_qc(sheet_path, &cels, &idxs, max_frozen);
        all_passed &= qc.passed;
        out.insert("cel_qc".into(), serde_json::to_value(qc).unwrap_or(Value::Null));
    }

    if let Some(xs_val) = args.get("xsheet").filter(|v| !v.is_null()) {
        let sheet: yanshi_animation::ExposureSheet = serde_json::from_value(xs_val.clone())
            .map_err(|e| err_detail!(InvalidArgument, format!("xsheet 解析失败: {e}")))?;
        let max_hold = args.get("max_allowed_hold").and_then(Value::as_u64).unwrap_or(18) as u32;
        let rep = yanshi_animation::validate_exposure_sheet(&sheet, max_hold);
        all_passed &= rep.passed;
        out.insert("xsheet_audit".into(), serde_json::to_value(rep).unwrap_or(Value::Null));
    }

    if out.is_empty() {
        return Err(err_detail!(InvalidArgument, "至少提供 sheet_path 或 xsheet 之一"));
    }
    out.insert("passed".into(), Value::Bool(all_passed));
    Ok(Value::Object(out))
}

/// 10. `direct_animation_scene`：多角色互动导演编排（一键将多个静态原画角色自动分件、装配 DQS 软蒙皮、
/// 绑定真实 WAV 音频对口型、生成各自接地阴影与动态虚拟摄影机，写入当前文档的动画工程）。
pub(super) fn write_direct_animation_scene(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let args_obj = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, args_obj);
    let spec: yanshi_animation::StudioSceneSpec = serde_json::from_value(args.clone())
        .map_err(|e| err_detail!(InvalidArgument, format!("StudioSceneSpec 参数解析失败: {e}")))?;
    let work_dir = std::env::temp_dir().join(format!("yanshi_scene_dir_{doc_key}"));
    let proj = yanshi_animation::build_multi_actor_studio_project(&spec, &work_dir)
        .map_err(|e| err_detail!(InvalidArgument, e))?;
    let total_frames = proj.total_frames;
    let track_count = proj.tracks.len();
    store_put_project(doc_key.clone(), proj);
    Ok(json!({
        "doc_id": doc_key,
        "title": spec.title,
        "actor_count": spec.actors.len(),
        "track_count": track_count,
        "total_frames": total_frames,
        "camera_mode": spec.camera_mode,
        "work_dir": work_dir.to_string_lossy(),
    }))
}

/// 11. `direct_tv_episode`：电视动画多镜头剧集导演编排（一键串联多景别镜头、环境色融合、一拍二节奏、
/// 跨镜连续拟音+对白混音、SMPTE 标题安全框双语字幕与播出级质检报告，并可选直接渲染 MP4）。
pub(super) fn write_direct_tv_episode(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let args_obj = args
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "参数必须为 JSON 对象"))?;
    let doc_key = animation_doc_key(ctx, args_obj);
    let ep: yanshi_animation::TvEpisodeSpec = serde_json::from_value(args.clone())
        .map_err(|e| err_detail!(InvalidArgument, format!("TvEpisodeSpec 参数解析失败: {e}")))?;
    let work_dir = std::env::temp_dir().join(format!("yanshi_tv_ep_{doc_key}"));
    let (seq, qc) = yanshi_animation::build_tv_episode_sequence(&ep, &work_dir)
        .map_err(|e| err_detail!(InvalidArgument, e))?;
    let seq_json_path = work_dir.join("episode_sequence.json");
    if let Ok(raw) = serde_json::to_string_pretty(&seq) {
        let _ = std::fs::write(&seq_json_path, raw);
    }
    let mut rendered_mp4: Option<String> = None;
    if let Some(out_p) = args_obj.get("output_mp4").and_then(|v| v.as_str()) {
        let opts = yanshi_animation::ExportOptions {
            format: yanshi_animation::ExportFormat::Mp4H264,
            crf: 18,
            scale: 1.0,
            ..Default::default()
        };
        let cache_dir = work_dir.join("shot_cache");
        yanshi_animation::export_shot_sequence(&seq, std::path::Path::new(out_p), opts, Some(&cache_dir))
            .map_err(|e| err_detail!(InvalidArgument, format!("导出剧集 MP4 失败: {e}")))?;
        rendered_mp4 = Some(out_p.to_string());
    }
    Ok(json!({
        "doc_id": doc_key,
        "title": ep.title,
        "work_dir": work_dir.to_string_lossy(),
        "sequence_json": seq_json_path.to_string_lossy(),
        "output_mp4": rendered_mp4,
        "broadcast_qc": qc,
    }))
}

#[cfg(test)]
mod tests {
    use crate::document::{DocumentSettings, NewDocument};
    use crate::service::Workspace;
    use crate::tools::{ToolContext, ToolRegistry};
    use serde_json::json;

    #[test]
    fn mcp_animation_tools_end_to_end_with_layer_capture_and_sandbox() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        let doc_id = "anim_doc_e2e";
        ws.create_document(NewDocument::new(doc_id, 256, 144), "human:1", "s1")
            .expect("doc");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, doc_id, "human:1", "s1");

        // 1. Create animation project
        let res = registry.call(
            &mut ctx,
            "create_animation",
            &json!({
                "title": "MCP 联调测试",
                "width": 256,
                "height": 144,
                "fps": 12,
                "total_frames": 6
            }),
        );
        assert_eq!(res["ok"], json!(true), "create_animation: {res}");
        assert_eq!(res["total_frames"], json!(6));

        // 2. Add parent group
        let res_grp = registry.call(
            &mut ctx,
            "add_animation_track",
            &json!({
                "track_id": "hero_grp",
                "name": "主角元素组",
                "kind": "group"
            }),
        );
        assert_eq!(res_grp["ok"], json!(true), "add group: {res_grp}");

        // 3. Capture current Yanshi canvas directly as a child track of hero_grp
        let res_cap = registry.call(
            &mut ctx,
            "add_animation_track",
            &json!({
                "track_id": "canvas_capture",
                "parent_id": "hero_grp",
                "from_canvas": true,
                "z_index": 20
            }),
        );
        assert_eq!(res_cap["ok"], json!(true), "capture canvas: {res_cap}");
        assert_eq!(res_cap["track_count"], json!(2));

        // 4. Keyframe parent group translation + rotation
        let res_kf = registry.call(
            &mut ctx,
            "set_animation_keyframe",
            &json!({
                "target": "hero_grp",
                "frame": 5.0,
                "tx": 40.0,
                "ty": -15.0,
                "rot_deg": 18.0,
                "easing": "ease_in_out_cubic"
            }),
        );
        assert_eq!(res_kf["ok"], json!(true), "set keyframe: {res_kf}");

        // 5. Add ink_physics track + dynamic stroke
        let res_ink_tr = registry.call(
            &mut ctx,
            "add_animation_track",
            &json!({
                "track_id": "ink_layer",
                "kind": "ink_physics",
                "z_index": 30,
                "live_wet_bloom": true,
                "bloom_substeps_per_frame": 1
            }),
        );
        assert_eq!(res_ink_tr["ok"], json!(true), "add ink track: {res_ink_tr}");

        let res_stroke = registry.call(
            &mut ctx,
            "add_animation_ink_stroke",
            &json!({
                "track_id": "ink_layer",
                "points": [[40.0, 72.0, 0.7], [120.0, 64.0, 0.9], [200.0, 80.0, 0.5]],
                "start_frame": 0,
                "draw_frames": 4,
                "size_px": 18.0
            }),
        );
        assert_eq!(
            res_stroke["ok"],
            json!(true),
            "add ink stroke: {res_stroke}"
        );

        // 6. Inspect state
        let res_state = registry.call(&mut ctx, "get_animation_state", &json!({}));
        assert_eq!(
            res_state["ok"],
            json!(true),
            "get_animation_state: {res_state}"
        );
        assert_eq!(res_state["track_count"], json!(3));

        // 6b. Update canvas_capture with motion_path + reveal_mask + in/out trim window
        let res_mp = registry.call(
            &mut ctx,
            "add_animation_track",
            &json!({
                "track_id": "ribbon_track",
                "parent_id": "hero_grp",
                "kind": "static_shapes",
                "z_index": 25,
                "in_frame": 1,
                "out_frame": 5,
                "motion_path": {
                    "points": [[0.0, 0.0], [20.0, -10.0], [40.0, 5.0]],
                    "start_frame": 1.0,
                    "end_frame": 5.0,
                    "auto_orient": true
                },
                "reveal_mask": {
                    "kind": "scroll_unroll",
                    "feather_px": 12.0,
                    "progress": 0.0
                },
                "shapes": [{
                    "shape": "circle",
                    "cx": 64.0,
                    "cy": 64.0,
                    "radius": 24.0,
                    "fill": [200, 60, 40, 255]
                }]
            }),
        );
        assert_eq!(res_mp["ok"], json!(true), "add ribbon_track: {res_mp}");

        let res_rkf = registry.call(
            &mut ctx,
            "set_animation_keyframe",
            &json!({
                "target": "ribbon_track",
                "frame": 5.0,
                "skew_x_deg": 10.0,
                "reveal_progress": 1.0,
                "easing": "ease_out_quad"
            }),
        );
        assert_eq!(res_rkf["ok"], json!(true), "set reveal keyframe: {res_rkf}");

        // 6b2. Add vertical CJK text track with drop_shadow & water_ripple particles
        let res_txt = registry.call(
            &mut ctx,
            "add_animation_track",
            &json!({
                "track_id": "ink_title_test",
                "kind": "text",
                "text": "水墨动画",
                "x": 220.0,
                "y": 16.0,
                "font_size": 22.0,
                "font_family": "serif",
                "vertical": true,
                "typewriter": true,
                "color": [25, 25, 28, 255],
                "effects": {
                    "drop_shadow": {"dx": 2.0, "dy": 2.0, "blur_px": 2.0, "color": [0, 0, 0, 120]}
                }
            }),
        );
        assert_eq!(res_txt["ok"], json!(true), "add text track: {res_txt}");

        let res_pt = registry.call(
            &mut ctx,
            "add_animation_track",
            &json!({
                "track_id": "ripples_test",
                "kind": "particles",
                "particle_kind": "water_ripple",
                "count": 6,
                "color": [70, 80, 90, 140]
            }),
        );
        assert_eq!(res_pt["ok"], json!(true), "add particles track: {res_pt}");

        // 6c. Render contact sheet in one MCP call
        let res_cs = registry.call(
            &mut ctx,
            "render_animation_frame",
            &json!({
                "contact_sheet": true,
                "samples": 4,
                "cols": 2,
                "thumb_max_w": 128,
                "want_image": true
            }),
        );
        assert_eq!(res_cs["ok"], json!(true), "contact_sheet: {res_cs}");
        assert_eq!(res_cs["contact_sheet"], json!(true));
        assert!(res_cs["image"]["data"].is_string());

        // 7. Render single frame with onion skin
        let res_rf = registry.call(
            &mut ctx,
            "render_animation_frame",
            &json!({
                "frame": 3,
                "onion_skin": true,
                "want_image": true
            }),
        );
        assert_eq!(
            res_rf["ok"],
            json!(true),
            "render_animation_frame: {res_rf}"
        );
        assert_eq!(res_rf["width"], json!(256));
        assert!(res_rf["image"]["data"].is_string());

        // 8. Export path sandbox must reject paths outside temp/export dir
        let res_bad = registry.call(
            &mut ctx,
            "export_animation_video",
            &json!({
                "path": "/etc/yanshi_anim_forbidden.mp4"
            }),
        );
        assert_eq!(
            res_bad["ok"],
            json!(false),
            "sandbox must reject /etc: {res_bad}"
        );

        // 9. Export real MP4 into temp_dir
        let out_mp4 = std::env::temp_dir().join("yanshi_mcp_anim_e2e_test.mp4");
        let _ = std::fs::remove_file(&out_mp4);
        let res_exp = registry.call(
            &mut ctx,
            "export_animation_video",
            &json!({
                "path": out_mp4.to_string_lossy().to_string(),
                "format": "mp4",
                "crf": 22
            }),
        );
        assert_eq!(res_exp["ok"], json!(true), "export mp4: {res_exp}");
        assert!(out_mp4.exists(), "MP4 file must exist on disk");
        let meta = std::fs::metadata(&out_mp4).expect("mp4 metadata");
        assert!(
            meta.len() > 500,
            "MP4 should be non-empty: {} bytes",
            meta.len()
        );
        let _ = std::fs::remove_file(&out_mp4);
    }

    #[test]
    fn mcp_animation_ergonomics_batch_overrides_preview_strict_errors_and_flexible_time() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        let doc_id = "anim_doc_ergonomics";
        ws.create_document(NewDocument::new(doc_id, 320, 180), "human:1", "s1")
            .expect("doc");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, doc_id, "human:1", "s1");

        // 1. One-shot create_animation with preset + overrides + smart_contact_sheet preview
        let res = registry.call(
            &mut ctx,
            "create_animation",
            &json!({
                "preset": "guofeng_darkroom",
                "width": 240,
                "height": 135,
                "fps": 24,
                "total_frames": 48,
                "smart_contact_sheet": true,
                "samples": 4,
                "cols": 2,
                "thumb_max_w": 120,
                "overrides": {
                    "post_process": { "film_grain": 0.12, "letterbox_ratio": 2.39 },
                    "track_patches": [
                        { "track_id": "gf_figure", "in_frame": "0.5s", "out_frame": "100%" }
                    ]
                }
            }),
        );
        assert_eq!(res["ok"], json!(true), "one-shot preset+overrides+preview: {res}");
        let b64 = res["preview_contact_sheet"]["image_base64_png"]
            .as_str()
            .unwrap_or("");
        assert!(b64.len() > 200, "smart_contact_sheet base64 PNG should be embedded");

        // 2. Strict error on malformed rim_light (no silent swallow!)
        let bad_rim = registry.call(
            &mut ctx,
            "add_animation_track",
            &json!({
                "track_id": "gf_figure",
                "effects": {
                    "rim_light": { "color": "not_a_valid_color_string", "intensity": 1.0 }
                }
            }),
        );
        assert_eq!(
            bad_rim["ok"],
            json!(false),
            "malformed rim_light color must fail explicitly instead of silently dropping"
        );

        // 3. Batch track update + params scoped object + hex color in rim_light + array slots
        let batch_res = registry.call(
            &mut ctx,
            "add_animation_track",
            &json!({
                "tracks": [
                    {
                        "track_id": "gf_figure",
                        "effects": {
                            "rim_light": { "follow_light": true, "color": "#FFD888", "width_px": 7.0, "intensity": 1.2 }
                        }
                    },
                    {
                        "track_id": "scoped_badge",
                        "kind": "text",
                        "z_index": 30,
                        "in_frame": "0.25s",
                        "out_frame": "75%",
                        "params": {
                            "text": "SCOPED",
                            "x": 40,
                            "y": 30,
                            "font_size": 18,
                            "color": "#FFF0D0"
                        }
                    },
                    {
                        "track_id": "face_slots",
                        "kind": "slot_switch",
                        "z_index": 31,
                        "slots": [
                            { "name": "idle", "width": 16, "height": 16 }
                        ],
                        "cues": [
                            { "frame": 0, "slot": "idle" }
                        ]
                    }
                ]
            }),
        );
        assert_eq!(batch_res["ok"], json!(true), "batch tracks + params + array slots: {batch_res}");

        // 4. Flexible time in set_animation_keyframe ("1.0s" & "50%")
        let kf_res = registry.call(
            &mut ctx,
            "set_animation_keyframe",
            &json!({
                "target": "scoped_badge",
                "keyframes": [
                    { "frame": "0.5s", "tx": 10.0, "easing": "ease_out_cubic" },
                    { "frame": "50%", "tx": 40.0, "easing": "ease_in_cubic" }
                ]
            }),
        );
        assert_eq!(kf_res["ok"], json!(true), "flexible time keyframes: {kf_res}");
    }

    #[test]
    fn mcp_animation_engine_cache_flexible_time_percent_coords_and_oneshot_export() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        let doc_id = "anim_doc_cache_and_ergo";
        ws.create_document(NewDocument::new(doc_id, 320, 180), "human:1", "s1")
            .expect("doc");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, doc_id, "human:1", "s1");

        let tmp_seq_dir = std::env::temp_dir().join("yanshi_mcp_oneshot_seq_test");
        let _ = std::fs::remove_dir_all(&tmp_seq_dir);

        // 1. One-shot create_animation with preview_contact_sheet + export_path (png_sequence)
        //    preview_contact_sheet builds engine (cache_hit=false), export in same call reuses it (cache_hit=true)
        let create_res = registry.call(
            &mut ctx,
            "create_animation",
            &json!({
                "width": 160,
                "height": 90,
                "fps": 24,
                "total_frames": 48,
                "tracks": [
                    {
                        "track_id": "pl_center",
                        "kind": "point_light",
                        "x": "50%",
                        "y": "50%",
                        "radius": 60.0,
                        "intensity": 1.2
                    }
                ],
                "preview_contact_sheet": true,
                "samples": 4,
                "cols": 2,
                "thumb_max_w": 80,
                "export_path": tmp_seq_dir.to_string_lossy(),
                "export_format": "png_sequence"
            }),
        );
        assert_eq!(create_res["ok"], json!(true), "one-shot create+preview+export: {create_res}");
        assert_eq!(create_res["preview_contact_sheet"]["engine_cache_hit"], json!(false));
        assert_eq!(create_res["export"]["engine_cache_hit"], json!(true));
        assert_eq!(create_res["export"]["frames_rendered"], json!(48));
        let _ = std::fs::remove_dir_all(&tmp_seq_dir);

        // 2. render_animation_frame with percentage time "50%" hits cached engine
        let rf1 = registry.call(
            &mut ctx,
            "render_animation_frame",
            &json!({
                "frame": "50%",
                "want_image": false
            }),
        );
        assert_eq!(rf1["engine_cache_hit"], json!(true), "cached engine hit expected: {rf1}");
        assert_eq!(rf1["frame"], json!(24)); // round(0.5 * 47) = 24

        // 3. Mutate camera with flexible time "1.0s" and percentage coords "50%" -> invalidates cache
        let kf_cam = registry.call(
            &mut ctx,
            "set_animation_keyframe",
            &json!({
                "target": "camera",
                "frame": "1.0s",
                "x": "50%",
                "y": "50%",
                "zoom": 1.15
            }),
        );
        assert_eq!(kf_cam["ok"], json!(true), "camera flexible time & percent coords: {kf_cam}");
        assert_eq!(kf_cam["frame"], json!(24.0));

        // 4. First render after mutation misses cache (rebuilds), second render hits cache again
        let rf2 = registry.call(
            &mut ctx,
            "render_animation_frame",
            &json!({ "frame": "0.5s", "want_image": false }),
        );
        assert_eq!(rf2["engine_cache_hit"], json!(false), "cache must invalidate after mutation: {rf2}");
        assert_eq!(rf2["frame"], json!(12));

        let rf3 = registry.call(
            &mut ctx,
            "render_animation_frame",
            &json!({ "frame": "1.5s", "want_image": false }),
        );
        assert_eq!(rf3["engine_cache_hit"], json!(true), "second render after rebuild must hit cache: {rf3}");
        assert_eq!(rf3["frame"], json!(36));

        // 5. export_animation_video with flexible time range "0.5s".."1.0s" reuses cached engine
        let tmp_range_dir = std::env::temp_dir().join("yanshi_mcp_range_seq_test");
        let _ = std::fs::remove_dir_all(&tmp_range_dir);
        let exp_res = registry.call(
            &mut ctx,
            "export_animation_video",
            &json!({
                "path": tmp_range_dir.to_string_lossy(),
                "format": "png_sequence",
                "start_frame": "0.5s",
                "end_frame": "1.0s"
            }),
        );
        assert_eq!(exp_res["ok"], json!(true), "flexible range export: {exp_res}");
        assert_eq!(exp_res["engine_cache_hit"], json!(true));
        assert_eq!(exp_res["frames_rendered"], json!(13)); // frames 12..=24
        let _ = std::fs::remove_dir_all(&tmp_range_dir);
    }

    #[test]
    fn mcp_animation_ergonomics_text_percent_shapes_rig_and_shot_sequence() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        let doc_id = "ergo_shot_a";
        ws.create_document(NewDocument::new(doc_id, 320, 180), "human:1", "s1")
            .expect("doc");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, doc_id, "human:1", "s1");

        // 1. Text with "50%" x/y + shapes with color/radius/start_width/tapered_stroke 3-tuples + rig with string easing
        let res1 = registry.call(
            &mut ctx,
            "create_animation",
            &json!({
                "doc_id": "ergo_shot_a",
                "title": "Shot A",
                "width": 320,
                "height": 180,
                "fps": 24,
                "total_frames": 12,
                "tracks": [
                    {
                        "track_id": "t_center",
                        "kind": "text",
                        "text": "偃师",
                        "x": "50%",
                        "y": "50%",
                        "align": "center",
                        "font_size": 28,
                        "font_family": "sans-regular",
                        "color": "#FFFFFF"
                    },
                    {
                        "track_id": "t_shapes",
                        "kind": "static_shapes",
                        "shapes": [
                            { "type": "rect", "x": 10.0, "y": 10.0, "width": 60.0, "height": 30.0, "color": "#224466" },
                            { "type": "ring", "cx": 160.0, "cy": 90.0, "radius": 40.0, "thickness": 2.0, "color": "#E4C387" },
                            { "type": "polyline", "points": [[20, 20], [100, 20]], "start_width": 2.0, "end_width": 4.0, "color": "#FF3B30" },
                            { "type": "tapered_stroke", "points": [[40, 120, 2.0], [160, 80, 6.0], [280, 120, 2.0]], "color": "#64E8FF" }
                        ]
                    },
                    {
                        "track_id": "t_rig",
                        "kind": "rigged",
                        "rig": {
                            "bones": [
                                {
                                    "name": "root",
                                    "parent": null,
                                    "local_x": 160.0,
                                    "local_y": 140.0,
                                    "length": 40.0,
                                    "angle_deg": {
                                        "default_value": -90.0,
                                        "keyframes": [
                                            { "frame": 0.0, "value": -95.0, "easing": "ease_in_out_cubic" },
                                            { "frame": 11.0, "value": -85.0, "easing": "apple_ease" }
                                        ]
                                    }
                                }
                            ],
                            "attachments": [
                                {
                                    "bone_id": "root",
                                    "z_order": 1,
                                    "visual": { "shape": "capsule", "radius_start": 6.0, "radius_end": 4.0, "color": "#E4C387" }
                                }
                            ]
                        }
                    }
                ]
            }),
        );
        assert_eq!(res1["ok"], json!(true), "create_animation with ergonomic shorthands: {res1}");
        let proj_a = super::store_get_project("ergo_shot_a").expect("ergo_shot_a stored");
        let text_x = proj_a.tracks.iter().find_map(|t| match &t.content {
            yanshi_animation::TrackKind::Text { x, .. } => Some(x),
            _ => None,
        });
        assert_eq!(text_x, Some(&160.0), "text x='50%' must resolve to 160.0 on 320px canvas");

        // 2. Second shot + shot_sequence referencing doc_id + transition_out shorthand
        let res2 = registry.call(
            &mut ctx,
            "create_animation",
            &json!({
                "doc_id": "ergo_shot_b",
                "width": 320,
                "height": 180,
                "fps": 24,
                "total_frames": 10,
                "background_rgba": [10, 12, 16, 255]
            }),
        );
        assert_eq!(res2["ok"], json!(true), "create_animation shot b: {res2}");

        let tmp_seq_dir = std::env::temp_dir().join("yanshi_mcp_shot_seq_docid_test");
        let _ = std::fs::remove_dir_all(&tmp_seq_dir);
        let exp_seq = registry.call(
            &mut ctx,
            "export_animation_video",
            &json!({
                "path": tmp_seq_dir.to_string_lossy(),
                "format": "png_sequence",
                "shot_sequence": {
                    "shots": [
                        {
                            "shot_id": "s1",
                            "doc_id": "ergo_shot_a",
                            "transition_out": { "kind": "fade_black", "duration_frames": 4 }
                        },
                        {
                            "shot_id": "s2",
                            "doc_id": "ergo_shot_b"
                        }
                    ]
                }
            }),
        );
        assert_eq!(exp_seq["ok"], json!(true), "shot_sequence by doc_id + fade_black shorthand: {exp_seq}");
        let _ = std::fs::remove_dir_all(&tmp_seq_dir);
    }

    #[test]
    fn mcp_doc_layers_puppet25d_blend_mode_sync_and_diagnostics_bridge() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        let doc_id = "anim_bridge_e2e";
        ws.create_document(NewDocument::new(doc_id, 128, 96), "human:1", "s1")
            .expect("doc");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, doc_id, "human:1", "s1");

        // 创建两个带不同混合模式的真实文档图层并落笔
        let lid1 = "layer_default".to_owned();
        let sp = registry.call(
            &mut ctx,
            "set_property",
            &json!({"layer_id": lid1, "key": "blend_mode", "value": "multiply"}),
        );
        assert_eq!(sp["ok"], json!(true), "set_property failed: {sp}");
        let st_draw = registry.call(
            &mut ctx,
            "draw_stroke",
            &json!({
                "layer_id": lid1,
                "data": {
                    "color": "#1a2024",
                    "width": 14.0,
                    "points": [[30.0, 48.0], [90.0, 48.0]]
                }
            }),
        );
        assert_eq!(st_draw["ok"], json!(true), "draw_stroke failed: {st_draw}");

        // 1. import_doc_layers 保留 source_layer_id 与 Multiply 混合模式
        let c_res = registry.call(
            &mut ctx,
            "create_animation",
            &json!({
                "title": "文档分层桥接测试",
                "width": 128,
                "height": 96,
                "fps": 12,
                "total_frames": 8,
                "import_doc_layers": true,
                "auto_bleed_px": 2
            }),
        );
        assert_eq!(c_res["ok"], json!(true), "create_animation: {c_res}");
        let proj = super::store_get_project(doc_id).expect("proj");
        let linked = proj
            .tracks
            .iter()
            .find(|t| matches!(&t.content, yanshi_animation::TrackKind::BitmapRgba { source_layer_id: Some(id), .. } if id == &lid1))
            .expect("imported layer must retain source_layer_id");
        assert_eq!(linked.blend_mode, yanshi_animation::BlendMode::Multiply);

        // 2. 直接把文档图层导入为 Puppet25D 轨道并写参数关键帧
        let p_res = registry.call(
            &mut ctx,
            "add_animation_track",
            &json!({
                "track_id": "hero_puppet",
                "name": "文档人偶",
                "kind": "puppet_25d",
                "from_doc_layers": true,
                "breath_cycle_sec": 2.0,
                "blink_at_secs": [0.3]
            }),
        );
        assert_eq!(p_res["ok"], json!(true), "add puppet_25d: {p_res}");

        let kf_res = registry.call(
            &mut ctx,
            "set_animation_keyframe",
            &json!({
                "target": "hero_puppet",
                "frame": 4,
                "puppet_params": { "HeadYaw": 0.65, "EyeLook": [0.3, -0.2] }
            }),
        );
        assert_eq!(kf_res["ok"], json!(true), "set puppet keyframe: {kf_res}");

        // 3. get_animation_state 支持 sync_doc_layers 实时同步并返回 diagnostics
        let st_res = registry.call(
            &mut ctx,
            "get_animation_state",
            &json!({ "sync_doc_layers": true }),
        );
        assert_eq!(st_res["ok"], json!(true), "get_animation_state: {st_res}");
        assert!(st_res["diagnostics"]["performance_grade"].is_string());
        assert!(st_res["synced_doc_layers"].as_u64().unwrap_or(0) >= 1);

        // 4. inspect_pixel_ops 反查命中落笔像素 (60, 48) 与未命中点 (10, 10)
        let hit = registry.call(&mut ctx, "inspect_pixel_ops", &json!({"x": 60.0, "y": 48.0, "radius": 4.0}));
        assert_eq!(hit["ok"], json!(true), "inspect_pixel_ops hit: {hit}");
        assert!(hit["count"].as_u64().unwrap_or(0) >= 1, "expected stroke hit at (60,48): {hit}");
        assert_eq!(hit["matches"][0]["layer_id"], json!(lid1));
        let miss = registry.call(&mut ctx, "inspect_pixel_ops", &json!({"x": 5.0, "y": 5.0, "radius": 2.0}));
        assert_eq!(miss["count"], json!(0), "expected 0 hits at (5,5): {miss}");
    }


    #[test]
    fn mcp_puppet_sync_rig_keyframes_auto_crop_and_auto_foley() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        ws.create_document(NewDocument::new("bridge_v2", 320, 240), "agent:t", "s1")
            .unwrap();
        let reg = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "bridge_v2", "agent:t", "s1");

        // 1. 画两层文档：角色脸部 + 独立道具小星
        assert_eq!(
            reg.call(&mut ctx, "create_layer", &json!({"layer_id": "face_head", "name": "脸", "type": "raster", "z_index": 10}))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "draw_shape", &json!({
                "layer_id": "face_head",
                "data": { "geometry": { "kind": "ellipse", "bbox": [110.0, 70.0, 100.0, 100.0] }, "color": "#F5B971" }
            }))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "create_layer", &json!({"layer_id": "prop_star", "name": "星", "type": "raster", "z_index": 20}))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "draw_shape", &json!({
                "layer_id": "prop_star",
                "data": { "geometry": { "kind": "ellipse", "bbox": [20.0, 20.0, 40.0, 40.0] }, "color": "#FFD166" }
            }))["ok"],
            json!(true)
        );

        // 1.5 校验 inspect_pixel_ops 能精准命中 draw_shape 的 bbox 对象
        let hit = reg.call(&mut ctx, "inspect_pixel_ops", &json!({ "x": 160.0, "y": 120.0, "radius": 4.0 }));
        assert_eq!(hit["ok"], json!(true));
        assert!(hit["total_hits"].as_u64().unwrap_or(0) >= 1, "inspect_pixel_ops 应命中 face_head: {hit}");
        assert_eq!(hit["matches"][0]["layer_id"], json!("face_head"));

        // 2. 初始化动画 + Puppet25D + Rig2D（使用 parent_id 别名测试） + 骨骼锁定自动裁切道具
        assert_eq!(
            reg.call(&mut ctx, "create_animation", &json!({"width": 320, "height": 240, "fps": 12, "total_frames": 12}))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "add_animation_track", &json!({
                "track_id": "face_puppet",
                "kind": "puppet_25d",
                "from_doc_layers": true,
                "layer_ids": ["face_head"],
                "breath_cycle_sec": 2.0
            }))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "add_animation_track", &json!({
                "track_id": "arm_rig",
                "kind": "rigged",
                "rig": {
                    "bones": [
                        { "id": "arm", "parent_id": null, "local_x": 160.0, "local_y": 120.0, "length": 60.0, "angle_deg": { "default_value": 0.0, "keyframes": [] } },
                        { "id": "hand", "parent_id": "arm", "local_x": 60.0, "local_y": 0.0, "length": 16.0, "angle_deg": { "default_value": 0.0, "keyframes": [] } }
                    ],
                    "attachments": []
                }
            }))["ok"],
            json!(true)
        );
        // 骨骼锁定 + 省略 transform ⇒ 自动紧致裁切并居中锚点
        assert_eq!(
            reg.call(&mut ctx, "add_animation_track", &json!({
                "track_id": "star_locked",
                "kind": "bitmap",
                "from_layer_id": "prop_star",
                "parent_id": "arm_rig",
                "parent_bone_id": "hand"
            }))["ok"],
            json!(true)
        );

        // 3. 通过 set_animation_keyframe 直接写 Rig2D bone_angles 关键帧
        assert_eq!(
            reg.call(&mut ctx, "set_animation_keyframe", &json!({
                "target": "arm_rig",
                "frame": 6,
                "easing": "ease_in_out_quad",
                "bone_angles": { "arm": -45.0, "hand": 45.0 }
            }))["ok"],
            json!(true)
        );

        // 4. 在文档 face_head 追加红点后，通过 render_animation_frame(sync_doc_layers=true) 验证 Puppet25D 实时回流同步
        assert_eq!(
            reg.call(&mut ctx, "draw_shape", &json!({
                "layer_id": "face_head",
                "data": { "geometry": { "kind": "ellipse", "bbox": [150.0, 110.0, 20.0, 20.0] }, "color": "#E63946" }
            }))["ok"],
            json!(true)
        );
        let rf = reg.call(&mut ctx, "render_animation_frame", &json!({
            "frame": 6,
            "sync_doc_layers": true,
            "want_image": false
        }));
        assert_eq!(rf["ok"], json!(true));
        assert!(rf["synced_doc_layers"].as_u64().unwrap_or(0) >= 1, "Puppet25D 部件应被实时同步: {rf}");

        // 5. 校验 bone_angles 关键帧与 auto_crop 尺寸已落盘到工程
        let st = reg.call(&mut ctx, "get_animation_state", &json!({"include_json": true}));
        let tracks = st["project"]["tracks"].as_array().unwrap();
        let star_tr = tracks.iter().find(|t| t["id"] == "star_locked").unwrap();
        let star_w = star_tr["content"]["width"].as_u64().unwrap();
        assert!(star_w < 100, "auto_crop 应将 320px 全画布裁切到道具紧致尺寸，实际 width={star_w}");
        let rig_tr = tracks.iter().find(|t| t["id"] == "arm_rig").unwrap();
        let arm_kfs = rig_tr["content"]["rig"]["bones"][0]["angle_deg"]["keyframes"].as_array().unwrap();
        assert_eq!(arm_kfs.len(), 1);
        assert_eq!(arm_kfs[0]["value"], json!(-45.0));

        // 6. 校验 export_animation_video(auto_foley=true + foley_cues)
        let out_mp4 = std::env::temp_dir().join("yanshi_mcp_bridge_v2_test.mp4");
        let exp = reg.call(&mut ctx, "export_animation_video", &json!({
            "output_path": out_mp4.to_string_lossy(),
            "sync_doc_layers": true,
            "auto_foley": true,
            "foley_ambience": "bamboo_wind",
            "foley_cues": [{ "kind": "guqin_pluck", "time_sec": 0.25, "gain": 0.9 }]
        }));
        assert_eq!(exp["ok"], json!(true), "export failed: {exp}");
        assert_eq!(exp["output_path"], exp["path"]);
        assert!(exp["foley_cues_count"].as_u64().unwrap_or(0) >= 2);
        let _ = std::fs::remove_file(&out_mp4);
    }

    #[test]
    fn mcp_autocrop_sync_visual_collisions_camera_preset_and_multishot_qa() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        ws.create_document(NewDocument::new("shot_a", 320, 240), "agent:t", "s1")
            .unwrap();
        ws.create_document(NewDocument::new("shot_b", 320, 240), "agent:t", "s1")
            .unwrap();
        let reg = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "shot_a", "agent:t", "s1");

        // 1. 画一个道具层并用 auto_crop=true 建轨，验证后续改画后 sync_doc_layers 仍保持紧致裁切
        assert_eq!(
            reg.call(&mut ctx, "create_layer", &json!({"layer_id": "prop_fan", "name": "折扇", "type": "raster", "z_index": 10}))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "draw_shape", &json!({
                "layer_id": "prop_fan",
                "data": { "geometry": { "kind": "ellipse", "bbox": [40.0, 40.0, 50.0, 50.0] }, "color": "#E76F51" }
            }))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "create_animation", &json!({
                "width": 320,
                "height": 240,
                "fps": 12,
                "total_frames": 12,
                "camera_preset": { "kind": "slow_push_in", "start_zoom": 1.0, "end_zoom": 1.25 }
            }))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "add_animation_track", &json!({
                "track_id": "fan_cropped",
                "kind": "bitmap",
                "from_layer_id": "prop_fan",
                "auto_crop": true
            }))["ok"],
            json!(true)
        );
        // 往文档层补一笔后 sync_doc_layers=true，校验仍保持紧致裁切且同步计数 >= 1
        assert_eq!(
            reg.call(&mut ctx, "draw_shape", &json!({
                "layer_id": "prop_fan",
                "data": { "geometry": { "kind": "ellipse", "bbox": [55.0, 55.0, 20.0, 20.0] }, "color": "#F4A261" }
            }))["ok"],
            json!(true)
        );
        let st = reg.call(&mut ctx, "get_animation_state", &json!({
            "include_json": true,
            "sync_doc_layers": true,
            "audit_collisions": true
        }));
        assert_eq!(st["ok"], json!(true));
        assert_eq!(st["synced_doc_layers"], json!(1));
        assert!(st["diagnostics"]["visual_collisions"].is_array());
        let fan_tr = st["project"]["tracks"].as_array().unwrap().iter().find(|t| t["id"] == "fan_cropped").unwrap();
        assert!(fan_tr["content"]["width"].as_u64().unwrap() < 120, "同步后应继续保持紧致裁切");
        assert!(st["project"]["camera"]["zoom"]["keyframes"].as_array().unwrap().len() >= 2, "camera_preset 应生成真实 zoom 关键帧");

        // 2. 初始化第二个镜头 shot_b，验证 shot_sequence 模式支持 sync_doc_layers + qa_sheet_path + auto_foley
        let mut ctx_b = ToolContext::new(&mut ws, "shot_b", "agent:t", "s1");
        assert_eq!(
            reg.call(&mut ctx_b, "create_animation", &json!({
                "width": 320,
                "height": 240,
                "fps": 12,
                "total_frames": 12,
                "camera_preset": "handheld_breath"
            }))["ok"],
            json!(true)
        );
        let seq_mp4 = std::env::temp_dir().join("yanshi_mcp_seq_qa_test.mp4");
        let seq_qa = std::env::temp_dir().join("yanshi_mcp_seq_qa_test.png");
        let exp = reg.call(&mut ctx_b, "export_animation_video", &json!({
            "output_path": seq_mp4.to_string_lossy(),
            "qa_sheet_path": seq_qa.to_string_lossy(),
            "sync_doc_layers": true,
            "auto_foley": true,
            "foley_ambience": "bamboo_wind",
            "shot_sequence": {
                "title": "Dual Shot QA",
                "shots": [
                    { "id": "s1", "doc_id": "shot_a", "transition_out": { "kind": "fade_paper", "duration_frames": 4 } },
                    { "id": "s2", "doc_id": "shot_b" }
                ]
            }
        }));
        assert_eq!(exp["ok"], json!(true), "shot_sequence export failed: {exp}");
        assert_eq!(exp["qa_sheet_path"], json!(seq_qa.to_string_lossy()));
        assert!(seq_qa.exists(), "多镜头 QA 接触表 PNG 应已落盘");
        assert!(exp["foley_cues_count"].as_u64().unwrap_or(0) >= 1);
        assert!(exp["audio_tracks_count"].as_u64().unwrap_or(0) >= 1);
        let _ = std::fs::remove_file(&seq_mp4);
        let _ = std::fs::remove_file(&seq_qa);
    }

    #[test]
    fn mcp_perf_sync_seq_cache_and_camera_preset_keyframe() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        ws.create_document(NewDocument::new("perf_sync", 320, 240), "agent:t", "s1")
            .unwrap();
        let reg = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "perf_sync", "agent:t", "s1");

        assert_eq!(
            reg.call(&mut ctx, "create_layer", &json!({"layer_id": "bg", "name": "底", "type": "raster", "z_index": 0}))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "draw_shape", &json!({
                "layer_id": "bg",
                "data": { "geometry": { "kind": "rect", "bbox": [0.0, 0.0, 320.0, 240.0] }, "color": "#FAF3E0" }
            }))["ok"],
            json!(true)
        );
        assert_eq!(
            reg.call(&mut ctx, "create_animation", &json!({
                "width": 320,
                "height": 240,
                "fps": 24,
                "total_frames": 24,
                "import_doc_layers": true
            }))["ok"],
            json!(true)
        );

        // 连续两次 sync_doc_layers=true：第二次命中 O(1) SYNC_SEQ_CACHE，结果一致
        let s1 = reg.call(&mut ctx, "get_animation_state", &json!({"sync_doc_layers": true}));
        let s2 = reg.call(&mut ctx, "get_animation_state", &json!({"sync_doc_layers": true}));
        assert_eq!(s1["ok"], json!(true));
        assert_eq!(s2["ok"], json!(true));
        assert_eq!(s1["synced_doc_layers"], json!(1));
        assert_eq!(s2["synced_doc_layers"], json!(1));

        // 通过 set_animation_keyframe(target="camera", camera_preset=...) 动态切换运镜预设
        let cam = reg.call(&mut ctx, "set_animation_keyframe", &json!({
            "target": "camera",
            "camera_preset": "whip_zoom_beat"
        }));
        assert_eq!(cam["ok"], json!(true));
        assert_eq!(cam["camera_preset_applied"], json!(true));
        assert!(cam["zoom_keyframes"].as_u64().unwrap_or(0) >= 2);
    }

    #[test]
    fn mcp_track_clone_extrapolation_and_cross_transition_export() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        ws.create_document(NewDocument::new("shot_x1", 160, 120), "agent:t", "s1")
            .unwrap();
        ws.create_document(NewDocument::new("shot_x2", 160, 120), "agent:t", "s1")
            .unwrap();
        let reg = ToolRegistry::full();
        let mut ctx1 = ToolContext::new(&mut ws, "shot_x1", "agent:t", "s1");

        assert_eq!(
            reg.call(&mut ctx1, "create_animation", &json!({
                "width": 160, "height": 120, "fps": 12, "total_frames": 18
            }))["ok"],
            json!(true)
        );
        let add_lead = reg.call(&mut ctx1, "add_animation_track", &json!({
            "track_id": "lead_cloud",
            "name": "主云",
            "kind": "group"
        }));
        assert_eq!(add_lead["ok"], json!(true), "add_lead failed: {add_lead}");
        // 设置 transform 关键帧 + ping_pong 外推
        let set_kfs = reg.call(&mut ctx1, "set_animation_keyframe", &json!({
            "target": "lead_cloud",
            "keyframes": [
                { "frame": 0, "transform": { "tx": 0.0 }, "easing": "ease_in_out_sine" },
                { "frame": 6, "transform": { "tx": 60.0 }, "easing": "ease_out_quart" }
            ]
        }));
        assert_eq!(set_kfs["ok"], json!(true), "set_kfs failed: {set_kfs}");
        let set_ext = reg.call(&mut ctx1, "set_animation_keyframe", &json!({
            "target": "lead_cloud",
            "extrapolation": "ping_pong"
        }));
        assert_eq!(set_ext["ok"], json!(true), "set_ext failed: {set_ext}");
        assert_eq!(set_ext["extrapolation"], json!("ping_pong"));

        // 克隆轨道并做 time_offset + time_scale + reverse_keyframes
        let cloned = reg.call(&mut ctx1, "add_animation_track", &json!({
            "track_id": "echo_cloud",
            "name": "跟云",
            "clone_from_track_id": "lead_cloud",
            "time_offset": 2.0,
            "time_scale": 1.5,
            "reverse_keyframes": true
        }));
        assert_eq!(cloned["ok"], json!(true), "clone_from_track_id failed: {cloned}");
        assert_eq!(cloned["cloned_from"], json!("lead_cloud"));

        let st = reg.call(&mut ctx1, "get_animation_state", &json!({ "include_json": true }));
        let tracks = st["project"]["tracks"].as_array().unwrap();
        let echo = tracks.iter().find(|t| t["id"] == "echo_cloud").unwrap();
        assert_eq!(echo["transform"]["extrapolation"], json!("ping_pong"));
        let echo_kfs = echo["transform"]["keyframes"].as_array().unwrap();
        assert_eq!(echo_kfs.len(), 2);
        // 原始 [0->0, 6->60] 反转后为 [0->60, 6->0]，再 *1.5 + 2.0 => [2.0->60, 11.0->0]
        assert!((echo_kfs[0]["frame"].as_f64().unwrap() - 2.0).abs() < 1e-4);
        assert!((echo_kfs[0]["value"]["tx"].as_f64().unwrap() - 60.0).abs() < 1e-4);
        assert!((echo_kfs[1]["frame"].as_f64().unwrap() - 11.0).abs() < 1e-4);
        assert!((echo_kfs[1]["value"]["tx"].as_f64().unwrap() - 0.0).abs() < 1e-4);

        // 第二个镜头 + A/B cross_transition(ink_wash_dissolve) 导出验证
        let mut ctx2 = ToolContext::new(&mut ws, "shot_x2", "agent:t", "s1");
        assert_eq!(
            reg.call(&mut ctx2, "create_animation", &json!({
                "width": 160, "height": 120, "fps": 12, "total_frames": 12
            }))["ok"],
            json!(true)
        );
        let out_mp4 = std::env::temp_dir().join("yanshi_mcp_cross_trans_test.mp4");
        let exp = reg.call(&mut ctx2, "export_animation_video", &json!({
            "output_path": out_mp4.to_string_lossy(),
            "shot_sequence": {
                "title": "Cross Transition Test",
                "shots": [
                    {
                        "id": "s1",
                        "doc_id": "shot_x1",
                        "cross_transition": "ink_wash_dissolve",
                        "cross_transition_frames": 4,
                        "cross_transition_softness_px": 24.0
                    },
                    { "id": "s2", "doc_id": "shot_x2" }
                ]
            }
        }));
        assert_eq!(exp["ok"], json!(true), "cross_transition export failed: {exp}");
        assert!(out_mp4.exists(), "cross_transition MP4 should exist");
        let _ = std::fs::remove_file(&out_mp4);

        // 摄像头程序化冲击震动与手持漂移 MCP 接入验证
        let sh = reg.call(&mut ctx2, "set_animation_keyframe", &json!({
            "target": "camera",
            "add_shake": {
                "start_frame": 2,
                "duration_frames": 8,
                "amplitude_px": 14.0,
                "rotation_deg": 1.5,
                "frequency_hz": 16.0,
                "decay": 2.0
            },
            "handheld_amp_px": 3.5,
            "handheld_freq_hz": 1.6
        }));
        assert_eq!(sh["ok"], json!(true), "camera shake failed: {sh}");
        assert_eq!(sh["shakes_count"], json!(1));
        assert!((sh["handheld_amp_px"].as_f64().unwrap() - 3.5).abs() < 1e-4);

        // Quint/Circ 缓动与 BPM 节拍一键吸附验证
        drop(ctx2);
        let mut ctx1_b = ToolContext::new(&mut ws, "shot_x1", "agent:t", "s1");
        let qk = reg.call(&mut ctx1_b, "set_animation_keyframe", &json!({
            "target": "lead_cloud",
            "keyframes": [
                { "frame": 11.4, "transform": { "tx": 25.0 }, "easing": "ease_out_quint" },
                { "frame": 23.6, "transform": { "tx": 80.0 }, "easing": "ease_in_out_circ" }
            ]
        }));
        assert_eq!(qk["ok"], json!(true), "quint/circ keyframe failed: {qk}");
        let snap = reg.call(&mut ctx1_b, "set_animation_keyframe", &json!({
            "snap_to_bpm": 120.0,
            "bpm_subdivision": 1.0,
            "add_beat_markers": true
        }));
        assert_eq!(snap["ok"], json!(true), "snap_to_bpm failed: {snap}");
        assert!(snap["snapped_keyframes"].as_u64().unwrap_or(0) >= 1);
        assert!(snap["markers_count"].as_u64().unwrap_or(0) >= 1);

        // Camera follow_track_id & clear_follow 验证
        let flw = reg.call(&mut ctx1_b, "set_animation_keyframe", &json!({
            "target": "camera",
            "follow_track_id": "lead_cloud",
            "follow_damping": 0.7,
            "follow_deadzone_px": 24.0,
            "follow_offset_x": 15.0
        }));
        assert_eq!(flw["ok"], json!(true), "camera follow failed: {flw}");
        assert_eq!(flw["follow_track_id"], json!("lead_cloud"));
        let clr = reg.call(&mut ctx1_b, "set_animation_keyframe", &json!({
            "target": "camera",
            "clear_follow": true
        }));
        assert_eq!(clr["ok"], json!(true), "camera clear_follow failed: {clr}");
        assert!(clr["follow_track_id"].is_null());
    }

    #[test]
    fn mcp_animation_accepts_kind_params_and_post_process_keyframes() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        let doc_id = "anim_doc_kind_params";
        ws.create_document(NewDocument::new(doc_id, 64, 48), "human:1", "s1")
            .expect("doc");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, doc_id, "human:1", "s1");
        let mut call = |tool: &str, args: serde_json::Value| {
            let res = registry.call(&mut ctx, tool, &args);
            assert_eq!(res["ok"], json!(true), "{tool}: {res}");
            res
        };

        call("create_animation", json!({
            "width": 64,
            "height": 48,
            "fps": 12,
            "total_frames": 12,
            "post_process": { "lut_preset": "teal_orange", "contrast": 1.2 },
            "post_process_keyframes": [
                { "frame": 8, "post_process": { "exposure_flash": 0.6 }, "easing": "ease_out" },
                { "frame": 0, "post_process": { "lut_strength": 0.2 } }
            ]
        }));
        let project = super::store_get_project(doc_id).expect("project");
        assert_eq!(project.post_process.lut_strength, 1.0);
        let keys = &project.post_process_keyframes;
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].frame, 0.0);
        assert_eq!(keys[0].value.lut_strength, 0.2);
        assert_eq!(keys[1].value.exposure_flash, 0.6);
        assert_eq!(keys[1].value.contrast, 1.2);
        assert_eq!(keys[1].value.lut_strength, 1.0);

        let sub = serde_json::to_value(yanshi_animation::AnimationProject::new("sub", 32, 32, 12, 6)).unwrap();
        for args in [
            json!({ "track_id": "t", "kind": "text", "text": "arc", "path_points": [[0, 20], [32, 4], [64, 20]], "screen_space": true }),
            json!({ "track_id": "r", "kind": "rigged", "rig": { "bones": [] }, "gait_style": "cartoon_run" }),
            json!({ "track_id": "b", "kind": "bitmap_sequence", "paths": ["/media/a.png"], "hold": 2, "time_remap": [[0, 0], [11, 5]] }),
            json!({ "track_id": "v", "kind": "video_clip", "video_path": "/media/v.mp4", "trim_start_sec": 0.5 }),
            json!({ "track_id": "p", "kind": "precomp", "project": sub, "time_offset_frames": 3, "clip_rect": [0, 0, 32, 32] }),
            json!({ "track_id": "c", "kind": "cable", "x0": 0, "y0": "10%", "x1": 60, "y1": 20 }),
            json!({ "track_id": "f", "kind": "cel_fx", "fx_kind": "slash_arc", "start_frame": 2 }),
        ] {
            call("add_animation_track", args);
        }
        let project = super::store_get_project(doc_id).expect("project");
        let get = |id: &str| serde_json::to_value(project.tracks.iter().find(|t| t.id == id).expect(id)).unwrap();
        assert_eq!(get("t")["screen_space"], json!(true));
        assert!(get("t")["content"]["path_points"].is_array());
        assert_eq!(get("b")["content"]["frame_paths"], json!(["/media/a.png"]));
        assert!(get("b")["time_remap"].is_object());
        assert_eq!(get("v")["content"]["trim_in_sec"], json!(0.5));
        assert_eq!(get("f")["content"]["params"]["kind"], json!("slash_arc"));

        call("set_animation_keyframe", json!({ "target": "t", "frame": 6, "tx": 4.0, "snap_to_bpm": 120, "beats_per_bar": 3 }));
        let out = std::env::temp_dir().join(format!("yanshi_mcp_otio_{}.otio", std::process::id()));
        call("export_animation_video", json!({ "path": out, "audio_volume": 0.5, "audio_loop": false }));
        let _ = std::fs::remove_file(&out);

        let res = registry.call(&mut ctx, "add_animation_track", &json!({ "track_id": "s", "kind": "rigged", "spine_json_path": "/missing/spine.json" }));
        assert!(res.to_string().contains("读取 Spine JSON 失败"), "{res}");
        let _ = std::fs::remove_file(super::animation_persist_path(doc_id));
    }

    #[test]
    fn mcp_animation_persists_under_workspace_root() {
        let root = std::env::temp_dir().join(format!("yanshi_anim_root_{}", std::process::id()));
        let mut ws = Workspace::with_file_store(&root, DocumentSettings::default()).expect("workspace");
        let doc_id = "anim_doc_persist";
        ws.create_document(NewDocument::new(doc_id, 32, 32), "human:1", "s1")
            .expect("doc");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, doc_id, "human:1", "s1");
        let res = registry.call(&mut ctx, "create_animation", &json!({ "width": 32, "height": 32, "total_frames": 2 }));
        assert_eq!(res["ok"], json!(true), "create_animation: {res}");
        assert!(root.join("animations").join("anim_doc_persist.anim.json").is_file());
        drop(ws);
        let _ = std::fs::remove_dir_all(&root);
    }
}
