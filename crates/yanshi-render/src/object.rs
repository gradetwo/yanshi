//! 对象 → 渲染图元解析（设计文档 4.2）。

use crate::brush::{BrushSpec, StrokeGeometry, StrokePoint};
use crate::color::LinearRgba;
use crate::path::{FillRule, PathSeg, Subpath};
use serde_json::Value;
use yanshi_core::{Bbox, BlobHash, Object, ObjectType, Transform};

/// 形状种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    /// 矩形。
    Rect,
    /// 椭圆。
    Ellipse,
    /// 多边形。
    Polygon,
    /// 路径（子路径 + 三次 Bézier 段，曲线/路径一期）。
    Path,
}

/// **修图（Retouch）引擎侧真正实现的种类** ✓（第 1000+ 轮 ✓）。
pub const RETOUCH_KINDS: [&str; 4] = ["clone_stamp", "heal", "smudge", "erase"];

/// **液化（Liquify）引擎侧真正实现的模式** ✓（第 1000+ 轮 ✓）。
pub const LIQUIFY_KINDS: [&str; 3] = ["push", "twirl", "pinch"];

/// **纹理填充的来源**（`fill_region(texture=…)` 的**对象**形态 ✓）。
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeTexture {
    /// 源位图的 blob 哈希（内容寻址 ✓，与 `raster_patch` 同一条解码路 ✓）。
    pub blob: BlobHash,
    /// 源矩形（**文档坐标** ✓）：位图铺在这块矩形上 ✓，取样时按它换算到像素 ✓。
    pub source: Bbox,
    /// 源位图**像素宽**（解码校验用 ✓，与 `raster_patch` 的 `width` 同口径 ✓）。
    pub width: u32,
    /// 源位图**像素高**（同上）。
    pub height: u32,
    /// MIME（解码分派用 ✓；缺省 `image/x-yanshi-raw` ✓，与 `raster_patch` 一致 ✓）。
    pub mime_type: String,
    /// **纹理合成模式** ✓（外部第 81 次的正式需求）：
    pub mode: String,
    /// `patch` 模式的块边长（像素 ✓；缺省 **24** ✓）。
    pub patch: u32,
    /// `patch` 模式的重叠宽度（像素 ✓；缺省 **6** ✓）。
    pub overlap: u32,
    /// `patch` 模式每块试几个候选（缺省 **200** ✓）。
    pub candidates: u32,
    /// **调用方给的亮度渐变参考** ✓（外部第 82 次的正式需求；第 436 轮定下的路线）：
    pub brightness_ramp: Option<(String, f32, f32)>,
    /// **按位置匹配源亮度** ✓（外部第 82 次的正式需求）：候选块的平均亮度要贴近
    pub brightness_match: bool,
    /// `patch` 模式的重叠怎么缝：`"linear"`（缺省）/ `"min_error"`（**按行最小误差切** ✓）。
    pub seam: String,
    /// **每块平铺的随机位移强度** ✓（`0.0..=1.0`，缺省 **0** = 原样平铺 ✓）。
    pub jitter: f64,
}

/// **位图补丁的合成算子**（Y26-001 路线 B）：与 W3C 混合模式（`BlendMode`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PatchBlend {
    /// source-over（缺省，老语义）。
    #[default]
    SourceOver,
    /// destination-out（纯橡皮补丁）。
    Erase,
}

/// 渲染图元。
#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    /// 笔触（笔刷 + 笔迹）。
    Stroke {
        /// 笔迹几何。
        geometry: StrokeGeometry,
        /// 笔刷参数。
        brush: BrushSpec,
    },
    /// 形状（填充 + 可选描边）。
    Shape {
        /// 形状种类。
        kind: ShapeKind,
        /// **羽化半径（像素）** ✓：0 = 不羽化 ✓（缺省 ✓）。
        feather: f64,
        /// **纹理来源** ✓：`None` ⇒ 纯色填充 ✓（**缺省 ⇒ 逐字节不变** ✓，硬要求 ✓）；
        texture: Option<ShapeTexture>,
        /// 形状外接盒（文档坐标）。
        bbox: Bbox,
        /// 多边形顶点（`kind = Polygon` 时使用；`kind = Path` 时恒空，
        points: Vec<(f64, f64)>,
        /// 子路径列（仅 `kind = Path` 时非空；其余 kind 恒空）。
        subpaths: Vec<Subpath>,
        /// 填充规则（仅 `kind = Path` 有意义；缺省 evenodd）。
        fill_rule: FillRule,
        /// 载荷里是否显式给了填充色（仅 `kind = Path` 有意义）：
        has_fill: bool,
        /// 填充色（直通线性）。
        color: LinearRgba,
        /// 描边宽度（像素，0 表示不描边）。
        stroke_width: f64,
        /// 描边颜色。
        stroke_color: Option<LinearRgba>,
    },
    /// 文本（设计 4.2：`text` / `font` / `size` / `color` / `align`）。
    Text {
        /// 文本内容（`\n` 换行）。
        text: String,
        /// 字体名（暂只用内置字体）。
        font: String,
        /// 字号（像素高度）。
        size: f64,
        /// 颜色（直通线性）。
        color: LinearRgba,
        /// 对齐：`left` / `center` / `right`。
        align: String,
        /// 左上角位置（文档坐标）。
        position: (f64, f64),
    },
    /// 调整对象：作用于同图层中位于其下方的内容。
    Adjustment {
        /// `adjustment_type`。
        kind: String,
        /// 参数。
        params: Value,
    },
    /// 滤镜对象。
    Filter {
        /// `filter_name`。
        name: String,
        /// 参数。
        params: Value,
    },
    /// 位图补丁（AI 语义工具输出、`import_image`）。
    RasterPatch {
        /// blob 引用。
        blob: BlobHash,
        /// 位图宽。
        width: u32,
        /// 位图高。
        height: u32,
        /// 放置位置（文档坐标左上角）。
        offset: (f64, f64),
        /// 待施加的画布仿射（画布原点枢轴，已折平）。
        transform: yanshi_core::bake::Affine2D,
        /// MIME 类型（内核目前只支持 `image/x-yanshi-raw`）。
        mime_type: String,
        /// **分块索引哈希** ✓（第 181 轮 ✓）：有它 ⇒ 渲染**只解覆盖请求区域**的块 ✓
        tiles: Option<String>,
        /// RAW 展开记录（`data.raw_develop`，相机 RAW 导入时落账）：对象层
        raw_develop: Option<Value>,
        /// 合成算子（`data.blend`，Y26-001 路线 B）：缺省 `SourceOver`；
        blend: PatchBlend,
    },
    /// 压平基底（bake_layer 的产物）：画布 1:1 的单张位图 + 累积仿射。
    BakedBase {
        /// blob 引用（PNG，直通 RGBA8，与图层离屏缓冲同构直存）。
        blob: BlobHash,
        /// 位图宽（画布宽）。
        width: u32,
        /// 位图高（画布高）。
        height: u32,
        /// 产生该基底的 BakeLayer 原子 seq（缺 Blob 严格报错里的 bake_seq）。
        bake_seq: u64,
        /// 水位：该基底覆盖的原子 seq 上界。
        source_up_to_seq: u64,
        /// 累积仿射（画布原点枢轴）；IDENTITY 时走 1:1 直贴路。
        transform: yanshi_core::bake::Affine2D,
    },
    /// 修图（clone_stamp）：从**同一图层已绘制内容**按偏移采样后盖回。
    Retouch {
        /// 修图类型（`clone_stamp` / `heal`）。
        kind: String,
        /// 采样点列。
        points: Vec<(f64, f64)>,
        /// 采样偏移（源 = 目标 + offset）。
        offset: (f64, f64),
        /// 笔刷大小。
        size: f64,
        /// 硬度（0=软边，1=硬边）。
        hardness: f64,
        /// 不透明度。
        opacity: f64,
        /// 抖动。
        jitter: f64,
        /// 涂抹半径（仅 `smudge` 使用：每 stamp 沿笔迹后退多少像素采样）。
        smudge_length: f64,
        /// **沉积量**（0..1，缺省 0 ＝ 只拖不补）✓：`> 0` 时把被拖过去的色往**更实**压一点 ✓
        deposit: f64,
    },
    /// 基础液化：把笔迹范围内的像素按方向推开（推力）。
    Liquify {
        /// 模式：`push`（推力）/ `twirl`（旋转）/ `pinch`（收缩，负强度即膨胀）。
        mode: String,
        /// 笔迹点列。
        points: Vec<(f64, f64)>,
        /// 影响半径（直径 = `size`）。
        size: f64,
        /// 强度（0..2；`pinch` 允许负值表示膨胀）。
        strength: f64,
        /// 方向（`push` 使用；单位向量，归一化后使用）。
        direction: (f64, f64),
    },
    /// 无法渲染。
    Unsupported {
        /// 原因（用于告警与可观测性）。
        reason: String,
    },
}

