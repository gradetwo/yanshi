//! V7.0 全量汉字 3D 书写骨架规划、名家风格 DNA 与临摹比对引擎。
//!
//! 核心架构：
//! 1. 内嵌 MakeMeAHanzi 全量 9,574 字紧凑二进制中轴骨架表（RDP 简化 + i8 差分编码 + zlib 压缩），
//!    懒加载后按排序 Unicode 码点执行 O(log N) 零分配二分查找；
//! 2. 严格解耦 **个人名家风格 DNA（`MasterStyleDNA`）** 与 **笔墨纸工具材料（`MaterialRig`）**：
//!    气质取法（碑/帖、重心、中宫）+ 笔法习惯（起收、中侧锋、转折、标志性动作）+ 点画量化 + 结字规律 + 章法节奏；
//! 3. 五体几何形变（楷/行/草/隶/篆）+ 名家 DNA 形变 + 6-DoF 3D 运动轨迹合成（`x, y, z, pressure, roll_deg, dwell_ms, time_ms`）；
//! 4. 支持“慢临抓形（`slow_form`）”与“快临抓势（`fast_momentum`）”双模式、自动读帖特征清单（`style_brief`）
//!    以及临摹四维对比诊断（`compare_stroke_plan`）。

use std::io::Read;
use std::sync::OnceLock;

use crate::rhythm::{is_chinese_punctuation, CalligraphySealSlot};
use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

use crate::rhythm::{
    layout_calligraphy_sheet, plan_calligraphy_dip_schedule, CalligraphyCharBox, CalligraphyPreset,
    CalligraphySheetRequest,
};

const HANZI_DB_ZLIB: &[u8] = include_bytes!("../assets/hanzi_medians.bin.zlib");
const HEADER_MAGIC: &[u8; 4] = b"YSHZ";

struct HanziSkeletonDb {
    raw: Vec<u8>,
    count: usize,
    cp_offset: usize,
    off_offset: usize,
    payload_offset: usize,
}

static HANZI_DB: OnceLock<HanziSkeletonDb> = OnceLock::new();

fn db() -> &'static HanziSkeletonDb {
    HANZI_DB.get_or_init(|| {
        let mut decoder = ZlibDecoder::new(HANZI_DB_ZLIB);
        let mut raw = Vec::with_capacity(1_200_000);
        decoder
            .read_to_end(&mut raw)
            .expect("embedded hanzi_medians.bin.zlib must decompress cleanly");
        assert!(
            raw.len() >= 12 && &raw[0..4] == HEADER_MAGIC,
            "invalid YSHZ header"
        );
        let version = u16::from_le_bytes([raw[4], raw[5]]);
        assert_eq!(version, 3, "unsupported YSHZ version");
        let count = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
        let cp_offset = 12usize;
        let off_offset = cp_offset + count * 4;
        let payload_offset = off_offset + count * 4;
        assert!(raw.len() >= payload_offset, "truncated YSHZ index");
        HanziSkeletonDb {
            raw,
            count,
            cp_offset,
            off_offset,
            payload_offset,
        }
    })
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

/// 返回内嵌汉字骨架库的总收录字数（全量 9,574 字）。
pub fn hanzi_db_count() -> usize {
    db().count
}

/// 汉字 IDS 结字结构类型（来自 MakeMeAHanzi `dictionary.txt`）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructureKind {
    #[default]
    Atomic,
    LeftRight,
    TopBottom,
    LeftMiddleRight,
    TopMiddleBottom,
    SurroundFull,
    SurroundAbove,
    SurroundBelow,
    SurroundLeft,
    SurroundUpperLeft,
    SurroundUpperRight,
    SurroundLowerLeft,
    Overlaid,
}

impl StructureKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::LeftRight,
            2 => Self::TopBottom,
            3 => Self::LeftMiddleRight,
            4 => Self::TopMiddleBottom,
            5 => Self::SurroundFull,
            6 => Self::SurroundAbove,
            7 => Self::SurroundBelow,
            8 => Self::SurroundLeft,
            9 => Self::SurroundUpperLeft,
            10 => Self::SurroundUpperRight,
            11 => Self::SurroundLowerLeft,
            12 => Self::Overlaid,
            _ => Self::Atomic,
        }
    }

    pub fn is_surround(self) -> bool {
        matches!(
            self,
            Self::SurroundFull
                | Self::SurroundAbove
                | Self::SurroundBelow
                | Self::SurroundLeft
                | Self::SurroundUpperLeft
                | Self::SurroundUpperRight
                | Self::SurroundLowerLeft
        )
    }
}

/// 单个汉字的完整骨架记录（含 IDS 结构类型与每笔所属部首槽位）。
#[derive(Clone, Debug)]
pub struct HanziSkeletonRecord {
    pub structure_kind: StructureKind,
    pub strokes: Vec<Vec<[f32; 2]>>,
    /// 每笔所属顶层部首槽位：`0`=左/上/外框，`1`=右/下/内芯，`2`=第三部首，`255`=未标注
    pub comp_slots: Vec<u8>,
}

fn lookup_hanzi_record_exact(ch: char) -> Option<HanziSkeletonRecord> {
    let d = db();
    let target = ch as u32;
    let mut lo = 0usize;
    let mut hi = d.count;
    let mut found = None;
    while lo < hi {
        let mid = lo + ((hi - lo) >> 1);
        let cp = read_u32_le(&d.raw, d.cp_offset + mid * 4);
        if cp < target {
            lo = mid + 1;
        } else if cp > target {
            hi = mid;
        } else {
            found = Some(mid);
            break;
        }
    }
    let idx = found?;
    let rel_off = read_u32_le(&d.raw, d.off_offset + idx * 4) as usize;
    let mut pos = d.payload_offset + rel_off;
    if pos + 2 > d.raw.len() {
        return None;
    }
    let structure_kind = StructureKind::from_u8(d.raw[pos]);
    let stroke_count = d.raw[pos + 1] as usize;
    pos += 2;
    let mut strokes = Vec::with_capacity(stroke_count);
    let mut comp_slots = Vec::with_capacity(stroke_count);
    let inv255 = 1.0f32 / 255.0;
    for _ in 0..stroke_count {
        if pos + 2 > d.raw.len() {
            break;
        }
        let comp_slot = d.raw[pos];
        let pt_count = d.raw[pos + 1] as usize;
        pos += 2;
        if pt_count == 0 || pos + 2 > d.raw.len() {
            break;
        }
        let mut pts = Vec::with_capacity(pt_count);
        let mut cx = i32::from(d.raw[pos]);
        let mut cy = i32::from(d.raw[pos + 1]);
        pos += 2;
        pts.push([cx as f32 * inv255, cy as f32 * inv255]);
        for _ in 1..pt_count {
            if pos + 2 > d.raw.len() {
                break;
            }
            let dx = i32::from(d.raw[pos] as i8);
            let dy = i32::from(d.raw[pos + 1] as i8);
            pos += 2;
            cx = (cx + dx).clamp(0, 255);
            cy = (cy + dy).clamp(0, 255);
            pts.push([cx as f32 * inv255, cy as f32 * inv255]);
        }
        strokes.push(pts);
        comp_slots.push(comp_slot);
    }
    Some(HanziSkeletonRecord {
        structure_kind,
        strokes,
        comp_slots,
    })
}

/// 按繁简锁定策略查找骨架记录：`script_variant` 支持 `"auto" | "traditional" | "simplified"`。
pub fn lookup_hanzi_record_for_variant(
    ch: char,
    script_variant: &str,
) -> Option<HanziSkeletonRecord> {
    match script_variant {
        "simplified" => {
            let simp = crate::script_topology::resolve_variant_char(ch);
            lookup_hanzi_record_exact(simp).or_else(|| lookup_hanzi_record(ch))
        }
        "traditional" => {
            if let Some(rec) = lookup_hanzi_record_exact(ch) {
                return Some(rec);
            }
            let ortho = crate::script_topology::resolve_orthodox_variant_char(ch);
            if ortho != ch {
                if let Some(rec) = lookup_hanzi_record_exact(ortho) {
                    return Some(rec);
                }
            }
            let fb = crate::script_topology::resolve_variant_char(ch);
            if fb != ch && fb != ortho {
                lookup_hanzi_record_exact(fb)
            } else {
                None
            }
        }
        _ => lookup_hanzi_record(ch),
    }
}

/// 判断内置骨架表是否精确收录某字（不经过繁简/异体回退）。
pub fn has_exact_hanzi_record(ch: char) -> bool {
    lookup_hanzi_record_exact(ch).is_some()
}

/// O(log N) 二分查找单个汉字的完整骨架与部首结构记录（Y 轴向下，`[0.0..=1.0]`）。
pub fn lookup_hanzi_record(ch: char) -> Option<HanziSkeletonRecord> {
    if let Some(rec) = lookup_hanzi_record_exact(ch) {
        return Some(rec);
    }
    let ortho = crate::script_topology::resolve_orthodox_variant_char(ch);
    if ortho != ch {
        if let Some(rec) = lookup_hanzi_record_exact(ortho) {
            return Some(rec);
        }
    }
    let fb = crate::script_topology::resolve_variant_char(ch);
    if fb != ch && fb != ortho {
        return lookup_hanzi_record_exact(fb);
    }
    None
}

/// O(log N) 二分查找单个汉字的规范化中轴骨架（Y 轴向下，`[0.0..=1.0]` 归一化字框）。
pub fn lookup_hanzi_medians(ch: char) -> Option<Vec<Vec<[f32; 2]>>> {
    lookup_hanzi_record(ch).map(|r| r.strokes)
}

/// 1. 取法与整体气质。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Temperament {
    /// 碑帖倾向：`-1.0`（极帖圆润流美）.. `+1.0`（极碑方峻雄强）
    pub bei_tie_bias: f32,
    /// 字心重心纵坐标（`0.40` 偏高挺拔如欧/瘦金，`0.54` 稳沉厚重如颜/隶）
    pub center_of_gravity_y: f32,
    /// 整字欹侧倾角（度，正值右肩上扬）
    pub axis_slant_deg: f32,
    /// 中宫松紧：`-1.0`（极紧收如欧体）.. `+1.0`（极外拓宽博如颜体）
    pub palace_tension: f32,
    /// 整体气质关键词（如 `"雄强外拓"`、`"险峻紧结"`、`"流美自然"`）
    pub vibe: String,
}

/// 2b. 标志性动作（最能辨识个人风格的高频固定写法）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignatureMoves {
    /// 横画起笔顿切/竹节强度 `0.0..=1.0`（瘦金体/欧体高）
    pub heng_entry_hook: f32,
    /// 捺画燕尾/波磔夸张度 `0.0..=1.0`（隶书/颜体高）
    pub na_wave_exaggeration: f32,
    /// 钩画挑出角度（度，默认 -135 左上挑）
    pub gou_kick_angle_deg: f32,
    /// 钩画大小比例（`0.6` 短峭 .. `1.3` 饱满）
    pub gou_size_ratio: f32,
    /// 撇画弧度（正值外弯舒展，负值直挺劲利）
    pub pie_curvature: f32,
    /// 点画形态：`round_thick` | `sharp_triangular` | `droplet` | `chisel`
    pub dian_shape: String,
}

/// 2. 笔法习惯（起收、中侧锋、转折、节奏与标志性动作）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushworkHabits {
    /// 默认起笔：`cangfeng`（藏锋逆入）| `lufeng`（露锋切入）
    pub default_entry: String,
    /// 默认收笔：`huifeng`（回锋）| `chufeng`（出锋）| `dunshou`（顿收）| `yanwei`（燕尾波挑）
    pub default_exit: String,
    /// 默认用锋：`zhongfeng`（中锋）| `cefeng`（侧锋）| `jiaofeng`（绞锋）
    pub default_edge: String,
    /// 转折风格：`square_chisel`（方折）| `round`（圆转）| `auto`
    pub corner_style: String,
    /// 提按幅度 `0.0..=1.0`
    pub press_lift_amp: f32,
    /// 行笔速度倍率（`0.6` 沉缓涩进 .. `1.7` 疾扫飞白）
    pub tempo_scale: f32,
    /// 起收与转折停顿倍率（`0.5` 轻快 .. `2.0` 重顿）
    pub pause_emphasis: f32,
    /// 连带牵丝倾向 `0.0..=1.0`
    pub ligature_tendency: f32,
    /// 枯润飞白对比 `0.0..=1.0`
    pub dry_contrast: f32,
    /// 标志性笔画动作
    pub signature_moves: SignatureMoves,
}

/// 3. 点画形态量化参数。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeMetrics {
    /// 横画扛肩上扬角（度，如欧体 `+6.5°`，隶书 `-0.5°`）
    pub heng_tilt_deg: f32,
    /// 横画相对粗细倍率
    pub heng_weight: f32,
    /// 竖画相对粗细倍率（颜体横细竖粗典型特征）
    pub shu_weight: f32,
    /// 竖画微曲度（`+` 相向微弧如颜体，`-` 相背挺劲如欧体，`0` 垂直）
    pub shu_bow_curvature: f32,
    /// 主笔夸张伸展倍率（`1.0..=1.35`）
    pub primary_stretch: f32,
    /// 副笔简化收敛倍率（`0.75..=1.0`）
    pub secondary_simplify: f32,
    /// 笔画间距松紧偏移（`-0.18..=+0.18`）
    pub stroke_gap_bias: f32,
}

/// 4. 结字规律。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StructureRules {
    /// 字形高宽比（`>1.0` 瘦长如欧/瘦金，`<1.0` 扁方如隶书）
    pub aspect_ratio: f32,
    /// 左右结构左收右放度（`>0` 左紧右放）
    pub lr_balance: f32,
    /// 上下结构水平错位（王铎/郑板桥险绝奇趣）
    pub tb_stagger_x: f32,
    /// 横画等距程度 `0.0..=1.0`
    pub spacing_evenness: f32,
    /// 竖画平行度 `0.0..=1.0`
    pub vertical_parallelism: f32,
}

/// 5. 章法与气息习惯。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompositionHabits {
    /// 轴线摆动幅度（相对字宽）
    pub col_sway_amp: f32,
    /// 字形大小错落幅度
    pub char_scale_variance: f32,
    /// 是否启用 2~3 字行草聚散字组
    pub grouping_enabled: bool,
    /// 典型一蘸续航字数
    pub dip_interval_chars: u8,
}

/// 6. 独立工具材料配置（与名家 DNA 解耦：换笔/换纸只变材料效果，不改个人用笔习惯）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialRig {
    pub brush_name: String,
    pub paper_kind: String,
    pub ink_glue: String,
    pub water_load: f32,
    pub tip_ink: f32,
    pub belly_ink: f32,
}

/// V7.2.1 局部材料覆写：所有字段均可选，仅覆盖用户显式传入的字段，其余保留名家 DNA 默认值。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialRigOverride {
    #[serde(default)]
    pub brush_name: Option<String>,
    #[serde(default)]
    pub paper_kind: Option<String>,
    #[serde(default)]
    pub ink_glue: Option<String>,
    #[serde(default)]
    pub water_load: Option<f32>,
    #[serde(default)]
    pub tip_ink: Option<f32>,
    #[serde(default)]
    pub belly_ink: Option<f32>,
}

/// 合法内置毛笔名称白名单（与 assets/brushes/maobi-*.myb 严格一致）。
pub const CANONICAL_MAOBI_BRUSHES: &[&str] = &[
    "maobi-yanghao-wash",
    "maobi-langhao",
    "maobi-jianhao",
    "maobi-shufa",
    "maobi-gouxian",
    "maobi-kubi-feibai",
    "maobi-sanfeng",
    "maobi-paishua",
    "maobi-baiyun-wash",
];

impl MaterialRigOverride {
    /// 校验局部覆写参数是否合法（笔刷名、纸性、含水与墨量范围）。
    pub fn validate(&self) -> Result<(), String> {
        if let Some(ref b) = self.brush_name {
            let norm = b.trim().trim_end_matches(".myb");
            if norm.is_empty() || !CANONICAL_MAOBI_BRUSHES.contains(&norm) {
                return Err(format!(
                    "未知或不支持的毛笔名「{b}」，可用：{:?}",
                    CANONICAL_MAOBI_BRUSHES
                ));
            }
        }
        if let Some(ref p) = self.paper_kind {
            if !matches!(
                p.trim().to_ascii_lowercase().as_str(),
                "xuan_raw" | "xuan_semi" | "xuan_sized" | "silk_sized" | "antique_hemp"
            ) {
                return Err(format!(
                    "未知 paper_kind「{p}」，可用：xuan_raw / xuan_semi / xuan_sized / silk_sized / antique_hemp"
                ));
            }
        }
        if let Some(w) = self.water_load {
            if !(0.0..=1.0).contains(&w) {
                return Err(format!("water_load 需在 0.0..=1.0 范围内，实际为 {w}"));
            }
        }
        if let Some(t) = self.tip_ink {
            if !(0.0..=1.0).contains(&t) {
                return Err(format!("tip_ink 需在 0.0..=1.0 范围内，实际为 {t}"));
            }
        }
        if let Some(b) = self.belly_ink {
            if !(0.0..=1.0).contains(&b) {
                return Err(format!("belly_ink 需在 0.0..=1.0 范围内，实际为 {b}"));
            }
        }
        Ok(())
    }

    /// 将局部覆写合并到基础 `MaterialRig` 上。
    pub fn apply_to(&self, base: &MaterialRig) -> MaterialRig {
        MaterialRig {
            brush_name: self
                .brush_name
                .as_ref()
                .map(|s| s.trim().trim_end_matches(".myb").to_string())
                .unwrap_or_else(|| base.brush_name.clone()),
            paper_kind: self
                .paper_kind
                .clone()
                .unwrap_or_else(|| base.paper_kind.clone()),
            ink_glue: self
                .ink_glue
                .clone()
                .unwrap_or_else(|| base.ink_glue.clone()),
            water_load: self.water_load.unwrap_or(base.water_load).clamp(0.0, 1.0),
            tip_ink: self.tip_ink.unwrap_or(base.tip_ink).clamp(0.0, 1.0),
            belly_ink: self.belly_ink.unwrap_or(base.belly_ink).clamp(0.0, 1.0),
        }
    }
}

impl From<MaterialRig> for MaterialRigOverride {
    fn from(m: MaterialRig) -> Self {
        Self {
            brush_name: Some(m.brush_name),
            paper_kind: Some(m.paper_kind),
            ink_glue: Some(m.ink_glue),
            water_load: Some(m.water_load),
            tip_ink: Some(m.tip_ink),
            belly_ink: Some(m.belly_ink),
        }
    }
}

/// 名家/书体风格完整 DNA 画像。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MasterStyleDNA {
    pub id: String,
    pub display_name: String,
    pub script: String,
    pub temperament: Temperament,
    pub brushwork: BrushworkHabits,
    pub stroke_metrics: StrokeMetrics,
    pub structure: StructureRules,
    pub composition: CompositionHabits,
    pub default_material: MaterialRig,
    /// 读帖特征清单（临摹前抓住高频重复特征与标志性动作）
    pub style_brief: Vec<String>,
}

