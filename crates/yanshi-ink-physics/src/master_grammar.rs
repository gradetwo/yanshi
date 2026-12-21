//! V11.0 名家四级拆解学习模型与五体通用美化器（`MasterCalligraphyModel`）。
//!
//! 借鉴传统书法「笔法—部首—结字—章法」四级法度与现代计算书法美化算法（Visual Center-of-Gravity Lock、
//! 黄金中宫收放、布白均分防堵死、雁不双飞/双捺变反捺互斥律），覆盖：
//! 1. **L1 逐笔拆解（`MasterStrokeGrammar`）**：8 大类 × 33 细分笔型（`FineStrokeKind`）量化起腹收宽比、扛肩、拱度与顿肩；
//! 2. **L2 逐部首拆解（`MasterRadicalGrammar`）**：40 个高频核心部首（`氵、讠、亻、木、扌、口、日、月、土、王、女、心、辶、宀、艹、竹、广、厂、彳、纟、禾、金、火、山、石、目、田、足、贝、页、欠、攵、力、寸、斤、戈、鸟、马、鱼、雨`）
//!    的占格比例、内部连带、位置变体、穿插避让与最小留白；
//! 3. **L3 结字平衡求解器（`solve_character_visual_balance`）**：黄金中宫紧收、主次笔分级、平行笔画布白均分（`min_gap >= 0.45 * stroke_w`）
//!    与实时视觉重心锁（Center-of-Gravity Lock）；
//! 4. **L4 全字库统一校准（`MasterCalligraphyModel`）**：五大基准名家（`erwang`、`yan_zhenqing`、`caoquan`、`mi_fu`、`wangduo`）
//!    与五体通用美化器（`kaishu`、`xingshu`、`lishu`、`zhuanshu`、`caoshu`），稳定泛化至全量 9,574 字。

use serde::{Deserialize, Serialize};

use crate::hanzi_skeleton::{MasterStyleDNA, StrokeKind, StructureKind};

/// L1 细分笔型（8 大类 × 33 细分笔型，覆盖点/横/竖/撇/捺/折/钩/提）。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FineStrokeKind {
    // 1. 点（6）
    DianTop,
    DianLeft,
    DianRight,
    DianTiao,
    DianFacing,
    DianOpposing,
    // 2. 横（6）
    HengLong,
    HengShort,
    HengLeftTaper,
    HengArchUp,
    HengArchDown,
    HengLishuWave,
    // 3. 竖（5）
    ShuXuanzhen,
    ShuChuilu,
    ShuArcLeft,
    ShuArcRight,
    ShuShort,
    // 4. 撇（4）
    PieShortFlat,
    PieOblique,
    PieOrchid,
    PieVertical,
    // 5. 捺（3）
    NaOblique,
    NaFlat,
    NaFan,
    // 6. 折与钩（7）
    ZheHeng,
    ZheShu,
    ZheHengGou,
    GouShu,
    GouWo,
    GouGe,
    GouWan,
    // 7. 提（2）
    TiOblique,
    TiVertical,
}

impl FineStrokeKind {
    pub fn to_coarse(self) -> StrokeKind {
        match self {
            Self::DianTop
            | Self::DianLeft
            | Self::DianRight
            | Self::DianTiao
            | Self::DianFacing
            | Self::DianOpposing => StrokeKind::Dian,
            Self::HengLong
            | Self::HengShort
            | Self::HengLeftTaper
            | Self::HengArchUp
            | Self::HengArchDown
            | Self::HengLishuWave => StrokeKind::Heng,
            Self::ShuXuanzhen
            | Self::ShuChuilu
            | Self::ShuArcLeft
            | Self::ShuArcRight
            | Self::ShuShort => StrokeKind::Shu,
            Self::PieShortFlat | Self::PieOblique | Self::PieOrchid | Self::PieVertical => {
                StrokeKind::Pie
            }
            Self::NaOblique | Self::NaFlat | Self::NaFan => StrokeKind::Na,
            Self::ZheHeng | Self::ZheShu | Self::ZheHengGou => StrokeKind::Zhe,
            Self::GouShu | Self::GouWo | Self::GouGe | Self::GouWan => StrokeKind::Gou,
            Self::TiOblique | Self::TiVertical => StrokeKind::Ti,
        }
    }
}

/// 单笔量化几何与提按指纹（起/腹/收粗细比、拱度、切入角与方折肩度）。
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeGrammarSpec {
    /// `[起笔宽倍率, 中腹宽倍率, 收笔宽倍率]`
    pub width_profile: [f32; 3],
    /// 拱度/弧势（横画正值上拱覆势、负值下弧仰势；竖画正值右弯、负值左弯）
    pub arch_bow: f32,
    /// 附加扛肩倾角偏置（度）
    pub cant_bias_deg: f32,
    /// 入笔切锋倾角（度，35°–48°）
    pub entry_angle_deg: f32,
    /// 方折顿肩强度（0.0 圆转 .. 1.0 锐利方折）
    pub square_shoulder: f32,
    /// 末段出锋收尖比例（0.0 顿收 .. 1.0 锐尖出锋）
    pub exit_taper: f32,
}

impl Default for StrokeGrammarSpec {
    fn default() -> Self {
        Self {
            width_profile: [0.95, 0.88, 1.02],
            arch_bow: 0.0,
            cant_bias_deg: 0.0,
            entry_angle_deg: 42.0,
            square_shoulder: 0.55,
            exit_taper: 0.0,
        }
    }
}

/// L1 名家逐笔语法指纹。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MasterStrokeGrammar {
    pub master_id: String,
    pub script: String,
    /// 长横/短横粗细与扛肩
    pub heng_long: StrokeGrammarSpec,
    pub heng_short: StrokeGrammarSpec,
    pub heng_wave: StrokeGrammarSpec,
    /// 竖画（悬针/垂露/向背弧竖）
    pub shu_xuanzhen: StrokeGrammarSpec,
    pub shu_chuilu: StrokeGrammarSpec,
    pub shu_arc: StrokeGrammarSpec,
    /// 撇画与捺画（含一波三折三角捺脚与反捺）
    pub pie_oblique: StrokeGrammarSpec,
    pub na_oblique: StrokeGrammarSpec,
    pub na_flat: StrokeGrammarSpec,
    pub na_fan: StrokeGrammarSpec,
    /// 点画（单峰水滴/切锋瓜子）
    pub dian: StrokeGrammarSpec,
    /// 折与戈钩
    pub zhe: StrokeGrammarSpec,
    pub gou_ge: StrokeGrammarSpec,
    pub ti: StrokeGrammarSpec,
}

impl MasterStrokeGrammar {
    pub fn spec_for(&self, fine: FineStrokeKind) -> StrokeGrammarSpec {
        match fine {
            FineStrokeKind::DianTop
            | FineStrokeKind::DianLeft
            | FineStrokeKind::DianRight
            | FineStrokeKind::DianTiao
            | FineStrokeKind::DianFacing
            | FineStrokeKind::DianOpposing => self.dian,
            FineStrokeKind::HengLong | FineStrokeKind::HengArchUp => self.heng_long,
            FineStrokeKind::HengShort | FineStrokeKind::HengLeftTaper => self.heng_short,
            FineStrokeKind::HengArchDown => {
                let mut s = self.heng_long;
                s.arch_bow = -s.arch_bow.abs().max(0.018);
                s
            }
            FineStrokeKind::HengLishuWave => self.heng_wave,
            FineStrokeKind::ShuXuanzhen => self.shu_xuanzhen,
            FineStrokeKind::ShuChuilu | FineStrokeKind::ShuShort => self.shu_chuilu,
            FineStrokeKind::ShuArcLeft => {
                let mut s = self.shu_arc;
                s.arch_bow = -s.arch_bow.abs().max(0.018);
                s
            }
            FineStrokeKind::ShuArcRight => {
                let mut s = self.shu_arc;
                s.arch_bow = s.arch_bow.abs().max(0.018);
                s
            }
            FineStrokeKind::PieShortFlat
            | FineStrokeKind::PieOblique
            | FineStrokeKind::PieOrchid
            | FineStrokeKind::PieVertical => self.pie_oblique,
            FineStrokeKind::NaOblique => self.na_oblique,
            FineStrokeKind::NaFlat => self.na_flat,
            FineStrokeKind::NaFan => self.na_fan,
            FineStrokeKind::ZheHeng | FineStrokeKind::ZheShu | FineStrokeKind::ZheHengGou => {
                self.zhe
            }
            FineStrokeKind::GouGe | FineStrokeKind::GouWo => self.gou_ge,
            FineStrokeKind::GouShu | FineStrokeKind::GouWan => {
                let mut s = self.zhe;
                s.exit_taper = 0.85;
                s
            }
            FineStrokeKind::TiOblique | FineStrokeKind::TiVertical => self.ti,
        }
    }
}

/// L2 40 个高频核心部首枚举（PRD §2.2 完整覆盖）。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RadicalKind {
    WaterLeft,  // 氵
    SpeechLeft, // 讠/言
    PersonLeft, // 亻
    Wood,       // 木
    HandLeft,   // 扌
    Mouth,      // 口
    Sun,        // 日
    Moon,       // 月
    Earth,      // 土
    Jade,       // 王
    Woman,      // 女
    Heart,      // 心/忄
    Walk,       // 辶
    Roof,       // 宀
    Grass,      // 艹
    Bamboo,     // 竹
    Shelter,    // 广
    Cliff,      // 厂
    StepLeft,   // 彳
    SilkLeft,   // 纟/糹
    Grain,      // 禾
    Metal,      // 金/钅
    Fire,       // 火/灬
    Mountain,   // 山
    Stone,      // 石
    Eye,        // 目
    Field,      // 田
    Foot,       // 足
    Shell,      // 贝/貝
    Leaf,       // 页/頁
    Yawn,       // 欠
    TapRight,   // 攵
    Power,      // 力
    Inch,       // 寸
    Axe,        // 斤
    Halberd,    // 戈
    Bird,       // 鸟/鳥
    Horse,      // 马/馬
    Fish,       // 鱼/魚
    Rain,       // 雨
}

/// L2 单个部首五维法度规则。
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RadicalRule {
    pub radical: RadicalKind,
    /// 占字框宽度比例（左右结构左旁通常 0.28..0.38）
    pub width_share: f32,
    /// 占字框高度比例（上下结构字头通常 0.24..0.36）
    pub height_share: f32,
    /// 内部笔势呼应/连带强度（0.0 楷书独立 .. 1.0 行草连带如讠/氵）
    pub internal_linkage: f32,
    /// 穿插避让位移（正值左旁右让/右部左插）
    pub interlock_shift: f32,
    /// 部首内部最小留白阈值（相对笔宽，防黑团堵死 >= 0.45）
    pub min_white_gap_ratio: f32,
}

/// L2 名家部首文法集合。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MasterRadicalGrammar {
    pub master_id: String,
    /// 左右结构左旁收缩倍率
    pub left_narrow_scale: f32,
    /// 上下结构上盖宽窄比
    pub top_cover_scale: f32,
    /// 包围结构内芯紧凑倍率
    pub enclosure_core_scale: f32,
    /// 40 核心部首中需特别强化的规则表
    pub rules: Vec<RadicalRule>,
}

/// L3 结字平衡与视觉重心求解配置。
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BalanceConfig {
    /// 黄金中宫内收比例（0.06..0.11；正值内收、负值外拓如颜体）
    pub zhonggong_tighten: f32,
    /// 1–2 根主笔外放舒展比例（0.06..0.14）
    pub primary_extend: f32,
    /// 副笔克制收敛比例（0.03..0.08）
    pub secondary_restraint: f32,
    /// 平行笔画最小留白（相对归一化笔宽，PRD 强制 >= 0.45）
    pub min_white_gap_ratio: f32,
    /// 目标视觉重心 Y（0.45 挺拔 .. 0.52 稳沉）
    pub target_cog_y: f32,
    /// 视觉重心拉回强度（0.0..1.0）
    pub cog_lock_strength: f32,
    /// 繁字防糊黑缩笔起始笔画数（默认 10）
    pub dense_stroke_threshold: usize,
}