/// 解析对象的渲染图元。
pub fn parse_object(object: &Object) -> Primitive {
    if object.data.get("baked_base").and_then(Value::as_bool) == Some(true) {
        let blob = object
            .data
            .get("blob_hash")
            .and_then(Value::as_str)
            .and_then(|v| v.parse::<BlobHash>().ok());
        return match blob {
            Some(blob) => Primitive::BakedBase {
                blob,
                width: object
                    .data
                    .get("width")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32,
                height: object
                    .data
                    .get("height")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32,
                bake_seq: object
                    .data
                    .get("bake_seq")
                    .and_then(Value::as_u64)
                    .unwrap_or_else(|| {
                        object
                            .data
                            .get("source_up_to_seq")
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                    }),
                source_up_to_seq: object
                    .data
                    .get("source_up_to_seq")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                transform: yanshi_core::bake::Affine2D::IDENTITY,
            },
            None => Primitive::Unsupported {
                reason: "baked_base 缺少合法 blob_hash".to_owned(),
            },
        };
    }
    match object.object_type {
        ObjectType::Stroke => parse_stroke(&object.data),
        ObjectType::Path => parse_path(&object.data),
        ObjectType::Shape => parse_shape(&object.data),
        ObjectType::Adjustment => {
            let kind = object
                .data
                .get("adjustment_type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let params = object.data.get("params").cloned().unwrap_or(Value::Null);
            if kind.is_empty() {
                Primitive::Unsupported {
                    reason: "adjustment 缺少 adjustment_type".to_owned(),
                }
            } else {
                Primitive::Adjustment { kind, params }
            }
        }
        ObjectType::Filter => {
            let name = object
                .data
                .get("filter_name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let params = object.data.get("params").cloned().unwrap_or(Value::Null);
            if name.is_empty() {
                Primitive::Unsupported {
                    reason: "filter 缺少 filter_name".to_owned(),
                }
            } else {
                Primitive::Filter { name, params }
            }
        }
        ObjectType::RasterPatch => parse_raster_patch(&object.data),
        ObjectType::Text => {
            let position = object
                .data
                .get("position")
                .map(|value| {
                    if let Some(pair) = value.as_array() {
                        (
                            pair.first().and_then(Value::as_f64).unwrap_or(0.0),
                            pair.get(1).and_then(Value::as_f64).unwrap_or(0.0),
                        )
                    } else {
                        (
                            value.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                            value.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                        )
                    }
                })
                .or_else(|| {
                    object
                        .data
                        .get("bbox")
                        .and_then(Bbox::from_value)
                        .map(|b| (b.x, b.y))
                })
                .unwrap_or((0.0, 0.0));
            Primitive::Text {
                text: object
                    .data
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                font: object
                    .data
                    .get("font")
                    .and_then(Value::as_str)
                    .unwrap_or("builtin")
                    .to_owned(),
                size: object
                    .data
                    .get("size")
                    .and_then(Value::as_f64)
                    .unwrap_or(24.0)
                    .max(1.0),
                color: object
                    .data
                    .get("color")
                    .map(parse_color)
                    .unwrap_or([1.0, 1.0, 1.0, 1.0]),
                align: object
                    .data
                    .get("align")
                    .and_then(Value::as_str)
                    .unwrap_or("left")
                    .to_owned(),
                position,
            }
        }
        ObjectType::Retouch => {
            let kind = object
                .data
                .get("retouch_type")
                .and_then(Value::as_str)
                .unwrap_or("clone_stamp")
                .to_owned();
            let points: Vec<(f64, f64)> = object
                .data
                .get("points")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| {
                            let pair = value.as_array()?;
                            Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if points.is_empty() {
                Primitive::Unsupported {
                    reason: "retouch 缺少 points".to_owned(),
                }
            } else {
                let offset = object
                    .data
                    .get("source_offset")
                    .and_then(Value::as_array)
                    .map(|pair| {
                        (
                            pair.first().and_then(Value::as_f64).unwrap_or(0.0),
                            pair.get(1).and_then(Value::as_f64).unwrap_or(0.0),
                        )
                    })
                    .unwrap_or((0.0, 0.0));
                Primitive::Retouch {
                    kind,
                    points,
                    offset,
                    size: object
                        .data
                        .get("size")
                        .and_then(Value::as_f64)
                        .unwrap_or(24.0),
                    hardness: object
                        .data
                        .get("hardness")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.6),
                    opacity: object
                        .data
                        .get("opacity")
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0),
                    jitter: object
                        .data
                        .get("jitter")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    smudge_length: object
                        .data
                        .get("smudge_length")
                        .and_then(Value::as_f64)
                        .unwrap_or(12.0),
                    deposit: object
                        .data
                        .get("deposit")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                }
            }
        }
        ObjectType::Liquify => {
            let points: Vec<(f64, f64)> = object
                .data
                .get("points")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| {
                            let pair = value.as_array()?;
                            Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let direction = object
                .data
                .get("direction")
                .and_then(Value::as_array)
                .map(|pair| {
                    (
                        pair.first().and_then(Value::as_f64).unwrap_or(0.0),
                        pair.get(1).and_then(Value::as_f64).unwrap_or(0.0),
                    )
                })
                .unwrap_or((0.0, 0.0));
            let mode = object
                .data
                .get("liquify_type")
                .or_else(|| object.data.get("mode"))
                .and_then(Value::as_str)
                .unwrap_or("push")
                .to_owned();
            let known = matches!(mode.as_str(), "push" | "twirl" | "pinch");
            if points.is_empty() {
                Primitive::Unsupported {
                    reason: "liquify 缺少 points".to_owned(),
                }
            } else if !known {
                Primitive::Unsupported {
                    reason: format!("液化模式未实现: {mode}（内核支持 push/twirl/pinch）"),
                }
            } else if mode == "push" && direction.0 == 0.0 && direction.1 == 0.0 {
                Primitive::Unsupported {
                    reason: "push 模式缺少 direction（或为零向量）".to_owned(),
                }
            } else {
                Primitive::Liquify {
                    mode,
                    points,
                    size: object
                        .data
                        .get("size")
                        .and_then(Value::as_f64)
                        .unwrap_or(80.0),
                    strength: object
                        .data
                        .get("strength")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.5),
                    direction,
                }
            }
        }
        ObjectType::Instance | ObjectType::Group => Primitive::Unsupported {
            reason: "实例/组引用解析属 Phase 5（9 章）".to_owned(),
        },
    }
}

const PATH_SUBDIVISIONS: usize = 16;

/// **把路径铺平成折线** ✓（`nodes[{x,y,in,out}]` + `closed` ⇒ 点序列 ✓）。
pub fn flatten_path(nodes: &[Value], closed: bool) -> Vec<(f64, f64)> {
    let parsed: Vec<(f64, f64, f64, f64, f64, f64)> = nodes
        .iter()
        .filter_map(|node| {
            let x = node.get("x").and_then(Value::as_f64)?;
            let y = node.get("y").and_then(Value::as_f64)?;
            let handle = |key: &str, index: usize| -> f64 {
                node.get(key)
                    .and_then(Value::as_array)
                    .and_then(|pair| pair.get(index))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
            };
            Some((
                x,
                y,
                handle("in", 0),
                handle("in", 1),
                handle("out", 0),
                handle("out", 1),
            ))
        })
        .collect();
    if parsed.len() < 2 {
        return parsed
            .into_iter()
            .map(|(x, y, _, _, _, _)| (x, y))
            .collect();
    }
    let segments = if closed {
        parsed.len()
    } else {
        parsed.len() - 1
    };
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(segments * PATH_SUBDIVISIONS + 1);
    for index in 0..segments {
        let (ax, ay, _aix, _aiy, aox, aoy) = parsed[index];
        let (bx, by, bix, biy, _box, _boy) = parsed[(index + 1) % parsed.len()];
        let (c1x, c1y) = (ax + aox, ay + aoy);
        let (c2x, c2y) = (bx + bix, by + biy);
        if aox == 0.0 && aoy == 0.0 && bix == 0.0 && biy == 0.0 {
            out.push((ax, ay));
            continue;
        }
        for step in 0..PATH_SUBDIVISIONS {
            let t = step as f64 / PATH_SUBDIVISIONS as f64;
            let (mt, t2, t3) = (1.0 - t, t * t, t * t * t);
            let (mt2, mt3) = (mt * mt, mt * mt * mt);
            out.push((
                mt3 * ax + 3.0 * mt2 * t * c1x + 3.0 * mt * t2 * c2x + t3 * bx,
                mt3 * ay + 3.0 * mt2 * t * c1y + 3.0 * mt * t2 * c2y + t3 * by,
            ));
        }
    }
    if closed {
        let (ax, ay, _, _, _, _) = parsed[0];
        out.push((ax, ay));
    } else {
        let (bx, by, _, _, _, _) = parsed[parsed.len() - 1];
        out.push((bx, by));
    }
    out
}

fn parse_path(data: &Value) -> Primitive {
    let Some(nodes) = data.get("nodes").and_then(Value::as_array) else {
        return Primitive::Unsupported {
            reason: "path 缺少 nodes".to_owned(),
        };
    };
    let closed = data.get("closed").and_then(Value::as_bool).unwrap_or(false);
    let points = flatten_path(nodes, closed);
    if points.len() < 2 {
        return Primitive::Unsupported {
            reason: "path 至少需要两个节点".to_owned(),
        };
    }
    Primitive::Stroke {
        geometry: StrokeGeometry {
            points: points
                .into_iter()
                .map(|(x, y)| StrokePoint {
                    x,
                    y,
                    pressure: 1.0,
                })
                .collect(),
            smooth: false,
        },
        brush: BrushSpec::from_value(data),
    }
}

fn parse_stroke(data: &Value) -> Primitive {
    let Some(geometry) = StrokeGeometry::from_value(data) else {
        return Primitive::Unsupported {
            reason: "stroke 缺少 points".to_owned(),
        };
    };
    Primitive::Stroke {
        geometry,
        brush: BrushSpec::from_value(data),
    }
}

/// `kind = "path"` 载荷的解析结果（子路径 + 填充规则）。
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedPath {
    /// 子路径列（已校验：非空、每条段数 ≥ 1、坐标全有限）。
    pub subpaths: Vec<Subpath>,
    /// 填充规则（缺省 evenodd）。
    pub fill_rule: FillRule,
}

/// 解析并校验 `kind = "path"` 的 geometry（详细设计 §4.2 校验表）。
pub fn parse_path_subpaths(geometry: &Value) -> Result<ParsedPath, String> {
    let fill_rule = match geometry.get("fill_rule") {
        None => FillRule::EvenOdd,
        Some(Value::String(name)) => FillRule::parse(name)
            .ok_or_else(|| format!("fill_rule 只认 evenodd/nonzero，得到 {name}"))?,
        Some(other) => {
            return Err(format!(
                "fill_rule 必须是字符串 evenodd/nonzero，得到 {other}"
            ));
        }
    };
    let Some(subpaths_value) = geometry.get("subpaths") else {
        return Err("subpaths 缺失（kind=path 必须给 subpaths 数组）".to_owned());
    };
    let Some(subpaths_array) = subpaths_value.as_array() else {
        return Err("subpaths 必须是数组".to_owned());
    };
    if subpaths_array.is_empty() {
        return Err("subpaths 至少要有一条子路径".to_owned());
    }
    let mut subpaths = Vec::with_capacity(subpaths_array.len());
    for (i, sub_value) in subpaths_array.iter().enumerate() {
        subpaths.push(parse_one_subpath(sub_value, i)?);
    }
    Ok(ParsedPath {
        subpaths,
        fill_rule,
    })
}

fn parse_path_point(value: Option<&Value>, label: &str) -> Result<(f64, f64), String> {
    let Some(pair) = value.and_then(Value::as_array) else {
        return Err(format!("{label} 必须是 [x, y] 两个有限数"));
    };
    if pair.len() != 2 {
        return Err(format!("{label} 必须是 [x, y] 两个有限数"));
    }
    let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) else {
        return Err(format!("{label} 必须是 [x, y] 两个有限数"));
    };
    if !x.is_finite() || !y.is_finite() {
        return Err(format!("{label} 必须是 [x, y] 两个有限数"));
    }
    Ok((x, y))
}

fn parse_one_subpath(value: &Value, index: usize) -> Result<Subpath, String> {
    let base = format!("subpaths[{index}]");
    if !value.is_object() {
        return Err(format!("{base} 必须是对象（start / closed / segments）"));
    }
    let start = parse_path_point(value.get("start"), &format!("{base}.start"))?;
    let closed = match value.get("closed") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(other) => return Err(format!("{base}.closed 必须是布尔，得到 {other}")),
    };
    let Some(segments_array) = value.get("segments").and_then(Value::as_array) else {
        return Err(format!("{base}.segments 必须是数组"));
    };
    if segments_array.is_empty() {
        return Err(format!("{base}.segments 至少要有一段（空路径无意义）"));
    }
    let mut segments = Vec::with_capacity(segments_array.len());
    for (j, seg_value) in segments_array.iter().enumerate() {
        let seg_base = format!("{base}.segments[{j}]");
        match seg_value.get("op").and_then(Value::as_str) {
            Some("L") => {
                let to = parse_path_point(seg_value.get("to"), &format!("{seg_base}.to"))?;
                segments.push(PathSeg::Line { to });
            }
            Some("C") => {
                let c1 = parse_path_point(seg_value.get("c1"), &format!("{seg_base}.c1"))?;
                let c2 = parse_path_point(seg_value.get("c2"), &format!("{seg_base}.c2"))?;
                let to = parse_path_point(seg_value.get("to"), &format!("{seg_base}.to"))?;
                segments.push(PathSeg::Cubic { c1, c2, to });
            }
            Some(other) => {
                return Err(format!("{seg_base}.op 未知：{other}（只认 L / C）"));
            }
            None => {
                return Err(format!("{seg_base}.op 缺失（只认 L / C）"));
            }
        }
    }
    Ok(Subpath {
        start,
        segments,
        closed,
    })
}

/// 把 subpaths 序列化回与 [`parse_path_subpaths`] 输入**同构**的 JSON。
pub fn subpaths_to_json(subpaths: &[Subpath]) -> Value {
    Value::Array(
        subpaths
            .iter()
            .map(|sub| {
                let segments: Vec<Value> = sub
                    .segments
                    .iter()
                    .map(|seg| match *seg {
                        PathSeg::Line { to } => {
                            serde_json::json!({"op": "L", "to": [to.0, to.1]})
                        }
                        PathSeg::Cubic { c1, c2, to } => {
                            serde_json::json!({
                                "op": "C",
                                "c1": [c1.0, c1.1],
                                "c2": [c2.0, c2.1],
                                "to": [to.0, to.1],
                            })
                        }
                    })
                    .collect();
                serde_json::json!({
                    "start": [sub.start.0, sub.start.1],
                    "closed": sub.closed,
                    "segments": segments,
                })
            })
            .collect(),
    )
}

/// Path 的 base 包围盒 = 全部控制点（start + 每段 c1/c2/to）的包围盒。
pub fn path_control_bbox(subpaths: &[Subpath]) -> Option<(f64, f64, f64, f64)> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut any = false;
    for sub in subpaths {
        let mut visit = |p: (f64, f64)| {
            any = true;
            min_x = min_x.min(p.0);
            min_y = min_y.min(p.1);
            max_x = max_x.max(p.0);
            max_y = max_y.max(p.1);
        };
        visit(sub.start);
        for seg in &sub.segments {
            match *seg {
                PathSeg::Line { to } => visit(to),
                PathSeg::Cubic { c1, c2, to } => {
                    visit(c1);
                    visit(c2);
                    visit(to);
                }
            }
        }
    }
    if !any {
        return None;
    }
    Some((min_x, min_y, max_x - min_x, max_y - min_y))
}