/// 解析书体与名家 DNA（支持中英文别名；`master` 为空时按 `script` 返回规范基线）。
pub fn resolve_master_style_dna(script: &str, master: Option<&str>) -> MasterStyleDNA {
    let key = master
        .map(|m| m.trim().to_ascii_lowercase())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| script.trim().to_ascii_lowercase());

    match key.as_str() {
        "yanti" | "yan" | "yan_zhenqing" | "颜体" | "颜真卿" => MasterStyleDNA {
            id: "yanti".into(),
            display_name: "颜真卿（颜楷）".into(),
            script: "kaishu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.45,
                center_of_gravity_y: 0.52,
                axis_slant_deg: 0.8,
                palace_tension: 0.72,
                vibe: "雄强宽博、外拓厚重".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.78,
                tempo_scale: 0.82,
                pause_emphasis: 1.45,
                ligature_tendency: 0.08,
                dry_contrast: 0.18,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.35,
                    na_wave_exaggeration: 0.65,
                    gou_kick_angle_deg: -130.0,
                    gou_size_ratio: 1.15,
                    pie_curvature: 0.25,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 2.5,
                heng_weight: 0.76,
                shu_weight: 1.28,
                shu_bow_curvature: 0.28,
                primary_stretch: 1.10,
                secondary_simplify: 0.94,
                stroke_gap_bias: 0.06,
            },
            structure: StructureRules {
                aspect_ratio: 0.98,
                lr_balance: 0.08,
                tb_stagger_x: 0.0,
                spacing_evenness: 0.88,
                vertical_parallelism: 0.72,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.03,
                char_scale_variance: 0.05,
                grouping_enabled: false,
                dip_interval_chars: 4,
            },
            default_material: MaterialRig {
                brush_name: "maobi-yanghao-wash".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "youyan".into(),
                water_load: 0.48,
                tip_ink: 0.92,
                belly_ink: 0.72,
            },
            style_brief: vec![
                "取法：雄强外拓、中宫宽松，字形端方略宽".into(),
                "笔法：藏锋逆入、中锋厚实、圆转篆籀意，横细竖粗反差显著".into(),
                "结字：竖画相向微抱弧，蚕头燕尾式厚重捺脚，点画圆浑饱满".into(),
            ],
        },
        "outi" | "ou" | "ouyang_xun" | "欧体" | "欧阳询" => MasterStyleDNA {
            id: "outi".into(),
            display_name: "欧阳询（欧楷）".into(),
            script: "kaishu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.84,
                center_of_gravity_y: 0.43,
                axis_slant_deg: 2.4,
                palace_tension: -0.88,
                vibe: "险峻紧结、森严瘦硬".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "dunshou".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "square_chisel".into(),
                press_lift_amp: 0.68,
                tempo_scale: 0.92,
                pause_emphasis: 1.35,
                ligature_tendency: 0.06,
                dry_contrast: 0.15,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.62,
                    na_wave_exaggeration: 0.48,
                    gou_kick_angle_deg: -145.0,
                    gou_size_ratio: 0.85,
                    pie_curvature: -0.18,
                    dian_shape: "sharp_triangular".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 7.4,
                heng_weight: 0.78,
                shu_weight: 0.96,
                shu_bow_curvature: -0.32,
                primary_stretch: 1.28,
                secondary_simplify: 0.84,
                stroke_gap_bias: -0.12,
            },
            structure: StructureRules {
                aspect_ratio: 1.28,
                lr_balance: 0.16,
                tb_stagger_x: 0.03,
                spacing_evenness: 0.94,
                vertical_parallelism: 0.90,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.02,
                char_scale_variance: 0.04,
                grouping_enabled: false,
                dip_interval_chars: 3,
            },
            default_material: MaterialRig {
                brush_name: "maobi-langhao".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "youyan".into(),
                water_load: 0.40,
                tip_ink: 0.94,
                belly_ink: 0.68,
            },
            style_brief: vec![
                "取法：险绝紧结、重心偏高、字形修长（高宽比约 1.18）".into(),
                "笔法：方笔切入、折笔棱角分明，竖画相背挺拔劲健".into(),
                "结字：中宫极紧、横画显著右倾扛肩（+6.5°），主笔大胆伸展".into(),
            ],
        },
        "shoujin" | "huizong" | "瘦金" | "瘦金体" | "赵佶" => MasterStyleDNA {
            id: "shoujin".into(),
            display_name: "赵佶（瘦金体）".into(),
            script: "kaishu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.35,
                center_of_gravity_y: 0.42,
                axis_slant_deg: 2.8,
                palace_tension: -0.62,
                vibe: "瘦劲犀利、铁画银钩".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "chufeng".into(),
                default_edge: "cefeng".into(),
                corner_style: "square_chisel".into(),
                press_lift_amp: 0.92,
                tempo_scale: 1.15,
                pause_emphasis: 1.50,
                ligature_tendency: 0.22,
                dry_contrast: 0.12,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.95,
                    na_wave_exaggeration: 0.58,
                    gou_kick_angle_deg: -152.0,
                    gou_size_ratio: 0.72,
                    pie_curvature: -0.25,
                    dian_shape: "sharp_triangular".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 6.2,
                heng_weight: 0.58,
                shu_weight: 0.66,
                shu_bow_curvature: -0.10,
                primary_stretch: 1.32,
                secondary_simplify: 0.80,
                stroke_gap_bias: -0.04,
            },
            structure: StructureRules {
                aspect_ratio: 1.24,
                lr_balance: 0.14,
                tb_stagger_x: 0.04,
                spacing_evenness: 0.86,
                vertical_parallelism: 0.92,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.03,
                char_scale_variance: 0.06,
                grouping_enabled: false,
                dip_interval_chars: 2,
            },
            default_material: MaterialRig {
                brush_name: "maobi-shufa".into(),
                paper_kind: "xuan_sized".into(),
                ink_glue: "youyan".into(),
                water_load: 0.34,
                tip_ink: 0.96,
                belly_ink: 0.64,
            },
            style_brief: vec![
                "取法：瘦硬通神、高宽比约 1.24，字内留白朗阔而骨骼极细劲".into(),
                "笔法：露锋锐入、竹节状重顿收笔与夸张提按反差（中段细如游丝）".into(),
                "标志动作：横末重顿回压、撇如兰叶锋利出尖、转折先提后重顿".into(),
            ],
        },
        "erwang" | "wang_xizhi" | "lanting" | "二王" | "王羲之" | "兰亭" => MasterStyleDNA {
            id: "erwang".into(),
            display_name: "二王（兰亭行书）".into(),
            script: "xingshu".into(),
            temperament: Temperament {
                bei_tie_bias: -0.68,
                center_of_gravity_y: 0.47,
                axis_slant_deg: 3.5,
                palace_tension: -0.15,
                vibe: "流美中和、俊逸灵动".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "chufeng".into(),
                default_edge: "cefeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.72,
                tempo_scale: 1.24,
                pause_emphasis: 0.85,
                ligature_tendency: 0.68,
                dry_contrast: 0.32,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.30,
                    na_wave_exaggeration: 0.35,
                    gou_kick_angle_deg: -138.0,
                    gou_size_ratio: 0.95,
                    pie_curvature: 0.32,
                    dian_shape: "droplet".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 5.2,
                heng_weight: 0.88,
                shu_weight: 1.02,
                shu_bow_curvature: 0.14,
                primary_stretch: 1.18,
                secondary_simplify: 0.84,
                stroke_gap_bias: -0.02,
            },
            structure: StructureRules {
                aspect_ratio: 1.06,
                lr_balance: 0.14,
                tb_stagger_x: 0.06,
                spacing_evenness: 0.68,
                vertical_parallelism: 0.65,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.08,
                char_scale_variance: 0.16,
                grouping_enabled: true,
                dip_interval_chars: 5,
            },
            default_material: MaterialRig {
                brush_name: "maobi-jianhao".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "youyan".into(),
                water_load: 0.52,
                tip_ink: 0.88,
                belly_ink: 0.64,
            },
            style_brief: vec![
                "取法：帖学正脉、不激不厉，字势微右倾呈流美欹侧之姿".into(),
                "笔法：露锋顺入、中侧锋互用、圆转流利，上下笔意牵丝映带自然".into(),
                "章法：字形大小错落、2~3 字聚散成组，行气绵延不断".into(),
            ],
        },
        "wangduo" | "wang_duo" | "王铎" => MasterStyleDNA {
            id: "wangduo".into(),
            display_name: "王铎（涨墨行草）".into(),
            script: "xingshu".into(),
            temperament: Temperament {
                bei_tie_bias: -0.20,
                center_of_gravity_y: 0.48,
                axis_slant_deg: 5.5,
                palace_tension: 0.25,
                vibe: "跌宕纵横、涨墨酣畅".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "chufeng".into(),
                default_edge: "jiaofeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.88,
                tempo_scale: 1.32,
                pause_emphasis: 1.15,
                ligature_tendency: 0.78,
                dry_contrast: 0.86,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.42,
                    na_wave_exaggeration: 0.50,
                    gou_kick_angle_deg: -128.0,
                    gou_size_ratio: 1.10,
                    pie_curvature: 0.42,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 7.5,
                heng_weight: 1.05,
                shu_weight: 1.18,
                shu_bow_curvature: 0.22,
                primary_stretch: 1.28,
                secondary_simplify: 0.78,
                stroke_gap_bias: -0.06,
            },
            structure: StructureRules {
                aspect_ratio: 1.12,
                lr_balance: 0.20,
                tb_stagger_x: 0.14,
                spacing_evenness: 0.48,
                vertical_parallelism: 0.45,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.24,
                char_scale_variance: 0.26,
                grouping_enabled: true,
                dip_interval_chars: 7,
            },
            default_material: MaterialRig {
                brush_name: "maobi-yanghao-wash".into(),
                paper_kind: "xuan_raw".into(),
                ink_glue: "zhangmo".into(),
                water_load: 0.76,
                tip_ink: 0.90,
                belly_ink: 0.78,
            },
            style_brief: vec![
                "取法：源自二王而纵横开阖，中轴左右剧烈摆动、上下错位取险".into(),
                "笔法：绞锋裹毫、顿挫苍劲，一蘸写 6~7 字形成极强涨—润—渴—枯对比".into(),
                "章法：连绵大字组与细劲游丝交替，疏密大开大合".into(),
            ],
        },
        "kuangcao" | "huaisu" | "zhang_xu" | "狂草" | "怀素" | "张旭" => MasterStyleDNA {
            id: "kuangcao".into(),
            display_name: "怀素（狂草）".into(),
            script: "caoshu".into(),
            temperament: Temperament {
                bei_tie_bias: -0.82,
                center_of_gravity_y: 0.46,
                axis_slant_deg: 6.8,
                palace_tension: 0.38,
                vibe: "狂逸奔放、骤雨旋风".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "chufeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.85,
                tempo_scale: 1.62,
                pause_emphasis: 0.62,
                ligature_tendency: 0.94,
                dry_contrast: 0.82,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.15,
                    na_wave_exaggeration: 0.25,
                    gou_kick_angle_deg: -120.0,
                    gou_size_ratio: 1.25,
                    pie_curvature: 0.55,
                    dian_shape: "droplet".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 8.0,
                heng_weight: 0.86,
                shu_weight: 0.94,
                shu_bow_curvature: 0.35,
                primary_stretch: 1.35,
                secondary_simplify: 0.68,
                stroke_gap_bias: 0.08,
            },
            structure: StructureRules {
                aspect_ratio: 1.08,
                lr_balance: 0.18,
                tb_stagger_x: 0.18,
                spacing_evenness: 0.35,
                vertical_parallelism: 0.32,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.20,
                char_scale_variance: 0.32,
                grouping_enabled: true,
                dip_interval_chars: 8,
            },
            default_material: MaterialRig {
                brush_name: "maobi-jianhao".into(),
                paper_kind: "xuan_raw".into(),
                ink_glue: "songyan".into(),
                water_load: 0.62,
                tip_ink: 0.88,
                belly_ink: 0.66,
            },
            style_brief: vec![
                "取法：使转如环、奔蛇走虺，以连绵草势破方整字框".into(),
                "笔法：疾行中锋、大圆转无停滞，高频游丝牵丝与离心飞白".into(),
                "结字：副笔大幅简省化弧，主笔纵逸穿插、大小急剧悬殊".into(),
            ],
        },
        "zheng_banqiao" | "banqiao" | "郑板桥" | "六分半书" => MasterStyleDNA {
            id: "zheng_banqiao".into(),
            display_name: "郑板桥（六分半书）".into(),
            script: "lishu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.52,
                center_of_gravity_y: 0.50,
                axis_slant_deg: -3.2,
                palace_tension: 0.40,
                vibe: "奇倔雅逸、乱石铺街".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "yanwei".into(),
                default_edge: "cefeng".into(),
                corner_style: "square_chisel".into(),
                press_lift_amp: 0.82,
                tempo_scale: 1.05,
                pause_emphasis: 1.10,
                ligature_tendency: 0.32,
                dry_contrast: 0.58,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.50,
                    na_wave_exaggeration: 0.82,
                    gou_kick_angle_deg: -140.0,
                    gou_size_ratio: 0.90,
                    pie_curvature: 0.45,
                    dian_shape: "chisel".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: -2.2,
                heng_weight: 0.82,
                shu_weight: 1.12,
                shu_bow_curvature: -0.15,
                primary_stretch: 1.30,
                secondary_simplify: 0.82,
                stroke_gap_bias: 0.05,
            },
            structure: StructureRules {
                aspect_ratio: 0.88,
                lr_balance: -0.14,
                tb_stagger_x: 0.16,
                spacing_evenness: 0.42,
                vertical_parallelism: 0.48,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.15,
                char_scale_variance: 0.28,
                grouping_enabled: false,
                dip_interval_chars: 5,
            },
            default_material: MaterialRig {
                brush_name: "maobi-langhao".into(),
                paper_kind: "xuan_raw".into(),
                ink_glue: "songyan".into(),
                water_load: 0.50,
                tip_ink: 0.90,
                belly_ink: 0.62,
            },
            style_brief: vec![
                "取法：以画兰竹笔法入书，隶楷行参半、字形扁长交替如乱石铺街".into(),
                "笔法：兰叶撇捺修长舒展，横画略向右下俯势带隶波".into(),
                "结字：故意打破等距与对齐，左右上下错落取奇趣".into(),
            ],
        },
        "lishu" | "隶书" => MasterStyleDNA {
            id: "lishu".into(),
            display_name: "汉隶（曹全/礼器基线）".into(),
            script: "lishu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.62,
                center_of_gravity_y: 0.52,
                axis_slant_deg: 0.0,
                palace_tension: 0.55,
                vibe: "古拙端雅、扁方舒展".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "yanwei".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.72,
                tempo_scale: 0.78,
                pause_emphasis: 1.40,
                ligature_tendency: 0.02,
                dry_contrast: 0.22,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.55,
                    na_wave_exaggeration: 0.95,
                    gou_kick_angle_deg: -135.0,
                    gou_size_ratio: 0.70,
                    pie_curvature: 0.35,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: -0.5,
                heng_weight: 1.08,
                shu_weight: 0.92,
                shu_bow_curvature: 0.08,
                primary_stretch: 1.28,
                secondary_simplify: 0.92,
                stroke_gap_bias: 0.04,
            },
            structure: StructureRules {
                aspect_ratio: 0.76,
                lr_balance: 0.05,
                tb_stagger_x: 0.0,
                spacing_evenness: 0.90,
                vertical_parallelism: 0.85,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.02,
                char_scale_variance: 0.05,
                grouping_enabled: false,
                dip_interval_chars: 4,
            },
            default_material: MaterialRig {
                brush_name: "maobi-yanghao-wash".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "songyan".into(),
                water_load: 0.46,
                tip_ink: 0.90,
                belly_ink: 0.70,
            },
            style_brief: vec![
                "取法：横向扁方（高宽比约 0.76），平正古雅、波磔分明".into(),
                "笔法：逆锋起笔蚕头圆厚，主横/主捺一波三折燕尾上扬（雁不双飞）".into(),
                "结字：横平竖直、布白匀称，折笔化方为圆".into(),
            ],
        },
        "zhuanshu" | "篆书" => MasterStyleDNA {
            id: "zhuanshu".into(),
            display_name: "小篆（玉筋篆基线）".into(),
            script: "zhuanshu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.50,
                center_of_gravity_y: 0.44,
                axis_slant_deg: 0.0,
                palace_tension: -0.10,
                vibe: "古朴静穆、婉通匀净".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.14,
                tempo_scale: 0.65,
                pause_emphasis: 1.20,
                ligature_tendency: 0.0,
                dry_contrast: 0.10,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.05,
                    na_wave_exaggeration: 0.0,
                    gou_kick_angle_deg: -135.0,
                    gou_size_ratio: 0.35,
                    pie_curvature: 0.30,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 0.0,
                heng_weight: 0.96,
                shu_weight: 0.96,
                shu_bow_curvature: 0.12,
                primary_stretch: 1.04,
                secondary_simplify: 0.98,
                stroke_gap_bias: 0.02,
            },
            structure: StructureRules {
                aspect_ratio: 1.32,
                lr_balance: 0.0,
                tb_stagger_x: 0.0,
                spacing_evenness: 0.96,
                vertical_parallelism: 0.95,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.01,
                char_scale_variance: 0.02,
                grouping_enabled: false,
                dip_interval_chars: 4,
            },
            default_material: MaterialRig {
                brush_name: "maobi-yanghao-wash".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "songyan".into(),
                water_load: 0.44,
                tip_ink: 0.90,
                belly_ink: 0.72,
            },
            style_brief: vec![
                "取法：修长匀整（高宽比约 1.32）、上密下疏、左右对称静穆".into(),
                "笔法：全程中锋匀速、藏头护尾、提按起伏极小，线质如玉筋".into(),
                "转折：所有折角圆转无圭角，无波挑无出锋钩".into(),
            ],
        },
        "xingshu" | "行书" => resolve_master_style_dna("xingshu", Some("erwang")),
        "caoshu" | "草书" => resolve_master_style_dna("caoshu", Some("kuangcao")),
        "liuti" | "liu" | "liu_gongquan" | "柳体" | "柳公权" => MasterStyleDNA {
            id: "liuti".into(),
            display_name: "柳公权（柳楷·玄秘塔）".into(),
            script: "kaishu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.74,
                center_of_gravity_y: 0.49,
                axis_slant_deg: 1.4,
                palace_tension: -0.72,
                vibe: "骨力遒劲、内紧外放、清健斩截".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "dunshou".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "square_chisel".into(),
                press_lift_amp: 0.92,
                tempo_scale: 0.90,
                pause_emphasis: 1.48,
                ligature_tendency: 0.05,
                dry_contrast: 0.16,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.58,
                    na_wave_exaggeration: 0.52,
                    gou_kick_angle_deg: -142.0,
                    gou_size_ratio: 1.05,
                    pie_curvature: -0.14,
                    dian_shape: "sharp_triangular".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 5.2,
                heng_weight: 0.68,
                shu_weight: 1.18,
                shu_bow_curvature: -0.14,
                primary_stretch: 1.30,
                secondary_simplify: 0.84,
                stroke_gap_bias: -0.06,
            },
            structure: StructureRules {
                aspect_ratio: 1.02,
                lr_balance: 0.14,
                tb_stagger_x: 0.01,
                spacing_evenness: 0.92,
                vertical_parallelism: 0.88,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.02,
                char_scale_variance: 0.04,
                grouping_enabled: false,
                dip_interval_chars: 3,
            },
            default_material: MaterialRig {
                brush_name: "maobi-langhao".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "youyan".into(),
                water_load: 0.42,
                tip_ink: 0.95,
                belly_ink: 0.60,
            },
            style_brief: vec![
                "取法：颜筋柳骨，中宫极紧、四面辐射舒展，清刚瘦硬".into(),
                "笔法：方笔斩截、起收重顿中段提瘦，折角顿挫分明".into(),
                "结字：横细竖健扛肩显著（+5.8°），主笔长枪大戟".into(),
            ],
        },
        "zhaoti" | "zhao" | "zhao_mengfu" | "赵体" | "赵孟頫" => MasterStyleDNA {
            id: "zhaoti".into(),
            display_name: "赵孟頫（赵楷/行楷）".into(),
            script: "kaishu".into(),
            temperament: Temperament {
                bei_tie_bias: -0.68,
                center_of_gravity_y: 0.50,
                axis_slant_deg: 2.0,
                palace_tension: 0.18,
                vibe: "秀润圆劲、流美遒丽、楷中寓行".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.64,
                tempo_scale: 1.12,
                pause_emphasis: 0.96,
                ligature_tendency: 0.42,
                dry_contrast: 0.16,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.30,
                    na_wave_exaggeration: 0.48,
                    gou_kick_angle_deg: -128.0,
                    gou_size_ratio: 0.96,
                    pie_curvature: 0.24,
                    dian_shape: "droplet_taper".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 4.8,
                heng_weight: 0.88,
                shu_weight: 1.04,
                shu_bow_curvature: 0.12,
                primary_stretch: 1.14,
                secondary_simplify: 0.92,
                stroke_gap_bias: 0.02,
            },
            structure: StructureRules {
                aspect_ratio: 0.96,
                lr_balance: 0.12,
                tb_stagger_x: 0.02,
                spacing_evenness: 0.86,
                vertical_parallelism: 0.78,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.04,
                char_scale_variance: 0.07,
                grouping_enabled: false,
                dip_interval_chars: 4,
            },
            default_material: MaterialRig {
                brush_name: "maobi-jianhao".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "youyan".into(),
                water_load: 0.50,
                tip_ink: 0.90,
                belly_ink: 0.64,
            },
            style_brief: vec![
                "取法：宗法二王，秀润圆劲、温雅流美，楷中带行意".into(),
                "笔法：露锋轻入、圆转流畅、牵丝映带若隐若现".into(),
                "结字：宽绰平正略扁方，横向舒展，点画顾盼呼应".into(),
            ],
        },
        "mi_fu" | "mifu" | "mi" | "米芾" | "米体" => MasterStyleDNA {
            id: "mi_fu".into(),
            display_name: "米芾（行书·蜀素帖）".into(),
            script: "xingshu".into(),
            temperament: Temperament {
                bei_tie_bias: -0.52,
                center_of_gravity_y: 0.45,
                axis_slant_deg: 5.4,
                palace_tension: -0.25,
                vibe: "八面出锋、痛快淋漓、跌宕跳荡".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "chufeng".into(),
                default_edge: "cefeng".into(),
                corner_style: "square_chisel".into(),
                press_lift_amp: 0.92,
                tempo_scale: 1.38,
                pause_emphasis: 0.82,
                ligature_tendency: 0.74,
                dry_contrast: 0.42,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.52,
                    na_wave_exaggeration: 0.58,
                    gou_kick_angle_deg: -115.0,
                    gou_size_ratio: 1.18,
                    pie_curvature: 0.34,
                    dian_shape: "sharp_triangular".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 7.4,
                heng_weight: 0.84,
                shu_weight: 1.16,
                shu_bow_curvature: -0.14,
                primary_stretch: 1.24,
                secondary_simplify: 0.86,
                stroke_gap_bias: -0.04,
            },
            structure: StructureRules {
                aspect_ratio: 1.08,
                lr_balance: 0.26,
                tb_stagger_x: 0.14,
                spacing_evenness: 0.62,
                vertical_parallelism: 0.54,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.15,
                char_scale_variance: 0.18,
                grouping_enabled: true,
                dip_interval_chars: 5,
            },
            default_material: MaterialRig {
                brush_name: "maobi-langhao".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "youyan".into(),
                water_load: 0.54,
                tip_ink: 0.92,
                belly_ink: 0.60,
            },
            style_brief: vec![
                "取法：刷字痛快、八面出锋，沉着与飞动并存".into(),
                "笔法：侧锋切入、提按剧烈、行笔迅疾、牵丝映带果断".into(),
                "结字：欹侧险绝（+5.4°）、左收右放、上下错落跳荡".into(),
            ],
        },
        "su_shi" | "sushi" | "su" | "苏轼" | "苏体" => MasterStyleDNA {
            id: "su_shi".into(),
            display_name: "苏轼（行书·寒食帖）".into(),
            script: "xingshu".into(),
            temperament: Temperament {
                bei_tie_bias: -0.38,
                center_of_gravity_y: 0.56,
                axis_slant_deg: 5.2,
                palace_tension: 0.48,
                vibe: "扁欹腴拙、横轻竖重、左低右高、石压蛤蟆".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "cefeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.92,
                tempo_scale: 1.04,
                pause_emphasis: 1.18,
                ligature_tendency: 0.60,
                dry_contrast: 0.36,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.12,
                    na_wave_exaggeration: 0.72,
                    gou_kick_angle_deg: -118.0,
                    gou_size_ratio: 0.58,
                    pie_curvature: 0.28,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 6.8,
                heng_weight: 0.74,
                shu_weight: 1.24,
                shu_bow_curvature: 0.26,
                primary_stretch: 1.18,
                secondary_simplify: 0.88,
                stroke_gap_bias: 0.05,
            },
            structure: StructureRules {
                aspect_ratio: 0.82,
                lr_balance: 0.18,
                tb_stagger_x: 0.09,
                spacing_evenness: 0.68,
                vertical_parallelism: 0.58,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.18,
                char_scale_variance: 0.22,
                grouping_enabled: true,
                dip_interval_chars: 5,
            },
            default_material: MaterialRig {
                brush_name: "maobi-yanghao-wash".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "songyan".into(),
                water_load: 0.60,
                tip_ink: 0.92,
                belly_ink: 0.72,
            },
            style_brief: vec![
                "取法：尚意书风、石压蛤蟆式扁宽丰腴，沉厚苍茫".into(),
                "笔法：卧笔侧锋厚按、墨色丰润、偶露枯笔苍劲".into(),
                "结字：左低右高扛肩（+6.2°）、重心沉稳、大小疏密跌宕".into(),
            ],
        },
        "huang_tingjian" | "huang" | "shangu" | "黄庭坚" | "山谷" => MasterStyleDNA {
            id: "huang_tingjian".into(),
            display_name: "黄庭坚（行书·松风阁）".into(),
            script: "xingshu".into(),
            temperament: Temperament {
                bei_tie_bias: -0.30,
                center_of_gravity_y: 0.48,
                axis_slant_deg: 4.2,
                palace_tension: -0.74,
                vibe: "长枪大戟、中宫紧结、荡漾奇崛".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.86,
                tempo_scale: 0.96,
                pause_emphasis: 1.28,
                ligature_tendency: 0.64,
                dry_contrast: 0.36,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.38,
                    na_wave_exaggeration: 0.92,
                    gou_kick_angle_deg: -118.0,
                    gou_size_ratio: 1.22,
                    pie_curvature: 0.42,
                    dian_shape: "droplet_taper".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 6.8,
                heng_weight: 0.82,
                shu_weight: 1.08,
                shu_bow_curvature: -0.10,
                primary_stretch: 1.38,
                secondary_simplify: 0.82,
                stroke_gap_bias: -0.06,
            },
            structure: StructureRules {
                aspect_ratio: 1.10,
                lr_balance: 0.22,
                tb_stagger_x: 0.12,
                spacing_evenness: 0.64,
                vertical_parallelism: 0.56,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.14,
                char_scale_variance: 0.16,
                grouping_enabled: true,
                dip_interval_chars: 3,
            },
            default_material: MaterialRig {
                brush_name: "maobi-langhao".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "songyan".into(),
                water_load: 0.52,
                tip_ink: 0.94,
                belly_ink: 0.66,
            },
            style_brief: vec![
                "取法：中宫极紧、四面辐射，长横撇捺如长枪大戟".into(),
                "笔法：藏锋颤笔行进、提按起伏一波三折、擒纵有度".into(),
                "结字：欹侧险绝、主笔极度伸展（1.38x）、副笔收束紧凑".into(),
            ],
        },
        "chu_suiliang" | "chu" | "chuti" | "褚遂良" | "褚体" => MasterStyleDNA {
            id: "chu_suiliang".into(),
            display_name: "褚遂良（褚楷·雁塔圣教序）".into(),
            script: "kaishu".into(),
            temperament: Temperament {
                bei_tie_bias: -0.22,
                center_of_gravity_y: 0.46,
                axis_slant_deg: 1.6,
                palace_tension: -0.42,
                vibe: "婀娜刚健、瘦劲婉转、空灵舒朗".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "lufeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.82,
                tempo_scale: 0.98,
                pause_emphasis: 1.16,
                ligature_tendency: 0.26,
                dry_contrast: 0.14,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.42,
                    na_wave_exaggeration: 0.72,
                    gou_kick_angle_deg: -136.0,
                    gou_size_ratio: 1.02,
                    pie_curvature: 0.36,
                    dian_shape: "droplet_taper".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 4.4,
                heng_weight: 0.72,
                shu_weight: 0.96,
                shu_bow_curvature: 0.16,
                primary_stretch: 1.20,
                secondary_simplify: 0.88,
                stroke_gap_bias: 0.05,
            },
            structure: StructureRules {
                aspect_ratio: 1.06,
                lr_balance: 0.14,
                tb_stagger_x: 0.02,
                spacing_evenness: 0.88,
                vertical_parallelism: 0.80,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.03,
                char_scale_variance: 0.06,
                grouping_enabled: false,
                dip_interval_chars: 2,
            },
            default_material: MaterialRig {
                brush_name: "maobi-jianhao".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "youyan".into(),
                water_load: 0.48,
                tip_ink: 0.94,
                belly_ink: 0.64,
            },
            style_brief: vec![
                "取法：外柔内刚、如瑶台青琐，空灵疏朗而骨气清劲".into(),
                "笔法：露锋轻入、中段提细、转折提笔暗过、捺脚波磔舒展".into(),
                "结字：横细微拱、字内留白清雅、长撇弧度婀娜".into(),
            ],
        },
        "deng_shiru" | "deng" | "wanbai" | "邓石如" | "完白山人" => MasterStyleDNA {
            id: "deng_shiru".into(),
            display_name: "邓石如（小篆·白氏草堂记）".into(),
            script: "zhuanshu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.62,
                center_of_gravity_y: 0.42,
                axis_slant_deg: 0.0,
                palace_tension: 0.12,
                vibe: "以隶入篆、圆劲浑厚、疏密对比强烈".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.34,
                tempo_scale: 0.70,
                pause_emphasis: 1.38,
                ligature_tendency: 0.0,
                dry_contrast: 0.12,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.08,
                    na_wave_exaggeration: 0.0,
                    gou_kick_angle_deg: -90.0,
                    gou_size_ratio: 0.0,
                    pie_curvature: 0.10,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 0.0,
                heng_weight: 1.06,
                shu_weight: 1.08,
                shu_bow_curvature: 0.06,
                primary_stretch: 1.06,
                secondary_simplify: 0.98,
                stroke_gap_bias: 0.04,
            },
            structure: StructureRules {
                aspect_ratio: 1.32,
                lr_balance: 0.0,
                tb_stagger_x: 0.0,
                spacing_evenness: 0.94,
                vertical_parallelism: 0.95,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.01,
                char_scale_variance: 0.03,
                grouping_enabled: false,
                dip_interval_chars: 2,
            },
            default_material: MaterialRig {
                brush_name: "maobi-yanghao-wash".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "songyan".into(),
                water_load: 0.50,
                tip_ink: 0.95,
                belly_ink: 0.74,
            },
            style_brief: vec![
                "取法：书从印入、以隶笔写小篆，打破铁线刻板而显笔墨血肉".into(),
                "笔法：逆锋起笔微方、中锋浑厚圆转、行笔沉着迟涩".into(),
                "结字：修长挺拔（1.32x）、上密下疏、计白当黑".into(),
            ],
        },
        "cao_quan" | "caoquan" | "曹全碑" | "曹全" => MasterStyleDNA {
            id: "cao_quan".into(),
            display_name: "《曹全碑》（汉隶秀逸派）".into(),
            script: "lishu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.42,
                center_of_gravity_y: 0.50,
                axis_slant_deg: 0.0,
                palace_tension: 0.52,
                vibe: "秀逸飘洒、圆润舒展、波磔飞扬".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "yanwei".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.80,
                tempo_scale: 0.84,
                pause_emphasis: 1.24,
                ligature_tendency: 0.04,
                dry_contrast: 0.14,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.48,
                    na_wave_exaggeration: 1.45,
                    gou_kick_angle_deg: -102.0,
                    gou_size_ratio: 0.35,
                    pie_curvature: 0.38,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: -1.4,
                heng_weight: 0.96,
                shu_weight: 0.84,
                shu_bow_curvature: 0.12,
                primary_stretch: 1.34,
                secondary_simplify: 0.90,
                stroke_gap_bias: 0.08,
            },
            structure: StructureRules {
                aspect_ratio: 0.64,
                lr_balance: 0.06,
                tb_stagger_x: 0.0,
                spacing_evenness: 0.92,
                vertical_parallelism: 0.86,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.02,
                char_scale_variance: 0.05,
                grouping_enabled: false,
                dip_interval_chars: 2,
            },
            default_material: MaterialRig {
                brush_name: "maobi-yanghao-wash".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "songyan".into(),
                water_load: 0.52,
                tip_ink: 0.94,
                belly_ink: 0.72,
            },
            style_brief: vec![
                "取法：汉隶秀美巅峰，字形扁方舒展（0.74x）、外拓开张".into(),
                "笔法：圆笔为主、蚕头圆润、雁尾波磔长扬飞动（1.25x）".into(),
                "结字：横平竖直、燕不双飞、左右舒展飘逸".into(),
            ],
        },
        "qi_baishi" | "qibaishi" | "齐白石" => MasterStyleDNA {
            id: "qi_baishi".into(),
            display_name: "齐白石（金石大行书·画款）".into(),
            script: "xingshu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.72,
                center_of_gravity_y: 0.48,
                axis_slant_deg: 2.2,
                palace_tension: 0.34,
                vibe: "老辣纵横、金石篆隶入行、大刀阔斧".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "square_chisel".into(),
                press_lift_amp: 1.08,
                tempo_scale: 0.90,
                pause_emphasis: 1.48,
                ligature_tendency: 0.42,
                dry_contrast: 0.44,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.62,
                    na_wave_exaggeration: 0.84,
                    gou_kick_angle_deg: -130.0,
                    gou_size_ratio: 0.96,
                    pie_curvature: 0.20,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 5.8,
                heng_weight: 1.18,
                shu_weight: 1.26,
                shu_bow_curvature: 0.08,
                primary_stretch: 1.28,
                secondary_simplify: 0.88,
                stroke_gap_bias: 0.04,
            },
            structure: StructureRules {
                aspect_ratio: 1.12,
                lr_balance: 0.10,
                tb_stagger_x: 0.05,
                spacing_evenness: 0.74,
                vertical_parallelism: 0.72,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.15,
                char_scale_variance: 0.20,
                grouping_enabled: true,
                dip_interval_chars: 3,
            },
            default_material: MaterialRig {
                brush_name: "maobi-jianhao".into(),
                paper_kind: "xuan_raw".into(),
                ink_glue: "songyan".into(),
                water_load: 0.58,
                tip_ink: 0.98,
                belly_ink: 0.84,
            },
            style_brief: vec![
                "取法：以金石篆刻与魏碑笔意入行书，大开大合、老辣朴拙".into(),
                "笔法：重按涩行、方折斩钉截铁、枯润对比鲜明".into(),
                "适用：大写意花鸟/山水画题款与豪放长题".into(),
            ],
        },
        "bada_shanren" | "badashanren" | "bada" | "八大山人" | "朱耷" => MasterStyleDNA {
            id: "bada_shanren".into(),
            display_name: "八大山人（冷逸小行书·画款）".into(),
            script: "xingshu".into(),
            temperament: Temperament {
                bei_tie_bias: -0.25,
                center_of_gravity_y: 0.50,
                axis_slant_deg: 0.8,
                palace_tension: 0.42,
                vibe: "冷逸空灵、圆浑简淡、中锋秃笔".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.52,
                tempo_scale: 0.88,
                pause_emphasis: 1.18,
                ligature_tendency: 0.36,
                dry_contrast: 0.24,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.18,
                    na_wave_exaggeration: 0.35,
                    gou_kick_angle_deg: -125.0,
                    gou_size_ratio: 0.72,
                    pie_curvature: 0.28,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 2.0,
                heng_weight: 0.88,
                shu_weight: 0.94,
                shu_bow_curvature: 0.14,
                primary_stretch: 1.08,
                secondary_simplify: 0.86,
                stroke_gap_bias: 0.10,
            },
            structure: StructureRules {
                aspect_ratio: 1.02,
                lr_balance: 0.04,
                tb_stagger_x: 0.03,
                spacing_evenness: 0.82,
                vertical_parallelism: 0.78,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.10,
                char_scale_variance: 0.15,
                grouping_enabled: true,
                dip_interval_chars: 3,
            },
            default_material: MaterialRig {
                brush_name: "maobi-yanghao-wash".into(),
                paper_kind: "xuan_raw".into(),
                ink_glue: "songyan".into(),
                water_load: 0.54,
                tip_ink: 0.92,
                belly_ink: 0.74,
            },
            style_brief: vec![
                "取法：脱胎晋唐小行书而化为秃笔圆浑，疏朗空灵、不激不厉".into(),
                "笔法：纯中锋圆转、藏头护尾、少圭角而多篆意".into(),
                "适用：水墨写意鱼鸟、荒寒山水画穷款与禅意题跋".into(),
            ],
        },
        "wu_changshuo" | "wuchangshuo" | "吴昌硕" => MasterStyleDNA {
            id: "wu_changshuo".into(),
            display_name: "吴昌硕（石鼓篆行·画款）".into(),
            script: "xingshu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.82,
                center_of_gravity_y: 0.44,
                axis_slant_deg: 3.4,
                palace_tension: 0.26,
                vibe: "苍茫雄浑、左低右高、石鼓金石气".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "round".into(),
                press_lift_amp: 0.86,
                tempo_scale: 0.82,
                pause_emphasis: 1.38,
                ligature_tendency: 0.34,
                dry_contrast: 0.42,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.40,
                    na_wave_exaggeration: 0.65,
                    gou_kick_angle_deg: -132.0,
                    gou_size_ratio: 0.82,
                    pie_curvature: 0.22,
                    dian_shape: "round_thick".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 7.2,
                heng_weight: 1.12,
                shu_weight: 1.16,
                shu_bow_curvature: 0.12,
                primary_stretch: 1.20,
                secondary_simplify: 0.90,
                stroke_gap_bias: 0.03,
            },
            structure: StructureRules {
                aspect_ratio: 1.24,
                lr_balance: 0.08,
                tb_stagger_x: 0.04,
                spacing_evenness: 0.80,
                vertical_parallelism: 0.82,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.09,
                char_scale_variance: 0.12,
                grouping_enabled: false,
                dip_interval_chars: 3,
            },
            default_material: MaterialRig {
                brush_name: "maobi-yanghao-wash".into(),
                paper_kind: "xuan_raw".into(),
                ink_glue: "songyan".into(),
                water_load: 0.58,
                tip_ink: 0.96,
                belly_ink: 0.80,
            },
            style_brief: vec![
                "取法：以《石鼓文》篆籀笔法融于行书，修长挺拔（1.24x）、左低右高（+7.2°）".into(),
                "笔法：逆入平出、长锋羊毫涩行苍厚、枯笔飞白具金石味".into(),
                "适用：海派金石写意花卉（梅兰竹菊/藤萝牡丹）题跋".into(),
            ],
        },
        _ => MasterStyleDNA {
            id: "kaishu".into(),
            display_name: "标准楷书".into(),
            script: "kaishu".into(),
            temperament: Temperament {
                bei_tie_bias: 0.20,
                center_of_gravity_y: 0.48,
                axis_slant_deg: 1.0,
                palace_tension: 0.0,
                vibe: "平正端庄、法度严谨".into(),
            },
            brushwork: BrushworkHabits {
                default_entry: "cangfeng".into(),
                default_exit: "huifeng".into(),
                default_edge: "zhongfeng".into(),
                corner_style: "square_chisel".into(),
                press_lift_amp: 0.65,
                tempo_scale: 0.90,
                pause_emphasis: 1.25,
                ligature_tendency: 0.05,
                dry_contrast: 0.16,
                signature_moves: SignatureMoves {
                    heng_entry_hook: 0.40,
                    na_wave_exaggeration: 0.50,
                    gou_kick_angle_deg: -135.0,
                    gou_size_ratio: 1.0,
                    pie_curvature: 0.15,
                    dian_shape: "droplet".into(),
                },
            },
            stroke_metrics: StrokeMetrics {
                heng_tilt_deg: 3.8,
                heng_weight: 0.90,
                shu_weight: 1.05,
                shu_bow_curvature: 0.0,
                primary_stretch: 1.12,
                secondary_simplify: 0.92,
                stroke_gap_bias: 0.0,
            },
            structure: StructureRules {
                aspect_ratio: 1.04,
                lr_balance: 0.08,
                tb_stagger_x: 0.0,
                spacing_evenness: 0.90,
                vertical_parallelism: 0.88,
            },
            composition: CompositionHabits {
                col_sway_amp: 0.02,
                char_scale_variance: 0.04,
                grouping_enabled: false,
                dip_interval_chars: 4,
            },
            default_material: MaterialRig {
                brush_name: "maobi-jianhao".into(),
                paper_kind: "xuan_semi".into(),
                ink_glue: "youyan".into(),
                water_load: 0.46,
                tip_ink: 0.92,
                belly_ink: 0.68,
            },
            style_brief: vec![
                "取法：平正端稳、重心居中，适合作为临摹与风格变换基准".into(),
                "笔法：藏锋起笔、中锋行笔、顿笔折角、回锋收笔".into(),
                "结字：横画微右上扛肩（+3.8°），主笔适度伸展".into(),
            ],
        },
    }
}

/// 列出全部内置名家与五体基线 DNA 画像。
pub fn list_master_style_dnas() -> Vec<MasterStyleDNA> {
    [
        ("kaishu", Some("yanti")),
        ("kaishu", Some("outi")),
        ("kaishu", Some("liuti")),
        ("kaishu", Some("zhaoti")),
        ("kaishu", Some("chu_suiliang")),
        ("kaishu", Some("shoujin")),
        ("xingshu", Some("erwang")),
        ("xingshu", Some("mi_fu")),
        ("xingshu", Some("su_shi")),
        ("xingshu", Some("huang_tingjian")),
        ("xingshu", Some("wangduo")),
        ("caoshu", Some("kuangcao")),
        ("lishu", Some("cao_quan")),
        ("lishu", Some("zheng_banqiao")),
        ("zhuanshu", Some("deng_shiru")),
        ("xingshu", Some("qi_baishi")),
        ("xingshu", Some("bada_shanren")),
        ("xingshu", Some("wu_changshuo")),
        ("kaishu", None),
        ("lishu", None),
        ("zhuanshu", None),
    ]
    .into_iter()
    .map(|(s, m)| resolve_master_style_dna(s, m))
    .collect()
}

/// 笔画语义类型（自动从骨架折线几何识别）。
/// 将外部（mogu 短码 / 历史别名）书体名归一化为 yanshi 内部使用的全名。
pub fn normalize_script_name(script: &str) -> String {
    match script.trim().to_ascii_lowercase().as_str() {
        "kai" | "kaishu" | "" => "kaishu".to_string(),
        "xing" | "xingshu" | "running" => "xingshu".to_string(),
        "cao" | "caoshu" | "cursive" => "caoshu".to_string(),
        "li" | "lishu" | "clerical" => "lishu".to_string(),
        "zhuan" | "zhuanshu" | "seal" => "zhuanshu".to_string(),
        other => other.to_string(),
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrokeKind {
    Heng,
    Shu,
    Pie,
    Na,
    Dian,
    Ti,
    Zhe,
    Gou,
    Wan,
}

impl StrokeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Heng => "heng",
            Self::Shu => "shu",
            Self::Pie => "pie",
            Self::Na => "na",
            Self::Dian => "dian",
            Self::Ti => "ti",
            Self::Zhe => "zhe",
            Self::Gou => "gou",
            Self::Wan => "wan",
        }
    }
}

/// 自动识别单条归一化骨架折线的笔画语义。
pub fn classify_stroke(pts: &[[f32; 2]]) -> StrokeKind {
    if pts.len() < 2 {
        return StrokeKind::Dian;
    }
    let mut total_len = 0.0f32;
    let mut sharp_turns = 0usize;
    let mut last_turn_deg = 0.0f32;
    let mut max_turn_deg = 0.0f32;
    for i in 1..pts.len() {
        let dx = pts[i][0] - pts[i - 1][0];
        let dy = pts[i][1] - pts[i - 1][1];
        total_len += (dx * dx + dy * dy).sqrt();
    }
    for i in 1..pts.len().saturating_sub(1) {
        let ax = pts[i][0] - pts[i - 1][0];
        let ay = pts[i][1] - pts[i - 1][1];
        let bx = pts[i + 1][0] - pts[i][0];
        let by = pts[i + 1][1] - pts[i][1];
        let la = (ax * ax + ay * ay).sqrt();
        let lb = (bx * bx + by * by).sqrt();
        if la > 0.015 && lb > 0.015 {
            let dot = ((ax * bx + ay * by) / (la * lb)).clamp(-1.0, 1.0);
            let deg = dot.acos().to_degrees();
            if deg > max_turn_deg {
                max_turn_deg = deg;
            }
            if deg > 48.0 {
                sharp_turns += 1;
                last_turn_deg = deg;
            }
        }
    }

    let first = pts[0];
    let last = pts[pts.len() - 1];
    let dx = last[0] - first[0];
    let dy = last[1] - first[1];
    let chord = (dx * dx + dy * dy).sqrt();

    if total_len < 0.16 {
        return if dy < -0.02 && dx > 0.04 {
            StrokeKind::Ti
        } else {
            StrokeKind::Dian
        };
    }

    // 检查末尾短钩（如竖钩/横折钩）
    if pts.len() >= 3 {
        let tail_dx = pts[pts.len() - 1][0] - pts[pts.len() - 2][0];
        let tail_dy = pts[pts.len() - 1][1] - pts[pts.len() - 2][1];
        let tail_len = (tail_dx * tail_dx + tail_dy * tail_dy).sqrt();
        if last_turn_deg > 75.0 && tail_len < total_len * 0.34 && tail_dy <= 0.04 {
            if sharp_turns >= 2 {
                return StrokeKind::Zhe;
            }
            return StrokeKind::Gou;
        }
    }

    if sharp_turns >= 1 && max_turn_deg > 58.0 {
        return if chord < total_len * 0.72 && dy > 0.15 {
            StrokeKind::Wan
        } else {
            StrokeKind::Zhe
        };
    }
    // V12.6 圆弧转角「横折」识别（如 口/日/月/和/同 的圆角横折：寻找右上外凸折肩点，首肢向右、次肢向下、两肢夹角 > 55°），抗起收笔微挑干扰，杜绝误判为捺画触发隶书燕尾
    if pts.len() >= 3 && chord > 1e-4 && total_len > chord * 1.12 {
        let mut best_k = 0usize;
        let mut best_bulge = 0.0f32;
        for (k, p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
            // Y-down 坐标系中，叉积 (dx*(py-y0) - dy*(px-x0)) < 0 表示位于弦的右上方（横折外肩）
            let cross = dx * (p[1] - first[1]) - dy * (p[0] - first[0]);
            if cross < 0.0 {
                let bulge = (-cross) / chord;
                if bulge > best_bulge {
                    best_bulge = bulge;
                    best_k = k;
                }
            }
        }
        if best_k > 0 && best_bulge > 0.035 {
            let l1x = pts[best_k][0] - first[0];
            let l1y = pts[best_k][1] - first[1];
            let l2x = last[0] - pts[best_k][0];
            let l2y = last[1] - pts[best_k][1];
            let len1 = (l1x * l1x + l1y * l1y).sqrt();
            let len2 = (l2x * l2x + l2y * l2y).sqrt();
            let is_start_horiz = l1x > 0.045 && l1y.abs() < l1x * 0.75;
            let is_end_vert = l2y > 0.045 && l2x.abs() < l2y * 0.85;
            if is_start_horiz && is_end_vert && len1 > 1e-4 && len2 > 1e-4 {
                let turn_deg = ((l1x * l2x + l1y * l2y) / (len1 * len2))
                    .clamp(-1.0, 1.0)
                    .acos()
                    .to_degrees();
                if turn_deg > 55.0 {
                    return StrokeKind::Zhe;
                }
            }
        }
    }

    let angle_deg = dy.atan2(dx).to_degrees(); // Y-down: 0=右, 90=下, 135=左下, 45=右下, -30=右上
    if (-38.0..=-8.0).contains(&angle_deg) && dx > 0.06 {
        StrokeKind::Ti
    } else if (-22.0..=22.0).contains(&angle_deg) && dx > 0.08 {
        StrokeKind::Heng
    } else if (68.0..=112.0).contains(&angle_deg) && dy > 0.08 {
        StrokeKind::Shu
    } else if (112.0..=168.0).contains(&angle_deg) {
        StrokeKind::Pie
    } else if (22.0..=68.0).contains(&angle_deg) {
        StrokeKind::Na
    } else if total_len < 0.24 {
        StrokeKind::Dian
    } else {
        StrokeKind::Wan
    }
}

/// 6-DoF 3D 毛笔运动轨迹采样点（可直接映射到 `brush_stroke` 渲染）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlannedStrokePoint {
    pub x: f32,
    pub y: f32,
    /// 提按高度：`0.0` 笔腹重按贴纸，`0.2..0.6` 常规行笔，`1.0` 提笔离纸空中移位
    pub z: f32,
    /// 下压力度 `0.0..=1.0`（空中移位时为 `0.0`）
    pub pressure: f32,
    /// 笔杆倾角 X（`-1.0..=1.0`）
    pub tilt_x: f32,
    /// 笔杆倾角 Y（`-1.0..=1.0`）
    pub tilt_y: f32,
    /// 笔杆自转/转锋角（度）
    pub roll_deg: f32,
    /// 瞬时行笔速度（px/s）
    pub speed_px_s: f32,
    /// 该点顿笔/驻锋停顿时间（ms）
    pub dwell_ms: f32,
    /// 从整篇起笔算起的累计物理时间戳（ms）
    pub time_ms: f32,
    /// V7.5.1 可选单点笔宽倍率（合笔过渡段强制 <= 0.22x，常规笔画为 None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_scale: Option<f32>,
    /// 可选单点左侧非对称半宽（像素，供逆向拟合侧锋贴边与 1:1 回放）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_left: Option<f32>,
    /// 可选单点右侧非对称半宽（像素，供逆向拟合侧锋贴边与 1:1 回放）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_right: Option<f32>,
    /// 可选单点扁锋刀口绝对切角（度，如唐楷/魏碑 45° 切锋入纸）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nib_angle_deg: Option<f32>,
    /// 可选单点笔肚扁平度短/长轴比（0.25..=1.0，1.0 为圆锋，0.35..0.65 为侧锋/切锋刀口）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nib_ar: Option<f32>,
    /// 可选单点相对行笔切线的侧倾/捻管偏角（度）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tilt_angle_deg: Option<f32>,
}

/// 单条规划笔画（含语义、笔法、3D 轨迹与可选空中移位）。
/// 笔画间四态连接关系（楷/隶/篆独立、行楷笔断意连、行草实笔牵丝、空中映带）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStyle {
    /// 笔笔独立，起收分明（楷/隶/篆）。
    #[default]
    Independent,
    /// 笔断意连，顺势呼应（行楷/二王行书）。
    Flowing,
    /// 实笔牵丝游丝相连（行草/狂草/王铎）。
    SilkThread,
    /// 提笔凌空映带过渡（含显式空中轨迹）。
    Airborne,
}

/// 正交核心笔法动作原语（顿/提/折/转/挫）。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushAction {
    /// 顿：起笔/转折/收笔按笔蓄势。
    PressPause,
    /// 提：轻提过细或牵丝过渡。
    Lift,
    /// 折：方折切转。
    SharpTurn,
    /// 转：圆转使转。
    RoundTurn,
    /// 挫：顿后微挫调锋。
    Twist,
}

fn resolve_connection_style(
    script: &str,
    ligature_tendency: f32,
    has_silk_bridge: bool,
    qiansi_from_prev: bool,
) -> ConnectionStyle {
    if has_silk_bridge {
        ConnectionStyle::SilkThread
    } else if qiansi_from_prev
        || (matches!(script, "xingshu" | "caoshu") && ligature_tendency >= 0.35)
    {
        ConnectionStyle::Flowing
    } else {
        ConnectionStyle::Independent
    }
}

fn infer_stroke_brush_actions(
    kind: StrokeKind,
    entry_style: &str,
    exit_style: &str,
    corner_style: &str,
    connection: ConnectionStyle,
) -> Vec<BrushAction> {
    let mut actions = Vec::with_capacity(4);
    if connection == ConnectionStyle::SilkThread {
        actions.push(BrushAction::Lift);
    } else if matches!(entry_style, "cangfeng" | "dunbi" | "cantou" | "fangbi") {
        actions.push(BrushAction::PressPause);
    }
    match kind {
        StrokeKind::Zhe | StrokeKind::Gou => {
            if corner_style == "yuanzhuan" {
                actions.push(BrushAction::RoundTurn);
            } else {
                actions.push(BrushAction::SharpTurn);
                if corner_style == "fangzhe" {
                    actions.push(BrushAction::Twist);
                }
            }
        }
        StrokeKind::Pie | StrokeKind::Ti => {
            actions.push(BrushAction::Lift);
        }
        StrokeKind::Na => {
            actions.push(BrushAction::PressPause);
            actions.push(BrushAction::Lift);
        }
        _ => {}
    }
    if matches!(exit_style, "huifeng" | "dunshou")
        && actions.last() != Some(&BrushAction::PressPause)
    {
        actions.push(BrushAction::PressPause);
    } else if matches!(exit_style, "chufeng" | "yanwei")
        && actions.last() != Some(&BrushAction::Lift)
    {
        actions.push(BrushAction::Lift);
    }
    actions
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlannedStroke {
    pub stroke_index: usize,
    pub kind: StrokeKind,
    pub is_primary: bool,
    /// 所属 IDS 部首槽位（0=左/上/外框，1=右/下/内芯，2=第三部首，255=未标注）
    #[serde(default)]
    pub component_slot: u8,
    pub entry_style: String,
    pub exit_style: String,
    pub edge_mode: String,
    pub corner_style: String,
    pub brush_size_px: f32,
    pub qiansi_from_prev: bool,
    pub duration_ms: f32,
    pub recommended_pressure_curve: String,
    pub recommended_speed_curve: String,
    pub points: Vec<PlannedStrokePoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub airborne_to_next: Vec<PlannedStrokePoint>,
    /// V7.3 字内连笔牵丝游丝轨迹（高连带倾向书体在相邻笔画间生成轻提细游丝）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qiansi_bridge_from_prev: Vec<PlannedStrokePoint>,
    /// 四态笔画连接关系（independent / flowing / silk_thread / airborne）。
    #[serde(default)]
    pub connection_style: ConnectionStyle,
    /// 关键笔法动作序列（顿/提/折/转/挫）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_actions: Vec<BrushAction>,
}

/// 单字规划结果。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlannedHanziChar {
    pub char: String,
    pub char_index: usize,
    pub col: usize,
    pub row: usize,
    /// `[x, y, w, h]`（画布像素坐标）
    pub box_rect: [f32; 4],
    pub dip_before: bool,
    pub zhuang_ku_phase: String,
    /// IDS 结字结构类型（如 left_right / top_bottom / surround_full）
    #[serde(default)]
    pub structure_kind: StructureKind,
    /// 拓扑来源（canonical / cursive_allograph / cursive_fused / seal_allograph / seal_reconstructed）
    #[serde(default)]
    pub topology_source: String,
    pub stroke_count: usize,
    pub strokes: Vec<PlannedStroke>,
    /// V7.2 是否与上一字存在跨字行气牵丝映带
    #[serde(default)]
    pub qiansi_from_prev_char: bool,
    /// V7.2 跨字牵丝轨迹（从上一字末笔收锋轻提游丝连接至本字第一笔起笔）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inter_char_qiansi: Vec<PlannedStrokePoint>,
}