/// L4 全字库统一校准模型（L1 + L2 + L3 完整打包）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MasterCalligraphyModel {
    pub master_id: String,
    pub script: String,
    pub stroke_grammar: MasterStrokeGrammar,
    pub radical_grammar: MasterRadicalGrammar,
    pub balance: BalanceConfig,
}

/// 40 核心部首规范清单（供诊断与测试校验完整覆盖）。
pub const PRIORITY_40_RADICALS: [RadicalKind; 40] = [
    RadicalKind::WaterLeft,
    RadicalKind::SpeechLeft,
    RadicalKind::PersonLeft,
    RadicalKind::Wood,
    RadicalKind::HandLeft,
    RadicalKind::Mouth,
    RadicalKind::Sun,
    RadicalKind::Moon,
    RadicalKind::Earth,
    RadicalKind::Jade,
    RadicalKind::Woman,
    RadicalKind::Heart,
    RadicalKind::Walk,
    RadicalKind::Roof,
    RadicalKind::Grass,
    RadicalKind::Bamboo,
    RadicalKind::Shelter,
    RadicalKind::Cliff,
    RadicalKind::StepLeft,
    RadicalKind::SilkLeft,
    RadicalKind::Grain,
    RadicalKind::Metal,
    RadicalKind::Fire,
    RadicalKind::Mountain,
    RadicalKind::Stone,
    RadicalKind::Eye,
    RadicalKind::Field,
    RadicalKind::Foot,
    RadicalKind::Shell,
    RadicalKind::Leaf,
    RadicalKind::Yawn,
    RadicalKind::TapRight,
    RadicalKind::Power,
    RadicalKind::Inch,
    RadicalKind::Axe,
    RadicalKind::Halberd,
    RadicalKind::Bird,
    RadicalKind::Horse,
    RadicalKind::Fish,
    RadicalKind::Rain,
];

/// 按汉字识别所属的 40 核心高频部首（同时覆盖正体/繁体与简体高频字及部首本身）。
pub fn detect_character_radical(ch: char) -> Option<RadicalKind> {
    match ch {
        '氵' | '永' | '江' | '河' | '海' | '湖' | '清' | '流' | '游' | '浪' | '满' | '滿'
        | '渔' | '漁' | '深' | '渡' | '潮' | '溪' | '池' | '波' | '浮' | '泊' | '治' | '法'
        | '酒' | '汉' | '漢' | '泽' | '澤' | '涛' | '濤' | '澜' | '瀾' | '渊' | '淵' | '济'
        | '濟' | '澄' | '湾' | '灣' | '涧' | '澗' | '潇' | '瀟' | '洒' | '灑' | '浅' | '淺'
        | '湿' | '濕' | '汤' | '湯' | '涌' | '湧' | '泉' | '洲' | '沙' | '沉' | '泛' | '染'
        | '润' | '潤' => Some(RadicalKind::WaterLeft),
        '言' | '讠' | '语' | '語' | '诗' | '詩' | '谢' | '謝' | '请' | '請' | '说' | '說'
        | '話' | '话' | '读' | '讀' | '记' | '記' | '词' | '詞' | '谦' | '謙' | '诚' | '誠'
        | '论' | '論' | '咏' | '詠' | '谱' | '譜' | '谈' | '談' | '调' | '調' | '识' | '識'
        | '许' | '許' | '访' | '訪' | '诏' | '詔' | '评' | '評' | '谋' | '謀' | '谓' | '謂'
        | '诺' | '諾' => Some(RadicalKind::SpeechLeft),
        '亻' | '仁' | '仙' | '僊' | '休' | '位' | '体' | '體' | '作' | '何' | '佛' | '佳'
        | '信' | '修' | '倚' | '停' | '儒' | '俯' | '仰' | '传' | '傳' | '伦' | '倫' | '侧'
        | '側' | '倾' | '傾' | '仅' | '僅' | '优' | '優' | '仪' | '儀' | '价' | '價' | '俊'
        | '侠' | '俠' | '仲' | '伯' | '似' | '伴' | '低' | '住' | '余' | '佩' | '借' | '傲' => {
            Some(RadicalKind::PersonLeft)
        }
        '木' | '林' | '森' | '松' | '柏' | '梅' | '柳' | '桃' | '枫' | '楓' | '桥' | '橋'
        | '树' | '樹' | '枝' | '相' | '格' | '楼' | '樓' | '极' | '極' | '本' | '末' | '杨'
        | '楊' | '荣' | '榮' | '乐' | '樂' | '标' | '標' | '样' | '樣' | '权' | '權' | '樱'
        | '櫻' | '栏' | '欄' | '机' | '機' | '構' | '构' | '横' | '橫' | '朴' | '樸' | '桐'
        | '桂' | '桑' | '梧' | '杏' | '李' | '杜' | '村' | '枕' | '枯' | '柴' | '根' | '梦'
        | '夢' => Some(RadicalKind::Wood),
        '扌' | '打' | '扶' | '折' | '抱' | '指' | '持' | '挥' | '揮' | '扬' | '揚' | '提'
        | '描' | '拂' | '摇' | '搖' | '揽' | '攬' | '抚' | '撫' | '摄' | '攝' | '担' | '擔'
        | '据' | '據' | '择' | '擇' | '扩' | '擴' | '摆' | '擺' | '拥' | '擁' | '挡' | '擋'
        | '击' | '擊' | '扫' | '掃' | '拨' | '撥' | '探' | '推' | '摘' | '携' | '攜' => {
            Some(RadicalKind::HandLeft)
        }
        '口' | '和' | '古' | '吟' | '听' | '聽' | '啼' | '鸣' | '鳴' | '味' | '呼' | '品'
        | '唱' | '喜' | '问' | '問' | '君' | '名' | '叹' | '嘆' | '唤' | '喚' | '响' | '響'
        | '啸' | '嘯' | '启' | '啟' | '园' | '園' | '国' | '國' | '图' | '圖' | '圆' | '圓'
        | '回' | '向' | '含' | '吹' | '周' | '唐' | '善' | '器' => Some(RadicalKind::Mouth),
        '日' | '明' | '时' | '時' | '春' | '映' | '晓' | '曉' | '景' | '晴' | '暮' | '晖'
        | '暉' | '旦' | '早' | '星' | '是' | '易' | '书' | '書' | '晋' | '晉' | '历' | '曆'
        | '暂' | '暫' | '旷' | '曠' | '暖' | '暗' | '畅' | '暢' | '晚' | '晨' | '暑' | '昭'
        | '晏' | '曲' | '更' | '曾' => Some(RadicalKind::Sun),
        '月' | '朗' | '朝' | '期' | '望' | '有' | '朋' | '服' | '胜' | '勝' | '朔' | '朦'
        | '胧' | '朧' | '青' | '能' | '脉' | '脈' | '脂' | '腾' | '騰' => {
            Some(RadicalKind::Moon)
        }
        '土' | '地' | '在' | '城' | '堂' | '墨' | '境' | '坐' | '坡' | '均' | '堪' | '场'
        | '場' | '坚' | '堅' | '执' | '執' | '报' | '報' | '尘' | '塵' | '坛' | '壇' | '壁'
        | '垣' | '培' | '基' | '塞' | '增' | '塔' | '塘' | '圣' | '聖' => {
            Some(RadicalKind::Earth)
        }
        '王' | '玉' | '珍' | '珠' | '琴' | '瑟' | '理' | '瑞' | '环' | '環' | '现' | '現'
        | '班' | '琼' | '瓊' | '瑶' | '瑤' | '璧' | '玺' | '璽' | '瑰' | '莹' | '瑩' | '珊'
        | '瑚' | '玲' | '珑' | '瓏' | '琢' | '琳' | '琅' | '琪' | '瑛' => {
            Some(RadicalKind::Jade)
        }
        '女' | '好' | '如' | '妙' | '始' | '姿' | '娥' | '婉' | '娴' | '嫻' | '娇' | '嬌'
        | '娟' | '嫣' | '妩' | '嫵' | '媚' | '嫁' | '婵' | '嬋' | '姝' | '妍' => {
            Some(RadicalKind::Woman)
        }
        '心' | '情' | '意' | '思' | '怀' | '懷' | '悠' | '愁' | '感' | '悟' | '性' | '快'
        | '悦' | '悅' | '静' | '靜' | '忘' | '忧' | '憂' | '怜' | '憐' | '忆' | '憶' | '宪'
        | '憲' | '恳' | '懇' | '悬' | '懸' | '恋' | '戀' | '态' | '態' | '庆' | '慶' | '愤'
        | '憤' | '念' | '志' | '忠' | '恩' | '息' | '惠' | '慈' | '慕' | '慧' | '恒' | '恆'
        | '惜' | '惟' => Some(RadicalKind::Heart),
        '辶' | '道' | '远' | '遠' | '近' | '追' | '通' | '过' | '過' | '还' | '還' | '迎'
        | '送' | '逢' | '造' | '逸' | '进' | '進' | '达' | '達' | '运' | '運' | '连' | '連'
        | '选' | '選' | '适' | '適' | '边' | '邊' | '迁' | '遷' | '迈' | '邁' | '迟' | '遲'
        | '遗' | '遺' | '遥' | '遙' | '遇' | '遍' | '途' | '逐' | '透' | '逝' | '退' | '迷'
        | '逍' => Some(RadicalKind::Walk),
        '宀' | '字' | '安' | '守' | '定' | '宜' | '客' | '室' | '宫' | '宮' | '家' | '寒'
        | '宿' | '寂' | '宁' | '寧' | '实' | '實' | '宽' | '寬' | '审' | '審' | '写' | '寫'
        | '宝' | '寶' | '宠' | '寵' | '察' | '寝' | '寢' | '宋' | '完' | '宏' | '宗' | '宣'
        | '容' | '密' | '富' | '寓' | '寄' | '寅' => Some(RadicalKind::Roof),
        '艹' | '花' | '草' | '兰' | '蘭' | '芳' | '落' | '苍' | '蒼' | '茫' | '荷' | '莲'
        | '蓮' | '茶' | '菊' | '若' | '茂' | '英' | '万' | '萬' | '叶' | '葉' | '华' | '華'
        | '艺' | '藝' | '药' | '藥' | '苏' | '蘇' | '蓝' | '藍' | '藏' | '芦' | '蘆' | '萧'
        | '蕭' | '蕴' | '蘊' | '蒙' | '茗' | '茵' | '芙' | '蓉' | '蒲' | '萍' | '藤' | '苔'
        | '芝' | '苇' | '葦' | '节' | '節' => Some(RadicalKind::Grass),
        '竹' | '笔' | '筆' | '笑' | '笛' | '篆' | '简' | '簡' | '篇' | '管' | '策' | '范'
        | '範' | '筑' | '築' | '笺' | '箋' | '笼' | '籠' | '筹' | '籌' | '签' | '簽' | '箫'
        | '簫' | '籁' | '籟' | '帘' | '簾' | '篮' | '籃' | '筝' | '箏' | '算' | '符' | '第'
        | '等' | '筋' | '筠' | '篁' | '笠' => Some(RadicalKind::Bamboo),
        '广' | '廣' | '序' | '庭' | '度' | '座' | '康' | '廊' | '庙' | '廟' | '应' | '應'
        | '废' | '廢' | '厅' | '廳' | '庞' | '龐' | '庐' | '廬' | '庄' | '莊' | '府' | '底'
        | '店' | '席' | '庵' | '庶' => Some(RadicalKind::Shelter),
        '厂' | '廠' | '厚' | '原' | '歷' | '雁' | '厌' | '厭' | '压' | '壓' | '厉' | '厲'
        | '厦' | '廈' | '厨' | '廚' | '厢' | '廂' | '厄' | '厘' => Some(RadicalKind::Cliff),
        '彳' | '行' | '往' | '征' | '律' | '徐' | '得' | '微' | '德' | '御' | '复' | '復'
        | '徵' | '后' | '後' | '从' | '從' | '彻' | '徹' | '徘' | '徊' | '徒' | '径' | '徑'
        | '待' | '彼' | '循' | '衡' => Some(RadicalKind::StepLeft),
        '纟' | '糹' | '糸' | '红' | '紅' | '绿' | '綠' | '纸' | '紙' | '纹' | '紋' | '细'
        | '細' | '绝' | '絕' | '绘' | '繪' | '经' | '經' | '缘' | '緣' | '翠' | '素' | '丝'
        | '絲' | '线' | '線' | '织' | '織' | '绣' | '繡' | '统' | '統' | '纪' | '紀' | '约'
        | '約' | '纯' | '純' | '结' | '結' | '绕' | '繞' | '继' | '繼' | '续' | '續' | '维'
        | '維' | '纲' | '綱' | '网' | '網' | '罗' | '羅' | '练' | '練' | '繁' | '紫' | '终'
        | '終' | '纵' | '縱' | '纷' | '紛' | '纳' | '納' => Some(RadicalKind::SilkLeft),
        '禾' | '秋' | '秀' | '私' | '移' | '程' | '稽' | '稳' | '穩' | '称' | '稱' | '种'
        | '種' | '积' | '積' | '谷' | '穀' | '稻' | '穗' | '穆' | '稿' | '稀' | '稠' | '秘'
        | '秦' | '香' | '季' => Some(RadicalKind::Grain),
        '金' | '钅' | '釒' | '钟' | '鐘' | '铭' | '銘' | '铁' | '鐵' | '银' | '銀' | '锦'
        | '錦' | '镜' | '鏡' | '锋' | '鋒' | '鉴' | '鑒' | '鑑' | '铜' | '銅' | '钢' | '鋼'
        | '钧' | '鈞' | '铃' | '鈴' | '锁' | '鎖' | '镇' | '鎮' | '铸' | '鑄' | '录' | '錄'
        | '钱' | '錢' | '错' | '錯' | '钓' | '釣' | '钗' | '釵' | '剑' | '劍' => {
            Some(RadicalKind::Metal)
        }
        '火' | '灯' | '燈' | '烟' | '煙' | '照' | '然' | '燕' | '烈' | '点' | '點' | '无'
        | '無' | '热' | '熱' | '烧' | '燒' | '烛' | '燭' | '灿' | '燦' | '烂' | '爛' | '营'
        | '營' | '炼' | '煉' | '炉' | '爐' | '焰' | '焕' | '煥' | '焦' | '熙' | '烹' | '焚'
        | '煌' | '炽' | '熾' => Some(RadicalKind::Fire),
        '山' | '岁' | '歲' | '岭' | '嶺' | '峰' | '峯' | '岚' | '嵐' | '岩' | '巖' | '幽'
        | '峻' | '崇' | '岳' | '嶽' | '岛' | '島' | '岗' | '崗' | '峡' | '峽' | '崭' | '嶄'
        | '峤' | '嶠' | '峦' | '巒' | '峭' | '嵯' | '峨' | '岸' | '崖' | '崩' | '嵩' | '岱' => {
            Some(RadicalKind::Mountain)
        }
        '石' | '砚' | '硯' | '碑' | '碧' | '破' | '砂' | '砌' | '磐' | '磨' | '硕' | '碩'
        | '确' | '確' | '码' | '碼' | '砖' | '磚' | '矶' | '磯' | '础' | '礎' | '碍' | '礙'
        | '矿' | '礦' | '砺' | '礪' | '砾' | '礫' | '磊' | '磋' | '礁' | '禅' | '禪' => {
            Some(RadicalKind::Stone)
        }
        '目' | '眠' | '看' | '眉' | '真' | '眼' | '眺' | '瞻' | '省' | '睡' | '睦' | '瞬'
        | '瞳' | '瞭' | '瞩' | '矚' | '盼' | '眷' | '眸' => Some(RadicalKind::Eye),
        '田' | '由' | '甲' | '申' | '界' | '留' | '画' | '畫' | '番' | '当' | '當' | '毕'
        | '畢' | '异' | '異' | '畴' | '疇' | '叠' | '疊' | '疆' | '畔' | '略' | '畏' => {
            Some(RadicalKind::Field)
        }
        '足' | '路' | '迹' | '跡' | '踏' | '跃' | '躍' | '践' | '踐' | '距' | '踪' | '蹤'
        | '踊' | '踴' | '踌' | '躊' | '躇' | '跨' | '跳' | '跪' | '蹊' => {
            Some(RadicalKind::Foot)
        }
        '贝' | '貝' | '贤' | '賢' | '贵' | '貴' | '赏' | '賞' | '赋' | '賦' | '质' | '質'
        | '贞' | '貞' | '财' | '財' | '货' | '貨' | '资' | '資' | '宾' | '賓' | '赞' | '贊'
        | '赠' | '贈' | '赢' | '贏' | '赖' | '賴' | '贺' | '賀' | '费' | '費' | '贯' | '貫'
        | '贪' | '貪' | '贫' | '貧' => Some(RadicalKind::Shell),
        '页' | '頁' | '风' | '風' | '顺' | '順' | '须' | '須' | '颂' | '頌' | '题' | '題'
        | '颜' | '顏' | '韵' | '韻' | '领' | '領' | '头' | '頭' | '顶' | '頂' | '项' | '項'
        | '预' | '預' | '颇' | '頗' | '频' | '頻' | '颗' | '顆' | '愿' | '願' | '类' | '類'
        | '顾' | '顧' | '显' | '顯' | '顿' | '頓' | '颁' | '頒' => Some(RadicalKind::Leaf),
        '欠' | '欢' | '歡' | '歌' | '欲' | '欣' | '次' | '欧' | '歐' | '款' | '歎' | '钦'
        | '欽' | '歇' | '歉' | '欺' => Some(RadicalKind::Yawn),
        '攵' | '故' | '政' | '敬' | '散' | '数' | '數' | '教' | '文' | '放' | '叙' | '敘'
        | '败' | '敗' | '敌' | '敵' | '整' | '敛' | '斂' | '敦' | '敏' | '敢' | '改' | '攻'
        | '效' | '收' | '牧' | '致' => Some(RadicalKind::TapRight),
        '力' | '功' | '助' | '动' | '動' | '势' | '勢' | '劲' | '勁' | '勇' | '务' | '務'
        | '劳' | '勞' | '勤' | '励' | '勵' | '劝' | '勸' | '办' | '辦' | '协' | '協' | '勃'
        | '勉' | '勒' | '加' | '努' => Some(RadicalKind::Power),
        '寸' | '对' | '對' | '寺' | '封' | '射' | '尊' | '寻' | '尋' | '导' | '導' | '寿'
        | '壽' | '专' | '專' | '将' | '將' | '耐' | '尉' => Some(RadicalKind::Inch),
        '斤' | '新' | '断' | '斷' | '所' | '斯' | '析' | '斩' | '斬' | '斥' | '斧' => {
            Some(RadicalKind::Axe)
        }
        '戈' | '我' | '成' | '咸' | '威' | '戒' | '戏' | '戲' | '战' | '戰' | '载' | '載'
        | '戴' | '截' | '几' | '幾' | '戚' | '或' | '武' | '戊' | '戍' => {
            Some(RadicalKind::Halberd)
        }
        '鸟' | '鳥' | '乌' | '烏' | '鹤' | '鶴' | '鸿' | '鴻' | '鸾' | '鸞' | '凤' | '鳳'
        | '鸥' | '鷗' | '鹅' | '鵝' | '鸭' | '鴨' | '鸦' | '鴉' | '鸳' | '鴛' | '鸯' | '鴦'
        | '鸽' | '鴿' | '鹰' | '鷹' | '鹭' | '鷺' | '鹃' | '鵑' | '鹏' | '鵬' | '莺' | '鶯'
        | '鹊' | '鵲' => Some(RadicalKind::Bird),
        '马' | '馬' | '驰' | '馳' | '驱' | '驅' | '驻' | '駐' | '骏' | '駿' | '骑' | '騎'
        | '惊' | '驚' | '驾' | '駕' | '驼' | '駝' | '驯' | '馴' | '骄' | '驕' | '验' | '驗'
        | '驿' | '驛' | '骤' | '驟' | '骋' | '騁' | '骚' | '騷' | '驹' | '駒' | '骥' | '驥' => {
            Some(RadicalKind::Horse)
        }
        '鱼' | '魚' | '鲁' | '魯' | '鲜' | '鮮' | '鲤' | '鯉' | '鲸' | '鯨' | '鲍' | '鮑'
        | '鲫' | '鯽' | '鳞' | '鱗' | '鳜' | '鱖' | '鲲' | '鯤' => Some(RadicalKind::Fish),
        '雨' | '霜' | '雪' | '云' | '雲' | '雷' | '露' | '霞' | '雾' | '霧' | '霁' | '霽'
        | '灵' | '靈' | '电' | '電' | '震' | '霍' | '霓' | '霖' | '霏' | '霰' | '霸' | '霹'
        | '雳' | '靂' | '零' | '需' => Some(RadicalKind::Rain),
        _ => None,
    }
}