fn parse_shape(data: &Value) -> Primitive {
    let geometry = data.get("geometry").cloned().unwrap_or(Value::Null);
    let mut subpaths: Vec<Subpath> = Vec::new();
    let mut fill_rule = FillRule::EvenOdd;
    let mut has_fill = true;
    let kind = match geometry.get("kind").and_then(Value::as_str) {
        Some("ellipse") => ShapeKind::Ellipse,
        Some("polygon") => ShapeKind::Polygon,
        Some("path") => match parse_path_subpaths(&geometry) {
            Ok(parsed) => {
                subpaths = parsed.subpaths;
                fill_rule = parsed.fill_rule;
                has_fill = matches!(data.get("color"), Some(c) if !c.is_null());
                ShapeKind::Path
            }
            Err(reason) => {
                return Primitive::Unsupported {
                    reason: format!("path 载荷非法：{reason}"),
                };
            }
        },
        _ => ShapeKind::Rect,
    };
    let bbox = geometry
        .get("bbox")
        .and_then(Bbox::from_value)
        .or_else(|| {
            let x = geometry.get("x").and_then(Value::as_f64)?;
            let y = geometry.get("y").and_then(Value::as_f64)?;
            let w = geometry.get("w").and_then(Value::as_f64)?;
            let h = geometry.get("h").and_then(Value::as_f64)?;
            Some(Bbox::new(x, y, w, h))
        })
        .or_else(|| data.get("bbox").and_then(Bbox::from_value))
        .unwrap_or_else(|| Bbox::new(0.0, 0.0, 0.0, 0.0));
    let bbox = if kind == ShapeKind::Path && bbox.w <= 0.0 && bbox.h <= 0.0 {
        path_control_bbox(&subpaths)
            .map(|(x, y, w, h)| Bbox::new(x, y, w, h))
            .unwrap_or(bbox)
    } else {
        bbox
    };
    let mut points = Vec::new();
    if let Some(array) = geometry.get("points").and_then(Value::as_array) {
        for item in array {
            if let Some(pair) = item.as_array() {
                if pair.len() >= 2 {
                    if let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) {
                        points.push((x, y));
                    }
                }
            }
        }
    }
    let color = data
        .get("color")
        .map(parse_color)
        .unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let stroke_width = data
        .get("stroke_width")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .max(0.0);
    let stroke_color = data.get("stroke_color").map(parse_color);
    let feather = data
        .get("geometry")
        .and_then(|g| g.get("feather"))
        .or_else(|| data.get("feather"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .max(0.0);
    let texture = match data.get("texture") {
        None | Some(Value::Null) => None,
        Some(value) => match parse_shape_texture(value) {
            Ok(texture) => Some(texture),
            Err(reason) => return Primitive::Unsupported { reason },
        },
    };
    Primitive::Shape {
        kind,
        texture,
        bbox,
        points,
        subpaths,
        fill_rule,
        has_fill,
        color,
        stroke_width,
        stroke_color,
        feather,
    }
}

fn parse_shape_texture(value: &Value) -> Result<ShapeTexture, String> {
    let object = value.as_object().ok_or_else(|| {
        "texture 必须是对象（{type:\"bitmap\", blob_hash, source:{x,y,w,h}, width, height}）"
            .to_owned()
    })?;
    match object.get("type").and_then(Value::as_str) {
        Some("bitmap") => {}
        Some("region") => {
            return Err(
                "texture.type=region（从图层的某形状取纹理）尚未实现 ⇒ 第一版只支持 bitmap：\
                 先把那块区域导出成位图，再传 blob_hash"
                    .to_owned(),
            );
        }
        Some(other) => {
            return Err(format!(
                "texture.type 只能是 bitmap（region 未实现），得到 {other}"
            ));
        }
        None => return Err("texture 缺少 type（目前只有 bitmap）".to_owned()),
    }
    let hash = object
        .get("blob_hash")
        .and_then(Value::as_str)
        .ok_or_else(|| "texture 缺少 blob_hash（源位图的内容哈希）".to_owned())?;
    let blob = hash
        .parse::<BlobHash>()
        .map_err(|_| format!("texture.blob_hash 非法: {hash}"))?;
    let source = object
        .get("source")
        .and_then(Bbox::from_value)
        .ok_or_else(|| "texture 缺少 source（{x,y,w,h} 源矩形，文档坐标）".to_owned())?;
    if source.is_empty() {
        return Err("texture.source 面积为 0（宽高都要 > 0）".to_owned());
    }
    let width = object.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
    let height = object.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
    if width == 0 || height == 0 {
        return Err("texture 缺少 width/height（源位图的像素尺寸）".to_owned());
    }
    let jitter = match object.get("jitter").and_then(Value::as_f64) {
        Some(value) if (0.0..=1.0).contains(&value) => value,
        Some(value) => {
            return Err(format!(
                "texture.jitter 必须在 0.0..=1.0（0 = 原样平铺，1 = 每块最多平移半块），得到 {value}"
            ));
        }
        None => 0.0,
    };
    let mode = match object.get("mode").and_then(Value::as_str) {
        None | Some("tile") => "tile".to_owned(),
        Some("patch") => "patch".to_owned(),
        Some(other) => return Err(format!("texture.mode 只能是 tile / patch，得到 {other:?}")),
    };
    let patch = object.get("patch").and_then(Value::as_u64).unwrap_or(24) as u32;
    let overlap = object.get("overlap").and_then(Value::as_u64).unwrap_or(6) as u32;
    let candidates = object
        .get("candidates")
        .and_then(Value::as_u64)
        .unwrap_or(200) as u32;
    let seam = match object.get("seam").and_then(Value::as_str) {
        None | Some("linear") => "linear".to_owned(),
        Some("min_error") => "min_error".to_owned(),
        Some(other) => {
            return Err(format!(
                "texture.seam 只能是 linear / min_error，得到 {other:?}"
            ))
        }
    };
    if !(4..=256).contains(&patch) {
        return Err(format!(
            "texture.patch 必须在 4..=256（像素），得到 {patch}"
        ));
    }
    if overlap >= patch {
        return Err(format!(
            "texture.overlap 必须小于 patch（否则块无法推进），得到 overlap={overlap} / patch={patch}"
        ));
    }
    if !(1..=4096).contains(&candidates) {
        return Err(format!(
            "texture.candidates 必须在 1..=4096，得到 {candidates}"
        ));
    }
    let brightness_ramp = match object.get("brightness_ramp") {
        None => None,
        Some(Value::Object(ramp)) => {
            let axis = ramp
                .get("axis")
                .and_then(Value::as_str)
                .unwrap_or("x")
                .to_owned();
            if axis != "x" && axis != "y" {
                return Err(format!(
                    "texture.brightness_ramp.axis 只能是 x / y，得到 {axis:?}"
                ));
            }
            let at_start = match ramp.get("at_start") {
                None => 0.0,
                Some(value) => value.as_f64().ok_or_else(|| {
                    format!(
                        "texture.brightness_ramp.at_start 必须是数字（0..=255 亮度），得到 {value}"
                    )
                })?,
            };
            let at_end = match ramp.get("at_end") {
                None => 255.0,
                Some(value) => value.as_f64().ok_or_else(|| {
                    format!(
                        "texture.brightness_ramp.at_end 必须是数字（0..=255 亮度），得到 {value}"
                    )
                })?,
            };
            for (name, value) in [("at_start", at_start), ("at_end", at_end)] {
                if !(0.0..=255.0).contains(&value) {
                    return Err(format!(
                        "texture.brightness_ramp.{name} 必须在 0..=255（亮度），得到 {value}"
                    ));
                }
            }
            Some((axis, at_start as f32, at_end as f32))
        }
        Some(_) => return Err("texture.brightness_ramp 必须是对象".to_string()),
    };
    let brightness_match = object
        .get("brightness_match")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mime_type = object
        .get("mime_type")
        .and_then(Value::as_str)
        .unwrap_or("image/x-yanshi-raw")
        .to_owned();
    Ok(ShapeTexture {
        blob,
        source,
        width,
        height,
        mime_type,
        jitter,
        mode,
        patch,
        overlap,
        candidates,
        seam,
        brightness_match,
        brightness_ramp,
    })
}

fn parse_raster_patch(data: &Value) -> Primitive {
    let bitmap = data.get("bitmap").cloned().unwrap_or(Value::Null);
    let Some(hash) = bitmap.get("blob_hash").and_then(Value::as_str) else {
        return Primitive::Unsupported {
            reason: "raster_patch 缺少 bitmap.blob_hash".to_owned(),
        };
    };
    let Ok(blob) = hash.parse::<BlobHash>() else {
        return Primitive::Unsupported {
            reason: format!("非法 blob hash: {hash}"),
        };
    };
    let mime_type = bitmap
        .get("mime_type")
        .and_then(Value::as_str)
        .unwrap_or("image/x-yanshi-raw")
        .to_owned();
    let region = data.get("region").and_then(Bbox::from_value);
    let width = data
        .get("width")
        .and_then(Value::as_u64)
        .map(|value| value as u32)
        .or_else(|| region.as_ref().map(|bbox| bbox.w.max(0.0) as u32))
        .unwrap_or(0);
    let height = data
        .get("height")
        .and_then(Value::as_u64)
        .map(|value| value as u32)
        .or_else(|| region.as_ref().map(|bbox| bbox.h.max(0.0) as u32))
        .unwrap_or(0);
    if width == 0 || height == 0 {
        return Primitive::Unsupported {
            reason: "raster_patch 缺少位图尺寸（width/height 或 region）".to_owned(),
        };
    }
    let offset = region.map(|bbox| (bbox.x, bbox.y)).unwrap_or((0.0, 0.0));
    let raw_develop = match data.get("raw_develop") {
        None | Some(Value::Null) => None,
        Some(value @ Value::Object(_)) => Some(value.clone()),
        Some(_) => {
            return Primitive::Unsupported {
                reason: "raster_patch 的 raw_develop 必须是对象（RAW 展开记录）".to_owned(),
            };
        }
    };
    let blend = match data.get("blend") {
        None | Some(Value::Null) => PatchBlend::SourceOver,
        Some(Value::String(value)) if value == "erase" => PatchBlend::Erase,
        Some(Value::String(value)) => {
            return Primitive::Unsupported {
                reason: format!("raster_patch 的 blend 未知：{value}"),
            };
        }
        Some(_) => {
            return Primitive::Unsupported {
                reason: "raster_patch 的 blend 必须是字符串".to_owned(),
            };
        }
    };
    if blend == PatchBlend::Erase && raw_develop.is_some() {
        return Primitive::Unsupported {
            reason: "erase 补丁不能带 raw_develop（系数图只走直通路）".to_owned(),
        };
    }
    Primitive::RasterPatch {
        blob,
        width,
        height,
        offset,
        transform: yanshi_core::bake::Affine2D::IDENTITY,
        mime_type,
        tiles: data.get("tiles").and_then(Value::as_str).map(str::to_owned),
        raw_develop,
        blend,
    }
}

/// 解析颜色：支持 `[r, g, b, a]`（线性直通）与 `{"r": 0-255, ...}`（sRGB 字节）。
pub fn parse_color(value: &Value) -> LinearRgba {
    crate::color::parse_spec_color(value).unwrap_or([0.0, 0.0, 0.0, 1.0])
}

/// 对象的效果包围盒（文档坐标）；无法判定时返回 `None`。
pub fn resolve_instance(
    state: &yanshi_core::DocumentState,
    object: &Object,
) -> Option<(Primitive, Transform)> {
    let mut composed = object.transform;
    let override_transform = object
        .data
        .get("override")
        .and_then(|override_value| override_value.get("transform"))
        .map(transform_from_value);
    if let Some(override_transform) = &override_transform {
        composed = compose_transform(override_transform, &composed);
    }
    if object.data.get("sync_policy").and_then(Value::as_str) == Some("none") {
        let snapshot = object.data.get("snapshot")?;
        let snapshot_transform = object
            .data
            .get("snapshot_transform")
            .map(transform_from_value)
            .unwrap_or(Transform::IDENTITY);
        let mut synthetic = object.clone();
        synthetic.object_type = yanshi_core::ObjectType::Shape;
        synthetic.data = snapshot.clone();
        return Some((
            parse_object(&synthetic),
            compose_transform(&composed, &snapshot_transform),
        ));
    }
    let mut cursor = object.clone();
    for _ in 0..64 {
        let master_ref = cursor.data.get("master_ref")?;
        let master_id = master_ref.get("object_id").and_then(Value::as_str)?;
        if let Some(local) = master_ref.get("local_transform") {
            let local = transform_from_value(local);
            composed = compose_transform(&local, &composed);
        }
        let master = state.objects.get(master_id)?;
        if master.is_deleted() {
            return None;
        }
        if master.object_type == yanshi_core::ObjectType::Instance {
            composed = compose_transform(&master.transform, &composed);
            cursor = master.clone();
            continue;
        }
        let primitive = parse_object(master);
        return Some((primitive, compose_transform(&master.transform, &composed)));
    }
    None
}

fn transform_from_value(value: &Value) -> Transform {
    let mut transform = Transform::IDENTITY;
    if let Some(matrix) = value.get("matrix").and_then(Value::as_array) {
        if matrix.len() == 6 {
            for (slot, item) in transform.matrix.iter_mut().zip(matrix) {
                *slot = item.as_f64().unwrap_or(0.0);
            }
        }
    }
    if let Some(pivot) = value.get("pivot").and_then(Value::as_array) {
        if pivot.len() == 2 {
            transform.pivot = [
                pivot[0].as_f64().unwrap_or(0.0),
                pivot[1].as_f64().unwrap_or(0.0),
            ];
        }
    }
    transform
}

fn compose_transform(outer: &Transform, inner: &Transform) -> Transform {
    let outer_matrix = flatten(outer);
    let inner_matrix = flatten(inner);
    let mut matrix = [0.0f64; 6];
    matrix[0] = outer_matrix[0] * inner_matrix[0] + outer_matrix[2] * inner_matrix[1];
    matrix[1] = outer_matrix[1] * inner_matrix[0] + outer_matrix[3] * inner_matrix[1];
    matrix[2] = outer_matrix[0] * inner_matrix[2] + outer_matrix[2] * inner_matrix[3];
    matrix[3] = outer_matrix[1] * inner_matrix[2] + outer_matrix[3] * inner_matrix[3];
    matrix[4] =
        outer_matrix[0] * inner_matrix[4] + outer_matrix[2] * inner_matrix[5] + outer_matrix[4];
    matrix[5] =
        outer_matrix[1] * inner_matrix[4] + outer_matrix[3] * inner_matrix[5] + outer_matrix[5];
    Transform {
        matrix,
        pivot: [0.0, 0.0],
    }
}

/// **带状态的包围盒** ✓ —— 实例要按 master 解析 ✓，所以包围盒必须能拿到 [`DocumentState`] ✓。
pub fn object_bbox_in(state: &yanshi_core::DocumentState, object: &Object) -> Option<Bbox> {
    if object.object_type == yanshi_core::ObjectType::Stroke {
        let primary = object_bbox(object)?;
        let sym = crate::brush::BrushSpec::from_value(&object.data).symmetry;
        let cw = f64::from(state.width);
        let ch = f64::from(state.height);
        return Some(match sym {
            crate::brush::Symmetry::None => primary,
            crate::brush::Symmetry::Vertical => primary.union(&Bbox::new(
                cw - (primary.x + primary.w),
                primary.y,
                primary.w,
                primary.h,
            )),
            crate::brush::Symmetry::Horizontal => primary.union(&Bbox::new(
                primary.x,
                ch - (primary.y + primary.h),
                primary.w,
                primary.h,
            )),
        });
    }
    if object.object_type != yanshi_core::ObjectType::Instance {
        return object_bbox(object);
    }
    let (primitive, transform) = resolve_instance(state, object)?;
    let mut synthetic = object.clone();
    synthetic.object_type = yanshi_core::ObjectType::Shape;
    synthetic.transform = transform;
    if let Some(master) = resolved_master(state, object) {
        synthetic.data = master.data.clone();
    }
    let _ = primitive;
    object_bbox(&synthetic)
}

fn resolved_master<'a>(
    state: &'a yanshi_core::DocumentState,
    object: &Object,
) -> Option<&'a Object> {
    let mut cursor = object.clone();
    for _ in 0..64 {
        let master_id = cursor
            .data
            .get("master_ref")
            .and_then(|master_ref| master_ref.get("object_id"))
            .and_then(Value::as_str)?;
        let master = state.objects.get(master_id)?;
        if master.is_deleted() {
            return None;
        }
        if master.object_type == yanshi_core::ObjectType::Instance {
            cursor = master.clone();
            continue;
        }
        return Some(master);
    }
    None
}