/// 从高置信度碑帖拟合单字中收割的子字偏旁/部件原型（用于未见新字跨字迁移真迹笔势与局部结字）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HarvestedRadicalPrototype {
    /// 来源汉字（如 `'河'`、`'明'`）
    pub source_char: char,
    /// 部件在原字中的 IDS 槽位（0=左/上/外, 1=右/下/内, 2=中/第三部）
    pub component_slot: u8,
    /// 原字的间架结构分类（用于优先匹配同构汉字）
    pub structure_kind: StructureKind,
    /// 该部件内按笔顺排列的笔画类型签名
    pub stroke_kinds: Vec<StrokeKind>,
    /// 归一化到该部件局部包围盒 `[0, 1] x [0, 1]` 的中心线折线
    pub strokes_norm: Vec<Vec<[f32; 2]>>,
    /// 该部件各笔画的起笔风格
    #[serde(default)]
    pub entry_styles: Vec<String>,
    /// 该部件各笔画的收笔风格
    #[serde(default)]
    pub exit_styles: Vec<String>,
    /// 该部件横画的平均扛肩倾角（度，正值为右上扬）
    #[serde(default)]
    pub mean_heng_tilt_deg: f32,
    /// 该部件各笔画相对于原字中位笔宽的粗细比例（用于迁移真迹轻重笔韵）
    #[serde(default)]
    pub stroke_width_ratios: Vec<f32>,
    /// 该部件局部包围盒的高宽比（`rh / rw`，用于同族模糊匹配防错配）
    #[serde(default)]
    pub aspect_ratio: f32,
    /// 该部件在原字中的水平宽度占比
    #[serde(default)]
    pub width_ratio: f32,
    /// 来源单字拟合的 Soft IoU（用于多候选择优）
    #[serde(default)]
    pub source_iou: f32,
}

/// 书法 3D 骨架规划请求。
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct PlanCalligraphyStrokesRequest {
    pub text: String,
    /// 书体：`kaishu` | `xingshu` | `caoshu` | `lishu` | `zhuanshu`
    #[serde(default = "default_script")]
    pub script: String,
    /// 可选名家：`yanti` | `outi` | `erwang` | `shoujin` | `wangduo` | `kuangcao` | `zheng_banqiao`
    #[serde(default)]
    pub master: Option<String>,
    /// 临摹模式：`slow_form`（慢临抓形）| `fast_momentum`（快临抓势）
    #[serde(default)]
    pub practice_mode: Option<String>,
    /// 独立材料覆写（仅改笔墨纸工具，不改名家个人习惯 DNA）
    #[serde(default)]
    pub material_override: Option<MaterialRigOverride>,
    #[serde(default = "default_canvas_w")]
    pub canvas_w: f32,
    #[serde(default = "default_canvas_h")]
    pub canvas_h: f32,
    /// 排版方向：`vertical_rtl`（默认传统竖排自右向左）| `horizontal_ltr`（横排）| `single_char`（单字居中）
    #[serde(default)]
    pub layout_mode: Option<String>,
    /// 传统形制：`scroll` | `doufang` | `hengpi` | `fan` | `album`
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub char_size_px: Option<f32>,
    #[serde(default)]
    pub origin_x: Option<f32>,
    #[serde(default)]
    pub origin_y: Option<f32>,
    #[serde(default)]
    pub include_airborne: bool,
    #[serde(default)]
    pub sample_step_px: Option<f32>,
    #[serde(default = "default_seed")]
    pub seed: u64,
    /// V7.2 可选落款文字（在最左侧生成 0.58x 缩小落款列并规划印章落位）
    #[serde(default)]
    pub colophon_text: Option<String>,
    /// V7.4 可选落款书体（缺省时：正文为篆书/隶书则自动以行书小字落款，否则沿用正文书体）
    #[serde(default)]
    pub colophon_script: Option<String>,
    /// V7.2 是否启用行草跨字行气牵丝（None 时随名家 DNA 自动决定）
    #[serde(default)]
    pub enable_inter_char_qiansi: Option<bool>,
    /// V7.2 多名家风格加权混合（如 `[("erwang", 0.7), ("yanti", 0.3)]`）
    #[serde(default)]
    pub blend_masters: Option<Vec<(String, f32)>>,
    /// V7.2 直接传入自定义/反向抽取的 MasterStyleDNA 覆写
    #[serde(default)]
    pub dna_override: Option<MasterStyleDNA>,
    /// V7.5 P1-1：vertical_rtl 列间距（px，可选；未设时按字号自适应）
    #[serde(default)]
    pub column_spacing_px: Option<f32>,
    /// V7.5 P1-1：vertical_rtl 行内字距（px，可选；未设时按字号自适应）
    #[serde(default)]
    pub row_spacing_px: Option<f32>,
    /// V7.5 P1-1：局部题款包围盒 `[x, y, w, h]`（在 vertical_rtl 中把整块题款自动落于画幅指定留白区）
    #[serde(default)]
    pub target_box: Option<[f32; 4]>,
    /// V7.5 P2-3：是否启用行草字内连笔牵丝（None 时随名家 DNA 自动决定）
    #[serde(default)]
    pub enable_intra_char_qiansi: Option<bool>,
    /// V7.5 P2-3：显式覆写每蘸墨写几字（None 时随书体自动节奏）
    #[serde(default)]
    pub dip_every_n_chars: Option<usize>,
    /// 繁简一致性锁：`auto`（默认，繁体字自动保正体不混简）| `traditional`（强制正体繁体）| `simplified`（统一简体）
    #[serde(default)]
    pub script_variant: Option<String>,
    /// 从碑帖拟合中收割的子字偏旁原型（未见新字命中同槽位与笔顺签名时自动迁移真迹部件形态与起收笔势）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harvested_radicals: Vec<HarvestedRadicalPrototype>,
    /// 真迹/推演混排规整旋钮（0.0..=1.0，可选；增大时轻度规整极端轴倾与重心波动以适配现代排版）
    #[serde(default)]
    pub taming: Option<f32>,
    /// 推演字有机律动旋钮（0.0..=1.0，可选；按字符确定性种子注入微错落重心与行气变化）
    #[serde(default)]
    pub rhythm: Option<f32>,
}

fn default_script() -> String {
    "kaishu".into()
}
fn default_canvas_w() -> f32 {
    1024.0
}
fn default_canvas_h() -> f32 {
    1024.0
}
fn default_seed() -> u64 {
    42
}

/// 整段汉字 3D 骨架与轨迹规划结果。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalligraphyStrokePlan {
    pub script: String,
    pub master: String,
    pub practice_mode: String,
    pub style_brief: Vec<String>,
    pub master_dna: MasterStyleDNA,
    pub material: MaterialRig,
    pub total_chars: usize,
    pub total_strokes: usize,
    pub total_duration_ms: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_chars: Vec<String>,
    pub characters: Vec<PlannedHanziChar>,
    /// V7.2 落款列单字 3D 骨架规划列表（未提供 colophon_text 时为空）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colophon_characters: Vec<PlannedHanziChar>,
    /// V7.2 自动避让正文与落款的传统印章推荐落位（引首/名章/字章/压角）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seal_slots: Vec<CalligraphySealSlot>,
    /// V7.3 传统句读朱点/墨点落位坐标列表 `[[x, y], ...]`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub punctuation_dots: Vec<[f32; 2]>,
    /// 排版自检告警（如 target_box 吃紧自动缩字或落款防碰撞自动避让）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layout_warnings: Vec<String>,
}

fn polyline_length(pts: &[[f32; 2]]) -> f32 {
    let mut len = 0.0f32;
    for i in 1..pts.len() {
        let dx = pts[i][0] - pts[i - 1][0];
        let dy = pts[i][1] - pts[i - 1][1];
        len += (dx * dx + dy * dy).sqrt();
    }
    len
}