/// L1 33 细分笔型自动识别（结合几何形态、位置、IDS 槽位与「雁不双飞」「双捺变反捺」经典互斥律）。
pub fn classify_fine_strokes(
    strokes: &[Vec<[f32; 2]>],
    coarse: &[StrokeKind],
    comp_slots: &[u8],
    structure_kind: StructureKind,
    primary_idx: usize,
    script: &str,
) -> Vec<FineStrokeKind> {
    let n = strokes.len();
    let mut out = Vec::with_capacity(n);
    let na_count = coarse.iter().filter(|k| **k == StrokeKind::Na).count();
    let mut lishu_wave_used = false;
    let mut primary_na_assigned = false;

    for (i, pts) in strokes.iter().enumerate() {
        let ck = coarse.get(i).copied().unwrap_or(StrokeKind::Heng);
        let p0 = pts.first().copied().unwrap_or([0.5, 0.5]);
        let p1 = pts.last().copied().unwrap_or([0.5, 0.5]);
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len = (dx * dx + dy * dy).sqrt();
        let is_primary = i == primary_idx;
        let slot = comp_slots.get(i).copied().unwrap_or(255);

        let fine = match ck {
            StrokeKind::Dian => {
                if p0[1] < 0.30 && p0[0] > 0.32 && p0[0] < 0.68 {
                    FineStrokeKind::DianTop
                } else if dy < -0.02 {
                    FineStrokeKind::DianTiao
                } else if dx < -0.02 {
                    FineStrokeKind::DianLeft
                } else if p0[0] < 0.42 {
                    FineStrokeKind::DianFacing
                } else if p0[0] > 0.62 {
                    FineStrokeKind::DianRight
                } else {
                    FineStrokeKind::DianOpposing
                }
            }
            StrokeKind::Heng => {
                if script == "lishu" && !lishu_wave_used && (is_primary || len >= 0.46) {
                    // 隶书「雁不双飞」：一字至多一笔主波横
                    lishu_wave_used = true;
                    FineStrokeKind::HengLishuWave
                } else if len >= 0.44 || is_primary {
                    if p0[1] > 0.68 {
                        FineStrokeKind::HengArchDown
                    } else if p0[1] < 0.36 {
                        FineStrokeKind::HengArchUp
                    } else {
                        FineStrokeKind::HengLong
                    }
                } else if p0[0] < 0.30 && dy.abs() < 0.08 {
                    FineStrokeKind::HengLeftTaper
                } else {
                    FineStrokeKind::HengShort
                }
            }
            StrokeKind::Shu => {
                if len < 0.26 {
                    FineStrokeKind::ShuShort
                } else if i == n.saturating_sub(1) && p0[0] > 0.38 && p0[0] < 0.64 && p1[1] > 0.72 {
                    FineStrokeKind::ShuXuanzhen
                } else if p0[0] < 0.36 && structure_kind.is_surround() {
                    FineStrokeKind::ShuArcLeft
                } else if p0[0] > 0.64 && structure_kind.is_surround() {
                    FineStrokeKind::ShuArcRight
                } else {
                    FineStrokeKind::ShuChuilu
                }
            }
            StrokeKind::Pie => {
                if dy.abs() < dx.abs() * 0.65 && len < 0.36 {
                    FineStrokeKind::PieShortFlat
                } else if dx.abs() < dy.abs() * 0.42 && len > 0.40 {
                    FineStrokeKind::PieVertical
                } else if len > 0.46 {
                    FineStrokeKind::PieOrchid
                } else {
                    FineStrokeKind::PieOblique
                }
            }
            StrokeKind::Na => {
                let is_left_rad = structure_kind == StructureKind::LeftRight && slot == 0;
                if is_left_rad || (na_count >= 2 && primary_na_assigned && !is_primary) {
                    // 「双捺变反捺 / 左旁捺变点」经典法则
                    FineStrokeKind::NaFan
                } else {
                    primary_na_assigned = true;
                    if dy < dx * 0.42 && p0[1] > 0.56 {
                        FineStrokeKind::NaFlat
                    } else {
                        FineStrokeKind::NaOblique
                    }
                }
            }
            StrokeKind::Zhe => {
                if pts.len() >= 3 {
                    let d0x = pts[1][0] - pts[0][0];
                    let d0y = pts[1][1] - pts[0][1];
                    if d0x.abs() >= d0y.abs() {
                        if pts.len() >= 4 {
                            FineStrokeKind::ZheHengGou
                        } else {
                            FineStrokeKind::ZheHeng
                        }
                    } else {
                        FineStrokeKind::ZheShu
                    }
                } else {
                    FineStrokeKind::ZheHeng
                }
            }
            StrokeKind::Gou => {
                if dx > 0.16 && dy > 0.34 {
                    FineStrokeKind::GouGe
                } else if dx > 0.28 && dy < 0.28 {
                    FineStrokeKind::GouWo
                } else if dx.abs() < 0.14 && dy > 0.35 {
                    FineStrokeKind::GouShu
                } else {
                    FineStrokeKind::GouWan
                }
            }
            StrokeKind::Ti => {
                if dy.abs() > dx.abs() * 0.85 {
                    FineStrokeKind::TiVertical
                } else {
                    FineStrokeKind::TiOblique
                }
            }
            StrokeKind::Wan => FineStrokeKind::GouWan,
        };
        out.push(fine);
    }
    out
}