fn flatten(transform: &Transform) -> [f64; 6] {
    let m = transform.matrix;
    let (px, py) = (transform.pivot[0], transform.pivot[1]);
    [
        m[0],
        m[1],
        m[2],
        m[3],
        m[4] + px - (m[0] * px + m[2] * py),
        m[5] + py - (m[1] * px + m[3] * py),
    ]
}

/// 对图元施加仿射变换 ✓（内核里**唯一**施加对象变换的入口 ✓）。
pub fn transform_primitive(mut primitive: Primitive, transform: &Transform) -> Primitive {
    if transform.is_identity() {
        return primitive;
    }
    let map_point = |x: f64, y: f64| transform.apply_point(x, y);
    let incoming_flat = {
        let m = transform.matrix;
        let (px, py) = (transform.pivot[0], transform.pivot[1]);
        yanshi_core::bake::Affine2D([
            m[0],
            m[1],
            m[2],
            m[3],
            m[4] + px - (m[0] * px + m[2] * py),
            m[5] + py - (m[1] * px + m[3] * py),
        ])
    };
    match &mut primitive {
        Primitive::Stroke { geometry, .. } => {
            for point in &mut geometry.points {
                let (x, y) = map_point(point.x, point.y);
                point.x = x;
                point.y = y;
            }
        }
        Primitive::Shape {
            bbox,
            points,
            subpaths,
            ..
        } => {
            let (x0, y0) = map_point(bbox.x, bbox.y);
            let (x1, y1) = map_point(bbox.x + bbox.w, bbox.y + bbox.h);
            *bbox = Bbox::new(
                x0.min(x1),
                y0.min(y1),
                (x1 - x0).abs().max(bbox.w.min(0.0).abs()),
                (y1 - y0).abs().max(bbox.h.min(0.0).abs()),
            );
            if bbox.w == 0.0 {
                bbox.w = (x1 - x0).abs();
            }
            if bbox.h == 0.0 {
                bbox.h = (y1 - y0).abs();
            }
            for point in points.iter_mut() {
                let (x, y) = map_point(point.0, point.1);
                *point = (x, y);
            }
            for sub in subpaths.iter_mut() {
                sub.start = map_point(sub.start.0, sub.start.1);
                for seg in sub.segments.iter_mut() {
                    match seg {
                        PathSeg::Line { to } => {
                            *to = map_point(to.0, to.1);
                        }
                        PathSeg::Cubic { c1, c2, to } => {
                            *c1 = map_point(c1.0, c1.1);
                            *c2 = map_point(c2.0, c2.1);
                            *to = map_point(to.0, to.1);
                        }
                    }
                }
            }
        }
        Primitive::Retouch { points, .. } => {
            for point in points.iter_mut() {
                let (x, y) = map_point(point.0, point.1);
                *point = (x, y);
            }
        }
        Primitive::Text { position, .. } => {
            let (x, y) = map_point(position.0, position.1);
            *position = (x, y);
        }
        Primitive::RasterPatch {
            offset, transform, ..
        } => {
            let m = incoming_flat.0;
            let is_translation = m[0] == 1.0 && m[1] == 0.0 && m[2] == 0.0 && m[3] == 1.0;
            if transform.is_identity() && is_translation {
                let (x, y) = map_point(offset.0, offset.1);
                *offset = (x, y);
            } else {
                *transform = yanshi_core::bake::Affine2D::compose(incoming_flat, *transform);
            }
        }
        Primitive::BakedBase {
            transform: affine, ..
        } => {
            *affine = yanshi_core::bake::Affine2D::compose(incoming_flat, *affine);
        }
        Primitive::Liquify { .. } => {}
        Primitive::Adjustment { .. } | Primitive::Filter { .. } | Primitive::Unsupported { .. } => {
        }
    }
    primitive
}

/// 对象的文档坐标包围盒（**已施加对象变换**）。
pub fn text_scale_for_size(size: f64) -> u32 {
    let scale = (size.max(1.0) / crate::font::GLYPH_HEIGHT as f64).round() as i64;
    scale.clamp(1, 64) as u32
}

/// 对象的文档坐标包围盒（**已施加对象变换**）。
pub fn bbox_of_primitive(primitive: &Primitive) -> Option<Bbox> {
    let local = match primitive {
        Primitive::Text {
            text,
            size,
            position,
            ..
        } => {
            let (width, height) = crate::font::measure_sized(text.as_str(), *size, 0.0);
            return Some(Bbox::new(
                position.0,
                position.1,
                width as f64,
                height as f64,
            ));
        }
        Primitive::Liquify {
            points,
            size,
            strength,
            ..
        } => {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for (x, y) in points {
                min_x = min_x.min(*x);
                min_y = min_y.min(*y);
                max_x = max_x.max(*x);
                max_y = max_y.max(*y);
            }
            if !min_x.is_finite() {
                return None;
            }
            let reach = size / 2.0 + strength.abs().clamp(0.0, 2.0) * size;
            Bbox::new(
                min_x - reach,
                min_y - reach,
                (max_x - min_x) + reach * 2.0,
                (max_y - min_y) + reach * 2.0,
            )
        }
        Primitive::Retouch {
            points,
            size,
            jitter,
            ..
        } => {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for (x, y) in points {
                min_x = min_x.min(*x);
                min_y = min_y.min(*y);
                max_x = max_x.max(*x);
                max_y = max_y.max(*y);
            }
            if !min_x.is_finite() {
                return None;
            }
            let margin = size / 2.0 + jitter;
            Bbox::new(
                min_x - margin,
                min_y - margin,
                (max_x - min_x) + margin * 2.0,
                (max_y - min_y) + margin * 2.0,
            )
        }
        Primitive::Stroke { geometry, brush } => {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for point in &geometry.points {
                min_x = min_x.min(point.x);
                min_y = min_y.min(point.y);
                max_x = max_x.max(point.x);
                max_y = max_y.max(point.y);
            }
            if !min_x.is_finite() {
                return None;
            }
            let margin = brush.size / 2.0 + brush.jitter;
            Bbox::new(
                min_x - margin,
                min_y - margin,
                (max_x - min_x) + margin * 2.0,
                (max_y - min_y) + margin * 2.0,
            )
        }
        Primitive::Shape {
            kind,
            bbox,
            points,
            subpaths,
            stroke_width,
            ..
        } => {
            let base = if *kind == ShapeKind::Path && !subpaths.is_empty() {
                path_control_bbox(subpaths)
                    .map(|(x, y, w, h)| Bbox::new(x, y, w, h))
                    .unwrap_or(*bbox)
            } else if *kind == ShapeKind::Polygon && !points.is_empty() {
                let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
                let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
                let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
                let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
                Bbox::new(min_x, min_y, max_x - min_x, max_y - min_y)
            } else {
                *bbox
            };
            let margin = stroke_width / 2.0;
            Bbox::new(
                base.x - margin,
                base.y - margin,
                base.w + margin * 2.0,
                base.h + margin * 2.0,
            )
        }
        Primitive::RasterPatch {
            width,
            height,
            offset,
            transform,
            ..
        } => {
            if transform.is_identity() {
                Bbox::new(offset.0, offset.1, *width as f64, *height as f64)
            } else {
                let placed = yanshi_core::bake::Affine2D::compose(
                    *transform,
                    yanshi_core::bake::Affine2D([1.0, 0.0, 0.0, 1.0, offset.0, offset.1]),
                );
                let corners = [
                    placed.apply_point(0.0, 0.0),
                    placed.apply_point(*width as f64, 0.0),
                    placed.apply_point(0.0, *height as f64),
                    placed.apply_point(*width as f64, *height as f64),
                ];
                let min_x = corners.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
                let min_y = corners.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
                let max_x = corners
                    .iter()
                    .map(|p| p.0)
                    .fold(f64::NEG_INFINITY, f64::max);
                let max_y = corners
                    .iter()
                    .map(|p| p.1)
                    .fold(f64::NEG_INFINITY, f64::max);
                Bbox::new(min_x, min_y, max_x - min_x, max_y - min_y)
            }
        }
        Primitive::BakedBase {
            width,
            height,
            transform,
            ..
        } => {
            let corners = [
                transform.apply_point(0.0, 0.0),
                transform.apply_point(*width as f64, 0.0),
                transform.apply_point(0.0, *height as f64),
                transform.apply_point(*width as f64, *height as f64),
            ];
            let min_x = corners.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
            let min_y = corners.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
            let max_x = corners
                .iter()
                .map(|p| p.0)
                .fold(f64::NEG_INFINITY, f64::max);
            let max_y = corners
                .iter()
                .map(|p| p.1)
                .fold(f64::NEG_INFINITY, f64::max);
            Bbox::new(min_x, min_y, max_x - min_x, max_y - min_y)
        }
        Primitive::Adjustment { .. } | Primitive::Filter { .. } => Bbox::new(0.0, 0.0, 0.0, 0.0),
        Primitive::Unsupported { .. } => return None,
    };
    Some(local)
}