fn resample_polyline_2d(pts: &[[f32; 2]], step: f32) -> Vec<[f32; 2]> {
    if pts.len() < 2 {
        return pts.to_vec();
    }
    let total = polyline_length(pts);
    if total < 1e-4 {
        return vec![pts[0], pts[pts.len() - 1]];
    }
    // V8.2: 支持归一化 [0,1] 坐标与像素坐标两套尺度的重采样（避免归一化折线被误截断为 3 段）
    let n_segs = ((total / step.max(0.01)).ceil() as usize).clamp(3, 64);
    let seg_len = total / n_segs as f32;
    let mut out = Vec::with_capacity(n_segs + 1);
    out.push(pts[0]);

    let mut cur_idx = 0usize;
    let mut accum = 0.0f32;
    for k in 1..n_segs {
        let target = k as f32 * seg_len;
        while cur_idx + 1 < pts.len() {
            let a = pts[cur_idx];
            let b = pts[cur_idx + 1];
            let dl = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            if accum + dl >= target || cur_idx + 2 == pts.len() {
                let t = if dl > 1e-5 {
                    ((target - accum) / dl).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
                break;
            }
            accum += dl;
            cur_idx += 1;
        }
    }
    out.push(pts[pts.len() - 1]);
    out
}

/// 折角平滑（小篆圆转 / 行草使转）。
fn chaikin_round(pts: &[[f32; 2]], iterations: usize) -> Vec<[f32; 2]> {
    let mut cur = pts.to_vec();
    for _ in 0..iterations {
        if cur.len() < 3 {
            break;
        }
        let mut next = Vec::with_capacity(cur.len() * 2);
        next.push(cur[0]);
        for i in 0..cur.len() - 1 {
            let a = cur[i];
            let b = cur[i + 1];
            next.push([a[0] * 0.75 + b[0] * 0.25, a[1] * 0.75 + b[1] * 0.25]);
            next.push([a[0] * 0.25 + b[0] * 0.75, a[1] * 0.25 + b[1] * 0.75]);
        }
        next.push(cur[cur.len() - 1]);
        cur = next;
    }
    cur
}

/// 按名家 DNA 与五体规律对单字所有归一化骨架做 2D 结字与点画形变。
fn component_bbox(strokes: &[Vec<[f32; 2]>], comp_slots: &[u8], slot: u8) -> Option<[f32; 4]> {
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    let mut any = false;
    for (si, st) in strokes.iter().enumerate() {
        if comp_slots.get(si).copied().unwrap_or(255) != slot {
            continue;
        }
        for p in st {
            x0 = x0.min(p[0]);
            y0 = y0.min(p[1]);
            x1 = x1.max(p[0]);
            y1 = y1.max(p[1]);
            any = true;
        }
    }
    if any {
        Some([x0, y0, x1, y1])
    } else {
        None
    }
}

/// 识别上部「人字头/禾字头盖捺」（如金/合/全/今/令/香/食/含/余）：
/// 处于字框上半部且下方托举其他部件，应以利落斜盖收束，禁止滥用平拖燕尾或过度下沉捺腹。
fn is_roof_na(
    strokes: &[Vec<[f32; 2]>],
    kinds: &[StrokeKind],
    comp_slots: &[u8],
    si: usize,
) -> bool {
    if kinds.get(si).copied() != Some(StrokeKind::Na) {
        return false;
    }
    let Some(st) = strokes.get(si) else {
        return false;
    };
    if st.len() < 2 {
        return false;
    }
    let mut na_x0 = f32::INFINITY;
    let mut na_x1 = f32::NEG_INFINITY;
    let mut na_y0 = f32::INFINITY;
    let mut na_y1 = f32::NEG_INFINITY;
    for p in st {
        na_x0 = na_x0.min(p[0]);
        na_x1 = na_x1.max(p[0]);
        na_y0 = na_y0.min(p[1]);
        na_y1 = na_y1.max(p[1]);
    }
    // 顶部人字头/盖头起笔高、收笔位于中上部（区别于「春」的中部宽大主捺及「大/太/天/人/家」的下伸主捺）
    if na_y0 >= 0.28 || na_y1 > 0.60 {
        return false;
    }
    let my_slot = comp_slots.get(si).copied().unwrap_or(255);
    let mut lower_cnt = 0usize;
    let mut lower_diff_slot = false;
    for (sj, other) in strokes.iter().enumerate() {
        if sj == si || other.is_empty() {
            continue;
        }
        let mut ox0 = f32::INFINITY;
        let mut ox1 = f32::NEG_INFINITY;
        let mut oy_max = f32::NEG_INFINITY;
        let mut oy_sum = 0.0f32;
        for p in other {
            ox0 = ox0.min(p[0]);
            ox1 = ox1.max(p[0]);
            oy_max = oy_max.max(p[1]);
            oy_sum += p[1];
        }
        let ocy = oy_sum / other.len() as f32;
        let horiz_overlap = ox1 >= na_x0 - 0.30 && ox0 <= na_x1 + 0.12;
        if horiz_overlap && ocy > na_y1 - 0.04 && oy_max > na_y1 + 0.14 {
            lower_cnt += 1;
            if my_slot == 0 && comp_slots.get(sj).copied().unwrap_or(255) != 0 {
                lower_diff_slot = true;
            }
        }
    }
    lower_cnt >= 2 || (lower_cnt >= 1 && lower_diff_slot)
}

/// 识别需退让克制的横画：
/// 1) 框内横（日/白/目/自/明/月/田/口内部或底封横）：两侧受左右竖壁约束，防蚕头燕尾鼓包堵白；
/// 2) 悬钩上横（可/河/柯/何等顶横下方右侧紧接悬垂竖钩）：收束钝头防与下方竖钩起笔撞墨。
fn is_restrained_heng(strokes: &[Vec<[f32; 2]>], kinds: &[StrokeKind], si: usize) -> bool {
    if kinds.get(si).copied() != Some(StrokeKind::Heng) {
        return false;
    }
    let Some(st) = strokes.get(si) else {
        return false;
    };
    if st.len() < 2 {
        return false;
    }
    let mut hx0 = f32::INFINITY;
    let mut hx1 = f32::NEG_INFINITY;
    let mut hy_sum = 0.0f32;
    for p in st {
        hx0 = hx0.min(p[0]);
        hx1 = hx1.max(p[0]);
        hy_sum += p[1];
    }
    let hy = hy_sum / st.len() as f32;
    let hlen = (hx1 - hx0).max(0.01);

    let mut has_left_wall = false;
    let mut has_right_wall = false;
    let mut wall_top_y = f32::INFINITY;
    let mut has_hanging_hook_below = false;

    for (sj, other) in strokes.iter().enumerate() {
        if sj == si || other.len() < 2 {
            continue;
        }
        let Some(&okind) = kinds.get(sj) else {
            continue;
        };
        let mut ox0 = f32::INFINITY;
        let mut ox1 = f32::NEG_INFINITY;
        let mut oy0 = f32::INFINITY;
        let mut oy1 = f32::NEG_INFINITY;
        for p in other {
            ox0 = ox0.min(p[0]);
            ox1 = ox1.max(p[0]);
            oy0 = oy0.min(p[1]);
            oy1 = oy1.max(p[1]);
        }
        let ody = oy1 - oy0;

        // 1) 左右竖壁判定（框内横）
        if ody > 0.20 && hy >= oy0 - 0.05 && hy <= oy1 + 0.05 {
            if matches!(okind, StrokeKind::Shu | StrokeKind::Pie) {
                let mean_x = other.iter().map(|p| p[0]).sum::<f32>() / other.len() as f32;
                if mean_x <= hx0 + 0.08 && mean_x >= hx0 - 0.14 {
                    has_left_wall = true;
                    wall_top_y = wall_top_y.min(oy0);
                }
                if mean_x >= hx1 - 0.08 && mean_x <= hx1 + 0.14 {
                    has_right_wall = true;
                    wall_top_y = wall_top_y.min(oy0);
                }
            } else if matches!(okind, StrokeKind::Zhe | StrokeKind::Gou) {
                // 横折/横折钩的右侧下垂竖壁
                if ox1 >= hx1 - 0.08 && ox1 <= hx1 + 0.14 && ox0 <= hx0 + 0.12 {
                    has_right_wall = true;
                    wall_top_y = wall_top_y.min(oy0);
                }
            }
        }

        // 2) 悬钩上横判定（可/河/柯/何：横画右半下方紧接悬垂竖钩）
        if matches!(okind, StrokeKind::Gou | StrokeKind::Shu) && ody >= 0.36 {
            let p0 = other[0];
            let p_end = other[other.len() - 1];
            let starts_under_right_half = p0[0] >= hx0 + hlen * 0.42
                && p0[0] <= hx1 + 0.07
                && p0[1] >= hy - 0.07
                && p0[1] <= hy + 0.15;
            let drops_far_below = oy1 >= hy + 0.36 && (p_end[1] - p0[1]) >= 0.30;
            // 排除纯中轴「十/干/土」：要求竖钩起笔偏右（>= 横画中点以右）且为钩画，或竖画起笔位于横画下方不穿透上方
            let is_hook_or_hanging =
                okind == StrokeKind::Gou || (p0[1] >= hy - 0.03 && p0[0] >= hx0 + hlen * 0.56);
            if starts_under_right_half && drops_far_below && is_hook_or_hanging {
                has_hanging_hook_below = true;
            }
        }
    }

    let is_inner_box = has_left_wall && has_right_wall && hy > wall_top_y + 0.07;
    is_inner_box || has_hanging_hook_below
}

/// 按固定点数对 2D 折线做弧长均匀重采样。
fn resample_polyline_n_2d(pts: &[[f32; 2]], n: usize) -> Vec<[f32; 2]> {
    if pts.len() <= 1 || n <= 1 {
        return pts.to_vec();
    }
    let mut cum = Vec::with_capacity(pts.len());
    cum.push(0.0f32);
    let mut total = 0.0f32;
    for i in 1..pts.len() {
        let dx = pts[i][0] - pts[i - 1][0];
        let dy = pts[i][1] - pts[i - 1][1];
        total += (dx * dx + dy * dy).sqrt();
        cum.push(total);
    }
    if total <= 1e-5 {
        return vec![pts[0]; n];
    }
    let mut out = Vec::with_capacity(n);
    let mut seg = 0usize;
    for k in 0..n {
        let target = total * (k as f32 / (n - 1) as f32);
        while seg + 1 < cum.len() - 1 && cum[seg + 1] < target {
            seg += 1;
        }
        let d0 = cum[seg];
        let d1 = cum[seg + 1];
        let t = if (d1 - d0) > 1e-6 {
            ((target - d0) / (d1 - d0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let a = pts[seg];
        let b = pts[seg + 1];
        out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
    out
}

/// 判定两条笔画类型是否同族兼容（允许偏旁小短画在横/提/点、竖/钩/弯之间平滑容错匹配）。
fn stroke_kind_family_compatible(a: StrokeKind, b: StrokeKind) -> bool {
    if a == b {
        return true;
    }
    let is_short_h =
        |k: StrokeKind| matches!(k, StrokeKind::Heng | StrokeKind::Ti | StrokeKind::Dian);
    let is_vert = |k: StrokeKind| matches!(k, StrokeKind::Shu | StrokeKind::Gou | StrokeKind::Wan);
    let is_bend = |k: StrokeKind| matches!(k, StrokeKind::Zhe | StrokeKind::Gou);
    (is_short_h(a) && is_short_h(b)) || (is_vert(a) && is_vert(b)) || (is_bend(a) && is_bend(b))
}

#[derive(Clone, Debug, Default)]
struct RadicalStrokeOverride {
    entry: Option<String>,
    exit: Option<String>,
    width_ratio: Option<f32>,
}

/// 将碑帖拟合收割的子字偏旁原型迁移到当前未见新字的同槽位、同笔顺签名（或同族兼容）部件中。
/// 返回每条笔画可选的起收笔势与相对笔宽覆写。
/// 判断书体是否属于行/草书系（需禁用跨结构偏旁迁移并收紧几何误差门禁）。
pub(crate) fn is_running_or_cursive_script(script: &str) -> bool {
    let s = script.trim();
    s.eq_ignore_ascii_case("xing")
        || s.eq_ignore_ascii_case("xingshu")
        || s.eq_ignore_ascii_case("xingkai")
        || s.eq_ignore_ascii_case("xingcao")
        || s.eq_ignore_ascii_case("cao")
        || s.eq_ignore_ascii_case("caoshu")
        || s.eq_ignore_ascii_case("kuangcao")
        || s.eq_ignore_ascii_case("running")
        || s.eq_ignore_ascii_case("cursive")
        || s.contains('行')
        || s.contains('草')
}

fn apply_harvested_radicals(
    morphed: &mut [Vec<[f32; 2]>],
    comp_slots: &[u8],
    structure_kind: StructureKind,
    kinds: &[StrokeKind],
    prototypes: &[HarvestedRadicalPrototype],
    script: &str,
) -> Vec<RadicalStrokeOverride> {
    let mut style_overrides: Vec<RadicalStrokeOverride> =
        vec![RadicalStrokeOverride::default(); morphed.len()];
    if prototypes.is_empty() || morphed.len() < 2 {
        return style_overrides;
    }
    let running_or_cursive = is_running_or_cursive_script(script);

    for slot in 0u8..3u8 {
        let slot_indices: Vec<usize> = (0..morphed.len())
            .filter(|&si| comp_slots.get(si).copied().unwrap_or(255) == slot)
            .collect();
        if slot_indices.len() < 2 {
            continue;
        }
        let Some([tx0, ty0, tx1, ty1]) = component_bbox(morphed, comp_slots, slot) else {
            continue;
        };
        let tw = (tx1 - tx0).max(0.04);
        let th = (ty1 - ty0).max(0.04);
        // 顶层部件面积门禁（借鉴宣和瘦金 V28.1 depth==1 原则）：避免多层嵌套极小子部件被误嫁接挤压（如 恕/婆/想）
        if tw * th < 0.035 && tw < 0.18 && th < 0.28 {
            continue;
        }
        let target_ar = (th / tw).clamp(0.20, 5.0);
        let target_kinds: Vec<StrokeKind> = slot_indices.iter().map(|&si| kinds[si]).collect();
        // 目标部件自身的局部归一化骨架（用于几何拓扑门禁，杜绝同笔顺签名异部件误配，如「子」劫持「马」）
        let target_norm: Vec<Vec<[f32; 2]>> = slot_indices
            .iter()
            .map(|&si| {
                morphed[si]
                    .iter()
                    .map(|p| {
                        [
                            ((p[0] - tx0) / tw).clamp(0.0, 1.0),
                            ((p[1] - ty0) / th).clamp(0.0, 1.0),
                        ]
                    })
                    .collect()
            })
            .collect();

        let geom_topology_matches = |proto_strokes: &[Vec<[f32; 2]>]| -> bool {
            let mut sum_d = 0.0f32;
            let mut max_d = 0.0f32;
            let mut cnt = 0usize;
            for (ps, ts) in proto_strokes.iter().zip(target_norm.iter()) {
                if ps.len() < 2 || ts.len() < 2 {
                    return false;
                }
                let pr = resample_polyline_n_2d(ps, 3);
                let tr = resample_polyline_n_2d(ts, 3);
                let (p0, pm, p1) = (pr[0], pr[1], pr[2]);
                let (t0, tm, t1) = (tr[0], tr[1], tr[2]);
                let d0 = ((p0[0] - t0[0]).powi(2) + (p0[1] - t0[1]).powi(2)).sqrt();
                let dm = ((pm[0] - tm[0]).powi(2) + (pm[1] - tm[1]).powi(2)).sqrt();
                let d1 = ((p1[0] - t1[0]).powi(2) + (p1[1] - t1[1]).powi(2)).sqrt();
                let sd = (d0 + dm + d1) / 3.0;
                sum_d += sd;
                max_d = max_d.max(d0).max(dm).max(d1);
                cnt += 1;
                // 较长笔画需方向一致（防折向相反的异形部件误配）
                let pdx = p1[0] - p0[0];
                let pdy = p1[1] - p0[1];
                let tdx = t1[0] - t0[0];
                let tdy = t1[1] - t0[1];
                let pl = (pdx * pdx + pdy * pdy).sqrt();
                let tl = (tdx * tdx + tdy * tdy).sqrt();
                if pl > 0.18 && tl > 0.18 {
                    let cos_sim = (pdx * tdx + pdy * tdy) / (pl * tl);
                    if cos_sim < 0.55 {
                        return false;
                    }
                }
            }
            // 分书体几何误差门禁：行草严格 <= 0.19 (max <= 0.28)，正书 <= 0.22 (max <= 0.36) 严防同笔顺异构误配（如「子」劫持「马」）
            let (mean_limit, max_limit) = if running_or_cursive {
                (0.19f32, 0.28f32)
            } else {
                (0.22f32, 0.36f32)
            };
            cnt > 0 && (sum_d / cnt as f32) <= mean_limit && max_d <= max_limit
        };

        // 分级择优：tier 3=同槽+同结构+精确笔顺，tier 2=同槽+跨结构+精确笔顺（行草禁用），tier 1=同槽+同结构+同族兼容且高宽比相近
        let best_proto = prototypes
            .iter()
            .filter_map(|p| {
                // 单笔部首禁止部件移植（防「天→夭」拉伸畸变），单笔一律走笔画原子/样式 DNA 合成
                if p.stroke_kinds.len() < 2
                    || p.strokes_norm.len() < 2
                    || p.component_slot != slot
                    || p.stroke_kinds.len() != target_kinds.len()
                    || p.strokes_norm.len() != slot_indices.len()
                {
                    return None;
                }
                let exact = p.stroke_kinds == target_kinds;
                let same_struct = p.structure_kind == structure_kind;
                // 行草书禁用跨结构迁移（防连笔牵丝悬空钩刺或左右撞笔）
                if running_or_cursive && !same_struct {
                    return None;
                }
                if !geom_topology_matches(&p.strokes_norm) {
                    return None;
                }
                let tier = if exact && same_struct {
                    3u8
                } else if exact {
                    2u8
                } else if same_struct
                    && p.stroke_kinds
                        .iter()
                        .zip(target_kinds.iter())
                        .all(|(&a, &b)| stroke_kind_family_compatible(a, b))
                {
                    let ar_ok = if p.aspect_ratio > 0.01 {
                        let ratio = p.aspect_ratio / target_ar;
                        (0.62..=1.60).contains(&ratio)
                    } else {
                        true
                    };
                    if ar_ok {
                        1u8
                    } else {
                        return None;
                    }
                } else {
                    return None;
                };
                Some((tier, p))
            })
            .max_by(|(ta, a), (tb, b)| {
                ta.cmp(tb)
                    .then_with(|| a.source_iou.total_cmp(&b.source_iou))
            });

        let Some((tier, proto)) = best_proto else {
            continue;
        };

        let blend_alpha = if tier >= 2 { 0.68f32 } else { 0.52f32 };

        for (k, &si) in slot_indices.iter().enumerate() {
            let p_norm = &proto.strokes_norm[k];
            if p_norm.len() < 2 || morphed[si].len() < 2 {
                continue;
            }
            let mapped: Vec<[f32; 2]> = p_norm
                .iter()
                .map(|p| {
                    [
                        (tx0 + p[0].clamp(0.0, 1.0) * tw).clamp(0.02, 0.98),
                        (ty0 + p[1].clamp(0.0, 1.0) * th).clamp(0.02, 0.98),
                    ]
                })
                .collect();
            let n_pts = morphed[si].len().max(mapped.len()).clamp(3, 9);
            let cur_rs = resample_polyline_n_2d(&morphed[si], n_pts);
            let pro_rs = resample_polyline_n_2d(&mapped, n_pts);
            let blended: Vec<[f32; 2]> = cur_rs
                .iter()
                .zip(pro_rs.iter())
                .map(|(a, b)| {
                    [
                        (a[0] * (1.0 - blend_alpha) + b[0] * blend_alpha).clamp(0.02, 0.98),
                        (a[1] * (1.0 - blend_alpha) + b[1] * blend_alpha).clamp(0.02, 0.98),
                    ]
                })
                .collect();
            morphed[si] = blended;

            let ent = proto
                .entry_styles
                .get(k)
                .filter(|s| !s.is_empty() && s.as_str() != "default")
                .cloned();
            let ext = proto
                .exit_styles
                .get(k)
                .filter(|s| !s.is_empty() && s.as_str() != "default")
                .cloned();
            let wr = proto
                .stroke_width_ratios
                .get(k)
                .copied()
                .filter(|&r| r.is_finite() && r > 0.2);
            style_overrides[si] = RadicalStrokeOverride {
                entry: ent,
                exit: ext,
                width_ratio: wr,
            };
        }
    }
    style_overrides
}

#[allow(clippy::too_many_arguments)]
fn morph_character_strokes(
    ch: char,
    raw_strokes: &[Vec<[f32; 2]>],
    comp_slots: &[u8],
    structure_kind: StructureKind,
    kinds: &[StrokeKind],
    primary_idx: usize,
    dna: &MasterStyleDNA,
    script: &str,
) -> Vec<Vec<[f32; 2]>> {
    let palace = dna.temperament.palace_tension.clamp(-1.0, 1.0);
    let cg_shift_y = dna.temperament.center_of_gravity_y - 0.50;
    let slant_rad = dna.temperament.axis_slant_deg.to_radians();
    let (slant_sin, slant_cos) = slant_rad.sin_cos();
    let tilt_tan = dna.stroke_metrics.heng_tilt_deg.to_radians().tan();
    let aspect = dna.structure.aspect_ratio.clamp(0.58, 1.42);
    // V11.1 归一化字框内保持高宽比表现：aspect > 1（欧楷瘦长）收窄 X 并微延 Y；aspect < 1（曹全碑汉隶扁方）横向舒展 X 并压扁 Y
    let (scale_x, scale_y) = if aspect >= 1.0 {
        (
            (1.0 / aspect.sqrt()).clamp(0.74, 1.0),
            (aspect.powf(0.16)).clamp(1.0, 1.06),
        )
    } else {
        (
            (1.0 / aspect.powf(0.32)).clamp(1.0, 1.16),
            (aspect.powf(0.62)).clamp(0.66, 0.94),
        )
    };

    let bb0 = component_bbox(raw_strokes, comp_slots, 0);
    let bb1 = component_bbox(raw_strokes, comp_slots, 1);
    let has_ids_split = bb0.is_some() && bb1.is_some();

    let total_hengs = kinds.iter().filter(|k| **k == StrokeKind::Heng).count();
    let mut out = Vec::with_capacity(raw_strokes.len());
    for (si, stroke) in raw_strokes.iter().enumerate() {
        let kind = kinds[si];
        let is_primary = si == primary_idx;
        let slot = comp_slots.get(si).copied().unwrap_or(255);
        let mut pts = stroke.clone();

        // 0. V7.1 部首级 IDS 精确结字形变（左收右放避让、上下错位、包围内芯紧松、三叠中宫收放）
        if has_ids_split {
            match structure_kind {
                StructureKind::LeftRight => {
                    if slot == 0 {
                        if let Some([x0, y0, x1, y1]) = bb0 {
                            let rcx = (x0 + x1) * 0.5;
                            let rcy = (y0 + y1) * 0.5;
                            let sx = (1.0 - dna.structure.lr_balance * 0.42).clamp(0.76, 1.16);
                            let lift_y = -dna.structure.lr_balance * 0.045;
                            let shift_x = dna.structure.lr_balance * 0.025;
                            for p in &mut pts {
                                p[0] = (rcx + (p[0] - rcx) * sx + shift_x).clamp(0.03, 0.97);
                                p[1] = (rcy + (p[1] - rcy) * 0.96 + lift_y).clamp(0.03, 0.97);
                            }
                        }
                    } else if slot == 1 {
                        if let Some([x0, y0, x1, y1]) = bb1 {
                            let rcx = (x0 + x1) * 0.5;
                            let rcy = (y0 + y1) * 0.5;
                            let sx = (1.0 + dna.structure.lr_balance * 0.30).clamp(0.86, 1.18);
                            for p in &mut pts {
                                p[0] = (rcx + (p[0] - rcx) * sx).clamp(0.03, 0.97);
                                p[1] = (rcy + (p[1] - rcy) * 1.02).clamp(0.03, 0.97);
                            }
                        }
                    }
                }
                StructureKind::TopBottom => {
                    let stag = dna.structure.tb_stagger_x * 0.14;
                    let gap = dna.stroke_metrics.stroke_gap_bias * 0.12;
                    if slot == 0 {
                        for p in &mut pts {
                            p[0] = (p[0] - stag).clamp(0.03, 0.97);
                            p[1] = (p[1] - gap).clamp(0.03, 0.97);
                        }
                    } else if slot == 1 {
                        for p in &mut pts {
                            p[0] = (p[0] + stag).clamp(0.03, 0.97);
                            p[1] = (p[1] + gap).clamp(0.03, 0.97);
                        }
                    }
                }
                sk if sk.is_surround() => {
                    // 包围结构：外框（slot 0）稳住边界，内芯（slot 1）按中宫松紧精准缩放
                    if slot == 1 {
                        if let Some([x0, y0, x1, y1]) = bb1 {
                            let rcx = (x0 + x1) * 0.5;
                            let rcy = (y0 + y1) * 0.5;
                            let inner_scale = (1.0 + palace * 0.16).clamp(0.76, 1.16);
                            for p in &mut pts {
                                p[0] = (rcx + (p[0] - rcx) * inner_scale).clamp(0.05, 0.95);
                                p[1] = (rcy + (p[1] - rcy) * inner_scale).clamp(0.05, 0.95);
                            }
                        }
                    }
                }
                StructureKind::LeftMiddleRight | StructureKind::TopMiddleBottom if slot == 1 => {
                    if let Some([x0, y0, x1, y1]) = bb1 {
                        let rcx = (x0 + x1) * 0.5;
                        let rcy = (y0 + y1) * 0.5;
                        let mid_scale = (1.0 + palace * 0.14).clamp(0.80, 1.14);
                        for p in &mut pts {
                            p[0] = (rcx + (p[0] - rcx) * mid_scale).clamp(0.03, 0.97);
                            p[1] = (rcy + (p[1] - rcy) * mid_scale).clamp(0.03, 0.97);
                        }
                    }
                }
                _ => {}
            }
        }

        // 1. 先做全字中宫松紧（palace_tension）、重心偏移、欹侧、高宽比、左右收放与上下错位
        let mut cx = 0.0f32;
        for p in &pts {
            cx += p[0];
        }
        cx /= pts.len().max(1) as f32;

        for p in &mut pts {
            let mut dx = p[0] - 0.5;
            let mut dy = p[1] - 0.5;
            let r = (dx * dx + dy * dy).sqrt();
            // 中宫紧收（palace < 0）向字心收敛，外拓（palace > 0）向外微撑
            let radial = 1.0 + palace * 0.14 * (0.45 + r);
            dx *= radial * scale_x;
            dy *= radial * scale_y;
            // 左右结构左收右放：若已做过 IDS 部首级左右分配，禁止重复二次扩张导致右部「口/巴」肿胀垮塌
            if !(has_ids_split && structure_kind == StructureKind::LeftRight) {
                if dx < 0.0 {
                    dx *= 1.0 - dna.structure.lr_balance * 0.24;
                } else {
                    dx *= 1.0 + dna.structure.lr_balance * 0.18;
                }
            }
            // 少笔画字（<= 6 笔，如人/大/平/汪）收束错位与倾角，稳住重心不散架
            let simple_guard = if raw_strokes.len() <= 6 {
                0.45f32
            } else {
                0.82f32
            };
            dx += dna.structure.tb_stagger_x * (dy * 1.1 * simple_guard);
            let rx = dx * slant_cos - dy * slant_sin * (0.30 * simple_guard);
            let ry = dy + dx * (-slant_sin * (0.22 * simple_guard));
            p[0] = (0.5 + rx).clamp(0.03, 0.97);
            p[1] = (0.5 + ry + cg_shift_y * 0.55).clamp(0.03, 0.97);
        }

        // 2. 点画特征形变：封闭框笔（口/日/目等 >=4 点闭合回框）禁止主笔拉胀，适度中宫收紧防变歪D
        let is_closed_box = pts.len() >= 4
            && ((pts[0][0] - pts[pts.len() - 1][0]).hypot(pts[0][1] - pts[pts.len() - 1][1])
                < 0.28);
        let stretch = if is_closed_box {
            0.92f32
        } else if is_primary {
            dna.stroke_metrics.primary_stretch
        } else {
            dna.stroke_metrics.secondary_simplify
        };
        if (stretch - 1.0).abs() > 1e-3 && pts.len() >= 2 {
            let mut scx = 0.0f32;
            let mut scy = 0.0f32;
            for p in &pts {
                scx += p[0];
                scy += p[1];
            }
            scx /= pts.len() as f32;
            scy /= pts.len() as f32;
            for p in &mut pts {
                p[0] = (scx + (p[0] - scx) * stretch).clamp(0.02, 0.98);
                p[1] = (scy + (p[1] - scy) * (1.0 + (stretch - 1.0) * 0.55)).clamp(0.02, 0.98);
            }
        }

        match kind {
            StrokeKind::Heng => {
                // V8.0：确保横画至少 5 点（隶书主横 7 点），以便呈现俯仰微拱而非僵直印刷横杠
                let target_pts = if script == "lishu" && is_primary {
                    7
                } else {
                    5
                };
                if pts.len() >= 2 && pts.len() < target_pts {
                    let a = pts[0];
                    let b = pts[pts.len() - 1];
                    pts = (0..target_pts)
                        .map(|k| {
                            let u = k as f32 / (target_pts - 1) as f32;
                            [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]
                        })
                        .collect();
                }
                let x0 = pts[0][0];
                let mean_y = pts.iter().map(|p| p[1]).sum::<f32>() / pts.len().max(1) as f32;
                let span = (pts[pts.len() - 1][0] - x0).max(0.05);
                let denom = (pts.len() - 1).max(1) as f32;
                // 多横打破等距平行：上横微覆（中拱），中横略斜抗肩，底横微仰（中承）
                let multi_tilt_mod = if total_hengs >= 2 && script != "zhuanshu" {
                    if mean_y < 0.36 {
                        1.18
                    } else if mean_y > 0.64 {
                        0.76
                    } else {
                        1.04
                    }
                } else {
                    1.0
                };
                let fuyang_arch = if script == "zhuanshu" {
                    0.0
                } else if mean_y < 0.36 {
                    // 覆势：中间略向上拱（Y 减小）
                    -0.015 * (span / 0.55).clamp(0.5, 1.25)
                } else if mean_y > 0.64 {
                    // 仰势：中间略微下沉承托（Y 增大）
                    0.016 * (span / 0.55).clamp(0.5, 1.25)
                } else {
                    -0.006 * (span / 0.55).clamp(0.5, 1.1)
                };
                for (i, p) in pts.iter_mut().enumerate() {
                    let t = i as f32 / denom;
                    let lift = (p[0] - x0) * (-tilt_tan * multi_tilt_mod);
                    let arch = (t * core::f32::consts::PI).sin() * fuyang_arch;
                    let mut y = p[1] + lift + arch;
                    // 隶书主横“一波三折”蚕头下沉 + 中段微拱 + 燕尾上挑波磔
                    if script == "lishu" && is_primary {
                        let cantou = (1.0 - (t / 0.18).min(1.0)).powi(2) * 0.012;
                        let wave = (t * core::f32::consts::PI).sin() * 0.024 + cantou
                            - ((t - 0.74).max(0.0) / 0.26).powi(2)
                                * 0.044
                                * dna.brushwork.signature_moves.na_wave_exaggeration;
                        y += wave * (span / 0.6).clamp(0.5, 1.3);
                    }
                    p[1] = y.clamp(0.02, 0.98);
                }
            }
            StrokeKind::Shu => {
                // V8.0：确保竖画至少 5 点，呈现向背弧势与“上宽下窄”内收结字（打破田/口/日呆板方框）
                if pts.len() >= 2 && pts.len() < 5 {
                    let a = pts[0];
                    let b = pts[pts.len() - 1];
                    pts = (0..5)
                        .map(|k| {
                            let u = k as f32 / 4.0;
                            [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]
                        })
                        .collect();
                }
                let side = if cx < 0.5 { -1.0f32 } else { 1.0f32 };
                let bow = dna.stroke_metrics.shu_bow_curvature * 0.040;
                let is_outer_vertical = (cx < 0.38 || cx > 0.62) && script != "zhuanshu";
                let taper_inward = if is_outer_vertical {
                    // 外框竖画下端向中轴微收 4–6%，呈现传统上宽下窄法度
                    -side * 0.032
                } else {
                    0.0
                };
                let denom = (pts.len() - 1).max(1) as f32;
                for (i, p) in pts.iter_mut().enumerate() {
                    let t = i as f32 / denom;
                    let arch = (t * core::f32::consts::PI).sin();
                    p[0] = (p[0] + side * bow * arch + taper_inward * t).clamp(0.02, 0.98);
                }
            }
            StrokeKind::Pie => {
                if pts.len() >= 2 && pts.len() < 5 {
                    let a = pts[0];
                    let b = pts[pts.len() - 1];
                    pts = (0..5)
                        .map(|k| {
                            let u = k as f32 / 4.0;
                            [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]
                        })
                        .collect();
                }
                let curv = dna.brushwork.signature_moves.pie_curvature * 0.038;
                let denom = (pts.len() - 1).max(1) as f32;
                for (i, p) in pts.iter_mut().enumerate() {
                    let t = i as f32 / denom;
                    let arch = (t * core::f32::consts::PI).sin();
                    p[0] = (p[0] + curv * arch).clamp(0.02, 0.98);
                }
            }
            StrokeKind::Na => {
                // 捺画形态：主捺一波三折（中腹蓄势+尾端撇出）；上部盖捺（人字头/禾字头）克制收束，防平拖燕尾
                if pts.len() >= 2 && pts.len() < 7 {
                    let total_l = polyline_length(&pts).max(0.05);
                    pts = resample_polyline_2d(&pts, (total_l / 6.0).max(0.02));
                }
                let roof_na = is_roof_na(raw_strokes, kinds, comp_slots, si);
                let wave_amp =
                    (dna.brushwork.signature_moves.na_wave_exaggeration.max(0.45)) * 0.028;
                let denom = (pts.len() - 1).max(1) as f32;
                for (i, p) in pts.iter_mut().enumerate() {
                    let t = i as f32 / denom;
                    let belly_scale = if roof_na { 0.22 } else { 0.70 };
                    let belly_dip = (t * core::f32::consts::PI).sin() * wave_amp * belly_scale;
                    let tail_flick = if !roof_na && t > 0.76 {
                        ((t - 0.76) / 0.24).powi(2) * wave_amp * 0.85
                    } else {
                        0.0
                    };
                    p[0] = (p[0] + tail_flick * 0.85).clamp(0.02, 0.98);
                    p[1] = (p[1] + belly_dip - tail_flick * 0.55).clamp(0.02, 0.98);
                }
            }
            StrokeKind::Gou | StrokeKind::Wan => {
                // V8.0：戈钩/弯钩拉满弓弦般的外弧张力（消除僵直斜棍硬拐钩）
                if pts.len() >= 2 {
                    let total_l = polyline_length(&pts);
                    if total_l > 0.28 {
                        if pts.len() < 7 {
                            pts = resample_polyline_2d(&pts, (total_l / 6.0).max(0.02));
                        }
                        let p0 = pts[0];
                        let p_end = pts[pts.len() - 1];
                        let dx = p_end[0] - p0[0];
                        let dy = p_end[1] - p0[1];
                        let chord = (dx * dx + dy * dy).sqrt().max(1e-4);
                        // 向外左下方拉出弹性弓弦弧度（仅作用于主干 0..0.82，保留末尾出钩方向）
                        let nx = -dy / chord;
                        let ny = dx / chord;
                        let bow_amp = (total_l * 0.068).clamp(0.018, 0.048);
                        let denom = (pts.len() - 1).max(1) as f32;
                        for (i, p) in pts.iter_mut().enumerate() {
                            let t = i as f32 / denom;
                            if t < 0.86 {
                                let arc = ((t / 0.86) * core::f32::consts::PI).sin();
                                p[0] = (p[0] + nx * bow_amp * arc).clamp(0.02, 0.98);
                                p[1] = (p[1] + ny * bow_amp * arc).clamp(0.02, 0.98);
                            }
                        }
                    }
                }
            }
            StrokeKind::Zhe if script != "zhuanshu" && pts.len() >= 3 => {
                // V8.1：折笔（横折/竖折/横折钩）耸肩顿折微提，赋予欧/颜/瘦金/二王真实圭角骨力
                let mut best_k = 0usize;
                let mut min_dot = 1.0f32;
                for k in 1..pts.len() - 1 {
                    let ax = pts[k][0] - pts[k - 1][0];
                    let ay = pts[k][1] - pts[k - 1][1];
                    let bx = pts[k + 1][0] - pts[k][0];
                    let by = pts[k + 1][1] - pts[k][1];
                    let la = (ax * ax + ay * ay).sqrt();
                    let lb = (bx * bx + by * by).sqrt();
                    if la > 0.03 && lb > 0.03 {
                        let d = ((ax * bx + ay * by) / (la * lb)).clamp(-1.0, 1.0);
                        if d < min_dot {
                            min_dot = d;
                            best_k = k;
                        }
                    }
                }
                if best_k > 0 && min_dot < 0.45 {
                    let in_dx = pts[best_k][0] - pts[best_k - 1][0];
                    let out_dy = pts[best_k + 1][1] - pts[best_k][1];
                    if in_dx > 0.05 && out_dy > 0.05 {
                        if dna.id == "su_shi" {
                            // V12.5 苏轼「塌肩圆转」：右肩外圆微沉，暗过而不生硬挑角
                            pts[best_k][0] = (pts[best_k][0] + 0.006).clamp(0.02, 0.98);
                            pts[best_k][1] = (pts[best_k][1] + 0.015).clamp(0.02, 0.98);
                        } else {
                            let lift = if dna.brushwork.corner_style == "square_chisel" {
                                0.018
                            } else {
                                0.009
                            };
                            pts[best_k][0] = (pts[best_k][0] + lift).clamp(0.02, 0.98);
                            pts[best_k][1] = (pts[best_k][1] - lift * 0.90).clamp(0.02, 0.98);
                        }
                        // 倒梯形方框对称内收（上宽下窄）：右折竖壁向下行笔时向字心微收，与左竖壁相呼应
                        let y_corner = pts[best_k][1];
                        let x_corner = pts[best_k][0];
                        let y_end = pts[pts.len() - 1][1];
                        let x_end = pts[pts.len() - 1][0];
                        let leg_dy = y_end - y_corner;
                        let leg_dx = (x_end - x_corner).abs();
                        if x_corner > 0.45 && leg_dy > 0.16 && leg_dx < leg_dy * 0.48 {
                            for p in &mut pts[best_k + 1..] {
                                let t = ((p[1] - y_corner) / leg_dy).clamp(0.0, 1.0);
                                p[0] = (p[0] - 0.026 * t).clamp(0.02, 0.98);
                            }
                        }
                    }
                }
            }
            _ => {}
        }

        // 3. 五体风格几何特化
        if script == "zhuanshu" {
            pts = chaikin_round(&pts, 2);
        } else if script == "caoshu" {
            pts = chaikin_round(&pts, 1);
            // 草书副笔简省化弧
            if !is_primary && pts.len() > 4 {
                let mid = pts[pts.len() / 2];
                pts = vec![pts[0], mid, pts[pts.len() - 1]];
            }
        } else if script == "xingshu" && pts.len() >= 3 {
            // V12.5 方折名家（二王/米芾等）保留「折」画清晰折肩棱角，避免被 Chaikin 削圆成软管
            if !(kind == StrokeKind::Zhe && dna.brushwork.corner_style == "square_chisel") {
                pts = chaikin_round(&pts, 1);
            }
        }

        out.push(pts);
    }
    // 瘦长方框字（白/日/月/目/自/貝/贝/身）在非篆隶书体中校准高宽比，防印刷体过肥
    if matches!(ch, '白' | '日' | '月' | '目' | '自' | '貝' | '贝' | '身')
        && !matches!(script, "zhuanshu" | "lishu")
    {
        let mut x0 = f32::INFINITY;
        let mut x1 = f32::NEG_INFINITY;
        let mut y0 = f32::INFINITY;
        let mut y1 = f32::NEG_INFINITY;
        for st in &out {
            for p in st {
                x0 = x0.min(p[0]);
                x1 = x1.max(p[0]);
                y0 = y0.min(p[1]);
                y1 = y1.max(p[1]);
            }
        }
        let w = x1 - x0;
        let h = y1 - y0;
        if w > 0.54 && h > 0.48 {
            let slim_x = (0.64 * h / w).clamp(0.80, 0.94);
            for st in &mut out {
                for p in st {
                    p[0] = (0.5 + (p[0] - 0.5) * slim_x).clamp(0.03, 0.97);
                }
            }
        }
    }
    out
}

/// V8.2：识别楷/行/草书中的「悬针竖」（中轴主竖/末竖，垂直伸展入下部），与「垂露竖」在笔压收锋上自然分化。
fn is_xuanzhen_shu(
    norm_pts: &[[f32; 2]],
    kind: StrokeKind,
    stroke_idx: usize,
    total_strokes: usize,
    is_primary: bool,
    script: &str,
) -> bool {
    if kind != StrokeKind::Shu || matches!(script, "zhuanshu" | "lishu") || norm_pts.len() < 2 {
        return false;
    }
    let mean_x = norm_pts.iter().map(|p| p[0]).sum::<f32>() / norm_pts.len() as f32;
    let y0 = norm_pts[0][1];
    let y1 = norm_pts[norm_pts.len() - 1][1];
    let span_y = y1 - y0;
    let is_central = (0.38..=0.62).contains(&mean_x);
    let is_final_or_spine = stroke_idx + 1 == total_strokes || is_primary;
    is_central && is_final_or_spine && y1 > 0.74 && span_y > 0.46
}

/// 将 2D 像素折线提升为 6-DoF 3D 运动轨迹（包含起收顿按、转折停顿、提按力度、自转角与物理时间戳）。
#[allow(clippy::too_many_arguments)]
fn synthesize_3d_stroke(
    pts_px: &[[f32; 2]],
    kind: StrokeKind,
    is_primary: bool,
    dna: &MasterStyleDNA,
    practice_mode: &str,
    char_size_px: f32,
    sample_step_px: f32,
    start_time_ms: f32,
    bridge_u_ranges: &[[f32; 2]],
    is_fan_na: bool,
    is_xuanzhen: bool,
) -> (Vec<PlannedStrokePoint>, f32) {
    let dense = resample_polyline_2d(pts_px, sample_step_px);
    let n = dense.len().max(2);
    let is_slow_form = practice_mode == "slow_form";
    let tempo = dna.brushwork.tempo_scale * if is_slow_form { 0.65 } else { 1.28 };
    let pause_mul = dna.brushwork.pause_emphasis * if is_slow_form { 1.35 } else { 0.72 };
    let amp = dna.brushwork.press_lift_amp;

    // 基准行笔速度（px/s）
    let base_speed = (char_size_px * 1.45 * tempo).clamp(45.0, 950.0);
    let base_press = match kind {
        // V12.4：避免 heng_weight / shu_weight 在 base_press 与 brush_size_px 两处平方叠加导致粗竖肿成香肠
        StrokeKind::Heng => 0.55 * (0.72 + 0.28 * dna.stroke_metrics.heng_weight),
        StrokeKind::Shu => 0.58 * (0.72 + 0.28 * dna.stroke_metrics.shu_weight),
        StrokeKind::Dian => 0.54,
        StrokeKind::Na => 0.62,
        StrokeKind::Pie | StrokeKind::Ti => 0.50,
        _ => 0.56,
    }
    .clamp(0.28, 0.92);

    // V8.1 性能优化：外提全笔总长与单次 O(N) 转折角数组（支持“折前轻提 → 折处顿肩”）
    let total_stroke_px = polyline_length(&dense);
    let is_short_dot = kind == StrokeKind::Dian || total_stroke_px < char_size_px * 0.19;
    let mut corner_strengths = vec![0.0f32; n];
    for idx in 1..n.saturating_sub(1) {
        let p = dense[idx];
        let ax = p[0] - dense[idx - 1][0];
        let ay = p[1] - dense[idx - 1][1];
        let bx = dense[idx + 1][0] - p[0];
        let by = dense[idx + 1][1] - p[1];
        let la = (ax * ax + ay * ay).sqrt().max(1e-4);
        let lb = (bx * bx + by * by).sqrt().max(1e-4);
        let dot = ((ax * bx + ay * by) / (la * lb)).clamp(-1.0, 1.0);
        let deg = dot.acos().to_degrees();
        if deg > 28.0 {
            corner_strengths[idx] = ((deg - 28.0) / 72.0).clamp(0.0, 1.0);
        }
    }

    let mut out = Vec::with_capacity(n);
    let mut t_ms = start_time_ms;
    let is_cefeng = dna.brushwork.default_edge == "cefeng";
    let is_jiaofeng = dna.brushwork.default_edge == "jiaofeng";

    for i in 0..n {
        let u = i as f32 / (n - 1) as f32;
        let p = dense[i];

        // 局部切线
        let (tx, ty) = if i + 1 < n {
            let dx = dense[i + 1][0] - p[0];
            let dy = dense[i + 1][1] - p[1];
            let l = (dx * dx + dy * dy).sqrt().max(1e-4);
            (dx / l, dy / l)
        } else {
            let dx = p[0] - dense[i - 1][0];
            let dy = p[1] - dense[i - 1][1];
            let l = (dx * dx + dy * dy).sqrt().max(1e-4);
            (dx / l, dy / l)
        };

        let corner_strength = corner_strengths[i];
        let pre_corner_lift = if i + 1 < n {
            corner_strengths[i + 1]
        } else {
            0.0
        };

        // 按笔画语义与名家 DNA 调制压力包络
        let mut pressure = base_press;
        let mut dwell_ms = 0.0f32;
        let speed_mul;
        if is_short_dot {
            // V8.0：点画专属单峰“水滴/瓜子”笔压曲线（尖入轻切 → 渐按成饱满圆腹 → 顺势回锋收圆），彻底消除“花生米/小哑铃”
            if u < 0.25 {
                let t = u / 0.25;
                pressure = (base_press * (0.28 + 0.56 * t)).clamp(0.16, 0.72);
                speed_mul = 1.15 - 0.35 * t;
                dwell_ms = if i == 0 { 5.0 * pause_mul } else { 0.0 };
            } else if u < 0.78 {
                let t = (u - 0.25) / 0.53;
                let swell = (t * core::f32::consts::FRAC_PI_2).sin();
                pressure = (base_press * (0.84 + 0.34 * swell)).clamp(0.55, 0.98);
                speed_mul = 0.75 - 0.32 * swell;
                dwell_ms = if (u - 0.70).abs() < 0.12 {
                    20.0 * pause_mul
                } else {
                    0.0
                };
            } else {
                let t = (u - 0.78) / 0.22;
                pressure = (base_press * (1.14 - 0.48 * t)).clamp(0.42, 0.92);
                speed_mul = 0.52 + 0.35 * t;
                dwell_ms = if i == n - 1 { 16.0 * pause_mul } else { 0.0 };
            }
        } else if kind == StrokeKind::Na && is_fan_na {
            // V8.1：重字奇次“反捺”笔法（轻切渐按 → 尾端浑厚回锋顿收，如《兰亭序》多「之」长捺/反捺交替）
            if u < 0.20 {
                let t = u / 0.20;
                pressure = (base_press * (0.32 + 0.36 * t)).clamp(0.18, 0.62);
                speed_mul = 1.08 - 0.20 * t;
            } else if u < 0.82 {
                let t = (u - 0.20) / 0.62;
                pressure = (base_press * (0.68 + 0.44 * t)).clamp(0.45, 0.96);
                speed_mul = 0.85 - 0.30 * t;
            } else {
                let t = (u - 0.82) / 0.18;
                pressure = (base_press * (1.12 - 0.24 * t)).clamp(0.58, 0.96);
                speed_mul = 0.42;
                dwell_ms = if i == n - 1 {
                    30.0 * pause_mul
                } else {
                    12.0 * pause_mul
                };
            }
        } else if kind == StrokeKind::Na {
            // V8.0：捺画专属“一波三折”笔压曲线（轻入 → 中腹微弧渐按 → 饱满三角形捺脚重顿 → 水平利落撇出）
            let wave_k = dna.brushwork.signature_moves.na_wave_exaggeration.max(0.55);
            if u < 0.18 {
                let t = u / 0.18;
                pressure = (base_press * (0.34 + 0.32 * t)).clamp(0.18, 0.58);
                speed_mul = 1.12 - 0.22 * t;
                dwell_ms = if i == 0 { 10.0 * pause_mul } else { 0.0 };
            } else if u < 0.72 {
                let t = (u - 0.18) / 0.54;
                pressure = (base_press * (0.66 + 0.44 * t * t.sqrt())).clamp(0.38, 0.92);
                speed_mul = 0.94 - 0.26 * t;
            } else if u < 0.85 {
                // 捺脚蓄力重顿峰
                let t = (u - 0.72) / 0.13;
                let foot = (t * core::f32::consts::PI).sin();
                pressure = (base_press * (1.10 + 0.28 * wave_k * foot)).clamp(0.76, 1.0);
                speed_mul = 0.42;
                dwell_ms = 28.0 * pause_mul * (0.4 + 0.6 * foot);
            } else {
                // 水平出锋利落撇出
                let t = (u - 0.85) / 0.15;
                pressure = (base_press * (1.06 * (1.0 - t) + 0.18 * t)).clamp(0.14, 0.92);
                speed_mul = 0.85 + 0.80 * t;
                dwell_ms = 0.0;
            }
        } else if matches!(kind, StrokeKind::Gou | StrokeKind::Wan) {
            // V8.0：戈钩/弯钩弓弦张力曲线（劲挺入笔 → 中段微提拉弓 → 钩底蓄力重顿 → 弹性挑锋出钩）
            if i == 0 {
                pressure = (base_press + 0.18 * amp).clamp(0.45, 0.95);
                dwell_ms = 34.0 * pause_mul;
                speed_mul = 0.42;
            } else if u < 0.78 {
                let mid = (u / 0.78 * core::f32::consts::PI).sin();
                pressure = (base_press * (0.94 - 0.22 * mid)).clamp(0.32, 0.88);
                speed_mul = 0.88 + 0.26 * mid;
            } else if u < 0.86 {
                let t = (u - 0.78) / 0.08;
                let hook_pause = (t * core::f32::consts::PI).sin();
                pressure = (base_press * (0.94 + 0.14 * hook_pause)).clamp(0.56, 0.86);
                speed_mul = 0.44;
                dwell_ms = 26.0 * pause_mul * (0.4 + 0.6 * hook_pause);
            } else {
                let t = (u - 0.86) / 0.14;
                let taper = (1.0 - t).powf(1.35);
                pressure = (base_press * (0.14 + 0.78 * taper)).clamp(0.11, 0.82);
                speed_mul = 1.25 + 0.75 * t;
                dwell_ms = 0.0;
            }
        } else if kind == StrokeKind::Pie {
            // V8.2：撇画专属「力送笔端」渐提曲线（重按切入 → 中段蓄势 → 后半段渐提加速出锋，杜绝粗香肠尾突降）
            if u < 0.14 {
                let t = u / 0.14;
                let entry_boost = if dna.brushwork.default_entry == "cangfeng" {
                    0.20
                } else {
                    0.12
                };
                pressure = (base_press + entry_boost * amp * (1.0 - 0.55 * t)).clamp(0.32, 0.96);
                speed_mul = 0.40 + 0.45 * t;
                dwell_ms = if i == 0 { 30.0 * pause_mul } else { 0.0 };
            } else if u < 0.48 {
                let t = (u - 0.14) / 0.34;
                pressure = (base_press * (1.00 - 0.16 * t)).clamp(0.34, 0.90);
                speed_mul = 0.88 + 0.18 * t;
            } else {
                let t = ((u - 0.48) / 0.52).clamp(0.0, 1.0);
                let taper = (1.0 - t).powf(1.35);
                pressure = (base_press * (0.14 + 0.70 * taper)).clamp(0.11, 0.86);
                speed_mul = 1.06 + 0.80 * t * t;
                dwell_ms = 0.0;
            }
        } else if kind == StrokeKind::Ti {
            // V8.2：提画专属「顿根疾挑」曲线（重顿扎根 → 斜上疾挑渐提收尖）
            if u < 0.18 {
                let t = u / 0.18;
                pressure = (base_press * (1.08 + 0.18 * amp * (1.0 - 0.4 * t))).clamp(0.42, 0.98);
                speed_mul = 0.36 + 0.24 * t;
                dwell_ms = if i == 0 { 26.0 * pause_mul } else { 0.0 };
            } else {
                let t = ((u - 0.18) / 0.82).clamp(0.0, 1.0);
                let taper = (1.0 - t).powf(1.25);
                pressure = (base_press * (0.13 + 0.92 * taper)).clamp(0.11, 0.94);
                speed_mul = 0.62 + 1.30 * t;
                dwell_ms = 0.0;
            }
        } else if is_xuanzhen && u >= 0.68 {
            // V8.2：悬针竖尾段「引针渐提」收尖（区别于垂露竖的顿收）
            let t = ((u - 0.68) / 0.32).clamp(0.0, 1.0);
            let taper = (1.0 - t).powf(1.30);
            pressure = (base_press * (0.13 + 0.80 * taper)).clamp(0.11, 0.90);
            speed_mul = 0.96 + 0.76 * t;
            dwell_ms = 0.0;
        } else if u < 0.14 {
            // 切锋入笔包络：笔尖轻切纸面（u=0 轻落锋）→ 快速铺毫顿肩（u≈0.08 达峰）→ 顺势中锋行笔，杜绝圆秃头
            let t = (u / 0.14).clamp(0.0, 1.0);
            let is_cangfeng = dna.brushwork.default_entry == "cangfeng";
            let entry_boost = if is_cangfeng {
                0.22
            } else {
                0.14 + dna.brushwork.signature_moves.heng_entry_hook * 0.14
            };
            if t < 0.42 {
                let r = t / 0.42;
                let start_ratio = if is_cangfeng { 0.62 } else { 0.44 };
                pressure = (base_press * (start_ratio + (1.0 - start_ratio) * r)
                    + entry_boost * amp * r)
                    .clamp(0.18, 0.98);
            } else {
                let r = (t - 0.42) / 0.58;
                pressure = (base_press + entry_boost * amp * (1.0 - r * 0.72)).clamp(0.22, 0.98);
            }
            dwell_ms = if i == 0 {
                (24.0 + 24.0 * dna.brushwork.signature_moves.heng_entry_hook) * pause_mul
            } else if (t - 0.42).abs() < 0.22 {
                (34.0 + 28.0 * dna.brushwork.signature_moves.heng_entry_hook) * pause_mul
            } else {
                0.0
            };
            speed_mul = 0.38 + 0.52 * t;
        } else if u > 0.85 {
            // 收笔包络：出锋利落渐提收尖；回锋先蓄力微顿再轻提收圆，杜绝生硬黑疙瘩
            let t = ((u - 0.85) / 0.15).clamp(0.0, 1.0);
            if dna.brushwork.default_exit == "chufeng" {
                let taper = (1.0 - t).powf(1.35);
                pressure = (base_press * (0.16 + 0.84 * taper)).clamp(0.12, 0.88);
                speed_mul = 0.96 + 0.56 * t;
                dwell_ms = if i == n - 1 { 6.0 * pause_mul } else { 0.0 };
            } else if t < 0.60 {
                let r = t / 0.60;
                pressure = (base_press + 0.20 * amp * r).clamp(0.34, 0.98);
                speed_mul = 0.82 - 0.44 * r;
                dwell_ms = if r > 0.7 { 32.0 * pause_mul } else { 0.0 };
            } else {
                let r = (t - 0.60) / 0.40;
                pressure = (base_press * (1.12 - 0.44 * r)).clamp(0.30, 0.92);
                speed_mul = 0.42 + 0.26 * r;
                dwell_ms = if i == n - 1 { 42.0 * pause_mul } else { 0.0 };
            }
        } else {
            // 中段：行草/瘦金中段提锋劲行蓄势，形成「重入→轻提→渐按」真毛笔节律
            let mid_lift = (u * core::f32::consts::PI).sin();
            if dna.id == "shoujin" {
                pressure *= 1.0 - 0.38 * mid_lift;
            } else if matches!(dna.script.as_str(), "xingshu" | "caoshu") {
                pressure *= 1.0 - 0.22 * amp * mid_lift;
            } else {
                pressure *= 1.0 - 0.14 * amp * mid_lift;
            }
            if is_primary {
                pressure = (pressure * 1.08).clamp(0.15, 1.0);
            }
            if corner_strength > 0.05 {
                // V10.0：折处精炼顿肩蓄力（保留圭角肩峰，杜绝转折处肿胀成圆墨团）
                pressure = (pressure + 0.18 * corner_strength * amp).clamp(0.22, 0.90);
                dwell_ms = (42.0 * corner_strength) * pause_mul;
                speed_mul = (1.0 - 0.62 * corner_strength).clamp(0.32, 1.0);
            } else if pre_corner_lift > 0.25 {
                // V8.1：折前微提锋（提锋蓄势准备翻折）
                pressure = (pressure * (1.0 - 0.16 * pre_corner_lift)).clamp(0.18, 0.95);
                speed_mul = 1.08 + 0.18 * pre_corner_lift;
            } else {
                speed_mul = 0.90 + 0.32 * mid_lift;
            }
        }

        // 推进物理时间
        if i > 0 {
            let dist = ((p[0] - dense[i - 1][0]).powi(2) + (p[1] - dense[i - 1][1]).powi(2)).sqrt();
            let seg_speed = (base_speed * speed_mul).max(20.0);
            t_ms += (dist / seg_speed) * 1000.0;
        }
        t_ms += dwell_ms;

        // V7.5.1 合笔过渡段强制抬笔降压减宽（z >= 0.72, pressure <= 0.14, width <= 0.22x）
        let mut bridge_blend = 0.0f32;
        for &[u0, u1] in bridge_u_ranges {
            let margin = 0.025f32;
            if u >= u0 && u <= u1 {
                bridge_blend = 1.0;
                break;
            } else if u >= u0 - margin && u < u0 {
                bridge_blend = bridge_blend.max((u - (u0 - margin)) / margin);
            } else if u > u1 && u <= u1 + margin {
                bridge_blend = bridge_blend.max(((u1 + margin) - u) / margin);
            }
        }
        let mut final_pressure = pressure;
        let mut z = (1.0 - final_pressure * 0.88).clamp(0.05, 0.92);
        let mut final_speed_mul = speed_mul;
        let mut final_dwell_ms = dwell_ms;
        // V10.0：非线性毛笔铺毫粗细曲线（普通笔画重按 1.44x ↔ 轻提 0.28x 粗细比 >= 4:1；点画上限收束至 0.94x 雕琢瓜子/杏仁形，杜绝黑圆球）
        let splay_w = if dna.script == "zhuanshu" {
            None
        } else if is_short_dot {
            let p_norm = ((final_pressure - 0.10) / 0.82).clamp(0.0, 1.0);
            Some((0.24 + 0.70 * p_norm.powf(1.45)).clamp(0.22, 0.94))
        } else {
            let p_norm = ((final_pressure - 0.10) / 0.85).clamp(0.0, 1.0);
            Some((0.28 + 1.18 * p_norm.powf(1.55)).clamp(0.26, 1.46))
        };
        let width_scale = if bridge_blend > 0.05 {
            if bridge_blend >= 0.5 {
                let b_inner = ((bridge_blend - 0.5) * 2.0).clamp(0.0, 1.0);
                final_pressure = final_pressure.min(0.14 - 0.06 * b_inner).clamp(0.05, 0.14);
                z = z.max(0.74 + 0.14 * b_inner).clamp(0.72, 0.96);
                final_speed_mul *= 1.0 + 0.90 * bridge_blend;
                final_dwell_ms = 0.0;
                Some((0.22 - 0.06 * b_inner).clamp(0.14, 0.22))
            } else {
                let t = (bridge_blend * 2.0).clamp(0.0, 1.0);
                final_pressure = final_pressure * (1.0 - t) + 0.14 * t;
                z = z.max(0.72 * t + z * (1.0 - t));
                final_speed_mul *= 1.0 + 0.45 * t;
                final_dwell_ms *= 1.0 - t;
                let base_w = splay_w.unwrap_or(1.0);
                Some((base_w * (1.0 - t) + 0.22 * t).clamp(0.22, 1.52))
            }
        } else {
            splay_w
        };

        let tangent_deg = ty.atan2(tx).to_degrees();
        let (tilt_x, tilt_y) = if is_cefeng {
            (
                (tx * 0.35 - ty * 0.28).clamp(-1.0, 1.0),
                (ty * 0.35 + tx * 0.28).clamp(-1.0, 1.0),
            )
        } else {
            ((tx * 0.14).clamp(-1.0, 1.0), (ty * 0.14).clamp(-1.0, 1.0))
        };
        let roll_deg = if is_jiaofeng {
            (tangent_deg + u * 54.0) % 360.0
        } else if corner_strength > 0.2 {
            (tangent_deg + 35.0 * corner_strength) % 360.0
        } else {
            tangent_deg
        };

        out.push(PlannedStrokePoint {
            x: (p[0] * 100.0).round() / 100.0,
            y: (p[1] * 100.0).round() / 100.0,
            z: (z * 1000.0).round() / 1000.0,
            pressure: (final_pressure * 1000.0).round() / 1000.0,
            tilt_x: (tilt_x * 1000.0).round() / 1000.0,
            tilt_y: (tilt_y * 1000.0).round() / 1000.0,
            roll_deg: (roll_deg * 10.0).round() / 10.0,
            speed_px_s: (base_speed * final_speed_mul * 10.0).round() / 10.0,
            dwell_ms: (final_dwell_ms * 10.0).round() / 10.0,
            time_ms: (t_ms * 10.0).round() / 10.0,
            width_scale: width_scale.map(|w| (w * 1000.0).round() / 1000.0),
            width_left: None,
            width_right: None,
            nib_angle_deg: if dna.script == "zhuanshu" || is_short_dot {
                None
            } else if u < 0.14 || corner_strength > 0.22 {
                Some(42.0)
            } else {
                Some((tangent_deg + 42.0) % 180.0)
            },
            nib_ar: if dna.script == "zhuanshu" {
                None
            } else if is_short_dot {
                Some(0.62)
            } else if u < 0.14 {
                let t = (u / 0.14).clamp(0.0, 1.0);
                Some(((0.50 + 0.34 * t) * 100.0).round() / 100.0)
            } else if corner_strength > 0.22 {
                Some(((0.82 - 0.32 * corner_strength) * 100.0).round() / 100.0)
            } else if u > 0.85 && dna.brushwork.default_exit == "chufeng" {
                Some(0.56)
            } else {
                Some(0.84)
            },
            tilt_angle_deg: None,
        });
    }

    (out, t_ms)
}

/// 生成相邻两笔之间的提笔空中移位轨迹（`z: 0.2 -> 1.0 -> 0.2`, `pressure = 0.0`）。
fn synthesize_airborne_arc(
    from: &PlannedStrokePoint,
    to: &PlannedStrokePoint,
    start_time_ms: f32,
) -> (Vec<PlannedStrokePoint>, f32) {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let dist = (dx * dx + dy * dy).sqrt();
    let travel_ms = (dist / 420.0 * 1000.0).clamp(35.0, 260.0);
    let steps = 4usize;
    let mut pts = Vec::with_capacity(steps);
    for k in 1..=steps {
        let u = k as f32 / (steps + 1) as f32;
        let z = 0.35 + 0.65 * (u * core::f32::consts::PI).sin();
        pts.push(PlannedStrokePoint {
            x: ((from.x + dx * u) * 100.0).round() / 100.0,
            y: ((from.y + dy * u) * 100.0).round() / 100.0,
            z: (z * 1000.0).round() / 1000.0,
            pressure: 0.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
            roll_deg: from.roll_deg,
            speed_px_s: 420.0,
            dwell_ms: 0.0,
            time_ms: ((start_time_ms + travel_ms * u) * 10.0).round() / 10.0,
            width_scale: None,
            width_left: None,
            width_right: None,
            nib_angle_deg: None,
            nib_ar: None,
            tilt_angle_deg: None,
        });
    }
    (pts, start_time_ms + travel_ms)
}

/// 规划单字或整段汉字的 3D 书写骨架、笔画顺序、提按/速度曲线与名家风格轨迹。
pub fn plan_calligraphy_strokes(req: &PlanCalligraphyStrokesRequest) -> CalligraphyStrokePlan {
    let dna = if let Some(custom) = &req.dna_override {
        custom.clone()
    } else if let Some(blends) = &req.blend_masters {
        if !blends.is_empty() {
            let pairs: Vec<(&str, f32)> = blends.iter().map(|(k, w)| (k.as_str(), *w)).collect();
            blend_master_dna(&pairs, None)
        } else {
            resolve_master_style_dna(&req.script, req.master.as_deref())
        }
    } else {
        resolve_master_style_dna(&req.script, req.master.as_deref())
    };
    let script = if req.script.trim().is_empty() {
        dna.script.clone()
    } else {
        req.script.trim().to_ascii_lowercase()
    };
    let material = req
        .material_override
        .as_ref()
        .map(|ov| ov.apply_to(&dna.default_material))
        .unwrap_or_else(|| dna.default_material.clone());
    let practice_mode = match req.practice_mode.as_deref() {
        Some("fast_momentum") | Some("fast") | Some("momentum") => "fast_momentum".to_string(),
        _ => "slow_form".to_string(),
    };

    let layout_mode = req
        .layout_mode
        .as_deref()
        .unwrap_or("vertical_rtl")
        .to_ascii_lowercase();

    // 1. 构建每字章法位置框（复用 `layout_calligraphy_sheet` + `plan_calligraphy_dip_schedule`）
    let mut colophon_boxes: Vec<CalligraphyCharBox> = Vec::new();
    let mut seal_slots: Vec<CalligraphySealSlot> = Vec::new();
    let mut punctuation_dots: Vec<[f32; 2]> = Vec::new();
    let mut layout_warnings: Vec<String> = Vec::new();
    let char_boxes: Vec<CalligraphyCharBox> = if layout_mode == "single_char" {
        let first_ch = req
            .text
            .chars()
            .find(|c| !c.is_whitespace() && !is_chinese_punctuation(*c));
        if let Some(ch) = first_ch {
            let (eff_w, eff_h, box_ox, box_oy) = if let Some([bx, by, bw, bh]) = req.target_box {
                (bw.max(32.0), bh.max(32.0), bx, by)
            } else {
                (req.canvas_w, req.canvas_h, 0.0, 0.0)
            };
            let sz = req
                .char_size_px
                .unwrap_or_else(|| eff_w.min(eff_h) * 0.68)
                .clamp(24.0, eff_w.min(eff_h));
            let x = req.origin_x.unwrap_or(box_ox + (eff_w - sz) * 0.5);
            let y = req.origin_y.unwrap_or(box_oy + (eff_h - sz) * 0.5);
            vec![CalligraphyCharBox {
                char: ch.to_string(),
                col: 0,
                row: 0,
                x,
                y,
                w: sz,
                h: sz,
                scale: 1.0,
                x_sway_px: 0.0,
                zhuang_ku_phase: "rich_nong".into(),
                dip_before: true,
                angle_deg: 0.0,
                group_id: 0,
            }]
        } else {
            Vec::new()
        }
    } else if matches!(
        layout_mode.as_str(),
        "horizontal_ltr" | "horizontal_rtl" | "horizontal"
    ) {
        let is_rtl = layout_mode == "horizontal_rtl";
        let lines: Vec<Vec<char>> = req
            .text
            .split('\n')
            .map(|line| {
                line.chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<Vec<char>>()
            })
            .filter(|v| !v.is_empty())
            .collect();
        let lines = if lines.is_empty() {
            vec![req.text.chars().filter(|c| !c.is_whitespace()).collect()]
        } else {
            lines
        };
        let num_lines = lines.len().max(1);
        let max_line_units: f32 = lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(|&c| if is_chinese_punctuation(c) { 0.35 } else { 1.0 })
                    .sum::<f32>()
            })
            .fold(1.0f32, f32::max);
        let (eff_w, eff_h, box_ox, box_oy) = if let Some([bx, by, bw, bh]) = req.target_box {
            (bw.max(64.0), bh.max(48.0), bx, by)
        } else {
            (req.canvas_w, req.canvas_h, 0.0, 0.0)
        };
        let margin = if req.target_box.is_some() {
            (eff_w.min(eff_h) * 0.04).clamp(4.0, 24.0)
        } else {
            eff_w * 0.08
        };
        let usable_w = (eff_w - margin * 2.0).max(32.0);
        let usable_h = (eff_h - margin * 2.0).max(32.0);
        let line_pitch_ratio = 1.26f32;
        let max_sz_by_w = usable_w / (max_line_units * 1.08).max(1.0);
        let max_sz_by_h = if num_lines == 1 {
            eff_h * 0.78
        } else {
            usable_h / ((num_lines as f32 - 1.0) * line_pitch_ratio + 1.0)
        };
        let auto_sz = max_sz_by_w.min(max_sz_by_h);
        let sz = req
            .char_size_px
            .map(|v| {
                if req.target_box.is_some() {
                    v.min(auto_sz * 1.15)
                } else {
                    v
                }
            })
            .unwrap_or(auto_sz)
            .clamp(20.0, 512.0);
        let step_x = req.column_spacing_px.unwrap_or(sz * 1.08).max(sz * 0.85);
        let row_step = req
            .row_spacing_px
            .unwrap_or(sz * line_pitch_ratio)
            .max(sz * 1.05);
        let total_block_h = sz + (num_lines.saturating_sub(1) as f32) * row_step;
        let start_y = req
            .origin_y
            .unwrap_or(box_oy + ((eff_h - total_block_h) * 0.5).max(margin));
        let total_raw: usize = lines.iter().map(|l| l.len()).sum();
        let mut out_boxes: Vec<CalligraphyCharBox> = Vec::with_capacity(total_raw);
        let mut global_i = 0usize;
        for (line_idx, line_chars) in lines.iter().enumerate() {
            let line_units: f32 = line_chars
                .iter()
                .map(|&c| if is_chinese_punctuation(c) { 0.35 } else { 1.0 })
                .sum::<f32>()
                .max(1.0);
            let line_w = sz + (line_units - 1.0).max(0.0) * step_x;
            let line_start_x = if is_rtl {
                req.origin_x.unwrap_or(box_ox + eff_w - margin - sz)
            } else {
                req.origin_x
                    .unwrap_or(box_ox + ((eff_w - line_w) * 0.5).max(margin))
            };
            let line_y = start_y + (line_idx as f32) * row_step;
            let mut cursor_u = 0.0f32;
            let mut col_i = 0usize;
            for &ch in line_chars {
                if is_chinese_punctuation(ch) {
                    if let Some(prev) = out_boxes.last() {
                        let px = if is_rtl {
                            (prev.x - prev.w * 0.08).max(4.0)
                        } else {
                            (prev.x + prev.w * 0.96).min(req.canvas_w - 4.0)
                        };
                        let py = (prev.y + prev.h * 0.94).min(req.canvas_h - 4.0);
                        punctuation_dots
                            .push([(px * 100.0).round() / 100.0, (py * 100.0).round() / 100.0]);
                    }
                    cursor_u += 0.35;
                    continue;
                }
                let x_pos = if is_rtl {
                    line_start_x - cursor_u * step_x
                } else {
                    line_start_x + cursor_u * step_x
                };
                out_boxes.push(CalligraphyCharBox {
                    char: ch.to_string(),
                    col: col_i,
                    row: line_idx,
                    x: x_pos,
                    y: line_y,
                    w: sz,
                    h: sz,
                    scale: 1.0,
                    x_sway_px: 0.0,
                    zhuang_ku_phase: "rich_nong".into(),
                    dip_before: global_i % dna.composition.dip_interval_chars.max(1) as usize == 0,
                    angle_deg: 0.0,
                    group_id: global_i,
                });
                cursor_u += 1.0;
                col_i += 1;
                global_i += 1;
            }
        }
        out_boxes
    } else {
        let cols: Vec<String> = req
            .text
            .split('\n')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let raw_columns_text = if cols.is_empty() {
            vec![req.text.trim().to_string()]
        } else {
            cols
        };
        let (eff_w, eff_h, box_ox, box_oy) = if let Some([bx, by, bw, bh]) = req.target_box {
            (bw.max(64.0), bh.max(64.0), bx, by)
        } else {
            (req.canvas_w, req.canvas_h, 0.0, 0.0)
        };
        let is_fan = req
            .format
            .as_deref()
            .map(|f| {
                matches!(
                    f.trim().to_ascii_lowercase().as_str(),
                    "fan" | "folding_fan" | "扇面" | "折扇"
                )
            })
            .unwrap_or(false);
        // V10.0：竖排智能均衡换列——当传入无换行长句且指定 char_size_px（或单列超高溢出画布）时，按画布有效高度自动均衡分列，杜绝末段字叠成黑团
        let auto_margin = if req.target_box.is_some() {
            (eff_w.min(eff_h) * 0.04).clamp(4.0, 28.0)
        } else {
            (eff_w.min(eff_h) * 0.09).clamp(24.0, 96.0)
        };
        let columns_text: Vec<String> = if !is_fan && req.origin_y.is_none() {
            if let Some(sz) = req.char_size_px {
                let usable_h = (eff_h - 2.0 * auto_margin).max(sz * 1.2);
                let max_per_col = (usable_h / (sz * 1.12)).floor().max(2.0) as usize;
                let mut wrapped = Vec::new();
                for col_s in raw_columns_text {
                    let chars: Vec<char> = col_s.chars().collect();
                    if chars.len() > max_per_col {
                        let n_sub = chars.len().div_ceil(max_per_col);
                        let base_len = chars.len() / n_sub;
                        let extra = chars.len() % n_sub;
                        let mut idx = 0usize;
                        for k in 0..n_sub {
                            let take = base_len + usize::from(k < extra);
                            wrapped.push(chars[idx..idx + take].iter().collect());
                            idx += take;
                        }
                    } else {
                        wrapped.push(col_s);
                    }
                }
                wrapped
            } else if raw_columns_text.len() == 1 {
                // 竖排宽盒自动折列：当无显式 \n 且单列字高被压扁至 box.width / 3 以下时，按框宽高比自动右→左折列（优先在标点后断列）
                let chars: Vec<char> = raw_columns_text[0].chars().collect();
                let non_punct_cnt = chars
                    .iter()
                    .filter(|&&c| !c.is_whitespace() && !is_chinese_punctuation(c))
                    .count();
                let eff_units: f32 = chars
                    .iter()
                    .filter(|&&c| !c.is_whitespace())
                    .map(|&c| if is_chinese_punctuation(c) { 0.35 } else { 1.0 })
                    .sum::<f32>()
                    .max(1.0);
                let usable_w = (eff_w - 2.0 * auto_margin).max(32.0);
                let usable_h = (eff_h - 2.0 * auto_margin).max(32.0);
                let est_single_sz = usable_h / (eff_units * 1.12).max(1.0);
                if non_punct_cnt >= 6 && est_single_sz < (eff_w / 3.0) {
                    let max_cols = (non_punct_cnt / 2).clamp(2, 12);
                    let mut best_cols = 2usize;
                    let mut best_sz = est_single_sz;
                    for c_try in 2..=max_cols {
                        let rows_est = (eff_units / c_try as f32).ceil().max(1.0);
                        let sz_w = usable_w / ((c_try as f32) * 1.42);
                        let sz_h = usable_h / (rows_est * 1.12);
                        let cand_sz = sz_w.min(sz_h);
                        if cand_sz > best_sz * 1.05 {
                            best_sz = cand_sz;
                            best_cols = c_try;
                        }
                    }
                    // 若原文由 2..=max_cols 个标点分句构成且各句长度均衡，优先贴合自然诗句列数，避免末句被拆断
                    let punct_clauses: Vec<String> = {
                        let mut v = Vec::new();
                        let mut buf = String::new();
                        for &ch in &chars {
                            buf.push(ch);
                            if matches!(ch, '，' | '。' | '！' | '？' | '；') {
                                let t = buf.trim().to_string();
                                if !t.is_empty() {
                                    v.push(t);
                                }
                                buf.clear();
                            }
                        }
                        let rem = buf.trim().to_string();
                        if !rem.is_empty() {
                            v.push(rem);
                        }
                        v
                    };
                    if (2..=max_cols).contains(&punct_clauses.len()) {
                        let max_cl = punct_clauses
                            .iter()
                            .map(|s| {
                                s.chars()
                                    .filter(|&c| !c.is_whitespace() && !is_chinese_punctuation(c))
                                    .count()
                            })
                            .max()
                            .unwrap_or(1);
                        let min_cl = punct_clauses
                            .iter()
                            .map(|s| {
                                s.chars()
                                    .filter(|&c| !c.is_whitespace() && !is_chinese_punctuation(c))
                                    .count()
                            })
                            .min()
                            .unwrap_or(0);
                        if min_cl >= 2 && max_cl <= min_cl * 2 + 1 {
                            let c_cl = punct_clauses.len();
                            let cl_sz = (usable_w / ((c_cl as f32) * 1.42))
                                .min(usable_h / ((max_cl as f32 + 0.35) * 1.12));
                            if cl_sz >= best_sz * 0.80 {
                                best_cols = c_cl;
                            }
                        }
                    }
                    let mut wrapped = Vec::with_capacity(best_cols);
                    let mut start = 0usize;
                    let total_len = chars.len();
                    for k in 0..best_cols {
                        if start >= total_len {
                            break;
                        }
                        if k + 1 == best_cols {
                            let s: String = chars[start..].iter().collect();
                            if !s.trim().is_empty() {
                                wrapped.push(s);
                            }
                            break;
                        }
                        let rem_cols = best_cols - k;
                        let rem_len = total_len - start;
                        let target_end = (start + rem_len.div_ceil(rem_cols)).min(total_len);
                        // 优先在目标切分点 ±2 字内的中文标点之后断列，保持诗句气口完整
                        let lo = target_end.saturating_sub(2).max(start + 1);
                        let hi = (target_end + 2).min(total_len.saturating_sub(1));
                        let mut cut = target_end;
                        let mut best_dist = usize::MAX;
                        for cand in lo..=hi {
                            if is_chinese_punctuation(chars[cand - 1]) {
                                let d = cand.abs_diff(target_end);
                                if d < best_dist {
                                    best_dist = d;
                                    cut = cand;
                                }
                            }
                        }
                        let s: String = chars[start..cut].iter().collect();
                        if !s.trim().is_empty() {
                            wrapped.push(s);
                        }
                        start = cut;
                    }
                    if wrapped.is_empty() {
                        raw_columns_text
                    } else {
                        wrapped
                    }
                } else {
                    raw_columns_text
                }
            } else {
                raw_columns_text
            }
        } else {
            raw_columns_text
        };
        let sheet = layout_calligraphy_sheet(&CalligraphySheetRequest {
            canvas_w: eff_w,
            canvas_h: eff_h,
            columns_text,
            style: dna.id.clone(),
            margin: if req.target_box.is_some() {
                Some((eff_w.min(eff_h) * 0.04).clamp(4.0, 28.0))
            } else {
                None
            },
            seed: req.seed,
            format: req.format.clone(),
            colophon_text: req.colophon_text.clone(),
            enable_grouping: dna.composition.grouping_enabled,
        });
        colophon_boxes = sheet.colophon_chars;
        seal_slots = sheet.seal_slots;
        punctuation_dots = sheet.punctuation_dots;
        let mut chars_v = sheet.chars;
        if req.target_box.is_some() {
            for b in &mut chars_v {
                b.x += box_ox;
                b.y += box_oy;
            }
            for b in &mut colophon_boxes {
                b.x += box_ox;
                b.y += box_oy;
            }
            for sl in &mut seal_slots {
                sl.center_x += box_ox;
                sl.center_y += box_oy;
            }
            for pd in &mut punctuation_dots {
                pd[0] += box_ox;
                pd[1] += box_oy;
            }
        }
        // V7.5 P1-1：vertical_rtl 原生支持 origin_x / origin_y / column_spacing_px / row_spacing_px 局部画款精确定位
        let has_manual_vrtl = !is_fan
            && (req.origin_x.is_some()
                || req.origin_y.is_some()
                || req.column_spacing_px.is_some()
                || req.row_spacing_px.is_some());
        if has_manual_vrtl {
            let base_sz = req
                .char_size_px
                .unwrap_or(sheet.base_char_size_px.max(24.0))
                .clamp(16.0, 512.0);
            let col_step = req
                .column_spacing_px
                .unwrap_or(base_sz * 1.28)
                .clamp(base_sz * 0.65, req.canvas_w);
            let row_step = req
                .row_spacing_px
                .unwrap_or(base_sz * 1.12)
                .clamp(base_sz * 0.65, req.canvas_h);
            let first_col_x = req.origin_x.unwrap_or_else(|| {
                chars_v
                    .first()
                    .map(|b| b.x + b.w * 0.5)
                    .unwrap_or(req.canvas_w - base_sz)
            });
            let top_y = req
                .origin_y
                .unwrap_or_else(|| chars_v.first().map(|b| b.y).unwrap_or(base_sz * 0.5));
            for b in &mut chars_v {
                let w = base_sz * b.scale;
                let h = base_sz * b.scale;
                let col_cx = first_col_x - (b.col as f32) * col_step + b.x_sway_px;
                b.w = (w * 100.0).round() / 100.0;
                b.h = (h * 100.0).round() / 100.0;
                b.x = ((col_cx - w * 0.5) * 100.0).round() / 100.0;
                b.y = ((top_y + (b.row as f32) * row_step) * 100.0).round() / 100.0;
            }
            if !colophon_boxes.is_empty() {
                let max_col = chars_v.iter().map(|b| b.col).max().unwrap_or(0) + 1;
                let c_sz = (base_sz * 0.58).clamp(10.0, 64.0);
                let c_cx = first_col_x - (max_col as f32) * col_step;
                let c_top = top_y + base_sz * 0.65;
                for (r, cb) in colophon_boxes.iter_mut().enumerate() {
                    cb.w = (c_sz * 100.0).round() / 100.0;
                    cb.h = (c_sz * 100.0).round() / 100.0;
                    cb.x = ((c_cx - c_sz * 0.5) * 100.0).round() / 100.0;
                    cb.y = ((c_top + (r as f32) * (c_sz * 1.12)) * 100.0).round() / 100.0;
                }
                if let Some(last_cb) = colophon_boxes.last() {
                    for sl in &mut seal_slots {
                        if sl.role == "mingzhang" {
                            sl.center_x = c_cx;
                            sl.center_y = last_cb.y + last_cb.h + c_sz * 0.72;
                            sl.size_px = (c_sz * 0.95).clamp(14.0, 56.0);
                        } else if sl.role == "zizhang" {
                            sl.center_x = c_cx;
                            sl.center_y = last_cb.y + last_cb.h + c_sz * 1.92;
                            sl.size_px = (c_sz * 0.95).clamp(14.0, 56.0);
                        }
                    }
                }
            }
            chars_v
        } else if let Some(sz_override) = req.char_size_px {
            if is_fan {
                chars_v
                    .into_iter()
                    .map(|mut b| {
                        let cx = b.x + b.w * 0.5;
                        let cy = b.y + b.h * 0.5;
                        b.w = sz_override * b.scale;
                        b.h = sz_override * b.scale;
                        b.x = cx - b.w * 0.5;
                        b.y = cy - b.h * 0.5;
                        b
                    })
                    .collect()
            } else {
                // V10.0：按指定 char_size_px 重新计算居中行列步距与印章落位，避免放大后字框互相挤压碰撞
                let col_count = chars_v.iter().map(|b| b.col).max().unwrap_or(0) + 1;
                let max_rows = chars_v.iter().map(|b| b.row).max().unwrap_or(0) + 1;
                let usable_w = (eff_w - 2.0 * auto_margin).max(sz_override);
                let usable_h = (eff_h - 2.0 * auto_margin).max(sz_override);
                let ideal_col_step = (sz_override * 1.38).max(sz_override + 16.0);
                let col_step = if col_count > 1 {
                    ideal_col_step
                        .min(
                            (usable_w - sz_override).max(sz_override * 0.95)
                                / (col_count - 1) as f32,
                        )
                        .max(sz_override * 0.95)
                } else {
                    ideal_col_step
                };
                let ideal_row_step = sz_override * 1.08;
                let row_step = if max_rows > 1 {
                    ideal_row_step
                        .min(
                            (usable_h - sz_override).max(sz_override * 0.88)
                                / (max_rows - 1) as f32,
                        )
                        .max(sz_override * 0.88)
                } else {
                    ideal_row_step
                };
                // target_box + 落款防碰撞：为落款预留安全宽度，若自动拆列后总宽超出 target_box 则按比例自动缩字
                let colophon_reserve = if !colophon_boxes.is_empty() {
                    (sz_override * 0.52).clamp(18.0, 58.0) + col_step * 0.55
                } else {
                    0.0
                };
                let raw_total_w = (col_count.saturating_sub(1) as f32) * col_step
                    + sz_override
                    + colophon_reserve;
                let usable_box_w = (eff_w - auto_margin * 1.4).max(64.0);
                let (sz_override, col_step, row_step) = if req.target_box.is_some()
                    && raw_total_w > usable_box_w
                {
                    let shrink = (usable_box_w / raw_total_w).clamp(0.45, 1.0);
                    layout_warnings.push(format!(
                        "target_box 宽度受限（{} 列含落款需 {:.0}px > 可用 {:.0}px），已自动按 {:.2}x 缩字避让",
                        col_count, raw_total_w, usable_box_w, shrink
                    ));
                    (sz_override * shrink, col_step * shrink, row_step * shrink)
                } else {
                    (sz_override, col_step, row_step)
                };
                let total_cols_w = (col_count.saturating_sub(1) as f32) * col_step + sz_override;
                let total_rows_h = (max_rows.saturating_sub(1) as f32) * row_step + sz_override;
                let right_shift = if !colophon_boxes.is_empty() {
                    colophon_reserve * 0.42
                } else {
                    0.0
                };
                let first_col_cx = (box_ox + (eff_w + total_cols_w) * 0.5 - sz_override * 0.5
                    + right_shift)
                    .min(box_ox + eff_w - auto_margin * 0.6 - sz_override * 0.5);
                let top_y = box_oy + ((eff_h - total_rows_h) * 0.5).max(auto_margin * 0.7);
                for b in &mut chars_v {
                    let w = sz_override * b.scale;
                    let h = sz_override * b.scale;
                    let col_cx = first_col_cx - (b.col as f32) * col_step + b.x_sway_px;
                    b.w = (w * 100.0).round() / 100.0;
                    b.h = (h * 100.0).round() / 100.0;
                    b.x = ((col_cx - w * 0.5) * 100.0).round() / 100.0;
                    b.y = ((top_y + (b.row as f32) * row_step) * 100.0).round() / 100.0;
                }
                // V11.2 传统卷轴落款与三印法度：引首章紧贴首列右上，落款列齐置末列之左，名章/字章正落于落款正下方
                let seal_sz = (sz_override * 0.54).clamp(24.0, 52.0);
                // 1) 引首章贴近首列第 1–2 字右侧
                let yinshou_x =
                    (first_col_cx + sz_override * 0.82).min(box_ox + eff_w - seal_sz * 0.75);
                let yinshou_y = (top_y + sz_override * 0.48).max(box_oy + seal_sz * 0.75);
                for sl in &mut seal_slots {
                    if sl.role == "yinshou" {
                        sl.center_x = yinshou_x;
                        sl.center_y = yinshou_y;
                        sl.size_px = (seal_sz * 0.92).clamp(22.0, 48.0);
                    }
                }
                // 2) 若有落款，重排落款列紧邻末列之左，并将名章/字章正盖于落款最末字正下方
                if !colophon_boxes.is_empty() {
                    let mut c_sz = (sz_override * 0.52).clamp(18.0, 58.0);
                    let min_main_x = chars_v.iter().map(|b| b.x).fold(f32::INFINITY, f32::min);
                    let ideal_c_cx = first_col_cx - (col_count as f32) * col_step;
                    let mut c_cx = ideal_c_cx.max(box_ox + c_sz * 0.65);
                    if min_main_x.is_finite() && c_cx + c_sz * 0.5 > min_main_x - 10.0 {
                        let avail_left = (min_main_x - 12.0 - box_ox).max(18.0);
                        if avail_left < c_sz {
                            c_sz = avail_left.clamp(16.0, c_sz);
                        }
                        c_cx = (min_main_x - 12.0 - c_sz * 0.5).max(box_ox + c_sz * 0.5);
                        layout_warnings.push(
                            "检测到落款与正文末列间距过近，已自动微调落款字号与横向避让"
                                .to_string(),
                        );
                    }
                    let c_top = top_y + sz_override * 0.72;
                    let c_step = c_sz * 1.16;
                    for (r, cb) in colophon_boxes.iter_mut().enumerate() {
                        cb.w = (c_sz * 100.0).round() / 100.0;
                        cb.h = (c_sz * 100.0).round() / 100.0;
                        cb.x = ((c_cx - c_sz * 0.5) * 100.0).round() / 100.0;
                        cb.y = ((c_top + (r as f32) * c_step) * 100.0).round() / 100.0;
                    }
                    if let Some(last_cb) = colophon_boxes.last() {
                        let c_seal_sz = (c_sz * 0.94).clamp(22.0, 48.0);
                        let sy = (last_cb.y + last_cb.h + c_seal_sz * 0.82)
                            .min(box_oy + eff_h - c_seal_sz * 0.7);
                        for sl in &mut seal_slots {
                            if sl.role == "mingzhang" {
                                sl.center_x = c_cx;
                                sl.center_y = sy;
                                sl.size_px = c_seal_sz;
                            } else if sl.role == "zizhang" {
                                sl.center_x = c_cx;
                                sl.center_y =
                                    (sy + c_seal_sz * 1.24).min(box_oy + eff_h - c_seal_sz * 0.6);
                                sl.size_px = c_seal_sz;
                            }
                        }
                    }
                } else {
                    let last_col = col_count.saturating_sub(1);
                    if let Some(last_box) = chars_v
                        .iter()
                        .filter(|b| b.col == last_col)
                        .max_by_key(|b| b.row)
                    {
                        let below_y = last_box.y + last_box.h + seal_sz * 0.85;
                        let (sx, sy) = if below_y + seal_sz * 0.55 <= box_oy + eff_h - 16.0 {
                            (last_box.x + last_box.w * 0.5, below_y)
                        } else {
                            (
                                (last_box.x - col_step * 0.62).max(box_ox + seal_sz * 0.7),
                                (last_box.y + last_box.h * 0.35)
                                    .min(box_oy + eff_h - seal_sz * 0.8),
                            )
                        };
                        for sl in &mut seal_slots {
                            if sl.role == "mingzhang" {
                                sl.center_x = sx;
                                sl.center_y = sy;
                                sl.size_px = seal_sz;
                            } else if sl.role == "zizhang" {
                                sl.center_x = sx;
                                sl.center_y =
                                    (sy + seal_sz * 1.25).min(box_oy + eff_h - seal_sz * 0.6);
                                sl.size_px = seal_sz;
                            }
                        }
                    }
                }
                chars_v
            }
        } else {
            chars_v
        }
    };

    // V9.0 A2：竖排字群聚散（Phrase Grouping）与上下穿插（Interlocking）——群内紧密咬合、群间留呼吸气口，打破等距排排坐
    let is_fan = matches!(
        req.format.as_deref(),
        Some("fan" | "folding_fan" | "zheshan" | "round_fan" | "tuanshan")
    ) || char_boxes.iter().any(|b| b.angle_deg.abs() > 0.5);
    let mut char_boxes = char_boxes;
    if script != "zhuanshu"
        && !is_fan
        && !matches!(
            layout_mode.as_str(),
            "horizontal_ltr" | "horizontal_rtl" | "horizontal"
        )
        && char_boxes.len() >= 3
    {
        let is_expressive_layout = matches!(script.as_str(), "xingshu" | "caoshu");
        let group_tighten = if is_expressive_layout {
            0.085f32
        } else {
            0.040f32
        };
        let group_breathe = if is_expressive_layout {
            0.140f32
        } else {
            0.065f32
        };
        let col_count = char_boxes.iter().map(|b| b.col).max().unwrap_or(0) + 1;
        for col_id in 0..col_count {
            let idxs: Vec<usize> = char_boxes
                .iter()
                .enumerate()
                .filter(|(_, b)| b.col == col_id)
                .map(|(i, _)| i)
                .collect();
            if idxs.len() < 3 {
                continue;
            }
            // V12.5 光学字高自适应竖排紧贴（简字与邻字自然贴合、词组内紧外松，消除简字漂浮在空框中的割裂感）
            let (small_s, big_s) = match dna.id.as_str() {
                "wangduo" | "kuangcao" | "xu_wei" => (0.74f32, 1.24f32),
                "su_shi" | "mi_fu" | "huang_tingjian" | "qi_baishi" => (0.78f32, 1.18f32),
                "erwang" | "zhao_mengfu" | "zheng_banqiao" => (0.81f32, 1.15f32),
                _ if is_expressive_layout => (0.82f32, 1.14f32),
                _ => (0.90f32, 1.07f32),
            };
            let est_vis_h = |b: &CalligraphyCharBox| -> f32 {
                let sc_cnt = b
                    .char
                    .chars()
                    .next()
                    .and_then(lookup_hanzi_record)
                    .map(|r| r.strokes.len())
                    .unwrap_or(7);
                let ds = if sc_cnt <= 4 {
                    small_s
                } else if sc_cnt <= 6 {
                    small_s * 0.5 + 0.5
                } else if sc_cnt >= 10 {
                    big_s
                } else {
                    1.0
                };
                (b.h * ds).clamp(b.h * 0.72, b.h * 1.22)
            };
            let y_top = char_boxes[idxs[0]].y;
            let y_bot_limit =
                char_boxes[*idxs.last().unwrap()].y + char_boxes[*idxs.last().unwrap()].h * 1.04;
            // V12.7 整列等比防溢排布：先自由累计光学中心步距，若末字越界则按整列比例压缩，彻底杜绝列尾二字（如「容」「惜」）重叠相撞
            let mut prev_vis_h = est_vis_h(&char_boxes[idxs[0]]);
            let cy0 = char_boxes[idxs[0]].y + char_boxes[idxs[0]].h * 0.5;
            let mut prev_cy = cy0;
            let mut cy_list = Vec::with_capacity(idxs.len());
            cy_list.push(cy0);
            for pos in 1..idxs.len() {
                let idx = idxs[pos];
                let prev_idx = idxs[pos - 1];
                let cur_vis_h = est_vis_h(&char_boxes[idx]);
                let same_group = char_boxes[prev_idx].group_id == char_boxes[idx].group_id;
                let avg_h = (prev_vis_h + cur_vis_h) * 0.5;
                let optical_gap = if same_group {
                    avg_h * (if is_expressive_layout { 0.14 } else { 0.18 })
                } else {
                    avg_h * (if is_expressive_layout { 0.28 } else { 0.24 })
                };
                let orig_cy_step = (char_boxes[idx].y + char_boxes[idx].h * 0.5) - prev_cy;
                let target_step = (prev_vis_h * 0.5 + cur_vis_h * 0.5 + optical_gap)
                    .max(avg_h * (1.0 - group_tighten));
                let blended_step = if orig_cy_step > 0.0 {
                    (target_step * 0.72 + orig_cy_step * 0.28)
                        .max(prev_vis_h * 0.5 + cur_vis_h * 0.5 + avg_h * 0.12)
                        .min(avg_h * (1.36 + group_breathe))
                } else {
                    target_step
                };
                let cur_cy = prev_cy + blended_step;
                cy_list.push(cur_cy);
                prev_cy = cur_cy;
                prev_vis_h = cur_vis_h;
            }
            let last_idx = *idxs.last().unwrap();
            let last_cy = *cy_list.last().unwrap();
            let last_bot = last_cy + char_boxes[last_idx].h * 0.5;
            let avail_span = (y_bot_limit - char_boxes[last_idx].h * 0.5 - cy0).max(1.0);
            let actual_span = (last_cy - cy0).max(1.0);
            let scale = if last_bot > y_bot_limit {
                (avail_span / actual_span).clamp(0.72, 1.0)
            } else {
                1.0
            };
            for (pos, &idx) in idxs.iter().enumerate().skip(1) {
                let scaled_cy = cy0 + (cy_list[pos] - cy0) * scale;
                let prev_idx = idxs[pos - 1];
                let min_non_overlap_cy = char_boxes[prev_idx].y
                    + char_boxes[prev_idx].h * 0.94
                    + char_boxes[idx].h * 0.5;
                let final_cy = scaled_cy.max(min_non_overlap_cy);
                char_boxes[idx].y = (final_cy - char_boxes[idx].h * 0.5).max(y_top);
            }
        }
    }

    let preset = CalligraphyPreset::for_style(&dna.id);
    let base_sz = char_boxes.first().map(|b| b.w.max(b.h)).unwrap_or(120.0);
    let dip_plans = plan_calligraphy_dip_schedule(&char_boxes, &preset, base_sz, req.seed);

    let mut missing_chars = Vec::new();
    let mut planned_chars: Vec<PlannedHanziChar> = Vec::with_capacity(char_boxes.len());
    let mut total_strokes = 0usize;
    let mut cursor_time_ms = 0.0f32;
    let mut seen_char_counts: std::collections::HashMap<char, usize> =
        std::collections::HashMap::new();
    let mut consecutive_icq = 0usize;
    let mut prev_group_id: Option<usize> = None;
    // V9.0 A3 势线耦合器状态：记录上一字末笔出锋向量与中轴偏移（造险—破险动态行气）
    let mut prev_col_id: usize = usize::MAX;
    let mut prev_exit_dir: Option<[f32; 2]> = None;
    let mut prev_axis_dx: f32 = 0.0;

    for (ci, cbox) in char_boxes.iter().enumerate() {
        let Some(ch) = cbox.char.chars().next() else {
            continue;
        };
        let script_variant_mode = req
            .script_variant
            .as_deref()
            .unwrap_or("auto")
            .trim()
            .to_ascii_lowercase();
        let lock_traditional = script_variant_mode != "simplified";
        let Some(rec) = lookup_hanzi_record_for_variant(ch, &script_variant_mode) else {
            missing_chars.push(ch.to_string());
            continue;
        };
        if cbox.col != prev_col_id {
            prev_col_id = cbox.col;
            prev_exit_dir = None;
            prev_axis_dx = 0.0;
        }
        // V9.0 A4 重字序号前置：驱动高频重字多变体行书异体表（「重字异形」）
        let char_occ = {
            let entry = seen_char_counts.entry(ch).or_insert(0);
            let cur = *entry;
            *entry += 1;
            cur
        };
        let initial_kinds: Vec<StrokeKind> =
            rec.strokes.iter().map(|s| classify_stroke(s)).collect();
        let allow_fused_bridges = req.enable_intra_char_qiansi.unwrap_or(true);
        let topo_ch = if script_variant_mode == "simplified" {
            crate::script_topology::resolve_variant_char(ch)
        } else {
            crate::script_topology::resolve_orthodox_variant_char(ch)
        };
        let topo = crate::script_topology::apply_script_topology_with_variant(
            topo_ch,
            &script,
            &rec.strokes,
            &rec.comp_slots,
            &initial_kinds,
            allow_fused_bridges,
            char_occ,
            lock_traditional,
        );
        let raw_medians = topo.strokes;
        let comp_slots = topo.comp_slots;
        let bridge_u_ranges_all = topo.bridge_u_ranges;
        let topology_source = topo.source.to_string();
        let structure_kind = rec.structure_kind;

        let kinds: Vec<StrokeKind> = raw_medians.iter().map(|s| classify_stroke(s)).collect();
        // V11.1 识别多折回绕连笔（如行草Z字连横），防止回绕长路径误抢主笔导致重按糊团
        let is_zigzag_compound = |pts: &[[f32; 2]]| -> bool {
            if pts.len() < 4 {
                return false;
            }
            let mut x_reversals = 0usize;
            let mut prev_dx = 0.0f32;
            for w in pts.windows(2) {
                let dx = w[1][0] - w[0][0];
                if dx.abs() > 0.06 {
                    if prev_dx != 0.0 && dx * prev_dx < 0.0 {
                        x_reversals += 1;
                    }
                    prev_dx = dx;
                }
            }
            if x_reversals < 2 {
                return false;
            }
            let x0 = pts.iter().map(|p| p[0]).fold(1.0f32, f32::min);
            let x1 = pts.iter().map(|p| p[0]).fold(0.0f32, f32::max);
            let y0 = pts.iter().map(|p| p[1]).fold(1.0f32, f32::min);
            let y1 = pts.iter().map(|p| p[1]).fold(0.0f32, f32::max);
            (y1 - y0) < (x1 - x0) * 0.85
        };
        // V8.3 & V11.1 识别主笔（戈钩/竖弯钩/长捺优先舒展；左偏旁非捺钩竖画降权防压垮右部；多折连笔不抢主笔）
        let mut primary_idx = 0usize;
        let mut best_score = -1.0f32;
        for (si, s) in raw_medians.iter().enumerate() {
            let base_l = polyline_length(s);
            let mut bonus = match kinds[si] {
                StrokeKind::Na | StrokeKind::Wan => 1.26,
                StrokeKind::Gou => 1.22,
                StrokeKind::Heng if script == "lishu" => 1.28,
                StrokeKind::Shu if script == "lishu" => 0.94,
                StrokeKind::Heng | StrokeKind::Shu => 1.10,
                _ => 0.90,
            };
            if is_zigzag_compound(s) {
                bonus *= 0.55;
            }
            if s.len() >= 4
                && ((s[0][0] - s[s.len() - 1][0]).hypot(s[0][1] - s[s.len() - 1][1]) < 0.28)
            {
                // 封闭框（如「知」右部「口」）严禁抢占主笔导致膨胀失调
                bonus *= 0.42;
            }
            if structure_kind == StructureKind::LeftRight
                && comp_slots.get(si).copied().unwrap_or(255) == 0
                && kinds[si] == StrokeKind::Shu
            {
                bonus *= 0.72;
            }
            let sc = base_l * bonus;
            if sc > best_score {
                best_score = sc;
                primary_idx = si;
            }
        }

        // V8.0 & V9.0 重字必变引擎 + 真迹/推演混排双向校准（taming 规整重心轴倾 / rhythm 注入确定性有机律动）
        let taming_val = req.taming.map(|v| v.clamp(0.0, 1.0)).unwrap_or(0.0);
        let rhythm_val = req.rhythm.map(|v| v.clamp(0.0, 1.0)).unwrap_or(0.0);
        let char_dna: std::borrow::Cow<'_, MasterStyleDNA> = if char_occ == 0
            && taming_val <= 1e-4
            && rhythm_val <= 1e-4
        {
            std::borrow::Cow::Borrowed(&dna)
        } else if char_occ == 0 {
            let mut d = dna.clone();
            if taming_val > 1e-4 {
                let tf = 0.55 * taming_val;
                d.temperament.axis_slant_deg *= 1.0 - tf;
                d.temperament.center_of_gravity_y =
                    d.temperament.center_of_gravity_y * (1.0 - tf) + 0.50 * tf;
                // 双向光学笔重同质化：温和收拢极端粗细差（不改折肩与笔锋构型，拒绝各向同性膨胀）
                let wf = 0.38 * taming_val;
                d.stroke_metrics.heng_weight =
                    (d.stroke_metrics.heng_weight * (1.0 - wf) + 1.0 * wf).clamp(0.62, 1.32);
                d.stroke_metrics.shu_weight =
                    (d.stroke_metrics.shu_weight * (1.0 - wf) + 1.0 * wf).clamp(0.62, 1.32);
            }
            if rhythm_val > 1e-4 {
                let h = req
                    .seed
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    .wrapping_add((ch as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));
                let u1 = ((h & 0xFFFF) as f32 / 65535.0) * 2.0 - 1.0;
                let u2 = (((h >> 16) & 0xFFFF) as f32 / 65535.0) * 2.0 - 1.0;
                let u3 = (((h >> 32) & 0xFFFF) as f32 / 65535.0) * 2.0 - 1.0;
                d.structure.aspect_ratio =
                    (d.structure.aspect_ratio * (1.0 + u1 * 0.055 * rhythm_val)).clamp(0.68, 1.38);
                d.temperament.axis_slant_deg =
                    (d.temperament.axis_slant_deg + u2 * 2.4 * rhythm_val).clamp(-10.0, 10.0);
                d.temperament.center_of_gravity_y =
                    (d.temperament.center_of_gravity_y + u3 * 0.025 * rhythm_val).clamp(0.38, 0.60);
                d.stroke_metrics.heng_weight = (d.stroke_metrics.heng_weight
                    * (1.0 + u2 * 0.05 * rhythm_val))
                    .clamp(0.56, 1.36);
                d.stroke_metrics.shu_weight = (d.stroke_metrics.shu_weight
                    * (1.0 - u3 * 0.05 * rhythm_val))
                    .clamp(0.60, 1.40);
            }
            std::borrow::Cow::Owned(d)
        } else {
            let mut d = dna.clone();
            let h = req
                .seed
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add((ch as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
                .wrapping_add((char_occ as u64).wrapping_mul(0x94D0_49BB_1331_11EB));
            let u1 = ((h & 0xFFFF) as f32 / 65535.0) * 2.0 - 1.0; // -1..1
            let u2 = (((h >> 16) & 0xFFFF) as f32 / 65535.0) * 2.0 - 1.0;
            let u3 = (((h >> 32) & 0xFFFF) as f32 / 65535.0) * 2.0 - 1.0;
            // 交替宽扁/修长体势 + 倾角微变 + 主笔收放变化
            let shape_sign = if char_occ % 2 == 1 { 1.0f32 } else { -1.0f32 };
            d.structure.aspect_ratio = (d.structure.aspect_ratio
                * (1.0 + shape_sign * 0.12 + u1 * 0.05))
                .clamp(0.66, 1.40);
            d.temperament.axis_slant_deg =
                (d.temperament.axis_slant_deg + shape_sign * 3.6 + u2 * 2.4).clamp(-12.0, 12.0);
            d.stroke_metrics.heng_tilt_deg =
                (d.stroke_metrics.heng_tilt_deg + shape_sign * 2.0 + u3 * 2.6).clamp(-3.0, 14.0);
            d.stroke_metrics.primary_stretch = (d.stroke_metrics.primary_stretch
                * (1.0 - shape_sign * 0.12 + u2 * 0.06))
                .clamp(0.88, 1.50);
            if char_occ % 2 == 1 {
                d.brushwork.default_entry = if d.brushwork.default_entry == "cangfeng" {
                    "lufeng".into()
                } else {
                    "cangfeng".into()
                };
            }
            d.brushwork.signature_moves.na_wave_exaggeration =
                (d.brushwork.signature_moves.na_wave_exaggeration * (1.0 + shape_sign * 0.22))
                    .clamp(0.25, 1.55);
            d.stroke_metrics.heng_weight =
                (d.stroke_metrics.heng_weight * (1.0 + u1 * 0.07)).clamp(0.70, 1.38);
            d.stroke_metrics.shu_weight =
                (d.stroke_metrics.shu_weight * (1.0 - u1 * 0.06)).clamp(0.75, 1.42);
            if taming_val > 1e-4 {
                let tf = 0.55 * taming_val;
                d.temperament.axis_slant_deg *= 1.0 - tf;
                d.temperament.center_of_gravity_y =
                    d.temperament.center_of_gravity_y * (1.0 - tf) + 0.50 * tf;
                let wf = 0.38 * taming_val;
                d.stroke_metrics.heng_weight =
                    (d.stroke_metrics.heng_weight * (1.0 - wf) + 1.0 * wf).clamp(0.62, 1.32);
                d.stroke_metrics.shu_weight =
                    (d.stroke_metrics.shu_weight * (1.0 - wf) + 1.0 * wf).clamp(0.62, 1.32);
            }
            std::borrow::Cow::Owned(d)
        };

        let mut morphed = morph_character_strokes(
            ch,
            &raw_medians,
            &comp_slots,
            structure_kind,
            &kinds,
            primary_idx,
            &char_dna,
            &script,
        );
        let radical_style_overrides = apply_harvested_radicals(
            &mut morphed,
            &comp_slots,
            structure_kind,
            &kinds,
            &req.harvested_radicals,
            &script,
        );
        // V11.0 名家四级拆解（L1 33细分笔型 + L2 40核心部首 + L3 视觉平衡/中宫收放/布白防堵死/重心锁）
        let master_model = crate::master_grammar::resolve_master_model(&char_dna.id, &script);
        let fine_kinds = crate::master_grammar::classify_fine_strokes(
            &morphed,
            &kinds,
            &comp_slots,
            structure_kind,
            primary_idx,
            &script,
        );
        let est_stroke_w_norm = 0.088f32;
        let balance_report = crate::master_grammar::solve_character_visual_balance(
            ch,
            &mut morphed,
            &fine_kinds,
            &comp_slots,
            structure_kind,
            primary_idx,
            &master_model,
            &char_dna,
            est_stroke_w_norm,
        );
        if char_occ > 0 {
            // 对重字点画与收尾施加微幅位置/角度错落，杜绝复制粘贴感
            let h = req
                .seed
                .wrapping_add((ch as u64) * 131 + (char_occ as u64) * 977);
            for (si, st_pts) in morphed.iter_mut().enumerate() {
                let sh = h
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(si as u64 * 1442695040888963407);
                let jx = (((sh & 0xFF) as f32 / 255.0) - 0.5) * 0.048;
                let jy = ((((sh >> 8) & 0xFF) as f32 / 255.0) - 0.5) * 0.044;
                let scale_k = if kinds.get(si).copied() == Some(StrokeKind::Dian) {
                    1.35
                } else {
                    0.75
                };
                for p in st_pts.iter_mut() {
                    p[0] = (p[0] + jx * scale_k).clamp(0.03, 0.97);
                    p[1] = (p[1] + jy * scale_k).clamp(0.03, 0.97);
                }
            }
        }
        // V9.0 A2 章法「大小错落」：按名家气势与笔画疏密扩大动态字号范围（简字精悍、繁字舒展）
        let char_sz = cbox.w.max(cbox.h).max(24.0);
        let mut eff_w = cbox.w;
        let mut eff_h = cbox.h;
        if script != "zhuanshu" {
            let sc_cnt = rec.strokes.len();
            let (small_s, big_s) = match dna.id.as_str() {
                "wangduo" | "kuangcao" | "xu_wei" => (0.74f32, 1.24f32),
                "su_shi" | "mi_fu" | "huang_tingjian" | "qi_baishi" => (0.78f32, 1.18f32),
                "erwang" | "zhao_mengfu" | "zheng_banqiao" => (0.81f32, 1.15f32),
                _ if matches!(script.as_str(), "xingshu" | "caoshu") => (0.82f32, 1.14f32),
                _ => (0.90f32, 1.07f32),
            };
            let density_scale = if sc_cnt <= 4 {
                small_s
            } else if sc_cnt <= 6 {
                small_s * 0.5 + 0.5
            } else if sc_cnt >= 10 {
                big_s
            } else {
                1.0
            };
            eff_w = (cbox.w * density_scale).clamp(cbox.w * 0.72, cbox.w * 1.26);
            eff_h = (cbox.h * density_scale).clamp(cbox.h * 0.72, cbox.h * 1.26);
        }
        // V9.0 A3 势线耦合（动态 S 轴摆动 + 造险—破险重心救回 + 上一字末笔出锋带动下字首笔顾盼）
        let sway_amp = if is_fan || script == "zhuanshu" {
            0.0f32
        } else if matches!(dna.id.as_str(), "wangduo" | "kuangcao" | "xu_wei") {
            0.125
        } else if matches!(script.as_str(), "xingshu" | "caoshu") {
            0.085
        } else {
            0.025
        };
        let s_wave = ((cbox.row as f32 * 0.85 + cbox.col as f32 * 1.3 + (req.seed % 17) as f32)
            .sin())
            * sway_amp;
        let momentum_dx = prev_exit_dir
            .map(|d| (d[0] * 0.045 - prev_axis_dx * 0.45).clamp(-0.08, 0.08))
            .unwrap_or(0.0);
        let axis_dx = (s_wave + momentum_dx).clamp(-0.14, 0.14);
        prev_axis_dx = axis_dx;
        let eff_x = (cbox.x + (cbox.w - eff_w) * 0.5 + axis_dx * char_sz)
            .clamp(4.0, (req.canvas_w - eff_w - 4.0).max(4.0));
        let eff_y =
            (cbox.y + (cbox.h - eff_h) * 0.5).clamp(4.0, (req.canvas_h - eff_h - 4.0).max(4.0));

        // 上一字末笔出锋带动本字首笔入锋微势（势断意连的顾盼）
        if script != "zhuanshu" {
            if let (Some(ed), Some(first_st)) = (prev_exit_dir, morphed.first_mut()) {
                if let Some(p0) = first_st.first_mut() {
                    p0[0] = (p0[0] - ed[0] * 0.016).clamp(0.03, 0.97);
                    p0[1] = (p0[1] - ed[1] * 0.012).clamp(0.03, 0.97);
                }
            }
        }

        // V8.1 行书「笔断意连」字内气脉呼应：相邻两笔物理断开时，前笔收锋微向后笔起笔轻指（启下微势，绝不拉假铁丝）
        if script == "xingshu" && morphed.len() >= 2 {
            for si in 0..morphed.len() - 1 {
                if morphed[si].len() >= 2 && !morphed[si + 1].is_empty() {
                    let prev_end = *morphed[si].last().unwrap();
                    let next_start = morphed[si + 1][0];
                    let dx = next_start[0] - prev_end[0];
                    let dy = next_start[1] - prev_end[1];
                    let gap = (dx * dx + dy * dy).sqrt();
                    if gap > 0.04 && gap < 0.34 {
                        let nudge = (0.016f32).min(gap * 0.14);
                        let last = morphed[si].last_mut().unwrap();
                        last[0] = (last[0] + (dx / gap) * nudge).clamp(0.02, 0.98);
                        last[1] = (last[1] + (dy / gap) * nudge).clamp(0.02, 0.98);
                    }
                }
            }
        }
        let step_px = req
            .sample_step_px
            .unwrap_or_else(|| (char_sz / 14.0).clamp(3.0, 18.0));
        // V9.0 A1：中小字号（50-140px）毛笔光学丰腴增益，彻底消除长卷「0.7mm 签字笔感」
        let small_char_fullness = 1.0 + 0.28 * ((150.0 - char_sz) / 100.0).clamp(0.0, 1.0);
        let master_size_boost = match dna.id.as_str() {
            "qi_baishi" | "yan_zhenqing" | "su_shi" | "wangduo" => 1.12,
            "erwang" | "mi_fu" | "huang_tingjian" => 1.06,
            _ => 1.0,
        };
        // 小字号（<28px）动态下放笔宽下限（如 20px 字号允许 1.7px 细锋），避免被硬夹到 3.8px 导致密字糊成黑块
        let min_brush_px = if char_sz < 28.0 {
            (char_sz * 0.085).clamp(1.6, 3.8)
        } else {
            3.8
        };
        let eff_small_fullness = if char_sz < 28.0 && rec.strokes.len() >= 12 {
            1.0
        } else {
            small_char_fullness
        };
        let base_brush_px = (char_sz
            * 0.094
            * eff_small_fullness
            * master_size_boost
            * balance_report.dense_width_scale)
            .clamp(min_brush_px, 48.0);

        let has_rot = cbox.angle_deg.abs() > 0.01;
        let (rot_cos, rot_sin, box_cx, box_cy) = if has_rot {
            let (rs, rc) = cbox.angle_deg.to_radians().sin_cos();
            (rc, rs, eff_x + eff_w * 0.5, eff_y + eff_h * 0.5)
        } else {
            (1.0f32, 0.0f32, 0.0f32, 0.0f32)
        };
        let mut planned_strokes: Vec<PlannedStroke> = Vec::with_capacity(morphed.len());
        for (si, norm_pts) in morphed.iter().enumerate() {
            let kind = kinds[si];
            let is_primary = si == primary_idx;
            let pts_px: Vec<[f32; 2]> = norm_pts
                .iter()
                .map(|p| {
                    let gx = eff_x + p[0] * eff_w;
                    let gy = eff_y + p[1] * eff_h;
                    if cbox.angle_deg.abs() > 0.01 {
                        let dx = gx - box_cx;
                        let dy = gy - box_cy;
                        [
                            box_cx + dx * rot_cos - dy * rot_sin,
                            box_cy + dx * rot_sin + dy * rot_cos,
                        ]
                    } else {
                        [gx, gy]
                    }
                })
                .collect();

            let stroke_start = cursor_time_ms;
            let empty_bridges: &[[f32; 2]] = &[];
            let st_bridges = bridge_u_ranges_all
                .get(si)
                .map(|v| v.as_slice())
                .unwrap_or(empty_bridges);
            // V8.3：左右结构左偏旁（slot 0）中的捺画自动收束为反捺/长点避让右部（「左旁捺画变点」法度），同时保留重字奇次反捺交替
            let is_left_radical_na = structure_kind == StructureKind::LeftRight
                && comp_slots.get(si).copied().unwrap_or(255) == 0
                && kind == StrokeKind::Na
                && !is_primary;
            let fine_k = fine_kinds
                .get(si)
                .copied()
                .unwrap_or(crate::master_grammar::FineStrokeKind::HengShort);
            let is_fan_na = (is_left_radical_na
                || char_occ % 2 == 1
                || fine_k == crate::master_grammar::FineStrokeKind::NaFan)
                && kind == StrokeKind::Na
                && script != "lishu";
            let base_xuanzhen =
                is_xuanzhen_shu(norm_pts, kind, si, morphed.len(), is_primary, &script)
                    || (fine_k == crate::master_grammar::FineStrokeKind::ShuXuanzhen
                        && script != "lishu"
                        && script != "zhuanshu");
            // V12.4 重字长竖收笔交替（如「年年」「中中」悬针与垂露/回锋互参，破除机械重复）
            let is_xuanzhen = if base_xuanzhen
                && char_occ % 2 == 1
                && matches!(script.as_str(), "xingshu" | "caoshu")
            {
                false
            } else {
                base_xuanzhen
            };
            let (pts_3d, stroke_end) = synthesize_3d_stroke(
                &pts_px,
                kind,
                is_primary,
                &char_dna,
                &practice_mode,
                char_sz,
                step_px,
                stroke_start,
                st_bridges,
                is_fan_na,
                is_xuanzhen,
            );
            cursor_time_ms = stroke_end;

            let avg_body_w = ((dna.stroke_metrics.heng_weight + dna.stroke_metrics.shu_weight)
                * 0.5)
                .clamp(0.85, 1.24);
            let weight_mul = match kind {
                StrokeKind::Heng => dna.stroke_metrics.heng_weight,
                StrokeKind::Shu => dna.stroke_metrics.shu_weight,
                StrokeKind::Dian => (1.08 * avg_body_w.max(1.0)).min(1.30),
                _ => avg_body_w,
            };
            // V9.0 A1：拉大主笔与副笔轻重节奏（主笔沉实 1.32-1.42x，副笔轻灵 0.76-0.84x）
            let is_expressive_master = matches!(
                dna.id.as_str(),
                "erwang"
                    | "su_shi"
                    | "yan_zhenqing"
                    | "qi_baishi"
                    | "wangduo"
                    | "mi_fu"
                    | "kuangcao"
                    | "huang_tingjian"
                    | "xu_wei"
                    | "zheng_banqiao"
            );
            let is_left_radical = structure_kind == StructureKind::LeftRight
                && comp_slots.get(si).copied().unwrap_or(255) == 0;
            let role_mul = if script == "zhuanshu" {
                1.0
            } else if is_left_radical {
                // V11.1 左偏旁让右克制：防止「和」等左右结构左旁（禾/木/亻）竖笔过肿压垮右部
                let base_left = if is_primary { 0.92 } else { 0.74 };
                if kind == StrokeKind::Shu {
                    base_left * 0.86
                } else {
                    base_left
                }
            } else if is_primary && !is_zigzag_compound(norm_pts) {
                if is_expressive_master {
                    1.22
                } else {
                    1.18
                }
            } else if is_expressive_master {
                0.78
            } else {
                0.85
            };
            // V12.4 多竖呼吸克制：当字内含 >=2 条竖画（如「徘/非/月/间/门/川/明」），适度收束竖笔防胀成黑香肠
            let shu_count = kinds.iter().filter(|&&k| k == StrokeKind::Shu).count();
            let vert_stack_mul = if kind == StrokeKind::Shu && script != "zhuanshu" {
                if shu_count >= 3 {
                    0.78
                } else if shu_count == 2 {
                    0.85
                } else {
                    1.0
                }
            } else {
                1.0
            };
            let horiz_count = kinds.iter().filter(|&&k| k == StrokeKind::Heng).count();
            let horiz_breath_mul =
                if kind == StrokeKind::Heng && !is_primary && script != "zhuanshu" {
                    if horiz_count >= 4 {
                        0.84
                    } else if horiz_count == 3 {
                        0.90
                    } else {
                        1.0
                    }
                } else {
                    1.0
                };
            let stack_mul = if kind == StrokeKind::Heng {
                balance_report.horiz_stack_scale * horiz_breath_mul
            } else if is_zigzag_compound(norm_pts) {
                0.76
            } else {
                vert_stack_mul
            };
            // 密字减细/简字加粗灰度均衡：9画起平滑渐进收细保白缝（春/暮/寒/露/萧/瑟防糊团），简字(<=4画)微腴防瘦弱
            // 以标准骨架笔画数与当前拓扑笔画数的较大值衡量字形密度，避免行草合笔字（如「春」9画合为4笔）被误判为简字反加粗
            let char_stroke_count = rec.strokes.len().max(fine_kinds.len());
            // 借鉴宣和瘦金 V28.1 & Mogu v21：密画（>=16画）继续平滑减细保内白至 0.74，三画以下极简高频字（之/上/下/三/公）骨力托举至 1.18
            let density_mul: f32 = if char_stroke_count >= 9 {
                (1.0f32 - ((char_stroke_count - 8) as f32 * 0.018).min(0.26)).clamp(0.74, 1.0)
            } else if char_stroke_count <= 3 {
                (1.0f32 + (5 - char_stroke_count) as f32 * 0.048).clamp(1.08, 1.18)
            } else if char_stroke_count == 4 {
                1.05
            } else {
                1.0
            };
            let small_dense_mul: f32 = if char_sz < 28.0 && char_stroke_count >= 12 {
                let small_t = ((28.0 - char_sz) / 14.0).clamp(0.0, 1.0);
                let extra_thin =
                    (0.14 + ((char_stroke_count - 12) as f32 * 0.016).min(0.14)) * small_t;
                (1.0 - extra_thin).clamp(0.68, 1.0)
            } else if char_sz < 24.0 && char_stroke_count >= 8 {
                let small_t = ((24.0 - char_sz) / 10.0).clamp(0.0, 1.0);
                (1.0 - 0.10 * small_t).clamp(0.84, 1.0)
            } else {
                1.0
            };
            let roof_na = script != "zhuanshu" && is_roof_na(&morphed, &kinds, &comp_slots, si);
            let restrained_heng = script != "zhuanshu" && is_restrained_heng(&morphed, &kinds, si);
            let context_restraint_mul = if restrained_heng {
                0.86
            } else if roof_na {
                0.90
            } else {
                1.0
            };
            let rad_ovr = radical_style_overrides.get(si).cloned().unwrap_or_default();
            let rad_weight_mul = if !roof_na && !restrained_heng {
                rad_ovr
                    .width_ratio
                    .map(|wr| 1.0 + (wr.clamp(0.75, 1.30) - 1.0) * 0.55)
                    .unwrap_or(1.0)
            } else {
                1.0
            };
            let raw_mul = weight_mul
                * role_mul
                * stack_mul
                * density_mul
                * small_dense_mul
                * context_restraint_mul
                * rad_weight_mul;
            let min_mul = if small_dense_mul < 0.98 { 0.48 } else { 0.58 };
            // 高密度左偏旁（如 糹/釒/酉/魚/馬，左部 >=5 笔）保细锋瘦身，消除「醒/線/銀」左重右轻
            let left_slot_strokes = if is_left_radical {
                comp_slots.iter().filter(|&&s| s == 0).count()
            } else {
                0
            };
            let dense_left_slim = if is_left_radical && left_slot_strokes >= 5 {
                0.88
            } else {
                1.0
            };
            let combined_mul = if is_left_radical {
                if kind == StrokeKind::Shu {
                    (raw_mul * dense_left_slim).clamp(min_mul, 0.84)
                } else {
                    (raw_mul * dense_left_slim).clamp(min_mul, 0.92)
                }
            } else {
                raw_mul.clamp(min_mul.max(0.50), 1.28)
            };
            let brush_size_px = ((base_brush_px * combined_mul) * 10.0).round() / 10.0;

            let (p_curve, s_curve) = match kind {
                StrokeKind::Heng => ("dun_ti_dun", "slow_fast_slow"),
                StrokeKind::Pie | StrokeKind::Ti => ("heavy_to_light", "accelerate"),
                StrokeKind::Na => ("light_to_heavy", "slow_heavy_end"),
                _ if script == "zhuanshu" => ("flat", "steady"),
                _ => ("dun_ti_dun", "slow_fast_slow"),
            };

            let rad_entry_ovr = rad_ovr.entry;
            let rad_exit_ovr = rad_ovr.exit;
            let base_exit_style = match kind {
                StrokeKind::Na if roof_na => {
                    if script == "lishu"
                        || char_dna.brushwork.default_exit == "yanwei"
                        || char_dna.id == "su_shi"
                    {
                        "huifeng".to_string()
                    } else {
                        "chufeng".to_string()
                    }
                }
                StrokeKind::Na if is_fan_na || char_dna.id == "su_shi" => "huifeng".to_string(),
                StrokeKind::Shu if is_xuanzhen => "chufeng".to_string(),
                // V12.3 苏轼撇画丰腴驻收（保留>=40%末宽，忌鼠尾甩尖）
                StrokeKind::Pie if char_dna.id == "su_shi" => "huifeng".to_string(),
                StrokeKind::Pie | StrokeKind::Ti => "chufeng".to_string(),
                StrokeKind::Heng if restrained_heng => "huifeng".to_string(),
                StrokeKind::Na | StrokeKind::Heng
                    if is_primary
                        && (script == "lishu" || char_dna.brushwork.default_exit == "yanwei") =>
                {
                    "yanwei".to_string()
                }
                // V12.6 隶书「雁不双飞」法度：非主笔的口/折/短横禁止触发燕尾，改以圆润回锋收束
                _ if char_dna.brushwork.default_exit == "yanwei" => "huifeng".to_string(),
                _ => char_dna.brushwork.default_exit.clone(),
            };
            let exit_style = if !roof_na && !restrained_heng {
                rad_exit_ovr.unwrap_or(base_exit_style)
            } else {
                base_exit_style
            };

            // V7.5.1 克制自然的字内牵丝：仅高连带狂草/王铎（>=0.80）或显式开启时才画极细短游丝；常规行书以“笔断意连”为主，绝不拉夸张飞线
            let max_intra_qiansi_dist = if script == "caoshu" || dna.id == "kuangcao" {
                char_sz * 0.30
            } else {
                char_sz * 0.24
            };
            let prev_gap_opt = if si > 0 && dna.brushwork.ligature_tendency >= 0.70 {
                planned_strokes
                    .last()
                    .and_then(|s| s.points.last())
                    .zip(pts_3d.first())
                    .map(|(a, b)| {
                        let dx = b.x - a.x;
                        let dy = b.y - a.y;
                        (a, dx, dy, (dx * dx + dy * dy).sqrt())
                    })
            } else {
                None
            };
            let allow_intra_qiansi = req
                .enable_intra_char_qiansi
                .unwrap_or(dna.brushwork.ligature_tendency >= 0.80);
            let qiansi_from_prev = prev_gap_opt
                .map(|(_, _, dy, dist)| {
                    dist > 2.5 && dist < max_intra_qiansi_dist && dy >= -char_sz * 0.10
                })
                .unwrap_or(false);
            let mut qiansi_bridge_from_prev = Vec::new();
            if qiansi_from_prev && allow_intra_qiansi {
                if let Some((prev_end, dx, dy, dist)) = prev_gap_opt {
                    if dist > 3.5 && dist < max_intra_qiansi_dist && dy >= -char_sz * 0.10 {
                        let steps = 4usize;
                        for k in 0..=steps {
                            let u = k as f32 / steps as f32;
                            let arc = (u * core::f32::consts::PI).sin();
                            let px = prev_end.x + dx * u + dy * 0.045 * arc;
                            let py = prev_end.y + dy * u - dx * 0.045 * arc;
                            qiansi_bridge_from_prev.push(PlannedStrokePoint {
                                x: (px * 100.0).round() / 100.0,
                                y: (py * 100.0).round() / 100.0,
                                z: (0.88 + 0.08 * arc).clamp(0.84, 0.98),
                                pressure: (0.065 - 0.030 * arc).clamp(0.03, 0.075),
                                tilt_x: 0.0,
                                tilt_y: 0.0,
                                roll_deg: prev_end.roll_deg,
                                speed_px_s: 460.0,
                                dwell_ms: 0.0,
                                time_ms: ((prev_end.time_ms + 14.0 * u) * 10.0).round() / 10.0,
                                width_scale: None,
                                width_left: None,
                                width_right: None,
                                nib_angle_deg: None,
                                nib_ar: None,
                                tilt_angle_deg: None,
                            });
                        }
                    }
                }
            }

            let base_entry = if kind == StrokeKind::Dian {
                "lufeng".to_string()
            } else if restrained_heng && char_dna.brushwork.default_entry == "cantou" {
                "cangfeng".to_string()
            } else if char_dna.brushwork.default_entry == "cantou"
                && !(is_primary && matches!(kind, StrokeKind::Heng | StrokeKind::Na))
            {
                // 隶书蚕头仅施于主横/主捺，避免「口/日」短画鼓出大黑球
                "cangfeng".to_string()
            } else {
                char_dna.brushwork.default_entry.clone()
            };
            let resolved_entry = if !restrained_heng {
                rad_entry_ovr.unwrap_or(base_entry)
            } else {
                base_entry
            };
            let connection_style = resolve_connection_style(
                &script,
                dna.brushwork.ligature_tendency,
                !qiansi_bridge_from_prev.is_empty(),
                qiansi_from_prev,
            );
            let key_actions = infer_stroke_brush_actions(
                kind,
                &resolved_entry,
                &exit_style,
                &dna.brushwork.corner_style,
                connection_style,
            );
            planned_strokes.push(PlannedStroke {
                stroke_index: si,
                kind,
                is_primary,
                component_slot: comp_slots.get(si).copied().unwrap_or(255),
                entry_style: resolved_entry,
                exit_style,
                edge_mode: dna.brushwork.default_edge.clone(),
                corner_style: dna.brushwork.corner_style.clone(),
                brush_size_px,
                qiansi_from_prev,
                duration_ms: ((stroke_end - stroke_start) * 10.0).round() / 10.0,
                recommended_pressure_curve: p_curve.into(),
                recommended_speed_curve: s_curve.into(),
                points: pts_3d,
                airborne_to_next: Vec::new(),
                qiansi_bridge_from_prev,
                connection_style,
                key_actions,
            });
        }

        if req.include_airborne && planned_strokes.len() >= 2 {
            for si in 0..planned_strokes.len() - 1 {
                let last_pt = planned_strokes[si].points.last().cloned();
                let next_pt = planned_strokes[si + 1].points.first().cloned();
                if let (Some(a), Some(b)) = (last_pt, next_pt) {
                    let (arc, end_t) = synthesize_airborne_arc(&a, &b, a.time_ms);
                    planned_strokes[si].airborne_to_next = arc;
                    if planned_strokes[si + 1].connection_style == ConnectionStyle::Independent {
                        planned_strokes[si + 1].connection_style = ConnectionStyle::Airborne;
                    }
                    cursor_time_ms = cursor_time_ms.max(end_t);
                }
            }
        }

        let dip_info = dip_plans.get(ci);
        let custom_dip_before = req
            .dip_every_n_chars
            .filter(|&n| n >= 1)
            .map(|n| ci % n == 0);
        total_strokes += planned_strokes.len();
        // V7.3 跨字行气牵丝：默认仅在狂草/王铎（ligature_tendency >= 0.80）显式落墨，二王等行书默认“笔断意连”
        let char_dip_before =
            custom_dip_before.unwrap_or_else(|| dip_info.map_or(cbox.dip_before, |d| d.dip_before));
        let explicit_icq = req.enable_inter_char_qiansi == Some(true);
        let enable_icq = req.enable_inter_char_qiansi.unwrap_or(
            dna.brushwork.ligature_tendency >= 0.80
                || matches!(dna.id.as_str(), "kuangcao" | "wangduo"),
        );
        let mut qiansi_from_prev_char = false;
        let mut inter_char_qiansi = Vec::new();
        // V10.0：蘸墨换气必断笔（无论显式/自动），且连续牵丝最多 2~3 字即自然留白喘气，呈现真正“笔断意连”而非整列铁丝串字
        let max_consec_icq = if matches!(dna.id.as_str(), "kuangcao" | "wangduo") {
            3usize
        } else {
            2usize
        };
        if char_dip_before {
            consecutive_icq = 0;
        } else if enable_icq && consecutive_icq < max_consec_icq {
            if let Some(prev_char) = planned_chars.last() {
                let prev_same_group = prev_group_id.is_none_or(|pg| pg == cbox.group_id);
                let allow_cross_group = dna.id == "kuangcao";
                if prev_char.col == cbox.col && (prev_same_group || allow_cross_group) {
                    if let (Some(prev_end), Some(cur_start)) = (
                        prev_char.strokes.last().and_then(|s| s.points.last()),
                        planned_strokes.first().and_then(|s| s.points.first()),
                    ) {
                        let dx = cur_start.x - prev_end.x;
                        let dy = cur_start.y - prev_end.y;
                        let dist = (dx * dx + dy * dy).sqrt();
                        // 跨字游丝门控：仅顺势短距下行映带，且出锋切向须顺应弦向，严禁跨字硬拉几何铁丝
                        let (max_inter_dist, max_dx, min_dy) =
                            if explicit_icq && dna.id == "kuangcao" {
                                (char_sz * 0.88, char_sz * 0.46, char_sz * 0.03)
                            } else if explicit_icq {
                                (char_sz * 1.20, char_sz * 0.78, -char_sz * 0.08)
                            } else if dna.id == "kuangcao" {
                                (char_sz * 0.76, char_sz * 0.40, char_sz * 0.04)
                            } else {
                                (char_sz * 0.54, char_sz * 0.32, char_sz * 0.05)
                            };
                        let chord = [dx / dist.max(1e-4), dy / dist.max(1e-4)];
                        let raw_out = prev_exit_dir.unwrap_or(chord);
                        let exit_align = raw_out[0] * chord[0] + raw_out[1] * chord[1];
                        if dist > 6.0
                            && dist < max_inter_dist
                            && dy >= min_dy
                            && dx.abs() <= max_dx
                            && (exit_align > 0.22 || explicit_icq || dna.id == "kuangcao")
                        {
                            qiansi_from_prev_char = true;
                            consecutive_icq += 1;
                            let raw_in = planned_strokes
                                .first()
                                .and_then(|s| {
                                    if s.points.len() >= 2 {
                                        let ax = s.points[1].x - s.points[0].x;
                                        let ay = s.points[1].y - s.points[0].y;
                                        let l = (ax * ax + ay * ay).sqrt().max(1e-4);
                                        Some([ax / l, ay / l])
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(chord);
                            let blend_dir = |v: [f32; 2], c: [f32; 2]| -> [f32; 2] {
                                let dot = v[0] * c[0] + v[1] * c[1];
                                let w_c = if dot < 0.25 { 0.78 } else { 0.45 };
                                let bx = v[0] * (1.0 - w_c) + c[0] * w_c;
                                let by = v[1] * (1.0 - w_c) + c[1] * w_c;
                                let bl = (bx * bx + by * by).sqrt().max(1e-4);
                                [bx / bl, by / bl]
                            };
                            let out_dir = blend_dir(raw_out, chord);
                            let in_dir = blend_dir(raw_in, chord);
                            let m_scale = dist * 0.42;
                            let m0 = [out_dir[0] * m_scale, out_dir[1] * m_scale];
                            let m1 = [in_dir[0] * m_scale, in_dir[1] * m_scale];
                            // V12.2 腕势游丝微弧：增加自然手腕摆动 S 形柔弧，杜绝直尺铁丝感
                            let perp = [-chord[1], chord[0]];
                            let bow_sign = if dx >= 0.0 { 1.0f32 } else { -1.0f32 };
                            // 距离 > 0.28 * char_sz 时中段自然空中虚断（z > 1.0 离纸），仅留出锋牵带与入锋映带
                            let break_mid = dist > char_sz * 0.28 && dna.id != "kuangcao";
                            let steps = 6usize;
                            for k in 0..=steps {
                                let u = k as f32 / steps as f32;
                                let u2 = u * u;
                                let u3 = u2 * u;
                                let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
                                let h10 = u3 - 2.0 * u2 + u;
                                let h01 = -2.0 * u3 + 3.0 * u2;
                                let h11 = u3 - u2;
                                let arc = (u * core::f32::consts::PI).sin();
                                let bow = (arc * 0.105) * dist * bow_sign;
                                let px = h00 * prev_end.x
                                    + h10 * m0[0]
                                    + h01 * cur_start.x
                                    + h11 * m1[0]
                                    + perp[0] * bow;
                                let py = h00 * prev_end.y
                                    + h10 * m0[1]
                                    + h01 * cur_start.y
                                    + h11 * m1[1]
                                    + perp[1] * bow;
                                let (qz, qp, qw) = if break_mid && u > 0.30 && u < 0.70 {
                                    (1.06f32, 0.0f32, 0.03f32)
                                } else {
                                    (
                                        (0.92 + 0.07 * arc).clamp(0.90, 0.99),
                                        (0.030 - 0.018 * arc).clamp(0.010, 0.032),
                                        (0.090 - 0.045 * arc).clamp(0.042, 0.092),
                                    )
                                };
                                inter_char_qiansi.push(PlannedStrokePoint {
                                    x: (px * 100.0).round() / 100.0,
                                    y: (py * 100.0).round() / 100.0,
                                    z: qz,
                                    pressure: qp,
                                    tilt_x: 0.0,
                                    tilt_y: 0.0,
                                    roll_deg: prev_end.roll_deg,
                                    speed_px_s: 580.0,
                                    dwell_ms: 0.0,
                                    time_ms: ((prev_end.time_ms + 24.0 * u) * 10.0).round() / 10.0,
                                    width_scale: Some(qw),
                                    width_left: None,
                                    width_right: None,
                                    nib_angle_deg: None,
                                    nib_ar: None,
                                    tilt_angle_deg: None,
                                });
                            }
                        } else {
                            consecutive_icq = 0;
                        }
                    }
                } else {
                    consecutive_icq = 0;
                }
            }
        } else {
            consecutive_icq = 0;
        }

        // 更新本字末笔出锋向量供下一字势线耦合
        prev_exit_dir = planned_strokes.last().and_then(|s| {
            let len = s.points.len();
            if len >= 2 {
                let a = &s.points[len - 2];
                let b = &s.points[len - 1];
                let dx = b.x - a.x;
                let dy = b.y - a.y;
                let l = (dx * dx + dy * dy).sqrt();
                if l > 1e-3 {
                    Some([dx / l, dy / l])
                } else {
                    None
                }
            } else {
                None
            }
        });
        prev_group_id = Some(cbox.group_id);
        planned_chars.push(PlannedHanziChar {
            char: ch.to_string(),
            char_index: ci,
            col: cbox.col,
            row: cbox.row,
            box_rect: [
                (eff_x * 10.0).round() / 10.0,
                (eff_y * 10.0).round() / 10.0,
                (eff_w * 10.0).round() / 10.0,
                (eff_h * 10.0).round() / 10.0,
            ],
            dip_before: custom_dip_before
                .unwrap_or_else(|| dip_info.map_or(cbox.dip_before, |d| d.dip_before)),
            zhuang_ku_phase: if let Some(n) = req.dip_every_n_chars.filter(|&n| n >= 1) {
                let pos = ci % n;
                let is_formal = matches!(script.as_str(), "kaishu" | "lishu" | "zhuanshu");
                if pos == 0 {
                    "rich_nong".to_string()
                } else if n <= 2 {
                    "balanced_run".to_string()
                } else if n == 3 {
                    if pos == 1 || is_formal {
                        "balanced_run".to_string()
                    } else {
                        "thirsty_ke".to_string()
                    }
                } else {
                    let frac = pos as f32 / (n - 1) as f32;
                    if frac < 0.45 {
                        "balanced_run".to_string()
                    } else if frac < 0.80 || is_formal {
                        "thirsty_ke".to_string()
                    } else {
                        "dry_feibai".to_string()
                    }
                }
            } else {
                dip_info
                    .map(|d| d.phase.clone())
                    .unwrap_or_else(|| cbox.zhuang_ku_phase.clone())
            },
            structure_kind,
            topology_source,
            stroke_count: planned_strokes.len(),
            strokes: planned_strokes,
            qiansi_from_prev_char,
            inter_char_qiansi,
        });
        // 字间自然换气停顿
        cursor_time_ms += if practice_mode == "slow_form" {
            240.0
        } else {
            110.0
        };
    }

    // V7.4 落款列单字 3D 骨架规划：篆/隶正文默认以行书小字落款（传统“篆隶正文+行书落款”法度），并支持折扇径向旋转
    let (colo_script, colo_dna): (String, MasterStyleDNA) = if let Some(cs) = req
        .colophon_script
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let lower = cs.to_ascii_lowercase();
        let d = if lower == "xingshu" {
            resolve_master_style_dna("xingshu", Some("erwang"))
        } else {
            resolve_master_style_dna(&lower, None)
        };
        (lower, d)
    } else if script == "zhuanshu" || script == "lishu" {
        (
            "xingshu".to_string(),
            resolve_master_style_dna("xingshu", Some("erwang")),
        )
    } else {
        (script.clone(), dna.clone())
    };
    let mut colophon_characters = Vec::with_capacity(colophon_boxes.len());
    for (ci, cbox) in colophon_boxes.iter().enumerate() {
        let Some(ch) = cbox.char.chars().next() else {
            continue;
        };
        let script_variant_mode = req
            .script_variant
            .as_deref()
            .unwrap_or("auto")
            .trim()
            .to_ascii_lowercase();
        let lock_traditional = script_variant_mode != "simplified";
        let Some(rec) = lookup_hanzi_record_for_variant(ch, &script_variant_mode) else {
            missing_chars.push(ch.to_string());
            continue;
        };
        let init_kinds: Vec<StrokeKind> = rec.strokes.iter().map(|s| classify_stroke(s)).collect();
        let allow_colo_bridges = req.enable_intra_char_qiansi.unwrap_or(true);
        let colo_topo_ch = if script_variant_mode == "simplified" {
            crate::script_topology::resolve_variant_char(ch)
        } else {
            crate::script_topology::resolve_orthodox_variant_char(ch)
        };
        let topo = crate::script_topology::apply_script_topology_with_variant(
            colo_topo_ch,
            &colo_script,
            &rec.strokes,
            &rec.comp_slots,
            &init_kinds,
            allow_colo_bridges,
            0,
            lock_traditional,
        );
        let kinds: Vec<StrokeKind> = topo.strokes.iter().map(|s| classify_stroke(s)).collect();
        let mut p_idx = 0usize;
        let mut best_sc = -1.0f32;
        for (si, st) in topo.strokes.iter().enumerate() {
            let sc = polyline_length(st);
            if sc > best_sc {
                best_sc = sc;
                p_idx = si;
            }
        }
        let colo_occ = {
            let entry = seen_char_counts.entry(ch).or_insert(0);
            let cur = *entry;
            *entry += 1;
            cur
        };
        let mut morphed = morph_character_strokes(
            ch,
            &topo.strokes,
            &topo.comp_slots,
            rec.structure_kind,
            &kinds,
            p_idx,
            &colo_dna,
            &colo_script,
        );
        if colo_occ > 0 {
            let h = req
                .seed
                .wrapping_add((ch as u64) * 193 + (colo_occ as u64) * 619);
            for (si, st_pts) in morphed.iter_mut().enumerate() {
                let sh = h
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(si as u64 * 1442695040888963407);
                let jx = (((sh & 0xFF) as f32 / 255.0) - 0.5) * 0.04;
                let jy = ((((sh >> 8) & 0xFF) as f32 / 255.0) - 0.5) * 0.036;
                for p in st_pts.iter_mut() {
                    p[0] = (p[0] + jx).clamp(0.03, 0.97);
                    p[1] = (p[1] + jy).clamp(0.03, 0.97);
                }
            }
        }
        let csz = cbox.w.max(cbox.h).max(16.0);
        let cstep = (csz / 12.0).clamp(2.5, 14.0);
        let cbrush = (csz * 0.085).clamp(2.8, 28.0);
        let c_has_rot = cbox.angle_deg.abs() > 0.01;
        let (c_rc, c_rs, c_cx, c_cy) = if c_has_rot {
            let (rs, rc) = cbox.angle_deg.to_radians().sin_cos();
            (rc, rs, cbox.x + cbox.w * 0.5, cbox.y + cbox.h * 0.5)
        } else {
            (1.0f32, 0.0f32, 0.0f32, 0.0f32)
        };
        let mut cstrokes = Vec::with_capacity(morphed.len());
        for (si, norm_pts) in morphed.iter().enumerate() {
            let pts_px: Vec<[f32; 2]> = norm_pts
                .iter()
                .map(|p| {
                    let gx = cbox.x + p[0] * cbox.w;
                    let gy = cbox.y + p[1] * cbox.h;
                    if c_has_rot {
                        let dx = gx - c_cx;
                        let dy = gy - c_cy;
                        [c_cx + dx * c_rc - dy * c_rs, c_cy + dx * c_rs + dy * c_rc]
                    } else {
                        [gx, gy]
                    }
                })
                .collect();
            let s0 = cursor_time_ms;
            let empty_bridges: &[[f32; 2]] = &[];
            let st_bridges = topo
                .bridge_u_ranges
                .get(si)
                .map(|v| v.as_slice())
                .unwrap_or(empty_bridges);
            let c_kind = kinds[si];
            let c_is_primary = si == p_idx;
            let c_is_fan_na =
                colo_occ % 2 == 1 && c_kind == StrokeKind::Na && colo_script != "lishu";
            let c_is_xuanzhen = is_xuanzhen_shu(
                norm_pts,
                c_kind,
                si,
                morphed.len(),
                c_is_primary,
                &colo_script,
            );
            let (pts_3d, s1) = synthesize_3d_stroke(
                &pts_px,
                c_kind,
                c_is_primary,
                &colo_dna,
                &practice_mode,
                csz,
                cstep,
                s0,
                st_bridges,
                c_is_fan_na,
                c_is_xuanzhen,
            );
            cursor_time_ms = s1;
            let c_avg_w =
                ((colo_dna.stroke_metrics.heng_weight + colo_dna.stroke_metrics.shu_weight) * 0.5)
                    .clamp(0.85, 1.20);
            let c_w_mul = match c_kind {
                StrokeKind::Heng => colo_dna.stroke_metrics.heng_weight,
                StrokeKind::Shu => colo_dna.stroke_metrics.shu_weight,
                StrokeKind::Dian => (1.06 * c_avg_w.max(1.0)).min(1.26),
                _ => c_avg_w,
            };
            let c_stroke_cnt = rec.strokes.len().max(kinds.len());
            let c_small_dense_mul: f32 = if csz < 28.0 && c_stroke_cnt >= 12 {
                let small_t = ((28.0 - csz) / 14.0).clamp(0.0, 1.0);
                let extra_thin = (0.14 + ((c_stroke_cnt - 12) as f32 * 0.016).min(0.14)) * small_t;
                (1.0 - extra_thin).clamp(0.68, 1.0)
            } else if csz < 24.0 && c_stroke_cnt >= 8 {
                let small_t = ((24.0 - csz) / 10.0).clamp(0.0, 1.0);
                (1.0 - 0.10 * small_t).clamp(0.84, 1.0)
            } else {
                1.0
            };
            let c_brush_px =
                ((cbrush * c_w_mul * c_small_dense_mul * if c_is_primary { 1.10 } else { 0.96 })
                    * 10.0)
                    .round()
                    / 10.0;
            let (c_p_curve, c_s_curve) = match c_kind {
                StrokeKind::Pie | StrokeKind::Ti => ("heavy_to_light", "accelerate"),
                StrokeKind::Na => ("light_to_heavy", "slow_heavy_end"),
                _ => ("dun_ti_dun", "slow_fast_slow"),
            };
            let c_exit_style = match c_kind {
                StrokeKind::Na if c_is_fan_na => "huifeng".to_string(),
                StrokeKind::Shu if c_is_xuanzhen => "chufeng".to_string(),
                StrokeKind::Pie | StrokeKind::Ti => "chufeng".to_string(),
                _ => colo_dna.brushwork.default_exit.clone(),
            };
            let c_entry_style = if c_kind == StrokeKind::Dian {
                "lufeng".to_string()
            } else {
                colo_dna.brushwork.default_entry.clone()
            };
            let c_qiansi = si > 0 && colo_dna.brushwork.ligature_tendency >= 0.65;
            let c_conn = resolve_connection_style(
                &colo_script,
                colo_dna.brushwork.ligature_tendency,
                false,
                c_qiansi,
            );
            let c_actions = infer_stroke_brush_actions(
                c_kind,
                &c_entry_style,
                &c_exit_style,
                &colo_dna.brushwork.corner_style,
                c_conn,
            );
            cstrokes.push(PlannedStroke {
                stroke_index: si,
                kind: c_kind,
                is_primary: c_is_primary,
                component_slot: topo.comp_slots.get(si).copied().unwrap_or(255),
                entry_style: c_entry_style,
                exit_style: c_exit_style,
                edge_mode: colo_dna.brushwork.default_edge.clone(),
                corner_style: colo_dna.brushwork.corner_style.clone(),
                brush_size_px: c_brush_px,
                qiansi_from_prev: c_qiansi,
                duration_ms: ((s1 - s0) * 10.0).round() / 10.0,
                recommended_pressure_curve: c_p_curve.into(),
                recommended_speed_curve: c_s_curve.into(),
                points: pts_3d,
                airborne_to_next: Vec::new(),
                qiansi_bridge_from_prev: Vec::new(),
                connection_style: c_conn,
                key_actions: c_actions,
            });
        }
        total_strokes += cstrokes.len();
        let colo_dip = ci % 6 == 0;
        let colo_phase = if ci % 6 < 3 {
            "rich_nong"
        } else {
            "balanced_run"
        };
        colophon_characters.push(PlannedHanziChar {
            char: ch.to_string(),
            char_index: ci,
            col: cbox.col,
            row: cbox.row,
            box_rect: [
                (cbox.x * 10.0).round() / 10.0,
                (cbox.y * 10.0).round() / 10.0,
                (cbox.w * 10.0).round() / 10.0,
                (cbox.h * 10.0).round() / 10.0,
            ],
            dip_before: colo_dip,
            zhuang_ku_phase: colo_phase.into(),
            structure_kind: rec.structure_kind,
            topology_source: topo.source.to_string(),
            stroke_count: cstrokes.len(),
            strokes: cstrokes,
            qiansi_from_prev_char: false,
            inter_char_qiansi: Vec::new(),
        });
    }

    // [P1-2] 列级墨感与笔粗统一归一化：
    // 当使用收割偏旁原型库与纯 DNA 合成字混排时，消除跨字笔粗、按压力度与倾角断层，使整列如一笔写就
    if !req.harvested_radicals.is_empty() && planned_chars.len() >= 2 {
        harmonize_column_radical_and_dna_chars(&mut planned_chars);
    }

    CalligraphyStrokePlan {
        script,
        master: dna.id.clone(),
        practice_mode,
        style_brief: dna.style_brief.clone(),
        master_dna: dna,
        material,
        total_chars: planned_chars.len(),
        total_strokes,
        total_duration_ms: (cursor_time_ms * 10.0).round() / 10.0,
        missing_chars,
        characters: planned_chars,
        colophon_characters,
        seal_slots,
        punctuation_dots,
        layout_warnings,
    }
}

/// V7.2 可执行临摹自动纠偏参数补丁（可直接传给 `apply_dna_delta` 进入下一轮迭代修正）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SuggestedDnaDelta {
    /// 建议增减的横画扛肩角（度）
    pub heng_tilt_delta_deg: f32,
    /// 建议乘上的起收/转折停顿倍率
    pub pause_emphasis_mul: f32,
    /// 建议增减的提按幅度
    pub press_lift_delta: f32,
    /// 建议增减的字心重心纵坐标偏移
    pub center_of_gravity_delta_y: f32,
    /// 建议增减的中宫松紧
    pub palace_tension_delta: f32,
    /// 建议整体水平平移校正（px）
    pub x_shift_px: f32,
    /// 建议整体垂直平移校正（px）
    pub y_shift_px: f32,
}

/// 临摹四维对比诊断结果（起收笔、转折顿挫、重心与中宫、点画疏密与扛肩 + 自动纠偏补丁）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImitationComparisonReport {
    pub char: String,
    pub master: String,
    /// 起收笔力度与驻锋匹配度 `0..=100`
    pub entry_exit_score: f32,
    /// 转折顿挫与折角节奏匹配度 `0..=100`
    pub corner_turn_score: f32,
    /// 字心重心与中宫松紧匹配度 `0..=100`
    pub gravity_palace_score: f32,
    /// 横斜扛肩与点画比例匹配度 `0..=100`
    pub stroke_balance_score: f32,
    /// 综合临摹相似度 `0..=100`
    pub overall_score: f32,
    /// 可执行修正建议清单
    pub diagnostics: Vec<String>,
    /// V7.2 自动生成的 DNA 纠偏补丁
    #[serde(default)]
    pub suggested_dna_delta: SuggestedDnaDelta,
}

/// 将 Agent 临摹轨迹与名家标准骨架计划对比，定位偏差属于起收笔、转折、重心还是疏密。
pub fn compare_stroke_plan(
    reference: &PlannedHanziChar,
    attempted_strokes: &[Vec<PlannedStrokePoint>],
    master_id: &str,
) -> ImitationComparisonReport {
    let mut diagnostics = Vec::new();
    if reference.strokes.is_empty() || attempted_strokes.is_empty() {
        return ImitationComparisonReport {
            char: reference.char.clone(),
            master: master_id.to_string(),
            entry_exit_score: 0.0,
            corner_turn_score: 0.0,
            gravity_palace_score: 0.0,
            stroke_balance_score: 0.0,
            overall_score: 0.0,
            diagnostics: vec!["缺少有效比对笔画".into()],
            suggested_dna_delta: SuggestedDnaDelta {
                pause_emphasis_mul: 1.0,
                ..Default::default()
            },
        };
    }

    let n = reference.strokes.len().min(attempted_strokes.len());
    if attempted_strokes.len() != reference.strokes.len() {
        diagnostics.push(format!(
            "笔画数不一致：临摹 {} 笔，标准 {} 笔",
            attempted_strokes.len(),
            reference.strokes.len()
        ));
    }

    let mut entry_exit_err = 0.0f32;
    let mut corner_err = 0.0f32;
    let mut heng_tilt_err_sum = 0.0f32;
    let mut heng_signed_err_sum = 0.0f32;
    let mut heng_count = 0usize;
    let mut press_signed_err_sum = 0.0f32;
    let mut dwell_ratio_sum = 0.0f32;
    let mut reversed_count = 0usize;
    let mut endpoint_pos_err_sum = 0.0f32;
    let box_sz_pre = reference.box_rect[2].max(reference.box_rect[3]).max(1.0);

    let mut ref_cx = 0.0f32;
    let mut ref_cy = 0.0f32;
    let mut ref_pts = 0usize;
    let mut att_cx = 0.0f32;
    let mut att_cy = 0.0f32;
    let mut att_pts = 0usize;

    for i in 0..n {
        let rs = &reference.strokes[i];
        let as_ = &attempted_strokes[i];
        if rs.points.len() < 2 || as_.len() < 2 {
            continue;
        }
        let r0 = &rs.points[0];
        let rl = &rs.points[rs.points.len() - 1];
        let a0 = &as_[0];
        let al = &as_[as_.len() - 1];

        // 0. 笔顺方向（倒插笔检测）与起止空间位置偏差
        let rdx = rl.x - r0.x;
        let rdy = rl.y - r0.y;
        let rlen = (rdx * rdx + rdy * rdy).sqrt();
        let adx = al.x - a0.x;
        let ady = al.y - a0.y;
        let alen = (adx * adx + ady * ady).sqrt();
        let mut is_reversed = false;
        if rlen > 4.0 && alen > 4.0 {
            let dot = (rdx * adx + rdy * ady) / (rlen * alen);
            if dot < -0.35 {
                is_reversed = true;
                reversed_count += 1;
                diagnostics.push(format!(
                    "第 {} 笔存在倒插笔/行笔方向相反（请核对起收笔方向与笔顺）",
                    i + 1
                ));
            }
        }
        let d_start = ((r0.x - a0.x).powi(2) + (r0.y - a0.y).powi(2)).sqrt() / box_sz_pre;
        let d_end = ((rl.x - al.x).powi(2) + (rl.y - al.y).powi(2)).sqrt() / box_sz_pre;
        endpoint_pos_err_sum += (d_start + d_end) * 0.5;

        // 判断本笔是否为纯 2D 坐标输入（未显式传压感/停顿遥测，使用 2D 默认合成值）
        let is_2d_only =
            (a0.speed_px_s - 220.0).abs() < 1e-3 && (al.speed_px_s - 220.0).abs() < 1e-3;
        let dyn_w = if is_2d_only { 0.15 } else { 1.0 };

        // 1. 起收笔力度、停顿与空间起止偏差（取起笔切锋肩峰与收笔尾峰，适配真实切锋入笔包络）
        let entry_k_r = (rs.points.len() / 5).clamp(1, rs.points.len());
        let entry_k_a = (as_.len() / 5).clamp(1, as_.len());
        let r_entry_p = rs.points[..entry_k_r]
            .iter()
            .map(|p| p.pressure)
            .fold(r0.pressure, f32::max);
        let a_entry_p = as_[..entry_k_a]
            .iter()
            .map(|p| p.pressure)
            .fold(a0.pressure, f32::max);
        let r_exit_p = rs.points[rs.points.len().saturating_sub(entry_k_r)..]
            .iter()
            .map(|p| p.pressure)
            .fold(rl.pressure, f32::max);
        let a_exit_p = as_[as_.len().saturating_sub(entry_k_a)..]
            .iter()
            .map(|p| p.pressure)
            .fold(al.pressure, f32::max);
        let r_mean_p =
            rs.points.iter().map(|p| p.pressure).sum::<f32>() / rs.points.len().max(1) as f32;
        let a_mean_p = as_.iter().map(|p| p.pressure).sum::<f32>() / as_.len().max(1) as f32;
        let p_diff = ((r_entry_p - a_entry_p).abs()
            + (r_exit_p - a_exit_p).abs()
            + (r_mean_p - a_mean_p).abs() * 0.85)
            * dyn_w;
        let r_entry_d = rs.points[..entry_k_r]
            .iter()
            .map(|p| p.dwell_ms)
            .fold(r0.dwell_ms, f32::max);
        let a_entry_d = as_[..entry_k_a]
            .iter()
            .map(|p| p.dwell_ms)
            .fold(a0.dwell_ms, f32::max);
        let r_exit_d = rs.points[rs.points.len().saturating_sub(entry_k_r)..]
            .iter()
            .map(|p| p.dwell_ms)
            .fold(rl.dwell_ms, f32::max);
        let a_exit_d = as_[as_.len().saturating_sub(entry_k_a)..]
            .iter()
            .map(|p| p.dwell_ms)
            .fold(al.dwell_ms, f32::max);
        let d_diff = (((r_entry_d - a_entry_d).abs() + (r_exit_d - a_exit_d).abs()) / 95.0) * dyn_w;
        let pos_pen = ((d_start + d_end) * 0.65).min(1.0);
        let rev_pen = if is_reversed { 0.85 } else { 0.0 };
        entry_exit_err += (p_diff * 0.58 + d_diff * 0.32 + pos_pen * 0.55 + rev_pen).min(1.6);
        press_signed_err_sum += (r0.pressure - a0.pressure) + (rl.pressure - al.pressure);
        dwell_ratio_sum += (r0.dwell_ms + rl.dwell_ms + 10.0) / (a0.dwell_ms + al.dwell_ms + 10.0);

        // 2. 转折/中段最大顿笔差异
        let r_max_dwell = rs
            .points
            .iter()
            .skip(1)
            .take(rs.points.len().saturating_sub(2))
            .map(|p| p.dwell_ms)
            .fold(0.0f32, f32::max);
        let a_max_dwell = as_
            .iter()
            .skip(1)
            .take(as_.len().saturating_sub(2))
            .map(|p| p.dwell_ms)
            .fold(0.0f32, f32::max);
        corner_err +=
            (((r_max_dwell - a_max_dwell).abs() / 80.0) * dyn_w + pos_pen * 0.35).min(1.5);

        // 3. 横画扛肩角度对比
        if rs.kind == StrokeKind::Heng {
            let r_ang = (rl.y - r0.y).atan2(rl.x - r0.x).to_degrees();
            let a_ang = (al.y - a0.y).atan2(al.x - a0.x).to_degrees();
            let diff = r_ang - a_ang;
            heng_tilt_err_sum += diff.abs();
            heng_signed_err_sum += diff;
            heng_count += 1;
        }

        for p in &rs.points {
            ref_cx += p.x;
            ref_cy += p.y;
            ref_pts += 1;
        }
        for p in as_ {
            att_cx += p.x;
            att_cy += p.y;
            att_pts += 1;
        }
    }

    let box_sz = reference.box_rect[2].max(reference.box_rect[3]).max(1.0);
    let cg_err_norm = if ref_pts > 0 && att_pts > 0 {
        ref_cx /= ref_pts as f32;
        ref_cy /= ref_pts as f32;
        att_cx /= att_pts as f32;
        att_cy /= att_pts as f32;
        ((ref_cx - att_cx).powi(2) + (ref_cy - att_cy).powi(2)).sqrt() / box_sz
    } else {
        1.0
    };

    let nf = n.max(1) as f32;
    let entry_exit_score = (100.0 * (1.0 - (entry_exit_err / nf) * 0.85)).clamp(0.0, 100.0);
    let corner_turn_score = (100.0 * (1.0 - (corner_err / nf) * 0.80)).clamp(0.0, 100.0);
    let gravity_palace_score = (100.0 * (1.0 - cg_err_norm * 3.8)).clamp(0.0, 100.0);
    let mean_heng_err = if heng_count > 0 {
        heng_tilt_err_sum / heng_count as f32
    } else {
        0.0
    };
    let stroke_balance_score = (100.0 * (1.0 - mean_heng_err / 18.0)).clamp(0.0, 100.0);
    let rev_ratio = reversed_count as f32 / nf;
    let endpoint_score_pen = ((endpoint_pos_err_sum / nf) * 35.0).min(30.0);
    let overall_score = (entry_exit_score * 0.30
        + corner_turn_score * 0.25
        + gravity_palace_score * 0.25
        + stroke_balance_score * 0.20
        - rev_ratio * 38.0
        - endpoint_score_pen * 0.25)
        .clamp(0.0, 100.0);

    if entry_exit_score < 78.0 {
        diagnostics.push("起收笔偏差较大：请检查起笔藏/露锋按压力度与收笔驻锋停顿".into());
    }
    if corner_turn_score < 78.0 {
        diagnostics.push("转折节奏不足：折角处建议强化提按顿挫与停顿时长".into());
    }
    if gravity_palace_score < 80.0 {
        diagnostics.push(format!(
            "字心重心偏移约 {:.1}%：请校准中宫松紧与整体重心位置",
            cg_err_norm * 100.0
        ));
    }
    if heng_count > 0 && mean_heng_err > 3.0 {
        diagnostics.push(format!(
            "横画扛肩倾角平均偏差 {:.1}°：请按该名家横斜规律微调",
            mean_heng_err
        ));
    }
    if diagnostics.is_empty() {
        diagnostics.push("形神契合度良好：起收、转折、重心与横斜均符合目标名家特征".into());
    }

    let mean_signed_heng = if heng_count > 0 {
        // Y-down 角度负向对应扛肩正向，故取反
        -(heng_signed_err_sum / heng_count as f32)
    } else {
        0.0
    };
    let suggested_dna_delta = SuggestedDnaDelta {
        heng_tilt_delta_deg: (mean_signed_heng.clamp(-8.0, 8.0) * 10.0).round() / 10.0,
        pause_emphasis_mul: ((dwell_ratio_sum / nf).clamp(0.65, 1.65) * 100.0).round() / 100.0,
        press_lift_delta: ((press_signed_err_sum / (nf * 2.0)).clamp(-0.35, 0.35) * 100.0).round()
            / 100.0,
        center_of_gravity_delta_y: (((ref_cy - att_cy) / box_sz).clamp(-0.15, 0.15) * 1000.0)
            .round()
            / 1000.0,
        palace_tension_delta: 0.0,
        x_shift_px: ((ref_cx - att_cx) * 10.0).round() / 10.0,
        y_shift_px: ((ref_cy - att_cy) * 10.0).round() / 10.0,
    };

    ImitationComparisonReport {
        char: reference.char.clone(),
        master: master_id.to_string(),
        entry_exit_score: (entry_exit_score * 10.0).round() / 10.0,
        corner_turn_score: (corner_turn_score * 10.0).round() / 10.0,
        gravity_palace_score: (gravity_palace_score * 10.0).round() / 10.0,
        stroke_balance_score: (stroke_balance_score * 10.0).round() / 10.0,
        overall_score: (overall_score * 10.0).round() / 10.0,
        diagnostics,
        suggested_dna_delta,
    }
}

/// V7.2 将临摹比对产生的 `SuggestedDnaDelta` 纠偏补丁应用到 `MasterStyleDNA`，实现“写→比→改→再写”自迭代闭环。
pub fn apply_dna_delta(base: &MasterStyleDNA, delta: &SuggestedDnaDelta) -> MasterStyleDNA {
    let mut out = base.clone();
    out.stroke_metrics.heng_tilt_deg =
        (out.stroke_metrics.heng_tilt_deg + delta.heng_tilt_delta_deg).clamp(-8.0, 14.0);
    let pm = if delta.pause_emphasis_mul > 0.01 {
        delta.pause_emphasis_mul
    } else {
        1.0
    };
    out.brushwork.pause_emphasis = (out.brushwork.pause_emphasis * pm).clamp(0.45, 2.2);
    out.brushwork.press_lift_amp =
        (out.brushwork.press_lift_amp + delta.press_lift_delta).clamp(0.10, 1.0);
    out.temperament.center_of_gravity_y =
        (out.temperament.center_of_gravity_y + delta.center_of_gravity_delta_y).clamp(0.36, 0.58);
    out.temperament.palace_tension =
        (out.temperament.palace_tension + delta.palace_tension_delta).clamp(-1.0, 1.0);
    out
}

/// V7.2 多名家风格 DNA 加权混合插值（如 `[("erwang", 0.7), ("yanti", 0.3)]`）。
pub fn blend_master_dna(weights: &[(&str, f32)], custom_id: Option<&str>) -> MasterStyleDNA {
    if weights.is_empty() {
        return resolve_master_style_dna("kaishu", None);
    }
    let mut sum_w = 0.0f32;
    let mut resolved = Vec::with_capacity(weights.len());
    for &(name, w) in weights {
        let cw = w.max(0.0);
        if cw > 1e-5 {
            resolved.push((resolve_master_style_dna(name, Some(name)), cw));
            sum_w += cw;
        }
    }
    if resolved.is_empty() || sum_w <= 1e-5 {
        return resolve_master_style_dna("kaishu", None);
    }
    // 离散类别特征继承权重最高的主名家
    let primary_idx = resolved
        .iter()
        .enumerate()
        .max_by(|a, b| {
            a.1 .1
                .partial_cmp(&b.1 .1)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
        .unwrap_or(0);
    let mut out = resolved[primary_idx].0.clone();

    let mut bei_tie = 0.0f32;
    let mut cg_y = 0.0f32;
    let mut axis_slant = 0.0f32;
    let mut palace = 0.0f32;
    let mut press_amp = 0.0f32;
    let mut tempo = 0.0f32;
    let mut pause = 0.0f32;
    let mut lig = 0.0f32;
    let mut dry = 0.0f32;
    let mut heng_hook = 0.0f32;
    let mut na_wave = 0.0f32;
    let mut gou_ang = 0.0f32;
    let mut gou_sz = 0.0f32;
    let mut pie_c = 0.0f32;
    let mut heng_tilt = 0.0f32;
    let mut heng_w = 0.0f32;
    let mut shu_w = 0.0f32;
    let mut shu_bow = 0.0f32;
    let mut p_stretch = 0.0f32;
    let mut s_simp = 0.0f32;
    let mut gap = 0.0f32;
    let mut aspect = 0.0f32;
    let mut lr = 0.0f32;
    let mut tb = 0.0f32;
    let mut even = 0.0f32;
    let mut para = 0.0f32;
    let mut sway = 0.0f32;
    let mut svar = 0.0f32;
    let mut dip_int = 0.0f32;
    let mut wl = 0.0f32;
    let mut ti = 0.0f32;
    let mut bi = 0.0f32;

    let mut label_parts = Vec::with_capacity(resolved.len());
    for (dna, w) in &resolved {
        let wn = *w / sum_w;
        label_parts.push(format!("{} {:.0}%", dna.display_name, wn * 100.0));
        bei_tie += dna.temperament.bei_tie_bias * wn;
        cg_y += dna.temperament.center_of_gravity_y * wn;
        axis_slant += dna.temperament.axis_slant_deg * wn;
        palace += dna.temperament.palace_tension * wn;
        press_amp += dna.brushwork.press_lift_amp * wn;
        tempo += dna.brushwork.tempo_scale * wn;
        pause += dna.brushwork.pause_emphasis * wn;
        lig += dna.brushwork.ligature_tendency * wn;
        dry += dna.brushwork.dry_contrast * wn;
        heng_hook += dna.brushwork.signature_moves.heng_entry_hook * wn;
        na_wave += dna.brushwork.signature_moves.na_wave_exaggeration * wn;
        gou_ang += dna.brushwork.signature_moves.gou_kick_angle_deg * wn;
        gou_sz += dna.brushwork.signature_moves.gou_size_ratio * wn;
        pie_c += dna.brushwork.signature_moves.pie_curvature * wn;
        heng_tilt += dna.stroke_metrics.heng_tilt_deg * wn;
        heng_w += dna.stroke_metrics.heng_weight * wn;
        shu_w += dna.stroke_metrics.shu_weight * wn;
        shu_bow += dna.stroke_metrics.shu_bow_curvature * wn;
        p_stretch += dna.stroke_metrics.primary_stretch * wn;
        s_simp += dna.stroke_metrics.secondary_simplify * wn;
        gap += dna.stroke_metrics.stroke_gap_bias * wn;
        aspect += dna.structure.aspect_ratio * wn;
        lr += dna.structure.lr_balance * wn;
        tb += dna.structure.tb_stagger_x * wn;
        even += dna.structure.spacing_evenness * wn;
        para += dna.structure.vertical_parallelism * wn;
        sway += dna.composition.col_sway_amp * wn;
        svar += dna.composition.char_scale_variance * wn;
        dip_int += f32::from(dna.composition.dip_interval_chars) * wn;
        wl += dna.default_material.water_load * wn;
        ti += dna.default_material.tip_ink * wn;
        bi += dna.default_material.belly_ink * wn;
    }

    out.id = custom_id
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("blend_{}", out.id));
    out.display_name = format!("融合书风（{}）", label_parts.join(" + "));
    out.temperament.bei_tie_bias = bei_tie;
    out.temperament.center_of_gravity_y = cg_y;
    out.temperament.axis_slant_deg = axis_slant;
    out.temperament.palace_tension = palace;
    out.brushwork.press_lift_amp = press_amp;
    out.brushwork.tempo_scale = tempo;
    out.brushwork.pause_emphasis = pause;
    out.brushwork.ligature_tendency = lig;
    out.brushwork.dry_contrast = dry;
    out.brushwork.signature_moves.heng_entry_hook = heng_hook;
    out.brushwork.signature_moves.na_wave_exaggeration = na_wave;
    out.brushwork.signature_moves.gou_kick_angle_deg = gou_ang;
    out.brushwork.signature_moves.gou_size_ratio = gou_sz;
    out.brushwork.signature_moves.pie_curvature = pie_c;
    out.stroke_metrics.heng_tilt_deg = heng_tilt;
    out.stroke_metrics.heng_weight = heng_w;
    out.stroke_metrics.shu_weight = shu_w;
    out.stroke_metrics.shu_bow_curvature = shu_bow;
    out.stroke_metrics.primary_stretch = p_stretch;
    out.stroke_metrics.secondary_simplify = s_simp;
    out.stroke_metrics.stroke_gap_bias = gap;
    out.structure.aspect_ratio = aspect;
    out.structure.lr_balance = lr;
    out.structure.tb_stagger_x = tb;
    out.structure.spacing_evenness = even;
    out.structure.vertical_parallelism = para;
    out.composition.col_sway_amp = sway;
    out.composition.char_scale_variance = svar;
    out.composition.dip_interval_chars = dip_int.round().clamp(1.0, 12.0) as u8;
    out.default_material.water_load = wl;
    out.default_material.tip_ink = ti;
    out.default_material.belly_ink = bi;
    out.style_brief = vec![
        format!("融合取法：{}", label_parts.join(" + ")),
        format!(
            "量化特征：横扛肩 {:+.1}°、高宽比 {:.2}、中宫 {:+.2}、提按幅度 {:.2}",
            heng_tilt, aspect, palace, press_amp
        ),
    ];
    out
}

/// V7.2 从一组代表字（建议 5–20 字）的实测书写轨迹反向抽取可复用的自定义 `MasterStyleDNA`。
pub fn extract_master_dna(
    samples: &[(String, Vec<Vec<PlannedStrokePoint>>)],
    display_name: &str,
) -> MasterStyleDNA {
    let mut out = resolve_master_style_dna("kaishu", None);
    out.id = "custom_extracted".into();
    out.display_name = if display_name.trim().is_empty() {
        "自定义抽取书风".into()
    } else {
        display_name.trim().to_string()
    };

    if samples.is_empty() {
        return out;
    }

    let mut heng_tilts = Vec::new();
    let mut pressures = Vec::new();
    let mut dwells = Vec::new();
    let mut speeds = Vec::new();
    let mut aspects = Vec::new();
    let mut cg_ys = Vec::new();
    let mut radii = Vec::new();

    for (_ch, strokes) in samples {
        let mut x0 = f32::INFINITY;
        let mut y0 = f32::INFINITY;
        let mut x1 = f32::NEG_INFINITY;
        let mut y1 = f32::NEG_INFINITY;
        let mut sum_y = 0.0f32;
        let mut pt_n = 0usize;

        for st in strokes {
            for p in st {
                x0 = x0.min(p.x);
                y0 = y0.min(p.y);
                x1 = x1.max(p.x);
                y1 = y1.max(p.y);
                sum_y += p.y;
                pt_n += 1;
                if p.pressure > 0.01 {
                    pressures.push(p.pressure);
                }
                if p.dwell_ms > 0.0 {
                    dwells.push(p.dwell_ms);
                }
                if p.speed_px_s > 1.0 {
                    speeds.push(p.speed_px_s);
                }
            }
            if st.len() >= 2 {
                let a = &st[0];
                let b = &st[st.len() - 1];
                let dx = b.x - a.x;
                let dy = b.y - a.y;
                if dx > 8.0 && dy.abs() < dx * 0.45 {
                    // Y-down：右上扬为负 dy，故扛肩角取 -atan2
                    heng_tilts.push((-dy).atan2(dx).to_degrees());
                }
            }
        }
        let bw = (x1 - x0).max(1.0);
        let bh = (y1 - y0).max(1.0);
        if pt_n > 0 {
            aspects.push((bh / bw).clamp(0.68, 1.42));
            cg_ys.push(((sum_y / pt_n as f32 - y0) / bh).clamp(0.38, 0.58));
            let cx = (x0 + x1) * 0.5;
            let cy = (y0 + y1) * 0.5;
            let norm = bw.max(bh).max(1.0);
            for st in strokes {
                for p in st {
                    let r = ((p.x - cx).powi(2) + (p.y - cy).powi(2)).sqrt() / norm;
                    radii.push(r);
                }
            }
        }
    }

    if !heng_tilts.is_empty() {
        let mean_t = heng_tilts.iter().sum::<f32>() / heng_tilts.len() as f32;
        out.stroke_metrics.heng_tilt_deg = (mean_t.clamp(-6.0, 12.0) * 10.0).round() / 10.0;
    }
    if pressures.len() >= 4 {
        pressures.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let p10 = pressures[pressures.len() / 10];
        let p90 = pressures[(pressures.len() * 9) / 10];
        out.brushwork.press_lift_amp = ((p90 - p10) * 1.45).clamp(0.15, 0.98);
    }
    if !dwells.is_empty() {
        let mean_d = dwells.iter().sum::<f32>() / dwells.len() as f32;
        out.brushwork.pause_emphasis = (mean_d / 40.0).clamp(0.55, 1.95);
    }
    if !speeds.is_empty() {
        let mean_s = speeds.iter().sum::<f32>() / speeds.len() as f32;
        out.brushwork.tempo_scale = (mean_s / 210.0).clamp(0.60, 1.65);
    }
    if !aspects.is_empty() {
        out.structure.aspect_ratio =
            ((aspects.iter().sum::<f32>() / aspects.len() as f32) * 100.0).round() / 100.0;
    }
    if !cg_ys.is_empty() {
        out.temperament.center_of_gravity_y =
            ((cg_ys.iter().sum::<f32>() / cg_ys.len() as f32) * 1000.0).round() / 1000.0;
    }
    if !radii.is_empty() {
        let mean_r = radii.iter().sum::<f32>() / radii.len() as f32;
        // 常规字心平均半径约 0.28；小于此偏紧收，大于此偏外拓
        out.temperament.palace_tension = ((mean_r - 0.28) * 5.0).clamp(-0.95, 0.95);
    }
    out.style_brief = vec![
        format!("样本抽取：基于 {} 个代表字实测轨迹反推", samples.len()),
        format!(
            "核心特征：横扛肩 {:+.1}°、高宽比 {:.2}、重心 {:.2}、中宫 {:+.2}、提按幅度 {:.2}",
            out.stroke_metrics.heng_tilt_deg,
            out.structure.aspect_ratio,
            out.temperament.center_of_gravity_y,
            out.temperament.palace_tension,
            out.brushwork.press_lift_amp
        ),
    ];
    out
}

/// V7.2.1 兼容解析 `compare_strokes` 三种常见输入格式：
/// 1. 坐标数组 `[[x, y], ...]` 或 `[[x, y, pressure], ...]`；
/// 2. 局部对象 `[{"x": ..., "y": ..., "pressure"?: ..., "dwell_ms"?: ...}, ...]`；
/// 3. 完整 `PlannedStrokePoint` 对象数组。
///
/// 缺失的 `pressure/z/time_ms/dwell_ms` 自动按弧长与默认起收曲线补齐。
pub fn parse_attempted_strokes_flexible(
    arr: &[serde_json::Value],
) -> Result<Vec<Vec<PlannedStrokePoint>>, String> {
    let mut out = Vec::with_capacity(arr.len());
    for (si, st_val) in arr.iter().enumerate() {
        let Some(pts_arr) = st_val.as_array() else {
            return Err(format!(
                r#"compare_strokes[{}] 必须是点数组（支持 [[x,y],...]、[{{"x":..,"y":..}},...] 或 PlannedStrokePoint 数组）"#,
                si
            ));
        };
        if pts_arr.len() < 2 {
            continue;
        }
        let n = pts_arr.len();
        let mut pts = Vec::with_capacity(n);
        let mut cur_t = 0.0f32;
        for (pi, item) in pts_arr.iter().enumerate() {
            let u = pi as f32 / (n - 1).max(1) as f32;
            let def_pressure = if pi == 0 || pi + 1 == n {
                0.78
            } else {
                0.68 - 0.10 * (u * core::f32::consts::PI).sin()
            };
            let def_dwell = if pi == 0 {
                28.0
            } else if pi + 1 == n {
                22.0
            } else {
                0.0
            };
            if let Ok(full) = serde_json::from_value::<PlannedStrokePoint>(item.clone()) {
                pts.push(full);
            } else if let Some(a) = item.as_array() {
                if a.len() < 2 {
                    continue;
                }
                let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64()) else {
                    continue;
                };
                let pressure = a
                    .get(2)
                    .and_then(serde_json::Value::as_f64)
                    .map(|v| v as f32)
                    .unwrap_or(def_pressure)
                    .clamp(0.0, 1.0);
                let z = (1.0 - pressure).clamp(0.0, 1.0);
                if let Some(prev) = pts.last() {
                    let dist = ((x as f32 - prev.x).powi(2) + (y as f32 - prev.y).powi(2)).sqrt();
                    cur_t += (dist / 0.22).max(4.0);
                }
                pts.push(PlannedStrokePoint {
                    x: x as f32,
                    y: y as f32,
                    z,
                    pressure,
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    roll_deg: 0.0,
                    speed_px_s: 220.0,
                    dwell_ms: def_dwell,
                    time_ms: cur_t,
                    width_scale: None,
                    width_left: None,
                    width_right: None,
                    nib_angle_deg: None,
                    nib_ar: None,
                    tilt_angle_deg: None,
                });
            } else if let Some(obj) = item.as_object() {
                let (Some(x), Some(y)) = (
                    obj.get("x").and_then(serde_json::Value::as_f64),
                    obj.get("y").and_then(serde_json::Value::as_f64),
                ) else {
                    continue;
                };
                let pressure = obj
                    .get("pressure")
                    .or_else(|| obj.get("p"))
                    .and_then(serde_json::Value::as_f64)
                    .map(|v| v as f32)
                    .unwrap_or(def_pressure)
                    .clamp(0.0, 1.0);
                let z = obj
                    .get("z")
                    .and_then(serde_json::Value::as_f64)
                    .map(|v| v as f32)
                    .unwrap_or_else(|| (1.0 - pressure).clamp(0.0, 1.0));
                let dwell_ms = obj
                    .get("dwell_ms")
                    .and_then(serde_json::Value::as_f64)
                    .map(|v| v as f32)
                    .unwrap_or(def_dwell);
                if let Some(prev) = pts.last() {
                    let dist = ((x as f32 - prev.x).powi(2) + (y as f32 - prev.y).powi(2)).sqrt();
                    cur_t += (dist / 0.22).max(4.0);
                }
                let time_ms = obj
                    .get("time_ms")
                    .and_then(serde_json::Value::as_f64)
                    .map(|v| v as f32)
                    .unwrap_or(cur_t);
                pts.push(PlannedStrokePoint {
                    x: x as f32,
                    y: y as f32,
                    z,
                    pressure,
                    tilt_x: obj
                        .get("tilt_x")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.0) as f32,
                    tilt_y: obj
                        .get("tilt_y")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.0) as f32,
                    roll_deg: obj
                        .get("roll_deg")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.0) as f32,
                    speed_px_s: obj
                        .get("speed_px_s")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(220.0) as f32,
                    dwell_ms,
                    time_ms,
                    width_scale: obj
                        .get("width_scale")
                        .and_then(serde_json::Value::as_f64)
                        .map(|v| v as f32),
                    width_left: obj
                        .get("width_left")
                        .and_then(serde_json::Value::as_f64)
                        .map(|v| v as f32),
                    width_right: obj
                        .get("width_right")
                        .and_then(serde_json::Value::as_f64)
                        .map(|v| v as f32),
                    nib_angle_deg: obj
                        .get("nib_angle_deg")
                        .and_then(serde_json::Value::as_f64)
                        .map(|v| v as f32),
                    nib_ar: obj
                        .get("nib_ar")
                        .and_then(serde_json::Value::as_f64)
                        .map(|v| v as f32),
                    tilt_angle_deg: obj
                        .get("tilt_angle_deg")
                        .and_then(serde_json::Value::as_f64)
                        .map(|v| v as f32),
                });
            }
        }
        // 若为纯 2D 坐标输入（中段均无显式 dwell_ms），按几何折角自动补齐转折顿笔时长
        if pts.len() >= 3 && pts[1..pts.len() - 1].iter().all(|pt| pt.dwell_ms <= 0.01) {
            for k in 1..pts.len() - 1 {
                let v1x = pts[k].x - pts[k - 1].x;
                let v1y = pts[k].y - pts[k - 1].y;
                let v2x = pts[k + 1].x - pts[k].x;
                let v2y = pts[k + 1].y - pts[k].y;
                let l1 = (v1x * v1x + v1y * v1y).sqrt();
                let l2 = (v2x * v2x + v2y * v2y).sqrt();
                if l1 > 1.0 && l2 > 1.0 {
                    let cos_a = ((v1x * v2x + v1y * v2y) / (l1 * l2)).clamp(-1.0, 1.0);
                    let turn_deg = cos_a.acos().to_degrees();
                    if turn_deg > 35.0 {
                        pts[k].dwell_ms = (turn_deg * 0.72).clamp(24.0, 72.0);
                        pts[k].pressure = pts[k].pressure.max(0.84);
                    }
                }
            }
        }
        if pts.len() >= 2 {
            out.push(pts);
        }
    }
    if out.is_empty() && !arr.is_empty() {
        return Err(
            r#"compare_strokes 未解析出有效笔画：每笔需至少包含 2 个点（格式 [[x,y],...] 或 [{"x":..,"y":..},...]）"#
                .to_string(),
        );
    }
    Ok(out)
}

/// V7.5 P1-3：参考字帖图层墨脊弹性对齐（Prior-Guided Snapping）诊断报告。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReferenceSnapReport {
    pub snapped_points: usize,
    pub total_points: usize,
    pub mean_shift_px: f32,
    pub alignment_confidence: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_bbox: Option<[f32; 4]>,
}

/// V11.0 基于 Otsu 自适应去背提取墨迹能量场（自动兼容白底黑字与黑底白字石刻碑帖）。
pub fn extract_ink_energy_otsu(
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    stride: usize,
) -> (usize, usize, Vec<f32>, bool) {
    let w = img_w as usize;
    let h = img_h as usize;
    let gw = w.div_ceil(stride);
    let gh = h.div_ceil(stride);
    let mut raw_luma = vec![1.0f32; gw * gh];
    let mut hist = [0u32; 256];
    let mut valid_cnt = 0u64;
    let mut edge_luma_sum = 0.0f64;
    let mut edge_cnt = 0u64;

    for gy in 0..gh {
        let py = (gy * stride).min(h - 1);
        let row_off = py * w * 4;
        for gx in 0..gw {
            let px = (gx * stride).min(w - 1);
            let off = row_off + px * 4;
            let a = rgba[off + 3] as f32 * (1.0 / 255.0);
            let luma = if a > 0.03 {
                let l = (0.299 * rgba[off] as f32
                    + 0.587 * rgba[off + 1] as f32
                    + 0.114 * rgba[off + 2] as f32)
                    * (1.0 / 255.0);
                // 透明底黑墨图等价为白底黑墨
                1.0 - a * (1.0 - l)
            } else {
                1.0
            };
            raw_luma[gy * gw + gx] = luma;
            let bin = (luma * 255.0).round().clamp(0.0, 255.0) as usize;
            hist[bin] += 1;
            valid_cnt += 1;
            if gx == 0 || gy == 0 || gx + 1 == gw || gy + 1 == gh {
                edge_luma_sum += luma as f64;
                edge_cnt += 1;
            }
        }
    }

    // 检测是否为黑底白字拓片（四边均值偏暗 < 0.38）
    let edge_mean = if edge_cnt > 0 {
        (edge_luma_sum / edge_cnt as f64) as f32
    } else {
        1.0
    };
    let is_inverted_rubbing = edge_mean < 0.38;

    // Otsu 类间方差最大化求自适应二值阈值
    let total = valid_cnt.max(1) as f64;
    let mut sum_all = 0.0f64;
    for (i, &c) in hist.iter().enumerate() {
        sum_all += (i as f64) * (c as f64);
    }
    let mut sum_b = 0.0f64;
    let mut w_b = 0.0f64;
    let mut max_var = -1.0f64;
    let mut thresh_bin = 140usize;
    for (i, &c) in hist.iter().enumerate() {
        w_b += c as f64;
        if w_b <= 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f <= 0.0 {
            break;
        }
        sum_b += (i as f64) * (c as f64);
        let m_b = sum_b / w_b;
        let m_f = (sum_all - sum_b) / w_f;
        let between = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if between > max_var {
            max_var = between;
            thresh_bin = i;
        }
    }
    let thresh = (thresh_bin as f32 / 255.0).clamp(0.18, 0.86);

    let mut energy = vec![0.0f32; gw * gh];
    for i in 0..raw_luma.len() {
        let l = raw_luma[i];
        let e = if is_inverted_rubbing {
            if l > thresh {
                ((l - thresh) / (1.0 - thresh).max(0.08)).clamp(0.0, 1.0)
            } else {
                0.0
            }
        } else if l < thresh {
            ((thresh - l) / thresh.max(0.08)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        energy[i] = e;
    }
    (gw, gh, energy, is_inverted_rubbing)
}

/// 精确 O(W×H) Felzenszwalb-Huttenlocher 欧氏距离变换（EDT）：计算每个墨迹像素到最近纸背景的精确半笔宽（单位：网格像素）。
pub fn compute_ink_edt(energy: &[f32], gw: usize, gh: usize, ink_thresh: f32) -> Vec<f32> {
    let n = gw.saturating_mul(gh);
    if n == 0 {
        return Vec::new();
    }
    crate::tile_field::exact_edt_2d(gw, gh, None, |i| {
        i >= energy.len() || energy[i] < ink_thresh
    })
}

/// V11.0 碑帖参考图自动切字框（支持多字竖排右起或横排投影切分），返回各字 `[x, y, w, h]`（原图像素坐标）。
pub fn auto_segment_rubbing_boxes(
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    expected_chars: usize,
    vertical_rtl: bool,
) -> Vec<[f32; 4]> {
    let w = img_w as usize;
    let h = img_h as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 || expected_chars == 0 {
        return Vec::new();
    }
    let stride = if w.max(h) > 1024 { 2usize } else { 1usize };
    let (gw, gh, energy, _) = extract_ink_energy_otsu(rgba, img_w, img_h, stride);

    let mut min_x = gw;
    let mut max_x = 0usize;
    let mut min_y = gh;
    let mut max_y = 0usize;
    let mut any = false;
    for gy in 0..gh {
        let row = gy * gw;
        for gx in 0..gw {
            if energy[row + gx] > 0.12 {
                any = true;
                min_x = min_x.min(gx);
                max_x = max_x.max(gx);
                min_y = min_y.min(gy);
                max_y = max_y.max(gy);
            }
        }
    }
    if !any {
        return Vec::new();
    }

    let s = stride as f32;
    if expected_chars == 1 {
        let bx = (min_x as f32 * s).max(0.0);
        let by = (min_y as f32 * s).max(0.0);
        let bw = ((max_x - min_x + 1) as f32 * s).max(8.0);
        let bh = ((max_y - min_y + 1) as f32 * s).max(8.0);
        return vec![[bx, by, bw, bh]];
    }

    // 按主投影轴（竖排按列后按行，横排按行后按列）切分空白谷底
    let find_runs = |proj: &[f32], lo: usize, hi: usize| -> Vec<(usize, usize)> {
        let peak = proj[lo..=hi].iter().copied().fold(0.0f32, f32::max);
        let thr = (peak * 0.06).max(0.15);
        let mut runs = Vec::new();
        let mut cur: Option<usize> = None;
        for (i, &val) in proj.iter().enumerate().take(hi + 1).skip(lo) {
            if val > thr {
                if cur.is_none() {
                    cur = Some(i);
                }
            } else if let Some(st) = cur.take() {
                if i > st + 1 {
                    runs.push((st, i - 1));
                }
            }
        }
        if let Some(st) = cur {
            if hi > st {
                runs.push((st, hi));
            }
        }
        runs
    };

    let mut boxes = Vec::new();
    if vertical_rtl {
        let mut col_proj = vec![0.0f32; gw];
        for gy in min_y..=max_y {
            let row = gy * gw;
            for gx in min_x..=max_x {
                col_proj[gx] += energy[row + gx];
            }
        }
        let mut cols = find_runs(&col_proj, min_x, max_x);
        cols.reverse(); // 竖排右起
        for (cx0, cx1) in cols {
            let mut row_proj = vec![0.0f32; gh];
            for (gy, slot) in row_proj.iter_mut().enumerate().take(max_y + 1).skip(min_y) {
                let row = gy * gw;
                let mut acc = 0.0f32;
                for gx in cx0..=cx1 {
                    acc += energy[row + gx];
                }
                *slot = acc;
            }
            let rows = find_runs(&row_proj, min_y, max_y);
            for (ry0, ry1) in rows {
                boxes.push([
                    cx0 as f32 * s,
                    ry0 as f32 * s,
                    ((cx1 - cx0 + 1) as f32 * s).max(8.0),
                    ((ry1 - ry0 + 1) as f32 * s).max(8.0),
                ]);
            }
        }
    } else {
        let mut row_proj = vec![0.0f32; gh];
        for (gy, slot) in row_proj.iter_mut().enumerate().take(max_y + 1).skip(min_y) {
            let row = gy * gw;
            let mut acc = 0.0f32;
            for gx in min_x..=max_x {
                acc += energy[row + gx];
            }
            *slot = acc;
        }
        let rows = find_runs(&row_proj, min_y, max_y);
        for (ry0, ry1) in rows {
            let mut col_proj = vec![0.0f32; gw];
            for gy in ry0..=ry1 {
                let row = gy * gw;
                for gx in min_x..=max_x {
                    col_proj[gx] += energy[row + gx];
                }
            }
            let cols = find_runs(&col_proj, min_x, max_x);
            for (cx0, cx1) in cols {
                boxes.push([
                    cx0 as f32 * s,
                    ry0 as f32 * s,
                    ((cx1 - cx0 + 1) as f32 * s).max(8.0),
                    ((ry1 - ry0 + 1) as f32 * s).max(8.0),
                ]);
            }
        }
    }

    // 若切分出的字框数量与预期一致，直接返回；否则退化为总外框等分切分
    if boxes.len() == expected_chars {
        boxes
    } else {
        let bx = min_x as f32 * s;
        let by = min_y as f32 * s;
        let bw = ((max_x - min_x + 1) as f32 * s).max(8.0);
        let bh = ((max_y - min_y + 1) as f32 * s).max(8.0);
        let mut fallback = Vec::with_capacity(expected_chars);
        if vertical_rtl {
            let step = bh / expected_chars as f32;
            for i in 0..expected_chars {
                fallback.push([bx, by + i as f32 * step, bw, step.max(8.0)]);
            }
        } else {
            let step = bw / expected_chars as f32;
            for i in 0..expected_chars {
                fallback.push([bx + i as f32 * step, by, step.max(8.0), bh]);
            }
        }
        fallback
    }
}

/// V11.1 按行列拓扑精确切分多列/多行碑帖参考图（如「二谢面\n静羲」对应 `col_counts = [3, 2]`）。
/// 先沿主轴切出精确 `col_counts.len()` 列（合并字内偏旁微小缝隙，或在能量谷底劈开粘连列），
/// 再对每列在各自墨迹紧致纵框内按 `col_counts[c]` 精确切出每个字的紧致字框，杜绝双列碑帖被压扁成单列长条。
pub fn auto_segment_rubbing_boxes_by_columns(
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    col_counts: &[usize],
    vertical_rtl: bool,
) -> Vec<[f32; 4]> {
    let total_chars: usize = col_counts.iter().sum();
    let w = img_w as usize;
    let h = img_h as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 || total_chars == 0 || col_counts.is_empty() {
        return Vec::new();
    }
    if col_counts.len() == 1 {
        return auto_segment_rubbing_boxes(rgba, img_w, img_h, total_chars, vertical_rtl);
    }

    let stride = if w.max(h) > 1024 { 2usize } else { 1usize };
    let (gw, gh, energy, _) = extract_ink_energy_otsu(rgba, img_w, img_h, stride);

    let mut min_x = gw;
    let mut max_x = 0usize;
    let mut min_y = gh;
    let mut max_y = 0usize;
    let mut any = false;
    for gy in 0..gh {
        let row = gy * gw;
        for gx in 0..gw {
            if energy[row + gx] > 0.12 {
                any = true;
                min_x = min_x.min(gx);
                max_x = max_x.max(gx);
                min_y = min_y.min(gy);
                max_y = max_y.max(gy);
            }
        }
    }
    if !any {
        return Vec::new();
    }

    let trim_bounds = |proj: &[f32], lo: usize, hi: usize| -> (usize, usize) {
        if lo >= hi {
            return (lo, hi);
        }
        let peak = proj[lo..=hi].iter().copied().fold(0.0f32, f32::max);
        let thr = (peak * 0.05).max(0.10);
        let mut a = lo;
        while a < hi && proj[a] <= thr {
            a += 1;
        }
        let mut b = hi;
        while b > a && proj[b] <= thr {
            b -= 1;
        }
        (a, b)
    };

    let partition_1d_to_k = |proj: &[f32], lo: usize, hi: usize, k: usize| -> Vec<(usize, usize)> {
        if k == 0 || lo > hi {
            return Vec::new();
        }
        if k == 1 {
            return vec![trim_bounds(proj, lo, hi)];
        }
        let peak = proj[lo..=hi].iter().copied().fold(0.0f32, f32::max);
        let thr = (peak * 0.06).max(0.15);
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut cur: Option<usize> = None;
        for (i, &val) in proj.iter().enumerate().take(hi + 1).skip(lo) {
            if val > thr {
                if cur.is_none() {
                    cur = Some(i);
                }
            } else if let Some(st) = cur.take() {
                if i > st + 1 {
                    runs.push((st, i - 1));
                }
            }
        }
        if let Some(st) = cur {
            if hi > st {
                runs.push((st, hi));
            }
        }

        // 若切出的段多于 k，按相邻段间距最小原则贪心合并（合并左右偏旁或上下部首之间的细缝）
        while runs.len() > k {
            let mut best_idx = 0usize;
            let mut best_gap = usize::MAX;
            for i in 0..runs.len() - 1 {
                let gap = runs[i + 1].0.saturating_sub(runs[i].1);
                if gap < best_gap {
                    best_gap = gap;
                    best_idx = i;
                }
            }
            let merged = (runs[best_idx].0, runs[best_idx + 1].1);
            runs[best_idx] = merged;
            runs.remove(best_idx + 1);
        }

        // 若切出的段少于 k，在最宽段的中部区间 [0.26..0.74] 找能量最小谷底劈开
        while runs.len() < k {
            let mut widest_idx = 0usize;
            let mut widest_span = 0usize;
            for (i, &(a, b)) in runs.iter().enumerate() {
                let sp = b.saturating_sub(a);
                if sp > widest_span {
                    widest_span = sp;
                    widest_idx = i;
                }
            }
            if widest_span < 4 {
                break;
            }
            let (a, b) = runs[widest_idx];
            let s0 = a + ((b - a) as f32 * 0.26) as usize;
            let s1 = (a + ((b - a) as f32 * 0.74) as usize)
                .max(s0 + 1)
                .min(b - 1);
            let mut cut = (s0 + s1) / 2;
            let mut best_e = f32::INFINITY;
            for (idx, &val) in proj.iter().enumerate().take(s1 + 1).skip(s0) {
                if val < best_e {
                    best_e = val;
                    cut = idx;
                }
            }
            let left = trim_bounds(proj, a, cut.saturating_sub(1).max(a));
            let right = trim_bounds(proj, (cut + 1).min(b), b);
            runs[widest_idx] = left;
            runs.insert(widest_idx + 1, right);
        }

        if runs.len() == k {
            runs
        } else {
            let span = (hi - lo + 1) as f32;
            let step = span / k as f32;
            (0..k)
                .map(|i| {
                    let a = lo + (i as f32 * step) as usize;
                    let b = (lo + ((i + 1) as f32 * step) as usize)
                        .saturating_sub(1)
                        .min(hi)
                        .max(a);
                    trim_bounds(proj, a, b)
                })
                .collect()
        }
    };

    let s = stride as f32;
    let mut boxes = Vec::with_capacity(total_chars);

    if vertical_rtl {
        let mut col_proj = vec![0.0f32; gw];
        for gy in min_y..=max_y {
            let row = gy * gw;
            for gx in min_x..=max_x {
                col_proj[gx] += energy[row + gx];
            }
        }
        let mut cols = partition_1d_to_k(&col_proj, min_x, max_x, col_counts.len());
        cols.reverse(); // 竖排右起：第 0 列在最右

        for (ci, &(cx0, cx1)) in cols.iter().enumerate() {
            let k = col_counts[ci];
            if k == 0 {
                continue;
            }
            let mut row_proj = vec![0.0f32; gh];
            for (gy, slot) in row_proj.iter_mut().enumerate().take(max_y + 1).skip(min_y) {
                let row = gy * gw;
                let mut acc = 0.0f32;
                for gx in cx0..=cx1 {
                    acc += energy[row + gx];
                }
                *slot = acc;
            }
            let (c_min_y, c_max_y) = trim_bounds(&row_proj, min_y, max_y);
            let rows = partition_1d_to_k(&row_proj, c_min_y, c_max_y, k);
            for (ry0, ry1) in rows {
                // 单字框内收紧 X 边界，贴合真实字宽
                let mut tx0 = cx1;
                let mut tx1 = cx0;
                let mut found = false;
                for gy in ry0..=ry1 {
                    let row = gy * gw;
                    for gx in cx0..=cx1 {
                        if energy[row + gx] > 0.12 {
                            found = true;
                            tx0 = tx0.min(gx);
                            tx1 = tx1.max(gx);
                        }
                    }
                }
                let (fx0, fx1) = if found && tx1 >= tx0 {
                    (tx0, tx1)
                } else {
                    (cx0, cx1)
                };
                boxes.push([
                    fx0 as f32 * s,
                    ry0 as f32 * s,
                    ((fx1 - fx0 + 1) as f32 * s).max(8.0),
                    ((ry1 - ry0 + 1) as f32 * s).max(8.0),
                ]);
            }
        }
    } else {
        let mut row_proj = vec![0.0f32; gh];
        for (gy, slot) in row_proj.iter_mut().enumerate().take(max_y + 1).skip(min_y) {
            let row = gy * gw;
            let mut acc = 0.0f32;
            for gx in min_x..=max_x {
                acc += energy[row + gx];
            }
            *slot = acc;
        }
        let rows = partition_1d_to_k(&row_proj, min_y, max_y, col_counts.len());
        for (ri, &(ry0, ry1)) in rows.iter().enumerate() {
            let k = col_counts[ri];
            if k == 0 {
                continue;
            }
            let mut col_proj = vec![0.0f32; gw];
            for gy in ry0..=ry1 {
                let row = gy * gw;
                for gx in min_x..=max_x {
                    col_proj[gx] += energy[row + gx];
                }
            }
            let (r_min_x, r_max_x) = trim_bounds(&col_proj, min_x, max_x);
            let cols = partition_1d_to_k(&col_proj, r_min_x, r_max_x, k);
            for (cx0, cx1) in cols {
                let mut ty0 = ry1;
                let mut ty1 = ry0;
                let mut found = false;
                for gy in ry0..=ry1 {
                    let row = gy * gw;
                    for gx in cx0..=cx1 {
                        if energy[row + gx] > 0.12 {
                            found = true;
                            ty0 = ty0.min(gy);
                            ty1 = ty1.max(gy);
                        }
                    }
                }
                let (fy0, fy1) = if found && ty1 >= ty0 {
                    (ty0, ty1)
                } else {
                    (ry0, ry1)
                };
                boxes.push([
                    cx0 as f32 * s,
                    fy0 as f32 * s,
                    ((cx1 - cx0 + 1) as f32 * s).max(8.0),
                    ((fy1 - fy0 + 1) as f32 * s).max(8.0),
                ]);
            }
        }
    }

    boxes
}

/// V11.0：基于参考图层/碑帖 RGBA Otsu 去背能量场 + 欧氏距离变换（EDT）真实笔宽采样，
/// 将 3D 骨架控制点弹性吸附至真实字帖墨迹主脊，写入真实局部 `width_scale`，并保留规范笔顺与拉普拉斯曲率平滑。
pub fn snap_plan_to_ink_ridge(
    plan: &mut CalligraphyStrokePlan,
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    reference_bbox: Option<[f32; 4]>,
) -> ReferenceSnapReport {
    let w = img_w as usize;
    let h = img_h as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return ReferenceSnapReport {
            snapped_points: 0,
            total_points: 0,
            mean_shift_px: 0.0,
            alignment_confidence: 0.0,
            reference_bbox,
        };
    }

    let stride = if w.max(h) > 1024 { 2usize } else { 1usize };
    let (gw, gh, energy, _) = extract_ink_energy_otsu(rgba, img_w, img_h, stride);
    let edt = compute_ink_edt(&energy, gw, gh, 0.14);

    let (bx0, by0, bx1, by1) = if let Some([rx, ry, rw, rh]) = reference_bbox {
        (rx, ry, rx + rw.max(1.0), ry + rh.max(1.0))
    } else {
        (0.0, 0.0, w as f32, h as f32)
    };

    let mut total_points = 0usize;
    let mut snapped_points = 0usize;
    let mut shift_sum = 0.0f32;
    let mut conf_sum = 0.0f32;
    let mut raw_xy: Vec<[f32; 2]> = Vec::new();
    let mut smooth_xy: Vec<[f32; 2]> = Vec::new();

    for ch in plan
        .characters
        .iter_mut()
        .chain(plan.colophon_characters.iter_mut())
    {
        for st in &mut ch.strokes {
            let n = st.points.len();
            if n == 0 {
                continue;
            }
            let search_r = (st.brush_size_px * 1.55).clamp(6.0, 26.0);
            let search_gr = ((search_r / stride as f32).ceil() as isize).clamp(2, 18);
            let inv_2sigma2 = 1.0 / (2.0 * (search_r * 0.55).powi(2)).max(1.0);

            raw_xy.clear();
            raw_xy.reserve(n);
            for pt in &mut st.points {
                total_points += 1;
                if pt.x < bx0 || pt.x > bx1 || pt.y < by0 || pt.y > by1 {
                    raw_xy.push([pt.x, pt.y]);
                    continue;
                }
                let cgx = ((pt.x / stride as f32).round() as isize).clamp(0, gw as isize - 1);
                let cgy = ((pt.y / stride as f32).round() as isize).clamp(0, gh as isize - 1);

                let mut w_sum = 0.0f32;
                let mut wx = 0.0f32;
                let mut wy = 0.0f32;
                let mut edt_sum = 0.0f32;
                let mut ink_hits = 0usize;
                let mut sample_cnt = 0usize;

                let y_lo = (cgy - search_gr).max(0);
                let y_hi = (cgy + search_gr).min(gh as isize - 1);
                let x_lo = (cgx - search_gr).max(0);
                let x_hi = (cgx + search_gr).min(gw as isize - 1);

                for gy in y_lo..=y_hi {
                    let py = (gy as usize * stride) as f32;
                    let dy = py - pt.y;
                    let dy2 = dy * dy;
                    let row_i = gy as usize * gw;
                    for gx in x_lo..=x_hi {
                        sample_cnt += 1;
                        let e = energy[row_i + gx as usize];
                        if e <= 0.06 {
                            continue;
                        }
                        let px = (gx as usize * stride) as f32;
                        let dx = px - pt.x;
                        let d2 = dx * dx + dy2;
                        if d2 > search_r * search_r {
                            continue;
                        }
                        ink_hits += 1;
                        let g = (-d2 * inv_2sigma2).exp();
                        // EDT 脊线加权：优先向真实笔画中轴（EDT 峰值）吸附
                        let ed = edt[row_i + gx as usize];
                        let wt = e * g * (1.0 + 0.35 * ed.min(12.0));
                        w_sum += wt;
                        wx += px * wt;
                        wy += py * wt;
                        edt_sum += ed * wt;
                    }
                }

                if w_sum > 0.08 {
                    let tx = wx / w_sum;
                    let ty = wy / w_sum;
                    let local_edt_px = (edt_sum / w_sum) * stride as f32;
                    let local_fill = (ink_hits as f32 / sample_cnt.max(1) as f32).clamp(0.0, 1.0);
                    let conf = (w_sum / (w_sum + 0.65)).clamp(0.18, 0.96);
                    let pull = 0.74 * conf;
                    let nx = pt.x + (tx - pt.x) * pull;
                    let ny = pt.y + (ty - pt.y) * pull;
                    let shift = ((nx - pt.x).powi(2) + (ny - pt.y).powi(2)).sqrt();
                    raw_xy.push([nx, ny]);
                    // V11.0 欧氏距离变换（EDT）真实笔宽采样：将局部真实墨宽直接映射为 width_scale 与压感
                    if local_edt_px > 0.5 && st.brush_size_px > 1.0 {
                        let target_w_scale =
                            ((local_edt_px * 2.0) / st.brush_size_px).clamp(0.42, 1.65);
                        let cur_w = pt.width_scale.unwrap_or(1.0);
                        pt.width_scale =
                            Some((cur_w * 0.35 + target_w_scale * 0.65).clamp(0.38, 1.65));
                    }
                    let p_mul = (0.86 + local_fill * 0.42).clamp(0.82, 1.22);
                    pt.pressure = (pt.pressure * p_mul).clamp(0.08, 1.0);
                    snapped_points += 1;
                    shift_sum += shift;
                    conf_sum += conf;
                } else {
                    raw_xy.push([pt.x, pt.y]);
                }
            }

            if n >= 3 {
                smooth_xy.clear();
                smooth_xy.extend_from_slice(&raw_xy);
                for _ in 0..2 {
                    for k in 1..(n - 1) {
                        smooth_xy[k][0] =
                            0.25 * raw_xy[k - 1][0] + 0.50 * raw_xy[k][0] + 0.25 * raw_xy[k + 1][0];
                        smooth_xy[k][1] =
                            0.25 * raw_xy[k - 1][1] + 0.50 * raw_xy[k][1] + 0.25 * raw_xy[k + 1][1];
                    }
                    raw_xy.copy_from_slice(&smooth_xy);
                }
            }

            for (pt, xy) in st.points.iter_mut().zip(raw_xy.iter()) {
                pt.x = (xy[0] * 100.0).round() / 100.0;
                pt.y = (xy[1] * 100.0).round() / 100.0;
            }
        }
    }

    let mean_shift_px = if snapped_points > 0 {
        (shift_sum / snapped_points as f32 * 100.0).round() / 100.0
    } else {
        0.0
    };
    let alignment_confidence = if total_points > 0 {
        ((conf_sum / total_points as f32) * 1000.0).round() / 1000.0
    } else {
        0.0
    };

    ReferenceSnapReport {
        snapped_points,
        total_points,
        mean_shift_px,
        alignment_confidence,
        reference_bbox,
    }
}

/// 列级偏旁原型字与纯 DNA 合成字统一归一化：
/// 保留每个字内部的主副笔轻重节奏，同时将跨字平均笔宽、按压力度与中轴偏斜向列中位数平滑收敛。
fn harmonize_column_radical_and_dna_chars(chars: &mut [PlannedHanziChar]) {
    let mut char_mean_w: Vec<f32> = Vec::with_capacity(chars.len());
    let mut char_mean_p: Vec<f32> = Vec::with_capacity(chars.len());
    for ch in chars.iter() {
        if ch.strokes.is_empty() {
            continue;
        }
        let mw = ch.strokes.iter().map(|s| s.brush_size_px).sum::<f32>() / ch.strokes.len() as f32;
        let mut p_sum = 0.0f32;
        let mut p_cnt = 0usize;
        for st in &ch.strokes {
            for pt in &st.points {
                p_sum += pt.pressure;
                p_cnt += 1;
            }
        }
        if mw > 0.5 && p_cnt > 0 {
            char_mean_w.push(mw);
            char_mean_p.push(p_sum / p_cnt as f32);
        }
    }
    if char_mean_w.len() < 2 {
        return;
    }
    char_mean_w.sort_by(|a, b| a.total_cmp(b));
    char_mean_p.sort_by(|a, b| a.total_cmp(b));
    let col_med_w = char_mean_w[char_mean_w.len() / 2].max(1.0);
    let col_med_p = char_mean_p[char_mean_p.len() / 2].clamp(0.15, 0.95);

    for ch in chars.iter_mut() {
        if ch.strokes.is_empty() {
            continue;
        }
        let mw = ch.strokes.iter().map(|s| s.brush_size_px).sum::<f32>() / ch.strokes.len() as f32;
        if mw <= 0.5 {
            continue;
        }
        let target_w = (mw * 0.42 + col_med_w * 0.58).clamp(col_med_w * 0.88, col_med_w * 1.12);
        let w_mul = (target_w / mw).clamp(0.84, 1.18);

        let mut p_sum = 0.0f32;
        let mut p_cnt = 0usize;
        for st in &ch.strokes {
            for pt in &st.points {
                p_sum += pt.pressure;
                p_cnt += 1;
            }
        }
        let mp = if p_cnt > 0 {
            p_sum / p_cnt as f32
        } else {
            col_med_p
        };
        let target_p = (mp * 0.45 + col_med_p * 0.55).clamp(col_med_p * 0.88, col_med_p * 1.12);
        let p_mul = if mp > 1e-3 {
            (target_p / mp).clamp(0.86, 1.16)
        } else {
            1.0
        };

        for st in &mut ch.strokes {
            st.brush_size_px = ((st.brush_size_px * w_mul) * 10.0).round() / 10.0;
            for pt in &mut st.points {
                pt.pressure = (pt.pressure * p_mul).clamp(0.08, 1.0);
                if let Some(wl) = pt.width_left.as_mut() {
                    *wl = ((*wl * w_mul) * 10.0).round() / 10.0;
                }
                if let Some(wr) = pt.width_right.as_mut() {
                    *wr = ((*wr * w_mul) * 10.0).round() / 10.0;
                }
            }
        }
    }
}