fn default_radical_rules(master_id: &str, script: &str) -> Vec<RadicalRule> {
    let is_running = matches!(script, "xingshu" | "caoshu");
    let link = if is_running {
        match master_id {
            "wangduo" | "mi_fu" => 0.82,
            "erwang" => 0.72,
            _ => 0.64,
        }
    } else {
        0.10
    };
    let narrow = match master_id {
        "yan_zhenqing" => 0.36,
        "cao_quan" | "caoquan" | "lishu" => 0.42,
        "outi" | "ouyang_xun" => 0.31,
        "liuti" | "liu_gongquan" => 0.33,
        "mi_fu" | "wangduo" => 0.30,
        _ => 0.33,
    };
    PRIORITY_40_RADICALS
        .iter()
        .map(|&radical| {
            let (ws, hs, il, sh, gap): (f32, f32, f32, f32, f32) = match radical {
                RadicalKind::WaterLeft | RadicalKind::PersonLeft | RadicalKind::StepLeft => {
                    (narrow * 0.88, 0.90, link * 1.15, 0.032, 0.48)
                }
                RadicalKind::SpeechLeft | RadicalKind::HandLeft | RadicalKind::SilkLeft => {
                    (narrow * 0.92, 0.92, link * 1.10, 0.030, 0.50)
                }
                RadicalKind::Wood | RadicalKind::Grain | RadicalKind::Metal | RadicalKind::Fire => {
                    (narrow, 0.92, link * 0.75, 0.028, 0.48)
                }
                RadicalKind::Mouth | RadicalKind::Sun | RadicalKind::Eye | RadicalKind::Field => {
                    (0.36, 0.42, link * 0.45, 0.020, 0.52)
                }
                RadicalKind::Roof
                | RadicalKind::Grass
                | RadicalKind::Bamboo
                | RadicalKind::Rain => (0.92, 0.30, link * 0.55, 0.016, 0.50),
                RadicalKind::Walk => (0.94, 0.44, link * 0.80, 0.025, 0.48),
                RadicalKind::Halberd => (0.58, 0.96, link * 0.50, 0.024, 0.48),
                RadicalKind::Fish | RadicalKind::Bird | RadicalKind::Horse => {
                    (0.46, 0.88, link * 0.65, 0.022, 0.54)
                }
                _ => (narrow, 0.86, link * 0.60, 0.022, 0.48),
            };
            RadicalRule {
                radical,
                width_share: ws.clamp(0.24, 0.96),
                height_share: hs.clamp(0.22, 0.98),
                internal_linkage: il.clamp(0.0, 1.0),
                interlock_shift: sh,
                min_white_gap_ratio: gap,
            }
        })
        .collect()
}