/// 对象的包围盒（文档坐标）；无法判定时返回 None。
pub fn object_bbox(object: &Object) -> Option<Bbox> {
    bbox_of_primitive(&transform_primitive(
        parse_object(object),
        &object.transform,
    ))
}

/// 图层的效果包围盒 = 其存活对象包围盒的并集（未知包围盒的对象使结果保守为整层）。
pub fn layer_bbox(state: &yanshi_core::DocumentState, layer_id: &str) -> Option<Bbox> {
    let mut union: Option<Bbox> = None;
    for object in state
        .objects
        .values()
        .filter(|object| object.deleted_by.is_none() && object.layer_id == layer_id)
    {
        match object_bbox(object) {
            Some(bbox) if bbox.w > 0.0 && bbox.h > 0.0 => {
                union = Some(match union {
                    Some(current) => current.union(&bbox),
                    None => bbox,
                });
            }
            Some(_) => {}
            None => {
                return Some(Bbox::new(0.0, 0.0, state.width as f64, state.height as f64));
            }
        }
    }
    union
}

/// 仿射采样的目标缓冲描述（把 4 个目标参数收成 1 个，避免 clippy
#[derive(Debug, Clone, Copy)]
pub struct AffineSampleDest {
    /// 目标缓冲在画布中的原点（缓冲像素坐标）。
    pub origin: (i64, i64),
    /// 目标缓冲宽（像素）。
    pub width: u32,
    /// 目标缓冲高（像素）。
    pub height: u32,
    /// LOD 步长（1 = 全分辨率；>1 时目标像素中心按步长取）。
    pub step: u32,
}

/// 仿射采样（第二轮第 1、2 条）：渲染期一次采样，折叠期不重采样。
pub fn sample_affine_rgba8(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    transform: yanshi_core::bake::Affine2D,
    dest: AffineSampleDest,
) -> Result<Vec<u8>, yanshi_core::YanshiError> {
    let (dest_origin, dest_w, dest_h) = (dest.origin, dest.width, dest.height);
    let step = dest.step.max(1) as i64;
    let len = (dest_w as usize)
        .checked_mul(dest_h as usize)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| {
            yanshi_core::YanshiError::new(
                yanshi_core::ErrorCode::ResourceExhausted,
                yanshi_core::ErrorContext::detail("BakeError::OutOfMemory：仿射采样缓冲尺寸溢出"),
            )
        })?;
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| {
        yanshi_core::YanshiError::new(
            yanshi_core::ErrorCode::ResourceExhausted,
            yanshi_core::ErrorContext::detail("BakeError::OutOfMemory：仿射采样缓冲分配失败"),
        )
    })?;
    out.resize(len, 0);
    let Some(inv) = transform.inverse() else {
        return Ok(out);
    };
    let to_fixed = |v: f64| -> i64 { (v * 65536.0).round() as i64 };
    let [ia, ib, ic, id, ie, inf] = inv.0;
    let (fa, fb, fc, fd, fe, ff) = (
        to_fixed(ia),
        to_fixed(ib),
        to_fixed(ic),
        to_fixed(id),
        to_fixed(ie),
        to_fixed(inf),
    );
    let sw = src_w as i64;
    let sh = src_h as i64;
    let sw_u = src_w as usize;
    let dw_u = dest_w as usize;
    let row_bytes = dw_u * 4;
    let mul = |m: i64, v: f64| -> i64 { ((m as i128 * v as i128) >> 16) as i64 };
    let cx0 = (dest_origin.0 as f64 + step as f64 / 2.0) * 65536.0;
    let sx_base_x = mul(fa, cx0) + fe - 32768;
    let sy_base_x = mul(fb, cx0) + ff - 32768;
    let sx_step = fa.wrapping_mul(step);
    let sy_step = fb.wrapping_mul(step);

    // Exact 1D linear range solver: finds [start, end) in 0..count where lo <= base + step*i <= hi.
    let linear_range_1d =
        |base: i64, step_v: i64, count: usize, lo: i64, hi: i64| -> (usize, usize) {
            if count == 0 || lo > hi {
                return (0, 0);
            }
            let b = base as i128;
            let s = step_v as i128;
            let lo128 = lo as i128;
            let hi128 = hi as i128;
            if s == 0 {
                return if b >= lo128 && b <= hi128 {
                    (0, count)
                } else {
                    (0, 0)
                };
            }
            let (nb, ns, nlo, nhi) = if s > 0 {
                (b, s, lo128, hi128)
            } else {
                (-b, -s, -hi128, -lo128)
            };
            // Want nb + ns * i >= nlo  =>  i >= ceil((nlo - nb) / ns)
            let d_lo = nlo - nb;
            let i_min = if d_lo <= 0 { 0 } else { (d_lo + ns - 1) / ns };
            // Want nb + ns * i <= nhi  =>  i <= floor((nhi - nb) / ns)
            let d_hi = nhi - nb;
            if d_hi < 0 {
                return (0, 0);
            }
            let i_max = d_hi / ns;
            let start = (i_min.max(0) as u128).min(count as u128) as usize;
            let end = ((i_max + 1).max(0) as u128).min(count as u128) as usize;
            if start >= end {
                (0, 0)
            } else {
                (start, end)
            }
        };

    let act_x_lo = (-1i64) << 16;
    let act_x_hi = ((sw - 1) << 16) + 0xffff;
    let act_y_lo = (-1i64) << 16;
    let act_y_hi = ((sh - 1) << 16) + 0xffff;
    let int_x_hi = ((sw - 2) << 16) + 0xffff;
    let int_y_hi = ((sh - 2) << 16) + 0xffff;
    let has_interior = sw >= 2 && sh >= 2;
    let has_src = sw > 0 && sh > 0;

    let render_band = |y_start: usize, band: &mut [u8]| {
        if !has_src {
            return;
        }
        for (ry, dst_row) in band.chunks_exact_mut(row_bytes).enumerate() {
            let dy = (y_start + ry) as i64;
            let cy = ((dest_origin.1 + dy * step) as f64 + step as f64 / 2.0) * 65536.0;
            let row_sx = sx_base_x + mul(fc, cy);
            let row_sy = sy_base_x + mul(fd, cy);

            // Fast path: exact integer translation along this scanline (100% bit-exact memcpy).
            if sx_step == 65536 && sy_step == 0 && (row_sx & 0xffff) == 0 && (row_sy & 0xffff) == 0
            {
                let y0 = row_sy >> 16;
                if y0 >= 0 && y0 < sh {
                    let x0_start = row_sx >> 16;
                    let dx_start = (-x0_start).max(0).min(dw_u as i64) as usize;
                    let dx_end = (sw - x0_start).clamp(0, dw_u as i64) as usize;
                    if dx_start < dx_end {
                        let sx0 = (x0_start + dx_start as i64) as usize;
                        let n_bytes = (dx_end - dx_start) * 4;
                        let src_off = (y0 as usize * sw_u + sx0) * 4;
                        dst_row[dx_start * 4..dx_start * 4 + n_bytes]
                            .copy_from_slice(&src[src_off..src_off + n_bytes]);
                    }
                }
                continue;
            }

            // Compute active column span [act_s, act_e) where x0 in -1..sw && y0 in -1..sh.
            let (ax0, ax1) = linear_range_1d(row_sx, sx_step, dw_u, act_x_lo, act_x_hi);
            let (ay0, ay1) = linear_range_1d(row_sy, sy_step, dw_u, act_y_lo, act_y_hi);
            let act_s = ax0.max(ay0);
            let act_e = ax1.min(ay1);
            if act_s >= act_e {
                continue;
            }

            let sample_border_span = |span_s: usize, span_e: usize, dst_row: &mut [u8]| {
                let mut sx_fixed = row_sx.wrapping_add(sx_step.wrapping_mul(span_s as i64));
                let mut sy_fixed = row_sy.wrapping_add(sy_step.wrapping_mul(span_s as i64));
                for dst_px in dst_row[span_s * 4..span_e * 4].chunks_exact_mut(4) {
                    let x0 = sx_fixed >> 16;
                    let y0 = sy_fixed >> 16;
                    let fx = (sx_fixed & 0xffff) as u64;
                    let fy = (sy_fixed & 0xffff) as u64;
                    let inv_fx = 65536 - fx;
                    let inv_fy = 65536 - fy;
                    let w00 = inv_fx * inv_fy;
                    let w10 = fx * inv_fy;
                    let w01 = inv_fx * fy;
                    let w11 = fx * fy;
                    if x0 >= 0 && y0 >= 0 && x0 + 1 < sw && y0 + 1 < sh {
                        let i00 = (y0 as usize * sw_u + x0 as usize) * 4;
                        let i10 = i00 + 4;
                        let i01 = i00 + sw_u * 4;
                        let i11 = i01 + 4;
                        let p00 = &src[i00..i00 + 4];
                        let p10 = &src[i10..i10 + 4];
                        let p01 = &src[i01..i01 + 4];
                        let p11 = &src[i11..i11 + 4];
                        for c in 0..4 {
                            let acc = p00[c] as u64 * w00
                                + p10[c] as u64 * w10
                                + p01[c] as u64 * w01
                                + p11[c] as u64 * w11;
                            dst_px[c] = ((acc + (1 << 31)) >> 32) as u8;
                        }
                    } else if x0 >= -1 && y0 >= -1 && x0 < sw && y0 < sh {
                        let mut acc = [0u64; 4];
                        for (nx, ny, w) in [
                            (x0, y0, w00),
                            (x0 + 1, y0, w10),
                            (x0, y0 + 1, w01),
                            (x0 + 1, y0 + 1, w11),
                        ] {
                            if w == 0 || nx < 0 || ny < 0 || nx >= sw || ny >= sh {
                                continue;
                            }
                            let idx = (ny as usize * sw_u + nx as usize) * 4;
                            for c in 0..4 {
                                acc[c] += src[idx + c] as u64 * w;
                            }
                        }
                        for c in 0..4 {
                            dst_px[c] = ((acc[c] + (1 << 31)) >> 32) as u8;
                        }
                    }
                    sx_fixed = sx_fixed.wrapping_add(sx_step);
                    sy_fixed = sy_fixed.wrapping_add(sy_step);
                }
            };

            if has_interior {
                let (ix0, ix1) = linear_range_1d(row_sx, sx_step, dw_u, 0, int_x_hi);
                let (iy0, iy1) = linear_range_1d(row_sy, sy_step, dw_u, 0, int_y_hi);
                let int_s = ix0.max(iy0).max(act_s);
                let int_e = ix1.min(iy1).min(act_e);
                if int_s < int_e {
                    if act_s < int_s {
                        sample_border_span(act_s, int_s, dst_row);
                    }
                    let sx_i = row_sx.wrapping_add(sx_step.wrapping_mul(int_s as i64));
                    let sy_i = row_sy.wrapping_add(sy_step.wrapping_mul(int_s as i64));
                    crate::simd::sample_affine_rgba8_interior_span(
                        src,
                        sw_u,
                        &mut dst_row[int_s * 4..int_e * 4],
                        sx_i,
                        sy_i,
                        sx_step,
                        sy_step,
                    );
                    if int_e < act_e {
                        sample_border_span(int_e, act_e, dst_row);
                    }
                    continue;
                }
            }
            sample_border_span(act_s, act_e, dst_row);
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && dw_u * dest_h as usize >= crate::rows::PARALLEL_MIN_PIXELS {
            let bands = crate::rows::split_bands(dest_h, workers);
            if bands.len() > 1 {
                let mut rest = out.as_mut_slice();
                let mut jobs = Vec::with_capacity(bands.len());
                for &(y_off, band_rows) in &bands {
                    let (head, tail) = rest.split_at_mut(band_rows as usize * row_bytes);
                    jobs.push((y_off as usize, head));
                    rest = tail;
                }
                let work_ref = &render_band;
                std::thread::scope(|scope| {
                    for (y_off, band) in jobs {
                        scope.spawn(move || work_ref(y_off, band));
                    }
                });
                return Ok(out);
            }
        }
    }
    render_band(0, &mut out);
    Ok(out)
}