/// L4 按名家 ID 与书体构造完整四级拆解模型（覆盖五大基准名家 + 五体通用美化器）。
pub fn resolve_master_model(master_id: &str, script: &str) -> MasterCalligraphyModel {
    let mid = master_id.to_ascii_lowercase();
    let sc = script.to_ascii_lowercase();

    let (stroke_grammar, balance, lr_narrow, top_cover, enc_core) = match mid.as_str() {
        // 1. 王羲之（二王）：切锋入纸、提按灵动、中宫紧收、左低右高 6°–8°
        "erwang" | "wang_xizhi" => (
            MasterStrokeGrammar {
                master_id: "erwang".into(),
                script: sc.clone(),
                heng_long: StrokeGrammarSpec {
                    width_profile: [0.92, 0.78, 1.06],
                    arch_bow: 0.020,
                    cant_bias_deg: 2.2,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.64,
                    exit_taper: 0.12,
                },
                heng_short: StrokeGrammarSpec {
                    width_profile: [0.88, 0.82, 0.98],
                    arch_bow: 0.012,
                    cant_bias_deg: 2.8,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.58,
                    exit_taper: 0.18,
                },
                heng_wave: StrokeGrammarSpec {
                    width_profile: [0.95, 0.82, 1.18],
                    arch_bow: -0.015,
                    cant_bias_deg: 1.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.52,
                    exit_taper: 0.40,
                },
                shu_xuanzhen: StrokeGrammarSpec {
                    width_profile: [1.04, 0.88, 0.14],
                    arch_bow: 0.006,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.62,
                    exit_taper: 0.94,
                },
                shu_chuilu: StrokeGrammarSpec {
                    width_profile: [1.04, 0.88, 1.06],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.60,
                    exit_taper: 0.15,
                },
                shu_arc: StrokeGrammarSpec {
                    width_profile: [0.98, 0.84, 0.96],
                    arch_bow: 0.022,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.58,
                    exit_taper: 0.25,
                },
                pie_oblique: StrokeGrammarSpec {
                    width_profile: [1.02, 0.80, 0.16],
                    arch_bow: 0.026,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.55,
                    exit_taper: 0.92,
                },
                na_oblique: StrokeGrammarSpec {
                    width_profile: [0.36, 0.86, 1.44],
                    arch_bow: -0.022,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 40.0,
                    square_shoulder: 0.52,
                    exit_taper: 0.78,
                },
                na_flat: StrokeGrammarSpec {
                    width_profile: [0.34, 0.84, 1.46],
                    arch_bow: -0.026,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 38.0,
                    square_shoulder: 0.54,
                    exit_taper: 0.80,
                },
                na_fan: StrokeGrammarSpec {
                    width_profile: [0.42, 0.92, 1.18],
                    arch_bow: 0.015,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.45,
                    exit_taper: 0.20,
                },
                dian: StrokeGrammarSpec {
                    width_profile: [0.36, 1.04, 0.78],
                    arch_bow: 0.012,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.48,
                    exit_taper: 0.28,
                },
                zhe: StrokeGrammarSpec {
                    width_profile: [0.96, 0.86, 1.10],
                    arch_bow: 0.010,
                    cant_bias_deg: 2.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.74,
                    exit_taper: 0.20,
                },
                gou_ge: StrokeGrammarSpec {
                    width_profile: [1.04, 0.84, 0.24],
                    arch_bow: 0.032,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.62,
                    exit_taper: 0.88,
                },
                ti: StrokeGrammarSpec {
                    width_profile: [1.06, 0.72, 0.16],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.56,
                    exit_taper: 0.92,
                },
            },
            BalanceConfig {
                zhonggong_tighten: 0.085,
                primary_extend: 0.11,
                secondary_restraint: 0.055,
                min_white_gap_ratio: 0.48,
                target_cog_y: 0.48,
                cog_lock_strength: 0.58,
                dense_stroke_threshold: 8,
            },
            0.90,
            1.04,
            0.92,
        ),
        // 2. 颜真卿（颜体）：横细竖粗、外拓饱满、宽博厚重、端庄稳沉
        "yan_zhenqing" | "yanti" => (
            MasterStrokeGrammar {
                master_id: "yan_zhenqing".into(),
                script: sc.clone(),
                heng_long: StrokeGrammarSpec {
                    width_profile: [0.84, 0.68, 1.12],
                    arch_bow: 0.022,
                    cant_bias_deg: 0.8,
                    entry_angle_deg: 40.0,
                    square_shoulder: 0.68,
                    exit_taper: 0.08,
                },
                heng_short: StrokeGrammarSpec {
                    width_profile: [0.82, 0.72, 1.04],
                    arch_bow: 0.015,
                    cant_bias_deg: 1.0,
                    entry_angle_deg: 40.0,
                    square_shoulder: 0.62,
                    exit_taper: 0.08,
                },
                heng_wave: StrokeGrammarSpec {
                    width_profile: [0.92, 0.76, 1.24],
                    arch_bow: -0.012,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 38.0,
                    square_shoulder: 0.60,
                    exit_taper: 0.35,
                },
                shu_xuanzhen: StrokeGrammarSpec {
                    width_profile: [1.18, 1.08, 0.18],
                    arch_bow: 0.004,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.65,
                    exit_taper: 0.90,
                },
                shu_chuilu: StrokeGrammarSpec {
                    width_profile: [1.18, 1.10, 1.18],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.64,
                    exit_taper: 0.08,
                },
                shu_arc: StrokeGrammarSpec {
                    width_profile: [1.14, 1.06, 1.12],
                    arch_bow: 0.028,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 40.0,
                    square_shoulder: 0.60,
                    exit_taper: 0.14,
                },
                pie_oblique: StrokeGrammarSpec {
                    width_profile: [1.06, 0.84, 0.18],
                    arch_bow: 0.022,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.56,
                    exit_taper: 0.90,
                },
                na_oblique: StrokeGrammarSpec {
                    width_profile: [0.38, 0.92, 1.48],
                    arch_bow: -0.020,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 38.0,
                    square_shoulder: 0.58,
                    exit_taper: 0.72,
                },
                na_flat: StrokeGrammarSpec {
                    width_profile: [0.36, 0.90, 1.50],
                    arch_bow: -0.024,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.58,
                    exit_taper: 0.74,
                },
                na_fan: StrokeGrammarSpec {
                    width_profile: [0.46, 0.98, 1.24],
                    arch_bow: 0.016,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 40.0,
                    square_shoulder: 0.48,
                    exit_taper: 0.15,
                },
                dian: StrokeGrammarSpec {
                    width_profile: [0.40, 1.12, 0.86],
                    arch_bow: 0.014,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.45,
                    exit_taper: 0.22,
                },
                zhe: StrokeGrammarSpec {
                    width_profile: [0.92, 0.86, 1.22],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.6,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.82,
                    exit_taper: 0.12,
                },
                gou_ge: StrokeGrammarSpec {
                    width_profile: [1.12, 0.94, 0.28],
                    arch_bow: 0.028,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.68,
                    exit_taper: 0.84,
                },
                ti: StrokeGrammarSpec {
                    width_profile: [1.10, 0.78, 0.18],
                    arch_bow: 0.006,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.58,
                    exit_taper: 0.90,
                },
            },
            BalanceConfig {
                zhonggong_tighten: -0.035, // 颜体筋骨外拓
                primary_extend: 0.10,
                secondary_restraint: 0.04,
                min_white_gap_ratio: 0.50,
                target_cog_y: 0.51,
                cog_lock_strength: 0.72,
                dense_stroke_threshold: 8,
            },
            0.94,
            1.06,
            0.96,
        ),
        // 2b. 欧阳询（欧楷·九成宫）：中宫极紧、瘦硬险峻、修长挺拔、高重心强扛肩
        "outi" | "ouyang_xun" => (
            MasterStrokeGrammar {
                master_id: "outi".into(),
                script: "kaishu".into(),
                heng_long: StrokeGrammarSpec {
                    width_profile: [0.92, 0.72, 0.98],
                    arch_bow: 0.016,
                    cant_bias_deg: 7.4,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.92,
                    exit_taper: 0.14,
                },
                heng_short: StrokeGrammarSpec {
                    width_profile: [0.88, 0.72, 0.94],
                    arch_bow: 0.014,
                    cant_bias_deg: 7.8,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.90,
                    exit_taper: 0.14,
                },
                heng_wave: StrokeGrammarSpec {
                    width_profile: [0.94, 0.74, 1.06],
                    arch_bow: 0.012,
                    cant_bias_deg: 7.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.90,
                    exit_taper: 0.16,
                },
                shu_xuanzhen: StrokeGrammarSpec {
                    width_profile: [1.02, 0.84, 0.12],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.90,
                    exit_taper: 0.96,
                },
                shu_chuilu: StrokeGrammarSpec {
                    width_profile: [1.02, 0.86, 0.98],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.88,
                    exit_taper: 0.14,
                },
                shu_arc: StrokeGrammarSpec {
                    width_profile: [1.00, 0.82, 0.94],
                    arch_bow: -0.026,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.88,
                    exit_taper: 0.20,
                },
                pie_oblique: StrokeGrammarSpec {
                    width_profile: [0.98, 0.74, 0.10],
                    arch_bow: 0.018,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.88,
                    exit_taper: 0.95,
                },
                na_oblique: StrokeGrammarSpec {
                    width_profile: [0.36, 0.82, 1.38],
                    arch_bow: -0.020,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.84,
                    exit_taper: 0.84,
                },
                na_flat: StrokeGrammarSpec {
                    width_profile: [0.34, 0.80, 1.42],
                    arch_bow: -0.022,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.84,
                    exit_taper: 0.86,
                },
                na_fan: StrokeGrammarSpec {
                    width_profile: [0.40, 0.88, 1.12],
                    arch_bow: 0.010,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.82,
                    exit_taper: 0.24,
                },
                dian: StrokeGrammarSpec {
                    width_profile: [0.32, 0.96, 0.70],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.84,
                    exit_taper: 0.34,
                },
                zhe: StrokeGrammarSpec {
                    width_profile: [0.94, 0.78, 1.06],
                    arch_bow: 0.006,
                    cant_bias_deg: 6.5,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.96,
                    exit_taper: 0.14,
                },
                gou_ge: StrokeGrammarSpec {
                    width_profile: [0.98, 0.80, 0.18],
                    arch_bow: 0.028,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.90,
                    exit_taper: 0.92,
                },
                ti: StrokeGrammarSpec {
                    width_profile: [0.98, 0.68, 0.12],
                    arch_bow: 0.006,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.88,
                    exit_taper: 0.95,
                },
            },
            BalanceConfig {
                zhonggong_tighten: 0.135,
                primary_extend: 0.15,
                secondary_restraint: 0.09,
                min_white_gap_ratio: 0.50,
                target_cog_y: 0.44,
                cog_lock_strength: 0.76,
                dense_stroke_threshold: 8,
            },
            0.84,
            1.02,
            0.86,
        ),
        // 2c. 柳公权（柳楷·玄秘塔）：骨节分明、两头重顿中腰提瘦、方整清刚、长枪大戟
        "liuti" | "liu_gongquan" => (
            MasterStrokeGrammar {
                master_id: "liuti".into(),
                script: "kaishu".into(),
                heng_long: StrokeGrammarSpec {
                    width_profile: [1.16, 0.62, 1.24],
                    arch_bow: 0.012,
                    cant_bias_deg: 5.2,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.88,
                    exit_taper: 0.10,
                },
                heng_short: StrokeGrammarSpec {
                    width_profile: [1.10, 0.64, 1.18],
                    arch_bow: 0.010,
                    cant_bias_deg: 5.6,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.86,
                    exit_taper: 0.12,
                },
                heng_wave: StrokeGrammarSpec {
                    width_profile: [1.14, 0.64, 1.26],
                    arch_bow: 0.010,
                    cant_bias_deg: 5.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.88,
                    exit_taper: 0.14,
                },
                shu_xuanzhen: StrokeGrammarSpec {
                    width_profile: [1.22, 0.78, 0.14],
                    arch_bow: 0.005,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.88,
                    exit_taper: 0.94,
                },
                shu_chuilu: StrokeGrammarSpec {
                    width_profile: [1.22, 0.78, 1.24],
                    arch_bow: 0.006,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.88,
                    exit_taper: 0.10,
                },
                shu_arc: StrokeGrammarSpec {
                    width_profile: [1.18, 0.76, 1.16],
                    arch_bow: -0.016,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.86,
                    exit_taper: 0.16,
                },
                pie_oblique: StrokeGrammarSpec {
                    width_profile: [1.16, 0.70, 0.12],
                    arch_bow: 0.016,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.86,
                    exit_taper: 0.94,
                },
                na_oblique: StrokeGrammarSpec {
                    width_profile: [0.40, 0.84, 1.48],
                    arch_bow: -0.022,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 43.0,
                    square_shoulder: 0.82,
                    exit_taper: 0.82,
                },
                na_flat: StrokeGrammarSpec {
                    width_profile: [0.38, 0.82, 1.50],
                    arch_bow: -0.024,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 43.0,
                    square_shoulder: 0.82,
                    exit_taper: 0.84,
                },
                na_fan: StrokeGrammarSpec {
                    width_profile: [0.46, 0.96, 1.24],
                    arch_bow: 0.010,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.82,
                    exit_taper: 0.22,
                },
                dian: StrokeGrammarSpec {
                    width_profile: [0.36, 1.08, 0.82],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.82,
                    exit_taper: 0.30,
                },
                zhe: StrokeGrammarSpec {
                    width_profile: [1.16, 0.72, 1.26],
                    arch_bow: 0.006,
                    cant_bias_deg: 4.8,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.94,
                    exit_taper: 0.12,
                },
                gou_ge: StrokeGrammarSpec {
                    width_profile: [1.18, 0.76, 0.20],
                    arch_bow: 0.024,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.88,
                    exit_taper: 0.90,
                },
                ti: StrokeGrammarSpec {
                    width_profile: [1.14, 0.66, 0.14],
                    arch_bow: 0.006,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.86,
                    exit_taper: 0.94,
                },
            },
            BalanceConfig {
                zhonggong_tighten: 0.115,
                primary_extend: 0.16,
                secondary_restraint: 0.08,
                min_white_gap_ratio: 0.50,
                target_cog_y: 0.49,
                cog_lock_strength: 0.74,
                dense_stroke_threshold: 8,
            },
            0.88,
            1.04,
            0.90,
        ),
        // 3. 曹全碑（汉隶）：扁方秀逸、蚕头燕尾、雁不双飞、波磔舒展
        "cao_quan" | "caoquan" | "lishu" => (
            MasterStrokeGrammar {
                master_id: "caoquan".into(),
                script: "lishu".into(),
                heng_long: StrokeGrammarSpec {
                    width_profile: [0.98, 0.84, 1.04],
                    arch_bow: 0.012,
                    cant_bias_deg: -1.5,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.36,
                    exit_taper: 0.12,
                },
                heng_short: StrokeGrammarSpec {
                    width_profile: [0.94, 0.84, 0.98],
                    arch_bow: 0.008,
                    cant_bias_deg: -1.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.34,
                    exit_taper: 0.12,
                },
                heng_wave: StrokeGrammarSpec {
                    width_profile: [1.12, 0.80, 1.46],
                    arch_bow: -0.032,
                    cant_bias_deg: -1.2,
                    entry_angle_deg: 35.0,
                    square_shoulder: 0.38,
                    exit_taper: 0.72,
                },
                shu_xuanzhen: StrokeGrammarSpec {
                    width_profile: [0.96, 0.86, 0.88],
                    arch_bow: 0.006,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.32,
                    exit_taper: 0.18,
                },
                shu_chuilu: StrokeGrammarSpec {
                    width_profile: [0.98, 0.88, 0.96],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.32,
                    exit_taper: 0.14,
                },
                shu_arc: StrokeGrammarSpec {
                    width_profile: [0.96, 0.86, 0.92],
                    arch_bow: 0.024,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.32,
                    exit_taper: 0.18,
                },
                pie_oblique: StrokeGrammarSpec {
                    width_profile: [0.96, 0.84, 0.56],
                    arch_bow: 0.034,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.34,
                    exit_taper: 0.52,
                },
                na_oblique: StrokeGrammarSpec {
                    width_profile: [0.42, 0.86, 1.50],
                    arch_bow: -0.030,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 35.0,
                    square_shoulder: 0.38,
                    exit_taper: 0.78,
                },
                na_flat: StrokeGrammarSpec {
                    width_profile: [0.40, 0.84, 1.52],
                    arch_bow: -0.034,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 35.0,
                    square_shoulder: 0.38,
                    exit_taper: 0.80,
                },
                na_fan: StrokeGrammarSpec {
                    width_profile: [0.48, 0.94, 1.20],
                    arch_bow: 0.012,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.35,
                    exit_taper: 0.20,
                },
                dian: StrokeGrammarSpec {
                    width_profile: [0.44, 1.06, 0.82],
                    arch_bow: 0.010,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.30,
                    exit_taper: 0.24,
                },
                zhe: StrokeGrammarSpec {
                    width_profile: [0.96, 0.86, 1.02],
                    arch_bow: 0.008,
                    cant_bias_deg: -1.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.42,
                    exit_taper: 0.16,
                },
                gou_ge: StrokeGrammarSpec {
                    width_profile: [1.00, 0.86, 0.62],
                    arch_bow: 0.026,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.36,
                    exit_taper: 0.56,
                },
                ti: StrokeGrammarSpec {
                    width_profile: [1.00, 0.76, 0.28],
                    arch_bow: 0.008,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 36.0,
                    square_shoulder: 0.36,
                    exit_taper: 0.82,
                },
            },
            BalanceConfig {
                zhonggong_tighten: 0.055,
                primary_extend: 0.14,
                secondary_restraint: 0.06,
                min_white_gap_ratio: 0.50,
                target_cog_y: 0.50,
                cog_lock_strength: 0.76,
                dense_stroke_threshold: 8,
            },
            0.96,
            1.10,
            0.90,
        ),
        // 4. 米芾（米体）：八面出锋、刷字痛快、欹侧险峻、重心摆荡后精准救回
        "mi_fu" | "mifu" => (
            MasterStrokeGrammar {
                master_id: "mi_fu".into(),
                script: sc.clone(),
                heng_long: StrokeGrammarSpec {
                    width_profile: [0.96, 0.74, 1.14],
                    arch_bow: 0.024,
                    cant_bias_deg: 3.6,
                    entry_angle_deg: 47.0,
                    square_shoulder: 0.78,
                    exit_taper: 0.22,
                },
                heng_short: StrokeGrammarSpec {
                    width_profile: [0.94, 0.78, 1.06],
                    arch_bow: 0.016,
                    cant_bias_deg: 4.0,
                    entry_angle_deg: 47.0,
                    square_shoulder: 0.74,
                    exit_taper: 0.24,
                },
                heng_wave: StrokeGrammarSpec {
                    width_profile: [0.98, 0.78, 1.24],
                    arch_bow: -0.016,
                    cant_bias_deg: 2.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.68,
                    exit_taper: 0.45,
                },
                shu_xuanzhen: StrokeGrammarSpec {
                    width_profile: [1.10, 0.86, 0.14],
                    arch_bow: 0.010,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 47.0,
                    square_shoulder: 0.76,
                    exit_taper: 0.94,
                },
                shu_chuilu: StrokeGrammarSpec {
                    width_profile: [1.12, 0.88, 1.10],
                    arch_bow: 0.012,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 47.0,
                    square_shoulder: 0.74,
                    exit_taper: 0.18,
                },
                shu_arc: StrokeGrammarSpec {
                    width_profile: [1.04, 0.82, 0.98],
                    arch_bow: 0.026,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 47.0,
                    square_shoulder: 0.70,
                    exit_taper: 0.26,
                },
                pie_oblique: StrokeGrammarSpec {
                    width_profile: [1.08, 0.76, 0.14],
                    arch_bow: 0.028,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 48.0,
                    square_shoulder: 0.66,
                    exit_taper: 0.94,
                },
                na_oblique: StrokeGrammarSpec {
                    width_profile: [0.34, 0.86, 1.48],
                    arch_bow: -0.024,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.66,
                    exit_taper: 0.82,
                },
                na_flat: StrokeGrammarSpec {
                    width_profile: [0.32, 0.84, 1.48],
                    arch_bow: -0.028,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.64,
                    exit_taper: 0.82,
                },
                na_fan: StrokeGrammarSpec {
                    width_profile: [0.44, 0.94, 1.24],
                    arch_bow: 0.018,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.56,
                    exit_taper: 0.22,
                },
                dian: StrokeGrammarSpec {
                    width_profile: [0.34, 1.08, 0.82],
                    arch_bow: 0.014,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 48.0,
                    square_shoulder: 0.62,
                    exit_taper: 0.34,
                },
                zhe: StrokeGrammarSpec {
                    width_profile: [1.02, 0.84, 1.16],
                    arch_bow: 0.012,
                    cant_bias_deg: 3.2,
                    entry_angle_deg: 48.0,
                    square_shoulder: 0.86,
                    exit_taper: 0.22,
                },
                gou_ge: StrokeGrammarSpec {
                    width_profile: [1.08, 0.82, 0.22],
                    arch_bow: 0.036,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 48.0,
                    square_shoulder: 0.72,
                    exit_taper: 0.90,
                },
                ti: StrokeGrammarSpec {
                    width_profile: [1.10, 0.70, 0.14],
                    arch_bow: 0.010,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 48.0,
                    square_shoulder: 0.68,
                    exit_taper: 0.94,
                },
            },
            BalanceConfig {
                zhonggong_tighten: 0.095,
                primary_extend: 0.13,
                secondary_restraint: 0.065,
                min_white_gap_ratio: 0.46,
                target_cog_y: 0.47,
                cog_lock_strength: 0.54,
                dense_stroke_threshold: 8,
            },
            0.86,
            1.02,
            0.90,
        ),
        // 5. 王铎：涨墨浓黑实芯 + 枯笔锐利飞白、轴线蛇行、气势磅礴
        "wangduo" | "wang_duo" => (
            MasterStrokeGrammar {
                master_id: "wangduo".into(),
                script: sc.clone(),
                heng_long: StrokeGrammarSpec {
                    width_profile: [1.02, 0.84, 1.16],
                    arch_bow: 0.022,
                    cant_bias_deg: 2.8,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.72,
                    exit_taper: 0.18,
                },
                heng_short: StrokeGrammarSpec {
                    width_profile: [0.98, 0.86, 1.08],
                    arch_bow: 0.014,
                    cant_bias_deg: 3.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.66,
                    exit_taper: 0.20,
                },
                heng_wave: StrokeGrammarSpec {
                    width_profile: [1.04, 0.86, 1.28],
                    arch_bow: -0.018,
                    cant_bias_deg: 1.5,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.62,
                    exit_taper: 0.42,
                },
                shu_xuanzhen: StrokeGrammarSpec {
                    width_profile: [1.14, 0.94, 0.16],
                    arch_bow: 0.012,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.70,
                    exit_taper: 0.92,
                },
                shu_chuilu: StrokeGrammarSpec {
                    width_profile: [1.16, 0.96, 1.14],
                    arch_bow: 0.014,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.68,
                    exit_taper: 0.16,
                },
                shu_arc: StrokeGrammarSpec {
                    width_profile: [1.08, 0.90, 1.02],
                    arch_bow: 0.030,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 45.0,
                    square_shoulder: 0.64,
                    exit_taper: 0.22,
                },
                pie_oblique: StrokeGrammarSpec {
                    width_profile: [1.10, 0.82, 0.16],
                    arch_bow: 0.030,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.62,
                    exit_taper: 0.92,
                },
                na_oblique: StrokeGrammarSpec {
                    width_profile: [0.38, 0.90, 1.48],
                    arch_bow: -0.022,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 42.0,
                    square_shoulder: 0.60,
                    exit_taper: 0.78,
                },
                na_flat: StrokeGrammarSpec {
                    width_profile: [0.36, 0.88, 1.48],
                    arch_bow: -0.026,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 40.0,
                    square_shoulder: 0.60,
                    exit_taper: 0.78,
                },
                na_fan: StrokeGrammarSpec {
                    width_profile: [0.46, 0.98, 1.26],
                    arch_bow: 0.018,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 44.0,
                    square_shoulder: 0.52,
                    exit_taper: 0.20,
                },
                dian: StrokeGrammarSpec {
                    width_profile: [0.38, 1.12, 0.86],
                    arch_bow: 0.014,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.56,
                    exit_taper: 0.28,
                },
                zhe: StrokeGrammarSpec {
                    width_profile: [1.06, 0.90, 1.18],
                    arch_bow: 0.012,
                    cant_bias_deg: 2.5,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.80,
                    exit_taper: 0.20,
                },
                gou_ge: StrokeGrammarSpec {
                    width_profile: [1.12, 0.88, 0.24],
                    arch_bow: 0.034,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.68,
                    exit_taper: 0.88,
                },
                ti: StrokeGrammarSpec {
                    width_profile: [1.12, 0.74, 0.16],
                    arch_bow: 0.010,
                    cant_bias_deg: 0.0,
                    entry_angle_deg: 46.0,
                    square_shoulder: 0.62,
                    exit_taper: 0.92,
                },
            },
            BalanceConfig {
                zhonggong_tighten: 0.075,
                primary_extend: 0.13,
                secondary_restraint: 0.055,
                min_white_gap_ratio: 0.46,
                target_cog_y: 0.49,
                cog_lock_strength: 0.50,
                dense_stroke_threshold: 8,
            },
            0.88,
            1.04,
            0.91,
        ),
        // 五体通用美化器（Universal 5-Script Beautifier）
        _ => {
            let (cant, sq, zhong, ext, cog_y) = match sc.as_str() {
                "kaishu" => (2.0, 0.66, 0.080, 0.10, 0.49),
                "xingshu" => (3.0, 0.62, 0.085, 0.12, 0.48),
                "lishu" => (-1.2, 0.36, 0.055, 0.14, 0.50),
                "zhuanshu" => (0.0, 0.12, 0.040, 0.04, 0.48),
                "caoshu" => (3.2, 0.54, 0.090, 0.13, 0.48),
                _ => (2.0, 0.60, 0.075, 0.10, 0.49),
            };
            let is_seal = sc == "zhuanshu";
            let is_li = sc == "lishu";
            (
                MasterStrokeGrammar {
                    master_id: if mid.is_empty() { sc.clone() } else { mid },
                    script: sc.clone(),
                    heng_long: StrokeGrammarSpec {
                        width_profile: if is_seal {
                            [0.98, 0.98, 0.98]
                        } else {
                            [0.92, 0.80, 1.06]
                        },
                        arch_bow: if is_seal { 0.0 } else { 0.018 },
                        cant_bias_deg: cant,
                        entry_angle_deg: if is_li { 36.0 } else { 43.0 },
                        square_shoulder: sq,
                        exit_taper: if is_seal { 0.0 } else { 0.12 },
                    },
                    heng_short: StrokeGrammarSpec {
                        width_profile: if is_seal {
                            [0.98, 0.98, 0.98]
                        } else {
                            [0.88, 0.82, 0.98]
                        },
                        arch_bow: if is_seal { 0.0 } else { 0.012 },
                        cant_bias_deg: cant,
                        entry_angle_deg: if is_li { 36.0 } else { 43.0 },
                        square_shoulder: sq * 0.9,
                        exit_taper: if is_seal { 0.0 } else { 0.14 },
                    },
                    heng_wave: StrokeGrammarSpec {
                        width_profile: [1.10, 0.80, 1.44],
                        arch_bow: -0.030,
                        cant_bias_deg: -1.0,
                        entry_angle_deg: 36.0,
                        square_shoulder: 0.38,
                        exit_taper: 0.72,
                    },
                    shu_xuanzhen: StrokeGrammarSpec {
                        width_profile: if is_seal {
                            [0.98, 0.98, 0.96]
                        } else {
                            [1.04, 0.90, 0.15]
                        },
                        arch_bow: 0.005,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 43.0,
                        square_shoulder: sq,
                        exit_taper: if is_seal { 0.05 } else { 0.92 },
                    },
                    shu_chuilu: StrokeGrammarSpec {
                        width_profile: if is_seal {
                            [0.98, 0.98, 0.98]
                        } else {
                            [1.04, 0.90, 1.06]
                        },
                        arch_bow: 0.006,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 43.0,
                        square_shoulder: sq,
                        exit_taper: 0.12,
                    },
                    shu_arc: StrokeGrammarSpec {
                        width_profile: [1.00, 0.88, 0.96],
                        arch_bow: 0.020,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 42.0,
                        square_shoulder: sq * 0.9,
                        exit_taper: 0.20,
                    },
                    pie_oblique: StrokeGrammarSpec {
                        width_profile: if is_seal {
                            [0.98, 0.98, 0.94]
                        } else {
                            [1.02, 0.80, 0.16]
                        },
                        arch_bow: 0.024,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 44.0,
                        square_shoulder: sq * 0.85,
                        exit_taper: if is_seal { 0.08 } else { 0.92 },
                    },
                    na_oblique: StrokeGrammarSpec {
                        width_profile: if is_seal {
                            [0.98, 0.98, 0.94]
                        } else {
                            [0.36, 0.86, 1.45]
                        },
                        arch_bow: -0.022,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 40.0,
                        square_shoulder: sq * 0.85,
                        exit_taper: if is_seal { 0.08 } else { 0.78 },
                    },
                    na_flat: StrokeGrammarSpec {
                        width_profile: [0.35, 0.85, 1.46],
                        arch_bow: -0.026,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 38.0,
                        square_shoulder: sq * 0.85,
                        exit_taper: 0.78,
                    },
                    na_fan: StrokeGrammarSpec {
                        width_profile: [0.44, 0.94, 1.20],
                        arch_bow: 0.014,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 42.0,
                        square_shoulder: 0.45,
                        exit_taper: 0.20,
                    },
                    dian: StrokeGrammarSpec {
                        width_profile: [0.38, 1.06, 0.80],
                        arch_bow: 0.012,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 44.0,
                        square_shoulder: 0.46,
                        exit_taper: 0.26,
                    },
                    zhe: StrokeGrammarSpec {
                        width_profile: if is_seal {
                            [0.98, 0.98, 0.98]
                        } else {
                            [0.96, 0.86, 1.12]
                        },
                        arch_bow: 0.008,
                        cant_bias_deg: cant * 0.8,
                        entry_angle_deg: 44.0,
                        square_shoulder: (sq + 0.12).min(0.92),
                        exit_taper: 0.16,
                    },
                    gou_ge: StrokeGrammarSpec {
                        width_profile: [1.04, 0.86, 0.24],
                        arch_bow: 0.030,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 44.0,
                        square_shoulder: sq,
                        exit_taper: 0.88,
                    },
                    ti: StrokeGrammarSpec {
                        width_profile: [1.04, 0.74, 0.16],
                        arch_bow: 0.008,
                        cant_bias_deg: 0.0,
                        entry_angle_deg: 44.0,
                        square_shoulder: sq * 0.85,
                        exit_taper: 0.92,
                    },
                },
                BalanceConfig {
                    zhonggong_tighten: zhong,
                    primary_extend: ext,
                    secondary_restraint: 0.05,
                    min_white_gap_ratio: 0.48,
                    target_cog_y: cog_y,
                    cog_lock_strength: 0.62,
                    dense_stroke_threshold: 8,
                },
                0.91,
                1.04,
                0.92,
            )
        }
    };

    let rules = default_radical_rules(&stroke_grammar.master_id, &sc);
    MasterCalligraphyModel {
        master_id: stroke_grammar.master_id.clone(),
        script: sc,
        radical_grammar: MasterRadicalGrammar {
            master_id: stroke_grammar.master_id.clone(),
            left_narrow_scale: lr_narrow,
            top_cover_scale: top_cover,
            enclosure_core_scale: enc_core,
            rules,
        },
        stroke_grammar,
        balance,
    }
}

/// 繁字防糊黑缩笔系数（>= 10 画起平滑收细，>= 18 画收至 0.72x，确保「墨、龍、霜、寒」内部透白清晰）。
pub fn compute_dense_char_width_scale(stroke_count: usize, threshold: usize) -> f32 {
    if stroke_count <= threshold {
        return 1.0;
    }
    let extra = (stroke_count - threshold) as f32;
    (1.0 - (extra * 0.032).min(0.28)).clamp(0.72, 1.0)
}

/// L3 结字视觉平衡诊断报告（用于校验重心锁与布白防堵死）。
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VisualBalanceReport {
    pub cog_x: f32,
    pub cog_y: f32,
    pub left_right_torque: f32,
    pub min_parallel_gap: f32,
    pub adjusted_parallel_gaps: usize,
    pub dense_width_scale: f32,
    /// V11.1：多横叠压防粘连缩笔系数（>=3 横 0.86x，>=4 横 0.78x），防止「年/春/暮」上方横画挤成黑团。
    pub horiz_stack_scale: f32,
}

fn compute_visual_centroid(strokes: &[Vec<[f32; 2]>]) -> (f32, f32, f32) {
    let mut w_sum = 0.0f32;
    let mut wx = 0.0f32;
    let mut wy = 0.0f32;
    for st in strokes {
        if st.len() == 1 {
            w_sum += 0.05;
            wx += st[0][0] * 0.05;
            wy += st[0][1] * 0.05;
            continue;
        }
        for w in st.windows(2) {
            let dx = w[1][0] - w[0][0];
            let dy = w[1][1] - w[0][1];
            let seg = (dx * dx + dy * dy).sqrt().max(0.01);
            let mx = (w[0][0] + w[1][0]) * 0.5;
            let my = (w[0][1] + w[1][1]) * 0.5;
            w_sum += seg;
            wx += mx * seg;
            wy += my * seg;
        }
    }
    if w_sum <= 1e-5 {
        return (0.5, 0.5, 0.0);
    }
    let cx = wx / w_sum;
    let cy = wy / w_sum;
    let mut torque = 0.0f32;
    for st in strokes {
        for w in st.windows(2) {
            let seg = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2))
                .sqrt()
                .max(0.01);
            let mx = (w[0][0] + w[1][0]) * 0.5;
            torque += (mx - cx) * seg;
        }
    }
    (cx, cy, torque / w_sum)
}