/// [`sample_affine_rgba8`] 的线性 f32 版：源是 RGB 三元组（RAW 展开路，
pub fn sample_affine_linear(
    src: &[f32],
    src_w: u32,
    src_h: u32,
    transform: yanshi_core::bake::Affine2D,
    dest: AffineSampleDest,
) -> Vec<f32> {
    let (dest_origin, dest_w, dest_h) = (dest.origin, dest.width, dest.height);
    let step = dest.step.max(1) as f64;
    let dw_u = dest_w as usize;
    let row_len = dw_u * 3;
    let mut out = vec![0.0f32; row_len * dest_h as usize];
    let Some(inv) = transform.inverse() else {
        return out;
    };
    let [ia, ib, ic, id, ie, inf] = inv.0;
    let sw = src_w as i64;
    let sh = src_h as i64;
    let sw_u = src_w as usize;
    let half_step = step * 0.5;
    let ox_base = dest_origin.0 as f64 + half_step;
    let oy_base = dest_origin.1 as f64 + half_step;

    // Conservative 1D linear range solver for f64: finds [start, end) in 0..count where
    // lo <= base + slope * i <= hi (with optional inner shrink for interior safety).
    let linear_range_f64 =
        |base: f64, slope: f64, count: usize, lo: f64, hi: f64| -> (usize, usize) {
            if count == 0 || lo > hi || !base.is_finite() || !slope.is_finite() {
                return (0, 0);
            }
            if slope == 0.0 {
                return if base >= lo && base <= hi {
                    (0, count)
                } else {
                    (0, 0)
                };
            }
            let t0 = (lo - base) / slope;
            let t1 = (hi - base) / slope;
            let (tmin, tmax) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
            if tmax < 0.0 || tmin >= count as f64 {
                return (0, 0);
            }
            let start = (tmin.ceil().max(0.0) as usize).min(count);
            let end = ((tmax.floor() + 1.0).max(0.0) as usize).min(count);
            if start >= end {
                (0, 0)
            } else {
                (start, end)
            }
        };

    let sx_slope = ia * step;
    let sy_slope = ib * step;
    let has_src = sw > 0 && sh > 0;
    let has_interior = sw >= 2 && sh >= 2;
    let act_x_lo = -1.0f64 - 1e-6;
    let act_x_hi = sw as f64 + 1e-6;
    let act_y_lo = -1.0f64 - 1e-6;
    let act_y_hi = sh as f64 + 1e-6;
    let int_x_lo = 1e-6;
    let int_x_hi = (sw - 1) as f64 - 1e-6;
    let int_y_lo = 1e-6;
    let int_y_hi = (sh - 1) as f64 - 1e-6;

    let render_band = |y_start: usize, band: &mut [f32]| {
        if !has_src {
            return;
        }
        for (ry, dst_row) in band.chunks_exact_mut(row_len).enumerate() {
            let cy = oy_base + (y_start + ry) as f64 * step;
            let row_sx = ic * cy + ie - 0.5;
            let row_sy = id * cy + inf - 0.5;
            let sx0 = ia * ox_base + row_sx;
            let sy0 = ib * ox_base + row_sy;

            // Exact integer translation fast path (fx == 0, fy == 0, step == 1 -> memcpy).
            if ia == 1.0 && ib == 0.0 && step == 1.0 && sx0.fract() == 0.0 && sy0.fract() == 0.0 {
                let y0 = sy0 as i64;
                if y0 >= 0 && y0 < sh {
                    let x0_start = sx0 as i64;
                    let dx_start = (-x0_start).max(0).min(dw_u as i64) as usize;
                    let dx_end = (sw - x0_start).clamp(0, dw_u as i64) as usize;
                    if dx_start < dx_end {
                        let s_x = (x0_start + dx_start as i64) as usize;
                        let n_vals = (dx_end - dx_start) * 3;
                        let src_off = (y0 as usize * sw_u + s_x) * 3;
                        dst_row[dx_start * 3..dx_start * 3 + n_vals]
                            .copy_from_slice(&src[src_off..src_off + n_vals]);
                    }
                }
                continue;
            }

            let (ax0, ax1) = linear_range_f64(sx0, sx_slope, dw_u, act_x_lo, act_x_hi);
            let (ay0, ay1) = linear_range_f64(sy0, sy_slope, dw_u, act_y_lo, act_y_hi);
            let act_s = ax0.max(ay0);
            let act_e = ax1.min(ay1);
            if act_s >= act_e {
                continue;
            }

            let sample_border_span = |span_s: usize, span_e: usize, dst_row: &mut [f32]| {
                for dx in span_s..span_e {
                    let dst_px = &mut dst_row[dx * 3..dx * 3 + 3];
                    let cx = ox_base + dx as f64 * step;
                    let sx = ia * cx + row_sx;
                    let sy = ib * cx + row_sy;
                    let x0 = sx.floor() as i64;
                    let y0 = sy.floor() as i64;
                    let fx = sx - x0 as f64;
                    let fy = sy - y0 as f64;
                    let inv_fx = 1.0 - fx;
                    let inv_fy = 1.0 - fy;
                    let w00 = inv_fx * inv_fy;
                    let w10 = fx * inv_fy;
                    let w01 = inv_fx * fy;
                    let w11 = fx * fy;
                    if x0 >= 0 && y0 >= 0 && x0 + 1 < sw && y0 + 1 < sh {
                        let i00 = (y0 as usize * sw_u + x0 as usize) * 3;
                        let i10 = i00 + 3;
                        let i01 = i00 + sw_u * 3;
                        let i11 = i01 + 3;
                        let p00 = &src[i00..i00 + 3];
                        let p10 = &src[i10..i10 + 3];
                        let p01 = &src[i01..i01 + 3];
                        let p11 = &src[i11..i11 + 3];
                        dst_px[0] = (p00[0] as f64 * w00
                            + p10[0] as f64 * w10
                            + p01[0] as f64 * w01
                            + p11[0] as f64 * w11) as f32;
                        dst_px[1] = (p00[1] as f64 * w00
                            + p10[1] as f64 * w10
                            + p01[1] as f64 * w01
                            + p11[1] as f64 * w11) as f32;
                        dst_px[2] = (p00[2] as f64 * w00
                            + p10[2] as f64 * w10
                            + p01[2] as f64 * w01
                            + p11[2] as f64 * w11) as f32;
                    } else if x0 >= -1 && y0 >= -1 && x0 < sw && y0 < sh {
                        let mut acc = [0.0f64; 3];
                        for (nx, ny, w) in [
                            (x0, y0, w00),
                            (x0 + 1, y0, w10),
                            (x0, y0 + 1, w01),
                            (x0 + 1, y0 + 1, w11),
                        ] {
                            if w == 0.0 || nx < 0 || ny < 0 || nx >= sw || ny >= sh {
                                continue;
                            }
                            let idx = (ny as usize * sw_u + nx as usize) * 3;
                            acc[0] += src[idx] as f64 * w;
                            acc[1] += src[idx + 1] as f64 * w;
                            acc[2] += src[idx + 2] as f64 * w;
                        }
                        dst_px[0] = acc[0] as f32;
                        dst_px[1] = acc[1] as f32;
                        dst_px[2] = acc[2] as f32;
                    }
                }
            };

            if has_interior {
                let (ix0, ix1) = linear_range_f64(sx0, sx_slope, dw_u, int_x_lo, int_x_hi);
                let (iy0, iy1) = linear_range_f64(sy0, sy_slope, dw_u, int_y_lo, int_y_hi);
                let mut int_s = ix0.max(iy0).max(act_s);
                let mut int_e = ix1.min(iy1).min(act_e);
                // Verify exact endpoints so floating-point rounding near integer edges never
                // leaks out of [0, sw-2] x [0, sh-2].
                while int_s < int_e {
                    let cx = ox_base + int_s as f64 * step;
                    let x0 = (ia * cx + row_sx).floor() as i64;
                    let y0 = (ib * cx + row_sy).floor() as i64;
                    if x0 >= 0 && y0 >= 0 && x0 + 1 < sw && y0 + 1 < sh {
                        break;
                    }
                    int_s += 1;
                }
                while int_e > int_s {
                    let cx = ox_base + (int_e - 1) as f64 * step;
                    let x0 = (ia * cx + row_sx).floor() as i64;
                    let y0 = (ib * cx + row_sy).floor() as i64;
                    if x0 >= 0 && y0 >= 0 && x0 + 1 < sw && y0 + 1 < sh {
                        break;
                    }
                    int_e -= 1;
                }
                if int_s < int_e {
                    if act_s < int_s {
                        sample_border_span(act_s, int_s, dst_row);
                    }
                    crate::simd::sample_affine_linear_interior_span(
                        src,
                        sw_u,
                        &mut dst_row[int_s * 3..int_e * 3],
                        int_s,
                        ox_base,
                        step,
                        ia,
                        ib,
                        row_sx,
                        row_sy,
                    );
                    if int_e < act_e {
                        sample_border_span(int_e, act_e, dst_row);
                    }
                    continue;
                }
            }
            sample_border_span(act_s, act_e, dst_row);
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && dw_u * dest_h as usize >= crate::rows::PARALLEL_MIN_PIXELS {
            let bands = crate::rows::split_bands(dest_h, workers);
            if bands.len() > 1 {
                let mut rest = out.as_mut_slice();
                let mut jobs = Vec::with_capacity(bands.len());
                for &(y_off, band_rows) in &bands {
                    let (head, tail) = rest.split_at_mut(band_rows as usize * row_len);
                    jobs.push((y_off as usize, head));
                    rest = tail;
                }
                let work_ref = &render_band;
                std::thread::scope(|scope| {
                    for (y_off, band) in jobs {
                        scope.spawn(move || work_ref(y_off, band));
                    }
                });
                return out;
            }
        }
    }
    render_band(0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use yanshi_core::{Object, ObjectType, Transform};

    #[test]
    fn baked_base_parse_and_affine_compose() {
        let mut data = json!({"baked_base": true, "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000", "width": 4, "height": 3, "source_up_to_seq": 9});
        let _ = &mut data;
        let object = Object {
            seq: 10,
            id: "baked:L1".to_owned(),
            layer_id: "L1".to_owned(),
            object_type: ObjectType::RasterPatch,
            z_index: 0,
            visible: true,
            enabled: true,
            locked: false,
            metadata: serde_json::Value::Null,
            transform: Transform::IDENTITY,
            style: None,
            versions: vec![],
            current_version: None,
            created_by: "a".to_owned(),
            deleted_by: None,
            data,
            blobs: vec![],
        };
        let prim = parse_object(&object);
        assert!(matches!(
            prim,
            Primitive::BakedBase {
                width: 4,
                height: 3,
                ..
            }
        ));
        let scaled = transform_primitive(
            prim,
            &Transform {
                matrix: [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                pivot: [0.0, 0.0],
            },
        );
        if let Primitive::BakedBase { transform, .. } = scaled {
            assert_eq!(transform.apply_point(4.0, 3.0), (8.0, 6.0));
        } else {
            panic!("应为 BakedBase");
        }
    }

    #[test]
    fn baked_base_parse_uses_bake_atom_seq_not_waterlevel() {
        let mk = |data: Value| {
            let object = Object {
                seq: 1,
                id: "baked:L1".to_owned(),
                layer_id: "L1".to_owned(),
                object_type: ObjectType::RasterPatch,
                z_index: 0,
                visible: true,
                enabled: true,
                locked: false,
                metadata: Value::Null,
                transform: Transform::IDENTITY,
                style: None,
                versions: vec![],
                current_version: None,
                created_by: "a".to_owned(),
                deleted_by: None,
                data,
                blobs: vec![],
            };
            parse_object(&object)
        };
        let new = mk(
            json!({"baked_base": true, "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000", "width": 4, "height": 3, "bake_seq": 7, "source_up_to_seq": 6}),
        );
        assert!(matches!(
            new,
            Primitive::BakedBase {
                bake_seq: 7,
                source_up_to_seq: 6,
                ..
            }
        ));
        let legacy = mk(
            json!({"baked_base": true, "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000", "width": 4, "height": 3, "source_up_to_seq": 6}),
        );
        assert!(matches!(
            legacy,
            Primitive::BakedBase {
                bake_seq: 6,
                source_up_to_seq: 6,
                ..
            }
        ));
    }

    #[test]
    fn affine_sample_identity_is_exact_and_outside_is_transparent() {
        let src: Vec<u8> = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let out = sample_affine_rgba8(
            &src,
            2,
            2,
            yanshi_core::bake::Affine2D::IDENTITY,
            AffineSampleDest {
                origin: (0, 0),
                width: 4,
                height: 4,
                step: 1,
            },
        )
        .expect("小尺寸采样缓冲分配不应失败");
        assert_eq!(&out[0..4], &[255, 0, 0, 255]);
        assert_eq!(&out[4..8], &[0, 255, 0, 255]);
        assert_eq!(&out[8..12], &[0, 0, 0, 0]);
        assert_eq!(&out[16..20], &[0, 0, 255, 255]);
        assert_eq!(&out[20..24], &[255, 255, 255, 255]);
        assert_eq!(&out[24..28], &[0, 0, 0, 0]);
        assert_eq!(&out[60..64], &[0, 0, 0, 0]);
    }

    /// 翻转后 RasterPatch 的包围盒必须按变换后四个角的外接矩形算，
    #[test]
    fn raster_patch_flip_bbox_uses_transformed_corners() {
        let mut patch = object(
            ObjectType::RasterPatch,
            json!({
                "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "size": 16, "mime_type": "image/x-yanshi-raw"},
                "width": 64,
                "height": 24,
                "region": {"x": 18, "y": 48, "w": 64, "h": 24},
            }),
        );
        patch.transform = Transform {
            matrix: [-1.0, 0.0, 0.0, 1.0, 200.0, 0.0],
            pivot: [0.0, 0.0],
        };
        assert_eq!(
            object_bbox(&patch).unwrap(),
            Bbox::new(118.0, 48.0, 64.0, 24.0),
            "翻转后补丁范围应为原范围的镜像 [118,48,182,72]"
        );
    }

    /// 纯平移仍走旧口径：折进原点、transform 保持 IDENTITY
    #[test]
    fn raster_patch_translation_still_folds_into_offset() {
        let mut patch = object(
            ObjectType::RasterPatch,
            json!({
                "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "size": 16, "mime_type": "image/x-yanshi-raw"},
                "width": 64,
                "height": 24,
                "region": {"x": 18, "y": 48, "w": 64, "h": 24},
            }),
        );
        patch.transform = Transform {
            matrix: [1.0, 0.0, 0.0, 1.0, 10.0, 5.0],
            pivot: [0.0, 0.0],
        };
        assert_eq!(
            object_bbox(&patch).unwrap(),
            Bbox::new(28.0, 53.0, 64.0, 24.0)
        );
        if let Primitive::RasterPatch { offset, .. } =
            transform_primitive(parse_object(&patch), &patch.transform)
        {
            assert_eq!(offset, (28.0, 53.0));
        } else {
            panic!("应为 RasterPatch");
        }
    }

    /// 线性采样与字节采样在整数翻转下逐通道一致（源 RGB 取 0/1 极值，
    #[test]
    fn affine_sample_linear_flip_matches_rgba8() {
        let rgb: Vec<f32> = vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
        let rgba8: Vec<u8> = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let flip = yanshi_core::bake::Affine2D([-1.0, 0.0, 0.0, 1.0, 2.0, 0.0]);
        let dest = AffineSampleDest {
            origin: (0, 0),
            width: 2,
            height: 2,
            step: 1,
        };
        let lin = sample_affine_linear(&rgb, 2, 2, flip, dest);
        let byt =
            sample_affine_rgba8(&rgba8, 2, 2, flip, dest).expect("小尺寸采样缓冲分配不应失败");
        assert_eq!(&lin[0..6], &[0.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!(&lin[6..12], &[1.0, 1.0, 1.0, 0.0, 0.0, 1.0]);
        for (i, v) in lin.iter().enumerate() {
            let b = byt[(i / 3) * 4 + (i % 3)] as f32 / 255.0;
            assert!((v - b).abs() < 1e-6, "通道 {i} 线性 {v} 与字节 {b} 不一致");
        }
    }

    fn object(object_type: ObjectType, data: Value) -> Object {
        Object {
            seq: 0,
            id: "obj_1".to_owned(),
            layer_id: "layer_1".to_owned(),
            object_type,
            z_index: 0,
            visible: true,
            enabled: true,
            locked: false,
            metadata: Value::Null,
            transform: Transform::IDENTITY,
            style: None,
            versions: vec!["a1".to_owned()],
            current_version: Some("a1".to_owned()),
            created_by: "a1".to_owned(),
            deleted_by: None,
            data,
            blobs: Vec::new(),
        }
    }

    #[test]
    fn shape_texture_parses_bitmap_source_and_leaves_pure_fill_alone() {
        let plain = object(
            ObjectType::Shape,
            json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 10.0, "h": 10.0}}}),
        );
        match parse_object(&plain) {
            Primitive::Shape { texture, .. } => assert!(texture.is_none()),
            other => panic!("期望 Shape，得到 {other:?}"),
        }
        let hash = format!("sha256:{}", "b".repeat(64));
        let textured = object(
            ObjectType::Shape,
            json!({
                "geometry": {"kind": "rect", "bbox": {"x": 10, "y": 10, "w": 10.0, "h": 10.0}},
                "texture": {
                    "type": "bitmap",
                    "blob_hash": hash,
                    "source": {"x": 100, "y": 100, "w": 10.0, "h": 10.0},
                    "width": 20,
                    "height": 20
                }
            }),
        );
        match parse_object(&textured) {
            Primitive::Shape { texture, .. } => {
                let texture = texture.expect("给了 texture ⇒ 必须解析出来（不许静默丢 ✗）");
                assert_eq!(texture.source, Bbox::new(100.0, 100.0, 10.0, 10.0));
                assert_eq!((texture.width, texture.height), (20, 20));
                assert_eq!(texture.mime_type, "image/x-yanshi-raw");
                assert_eq!(texture.blob, hash.parse::<BlobHash>().unwrap());
            }
            other => panic!("期望 Shape，得到 {other:?}"),
        }
    }

    #[test]
    fn shape_texture_region_source_is_unsupported_not_silently_dropped() {
        let value = object(
            ObjectType::Shape,
            json!({
                "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 10.0, "h": 10.0}},
                "texture": {
                    "type": "region",
                    "source": {"x": 100, "y": 100, "w": 10.0, "h": 10.0},
                    "width": 10,
                    "height": 10
                }
            }),
        );
        match parse_object(&value) {
            Primitive::Unsupported { reason } => {
                assert!(reason.contains("region"), "理由要说清是 region：{reason}");
            }
            other => panic!("region 必须 Unsupported，得到 {other:?}"),
        }
    }

    #[test]
    fn stroke_primitive_parses_geometry_and_brush() {
        let object = object(
            ObjectType::Stroke,
            json!({"points": [[0.0, 0.0], [10.0, 0.0]], "size": 4.0, "color": [1.0, 0.0, 0.0, 1.0]}),
        );
        match parse_object(&object) {
            Primitive::Stroke { geometry, brush } => {
                assert_eq!(geometry.points.len(), 2);
                assert_eq!(brush.size, 4.0);
                assert_eq!(brush.color, [1.0, 0.0, 0.0, 1.0]);
            }
            other => panic!("期望 Stroke，得到 {other:?}"),
        }
        let bbox = object_bbox(&object).unwrap();
        assert_eq!(bbox, Bbox::new(-2.0, -2.0, 14.0, 4.0));
    }

    /// 反馈 3 期 A：`bbox_of_primitive`（渲染循环裁剪用）必须与旧 `object_bbox`
    #[test]
    fn bbox_of_primitive_matches_object_bbox() {
        let cases = vec![
            object(
                ObjectType::Stroke,
                json!({"points": [[0.0, 0.0], [10.0, 0.0]], "size": 4.0, "color": [1.0, 0.0, 0.0, 1.0]}),
            ),
            object(
                ObjectType::Shape,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 3, "y": 4, "w": 10.0, "h": 6.0}}}),
            ),
            object(
                ObjectType::RasterPatch,
                json!({
                    "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "mime_type": "image/x-yanshi-raw"},
                    "width": 7,
                    "height": 5,
                    "region": {"x": 11, "y": 13, "w": 7, "h": 5},
                }),
            ),
            object(
                ObjectType::Text,
                json!({"text": "hi", "size": 10.0, "position": [2.0, 3.0]}),
            ),
        ];
        for mut obj in cases {
            for transform in [
                Transform::IDENTITY,
                Transform {
                    matrix: [1.0, 0.0, 0.0, 1.0, 100.0, -50.0],
                    pivot: [0.0, 0.0],
                },
            ] {
                obj.transform = transform;
                let via_primitive =
                    bbox_of_primitive(&transform_primitive(parse_object(&obj), &obj.transform));
                assert_eq!(via_primitive, object_bbox(&obj));
            }
        }
        let bad = object(
            ObjectType::RasterPatch,
            json!({"bitmap": {"blob_hash": "bad"}}),
        );
        assert_eq!(
            bbox_of_primitive(&transform_primitive(parse_object(&bad), &bad.transform)),
            object_bbox(&bad)
        );
        assert!(object_bbox(&bad).is_none());
    }

    #[test]
    fn shape_primitive_parses_rect_ellipse_polygon() {
        let rect = object(
            ObjectType::Shape,
            json!({"geometry": {"kind": "rect", "bbox": {"x": 1, "y": 2, "w": 3, "h": 4}}, "color": [0.0, 1.0, 0.0, 1.0]}),
        );
        match parse_object(&rect) {
            Primitive::Shape { kind, bbox, .. } => {
                assert_eq!(kind, ShapeKind::Rect);
                assert_eq!(bbox, Bbox::new(1.0, 2.0, 3.0, 4.0));
            }
            other => panic!("期望 Shape，得到 {other:?}"),
        }
        let polygon = object(
            ObjectType::Shape,
            json!({"geometry": {"kind": "polygon", "points": [[0, 0], [4, 0], [4, 4]]}}),
        );
        assert_eq!(
            object_bbox(&polygon).unwrap(),
            Bbox::new(0.0, 0.0, 4.0, 4.0)
        );
        let ellipse = object(
            ObjectType::Shape,
            json!({"geometry": {"kind": "ellipse", "bbox": {"x": 0, "y": 0, "w": 2, "h": 2}}}),
        );
        matches!(parse_object(&ellipse), Primitive::Shape { .. });
    }

    #[test]
    fn shape_primitive_parses_path_with_control_point_bbox() {
        let path = object(
            ObjectType::Shape,
            json!({
                "geometry": {
                    "kind": "path",
                    "subpaths": [{
                        "start": [0, 0],
                        "closed": true,
                        "segments": [
                            {"op": "L", "to": [10, 0]},
                            {"op": "C", "c1": [30, 40], "c2": [-5, 20], "to": [0, 0]}
                        ]
                    }]
                },
                "color": [1.0, 0.0, 0.0, 1.0]
            }),
        );
        match parse_object(&path) {
            Primitive::Shape {
                kind,
                bbox,
                points,
                subpaths,
                fill_rule,
                has_fill,
                ..
            } => {
                assert_eq!(kind, ShapeKind::Path);
                assert!(points.is_empty(), "Path 的 points 恒空（几何只存控制点）");
                assert_eq!(subpaths.len(), 1);
                assert!(subpaths[0].closed);
                assert_eq!(subpaths[0].segments.len(), 2);
                assert_eq!(fill_rule, FillRule::EvenOdd, "fill_rule 缺省 evenodd");
                assert!(has_fill, "给了 color ⇒ 有填充");
                assert_eq!(bbox, Bbox::new(-5.0, 0.0, 35.0, 40.0));
            }
            other => panic!("期望 Path Shape，得到 {other:?}"),
        }
        assert_eq!(
            object_bbox(&path).unwrap(),
            Bbox::new(-5.0, 0.0, 35.0, 40.0)
        );
        let stroke_only = object(
            ObjectType::Shape,
            json!({
                "geometry": {
                    "kind": "path",
                    "fill_rule": "nonzero",
                    "subpaths": [{
                        "start": [0, 0],
                        "segments": [{"op": "L", "to": [10, 0]}]
                    }]
                },
                "stroke_width": 2.0
            }),
        );
        match parse_object(&stroke_only) {
            Primitive::Shape {
                kind,
                fill_rule,
                has_fill,
                ..
            } => {
                assert_eq!(kind, ShapeKind::Path);
                assert_eq!(fill_rule, FillRule::NonZero);
                assert!(!has_fill, "没给 color ⇒ 无填充");
            }
            other => panic!("期望 Path Shape，得到 {other:?}"),
        }
    }

    #[test]
    fn shape_path_illegal_payloads_are_unsupported_with_field_paths() {
        let cases: Vec<(Value, &str)> = vec![
            (
                json!({"geometry": {"kind": "path", "subpaths": [{"start": [0, 0], "segments": [{"op": "C", "c2": [1, 1], "to": [2, 2]}]}]}}),
                "subpaths[0].segments[0].c1",
            ),
            (
                json!({"geometry": {"kind": "path", "subpaths": [{"start": [0, 0], "segments": [{"op": "Q", "to": [2, 2]}]}]}}),
                "subpaths[0].segments[0].op",
            ),
            (
                json!({"geometry": {"kind": "path", "subpaths": []}}),
                "subpaths",
            ),
            (
                json!({"geometry": {"kind": "path", "subpaths": [{"start": [0, 0], "segments": []}]}}),
                "subpaths[0].segments",
            ),
            (
                json!({"geometry": {"kind": "path", "fill_rule": "winding", "subpaths": [{"start": [0, 0], "segments": [{"op": "L", "to": [1, 1]}]}]}}),
                "fill_rule",
            ),
            (
                json!({"geometry": {"kind": "path", "subpaths": [{"start": [0], "segments": [{"op": "L", "to": [1, 1]}]}]}}),
                "subpaths[0].start",
            ),
        ];
        for (data, needle) in cases {
            let obj = object(ObjectType::Shape, data);
            match parse_object(&obj) {
                Primitive::Unsupported { reason } => {
                    assert!(
                        reason.contains(needle),
                        "错误应包含字段路径 {needle}，实测：{reason}"
                    );
                }
                other => panic!("非法 path 应落 Unsupported，得到 {other:?}"),
            }
        }
    }

    #[test]
    fn raster_patch_requires_size_and_hash() {
        let good = object(
            ObjectType::RasterPatch,
            json!({
                "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "size": 16, "mime_type": "image/x-yanshi-raw"},
                "width": 2,
                "height": 2,
                "region": {"x": 5, "y": 6, "w": 2, "h": 2},
            }),
        );
        match parse_object(&good) {
            Primitive::RasterPatch {
                width,
                height,
                offset,
                mime_type,
                ..
            } => {
                assert_eq!((width, height), (2, 2));
                assert_eq!(offset, (5.0, 6.0));
                assert_eq!(mime_type, "image/x-yanshi-raw");
            }
            other => panic!("期望 RasterPatch，得到 {other:?}"),
        }
        assert_eq!(object_bbox(&good).unwrap(), Bbox::new(5.0, 6.0, 2.0, 2.0));

        let missing = object(
            ObjectType::RasterPatch,
            json!({"bitmap": {"blob_hash": "bad"}}),
        );
        assert!(matches!(
            parse_object(&missing),
            Primitive::Unsupported { .. }
        ));
        assert!(object_bbox(&missing).is_none());
    }

    /// 文本**已经实现**（路线 A 最小切片：内置 5×7 ASCII 位图字体 ✓），
    #[test]
    fn text_parses_into_the_text_primitive() {
        let parsed = parse_object(&object(
            ObjectType::Text,
            json!({"text": "AB", "font": "builtin", "size": 14.0, "align": "center",
                   "position": [3.0, 4.0], "color": {"r": 255, "g": 255, "b": 255, "a": 255}}),
        ));
        match parsed {
            Primitive::Text {
                text,
                size,
                align,
                position,
                ..
            } => {
                assert_eq!(text, "AB");
                assert_eq!(size, 14.0);
                assert_eq!(align, "center");
                assert_eq!(position, (3.0, 4.0));
            }
            other => panic!("Text 应解析为 Primitive::Text，实际 {other:?}"),
        }
        let bbox = object_bbox(&object(
            ObjectType::Text,
            json!({"text": "AB", "size": 14.0, "position": [3.0, 4.0]}),
        ))
        .expect("文本应有包围盒");
        assert_eq!((bbox.x, bbox.y), (3.0, 4.0));
        assert_eq!(bbox.w, 20.0);
    }

    #[test]
    fn unimplemented_types_report_unsupported() {
        for object_type in [
            ObjectType::Retouch,
            ObjectType::Liquify,
            ObjectType::Instance,
            ObjectType::Group,
        ] {
            let parsed = parse_object(&object(object_type, json!({})));
            assert!(
                matches!(parsed, Primitive::Unsupported { .. }),
                "{object_type:?} 应报告 unsupported"
            );
        }
    }

    #[test]
    fn adjustments_and_filters_dispatch() {
        let adjustment = object(
            ObjectType::Adjustment,
            json!({"adjustment_type": "saturation", "params": {"amount": 0.5}}),
        );
        match parse_object(&adjustment) {
            Primitive::Adjustment { kind, params } => {
                assert_eq!(kind, "saturation");
                assert_eq!(params["amount"], json!(0.5));
            }
            other => panic!("期望 Adjustment，得到 {other:?}"),
        }
        let filter = object(
            ObjectType::Filter,
            json!({"filter_name": "box_blur", "params": {"radius": 2}}),
        );
        match parse_object(&filter) {
            Primitive::Filter { name, params } => {
                assert_eq!(name, "box_blur");
                assert_eq!(params["radius"], json!(2));
            }
            other => panic!("期望 Filter，得到 {other:?}"),
        }
        let broken = object(ObjectType::Adjustment, json!({}));
        assert!(matches!(
            parse_object(&broken),
            Primitive::Unsupported { .. }
        ));
    }

    #[test]
    fn colors_accept_linear_and_byte_forms() {
        assert_eq!(
            parse_color(&json!([0.1, 0.2, 0.3, 0.4])),
            [0.1, 0.2, 0.3, 0.4]
        );
        let byte = parse_color(&json!({"r": 255, "g": 0, "b": 0}));
        assert!((byte[0] - 1.0).abs() < 1e-6);
        assert_eq!(byte[3], 1.0, "缺省 alpha = 255");
        assert_eq!(parse_color(&json!(null)), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn layer_bbox_is_union_of_object_bboxes() {
        let mut state = yanshi_core::DocumentState::empty();
        state.width = 100;
        state.height = 100;
        let layer = yanshi_core::Layer {
            id: "layer_1".to_owned(),
            name: "l".to_owned(),
            layer_type: yanshi_core::LayerType::Raster,
            parent_id: None,
            z_index: 0,
            blend_mode: "normal".to_owned(),
            opacity: 1.0,
            visible: true,
            locked: false,
            alpha_lock: false,
            clipping_mask: false,
            mask_id: None,
            transform: Transform::IDENTITY,
            medium: None,
            style: None,
            metadata: Value::Null,
            blobs: Vec::new(),
            created_by: "a1".to_owned(),
            updated_by: None,
            deleted_by: None,
        };
        state.layers.insert("layer_1".to_owned(), layer);
        let mut first = object(
            ObjectType::Shape,
            json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 10, "h": 10}}}),
        );
        first.id = "obj_a".to_owned();
        let mut second = object(
            ObjectType::Shape,
            json!({"geometry": {"kind": "rect", "bbox": {"x": 20, "y": 20, "w": 10, "h": 10}}}),
        );
        second.id = "obj_b".to_owned();
        state.objects.insert("obj_a".to_owned(), first);
        state.objects.insert("obj_b".to_owned(), second);
        assert_eq!(
            layer_bbox(&state, "layer_1"),
            Some(Bbox::new(0.0, 0.0, 30.0, 30.0))
        );
        assert_eq!(layer_bbox(&state, "layer_missing"), None);
    }

    #[test]
    fn subpaths_json_roundtrip_is_bitwise_identity() {
        let geometry = json!({
            "fill_rule": "nonzero",
            "subpaths": [
                {"start": [0.1, -20.5], "closed": true, "segments": [
                    {"op": "C", "c1": [1.25, 2.5], "c2": [3.75, 4.125], "to": [5.0, 6.0]},
                    {"op": "L", "to": [0.1, -20.5]}
                ]},
                {"start": [7.0, 8.0], "closed": false, "segments": [
                    {"op": "L", "to": [9.5, 10.25]}
                ]}
            ]
        });
        let parsed = parse_path_subpaths(&geometry).expect("载荷应合法");
        let back = subpaths_to_json(&parsed.subpaths);
        let reparsed = parse_path_subpaths(&serde_json::json!({
            "fill_rule": parsed.fill_rule.as_str(),
            "subpaths": back,
        }))
        .expect("序列化产物应能被同一份解析吃回去");
        assert_eq!(reparsed.fill_rule, parsed.fill_rule);
        assert_eq!(reparsed.subpaths.len(), parsed.subpaths.len());
        for (a, b) in parsed.subpaths.iter().zip(reparsed.subpaths.iter()) {
            assert_eq!(a.start.0.to_bits(), b.start.0.to_bits());
            assert_eq!(a.start.1.to_bits(), b.start.1.to_bits());
            assert_eq!(a.closed, b.closed);
            assert_eq!(a.segments.len(), b.segments.len());
            for (sa, sb) in a.segments.iter().zip(b.segments.iter()) {
                match (*sa, *sb) {
                    (PathSeg::Line { to: ta }, PathSeg::Line { to: tb }) => {
                        assert_eq!(ta.0.to_bits(), tb.0.to_bits());
                        assert_eq!(ta.1.to_bits(), tb.1.to_bits());
                    }
                    (
                        PathSeg::Cubic {
                            c1: a1,
                            c2: a2,
                            to: ta,
                        },
                        PathSeg::Cubic {
                            c1: b1,
                            c2: b2,
                            to: tb,
                        },
                    ) => {
                        for (pa, pb) in [a1, a2, ta].iter().zip([b1, b2, tb].iter()) {
                            assert_eq!(pa.0.to_bits(), pb.0.to_bits());
                            assert_eq!(pa.1.to_bits(), pb.1.to_bits());
                        }
                    }
                    _ => panic!("段类型在往返中变了：{sa:?} → {sb:?}"),
                }
            }
        }
    }
    /// 第 1440 轮审计：`at_start`/`at_end` **存在但非数**曾被 `unwrap_or(默认)` 静默
    #[test]
    fn brightness_ramp_non_numeric_value_is_refused_not_defaulted() {
        let hash = format!("sha256:{}", "b".repeat(64));
        let base = |ramp: Value| {
            json!({
                "type": "bitmap", "blob_hash": hash,
                "source": {"x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0},
                "width": 20, "height": 20,
                "brightness_ramp": ramp
            })
        };
        let err = parse_shape_texture(&base(json!({ "axis": "x", "at_start": "auto" })))
            .expect_err("at_start 是字符串 ⇒ 必须响亮拒绝，不许静默用默认 0 ✓");
        assert!(
            err.contains("at_start") && err.contains("必须是数字"),
            "要点名字段与类型要求：{err}"
        );
        let ok = parse_shape_texture(&base(json!({ "axis": "y" }))).unwrap();
        let (axis, at_start, at_end) = ok.brightness_ramp.expect("axis 给了就该有 ramp");
        assert_eq!((axis.as_str(), at_start, at_end), ("y", 0.0, 255.0));
    }

    #[test]
    fn raster_patch_blend_marker_parses_and_unknown_is_loud() {
        let data = |blend: serde_json::Value| {
            let mut value = json!({
                "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "size": 16, "mime_type": "image/x-yanshi-raw"},
                "width": 2,
                "height": 2,
                "region": {"x": 5, "y": 6, "w": 2, "h": 2},
            });
            if !blend.is_null() {
                value["blend"] = blend;
            }
            value
        };
        let good = object(ObjectType::RasterPatch, data(serde_json::Value::Null));
        match parse_object(&good) {
            Primitive::RasterPatch { blend, .. } => {
                assert_eq!(blend, PatchBlend::SourceOver, "无标记必须是老语义");
            }
            other => panic!("期望 RasterPatch，得到 {other:?}"),
        }
        let erased = object(ObjectType::RasterPatch, data(json!("erase")));
        match parse_object(&erased) {
            Primitive::RasterPatch { blend, .. } => {
                assert_eq!(blend, PatchBlend::Erase);
            }
            other => panic!("期望 RasterPatch，得到 {other:?}"),
        }
        let unknown = object(ObjectType::RasterPatch, data(json!("multiply")));
        match parse_object(&unknown) {
            Primitive::Unsupported { reason } => {
                assert!(reason.contains("blend"), "未知算子必须响亮，实测：{reason}");
            }
            other => panic!("未知 blend 应落 Unsupported，得到 {other:?}"),
        }
        let mut raw = data(json!("erase"));
        raw["raw_develop"] = json!({"engine": "test"});
        let conflict = object(ObjectType::RasterPatch, raw);
        match parse_object(&conflict) {
            Primitive::Unsupported { reason } => {
                assert!(reason.contains("raw_develop"), "实测：{reason}");
            }
            other => panic!("erase + raw_develop 应被拒绝，得到 {other:?}"),
        }
    }
}