/// L3 结字视觉平衡与重心求解器（黄金中宫收放 + 部首穿插避让 + 平行布白防堵死 + 实时视觉重心锁）。
#[allow(clippy::too_many_arguments)]
pub fn solve_character_visual_balance(
    ch: char,
    strokes: &mut [Vec<[f32; 2]>],
    fine_kinds: &[FineStrokeKind],
    comp_slots: &[u8],
    structure_kind: StructureKind,
    primary_idx: usize,
    model: &MasterCalligraphyModel,
    dna: &MasterStyleDNA,
    stroke_w_norm: f32,
) -> VisualBalanceReport {
    let n = strokes.len();
    let dense_width_scale = compute_dense_char_width_scale(n, model.balance.dense_stroke_threshold);
    if n == 0 {
        return VisualBalanceReport {
            cog_x: 0.5,
            cog_y: 0.5,
            left_right_torque: 0.0,
            min_parallel_gap: 1.0,
            adjusted_parallel_gaps: 0,
            dense_width_scale,
            horiz_stack_scale: 1.0,
        };
    }

    // 1. L2 部首避让穿插（若识别出 40 核心部首）
    let rad_opt = detect_character_radical(ch);
    let rad_rule = rad_opt.and_then(|rk| {
        model
            .radical_grammar
            .rules
            .iter()
            .find(|r| r.radical == rk)
            .copied()
    });
    let shift = rad_rule.map(|r| r.interlock_shift).unwrap_or(0.012);
    match structure_kind {
        StructureKind::LeftRight => {
            let left_narrow =
                (1.0 + (model.radical_grammar.left_narrow_scale - 1.0) * 0.38).clamp(0.88, 1.04);
            // 计算左旁水平中心，仅在左旁有独立笔画时微幅收窄（左收右放）
            let mut l_min = 1.0f32;
            let mut l_max = 0.0f32;
            for (si, st) in strokes.iter().enumerate() {
                if comp_slots.get(si).copied().unwrap_or(255) == 0 {
                    for p in st {
                        l_min = l_min.min(p[0]);
                        l_max = l_max.max(p[0]);
                    }
                }
            }
            let l_cx = if l_max > l_min + 0.02 {
                0.5 * (l_min + l_max)
            } else {
                0.24
            };
            for (si, st) in strokes.iter_mut().enumerate() {
                let slot = comp_slots.get(si).copied().unwrap_or(255);
                if slot == 0 {
                    for p in st.iter_mut() {
                        if (left_narrow - 1.0).abs() > 1e-3 {
                            p[0] = (l_cx + (p[0] - l_cx) * left_narrow).clamp(0.04, 0.96);
                        }
                        if rad_rule.is_some() && p[0] > 0.34 {
                            p[0] = (p[0] - shift * 0.55).clamp(0.04, 0.96);
                        }
                    }
                } else if slot == 1 && rad_rule.is_some() {
                    // 右部左侧向中宫微穿插
                    for p in st.iter_mut() {
                        if p[0] < 0.56 {
                            p[0] = (p[0] - shift * 0.25).clamp(0.04, 0.96);
                        }
                    }
                }
            }
        }
        StructureKind::TopBottom => {
            // 上下结构：应用名家上盖宽窄比（top_cover_scale）与上下穿插避让
            let top_scale =
                (1.0 + (model.radical_grammar.top_cover_scale - 1.0) * 0.32).clamp(0.92, 1.08);
            for (si, st) in strokes.iter_mut().enumerate() {
                let slot = comp_slots.get(si).copied().unwrap_or(255);
                if slot == 0 {
                    for p in st.iter_mut() {
                        if (top_scale - 1.0).abs() > 1e-3 {
                            p[0] = (0.5 + (p[0] - 0.5) * top_scale).clamp(0.04, 0.96);
                        }
                        if rad_rule.is_some() && p[1] > 0.30 {
                            p[1] = (p[1] - shift * 0.35).clamp(0.04, 0.96);
                        }
                    }
                } else if slot == 1 && rad_rule.is_some() {
                    for p in st.iter_mut() {
                        if p[1] < 0.52 {
                            p[1] = (p[1] - shift * 0.22).clamp(0.04, 0.96);
                        }
                    }
                }
            }
        }
        StructureKind::SurroundFull
        | StructureKind::SurroundAbove
        | StructureKind::SurroundBelow
        | StructureKind::SurroundLeft
        | StructureKind::SurroundUpperLeft
        | StructureKind::SurroundUpperRight
        | StructureKind::SurroundLowerLeft => {
            // 包围/半包围全 7 类 IDS 护栏：先按名家内芯倍率收束，再沿被包围侧施加方向性呼吸间隙防贴壁粘连
            let core_scale =
                (1.0 + (model.radical_grammar.enclosure_core_scale - 1.0) * 0.38).clamp(0.88, 1.02);
            let mut f_min_x = 1.0f32;
            let mut f_min_y = 1.0f32;
            let mut f_max_x = 0.0f32;
            let mut f_max_y = 0.0f32;
            let mut has_frame = false;
            let mut sum_x = 0.0f32;
            let mut sum_y = 0.0f32;
            let mut c_min_x = 1.0f32;
            let mut c_min_y = 1.0f32;
            let mut c_max_x = 0.0f32;
            let mut c_max_y = 0.0f32;
            let mut cnt = 0usize;
            for (si, st) in strokes.iter().enumerate() {
                let slot = comp_slots.get(si).copied().unwrap_or(255);
                if slot == 0 {
                    for p in st {
                        f_min_x = f_min_x.min(p[0]);
                        f_min_y = f_min_y.min(p[1]);
                        f_max_x = f_max_x.max(p[0]);
                        f_max_y = f_max_y.max(p[1]);
                        has_frame = true;
                    }
                } else if slot == 1 {
                    for p in st {
                        sum_x += p[0];
                        sum_y += p[1];
                        c_min_x = c_min_x.min(p[0]);
                        c_min_y = c_min_y.min(p[1]);
                        c_max_x = c_max_x.max(p[0]);
                        c_max_y = c_max_y.max(p[1]);
                        cnt += 1;
                    }
                }
            }
            if cnt > 0 {
                if (core_scale - 1.0).abs() > 1e-3 {
                    let cx = sum_x / cnt as f32;
                    let cy = sum_y / cnt as f32;
                    c_min_x = 1.0;
                    c_min_y = 1.0;
                    c_max_x = 0.0;
                    c_max_y = 0.0;
                    for (si, st) in strokes.iter_mut().enumerate() {
                        if comp_slots.get(si).copied().unwrap_or(255) == 1 {
                            for p in st.iter_mut() {
                                p[0] = (cx + (p[0] - cx) * core_scale).clamp(0.04, 0.96);
                                p[1] = (cy + (p[1] - cy) * core_scale).clamp(0.04, 0.96);
                                c_min_x = c_min_x.min(p[0]);
                                c_min_y = c_min_y.min(p[1]);
                                c_max_x = c_max_x.max(p[0]);
                                c_max_y = c_max_y.max(p[1]);
                            }
                        }
                    }
                }
                if has_frame {
                    // 方向性呼吸间隙（覆盖 ⿴/⿵/⿶/⿷/⿸/⿹/⿺，仅推离封闭侧，保留开口侧舒展）
                    let min_gap = (stroke_w_norm * 0.52).clamp(0.028, 0.055);
                    let mut shift_x = 0.0f32;
                    let mut shift_y = 0.0f32;
                    let enclose_left = matches!(
                        structure_kind,
                        StructureKind::SurroundFull
                            | StructureKind::SurroundAbove
                            | StructureKind::SurroundBelow
                            | StructureKind::SurroundLeft
                            | StructureKind::SurroundUpperLeft
                            | StructureKind::SurroundLowerLeft
                    );
                    let enclose_right = matches!(
                        structure_kind,
                        StructureKind::SurroundFull
                            | StructureKind::SurroundAbove
                            | StructureKind::SurroundBelow
                            | StructureKind::SurroundUpperRight
                    );
                    let enclose_top = matches!(
                        structure_kind,
                        StructureKind::SurroundFull
                            | StructureKind::SurroundAbove
                            | StructureKind::SurroundLeft
                            | StructureKind::SurroundUpperLeft
                            | StructureKind::SurroundUpperRight
                    );
                    let enclose_bottom = matches!(
                        structure_kind,
                        StructureKind::SurroundFull
                            | StructureKind::SurroundBelow
                            | StructureKind::SurroundLeft
                            | StructureKind::SurroundLowerLeft
                    );
                    // 若双侧封闭且内芯宽/高已超可用内腔，先温和缩进再施加方向性推离，避免双侧推力相互抵消
                    let mut fit_sx = 1.0f32;
                    let mut fit_sy = 1.0f32;
                    let core_w = (c_max_x - c_min_x).max(1e-4);
                    let core_h = (c_max_y - c_min_y).max(1e-4);
                    if enclose_left && enclose_right {
                        let avail_w = (f_max_x - f_min_x - 2.0 * min_gap).max(0.08);
                        if core_w > avail_w {
                            fit_sx = (avail_w / core_w).clamp(0.84, 1.0);
                        }
                    }
                    if enclose_top && enclose_bottom {
                        let avail_h = (f_max_y - f_min_y - 2.0 * min_gap).max(0.08);
                        if core_h > avail_h {
                            fit_sy = (avail_h / core_h).clamp(0.84, 1.0);
                        }
                    }
                    let c_mid_x = 0.5 * (c_min_x + c_max_x);
                    let c_mid_y = 0.5 * (c_min_y + c_max_y);
                    let eff_min_x = c_mid_x + (c_min_x - c_mid_x) * fit_sx;
                    let eff_max_x = c_mid_x + (c_max_x - c_mid_x) * fit_sx;
                    let eff_min_y = c_mid_y + (c_min_y - c_mid_y) * fit_sy;
                    let eff_max_y = c_mid_y + (c_max_y - c_mid_y) * fit_sy;
                    let max_nudge = 0.055f32;
                    if enclose_left && eff_min_x < f_min_x + min_gap {
                        shift_x += ((f_min_x + min_gap) - eff_min_x).min(max_nudge);
                    }
                    if enclose_right && eff_max_x > f_max_x - min_gap {
                        shift_x -= (eff_max_x - (f_max_x - min_gap)).min(max_nudge);
                    }
                    if enclose_top && eff_min_y < f_min_y + min_gap {
                        shift_y += ((f_min_y + min_gap) - eff_min_y).min(max_nudge);
                    }
                    if enclose_bottom && eff_max_y > f_max_y - min_gap {
                        shift_y -= (eff_max_y - (f_max_y - min_gap)).min(max_nudge);
                    }
                    if (fit_sx - 1.0).abs() > 1e-4
                        || (fit_sy - 1.0).abs() > 1e-4
                        || shift_x.abs() > 1e-4
                        || shift_y.abs() > 1e-4
                    {
                        for (si, st) in strokes.iter_mut().enumerate() {
                            if comp_slots.get(si).copied().unwrap_or(255) == 1 {
                                for p in st.iter_mut() {
                                    p[0] = (c_mid_x + (p[0] - c_mid_x) * fit_sx + shift_x)
                                        .clamp(0.04, 0.96);
                                    p[1] = (c_mid_y + (p[1] - c_mid_y) * fit_sy + shift_y)
                                        .clamp(0.04, 0.96);
                                }
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }

    // 2. 黄金中宫紧收 + 主笔外放 + 副笔收敛（仅在非篆书等宽架构下施加显著收放）
    let zhong = model.balance.zhonggong_tighten;
    let ext = model.balance.primary_extend;
    let rest = model.balance.secondary_restraint;
    for (si, st) in strokes.iter_mut().enumerate() {
        let fk = fine_kinds
            .get(si)
            .copied()
            .unwrap_or(FineStrokeKind::HengShort);
        let is_primary = si == primary_idx
            || matches!(
                fk,
                FineStrokeKind::HengLishuWave | FineStrokeKind::NaFlat | FineStrokeKind::GouGe
            );
        let k = if is_primary {
            1.0 + ext * 0.65
        } else if matches!(
            fk,
            FineStrokeKind::HengShort
                | FineStrokeKind::ShuShort
                | FineStrokeKind::DianTop
                | FineStrokeKind::DianLeft
                | FineStrokeKind::DianRight
        ) {
            1.0 - rest
        } else {
            1.0 - zhong * 0.55
        };
        for p in st.iter_mut() {
            let dx = p[0] - 0.5;
            let dy = p[1] - 0.5;
            // 内圈笔画受中宫紧收影响，外延主笔向外舒展
            let r = (dx * dx + dy * dy).sqrt();
            let blend = if is_primary {
                if r > 0.22 {
                    k
                } else {
                    1.0
                }
            } else if r < 0.34 {
                k
            } else {
                1.0 + (k - 1.0) * 0.35
            };
            p[0] = (0.5 + dx * blend).clamp(0.04, 0.96);
            p[1] = (0.5 + dy * blend).clamp(0.04, 0.96);
        }

        // L1 单笔微拱/波势增强（覆横上拱、仰横下弧、隶书波横、弧竖向背）
        let spec = model.stroke_grammar.spec_for(fk);
        if st.len() >= 3 && spec.arch_bow.abs() > 0.005 {
            let m = st.len();
            let is_h = matches!(fk.to_coarse(), StrokeKind::Heng);
            let is_v = matches!(fk.to_coarse(), StrokeKind::Shu);
            for (pi, p) in st.iter_mut().enumerate() {
                let u = pi as f32 / (m - 1) as f32;
                let bow = (u * core::f32::consts::PI).sin() * spec.arch_bow * 0.55;
                if is_h {
                    p[1] = (p[1] - bow).clamp(0.04, 0.96);
                } else if is_v {
                    p[0] = (p[0] + bow).clamp(0.04, 0.96);
                }
            }
        }
    }

    // 3. 平行笔画布白均分防堵死（min_gap >= 0.45 * stroke_w，重点保护 言/青/隹/鱼/目/田/丰/事/龍）
    let eff_stroke_w = (stroke_w_norm * dense_width_scale).clamp(0.025, 0.12);
    let min_gap_req = (eff_stroke_w
        * rad_rule
            .map(|r| r.min_white_gap_ratio)
            .unwrap_or(model.balance.min_white_gap_ratio)
            .max(0.45))
    .clamp(0.024, 0.11);

    let mut adjusted_parallel_gaps = 0usize;
    let mut min_parallel_gap = 1.0f32;

    // 3a. V11.1 水平平行横画两轮间距松弛 + 多横叠压缩笔（保护 年/春/暮/丰/言 等上方横画透气感）
    let mut stacked_horiz_pairs = 0usize;
    let h_pass_count = 2usize;
    for pass in 0..h_pass_count {
        let mut horiz_indices: Vec<(usize, f32, f32, f32)> = Vec::new();
        for (si, st) in strokes.iter().enumerate() {
            let fk = fine_kinds
                .get(si)
                .copied()
                .unwrap_or(FineStrokeKind::HengShort);
            if matches!(fk.to_coarse(), StrokeKind::Heng) && st.len() >= 2 {
                let x0 = st.iter().map(|p| p[0]).fold(1.0f32, f32::min);
                let x1 = st.iter().map(|p| p[0]).fold(0.0f32, f32::max);
                let ym = st.iter().map(|p| p[1]).sum::<f32>() / st.len() as f32;
                horiz_indices.push((si, ym, x0, x1));
            }
        }
        horiz_indices.sort_by(|a, b| a.1.total_cmp(&b.1));
        let h_min_gap = if horiz_indices.len() >= 3 {
            (eff_stroke_w * 1.42).clamp(0.052, 0.135)
        } else {
            min_gap_req
        };
        for w in horiz_indices.windows(2) {
            let (i0, y0, ax0, ax1) = w[0];
            let (i1, y1, bx0, bx1) = w[1];
            let x_overlap = (ax1.min(bx1) - ax0.max(bx0)).max(0.0);
            let min_span = (ax1 - ax0).min(bx1 - bx0).max(0.05);
            if x_overlap / min_span >= 0.32 {
                if pass == 0 {
                    stacked_horiz_pairs += 1;
                }
                let gap = (y1 - y0).abs();
                min_parallel_gap = min_parallel_gap.min(gap);
                if gap < h_min_gap {
                    let push = ((h_min_gap - gap) * 0.56).min(0.042);
                    for p in &mut strokes[i0] {
                        p[1] = (p[1] - push).clamp(0.04, 0.96);
                    }
                    for p in &mut strokes[i1] {
                        p[1] = (p[1] + push).clamp(0.04, 0.96);
                    }
                    adjusted_parallel_gaps += 1;
                }
            }
        }
    }
    let horiz_stack_scale = if stacked_horiz_pairs >= 3 {
        0.78
    } else if stacked_horiz_pairs >= 2 {
        0.86
    } else {
        1.0
    };

    // 3b. 垂直平行竖画间距均分
    let mut vert_indices: Vec<(usize, f32, f32, f32)> = Vec::new();
    for (si, st) in strokes.iter().enumerate() {
        let fk = fine_kinds
            .get(si)
            .copied()
            .unwrap_or(FineStrokeKind::ShuShort);
        if matches!(fk.to_coarse(), StrokeKind::Shu) && st.len() >= 2 {
            let y0 = st.iter().map(|p| p[1]).fold(1.0f32, f32::min);
            let y1 = st.iter().map(|p| p[1]).fold(0.0f32, f32::max);
            let xm = st.iter().map(|p| p[0]).sum::<f32>() / st.len() as f32;
            vert_indices.push((si, xm, y0, y1));
        }
    }
    vert_indices.sort_by(|a, b| a.1.total_cmp(&b.1));
    for w in vert_indices.windows(2) {
        let (i0, x0, ay0, ay1) = w[0];
        let (i1, x1, by0, by1) = w[1];
        let y_overlap = (ay1.min(by1) - ay0.max(by0)).max(0.0);
        let min_span = (ay1 - ay0).min(by1 - by0).max(0.05);
        if y_overlap / min_span >= 0.35 {
            let gap = (x1 - x0).abs();
            min_parallel_gap = min_parallel_gap.min(gap);
            if gap < min_gap_req {
                let push = ((min_gap_req - gap) * 0.55).min(0.030);
                for p in &mut strokes[i0] {
                    p[0] = (p[0] - push).clamp(0.04, 0.96);
                }
                for p in &mut strokes[i1] {
                    p[0] = (p[0] + push).clamp(0.04, 0.96);
                }
                adjusted_parallel_gaps += 1;
            }
        }
    }

    // 3c. 四点底（灬）及底部高密度短点画最小横向间距保护，防止「墨/點/照/然」底点粘连
    {
        let mut bot_dots: Vec<(usize, f32)> = Vec::new();
        for (si, st) in strokes.iter().enumerate() {
            let fk = fine_kinds
                .get(si)
                .copied()
                .unwrap_or(FineStrokeKind::HengShort);
            if matches!(fk.to_coarse(), StrokeKind::Dian) && !st.is_empty() {
                let xm = st.iter().map(|p| p[0]).sum::<f32>() / st.len() as f32;
                let ym = st.iter().map(|p| p[1]).sum::<f32>() / st.len() as f32;
                if ym >= 0.66 {
                    bot_dots.push((si, xm));
                }
            }
        }
        if bot_dots.len() >= 3 {
            bot_dots.sort_by(|a, b| a.1.total_cmp(&b.1));
            let min_dot_gap = (eff_stroke_w * 2.1).clamp(0.085, 0.165);
            for w in bot_dots.windows(2) {
                let (i0, x0) = w[0];
                let (i1, x1) = w[1];
                let gap = (x1 - x0).abs();
                if gap < min_dot_gap {
                    let push = ((min_dot_gap - gap) * 0.55).min(0.036);
                    for p in &mut strokes[i0] {
                        p[0] = (p[0] - push).clamp(0.05, 0.95);
                    }
                    for p in &mut strokes[i1] {
                        p[0] = (p[0] + push).clamp(0.05, 0.95);
                    }
                    adjusted_parallel_gaps += 1;
                }
            }
        }
    }

    // 4. 实时视觉重心锁（Center-of-Gravity Lock）：防止过度偏倒散架，同时保留名家有意造险
    let (raw_cx, raw_cy, _) = compute_visual_centroid(strokes);
    let target_y = (model.balance.target_cog_y * 0.65 + dna.temperament.center_of_gravity_y * 0.35)
        .clamp(0.42, 0.55);
    let lock = model.balance.cog_lock_strength.clamp(0.0, 1.0);
    let dx_fix = ((0.50 - raw_cx) * lock * 0.65).clamp(-0.065, 0.065);
    let dy_fix = ((target_y - raw_cy) * lock * 0.55).clamp(-0.055, 0.055);
    if dx_fix.abs() > 1e-4 || dy_fix.abs() > 1e-4 {
        for st in strokes.iter_mut() {
            for p in st.iter_mut() {
                p[0] = (p[0] + dx_fix).clamp(0.03, 0.97);
                p[1] = (p[1] + dy_fix).clamp(0.03, 0.97);
            }
        }
    }
    let (cog_x, cog_y, left_right_torque) = compute_visual_centroid(strokes);
    VisualBalanceReport {
        cog_x,
        cog_y,
        left_right_torque,
        min_parallel_gap,
        adjusted_parallel_gaps,
        dense_width_scale,
        horiz_stack_scale,
    }
}
